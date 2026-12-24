/* Pages the host zeroes at a free are marked written when the renderer imported them, else handed back unmarked
   (host/hos_mem.c, whole, over stub/hos.h): FreeMemoryPages, a freed region, a smaller heap; pages given back are known
   as such (marked before the zeros) until mapped again; hos_mem_region, the control bridge's bound, on a region's edges. */
#include "free_marks.h"
#include <stdarg.h>
const uint64_t hos_image_base = 0x80000000ULL, hos_image_end = 0x80001000ULL;
static int discards;
int hos_posix_guest_discard(void *p, size_t n) { (void)p, (void)n; discards++; return 0; }
int hos_commit(uint64_t addr, uint64_t size) { (void)addr, (void)size; return 1; }
void hos_log(const char *fmt, ...) { (void)fmt; }
void hos_fatal(Ctx *c, const char *fmt, ...) { (void)c; fprintf(stderr, "FAIL: hos_fatal: %s\n", fmt); exit(1); }
int64_t hos_now_ns(void) { return 0; }
static int cores_away;
int hos_vcore_away(void) { cores_away++; return 1; }
void hos_vcore_back(void) { cores_away--; }
const char hos_main_build_id[] = "test";
uint32_t hos_output_size(int height) { return height ? 720 : 1280; }
static void test_given(uint64_t a, uint64_t n, int back) {   /* (cut into given_back_locked's first line) */
    if (back && n) gave_calls++, gave_stale &= !hos_guest_range(a, n) || bytes_are(a, n, 0xAB);
}
static int fx_calloc_fail;
void *fx_calloc(size_t k, size_t s) {
    if (fx_calloc_fail) return fx_calloc_fail = 0, (void *)0;
    return calloc(k, s);
}
#define calloc(k, s) fx_calloc((k), (s))
#include "cut/memory_hos_mem.inc"
#define HEAP(size) (c.x[0] = (size), imp__ZN2nn2os17SetMemoryHeapSizeEm(&c), c.x[0] == 0)
#define GIVEN(at, n) hos_pages_given_back(at, n)
int main(void) {
    Ctx c = {{0}};
    const uint64_t a = WIN_BASE + 0x10000, n = 0x8000, H = HOS_HEAP_BASE;

    /* a smaller heap gives back the pages wholly past its end, marked before the zeros; a larger one maps them again */
    CHECK(HEAP(0x8000));
    stale(H, 0x8000);
    CHECK(HEAP(0x2000) && bytes_are(H + 0x2000, 0x6000, 0));
    CHECK(GIVEN(H + 0x2000, 0x6000) && !GIVEN(H, 0x2000) && gave_calls == 1 && gave_stale);
    CHECK(HEAP(0x1800) && !GIVEN(H + 0x1000, 0x800));
    CHECK(HEAP(0x5000) && !GIVEN(H, 0x5000) && GIVEN(H + 0x5000, 0x3000));
    (void)HEAP(0x3000);
    CHECK(HEAP(0x3800) && !GIVEN(H + 0x3000, 0x1000) && GIVEN(H + 0x4000, 0x1000));

    /* a free not on page edges gives back the one page wholly in it; a map of no bytes maps no page again */
    stale(a, n);
    imported_answer = 1;
    c.x[0] = a + 1, c.x[1] = 0x2000;
    imp__ZN2nn2os15FreeMemoryPagesEmm(&c);
    CHECK(c.x[0] == 0 && !GIVEN(a, 0x1000) && GIVEN(a + 0x1000, 0x1000) && !GIVEN(a + 0x2000, 0x1000));
    hos_pages_mark_given_back(a + 0x1001, 0, 0);
    CHECK(GIVEN(a + 0x1000, 0x1000));
    c.x[0] = a, c.x[1] = n;
    imp__ZN2nn2os19AllocateMemoryPagesEmm(&c);
    CHECK(c.x[0] == 0 && !GIVEN(a, n));

    /* FreeMemoryPages over imported pages: zeroed in place, every page marked after its bytes, none outside */
    stale(a, n);
    c.x[0] = a, c.x[1] = n;
    imp__ZN2nn2os15FreeMemoryPagesEmm(&c);
    CHECK(c.x[0] == 0 && bytes_are(a, n, 0) && marked_in(a, n) == 8 && marked_in_all() == 8 && !marked_before_write && !not_announced);
    CHECK(GIVEN(a, n) && GIVEN(a + n - 1, 1) && !GIVEN(a - 0x1000, 0x1000) && !GIVEN(a + n, 0x1000));
    CHECK(gave_calls == 1 && gave_stale);
    c.x[0] = a, c.x[1] = n;
    imp__ZN2nn2os19AllocateMemoryPagesEmm(&c);
    CHECK(c.x[0] == 0 && !GIVEN(a, n));

    /* not imported: handed back to the system, nothing written, nothing marked */
    stale(a, n);
    imported_answer = 0, discards = 0;
    c.x[0] = a, c.x[1] = n;
    imp__ZN2nn2os15FreeMemoryPagesEmm(&c);
    CHECK(c.x[0] == 0 && marked_in_all() == 0 && GIVEN(a, n) && discards == 1 && bytes_are(a, n, 0xAB));

    /* a freed address region (discard_pages), imported: zeroed and marked, no hole punched, its core taken again */
    const uint64_t size = 0x20000, r = hos_region_alloc(size, 0x10000);
    CHECK(r >= WIN_BASE && r + size <= HOS_SPACE_END);
    stale(r, size);
    imported_answer = 1, imported_calls = 0, discards = 0;
    hos_region_free(r);
    CHECK(imported_calls == 1 && bytes_are(r, size, 0) && marked_in(r, size) == 32 && marked_in_all() == 32);
    CHECK(!marked_before_write && !not_announced && discards == 0 && cores_away == 0 && GIVEN(r, size) && gave_calls == 1 && gave_stale);
    const uint64_t r2 = hos_region_alloc(size, 0x10000);
    CHECK(r2 >= WIN_BASE && r2 + size <= HOS_SPACE_END && !GIVEN(r2, size));
    stale(r2, size);
    imported_answer = 0, discards = 0;
    hos_region_free(r2);
    CHECK(marked_in_all() == 0 && GIVEN(r2, size) && discards == 1 && bytes_are(r2, size, 0xAB) && cores_away == 0);

    /* hos_mem_region: a range wholly in one region answers its class; past its end, empty, wrapping or freed, none */
    const uint64_t r3 = hos_region_alloc(size, 0x10000), r4 = hos_region_alloc(size, 0x10000);
    const uint64_t lo = r3 < r4 ? r3 : r4;
    CHECK(r3 && r4 && lo >= WIN_BASE && lo + size < HOS_SPACE_END);
    CHECK(hos_mem_region(lo, size) == HOS_MEM_REGION && hos_mem_region(lo + size - 8, 8) == HOS_MEM_REGION);
    CHECK(hos_mem_region(lo + size - 8, 9) == 0 && hos_mem_region(lo, 0) == 0 && hos_mem_region(lo + 8, UINT64_MAX) == 0);
    hos_region_free(r3);
    hos_region_free(r4);
    CHECK(hos_mem_region(lo, 8) == 0);

    /* a mark that finds no memory for its leaf: every range answers given back from then on */
    CHECK(!GIVEN(H, 0x1000));
    fx_calloc_fail = 1;
    hos_pages_mark_given_back(1ULL << 30, 0x1000, 1);
    CHECK(GIVEN(1ULL << 30, 0x1000) && GIVEN(H, 0x1000));
    return 0;
}
