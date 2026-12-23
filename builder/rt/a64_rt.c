/* The lifted code's runtime: the function lookup, the indirect calls and jumps with their per-site caches, traps, the
   exclusive monitor, the counter, and the data every lifted store or replace site touches (the page marks, the GPU
   page bitmap, the replace sites' callee). It is part of the game module, beside the lifted code, so none of that is
   reached through an import (docs/dev/reference/builder.md, "The runtime and the game module"). The OS layer (host/) overrides the weak hooks: a64_svc, a64_on_trap,
   a64_call_miss, a64_lookup_host, a64_ijump_hook, a64_cntpct_host, a64_unimplemented.

   After a64-kit's rt/a64_rt.c (NotRexed, TOTKPort) with Hookshot's and Longshot's changes. Written into gen/rt/ by
   `longshot-builder dev lift`; the function table it searches is gen/table.c's. */
#include "a64.h"
#include <stdio.h>
#include <stdlib.h>
#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <time.h>
#endif

/* The weak defaults the OS layer overrides. In a game module (A64_GAME_MODULE) there are none: the module is linked
   with hidden symbols, so a default here would bind inside it; the runtime's own definitions are its imports */
#ifdef A64_GAME_MODULE
#define A64_HAS_DEFAULTS 0
#else
#define A64_HAS_DEFAULTS 1
#endif
#define A64_WEAK __attribute__((weak))

/* (gen/table.c: every function's entry, ascending, its code, and its read-only PtrHash O(1) index) */
extern const uint32_t a64_fn_count;
extern const uint32_t a64_fn_addr[];
extern const A64Fn a64_fn_ptr[];
extern const uint32_t a64_ph_bucket_shift;
extern const uint32_t a64_ph_num_slots;
extern const uint8_t a64_ph_pilots[];
extern const uint32_t a64_ph_addr[];
extern const A64Fn a64_ph_ptr[];

uint8_t a64_dirty[A64_DIRTY_BYTES];   /* (the marks, then their summary: a64.h A64_DIRTY_SUM) */
/* The pages the GPU can read, a bit each (A64_MARK_BITMAP): every marked store reads it, so it lives here, beside the
   lifted code. The host sets it (host/mark_bitmap.c hos_gpu_pages_set) */
uint8_t a64_gpu_pages[A64_DIRTY_PAGES / 8];

/* The replace sites' callee: a replaced call's hook stores the function the lifted code calls there before the site's
   callback (builder/crates/edits' site.rs), so the callback can call the game's function by what this build's code
   calls. A thread-local of the module's own: Windows cannot import thread-local data, so the runtime (the host, the
   game's Rust) reads and puts it back through these two, by the module's table. A handler chain keeps the site's own and puts it back before
   each handler, since a handler's own calls into the game reach other replace sites, which store theirs */
_Thread_local uint64_t hos_site_callee;
uint64_t a64_site_callee_get(void) { return hos_site_callee; }
void a64_site_callee_set(uint64_t callee) { hos_site_callee = callee; }

/* ---- the lookup: 16 KB L1d-resident direct-mapped fast path (2048 entries, 1 load) backed by read-only O(1)
   PtrHash (SEA 2025) on miss (eliminates both the old 2 MB L2-thrashing cache and O(log N) binary search). A slot is
   one 64-bit word (the address << 32 | the function as an offset from a64_lookup), written and read whole: a racing
   thread sees an old entry or a new one, never a mix. */
#define A64_PH_K1 0x9E3779B97F4A7C15ULL
#define A64_PH_C  0x517CC1B727220A95ULL
#define A64_L1_SLOTS 1024u
#define A64_NO_FN 0x7FFFFFFF   /* a slot's offset for an address with no function */
static _Thread_local uint64_t a64_l1_cache[A64_L1_SLOTS];

#if A64_HAS_DEFAULTS
A64_WEAK A64Fn a64_lookup_host(uint64_t addr) { (void)addr; return NULL; }
#endif

/* ---- far functions: the caches keep a function as a 32-bit offset from a64_lookup, which a host function more than
   2 GB away has not (the runtime's host calls, a64_lookup_host's, when the lifted code is a game module apart from the
   runtime's executable). Such a function gets one of these thunks, which lie in the module and tail-call it, and the
   caches keep the thunk. In one image every function is near: none is used. The first A64_FAR_MAX far functions get
   one; any more are called uncached. */
#define A64_FAR_MAX 512
static A64Fn far_target[A64_FAR_MAX];
static uint32_t far_count;
static volatile int far_lock;
#define FAR_DEF(x, y, z) \
    static void far_##x##y##z(A64CtxBiased *A64_NOESC c) { const A64Fn f = __atomic_load_n(&far_target[0##x##y##z], __ATOMIC_ACQUIRE); TAILCALL(f); }
#define FAR_DEF8(x, y) FAR_DEF(x, y, 0) FAR_DEF(x, y, 1) FAR_DEF(x, y, 2) FAR_DEF(x, y, 3) FAR_DEF(x, y, 4) FAR_DEF(x, y, 5) FAR_DEF(x, y, 6) FAR_DEF(x, y, 7)
#define FAR_DEF64(x) FAR_DEF8(x, 0) FAR_DEF8(x, 1) FAR_DEF8(x, 2) FAR_DEF8(x, 3) FAR_DEF8(x, 4) FAR_DEF8(x, 5) FAR_DEF8(x, 6) FAR_DEF8(x, 7)
FAR_DEF64(0) FAR_DEF64(1) FAR_DEF64(2) FAR_DEF64(3) FAR_DEF64(4) FAR_DEF64(5) FAR_DEF64(6) FAR_DEF64(7)
#define FAR_P(x, y, z) far_##x##y##z,
#define FAR_P8(x, y) FAR_P(x, y, 0) FAR_P(x, y, 1) FAR_P(x, y, 2) FAR_P(x, y, 3) FAR_P(x, y, 4) FAR_P(x, y, 5) FAR_P(x, y, 6) FAR_P(x, y, 7)
#define FAR_P64(x) FAR_P8(x, 0) FAR_P8(x, 1) FAR_P8(x, 2) FAR_P8(x, 3) FAR_P8(x, 4) FAR_P8(x, 5) FAR_P8(x, 6) FAR_P8(x, 7)
static const A64Fn far_thunk[A64_FAR_MAX] = {FAR_P64(0) FAR_P64(1) FAR_P64(2) FAR_P64(3) FAR_P64(4) FAR_P64(5) FAR_P64(6) FAR_P64(7)};

static int near_lookup(A64Fn f) {
#ifdef A64_TEST_ALL_FAR   /* (the lift's tests: every host function taken as far) */
    for (uint32_t i = 0; i < a64_fn_count; i++)
        if (a64_fn_ptr[i] == f) return 1;
    for (uint32_t i = 0; i < A64_FAR_MAX; i++)
        if (far_thunk[i] == f) return 1;
    return 0;
#endif
    const intptr_t delta = (intptr_t)f - (intptr_t)&a64_lookup;
    return delta == (int32_t)delta && (int32_t)delta != A64_NO_FN;
}

/* `f`, or its thunk when it is far (and a thunk is left) */
static A64Fn near_fn(A64Fn f) {
    if (near_lookup(f)) return f;
    while (__atomic_exchange_n(&far_lock, 1, __ATOMIC_ACQUIRE)) {}
    A64Fn t = NULL;
    const uint32_t n = far_count;
    for (uint32_t i = 0; i < n && !t; i++)
        if (far_target[i] == f) t = far_thunk[i];
    if (!t && n < A64_FAR_MAX) {
        __atomic_store_n(&far_target[n], f, __ATOMIC_RELEASE);
        far_count = n + 1;
        t = far_thunk[n];
    }
    __atomic_store_n(&far_lock, 0, __ATOMIC_RELEASE);
    return t ? t : f;
}

/* (tests/repo/tests/game_boundary.rs and the lift's tests: how many far functions have a thunk) */
uint32_t a64_far_count(void) { return __atomic_load_n(&far_count, __ATOMIC_RELAXED); }

static inline void a64_l1_store(uint64_t *slot, uint32_t a, A64Fn f) {
    const intptr_t delta = (intptr_t)f - (intptr_t)&a64_lookup;
    if (delta == (int32_t)delta && (int32_t)delta != A64_NO_FN)
        *slot = (uint64_t)a << 32 | (uint32_t)(int32_t)delta;
}

A64Fn a64_lookup(uint64_t addr) {
    if (__builtin_expect((addr >> 32) != 0 || !addr, 0)) return NULL;   /* (code lies below 4 GB) */
    const uint32_t a = (uint32_t)addr;
    uint64_t *l1 = &a64_l1_cache[((a >> 2) ^ (a >> 13)) & (A64_L1_SLOTS - 1u)];
    const uint64_t e = *l1;
    if (__builtin_expect((uint32_t)(e >> 32) == a, 1))
        return (int32_t)(uint32_t)e == A64_NO_FN ? NULL : (A64Fn)((intptr_t)&a64_lookup + (int32_t)(uint32_t)e);

    A64Fn f = NULL;
    const uint32_t nslots = a64_ph_num_slots;
    if (__builtin_expect(nslots != 0, 1)) {
        const uint64_t h = (uint64_t)a * A64_PH_K1;
        uint64_t b;
#if defined(__x86_64__) && defined(__BMI2__)
        __asm__("shrx %2, %1, %0" : "=r"(b) : "r"(h), "r"((uint64_t)a64_ph_bucket_shift));
#else
        b = h >> a64_ph_bucket_shift;
#endif
        const uint64_t p = (uint64_t)a64_ph_pilots[b];
        const uint64_t hx = h ^ (p * A64_PH_C);
        const uint32_t slot = (uint32_t)(((uint64_t)(uint32_t)hx * (uint64_t)nslots) >> 32);
        f = (a64_ph_addr[slot] == a) ? a64_ph_ptr[slot] : a64_lookup_host(addr);
    } else {
        uint32_t lo = 0, hi = a64_fn_count;
        while (lo < hi) {
            const uint32_t mid = (lo + hi) >> 1;
            if (a64_fn_addr[mid] < a) lo = mid + 1;
            else hi = mid;
        }
        f = lo < a64_fn_count && a64_fn_addr[lo] == a ? a64_fn_ptr[lo] : a64_lookup_host(addr);
    }
    if (f) f = near_fn(f);
    if (f) a64_l1_store(l1, a, f);
    else *l1 = (uint64_t)a << 32 | (uint32_t)A64_NO_FN;   /* (misses too) */
    return f;
}

/* ---- traps -------------------------------------------------------------------------------------------------- */
#if A64_HAS_DEFAULTS
A64_WEAK void a64_on_trap(Ctx *c, uint64_t pc, uint32_t insn, const char *why) {
    fprintf(stderr, "[a64] %s at %#llx (insn %08x), lr %#llx sp %#llx\n", why, (unsigned long long)pc, insn,
            (unsigned long long)c->x[30], (unsigned long long)c->x[31]);
    fflush(stderr);
    abort();
}
#endif

void a64_trap(Ctx *c, uint64_t pc, uint32_t insn) {
    c->pc = pc;
    c->halted = 1;
    a64_on_trap(c, pc, insn, insn ? "trap" : "branch to a non-function");
}

#if A64_HAS_DEFAULTS
A64_WEAK void a64_svc(Ctx *c, uint32_t imm) {
    char why[32];
    snprintf(why, sizeof why, "svc #%#x", imm);
    a64_on_trap(c, c->pc, 0xD4000001u | (imm << 5), why);
}
#endif

/* An import stub (gen/imports.c): the first call logged, 0 returned */
#if A64_HAS_DEFAULTS
A64_WEAK void a64_unimplemented(Ctx *c, const char *sym, int *seen) {
    if (!*seen) {
        *seen = 1;
        fprintf(stderr, "[a64] unimplemented import %s (lr %#llx)\n", sym, (unsigned long long)c->x[30]);
    }
    c->x[0] = 0;
}
#endif

/* ---- indirect calls and jumps ------------------------------------------------------------------------------- */
/* Addresses the OS layer made at run time (host calls) are not in the table: it claims them here, 1 if it ran it */
#if A64_HAS_DEFAULTS
A64_WEAK int a64_call_miss(Ctx *c, uint64_t target) { (void)c; (void)target; return 0; }
#endif
/* Every BR that is no jump table and misses its site's cache asks this first: a longjmp's BR to a setjmp return address
   must unwind the host's stack, not call that entry (host/hos_setjmp.c). Targets it takes are never cached */
#if A64_HAS_DEFAULTS
A64_WEAK void a64_ijump_hook(Ctx *c, uint64_t target) { (void)c; (void)target; }
#endif

static void no_function(Ctx *c, uint64_t target, const char *why) {
    if (a64_call_miss(c, target)) return;
    c->pc = target;
    c->halted = 1;
    a64_on_trap(c, target, 0, why);
}

void a64_icall(Ctx *c, uint64_t target) {
    A64Fn f = a64_lookup(target);
    if (f) a64_enter(f, c);
    else no_function(c, target, "indirect call to an address with no function");
}

void a64_ijump(Ctx *c, uint64_t target) {
    a64_ijump_hook(c, target);
    A64Fn f = a64_lookup(target);
    if (f) a64_enter(f, c);
    else no_function(c, target, "indirect jump to an address with no function");
}

/* A64_SITE_PROFILE=<file> (profiling runs, for the lifter's devirtualised calls): sites remember nothing, every BLR is
   counted as (call site, target), the site being the instruction before the return address in x30. Every ~5 s the
   file is rewritten, "site target calls" a line (hex, hex, decimal): scripts/devirt.py reads it. */
#define SITE_PROF_SLOTS (1u << 20)
static struct { uint64_t key, n; } *site_prof;   /* key = site << 32 | target, open addressing */
static int site_prof_on = -1;
static volatile long site_prof_writing;
static uint64_t site_prof_last;

static uint64_t prof_ms(void) {
#if defined(_WIN32)
    return GetTickCount64();
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000 + (uint64_t)ts.tv_nsec / 1000000;
#endif
}

static void site_prof_write(void) {
    if (__atomic_exchange_n(&site_prof_writing, 1, __ATOMIC_ACQUIRE)) return;
    const uint64_t now = prof_ms();
    if (now - site_prof_last >= 5000) {
        site_prof_last = now;
        FILE *f = fopen(getenv("A64_SITE_PROFILE"), "w");
        if (f) {
            for (uint32_t i = 0; i < SITE_PROF_SLOTS; i++) {
                const uint64_t k = __atomic_load_n(&site_prof[i].key, __ATOMIC_RELAXED);
                if (k) fprintf(f, "%x %x %llu\n", (uint32_t)(k >> 32), (uint32_t)k,
                               (unsigned long long)__atomic_load_n(&site_prof[i].n, __ATOMIC_RELAXED));
            }
            fclose(f);
        }
    }
    __atomic_store_n(&site_prof_writing, 0, __ATOMIC_RELEASE);
}

static void site_prof_count(uint64_t site, uint64_t target) {
    if (site >> 32 || target >> 32) return;
    const uint64_t key = site << 32 | target;
    uint32_t i = (uint32_t)((key * 0x9E3779B97F4A7C15ULL) >> 44);
    for (uint32_t probe = 0; probe < 64; probe++, i = (i + 1) & (SITE_PROF_SLOTS - 1)) {
        uint64_t k = __atomic_load_n(&site_prof[i].key, __ATOMIC_RELAXED);
        if (!k && __atomic_compare_exchange_n(&site_prof[i].key, &k, key, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) k = key;
        if (k == key) {
            if ((__atomic_add_fetch(&site_prof[i].n, 1, __ATOMIC_RELAXED) & 0xFFFF) == 0) site_prof_write();
            return;
        }
    }
}

static int site_profiling(void) {
    if (site_prof_on < 0) {
        int on = getenv("A64_SITE_PROFILE") != NULL;
        if (on) {
            site_prof = calloc(SITE_PROF_SLOTS, sizeof *site_prof);
            on = site_prof != NULL;
            site_prof_last = prof_ms();
        }
        site_prof_on = on;
    }
    return site_prof_on;
}

/* A site's first slot missed: its second, else looked up and kept in a free slot (only the first two targets: a site
   calling many would otherwise keep rewriting a line other threads read). `c` is the lifted caller's own argument, handed
   on as it is; what is no lifted function gets the context itself */
static void site_call(A64CtxBiased *c, uint64_t target, uint64_t *site, int call, const char *why) {
    if (site_prof_on && site_profiling()) {
        Ctx *const u = a64_ctx_unbias(c);
        if (call) {   /* (a BR's x30 is not its site) */
            site_prof_count(u->x[30] - 4, target);
            a64_icall(u, target);
        } else a64_ijump(u, target);
        return;
    }
    const uint64_t e = __atomic_load_n(&site[1], __ATOMIC_RELAXED);
    if (e >> 32 == target && e) {
        ((A64Fn)((intptr_t)&a64_lookup + (int32_t)(uint32_t)e))(c);
        return;
    }
    A64Fn f = a64_lookup(target);
    if (!f) {
        no_function(a64_ctx_unbias(c), target, why);
        return;
    }
    const intptr_t delta = (intptr_t)f - (intptr_t)&a64_lookup;
    if (delta == (int32_t)delta) {
        const uint64_t entry = target << 32 | (uint32_t)(int32_t)delta;
        if (!__atomic_load_n(&site[0], __ATOMIC_RELAXED)) __atomic_store_n(&site[0], entry, __ATOMIC_RELAXED);
        else if (!e) __atomic_store_n(&site[1], entry, __ATOMIC_RELAXED);
    }
    f(c);
}

void a64_icall_site(A64CtxBiased *c, uint64_t target, uint64_t *site) {
    site_call(c, target, site, 1, "indirect call to an address with no function");
}

void a64_ijump_site(A64CtxBiased *c, uint64_t target, uint64_t *site) {
    a64_ijump_hook(a64_ctx_unbias(c), target);
    site_call(c, target, site, 0, "indirect jump to an address with no function");
}

/* ---- the exclusive monitor: LDXR remembers (address, size, value); STXR succeeds only if the address and size match
   and memory still holds that value, by compare-and-swap, so a lock one host thread holds is every thread's. A
   successful store marks its pages after it (a mark set first could be cleared and read with the old bytes). */
static uint64_t load_n(uint64_t a, uint32_t size) {
    switch (size) {
    case 1: return __atomic_load_n((uint8_t *)A64_PTR(a), __ATOMIC_SEQ_CST);
    case 2: return __atomic_load_n((uint16_t *)A64_PTR(a), __ATOMIC_SEQ_CST);
    case 4: return __atomic_load_n((uint32_t *)A64_PTR(a), __ATOMIC_SEQ_CST);
    default: return __atomic_load_n((uint64_t *)A64_PTR(a), __ATOMIC_SEQ_CST);
    }
}

static int cas_n(uint64_t a, uint32_t size, uint64_t expect, uint64_t value) {
    int ok;
    switch (size) {
    case 1: { uint8_t e = (uint8_t)expect; ok = __atomic_compare_exchange_n((uint8_t *)A64_PTR(a), &e, (uint8_t)value, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); break; }
    case 2: { uint16_t e = (uint16_t)expect; ok = __atomic_compare_exchange_n((uint16_t *)A64_PTR(a), &e, (uint16_t)value, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); break; }
    case 4: { uint32_t e = (uint32_t)expect; ok = __atomic_compare_exchange_n((uint32_t *)A64_PTR(a), &e, (uint32_t)value, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); break; }
    default: { uint64_t e = expect; ok = __atomic_compare_exchange_n((uint64_t *)A64_PTR(a), &e, value, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST); break; }
    }
    if (ok) A64_MARK(a, size);
    return ok;
}

uint64_t recomp_ldxr(GuestContext *c, uint64_t addr, uint32_t size) {
    const uint64_t v = load_n(addr, size);
    c->excl_addr = addr; c->excl_size = size; c->excl_lo = v; c->excl_valid = 1;
    return v;
}

uint32_t recomp_stxr(GuestContext *c, uint64_t addr, uint32_t size, uint64_t value) {
    const int ok = c->excl_valid && c->excl_addr == addr && c->excl_size == size && cas_n(addr, size, c->excl_lo, value);
    c->excl_valid = 0;
    return ok ? 0 : 1;
}

void recomp_ldxp(GuestContext *c, uint64_t addr, uint32_t size, uint64_t *lo, uint64_t *hi) {
    if (size == 4) {
        const uint64_t v = load_n(addr, 8);
        *lo = (uint32_t)v; *hi = v >> 32;
    } else {   /* (two loads: the pair is not read atomically; the STXP that follows is atomic) */
        *lo = load_n(addr, 8); *hi = load_n(addr + 8, 8);
    }
    c->excl_addr = addr; c->excl_size = 2 * size; c->excl_lo = *lo; c->excl_hi = *hi; c->excl_valid = 1;
}

uint32_t recomp_stxp(GuestContext *c, uint64_t addr, uint32_t size, uint64_t lo, uint64_t hi) {
    int ok = c->excl_valid && c->excl_addr == addr && c->excl_size == 2 * size;
    if (ok && size == 4) {
        ok = cas_n(addr, 8, (c->excl_lo & 0xFFFFFFFFu) | (c->excl_hi << 32), (lo & 0xFFFFFFFFu) | (hi << 32));
    } else if (ok) {
        unsigned __int128 e = ((unsigned __int128)c->excl_hi << 64) | c->excl_lo;
        const unsigned __int128 v = ((unsigned __int128)hi << 64) | lo;
        ok = __atomic_compare_exchange_n((unsigned __int128 *)A64_PTR(addr), &e, v, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
        if (ok) A64_MARK(addr, 16);
    }
    c->excl_valid = 0;
    return ok ? 0 : 1;
}

void recomp_clrex(GuestContext *c) { c->excl_valid = 0; }

/* ---- CNTPCT_EL0: the 31.25 MHz counter ------------------------------------------------------------------------ */
#if A64_HAS_DEFAULTS
A64_WEAK uint64_t a64_cntpct_host(void) {
#if defined(_WIN32)
    static LARGE_INTEGER base;
    static uint64_t mult;
    LARGE_INTEGER now;
    if (!__atomic_load_n(&mult, __ATOMIC_ACQUIRE)) {
        LARGE_INTEGER f, b;
        QueryPerformanceFrequency(&f);
        QueryPerformanceCounter(&b);
        base = b;
        __atomic_store_n(&mult, (31250000ULL << 32) / (uint64_t)f.QuadPart, __ATOMIC_RELEASE);
    }
    QueryPerformanceCounter(&now);
    const uint64_t d = (uint64_t)(now.QuadPart - base.QuadPart);
    return (uint64_t)(((unsigned __int128)d * mult) >> 32);
#else
    static uint64_t base;
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    const uint64_t ns = (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
    if (!base) base = ns;
    return (ns - base) / 32;
#endif
}
#endif

uint64_t recomp_cntpct(GuestContext *c) { (void)c; return a64_cntpct_host(); }
