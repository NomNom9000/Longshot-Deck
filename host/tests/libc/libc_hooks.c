/* The host's memcpy, memmove, memset, memcmp, strlen and strcmp (host/nn_libc.c, whole) against a byte-at-a-time model of
   the SDK's as lifted code runs them: every size to 300 and across pages, alignments, overlaps, pieces over LIBC_PIECE,
   the size gates; the window, x0 and the page marks (made after the data) must be the model's. HOS_GUEST_LIBC=1 declines all. */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "gpu/vk/compat/longshot_env.h"
#include "hos.h"
#define MEMSET_MIN 8   /* (the size gates libc_hooks.cpp checks the host defines) */
#define MEMCMP_MIN 16
uint8_t *A64_MEM;
uint8_t a64_dirty[A64_DIRTY_BYTES];   /* (the marks, then their summary) */
long polls;
#include "cut/libc_mark_written.inc"
#include "cut/libc_nn_libc.inc"

static int logs;
static char logged[256];
void hos_log(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(logged, sizeof logged, fmt, ap);
    va_end(ap);
    logs++;
}
/* HOS_WRITTEN: the data must be in place when the marks go up (the GPU mirror's scan may run in between), and a write of more
   than a page has marked the same range before, none of its bytes there yet (hos_writing) */
static const uint8_t *want;   /* (the model's window after the call) */
static uint8_t *before;
static long writes, early, late;
static const void *under_way;
static size_t under_way_n;
void written(const void *p, size_t n) {
    const size_t at = (size_t)((const uint8_t *)p - A64_MEM);
    writes++;
    if (want && n > 4096 && !under_way) {
        if (memcmp(A64_MEM + at, before + at, n)) late++;
        under_way = p, under_way_n = n;
        hos_mark_written(p, n);
        return;
    }
    if (under_way && (p != under_way || n != under_way_n)) late++;
    under_way = 0;
    if (want && memcmp(A64_MEM + at, want + at, n)) early++;
    hos_mark_written(p, n);
}

#define FAIL(...) do { fprintf(stderr, "FAIL: " __VA_ARGS__); fprintf(stderr, "\n"); exit(1); } while (0)

/* ---- the model: the SDK's functions a byte at a time, each store marking its page as a lifted store does */
static void st8(uint64_t a, uint8_t v) { *A64_PTR(a) = v; A64_MARK(a, 1); }
static uint64_t m_copy(uint64_t d, uint64_t s, uint64_t n) {   /* (memcpy is the SDK's memmove-safe copy; memmove) */
    if (d <= s) for (uint64_t i = 0; i < n; i++) st8(d + i, *A64_PTR(s + i));
    else for (uint64_t i = n; i--;) st8(d + i, *A64_PTR(s + i));
    return d;
}
static uint64_t m_set(uint64_t d, uint64_t v, uint64_t n) { for (uint64_t i = 0; i < n; i++) st8(d + i, (uint8_t)v); return d; }
static uint64_t m_cmp(uint64_t a, uint64_t b, uint64_t n) {
    for (uint64_t i = 0; i < n; i++)
        if (*A64_PTR(a + i) != *A64_PTR(b + i)) return (uint32_t)((int)*A64_PTR(a + i) - (int)*A64_PTR(b + i));
    return 0;
}
static uint64_t m_len(uint64_t a) { uint64_t n = 0; while (*A64_PTR(a + n)) n++; return n; }
static uint64_t m_strcmp(uint64_t a, uint64_t b) {
    uint64_t i = 0;
    while (*A64_PTR(a + i) && *A64_PTR(a + i) == *A64_PTR(b + i)) i++;
    return (uint32_t)((int)*A64_PTR(a + i) - (int)*A64_PTR(b + i));
}

enum { MEMCPY, MEMMOVE, MEMSET, MEMCMP, STRLEN, STRCMP };
static const char *const NAME[] = {"memcpy", "memmove", "memset", "memcmp", "strlen", "strcmp"};
static int (*const HOOK[])(Ctx *) = {entry_sym_memcpy, entry_sym_memmove, entry_sym_memset, entry_sym_memcmp, entry_sym_strlen,
                                     entry_sym_strcmp};
static uint8_t *after_model, dirty_model[A64_DIRTY_BYTES];
static long cases;

/* One call: the hook on the window as it is, against the model on a copy of it. The window, its marks and x0 must match.
   (The bytes compared are the destination's with 64 around it; every 512th call, the whole window) */
static int gated(int f, uint64_t n) { return (f == MEMSET && n < MEMSET_MIN) || (f == MEMCMP && n < MEMCMP_MIN); }
static long gated_calls;
static void one(int f, uint64_t a0, uint64_t a1, uint64_t a2) {
    uint64_t lo = 0, hi = 0;
    if (cases % 8192 == 0) hi = WINDOW;
    else if (f <= MEMSET) lo = a0 < 64 ? 0 : a0 - 64, hi = a0 + a2 + 64 > WINDOW ? WINDOW : a0 + a2 + 64;
    memcpy(before + lo, A64_MEM + lo, hi - lo);
    memset(a64_dirty, 0, sizeof a64_dirty);
    uint64_t r;
    switch (f) {
    case MEMCPY: case MEMMOVE: r = m_copy(a0, a1, a2); break;
    case MEMSET: r = m_set(a0, a1, a2); break;
    case MEMCMP: r = m_cmp(a0, a1, a2); break;
    case STRLEN: r = m_len(a0); break;
    default: r = m_strcmp(a0, a1); break;
    }
    memcpy(after_model + lo, A64_MEM + lo, hi - lo);
    memcpy(dirty_model, a64_dirty, sizeof a64_dirty);
    memcpy(A64_MEM + lo, before + lo, hi - lo);
    memset(a64_dirty, 0, sizeof a64_dirty);
    Ctx c;
    for (int i = 0; i < 32; i++) c.x[i] = 0x5a5a5a5a00000000ull | (uint64_t)i;
    c.x[0] = a0, c.x[1] = a1, c.x[2] = a2;
    if (gated(f, a2)) {   /* (under its size gate: declined, the SDK's own code runs; nothing written or marked) */
        if (HOOK[f](&c) != 0) FAIL("%s(%#llx, %#llx, %#llx): taken under its gate", NAME[f], (unsigned long long)a0, (unsigned long long)a1,
                                   (unsigned long long)a2);
        if (c.x[0] != a0 || c.x[1] != a1 || c.x[2] != a2) FAIL("%s: declined, but changed the arguments", NAME[f]);
        if (memcmp(A64_MEM + lo, before + lo, hi - lo)) FAIL("%s: declined, but wrote", NAME[f]);
        for (uint64_t p = 0; p < A64_DIRTY_PAGES; p++)
            if (a64_dirty[p]) FAIL("%s: declined, but marked", NAME[f]);
        gated_calls++, cases++;
        return;
    }
    want = after_model;
    const long early0 = early, late0 = late, polls0 = polls, writes0 = writes;
    if (HOOK[f](&c) != 1) FAIL("%s(%#llx, %#llx, %#llx) declined", NAME[f], (unsigned long long)a0, (unsigned long long)a1, (unsigned long long)a2);
    want = 0;
    /* (a copy or a fill over LIBC_PIECE goes in pieces, with the lifted loop's interrupt poll between them) */
    const long want_polls = f <= MEMSET && a2 > LIBC_PIECE ? (long)((a2 + LIBC_PIECE - 1) / LIBC_PIECE) - 1 : 0;
    if (polls - polls0 != want_polls) FAIL("%s(%#llx, %#llx, %#llx): %ld polls, %ld expected", NAME[f], (unsigned long long)a0,
                                           (unsigned long long)a1, (unsigned long long)a2, polls - polls0, want_polls);
    if (c.x[0] != r) FAIL("%s(%#llx, %#llx, %#llx): x0 %#llx, the SDK's %#llx", NAME[f], (unsigned long long)a0, (unsigned long long)a1,
                          (unsigned long long)a2, (unsigned long long)c.x[0], (unsigned long long)r);
    for (int i = 1; i < 32; i++)
        if (c.x[i] != (i <= 2 ? (i == 1 ? a1 : a2) : (0x5a5a5a5a00000000ull | (uint64_t)i))) FAIL("%s: x%d changed", NAME[f], i);
    if (memcmp(A64_MEM + lo, after_model + lo, hi - lo)) {
        size_t i = lo;
        while (A64_MEM[i] == after_model[i]) i++;
        FAIL("%s(%#llx, %#llx, %#llx): guest byte %#zx is %02x, the SDK's %02x", NAME[f], (unsigned long long)a0, (unsigned long long)a1,
             (unsigned long long)a2, i, A64_MEM[i], after_model[i]);
    }
    if (memcmp(a64_dirty, dirty_model, sizeof a64_dirty)) {
        size_t p = 0;
        while (a64_dirty[p] == dirty_model[p]) p++;
        FAIL("%s(%#llx, %#llx, %#llx): page %#zx marked %d, the lifted stores' %d", NAME[f], (unsigned long long)a0,
             (unsigned long long)a1, (unsigned long long)a2, p, a64_dirty[p], dirty_model[p]);
    }
    if (late != late0 || under_way) FAIL("%s(%#llx, %#llx, %#llx): more than a page written before it was marked", NAME[f],
                                         (unsigned long long)a0, (unsigned long long)a1, (unsigned long long)a2);
    if (f <= MEMSET && a2 <= 4096 && writes - writes0 > 1) FAIL("%s of %llu bytes: marked twice", NAME[f], (unsigned long long)a2);
    if (early != early0) FAIL("%s(%#llx, %#llx, %#llx): marked before its data was written", NAME[f], (unsigned long long)a0,
                              (unsigned long long)a1, (unsigned long long)a2);
    cases++;
}

static uint32_t seed = 12345;
static uint8_t rnd(void) { seed = seed * 1103515245u + 12345u; return (uint8_t)(seed >> 16); }
static void fill(void) { for (uint64_t i = 0; i < WINDOW; i++) A64_MEM[i] = rnd(); }

static const uint64_t BIG[] = {511, 512, 513, 1023, 4095, 4096, 4097, 8191, 8193, 12293};

static void copies(void) {
    const uint64_t page = 0x3000;   /* (copies placed across 4 KB page boundaries) */
    for (int f = MEMCPY; f <= MEMMOVE; f++) {
        for (uint64_t n = 0; n <= 300; n++)
            for (uint64_t sa = 0; sa < 16; sa++)
                for (uint64_t da = 0; da < 16; da++)
                    one(f, page - 37 + da + 0x10000, page - 150 + sa, n);
        for (uint64_t n = 0; n <= 300; n += (n < 40 ? 1 : 7))   /* every overlap, both ways, and the copy onto itself */
            for (int64_t d = -(int64_t)n - 2; d <= (int64_t)n + 2; d++)
                one(f, page + 0x2000 + d, page + 0x2000, n);
        for (size_t k = 0; k < sizeof BIG / sizeof BIG[0]; k++)
            for (int64_t d = -(int64_t)BIG[k] - 1; d <= (int64_t)BIG[k] + 1; d += (int64_t)BIG[k] / 3 + 1) {
                one(f, 0x20000 + 3 + d, 0x20000, BIG[k]);
                one(f, 0x8000 + 5, 0x30000 + 11, BIG[k]);
            }
    }
}

/* over LIBC_PIECE: in pieces, every overlap of a piece boundary, both ways */
static void pieces(void) {
    const uint64_t P = LIBC_PIECE, s = 0x100000 + 3;
    const uint64_t sizes[] = {P - 1, P, P + 1, 2 * P + 5, 3 * P - 1};
    for (size_t i = 0; i < sizeof sizes / sizeof sizes[0]; i++) {
        const uint64_t n = sizes[i];
        const int64_t d[] = {0, 1, -1, 8, -8, 4096, -4096, (int64_t)P - 1, -(int64_t)P + 1, (int64_t)P, -(int64_t)P, (int64_t)P + 1,
                             -(int64_t)P - 1, (int64_t)n - 1, -(int64_t)n + 1, (int64_t)n, -(int64_t)n, (int64_t)n + 77};
        for (int f = MEMCPY; f <= MEMMOVE; f++)
            for (size_t k = 0; k < sizeof d / sizeof d[0]; k++) one(f, s + d[k], s, n);
        one(MEMSET, s + 5, 0xa5, n);
        cases = (cases + 8191) / 8192 * 8192;   /* (the next call compares the whole window) */
        one(MEMSET, 0x200001, 0x3c, n);
    }
}

static void sets(void) {
    static const uint64_t value[] = {0, 0x41, 0x80, 0xff, 0x1ab, 0xffffffffffffff00ull, 0x7fffffff};
    for (uint64_t n = 0; n <= 300; n++)
        for (uint64_t da = 0; da < 16; da++)
            for (size_t v = 0; v < sizeof value / sizeof value[0]; v++) one(MEMSET, 0x2000 - 60 + da, value[v], n);
    for (size_t k = 0; k < sizeof BIG / sizeof BIG[0]; k++) one(MEMSET, 0x5000 - 7, 0x33, BIG[k]), one(MEMSET, 0x9000, 0, BIG[k]);
}

static void compares(void) {
    const uint64_t a = 0x4000 - 40, b0 = 0x24000 - 33;
    for (uint64_t al = 0; al < 16; al++) {
        const uint64_t b = b0 + al;
        for (uint64_t n = 0; n <= 300; n += (n < 64 ? 1 : 13)) {
            memcpy(A64_PTR(b), A64_PTR(a), n + 1);
            one(MEMCMP, a, b, n);                                        /* equal */
            for (uint64_t k = 0; k < n; k += (n < 64 ? 1 : 5)) {
                static const uint8_t d[] = {1, 0x7f, 0x80, 0xff};
                for (size_t j = 0; j < sizeof d; j++) {
                    const uint8_t was = *A64_PTR(b + k);
                    *A64_PTR(b + k) = (uint8_t)(was + d[j]);            /* the first difference at k, either sign */
                    one(MEMCMP, a, b, n);
                    one(MEMCMP, b, a, n);
                    one(MEMCMP, a, b, k);                                /* before the difference: equal */
                    *A64_PTR(b + k) = was;
                }
            }
        }
    }
    for (size_t k = 0; k < sizeof BIG / sizeof BIG[0]; k++) {
        memcpy(A64_PTR(b0), A64_PTR(a), BIG[k]);
        one(MEMCMP, a, b0, BIG[k]);
        *A64_PTR(b0 + BIG[k] - 1) ^= 0x80;
        one(MEMCMP, a, b0, BIG[k]);
    }
}

static void strings(void) {
    for (uint64_t al = 0; al < 16; al++)
        for (uint64_t n = 0; n <= 300; n++) {
            const uint64_t s = 0x6000 - 100 + al, t = 0x26000 - 77 + al * 3;
            for (uint64_t i = 0; i < n; i++) *A64_PTR(s + i) = (uint8_t)(1 + rnd() % 255);
            *A64_PTR(s + n) = 0;
            one(STRLEN, s, 0, 0);
            memcpy(A64_PTR(t), A64_PTR(s), n + 1);
            one(STRCMP, s, t, 0);                                         /* equal */
            for (uint64_t k = 0; k <= n; k += (n < 32 ? 1 : 9)) {
                const uint8_t was = *A64_PTR(t + k);
                static const uint8_t to[] = {0, 1, 0x7f, 0x80, 0xff};
                for (size_t j = 0; j < sizeof to; j++) {
                    if (to[j] == was) continue;
                    *A64_PTR(t + k) = to[j];                               /* differs at k, or ends early there */
                    one(STRCMP, s, t, 0);
                    one(STRCMP, t, s, 0);
                }
                *A64_PTR(t + k) = was;
            }
        }
    for (size_t k = 0; k < sizeof BIG / sizeof BIG[0]; k++) {   /* across pages */
        memset(A64_PTR(0x10000 - 5), 'x', BIG[k]);
        *A64_PTR(0x10000 - 5 + BIG[k]) = 0;
        one(STRLEN, 0x10000 - 5, 0, 0);
        memcpy(A64_PTR(0x31000 + 1), A64_PTR(0x10000 - 5), BIG[k] + 1);
        one(STRCMP, 0x10000 - 5, 0x31000 + 1, 0);
    }
}

/* the entry's code the lift writes, in a function shaped as the lifted ones */
void f_memcpy_shaped(Ctx *__restrict A64_NOESC c) {
    { extern int entry_sym_memcpy(Ctx *A64_NOESC); if (entry_sym_memcpy(c)) return; }
    c->x[0] = 0xdeadbeef;   /* (stands for the lifted body) */
}
void f_memset_shaped(Ctx *__restrict A64_NOESC c) {
    { extern int entry_sym_memset(Ctx *A64_NOESC); if (c->x[2] >= 8ULL && entry_sym_memset(c)) return; }
    c->x[0] = 0xdeadbeef;
}

int libc_main(int guest) {
    A64_MEM = malloc(WINDOW), before = malloc(WINDOW), after_model = malloc(WINDOW);
    if (!A64_MEM || !before || !after_model) FAIL("no memory");
    fill();
    Ctx c = {{0}};
    c.x[0] = 0x200, c.x[1] = 0x1000, c.x[2] = 64;
    f_memcpy_shaped(&c);
    if (logs != 1) FAIL("the first call logged %d lines", logs);
    if (!strstr(logged, guest ? "HOS_GUEST_LIBC=1: memcpy, memmove, memset, memcmp, strlen and strcmp are the game's own"
                              : "memcpy, memmove, memset, memcmp, strlen and strcmp are the host's")) FAIL("logged: %s", logged);
    if (guest) {
        /* every hook declines: the lifted function runs, and the host wrote and marked nothing */
        if (c.x[0] != 0xdeadbeef) FAIL("HOS_GUEST_LIBC=1: the lifted memcpy did not run");
        memcpy(before, A64_MEM, WINDOW);
        for (int f = MEMCPY; f <= STRCMP; f++) {
            Ctx d = {{0}};
            d.x[0] = 0x100, d.x[1] = f == MEMSET ? 0x41 : 0x8000, d.x[2] = 32;
            if (HOOK[f](&d) != 0) FAIL("HOS_GUEST_LIBC=1: %s took the call", NAME[f]);
            if (d.x[0] != 0x100) FAIL("HOS_GUEST_LIBC=1: %s set x0", NAME[f]);
        }
        if (memcmp(before, A64_MEM, WINDOW) || writes) FAIL("HOS_GUEST_LIBC=1: the host wrote guest memory");
        for (uint64_t p = 0; p < A64_DIRTY_PAGES; p++)
            if (a64_dirty[p]) FAIL("HOS_GUEST_LIBC=1: page %#llx marked", (unsigned long long)p);
        if (logs != 1) FAIL("logged again");
        return 0;
    }
    if (c.x[0] != 0x200 || memcmp(A64_MEM + 0x200, A64_MEM + 0x1000, 64)) FAIL("the spliced memcpy did not copy, or ran its lifted code");
    /* past the guest window: the game's own copy, the host touches nothing */
    memcpy(before, A64_MEM, WINDOW);
    memset(a64_dirty, 0, sizeof a64_dirty);
    const uint64_t out[][3] = {{WINDOW - 8, 0x100, 64}, {0x100, WINDOW - 8, 64}, {~0ull - 4, 0x100, 16}, {0x100, WINDOW, 1}};
    for (size_t i = 0; i < sizeof out / sizeof out[0]; i++)
        for (int f = MEMCPY; f <= MEMSET; f++) {
            Ctx d = {{0}};
            d.x[0] = out[i][0], d.x[1] = f == MEMSET ? 0 : out[i][1], d.x[2] = out[i][2];
            if (f == MEMSET && out[i][0] == 0x100) continue;   /* (memset has no source) */
            if (HOOK[f](&d) != 0) FAIL("%s(%#llx, %#llx, %llu) past the window: taken", NAME[f], (unsigned long long)d.x[0],
                                       (unsigned long long)d.x[1], (unsigned long long)d.x[2]);
        }
    if (memcmp(before, A64_MEM, WINDOW)) FAIL("a call past the window wrote guest memory");
    for (uint64_t p = 0; p < A64_DIRTY_PAGES; p++)
        if (a64_dirty[p]) FAIL("a call past the window marked page %#llx", (unsigned long long)p);
    copies();
    pieces();
    sets();
    compares();
    strings();
    if (logs != 1) FAIL("logged %d times", logs);
    if (polls == 0 || gated_calls == 0) FAIL("no pieces, or no call under a gate");
    /* the gated line: memset under its gate runs the lifted body, from it the host's */
    Ctx g = {{0}};
    g.x[0] = 0x300, g.x[1] = 0x11, g.x[2] = MEMSET_MIN - 1;
    f_memset_shaped(&g);
    if (g.x[0] != 0xdeadbeef) FAIL("the gated memset line called the host under its gate");
    g.x[0] = 0x300, g.x[1] = 0x11, g.x[2] = MEMSET_MIN;
    f_memset_shaped(&g);
    if (g.x[0] != 0x300 || A64_MEM[0x300 + MEMSET_MIN - 1] != 0x11) FAIL("the gated memset line did not call the host at its gate");
    return 0;
}
