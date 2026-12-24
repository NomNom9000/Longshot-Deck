//! The objects' rules, single-threaded and under contention. The tests run at once in one process and share the table
//! and the cache, as the game's threads do: each takes its own range of guest addresses.

use crate::ffi::*;
use crate::hooks::testing::{fresh, marks};
use crate::table::{self, Kind, testing};
use std::cell::RefCell;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64};
use std::sync::{Arc, Barrier, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// A range of 16 MiB of guest addresses no other test uses.
fn keys() -> u64 {
    CACHE_HELD.with_borrow_mut(|held| {
        if held.is_none() {
            *held = Some(Box::new(CACHE_TESTS.read().unwrap_or_else(|e| e.into_inner())));
        }
    });
    static NEXT: AtomicU64 = AtomicU64::new(0x10_0000_0000);
    NEXT.fetch_add(0x100_0000, Relaxed)
}

/// The lookup cache is the process's, and any test's new object may evict another's entry. A test that asserts an
/// address is in the cache holds this alone (`alone_in_the_cache`, its first line); every other test shares it, from
/// its first `keys()` until its thread ends or its next test begins.
static CACHE_TESTS: RwLock<()> = RwLock::new(());

thread_local! {
    /// The calling thread's hold of `CACHE_TESTS`, shared or alone.
    static CACHE_HELD: RefCell<Option<Box<dyn std::any::Any>>> = const { RefCell::new(None) };
}

/// No other test makes an object until the calling test's thread ends: what it puts in the cache stays there.
fn alone_in_the_cache() {
    CACHE_HELD.with_borrow_mut(|held| {
        *held = None; // (a shared hold an earlier test left on this thread, were the tests run on one)
        *held = Some(Box::new(CACHE_TESTS.write().unwrap_or_else(|e| e.into_inner())));
    });
}

/// Held by the tests that move the graves' clock and the one that needs a tombstone to keep its address meanwhile.
static GRAVES: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn graves() -> std::sync::MutexGuard<'static, ()> {
    GRAVES.lock().unwrap_or_else(|e| e.into_inner())
}

fn lock(key: u64, me: u64) -> i32 {
    // SAFETY: no guest word; `me` as `called_as!` says.
    unsafe { hos_sync_mutex_lock(key, std::ptr::null_mut(), 0, 0, me, 0) }
}

fn unlock(key: u64, me: u64) {
    // SAFETY: no guest word; `me` as `called_as!` says.
    unsafe { hos_sync_mutex_unlock(key, std::ptr::null_mut(), 0, 0, me) };
}

/// The other functions that take the calling thread, under their own names (a module's own function comes before a
/// glob import's, so the tests below call these): `me` is a name the test gives a thread, a small number.
macro_rules! called_as {
    ($($name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {$(
        fn $name($($arg: $ty),*) $(-> $ret)? {
            // SAFETY: `me` names a thread of the test's; the tests' host reads nothing through it (`hooks::stuck`).
            unsafe { crate::ffi::$name($($arg),*) }
        }
    )*};
}
called_as! {
    hos_sync_mutex_try_lock(key: u64, me: u64) -> i32;
    hos_sync_mutex_held(key: u64, me: u64) -> i32;
    hos_sync_cv_wait(key: u64, mutex: u64, me: u64, timeout_ns: i64) -> i32;
    hos_sync_rw_read(key: u64, me: u64, try_only: i32) -> i32;
    hos_sync_rw_write(key: u64, me: u64, try_only: i32) -> i32;
    hos_sync_rw_unwrite(key: u64, me: u64);
    hos_sync_rw_write_held(key: u64, me: u64) -> i32;
}

/// LockMutex and UnlockMutex with the mutex's guest word, in `HOS_MUTEX_GUEST_ID`'s `mode` (1 or 2), as the host
/// calls them: the number it read in the word, and the word for its own store (`hooks::testing::store_word`).
fn lock_word(key: u64, word: &AtomicU32, mode: i32, me: u64) -> i32 {
    // SAFETY: the word is the test's own, alive for the call, for the tests' store; `me` as `called_as!` says.
    unsafe { hos_sync_mutex_lock(key, word.as_ptr(), word.load(Relaxed), mode, me, 0) }
}

fn unlock_word(key: u64, word: &AtomicU32, mode: i32, me: u64) {
    // SAFETY: the word is the test's own, alive for the call, for the tests' store; `me` as `called_as!` says.
    unsafe { hos_sync_mutex_unlock(key, word.as_ptr(), word.load(Relaxed), mode, me) };
}

/// `f` on `n` threads, each given its number from 1 (a thread's name to the mutexes), all started together.
fn threads(n: u64, f: impl Fn(u64) + Send + Sync + 'static) {
    let f = Arc::new(f);
    let start = Arc::new(Barrier::new(n as usize));
    let all: Vec<_> = (1..=n)
        .map(|me| {
            let (f, start) = (f.clone(), start.clone());
            thread::spawn(move || {
                start.wait();
                f(me);
            })
        })
        .collect();
    for t in all {
        t.join().expect("a test thread panicked");
    }
}

/// Waits (at most 10 s) until `done`.
fn until(done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "still waiting after 10 s");
        thread::yield_now();
    }
}

// ---- mutex -----------------------------------------------------------------------------------------------------------
#[test]
fn mutex_is_recursive_for_its_owner_and_closed_to_others() {
    let m = keys();
    hos_sync_init(m, Kind::Mutex as u32);
    assert_eq!(hos_sync_mutex_held(m, 1), 0);
    assert_eq!(lock(m, 1), 0);
    assert_eq!(lock(m, 1), 0);
    assert_eq!(hos_sync_mutex_try_lock(m, 1), 1);
    assert_eq!(hos_sync_mutex_held(m, 1), 1);
    assert_eq!(hos_sync_mutex_held(m, 2), 0);
    assert_eq!(hos_sync_mutex_try_lock(m, 2), 0);
    unlock(m, 2); // (not the owner: nothing)
    unlock(m, 1);
    unlock(m, 1);
    assert_eq!(hos_sync_mutex_try_lock(m, 2), 0, "held once more");
    unlock(m, 1);
    assert_eq!(hos_sync_mutex_held(m, 1), 0);
    assert_eq!(hos_sync_mutex_try_lock(m, 2), 1);
    unlock(m, 2);
}

#[test]
fn mutex_made_on_first_use() {
    let m = keys();
    assert_eq!(hos_sync_mutex_try_lock(m, 1), 1);
    assert_eq!(hos_sync_mutex_try_lock(m, 2), 0);
    unlock(m, 1);
}

#[test]
fn mutex_lock_says_when_it_waited_for_another_owner() {
    let m = keys();
    assert_eq!(lock(m, 1), 0);
    let waiter = thread::spawn(move || {
        let said = lock(m, 2);
        unlock(m, 2);
        said
    });
    until(|| table::obj(m, Kind::Mutex).waiters.load(SeqCst) == 1);
    unlock(m, 1);
    assert_eq!(waiter.join().unwrap(), 1);
}

#[test]
fn mutex_excludes_across_eight_threads() {
    const ROUNDS: u64 = 20_000;
    let m = keys();
    let inside = Arc::new(AtomicU32::new(0));
    let total = Arc::new(AtomicU64::new(0));
    let (i, t) = (inside.clone(), total.clone());
    threads(8, move |me| {
        for round in 0..ROUNDS {
            // (a lock, a try, a recursive lock in turn)
            if round % 3 == 1 {
                while hos_sync_mutex_try_lock(m, me) == 0 {
                    thread::yield_now();
                }
            } else {
                lock(m, me);
            }
            if round % 3 == 2 {
                lock(m, me);
                unlock(m, me);
            }
            assert_eq!(i.fetch_add(1, SeqCst), 0, "two threads in the mutex");
            // (not an atomic add: a second thread inside would lose one)
            t.store(t.load(Relaxed) + 1, Relaxed);
            i.fetch_sub(1, SeqCst);
            unlock(m, me);
        }
    });
    assert_eq!(total.load(Relaxed), 8 * ROUNDS);
    let o = table::obj(m, Kind::Mutex);
    assert_eq!((o.owner.load(SeqCst), o.waiters.load(SeqCst)), (0, 0));
}

#[test]
fn mutex_number_is_kept_in_its_guest_word() {
    let m = keys();
    let word = AtomicU32::new(0xdead_beef); // (the game's bytes: never taken for a number)
    fresh(&word);
    lock_word(m, &word, 2, 1);
    let o = table::obj(m, Kind::Mutex);
    assert_eq!((word.load(Relaxed), marks(&word)), (o.id(), 1), "written, and its page marked");
    unlock_word(m, &word, 2, 1);
    assert_eq!(marks(&word), 1, "the word names the mutex now: not written again");
    // (another mutex's number in the word: checked against the address, not taken)
    let other = keys();
    lock(other, 2);
    word.store(table::obj(other, Kind::Mutex).id(), Relaxed);
    lock_word(m, &word, 2, 1);
    assert_eq!((word.load(Relaxed), marks(&word)), (o.id(), 2));
    assert_eq!(o.owner.load(SeqCst), 1);
    assert_eq!(table::obj(other, Kind::Mutex).owner.load(SeqCst), 2);
    // (finalized: the number no longer names a mutex of that address)
    hos_sync_drop(m);
    lock_word(m, &word, 2, 3);
    assert_eq!(table::obj(m, Kind::Mutex).owner.load(SeqCst), 3, "the mutex made again, not the dead one's state");
}

/// The page of a guest word the lookup writes is marked before the lock waits for the mutex's owner: a capture of
/// the page taken during that wait must see the mark (host/nn_os_sync.c's obj_by_word marks at its store too).
#[test]
fn mutex_guest_word_is_marked_before_the_lock_waits() {
    for mode in [1, 2] {
        let m = keys();
        let word = Arc::new(AtomicU32::new(0));
        fresh(&word);
        assert_eq!(lock(m, 1), 0); // (no word yet: the next lock is its first write)
        let w = word.clone();
        let waiter = thread::spawn(move || {
            let waited = lock_word(m, &w, mode, 2);
            unlock_word(m, &w, mode, 2);
            waited
        });
        let o = table::obj(m, Kind::Mutex);
        until(|| o.waiters.load(SeqCst) == 1);
        assert_eq!(o.owner.load(SeqCst), 1, "the waiter is asleep behind the owner");
        assert_eq!((word.load(Relaxed), marks(&word)), (o.id(), 1), "mode {mode}: stored and marked while it waits");
        unlock(m, 1);
        assert_eq!(waiter.join().unwrap(), 1);
        assert_eq!(marks(&word), 1);
    }
}

/// `HOS_MUTEX_GUEST_ID`'s two orders: =2 asks the guest word before the cache, =1 the cache before the word. A word
/// that names the mutex answers a =2 lookup with the cache left as it was; a =1 lookup misses the cache first, takes
/// the word's object and puts it in the cache, and a =1 hit still sets a word that differs.
#[test]
fn mutex_lookup_order_follows_the_guest_word_mode() {
    alone_in_the_cache();
    let m = keys();
    let word = AtomicU32::new(0);
    fresh(&word);
    lock_word(m, &word, 2, 1);
    unlock_word(m, &word, 2, 1);
    let o = table::obj(m, Kind::Mutex);
    assert_eq!((word.load(Relaxed), marks(&word)), (o.id(), 1));
    // (=2: the word first)
    testing::uncache(m);
    lock_word(m, &word, 2, 1);
    unlock_word(m, &word, 2, 1);
    assert!(!testing::cached(m, Kind::Mutex), "=2: the word answered, the cache was not asked");
    assert_eq!(marks(&word), 1);
    // (=1: the cache first, the word where it misses)
    lock_word(m, &word, 1, 1);
    assert!(testing::cached(m, Kind::Mutex), "=1: the cache was asked first, missed, and has the word's object now");
    assert_eq!((o.owner.load(SeqCst), marks(&word)), (1, 1), "the word's object, and the word as it was");
    unlock_word(m, &word, 1, 1);
    // (=1, a hit: the word is read after it all the same, and set where it differs; =2 leaves a hit's word alone
    // only because the word itself answered)
    word.store(0, Relaxed);
    lock_word(m, &word, 1, 2);
    assert_eq!((word.load(Relaxed), marks(&word), o.owner.load(SeqCst)), (o.id(), 2, 2));
    unlock_word(m, &word, 1, 2);
    // (=1 and a word that names another address's mutex, the cache empty: not taken, as with =2)
    let other = keys();
    lock(other, 3);
    word.store(table::obj(other, Kind::Mutex).id(), Relaxed);
    testing::uncache(m);
    lock_word(m, &word, 1, 2);
    assert_eq!((word.load(Relaxed), marks(&word), o.owner.load(SeqCst)), (o.id(), 3, 2));
    assert_eq!(table::obj(other, Kind::Mutex).owner.load(SeqCst), 3);
}

// ---- condition variable ----------------------------------------------------------------------------------------------
#[test]
fn cv_signal_with_no_waiter_changes_nothing() {
    let cv = keys();
    hos_sync_cv_signal(cv);
    hos_sync_cv_broadcast(cv);
    let m = cv + 0x100;
    lock(m, 1);
    let start = Instant::now();
    assert_eq!(hos_sync_cv_wait(cv, m, 1, 30_000_000), 0, "an earlier signal is not kept for a later wait");
    assert!(start.elapsed() >= Duration::from_millis(29));
    unlock(m, 1);
}

#[test]
fn cv_timed_wait_gives_the_mutex_back_with_its_count() {
    let cv = keys();
    let m = cv + 0x100;
    lock(m, 1);
    lock(m, 1);
    assert_eq!(hos_sync_cv_wait(cv, m, 1, 0), 0, "no time: out at once");
    assert_eq!(hos_sync_cv_wait(cv, m, 1, 5_000_000), 0);
    let o = table::obj(m, Kind::Mutex);
    assert_eq!((o.owner.load(SeqCst), o.count.load(Relaxed)), (1, 2));
    assert_eq!(table::obj(cv, Kind::Cond).cv_waiting.load(SeqCst), 0, "every waiter counted out");
    unlock(m, 1);
    unlock(m, 1);
    assert_eq!(hos_sync_mutex_try_lock(m, 2), 1);
}

#[test]
fn cv_wait_releases_the_mutex_and_a_signal_ends_it() {
    let cv = keys();
    let m = cv + 0x100;
    let ready = Arc::new(AtomicBool::new(false));
    let r = ready.clone();
    let waiter = thread::spawn(move || {
        lock(m, 2);
        while !r.load(SeqCst) {
            assert_eq!(hos_sync_cv_wait(cv, m, 2, -1), 1);
        }
        unlock(m, 2);
    });
    until(|| table::obj(cv, Kind::Cond).cv_waiting.load(SeqCst) == 1);
    lock(m, 1); // (the waiter gave it back)
    ready.store(true, SeqCst);
    hos_sync_cv_signal(cv);
    unlock(m, 1);
    waiter.join().unwrap();
}

/// Producers and consumers over one mutex and two condition variables: every item made is taken, whatever the order
/// of the signals and the waits (a lost wake-up would leave a consumer asleep with items left: the test would hang).
#[test]
fn cv_loses_no_wakeup_between_eight_threads() {
    const ITEMS: i32 = 5_000;
    let base = keys();
    let (m, not_empty, not_full) = (base, base + 0x100, base + 0x200);
    let queued = Arc::new(AtomicI32::new(0));
    let taken = Arc::new(AtomicI32::new(0));
    let (q, t) = (queued.clone(), taken.clone());
    threads(8, move |me| {
        for _ in 0..ITEMS {
            lock(m, me);
            if me % 2 == 0 {
                while q.load(Relaxed) == 4 {
                    hos_sync_cv_wait(not_full, m, me, -1);
                }
                q.store(q.load(Relaxed) + 1, Relaxed);
                hos_sync_cv_signal(not_empty);
            } else {
                while q.load(Relaxed) == 0 {
                    // (timed and untimed in turn: a timeout only looks again)
                    hos_sync_cv_wait(not_empty, m, me, if me == 1 { 2_000_000 } else { -1 });
                }
                q.store(q.load(Relaxed) - 1, Relaxed);
                t.fetch_add(1, Relaxed);
                hos_sync_cv_signal(not_full);
            }
            unlock(m, me);
        }
    });
    assert_eq!((queued.load(Relaxed), taken.load(Relaxed)), (0, 4 * ITEMS));
    for cv in [not_empty, not_full] {
        assert_eq!(table::obj(cv, Kind::Cond).cv_waiting.load(SeqCst), 0);
    }
    assert_eq!(table::obj(m, Kind::Mutex).reserved.load(SeqCst), 0, "every reservation taken or given back");
}

#[test]
fn cv_broadcast_wakes_every_waiter() {
    let cv = keys();
    let m = cv + 0x100;
    let go = Arc::new(AtomicBool::new(false));
    let woken = Arc::new(AtomicU32::new(0));
    let (g, w) = (go.clone(), woken.clone());
    let waiters = thread::spawn(move || {
        threads(8, move |me| {
            lock(m, me);
            while !g.load(SeqCst) {
                hos_sync_cv_wait(cv, m, me, -1);
            }
            w.fetch_add(1, SeqCst);
            unlock(m, me);
        });
    });
    until(|| table::obj(cv, Kind::Cond).cv_waiting.load(SeqCst) == 8);
    lock(m, 9);
    go.store(true, SeqCst);
    hos_sync_cv_broadcast(cv);
    unlock(m, 9);
    waiters.join().unwrap();
    assert_eq!(woken.load(SeqCst), 8);
    assert_eq!(table::obj(m, Kind::Mutex).reserved.load(SeqCst), 0);
}

/// Horizon hands the mutex to the waiter a signal wakes: the signaller that unlocks and locks again at once does not
/// get it back first.
#[test]
fn cv_signal_reserves_the_mutex_for_the_waiter_it_wakes() {
    let cv = keys();
    let m = cv + 0x100;
    let has_it = Arc::new(AtomicBool::new(false));
    let (release, released) = mpsc::channel::<()>();
    let h = has_it.clone();
    let waiter = thread::spawn(move || {
        lock(m, 2);
        hos_sync_cv_wait(cv, m, 2, -1);
        h.store(true, SeqCst);
        released.recv().unwrap();
        unlock(m, 2);
    });
    until(|| table::obj(cv, Kind::Cond).cv_waiting.load(SeqCst) == 1);
    lock(m, 1);
    hos_sync_cv_signal(cv);
    unlock(m, 1);
    while !has_it.load(SeqCst) {
        assert_eq!(hos_sync_mutex_try_lock(m, 1), 0, "the signaller took the mutex owed to the waiter");
    }
    release.send(()).unwrap();
    waiter.join().unwrap();
    assert_eq!(hos_sync_mutex_try_lock(m, 1), 1);
    unlock(m, 1);
}

// ---- events ----------------------------------------------------------------------------------------------------------
#[test]
fn manual_event_stays_signaled_until_cleared() {
    let e = keys();
    hos_sync_event_init(e, 0, 0);
    assert_eq!(hos_sync_event_wait(e, 0, 1), 0);
    assert_eq!(hos_sync_event_signal(e), 1);
    assert_eq!(hos_sync_event_signal(e), 0, "signaled already: nothing changed");
    assert_eq!(hos_sync_event_wait(e, 0, 0), 1);
    assert_eq!(hos_sync_event_wait(e, 0, 1), 1);
    assert_eq!(hos_sync_event_peek(e), 1);
    hos_sync_event_clear(e);
    assert_eq!(hos_sync_event_wait(e, 0, 1), 0);
    hos_sync_event_init(e, 1, 0);
    assert_eq!(hos_sync_event_wait(e, 0, 1), 1, "initialized signaled");
}

#[test]
fn auto_clear_event_is_claimed_once() {
    let e = keys();
    hos_sync_event_init(e, 1, 1);
    assert_eq!(hos_sync_event_wait(e, 0, 0), 1);
    assert_eq!(hos_sync_event_wait(e, 0, 1), 0, "the wait cleared it");
    assert_eq!(hos_sync_event_signal(e), 1);
    assert_eq!(hos_sync_event_peek(e), 1);
    assert_eq!(hos_sync_event_peek(e), 0);
    hos_sync_event_signal(e);
    hos_sync_event_clear(e);
    assert_eq!(hos_sync_event_wait(e, 0, 1), 0);
}

#[test]
fn event_timed_wait_runs_out_and_a_signal_ends_a_wait() {
    let e = keys();
    hos_sync_event_init(e, 0, 1);
    let start = Instant::now();
    assert_eq!(hos_sync_event_wait(e, 30_000_000, 0), 0);
    assert!(start.elapsed() >= Duration::from_millis(29));
    assert_eq!(table::obj(e, Kind::Event).waiters.load(SeqCst), 0);
    let waiter = thread::spawn(move || (hos_sync_event_wait(e, 0, 0), hos_sync_event_wait(e, 10_000_000_000, 0)));
    until(|| table::obj(e, Kind::Event).waiters.load(SeqCst) == 1);
    hos_sync_event_signal(e);
    until(|| hos_sync_event_signal(e) == 1); // (the second wait's: once the first claimed its own)
    assert_eq!(waiter.join().unwrap(), (1, 1));
    assert_eq!(hos_sync_event_wait(e, i64::MAX, 1), 0, "a try with a huge time does not wait");
}

/// The race of #4445: a thread clears an event, looks for work with an ordinary load and would wait on finding none, while
/// another adds work and signals. A look that found nothing leaves the event signaled, or that wait sleeps with work
/// there. Each round is one such race, over an event signaled already and one that is not in turn. An ordered clear
/// cannot fail it. One that is still on its way out of the processor during the look fails some rounds, by chance; what
/// makes them likely: the clear waits behind stores to lines the other thread has just written, and the signal's
/// distance varies. (The object's own functions, not `ffi`'s: a debug build's lookup is slow enough to hide the race.)
#[test]
fn event_clear_keeps_the_signal_of_work_not_seen() {
    use crate::prim::{event_clear, event_peek, event_signal};
    use std::sync::atomic::Ordering::{Acquire, Release};
    const ROUNDS: u64 = 100_000;
    const MOST: Duration = Duration::from_secs(2); // (few cores, or busy ones: fewer rounds)
    /// (a cache line of its own, and the one a processor may fetch with it)
    #[repr(align(128))]
    struct Line<T>(T);
    /// Both threads go on once both have come to `step`. (Loads and stores alone: an atomic update would push the clear
    /// out.)
    fn meet(mine: &AtomicU64, other: &AtomicU64, step: u64) {
        mine.store(step, Release);
        let mut looks = 0u32;
        while other.load(Acquire) < step {
            looks = looks.wrapping_add(1);
            if looks.is_multiple_of(4096) { thread::yield_now() } else { std::hint::spin_loop() }
        }
    }
    let key = keys();
    hos_sync_event_init(key, 0, 0);
    let e = table::obj(key, Kind::Event);
    let (Line(clearer), Line(signaler)) = (&Line(AtomicU64::new(0)), &Line(AtomicU64::new(0)));
    let (Line(work), Line(stop)) = (&Line(AtomicU64::new(0)), &Line(AtomicBool::new(false)));
    let far = &std::sync::Mutex::new([0u8; 4096]);
    let lost = thread::scope(|s| {
        s.spawn(move || {
            for round in 1..=ROUNDS {
                if round % 2 == 0 {
                    event_signal(e);
                } else {
                    event_clear(e);
                }
                far.lock().unwrap().fill(1);
                meet(signaler, clearer, round * 4);
                meet(signaler, clearer, round * 4 + 1);
                for _ in 0..round / 2 % 32 {
                    std::hint::spin_loop();
                }
                work.store(round, Relaxed);
                event_signal(e);
                meet(signaler, clearer, round * 4 + 2);
                meet(signaler, clearer, round * 4 + 3);
                if stop.load(Relaxed) {
                    return;
                }
            }
        });
        // (a round lost is asserted after both threads: a panic here would leave the other one at a meeting)
        let end = Instant::now() + MOST;
        for round in 1..=ROUNDS {
            meet(clearer, signaler, round * 4);
            let mut far = far.lock().unwrap();
            work.load(Relaxed); // (its line here already, so the look does not wait for it)
            meet(clearer, signaler, round * 4 + 1);
            far.fill(0);
            event_clear(e);
            let found = work.load(Relaxed) == round;
            meet(clearer, signaler, round * 4 + 2);
            drop(far);
            let lost = !found && !event_peek(e);
            let last = lost || (round % 64 == 0 && Instant::now() >= end);
            stop.store(last, Relaxed);
            meet(clearer, signaler, round * 4 + 3);
            if last {
                return lost.then_some(round);
            }
        }
        None
    });
    assert_eq!(lost, None, "the round whose look found no work and whose signal was then gone");
}

/// Eight threads wait on one auto-clear event: each signal wakes exactly one wait, and none is lost.
#[test]
fn auto_clear_event_gives_each_signal_to_one_of_eight_waiters() {
    const SIGNALS: u32 = 2_000;
    let base = keys();
    let (e, ack) = (base, base + 0x100);
    hos_sync_event_init(e, 0, 1);
    hos_sync_sema_init(ack, 0, 0);
    let stop = Arc::new(AtomicBool::new(false));
    let claimed = Arc::new(AtomicU32::new(0));
    let (s, c) = (stop.clone(), claimed.clone());
    let waiters = thread::spawn(move || {
        threads(8, move |me| {
            loop {
                // (untimed and timed waits in turn)
                if hos_sync_event_wait(e, if me % 2 == 0 { 0 } else { 1_000_000 }, 0) == 0 {
                    continue;
                }
                if s.load(SeqCst) {
                    hos_sync_event_signal(e); // (the stop goes on to the next)
                    return;
                }
                c.fetch_add(1, SeqCst);
                hos_sync_sema_release(ack, 1);
            }
        });
    });
    for _ in 0..SIGNALS {
        assert_eq!(hos_sync_event_signal(e), 1, "the last signal was claimed before this one");
        hos_sync_sema_acquire(ack);
    }
    assert_eq!(claimed.load(SeqCst), SIGNALS);
    stop.store(true, SeqCst);
    hos_sync_event_signal(e);
    waiters.join().unwrap();
}

/// WaitAny is the host's (host/nn_os_sync.c): it polls each holder's object under its own lock, and sleeps until a
/// signal that changed something pokes it. Its two ends here: the poll claims an auto-clear event once and leaves a
/// manual one and a semaphore's count, and a signal says when it changed something.
#[test]
fn wait_any_polls_claim_one_ready_object() {
    let base = keys();
    let (auto, manual, sema) = (base, base + 0x100, base + 0x200);
    hos_sync_event_init(auto, 0, 1);
    hos_sync_event_init(manual, 0, 0);
    hos_sync_sema_init(sema, 0, 2);
    let poll = move || {
        [hos_sync_event_peek(auto), hos_sync_event_peek(manual), hos_sync_sema_ready(sema)].iter().position(|r| *r == 1)
    };
    assert_eq!(poll(), None);
    // (the host's poke: a count of the changes, which a sleeping WaitAny wakes on)
    let pokes = Arc::new(AtomicU32::new(0));
    let p = pokes.clone();
    let signaller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(10));
        hos_sync_sema_release(sema, 1);
        p.fetch_add(1, SeqCst);
        if hos_sync_event_signal(manual) == 1 {
            p.fetch_add(1, SeqCst);
        }
        if hos_sync_event_signal(auto) == 1 {
            p.fetch_add(1, SeqCst);
        }
    });
    until(|| pokes.load(SeqCst) == 3);
    signaller.join().unwrap();
    assert_eq!(poll(), Some(0), "the first ready holder");
    assert_eq!(poll(), Some(1), "the auto-clear event was claimed by the poll that found it");
    assert_eq!(poll(), Some(1), "a manual event stays ready");
    hos_sync_event_clear(manual);
    assert_eq!(poll(), Some(2), "a poll takes nothing from a semaphore");
    assert_eq!(hos_sync_sema_acquire_for(sema, 0), 1);
    assert_eq!(poll(), None);
}

// ---- the spin before a wait sleeps -----------------------------------------------------------------------------------
/// The counter's rate is kept only from two or more measures that agree within 5 %; a spin on it ends at its length, or as
/// soon as a look finds the thread on another processor or the counter behind where the spin began.
#[test]
fn spin_clock_rate_and_end() {
    use crate::prim::{agreed_rate, tsc_reached};
    assert_eq!(agreed_rate([Some(2.0), Some(3.0), Some(4.0)]), None, "far apart");
    assert!(agreed_rate([Some(3.0), Some(3.0), Some(3.09)]).is_some_and(|r| (r - 3.03).abs() < 1e-9), "3 % apart");
    assert_eq!(agreed_rate([Some(3.0), None, Some(3.0)]), Some(3.0));
    assert_eq!(agreed_rate([Some(3.0), Some(3.0), Some(3.2)]), None, "6 % apart");
    assert_eq!(agreed_rate([Some(3.0), None, None]), None, "one kept");
    assert_eq!(agreed_rate([Some(3.0), Some(f64::INFINITY), Some(0.0)]), None);
    assert!(!tsc_reached(100, 50, 2, (149, 2)));
    assert!(tsc_reached(100, 50, 2, (150, 2)));
    assert!(tsc_reached(100, 50, 2, (101, 3)), "moved");
    assert!(tsc_reached(100, 50, 2, (99, 2)), "behind its start: never a wrap to a long spin");
    assert!(tsc_reached(u64::MAX - 10, 50, 2, (5, 2)));
}

/// A measured rate is stored and read back, and a spin given a rate ends on the counter, by that rate's ticks, and one given
/// none at an `Instant`; where this process's calibration stored a rate, its spins end on the counter.
#[cfg(target_arch = "x86_64")]
#[test]
fn spin_clock_rate_stored_and_used() {
    use crate::prim::{SpinEnd, install_rate, rate_in, tsc_per_ns};
    let cell = std::sync::atomic::AtomicU64::new(0);
    install_rate(&cell, None);
    assert_eq!(rate_in(&cell), None);
    install_rate(&cell, Some(3.0));
    assert_eq!(rate_in(&cell), Some(3.0));
    use std::arch::x86_64::__cpuid;
    if __cpuid(0x8000_0000).eax >= 0x8000_0001 && __cpuid(0x8000_0001).edx & 1 << 27 != 0 {
        // (RDTSCP read only where CPUID has it, as calibrate_tsc asks)
        assert!(matches!(SpinEnd::after_at(1000, rate_in(&cell)), SpinEnd::Tsc { ticks: 3000, .. }));
    }
    assert!(matches!(SpinEnd::after_at(1000, None), SpinEnd::At(_)));
    crate::prim::calibrate_tsc();
    assert_eq!(matches!(SpinEnd::after(1000), SpinEnd::Tsc { .. }), tsc_per_ns().is_some());
}

/// Where the spin runs on the time-stamp counter, its rate counts time as `Instant` does (a tenth either way). A measure
/// the thread was moved to another processor in the middle of is taken again (Windows moves even a lone busy thread every
/// few milliseconds), up to 200 in all; one it was preempted in may be off: any of 5 kept agreeing is enough.
#[cfg(target_arch = "x86_64")]
#[test]
fn spin_clock_keeps_time() {
    crate::prim::calibrate_tsc();
    let Some(per_ns) = crate::prim::tsc_per_ns() else { return };
    let mut seen = Vec::new();
    for _ in 0..200 {
        let (start, (t0, cpu0)) = (Instant::now(), crate::prim::rdtscp());
        while start.elapsed() < Duration::from_millis(2) {
            std::hint::spin_loop();
        }
        let ((t1, cpu1), took) = (crate::prim::rdtscp(), start.elapsed().as_nanos() as f64);
        if cpu1 != cpu0 || t1 <= t0 {
            continue; // (moved: another processor's counter)
        }
        let rate = (t1 - t0) as f64 / took;
        if (per_ns * 0.9..=per_ns * 1.1).contains(&rate) {
            return;
        }
        seen.push(rate);
        if seen.len() == 5 {
            break;
        }
    }
    panic!("no measure within a tenth of {per_ns} ticks a ns; kept, of 5 wanted: {seen:?}");
}

/// A spin that nothing ends runs its length (the tests' 20 us); one whose thread's virtual core is waited for ends after
/// its first round of looks. Both count as run out. (The longest of three: a spin moved to another processor ends early.)
#[cfg(target_arch = "x86_64")]
#[test]
fn spin_runs_its_length_unless_its_core_is_waited_for() {
    let spun = (0..3)
        .map(|_| {
            let o = table::obj(keys(), Kind::Event);
            let start = Instant::now();
            crate::prim::spin(o, || false);
            assert_eq!(o.spin_misses.load(Relaxed), 1);
            start.elapsed()
        })
        .max()
        .unwrap();
    assert!(spun >= Duration::from_micros(19), "spun {spun:?}");
    let o = table::obj(keys(), Kind::Event);
    let looks = std::cell::Cell::new(0);
    crate::hooks::testing::WAITER.set(true);
    crate::prim::spin(o, || {
        looks.set(looks.get() + 1);
        false
    });
    crate::hooks::testing::WAITER.set(false);
    assert_eq!(looks.get(), 1 + 16, "the look before the spin, then one round");
    assert_eq!(o.spin_misses.load(Relaxed), 1);
}

/// Off x86-64 a wait never spins (as the C): not one look, no miss counted.
#[cfg(not(target_arch = "x86_64"))]
#[test]
fn spin_is_x86_64_only() {
    let o = table::obj(keys(), Kind::Event);
    let looks = std::cell::Cell::new(0);
    crate::prim::spin(o, || {
        looks.set(looks.get() + 1);
        false
    });
    assert_eq!((looks.get(), o.spin_misses.load(Relaxed)), (0, 0));
}

// ---- semaphores ------------------------------------------------------------------------------------------------------
#[test]
fn semaphore_counts_between_zero_and_its_maximum() {
    let s = keys();
    hos_sync_sema_init(s, 2, 3);
    hos_sync_sema_acquire(s);
    assert_eq!(hos_sync_sema_acquire_for(s, 0), 1);
    assert_eq!(hos_sync_sema_acquire_for(s, 0), 0, "none left");
    assert_eq!(hos_sync_sema_ready(s), 0);
    let start = Instant::now();
    assert_eq!(hos_sync_sema_acquire_for(s, 30_000_000), 0);
    assert!(start.elapsed() >= Duration::from_millis(29));
    hos_sync_sema_release(s, 5);
    assert_eq!(table::obj(s, Kind::Sema).state.load(SeqCst), 3, "held to its maximum");
    for _ in 0..3 {
        assert_eq!(hos_sync_sema_acquire_for(s, 1_000_000), 1);
    }
    assert_eq!(hos_sync_sema_acquire_for(s, 0), 0);
    // (no maximum)
    let free = s + 0x100;
    hos_sync_sema_init(free, 0, 0);
    hos_sync_sema_release(free, 1000);
    hos_sync_sema_release(free, i32::MAX);
    assert_eq!(table::obj(free, Kind::Sema).state.load(SeqCst), i32::MAX, "no wrap");
}

#[test]
fn semaphore_release_ends_an_acquire_and_a_timed_one() {
    let s = keys();
    hos_sync_sema_init(s, 0, 0);
    let waiters = thread::spawn(move || {
        threads(2, move |me| {
            if me == 1 {
                hos_sync_sema_acquire(s);
            } else {
                assert_eq!(hos_sync_sema_acquire_for(s, 10_000_000_000), 1);
            }
        });
    });
    until(|| table::obj(s, Kind::Sema).waiters.load(SeqCst) == 2);
    hos_sync_sema_release(s, 2);
    waiters.join().unwrap();
    assert_eq!(table::obj(s, Kind::Sema).state.load(SeqCst), 0);
}

/// Three permits among eight threads: never more than three inside, and every acquire comes back.
#[test]
fn semaphore_admits_its_count_among_eight_threads() {
    const ROUNDS: u32 = 5_000;
    let s = keys();
    hos_sync_sema_init(s, 3, 3);
    let inside = Arc::new(AtomicI32::new(0));
    let i = inside.clone();
    threads(8, move |me| {
        for round in 0..ROUNDS {
            match (me + u64::from(round)) % 3 {
                0 => hos_sync_sema_acquire(s),
                1 => while hos_sync_sema_acquire_for(s, 1_000_000) == 0 {},
                _ => {
                    while hos_sync_sema_acquire_for(s, 0) == 0 {
                        thread::yield_now();
                    }
                }
            }
            assert!(i.fetch_add(1, SeqCst) < 3, "more inside than the semaphore's count");
            i.fetch_sub(1, SeqCst);
            hos_sync_sema_release(s, 1);
        }
    });
    let o = table::obj(s, Kind::Sema);
    assert_eq!((o.state.load(SeqCst), o.waiters.load(SeqCst)), (3, 0));
}

// ---- reader/writer locks ---------------------------------------------------------------------------------------------
#[test]
fn rwlock_owner_may_read_and_relock_and_others_wait() {
    let l = keys();
    hos_sync_init(l, Kind::RwLock as u32);
    assert_eq!(hos_sync_rw_write(l, 1, 0), 1);
    assert_eq!(hos_sync_rw_write(l, 1, 1), 1, "its owner relocks");
    assert_eq!(hos_sync_rw_read(l, 1, 0), 1, "its owner reads");
    assert_eq!(hos_sync_rw_write_held(l, 1), 1);
    assert_eq!(hos_sync_rw_write_held(l, 2), 0);
    assert_eq!(hos_sync_rw_read(l, 2, 1), 0);
    assert_eq!(hos_sync_rw_write(l, 2, 1), 0);
    hos_sync_rw_unread(l);
    hos_sync_rw_unwrite(l, 2); // (not the owner: nothing)
    hos_sync_rw_unwrite(l, 1);
    assert_eq!(hos_sync_rw_read(l, 2, 1), 0, "held once more");
    hos_sync_rw_unwrite(l, 1);
    assert_eq!(hos_sync_rw_write_held(l, 1), 0);
    assert_eq!(hos_sync_rw_read(l, 2, 1), 1);
    assert_eq!(hos_sync_rw_read(l, 3, 1), 1, "readers together");
    assert_eq!(hos_sync_rw_write(l, 1, 1), 0, "no writer beside readers");
    hos_sync_rw_unread(l);
    assert_eq!(hos_sync_rw_write(l, 1, 1), 0);
    hos_sync_rw_unread(l);
    hos_sync_rw_unread(l); // (no reader in: nothing)
    assert_eq!(table::obj(l, Kind::RwLock).state.load(SeqCst), 0);
    assert_eq!(hos_sync_rw_write(l, 1, 1), 1);
    hos_sync_rw_unwrite(l, 1);
}

#[test]
fn rwlock_readers_hold_it_together_and_a_writer_waits_for_them() {
    let l = keys();
    let together = Arc::new(Barrier::new(5));
    let wrote = Arc::new(AtomicBool::new(false));
    let (t, w) = (together.clone(), wrote.clone());
    let readers = thread::spawn(move || {
        threads(4, move |me| {
            hos_sync_rw_read(l, me, 0);
            t.wait(); // (all four inside at once, and the test's thread with them)
            t.wait();
            assert!(!w.load(SeqCst), "a writer in beside readers");
            hos_sync_rw_unread(l);
        });
    });
    together.wait();
    let w = wrote.clone();
    let writer = thread::spawn(move || {
        hos_sync_rw_write(l, 9, 0);
        w.store(true, SeqCst);
        hos_sync_rw_unwrite(l, 9);
    });
    until(|| table::obj(l, Kind::RwLock).waiters.load(SeqCst) == 1);
    assert_eq!(hos_sync_rw_read(l, 5, 1), 1, "a reader comes in while a writer waits");
    hos_sync_rw_unread(l);
    together.wait();
    readers.join().unwrap();
    writer.join().unwrap();
    assert!(wrote.load(SeqCst));
}

/// A writer that cannot have the lock never turns a reader away. While one thread holds a read lock, writers try
/// for it without a pause, and one sleeps for it: every TryAcquireReadLock made meanwhile gets in, as it does under
/// host/nn_os_sync.c's lock, where a writer looks at the readers and takes the lock in one step. (A writer that
/// named itself owner before it looked at the readers turned these away.)
#[test]
fn rwlock_writer_that_waits_for_readers_never_turns_a_reader_away() {
    const TRIES: u32 = 200_000;
    let l = keys();
    hos_sync_init(l, Kind::RwLock as u32);
    assert_eq!(hos_sync_rw_read(l, 1, 0), 1);
    let stop = Arc::new(AtomicBool::new(false));
    let trying = Arc::new(Barrier::new(4));
    let writers: Vec<_> = (2..=4)
        .map(|me| {
            let (stop, trying) = (stop.clone(), trying.clone());
            thread::spawn(move || {
                trying.wait();
                let mut got = 0u32;
                while !stop.load(SeqCst) {
                    got += hos_sync_rw_write(l, me, 1) as u32;
                }
                got
            })
        })
        .collect();
    let sleeper = thread::spawn(move || {
        hos_sync_rw_write(l, 5, 0);
        hos_sync_rw_unwrite(l, 5);
    });
    let o = table::obj(l, Kind::RwLock);
    until(|| o.waiters.load(SeqCst) == 1);
    trying.wait();
    for n in 0..TRIES {
        assert_eq!(
            hos_sync_rw_read(l, 9, 1),
            1,
            "try {n}: a reader turned away by a writer that does not hold the lock"
        );
        assert_eq!(o.owner.load(SeqCst), 0, "a writer named itself owner beside readers");
        hos_sync_rw_unread(l); // (this wakes the sleeping writer, which tries again and sleeps again)
    }
    stop.store(true, SeqCst);
    for w in writers {
        assert_eq!(w.join().unwrap(), 0, "a writer got in beside a reader");
    }
    assert_eq!(o.state.load(SeqCst), 1, "the first reader is still the only one in");
    hos_sync_rw_unread(l);
    sleeper.join().unwrap();
    assert_eq!((o.owner.load(SeqCst), o.state.load(SeqCst), o.waiters.load(SeqCst)), (0, 0, 0));
}

/// Deterministic controlled interleaving for F1: pause a writer inside `rw_write_take` while a reader holds
/// the lock, then run `TryAcquireReadLock` on another thread while the writer is paused at that exact point.
#[test]
fn rwlock_paused_writer_attempt_does_not_reject_concurrent_reader() {
    use std::sync::mpsc;

    let l = keys();
    hos_sync_init(l, Kind::RwLock as u32);
    assert_eq!(hos_sync_rw_read(l, 1, 0), 1);
    let o = table::obj(l, Kind::RwLock);
    let (paused_tx, paused_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let writer = thread::spawn(move || {
        crate::prim::rw_test_hook::set(Some(Box::new(move || {
            let _ = paused_tx.send(());
            let _ = resume_rx.recv_timeout(Duration::from_secs(5));
        })));
        let got = hos_sync_rw_write(l, 2, 1);
        crate::prim::rw_test_hook::set(None);
        got
    });
    // Bounded wait so a regression where the writer acquires without hitting the hook fails instead of hanging.
    paused_rx.recv_timeout(Duration::from_secs(5)).expect("writer must fail to acquire and pause inside rw_write_take");
    assert_eq!(o.owner.load(SeqCst), 0, "writer must not publish speculative owner while reader holds lock");
    assert_eq!(o.state.load(SeqCst), 1, "state must still reflect only the active reader");
    assert_eq!(
        hos_sync_rw_read(l, 9, 1),
        1,
        "concurrent TryAcquireReadLock must succeed while a writer attempt is paused"
    );
    assert_eq!(o.state.load(SeqCst), 2);
    hos_sync_rw_unread(l);
    // Resume the paused writer (or dropping resume_tx on panic unblocks it cleanly) and verify it failed to acquire.
    let _ = resume_tx.send(());
    assert_eq!(writer.join().unwrap(), 0);
    hos_sync_rw_unread(l);
    assert_eq!((o.owner.load(SeqCst), o.state.load(SeqCst), o.waiters.load(SeqCst)), (0, 0, 0));
}

/// Six readers and two writers: a writer is alone, readers are never beside one, and nobody is left asleep.
#[test]
fn rwlock_excludes_writers_among_eight_threads() {
    const ROUNDS: u32 = 5_000;
    let l = keys();
    let readers = Arc::new(AtomicI32::new(0));
    let writers = Arc::new(AtomicI32::new(0));
    let (r, w) = (readers.clone(), writers.clone());
    threads(8, move |me| {
        for round in 0..ROUNDS {
            let try_only = round % 4 == 3;
            if me <= 2 {
                if hos_sync_rw_write(l, me, i32::from(try_only)) == 0 {
                    continue;
                }
                assert_eq!(w.fetch_add(1, SeqCst), 0, "two writers");
                assert_eq!(r.load(SeqCst), 0, "a reader beside a writer");
                assert_eq!(hos_sync_rw_read(l, me, 0), 1);
                hos_sync_rw_unread(l);
                w.fetch_sub(1, SeqCst);
                hos_sync_rw_unwrite(l, me);
            } else {
                if hos_sync_rw_read(l, me, i32::from(try_only)) == 0 {
                    continue;
                }
                r.fetch_add(1, SeqCst);
                assert_eq!(w.load(SeqCst), 0, "a writer beside a reader");
                r.fetch_sub(1, SeqCst);
                hos_sync_rw_unread(l);
            }
        }
    });
    let o = table::obj(l, Kind::RwLock);
    assert_eq!((o.owner.load(SeqCst), o.state.load(SeqCst), o.waiters.load(SeqCst)), (0, 0, 0));
}

// ---- the table and the cache -----------------------------------------------------------------------------------------
#[test]
fn lookup_misses_once_and_then_hits() {
    alone_in_the_cache();
    let k = keys();
    assert!(!testing::cached(k, Kind::Event));
    let o = table::obj(k, Kind::Event);
    assert!(testing::cached(k, Kind::Event));
    assert!(std::ptr::eq(o, table::obj(k, Kind::Event)));
    assert_eq!(o.key(), k);
    assert!(!testing::cached(k, Kind::Sema), "another kind is not this object");
    assert!(!testing::cached(k + 8, Kind::Event));
    assert!(std::mem::size_of::<table::Obj>() <= 256 && std::mem::align_of::<table::Obj>() == 64);
}

#[test]
fn an_address_of_another_kind_is_made_again() {
    let k = keys();
    hos_sync_event_init(k, 1, 0);
    // (the game's memory reused for a semaphore with no finalize)
    assert_eq!(hos_sync_sema_ready(k), 0, "the event's state is not the semaphore's count");
    assert!(!testing::cached(k, Kind::Event));
    assert_eq!(hos_sync_event_wait(k, 0, 1), 0, "and the event made again is new");
}

#[test]
fn an_address_finalized_and_initialized_again_is_new() {
    let _alone = graves();
    let k = keys();
    assert_eq!(hos_sync_mutex_try_lock(k, 1), 1);
    let first = table::obj(k, Kind::Mutex);
    hos_sync_drop(k);
    assert!(testing::dead(first));
    assert!(!testing::cached(k, Kind::Mutex), "a dead object is no hit");
    hos_sync_init(k, Kind::Mutex as u32);
    let again = table::obj(k, Kind::Mutex);
    assert!(std::ptr::eq(first, again), "its own memory, as it was (a stack object every frame makes no new one)");
    assert_eq!(hos_sync_mutex_try_lock(k, 2), 1, "the old owner is gone");
    unlock(k, 2);
    // (initialized again with no finalize: new all the same)
    hos_sync_event_init(k + 0x100, 1, 0);
    hos_sync_event_init(k + 0x100, 0, 1);
    assert_eq!(hos_sync_event_wait(k + 0x100, 0, 1), 0);
    // (used after its finalize with no initialize: made on first use, new)
    lock(k + 0x200, 1);
    hos_sync_drop(k + 0x200);
    assert_eq!(hos_sync_mutex_try_lock(k + 0x200, 2), 1);
    hos_sync_drop(k + 0x200);
    hos_sync_drop(k + 0x200); // (twice: nothing)
}

#[test]
fn more_objects_than_the_cache_holds_are_all_found() {
    alone_in_the_cache();
    const N: u64 = 20_000; // (the cache holds 8192)
    let base = keys();
    let key = |i: u64| base + i * 0x80; // (an array of objects: a power-of-two stride)
    let ids: Vec<u32> = (0..N)
        .map(|i| {
            hos_sync_sema_init(key(i), (i % 1000) as i32, 0);
            table::obj(key(i), Kind::Sema).id()
        })
        .collect();
    let cached = (0..N).filter(|&i| testing::cached(key(i), Kind::Sema)).count();
    assert!((4096..=8192).contains(&cached), "{cached} of {N} in the cache: the hash spreads a stride over the sets");
    for i in 0..N {
        let o = table::obj(key(i), Kind::Sema);
        assert_eq!((o.id(), o.key(), o.state.load(Relaxed)), (ids[i as usize], key(i), (i % 1000) as i32));
    }
    assert!(testing::cached(key(N - 1), Kind::Sema), "an evicted one is put back by its lookup");
}

#[test]
fn a_finalized_object_goes_to_another_address_only_after_its_wait() {
    let _alone = graves();
    const N: u64 = 2_000;
    let base = keys();
    let old: Vec<u32> = (0..N).map(|i| table::obj(base + i * 0x40, Kind::Event).id()).collect();
    for i in 0..N {
        hos_sync_drop(base + i * 0x40);
    }
    assert_eq!(testing::addresses_in(base..base + 0x80_0000), N as usize, "the tombstones keep their addresses");
    // (one made again before the wait is over is not given away)
    hos_sync_event_init(base, 1, 0);
    testing::reclaim_after(Duration::from_secs(29));
    assert_eq!(testing::addresses_in(base..base + 0x80_0000), N as usize);
    // (the wait over: a dead object's memory is a spare, and a new address takes it. The reclaim and the reuse are
    // one step under the table's lock, so no other test's new object takes the spare between them)
    let stolen = table::slot(old[1]).unwrap();
    let other = base + 0x80_0000;
    assert!(
        testing::reclaim_then_reuse(Duration::from_secs(31), old[1], other, Kind::Sema),
        "the reclaimed object was not given to the spares, or a new address did not take it"
    );
    assert_eq!(testing::addresses_in(base..base + 0x80_0000), 1, "the table does not grow with dead addresses");
    assert_eq!(hos_sync_event_wait(base, 0, 1), 1);
    // (the old address finds a new object, not the one that is the other address's now)
    assert!(std::ptr::eq(table::obj(other, Kind::Sema), stolen));
    hos_sync_sema_init(other, 7, 0);
    assert_eq!(hos_sync_event_wait(base + 0x40, 0, 1), 0);
    assert!(!std::ptr::eq(table::obj(base + 0x40, Kind::Event), stolen));
    assert_eq!((stolen.key(), stolen.state.load(Relaxed)), (other, 7));
}

/// A game loop that initializes and finalizes the same objects every frame (an event on a stack) keeps one grave an
/// object, whatever the number of frames, and no new address: the finalize itself retires what is due, and adds a
/// record only for an object that has none.
#[test]
fn addresses_finalized_and_initialized_again_keep_one_grave_each() {
    let _alone = graves(); // (a test that moves the graves' clock would give these away between two frames)
    const SLOTS: u64 = 8;
    const FRAMES: u32 = 12_000;
    let base = keys();
    let key = |i: u64| base + i * 0x40;
    let ids: Vec<u32> = (0..SLOTS).map(|i| table::obj(key(i), Kind::Event).id()).collect();
    for frame in 0..FRAMES {
        for i in 0..SLOTS {
            hos_sync_event_init(key(i), 1, 1);
            assert_eq!(table::obj(key(i), Kind::Event).id(), ids[i as usize], "frame {frame}: its own memory");
            hos_sync_drop(key(i));
        }
        assert_eq!(testing::graves_of(&ids), SLOTS as usize, "frame {frame}: one grave an object, no more");
    }
    assert_eq!(testing::addresses_in(base..base + 0x100_0000), SLOTS as usize);
    // (the frames over, and no new address made after: finalizes of addresses the table has retire them. The first,
    // 31 s on, finds each record older than its object's last finalize and keeps it 30 s more; the second gives the
    // eight to the spares)
    let more = [table::obj(key(SLOTS), Kind::Event).id(), table::obj(key(SLOTS + 1), Kind::Event).id()];
    testing::kill_after(key(SLOTS), Duration::from_secs(31));
    assert_eq!(testing::graves_of(&ids), SLOTS as usize, "finalized again since: not given away 30 s after the first");
    assert_eq!(testing::addresses_in(base..base + 0x100_0000), SLOTS as usize + 2);
    testing::kill_after(key(SLOTS + 1), Duration::from_secs(31));
    assert_eq!((testing::graves_of(&ids), testing::graves_of(&more)), (0, 1), "the eight and the first of the two");
    assert_eq!(testing::addresses_in(base..base + 0x100_0000), 1, "their addresses forgotten");
}

/// (A waiter asleep is woken by the finalize, the tests below: the one here is counted in and not yet at the object's
/// lock, or woken and not yet out.)
#[test]
fn a_condition_variable_with_a_waiter_in_is_not_given_away() {
    let _alone = graves();
    let cv = keys();
    let o = table::obj(cv, Kind::Cond);
    o.cv_waiting.fetch_add(1, SeqCst);
    hos_sync_drop(cv); // (finalized under its waiter: a misuse)
    testing::reclaim_after(Duration::from_secs(31));
    assert_eq!(testing::addresses_in(cv..cv + 1), 1, "its memory stays its address's while the waiter is in");
    o.cv_waiting.fetch_sub(1, SeqCst);
    // (looked at again 30 s on, the waiter out: given away)
    testing::reclaim_after(Duration::from_secs(31));
    assert_eq!(testing::addresses_in(cv..cv + 1), 0);
}

/// A thread in WaitConditionVariable at `cv` with the mutex `m`, as thread `me`, asleep: what the wait returned and
/// whether it came back with the mutex. Asleep: the caller has the mutex, which the wait gives back with the condition
/// variable's lock held, until it sleeps; whoever takes that lock next finds it on the condition variable.
fn cv_sleeper(cv: u64, m: u64, me: u64) -> thread::JoinHandle<(i32, i32)> {
    let o = table::obj(cv, Kind::Cond);
    let before = o.cv_waiting.load(SeqCst);
    let waiter = thread::spawn(move || {
        lock(m, me);
        let woke = hos_sync_cv_wait(cv, m, me, -1);
        let held = hos_sync_mutex_held(m, me);
        unlock(m, me);
        (woke, held)
    });
    until(|| o.cv_waiting.load(SeqCst) == before + 1);
    lock(m, 1);
    waiter
}

/// A condition variable initialized again, or finalized, under an untimed waiter (a misuse). On host/nn_os_sync.c the
/// address keeps its object, and the new one's next signal brings the old waiter out. Here the address gets another
/// object, which no signal of the old one's address reaches: the old one's waiter is woken as its object dies, comes
/// out with the mutex and counted out, and the new object's signal wakes the new object's waiter. (Left asleep, the
/// old waiter never came out: its thread, and the object it was counted in, were lost for the run.)
#[test]
fn a_condition_variable_made_again_or_finalized_wakes_its_waiter() {
    let _alone = graves(); // (the dead object is read below: not given to another test's address meanwhile)
    let cv = keys();
    let m = cv + 0x100;
    hos_sync_init(cv, Kind::Cond as u32);
    let old = table::obj(cv, Kind::Cond);
    let old_waiter = cv_sleeper(cv, m, 2);
    hos_sync_init(cv, Kind::Cond as u32);
    let new = table::obj(cv, Kind::Cond);
    assert!(!std::ptr::eq(old, new) && testing::dead(old), "made again in the memory a waiter is still in");
    unlock(m, 1);
    until(|| old_waiter.is_finished());
    assert_eq!(old_waiter.join().unwrap(), (1, 1), "the old waiter came out as woken, with the mutex");
    assert_eq!(
        (old.cv_waiting.load(SeqCst), new.cv_waiting.load(SeqCst)),
        (0, 0),
        "counted out of the object it was in"
    );
    assert_eq!(table::obj(m, Kind::Mutex).reserved.load(SeqCst), 0);
    // (the new object's signal wakes the new object's waiter, which is handed the mutex)
    let new_waiter = cv_sleeper(cv, m, 3);
    assert_eq!((old.cv_waiting.load(SeqCst), new.cv_waiting.load(SeqCst)), (0, 1));
    hos_sync_cv_signal(cv);
    unlock(m, 1);
    until(|| new_waiter.is_finished());
    assert_eq!(new_waiter.join().unwrap(), (1, 1));
    assert_eq!((new.cv_waiting.load(SeqCst), table::obj(m, Kind::Mutex).reserved.load(SeqCst)), (0, 0));
    // (finalized under its waiter: woken too)
    let waiter = cv_sleeper(cv, m, 4);
    hos_sync_drop(cv);
    unlock(m, 1);
    until(|| waiter.is_finished());
    assert_eq!(waiter.join().unwrap(), (1, 1));
    assert_eq!(new.cv_waiting.load(SeqCst), 0);
    // (a signal, and the address made again before the waiter it woke is out: the mutex the signal reserved is taken
    // by that waiter, not left reserved on a mutex nobody could lock again)
    let waiter = cv_sleeper(cv, m, 5);
    let signaled = table::obj(cv, Kind::Cond);
    hos_sync_cv_signal(cv);
    hos_sync_init(cv, Kind::Cond as u32);
    unlock(m, 1);
    until(|| waiter.is_finished());
    assert_eq!(waiter.join().unwrap(), (1, 1));
    assert_eq!((signaled.cv_waiting.load(SeqCst), table::obj(m, Kind::Mutex).reserved.load(SeqCst)), (0, 0));
    assert_eq!(hos_sync_mutex_try_lock(m, 1), 1, "the mutex is free: no reservation left on it");
    unlock(m, 1);
}

/// The waiter that looked a condition variable up and gets to it after it died or was made again (the same misuse,
/// the other order). It is counted in before it takes the object's lock: made again in place then, the count was
/// cleared under it (its way out took it below 0) and the handoff's state with it. So the memory is not made again
/// while one is counted, and a wait on an object that is dead by the time it has the lock does not sleep: nothing
/// would wake it.
#[test]
fn a_condition_variable_waiter_on_its_way_in_is_not_lost() {
    let _alone = graves(); // (the dead object is waited on below: not given to another test's address meanwhile)
    let cv = keys();
    let m = cv + 0x100;
    let mo = table::obj(m, Kind::Mutex);
    hos_sync_init(cv, Kind::Cond as u32);
    let old = table::obj(cv, Kind::Cond);
    // (counted in, not yet at the lock: the address made again gets another object, and the count stays)
    old.cv_waiting.fetch_add(1, SeqCst);
    hos_sync_init(cv, Kind::Cond as u32);
    let new = table::obj(cv, Kind::Cond);
    assert!(!std::ptr::eq(old, new) && testing::dead(old), "made again in place with a waiter counted in");
    assert_eq!((old.cv_waiting.load(SeqCst), new.cv_waiting.load(SeqCst)), (1, 0), "the count was cleared under it");
    old.cv_waiting.fetch_sub(1, SeqCst);
    // (the wait itself, untimed, on the object that died meanwhile: back at once, as woken, the mutex kept as held)
    let late = thread::spawn(move || {
        lock(m, 2);
        lock(m, 2);
        crate::prim::cv_wait(old, cv, mo, 2, -1)
    });
    until(|| late.is_finished());
    assert!(late.join().unwrap());
    assert_eq!((mo.owner.load(SeqCst), mo.count.load(Relaxed)), (2, 2), "the mutex was given back for a wait not made");
    assert_eq!(old.cv_waiting.load(SeqCst), 0);
    // (made again in place with nobody in: the same memory, and a wait on it is a wait on the new one)
    hos_sync_drop(cv);
    hos_sync_init(cv, Kind::Cond as u32);
    assert!(std::ptr::eq(table::obj(cv, Kind::Cond), new), "its own memory, nobody in it");
    assert_eq!(hos_sync_cv_wait(cv, m, 2, 1_000_000), 0, "a timed wait on the new one runs its time");
    assert_eq!((new.cv_waiting.load(SeqCst), mo.count.load(Relaxed)), (0, 2));
    unlock(m, 2);
    unlock(m, 2);
}

/// The same waiter, later still: it looked its condition variable up, and before it was counted in the address was
/// finalized and, its 30 s over, the memory given to another address, a condition variable there too. The kind alone
/// says it is live: the waiter gave its mutex back and slept on the other address's condition variable, which no signal
/// of its own address reaches (and took a wake-up meant for that one's waiters). The address is asked with the kind.
#[test]
fn a_condition_variable_waiter_does_not_sleep_on_another_address_in_its_memory() {
    let _alone = graves(); // (the graves' clock is moved, and the spare taken by name)
    let cv = keys();
    let (m, other) = (cv + 0x100, cv + 0x200);
    let mo = table::obj(m, Kind::Mutex);
    hos_sync_init(cv, Kind::Cond as u32);
    let stale = table::obj(cv, Kind::Cond);
    hos_sync_drop(cv);
    assert!(testing::reclaim_then_reuse(Duration::from_secs(31), stale.id(), other, Kind::Cond));
    assert!(std::ptr::eq(table::obj(other, Kind::Cond), stale) && !testing::dead(stale), "the other address's, live");
    // (untimed: asleep there, it would never come back)
    let late = thread::spawn(move || {
        lock(m, 2);
        crate::prim::cv_wait(stale, cv, mo, 2, -1)
    });
    until(|| late.is_finished());
    assert!(late.join().unwrap(), "back as from a spurious wake-up");
    assert_eq!((mo.owner.load(SeqCst), mo.count.load(Relaxed)), (2, 1), "the mutex was given back for a wait not made");
    assert_eq!((stale.cv_waiting.load(SeqCst), table::lock(&stale.lk).waiters_in), (0, 0), "counted in the other's");
    unlock(m, 2);
    // (the other address's own waiter still waits on it, and its signal still ends that wait)
    let waiter = cv_sleeper(other, m, 3);
    hos_sync_cv_signal(other);
    unlock(m, 1);
    assert_eq!(waiter.join().unwrap(), (1, 1));
}

/// A thread that comes to sleep on a dead object just as its address is initialized again: it takes the object's lock,
/// counts itself in and sleeps after the table's look at the counts with no lock, before the table has the lock. Only
/// the condition variable's count was looked at again with the lock, so the memory was made again under a semaphore's
/// (an event's, a mutex's) sleeper: its count kept, its state cleared, and a release of the new object woke it.
#[test]
fn an_object_a_sleeper_came_to_as_it_was_made_again_is_left_to_it() {
    let _alone = graves(); // (the dead object is read below: not given to another test's address meanwhile)
    let s = keys();
    hos_sync_sema_init(s, 0, 0);
    let old = table::obj(s, Kind::Sema);
    testing::before_remake_locks(|o| {
        o.waiters.fetch_add(1, SeqCst);
    });
    hos_sync_sema_init(s, 3, 0);
    let new = table::obj(s, Kind::Sema);
    assert!(!std::ptr::eq(old, new) && testing::dead(old), "made again in the memory a thread came to sleep on");
    assert_eq!((old.waiters.load(SeqCst), old.state.load(SeqCst)), (1, 0), "left as its sleeper has it");
    assert_eq!((new.waiters.load(SeqCst), new.state.load(SeqCst)), (0, 3));
    old.waiters.fetch_sub(1, SeqCst);
}

/// A thread asleep on an event, a semaphore, a mutex or a reader/writer lock that was finalized under it (a misuse)
/// keeps the object's memory at its address: given to another address, the sleeper would take the wake-up of the new
/// object's first signal.
#[test]
fn an_object_with_a_sleeper_on_it_is_not_given_away() {
    let _alone = graves();
    let e = keys();
    let other = e + 0x100;
    hos_sync_event_init(e, 0, 1);
    let o = table::obj(e, Kind::Event);
    let sleeper = thread::spawn(move || hos_sync_event_wait(e, 0, 0));
    until(|| o.waiters.load(SeqCst) == 1);
    hos_sync_drop(e); // (finalized under its sleeper)
    assert!(
        !testing::reclaim_then_reuse(Duration::from_secs(31), o.id(), other, Kind::Event),
        "its wait over, the object went to another address with a thread still asleep on it"
    );
    assert_eq!(testing::addresses_in(e..e + 1), 1, "its memory stays its address's while the sleeper is on it");
    // (the object's own signal, not its address's: the address has no live event to look up)
    assert!(crate::prim::event_signal(o));
    assert_eq!(sleeper.join().unwrap(), 1);
    assert_eq!(o.waiters.load(SeqCst), 0);
    // (looked at again 30 s on, the sleeper out: given away)
    assert!(testing::reclaim_then_reuse(Duration::from_secs(31), o.id(), other, Kind::Event));
    assert_eq!(testing::addresses_in(e..e + 1), 0);
}

/// An address finalized and initialized again while a thread still sleeps on its object (a misuse): the sleeper keeps
/// the object it sleeps on, still counted there, and no other address takes that memory meanwhile; the address gets
/// another object, whose release wakes its own waiter. (Made again in place, the count was cleared under the sleeper:
/// a release then woke nobody, and the sleeper's way out took the count below 0.)
#[test]
fn an_address_made_again_under_a_sleeper_gets_another_object() {
    let _alone = graves();
    let s = keys();
    let other = s + 0x100;
    hos_sync_sema_init(s, 0, 0);
    let old = table::obj(s, Kind::Sema);
    let old_sleeper = thread::spawn(move || hos_sync_sema_acquire(s));
    until(|| old.waiters.load(SeqCst) == 1);
    hos_sync_drop(s);
    hos_sync_sema_init(s, 0, 0);
    let new = table::obj(s, Kind::Sema);
    assert!(!std::ptr::eq(old, new), "made again in the memory a thread still sleeps on");
    assert_eq!((old.waiters.load(SeqCst), new.waiters.load(SeqCst)), (1, 0), "the sleeper is counted where it sleeps");
    assert!(testing::dead(old));
    // (the new semaphore's release wakes the new semaphore's waiter, and only it)
    let new_sleeper = thread::spawn(move || hos_sync_sema_acquire(s));
    until(|| new.waiters.load(SeqCst) == 1);
    hos_sync_sema_release(s, 1);
    new_sleeper.join().unwrap();
    assert_eq!((old.waiters.load(SeqCst), new.waiters.load(SeqCst), new.state.load(SeqCst)), (1, 0, 0));
    // (its wait over, the old object is no spare while its sleeper is on it)
    assert!(
        !testing::reclaim_then_reuse(Duration::from_secs(31), old.id(), other, Kind::Sema),
        "the old object went to another address with a thread still asleep on it"
    );
    // (the old object's own release, not its address's, ends the old sleeper, which counts itself out of it)
    crate::prim::sema_release(old, 1);
    old_sleeper.join().unwrap();
    assert_eq!(old.waiters.load(SeqCst), 0);
    assert!(testing::reclaim_then_reuse(Duration::from_secs(31), old.id(), other, Kind::Sema));
    assert!(std::ptr::eq(table::obj(s, Kind::Sema), new), "the address keeps the object it was given");
    assert_eq!(testing::addresses_in(s..s + 1), 1);

    // (initialized again with no finalize: the same, and the object the sleeper is on gets its grave there)
    let e = s + 0x200;
    hos_sync_event_init(e, 0, 1);
    let old = table::obj(e, Kind::Event);
    let old_sleeper = thread::spawn(move || hos_sync_event_wait(e, 0, 0));
    until(|| old.waiters.load(SeqCst) == 1);
    hos_sync_event_init(e, 0, 1);
    let new = table::obj(e, Kind::Event);
    assert!(!std::ptr::eq(old, new) && testing::dead(old));
    assert_eq!((old.waiters.load(SeqCst), testing::graves_of(&[old.id()])), (1, 1));
    assert!(crate::prim::event_signal(old));
    assert_eq!(old_sleeper.join().unwrap(), 1);
    assert_eq!((old.waiters.load(SeqCst), new.state.load(SeqCst)), (0, 0), "the old one's signal is not the new one's");
}

/// Objects finalized together (a scene unloaded) come due together, 30 s on: one look at the graves, under the
/// table's lock, gives back 64 at most, and the looks after it the rest.
#[test]
fn graves_are_given_back_64_a_look() {
    let _alone = graves();
    const N: usize = 200;
    let base = keys();
    let key = |i: usize| base + i as u64 * 0x40;
    let here = || testing::addresses_in(base..base + 0x100_0000);
    for i in 0..N {
        table::obj(key(i), Kind::Event);
    }
    for i in 0..N {
        hos_sync_drop(key(i));
    }
    assert_eq!(here(), N);
    testing::reclaim_once_after(Duration::from_secs(31));
    assert!(here() >= N - 64, "one look gave back {} of {N}", N - here());
    testing::reclaim_after(Duration::from_secs(31));
    assert_eq!(here(), 0, "the looks after it give back the rest");
}

/// Every number given and no spare (4M objects: a long run with `HOS_KEEP_DEAD_OBJECTS`): the next object is made
/// alone, with no number, as host/nn_os_sync.c makes it. The table finds it, never the cache or a guest word, and it
/// is a mutex, a condition variable or an event like any other.
#[test]
fn an_object_past_the_numbered_ones_has_no_number_and_works() {
    let _alone = graves(); // (its tombstone, below, must not be given to another test's address: a spare with no number)
    let base = keys();
    let (m, cv, e) = (base, base + 0x100, base + 0x200);
    let mo = testing::make_past_the_numbers(m, Kind::Mutex);
    let cvo = testing::make_past_the_numbers(cv, Kind::Cond);
    let eo = testing::make_past_the_numbers(e, Kind::Event);
    assert_eq!((mo.id(), cvo.id(), eo.id()), (0, 0, 0));
    // (found through the table in both of the guest word's orders, and the word left as it was)
    let word = AtomicU32::new(0xdead_beef);
    fresh(&word);
    for mode in [1, 2] {
        assert_eq!(lock_word(m, &word, mode, 1), 0);
        assert_eq!(mo.owner.load(SeqCst), 1, "mode {mode}: the table's object");
        unlock_word(m, &word, mode, 1);
    }
    assert_eq!((word.load(Relaxed), marks(&word)), (0xdead_beef, 0), "no number: nothing to write");
    assert!(std::ptr::eq(table::obj(m, Kind::Mutex), mo));
    assert!(!testing::cached(m, Kind::Mutex), "no number: no cache entry");
    // (a mutex: one thread inside)
    let total = Arc::new(AtomicU64::new(0));
    let t = total.clone();
    threads(4, move |me| {
        for _ in 0..5_000 {
            lock(m, me);
            t.store(t.load(Relaxed) + 1, Relaxed); // (not an atomic add: a second thread inside would lose one)
            unlock(m, me);
        }
    });
    assert_eq!(total.load(Relaxed), 20_000);
    // (a condition variable with that mutex: the wait gives it back, the signal ends the wait, and the mutex is
    // handed to the waiter it woke though it has no number: the signaller that unlocks and locks again at once does
    // not get it back first, as host/nn_os_sync.c, which keeps the reserved mutex by its address)
    let has_it = Arc::new(AtomicBool::new(false));
    let (release, released) = mpsc::channel::<()>();
    let h = has_it.clone();
    let waiter = thread::spawn(move || {
        lock(m, 2);
        let signaled = hos_sync_cv_wait(cv, m, 2, -1);
        h.store(true, SeqCst);
        released.recv().unwrap();
        unlock(m, 2);
        signaled
    });
    until(|| cvo.cv_waiting.load(SeqCst) == 1);
    lock(m, 1);
    hos_sync_cv_signal(cv);
    unlock(m, 1);
    until(|| {
        if has_it.load(SeqCst) {
            return true;
        }
        assert_eq!(hos_sync_mutex_try_lock(m, 1), 0, "the signaller took the unnumbered mutex owed to the waiter");
        false
    });
    release.send(()).unwrap();
    assert_eq!(waiter.join().unwrap(), 1);
    assert_eq!(mo.reserved.load(SeqCst), 0, "the reservation was taken, once");
    // (an event: a signal wakes its sleeper)
    let sleeper = thread::spawn(move || hos_sync_event_wait(e, 0, 0));
    until(|| eo.waiters.load(SeqCst) == 1);
    assert_eq!(hos_sync_event_signal(e), 1);
    assert_eq!(sleeper.join().unwrap(), 1);
    // (finalized and initialized again: its own memory, as new, and still with no number)
    lock(m, 1);
    hos_sync_drop(m);
    hos_sync_init(m, Kind::Mutex as u32);
    assert!(std::ptr::eq(table::obj(m, Kind::Mutex), mo));
    assert_eq!(hos_sync_mutex_try_lock(m, 3), 1, "made again: the old owner is gone");
    unlock(m, 3);
}

#[test]
fn threads_that_meet_at_a_new_address_get_one_object() {
    let base = keys();
    let found = Arc::new(std::sync::Mutex::new(Vec::new()));
    let f = found.clone();
    threads(8, move |_| {
        let ids: Vec<u32> = (0..2_000).map(|i| table::obj(base + i * 0x40, Kind::Mutex).id()).collect();
        f.lock().unwrap().push(ids);
    });
    let found = found.lock().unwrap();
    assert!(found.iter().all(|ids| *ids == found[0]));
    let mut ids = found[0].clone();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 2_000, "one object an address");
}

#[test]
fn an_address_too_large_for_an_identity_goes_through_the_table() {
    let k = (1 << 60) | keys();
    assert_eq!(hos_sync_mutex_try_lock(k, 1), 1);
    assert_eq!(hos_sync_mutex_try_lock(k, 2), 0);
    assert!(!testing::cached(k, Kind::Mutex));
    let word = AtomicU32::new(0);
    fresh(&word);
    unlock_word(k, &word, 2, 1);
    assert_eq!((word.load(Relaxed), marks(&word)), (0, 0), "its word is left alone");
    assert_eq!(hos_sync_mutex_try_lock(k, 2), 1);
    hos_sync_drop(k);
    assert_eq!(hos_sync_mutex_try_lock(k, 3), 1, "made again after its finalize");
}
