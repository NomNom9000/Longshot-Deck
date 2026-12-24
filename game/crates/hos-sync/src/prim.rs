//! The five kinds, with host/nn_os_sync.c's rules (its comments say why each is as it is; the names in parentheses
//! are its functions).
//!
//! No wake-up is lost, by the same argument everywhere: a thread that is going to sleep counts itself in `waiters`
//! and then looks at the state once more, under the object's lock; a thread that changes the state changes it and
//! then reads `waiters` (all four sequentially consistent), so either it sees the sleeper, and takes the lock (held
//! until the sleeper sleeps) to wake it, or the sleeper's second look sees the change.

use crate::hooks::{self, Chain};
use crate::table::{Kind, Obj, Slow, lock};
use std::sync::MutexGuard;
#[cfg(target_arch = "x86_64")]
use std::sync::Once;
#[cfg(target_arch = "x86_64")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::time::{Duration, Instant};

/// A thread, as the host names it (its `HosThread`'s address); 0 is no thread. Kept as an owner and compared, never
/// read as an address here: [`crate::ffi`] says what the host gives, and [`hooks::stuck`] what it gets back.
pub(crate) type Thread = u64;

/// A sleep on `o`'s condition variable, `o`'s lock held (hos_cv_sleep): the virtual core given up for it; after it
/// the lock is let go while a core is taken again (waiting for a core while holding it could stall the thread that
/// will wake the next waiter), so callers see a spurious wake-up and look at their condition again.
fn sleep<'a>(o: &'a Obj, g: MutexGuard<'a, Slow>, most: Option<Duration>) -> MutexGuard<'a, Slow> {
    let away = hooks::vcore_away();
    let g = match most {
        None => o.cv.wait(g).unwrap_or_else(|e| e.into_inner()),
        Some(d) => o.cv.wait_timeout(g, d).unwrap_or_else(|e| e.into_inner()).0,
    };
    if !away {
        return g;
    }
    drop(g);
    hooks::vcore_back();
    lock(&o.lk)
}

/// When a wait of `ns` from now ends; `None` for one too long to name (it never ends).
fn deadline(ns: i64) -> Option<Instant> {
    Instant::now().checked_add(Duration::from_nanos(ns.max(0) as u64))
}

/// The time-stamp counter's ticks a nanosecond (an `f64`'s bits), for a spin's clock ([`SpinEnd`]); 0 until
/// [`calibrate_tsc`] has stored a rate, and for good where it found none: the spin keeps [`Instant`] then, so no wait
/// ever measures the counter itself.
#[cfg(target_arch = "x86_64")]
static TSC_PER_NS: AtomicU64 = AtomicU64::new(0);

#[cfg(target_arch = "x86_64")]
pub(crate) fn tsc_per_ns() -> Option<f64> {
    rate_in(&TSC_PER_NS)
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn rate_in(cell: &AtomicU64) -> Option<f64> {
    let bits = cell.load(Relaxed);
    (bits != 0).then(|| f64::from_bits(bits))
}

/// Measures the counter's rate once ([`crate::configure`], before the first wait: ~600 us): none where CPUID does not say
/// the counter runs at one rate whatever the clock and sleep states (invariant TSC) or that RDTSCP is there, or where
/// three 200 us measures against [`Instant`] do not agree ([`agreed_rate`]). A measure the thread was moved to another
/// processor in the middle of, or whose counter went back, is thrown away: the counters of two processors need not read
/// the same (sockets, a virtual machine's moves), only run at one rate.
#[cfg(target_arch = "x86_64")]
pub(crate) fn calibrate_tsc() {
    use std::arch::x86_64::__cpuid;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if __cpuid(0x8000_0000).eax < 0x8000_0007
            || __cpuid(0x8000_0001).edx & 1 << 27 == 0
            || __cpuid(0x8000_0007).edx & 1 << 8 == 0
        {
            return;
        }
        let rate = agreed_rate([(); 3].map(|()| {
            let (start, (t0, cpu0)) = (Instant::now(), rdtscp());
            while start.elapsed() < Duration::from_micros(200) {
                std::hint::spin_loop();
            }
            let ((t1, cpu1), took) = (rdtscp(), start.elapsed());
            (cpu1 == cpu0 && t1 > t0).then(|| (t1 - t0) as f64 / took.as_nanos() as f64)
        }));
        install_rate(&TSC_PER_NS, rate);
    });
}

/// A measured rate stored in `cell` (none: `cell` left as it is, 0 the spin on [`Instant`]).
#[cfg(target_arch = "x86_64")]
pub(crate) fn install_rate(cell: &AtomicU64, rate: Option<f64>) {
    if let Some(r) = rate {
        cell.store(r.to_bits(), Relaxed);
    }
}

/// The counter's rate from its measures (`None`: one thrown away): their mean where at least two were kept and they agree
/// within 5 %, else `None` (the spin keeps [`Instant`]).
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub(crate) fn agreed_rate(rates: [Option<f64>; 3]) -> Option<f64> {
    let kept: Vec<f64> = rates.into_iter().flatten().filter(|r| r.is_finite() && *r > 0.0).collect();
    let (low, high) = kept.iter().fold((f64::MAX, 0.0f64), |(l, h), &r| (l.min(r), h.max(r)));
    (kept.len() >= 2 && high <= low * 1.05).then(|| kept.iter().sum::<f64>() / kept.len() as f64)
}

/// The time-stamp counter and the processor it was read on (RDTSCP's IA32_TSC_AUX: the system's number for it).
#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
pub(crate) fn rdtscp() -> (u64, u32) {
    let mut cpu = 0;
    // SAFETY: only called once CPUID has said RDTSCP is there (calibrate_tsc); it writes `cpu` and reads nothing of ours.
    let ticks = unsafe { std::arch::x86_64::__rdtscp(&mut cpu) };
    (ticks, cpu)
}

/// When a spin ends: `ticks` on the time-stamp counter after `start`, read on processor `cpu`, where [`tsc_per_ns`] has
/// the counter's rate (one instruction a look, where `Instant::now` is a call into the system's clock); else at an
/// [`Instant`].
pub(crate) enum SpinEnd {
    #[cfg(target_arch = "x86_64")]
    Tsc {
        start: u64,
        ticks: u64,
        cpu: u32,
    },
    At(Instant),
}

impl SpinEnd {
    pub(crate) fn after(ns: u64) -> Self {
        #[cfg(target_arch = "x86_64")]
        return Self::after_at(ns, tsc_per_ns());
        #[cfg(not(target_arch = "x86_64"))]
        SpinEnd::At(Instant::now() + Duration::from_nanos(ns))
    }

    /// As [`SpinEnd::after`], with the counter's rate given (`None`: on [`Instant`]).
    #[cfg(target_arch = "x86_64")]
    pub(crate) fn after_at(ns: u64, per_ns: Option<f64>) -> Self {
        if let Some(per_ns) = per_ns {
            let (start, cpu) = rdtscp();
            return SpinEnd::Tsc { start, ticks: (ns as f64 * per_ns) as u64, cpu };
        }
        SpinEnd::At(Instant::now() + Duration::from_nanos(ns))
    }

    pub(crate) fn reached(&self) -> bool {
        match *self {
            #[cfg(target_arch = "x86_64")]
            SpinEnd::Tsc { start, ticks, cpu } => tsc_reached(start, ticks, cpu, rdtscp()),
            SpinEnd::At(end) => Instant::now() >= end,
        }
    }
}

/// A counter spin's end (`ticks` after `start` on processor `cpu`) at the reading `now` from processor `on`: also as soon
/// as the thread has moved to another processor, or the counter reads behind `start`, as two processors' counters need not
/// agree: a move ends the spin early (a wait that sleeps), never makes it longer.
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub(crate) fn tsc_reached(start: u64, ticks: u64, cpu: u32, (now, on): (u64, u32)) -> bool {
    on != cpu || now < start || now - start >= ticks
}

/// A short spin before a wait sleeps, until `ready` (spin_begin to spin_until_set): the thread's own length
/// (hos_spin_ns), and skipped on an object whose last four spins all ran out, but for one wait in 32. It ends early,
/// as one that ran out, when another guest thread waits for the virtual core this one holds: that thread runs once this
/// one sleeps. x86-64 only, as the C.
pub(crate) fn spin(o: &Obj, ready: impl Fn() -> bool) {
    if !cfg!(target_arch = "x86_64") || ready() {
        return;
    }
    let ns = hooks::spin_ns();
    if ns <= 0 {
        return;
    }
    let misses = o.spin_misses.load(Relaxed);
    if !crate::config(crate::SPIN_ALWAYS) && misses >= 4 && o.spin_waits.fetch_add(1, Relaxed).wrapping_add(1) & 31 != 0
    {
        return;
    }
    let end = SpinEnd::after(ns as u64);
    loop {
        for _ in 0..16 {
            if ready() {
                o.spin_misses.store(0, Relaxed);
                return;
            }
            std::hint::spin_loop();
        }
        if end.reached() || hooks::vcore_has_waiter() {
            if misses < 4 {
                o.spin_misses.store(misses + 1, Relaxed);
            }
            return;
        }
    }
}

// ---- mutex -----------------------------------------------------------------------------------------------------------
// The owner is taken with one compare-and-swap and given back with one exchange; the lock and the condition variable
// are only for threads that must sleep. Always recursive: relocking a non-recursive nn::os mutex would be a game bug on
// hardware anyway. A condition variable's signal reserves the mutex for the thread it wakes (`reserved`): others cannot
// take it until that thread has, as Horizon hands a mutex to its waiters.

fn mutex_take(m: &Obj, me: Thread) -> bool {
    m.reserved.load(SeqCst) <= 0 && m.owner.compare_exchange(0, me, SeqCst, Relaxed).is_ok()
}

/// (the woken waiter the mutex is reserved for)
fn mutex_take_owed(m: &Obj, me: Thread) -> bool {
    if m.owner.compare_exchange(0, me, SeqCst, Relaxed).is_err() {
        return false;
    }
    m.reserved.fetch_sub(1, SeqCst);
    true
}

/// (the owner's count already 0)
fn mutex_give(m: &Obj) {
    m.owner.swap(0, SeqCst);
    if m.waiters.load(SeqCst) != 0 {
        hooks::chain(Chain::Signal, m.key(), 0);
        drop(lock(&m.lk));
        // (all of them while one is owed it: woken alone, another sleeper would fail its take and sleep again)
        if m.reserved.load(SeqCst) > 0 { m.cv.notify_all() } else { m.cv.notify_one() }
    }
}

/// LockMutex. `true` when the first attempt found the mutex owned by another thread (the lock waited for it).
pub(crate) fn mutex_lock(m: &Obj, me: Thread, lr: u64) -> bool {
    if m.owner.load(Relaxed) == me {
        m.count.store(m.count.load(Relaxed).wrapping_add(1), Relaxed);
        return false;
    }
    let mut seen = false;
    if m.reserved.load(SeqCst) <= 0 {
        match m.owner.compare_exchange(0, me, SeqCst, Relaxed) {
            Ok(_) => {
                m.count.store(1, Relaxed);
                return false;
            }
            Err(owner) => seen = owner != 0,
        }
    }
    spin(m, || m.owner.load(Relaxed) == 0);
    if mutex_take(m, me) {
        m.count.store(1, Relaxed);
        return seen;
    }
    hooks::chain(Chain::Wait, m.key(), lr);
    let mut g = lock(&m.lk);
    m.waiters.fetch_add(1, SeqCst);
    let start = Instant::now();
    let mut told = false;
    while !mutex_take(m, me) {
        g = sleep(m, g, Some(Duration::from_secs(2)));
        // (a wait of over 10 s says who holds the mutex, once: read with the lock held, so the holder's unlock waits)
        if !told && start.elapsed() > Duration::from_secs(10) {
            hooks::stuck(m.key(), m.owner.load(SeqCst), m.waiters.load(Relaxed));
            told = true;
        }
    }
    m.waiters.fetch_sub(1, SeqCst);
    drop(g);
    hooks::chain(Chain::Woke, m.key(), lr);
    m.count.store(1, Relaxed);
    seen
}

/// UnlockMutex; a thread that does not hold it changes nothing.
pub(crate) fn mutex_unlock(m: &Obj, me: Thread) {
    if m.owner.load(Relaxed) != me {
        return;
    }
    let count = m.count.load(Relaxed).wrapping_sub(1);
    m.count.store(count, Relaxed);
    if count == 0 {
        mutex_give(m);
    }
}

/// TryLockMutex.
pub(crate) fn mutex_try_lock(m: &Obj, me: Thread) -> bool {
    if m.owner.load(Relaxed) == me {
        m.count.store(m.count.load(Relaxed).wrapping_add(1), Relaxed);
        return true;
    }
    let ok = mutex_take(m, me);
    if ok {
        m.count.store(1, Relaxed);
    }
    ok
}

/// IsMutexLockedByCurrentThread.
pub(crate) fn mutex_held(m: &Obj, me: Thread) -> bool {
    m.owner.load(Relaxed) == me
}

/// (a condition variable's wait) The mutex given back whatever its count; the count it had.
fn mutex_release_all(m: &Obj) -> u32 {
    let count = m.count.swap(0, Relaxed);
    mutex_give(m);
    count
}

/// (the lock at the end of a condition variable's wait) `owed`: the signal that woke it reserved the mutex for it.
fn mutex_lock_owed(m: &Obj, me: Thread, owed: bool) {
    if !owed {
        mutex_lock(m, me, 0);
        return;
    }
    if mutex_take_owed(m, me) {
        return;
    }
    hooks::chain(Chain::Wait, m.key(), 0);
    let mut g = lock(&m.lk);
    m.waiters.fetch_add(1, SeqCst);
    while !mutex_take_owed(m, me) {
        g = sleep(m, g, Some(Duration::from_secs(2)));
    }
    m.waiters.fetch_sub(1, SeqCst);
    drop(g);
    hooks::chain(Chain::Woke, m.key(), 0);
}

// ---- condition variable ----------------------------------------------------------------------------------------------
/// (a signal, the lock held, before it moves the generation: cv_reserve) The mutex reserved for a waiter it wakes. At
/// most one per waiter in: every waiter in came in at this generation or before, so each reservation has a waiter that
/// may take it.
fn cv_reserve(s: &mut Slow) {
    if crate::config(crate::NO_HANDOFF) || s.mixed || s.owed >= s.owed_mutex.len() || s.waiters_in as usize <= s.owed {
        return;
    }
    let Some(m) = s.mutex else { return };
    s.owed_generation[s.owed] = s.generation;
    s.owed_mutex[s.owed] = Some(m);
    s.owed += 1;
    m.reserved.fetch_add(1, SeqCst);
}

/// SignalConditionVariable. A signal with no waiter returns at once: a waiter counts itself in (`cv_waiting`) while it
/// still holds the guest mutex, before it takes the lock and reads the generation, so a signal that reads 0 came
/// before that wait began.
pub(crate) fn cv_signal(cv: &Obj) {
    hooks::chain(Chain::Signal, cv.key(), 0);
    if cv.cv_waiting.load(SeqCst) == 0 && !crate::config(crate::SIGNAL_ALWAYS) {
        return;
    }
    let mut g = lock(&cv.lk);
    cv_reserve(&mut g);
    g.generation += 1;
    // (the one wake made under the lock: it goes to a waiter that was in before this signal)
    cv.cv.notify_one();
}

/// BroadcastConditionVariable: every waiter wakes, each owed the mutex as a signal's one is.
pub(crate) fn cv_broadcast(cv: &Obj) {
    hooks::chain(Chain::Signal, cv.key(), 0);
    let mut g = lock(&cv.lk);
    for _ in g.owed..g.waiters_in as usize {
        cv_reserve(&mut g);
    }
    g.generation += 1;
    drop(g);
    cv.cv.notify_all();
}

/// (a waiter out, the lock held: cv_leave) Whether a signal reserved its mutex `m` for it: of the reservations made at
/// its generation or later (it was in when they were made), the oldest. A reservation made on another mutex is given
/// back. (host/nn_os_sync.c's waiter of an earlier life, the condition variable made again under it, has no like
/// here: the memory is not made again with a waiter in, [`crate::table`], and the waiters of one that dies are woken
/// and come out this way.)
fn cv_leave(cv: &Obj, s: &mut Slow, m: &Obj, generation: u64) -> bool {
    s.waiters_in = s.waiters_in.wrapping_sub(1);
    cv.cv_waiting.fetch_sub(1, SeqCst);
    let Some(k) = (0..s.owed).filter(|&i| s.owed_generation[i] >= generation).min_by_key(|&i| s.owed_generation[i])
    else {
        return false;
    };
    let reserved = s.owed_mutex[k];
    s.owed -= 1;
    s.owed_mutex[k] = s.owed_mutex[s.owed];
    s.owed_generation[k] = s.owed_generation[s.owed];
    let Some(reserved) = reserved else { return false };
    if std::ptr::eq(reserved, m) {
        return true;
    }
    reserved.reserved.fetch_sub(1, SeqCst);
    false
}

/// WaitConditionVariable (`timeout_ns` under 0) and TimedWaitConditionVariable: `false` when the time ran out with
/// no signal. The mutex is given back whatever its count while the condition variable's lock is held (a signal cannot
/// slip in between), and taken again with that count. `key` is the guest address `cv` was looked up at.
pub(crate) fn cv_wait(cv: &Obj, key: u64, m: &'static Obj, me: Thread, timeout_ns: i64) -> bool {
    let end = if timeout_ns < 0 { None } else { deadline(timeout_ns) };
    let timed = timeout_ns >= 0;
    cv.cv_waiting.fetch_add(1, SeqCst);
    let mut g = lock(&cv.lk);
    // (finalized, or its address made again, since the caller looked it up: nothing will signal it. Or its memory
    // given to another address before the caller was counted in, a condition variable there now: that one's signals
    // are not this wait's. A spurious wake-up, the mutex kept: the game looks at its condition and waits again, at the
    // address's object as it is then)
    if !cv.is(key, Kind::Cond) {
        cv.cv_waiting.fetch_sub(1, SeqCst);
        return true;
    }
    let generation = g.generation;
    // (cv_enter: its waiters wait with one mutex, or a signal reserves none)
    if g.waiters_in == 0 {
        g.mixed = false;
    } else if !g.mutex.is_some_and(|with| std::ptr::eq(with, m)) {
        g.mixed = true;
    }
    g.mutex = Some(m);
    g.waiters_in += 1;
    let count = mutex_release_all(m);
    hooks::chain(Chain::Wait, cv.key(), 0);
    let mut signaled = true;
    // (the object's death moves the generation too: the table's bury)
    while g.generation == generation {
        let left = match end {
            Some(end) if timed => {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    signaled = false;
                    break;
                }
                Some(left)
            }
            _ => None,
        };
        g = sleep(cv, g, left);
        if timed && end.is_some_and(|end| Instant::now() >= end) {
            signaled = g.generation != generation;
            break;
        }
    }
    let owed = cv_leave(cv, &mut g, m, generation);
    drop(g);
    hooks::chain(Chain::Woke, cv.key(), 0);
    mutex_lock_owed(m, me, owed);
    m.count.store(count, Relaxed);
    signaled
}

// ---- events (EventType, LightEventType and SystemEventType share this) -----------------------------------------------
/// The event as initialized.
pub(crate) fn event_init(e: &Obj, signaled: bool, auto_clear: bool) {
    e.auto_clear.store(auto_clear, Relaxed);
    e.state.store(i32::from(signaled), SeqCst);
}

/// Ready now? Claims an auto-clear event's signal, as a wait that it satisfies does; a manual one stays ready until it
/// is cleared (event_peek: WaitAny polls with it too).
pub(crate) fn event_peek(e: &Obj) -> bool {
    if e.state.load(SeqCst) == 0 {
        return false;
    }
    !e.auto_clear.load(Relaxed) || e.state.compare_exchange(1, 0, SeqCst, Relaxed).is_ok()
}

/// SignalEvent. `false` when it was signaled already (nothing changed: no waiter to wake, no WaitAny to poke).
pub(crate) fn event_signal(e: &Obj) -> bool {
    hooks::chain(Chain::Signal, e.key(), 0);
    if e.state.swap(1, SeqCst) != 0 {
        return false;
    }
    if e.waiters.load(SeqCst) != 0 {
        let _g = lock(&e.lk);
        // (several waiters: all of them, and the auto-clear's compare-and-swap awards one; the host might pick one
        // that then waits for a busy core)
        if e.waiters.load(Relaxed) == 1 { e.cv.notify_one() } else { e.cv.notify_all() }
    }
    true
}

/// ClearEvent. An exchange, though what it finds is not used: the game may clear an event, look for work with ordinary
/// loads and wait on finding none, while another thread adds work and signals. Either the signal comes after the clear,
/// and stays, or the exchange reads what the signal wrote, and the game's loads after it see the work. A store reads
/// nothing, so even a sequentially consistent one promises neither to an ordinary load after it (on x86-64 a release
/// store waits in the store buffer while that load runs).
pub(crate) fn event_clear(e: &Obj) {
    e.state.swap(0, SeqCst);
}

/// WaitEvent (`timeout_ns` 0), TimedWaitEvent (over 0) and TryWaitEvent (`try_only`): whether it was ready.
pub(crate) fn event_wait(e: &Obj, timeout_ns: i64, try_only: bool) -> bool {
    if event_peek(e) {
        return true;
    }
    if try_only {
        return false;
    }
    let end = if timeout_ns > 0 { deadline(timeout_ns) } else { None };
    hooks::chain(Chain::Wait, e.key(), 0);
    spin(e, || e.state.load(Relaxed) > 0);
    let mut got = event_peek(e);
    if !got {
        let mut g = lock(&e.lk);
        e.waiters.fetch_add(1, SeqCst);
        loop {
            got = event_peek(e);
            if got {
                break;
            }
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                break;
            }
            g = sleep(e, g, left);
        }
        e.waiters.fetch_sub(1, SeqCst);
    }
    hooks::chain(Chain::Woke, e.key(), 0);
    got
}

// ---- semaphores (normal and light) -----------------------------------------------------------------------------------
/// The semaphore as initialized: its count and its maximum (0: none).
pub(crate) fn sema_init(s: &Obj, initial: i32, max: i32) {
    s.limit.store(max, Relaxed);
    s.state.store(initial, SeqCst);
}

fn sema_take(s: &Obj) -> bool {
    s.state.try_update(SeqCst, SeqCst, |n| (n > 0).then(|| n - 1)).is_ok()
}

/// Whether an acquire would get one now (WaitAny's poll).
pub(crate) fn sema_ready(s: &Obj) -> bool {
    s.state.load(SeqCst) > 0
}

/// AcquireSemaphore.
pub(crate) fn sema_acquire(s: &Obj) {
    if sema_take(s) {
        return;
    }
    hooks::chain(Chain::Wait, s.key(), 0);
    spin(s, || s.state.load(Relaxed) > 0);
    // (what the spin saw is taken here, as a mutex's and an event's: with no lock, and no sleeper counted in for
    // every release meanwhile to take the lock and wake)
    if !sema_take(s) {
        let mut g = lock(&s.lk);
        s.waiters.fetch_add(1, SeqCst);
        while !sema_take(s) {
            g = sleep(s, g, None);
        }
        s.waiters.fetch_sub(1, SeqCst);
    }
    hooks::chain(Chain::Woke, s.key(), 0);
}

/// TimedAcquireSemaphore, and TryAcquireSemaphore with `ns` 0 or less: whether it got one.
pub(crate) fn sema_acquire_for(s: &Obj, ns: i64) -> bool {
    if sema_take(s) {
        return true;
    }
    if ns <= 0 {
        return false;
    }
    let end = deadline(ns);
    hooks::chain(Chain::Wait, s.key(), 0);
    let mut g = lock(&s.lk);
    s.waiters.fetch_add(1, SeqCst);
    let ok = loop {
        if sema_take(s) {
            break true;
        }
        let left = end.map(|end| end.saturating_duration_since(Instant::now()));
        if left.is_some_and(|left| left.is_zero()) {
            break false;
        }
        g = sleep(s, g, left);
    };
    s.waiters.fetch_sub(1, SeqCst);
    drop(g);
    hooks::chain(Chain::Woke, s.key(), 0);
    ok
}

/// ReleaseSemaphore: `n` more, up to its maximum.
pub(crate) fn sema_release(s: &Obj, n: i32) {
    hooks::chain(Chain::Signal, s.key(), 0);
    let limit = match s.limit.load(Relaxed) {
        0 => i32::MAX,
        limit => limit,
    };
    let _ =
        s.state.try_update(SeqCst, SeqCst, |have| Some((i64::from(have) + i64::from(n)).min(i64::from(limit)) as i32));
    if s.waiters.load(SeqCst) != 0 {
        drop(lock(&s.lk));
        s.cv.notify_all();
    }
}

// ---- reader/writer locks: the write owner may also take read locks and relock for write ------------------------------
// One word (`state`) is the lock: its readers, and the sign bit while a writer holds it. A reader comes in with one
// compare-and-swap that counts it while no writer holds the word (or the writer is itself), a writer with one that takes
// the word from 0: no readers and no writer, checked and claimed at once. So a writer that cannot have the lock never
// shows in it, and a reader is turned away only by a writer that holds it, as under host/nn_os_sync.c's lock. `owner`
// names the writer for its own relocks and reads: set after the word is taken, cleared before it is given back, and
// only ever compared with the calling thread, which reads its own stores whatever their order: relaxed ones (the word's
// own compare-and-swaps order two writers' stores). Readers keep coming in while a writer waits, as in the C, so a
// thread that takes a read lock it already holds is never stopped behind a writer.

/// (`state`'s sign bit) A writer holds it.
const RW_WRITER: i32 = i32::MIN;

fn rw_wake(l: &Obj) {
    if l.waiters.load(SeqCst) != 0 {
        drop(lock(&l.lk));
        l.cv.notify_all();
    }
}

fn rw_read_take(l: &Obj, me: Thread) -> bool {
    l.state.try_update(SeqCst, SeqCst, |s| (s >= 0 || l.owner.load(SeqCst) == me).then(|| s + 1)).is_ok()
}

fn rw_write_take(l: &Obj, me: Thread) -> bool {
    if l.state.compare_exchange(0, RW_WRITER, SeqCst, SeqCst).is_err() {
        #[cfg(test)]
        rw_test_hook::fire();
        return false;
    }
    l.count.store(1, Relaxed);
    l.owner.store(me, Relaxed);
    true
}

/// (an attempt failed) Asleep until a release lets `take` through. With no end of its own: every release changes the
/// word and then reads `waiters` (rw_wake), and this counts itself in and then tries the word, under the lock, so one
/// of the two sees the other (the file's first lines).
fn rw_wait(l: &Obj, take: impl Fn() -> bool) {
    let mut g = lock(&l.lk);
    l.waiters.fetch_add(1, SeqCst);
    while !take() {
        g = sleep(l, g, None);
    }
    l.waiters.fetch_sub(1, SeqCst);
}

/// AcquireReadLock (`try_only`: TryAcquireReadLock): whether it has it.
pub(crate) fn rw_read(l: &Obj, me: Thread, try_only: bool) -> bool {
    if rw_read_take(l, me) {
        return true;
    }
    if try_only {
        return false;
    }
    rw_wait(l, || rw_read_take(l, me));
    true
}

/// ReleaseReadLock; one with no reader in changes nothing.
pub(crate) fn rw_unread(l: &Obj) {
    let _ = l.state.try_update(SeqCst, SeqCst, |s| ((s & !RW_WRITER) > 0).then(|| s - 1));
    rw_wake(l);
}

/// AcquireWriteLock (`try_only`: TryAcquireWriteLock): whether it has it.
pub(crate) fn rw_write(l: &Obj, me: Thread, try_only: bool) -> bool {
    if l.owner.load(SeqCst) == me {
        l.count.store(l.count.load(Relaxed).wrapping_add(1), Relaxed);
        return true;
    }
    if rw_write_take(l, me) {
        return true;
    }
    if try_only {
        return false;
    }
    rw_wait(l, || rw_write_take(l, me));
    true
}

/// ReleaseWriteLock; a thread that does not hold it changes nothing. Readers its owner still has in stay in.
pub(crate) fn rw_unwrite(l: &Obj, me: Thread) {
    if l.owner.load(SeqCst) == me {
        let count = l.count.load(Relaxed).wrapping_sub(1);
        l.count.store(count, Relaxed);
        if count == 0 {
            l.owner.store(0, Relaxed);
            l.state.fetch_and(!RW_WRITER, SeqCst);
        }
    }
    rw_wake(l);
}

/// IsWriteLockHeldByCurrentThread.
pub(crate) fn rw_write_held(l: &Obj, me: Thread) -> bool {
    l.owner.load(SeqCst) == me
}

#[cfg(test)]
pub(crate) mod rw_test_hook {
    use std::cell::RefCell;

    thread_local! {
        static ON_WRITE_TAKE_FAIL: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    }

    pub(crate) fn set(f: Option<Box<dyn FnMut()>>) {
        ON_WRITE_TAKE_FAIL.with(|slot| *slot.borrow_mut() = f);
    }

    pub(crate) fn fire() {
        ON_WRITE_TAKE_FAIL.with(|slot| {
            if let Some(f) = slot.borrow_mut().as_mut() {
                f();
            }
        });
    }
}
