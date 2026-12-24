/* The write marks' summary (rt/a64.h A64_DIRTY_SUM, host/rx_backend.c collect_sum) loses no mark and finds what
   collect_in finds.

   collect_in, the summary walk (collect_summary_wanted, marks_any, collect_sum), the host's callbacks, hos_mark_written
   (host/hos_mem.c) and hos_mark_written_here (host/hos.h, the game module's own hooks) are cut out of the source
   (cuts.toml) and compiled against rt/a64.h itself, its a64_config.h scaled to 65,536 pages (256 groups); built three
   times (tests.cmake): with the GPU page bitmap as the config ships it, without it (A64_MARK's two branches,
   FIXTURE_BITMAP), and the word walk alone (HOS_MARKS_VECTOR 0). Four writers: the C macro A64_MARK (both pages' groups),
   hos_mark_written and hos_mark_written_here (every group of a range), and the lifted code's mark as builder/crates/llvm
   `mark` writes it (the two pages' marks, then the first page's group's byte alone; the Rust tests check the IR). The
   checks:
   - the writers' order: A64_MARK's groups' bytes after its marks; each bulk writer's group's byte after the marks its
     window holds and before any later page's mark, every page marked, every group of the range set;
   - random marks by the four writers, random ranges (sorted and disjoint as the renderer gives them, aligned or not,
     short, sharing a page, near page 0 and the table's end, past the guest's end; and out of order, which takes
     collect_in's own walk): the summary walk's pages, their order and the marks it leaves are a plain walk's; after it
     every mark left has its group's byte set (or the group before's, for a group's first page); a second walk over every
     page finds exactly the marks left; each group the ranges met has its byte set after the walk only where its window
     holds a mark; every take (a group's byte, a page's mark) asks for acquire, and every writer's store for release;
   - a mark published in the middle of a walk (after each group's byte taken, after each page taken, and after each taken
     group's window read for marks left and found empty, in turn): taken in this walk or left for the next with its
     group's byte set, never lost and never taken twice; a group taken by one range, the next range sharing its page, and
     a mark published in the group before; a page marked before the walk and marked again right after its take: found
     once in the walk and once in the next;
   - (POSIX threads, and with the vector reader, as the word walk's plain loads beside atomic writers are a data race in
     C's memory model) five threads (three writers bumping a page's version before they mark it, two walks) for half a
     second: every page's latest version was read by a walk after a mark of it was taken, and no mark is left;
   - HOS_COLLECT_SUMMARY: on unset, off by the switches' one rule, logged once, its HOS_AB line; the host's two callbacks
     take the summary walk when it is on and collect_in when it is off.
   With no argument it runs the checks, then itself for each switch value (argv[1] "switch" or "switch-ab").
   The mutants (cuts.toml) are the twenty mutations the checks must catch. */
#define _POSIX_C_SOURCE 200112L
#define _GNU_SOURCE
#define _CRT_SECURE_NO_WARNINGS
/* (FIXTURE_THREADS 0: no threads, as on Windows, where the fixture's threads (POSIX's) are not built) */
#ifndef FIXTURE_THREADS
#ifdef _WIN32
#define FIXTURE_THREADS 0
#else
#define FIXTURE_THREADS 1
#endif
#endif
#if FIXTURE_THREADS
#include <pthread.h>
#include <unistd.h>
#endif
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
/* (rt/a64.h itself, its a64_config.h scaled: A64_DIRTY_PAGES 0x10000, A64_MARK_BITMAP FIXTURE_BITMAP) */
#if FIXTURE_BITMAP
#include "cut/summary_a64.inc"
#else
#include "cut/summary_a64_no_bitmap.inc"
#endif
#include "gpu/vk/compat/longshot_env.h"   /* (env_value_off: the switches' one rule) */

uint8_t a64_dirty[A64_DIRTY_BYTES];
uint8_t a64_gpu_pages[A64_DIRTY_PAGES / 8];
#define HOS_GUEST_SPACE (A64_DIRTY_PAGES << 12)
static uint64_t guest_size = A64_DIRTY_PAGES << 12;
static uint64_t hos_guest_size(void) { return guest_size; }
static int logged;
static char log_line[256];
void hos_log(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(log_line, sizeof log_line, fmt, ap);
    va_end(ap);
    logged++;
}
/* (FIXTURE_AB_FLIP set: the A/B's other side for every walk) */
static int hos_ab_value(const char *name, int normal) { (void)name; return getenv("FIXTURE_AB_FLIP") ? !normal : normal; }
/* (FIXTURE_AB_NAMES set: this run's A/B names the switch with that value, as host/hos_ab.c answers once its plan is
   taken) */
static int hos_ab_names(const char *name, int *value) {
    const char *v = getenv("FIXTURE_AB_NAMES");
    if (!v || strcmp(name, "HOS_COLLECT_SUMMARY")) return 0;
    if (value) *value = atoi(v);
    return 1;
}
#if defined(__APPLE__)
static void hos_posix_guest_watch_mark(void) {}   /* (host/posix/darwin_mem.c: the guest watch's marks, none here) */
#endif
void *hos_xrealloc(void *old, size_t size, const char *what);
void *hos_xmalloc(size_t size, const char *what) { return hos_xrealloc(NULL, size, what); }   /* (collect_in's list) */
void *hos_xrealloc(void *old, size_t size, const char *what) {
    void *p = realloc(old, size);
    if (!p) { printf("out of memory: %s\n", what); exit(2); }
    return p;
}

/* (a mark or a group's byte stored weaker than release: a walk on arm64 that takes the mark may read the page's data from
   before the store it marks, and the group's byte set after it then points the next walk at a mark already taken; x86
   would not show it, so the order every writer asks for is checked as it is asked, as the takes' is below. Byte stores
   into the table, by every writer cut in below and A64_MARK where it is used) */
static int weak_mark;
static int store_log_on;   /* (writers_order: the table's indices stored to, in order) */
static size_t store_log_n;
static uint32_t store_log[4096];
static inline void seam_store(uint8_t *m, uint8_t v, int o) {
    if (v && m >= a64_dirty && m < a64_dirty + A64_DIRTY_BYTES && o != __ATOMIC_RELEASE && o != __ATOMIC_SEQ_CST) weak_mark = 1;
    if (store_log_on && v && m >= a64_dirty && m < a64_dirty + A64_DIRTY_BYTES && store_log_n < 4096)
        store_log[store_log_n++] = (uint32_t)(m - a64_dirty);
    __atomic_store_n(m, v, __ATOMIC_RELEASE);
}
#define __atomic_store_n(m, v, o) \
    _Generic((m), uint8_t *: seam_store((uint8_t *)(m), (uint8_t)(v), (o)), default: __atomic_store_n((m), (v), (o)))

/* hos_mark_written, as host/hos_mem.c has it, and hos_mark_written_here, as host/hos.h has it for the game module's
   own hooks */
#include "cut/summary_mark_written.inc"
#include "cut/summary_mark_here.inc"
static void host_mark(uint64_t guest, uint64_t n) { hos_mark_written((const uint8_t *)A64_MEM + guest, n); }
static void host_mark_here(uint64_t guest, uint64_t n) { hos_mark_written_here((const uint8_t *)A64_MEM + guest, n); }

/* the lifted code's mark, as builder/crates/llvm `mark` writes it: the marks of its first and last pages, then the byte of
   the first page's group alone, release stores in that order */
static void lifted_mark(uint64_t a, uint64_t n) {
    const uint64_t first = A64_DIRTY_AT(a), last = A64_DIRTY_AT(a + n - 1);
    __atomic_store_n(&A64_DIRTY[first], 1, __ATOMIC_RELEASE);
    __atomic_store_n(&A64_DIRTY[last], 1, __ATOMIC_RELEASE);
    __atomic_store_n(&A64_DIRTY[A64_DIRTY_PAGES + (first >> A64_DIRTY_SUM_SHIFT)], 1, __ATOMIC_RELEASE);
}

/* the seams: after the seam_k-th group byte taken (kind 1) or page taken (kind 0), a mark published at seam_page by the
   lifted code's mark (what a store on another thread does at that point of the walk); kind 2, after the seam_k-th
   taken group's window read for marks left and found empty, a mark published in that window (below the summary walk's
   cut: a walk that cleared a byte only once it found the window empty would strand it); kind 3, after the seam_k-th page
   taken, that page marked again (a walk that gave a page a part twice would take it twice) */
static int seam_kind = -1, seam_k, seam_n;
static uint64_t seam_page;
static uint64_t seam_published;   /* (kinds 2 and 3: the page it published; ~0: none) */
static uint8_t base[A64_DIRTY_BYTES];   /* (the seams' marks before the walk) */
/* (a take weaker than acquire: the marks and the data a page's take makes visible would not be ordered after it on arm64;
   x86 would not show it, so the order the walk asks for is checked as it is asked) */
static int weak_take;
static inline void seam_order(int o) {
    if (o != __ATOMIC_ACQUIRE && o != __ATOMIC_ACQ_REL && o != __ATOMIC_SEQ_CST) weak_take = 1;
}
static inline uint8_t seam_exchange(uint8_t *m, uint8_t v, int o) {
    seam_order(o);
    const uint8_t old = __atomic_exchange_n(m, v, __ATOMIC_ACQUIRE);
    if (old && seam_kind == 0 && ++seam_n == seam_k) lifted_mark(seam_page << 12 | 0x10, 8);
    if (old && seam_kind == 3 && ++seam_n == seam_k) {
        seam_published = (uint64_t)(m - a64_dirty);
        lifted_mark(seam_published << 12 | 0x10, 8);
    }
    return old;
}
static inline uint8_t seam_fetch_and(uint8_t *m, uint8_t v, int o) {
    seam_order(o);
    const uint8_t old = __atomic_fetch_and(m, v, __ATOMIC_ACQUIRE);
    if (old && seam_kind == 1 && ++seam_n == seam_k) lifted_mark(seam_page << 12 | 0x10, 8);
    return old;
}

#define __atomic_exchange_n(m, v, o) seam_exchange((m), (v), (o))
#define __atomic_fetch_and(m, v, o) seam_fetch_and((m), (v), (o))
#include "cut/marks_clear_256.inc"
#include "cut/marks_vector.inc"
#include "cut/marks_collect_in.inc"
#include "cut/summary_walk.inc"
/* (seam kind 2, between marks_any and collect_sum: after the seam_k-th taken group's window is found empty, a mark
   published in it, at a page with no mark before the walk) */
static inline int seam_marks_any(uint64_t p, uint64_t p1) {
    const int any = marks_any(p, p1);
    if (!any && seam_kind == 2 && ++seam_n == seam_k)
        for (uint64_t i = 0; i < p1 - p; i++) {
            const uint64_t q = p + (seam_page + i) % (p1 - p);
            if (!base[q]) { seam_published = q; lifted_mark(q << 12 | 0x10, 8); break; }
        }
    return any;
}
#define marks_any seam_marks_any
#ifndef YieldProcessor
#define YieldProcessor() ((void)0)   /* (collect_sum's wait for another walk: <windows.h>'s pause) */
#endif
#include "cut/summary_collect_sum.inc"
#undef marks_any
/* (the host's callbacks, as rx_backend.c has them: the GPU's ranges here one, pages [0, 64)) */
static int hos_gpu_guest_ranges(uint64_t (*r)[2], int max) {
    (void)max;
    r[0][0] = 0, r[0][1] = 64ull << 12;
    return 1;
}
#include "cut/summary_callbacks.inc"
#undef __atomic_exchange_n
#undef __atomic_fetch_and

static uint64_t rng = 0x9E3779B97F4A7C15ull;
static uint64_t rnd(void) {
    rng ^= rng << 13, rng ^= rng >> 7, rng ^= rng << 17;
    return rng;
}
static int bad;
#define FAIL(...) do { printf(__VA_ARGS__); printf("\n"); bad = 1; return; } while (0)

/* (the plain walk: every page of every range, in order, over a copy of the marks) */
static size_t plain(const uint64_t (*ranges)[2], int n, uint8_t *left, uint32_t *out) {
    size_t k = 0;
    for (int r = 0; r < n; r++) {
        const uint64_t hi = ranges[r][1] < guest_size ? ranges[r][1] : guest_size;
        uint64_t p1 = (hi + 4095) >> 12;
        if (p1 > A64_DIRTY_PAGES) p1 = A64_DIRTY_PAGES;
        for (uint64_t p = ranges[r][0] >> 12; p < p1; p++)
            if (left[p]) left[p] = 0, out[k++] = (uint32_t)p;
    }
    return k;
}
/* (a page's mark covered: its group's byte set, or the group before's for a group's first page) */
static int covered(uint64_t p) {
    const uint64_t c = p >> A64_DIRTY_SUM_SHIFT;
    return a64_dirty[A64_DIRTY_PAGES + c] || (!(p & ((1u << A64_DIRTY_SUM_SHIFT) - 1)) && c && a64_dirty[A64_DIRTY_PAGES + c - 1]);
}
/* (every mark set covered) */
static int64_t uncovered(void) {
    for (uint64_t p = 0; p < A64_DIRTY_PAGES; p++)
        if (a64_dirty[p] && !covered(p)) return (int64_t)p;
    return -1;
}
static uint8_t left[A64_DIRTY_PAGES];
static uint32_t expect[A64_DIRTY_PAGES], got[A64_DIRTY_PAGES];
static uint64_t ranges[64][2];
#define CR ((const uint64_t (*)[2])ranges)
static int64_t walk(const uint64_t (*r)[2], int n, uint32_t *out) {
    uint32_t *pages = 0;
    const int64_t k = collect_sum(r, n, &pages);
    if (k > 0 && out) memcpy(out, pages, (size_t)k * sizeof *out);
    free(pages);
    return k;
}
/* (a store of up to 4 KB by one of the four writers, as the game's would be) */
static void write_one(uint64_t page, int how) {
    const uint64_t a = page << 12 | (rnd() & 4095), n = 1 + (how == 2 ? rnd() % 4096 : rnd() % 16);
    if (a + n > A64_DIRTY_PAGES << 12) return;
    if (how == 0) A64_MARK(a, n);
    else if (how == 1) host_mark(a, (rnd() % 3 ? n : n + (rnd() % 64) * 4096));
    else if (how == 3) host_mark_here(a, (rnd() % 3 ? n : n + (rnd() % 64) * 4096));
    else lifted_mark(a, n);
}

static void random_rounds(void) {
    for (int round = 0; round < 3000 && !bad; round++) {
        memset(a64_dirty, 0, sizeof a64_dirty);
        const int density = round % 8;
        const uint64_t count = density == 0 ? 0 : (1ull << (density * 2 - 1));
        for (uint64_t i = 0; i < count; i++) {
            uint64_t page = rnd() % A64_DIRTY_PAGES;
            if (round % 6 == 1) page = (page & ~0xffull) | (rnd() % 2 ? 0xff : 0);   /* (at a group's edge) */
            write_one(page, (int)(rnd() % 4));
        }
        if (round % 9 == 4)   /* (bytes set with no mark: a group read for nothing, harmless) */
            for (int i = 0; i < 20; i++) a64_dirty[A64_DIRTY_PAGES + rnd() % A64_DIRTY_SUMS] = 1;
        guest_size = round % 7 == 3 ? (rnd() % A64_DIRTY_PAGES) << 12 | (rnd() & 4095) : A64_DIRTY_PAGES << 12;
        const int n = (int)(rnd() % 24);
        const int shape = round % 13;   /* (4: near page 0; 9: at the table's end; 11: out of order) */
        uint64_t at = shape == 4 ? rnd() % 70 : shape == 9 ? A64_DIRTY_PAGES - 1 - rnd() % 600 : rnd() % 4096;
        for (int r = 0; r < n; r++) {
            const uint64_t len = shape == 4 ? rnd() % 100 : round % 3 == 0 ? rnd() % 300 : rnd() % 9000;
            if (shape == 11) at = rnd() % A64_DIRTY_PAGES;
            ranges[r][0] = at << 12 | (round % 2 ? rnd() & 4095 : 0);
            ranges[r][1] = (at + len) << 12 | (round % 2 ? rnd() & 4095 : 0);
            if (ranges[r][1] < ranges[r][0]) ranges[r][1] = ranges[r][0];
            if (shape == 9 && r == n - 1) ranges[r][1] = (A64_DIRTY_PAGES + rnd() % 70) << 12;
            /* (the next range: after this one's end, sometimes in the same page, or a few pages on) */
            at = (ranges[r][1] >> 12) + (round % 5 == 2 ? 0 : rnd() % 400);
        }
        memcpy(left, a64_dirty, A64_DIRTY_PAGES);
        const size_t k = plain(CR, n, left, expect);
        const int64_t found = walk(CR, n, got);
        if ((size_t)found != k || (k && memcmp(got, expect, k * sizeof *got)))
            FAIL("round %d: the summary walk found %lld pages, the plain walk %zu, or other pages or in another order", round,
                 (long long)found, k);
        if (memcmp(a64_dirty, left, A64_DIRTY_PAGES)) FAIL("round %d: the summary walk left other marks than the plain walk", round);
        const int64_t u = uncovered();
        if (u >= 0) FAIL("round %d: page %lld's mark left with no group byte: the next walk would not find it", round, (long long)u);
        if (weak_take) FAIL("round %d: a group's byte or a page's mark taken with an order weaker than acquire", round);
        if (weak_mark) FAIL("round %d: a page's mark or a group's byte stored with an order weaker than release", round);
        int in_order = 1;   /* (ranges out of order, overlapping or reversed take collect_in's walk, which leaves the bytes) */
        for (int r = 0; r < n; r++) in_order &= ranges[r][1] >= ranges[r][0] && (!r || ranges[r][0] >= ranges[r - 1][1]);
        if (in_order && round % 9 != 4)   /* (and no byte set for nothing: each group the ranges met is decided) */
            for (int r = 0; r < n; r++) {
                const uint64_t hi = ranges[r][1] < guest_size ? ranges[r][1] : guest_size;
                uint64_t p1 = (hi + 4095) >> 12;
                if (p1 > A64_DIRTY_PAGES) p1 = A64_DIRTY_PAGES;
                for (uint64_t p = ranges[r][0] >> 12; p < p1; p++) {
                    const uint64_t c = p >> A64_DIRTY_SUM_SHIFT, w0 = c << A64_DIRTY_SUM_SHIFT;
                    const uint64_t w1 = w0 + 257 < A64_DIRTY_PAGES ? w0 + 257 : A64_DIRTY_PAGES;
                    int any = 0;
                    for (uint64_t q = w0; q < w1; q++) any |= a64_dirty[q];
                    if (a64_dirty[A64_DIRTY_PAGES + c] && !any)
                        FAIL("round %d: group %llu's byte left set with no mark in its window: the walk saves nothing", round,
                             (unsigned long long)c);
                }
            }
        /* (then the whole table, as the collection after a capture) */
        const uint64_t all[1][2] = {{0, A64_DIRTY_PAGES << 12}};
        memcpy(left, a64_dirty, A64_DIRTY_PAGES);
        const size_t k2 = plain(all, 1, left, expect);
        const int64_t found2 = walk(all, 1, got);
        if ((size_t)found2 != k2 || (k2 && memcmp(got, expect, k2 * sizeof *got)))
            FAIL("round %d: the walk after it found %lld pages, %zu marks were left", round, (long long)found2, k2);
    }
    guest_size = A64_DIRTY_PAGES << 12;
    if (!bad) printf("random rounds: the summary walk finds the plain walk's pages and leaves its marks, each covered\n");
}

/* (a mark published at a seam of the walk: taken in it, or left for the next, once in all) */
static void seams(void) {
    long schedules = 0;
    for (int round = 0; round < 400 && !bad; round++) {
        memset(a64_dirty, 0, sizeof a64_dirty);
        const int n = 1 + (int)(rnd() % 3);
        uint64_t at = rnd() % 2000;
        for (int r = 0; r < n; r++) {
            const uint64_t len = 1 + rnd() % 900;
            ranges[r][0] = at << 12, ranges[r][1] = (at + len) << 12 | (rnd() % 2 ? 0x800 : 0);
            at = (ranges[r][1] >> 12) + (rnd() % 3 ? 0 : rnd() % 50);
        }
        const uint64_t lo = ranges[0][0] >> 12, hi = (ranges[n - 1][1] + 4095) >> 12;
        for (int i = 1 + (int)(rnd() % 8); i > 0; i--) write_one(lo + rnd() % (hi - lo), (int)(rnd() % 4));
        memcpy(base, a64_dirty, sizeof base);
        memcpy(left, a64_dirty, A64_DIRTY_PAGES);
        const size_t k = plain(CR, n, left, expect);
        for (int kind = 0; kind < 4; kind++) {
            for (int s = 1; s <= 12; s++) {
                uint64_t q = lo + rnd() % (hi - lo);
                if (s == 1) q = lo;
                if (kind < 2 && base[q]) continue;
                memcpy(a64_dirty, base, sizeof base);
                seam_kind = kind, seam_k = s, seam_n = 0, seam_page = q, seam_published = ~0ull;
                uint32_t *pages = 0;
                const int64_t n1 = collect_sum(CR, n, &pages);
                seam_kind = -1;
                if (kind >= 2) q = seam_published;   /* (the page it published: none if no window was found empty, or
                                                        fewer pages were taken) */
                const int published = seam_n >= s && q != ~0ull;
                if (published && a64_dirty[q] && !covered(q))
                    FAIL("seam %d after %d: page %llu published in the walk, its mark left with no group byte after it", kind, s,
                         (unsigned long long)q);
                int q1 = 0;
                size_t e = 0, kq = 0;   /* (kind 3: q was marked before the walk too; the plain walk's other pages compared) */
                for (size_t i = 0; kind == 3 && i < k; i++) kq += expect[i] == q;
                for (int64_t i = 0; i < n1; i++) {
                    if (pages[i] == q) { q1++; continue; }
                    while (kind == 3 && e < k && expect[e] == q) e++;
                    if (e >= k || pages[i] != expect[e]) { free(pages); FAIL("seam %d after %d: a page found out of the plain walk's order", kind, s); }
                    e++;
                }
                free(pages);
                while (kind == 3 && e < k && expect[e] == q) e++;
                if (e != k) FAIL("seam %d after %d (page %llu): %zu of the %zu pages marked before the walk found", kind, s,
                                 (unsigned long long)q, e - kq, k - kq);
                pages = 0;
                const int64_t n2 = collect_sum(CR, n, &pages);
                int q2 = 0;
                for (int64_t i = 0; i < n2; i++) q2 += pages[i] == q;
                const int other = n2 - q2;
                free(pages);
                int in_range = 0;
                for (int r = 0; r < n; r++)
                    in_range += q >= ranges[r][0] >> 12 && q < (ranges[r][1] + 4095) >> 12;
                if (kind == 3) {   /* (a page in one range: walked once, so its new mark is the next walk's) */
                    if (published && in_range == 1 && (q1 != 1 || q2 != 1))
                        FAIL("seam 3 after %d: page %llu, taken and marked again in the walk, found %d times in it and %d in the "
                             "next (once each)", s, (unsigned long long)q, q1, q2);
                } else {
                    if (published && in_range && q1 + q2 != 1)
                        FAIL("seam %d after %d: page %llu published in the walk, found %d times in it and %d in the next", kind,
                             s, (unsigned long long)q, q1, q2);
                    if (!(published && in_range) && q1 + q2)
                        FAIL("seam %d after %d: page %llu found, not published in the ranges", kind, s, (unsigned long long)q);
                }
                if (other) FAIL("seam %d after %d: the next walk found %d pages no one marked", kind, s, other);
                schedules++;
            }
        }
    }
    /* (one range takes groups c and c + 1 and ends at c + 1's first page; the next starts there; a mark marked before the
       walk lies in the next range's part of c + 1; after c + 1's byte is taken, a store marks a page of c: the next range
       must still walk its part of c + 1) */
    if (!bad) {
        memset(a64_dirty, 0, sizeof a64_dirty);
        const uint64_t c = 10, edge = (c + 1) << A64_DIRTY_SUM_SHIFT;
        ranges[0][0] = (c << A64_DIRTY_SUM_SHIFT) << 12, ranges[0][1] = edge << 12 | 0x100;   /* (into the edge page) */
        ranges[1][0] = edge << 12 | 0x200, ranges[1][1] = (edge + 300) << 12;
        lifted_mark((c << A64_DIRTY_SUM_SHIFT | 5) << 12, 8);   /* (group c) */
        lifted_mark((edge + 2) << 12, 8);                       /* (group c + 1) */
        lifted_mark((edge + 50) << 12, 8);                      /* (group c + 1, the next range's) */
        seam_kind = 1, seam_k = 2, seam_n = 0, seam_page = (c << A64_DIRTY_SUM_SHIFT) + 9;
        uint32_t *pages = 0;
        const int64_t n1 = collect_sum(CR, 2, &pages);
        seam_kind = -1;
        int found50 = 0;
        for (int64_t i = 0; i < n1; i++) found50 |= pages[i] == edge + 50;
        free(pages);
        if (!found50) FAIL("a group shared by two ranges, a store in the group before it: page %llu, marked before the walk, "
                           "not found", (unsigned long long)(edge + 50));
    }
    /* (one range over groups c and c + 1, both taken: c's window ends at c + 1's first page, where c + 1's begins; that
       page, marked before the walk, is marked again right after its take: walked once, it is found once in this walk and
       once in the next) */
    if (!bad) {
        memset(a64_dirty, 0, sizeof a64_dirty);
        const uint64_t c = 20, edge = (c + 1) << A64_DIRTY_SUM_SHIFT;
        ranges[0][0] = (c << A64_DIRTY_SUM_SHIFT) << 12, ranges[0][1] = (edge + 100) << 12;
        lifted_mark((c << A64_DIRTY_SUM_SHIFT | 5) << 12, 8);   /* (group c) */
        lifted_mark(edge << 12, 8);                             /* (group c + 1's first page) */
        seam_kind = 3, seam_k = 2, seam_n = 0, seam_published = ~0ull;
        uint32_t *pages = 0;
        const int64_t n1 = collect_sum(CR, 1, &pages);
        seam_kind = -1;
        int q1 = 0, q2 = 0;
        for (int64_t i = 0; i < n1; i++) q1 += pages[i] == edge;
        free(pages);
        pages = 0;
        const int64_t n2 = collect_sum(CR, 1, &pages);
        for (int64_t i = 0; i < n2; i++) q2 += pages[i] == edge;
        free(pages);
        if (seam_published != edge || q1 != 1 || q2 != 1)
            FAIL("the page two groups' windows share (page %llu), marked again after its take: found %d times in the walk and "
                 "%d in the next (once each)", (unsigned long long)edge, q1, q2);
        schedules++;
    }
    if (!bad) printf("seams: %ld schedules, a mark published in a walk taken in it or in the next, once\n", schedules);
}

/* (five threads: three writers that bump a page's version and then mark it, two walks; after the writers stop and two
   last walks, every page's latest version was read after a mark of it was taken, and no mark of the walked pages is left.
   It checks what the GPU needs, the latest data read, with the real atomics: a walk that cleared a mark and did not report
   the page passes it where another walk read that page's newer version through an older mark, so a page's report is
   checked by the single-threaded rounds and the seams, against a plain walk) */
static uint32_t version[A64_DIRTY_PAGES], seen[A64_DIRTY_PAGES];
/* the bulk writers' order, range by range: each group's byte stored after the marks of the range's pages its window holds
   (up to the next group's first page) and before any later page's mark. A walk that takes a group's byte sees every mark
   stored before it; a later page's mark among them, which the window does not read, would be left for no walk to find
   while the writer is between the two (sol round 7: pages 255-257, group 0's byte published, group 1's not yet). And
   every page of the range marked, with a byte after its mark whose window holds it */
static void writers_order(void) {
    static const uint64_t cases[][2] = {{255, 257}, {200, 256}, {256, 256}, {0, 600}, {511, 513}, {767, 1030}, {5, 5},
                                        {A64_DIRTY_PAGES - 300, A64_DIRTY_PAGES - 1}};
    const uint64_t w = (uint64_t)1 << A64_DIRTY_SUM_SHIFT;
    /* (A64_MARK: its groups' bytes after its marks, on pages of two groups) */
    memset(a64_dirty, 0, sizeof a64_dirty);
    store_log_n = 0, store_log_on = 1;
    A64_MARK(255ull << 12 | 0xff8, 16);
    store_log_on = 0;
    for (size_t i = 0, sums = 0; i < store_log_n; i++) {
        if (store_log[i] >= A64_DIRTY_PAGES) sums++;
        else if (sums) FAIL("writers: A64_MARK stored page %u's mark after a group's byte", store_log[i]);
        if (i + 1 == store_log_n && (sums == 0 || store_log_n - sums != 2))
            FAIL("writers: A64_MARK stored %zu marks and %zu groups' bytes (2 and 1 or 2)", (size_t)(store_log_n - sums), (size_t)sums);
    }
    for (int writer = 0; writer < 2; writer++)
        for (size_t c = 0; c < sizeof cases / sizeof *cases; c++) {
            const uint64_t p0 = cases[c][0], p1 = cases[c][1];
            const char *name = writer ? "hos_mark_written_here" : "hos_mark_written";
            memset(a64_dirty, 0, sizeof a64_dirty);
            store_log_n = 0, store_log_on = 1;
            (writer ? host_mark_here : host_mark)(p0 << 12, ((p1 - p0) << 12) + 4096);
            store_log_on = 0;
            for (size_t i = 0; i < store_log_n; i++) {
                if (store_log[i] < A64_DIRTY_PAGES) continue;
                const uint64_t g = store_log[i] - A64_DIRTY_PAGES, w0 = g * w, w1 = w0 + w;   /* (its window: w0..w1) */
                for (size_t j = 0; j < i; j++)
                    if (store_log[j] < A64_DIRTY_PAGES && store_log[j] > w1)
                        FAIL("writers: %s over pages %llu..%llu: group %llu's byte stored after page %u's mark, past its "
                             "window: a walk that takes the byte sees a mark it does not read", name, (unsigned long long)p0,
                             (unsigned long long)p1, (unsigned long long)g, store_log[j]);
                for (uint64_t q = p0 > w0 ? p0 : w0; q <= (p1 < w1 ? p1 : w1); q++) {
                    int before = 0;
                    for (size_t j = 0; j < i; j++) before |= store_log[j] == q;
                    if (!before)
                        FAIL("writers: %s over pages %llu..%llu: group %llu's byte stored before page %llu's mark, which its "
                             "window holds", name, (unsigned long long)p0, (unsigned long long)p1, (unsigned long long)g,
                             (unsigned long long)q);
                }
            }
            for (uint64_t q = p0; q <= p1; q++) {
                int marked = 0, after = 0;
                for (size_t i = 0; i < store_log_n; i++) {
                    if (store_log[i] == q) marked = 1;
                    else if (marked && store_log[i] >= A64_DIRTY_PAGES) {
                        const uint64_t w0 = (store_log[i] - A64_DIRTY_PAGES) * w;
                        after |= q >= w0 && q <= w0 + w;
                    }
                }
                if (!marked || !after)
                    FAIL("writers: %s over pages %llu..%llu: page %llu %s", name, (unsigned long long)p0, (unsigned long long)p1,
                         (unsigned long long)q, marked ? "marked with no group's byte after it whose window holds it" : "not marked");
            }
            /* (every group from the first page's to the last's, as A64_MARK sets its pages' groups: a range that ends on a
               group's first page sets that group's byte too, and host/libc_hooks compares the two writers' tables) */
            for (uint64_t g = p0 / w; g <= p1 / w; g++)
                if (!a64_dirty[A64_DIRTY_PAGES + g])
                    FAIL("writers: %s over pages %llu..%llu: group %llu's byte not set", name, (unsigned long long)p0,
                         (unsigned long long)p1, (unsigned long long)g);
        }
    memset(a64_dirty, 0, sizeof a64_dirty);
}

#if FIXTURE_THREADS
static int stop;
/* (a progress guard, not a proof of the interleavings (the seams test those, one by one): a writer's writes made while
   a walker was in its walk's span, a walker's walks that found pages and had such writes made in that span; both before
   stop) */
static long writes_made[3], walks_made[2], walking, writes_beside;
static uint64_t writer_seed[3] = {1, 2, 3};
static void *writer(void *arg) {
    long *made = &writes_made[*(uint64_t *)arg - 1];
    uint64_t s = *(uint64_t *)arg * 0x9E3779B97F4A7C15ull | 1;
    while (!__atomic_load_n(&stop, __ATOMIC_RELAXED)) {
        s ^= s << 13, s ^= s >> 7, s ^= s << 17;
        const uint64_t page = (s >> 8) % 8192;
        __atomic_fetch_add(&version[page], 1, __ATOMIC_RELAXED);
        if (s & 1) lifted_mark(page << 12 | (s & 0xff0), 8 + ((s >> 3) & 4095));
        else if (s & 2) host_mark(page << 12, 1 + ((s >> 5) & 8191));
        else host_mark_here(page << 12, 1 + ((s >> 5) & 8191));
        if (!__atomic_load_n(&stop, __ATOMIC_RELAXED) && __atomic_load_n(&walking, __ATOMIC_SEQ_CST)) {
            __atomic_fetch_add(made, 1, __ATOMIC_RELAXED);
            __atomic_fetch_add(&writes_beside, 1, __ATOMIC_SEQ_CST);
        }
    }
    return 0;
}
static int64_t take_all(const uint64_t (*r)[2], int n) {
    uint32_t *pages = 0;
    const int64_t k = collect_sum(r, n, &pages);
    for (int64_t i = 0; i < k; i++) {
        const uint32_t v = __atomic_load_n(&version[pages[i]], __ATOMIC_RELAXED);
        uint32_t s = __atomic_load_n(&seen[pages[i]], __ATOMIC_RELAXED);
        while (v > s && !__atomic_compare_exchange_n(&seen[pages[i]], &s, v, 1, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {
        }
    }
    free(pages);
    return k;
}
static void *walker(void *arg) {
    static const uint64_t parts[3][2] = {{0, 900ull << 12}, {(900ull << 12) | 0x800, 3000ull << 12}, {3100ull << 12, 8192ull << 12}};
    const uint64_t all[1][2] = {{0, 8192ull << 12}};
    const int capture = *(int *)arg;
    while (!__atomic_load_n(&stop, __ATOMIC_RELAXED)) {
        __atomic_fetch_add(&walking, 1, __ATOMIC_SEQ_CST);
        const long w0 = __atomic_load_n(&writes_beside, __ATOMIC_SEQ_CST);
        const int64_t k = capture ? take_all(parts, 3) : take_all(all, 1);
        const long w1 = __atomic_load_n(&writes_beside, __ATOMIC_SEQ_CST);
        __atomic_fetch_sub(&walking, 1, __ATOMIC_SEQ_CST);
        if (k > 0 && w1 > w0 && !__atomic_load_n(&stop, __ATOMIC_RELAXED))
            __atomic_fetch_add(&walks_made[capture], 1, __ATOMIC_RELAXED);
    }
    return 0;
}
static void threads(void) {
    memset(a64_dirty, 0, sizeof a64_dirty);
    pthread_t w[3], s[2];
    static int kinds[2] = {1, 0};   /* (static: a thread started reads it whatever happens to this frame) */
    /* (a thread that did not start: the process ends here, the others running, with nothing of this frame freed) */
    for (int i = 0; i < 3; i++)
        if (pthread_create(&w[i], 0, writer, &writer_seed[i])) {
            printf("threads: writer %d did not start\n", i);
            fflush(stdout);
            _exit(1);
        }
    for (int i = 0; i < 2; i++)
        if (pthread_create(&s[i], 0, walker, &kinds[i])) {
            printf("threads: walker %d did not start\n", i);
            fflush(stdout);
            _exit(1);
        }
    /* (500 ms at least, then until the writers and both walkers have made progress side by side, up to 60 s: a thread
       held up past the stop would leave the checks below to the two serial walks) */
    struct timespec t = {0, 500000000}, tick = {0, 10000000};
    nanosleep(&t, 0);
    for (int i = 0; i < 6000 && (__atomic_load_n(&writes_made[0], __ATOMIC_RELAXED) < 3000 ||
                                 __atomic_load_n(&writes_made[1], __ATOMIC_RELAXED) < 3000 ||
                                 __atomic_load_n(&writes_made[2], __ATOMIC_RELAXED) < 3000 ||
                                 __atomic_load_n(&walks_made[0], __ATOMIC_RELAXED) < 20 ||
                                 __atomic_load_n(&walks_made[1], __ATOMIC_RELAXED) < 20); i++)
        nanosleep(&tick, 0);
    __atomic_store_n(&stop, 1, __ATOMIC_RELAXED);
    for (int i = 0; i < 3; i++) pthread_join(w[i], 0);
    for (int i = 0; i < 2; i++) pthread_join(s[i], 0);
    if (writes_made[0] < 3000 || writes_made[1] < 3000 || writes_made[2] < 3000 || walks_made[0] < 20 || walks_made[1] < 20)
        FAIL("threads: %ld, %ld and %ld writes, %ld and %ld walks while the others ran: not side by side", writes_made[0],
             writes_made[1], writes_made[2], walks_made[1], walks_made[0]);
    const uint64_t all[1][2] = {{0, 8192ull << 12}};
    take_all(all, 1);
    take_all(all, 1);
    for (uint64_t p = 0; p < 8192; p++)
        if (a64_dirty[p]) FAIL("threads: page %llu's mark left after the writers stopped and two walks of every page: its group's "
                               "byte was lost", (unsigned long long)p);
    long pages = 0;
    for (uint64_t p = 0; p < 8192; p++) {
        if (!version[p]) continue;
        pages++;
        /* (a host_mark of a range marks pages after its first: their versions were not bumped, so seen may run ahead) */
        if (seen[p] < version[p]) FAIL("threads: page %llu written up to version %u, the walks read %u", (unsigned long long)p,
                                       version[p], seen[p]);
    }
    printf("threads: %ld pages written by three threads beside two walks (%ld, %ld and %ld writes, %ld and %ld walks side by "
           "side), the latest of each read\n", pages, writes_made[0], writes_made[1], writes_made[2], walks_made[1], walks_made[0]);
}
#endif

/* (the host's two callbacks pick the walk by the switch: the summary walk takes the group's byte, collect_in leaves it) */
static int callbacks_pick(int on) {
    const uint64_t r[1][2] = {{0, 64ull << 12}};
    for (int which = 0; which < 2; which++) {
        memset(a64_dirty, 0, sizeof a64_dirty);
        lifted_mark(3ull << 12 | 0x10, 8);
        uint32_t *pages = 0;
        const int64_t n = which ? host_collect(&pages) : host_collect_in(r, 1, &pages);
        const int ok = n == 1 && pages[0] == 3 && !a64_dirty[3] && a64_dirty[A64_DIRTY_PAGES] == !on;
        free(pages);
        if (!ok) {
            printf("%s with HOS_COLLECT_SUMMARY %s: %lld pages, the group's byte %s\n", which ? "host_collect" : "host_collect_in",
                   on ? "on" : "off", (long long)n, a64_dirty[A64_DIRTY_PAGES] ? "left set" : "taken");
            return 0;
        }
    }
    return 1;
}

/* (host_mark_older's mark: every walk takes it, with bit 31; beside a store's mark, or under a later one, it is the store's) */
static int older_marks(void) {
    const uint64_t r[1][2] = {{0, 64ull << 12}}, at = 3ull << 12 | 0x10;
    for (int how = 0; how < 3; how++) {   /* (alone; after a store's; before one) */
        for (int which = 0; which < 2; which++) {
            memset(a64_dirty, 0, sizeof a64_dirty);
            if (how == 1) lifted_mark(at, 8);
            host_mark_older((const uint8_t *)A64_MEM + at);
            if (how == 2) lifted_mark(at, 8);
            const int seen = host_page_written(3), none = host_page_written(4);
            uint32_t *pages = 0;
            const int64_t n = which ? host_collect(&pages) : host_collect_in(r, 1, &pages);
            const uint32_t got = n == 1 ? pages[0] : 0;
            free(pages);
            if (got != (how ? 3u : 3u | 1u << 31) || (how ? !(seen & 1) : seen != 2) || none || a64_dirty[3]) {
                printf("an older mark %s: %lld pages, page %08x, its mark %d\n",
                       how == 0 ? "alone" : how == 1 ? "after a store's" : "before a store's", (long long)n, got, seen);
                return 0;
            }
        }
    }
    return 1;
}

#ifdef _WIN32
__declspec(dllimport) int __stdcall SetEnvironmentVariableA(const char *name, const char *value);
/* (_putenv_s removes a variable given "": the process's block is set to "" too, so the run below sees it set and empty) */
static void put(const char *n, const char *v) {
    _putenv_s(n, v ? v : "");
    if (v && !*v) SetEnvironmentVariableA(n, "");
}
#else
static void put(const char *n, const char *v) { if (v) setenv(n, v, 1); else unsetenv(n); }
#endif
static int checks(void);
static int self_run(const char *me);
int main(int argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "all";
    memset(a64_gpu_pages, 0xff, sizeof a64_gpu_pages);   /* (every page the GPU's: every store marks) */
    if (!strcmp(mode, "all")) {
        /* (the switch unset: on, as the checks expect; no fixture switch from outside, nor the walks' own switches, which
           choose the reader the checks exercise) */
        static const char *const clear[] = {"HOS_COLLECT_SUMMARY", "HOS_COLLECT_VECTOR", "HOS_COLLECT_WIDE", "HOS_AB",
                                            "FIXTURE_AB_FLIP", "FIXTURE_AB_NAMES"};
        for (size_t i = 0; i < sizeof clear / sizeof *clear; i++) put(clear[i], NULL);
        const int failed = checks();
        return failed ? failed : self_run(argv[0]);
    }
    if (!strcmp(mode, "switch")) {   /* (the switch, as the environment sets it; argv[2]: 1 if it must be on) */
        const int on = collect_summary_wanted(), again = collect_summary_wanted();
        const char *want = argv[2][0] == '1' ? "mem: the write marks' summary: a group of 256 marks read where its byte is set"
                                             : "mem: the write marks' summary: off, every mark of the ranges read";
        if (on != (argv[2][0] == '1') || again != on || logged != 1 || strncmp(log_line, want, strlen(want))) {
            printf("HOS_COLLECT_SUMMARY: %d, logged %d times: \"%s\"\n", on, logged, log_line);
            return 1;
        }
        return !callbacks_pick(on);
    }
    if (!strcmp(mode, "switch-ab")) {   /* (under HOS_AB; argv[2]: the walk's side, 1 the summary; argv[3]: 1 if the log
                                           names the A/B; argv[4]: the switch's normal value, 1 on) */
        const int on = collect_summary_wanted(), normal = argv[4][0] == '1';
        const char *said = normal ? "a group of 256 marks read where its byte is set" : "off, every mark of the ranges read";
        if (on != (argv[2][0] == '1') || logged != 1 || !strstr(log_line, said) ||
            !strstr(log_line, "HOS_AB alternates it between walks") != (argv[3][0] != '1')) {
            printf("HOS_COLLECT_SUMMARY under HOS_AB: %d, logged %d times: \"%s\"\n", on, logged, log_line);
            return 1;
        }
        return 0;
    }
    printf("unknown mode %s\n", mode);
    return 2;
}

static int checks(void) {
    writers_order();
    if (!bad) random_rounds();
    if (!bad) seams();
#if FIXTURE_THREADS && HOS_MARKS_VECTOR
    if (!bad) threads();
#else
    /* (no threads beside the walks: in a build without them (FIXTURE_THREADS 0), or for the word walk alone, which reads
       the marks with plain loads while the writers store them atomically, a data race in C's memory model, so nothing a
       test can rely on; the rounds and seams above are the checks of both) */
    if (!bad) printf("threads: not run (%s)\n", FIXTURE_THREADS ? "the word walk's plain loads" : "a build without the fixture's threads");
#endif
    if (!bad && (!callbacks_pick(1) || !older_marks())) bad = 1;
    return bad;
}

/* (the switch: each value in a run of its own, as it is read once) */
static int self_run(const char *me) {
    char cmd[4096];
    /* (the log names the A/B where its value is the other side: off normally and 1 in the A/B; not where the parser refused
       the plan (HOS_AB=HOS_COLLECT_SUMMARY=off: no A/B), nor where both sides are on (the A/B's value 1 over the default):
       HOS_COLLECT_SUMMARY, HOS_AB, FIXTURE_AB_FLIP, FIXTURE_AB_NAMES, the walk's side, the A/B named, the normal value) */
    static const char *const ab[3][7] = {{"0", "HOS_COLLECT_SUMMARY=1,1,0", "1", "1", "1", "1", "0"},
                                         {"0", "HOS_COLLECT_SUMMARY=off", NULL, NULL, "0", "0", "0"},
                                         {NULL, "HOS_COLLECT_SUMMARY=1", NULL, "1", "1", "0", "1"}};
    for (int i = 0; i < 3; i++) {
        put("HOS_COLLECT_SUMMARY", ab[i][0]), put("HOS_AB", ab[i][1]), put("FIXTURE_AB_FLIP", ab[i][2]),
            put("FIXTURE_AB_NAMES", ab[i][3]);
        snprintf(cmd, sizeof cmd, "\"%s\" switch-ab %s %s %s", me, ab[i][4], ab[i][5], ab[i][6]);
        if (system(cmd)) {
            printf("FAIL: HOS_COLLECT_SUMMARY=%s, HOS_AB=%s\n", ab[i][0] ? ab[i][0] : "(unset)", ab[i][1]);
            return 1;
        }
    }
    put("HOS_AB", NULL), put("FIXTURE_AB_FLIP", NULL), put("FIXTURE_AB_NAMES", NULL);
    printf("HOS_COLLECT_SUMMARY under HOS_AB: the first walk's log names the A/B where its value is the other side, and not "
           "where it was refused or both sides are the same\n");
    /* (the switches' one rule: unset on; empty, 0, false, off, no off, in any case and with spaces around) */
    static const char *const values[] = {NULL, "1", "on", "0", "off", "false", "no", " No ", ""};
    static const int on[] = {1, 1, 1, 0, 0, 0, 0, 0, 0};
    for (int i = 0; i < 9; i++) {
        put("HOS_COLLECT_SUMMARY", values[i]);
        snprintf(cmd, sizeof cmd, "\"%s\" switch %d", me, on[i]);
        if (system(cmd)) {
            printf("FAIL: HOS_COLLECT_SUMMARY=%s\n", values[i] ? values[i] : "(unset)");
            return 1;
        }
    }
    printf("HOS_COLLECT_SUMMARY: on unset, off by the switches' one rule, logged once\n");
    return 0;
}
