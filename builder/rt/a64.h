/* The guest model every lifted function and the host share: the CPU context, guest memory, the page marks, and the
   runtime's entry points (a64_rt.c). Written into gen/rt/ by `longshot-builder dev lift`
   (docs/dev/reference/builder.md, "The gen/ folder"), with a64_config.h beside it: the choices the lift made (polls,
   the GPU page bitmap, the window's base and size), so the host is compiled against the same model as the IR it links
   with.

   The lifted code is LLVM IR (builder/crates/llvm): it does not include this header, it has the same layout and calls the
   same symbols (builder/crates/llvm/src/lib.rs `ctx` and `RUNTIME`). The host's C (host/, gpu/) includes it.

   After a64-kit's rt/a64.h (NotRexed, TOTKPort) with Hookshot's and Longshot's changes: its context layout, kept
   field for field, and its 64-bit window (written into gen/rt/ by longshot-builder's lift). */
#ifndef A64_H
#define A64_H
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include "a64_config.h"

/* ---- the context: the guest's registers, as lifted functions see them ------------------------------------------ */
typedef struct GuestContext {
    uint64_t x[32];             /* X0-X30; x[31] is SP */
    uint64_t pc;                /* written only where a thread stops (a trap, a call to no function) */
    uint8_t n, z, c, v;         /* NZCV, a byte each */
    int halted;
    uint64_t vreg[32][2];       /* Q0-Q31, two 64-bit halves each */
    uint64_t tpidr_el0;         /* the guest's own thread pointer (C++ TLS) */
    uint64_t tpidrro_el0;       /* Horizon's thread-local region, set by the OS layer */
    uint64_t fpcr, fpsr;
    /* the exclusive monitor (LDXR/STXR): the address, size and value LDXR saw; STXR compares and swaps against that
       value, so it holds across real host threads */
    uint64_t excl_addr, excl_lo, excl_hi;
    uint32_t excl_size;
    int excl_valid;
    void *thread;               /* the OS layer's thread object */
    uint32_t poll;              /* an interrupt request: a back edge clears it and calls a64_poll_cur when it is set */
    uint32_t piece;             /* which entry block the next piece of a split function starts at (passes::split) */
} GuestContext;
typedef GuestContext Ctx;

/* (the IR's offsets: builder/crates/llvm/src/lib.rs `ctx`) */
_Static_assert(offsetof(GuestContext, vreg) == 272 && offsetof(GuestContext, fpcr) == 800 &&
               offsetof(GuestContext, poll) == 856 && offsetof(GuestContext, piece) == 860 &&
               sizeof(((GuestContext *)0)->poll) == 4 && sizeof(((GuestContext *)0)->piece) == 4 &&
               sizeof(GuestContext) == 864, "the lifted code's context layout");

/* Every context parameter the lifted code may call through: none keeps the pointer past the call, as the IR's
   `nocapture` says (but recomp_sj_push's, whose context's address finds its slots: the IR says nothing of it). */
#ifndef A64_NOESC
#if defined(__clang__)
#define A64_NOESC __attribute__((noescape))
#else
#define A64_NOESC
#endif
#endif

#define A64_INLINE static inline __attribute__((always_inline))

/* ---- guest memory: one window of the 64-bit guest space at a constant host address ------------------------------ */
#ifdef A64_MEM_ZERO
#define A64_MEM ((uint8_t *)0)
#else
#define A64_MEM ((uint8_t *)A64_HOST_BASE)
#endif
#define A64_PTR(a) (A64_MEM + (uint64_t)(a))

/* The soft write watch: a store marks the 4 KB pages of its first and last byte (a release store, so a scan that
   clears a mark has seen the data it marks). With A64_MARK_BITMAP only a store whose first or last byte is on a page the
   GPU maps marks: a64_rt.c defines that bitmap, host/mark_bitmap.c sets it. The lifted code marks the same way (builder/crates/llvm `mark`).
   Both tables are the game module's (a64_rt.c). The runtime's C (host/, compiled with A64_RUNTIME) reaches them through
   the pointers the module's table gave it at load (host/game_module.c): A64_DIRTY and A64_GPU_PAGES name them either
   way. */
#ifdef A64_RUNTIME
extern uint8_t *a64_dirty_at, *a64_gpu_pages_at;
#define A64_DIRTY a64_dirty_at
#define A64_GPU_PAGES a64_gpu_pages_at
#else
extern uint8_t a64_dirty[A64_DIRTY_PAGES + (A64_DIRTY_PAGES >> A64_DIRTY_SUM_SHIFT)];   /* (A64_DIRTY_BYTES) */
extern uint8_t a64_gpu_pages[A64_DIRTY_PAGES / 8];
#define A64_DIRTY a64_dirty
#define A64_GPU_PAGES a64_gpu_pages
#endif
#define A64_DIRTY_AT(a) (((uint64_t)(a) >> 12) & (A64_DIRTY_PAGES - 1))
/* The marks' summary: a byte for each group of 256 pages (A64_DIRTY_SUM_SHIFT), A64_DIRTY_SUMS of them after the marks in
   the same table (A64_DIRTY_BYTES in all). A store sets the byte of its first page's group after its marks, a release
   store too, so a scan that exchanges a group's byte to 0 first and reads the group's marks after it (host/rx_backend.c
   collect_sum) sees every mark made before the byte it took; a byte set after that exchange stays for the next scan. A
   lifted mark spans 4 KB at most (a store writes 64 bytes at most, and the marks pass's shared mark of several stores
   spans 4 KB at most: builder/crates/passes marks.rs SPAN), so its last page is its first or the next: a group's byte
   answers for its 256 pages and the next group's first page (builder/crates/llvm `mark` sets the first page's group's
   alone). The C below and host code (hos_mark_written) set the byte of every group they mark a page of */
#define A64_DIRTY_SUMS (A64_DIRTY_PAGES >> A64_DIRTY_SUM_SHIFT)
#if A64_DIRTY_PAGES % (1 << A64_DIRTY_SUM_SHIFT)
#error "the marks' table is a whole number of the summary's groups"
#endif
#define A64_DIRTY_BYTES (A64_DIRTY_PAGES + A64_DIRTY_SUMS)
#define A64_DIRTY_SUM(page) (A64_DIRTY[A64_DIRTY_PAGES + ((page) >> A64_DIRTY_SUM_SHIFT)])
#if defined(A64_NO_MARKS)
#define A64_MARK(a, n) ((void)0)
#elif A64_MARK_BITMAP
/* (an atomic load: host/mark_bitmap.c sets bits from another thread while this reads them) */
#define A64_GPU_PAGE(a) ((__atomic_load_n(&A64_GPU_PAGES[A64_DIRTY_AT(a) >> 3], __ATOMIC_RELAXED) >> (A64_DIRTY_AT(a) & 7)) & 1)
#define A64_MARK(a, n) ((A64_GPU_PAGE(a) | A64_GPU_PAGE((a) + (n) - 1)) ? \
                        (void)(__atomic_store_n(&A64_DIRTY[A64_DIRTY_AT(a)], 1, __ATOMIC_RELEASE), \
                               __atomic_store_n(&A64_DIRTY[A64_DIRTY_AT((a) + (n) - 1)], 1, __ATOMIC_RELEASE), \
                               __atomic_store_n(&A64_DIRTY_SUM(A64_DIRTY_AT(a)), 1, __ATOMIC_RELEASE), \
                               __atomic_store_n(&A64_DIRTY_SUM(A64_DIRTY_AT((a) + (n) - 1)), 1, __ATOMIC_RELEASE)) : (void)0)
#else
#define A64_MARK(a, n) (__atomic_store_n(&A64_DIRTY[A64_DIRTY_AT(a)], 1, __ATOMIC_RELEASE), \
                        __atomic_store_n(&A64_DIRTY[A64_DIRTY_AT((a) + (n) - 1)], 1, __ATOMIC_RELEASE), \
                        __atomic_store_n(&A64_DIRTY_SUM(A64_DIRTY_AT(a)), 1, __ATOMIC_RELEASE), \
                        __atomic_store_n(&A64_DIRTY_SUM(A64_DIRTY_AT((a) + (n) - 1)), 1, __ATOMIC_RELEASE))
#endif

/* The host's reads and writes of guest memory (stores mark their pages; the _sp ones are the guest stack's, which the
   GPU never reads) */
A64_INLINE uint64_t recomp_load8(GuestContext *c, uint64_t a) { (void)c; return *(const uint8_t *)A64_PTR(a); }
A64_INLINE uint64_t recomp_load16(GuestContext *c, uint64_t a) { uint16_t v; (void)c; memcpy(&v, A64_PTR(a), 2); return v; }
A64_INLINE uint64_t recomp_load32(GuestContext *c, uint64_t a) { uint32_t v; (void)c; memcpy(&v, A64_PTR(a), 4); return v; }
A64_INLINE uint64_t recomp_load64(GuestContext *c, uint64_t a) { uint64_t v; (void)c; memcpy(&v, A64_PTR(a), 8); return v; }
A64_INLINE void recomp_store8_sp(GuestContext *c, uint64_t a, uint64_t v) { (void)c; *(uint8_t *)A64_PTR(a) = (uint8_t)v; }
A64_INLINE void recomp_store16_sp(GuestContext *c, uint64_t a, uint64_t v) { uint16_t t = (uint16_t)v; (void)c; memcpy(A64_PTR(a), &t, 2); }
A64_INLINE void recomp_store32_sp(GuestContext *c, uint64_t a, uint64_t v) { uint32_t t = (uint32_t)v; (void)c; memcpy(A64_PTR(a), &t, 4); }
A64_INLINE void recomp_store64_sp(GuestContext *c, uint64_t a, uint64_t v) { (void)c; memcpy(A64_PTR(a), &v, 8); }
A64_INLINE void recomp_store8(GuestContext *c, uint64_t a, uint64_t v) { recomp_store8_sp(c, a, v); A64_MARK(a, 1); }
A64_INLINE void recomp_store16(GuestContext *c, uint64_t a, uint64_t v) { recomp_store16_sp(c, a, v); A64_MARK(a, 2); }
A64_INLINE void recomp_store32(GuestContext *c, uint64_t a, uint64_t v) { recomp_store32_sp(c, a, v); A64_MARK(a, 4); }
A64_INLINE void recomp_store64(GuestContext *c, uint64_t a, uint64_t v) { recomp_store64_sp(c, a, v); A64_MARK(a, 8); }

/* A Q register's low 64 bits set and its high half cleared, as a scalar write does */
A64_INLINE void a64_vset64(uint64_t *d, uint64_t v) { d[0] = v; d[1] = 0; }

/* ---- control ------------------------------------------------------------------------------------------------- */
/* The context as a lifted function takes it: A64_CTX_BIAS bytes past its start. A type of its own, never defined: C that
   reads through one does not compile, and neither does a plain Ctx * given for one (plan.rs's C_WARNINGS). Host code calls a lifted
   function through a64_enter; lifted code hands its own argument on as it is, and C it calls with a Ctx * the start */
typedef struct A64CtxBiased A64CtxBiased;
typedef void (*A64Fn)(A64CtxBiased *A64_NOESC);
_Static_assert(A64_CTX_BIAS <= sizeof(GuestContext), "a biased context pointer stays in its context");
A64_INLINE A64CtxBiased *a64_ctx_bias(Ctx *c) { return (A64CtxBiased *)((uint8_t *)c + A64_CTX_BIAS); }
A64_INLINE Ctx *a64_ctx_unbias(A64CtxBiased *c) { return (Ctx *)((uint8_t *)c - A64_CTX_BIAS); }
A64_INLINE void a64_enter(A64Fn fn, Ctx *c) { fn(a64_ctx_bias(c)); }
#define TAILCALL(f) __attribute__((musttail)) return f(c)

A64Fn a64_lookup(uint64_t addr);                                  /* the function at a guest address, or NULL */
void a64_icall(Ctx *A64_NOESC c, uint64_t target);                /* a call through a register, uncached */
void a64_ijump(Ctx *A64_NOESC c, uint64_t target);                /* a jump through a register (an indirect tail call) */
/* BLR and BR in the lifted code: a cache of two targets per site (the guest address in the top 32 bits, the function
   as an offset from a64_lookup in the low 32), the site's first slot tried inline, these on a miss (with the lifted
   caller's own argument: biased) */
void a64_icall_site(A64CtxBiased *A64_NOESC c, uint64_t target, uint64_t *site);
void a64_ijump_site(A64CtxBiased *A64_NOESC c, uint64_t target, uint64_t *site);
void a64_svc(Ctx *A64_NOESC c, uint32_t imm);                     /* SVC #imm: the OS layer's (host/hos_svc.c) */
void a64_trap(Ctx *A64_NOESC c, uint64_t pc, uint32_t insn);      /* BRK, HLT, UDF, words that are no instruction */

/* What the OS layer may define (weak defaults in a64_rt.c) */
void a64_on_trap(Ctx *c, uint64_t pc, uint32_t insn, const char *why);   /* a thread cannot go on */
int a64_call_miss(Ctx *c, uint64_t target);                       /* a call to no lifted function: 1 if it ran it */
A64Fn a64_lookup_host(uint64_t addr);                             /* host functions at addresses the OS layer made */
void a64_ijump_hook(Ctx *c, uint64_t target);                     /* asked first by every uncached BR (longjmp) */
uint64_t a64_cntpct_host(void);                                   /* the 31.25 MHz counter */
void a64_unimplemented(Ctx *A64_NOESC c, const char *sym, int *seen);   /* an import stub's (gen/imports.c) */

/* The replace sites' callee (a64_rt.c's thread-local, the module's own): read and put back through these (the
   runtime's own, host/game_module.c's hos_site_callee_get and _set, call them through the module's table) */
uint64_t a64_site_callee_get(void);
void a64_site_callee_set(uint64_t callee);
uint32_t a64_far_count(void);   /* how many far host functions have a module-local thunk (a64_rt.c) */

/* ---- the game module: what the lift made for one game build, with the lift runtime, loaded by the runtime ------ */
/* The image's boot constants (gen/image.c, the lift's): its span, each module's segments as svcQueryMemory reports
   them, each module's DT_INIT in load order, the entry points, the main thread's stack, priority and core, main's
   build id and extent, the SDK thread entry's hooks */
typedef struct A64Image {
    uint64_t image_base, image_end;
    uint64_t main_stack_size;
    int32_t main_priority, main_core;
    int32_t module_count;
    const uint64_t *module_init;
    const char *const *module_name;
    uint64_t entry_nninitStartup, entry_nnMain;
    uint64_t entry_init_libc0, entry_init_libc1, entry_init_libc2, entry_nnosInitialize,
        entry_nninitInitializeSdkModule, entry_nvnBootstrapLoaderInternal;
    uint64_t program_id;
    const char *main_build_id;
    uint64_t main_base, main_size, main_code_end;
    uint64_t thread_start_hook, thread_exit_hook;
    /* each module's segments, in address order (host/hos_svc.c query_memory). region_count 0: none, and the host
       answers the whole image as one region */
    int32_t region_count;
    const uint64_t *region_addr, *region_size;
    const unsigned char *region_perm;
} A64Image;

/* The module's one export, ls_game_module(A64_MODULE_ABI): this table, or NULL for an ABI it does not speak. The
   runtime reads it once at load (host/game_module.c); nothing in it is hot. A64_MODULE_ABI changes with the table's
   layout and with anything else the runtime and the module must agree on that a64_config.h does not hold (A64Image's
   layout among it: the region table above). */
#define A64_MODULE_ABI 7   /* (3: the marks' table holds their summary after them, A64_DIRTY_BYTES; 4: a guest call from
                              the host gives X19 to X28 and V8 to V15 back, hos_own, which the lifted code counts on;
                              5: A64Image's bound_slot; 6: without it; 7: ctx_bias, and an A64Fn takes the biased
                              context, A64CtxBiased) */
typedef struct A64Module {
    uint32_t abi, size;                  /* A64_MODULE_ABI, sizeof(A64Module) */
    A64Fn (*lookup)(uint64_t addr);
    void (*icall)(Ctx *A64_NOESC c, uint64_t target);
    uint8_t *dirty, *gpu_pages;          /* A64_DIRTY_BYTES (the marks, then their summary); A64_DIRTY_PAGES / 8 */
    uint64_t (*site_callee_get)(void);
    void (*site_callee_set)(uint64_t callee);
    const A64Image *image;
    const char *const *(*locations)(const uint64_t **at);   /* gen/locations.c's names and addresses */
    uint64_t host_base, dirty_pages, ctx_bias;   /* (a64_config.h's, as the module was built: the runtime checks them) */
} A64Module;
const A64Module *ls_game_module(uint32_t abi);

/* setjmp in lifted code (host/hos_setjmp.c): a call of a function that calls __setjmp pushes a slot with its setjmp
   return addresses, takes a host setjmp on it, and runs the owner's code from the return address a guest longjmp
   came back to */
void **recomp_sj_push(Ctx *c, uint64_t r0, uint64_t r1, uint64_t r2, uint64_t r3);
uint64_t recomp_sj_target(void **slot);
void recomp_sj_pop(void **slot);

/* The exclusive monitor and the counter, as the IR calls them */
uint64_t recomp_ldxr(GuestContext *A64_NOESC c, uint64_t addr, uint32_t size);
uint32_t recomp_stxr(GuestContext *A64_NOESC c, uint64_t addr, uint32_t size, uint64_t value);
void recomp_ldxp(GuestContext *A64_NOESC c, uint64_t addr, uint32_t size, uint64_t *lo, uint64_t *hi);
uint32_t recomp_stxp(GuestContext *A64_NOESC c, uint64_t addr, uint32_t size, uint64_t lo, uint64_t hi);
void recomp_clrex(GuestContext *A64_NOESC c);
uint64_t recomp_cntpct(GuestContext *A64_NOESC c);

/* Exact single-precision arithmetic for host code that stands in for guest instructions (the game side's site callbacks): the
   lifter's float model (builder/crates/sem/src/fp.rs: FPCR.FZ and DN read, Arm's NaNs, no cumulative flags), in a64_fp.c.
   Bits in, bits out (the low 32 bits of each). recomp_fpe_fma32 is addend + a * b rounded once (FPMulAdd: NaNs in
   the order addend, a, b); a multiply is it with a zero addend of the product's sign. */
uint64_t recomp_fpe_fma32(Ctx *A64_NOESC c, uint64_t a, uint64_t b, uint64_t addend);
uint64_t recomp_fpe_div32(Ctx *A64_NOESC c, uint64_t a, uint64_t b);

/* ---- interrupt polls: the lifted back edges' (the IR's `poll`), and the host's own long loops ------------------ */
void a64_poll_cur(void);           /* the OS layer's: finds the thread's context itself (host/mkw_glue.c) */
#if A64_POLLING
#define A64_POLL(c) do { if (__builtin_expect(__atomic_load_n(&(c)->poll, __ATOMIC_RELAXED) != 0, 0)) { \
    __atomic_store_n(&(c)->poll, 0, __ATOMIC_RELAXED); a64_poll_cur(); } } while (0)
#else
#define A64_POLL(c) ((void)0)
#endif
#endif
