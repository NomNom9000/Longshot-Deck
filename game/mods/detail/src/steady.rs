//! Steady model detail (`steady_detail`). The game picks a model's level of detail from its size on screen, which each
//! place works out as radius x the view snapshot's cotangent of its half-angle (+0x1e0) / the model's depth along the
//! view, and stores in the model's item (+12 the size, +16 the depth, negative in front; a place on or behind the view's
//! plane gets the largest size, its full detail) before it hands the item to the shared level routine (`lod.modelSize`)
//! or picks the level inline (`lod.modelSizeInline1-5`). So a model that did not move changes level as the camera
//! pitches or turns (off-axis, the depth is shorter than the distance; a large model whose middle crosses the view's
//! plane jumps between its full detail and a coarse level), and every model drops a level as the lens widens (the Field
//! of view, a picture narrower than 16:9, a headset's).
//!
//! The places, in e0f3ccfa: the whole game's code was searched for a float load of a register's +0x1e0 with a
//! multiply and a divide in the three instructions after it, any registers. 195 places work out the size that way. 190
//! are the routine's 190 callers, each in its own function and before its call. The other five pick the level inline and
//! never call the routine: three in f_8009bb80, the camera view's model pass (`lod.modelSizeInline4`, `1`, `5` in
//! address order), one in f_812342c0 (`2`) and one in f_83647b20 (`3`). None of those three functions calls the routine,
//! so each item is worked out once. Each copy's place on or behind the plane (the largest size) joins its size's store,
//! where its site is. Each inline site is found by that size's three instructions in a row (the load and the multiply in
//! any registers, the divide `fdiv s1, s1, s0` as every copy has it) with `of`, the number its function holds: a game
//! whose function holds one more copy of that shape, or one fewer, stops the build, so no copy is left picking its
//! levels by the view (a model picked there would change its level as the head turns). A copy written another way, or
//! in another function, needs that search again.
//!
//! With the setting on, for the snapshots built from camera zero's projection, and only those, the level picks read a
//! steady depth and size: a place in front, its distance from the camera for its depth; every place, the size the game's
//! own lens gives at that distance (a place on or behind the view's plane keeps its depth). Both depend on where the
//! camera stands, not where it points or how wide it draws. Every other snapshot (shadows, reflections, portraits) keeps
//! the game's values.
//!
//! Nothing stored changes. The item keeps the game's size and depth for everything else that reads them: the near
//! plane's cull, the occlusion test (its grid holds depths along the view: a distance read as one would judge models
//! hidden that the game draws), the sub-views' size test, sorting. Each place's site
//! works the steady values out and keeps them for its worker ([`apply`]); a site after each of its level picks' loads
//! of the size or the depth ([`READS`]: four a place, the level-distance loop's and the size-threshold pick's size, the
//! depth-based pick's and the depth-threshold pick's depth) puts them in the register loaded, if that register holds
//! the game's value of the item worked out last. A place's picks run on its worker right after its site, the same item.
//!
//! Which snapshots are camera zero's is told by address: `lod.snapshotBuilt` (the snapshot builder's entry) is given the
//! projection a snapshot is built from, and the core keeps camera zero's (`game_core::camera::lens::own_lens`). No angle
//! or matrix is compared. The handlers are on the sites only while the setting is on (`lib.rs`).

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Mutex, MutexGuard, PoisonError};

use game_core::camera::lens;
use game_core::mem;
use game_sites::SiteCx;

/// The snapshot's 3x4 world-to-view rows: +0xa8 x, +0xb8 y, +0xc8 the depth's (x y z w each).
const VIEW_ROWS: u64 = 0xa8;
/// The snapshot's cotangent of half its vertical angle: what each place multiplies the radius by.
const COT_HALF: u64 = 0x1e0;
/// A model's item: its size on screen, and its depth along the view (negative in front).
const ITEM_SIZE: u64 = 12;
const ITEM_DEPTH: u64 = 16;
/// The shared routine's context: the snapshot, and the model's place (x y z and its radius).
const CONTEXT_SNAPSHOT: u64 = 8;
const CONTEXT_PLACE: u64 = 16;

/// The snapshots camera zero's projection built, with the build each was last built at and the game's own lens's
/// cotangent at that build (an f32's bits): the lens its models are sized by until it is built again. A slot not built
/// again for [`STALE`] builds is free again (the map changed, the view went). The game builds about 27 snapshots a
/// frame; in Kokiri Forest 23 of them, each at an address of its own that stays, are camera zero's (16 built every
/// frame, the others less often). A snapshot that finds no slot is counted ([`FULL`], in the line).
const KEPT: usize = 64;
static OURS: [AtomicU64; KEPT] = [const { AtomicU64::new(0) }; KEPT];
static BUILT_AT: [AtomicU64; KEPT] = [const { AtomicU64::new(0) }; KEPT];
static OWN_COT: [AtomicU32; KEPT] = [const { AtomicU32::new(0) }; KEPT];
/// The table's writers ([`built_by`], [`forget`], [`retire`]) take turns. Its reader ([`kept_cot`]) never waits: a
/// slot taken over is emptied first, then stamped, then given its snapshot, and a reader takes a slot's stamp and lens
/// only if it reads the same snapshot there before and after them.
static WRITERS: Mutex<()> = Mutex::new(());
/// The snapshots built since the setting was turned on, every camera's.
static BUILDS: AtomicU64 = AtomicU64::new(0);
/// About 27 snapshots a frame: some 40 frames.
const STALE: u64 = 1024;

/// What the line counts ([`take`]). Many a frame, each worker's own counts added in every [`BATCH`] and when it next
/// counts in a new period: camera zero's models made steady in front of the camera ([`STEADY`]) and on or behind its
/// plane ([`BEHIND`]); models left as the game has them whose snapshot is not one kept as camera zero's ([`OTHER`]:
/// other views', and camera zero's own if its slot was full or gone stale). Rare, each one added at once: camera zero's
/// models left as the game has them because the place read does not give the game's own depth ([`UNLIKE`]: a caller of
/// another shape, none expected) or a value is missing or unusable ([`UNREAD`]: not finite, a negative radius or
/// size, the camera's own point); camera zero's snapshots that found no slot ([`FULL`]). And the level picks'
/// loads: given a steady value ([`PICKED`], batched), and a model's load given the game's because the value loaded was
/// not the one its site worked from ([`MISSED`]: the game stored it again between, none expected).
pub static STEADY: AtomicU64 = AtomicU64::new(0);
pub static BEHIND: AtomicU64 = AtomicU64::new(0);
pub static OTHER: AtomicU64 = AtomicU64::new(0);
pub static UNLIKE: AtomicU64 = AtomicU64::new(0);
pub static UNREAD: AtomicU64 = AtomicU64::new(0);
pub static FULL: AtomicU64 = AtomicU64::new(0);
pub static PICKED: AtomicU64 = AtomicU64::new(0);
pub static MISSED: AtomicU64 = AtomicU64::new(0);
const BATCH: u32 = 256;
/// The batched counts, in [`COUNTS`]'s order.
const BATCHED: [&AtomicU64; 4] = [&STEADY, &BEHIND, &OTHER, &PICKED];
/// The period the line's counts are for: a worker's counts made in an earlier one are added before it counts on. On a
/// cache line of its own: every worker reads it for every model, and the counts beside it are written.
#[repr(align(128))]
struct Period(AtomicU64);
static PERIOD: Period = Period(AtomicU64::new(0));

thread_local! {
    static COUNTS: [Cell<u32>; 4] = const { [Cell::new(0), Cell::new(0), Cell::new(0), Cell::new(0)] };
    static COUNTS_PERIOD: Cell<u64> = const { Cell::new(0) };
}

/// One more for [`BATCHED`]'s `which`: added to the shared count once a worker has [`BATCH`] of it, or when it next
/// counts in a new period (with its others). A worker's count waits for that worker's next count, never for a full
/// batch; one that counts no more keeps fewer than a batch of each.
fn count(which: usize) {
    let period = PERIOD.0.load(Ordering::Relaxed);
    COUNTS.with(|c| {
        if COUNTS_PERIOD.with(|p| p.replace(period)) != period {
            for (cell, shared) in c.iter().zip(BATCHED) {
                shared.fetch_add(u64::from(cell.replace(0)), Ordering::Relaxed);
            }
        }
        let n = c[which].get() + 1;
        if n < BATCH {
            c[which].set(n);
        } else {
            c[which].set(0);
            BATCHED[which].fetch_add(u64::from(n), Ordering::Relaxed);
        }
    });
}

/// The counts since the last call, in the order steady, behind, other, unlike, unread, full, picked, missed; a new
/// period begins.
pub fn take() -> [u64; 8] {
    PERIOD.0.fetch_add(1, Ordering::Relaxed);
    [&STEADY, &BEHIND, &OTHER, &UNLIKE, &UNREAD, &FULL, &PICKED, &MISSED].map(|c| c.swap(0, Ordering::Relaxed))
}

/// The steady values of the model a worker's site worked out last, for its level picks' reads ([`on_read`]): the item, the
/// game's size and depth as stored (an f32's bits each), and the steady size and depth (`None`: the game's stays).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    /// The [`ROUND`] it was worked out in.
    round: u64,
    item: u64,
    game_size: u32,
    game_depth: u32,
    size: f32,
    depth: Option<f32>,
}

thread_local! {
    static HELD: Cell<Option<Held>> = const { Cell::new(None) };
}
/// The activation, moved on as the setting turns on ([`forget`]) and off ([`retire`]). Each handler is put on with the
/// activation it serves and does nothing in another: a callback that began before its handler came off may finish after
/// the setting turned on again. A worker's [`Held`] carries the activation it was worked out in.
static ROUND: AtomicU64 = AtomicU64::new(0);

/// What a level pick's load ([`READS`]) reads: the item's size or its depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    Size,
    Depth,
}

fn writers() -> MutexGuard<'static, ()> {
    WRITERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cotangent of half `angle` (radians); `None` for an angle that is no lens.
fn cot_of(angle: f32) -> Option<f32> {
    let cot = 1.0 / (angle * 0.5).tan();
    (cot.is_finite() && cot > 0.0).then_some(cot)
}

/// `lod.snapshotBuilt` in activation `round`: snapshot `snapshot` is about to be built from `projection`. Camera zero's
/// is kept with the game's own lens at this build; one built from another camera is forgotten.
pub fn built(snapshot: u64, projection: u64, round: u64) {
    built_by(snapshot, projection, lens::own_lens(), round);
}

/// [`built`], camera zero's projection and the game's own angle for it being `own`.
fn built_by(snapshot: u64, projection: u64, own: Option<(u64, f32)>, round: u64) {
    if snapshot == 0 {
        return;
    }
    let _writing = writers();
    if ROUND.load(Ordering::Acquire) != round {
        return;
    }
    let now = BUILDS.fetch_add(1, Ordering::Relaxed) + 1;
    let cot = own.filter(|&(own, _)| own == projection).and_then(|(_, angle)| cot_of(angle));
    if let Some(i) = OURS.iter().position(|s| s.load(Ordering::Relaxed) == snapshot) {
        match cot {
            Some(cot) => {
                OWN_COT[i].store(cot.to_bits(), Ordering::Relaxed);
                BUILT_AT[i].store(now, Ordering::Relaxed);
            }
            None => OURS[i].store(0, Ordering::Release),
        }
        return;
    }
    let Some(cot) = cot else { return };
    // (a free slot or a stale one; never a snapshot still built)
    let free = |i: usize| {
        OURS[i].load(Ordering::Relaxed) == 0 || now.saturating_sub(BUILT_AT[i].load(Ordering::Relaxed)) >= STALE
    };
    let Some(i) = (0..KEPT).find(|&i| free(i)) else {
        FULL.fetch_add(1, Ordering::Relaxed);
        return;
    };
    OURS[i].store(0, Ordering::Relaxed);
    fence(Ordering::Release);
    BUILT_AT[i].store(now, Ordering::Relaxed);
    OWN_COT[i].store(cot.to_bits(), Ordering::Relaxed);
    OURS[i].store(snapshot, Ordering::Release);
}

/// The game's own lens's cotangent `snapshot` was last built with, if it is one camera zero's projection built lately.
#[must_use]
pub fn kept_cot(snapshot: u64) -> Option<f32> {
    if snapshot == 0 {
        return None;
    }
    let now = BUILDS.load(Ordering::Relaxed);
    (0..KEPT).find_map(|i| {
        if OURS[i].load(Ordering::Acquire) != snapshot {
            return None;
        }
        let (at, cot) = (BUILT_AT[i].load(Ordering::Relaxed), OWN_COT[i].load(Ordering::Relaxed));
        fence(Ordering::Acquire);
        // (a build counted after `now` was read makes `at` the newer: saturating, that is 0 builds ago, not a stale one)
        (OURS[i].load(Ordering::Relaxed) == snapshot && now.saturating_sub(at) < STALE).then(|| f32::from_bits(cot))
    })
}

/// A new activation, as the setting turns on: every snapshot forgotten (while it was off, nothing was told the builds).
/// The handlers put on now are given what this returns. The count of builds goes on from where it was.
pub fn forget() -> u64 {
    let _writing = writers();
    for s in &OURS {
        s.store(0, Ordering::Relaxed);
    }
    fence(Ordering::Release);
    for (at, cot) in BUILT_AT.iter().zip(&OWN_COT) {
        at.store(0, Ordering::Relaxed);
        cot.store(0, Ordering::Relaxed);
    }
    ROUND.fetch_add(1, Ordering::AcqRel) + 1
}

/// The activation ended, as the setting turns off: a callback of it still running does nothing more.
pub fn retire() {
    let _writing = writers();
    ROUND.fetch_add(1, Ordering::AcqRel);
}

/// The depth and size a level is picked from, steady: `depth` along the view (negative in front) and `size` as the
/// game worked them out with the cotangent `cot`; `across` the place's other two view coordinates; `own` the game's own
/// lens's cotangent. `None` where the game's values stay: a place on or behind the camera's plane ([`steady_behind`]'s),
/// no lens, or a value that is not finite.
#[must_use]
pub fn steady(depth: f32, size: f32, across: [f32; 2], cot: f32, own: f32) -> Option<(f32, f32)> {
    let finite = [depth, size, across[0], across[1], cot, own].iter().all(|v| v.is_finite());
    if !(finite && depth < 0.0 && size >= 0.0 && cot > 0.0 && own > 0.0) {
        return None;
    }
    let distance = (depth * depth + across[0] * across[0] + across[1] * across[1]).sqrt();
    let s = size * (-depth / distance) * (own / cot);
    (distance > 0.0 && distance.is_finite() && s.is_finite()).then_some((-distance, s))
}

/// The size a level is picked from, steady, for a place on or behind the camera's plane (`depth` not negative), which
/// the game gives the largest size: the game's own lens's (cotangent `own`) at its distance, `radius` its radius and
/// `across` its other two view coordinates. Its depth stays the game's. `None` where the game's value stays: a place in
/// front ([`steady`]'s), at the camera's own point, no lens, or a value that is not finite.
#[must_use]
pub fn steady_behind(depth: f32, radius: f32, across: [f32; 2], own: f32) -> Option<f32> {
    let finite = [depth, radius, across[0], across[1], own].iter().all(|v| v.is_finite());
    if !(finite && depth >= 0.0 && radius >= 0.0 && own > 0.0) {
        return None;
    }
    let distance = (depth * depth + across[0] * across[0] + across[1] * across[1]).sqrt();
    let s = own * radius / distance;
    (distance > 0.0 && distance.is_finite() && s.is_finite()).then_some(s)
}

/// Whether `ours`, the depth worked out again from the place read, is the game's `depth`. The same sum of the same four
/// terms, but the game fuses its multiplies and adds (`fmadd`), so they may differ by a rounding of the largest term:
/// `scale` is the sum of the terms' sizes.
#[must_use]
pub fn same_depth(ours: f32, depth: f32, scale: f32) -> bool {
    (ours - depth).abs() <= 1e-5 * scale.max(depth.abs()).max(1.0)
}

/// The model at `item` (its size and depth as the place stored them), from `snapshot`, at `place`, in activation
/// `round`: its steady values worked out and kept for this worker's level picks ([`on_read`]) when the snapshot is
/// camera zero's.
pub fn apply(item: u64, snapshot: u64, place: u64, round: u64) {
    // (a worker's picks read the values of the item it worked out last, never an earlier one's)
    HELD.set(None);
    if item == 0 || ROUND.load(Ordering::Acquire) != round {
        return;
    }
    match kept_cot(snapshot) {
        Some(own) => apply_with(item, snapshot, place, own, round),
        None => count(2),
    }
}

/// [`apply`] for a snapshot known to be camera zero's, built with the game's own lens's cotangent `own`.
fn apply_with(item: u64, snapshot: u64, place: u64, own: f32, round: u64) {
    let f = |base: u64, at: u64| mem::read::<f32>(base, at);
    let (Some(depth), Some(size), Some(cot), Some(x), Some(y), Some(z), Some(radius)) = (
        f(item, ITEM_DEPTH),
        f(item, ITEM_SIZE),
        f(snapshot, COT_HALF),
        f(place, 0),
        f(place, 4),
        f(place, 8),
        f(place, 12),
    ) else {
        UNREAD.fetch_add(1, Ordering::Relaxed);
        return;
    };
    // (the place's three view coordinates: the depth's must be the one the game stored, else this is not the model's
    // place and its snapshot, and nothing is changed)
    let mut view = [0f32; 3];
    let mut scale = 0f32;
    for (row, out) in view.iter_mut().enumerate() {
        let at = VIEW_ROWS + 16 * row as u64;
        let (Some(a), Some(b), Some(c), Some(w)) =
            (f(snapshot, at), f(snapshot, at + 4), f(snapshot, at + 8), f(snapshot, at + 12))
        else {
            UNREAD.fetch_add(1, Ordering::Relaxed);
            return;
        };
        *out = a * x + b * y + c * z + w;
        if row == 2 {
            scale = (a * x).abs() + (b * y).abs() + (c * z).abs() + w.abs();
        }
    }
    if !same_depth(view[2], depth, scale) {
        UNLIKE.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let across = [view[0], view[1]];
    let (game_size, game_depth) = (size.to_bits(), depth.to_bits());
    let hold = |size: f32, depth: Option<f32>| HELD.set(Some(Held { round, item, game_size, game_depth, size, depth }));
    if depth < 0.0 {
        if let Some((d, s)) = steady(depth, size, across, cot, own) {
            hold(s, Some(d));
            count(0);
            return;
        }
    } else if let Some(s) = steady_behind(depth, radius, across, own) {
        hold(s, None);
        count(1);
        return;
    }
    UNREAD.fetch_add(1, Ordering::Relaxed);
}

/// `lod.modelSize`, the shared level routine's entry (x0 the item, x1 the context), in activation `round`.
pub fn on_routine(cx: &mut SiteCx<'_, '_>, round: u64) -> i32 {
    let answer = cx.next();
    HELD.set(None);
    let g = cx.guest();
    let (item, context) = (g.x(0), g.x(1));
    if context != 0 {
        let snapshot = mem::read_ptr(context, CONTEXT_SNAPSHOT).unwrap_or(0);
        apply(item, snapshot, mem::read_ptr(context, CONTEXT_PLACE).unwrap_or(0), round);
    }
    answer
}

/// The five inlined copies (the module's note): where each keeps the item (and how far into it the copy's size and depth
/// are), the snapshot and the place, after it stored the size.
pub const INLINE: [(&str, usize, u64, usize, usize); 5] = [
    ("lod.modelSizeInline1", 28, 80, 21, 22),
    ("lod.modelSizeInline2", 1, 0, 26, 19),
    ("lod.modelSizeInline3", 0, 0, 10, 26),
    ("lod.modelSizeInline4", 26, 80, 30, 25),
    ("lod.modelSizeInline5", 26, 80, 30, 25),
];

/// One of [`INLINE`]'s sites, in activation `round`.
pub fn on_inline(cx: &mut SiteCx<'_, '_>, item: usize, offset: u64, snapshot: usize, place: usize, round: u64) -> i32 {
    let answer = cx.next();
    HELD.set(None);
    let g = cx.guest();
    if g.x(item) != 0 {
        apply(g.x(item) + offset, g.x(snapshot), g.x(place), round);
    }
    answer
}

/// Each level pick's load of the item's size or depth, four a place (the module's note): its site, where it keeps the
/// item (and how far into it the place's size and depth are), the register loaded, and what it read. In e0f3ccfa,
/// each place's level-distance loop and size-threshold pick read the size, its depth-based pick (against the
/// view's fade distances) and depth-threshold pick the depth; nothing else after the site reads the stored ones but the
/// culls and the draw, which keep the game's.
pub const READS: [(&str, usize, u64, usize, Read); 24] = [
    ("lod.pickRoutineSizeLoop", 10, 0, 1, Read::Size),
    ("lod.pickRoutineSizeTable", 0, 0, 0, Read::Size),
    ("lod.pickRoutineDepthFade", 9, 0, 4, Read::Depth),
    ("lod.pickRoutineDepthTable", 0, 0, 0, Read::Depth),
    ("lod.pickInline4SizeLoop", 26, 80, 0, Read::Size),
    ("lod.pickInline4SizeTable", 26, 80, 0, Read::Size),
    ("lod.pickInline4DepthFade", 26, 80, 2, Read::Depth),
    ("lod.pickInline4DepthTable", 26, 80, 0, Read::Depth),
    ("lod.pickInline1SizeLoop", 28, 80, 0, Read::Size),
    ("lod.pickInline1SizeTable", 28, 80, 0, Read::Size),
    ("lod.pickInline1DepthFade", 28, 80, 2, Read::Depth),
    ("lod.pickInline1DepthTable", 28, 80, 0, Read::Depth),
    ("lod.pickInline5SizeLoop", 26, 80, 0, Read::Size),
    ("lod.pickInline5SizeTable", 26, 80, 0, Read::Size),
    ("lod.pickInline5DepthFade", 26, 80, 2, Read::Depth),
    ("lod.pickInline5DepthTable", 26, 80, 0, Read::Depth),
    ("lod.pickInline2SizeLoop", 1, 0, 0, Read::Size),
    ("lod.pickInline2SizeTable", 1, 0, 0, Read::Size),
    ("lod.pickInline2DepthFade", 1, 0, 15, Read::Depth),
    ("lod.pickInline2DepthTable", 1, 0, 0, Read::Depth),
    ("lod.pickInline3SizeLoop", 0, 0, 0, Read::Size),
    ("lod.pickInline3SizeTable", 0, 0, 0, Read::Size),
    ("lod.pickInline3DepthFade", 0, 0, 2, Read::Depth),
    ("lod.pickInline3DepthTable", 0, 0, 0, Read::Depth),
];

/// One of [`READS`]'s sites, in activation `round`: the register `value` just loaded the item's size or depth; if it is
/// the game's value of the item this worker's site worked out last in this activation, it takes the steady one.
pub fn on_read(cx: &mut SiteCx<'_, '_>, item: usize, offset: u64, value: usize, read: Read, round: u64) -> i32 {
    let answer = cx.next();
    if ROUND.load(Ordering::Acquire) != round {
        return answer;
    }
    let g = cx.guest();
    match pick(HELD.get(), g.x(item).wrapping_add(offset), g.vreg_f32(value), read, round) {
        Pick::Steady(steady) => {
            g.set_vreg_f32(value, steady);
            count(3);
        }
        Pick::Missed => {
            MISSED.fetch_add(1, Ordering::Relaxed);
        }
        Pick::Game => {}
    }
    answer
}

/// What a pick's load takes ([`pick`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pick {
    /// The steady value.
    Steady(f32),
    /// The game's: another model's load, another view's, or a depth with none steady.
    Game,
    /// The game's, though the model is the one held: the value loaded is not the one its site worked from.
    Missed,
}

/// What a pick's load of `loaded` from `item` takes in activation `round`, `held` being this worker's last model.
fn pick(held: Option<Held>, item: u64, loaded: f32, read: Read, round: u64) -> Pick {
    let Some(held) = held.filter(|h| h.item == item && h.round == round) else {
        return Pick::Game;
    };
    let (game, steady) = match read {
        Read::Size => (held.game_size, held.size),
        Read::Depth => match held.depth {
            Some(depth) => (held.game_depth, depth),
            None => return Pick::Game,
        },
    };
    if loaded.to_bits() == game { Pick::Steady(steady) } else { Pick::Missed }
}

/// `lod.snapshotBuilt` (x0 the snapshot, x2 the projection), in activation `round`.
pub fn on_built(cx: &mut SiteCx<'_, '_>, round: u64) -> i32 {
    let answer = cx.next();
    let g = cx.guest();
    built(g.x(0), g.x(2), round);
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::fake;
    use std::sync::Mutex;

    /// The table is the process's: tests that use it take turns (plain `cargo test` runs them on threads).
    static TABLE: Mutex<()> = Mutex::new(());

    const DEG: f32 = core::f32::consts::PI / 180.0;

    /// A model 10 m away seen `off` radians off the view's axis, radius 1, through a lens of `angle` radians: its depth,
    /// size and other view coordinates as the game works them out.
    fn seen(off: f32, angle: f32) -> (f32, f32, [f32; 2], f32) {
        let cot = 1.0 / (angle * 0.5).tan();
        let depth = -10.0 * off.cos();
        (depth, cot * 1.0 / -depth, [0.0, 10.0 * off.sin()], cot)
    }

    #[test]
    fn a_model_keeps_its_size_as_the_view_turns_or_widens() {
        let own = 1.0 / (25.0 * DEG).tan();
        let ahead = steady(-10.0, own / 10.0, [0.0, 0.0], own, own).unwrap();
        assert!((ahead.0 + 10.0).abs() < 1e-5 && (ahead.1 - own / 10.0).abs() < 1e-6, "straight ahead: the game's");
        for off in [10.0, 25.0, 40.0, 60.0] {
            for angle in [50.0, 75.0, 96.0, 110.0] {
                let (depth, size, across, cot) = seen(off * DEG, angle * DEG);
                let (d, s) = steady(depth, size, across, cot, own).unwrap();
                assert!((d + 10.0).abs() < 1e-4, "{off} off, {angle} wide: the distance, {d}");
                assert!((s - ahead.1).abs() < 1e-5, "{off} off, {angle} wide: {s}, as straight ahead at 50");
            }
        }
    }

    #[test]
    fn in_front_only_and_no_lens_or_a_value_not_finite_keeps_the_games() {
        assert_eq!(steady(0.0, f32::MAX, [1.0, 0.0], 2.0, 2.0), None, "on the camera's plane");
        assert_eq!(steady(3.0, f32::MAX, [1.0, 0.0], 2.0, 2.0), None, "behind");
        assert_eq!(steady(-3.0, 1.0, [0.0, 0.0], 0.0, 2.0), None);
        assert_eq!(steady(-3.0, 1.0, [0.0, 0.0], f32::INFINITY, 2.0), None);
        assert_eq!(steady(-3.0, 1.0, [0.0, 0.0], 2.0, f32::NAN), None);
        assert_eq!(steady(-3.0, f32::NAN, [0.0, 0.0], 2.0, 2.0), None);
        assert_eq!(steady(f32::NAN, 1.0, [0.0, 0.0], 2.0, 2.0), None);
        assert_eq!(steady(-1e-30, 1.0, [0.0, 0.0], 2.0, 2.0), None, "a distance that underflows");
        assert_eq!(steady(-1e-3, f32::MAX, [0.0, 0.0], 1.0, 4.0), None, "a size that overflows");
    }

    #[test]
    fn behind_the_plane_the_size_is_the_distances_unless_a_value_is_unusable() {
        let own = 2.0;
        assert_eq!(steady_behind(3.0, 1.0, [4.0, 0.0], own), Some(own * 1.0 / 5.0), "5 m away, its middle behind");
        assert_eq!(steady_behind(0.0, 1.0, [0.0, 4.0], own), Some(own / 4.0), "on the plane");
        assert_eq!(
            steady_behind(-0.0, 1.0, [0.0, 4.0], own),
            Some(own / 4.0),
            "on the plane, as the game's compare says"
        );
        assert_eq!(steady_behind(3.0, 0.0, [4.0, 0.0], own), Some(0.0), "no radius: no size, as in front");
        assert_eq!(steady_behind(-3.0, 1.0, [4.0, 0.0], own), None, "in front: steady's");
        assert_eq!(steady_behind(0.0, 1.0, [0.0, 0.0], own), None, "the camera's own point");
        assert_eq!(steady_behind(3.0, -1.0, [4.0, 0.0], own), None, "a negative radius");
        assert_eq!(steady_behind(3.0, 1.0, [4.0, 0.0], 0.0), None, "no lens");
        assert_eq!(steady_behind(f32::NAN, 1.0, [4.0, 0.0], own), None);
        assert_eq!(steady_behind(3.0, f32::INFINITY, [4.0, 0.0], own), None);
        assert_eq!(steady_behind(3.0, 1.0, [f32::NAN, 0.0], own), None);
        assert_eq!(steady_behind(1e30, 1.0, [0.0, 0.0], own), None, "a distance that overflows");
        assert_eq!(steady_behind(1e-10, 1e30, [0.0, 0.0], own), None, "a size that overflows");
    }

    #[test]
    fn only_the_games_own_depth_reads_as_the_place() {
        assert!(same_depth(-12.5, -12.5, 12.5));
        assert!(same_depth(-0.2, -0.2 + 1e-7, 0.2));
        assert!(!same_depth(-0.2, -0.20005, 0.2), "a twentieth of a millimetre is no rounding at 0.2 m");
        // (a near model at world coordinates in the thousands: the terms' rounding, far more than the depth's)
        assert!(same_depth(-2.0, -2.0 + 2.4e-4, 2.0 * 3000.0));
        assert!(!same_depth(-12.5, -12.6, 12.5));
        assert!(!same_depth(-2.0, -2.5, 2.0 * 3000.0));
        assert!(!same_depth(3.0, -3.0, 3.0));
        assert!(!same_depth(f32::NAN, -3.0, 3.0));
    }

    #[test]
    fn a_few_counts_are_told_by_the_next_line_not_held_for_a_batch() {
        let _t = TABLE.lock().unwrap();
        // (a worker of its own: none of an earlier test's counts with it)
        std::thread::spawn(|| {
            take();
            for _ in 0..3 {
                count(2);
            }
            assert_eq!(take()[2], 0, "still this worker's: fewer than a batch");
            count(2);
            assert_eq!(take()[2], 3, "the three of the last period, added as this worker counted again");
            UNLIKE.fetch_add(1, Ordering::Relaxed);
            assert_eq!(take()[3], 1, "a rare count, told at once");
        })
        .join()
        .unwrap();
    }

    /// The game's own angle in these tests (50 degrees), and its cotangent.
    const ANGLE: f32 = 50.0 * DEG;
    fn is_ours(snapshot: u64) -> bool {
        kept_cot(snapshot).is_some()
    }

    #[test]
    fn a_snapshot_is_ours_by_the_projection_it_was_built_from() {
        let _t = TABLE.lock().unwrap();
        let round = forget();
        let own = 0x9000_0c00;
        built_by(0x9100_0000, own, None, round);
        assert!(!is_ours(0x9100_0000), "no camera update seen: nothing is camera zero's");
        built_by(0x9100_0000, own + 8, Some((own, ANGLE)), round);
        assert!(!is_ours(0x9100_0000), "another camera's");
        built_by(0x9100_0000, own, Some((own, ANGLE)), round);
        assert!(is_ours(0x9100_0000));
        assert!(!is_ours(0x9100_1000), "only the snapshot built from it");
        built_by(0x9100_0000, own + 8, Some((own, ANGLE)), round);
        assert!(!is_ours(0x9100_0000), "built again from another camera: forgotten");
        forget();
    }

    #[test]
    fn a_snapshot_keeps_the_lens_it_was_built_with_until_it_is_built_again() {
        let _t = TABLE.lock().unwrap();
        let round = forget();
        let (own, snapshot) = (0x9000_0c00, 0x9b00_0000);
        let cot = |angle: f32| 1.0 / (angle * 0.5).tan();
        built_by(snapshot, own, Some((own, ANGLE)), round);
        // (camera zero's angle changes, an authored zoom: another of its snapshots built at the new angle, this one not)
        built_by(snapshot + 0x1000, own, Some((own, 70.0 * DEG)), round);
        let kept = kept_cot(snapshot).unwrap();
        assert!((kept - cot(ANGLE)).abs() < 1e-6, "built at 50 degrees, sized at 50: {kept}, not {}", cot(70.0 * DEG));
        built_by(snapshot, own, Some((own, 70.0 * DEG)), round);
        let kept = kept_cot(snapshot).unwrap();
        assert!((kept - cot(70.0 * DEG)).abs() < 1e-6, "built again at 70 degrees: {kept}");
        forget();
    }

    #[test]
    fn a_build_counted_while_it_is_read_keeps_a_snapshot_ours() {
        let _t = TABLE.lock().unwrap();
        forget();
        OURS[0].store(0x9300_0000, Ordering::Relaxed);
        OWN_COT[0].store(2.0f32.to_bits(), Ordering::Relaxed);
        // (another worker's build stamped after this read's `now`)
        BUILT_AT[0].store(BUILDS.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        assert!(is_ours(0x9300_0000));
        forget();
    }

    #[test]
    fn a_full_table_makes_room_only_from_stale_slots() {
        let _t = TABLE.lock().unwrap();
        let round = forget();
        let own = Some((0x9000_0c00, ANGLE));
        let snap = |i: usize| 0x9200_0000 + 0x1000 * i as u64;
        for i in 0..KEPT {
            built_by(snap(i), 0x9000_0c00, own, round);
        }
        let full = FULL.load(Ordering::Relaxed);
        built_by(snap(KEPT), 0x9000_0c00, own, round);
        assert!(!is_ours(snap(KEPT)) && (0..KEPT).all(|i| is_ours(snap(i))), "no live snapshot evicted");
        assert_eq!(FULL.load(Ordering::Relaxed), full + 1, "and the one with no slot counted");
        // (the first ones not built again for STALE builds; the last one built since)
        BUILDS.fetch_add(STALE, Ordering::Relaxed);
        built_by(snap(KEPT - 1), 0x9000_0c00, own, round);
        built_by(snap(KEPT), 0x9000_0c00, own, round);
        assert!(is_ours(snap(KEPT)) && is_ours(snap(KEPT - 1)), "a stale slot taken");
        assert!(!is_ours(snap(0)), "not built for {STALE} builds");
        forget();
    }

    #[test]
    fn snapshots_built_at_once_into_stale_slots_are_each_kept_or_counted() {
        let _t = TABLE.lock().unwrap();
        let own = 0x9000_0c00;
        const WORKERS: usize = 8;
        const EACH: usize = KEPT / WORKERS;
        fn fresh(w: usize, k: usize) -> u64 {
            0xa000_0000 + 0x1000 * (w * EACH + k) as u64
        }
        for attempt in 0..300u64 {
            let round = forget();
            // (a table full of snapshots not built for STALE builds: every slot free to take)
            for i in 0..KEPT {
                built_by(0x9c00_0000 + 0x1000 * i as u64, own, Some((own, ANGLE)), round);
            }
            BUILDS.fetch_add(STALE, Ordering::Relaxed);
            let full = FULL.load(Ordering::Relaxed);
            let start = std::sync::Arc::new(std::sync::Barrier::new(WORKERS));
            let threads: Vec<_> = (0..WORKERS)
                .map(|w| {
                    let start = start.clone();
                    std::thread::spawn(move || {
                        start.wait();
                        for k in 0..EACH {
                            built_by(fresh(w, k), own, Some((own, ANGLE)), round);
                        }
                    })
                })
                .collect();
            for t in threads {
                t.join().unwrap();
            }
            let kept = (0..WORKERS)
                .flat_map(|w| (0..EACH).map(move |k| (w, k)))
                .filter(|&(w, k)| is_ours(fresh(w, k)))
                .count();
            let counted = FULL.load(Ordering::Relaxed) - full;
            assert_eq!(
                (kept, counted),
                (KEPT, 0),
                "attempt {attempt}: {KEPT} snapshots built at once into {KEPT} stale slots: each kept, none lost uncounted"
            );
        }
        forget();
    }

    #[test]
    fn a_registration_from_the_last_activation_is_refused() {
        let _t = TABLE.lock().unwrap();
        let own = 0x9000_0c00;
        let old = forget();
        retire();
        let round = forget();
        built_by(0x9d00_0000, own, Some((own, ANGLE)), old);
        assert!(!is_ours(0x9d00_0000), "a build seen by a handler of the last activation, finished late");
        built_by(0x9d00_0000, own, Some((own, ANGLE)), round);
        assert!(is_ours(0x9d00_0000), "the same build in this activation");
        retire();
        built_by(0x9d00_1000, own, Some((own, ANGLE)), round);
        assert!(!is_ours(0x9d00_1000), "the setting turned off: no handler of it registers");
        forget();
    }

    /// A snapshot at `snapshot` looking down -z from the origin (rows x, y, z: the identity, w 0) with the cotangent
    /// `cot`; a place at `place` 10 m ahead and 10 m up, radius 1; its item at `item` as the game left it.
    fn world(snapshot: u64, place: u64, item: u64, cot: f32) -> (f32, f32) {
        fake::reset();
        fake::map(snapshot, 0x200);
        fake::map(place, 0x10);
        fake::map(item, 0x20);
        for axis in 0..3u64 {
            assert!(mem::write(snapshot, VIEW_ROWS + 16 * axis + 4 * axis, 1.0f32));
        }
        assert!(mem::write(snapshot, COT_HALF, cot));
        for (at, v) in [(0, 0.0f32), (4, 10.0), (8, -10.0), (12, 1.0)] {
            assert!(mem::write(place, at, v));
        }
        let (depth, size) = (-10.0f32, cot * 1.0 / 10.0);
        assert!(mem::write(item, ITEM_DEPTH, depth) && mem::write(item, ITEM_SIZE, size));
        (depth, size)
    }

    fn item_now(item: u64) -> (f32, f32) {
        (mem::read::<f32>(item, ITEM_DEPTH).unwrap(), mem::read::<f32>(item, ITEM_SIZE).unwrap())
    }

    /// The depth and size `item`'s level picks read now: the steady ones this worker holds, else the game's.
    fn picked(item: u64) -> (f32, f32) {
        let (depth, size) = item_now(item);
        (
            match pick(HELD.get(), item, depth, Read::Depth, ROUND.load(Ordering::Relaxed)) {
                Pick::Steady(d) => d,
                _ => depth,
            },
            match pick(HELD.get(), item, size, Read::Size, ROUND.load(Ordering::Relaxed)) {
                Pick::Steady(s) => s,
                _ => size,
            },
        )
    }

    #[test]
    fn camera_zeros_model_gets_its_distance_and_the_games_own_size() {
        let _t = TABLE.lock().unwrap();
        let (snapshot, place, item) = (0x9400_0000, 0x9400_1000, 0x9400_2000);
        let own = 1.0 / (25.0 * DEG).tan();
        let game = world(snapshot, place, item, own * 0.5);
        apply_with(item, snapshot, place, own, ROUND.load(Ordering::Relaxed));
        let (d, s) = picked(item);
        assert_eq!(item_now(item), game, "stored: the game's");
        let distance = 200f32.sqrt();
        assert!((d + distance).abs() < 1e-4, "the distance: {d}");
        assert!((s - own / distance).abs() < 1e-5, "the game's own lens at that distance: {s}");
    }

    #[test]
    fn a_place_that_does_not_give_the_games_depth_is_left_alone() {
        let _t = TABLE.lock().unwrap();
        let (snapshot, place, item) = (0x9500_0000, 0x9500_1000, 0x9500_2000);
        let game = world(snapshot, place, item, 2.0);
        assert!(mem::write(place, 8, -11.0f32), "not the place the depth was worked out from");
        apply_with(item, snapshot, place, 2.0, ROUND.load(Ordering::Relaxed));
        assert_eq!(picked(item), game);
    }

    #[test]
    fn a_place_behind_the_cameras_plane_gets_its_distance_size_and_keeps_its_depth() {
        let _t = TABLE.lock().unwrap();
        // (the game gives a map model whose middle is behind the view's plane the largest size, its full detail, and a
        // coarse level once the view turns its middle in front: its level would follow the head)
        let (snapshot, place, item) = (0x9700_0000, 0x9700_1000, 0x9700_2000);
        world(snapshot, place, item, 2.0);
        let radius = 30.0f32;
        assert!(mem::write(place, 8, 4.0f32) && mem::write(place, 12, radius), "4 m behind the plane, 10 m up");
        assert!(mem::write(item, ITEM_DEPTH, 4.0f32) && mem::write(item, ITEM_SIZE, f32::MAX), "as the game stores it");
        let own = 1.0 / (25.0 * DEG).tan();
        apply_with(item, snapshot, place, own, ROUND.load(Ordering::Relaxed));
        let (d, s) = picked(item);
        let distance = 116f32.sqrt();
        assert_eq!(d, 4.0, "the game's depth: at the depth picks its distance could fade a model drawn whole");
        assert!(
            (s - own * radius / distance).abs() < 1e-5,
            "the game's own lens at its distance: {s}, not the largest size"
        );
        // (the same model a moment later with its middle in front, as far away: the same size, so the same level)
        assert!(mem::write(place, 8, -4.0f32) && mem::write(item, ITEM_DEPTH, -4.0f32));
        assert!(mem::write(item, ITEM_SIZE, 2.0 * radius / 4.0));
        apply_with(item, snapshot, place, own, ROUND.load(Ordering::Relaxed));
        assert!((picked(item).1 - s).abs() < 1e-5, "in front: {}, behind: {s}", picked(item).1);
    }

    #[test]
    fn no_site_changes_the_size_or_the_depth_the_game_stored() {
        // (the culls after an inlined copy's site read the item too: the occlusion test would take a steady depth, the
        // distance, for the depth the view's depth grid holds, and judge models hidden that the game draws)
        let own = 1.0 / (25.0 * DEG).tan();
        for (z, what) in [(-10.0f32, "in front"), (4.0, "behind the camera's plane")] {
            let (snapshot, place, item) = (0x9800_0000, 0x9800_1000, 0x9800_2000);
            world(snapshot, place, item, own * 0.5);
            assert!(mem::write(place, 8, z) && mem::write(item, ITEM_DEPTH, z), "{what}, 10 m up");
            if z >= 0.0 {
                assert!(mem::write(item, ITEM_SIZE, f32::MAX), "the largest size, as the game stores it");
            }
            let stored = || (0..0x20).map(|at| mem::read::<u8>(item, at).unwrap()).collect::<Vec<_>>();
            let game = stored();
            apply_with(item, snapshot, place, own, ROUND.load(Ordering::Relaxed));
            assert_eq!(stored(), game, "{what}: the item as the game stored it, for everything but the level picks");
        }
    }

    #[test]
    fn every_level_pick_of_every_place_has_a_site_for_its_read() {
        // (the steady values reach the level picks alone: each place's four picks, at the load each makes)
        let rows = rows();
        for place in ["Routine", "Inline1", "Inline2", "Inline3", "Inline4", "Inline5"] {
            for read in ["SizeLoop", "SizeTable", "DepthFade", "DepthTable"] {
                let name = format!("lod.pick{place}{read}");
                assert!(
                    rows.iter().any(|(n, ..)| *n == name),
                    "{name}: no site, so that pick reads the game's value and its level follows the view"
                );
            }
        }
    }

    /// A `[[site]]` of the mod's table: its name, its function and its anchor's `ordinal` and `of` (if it has them).
    type Row = (String, String, Option<(u32, u32)>);

    /// Each [`Row`] of the mod's table.
    fn rows() -> Vec<Row> {
        // (a key's value in a line, its comment cut: the key whole, at the line's start or after a space or `{`)
        let field = |line: &str, key: &str| -> Option<String> {
            let line = line.split('#').next().unwrap_or("");
            let at = if line.starts_with(&format!("{key} = ")) {
                key.len() + 3
            } else {
                [" ", "{"].iter().find_map(|before| {
                    let pat = format!("{before}{key} = ");
                    line.find(&pat).map(|i| i + pat.len())
                })?
            };
            let rest = &line[at..];
            let end = rest.find([',', ' ', '}']).unwrap_or(rest.len());
            Some(rest[..end].trim_matches('"').to_string())
        };
        let number = |name: &str, key: &str, value: &str| -> u32 {
            value.parse().unwrap_or_else(|_| panic!("{name}: `{key} = {value}` is not a number"))
        };
        include_str!("../sites.toml")
            .split("[[site]]")
            .skip(1)
            .filter_map(|row| {
                let name = row.lines().find_map(|l| field(l, "name"))?;
                let build = row.lines().find(|l| l.starts_with("builds.e0f3ccfa"))?;
                let count = match (field(build, "ordinal"), field(build, "of")) {
                    (Some(o), Some(n)) => Some((number(&name, "ordinal", &o), number(&name, "of", &n))),
                    _ => None,
                };
                Some((name, field(build, "fn")?, count))
            })
            .collect()
    }

    #[test]
    fn every_inlined_copy_of_a_function_has_its_own_site() {
        // (f_8009bb80 holds three copies: one without a site would pick its levels by the view)
        let rows = rows();
        let row = |name: &str| rows.iter().find(|(n, ..)| n == name).unwrap_or_else(|| panic!("{name}: no row"));
        let in_camera_pass = INLINE.iter().filter(|(name, ..)| row(name).1 == "f_8009bb80").count();
        assert_eq!(
            in_camera_pass, 3,
            "f_8009bb80, the camera view's model pass, inlines the level calc three times: a site each"
        );
        let mut functions: Vec<(String, u32, Vec<u32>)> = Vec::new();
        for (name, ..) in INLINE {
            let (_, function, count) = row(name);
            let Some((ordinal, of)) = *count else {
                panic!("{name}: found with no `of`: a copy its function gains or loses would go unnoticed")
            };
            match functions.iter_mut().find(|(f, ..)| f == function) {
                Some((_, n, ordinals)) => {
                    assert_eq!(*n, of, "{name}: every copy of {function} counts the same copies");
                    ordinals.push(ordinal);
                }
                None => functions.push((function.clone(), of, vec![ordinal])),
            }
        }
        for (function, of, mut ordinals) in functions {
            ordinals.sort_unstable();
            assert_eq!(ordinals, (0..of).collect::<Vec<_>>(), "{function} holds {of} copies: one site each");
        }
    }

    #[test]
    fn another_cameras_snapshot_is_left_alone() {
        let _t = TABLE.lock().unwrap();
        forget();
        let (snapshot, place, item) = (0x9600_0000, 0x9600_1000, 0x9600_2000);
        let game = world(snapshot, place, item, 2.0);
        apply(item, snapshot, place, ROUND.load(Ordering::Relaxed));
        assert_eq!(picked(item), game, "a snapshot no camera zero's projection built");
    }

    /// [`pick`] in the activation now.
    fn pick_now(held: Option<Held>, item: u64, loaded: f32, read: Read) -> Pick {
        pick(held, item, loaded, read, ROUND.load(Ordering::Relaxed))
    }

    #[test]
    fn a_pick_takes_the_steady_value_only_for_the_item_held_and_the_games_own_value() {
        let _t = TABLE.lock().unwrap();
        let held = Held {
            round: ROUND.load(Ordering::Relaxed),
            item: 0x9900_0050,
            game_size: 0.25f32.to_bits(),
            game_depth: (-8.0f32).to_bits(),
            size: 0.2,
            depth: Some(-10.0),
        };
        assert_eq!(pick_now(Some(held), held.item, 0.25, Read::Size), Pick::Steady(0.2));
        assert_eq!(pick_now(Some(held), held.item, -8.0, Read::Depth), Pick::Steady(-10.0));
        assert_eq!(pick_now(Some(held), held.item + 0x60, 0.25, Read::Size), Pick::Game, "another item");
        assert_eq!(pick_now(Some(held), held.item, 0.3, Read::Size), Pick::Missed, "not the size its site worked from");
        assert_eq!(
            pick_now(Some(held), held.item, -8.5, Read::Depth),
            Pick::Missed,
            "not the depth its site worked from"
        );
        assert_eq!(pick_now(None, held.item, 0.25, Read::Size), Pick::Game, "nothing held: another view's model");
        let behind = Held { game_depth: 4.0f32.to_bits(), depth: None, ..held };
        assert_eq!(
            pick_now(Some(behind), held.item, 4.0, Read::Depth),
            Pick::Game,
            "behind the plane: the game's depth"
        );
        assert_eq!(pick_now(Some(behind), held.item, 0.25, Read::Size), Pick::Steady(0.2));
        let before = Held { round: held.round.wrapping_sub(1), ..held };
        assert_eq!(
            pick_now(Some(before), held.item, 0.25, Read::Size),
            Pick::Game,
            "held before the setting last turned on"
        );
    }

    #[test]
    fn values_worked_out_in_the_last_activation_reach_no_pick() {
        let _t = TABLE.lock().unwrap();
        let (snapshot, place, item) = (0x9e00_0000, 0x9e00_1000, 0x9e00_2000);
        let own = 1.0 / (25.0 * DEG).tan();
        let old = forget();
        let game = world(snapshot, place, item, own * 0.5);
        // (a worker inside a site as the setting turns off and on again: it finishes with the old activation's values)
        apply_with(item, snapshot, place, own, old);
        retire();
        let round = forget();
        let (depth, size) = item_now(item);
        assert_eq!(pick(HELD.get(), item, size, Read::Size, round), Pick::Game, "a size held from the last activation");
        assert_eq!(
            pick(HELD.get(), item, depth, Read::Depth, round),
            Pick::Game,
            "a depth held from the last activation"
        );
        assert_eq!(picked(item), game);
        built_by(snapshot, 0x9000_0c00, Some((0x9000_0c00, ANGLE)), round);
        apply(item, snapshot, place, old);
        assert_eq!(HELD.get(), None, "a site of the last activation, reached late, holds nothing");
        forget();
    }

    #[test]
    fn a_site_that_leaves_a_model_alone_lets_go_of_the_one_before() {
        let _t = TABLE.lock().unwrap();
        forget();
        let (snapshot, place, item) = (0x9a00_0000, 0x9a00_1000, 0x9a00_2000);
        world(snapshot, place, item, 2.0);
        HELD.set(Some(Held {
            round: ROUND.load(Ordering::Relaxed),
            item,
            game_size: 0,
            game_depth: 0,
            size: 1.0,
            depth: None,
        }));
        apply(item, snapshot, place, ROUND.load(Ordering::Relaxed));
        assert_eq!(HELD.get(), None, "another camera's model: the picks read the game's values");
    }

    #[test]
    fn each_pick_site_names_the_registers_its_table_entry_uses() {
        let table = include_str!("../sites.toml");
        let rows = rows();
        let picks: Vec<_> = rows.iter().filter(|(n, ..)| n.starts_with("lod.pick")).collect();
        assert_eq!(picks.len(), READS.len(), "a row for each of READS and no other");
        for (name, item, offset, value, read) in READS {
            let site = table.split("[[site]]").find(|s| s.contains(&format!("name = \"{name}\""))).expect(name);
            let args = site.lines().find(|l| l.starts_with("args = ")).expect(name);
            assert_eq!(args, format!("args = [\"x{item}:ptr:item\", \"s{value}:f32:value\"]"), "{name}");
            let field = if read == Read::Size { ITEM_SIZE } else { ITEM_DEPTH };
            assert_eq!(name.contains("Size"), read == Read::Size, "{name}");
            // (the guard's third word is the load itself, `ldr s<value>, [x<item>, #<offset + field>]`, and the site is
            // after it: at the guard's offset + 8)
            assert!(site.contains("at = \"after\""), "{name}");
            let hex = |key: &str| -> u64 {
                let at =
                    site.find(&format!("{key} = 0x")).unwrap_or_else(|| panic!("{name}: no {key}")) + key.len() + 5;
                let digits: String = site[at..].chars().take_while(char::is_ascii_hexdigit).collect();
                u64::from_str_radix(&digits, 16).unwrap()
            };
            let guard = site.lines().find(|l| l.starts_with("guards = ")).expect(name);
            let words: Vec<u32> = guard
                .split("signature = \"")
                .nth(1)
                .and_then(|w| w.split('"').next())
                .map(|w| w.split(' ').map(|x| u32::from_str_radix(x, 16).unwrap()).collect())
                .expect(name);
            let ldr = 0xbd40_0000 | (((offset + field) / 4) as u32) << 10 | (item as u32) << 5 | value as u32;
            assert_eq!(words[2], ldr, "{name}: the guard's load is not ldr s{value}, [x{item}, #{}]", offset + field);
            let builds = site.lines().find(|l| l.starts_with("builds.e0f3ccfa")).expect(name);
            let site_at =
                u64::from_str_radix(builds.split("offset = 0x").nth(1).unwrap().split(' ').next().unwrap(), 16);
            assert_eq!(site_at.unwrap(), hex("offset") + 8, "{name}: the site is the load's, the guard's third word");
        }
    }

    #[test]
    fn each_inline_site_names_the_registers_its_table_entry_uses() {
        let table = include_str!("../sites.toml");
        for (name, item, _, snapshot, place) in INLINE {
            let site = table.split("[[site]]").find(|s| s.contains(&format!("name = \"{name}\""))).expect(name);
            let args = site.lines().find(|l| l.starts_with("args = ")).expect(name);
            let want = format!("args = [\"x{item}:ptr:item\", \"x{snapshot}:ptr:snapshot\", \"x{place}:ptr:place\"]");
            assert_eq!(args, want, "{name}");
        }
    }
}
