// nn_video.c's dec_acquire over stand-ins (no libavcodec): a decoder whose decode_next queues one picture. Each check
// defines host_of (its pools) and includes this once.
#pragma once
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
typedef struct AVCodecContext AVCodecContext;
struct AVPacket { int unused; };
typedef struct AVFrame AVFrame;
struct SwsContext;
typedef long long LONG64;
typedef struct { int locked; } SRWLOCK;
typedef struct { uint64_t x[32]; } Ctx;
#define ARG(n) (c->x[n])
#define RET(v) (c->x[0] = (uint64_t)(v))
#define GP(a) ((void *)(uintptr_t)(a))
#define G64(a) (*(uint64_t *)GP(a))
#define G32(a) (*(uint32_t *)GP(a))
#define HOS_WRITTEN(p, n) ((void)0)
#define hos_writing(p, n) ((void)0)
static LONG64 InterlockedCompareExchange64(volatile LONG64 *p, LONG64 x, LONG64 cmp) { (void)x, (void)cmp; return *p; }
static int video_log(void) { return 0; }
static void hos_log(const char *f, ...) { (void)f; }
static int64_t clock_ns = 0;
static int64_t movie_totals[5];   /* (nn_video.c's: the performance summary's counts) */
static int64_t hos_now_ns(void) { return clock_ns; }
static int64_t hos_background_held_ns(void) { return 0; }
static int64_t movie_now(void) { return hos_now_ns() - hos_background_held_ns(); }
static int worker_enabled(void) { return 0; }   /* (these fixtures test the legacy Acquire path) */
static void *hos_guest_range(uint64_t a, uint64_t n) { (void)a, (void)n; return NULL; }
static int hos_vcore_away(void) { return 0; }
static void hos_vcore_back(void) {}
static void AcquireSRWLockExclusive(SRWLOCK *l) { l->locked = 1; }
static void ReleaseSRWLockExclusive(SRWLOCK *l) { l->locked = 0; }
static int sleeps;
static void hos_sleep_ns(int64_t ns) { sleeps++; clock_ns += ns; (void)ns; }

typedef void *HANDLE;
#include "cut/vc_video_types.inc"
static volatile LONG64 submissions;
static void overflow_fill(Dec *d) { (void)d; }

static void picture_free(Picture *p) { free(p->rgba), free(p->nv12); memset(p, 0, sizeof *p); }
static void pool_rgba(Pool *o) { (void)o; }

static Dec dec;
static Pool pool;
static Pending pending;
static AVPacket packet;
static int decode_calls;
static void *host_of(uint64_t obj, uint32_t magic);   /* (each check's own pools) */
static void decode_next(Dec *d) {
    decode_calls++;
    if (!d->phead) return;
    d->phead = NULL;
    Picture *p = &d->queue[(d->qhead + d->qn) % MAX_QUEUE];
    p->w = p->h = 4, p->pts = 1000000000, p->last = 0;
    p->nv12 = (uint8_t *)calloc(1, 4 * 4 * 3 / 2);
    d->qn++;
}
static void decode_pending(Dec *d) { (void)d; }
static void input_room(Dec *d) { (void)d; }

#include "cut/vc_dec_acquire.inc"
