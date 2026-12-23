/* (linux) The Win32 calls of host/posix/windows.h, on POSIX. Built into the executable and, on its own, into
   longshot_vk.so (each its own copy, -Bsymbolic: the executable exports nothing of it). */
#define _GNU_SOURCE
#include <windows.h>
#include <mmsystem.h>
#ifdef TRACY_ENABLE
#include "../hos_tracy.h"
#endif

#include <dirent.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <fnmatch.h>
#include <limits.h>
#if defined(__APPLE__)
#include "darwin_wait.h"
#else
#include <link.h>
#include <linux/futex.h>
#endif
#include <signal.h>
#include <sys/file.h>
#include <sys/resource.h>
#include <sys/syscall.h>
#include <sys/time.h>
#if defined(__APPLE__)
#include <sys/ucontext.h>   /* signal context types only; Darwin fibers do not use the deprecated routines */
#else
#include <ucontext.h>
#endif
#if defined(__APPLE__)
#include "darwin_mem.h"
#include "darwin_fault.h"
#include "darwin_vulkan.h"
#include "darwin_fiber.h"
#include "darwin_process.h"
#include <mach/mach.h>
#include <mach/thread_policy.h>
#include <mach-o/dyld.h>
#endif

/* the guest window (builder/rt/a64.h A64_HOST_BASE, host/hos.h HOS_GUEST_SPACE): one mapping, all of it
   readable and writable, which VirtualQuery reports as committed without asking the kernel */
#define GUEST_LO 0x100000000000ULL
#define GUEST_HI (GUEST_LO + (1ULL << 39))

/* ---- errors ---- */
static __thread DWORD last_error;
DWORD GetLastError(void) { return last_error; }
void SetLastError(DWORD e) { last_error = e; }
static DWORD error_of(int e) {
    switch (e) {
    case 0: return ERROR_SUCCESS;
    case ENOENT: return ERROR_FILE_NOT_FOUND;
    case ENOTDIR: return ERROR_PATH_NOT_FOUND;
    case EEXIST: return ERROR_ALREADY_EXISTS;
    case EACCES: case EPERM: case EISDIR: case EROFS: return ERROR_ACCESS_DENIED;
    case ENOMEM: return ERROR_NOT_ENOUGH_MEMORY;
    case EBADF: return ERROR_INVALID_HANDLE;
    case ETIMEDOUT: return ERROR_TIMEOUT;
    default: return ERROR_INVALID_PARAMETER;
    }
}
static BOOL fail_errno(void) { last_error = error_of(errno); return FALSE; }

/* ---- handles ---- */
enum { H_THREAD = 0x48540001, H_EVENT, H_SEMA, H_TIMER, H_FILE, H_FIND };
typedef struct { int type; } HObj;
static int is(HANDLE h, int type) { return h && h != INVALID_HANDLE_VALUE && (uintptr_t)h > 0x10000 && ((HObj *)h)->type == type; }

static int64_t now_ns(void) {
#if defined(__APPLE__)
    return darwin_now_ns();
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
#endif
}
static struct timespec abs_after_ms(DWORD ms) {
    struct timespec ts;
#if defined(__APPLE__)
    clock_gettime(CLOCK_UPTIME_RAW, &ts);
#else
    clock_gettime(CLOCK_MONOTONIC, &ts);
#endif
    ts.tv_sec += ms / 1000;
    ts.tv_nsec += (long)(ms % 1000) * 1000000L;
    if (ts.tv_nsec >= 1000000000L) ts.tv_sec++, ts.tv_nsec -= 1000000000L;
    return ts;
}
static void monitor_init(pthread_mutex_t *mu, pthread_cond_t *cv) {
#if defined(__APPLE__)
    darwin_monitor_init(mu, cv);
#else
    pthread_condattr_t a;
    pthread_condattr_init(&a);
    pthread_condattr_setclock(&a, CLOCK_MONOTONIC);
    pthread_cond_init(cv, &a);
    pthread_condattr_destroy(&a);
    pthread_mutex_init(mu, NULL);
#endif
}
/* waits for pred() under mu, at most ms: WAIT_OBJECT_0 or WAIT_TIMEOUT */
#if defined(__APPLE__)
#define MONITOR_WAIT(mu, cv, pred, ms, result)                                                                        \
    do {                                                                                                           \
        struct timespec until_ = abs_after_ms(ms);                                                                 \
        (result) = WAIT_OBJECT_0;                                                                                  \
        while (!(pred)) {                                                                                          \
            if ((ms) == INFINITE) pthread_cond_wait((cv), (mu));                                                   \
            else if (darwin_cond_timedwait((cv), (mu), &until_) == ETIMEDOUT && !(pred)) { (result) = WAIT_TIMEOUT; break; } \
        }                                                                                                          \
    } while (0)
#else
#define MONITOR_WAIT(mu, cv, pred, ms, result)                                                                        \
    do {                                                                                                              \
        struct timespec until_ = abs_after_ms(ms);                                                                    \
        (result) = WAIT_OBJECT_0;                                                                                     \
        while (!(pred)) {                                                                                             \
            if ((ms) == INFINITE) pthread_cond_wait((cv), (mu));                                                      \
            else if (pthread_cond_timedwait((cv), (mu), &until_) == ETIMEDOUT && !(pred)) { (result) = WAIT_TIMEOUT; break; } \
        }                                                                                                             \
    } while (0)
#endif

/* ---- futexes: condition variables, WaitOnAddress ---- */
#if defined(__APPLE__)
/* The sequence word is waited on through the public Darwin API below. */
#else
static long futex(volatile uint32_t *a, int op, uint32_t v, const struct timespec *ts) {
    return syscall(SYS_futex, a, op, v, ts, NULL, 0);
}
#endif
static struct timespec rel_ms(DWORD ms) {
    struct timespec ts = {(time_t)(ms / 1000), (long)(ms % 1000) * 1000000L};
    return ts;
}
/* A sleeper registers under its associated lock before releasing that lock.
   The sequence handles a wake between the unlock and entering the kernel. */
static void cv_wake(CONDITION_VARIABLE *cv, int count) {
    if (!__atomic_load_n(&cv->waiters, __ATOMIC_SEQ_CST)) return;
    __atomic_add_fetch(&cv->seq, 1, __ATOMIC_SEQ_CST);
#if defined(__APPLE__)
    darwin_wake_word(&cv->seq, count > 1);
#else
    futex(&cv->seq, FUTEX_WAKE_PRIVATE, count, NULL);
#endif
}
void WakeConditionVariable(CONDITION_VARIABLE *cv) { cv_wake(cv, 1); }
void WakeAllConditionVariable(CONDITION_VARIABLE *cv) { cv_wake(cv, INT_MAX); }
static BOOL cv_wait(CONDITION_VARIABLE *cv, DWORD ms, void (*unlock)(void *, ULONG), void (*relock)(void *, ULONG), void *l, ULONG flags) {
    __atomic_add_fetch(&cv->waiters, 1, __ATOMIC_SEQ_CST);
    const uint32_t seq = __atomic_load_n(&cv->seq, __ATOMIC_SEQ_CST);
    unlock(l, flags);
#if defined(__APPLE__)
    const long r = darwin_wait_word(&cv->seq, seq, ms);
#else
    struct timespec ts = rel_ms(ms);
    const long r = futex(&cv->seq, FUTEX_WAIT_PRIVATE, seq, ms == INFINITE ? NULL : &ts);
#endif
    const int timed_out = r == -1 && errno == ETIMEDOUT;
    __atomic_sub_fetch(&cv->waiters, 1, __ATOMIC_SEQ_CST);
    relock(l, flags);
    if (timed_out) { last_error = ERROR_TIMEOUT; return FALSE; }
    return TRUE;
}
/* (the cv's seq is read before the lock is let go, so a wake after that, under the lock or not, changes it: none lost) */
static void srw_unlock(void *l, ULONG flags) {
    if (flags & CONDITION_VARIABLE_LOCKMODE_SHARED) ReleaseSRWLockShared((SRWLOCK *)l);
    else ReleaseSRWLockExclusive((SRWLOCK *)l);
}
static void srw_relock(void *l, ULONG flags) {
    if (flags & CONDITION_VARIABLE_LOCKMODE_SHARED) AcquireSRWLockShared((SRWLOCK *)l);
    else AcquireSRWLockExclusive((SRWLOCK *)l);
}
static void cs_unlock(void *l, ULONG flags) { (void)flags; pthread_mutex_unlock((pthread_mutex_t *)l); }
static void cs_relock(void *l, ULONG flags) { (void)flags; pthread_mutex_lock((pthread_mutex_t *)l); }
BOOL SleepConditionVariableSRW(CONDITION_VARIABLE *cv, SRWLOCK *l, DWORD ms, ULONG flags) {
    return cv_wait(cv, ms, srw_unlock, srw_relock, l, flags);
}
BOOL SleepConditionVariableCS(CONDITION_VARIABLE *cv, CRITICAL_SECTION *cs, DWORD ms) {
    return cv_wait(cv, ms, cs_unlock, cs_relock, cs, 0);
}
void InitializeCriticalSection(CRITICAL_SECTION *cs) {
    pthread_mutexattr_t a;
    pthread_mutexattr_init(&a);
    pthread_mutexattr_settype(&a, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(cs, &a);
    pthread_mutexattr_destroy(&a);
}
/* (any size: the futex is the aligned 32-bit word holding the address, woken by any change near it) */
BOOL WaitOnAddress(volatile void *addr, void *compare, SIZE_T size, DWORD ms) {
#if defined(__APPLE__)
    const long r = darwin_wait_address(addr, compare, size, ms);
#else
    volatile uint32_t *w = (volatile uint32_t *)((uintptr_t)addr & ~(uintptr_t)3);
    const uint32_t seen = *w;
    if (memcmp((const void *)addr, compare, size)) return TRUE;
    struct timespec ts = rel_ms(ms);
    const long r = futex(w, FUTEX_WAIT_PRIVATE, seen, ms == INFINITE ? NULL : &ts);
#endif
    if (r == -1 && errno == ETIMEDOUT) { last_error = ERROR_TIMEOUT; return FALSE; }
    return TRUE;
}
#if defined(__APPLE__)
void WakeByAddressSingle(void *addr) { darwin_wake_address(addr); }
void WakeByAddressAll(void *addr) { darwin_wake_address(addr); }
#else
void WakeByAddressSingle(void *addr) { futex((volatile uint32_t *)((uintptr_t)addr & ~(uintptr_t)3), FUTEX_WAKE_PRIVATE, INT_MAX, NULL); }
void WakeByAddressAll(void *addr) { futex((volatile uint32_t *)((uintptr_t)addr & ~(uintptr_t)3), FUTEX_WAKE_PRIVATE, INT_MAX, NULL); }
#endif

/* A guest atomic word needs the kernel's 32-bit comparison, with no plain read by the caller. */
int hos_posix_wait_atomic32(volatile uint32_t *word, uint32_t expected, DWORD ms) {
#if defined(__APPLE__)
    const long r = darwin_wait_word(word, expected, ms);
#else
    struct timespec ts = rel_ms(ms);
    const long r = futex(word, FUTEX_WAIT_PRIVATE, expected, ms == INFINITE ? NULL : &ts);
#endif
    return r == 0 || errno == EAGAIN || errno == EINTR;
}

void hos_posix_wake_atomic32(volatile uint32_t *word, int all) {
#if defined(__APPLE__)
    darwin_wake_word(word, all);
#else
    futex(word, FUTEX_WAKE_PRIVATE, all ? INT_MAX : 1, NULL);
#endif
}

/* ---- time ---- */
void Sleep(DWORD ms) {
    if (!ms) { sched_yield(); return; }
#if defined(__APPLE__)
    darwin_wait_until_ns(now_ns() + (int64_t)ms * 1000000LL);
#else
    struct timespec ts = rel_ms(ms);
    while (nanosleep(&ts, &ts) && errno == EINTR) {}
#endif
}
void GetSystemTimeAsFileTime(FILETIME *ft) {
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    const uint64_t t = ((uint64_t)ts.tv_sec + 11644473600ULL) * 10000000ULL + (uint64_t)ts.tv_nsec / 100;
    ft->dwLowDateTime = (DWORD)t, ft->dwHighDateTime = (DWORD)(t >> 32);
}
typedef struct { HObj h; int64_t due; } HTimer;
HANDLE CreateWaitableTimerExW(void *attr, LPCWSTR name, DWORD flags, DWORD access) {
    (void)attr, (void)name, (void)flags, (void)access;
    HTimer *t = (HTimer *)calloc(1, sizeof *t);
    t->h.type = H_TIMER;
    return t;
}
BOOL SetWaitableTimerEx(HANDLE h, const LARGE_INTEGER *due, LONG period, void *fn, void *arg, void *ctx, ULONG delay) {
    (void)period, (void)fn, (void)arg, (void)ctx, (void)delay;
    if (!is(h, H_TIMER)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    /* (relative times only: negative, in 100 ns units) */
    ((HTimer *)h)->due = now_ns() + (due->QuadPart < 0 ? -due->QuadPart * 100 : 0);
    return TRUE;
}

/* ---- threads ---- */
typedef struct HThread {
    HObj h;
    pthread_t th;
#if defined(__APPLE__)
    uint64_t tid;                   /* Darwin's real thread ID is 64 bits. */
    thread_t port;                 /* The 32-bit Win32 ID is this task's Mach port name, not a truncated tid. */
    int ready, init_error;
    FILETIME created, exited;
    uint64_t user_ns, kernel_ns;
    struct HThread *next;
#else
    volatile pid_t tid;
#endif
    pthread_mutex_t mu;
    pthread_cond_t cv;
    int done, priority;
    int pinned;   /* (SetThreadAffinityMask set its affinity: thread_entry leaves it; under mu) */
    DWORD_PTR asked;   /* (the mask SetThreadAffinityMask last asked the kernel for, 0 none; under mu) */
    DWORD code;
    volatile int refs;
    LPTHREAD_START_ROUTINE fn;
    void *arg;
    char name[64];
} HThread;
static __thread HThread *self_thread;
#if defined(__APPLE__)
static pthread_mutex_t threads_mu = PTHREAD_MUTEX_INITIALIZER;
static HThread *host_threads;
static int thread_attach(HThread *t) {
    t->th = pthread_self();
    const int e = darwin_thread_attach(t->th, &t->tid, &t->port);
    if (e) return e;
    GetSystemTimeAsFileTime(&t->created);
    pthread_mutex_lock(&threads_mu);
    t->next = host_threads;
    host_threads = t;
    pthread_mutex_unlock(&threads_mu);
    return 0;
}
static int thread_cpu(HThread *t) {
    return darwin_thread_cpu(t->port, &t->user_ns, &t->kernel_ns);
}
#endif
static void thread_unref(HThread *t) {
#if defined(__APPLE__)
    pthread_mutex_lock(&threads_mu);
    const int last = __atomic_sub_fetch(&t->refs, 1, __ATOMIC_ACQ_REL) == 0;
    if (last) {
        HThread **at = &host_threads;
        while (*at && *at != t) at = &(*at)->next;
        if (*at) *at = t->next;
    }
    pthread_mutex_unlock(&threads_mu);
    if (last) {
        darwin_thread_release(t->port);
#else
    if (__atomic_sub_fetch(&t->refs, 1, __ATOMIC_ACQ_REL) == 0) {
#endif
        pthread_mutex_destroy(&t->mu);
        pthread_cond_destroy(&t->cv);
        free(t);
    }
}
/* (NULL when calloc is refused: CreateThread then fails as Windows' does, rather than write through NULL; the out-of-memory
   notice's thread is started after a host allocation kept failing, when this one may be refused too) */
static HThread *thread_new(void) {
    HThread *t = (HThread *)calloc(1, sizeof *t);
    if (!t) return NULL;
    t->h.type = H_THREAD;
    monitor_init(&t->mu, &t->cv);
    return t;
}
/* The process's affinity as the process started: Windows keeps a process mask apart from its threads' masks, Linux has
   only the threads'. Read from the asking thread each time, it was that thread's own mask, which shrank once hos_thread_pin
   pinned it off the reserved core: the Presentation Thread's pin, asked for from a game thread kept off that core, then
   saw no reserved core in the "process" mask and kept the Presentation Thread off it too, against render_thread_on_reserved
   (host/hos_thread.c). Taken once, before main, when no thread is pinned yet.
   Also applied when a thread first registers here (CreateThread's thread_entry, or a std::thread in thread_self on its
   first GetCurrentThread call in SetThreadDescription / SetThreadPriority), so a thread made inside a pinned replay
   (ReplayPin in gpu/vk/vk_replay.cpp) starts with the process's affinity as on Windows rather than inheriting the pin.
   (A thread that never registers here, a std::thread that calls none of these or a library's, keeps what it inherited) */
#if !defined(__APPLE__)
static DWORD_PTR process_affinity;
__attribute__((constructor)) static void init_process_affinity(void) {
    cpu_set_t s;
    CPU_ZERO(&s);
    if (sched_getaffinity(0, sizeof s, &s) == 0)
        for (int i = 0; i < 64; i++) if (CPU_ISSET(i, &s)) process_affinity |= (DWORD_PTR)1 << i;
}
static void apply_process_affinity(pthread_t th) {
    if (!process_affinity) init_process_affinity();
    if (!process_affinity) return;
    cpu_set_t want;
    CPU_ZERO(&want);
    for (int i = 0; i < 64; i++) if (process_affinity >> i & 1) CPU_SET(i, &want);
    pthread_setaffinity_np(th, sizeof want, &want);
}
#endif
/* A thread this file did not start gives its record back when it ends: the key's destructor (a std::thread that called
   GetCurrentThread or GetCurrentThreadId, one per helper of a big texture). CreateThread's threads leave the key clear:
   thread_finish gives theirs back, and clears the key first for a registered thread that calls ExitThread. The main thread
   keeps its record */
static pthread_key_t self_key;
static pthread_once_t self_key_once = PTHREAD_ONCE_INIT;
static void thread_done(HThread *t, DWORD code) {
    pthread_mutex_lock(&t->mu);
#if defined(__APPLE__)
    (void)thread_cpu(t);   /* (the thread's last CPU time and its end, for GetThreadTimes) */
    GetSystemTimeAsFileTime(&t->exited);
#endif
    t->done = 1, t->code = code;
    pthread_cond_broadcast(&t->cv);
    pthread_mutex_unlock(&t->mu);
    self_thread = NULL;
    thread_unref(t);
}
static void self_key_end(void *p) { thread_done((HThread *)p, 0); }
static void self_key_make(void) { pthread_key_create(&self_key, self_key_end); }
static HThread *thread_self(void) {
    if (!self_thread) {   /* (a thread this file did not start: the main thread, a library's) */
        HThread *t = thread_new();
        if (!t) return NULL;
        t->refs = 1;   /* (kept for the thread's life) */
#if defined(__APPLE__)
        const int e = thread_attach(t);
        if (e) { thread_unref(t); last_error = error_of(e); return NULL; }
        t->ready = 1;
#else
        t->th = pthread_self();
        t->tid = (pid_t)syscall(SYS_gettid);
#endif
        self_thread = t;
        pthread_once(&self_key_once, self_key_make);
        pthread_setspecific(self_key, t);
#if !defined(__APPLE__)
        apply_process_affinity(t->th);   /* (macOS: SetThreadAffinityMask pins nothing there, so there is nothing to undo) */
#endif
    }
    return self_thread;
}
#define PSEUDO_THREAD ((HANDLE)(intptr_t)-2)
static HThread *thread_of(HANDLE h) {
    if (h == PSEUDO_THREAD) return thread_self();
    return is(h, H_THREAD) ? (HThread *)h : NULL;
}
static void thread_finish(DWORD code) {
    HThread *t = self_thread;
    if (!t) return;
    pthread_once(&self_key_once, self_key_make);
    pthread_setspecific(self_key, NULL);   /* (a registered thread's ExitThread: given back here, not again by the key) */
    thread_done(t, code);
}
static void *thread_entry(void *p) {
    HThread *t = (HThread *)p;
    self_thread = t;
#if defined(__APPLE__)
    pthread_mutex_lock(&t->mu);
    t->init_error = thread_attach(t);
    t->ready = 1;
    pthread_cond_broadcast(&t->cv);
    pthread_mutex_unlock(&t->mu);
    thread_finish(t->init_error ? (DWORD)t->init_error : t->fn(t->arg));
#else
    t->tid = (pid_t)syscall(SYS_gettid);
    /* (longshot: unless its maker has pinned it by its handle already, hos_thread_start's hos_thread_pin right after
       CreateThread: the reset coming second would have put a game thread back on the reserved core) */
    pthread_mutex_lock(&t->mu);
    if (!t->pinned) apply_process_affinity(t->th);
    pthread_mutex_unlock(&t->mu);
#if defined(__x86_64__)
    /* (the default MXCSR, as a Windows thread starts: pthread_create passes its maker's on, and a game thread's may
       flush (FTZ and DAZ) by its FPCR.FZ: hos_thread.c's a64_fpn_mxcsr) */
    __builtin_ia32_ldmxcsr(0x1F80);
#endif
    thread_finish(t->fn(t->arg));
#endif
    return NULL;
}
/* Round a stack request up to a page multiple; 0 when it cannot be represented (a request that large is no stack). */
static SIZE_T stack_round(SIZE_T n) {
    const SIZE_T page = 0xFFFF;
    return n > (SIZE_T)-1 - page ? 0 : (n + page) & ~page;
}
/* The executable's static TLS block: glibc keeps it at the top of every thread's stack, so a stack that cannot hold the block
   plus a guard page and a rest stack is either refused (pthread_create answers EINVAL: HOS_AB's 64 KiB thread never started on
   the Deck, whose host binary's block is 0x00f1f0 = 61,936 bytes, while the same request starts in a small program) or, on a
   glibc that takes it, leaves a few KiB of usable stack. This is a floor, not the whole of glibc's reservation: a library
   loaded at startup brings its own block, so a refused creation is retried larger below. Read from the phdrs, once. */
#if defined(__APPLE__)
/* (Darwin: the thread's TLS is not on its stack: no floor) */
static SIZE_T static_tls_size(void) { return 0; }
#else
static int tls_of_main(struct dl_phdr_info *info, size_t size, void *data) {
    (void)size;
    if (info->dlpi_name && info->dlpi_name[0]) return 0;   /* (a library's, not the executable's) */
    SIZE_T *out = (SIZE_T *)data;
    for (int i = 0; i < info->dlpi_phnum; i++)
        if (info->dlpi_phdr[i].p_type == PT_TLS) *out += (SIZE_T)info->dlpi_phdr[i].p_memsz;
    return 1;
}
static SIZE_T static_tls;
static pthread_once_t static_tls_once = PTHREAD_ONCE_INIT;
static void static_tls_read(void) { dl_iterate_phdr(tls_of_main, &static_tls); }
static SIZE_T static_tls_size(void) {
    pthread_once(&static_tls_once, static_tls_read);
    return static_tls;
}
#endif
/* The size a CreateThread request becomes: the executable's static TLS block plus 64 KiB when the request is smaller (glibc
   puts that block on the thread's stack, and a glibc that accepts the small size leaves a few KiB usable), the request itself
   when it is already bigger, the executable's 8 MB when none is asked, and 0 when it could not be a stack at all. */
static SIZE_T stack_want(SIZE_T stack) {
    if (!stack) return 8u << 20;
    const SIZE_T want = stack_round(stack);
    if (!want) return 0;
    const SIZE_T tls = static_tls_size();
    if (tls >= (SIZE_T)-1 - (64u << 10)) return want;
    const SIZE_T floor = tls + (64u << 10);
    if (floor <= want) return want;
    const SIZE_T grown = stack_round(floor);
    return grown ? grown : want;
}
HANDLE CreateThread(void *attr, SIZE_T stack, LPTHREAD_START_ROUTINE fn, void *arg, DWORD flags, DWORD *id) {
    (void)attr;
    if (!fn || flags & ~(DWORD)STACK_SIZE_PARAM_IS_A_RESERVATION) {   /* (every system: no flag this file does not do) */
        last_error = flags & CREATE_SUSPENDED ? ERROR_NOT_SUPPORTED : ERROR_INVALID_PARAMETER;
        return NULL;                /* never start a requested suspended thread at once */
    }
#if defined(__APPLE__)
    const long page = sysconf(_SC_PAGESIZE);
    if (page <= 0 || stack > SIZE_MAX - (size_t)page) { last_error = ERROR_INVALID_PARAMETER; return NULL; }
#endif
    HThread *t = thread_new();
    if (!t) {
        last_error = ERROR_NOT_ENOUGH_MEMORY;
        return NULL;
    }
    t->fn = fn, t->arg = arg, t->refs = 2;   /* (the handle's and the thread's own) */
    pthread_attr_t a;
#if defined(__APPLE__)
    int r = pthread_attr_init(&a);
    if (!r) {
        const size_t size = stack ? (stack + (size_t)page - 1) / (size_t)page * (size_t)page : (8u << 20);
        r = pthread_attr_setstacksize(&a, size);
        if (!r) r = pthread_attr_setguardsize(&a, (size_t)page);
        if (!r) r = pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
        pthread_t th;
        if (!r) r = pthread_create(&th, &a, thread_entry, t);
        pthread_attr_destroy(&a);
    }
#else
    pthread_attr_init(&a);
    /* (Windows' default is the executable's: 8 MB here, as longshot-game.exe's /stack; guest threads ask 64 MB) */
    SIZE_T want = stack_want(stack);
    if (!want) {
        pthread_attr_destroy(&a);
        free(t);
        last_error = ERROR_INVALID_PARAMETER;
        return NULL;
    }
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    if (flags & CREATE_SUSPENDED) fprintf(stderr, "[win32] CreateThread: CREATE_SUSPENDED is not supported: started at once\n");
    int r;
    for (;;) {   /* (glibc's reservation also counts a startup library's TLS block, which the floor above cannot see) */
        r = pthread_attr_setstacksize(&a, want) ? EINVAL : pthread_create(&t->th, &a, thread_entry, t);
        if (r != EINVAL || !stack || want >= (64u << 20)) break;
        const SIZE_T next = stack_round(want * 2 > (64u << 20) ? (64u << 20) : want * 2);
        if (!next) break;
        want = next;
    }
    pthread_attr_destroy(&a);
#endif
    if (r) {
        pthread_mutex_destroy(&t->mu);
        pthread_cond_destroy(&t->cv);
        free(t);
        last_error = error_of(r);
        return NULL;
    }
#if defined(__APPLE__)
    pthread_mutex_lock(&t->mu);
    while (!t->ready) pthread_cond_wait(&t->cv, &t->mu);
    const int init_error = t->init_error;
    if (id) *id = t->port;
    pthread_mutex_unlock(&t->mu);
    if (init_error) { thread_unref(t); last_error = error_of(init_error); return NULL; }
#else
    if (id) {
        while (!t->tid) sched_yield();
        *id = (DWORD)t->tid;
    }
#endif
    return t;
}
HANDLE GetCurrentThread(void) { return PSEUDO_THREAD; }
DWORD GetCurrentThreadId(void) {
    HThread *t = thread_self();
    if (!t) return 0;
#if defined(__APPLE__)
    return t->port;
#else
    return (DWORD)t->tid;
#endif
}
DWORD GetThreadId(HANDLE h) {
    HThread *t = thread_of(h);
    if (!t) { last_error = ERROR_INVALID_HANDLE; return 0; }
#if defined(__APPLE__)
    return t->port;
#else
    while (!t->tid && !t->done) sched_yield();
    return (DWORD)t->tid;
#endif
}
#if defined(__APPLE__)
uint64_t darwin_thread_id(HANDLE h) {
    HThread *t = thread_of(h);
    return t ? t->tid : 0;
}
int darwin_thread_name(uint64_t tid, char *out, size_t cap) {
    if (!out || !cap) return 0;
    out[0] = 0;
    pthread_mutex_lock(&threads_mu);
    for (HThread *t = host_threads; t; t = t->next) {
        if (t->tid != tid) continue;
        pthread_mutex_lock(&t->mu);
        snprintf(out, cap, "%s", t->name);
        pthread_mutex_unlock(&t->mu);
        break;
    }
    pthread_mutex_unlock(&threads_mu);
    return out[0] != 0;
}
#endif
DWORD GetProcessId(HANDLE p) { (void)p; return (DWORD)getpid(); }
HANDLE OpenThread(DWORD access, BOOL inherit, DWORD id) {
#if defined(__APPLE__)
    (void)access;
    if (inherit) { last_error = ERROR_NOT_SUPPORTED; return NULL; }
    if (id == pthread_mach_thread_np(pthread_self())) (void)thread_self();
    pthread_mutex_lock(&threads_mu);
    HThread *t = host_threads;
    while (t && t->port != id) t = t->next;
    if (t) __atomic_add_fetch(&t->refs, 1, __ATOMIC_ACQ_REL);
    pthread_mutex_unlock(&threads_mu);
    if (!t) last_error = ERROR_INVALID_PARAMETER;
    return t;
#else
    (void)access, (void)inherit, (void)id;
    last_error = ERROR_NOT_SUPPORTED;
    return NULL;
#endif
}
BOOL DuplicateHandle(HANDLE sp, HANDLE src, HANDLE tp, HANDLE *out, DWORD access, BOOL inherit, DWORD options) {
    (void)sp, (void)tp, (void)access, (void)inherit, (void)options;
    HThread *t = thread_of(src);
    if (!t) { last_error = ERROR_NOT_SUPPORTED; return FALSE; }
    __atomic_add_fetch(&t->refs, 1, __ATOMIC_ACQ_REL);
    *out = t;
    return TRUE;
}
/* (thread priorities: only lowered, with nice values: an unprivileged process cannot raise them, nor take back a lowering) */
BOOL SetThreadPriority(HANDLE h, int p) {
    HThread *t = thread_of(h);
    if (!t) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
#if defined(__APPLE__)
    if (p != THREAD_PRIORITY_IDLE && p != THREAD_PRIORITY_TIME_CRITICAL && (p < -2 || p > 2)) {
        last_error = ERROR_INVALID_PARAMETER;
        return FALSE;
    }
    const thread_precedence_policy_data_t policy = {p};
    pthread_mutex_lock(&t->mu);
    const kern_return_t r = t->done ? KERN_TERMINATED : thread_policy_set(t->port, THREAD_PRECEDENCE_POLICY,
        (thread_policy_t)&policy, THREAD_PRECEDENCE_POLICY_COUNT);
    if (r == KERN_SUCCESS) t->priority = p;
    pthread_mutex_unlock(&t->mu);
    if (r != KERN_SUCCESS) { last_error = r == KERN_TERMINATED ? ERROR_INVALID_HANDLE : ERROR_ACCESS_DENIED; return FALSE; }
    return TRUE;                    /* relative precedence, not a real-time or CPU-placement promise */
#else
    t->priority = p;
    const int nice = p <= THREAD_PRIORITY_IDLE ? 19 : p <= THREAD_PRIORITY_LOWEST ? 10 : p == THREAD_PRIORITY_BELOW_NORMAL ? 5 : 0;
    if (!nice) return TRUE;
    /* (a thread just made has no id until it runs: hos_thread_start lowers it right after CreateThread) */
    while (!t->tid && !t->done) sched_yield();
    if (t->tid) setpriority(PRIO_PROCESS, (id_t)t->tid, nice);
    return TRUE;
#endif
}
int GetThreadPriority(HANDLE h) {
    HThread *t = thread_of(h);
#if defined(__APPLE__)
    if (!t) { last_error = ERROR_INVALID_HANDLE; return INT_MAX; }
    pthread_mutex_lock(&t->mu);
    const int p = t->priority;
    pthread_mutex_unlock(&t->mu);
    return p;
#else
    return t ? t->priority : 0;
#endif
}
DWORD_PTR SetThreadAffinityMask(HANDLE h, DWORD_PTR mask) {
    HThread *t = thread_of(h);
    if (!t || !mask) { last_error = ERROR_INVALID_PARAMETER; return 0; }
#if defined(__APPLE__)
    last_error = ERROR_NOT_SUPPORTED;   /* Darwin affinity tags are cache hints, not logical-CPU masks. */
    return 0;
#else
    /* (the old mask read from the kernel each time, never kept here: Linux intersects a new mask with the thread's cpuset and
       the online CPUs without saying so, and a cpuset change, a CPU going offline or taskset rewrites it behind this. Only a
       set to the mask this asked the kernel for last, which the thread still has, is skipped: the replay's pin at every
       submission, ReplayPin in gpu/vk/vk_replay.cpp, when its undo left it so. Not a first ask for a mask the thread has
       only through its cpuset: the kernel keeps the mask asked for, and puts it back when the cpuset grows) */
    cpu_set_t old, want;
    CPU_ZERO(&old);
    CPU_ZERO(&want);
    for (int i = 0; i < 64; i++) if (mask >> i & 1) CPU_SET(i, &want);
    pthread_mutex_lock(&t->mu);   /* (with thread_entry's reset to the process's affinity: whichever comes first, this one stays) */
    const int unread = pthread_getaffinity_np(t->th, sizeof old, &old);
    const int failed = (unread || t->asked != mask || !CPU_EQUAL(&old, &want)) && pthread_setaffinity_np(t->th, sizeof want, &want);
    if (!failed) t->pinned = 1;
    t->asked = failed ? 0 : mask;
    pthread_mutex_unlock(&t->mu);
    if (failed) { last_error = ERROR_INVALID_PARAMETER; return 0; }
    DWORD_PTR r = 0;
    if (!unread) for (int i = 0; i < 64; i++) if (CPU_ISSET(i, &old)) r |= (DWORD_PTR)1 << i;
    return r ? r : 1;
#endif
}
BOOL GetProcessAffinityMask(HANDLE p, DWORD_PTR *proc, DWORD_PTR *sys) {
    (void)p;
#if defined(__APPLE__)
    if (proc) *proc = 0;
    if (sys) *sys = 0;
    last_error = ERROR_NOT_SUPPORTED;
    return FALSE;
#else
    if (!process_affinity) init_process_affinity();   /* (the constructor did not run, or the call failed then) */
    long n = sysconf(_SC_NPROCESSORS_CONF);
    *proc = process_affinity;
    *sys = n >= 64 ? ~(DWORD_PTR)0 : (((DWORD_PTR)1 << n) - 1);
    return TRUE;
#endif
}
int WideCharToMultiByte(UINT cp, DWORD flags, LPCWSTR w, int n, LPSTR s, int cap, LPCSTR def, BOOL *used) {
    (void)cp, (void)flags, (void)def;
    if (used) *used = FALSE;
    int out = 0;
    for (int i = 0; n < 0 ? 1 : i < n; i++) {
        uint32_t c = (uint32_t)w[i];
        char b[4];
        int k = c < 0x80 ? (b[0] = (char)c, 1)
              : c < 0x800 ? (b[0] = (char)(0xC0 | c >> 6), b[1] = (char)(0x80 | (c & 0x3F)), 2)
              : c < 0x10000 ? (b[0] = (char)(0xE0 | c >> 12), b[1] = (char)(0x80 | (c >> 6 & 0x3F)), b[2] = (char)(0x80 | (c & 0x3F)), 3)
              : (b[0] = (char)(0xF0 | c >> 18), b[1] = (char)(0x80 | (c >> 12 & 0x3F)), b[2] = (char)(0x80 | (c >> 6 & 0x3F)),
                 b[3] = (char)(0x80 | (c & 0x3F)), 4);
        if (cap) {
            if (out + k > cap) { last_error = ERROR_INVALID_PARAMETER; return 0; }
            memcpy(s + out, b, (size_t)k);
        }
        out += k;
        if (n < 0 && !c) break;
    }
    return out;
}
int MultiByteToWideChar(UINT cp, DWORD flags, LPCSTR s, int n, LPWSTR w, int cap) {
    (void)cp, (void)flags;
    const unsigned char *p = (const unsigned char *)s;
    const unsigned char *end = n < 0 ? NULL : p + n;
    int out = 0;
    for (;;) {
        if (end && p >= end) break;
        uint32_t c = *p++;
        if (c >= 0xF0 && (!end || p + 2 < end)) c = (c & 7) << 18 | (p[0] & 0x3Fu) << 12 | (p[1] & 0x3Fu) << 6 | (p[2] & 0x3Fu), p += 3;
        else if (c >= 0xE0 && (!end || p + 1 < end)) c = (c & 15) << 12 | (p[0] & 0x3Fu) << 6 | (p[1] & 0x3Fu), p += 2;
        else if (c >= 0xC0 && (!end || p < end)) c = (c & 31) << 6 | (p[0] & 0x3Fu), p += 1;
        if (cap) {
            if (out >= cap) { last_error = ERROR_INVALID_PARAMETER; return 0; }
            w[out] = (wchar_t)c;
        }
        out++;
        if (!end && !c) break;
    }
    return out;
}
HRESULT SetThreadDescription(HANDLE h, PCWSTR name) {
    HThread *t = thread_of(h);
    if (!t) return (HRESULT)0x80070006;
#if defined(__APPLE__)
    if (!name) return (HRESULT)0x80070057;
    char utf8[sizeof t->name];
    const int need = WideCharToMultiByte(CP_UTF8, 0, name, -1, NULL, 0, NULL, NULL);
    if (need <= 0 || (size_t)need > sizeof utf8) return (HRESULT)0x8007007A;
    WideCharToMultiByte(CP_UTF8, 0, name, -1, utf8, sizeof utf8, NULL, NULL);
    pthread_mutex_lock(&t->mu);
    memcpy(t->name, utf8, (size_t)need);
    const int current = pthread_equal(t->th, pthread_self());
    const int e = current ? pthread_setname_np(utf8) : 0;
    pthread_mutex_unlock(&t->mu);
    if (e) return (HRESULT)(0x80070000u | (unsigned)error_of(e));
    /* Only the target pthread can set Darwin's kernel name. The complete label is still available to
       GetThreadDescription and our profiler; S_FALSE distinguishes that from a kernel-name update. */
    return current ? S_OK : S_FALSE;
#else
    WideCharToMultiByte(CP_UTF8, 0, name, -1, t->name, sizeof t->name - 1, NULL, NULL);
    t->name[sizeof t->name - 1] = 0;
    char shortname[16];
    snprintf(shortname, sizeof shortname, "%s", t->name);   /* (the kernel keeps 15 characters) */
    pthread_setname_np(t->th, shortname);
#ifdef TRACY_ENABLE
    if (pthread_equal(t->th, pthread_self())) HT_THREAD_NAME(t->name);   /* (LONGSHOT_TRACY: the whole name) */
#endif
    return S_OK;
#endif
}
HRESULT GetThreadDescription(HANDLE h, PWSTR *name) {
    HThread *t = thread_of(h);
    if (!t) return (HRESULT)0x80070006;
#if defined(__APPLE__)
    if (!name) return (HRESULT)0x80070057;
    pthread_mutex_lock(&t->mu);
#endif
    const int n = MultiByteToWideChar(CP_UTF8, 0, t->name, -1, NULL, 0);
    *name = (PWSTR)calloc((size_t)n + 1, sizeof(wchar_t));
#if defined(__APPLE__)
    if (!*name) { pthread_mutex_unlock(&t->mu); return (HRESULT)0x8007000E; }
#endif
    MultiByteToWideChar(CP_UTF8, 0, t->name, -1, *name, n);
#if defined(__APPLE__)
    pthread_mutex_unlock(&t->mu);
#endif
    return S_OK;
}
void *LocalFree(void *p) { free(p); return NULL; }
static void filetime_ns(FILETIME *ft, int64_t ns) {
    const uint64_t t = (uint64_t)ns / 100;
    ft->dwLowDateTime = (DWORD)t, ft->dwHighDateTime = (DWORD)(t >> 32);
}
BOOL GetThreadTimes(HANDLE h, FILETIME *create, FILETIME *exit_, FILETIME *kernel, FILETIME *user) {
    HThread *t = thread_of(h);
#if defined(__APPLE__)
    if (!t || !create || !exit_ || !kernel || !user) { last_error = ERROR_INVALID_PARAMETER; return FALSE; }
    pthread_mutex_lock(&t->mu);
    const int e = t->done ? 0 : thread_cpu(t);
    if (!e) {
        *create = t->created;
        *exit_ = t->exited;
        filetime_ns(kernel, (int64_t)t->kernel_ns);
        filetime_ns(user, (int64_t)t->user_ns);
    }
    pthread_mutex_unlock(&t->mu);
    if (e) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    return TRUE;
#else
    clockid_t clk;
    struct timespec ts;
    if (!t || t->done || pthread_getcpuclockid(t->th, &clk) || clock_gettime(clk, &ts)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    filetime_ns(create, 0), filetime_ns(exit_, 0), filetime_ns(kernel, 0);
    filetime_ns(user, (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec);
    return TRUE;
#endif
}
/* (no suspending another thread: the samplers that do it find nothing to sample) */
DWORD SuspendThread(HANDLE h) { (void)h; last_error = ERROR_NOT_SUPPORTED; return (DWORD)-1; }
DWORD ResumeThread(HANDLE h) { (void)h; last_error = ERROR_NOT_SUPPORTED; return (DWORD)-1; }
BOOL GetThreadContext(HANDLE h, CONTEXT *c) { (void)h, (void)c; last_error = ERROR_NOT_SUPPORTED; return FALSE; }
BOOL SetThreadContext(HANDLE h, const CONTEXT *c) { (void)h, (void)c; last_error = ERROR_NOT_SUPPORTED; return FALSE; }
BOOL GetExitCodeThread(HANDLE h, DWORD *code) {
    HThread *t = thread_of(h);
    if (!t) return FALSE;
    pthread_mutex_lock(&t->mu);
    *code = t->done ? t->code : STILL_ACTIVE;
    pthread_mutex_unlock(&t->mu);
    return TRUE;
}
void ExitThread(DWORD code) {
#if defined(__APPLE__)
    darwin_fiber_before_thread_exit(code);
#endif
    thread_finish(code);
    pthread_exit(NULL);
}
__attribute__((weak)) void hos_log_close(void);   /* (host/hos_thread.c; absent from a check that links this file alone) */
__attribute__((weak)) void hos_vi_present_trace_end(void);   /* (host/nn_vi.c; absent the same way) */
void ExitProcess(UINT code) {
    /* (at once, as Windows ends the other threads first: exit() would run static destructors under running threads. The
       log's queued lines first, the queue closed so no thread's line is left in it: _exit runs no atexit. On Windows
       ExitProcess writes no queue: the host's ways out flush it before calling it (hos_close_finish, svcExitProcess), and
       the CRT's atexit does on a return from main or exit()) */
    if (hos_log_close) hos_log_close();
    if (hos_vi_present_trace_end) hos_vi_present_trace_end();   /* (HOS_PRESENT_TRACE's rows still held) */
    fflush(NULL);
    _exit((int)code);
}
BOOL TerminateProcess(HANDLE p, UINT code) { (void)p; ExitProcess(code); }

/* ---- events and semaphores ---- */
typedef struct {
    HObj h;
    pthread_mutex_t mu;
    pthread_cond_t cv;
    int manual, state;     /* (events) */
    LONG count, max;       /* (semaphores) */
} HEvent;
HANDLE CreateEventA(void *attr, BOOL manual, BOOL initial, LPCSTR name) {
    (void)attr, (void)name;
    HEvent *e = (HEvent *)calloc(1, sizeof *e);
    e->h.type = H_EVENT;
    e->manual = manual, e->state = initial;
    monitor_init(&e->mu, &e->cv);
    return e;
}
BOOL SetEvent(HANDLE h) {
    if (!is(h, H_EVENT)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    HEvent *e = (HEvent *)h;
    pthread_mutex_lock(&e->mu);
    e->state = 1;
    if (e->manual) pthread_cond_broadcast(&e->cv);
    else pthread_cond_signal(&e->cv);
    pthread_mutex_unlock(&e->mu);
    return TRUE;
}
BOOL ResetEvent(HANDLE h) {
    if (!is(h, H_EVENT)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    HEvent *e = (HEvent *)h;
    pthread_mutex_lock(&e->mu);
    e->state = 0;
    pthread_mutex_unlock(&e->mu);
    return TRUE;
}
HANDLE CreateSemaphoreA(void *attr, LONG initial, LONG max, LPCSTR name) {
    (void)attr, (void)name;
    HEvent *e = (HEvent *)calloc(1, sizeof *e);
    e->h.type = H_SEMA;
    e->count = initial, e->max = max;
    monitor_init(&e->mu, &e->cv);
    return e;
}
BOOL ReleaseSemaphore(HANDLE h, LONG n, LONG *prev) {
    if (!is(h, H_SEMA)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    HEvent *e = (HEvent *)h;
    pthread_mutex_lock(&e->mu);
    if (prev) *prev = e->count;
    if (e->count + n > e->max) { pthread_mutex_unlock(&e->mu); last_error = ERROR_INVALID_PARAMETER; return FALSE; }
    e->count += n;
    pthread_cond_broadcast(&e->cv);
    pthread_mutex_unlock(&e->mu);
    return TRUE;
}
DWORD WaitForSingleObject(HANDLE h, DWORD ms) {
    DWORD r = WAIT_FAILED;
    if (is(h, H_EVENT)) {
        HEvent *e = (HEvent *)h;
        pthread_mutex_lock(&e->mu);
        MONITOR_WAIT(&e->mu, &e->cv, e->state, ms, r);
        if (r == WAIT_OBJECT_0 && !e->manual) e->state = 0;
        pthread_mutex_unlock(&e->mu);
    } else if (is(h, H_SEMA)) {
        HEvent *e = (HEvent *)h;
        pthread_mutex_lock(&e->mu);
        MONITOR_WAIT(&e->mu, &e->cv, e->count > 0, ms, r);
        if (r == WAIT_OBJECT_0) e->count--;
        pthread_mutex_unlock(&e->mu);
    } else if (thread_of(h)) {
        HThread *t = thread_of(h);
        pthread_mutex_lock(&t->mu);
        MONITOR_WAIT(&t->mu, &t->cv, t->done, ms, r);
        pthread_mutex_unlock(&t->mu);
    } else if (is(h, H_TIMER)) {
        const int64_t due = ((HTimer *)h)->due;
#if defined(__APPLE__)
        if (darwin_wait_until_ns(due)) { fail_errno(); return WAIT_FAILED; }
#else
        struct timespec ts = {(time_t)(due / 1000000000LL), (long)(due % 1000000000LL)};
        while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL) == EINTR) {}
#endif
        r = WAIT_OBJECT_0;
    } else {
        last_error = ERROR_INVALID_HANDLE;
    }
    return r;
}
DWORD WaitForMultipleObjects(DWORD n, const HANDLE *hs, BOOL all, DWORD ms) {
    const int64_t until = ms == INFINITE ? INT64_MAX : now_ns() + (int64_t)ms * 1000000LL;
    for (;;) {   /* (polled: nothing waits on several objects in a hot path) */
        DWORD ready = 0, first = WAIT_TIMEOUT;
        for (DWORD i = 0; i < n; i++)
            if (WaitForSingleObject(hs[i], 0) == WAIT_OBJECT_0) {
                ready++;
                if (first == WAIT_TIMEOUT) first = WAIT_OBJECT_0 + i;
                if (!all) return first;
            }
        if (all && ready == n) return WAIT_OBJECT_0;
        if (now_ns() >= until) return WAIT_TIMEOUT;
        Sleep(1);
    }
}

/* ---- fibers ---- */
#if defined(__APPLE__)
void *ConvertThreadToFiberEx(void *param, DWORD flags) {
    if (flags & ~(DWORD)FIBER_FLAG_FLOAT_SWITCH) { last_error = ERROR_INVALID_PARAMETER; return NULL; }
    void *f = darwin_fiber_convert(param, ExitThread);
    if (!f) last_error = error_of(errno);
    return f;
}
void *ConvertThreadToFiber(void *param) { return ConvertThreadToFiberEx(param, 0); }
BOOL ConvertFiberToThread(void) {
    const int e = darwin_fiber_unconvert();
    if (e) last_error = error_of(e);
    return !e;
}
void *CreateFiberEx(SIZE_T commit, SIZE_T reserve, DWORD flags, LPFIBER_START_ROUTINE fn, void *param) {
    if (flags & ~(DWORD)FIBER_FLAG_FLOAT_SWITCH) { last_error = ERROR_INVALID_PARAMETER; return NULL; }
    void *f = darwin_fiber_create(reserve > commit ? reserve : commit, fn, param);
    if (!f) last_error = error_of(errno);
    return f;
}
void *CreateFiber(SIZE_T stack, LPFIBER_START_ROUTINE fn, void *param) { return CreateFiberEx(stack, stack, 0, fn, param); }
void SwitchToFiber(void *fiber) {
    const int e = darwin_fiber_switch(fiber);
    if (e) last_error = error_of(e);
}
void DeleteFiber(void *fiber) {
    const int e = darwin_fiber_delete(fiber);
    if (e) last_error = error_of(e);
}
void *GetCurrentFiber(void) { return darwin_fiber_current(); }
void *GetFiberData(void) { return darwin_fiber_data(); }
#else
typedef struct {
    ucontext_t uc;
    void *param, *stack;
    size_t stack_size;
    LPFIBER_START_ROUTINE fn;
    int is_thread;
} Fiber;
static __thread Fiber *cur_fiber;
void *ConvertThreadToFiberEx(void *param, DWORD flags) {
    (void)flags;
    Fiber *f = (Fiber *)calloc(1, sizeof *f);
    f->param = param, f->is_thread = 1;
    cur_fiber = f;
    return f;
}
void *ConvertThreadToFiber(void *param) { return ConvertThreadToFiberEx(param, 0); }
BOOL ConvertFiberToThread(void) {
    if (!cur_fiber || !cur_fiber->is_thread) return FALSE;
    free(cur_fiber);
    cur_fiber = NULL;
    return TRUE;
}
static void fiber_start(unsigned lo, unsigned hi) {
    Fiber *f = (Fiber *)(uintptr_t)((uint64_t)hi << 32 | lo);
    f->fn(f->param);
    ExitThread(0);   /* (a fiber function that returns ends its thread, as on Windows) */
}
void *CreateFiberEx(SIZE_T commit, SIZE_T reserve, DWORD flags, LPFIBER_START_ROUTINE fn, void *param) {
    (void)flags;
    size_t size = reserve > commit ? reserve : commit;
    if (size < (1u << 20)) size = 1u << 20;
    size = (size + 0xFFFF) & ~(size_t)0xFFFF;
    void *stack = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_STACK, -1, 0);
    if (stack == MAP_FAILED) { last_error = ERROR_NOT_ENOUGH_MEMORY; return NULL; }
    mprotect(stack, 4096, PROT_NONE);   /* (a guard page at the bottom) */
    Fiber *f = (Fiber *)calloc(1, sizeof *f);
    f->param = param, f->fn = fn, f->stack = stack, f->stack_size = size;
    getcontext(&f->uc);
    f->uc.uc_stack.ss_sp = stack;
    f->uc.uc_stack.ss_size = size;
    f->uc.uc_link = NULL;
    const uint64_t p = (uint64_t)(uintptr_t)f;
    makecontext(&f->uc, (void (*)(void))fiber_start, 2, (unsigned)p, (unsigned)(p >> 32));
    return f;
}
void *CreateFiber(SIZE_T stack, LPFIBER_START_ROUTINE fn, void *param) { return CreateFiberEx(stack, stack, 0, fn, param); }
void SwitchToFiber(void *to) {
    Fiber *from = cur_fiber;
    if (!from || from == to) return;
    cur_fiber = (Fiber *)to;
    swapcontext(&from->uc, &((Fiber *)to)->uc);
}
void DeleteFiber(void *p) {
    Fiber *f = (Fiber *)p;
    if (!f) return;
    if (f == cur_fiber) ExitThread(0);   /* (deleting the running fiber ends the thread) */
    if (f->stack) munmap(f->stack, f->stack_size);
    free(f);
}
void *GetCurrentFiber(void) { return cur_fiber; }
void *GetFiberData(void) { return cur_fiber ? cur_fiber->param : NULL; }
#endif

/* ---- processors ---- */
#if !defined(__APPLE__)
static int read_int(const char *path) {
    FILE *f = fopen(path, "r");
    int v = -1;
    if (f) {
        if (fscanf(f, "%d", &v) != 1) v = -1;
        fclose(f);
    }
    return v;
}
#endif
BOOL GetLogicalProcessorInformation(SYSTEM_LOGICAL_PROCESSOR_INFORMATION *info, DWORD *len) {
#if defined(__APPLE__)
    (void)info;
    if (len) *len = 0;
    last_error = ERROR_NOT_SUPPORTED;   /* public sysctls give counts, not a logical-CPU/cache mapping */
    return FALSE;
#else
    /* one RelationProcessorCore entry per physical core, its logical processors (SMT siblings) in the mask */
    int core_of[64], pkg_of[64], n = 0;
    long cpus = sysconf(_SC_NPROCESSORS_CONF);
    if (cpus > 64) cpus = 64;
    ULONG_PTR masks[64];
    int keys[64][2];
    for (int i = 0; i < cpus; i++) {
        char p[128];
        snprintf(p, sizeof p, "/sys/devices/system/cpu/cpu%d/topology/core_id", i);
        core_of[i] = read_int(p);
        snprintf(p, sizeof p, "/sys/devices/system/cpu/cpu%d/topology/physical_package_id", i);
        pkg_of[i] = read_int(p);
        if (core_of[i] < 0) core_of[i] = i, pkg_of[i] = 0;
        int k = 0;
        while (k < n && (keys[k][0] != pkg_of[i] || keys[k][1] != core_of[i])) k++;
        if (k == n) keys[n][0] = pkg_of[i], keys[n][1] = core_of[i], masks[n] = 0, n++;
        masks[k] |= (ULONG_PTR)1 << i;
    }
    const DWORD need = (DWORD)(n * sizeof *info);
    if (*len < need) { *len = need; last_error = 122; return FALSE; }
    memset(info, 0, need);
    for (int k = 0; k < n; k++) {
        info[k].ProcessorMask = masks[k];
        info[k].Relationship = RelationProcessorCore;
        info[k].ProcessorCore.Flags = __builtin_popcountll(masks[k]) > 1;
    }
    *len = need;
    return TRUE;
#endif
}
void GetSystemInfo(SYSTEM_INFO *si) {
    memset(si, 0, sizeof *si);
#if defined(__APPLE__) && defined(__aarch64__)
    si->wProcessorArchitecture = 12;  /* PROCESSOR_ARCHITECTURE_ARM64 */
#else
    si->wProcessorArchitecture = 9;   /* PROCESSOR_ARCHITECTURE_AMD64 */
#endif
    si->dwPageSize = (DWORD)sysconf(_SC_PAGESIZE);
    si->dwAllocationGranularity = 0x10000;
    si->dwNumberOfProcessors = (DWORD)sysconf(_SC_NPROCESSORS_ONLN);
    DWORD_PTR proc, sys;
    GetProcessAffinityMask(NULL, &proc, &sys);
    si->dwActiveProcessorMask = proc;
    si->lpMinimumApplicationAddress = (void *)0x10000;
    si->lpMaximumApplicationAddress = (void *)0x7FFFFFFEFFFFULL;
}
void OutputDebugStringA(LPCSTR s) { fputs(s, stderr); }

/* ---- memory ---- */
static int prot_of(DWORD p) {
    switch (p & 0xFF) {
    case PAGE_NOACCESS: return PROT_NONE;
    case PAGE_READONLY: return PROT_READ;
    case PAGE_EXECUTE: case PAGE_EXECUTE_READ: return PROT_READ | PROT_EXEC;
    case PAGE_EXECUTE_READWRITE: return PROT_READ | PROT_WRITE | PROT_EXEC;
    default: return PROT_READ | PROT_WRITE;
    }
}
#if defined(__APPLE__)
static DWORD page_protect(int p) {
    if (p & PROT_EXEC) return p & PROT_WRITE ? PAGE_EXECUTE_READWRITE : p & PROT_READ ? PAGE_EXECUTE_READ : PAGE_EXECUTE;
    return p & PROT_WRITE ? PAGE_READWRITE : p & PROT_READ ? PAGE_READONLY : PAGE_NOACCESS;
}
/* Function pointers may be image-local; guest backing/ownership never is. */
static pthread_once_t guest_memory_once = PTHREAD_ONCE_INIT;
static int (*guest_commit)(void *, size_t);
static int (*guest_discard)(void *, size_t);
static int (*guest_protect)(void *, size_t, int, int *);
static void guest_memory_resolve(void) {
    guest_commit = (int (*)(void *, size_t))dlsym(RTLD_MAIN_ONLY, "hos_posix_guest_commit");
    guest_discard = (int (*)(void *, size_t))dlsym(RTLD_MAIN_ONLY, "hos_posix_guest_discard");
    guest_protect = (int (*)(void *, size_t, int, int *))dlsym(RTLD_MAIN_ONLY, "hos_posix_guest_protect");
}
static int guest_memory_services(void) {
    pthread_once(&guest_memory_once, guest_memory_resolve);
    if (guest_commit && guest_discard && guest_protect) return 1;
    errno = ENOSYS;
    return 0;
}
static int touches_guest(const void *addr, size_t size) {
    const uintptr_t lo = (uintptr_t)addr;
    return lo < GUEST_HI && (lo >= GUEST_LO || size > GUEST_LO - lo);
}
#endif
/* the reservations VirtualAlloc made, for MEM_RELEASE (which gives no size) */
static struct { uintptr_t base; size_t size; } regions[256];
static pthread_mutex_t regions_mu = PTHREAD_MUTEX_INITIALIZER;
/* guest pages given back so that they read as zero: MADV_REMOVE when the window is the memfd's (hos_main.c), as
   MADV_DONTNEED leaves a shared mapping's pages as they were; MADV_DONTNEED elsewhere */
static int discard_pages(void *p, size_t n) {
#if defined(__APPLE__)
    if (touches_guest(p, n)) return guest_memory_services() ? guest_discard(p, n) : -1;
    return darwin_mem_discard(p, n);
#else
    typedef int (*DiscardFn)(void *, size_t);
    static DiscardFn fn;
    static int looked;
    if (!looked) fn = (DiscardFn)dlsym(RTLD_DEFAULT, "hos_posix_guest_discard"), looked = 1;
    if (fn && (uintptr_t)p >= GUEST_LO && (uintptr_t)p + n <= GUEST_HI) return fn(p, n);
    return madvise(p, n, MADV_DONTNEED);
#endif
}
void *VirtualAlloc(void *addr, SIZE_T size, DWORD type, DWORD protect) {
#if defined(__APPLE__)
    if (!size || size > UINTPTR_MAX - (uintptr_t)addr || (uintptr_t)addr + size > UINTPTR_MAX - 4095) {
        last_error = ERROR_INVALID_PARAMETER;
        return NULL;
    }
    if (addr && (type & MEM_RESERVE) && touches_guest(addr, size)) {
        /* Only the canonical host reserves this window. No image-local release
           record may later unmap backing protected by an import pin. */
        last_error = ERROR_ALREADY_EXISTS;
        return NULL;
    }
#endif
    const uintptr_t page = 4096;
    if (type & MEM_RESET) {   /* (the contents are not wanted any more: they read as zero after this) */
        const uintptr_t lo = ((uintptr_t)addr + page - 1) & ~(page - 1), hi = ((uintptr_t)addr + size) & ~(page - 1);
#if defined(__APPLE__)
        if (hi > lo && discard_pages((void *)lo, hi - lo)) { fail_errno(); return NULL; }
#else
        if (hi > lo) discard_pages((void *)lo, hi - lo);
#endif
        return addr;
    }
    if (addr && (type & MEM_COMMIT) && !(type & MEM_RESERVE)) {
        /* (inside a reservation: made accessible; the guest window is accessible already) */
#if defined(__APPLE__)
        if (touches_guest(addr, size)) {
            if (!guest_memory_services() || guest_commit(addr, size)) { fail_errno(); return NULL; }
            return addr;
        }
        if (darwin_mem_protect(addr, size, prot_of(protect))) { fail_errno(); return NULL; }
#else
        if ((uintptr_t)addr >= GUEST_LO && (uintptr_t)addr + size <= GUEST_HI) return addr;
        const uintptr_t lo = (uintptr_t)addr & ~(page - 1), hi = ((uintptr_t)addr + size + page - 1) & ~(page - 1);
        if (mprotect((void *)lo, hi - lo, prot_of(protect))) { fail_errno(); return NULL; }
#endif
        return addr;
    }
    const int prot = (type & MEM_COMMIT) ? prot_of(protect) : PROT_NONE;
#if defined(__APPLE__)
    void *p = darwin_mem_map(addr, size, prot);
#else
    void *p = mmap(addr, size, prot, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | (addr ? MAP_FIXED_NOREPLACE : 0), -1, 0);
#endif
    if (p == MAP_FAILED || (addr && p != addr)) {
        if (p != MAP_FAILED) munmap(p, size);
#if defined(__APPLE__)
        fail_errno();
#else
        last_error = ERROR_INVALID_PARAMETER;
#endif
        return NULL;
    }
#if defined(__APPLE__)
    const size_t mask = (size_t)getpagesize() - 1;
    size = (size + mask) & ~mask;
#endif
    pthread_mutex_lock(&regions_mu);
#if defined(__APPLE__)
    int recorded = 0;
    for (int i = 0; i < 256; i++)
        if (!regions[i].base) { regions[i].base = (uintptr_t)p, regions[i].size = size; recorded = 1; break; }
    pthread_mutex_unlock(&regions_mu);
    if (!recorded) { munmap(p, size); last_error = ERROR_NOT_ENOUGH_MEMORY; return NULL; }
#else
    for (int i = 0; i < 256; i++)
        if (!regions[i].base) { regions[i].base = (uintptr_t)p, regions[i].size = size; break; }
    pthread_mutex_unlock(&regions_mu);
#endif
    return p;
}
BOOL VirtualFree(void *addr, SIZE_T size, DWORD type) {
    if (type & MEM_DECOMMIT) {   /* (kept mapped: decommitted memory reads as zero when touched again) */
#if defined(__APPLE__)
        if (size > UINTPTR_MAX - (uintptr_t)addr || (uintptr_t)addr + size > UINTPTR_MAX - 4095) {
            last_error = ERROR_INVALID_PARAMETER;
            return FALSE;
        }
#endif
        const uintptr_t lo = (uintptr_t)addr & ~(uintptr_t)4095, hi = ((uintptr_t)addr + size + 4095) & ~(uintptr_t)4095;
        return discard_pages((void *)lo, hi - lo) == 0 ? TRUE : fail_errno();
    }
    if (type & MEM_RELEASE) {
#if defined(__APPLE__)
        if (touches_guest(addr, size)) { last_error = ERROR_INVALID_PARAMETER; return FALSE; }
#endif
        pthread_mutex_lock(&regions_mu);
        for (int i = 0; i < 256; i++)
            if (regions[i].base == (uintptr_t)addr) {
#if defined(__APPLE__)
                if (munmap(addr, regions[i].size)) { pthread_mutex_unlock(&regions_mu); return fail_errno(); }
#else
                munmap(addr, regions[i].size);
#endif
                regions[i].base = 0;
                pthread_mutex_unlock(&regions_mu);
                return TRUE;
            }
        pthread_mutex_unlock(&regions_mu);
        last_error = ERROR_INVALID_PARAMETER;
        return FALSE;
    }
    return FALSE;
}
BOOL VirtualProtect(void *addr, SIZE_T size, DWORD protect, DWORD *old) {
#if defined(__APPLE__)
    int prior;
    if (touches_guest(addr, size)) {
        if (!guest_memory_services() || guest_protect(addr, size, prot_of(protect), &prior)) return fail_errno();
    } else {
        DarwinMemInfo info;
        if (darwin_mem_query(addr, &info) || !info.mapped) { last_error = ERROR_INVALID_PARAMETER; return FALSE; }
        prior = info.protect;
        if (darwin_mem_protect(addr, size, prot_of(protect))) return fail_errno();
    }
    if (old) *old = page_protect(prior);
    return TRUE;
#else
    const uintptr_t lo = (uintptr_t)addr & ~(uintptr_t)4095, hi = ((uintptr_t)addr + size + 4095) & ~(uintptr_t)4095;
    if (old) *old = PAGE_READWRITE;
    return mprotect((void *)lo, hi - lo, prot_of(protect)) == 0 ? TRUE : fail_errno();
#endif
}
SIZE_T VirtualQuery(const void *addr, MEMORY_BASIC_INFORMATION *mbi, SIZE_T size) {
#if defined(__APPLE__)
    if (!mbi || size < sizeof *mbi) { last_error = ERROR_INVALID_PARAMETER; return 0; }
#else
    if (size < sizeof *mbi) return 0;
#endif
    memset(mbi, 0, sizeof *mbi);
#if defined(__APPLE__)
    DarwinMemInfo info;
    if (darwin_mem_query(addr, &info)) { fail_errno(); return 0; }
    const uintptr_t a = (uintptr_t)addr, page = a & ~((uintptr_t)getpagesize() - 1);
    mbi->BaseAddress = (void *)page;
    mbi->RegionSize = info.end - page;
    if (!info.mapped) {
        mbi->State = MEM_FREE;
        mbi->Protect = PAGE_NOACCESS;
        return sizeof *mbi;
    }
    mbi->AllocationBase = (void *)info.base;
    mbi->Protect = mbi->AllocationProtect = page_protect(info.protect);
    mbi->State = info.protect ? MEM_COMMIT : MEM_RESERVE;
    mbi->Type = info.shared ? MEM_MAPPED : MEM_PRIVATE;
    if (a >= GUEST_LO && a < GUEST_HI) {
        /* The guest's demand-paged window was committed at reservation, even
           when VirtualProtect subsequently makes a page NOACCESS/RO. */
        mbi->AllocationBase = (void *)GUEST_LO;
        mbi->AllocationProtect = PAGE_READWRITE;
        mbi->State = MEM_COMMIT;
        if (mbi->RegionSize > GUEST_HI - page) mbi->RegionSize = GUEST_HI - page;
    } else {
        pthread_mutex_lock(&regions_mu);
        for (int i = 0; i < 256; i++) {
            if (a < regions[i].base || a - regions[i].base >= regions[i].size) continue;
            mbi->AllocationBase = (void *)regions[i].base;
            const size_t left = regions[i].size - (page - regions[i].base);
            if (mbi->RegionSize > left) mbi->RegionSize = left;
            break;
        }
        pthread_mutex_unlock(&regions_mu);
    }
    return sizeof *mbi;
#else
    const uintptr_t a = (uintptr_t)addr, page = a & ~(uintptr_t)4095;
    mbi->BaseAddress = (void *)page;
    if (a >= GUEST_LO && a < GUEST_HI) {
        mbi->AllocationBase = (void *)GUEST_LO;
        mbi->RegionSize = GUEST_HI - page;
        mbi->State = MEM_COMMIT, mbi->Protect = mbi->AllocationProtect = PAGE_READWRITE, mbi->Type = 0x20000;
        return sizeof *mbi;
    }
    /* (anything else: the kernel's map of the process) */
    FILE *f = fopen("/proc/self/maps", "r");
    char line[512];
    uintptr_t prev_end = 0;
    mbi->State = MEM_FREE, mbi->Protect = PAGE_NOACCESS, mbi->RegionSize = 4096;
    while (f && fgets(line, sizeof line, f)) {
        unsigned long lo, hi;
        char perms[8] = "";
        if (sscanf(line, "%lx-%lx %7s", &lo, &hi, perms) != 3) continue;
        if (a < lo) {
            mbi->RegionSize = lo - (page > prev_end ? page : prev_end);
            break;
        }
        prev_end = hi;
        if (a >= hi) continue;
        mbi->AllocationBase = (void *)lo;
        mbi->RegionSize = hi - page;
        const int r = perms[0] == 'r', w = perms[1] == 'w', x = perms[2] == 'x';
        mbi->State = r || w || x ? MEM_COMMIT : MEM_RESERVE;
        mbi->Protect = mbi->AllocationProtect = !r ? PAGE_NOACCESS : x ? (w ? PAGE_EXECUTE_READWRITE : PAGE_EXECUTE_READ)
                                                                       : (w ? PAGE_READWRITE : PAGE_READONLY);
        mbi->Type = 0x20000;
        break;
    }
    if (f) fclose(f);
#endif
    return sizeof *mbi;
}

/* ---- modules ---- */
static void exe_path(char *out, size_t cap) {
#if defined(__APPLE__)
    const int e = darwin_executable_path(out, cap);
    if (e) { if (cap) out[0] = 0; last_error = error_of(e); }
#else
    const ssize_t n = readlink("/proc/self/exe", out, cap - 1);
    out[n > 0 ? n : 0] = 0;
#endif
}
#if !defined(__APPLE__)
/* a Windows library name, as the Linux one: SDL3.dll -> libSDL3.so.0, SDL2.dll -> libSDL2-2.0.so.0,
   vulkan-1.dll -> libvulkan.so.1, x.dll -> x.so */
static const char *linux_name(const char *base) {
    static const char *map[][2] = {{"sdl3.dll", "libSDL3.so.0"}, {"sdl2.dll", "libSDL2-2.0.so.0"},
                                   {"vulkan-1.dll", "libvulkan.so.1"}};
    for (size_t i = 0; i < sizeof map / sizeof map[0]; i++)
        if (!strcasecmp(base, map[i][0])) return map[i][1];
    return NULL;
}
#endif
static __thread char load_error[512];   /* (dlerror()'s text for the last failure: hos_load_error) */
HMODULE LoadLibraryA(LPCSTR name) {
    load_error[0] = 0;
    if (!name) return NULL;
    char path[PATH_MAX];
#if defined(__APPLE__)
    if (!hos_darwin_library_path(name, path, sizeof path)) { last_error = ERROR_FILE_NOT_FOUND; return NULL; }
    HMODULE handle = darwin_module_open(path, load_error, sizeof load_error);
    if (!handle) last_error = load_error[0] ? ERROR_FILE_NOT_FOUND : ERROR_NOT_ENOUGH_MEMORY;
    return handle;
#else
    snprintf(path, sizeof path, "%s", name);
    for (char *p = path; *p; p++) if (*p == '\\') *p = '/';
    char *slash = strrchr(path, '/');
    char *base = slash ? slash + 1 : path;
    const char *mapped = linux_name(base);
    if (mapped) {
        snprintf(base, sizeof path - (size_t)(base - path), "%s", mapped);
    } else {
        const size_t n = strlen(path);
        if (n > 4 && !strcasecmp(path + n - 4, ".dll")) {
            if (!slash) return NULL;   /* (a Windows system library: kernel32, xinput, imm32 ...) */
            strcpy(path + n - 4, ".so");
        }
    }
#endif
    HMODULE m = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!m) {
        last_error = ERROR_FILE_NOT_FOUND;
        const char *why = dlerror();
        snprintf(load_error, sizeof load_error, "%s", why ? why : "");
    }
    return m;
}
const char *hos_load_error(void) { return load_error; }
BOOL FreeLibrary(HMODULE m) {
#if defined(__APPLE__)
    const int ok = darwin_module_close(m);
    if (!ok) last_error = ERROR_INVALID_HANDLE;
    return ok;
#else
    return m && dlclose(m) == 0;
#endif
}
FARPROC GetProcAddress(HMODULE m, LPCSTR name) {
#if defined(__APPLE__)
    if (m == (HMODULE)_dyld_get_image_header(0)) return (FARPROC)dlsym(RTLD_MAIN_ONLY, name);
#endif
    return m ? (FARPROC)dlsym(m, name) : NULL;
}
HMODULE GetModuleHandleA(LPCSTR name) {
#if defined(__APPLE__)
    if (!name) return (HMODULE)_dyld_get_image_header(0);   /* the executable, even when called from the renderer */
#else
    if (!name) return dlopen(NULL, RTLD_NOW);
#endif
    return NULL;   /* (Windows' own modules: none here) */
}
BOOL GetModuleHandleExA(DWORD flags, LPCSTR name, HMODULE *out) {
    *out = NULL;
    if (!(flags & GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS)) {
        *out = GetModuleHandleA(name);
        return *out != NULL;
    }
    Dl_info di;
    if (!dladdr(name, &di) || !di.dli_fbase) return FALSE;
    *out = di.dli_fbase;   /* (the module's base address, as an HMODULE is on Windows: crash offsets subtract it) */
    return TRUE;
}
DWORD GetModuleFileNameA(HMODULE m, LPSTR out, DWORD cap) {
#if defined(__APPLE__)
    if (!out || !cap) { last_error = ERROR_INVALID_PARAMETER; return 0; }
    char path[PATH_MAX] = "";
    if (!m || m == (HMODULE)_dyld_get_image_header(0)) exe_path(path, sizeof path);
    else darwin_module_path(m, path, sizeof path);
    if (!path[0]) { out[0] = 0; last_error = ERROR_INVALID_HANDLE; return 0; }
    const size_t n = strlen(path);
    const size_t copy = n < cap - 1 ? n : cap - 1;
    memcpy(out, path, copy);
    out[copy] = 0;
    if (n >= cap) { last_error = ERROR_INSUFFICIENT_BUFFER; return cap; }
    return (DWORD)n;
#else
    char path[PATH_MAX] = "";
    Dl_info di;
    if (!m) {
        exe_path(path, sizeof path);
    } else if (dladdr(m, &di) && di.dli_fname) {
        Dl_info exe;
        if (dladdr((void *)&exe_path, &exe) && exe.dli_fbase == di.dli_fbase && strcmp(exe.dli_fname, di.dli_fname) &&
            !strchr(di.dli_fname, '/'))
            exe_path(path, sizeof path);
        else if (!realpath(di.dli_fname, path))
            snprintf(path, sizeof path, "%s", di.dli_fname);
        if (!path[0]) exe_path(path, sizeof path);
    } else {
        void *lm = NULL;   /* (a handle from LoadLibraryA) */
        if (dlinfo(m, RTLD_DI_LINKMAP, &lm) == 0 && lm) snprintf(path, sizeof path, "%s", ((const char **)lm)[1]);
    }
    if (!cap) return 0;
    const size_t n = strlen(path);
    const size_t k = n < cap - 1 ? n : cap - 1;
    memcpy(out, path, k);
    out[k] = 0;
    return (DWORD)k;
#endif
}
static void slashes(char *dst, size_t cap, const char *src) {
    snprintf(dst, cap, "%s", src);
    for (char *p = dst; *p; p++) if (*p == '\\') *p = '/';
}
BOOL SetCurrentDirectoryA(LPCSTR dir) {
    char p[PATH_MAX];
    slashes(p, sizeof p, dir);
    return chdir(p) == 0 ? TRUE : fail_errno();
}
DWORD GetCurrentDirectoryA(DWORD cap, LPSTR out) {
    char p[PATH_MAX];
    if (!getcwd(p, sizeof p)) return 0;
    const DWORD n = (DWORD)strlen(p);
    if (n + 1 > cap) return n + 1;
    memcpy(out, p, n + 1);
    return n;
}

/* ---- files ---- */
typedef struct { HObj h; int fd; } HFile;
static HFile std_files[3] = {{{H_FILE}, 0}, {{H_FILE}, 1}, {{H_FILE}, 2}};
HANDLE GetStdHandle(DWORD which) {
    if (which == STD_INPUT_HANDLE) return &std_files[0];
    if (which == STD_OUTPUT_HANDLE) return &std_files[1];
    if (which == STD_ERROR_HANDLE) return &std_files[2];
    return INVALID_HANDLE_VALUE;
}
HANDLE CreateFileA(LPCSTR name, DWORD access, DWORD share, void *attr, DWORD disposition, DWORD flags, HANDLE tmpl) {
    (void)share, (void)attr, (void)flags, (void)tmpl;
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    int o = (access & GENERIC_READ) && (access & GENERIC_WRITE) ? O_RDWR : (access & GENERIC_WRITE) ? O_WRONLY : O_RDONLY;
    switch (disposition) {
    case CREATE_NEW: o |= O_CREAT | O_EXCL; break;
    case CREATE_ALWAYS: o |= O_CREAT | O_TRUNC; break;
    case OPEN_ALWAYS: o |= O_CREAT; break;
    case TRUNCATE_EXISTING: o |= O_TRUNC; break;
    default: break;
    }
    const int fd = open(path, o | O_CLOEXEC, 0644);
    if (fd < 0) {
        last_error = errno == EEXIST ? ERROR_FILE_EXISTS : error_of(errno);
        return INVALID_HANDLE_VALUE;
    }
    struct stat st;
    if (fstat(fd, &st) == 0 && S_ISDIR(st.st_mode)) {   /* (Windows opens no folder this way) */
        close(fd);
        last_error = ERROR_ACCESS_DENIED;
        return INVALID_HANDLE_VALUE;
    }
    HFile *f = (HFile *)calloc(1, sizeof *f);
    f->h.type = H_FILE, f->fd = fd;
    return f;
}
BOOL ReadFile(HANDLE h, void *buf, DWORD n, DWORD *got, OVERLAPPED *ov) {
    if (got) *got = 0;
    if (!is(h, H_FILE)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    const int fd = ((HFile *)h)->fd;
    off_t at = ov ? (off_t)((uint64_t)ov->OffsetHigh << 32 | ov->Offset) : 0;
    DWORD done = 0;
    while (done < n) {
        const ssize_t r = ov ? pread(fd, (char *)buf + done, n - done, at + done) : read(fd, (char *)buf + done, n - done);
        if (r < 0 && errno == EINTR) continue;
        if (r < 0) { if (got) *got = done; return fail_errno(); }
        if (!r) break;
        done += (DWORD)r;
    }
    if (got) *got = done;
    if (ov && !done && n) { last_error = ERROR_HANDLE_EOF; return FALSE; }
    return TRUE;
}
BOOL WriteFile(HANDLE h, const void *buf, DWORD n, DWORD *put, OVERLAPPED *ov) {
    if (put) *put = 0;
    if (!is(h, H_FILE)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    const int fd = ((HFile *)h)->fd;
    off_t at = ov ? (off_t)((uint64_t)ov->OffsetHigh << 32 | ov->Offset) : 0;
    DWORD done = 0;
    while (done < n) {
        const ssize_t r = ov ? pwrite(fd, (const char *)buf + done, n - done, at + done) : write(fd, (const char *)buf + done, n - done);
        if (r < 0 && errno == EINTR) continue;
        if (r <= 0) { if (put) *put = done; return fail_errno(); }
        done += (DWORD)r;
    }
    if (put) *put = done;
    return TRUE;
}
BOOL SetFilePointerEx(HANDLE h, LARGE_INTEGER dist, LARGE_INTEGER *pos, DWORD method) {
    if (!is(h, H_FILE)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    const off_t r = lseek(((HFile *)h)->fd, (off_t)dist.QuadPart, method == FILE_END ? SEEK_END : method == FILE_CURRENT ? SEEK_CUR : SEEK_SET);
    if (r < 0) return fail_errno();
    if (pos) pos->QuadPart = r;
    return TRUE;
}
BOOL GetFileSizeEx(HANDLE h, LARGE_INTEGER *size) {
    struct stat st;
    if (!is(h, H_FILE) || fstat(((HFile *)h)->fd, &st)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    size->QuadPart = st.st_size;
    return TRUE;
}
DWORD GetFileSize(HANDLE h, DWORD *high) {
    LARGE_INTEGER s;
    if (!GetFileSizeEx(h, &s)) return INVALID_FILE_SIZE;
    if (high) *high = (DWORD)((uint64_t)s.QuadPart >> 32);
    return (DWORD)s.QuadPart;
}
BOOL SetEndOfFile(HANDLE h) {
    if (!is(h, H_FILE)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    const int fd = ((HFile *)h)->fd;
    const off_t at = lseek(fd, 0, SEEK_CUR);
    return at >= 0 && ftruncate(fd, at) == 0 ? TRUE : fail_errno();
}
BOOL FlushFileBuffers(HANDLE h) {
    if (!is(h, H_FILE)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    return fdatasync(((HFile *)h)->fd) == 0 || errno == EINVAL ? TRUE : fail_errno();
}
DWORD GetFileType(HANDLE h) {
    struct stat st;
    if (!is(h, H_FILE) || fstat(((HFile *)h)->fd, &st)) return FILE_TYPE_UNKNOWN;
    if (S_ISREG(st.st_mode)) return FILE_TYPE_DISK;
    if (S_ISFIFO(st.st_mode)) return FILE_TYPE_PIPE;
    /* (a terminal is the console; /dev/null and the journal's socket, where a desktop launcher sends it, count as none) */
    if (S_ISCHR(st.st_mode)) return isatty(((HFile *)h)->fd) ? FILE_TYPE_CHAR : FILE_TYPE_UNKNOWN;
    return FILE_TYPE_UNKNOWN;
}
BOOL GetConsoleMode(HANDLE h, DWORD *mode) {
    if (!is(h, H_FILE) || !isatty(((HFile *)h)->fd)) return FALSE;
    if (mode) *mode = 0;
    return TRUE;
}
DWORD GetFileAttributesA(LPCSTR name) {
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    struct stat st;
    if (stat(path, &st)) {
        fail_errno();
        return INVALID_FILE_ATTRIBUTES;
    }
    DWORD at = S_ISDIR(st.st_mode) ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
    struct stat link;   /* (longshot: a symbolic link is marked as Windows marks one, a reparse point; find_next too) */
    if (lstat(path, &link) == 0 && S_ISLNK(link.st_mode)) at |= FILE_ATTRIBUTE_REPARSE_POINT;
    return at;
}
/* (save path checks must see a dangling link too; other callers keep their existing attribute results) */
DWORD hos_posix_save_attributes(LPCSTR name) {
    DWORD at = GetFileAttributesA(name);
    if (at != INVALID_FILE_ATTRIBUTES) return at;
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    struct stat st;
    if (lstat(path, &st) == 0 && S_ISLNK(st.st_mode)) return FILE_ATTRIBUTE_REPARSE_POINT;
    return INVALID_FILE_ATTRIBUTES;
}
/* (only save walks need read and close errors; the game's directory calls keep their usual path) */
BOOL hos_posix_save_walk(LPCSTR name, int (*visit)(void *, const char *, DWORD), void *arg) {
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    DIR *dir = opendir(path);
    if (!dir) return fail_errno();
    BOOL ok = TRUE;
    struct dirent *e;
    while ((errno = 0, e = readdir(dir)) != NULL) {
        if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
        char full[PATH_MAX];
        if (!e->d_name[0] || strchr(e->d_name, '/') || strchr(e->d_name, '\\') ||
            snprintf(full, sizeof full, "%s/%s", path, e->d_name) >= (int)sizeof full) { ok = FALSE; break; }
        DWORD at = hos_posix_save_attributes(full);
        if (at == INVALID_FILE_ATTRIBUTES || !visit(arg, e->d_name, at)) { ok = FALSE; break; }
    }
    if (ok && errno) ok = fail_errno();
    if (closedir(dir)) ok = fail_errno();
    return ok;
}
BOOL CreateDirectoryA(LPCSTR name, void *attr) {
    (void)attr;
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    if (mkdir(path, 0755) == 0) return TRUE;
    last_error = errno == EEXIST ? ERROR_ALREADY_EXISTS : errno == ENOENT ? ERROR_PATH_NOT_FOUND : error_of(errno);
    return FALSE;
}
BOOL RemoveDirectoryA(LPCSTR name) {
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    return rmdir(path) == 0 ? TRUE : fail_errno();
}
BOOL DeleteFileA(LPCSTR name) {
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    return unlink(path) == 0 ? TRUE : fail_errno();
}
/* (the save owner keeps this descriptor until process exit; a busy save still mounts in place) */
int hos_posix_save_owner(LPCSTR name, int *busy) {
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    *busy = 0;
    int fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return -1;
    if (flock(fd, LOCK_EX | LOCK_NB) != 0) {
        *busy = errno == EWOULDBLOCK || errno == EAGAIN;
        close(fd);
        return -1;
    }
    return fd;
}
/* An in-place save cannot be attributed to one slot when another name refers to the same file. */
int hos_posix_save_file_single_link(HANDLE handle) {
    HFile *file = (HFile *)handle;
    struct stat st;
    return fstat(file->fd, &st) == 0 && st.st_nlink == 1;
}
/* (which file a handle is, whatever name opened it) */
int hos_posix_save_file_id(HANDLE handle, uint64_t id[2]) {
    struct stat st;
    if (fstat(((HFile *)handle)->fd, &st)) return 0;
    id[0] = st.st_dev, id[1] = st.st_ino;
    return 1;
}
/* (save journals need directory entries on disk too, before relying on a flushed file's name) */
BOOL hos_posix_sync_directory(LPCSTR name) {
    char path[PATH_MAX];
    slashes(path, sizeof path, name);
    const int fd = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) return fail_errno();
    int result = fsync(fd);
    const int why = errno;
    if (close(fd) && !result) return fail_errno();
    if (result) { errno = why; return fail_errno(); }
    return TRUE;
}
BOOL MoveFileExA(LPCSTR from, LPCSTR to, DWORD flags) {
    char a[PATH_MAX], b[PATH_MAX];
    slashes(a, sizeof a, from);
    slashes(b, sizeof b, to);
    struct stat st;
    if (!(flags & MOVEFILE_REPLACE_EXISTING) && stat(b, &st) == 0) { last_error = ERROR_ALREADY_EXISTS; return FALSE; }
    return rename(a, b) == 0 ? TRUE : fail_errno();
}
BOOL MoveFileA(LPCSTR from, LPCSTR to) { return MoveFileExA(from, to, 0); }
BOOL CopyFileA(LPCSTR from, LPCSTR to, BOOL fail_if_exists) {
    char a[PATH_MAX], b[PATH_MAX];
    slashes(a, sizeof a, from);
    slashes(b, sizeof b, to);
    const int in = open(a, O_RDONLY | O_CLOEXEC);
    if (in < 0) return fail_errno();
    const int out = open(b, O_WRONLY | O_CREAT | O_CLOEXEC | (fail_if_exists ? O_EXCL : O_TRUNC), 0644);
    if (out < 0) { close(in); return fail_errno(); }
    char buf[1 << 16];
    ssize_t n;
    BOOL ok = TRUE;
    while ((n = read(in, buf, sizeof buf)) > 0)
        if (write(out, buf, (size_t)n) != n) { ok = fail_errno(); break; }
    close(in), close(out);
    return ok;
}
typedef struct { HObj h; DIR *d; char dir[PATH_MAX], pat[256]; } HFind;
static BOOL find_next(HFind *f, WIN32_FIND_DATAA *fd) {
    struct dirent *e;
    while ((e = readdir(f->d)) != NULL) {
        if (fnmatch(f->pat, e->d_name, FNM_CASEFOLD) && strcmp(f->pat, "*.*")) continue;
        memset(fd, 0, sizeof *fd);
        snprintf(fd->cFileName, sizeof fd->cFileName, "%s", e->d_name);
        char full[PATH_MAX + 260];
        snprintf(full, sizeof full, "%s/%s", f->dir, e->d_name);
        struct stat st;
        if (stat(full, &st) == 0) {
            fd->dwFileAttributes = S_ISDIR(st.st_mode) ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
            fd->nFileSizeLow = (DWORD)st.st_size, fd->nFileSizeHigh = (DWORD)((uint64_t)st.st_size >> 32);
        } else {
            fd->dwFileAttributes = e->d_type == DT_DIR ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL;
        }
        struct stat link;   /* (longshot: a symbolic link is marked as Windows marks one, a reparse point) */
        if (lstat(full, &link) == 0 && S_ISLNK(link.st_mode)) fd->dwFileAttributes |= FILE_ATTRIBUTE_REPARSE_POINT;
        return TRUE;
    }
    last_error = ERROR_NO_MORE_FILES;
    return FALSE;
}
HANDLE FindFirstFileA(LPCSTR pattern, WIN32_FIND_DATAA *fd) {
    HFind *f = (HFind *)calloc(1, sizeof *f);
    f->h.type = H_FIND;
    slashes(f->dir, sizeof f->dir, pattern);
    char *slash = strrchr(f->dir, '/');
    if (slash) {
        snprintf(f->pat, sizeof f->pat, "%s", slash + 1);
        if (slash == f->dir) slash[1] = 0;
        else *slash = 0;
    } else {
        snprintf(f->pat, sizeof f->pat, "%s", f->dir);
        strcpy(f->dir, ".");
    }
    f->d = opendir(f->dir);
    if (!f->d) {
        last_error = errno == ENOENT ? ERROR_PATH_NOT_FOUND : error_of(errno);
        free(f);
        return INVALID_HANDLE_VALUE;
    }
    if (!find_next(f, fd)) {
        closedir(f->d);
        free(f);
        last_error = ERROR_FILE_NOT_FOUND;
        return INVALID_HANDLE_VALUE;
    }
    return f;
}
BOOL FindNextFileA(HANDLE h, WIN32_FIND_DATAA *fd) {
    if (!is(h, H_FIND)) { last_error = ERROR_INVALID_HANDLE; return FALSE; }
    return find_next((HFind *)h, fd);
}
BOOL FindClose(HANDLE h) {
    if (!is(h, H_FIND)) return FALSE;
    HFind *f = (HFind *)h;
    closedir(f->d);
    f->h.type = 0;
    free(f);
    return TRUE;
}

BOOL CloseHandle(HANDLE h) {
    if (!h || h == INVALID_HANDLE_VALUE || h == PSEUDO_THREAD || h == GetCurrentProcess()) return TRUE;
    if (h >= (HANDLE)&std_files[0] && h <= (HANDLE)&std_files[2]) return TRUE;
    HObj *o = (HObj *)h;
    switch (o->type) {
    case H_THREAD: thread_unref((HThread *)h); return TRUE;
    case H_EVENT:
    case H_SEMA: {
        HEvent *e = (HEvent *)h;
        e->h.type = 0;
        pthread_mutex_destroy(&e->mu);
        pthread_cond_destroy(&e->cv);
        free(e);
        return TRUE;
    }
    case H_TIMER: o->type = 0; free(o); return TRUE;
    case H_FILE: {
        const int result = close(((HFile *)h)->fd);
        o->type = 0; free(o);
        return result == 0 ? TRUE : fail_errno();
    }
    case H_FIND: return FindClose(h);
    }
    last_error = ERROR_INVALID_HANDLE;
    return FALSE;
}

/* ---- exceptions ---- */
static PVECTORED_EXCEPTION_HANDLER handlers[16];
static int nhandlers;
static LPTOP_LEVEL_EXCEPTION_FILTER unhandled;
static struct sigaction previous[32];
static pthread_mutex_t handlers_mu = PTHREAD_MUTEX_INITIALIZER;

static void context_from(CONTEXT *c, const ucontext_t *uc) {
#if defined(__APPLE__)
    darwin_fault_context_from(c, uc);
#else
    const greg_t *g = uc->uc_mcontext.gregs;
    c->Rax = (DWORD64)g[REG_RAX], c->Rcx = (DWORD64)g[REG_RCX], c->Rdx = (DWORD64)g[REG_RDX], c->Rbx = (DWORD64)g[REG_RBX];
    c->Rsp = (DWORD64)g[REG_RSP], c->Rbp = (DWORD64)g[REG_RBP], c->Rsi = (DWORD64)g[REG_RSI], c->Rdi = (DWORD64)g[REG_RDI];
    c->R8 = (DWORD64)g[REG_R8], c->R9 = (DWORD64)g[REG_R9], c->R10 = (DWORD64)g[REG_R10], c->R11 = (DWORD64)g[REG_R11];
    c->R12 = (DWORD64)g[REG_R12], c->R13 = (DWORD64)g[REG_R13], c->R14 = (DWORD64)g[REG_R14], c->R15 = (DWORD64)g[REG_R15];
    c->Rip = (DWORD64)g[REG_RIP], c->EFlags = (DWORD)g[REG_EFL], c->ContextFlags = CONTEXT_FULL;
#endif
}
static void context_to(ucontext_t *uc, const CONTEXT *c) {
#if defined(__APPLE__)
    darwin_fault_context_to(uc, c);
#else
    greg_t *g = uc->uc_mcontext.gregs;
    g[REG_RAX] = (greg_t)c->Rax, g[REG_RCX] = (greg_t)c->Rcx, g[REG_RDX] = (greg_t)c->Rdx, g[REG_RBX] = (greg_t)c->Rbx;
    g[REG_RSP] = (greg_t)c->Rsp, g[REG_RBP] = (greg_t)c->Rbp, g[REG_RSI] = (greg_t)c->Rsi, g[REG_RDI] = (greg_t)c->Rdi;
    g[REG_R8] = (greg_t)c->R8, g[REG_R9] = (greg_t)c->R9, g[REG_R10] = (greg_t)c->R10, g[REG_R11] = (greg_t)c->R11;
    g[REG_R12] = (greg_t)c->R12, g[REG_R13] = (greg_t)c->R13, g[REG_R14] = (greg_t)c->R14, g[REG_R15] = (greg_t)c->R15;
    g[REG_RIP] = (greg_t)c->Rip;
#endif
}
static void on_signal(int sig, siginfo_t *si, void *uctx) {
    ucontext_t *uc = (ucontext_t *)uctx;
    EXCEPTION_RECORD rec;
    memset(&rec, 0, sizeof rec);
    CONTEXT ctx;
    context_from(&ctx, uc);
    rec.ExceptionCode = sig == SIGSEGV || sig == SIGBUS ? EXCEPTION_ACCESS_VIOLATION
                      : sig == SIGILL ? EXCEPTION_ILLEGAL_INSTRUCTION
                      : sig == SIGFPE ? EXCEPTION_INT_DIVIDE_BY_ZERO : EXCEPTION_BREAKPOINT;
    rec.ExceptionAddress = (void *)(uintptr_t)ctx.Rip;
    if (sig == SIGSEGV || sig == SIGBUS) {
        rec.NumberParameters = 2;
#if defined(__APPLE__)
        rec.ExceptionInformation[0] = darwin_fault_access(uc);
#else
        rec.ExceptionInformation[0] = (uc->uc_mcontext.gregs[REG_ERR] & 2) ? 1 : 0;   /* (1: a write) */
#endif
        rec.ExceptionInformation[1] = (ULONG_PTR)si->si_addr;
    }
    EXCEPTION_POINTERS ep = {&rec, &ctx};
    for (int i = 0; i < nhandlers; i++)
        if (handlers[i] && handlers[i](&ep) == EXCEPTION_CONTINUE_EXECUTION) {
            context_to(uc, &ctx);
            return;
        }
    /* Keep POSIX metadata in the unused tail, without changing NumberParameters
       (the legacy CRASH log's read/write interpretation stays unchanged). */
    rec.ExceptionInformation[13] = (ULONG_PTR)sig;
    rec.ExceptionInformation[14] = (ULONG_PTR)(intptr_t)si->si_code;
    /* (once: SetUnhandledExceptionFilter publishes it under handlers_mu, which a signal handler cannot take) */
    const LPTOP_LEVEL_EXCEPTION_FILTER filter = __atomic_load_n(&unhandled, __ATOMIC_ACQUIRE);
    if (filter && filter(&ep) == EXCEPTION_CONTINUE_EXECUTION) {
        context_to(uc, &ctx);
        return;
    }
    /* not ours: whoever had the signal before, else the default (the fault comes again and ends the process) */
    const struct sigaction *p = &previous[sig];
    if ((p->sa_flags & SA_SIGINFO) && p->sa_sigaction) {
        p->sa_sigaction(sig, si, uctx);
        return;
    }
    if (p->sa_handler != SIG_IGN && p->sa_handler != SIG_DFL && p->sa_handler) {
        p->sa_handler(sig);
        return;
    }
    signal(sig, SIG_DFL);
    if (si->si_code <= 0) raise(sig);   /* sent signals cannot re-fault; real faults keep their original core siginfo */
}
static void install_signals(void) {
    static int done;
    if (done) return;
    done = 1;
    const int sigs[] = {SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT};
    for (size_t i = 0; i < sizeof sigs / sizeof sigs[0]; i++) {
        struct sigaction sa;
        memset(&sa, 0, sizeof sa);
        sa.sa_sigaction = on_signal;
#if defined(__APPLE__)
        darwin_fault_action(&sa);
#else
        sa.sa_flags = SA_SIGINFO | SA_NODEFER;
        sigemptyset(&sa.sa_mask);
#endif
        sigaction(sigs[i], &sa, &previous[sigs[i]]);
    }
}
void *AddVectoredExceptionHandler(ULONG first, PVECTORED_EXCEPTION_HANDLER h) {
    pthread_mutex_lock(&handlers_mu);
    install_signals();
    if (nhandlers < 16) {
        if (first) {
            memmove(&handlers[1], &handlers[0], sizeof handlers[0] * (size_t)nhandlers);
            handlers[0] = h;
        } else {
            handlers[nhandlers] = h;
        }
        nhandlers++;
    }
    pthread_mutex_unlock(&handlers_mu);
    return (void *)h;
}
ULONG RemoveVectoredExceptionHandler(void *h) {
    pthread_mutex_lock(&handlers_mu);
    for (int i = 0; i < nhandlers; i++)
        if ((void *)handlers[i] == h) {
            memmove(&handlers[i], &handlers[i + 1], sizeof handlers[0] * (size_t)(nhandlers - i - 1));
            nhandlers--;
            pthread_mutex_unlock(&handlers_mu);
            return 1;
        }
    pthread_mutex_unlock(&handlers_mu);
    return 0;
}
LPTOP_LEVEL_EXCEPTION_FILTER SetUnhandledExceptionFilter(LPTOP_LEVEL_EXCEPTION_FILTER f) {
    pthread_mutex_lock(&handlers_mu);
    install_signals();
    LPTOP_LEVEL_EXCEPTION_FILTER old = __atomic_exchange_n(&unhandled, f, __ATOMIC_ACQ_REL);
    pthread_mutex_unlock(&handlers_mu);
    return old;
}

/* ---- the window's state, kept by display_sdl.c in the executable (found by name from the Vulkan back end) ---- */
static volatile uint8_t no_keys[256];
static volatile uint8_t *keys_table(void) {
    static volatile uint8_t *keys;
    volatile uint8_t *table = __atomic_load_n(&keys, __ATOMIC_ACQUIRE);
    if (!table) {
        volatile uint8_t *k = (volatile uint8_t *)dlsym(RTLD_DEFAULT, "hos_posix_keys");
        table = k ? k : no_keys;
        __atomic_store_n(&keys, table, __ATOMIC_RELEASE);
    }
    return table;
}
SHORT GetAsyncKeyState(int vk) { return __atomic_load_n(&keys_table()[vk & 255], __ATOMIC_RELAXED) ? (SHORT)0x8000 : 0; }
SHORT GetKeyState(int vk) { return GetAsyncKeyState(vk); }
static volatile int *window_state(void) {   /* [0] focused, [1] screen width, [2] screen height, [3] fullscreen, [4] a pop-out focused */
    static volatile int none[5];
    static volatile int *s;
    if (!s) {
        volatile int *k = (volatile int *)dlsym(RTLD_DEFAULT, "hos_posix_window");
        s = k ? k : none;
    }
    return s;
}
int GetSystemMetrics(int index) {
    if (index == SM_CXSCREEN) return window_state()[1];
    if (index == SM_CYSCREEN) return window_state()[2];
    return 0;
}
/* (the focus, set on the window's thread, display_sdl.c, read on the game's: an atomic load; the game window's or one of
   its pop-out windows', both the process's own as on Windows) */
HWND GetForegroundWindow(void) {
    return __atomic_load_n(&window_state()[0], __ATOMIC_ACQUIRE) || __atomic_load_n(&window_state()[4], __ATOMIC_ACQUIRE)
               ? (HWND)(uintptr_t)1 : NULL;
}
/* (longshot) whether a key the control bridge pushed is held now (display_sdl.c's hos_posix_bridge_held): game_host.c's
   hos_input_taken counts the game's window as in front then, so a scripted run's keys reach what reads held keys */
int hos_bridge_key_held(void) {
    static volatile int none;
    static volatile int *held;
    if (!held) {
        volatile int *h = (volatile int *)dlsym(RTLD_DEFAULT, "hos_posix_bridge_held");
        held = h ? h : &none;
    }
    return __atomic_load_n(held, __ATOMIC_ACQUIRE) != 0;
}
BOOL PostMessageA(HWND w, UINT msg, WPARAM wp, LPARAM lp) {   /* (to the window's thread: display_sdl.c) */
    (void)w;
    typedef void (*PostFn)(uint32_t, uintptr_t, intptr_t);
    static PostFn post;
    if (!post) post = (PostFn)dlsym(RTLD_DEFAULT, "hos_posix_post_message");
    if (!post) return FALSE;
    post(msg, wp, lp);
    return TRUE;
}
LONG GetWindowLongA(HWND w, int index) {
    (void)w;
    return index == GWL_STYLE && !window_state()[3] ? WS_CAPTION : 0;
}
DWORD GetWindowThreadProcessId(HWND w, DWORD *pid) {
    if (pid) *pid = w ? (DWORD)getpid() : 0;
    return w ? GetCurrentThreadId() : 0;
}
/* (longshot) game/crates/longshot-game/src/builder_link.rs: the builder shows it (1 shown, 0 not, -1 no builder); weak, as
   the Vulkan back end has this file without the game side */
int game_builder_message_box(const char *title, const char *text) __attribute__((weak));
int MessageBoxA(HWND w, LPCSTR text, LPCSTR caption, UINT type) {
    (void)w, (void)type;
    fprintf(stderr, "%s: %s\n", caption ? caption : "Longshot", text ? text : "");
    /* (the builder's, when one serves the game: the sandboxed game runs no program, and SDL's box on Wayland is zenity's) */
    if (game_builder_message_box && game_builder_message_box(caption ? caption : "Longshot", text ? text : "") >= 0)
        return 1;
    typedef int (*ShowFn)(uint32_t, const char *, const char *, void *);   /* (SDL3's and SDL2's alike; its result unread) */
#if defined(__APPLE__)
    void *sdl = dlopen("libSDL3.0.dylib", RTLD_NOW | RTLD_NOLOAD);
    if (!sdl) sdl = dlopen("libSDL2-2.0.0.dylib", RTLD_NOW | RTLD_NOLOAD);
#else
    void *sdl = dlopen("libSDL3.so.0", RTLD_NOW | RTLD_NOLOAD);
    if (!sdl) sdl = dlopen("libSDL2-2.0.so.0", RTLD_NOW | RTLD_NOLOAD);
    #endif
    ShowFn show = sdl ? (ShowFn)dlsym(sdl, "SDL_ShowSimpleMessageBox") : NULL;
    if (show) show(0x10, caption ? caption : "Longshot", text ? text : "", NULL);
    if (sdl) dlclose(sdl);   /* RTLD_NOLOAD still takes a reference; the already loaded SDL keeps its own. */
    return 1;
}

/* ---- waveOut on SDL's audio (host/hos_sdl.c): a callback takes the written blocks in order and marks them done ---- */
/* (the executable's: this file is in the Vulkan back end too, which plays no sound and has no hos_sdl.c) */
/* (macOS: the renderer's link leaves these three to the executable at load, -U in build-compile lib.rs; the executable
   exports them. Elsewhere a weak reference the executable's own definition fills) */
void *hos_sdl_audio_open(unsigned device, int freq, int channels, int s16, int frames, void (*pull)(void *user, uint8_t *out, int len), void *user)
    __attribute__((weak));
void hos_sdl_audio_close(void *audio) __attribute__((weak));
int hos_sdl_audio_alive(void *audio) __attribute__((weak));
static int wave_audio_ready(void) { return hos_sdl_audio_open && hos_sdl_audio_close && hos_sdl_audio_alive; }
static void *wave_audio_open(unsigned device, int freq, int channels, int s16, int frames,
                             void (*pull)(void *user, uint8_t *out, int len), void *user) {
    return hos_sdl_audio_open ? hos_sdl_audio_open(device, freq, channels, s16, frames, pull, user) : NULL;
}
static void wave_audio_close(void *audio) { if (hos_sdl_audio_close) hos_sdl_audio_close(audio); }
static int wave_audio_alive(void *audio) { return hos_sdl_audio_alive ? hos_sdl_audio_alive(audio) : 0; }
typedef struct {
    pthread_mutex_t mu;
    WAVEHDR *q[64];
    int head, count;
    DWORD pos;
    void *audio;
} WaveOut;
static void wave_pull(void *user, uint8_t *out, int len) {
    WaveOut *w = (WaveOut *)user;
    pthread_mutex_lock(&w->mu);
    while (len > 0 && w->count) {
        WAVEHDR *h = w->q[w->head];
        DWORD k = h->dwBufferLength - w->pos;
        if (k > (DWORD)len) k = (DWORD)len;
        memcpy(out, h->lpData + w->pos, k);
        out += k, len -= (int)k, w->pos += k;
        if (w->pos >= h->dwBufferLength) {
            __atomic_store_n(&h->dwFlags, (h->dwFlags & ~(DWORD)WHDR_INQUEUE) | WHDR_DONE, __ATOMIC_RELEASE);
            w->head = (w->head + 1) % 64, w->count--, w->pos = 0;
        }
    }
    pthread_mutex_unlock(&w->mu);
    if (len > 0) memset(out, 0, (size_t)len);   /* (behind: silence) */
}
MMRESULT waveOutOpen(HWAVEOUT *out, UINT device, const WAVEFORMATEX *f, DWORD_PTR cb, DWORD_PTR inst, DWORD flags) {
    (void)cb, (void)inst, (void)flags;
    /* (the same SDL as the window's and the controllers', beside the executable first: hos_sdl.c) */
    if (!wave_audio_ready() || !out || !f) return MMSYSERR_ERROR;
    WaveOut *w = (WaveOut *)calloc(1, sizeof *w);
    if (!w) return MMSYSERR_ERROR;
    if (pthread_mutex_init(&w->mu, NULL)) { free(w); return MMSYSERR_ERROR; }
    w->audio = wave_audio_open(device, (int)f->nSamplesPerSec, (int)f->nChannels, f->wBitsPerSample == 16, 0, wave_pull, w);
    if (!w->audio) {
        pthread_mutex_destroy(&w->mu);
        free(w);
        return MMSYSERR_ERROR;
    }
    *out = w;
    return MMSYSERR_NOERROR;
}
MMRESULT waveOutPrepareHeader(HWAVEOUT w, WAVEHDR *h, UINT size) { (void)w, (void)size; h->dwFlags |= WHDR_PREPARED; return 0; }
MMRESULT waveOutUnprepareHeader(HWAVEOUT w, WAVEHDR *h, UINT size) { (void)w, (void)size; h->dwFlags &= ~(DWORD)WHDR_PREPARED; return 0; }
MMRESULT waveOutWrite(HWAVEOUT hw, WAVEHDR *h, UINT size) {
    (void)size;
    WaveOut *w = (WaveOut *)hw;
    if (!wave_audio_alive(w->audio)) return MMSYSERR_NODRIVER;
    pthread_mutex_lock(&w->mu);
    if (w->count >= 60) {
        WAVEHDR *old = w->q[w->head];
        __atomic_store_n(&old->dwFlags, (old->dwFlags & ~(DWORD)WHDR_INQUEUE) | WHDR_DONE, __ATOMIC_RELEASE);
        w->head = (w->head + 1) % 64;
        w->count--;
        w->pos = 0;
    }
    h->dwFlags = (h->dwFlags & ~(DWORD)WHDR_DONE) | WHDR_INQUEUE;
    w->q[(w->head + w->count) % 64] = h;
    w->count++;
    pthread_mutex_unlock(&w->mu);
    return MMSYSERR_NOERROR;
}
MMRESULT waveOutReset(HWAVEOUT hw) {
    WaveOut *w = (WaveOut *)hw;
    pthread_mutex_lock(&w->mu);
    while (w->count) {
        w->q[w->head]->dwFlags = (w->q[w->head]->dwFlags & ~(DWORD)WHDR_INQUEUE) | WHDR_DONE;
        w->head = (w->head + 1) % 64, w->count--;
    }
    w->pos = 0;
    pthread_mutex_unlock(&w->mu);
    return 0;
}
MMRESULT waveOutClose(HWAVEOUT hw) {
    WaveOut *w = (WaveOut *)hw;
    if (!w) return MMSYSERR_ERROR;
    /* Closing synchronizes callbacks before their queue/userdata are destroyed. Holding mu would deadlock. */
    wave_audio_close(w->audio);
    waveOutReset(hw);
    pthread_mutex_destroy(&w->mu);
    free(w);
    return MMSYSERR_NOERROR;
}
