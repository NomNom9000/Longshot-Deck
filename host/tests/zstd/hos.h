/* The runtime's hos.h as host/hos_zstd.c uses it, for the checks here (INCLUDES this folder before host/): a guest
   window at ZS_BASE in zs_mem, written pages marked through zs_mark. */
#pragma once
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <stdlib.h>
typedef struct { uint64_t x[32]; } Ctx;
extern uint8_t *zs_mem;
#define ZS_BASE 0x10000000ull
#define GP(a) ((void *)(zs_mem + ((uint64_t)(a) - ZS_BASE)))
#define G64(a) (*(uint64_t *)GP(a))
#define G32(a) (*(uint32_t *)GP(a))
void zs_mark(const void *p, size_t n);
#define HOS_WRITTEN(p, n) zs_mark((p), (n))
#define hos_writing(p, n) zs_mark((p), (n))
int hos_vcore_away(void);
void hos_vcore_back(void);
void hos_log(const char *fmt, ...);
