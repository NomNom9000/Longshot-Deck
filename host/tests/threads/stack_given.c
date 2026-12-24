/* A thread's and a fiber's stack is marked written when the game hands it over: the stores through SP never mark, and an evicted
   texture's write-back took a sleeping thread's stack for unused memory. Each time one is set up, and only a range in the window. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "c_check.h"
#define HLE(name) static void name(Ctx *c)
#define ARG(i) (c->x[i])
#define SPACE_END 0x8000000000ull
#define GP(a) ((void *)(uintptr_t)(a))
#define HOS_WRITTEN(p, n) marked((uint64_t)(uintptr_t)(p), (n))
#define FIBER_FLAG_FLOAT_SWITCH 1
typedef volatile int LONG;
typedef struct { uint64_t x[32]; } Ctx;
typedef struct { uint64_t guest_tt, entry, arg, stack, stack_size; int priority, ideal_core; int64_t id; char name[64]; } HosThread;
typedef struct HosFiber { struct HosFiber *next; uint64_t ft, fn, arg, stack, size; int started, done; void *host; Ctx ctx; } HosFiber;
static struct { uint64_t at, n; } marks[8];
static int nmarks, tracked, hos_trace, fibers_lock;
static int64_t next_id;
static HosFiber *fibers;
static void marked(uint64_t at, uint64_t n) { CHECK(nmarks < 8); marks[nmarks].at = at, marks[nmarks++].n = n; }
static void *hos_guest_range(uint64_t a, uint64_t n) { return a < SPACE_END && n <= SPACE_END - a ? GP(a) : NULL; }
static int64_t InterlockedIncrement64(int64_t *v) { return ++*v; }
static int InterlockedIncrement(LONG *v) { return ++*v; }
static void setup_guest(HosThread *t) { (void)t; }
static void track(HosThread *t) { (void)t; tracked++; }
static void AcquireSRWLockExclusive(int *l) { (void)l; }
static void ReleaseSRWLockExclusive(int *l) { (void)l; }
static HosFiber *fiber_of_ft(uint64_t ft) {
    HosFiber *f = fibers;
    while (f && f->ft != ft) f = f->next;
    return f;
}
static void DeleteFiber(void *h) { (void)h; }
static void hos_setjmp_forget(const void *c) { (void)c; }
static void fiber_main(void *f) { (void)f; }
static void *CreateFiberEx(size_t commit, size_t reserve, int flags, void (*f)(void *), void *arg) {
    (void)commit, (void)reserve, (void)flags, (void)f;
    return arg;
}
static unsigned long GetLastError(void) { return 0; }
#define hos_fatal(c, ...) ((void)(c), printf(__VA_ARGS__), exit(1))
#define hos_log(...) ((void)0)
#include "cut/stack_given.inc"

static void thread(uint64_t stack, uint64_t size) {
    HosThread *t = hos_thread_create(0x5000, 0x80000000, 7, stack, size, 44, 1);
    CHECK(t->stack == stack && t->stack_size == size && t->arg == 7);
    free(t);
}
static void fiber(uint64_t stack, uint64_t size) {
    Ctx c = {{0x6000, 0x80001000, 9, stack, size, 0}};
    _ZN2nn2os15InitializeFiberEPNS0_9FiberTypeEPFS2_PvES3_S3_mi(&c);
    CHECK(fibers && fibers->stack == stack && fibers->size == size);
}
int main(void) {
    void (*const set_up[])(uint64_t, uint64_t) = {thread, fiber};
    for (int k = 0; k < 2; k++) {
        nmarks = 0;
        set_up[k](0x1162400000, 0x10000);
        CHECK(nmarks == 1 && marks[0].at == 0x1162400000 && marks[0].n == 0x10000);
        set_up[k](0x1162400000, 0x10000);   /* (set up again: another texture may have had it in between) */
        CHECK(nmarks == 2 && marks[1].at == 0x1162400000 && marks[1].n == 0x10000);
        set_up[k](0, 0x10000);
        set_up[k](0x1162400000, 0);
        set_up[k](SPACE_END - 0x1000, 0x2000);   /* (past the guest's window) */
        CHECK(nmarks == 2);
    }
    CHECK(tracked == 5);
    free(fibers);
    return LS_DONE();
}
