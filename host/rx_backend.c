/* Where the rx_* calls go (gpu/vk/vk_api.h): the Vulkan back end in longshot_vk.dll (longshot_vk.so) beside the
   executable, the only renderer. Loaded at rx_start, before any other rx_* call; a DLL that is missing or finds no usable
   Vulkan device leaves the wgr_* stand-ins in place (host/rx_nowgpu.c, host/posix/linux_stubs.c: once the WebGPU
   renderer's functions, gpu/render, which is built no more), and nothing is drawn (logged). */
#include "hos.h"
#include "romfs.h"
#include "start_timeline.h"
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include "../gpu/vk/vk_api.h"
#include "game_settings.h"   /* (HOS_SETTING_START) */
#include "game_host.h"   /* (hos_output_size) */
#include "hos_wide_size.h"
#include "../gpu/vk/dlss_math.h"
#include "control.h"
#if defined(__APPLE__)
#include "posix/darwin_vulkan.h"
#include "posix/darwin_mem.h"
#endif
#include "../gpu/vk/compat/longshot_env.h"   /* (env_value_off: the switches' one rule) */
#include "../game/game.h"   /* (the game's hooks this file calls) */

/* the stand-ins when there is no Vulkan back end (host/rx_nowgpu.c, host/posix/linux_stubs.c) */
int wgr_start(void *hwnd);
void wgr_resize(int width, int height);
const char *wgr_describe(void);
void wgr_stats(int64_t *draws, int64_t *skipped, int64_t *pipelines);
void wgr_nvn_submit(const uint64_t *handles, int n);
uint64_t wgr_nvn_fence(void);
uint64_t wgr_nvn_pushed(void);
uint64_t wgr_nvn_replayed(void);
int wgr_nvn_wait(uint64_t fence, uint64_t timeout_ns);
void wgr_wait_writebacks_reading(const void *p, uint64_t n);
void wgr_nvn_finish(void);
void wgr_nvn_present(const nvn_tex *t, const int crop[4]);
void wgr_nvn_register_texture(int id, const nvn_tex *t, const nvn_view *v);
void wgr_nvn_register_sampler(int id, const nvn_samp_par *p);
void wgr_nvn_set_texture_pool_size(int n);
void wgr_nvn_texture_released(const nvn_tex *t);
void wgr_nvn_program_released(const nvn_prog *p);
void wgr_nvn_read_texels(const nvn_tex *t, unsigned level, unsigned layer0, const NVNcopyRegion *r, uint8_t *dst,
                         uint64_t row, uint64_t img);
void wgr_nvn_write_texels(const nvn_tex *t, unsigned level, unsigned layer0, const NVNcopyRegion *r,
                          const uint8_t *src, uint64_t row, uint64_t img);
void wgr_nvn_invalidate(uint64_t gpu, uint64_t size);

/* what the Vulkan back end is given */
uint8_t *hos_guest_base(void);
uint64_t hos_guest_size(void);
uint8_t *hos_gpu_ptr(uint64_t va, uint64_t *avail);
uint64_t nvn_gpu_guest(uint64_t gpu);
int nvn_gpu_read(uint64_t gpu, void *dst, uint64_t n);
int nvn_gpu_write(uint64_t gpu, const void *src, uint64_t n);
uint32_t *rx_collect_written(int64_t *count);   /* gpu/render/rx_core.cpp: the soft write watch's pages */
uint64_t nvn_tex_level_offset(const nvn_texdesc *d, unsigned level);
int nvn_fmt_bpb(int format, int *bw, int *bh);
int nvn_depth_minus_w(void);
int hos_gpu_pools(uint64_t (*out)[2], int max);
uint32_t hos_gpu_maps_generation(void);
uint32_t nvn_vmap_generation(void);
uint64_t hos_reserved_cpus(void);   /* hos_thread.c */
extern float hos_aspect_ratio;      /* hos_main.c: the guest camera aspect applied at startup, or 0 */
uint32_t hos_pad_raw(void);         /* nn_hid.c: the gamepads and the controls, for the Insert menu */
int game_builder_perf_send(const char *path);   /* (game/game.h: the builder's ops, over the game's channel) */
int game_builder_bug_report(const char *version, const char *gpu, const char *options, const void *picture, size_t size,
                            char *dir, size_t cap);
int hos_prompts_face(void);         /* prompts.c */
int hos_prompts_live_parts(void);   /* prompts.c */
#if defined(A64_WRITE_TRACK) && !defined(__EMSCRIPTEN__)
void hos_mark_written(const void *p, size_t n);
#endif

static void host_log(const char *line) { hos_log("%s", line); }
#if defined(A64_WRITE_TRACK) && !defined(__EMSCRIPTEN__)
int hos_gpu_guest_ranges(uint64_t (*out)[2], int max);
/* The soft write watch's marks (rt/a64.h A64_MARK, hos_mark_written) over the GPU-visible ranges, read and cleared:
   the Vulkan back end's own collection (gpu/render's rx_collect_written works only with the WebGPU renderer started).
   One consumer: with Vulkan the WebGPU renderer never runs. */
/* (256 marks, none set? Read as 32 words in one pass the compiler makes four AVX2 loads of: most of the ranges hold no
   mark at a submit, and at 32 marks a step the walk itself, not the memory, was what a scan cost) */
static inline int marks_clear_256(const uint8_t *m) {
    uint64_t w[32], any = 0;
    memcpy(w, m, sizeof w);
    for (int i = 0; i < 32; i++) any |= w[i];
    return !any;
}
/* (the vector walk, on x86-64 and arm64: the marks read 256 to a test while none is set, else 64 to a test, in vector loads
   from any page (SSE2's 16-byte loads, AVX2's 32-byte ones in a build for AVX2, NEON's 16-byte ones on arm64), then each
   mark read set taken in turn. The word loads (marks_clear_256, and collect_in's 32- and 8-mark tests) test only from a
   page aligned to their width: a range's unaligned head and tail, and the pages around each set mark, go 32, 8 and 1 at a
   time. HOS_COLLECT_VECTOR=0: the word walk, for a same-build A/B.
   The vector loads are the asm's own, not C accesses, so they race nothing in the C model (a memcpy of the marks is a
   plain read of bytes the writers store atomically): arm64's ld1 of .16b elements is sixteen single-copy atomic byte
   reads, and x86's movdqu and vmovdqu read each byte whole; the writers' granule. Like the word loads they order nothing:
   they only choose the pages the walk reads again and clears with the same relaxed load and acquire exchange, so the
   pages found, their order, the marks cleared and what a found page's exchange makes visible are the word walk's, and so
   is what a pass does with a mark a producer publishes while it runs: a page after one just taken is decided by a read
   made after that take (a window's mask is used on only while its next set mark is the next page, else the marks are read
   again from the page after the take), so it is taken in this pass if its mark is set by then and left set for the next
   pass if not. The asm is GCC's and clang's: another compiler, or another CPU, builds the word walk alone) */
#ifndef HOS_MARKS_VECTOR
#if (defined(__x86_64__) || defined(__aarch64__)) && (defined(__GNUC__) || defined(__clang__))
#define HOS_MARKS_VECTOR 1
#else
#define HOS_MARKS_VECTOR 0
#endif
#endif
#if HOS_MARKS_VECTOR
#if defined(__aarch64__)
#include <arm_neon.h>
#define MARKS_LOADS "16-byte loads (NEON)"
typedef uint8x16_t marks16;
static inline marks16 marks_load16(const uint8_t *m) {
    marks16 v;
    __asm__ __volatile__("ld1 {%0.16b}, [%1]" : "=w"(v) : "r"(m), "m"(*(const uint8_t (*)[16])m));
    return v;
}
#elif defined(__AVX2__)
#include <immintrin.h>
#define MARKS_LOADS "32-byte loads (AVX2)"
static inline __m256i marks_load32(const uint8_t *m) {
    __m256i v;
    __asm__ __volatile__("vmovdqu %1, %0" : "=x"(v) : "m"(*(const uint8_t (*)[32])m));
    return v;
}
#else
#include <emmintrin.h>
#define MARKS_LOADS "16-byte loads (SSE2)"
typedef __m128i marks16;
static inline marks16 marks_load16(const uint8_t *m) {
    marks16 v;
    __asm__ __volatile__("movdqu %1, %0" : "=x"(v) : "m"(*(const uint8_t (*)[16])m));
    return v;
}
#endif
/* (bit i: m[i] read set, i < 64) */
static inline uint64_t marks_set64(const uint8_t *m) {
#if defined(__aarch64__)
    const marks16 a = marks_load16(m), b = marks_load16(m + 16), c = marks_load16(m + 32), d = marks_load16(m + 48);
    if (!vmaxvq_u8(vorrq_u8(vorrq_u8(a, b), vorrq_u8(c, d)))) return 0;   /* (none set: nearly every test) */
    /* (each set mark's bit of its byte, summed in pairs three times: byte j then holds marks 8j to 8j + 7, each its own
       bit, so no sum carries) */
    static const uint8_t bits[16] = {1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128};
    const uint8x16_t k = vld1q_u8(bits);
    const uint8x16_t ab = vpaddq_u8(vandq_u8(vtstq_u8(a, a), k), vandq_u8(vtstq_u8(b, b), k));
    const uint8x16_t cd = vpaddq_u8(vandq_u8(vtstq_u8(c, c), k), vandq_u8(vtstq_u8(d, d), k));
    const uint8x16_t abcd = vpaddq_u8(ab, cd);
    return vgetq_lane_u64(vreinterpretq_u64_u8(vpaddq_u8(abcd, abcd)), 0);
#elif defined(__AVX2__)
    const __m256i a = marks_load32(m), b = marks_load32(m + 32), o = _mm256_or_si256(a, b);
    if (_mm256_testz_si256(o, o)) return 0;   /* (none set: nearly every test) */
    const __m256i z = _mm256_setzero_si256();
    const uint64_t za = (uint32_t)_mm256_movemask_epi8(_mm256_cmpeq_epi8(a, z)),
                   zb = (uint32_t)_mm256_movemask_epi8(_mm256_cmpeq_epi8(b, z));
    return ~(za | zb << 32);   /* (the marks not 0) */
#else
    const marks16 a = marks_load16(m), b = marks_load16(m + 16), c = marks_load16(m + 32), d = marks_load16(m + 48);
    const __m128i z = _mm_setzero_si128();
    if (_mm_movemask_epi8(_mm_cmpeq_epi8(_mm_or_si128(_mm_or_si128(a, b), _mm_or_si128(c, d)), z)) == 0xFFFF) return 0;
    const uint64_t za = (uint16_t)_mm_movemask_epi8(_mm_cmpeq_epi8(a, z)), zb = (uint16_t)_mm_movemask_epi8(_mm_cmpeq_epi8(b, z)),
                   zc = (uint16_t)_mm_movemask_epi8(_mm_cmpeq_epi8(c, z)), zd = (uint16_t)_mm_movemask_epi8(_mm_cmpeq_epi8(d, z));
    return ~(za | zb << 16 | zc << 32 | zd << 48);   /* (the marks not 0) */
#endif
}
/* (the 256 marks from m all clear? The widest step of the word walk (marks_clear_256) in the vector loads, from any page:
   with 64 a test the long ranges, where nearly every mark is clear, were no faster than the word walk's 256, or slower
   (SSE2: 0.9 times its speed game-free). Four accumulators, so the loads do not wait for each other) */
static inline int marks_vclear_256(const uint8_t *m) {
#if defined(__aarch64__)
    marks16 a = marks_load16(m), b = marks_load16(m + 16), c = marks_load16(m + 32), d = marks_load16(m + 48);
    for (int i = 64; i < 256; i += 64) {
        a = vorrq_u8(a, marks_load16(m + i)), b = vorrq_u8(b, marks_load16(m + i + 16));
        c = vorrq_u8(c, marks_load16(m + i + 32)), d = vorrq_u8(d, marks_load16(m + i + 48));
    }
    return !vmaxvq_u8(vorrq_u8(vorrq_u8(a, b), vorrq_u8(c, d)));
#elif defined(__AVX2__)
    __m256i a = marks_load32(m), b = marks_load32(m + 32);
    for (int i = 64; i < 256; i += 64) a = _mm256_or_si256(a, marks_load32(m + i)), b = _mm256_or_si256(b, marks_load32(m + i + 32));
    a = _mm256_or_si256(a, b);
    return _mm256_testz_si256(a, a);
#else
    marks16 a = marks_load16(m), b = marks_load16(m + 16), c = marks_load16(m + 32), d = marks_load16(m + 48);
    for (int i = 64; i < 256; i += 64) {
        a = _mm_or_si128(a, marks_load16(m + i)), b = _mm_or_si128(b, marks_load16(m + i + 16));
        c = _mm_or_si128(c, marks_load16(m + i + 32)), d = _mm_or_si128(d, marks_load16(m + i + 48));
    }
    return _mm_movemask_epi8(_mm_cmpeq_epi8(_mm_or_si128(_mm_or_si128(a, b), _mm_or_si128(c, d)), _mm_setzero_si128())) == 0xFFFF;
#endif
}
_Static_assert(A64_DIRTY_PAGES >= 64, "the vector walk reads 64 marks inside the array");
/* (the marks of pages p, p + 1, ... below p1 read set: bit i for page p + i. With fewer than 64 left, the 64 marks that
   end at p1, or that begin at page 0, are read and those outside [p, p1) dropped: all inside the array, as
   p1 <= A64_DIRTY_PAGES) */
static inline uint64_t marks_from(uint64_t p, uint64_t p1) {
    if (p + 64 <= p1) return marks_set64(&A64_DIRTY[p]);
    const uint64_t w = p1 >= 64 ? p1 - 64 : 0;
    return (marks_set64(&A64_DIRTY[w]) >> (p - w)) & ((1ull << (p1 - p)) - 1);
}
#endif
static int64_t collect_in(const uint64_t (*ranges)[2], int nranges, uint32_t **pages) {
    /* (HOS_COLLECT_WIDE=0: 32 marks a step at most, as before; the pages found are the same either way, so HOS_AB may flip it
       between two walks: host/hos_ab.c) */
    static int wide_set = -1;
    if (wide_set < 0) {
        const char *e = getenv("HOS_COLLECT_WIDE");
        wide_set = !(e && e[0] == '0');
    }
    const int wide = hos_ab_value("HOS_COLLECT_WIDE", wide_set);
#if HOS_MARKS_VECTOR
    /* (HOS_COLLECT_VECTOR=0: the word walk, as before; read at the first collection, and logged once) */
    static int vector_on = -1;
    int vector = __atomic_load_n(&vector_on, __ATOMIC_RELAXED);
    if (vector < 0) {
        const char *e = getenv("HOS_COLLECT_VECTOR");
        int unread = -1;
        vector = !(e && env_value_off(e));   /* (the switches' one rule: =0, false, off, no or empty turn it off) */
        if (__atomic_compare_exchange_n(&vector_on, &unread, vector, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED))
            hos_log("mem: the write marks' walk: %s", vector ? "256 marks a test, else 64, in " MARKS_LOADS " (HOS_COLLECT_VECTOR=0: word loads)"
                                                             : "word loads (HOS_COLLECT_VECTOR=0); where the summary walk is on "
                                                               "(HOS_COLLECT_SUMMARY), its check of a taken group's rest in " MARKS_LOADS);
    }
#endif
    size_t n = 0, cap = 4096;
    /* (the host's fatal allocation path, not a -1: a walk that gave up would lose the marks it had taken, which the
       renderer never sees again) */
    uint32_t *out = hos_xmalloc(cap * sizeof *out, "the written pages' list");
    for (int r = 0; r < nranges; r++) {
        const uint64_t lo = ranges[r][0], hi = ranges[r][1] < hos_guest_size() ? ranges[r][1] : hos_guest_size();
        if (lo >= hi) continue;   /* (an empty range consumes no mark) */
        uint64_t p1 = (hi + 4095) >> 12;
        if (p1 > A64_DIRTY_PAGES) p1 = A64_DIRTY_PAGES;
#if HOS_MARKS_VECTOR
        uint64_t at = 0, set = 0;   /* (the vector walk: the marks of pages at, at + 1, ... read set and not yet taken) */
#endif
        for (uint64_t p = lo >> 12; p < p1;) {
#if HOS_MARKS_VECTOR
            if (vector) {   /* (256, else 64 marks a test, from any page; then each mark read set, in order) */
                if (!set) {
                    if (p + 256 <= p1 && __builtin_expect(marks_vclear_256(&A64_DIRTY[p]), 1)) {   /* (256 clear marks) */
                        p += 256;
                        continue;
                    }
                    set = marks_from(p, p1);
                    at = p;
                    if (!set) {
                        p += 64;
                        continue;
                    }
                }
                p = at + (uint64_t)__builtin_ctzll(set);
                set &= set - 1;
            } else
#endif
            {
                if (wide && !(p & 255) && p + 256 <= p1 && marks_clear_256(&A64_DIRTY[p])) {   /* (256 pages at a time while none is marked) */
                    p += 256;
                    continue;
                }
                if (!(p & 31) && p + 32 <= p1) {   /* (32 pages at a time while none is marked) */
                    uint64_t w[4];
                    memcpy(w, &A64_DIRTY[p], 32);
                    if (!(w[0] | w[1] | w[2] | w[3])) {
                        p += 32;
                        continue;
                    }
                }
                if (!(p & 7) && p + 8 <= p1) {   /* (eight pages a load while none is marked) */
                    uint64_t w;
                    memcpy(&w, &A64_DIRTY[p], 8);
                    if (!w) {
                        p += 8;
                        continue;
                    }
                }
            }
            const uint8_t m = __atomic_load_n(&A64_DIRTY[p], __ATOMIC_RELAXED) ? __atomic_exchange_n(&A64_DIRTY[p], 0, __ATOMIC_ACQUIRE) : 0;
            if (m) {   /* (bit 31: no store's mark, host_mark_older's alone) */
                if (n == cap) out = hos_xrealloc(out, (cap *= 2) * sizeof *out, "the written pages' list");
                out[n++] = (uint32_t)p | (m & 1 ? 0 : 1u << 31);
            }
            p++;
#if HOS_MARKS_VECTOR
            /* (the reads that decide the pages after one taken come after it, as the word walk's do: the window's mask is
               kept only while the next mark it read set is the next page; before a gap the marks are read again from here, so
               a mark published while this page was taken, in the gap, is taken in this pass) */
            if (vector && set && at + (uint64_t)__builtin_ctzll(set) != p) set = marks_from(p, p1), at = p;
#endif
        }
    }
    *pages = out;
    return (int64_t)n;
}
/* The summary walk (HOS_COLLECT_SUMMARY, on unless =0): the marks of a group of 256 pages are read only where the
   group's summary byte is set (rt/a64.h A64_DIRTY_SUM). Every writer sets a page's mark, then its group's byte, with
   release stores; the lifted code sets its first page's group's alone, so a group's byte answers for its window, its 256
   pages and the next group's first page. The walk takes the byte of each group whose window meets the ranges (an acquire
   exchange to 0, before any of its marks is read), so every mark set before the byte it took is seen, and a byte set after
   it stays for the next walk; it walks the parts of the ranges in those windows with collect_in (in address order, the
   pages as collect_in finds them); then for each byte it took it reads the whole window again and sets the byte back if a
   mark is left in it (a page outside the ranges, or one marked again since it was taken), so that mark is not lost to the
   next walk. A group the ranges share is taken once and walked for each range. What it finds: every page whose mark was
   set before the walk, as collect_in would; a mark set while it walks may be left to the next walk where collect_in would
   have taken it (a page not yet passed whose group was passed). Ranges out of order, or overlapping, take collect_in's
   own walk. The byte's clearing before the read is why walks must not overlap: one walk at a time here (the renderer's
   capture_scan and memory_collect_written already take one lock, collect_mu; this one holds the host to it whoever calls).
   What a walk promises: a store is published to the walks once its writer has set its group's byte, and a walk finds
   every store published before it starts. A page's mark seen alone (host_page_written) before its byte is set is a store
   not yet published, as a store whose mark is not yet set is for collect_in: the first walk after its byte finds it. The
   renderer's one reader of marks alone, late_read_same (gpu/vk/vk_memory.cpp), takes a set mark as a reason to wait as
   before, and waits on no walk to report it.
   The bytes read: one per 256 marks, about 1/256 of collect_in's, where few groups are written; on a Steam Deck the
   marks of the GPU's ~2 GB did not stay in the 4 MB cache between walks.
   The order is the marks' own: many writers store 1 to a group's byte as they do to a page's mark, and the take reads
   one of those stores, as a page's exchange reads one writer's mark. What orders a writer's marks before the take that
   read another writer's later store to the byte is the CPU's model (x86-64's TSO; on arm64 a release store is ordered
   after the writer's own stores, and coherence orders the two stores to the byte), the same that orders a page's data
   before the exchange of a mark two writers stored, not C11's release sequence, which a plain store from another thread
   ends (a writer's read-modify-write of the byte would carry it, at the cost of a locked instruction in every lifted
   store). marks_any reads the marks in the vector walk's loads, as collect_in does; it only decides whether to set the
   byte back, and a mark it misses was stored after the read, so with its byte after it, which then stays set */
static int collect_summary_wanted(void) {
    static int summary_on = -1;
    int summary = __atomic_load_n(&summary_on, __ATOMIC_RELAXED);
    if (summary < 0) {
        const char *e = getenv("HOS_COLLECT_SUMMARY");
        int unread = -1;
        summary = !(e && env_value_off(e));   /* (the switches' one rule: =0, false, off, no or empty turn it off) */
        if (__atomic_compare_exchange_n(&summary_on, &unread, summary, 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED)) {
            /* (where this run's A/B names the switch with the other side's value, a walk may take that side: the line
               says so, not this walk's choice; an HOS_AB the parser refused runs no A/B, and says so itself) */
            int ab_value = 0;
            const int in_ab = hos_ab_names("HOS_COLLECT_SUMMARY", &ab_value) && !!ab_value != summary;
            hos_log("mem: the write marks' summary: %s%s",
                    summary ? "a group of 256 marks read where its byte is set (HOS_COLLECT_SUMMARY=0: every mark)"
                            : "off, every mark of the ranges read (HOS_COLLECT_SUMMARY=0)",
                    in_ab ? "; that is its normal value: HOS_AB alternates it between walks" : "");
        }
    }
    /* (exact either way, so HOS_AB may flip it between walks: host/hos_ab.c) */
    return hos_ab_value("HOS_COLLECT_SUMMARY", summary);
}
/* (any mark of pages [p, p1) set? At most a window's 257. In the vector walk's loads where it is built (asm reads, which
   race nothing in the C model: see the vector walk's comment), whether or not HOS_COLLECT_VECTOR has the walk use them;
   elsewhere one relaxed atomic load a mark, as writers store them atomically) */
static int marks_any(uint64_t p, uint64_t p1) {
#if HOS_MARKS_VECTOR
    for (; p < p1; p += 64)
        if (marks_from(p, p1)) return 1;
#else
    for (; p < p1; p++)
        if (__atomic_load_n(&A64_DIRTY[p], __ATOMIC_RELAXED)) return 1;
#endif
    return 0;
}
static int64_t collect_sum(const uint64_t (*ranges)[2], int nranges, uint32_t **pages) {
    static char busy;
    while (__atomic_test_and_set(&busy, __ATOMIC_ACQUIRE)) YieldProcessor();
    /* (under busy: the parts to walk and the groups taken, kept between walks) */
    static uint64_t (*part)[2];
    static uint64_t *taken;
    static size_t part_cap, taken_cap;
    size_t nparts = 0, ntaken = 0;
    const uint64_t g = (uint64_t)1 << A64_DIRTY_SUM_SHIFT;
    uint64_t last = 0, prev_hi = 0;   /* (the group last taken, once one is: taken[ntaken - 1]; the last range's end) */
    int64_t n;
    for (int r = 0; r < nranges; r++) {
        if (ranges[r][0] < prev_hi || ranges[r][1] < ranges[r][0]) {   /* (out of order or overlapping: the whole walk) */
            for (size_t i = 0; i < ntaken; i++) __atomic_store_n(&A64_DIRTY[A64_DIRTY_PAGES + taken[i]], 1, __ATOMIC_RELEASE);
            n = collect_in(ranges, nranges, pages);
            __atomic_clear(&busy, __ATOMIC_RELEASE);
            return n;
        }
        prev_hi = ranges[r][1];
        const uint64_t hi = ranges[r][1] < hos_guest_size() ? ranges[r][1] : hos_guest_size();
        uint64_t p0 = ranges[r][0] >> 12, p1 = (hi + 4095) >> 12;
        if (p1 > A64_DIRTY_PAGES) p1 = A64_DIRTY_PAGES;
        uint64_t next = p0;   /* (the first page of the range not yet given a part) */
        const uint64_t c_end = p0 < p1 ? ((p1 - 1) >> A64_DIRTY_SUM_SHIFT) + 1 : 0;
        for (uint64_t c = p0 ? (p0 - 1) >> A64_DIRTY_SUM_SHIFT : 0; c < c_end; c++) {
            /* (a group before the last one taken was decided for the range before, which shares a page with this one: in
               order, the ranges meet such a group's window only at that page, which the range before walked if it was taken) */
            if (ntaken && c < last) continue;
            if (!ntaken || c != last) {
                uint8_t *s = &A64_DIRTY[A64_DIRTY_PAGES + c];
                if (!__atomic_load_n(s, __ATOMIC_RELAXED)) {
                    uint64_t k = c + 1;
#if HOS_MARKS_VECTOR && defined(__AVX2__)
                    const __m256i z = _mm256_setzero_si256();
                    while (k + 32 <= c_end) {
                        const __m256i v = marks_load32(&A64_DIRTY[A64_DIRTY_PAGES + k]);
                        if (!_mm256_testz_si256(v, v)) {
                            const uint32_t nz = ~(uint32_t)_mm256_movemask_epi8(_mm256_cmpeq_epi8(v, z));
                            k += (uint64_t)__builtin_ctz(nz);
                            break;
                        }
                        k += 32;
                    }
#elif HOS_MARKS_VECTOR
                    while (k + 64 <= c_end) {
                        const uint64_t m = marks_set64(&A64_DIRTY[A64_DIRTY_PAGES + k]);
                        if (m) {
                            k += (uint64_t)__builtin_ctzll(m);
                            break;
                        }
                        k += 64;
                    }
#else
                    while (k + 8 <= c_end) {
                        uint64_t w;
                        memcpy(&w, &A64_DIRTY[A64_DIRTY_PAGES + k], sizeof w);
                        if (w) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
                            k += (uint64_t)(__builtin_ctzll(w) >> 3);
#endif
                            break;
                        }
                        k += 8;
                    }
#endif
                    c = k - 1;
                    continue;
                }
                if (!__atomic_fetch_and(s, 0, __ATOMIC_ACQUIRE)) continue;
                if (ntaken == taken_cap)
                    taken = hos_xrealloc(taken, (taken_cap = taken_cap ? 2 * taken_cap : 1024) * sizeof *taken, "mem: the marks' summary");
                taken[ntaken++] = last = c;
            }
            const uint64_t w0 = c << A64_DIRTY_SUM_SHIFT, w1 = w0 + g + 1 < A64_DIRTY_PAGES ? w0 + g + 1 : A64_DIRTY_PAGES;
            const uint64_t a = w0 > next ? w0 : next, b = w1 < p1 ? w1 : p1;
            if (a >= b) continue;
            next = b;
            if (nparts && part[nparts - 1][1] == a << 12) {   /* (the window after the last part's: one part) */
                part[nparts - 1][1] = b << 12;
                continue;
            }
            if (nparts == part_cap)
                part = hos_xrealloc(part, (part_cap = part_cap ? 2 * part_cap : 1024) * sizeof *part, "mem: the marks' summary");
            part[nparts][0] = a << 12, part[nparts][1] = b << 12;
            nparts++;
        }
    }
    n = collect_in((const uint64_t (*)[2])part, (int)nparts, pages);
    /* (a mark left in a window it took: the byte back, after the read that saw it. Read for every window, also one
       collect_in walked whole, where a mark set since has its writer's byte after it anyway: that skip would lean on every
       writer's order at the window's edges, which no check pins, to save a few vector loads a taken group) */
    for (size_t i = 0; i < ntaken; i++) {
        const uint64_t w0 = taken[i] << A64_DIRTY_SUM_SHIFT, w1 = w0 + g + 1 < A64_DIRTY_PAGES ? w0 + g + 1 : A64_DIRTY_PAGES;
        if (marks_any(w0, w1)) __atomic_store_n(&A64_DIRTY[A64_DIRTY_PAGES + taken[i]], 1, __ATOMIC_RELEASE);
    }
    __atomic_clear(&busy, __ATOMIC_RELEASE);
    return n;
}
static int64_t host_collect(uint32_t **pages) {
    static uint64_t (*ranges)[2];
    if (!ranges) ranges = malloc(sizeof *ranges * 4096);
    if (!ranges) { *pages = NULL; return -1; }
#if defined(__APPLE__)
    hos_posix_guest_watch_mark();
#endif
    const int n = hos_gpu_guest_ranges(ranges, 4096);
    return collect_summary_wanted() ? collect_sum(ranges, n, pages) : collect_in(ranges, n, pages);
}
/* (only within the given guest ranges: the submit-time capture of the mirrored pools, a small part of the 20 ms the
   whole collection takes) */
static int64_t host_collect_in(const uint64_t (*ranges)[2], int n, uint32_t **pages) {
#if defined(__APPLE__)
    hos_posix_guest_watch_mark();
#endif
    return collect_summary_wanted() ? collect_sum(ranges, n, pages) : collect_in(ranges, n, pages);
}
/* one page's mark, read and left as it is (the collection reads and clears them: collect_in, collect_sum; a
   mark set here may be a store whose group's byte is not set yet, which the first walk after it finds: see the summary
   walk's comment) */
static int host_page_written(uint64_t page) {
    if (page >= A64_DIRTY_PAGES || page >= (hos_guest_size() + 4095) >> 12) return -1;
    return __atomic_load_n(&A64_DIRTY[page], __ATOMIC_ACQUIRE);
}
/* The page p is on marked beside what a store marked it: bit 1, which every walk takes as it takes a store's bit 0, and which the
   next store there takes off (they all put 1). Its group's byte after it, as every writer's */
static void host_mark_older(const void *p) {
    const uint64_t page = (uint64_t)((uintptr_t)p - (uintptr_t)A64_MEM) >> 12;
    if ((uintptr_t)p < (uintptr_t)A64_MEM || page >= A64_DIRTY_PAGES) return;
    __atomic_fetch_or(&A64_DIRTY[page], 2, __ATOMIC_RELEASE);
    __atomic_store_n(&A64_DIRTY[A64_DIRTY_PAGES + (page >> A64_DIRTY_SUM_SHIFT)], 1, __ATOMIC_RELEASE);
}
#else
static int64_t host_collect(uint32_t **pages) {
    int64_t n = -1;
    *pages = rx_collect_written(&n);
    return n;
}
static int64_t host_collect_in(const uint64_t (*ranges)[2], int n, uint32_t **pages) { (void)ranges, (void)n; *pages = 0; return 0; }
static int host_page_written(uint64_t page) { (void)page; return -1; }   /* (no watch of its own: not known) */
static void host_mark_older(const void *p) { (void)p; }
#endif
static void host_free_pages(uint32_t *pages) { free(pages); }
static void host_mark_written(const void *p, uint64_t n) {
#if defined(A64_WRITE_TRACK) && !defined(__EMSCRIPTEN__)
    hos_mark_written(p, (size_t)n);
#else
    (void)p, (void)n;
#endif
}

void hos_watch_guest_writes(const uint8_t *data, uint64_t size);   /* nvn_native.c */
static void host_watch_guest_writes(uint64_t guest, uint64_t size) { hos_watch_guest_writes(hos_guest_base() + guest, size); }
static float host_aspect_ratio(void) { return hos_aspect_ratio; }
#ifndef _WIN32
int hos_sdl_desktop_size(int *width, int *height);   /* hos_sdl.c */
#endif
/* (longshot) the main screen's size, as host/hos_main.c takes its shape */
static int host_screen_size(int *width, int *height) {
    int hos_monitor_screen_size(int *, int *);
    if (hos_monitor_screen_size(width, height)) return 1;
#ifdef _WIN32
    const int w = GetSystemMetrics(SM_CXSCREEN), h = GetSystemMetrics(SM_CYSCREEN);
    if (w <= 0 || h <= 0) return 0;
    *width = w, *height = h;
    return 1;
#else
    return hos_sdl_desktop_size(width, height);
#endif
}
/* (MkwVkHost.output_picture) the picture the run started with: the Handheld profile's 1536 x 864 (its frame: at another
   shape only its cameras take it, and the presenter fits the frame to that shape, hos_main.c); the game's own
   2048 x 1152, which keeps its 16:9 for a screen (hos_main.c); else the widescreen picture hos_main.c made where an output
   is chosen or for a headset (hos_wide_reported), or the Output resolution's size widened here where it made none: not
   run yet (--prepare-shaders), or the picture is 16:9 and this leaves it so. The shape is the start's: HOS_ASPECT's
   where it is set, else the screen's where the Aspect ratio follows it (hos_wide_start_shape). */
static void host_output_picture(uint32_t *width, uint32_t *height) {
    extern volatile uint64_t hos_wide_out;
    int hos_output_chosen(void);   /* nn_applet.c */
    const uint64_t wide = hos_wide_out;
    if (HOS_SETTING_START(handheld_profile, 0) != 0) {
        *width = 1536, *height = 864;
        return;
    }
    const int chosen = hos_output_chosen(), headset = HOS_SETTING_START(headset, 0) != 0;
    if (hos_wide_reported(chosen, headset, (unsigned)wide, (unsigned)(wide >> 32))) {
        *width = (uint32_t)wide, *height = (uint32_t)(wide >> 32);
        return;
    }
    int sw = 0, sh = 0;
    if (!host_screen_size(&sw, &sh)) sw = sh = 0;
    unsigned ws = 0, hs = 0;
    uint32_t an = 0, ad = 0;
    const int aspect_set = hos_wide_aspect_env(&an, &ad);
    const int follows =
        hos_wide_start_shape_of(aspect_set, an, ad, HOS_SETTING_START(ultrawide, 1) != 0, sw, sh, &ws, &hs);
    /* (none chosen: the game's own 2048 x 1152, 16:9; a headset's at an eye's shape from the 2560 x 1440 hos_output_size is
       then, the picture hos_main.c makes: hos_wide_eye) */
    if (!chosen && !hos_wide_eye(headset, ws, hs)) {
        *width = 2048, *height = 1152;
        return;
    }
    const uint32_t ow = hos_output_size(0), oh = hos_output_size(1);
    unsigned w = 0, h = 0;
    hos_wide_shown(ow, oh, follows, headset, ws, hs, hos_wide_max_env(), &w, &h);
    *width = w, *height = h;
}
static void host_wide_sides(MkwVkWideSides *out) {   /* (MkwVkHost.wide_sides: the widescreen system mod's) */
    GameWideSides g = {0.0f, 0, 0, 1};
    hos_wide_ui_tick(&g);
    out->x0 = g.x0, out->side = g.side, out->possible = g.possible, out->world = g.world;
}
int hos_mouse_pointer(MkwVkPointer *out);   /* display.c, posix/display_sdl.c */
int hos_keyboard_counts(int key);   /* nn_hid.c: the keyboard acceptance policy */
static uint8_t *host_romfs_read(const char *rel, size_t *n, size_t limit) { return hos_romfs_read(rel, n, limit); }
static void host_romfs_free(void *p) { free(p); }
const char *hos_options_file(void);   /* options_path.c */

/* (longshot) single key presses, by Windows' virtual key, for the renderer (MkwVkHost.take_key_press: the Insert menu's
   keys): the window notes each press, not a held key's repeats (host/display.c WM_KEYDOWN,
   host/posix/display_sdl.c's key-down events). A press the control bridge sent is kept as such
   (MKW_VK_KEY_PRESS_BRIDGE): the menu takes it whatever has the desktop's focus; the window's own need the focus. */
static unsigned char menu_key_press[256];
static unsigned char game_key_press[256];   /* (the game's own latch, the mods' actions': hos_key_take_presses) */
void hos_vk_note_key_press(unsigned key) {
    if (key < sizeof menu_key_press) __atomic_fetch_or(&menu_key_press[key], MKW_VK_KEY_PRESS_OWN, __ATOMIC_RELAXED);
    if (key < sizeof game_key_press) __atomic_store_n(&game_key_press[key], 1, __ATOMIC_RELAXED);
}
void hos_vk_note_bridge_key_press(unsigned key) {
    if (key < sizeof menu_key_press) __atomic_fetch_or(&menu_key_press[key], MKW_VK_KEY_PRESS_BRIDGE, __ATOMIC_RELAXED);
    if (key < sizeof game_key_press) __atomic_store_n(&game_key_press[key], 1, __ATOMIC_RELAXED);
}
/* (the wheel turned in play, not over the UI: each notch (120, as Windows counts it; a touchpad's fractions added up,
   a turn back starting again) a press of the game's latch alone, under the codes key_names gives the wheel's two ways
   (WheelUp 0x0E, WheelDown 0x0F, unassigned by Windows): a mod's action may be bound to one. Never the menu's latch:
   the Insert menu has the wheel as itself. Several notches between two frames are one press. The window's thread only) */
void hos_vk_note_wheel(int delta) {
    static int rest;
    if ((rest > 0 && delta < 0) || (rest < 0 && delta > 0)) rest = 0;
    rest += delta;
    if (rest >= 120 || rest <= -120) {
        __atomic_store_n(&game_key_press[rest > 0 ? 0x0E : 0x0F], 1, __ATOMIC_RELAXED);
        rest %= 120;
    }
}
void hos_key_take_presses(uint8_t out[32]) {
    memset(out, 0, 32);
    for (unsigned vk = 1; vk < sizeof game_key_press; vk++)
        if (__atomic_exchange_n(&game_key_press[vk], 0, __ATOMIC_RELAXED)) out[vk >> 3] |= (uint8_t)(1u << (vk & 7));
}
int hos_vk_take_key_press(int key) {
    if ((unsigned)key >= sizeof menu_key_press) return 0;
    const int got = __atomic_exchange_n(&menu_key_press[key], 0, __ATOMIC_RELAXED);
    return got & MKW_VK_KEY_PRESS_BRIDGE ? MKW_VK_KEY_PRESS_BRIDGE : got;   /* (both: the bridge's, so it counts) */
}
#define host_take_key_press hos_vk_take_key_press

/* (longshot) the FPS counter's Breakdown: this thread's sleeps so far (host/hos_thread.c) */
extern _Thread_local int64_t hos_slept_ns[2];
extern volatile int64_t hos_acquire_slept_ns;
extern volatile int hos_fps_timing;
int64_t hos_poll_asleep_ns(void);   /* (the present poll's sleeps, the one it is in included: PerfInstr) */
static void host_fps_timing(int on) { __atomic_store_n(&hos_fps_timing, on != 0, __ATOMIC_RELAXED); }
int hos_thread_times_of(const char *name, int64_t out[3]);   /* (hos_thread.c) */
extern volatile int64_t hos_acquire_cpu_ns;   /* (nn_vi.c: the acquire phase's CPU time) */
static int host_main_thread_times(int64_t out[4]) {
    out[3] = __atomic_load_n(&hos_acquire_cpu_ns, __ATOMIC_RELAXED);
    return hos_thread_times_of("sead::MainThread", out);
}
/* (version 28) the renderer's C++ allocations that its new_handler gave up on: the size is not known there */
static void host_out_of_memory(const char *what) { hos_alloc_gave_up(0, what); }
static void host_slept_ns(int64_t out[2]) {
    out[0] = hos_poll_asleep_ns();
    out[1] = hos_slept_ns[1] + __atomic_load_n(&hos_acquire_slept_ns, __ATOMIC_RELAXED);
}

/* (longshot) MkwVkHost.ab_value (version 36): host/hos.h's hos_ab_value, an inline function, as one the renderer can call. Its
   cost outside an A/B is one load, as for the host's own readers */
static int host_ab_value(const char *name, int normal) { return hos_ab_value(name, normal); }

/* (longshot) typed text for the Insert menu's text fields (MkwVkHost.take_text): the window's thread puts each character and
   editing key in (host/display.c WM_CHAR and WM_KEYDOWN, host/posix/display_sdl.c SDL's text input and key events), the menu
   takes them out at its frames, in order. Nothing is kept while no field has the keyboard, and the window then takes no text
   (SDL's text input stopped: no input method's window over the game) */
void hos_display_paste(void);   /* display.c, posix/display_sdl.c: the clipboard's first line put in, on the window's thread */
void hos_display_text_area(void);   /* (version 66, the same files: the input method's windows placed again, hos_text_area) */
void hos_display_clipboard(void);   /* (version 66: the clipboard written, hos_clipboard_take) */
void hos_display_cursor(uint32_t shape);   /* (version 88, the same files: the cursor's shape, MKW_UI_CURSOR_*) */
void hos_display_ui_hits(const float *rects, uint32_t n, uint32_t width, uint32_t height, uint32_t waiting);   /* (version 100, the same files: where a click is the UI's) */
/* (version 94, the same files: the pop-out system windows, MkwVkHost.popouts_able, popouts, popout_show) */
int hos_display_popouts_able(void);
int hos_display_popouts(const struct MkwUiPopoutAsk *want, uint32_t nwant, MkwVkPopout *got, uint32_t max);
void hos_display_popout_show(uint64_t key, const void *bgra, uint32_t w, uint32_t h, uint32_t stride);
enum { TEXT_QUEUE = 256 };
/* Private queue tag, stripped before take_text returns. Clipboard delivery is
   asynchronous: a controller's explicit paste must survive Keyboard Auto/Off. */
#define TEXT_PASTED 0x80000000u
static SRWLOCK text_lock = SRWLOCK_INIT;
static uint32_t text_queue[TEXT_QUEUE];
static unsigned text_first, text_n;
static volatile LONG text_focus;
/* whether a field has the keyboard (the window's thread: whether to take text and editing keys) */
int hos_text_focus(void) { return InterlockedCompareExchange(&text_focus, 0, 0); }
/* a character typed (a Unicode code point) or HOS_TEXT_KEY | an editing key; dropped while no field has the keyboard, or when
   the menu has not taken the last TEXT_QUEUE (it takes them at every frame), or when the keyboard policy refused it AT THIS
   EVENT. The refusal belongs at the event, not at the drain: the policy flips when a controller hot-plugs or unplugs, and
   judging at the drain lost input the player was allowed (text typed before a pad connected, dropped mid-frame) while a
   later unplug replayed presses that had been dropped (an old Enter or Escape). Pasted characters keep their source and
   survive the row whatever it says: the controller's Paste asked for them, not the keyboard. */
void hos_text_put(uint32_t c) {
    if (!hos_text_focus()) return;
    if (!(c & TEXT_PASTED) && !hos_keyboard_counts(0)) return;
    AcquireSRWLockExclusive(&text_lock);
    if (text_n < TEXT_QUEUE) text_queue[(text_first + text_n++) % TEXT_QUEUE] = c;
    ReleaseSRWLockExclusive(&text_lock);
}
/* Clipboard characters keep their source until dequeue; keyboard paste shortcuts
   check the policy before asking for the clipboard, controller paste does not. */
void hos_text_paste(uint32_t c) { hos_text_put(c | TEXT_PASTED); }
/* UTF-8 typed (SDL's text input) or pasted (first_line: up to its first line break), a character at a time; a broken
   sequence is left out */
void hos_text_put_utf8(const char *s, int first_line) {
    while (s && *s) {
        const unsigned char b = (unsigned char)*s++;
        const int more = b < 0x80 ? 0 : (b & 0xe0) == 0xc0 ? 1 : (b & 0xf0) == 0xe0 ? 2 : (b & 0xf8) == 0xf0 ? 3 : -1;
        uint32_t c = more == 0 ? b : more == 1 ? b & 0x1fu : more == 2 ? b & 0x0fu : b & 0x07u;
        int got = 0;   /* (continuation bytes taken; the byte that broke a sequence is read again as a character's first) */
        while (more > 0 && got < more && ((unsigned char)*s & 0xc0) == 0x80) c = c << 6 | ((unsigned char)*s++ & 0x3fu), got++;
        if (more < 0 || got < more) continue;
        if (first_line && (c == '\n' || c == '\r')) break;
        if (first_line) hos_text_paste(c); else hos_text_put(c);
    }
}
/* (version 66) the input method's composition, as the window's thread last had it (UTF-8; its caret in bytes, -1 its end) */
static char text_compose[256];
static int text_compose_n, text_compose_caret = -1;
static int host_take_text(int focus, uint32_t *out, int max) {
    InterlockedExchange(&text_focus, focus != HOS_TEXT_OFF);
    if (focus == HOS_TEXT_PASTE) hos_display_paste();
    int n = 0;
    AcquireSRWLockExclusive(&text_lock);
    if (focus == HOS_TEXT_OFF) text_n = 0, text_compose_n = 0, text_compose_caret = -1;
    /* (no policy filter here: what reached the queue was allowed at its own event, and a later flip of the row or a
       controller hot-plug must neither lose it nor replay one that was refused at its event. Pasted characters carry
       TEXT_PASTED through to the menu, which tells keyboard typing from the controller's Paste) */
    for (; n < max && text_n; n++, text_n--, text_first = (text_first + 1) % TEXT_QUEUE)
        out[n] = text_queue[text_first] & ~TEXT_PASTED;
    ReleaseSRWLockExclusive(&text_lock);
    return n;
}
/* the window's thread: the input method's composition now (UTF-8, "" or NULL none), its caret caret_chars characters in (-1
   its end); cut at a character to fit */
void hos_text_compose(const char *utf8, int caret_chars) {
    size_t n = utf8 ? strlen(utf8) : 0;
    if (n >= sizeof text_compose) {
        n = sizeof text_compose - 1;
        while (n && ((unsigned char)utf8[n] & 0xc0) == 0x80) n--;
    }
    int caret = -1;
    if (caret_chars >= 0) {   /* (characters to bytes) */
        size_t at = 0;
        for (int k = 0; k < caret_chars && at < n; k++)
            do at++; while (at < n && ((unsigned char)utf8[at] & 0xc0) == 0x80);
        caret = (int)at;
    }
    AcquireSRWLockExclusive(&text_lock);
    if (hos_text_focus()) {
        if (n) memcpy(text_compose, utf8, n);
        text_compose_n = (int)n, text_compose_caret = caret;
    }
    ReleaseSRWLockExclusive(&text_lock);
}
static int host_text_compose(char *out, int max, int *caret) {
    AcquireSRWLockExclusive(&text_lock);
    int n = text_compose_n < max ? text_compose_n : 0;   /* (out of room: none, rather than a piece) */
    if (n && out) memcpy(out, text_compose, (size_t)n);
    if (caret) *caret = n ? text_compose_caret : -1;
    ReleaseSRWLockExclusive(&text_lock);
    return n;
}
/* (version 66) where a field's caret is, as fractions of the window's picture: the window's thread places the input method's
   windows there (hos_text_area) */
static float text_area_at[4];
static LONG text_area_serial, text_area_read;
static void host_text_area(const float r[4], uint32_t width, uint32_t height) {
    if (!r || !width || !height) return;
    const float f[4] = {r[0] / (float)width, r[1] / (float)height, r[2] / (float)width, r[3] / (float)height};
    AcquireSRWLockExclusive(&text_lock);
    const int same = !memcmp(f, text_area_at, sizeof f);
    if (!same) memcpy(text_area_at, f, sizeof f), text_area_serial++;
    ReleaseSRWLockExclusive(&text_lock);
    if (!same) hos_display_text_area();
}
/* the window's thread: 1 and the caret's place (fractions of the client area) when it moved since the last call */
int hos_text_area(float out[4]) {
    AcquireSRWLockExclusive(&text_lock);
    const int moved = text_area_read != text_area_serial;
    if (moved) memcpy(out, text_area_at, sizeof text_area_at), text_area_read = text_area_serial;
    ReleaseSRWLockExclusive(&text_lock);
    return moved;
}
/* (version 66) text for the system's clipboard, copied: the window's thread writes it (hos_clipboard_take) */
static char *clipboard_next;
/* (version 73) the scene buffer as the host picks it (host/nn_vi.c realtime_step) */
extern volatile int hos_scene_rgba16f;   /* (host/nn_vi.c) */
static int host_scene_rgba16f(void) { return hos_scene_rgba16f; }
static void host_clipboard_put(const char *utf8, size_t len) {
    if (!utf8 || !len || len > (1u << 20)) return;
    char *c = (char *)malloc(len + 1);
    if (!c) return;
    memcpy(c, utf8, len), c[len] = 0;
    AcquireSRWLockExclusive(&text_lock);
    char *old = clipboard_next;
    clipboard_next = c;
    ReleaseSRWLockExclusive(&text_lock);
    free(old);
    hos_display_clipboard();
}
/* the window's thread: the text to put on the clipboard (NUL-terminated UTF-8, the caller's to free), NULL none */
char *hos_clipboard_take(void) {
    AcquireSRWLockExclusive(&text_lock);
    char *c = clipboard_next;
    clipboard_next = NULL;
    ReleaseSRWLockExclusive(&text_lock);
    return c;
}

int nvn_output_preview_request(uint32_t width, uint32_t height);
int nvn_program_bound(uint64_t serial);   /* (host/nvn_native.c) */
int nvn_gpu_snapshot(uint64_t gpu, void *dst, uint64_t n);   /* (host/nvn_native.c) */
#ifdef _WIN32
static uintptr_t host_vulkan_loader_proc(void) {
    HMODULE loader = LoadLibraryExA("vulkan-1.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!loader) return 0;
    FARPROC resolver = GetProcAddress(loader, "vkGetInstanceProcAddr");
    if (!resolver) FreeLibrary(loader);
    return (uintptr_t)resolver;
}
#endif

const char *hos_game_language_chosen(void);   /* (host/nn_applet.c, host/game_host.h) */
_Static_assert(sizeof(MkwVkFocalEllipse) == sizeof(GameFocalEllipse), "MkwVkFocalEllipse must match GameFocalEllipse");
_Static_assert(sizeof(MkwVkFocalState) == sizeof(GameFocalState), "MkwVkFocalState must match GameFocalState");
static int host_focal_state(MkwVkFocalState *out) {
    if (!out) return 0;
    GameFocalState g;
    if (!game_focal_state(&g)) return 0;
    for (int i = 0; i < 4; i++) {
        out->ellipses[i].u = g.ellipses[i].u;
        out->ellipses[i].v = g.ellipses[i].v;
        out->ellipses[i].rx = g.ellipses[i].rx;
        out->ellipses[i].ry = g.ellipses[i].ry;
    }
    out->ellipse_count = g.ellipse_count;
    out->cut_reset = g.cut_reset;
    return 1;
}
static const MkwVkHost vk_host = {
    .version = MKWVK_API_VERSION,
    .log = host_log,
    .guest_base = hos_guest_base,
    .guest_size = hos_guest_size,
    .gpu_ptr = hos_gpu_ptr,
    .gpu_guest = nvn_gpu_guest,
    .gpu_read = nvn_gpu_read,
    .gpu_write = nvn_gpu_write,
    .collect_written = host_collect,
    .free_pages = host_free_pages,
    .mark_written = host_mark_written,
    .ticks = hos_ticks,
    .now_ns = hos_now_ns,
    .tex_level_offset = nvn_tex_level_offset,
    .fmt_bpb = nvn_fmt_bpb,
    .tex_level_tiles = nvn_tex_level_tiles,
    .tex_linear_stride = nvn_tex_linear_stride,
    .depth_minus_w = nvn_depth_minus_w,
    .gpu_pools = hos_gpu_pools,
    .maps_generation = hos_gpu_maps_generation,
    .vmap_generation = nvn_vmap_generation,
    .reserved_cpus = hos_reserved_cpus,
    .collect_written_in = host_collect_in,
    .watch_guest_writes = host_watch_guest_writes,
    .pad_raw = hos_pad_raw,
    .binding = game_binding,
    .aspect_ratio = host_aspect_ratio,
    .take_key_press = host_take_key_press,
    .pointer = hos_mouse_pointer,
    .log_flush = hos_log_flush,
    .prompt_face = hos_prompts_face,
    .wide_sides = host_wide_sides,
    .slept_ns = host_slept_ns,
    .fps_timing = host_fps_timing,
    .prompts_live = hos_prompts_live_parts,
    .take_text = host_take_text,
    .options_path = hos_options_file,
    .perf_info = hos_perf_info,
    .main_thread_times = host_main_thread_times,
    .out_of_memory = host_out_of_memory,
    .perf_tracking = hos_perf_tracking,
    .ab_frame = hos_ab_frame,   /* (version 34, longshot: the frame trace's ab_side, host/hos_ab.c) */
    .ab_value = host_ab_value,   /* (version 36, longshot: a renderer switch's A/B value, host/hos_ab.c) */
    .output_preview_request = nvn_output_preview_request,
#ifdef _WIN32
    .vulkan_loader_proc = host_vulkan_loader_proc,
#else
    .vulkan_loader_proc = NULL,
#endif
    .romfs_read = host_romfs_read,
    .romfs_free = host_romfs_free,   /* (version 46, longshot: the RomFS through host/romfs.h; 47: its only way) */
    /* (version 49, longshot: the game side, game/game.h: its settings and the post-process passes (83: no options-file lines);
       version 48's game_menu_rows is gone with game/menu/rows.c) */
    .game_setting_count = game_setting_count,
    .game_setting_row = game_setting_row,
    .game_setting_get = game_setting_get,
    .game_setting_set = game_setting_set,
    .game_post_passes = game_post_passes,
    .builder_perf_send = game_builder_perf_send,
    .game_texture_replacement = game_texture_replacement,
    .game_texture_replacement_image = game_texture_replacement_image,
    .game_texture_replacement_free = game_texture_replacement_free,   /* (version 54, longshot: texture packs, game/game.h) */
    .game_post_report = game_post_report,
    .game_world_draws = game_world_draws,   /* (version 55, longshot: the mods' screen effects' reports and world layer) */
    .game_world_models = game_world_models,   /* (version 56, longshot: the world layer's models) */
    .ui_present = game_ui_present,
    .ui_theme = game_ui_theme,
    .ui_begin = game_ui_begin,
    .ui_font = game_ui_font,   /* (version 64, longshot: UI, game/game.h over game/crates/ui) */
    .engine_text = game_engine_text,   /* (version 65, longshot: the engine's own texts, game/game.h) */
    .text_compose = host_text_compose,
    .text_area = host_text_area,
    .clipboard_put = host_clipboard_put,   /* (version 66, longshot: UI's input method and clipboard) */
    .game_program_hooks = game_program_hooks,
    .game_coat = game_coat,   /* (longshot: a mod's coat over what faces the sky, game/game.h) */
    .game_programs_seen = game_programs_seen,   /* (version 72, longshot: the mods' program hooks, game/game.h) */
    .scene_rgba16f = host_scene_rgba16f,   /* (version 73, longshot: the scene buffer RGBA16F, host/nn_vi.c) */
    .game_settings_changed = game_settings_changed,   /* (version 77, #2434: the bug report's changed settings, game/game.h) */
    .turf_actor_position = game_turf_actor_position,   /* (version 81, longshot: Link's place for the simulated turf, game/game.h, #2772) */
    .game_language = hos_game_language_chosen,   /* (version 83, #2434: the language the game plays in, host/nn_applet.c) */
    .builder_bug_report = game_builder_bug_report,   /* (version 85, longshot: the Bug report, the builder's, game/game.h) */
    .cursor = hos_display_cursor,   /* (version 88, longshot: UI's cursor shape, host/display.c, host/posix/display_sdl.c) */
    .game_settings = game_settings,   /* (version 89: the settings, read before mkwvk_init reads any of them) */
    .game_settings_at_start = game_settings_at_start,
    .game_reshade_presets = game_reshade_presets,   /* (version 90, longshot: the ReShade presets installed, game/game.h) */
    .game_reshade_release = game_reshade_release,
    .game_reshade_generation = game_reshade_generation,
    .game_texture_replacements_generation = game_texture_replacements_generation,   /* (version 93, longshot: texture packs while the game runs) */
    .popouts_able = hos_display_popouts_able,
    .popouts = hos_display_popouts,
    .popout_show = hos_display_popout_show,   /* (version 94, longshot: the pop-out windows, the same files) */
    .game_fog_palette_next = game_fog_palette_next,   /* (version 95: fog palette load notifications, game/game.h) */
    .output_picture = host_output_picture,   /* (version 96, longshot) */
    .mark_older = host_mark_older,
    .page_written = host_page_written,   /* (version 97, longshot: one page's write mark, for a read of a page under repair) */
    .ui_hits = hos_display_ui_hits,   /* (version 100, longshot: a click over a UI window is the UI's, the same files) */
    .nvn_program_bound = nvn_program_bound,   /* (version 103, longshot: a released program's code kept while a recording binds it) */
    .nvn_gpu_snapshot = nvn_gpu_snapshot,   /* (version 103, longshot: and read by a copy that holds the mapping, commits nothing) */
    .focal_state = host_focal_state,
#if defined(__APPLE__)
    /* (macOS: the Vulkan library and extensions SDL loaded, the import pins, and the Metal cache's check; vk_api.h) */
    .vulkan_library = hos_darwin_vulkan_library,
    .vulkan_extensions = hos_darwin_vulkan_extensions,
    .guest_import_pin = hos_posix_guest_import_pin,
    .guest_import_unpin = hos_posix_guest_import_unpin,
    .guest_backing_generation = hos_posix_guest_backing_generation,
    .metal_cache_check = hos_darwin_metal_cache_check,
#endif
};

static const MkwVkRenderer *vk;   /* the Vulkan back end, when it was chosen and started */
static HMODULE vk_module;   /* (the last back end loaded: rx_close_asked) */
/* (longshot) its mkwvk_texture_decode (hos_texture_decode), set once the module is loaded: before its start, which can take
   minutes (the shaders prepared) */
static void *texture_decoder;
/* (longshot) its headset's controllers (gpu/vk/vk_headset_controls.cpp, looked up by name as the decoder is): host/headset_pad.c */
static void *headset_pad_fn, *headset_rumble_fn;
/* (#2434) the renderer from just before its start, for rx_startup_view: the start-up screen is presented from inside the
   start, while vk is still NULL */
static void *startup_renderer;

/* The game registers its first textures and samplers before the window's thread starts the renderer (NVN is up
   first): those calls are kept here and given to the renderer rx_start chose, in order. Without that the Vulkan back
   end never knew the first ~0x60 texture slots, and lit geometry sampled them as its black dummy.
   The texels the game writes then (WriteTexels) are kept too, with a copy of their data: without a renderer they went
   nowhere (no WebGPU renderer to take them), and a texture filled so at boot kept zeros in its storage. The game's
   4x4 white placeholder is one: bound in place of the ground fog's depth, it read 0 and hid the ground fog at some camera
   angles. That happened when the window's thread started the renderer after the game had begun (windowed, not headless). */
typedef struct {
    int kind;   /* 0 texture registration, 1 sampler registration, 2 texture pool size, 3 texture finalized, 4 texture
                   made, 5 texels written */
    int id;
    nvn_tex t;
    nvn_view v;
    int has_view;
    nvn_samp_par p;
    /* (5: WriteTexels) */
    unsigned level, layer0;
    NVNcopyRegion r;
    uint64_t row, img;
    uint8_t *data;
} early_call;
static early_call *early;
static size_t n_early, cap_early;
static volatile LONG started;   /* rx_start chose (the calls go straight to the renderer from then on) */
static SRWLOCK early_lock = SRWLOCK_INIT;

static void forward(const early_call *c);
/* Keeps a call made before rx_start; 0 when the renderer is chosen already (the caller forwards it) */
static int keep_early(const early_call *c) {
    if (started) return 0;
    AcquireSRWLockExclusive(&early_lock);
    if (started) {
        ReleaseSRWLockExclusive(&early_lock);
        return 0;
    }
    if (n_early == cap_early) {
        cap_early = cap_early ? cap_early * 2 : 1024;
        early = (early_call *)realloc(early, cap_early * sizeof *early);
    }
    early[n_early++] = *c;
    ReleaseSRWLockExclusive(&early_lock);
    return 1;
}
/* rx_start: the kept calls given to the renderer chosen, then the gate opened */
static void flush_early(void) {
    AcquireSRWLockExclusive(&early_lock);
    size_t texels = 0;
    for (size_t i = 0; i < n_early; i++) {
        forward(&early[i]);
        if (early[i].kind == 5) texels++, free(early[i].data);
    }
    if (n_early)
        hos_log("rx: %zu texture and sampler calls made before the renderer started (%zu texel writes), given to it", n_early,
                texels);
    free(early);
    early = NULL, n_early = cap_early = 0;
    InterlockedExchange(&started, 1);
    ReleaseSRWLockExclusive(&early_lock);
}

/* dll: longshot_vk.dll (longshot_vk.so on Linux), the Vulkan back end: one export */
static const MkwVkRenderer *load_vulkan(const char *dll) {
    char path[MAX_PATH];
    const DWORD n = GetModuleFileNameA(NULL, path, MAX_PATH);
    char *slash = n ? (strrchr(path, '\\') ? strrchr(path, '\\') : strrchr(path, '/')) : NULL;   /* (linux: '/') */
    if (!slash || (size_t)(slash + 1 - path) + strlen(dll) >= sizeof path) return NULL;   /* (a path near MAX_PATH) */
    memcpy(slash + 1, dll, strlen(dll) + 1);
    HMODULE m = LoadLibraryA(path);
    if (!m) {
#ifdef _WIN32
        hos_log("rx: %s did not load (%lu): nothing is drawn", path, GetLastError());
#else   /* (why, as dlerror() said: a missing file, a glibc too old, a wrong ELF class. The line names the file
           LoadLibraryA opened, longshot_vk.so, and drops dlerror()'s leading "<that file>: ", so the path, home folder
           included, is in it once. wgr_start draws nothing) */
        char *ext = strrchr(path, '.');
        if (ext && !strcmp(ext, ".dll")) strcpy(ext, ".so");
        const char *why = hos_load_error();
        const size_t n_path = strlen(path);
        if (!strncmp(why, path, n_path) && !strncmp(why + n_path, ": ", 2)) why += n_path + 2;
        hos_log("rx: %s did not load (%s): nothing is drawn", path, why);
#endif
        return NULL;
    }
    vk_module = m;
    hos_start_mark("renderer");   /* (its library loaded) */
    (void)InterlockedExchangePointer((PVOID *)&texture_decoder, (void *)GetProcAddress(m, "mkwvk_texture_decode"));   /* (longshot) */
    (void)InterlockedExchangePointer((PVOID *)&headset_pad_fn, (void *)GetProcAddress(m, "mkwvk_headset_pad"));
    (void)InterlockedExchangePointer((PVOID *)&headset_rumble_fn, (void *)GetProcAddress(m, "mkwvk_headset_rumble"));
    mkwvk_init_fn init = (mkwvk_init_fn)(void *)GetProcAddress(m, "mkwvk_init");
    if (!init) {
        hos_log("rx: %s has no mkwvk_init: nothing is drawn", path);
        return NULL;
    }
    const MkwVkRenderer *r = init(&vk_host);
    if (!r) {
        hos_log("rx: mkwvk_init returned NULL: nothing is drawn");
        return NULL;
    }
    if (r->version != MKWVK_API_VERSION) {
        hos_log("rx: mkwvk_init version mismatch (%u vs %u): nothing is drawn", r->version, MKWVK_API_VERSION);
        return NULL;
    }
    return r;
}

int rx_start(void *hwnd) {
    /* (longshot: Vulkan, the only renderer; RX_BACKEND, which once picked the WebGPU one, is not read) */
    const char *dll = "longshot_vk.dll";
    const MkwVkRenderer *r = load_vulkan(dll);
    /* (the crash report's renderer: builder/crates/crash/src/facts.rs reads it. Before start(), which prepares the shaders: a crash in there
       is a crash of this renderer too) */
    if (r) hos_log("report: renderer Vulkan");
    (void)InterlockedExchangePointer((PVOID *)&startup_renderer, (void *)r);
    if (r && r->start(hwnd)) {
        vk = r;
        hos_log("rx: renderer: Vulkan (%s)", dll);
        flush_early();
        return 1;
    }
    if (r) hos_log("rx: the Vulkan back end could not start on the window: nothing is drawn");
    const int ok = wgr_start(hwnd);
    if (ok) hos_log("report: renderer WebGPU (no usable Vulkan device)");
    flush_early();
    return ok;
}
/* (longshot) longshot --prepare-shaders: the Vulkan back end started with no window and no game, which prepares
   every shader in its start (gpu/vk/vk_main.cpp started_up) and is then let go. 0 when there is no usable Vulkan */
int rx_prepare_shaders(void) {
    const MkwVkRenderer *r = load_vulkan("longshot_vk.dll");
    return r && r->start(NULL);
}
/* (longshot) the window is being closed: a back end still preparing its shaders stops and keeps what it made first (a few
   seconds at most). One without the export (an older one) has nothing to keep */
#ifndef _WIN32
/* Startup failure and all close callers share one claim, before either can end the process or clean up. */
static int rx_end_claim;   /* 0 neither, 1 close, 2 startup failure */
int rx_start_failure_claim(void) {
    int expected = 0;
    return __atomic_compare_exchange_n(&rx_end_claim, &expected, 2, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE);
}
#endif
void rx_close_asked(void) {
#ifndef _WIN32
    int expected = 0;
    if (!__atomic_compare_exchange_n(&rx_end_claim, &expected, 1, 0, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE) && expected == 2) {
        /* The renderer has already claimed the failure and will exit; do not race it with close cleanup. */
        for (;;) Sleep(1000);
    }
#endif
    /* (first, before anything that takes time: the player asked to quit, so however the process ends from here (a second
       close of a window that stopped answering) the crash window says nothing; a crash still counts: builder/crates/crash/src/facts.rs) */
    void hos_crash_quit_asked(void);
    hos_crash_quit_asked();
    /* (then a game held by Pause in background goes on, before the renderer's close waits for frames presented) */
    void hos_background_close_asked(void);
    hos_background_close_asked();
    if (!vk_module) return;
    void (*close_asked)(void) = (void (*)(void))(void *)GetProcAddress(vk_module, "mkwvk_close_asked");
    if (close_asked) close_asked();
}
/* (longshot) the back end's CPU texture decoder (gpu/vk/texture_decode.cpp mkwvk_texture_decode, looked up by name as
   mkwvk_close_asked is), for the game side's upscale recipes (game/crates/longshot-game textures.rs), any thread: its answer
   (1, 0, -1: vk_api.h's mkwvk_texture_decode_fn), -2 while rx_start has not loaded the back end yet (ask again later), -3
   when there will be none (the back end did not load, or has no such export) */
int hos_texture_decode(uint32_t format, uint32_t width, uint32_t height, uint32_t block_height_log2, const void *data,
                       uint64_t size, uint8_t *rgba) {
    void *const d = InterlockedCompareExchangePointer((PVOID *)&texture_decoder, NULL, NULL);
    if (!d) return InterlockedOr(&started, 0) ? -3 : -2;
    return ((mkwvk_texture_decode_fn)d)(format, width, height, block_height_log2, data, size, rgba);
}
/* (longshot) the headset's controllers now (vk_api.h mkwvk_headset_pad_fn): 1 filled, 0 none (no renderer yet, an older one, or
   no headset session running). Any thread */
int hos_headset_read(MkwVkHeadsetPad *out) {
    void *const f = InterlockedCompareExchangePointer((PVOID *)&headset_pad_fn, NULL, NULL);
    return f ? ((mkwvk_headset_pad_fn)f)(out) : 0;
}
/* (longshot) each hand's vibration, 0 to 1 (vk_api.h mkwvk_headset_rumble_fn). Any thread */
void hos_headset_vibrate(float left, float right) {
    void *const f = InterlockedCompareExchangePointer((PVOID *)&headset_rumble_fn, NULL, NULL);
    if (f) ((mkwvk_headset_rumble_fn)f)(left, right);
}
void rx_resize(int width, int height) { vk ? vk->resize(width, height) : wgr_resize(width, height); }
const char *rx_describe(void) { return vk ? vk->describe() : wgr_describe(); }
void rx_stats(int64_t *draws, int64_t *skipped, int64_t *pipelines) {
    vk ? vk->stats(draws, skipped, pipelines) : wgr_stats(draws, skipped, pipelines);
}
void rx_nvn_submit(const uint64_t *handles, int n) { vk ? vk->nvn_submit(handles, n) : wgr_nvn_submit(handles, n); }
void rx_nvn_submit_q(const uint64_t *handles, int n, uint64_t queue) {
    if (vk && vk->nvn_submit_q) vk->nvn_submit_q(handles, n, queue);
    else rx_nvn_submit(handles, n);
}
uint64_t rx_nvn_fence(void) { return vk ? vk->nvn_fence() : wgr_nvn_fence(); }
uint64_t rx_nvn_fence_q(uint64_t queue) { return vk && vk->nvn_fence_q ? vk->nvn_fence_q(queue) : rx_nvn_fence(); }
uint64_t rx_nvn_pushed(void) { return vk ? vk->nvn_pushed() : wgr_nvn_pushed(); }
uint64_t rx_nvn_replayed(void) { return vk ? vk->nvn_replayed() : wgr_nvn_replayed(); }
int rx_nvn_skip_tail_wait(uint64_t fence, uint64_t timeout_ns) {
    return vk && vk->nvn_skip_tail_wait ? vk->nvn_skip_tail_wait(fence, timeout_ns) : -1;
}
int rx_nvn_wait(uint64_t fence, uint64_t timeout_ns) {
    return vk ? vk->nvn_wait(fence, timeout_ns) : wgr_nvn_wait(fence, timeout_ns);
}
void rx_wait_writebacks_reading(const void *p, uint64_t n) {
    vk ? vk->wait_writebacks_reading(p, n) : wgr_wait_writebacks_reading(p, n);
}
void rx_nvn_finish(void) { vk ? vk->nvn_finish() : wgr_nvn_finish(); }
static volatile LONG presents;   /* (the frames shown, for the camera jitter below) */
static uint64_t control_picture;

static void control_picture_note(const nvn_tex *t, const int crop[4]) {
    const unsigned tw = t ? t->d.width : 0, th = t ? t->d.height : 0;
    const int cropped = crop && crop[2] > 0 && crop[3] > 0;
    const unsigned w = cropped ? (unsigned)crop[2] : tw, h = cropped ? (unsigned)crop[3] : th;
    /* Keep both pairs in one snapshot. 16 bits per side covers the supported output sizes. */
    const uint64_t value = tw && th && tw <= UINT16_MAX && th <= UINT16_MAX && w <= UINT16_MAX && h <= UINT16_MAX
        ? (uint64_t)tw << 48 | (uint64_t)th << 32 | (uint64_t)w << 16 | h : 0;
    __atomic_store_n(&control_picture, value, __ATOMIC_RELAXED);
}

/* (#2434) the game's settings as a typed snapshot; what only the renderer knows. The renderer is of this host's version
   (mkwvk_init refuses another), so no member here checks a version: MKWVK_API_VERSION is a hash, never ordered */
int rx_settings_apply(const LsSettings *now, const LsSettings *at_start) {
    return vk && vk->settings_apply ? vk->settings_apply(now, at_start) : 0;
}
int rx_capabilities(LsCapabilities *out) {
    return vk && vk->capabilities ? vk->capabilities(out) : 0;
}
int rx_renderer_status(LsRendererStatus *out) {
    return vk && vk->renderer_status ? vk->renderer_status(out) : 0;
}
int rx_renderer_action(const LsRendererAction *action) {
    return vk && vk->renderer_action ? vk->renderer_action(action) : 0;
}
int rx_renderer_effects(const char *mod_id, LsEffectStatus *out, int cap) {
    return vk && vk->renderer_effects ? vk->renderer_effects(mod_id, out, cap) : 0;
}
int rx_output_preview(int op, uint32_t width, uint32_t height) {
    return vk && vk->output_preview ? vk->output_preview(op, width, height) : 0;
}
int rx_pipeline_list(LsPipelineList *out) {
    return vk && vk->pipeline_list ? vk->pipeline_list(out) : 0;
}
void rx_clipboard_put(const char *utf8, size_t len) {
    host_clipboard_put(utf8, len);
}
int rx_startup_view(LsStartupView *out) {
    const MkwVkRenderer *const r = (const MkwVkRenderer *)InterlockedCompareExchangePointer(&startup_renderer, NULL, NULL);
    return r && r->startup_view ? r->startup_view(out) : 0;
}
int rx_frame_stats(LsFrameStats *out, int detail) {
    return vk && vk->frame_stats ? vk->frame_stats(out, detail) : 0;
}
int rx_display_refresh_mhz(void) {
    return vk && vk->display_refresh_mhz ? vk->display_refresh_mhz() : 0;
}
/* The renderer's shader work under way, 0 none, and in *built its pipelines made so far (kept with no renderer). Any thread */
int rx_pipeline_builds(int64_t *built) {
    return vk && vk->pipeline_builds ? vk->pipeline_builds(built) : 0;
}
int rx_frame_samples(LsStatsColumn *out, int cap, int64_t since_ns) {
    return vk && vk->frame_samples ? vk->frame_samples(out, cap, since_ns) : 0;
}

/* The renderer's status as the host's reads take it per use (the menu holding input, HDR, dynamic resolution,
   the zstd answer, the render thread): asked at most once a millisecond on each thread, NULL with no renderer status */
const LsRendererStatus *rx_status(void) {
    static _Thread_local LsRendererStatus kept;
    static _Thread_local int64_t at;
    static _Thread_local int have;
    const int64_t now = hos_now_ns();
    if (at && now - at >= 0 && now - at < 1000000) return have ? &kept : NULL;
    at = now;
    kept.size = (uint32_t)sizeof(kept);
    have = rx_renderer_status(&kept) == 1 && kept.layout == LS_CAPS_LAYOUT && kept.size == (uint32_t)sizeof(kept);
    return have ? &kept : NULL;
}

int rx_menu_open(void) {
    return game_insert_menu_open();
}

/* what is up (the game's menu and UI), a JSON object for the control bridge's status; 0 with no renderer */
int rx_control_state(char *out, size_t cap) {
    if (cap) out[0] = 0;
    return vk ? game_menu_control_state(out, (int)cap) : 0;
}

int rx_control_picture(HosControlPicture *out) {
    const uint64_t value = __atomic_load_n(&control_picture, __ATOMIC_RELAXED);
    if (!value) return 0;
    *out = (HosControlPicture){(unsigned)(value >> 48), (uint16_t)(value >> 32),
                              (uint16_t)(value >> 16), (uint16_t)value};
    return 1;
}

static void nvn_present_with_generation(const nvn_tex *t, const int crop[4], uint64_t generation) {
    InterlockedIncrement(&presents);
    hos_slow_frame_present();   /* (HOS_SLOW_FRAMES: a late frame's samples written out, host/slow_frames.c) */
    hos_ab_present();   /* (longshot) HOS_AB: the frame counted for its side (host/hos_ab.c) */
    if (hos_control_on) control_picture_note(t, crop);
    if (t) {
        void hos_display_first_frame(void);
        hos_display_first_frame();
        static int framed;   /* (the first frame the game presents: host/start_timeline.h) */
        if (!framed) framed = 1, hos_start_mark("frame");
    }
    if (vk && generation && vk->nvn_present_trial) vk->nvn_present_trial(t, crop, generation);
    else if (vk) vk->nvn_present(t, crop);
    else wgr_nvn_present(t, crop);
}

void rx_nvn_present(const nvn_tex *t, const int crop[4]) { nvn_present_with_generation(t, crop, 0); }
void rx_nvn_present_trial(const nvn_tex *t, const int crop[4], uint64_t generation) {
    nvn_present_with_generation(t, crop, generation);
}
/* (longshot, the hook sites jitter.view*) the temporal upscaler's camera jitter (NVIDIA DLSS, AMD FSR 4: gpu/vk/vk_temporal.cpp): this frame's sub-pixel offset of the scene's projection, in clip
   space (what P[0][2] and P[1][2] get), into out, for the projection matrix at guest address projection (row major, as the
   game fills its views' uniform buffers from it); 0 when there is none: DLSS and FSR off (or a renderer without them: its status's
   jitter, the scene's size in pixels, is 0), or a projection that is not one of the picture's
   (gpu/vk/dlss_math.h dlss_jitter_clip: a shadow map's, the HUD's). The renderer reads the offset back from
   the camera's uniform buffer (gpu/vk/vk_temporal.cpp), so this only has to pick sub-pixel offsets that cover a pixel evenly:
   the Halton (2, 3) sequence, over as many frames as the upscaler's scale wants (HOS_OPT_DLSS_JITTER_PHASES: gpu/vk/dlss_math.h
   dlss_jitter_phases, 8 for DLAA up to 64). */
int hos_dlss_jitter_clip(uint64_t projection, float out[2]) {
    static SRWLOCK lock = SRWLOCK_INIT;
    static LONG at = -1;
    static MkwVkJitter jitter;
    MkwVkJitter sample;
    AcquireSRWLockExclusive(&lock);
    const LONG frame = presents;
    if (frame != at) {   /* (asked once a frame: the renderer's lock is not taken for every view) */
        at = frame;
        jitter = (MkwVkJitter){0};
        if (vk && vk->jitter_sample) vk->jitter_sample(&jitter);
    }
    sample = jitter;
    ReleaseSRWLockExclusive(&lock);
    float p[16];
    memcpy(p, GP(projection), sizeof p);
    extern volatile float hos_wide_ratio;
    return dlss_jitter_clip(p, hos_wide_ratio, (unsigned)frame, (int)sample.phases, (float)sample.width, (float)sample.height, out);
}
static void forward(const early_call *c) {
    switch (c->kind) {
    case 0: {
        const nvn_view *v = c->has_view ? &c->v : NULL;
        vk ? vk->nvn_register_texture(c->id, &c->t, v) : wgr_nvn_register_texture(c->id, &c->t, v);
        break;
    }
    case 1: vk ? vk->nvn_register_sampler(c->id, &c->p) : wgr_nvn_register_sampler(c->id, &c->p); break;
    case 2: vk ? vk->nvn_set_texture_pool_size(c->id) : wgr_nvn_set_texture_pool_size(c->id); break;
    case 3: vk ? vk->nvn_texture_released(&c->t) : wgr_nvn_texture_released(&c->t); break;
    case 4: if (vk && vk->nvn_texture_created) vk->nvn_texture_created(&c->t); break;
    case 5:
        vk ? vk->nvn_write_texels(&c->t, c->level, c->layer0, &c->r, c->data, c->row, c->img)
           : wgr_nvn_write_texels(&c->t, c->level, c->layer0, &c->r, c->data, c->row, c->img);
        break;
    }
}
void rx_nvn_register_texture(int id, const nvn_tex *t, const nvn_view *v) {
    if (!started && t) {
        early_call c = {0, id};
        c.t = *t;
        if (v) c.v = *v, c.has_view = 1;
        if (keep_early(&c)) return;
    }
    vk ? vk->nvn_register_texture(id, t, v) : wgr_nvn_register_texture(id, t, v);
}
void rx_nvn_register_sampler(int id, const nvn_samp_par *p) {
    if (!started && p) {
        early_call c = {1, id};
        c.p = *p;
        if (keep_early(&c)) return;
    }
    vk ? vk->nvn_register_sampler(id, p) : wgr_nvn_register_sampler(id, p);
}
void rx_nvn_set_texture_pool_size(int n) {
    if (!started) {
        early_call c = {2, n};
        if (keep_early(&c)) return;
    }
    vk ? vk->nvn_set_texture_pool_size(n) : wgr_nvn_set_texture_pool_size(n);
}
void rx_nvn_texture_released(const nvn_tex *t) {
    if (!started && t) {
        early_call c = {3, 0};
        c.t = *t;
        if (keep_early(&c)) return;
    }
    vk ? vk->nvn_texture_released(t) : wgr_nvn_texture_released(t);
}
int rx_output_preview_stage(const nvn_tex *targets) {
    return started && vk && vk->output_preview_stage && vk->output_preview_stage(targets);
}

int rx_output_preview_retired(uint64_t last_serial) {
    return started && vk && vk->output_preview_retired && vk->output_preview_retired(last_serial);
}

int rx_output_trial_phase(uint64_t serial, int cancel) {
    return started && vk && vk->output_trial_phase ? vk->output_trial_phase(serial, cancel) : OUTPUT_TRIAL_EXPIRED;
}

int rx_output_trial_publish(uint64_t serial, void (*apply)(void *, uint64_t), void *state) {
    return started && vk && vk->output_trial_publish && vk->output_trial_publish(serial, apply, state);
}

void rx_nvn_texture_created(const nvn_tex *t) {
    if (!started && t) {
        early_call c = {4, 0};
        c.t = *t;
        if (keep_early(&c)) return;
    }
    if (vk && vk->nvn_texture_created) vk->nvn_texture_created(t);
}
void hos_texture_storage_copying(uint64_t src, uint64_t dst, uint64_t size) {   /* (game_host.h) */
    if (started && vk && vk->nvn_storage_copying) vk->nvn_storage_copying(src, dst, size);
}
void hos_texture_storage_moves(void) {   /* (game_host.h) */
    if (started && vk && vk->nvn_storage_moves) vk->nvn_storage_moves();
}
static _Thread_local uint64_t moving_to, moving_n;   /* (the new place of the texture the game moves on this thread; n 0: none the renderer follows) */
void hos_texture_storage_moving(uint64_t src, uint64_t dst, uint64_t size, int to_work) {   /* (game_host.h) */
    const int follows = started && vk && vk->nvn_storage_moving && vk->nvn_storage_moving(src, dst, size, to_work);
    moving_to = dst, moving_n = follows ? size : 0;
}
int rx_nvn_storage_moving_to(uint64_t gpu, uint64_t n) {   /* [gpu, gpu + n) is in the new place of the texture this thread moves */
    return moving_n && gpu >= moving_to && gpu - moving_to < moving_n && n <= moving_n - (gpu - moving_to);
}
void rx_nvn_program_released(const nvn_prog *p) { vk ? vk->nvn_program_released(p) : wgr_nvn_program_released(p); }
void rx_nvn_program_created(const nvn_prog *p) {
    if (vk && vk->nvn_program_created) vk->nvn_program_created(p);
}
/* (longshot) A texture's texels read or written by the CPU (nvnTextureReadTexels / WriteTexels) wait in the Vulkan back end
   for the GPU to finish everything submitted before (vk_replay.cpp finish), and that work can itself wait for a signal the
   game's main thread makes later (seen with the next frame's work held at the game's frame limiter). The calling thread held its
   virtual core through that wait, and the main thread's frame needed a worker allowed on that core only: SceneLowPriority's
   WriteTexels at an area change (and BootupBackgroundWorkThread's at the boot) held core 2 for ~1 s (until the present gave
   up waiting for the signal, RX_VK_FRAME_GATE_MS), ModuleSystemWorker2 waited for it and the game stood still for that
   second. The core is given up for the call, as for an invalidate or a remap (below). HOS_TEXELS_KEEP_CORE=1: kept, as
   before (the switches' one rule: 1, true, yes or on) */
static int texels_keep_core(void) {
    static int keep = -1;
    if (keep < 0) keep = env_on("HOS_TEXELS_KEEP_CORE");
    return keep;
}
void rx_nvn_read_texels(const nvn_tex *t, unsigned level, unsigned layer0, const NVNcopyRegion *r, uint8_t *dst,
                        size_t row, size_t img) {
    const int away = texels_keep_core() ? 0 : hos_vcore_away();
    vk ? vk->nvn_read_texels(t, level, layer0, r, dst, row, img) : wgr_nvn_read_texels(t, level, layer0, r, dst, row, img);
    if (away) hos_vcore_back();
}
void rx_nvn_write_texels(const nvn_tex *t, unsigned level, unsigned layer0, const NVNcopyRegion *r, const uint8_t *src,
                         size_t row, size_t img) {
    if (!started && t && r && src) {   /* (kept with a copy of the data: the caller's buffer is its own again on return) */
        int bw = 1, bh = 1;
        const int bpb = nvn_fmt_bpb(t->d.format, &bw, &bh);
        if (bpb > 0 && bw > 0 && bh > 0 && r->width > 0 && r->height > 0) {
            const uint64_t wb = (uint64_t)((r->width + bw - 1) / bw) * (uint64_t)bpb, hb = (uint64_t)((r->height + bh - 1) / bh);
            const uint64_t depth = r->depth > 0 ? (uint64_t)r->depth : 1;
            /* (the bytes the copy reads: the last row of the last slice ends the data, whatever the strides) */
            const uint64_t n = (depth - 1) * img + (hb - 1) * row + wb;
            early_call c = {5, 0};
            c.t = *t, c.level = level, c.layer0 = layer0, c.r = *r, c.row = row, c.img = img;
            c.data = (uint8_t *)malloc(n);
            if (c.data) {
                memcpy(c.data, src, n);
                if (keep_early(&c)) return;
                free(c.data);
            }
        }
    }
    const int away = texels_keep_core() ? 0 : hos_vcore_away();   /* (the wait for the GPU: texels_keep_core above) */
    vk ? vk->nvn_write_texels(t, level, layer0, r, src, row, img)
       : wgr_nvn_write_texels(t, level, layer0, r, src, row, img);
    if (away) hos_vcore_back();
}
void rx_nvn_invalidate(uint64_t gpu, uint64_t size) {
    /* (longshot) nothing there it can wait for (the back end's lock-free look: nothing ever written back, no texture the GPU
       wrote): done with the core kept, as on the console, where the call is a cache operation. The game makes it per shape per
       view in its model work, each a release of the core and a wait for one again */
    if (vk && vk->nvn_invalidate_quick && vk->nvn_invalidate_quick(gpu, size)) return;
    /* The callback can wait for replay or GPU write-back: let another guest thread use this core meanwhile. */
    const int away = hos_vcore_away();
    vk ? vk->nvn_invalidate(gpu, size) : wgr_nvn_invalidate(gpu, size);
    if (away) hos_vcore_back();
}
int rx_guest_imported(uint64_t lo, uint64_t hi) {
    /* (mkw-recomp 16bc3bc: it takes the back end's pool lock, which the replay holds at times: no virtual core held) */
    const int away = hos_vcore_away();
    const int r = vk && vk->guest_imported ? vk->guest_imported(lo, hi) : 0;
    if (away) hos_vcore_back();
    return r;
}
/* (nvn_native.c: the CPU set an event's value) in order with the submits, for the GPU's waits on it */
/* (an input recording's playback sets the game's settings it holds through the game side: host/input_movie.c) */
void rx_option_set(int id, int value) { if (vk && vk->option_set) vk->option_set(id, value); }
/* (version 57) the Insert menu's settings as declarations, for the menu system mod (game/mods/menu, through longshot/settings-host) */
/* (longshot) the control bridge (host/control.c): the Vulkan back end's, none without it (0) */
int rx_control_frame_info(int64_t *presents, int64_t *draws, int *width, int *height) {
    if (!vk || !vk->frame_info) return 0;
    vk->frame_info(presents, draws, width, height);
    return 1;
}
int rx_control_shot(const char *path, int64_t after, void (*done)(void *ctx, int64_t present, int ok), void *ctx) {
    return vk && vk->shot ? vk->shot(path, after, done, ctx) : 0;
}
int rx_control_shot_pair(const char *path, int64_t after,
                         int (*done)(void*, int64_t, int, const char*), void *ctx) {
    return vk && vk->shot_pair ? vk->shot_pair(path, after, done, ctx) : 0;
}
/* The mods' screenshots (gfx.screenshot): each asked for is a ticket, its state in a ring of MOD_SHOTS words, the ticket
   times 4 plus its state (0 waiting, 1 written, 2 not written), which the renderer's writing thread sets when it is done.
   A ticket whose word holds another ticket is a lost one: more than MOD_SHOTS asked for since. */
#define MOD_SHOTS 256   /* (more than every mod's waiting shots together: the renderer takes 16 at once) */
static volatile int64_t mod_shots[MOD_SHOTS];
static volatile int64_t mod_shot_next;
static void mod_shot_done(void *ctx, int64_t present, int ok) {
    (void)present;
    const int64_t ticket = (int64_t)(intptr_t)ctx;
    int64_t want = ticket * 4;
    __atomic_compare_exchange_n(&mod_shots[ticket % MOD_SHOTS], &want, ticket * 4 + (ok ? 1 : 2), 0, __ATOMIC_ACQ_REL,
                                __ATOMIC_ACQUIRE);
}
int64_t hos_mod_screenshot(const char *path) {
    if (!path || !*path || !vk || !vk->shot_full) return 0;
    const int64_t ticket = __atomic_add_fetch(&mod_shot_next, 1, __ATOMIC_ACQ_REL);
    __atomic_store_n(&mod_shots[ticket % MOD_SHOTS], ticket * 4, __ATOMIC_RELEASE);
    if (!vk->shot_full(path, mod_shot_done, (void *)(intptr_t)ticket)) {
        __atomic_store_n(&mod_shots[ticket % MOD_SHOTS], ticket * 4 + 2, __ATOMIC_RELEASE);
        return 0;
    }
    return ticket;
}
int hos_mod_screenshot_state(int64_t ticket) {
    if (ticket <= 0) return 2;
    const int64_t w = __atomic_load_n(&mod_shots[ticket % MOD_SHOTS], __ATOMIC_ACQUIRE);
    return w / 4 == ticket ? (int)(w % 4) : 2;
}
/* The game side's settings for the control bridge (control.h's game_setting): each with a value (a toggle, a slider, a
   choice) its settings service lists, every mod's (a script mod's too, from its start on), the renderer's menu or not */
static int control_game_value_row(const GameSettingRow *r) {
    return r && r->key && (r->kind == GAME_SETTING_TOGGLE || r->kind == GAME_SETTING_SLIDER || r->kind == GAME_SETTING_CHOICE);
}
static void control_game_fill(HosControlSetting *out, const GameSettingRow *r, int value) {
    memset(out, 0, sizeof *out);
    snprintf(out->key, sizeof out->key, "%s", r->key);
    snprintf(out->name, sizeof out->name, "%s", r->label ? r->label : r->key);
    snprintf(out->tab, sizeof out->tab, "%s", r->tab ? r->tab : "");
    out->lo = r->kind == GAME_SETTING_SLIDER ? r->lo : 0;
    out->hi = r->kind == GAME_SETTING_TOGGLE ? 1 : r->kind == GAME_SETTING_CHOICE ? (r->nchoices > 0 ? r->nchoices - 1 : 0) : r->hi;
    out->step = r->kind == GAME_SETTING_SLIDER && r->step > 0 ? r->step : 1;
    out->value = value, out->restart = r->restart, out->fixed = 0;
    game_setting_text(r->key, value, out->text, sizeof out->text);
}
int rx_control_game_setting(int index, HosControlSetting *out) {
    const int n = game_control_setting_count();
    for (int i = 0, k = 0; i < n; i++) {
        const GameSettingRow *r = game_control_setting_row(i);
        if (!control_game_value_row(r) || k++ != index) continue;
        control_game_fill(out, r, game_setting_get(r->key));
        return 1;
    }
    return 0;
}
int rx_control_game_setting_set(const char *key, int value, HosControlSetting *out) {
    const int n = game_control_setting_count();
    for (int i = 0; i < n && key; i++) {
        const GameSettingRow *r = game_control_setting_row(i);
        if (!control_game_value_row(r) || strcmp(r->key, key)) continue;
        HosControlSetting range;
        control_game_fill(&range, r, 0);
        const int v = value < range.lo ? range.lo : value > range.hi ? range.hi : value;
        game_setting_set(r->key, v);   /* (made at the game's next frame, as the menu's change) */
        control_game_fill(out, r, v);
        return 1;
    }
    return 0;
}
int rx_control_turf_stats(MkwVkTurfStats *out) {
    return vk && vk->turf_stats && vk->turf_stats(out);
}
void rx_nvn_event_signal(uint64_t gpu, uint32_t value) {
    if (vk && vk->nvn_event_signal) vk->nvn_event_signal(gpu, value);
}
/* (nvn_native.c: virtual pages about to be unmapped or remapped) the Vulkan back end writes what the GPU drew there into
   their memory first */
void rx_nvn_vmap_changing(uint64_t gpu, uint64_t size) {
    /* (mkw-recomp 16bc3bc: it may wait for the replay and the GPU's texels: no virtual core held meanwhile) */
    const int away = hos_vcore_away();
    if (vk && vk->nvn_vmap_changing) vk->nvn_vmap_changing(gpu, size);
    if (away) hos_vcore_back();
}
void rx_nvn_pool_created(uint64_t gpu, uint64_t size) {
    if (vk && vk->nvn_pool_created) vk->nvn_pool_created(gpu, size);
}
