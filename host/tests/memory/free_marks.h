/* What free_marks_mem.c and free_marks_svc.c share: the window, the marks HOS_WRITTEN made, and the range checks. */
#include "gpu/vk/compat/longshot_env.h"
#include <stdio.h>
#include <stdlib.h>
#include "hos.h"
_Alignas(4096) uint8_t win[WIN_BYTES];
static uint8_t marks[WIN_PAGES];
static int marked_before_write;          /* (a page marked while it still held the bytes from before the free) */
static const void *announced;            /* (hos_writing's last range, none of it written yet) */
static size_t announced_n;
static int not_announced;                /* (more than a page written that was not) */
static int gave_calls, gave_stale = 1;   /* (marks of pages given back, each made while the bytes were the game's) */
void hos_writing(const void *p, size_t n) {
    announced = p, announced_n = n;
    if (n && !((const uint8_t *)p)[0] && !((const uint8_t *)p)[n - 1]) not_announced = 1;
}
void test_written(const void *p, size_t n) {
    if (n > 4096 && (p != announced || n != announced_n)) not_announced = 1;
    const uint64_t a = (uint64_t)((const uint8_t *)p - win);
    if (!n || (const uint8_t *)p < win || a >= WIN_BYTES) return;
    for (uint64_t q = a >> 12; q <= (a + n - 1) >> 12 && q < WIN_PAGES; q++) {
        marks[q] = 1;
        if (win[q << 12] || win[(q << 12) + 0xFFF]) marked_before_write = 1;
    }
}
static int imported_answer, imported_calls;
int rx_guest_imported(uint64_t lo, uint64_t hi) { (void)lo, (void)hi; imported_calls++; return imported_answer; }
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); return 1; } } while (0)
static void stale(uint64_t a, uint64_t n) {
    memset(GP(a), 0xAB, (size_t)n);
    memset(marks, 0, sizeof marks);
    marked_before_write = 0, announced = 0, not_announced = 0, gave_calls = 0, gave_stale = 1;
}
static int bytes_are(uint64_t a, uint64_t n, uint8_t v) {
    const uint8_t *p = (const uint8_t *)GP(a);
    for (uint64_t i = 0; i < n; i++) if (p[i] != v) return 0;
    return 1;
}
static int marked_in(uint64_t a, uint64_t n) {
    int k = 0;
    for (uint64_t q = (a - WIN_BASE) >> 12; q < (a + n - WIN_BASE) >> 12; q++) k += marks[q];
    return k;
}
#define marked_in_all() marked_in(WIN_BASE, WIN_BYTES)
