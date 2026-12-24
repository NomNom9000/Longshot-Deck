/* svc UnmapPhysicalMemory zeroes imported pages in place and marks them written; MapPhysicalMemory (when it maps) and
   SetHeapSize mark the pages mapped again or given back (host/hos_svc.c's cases, cut). */
#include "free_marks.h"
typedef size_t SIZE_T;
#define MEM_DECOMMIT 0x4000
#define R_OK 0
static int decommits, page_change_active, block_page_change;
static int hos_output_page_change_begin(uint64_t a, uint64_t n) {
    (void)a, (void)n;
    if (page_change_active) abort();
    if (block_page_change) return 0;
    return page_change_active = 1;
}
static void hos_output_page_change_end(void) {
    if (!page_change_active) abort();
    page_change_active = 0;
}
static int given_calls, given_back_arg, given_while_stale;
static uint64_t given_at, given_n;
static void hos_pages_mark_given_back(uint64_t a, uint64_t n, int back) {
    given_calls++, given_at = a, given_n = n, given_back_arg = back, given_while_stale = bytes_are(a, n, 0xAB);
}
static uint64_t hos_heap_size;
int hos_heap_size_fits(uint64_t size) { return size <= 0x10000; }
static int commit_ok = 1;
int hos_commit(uint64_t addr, uint64_t size) { (void)addr, (void)size; return commit_ok; }
static int hos_trace;
void hos_log(const char *fmt, ...) { (void)fmt; }
static int VirtualFree(void *p, SIZE_T n, int how) { (void)p, (void)n, (void)how; decommits++; return 1; }
static void svc(Ctx *c, int number) {
    switch (number) {
#include "cut/memory_svc_cases.inc"
    default:
        break;
    }
}
#define SVC(n, x0, x1) (c.x[0] = (x0), c.x[1] = (x1), svc(&c, n), c.x[0])
int main(void) {
    Ctx c = {{0}};
    const uint64_t a = WIN_BASE + 0x40000, n = 0x4000;
    stale(a, n);
    imported_answer = 1;
    CHECK(SVC(0x2D, a, n) == R_OK && decommits == 0 && bytes_are(a, n, 0));
    CHECK(marked_in(a, n) == 4 && marked_in_all() == 4 && !marked_before_write && !not_announced);
    CHECK(given_calls == 1 && given_at == a && given_n == n && given_back_arg == 1 && given_while_stale);

    stale(a, n);
    imported_answer = 0;
    CHECK(SVC(0x2D, a, n) == R_OK && decommits == 1 && bytes_are(a, n, 0xAB) && marked_in_all() == 0);
    CHECK(given_calls == 2 && given_back_arg == 1 && !page_change_active);

    block_page_change = 1;   /* (refused: nothing decommitted, zeroed, marked or given back) */
    CHECK(SVC(0x2D, a, n) == 0xCA01 && decommits == 1 && !page_change_active && bytes_are(a, n, 0xAB) && marked_in_all() == 0);
    block_page_change = 0;
    CHECK(SVC(0x2D, a, 0) == 0xCA01 && decommits == 1 && !page_change_active);
    CHECK(SVC(0x2D, 0x1000, n) == 0xCA01 && decommits == 1 && given_calls == 2);   /* (outside the guest window) */
    CHECK(SVC(0x2D, a + 1, 0xFFF) == 0xCC01);                                     /* (not whole pages, as Horizon) */
    CHECK(SVC(0x2D, a, 0x1800) == 0xCA01);
    CHECK(decommits == 1 && given_calls == 2 && bytes_are(a, n, 0xAB) && !page_change_active);

    /* MapPhysicalMemory: the pages mapped again are the game's; a map that failed maps none */
    commit_ok = 0;
    SVC(0x2C, a, n);
    CHECK(given_calls == 2 && !page_change_active);
    commit_ok = 1;
    CHECK(SVC(0x2C, a, n) == R_OK && given_calls == 3 && given_at == a && given_n == n && given_back_arg == 0);

    /* SetHeapSize: a smaller heap gives its tail back, a larger one maps it again */
    hos_heap_size = 0x8000;
    CHECK(SVC(0x01, 0, 0x2000) == R_OK && hos_heap_size == 0x2000);
    CHECK(given_calls == 4 && given_at == HOS_HEAP_BASE + 0x2000 && given_n == 0x6000 && given_back_arg == 1);
    CHECK(SVC(0x01, 0, 0x5000) == R_OK && hos_heap_size == 0x5000);
    CHECK(given_calls == 5 && given_at == HOS_HEAP_BASE + 0x2000 && given_n == 0x3000 && given_back_arg == 0);
    return 0;
}
