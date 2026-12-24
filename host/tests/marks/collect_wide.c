/* The write marks' collection (host/rx_backend.c collect_in) finds the same pages, in the same order, leaving the same marks,
   in the word walk and the vector walk built here (EXPECT_KIND 1 SSE2, 2 AVX2, 3 NEON; 0 none), against a plain walk,
   over random marks and ranges, with a producer's mark published mid-walk; the steps really taken; the walk logged once.
   With no argument it runs itself for each HOS_COLLECT_WIDE and HOS_COLLECT_VECTOR value. */
#define _POSIX_C_SOURCE 200112L
#define _CRT_SECURE_NO_WARNINGS   /* (Windows' CRT marks getenv and memcpy deprecated: before the first include, as the header's own is) */
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "gpu/vk/compat/longshot_env.h"   /* (env_value_off: the switches' one rule, as host/rx_backend.c includes it) */

#define A64_DIRTY_PAGES (1ull << 16)
static uint8_t a64_dirty[A64_DIRTY_PAGES];
#define A64_DIRTY a64_dirty   /* (rt/a64.h's name for the game module's marks, as the runtime reaches them) */
static uint64_t guest_size = A64_DIRTY_PAGES << 12;
static uint64_t hos_guest_size(void) { return guest_size; }
static int word_wide_calls, wide_calls, vector_calls, vector256_calls, logged;
static char log_line[256];
void hos_log(const char *fmt, ...) {   /* (not static: unused where the vector walk is not built) */
    va_list ap;
    va_start(ap, fmt);
    vsnprintf(log_line, sizeof log_line, fmt, ap);
    va_end(ap);
    logged++;
}
static int hos_ab_value(const char *name, int normal) { (void)name; return normal; }   /* (host/hos_ab.c: no A/B here) */
/* (host/mkw_glue.c: the host's fatal allocation path, which collect_in's list takes) */
static void *hos_xrealloc(void *old, size_t size, const char *what) {
    void *p = realloc(old, size);
    if (!p) { printf("out of memory: %s\n", what); exit(2); }
    return p;
}
static void *hos_xmalloc(size_t size, const char *what) { return hos_xrealloc(NULL, size, what); }

/* the seam: a producer's mark published while a page is taken. Both walks take a page with
   __atomic_exchange_n(&a64_dirty[p], 0, __ATOMIC_ACQUIRE); in the code cut out below that call is this function, which takes the
   page and then, after the seam_after-th page taken, sets the mark of seam_page (what a lifted store or HOS_WRITTEN does from
   another thread, at that point of the walk) */
static int seam_taken, seam_after = -1;
static uint64_t seam_page;
static inline uint8_t seam_exchange(uint8_t *m, uint8_t v) {
    const uint8_t old = __atomic_exchange_n(m, v, __ATOMIC_ACQUIRE);
    if (old && ++seam_taken == seam_after) a64_dirty[seam_page] = 1;
    return old;
}

/* the word walk: the source with the vector walk left out */
#define HOS_MARKS_VECTOR 0
#define marks_clear_256 word_marks_clear_256
#include "cut/marks_clear_256.inc"
#undef marks_clear_256
#define marks_clear_256(m) (word_wide_calls++, word_marks_clear_256(m))
#include "cut/marks_vector.inc"
#define collect_in word_collect_in
#define __atomic_exchange_n(m, v, o) seam_exchange((m), (v))
#include "cut/marks_collect_in.inc"
#undef collect_in
#undef marks_clear_256
#undef HOS_MARKS_VECTOR

/* the walk as built here */
#include "cut/marks_clear_256.inc"
#define marks_clear_256(m) (wide_calls++, marks_clear_256(m))
#include "cut/marks_vector.inc"
#if defined(HOS_MARKS_VECTOR) && HOS_MARKS_VECTOR
#define BUILT 1
#define marks_from(p, p1) (vector_calls++, marks_from(p, p1))
#define marks_vclear_256(m) (vector256_calls++, marks_vclear_256(m))
#else
#define BUILT 0
#endif
#include "cut/marks_collect_in.inc"
#undef marks_clear_256
#undef marks_from
#undef marks_vclear_256
#undef __atomic_exchange_n

static uint64_t rng = 0x9E3779B97F4A7C15ull;
static uint64_t rnd(void) {
    rng ^= rng << 13, rng ^= rng >> 7, rng ^= rng << 17;
    return rng;
}

/* (the plain walk: every page of every range, in order) */
static size_t plain(const uint64_t (*ranges)[2], int n, const uint8_t *marks, uint8_t *left, uint32_t *out) {
    size_t k = 0;
    memcpy(left, marks, A64_DIRTY_PAGES);
    for (int r = 0; r < n; r++) {
        const uint64_t hi = ranges[r][1] < guest_size ? ranges[r][1] : guest_size;
        if (ranges[r][0] >= hi) continue;   /* (an empty range consumes no mark, as collect_in's) */
        uint64_t p1 = (hi + 4095) >> 12;
        if (p1 > A64_DIRTY_PAGES) p1 = A64_DIRTY_PAGES;
        for (uint64_t p = ranges[r][0] >> 12; p < p1; p++)
            if (left[p]) out[k++] = (uint32_t)p | (left[p] & 1 ? 0 : 1u << 31), left[p] = 0;   /* (no store's mark: bit 31) */
    }
    return k;
}

typedef int64_t (*Walk)(const uint64_t (*)[2], int, uint32_t **);
static uint8_t marks[A64_DIRTY_PAGES], left[A64_DIRTY_PAGES], left_word[A64_DIRTY_PAGES];
static uint32_t expect[A64_DIRTY_PAGES], got_word[A64_DIRTY_PAGES], got[A64_DIRTY_PAGES];
/* (one walk over a copy of the marks: its pages kept in out, its marks left in a64_dirty) */
static int64_t walk(Walk w, const uint64_t (*ranges)[2], int n, uint32_t *out) {
    memcpy(a64_dirty, marks, sizeof marks);
    uint32_t *pages = 0;
    const int64_t k = w(ranges, n, &pages);
    if (k > 0) memcpy(out, pages, (size_t)k * sizeof *out);
    free(pages);
    return k;
}

static int run(int argc, char **argv) {
    const int want_wide = argc > 2 && argv[1][0] == '1', want_vector = argc > 2 && argv[2][0] == '1';
    static uint64_t ranges[64][2];
    const uint64_t (*cranges)[2] = (const uint64_t (*)[2])ranges;
#if BUILT
    printf("vector walk: built, %s\n", MARKS_LOADS);
#else
    printf("vector walk: not built\n");
#endif
    for (int round = 0; round < 416; round++) {   /* (every density, shape and edge case 16 times or more) */
        memset(marks, 0, sizeof marks);
        const int density = round % 8;   /* (0: no mark at all; then sparse to dense, some in clusters) */
        const uint64_t count = density == 0 ? 0 : (1ull << (density * 2));
        for (uint64_t i = 0; i < count; i++) {
            const uint64_t at = rnd() % A64_DIRTY_PAGES;
            marks[at] = (uint8_t)(1 + rnd() % 255);   /* (any value but 0 is a mark) */
            if (density == 5) marks[(at + 1) % A64_DIRTY_PAGES] = marks[(at + 255) % A64_DIRTY_PAGES] = 1;
        }
        if (round % 5 == 1) marks[255] = marks[256] = marks[511] = marks[A64_DIRTY_PAGES - 1] = 1;   /* (the steps' edges) */
        if (round % 19 == 3) {   /* (a dense run) */
            const uint64_t at = rnd() % A64_DIRTY_PAGES, len = 1 + rnd() % 3000;
            for (uint64_t i = 0; i < len && at + i < A64_DIRTY_PAGES; i++) marks[at + i] = 1;
        }
        guest_size = round % 7 == 3 ? (rnd() % A64_DIRTY_PAGES) << 12 | (rnd() & 4095) : A64_DIRTY_PAGES << 12;
        int n = (int)(rnd() % 12);
        const int shape = round % 13;   /* (4: near page 0; 9: at the array's end; 11: anywhere, overlapping) */
        uint64_t at = shape == 4 ? rnd() % 70 : shape == 9 ? A64_DIRTY_PAGES - 1 - rnd() % 400 : rnd() % 4096;
        for (int r = 0; r < n; r++) {   /* (sorted, disjoint, as hos_gpu_guest_ranges gives them, but for shape 11) */
            const uint64_t len = shape == 4 ? rnd() % 100 : round % 3 == 0 ? rnd() % 300 : rnd() % 40000;
            if (shape == 11) at = rnd() % A64_DIRTY_PAGES;
            ranges[r][0] = at << 12 | (round % 2 ? rnd() & 4095 : 0);
            ranges[r][1] = (at + len) << 12 | (round % 2 ? rnd() & 4095 : 0);
            if (ranges[r][1] < ranges[r][0]) ranges[r][1] = ranges[r][0];
            if (shape == 9 && r == n - 1) ranges[r][1] = rnd() % 2 ? A64_DIRTY_PAGES << 12 : (A64_DIRTY_PAGES + rnd() % 70) << 12;
            at += len + 1 + rnd() % 600;
            if (round % 11 == 7 && r == n - 1) ranges[r][1] = (A64_DIRTY_PAGES + 5000) << 12;   /* (past the array) */
        }
        if (round % 4 == 2) {   /* (marks just outside each range, and at its ends) */
            for (int r = 0; r < n; r++) {
                const uint64_t p0 = ranges[r][0] >> 12, p1 = (ranges[r][1] + 4095) >> 12;
                if (p0 > 0 && p0 - 1 < A64_DIRTY_PAGES) marks[p0 - 1] = 1;
                if (p0 < A64_DIRTY_PAGES) marks[p0] = 1;
                if (p1 > 0 && p1 - 1 < A64_DIRTY_PAGES) marks[p1 - 1] = 1;
                if (p1 < A64_DIRTY_PAGES) marks[p1] = 1;
            }
        }
        const size_t k = plain(cranges, n, marks, left, expect);
        const int64_t word = walk(word_collect_in, cranges, n, got_word);
        memcpy(left_word, a64_dirty, sizeof left_word);
        const int64_t built = walk(collect_in, cranges, n, got);
        if ((size_t)word != k || (k && memcmp(got_word, expect, k * sizeof *got_word)) || memcmp(left_word, left, sizeof left)) {
            printf("round %d: the word walk found %lld pages, %zu expected, or other pages, or left other marks\n", round, (long long)word, k);
            return 1;
        }
        if (built != word || (k && memcmp(got, got_word, k * sizeof *got))) {
            printf("round %d: the walk built here found %lld pages, the word walk %lld, or other pages or in another order\n",
                   round, (long long)built, (long long)word);
            return 1;
        }
        if (memcmp(a64_dirty, left_word, sizeof left_word)) {
            printf("round %d: the walk built here left other marks than the word walk\n", round);
            return 1;
        }
    }
    /* (a mark published while a page is taken, PR 936's review: every read that decides a page after the one just taken is made
       after it, so a page that lies after it is taken in this pass, and one that lies before it stays marked for the next; the
       word walk and the walk built here both, for random marks and ranges, the mark published after each page taken in turn.
       No mark is lost and none is taken twice) */
    {
        long schedules = 0;
        static uint32_t found[A64_DIRTY_PAGES], want[A64_DIRTY_PAGES];
        guest_size = A64_DIRTY_PAGES << 12;
        memset(a64_dirty, 0, sizeof a64_dirty);
        for (int which = 0; which < 2; which++) {   /* (the review's case: pages 1 and 63 marked in [1,65), page 2 published when page 1 is taken) */
            memset(marks, 0, sizeof marks);
            marks[1] = marks[63] = 1;
            ranges[0][0] = 1ull << 12, ranges[0][1] = 65ull << 12;
            memcpy(a64_dirty, marks, 2048);
            seam_taken = 0, seam_after = 1, seam_page = 2;
            uint32_t *pages = 0;
            const int64_t n = (which ? collect_in : word_collect_in)(cranges, 1, &pages);
            seam_after = -1;
            const int ok = n == 3 && pages[0] == 1 && pages[1] == 2 && pages[2] == 63 && !a64_dirty[1] && !a64_dirty[2] && !a64_dirty[63];
            free(pages);
            if (!ok) {
                printf("%s: pages 1 and 63 marked in [1,65), page 2 published when page 1 is taken: %lld pages found, 1, 2 and 63 expected, "
                       "page 2 %s\n", which ? "the walk built here" : "the word walk", (long long)n, a64_dirty[2] ? "left marked" : "not left marked");
                return 1;
            }
        }
        for (int round = 0; round < 150; round++) {   /* (ranges lie below page 1100: only the first 2048 marks are copied and checked) */
            memset(marks, 0, sizeof marks);
            const uint64_t lo = rnd() % 300, hi = lo + 1 + rnd() % 700;
            for (int i = 1 + (int)(rnd() % 6); i > 0; i--) marks[lo + rnd() % (hi - lo)] = 1;
            if (round % 3 == 0)
                for (uint64_t s = lo + rnd() % (hi - lo), i = 0; i < 24 && s + i < hi; i++) marks[s + i] = 1;
            ranges[0][0] = lo << 12, ranges[0][1] = hi << 12;
            uint64_t at[64];
            int nm = 0;
            for (uint64_t p = lo; p < hi && nm < 64; p++)
                if (marks[p]) at[nm++] = p;
            for (int j = 1; j <= nm; j++) {
                for (int c = 0; c < 9; c++) {
                    uint64_t q = c == 0 ? at[j - 1] + 1 : lo + rnd() % (hi - lo);
                    if (q >= hi || marks[q]) continue;
                    size_t w = 0;
                    for (int i = 0; i < nm; i++)
                        want[w++] = (uint32_t)at[i];
                    if (q > at[j - 1]) {   /* (after the page just taken: this pass takes it, in address order) */
                        size_t i = w++;
                        while (i && want[i - 1] > q) want[i] = want[i - 1], i--;
                        want[i] = (uint32_t)q;
                    }
                    for (int which = 0; which < 2; which++) {
                        memcpy(a64_dirty, marks, 2048);
                        seam_taken = 0, seam_after = j, seam_page = q;
                        uint32_t *pages = 0;
                        const int64_t n = (which ? collect_in : word_collect_in)(cranges, 1, &pages);
                        seam_after = -1;
                        if (n > 0) memcpy(found, pages, (size_t)n * sizeof *found);
                        free(pages);
                        int left_q = a64_dirty[q] != 0, left_other = 0;
                        for (uint64_t p = 0; p < 2048; p++)
                            if (a64_dirty[p] && p != q) left_other = 1;
                        if ((size_t)n != w || (w && memcmp(found, want, w * sizeof *found)) || left_other || left_q != (q < at[j - 1])) {
                            printf("%s: range [%llu,%llu), %d marks, page %llu published after page %llu was taken: %lld pages found, %zu "
                                   "expected, page %llu %s\n", which ? "the walk built here" : "the word walk", (unsigned long long)lo,
                                   (unsigned long long)hi, nm, (unsigned long long)q, (unsigned long long)at[j - 1], (long long)n, w,
                                   (unsigned long long)q, left_q ? "left marked" : "not left marked");
                            return 1;
                        }
                        schedules++;
                    }
                }
            }
        }
        printf("a mark published after each page taken: %ld schedules, both walks take it in the pass if it lies after the page, else leave it\n",
               schedules);
    }
    /* (the steps are taken: 4096 clear marks in 16 tests of 256 in the word walk and in the vector walk, none with a switch
       off; the vector walk's tests of 64 only where fewer than 256 are left) */
    memset(marks, 0, sizeof marks);
    guest_size = A64_DIRTY_PAGES << 12;
    ranges[0][0] = 0, ranges[0][1] = 4096ull << 12;
    word_wide_calls = wide_calls = vector_calls = vector256_calls = 0;
    if (walk(word_collect_in, cranges, 1, got_word) != 0) return 1;
    if (walk(collect_in, cranges, 1, got) != 0) return 1;
    const int vector_on = BUILT && want_vector;
    if (word_wide_calls != (want_wide ? 16 : 0) || wide_calls != (want_wide && !vector_on ? 16 : 0) ||
        vector256_calls != (vector_on ? 16 : 0) || vector_calls != 0) {
        printf("4096 clear marks: %d and %d word tests of 256, %d vector tests of 256, %d of 64\n", word_wide_calls, wide_calls,
               vector256_calls, vector_calls);
        return 1;
    }
    /* (from any page: 130 clear marks from page 5 in 3 vector tests of 64, the last one the 64 marks that end at page 135) */
    ranges[0][0] = 5ull << 12, ranges[0][1] = 135ull << 12;
    vector_calls = vector256_calls = 0;
    if (walk(collect_in, cranges, 1, got) != 0) return 1;
    if (vector_calls != (vector_on ? 3 : 0) || vector256_calls != 0) {
        printf("130 clear marks from page 5: %d vector tests of 64, %d of 256\n", vector_calls, vector256_calls);
        return 1;
    }
    /* (600 clear marks from page 5: two tests of 256 from pages 5 and 261, then 88 marks in two tests of 64) */
    ranges[0][0] = 5ull << 12, ranges[0][1] = 605ull << 12;
    vector_calls = vector256_calls = 0;
    if (walk(collect_in, cranges, 1, got) != 0) return 1;
    if (vector_calls != (vector_on ? 2 : 0) || vector256_calls != (vector_on ? 2 : 0)) {
        printf("600 clear marks from page 5: %d vector tests of 64, %d of 256\n", vector_calls, vector256_calls);
        return 1;
    }
    /* (one mark, page 300 of 1024: tests of 256 from pages 0 (clear) and 256 (the mark), a test of 64 from 256 that takes it,
       then tests of 256 from pages 301 and 557 (clear) and four of 64 for the last 211 marks) */
    ranges[0][0] = 0, ranges[0][1] = 1024ull << 12;
    memset(marks, 0, sizeof marks);
    marks[300] = 1;
    vector_calls = vector256_calls = 0;
    if (walk(collect_in, cranges, 1, got) != 1 || got[0] != 300) return 1;
    if (vector_calls != (vector_on ? 5 : 0) || vector256_calls != (vector_on ? 4 : 0)) {
        printf("one mark at page 300 of 1024: %d vector tests of 64, %d of 256\n", vector_calls, vector256_calls);
        return 1;
    }
    /* (and a dense run: 4096 set marks in 64 vector tests of 64, each window's marks taken from one read, after a test of
       256 that finds a mark for each of the 61 windows with 256 left) */
    ranges[0][0] = 0, ranges[0][1] = 4096ull << 12;
    memset(marks, 1, 4096);
    vector_calls = vector256_calls = 0;
    if (walk(collect_in, cranges, 1, got) != 4096) return 1;
    if (vector_calls != (vector_on ? 64 : 0) || vector256_calls != (vector_on ? 61 : 0)) {
        printf("4096 set marks: %d vector tests of 64, %d of 256\n", vector_calls, vector256_calls);
        return 1;
    }
    if (logged != BUILT) {
        printf("the walk was logged %d times\n", logged);
        return 1;
    }
#if BUILT
    /* (the line says which walk this run takes, and in which loads) */
    const char *said = want_vector ? "mem: the write marks' walk: 256 marks a test, else 64, in " MARKS_LOADS " (HOS_COLLECT_VECTOR=0"
                                   : "mem: the write marks' walk: word loads (HOS_COLLECT_VECTOR=0)";
    if (strncmp(log_line, said, strlen(said))) {
        printf("the walk's line: \"%s\", expected \"%s\"\n", log_line, said);
        return 1;
    }
#endif
    return 0;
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
int main(int argc, char **argv) {
    if (argc > 1) return run(argc, argv);
#if defined(__x86_64__) && defined(__AVX2__)
    __builtin_cpu_init();
    if (!__builtin_cpu_supports("avx2")) return puts("built; not run (this CPU has no AVX2)"), 0;
#endif
#if EXPECT_KIND && !BUILT
    return puts("no vector walk built"), 1;
#elif EXPECT_KIND
    static const char *const kinds[] = {"", "(SSE2)", "(AVX2)", "(NEON)"};
    if (!strstr(MARKS_LOADS, kinds[EXPECT_KIND])) return puts("the vector walk built is not the one expected"), 1;
#elif BUILT
    return puts("a vector walk is built on a CPU without one"), 1;
#endif
    /* (HOS_COLLECT_VECTOR: the switches' one rule, unset on, off/false/no/0/empty off in any case; HOS_COLLECT_WIDE: a leading 0) */
    static const char *const vector[] = {NULL, "1", "0", "off", "false", "no", "OFF", " No ", "", "on", "yes", "2"};
    static const int vector_on[] = {1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1};
    int failed = 0;
    for (int v = 0; v < 12; v++)
        for (int w = 0; w < 2; w++) {
            put("HOS_COLLECT_WIDE", w ? "0" : NULL);
            put("HOS_COLLECT_VECTOR", vector[v]);
            char cmd[4096];
            snprintf(cmd, sizeof cmd, "\"%s\" %d %d", argv[0], !w, vector_on[v]);
            if (system(cmd)) printf("FAIL: HOS_COLLECT_WIDE=%s HOS_COLLECT_VECTOR=%s\n", w ? "0" : "(unset)", vector[v] ? vector[v] : "(unset)"), failed = 1;
        }
    return failed;
}
