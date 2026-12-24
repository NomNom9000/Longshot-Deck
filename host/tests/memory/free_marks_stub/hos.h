/* hos.h for host/hos_mem.c and hos_svc.c's memory cases (free_marks): the guest window is the top megabyte of the
   address map, and HOS_WRITTEN notes the mark (free_marks.h) instead of setting a64_dirty. */
#pragma once
#include <stdint.h>
#include <stddef.h>
#include <string.h>
extern const char hos_main_build_id[];
typedef struct { uint64_t x[32]; } Ctx;
#define HLE(sym) void imp_##sym(Ctx *c)
#define ARG(n) (c->x[n])
#define RET(v) (c->x[0] = (uint64_t)(v))
#ifndef HOS_SYSTEM_BASE   /* (sys_alloc_full puts the system region in the window) */
#define HOS_SYSTEM_BASE 0x01000000ULL
#define HOS_SYSTEM_END 0x07000000ULL
#endif
#define HOS_HEAP_BASE WIN_BASE
#define HOS_GUEST_SPACE (1ULL << 39)
#define HOS_SPACE_END 0x8000000000ULL
#define WIN_BYTES 0x100000ULL
#define WIN_PAGES (WIN_BYTES >> 12)
#define WIN_BASE (HOS_SPACE_END - WIN_BYTES)
extern uint8_t win[];
#define GP(a) ((void *)(win + ((uint64_t)(a) - WIN_BASE)))
#define G64(a) (*(uint64_t *)GP(a))
#define G32(a) (*(uint32_t *)GP(a))
static inline void *hos_guest_range(uint64_t a, uint64_t n) {
    return a >= WIN_BASE && a < HOS_SPACE_END && n <= HOS_SPACE_END - a ? GP(a) : (void *)0;
}
void test_written(const void *p, size_t n);
#define HOS_WRITTEN(p, n) test_written((p), (n))
void hos_writing(const void *p, size_t n);
#include "cut/memory_guest_writes.inc"
extern const uint64_t hos_image_base, hos_image_end;
int hos_commit(uint64_t addr, uint64_t size);
void hos_log(const char *fmt, ...);
void hos_fatal(Ctx *c, const char *fmt, ...);
int64_t hos_now_ns(void);
int hos_vcore_away(void);
void hos_vcore_back(void);
#define HOS_TRACE_CALL(name) ((void)0)
