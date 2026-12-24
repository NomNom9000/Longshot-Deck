/* Guest threads: one host thread each, with its own Ctx, TLS block and thread-local region.

   TPIDR_EL0 (TLS): a 4 KB block per thread, TP in its middle. TOTK's main reads its one thread-local at TP+0x10
   (local-exec, after AArch64's 16-byte TCB); the area below TP is zeroed room for whatever the SDK's musl keeps
   there. TPIDRRO_EL0 (thread-local region): 0x200 bytes; the SDK's nn::os keeps the current ThreadType* at
   +0x1F8, so lifted SDK code that reads it inline finds the same thread the HLE knows. */
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#include "hos.h"
#include "../game/game.h"   /* (game_clock_read: the game side's look at who reads the clock) */
#include "game_settings.h"   /* (HOS_SETTING_START: the thread settings as the run started) */
#include "hos_crash_record.h"
#include "hos_report_prefixes.h"
#include "mod_module.h"
#include "deck_identity.h"
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include <errno.h>
#include <stdint.h>
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__)
#include <pthread.h>
#include <signal.h>
#endif
#ifndef _WIN32
#include <unistd.h>
#endif
#ifdef __linux__
#include <sched.h>
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdbool.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifdef TRACY_ENABLE
#define HT_WRAP_LOCKS   /* (LONGSHOT_TRACY: this file's locks that have to wait are zones) */
#include "hos_tracy.h"
#endif
#ifndef CREATE_WAITABLE_TIMER_HIGH_RESOLUTION   /* (older Windows SDKs lack it: Windows 10 1803 and later take it) */
#define CREATE_WAITABLE_TIMER_HIGH_RESOLUTION 0x00000002
#endif
#if defined(__x86_64__) || defined(_M_X64)
#include <emmintrin.h>
#endif
#if defined(__APPLE__)
#include "posix/darwin_prof.h"
#endif
#ifdef __EMSCRIPTEN__
#include <sched.h>
#include <stdatomic.h>
#include <unistd.h>
#endif

/* (builder/crates/sem/src/fpfast.rs `native`: a build has it unless LONGSHOT_FP_NATIVE is an off word) The lifted
   code's float add, subtract, multiply, divide, multiply-add and square root run as the host's operation without their
   check for a subnormal, so the host thread's MXCSR flushes as FPCR.FZ says: FTZ and DAZ with FZ, neither without (the
   host's own code that a game thread runs, its host calls, runs under it too). A lift made so calls this after each MSR
   FPCR with the value written (without the context: it touches no guest state); a guest thread's start and a fiber's
   call it with the FPCR they start with once a lifted write has (hos_fp_native), so neither runs under its maker's
   flush (Linux's pthread_create passes the maker's MXCSR on). A lift without it never calls it, and nothing here
   runs. */
volatile int hos_fp_native;
void a64_fpn_mxcsr(uint64_t fpcr);
void a64_fpn_mxcsr(uint64_t fpcr) {
#if (defined(__x86_64__) || defined(_M_X64)) && !defined(__EMSCRIPTEN__)
    unsigned m = _mm_getcsr();
    m = (fpcr >> 24 & 1) ? (m | 0x8040u) : (m & ~0x8040u);   /* (FTZ bit 15, DAZ bit 6) */
    _mm_setcsr(m);
#endif
    if (!hos_fp_native) {
        hos_fp_native = 1;
        hos_log("fp: LONGSHOT_FP_NATIVE: the thread's MXCSR follows FPCR.FZ (the first write: FZ %d)", (int)(fpcr >> 24 & 1));
    }
}

struct HosThread {
    Ctx ctx;
    uint64_t guest_tt, entry, arg, stack, stack_size, id;
    uint64_t tls_block, tlr;
    int priority, ideal_core;
    uint64_t core_mask;
    int mask_set;   /* SetThreadCoreMask was called: 0 then is the game's no-affinity; 0 without it is "never set" */
    uint64_t tls_slots[HOS_TLS_SLOTS];
    char name[48];
    HANDLE handle;
    int started;
    int serial;   /* one of the frame's serial threads (hos_thread_serial), set with the name */
    /* the kernel side (hos_svc.c): this thread's Horizon handle and the event it blocks on */
    uint32_t kernel_handle;
    HANDLE wake;
    /* virtual cores (HOS_VCORES): the core held + 1 (0: none), the last one, a better waiter's request, queued, and
       whether it has run without one since an escape (vc_acquire; until its next block, hos_vcore_away, or the next
       hos_vcore_back); vc_starved: waiting longer than HOS_VCORE_STARVE_US (it goes first at the next release) */
    int vc_held, vc_last, vc_queued, vc_escaped, vc_starved;
    unsigned vc_counted;   /* (the cores it counts as waiting for in vc_core_waiters, while queued) */
    volatile int vc_kick;
    int64_t vc_since;
    /* (longshot) a long wait's cause (HOS_VCORE_LOG_MS, vc_long_wait): when it took the core it holds and when a waiter asked
       for it; and, as a grant ends its wait, the thread that let the core go, its priority, how long it had held it and how
       long before it let go it was asked (-1: never) */
    int64_t vc_held_at, vc_kick_at;
    char vc_by[48];
    int vc_by_prio;
    int64_t vc_by_held, vc_by_asked;
    /* (longshot) the frame trace (RX_VK_FRAME_TRACE, MkwVkHost thread_times): time waiting for a core and time blocked (from
       hos_vcore_away to hos_vcore_back, the core's wait taken out), in ns, counted while hos_fps_timing is on */
    volatile int64_t vc_wait_total, blocked_total;
    int64_t away_at;
    CONDITION_VARIABLE vc_cv;
    /* (longshot) fibers: the context running now (NULL: ctx, the thread's own), the thread's host fiber once it
       switched to a guest fiber */
    Ctx *volatile run_ctx;
    void *host_fiber;
};

/* The SDK's own mutexes (InternalCriticalSection) tag a lock word with the owner's handle, read from
   ThreadType+0x1B0 through TLR+0x1F8 (sdk+0x13186c). Every thread gets a unique handle there. */
#define TT_HANDLE 0x1B0
static volatile LONG next_handle = 0x10000;
uint32_t hos_thread_handle(HosThread *t) { return t->kernel_handle; }

/* nnosInitialize gives the main thread the SDK's own ThreadType (it writes TLR+0x1F8): adopt it, so the HLE and the
   SDK agree on which object is the current thread. */
void hos_thread_adopt_guest(HosThread *t) {
    uint64_t tt = G64(t->tlr + 0x1F8);
    if (tt && tt != t->guest_tt) {
        t->guest_tt = tt;
        G32(tt + TT_HANDLE) = t->kernel_handle;
    }
}
int hos_thread_prio(HosThread *t) { return t->priority; }

int hos_trace;
static _Thread_local HosThread *cur;
static SRWLOCK threads_lock = SRWLOCK_INIT;
static SRWLOCK thread_name_lock = SRWLOCK_INIT;
static HosThread *threads[1024];
static int nthreads;
static volatile LONG64 next_id = 0x50;

HosThread *hos_self(void) { return cur; }
Ctx *hos_ctx(void) { return cur ? (cur->run_ctx ? cur->run_ctx : &cur->ctx) : NULL; }
uint64_t hos_thread_guest(HosThread *t) { return t->guest_tt; }
uint64_t hos_thread_id(HosThread *t) { return t->id; }
const char *hos_thread_name(HosThread *t) { return t->name; }
void hos_thread_name_copy(HosThread *t, char *out, size_t cap) {
    AcquireSRWLockShared(&thread_name_lock);
    snprintf(out, cap, "%s", t->name);
    ReleaseSRWLockShared(&thread_name_lock);
}
/* (longshot) The name of a thread known only by a number kept from earlier (a native mutex's owner in
   hos_sync_native_stuck: game/crates/hos-sync keeps the HosThread's address a lock gave it): 1 and its name when t is
   one of the threads alive now; 0, and out as it was, for anything else (a thread that ended with the mutex still its
   own and was freed, a number that never was a thread). t is compared with the live threads under their lock, which a
   thread's end takes before it is freed (hos_thread_destroy), and is read only once it is one of them */
int hos_thread_name_live(const HosThread *t, char *out, size_t cap) {
    int live = 0;
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads && !live; i++) live = threads[i] == t;
    if (live) hos_thread_name_copy((HosThread *)t, out, cap);
    ReleaseSRWLockShared(&threads_lock);
    return live;
}
uint64_t *hos_tls_slots(HosThread *t) { return t->tls_slots; }
/* (game_host.h) The calling guest thread's nn::os TLS slot, as GetTlsValue and SetTlsValue read and write it: for the
   game side at a hook site, on the game's own thread (0, and no write, off a guest thread or past the slots) */
uint64_t hos_guest_tls_get(uint32_t slot) { return cur && slot < HOS_TLS_SLOTS ? cur->tls_slots[slot] : 0; }
void hos_guest_tls_set(uint32_t slot, uint64_t value) {
    if (cur && slot < HOS_TLS_SLOTS) cur->tls_slots[slot] = value;
}
/* The core a thread runs on. Most of TOTK's threads have no ideal core (-2, "use default") and a one-core affinity
   mask, so the mask decides; the engine keys per-core resources (its command memory arenas, for one) on
   GetCurrentCoreNumber, so threads pinned to different cores must report different ones. */
/* HOS_PIN_BY_CORE=1 (experiment): every game thread runs on the host's logical core 2 x its core number (one per
   physical core on SMT machines), so threads the game puts on the same core never run at the same time, as on the
   Switch, where TOTK keeps per-core data without locks (both MacNativeGames and totk-pc-recomp found it relies on
   that); they are still time-sliced at any instruction, not scheduled by priority as Horizon does. */
static void pin_by_core(HosThread *t) {
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
    static int on = -1;
    if (on < 0) on = env_on("HOS_PIN_BY_CORE");
    if (on && t->handle) SetThreadAffinityMask(t->handle, (DWORD_PTR)1 << (2 * hos_thread_core(t)));
#elif defined(__APPLE__)
    (void)t;
    static volatile LONG noted;
    if (env_on("HOS_PIN_BY_CORE") && !InterlockedCompareExchange(&noted, 1, 0))
        hos_log("threads: HOS_PIN_BY_CORE is unavailable on Darwin: the OS does not expose CPU-binding masks");
#else
    (void)t;
#endif
}
#if !defined(__EMSCRIPTEN__)
static void vc_set_affinity(HosThread *t, int ideal, uint64_t mask);
static int vc_thread_priority(HosThread *t, int set, int value);
static void vc_note_mask_change_locked(HosThread *t);
static int vc_mask_changed(uint64_t old_mask, uint64_t new_mask);
#endif
void hos_thread_affinity(HosThread *t, int ideal, uint64_t mask) {
#if !defined(__EMSCRIPTEN__)
    vc_set_affinity(t, ideal, mask);
#else
    if (ideal >= 0) t->ideal_core = ideal;
    /* (the real kernel refuses an empty affinity; 0 is this game's own no-affinity convention, and its
       trampoline caches the entry core for it) */
    t->core_mask = mask;
    t->mask_set = 1;
    pin_by_core(t);
#endif
}
uint64_t hos_thread_mask(HosThread *t) { return t->core_mask; }
/* The game's thread-wrapper and core-cache addresses, the named locations thread.* (game/sites/sites.toml, through
   hos_locations_resolved): each 0 in a build that names none, and what needs it is inert there. Looked up once the game
   module answers (its table is fixed for the run, so a racing first look finds the same values). */
static struct {
    uint64_t wrapper_entry, core_tls_key, core_tls_owner;
    volatile int ready;
} thread_loc;
static void thread_locations(void) {
    if (__atomic_load_n(&thread_loc.ready, __ATOMIC_ACQUIRE)) return;
    const char *const *hos_locations_resolved(const uint64_t **at);
    const uint64_t *at = NULL;
    const char *const *names = hos_locations_resolved(&at);
    if (!names || !at) return;   /* (no table yet, or this build names none: everything stays 0) */
    for (size_t i = 0; names[i]; ++i) {
        if (!strcmp(names[i], "thread.wrapperEntry")) thread_loc.wrapper_entry = at[i];
        else if (!strcmp(names[i], "thread.coreTlsKey")) thread_loc.core_tls_key = at[i];
        else if (!strcmp(names[i], "thread.coreTlsOwner")) thread_loc.core_tls_owner = at[i];
    }
    __atomic_store_n(&thread_loc.ready, 1, __ATOMIC_RELEASE);
}
static int hos_thread_wrapper_mask(HosThread *t, uint32_t *out) {
    thread_locations();
    if (!t || !thread_loc.wrapper_entry || t->entry != thread_loc.wrapper_entry || !t->arg) return 0;
    uint64_t *tt = (uint64_t *)hos_guest_range(t->arg + 0xb8, 8);
    if (!tt || *tt != t->guest_tt) return 0;
    uint32_t *m = (uint32_t *)hos_guest_range(t->arg + 0xb0, 4);
    if (!m) return 0;
    if (out) *out = *m;
    return 1;
}
void hos_thread_boost(int level) {
#if (defined(_WIN32) || defined(__APPLE__)) && !defined(__EMSCRIPTEN__)
    static int off = -1;
    if (off < 0) off = env_on("HOS_NO_PRIORITIES");
    if (!off) SetThreadPriority(GetCurrentThread(), level >= 2 ? THREAD_PRIORITY_HIGHEST : THREAD_PRIORITY_ABOVE_NORMAL);
#else
    (void)level;
#endif
}

int hos_cores(void) {
    static int n;
    if (!n) {
        /* (system/thread-settings:host_cores, HOS_CORES's: 1 to 8, 0 Auto) */
        const int set = HOS_SETTING_START(host_cores, 0);
        int auto_cores = 6;   /* (mkw-recomp: a Switch 2 application's six; 8 where the PC has at least 8 logical processors) */
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
        if (GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) >= 8) auto_cores = 8;
#elif defined(_SC_NPROCESSORS_ONLN)
        if (sysconf(_SC_NPROCESSORS_ONLN) >= 8) auto_cores = 8;
#endif
        n = set >= 1 && set <= 8 ? set : auto_cores;
        if (!set && hos_game_cores()) n = hos_game_cores();   /* (totk_cores.c: the game set up for more cores) */
    }
    return n;
}
int hos_thread_core(HosThread *t) {
    if (!t) return 0;
    if (t->vc_held) return t->vc_held - 1;   /* (virtual cores: the one it holds) */
    const int n = hos_cores();
    if (t->ideal_core >= 0) return t->ideal_core % n;
    /* the mask's lowest core, wrapped (a thread pinned past the cores there are shares a core number: the extra
       BaseProc executors, totk_cores.c) */
    return t->core_mask ? (int)(__builtin_ctzll(t->core_mask) % (unsigned)n) : 0;
}
void hos_thread_stack(HosThread *t, uint64_t *addr, uint64_t *size) { *addr = t->stack; *size = t->stack_size; }

int hos_thread_priority(HosThread *t, int set, int value) {
#if !defined(__EMSCRIPTEN__)
    return vc_thread_priority(t, set, value);
#else
    int old = t->priority;
    if (set) t->priority = value;
    return old;
#endif
}

#if !defined(__EMSCRIPTEN__)   /* (Linux: host/posix's SRW locks, condition variables and threads) */
static SRWLOCK log_lock = SRWLOCK_INIT, log_write_lock = SRWLOCK_INIT;
static CONDITION_VARIABLE log_cv = CONDITION_VARIABLE_INIT;
static char *log_q[2048];
static int log_head, log_count, log_closed;   /* (log_closed: log_close, the process ending; under log_lock) */
/* (published once and read outside the locks. A nonzero crash deadline also closes queue admission.) */
static LONG log_async = -1;
static ULONGLONG log_crash_deadline;
static LONG log_async_now(void) { return __atomic_load_n(&log_async, __ATOMIC_ACQUIRE); }
static ULONGLONG log_crash_until(void) { return __atomic_load_n(&log_crash_deadline, __ATOMIC_ACQUIRE); }
/* (log_main's thread. Not GetCurrentThreadId: on Linux that registers a thread it meets first, an allocation, in a crash
   report from a signal handler too) */
static _Thread_local int log_on_writer;

/* Crash writes use one static slot and a separate writer: even an idle normal writer does not mean stderr can accept
   data. If a write times out, leave its buffer intact and never submit another. */
enum { LOG_LINE_CAP = 1100, LOG_CRASH_WAIT_MS = 2000 };
enum { RAW_UNAVAILABLE, RAW_STARTING, RAW_IDLE, RAW_PENDING, RAW_STOPPED };
static uint32_t log_raw_state;
static SRWLOCK log_raw_lock = SRWLOCK_INIT;
/* Keep in sync with RunLog::crash_lines in builder/crates/crash/src/store.rs. */
static const char log_pre_crash[] = "[longshot pre-crash] ";
static char log_raw_line[LOG_LINE_CAP + sizeof log_pre_crash - 1];
static _Thread_local int log_on_crash_report;
static LONG log_raw_enabled;   /* (other threads can use the crash writer once the report and its drain finish) */

static DWORD WINAPI log_raw_main(void *p) {
    (void)p;
#ifndef _WIN32
    sigset_t blocked;
    sigemptyset(&blocked);
    sigaddset(&blocked, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &blocked, NULL);
#endif
    for (;;) {
        uint32_t state = __atomic_load_n(&log_raw_state, __ATOMIC_ACQUIRE);
        if (state == RAW_STOPPED) return 0;
        if (state != RAW_PENDING) {
            hos_wait_on(&log_raw_state, state, UINT32_MAX);
            continue;
        }
        const DWORD len = (DWORD)strlen(log_raw_line);
        DWORD written = 0;
        const BOOL ok = GetTickCount64() < log_crash_until() &&
                        WriteFile(GetStdHandle(STD_ERROR_HANDLE), log_raw_line, len, &written, NULL);
        __atomic_compare_exchange_n(&log_raw_state, &state, ok && written == len ? RAW_IDLE : RAW_STOPPED,
                                    0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
        hos_wake_all(&log_raw_state);
    }
}

static void log_crash_init(void) {
    uint32_t state = RAW_UNAVAILABLE;
    if (!__atomic_compare_exchange_n(&log_raw_state, &state, RAW_STARTING, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE))
        return;
    HANDLE worker = hos_wait_bound() ? CreateThread(NULL, 0, log_raw_main, NULL, 0, NULL) : NULL;
    if (worker) CloseHandle(worker);
    __atomic_store_n(&log_raw_state, worker ? RAW_IDLE : RAW_STOPPED, __ATOMIC_RELEASE);
    if (worker) hos_wake_all(&log_raw_state);
}

static int log_raw_write_locked(const char *line, size_t len, ULONGLONG until, int pre_crash) {
    if (__atomic_load_n(&log_raw_state, __ATOMIC_ACQUIRE) != RAW_IDLE) return 0;
    if (len >= LOG_LINE_CAP) return 0;
    const size_t prefix = pre_crash ? sizeof log_pre_crash - 1 : 0;
    memcpy(log_raw_line, log_pre_crash, prefix);
    memcpy(log_raw_line + prefix, line, len);
    log_raw_line[prefix + len] = '\0';
    if (GetTickCount64() >= until) return 0;
    __atomic_store_n(&log_raw_state, RAW_PENDING, __ATOMIC_RELEASE);
    hos_wake_all(&log_raw_state);
    while (__atomic_load_n(&log_raw_state, __ATOMIC_ACQUIRE) == RAW_PENDING) {
        const ULONGLONG now = GetTickCount64();
        if (now >= until) {
            __atomic_store_n(&log_raw_state, RAW_STOPPED, __ATOMIC_RELEASE);
            hos_wake_all(&log_raw_state);
            break;
        }
        hos_wait_on(&log_raw_state, RAW_PENDING, (DWORD)(until - now));
    }
    return 1;
}

static int log_queue_crash(const char *line) {
    const ULONGLONG until = log_crash_until();
    if (!until) return 0;
    if ((log_on_crash_report || __atomic_load_n(&log_raw_enabled, __ATOMIC_ACQUIRE)) && GetTickCount64() < until &&
        TryAcquireSRWLockExclusive(&log_raw_lock)) {
        log_raw_write_locked(line, strlen(line), until, 0);
        ReleaseSRWLockExclusive(&log_raw_lock);
    }
    return 1;
}

static int log_take_locked(char **out) {
    int n = 0;
    while (log_count) {
        out[n++] = log_q[log_head];
        log_head = (log_head + 1) % 2048;
        log_count--;
    }
    return n;
}

/* (longshot) A batch goes out in one write. stderr is unbuffered (hos_main.c), so each line was a write of its own: 30-90 a
   second in play, every one extending the log file. With the game on a slow disk (a SATA SSD, 90% full) those writes kept
   the disk busy: its 4 KB reads took 10-200 ms where they take 0.4 ms, and what the game read from it meanwhile (a page of
   its own code, a file of the game's) waited as long: the long frames of a session. */
static void log_write(char **lines, int n) {
    size_t total = 0;
    for (int i = 0; i < n; i++) total += strlen(lines[i]);
    char *all = n > 1 ? (char *)malloc(total + 1) : NULL;
    if (all) {
        size_t at = 0;
        for (int i = 0; i < n; i++) {
            const size_t len = strlen(lines[i]);
            memcpy(all + at, lines[i], len);
            at += len;
            free(lines[i]);
        }
        fwrite(all, 1, total, stderr);
        free(all);
    } else {   /* (one line, or no memory for the batch: line by line) */
        for (int i = 0; i < n; i++) {
            fputs(lines[i], stderr);
            free(lines[i]);
        }
    }
    fflush(stderr);
}

/* (longshot) and the writer waits a little after the line it is woken for, so the lines of that time go out together: a few
   writes a second however many lines there are. A queue half full goes out at once, before a burst can fill it (a full
   queue has the thread that logs write the line itself). HOS_LOG_BATCH_MS=<ms> (default 250, at most 2000; 0: the lines
   there are at each wake, as before; not a number: the default). The writer holds no lock while it waits. Its starter
   reads the delay and hands it over: on Linux the writer reading the environment itself could walk it
   while game_main's setenv (--compile-shaders, --prepare-shaders) moves it */
enum { LOG_BATCH_FULL = 1024 };
static DWORD log_batch_ms(void) {
    const char *e = getenv("HOS_LOG_BATCH_MS");
    if (!e || !*e) return 250;
    char *end;
    const long long v = strtoll(e, &end, 10);   /* (clamped before it narrows: atoi made 4294967296 a 0 on Linux) */
    return end == e ? 250 : (DWORD)(v < 0 ? 0 : v > 2000 ? 2000 : v);
}

static DWORD WINAPI log_main(void *p) {
    const DWORD ms = (DWORD)(uintptr_t)p;   /* (log_batch_ms, read by log_queue) */
    static char *batch[2048];
    log_on_writer = 1;
    for (;;) {
        AcquireSRWLockExclusive(&log_lock);
        while (!log_count) SleepConditionVariableSRW(&log_cv, &log_lock, INFINITE, 0);
        /* (log_queue wakes it at the first line and at half full: until the time is up or the queue half full) */
        const ULONGLONG until = GetTickCount64() + ms;
        for (ULONGLONG now; log_count < LOG_BATCH_FULL && (now = GetTickCount64()) < until;)
            SleepConditionVariableSRW(&log_cv, &log_lock, (DWORD)(until - now), 0);
        /* (the write lock first, then the queue's, as log_flush takes them: holding the queue's while it waited for the write
           lock, it and a flush each held the lock the other wanted, and the game hung at its exit or at a full queue. A flush
           in between writes the lines itself, in order; the batch taken under the write lock keeps them in order after it) */
        ReleaseSRWLockExclusive(&log_lock);
        AcquireSRWLockExclusive(&log_write_lock);
        AcquireSRWLockExclusive(&log_lock);
        const int crash = log_crash_until() != 0;
        const int n = crash ? 0 : log_take_locked(batch);
        ReleaseSRWLockExclusive(&log_lock);
        if (n) log_write(batch, n);
        ReleaseSRWLockExclusive(&log_write_lock);
        if (crash) return 0;
    }
}

/* Mark each physical line so even an interrupted drain gives the builder its pre-crash context. */
static int log_raw_write_queued(const char *line, ULONGLONG until) {
    while (*line) {
        const char *end = strchr(line, '\n');
        const size_t len = end ? (size_t)(end - line) + 1 : strlen(line);
        if (!log_raw_write_locked(line, len, until, 1)) return 0;
        line += len;
    }
    return 1;
}

/* The queued lines on a crash or on a reentrant flush from the normal writer. */
static void log_drain_raw(ULONGLONG until) {
    if (!TryAcquireSRWLockExclusive(&log_lock)) return;
    if (!until || TryAcquireSRWLockExclusive(&log_raw_lock)) {
        while (log_count) {
            const char *line = log_q[log_head];
            if (until) {
                if (!log_raw_write_queued(line, until)) break;
            } else {
                DWORD written;
                WriteFile(GetStdHandle(STD_ERROR_HANDLE), line, (DWORD)strlen(line), &written, NULL);
            }
            log_head = (log_head + 1) % 2048;
            log_count--;
        }
        if (until) ReleaseSRWLockExclusive(&log_raw_lock);
    }
    ReleaseSRWLockExclusive(&log_lock);
}

static void log_out(int close) {
    if (log_async_now() <= 0) return;
    ULONGLONG until = log_crash_until();
    if (until) {
        /* The reporting thread drains the queue when it releases priority. */
        if (__atomic_load_n(&log_raw_enabled, __ATOMIC_ACQUIRE)) log_drain_raw(until);
        return;
    }
    if (log_on_writer) { log_drain_raw(0); return; }
    static char *batch[2048];
    AcquireSRWLockExclusive(&log_write_lock);
    AcquireSRWLockExclusive(&log_lock);
    until = log_crash_until();
    if (close) log_closed = 1;
    const int n = until ? 0 : log_take_locked(batch);
    ReleaseSRWLockExclusive(&log_lock);
    if (!until) log_write(batch, n);
    ReleaseSRWLockExclusive(&log_write_lock);
    if (until && __atomic_load_n(&log_raw_enabled, __ATOMIC_ACQUIRE)) log_drain_raw(until);
}
static void log_flush(void) { log_out(0); }
/* (longshot) the process's last flush (Linux's ExitProcess, which ends with _exit): the queue takes no line after its last
   batch. A line logged after it is written by its own thread, after that batch (log_queue), until the process ends */
static void log_close(void) { log_out(1); }

/* (longshot) A crash report needs no heap or CRT stream. SIGABRT can arrive with the allocator locked. Wait for the
   in-flight batch, then give the reporting thread first use of stderr. The report and queue share this deadline. */
static int log_crash_begin(void) {
    const ULONGLONG until = GetTickCount64() + LOG_CRASH_WAIT_MS;
    ULONGLONG expected = 0;
    if (!__atomic_compare_exchange_n(&log_crash_deadline, &expected, until, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED))
        return 0;
    int got = 0;
    if (!log_on_writer) {
        while (GetTickCount64() < until && !(got = TryAcquireSRWLockExclusive(&log_write_lock)))
            Sleep(1);
        if (!got) return 0;
    }
    log_on_crash_report = __atomic_load_n(&log_raw_state, __ATOMIC_ACQUIRE) == RAW_IDLE;
    if (got) ReleaseSRWLockExclusive(&log_write_lock);
    return log_on_crash_report;
}

static void log_crash_end(void) {
    log_drain_raw(log_crash_until());
    log_on_crash_report = 0;
    __atomic_store_n(&log_raw_enabled, 1, __ATOMIC_RELEASE);
}

#ifdef _WIN32   /* (the queue's lines when a crash comes before report_crash is set up, hos_commit_init; on Linux the shim's
                   filter is report_crash's alone, which starts the crash report itself) */
static LPTOP_LEVEL_EXCEPTION_FILTER log_prev_filter;

static LONG WINAPI log_crash_filter(EXCEPTION_POINTERS *e) {
    if (log_crash_begin()) log_crash_end();
    LPTOP_LEVEL_EXCEPTION_FILTER prev = __atomic_load_n(&log_prev_filter, __ATOMIC_ACQUIRE);
    return prev ? prev(e) : EXCEPTION_CONTINUE_SEARCH;
}
#endif

/* Lines are written by log_main, not by the thread that logs: a write that blocks (a console; the log file while the
   disk is busy: the render thread was seen held 140-310 ms in one line's write) holds no game thread. The host's exits
   flush the queue (hos_fatal, svcExitProcess, the window's close, atexit and Linux's ExitProcess). Crash reports drain it
   when stderr is available (report_crash/report_fatal and Windows' log_crash_filter). On Linux and the Steam Deck each
   line was written and flushed by the thread that logged it, the render thread's own lines included. HOS_LOG_SYNC=1:
   each line written by the thread that logs it, as files and pipes were before */
static int log_queue(const char *line) {
    if (log_queue_crash(line)) return 1;
    LONG on_now = log_async_now();
    if (on_now < 0) {
        AcquireSRWLockExclusive(&log_lock);
        if (log_crash_until()) {
            ReleaseSRWLockExclusive(&log_lock);
            return log_queue_crash(line);
        }
        if (log_async < 0) {
            int on = !env_on("HOS_LOG_SYNC");
            HANDLE writer = on ? CreateThread(NULL, 0, log_main, (void *)(uintptr_t)log_batch_ms(), 0, NULL) : NULL;
            if (!writer) on = 0;
            else CloseHandle(writer);   /* (never waited for: it runs as long as the process) */
#ifdef _WIN32
            if (on) {
                log_crash_init();
                __atomic_store_n(&log_prev_filter, SetUnhandledExceptionFilter(log_crash_filter), __ATOMIC_RELEASE);
            }
#endif
            if (on) atexit(log_flush);
            __atomic_store_n(&log_async, on, __ATOMIC_RELEASE);
        }
        on_now = log_async;
        ReleaseSRWLockExclusive(&log_lock);
    }
    if (!on_now) return log_queue_crash(line);
    char *s = _strdup(line);
    if (!s) return log_queue_crash(line);
    AcquireSRWLockExclusive(&log_lock);
    if (!log_closed && log_count < 2048) {
        log_q[(log_head + log_count) % 2048] = s;
        ++log_count;
        /* The append is provisional under log_lock. This check commits it before the crash transition or rolls it back
           before any consumer can see it. The crash handler can skip a busy log_lock. */
        if (!__atomic_load_n(&log_crash_deadline, __ATOMIC_SEQ_CST)) {
            /* (wake for the first line or a half-full queue: on Linux each wake is a futex call on the logging thread) */
            const int wake = log_count == 1 || log_count == LOG_BATCH_FULL;
            ReleaseSRWLockExclusive(&log_lock);
            if (wake) WakeConditionVariable(&log_cv);
            return 1;
        }
        --log_count;
    }
    const int closed = log_closed;
    ReleaseSRWLockExclusive(&log_lock);
    const int crash = log_queue_crash(line);
    free(s);
    if (crash) return 1;
    if (closed) {   /* (after the last batch, not before it: its write holds log_write_lock) */
        AcquireSRWLockExclusive(&log_write_lock);
        if (!log_queue_crash(line)) {
            fputs(line, stderr);
            fflush(stderr);
        }
        ReleaseSRWLockExclusive(&log_write_lock);
        return 1;
    }
    log_flush();
    return log_queue_crash(line);
}
#else
static int log_queue(const char *line) { (void)line; return 0; }
enum { LOG_LINE_CAP = 1100 };
static void log_crash_init(void) {}
static void log_flush(void) {}
static int log_crash_begin(void) { return 0; }
static void log_crash_end(void) {}
static void log_close(void) {}
#endif

void hos_log_flush(void) { log_flush(); }
void hos_log_close(void) { log_close(); }
void hos_log_crash_init(void) { log_crash_init(); }
int hos_log_crash_begin(void) { return log_crash_begin(); }
void hos_log_crash_end(void) { log_crash_end(); }

/* (crash-time hostcall stats: keep the raw format and use the bounded crash writer) */
void hos_log_crash_printf(const char *fmt, ...) {
    char line[LOG_LINE_CAP];
    va_list ap;
    va_start(ap, fmt);
    const int n = vsnprintf(line, sizeof line, fmt, ap);
    va_end(ap);
    if (n >= 0 && !log_queue(line)) fputs(line, stderr);
}

/* (longshot) A line's level as the log writes it: none for info, so the lines most of the log is stay as they were; "[trace] "
   after the thread's tag for the rest, which the launcher's log reads to show info and above unless asked for more */
static const char *log_level_tag(int level) {
    switch (level) {
    case HOS_LOG_ERROR: return "[error] ";
    case HOS_LOG_WARN: return "[warn] ";
    case HOS_LOG_DEBUG: return "[debug] ";
    case HOS_LOG_TRACE: return "[trace] ";
    default: return "";
    }
}

static void hos_vlog(int level, const char *fmt, va_list ap) {
    char buf[1024], line[LOG_LINE_CAP];
    vsnprintf(buf, sizeof buf, fmt, ap);
    if (!strncmp(buf, HOS_REPORT_DEVICE_LOST_PREFIX, sizeof HOS_REPORT_DEVICE_LOST_PREFIX - 1))
        hos_crash_record_fatal(NULL, HOS_CRASH_REASON_DEVICE_LOST);
    else if (!strncmp(buf, HOS_REPORT_FATAL_PREFIX, sizeof HOS_REPORT_FATAL_PREFIX - 1))
        hos_crash_record_fatal(NULL, strstr(buf, "VK_ERROR_DEVICE_LOST") ? HOS_CRASH_REASON_DEVICE_LOST : HOS_CRASH_REASON_VULKAN);
    /* (longshot) raw: the builder takes the player's home folder and name out of each line as it copies the game's stderr
       into the log (build_core::game_log) */
    snprintf(line, sizeof line, "[hos %s] %s%s\n", cur ? cur->name : "host", log_level_tag(level), buf);
    extern volatile int hos_control_on;   /* (control.c: log lines for its subscribers) */
    if (hos_control_on) {
        void hos_control_log(const char *line);
        hos_control_log(line);
    }
    if (log_queue(line)) return;
    fputs(line, stderr);
    fflush(stderr);
}

void hos_log(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    hos_vlog(HOS_LOG_INFO, fmt, ap);
    va_end(ap);
}

void hos_log_at(int level, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    hos_vlog(level, fmt, ap);
    va_end(ap);
}

void hos_fatal(Ctx *c, const char *fmt, ...) {
    if (!c) c = hos_ctx();
    hos_crash_record_fatal(c ? c->x : NULL, HOS_CRASH_REASON_FATAL);
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    log_flush();
    char fatal[1400];
    int fn = snprintf(fatal, sizeof fatal, "[hos %s] FATAL: %s", cur ? cur->name : "host", buf);
    if (fn < 0 || fn >= (int)sizeof fatal - 64) fn = (int)sizeof fatal - 64;
    if (c) fn += snprintf(fatal + fn, sizeof fatal - fn, " (lr %#llx sp %#llx)", (unsigned long long)c->x[30], (unsigned long long)c->x[31]);
    fn += snprintf(fatal + fn, sizeof fatal - fn, "\n");
    fputs(fatal, stderr);
    fflush(stderr);
    void hos_backtrace(void), hos_hostcall_stats(void);
    hos_backtrace();
    hos_hostcall_stats();
    void hos_vi_present_trace_end(void);
    hos_vi_present_trace_end();   /* (HOS_PRESENT_TRACE's rows still held: ExitProcess runs no atexit) */
    ExitProcess(3);
}

/* Traps from the lifted code (rt/a64_rt.c): name the thread, and the mod when it is its code module's, then stop. */
void a64_on_trap(Ctx *c, uint64_t pc, uint32_t insn, const char *why) {
    char module[HOS_MOD_MODULE_CAP];
    hos_fatal(c, "%s at %#llx (insn %08x)%s", why, (unsigned long long)pc, insn, hos_mod_module_at(pc, module, sizeof module));
}

static void setup_guest(HosThread *t) {
    t->tls_block = hos_sys_xalloc(0x1000, 0x1000);
    t->tlr = hos_sys_xalloc(0x200, 0x200);
    G64(t->tlr + 0x1F8) = t->guest_tt;
    t->kernel_handle = (uint32_t)InterlockedIncrement(&next_handle);
    G32(t->guest_tt + TT_HANDLE) = t->kernel_handle;
    /* (longshot) SDK 22's InternalCriticalSection::IsLockedByCurrentThread reads the owner handle from TLR+0x110
       directly (SDK 21: ThreadType+0x1B0 through TLR+0x1F8). Left 0, every free mutex looked held by the caller
       and the first heap lock aborted in pthread_mutex_lock. */
    G32(t->tlr + 0x110) = t->kernel_handle;
    t->wake = CreateEventA(NULL, FALSE, FALSE, NULL);   /* auto-reset: one signal, one wake-up */
    Ctx *c = &t->ctx;
    memset(c, 0, sizeof *c);
    c->tpidr_el0 = t->tls_block + 0x800;
    c->tpidrro_el0 = t->tlr;
    c->thread = t;
}

static void track(HosThread *t) {
    AcquireSRWLockExclusive(&threads_lock);
    if (nthreads < 1024) threads[nthreads++] = t;
    ReleaseSRWLockExclusive(&threads_lock);
}

/* Host handles of every running guest thread, for the profiler (hos_prof.c). */
int hos_thread_handles(HANDLE *out, const char **names, int max) {
    int n = 0;
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads && n < max; i++)
        if (threads[i]->handle) { out[n] = threads[i]->handle; names[n] = threads[i]->name; n++; }
    ReleaseSRWLockShared(&threads_lock);
    return n;
}

#if defined(__APPLE__)
int hos_darwin_guest_thread_name(uint64_t id, char *out, size_t cap) {
    if (!out || !cap) return 0;
    int found = 0;
    out[0] = 0;
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads; i++) {
        if (!threads[i]->handle || darwin_thread_id(threads[i]->handle) != id) continue;
        snprintf(out, cap, "%s", threads[i]->name);
        found = 1;
        break;
    }
    ReleaseSRWLockShared(&threads_lock);
    return found;
}
#endif

/* (mkw-recomp) Every guest thread's name and guest registers as of its last call out of lifted code, with its
   frame chain from x29: what each thread of a stalled game waits in (mkw_glue.c, HOS_STATS_AFTER). */
void hos_thread_dump(void) {
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads; i++) {
        const Ctx *c = &threads[i]->ctx;
        char bt[400];
        int n = 0;
        uint64_t fp = c->x[29];
        for (int k = 0; k < 12 && fp && !(fp & 15) && fp < HOS_GUEST_SPACE && n < (int)sizeof bt - 24; k++) {
            MEMORY_BASIC_INFORMATION mbi;
            if (!VirtualQuery(GP(fp), &mbi, sizeof mbi) || mbi.State != MEM_COMMIT) break;
            n += snprintf(bt + n, sizeof bt - n, " %#llx", (unsigned long long)G64(fp + 8));
            const uint64_t next = G64(fp);
            if (next <= fp) break;
            fp = next;
        }
        bt[n] = 0;
        hos_log("thread %-24s lr %#llx sp %#llx x0 %#llx; frames%s", threads[i]->name, (unsigned long long)c->x[30],
                (unsigned long long)c->x[31], (unsigned long long)c->x[0], bt);
        if (hos_game_is_mkw() && c->x[30] == 0x825c6844ULL) continue;   /* (MKW's idle thread loop) */
        /* registers (current at the call out), with the text a register (or the word it points to) leads to */
        for (int r = 0; r < 29; r++) {
            uint64_t v = c->x[r], s = 0;
            MEMORY_BASIC_INFORMATION mbi;
            for (int hop = 0; hop < 2 && v > 0x100000 && v < HOS_GUEST_SPACE - 64; hop++) {
                if (!VirtualQuery(GP(v), &mbi, sizeof mbi) || mbi.State != MEM_COMMIT) break;
                const uint8_t *p = (const uint8_t *)GP(v);
                int k = 0;
                while (k < 48 && p[k] >= 0x20 && p[k] < 0x7f) k++;
                if (k >= 6 && (p[k] == 0 || k == 48)) { s = v; break; }
                v = G64(v);
            }
            if (s) hos_log("thread %s:   x%d %#llx -> \"%.48s\"", threads[i]->name, r, (unsigned long long)c->x[r],
                           (const char *)GP(s));
        }
    }
    ReleaseSRWLockShared(&threads_lock);
}

/* HOS_FP_REPORT=1 (debugging): the FPCR / FPSR of the busiest game threads, with the thread stats */
int hos_thread_fp_report(char *out, int cap) {
    int len = 0;
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads && len < cap - 64; i++) {
        const char *nm = threads[i]->name;
        if (strstr(nm, "Main") || strstr(nm, "Worker") || strstr(nm, "Executor"))
            len += snprintf(out + len, cap - len, " %s fpcr %llx fpsr %llx;", nm,
                            (unsigned long long)threads[i]->ctx.fpcr, (unsigned long long)threads[i]->ctx.fpsr);
    }
    ReleaseSRWLockShared(&threads_lock);
    return len;
}

HosThread *hos_thread_by_handle(uint32_t h) {
    HosThread *r = NULL;
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads; i++)
        if (threads[i]->kernel_handle == h) { r = threads[i]; break; }
    ReleaseSRWLockShared(&threads_lock);
    return r;
}

/* Block on the thread's wake event (the kernel layer's lock must not be held). */
/* (HOS_CHAIN: the kernel's waits, svc mutexes, condition variables and the address arbiter, end in a wake of the
   thread itself: one key per thread, bit 62: never a guest address) */
static uint64_t wake_chain_key(HosThread *t) { return 1ULL << 62 | (uint64_t)(uintptr_t)t; }
void hos_thread_wait(HosThread *t, int64_t timeout_ns, int *timed_out) {
    DWORD ms = timeout_ns < 0 ? INFINITE : (DWORD)((timeout_ns + 999999) / 1000000);
    HOS_CHAIN(HOS_CHAIN_WAIT, wake_chain_key(t));
#ifdef TRACY_ENABLE
    HT_WAIT(tz, "kernel wait");   /* (svc mutexes, condition variables, the address arbiter: host/hos_svc.c) */
    HT_ZONE_TEXTF(tz, "lr %#llx", (unsigned long long)(hos_ctx() ? hos_ctx()->x[30] : 0));
#endif
    const int away = hos_vcore_away();
    *timed_out = WaitForSingleObject(t->wake, ms) == WAIT_TIMEOUT;
    if (away) hos_vcore_back();
    HOS_CHAIN(HOS_CHAIN_WOKE, wake_chain_key(t));
}
void hos_thread_wake(HosThread *t) {
    HOS_CHAIN(HOS_CHAIN_SIGNAL, wake_chain_key(t));
    SetEvent(t->wake);
}

HosThread *hos_thread_of(uint64_t guest_tt) {
    HosThread *r = NULL;
    AcquireSRWLockShared(&threads_lock);
    /* A ThreadType address can outlive the record that first used it. Registry order is not creation order: a destroy
       fills its hole with the last entry. The record created last on the address answers, whatever its position. */
    for (int i = 0; i < nthreads; i++)
        if (threads[i]->guest_tt == guest_tt && (!r || threads[i]->id > r->id)) r = threads[i];
    ReleaseSRWLockShared(&threads_lock);
    return r;
}

Ctx *hos_boot_main_thread(uint64_t stack_size) {
    HosThread *t = (HosThread *)calloc(1, sizeof *t);
    t->guest_tt = hos_sys_xalloc(0x400, 0x10);      /* a ThreadType for the main thread; the SDK never made one */
    t->stack_size = stack_size;
    t->stack = hos_sys_xalloc(stack_size, 0x1000);
    t->id = InterlockedIncrement64(&next_id);
    t->priority = 44;                              /* main thread priority in TOTK's NPDM range */
    t->ideal_core = 0;
    t->started = 1;
    snprintf(t->name, sizeof t->name, "MainThread");
    __atomic_store_n(&t->serial, 1, __ATOMIC_RELAXED);
    DuplicateHandle(GetCurrentProcess(), GetCurrentThread(), GetCurrentProcess(), &t->handle, 0, FALSE,
                    DUPLICATE_SAME_ACCESS);   /* a real handle, for the profiler */
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
    {
        const char *e = getenv("HOS_PROCESS_PRIORITY");
        if (!env_on("HOS_NO_PRIORITIES") && !(e && env_value_off(e)))
            SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS);
    }
#endif
    SetThreadDescription(GetCurrentThread(), L"MainThread");   /* (HOS_SAMPLE finds threads by it) */
#ifdef TRACY_ENABLE
    HT_THREAD_NAME("MainThread");
#endif
    hos_thread_pin(t->handle, t->name);
    setup_guest(t);
    t->ctx.x[31] = (t->stack + stack_size) & ~15ULL;
    cur = t;
    track(t);
    hos_vcore_back();   /* (virtual cores: before any guest code) */
    return &t->ctx;
}

static DWORD WINAPI thread_main(void *p) {
    HosThread *t = (HosThread *)p;
    cur = t;
#ifdef TRACY_ENABLE
    HT_THREAD_NAME(t->name);   /* (the guest thread's whole name: the system's keeps 15 characters on Linux) */
#endif
#if defined(__APPLE__)
    wchar_t label[48];
    AcquireSRWLockShared(&threads_lock);
    MultiByteToWideChar(CP_UTF8, 0, t->name, -1, label, 48);
    ReleaseSRWLockShared(&threads_lock);
    SetThreadDescription(GetCurrentThread(), label);   /* Darwin's kernel name can only be set by the target pthread. */
#endif
    Ctx *c = &t->ctx;
    c->x[0] = t->arg;
    c->x[30] = 0;
    c->x[31] = (t->stack + t->stack_size) & ~15ULL;
    /* (LONGSHOT_FP_NATIVE: the thread's MXCSR follows its own FPCR from its first instruction, not its maker's, which
       a thread made on Linux inherits) */
    if (hos_fp_native) a64_fpn_mxcsr(c->fpcr);
    A64Fn f = hos_game_lookup(t->entry);
    if (!f) hos_fatal(c, "thread %s: entry %#llx is not a function", t->name, (unsigned long long)t->entry);
    hos_vcore_back();   /* (virtual cores: before any guest code) */
    if (hos_trace) hos_log("thread start: entry %#llx arg %#llx", (unsigned long long)t->entry, (unsigned long long)t->arg);
    /* What the SDK's own thread entry does before the thread function (see build.py thread_hooks): nnmusl's start
       hook gives the thread its TLS (thread pointer with the DTV at TP+8, every module's TLS block) and leaves the
       thread pointer at TLR+0x1F0. Without it every thread would share one DTV, and so every thread_local. */
    const A64Image *im = hos_game_image();
    uint64_t hook = im->thread_start_hook ? G64(im->thread_start_hook) : 0;
    if (hook) {
        c->x[0] = t->guest_tt;
        hos_game_icall(c, hook);
        if (G64(t->tlr + 0x1F0)) c->tpidr_el0 = G64(t->tlr + 0x1F0);
        if (hos_trace || env_on("HOS_TLS_TRACE"))
            hos_log("thread %s: TLS hook gave TP %#llx, DTV %#llx; ideal core %d mask %#llx priority %d", t->name,
                    (unsigned long long)c->tpidr_el0, (unsigned long long)G64(c->tpidr_el0 + 8), t->ideal_core,
                    (unsigned long long)t->core_mask, t->priority);
        c->x[31] = (t->stack + t->stack_size) & ~15ULL;
    }
    c->x[0] = t->arg;
    c->x[30] = 0;
    a64_enter(f, c);
    hook = im->thread_exit_hook ? G64(im->thread_exit_hook) : 0;
    if (hook) {
        c->x[0] = t->guest_tt;
        hos_game_icall(c, hook);
    }
    if (hos_trace) hos_log("thread exit");
    hos_vcore_away();
    return 0;
}

/* (longshot) A thread's or fiber's stack, as the game hands it over: its pages marked. The stores through SP mark nothing
   (builder/crates/passes/src/marks.rs), so the renderer's write-back of an evicted texture that had this memory before would
   take it for unused and put texels over a sleeping thread's frames (gpu/vk/vk_memory.cpp memory_publish) */
static void stack_given(uint64_t stack, uint64_t size) {
    if (stack && size && hos_guest_range(stack, size)) HOS_WRITTEN(GP(stack), (size_t)size);
}

HosThread *hos_thread_create(uint64_t guest_tt, uint64_t entry, uint64_t arg, uint64_t stack, uint64_t stack_size,
                             int priority, int core) {
    HosThread *t = (HosThread *)calloc(1, sizeof *t);
    t->guest_tt = guest_tt;
    t->entry = entry;
    t->arg = arg;
    t->stack = stack;
    t->stack_size = stack_size;
    stack_given(stack, stack_size);
    t->priority = priority;
    t->ideal_core = core;
    t->id = InterlockedIncrement64(&next_id);
    snprintf(t->name, sizeof t->name, "Thread_%llx", (unsigned long long)entry);
    setup_guest(t);   /* FPCR starts at 0, as the kernel does it; TOTK sets FZ itself (nnMain+0x474, thread entries) */
    track(t);
    return t;
}

void hos_thread_start(HosThread *t) {
    if (t->started) return;
    t->started = 1;
    /* Host stack: lifted code nests a C call per guest call, so give it plenty. */
    t->handle = CreateThread(NULL, 64 << 20, thread_main, t, STACK_SIZE_PARAM_IS_A_RESERVATION, NULL);
    if (!t->handle) hos_fatal(NULL, "CreateThread failed for %s", t->name);
    if (t->name[0]) {   /* (named before it started: the OS name too, for profilers and HOS_SAMPLE) */
        wchar_t w[48];
        MultiByteToWideChar(CP_UTF8, 0, t->name, -1, w, 48);
        SetThreadDescription(t->handle, w);
    }
    hos_thread_pin(t->handle, t->name);
    pin_by_core(t);
#ifdef __EMSCRIPTEN__
    { void web_thread_named(HANDLE t, const char *name); web_thread_named(t->handle, t->name); }
#endif
}

void hos_thread_join(HosThread *t) {
    if (!t->handle) return;
#ifdef TRACY_ENABLE
    HT_WAIT(tz, "thread join");
    HT_ZONE_TEXTF(tz, "%s", t->name);
#endif
    const int away = hos_vcore_away();
    /* (EvilOOT, 11-07: a freeze after Load, one thread joining another for good: a join of over 10 s says who joins whom, once) */
    if (WaitForSingleObject(t->handle, 10000) == WAIT_TIMEOUT) {
        HosThread *self = hos_self();
        hos_log("thread %s: joining %s for 10 s", self ? hos_thread_name(self) : "?", t->name);
        WaitForSingleObject(t->handle, INFINITE);
    }
    if (away) hos_vcore_back();
}

/* (longshot) The frame trace's main-thread columns (RX_VK_FRAME_TRACE, through MkwVkHost thread_times): the thread named name's
   time so far, in ns: [0] waiting for a virtual core, [1] blocked (in a wait, a sleep or a join, the core given up), both counted
   only while hos_fps_timing is on, and [2] its CPU time. 0 when no thread has that name. On Windows the CPU time is the
   thread's cycle count (as hos_thread_cpu_ns), not GetThreadTimes: those step by the scheduler's 15.6 ms tick, so a frame's
   difference read 0 or 15.6 ms and only a long run's mean meant anything */
#ifdef _WIN32
static double thread_cycle_ns(void);
#endif
int hos_thread_times_of(const char *name, int64_t out[3]) {
    int found = 0;
    out[0] = out[1] = out[2] = 0;
#ifdef _WIN32
    /* (one clock for the run: the cycles when the system keeps a count that goes with the timestamp counter; asked before
       the lock, the first ask measuring for 1 ms) */
    const double per = thread_cycle_ns();
#endif
    AcquireSRWLockShared(&threads_lock);
    for (int i = 0; i < nthreads && !found; i++) {
        HosThread *t = threads[i];
        if (strcmp(t->name, name)) continue;
        found = 1;
        out[0] = t->vc_wait_total, out[1] = t->blocked_total;
#ifdef _WIN32
        unsigned long long cycles;
        if (per > 0) {
            if (t->handle && QueryThreadCycleTime(t->handle, &cycles)) out[2] = (int64_t)((double)cycles * per);
            continue;
        }
#endif
        FILETIME c, e, k, u;
        if (t->handle && GetThreadTimes(t->handle, &c, &e, &k, &u))
            out[2] = (int64_t)(((uint64_t)k.dwHighDateTime << 32 | k.dwLowDateTime) + ((uint64_t)u.dwHighDateTime << 32 | u.dwLowDateTime)) * 100;
    }
    ReleaseSRWLockShared(&threads_lock);
    return found;
}

void hos_thread_destroy(HosThread *t) {
    AcquireSRWLockExclusive(&threads_lock);
    for (int i = 0; i < nthreads; i++)
        if (threads[i] == t) { threads[i] = threads[--nthreads]; break; }
    ReleaseSRWLockExclusive(&threads_lock);
    if (t->handle) CloseHandle(t->handle);
    if (t->wake) CloseHandle(t->wake);
    hos_setjmp_forget(&t->ctx);
    free(t);
}

/* The frame's serial threads: the game's game thread (sead::MainThread, the boot thread's MainThread before the game names
   it) and its Presentation Thread. A frame waits on each in turn, so a wait of theirs that ends late ends the frame late;
   the host keeps their short waits short (sleep_ns's pollers, the spin before a wait sleeps: hos_spin_ns). By name, as
   the game names them: kept in the thread's record when it is named, not read from the name while it may change. */
static int serial_name(const char *name) { return strstr(name, "MainThread") || !strcmp(name, "Presentation Thread"); }
int hos_thread_serial(const HosThread *t) { return t && __atomic_load_n(&t->serial, __ATOMIC_RELAXED); }

/* The processors this process may run on (its affinity mask, as the game starts with it): Windows with one processor
   group, Linux sched_getaffinity (falling back to _SC_NPROCESSORS_ONLN); 0 = not known (more than one group, or
   elsewhere). Up to SHORT_SLEEP_TIMER_THREADS of them, the host keeps the behaviour measured best there (sleep_ns's
   timer, hos_spin_ns's one spin). */
enum { SHORT_SLEEP_TIMER_THREADS = 6 };
static int process_threads(void) {
    int threads = 0;
#if defined(_WIN32)   /* (measured on Windows only) */
    /* (with more than one processor group the mask is one group's, not the process's: not known then) */
    DWORD_PTR proc = 0, sys = 0;
    if (GetActiveProcessorGroupCount() == 1 && GetProcessAffinityMask(GetCurrentProcess(), &proc, &sys))
        threads = __builtin_popcountll((uint64_t)proc);
#elif defined(__linux__)
    cpu_set_t set;
    CPU_ZERO(&set);
    if (sched_getaffinity(0, sizeof(set), &set) == 0) {
        const int n = CPU_COUNT(&set);
        if (n > 0) threads = n;
    }
    if (threads <= 0) {
        const long n = sysconf(_SC_NPROCESSORS_ONLN);
        if (n > 0) threads = (int)n;
    }
#endif
    return threads;
}

/* How long a wait spins before it sleeps (nn_os_sync.c's events, queues and mutexes; hos_svc.c's mutexes), in ns, for the
   calling thread: HOS_SPIN_US (20 us) on the frame's serial threads, HOS_SPIN_OTHER_US (5 us, never more than HOS_SPIN_US)
   on the others, where there are more than SHORT_SLEEP_TIMER_THREADS processors. With 6 or fewer (or not known), every
   thread keeps HOS_SPIN_US unless HOS_SPIN_OTHER_US is set: there the short spin saved no CPU and cost 1.6 % fps (6 pairs,
   Hyrule, 6 of 16 processors), as a 24-thread run with only 2 pollers did (1.7 %). A sleeper runs again 6.6-8.4 us after its signal (HOS_WAKE_LAT, Hyrule), so a spin much longer than that
   mostly burns its thread's time: 90 % of the spin's 15 % of a core in Hyrule was on the job workers and the actor
   executors. 5 us for every thread cut the process's CPU a frame 3.3 % at the same fps (6 pairs, Hyrule, 16 threads); the
   serial threads keep 20 us, as their wait ends are on the frame's path. HOS_SPIN_OTHER_US=20: as before, one spin for all;
   HOS_SPIN_US=0: no spin. */
int64_t hos_spin_ns(void) {
    static int64_t both = -1;   /* (the serial threads' ns << 32 | the others': one atomic word, chosen once) */
    int64_t b = __atomic_load_n(&both, __ATOMIC_RELAXED);
    if (b < 0) {
        const char *e = getenv("HOS_SPIN_US"), *o = getenv("HOS_SPIN_OTHER_US");
        int64_t s = e ? atoll(e) : 20, other = o ? atoll(o) : process_threads() > SHORT_SLEEP_TIMER_THREADS ? 5 : s;   /* (us, clamped before they become ns) */
        s = (s < 0 ? 0 : s > 1000000 ? 1000000 : s) * 1000;
        other = (other < 0 ? 0 : other > 1000000 ? 1000000 : other) * 1000;
        other = other > s ? s : other;
        b = s << 32 | other;
        __atomic_store_n(&both, b, __ATOMIC_RELAXED);
    }
    return hos_thread_serial(hos_self()) ? b >> 32 : b & 0xFFFFFFFF;
}

void hos_thread_set_name(HosThread *t, const char *name) {
    char copy[sizeof t->name];
    snprintf(copy, sizeof copy, "%s", name);
    AcquireSRWLockExclusive(&thread_name_lock);
    snprintf(t->name, sizeof t->name, "%s", copy);
    __atomic_store_n(&t->serial, serial_name(copy), __ATOMIC_RELAXED);   /* (atomic: SetThreadName may name another thread) */
    ReleaseSRWLockExclusive(&thread_name_lock);
#ifdef TRACY_ENABLE
    if (t == cur) HT_THREAD_NAME(copy);   /* (another thread's: Tracy shows the system's name, set below) */
#endif
    if (t->handle) {
        wchar_t w[48];
        MultiByteToWideChar(CP_UTF8, 0, copy, -1, w, 48);
        SetThreadDescription(t->handle, w);
        hos_thread_pin(t->handle, copy);
    }
}

/* HOS_PIN=<name part>=<hex mask>,...[,*=<hex mask>] (experiment): host CPU affinity by thread name (game threads as
   they are named or started, host threads as they register); "*" for every other named thread. The first matching
   entry wins. (2026-10-20: the castle's MainThread and ModuleSystem workers each on a physical core of their own, the
   rest elsewhere, was slower than Windows' own scheduling: 63-68 against 69-71 fps.) */
/* HOS_PRIO=<name part>=<level>,... (experiment, same matching): host thread priority, -2 (lowest) to 2 (highest).
   (10-20: MainThread, ModuleSystem workers and BaseProc executors above normal: no change at the castle) */
typedef struct { char pat[40]; long long value; } NameSpec;
static int parse_name_specs(const char *e, NameSpec *out, int max, int base) {
    int n = 0;
    while (e && *e && n < max) {
        const char *eq = strchr(e, '='), *end = strchr(e, ',');
        if (!end) end = e + strlen(e);
        if (!eq || eq > end) break;
        snprintf(out[n].pat, sizeof out[n].pat, "%.*s", (int)(eq - e), e);
        out[n++].value = strtoll(eq + 1, NULL, base);
        e = *end ? end + 1 : end;
    }
    return n;
}
static const NameSpec *match_name_spec(const NameSpec *s, int n, const char *name) {
    for (int i = 0; i < n; i++)
        if (strcmp(s[i].pat, "*") ? strstr(name, s[i].pat) != NULL : 1) return &s[i];
    return NULL;
}
/* The last physical core (its logical processors' mask), kept for the Vulkan back end's replay thread (gpu/vk
   vk_replay.cpp pins it there): the game's threads run on the others. The replay is on the frame's critical path
   (MKW waits for the last frame's GPU work before it submits the next), and on a core shared with game threads
   it ran ~1.7x slower than alone. Only on machines with 8+ logical processors; HOS_RESERVE_CORE=0: none.
   (longshot) On a CPU with cores of more than one kind, the last core of the fastest kind: the last core of all is an
   efficiency core on Intel's hybrid CPUs (an i7-12700K's logical processors 16-19), the slowest place for the replay
   (an i7-13700K's Kokiri Forest: 48.7 fps with it there, 60 on a performance core). EfficiencyClass is higher the faster
   the core, and the same for every core of a CPU of one kind (the last core, as before). Only with 4+ cores of the
   fastest kind (8+ logical processors always have them on a CPU of one kind): a laptop's 2 performance cores and 8
   efficiency ones (i5-1235U) would keep one of the two from the game; then none is kept. The calling thread's
   processor group's cores: the masks the affinity calls take are its group's. On Linux the same choice from
   /sys/devices/cpu_core/cpus (Intel's hybrid CPUs; last_fastest_core below); without that file, the last core, as before.
   Every way, only among the cores the process may run on wholly (its affinity mask: process_cpus, #522). */
/* (longshot) The cores that share the largest L3, on a CPU whose cores do not all share one of the same size: AMD's X3D CPUs
   with two CCDs (7900X3D, 7950X3D, 9900X3D, 9950X3D) have the 3D V-Cache on one CCD only (96 MB against 32 MB). Windows
   moves a game there only when its Game Bar knows the program as a game; this one it does not know, so its threads ran on
   both, and the replay's reserved core (the last one) is on the CCD without the cache. On a 9950X3D (SMT off), Castle Town's
   market (2,300 draws): the replay 11.5-12.3 ms a frame and 57-58 fps as it was (the slowest two seconds 54), 10.1-10.5 ms and
   59.9 fps (58.7) with the game's threads kept to the first CCD. So they are kept to those cores. 0 for none: one L3 for all, L3s
   of one size (a 7950X, both CCDs alike), L3s that do not all share as many logical processors (a hybrid CPU's two kinds of
   core: a Ryzen AI 9 HX 370 has 4 Zen 5 cores on a 16 MB L3 and 8 Zen 5c on an 8 MB one, and the game is not squeezed onto the 4;
   an X3D's CCDs are alike but for the cache), or fewer than 8 cores on the largest (the 12-core 7900X3D and 9900X3D have 6 there:
   not measured, left as they were). Measured with SMT off only: with it the 8 cores are 16 logical processors.
   HOS_CACHE_CORES=0: none. Windows only, as the reserved core's choice above: Linux keeps the last core, which on these CPUs is
   on the CCD without the cache.
   (the choice: each L3's logical processor mask and size, n of them, and each core's mask, ncores of them.
   host/tests/threads/reserved_core.cpp) */
static uint64_t pick_cache_cores(const uint64_t *masks, const uint64_t *sizes, int n, const uint64_t *cores, int ncores) {
    uint64_t best = 0, most = 0, least = ~0ull;
    int width = 0, alike = 1;   /* (how many logical processors an L3 is shared by, and whether all are shared by as many) */
    for (int i = 0; i < n; i++) {
        if (!masks[i] || !sizes[i]) continue;
        if (!width) width = __builtin_popcountll(masks[i]);
        else if (__builtin_popcountll(masks[i]) != width) alike = 0;
        if (sizes[i] > most) most = sizes[i], best = masks[i];
        else if (sizes[i] == most) best |= masks[i];   /* (several of the largest size: all of them) */
        if (sizes[i] < least) least = sizes[i];
    }
    if (!best || least == most || !alike) return 0;
    int physical = 0;
    for (int i = 0; i < ncores; i++) physical += (cores[i] & best) != 0;
    if (physical < 8) return 0;
    return best;
}
/* (longshot) The logical processors this process may run on (its affinity mask: `start /affinity`, a launcher's, Process
   Lasso's, taskset's), for the reserved core's choice; every one when the mask cannot be read (Windows gives 0 for a process
   with threads in more than one processor group) */
static uint64_t process_cpus(void) {
    DWORD_PTR proc = 0, sys = 0;
    if (!GetProcessAffinityMask(GetCurrentProcess(), &proc, &sys) || !proc) return ~0ull;
    return (uint64_t)proc;
}
/* (the choice: the cores' logical processor masks and EfficiencyClass, n of them, among the cores whose logical processors
   are all in allowed (process_cpus); 0 for none. A core outside the process's mask is no candidate and is not counted: the
   replay thread cannot be pinned there (Windows refuses the mask; Linux lets the thread leave the set it was given), and
   the game's threads would lose a core of the mask's for nothing. As #522's fallback below, which the enhanced choice
   skipped: under 0x0FFF of 16 the last core of all, 0xC000, was kept, the replay's pin was refused and the log said it held.
   host/tests/threads/reserved_core.cpp) */
static uint64_t pick_reserved_core(const uint64_t *masks, const unsigned char *classes, int n, uint64_t allowed) {
    uint64_t last = 0;
    int best = -1, fast = 0, logical = 0;
    for (int i = 0; i < n; i++) {
        if (!masks[i] || (masks[i] & ~allowed)) continue;
        logical += __builtin_popcountll(masks[i]);
        if ((int)classes[i] > best) {
            best = classes[i], last = masks[i], fast = 1;
        } else if ((int)classes[i] == best) {
            fast++;
            if (masks[i] > last) last = masks[i];
        }
    }
    if (logical < 8 || fast < 4) return 0;

    // One-time debug logging
    static bool logged = false;
    if (!logged) {
        logged = true;
        hos_log("vk: reserved core selection: %d cores, %d logical, best class=%d, fast cores=%d, selected=%#llx "
                "(of the logical processors %#llx)", n, logical, best, fast, (unsigned long long)last,
                (unsigned long long)allowed);
        for (int i = 0; i < n; i++) {
            if (masks[i]) {
                hos_log("vk:   core %d: mask=%#llx, class=%d, popcount=%d",
                        i, (unsigned long long)masks[i], classes[i], __builtin_popcountll(masks[i]));
            }
        }
    }
    return last;
}
#if defined(_WIN32)
/* (pick_cache_cores over the calling thread's group's L3 caches; 0: no such split, or HOS_CACHE_CORES=0) */
uint64_t hos_cache_cpus(void) {
    static uint64_t mask = ~0ull;
    if (mask != ~0ull) return mask;
    mask = 0;
    if (!env_on_or("HOS_CACHE_CORES", 1)) return mask;
    static uint64_t masks[64], sizes[64], cores[256];
    DWORD len = 0;
    int n = 0, ncores = 0;
    GROUP_AFFINITY ga;
    const WORD group = GetThreadGroupAffinity(GetCurrentThread(), &ga) ? ga.Group : 0;
    if (GetLogicalProcessorInformationEx(RelationCache, NULL, &len) || GetLastError() != ERROR_INSUFFICIENT_BUFFER) return mask;
    char *buf = (char *)malloc(len);
    if (buf && GetLogicalProcessorInformationEx(RelationCache, (SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *)buf, &len))
        for (DWORD at = 0; at < len && n < 64;) {
            const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *e = (const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *)(buf + at);
            if (!e->Size) break;
            if (e->Relationship == RelationCache && e->Cache.Level == 3 && e->Cache.GroupMask.Group == group) {
                masks[n] = (uint64_t)e->Cache.GroupMask.Mask;
                sizes[n] = e->Cache.CacheSize;
                n++;
            }
            at += e->Size;
        }
    free(buf);
    len = 0;   /* (and the group's cores: how many of them the largest L3 has) */
    if (GetLogicalProcessorInformationEx(RelationProcessorCore, NULL, &len) || GetLastError() != ERROR_INSUFFICIENT_BUFFER) return mask;
    buf = (char *)malloc(len);
    if (buf && GetLogicalProcessorInformationEx(RelationProcessorCore, (SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *)buf, &len))
        for (DWORD at = 0; at < len && ncores < 256;) {
            const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *e = (const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *)(buf + at);
            if (!e->Size) break;
            if (e->Relationship == RelationProcessorCore && e->Processor.GroupCount && e->Processor.GroupMask[0].Group == group)
                cores[ncores++] = (uint64_t)e->Processor.GroupMask[0].Mask;
            at += e->Size;
        }
    free(buf);
    mask = pick_cache_cores(masks, sizes, n, cores, ncores);
    if (mask) {
        uint64_t most = 0, least = ~0ull;
        for (int i = 0; i < n; i++) {
            if (sizes[i] > most) most = sizes[i];
            if (sizes[i] && sizes[i] < least) least = sizes[i];
        }
        hos_log("threads: the game's on logical processors %#llx, the cores that share the largest L3 (%llu MB; the others' is "
                "%llu MB). HOS_CACHE_CORES=0: every core", (unsigned long long)mask, (unsigned long long)(most >> 20),
                (unsigned long long)(least >> 20));
    }
    return mask;
}
/* (pick_reserved_core over the calling thread's group's cores; *cores: how many, 0 when they could not be read) */
static uint64_t last_fastest_core_legacy(int *cores) {
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION info[256];
    DWORD len = sizeof info;
    if (!GetLogicalProcessorInformation(info, &len)) {
        hos_log("vk: GetLogicalProcessorInformation failed: %lu", GetLastError());
        return 0;
    }

    int logical = 0;
    int current_core = 0, listed = 0;
    uint64_t masks[256];
    unsigned char classes[256];
    const uint64_t allowed = process_cpus();   /* (longshot: the cores the process may run on wholly, as pick_reserved_core) */

    int pcore_candidates = 0;
    int ecore_candidates = 0;

    for (DWORD i = 0; i < len / sizeof info[0] && current_core < 256; i++) {
        if (info[i].Relationship == RelationProcessorCore) {
            uint64_t mask = (uint64_t)info[i].ProcessorMask;
            listed++;
            if (mask & ~allowed) continue;
            int popcount = __builtin_popcountll(mask);
            logical += popcount;

            // Heuristic: cores with 2+ logical processors = P-cores (with HT)
            // cores with 1 logical processor = E-cores (no HT)
            if (popcount >= 2) {
                classes[current_core] = 1;  // P-core
                pcore_candidates++;
            } else {
                classes[current_core] = 0;  // E-core
                ecore_candidates++;
            }
            masks[current_core] = mask;
            current_core++;
        }
    }

    *cores = listed;

    hos_log("vk: legacy API fallback: %d cores, %d logical, P-candidates=%d, E-candidates=%d (of the logical processors %#llx)",
            current_core, logical, pcore_candidates, ecore_candidates, (unsigned long long)allowed);

    // If mixed core types detected, use enhanced picker
    if (pcore_candidates > 0 && ecore_candidates > 0) {
        hos_log("vk: Intel hybrid CPU detected via legacy API heuristic");
        return pick_reserved_core(masks, classes, current_core, allowed);
    }

    // Single CPU type - use original logic (last core)
    uint64_t last = 0;
    for (int i = 0; i < current_core; i++) {
        if ((uint64_t)masks[i] > last) last = (uint64_t)masks[i];
    }
    if (logical >= 8) return last;
    return 0;
}

/* (pick_reserved_core over the calling thread's group's cores; *cores: how many, 0 when they could not be read) */
static uint64_t last_fastest_core(int *cores) {
    static uint64_t masks[256];
    static unsigned char classes[256];
    DWORD len = 0;
    int n = 0;
    *cores = 0;
    GROUP_AFFINITY ga;
    const WORD group = GetThreadGroupAffinity(GetCurrentThread(), &ga) ? ga.Group : 0;
    if (GetLogicalProcessorInformationEx(RelationProcessorCore, NULL, &len) || GetLastError() != ERROR_INSUFFICIENT_BUFFER) {
        hos_log("vk: GetLogicalProcessorInformationEx failed: %lu", GetLastError());
        return last_fastest_core_legacy(cores);
    }
    char *buf = (char *)malloc(len);
    if (!buf) {
        hos_log("vk: failed to allocate buffer for processor info");
        return last_fastest_core_legacy(cores);
    }

    bool success = false;
    if (GetLogicalProcessorInformationEx(RelationProcessorCore, (SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *)buf, &len)) {
        for (DWORD at = 0; at < len && n < 256;) {
            const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *e = (const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX *)(buf + at);
            if (!e->Size) break;
            if (e->Relationship == RelationProcessorCore && e->Processor.GroupCount && e->Processor.GroupMask[0].Group == group) {
                masks[n] = (uint64_t)e->Processor.GroupMask[0].Mask;
                classes[n] = e->Processor.EfficiencyClass;
                n++;
            }
            at += e->Size;
        }
        success = true;
    }

    free(buf);

    if (!success || n == 0) {
        hos_log("vk: extended API failed or no cores found, trying legacy API with Intel hybrid detection");
        return last_fastest_core_legacy(cores);
    }

    *cores = n;
    return pick_reserved_core(masks, classes, n, process_cpus());
}
#endif
#if !defined(_WIN32) && !defined(__EMSCRIPTEN__)
/* (longshot) A Linux cpulist ("0-7", "0-11,16-19") as a mask of logical processors 0-63; 0 when it does not parse.
   (host/tests/threads/reserved_core.cpp) */
static uint64_t parse_cpu_list(const char *s) {
    uint64_t mask = 0;
    while (*s && *s != '\n') {
        char *end;
        long a = strtol(s, &end, 10), b = a;
        if (end == s || a < 0) return 0;
        s = end;
        if (*s == '-') {
            b = strtol(++s, &end, 10);
            if (end == s || b < a) return 0;
            s = end;
        }
        for (long i = a; i <= b && i < 64; i++) mask |= 1ull << i;
        if (*s == ',') s++;
        else if (*s && *s != '\n') return 0;
    }
    return mask;
}
/* (longshot) Linux: Windows' EfficiencyClass has no file of its own, but on Intel's hybrid CPUs the kernel lists the
   performance cores' logical processors in /sys/devices/cpu_core/cpus (the hybrid PMU; the efficiency cores are in
   cpu_atom). Without it the last core was kept, and on those CPUs that is an efficiency core: a Core Ultra 7 265KF's
   logical processor 19 (P-cores 0-7, E-cores 8-19). Those cores are class 1, the others 0, and pick_reserved_core
   chooses as on Windows. *cores: 0 when the file is not there (a CPU of one kind, AMD, an older kernel): as before. */
static uint64_t last_fastest_core(int *cores) {
    *cores = 0;
    char line[256] = {0};
    FILE *f = fopen("/sys/devices/cpu_core/cpus", "r");
    if (!f) return 0;
    const bool read = fgets(line, sizeof line, f) != NULL;
    fclose(f);
    const uint64_t fast = read ? parse_cpu_list(line) : 0;
    if (!fast) return 0;
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION info[64];
    DWORD len = sizeof info;
    if (!GetLogicalProcessorInformation(info, &len)) return 0;
    uint64_t masks[64];
    unsigned char classes[64];
    int n = 0;
    for (DWORD i = 0; i < len / sizeof info[0] && n < 64; i++)
        if (info[i].Relationship == RelationProcessorCore) {
            masks[n] = (uint64_t)info[i].ProcessorMask;
            classes[n] = (masks[n] & fast) != 0;
            n++;
        }
    *cores = n;
    return pick_reserved_core(masks, classes, n, process_cpus());
}
#endif
uint64_t hos_reserved_cpus(void) {
#if defined(__APPLE__)
    static volatile LONG noted;
    if (!InterlockedCompareExchange(&noted, 1, 0))
        hos_log("vk: Darwin has no supported logical-CPU binding mask: no physical core is reserved (HOS_RESERVE_CORE/MASK unavailable)");
    return 0;
#else
    static uint64_t mask = ~0ull;
    if (mask != ~0ull) return mask;
    mask = 0;

    // Allow explicit hex mask override for testing
    const char* override = getenv("HOS_RESERVE_CORE_MASK");
    if (override) {
        char* endptr;
        mask = strtoull(override, &endptr, 16);
        if (*endptr != '\0') {
            hos_log("vk: HOS_RESERVE_CORE_MASK '%s' is not a valid hex value, ignoring", override);
            mask = 0;
        } else {
            hos_log("vk: HOS_RESERVE_CORE_MASK override: %#llx", (unsigned long long)mask);
        }
        return mask;
    }

    // The Steam Deck Zen 2 has 4 physical / 8 logical CPUs. Reserving one
    // physical core for replay leaves only 3 cores for the game's work and
    // can recreate the submission bottleneck on small multicore devices.
    // An explicit HOS_RESERVE_CORE setting remains an opt-in override.
    const char* reserve = getenv("HOS_RESERVE_CORE");
    if (!reserve && deck_identity_read() != DECK_ID_UNKNOWN) {
        hos_log("vk: Steam Deck: no replay core reserved (HOS_RESERVE_CORE=1 opts in)");
        return mask;
    }

    if (!env_on_or("HOS_RESERVE_CORE", 1)) {
        hos_log("vk: HOS_RESERVE_CORE=0, no core reserved");
        return mask;
    }
#if defined(_WIN32)
    /* (longshot) none where the game is kept to the cores of the largest L3 (hos_cache_cpus): they are 8 cores on the CPUs
       measured (a 9950X3D, SMT off), and with one of them kept for the replay the game's threads had 7. In the market the replay
       then took 9.8-10.0 ms a frame but the frame rate stayed at 56.9-57.4; with the 8 shared, 10.1-10.5 ms and 59.9 fps.
       HOS_RESERVE_CORE=1: the last core of the fastest kind is kept all the same, as on other CPUs. That is normally a core of
       the other CCD, not the cache core of the 9.8-10.0 ms above, and the game's threads then have all of the cache cores */
    if (hos_cache_cpus() && !env_on("HOS_RESERVE_CORE")) return mask;
    {
        int cores = 0;
        const uint64_t fast = last_fastest_core(&cores);
        if (cores) {
            mask = fast;
            hos_log("vk: reserved core mask (enhanced): %#llx (%d cores; a core the process may run on wholly, of %#llx)",
                    (unsigned long long)mask, cores, (unsigned long long)process_cpus());
            return mask;
        }
    }
#elif !defined(__EMSCRIPTEN__)
    {
        int cores = 0;
        const uint64_t fast = last_fastest_core(&cores);
        if (cores) {
            mask = fast;
            hos_log("vk: reserved core mask (hybrid, /sys/devices/cpu_core): %#llx (%d cores; a core the process may run on "
                    "wholly, of %#llx)", (unsigned long long)mask, cores, (unsigned long long)process_cpus());
            return mask;
        }
    }
#endif
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION info[256];
    DWORD len = sizeof info;
    if (!GetLogicalProcessorInformation(info, &len)) return mask;
    /* (longshot) of the processors this process may run on. A process kept to some of them (taskset, a launcher's
       affinity) had the PC's last core kept all the same, outside its set, and a thread may leave the set: the replay ran
       there, beside whatever else did. A timed session kept to one CCD of a 7900X (CPUs 0-5,12-17) replayed on CPUs 11 and
       23 of the other, with the builds: frames of 2-8 s whenever one ran, and a 13th core when none did. A core counts
       when all its logical processors are allowed; with every processor allowed, the last core as before. (The choices
       above keep the same rule: pick_reserved_core) */
    const uint64_t proc = process_cpus();
    int logical = 0;
    uint64_t last = 0;
    for (DWORD i = 0; i < len / sizeof info[0]; i++)
        if (info[i].Relationship == RelationProcessorCore && !((uint64_t)info[i].ProcessorMask & ~proc)) {
            logical += __builtin_popcountll((uint64_t)info[i].ProcessorMask);
            if ((uint64_t)info[i].ProcessorMask > last) last = (uint64_t)info[i].ProcessorMask;
        }
    if (logical >= 8) mask = last;
    hos_log("vk: reserved core mask (fallback): %#llx", (unsigned long long)mask);
    return mask;
#endif
}

void hos_thread_pin(void *h, const char *name) {
    const uint64_t reserved = hos_reserved_cpus();
#if defined(_WIN32)
    const uint64_t cache = hos_cache_cpus();   /* (longshot: the cores of the largest L3, when the CPU's differ) */
#else
    const uint64_t cache = 0;
#endif
    if (reserved || cache) {
        DWORD_PTR proc = 0, sys = 0;
        GetProcessAffinityMask(GetCurrentProcess(), &proc, &sys);
        uint64_t may = (uint64_t)proc;
        if (cache && (may & cache)) may &= cache;
        if (may & ~reserved) SetThreadAffinityMask(h, (DWORD_PTR)(may & ~reserved));
    }
    static NameSpec pins[24], prios[24];
    static int npins = -1, nprios;
    static SRWLOCK lk = SRWLOCK_INIT;
    AcquireSRWLockExclusive(&lk);
    if (npins < 0) {
        npins = parse_name_specs(getenv("HOS_PIN"), pins, 24, 16);
        nprios = parse_name_specs(getenv("HOS_PRIO"), prios, 24, 10);
    }
    ReleaseSRWLockExclusive(&lk);
    const NameSpec *p = match_name_spec(pins, npins, name);
    if (p && p->value) {
        const DWORD_PTR previous = SetThreadAffinityMask(h, (DWORD_PTR)p->value);
#if defined(__APPLE__)
        if (!previous) hos_log("threads: cannot apply HOS_PIN for %s on Darwin (error %lu)", name, (unsigned long)GetLastError());
#else
        (void)previous;
#endif
    }
    static const int levels[5] = {THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
                                  THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST};
    if ((p = match_name_spec(prios, nprios, name)) && p->value >= -2 && p->value <= 2)
        SetThreadPriority(h, levels[p->value + 2]);
    else if (strstr(name, "OptimizeChange") && !env_on("HOS_OCB_NORMAL")) {
        /* (the game's OptimizeChangeBank (guest priority 27, a background thread) walks every placed object of the
           area by name, again and again (Kokiri: ~344 names, ~250k lookups a second). On the console it only gets the
           time nothing more important wants; at the host's normal priority it took the renderer's and the driver's
           cores and the frame waited (Kokiri, RX 6600 + 5600G: 17-20 fps; lowest: 21-28). HOS_OCB_NORMAL=1: as before) */
        SetThreadPriority(h, THREAD_PRIORITY_LOWEST);
    }
}

/* ---- time ------------------------------------------------------------------------------------------------ */
uint64_t hos_ticks(void) { return a64_cntpct_host(); }

int64_t hos_now_ns(void) {
    static LARGE_INTEGER freq;
    static int64_t ns_per_tick;
    LARGE_INTEGER now;
    if (!freq.QuadPart) {
        LARGE_INTEGER f;
        QueryPerformanceFrequency(&f);
        ns_per_tick = 1000000000LL % f.QuadPart == 0 ? 1000000000LL / f.QuadPart : 0;
        freq = f;
    }
    QueryPerformanceCounter(&now);
    if (ns_per_tick) return (int64_t)now.QuadPart * ns_per_tick;
    return (int64_t)((now.QuadPart / freq.QuadPart) * 1000000000LL + (now.QuadPart % freq.QuadPart) * 1000000000LL / freq.QuadPart);
}

static void sleep_ns(int64_t ns, int guest);
/* How sleeps under a millisecond wait: 0, all yield until their time; 1, the game's own (SleepThread) wait on the timer,
   which wakes about 0.5 ms late, and the host's (the frame limiter, the audio renderer) yield; 2, all wait on the timer.
   asked: the value of HOS_SHORT_SLEEP_TIMER, NULL when it is not set; set, it is read by env_on's rule (on: the timer for
   all, 2; off: yielding for all, 0). threads: the logical processors this process may run on, 0 when not known. Not set:
   1 with SHORT_SLEEP_TIMER_THREADS of them or fewer, which is no more than the game's six cores, else 0.
   the game's idle job workers sleep 20 us and look again, about 7,600 times a second, and a yielding loop keeps a processor
   busy for each: with so few processors that is time the frame's threads need. Measured with the game held to part of a
   5700X3D: on 4 threads Hyrule Field went from 47 to 51 fps and lost its long frames (over 250 ms in 2 of 4 runs
   yielding, in none with the timer), Kokiri's worst frame went from 53-422 ms to 30 ms; on 6 the frame rate stayed and a
   frame's CPU time fell 9 %. On 8 threads and more yielding stays: with the timer for all sleeps there were no long
   frames either way and Kokiri lost 0.2 fps under its cap, and the timer made TOTK's 20 us waits for its job workers 25x
   longer, ~2000 a second on the frame's critical path. */
static int hos_short_sleep_timer(const char *asked, int threads) {
    if (asked) return env_value_off(asked) ? 0 : 2;
    return threads > 0 && threads <= SHORT_SLEEP_TIMER_THREADS ? 1 : 0;
}
/* Where the game's short sleeps yield (more than SHORT_SLEEP_TIMER_THREADS processors), at most this many of its
   threads yield through one at the same time; the game's next short sleep then waits on the timer until one is back.
   the game's idle job workers all poll their queues in 20 us steps: the first few notice new work within ~20 us, the rest
   stop keeping a processor busy each (as Go's scheduler keeps at most half of its idle threads looking for work, and
   RPCS3 yields below its host quantum only on CPUs with few threads). The frame's serial threads (hos_thread_serial:
   the game thread's wait for its own batch of jobs) and the host's sleeps always yield and are not counted.
   asked: HOS_SHORT_SLEEP_POLLERS, NULL when not set: a number, 0 = no limit (every short sleep yields, as before); not
   a number = not set. Not set: a quarter of the processors (4 of 16), none where they are not known. */
static volatile LONG short_pollers;   /* (the game's threads in the yield loop now) */
static int hos_short_sleep_pollers(const char *asked, int threads) {
    char *end = NULL;
    const long n = asked && *asked ? strtol(asked, &end, 10) : 0;
    if (end && end != asked && *end == 0) return n > 0 ? (int)(n < 1024 ? n : 1024) : 0;
    return threads > SHORT_SLEEP_TIMER_THREADS ? threads / 4 : 0;
}
static int os_yield(void);
/* (virtual cores: a sleep gives the core up, SleepThread(0) offers it to a waiter as good; the game's gives the processor
   up as its YieldThread does, with HOS_OS_YIELD=1) guest: the game's own sleep */
static void sleep_away(int64_t ns, int guest) {
    if (ns <= 0) {
#ifdef TRACY_ENABLE
        HT_WAIT(yz, "sleep 0 (yield)");
#endif
        /* (no virtual core to give, none in use or one it escaped without: the processor is all it has to give) */
        if (!hos_vcore_yield() || !guest || os_yield()) SwitchToThread();
        return;
    }
#ifdef TRACY_ENABLE
    HT_WAIT(tz, "sleep");
    HT_ZONE_TEXTF(tz, "%s %.3f ms, lr %#llx", guest ? "guest" : "host", ns / 1e6,
                  (unsigned long long)(guest && hos_ctx() ? hos_ctx()->x[30] : 0));
#endif
    HOS_CHAIN(HOS_CHAIN_SLEEP, (uint64_t)ns);
    const int away = hos_vcore_away();
    sleep_ns(ns, guest);
    if (away) hos_vcore_back();
    HOS_CHAIN(HOS_CHAIN_AWAKE, (uint64_t)ns);
}
void hos_sleep_ns(int64_t ns) { sleep_away(ns, 0); }
/* (longshot) A thread's high-resolution sleep timer. It is created on the thread's first sleep that needs one; a worker
   thread that ends must close it, or its handle (and on POSIX the timer object behind it) outlives the thread. */
static _Thread_local HANDLE sleep_timer_handle;
static _Thread_local int sleep_timer_tried;
void hos_sleep_thread_cleanup(void) {
    if (sleep_timer_handle) {
        CloseHandle(sleep_timer_handle);
        sleep_timer_handle = NULL;
    }
    sleep_timer_tried = 0;
}
static void sleep_ns(int64_t ns, int guest) {
    /* A high-resolution waitable timer (one per thread) sleeps to within ~0.5 ms without spinning; Sleep() rounds to
       the timer resolution, so without one the last millisecond is spun (threads that sleep in short steps, the
       vibration thread for one, used 15% of a core spinning). */
    int64_t until = hos_now_ns() + ns;
#ifdef __EMSCRIPTEN__
    /* The web has no high-resolution timer, and its clock is a call into JavaScript: spinning to the deadline below
       burned ~0.8 of a core across TOTK's sleeping threads (cores its game, render and WebGPU threads needed). A
       timed wait (a futex: Atomics.wait) to `slack` before the time, then the rest spun; slack follows how late the
       waits wake (HOS_WEB_SPIN_SLEEP=1: spun, as before). */
    static int web_spin = -1;
    if (web_spin < 0) web_spin = env_on("HOS_WEB_SPIN_SLEEP");
    static _Atomic int64_t slack = 300000;
    const int64_t s = atomic_load_explicit(&slack, memory_order_relaxed);
    if (!web_spin && ns > s + 50000) {
        const int64_t want = until - s;
        usleep((useconds_t)((want - hos_now_ns()) / 1000));
        const int64_t late = hos_now_ns() - want;
        int64_t next = s + (late + 25000 - s) / 8;
        next = next < 50000 ? 50000 : next > 2000000 ? 2000000 : next;
        atomic_store_explicit(&slack, next, memory_order_relaxed);
    }
    while (hos_now_ns() < until) sched_yield();
    return;
#endif
    /* Under a millisecond: yielded away until the time, or the timer for the game's own sleeps where the processors
       are few (hos_short_sleep_timer). HOS_SHORT_SLEEP_TIMER=1: the timer always, 0: never, not set: by the processors */
    /* (the choice, how | the cap << 2: one atomic word, so a thread sees both or neither) */
    static int choice = -1;
    int chosen = __atomic_load_n(&choice, __ATOMIC_RELAXED);
    if (chosen < 0) {
        const int threads = process_threads();   /* (0 elsewhere than Windows: the timer when asked for) */
        int how = hos_short_sleep_timer(getenv("HOS_SHORT_SLEEP_TIMER"), threads);
#if !defined(_WIN32)
        /* (longshot) Linux: the game's own sleeps wait on the timer whatever the processors, the host's still yield (1).
           Yielding, the game's five idle job workers and sead::MainThread take 3.3-3.6 ms a frame each in Hyrule Field,
           ~9 ms of CPU a frame in all, while one of them waits on a GPU readback. With the timer for all sleeps the
           frame's CPU falls 44.8 -> 35.4 ms at the same median frame.
           The job workers are not on the frame's critical path there (HOS_CHAIN), so their ~0.5 ms later wake costs
           nothing measured; on 4-8 thread CPUs (the Steam Deck: 8) those yields took processors the frame needs.
           HOS_SHORT_SLEEP_TIMER=0: all yield; =1: all on the timer */
        if (!getenv("HOS_SHORT_SLEEP_TIMER")) how = 1;
#endif
        /* (the line says what was chosen, before any thread has made its timer: where the high-resolution timer cannot
           be made, Windows before 10 1803, a short sleep falls through to the yield loop at the end and nothing changes) */
        static volatile LONG told;
        if (how && !InterlockedExchange(&told, 1))
            hos_log("sleep: %s sleeps under a millisecond wait on the timer where the high-resolution one can be made "
                    "(%d logical processors, 0: not counted; HOS_SHORT_SLEEP_TIMER=0: all yield)",
                    how == 2 ? "all" : "the game's", threads);
        /* (HOS_SHORT_SLEEP_TIMER set says how all short sleeps wait: no limit then) */
        const int cap = how || getenv("HOS_SHORT_SLEEP_TIMER") ? 0 : hos_short_sleep_pollers(getenv("HOS_SHORT_SLEEP_POLLERS"), threads);
        if (cap && !InterlockedExchange(&told, 1))
            hos_log("sleep: at most %d of the game's threads yield through a short sleep at a time, the others wait on the "
                    "timer (%d logical processors; HOS_SHORT_SLEEP_POLLERS=0: all yield)", cap, threads);
        chosen = how | cap << 2;
        __atomic_store_n(&choice, chosen, __ATOMIC_RELAXED);
    }
    const int short_timer = chosen & 3, poll_cap = chosen >> 2;
    if (ns < 1000000 && short_timer < (guest ? 1 : 2)) {
        const int counted = guest && poll_cap && !hos_thread_serial(hos_self());
        if (!counted || InterlockedIncrement(&short_pollers) <= poll_cap) {
            /* (longshot) the processor offered to another thread at once and then every 5 us, spun between (HOS_OS_YIELD=1:
               at every look, as before): a SwitchToThread with nothing else to run is a trip into the kernel and back,
               dozens of them in a 20 us sleep */
            const int64_t every = os_yield() ? 0 : 5000;
            int64_t now, offered = hos_now_ns() - every;
            while ((now = hos_now_ns()) < until) {
                if (now - offered >= every) {
                    offered = now;
                    if (SwitchToThread()) continue;
                }
                for (int i = 0; i < (every ? 16 : 1); i++) YieldProcessor();
            }
            if (counted) InterlockedDecrement(&short_pollers);
            return;
        }
        InterlockedDecrement(&short_pollers);   /* (enough of them poll already: the timer, below) */
    }
    if (!sleep_timer_tried) {
        sleep_timer_tried = 1;
        sleep_timer_handle = CreateWaitableTimerExW(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    }
    if (sleep_timer_handle) {
        LARGE_INTEGER due;
        due.QuadPart = -(ns / 100 > 0 ? ns / 100 : 1);   /* relative, 100 ns units */
        if (SetWaitableTimerEx(sleep_timer_handle, &due, 0, NULL, NULL, NULL, 0)) {
            WaitForSingleObject(sleep_timer_handle, INFINITE);
            return;
        }
    }
    if (ns > 2000000) Sleep((DWORD)((ns - 1000000) / 1000000));
    while (hos_now_ns() < until) SwitchToThread();
}

/* ---- nn::os threads -------------------------------------------------------------------------------------- */
static HosThread *thread_arg(Ctx *c, uint64_t tt) {
    /* (the calling thread's own ThreadType, the usual case: GetThreadPriority(GetCurrentThread()) ~2,400 times a frame in
       Hyrule from the navigation workers: its record, without the scan of every thread under threads_lock; the SDK reads
       the priority from the ThreadType itself) */
    if (cur && cur->guest_tt == tt) return cur;
    HosThread *t = hos_thread_of(tt);
    if (!t) hos_fatal(c, "unknown nn::os::ThreadType %#llx", (unsigned long long)tt);
    return t;
}

/* nn::os::CreateThread(ThreadType*, void (*)(void*), void* arg, void* stack, unsigned long size, int prio) */
HLE(_ZN2nn2os12CreateThreadEPNS0_10ThreadTypeEPFvPvES3_S3_mi) {
    HOS_TRACE_CALL("CreateThread");
    hos_thread_create(ARG(0), ARG(1), ARG(2), ARG(3), ARG(4), (int)ARG(5), -2);
    RET(0);
}

/* nn::os::CreateThread(ThreadType*, void (*)(void*), void* arg, void* stack, unsigned long size, int prio,
   int idealCore) (longshot: the game's Porter thread pool uses this overload; left to the guest SDK it reached
   ThreadManagerImplByHorizon::MapAliasStack, which needs svcMapMemory, and aborted) */
HLE(_ZN2nn2os12CreateThreadEPNS0_10ThreadTypeEPFvPvES3_S3_mii) {
    HOS_TRACE_CALL("CreateThread");
    hos_thread_create(ARG(0), ARG(1), ARG(2), ARG(3), ARG(4), (int)ARG(5), (int)ARG(6));
    RET(0);
}

HLE(_ZN2nn2os11StartThreadEPNS0_10ThreadTypeE) {
    HOS_TRACE_CALL("StartThread");
    hos_thread_start(thread_arg(c, ARG(0)));
}

HLE(_ZN2nn2os10WaitThreadEPNS0_10ThreadTypeE) {
    HOS_TRACE_CALL("WaitThread");
    hos_thread_join(thread_arg(c, ARG(0)));
}

HLE(_ZN2nn2os13DestroyThreadEPNS0_10ThreadTypeE) {
    HOS_TRACE_CALL("DestroyThread");
    HosThread *t = thread_arg(c, ARG(0));
    hos_thread_join(t);
    hos_thread_destroy(t);
}

HLE(_ZN2nn2os13SetThreadNameEPNS0_10ThreadTypeEPKc) {
    HosThread *t = thread_arg(c, ARG(0));
    hos_thread_set_name(t, ARG(1) ? (const char *)GP(ARG(1)) : "");
    if (hos_trace) hos_log("SetThreadName %s", t->name);
}

HLE(_ZN2nn2os16GetCurrentThreadEv) { RET(cur->guest_tt); }
HLE(_ZN2nn2os11GetThreadIdEPKNS0_10ThreadTypeE) { RET(thread_arg(c, ARG(0))->id); }
HLE(_ZN2nn2os17GetThreadPriorityEPKNS0_10ThreadTypeE) { RET((uint32_t)hos_thread_priority(thread_arg(c, ARG(0)), 0, 0)); }
HLE(_ZN2nn2os20ChangeThreadPriorityEPNS0_10ThreadTypeEi) {
    RET((uint32_t)hos_thread_priority(thread_arg(c, ARG(0)), 1, (int)ARG(1)));
}

/* nn::os::SetThreadCoreMask(ThreadType*, int idealCore, unsigned long mask) */
HLE(_ZN2nn2os17SetThreadCoreMaskEPNS0_10ThreadTypeEim) {
    HosThread *t = thread_arg(c, ARG(0));
    hos_thread_affinity(t, (int)ARG(1), ARG(2));
}

HLE(_ZN2nn2os20GetCurrentCoreNumberEv) { RET((uint32_t)hos_thread_core(cur)); }
HLE(_ZN2nn2os26GetThreadAvailableCoreMaskEv) { RET((1u << hos_cores()) - 1); }   /* cores 0-2: what an application gets */

HLE(_ZN2nn2os19GetCurrentStackInfoEPmS1_) {
    if (ARG(0)) G64(ARG(0)) = cur->stack;
    if (ARG(1)) G64(ARG(1)) = cur->stack_size;
}

/* (longshot) nn::os::YieldThread gives up the virtual core only, not the processor (HOS_OS_YIELD=1: SwitchToThread as
   well, as before; HOS_AB may flip it, each yield deciding alone). The game yields after every job and actor callback. On a
   PC of 4 cores in Castle Town's market the job threads' CPU time was about their running time plus their time inside
   SwitchToThread (the six BaseProc executors 107 % of a core measured, 45.5 % of it running, 51.6 % in SwitchToThread):
   kernel time handing the processor to another thread and taking it back, about 0.75 of the four processors over the
   job threads. hos_vcore_yield already hands the virtual core to a waiting game thread of better or equal priority, which
   is what the game's yield asks for; the OS still moves threads between processors at the end of their time slices. */
static int os_yield(void) {
    static int v = -1;   /* (one word: threads that read it first at once each read the same setting) */
    int on = __atomic_load_n(&v, __ATOMIC_RELAXED);
    if (on < 0) {
        const char *e = getenv("HOS_OS_YIELD");
        on = e && !env_value_off(e);
        __atomic_store_n(&v, on, __ATOMIC_RELAXED);
    }
    return hos_ab_value("HOS_OS_YIELD", on);
}
HLE(_ZN2nn2os11YieldThreadEv) {
#ifdef TRACY_ENABLE
    HT_WAIT(tz, "YieldThread");
    HT_ZONE_TEXTF(tz, "lr %#llx", (unsigned long long)c->x[30]);
#endif
    hos_vcore_yield();
    if (os_yield()) SwitchToThread();
}
/* HOS_SLEEP_LOG=1 (diagnostic): guest sleeps by caller (LR) every 5 s: count, asked, slept */
void hos_sleep_logged(int64_t ns, uint64_t lr) {
    /* HOS_POLL_SLEEP_NS=<ns> (experiment): a guest sleep of up to 100 us lasts at most that long. TOTK's job system
       waits for its workers by sleeping 20 us and looking again (~90 times a frame at the castle, on MainThread and
       the workers): a shorter step notices the job's end sooner (the loop looks again; nothing else changes).
       Measured 2026-10-21 (castle, 2000 ns, 3 rounds): no change. */
    static int64_t poll_cap = -1;
    if (poll_cap < 0) {
        const char *e = getenv("HOS_POLL_SLEEP_NS");
        poll_cap = e ? atoll(e) : 0;
    }
    if (poll_cap && ns > poll_cap && ns <= 100000) ns = poll_cap;
    static int on = -1;
    if (on < 0) on = env_on("HOS_SLEEP_LOG");
    if (!on) { sleep_away(ns, 1); return; }
    const int64_t t0 = hos_now_ns();
    sleep_away(ns, 1);
    const int64_t took = hos_now_ns() - t0;
    static SRWLOCK lk = SRWLOCK_INIT;
    static struct { uint64_t lr; int64_t n, asked, slept; } tab[64];
    static int64_t last;
    AcquireSRWLockExclusive(&lk);
    int i = 0;
    while (i < 64 && tab[i].lr && tab[i].lr != lr) i++;
    if (i < 64) {
        tab[i].lr = lr;
        tab[i].n++;
        tab[i].asked += ns > 0 ? ns : 0;
        tab[i].slept += took;
    }
    const int64_t now = hos_now_ns();
    if (now - last > 5000000000LL) {
        last = now;
        for (int k = 0; k < 64 && tab[k].lr; k++)
            if (tab[k].n)
                hos_log("sleep: lr %#llx: %lld calls, asked %.2f ms, slept %.2f ms (%.1f us each)",
                        (unsigned long long)tab[k].lr, (long long)tab[k].n, tab[k].asked / 1e6, tab[k].slept / 1e6,
                        tab[k].slept / 1e3 / tab[k].n);
        memset(tab, 0, sizeof tab);
    }
    ReleaseSRWLockExclusive(&lk);
}

/* (longshot) The FPS counter's Breakdown (gpu/vk/vk_fps.cpp, through MkwVkHost slept_ns): the time slept in the game's present poll
   (present.pollSleep below: waiting for its frame's GPU work) and in the window's acquire (host/nn_vi.c: the frame pacing), whichever
   thread they are on (the game simulates on its main thread and records on its presentation thread, which waits for it), and each
   thread's other guest sleeps. A clock read before and after a sleep, only while the Breakdown shows (hos_fps_timing, set by the
   back end through MkwVkHost fps_timing): off, a load of that flag */
volatile int hos_fps_timing;
volatile int64_t hos_poll_slept_ns, hos_acquire_slept_ns;
_Thread_local int64_t hos_slept_ns[2];
/* (the game side's sched::note_slept: a guest sleep of the calling thread that the host did not make, a job barrier's wait) */
void hos_note_slept(int64_t ns) {
    if (hos_fps_timing && ns > 0) hos_slept_ns[1] += ns;
}

/* (game_host.h, the game side's time::thread_cpu_ns and time::major_faults: the mods' time budgets and the slow calls'
   notes) The calling thread's CPU time in ns: Windows' count of the thread's cycles (below), elsewhere the thread's CPU
   clock; the monotonic clock when neither answers. And its page faults that waited for the disk so far, -1 where they are
   not counted (Windows, the web) */
#if !defined(_WIN32) && defined(__linux__)
#include <sys/resource.h>
#include <time.h>
#endif
#ifdef _WIN32
/* Windows: QueryThreadCycleTime, the timestamp counter's ticks the thread ran (kernel and user, none while it waits for a
   core). Not GetThreadTimes: its times step by the scheduler's tick, so a 0.2 ms callback that ran across one read as
   15.6 ms and the mods' budgets faulted it. A tick's length is measured once, over 1 ms of the monotonic clock: the
   x86-64 processors the game runs on count at one rate whatever the core's clock does (Microsoft's warning against
   converting the count is of processors that do not). Not asked of CPUID's invariant bit, which virtual machines hide. */
#ifndef HOS_RDTSC   /* (the clock's test gives its own) */
#include <x86intrin.h>
#define HOS_RDTSC() __rdtsc()
#endif
/* the counter and the monotonic clock, read as nearly at once as 5 tries get (a preemption between them left out) */
static void cycle_pair(uint64_t *tsc, int64_t *ns) {
    uint64_t best = UINT64_MAX;
    for (int i = 0; i < 5; i++) {
        const uint64_t a = HOS_RDTSC();
        const int64_t n = hos_now_ns();
        const uint64_t b = HOS_RDTSC();
        if (b - a < best) best = b - a, *tsc = a + (b - a) / 2, *ns = n;
    }
}
/* The ns of one cycle of a thread's count, negative when the system keeps no count that goes with the timestamp counter.
   Measured by the first thread to ask; every thread then uses the one that was published first, so no thread's reads
   change scale between two of them */
static double thread_cycle_ns(void) {
    static double published;   /* 0: not measured yet */
    double per;
    __atomic_load(&published, &per, __ATOMIC_RELAXED);
    if (per != 0) return per;
    double mine = -1;
    uint64_t t0 = 0, t1 = 0;
    int64_t n0 = 0, n1 = 0;
    unsigned long long c0, c1;
    cycle_pair(&t0, &n0);
    if (QueryThreadCycleTime(GetCurrentThread(), &c0)) {
        while (hos_now_ns() - n0 < 1000000) {}
        if (QueryThreadCycleTime(GetCurrentThread(), &c1)) {
            cycle_pair(&t1, &n1);
            /* (the thread's count moved, and no further than the counter did: they count the same cycles) */
            if (c1 > c0 && t1 > t0 && c1 - c0 <= (t1 - t0) + (t1 - t0) / 8) mine = (double)(n1 - n0) / (double)(t1 - t0);
        }
    }
    if (!__atomic_compare_exchange(&published, &per, &mine, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) return per;
    if (mine < 0) hos_log("clock: no count of a thread's cycles here: the mods' time budgets go by the monotonic clock");
    return mine;
}
/* (measured at start on a thread of its own: the 1 ms it spins is never the main thread's) */
static DWORD WINAPI cycle_calibrate(void *unused) {
    (void)unused;
    thread_cycle_ns();
    return 0;
}
__attribute__((constructor)) static void cycle_calibrate_start(void) {
    HANDLE t = CreateThread(NULL, 0, cycle_calibrate, NULL, 0, NULL);
    if (t) CloseHandle(t);
}
#endif
/* One time base a thread, never mixed: when a read of the thread's count fails after one worked, its last value again
   (no time passes for that read), so a budget's delta is never across two clocks */
int64_t hos_thread_cpu_ns(void) {
#ifdef _WIN32
    static __thread int64_t last = -1;
    const double per = thread_cycle_ns();
    unsigned long long cycles;
    if (per > 0 && QueryThreadCycleTime(GetCurrentThread(), &cycles)) return last = (int64_t)((double)cycles * per);
    return per > 0 && last >= 0 ? last : hos_now_ns();
#elif defined(CLOCK_THREAD_CPUTIME_ID)
    static __thread int64_t last = -1;
    struct timespec ts;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &ts)) return last >= 0 ? last : hos_now_ns();
    return last = (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
#else
    return hos_now_ns();
#endif
}
int64_t hos_thread_user_ns(void) {
#if !defined(_WIN32) && defined(__linux__) && defined(RUSAGE_THREAD)
    struct rusage u;
    if (getrusage(RUSAGE_THREAD, &u)) return hos_thread_cpu_ns();
    return (int64_t)u.ru_utime.tv_sec * 1000000000LL + (int64_t)u.ru_utime.tv_usec * 1000LL;
#else
    return hos_thread_cpu_ns();
#endif
}
int64_t hos_thread_major_faults(void) {
#if !defined(_WIN32) && defined(__linux__) && defined(RUSAGE_THREAD)
    struct rusage u;
    return getrusage(RUSAGE_THREAD, &u) == 0 ? (int64_t)u.ru_majflt : -1;
#else
    return -1;
#endif
}
/* The three at once, as a script call's start and end read them: [0] user ns, [1] CPU ns (user and kernel), [2] major page
   faults (-1 where not counted). Linux: one getrusage for all three instead of a system call each */
void hos_thread_usage(int64_t out[3]) {
#if !defined(_WIN32) && defined(__linux__) && defined(RUSAGE_THREAD)
    struct rusage u;
    if (!getrusage(RUSAGE_THREAD, &u)) {
        out[0] = (int64_t)u.ru_utime.tv_sec * 1000000000LL + (int64_t)u.ru_utime.tv_usec * 1000LL;
        out[1] = out[0] + (int64_t)u.ru_stime.tv_sec * 1000000000LL + (int64_t)u.ru_stime.tv_usec * 1000LL;
        out[2] = (int64_t)u.ru_majflt;
        return;
    }
#endif
    out[1] = hos_thread_cpu_ns();
    out[0] = hos_thread_user_ns();
    out[2] = hos_thread_major_faults();
}

/* (game_host.h) The calling thread runs below the game's: below normal priority on Windows, nice 10 on Linux (the mods'
   image decoder, game/DESIGN.md "Still to port", 3). Once, at the thread's start */
#if !defined(_WIN32) && defined(__linux__)
#include <sys/syscall.h>
#include <unistd.h>
#endif
void hos_thread_background(void) {
#ifdef _WIN32
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
#elif defined(__linux__)
    /* (on Linux a thread's nice is its own: PRIO_PROCESS with its thread id) */
    (void)setpriority(PRIO_PROCESS, (id_t)syscall(SYS_gettid), 10);
#endif
}

/* (the game side's sync: a wait on a 32-bit word until another thread changes it and wakes it, at most ms; what
   game-core's fixes/barrier.rs bound for itself) Windows: WaitOnAddress from kernelbase.dll, without linking Synchronization.lib, as
   gpu/vk/vk_replay.cpp's recorder waits; none there on an old system (hos_wait_bound 0: every wait returns at once).
   Elsewhere: host/posix's, a futex. Two kinds of word: one in host memory (hos_wait_on, hos_wake_all: the job barriers'
   own slots, game/crates/game-core's fixes::barrier) and one in the guest window (hos_guest_wait32, hos_guest_wake32: the
   SDK's sync words, game/crates/guest's GuestPtr<u32>::wait); both on the same bound functions. */
static uint32_t *guest_word32(uint64_t a) {   /* (the aligned 32-bit word at guest address a, NULL outside the window) */
    return a % 4 ? NULL : (uint32_t *)hos_guest_range(a, 4);
}
#ifdef _WIN32
typedef BOOL(WINAPI *HosWaitFn)(volatile VOID *, PVOID, SIZE_T, DWORD);
typedef VOID(WINAPI *HosWakeFn)(PVOID);
static HosWaitFn hos_wait_fn;
static HosWakeFn hos_wake_fn, hos_wake_one_fn;
int hos_wait_bound(void) {
    static volatile LONG state;   /* (0 not looked up, 1 found, 2 none) */
    LONG s = InterlockedCompareExchange(&state, 0, 0);
    if (!s) {
        const HMODULE k = GetModuleHandleA("kernelbase.dll");
        HosWaitFn w = k ? (HosWaitFn)(void *)GetProcAddress(k, "WaitOnAddress") : NULL;
        HosWakeFn a = k ? (HosWakeFn)(void *)GetProcAddress(k, "WakeByAddressAll") : NULL;
        HosWakeFn o = k ? (HosWakeFn)(void *)GetProcAddress(k, "WakeByAddressSingle") : NULL;
        if (w && a && o) hos_wait_fn = w, hos_wake_fn = a, hos_wake_one_fn = o;
        s = w && a && o ? 1 : 2;
        InterlockedExchange(&state, s);
    }
    return s == 1;
}
/* (1 when woken or the word was not expected, 0 when the time ran out or there is no wait) */
static int wait_word(volatile uint32_t *word, uint32_t expected, uint32_t ms) {
    return hos_wait_bound() && hos_wait_fn((volatile VOID *)word, &expected, 4, ms == UINT32_MAX ? INFINITE : (DWORD)ms);
}
static void wake_word(volatile uint32_t *word, int all) {
    if (hos_wait_bound()) (all ? hos_wake_fn : hos_wake_one_fn)((PVOID)word);
}
#else
int hos_wait_bound(void) { return 1; }
/* (host/posix's futex on the word itself: the kernel compares it, no plain read here, and a wake reaches one sleeper
   or all of them) */
static int wait_word(volatile uint32_t *word, uint32_t expected, uint32_t ms) {
    return hos_posix_wait_atomic32(word, expected, ms == UINT32_MAX ? INFINITE : (DWORD)ms);
}
static void wake_word(volatile uint32_t *word, int all) { hos_posix_wake_atomic32(word, all); }
#endif
void hos_wait_on(volatile uint32_t *word, uint32_t expected, uint32_t ms) { (void)wait_word(word, expected, ms); }
void hos_wake_all(volatile uint32_t *word) { wake_word(word, 1); }
/* (game_host.h) the same on a word of the guest window: 0 at once for an address that is no aligned word of it */
int hos_guest_wait32(uint64_t a, uint32_t expected, uint32_t ms) {
    uint32_t *const w = guest_word32(a);
    return w ? wait_word(w, expected, ms) : 0;
}
void hos_guest_wake32(uint64_t a, int all) {
    uint32_t *const w = guest_word32(a);
    if (w) wake_word(w, all);
}

/* (longshot) present.pollSleep (before the bl SleepThread of the game's present poll, f_805902c0: `while
   (nvnEventGetValue(e) != 1) SleepThread(ConvertToTimeSpan(frequency / 1000))`, ~1.6 ms a step): the sleep this thread
   makes next is the present poll's, counted apart for the Breakdown. HOS_SLEEP_LOG=1 (a diagnostic) logs its first three:
   the poll's function, its event and the step. */
static _Thread_local int present_poll_next;
int hos_site_present_poll_sleep(Ctx *A64_NOESC c) {
    present_poll_next = 1;
    if (env_on("HOS_SLEEP_LOG")) {
        static volatile LONG logged;
        if (InterlockedIncrement(&logged) <= 3) {
            const char *hos_hostcall_name(uint64_t addr);
            const uint64_t fp = G64(c->x[24]), sync = c->x[23] + (uint64_t)G32(c->x[22] + 0x164) * 64;
            const char *n = hos_hostcall_name(fp);
            hos_log("sleep: the game's present poll: fn %#llx (%s), arg %#llx, sleep %lld ns", (unsigned long long)fp,
                    n ? n : "guest code", (unsigned long long)sync, (long long)c->x[0]);
        }
    }
    return 0;
}
/* (longshot, PerfInstr) The present poll's sleeps in progress: how many, and the sum of their starts, beside hos_poll_slept_ns
   (the ones ended). The three change together under poll_seq (odd while a writer changes them; writers take turns on it), so a
   reader's snapshot (a readback wait's start and end, PerfInstr L5) sees a sleep either in progress or ended, never both or
   neither: a wait that starts and ends inside one sleep is counted inside it, and one that straddles a wake only from its start */
static volatile int64_t poll_seq, poll_active, poll_since_sum;
static void poll_write(int64_t active, int64_t since, int64_t slept) {
    for (;;) {
        int64_t q = __atomic_load_n(&poll_seq, __ATOMIC_RELAXED);
        if (!(q & 1) && __atomic_compare_exchange_n(&poll_seq, &q, q + 1, 0, __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) break;
    }
    __atomic_thread_fence(__ATOMIC_RELEASE);   /* (the odd seq seen before any of the stores below: a seqlock's write side) */
    __atomic_store_n(&poll_active, poll_active + active, __ATOMIC_RELAXED);
    __atomic_store_n(&poll_since_sum, poll_since_sum + since, __ATOMIC_RELAXED);
    __atomic_store_n(&hos_poll_slept_ns, hos_poll_slept_ns + slept, __ATOMIC_RELAXED);
    __atomic_fetch_add(&poll_seq, 1, __ATOMIC_RELEASE);
}
/* (host/rx_backend.c host_slept_ns) the present poll's sleeps so far, the elapsed part of those still asleep included */
int64_t hos_poll_asleep_ns(void) {
    for (;;) {
        const int64_t q = __atomic_load_n(&poll_seq, __ATOMIC_ACQUIRE);
        if (q & 1) continue;
        const int64_t slept = __atomic_load_n(&hos_poll_slept_ns, __ATOMIC_RELAXED);
        const int64_t active = __atomic_load_n(&poll_active, __ATOMIC_RELAXED);
        const int64_t since = __atomic_load_n(&poll_since_sum, __ATOMIC_RELAXED);
        const int64_t now = active ? hos_now_ns() : 0;   /* (inside the window: the sleeps were still in progress at now) */
        __atomic_thread_fence(__ATOMIC_ACQUIRE);
        if (__atomic_load_n(&poll_seq, __ATOMIC_RELAXED) != q) continue;
        if (!active) return slept;
        const int64_t in = active * now - since;
        return slept + (in > 0 ? in : 0);
    }
}
static void slept_since(int present_poll, int64_t t0) {
    if (!t0) return;
    const int64_t d = hos_now_ns() - t0;
    if (present_poll) poll_write(-1, -t0, d);
    else hos_slept_ns[1] += d;
}
HLE(_ZN2nn2os11SleepThreadENS_8TimeSpanE) {
    const int64_t t0 = hos_fps_timing ? hos_now_ns() : 0;
    const int present_poll = present_poll_next;   /* (present.pollSleep's mark, taken) */
    present_poll_next = 0;
    if (present_poll && t0) poll_write(1, t0, 0);   /* (asleep from here: hos_poll_asleep_ns counts it as it goes) */
    hos_sleep_logged((int64_t)ARG(0), c->x[30]);
    slept_since(present_poll, t0);
}

/* ---- TLS slots --------------------------------------------------------------------------------------------- */
static volatile LONG slot_used[HOS_TLS_SLOTS];
/* the guest's core-cache key (the named location thread.coreTlsKey, which the game allocates); its slot is where the
   trampoline writes core+1. The key, its owner (thread.coreTlsOwner, whose object's +0x48 is the slot), the wrapper
   entry (thread.wrapperEntry) and its +0xb0/+0xb8 fields are per build: a build that names none matches nothing,
   core_tls_slot stays -1 and core_tls_alias_now() returns 1, so the code is inert. */
static volatile int core_tls_slot = -1;
/* vc_sync_tls writes the slot on the scheduler's thread; allocation and freeing run on the game's. A free clears the
   slot before it is published as reusable, and a write keeps the validated slot it checked, so neither a freed slot
   nor a negative index is written. vc_lock is the outer lock (vc_sync_tls runs under it); nothing takes this one
   while holding another. */
static SRWLOCK tls_slot_lock = SRWLOCK_INIT;
static int core_tls_alias_now(void) {
    if (core_tls_slot < 0) return 1;
    thread_locations();
    if (!thread_loc.core_tls_owner) return 1;
    void *dp = hos_guest_range(thread_loc.core_tls_owner, 8);
    if (!dp) return 0;
    const uint64_t d = *(const uint64_t *)dp;
    if (!d) return 0;
    void *p = hos_guest_range(d + 0x48, 4);
    if (!p) return 0;
    return (int)*(const uint32_t *)p == core_tls_slot;
}

/* nn::os::AllocateTlsSlot(TlsSlot*, void (*)(unsigned long)) -> Result */
HLE(_ZN2nn2os15AllocateTlsSlotEPNS0_7TlsSlotEPFvmE) {
    for (int i = 0; i < HOS_TLS_SLOTS; i++) {
        if (!InterlockedCompareExchange(&slot_used[i], 1, 0)) {
            G32(ARG(0)) = (uint32_t)i;
            thread_locations();
            if (thread_loc.core_tls_key && ARG(0) == thread_loc.core_tls_key) {
                AcquireSRWLockExclusive(&tls_slot_lock);
                core_tls_slot = i;   /* (in use before the scheduler can see it) */
                ReleaseSRWLockExclusive(&tls_slot_lock);
            }
            RET(0);
            return;
        }
    }
    RET(0x2C01);   /* os::ResultOutOfResource */
}

HLE(_ZN2nn2os11FreeTlsSlotENS0_7TlsSlotE) {
    if ((uint32_t)ARG(0) < HOS_TLS_SLOTS) {
        AcquireSRWLockExclusive(&tls_slot_lock);
        if ((int)(uint32_t)ARG(0) == core_tls_slot) core_tls_slot = -1;   /* (before the slot can be allocated again) */
        slot_used[(uint32_t)ARG(0)] = 0;
        ReleaseSRWLockExclusive(&tls_slot_lock);
    }
}
HLE(_ZN2nn2os11GetTlsValueENS0_7TlsSlotE) { RET((uint32_t)ARG(0) < HOS_TLS_SLOTS ? cur->tls_slots[(uint32_t)ARG(0)] : 0); }
HLE(_ZN2nn2os11SetTlsValueENS0_7TlsSlotEm) { if ((uint32_t)ARG(0) < HOS_TLS_SLOTS) cur->tls_slots[(uint32_t)ARG(0)] = ARG(1); }

/* ---- ticks ------------------------------------------------------------------------------------------------- */
/* HOS_TICK_LOG=1 (diagnostic): who reads the clock, by caller (LR), every 5 s */
static void tick_log(uint64_t lr) {
    static CRITICAL_SECTION cs; static volatile LONG once; static uint64_t lrs[512]; static uint32_t counts[512]; static int64_t next;
    if (!InterlockedExchange(&once, 1)) InitializeCriticalSection(&cs);
    EnterCriticalSection(&cs);
    for (int i = (int)((lr >> 2) * 2654435761u >> 8) & 511, n = 0; n < 512; n++, i = (i + 1) & 511)
        if (!lrs[i] || lrs[i] == lr) { lrs[i] = lr; counts[i]++; break; }
    const int64_t now = hos_now_ns();
    if (now > next) {
        next = now + 5000000000LL;
        char line[1500]; int n = 0;
        for (int k = 0; k < 40 && n < 1400; k++) {
            int best = -1;
            for (int i = 0; i < 512; i++) if (counts[i] && (best < 0 || counts[i] > counts[best])) best = i;
            if (best < 0) break;
            n += snprintf(line + n, sizeof line - n, " %llx:%u", (unsigned long long)lrs[best], counts[best]);
            counts[best] = 0;
        }
        memset(counts, 0, sizeof counts);
        hos_log("tick readers in 5 s:%s", line);
    }
    LeaveCriticalSection(&cs);
}
HLE(_ZN2nn2os13GetSystemTickEv) {
    static int on = -1;
    if (on < 0) on = env_on("HOS_TICK_LOG");
    if (on) tick_log(c->x[30]);
    /* (longshot) the game side looks for its graphics module's frame-end clock read (for its real-time step) by the caller:
       compared here, inline, so the other reads (most of them) make no call into the game side */
    static uint64_t clock_lr = ~0ull;
    uint64_t lr = __atomic_load_n(&clock_lr, __ATOMIC_RELAXED);
    if (lr == ~0ull) __atomic_store_n(&clock_lr, lr = game_clock_read_lr(), __ATOMIC_RELAXED);
    if (c->x[30] == lr) game_clock_read(c->x[30], c->x[19]);
    RET(hos_ticks());
}
HLE(_ZN2nn2os22GetSystemTickFrequencyEv) { RET(HOS_TICK_HZ); }
/* (longshot) At the counter's own rate, HOS_TICK_HZ (31.25 MHz: 32 ns a tick). These converted at the Switch 1's
   19.2 MHz (ticks = ns * 12 / 625) while GetSystemTick counts 31.25 MHz, so a tick span came out 1.63x too long: the game's
   present slept 1.63 ms for its 1 ms poll step (0x80590500: SleepThread(ConvertToTimeSpan(frequency / 1000))), and
   any of its timing through these was off by as much. HOS_TICK_CONVERT_192=1: as before */
static int tick_convert_192(void) {
    static int on = -1;
    if (on < 0) on = env_on("HOS_TICK_CONVERT_192");
    return on;
}
HLE(_ZN2nn2os13ConvertToTickENS_8TimeSpanE) {
    int64_t ns = (int64_t)ARG(0);
    if (tick_convert_192()) { RET((ns / 625) * 12 + (ns % 625) * 12 / 625); return; }
    RET(ns / (int64_t)(1000000000ULL / HOS_TICK_HZ));
}
HLE(_ZN2nn2os17ConvertToTimeSpanENS0_4TickE) {
    int64_t t = (int64_t)ARG(0);
    if (tick_convert_192()) { RET((t / 12) * 625 + (t % 12) * 625 / 12); return; }
    RET(t * (int64_t)(1000000000ULL / HOS_TICK_HZ));
}

/* ---- fibers (longshot: nn::async's FiberTaskCoordinator, on the game's nn.npln threads) ----------------------------
   A guest fiber is a Win32 fiber with its own guest context: the lifted frames on its host stack keep using that
   context wherever it runs, so a fiber may resume on another thread. Switching in, it takes the running thread's
   identity (TLS registers, host thread object); the thread's own context stays in HosThread.ctx. The fiber function
   returns the FiberType to switch to next (nn::os semantics). */
typedef struct HosFiber {
    Ctx ctx;   /* (first: a context's fiber is found from its address) */
    uint64_t ft, fn, arg, stack, size;
    void *host;
    int started, done;
    struct HosFiber *next;
#ifdef TRACY_ENABLE
    char tracy_name[32];   /* (LONGSHOT_TRACY: the fiber's row in a capture; Tracy keeps the pointer) */
#endif
} HosFiber;
static SRWLOCK fibers_lock = SRWLOCK_INIT;
static HosFiber *fibers;

static HosFiber *fiber_of_ft(uint64_t ft) {
    AcquireSRWLockShared(&fibers_lock);
    HosFiber *f = fibers;
    while (f && f->ft != ft) f = f->next;
    ReleaseSRWLockShared(&fibers_lock);
    return f;
}
static HosFiber *fiber_of_ctx(Ctx *c) {
    AcquireSRWLockShared(&fibers_lock);
    HosFiber *f = fibers;
    while (f && &f->ctx != c) f = f->next;
    ReleaseSRWLockShared(&fibers_lock);
    return f;
}
/* The guest stack a context runs on, for a walk of its frames: an nn::os fiber's context runs on the stack
   InitializeFiber gave it (its frame pointer points there, not into the thread's stack), any other on the calling
   thread's; 0, 0 with no guest thread */
void hos_ctx_stack(Ctx *c, uint64_t *addr, uint64_t *size) {
    HosFiber *f = fiber_of_ctx(c);
    HosThread *t = hos_self();
    *addr = 0, *size = 0;
    if (f) *addr = f->stack, *size = f->size;
    else if (t) hos_thread_stack(t, addr, size);
}
static void fiber_switch(Ctx *from, HosFiber *to);

static void WINAPI fiber_main(void *p) {
    HosFiber *f = (HosFiber *)p;
    Ctx *c = &f->ctx;
    c->x[0] = f->arg;
    c->x[30] = 0;
    c->x[31] = (f->stack + f->size) & ~15ULL;
    /* (LONGSHOT_FP_NATIVE: a fiber has a float state of its own (FIBER_FLAG_FLOAT_SWITCH) and its creator's FPCR
       (fiber_switch): its MXCSR follows that FPCR's FZ from its first instruction) */
    if (hos_fp_native) a64_fpn_mxcsr(c->fpcr);
    hos_game_icall(c, f->fn);   /* FiberType* (*)(void*) */
    const uint64_t next = c->x[0];
    f->done = 1;
    HosFiber *to = next ? fiber_of_ft(next) : NULL;   /* (NULL: back to the thread's own context, as nn::os does) */
    if (next && !to) hos_fatal(c, "fiber %#llx returned %#llx: not an initialized fiber", (unsigned long long)f->ft,
                               (unsigned long long)next);
    fiber_switch(c, to);
    hos_fatal(c, "fiber %#llx: switched to after it returned", (unsigned long long)f->ft);
}

/* from: the context calling (the thread's own or a fiber's); to: NULL for the thread's own context */
static void fiber_switch(Ctx *from, HosFiber *to) {
    HosThread *t = cur;
    if (!t->host_fiber) {
        t->host_fiber = ConvertThreadToFiberEx(NULL, FIBER_FLAG_FLOAT_SWITCH);
        if (!t->host_fiber) hos_fatal(from, "ConvertThreadToFiber failed (%lu)", GetLastError());
    }
    Ctx *dst = to ? &to->ctx : &t->ctx;
    if (dst == from) return;
    if (to) {
        if (to->done) hos_fatal(from, "SwitchToFiber(%#llx): that fiber has returned", (unsigned long long)to->ft);
        if (!to->started) {   /* the thread's state it inherits: FPCR, then the identity below */
            to->started = 1;
            to->ctx.fpcr = from->fpcr;
            to->ctx.fpsr = from->fpsr;
        }
    }
    /* the running thread's identity, whoever ran this context last */
    dst->tpidr_el0 = t->ctx.tpidr_el0;
    dst->tpidrro_el0 = t->ctx.tpidrro_el0;
    dst->thread = t->ctx.thread;
    if (from->poll) dst->poll = 1;   /* (a pending virtual-core request follows the thread) */
    t->run_ctx = to ? &to->ctx : NULL;
#ifdef TRACY_ENABLE
    /* (the zones from here on are the fiber's, or the thread's own again: a fiber's open zones follow it to the thread
       that runs it next, and Tracy checks each one's begins and ends by itself) */
    if (to) HT_FIBER_ENTER(to->tracy_name);
    else HT_FIBER_LEAVE();
#endif
    SwitchToFiber(to ? to->host : t->host_fiber);
    /* back in `from`, maybe on another thread: take that one's identity (fiber_switch's caller set it already) */
}

/* InitializeFiber(FiberType*, FiberType* (*)(void*), void* arg, void* stack, unsigned long size, int flags) */
HLE(_ZN2nn2os15InitializeFiberEPNS0_9FiberTypeEPFS2_PvES3_S3_mi) {
    HosFiber *f = fiber_of_ft(ARG(0));
    if (!f) {
        f = (HosFiber *)calloc(1, sizeof *f);
        f->ft = ARG(0);
#ifdef TRACY_ENABLE
        snprintf(f->tracy_name, sizeof f->tracy_name, "fiber %llx", (unsigned long long)ARG(0));
#endif
        AcquireSRWLockExclusive(&fibers_lock);
        f->next = fibers, fibers = f;
        ReleaseSRWLockExclusive(&fibers_lock);
    } else if (f->host) {
        DeleteFiber(f->host);
    }
    hos_setjmp_forget(&f->ctx);   /* (a fiber set up again: its setjmp slots were the old one's) */
    memset(&f->ctx, 0, sizeof f->ctx);
    f->fn = ARG(1), f->arg = ARG(2), f->stack = ARG(3), f->size = ARG(4);
    stack_given(f->stack, f->size);
    f->started = f->done = 0;
    f->host = CreateFiberEx(64 << 10, 64 << 20, FIBER_FLAG_FLOAT_SWITCH, fiber_main, f);
    if (!f->host) hos_fatal(c, "CreateFiberEx failed (%lu)", GetLastError());
    static volatile LONG logged;
    if (InterlockedIncrement(&logged) <= 8 || hos_trace)
        hos_log("fiber %#llx: function %#llx arg %#llx stack %#llx+%#llx flags %d", (unsigned long long)f->ft,
                (unsigned long long)f->fn, (unsigned long long)f->arg, (unsigned long long)f->stack,
                (unsigned long long)f->size, (int)ARG(5));
}

HLE(_ZN2nn2os13FinalizeFiberEPNS0_9FiberTypeE) {
    HosFiber *f = fiber_of_ft(ARG(0));
    if (f && f->host && &f->ctx != c) { DeleteFiber(f->host); f->host = NULL; f->done = 1; hos_setjmp_forget(&f->ctx); }
}

HLE(_ZN2nn2os15GetCurrentFiberEv) {
    HosFiber *f = c == &cur->ctx ? NULL : fiber_of_ctx(c);
    RET(f ? f->ft : 0);
}

/* SwitchToFiber(FiberType*): NULL goes back to the thread's own context */
HLE(_ZN2nn2os13SwitchToFiberEPNS0_9FiberTypeE) {
    HosFiber *to = NULL;
    if (ARG(0) && !(to = fiber_of_ft(ARG(0))))
        hos_fatal(c, "SwitchToFiber(%#llx): not an initialized fiber", (unsigned long long)ARG(0));
    fiber_switch(c, to);
}

/* Every thread's kernel handle (the tag its SDK mutexes hold), for hos_kernel_dump. */
void hos_thread_log_handles(void) {
    AcquireSRWLockShared(&threads_lock);
    /* (lr: the return address of the thread's last call, x0 its first argument: in a wait, which game code waits on
       what; the web has no stack walk) */
    for (int i = 0; i < nthreads; i++)
        hos_log("kernel:   handle %#x = %s: lr %#llx x0 %#llx x19 %#llx x20 %#llx x21 %#llx x22 %#llx",
                threads[i]->kernel_handle, threads[i]->name, (unsigned long long)threads[i]->ctx.x[30],
                (unsigned long long)threads[i]->ctx.x[0], (unsigned long long)threads[i]->ctx.x[19],
                (unsigned long long)threads[i]->ctx.x[20], (unsigned long long)threads[i]->ctx.x[21],
                (unsigned long long)threads[i]->ctx.x[22]);
    ReleaseSRWLockShared(&threads_lock);
}

/* ---- virtual cores (on unless HOS_VCORES=0) -------------------------------------------------------------------
   Horizon runs at most one thread per core, and TOTK keys per-core data (allocators, job queues) by the current core
   number without locks; both MacNativeGames (threads.c) and totk-pc-recomp (runtime/kernel.c, MIT) schedule the game's
   threads on three virtual cores for it. Here a guest thread holds one of hos_cores() cores while it runs guest code
   and gives it up where Horizon would switch threads: in every block (hos_cv_sleep, hos_thread_wait, hos_sleep_ns,
   the NVN waits), at a yield, at exit. A free core goes to the best waiter allowed on it (lower priority value first,
   then the one waiting longest). A waiter better than a holder asks it to give the core up (vc_kick), which it does at
   its next checkpoint (every nn::os call and SVC: hos_vcore_checkpoint), as Horizon would run the better thread at
   once. Guest code with no checkpoint (a spin loop) keeps its core, so a waiter that has waited too long runs anyway
   without one (an "escape", logged with the holders): HOS_VCORE_ESCAPE_US for a better waiter, HOS_VCORE_ESCAPE_EQ_US
   otherwise (both 2000000: 2 s). An escape runs a thread with no core while the holder still runs on it, so two threads
   share per-core state; it is kept only as a deadlock breaker. 2 s, not less: at 250 ms waits that end by themselves
   within 1.2 s escape several times a run (none at 2 s, frame times the same or better). A thread that waits only because better threads keep winning its core (they take it in turns at every
   block, or one of them runs on) is starved, not deadlocked, and an escape runs it beside the holder for nothing: once
   it has waited HOS_VCORE_STARVE_US (1000000: 1 s; 0: never) it goes before every other waiter at the next release of a
   core it may use, and asks the worst holder of those cores to give the core up, whatever its priority. It runs a turn,
   the holders ask for the core back as for any worse thread, and a wait that long ends in a grant, not an escape (the
   5 s line counts these grants). Every 5 s the log has a "vcores:" line. GetCurrentCoreNumber answers the
   core a thread holds. */
#if !defined(__EMSCRIPTEN__)
static SRWLOCK vc_lock = SRWLOCK_INIT;
static HosThread *vc_owner[8];
static HosThread *vc_queue[1024];
static int vc_nq;
/* the queued waiters a core may go to, by core (hos_vcore_has_waiter reads it with no lock); written under vc_lock */
static int vc_core_waiters[8];
/* t's cores counted in vc_core_waiters become m (0 as it leaves the queue); holding vc_lock */
static void vc_count(HosThread *t, unsigned m) {
    for (unsigned d = t->vc_counted ^ m; d; d &= d - 1) {
        const int k = __builtin_ctz(d);
        if (k < 8) __atomic_add_fetch(&vc_core_waiters[k], m >> k & 1 ? 1 : -1, __ATOMIC_RELAXED);
    }
    t->vc_counted = m;
}
static struct { int64_t takes, waits, wait_ns, max_ns, escapes, kicks, yields, boosts, long_waits, since; } vc_st;

/* Priority changes can affect every waiter's choice of holder and the order of grants. A read takes no lock
   (GetThreadPriority, ~2400 a frame): the word is only written here, under vc_lock, or before the thread is known */
static int vc_thread_priority(HosThread *t, int set, int value) {
    if (!set) return __atomic_load_n(&t->priority, __ATOMIC_RELAXED);
    AcquireSRWLockExclusive(&vc_lock);
    const int old = t->priority;
    if (old != value) {
        __atomic_store_n(&t->priority, value, __ATOMIC_RELAXED);
        for (int i = 0; i < vc_nq; i++) WakeConditionVariable(&vc_queue[i]->vc_cv);
    }
    ReleaseSRWLockExclusive(&vc_lock);
    return old;
}

int hos_vcores_on(void) {
    static int on = -1;
    if (on < 0) {
        on = env_on_or("HOS_VCORES", 1);   /* (mkw-recomp: on unless HOS_VCORES=0; the game's job queues need it) */
    }
    return on;
}
static int vc_cores(void) { return hos_cores() > 8 ? 8 : hos_cores(); }
/* (a raw mask change outside the virtual cores is not a remask: 0x40 -> 0x80 on a 6-core host; the
   thread stays pinned as before) */
static int vc_mask_changed(uint64_t old_mask, uint64_t new_mask) {
    const uint64_t all = (1u << vc_cores()) - 1;
    return (old_mask & all) != (new_mask & all);
}
/* the core a thread that never had a mask keeps: its ideal core, as the kernel and main pinned it */
static int vc_pin_core(const HosThread *t) {
    if (t->ideal_core >= 0) return t->ideal_core % vc_cores();
    return 0;
}
/* the core a mask-0 thread should take: the guest's cached core (seam threads), then its last one, then ideal/lowest */
static int vc_pref_core(HosThread *t) {
    if (t->core_mask == 0 && !t->mask_set) return vc_pin_core(t);
    int c = -1;
    const int slot = core_tls_slot;
    const int seam = hos_thread_wrapper_mask(t, NULL);
    if (seam && slot >= 0 && slot < HOS_TLS_SLOTS && !core_tls_alias_now()) {
        const uint64_t cached = t->tls_slots[slot];
        if (cached > 0 && cached <= (uint64_t)vc_cores()) c = (int)cached - 1;
    }
    if (c < 0 && t->vc_last > 0) c = t->vc_last - 1;
    if (c < 0) c = hos_thread_core(t);
    if (c < 0 || c >= vc_cores()) c = 0;
    return c;
}
/* the bits of the guest mask this host can use; 0 for a mask wholly outside the virtual cores */
static uint32_t vc_mask(const HosThread *t) {
    return (uint32_t)(t->core_mask & ((1u << vc_cores()) - 1));
}
static unsigned vc_allowed(HosThread *t) {
    const unsigned all = (1u << vc_cores()) - 1;
    /* (0 is the guest's no-affinity value only after SetThreadCoreMask; before that it is "never set", and the
       thread stays on its ideal core as the kernel and main pinned it) */
    if (t->core_mask == 0) return t->mask_set ? all : (1u << vc_pin_core(t));
    const unsigned m = vc_mask(t);
    return m ? m : (1u << hos_thread_core(t));   /* (nonzero but past the vcores: pinned as before) */
}
/* a runs before b: a starved waiter first (the one waiting longest first among them), then by priority */
static int vc_better(HosThread *a, HosThread *b) {
    if (a->vc_starved != b->vc_starved) return a->vc_starved;
    if (!a->vc_starved && a->priority != b->priority) return a->priority < b->priority;
    return a->vc_since < b->vc_since;
}
/* a free core t may run on (its last one, its ideal one, then the lowest), or -1; holding vc_lock */
static int vc_free_for(HosThread *t) {
    const unsigned m = vc_allowed(t);
    if (t->core_mask == 0 && t->mask_set) {
        const int pref = vc_pref_core(t);
        if (pref >= 0 && !vc_owner[pref]) return pref;
        for (int c = 0; c < vc_cores(); c++)
            if (!vc_owner[c]) return c;
        return -1;
    }
    if (t->vc_last > 0 && (m >> (t->vc_last - 1) & 1) && !vc_owner[t->vc_last - 1]) return t->vc_last - 1;
    const int ideal = hos_thread_core(t);
    if ((m >> ideal & 1) && !vc_owner[ideal]) return ideal;
    for (int c = 0; c < vc_cores(); c++)
        if ((m >> c & 1) && !vc_owner[c]) return c;
    return -1;
}
/* the guest's TLS core cell follows the core the thread actually holds; a multi-bit mask has none */
/* The cell is 8-byte aligned. At a take the target is blocked; a same-core mask change writes it from the
   SetThreadCoreMask thread while the target may read or write it: one checkpoint of disagreement is accepted,
   and the next take rewrites it. */
static void vc_sync_tls(HosThread *t, int c) {
    const uint32_t mask = vc_mask(t);
    if (!hos_thread_wrapper_mask(t, NULL)) return;
    AcquireSRWLockExclusive(&tls_slot_lock);
    const int slot = core_tls_slot;   /* (validated, then held: a free clears it under this lock) */
    if (slot >= 0 && slot < HOS_TLS_SLOTS && !core_tls_alias_now())
        t->tls_slots[slot] = mask == 0 || (mask & (mask - 1)) == 0 ? (uint64_t)c + 1 : 0;
    ReleaseSRWLockExclusive(&tls_slot_lock);
}

/* The holder sees a request at its next checkpoint: its running context's poll (a fiber's while it runs one). */
static void vc_wake_holder(HosThread *t) {
    Ctx *rc = t->run_ctx;
    __atomic_store_n(rc ? &rc->poll : &t->ctx.poll, 1, __ATOMIC_RELAXED);
}
/* A post-start mask change can leave the holder on a core the new mask excludes. Ask it to yield at its next
   checkpoint; the reacquisition uses the new mask. A change that keeps the same core syncs the cell now. */
/* (vc_set_affinity calls this with vc_lock held) */
static void vc_note_mask_change_locked(HosThread *t) {
    if (!hos_vcores_on() || !t) return;
    const uint32_t mask = vc_mask(t);
    if (t->vc_held) {
        const int c = t->vc_held - 1;
        int move;
        if (t->core_mask == 0 && t->mask_set) move = (c != vc_pref_core(t));
        else if (mask == 0) move = 0;   /* (never set, or nonzero but past the vcores: pinned as before) */
        else move = !((mask >> c) & 1);
        if (move) {
            __atomic_store_n(&t->vc_kick, 2, __ATOMIC_RELAXED);
            t->vc_kick_at = hos_now_ns();
            vc_wake_holder(t);
        } else {
            vc_sync_tls(t, c);
        }
    }
}
/* the game's SetThreadCoreMask: publish the ideal core, mask and mask_set together for the scheduler */
static void vc_set_affinity(HosThread *t, int ideal, uint64_t mask) {
    AcquireSRWLockExclusive(&vc_lock);
    if (ideal >= 0) t->ideal_core = ideal;
    const uint64_t old_mask = t->core_mask;
    const int was_set = t->mask_set;
    /* (the real kernel refuses an empty affinity; 0 is this game's own no-affinity convention, and its
       trampoline caches the entry core for it) */
    t->core_mask = mask;
    t->mask_set = 1;
    pin_by_core(t);
    if (!was_set || vc_mask_changed(old_mask, mask)) vc_note_mask_change_locked(t);
    if (t->vc_queued) {
        vc_count(t, vc_allowed(t));   /* (the cores it waits for change with the mask) */
        WakeConditionVariable(&t->vc_cv);
    }
    ReleaseSRWLockExclusive(&vc_lock);
}
static int64_t vc_log_ns(void);
static void vc_take(HosThread *t, int c) {
    vc_owner[c] = t;
    t->vc_held = c + 1;
    t->vc_last = c + 1;
    __atomic_store_n(&t->vc_kick, 0, __ATOMIC_RELAXED);
    t->vc_starved = 0;
    t->vc_held_at = vc_log_ns() ? hos_now_ns() : 0, t->vc_kick_at = 0;   /* (only the long-wait line reads it: 0 not known) */
    vc_sync_tls(t, c);
}
static void vc_dequeue(HosThread *t) {
    for (int i = 0; i < vc_nq; i++)
        if (vc_queue[i] == t) {
            const int last = vc_nq - 1;
            vc_queue[i] = vc_queue[last];
            __atomic_store_n(&vc_nq, last, __ATOMIC_RELEASE);
            break;
        }
    t->vc_queued = 0;
    vc_count(t, 0);
}
/* (HOS_CHAIN: a thread's wait for a core, and the grant that ends it; bit 63: never a guest address) */
static uint64_t vc_chain_key(HosThread *t) { return 1ULL << 63 | (uint64_t)(uintptr_t)t; }
/* core c is free: to the best waiter allowed on it; holding vc_lock */
static void vc_grant(int c, HosThread *by) {
    HosThread *best = NULL;
    for (int i = 0; i < vc_nq; i++)
        if ((vc_allowed(vc_queue[i]) >> c & 1) && (!best || vc_better(vc_queue[i], best))) best = vc_queue[i];
    if (!best) return;
    vc_st.boosts += best->vc_starved;
    vc_dequeue(best);
    if (by) {   /* (the long-wait line's cause: vc_long_wait) */
        const int64_t now = hos_now_ns();
        memcpy(best->vc_by, by->name, sizeof best->vc_by);
        best->vc_by_prio = by->priority;
        best->vc_by_held = by->vc_held_at ? now - by->vc_held_at : -1;
        best->vc_by_asked = by->vc_kick_at ? now - by->vc_kick_at : -1;
    }
    vc_take(best, c);
    HOS_CHAIN(HOS_CHAIN_SIGNAL, vc_chain_key(best));
    WakeConditionVariable(&best->vc_cv);
}
static void vc_stats_locked(int64_t now) {
    if (!vc_st.since) vc_st.since = now;
    if (now - vc_st.since < 5000000000LL) return;
    hos_log("vcores: %lld takes, %lld waits (mean %.0f us, longest %.1f ms, %lld over HOS_VCORE_LOG_MS), %lld kicks, %lld yields, "
            "%lld starved grants, %lld escapes in %.0f s",
            (long long)vc_st.takes, (long long)vc_st.waits, vc_st.waits ? vc_st.wait_ns / 1e3 / vc_st.waits : 0.0,
            vc_st.max_ns / 1e6, (long long)vc_st.long_waits, (long long)vc_st.kicks, (long long)vc_st.yields,
            (long long)vc_st.boosts, (long long)vc_st.escapes, (now - vc_st.since) / 1e9);
    memset(&vc_st, 0, sizeof vc_st);
    vc_st.since = now;
}
static int64_t vc_env_ns(const char *name, int64_t us) {
    const char *e = getenv(name);
    return (e ? atoll(e) : us) * 1000;
}
/* (longshot) HOS_VCORE_LOG_MS=<ms> (50 by default; 0: none): a wait for a core that long is logged with its cause, the thread
   whose release ended it (its priority, how long it had held the core, how long before it let go it was asked to) or how it
   ended otherwise, and the holders of the cores the thread may use as it ends (how long each has held its core, and whether it
   was asked). The first 200 a run; the 5 s "vcores:" line counts them all. Holding vc_lock */
static int64_t vc_log_ns(void) {
    static int64_t v = -1;
    if (v < 0) {
        const char *e = getenv("HOS_VCORE_LOG_MS");
        v = (e && *e ? atoll(e) : 50) * 1000000;
        if (v < 0) v = 0;
    }
    return v;
}
static void vc_long_wait(HosThread *t, int64_t waited, int how, unsigned m) {
    vc_st.long_waits++;
    static int logged;
    if (logged >= 200 && !hos_profiling_dir()) return;   /* (the profiling mode's events.txt takes them all) */
    const int log = logged < 200;
    logged += log;
    const int64_t now = hos_now_ns();
    char by[160] = "", who[320] = "";
    if (how == 0 && t->vc_by[0])
        snprintf(by, sizeof by, "given by %.47s (priority %d), which held it %.1f ms and %s", t->vc_by, t->vc_by_prio,
                 t->vc_by_held / 1e6, t->vc_by_asked < 0 ? "was never asked" : "");
    if (how == 0 && t->vc_by[0] && t->vc_by_asked >= 0) {
        const size_t l = strlen(by);
        snprintf(by + l, sizeof by - l, "let it go %.1f ms after it was asked", t->vc_by_asked / 1e6);
    }
    if (!by[0]) snprintf(by, sizeof by, "%s", how == 0 ? "given at a release" : how == 1 ? "found free" : "ran without one");
    int len = 0;
    for (int k = 0; k < vc_cores() && len < (int)sizeof who - 90; k++)
        if (m >> k & 1) {
            HosThread *h = vc_owner[k];
            len += h && h != t ? snprintf(who + len, sizeof who - len, " core %d: %.40s (%d), %.1f ms%s;", k, h->name, h->priority,
                                          h->vc_held_at ? (now - h->vc_held_at) / 1e6 : 0.0, h->vc_kick ? ", asked" : "")
                 : snprintf(who + len, sizeof who - len, " core %d: %s;", k, h ? "it" : "-");
        }
    if (log)
        hos_log("vcores: %s (priority %d) waited %.1f ms for a core: %s; the cores it may use now:%s", t->name, t->priority,
                waited / 1e6, by, who);
    /* (HOS_PROFILE=1: at its time, and when the wait began, for scripts/perf.py report to put it in its frame) */
    hos_profiling_event("vcore_wait %.1f ms from %lld: %s (priority %d) waited for a core: %s; the cores it may use now:%s",
                        waited / 1e6, (long long)(now - waited), t->name, t->priority, by, who);
}
static void vc_acquire(HosThread *t) {
    static int64_t esc_better = -1, esc_eq, slice, starve;
    if (esc_better < 0) {
        esc_eq = vc_env_ns("HOS_VCORE_ESCAPE_EQ_US", 2000000);
        esc_better = vc_env_ns("HOS_VCORE_ESCAPE_US", 2000000);
        slice = vc_env_ns("HOS_VCORE_SLICE_US", 2000);
        starve = vc_env_ns("HOS_VCORE_STARVE_US", 1000000);
    }
    AcquireSRWLockExclusive(&vc_lock);
    vc_st.takes++;
    int c = vc_free_for(t);
    if (c >= 0) {
        vc_take(t, c);
        ReleaseSRWLockExclusive(&vc_lock);
        return;
    }
    const int64_t t0 = hos_now_ns();
#ifdef TRACY_ENABLE
    HT_WAIT(tz, "vcore wait");   /* (a guest thread ready to run, waiting for one of the game's cores) */
#endif
    HOS_CHAIN(HOS_CHAIN_WAIT, vc_chain_key(t));
    t->vc_since = t0;
    t->vc_by[0] = 0;
    int how = 1;   /* (vc_long_wait: 0 a grant, 1 found free, 2 an escape) */
    t->vc_queued = 1;
    const int registered = vc_nq < 1024;
    if (registered) {
        vc_queue[vc_nq] = t;
        __atomic_store_n(&vc_nq, vc_nq + 1, __ATOMIC_RELEASE);
    }
    vc_st.waits++;
    for (;;) {
        /* the worst holder worse than t on a core t may use gives it up at its next checkpoint; after
           HOS_VCORE_SLICE_US (2000) of waiting, a holder as good as t does too (a time slice: Horizon would leave
           it running, but its threads never run two at once on one core, which the game's per-core data needs); once
           t is starved (HOS_VCORE_STARVE_US), the worst holder there is, whatever its priority. The holder sees the
           request at its next nn::os call or SVC, or at a loop header (the interrupt polls) */
        const unsigned m = vc_allowed(t);
        vc_count(t, m);   /* (vc_set_affinity recounts it at a mask change) */
        const int64_t now = hos_now_ns();
        const int64_t waited_now = now - t0;
        HosThread *worst = NULL, *eq = NULL, *worst_any = NULL;
        for (unsigned mask = m; mask; mask &= mask - 1) {
            const int k = __builtin_ctz(mask);
            HosThread *h = vc_owner[k];
            if (!h) continue;
            if (h->priority > t->priority && (!worst || h->priority > worst->priority)) worst = h;
            if (!eq && h->priority == t->priority) eq = h;
            if (!worst_any || h->priority > worst_any->priority) worst_any = h;
        }
        if (!worst && waited_now > slice) worst = eq;
        if (!worst && t->vc_starved) worst = worst_any;
        if (worst) {
            if (!worst->vc_kick) {
                __atomic_store_n(&worst->vc_kick, worst->priority > t->priority ? 1 : 2, __ATOMIC_RELAXED);
                worst->vc_kick_at = now;
                vc_st.kicks++;
            }
            vc_wake_holder(worst);   /* (also repairs a request whose interrupt was already taken) */
        }
        const int64_t esc_limit = worst ? esc_better : esc_eq;
        const int64_t next_ns = waited_now <= slice ? slice : (starve > 0 && waited_now <= starve ? starve : esc_limit);
        const int64_t cap_ns = next_ns < esc_limit ? next_ns : esc_limit;
        const int64_t rem_ns = cap_ns - waited_now;
        const int64_t wait_ms_raw = rem_ns / 1000000 + 1;
        const DWORD wait_ms = (DWORD)(!registered ? 1 : wait_ms_raw > 1000 ? 1000 : wait_ms_raw < 1 ? 1 : wait_ms_raw);
        const BOOL woken = SleepConditionVariableSRW(&t->vc_cv, &vc_lock, wait_ms, 0);
        if (t->vc_held) {   /* granted by a release */
            how = 0;
            break;
        }
        if ((c = vc_free_for(t)) >= 0) {
            vc_dequeue(t);
            vc_take(t, c);
            break;
        }
        const int64_t waited = hos_now_ns() - t0;
        if (starve > 0 && waited > starve) t->vc_starved = 1;
        if (woken) continue;   /* affinity or priority may have changed: reconsider before escaping */
        if (waited > (worst ? esc_better : esc_eq)) {
            vc_dequeue(t);
            t->vc_starved = 0;
            t->vc_escaped = 1;
            how = 2;
            vc_st.escapes++;
            static int logged;
            if (logged < 40) {
                logged++;
                char who[256] = "";
                int len = 0;
                for (int k = 0; k < vc_cores() && len < 200; k++)
                    if (m >> k & 1)
                        len += snprintf(who + len, sizeof who - len, " core %d: %s (%d)%s;", k,
                                        vc_owner[k] ? vc_owner[k]->name : "-", vc_owner[k] ? vc_owner[k]->priority : 0,
                                        vc_owner[k] && vc_owner[k]->vc_kick ? " asked" : "");
                hos_log("vcores: %s (priority %d) ran without a core after %.1f ms:%s", t->name, t->priority, waited / 1e6, who);
            }
            break;
        }
    }
    const int64_t waited = hos_now_ns() - t0;
#ifdef TRACY_ENABLE
    HT_ZONE_TEXTF(tz, "%s%.47s, priority %d", how == 0 ? "given by " : how == 1 ? "found free" : "ran without one",
                  how == 0 ? t->vc_by : "", t->priority);
    HT_ZONE_END(tz);
#endif
    HOS_CHAIN(HOS_CHAIN_WOKE, vc_chain_key(t));
    vc_st.wait_ns += waited;
    if (waited > vc_st.max_ns) vc_st.max_ns = waited;
    if (vc_log_ns() && waited >= vc_log_ns()) vc_long_wait(t, waited, how, vc_allowed(t));
    if (hos_fps_timing) t->vc_wait_total += waited;
    vc_stats_locked(hos_now_ns());
    ReleaseSRWLockExclusive(&vc_lock);
}
static void vc_release_locked(HosThread *t) {
    const int c = t->vc_held - 1;
    vc_owner[c] = NULL;
    t->vc_held = 0;
    __atomic_store_n(&t->vc_kick, 0, __ATOMIC_RELAXED);
    vc_grant(c, t);
}
static void vc_release(HosThread *t) {
    if (!t->vc_held) return;
    AcquireSRWLockExclusive(&vc_lock);
    vc_release_locked(t);
    ReleaseSRWLockExclusive(&vc_lock);
}
/* gives the core to a waiter allowed on it that is better than t (strict) or as good (a yield), or starved */
static void vc_yield(HosThread *t, int strict) {
    if (!t->vc_held) return;
    /* An empty queue has nobody to yield to. A later waiter can still request a checkpoint.
       A stale kick goes through the lock so it is cleared without losing a newer request. */
    if (!__atomic_load_n(&vc_nq, __ATOMIC_ACQUIRE) && !__atomic_load_n(&t->vc_kick, __ATOMIC_RELAXED)) return;
    AcquireSRWLockExclusive(&vc_lock);
    const int c = t->vc_held - 1;
    /* a mask change that excludes the held core must move even when nobody waits; a nonzero mask
       wholly outside the vcores is pinned as before and does not force a move */
    const uint32_t mask = vc_mask(t);
    int any;
    if (t->core_mask == 0 && t->mask_set) any = (c != vc_pref_core(t));
    else if (mask == 0) any = 0;
    else any = !((mask >> c) & 1);
    for (int i = 0; i < vc_nq && !any; i++) {
        HosThread *w = vc_queue[i];
        any = (vc_allowed(w) >> c & 1) && (w->vc_starved || (strict ? w->priority < t->priority : w->priority <= t->priority));
    }
    __atomic_store_n(&t->vc_kick, 0, __ATOMIC_RELAXED);
    if (any) {
        vc_st.yields++;
        vc_release_locked(t);
    }
    ReleaseSRWLockExclusive(&vc_lock);
    if (any) {
#ifdef TRACY_ENABLE
        HT_SCOPE("vcore yield");
#endif
        vc_acquire(t);
    }
}
/* 1 when the caller is to take a core again after its block (hos_vcore_back): it gave its core up, or it has run without
   one since an escape. An escape lasts until the thread's next block, as every other thread waits for a core after one;
   taking none again, an escaped thread would run with no core, and the core number of a core another thread held,
   for the rest of its life */
int hos_vcore_away(void) {
    HosThread *t = cur;
    if (!hos_vcores_on() || !t) return 0;
    if (!t->vc_held) {
        const int escaped = t->vc_escaped;   /* (only the outermost block of nested ones takes the core again) */
        t->vc_escaped = 0;
        return escaped;
    }
    if (hos_fps_timing) t->away_at = hos_now_ns();   /* (the frame trace's blocked time: to hos_vcore_back) */
    vc_release(t);
    return 1;
}
void hos_vcore_back(void) {
    HosThread *t = cur;
    if (!hos_vcores_on() || !t) return;
    /* after it the thread holds a core or has escaped again (vc_acquire sets the flag again): the escape the flag stood
       for has ended, also at a back without its away (a thread's start). A flag left up while a core is held would make
       a later inner block's away answer 1 and take a core in the middle of the outer block */
    t->vc_escaped = 0;
    if (t->away_at) t->blocked_total += hos_now_ns() - t->away_at, t->away_at = 0;
    if (!t->vc_held) vc_acquire(t);
}
/* (host/game_call.c game_call) 1 when the calling thread may run guest code as it stands: virtual cores off, not a guest
   thread, it holds a core, or it runs without one since an escape (until its next block); 0 when it gave its core up
   (from hos_vcore_away to hos_vcore_back) and is to take one back before any guest code */
int hos_vcore_held(void) {
    HosThread *t = cur;
    return !hos_vcores_on() || !t || t->vc_held || t->vc_escaped;
}
/* (host/game_call.c game_call) 1 while another thread asks the calling one to give its core up (vc_acquire's kick, which
   also sets the context's poll): a call that puts the context back keeps the poll set while the ask stands */
int hos_vcore_kicked(void) {
    HosThread *t = cur;
    return t && __atomic_load_n(&t->vc_kick, __ATOMIC_RELAXED) != 0;
}
int hos_vcore_has_waiter(void) {
    HosThread *t = cur;
    return t && t->vc_held && __atomic_load_n(&vc_core_waiters[t->vc_held - 1], __ATOMIC_RELAXED) > 0;
}
/* Lifted code calls this from its interrupt polls with the loop's guest registers still in host registers (a64_poll_cur,
   mkw_glue.c: the poll hands over no context, so the compiler need not spill them). It, and everything it calls, must never
   read or write the thread's guest context (Ctx) or run guest code: what it would see there may be older than the loop. A
   stall dump of a thread spinning in a polled loop shows such older registers for the same reason. */
void hos_vcore_checkpoint(void) {
    HosThread *t = cur;
    const int kick = t ? __atomic_load_n(&t->vc_kick, __ATOMIC_RELAXED) : 0;
    if (kick) vc_yield(t, kick == 1);
}
int hos_vcore_yield(void) {
    HosThread *t = cur;
    if (!hos_vcores_on() || !t || !t->vc_held) return 0;
    vc_yield(t, 0);
    return 1;
}
/* SleepConditionVariableSRW for guest threads: the core given up for the wait; after it the lock is let go while a
   core is taken again (waiting for a core while holding it could stall the thread that will wake the next waiter),
   so callers see a spurious wake-up and look at their condition again, as they do anyway */
int hos_cv_sleep(void *cv, void *lk, unsigned ms) {
#ifdef TRACY_ENABLE
    HT_WAIT(tz, "asleep");   /* (inside a wait's zone: the part of it slept, after its spin; then the core taken again) */
#endif
    const int away = hos_vcore_away();
    const BOOL r = SleepConditionVariableSRW((PCONDITION_VARIABLE)cv, (PSRWLOCK)lk, ms, 0);
#ifdef TRACY_ENABLE
    HT_ZONE_END(tz);
#endif
    if (away) {
        ReleaseSRWLockExclusive((PSRWLOCK)lk);
        hos_vcore_back();
        AcquireSRWLockExclusive((PSRWLOCK)lk);
    }
    return r;
}
#else
int hos_vcores_on(void) { return 0; }
int hos_vcore_away(void) { return 0; }
void hos_vcore_back(void) {}
int hos_vcore_held(void) { return 1; }
int hos_vcore_kicked(void) { return 0; }
int hos_vcore_has_waiter(void) { return 0; }
void hos_vcore_checkpoint(void) {}
int hos_vcore_yield(void) { return 0; }
int hos_cv_sleep(void *cv, void *lk, unsigned ms) {
    return SleepConditionVariableSRW((PCONDITION_VARIABLE)cv, (PSRWLOCK)lk, ms, 0);
}
#endif
