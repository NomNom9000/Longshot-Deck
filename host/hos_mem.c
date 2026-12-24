/* Guest memory map: the system region (our own objects), the heap, address regions.
   The whole 4 GB window is committed up front (hos_main.c), so "mapping" here is only bookkeeping and zeroing. */
#include "hos.h"
#include "options_path.h"   /* (hos_options_run_set: the run's Output resolution) */
#include "game_settings.h"   /* (HOS_SETTING_START: system/memory-settings:memory_mb) */
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifdef TRACY_ENABLE
#define HT_WRAP_LOCKS   /* (LONGSHOT_TRACY: this file's locks that have to wait are zones) */
#include "hos_tracy.h"
#endif
static SRWLOCK lock = SRWLOCK_INIT;
#define LOCK() AcquireSRWLockExclusive(&lock)
#define UNLOCK() ReleaseSRWLockExclusive(&lock)
#else
#include <pthread.h>
#include <sys/mman.h>
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
#define LOCK() pthread_mutex_lock(&lock)
#define UNLOCK() pthread_mutex_unlock(&lock)
#endif

uint64_t hos_heap_size, hos_heap_used, hos_total_memory, hos_program_size;
static uint64_t sys_next = HOS_SYSTEM_BASE;
static uint64_t mapped_bytes, mapped_peak, mapped_logged;
/* The output preview uses a host-owned region charged for the life of this run. */
static uint64_t output_boot_addr, output_boot_bytes;
static int output_boot_enabled;
static unsigned output_page_changes;
static int64_t pages_count_locked(uint64_t addr, uint64_t size, int map);
/* (longshot, #3496) The pages the game has given back (FreeMemoryPages, a freed address region, svc UnmapPhysicalMemory, a smaller
   heap) until it maps them again (AllocateMemoryPages, a new region, svc MapPhysicalMemory, a larger heap). A page given back may
   still read: Linux keeps the window mapped and zeroes it, and pages under a Vulkan import stay committed, zeroed, on either
   system. So a read that succeeds is no proof the game still keeps bytes there: hos_pages_given_back answers for a range (the
   renderer's copy of a released program's code, nvn_native.c nvn_gpu_snapshot). Marked before the pages are zeroed or handed to
   the system, so a copy that ends after that sees the mark. Given back: the pages wholly in the range (a free and a smaller heap
   let go of those alone); mapped again: every page the range touches. A bit a 4 KB page, kept a GB of the window at a time (a GB
   with none given back has no leaf). A leaf that cannot be made loses no mark: every range answers given back from then on */
static uint64_t *given_bits[(HOS_GUEST_SPACE + (1ULL << 30) - 1) >> 30];
static int given_lost;
static void given_back_locked(uint64_t a, uint64_t n, int back) {
    if (!n) return;
    const uint64_t end = back ? (a + n) >> 12 : (a + n + 0xFFF) >> 12;
    for (uint64_t p = back ? (a + 0xFFF) >> 12 : a >> 12; p < end && p < (HOS_GUEST_SPACE >> 12); p++) {
        uint64_t **leaf = &given_bits[p >> 18];
        if (!*leaf) {
            if (!back) {   /* (none given back in this GB: on to the next) */
                p |= (1ULL << 18) - 1;
                continue;
            }
            if (!(*leaf = (uint64_t *)calloc(1ULL << 12, sizeof(uint64_t)))) {
                given_lost = 1;
                continue;
            }
        }
        const uint64_t bit = 1ULL << (p & 63);
        if (back) (*leaf)[(p >> 6) & 0xFFF] |= bit;
        else (*leaf)[(p >> 6) & 0xFFF] &= ~bit;
    }
}
void hos_pages_mark_given_back(uint64_t a, uint64_t n, int back) {
    LOCK();
    given_back_locked(a, n, back);
    UNLOCK();
}
int hos_pages_given_back(uint64_t a, uint64_t n) {
    if (!n) return 0;
    LOCK();
    int any = given_lost;
    for (uint64_t p = a >> 12; !any && p < (a + n + 0xFFF) >> 12 && p < (HOS_GUEST_SPACE >> 12); p++) {
        const uint64_t *leaf = given_bits[p >> 18];
        if (!leaf) p |= (1ULL << 18) - 1;
        else any = (leaf[(p >> 6) & 0xFFF] >> (p & 63)) & 1;
    }
    UNLOCK();
    return any;
}
#define OUTPUT_BOOT_BYTES 0x790000ULL  /* 7.5 MiB of textures plus descriptors, rounded to 64 KiB */

/* Address regions are handed out top-down from HOS_SPACE_END; the heap grows up from HOS_HEAP_BASE. A region being freed
   stays listed, and so taken, until its pages are discarded (freeing: hos_region_free). */
typedef struct { uint64_t addr, size; int freeing; } Range;
static Range *regions;
static int nregions, capregions;
static uint64_t region_floor = ~0ULL;   /* the lowest region (none yet: the window's end) */

/* Free address space below the heap that regions may also use (web: the window is tight): above the null guard
   to the system region, and from the image's end to the heap. */
static uint64_t low_hole[2][2];

void hos_mem_init(uint64_t image_end) {
#ifdef _WIN32
    uint32_t hos_output_size(int height);
    output_boot_enabled = !env_on("HOS_HEADLESS") && !hos_options_run_set("output_res") &&
                          !strcmp(hos_main_build_id, "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348") &&
                          hos_output_size(0) == 1280 && hos_output_size(1) == 720;
#endif
    hos_program_size = image_end - hos_image_base;
    hos_commit(HOS_SYSTEM_BASE, HOS_SYSTEM_END - HOS_SYSTEM_BASE);
    low_hole[0][0] = 0x00100000ULL, low_hole[0][1] = HOS_SYSTEM_BASE;
    low_hole[1][0] = (image_end + 0xFFFFFULL) & ~0xFFFFFULL, low_hole[1][1] = HOS_HEAP_BASE;
    /* Retail Switch gives an application 3285 MB. system/memory-settings:memory_mb (HOS_MEMORY_MB's; 0 Auto) overrides it:
       TOTK sizes its heap from this (heap = total - used - 1080 MB), which is the lever for fitting the web build into wasm32. */
    const uint64_t mb = (uint64_t)HOS_SETTING_START(memory_mb, 0);
#ifdef A64_MEM_ZERO
    /* (web: TOTK keeps 1080 MB of the total for address regions (its resource memory grows into them) and its heap
       must stay 2104 MB (a 1902 MB heap: an indirect call into nothing 4 s in), so the window must hold heap +
       regions; the holes below the heap help) */
    hos_total_memory = (mb ? mb : 3285ULL) << 20;
    hos_log("memory: %llu MB for the game (window %llu MB)", (unsigned long long)(hos_total_memory >> 20),
            (unsigned long long)(HOS_SPACE_END >> 20));
#else
    /* mkw-recomp: a Switch 2 application gets 9809 MB (Eglantine's KSystemControl, 12 GB arrangement) */
    hos_total_memory = (mb ? mb : 9809ULL) << 20;
#endif
}

/* (longshot, #4278) A render-target pool past 900 MB (outputs above 4K, widened 4K, or HOS_RT_POOL_MB) grows the game's
   Graphics child heap inside ModuleSystem byte for byte; under the 9809 MB default total, 1000+ MB left ModuleSystem
   short of save-slots' caption reserve at boot. Grow the automatic total by the excess, rounded up to AllocateMemoryBlock's
   2 MB alignment so odd-MB pools (1373 MB at 7680x2160, 915 MB at 5120x2160) never leave ModuleSystem 1 MB tighter. */
void hos_mem_fit_rt_pool(uint64_t pool) {
#ifndef A64_MEM_ZERO
    const uint64_t cap = 900ULL << 20;
    const uint64_t top = HOS_SPACE_END < 0x3000000000ULL ? HOS_SPACE_END : 0x3000000000ULL;   /* below VAMM (hos_svc.c) */
    const uint64_t max_total = top > HOS_HEAP_BASE ? top - HOS_HEAP_BASE : 0;
    if (HOS_SETTING_START(memory_mb, 0) <= 0 && pool > cap && hos_total_memory + 0x1FFFFFULL < max_total &&
        pool - cap <= max_total - hos_total_memory - 0x1FFFFFULL)
        hos_total_memory += ((pool - cap) + 0x1FFFFFULL) & ~0x1FFFFFULL;
#else
    (void)pool;
#endif
}

uint64_t hos_region_floor(void) { return region_floor; }

/* (longshot, the control bridge: host/control.c) Whether [addr, addr + size) is wholly inside memory the runtime has
   mapped for the game: the image, the system region in use (our own objects), the heap, or an address region. A read or
   write outside it is refused, never faulted. A region being freed (hos_region_free) counts as mapped until its pages are
   handed back: a bridge read there meanwhile may return zeros, or old and new bytes mixed (harmless: the guest has freed
   it). The classes it may fall in (0 none): */
enum { HOS_MEM_IMAGE = 1, HOS_MEM_SYSTEM, HOS_MEM_HEAP, HOS_MEM_REGION };
int hos_mem_region(uint64_t addr, uint64_t size) {
    uint64_t end;
    if (!size || __builtin_add_overflow(addr, size, &end) || !hos_guest_range(addr, size)) return 0;   /* (the window first) */
    if (addr >= hos_image_base && end <= hos_image_end) return HOS_MEM_IMAGE;
    int cls = 0;
    LOCK();
    if (addr >= HOS_SYSTEM_BASE && end <= sys_next) cls = HOS_MEM_SYSTEM;
    else if (addr >= HOS_HEAP_BASE && end <= HOS_HEAP_BASE + hos_heap_size) cls = HOS_MEM_HEAP;
    else
        for (int i = 0; i < nregions && !cls; i++)
            if (addr >= regions[i].addr && end <= regions[i].addr + regions[i].size) cls = HOS_MEM_REGION;
    UNLOCK();
    return cls;
}

/* 0 when it does not fit (the game side's sys_alloc answers None: game_host.h), the region left as it was, said once.
   The host's own callers that cannot go on without it take hos_sys_xalloc. */
uint64_t hos_sys_alloc(uint64_t size, uint64_t align) {
    static int told;
    LOCK();
    const uint64_t a = (sys_next + align - 1) & ~(align - 1);
    if (a < sys_next || a > HOS_SYSTEM_END || size > HOS_SYSTEM_END - a) {
        const int first = !told;
        const uint64_t left = HOS_SYSTEM_END - sys_next;
        told = 1;
        UNLOCK();
        if (first)
            hos_log("memory: system allocation refused: %#llx bytes requested (%#llx left); "
                    "later refusals are not logged", (unsigned long long)size, (unsigned long long)left);
        return 0;
    }
    sys_next = a + size;
    UNLOCK();
    memset(GP(a), 0, size);
    HOS_WRITTEN(GP(a), size);
    return a;
}

uint64_t hos_sys_xalloc(uint64_t size, uint64_t align) {
    const uint64_t a = hos_sys_alloc(size, align);
    if (!a) hos_fatal(NULL, "system region exhausted (%#llx bytes asked)", (unsigned long long)size);
    return a;
}

/* Hold admission until the page operation actually finishes. Discard can yield to the renderer, so it
   cannot hold the address map lock. Boot reservation fails if an operation is still in flight. */
int hos_output_page_change_begin(uint64_t addr, uint64_t size) {
    if (!output_boot_enabled) return 1;
    LOCK();
    const int overlaps = output_boot_bytes && size && addr < output_boot_addr + output_boot_bytes &&
                         (addr >= output_boot_addr || size > output_boot_addr - addr);
    if (!overlaps) output_page_changes++;
    UNLOCK();
    return !overlaps;
}

void hos_output_page_change_end(void) {
    if (!output_boot_enabled) return;
    LOCK();
    output_page_changes--;
    UNLOCK();
}

void hos_output_boot_region(uint64_t *addr, uint64_t *size) {
    *addr = *size = 0;
    if (!output_boot_enabled) return;
    LOCK();
    *addr = output_boot_addr;
    *size = output_boot_bytes;
    UNLOCK();
}

static uint64_t region_alloc(uint64_t size, uint64_t align, int boot_output, int force_refusal) {
    if (align < 0x1000) align = 0x1000;
    size = (size + 0xFFF) & ~0xFFFULL;
    LOCK();
    if (boot_output) {
        uint64_t used = hos_program_size;
        if (output_boot_addr || output_page_changes || !hos_heap_size || size != OUTPUT_BOOT_BYTES || align != 0x10000 ||
            __builtin_add_overflow(used, 16ULL << 20, &used) ||
            __builtin_add_overflow(used, hos_heap_size, &used) ||
            __builtin_add_overflow(used, mapped_bytes, &used) ||
            used > hos_total_memory || size > hos_total_memory - used) {
            UNLOCK();
            return 0;
        }
    }
    /* first fit, top-down, between existing regions (kept sorted by address, descending) */
    uint64_t top = HOS_SPACE_END, found = 0;
    int at = nregions;
    for (int i = 0; i <= nregions; i++) {
        uint64_t bottom = i < nregions ? regions[i].addr + regions[i].size : HOS_HEAP_BASE + hos_heap_size;
        if (top >= size) {
            uint64_t a = (top - size) & ~(align - 1);
            if (a >= bottom && a >= HOS_HEAP_BASE + hos_heap_size) { found = a; at = i; break; }
        }
        if (i < nregions) top = regions[i].addr;
    }
    if (!found)   /* the holes below the heap, top-down, between the regions there (the list is descending) */
        for (int h = 1; h >= 0 && !found; h--) {
            uint64_t hi = low_hole[h][1];
            int i = 0;
            while (i < nregions && regions[i].addr >= hi) i++;
            for (;; i++) {
                const uint64_t lo = i < nregions && regions[i].addr + regions[i].size > low_hole[h][0]
                                        ? regions[i].addr + regions[i].size : low_hole[h][0];
                if (hi >= size) {
                    const uint64_t a = (hi - size) & ~(align - 1);
                    if (a >= lo) { found = a; at = i; break; }
                }
                if (i >= nregions || regions[i].addr < low_hole[h][0]) break;
                hi = regions[i].addr;
            }
        }
    if (found) {
        if (nregions == capregions) {
            const int capacity = capregions ? capregions * 2 : 64;
            Range *grown = (Range *)realloc(regions, capacity * sizeof *regions);
            if (!grown) {
                UNLOCK();
                if (boot_output) return 0;
                hos_fatal(NULL, "cannot grow guest address region table");
                return 0;
            }
            regions = grown;
            capregions = capacity;
        }
        if (boot_output) {
            /* One non-waiting commit while the address is still private. Refusal leaves the address map unchanged. */
#ifdef _WIN32
            MEMORY_BASIC_INFORMATION info;
            if (force_refusal || (uint64_t)pages_count_locked(found, size, 2) != size ||
                !VirtualQuery(GP(found), &info, sizeof info) || info.State != MEM_RESERVE ||
                (uintptr_t)GP(found) - (uintptr_t)info.BaseAddress > info.RegionSize ||
                size > info.RegionSize - ((uintptr_t)GP(found) - (uintptr_t)info.BaseAddress) ||
                !VirtualAlloc(GP(found), (SIZE_T)size, MEM_COMMIT, PAGE_READWRITE)) {
                UNLOCK();
                return 0;
            }
#else
            (void)force_refusal;
            UNLOCK();
            return 0;
#endif
            output_boot_addr = found;
            output_boot_bytes = size;
        }
        memmove(&regions[at + 1], &regions[at], (nregions - at) * sizeof(Range));
        regions[at].addr = found;
        regions[at].size = size;
        regions[at].freeing = 0;   /* (the slot still holds the entry moved up from it, which may be being freed) */
        given_back_locked(found, size, 0);
        nregions++;
        if (found < region_floor && found >= HOS_HEAP_BASE) region_floor = found;   /* (not the holes below) */
    }
    UNLOCK();
    if (boot_output) return found;
    if (found) hos_commit(found, size);
    if (!found) hos_fatal(NULL, "address space exhausted (%#llx bytes asked, heap %#llx)", (unsigned long long)size,
                          (unsigned long long)hos_heap_size);
    return found;
}

uint64_t hos_region_alloc(uint64_t size, uint64_t align) {
    /* (longshot: a size past the window or an alignment not a power of two rounded past the window's end; a size of 0 still gets an address, as before) */
    if (size > HOS_SPACE_END - 0xFFF || (align && (align & (align - 1)))) {
        hos_fatal(NULL, "invalid address-region size/alignment");
        return 0;
    }
    return region_alloc(size, align, 0, 0);
}

uint64_t hos_output_boot_reserve(int force_refusal, uint64_t *bytes) {
    *bytes = 0;
    if (!output_boot_enabled || env_on("HOS_MEMINFO_OLD")) return 0;
    const uint64_t addr = region_alloc(OUTPUT_BOOT_BYTES, 0x10000, 1, force_refusal);
    if (addr) *bytes = OUTPUT_BOOT_BYTES;
    return addr;
}

static uint64_t pages_used[(1ULL << 32) / 0x1000 / 64];

#if defined(__APPLE__)
/* (macOS) held by FreeMemoryPages from its discard until the pages are given back, and by AllocateMemoryPages over its
   accounting and commit: pages being discarded stay the freeing caller's, and an overlapping allocation waits for the
   release instead of taking pages the discard then zeroes and uncounts. Taken before memory_mu, never inside it */
static pthread_mutex_t page_change_mu = PTHREAD_MUTEX_INITIALIZER;
#endif

static void pages_mark_used_locked(uint64_t addr, uint64_t size) {
    for (uint64_t p = addr >> 12; p < (addr + size + 0xFFF) >> 12 && p < (1ULL << 20); p++) pages_used[p >> 6] |= 1ULL << (p & 63);
}

#if defined(__APPLE__)
/* (macOS) 0 once the whole 4 KB pages inside [addr, addr + size) read as zero: the canonical owner
   (host/posix/darwin_guest_mem.c) discards them, or zeroes them in place under a GPU import's pin; nonzero if that failed */
static int discard_pages(uint64_t addr, uint64_t size) {
    if (!hos_guest_range(addr, size)) return -1;   /* (guest pages only) */
    const uint64_t lo = (addr + 0xFFF) & ~0xFFFULL, hi = (addr + size) & ~0xFFFULL;
    static int keep = -1;
    if (keep < 0) keep = env_on("HOS_KEEP_FREED_PAGES");
    if (hi <= lo || keep) return 0;
    return hos_posix_guest_discard(GP(lo), (size_t)(hi - lo));
}
#else
static void discard_pages(uint64_t addr, uint64_t size) {
    if (!hos_guest_range(addr, size)) return;   /* (longshot: guest pages only; Linux's discard zeroes what it is given) */
    const uint64_t lo = (addr + 0xFFF) & ~0xFFFULL, hi = (addr + size) & ~0xFFFULL;
    static int keep = -1;
    if (keep < 0) keep = env_on("HOS_KEEP_FREED_PAGES");
    if (hi <= lo || keep) return;
#if !defined(__EMSCRIPTEN__)
    /* (pages the Vulkan back end imported stay where they are, zeroed, on every system. Linux: a hole punched under a
       dma-buf import would leave the GPU on the old pages and the game on new ones. Windows: the same for a host-pointer
       import, whose driver holds the physical pages: DiscardVirtualMemory or MEM_RESET lets the system take them from the
       game's mapping and give it fresh ones at its next touch, and the GPU would go on reading and writing the old ones.
       Before, Windows discarded them with no look at the imports. Zeroed and marked written (hos_guest_fill): the
       renderer's mirror, captures and write-back shadow of these pages are the old bytes until it is told, and a later
       write-back could put them back over the zeros. As FreeMemoryPages below) */
    extern int rx_guest_imported(uint64_t lo, uint64_t hi);
    if (rx_guest_imported(lo, hi)) {
        hos_guest_fill(lo, 0, hi - lo);
        return;
    }
#endif
#if defined(_WIN32) && !defined(__EMSCRIPTEN__)
    typedef DWORD(WINAPI * DiscardFn)(PVOID, SIZE_T);
    static DiscardFn discard;
    static int looked;
    if (!looked) {
        looked = 1;
        discard = (DiscardFn)(void *)GetProcAddress(GetModuleHandleA("kernel32.dll"), "DiscardVirtualMemory");
    }
    if (!discard || discard(GP(lo), (SIZE_T)(hi - lo)) != ERROR_SUCCESS)
        VirtualAlloc(GP(lo), (SIZE_T)(hi - lo), MEM_RESET, PAGE_READWRITE);
#elif !defined(__EMSCRIPTEN__)
    extern int hos_posix_guest_discard(void *p, size_t n);   /* (hos_main.c: MADV_REMOVE on the memfd window) */
    hos_posix_guest_discard(GP(lo), (size_t)(hi - lo));
#endif
}
#endif

/* (longshot) the address regions (hos_region_alloc's), at most cap of them into out ({start, end}); how many there are. For
   host/prompts.c: where the game keeps its resources */
int hos_regions(uint64_t (*out)[2], int cap) {
    LOCK();
    const int n = nregions;
    for (int i = 0; i < n && i < cap; i++) out[i][0] = regions[i].addr, out[i][1] = regions[i].addr + regions[i].size;
    UNLOCK();
    return n;
}

/* nn::os::FreeAddressRegion's work. The discard hands the pages back to the system, milliseconds for a large region: the
   thread gives its virtual core up for it, as for a file read, so the threads that share the core (on the console, often
   of a higher priority than the game's resource memory thread that frees) are not held up for all of it. The region stays
   listed until its pages are discarded, marked as being freed, so that no hos_region_alloc meanwhile is handed pages the
   discard would wipe. A second free of the address meanwhile (the guest freeing it twice) finds it marked and does
   nothing: were it to unlist the region, the address could be handed out again while the first discard still runs, and
   the first free would then unlist the new region. The region leaves the list before the thread waits for its core
   again. The renderer's question in discard_pages (rx_guest_imported) gives a core up and takes one back on its own;
   here the thread holds none by then, so its hos_vcore_away answers 0 (this away has cleared any escape) and only the
   hos_vcore_back below takes a core back: once for each region freed, as before this function gave its core up */
void hos_region_free(uint64_t addr) {
    if (!hos_output_page_change_begin(addr, 1)) return;
    uint64_t size = 0;
    int found = 0;
    LOCK();
    for (int i = 0; i < nregions; i++) {
        if (regions[i].addr == addr && !regions[i].freeing) {
            regions[i].freeing = 1;
            pages_mark_used_locked(regions[i].addr, regions[i].size);
            given_back_locked(regions[i].addr, regions[i].size, 1);
            size = regions[i].size;
            found = 1;
            break;
        }
    }
    UNLOCK();
    if (!found) {
        hos_output_page_change_end();
        return;
    }
    const int away = hos_vcore_away();
#if defined(__APPLE__)
    /* (macOS: one canonical owner discards the pages against the import-pin ledger; the address stays listed above,
       so no allocation can publish a replacement while the old free still owns the bytes) */
    if (discard_pages(addr, size)) {   /* (nothing for a region of no size) */
        hos_fatal(NULL, "mem: cannot discard guest region at %#llx", (unsigned long long)addr);
        return;
    }
#else
    discard_pages(addr, size);   /* (nothing for a region of no size) */
#endif
    LOCK();
    for (int i = 0; i < nregions; i++) {
        if (regions[i].addr == addr && regions[i].freeing) {
            memmove(&regions[i], &regions[i + 1], (nregions - i - 1) * sizeof(Range));
            nregions--;
            break;
        }
    }
    UNLOCK();
    hos_output_page_change_end();
    if (away) hos_vcore_back();
}

/* (hookshot) whether [addr, addr + n) is guest memory the game was given: the image, the heap so far, or one address region
   (nvn_native.c checks a detached owner with it) */
int hos_mem_mapped(uint64_t addr, uint64_t n) {
    if (addr + n < addr) return 0;
    if (addr >= hos_image_base && addr + n <= hos_image_end) return 1;
    if (addr >= HOS_HEAP_BASE && addr + n <= HOS_HEAP_BASE + hos_heap_size) return 1;
    int ok = 0;
    LOCK();
    for (int i = 0; i < nregions && !ok; i++) ok = addr >= regions[i].addr && addr + n <= regions[i].addr + regions[i].size;
    UNLOCK();
    return ok;
}

/* ---- nn::os memory -------------------------------------------------------------------------------------- */

#if defined(A64_WRITE_TRACK) && !defined(__EMSCRIPTEN__)
/* HOS_WRITTEN natively (the soft write watch, rt/a64.h A64_MARK): host code wrote [p, p + n) of guest memory */
void hos_mark_written(const void *p, size_t n) {
    const uintptr_t a = (uintptr_t)p - (uintptr_t)A64_MEM;
    if (!n || (uintptr_t)p < (uintptr_t)A64_MEM || a >= HOS_GUEST_SPACE) return;
    if (n > HOS_GUEST_SPACE - a) n = (size_t)(HOS_GUEST_SPACE - a);   /* (longshot: a range past the window's end clamped) */
    uint8_t *const dirty = A64_DIRTY;
    uintptr_t q = a >> 12, last = (a + n - 1) >> 12;
    if (last >= A64_DIRTY_PAGES) last = A64_DIRTY_PAGES - 1;
    /* (group by group, each group of the range from its first page's to its last's: the marks of the pages its window
       holds, up to the next group's first page, then its summary byte, rt/a64.h A64_DIRTY_SUM, before any later page's
       mark. A walk that takes the byte then sees no mark of this range that the window does not read: host/rx_backend.c
       collect_sum. A range that ends on a group's first page sets that group's byte too, as A64_MARK does) */
    const uintptr_t last_group = last >> A64_DIRTY_SUM_SHIFT;   /* (last is clamped, so its group fits too) */
    for (uintptr_t g = q >> A64_DIRTY_SUM_SHIFT; g <= last_group; g++) {
        const uintptr_t end = g == last_group ? last : (g + 1) << A64_DIRTY_SUM_SHIFT;
        for (; q <= end; q++) __atomic_store_n(&dirty[q], 1, __ATOMIC_RELEASE);
        __atomic_store_n(&dirty[A64_DIRTY_PAGES + g], 1, __ATOMIC_RELEASE);
    }
}
#endif

/* (longshot) a heap of size bytes ends below the address regions and the guest window's end (no wrap-around: the size
   comes from the game). Also svc SetHeapSize's check (hos_svc.c) */
int hos_heap_size_fits(uint64_t size) {
    const uint64_t limit = region_floor < HOS_SPACE_END ? region_floor : HOS_SPACE_END;
    return limit >= HOS_HEAP_BASE && size <= limit - HOS_HEAP_BASE;
}
/* nn::os::SetMemoryHeapSize(unsigned long) -> Result */
HLE(_ZN2nn2os17SetMemoryHeapSizeEm) {
    uint64_t size = ARG(0);
    HOS_TRACE_CALL("SetMemoryHeapSize");
    if (!hos_output_page_change_begin(HOS_HEAP_BASE, size)) {
        RET(0xCA01);
        return;
    }
    if (!hos_heap_size_fits(size)) {
        hos_output_page_change_end();
        hos_log("SetMemoryHeapSize(%#llx): collides with address regions at %#llx", (unsigned long long)size,
                (unsigned long long)region_floor);
        RET(0xCA01);   /* svc::ResultOutOfMemory */
        return;
    }
    if (size < hos_heap_size) hos_pages_mark_given_back(HOS_HEAP_BASE + size, hos_heap_size - size, 1);   /* (longshot) */
    else if (size > hos_heap_size) hos_pages_mark_given_back(HOS_HEAP_BASE + hos_heap_size, size - hos_heap_size, 0);
    if (size < hos_heap_size) {
        hos_writing(GP(HOS_HEAP_BASE + size), hos_heap_size - size);
        memset(GP(HOS_HEAP_BASE + size), 0, hos_heap_size - size);
        HOS_WRITTEN(GP(HOS_HEAP_BASE + size), hos_heap_size - size);
    }
    /* HOS_PREFAULT=1 (experiment): the new heap pages touched now (a zero written to fresh, zero memory), so that the
       game's first touches while streaming are not page faults (which may hold up the renderer's write-watch scans) */
    if (size > hos_heap_size && env_on("HOS_PREFAULT")) {
        const int64_t t0 = hos_now_ns();
        for (uint64_t a = HOS_HEAP_BASE + hos_heap_size; a < HOS_HEAP_BASE + size; a += 4096) *(volatile uint8_t *)GP(a) = 0;
        hos_log("heap: %llu MB prefaulted in %.0f ms", (unsigned long long)((size - hos_heap_size) >> 20), (hos_now_ns() - t0) / 1e6);
    }
    /* (longshot) Windows: the heap is left reserved and committed as it is touched (mkw_glue.c commit_on_touch), not all at
       once. The game asks for ~6.9 GB and touches a fraction of it; committed, all of it counted against RAM plus the page file
       (a 12 GB commit charge at the title screen against a 5 GB working set), and players hit "out of memory" with GBs of
       RAM free. Host calls that hand guest memory to the kernel (nn_fs.c ReadFile/WriteFile) commit their range first.
       HOS_HEAP_COMMIT=1: all of it committed here, as before. Linux's window is MAP_NORESERVE already */
#if defined(_WIN32)
    static int commit_all = -1;
    if (commit_all < 0) commit_all = env_on("HOS_HEAP_COMMIT");
    if (size > hos_heap_size && commit_all) hos_commit(HOS_HEAP_BASE + hos_heap_size, size - hos_heap_size);
#else
    if (size > hos_heap_size) hos_commit(HOS_HEAP_BASE + hos_heap_size, size - hos_heap_size);
#endif
    hos_heap_size = size;
    hos_output_page_change_end();
    hos_log("heap: %llu MB at %#llx", (unsigned long long)(size >> 20), (unsigned long long)HOS_HEAP_BASE);
    RET(0);
}

/* nn::os::AllocateMemoryBlock(unsigned long*, unsigned long) -> Result: 2 MB-aligned blocks from the heap */
HLE(_ZN2nn2os19AllocateMemoryBlockEPmm) {
    uint64_t out = ARG(0), size = (ARG(1) + 0x1FFFFF) & ~0x1FFFFFULL;
    HOS_TRACE_CALL("AllocateMemoryBlock");
    LOCK();
    uint64_t a = HOS_HEAP_BASE + hos_heap_used;
    int ok = hos_heap_used + size <= hos_heap_size;
    if (ok) hos_heap_used += size;
    UNLOCK();
    if (!ok) {
        hos_log("AllocateMemoryBlock(%#llx): heap exhausted", (unsigned long long)size);
        RET(0x1A01);   /* os::ResultOutOfMemory */
        return;
    }
    G64(out) = a;
    RET(0);
}

/* nn::os::AllocateAddressRegion(unsigned long*, unsigned long) -> Result */
HLE(_ZN2nn2os21AllocateAddressRegionEPmm) {
    HOS_TRACE_CALL("AllocateAddressRegion");
    G64(ARG(0)) = hos_region_alloc(ARG(1), 0x10000);
    RET(0);
}

/* nn::os::FreeAddressRegion(unsigned long) -> Result */
HLE(_ZN2nn2os17FreeAddressRegionEm) {
    HOS_TRACE_CALL("FreeAddressRegion");
    hos_region_free(ARG(0));
    RET(0);
}

/* (longshot, 11-13) The pages the game holds through AllocateMemoryPages, counted. On the console they come out of the same
   memory as the heap: the application's total (hos_total_memory, 9809 MB) less the heap is all it can map, and past that
   AllocateMemoryPages fails. Here it never did, and the game held 8.4 GB of mapped pages beside a 6.9 GB heap (13 GB of guest
   memory resident, a working set of 19.6 GB, against the console's 12 GB in all). One bit a 4 KB page of the guest window,
   so that pages mapped twice or freed twice count once. HOS_PAGES_LIMIT=1: past the console's total (heap + pages),
   AllocateMemoryPages fails as it would there; unset, only counted and logged.
   The bits are kept a GB of the window at a time (32 KB each), allocated when a page in that GB is first mapped: one array for
   the whole 512 GB window would be 16 MB of static data, which Windows charges to the commit this change is about */
#define PAGES_LEAF_SHIFT 30   /* (a GB of the window: 2^18 pages, 4096 words of bits) */
#define PAGES_LEAF_PAGES (1ULL << (PAGES_LEAF_SHIFT - 12))
static uint64_t *mapped_bits[(HOS_GUEST_SPACE + (1ULL << PAGES_LEAF_SHIFT) - 1) >> PAGES_LEAF_SHIFT];
/* map 1: marked mapped, 0: marked free, 2: nothing changed. The bytes that change (or would, for 2: those not mapped yet) */
static int64_t pages_count_locked(uint64_t a, uint64_t n, int map) {
    int64_t changed = 0;
    for (uint64_t p = a >> 12; p < (a + n + 0xFFF) >> 12 && p < (HOS_GUEST_SPACE >> 12); p++) {
        uint64_t **leaf = &mapped_bits[p / PAGES_LEAF_PAGES];
        if (!*leaf) {   /* (nothing in this GB mapped yet) */
            if (map == 2) { changed += 0x1000; continue; }
            if (map == 0) continue;
            *leaf = (uint64_t *)calloc(PAGES_LEAF_PAGES / 64, sizeof(uint64_t));
            if (!*leaf) continue;   /* (not counted: the report errs low, as before this count) */
        }
        const uint64_t i = p % PAGES_LEAF_PAGES, bit = 1ULL << (i & 63);
        uint64_t *word = &(*leaf)[i >> 6];
        const int was = (*word & bit) != 0;
        if (map == 2) changed += was ? 0 : 0x1000;
        else if (map == 1 && !was) *word |= bit, changed += 0x1000;
        else if (map == 0 && was) *word &= ~bit, changed += 0x1000;
    }
    return changed;
}
static void pages_report_locked(void) {
    if (mapped_bytes > mapped_peak) mapped_peak = mapped_bytes;
    const uint64_t step = 256ULL << 20;
    if (mapped_bytes / step != mapped_logged / step) {
        mapped_logged = mapped_bytes;
        hos_log("mem: the game's mapped pages %llu MB (peak %llu); heap %llu MB; the console's total %llu MB",
                (unsigned long long)(mapped_bytes >> 20), (unsigned long long)(mapped_peak >> 20),
                (unsigned long long)(hos_heap_size >> 20), (unsigned long long)(hos_total_memory >> 20));
    }
}

/* (longshot) what the game is told it uses: base (its program, and the system's share) plus the heap and its mapped pages;
   base alone with HOS_MEMINFO_OLD=1. QueryMemoryInfo below, and svc GetInfo's used memory (hos_svc.c). Never more than the
   console's total: nothing refuses AllocateMemoryPages by default (HOS_PAGES_LIMIT), and past the total the game's
   free = total - used would wrap to a huge figure and it would map without limit again */
uint64_t hos_used_memory(uint64_t base) {
    static int old = -1;
    if (old < 0) old = env_on("HOS_MEMINFO_OLD");
    if (old) return base;
    LOCK();
    const uint64_t mapped = mapped_bytes + output_boot_bytes;
    UNLOCK();
    const uint64_t used = base + hos_heap_size + mapped;
    return used < hos_total_memory ? used : hos_total_memory;
}

/* nn::os::AllocateMemoryPages(unsigned long, unsigned long) -> Result: new pages read as zero */
HLE(_ZN2nn2os19AllocateMemoryPagesEmm) {
    HOS_TRACE_CALL("AllocateMemoryPages");
    const uint64_t a = ARG(0), n = ARG(1), end = a + n;
    if (!hos_guest_range(a, n)) {   /* (longshot: a range that wrapped around was zeroed whole, past the guest window) */
        hos_log("AllocateMemoryPages(%#llx, %#llx): outside the guest window", (unsigned long long)a, (unsigned long long)n);
        RET(0xCA01);   /* svc::ResultOutOfMemory */
        return;
    }
    if (!n) {
        RET(0);
        return;
    }
    if (!hos_output_page_change_begin(a, n)) {
        RET(0xCA01);
        return;
    }
#if defined(__APPLE__)
    pthread_mutex_lock(&page_change_mu);
#endif
    {
        static int limit = -1;
        if (limit < 0) limit = env_on("HOS_PAGES_LIMIT");
        LOCK();
        if (limit && hos_heap_size + mapped_bytes + output_boot_bytes + (uint64_t)pages_count_locked(a, n, 2) > hos_total_memory) {
            UNLOCK();
#if defined(__APPLE__)
            pthread_mutex_unlock(&page_change_mu);
#endif
            hos_output_page_change_end();
            static int told;
            if (told++ < 20)
                hos_log("mem: AllocateMemoryPages(%#llx, %llu MB) refused: %llu MB mapped + %llu MB heap would pass the console's %llu MB",
                        (unsigned long long)a, (unsigned long long)(n >> 20), (unsigned long long)(mapped_bytes >> 20),
                        (unsigned long long)(hos_heap_size >> 20), (unsigned long long)(hos_total_memory >> 20));
            RET(0xCA01);   /* svc::ResultOutOfMemory */
            return;
        }
        mapped_bytes += (uint64_t)pages_count_locked(a, n, 1);
        given_back_locked(a, n, 0);
        pages_report_locked();
        UNLOCK();
    }
    static int zero_all = -1;
#if defined(__APPLE__)
    /* The native reservation is committed already. A repeated 4 KiB allocation
       must not erase live bytes, even below the old 4 GiB used-page bitmap: freed
       pages already read as zero, as FreeMemoryPages discards them before it gives
       them back (and before this allocation can count them again). */
    (void)end;
    LOCK();
    if (zero_all < 0) zero_all = env_on("HOS_ZERO_ALL_PAGES");
    hos_commit(a, n);
    if (zero_all) hos_writing(GP(a), n), memset(GP(a), 0, n);
    UNLOCK();
    pthread_mutex_unlock(&page_change_mu);
#else
    if (zero_all < 0) zero_all = env_on("HOS_ZERO_ALL_PAGES");
    if (end > (1ULL << 32) && !zero_all) {
        /* (mkw-recomp) above 4 GB the used-page bitmap does not reach, and zeroing the whole range wiped live data
           when the game mapped pages over memory it already used (a heap's list lost its links). Horizon's rule
           instead: only newly mapped pages read as zero. A commit leaves committed pages as they are and gives fresh
           ones zeroed; FreeMemoryPages decommits. */
        hos_commit(a, n);
    } else if (zero_all || end > (1ULL << 32) || end < a) {
        hos_writing(GP(a), n);
        memset(GP(a), 0, n);
    } else {
        uint64_t runs[64][2];
        int nruns = 0, overflow = 0, in_run = 0;
        LOCK();
        for (uint64_t p = a & ~0xFFFULL; p < end; p += 0x1000) {
            const uint64_t pg = p >> 12, bit = 1ULL << (pg & 63);
            const int used = (pages_used[pg >> 6] & bit) != 0;
            pages_used[pg >> 6] |= bit;
            if (used && !in_run) {
                if (nruns == 64) overflow = 1;
                else runs[nruns][0] = p < a ? a : p;
                in_run = 1;
            } else if (!used && in_run) {
                if (nruns < 64) runs[nruns++][1] = p;
                in_run = 0;
            }
        }
        if (in_run && nruns < 64) runs[nruns++][1] = end;
        UNLOCK();
        if (overflow) nruns = 1, runs[0][0] = a, runs[0][1] = a + n;
        for (int i = 0; i < nruns; i++) {
            hos_writing(GP(runs[i][0]), runs[i][1] - runs[i][0]);
            memset(GP(runs[i][0]), 0, runs[i][1] - runs[i][0]);
        }
    }
#endif
    HOS_WRITTEN(GP(a), n);
    hos_output_page_change_end();
    RET(0);
}

/* nn::os::FreeMemoryPages(unsigned long, unsigned long) -> Result */
HLE(_ZN2nn2os15FreeMemoryPagesEmm) {
    HOS_TRACE_CALL("FreeMemoryPages");
    if (!hos_guest_range(ARG(0), ARG(1))) {   /* (longshot: decommitted or discarded: guest pages only) */
        hos_log("FreeMemoryPages(%#llx, %#llx): outside the guest window", (unsigned long long)ARG(0), (unsigned long long)ARG(1));
        RET(0xCA01);
        return;
    }
    if (!ARG(1)) {
        RET(0);
        return;
    }
    if (!hos_output_page_change_begin(ARG(0), ARG(1))) {
        RET(0xCA01);
        return;
    }
#if defined(__APPLE__)
    /* (macOS: one canonical owner discards guest pages against the import-pin ledger, active and retired imports alike;
       the renderer's overlap query is not a pin. The discard comes first and outside memory_mu, a leaf lock, and the
       pages are given back and uncounted only once it succeeded: a failed free leaves them the game's, as mapped) */
    pthread_mutex_lock(&page_change_mu);
    const int failed = discard_pages(ARG(0), ARG(1));
    if (!failed) {
        LOCK();   /* (longshot: no longer counted against the console's total, AllocateMemoryPages above) */
        mapped_bytes -= (uint64_t)pages_count_locked(ARG(0), ARG(1), 0);
        given_back_locked(ARG(0), ARG(1), 1);
        pages_report_locked();
        UNLOCK();
    }
    pthread_mutex_unlock(&page_change_mu);
    hos_output_page_change_end();
    RET(failed ? 0xCA01 : 0);
#else
    LOCK();   /* (longshot: no longer counted against the console's total, AllocateMemoryPages above) */
    mapped_bytes -= (uint64_t)pages_count_locked(ARG(0), ARG(1), 0);
    given_back_locked(ARG(0), ARG(1), 1);
    pages_report_locked();
    UNLOCK();
    if (ARG(0) + ARG(1) > (1ULL << 32)) {   /* (mkw-recomp: the pair of AllocateMemoryPages' commit above) */
        const uint64_t lo = (ARG(0) + 0xFFF) & ~0xFFFULL, hi = (ARG(0) + ARG(1)) & ~0xFFFULL;
        /* (pages the Vulkan back end imported, as part of a pool's 16 MB chunk, stay committed and are zeroed: the GPU
           still maps them, and decommitted pages under an import faulted the device. Read as zero, as freed pages.
           Zeroed and marked written (hos_guest_fill): the renderer's mirror, captures and write-back shadow of them
           are the old bytes until it is told, and a later write-back could put those back over the zeros) */
        extern int rx_guest_imported(uint64_t lo, uint64_t hi);
        if (hi > lo && rx_guest_imported(lo, hi)) hos_guest_fill(lo, 0, hi - lo);
#if defined(_WIN32)
        else if (hi > lo) VirtualFree(GP(lo), (SIZE_T)(hi - lo), MEM_DECOMMIT);
#else
        else if (hi > lo) {   /* (linux: kept mapped, the pages read as zero; MADV_REMOVE on the memfd window) */
            extern int hos_posix_guest_discard(void *p, size_t n);
            hos_posix_guest_discard(GP(lo), (size_t)(hi - lo));
        }
#endif
    } else {
        discard_pages(ARG(0), ARG(1));
    }
    hos_output_page_change_end();
    RET(0);
#endif
}

/* nn::os::QueryMemoryInfo(nn::os::MemoryInfo*). TOTK reads +0 (total available) and +8 (total used):
   heap = align_down(total - used, 2 MB) - 0x43800000 (main+0x1131004). */
HLE(_ZN2nn2os15QueryMemoryInfoEPNS0_10MemoryInfoE) {
    uint64_t info = ARG(0);
    HOS_TRACE_CALL("QueryMemoryInfo");
    G64(info + 0x00) = hos_total_memory;                       /* total available */
    /* total used: program + system, and (longshot, 11-13) the heap and the pages the game has mapped, as Horizon counts it.
       the game's resource memory (0x8080f010) takes total - used as what it may still map, before each AllocateMemoryPages: with
       program + system alone it read ~9.6 GB free whatever it held, and mapped 7.9 GB of pages beside its 6.9 GB heap in 15
       minutes of play (2.9 GB is all the console leaves it), never giving any back. HOS_MEMINFO_OLD=1: program + system, as before */
    G64(info + 0x08) = hos_used_memory(hos_program_size + (16ULL << 20));
    G64(info + 0x10) = hos_heap_size;                          /* total heap */
    G64(info + 0x18) = hos_heap_used;                          /* allocated heap */
    G64(info + 0x20) = hos_program_size;                       /* program */
    G64(info + 0x28) = 0;                                      /* thread stacks */
    G32(info + 0x30) = 1;                                      /* threads */
}

/* nn::os::SetMemoryAllocatorForThreadLocal runs as the SDK's own code: it stores the game's allocator where
   nnosAllocateMemoryForThreadLocal finds it, which nnmusl uses for each thread's TLS (hos_thread.c thread_main). */

/* nn::os::SetDyingMessageRegion(unsigned long, unsigned long) -> Result */
HLE(_ZN2nn2os21SetDyingMessageRegionEmm) { RET(0); }
