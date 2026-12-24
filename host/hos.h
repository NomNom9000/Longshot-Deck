/* Horizon OS layer (HLE of the Nintendo SDK at the nn:: boundary) for lifted games (after a64-kit's hos/: host/PROVENANCE.md).

   An import or SDK function the game calls is a C function `void imp_<mangled name>(Ctx *c)` (HLE(...) below):
   arguments in c->x[0..7], the result in c->x[0]. A symbol with such a definition is hooked both where the game
   imports it and at the sdk's own definition, so lifted SDK code reaching it lands here too (nx_image.py).
   Everything without a definition gets a generated stub that logs its first call and returns 0.

   Guest address map (mkw-recomp: the 64-bit window of a 39-bit process, reserved whole and committed as used):
     0x01000000 - 0x07000000      system region: our own guest objects (main stack, TLS blocks, thread regions)
     0x80000000 - image end       rtld, main, subsdk*, sdk, then a mod's modules (hos_image_base). svcQueryMemory reports each module's segments
     0x1000000000 - ...           heap (SetMemoryHeapSize), up from 64 GB
     ... - 0x8000000000           address regions (AllocateAddressRegion), down from 512 GB */
#ifndef HOS_H
#define HOS_H
#include "a64.h"
#include <stdarg.h>
#include <stddef.h>
#include <string.h>

/* HOS_HLE_STATS=1 (off by default): each HLE function counts its calls, and hos_hostcall.c logs every 5 s how often each
   ran. Off, a call costs a test of the switch and a branch more: the counted arm is a tail call, so the function saves
   no registers for it and the body stays inlined in the other. */
typedef struct HleCount { const char *name; volatile long calls, listed; long before; struct HleCount *next; } HleCount;
extern int hos_hle_stats;
void hos_hle_counted(HleCount *h, void (*fn)(Ctx *c), Ctx *c);
#define HLE(sym) \
    static void hle_##sym(Ctx *c __attribute__((unused))); \
    void imp_##sym(Ctx *c) { \
        static HleCount h = {.name = #sym}; \
        if (hos_hle_stats) hos_hle_counted(&h, hle_##sym, c); \
        else hle_##sym(c); \
    } \
    static void hle_##sym(Ctx *c __attribute__((unused)))
/* HOS_GAME_VERSION: the game update the address hooks below are for, from the build (build.py reads the main
   module's build id). An update moves the game's functions, so a hook compiles the address of the version it is
   for and the other version's hooks are left out (ENTRY_HOOKs: the address is not in the lift; SPLICE_AFTERs:
   skipped with a note). */
#ifndef HOS_GAME_VERSION
#define HOS_GAME_VERSION 100
#endif
/* ENTRY_HOOK(0x0xxxxxxx) { ... }: runs at the entry of the lifted guest function at that address (8 hex digits),
   with its arguments in c; return 1 when it handled the call (the function then returns at once, x0 is the result),
   0 to run the function as usual. (mkw-recomp's build.py spliced these in; Longshot's lift does not, so one defined here
   would never run. ENTRY_HOOK_SYM below is spliced.) */
#define ENTRY_HOOK(addr) int entry_##addr(Ctx *c)
/* ENTRY_HOOK_SYM(sym) { ... }: the same at the entry of the SDK's definition of the symbol (found in the image's symbol table),
   spliced in by the lift (builder/crates/edits/src/entry_hooks.rs; a new one lifts again) */
#define ENTRY_HOOK_SYM(sym) int entry_sym_##sym(Ctx *c)
/* ENTRY_HOOK_SYM_FROM(sym, min) { ... }: the same, called only when x2 (the size argument) is min or more: the spliced line
   tests it, so smaller calls stay in the lifted code without a call (the hook declines them too) */
#define ENTRY_HOOK_SYM_FROM(sym, min) int entry_sym_##sym(Ctx *c)
/* SPLICE_AFTER(0x0xxxxxxx, "text") { ... }: runs inside the lifted guest function at that address, right after the
   first line of its lifted C that contains the text (a game patch in the middle of a function: c holds the guest
   registers there). build.py splices the call in and stops the build if the text is not found. One per function. */
#define SPLICE_AFTER(addr, anchor) void splice_##addr(Ctx *c)
/* SPLICE_AFTER_EACH(0x0xxxxxxx, "text") { ... }: the same after every line of that function with the text */
#define SPLICE_AFTER_EACH(addr, anchor) void splice_##addr(Ctx *c)
#define ARG(n) (c->x[n])
#define RET(v) (c->x[0] = (uint64_t)(v))
#define GP(a) ((void *)A64_PTR(a))           /* host pointer of a guest address */
#define G64(a) (*(uint64_t *)GP(a))
#define G32(a) (*(uint32_t *)GP(a))

#define HOS_SYSTEM_BASE 0x01000000ULL
#define HOS_SYSTEM_END 0x07000000ULL
#define HOS_HEAP_BASE 0x1000000000ULL
#define HOS_GUEST_SPACE (1ULL << 39)
/* The game module (host/game_module.c): its table read once, first thing in main, and the image's constants copied
   from it (gen/image.c's, the lift's), so nothing of the runtime names a symbol of the module */
#define HOS_STR_(x) #x
#define HOS_STR(x) HOS_STR_(x)
#define HOS_BUILD_ID_MAX 72
int hos_game_module_load(char *why, size_t n);       /* 1, else 0 and why */
int hos_game_module_apart(void);                     /* the module was loaded from a file, not linked in */
const char *hos_game_module_path(void);              /* that file's path (UTF-8), else NULL */
void hos_game_icall(Ctx *c, uint64_t target);        /* the module's a64_icall: a call through a register */
/* (these name the module's own types: declared with the lift runtime's a64.h, which has them. A test harness's
   stand-in a64.h, Ctx and A64_PTR alone (host/tests/fs/save_commit.cpp), leaves them out) */
#ifdef A64_MODULE_ABI
/* x19 to x28 and v8 to v15: a lifted function leaves anything in their places in the context, as its lifted caller has
   them in variables of its own (builder/crates/llvm/src/sync.rs `own`). The lifted code a host caller goes back to reads
   them from the context, so the host keeps them over such a call */
typedef struct { uint64_t x[10], v[8][2]; } HosOwn;
static inline HosOwn hos_own(const Ctx *c) {
    HosOwn o;
    memcpy(o.x, &c->x[19], sizeof o.x);
    memcpy(o.v, c->vreg[8], sizeof o.v);
    return o;
}
static inline void hos_own_back(Ctx *c, const HosOwn *o) {
    memcpy(&c->x[19], o->x, sizeof o->x);
    memcpy(c->vreg[8], o->v, sizeof o->v);
}
const char *hos_game_module_check(const A64Module *m);   /* why a table cannot be used, or NULL */
const A64Image *hos_game_image(void);                /* the image's boot constants */
A64Fn hos_game_lookup(uint64_t addr);                /* the module's a64_lookup: the function at a guest address */
#endif
extern uint64_t hos_image_base, hos_image_end;       /* (the image's span) */
/* (each module's segments, gen/image.c's, copied at load: svcQueryMemory. count 0: the whole image is one region) */
extern int hos_region_count;
extern const uint64_t *hos_region_addr, *hos_region_size;
extern const unsigned char *hos_region_perm;
extern uint64_t hos_program_id;                      /* (main.npdm's) */
extern char hos_main_build_id[HOS_BUILD_ID_MAX];     /* (main's NSO build id, hex) */
/* (oot-recomp) MKW's own hooks at fixed guest addresses (its frame pacer in nvn_native.c / nn_vi.c, its idle loop in
   hos_thread.c) run only when the lifted main is Mario Kart World's: any other game has other code there */
int hos_game_is_mkw(void);
#define HOS_GAME_TITLE "Longshot"
uint64_t hos_used_memory(uint64_t base);   /* (hos_mem.c) base + heap + the game's mapped pages: the used memory it is told */
int hos_commit(uint64_t addr, uint64_t size);          /* (mkw_glue.c) guest pages made usable by host APIs: 1, or 0 if refused */
/* (mkw_glue.c) host memory the game cannot go on without: never NULL (but for 0 bytes). At the commit limit a failed
   allocation is tried again for up to 5 s, as a guest commit is; then the out-of-memory line and notice, and the game stops.
   what names it in the log. hos_out_of_memory: that line and notice, once a run (wait: shown here, or waited for, before the
   caller stops the game) */
void *hos_xmalloc(size_t size, const char *what);
void *hos_xcalloc(size_t count, size_t size, const char *what);
void *hos_xrealloc(void *old, size_t size, const char *what);
void hos_out_of_memory(int wait);
/* (mkw_glue.c) the end of hos_alloc_failed's wait: the line, the notice and the stop (n 0: the size not known, as for
   the renderer's C++ allocations, MkwVkHost out_of_memory). Does not return */
void hos_alloc_gave_up(size_t n, const char *what);
int hos_mem_region(uint64_t addr, uint64_t size);      /* (hos_mem.c) the control bridge: 0 if not wholly in mapped guest memory */
#if defined(__APPLE__)
/* Canonical host backing ownership (host/posix/darwin_guest_mem.c). Import
   ranges are full outward-rounded backing, held through active AND retired
   GPU memory lifetime. Every successful pin, duplicates included, is balanced. */
int hos_posix_guest_import_pin(uint64_t lo, uint64_t hi);
void hos_posix_guest_import_unpin(uint64_t lo, uint64_t hi);
uint64_t hos_posix_guest_backing_generation(uint64_t lo, uint64_t hi);
int hos_posix_guest_discard(void *p, size_t n);
void hos_posix_guest_watch_mark(void);
#endif
#if defined(A64_WRITE_TRACK) && defined(A64_GAME_MODULE) && !defined(__EMSCRIPTEN__)
/* (host C inside the game module, host/nn_libc.c's hooks with RX_GAME_MODULE=1: the module's own page marks set
   inline, as hos_mem.c's hos_mark_written sets them, not one import's call away) */
static inline void hos_mark_written_here(const void *p, size_t n) {
    const uintptr_t a = (uintptr_t)p - (uintptr_t)A64_MEM;
    if (!n || (uintptr_t)p < (uintptr_t)A64_MEM || a >= HOS_GUEST_SPACE) return;
    uintptr_t q = a >> 12, last = (a + n - 1) >> 12;
    if (last >= A64_DIRTY_PAGES) last = A64_DIRTY_PAGES - 1;
    /* (group by group, each group of the range from its first page's to its last's: the marks of the pages its window
       holds, up to the next group's first page, then its summary byte, rt/a64.h A64_DIRTY_SUM, before any later page's
       mark. A walk that takes the byte then sees no mark of this range that the window does not read: host/rx_backend.c
       collect_sum. A range that ends on a group's first page sets that group's byte too, as A64_MARK does) */
    for (uintptr_t g = q >> A64_DIRTY_SUM_SHIFT; g <= last >> A64_DIRTY_SUM_SHIFT && g < A64_DIRTY_SUMS; g++) {
        const uintptr_t next = (g + 1) << A64_DIRTY_SUM_SHIFT, end = next < last ? next : last;
        for (; q <= end; q++) __atomic_store_n(&A64_DIRTY[q], 1, __ATOMIC_RELEASE);
        __atomic_store_n(&A64_DIRTY[A64_DIRTY_PAGES + g], 1, __ATOMIC_RELEASE);
    }
}
#define HOS_WRITTEN(p, n) hos_mark_written_here((p), (n))
#elif defined(A64_WRITE_TRACK) && !defined(__EMSCRIPTEN__)
void hos_mark_written(const void *p, size_t n);   /* (hos_mem.c: guest memory written by host code, native soft watch) */
#define HOS_WRITTEN(p, n) hos_mark_written((p), (n))
#elif defined(A64_WRITE_TRACK)
void web_mark_written(const void *p, size_t n);   /* (hos/web/win32.c: guest memory written by host code) */
#define HOS_WRITTEN(p, n) web_mark_written((p), (n))
#else
#define HOS_WRITTEN(p, n) ((void)0)
#endif
#ifdef A64_MEM_ZERO
extern uint64_t hos_space_end;   /* web: the guest window ends where the host's own data starts (hos_main.c) */
#define HOS_SPACE_END hos_space_end
#else
#define HOS_SPACE_END 0x8000000000ULL
#endif
/* (longshot) host pointer of the n guest bytes at a, NULL unless all of them lie in the guest window. For addresses
   and sizes host code takes from guest memory or arguments before it reads or writes there: GP alone wraps around
   to any host address. */
static inline void *hos_guest_range(uint64_t a, uint64_t n) {
    return a < (uint64_t)HOS_SPACE_END && n <= (uint64_t)HOS_SPACE_END - a ? GP(a) : (void *)0;
}
/* (longshot) Before a write of more than a page: its pages marked now as well. The mark after it comes late, a file's read or a
   decompression milliseconds after its first bytes, and until then the renderer's write-back of an evicted texture took the
   memory for its own (gpu/vk/vk_memory.cpp memory_publish). Never instead of HOS_WRITTEN after the write: a capture may take
   this mark with the old bytes. host/tests/memory/guest_writes.cpp asks for it before every write that can be that long */
static inline void hos_writing(const void *p, size_t n) {
#if !defined(__EMSCRIPTEN__)
    (void)p;   /* (unused where HOS_WRITTEN is nothing) */
    if (n <= 4096) return;
    HOS_WRITTEN(p, n);
    __atomic_thread_fence(__ATOMIC_RELEASE);   /* (no byte of the write seen before its mark) */
#else
    (void)p, (void)n;
#endif
}
/* (longshot) Host code's bulk writes of guest memory: n bytes at guest address a filled with a value, or copied from
   host memory. The write, then the mark of its pages (HOS_WRITTEN), in that order: the renderer's capture takes a mark
   and then copies the page, so a mark set before the bytes could be taken with the old bytes, and nothing would say
   the page changed again. Any thread may call them at any time: the mark is a lock-free store, as the lifted code's
   own after each of its stores, and one made while a capture is being taken stays set for the next capture. Why they
   exist: memory the renderer had imported was zeroed at a free with no mark, and the renderer's copies of it (mirror,
   capture, write-back shadow) kept the old bytes. host/tests/memory/guest_writes.cpp stops a new memset or memcpy into
   guest memory that is neither one of these nor followed by a mark, unless it is on its list with the reason.
   The caller has checked the range (hos_guest_range). */
static inline void hos_guest_fill(uint64_t a, int value, uint64_t n) {
    void *const p = GP(a);
    hos_writing(p, (size_t)n);
    memset(p, value, (size_t)n);
    HOS_WRITTEN(p, (size_t)n);
}
static inline void hos_guest_copy(uint64_t a, const void *src, uint64_t n) {
    void *const p = GP(a);
    hos_writing(p, (size_t)n);
    memcpy(p, src, (size_t)n);
    HOS_WRITTEN(p, (size_t)n);
}
#define HOS_TICK_HZ 31250000ULL   /* (mkw-recomp: the Switch 2 counter; the SDK checks it at init) */

/* ---- logging: HOS_TRACE=1 logs every HLE call that uses HOS_TRACE_CALL. hos_log is info; hos_log_at gives a line another level,
   written after the thread's tag ("[hos host] [trace] vk: ..."), for the launcher's log to show or leave out (docs/dev/developing.md, "Read the log") */
enum { HOS_LOG_ERROR, HOS_LOG_WARN, HOS_LOG_INFO, HOS_LOG_DEBUG, HOS_LOG_TRACE };
extern int hos_trace;
void hos_log(const char *fmt, ...);
void hos_log_at(int level, const char *fmt, ...);
void hos_log_flush(void);
/* (prepare best-effort stderr for report_crash before installing the crash filter) */
void hos_log_crash_init(void);
/* (if begin grants priority to this report, end drains the queue on the same deadline) */
int hos_log_crash_begin(void);
void hos_log_crash_end(void);
void hos_log_crash_printf(const char *fmt, ...);
/* (the last flush: the queue takes no line after it; Linux's ExitProcess, host/posix) */
void hos_log_close(void);
/* (longshot) the slow-frame recorder (host/slow_frames.c, HOS_SLOW_FRAMES): its path (NULL: off), the sampler's interval, a
   present (rx_nvn_present), a sample and a sweep's end (the all-thread samplers) */
const char *hos_slow_frames_path(void);
int hos_slow_frames_every_ms(void);
void hos_slow_frame_present(void);
void hos_slow_sample(int64_t sweep_ns, const char *text);
void hos_slow_sweep_done(void);
/* (longshot) an A/B within one run (host/hos_ab.c, HOS_AB=<switch>=<value>[,<seconds>[,<warm-up seconds>]]): the side now,
   -1 when no A/B runs or in its warm-up, else 0 (the switch's normal value) or 1 (the A/B's value): one relaxed load, cheap
   enough for a per-call path. A switch's reader takes the A/B as v = hos_ab_value(<its name, a literal>, v_normal): v_normal
   unless the A/B names that switch and side 1 runs. Both sides pay the same for the call (a load, then a look at a small
   table of the names seen, by address), so the measured difference is the switch's. hos_ab_frame: the side of a frame from
   from_ns to to_ns (hos_now_ns), + 2 in a transition (a flip in the frame, or less than 0.3 s before its end), -1 outside */
extern int hos_ab_side_now;
static inline int hos_ab_side(void) { return __atomic_load_n(&hos_ab_side_now, __ATOMIC_RELAXED); }
int hos_ab_value_at(const char *name, int normal, int side);
static inline int hos_ab_value(const char *name, int normal) {
    const int side = hos_ab_side();
    return side < 0 ? normal : hos_ab_value_at(name, normal, side);
}
int hos_ab_frame(int64_t from_ns, int64_t to_ns);
int hos_ab_names(const char *name, int *value);   /* (this run's A/B, its plan taken, names the switch; *value: its value) */
void hos_ab_start(void);     /* (hos_main.c, before the game's threads) */
void hos_ab_present(void);   /* (rx_nvn_present: the host's per-side sums) */
void hos_ab_end(void);       /* (hos_close_finish: their line in the log) */
/* (longshot) the profiling mode (host/profiling.c, HOS_PROFILE=1): its folder (NULL: off), its switches set (over
   none the environment set), its threads started (hos_prof_start), a timed event into its events.txt, and a sampler's line written
   (packed with HOS_SAMPLE_PACKED) */
const char *hos_profiling_dir(void);
void hos_profiling_env(void);
void hos_profiling_start(void);
void hos_profiling_event(const char *fmt, ...);
void hos_sample_write(void *file, const char *line);   /* (a FILE *: hos.h reads no stdio.h) */
#define HOS_TRACE_CALL(name) do { if (hos_trace) hos_log_at(HOS_LOG_TRACE, "%s(%#llx, %#llx, %#llx, %#llx) lr %#llx", name, \
    (unsigned long long)c->x[0], (unsigned long long)c->x[1], (unsigned long long)c->x[2], \
    (unsigned long long)c->x[3], (unsigned long long)c->x[30]); } while (0)
void hos_fatal(Ctx *c, const char *fmt, ...);

/* ---- guest memory (hos_mem.c) */
uint64_t hos_sys_alloc(uint64_t size, uint64_t align);     /* zeroed, from the system region, never freed; 0 full */
uint64_t hos_sys_xalloc(uint64_t size, uint64_t align);    /* hos_sys_alloc's, or the run ends (the region full) */
uint64_t hos_region_alloc(uint64_t size, uint64_t align);  /* address space above the heap */
void hos_region_free(uint64_t addr);
void hos_pages_mark_given_back(uint64_t a, uint64_t n, int back);   /* (longshot, hos_mem.c) the game gave the pages back (1), mapped them (0) */
int hos_pages_given_back(uint64_t a, uint64_t n);   /* (hos_mem.c) 1: a page of [a, a + n) given back and not mapped again */
int hos_regions(uint64_t (*out)[2], int cap);   /* the regions: {start, end}, at most cap; how many */
void hos_mem_init(uint64_t image_end);
void hos_mem_fit_rt_pool(uint64_t pool);
uint64_t hos_rt_pool_planned(uint64_t game);
int hos_output_page_change_begin(uint64_t addr, uint64_t size);
void hos_output_page_change_end(void);
void hos_output_boot_region(uint64_t *addr, uint64_t *size);
extern uint64_t hos_heap_size, hos_heap_used, hos_total_memory, hos_program_size;

/* ---- threads (hos_thread.c) */
typedef struct HosThread HosThread;
HosThread *hos_self(void);
Ctx *hos_ctx(void);
/* hos_setjmp.c: the setjmp slots of a context that ends (a thread destroyed, a fiber finalized or set up again) let go */
void hos_setjmp_forget(const Ctx *c);
uint64_t hos_thread_guest(HosThread *t);                   /* its nn::os::ThreadType in guest memory */
uint64_t hos_thread_id(HosThread *t);
HosThread *hos_thread_of(uint64_t guest_thread_type);      /* NULL if unknown */
HosThread *hos_thread_create(uint64_t guest_tt, uint64_t entry, uint64_t arg, uint64_t stack, uint64_t stack_size,
                             int priority, int core);
void hos_thread_start(HosThread *t);
void hos_thread_join(HosThread *t);
void hos_thread_destroy(HosThread *t);
void hos_thread_set_name(HosThread *t, const char *name);
void hos_thread_pin(void *h, const char *name);   /* HOS_PIN: host CPU affinity by thread name */
int hos_game_cores(void);   /* totk_cores.c: HOS_GAME_CORES, or 0 */
const char *hos_thread_name(HosThread *t);
void hos_thread_name_copy(HosThread *t, char *out, size_t cap);
int hos_thread_name_live(const HosThread *t, char *out, size_t cap);   /* (longshot: t any value; 1 and its name when it is a live thread) */
int hos_thread_serial(const HosThread *t);   /* one of the frame's serial threads (game thread, Presentation Thread) */
int64_t hos_spin_ns(void);   /* the calling thread's spin before a wait sleeps, ns (HOS_SPIN_US, HOS_SPIN_OTHER_US) */
void hos_thread_affinity(HosThread *t, int ideal, uint64_t mask);
uint64_t hos_thread_mask(HosThread *t);
int hos_thread_priority(HosThread *t, int set, int value);
int hos_thread_core(HosThread *t);
int hos_cores(void);
/* a guest nn::os mutex (its guest address) locked and unlocked by host code as the game's LockMutex and UnlockMutex do
   (nn_os_sync.c; recursive for the calling guest thread; lr the guest return address, for HOS_MUTEX_WATCH): the lock
   answers 1 when its first attempt found the mutex owned by another thread */
int hos_guest_mutex_lock(uint64_t guest, uint64_t lr);
void hos_guest_mutex_unlock(uint64_t guest, uint64_t lr);
/* virtual cores (hos_thread.c, HOS_VCORES=1): a guest thread gives its core up for a block (hos_vcore_away: 1 if it
   held one, or ran without one since an escape) and takes one again after it (hos_vcore_back); checkpoints hand it to a
   better waiter that asked */
int hos_vcores_on(void);
int hos_vcore_away(void);
void hos_vcore_back(void);
int hos_vcore_held(void);   /* 1 unless the calling guest thread gave its core up (host/game_call.c game_call) */
int hos_vcore_kicked(void);   /* 1 while another thread asks the calling one for its core (game_call keeps the ask) */
int hos_vcore_has_waiter(void);   /* 1 while the calling thread holds a core and another waits for one (a wait's spin ends) */
void hos_vcore_checkpoint(void);
/* HOS_CHAIN=<path> (hos_chain.c, diagnostic): blocks, wake-ups, sleeps and presents of the guest threads for
   scripts/perf.py chain's critical path. kind: a wait that blocks begins / ends, a signal that can end one, a sleep begins /
   ends, a present. lr 0: the current guest context's. */
enum { HOS_CHAIN_WAIT = 1, HOS_CHAIN_WOKE, HOS_CHAIN_SIGNAL, HOS_CHAIN_SLEEP, HOS_CHAIN_AWAKE, HOS_CHAIN_PRESENT };
extern volatile int hos_chain_on;
void hos_chain_note(int kind, uint64_t key, uint64_t lr);
#define HOS_CHAIN(kind, key) do { if (__builtin_expect(hos_chain_on, 0)) hos_chain_note((kind), (key), 0); } while (0)
int hos_vcore_yield(void);   /* 0: the calling thread held no virtual core to offer */
int hos_cv_sleep(void *cv, void *srw_lock, unsigned ms);   /* SleepConditionVariableSRW (exclusive) for guest threads */
void hos_thread_boost(int level);
void hos_thread_stack(HosThread *t, uint64_t *addr, uint64_t *size);
void hos_ctx_stack(Ctx *c, uint64_t *addr, uint64_t *size);   /* the guest stack c runs on (an nn::os fiber's own) */
uint64_t *hos_tls_slots(HosThread *t);                     /* nn::os TLS slot values */
#define HOS_TLS_SLOTS 32
Ctx *hos_boot_main_thread(uint64_t stack_size);           /* the calling host thread becomes the guest main thread */
/* the kernel side: Horizon handles and blocking for hos_svc.c's arbitration */
uint32_t hos_thread_handle(HosThread *t);
HosThread *hos_thread_by_handle(uint32_t h);
int hos_thread_prio(HosThread *t);
void hos_thread_wait(HosThread *t, int64_t timeout_ns, int *timed_out);   /* < 0: forever */
void hos_thread_wake(HosThread *t);

/* ---- for host-side devices: game files by guest path (nn_fs.c), guest events (nn_os_sync.c) */
int hos_fs_host_path(const char *guest, char *out, size_t cap);
void hos_event_signal(uint64_t guest_event);

/* ---- videos (movie_mf.c): a video file read as compressed samples or as decoded NV12 frames */
typedef struct MovieReader MovieReader;
MovieReader *movie_reader_open(const char *host_path, int decoded, int *width, int *height, int64_t *duration_us);
/* compressed: the next sample into dst; its size, 0 at the end, -1 on an error or if it does not fit */
int movie_reader_sample(MovieReader *r, void *dst, int cap, int64_t *time_us);
/* decoded: the next frame as NV12 (width x height luma rows of `width` bytes, then the interleaved chroma rows);
   1, or 0 at the end */
int movie_reader_frame(MovieReader *r, uint8_t *dst, int64_t *time_us);
void movie_reader_close(MovieReader *r);
uint32_t movie_reader_codec(MovieReader *r);   /* the stream's FourCC: 'VP90', 'VP80', 'H264', ... */

/* ---- (longshot) for the game side (game/crates/host-sys) where the host had no function of its own */
double hos_input_movie_clock(void);   /* (input_movie.c) the game clock in 60ths while a recording runs, else -1 */
int hos_mouse_left_held(void);        /* (display.c) the left mouse button held now */
void hos_note_slept(int64_t ns);      /* (hos_thread.c) a guest sleep the host did not make, for the FPS counter's Breakdown */
/* (hos_thread.c) a wait on a 32-bit word of host memory (the job barriers' slots, game/crates/game-core's fixes::barrier; a guest
   word's is game_host.h's hos_guest_wait32): 1 when this system has one (WaitOnAddress); until the word is not expected, a
   wake or ms; and every waiter on a word woken */
int hos_wait_bound(void);
void hos_wait_on(volatile uint32_t *word, uint32_t expected, uint32_t ms);
void hos_wake_all(volatile uint32_t *word);

/* ---- time */
uint64_t hos_ticks(void);
void hos_sleep_ns(int64_t ns);
void hos_sleep_thread_cleanup(void);   /* (close this thread's high-resolution sleep timer, if it made one) */
int64_t hos_now_ns(void);
#endif
