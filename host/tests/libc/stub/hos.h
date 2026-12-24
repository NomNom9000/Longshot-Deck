/* hos.h for host/nn_libc.c over a 4 MB guest window: builder/rt/a64.h's A64_MARK, HOS_WRITTEN noted by the fixture. */
#pragma once
#include <stdint.h>
#include <stddef.h>
#define A64_NOESC
typedef struct { uint64_t x[32]; } Ctx;
#define WINDOW 0x400000ull         /* (a 4 MB guest window) */
extern uint8_t *A64_MEM;
#define A64_PTR(a) (A64_MEM + (uint64_t)(a))
#define A64_DIRTY_PAGES (WINDOW >> 12)
#define A64_DIRTY_SUM_SHIFT 8   /* (the marks' summary after them: builder/rt/a64_config.h's) */
#define HOS_GUEST_SPACE WINDOW
#define HOS_SPACE_END WINDOW
extern uint8_t a64_dirty[];
#define A64_DIRTY a64_dirty
#include "cut/libc_a64_mark.inc"
#define ARG(n) (c->x[n])
#define RET(v) (c->x[0] = (uint64_t)(v))
#define GP(a) ((void *)A64_PTR(a))
#define ENTRY_HOOK_SYM(sym) int entry_sym_##sym(Ctx *c)
#define ENTRY_HOOK_SYM_FROM(sym, min) int entry_sym_##sym(Ctx *c)
extern long polls;
#define A64_POLL(c) ((void)(c), polls++)
void hos_log(const char *fmt, ...);
typedef struct HleCount { const char *name; long calls; } HleCount;   /* (host/hos.h's, HOS_HLE_STATS) */
static int hos_hle_stats = 1;
static inline void hos_hle_counted(HleCount *h, void (*fn)(Ctx *c), Ctx *c) { h->calls++; fn(c); }
void written(const void *p, size_t n);
#define HOS_WRITTEN(p, n) written((p), (n))
#include "cut/libc_writing.inc"
static inline void *hos_guest_range(uint64_t a, uint64_t n) { return a < WINDOW && n <= WINDOW - a ? GP(a) : (void *)0; }
