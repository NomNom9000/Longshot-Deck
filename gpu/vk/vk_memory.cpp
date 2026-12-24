// Guest memory for the GPU: each NVN memory pool imported as host memory (VK_EXT_external_memory_host) with one
// buffer over it. The GPU reads the game's memory where it is and its writes land there: no mirrored copies, no
// write-backs, no upload streams. A GPU address (a guest address for the native pools) maps to (buffer, offset).
//
// Pools are imported the first time something on the GPU touches them, not all at once: MKW has ~2,400 pools at the
// title and importing each is a buffer, a memory object and a device address (tens of seconds taken at one submit,
// on the render thread, in the first frame). The table of pools is cheap to keep current (host->gpu_pools: two
// numbers each) and is refreshed when its generation changes, at a submit.
#include <cstring>
#include "thread_stack.h"
#include <algorithm>
#include <array>
#include <bit>
#include <chrono>
#include <map>
#include <set>
#include <memory>
#include <new>
#include <mutex>
#include <vector>
#include <condition_variable>
#include "settings/options.h"
#include "guarded_write.h"
#include <deque>
#include <unordered_map>
#include <unordered_set>
#include <thread>

#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

#include "vk_internal.h"
#include "u8_replay.h"
#include "setting_text.h"   // (writeback_max_kb as RX_VK_WB_MAX_KB's text, for wb_learn::max_bytes)
#ifdef TRACY_ENABLE
#include "../../host/hos_tracy.h"   // (LONGSHOT_TRACY: the profiler's zones; nothing in any other build)
#endif
#include "vk_new.h"   // (NewNothrow)
#include "readback_early.h"  // (RX_VK_READBACK_EARLY's and RX_VK_LATE_DEFER's rules)
#include "vk_texture.h"   // (upload_command_buffer)
#include "vk_draw.h"      // (linux_pressure_shortfall)
#include "vk_gprof.h"      // (RX_VK_PASS_TIMING)
#include "import_dead.h"   // (imports no game pool covers given back)
#include "import_hold.h"
#include "import_reach.h"
#include "async_copy.h"   // (RX_VK_ASYNC_IMPORT's copy: async_copy_binding)
#include "import_gate.h"   // (one driver import at a time: import_pool)
#include "import_grow.h"   // (RX_VK_ASYNC_IMPORT next to an import: import_in_background, bg_drain)
#include "mirror_budget.h"   // (mirror_budget's rule, by the card)
#include "mirror_trim.h"
#include "span_segments.h"   // (longshot: SegMem's cuts, below with the admission)
#include "wb_learn.h"
#include "wb_cpu_words_fast.h"
#include "mem_check.h"   // (RX_VK_MEM_CHECK: the memory sync's rules, counted)
#include "late_replay.h"   // (a capture's late pages, completed at its take)
#include "mirror_inherit.h"
#include "retired_give_back.h"
#include "sparse_mirror.h"
#include "sparse_spare.h"
#include "linux_pressure.h"
#include "page_marks.h"   // (wb_ever: invalidate_quick)
#include "page_table_census.h"   // (the page table's windows, and the census of the pools outside them)
#include "mem_account.h"
#include <atomic>
#include <unordered_set>
#if defined(__APPLE__)
#include "darwin_import.h"
#include <mach/vm_page_size.h>
#endif
#ifdef __linux__
#include <cerrno>
#include <dlfcn.h>
#include <fcntl.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
#endif
#include "vk_builtin_spv.h"   // (RX_VK_SHADER_DIR)
#include "shaders/wb_diff_comp_spv.h"
#include "shaders/late_fix_comp_spv.h"
#include "vram_pressure.h"
#ifndef LONGSHOT_ENV_H   // (env_on: the switches' one rule)
#include "longshot_env.h"
#endif
#include "vk_draw.h"   // (extern_guarded_shader_module, extern_guarded_compute)
#include "ubo_ssbo_fast.h"
#include "vk_dlss.h"   // (async DLSS)
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

namespace mkwvk {
#if defined(__APPLE__)
extern uint64_t st_retired_imports_freed;   // (imports given back to the driver: retired_imports_give_back, below)
#endif
namespace rt { VkBufferUsageFlags scene_buffer_usage(); }   // (vk_rt.h)
namespace {

// Every raw imported-buffer destruction goes through here, including unpublished allocation rollback.
// Published imports reach it only at the existing completion/eviction gates; no additional GPU wait.
void destroy_import_buffer(VkBuffer buffer) {
    release_texel_buffer_views(buffer);
    vkDestroyBuffer(dev.device, buffer, nullptr);
}

#if defined(__APPLE__)
// The full imported host payload owns one host pin. Buffer views and retirement queues retain this owner until
// their final Vulkan destruction. Sharing an owner is not, by itself, an alias-visibility proof.
struct DarwinImportBacking {
    uint64_t lo = 0, hi = 0;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    uint32_t type = UINT32_MAX;
    bool pinned = false;
    ~DarwinImportBacking() {
        if (memory) vkFreeMemory(dev.device, memory, nullptr);
        if (pinned) host->guest_import_unpin(lo, hi);
    }
};

// Move-only and inline in Pool/DeadImport: no extra allocation per view. An unpublished pool unwinding after a
// failed container insertion still destroys the buffer before the memory owner can unpin its backing.
struct DarwinImportView {
    VkBuffer buffer = VK_NULL_HANDLE;
    std::shared_ptr<DarwinImportBacking> backing;
    DarwinImportView() = default;
    DarwinImportView(const DarwinImportView&) = delete;
    DarwinImportView& operator=(const DarwinImportView&) = delete;
    DarwinImportView(DarwinImportView&& other) noexcept : buffer(other.buffer), backing(std::move(other.backing)) {
        other.buffer = VK_NULL_HANDLE;
    }
    DarwinImportView& operator=(DarwinImportView&& other) noexcept {
        if (this != &other) {
            reset();
            buffer = other.buffer, other.buffer = VK_NULL_HANDLE;
            backing = std::move(other.backing);
        }
        return *this;
    }
    void reset() {
        if (buffer) destroy_import_buffer(buffer);
        buffer = VK_NULL_HANDLE;
        backing.reset();
    }
    ~DarwinImportView() { reset(); }
};
#endif

struct Pool {
    uint64_t lo = 0, hi = 0;   // guest range imported (aligned outwards)
    uint64_t range_lo = 0, range_hi = 0;   // (the game's pool range it was found for: pool_of's last hit)
    VkDeviceMemory memory = VK_NULL_HANDLE;
    std::vector<VkDeviceMemory> pieces;   // (a pool imported as several dma-bufs: the ones after `memory`)
#if defined(__APPLE__)
    DarwinImportView import_view;
#endif
    VkBuffer buffer = VK_NULL_HANDLE;
    VkDeviceAddress address = 0;
    // its VRAM mirror (see "the VRAM mirror" below)
    enum : uint8_t { MIRROR_NONE, MIRROR_WANTED, MIRROR_ON, MIRROR_REFUSED } mstate = MIRROR_NONE;
    VkBuffer mirror = VK_NULL_HANDLE;
    VmaAllocation mirror_alloc = nullptr;
    VkDeviceAddress cached_mirror_address = 0;
    VkBuffer cached_mirror_buf = VK_NULL_HANDLE;
    uint64_t synced_gen = 0;     // every page stamped up to this generation is in the mirror
    uint64_t synced_epoch = 0;   // the submission that last brought it up to date
    uint64_t synced_idle = 0;    // (mirror_idle_epoch then: the long-idle give-back's clock, mirrors_give_back)
    uint64_t last_value = 0;     // (the newest submission that bound it: its mirror is in use until that one is done)
    uint64_t direct_write_epoch = 0;   // (the part that last wrote it in guest memory, before it had a mirror)
    // (longshot, import_grow.h) and the newest submission that did: until the GPU is past it, guest memory may not hold it
    uint64_t direct_write_value = 0;
    uint64_t retired_value = 0;  // (retired: the submission that may still use it)
    bool was_mirrored = false;   // (its mirror was given back: its pages stay in the captures, for the next one)
    // (longshot) the bytes bound from it, at most 1 MB a binding (mirror_heat_cap_kb), decayed every 16 submissions: which
    // pools the GPU reads most, for mirrors_by_heat. Added to without the lock (__atomic), read under it. Neither the whole bound
    // ranges nor the bindings alone: on a 4 GB RTX 3050 Ti a 160 MB pool bound ~0.6 times a submission, 57 MB a binding (21 GB of
    // ranges every 600 submissions), and a 132 MB one bound ~7 times, 1.1 MB a binding (4.7 GB); with the 132 MB one's mirror the
    // frame ran at 59-60 fps against 55 with the 160 MB one's (the GPU 12.3-13.6 ms against 15.0: a wide binding is not read
    // whole), and small pools bound a thousand times a frame for a few bytes each held the room by their count
    uint64_t heat = 0;
    // (longshot) its mirror's VRAM refused by the driver (a full or cut-up 4 GB card): tried again from this submission on, as the
    // texture cache gives VRAM back, instead of never (mirror_heat Off: never, as before)
    uint64_t retry_epoch = 0;
    uint8_t refusals = 0;
    static uint64_t heat_of(uint64_t size) {
        return read_span_heat_of(size);
    }
    // (longshot) the GPU wrote it past what is copied back (memory_note_gpu_write: a bare entry's guessed range, the pointer
    // table's, a wide binding's): that is in its mirror alone, so the mirror is never given back (mirrors_give_back)
    bool gpu_only = false;
    // Only on a device without uint8 indices. A completed write through a pointer need not be
    // copied back. Keep its possible byte range with the mirror, including across merges and trims.
    // A retired pool can still have a queued write-back. Keep its identity
    // through splits and merges so it cannot release a successor's own writes.
    struct Hidden { uint64_t first, second, owner; };
    std::vector<Hidden> u8_hidden;
    uint64_t u8_owner = 0;
    void u8_hide(uint64_t begin, uint64_t end, uint64_t owner = 0) {
        begin = std::max(begin, lo);
        end = std::min(end, hi);
        if (begin >= end) return;
        static uint64_t next = 0;   // pools_mu
        if (!owner) {
            if (!u8_owner) u8_owner = ++next;
            owner = u8_owner;
        }
        u8_reveal(begin, end);
        auto it = std::lower_bound(u8_hidden.begin(), u8_hidden.end(), begin,
                                   [](const auto& r, uint64_t at) { return r.first < at; });
        if (it != u8_hidden.end() && it->first == end && it->owner == owner) {
            end = it->second;
            it = u8_hidden.erase(it);
        }
        if (it != u8_hidden.begin() && it[-1].second == begin && it[-1].owner == owner)
            it[-1].second = end;
        else u8_hidden.insert(it, Hidden{begin, end, owner});
    }
    void u8_omitted(uint64_t begin, uint64_t end, const std::vector<std::pair<uint64_t, uint64_t>>& keep) {
        // wb_learn gives the copied ranges in address order. Only gaps stay in the mirror.
        for (const auto& [a, b] : keep) {
            u8_hide(begin, a);
            begin = std::max(begin, b);
        }
        u8_hide(begin, end);
    }
    bool u8_reveal(uint64_t begin, uint64_t end) {
        if (begin >= end || u8_hidden.empty()) return false;
        auto it = std::upper_bound(u8_hidden.begin(), u8_hidden.end(), begin,
                                   [](uint64_t at, const auto& r) { return at < r.second; });
        if (it == u8_hidden.end() || it->first >= end) return false;
        if (it->first < begin) {
            const auto tail = it->second;
            const auto owner = it->owner;
            it->second = begin;
            ++it;
            if (tail > end) {
                u8_hidden.insert(it, Hidden{end, tail, owner});
                return true;
            }
        }
        auto last = it;
        while (last != u8_hidden.end() && last->second <= end) ++last;
        if (last != u8_hidden.end() && last->first < end) last->first = end;
        u8_hidden.erase(it, last);
        return true;
    }
    void u8_inherit(const Pool& old) {
        for (const auto& r : old.u8_hidden) u8_hide(r.first, r.second, r.owner);
    }
    void u8_captured(uint64_t at, uint64_t gen, bool protected_page,
                     const uint8_t* before = nullptr, const uint8_t* after = nullptr) {
        // A dirty bit says nothing about neighbouring indices. Equal bytes,
        // including a store of the same value, still need a real mirror sync.
        if (protected_page || gen <= synced_gen || !before || !after) return;
        for (size_t i = 0; i < 4096;) {
            if (before[i] == after[i]) { ++i; continue; }
            const size_t start = i++;
            while (i < 4096 && before[i] != after[i]) ++i;
            u8_reveal(at + start, at + i);
        }
    }
    void u8_written_back(const Pool& old, uint64_t begin, uint64_t end) {
        for (const auto& r : old.u8_hidden) {
            const auto a = std::max(begin, r.first), z = std::min(end, r.second);
            if (a >= z) continue;
            for (size_t i = u8_hidden.size(); i-- > 0;) {
                const auto h = u8_hidden[i];
                if (h.second <= a) break;
                if (h.owner == r.owner) u8_reveal(std::max(a, h.first), std::min(z, h.second));
            }
        }
    }
    bool u8_overlap(uint64_t begin, uint64_t end) const {
        auto it = std::upper_bound(u8_hidden.begin(), u8_hidden.end(), begin,
                                   [](uint64_t at, const auto& r) { return at < r.second; });
        return it != u8_hidden.end() && it->first < end;
    }
    // (and the GPU wrote it through a binding of its mirror, copied back or not: after a save reload, the mirrors of such pools
    // given back and made again left cyan in play and over the Start menu (RX 5500M, gone with every mirror kept); kept too)
    bool gpu_written = false;
    bool inherit_lost = false;   // (retired, and the pool that took it in made no mirror in time to copy its GPU contents)
    // (EvilOOT) retired with its mirror on: the pool that took it in copies the GPU's contents from it when its own mirror is
    // made (mirror_make), and until then the mirror stays (mirrors_give_back)
    bool inherit_pending = false;
    uint64_t retired_epoch = 0;
    int64_t retired_ms = 0;      // (retired: when, import_now_ms; where its import waits before going back, the wait counts from here)
    bool prefetched = false;     // (amd-fix) imported ahead by the background thread, not bound yet
    // (longshot, mirror_trim.h) mostly outside every game pool since this submission (0: not); how often its range was trimmed
    // before; and, retired by a trim, its mirror's contents wanted by each of the pools made from its live parts
    uint64_t dead_since = 0;
    uint8_t trims = 0;
    uint64_t trim_epoch = 0;   // (the submission its range was last trimmed in)
    bool trimmed = false;
    // (longshot, import_dead.h) outside every game pool since this recording (0: inside one at the last look), and the newest
    // value the game had been handed then
    uint64_t dead_value = 0, dead_pushed = 0;
    // (longshot) the write-back's diff: what guest memory holds of the pool, in VRAM, and the pages of it known to be so
    VkBuffer shadow = VK_NULL_HANDLE;
    VmaAllocation shadow_alloc = nullptr;
    VkDeviceAddress shadow_address = 0;
    std::vector<uint64_t> shadow_known;   // (a bit a page)
    // (longshot, RX_VK_SHADOW_SPARSE: shadow_bind) a sparse shadow: memory only in the blocks a page was copied into, bound as
    // they are first needed and kept until the shadow goes (a known page is always in a block with memory)
    bool shadow_sparse = false;
    VkMemoryRequirements shadow_req{};          // (its block: alignment; the memory types)
    std::vector<VmaAllocation> shadow_blocks;   // (a block's memory; nullptr: none, it reads 0)
    uint64_t shadow_held = 0;                   // (its bytes in VRAM: the whole pool, or its blocks with memory)
    // (longshot, RX_VK_MIRROR_SPARSE: sparse_mirror.h) a sparse mirror: memory only in the blocks a game pool is in
    bool sparse = false;
    bool any_wanted = false;              // (in sparse_wanted: a binding reached a block with none)
    uint64_t sparse_block_bytes = 0, sparse_size = 0;   // (its block, and its buffer's size in whole blocks)
    uint32_t sparse_types = 0;            // (the memory types its blocks can be of)
    uint64_t sparse_made = 0;             // (the size its buffer was created with: the next mirror of it may take the buffer, sparse_spare.h)
    std::vector<VmaAllocation> blocks;    // (a block's memory; nullptr: none)
    std::vector<uint8_t> has;             // (1: it has memory. Read without the lock by the bindings' fast path: atomic_ref)
    std::vector<uint8_t> wanted;          // (blocks given memory at the next submission)
    std::vector<uint64_t> block_dead_since;     // (the submission a block with memory was first seen with no game pool in it; 0: one is)
    std::vector<VmaAllocation> released;  // (a block's memory given back but not freed yet: still bound, taken back as it is)
    std::vector<uint32_t> release_gen;    // (a block's releases and take-backs counted: only the latest dead_blocks entry acts)
    std::vector<uint64_t> last_bound;     // (the submission a binding last reached a block: atomic_ref, the bindings' fast path too)
    uint64_t resident_bytes = 0;
    std::vector<std::pair<uint64_t, uint64_t>> refill;   // (offset, size: written in guest memory where blocks had memory)
    bool shadow_wanted = false;   // (its write-back was worth one: one given back under VRAM pressure is made again)
    // (longshot, alias isolation: memory_admit) retired or evicted after work was recorded in this handoff epoch: that work may
    // still reach it, so no other memory over its bytes may be made until the next handoff (alias_conflict). 0: never
    uint64_t alias_ref = 0;
};
/// (longshot) A pool's import released before it was published (a plan's failed part): the buffer, then its memory, and on macOS
/// its view, whose last owner is its backing (DarwinImportView: never copied, so a Pool moves)
template<class T> void destroy_import(T& p) {
#if defined(__APPLE__)
    p.import_view.reset();
#else
    if (p.buffer) destroy_import_buffer(p.buffer);
    if (p.memory) vkFreeMemory(dev.device, p.memory, nullptr);
    for (VkDeviceMemory m : p.pieces) vkFreeMemory(dev.device, m, nullptr);
#endif
    p.buffer = VK_NULL_HANDLE, p.memory = VK_NULL_HANDLE;
    p.pieces.clear();
}
uint64_t mem_rec_value = 0, mem_completed = 0;   // (the recording being made, and the GPU's progress)

// (longshot) The pool table's lookups. The pools may overlap: the game makes pools over other pools' memory, and the host lists
// each one (host/nvdrv.c hos_gpu_pools). Every lookup took the last pool starting at or below an address; with a short pool
// starting inside a long one, that is the short one, which doesn't hold an address in the long one past its end, and the lookup
// found no pool: a binding there got no import. A lookup now takes that pool when it holds what is asked, as before, and else
// the nearest pool below it that does, by `outer`: the last pool before this one whose end is past this one's start. The pools
// between the two end before this one starts, so none of them holds an address at or above its start; a lookup goes down that
// chain, one step for each pool that doesn't hold all it asks (a short pool inside a long one points at the long one).
struct GuestPool {
    static constexpr uint32_t kNone = UINT32_MAX;
    uint64_t lo = 0, hi = 0;   // (aligned outwards the same way, so an import covers what the lookup found)
    uint32_t outer = kNone;    // (the index of the last pool before this one in the table whose end is past its start)
    uint64_t reach = UINT64_MAX;   // (the furthest end of this pool and its outers' chain: a lookup stops where it's behind;
                                   // unlinked, none)

    /// Each pool's outer and reach, in a table sorted by lo, then hi
    static void link(std::vector<GuestPool>& pools) {
        std::vector<uint32_t> open;   // (the pools whose end may be past a later one's start, the last one on top)
        for (size_t i = 0; i < pools.size(); i++) {
            while (!open.empty() && pools[open.back()].hi <= pools[i].lo) open.pop_back();   // (and past every later start)
            pools[i].outer = open.empty() ? kNone : open.back();
            pools[i].reach = open.empty() ? pools[i].hi : std::max(pools[i].hi, pools[open.back()].reach);
            open.push_back((uint32_t)i);
        }
    }
    /// The index of the pool holding [a, a + n): the last one starting at or below a when it does, else the nearest one below it
    /// that does; -1 when none does or n is 0
    static long holding(const std::vector<GuestPool>& pools, uint64_t a, uint64_t n) {
        if (!n) return -1;
        const auto at = std::upper_bound(pools.begin(), pools.end(), a, [](uint64_t v, const GuestPool& p) { return v < p.lo; });
        for (uint32_t i = at == pools.begin() ? kNone : (uint32_t)(at - pools.begin() - 1); i != kNone; i = pools[i].outer) {
            if (pools[i].reach <= a || pools[i].reach - a < n) break;   // (no pool left on the chain reaches a + n)
            if (pools[i].hi > a && pools[i].hi - a >= n) return (long)i;
        }
        return -1;
    }
    /// Whether a pool overlaps [a, b)
    static bool overlapping(const std::vector<GuestPool>& pools, uint64_t a, uint64_t b) {
        const auto at = std::lower_bound(pools.begin(), pools.end(), b, [](const GuestPool& p, uint64_t v) { return p.lo < v; });
        for (uint32_t i = at == pools.begin() ? kNone : (uint32_t)(at - pools.begin() - 1); i != kNone && pools[i].reach > a;
             i = pools[i].outer)
            if (pools[i].hi > a) return true;
        return false;
    }
};

std::vector<GuestPool> guest_pools;   // by lo, then hi, from the host, linked (GuestPool::link); they may overlap
std::atomic<uint64_t> guest_pools_gen{1};   // (bumped when that table is replaced: a span cached without the lock goes stale)
std::map<uint64_t, Pool> imported;    // by lo, made on first use
Pool* last_pool = nullptr;            // (the last pool_of hit: draws in a row bind buffers of the same pools)
extern Pool* pool_cache[4096];
void retire_pool(std::map<uint64_t, Pool>::iterator it);
Pool* pool_lookup(uint64_t guest, uint64_t size);
// (longshot) The spans of the imports in `imported`, for the scans down the table by start (import_reach.h): how far below an
// address one that reaches it may start. Kept by imported_add and imported_take, the only ways in and out (pools_mu held)
import_reach::Reach live_reach;
/// An import into the table, counted in live_reach (pools_mu held). It takes the Pool by move: on macOS a Pool owns its import
/// view (DarwinImportView) and cannot be copied
std::map<uint64_t, Pool>::iterator imported_add(Pool&& p) {
    const uint64_t lo = p.lo, span = p.hi - p.lo;
    const auto [it, added] = imported.emplace(lo, std::move(p));
    if (added) live_reach.add(span);
    return it;
}
uint64_t imports_taken = 0;   // (imported_take's count: memory_rb_refresh's kept plan, which keeps Pool*s, sees one gone)
/// An import out of the table, its node (and the Pool in it) kept where it is, no longer counted (pools_mu held)
std::map<uint64_t, Pool>::node_type imported_take(std::map<uint64_t, Pool>::iterator it) {
    live_reach.remove(it->second.hi - it->second.lo);
    imports_taken++;
    return imported.extract(it);
}
#ifdef _WIN32
struct SrwMutex {   // (a slim reader/writer lock: half std::mutex's cost, taken for every buffer a draw binds)
    SRWLOCK l = SRWLOCK_INIT;
    void lock() { AcquireSRWLockExclusive(&l); }
    void unlock() { ReleaseSRWLockExclusive(&l); }
};
#else
// (off Windows SRWLOCK is a pthread rwlock, host/posix/windows.h: more atomic steps than a mutex for a lock only ever taken whole)
using SrwMutex = std::mutex;
#endif
SrwMutex pools_mu;
U8Missing u8_missing;
// (longshot, BeanBot's F2 on #3614; pools_mu) The pages the replay itself wrote on the CPU (guest_cpu_write: a copy or a report
// with no import), at the generation each had then, on a card without 8-bit index buffers: the replay's write marks a page as
// the game's do (nvn_gpu_write), and a capture made since takes it, while guest memory holds what a later draw of the
// submission reads (memory_u8_read). The bytes themselves in u8_live_writes, for that generation: they vouch for those bytes
// alone, not the rest of the page (BeanBot's F10 on #3614). Past kU8ReplayPages (~19 MB of bytes), the pages restamped since
// are let go; all of them, when that leaves over three quarters: those pages' next reads are refused until copied
std::unordered_map<uint32_t, uint64_t> u8_replay_pages;
U8Replay u8_live_writes;
constexpr size_t kU8ReplayPages = 1u << 12;
// (and each write numbered, by page, the number of its last: a page's capture copies made before the replay wrote it and
// after differ by the replay's bytes, not the CPU's, and take_capture's comparison asks (u8_baseline_holds_writebacks). No
// stamp and no write-back note has them. Past kU8ReplayWritten pages, all let go and a floor: a copy made before it asks no
// more. u8_replay_write_seq is read by capture_make, before its copy, and set after the write is in guest memory)
std::atomic<uint64_t> u8_replay_write_seq{0};
std::unordered_map<uint32_t, uint64_t> u8_replay_written;
uint64_t u8_replay_floor = 0;
constexpr size_t kU8ReplayWritten = 1u << 16;
// (and the GPU's writes in place past 1 MiB (note_direct_write), which no write-back note has either: by their submission's
// value. A completed write can still be newer than a retained capture. Keep the last 64 ranges,
// folding each evicted value into the floor so older captures cannot serve as baselines.)
struct U8BigDirect { uint64_t lo, hi, value; };
std::vector<U8BigDirect> u8_big_direct;
uint64_t u8_big_direct_floor = 0;
uint32_t generation = ~0u;
uint64_t align = 4096;
uint64_t max_import_size = UINT64_MAX;
int failures = 0;
// (longshot) Alias isolation (memory_admit, vk_internal.h): no two memories over the same guest bytes within one handoff epoch,
// where two host imports of the same bytes read stale data within a submission (memory_init: macOS). Elsewhere it stays off and
// every path below is as it was. Off Apple (mac_paths.h) a constant: never set there, so the compiler drops what it guards.
#if LS_MAC_PATHS
bool alias_isolation = false;
#else
constexpr bool alias_isolation = false;
#endif
uint64_t alias_epoch = 1;   // (pools_mu) bumped at each handoff: every submission before it is done (memory_admit_after_handoff)
bool alias_dirty = false;   // (pools_mu) work that may reach the live imports (a binding, or the page table) recorded since then
bool alias_conflict(uint64_t lo, uint64_t hi, VkDeviceMemory same = VK_NULL_HANDLE);   // (with the retirement queues, below)
bool seg_overlaps(uint64_t lo, uint64_t hi);   // ([lo, hi) over a segmented domain: SegMem, with the admission's state below)
bool admitting = false;     // (pools_mu) memory_admit makes its plan: pool_lookup's guard does not refuse the planner's own growth
ImportHolds import_holds;          // (issue 218: a failed import is not tried again for ImportHolds::kGapMs; macOS: import_refusals)
ImportHolds grow_holds;            // (import_holds_mu) grown ranges whose new mirror the driver refused: not sent again for
                                   // kGapMs, served their copy. Apart from import_holds: the synchronous path still imports them
std::mutex import_holds_mu;
thread_local bool import_cooling = false;
thread_local VkResult import_result = VK_SUCCESS;
#if defined(__APPLE__)
ImportRefusals import_refusals;    // (import_holds_mu) macOS: refused imports, asked again only once their backing changed
thread_local const char* import_step = "";   // (the call that refused the import import_result is from)
/// The page the hardware maps (vm_kernel_page_size): 16 KiB on Apple Silicon, also under Rosetta, where the process's is 4 KiB
uint64_t darwin_hardware_page() { return vm_kernel_page_size; }
#endif
// (longshot, the map-change proposal 04's B2) one driver import at a time, the replay's own first: import_gate.h. Set on the
// background imports' thread (bg_main). RX_VK_IMPORT_GATE=0: the two import side by side, as before
import_gate::Gate imports_gate;
thread_local bool import_bg_thread = false;
bool import_gate_on() {
    static const bool on = [] { const char* e = getenv("RX_VK_IMPORT_GATE"); return !e || atoi(e) != 0; }();
    return on;
}

int64_t import_now_ms() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}
#if defined(__APPLE__)
/// What a refusal of [lo, hi) depends on, read before the import is asked (a change during the attempt counts as one)
uint64_t import_backing(uint64_t lo, uint64_t hi) { return host->guest_backing_generation(lo, hi); }
thread_local uint64_t import_backing_seen = 0, import_given_back_seen = 0;   // (import_on_hold's reads: a refusal's key)
#endif
bool import_on_hold(uint64_t lo, uint64_t hi) {
#if defined(__APPLE__)
    import_step = "";
    import_backing_seen = import_backing(lo, hi), import_given_back_seen = st_retired_imports_freed;
    std::lock_guard lk(import_holds_mu);
    import_cooling = !import_refusals.allow(lo, hi, import_backing_seen, import_given_back_seen, texture_frame_no());
#else
    std::lock_guard lk(import_holds_mu);
    import_cooling = !import_holds.allow(lo, hi, import_now_ms());
#endif
    return import_cooling;
}
void import_remember_failure(uint64_t lo, uint64_t hi) {
    std::lock_guard lk(import_holds_mu);
#if defined(__APPLE__)
    // (no step named: import_pool's own size check, the one refusal before the darwin_* calls, which name theirs)
    import_refusals.refuse(lo, hi, import_backing_seen, import_given_back_seen, (int32_t)import_result,
                           *import_step ? import_step : "the device's allocation/buffer limit");
#else
    import_holds.deny_for(lo, hi, import_now_ms());
#endif
}

constexpr VkBufferUsageFlags kUsage =
    VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT |
    VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_VERTEX_BUFFER_BIT |
    VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
    VK_BUFFER_USAGE_UNIFORM_TEXEL_BUFFER_BIT | VK_BUFFER_USAGE_STORAGE_TEXEL_BUFFER_BIT;
// with RX_VK_RT on a device that traces, the pools and their mirrors are acceleration structure build inputs too
// (vk_rt_scene.cpp builds bottom levels from the game's vertex and index buffers where they are): 0 otherwise
VkBufferUsageFlags pool_usage() { return kUsage | rt::scene_buffer_usage(); }

#if defined(__APPLE__)
int darwin_guest_imported(uint64_t lo, uint64_t hi);   // Existing resource owners only; no second guest lifetime registry.

// The import's backing must be mapped guest memory. Reserved pages are committed; committed pages are left exactly as they are,
// whatever their CPU protection: a read-only CPU write watch, or a page the guest or a diagnostic made NOACCESS, is CPU-side
// state (Darwin's VirtualQuery reports the demand-paged guest window committed, with each page's own protection). The GPU's
// access to the pages it imports is its own mapping, not the CPU's page protection: refusing the whole import for one such
// page left every binding in its range unbound (reading zeros), where the driver itself decides whether it can import them and
// says so in its VkResult (import_pool's failure path, logged and held). Only an unmapped page or a failed query refuses.
bool darwin_import_commit(uint64_t lo, uint64_t hi) {
    uint8_t* const base = host->guest_base();
    for (uint64_t at = lo; at < hi;) {
        MEMORY_BASIC_INFORMATION mi{};
        if (VirtualQuery(base + at, &mi, sizeof mi) != sizeof mi || !mi.RegionSize) return false;
        const uintptr_t start = (uintptr_t)mi.BaseAddress, here = (uintptr_t)(base + at);
        if (start > here || mi.RegionSize > UINTPTR_MAX - start || start + mi.RegionSize <= here) return false;
        const uint64_t end = at + std::min<uint64_t>(hi - at, start + mi.RegionSize - here);
        if (mi.State == MEM_RESERVE) {
            if (VirtualAlloc(base + at, (SIZE_T)(end - at), MEM_COMMIT, PAGE_READWRITE) != base + at) return false;
        } else if (mi.State != MEM_COMMIT) return false;
        at = end;   // Existing committed pages (write watches, NOACCESS) are never recommitted or reprotected.
    }
    return true;
}

std::shared_ptr<DarwinImportBacking> darwin_pin_backing(darwin_import::Range range) {
    darwin_import::Range checked;
    if (!darwin_import::rounded(range.lo, range.hi, align, host->guest_size(), checked) ||
        checked.lo != range.lo || checked.hi != range.hi || range.hi - range.lo > max_import_size) {
        import_step = "the backing's geometry", import_result = VK_ERROR_MEMORY_MAP_FAILED;
        return {};
    }
    std::shared_ptr<DarwinImportBacking> b;
    try { b = std::make_shared<DarwinImportBacking>(); }
    catch (const std::bad_alloc&) { import_step = "the backing's record", import_result = VK_ERROR_OUT_OF_HOST_MEMORY; return {}; }
    b->lo = range.lo, b->hi = range.hi;
    if (!host->guest_import_pin || !host->guest_import_unpin || host->guest_import_pin(range.lo, range.hi) != 1) {
        import_step = "the host's pin", import_result = VK_ERROR_MEMORY_MAP_FAILED;
        return {};
    }
    b->pinned = true;
    return b;
}

bool darwin_allocate_backing(DarwinImportBacking& b, uint32_t buffer_types) {
    if (!darwin_import_commit(b.lo, b.hi)) {
        import_step = "the host's commit", import_result = VK_ERROR_MEMORY_MAP_FAILED;
        return false;
    }
    VkMemoryHostPointerPropertiesEXT hp{VK_STRUCTURE_TYPE_MEMORY_HOST_POINTER_PROPERTIES_EXT};
    import_step = "vkGetMemoryHostPointerPropertiesEXT";
    import_result = vkGetMemoryHostPointerPropertiesEXT(dev.device, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT,
                                                       host->guest_base() + b.lo, &hp);
    if (import_result != VK_SUCCESS) return false;
    const VkMemoryPropertyFlags need = VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
    for (uint32_t i = 0; i < dev.memory.memoryTypeCount; ++i)
        if ((hp.memoryTypeBits & buffer_types & (1u << i)) && (dev.memory.memoryTypes[i].propertyFlags & need) == need) {
            b.type = i;
            break;
        }
    if (b.type == UINT32_MAX) {
        import_step = "no host-visible coherent memory type", import_result = VK_ERROR_FEATURE_NOT_PRESENT;
        return false;
    }
    VkMemoryAllocateFlagsInfo flags{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
    flags.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
    VkImportMemoryHostPointerInfoEXT im{VK_STRUCTURE_TYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT};
    im.pNext = &flags;
    im.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT;
    im.pHostPointer = host->guest_base() + b.lo;
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.pNext = &im, ai.allocationSize = b.hi - b.lo, ai.memoryTypeIndex = b.type;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    import_step = "vkAllocateMemory over the host pages";
    import_result = vkAllocateMemory(dev.device, &ai, nullptr, &memory);
    if (import_result != VK_SUCCESS) return false;   // The output of a failed allocation is not an owned handle.
    b.memory = memory;
    return true;
}

bool darwin_import_view(uint64_t lo, uint64_t hi, Pool& p, std::shared_ptr<DarwinImportBacking> b, bool extend_unallocated = false) {
    if (!b || !b->pinned || lo < b->lo || hi > b->hi || hi <= lo || p.buffer || p.memory) {
        import_step = "the view's range", import_result = VK_ERROR_MEMORY_MAP_FAILED;
        return false;
    }
    VkExternalMemoryBufferCreateInfo eb{VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO};
    eb.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT;
    VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bi.pNext = &eb, bi.size = hi - lo, bi.usage = kUsage;
    // (the buffer's requirements asked without the buffer, and its memory made first: the buffer is made and bound together
    // below. MoltenVK names every buffer with a device address in every command buffer from the moment it is made; one made
    // here and bound 2 ms later, after the memory's allocation, was named unbound ("resource should not be nil", Metal's
    // debug layer): the device lost entering the scene, "Invalid Resource")
    VkDeviceBufferMemoryRequirements dq{VK_STRUCTURE_TYPE_DEVICE_BUFFER_MEMORY_REQUIREMENTS};
    dq.pCreateInfo = &bi;
    VkMemoryRequirements2 req2{VK_STRUCTURE_TYPE_MEMORY_REQUIREMENTS_2};
    if (!vkGetDeviceBufferMemoryRequirements) {
        import_step = "vkGetDeviceBufferMemoryRequirements", import_result = VK_ERROR_FEATURE_NOT_PRESENT;
        return false;
    }
    vkGetDeviceBufferMemoryRequirements(dev.device, &dq, &req2);
    const VkMemoryRequirements req = req2.memoryRequirements;
    DarwinImportView view;
    view.backing = b;
    if (extend_unallocated && !b->memory && req.size > b->hi - lo) {
        darwin_import::Range full;
        if (req.size > UINT64_MAX - lo || !darwin_import::rounded(b->lo, lo + req.size, align, host->guest_size(), full)) {
            import_step = "the enlarged backing's geometry", import_result = VK_ERROR_MEMORY_MAP_FAILED;
            return false;
        }
        auto enlarged = darwin_pin_backing(full);
        if (!enlarged) return false;
        b = std::move(enlarged);   // Full new pin before the preparatory pin ends; no driver payload exists yet.
        view.backing = b;
    }
    const uint64_t offset = lo - b->lo;
    if (!req.alignment || offset % req.alignment || req.size < hi - lo || req.size > b->hi - lo ||
        (b->memory && !(req.memoryTypeBits & (1u << b->type)))) {
        import_step = "the buffer's requirements", import_result = VK_ERROR_MEMORY_MAP_FAILED;
        return false;
    }
    if (!b->memory && !darwin_allocate_backing(*b, req.memoryTypeBits)) return false;
    VkBuffer buffer = VK_NULL_HANDLE;
    {   // (the queue's lock, so that no submission is made between the two: taken by trying, never waiting on the recorder,
        // and for 50 ms at most (a caller holding it already goes on without it, as before)
        const auto until = std::chrono::steady_clock::now() + std::chrono::milliseconds(50);
        bool locked = dev.present_mu.try_lock();
        while (!locked && std::chrono::steady_clock::now() < until) std::this_thread::yield(), locked = dev.present_mu.try_lock();
        import_step = "vkCreateBuffer";
        import_result = vkCreateBuffer(dev.device, &bi, nullptr, &buffer);
        if (import_result == VK_SUCCESS) {
            import_step = "vkBindBufferMemory";
            import_result = vkBindBufferMemory(dev.device, buffer, b->memory, offset);
        }
        if (locked) dev.present_mu.unlock();
    }
    if (buffer) view.buffer = buffer;   // (destroyed with the view on a failure from here)
    if (import_result != VK_SUCCESS) return false;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = buffer;
    const VkDeviceAddress address = vkGetBufferDeviceAddress(dev.device, &da);
    if (!address) {
        import_step = "vkGetBufferDeviceAddress", import_result = VK_ERROR_UNKNOWN;
        return false;
    }
    p.lo = lo, p.hi = hi, p.buffer = buffer, p.memory = b->memory, p.address = address;
    p.import_view = std::move(view);
    return true;
}

bool darwin_import_pool(uint64_t lo, uint64_t hi, Pool& p) {
    darwin_import::Range backing;
    if (!darwin_import::rounded(lo, hi, align, host->guest_size(), backing)) {
        import_step = "the import's geometry", import_result = VK_ERROR_MEMORY_MAP_FAILED;
        return false;
    }
    auto b = darwin_pin_backing(backing);
    return b && darwin_import_view(backing.lo, backing.hi, p, std::move(b), true);
}
#endif

#ifdef __linux__
// Guest memory handed to the GPU as a dma-buf over the game's own pages: the window is a memfd's (host/hos_main.c),
// and /dev/udmabuf makes a dma-buf of a range of it, which the device imports like any other. The pages are the same ones
// the game reads and writes (nothing is copied), pinned once when it is made. A host-pointer import (VK_EXT_external_memory_host)
// is a userptr buffer object to amdgpu, whose pages the kernel looks up again at every command submission, and RADV puts every
// buffer object in every submission: with ~1.5 GB of pools imported that was 15-45 ms a submission in Kokiri Forest,
// 3-8 fps with 11 ms of GPU work. A pool larger than udmabuf's size limit (/sys/module/udmabuf/parameters/size_limit_mb,
// 64 MB unless raised) is made of several dma-bufs of at most that size, bound one after another into a sparse buffer, so the
// pool is still one buffer with one device address and nobody has to raise the limit. RX_VK_NO_DMABUF=1: host pointers only,
// as before; dmabuf_piece_mb=<n>: pieces of at most n MB (to try the sparse path with the limit raised)
struct UdmabufCreate { uint32_t memfd, flags; uint64_t offset, size; };
constexpr unsigned long kUdmabufCreate = (1ul << 30) | (sizeof(UdmabufCreate) << 16) | ('u' << 8) | 0x42;   // (_IOW('u', 0x42, ...))
int dmabuf_memfd = -2, dmabuf_dev = -1, dmabuf_failures = 0;
uint64_t dmabuf_limit = 0;

/// The memory of guest [lo, lo + size) as an imported dma-buf; VK_NULL_HANDLE when udmabuf or the import refused it
VkDeviceMemory dma_buf_memory(uint64_t lo, uint64_t size) {
    UdmabufCreate c{(uint32_t)dmabuf_memfd, 1 /* UDMABUF_FLAGS_CLOEXEC */, lo, size};
    const int fd = ioctl(dmabuf_dev, kUdmabufCreate, &c);
    if (fd < 0) {
        if (dmabuf_failures++ < 8)
            logf("vk: guest %#llx..%#llx: no udmabuf (errno %d)", (unsigned long long)lo, (unsigned long long)(lo + size), errno);
        return VK_NULL_HANDLE;
    }
    static uint32_t type = UINT32_MAX;   // (the same for every dma-buf of the window: asked once)
    if (type == UINT32_MAX) {
        VkMemoryFdPropertiesKHR fp{VK_STRUCTURE_TYPE_MEMORY_FD_PROPERTIES_KHR};
        if (vkGetMemoryFdPropertiesKHR(dev.device, VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT, fd, &fp) == VK_SUCCESS) {
            for (uint32_t i = 0; i < dev.memory.memoryTypeCount && type == UINT32_MAX; i++)   // (host visible, coherent, first)
                if ((fp.memoryTypeBits >> i & 1) &&
                    (dev.memory.memoryTypes[i].propertyFlags & (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) ==
                        (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT))
                    type = i;
            for (uint32_t i = 0; i < dev.memory.memoryTypeCount && type == UINT32_MAX; i++)
                if (fp.memoryTypeBits >> i & 1) type = i;
        }
        if (type == UINT32_MAX) {
            close(fd);
            if (dmabuf_failures++ < 8) logf("vk: a dma-buf of guest memory has no memory type");
            return VK_NULL_HANDLE;
        }
    }
    VkImportMemoryFdInfoKHR im{VK_STRUCTURE_TYPE_IMPORT_MEMORY_FD_INFO_KHR};
    im.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
    im.fd = fd;
    VkMemoryAllocateFlagsInfo fl{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
    fl.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
    im.pNext = &fl;
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.pNext = &im;
    ai.allocationSize = size;
    ai.memoryTypeIndex = type;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    const VkResult r = vkAllocateMemory(dev.device, &ai, nullptr, &memory);
    if (r != VK_SUCCESS) {   // (the fd is the caller's again when the import fails)
        close(fd);
        if (dmabuf_failures++ < 8)
            logf("vk: guest %#llx..%#llx: its dma-buf not imported (VkResult %d)", (unsigned long long)lo,
                 (unsigned long long)(lo + size), (int)r);
        return VK_NULL_HANDLE;
    }
    return memory;
}

/// A pool larger than a dma-buf may be: a sparse buffer, each `piece` bytes of it bound to its own dma-buf
bool import_dma_buf_pieces(uint64_t lo, uint64_t hi, uint64_t piece, Pool& p) {
    VkExternalMemoryBufferCreateInfo eb{VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO};
    eb.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
    VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bi.pNext = &eb;
    bi.flags = VK_BUFFER_CREATE_SPARSE_BINDING_BIT;
    bi.size = hi - lo;
    bi.usage = pool_usage();
    VkBuffer buffer = VK_NULL_HANDLE;
    if (vkCreateBuffer(dev.device, &bi, nullptr, &buffer) != VK_SUCCESS) {
        if (dmabuf_failures++ < 8) logf("vk: pool %#llx..%#llx: no sparse buffer for its dma-bufs", (unsigned long long)lo, (unsigned long long)hi);
        return false;
    }
    VkMemoryRequirements req{};
    vkGetBufferMemoryRequirements(dev.device, buffer, &req);
    // (each piece starts at a multiple of the sparse block size; the last runs to the end of what the buffer needs, past hi
    // when the size rounds up: the window's next pages, which the buffer never reaches)
    const uint64_t align = std::max<uint64_t>(req.alignment, 4096);
    piece = piece / align * align;
    const uint64_t end = lo + req.size;
    if (!piece || (req.size & 4095) || end > host->guest_size()) {
        destroy_import_buffer(buffer);
        if (dmabuf_failures++ < 8)
            logf("vk: pool %#llx..%#llx: sparse block %llu, size %llu: not in dma-bufs of %llu", (unsigned long long)lo,
                 (unsigned long long)hi, (unsigned long long)req.alignment, (unsigned long long)req.size, (unsigned long long)piece);
        return false;
    }
    std::vector<VkDeviceMemory> memories;
    std::vector<VkSparseMemoryBind> binds;
    for (uint64_t off = 0; off < req.size; off += piece) {
        const uint64_t n = std::min(piece, req.size - off);
        const VkDeviceMemory m = dma_buf_memory(lo + off, n);
        if (!m) break;
        memories.push_back(m);
        binds.push_back({off, n, m, 0, 0});
    }
    VkResult res = VK_ERROR_UNKNOWN;
    if (binds.size() == (req.size + piece - 1) / piece) {
        VkSparseBufferMemoryBindInfo bb{buffer, (uint32_t)binds.size(), binds.data()};
        VkBindSparseInfo si{VK_STRUCTURE_TYPE_BIND_SPARSE_INFO};
        si.bufferBindCount = 1;
        si.pBufferBinds = &bb;
        static VkFence fence = VK_NULL_HANDLE;   // (the background importer and the recording thread can both import)
        static std::mutex fence_mu;
        std::lock_guard fk(fence_mu);
        if (!fence) {
            VkFenceCreateInfo fi{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
            vkCreateFence(dev.device, &fi, nullptr, &fence);
        }
        {   // (nothing uses the new buffer yet, so no wait for earlier work. present_mu whichever queue binds: a wait for the
            // whole device is made under it (device_wait_idle_locked), and no queue may be used meanwhile)
            std::lock_guard qk(dev.present_mu);
            std::unique_lock pq(dev.present_queue_mu, std::defer_lock);
            if (dev.dma_buf_sparse_queue == dev.queue) queue_flush_locked();   // (what the replay holds for this queue goes first)
            else if (dev.dma_buf_sparse_queue == dev.present_queue) pq.lock();
            res = vkQueueBindSparse(dev.dma_buf_sparse_queue, 1, &si, fence);
        }
        if (res == VK_SUCCESS) {
            res = vkWaitForFences(dev.device, 1, &fence, VK_TRUE, UINT64_MAX);
            vkResetFences(dev.device, 1, &fence);
        }
    }
    if (res != VK_SUCCESS) {
        destroy_import_buffer(buffer);
        for (VkDeviceMemory m : memories) vkFreeMemory(dev.device, m, nullptr);
        if (dmabuf_failures++ < 8)
            logf("vk: pool %#llx..%#llx: its %zu dma-bufs not bound (VkResult %d)", (unsigned long long)lo, (unsigned long long)hi,
                 memories.size(), (int)res);
        return false;
    }
    p.lo = lo, p.hi = hi, p.buffer = buffer, p.memory = memories[0];
    p.pieces.assign(memories.begin() + 1, memories.end());
    return true;
}

void radv_import_headroom(uint64_t bytes);

bool import_dma_buf(uint64_t lo, uint64_t hi, Pool& p) {
    static uint64_t piece = 0;
    if (dmabuf_memfd == -2) {
        dmabuf_memfd = -1;
        typedef int (*MemfdFn)(void);
        const MemfdFn fn = env_on("RX_VK_NO_DMABUF") ? nullptr : (MemfdFn)dlsym(RTLD_DEFAULT, "hos_posix_guest_memfd");
        const int fd = fn ? fn() : -1;
        // (NVIDIA's driver offers a dma-buf of the window two memory types, host visible and coherent (dma_buf_memory's choice)
        // and one with no flags, and refuses the first: VK_ERROR_OUT_OF_DEVICE_MEMORY for every pool, the sparse ones unbound,
        // and its kernel module logs "NVRM: memMap_IMPL: CPU mapping not supported for addressSpace: 0x1" at each start. Every
        // pool was a host-pointer import after all, which on NVIDIA is not slow, so the attempt is not made there. RTX 4090,
        // 615.78.08, Kokiri Forest uncapped, two runs each in turn: 81.3 and 80.4 fps with the attempt, 81.5 and 79.6 without
        // it, no difference beyond the 1 to 2 % between identical runs)
        const bool nvidia = dev.driver_id == VK_DRIVER_ID_NVIDIA_PROPRIETARY;
        if (fd >= 0 && dev.dma_buf_import && vkGetMemoryFdPropertiesKHR && !nvidia) dmabuf_dev = open("/dev/udmabuf", O_RDWR | O_CLOEXEC);
        if (fd >= 0 && dmabuf_dev >= 0) {
            dmabuf_memfd = fd;
            dmabuf_limit = 64ull << 20;
            if (FILE* f = fopen("/sys/module/udmabuf/parameters/size_limit_mb", "r")) {
                unsigned long long mb = 0;
                if (fscanf(f, "%llu", &mb) == 1 && mb) dmabuf_limit = mb << 20;
                fclose(f);
            }
            piece = dmabuf_limit;
            if (const int32_t mb = settings_start().dmabuf_piece_mb; mb > 0) piece = std::min<uint64_t>(piece, (uint64_t)mb << 20);
        }
        logf("vk: guest memory as dma-bufs: %s", dmabuf_memfd >= 0 ? "yes" : !fn ? "no (no memfd window, or RX_VK_NO_DMABUF)"
                 : fd < 0 ? "no (the window is anonymous memory)" : !dev.dma_buf_import ? "no (VK_EXT_external_memory_dma_buf)"
                 : nvidia ? "no (NVIDIA's driver refuses them: host pointers)" : "no (/dev/udmabuf cannot be opened)");
        if (dmabuf_memfd >= 0)
            logf("vk: dma-bufs of at most %llu MB (udmabuf's limit %llu MB); larger pools %s", (unsigned long long)(piece >> 20),
                 (unsigned long long)(dmabuf_limit >> 20),
                 dev.dma_buf_sparse_queue ? "are several, in a sparse buffer" : "are host-pointer imports (no sparse binding)");
    }
    if (dmabuf_memfd < 0 || (lo & 4095) || (hi & 4095)) return false;
    if (hi - lo > piece && !dev.dma_buf_sparse_queue) return false;
    radv_import_headroom(hi - lo);
    if (hi - lo > piece) {
        if (!import_dma_buf_pieces(lo, hi, piece, p)) return false;
    } else {
        VkExternalMemoryBufferCreateInfo eb{VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO};
        eb.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT;
        VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
        bi.pNext = &eb;
        bi.size = hi - lo;
        bi.usage = pool_usage();
        VkBuffer buffer = VK_NULL_HANDLE;
        if (vkCreateBuffer(dev.device, &bi, nullptr, &buffer) != VK_SUCCESS) return false;
        const VkDeviceMemory memory = dma_buf_memory(lo, hi - lo);
        // Allocation alone does not make the buffer usable. A failed bind owns both resources,
        // but must leave no partial import for the host-pointer fallback to publish.
        if (!memory || vkBindBufferMemory(dev.device, buffer, memory, 0) != VK_SUCCESS) {
            destroy_import_buffer(buffer);
            if (memory) vkFreeMemory(dev.device, memory, nullptr);
            return false;
        }
        p.lo = lo, p.hi = hi, p.buffer = buffer, p.memory = memory;
    }
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = p.buffer;
    p.address = vkGetBufferDeviceAddress(dev.device, &da);
    if (env_on("RX_VK_LOG_ADDR"))   // (as import_pool's: which buffer a device fault's address is in)
        logf("vk: addr dma-buf %#llx..%#llx at gpu %#llx..%#llx", (unsigned long long)lo, (unsigned long long)hi,
             (unsigned long long)p.address, (unsigned long long)(p.address + (hi - lo)));
    static int64_t n = 0, bytes = 0, sparse = 0;
    n++, bytes += (int64_t)(hi - lo), sparse += !p.pieces.empty();
    if (n <= 4 || n % 64 == 0 || (!p.pieces.empty() && sparse <= 4))
        logf("vk: pool %#llx..%#llx a dma-buf%s (%lld so, %lld in pieces, %lld MB)", (unsigned long long)lo, (unsigned long long)hi,
             p.pieces.empty() ? "" : "s in a sparse buffer", (long long)n, (long long)sparse, (long long)(bytes >> 20));
    return true;
}
#endif

bool import_pool(uint64_t lo, uint64_t hi, Pool& p) {
    import_cooling = false;
    import_result = VK_SUCCESS;
    // (macOS: refused before over this backing: not asked again until the host changes its pages, or, for lack of memory,
    // gives an import back: import_on_hold's ImportRefusals. Elsewhere: tried recently and failed: not until the hold ends)
    if (import_on_hold(lo, hi)) return false;
    if (hi <= lo || hi - lo > max_import_size) {
        logf("vk: import %#llx..%#llx exceeds the device's allocation/buffer limit", (unsigned long long)lo,
             (unsigned long long)hi);
        import_remember_failure(lo, hi);
        return false;
    }
#if defined(__APPLE__)
    const bool ok = darwin_import_pool(lo, hi, p);
    if (!ok && import_result != VK_NOT_READY) import_remember_failure(lo, hi);
    return ok;
#else
    p.lo = lo;
    p.hi = hi;
    const import_gate::Turn turn(imports_gate, import_bg_thread, import_gate_on());   // (to the end: commit to bind)
    uint8_t* ptr = host->guest_base() + lo;
    const uint64_t bytes = hi - lo;
    using clk = std::chrono::steady_clock;
    const auto t0 = clk::now();
    clk::time_point t1, t2, t3, t4;
    struct Report {   // (where an import's time goes: logged for slow ones, 12 times)
        const clk::time_point &a, &b, &c, &d, &e;
        ~Report() {
            if (e.time_since_epoch().count() == 0) return;
            const double total = std::chrono::duration<double, std::milli>(e - a).count();
            static int logged;
            if (total < 2.0 || logged++ >= 12) return;
            auto ms = [](clk::time_point x, clk::time_point y) { return std::chrono::duration<double, std::milli>(y - x).count(); };
            logf("vk: import %.1f ms: commit+properties %.1f, buffer %.1f, allocate %.1f, bind+address %.1f", total, ms(a, b),
                 ms(b, c), ms(c, d), ms(d, e));
        }
    } report{t0, t1, t2, t3, t4};
    // (pages the game has not touched yet may be only reserved: committed now, as the pool's memory is usable)
    // (longshot) One commit avoids the slow query walk, but resets protection on committed pages too. Keep the walk
    // for CPU write watches: commit only reserved pages, leaving the watched pages read-only.
    // ponytail: add new watch switches here; query the host if watches stop requiring a startup switch.
    static const bool page_watches = getenv("RX_NVN_WATCH_TEX") || getenv("RX_NVN_WATCH_TEXELS_SRC") ||
                                     getenv("RX_VK_WATCH_CPU") || getenv("RX_VK_VERIFY_DIM");
    if (page_watches || VirtualAlloc(ptr, (SIZE_T)bytes, MEM_COMMIT, PAGE_READWRITE) != ptr)
        for (uint8_t* q = ptr; q < ptr + bytes;) {
            MEMORY_BASIC_INFORMATION mi{};
            if (VirtualQuery(q, &mi, sizeof mi) != sizeof mi) break;
            uint8_t* end = std::min((uint8_t*)mi.BaseAddress + mi.RegionSize, ptr + bytes);
            if (mi.State == MEM_RESERVE) VirtualAlloc(q, (size_t)(end - q), MEM_COMMIT, PAGE_READWRITE);
            q = end;
        }
#ifdef __linux__
    if (import_dma_buf(lo, hi, p)) {
        t1 = t2 = t3 = t4 = clk::now();
        return true;
    }
#endif
    // (the memory types this pointer can be imported as: asked for each pointer, the driver answers per pointer)
    VkMemoryHostPointerPropertiesEXT hp{VK_STRUCTURE_TYPE_MEMORY_HOST_POINTER_PROPERTIES_EXT};
    // (#859: each driver refusal leaves its VkResult in import_result, for pool_lookup's "not imported" line)
    if (const VkResult r = vkGetMemoryHostPointerPropertiesEXT(dev.device, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT,
                                                               ptr, &hp);
        r != VK_SUCCESS) {
        import_result = r;
        import_remember_failure(lo, hi);
        return false;
    }
    t1 = clk::now();
    VkExternalMemoryBufferCreateInfo eb{VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO};
    eb.handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT;
    VkBufferCreateInfo bi{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bi.pNext = &eb;
    bi.size = bytes;
    bi.usage = pool_usage();
    if (const VkResult r = vkCreateBuffer(dev.device, &bi, nullptr, &p.buffer); r != VK_SUCCESS) {
        import_result = r;
        import_remember_failure(lo, hi);
        return false;
    }
    // (the type must also be one the buffer allows, and the buffer must fit in the imported bytes)
    VkMemoryRequirements req{};
    vkGetBufferMemoryRequirements(dev.device, p.buffer, &req);
    uint32_t type = UINT32_MAX;
    for (uint32_t i = 0; i < dev.memory.memoryTypeCount && type == UINT32_MAX; i++)   // (host visible, coherent)
        if ((hp.memoryTypeBits & req.memoryTypeBits) >> i & 1 &&
            (dev.memory.memoryTypes[i].propertyFlags & (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) ==
                (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT))
            type = i;
    if (type == UINT32_MAX || req.size > bytes) {
        destroy_import_buffer(p.buffer);
        p.buffer = VK_NULL_HANDLE;
        import_remember_failure(lo, hi);
        return false;
    }
    t2 = clk::now();
    VkImportMemoryHostPointerInfoEXT im{VK_STRUCTURE_TYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT};
    im.handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT;
    im.pHostPointer = ptr;
    VkMemoryAllocateFlagsInfo fl{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
    fl.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
    im.pNext = &fl;
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.pNext = &im;
    ai.allocationSize = bytes;
    ai.memoryTypeIndex = type;
    const VkResult allocated = vkAllocateMemory(dev.device, &ai, nullptr, &p.memory);
    t3 = clk::now();
    const VkResult bound = allocated == VK_SUCCESS ? vkBindBufferMemory(dev.device, p.buffer, p.memory, 0) : allocated;
    if (bound != VK_SUCCESS) {
        import_result = bound;
        destroy_import_buffer(p.buffer);
        if (allocated == VK_SUCCESS) vkFreeMemory(dev.device, p.memory, nullptr);
        p.buffer = VK_NULL_HANDLE, p.memory = VK_NULL_HANDLE;
        import_remember_failure(lo, hi);
        return false;
    }
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = p.buffer;
    p.address = vkGetBufferDeviceAddress(dev.device, &da);
    if (env_on("RX_VK_LOG_ADDR"))   // (diagnostics: which buffer a device fault's address is in)
        logf("vk: addr import %#llx..%#llx at gpu %#llx..%#llx", (unsigned long long)lo, (unsigned long long)hi,
             (unsigned long long)p.address, (unsigned long long)(p.address + (hi - lo)));
    t4 = clk::now();
    return true;
#endif
}

} // namespace

// (longshot) guest memory's page table, for the pointers shaders follow (spirv_emit_context.cpp): a page's device address, 0 for none. Written as
// pools come and go, before the submissions that can reach them
uint64_t* guest_pages = nullptr;
// (longshot, RX_VK_TABLE_HOST_COPY) the table as the host last wrote it or handed it to the GPU, in host memory, for
// memory_table_cover's reads: the table itself is in memory the CPU does not cache on most cards, where a virtual binding's
// check read its ~1000 entries at ~160 ns each, 0.17 ms of the render thread a frame in the Market (PC 1). Zero pages: memory
// only where the table is written. nullptr, or table_copy_on false: the cover reads the table itself
uint64_t* guest_pages_cpu = nullptr;
uint64_t guest_pages_address = 0;
VkBuffer guest_pages_buffer = VK_NULL_HANDLE;
// (longshot, 11-07) A change to the table made while a submission is recorded goes into that submission's upload commands, after
// the mirror copies it records there, instead of into the table at once: the table is read by the GPU, and work submitted
// before (still running, or queued) read the new entries early. A pool's range zeroed at its merge read as unmapped (zero
// counts: the culling's foliage gone for a frame), and a mirror made but not yet filled read as garbage: the foliage
// culling 53caac5f looped on a count from it until Windows reset the driver (the device lost of ~1 start in 5, always
// after pool merges, 2 s after the GPU stopped)
using TableRun = PageTableRun;   // (page_table_census.h: its host check reads them too)
thread_local std::vector<TableRun> table_pending;
// (RX_VK_GP_TABLE's cover) the runs of the submissions' table writes the GPU may not have made yet: memory_table_flush hands them to
// the GPU as transfers into the table, which the host's view of it shows only once those have run. The cover reads the table as the
// GPU will: the host's entries, these after them (the oldest first), then its own recording's pending ones. Each kept until
// mem_completed reaches its recording's value (BeanBot's F1 on #4427: the last eight were kept, and the replay has 48 recording
// slots, so a write could cross a transfer still to run that had left the list)
struct TableFlushed { uint64_t value; std::vector<TableRun> runs; };
std::mutex table_flushed_mu;
std::deque<TableFlushed> table_flushed;
// (RX_VK_TABLE_HOST_COPY) off for good once a write straight into the table crosses runs of submissions' transfers into it the
// GPU may not have made yet: which of the two the table keeps is the GPU's timing, which the copy cannot know (the table itself
// shows it). Off too once more of those are held than are ever in flight (memory_table_flush): a crossing could go unseen
std::atomic<bool> table_copy_on{false};
/// count entries from first, for the pages from at (0: none), into t (the table, or its host copy under table_flushed_mu)
static void entries_put(uint64_t* t, uint64_t first, uint64_t count, uint64_t at) {
    for (uint64_t i = 0; i < count; i++) t[first + i] = at ? at + (i << 12) : 0;
}
/// count entries from first, for the pages from at (0: none), into the table now, and into its host copy
static void table_put(uint64_t first, uint64_t count, uint64_t at) {
    if (!table_copy_on.load(std::memory_order_acquire)) return entries_put(guest_pages, first, count, at);
    std::lock_guard lk(table_flushed_mu);   // (the table and its copy written in one order with the flushes and other writers)
    entries_put(guest_pages, first, count, at);
    for (const TableFlushed& f : table_flushed)
        for (const TableRun& r : f.runs)
            if (r.first < first + count && first < r.first + r.count) {
                if (table_copy_on.exchange(false))
                    logf("vk: page table: a write into it crosses a submission's writes the GPU may not have made yet: the cover reads the table itself from now on");
                return;
            }
    entries_put(guest_pages_cpu, first, count, at);
}
thread_local bool table_defer = false;
// (longshot, RX_VK_GP_TABLE) where the table changed: a generation stamped on each 64 KB of entries a write touches (16 entries), and
// the highest of those on each 16 MB (4096 entries). memory_table_cover looks again only at what changed since it last found a
// binding's entries right: an unchanged binding is a few reads, whatever its size
std::atomic<uint32_t> table_generation{1};
std::vector<std::atomic<uint32_t>> table_changed_64k((kPageTableEntries + 15) / 16), table_changed_16m((kPageTableEntries + 4095) / 4096);
// (the marks being stored: a generation is counted before its pieces show it, and a cover that remembered a binding at it
// while a background import was still marking would skip that import's pieces for good (BeanBot's F2 on #4427). Not 0: the
// cover remembers nothing, and looks at all of the binding next time)
std::atomic<uint32_t> table_marking{0};
void table_mark_changed(uint64_t first, uint64_t count) {
    if (!count) return;
    table_marking.fetch_add(1);
    const uint32_t g = table_generation.fetch_add(1) + 1;
    for (uint64_t r = first / 16; r <= (first + count - 1) / 16; r++) table_changed_64k[r].store(g, std::memory_order_relaxed);
    for (uint64_t r = first / 4096; r <= (first + count - 1) / 4096; r++) table_changed_16m[r].store(g, std::memory_order_relaxed);
    table_marking.fetch_sub(1);   // (after the marks: a cover that reads 0 after the generation sees them)
}
void guest_pages_set(uint64_t lo, uint64_t hi, uint64_t address) {
    if (!guest_pages) return;
    // (on by default since 11-08: 14 of 14 starts without the device lost, against ~1 in 7 written at once; one-frame flashes
    // 0-1 bright / 4 dark in two 40 s Kokiri runs, as many as without it, and the same fps. One earlier run with 21 dark ones was
    // the runs' spread, not this)
    // (its windows, as spirv_emit_context.cpp reads them: page_table_census.h)
    page_table_runs(lo, hi, address, [](uint64_t first, uint64_t count, uint64_t at) {
        if (table_defer) {
            table_mark_changed(first, count);
            table_pending.push_back({first, count, at});
            return;
        }
        table_put(first, count, at);
        table_mark_changed(first, count);   // (after the write: a cover that looked before it read an older generation, and looks again)
    });
}
namespace {   // (below: the pools, and a buffer's device address)
Pool* pool_of(uint64_t guest, uint64_t size);
VkDeviceAddress buffer_address(VkBuffer buffer);
}   // namespace
/// (longshot, RX_VK_GP_TABLE: page_table_census.h page_table_cover) A storage buffer bound at gpu, n bytes, that reads device address
/// address: where the table does not give its pages that memory, the entries are written so (in this submission's table writes,
/// as every change of the table). Then a stage that reads global memory through the table alone reads what the storage buffer
/// search read. A binding found right is remembered with the generation it was found at: next time only the 64 KB pieces of
/// its range written since are looked at again, page by page
TableCover memory_table_cover(uint64_t gpu, uint64_t n, uint64_t address) {
    if (!guest_pages) return TableCover::Outside;
    n = std::max<uint64_t>(n, 1);
    struct Seen { uint64_t gpu, n, address; uint32_t generation; TableCover how; };
    static thread_local Seen seen[4096]{};
    Seen& m = seen[((gpu >> 12) ^ (n >> 4) ^ (address >> 12) * 0x9E37u) & 4095];
    // (a virtual pool's pages are looked at every time: their entries are the memory behind them, which changes with that memory's
    // own entries, not theirs)
    const bool known = m.gpu == gpu && m.n == n && m.address == address && m.generation && gpu < (1ull << 40);
    const uint32_t counted = table_generation.load();
    const uint32_t now = table_marking.load() ? 0 : counted;   // (0 while a change is marked: remembered at nothing, as above)
    if (known && (m.how == TableCover::Outside || m.how == TableCover::Copy)) return m.how;   // (as before: it cannot be covered)
    // (the pieces to look at: all of them the first time, else those written since m.generation)
    PageCover c;
    bool looked = false;
    const uint64_t end = gpu + n;
    if (end < gpu) return TableCover::Outside;
    // (the table as the GPU will read it: the submissions' writes not yet seen by the host, then this recording's. The host copy
    // has the submissions' writes already, and is read under table_flushed_mu, as its writers write it and turn it off (BeanBot's
    // F2 on #4427: a background import's direct write raced the read). Taken at the first look, released before pools_mu)
    std::unique_lock lk(table_flushed_mu, std::defer_lock);
    bool ready = false, copy = false;
    static thread_local std::vector<TableRun> runs;
    const auto look = [&](uint64_t lo, uint64_t hi) {
        if (!ready) {
            ready = true;
            lk.lock();
            copy = table_copy_on.load(std::memory_order_relaxed);
            runs.clear();
            if (!copy)
                for (const TableFlushed& f : table_flushed) runs.insert(runs.end(), f.runs.begin(), f.runs.end());
            runs.insert(runs.end(), table_pending.begin(), table_pending.end());
            if (!copy) lk.unlock();   // (the table itself: read as before, the runs copied)
        }
        const PageCover k = page_table_cover(copy ? guest_pages_cpu : guest_pages, runs.data(), runs.size(), lo, hi - lo, address + (lo - gpu));
        c.pages += k.pages, c.wrong += k.wrong, c.conflicts += k.conflicts, c.outside |= k.outside;
        looked = true;
    };
    if (!known) {
        look(gpu, end);
    } else {
        for (uint64_t at = gpu & ~0xFFFFull; at < end && !c.outside;) {   // (by 64 KB, skipping each 16 MB unchanged since)
            const int64_t i = page_table_index(at);
            if (i < 0) {
                c.outside = true;
                break;
            }
            if (table_changed_16m[(uint64_t)i / 4096].load(std::memory_order_relaxed) <= m.generation) {
                at = (at & ~0xFFFFFFull) + (16ull << 20);
                continue;
            }
            if (table_changed_64k[(uint64_t)i / 16].load(std::memory_order_relaxed) > m.generation)
                look(std::max<uint64_t>(at, gpu), std::min<uint64_t>(at + (64ull << 10), end));
            at += 64ull << 10;
        }
    }
    if (lk.owns_lock()) lk.unlock();
    if (c.outside) {
        m = {gpu, n, address, now, TableCover::Outside};
        return TableCover::Outside;
    }
    if (!c.wrong) {
        m = {gpu, n, address, now, TableCover::Held};
        return TableCover::Held;
    }
    {
        std::lock_guard lk(pools_mu);
        // (only a pool's memory or its mirror's: a binding served from a copy in the recording's stream (RX_VK_ASYNC_IMPORT) is
        // memory reused next submission, never an entry)
        const uint64_t guest = gpu < (1ull << 40) ? gpu : host->gpu_guest(gpu);
        const Pool* p = guest ? pool_of(guest, n) : nullptr;
        if (!p || (address != p->address + (guest - p->lo) &&
                   !(p->mirror && address == buffer_address(p->mirror) + (guest - p->lo)))) {
            m = {gpu, n, address, now, TableCover::Copy};
            return TableCover::Copy;
        }
        guest_pages_set(gpu, end, address);
    }
    (void)looked;
    m = {gpu, n, address, now, TableCover::Written};   // (from before the look: whatever was written since, its own write too, is looked at again)
    return c.conflicts ? TableCover::Conflict : TableCover::Written;
}
void memory_table_begin() {
    if (!table_pending.empty()) {   // (left by a recording that never ended: written now)
        table_defer = false;
        for (const TableRun& r : table_pending)
            table_put(r.first, r.count, r.address);
        table_pending.clear();
    }
    table_defer = guest_pages != nullptr;
}
// (at the end of the recording's uploads: the changes, the last one for each page, as transfers into the table; the
// upload command buffer's barriers order them after the work submitted before and before this submission's)
bool memory_table_flush() {
#ifdef TRACY_ENABLE
    HT_SCOPE("memory_table_flush");
#endif
    table_defer = false;
    {   // (the transfers the GPU has made: the host's view of the table has them)
        std::lock_guard lk(table_flushed_mu);
        std::erase_if(table_flushed, [](const TableFlushed& f) { return f.value <= mem_completed; });
    }
    if (table_pending.empty()) return false;
    VkCommandBuffer cmd = upload_command_buffer();
    GprofSpan gp(cmd, "ptable update (guest page table)");
    gp.items = 0;
    std::vector<uint64_t> batch;
    uint64_t batch_first = 0;
    const auto emit = [&] {
        vkCmdUpdateBuffer(cmd, guest_pages_buffer, batch_first * 8, batch.size() * 8, batch.data());
        gp.items++;
        gp.bytes += batch.size() * 8;
        batch.clear();
    };
    const auto append = [&](const TableRun& r, uint64_t first, uint64_t end) {
        if (!batch.empty() && batch_first + batch.size() != first) emit();
        while (first < end) {
            if (batch.empty()) batch_first = first;
            const size_t n = (size_t)std::min<uint64_t>(8192 - batch.size(), end - first);
            const size_t before = batch.size();
            if (before + n > batch.capacity())
                batch.reserve(std::min<size_t>(8192, std::max(before + n, batch.capacity() * 2)));
            batch.resize(before + n);   // zero mappings stay zero
            if (r.address) {
                const uint64_t address = r.address + ((first - r.first) << 12);
                for (size_t i = 0; i < n; ++i) batch[before + i] = address + ((uint64_t)i << 12);
            }
            first += n;
            if (batch.size() == 8192) emit();   // vkCmdUpdateBuffer takes at most 64 KiB
        }
    };
    const bool ordered = std::adjacent_find(table_pending.begin(), table_pending.end(),
        [](const TableRun& a, const TableRun& b) { return a.first + a.count > b.first; }) == table_pending.end();
    if (ordered) {
        for (const TableRun& r : table_pending) append(r, r.first, r.first + r.count);
    } else {
        // Walk range starts in page order. Among overlapping writes the highest original
        // index owns the pages until it ends or another write starts.
        std::vector<size_t> starts;
        starts.reserve(table_pending.size());
        for (size_t i = 0; i < table_pending.size(); ++i) starts.push_back(i);
        std::sort(starts.begin(), starts.end(), [](size_t a, size_t b) {
            return table_pending[a].first < table_pending[b].first;
        });
        std::vector<size_t> active;
        size_t next = 0;
        uint64_t page = 0;
        while (next < starts.size() || !active.empty()) {
            if (active.empty()) page = table_pending[starts[next]].first;
            while (next < starts.size() && table_pending[starts[next]].first == page) {
                active.push_back(starts[next++]);
                std::push_heap(active.begin(), active.end());
            }
            const TableRun& r = table_pending[active.front()];
            const uint64_t end = r.first + r.count;
            if (end <= page) {
                std::pop_heap(active.begin(), active.end());
                active.pop_back();
                continue;
            }
            const uint64_t until = next == starts.size() ? end : std::min(end, table_pending[starts[next]].first);
            append(r, page, until);
            page = until;
        }
    }
    if (!batch.empty()) emit();
    {
        std::lock_guard lk(table_flushed_mu);
        if (table_copy_on.load(std::memory_order_acquire))   // (in order: a page's last run decides, as the GPU's writes)
            for (const TableRun& r : table_pending) entries_put(guest_pages_cpu, r.first, r.count, r.address);
        table_flushed.push_back({mem_rec_value, table_pending});
        if (table_flushed.size() > 64) {   // (more than the replay's recording slots: the GPU's progress not seen, never so far)
            table_flushed.pop_front();
            if (table_copy_on.exchange(false))
                logf("vk: page table: more submissions' writes into it than are ever in flight: the cover reads the table itself from now on");
        }
    }
    table_pending.clear();
    return true;
}

static bool create_page_table_buffer(uint64_t bytes, VkBuffer& buffer, VmaAllocation& allocation, void** mapped) {
    const auto usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    if (dev.policy.cached_page_table && create_buffer_cached(bytes, usage, buffer, allocation, mapped, true, true)) return true;
    return create_buffer(bytes, usage, true, buffer, allocation, mapped, true);
}

uint64_t memory_guest_pages() {
    static std::mutex mu;
    std::lock_guard lk(mu);
    static bool tried = false;
    if (tried) return guest_pages_address;
    tried = true;
    // (the table is for Kokiri's lighting. The menus' blank text was the pointer rule in graphics stages, now compute only)
    VkBuffer b = VK_NULL_HANDLE;
    VmaAllocation a = nullptr;
    void* mapped = nullptr;
    const uint64_t bytes = kPageTableEntries * 8;
    if (!create_page_table_buffer(bytes, b, a, &mapped) || !mapped) {
        logf("vk: no page table of guest memory: pointers in no bound buffer read as 0");
        return 0;
    }
    std::memset(mapped, 0, bytes);
    if (!host_cached(a) && env_on_or("RX_VK_TABLE_HOST_COPY", 1)) guest_pages_cpu = (uint64_t*)std::calloc(kPageTableEntries, 8);
    table_copy_on = guest_pages_cpu != nullptr;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = b;
    guest_pages_address = vkGetBufferDeviceAddress(dev.device, &da);
    guest_pages_buffer = b;
    std::lock_guard pk(pools_mu);
    guest_pages = (uint64_t*)mapped;
    for (auto& kv : imported) guest_pages_set(kv.second.lo, kv.second.hi, kv.second.address);
    logf("vk: page table of guest memory at %#llx (%zu pools, %s)", (unsigned long long)guest_pages_address, imported.size(),
         host_cached(a) ? "host cached" : "not host cached");
    return guest_pages_address;
}

bool memory_init() {
    if (!dev.external_memory_host) {
        logf("vk: no VK_EXT_external_memory_host: the guest memory cannot be imported (needed for now)");
        return false;
    }
    VkPhysicalDeviceExternalMemoryHostPropertiesEXT hp{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTERNAL_MEMORY_HOST_PROPERTIES_EXT};
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    VkPhysicalDeviceVulkan11Properties p11{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_PROPERTIES};
    VkPhysicalDeviceVulkan13Properties p13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_PROPERTIES};
    hp.pNext = &p11;
    p11.pNext = &p13;
    p2.pNext = &hp;
    vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    align = std::max<uint64_t>(hp.minImportedHostPointerAlignment, 4096);
    max_import_size = std::min(p11.maxMemoryAllocationSize, p13.maxBufferSize);
#if defined(__APPLE__)
    SYSTEM_INFO system{};
    GetSystemInfo(&system);
    // (the hardware's page too: under Rosetta MoltenVK and the process say 4 KiB, but the GPU maps 16 KiB pages, and an
    // import edge inside one shares it with guest bytes the import does not own: reports/2026-11-14-rosetta-import.md)
    align = darwin_import::alignment(align, system.dwPageSize, darwin_hardware_page());
    if (!align || max_import_size < align) return false;
    // (MoltenVK: two host imports of the same bytes read stale data in one submission; one memory's several views do not)
    alias_isolation = true;
    logf("vk: guest memory imported in place (alignment %llu%s)%s", (unsigned long long)align,
         system.dwPageSize < align ? ", the hardware's page: this process's pages are smaller (Rosetta)" : "",
         "; one memory per guest byte in each handoff epoch (memory_admit)");
#else
    logf("vk: guest memory imported in place (alignment %llu)%s", (unsigned long long)align,
         alias_isolation ? "; one memory per guest byte in each handoff epoch (memory_admit)" : "");
#endif
    return true;
}

// (longshot) The pools the page table cannot reach (page_table_census.h): refreshed with the pool table, the count at close
namespace {
std::mutex page_census_mu;
PageTableCensus page_census;
} // namespace
void page_table_census_log(const char* when) {
    std::lock_guard lk(page_census_mu);
    logf("%s", page_census.summary(when).c_str());
}

/// Refresh the guest's pool table (no Vulkan work: pools are imported as they are used)
std::atomic<int64_t> memsync_lock_wait_ns{0};
std::atomic<int64_t> memsync_part_ns[3];
void memory_sync() {
#ifdef TRACY_ENABLE
    HT_SCOPE("memory_sync");
#endif
    static std::mutex sync_mu;   // (called from every thread that touches memory)
    const auto w0 = std::chrono::steady_clock::now();
    std::lock_guard<std::mutex> sync_lk(sync_mu);
    struct Waited {   // (diagnostics: only the lock waits, added up; nothing else changes)
        std::chrono::steady_clock::time_point t;
        ~Waited() {}
    } waited{w0};
    memsync_lock_wait_ns += std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - waited.t).count();
    const uint32_t g = host->maps_generation();
    if (g == generation) return;
    generation = g;
    static thread_local std::vector<std::array<uint64_t, 2>> list(8192);
    int n;   // (longshot: a full list left the highest pools out, so it is asked again, twice as long)
    while ((n = host->gpu_pools(reinterpret_cast<uint64_t(*)[2]>(list.data()), (int)list.size())) == (int)list.size())
        list.resize(list.size() * 2);
    std::vector<GuestPool> next;
    next.reserve(n > 0 ? (size_t)n : 0);
    for (int i = 0; i < n; i++) {
        if (!list[i][1]) continue;
        GuestPool p;
        p.lo = list[i][0] & ~(align - 1);
        p.hi = (list[i][0] + list[i][1] + align - 1) & ~(align - 1);
        next.push_back(p);
    }
    std::sort(next.begin(), next.end(), [](const GuestPool& a, const GuestPool& b) { return a.lo != b.lo ? a.lo < b.lo : a.hi < b.hi; });
    GuestPool::link(next);   // (longshot: the lookups' way past a short pool inside a long one)
    {   // (longshot) a line for each pool that came outside the page table's windows, the first 30 of them
        std::lock_guard ck(page_census_mu);
        for (const std::string& line : page_census.refresh(next)) logf("%s", line.c_str());
    }
    const auto w1 = std::chrono::steady_clock::now();
    std::lock_guard lk(pools_mu);
    memsync_lock_wait_ns += std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - w1).count();
    guest_pools.swap(next);
    guest_pools_gen.fetch_add(1, std::memory_order_relaxed);
    last_pool = nullptr;
    std::fill(std::begin(pool_cache), std::end(pool_cache), nullptr);
    static int logged;
    if (logged++ < 8) logf_at(log_debug, "vk: %zu pools mapped", guest_pools.size());
}

// ---- page write generations ----
// Two levels over the guest's 512 GB (2^27 pages of 4 KB): chunks of 64K page generations made when a page of the
// chunk is first stamped, and the newest generation of each 2 MB region (512 pages), which lets a check skip a big
// texture's clean regions without looking at their pages. 0: never written.
// A generation is 64 bits wherever it is kept or compared (the counter, a page's, a region's, a pool's synced_gen, a
// capture's and its entries', a texture's): the counter moves at every stamp, some 23,000 a second in play, and as 32 bits
// it came round in about two days of a session, after which every page read as older than its pool's sync and 0 as
// "never written". At that rate 64 bits last longer than the PC.
namespace {
constexpr uint64_t kPageShift = 12, kChunkPages = 1u << 16, kRegionPages = 512;
constexpr uint64_t kPages = 1ull << 27;
std::vector<std::unique_ptr<uint64_t[]>> gen_chunks(kPages / kChunkPages);
std::vector<uint64_t> region_gen(kPages / kRegionPages);
// (and the generation every page of a region was written at, at least: a large stamp (a storage buffer a dispatch may
// write, hundreds of MB) marks whole regions, not 512 pages each; it took dispatches 8-150 ms)
std::vector<uint64_t> region_full(kPages / kRegionPages);
inline uint64_t load_gen(uint64_t& x) {
    return std::atomic_ref<uint64_t>(x).load(std::memory_order_acquire);
}
inline void store_gen(uint64_t& x, uint64_t v) {
    std::atomic_ref<uint64_t>(x).store(v, std::memory_order_release);
}
inline uint64_t page_gen(uint64_t p) {
    const auto& c = gen_chunks[p / kChunkPages];
    return std::max(c ? load_gen(c[p % kChunkPages]) : uint64_t{0}, load_gen(region_full[p / kRegionPages]));
}
uint64_t gen_now = 1;
uint64_t pages_collected = 0;
// (longshot) memory_collect_written takes every page's write mark, then marks the pages in the captured ranges again
// for the next capture. A submit's capture made on the game's thread in between (capture_scan) found those pages
// unmarked and left them out, and the work it was taken for read an older capture's copy of them: Kokiri Forest's
// ground mist gone for a frame in 16 to 89 of 3,600 frames standing there with the render thread replaying jobs as they
// come (the default), where a third of the captures came in that window; with whole frames (RX_VK_FRAME_GATE=1) the two
// met while an area loaded (26 and 36 of ~650 captures after a teleport to Kokiri Forest, 0 or 1 of ~700 standing
// there). The collection holds collect_mu over the window and the capture's scan takes it: a capture that comes then
// waits for the collection. On an Arc B580, in sessions with four area loads (~110,000 collections each): with whole
// frames the captures waited ~900 times, 0.25 to 0.32 s in all, the longest 1 and 12 ms (at a load); with jobs
// replayed as they come ~34,000 times, ~2.6 s, the longest ~21 ms at each load. Lock order: collect_mu, then
// cap_ranges_mu (capture_ranges_merged) and the host's map lock (collect_written's ranges, gpu_ptr). capture_scan takes
// collect_mu under its capture's order lock (submit_order_mu, sync_order_mu with RX_VK_ASYNC=0, or replay_mu from
// resume_queue), none of which is taken under collect_mu, and takes scanned_mu alone under it. memory_u8_read, memory_publish and
// memory_marked take scanned_mu, then cap_mu, under it (and the host's map lock), and nothing takes collect_mu under either
std::mutex collect_mu;
// (longshot; scanned_mu, a lock of its own: every submit lets its capture's pages go here, and would wait for a collection again
// under collect_mu) The pages each capture's scan took the marks of (capture_scan, still under collect_mu), until the capture is queued
// (memory_capture_submit) or taken (memory_capture_now): with the marks gone and the capture not in `captures` yet, a widening's
// read (memory_u8_read) and a texture's write-back (memory_publish) find them here. They look here, then in `captures`, then at the
// stamps, the way a capture goes: it is queued, or its pages are stamped, before it leaves this list. By the capture's
// number (Capture::begun), not its address: a capture taken goes back to the spares, and the game's thread may make the next
// one with it before the replay's thread lets the first one's pages go
std::mutex scanned_mu;
std::vector<std::pair<uint64_t, std::vector<uint32_t>>> scanned_unqueued;
// (longshot; collect_mu) The ranges the last capture scanned, and whether that was after the last collection. A collection takes
// every mark and each submission begins with a scan: a store's mark found with no scan since the last collection is newer than
// every submission handed over. With one since, so is a mark in the ranges it scanned, but one outside them, in a range captured
// only since, may be from before a drawing already submitted. (Three marks look newer than a drawing that is recorded after them,
// and a read leaves their page: the replay's own guest_cpu_write's, which is a store's, a store's while the drawing's submission
// is stopped at a wait, and one's between that submission's hand-over and its replay, on a page its scan covered)
std::vector<std::pair<uint64_t, uint64_t>> scanned_ranges;
bool scan_since_collect = false;
// (longshot; collect_mu) The stores' marks among those set again as older ones (MkwVkHost.mark_older), by page in address order,
// with the generation they were found in: newer than whatever was recorded before it, since the collection before took every mark
std::vector<std::pair<uint32_t, uint64_t>> older_found;
constexpr uint32_t kOlderMark = 1u << 31;   // (on a page the host's collections give: MkwVkHost.mark_older)
tex_move::Watches move_watches;   // (longshot, RX_VK_TEX_MOVES; collect_mu: told of every page whose mark is taken)
std::vector<std::pair<uint64_t, uint64_t>> moves_copied;   // (collect_mu: where the game's compaction copied to since the last line)
std::vector<uint32_t> moves_marked;   // (collect_mu: the pages memory_moves_take took the marks of, not stamped yet; in address order)
/// (longshot) Capture number `made` queued or taken: its pages no longer in scanned_unqueued
void scanned_queued(uint64_t made) {
    if (!made) return;
    std::lock_guard lk(scanned_mu);
    std::erase_if(scanned_unqueued, [made](const auto& e) { return e.first == made; });
}

void stamp_page(uint64_t p, uint64_t g) {
    if (p >= kPages) return;
    auto& c = gen_chunks[p / kChunkPages];
    if (!c) {
        c.reset(new uint64_t[kChunkPages]);
        std::fill(c.get(), c.get() + kChunkPages, uint64_t{0});
    }
    store_gen(c[p % kChunkPages], g);
    region_gen[p / kRegionPages] = g;
}
} // namespace

namespace {
/// (longshot) Whether addresses asked in ascending order fall in sorted, disjoint [lo, hi) ranges: a cursor that only
/// moves forward, one pass over the ranges for a whole scan, where a binary search for every page cost log2(ranges)
/// compares each (the collections give their pages in address order: host/rx_backend.c's collect_in walks sorted, merged
/// ranges, hos_gpu_guest_ranges' for memory_collect_written, and capture_make's own `mirrored` list for the pages of a
/// Capture, which capture_make's staging and take_capture walk). An address below the last one asked searches again: any
/// order, the same answer
struct RangeWalk {
    const std::vector<std::pair<uint64_t, uint64_t>>& r;
    size_t next = 0;   // (the first range that starts past the last address asked)
    uint64_t last = 0;
    bool in(uint64_t a) {
        if (a < last) next = (size_t)(std::upper_bound(r.begin(), r.end(), std::make_pair(a, ~uint64_t(0))) - r.begin());
        else
            while (next < r.size() && r[next].first <= a) next++;
        last = a;
        return next && a < r[next - 1].second;
    }
};
void cap_view_bump();   // (defined with cap_view_gen below)
}
const std::vector<std::pair<uint64_t, uint64_t>>& capture_ranges_merged();
void shadow_written(const uint32_t* pages, int64_t n);   // (the write-back's diff, below: pages the captures took)
void shadow_written_collected(const uint32_t* pages, int64_t n);   // (the write-back's diff, below: pages the collection found)
void memory_collect_written() {
    uint32_t* pages = nullptr;
    int64_t n = 0;
    uint32_t ec_gen = 0;
    static thread_local std::vector<uint32_t> stamped;   // (the pages no capture takes: the write-back diff's shadows are told)
    stamped.clear();
    {   // (from taking the marks to marking the captured pages again: no capture scans in between, collect_mu)
        std::lock_guard lk(collect_mu);
        ec_gen = early_check_collect_begin();   // (RX_VK_LOG_EARLY_CHECK: the CPU's writes, from here on)
        n = host->collect_written(&pages);
        static std::vector<std::pair<uint32_t, uint64_t>> found_before;
        if (n >= 0) found_before.swap(older_found), older_found.clear();   // (-1: no mark was taken)
        if (n > 0) {
            const uint64_t g = ++gen_now;
            // (the captured ranges once a call: a lock, a pool-list refresh and three searches for every dirty page
            // cost the replay thousands of lock cycles a submit, the cost that retired gpu_pages' lock below)
            const auto& ranges = capture_ranges_merged();
            const bool as_scanned = !scan_since_collect || ranges == scanned_ranges;   // (no store's mark can be older)
            RangeWalk in_capture{ranges}, in_scan{scanned_ranges};
            auto was = found_before.begin();   // (in address order, as the pages are)
            for (int64_t i = 0; i < n; i++) {
                const bool older = pages[i] & kOlderMark;
                pages[i] &= ~kOlderMark;
                const uint64_t guest = (uint64_t)pages[i] << kPageShift;
                // (written after its submit's capture: the next capture takes it, as it is then. One that may be older, the
                // replay's own or in a range that capture did not scan, says so: a texture recorded there from here on is read back
                // over it. So is one over a store made since its submission was handed over, which is not told from one before it)
                if (in_capture.in(guest)) {
                    uint64_t avail = 0;
                    const uint8_t* q = host->gpu_ptr(guest, &avail);
                    if (q && (older || (!as_scanned && !in_scan.in(guest)))) {
                        host->mark_older(q);
                        while (was != found_before.end() && was->first < pages[i]) ++was;
                        if (!older) older_found.push_back({pages[i], g});
                        else if (was != found_before.end() && was->first == pages[i]) older_found.push_back(*was);
                    } else if (q) host->mark_written(q, 4096);
                    else stamped.push_back(pages[i]);   // (not marked: no capture will take it)
                    continue;
                }
                stamp_page(pages[i], g);
                stamped.push_back(pages[i]);
            }
        }
        move_watches.taken(pages, n);   // (after the walk, which takes kOlderMark off the pages)
        if (n >= 0) scan_since_collect = false;   // (-1: no mark was taken)
    }
    if (ec_gen) early_check_cpu_pages(pages, n, true, ec_gen);   // (outside collect_mu: it takes ec_mu)
    if (n > 0) {
        pages_collected += (uint64_t)n;
        cap_view_bump();
        // (longshot) the pages the CPU wrote that no capture takes: unknown to the write-back diff's shadows before this
        // recording's write-back. With RX_VK_CAPTURE=0 this is the only report of the game's writes (capture_make returns
        // first). Not the ones left to the next capture: take_capture reports those when the replay comes to it. Told here,
        // this recording's write-back filled them from guest memory, the game's newer words with it, and put the mirror's
        // older ones over them (issue 2992; gpu/vk/tests/writeback/pending_capture.cpp)
        shadow_written_collected(stamped.data(), (int64_t)stamped.size());
    }
    if (pages) host->free_pages(pages);
    memory_moves_stamp();   // (longshot, RX_VK_TEX_MOVES: the marks the game's thread took)
}
uint64_t memory_generation() {
    return gen_now;
}
/// (longshot, RX_VK_TEX_MOVES: tex_move.h Watches) The game's thread, just before the game copies a texture's storage
void memory_move_copying(uint64_t from, uint64_t to, uint64_t size) {
    std::lock_guard lk(collect_mu);
    move_watches.copying(from, size);
    if (moves_copied.size() >= tex_move::Watches::kMost) moves_copied.erase(moves_copied.begin());
    moves_copied.push_back({to, to + size});
}
/// ... the places the line is about, for its capture (memory_capture_moves): where the round copied to, and every place watched
void memory_moves_places(std::vector<tex_move::Range>& out) {
    std::lock_guard lk(collect_mu);
    out.assign(moves_copied.begin(), moves_copied.end());
    move_watches.places(out);
}
/// ... once every copy of the round is done, after the capture made for the line: the marks of the pages it copied to that no
/// capture takes (the captures leave out memory no texture was uploaded from lately, and one that keeps its image is not). They
/// are stamped by whichever comes first in the replay, the line or the collection of a submission before it, which would have found
/// them itself: a texture beside a copy, written before that submission, shares its page
void memory_moves_take() {
    std::lock_guard lk(collect_mu);
    if (moves_copied.empty() || !host->collect_written_in) return;
    std::sort(moves_copied.begin(), moves_copied.end());
    uint32_t* pages = nullptr;
    int64_t n = host->collect_written_in(reinterpret_cast<const uint64_t(*)[2]>(moves_copied.data()), (int)moves_copied.size(), &pages);
    moves_copied.clear();
    // (two copies may share a page: once, by page, as the game's store when one of its marks is)
    std::sort(pages, pages + std::max<int64_t>(n, 0), [](uint32_t a, uint32_t b) { return std::rotl(a, 1) < std::rotl(b, 1); });
    n = std::unique(pages, pages + std::max<int64_t>(n, 0), [](uint32_t a, uint32_t b) { return !((a ^ b) & ~kOlderMark); }) - pages;
    RangeWalk in_capture{capture_ranges_merged()};
    const ptrdiff_t had = (ptrdiff_t)moves_marked.size();   // (a line before this one, whose turn has not come)
    for (int64_t i = 0; i < n; i++) {
        const bool older = pages[i] & kOlderMark;
        pages[i] &= ~kOlderMark;
        const uint64_t guest = (uint64_t)pages[i] << kPageShift;
        uint64_t avail = 0;
        // (written since the line's capture: the next one takes it, as in memory_collect_written, which also tells which are older)
        const uint8_t* const q = in_capture.in(guest) ? host->gpu_ptr(guest, &avail) : nullptr;
        if (q && older) host->mark_older(q);
        else if (q) host->mark_written(q, 4096);
        else moves_marked.push_back(pages[i]);
    }
    move_watches.taken(pages, n);   // (after the walk, which takes kOlderMark off the pages)
    if (had) std::inplace_merge(moves_marked.begin(), moves_marked.begin() + had, moves_marked.end());
    if (pages) host->free_pages(pages);
}
/// The replay: the line's turn, and after every collection of the marks
void memory_moves_stamp() {
    static thread_local std::vector<uint32_t> pages;
    pages.clear();
    {
        std::lock_guard lk(collect_mu);
        pages.swap(moves_marked);
    }
    if (pages.empty()) return;
    const uint64_t g = ++gen_now;
    for (const uint32_t p : pages) stamp_page(p, g);
    pages_collected += pages.size();
    cap_view_bump();
    shadow_written_collected(pages.data(), (int64_t)pages.size());
}
/// ... as it gives the texture its new address
uint64_t memory_move_open(uint64_t from, uint64_t to, uint64_t size) {
    std::lock_guard lk(collect_mu);
    return move_watches.open(from, to, size);
}
/// The move's turn in the replay
tex_move::Watches::Written memory_move_close(uint64_t watch) {
    std::lock_guard lk(collect_mu);
    return move_watches.close(watch, [](uint64_t p) { return !host->page_written || host->page_written(p) != 0; });
}

// ---- RX_VK_MEM_CHECK=1 (mem_check.h): the memory sync's rules counted, off by default ----
// The check is told what happens at the places below where a rule could break: a capture made and taken, the written
// pages collected, a GPU write noted, a mirror sync's page. Each of those calls sits behind mem_check_on(), a flag read
// from the environment once: unset, a hook costs that one test and changes nothing.
namespace {
bool mem_check_on() {
    static const bool on = env_on("RX_VK_MEM_CHECK");
    return on;
}
mem_check::Check& mem_checker() {
    static mem_check::Check check([](const char* line) { logf("%s", line); });
    return check;
}
bool mem_check_recording_open();   // (below, beside mirror_upload: a submission is being recorded)
// (a capture and its take are paired by their place in a queue alone. The check gives each capture a number: the
// submitting thread's last one is kept here, the submission's job carries it to the replay's thread, and the replay
// says before the job's take which capture it expects)
thread_local uint64_t mem_check_made_seq = 0;
thread_local uint64_t mem_check_expected_seq = 0;
thread_local bool mem_check_expected_known = false;
// (what the GPU write about to be noted is: memory_check_writer, said by the call site just before memory_stamp_gpu)
thread_local int mem_check_writer_kind = 0;
thread_local uint64_t mem_check_writer_key = 0;
void mem_check_gpu_wrote(uint64_t guest, uint64_t size) {
    mem_checker().gpu_wrote(guest >> kPageShift, (guest + size - 1) >> kPageShift, mem_rec_value, (uint8_t)mem_check_writer_kind,
                            mem_check_writer_key, page_gen(guest >> kPageShift));   // (the stamp memory_stamp just gave them)
    mem_check_writer_kind = 0, mem_check_writer_key = 0;
}
void mem_check_probes_resolve();   // (below, with mirror_sync: the candidates' read-backs the GPU is done with, judged)
void mem_check_gpu_only(uint64_t guest, uint64_t size) {
    mem_checker().gpu_only(guest >> kPageShift, (guest + size - 1) >> kPageShift);
}
} // namespace
/// (RX_VK_MEM_CHECK) The number of the capture this thread's last memory_capture_submit queued (0: it made none, or the
/// check is off), for the submission's job to carry
uint64_t memory_check_capture_seq() {
    return mem_check_on() ? mem_check_made_seq : 0;
}
/// (RX_VK_MEM_CHECK) The replay, before a submission's take on this thread: the capture its submit made (0: none)
void memory_check_expect_capture(uint64_t seq) {
    if (!mem_check_on()) return;
    mem_check_expected_seq = seq, mem_check_expected_known = true;
}
/// (RX_VK_MEM_CHECK) What the GPU write the caller notes next is (mem_check::Writer) and by which program (its key), for
/// the log of a page lost at a sync. Off: nothing
void memory_check_writer(int kind, uint64_t key) {
    if (!mem_check_on()) return;
    mem_check_writer_kind = kind, mem_check_writer_key = key;
}
/// (RX_VK_MEM_CHECK) A submission's memory work is done (its take and its collection): the collection is checked
/// against the recording, the generation counter's speed noted, and every 600 submits the summary line logged
void memory_check_submit(uint64_t value) {
    if (!mem_check_on()) return;
    {
        std::lock_guard lk(pools_mu);
        mem_check_probes_resolve();
    }
    mem_checker().collect(mem_check_recording_open(), value);
    mem_checker().submit(gen_now, std::chrono::duration_cast<std::chrono::nanoseconds>(
                                      std::chrono::steady_clock::now().time_since_epoch()).count());
}
bool memory_written_since(uint64_t guest, uint64_t size, uint64_t gen) {
    if (!size) return false;
    const uint64_t p0 = guest >> kPageShift, p1 = std::min((guest + size - 1) >> kPageShift, kPages - 1);
    for (uint64_t r = p0 / kRegionPages; r <= p1 / kRegionPages; r++) {
        if (region_gen[r] <= gen) continue;
        if (load_gen(region_full[r]) > gen) return true;
        const uint64_t a = std::max(p0, r * kRegionPages), b = std::min(p1, r * kRegionPages + kRegionPages - 1);
        for (uint64_t p = a; p <= b; p++)
            if (page_gen(p) > gen) return true;
    }
    return false;
}
void memory_written_runs(uint64_t guest, uint64_t size, uint64_t gen, std::vector<std::pair<uint64_t, uint64_t>>& out) {
    if (!size) return;
    const uint64_t p0 = guest >> kPageShift, p1 = std::min((guest + size - 1) >> kPageShift, kPages - 1);
    for (uint64_t r = p0 / kRegionPages; r <= p1 / kRegionPages; r++) {
        if (region_gen[r] <= gen) continue;
        const uint64_t a = std::max(p0, r * kRegionPages), b = std::min(p1, r * kRegionPages + kRegionPages - 1);
        for (uint64_t p = a; p <= b; p++) {
            if (page_gen(p) <= gen) continue;
            const uint64_t lo = std::max(p << kPageShift, guest) - guest;
            const uint64_t hi = std::min((p + 1) << kPageShift, guest + size) - guest;
            if (!out.empty() && out.back().second == lo) out.back().second = hi;
            else out.push_back({lo, hi});
        }
    }
}
void memory_drop_shadow(uint64_t guest, uint64_t size);
// (a GPU write: RX_VK_GPU_PAGES=1 notes the pages, and the mirror syncs that copy the CPU's version of one over the
// mirror are counted (the GPU's bytes in that page replaced by what guest memory or a capture held: a page the CPU
// and the GPU both write). ~1M a race, no effect seen; off by default: its lock on every dirty page cost the replay)
std::mutex gpu_pages_mu;
std::unordered_map<uint32_t, uint64_t> gpu_pages;   // page -> the generation of the GPU's last write
int64_t st_sync_gpu_pages, st_sync_gpu_live;
bool gpu_pages_on() {
    static const bool v = env_on("RX_VK_GPU_PAGES");
    return v;
}
// (longshot, ub_snapshot's guard) The GPU writes this thread's recordings have noted that guest memory may not have
// yet: memory_stamp_gpu's (storage buffers a draw or a dispatch writes, buffer copies and fills, texture-to-buffer copies)
// and memory_note_gpu_write's (bare and wide storage ranges). A uniform range among them is bound in place, where the GPU
// reads it after that write in the queue's order, and not copied from guest memory and the captures, which do not have
// the GPU's bytes (uniform_range). The submission being recorded keeps its own in all its parts: split_part runs
// memory_begin_submission at every part, and a part's GPU work has not necessarily run when the next part is recorded; a
// burst's next submit goes on in the same recording. At a submission's start (memory_gpu_writes_begin: run_submit's new
// recording, the present's, bench_replay's) the last one's take its timeline value, and each is let go once the GPU has
// done its submission (mem_completed, as of the part being recorded): its bytes are in guest memory by then, copied back
// from the mirrors at each part's end or written there in place. Not covered: a range memory_note_gpu_write noted where
// the GPU writes past what is copied back (its pool keeps its mirror: gpu_only), once its submission is done. Kept for good,
// such a range would bind in place memory the game fills again itself, the rewritten uniforms the snapshot is for. Noted
// only with the snapshot on (uniform_snapshot_on: nothing else asks)
struct GpuWrite { uint64_t lo, hi, value; };   // ([lo, hi) in guest memory; its submission's timeline value: UINT64_MAX while it is the one recorded)
thread_local std::vector<GpuWrite> gpu_writes;   // (by lo, apart: merged where they meet, under the later submission's value)
thread_local uint64_t gpu_writes_lo = UINT64_MAX, gpu_writes_hi = 0;   // (all of them within: most uniforms are elsewhere)
thread_local uint64_t gpu_writes_value = 0;   // (the timeline value the notes of the submission being recorded saw)
void memory_gpu_writes_begin() {
    uint64_t lo = UINT64_MAX, hi = 0;
    size_t kept = 0;
    for (GpuWrite w : gpu_writes) {
        if (w.value == UINT64_MAX) w.value = gpu_writes_value;   // (the last submission's own)
        if (w.value <= mem_completed) continue;                  // (done on the GPU: guest memory has the bytes)
        lo = std::min(lo, w.lo), hi = std::max(hi, w.hi);
        gpu_writes[kept++] = w;
    }
    gpu_writes.resize(kept);
    gpu_writes_lo = lo, gpu_writes_hi = hi, gpu_writes_value = 0;
}
void memory_gpu_writes_note(uint64_t guest, uint64_t size) {
    static const bool on = uniform_snapshot_on();
    if (!on || !guest || !size) return;
    uint64_t lo = guest, hi = guest + size;
    gpu_writes_lo = std::min(gpu_writes_lo, lo), gpu_writes_hi = std::max(gpu_writes_hi, hi);
    gpu_writes_value = std::max(gpu_writes_value, mem_rec_value);
    // (the first that reaches lo, and those after it that begin by hi: one range with it, the submission being recorded's)
    const auto it = std::lower_bound(gpu_writes.begin(), gpu_writes.end(), lo, [](const GpuWrite& w, uint64_t at) { return w.hi < at; });
    auto end = it;
    for (; end != gpu_writes.end() && end->lo <= hi; ++end) lo = std::min(lo, end->lo), hi = std::max(hi, end->hi);
    if (it == end) {
        gpu_writes.insert(it, {lo, hi, UINT64_MAX});
    } else {
        *it = {lo, hi, UINT64_MAX};
        gpu_writes.erase(it + 1, end);
    }
}
/// 0: no GPU write guest memory may not have; 1: one in the submission being recorded; 2: one in an earlier submission the
/// GPU has not done yet
int memory_gpu_written(uint64_t guest, uint64_t size) {
    if (!guest || !size || guest >= gpu_writes_hi || guest + size <= gpu_writes_lo) return 0;
    int got = 0;   // (the first that ends past guest, and those after it that begin before the range's end)
    for (auto it = std::upper_bound(gpu_writes.begin(), gpu_writes.end(), guest, [](uint64_t at, const GpuWrite& w) { return at < w.hi; });
         it != gpu_writes.end() && it->lo < guest + size; ++it) {
        if (it->value == UINT64_MAX) return 1;
        if (it->value > mem_completed) got = 2;
    }
    return got;
}
bool memory_gpu_writes_any() { return !gpu_writes.empty(); }
// (longshot, a card without 8-bit index buffers: vk_draw.cpp's u8_gpu_written) The GPU writes guest memory may not have yet,
// for the widening of 8-bit indices, which reads them and the indirect records as submitted. Noted where ub_snapshot's guard
// notes them (memory_stamp_gpu, memory_note_gpu_write) and at the replay's own GPU-timeline writes (vk_replay.cpp
// u8_writes_note_gpu: an event's signal, the uniform updates), for every recording thread at once: with Threaded rendering off each submitting thread
// replays its own submissions in turn, so a draw recorded on one reads what a copy recorded on another writes (BeanBot's L1
// on #3614: ub_snapshot's guard keeps a thread's own). Each keeps the timeline value of the recording that noted it
// (mem_rec_value) and goes once the GPU has done it (mem_completed): its bytes are in guest memory by then, copied back from
// the mirrors at each part's end or written there in place. Mirror-only writes are tracked separately by Pool::u8_hide.
bool memory_u8_hidden(uint64_t guest, uint64_t size) {
    std::lock_guard lk(pools_mu);
    for (auto it = imported.upper_bound(guest + size - 1); it != imported.begin();) {
        const Pool& p = (--it)->second;
        if (p.u8_overlap(guest, guest + size)) return true;
        if (import_reach::beyond(live_reach, p.lo, guest)) break;
    }
    return false;
}
struct U8Write { uint64_t lo, hi, value; };   // ([lo, hi) in guest memory, the timeline value of the recording that noted it)
std::mutex u8_writes_mu;
std::vector<U8Write> u8_writes;   // (by lo, apart: merged where they meet, under the later value)
std::atomic<size_t> u8_writes_n{0};
uint64_t u8_writes_done = 0;   // (the GPU's progress the notes were last let go at: a note lets go again only past it)
void tail_rebind();   // (below: memory_tail_begin)
void memory_u8_writes_note(uint64_t guest, uint64_t size) {
    if ((dev.index_uint8 && !memory_tail_copies()) || !guest || !size || guest > UINT64_MAX - size) return;
    tail_rebind();   // (a copy the tail made of this range before the write is not bound again after it)
    uint64_t lo = guest, hi = guest + size, value = mem_rec_value;
    std::lock_guard lk(u8_writes_mu);
    if (const uint64_t done = mem_completed; done != u8_writes_done) {   // (the GPU's done ones let go first: in guest memory)
        size_t kept = 0;
        for (const U8Write& w : u8_writes)
            if (w.value > done) u8_writes[kept++] = w;
        u8_writes.resize(kept);
        u8_writes_done = done;
    }
    // (the first that reaches lo, and those after it that begin by hi: one range with it)
    const auto it = std::lower_bound(u8_writes.begin(), u8_writes.end(), lo, [](const U8Write& w, uint64_t at) { return w.hi < at; });
    auto end = it;
    for (; end != u8_writes.end() && end->lo <= hi; ++end)
        lo = std::min(lo, end->lo), hi = std::max(hi, end->hi), value = std::max(value, end->value);
    if (it == end) {
        u8_writes.insert(it, {lo, hi, value});
    } else {
        *it = {lo, hi, value};
        u8_writes.erase(it + 1, end);
    }
    u8_writes_n.store(u8_writes.size(), std::memory_order_release);
}
/// Whether the GPU writes any of [guest, guest + size) in work it has not done (memory_u8_writes_note), on any recording thread
bool memory_u8_written(uint64_t guest, uint64_t size) {
    if (!size) return false;
    if (size > UINT64_MAX - guest || memory_u8_hidden(guest, size)) return true;
    if (!u8_writes_n.load(std::memory_order_acquire)) return false;
    std::lock_guard lk(u8_writes_mu);
    const uint64_t done = mem_completed;
    for (auto it = std::upper_bound(u8_writes.begin(), u8_writes.end(), guest, [](uint64_t at, const U8Write& w) { return at < w.hi; });
         it != u8_writes.end() && it->lo < guest + size; ++it)
        if (it->value > done) return true;
    return false;
}
void memory_stamp_gpu(uint64_t guest, uint64_t size) {
    if (!size) return;
    memory_gpu_writes_note(guest, size);
    memory_u8_writes_note(guest, size);
    memory_stamp(guest, size);
    if (mem_check_on()) mem_check_gpu_wrote(guest, size);   // (RX_VK_MEM_CHECK: the page's newest GPU write)
    if (!gpu_pages_on()) return;
    std::lock_guard lk(gpu_pages_mu);
    const uint64_t p0 = guest >> kPageShift, p1 = (guest + size - 1) >> kPageShift;
    if (p1 - p0 > 4096) return;   // (big copies: not tracked)
    for (uint64_t p = p0; p <= p1; p++) gpu_pages[(uint32_t)p] = gen_now;
    if (gpu_pages.size() > 2000000) gpu_pages.clear();
}
bool gpu_page(uint64_t page) {
    if (!gpu_pages_on()) return false;
    std::lock_guard lk(gpu_pages_mu);
    return gpu_pages.count((uint32_t)page) != 0;
}

// (RX_VK_PROTECT_BARE=1, an experiment for the one-frame foliage flicker and the floating trees) The ranges a shader writes
// through a table pointer (vk_draw.cpp: a bare entry, only its first 64 bytes marked written) are GPU-written pages the
// mirror syncs know nothing of: a CPU write anywhere on such a page copied the CPU's whole page over the GPU's records
// (NX2navi found the same: "trees drawn from records lost that way stretched into columns reaching the sky", and culled
// foliage drew garbage for a frame). Pages noted here keep the GPU's version when the CPU also wrote them since the
// pool's last sync. Nothing is copied back to guest memory (that overwrote the CPU's own data beside them once).
std::mutex prot_mu;
std::unordered_map<uint32_t, uint64_t> prot_pages;   // page -> gen_now when a shader last wrote through it
std::atomic<int64_t> st_prot_kept{0};
bool protect_bare_on() {
    static const bool v = getenv("RX_VK_PROTECT_BARE") && getenv("RX_VK_PROTECT_BARE")[0] == '1';
    return v;
}
bool prot_page_since(uint64_t page, uint64_t synced) {
    std::lock_guard lk(prot_mu);
    const auto it = prot_pages.find((uint32_t)page);
    return it != prot_pages.end() && it->second >= synced;
}
void memory_protect_gpu(uint64_t guest, uint64_t size) {
    if (!size || !protect_bare_on()) return;
    const uint64_t p0 = guest >> kPageShift, p1 = (guest + size - 1) >> kPageShift;
    if (p1 - p0 > 16384) return;   // (64 MB at most: a guess past that is not the GPU's records)
    std::lock_guard lk(prot_mu);
    for (uint64_t p = p0; p <= p1; p++) prot_pages[(uint32_t)p] = gen_now;
    if (prot_pages.size() > 4000000) prot_pages.clear();
}

void memory_stamp(uint64_t guest, uint64_t size) {
    if (!size) return;
    {   // (RX_VK_LOG_STAMP=<lo>:<hi> (hex guest addresses): the stamps there, 300 lines, with their callers)
        static const std::pair<uint64_t, uint64_t> range = [] {
            unsigned long long a = 0, b = 0;
            if (const char* e = getenv("RX_VK_LOG_STAMP")) sscanf(e, "%llx:%llx", &a, &b);
            return std::pair<uint64_t, uint64_t>{a, b};
        }();
        static int logged;
        if (range.second && guest < range.second && guest + size > range.first && logged++ < 300)
            logf("vk: stamp %#llx +%#llx (gen %llu) from %p", (unsigned long long)guest, (unsigned long long)size, (unsigned long long)(gen_now + 1),
                 __builtin_return_address(0));
    }
    memory_drop_shadow(guest, size);   // (a write the capture did not take: guest memory is newer than its copy)
    const uint64_t g = ++gen_now;
    const uint64_t p0 = guest >> kPageShift, p1 = std::min((guest + size - 1) >> kPageShift, kPages - 1);
    for (uint64_t p = p0; p <= p1;) {
        if (p % kRegionPages == 0 && p + kRegionPages - 1 <= p1) {   // (a whole region)
            store_gen(region_full[p / kRegionPages], g);
            region_gen[p / kRegionPages] = g;
            p += kRegionPages;
            continue;
        }
        stamp_page(p++, g);
    }
    cap_view_bump();   // (a replay read's cached page is this generation's answer, not the one from before the write)
}
uint64_t memory_pages_collected() {
    return pages_collected;
}

// ---- submit-time capture ----
// MKW writes some of a frame's data in place right after its submit (the console's GPU has read it by then). The
// replay records a submit later, and the mirrors were filled from guest memory as it was then: a frame's terrain
// tiles read the next one's constants and flashed as walls. The pages are now copied as they are at the submit.
bool submit_refused_lately();   // (below, by the import valves: a submit refused for want of memory lately)
namespace {
struct Capture {
    std::vector<uint32_t> pages;     // (written since the last submit)
    std::vector<uint32_t> copied;    // (those copied, in order)
    std::vector<uint32_t> slots;     // (and where each is in the buffer: 4 KB a slot, the page's index in pages)
    // (copied by the submitting thread straight into the buffer the GPU copies the mirrors' pages from, in cached host
    // memory: the replay's own copy of them into one was ~0.6 ms a submit once the game's small pools were captured)
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation alloc = nullptr;
    void* map = nullptr;
    uint64_t bsize = 0;
    size_t nbytes = 0;
    std::vector<uint32_t> late;      // (indices into pages: copied again by the replay once late_value is done)
    std::vector<uint64_t> late_pv;   // (each late page's own write-back, beside late: RX_VK_LATE_DEFER, late_defer_split)
    uint64_t late_value = 0;
    uint64_t late_done = 0;          // (the GPU's progress when it was made: the late pages' fix)
    uint64_t late_reached = 0;       // (RX_VK_LATE_BY_PART: the recordings' timeline then, read before the copy; 0: off, or not known)
    uint64_t replay_seq = 0;         // (u8_replay_write_seq then, read before the copy: the replay's writes it has)
    // (longshot) "shadow staging": the texture pages of this capture, copied from guest memory into ordinary cached RAM too, for
    // take_capture's texture shadow to read instead of the buffer above (often write-combined here: CPU reads ~0.3 GB/s).
    // sidx[i] = the staging slot of pages[i] (4 KB a slot), or -1: that page is read from the buffer. Empty sidx: no staging.
    std::unique_ptr<uint8_t[]> stage;
    size_t stage_bytes = 0;
    std::vector<int32_t> sidx;
    bool buf_cached = false;   // (its capture buffer's memory is HOST_CACHED: for the staging log line)
    uint64_t check_seq = 0;    // (RX_VK_MEM_CHECK: its number, for the take to match with the submit that made it; 0: off)
    uint64_t begun = 0;        // (longshot: captures_begun's count at its start, its key in scanned_unqueued)
    // (indices into pages, a part of late: the pages found late only at the take, capture_late_at_replay. Their copy keeps
    // the CPU's words as they were at the submit and takes the GPU's from the write-backs since: late_fix_build)
    std::vector<uint32_t> late_new;
};
// (the staging blocks, kept for the next capture: a fresh 20 MB block is ~5000 page faults on the game's thread)
std::mutex stage_mu;   // (a leaf lock)
std::vector<std::pair<std::unique_ptr<uint8_t[]>, size_t>> stage_free;
size_t stage_free_bytes = 0;
bool stage_get(Capture& c, size_t need) {   // (a block of at least need bytes into c: a kept one, else a new one)
    {
        std::lock_guard lk(stage_mu);
        size_t best = stage_free.size();
        for (size_t i = 0; i < stage_free.size(); i++)
            if (stage_free[i].second >= need && (best == stage_free.size() || stage_free[i].second < stage_free[best].second)) best = i;
        if (best < stage_free.size()) {
            c.stage = std::move(stage_free[best].first), c.stage_bytes = stage_free[best].second;
            stage_free_bytes -= c.stage_bytes;
            stage_free.erase(stage_free.begin() + best);
            return true;
        }
    }
    const size_t sz = (need + (1u << 20) - 1) & ~size_t((1u << 20) - 1);   // (rounded to 1 MB: blocks of near sizes fit each other)
    {
        const NewNothrow nothrow;   // (a refusal: no staging block, as before the new_handler, not its wait and stop)
        c.stage.reset(new (std::nothrow) uint8_t[sz]);
    }
    c.stage_bytes = c.stage ? sz : 0;
    return c.stage != nullptr;
}
void stage_put(Capture& c) {   // (the block back to the kept ones, at most four and 96 MB; else freed)
    c.sidx.clear();
    if (!c.stage) return;
    std::lock_guard lk(stage_mu);
    static const bool low_spec = env_on("RX_VK_LOW_SPEC");   // (RAM the tight resource there: no block kept)
    if (!low_spec && stage_free.size() < 4 && stage_free_bytes + c.stage_bytes <= (96ull << 20)) {
        stage_free_bytes += c.stage_bytes;
        stage_free.emplace_back(std::move(c.stage), c.stage_bytes);
    }
    c.stage.reset(), c.stage_bytes = 0;
}
std::mutex cap_mu;
std::deque<std::unique_ptr<Capture>> captures;
std::vector<std::unique_ptr<Capture>> spare;   // (taken ones, their buffers kept)
// ---- the captures' pages, for the mirror syncs ----
// A capture takes the pages written since the last submit; a pool its submission does not bind is synced at a later
// one, whose capture does not have those pages: copied from guest memory as it was at that replay, by when MKW had
// rewritten them for a later frame (it writes several submits ahead of the replay), a frame's objects drew with
// another one's transforms and instance data (the one-frame flashes). Each page a capture took is in a table by page:
// the capture (the generation its take stamped the pages with) and the page's slot in that capture's buffer. The
// entry holds while the page's generation is still that one (a later capture re-takes the page, a write the captures
// did not take (memory_stamp) makes guest memory newer) and the capture's buffer is kept (the last kKeep captures, and
// until the work that copies from it is done); a sync copies a dirty page from there, else from guest memory.
// (A flat table and generations: the hash maps' node allocations took ~0.7 ms a submit, the replay's.)
struct CapEntry { uint64_t gen; uint32_t slot; };   // (16 bytes a page of a captured chunk: 8 before the generation was 64 bits)
constexpr uint64_t kCapChunkPages = 1u << 16;   // (a chunk of the table: 256 MB of guest memory, made when first used)
std::vector<std::unique_ptr<CapEntry[]>> cap_table;
uint64_t cap_table_chunks = 0;   // (the chunks made, for the budget line: mem_account.h. Written where cap_table is)
inline CapEntry cap_entry(uint64_t page) {
    const uint64_t c = page / kCapChunkPages;
    if (c >= cap_table.size() || !cap_table[c]) return {0, 0};
    return cap_table[c][page % kCapChunkPages];
}
inline void cap_entry_set(uint64_t page, CapEntry e) {
    const uint64_t c = page / kCapChunkPages;
    if (c >= cap_table.size()) cap_table.resize(c + 1);
    if (!cap_table[c]) {
        cap_table[c].reset(new CapEntry[kCapChunkPages]);
        std::memset(cap_table[c].get(), 0, kCapChunkPages * sizeof(CapEntry));
        cap_table_chunks++;
    }
    cap_table[c][page % kCapChunkPages] = e;
}
// (each kept capture's copy on the GPU, by its generation)
// (late_done, late_reached, replay_seq: the capture's, the GPU's progress and the replay's writes when it was copied: what its
// copy has, for u8_baseline_holds_writebacks)
struct CapBuf {
    uint64_t value; VkBuffer buffer; VmaAllocation alloc; uint64_t size; void* map; uint64_t last_use = 0; U8Replay replay{};
    uint64_t late_done = 0, late_reached = 0, replay_seq = 0;
};
std::map<uint64_t, CapBuf> cap_bufs;
uint64_t cap_bytes = 0;
constexpr size_t kKeep = 24;
constexpr uint64_t kCapBytesMax = 768ull << 20;   // (and no more than this in them: loads capture hundreds of MB)
// (retired buffers, for the next captures: making and freeing a 5 MB buffer every submit cost the replay too)
struct FreeBuf { VkBuffer buffer; VmaAllocation alloc; void* map; uint64_t size; uint64_t ring = UINT64_MAX; };
std::vector<FreeBuf> cap_free;
uint64_t cur_cap_value = 0;   // (the submission being recorded: what its syncs' copies wait for)
uint64_t cur_cap_gen = 0;     // (its capture's generation)
std::atomic<bool> cap_shutting_down{false};     // (set under cap_free_mu when the process starts to exit: after it no worker touches cap_free)
std::mutex cap_free_mu;   // (the submitting threads take buffers from cap_free, the replay gives them back)
// The worker owns its reservation until it has published or discarded its buffer.
int cap_prewarm_busy = 0;   // (cap_free_mu, also the class flags and reserved bytes)
bool cap_prewarm_class_busy[5]{};
uint64_t cap_reserved_bytes = 0;
#ifndef _WIN32
std::condition_variable cap_workers_done;
#endif
uint64_t cap_free_bytes = 0;   // (cap_free_mu)
// (the spare buffers: 12 and, on a card of 6 GB or less, 32 MB of them; capture_spare_mb=<n + 1>: that many, 1 no limit.
// After a load the retired ones, 40-60 MB each, stayed as spares for good)
uint64_t cap_spare_max() {
    static const uint64_t v = []() -> uint64_t {
        if (dev.policy.set(Sw::cap_spare_max)) return dev.policy.cap_spare_max;   // (the setting, read by device_policy_settings)
        // (the rule is device_policy.h's, asked with the allowance now, at the first call, and not the one at the start)
        uint64_t used = 0, allowed = 0;
        return policy_rule::cap_spare_max(vram_usage(&used, &allowed) ? allowed : 0);
    }();
    return v;
}
// (longshot, RX_VK_CAP_READY: on on Linux, off on Windows; =0 / =1 either way) Every capture buffer a capture gets has its pages
// mapped before the copy writes it. On Linux a host-visible buffer's pages enter the process only as they are first touched, a
// fault each through the driver (TTM: 16 pages forward a fault), and every such fault takes the process's one VM reservation,
// which every submission, bind, buffer creation and the other copy threads' faults take too: a fault that finds it busy is
// retried. On a Steam Machine 15 minutes of play took 731,837 of them, 580,265 by the capture copy threads and 98,564 by the
// game's main thread, all in capture buffers, and the frames of 189-427 ms held 37,000-81,000 of them (about 27 us each on
// each of the five copying threads). The buffers made at a capture were never touched (RX_VK_CAP_PREFAULT touched only the
// spares made ahead), the spares under 32 MB had two of the twelve places and were destroyed and made again, and a large
// capture made a new buffer while a larger spare was there. With this: a buffer made at a capture is touched at once by the
// thread that made it, one read a page (forward, a fault per 16 pages, no other copier waiting on it); spares under 32 MB keep
// places of their own (32) beside the 12 large ones, within the same byte limits; a capture of 32 MB or more takes a larger
// spare before it makes one; and the first capture's four classes are all made ahead. Windows maps the pages its own way, and
// nothing there measured it: off unless asked
bool cap_ready_on() {
    static const bool on = [] {
#ifdef _WIN32
        const bool v = env_on_or("RX_VK_CAP_READY", 0);
#else
        const bool v = env_on_or("RX_VK_CAP_READY", 1);
#endif
        logf("vk: capture buffers %s (RX_VK_CAP_READY)", v ? "ready before their copy: touched where made, the small spares kept, "
                                                              "a larger spare taken before a new one"
                                                            : "made as before");
        return v;
    }();
    return on;
}
/// One read a page of a mapped capture buffer: the driver maps each page into the process, writable (a shared mapping), so the
/// copy into it faults on none (RX_VK_CAP_PREFAULT's spares, RX_VK_CAP_READY's buffers made at a capture)
void cap_pages_touch(const void* map, uint64_t size) {
    const volatile uint8_t* p = static_cast<const volatile uint8_t*>(map);
    for (uint64_t off = 0; off < size; off += 4096) (void)p[off];
}
// (RX_VK_CAP_READY's counts, for memory_capture_buffers_log: every 600 presents)
std::atomic<int64_t> capb_inline{0}, capb_inline_bytes{0}, capb_ahead{0}, capb_ahead_bytes{0}, capb_spare_taken{0}, capb_let_go{0},
    capb_let_go_bytes{0}, capb_touch_us{0}, capb_touch_longest_us{0};
void cap_note_made(bool at_capture, uint64_t size, double touch_ms) {
    (at_capture ? capb_inline : capb_ahead)++;
    (at_capture ? capb_inline_bytes : capb_ahead_bytes) += (int64_t)size;
    if (!at_capture) return;
    const int64_t us = (int64_t)(touch_ms * 1000);
    capb_touch_us += us;
    int64_t was = capb_touch_longest_us.load();
    while (us > was && !capb_touch_longest_us.compare_exchange_weak(was, us)) {}
}
void cap_note_spare_taken() { capb_spare_taken++; }
void cap_note_let_go(uint64_t size) { capb_let_go++, capb_let_go_bytes += (int64_t)size; }
// (longshot, RX_VK_CAP_ARENA_MB: 768 on Linux with RX_VK_CAP_READY, where the spares may hold 768 MB; 0: none, as before; at most
// 2048) The captures' buffers made inside the capture arena (vk_vma.cpp cap_arena_make): blocks of 256 MB of host-cached memory
// made once, on a thread of its own at the first capture, kept mapped and touched there. A capture's buffer is then a buffer in a
// block: made and destroyed with no memory object made or freed, nothing mapped and no page faulted in, on Linux each of which
// takes the process's one VM reservation (RX_VK_CAP_READY's note). It replaces the spares: no spare is made ahead while it is on,
// and a capture's buffer goes back to it when retired. A capture with no room there (larger than a block, or the blocks full)
// takes a spare or a buffer of its own, as before. Its RAM is about the spares' and the kept captures' together (~800 MB)
uint64_t cap_arena_bytes_wanted() {
    static const uint64_t v = [] {
        const char* e = getenv("RX_VK_CAP_ARENA_MB");
        uint64_t mb = e && *e ? (uint64_t)std::max(0ll, atoll(e)) : (cap_ready_on() ? 768 : 0);
        if (!(e && *e) && cap_spare_max() < (768ull << 20))
            mb = (cap_ready_on() && dev.policy.gpu_clock_adapt) ? 256 : 0;   // (Steam Deck UMA: 1 pre-faulted 256 MB block; elsewhere none)
        return std::min<uint64_t>(mb, 2048) << 20;
    }();
    return v;
}
bool cap_arena_on() { return cap_arena_bytes_wanted() != 0; }
std::atomic<int64_t> capb_arena_made{0}, capb_arena_back{0}, capb_arena_given_back{0};
void cap_note_arena(bool made) { (made ? capb_arena_made : capb_arena_back)++; }
void cap_note_arena_given_back(uint64_t bytes) { capb_arena_given_back += (int64_t)bytes; }
/// Whether a spare of `size` has a place among the spares (cap_free_mu held): 12 places, the workers' buffers coming counted;
/// with RX_VK_CAP_READY 12 for the buffers of 32 MB or more and 32 more for the smaller ones
bool cap_spare_place(uint64_t size, int workers) {
    if (!cap_ready_on()) return cap_free.size() + (size_t)workers < 12;
    size_t large = 0;
    for (const FreeBuf& f : cap_free) large += f.size >= (32ull << 20);
    if (size >= (32ull << 20)) return large + (size_t)workers < 12;
    return cap_free.size() - large < 32;
}
// (longshot, RX_VK_CAP_FREE_ASYNC, on; =0: as before) Arena buffers and buffers let go past the spares are destroyed on the
// capture free thread. Only buffers the GPU is done with get here. The memory or arena space goes back after destruction.
// At the process's exit (cap_shutting_down) what is queued is left.
bool cap_free_async_on() {
    static const bool on = [] {
        const bool v = env_on_or("RX_VK_CAP_FREE_ASYNC", 1);
        if (!v) logf("vk: retired arena buffers and capture buffers past the spares destroyed synchronously (RX_VK_CAP_FREE_ASYNC=0)");
        return v;
    }();
    return on;
}
std::mutex cap_gone_mu;   // (a leaf: the queue alone)
std::condition_variable cap_gone_cv;
using CapGoneClock = std::chrono::steady_clock;
struct CapGone {
    VkBuffer buffer;
    VmaAllocation alloc;
    uint64_t arena_bytes;
    CapGoneClock::time_point queued_at;
    uint64_t ring;
};
std::vector<CapGone> cap_gone;
bool cap_gone_started = false;
// (cap_gone_mu) Pending includes the worker's batch, through the end of the destroy.
uint64_t cap_gone_arena_bytes = 0, cap_gone_arena_peak_bytes = 0;
CapGoneClock::time_point cap_gone_arena_oldest;
CapGoneClock::duration cap_gone_arena_peak_age{};

bool destroy_buffer_later(VkBuffer buffer, VmaAllocation alloc, uint64_t arena_bytes = 0, uint64_t ring = UINT64_MAX) {
    {
        std::lock_guard lk(cap_gone_mu);
        const auto queued_at = arena_bytes ? CapGoneClock::now() : CapGoneClock::time_point{};
        if (ring == UINT64_MAX) ring = rec::ring_mark();
        try {
            const NewNothrow nothrow;
            cap_gone.push_back({buffer, alloc, arena_bytes, queued_at, ring});
        } catch (const std::bad_alloc&) {
            return false;   // (the caller still owns the buffer, and destroys it outside cap_gone_mu)
        }
        if (!cap_gone_started) {
            try {
                const NewNothrow nothrow;
                thread_stack::thread([] {
                    SetThreadDescription(GetCurrentThread(), L"mkw_vk capture free");
                    std::vector<CapGone> batch;
                    for (;;) {
                        {
                            std::unique_lock lk(cap_gone_mu);
                            cap_gone_cv.wait(lk, [] { return !cap_gone.empty(); });
                            batch.swap(cap_gone);
                        }
#if defined(__APPLE__)
                        // (longshot, the Mac: MoltenVK makes every live buffer with a device address resident in every
                        // command buffer, so a capture buffer destroyed while any submission made in its life still runs
                        // takes its MTLBuffer away under it: "Invalid Resource", the device lost entering the scene. The
                        // batch goes with the queue idle and its lock held, so nothing is submitted meanwhile)
                        std::unique_lock qlk(dev.present_mu);
                        vkQueueWaitIdle(dev.queue);
#endif
                        for (auto it = batch.begin(); it != batch.end(); ++it) {
                            if (cap_shutting_down.load()) break;
                            {
                                rec::RetiredCompleted retired(it->ring);
                                destroy_buffer(it->buffer, it->alloc);
                            }
                            if (!it->arena_bytes) continue;
                            {
                                std::lock_guard lk(cap_gone_mu);
                                cap_gone_arena_peak_age = std::max(cap_gone_arena_peak_age, CapGoneClock::now() - it->queued_at);
                                cap_gone_arena_bytes -= it->arena_bytes;
                                if (cap_gone_arena_bytes) {
                                    // (the rest of the batch is older than the queue; one of them still holds an arena free)
                                    const auto is_arena = [](const CapGone& f) { return f.arena_bytes != 0; };
                                    const auto next = std::find_if(it + 1, batch.end(), is_arena);
                                    cap_gone_arena_oldest = next != batch.end()
                                        ? next->queued_at : std::find_if(cap_gone.begin(), cap_gone.end(), is_arena)->queued_at;
                                }
                            }
                            // (the allocation can no longer keep its block pinned; retry even if presents have stopped)
                            if (!cap_shutting_down.load() && linux_pressure_shortfall()) memory_capture_arena_pressure();
                        }
                        batch.clear();
                    }
                }).detach();
                cap_gone_started = true;
            } catch (...) {   // (no thread: the caller still owns the buffer)
                cap_gone.pop_back();
                return false;
            }
        }
        if (arena_bytes) {
            if (!cap_gone_arena_bytes) cap_gone_arena_oldest = queued_at;
            cap_gone_arena_bytes += arena_bytes;
            cap_gone_arena_peak_bytes = std::max(cap_gone_arena_peak_bytes, cap_gone_arena_bytes);
        }
    }
    cap_gone_cv.notify_one();
    return true;
}
void cap_buf_free(VkBuffer buffer, VmaAllocation alloc, void* map, uint64_t size, bool from_worker = false, bool use_ring = true) {
    if (cap_arena_owns(alloc)) {   // (RX_VK_CAP_ARENA_MB: back to its block; no memory freed)
        cap_note_arena(false);
        // (destroyed on the capture free thread, as a buffer past the spares: a buffer's destroy is a recorder boundary, and on the
        // replay's thread it waited for the recorder to run all it held, at ~4 retired a frame 0.8-1.0 ms a frame of waits on a
        // Steam Machine and ~0.5 ms a frame more of memory sync on an RX 580. Its room in the block comes back a moment later)
        if (cap_free_async_on() && !cap_shutting_down.load() && destroy_buffer_later(buffer, alloc, size, use_ring ? UINT64_MAX : 0)) return;
        { rec::RetiredCompleted retired(use_ring ? UINT64_MAX : 0); destroy_buffer(buffer, alloc); }
        // (under memory pressure, as the spares are held to 32 MB below: the blocks that hold no capture's buffer go)
        if (linux_pressure_shortfall()) memory_capture_arena_pressure();
        return;
    }
    // (as many as the spares can be: 12, and RX_VK_CAP_READY's 32 places for the ones under 32 MB, cap_spare_place)
    std::array<FreeBuf, 12 + 32> displaced;
    size_t displaced_n = 0;
    bool kept = false;
    {
        std::lock_guard lk(cap_free_mu);
        if (from_worker && cap_shutting_down.load()) return;
        const bool pressure = linux_pressure_shortfall() != 0;
        const uint64_t limit = std::min<uint64_t>(cap_spare_max(), (pressure ? 32ull : 768ull) << 20);
        const uint64_t pending = cap_reserved_bytes - (from_worker ? size : 0);
        const int workers = cap_prewarm_busy - (from_worker ? 1 : 0);
        // Completed submissions must be able to change the spare pool's size mix.
        // Otherwise twelve small spares (or cold large ones filling the byte limit)
        // reject every return of a newly needed class: it is allocated every submit.
        // Duplicate size classes are displaced first, oldest-returned on a tie.
        // Count the incoming buffer too: it can replace its own class's last spare.
        // Reservations stay promised to workers;
        // speculative prewarming never displaces a buffer a real submission returned.
        // (longshot, RX_VK_CAP_READY: the places are by size, cap_spare_place. Where a place is what is short, the spare
        // displaced is one of the returned buffer's own kind, under 32 MB or not: the other kind's places are not its to
        // take, and a small buffer's return would otherwise let every large spare go. Where the bytes are short it is any
        // spare, as above. With RX_VK_CAP_READY off there is one kind, and this is the rule above as it was)
        if (!from_worker && size <= (256ull << 20) && workers < 12 &&
            pending <= limit && size <= limit - pending) {
            const bool large = size >= (32ull << 20);
            while (!cap_free.empty() && displaced_n < displaced.size() &&
                   (!cap_spare_place(size, workers) || cap_free_bytes > limit - pending - size)) {
                const bool own_kind = cap_ready_on() && !cap_spare_place(size, workers);
                size_t victim = cap_free.size(), most = 0;
                for (size_t i = 0; i < cap_free.size(); ++i) {
                    const uint64_t cls = cap_free[i].size;
                    if (own_kind && (cls >= (32ull << 20)) != large) continue;
                    size_t copies = cls == size;
                    for (const FreeBuf& f : cap_free) copies += f.size == cls;
                    if (copies > most) victim = i, most = copies;
                }
                if (victim == cap_free.size()) break;   // (none of its kind: the places are the workers')
                displaced[displaced_n++] = cap_free[victim];
                cap_free_bytes -= cap_free[victim].size;
                cap_free.erase(cap_free.begin() + (ptrdiff_t)victim);
            }
        }
        // (a spare made ahead is not kept under the RAM hold, nor for a while after a submit refused for want of memory: a
        // worker already making one when the refusal came would refill the spares the present just trimmed. Returns are)
        if (!(from_worker && (pressure || submit_refused_lately())) && cap_spare_place(size, workers) &&
            size <= (256ull << 20) && cap_free_bytes + size + pending <= limit) {
            cap_free.push_back({buffer, alloc, map, size, use_ring ? rec::ring_mark() : 0});
            cap_free_bytes += size;
            kept = true;
        }
    }
    // Even the synchronous kill-switch path must not destroy under cap_free_mu.
    for (size_t i = 0; i < displaced_n; ++i) {
        const FreeBuf& f = displaced[i];
        cap_note_let_go(f.size);
        if (cap_free_async_on() && !cap_shutting_down.load() && destroy_buffer_later(f.buffer, f.alloc, 0, f.ring)) continue;
        rec::RetiredCompleted retired(f.ring);
        destroy_buffer(f.buffer, f.alloc);
    }
    if (kept) return;
    cap_note_let_go(size);
    if (cap_free_async_on() && !cap_shutting_down.load() && destroy_buffer_later(buffer, alloc, 0, use_ring ? UINT64_MAX : 0)) return;
    { rec::RetiredCompleted retired(use_ring ? UINT64_MAX : 0); destroy_buffer(buffer, alloc); }
}
bool mirror_on();   // (below)
void cap_buf_retire(std::map<uint64_t, CapBuf>::iterator it) {
    cap_bytes -= it->second.size;
    cap_buf_free(it->second.buffer, it->second.alloc, it->second.map, it->second.size, false, mirror_on());
    cap_bufs.erase(it);
}
bool cap_trim_async_on() {
    static const bool on = env_on_or("RX_VK_CAP_TRIM_ASYNC", 1);
    return on;
}
/// The spares down to keep_bytes; returns the bytes let go
uint64_t cap_free_trim(uint64_t keep_bytes) {
    const bool async = cap_trim_async_on() && cap_free_async_on() && !cap_shutting_down.load();
    uint64_t trimmed = 0;
    for (;;) {
        FreeBuf victims[16];
        size_t n = 0;
        {
            std::lock_guard lk(cap_free_mu);
            while (n < 16 && !cap_free.empty() && cap_free_bytes > keep_bytes) {
                victims[n++] = cap_free.back();
                const uint64_t size = std::min(cap_free_bytes, cap_free.back().size);
                trimmed += size, cap_free_bytes -= size;
                cap_free.pop_back();
            }
        }
        if (!n) return trimmed;
        for (size_t i = 0; i < n; ++i) {
            const FreeBuf& f = victims[i];
            if (async && destroy_buffer_later(f.buffer, f.alloc, 0, f.ring)) continue;
            rec::RetiredCompleted retired(f.ring);
            destroy_buffer(f.buffer, f.alloc);
        }
    }
}
// (a capture's buffer by its size class: 2, 4, 8, then 16 MB and up to the MB. It was never under 16 MB, for captures of ~1 MB:
// 25 kept ones were 413 MB of host-cached system memory, all resident, and three to a 64 MB block left 14 MB of each unused.
// The capture_min_mb setting, <n>: the smallest (0 Auto: 2), 16: as before. From 16 MB each has a memory object of its own: RX_VK_CAP_BLOCKS=1: not)
uint64_t cap_buf_size(uint64_t need) {
    static const uint64_t min = (uint64_t)(settings_start().capture_min_mb > 0 ? settings_start().capture_min_mb : 2) << 20;
    uint64_t s = min;
    while (s < need && s < (16ull << 20)) s <<= 1;
    if (s >= need) return s;
    // On a 32 MiB spare budget, rounding a 17 MiB capture up to 32 MiB leaves no room for smaller spares.
    if (need <= (32ull << 20) && cap_spare_max() <= (32ull << 20)) {
        constexpr uint64_t step = 4ull << 20;
        return (need + step - 1) & ~(step - 1);
    }
    // (longshot: above 16 MB in classes of 32, 64, 128 and 256 MB, so that a buffer given back fits the next capture)
    for (const uint64_t cm : {32, 64, 128, 192, 256})   // (stutter: 192 added, a 130-158 MB capture took the 256 MB class)
        if ((uint64_t)cm << 20 >= need) return (uint64_t)cm << 20;
    return (need + (1u << 20) - 1) & ~((1ull << 20) - 1);
}
// (longshot) The mirror syncs' pages from the captures go to the mirrors by the write-back diff's compute pass (msync_pass_add,
// after memory_end_submission), not as copy regions. On unless set off (RX_VK_MSYNC_PASS=0, the switches' one rule: longshot_env.h)
bool msync_pass_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_MSYNC_PASS");
        const bool v = !e || !env_value_off(e);
        logf("vk: mirror syncs' pages from the captures %s (RX_VK_MSYNC_PASS)",
             v ? "by a compute pass" : "as copy regions, as before");
        return v;
    }();
    return on;
}
// (longshot, on since the stutter fix) The big capture buffers made ahead, on a worker thread. A capture of a scene load holds
// 16 to 256 MB of the pages the game wrote (texture storage), and its buffer was made on the game's thread, inside capture_make:
// AMD's driver commits and clears a host-visible memory object when it is allocated, ~0.8 ms a MB, and the log's isolated spikes
// ("memory sync ... capture 66.8", "capture 107.7", "capture 22.6", "capture 17.4": 5 in a session, each at a load, none in steady
// play) are that, in proportion to the class (128, 64 and 32 MB classes, and 128, 64 MB). The spares only come back from a capture
// retired past the 24 kept ones, of whatever size that one was, so a big class is rarely there when a load asks for it. With this
// a spare of each class of 32, 64 and 128 MB is made in the background once, and again as soon as one is taken.
// (The log at the scene loads without it: "capture ... the buffer of 32/64/256 MB 13-41 ms")
bool late_fix_on();   // (below)
// (longshot: storage and an address too with the late pages' fix, which writes the write-backs' words into a capture's buffer,
// and with the mirror syncs' pass, which reads a capture's buffer by its address: msync_pass_on)
VkBufferUsageFlags cap_usage() {
    static const VkBufferUsageFlags u = VK_BUFFER_USAGE_TRANSFER_SRC_BIT |
        (late_fix_on() || msync_pass_on() ? VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT : 0);
    return u;
}
void cap_exit_note() {
#ifdef _WIN32
    // ExitProcess has already terminated the DLL's other threads, possibly inside this mutex.
    cap_shutting_down = true;
#else
    std::unique_lock lk(cap_free_mu);
    cap_shutting_down = true;
    cap_workers_done.wait(lk, [] { return cap_prewarm_busy == 0; });
#endif
}
int cap_prewarm_index(uint64_t size) { return size <= (32ull << 20) ? 0 : size <= (64ull << 20) ? 1 : size <= (128ull << 20) ? 2 : size <= (192ull << 20) ? 3 : size <= (256ull << 20) ? 4 : -1; }
void cap_spare_make(uint64_t size, int index) {
    SetThreadDescription(GetCurrentThread(), L"mkw_vk capture spare");   // (not the game's main thread's name, which it inherits)
    VkBuffer b = VK_NULL_HANDLE;
    VmaAllocation a = nullptr;
    void* m = nullptr;
    const auto t0 = std::chrono::steady_clock::now();
    if (!cap_shutting_down.load() && create_buffer_cached(size, cap_usage(), b, a, &m, !env_on("RX_VK_CAP_BLOCKS")) && m) {
        // (longshot, RX_VK_CAP_PREFAULT, on; =0: not) its pages touched here, on the worker: on Linux the driver maps a host-visible
        // buffer's pages into the process only as they are first touched, a fault each, so a spare made ahead still cost the first
        // capture that took it those faults, on the threads the frame waits for. On a Steam Machine (RADV, 16 GB) a scene load's
        // capture copying into fresh 128-256 MB buffers took ~100,000 of them in 10 s, in frames of 400-680 ms. One read a page maps
        // it, writable (a shared mapping): the capture's copy then faults on none of them
        static const bool prefault = env_on_or("RX_VK_CAP_PREFAULT", 1);
        const bool touch = prefault && !submit_refused_lately();   // (refused since: let go below)
        if (touch) cap_pages_touch(m, size);
        cap_note_made(false, size, 0);
        static std::atomic<int> told{0};
        if (told++ < 8)
            logf("vk: a %llu MB capture buffer made ahead in %.1f ms%s, off the game's thread", (unsigned long long)(size >> 20),
                 std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count(),
                 touch ? " (its pages touched, RX_VK_CAP_PREFAULT)" : "");
        // (a spare, within the same limits as any other: past them it is let go. Not once the process is exiting: the list and the device
        // may be going, and the memory goes with the process)
        cap_buf_free(b, a, m, size, true);
    }
    std::lock_guard lk(cap_free_mu);
    cap_reserved_bytes -= size;
    cap_prewarm_class_busy[index] = false;
    --cap_prewarm_busy;
#ifndef _WIN32
    if (!cap_prewarm_busy) cap_workers_done.notify_all();
#endif
}
/// A spare of at least `size` (32, 64 or 128 MB classes only) is there, or one of its class is being made (cap_free_mu held)
void cap_prewarm_class(uint64_t size) {
    const int index = cap_prewarm_index(size);
    // (RX_VK_CAP_ARENA_MB: the arena is the spares; none made ahead beside it)
    // (nor while the RAM hold is short, or for a while after a submit refused for want of memory: the spares were just
    // trimmed for it, memory_refused_spares, and one made ahead here would take their place in the same full heap)
    if (index < 0 || cap_arena_on() || cap_shutting_down.load() || linux_pressure_shortfall() || submit_refused_lately()) return;
    static const uint64_t kCls[5] = {32, 64, 128, 192, 256};
    const uint64_t cls = kCls[index];
    const uint64_t bytes = cls << 20;
    for (const FreeBuf& f : cap_free)
        if (f.size >= bytes) return;
    // (RX_VK_CAP_READY: four at once, so the first capture's four classes are all made; the places counted among the large spares)
    if (cap_prewarm_class_busy[index] || cap_prewarm_busy >= (cap_ready_on() ? 4 : 3) || !cap_spare_place(bytes, cap_prewarm_busy))
        return;
    if (cap_free_bytes + cap_reserved_bytes + bytes > std::min<uint64_t>(cap_spare_max(), 768ull << 20)) return;
    static const bool exit_hook = [] { return std::atexit(cap_exit_note) == 0; }();
    if (!exit_hook) return;
    cap_reserved_bytes += bytes;
    ++cap_prewarm_busy;
    cap_prewarm_class_busy[index] = true;
    try {
        thread_stack::thread(cap_spare_make, bytes, index).detach();
    } catch (...) {   // (no thread: no spare, the capture goes on)
        cap_prewarm_class_busy[index] = false;
        --cap_prewarm_busy;
        cap_reserved_bytes -= bytes;
    }
}
/// The arena made, once, on a thread of its own (cap_free_mu not held): counted as a worker, which the exit waits for
void cap_arena_start() {
    static std::once_flag once;
    std::call_once(once, [] {
        const uint64_t want = cap_arena_bytes_wanted();
        const uint64_t block = std::min<uint64_t>(want, 256ull << 20);
        const int blocks = (int)((want + block - 1) / block);
        {
            std::lock_guard lk(cap_free_mu);
            static const bool exit_hook = [] { return std::atexit(cap_exit_note) == 0; }();
            if (cap_shutting_down.load() || !exit_hook) return;
            ++cap_prewarm_busy;
        }
        auto done = [] {
            std::lock_guard lk(cap_free_mu);
            --cap_prewarm_busy;
#ifndef _WIN32
            if (!cap_prewarm_busy) cap_workers_done.notify_all();
#endif
        };
        try {
            std::thread([block, blocks, done] {
                SetThreadDescription(GetCurrentThread(), L"mkw_vk capture arena");
                const auto t0 = std::chrono::steady_clock::now();
                double touch_ms = 0;
                const bool ok = cap_arena_make(block, blocks, cap_usage(), &cap_shutting_down, &touch_ms);
                if (!cap_shutting_down.load())
                    logf("vk: capture arena (RX_VK_CAP_ARENA_MB): %s %d blocks of %llu MB in %.0f ms (their pages touched in %.0f ms), off "
                         "the game's threads", ok ? "made" : "not made:", blocks, (unsigned long long)(block >> 20),
                         std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count(), touch_ms);
                done();
            }).detach();
        } catch (...) {   // (no thread: no arena, the captures go on as before)
            done();
        }
    });
}
bool cap_buf_get(uint64_t need, VkBuffer& buffer, VmaAllocation& alloc, void*& map, uint64_t& size) {
    if (cap_arena_on()) {   // (RX_VK_CAP_ARENA_MB: a buffer inside the arena, its pages mapped already; in 64 KB steps)
        cap_arena_start();
        const uint64_t step = 64ull << 10, asize = (need + step - 1) & ~(step - 1);
        map = nullptr;
        if (cap_arena_buffer(asize, cap_usage(), buffer, alloc, &map)) {
            size = asize;
            cap_note_arena(true);
            return true;
        }
    }
    const uint64_t wanted = cap_buf_size(need);
    auto take_spare = [&](bool any_size) {
        std::lock_guard lk(cap_free_mu);
        static bool first = true;
        if (first) {
            first = false;
            for (uint64_t c : {32ull << 20, 64ull << 20, 128ull << 20, 192ull << 20}) cap_prewarm_class(c);
        }
        size_t best = cap_free.size();
        for (size_t i = 0; i < cap_free.size(); ++i) {
            const uint64_t bytes = cap_free[i].size;
            // The load's large spare would be tied up for another 24 submissions.
            if (!any_size && bytes >= (32ull << 20) && bytes > 2 * wanted) continue;
            if (bytes >= need && (best == cap_free.size() || bytes < cap_free[best].size)) best = i;
        }
        if (best == cap_free.size()) return false;
        const FreeBuf f = cap_free[best];
        buffer = f.buffer, alloc = f.alloc, map = f.map, size = f.size;
        cap_free_bytes -= size;
        cap_free.erase(cap_free.begin() + (ptrdiff_t)best);
        if (!any_size && wanted >= (32ull << 20)) cap_prewarm_class(wanted);
        return true;
    };
    // Reuse any suitable buffer immediately on a tight budget, including while Linux is reclaiming RAM.
    if (take_spare(linux_pressure_shortfall() || cap_spare_max() <= (32ull << 20))) return cap_note_spare_taken(), true;
    // (RX_VK_CAP_READY) a large capture takes a larger spare, ready, rather than a new buffer it would fault in; one of its own
    // class is made ahead for the next
    if (cap_ready_on() && wanted >= (32ull << 20) && take_spare(true)) {
        cap_note_spare_taken();
        std::lock_guard lk(cap_free_mu);
        cap_prewarm_class(wanted);
        return true;
    }
    // (RX_VK_CAP_READY) a buffer made here has its pages touched here, before the copy threads write it: timed and counted
    auto made_here = [&] {
        double ms = 0;
        if (cap_ready_on() && map) {
            const auto t0 = std::chrono::steady_clock::now();
            cap_pages_touch(map, size);
            ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
        }
        cap_note_made(true, size, ms);
    };
    size = wanted;
    map = nullptr;
    // Retirements can add a suitable spare while the driver is allocating.
    if (create_buffer_cached(size, cap_usage(), buffer, alloc, &map,
                             size >= (16ull << 20) && !env_on("RX_VK_CAP_BLOCKS"))) {
        made_here();   // (before a worker's buffer is made below: its creation holds what the touch's faults take)
        // (longshot) no spare of its class was there: one is made ahead for the next capture of this size. The 256 MB class is made
        // only so, once a capture has needed it: on a Steam Machine a scene load's capture took a fresh 222 MB one, its pages faulting
        // in on the capture's copy, while a session that never loads such a scene keeps no 256 MB spare. Within the spares' limits
        // (cap_prewarm_class: 768 MB, 12 buffers, none under memory pressure)
        if (wanted >= (32ull << 20)) {
            std::lock_guard lk(cap_free_mu);
            cap_prewarm_class(wanted);
        }
        return true;
    }
    if (take_spare(true)) return cap_note_spare_taken(), true;
    if (size == need) return false;
    size = need;
    if (!create_buffer_cached(size, cap_usage(), buffer, alloc, &map, false)) return false;
    made_here();
    return true;
}
std::vector<std::pair<uint64_t, uint64_t>> cap_ranges;   // (the mirrored pools the captures take, as of the last one)
std::mutex cap_ranges_mu;
uint64_t cap_ranges_ver = 1;   // (any of the captures' range lists changed: cap_ranges_mu)
// doc: docs/dev/reference/architecture.md#rules-from-mkw (rule 2: nothing the replay reads comes from live guest memory)
// (and the game's pools up to capture_pool_mb (default 64; 1: none, the value plus one) from when they are made, mirrored or not:
// pools are imported, and mirrored, at the replay's first binding of them, two presents behind the game, and the
// captures taken before that left them out. MK World moves its per-frame data to a new pool every so many frames:
// the new pool's mirror was filled and synced from the game's memory as it was at the replay, its next frames' data
// in it already, until a mirror made the slow way published the list again (seconds): shadows dark below a line,
// the picture cyan below one, in bursts every 30 or 60 frames. The bigger pools hold textures, whose storage the
// capture takes anyway.)
// (capture_eager_captures=<n>: only for their first n captures. Off: pools made at the load are bound by the menus much
// later, and they flashed (30 in the main menu); and the pages the captures copy are almost all the mirrored pools'
// anyway)
std::vector<std::pair<uint64_t, uint64_t>> pool_cap_ranges;   // (merged; cap_ranges_mu)
uint32_t pool_cap_gen = 0;
uint64_t captures_made = 0, pool_cap_built = 0;              // (cap_ranges_mu)
// (longshot) how many captures have been begun (capture_make, before it collects the written pages), for any thread to
// read: what a thread wrote before it read N is in capture N+1, or in an older one (memory_captures_begun)
std::atomic<uint64_t> captures_begun{0};
// (longshot; cap_mu) captures taken from `captures` whose pages are not stamped yet (memory_take_capture): memory_u8_read
int64_t captures_taking = 0;
std::unordered_map<uint64_t, uint64_t> pool_first_seen;     // (a pool's start -> the capture it was first seen at)
uint64_t capture_pool_max() {
    static const uint64_t v = (uint64_t)(settings_start().capture_pool_mb > 0 ? settings_start().capture_pool_mb - 1 : 64) << 20;   // (0 Auto, else n + 1)
    return v;
}
uint64_t eager_captures() {
    static const uint64_t v = (uint64_t)std::max(0, settings_start().capture_eager_captures);   // (0: no limit)
    return v;
}
void refresh_pool_ranges_locked() {   // (cap_ranges_mu held)
    // Widening reads unbound indices, so even large, old pools can supply dirty pages.
    const uint64_t limit = dev.index_uint8 ? capture_pool_max() : UINT64_MAX;
    if (!limit) return;
    const uint32_t g = host->maps_generation();
    const uint64_t expiry = dev.index_uint8 ? eager_captures() : 0;
    static bool initialized = false;
    if (initialized && g == pool_cap_gen && (!expiry || captures_made - pool_cap_built < 64)) return;
    initialized = true;
    pool_cap_gen = g, pool_cap_built = captures_made;
    static std::vector<std::array<uint64_t, 2>> list(8192);
    int n;   // (longshot: a full list left the highest pools out, so it is asked again, twice as long)
    while ((n = host->gpu_pools(reinterpret_cast<uint64_t(*)[2]>(list.data()), (int)list.size())) == (int)list.size())
        list.resize(list.size() * 2);
    std::vector<std::pair<uint64_t, uint64_t>> v;
    std::unordered_map<uint64_t, uint64_t> seen;
    v.reserve((size_t)std::max(n, 0));
    if (expiry) seen.reserve((size_t)std::max(n, 0));
    for (int i = 0; i < n; i++) {
        if (!list[i][1] || list[i][1] > limit || list[i][0] >= (1ull << 40)) continue;
        if (expiry) {
            const auto it = pool_first_seen.find(list[i][0]);
            const uint64_t first = it != pool_first_seen.end() ? it->second : captures_made;
            seen[list[i][0]] = first;
            if (captures_made - first >= expiry) continue;
        }
        v.push_back({list[i][0] & ~4095ull, (list[i][0] + list[i][1] + 4095) & ~4095ull});
    }
    if (expiry) pool_first_seen.swap(seen);
    std::sort(v.begin(), v.end());
    std::vector<std::pair<uint64_t, uint64_t>> m;
    for (const auto& r : v) {
        if (!m.empty() && r.first <= m.back().second) m.back().second = std::max(m.back().second, r.second);
        else m.push_back(r);
    }
    if (m != pool_cap_ranges) {
        pool_cap_ranges.swap(m);
        cap_ranges_ver++;
    }
}
bool capture_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_CAPTURE");
        const bool v = e ? atoi(e) != 0 : true;
        logf("vk: submit-time capture of written pages %s", v ? "on" : "off");
        return v;
    }();
    return on;
}
std::atomic<bool> captures_seen{false};
std::atomic<uint64_t> cap_view_gen{1};   // (bumped when a capture is published or a page is stamped: cached reads go stale)
void cap_view_bump() { cap_view_gen.fetch_add(1, std::memory_order_release); }
double st_tk_all, st_tk_stamp, st_tk_copy, st_tk_late, st_tk_lock;   // (memory_take_capture's parts, ms)
int64_t st_tk_late_n;   // (the takes that waited for the GPU for their late pages)   // (a capture was ever made: the replay thread's; without it nothing owns pages)

// ---- texture storage in the capture ----
// The textures' storage the replay uploads from joins the capture, and what the capture took of it is kept (the
// shadow) for the uploads to read instead of guest memory: the storage as it was at its submit. MKW writes its terrain's
// height tiles (68 x 68 RGBA16, at new addresses every frame) for a frame and then rewrites them right after the
// submit; uploaded when the replay recorded the submit, from guest memory as it was by then, a frame's tiles could take
// another's heights. Measured at a snowy spot it is rare: of 107,000 pages the uploads read from the copies, 13 had
// been rewritten since their submit. In a Grand Prix it is what flashed: ~100 one-frame flashes a minute (giant
// stretched shapes over most of the picture, black or fog-coloured bands, a 30-frame rhythm), 9-18 rewritten pages of
// 800,000, and none with it on. On by default now that the guarded copy holds (a call, not inlined). (A page the game
// wrote and then freed is still marked: the copy commits it again, zeros, on first touch (commit_on_touch), which is
// what the mirrors must see of it; clearing the marks at the free lost that, and a Grand Prix loaded to a black
// screen.) RX_VK_TEX_CAPTURE=0: off.
bool tex_capture_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_TEX_CAPTURE");
        const bool v = (e ? atoi(e) != 0 : true) && capture_on();
        logf("vk: texture storage in the submit-time capture %s", v ? "on" : "off");
        return v;
    }();
    return on;
}
std::vector<std::pair<uint64_t, uint64_t>> tex_cap_ranges;   // (texture storage the capture takes, merged; cap_ranges_mu)
std::mutex shadow_mu;   // (after pools_mu, before cap_ranges_mu)
struct ShadowPage {
    std::unique_ptr<uint8_t[]> b;
    uint64_t seq = 0;   // (the capture that took it)
};
std::unordered_map<uint32_t, ShadowPage> shadow;   // guest page -> its 4 KB as the last capture taken had it
std::unordered_map<uint32_t, uint32_t> shadow_regions;   // (2 MB region -> its pages in the shadow)
std::atomic<size_t> shadow_n{0};
uint64_t shadow_seq = 0;   // (captures taken)
// (256 MB: past it the pages no capture took in the last 64 go, the oldest first: those the game rewrites every frame
// stay; if none can go, a page is read from guest memory as before)
constexpr size_t kShadowMax = 65536;
std::map<uint64_t, std::pair<uint64_t, uint64_t>> tex_spans;   // lo -> (hi, the present a texture was last uploaded from it)
std::vector<std::pair<uint64_t, uint64_t>> tex_merged;          // (tex_spans merged; shadow_mu)
bool tex_spans_changed = false;
uint64_t tex_merged_bytes = 0;

void shadow_erase(uint32_t page) {   // (shadow_mu held)
    if (!shadow.erase(page)) return;
    auto r = shadow_regions.find(page >> 9);
    if (r != shadow_regions.end() && --r->second == 0) shadow_regions.erase(r);
    shadow_n--;
}
void shadow_drop_range(uint64_t lo, uint64_t hi) {   // (shadow_mu held)
    if (hi <= lo) return;
    for (uint64_t r = lo >> 21; r <= (hi - 1) >> 21; r++) {
        if (!shadow_regions.count((uint32_t)r)) continue;
        const uint64_t p0 = std::max(lo >> 12, r << 9), p1 = std::min((hi + 4095) >> 12, (r + 1) << 9);
        for (uint64_t p = p0; p < p1; p++) shadow_erase((uint32_t)p);
    }
}
/// (the spans unused for 1800 presents dropped with their shadow pages; the rest published for the capture)
void publish_tex_spans(uint64_t frame) {
    std::lock_guard lk(shadow_mu);
    // (a span ages by 1800 presents: sweep every 64 presents rather than walking the std::map every frame,
    // while newly added or grown spans still publish immediately via tex_spans_changed)
    static uint64_t swept = ~0ull;
    if (swept == ~0ull || frame < swept || frame - swept >= 64) {
        swept = frame;
        for (auto it = tex_spans.begin(); it != tex_spans.end();) {
            if (frame > it->second.second + 1800) {
                shadow_drop_range(it->first, it->second.first);
                it = tex_spans.erase(it);
                tex_spans_changed = true;
            } else {
                ++it;
            }
        }
    }
    if (!tex_spans_changed) return;
    tex_spans_changed = false;
    std::vector<std::pair<uint64_t, uint64_t>> v;
    for (const auto& [lo, e] : tex_spans) {
        if (!v.empty() && lo <= v.back().second) v.back().second = std::max(v.back().second, e.first);
        else v.push_back({lo, e.first});
    }
    tex_merged = v;
    tex_merged_bytes = 0;
    for (const auto& r : v) tex_merged_bytes += r.second - r.first;
    std::lock_guard lk2(cap_ranges_mu);
    tex_cap_ranges.swap(v);
    cap_ranges_ver++;
}
} // namespace

void memory_capture_arena_pressure() { cap_note_arena_given_back(cap_arena_give_back()); }

void memory_note_texture_upload(uint64_t guest, uint64_t size) {
    if (!size || guest >= (1ull << 40) || size > (1ull << 40) || !tex_capture_on()) return;   // (longshot: no wrap below)
    uint64_t lo, hi;
    {   // (the pool it is in, when that is at most 256 MB; else the 2 MB regions it spans)
        std::lock_guard lk(pools_mu);
        const long at = GuestPool::holding(guest_pools, guest, size);
        if (at >= 0 && guest_pools[at].hi - guest_pools[at].lo <= (256ull << 20)) {
            lo = guest_pools[at].lo, hi = guest_pools[at].hi;
        } else {
            lo = guest & ~((2ull << 20) - 1), hi = (guest + size + (2ull << 20) - 1) & ~((2ull << 20) - 1);
        }
    }
    const uint64_t frame = texture_frame_no();
    std::lock_guard lk(shadow_mu);
    auto [it, fresh] = tex_spans.try_emplace(lo, hi, frame);
    if (!fresh) {
        it->second.second = frame;
        if (it->second.first >= hi) return;
        it->second.first = hi;
    }
    tex_spans_changed = true;
}

/// A replay read of one page can reuse what the last read of that page decided, while the page's write generation and
/// the capture table are the ones that decision was made from.
bool submitted_page_reuse(uint64_t page, uint64_t page_gen, uint64_t view, uint64_t cached_page, uint64_t cached_gen,
                          uint64_t cached_view) {
    return cached_view != 0 && page == cached_page && page_gen == cached_gen && view == cached_view;
}
struct SubmittedPage {   // (a page no capture holds, as of pgen and view: the read from guest memory stands)
    uint64_t page = ~0ull;
    uint64_t pgen = 0;
    uint64_t view = 0;
};
// (longshot) 32 of them a thread, by page: a handle program reads a uniform word on one page and a storage buffer word on
// another, and with one page kept nearly every read missed and took pools_mu (program_for's answer handles). A page a
// capture holds is not kept: its words are copied from the capture under pools_mu at each read, not the whole 4 KB page
// into a copy of the thread's own (that copy was a third of the replay's thread in Kokiri Forest on NVIDIA Linux)
constexpr int kSubmittedPages = 32;
thread_local SubmittedPage submitted_pages[kSubmittedPages];
inline SubmittedPage& submitted_page_for(uint64_t page) {   // (a page and its neighbours, and pages 32 apart, in different slots)
    return submitted_pages[(page + (page >> 5) * 13) & (kSubmittedPages - 1)];
}

void late_fix_cpu_read(uint32_t page, VkBuffer buffer, uint8_t* slot, uint32_t off, uint32_t len);   // (pools_mu held: the late pages' fix, below)
bool late_defer_any();   // (pools_mu held: RX_VK_LATE_DEFER, below)
void late_defer_cpu_read(uint32_t page, uint64_t gen, uint32_t slot, VmaAllocation alloc, uint8_t* map);
namespace {
/// 0: unreadable, 1: already read, 2: look in the capture under pools_mu. For a validated
/// single physical page, live points to the fallback and the destination has not been touched.
int submitted_read_unlocked(uint64_t gpu, void* dst, uint64_t n, uint64_t& guest, const uint8_t*& live) {
    live = nullptr;
    if (!n || !capture_on() || !captures_seen.load(std::memory_order_relaxed)) return host->gpu_read(gpu, dst, n);
    guest = gpu < (1ull << 40) ? gpu : host->gpu_guest(gpu);
    const uint64_t limit = std::min<uint64_t>(host->guest_size(), kPages << kPageShift);
    if (!guest || guest >= limit || (gpu < (1ull << 40) && n > limit - guest))
        return host->gpu_read(gpu, dst, n);
    const uint64_t page0 = guest >> kPageShift;
    const bool one_page = n <= 4096 - (guest & 4095);
    const uint64_t view = cap_view_gen.load(std::memory_order_acquire);
    const SubmittedPage& submitted_page = submitted_page_for(page0);
    if (one_page && submitted_page_reuse(page0, page_gen(page0), view, submitted_page.page, submitted_page.pgen,
                                               submitted_page.view))
        return host->gpu_read(gpu, dst, n);
    // The host maps these GPU addresses directly into its fixed guest window. Validate the
    // address as gpu_read does. Sparse virtual mappings and partial reads keep its normal path.
    if (one_page && gpu < (1ull << 40) && host->gpu_guest(gpu) == guest) {
        live = host->guest_base() + guest;
        return 2;
    }
    return host->gpu_read(gpu, dst, n) ? 2 : 0;
}
/// (pools_mu held) the pages of that read a capture holds, copied over what guest memory gave: how many
int64_t submitted_read_locked(uint64_t guest, void* dst, uint64_t n) {
    const uint64_t page0 = guest >> kPageShift, page1 = (guest + n - 1) >> kPageShift;
    int64_t from = 0;
    for (uint64_t page = guest >> kPageShift; page < (guest + n + 4095) >> kPageShift; page++) {
        const CapEntry e = cap_entry(page);
        if (!e.gen || e.gen != page_gen(page)) continue;
        auto b = cap_bufs.find(e.gen);
        if (b == cap_bufs.end() || !b->second.map) continue;
        const uint64_t a = std::max(page << kPageShift, guest), z = std::min((page + 1) << kPageShift, guest + n);
        late_fix_cpu_read((uint32_t)page, b->second.buffer, (uint8_t*)b->second.map + (uint64_t)e.slot * 4096,
                          (uint32_t)(a - (page << kPageShift)), (uint32_t)(z - a));   // (the bytes read: RX_VK_LATE_READ_SAME)
        if (late_defer_any()) late_defer_cpu_read((uint32_t)page, e.gen, e.slot, b->second.alloc, (uint8_t*)b->second.map);
        std::memcpy((uint8_t*)dst + (a - guest), (const uint8_t*)b->second.map + (uint64_t)e.slot * 4096 + (a - (page << kPageShift)), z - a);
        from++;
    }
    if (page0 == page1 && from == 0) {   // (in no capture: guest memory stands for its next words too)
        SubmittedPage& submitted_page = submitted_page_for(page0);
        submitted_page.page = page0;
        submitted_page.pgen = page_gen(page0);
        submitted_page.view = cap_view_gen.load(std::memory_order_relaxed);
    }
    return from;
}
// Virtual neighbours can map to unrelated physical pages. The full live read has
// already succeeded. Only overlay segments whose physical page has a current capture.
int64_t mapped_submitted_read_locked(uint64_t gpu, uint64_t guest, void* dst, uint64_t n) {
    if (gpu < (1ull << 40) || n <= 4096 - (gpu & 4095))
        return submitted_read_locked(guest, dst, n);
    const uint64_t limit = std::min<uint64_t>(host->guest_size(), kPages << kPageShift);
    int64_t from = 0;
    for (uint64_t at = 0; at < n;) {
        const uint64_t bytes = std::min<uint64_t>(n - at, 4096 - ((gpu + at) & 4095));
        const uint64_t physical = at ? host->gpu_guest(gpu + at) : guest;
        if (physical && physical < limit && bytes <= limit - physical)
            from += submitted_read_locked(physical, static_cast<uint8_t*>(dst) + at, bytes);
        at += bytes;
    }
    return from;
}
void submitted_read_counted(int64_t looked_up, int64_t from) {
    static std::atomic<int64_t> reads{0}, pages_from{0};
    pages_from += from;
    const int64_t before = reads.fetch_add(looked_up);
    if (before / 20000 != (before + looked_up) / 20000)
        logf("vk: replay reads of guest memory as submitted: %lld (%lld pages from the captures)", (long long)(before + looked_up),
             (long long)pages_from.load());
}
}  // namespace
bool memory_read_as_submitted(uint64_t gpu, void* dst, uint64_t n) {
    uint64_t guest = 0;
    const uint8_t* live;
    const int r = submitted_read_unlocked(gpu, dst, n, guest, live);
    if (r != 2) return r != 0;
    int64_t from = 0;
    {
        std::lock_guard lk(pools_mu);
        from = mapped_submitted_read_locked(gpu, guest, dst, n);
    }
    if (!from && live) std::memcpy(dst, live, n);
    submitted_read_counted(1, from);
    return true;
}
/// Several replay reads at once (a draw's uniform ranges, uniform_range): each as memory_read_as_submitted, with pools_mu
/// taken once for all of them that need the captures, not once for each. The lock and its release were two thirds of a
/// uniform snapshot's time on an Arc B580 (about 10,000 a frame in the Market, 4 a draw)
void memory_read_as_submitted_many(const SubmittedRead* reads, size_t count) {
    constexpr size_t kMost = 64;
    uint64_t guests[kMost];
    const uint8_t* live[kMost];
    size_t late[kMost], nlate = 0;
    for (size_t i = 0; i < count; i++) {
        if (i >= kMost) {
            memory_read_as_submitted(reads[i].gpu, reads[i].dst, reads[i].n);
            continue;
        }
        if (submitted_read_unlocked(reads[i].gpu, reads[i].dst, reads[i].n, guests[i], live[i]) == 2) late[nlate++] = i;
    }
    if (!nlate) return;
    size_t missing = 0;
    int64_t from = 0;
    {
        std::lock_guard lk(pools_mu);
        for (size_t k = 0; k < nlate; k++) {
            const size_t i = late[k];
            const auto& read = reads[i];
            const int64_t captured = mapped_submitted_read_locked(read.gpu, guests[i], read.dst, read.n);
            if (!captured && live[i]) late[missing++] = i;
            from += captured;
        }
    }
    for (size_t k = 0; k < missing; k++) {
        const size_t i = late[k];
        std::memcpy(reads[i].dst, live[i], reads[i].n);
    }
    submitted_read_counted((int64_t)nlate, from);
}

uint64_t memory_capture_view() { return cap_view_gen.load(std::memory_order_acquire); }
uint64_t memory_page_stamp(uint64_t gpu) {
    const uint64_t guest = gpu < (1ull << 40) ? gpu : host->gpu_guest(gpu);
    const uint64_t page = guest >> kPageShift;
    if (!guest || page >= kPages || guest >= host->guest_size()) return 0;
    return page_gen(page);
}

bool memory_has_shadow(uint64_t guest, uint64_t n) {
    if (!n || !shadow_n.load(std::memory_order_relaxed)) return false;
    std::lock_guard lk(shadow_mu);
    for (uint64_t r = guest >> 21; r <= (guest + n - 1) >> 21; r++) {
        if (!shadow_regions.count((uint32_t)r)) continue;
        const uint64_t p0 = std::max(guest >> 12, r << 9), p1 = std::min((guest + n + 4095) >> 12, (r + 1) << 9);
        for (uint64_t p = p0; p < p1; p++)
            if (shadow.count((uint32_t)p)) return true;
    }
    return false;
}

/// (RX_VK_TEX_CAPTURE_OFF_FILE=<path> (A/B): while that file exists the uploads read guest memory as before)
bool overlay_off() {
    static const char* path = getenv("RX_VK_TEX_CAPTURE_OFF_FILE");
    if (!path) return false;
    static std::atomic<int64_t> next{0};
    static std::atomic<bool> off{false};
    const int64_t now = GetTickCount64();
    if (now >= next.load(std::memory_order_relaxed)) {
        next.store(now + 200, std::memory_order_relaxed);
        const bool v = GetFileAttributesA(path) != INVALID_FILE_ATTRIBUTES;
        if (v != off.exchange(v)) logf("vk: texture storage as submitted: %s (A/B file)", v ? "OFF" : "on");
    }
    return off.load(std::memory_order_relaxed);
}
std::atomic<int64_t> st_overlaid{0}, st_differed{0};   // (pages read from the shadow; of them, ones guest memory had changed)

const uint8_t* memory_as_submitted(uint64_t guest, const uint8_t* live, uint64_t n, std::vector<uint8_t>& scratch) {
    if (!n || !shadow_n.load(std::memory_order_relaxed) || overlay_off()) return live;
    std::lock_guard lk(shadow_mu);
    bool any = false;
    for (uint64_t r = guest >> 21; r <= (guest + n - 1) >> 21; r++) {
        if (!shadow_regions.count((uint32_t)r)) continue;
        const uint64_t p0 = std::max(guest >> 12, r << 9), p1 = std::min((guest + n + 4095) >> 12, (r + 1) << 9);
        for (uint64_t p = p0; p < p1; p++) {
            auto it = shadow.find((uint32_t)p);
            if (it == shadow.end()) continue;
            if (!any) {
                any = true;
                if (scratch.data() != live) scratch.assign(live, live + n);
            }
            const uint64_t a = std::max(p << 12, guest), b = std::min((p + 1) << 12, guest + n);
            st_overlaid++;
            if (std::memcmp(scratch.data() + (a - guest), it->second.b.get() + (a - (p << 12)), b - a)) st_differed++;
            std::memcpy(scratch.data() + (a - guest), it->second.b.get() + (a - (p << 12)), b - a);
        }
    }
    static std::atomic<int64_t> served{0};
    if (any && served.fetch_add(1) % 2000 == 0)
        logf("vk: texture storage read as submitted (%lld times; %lld pages from the copies, %lld of them rewritten in "
             "guest memory since their submit; %zu pages kept, %zu spans, %llu MB)", (long long)served.load(),
             (long long)st_overlaid.load(), (long long)st_differed.load(), shadow.size(), tex_spans.size(),
             (unsigned long long)(tex_merged_bytes >> 20));
    return any ? scratch.data() : live;
}

void memory_drop_shadow(uint64_t guest, uint64_t size) {
    if (!size || !shadow_n.load(std::memory_order_relaxed)) return;
    std::lock_guard lk(shadow_mu);
    shadow_drop_range(guest, guest + size);
}

// ---- (EvilBoyce) GPU results by page: the submission that last wrote a page into guest memory ----
// For invalidate (vk_replay.cpp): a CPU read of GPU results waits until the submission that writes them there is done, as
// the console's coherent memory has them once that work is. Guest page number -> the recording's timeline value (write-backs
// from a mirror, and small bindings written in place).
namespace {
std::mutex wb_pages_mu;
// (each page's value: the timeline value of its last write-back, 0 for never, in chunks of kChunkPages made when a page of
// the chunk is first written back, as the page generations above. Write-backs are of imported pools only, which lie in the
// GPU's windows, so few chunks are ever made. Values are never lowered or dropped: the readers (memory_writeback_value's
// "ever written back" and its value against the GPU's progress, and the capture's wait, the same compare) read one the GPU
// is past as "written back, nothing to wait for", whatever it is. gpu/vk/tests/writeback/wb_pages.cpp)
struct WbPages {
    std::vector<std::unique_ptr<uint64_t[]>> chunks = std::vector<std::unique_ptr<uint64_t[]>>(kPages / kChunkPages);
    bool any = false;
    void set(uint64_t page, uint64_t value) {
        if (page >= kPages) return;
        auto& c = chunks[page / kChunkPages];
        if (!c) {
            c.reset(new uint64_t[kChunkPages]);
            std::fill(c.get(), c.get() + kChunkPages, 0ull);
        }
        c[page % kChunkPages] = value;
        any = true;
    }
    uint64_t get(uint64_t page) const {
        if (page >= kPages) return 0;
        const auto& c = chunks[page / kChunkPages];
        return c ? c[page % kChunkPages] : 0;
    }
    /// the largest value of pages first..last (0: none), and whether any had one; a chunk never made is skipped whole
    uint64_t max_in(uint64_t first, uint64_t last, bool* ever) const {
        uint64_t v = 0;
        for (uint64_t p = first; p <= last && p < kPages;) {
            const uint64_t end = (p / kChunkPages + 1) * kChunkPages;   // (the first page past p's chunk)
            const auto& c = chunks[p / kChunkPages];
            if (!c) {
                p = end;
                continue;
            }
            for (; p <= last && p < end; p++)
                if (const uint64_t pv = c[p % kChunkPages]) {
                    if (ever) *ever = true;
                    v = std::max(v, pv);
                }
        }
        return v;
    }
    bool empty() const { return !any; }
} wb_pages;
// (longshot) and the part of that submission the write-back was recorded in (vk_replay.cpp's Recording::part), for a page
// written back from its mirror: a submission is recorded in parts of ~120 draws (maybe_split), each part's end copies back
// what the GPU wrote in it, and the CPU's read needs that part done, not the submission's last one. Hyrule Field: the
// readbacks waited 5.5 ms a frame for last parts, the GPU's whole frame. 0 for a page written in place (note_direct_write:
// no mirror; the later parts of its submission may still read or write it in guest memory, so the read waits for all of it).
// A page's part is replaced with its value, by every note: the two are of the same write
WbPages wb_parts;
// (longshot) the pages' last write in place (part 0: note_direct_write), for the late pages' fix: no record of which words,
// so a capture with such a page late waits, as before, whatever else writes it back
WbPages wb_direct;
// (longshot) and whether a page was ever written back, read without wb_pages_mu: wb_pages' "ever" for invalidate_quick
// (vk_replay.cpp), on the game's thread with its virtual core held. Marked under wb_pages_mu before the pages' values, which
// are never dropped either (page_marks.h: the order)
PageMarks<kPages, kChunkPages> wb_ever;
// (RX_VK_LOG_RB_WRITERS, diagnostics: set once it is on) each range noted, to rb_page_note (below, with the writers it keeps)
void (*wb_writers_hook)(uint64_t lo, uint64_t hi, uint64_t value, uint64_t part) = nullptr;
// (longshot) The bytes a write-back covers on a page it covers only in part, for a CPU read's wait (memory_writeback_value).
// The game keeps its culling tables double-buffered, two slots back to back of 0x9b040, 0x44b040, 0x8b040 and 0x1b580 bytes,
// none a whole number of pages: the slots' seam is one page. The GPU's write of this frame's slot noted that page with the
// current part, and the CPU's read of the other slot, last frame's and long written, waited for it: in the Market at 4K,
// ~10,700 reads of each table (5,400 of 0x1b580) each waited, not one byte changed by the wait, 1-8 ms where the GPU ran
// behind, the game's job threads stopped meanwhile.
// Only a read's first and last page can name a note that wrote none of its bytes: every page between lies wholly inside
// it. So a page that its last note covered only in part keeps that note's bytes (wb_ext: lo | hi << 32; 0, the whole page)
// and what the page held before it (wb_rest_v / wb_rest_p, the rest), beside wb_pages and wb_parts as they are. What holds
// for every page: the bytes [lo, hi) were last written by the note in wb_pages / wb_parts, every other byte by a note no
// later than the rest, and the rest is a state the page's wb_pages / wb_parts once held. A new note over the whole page
// clears its extent; one whose bytes take in all the last note's keeps the rest (the bytes it leaves were outside that
// note already); any other one makes the page's present state the rest. Nothing compares which note is newer, so notes in
// one part or with one value are no case of their own. A read that covers its first or last page only in part takes the
// last note if it touches its bytes and the rest if it touches others; every other page as before.
// RX_VK_WB_SPANS=0: the page rule only.
bool wb_spans_on() {
    static const bool on = env_on_or("RX_VK_WB_SPANS", 1);
    return on;
}
bool wb_learn_fast_on() {
    static const bool on = env_on_or("RX_VK_WB_LEARN_FAST", 1);
    return on;
}
WbPages wb_ext;                  // (lo | hi << 32 of the page's last note when it covered the page in part; 0: the whole page)
WbPages wb_rest_v, wb_rest_p;    // (the page's value and part before that note: its other bytes' newest at most)
/// A note over [lo, hi) of page p only, before the page takes its value
void wb_edge_note(uint64_t p, uint32_t lo, uint32_t hi) {
    const uint64_t old = wb_ext.get(p);
    if (!old || lo > (uint32_t)old || (uint32_t)(old >> 32) > hi) {   // (not all the last note's bytes written again)
        const uint64_t rv = wb_pages.get(p);
        wb_rest_v.set(p, rv), wb_rest_p.set(p, rv ? wb_parts.get(p) : 0);
    }
    wb_ext.set(p, lo | (uint64_t)hi << 32);
}
/// Pages [fl, fh) written whole: their extents cleared (in the chunks that exist)
void wb_full_pages(uint64_t fl, uint64_t fh) {
    if (wb_ext.empty()) return;
    for (uint64_t p = fl; p < fh && p < kPages;) {
        auto& c = wb_ext.chunks[p / kChunkPages];
        const uint64_t end = std::min<uint64_t>(fh, (p / kChunkPages + 1) * kChunkPages);
        if (c) std::fill(c.get() + p % kChunkPages, c.get() + p % kChunkPages + (end - p), 0ull);
        p = end;
    }
}
/// A read of bytes [ra, rb) of page p, by its extent: false, the page's last note covered it whole (by the page, as before)
template <class F> bool wb_edge_take(uint64_t p, uint32_t ra, uint32_t rb, F&& take, bool* ever) {
    const uint64_t x = wb_ext.get(p);
    if (!x) return false;
    const uint32_t lo = (uint32_t)x, hi = (uint32_t)(x >> 32);
    const uint64_t pv = wb_pages.get(p);
    if (pv && ever) *ever = true;
    const uint64_t pp = pv ? wb_parts.get(p) : 0;
    if (ra < hi && lo < rb) take(pv, pp);   // (the read touches the last note's bytes)
    if (ra < lo || hi < rb) {               // (and others: the rest)
        // (a rest written in place by the submission that then wrote the page back by part waits for that part, as the
        // page rule would: never longer than before)
        const uint64_t rv = wb_rest_v.get(p), rp = wb_rest_p.get(p);
        take(rv, !rp && rv == pv ? pp : rp);
    }
    return true;
}
void wb_pages_note(uint64_t guest_lo, uint64_t guest_hi, uint64_t value, uint64_t part) {
    if (!value || guest_hi <= guest_lo) return;
    std::lock_guard lk(wb_pages_mu);
    if (wb_spans_on()) {   // (before the pages' values: what a page held is its rest)
        constexpr uint64_t kBytes = 1ull << kPageShift;
        const uint64_t first = guest_lo >> kPageShift, last = (guest_hi - 1) >> kPageShift;
        const uint32_t a = (uint32_t)(guest_lo & (kBytes - 1)), b = (uint32_t)(((guest_hi - 1) & (kBytes - 1)) + 1);
        wb_full_pages(first + (a != 0), last + 1 - (b != kBytes));
        if (first == last) {
            if ((a || b != kBytes) && first < kPages) wb_edge_note(first, a, b);
        } else {
            if (a && first < kPages) wb_edge_note(first, a, (uint32_t)kBytes);
            if (b != kBytes && last < kPages) wb_edge_note(last, 0, b);
        }
    }
    wb_ever.mark(guest_lo >> kPageShift, (guest_hi - 1) >> kPageShift);
    for (uint64_t p = guest_lo >> kPageShift; p <= (guest_hi - 1) >> kPageShift; p++) {
        wb_pages.set(p, value);
        if (part || !wb_parts.empty()) wb_parts.set(p, part);
        if (!part) wb_direct.set(p, value);
    }
    if (wb_writers_hook) wb_writers_hook(guest_lo, guest_hi, value, part);
}
} // namespace
/// (longshot) Whether any page of [guest, guest + size) was ever written back: memory_writeback_value's *ever, without its lock
/// (invalidate_quick, on the game's thread with its virtual core held)
bool memory_writeback_ever(uint64_t guest, uint64_t size) {
    return size && wb_ever.any(guest >> kPageShift, (guest + size - 1) >> kPageShift);
}
/// The newest write-back value of the range's pages (0: none; *ever: whether any page was ever written back). With part
/// and whole: *part is the newest part that wrote any of them back from a mirror (0: none), *whole the newest value among
/// the pages with no part (written in place: their whole submission is what a read waits for; 0: none)
uint64_t memory_writeback_value(uint64_t guest, uint64_t size, bool* ever, uint64_t* part, uint64_t* whole) {
    uint64_t v = 0;
    if (ever) *ever = false;
    if (part) *part = 0;
    if (whole) *whole = 0;
    if (!size) return 0;
    if (wb_learn_fast_on() && !memory_writeback_ever(guest, size)) return 0;
    std::lock_guard lk(wb_pages_mu);
    if (wb_pages.empty()) return 0;
    const uint64_t first = guest >> kPageShift, last = (guest + size - 1) >> kPageShift;
    uint64_t newest = 0, in_place = 0;
    const auto take = [&](uint64_t pv, uint64_t pp) {
        v = std::max(v, pv);
        if (pp) newest = std::max(newest, pp);
        else if (pv) in_place = std::max(in_place, pv);
    };
    uint64_t lo = first, hi = last;   // (the pages taken by the page, inclusive)
    if (wb_spans_on() && !wb_ext.empty()) {   // (the first and last page, where the read covers them in part: by extent)
        constexpr uint64_t kBytes = 1ull << kPageShift;
        const uint32_t a = (uint32_t)(guest & (kBytes - 1)), b = (uint32_t)(((guest + size - 1) & (kBytes - 1)) + 1);
        if ((a || (first == last && b != kBytes)) && first < kPages &&
            wb_edge_take(first, a, first == last ? b : (uint32_t)kBytes, take, ever))
            lo++;
        if (first != last && b != kBytes && last < kPages && wb_edge_take(last, 0, b, take, ever)) hi--;
    }
    if (lo <= hi) {
        const uint64_t pv = wb_pages.max_in(lo, hi, ever);
        v = std::max(v, pv);
        if (pv && (part || whole)) {
            for (uint64_t p = lo; p <= hi && p < kPages;) {
                if (!wb_pages.chunks[p / kChunkPages]) {   // (a chunk never made: none of its pages, as max_in)
                    p = (p / kChunkPages + 1) * kChunkPages;
                    continue;
                }
                const uint64_t pv2 = wb_pages.get(p), pp = pv2 ? wb_parts.get(p) : 0;
                take(pv2, pp);
                p++;
            }
        }
    }
    if (part) *part = newest;
    if (whole) *whole = in_place;
    return v;
}

/// A copy that fails instead of faulting on a page unmapped meanwhile (structured exception handling: the common case
/// costs a memcpy; ReadProcessMemory per page was ~2.3 us each). Not inlined, and the copy a call: without
/// -fasync-exceptions clang catches a fault in a __try block only across a call, and a 4 KB memcpy inlined into the
/// block (the per-page retry) faulted past the handler: the crash that kept the texture storage out of the capture.
/// (longshot) The capture's copy with non-temporal stores (x86-64; opt-in, RX_VK_CAPTURE_NT=1; memcpy otherwise). A capture's
/// buffer comes from a pool that cycles through some thirty buffers (cap_bufs, cap_free): memory last written several
/// frames ago, in no cache by now. A plain store reads each line before it overwrites it (the read for ownership: the
/// copy asks for twice the memory traffic it needs), and the copy then stays in the caches, where nothing reads it
/// again: the GPU takes the buffer from memory, and ~28 MB a frame (Kokiri Forest: ~5 MB a submit, six submits) went
/// through the L3, pushing the game's own data out of it. A non-temporal store writes the line straight to memory
/// through the write-combining buffers: no read, nothing in the caches. Whole 64-byte lines only: the head up to the
/// destination's next line and the tail are plain copies. A fault on the source (a page unmapped meanwhile) leaves
/// through guarded_copy's handler as memcpy's does: not inlined, a call inside the __try block.
#if defined(__x86_64__) || defined(_M_X64)
__attribute__((noinline)) void* copy_nt(void* dst, const void* src, size_t n) {
    uint8_t* d = (uint8_t*)dst;
    const uint8_t* s = (const uint8_t*)src;
    if (n < 256) return std::memcpy(dst, src, n);
    if (const size_t head = (size_t)(0 - (uintptr_t)d) & 63) {
        std::memcpy(d, s, head);
        d += head, s += head, n -= head;
    }
    for (size_t lines = n >> 6; lines; lines--, d += 64, s += 64) {
        // (the source: written by the game this frame, read in order: a page ahead of the hardware's prefetch, which
        // stops at a page's end)
        _mm_prefetch((const char*)s + 512, _MM_HINT_T0);
#ifdef __AVX2__
        const __m256i a = _mm256_loadu_si256((const __m256i*)s), b = _mm256_loadu_si256((const __m256i*)(s + 32));
        _mm256_stream_si256((__m256i*)d, a);
        _mm256_stream_si256((__m256i*)(d + 32), b);
#else
        const __m128i a = _mm_loadu_si128((const __m128i*)s), b = _mm_loadu_si128((const __m128i*)(s + 16)),
                      c = _mm_loadu_si128((const __m128i*)(s + 32)), e = _mm_loadu_si128((const __m128i*)(s + 48));
        _mm_stream_si128((__m128i*)d, a);
        _mm_stream_si128((__m128i*)(d + 16), b);
        _mm_stream_si128((__m128i*)(d + 32), c);
        _mm_stream_si128((__m128i*)(d + 48), e);
#endif
    }
    _mm_sfence();   // (the stores in memory before whoever reads the buffer next: the replay's thread, the GPU)
    if (n & 63) std::memcpy(d, s, n & 63);
    return dst;
}
// (opt-in: on an RTX desktop it gave no lower capture time, ~0.4 ms a submit either way, and more stutters (frames over
// 40 ms and the p99 up). RX_VK_CAPTURE_NT=1 turns it on, for CPUs where it helps)
bool capture_nt() {
    static const bool on = getenv("RX_VK_CAPTURE_NT") && atoi(getenv("RX_VK_CAPTURE_NT")) != 0;
    return on;
}
void* (*volatile guarded_memcpy)(void*, const void*, size_t) = capture_nt() ? copy_nt : std::memcpy;
/// (a copy that left at a fault did not reach its fence, and the next reader is another thread)
inline void copy_fence() {
    if (capture_nt()) _mm_sfence();
}
#else
void* (*volatile guarded_memcpy)(void*, const void*, size_t) = std::memcpy;
inline void copy_fence() {}
#endif
#ifdef _WIN32
__declspec(noinline) bool guarded_copy(void* dst, const void* src, size_t n) {
    __try {
        guarded_memcpy(dst, src, n);
    } __except (GetExceptionCode() == EXCEPTION_ACCESS_VIOLATION ? EXCEPTION_EXECUTE_HANDLER : EXCEPTION_CONTINUE_SEARCH) {
        return false;
    }
    return true;
}
#else
// (linux: the guest window is one mapping that stays readable, decommitted pages read as zero: nothing to fault on)
bool guarded_copy(void* dst, const void* src, size_t n) {
    guarded_memcpy(dst, src, n);
    return true;
}
#endif
// ---- a capture's copies: on the submitting thread and two helpers, four from 12 CPU threads (RX_VK_CAPTURE_THREADS=<n>, 0-4): ~9 MB of the
// game's dynamic data a submit, four submits a frame, ~1.4 ms on the game's thread each with one ----
// (a page written and then unmapped before the submit faulted a plain copy: ReadProcessMemory fails on it instead.
// VirtualQuery per page took ~1 ms each in this address space: 22 ms a submit for 18 pages) (runs of adjacent pages
// in one copy each, page by page only where a run fails; page i into slot i)
struct CopyPair { uint8_t* dst; const uint8_t* src; };   // (a 4 KB copy between two of our own buffers: copy_pairs)
struct CopyPart {
    const uint32_t* pages;
    int64_t i0, i1;
    uint8_t* out;
    uint8_t* ok;
    const CopyPair* pairs = nullptr;
    int* left = nullptr;   // (the caller's parts not done yet (copy_helpers.mu): a caller waits for its own, not another's too)
    uint8_t* stage = nullptr;       // (guest copies only: the pages with sidx[i] >= 0 are copied into stage + sidx[i] * 4096 first, and out from there)
    const int32_t* sidx = nullptr;
};
void copy_part(const CopyPart& w) {
    if (w.pairs) {
        for (int64_t i = w.i0; i < w.i1; i++) std::memcpy(w.pairs[i].dst, w.pairs[i].src, 4096);
        return;
    }
    uint8_t* const base = (uint8_t*)host->guest_base();   // (guest addresses: no GPU translation per page)
    const uint64_t gsize = host->guest_size();
    for (int64_t i = w.i0; i < w.i1;) {
        const uint64_t ga = (uint64_t)w.pages[i] << kPageShift;
        if (ga + 4096 > gsize) { i++; continue; }
        int64_t j = i + 1;
        while (j < w.i1 && w.pages[j] == w.pages[j - 1] + 1 && ((uint64_t)w.pages[j] << kPageShift) + 4096 <= gsize) j++;
        // (a run in out alone; a run of staged pages: guest memory into the staging first, then out from the staging, so the two
        // hold the same bytes even if the game writes the page meanwhile; a page that fails is ok = 0 in both and not used)
        auto plain = [&](int64_t a, int64_t b) {
            if (guarded_copy(w.out + (uint64_t)a * 4096, base + ((uint64_t)w.pages[a] << kPageShift), (SIZE_T)(b - a) * 4096)) {
                std::memset(w.ok + a, 1, (size_t)(b - a));
            } else {
                for (int64_t q = a; q < b; q++)
                    w.ok[q] = guarded_copy(w.out + (uint64_t)q * 4096, base + ((uint64_t)w.pages[q] << kPageShift), 4096);
                copy_fence();
            }
        };
        auto staged = [&](int64_t a, int64_t b) {
            uint8_t* const st = w.stage + (uint64_t)w.sidx[a] * 4096;
            if (guarded_copy(st, base + ((uint64_t)w.pages[a] << kPageShift), (SIZE_T)(b - a) * 4096)) {
                std::memcpy(w.out + (uint64_t)a * 4096, st, (size_t)(b - a) * 4096);
                std::memset(w.ok + a, 1, (size_t)(b - a));
            } else {
                for (int64_t q = a; q < b; q++) {
                    uint8_t* const sq = w.stage + (uint64_t)w.sidx[q] * 4096;
                    const bool good = guarded_copy(sq, base + ((uint64_t)w.pages[q] << kPageShift), 4096);
                    if (good) std::memcpy(w.out + (uint64_t)q * 4096, sq, 4096);
                    w.ok[q] = good;
                }
                copy_fence();
            }
        };
        if (!w.sidx) {
            plain(i, j);
        } else {
            for (int64_t q = i; q < j;) {   // (split at the staged / not staged edges; staged slots are consecutive for adjacent pages)
                int64_t r = q + 1;
                if (w.sidx[q] >= 0) {
                    while (r < j && w.sidx[r] == w.sidx[r - 1] + 1) r++;
                    staged(q, r);
                } else {
                    while (r < j && w.sidx[r] < 0) r++;
                    plain(q, r);
                }
                q = r;
            }
        }
        i = j;
    }
}
struct CopyHelpers {
    std::mutex mu;
    std::condition_variable cv, done;
    std::deque<CopyPart> parts;
    bool started = false;
} copy_helpers;
void copy_helper_main() {
    SetThreadDescription(GetCurrentThread(), L"mkw_vk capture copy");
    for (;;) {
        CopyPart w;
        {
            std::unique_lock lk(copy_helpers.mu);
            copy_helpers.cv.wait(lk, [] { return !copy_helpers.parts.empty(); });
            w = copy_helpers.parts.front();
            copy_helpers.parts.pop_front();
        }
        copy_part(w);
        std::lock_guard lk(copy_helpers.mu);
        if (--*w.left == 0) copy_helpers.done.notify_all();
    }
}
int capture_copy_helpers() {   // (copy_pages and copy_pairs share one pool of helpers, started by the first call that splits)
    static const int helpers = settings_start().capture_threads > 0   // (capture_threads, RX_VK_CAPTURE_THREADS: the count plus one)
        ? std::clamp(settings_start().capture_threads - 1, 0, 4)
        : (env_on("RX_VK_LOW_SPEC") ? 0 : std::thread::hardware_concurrency() >= 12 ? 4 : 2);   // (four where the threads are spare)
    return helpers;
}
/// (longshot) whole's n copies in helpers + 1 parts: the first on the calling thread, the others queued for the helpers.
/// Under 128 copies (512 KB) all on the calling thread: waking the helpers costs more than they save. Its own parts no
/// helper has taken yet the caller runs itself once its first is done, rather than waiting behind what another caller
/// queued before them (copy_pairs runs with pools_mu and shadow_mu held, copy_pages' guest copies can take milliseconds)
void copy_split(CopyPart whole, int64_t n) {
    const int helpers = capture_copy_helpers();
    if (!helpers || n < 128) { whole.i0 = 0, whole.i1 = n; return copy_part(whole); }
    const int k = helpers + 1;
    int left = k - 1;
    auto part = [&](int i) {
        CopyPart w = whole;
        w.i0 = n * i / k, w.i1 = n * (i + 1) / k, w.left = &left;
        return w;
    };
    {
        std::lock_guard lk(copy_helpers.mu);
        if (!copy_helpers.started) {
            copy_helpers.started = true;
            for (int i = 0; i < helpers; i++) thread_stack::thread(copy_helper_main).detach();
        }
        for (int i = 1; i < k; i++) copy_helpers.parts.push_back(part(i));
    }
    copy_helpers.cv.notify_all();
    copy_part(part(0));
    std::unique_lock lk(copy_helpers.mu);
    for (;;) {
        auto it = std::find_if(copy_helpers.parts.begin(), copy_helpers.parts.end(), [&](const CopyPart& w) { return w.left == &left; });
        if (it == copy_helpers.parts.end()) break;
        const CopyPart w = *it;
        copy_helpers.parts.erase(it);
        lk.unlock();
        copy_part(w);
        lk.lock();
        --left;
    }
    copy_helpers.done.wait(lk, [&] { return left == 0; });
}
void copy_pages(const uint32_t* pages, int64_t n, uint8_t* out, uint8_t* ok, uint8_t* stage = nullptr, const int32_t* sidx = nullptr) {   // (one capture at a time: submit_order_mu)
    CopyPart w{pages, 0, n, out, ok};
    w.stage = stage, w.sidx = sidx;
    copy_split(w, n);
}
/// (longshot) n 4 KB copies on the capture's copy helpers too: the texture shadow's (take_capture), thousands of pages a submit
/// for the game's game thread, which copied them one after another
void copy_pairs(const CopyPair* pairs, int64_t n) {
    CopyPart w{nullptr, 0, n, nullptr, nullptr};
    w.pairs = pairs;
    copy_split(w, n);
}

/// (longshot, RX_VK_CAP_READY) The capture buffers in the last 600 presents: made at a capture (and their pages' touch there),
/// made ahead, taken from the spares, let go; and the spares now (the render thread, every 600 presents).
/// The oldest arena free covers frees completed in the interval and those still pending.
void memory_capture_buffers_log() {
    if (!capture_on()) return;
    const int64_t made = capb_inline.exchange(0), made_b = capb_inline_bytes.exchange(0), ahead = capb_ahead.exchange(0),
                  ahead_b = capb_ahead_bytes.exchange(0), taken = capb_spare_taken.exchange(0), gone = capb_let_go.exchange(0),
                  gone_b = capb_let_go_bytes.exchange(0), touch_us = capb_touch_us.exchange(0),
                  longest_us = capb_touch_longest_us.exchange(0);
    size_t small = 0, large = 0;
    uint64_t small_b = 0, large_b = 0;
    {
        std::lock_guard lk(cap_free_mu);
        for (const FreeBuf& f : cap_free) (f.size >= (32ull << 20) ? large : small)++, (f.size >= (32ull << 20) ? large_b : small_b) += f.size;
    }
    uint64_t arena_b = 0, arena_used = 0;
    int arena_blocks = 0;
    cap_arena_usage(&arena_b, &arena_used, &arena_blocks);
    uint64_t arena_pending_peak;
    double arena_oldest_ms;
    {
        std::lock_guard lk(cap_gone_mu);
        arena_pending_peak = cap_gone_arena_peak_bytes;
        cap_gone_arena_peak_bytes = cap_gone_arena_bytes;
        auto age = cap_gone_arena_peak_age;
        if (cap_gone_arena_bytes) age = std::max(age, CapGoneClock::now() - cap_gone_arena_oldest);
        arena_oldest_ms = std::chrono::duration<double, std::milli>(age).count();
        cap_gone_arena_peak_age = {};
    }
    logf("vk: capture buffers (600 presents): %lld in the arena and %lld back to it (%d blocks, %.0f of %.0f MB in use, %.0f MB given "
         "back under memory pressure so far, peak pending arena bytes %llu, oldest queued arena free %.3f ms); "
         "%lld made at a capture (%.0f MB; their pages touched there in %.1f ms, the longest "
         "%.1f), %lld made ahead (%.0f MB), %lld from the spares, %lld let go (%.0f MB); spares %zu under 32 MB (%.0f MB), %zu "
         "larger (%.0f MB) (RX_VK_CAP_READY %s, RX_VK_CAP_ARENA_MB %llu)",
         (long long)capb_arena_made.exchange(0), (long long)capb_arena_back.exchange(0), arena_blocks, arena_used / 1048576.0,
         arena_b / 1048576.0, capb_arena_given_back.load() / 1048576.0, (unsigned long long)arena_pending_peak, arena_oldest_ms,
         (long long)made, made_b / 1048576.0, touch_us / 1000.0, longest_us / 1000.0, (long long)ahead,
         ahead_b / 1048576.0, (long long)taken, (long long)gone, gone_b / 1048576.0, small, small_b / 1048576.0, large,
         large_b / 1048576.0, cap_ready_on() ? "on" : "off", (unsigned long long)(cap_arena_bytes_wanted() >> 20));
}
std::unique_ptr<Capture> capture_make(bool moves = false);
void shadow_free(Pool& p);
void shadow_forget(Pool& p, uint64_t at, uint64_t len);   // (the write-back's diff, below: a range its shadow no longer knows)
namespace {
void capture_queue(std::unique_ptr<Capture> c) {
    // (RX_VK_MEM_CHECK: numbered as it is queued; the callers queue their captures and their jobs under one lock)
    if (mem_check_on()) mem_check_made_seq = c ? (c->check_seq = mem_checker().capture_made()) : 0;
    if (!c) return;
    const uint64_t made = c->begun;
    {
        std::lock_guard lk(cap_mu);
        captures.push_back(std::move(c));
    }
    scanned_queued(made);
}
}
void memory_capture_submit() {
#ifdef TRACY_ENABLE
    HT_SCOPE("memory_capture_submit");
#endif
    capture_queue(capture_make());
}
/// (RX_VK_TEX_MOVES) The line's capture: the marks on the pages of the moves alone, every other left to the next submit's. Taken here
/// too, the few pages late at nearly every capture (the GPU writes them back each frame) were in two captures with no recording
/// between them: the first one's fix was not recorded yet, and the second waited for the GPU, ~3 ms twice a round on the render thread
void memory_capture_moves() {
#ifdef TRACY_ENABLE
    HT_SCOPE("memory_capture_moves");
#endif
    capture_queue(capture_make(true));
}
namespace {
/// (capture_make, the game's thread) The pages the CPU wrote in the captured ranges since they were last taken, their
/// marks cleared; not while the replay's collection is marking some of them again (collect_mu)
int64_t capture_scan(const std::vector<std::pair<uint64_t, uint64_t>>& ranges, uint32_t** pages, uint64_t made = 0, bool moves = false) {
    if (!host->collect_written_in) return 0;
    std::lock_guard lk(collect_mu);
    if (!moves) {   // (the line's scan is no submission's: what the last one's says of the marks still holds)
        scan_since_collect = true;
        if (ranges != scanned_ranges) scanned_ranges = ranges;
    }
    if (ranges.empty()) return 0;
    const int64_t n = host->collect_written_in(reinterpret_cast<const uint64_t(*)[2]>(ranges.data()), (int)ranges.size(), pages);
    for (int64_t i = 0; i < n; i++) (*pages)[i] &= ~kOlderMark;
    move_watches.taken(*pages, n);
    // (longshot) the marks taken, the capture not queued yet: its pages where a widening's read and a write-back look
    if (made && n > 0) {
        std::vector<uint32_t> taken(*pages, *pages + n);
        std::lock_guard sk(scanned_mu);
        scanned_unqueued.emplace_back(made, std::move(taken));
    }
    return n;
}
/// (longshot) RX_VK_LATE_BY_PART=0: a capture's page is late while the SUBMISSION that last wrote it back is not done, as before.
/// On: only while the PART of it that recorded that write-back is not (late_replay::landed_by_part). With Skip Upscaler Wait
/// on, the game's next submits come while the frame before's upscale and HUD are still on the GPU: by its submission, a page
/// written back early in that frame was late at nearly every capture, and each one took a stamp block (64 MB at most) or a
/// wait for the frame before's whole submission, upscale included, on the replay's thread. Asked at the three places a page
/// is judged late: the capture (capture_make), the take (capture_late_at_replay), the fix's build (late_fix_build)
bool late_by_part_on() {
    static const bool on = env_on_or("RX_VK_LATE_BY_PART", 1);
    return on;
}
/// A page's newest write-back is in guest memory by its part, the timeline's counter at `reached` (wb_pages_mu held)
bool late_landed_by_part(uint64_t page, uint64_t done, uint64_t reached) {
    const uint64_t pv = wb_pages.get(page), direct = wb_direct.get(page);
    if (!reached || pv <= done || direct > done) return false;   // (no lookup where the answer is no anyway)
    return late_replay::landed_by_part(pv, direct, done, vk_part_seq(wb_parts.get(page)), reached);
}
/// (longshot) Whether a copy of a page made at the GPU's progress `done` (and `reached`, the recordings' part) has every
/// write-back of the page in it: one done after it changes the page's bytes in guest memory, the GPU's and older than its
/// mirror's, and a later copy's bytes that differ from it are not all the CPU's (take_capture's comparison, u8_captured:
/// BeanBot's F9 on #3614). So do the GPU's writes in place past 1 MiB (u8_big_direct), and the replay's own on the CPU after
/// `replay_seq` (u8_replay_written). pools_mu held; takes wb_pages_mu (note_direct_write's order)
bool u8_baseline_holds_writebacks(uint64_t page, uint64_t done, uint64_t reached, uint64_t replay_seq) {
    if (replay_seq < u8_replay_floor) return false;
    if (const auto r = u8_replay_written.find((uint32_t)page); r != u8_replay_written.end() && r->second > replay_seq) return false;
    if (u8_big_direct_floor > done) return false;
    for (const auto& w : u8_big_direct)
        if (w.value > done && page >= w.lo >> 12 && page <= (w.hi - 1) >> 12) return false;
    std::lock_guard lk(wb_pages_mu);
    return wb_pages.get(page) <= done || late_landed_by_part(page, done, reached);
}
}
/// (the pages the CPU wrote since the last capture, copied now: a submit's capture, or memory_capture_now's)
uint64_t memory_captures_begun() { return captures_begun.load(std::memory_order_acquire); }
/// moves: only the places of the moves (memory_capture_moves). It says nothing of the game's other writes, so memory_captures_begun does
/// not count it, and its key in scanned_unqueued is one no counted capture has
std::unique_ptr<Capture> capture_make(bool moves) {
#ifdef TRACY_ENABLE
    HT_SCOPE("capture_make");
#endif
    if (!capture_on()) return nullptr;
    // (before the written pages are collected: memory_captures_begun)
    static std::atomic<uint64_t> moves_begun{1ull << 63};
    const uint64_t begun = (moves ? moves_begun : captures_begun).fetch_add(1, std::memory_order_release) + 1;
    const auto t0 = std::chrono::steady_clock::now();
    std::unique_ptr<Capture> c;
    {
        std::lock_guard lk(cap_mu);
        if (!spare.empty()) c = std::move(spare.back()), spare.pop_back();
    }
    if (!c) c = std::make_unique<Capture>();
    c->pages.clear(), c->copied.clear(), c->slots.clear(), c->nbytes = 0, c->late.clear(), c->late_pv.clear(), c->late_value = 0,
    c->late_done = 0, c->late_reached = 0;
    c->replay_seq = u8_replay_write_seq.load(std::memory_order_acquire);
    c->late_new.clear();
    if (c->map) cap_buf_free(c->buffer, c->alloc, c->map, c->bsize, false, mirror_on()), c->buffer = VK_NULL_HANDLE, c->map = nullptr;
    stage_put(*c);
    // (only the pools mirrored in VRAM, the ones the mirrors are filled from, and only their part of the write marks:
    // every written page was taken at first (hundreds of MB a submit where the game streams its world), and the whole
    // collection, over every GPU range, is ~20 ms: 4 of them a frame on the game's thread made it crawl. The replay's
    // collection takes the rest, as before)
    // (the list the replay publishes when it makes mirrors: pools_mu here waited ~40 ms a submit for the replay)
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> mirrored;
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> texr;   // (tex_cap_ranges, sorted and merged: the staged pages)
    {   // (and the texture storage the replay uploads from: see "texture storage in the capture"; and the small pools)
        std::lock_guard lk(cap_ranges_mu);
        captures_made++;
        refresh_pool_ranges_locked();
        static thread_local uint64_t ver = 0;
        if (ver != cap_ranges_ver) {   // (the three lists overlap: their union, sorted, once each time one changes)
            ver = cap_ranges_ver;
            std::vector<std::pair<uint64_t, uint64_t>> all = cap_ranges;
            all.insert(all.end(), tex_cap_ranges.begin(), tex_cap_ranges.end());
            all.insert(all.end(), pool_cap_ranges.begin(), pool_cap_ranges.end());
            std::sort(all.begin(), all.end());
            mirrored.clear();
            for (const auto& r : all) {
                if (!mirrored.empty() && r.first <= mirrored.back().second)
                    mirrored.back().second = std::max(mirrored.back().second, r.second);
                else
                    mirrored.push_back(r);
            }
            texr = tex_cap_ranges;
            std::sort(texr.begin(), texr.end());
            size_t m = 0;
            for (const auto& r : texr) {
                if (m && r.first <= texr[m - 1].second) texr[m - 1].second = std::max(texr[m - 1].second, r.second);
                else texr[m++] = r;
            }
            texr.resize(m);
        }
    }
    captures_seen.store(true, std::memory_order_relaxed);
    const auto t_lock = std::chrono::steady_clock::now();
    uint32_t* pages = nullptr;
    c->begun = begun;
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> on_moves;
    if (moves) {
        static thread_local std::vector<tex_move::Range> places;
        memory_moves_places(places);
        tex_move::on_pages_of(mirrored, places, on_moves);
    }
    const int64_t n = capture_scan(moves ? on_moves : mirrored, &pages, begun, moves);
    if (n > 0) early_check_cpu_pages(pages, n, false, 0);   // (RX_VK_LOG_EARLY_CHECK: the CPU's writes)
    const auto t_scan = std::chrono::steady_clock::now();
    // (longshot) A page the CPU wrote that a submission still on the GPU writes back: the copy waits for that write-back.
    // The game's exposure meter page is written by both: the GPU adds the frame's light into it and the CPU sets the sums back to
    // 0 and fills in the rest. The CPU runs a frame ahead, and a copy taken before the write-back had landed had the GPU's
    // words from the frame before; the mirror sync of the page put them back over the GPU's newer ones, and the exposure
    // stepped for a frame (one-frame flashes, 40-120 a minute in Kokiri Forest). Only the copies of such pages wait, for the
    // last submission writing them back: not every frame's present. That wait held the game's thread (~8% of its time at a
// ~2150-draw scene), so those pages are copied again by the replay, before it uses this capture, once the submission is
// done: the replay waits instead, while the game goes on. RX_VK_CAPTURE_WAIT=1: the game's thread waits, 0: no wait
    if (n > 0) {
        static const int cap_wait = getenv("RX_VK_CAPTURE_WAIT") ? atoi(getenv("RX_VK_CAPTURE_WAIT")) : 2;
        uint64_t v = 0;
        if (cap_wait) {
            const uint64_t done = vk_timeline_completed();
            c->late_done = done;
            // (RX_VK_LATE_BY_PART: the recordings' timeline, read before the pages are copied below: a part done by it has its
            // write-backs in guest memory, and so in the copy)
            c->late_reached = late_by_part_on() ? vk_parts_reached() : 0;
            std::lock_guard lk(wb_pages_mu);
            if (!wb_pages.empty())
                for (int64_t i = 0; i < n; i++) {
                    const uint64_t pv = wb_pages.get(pages[i]);
                    if (pv > done && !late_landed_by_part(pages[i], done, c->late_reached)) {
                        v = std::max(v, pv);
                        if (cap_wait == 2) c->late.push_back((uint32_t)i), c->late_pv.push_back(pv);
                    }
                }
        }
        if (v && cap_wait == 2) c->late_value = v;
        else if (v) vk_timeline_wait(v);
    }
    if (n > 0) {
        c->pages.assign(pages, pages + n);
        if ((uint64_t)n * 4096 <= (256ull << 20) &&   // (a load writes more: those are read later, as before)
            cap_buf_get((uint64_t)n * 4096, c->buffer, c->alloc, c->map, c->bsize)) {
            static thread_local std::vector<uint8_t> ok;
            ok.assign((size_t)n, 0);
            // (shadow staging: the pages in the texture ranges are also copied into c->stage, from guest memory first and the buffer
            // from there. Not the late pages: take_capture copies those again into the buffer after the GPU wait, so the buffer is
            // where their newer bytes are, and they stay unstaged (sidx -1: the shadow reads them from the buffer; a few a take))
            // (only where the capture buffer is not cached memory: a cached one the shadow reads as fast as the staging, and the
            // extra copy would be the game thread's for nothing)
            c->buf_cached = host_cached(c->alloc);
            if (!texr.empty() && !c->buf_cached) {
                c->sidx.assign((size_t)n, -1);
                int32_t tn = 0;
                size_t lj = 0;
                RangeWalk in_texr{texr};   // (pages in address order: collect_in over `mirrored`)
                for (int64_t i = 0; i < n; i++) {
                    while (lj < c->late.size() && c->late[lj] < (uint32_t)i) lj++;
                    if (lj < c->late.size() && c->late[lj] == (uint32_t)i) continue;
                    const uint64_t g = (uint64_t)pages[i] << kPageShift;
                    if (in_texr.in(g)) c->sidx[(size_t)i] = tn++;
                }
                if (!tn || !stage_get(*c, (size_t)tn * 4096)) c->sidx.clear();
            }
            copy_pages(pages, n, (uint8_t*)c->map, ok.data(), c->sidx.empty() ? nullptr : c->stage.get(),
                       c->sidx.empty() ? nullptr : c->sidx.data());
            for (int64_t i = 0; i < n; i++)
                if (ok[i]) c->copied.push_back(pages[i]), c->slots.push_back((uint32_t)i);
            c->nbytes = (size_t)n * 4096;
            flush_mapped(c->alloc, c->nbytes);
        }
    }
    if (pages) host->free_pages(pages);
    {   // (what it cost, every 600 submits)
        static int64_t subs, written, copied;
        static double ms, ms_lock, ms_scan;
        static uint64_t span;
        subs++, written += n > 0 ? n : 0, copied += (int64_t)c->copied.size();
        const auto now = std::chrono::steady_clock::now();
        ms += std::chrono::duration<double, std::milli>(now - t0).count();
        ms_lock += std::chrono::duration<double, std::milli>(t_lock - t0).count();
        ms_scan += std::chrono::duration<double, std::milli>(t_scan - t_lock).count();
        if (subs % 600 == 0) {
            span = 0;
            for (const auto& r : mirrored) span += r.second - r.first;
            logf("vk: capture: a submit %.2f ms (lock %.2f, scan %.2f over %zu ranges, %llu MB), %.0f pages written, %.0f "
                 "copied (%.1f MB)", ms / 600, ms_lock / 600, ms_scan / 600, mirrored.size(),
                 (unsigned long long)(span >> 20), written / 600.0, copied / 600.0, copied * 4096.0 / 600 / 1048576);
            ms = ms_lock = ms_scan = 0, written = copied = 0;
        }
    }
    return c;
}

/// The ranges the captures take (the mirrored pools, the texture storage, the small pools): their union, sorted and
/// merged, as of now; empty while no capture was made (memory_collect_written: a page in them written after its
/// submit's capture is left for the next capture). Built again only when one of the three lists changed, as
/// capture_make keeps its own union; the reference is the calling thread's until its next call
const std::vector<std::pair<uint64_t, uint64_t>>& capture_ranges_merged() {
    static const std::vector<std::pair<uint64_t, uint64_t>> none;
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> merged;
    static thread_local uint64_t ver = ~uint64_t(0);
    // (no capture is ever made without the replay thread (RX_VK_ASYNC=0): the mirrored pools' writes were left for one
    // that never came, and the pools kept their first contents: a grey world)
    if (!capture_on() || !captures_seen.load(std::memory_order_relaxed)) return none;
    std::lock_guard lk(cap_ranges_mu);
    refresh_pool_ranges_locked();   // (a pool made since the last capture: the next one takes its pages, not this)
    if (ver != cap_ranges_ver) {
        ver = cap_ranges_ver;
        std::vector<std::pair<uint64_t, uint64_t>> all = cap_ranges;
        all.insert(all.end(), tex_cap_ranges.begin(), tex_cap_ranges.end());
        all.insert(all.end(), pool_cap_ranges.begin(), pool_cap_ranges.end());
        std::sort(all.begin(), all.end());
        merged.clear();
        for (const auto& r : all) {
            if (!merged.empty() && r.first <= merged.back().second)
                merged.back().second = std::max(merged.back().second, r.second);
            else
                merged.push_back(r);
        }
    }
    return merged;
}
// (longshot) see vk_internal.h. Raised where a recording gets a read of guest memory itself, at the GPU's time: a pool
// bound with no mirror (gpu_buffer_bind), a mirror's dirty pages no capture holds (mirror_sync), a mirror's first copy,
// and the pool handed out whole (gpu_buffer: a large texture unswizzled on the GPU, a texel buffer's view). With all
// pools mirrored and captured (the usual case on a card with room) it stays 0. outside: a binding made outside a
// recording's uploads belongs to no part begun yet: counted for the next one, so every part begun so far is older.
// Two reads of guest memory at the GPU's time are not noted:
//  - memory_rb_refresh's copies of the readback pages into their mirrors, in every part's uploads. They are how a write
//    of the CPU's to a page it reads back reaches the mirror at all, so a part after the readback's taking that write is
//    what they are for (and what the console's one memory does); a part that writes such a page again has it noted with
//    its own part, which the read then waits for. Noted, they would be in every part and no read would ever wait for
//    less than its whole submission. What they do carry along is whatever else shares a 4 KB page with a readback range;
//  - the shaders' own pointers into a pool that was never bound and so has no mirror (the page table's entry is the
//    pool's own address): no call of ours is made for those reads.
namespace {
std::atomic<uint64_t> mem_rec_part{0}, mem_in_place_part{0};
uint64_t rec_part() { return mem_rec_part.load(std::memory_order_relaxed); }
void note_in_place_read(bool outside = false) {
    const uint64_t part = rec_part() + (outside ? 1 : 0);
    // (every buffer bind with no mirror: a relaxed look, the raise only when this part is newer. A lone counter, no data
    // published through it)
    uint64_t seen = mem_in_place_part.load(std::memory_order_relaxed);
    while (seen < part &&
           !mem_in_place_part.compare_exchange_weak(seen, part, std::memory_order_release, std::memory_order_relaxed)) {}
}
} // namespace
void memory_recording_part(uint64_t part) { mem_rec_part.store(part); }
uint64_t memory_in_place_part() { return mem_in_place_part.load(); }

// ---- (longshot) Who wrote a page the CPU reads back, as the replay records: RX_VK_READBACK_EARLY and RX_VK_LOG_RB_WRITERS ----
// (vk_internal.h) The writer the replay is recording now (its thread's: memory_writer_note) and its draws and dispatches counted.
//  - RX_VK_READBACK_EARLY: the guest ranges whose reads waited for a write-back (memory_rb_waited, at most kEarlyRanges, the
//    oldest let go first), and for each of their pages the last write in place (no mirror: the Steam Deck's every page): its
//    submission and the part it was recorded in (early_in_place_write, from note_direct_write, whatever its size). A read of
//    such a range then waits for that part (memory_in_place_writer_part), and a write to it by a draw, a dispatch, a copy or a
//    clear asks for its part to end right after it (memory_split_wanted).
//  - RX_VK_LOG_RB_WRITERS (diagnostics, through wb_pages_note's hook): each page's first and last writer in its newest
//    submission (memory_rb_writers).
namespace {
thread_local uint32_t wr_what = 0;
thread_local uint64_t wr_key = 0;
std::atomic<uint64_t> wr_work{0};
bool mirror_on();   // (below: the buffer pools' VRAM mirror, which readback_early_on's default asks)
struct PageWriters { RbWriter first, last; };
std::unordered_map<uint64_t, PageWriters> page_writers;
constexpr size_t kEarlyRanges = 64;
struct EarlyPage { uint64_t value = 0, part = 0; };
std::deque<std::pair<uint64_t, uint64_t>> early_ranges;   // (wb_pages_mu)
std::unordered_map<uint64_t, EarlyPage> early_pages;       // (wb_pages_mu)
std::atomic<bool> early_any{false}, split_wanted{false};
void rb_page_note(uint64_t lo, uint64_t hi, uint64_t value, uint64_t part) {   // (wb_pages_mu held)
    if (!rb_writers_on()) return;
    RbWriter w;
    w.value = value, w.part = part ? part : rec_part();
    w.work = wr_work.load(std::memory_order_relaxed), w.key = wr_key, w.what = wr_what;
    if (part) w.what = kRbWriterWb, w.key = 0;   // (a mirror's write-back at its part's end: when the CPU can have it)
    if (page_writers.size() > (1u << 20)) page_writers.clear();   // (a diagnostic's memory, bounded)
    for (uint64_t p = lo >> kPageShift; p <= (hi - 1) >> kPageShift; p++) {
        PageWriters& pw = page_writers[p];
        if (pw.last.value != value) pw.first = w;
        pw.last = w;
    }
}
} // namespace
bool rb_writers_on() {
    static const bool on = env_on("RX_VK_LOG_RB_WRITERS");
    return on;
}
/// RX_VK_READBACK_EARLY (vk_replay.cpp's invalidate): a read of pages written in place waits for their writer's part. On by
/// default where the pools have no mirror (readback_early.h), =0 off.
/// Not with the render thread (readback_early.h: the rule and its numbers)
bool readback_early_on() {
    static const bool on = [] {
        readback_early::Facts f;
        f.env = getenv("RX_VK_READBACK_EARLY");
        f.render_thread = replay_render_thread_on(), f.mirrors = mirror_on();
        const readback_early::Why w = readback_early::choose(f);
        if (w == readback_early::OFF_RENDER_THREAD)
            logf("vk: RX_VK_READBACK_EARLY left off: the render thread is on (RX_VK_ASYNC, Threaded rendering), which it was not "
                 "measured with; reads of GPU results wait for their whole submission");
        else if (w == readback_early::ON_SWITCH)
            logf("vk: reads of GPU results written in place wait for their writer's part (RX_VK_READBACK_EARLY)");
        else if (w == readback_early::ON_DEFAULT)
            logf("vk: reads of GPU results written in place wait for their writer's part (the default without mirrors; "
                 "RX_VK_READBACK_EARLY=0: off)");
        return readback_early::on(w);
    }();
    return on;
}
void memory_writer_note(uint32_t what, uint64_t key) {
    if (!rb_writers_on() && !readback_early_on()) return;
    wr_what = what, wr_key = key;
    static const bool hooked = [] {
        if (!rb_writers_on()) return false;
        std::lock_guard lk(wb_pages_mu);
        wb_writers_hook = rb_page_note;
        return true;
    }();
    (void)hooked;
}
void memory_writer_key(uint64_t key) {
    if (rb_writers_on()) wr_key = key;
}
void memory_count_work() {
    if (rb_writers_on()) wr_work.fetch_add(1, std::memory_order_relaxed);
}
uint64_t memory_work_count() { return wr_work.load(std::memory_order_relaxed); }
/// (RX_VK_READBACK_EARLY) a GPU write in place of [lo, hi) in the submission value, recorded now: each page of it that a range
/// whose read waited reaches keeps it, whichever bytes of the page it writes (a read of the page's other bytes, or a range widened
/// over them later, must not take an earlier part of the same submission: memory_in_place_writer_part), and a write of those
/// ranges' bytes by anything but the uniform updates (written at their part's end already) asks for its part to end after it
thread_local int ec_kind = 0;   // (RX_VK_LOG_EARLY_CHECK: 2 while memory_note_gpu_write notes a bare or wide storage range)
void early_in_place_write(uint64_t lo, uint64_t hi, uint64_t value) {
    if (!readback_early_on() || hi <= lo || !early_any.load(std::memory_order_relaxed)) return;
    const uint64_t part = rec_part();
    early_check_gpu_write(lo, hi, value, part, ec_kind ? ec_kind : hi - lo > (1u << 20) ? 1 : 0);   // (RX_VK_LOG_EARLY_CHECK)
    constexpr uint64_t kPageMask = (1ull << kPageShift) - 1;
    bool hit = false;
    {
        std::lock_guard lk(wb_pages_mu);
        for (const auto& [a, b] : early_ranges) {
            const uint64_t x = std::max(a & ~kPageMask, lo), y = std::min(((b - 1) | kPageMask) + 1, hi);
            if (x >= y) continue;
            hit = hit || std::max(a, lo) < std::min(b, hi);
            for (uint64_t pg = x >> kPageShift; pg <= (y - 1) >> kPageShift; pg++) early_pages[pg] = {value, part};
        }
    }
    if (hit && wr_what != kRbWriterUb) split_wanted.store(true, std::memory_order_relaxed);
}
uint64_t memory_in_place_writer_part(uint64_t guest, uint64_t size, uint64_t whole) {
    if (!size || !whole || !readback_early_on()) return 0;
    std::lock_guard lk(wb_pages_mu);
    uint64_t part = 0;
    // (every page of the range that whole's submission wrote in place, as memory_writeback_value found it, must have that write
    // seen here: one written before its range's read waited (a range widened since, or a page tracked later) has no part known,
    // and the read waits for the whole submission, as before. The pages an older submission wrote are done with any part of
    // this one: the recordings' timeline is in order. A mirror's pages: the caller's part)
    // (a write over 1 MiB is noted in early_pages but not in wb_pages (note_direct_write): its page's early entry counts even where
    // wb_pages names an older submission, or a later part of the same submission is missed. zeldaootr's review of
    // https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/303, finding 1)
    for (uint64_t pg = guest >> kPageShift; pg <= (guest + size - 1) >> kPageShift; pg++) {
        const auto it = early_pages.find(pg);
        if (it != early_pages.end() && it->second.value == whole) { part = std::max(part, it->second.part); continue; }
        if (wb_pages.get(pg) == whole && !wb_parts.get(pg)) return 0;
    }
    return part;
}
void memory_rb_waited(uint64_t guest, uint64_t size) {
    if (!size || !readback_early_on()) return;
    const uint64_t lo = guest, hi = guest + size;
    std::lock_guard lk(wb_pages_mu);
    for (const auto& [a, b] : early_ranges)
        if (a <= lo && hi <= b) return;
    early_ranges.push_back({lo, hi});
    if (early_ranges.size() > kEarlyRanges) {
        const auto [a, b] = early_ranges.front();
        early_ranges.pop_front();
        for (uint64_t pg = a >> kPageShift; pg <= (b - 1) >> kPageShift; pg++) {
            bool kept = false;
            for (const auto& [c, d] : early_ranges) kept = kept || (pg >= (c >> kPageShift) && pg <= ((d - 1) >> kPageShift));
            if (!kept) early_pages.erase(pg);
        }
    }
    early_any.store(true, std::memory_order_relaxed);
}
bool memory_rb_waited_range(uint64_t guest, uint64_t size) {
    if (!size || !readback_early_on() || !early_any.load(std::memory_order_relaxed)) return false;
    std::lock_guard lk(wb_pages_mu);
    for (const auto& [a, b] : early_ranges)
        if (a < guest + size && guest < b) return true;
    return false;
}
bool memory_split_wanted() {   // (asked at every op the replay records: a load, the exchange only when one was asked for)
    return split_wanted.load(std::memory_order_relaxed) && split_wanted.exchange(false, std::memory_order_relaxed);
}
bool memory_readback_early_active() { return early_any.load(std::memory_order_relaxed); }
/// (RX_VK_LOG_RB_WRITERS) the writers of a range's pages in the newest submission any of them was written in: the earliest first
/// writer and the latest last one (by part, then by draw count), and how many of its pages that submission wrote
bool memory_rb_writers(uint64_t guest, uint64_t size, RbWriter& first, RbWriter& last, int* pages) {
    first = last = RbWriter{};
    if (pages) *pages = 0;
    if (!size || !rb_writers_on()) return false;
    std::lock_guard lk(wb_pages_mu);
    const uint64_t lo = guest >> kPageShift, hi = (guest + size - 1) >> kPageShift;
    uint64_t newest = 0;
    for (uint64_t p = lo; p <= hi; p++)
        if (auto it = page_writers.find(p); it != page_writers.end()) newest = std::max(newest, it->second.last.value);
    if (!newest) return false;
    const auto later = [](const RbWriter& a, const RbWriter& b) { return a.part != b.part ? a.part > b.part : a.work > b.work; };
    bool any = false;
    for (uint64_t p = lo; p <= hi; p++) {
        auto it = page_writers.find(p);
        if (it == page_writers.end() || it->second.last.value != newest) continue;
        if (pages) (*pages)++;
        if (!any || later(first, it->second.first)) first = it->second.first;
        if (!any || later(it->second.last, last)) last = it->second.last;
        any = true;
    }
    return any;
}
// (longshot) the newest recording value so far: a held submission resumed later (resume_queue) records with its own, older value
uint64_t mem_rec_high = 0;
// (longshot) the newest value up to which every submission is replayed whole: a queue stopped at an event wait holds it back
// while other queues record on (vk_replay.cpp's signaled; import_dead.h)
uint64_t mem_replayed = 0;
void memory_replayed_through(uint64_t value) {
    if (value > mem_replayed) mem_replayed = value;
}
void memory_recording_value(uint64_t value, uint64_t completed) {
    mem_rec_value = value;
    if (value > mem_rec_high) mem_rec_high = value;
    if (completed > mem_completed) mem_completed = completed;
}
/// (longshot, RX_VK_FRAME_TRACE) The time the replay has waited for the GPU in take_capture, for the pages a submission still
/// on the GPU writes back: part of the trace's memsync_ms, and the part that is a wait. Frames of 36-201 ms of memory sync in a
/// played session could not be told from a slow copy
std::atomic<int64_t> st_late_wait_ns{0};
int64_t memory_late_wait_ns() { return st_late_wait_ns.load(std::memory_order_relaxed); }
// ---- the late pages' fix (longshot, 2026-11-13) ----
// A capture's page that a submission still on the GPU writes back is late (capture_make). Waiting for that submission and
// copying those pages again from guest memory (RX_VK_CAPTURE_WAIT=2) costs ~5 ms of a frame (~190 late pages a capture,
// the wait most of a frame's memory sync), for what is almost always nothing: a page rarely changes while it waits. So
// the late pages are copied again with no wait, and a small pass (shaders/late_fix.comp), recorded in
// the uploads before anything copies out of the capture's buffer on the GPU, writes into that copy the words the write-backs
// still running wrote to guest memory: the wait's copy, word by word. Which words: the diff pass's stamps (a uint a word, the
// submission's value, in 64 KB blocks made where late pages are found, 64 MB at most, counting for one shadow and for the
// write-backs recorded after the block was filled); their values: the pool's write-back shadow, which holds what each
// write-back wrote. (Not the mirror: the GPU writes some of it through pointers no written binding covers, words no
// write-back ever puts in guest memory: a newer float, or scratch.) Every reader of the buffer on the GPU (mirror_sync,
// mirror_make) then reads what the wait gave. The other readers: the texture shadow forgets a fixed page (textures read
// it from guest memory, as any page with no copy); a read of one on the CPU (memory_read_as_submitted: none measured) waits
// and copies it again, and its fix is dropped. Pages written back whole (a pool with no shadow) take their
// words from a 4 KB snapshot each whole copy also writes (from the second time the page is late); a pool of 16 MB or less
// is given a shadow instead. A capture waits when any of its late pages was written in place by the GPU, has no
// stamps or snapshot yet (the first time it is found), or is late for an earlier capture whose fix is not recorded yet.
// RX_VK_LATE_FIX=0: the wait
namespace {
bool late_fix_on() {
    static const bool on = [] {   // (on unless an off value: env_value_off)
        const char* e = getenv("RX_VK_LATE_FIX");
        return !e || !env_value_off(e);
    }();
    return on;
}
} // namespace
// (longshot) The late pages' fix (see take_capture) needs to know what wrote a late page back: the diff pass (its stamps say
// which words) or a whole copy (no record of which words: the capture waits). A page late for another write-back (the GPU's
// writes in place, note_direct_write) has neither, and its capture waits, as before. wb_pages_mu
WbPages wb_diff_pages, wb_whole_pages;
enum WbKind { WB_DIFF, WB_WHOLE };
void wb_kind_note(WbKind kind, uint64_t guest_lo, uint64_t guest_hi, uint64_t value) {
    if (!value || guest_hi <= guest_lo || !late_fix_on()) return;
    std::lock_guard lk(wb_pages_mu);
    WbPages& pages = kind == WB_DIFF ? wb_diff_pages : wb_whole_pages;
    for (uint64_t pg = guest_lo >> kPageShift; pg <= (guest_hi - 1) >> kPageShift; pg++) pages.set(pg, value);
}
// (whole copies' page snapshots: a page late for a whole copy gets a 4 KB slot; each whole copy over it from then on also
// copies its part of the page there, in the same command buffer, and its range is kept with the copy's value. pools_mu)
// When the 256 slots are taken, the slots of pages not late for a whole copy in kSnapIdle recordings, with nothing on the GPU
// still writing or reading them, are given back (snap_pages_reclaim); with none such, a new page waits as before
constexpr uint32_t kSnapSlots = 256;
constexpr uint64_t kSnapIdle = 1024;   // (recordings)
// (a small pool, 16 MB or less, whose late page was written back whole: given a shadow at its next write-back, so its pages
// take the diff pass's exact stamps; a whole copy writes words the program never wrote too, older than the CPU's. A pool
// gone leaves the set (late_fix_reap): a new pool at its address starts over. pools_mu)
constexpr uint64_t kLateShadowPoolMax = 16ull << 20;
std::unordered_set<uint64_t> late_shadow_pools;
bool late_shadow_wanted(uint64_t pool_lo) { return !late_shadow_pools.empty() && late_shadow_pools.count(pool_lo); }
struct SnapPage {
    uint32_t slot = 0;
    uint64_t since = 0;   // (the first recording whose whole copies are snapped)
    uint64_t used = 0;    // (the last recording that writes its slot (a whole copy) or reads it (a fix): given back only once done)
    uint64_t late = 0;    // (the recording when a capture last found it late for a whole copy)
    std::vector<std::array<uint64_t, 3>> ranges;   // (lo, hi in the page, the copy's value)
};
std::unordered_map<uint32_t, SnapPage> snap_pages;
std::vector<uint32_t> snap_free;   // (slots given back: snap_pages_reclaim)
VkBuffer snap_buf = VK_NULL_HANDLE;
VmaAllocation snap_alloc = nullptr;
VkDeviceAddress snap_address = 0;
uint32_t snap_used = 0;
void snap_pages_reclaim();
bool snap_page_make(uint32_t pg) {
    if (snap_pages.count(pg)) return false;
    if (snap_used >= kSnapSlots && snap_free.empty()) snap_pages_reclaim();
    if (snap_used >= kSnapSlots && snap_free.empty()) return false;
    if (!snap_buf) {
        if (!create_device_buffer((uint64_t)kSnapSlots * 4096, VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                                                VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, snap_buf, snap_alloc)) {
            snap_buf = VK_NULL_HANDLE, snap_alloc = nullptr;
            return false;
        }
        VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
        da.buffer = snap_buf;
        snap_address = vkGetBufferDeviceAddress(dev.device, &da);
    }
    SnapPage s;
    if (!snap_free.empty()) s.slot = snap_free.back(), snap_free.pop_back();   // (no range of it kept: the old page's words are never read)
    else s.slot = snap_used++;
    s.since = mem_rec_value + 1, s.late = mem_rec_value;
    snap_pages.emplace(pg, std::move(s));
    return true;
}
// (pools_mu held) a whole copy of [off, off + size) of the pool, just recorded into cmd: the snapped pages' parts copied too
void late_snap_whole(VkCommandBuffer cmd, const Pool& p, uint64_t off, uint64_t size) {
    if (snap_pages.empty() || !size || !p.mirror || !snap_buf) return;
    const uint64_t lo = p.lo + off, hi = lo + size;
    for (uint64_t pg = lo >> kPageShift; pg <= (hi - 1) >> kPageShift; pg++) {
        const auto it = snap_pages.find((uint32_t)pg);
        if (it == snap_pages.end() || mem_rec_value < it->second.since) continue;
        const uint64_t a = std::max(lo, pg << kPageShift), b = std::min(hi, (pg + 1) << kPageShift);
        const VkBufferCopy c{a - p.lo, (uint64_t)it->second.slot * 4096 + (a - (pg << kPageShift)), b - a};
        vkCmdCopyBuffer(cmd, p.mirror, snap_buf, 1, &c);
        it->second.used = std::max(it->second.used, mem_rec_value);
        std::vector<std::array<uint64_t, 3>>& rs = it->second.ranges;   // (the done ones go: else one a whole copy, for good)
        if (rs.size() >= 32) std::erase_if(rs, [](const std::array<uint64_t, 3>& r) { return r[2] <= mem_completed; });
        rs.push_back({a - (pg << kPageShift), b - (pg << kPageShift), mem_rec_value});
    }
}
// (longshot) The shadow follows the mirror's sync: a mirror sync of a pool with a shadow copies the same bytes (a capture's
// page, or guest memory as the GPU gets there) into the shadow, and the next write-back counts those pages as known again
// after forgetting the pages the CPU wrote. Before, such a page was filled again from guest memory at the write-back, with
// the CPU's writes made after the capture: where the GPU wrote nothing the mirror still held the capture's words, which
// differed, and the diff wrote them over the CPU's newer ones (the per-character animation program's output: 0x4800-byte
// bindings written whole by their descriptor, padding the program never stores holding 0x6f6f6f6f, put back over floats the
// CPU had written, every frame). Now the diff writes only what the GPU changed since the sync.
// (longshot) Always-on counts for the late pages' summary line, one for each way a late page's words or a CPU read of them go
// (plain counters, pools_mu held; read and reset with the 600-recording line): reads on the CPU by branch, pages fixed by kind,
// pages a mirror sync copied into a shadow, made known by it, and the ones left unknown because the replay or the collection
// wrote them since (shadow_forgotten_last, set by the write-back's forget: pages the capture did not take)
struct LateStats {
    int64_t rd_fixed = 0, rd_earlier_rec = 0, rd_not_recorded = 0, rd_this_part = 0, fix_diff_pages = 0, fix_whole_pages = 0,
            sync_pages = 0, sync_known = 0, sync_left_unknown = 0;
    int64_t rd_same = 0, rd_same_checked = 0, rd_same_changed = 0;   // (RX_VK_LATE_READ_SAME: reads let go; the check's)
} st_lfx;
std::vector<uint32_t> shadow_forgotten_last;   // (as the forget's lists gave them, in no order: shadow_synced_known walks it)
bool shadow_forgotten_all = false;   // (the forget's lists overflowed: no page synced since is known to equal guest memory)
struct ShadowSynced { uint64_t lo, page; VkBuffer shadow; };
std::vector<ShadowSynced> shadow_synced;   // (synced since the last write-back's forget, into that shadow; pools_mu)
void shadow_sync_copy(VkCommandBuffer up, VkBuffer src, Pool& p, const std::vector<VkBufferCopy>& rs) {
    if (!p.shadow || rs.empty()) return;
    if (shadow_synced.size() > (1u << 20)) {   // (no write-back for very long: those pages are filled from guest memory, as before)
        shadow_synced.clear();
        return;
    }
    // (a sparse shadow: only into its blocks with memory, RX_VK_SHADOW_SPARSE. The pages of the others stay unknown, read from
    // guest memory at the next write-back that writes them back, as with no sync)
    std::vector<VkBufferCopy> in;
    const std::vector<VkBufferCopy>* use = &rs;
    if (p.shadow_sparse) {
        const uint64_t b = p.shadow_req.alignment;
        for (const VkBufferCopy& r : rs)
            for (uint64_t at = r.dstOffset; at < r.dstOffset + r.size;) {
                const uint64_t end = std::min(r.dstOffset + r.size, (at / b + 1) * b);
                if (at / b < p.shadow_blocks.size() && p.shadow_blocks[at / b]) {   // (the piece is in that one block)
                    if (!in.empty() && in.back().dstOffset + in.back().size == at && in.back().srcOffset + in.back().size == r.srcOffset + (at - r.dstOffset))
                        in.back().size += end - at;
                    else
                        in.push_back({r.srcOffset + (at - r.dstOffset), at, end - at});
                }
                at = end;
            }
        if (in.empty()) return;
        use = &in;
    }
    vkCmdCopyBuffer(up, src, p.shadow, (uint32_t)use->size(), use->data());
    for (const VkBufferCopy& r : *use)
        for (uint64_t pg = r.dstOffset >> kPageShift; r.size && pg <= (r.dstOffset + r.size - 1) >> kPageShift; pg++)
            shadow_synced.push_back({p.lo, pg, p.shadow}), st_lfx.sync_pages++;
}
// (after the write-back's forget: the pages synced since, known as the sync left them. Not after a forget whose lists overflowed
// (shadow_written_all: the pages written are not known, so none of the synced ones is), and not the ones the forget has just cleared
// because the replay's own writes or the collection reported them since the capture: guest memory has newer words there than the
// shadow, which holds the capture's. Known, they were not read into the shadow again at the write-back, and the diff pass wrote
// the mirror's words of a span whole over guest memory's newer ones, which the late pages' fix then read as stamped words.
// Left unknown they are read from guest memory at the next write-back that writes the page back)
void shadow_synced_known() {
    if (shadow_synced.empty()) return;
    // (which of the synced pages the forget's list holds. That list is in the order its pages were reported, thousands of
    // them at a write-back, and was sorted at every part's end only to be searched here for these few: with the forget's own
    // sorts, 0.36 ms a frame of the render thread in Castle Town's market. Now the synced pages are the ones sorted, and the
    // list is walked once: each page is asked of a filter of the synced pages' low 12 bits, then searched for among them)
    static thread_local std::vector<uint32_t> want;
    static thread_local std::vector<uint8_t> late;
    const auto page_of = [](const ShadowSynced& s) { return (uint32_t)((s.lo >> kPageShift) + s.page); };
    want.clear();
    for (const ShadowSynced& s : shadow_synced) want.push_back(page_of(s));
    std::sort(want.begin(), want.end());
    want.erase(std::unique(want.begin(), want.end()), want.end());
    late.assign(want.size(), 0);
    if (!shadow_forgotten_all && !shadow_forgotten_last.empty()) {
        uint64_t filter[64]{};
        for (const uint32_t w : want) filter[(w & 4095) >> 6] |= 1ull << (w & 63);
        for (const uint32_t f : shadow_forgotten_last) {
            if (!(filter[(f & 4095) >> 6] >> (f & 63) & 1)) continue;
            const auto at = std::lower_bound(want.begin(), want.end(), f);
            if (at != want.end() && *at == f) late[(size_t)(at - want.begin())] = 1;
        }
    }
    for (const ShadowSynced& s : shadow_synced) {   // (a shadow made since has not had the copy: shadow_synced_freed)
        const auto it = imported.find(s.lo);
        if (it == imported.end() || !it->second.shadow || it->second.shadow != s.shadow) continue;
        std::vector<uint64_t>& known = it->second.shadow_known;
        if ((s.page >> 6) >= known.size()) continue;
        if (shadow_forgotten_all || late[(size_t)(std::lower_bound(want.begin(), want.end(), page_of(s)) - want.begin())]) {
            st_lfx.sync_left_unknown++;
            continue;
        }
        known[s.page >> 6] |= 1ull << (s.page & 63);
        st_lfx.sync_known++;
    }
    shadow_synced.clear();
}
constexpr unsigned kStampShift = 16;   // (a block: 64 KB of guest memory, 64 KB of stamps)
constexpr uint64_t kStampBlock = 1ull << kStampShift, kStampMask = kStampBlock - 1, kStampMax = 64ull << 20;
struct StampBlock {
    VkBuffer buf = VK_NULL_HANDLE;
    VmaAllocation alloc = nullptr;
    VkDeviceAddress address = 0;
    uint64_t pool = 0;                  // (the pool's lo: the stamps say which guest words a write-back of it wrote)
    VkBuffer shadow = VK_NULL_HANDLE;   // (the shadow they are for: the fixes read the words there)
    uint64_t since = 0;                 // (the first recording whose write-backs stamp it; 0 until filled)
    uint64_t page_since[kStampBlock >> kPageShift] = {};   // (a page's own, when later: RX_VK_LATE_STAMPS_RECLAIM, late_fix_emit)
    uint64_t late = 0;                  // (the last recording that found a late page in it, made or stamped it)
};
std::unordered_map<uint64_t, StampBlock> stamp_blocks;   // (guest >> kStampShift; pools_mu)
std::unordered_map<uint64_t, int> stamp_pools;           // (a pool's lo -> its blocks)
std::vector<uint64_t> stamp_unfilled;                    // (made: filled first in the next recording)
struct DeadStamp { VkBuffer buf; VmaAllocation alloc; uint64_t value; bool counted = false; };   // (counted: in stamp_dying)
std::deque<DeadStamp> dead_stamps;
uint64_t stamp_bytes = 0;
uint64_t stamp_dying = 0;   // (the buffers to destroy, not destroyed yet: stamp_room counts them until stamps_reap; RX_VK_LATE_STAMPS_RECLAIM)
void stamp_dead(VkBuffer buf, VmaAllocation alloc, uint64_t value) {   // (destroyed once the recording value is done)
    dead_stamps.push_back({buf, alloc, value, true});
    stamp_dying += kStampBlock;
}
bool stamps_in(const Pool& p) {
    const auto it = stamp_pools.find(p.lo);
    return it != stamp_pools.end() && it->second > 0;
}
bool late_stamps_reclaim_on();   // (below)
// (use: a write-back recorded now stamps it. With RX_VK_LATE_STAMPS_RECLAIM that dates the block, as a late page found
// in it: a capture taken before the write-back is done may merge from its stamps at its take (late_fix_build), so the
// block is not idle for kStampIdle recordings from then, by the newest recording begun, nor let go while such a
// capture is not taken: stamp_taken_done)
uint64_t stamp_address(const Pool& p, uint64_t guest, bool use = false) {   // (0: none, or not filled yet)
    const auto it = stamp_blocks.find(guest >> kStampShift);
    if (it == stamp_blocks.end() || !it->second.since || it->second.pool != p.lo || it->second.shadow != p.shadow) return 0;
    if (use && late_stamps_reclaim_on()) it->second.late = std::max({it->second.late, mem_rec_value, mem_rec_high});
    return it->second.address + (guest & kStampMask);
}
// (RX_VK_LATE_STAMPS_RECLAIM) the blocks let go idle and not made again, by pool and key: each block as it was, its
// buffer and its stamps in it. Only the diff write-back stamps a block (memory_end_submission), and the first one of its
// pages after it went makes it again before it is recorded (stamp_come_back), as stamp_block_make does before then (a
// block made ahead, a late page's own): no write-back of its pages went unstamped in between, so its stamps, since and
// page_since are still right, and it comes back as it was, with no fill. Its buffer is written then by the diff pass
// alone, as a block never let go is while the recordings before are in flight. Kept out of the budget (kStampMax of them
// at most, stamp_blocks_reclaim), their 64 KB kept from other pools' blocks meanwhile (stamp_block_make); another shadow
// of its pool takes the buffer filled again, as a block another shadow finds (late_fix_build). Dropped with its pool or
// its shadow, as main drops the block, its buffer destroyed then as a dead block's once at, the newest recording begun
// when it went, is done (stamp_dead)
struct StampLetGo { StampBlock b; uint64_t at; };
std::unordered_map<uint64_t, std::unordered_map<uint64_t, StampLetGo>> stamp_let_go;   // (pool's lo -> key ->; pools_mu)
size_t stamp_let_go_n = 0;   // (the keys in it)
int64_t st_lf_back, st_lf_back_refused, st_lf_batch_max;   // (blocks made again at a write-back; refused; the most let go at a look)
void stamp_let_go_erase(uint64_t lo, uint64_t key, bool dead = false) {   // (dead: its buffer destroyed, not its block's now)
    const auto pit = stamp_let_go.find(lo);
    if (pit == stamp_let_go.end()) return;
    const auto it = pit->second.find(key);
    if (it == pit->second.end()) return;
    if (dead) stamp_dead(it->second.b.buf, it->second.b.alloc, it->second.at);
    pit->second.erase(it);
    stamp_let_go_n--;
    if (pit->second.empty()) stamp_let_go.erase(pit);
}
// (pools_mu held) the blocks of a pool gone, or whose shadow is gone (its write-backs are whole copies then: no stamps),
// let go once the recordings so far are done (a write-back recorded before may still stamp them)
void stamps_drop_unused() {
    for (auto it = stamp_blocks.begin(); it != stamp_blocks.end();) {
        const auto pi = imported.find(it->second.pool);
        if (pi != imported.end() && pi->second.shadow) { ++it; continue; }
        const bool counted = late_stamps_reclaim_on();   // (in the budget until destroyed, as the idle ones: see stamp_room)
        dead_stamps.push_back({it->second.buf, it->second.alloc, counted ? std::max(mem_rec_value, mem_rec_high) : mem_rec_value,
                               counted});   // (with the switch by the newest recording begun, as stamp_blocks_reclaim's)
        stamp_bytes -= kStampBlock;
        stamp_dying += counted ? kStampBlock : 0;
        if (--stamp_pools[it->second.pool] <= 0) stamp_pools.erase(it->second.pool);
        it = stamp_blocks.erase(it);
    }
    std::erase_if(stamp_let_go, [](const auto& kv) {   // (as main drops such a block: none made again for it)
        const auto pi = imported.find(kv.first);
        if (pi != imported.end() && pi->second.shadow) return false;
        for (const auto& [key, lg] : kv.second) stamp_dead(lg.b.buf, lg.b.alloc, lg.at);
        stamp_let_go_n -= kv.second.size();
        return true;
    });
}
// (longshot, RX_VK_LATE_STAMPS_RECLAIM, on; =0: as before) Only a pool's death let a block go (stamps_drop_unused), so
// the 64 MB filled within an area or two, with the blocks made ahead, and stayed full: in Castle Town's market every
// late page in a block not made by then made its capture wait, for the rest of the session (491 of 1602 captures with
// late pages, 0.23 ms a frame of the replay waiting for the GPU). Now at the budget the oldest blocks no capture has
// found a late page in and no write-back has stamped for kStampIdle recordings, that no capture not taken yet can merge
// from and that no fix not done yet reads, are let go (kStampBatch at most at a time) as stamps_drop_unused lets them go
// (by value), and a new block starts as any (since 0: its first capture waits). Their buffers are kept for them to come
// back, out of the budget (stamp_let_go: kStampMax of them at most, so the stamps' buffers stay within twice the budget, a
// new buffer made only within it); the budget counts the buffers to destroy (a pool's death's blocks, the ones let go
// with no history) until they are, and none go when too few are idle to make room. Only a late page's own block at the
// full budget lets idle blocks go: the blocks made ahead fill the budget as before and let none go. A block let go comes
// back as it was, in its kept buffer with its stamps, at its pages' next diff write-back (stamp_come_back), past the
// budget if need be. gpu/vk/tests/late/late_stamps_reclaim.cpp
constexpr uint64_t kStampIdle = 1024;   // (recordings, as kSnapIdle)
constexpr size_t kStampBatch = 16;     // (the most let go at a look: 1 MB, destroyed together by stamps_reap)
int64_t st_lf_reclaimed;               // (blocks let go idle, for the late pages' summary line)
uint64_t stamp_reclaim_next = 0;       // (no block can be idle before this recording: stamp_blocks_reclaim)
// (the GPU's progress when the newest capture late_fix_build took was made. Captures are taken in the order they are
// made and the GPU's progress only goes up, so every capture not taken yet, and every one made from now on, was made
// with at least this done: a block last used (stamped, found late or made) at or before it holds no stamp any of them
// can merge from, stamp_blocks_reclaim)
uint64_t stamp_taken_done = 0;
bool late_stamps_reclaim_on() {
    static const bool on = [] {
        const bool v = env_on_or("RX_VK_LATE_STAMPS_RECLAIM", 1);
        if (v)
            logf("vk: late pages' fix: stamp blocks idle for %llu recordings let go at the %llu MB budget for a late page's "
                 "own block (RX_VK_LATE_STAMPS_RECLAIM=0: as before)", (unsigned long long)kStampIdle,
                 (unsigned long long)(kStampMax >> 20));
        else
            logf("vk: late pages' fix: stamp blocks let go only with their pool, as before (RX_VK_LATE_STAMPS_RECLAIM=0)");
        return v;
    }();
    return on;
}
bool stamp_blocks_reclaim();   // (below: it reads late_pages)
enum class StampMake { own, ahead };   // (a late page's own block; one made ahead, stamp_blocks_around's)
// (pools_mu held) room for one more block in the budget, the buffers to destroy counted. For a late page's own block at
// the full budget, the idle blocks let go when that makes room (RX_VK_LATE_STAMPS_RECLAIM): their buffers are kept out of
// the budget for them to come back, so the room is there at once (a block let go with no history: once stamps_reap
// destroys it). Not for a block made ahead (stamp_blocks_around's): it lets none go, as before. A block let go made again
// (stamp_come_back, or stamp_block_make before) needs no room: its kept buffer, past the budget if need be, and a late
// page's own block at the budget lets the excess go as it goes idle
bool stamp_room(StampMake kind) {
    if (stamp_bytes + stamp_dying + kStampBlock <= kStampMax) return true;
    if (late_stamps_reclaim_on() && kind == StampMake::own && stamp_bytes + kStampBlock > kStampMax && stamp_blocks_reclaim())
        return stamp_bytes + stamp_dying + kStampBlock <= kStampMax;
    return false;   // (else: room coming)
}
bool stamp_block_make(Pool& p, uint64_t guest, StampMake kind = StampMake::own) {
    const uint64_t key = guest >> kStampShift;
    if (!p.shadow || stamp_blocks.count(key)) return false;
    const StampLetGo* lg = nullptr;   // (let go idle: the block as it was, stamp_let_go)
    for (const auto& [lo, keys] : stamp_let_go)
        if (const auto it = keys.find(key); it != keys.end()) {
            if (lo != p.lo) return false;   // (64 KB let go from another pool: kept for its block to come back)
            lg = &it->second;
        }
    StampBlock b;
    const bool as_was = lg && lg->b.shadow == p.shadow;   // (its stamps still right: no fill. Another shadow's: filled again)
    if (as_was) b = lg->b;
    else if (lg) b.buf = lg->b.buf, b.alloc = lg->b.alloc;
    else if (!stamp_room(kind) || !create_device_buffer(kStampBlock, VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                                                      VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, b.buf, b.alloc))
        return false;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = b.buf;
    b.address = vkGetBufferDeviceAddress(dev.device, &da);
    // (its age the newest recording begun: a held present's, or a resumed queue's, is older than the ones made before it)
    b.pool = p.lo, b.shadow = p.shadow, b.late = std::max(mem_rec_value, mem_rec_high);
    stamp_blocks.emplace(key, b);
    stamp_let_go_erase(p.lo, key);
    stamp_pools[p.lo]++;
    stamp_bytes += kStampBlock;
    if (!as_was) stamp_unfilled.push_back(key);
    static int logged;
    if (logged++ < 8 || stamp_blocks.size() % 64 == 0)
        logf("vk: late pages' fix: stamps for %#llx (pool %#llx; %zu blocks, %llu KB)", (unsigned long long)(key << kStampShift),
             (unsigned long long)p.lo, stamp_blocks.size(), (unsigned long long)(stamp_bytes >> 10));
    return true;
}
// (longshot, RX_VK_LATE_STAMPS_AHEAD, on; =0: as before) A late page with no stamp block yet makes its capture wait (the first
// time), and with it the blocks of the rest of its pool (all of a pool of 16 MB or less, else the 2 MB around the page), not only
// the late pages' own: arriving in an area, the game writes 100-190 pages a capture of a new 4-8 MB pool the GPU writes back too,
// each capture's late pages in other 64 KB blocks, and each new block cost a wait (4 cores: 6-20 waits an arrival, 20-250 ms each
// while the GPU works through the arrival). The blocks are the same ones a later late page would make, sooner; the fixes' rules
// (since, the shadow, the pool) are unchanged. Within kStampMax, as any block. gpu/vk/tests/late/late_stamps_ahead.cpp
bool late_stamps_ahead_on() {
    static const bool on = [] {
        const bool v = env_on_or("RX_VK_LATE_STAMPS_AHEAD", 1);
        if (!v) logf("vk: late pages' fix: a late page's missing stamps made for its own block only, as before (RX_VK_LATE_STAMPS_AHEAD=0)");
        return v;
    }();
    return on;
}
void stamp_blocks_around(Pool& p, uint64_t guest) {   // (pools_mu held)
    constexpr uint64_t kAround = 2ull << 20;   // (a pool past 16 MB: the 2 MB around the page)
    const uint64_t base = guest & ~(kAround - 1);
    uint64_t lo = p.lo, hi = p.hi;
    if (hi - lo > (16ull << 20)) lo = std::max(lo, base), hi = std::min(hi, base + kAround);
    for (uint64_t b = (lo + kStampMask) & ~kStampMask; b + kStampBlock <= hi; b += kStampBlock) stamp_block_make(p, b, StampMake::ahead);
}
struct LateFix { uint64_t dst, src, stamps; uint32_t count, after; };   // (shaders/late_fix.comp's Fix)
static_assert(sizeof(LateFix) == 32, "late_fix.comp's Fix");
std::vector<LateFix> late_fixes;   // (of the captures taken, for the next recording; pools_mu)
struct LatePage {   // (a page with fixes: until they are done, a read of it on the CPU waits as before)
    uint64_t pool = 0, stamp_key = UINT64_MAX;   // (what its fixes read: the pool's shadow, its stamp block)
    VkBuffer shadow = VK_NULL_HANDLE, stamp_buf = VK_NULL_HANDLE;
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation alloc = nullptr;
    uint8_t* slot = nullptr;
    uint64_t nbytes = 0, late_value = 0, fix_value = 0;   // (fix_value: the recording that fixes it; 0: not recorded yet)
    uint64_t cap_value = 0;                                 // (its capture's value: the buffer kept under it, cap_bufs)
    size_t first = 0, n = 0;                                // (its fixes in late_fixes, then in fix_map)
    LateFix* fix_map = nullptr;
    VmaAllocation fix_alloc = nullptr;                      // (fix_map's table)
    uint64_t fix_part = 0, fix_end = 0;                     // (fix_part: the recording part it was recorded in; fix_end: the table's bytes up to its last fix)
    // (RX_VK_LATE_READ_SAME: the newest write-back of the page when its fix was recorded, by value and part, and the
    // generation the take gave the page; 0: not known, and a read waits)
    uint64_t wb_value = 0, wb_part = 0, gen = 0;
};
std::unordered_map<uint32_t, LatePage> late_pages;
// (longshot) RX_VK_LATE_READ_SAME: a read on the CPU of a page whose fix has not run does not wait when the fix cannot change
// the bytes it reads (late_read_same); =0 waits, as before. RX_VK_TEST_LATE_READ_CHECK=1: such a read waits too, and the
// late pages' line counts the reads it let go and how many of them the fix then changed
bool late_read_same_on() {
    static const bool on = env_on_or("RX_VK_LATE_READ_SAME", 1);
    return on;
}
bool late_read_check_on() {
    static const bool on = env_on("RX_VK_TEST_LATE_READ_CHECK");
    return on;
}
uint64_t late_pages_min_fix = UINT64_MAX;
// (pools_mu held; at a budget, RX_VK_LATE_STAMPS_RECLAIM) the oldest stamp blocks no capture found a late page in and no
// write-back stamped for kStampIdle recordings let go, kStampBatch at most, as stamps_drop_unused lets them go: by value,
// once the recordings so far are done (a write-back recorded before may still stamp them); the rest of the idle ones stay
// for the next looks. None that a late page's fix reads before it is done (not recorded yet, or its recording not done),
// and none when too few are idle to make room within the budget (past it by blocks come back, stamp_come_back: as many
// more, a batch a look), nor more than kStampMax of buffers kept for blocks to come back (none when they are: they stay,
// as on main), so the blocks, the buffers kept and the ones to destroy stay within twice the budget. Only for a late
// page's own block, at the full budget: the blocks made ahead let none go, so no
// block a capture could merge from goes for one made ahead, nor before the budget is full. True when one went. No look
// before stamp_reclaim_next, the first recording a block can be idle in, nor again in a recording whose look came short.
// Nor one used after stamp_taken_done: a capture not taken yet may merge from its stamps (looked at again in the next
// recording). A block let go is kept as it was in stamp_let_go, and comes back so (stamp_come_back, stamp_block_make)
uint64_t stamp_short_value = 0;
bool stamp_blocks_reclaim() {
    if (mem_rec_value < stamp_reclaim_next) return false;
    if (mem_rec_value == stamp_short_value) return false;
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> idle;   // (last use, key)
    static thread_local std::vector<uint64_t> fixing;                      // (the blocks the fixes not done yet read)
    idle.clear();
    uint64_t next = mem_rec_value + kStampIdle;   // (a block made from now on is idle no sooner)
    for (const auto& [key, b] : stamp_blocks) {
        if (b.late + kStampIdle <= mem_rec_value && b.late <= stamp_taken_done) idle.push_back({b.late, key});
        else if (b.late + kStampIdle <= mem_rec_value) next = std::min(next, mem_rec_value + 1);   // (one not taken)
        else next = std::min(next, b.late + kStampIdle);
    }
    if (idle.empty()) {
        stamp_reclaim_next = next;
        return false;
    }
    fixing.clear();
    for (const auto& [pg, lp] : late_pages)
        if (lp.stamp_key != UINT64_MAX && (!lp.fix_value || lp.fix_value > mem_completed)) fixing.push_back(lp.stamp_key);
    std::sort(fixing.begin(), fixing.end());
    const size_t found = idle.size();
    std::erase_if(idle, [](const auto& e) { return std::binary_search(fixing.begin(), fixing.end(), e.second); });   // (looked at again once its fix is done)
    const bool kept = idle.size() < found;
    const size_t need = stamp_bytes + kStampBlock > kStampMax ? (size_t)((stamp_bytes + kStampBlock - kStampMax) / kStampBlock)
                                                              : 0;   // (more than one past the budget: blocks come back)
    // (kept for them to come back, stamp_come_back's: kStampMax at most with the ones kept before. A new
    // buffer is made only within the budget, so the stamps' buffers stay within twice it)
    constexpr size_t kKept = kStampMax / kStampBlock;
    const size_t room = stamp_let_go_n < kKept ? kKept - stamp_let_go_n : 0;
    if (idle.size() < need || !room) {   // (too few to make room, or none could come back: none let go for nothing)
        stamp_short_value = mem_rec_value;
        return false;
    }
    const size_t n = std::min({idle.size(), kStampBatch, room});   // (the oldest first; the rest idle still, for the next looks)
    std::nth_element(idle.begin(), idle.begin() + (ptrdiff_t)(n - 1), idle.end());
    // (a buffer destroyed once the newest recording begun is done: after a held present's, which goes back to its older
    // value, the parts replayed past it may stamp the block)
    const uint64_t at = std::max(mem_rec_value, mem_rec_high);
    for (size_t k = 0; k < n; k++) {
        const auto it = stamp_blocks.find(idle[k].second);
        StampBlock& b = it->second;
        stamp_bytes -= kStampBlock;
        if (--stamp_pools[b.pool] <= 0) stamp_pools.erase(b.pool);
        // (kept as it is, its buffer and stamps. A block not filled yet has no stamps: destroyed, as one never made)
        if (b.since && stamp_let_go[b.pool].try_emplace(it->first, StampLetGo{b, at}).second)
            stamp_let_go_n++;
        else
            stamp_dead(b.buf, b.alloc, at);
        stamp_blocks.erase(it);
    }
    st_lf_reclaimed += (int64_t)n;
    st_lf_batch_max = std::max(st_lf_batch_max, (int64_t)n);
    stamp_reclaim_next = kept || idle.size() > n ? mem_rec_value + 1 : next;
    return true;
}
// (pools_mu held, RX_VK_LATE_STAMPS_RECLAIM; memory_end_submission's diff write-back) a page of a block let go idle written
// back by the diff pass: its block made again as it was before the write-back is recorded (stamp_let_go: its kept buffer
// and stamps, no fill, no new buffer, past the budget if need be), so the write-back stamps it and a capture taken before
// that write-back is done merges from it, its CPU words as they were at its submit (with no stamps it would wait and have
// the page copied again from guest memory, the CPU's words of a later frame in it). The block's address for guest's
// stamp, or 0: not one let go, or another shadow's since (dropped, as a block never made, its buffer destroyed)
uint64_t stamp_come_back(Pool& p, uint64_t guest) {
    const auto pit = stamp_let_go.find(p.lo);
    if (pit == stamp_let_go.end()) return 0;
    const uint64_t key = guest >> kStampShift;
    const auto lg = pit->second.find(key);
    if (lg == pit->second.end()) return 0;
    if (lg->second.b.shadow != p.shadow || !stamp_block_make(p, guest)) {
        st_lf_back_refused++;
        stamp_let_go_erase(p.lo, key, true);
        return 0;
    }
    st_lf_back++;
    return stamp_blocks.at(key).address + (guest & kStampMask);
}
// (pools_mu held) the stamp buffers no recording not done yet can stamp destroyed; their room given back
void stamps_reap() {
    while (!dead_stamps.empty() && dead_stamps.front().value <= mem_completed) {
        if (dead_stamps.front().counted) stamp_dying -= kStampBlock;
        destroy_buffer(dead_stamps.front().buf, dead_stamps.front().alloc);
        dead_stamps.pop_front();
    }
}
wb_cpu_words_fast::Stats st_cw_fast;
// (pools_mu held; the slots all taken) the snapshots of pages not late for a whole copy in kSnapIdle recordings given back:
// none whose slot a recording not done yet writes or reads (used: its whole copies, and the fixes late_fix_emit recorded), and
// none with a late page whose fix is not recorded yet or not done (late_fixes still to be recorded read its slot)
void snap_pages_reclaim() {
    for (auto it = snap_pages.begin(); it != snap_pages.end();) {
        const SnapPage& s = it->second;
        const auto lp = late_pages.find(it->first);
        const bool fixing = lp != late_pages.end() && (!lp->second.fix_value || lp->second.fix_value > mem_completed);
        if (fixing || s.used > mem_completed || s.late + kSnapIdle > mem_rec_value) {
            ++it;
            continue;
        }
        snap_free.push_back(s.slot);
        it = snap_pages.erase(it);
    }
}
std::vector<uint32_t> late_built;   // (the pages of the last late_fix_build, until late_fix_kept)
size_t late_built_mark = 0;
struct LateFixTable { VkBuffer buf = VK_NULL_HANDLE; VmaAllocation alloc = nullptr; uint8_t* map = nullptr; VkDeviceAddress address = 0; uint64_t bytes = 0, value = 0; };
LateFixTable late_fix_tables[16];
int late_fix_next = 0;
struct { bool tried = false; VkPipelineLayout layout = VK_NULL_HANDLE; VkPipeline pipe = VK_NULL_HANDLE; } late_fix_pipe;
int64_t st_lf_takes, st_lf_fixed, st_lf_fell[8], st_lf_fixes, st_lf_pages, st_lf_cpu_reads, st_lf_no_table, st_lf_moved, st_lf_part_waits, st_lf_part_fell;
bool late_fix_pipe_ready() {
    if (late_fix_pipe.tried) return late_fix_pipe.pipe != VK_NULL_HANDLE;
    late_fix_pipe.tried = true;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 16};
    VkPipelineLayoutCreateInfo li{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    li.pushConstantRangeCount = 1;
    li.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &li, nullptr, &late_fix_pipe.layout) == VK_SUCCESS) {
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        const auto spv = BUILTIN_SPV(LATE_FIX_COMP_SPV);
        mi.codeSize = spv.size;
        mi.pCode = spv.code;
        VkShaderModule m = VK_NULL_HANDLE;
        IntelDriverGate gate;   // (as wbd_pipe_ready's: Intel's compiler on Windows, one thread at a time, and the fault guard)
        if (extern_guarded_shader_module(&mi, &m) == VK_SUCCESS) {
            VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
            ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
            ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
            ci.stage.module = m;
            ci.stage.pName = "main";
            ci.layout = late_fix_pipe.layout;
            if (extern_guarded_compute(VK_NULL_HANDLE, &ci, &late_fix_pipe.pipe) != VK_SUCCESS)
                late_fix_pipe.pipe = VK_NULL_HANDLE;
            vkDestroyShaderModule(dev.device, m, nullptr);
        }
    }
    const bool ok = late_fix_pipe.pipe != VK_NULL_HANDLE;
    logf("vk: late pages' fix %s", ok ? "on (RX_VK_LATE_FIX=0: the wait, as before)" : "off: its pipeline was not made");
    if (ok) late_stamps_reclaim_on();   // (its line, once, with this one)
    return ok;
}
LateFixTable* late_fix_table_get(uint64_t bytes) {   // (a ring: one is taken again once the recording that read it is done)
    LateFixTable& t = late_fix_tables[late_fix_next];
    if (t.value > mem_completed) return nullptr;
    if (t.bytes < bytes) {
        if (t.buf) destroy_buffer(t.buf, t.alloc);
        t = {};
        const uint64_t n = std::max<uint64_t>(64u << 10, (bytes + 65535) & ~65535ull);
        void* map = nullptr;
        if (!create_buffer(n, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, true, t.buf, t.alloc, &map) || !map) {
            if (t.buf) destroy_buffer(t.buf, t.alloc);
            t = {};
            return nullptr;
        }
        VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
        da.buffer = t.buf;
        t.address = vkGetBufferDeviceAddress(dev.device, &da);
        t.map = (uint8_t*)map, t.bytes = n;
    }
    late_fix_next = (late_fix_next + 1) % 16;
    t.value = mem_rec_value;
    return &t;
}
// (pools_mu held) the fixes of a capture's late pages, or false: it waits, as before
bool late_fix_build(Capture& c) {
#ifdef TRACY_ENABLE
    HT_SCOPE("late_fix_build");
#endif
    st_lf_takes++;
    stamp_taken_done = std::max(stamp_taken_done, c.late_done);   // (taken: stamp_blocks_reclaim)
    if (!late_fix_pipe_ready() || !c.buffer) return false;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = c.buffer;
    const VkDeviceAddress cap = vkGetBufferDeviceAddress(dev.device, &da);
    // (the GPU's progress now, not at the capture: the late pages are copied again below from guest memory, which has every
    // write-back done by now, as the wait's copy had; the fixes are for the ones not done yet)
    const uint64_t D = std::max(c.late_done, vk_timeline_completed());
    // (RX_VK_LATE_BY_PART: the recordings' timeline now, read before that copy: a page whose newest write-back's part is done
    // by it needs no fix either)
    const uint64_t reached = late_by_part_on() ? vk_parts_reached() : 0;
    late_built_mark = late_fixes.size();
    late_built.clear();
    static thread_local std::vector<uint8_t> copied;
    copied.assign(c.pages.size(), 0);
    for (uint32_t s : c.slots) copied[s] = 1;
    // (longshot) A page found late only at the replay (c.late_new, capture_late_at_replay) is not copied again from guest
    // memory: the game is submissions ahead by now, and guest memory has the CPU's words of a later frame. Its copy
    // keeps the CPU's words as they were at the submit, and the fix gives it every word a diff write-back wrote since
    // the capture's view of the GPU (late_done, not the GPU's progress now: the ones done since are not in the copy
    // either), from the shadow, by the stamps. Only where the stamps have counted since then and nothing else wrote
    // the page since (a whole copy, a write in place: no record of which words); else as the other late pages
    static thread_local std::vector<uint8_t> merged;
    merged.assign(c.pages.size(), 0);
    size_t nk = 0;   // (the next of c.late_new: an ordered part of c.late)
    static thread_local std::vector<std::pair<uint32_t, LatePage>> pages;
    pages.clear();
    int why = cap ? -1 : 0;
    const auto fail = [&](int k) { if (why < 0) why = k; };
    {
        std::lock_guard wl(wb_pages_mu);
        Pool* p = nullptr;
        // (RX_VK_LATE_STAMPS_RECLAIM: each late page's block in use, before any block is made below: one made at the budget
        // lets go none a later page of this capture reads, stamp_blocks_reclaim; dated by the newest recording begun, as a
        // block made is)
        if (late_stamps_reclaim_on())
            for (uint32_t i : c.late)
                if (const auto sb = stamp_blocks.find(((uint64_t)c.pages[i] << kPageShift) >> kStampShift); sb != stamp_blocks.end())
                    sb->second.late = std::max(mem_rec_value, mem_rec_high);
        for (uint32_t i : c.late) {
            if (why >= 0 && why != 2 && why != 3 && why != 4 && why != 5) break;   // (no stamps or shadow yet: the rest looked at, to make them)
            if (!copied[i]) continue;
            const uint64_t pg = c.pages[i], a = pg << kPageShift;
            if (const auto lp = late_pages.find((uint32_t)pg); lp != late_pages.end() && !lp->second.fix_value) {
                fail(2);   // (an earlier capture's fix of it not recorded yet: one entry a page, so this one waits)
                continue;
            }
            if (!p || a < p->lo || a >= p->hi) {
                p = nullptr;
                auto it = imported.upper_bound(a);
                if (it != imported.begin() && a < std::prev(it)->second.hi) p = &std::prev(it)->second;
            }
            if (!p || (p->hi - a) & 3) { fail(1); continue; }
            const uint64_t end = std::min(a + 4096, p->hi);
            const uint64_t dst = cap + (uint64_t)i * 4096, src = p->shadow_address + (a - p->lo);   // (src: the diff fixes')
            const size_t first = late_fixes.size();
            bool any = false;
            uint64_t stamp_key = UINT64_MAX;
            VkBuffer stamp_buf = VK_NULL_HANDLE;
            while (nk < c.late_new.size() && c.late_new[nk] < i) nk++;
            uint64_t Dp = D;   // (the GPU's progress this page's fix counts from)
            if (nk < c.late_new.size() && c.late_new[nk] == i && p->shadow && wb_whole_pages.get(pg) <= c.late_done &&
                wb_direct.get(pg) <= c.late_done) {
                const auto sb = stamp_blocks.find(a >> kStampShift);
                if (sb != stamp_blocks.end() && sb->second.pool == p->lo && sb->second.shadow == p->shadow && sb->second.since &&
                    c.late_done + 1 >= sb->second.since && c.late_done + 1 >= sb->second.page_since[(a & kStampMask) >> kPageShift])
                    Dp = c.late_done, merged[i] = 1;
            }
            if (wb_direct.get(pg) > Dp) { fail(6); continue; }   // (written in place by a submission not done: which words, unknown)
            if (!merged[i] && late_landed_by_part(pg, Dp, reached)) continue;   // (its write-backs' part done: the copy below has them)
            const bool whole = wb_whole_pages.get(pg) > Dp, diffed = wb_diff_pages.get(pg) > Dp;
            if (whole && diffed) { fail(5); continue; }   // (both pending: the fix's workgroups have no order between them)
            if (whole && p->hi - p->lo <= kLateShadowPoolMax) late_shadow_pools.insert(p->lo);   // (its next write-backs: the diff pass)
            if (whole) {   // (from its snapshot: the pending copies' ranges, as they wrote them)
                const auto sit = snap_pages.find((uint32_t)pg);
                if (sit == snap_pages.end()) {
                    snap_page_make((uint32_t)pg);
                    fail(3);
                    continue;
                }
                SnapPage& s = sit->second;
                s.late = mem_rec_value;   // (kept from snap_pages_reclaim for kSnapIdle recordings, and its fixes with it)
                std::erase_if(s.ranges, [](const std::array<uint64_t, 3>& r) { return r[2] <= mem_completed; });
                if (D + 1 < s.since) { fail(4); continue; }
                bool odd = false;
                for (const auto& r : s.ranges) {
                    if (r[2] <= D) continue;
                    if ((r[0] | r[1]) & 3 || a + r[1] > end) { odd = true; break; }
                    late_fixes.push_back({dst + r[0], snap_address + (uint64_t)s.slot * 4096 + r[0], 0, (uint32_t)((r[1] - r[0]) / 4), 0});
                    any = true;
                }
                if (odd || !any) { late_fixes.resize(first); fail(5); continue; }
            }
            if (diffed) {
                if (!p->shadow || !p->shadow_address) { fail(3); continue; }
                if (p->shadow_sparse) {   // (a page of a block with no memory reads 0: RX_VK_SHADOW_SPARSE. Never one diffed)
                    const uint64_t blk = (a - p->lo) / p->shadow_req.alignment;
                    if (blk >= p->shadow_blocks.size() || !p->shadow_blocks[blk]) { fail(3); continue; }
                }
                const auto it = stamp_blocks.find(a >> kStampShift);
                if (it == stamp_blocks.end()) {
                    stamp_block_make(*p, a);
                    if (late_stamps_ahead_on()) stamp_blocks_around(*p, a);
                    fail(3);
                    continue;
                }
                if (it->second.pool != p->lo || it->second.shadow != p->shadow) {   // (another shadow since: filled again, counts from then)
                    if (it->second.pool != p->lo) {   // (another pool's: its write-backs stamp it from now on, stamps_in)
                        if (--stamp_pools[it->second.pool] <= 0) stamp_pools.erase(it->second.pool);
                        stamp_pools[p->lo]++;
                    }
                    it->second.pool = p->lo, it->second.shadow = p->shadow, it->second.since = 0;
                    stamp_unfilled.push_back(it->first);
                    fail(3);
                    continue;
                }
                if (!it->second.since || Dp + 1 < it->second.since || Dp + 1 < it->second.page_since[(a & kStampMask) >> kPageShift]) {
                    fail(4);
                    continue;
                }
                late_fixes.push_back({dst, src, it->second.address + (a & kStampMask), (uint32_t)((end - a) / 4), (uint32_t)Dp});
                stamp_key = it->first, stamp_buf = it->second.buf;
                any = true;
            }
            if (!any && wb_pages.get(pg) <= Dp) continue;   // (its write-backs done by now: the copy below is all it needs)
            if (!any) {   // (late, with no write-back of these kinds pending: unknown, so as before)
                static int told;
                if (told++ < 12)
                    logf("vk: late pages' fix: page %#llx late with no write-back of a known kind: written back %llu, the capture saw "
                         "%llu done, diff %llu, whole %llu (pool %#llx%s)", (unsigned long long)a,
                         (unsigned long long)wb_pages.get(pg), (unsigned long long)D, (unsigned long long)wb_diff_pages.get(pg),
                         (unsigned long long)wb_whole_pages.get(pg),
                         (unsigned long long)p->lo, p->shadow ? ", shadow" : "");
                fail(6);
                continue;
            }
            LatePage lp;
            lp.buffer = c.buffer, lp.alloc = c.alloc, lp.slot = (uint8_t*)c.map + (uint64_t)i * 4096, lp.nbytes = c.nbytes;
            lp.late_value = c.late_value, lp.first = first, lp.n = late_fixes.size() - first;
            lp.pool = p->lo, lp.shadow = p->shadow, lp.stamp_key = stamp_key, lp.stamp_buf = stamp_buf;
            pages.push_back({(uint32_t)pg, lp});
        }
    }
    if (why >= 0) {
        late_fixes.resize(late_built_mark);
        st_lf_fell[why]++;
        return false;
    }
    {   // (every late page copied again, with no wait: the write-backs done by D are in it, the fixes give the rest)
        uint8_t* const base = (uint8_t*)host->guest_base();
        for (uint32_t i : c.late)
            if (copied[i] && !merged[i])
                guarded_copy((uint8_t*)c.map + (uint64_t)i * 4096, base + ((uint64_t)c.pages[i] << kPageShift), 4096);
        flush_mapped(c.alloc, c.nbytes);
    }
    for (auto& [pg, lp] : pages) {
        late_pages[pg] = lp, late_built.push_back(pg);
        (lp.stamp_key != UINT64_MAX ? st_lfx.fix_diff_pages : st_lfx.fix_whole_pages)++;
    }
    st_lf_fixed++, st_lf_pages += (int64_t)pages.size(), st_lf_fixes += (int64_t)(late_fixes.size() - late_built_mark);
    return true;
}
void late_fix_reap();
void late_fix_shadows_freed();   // (defined with the write-back's diff, where its freed shadows are known)
bool late_fix_take(Capture& c) {   // (take_capture; pools_mu not held)
    if (!late_fix_on()) return false;
    std::lock_guard lk(pools_mu);
    late_fix_shadows_freed();
    late_fix_reap();
    return late_fix_build(c);
}
// (pools_mu held) the last build's buffer kept with the captures, or not: then nothing reads it and its fixes go
void late_fix_kept(bool kept, uint64_t value) {
    if (kept) {
        for (uint32_t pg : late_built)
            if (const auto it = late_pages.find(pg); it != late_pages.end()) it->second.cap_value = value;
        return;
    }
    late_fixes.resize(late_built_mark);
    for (uint32_t pg : late_built) late_pages.erase(pg);
    late_built.clear();
}
// (pools_mu held) a read on the CPU of a page in a capture's buffer whose late page has a fix: it reads what the GPU's copies
// out of the buffer read. Fixed already: the buffer as the fix left it. Recorded in a submission before this one: that one
// waited for, then the same. Recorded in an earlier part of this submission (parts go to the GPU while the later ones are
// recorded: that part's fix may be running, or run after this read): that part waited for (it is submitted, so the wait
// cannot be for work nobody sends), then the same, and nothing is written to the capture. A fix left to run over a page
// copied again here would put the write-backs' words back over the words the game's thread wrote after they landed
// (a race late_fix_cpu_read must not have). Not recorded yet, or recorded in this part (not submitted: the GPU has not
// read its table): its fix dropped (the table's counts 0), and the page waits and is copied again. The same for
// an earlier part that cannot be waited for: vk_part_wait says so only when the recordings have no timeline of their own or
// RX_VK_PER_QUEUE_FENCES=0 (no device and no OS decides it), and then the table's counts are zeroed while the GPU may be
// reading it: that is the race this way has, and the log's late-fix line counts those reads ("after the wait of an earlier
// part" and "of them copied again, not waited for"). A wait that ran past kPartWaitGuard (a hang guard, logged) is not
// repeated for that part
constexpr uint64_t kPartWaitGuard = 5000000000ull;   // (ns)
// (pools_mu held; RX_VK_LATE_READ_SAME) Whether the fix of a page cannot change the bytes [off, off + len) a read on the CPU
// takes from its capture's copy, so the read needs no wait. The fix writes a word only where a write-back after the capture's
// view changed it, and writes what that write-back wrote. So when
//   - every write-back of the page the fix gives words of has run (the newest when the fix was recorded: done on the
//     submissions' timeline, or its part on the recordings'): each wrote the same words into guest memory;
//   - nothing wrote the page since the take: no capture and no GPU write gave it a newer generation, and the soft write
//     watch's mark is clear (the game's thread wrote it after its newest submission: the host's page_written), read after
//     the bytes; and
//   - guest memory's bytes there are the copy's,
// a word the fix writes holds in guest memory what the fix will write, and a word it does not write keeps the copy's: the
// copy's bytes are what the read would take after the fix. Anything not known (no write-back noted, a mark not known): the
// wait, as before
bool late_read_same(const LatePage& lp, uint32_t page, const uint8_t* slot, uint32_t off, uint32_t len) {
    if (!lp.fix_value || lp.fix_value == UINT64_MAX || !lp.wb_value || !lp.gen || !len || off + len > 4096) return false;
    if (lp.wb_value > std::max(mem_completed, vk_timeline_completed())) {
        const uint64_t seq = vk_part_seq(lp.wb_part), reached = seq ? vk_parts_reached() : 0;
        if (!seq || !reached || seq > reached) return false;
    }
    if (page_gen(page) != lp.gen) return false;
    alignas(16) static thread_local uint8_t now[4096];
    guarded_copy(now, (const uint8_t*)host->guest_base() + ((uint64_t)page << kPageShift) + off, len);
    if (std::memcmp(now, slot + off, len) != 0) return false;
    return host->page_written(page) == 0;
}
void late_fix_cpu_read(uint32_t page, VkBuffer buffer, uint8_t* slot, uint32_t off, uint32_t len) {
    if (late_pages.empty()) return;
    const auto it = late_pages.find(page);
    if (it == late_pages.end() || it->second.buffer != buffer || it->second.slot != slot) return;
    LatePage& lp = it->second;
    static uint64_t part_wait_failed = 0;   // (a part waited for past the guard is not waited for again)
    bool fixed = lp.fix_value && lp.fix_value <= mem_completed;   // (the buffer is as the fix left it)
    if (fixed) st_lfx.rd_fixed++;
    // (RX_VK_LATE_READ_SAME: the fix cannot change these bytes; the page stays under its fix for its other bytes. The
    // check keeps them and waits, as before, to compare)
    alignas(16) static thread_local uint8_t same_bytes[4096];
    const bool same = !fixed && late_read_same_on() && late_read_same(lp, page, slot, off, len);
    if (same) {
        st_lfx.rd_same++;
        if (!late_read_check_on()) return;
        std::memcpy(same_bytes, slot + off, len);
    }
    if (!fixed && lp.fix_value && lp.fix_value < mem_rec_value) vk_timeline_wait(lp.fix_value), fixed = true, st_lfx.rd_earlier_rec++;
    if (!fixed && lp.fix_value && lp.fix_part && lp.fix_part != rec_part()) {   // (an earlier part of this recording)
        const int waited = lp.fix_part == part_wait_failed ? 0 : vk_part_wait(lp.fix_part, kPartWaitGuard);
        if (waited > 0) fixed = true, st_lf_part_waits++;
        else {
            st_lf_part_fell++;
            if (waited == 0 && lp.fix_part != part_wait_failed) {
                part_wait_failed = lp.fix_part;
                logf("vk: late pages' fix: part %llu not done after %llu s: its pages are copied again", (unsigned long long)lp.fix_part,
                     (unsigned long long)(kPartWaitGuard / 1000000000ull));
            }
        }
    }
    if (fixed) {
        invalidate_mapped(lp.alloc, lp.nbytes);
    } else {
        if (!lp.fix_value) {
            st_lfx.rd_not_recorded++;
            for (size_t k = lp.first; k < lp.first + lp.n && k < late_fixes.size(); k++) late_fixes[k].count = 0;
        } else if (lp.fix_map) {
            if (lp.fix_part == rec_part()) st_lfx.rd_this_part++;
            for (size_t k = 0; k < lp.n; k++) lp.fix_map[k].count = 0;
            flush_mapped(lp.fix_alloc, lp.fix_end);
        }
        vk_timeline_wait(lp.late_value);
        guarded_copy(slot, (uint8_t*)host->guest_base() + ((uint64_t)page << kPageShift), 4096);
        flush_mapped(lp.alloc, lp.nbytes);
    }
    if (same && fixed) {   // (RX_VK_TEST_LATE_READ_CHECK: the bytes after the fix)
        st_lfx.rd_same_checked++;
        if (std::memcmp(same_bytes, slot + off, len) != 0 && st_lfx.rd_same_changed++ < 16)
            logf("vk: late pages' fix: RX_VK_TEST_LATE_READ_CHECK: page %#llx bytes %u+%u changed by the fix: the read let go would "
                 "have taken other bytes", (unsigned long long)page << kPageShift, off, len);
    }
    st_lf_cpu_reads++;
    late_pages.erase(it);
}
// (pools_mu held) the stamps given back and the fixes known done, let go
void late_fix_reap() {
    static uint64_t reaps;
    const int mode = wb_cpu_words_fast_mode();
    if (mode == wb_cpu_words_fast::kOn && (reaps + 1) % 64 != 0 && dead_stamps.empty() && mem_completed < late_pages_min_fix) {
        ++reaps;
        return;
    }
    const bool check_would_skip = mode == wb_cpu_words_fast::kCheck &&
                                  (reaps + 1) % 64 != 0 && dead_stamps.empty() && mem_completed < late_pages_min_fix;
    if (++reaps % 64 == 0) {
        stamps_drop_unused();
        std::erase_if(late_shadow_pools, [](uint64_t lo) { return !imported.count(lo); });   // (pools gone: their shadow no longer wanted)
    }
    stamps_reap();
    uint64_t min_fix = UINT64_MAX;
    for (auto it = late_pages.begin(); it != late_pages.end();) {
        if (it->second.fix_value && it->second.fix_value <= mem_completed) {
            if (check_would_skip) {
                st_cw_fast.mismatches.fetch_add(1, std::memory_order_relaxed);
                logf("vk: wb_cpu_words_fast late_fix_reap MISMATCH: mem_completed=%llu < late_pages_min_fix=%llu skipped fix_value=%llu",
                     (unsigned long long)mem_completed, (unsigned long long)late_pages_min_fix,
                     (unsigned long long)it->second.fix_value);
            }
            it = late_pages.erase(it);
        } else {
            if (it->second.fix_value) min_fix = std::min(min_fix, it->second.fix_value);
            ++it;
        }
    }
    late_pages_min_fix = min_fix;
}
// (pools_mu held) the stamps' new blocks filled and the taken captures' fixes recorded, in the recording's uploads: right
// before anything copies out of a capture's buffer on the GPU (mirror_sync, mirror_make) and before its write-back.
// Not at a recording's start: in a burst the captures of its later pieces are taken while its recording goes on, and
// memory_begin_submission gives mirrors back after begin_recording. The upload command buffer runs after every recording
// before it, so after the write-backs the fixes wait for; and before this recording's own work
void late_fix_emit() {
    if (stamp_unfilled.empty() && late_fixes.empty()) return;
    late_built.clear();
    VkCommandBuffer up = upload_command_buffer();   // (its full barrier: after the submissions before, their write-backs)
    for (uint64_t key : stamp_unfilled) {
        const auto it = stamp_blocks.find(key);
        if (it == stamp_blocks.end()) continue;
        // (the write-backs recorded before it left no stamps: this recording's parts before this one, so read from the
        // next; with RX_VK_LATE_STAMPS_RECLAIM, when this recording is older than the newest begun (a held present's, a
        // resumed queue's), a newer one's write-back of one of its pages too (the block made the first time), so that page
        // is read from after that one: page_since, the block's other pages as main. A block let go idle and made again
        // as it was is not here: its stamps kept, stamp_block_make)
        vkCmdFillBuffer(up, it->second.buf, 0, VK_WHOLE_SIZE, (uint32_t)(mem_rec_value - 1));
        it->second.since = mem_rec_value + 1;
        const bool newer = late_stamps_reclaim_on() && mem_rec_high > mem_rec_value;
        std::unique_lock wl(wb_pages_mu, std::defer_lock);
        if (newer) wl.lock();
        const uint64_t pg0 = key << (kStampShift - kPageShift);
        for (uint64_t i = 0; i < std::size(it->second.page_since); i++) {
            const uint64_t w = newer ? wb_pages.get(pg0 + i) : 0;
            it->second.page_since[i] = w > mem_rec_value ? w + 1 : 0;
        }
    }
    stamp_unfilled.clear();
    if (!late_fixes.empty()) {
        // (each page's shadow and stamps still what its fixes read: else its fixes go, and it waits and is copied again, as before)
        bool all_gone = true;
        for (auto& [pg, lp] : late_pages) {
            if (lp.fix_value) continue;
            const auto pi = imported.find(lp.pool);
            const Pool* p = pi != imported.end() ? &pi->second : nullptr;
            bool ok = p && p->shadow == lp.shadow;
            if (ok && lp.stamp_key != UINT64_MAX) {
                const auto sb = stamp_blocks.find(lp.stamp_key);
                ok = sb != stamp_blocks.end() && sb->second.buf == lp.stamp_buf && sb->second.shadow == lp.shadow;
            }
            if (ok) { all_gone = false; continue; }
            for (size_t k = lp.first; k < lp.first + lp.n && k < late_fixes.size(); k++) late_fixes[k].count = 0;
            lp.fix_value = UINT64_MAX;   // (marked: waited for below)
            st_lf_moved++;
        }
        const uint64_t bytes = late_fixes.size() * sizeof(LateFix);
        LateFixTable* t = all_gone ? nullptr : late_fix_table_get(bytes);
        if (!t && !all_gone) {   // (no table free: what the fixes do, done by the wait, as before)
            st_lf_no_table++;
            for (auto& [pg, lp] : late_pages)
                if (!lp.fix_value) lp.fix_value = UINT64_MAX;
        }
        if (t) {
            memcpy(t->map, late_fixes.data(), bytes);
            flush_mapped(t->alloc, bytes);
            // (after what this upload command buffer wrote since its last barrier: this emit can run several times in one
            // recording, and between two runs shadow_sync_copy writes a pool's shadow, which the diff fixes read; the stamps'
            // fills above too. Left out when nothing came in between: the dedupe)
            full_barrier(up, "late pages' fix (before)");
            GprofSpan gp(up, "late pages' fix (shadows, snapshots -> capture buffers)");
            gp.items = (int)late_fixes.size();
            vkCmdBindPipeline(up, VK_PIPELINE_BIND_POINT_COMPUTE, late_fix_pipe.pipe);
            const struct { uint64_t table; uint32_t count, pad; } pc{t->address, (uint32_t)late_fixes.size(), 0};
            vkCmdPushConstants(up, late_fix_pipe.layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
            const uint32_t n = (uint32_t)late_fixes.size();
            vkCmdDispatch(up, std::min<uint32_t>(n, 65535u), (n + 65534u) / 65535u, 1);
            for (auto& [pg, lp] : late_pages)
                if (!lp.fix_value) {
                    lp.fix_value = mem_rec_value, lp.fix_map = (LateFix*)t->map + lp.first;
                    if (lp.fix_value) late_pages_min_fix = std::min(late_pages_min_fix, lp.fix_value);
                    lp.fix_alloc = t->alloc, lp.fix_part = rec_part(), lp.fix_end = (lp.first + lp.n) * sizeof(LateFix);
                    if (late_read_same_on()) {   // (every write-back of the page the fix gives words of is this one or older)
                        std::lock_guard wl(wb_pages_mu);
                        lp.wb_value = wb_pages.get(pg), lp.wb_part = lp.wb_value ? wb_parts.get(pg) : 0;
                    }
                    if (!snap_pages.empty())   // (its snapshot's slot read by this recording: not given back before it is done)
                        if (const auto sp = snap_pages.find(pg); sp != snap_pages.end()) sp->second.used = std::max(sp->second.used, mem_rec_value);
                    for (auto& [g, cb] : cap_bufs)   // (its buffer kept until this recording is done: it writes there)
                        if (cb.buffer == lp.buffer && cb.value == lp.cap_value) cb.last_use = std::max(cb.last_use, mem_rec_value);
                }
        }
        uint64_t v = 0;   // (the pages whose fixes went: the wait and the copy, as before)
        for (const auto& [pg, lp] : late_pages)
            if (lp.fix_value == UINT64_MAX) v = std::max(v, lp.late_value);
        if (v) {
            vk_timeline_wait(v);
            for (auto it = late_pages.begin(); it != late_pages.end();) {
                if (it->second.fix_value != UINT64_MAX) { ++it; continue; }
                guarded_copy(it->second.slot, (uint8_t*)host->guest_base() + ((uint64_t)it->first << kPageShift), 4096);
                flush_mapped(it->second.alloc, it->second.nbytes);
                it = late_pages.erase(it);
            }
        }
        late_fixes.clear();
    }
    full_barrier(up);   // (the stamps filled and the capture buffers fixed before anything copies from them)
    static int64_t emits;
    if (++emits % 600 == 0) {
        logf("vk: late pages' fix (600 recordings with one): of %lld captures with late pages %lld fixed (%.1f pages, %.1f fixes "
             "a capture), waited as before: %lld no pool, %lld no stamps or shadow yet, %lld stamps too new, %lld "
             "whole copies, %lld in place or unknown, %lld a page's earlier fix not recorded yet, %lld other; %lld read on the CPU first, %lld with no table, %lld pages whose shadow changed "
             "first; stamps %zu blocks (%llu KB, and %llu KB to destroy, not destroyed yet: of the %llu MB budget), %lld let go idle (at most %lld at a look), %lld "
             "made again at a write-back (%lld not: another shadow's), %zu let go kept to come back "
             "(%llu KB of buffers past the budget, %zu KB to know them); of the reads on the CPU, %lld waited for an earlier part's fix, %lld copied the page "
             "again instead (that part not waited for); the paths: reads on the CPU with the fix done %lld, of an earlier recording %lld, "
             "not recorded yet %lld, of this part %lld; not waited for, the fix changing none of their bytes %lld (checked %lld, "
             "changed %lld); pages fixed from stamps %lld, from snapshots %lld; the shadows: %lld pages "
             "synced from captures, %lld made known by it, %lld left unknown because the replay or the collection wrote them since",
             (long long)st_lf_takes, (long long)st_lf_fixed, st_lf_fixed ? (double)st_lf_pages / st_lf_fixed : 0.0,
             st_lf_fixed ? (double)st_lf_fixes / st_lf_fixed : 0.0, (long long)st_lf_fell[1],
             (long long)st_lf_fell[3], (long long)st_lf_fell[4], (long long)st_lf_fell[5], (long long)st_lf_fell[6],
             (long long)st_lf_fell[2], (long long)st_lf_fell[0], (long long)st_lf_cpu_reads, (long long)st_lf_no_table, (long long)st_lf_moved, stamp_blocks.size(),
             (unsigned long long)(stamp_bytes >> 10), (unsigned long long)(stamp_dying >> 10), (unsigned long long)(kStampMax >> 20),
             (long long)st_lf_reclaimed, (long long)st_lf_batch_max, (long long)st_lf_back, (long long)st_lf_back_refused, stamp_let_go_n,
             (unsigned long long)((stamp_let_go_n * kStampBlock) >> 10),
             (stamp_let_go_n * (sizeof(uint64_t) + sizeof(StampLetGo) + 2 * sizeof(void*)) + stamp_let_go.size() * 64) >> 10,
             (long long)st_lf_part_waits, (long long)st_lf_part_fell,
             (long long)st_lfx.rd_fixed, (long long)st_lfx.rd_earlier_rec, (long long)st_lfx.rd_not_recorded, (long long)st_lfx.rd_this_part,
             (long long)st_lfx.rd_same, (long long)st_lfx.rd_same_checked, (long long)st_lfx.rd_same_changed,
             (long long)st_lfx.fix_diff_pages, (long long)st_lfx.fix_whole_pages, (long long)st_lfx.sync_pages, (long long)st_lfx.sync_known,
             (long long)st_lfx.sync_left_unknown);
        st_lf_takes = st_lf_fixed = st_lf_pages = st_lf_fixes = st_lf_cpu_reads = st_lf_no_table = st_lf_moved = st_lf_part_waits = st_lf_part_fell = st_lf_reclaimed = 0;
        st_lf_batch_max = st_lf_back = st_lf_back_refused = 0;
        st_lfx = LateStats{};
        for (int64_t& f : st_lf_fell) f = 0;
    }
}
// ---- the late pages left to their reads (RX_VK_LATE_DEFER) ----
// A capture's late page (capture_make: a page the CPU wrote that a submission still on the GPU writes back) is copied again
// once that submission is done, and take_capture waits for it, on the replay's thread, at every capture that has one. Where
// the buffer pools have no mirror in VRAM (an integrated GPU: the Steam Deck), nothing on the GPU reads a capture's copy of a
// page: the draws bind guest memory in place, and the mirrors' syncs, the only GPU copies out of a capture's buffer, have no
// mirror to fill. Its readers are the CPU's: the replay's reads as submitted (memory_read_as_submitted) and the texture shadow.
// So a late page outside the texture storage is left as the capture copied it, noted, and copied again at the first read of
// it, after its own write-back, as the wait would have done; the texture storage's late pages wait. Once the game's
// reads of GPU results stop waiting (RX_VK_READBACK_LATE=newest), the game writes those pages again while their submission
// runs, and on the Steam Deck the capture's wait costs about 17 ms a frame of the replay's "memory sync". RX_VK_LATE_DEFER=0:
// the wait. Off where pools
// have mirrors (their syncs copy out of the captures)
namespace {
bool mirror_on();   // (below)
struct LateDefer {
    uint64_t gen = 0;             // (the capture's generation and the page's slot in its buffer: the copy that is stale)
    uint32_t slot = 0;
    uint64_t value = 0;           // (the write-back the copy missed)
};
std::unordered_map<uint32_t, LateDefer> late_defer;   // (by page; pools_mu)
int64_t st_ld_takes, st_ld_pages, st_ld_kept, st_ld_reads, st_ld_read_waits;   // (pools_mu; logged with a capture's take, every 600)
int64_t st_ld_tex;   // (late pages in a texture's storage, which wait: the replay's thread, logged with the rest)
double st_ld_read_wait_ms;
} // namespace
bool late_defer_on() {   // (readback_early.h's defer: where no pool has a mirror, as RX_VK_READBACK_EARLY unless given)
    static const bool on = [] {
        const SettingText set = setting_choice(settings_start().late_defer);   // (the late_defer setting, RX_VK_LATE_DEFER's text)
        const char* e = set.c_str();
        const bool early = readback_early_on(), rt = replay_render_thread_on();
        const bool v = readback_early::defer(e, mirror_on(), early, rt);
        logf("vk: late pages left to their reads %s", v ? (e ? "on (late_defer)" : early ? "on, with the early reads (late_defer Off: off)" : "on, with the render thread (late_defer Off: off)")
             : mirror_on() ? "off: the pools have mirrors"
             : e ? "off (late_defer)" : "off, as the early reads (late_defer On: on)");
        return v;
    }();
    return on;
}
bool late_defer_any() { return !late_defer.empty(); }
/// (pools_mu held) A read on the CPU of a page whose kept copy is late (late_defer_split): after the write-back it missed, the
/// copy taken again from guest memory, as take_capture's wait did, then no longer late
void late_defer_cpu_read(uint32_t page, uint64_t gen, uint32_t slot, VmaAllocation alloc, uint8_t* map) {
    const auto it = late_defer.find(page);
    if (it == late_defer.end()) return;
    const LateDefer d = it->second;
    late_defer.erase(it);
    if (d.gen != gen || d.slot != slot) return;   // (another capture's copy: that one is not late)
    st_ld_reads++;
    if (d.value > vk_timeline_completed()) {
        const auto tw = std::chrono::steady_clock::now();
        vk_timeline_wait(d.value);
        st_ld_read_waits++;
        st_ld_read_wait_ms += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - tw).count();
    }
    guarded_copy(map + (uint64_t)slot * 4096, (uint8_t*)host->guest_base() + ((uint64_t)page << kPageShift), 4096);
    flush_mapped_range(alloc, (uint64_t)slot * 4096, 4096);
}
/// The late pages of c that are left to their reads (indices into c.pages, into `out`), and the write-back the rest wait for (0:
/// none). A page in a texture's own storage waits: the shadow copies it at the take, for that texture's uploads. The shadow's
/// spans are the whole pools (up to 256 MB) textures were uploaded from, and the game's GPU results (the camera block, the
/// meters) share pools with textures: a page in a span but in no texture's storage is left to its reads, and the shadow lets
/// its stale copy go (take_capture's late_index). One whose write-back that wait covers anyway is copied again with the rest
uint64_t late_defer_split(const Capture& c, std::vector<uint32_t>& out, std::vector<uint64_t>& out_pv) {
    out.clear(), out_pv.clear();
    uint64_t wait = 0;
    {
        std::lock_guard sk(shadow_mu);
        RangeWalk in_tex{tex_merged};   // (c.late in address order: an ordered subset of c.pages)
        for (size_t k = 0; k < c.late.size(); k++) {
            const uint64_t a = (uint64_t)c.pages[c.late[k]] << kPageShift;
            if (in_tex.in(a) && texture_storage_any(a, 4096)) wait = std::max(wait, c.late_pv[k]), st_ld_tex++;
        }
    }
    for (size_t k = 0; k < c.late.size(); k++)
        if (c.late_pv[k] > wait) out.push_back(c.late[k]), out_pv.push_back(c.late_pv[k]);
    return wait;
}
bool take_capture(std::unique_ptr<Capture> c, uint64_t value, uint64_t completed) {
#ifdef TRACY_ENABLE
    HT_SCOPE("take_capture");
#endif
    const auto tk0 = std::chrono::steady_clock::now();
    // (the write-back diff's shadows hear of the capture's pages here, in the replay's order, not as capture_make makes it. With
    // the replay behind, the write-backs of the submissions before come after that: a page unknown to its shadow there is filled
    // from guest memory with the words the game has written since, the mirror's older ones differ from them, and the diff put
    // them back over the game's (issue 2992: torch flames). gpu/vk/tests/writeback/pending_capture.cpp)
    if (!c->pages.empty()) shadow_written(c->pages.data(), (int64_t)c->pages.size());
    bool fixed = false;   // (the late pages fixed on the GPU, no wait: late_fix_take)
    static thread_local std::vector<uint32_t> deferred;   // (indices into c->pages: late pages left to their reads)
    static thread_local std::vector<uint64_t> deferred_pv;   // (and the write-back each missed)
    deferred.clear(), deferred_pv.clear();
    if (c->late_value && c->map) {   // (the pages a submission still on the GPU writes back: see capture_make)
      if (!(fixed = late_fix_take(*c))) {
        uint64_t wait = c->late_value;
        if (late_defer_on() && c->late_pv.size() == c->late.size()) wait = late_defer_split(*c, deferred, deferred_pv);
        // (timed apart: the replay thread waits here for the GPU, the more often the fewer pools have a mirror. With
        // RX_VK_MIRROR_MB=1024 on an 8 GB card it is most of a capture's 2.4-3 ms, six submits a frame)
        if (wait) {
            const auto tw = std::chrono::steady_clock::now();
            // (HOS_FRAME_SKIP_TAIL: the newest part that writes back the pages copied again below (wb_parts: at a capture's take
            // the submissions before it are recorded whole, so a page's last note is its last writer), when every one has one: one
            // written in place has none, and waits for its submission. The submission's end would be its upscale's and its HUD's,
            // the tail the frame limiter no longer waits for)
            uint64_t part = 0;
            if (skip_tail_on()) {
                std::lock_guard wk(wb_pages_mu);
                size_t d = 0;
                for (size_t k = 0; k < c->late.size(); k++) {
                    const uint32_t i = c->late[k];
                    if (d < deferred.size() && deferred[d] == i) { d++; continue; }
                    const uint64_t pp = wb_parts.get(c->pages[i]);
                    if (!pp) { part = 0; break; }
                    part = std::max(part, pp);
                }
            }
            if (!part || vk_part_or_next_wait(part, 250000000ull) != 1) vk_timeline_wait(wait);
            st_tk_late += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - tw).count();
            st_late_wait_ns.fetch_add(std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - tw).count(),
                                      std::memory_order_relaxed);   // (longshot: the frame trace's late_wait_ms)
            st_tk_late_n++;
            uint8_t* const base = (uint8_t*)host->guest_base();
            size_t d = 0;   // (deferred: in c->late's order)
            for (uint32_t i : c->late) {
                if (d < deferred.size() && deferred[d] == i) { d++; continue; }
                guarded_copy((uint8_t*)c->map + (uint64_t)i * 4096, base + ((uint64_t)c->pages[i] << kPageShift), 4096);
            }
            flush_mapped(c->alloc, c->nbytes);
        }
      }
    }
    const auto tl = std::chrono::steady_clock::now();
    std::lock_guard lk(pools_mu);
    const auto tk_locked = std::chrono::steady_clock::now();
    st_tk_lock += std::chrono::duration<double, std::milli>(tk_locked - tl).count();
    if (!dev.index_uint8) u8_missing.update(c->pages, c->copied);
    cur_cap_value = value;
    cur_cap_gen = 0;
    // (captures past the last kKeep, or past the byte budget, retired once the work that read them is done)
    while (!cap_bufs.empty()) {
        auto oldest = cap_bufs.begin();
        const bool over = cap_bufs.size() > kKeep || cap_bytes > kCapBytesMax;
        if (!over || std::max(oldest->second.value, oldest->second.last_use) > completed) break;
        cap_buf_retire(oldest);
    }
    uint64_t g = 0;
    if (!c->pages.empty()) {
        g = ++gen_now;
        // Compare while the previous generation is still identifiable. Never
        // treat a missing, replay-patched or late snapshot as a byte baseline, nor one a write-back landed after.
        if (!dev.index_uint8 && c->map && !c->copied.empty()) {
            for (auto& [lo, p] : imported) {
                if (p.u8_hidden.empty()) continue;
                auto it = std::lower_bound(c->copied.begin(), c->copied.end(), lo >> 12);
                for (; it != c->copied.end() && (uint64_t(*it) << 12) < p.hi; ++it) {
                    const uint64_t at = uint64_t(*it) << 12;
                    if (!p.u8_overlap(at, at + 4096)) continue;
                    const auto slot = c->slots[it - c->copied.begin()];
                    const auto e = cap_entry(*it);
                    if (!e.gen || e.gen != page_gen(*it) || late_pages.count(*it) || late_defer.count(*it) ||
                        std::binary_search(c->late.begin(), c->late.end(), slot)) continue;
                    const auto prev = cap_bufs.find(e.gen);
                    if (prev == cap_bufs.end() || !prev->second.map || prev->second.replay.patched(*it) ||
                        !u8_baseline_holds_writebacks(*it, prev->second.late_done, prev->second.late_reached, prev->second.replay_seq))
                        continue;
                    p.u8_captured(at, g, protect_bare_on() && prot_page_since(*it, p.synced_gen),
                                  static_cast<const uint8_t*>(prev->second.map) + uint64_t(e.slot) * 4096,
                                  static_cast<const uint8_t*>(c->map) + uint64_t(slot) * 4096);
                }
            }
        }
        for (uint32_t p : c->pages) stamp_page(p, g);
        pages_collected += c->pages.size();
        if (fixed && late_read_same_on())   // (the pages its build fixed: their generation from here on, late_read_same)
            for (uint32_t pg : late_built)
                if (const auto lt = late_pages.find(pg); lt != late_pages.end()) lt->second.gen = g;
    }
    static thread_local std::vector<uint8_t> late_index;   // (by index in pages: a late page the GPU fixes)
    if (fixed) {
        late_index.assign(c->pages.size(), 0);
        for (uint32_t i : c->late) late_index[i] = 1;
    } else if (!deferred.empty()) {   // (a late page left to its reads, in the texture storage since the split)
        late_index.assign(c->pages.size(), 0);
        for (uint32_t i : deferred) late_index[i] = 1;
    }
    if (!c->pages.empty() && tex_capture_on()) {   // (the texture storage it took: the shadow, as of this submit)
        std::lock_guard sk(shadow_mu);
        shadow_seq++;
        // (the copies of pages no capture took in the last 256 submits go, over 32 MB of them, every 256 captures: such a page is what guest
        // memory holds (a write drops its copy), and the cap's sweep below came only at 256 MB)
        if (shadow_seq % 256 == 0 && shadow_n.load(std::memory_order_relaxed) > 8192)
            for (auto it = shadow.begin(); it != shadow.end();) {
                if (it->second.seq + 256 >= shadow_seq) { ++it; continue; }
                auto r = shadow_regions.find(it->first >> 9);
                if (r != shadow_regions.end() && --r->second == 0) shadow_regions.erase(r);
                it = shadow.erase(it);
                shadow_n--;
            }
        if (!tex_merged.empty()) {
            // (every page written since the last capture: its old copy is stale; the ones copied now replace it)
            // (longshot: those copied now are overwritten in place below, their buffers kept: erasing every written page and
            // inserting the copied ones again was a free, an allocation and two hash operations a page, for the pages the
            // game rewrites every frame. c->slots[i] is the index in c->pages of c->copied[i], in order)
            {
                RangeWalk in_tex{tex_merged};
                size_t j = 0;
                for (size_t i = 0; i < c->pages.size(); i++) {
                    if (j < c->slots.size() && c->slots[j] == i) {
                        j++;
                        continue;
                    }
                    const uint32_t p = c->pages[i];
                    if (in_tex.in((uint64_t)p << 12)) shadow_erase(p);
                }
            }
            bool swept = false;
            static int64_t st_takes, st_from_stage, st_from_map, st_cached;   // (the shadow copies by source and the takes whose buffer was cached, logged every 600 takes; shadow_mu)
            int64_t from_stage = 0, from_map = 0;
            static thread_local std::vector<CopyPair> pairs;   // (the copies, made together once the slots are known)
            pairs.clear();
            size_t i = 0;
            RangeWalk in_tex{tex_merged};   // (c->copied in address order too: a subset of c->pages)
            for (; i < c->copied.size(); i++) {
                const uint32_t p = c->copied[i];
                if (!in_tex.in((uint64_t)p << 12)) continue;
                if ((fixed || !deferred.empty()) && late_index[c->slots[i]]) {   // (its bytes are fixed on the GPU, or are to come: read from guest memory instead)
                    shadow_erase(p);
                    continue;
                }
                if (shadow_n.load(std::memory_order_relaxed) >= kShadowMax && !shadow.count(p)) {
                    if (swept) break;
                    swept = true;
                    for (auto it = shadow.begin(); it != shadow.end();) {
                        if (it->second.seq + 64 >= shadow_seq) { ++it; continue; }
                        auto r = shadow_regions.find(it->first >> 9);
                        if (r != shadow_regions.end() && --r->second == 0) shadow_regions.erase(r);
                        it = shadow.erase(it);
                        shadow_n--;
                    }
                    if (shadow_n.load(std::memory_order_relaxed) >= kShadowMax) break;
                }
                ShadowPage& slot = shadow[p];
                if (!slot.b) {
                    slot.b.reset(new uint8_t[4096]);
                    shadow_regions[p >> 9]++;
                    shadow_n++;
                }
                slot.seq = shadow_seq;
                // (the staging, ordinary RAM, when it holds the page; else the capture buffer, maybe write-combined)
                const int32_t sx = c->sidx.empty() ? -1 : c->sidx[c->slots[i]];
                if (sx >= 0) pairs.push_back({slot.b.get(), (const uint8_t*)c->stage.get() + (uint64_t)sx * 4096}), from_stage++;
                else pairs.push_back({slot.b.get(), (const uint8_t*)c->map + (uint64_t)c->slots[i] * 4096}), from_map++;
            }
            // (shadow_mu still held: no slot taken here goes before its copy; the sweep above drops only older ones)
            if (!pairs.empty()) copy_pairs(pairs.data(), (int64_t)pairs.size());
            st_from_stage += from_stage, st_from_map += from_map, st_cached += c->buf_cached ? 1 : 0;
            if (++st_takes % 600 == 0) {
                logf("vk: shadow staging (600 takes): %lld shadow copies from staging, %lld from the capture buffer; capture buffers: %lld "
                     "host-cached, %lld not (write-combined: staged)", (long long)st_from_stage, (long long)st_from_map,
                     (long long)st_cached, (long long)(600 - st_cached));
                st_from_stage = st_from_map = 0, st_cached = 0;
            }
            for (; i < c->copied.size(); i++)   // (the shadow full: the copied pages not replaced lose their old copies)
                if (in_tex.in((uint64_t)c->copied[i] << 12)) shadow_erase(c->copied[i]);
        }
    }
    const auto tk1 = std::chrono::steady_clock::now();
    if (!c->copied.empty() && g && c->map) {   // (its buffer kept with the captures, for the mirror syncs)
        CapBuf b{value, c->buffer, c->alloc, c->bsize, c->map};
        b.late_done = c->late_done, b.late_reached = c->late_reached, b.replay_seq = c->replay_seq;
        c->buffer = VK_NULL_HANDLE, c->alloc = nullptr, c->map = nullptr, c->bsize = 0;
        cap_bufs.emplace(g, std::move(b));
        cap_bytes += b.size;
        cur_cap_gen = g;
        if (!late_defer.empty())   // (a page this capture took again is no longer late in an older one)
            for (uint32_t p : c->copied) late_defer.erase(p);
        for (size_t i = 0; i < c->copied.size(); i++) cap_entry_set(c->copied[i], CapEntry{g, c->slots[i]});
        for (size_t k = 0; k < deferred.size(); k++) {   // (its late pages left to their reads: late_defer_cpu_read)
            const uint32_t p = c->pages[deferred[k]];
            const CapEntry e = cap_entry(p);
            if (e.gen == g && e.slot == deferred[k]) late_defer[p] = {g, deferred[k], deferred_pv[k]}, st_ld_kept++;
        }
    }
    if (!deferred.empty()) st_ld_takes++, st_ld_pages += (int64_t)deferred.size();
    if (fixed) late_fix_kept(c->buffer == VK_NULL_HANDLE, value);   // (the buffer kept with the captures: else nothing reads the pages)
    cap_view_bump();
    stage_put(*c);   // (the shadow's copies from it are done: copy_pairs returned)
    if (c->map) cap_buf_free(c->buffer, c->alloc, c->map, c->bsize, false, mirror_on()), c->buffer = VK_NULL_HANDLE, c->map = nullptr;
    {
        std::lock_guard lk(cap_mu);
        if (spare.size() < 8) spare.push_back(std::move(c));
    }
    {   // (every 600 takes: where a take's time went)
        const auto tk2 = std::chrono::steady_clock::now();
        static int64_t n;
        st_tk_stamp += std::chrono::duration<double, std::milli>(tk1 - tk_locked).count();
        st_tk_all += std::chrono::duration<double, std::milli>(tk2 - tk0).count();
        if (++n % 600 == 0) {
            logf("vk: a capture taken (ms): all %.3f; GPU wait for late pages %.3f (%lld of 600 takes), pools lock %.3f, retires "
                 "and stamps %.3f, bytes copied %.3f; %zu kept (%llu MB), %zu spare buffers, %zu texture pages copied (%llu MB)",
                 st_tk_all / 600, st_tk_late / 600, (long long)st_tk_late_n, st_tk_lock / 600, st_tk_stamp / 600, st_tk_copy / 600,
                 cap_bufs.size(), (unsigned long long)(cap_bytes >> 20), cap_free.size(), shadow_n.load(std::memory_order_relaxed),
                 (unsigned long long)(shadow_n.load(std::memory_order_relaxed) >> 8));
            st_tk_all = st_tk_stamp = st_tk_copy = st_tk_late = st_tk_lock = 0, st_tk_late_n = 0;
            if (late_defer_on()) {   // (and the late pages left to their reads; a copy no read came for, gone with its capture)
                std::erase_if(late_defer, [](const auto& kv) { return !cap_bufs.count(kv.second.gen); });
                logf("vk: late pages left to their reads (600 takes): %lld pages in %lld takes (%lld kept with their capture), %lld "
                     "read on the CPU, %lld of them waited (%.2f ms in all); %zu still late; %lld late pages in a texture's storage "
                     "waited at the take", (long long)st_ld_pages, (long long)st_ld_takes, (long long)st_ld_kept, (long long)st_ld_reads,
                     (long long)st_ld_read_waits, st_ld_read_wait_ms, late_defer.size(), (long long)st_ld_tex);
                st_ld_pages = st_ld_takes = st_ld_kept = st_ld_reads = st_ld_read_waits = st_ld_tex = 0, st_ld_read_wait_ms = 0;
            }
        }
    }
    return true;
}
namespace {
// (RX_VK_LATE_AT_REPLAY=0: the late pages as capture_make found them alone, as before. Only where the late pages are
// handled at the take at all, RX_VK_CAPTURE_WAIT's 2, its default)
bool late_at_replay_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_LATE_AT_REPLAY");
        const char* w = getenv("RX_VK_CAPTURE_WAIT");
        return (!e || !env_value_off(e)) && (!w || atoi(w) == 2);
    }();
    return on;
}
// (RX_VK_LATE_AT_REPLAY=2, a test: a page whose newest write the GPU made in place is late at the replay too, as it is
// when capture_make finds it. Nothing can say which words such a write wrote, so its capture waits for it at the take:
// off until a run with RX_VK_MEM_CHECK says how many there are (its "in place" candidates) and what they lose)
bool late_at_replay_in_place() {
    static const bool on = getenv("RX_VK_LATE_AT_REPLAY") && atoi(getenv("RX_VK_LATE_AT_REPLAY")) == 2;
    return on;
}
/// (longshot) A capture's late pages completed, on the replay's thread, before it is taken (late_replay.h has the why).
/// The rule: when a capture is taken, every page of it that a mirror's write-back wrote after the GPU's progress at the
/// capture (late_done) is late. capture_make can only know the write-backs recorded when the game's thread made the
/// capture, and with the render thread the submissions just before this one were not recorded yet: their pages were
/// not late, and the mirror sync copied the capture's older words over what the GPU had written there. Here every
/// submission before this capture's own is recorded (the takes are in the order of the submits), so wb_pages holds all
/// their write-backs. The pages found here go the late pages' ways like the others (take_capture: the fix on the GPU,
/// else the wait), and the fix keeps their CPU words as submitted (late_fix_build: late_new).
/// Only with mirrors: without one nothing is synced over the GPU's words. Not a page whose newest write is in place.
///
/// Whose word a late page keeps, word by word, and why a CPU write of the same value as before is not lost by it (the
/// case that undid the sync by changed words: a counter the GPU fills and the game sets back to 0 reads "unchanged" to any
/// compare of the CPU's values). No value of the CPU's is compared here. The page's copy holds the CPU's words as they
/// were at the submit. A word of it is replaced only where a diff write-back of a submission k stamped it with
/// k > late_done (late_fix.comp: int(stamp - after) > 0, after = late_done for these pages), and then by the shadow's
/// word, the newest value a write-back put in guest memory. Every other word stays the capture's, zero or not, changed
/// or not. So the question is only the order of the CPU's write and submission k's, and it is the order they had on
/// this PC:
///  - the CPU wrote the word after k's write-back landed (it read the GPU's count, then set it to 0): k was done before
///    the write, so before capture_make read the GPU's progress (late_done is the timeline's counter read there, after
///    every write of the game's thread that the capture holds). k <= late_done: no word is taken from k, and the page
///    is not late for k at all. The capture's 0 goes to the mirror.
///  - the CPU wrote the word before k was done, k's write-back landing after: k > late_done, the word is stamped k
///    and takes k's value. Guest memory itself holds k's value over the CPU's by then, as shared memory would.
/// What it rests on, and where it can still be wrong:
///  - late_done must not be behind the GPU: a write-back already in guest memory that late_done does not count would
///    be put over a CPU write made after it. It is read from the semaphore, not kept; the gap left is between the
///    write-back's copy running and its submission's signal, and only for a write the CPU made without waiting for k.
///  - a write the CPU makes without waiting for the GPU, while k runs, has no order on the console either. The late
///    pages have always given such a word to the GPU (capture_make's own late pages are copied again from guest
///    memory after k); this completes their list by the same rule and adds no order of its own. It is nearer the
///    submit than they are: their second copy takes the CPU's words of later frames too.
///  - the stamps are a compare of the GPU's values: a write-back that finds the mirror's word equal to its shadow's
///    writes and stamps nothing, so a word k wrote with the value the shadow already had stays the capture's. That is
///    the write-back diff's own limit (guest memory holds the same), not this function's.
///  - a page that cannot be merged this way (no stamps yet, a whole copy or a write in place since late_done) goes the
///    other late pages' way: copied again from guest memory once k is done, by the same order.
void capture_late_at_replay(Capture& c) {
    c.late_new.clear();
    if (!late_at_replay_on() || !mirror_on() || c.pages.empty() || !c.map) return;
    uint64_t newest = 0;
    {
        std::lock_guard lk(wb_pages_mu);
        if (wb_pages.empty()) return;
        // (RX_VK_LATE_BY_PART: a write-back whose part was done when the capture was made, by the timeline as capture_make read
        // it, is in the capture's copy: as one done by late_done. A part recorded since has a later place than it read)
        newest = late_replay::complete(c.pages, c.late_done, c.late, c.late_pv, c.late_new, c.sidx,
                                       [&c](uint32_t pg) {
                                           return late_landed_by_part(pg, c.late_done, c.late_reached) ? c.late_done : wb_pages.get(pg);
                                       },
                                       [in_place = late_at_replay_in_place()](uint32_t pg) { return in_place ? 0 : wb_direct.get(pg); });
    }
    if (newest > c.late_value) c.late_value = newest;
    if (mem_check_on() && !c.late_new.empty()) mem_checker().late_at_replay(c.late_new.size());
    {   // (every 600 takes: how many pages only the replay found late)
        static int64_t takes, with, pages;
        takes++, with += !c.late_new.empty(), pages += (int64_t)c.late_new.size();
        if (takes % 600 == 0) {
            logf("vk: late pages found at the replay (600 takes): %lld pages in %lld takes (RX_VK_LATE_AT_REPLAY=0: only the ones "
                 "the capture found)", (long long)pages, (long long)with);
            with = pages = 0;
        }
    }
}
/// (RX_VK_MEM_CHECK) A take, of capture c (null: the queue was empty): not while a recording is open, the capture the
/// submission's own submit made (memory_check_expect_capture), and its pages for the mirror syncs' checks
void mem_check_take(const Capture* c, uint64_t value) {
    const bool known = mem_check_expected_known;
    mem_check_expected_known = false;
    mem_checker().take(c ? c->check_seq : 0, known, mem_check_expected_seq, mem_check_recording_open(), value);
    if (c)
        mem_checker().take_pages(c->pages.data(), c->pages.size(), c->copied.data(), c->copied.size(), c->late.data(),
                                 c->late.size(), c->late_done, c->late_reached);
}
} // namespace
bool memory_take_capture(uint64_t value, uint64_t completed) {
    if (completed > mem_completed) mem_completed = completed;
    if (!capture_on()) return false;
    std::unique_ptr<Capture> c;
    {
        std::lock_guard lk(cap_mu);
        if (!captures.empty()) {
            c = std::move(captures.front());
            captures.pop_front();
            captures_taking++;   // (out of `captures`, its pages not stamped yet: memory_u8_read)
        }
    }
    struct Taken {   // (stamped by take_capture, or never: the count back however it ends)
        bool on;
        ~Taken() { if (on) { std::lock_guard lk(cap_mu); captures_taking--; } }
    } taken{c != nullptr};
    if (c) capture_late_at_replay(*c);   // (before the check hears of the take: its late pages, complete)
    if (mem_check_on()) mem_check_take(c.get(), value);
    if (!c) return false;
    return take_capture(std::move(c), value, completed);
}
/// (longshot) A capture made and taken at once, for a submission going on from a wait the CPU's signal met
/// (vk_replay.cpp resume_queue): the CPU's writes up to that signal, which the console's GPU reads after its wait
bool memory_capture_now(uint64_t value, uint64_t completed) {
#ifdef TRACY_ENABLE
    HT_SCOPE("memory_capture_now");
#endif
    if (completed > mem_completed) mem_completed = completed;
    std::unique_ptr<Capture> c = capture_make();
    const uint64_t made = c ? c->begun : 0;
    if (c && mem_check_on()) {   // (RX_VK_MEM_CHECK: made and taken here, its own pair)
        c->check_seq = mem_checker().capture_made();
        mem_check_expected_seq = c->check_seq, mem_check_expected_known = true;
        mem_check_take(c.get(), value);
    }
    const bool taken = c && take_capture(std::move(c), value, completed);
    scanned_queued(made);   // (its pages stamped by now: memory_u8_read)
    return taken;
}

/// made: a mirror buffer of the whole range already allocated (bg_drain, before it retires the mirrors it takes in)
bool mirror_make(Pool& pool, VkBuffer made = VK_NULL_HANDLE, VmaAllocation made_alloc = nullptr);   // (below)
bool mirror_fits(uint64_t size, uint64_t heat, uint64_t take);   // (below: and asks first whether it can)
void publish_cap_ranges();   // (below)
namespace {

/// The imported pool holding [guest, guest + size) (imported now if it was not yet); null outside the pools.
/// pools_mu held.
Pool* pool_cache[4096];   // (by 64 KB page: the pools buffer bindings hit lately)
std::atomic<uint64_t> pools_gen{1};   // (bumped when a pool leaves the table: the recording threads' caches go stale)
struct TlPool {
    Pool* p;
    uint64_t gen;
};
thread_local TlPool tl_pools[1024];   // (by 64 KB page, read without the lock)

Pool* pool_of(uint64_t guest, uint64_t size) {
    if (!size || size > UINT64_MAX - guest) return nullptr;
    alias_dirty = true;   // (a binding: what it binds, and the page table, are reached by recorded work from here on: memory_admit)
    if (last_pool && guest >= last_pool->lo && guest + size <= last_pool->hi) return last_pool;
    Pool*& slot = pool_cache[(guest >> 16) & 4095];
    if (slot && guest >= slot->lo && guest + size <= slot->hi) return last_pool = slot;
    Pool* found = pool_lookup(guest, size);
    if (found) slot = found;
    return found;
}

// ---- pools imported in the background: an import took 5-45 ms (the driver locks the pages; the game's threads keep
// the address space busy committing theirs), and the game makes ~13 pools a second. The host says when the game makes
// one (memory_pool_created), a thread of ours imports it, and a lookup that finds one under way waits for it rather
// than importing it again. Imports made are handed over in a list (the lookup holds pools_mu, the thread never). ----
std::mutex bg_mu;
std::condition_variable bg_cv, bg_done_cv;
std::deque<std::pair<uint64_t, uint64_t>> bg_queue;
std::map<uint64_t, uint64_t> bg_inflight;   // [lo, hi) queued or being imported, under bg_mu
std::vector<std::pair<uint64_t, Pool>> bg_ready;
int64_t st_bg_imports, st_bg_waits, st_prefetch_sent, st_prefetch_used, st_prefetch_dropped;
int64_t st_bg_grow_sent, st_bg_grown;   // (import_grow.h: sent grown over an import, and drained taking one in)
// (a take-in over a mirror: the new pool's made at once, or refused (wanted); a drain that kept one for a binding's, and a
// lookup that had waited for an import that drain kept: it imports its own range)
int64_t st_bg_mirrored, st_bg_mirror_refused, st_bg_mirror_failed, st_bg_later, st_bg_wait_later;
/// (pools_mu's) gpu_buffer_bind's lookups: the drain may make a mirror there, in the recording's uploads, as the binding does
/// (import_grow.h takes_in's may_mirror). Not pool_of's other callers: a shader's pointer search, a texel view, the table's
/// cover check, some on another thread or outside a recording
bool drain_may_mirror;
extern bool mirror_upload;   // (below: a submission is being recorded)
extern uint64_t mirror_epoch;   // (below)
extern std::vector<Pool*> mirror_wanted;   // (below)
int64_t st_bg_grow_refused[import_grow::kWhys];   // (by import_grow.h's Why: bindings next to an import left to the replay)
uint64_t bg_current = UINT64_MAX;   // (the start of the import the thread is making, under bg_mu; none: UINT64_MAX)
/// (RX_VK_ASYNC_GROW, import_grow.h: read once. Off under RX_VK_FOLLOW_STORES=1 too: a shader's store through the page table
/// into a neighbour is noted nowhere (import_grow.h, Import::writing), so a copy served beside it could miss it)
bool async_grow_on() {
    static const bool on = env_on_or("RX_VK_ASYNC_GROW", 1) && !env_on_or("RX_VK_FOLLOW_STORES", 0);
    // (alias isolation, macOS: bg_drain drops an import over another, so one grown over its neighbour would be sent again by
    // every binding there, never imported; left to the synchronous path, as before growth. The cold review of #3412's takeover)
    return on && !alias_isolation;
}
// (longshot, #859) pool_lookup's import attempts, counted apart by how they ended: made, refused by the driver (import_pool
// failed after asking it), or held: the range failed within ImportHolds::kGapMs, so import_pool returned at once without
// asking the driver. A held retry is no import: counted as one, a range the driver refused showed as a million imports in
// 0.0 ms. Read at close (import_stats_log) from another thread, so atomic.
std::atomic<int64_t> st_imports_made{0}, st_imports_refused{0}, st_imports_held{0};
void bg_main();
void bg_start() {   // (bg_mu held)
    static bool started;
    if (!started) {
        started = true;
        thread_stack::thread(bg_main).detach();
    }
}

void bg_main() {
    SetThreadDescription(GetCurrentThread(), L"mkw_vk imports");
    import_bg_thread = true;   // (its imports wait for the replay's: import_pool's turn)
    for (;;) {
        std::pair<uint64_t, uint64_t> r;
        {
            std::unique_lock lk(bg_mu);
            bg_cv.wait(lk, [] { return !bg_queue.empty(); });
            r = bg_queue.front();
            bg_queue.pop_front();
            bg_current = r.first;
        }
        Pool p;
        const bool ok = import_pool(r.first, r.second, p);
        std::lock_guard lk(bg_mu);
        p.prefetched = true;
        if (ok) bg_ready.push_back({r.first, std::move(p)}), st_bg_imports++;
        bg_inflight.erase(r.first);
        bg_current = UINT64_MAX;
        bg_done_cv.notify_all();
    }
}

/// The imports the thread made, into the table (pools_mu held); one already there makes the new one redundant
void bg_drain() {
    std::vector<std::pair<uint64_t, Pool>> ready, later;
    {
        std::lock_guard lk(bg_mu);
        if (bg_ready.empty()) return;
        ready.swap(bg_ready);
    }
    const bool may_mirror = drain_may_mirror && mirror_on() && mirror_upload;
    bool made = false;
    for (auto& [lo, p] : ready) {
        auto imp = imported.find(lo);
        if (imp != imported.end() && imp->second.hi >= p.hi) {
            destroy_import(p);   // (the one release of an import's owner: its view and backing on Apple, vk_memory.cpp)
            continue;
        }
        // (the imports it overlaps: taken in when it holds each whole and none has bytes the GPU wrote, as pool_lookup's merge
        // takes them in (one grown over them, import_in_background); else it is dropped and the pools stay as they are (amd-fix:
        // a chunk imported ahead that an import made since covers in part). One with a mirror made: taken in only where the new
        // pool's mirror can be made at once, below; else kept for a drain at a binding. With RX_VK_ASYNC_GROW=0 only the one at
        // its start, as before growth. import_grow.h takes_in)
        std::vector<std::map<uint64_t, Pool>::iterator> over;
        std::vector<import_grow::Import> spans;
        bool mirrored = false, wanted = false;   // (taken in: one with its mirror made; one whose mirror was wanted)
        uint64_t heat = 0;                         // (theirs, the new pool's: mirror_fits and mirror_make ask by it)
        for (auto o = imported.lower_bound(p.hi); o != imported.begin();) {
            --o;
            if (o->second.hi <= p.lo) {
                if (import_reach::beyond(live_reach, o->second.lo, p.lo)) break;   // (none further down reaches p.lo)
                continue;
            }
            const Pool& q = o->second;
            const uint64_t q_heat = __atomic_load_n(&q.heat, __ATOMIC_RELAXED);
            over.push_back(o), spans.push_back({q.lo, q.hi, q.gpu_only, q.gpu_written, q.mstate == Pool::MIRROR_ON,
                                                q.direct_write_value > mem_completed, q.direct_write_epoch == mirror_epoch, q_heat});
            mirrored |= q.mstate == Pool::MIRROR_ON, wanted |= q.mstate == Pool::MIRROR_WANTED, heat += q_heat;
        }
        // (alias isolation, macOS only: one memory over the same guest bytes in a handoff epoch. One replacing the import at its
        // start, over another, over bytes a memory retired, evicted or queued dead in this handoff epoch still holds
        // (alias_conflict, over its memory's bytes: on Apple its whole backing), or over a segmented domain (seg_overlaps) is
        // dropped, and the planner grows the import when an operation needs it: no growth here)
        if (alias_isolation) {
            bool aliased = false;
            if (over.empty() && imp == imported.end()) {
                uint64_t bytes_lo = p.lo, bytes_hi = p.hi;
#if defined(__APPLE__)
                if (const auto& k = p.import_view.backing) bytes_lo = std::min(bytes_lo, k->lo), bytes_hi = std::max(bytes_hi, k->hi);
#endif
                aliased = alias_conflict(bytes_lo, bytes_hi) || seg_overlaps(p.lo, p.hi);
            }
            if (!over.empty() || imp != imported.end() || aliased) {
                st_prefetch_dropped++;
                destroy_import(p);
                continue;
            }
        }
        // (over a mirror, the new pool's must be made before the old ones are retired: retired, the page table points at the
        // import, guest memory the game's threads write for their next frames. Where it would otherwise be taken in,
        // mirror_fits asks what mirror_make would refuse before it allocates (the budget, the hot pools' share with the heat
        // of what it takes in, RX_VK_MIRROR_TIGHT, over 1 GB) for the whole range; the old mirrors are kept to inherit, so
        // retiring them gives no room back. Then its buffer is allocated before anything is retired: a driver that refuses the
        // VRAM drops the import too, and the range is held so the next binding is served its copy, nothing sent (BeanBot's L1
        // and F1 on #3412). import_in_background asks the same before it sends, so a drop here is rare, not a loop)
        import_grow::Take take = import_grow::takes_in(p.lo, p.hi, spans, async_grow_on(), may_mirror);
        p.heat = heat;   // (not published yet: no other thread reads it)
        bool fits = true;
        if (take == import_grow::Take::kIn && mirrored) {   // (may_mirror: else kept for later)
            fits = mirror_fits(p.hi - p.lo, heat, p.hi - p.lo);
            if (!fits) take = import_grow::takes_in(p.lo, p.hi, spans, async_grow_on(), may_mirror, false);
        }
        if (take == import_grow::Take::kLater) {
            st_bg_later++;
            later.emplace_back(lo, std::move(p));
            continue;
        }
        if (take == import_grow::Take::kDrop) {
            st_prefetch_dropped++;
            if (mirrored && !fits) st_bg_mirror_refused++;   // (its mirror would not fit: the pools stay as they are)
            destroy_import(p);
            continue;
        }
        VkBuffer mirror_buf = VK_NULL_HANDLE;   // (the new pool's mirror, whole: allocated before the old ones are retired)
        VmaAllocation mirror_mem = nullptr;
        if (mirrored && !create_device_buffer(p.hi - p.lo, pool_usage(), mirror_buf, mirror_mem)) {
            st_prefetch_dropped++, st_bg_mirror_failed++;   // (the pools, their mirrors and the page table stay as they are)
            {   // (held for growth only: the next binding there is served its copy, kHeld, nothing sent. Not import_holds: the
                // driver refused VRAM, not the import, and a binding that may not take a copy still imports synchronously)
                std::lock_guard lk(import_holds_mu);
                grow_holds.deny_for(p.lo, p.hi, import_now_ms());
            }
            destroy_import(p);
            continue;
        }
        const bool at_start = imp != imported.end();   // (before the loop: retire_pool takes imp out of the table)
        // (what is known of them comes with them, as with pool_lookup's merge: how often the range was trimmed, the GPU's
        // writes in place; and when they were last bound: a pool taken in is in use, where one imported ahead and never bound is
        // idle at once (imports_give_back), its range then imported again at the next binding, on the replay thread.
        // pool_lookup's caller stamps its pool at the binding)
        for (auto o : over)
            p.u8_inherit(o->second), p.gpu_only |= o->second.gpu_only, p.gpu_written |= o->second.gpu_written, p.trims = std::max(p.trims, o->second.trims),
                p.trim_epoch = std::max(p.trim_epoch, o->second.trim_epoch), p.last_value = std::max(p.last_value, o->second.last_value),
                p.direct_write_value = std::max(p.direct_write_value, o->second.direct_write_value),
                p.direct_write_epoch = std::max(p.direct_write_epoch, o->second.direct_write_epoch), retire_pool(o);
        if (over.size() > (at_start ? 1u : 0u)) st_bg_grown++;
        Pool& n = imported_add(std::move(p))->second;
        guest_pages_set(n.lo, n.hi, n.address);
        // (over a mirror: the new pool's made now in the buffer allocated above, as gpu_buffer_bind makes one at a first binding,
        // with the GPU's contents of the mirrors it took in (retire_pool keeps them to inherit); the page table then points at
        // it, never at guest memory in between. takes_in kept it for a later part where one it takes in was written in place
        // (mirror_make's guard, as the binding's), so that guard holds here; were it to fail, the buffer goes back and the
        // mirror is wanted, made at the next submission's start, as one wanted that it took in)
        if (mirror_buf && n.direct_write_epoch != mirror_epoch && mirror_make(n, mirror_buf, mirror_mem)) made = true, st_bg_mirrored++;
        else if (mirror_buf) destroy_buffer(mirror_buf, mirror_mem), st_bg_mirror_failed++;
        if ((mirrored || wanted) && n.mstate == Pool::MIRROR_NONE) {
            n.mstate = Pool::MIRROR_WANTED;
            mirror_wanted.push_back(&n);
        }
    }
    if (made) publish_cap_ranges();
    if (!later.empty()) {   // (behind any the thread made meanwhile)
        std::lock_guard lk(bg_mu);
        for (auto& r : later) bg_ready.push_back(std::move(r));
    }
}

/// (amd-fix) An import on the replay thread stalled it 20-75 ms on an RX 9060 XT (the driver locks the chunk's pages, the
/// commit of fresh ones), a tiny uniform buffer's binding as long, ~40 times entering Kokiri: hitches. The chunks next to
/// one imported on demand, inside the game's pools, are imported ahead by the background thread; a lookup that needs one
/// still under way waits for it (less than importing it), and a chunk imported ahead and first bound sends for its own
/// neighbours. RX_VK_PREFETCH_CHUNKS: how many on each side (default 0: off, the background imports slowed the replay thread's own to 80-127 ms on AMD). (pools_mu held)
void prefetch_chunks(uint64_t lo, uint64_t hi, uint64_t chunk) {
    static const int n = getenv("RX_VK_PREFETCH_CHUNKS") ? std::max(0, atoi(getenv("RX_VK_PREFETCH_CHUNKS"))) : 0;
    if (n <= 0 || !chunk || !dev.external_memory_host || hi <= lo) return;
    auto in_game_pool = [](uint64_t a, uint64_t b) { return GuestPool::overlapping(guest_pools, a, b); };
    auto imported_over = [](uint64_t a, uint64_t b) {
        for (auto o = imported.lower_bound(b); o != imported.begin();) {
            --o;
            if (o->second.hi > a) return true;
            if (import_reach::beyond(live_reach, o->second.lo, a)) break;
        }
        return false;
    };
    std::vector<std::pair<uint64_t, uint64_t>> want;
    for (int k = 0; k < n; k++) {
        const uint64_t up = hi + (uint64_t)k * chunk;
        if (up < UINT64_MAX - chunk) want.push_back({up, up + chunk});
        const uint64_t down = (uint64_t)(k + 1) * chunk;
        if (lo >= down) want.push_back({lo - down, lo - down + chunk});
    }
    std::lock_guard lk(bg_mu);
    for (const auto& [a, b] : want) {
        if (b > (1ull << 40) || !in_game_pool(a, b) || imported_over(a, b)) continue;
        if (bg_inflight.contains(a)) continue;
        if (bg_inflight.size() >= 16) break;
        bg_start();
        bg_inflight.emplace(a, b);
        bg_queue.push_back({a, b});
        st_prefetch_sent++;
    }
    bg_cv.notify_one();
}

/// (imports by chunk (RX_VK_IMPORT_CHUNK_MB), not by pool: each import cost 5-45 ms in the driver, more as their number grew,
/// and the game makes ~13 pools a second; a chunk covers the pools after it at no cost)
/// (longshot) 4 MB, not 16: a pool's VRAM mirror is its import's whole range, and with 16 MB chunks 28-39% of the mirrors'
/// bytes were outside every game pool (DLAA 2560 x 1440: 459 of 1,666 MB in a Hyrule Field walk, up to 925 MB after Castle
/// Town to the field). At 4 MB the mirrors were 1,236-1,268 MB against 1,645-1,657 in the same walk, at the same frame rate
/// (58.1-58.6 against 58.2-59.0 fps); in Kokiri Forest 843 MB against 1,154; with a 6 GB allowance the VRAM peak stayed under
/// it (5,865-5,887 MB against 6,129-6,135) and the GPU's longest frame was 12.5-13.5 ms against 21.7-24.1 (the frame rate
/// went either way: 53.0 / 52.4 fps against 50.3 / 54.9). It takes ~50% more imports (91-94 against 59-65 in five minutes,
/// 0.8 s of driver time in all against 0.7, each one shorter): span_game_pools still takes a pool across a chunk's end into
/// one import. Only where the pools have mirrors (mirror_on): without them a chunk's padding costs no VRAM, and smaller chunks
/// would only mean more imports. RX_VK_IMPORT_CHUNK_MB=16: as before
bool mirror_on();
uint64_t import_chunk() {
    // (the import_chunk_mb setting, RX_VK_IMPORT_CHUNK_MB: 0 Auto; else the MB plus one, 1 by pool)
    static const uint64_t chunk =
        (uint64_t)(settings_start().import_chunk_mb > 0 ? settings_start().import_chunk_mb - 1 : mirror_on() ? 4 : 16) << 20;
    return chunk;
}
/// (longshot) A game pool across a chunk's end had each chunk imported on its own, at the first binding in it, and a later
/// binding across the end imported the two again as one, on the replay thread: the game's 16 MB pool at 0x1021745000 bound at
/// 0x1021ffff00+0x160 across 0x1022000000, 130-147 ms, the one hitch of a panning run in Kokiri. Up to this size an import
/// takes the chunks of the game pools across its ends too (the import_span_mb setting, RX_VK_IMPORT_SPAN_MB: 0 Auto, 64;
/// else the MB plus one, 1 not)
uint64_t import_span() {
    static const uint64_t span = (uint64_t)(settings_start().import_span_mb > 0 ? settings_start().import_span_mb - 1 : 64) << 20;
    return span;
}
/// [lo, hi), chunk-aligned, grown over the game pools that run across its ends, while it stays within import_span (pools_mu held)
void span_game_pools(uint64_t& lo, uint64_t& hi, uint64_t chunk) {
    const uint64_t span = import_span();
    if (!chunk || hi - lo >= span) return;
    for (bool grew = true; grew;) {
        grew = false;
        for (const uint64_t e : {lo, hi}) {
            // (a pool across e that fits starts above e - span: the pools from there to e, as the host's may overlap)
            auto g = std::upper_bound(guest_pools.begin(), guest_pools.end(), e, [](uint64_t v, const GuestPool& p) { return v < p.lo; });
            while (g != guest_pools.begin()) {
                --g;
                if (g->lo + span <= e) break;
                if (g->lo >= e || g->hi <= e) continue;
                const uint64_t nlo = std::min(lo, g->lo / chunk * chunk), nhi = std::max(hi, (g->hi + chunk - 1) / chunk * chunk);
                if (nhi - nlo > span || (nlo == lo && nhi == hi)) continue;
                lo = nlo, hi = nhi, grew = true;
            }
        }
    }
}

// ---- (longshot) Admission's state (memory_admit, below): the guard's debts and the counts (pools_mu held) ----
struct AdmitRange { uint64_t lo, hi; bool written; DemandClass cls = DemandClass::Storage; };   // (a debt's class: unknown, the least)
std::vector<AdmitRange> admit_debt;   // (ranges the guard refused outside an admission: the next admission plans them too)
AdmissionStats admit_st;
// ---- (longshot) SegMem: segmented domains (reports/2026-11-14-full-range-design.md 2.1, 2.3, 5.3-5.5) ----
// A connected guest span one operation needs that is larger than one import (max_import_size) is a segmented domain: disjoint,
// adjacent segments, each an ordinary Pool in imported of at most the cap, cut where span_segments::plan puts them (the
// operation's views kept whole where they can be, the domain's previous cuts kept unless moving one is worth a handoff, a
// segment more where it pays). A segment's page-table entries, mirror, write-backs and retirement are every Pool's. A view
// inside one segment binds as any other; one across a cut is never one memory: its consumer binds it piece by piece
// (gpu_span_bind, from its failure branch). Only under alias isolation, and only at an operation's admission (memory_admit):
// the one place a domain is planned or its cuts move, never while recorded work runs.
struct SegDomain {
    uint64_t lo = 0, hi = 0;      // [lo, hi), larger than one import when it was planned
    std::vector<uint64_t> cuts;   // span_segments::plan's: segment 0 [lo, cuts[0]), segment j [cuts[j-1], cuts[j]), the last to hi
    uint64_t cut_gen = 0;         // (a new one whenever the cuts change: a consumer's remembered layout is stale)
    uint32_t extra = 0, cut = 0, moved = 0;   // (its plan's segments beyond the fewest, views across a cut, cuts moved: the log)
};
std::vector<SegDomain> seg_domains;   // (pools_mu) disjoint, by lo
// (C0: seg_domains.size(), stored by seg_commit, the one place the domain set changes: gpu_span_any reads it without the lock)
std::atomic<uint32_t> seg_live_domains{0};
int64_t st_seg_straddles = 0;         // (bindings across a cut refused as one memory)
/// The domain holding [lo, hi) whole, or null (pools_mu held)
const SegDomain* seg_domain_of(uint64_t lo, uint64_t hi) {
    for (const SegDomain& d : seg_domains)
        if (d.lo <= lo && hi <= d.hi) return &d;
    return nullptr;
}
/// [lo, hi) in a segmented domain across one of its cuts: never one memory (pools_mu held)
bool seg_straddles(uint64_t lo, uint64_t hi) {
    const SegDomain* d = seg_domain_of(lo, hi);
    if (!d) return false;
    const auto c = std::upper_bound(d->cuts.begin(), d->cuts.end(), lo);
    return c != d->cuts.end() && *c < hi;
}
/// A binding across a cut, asked of pool_lookup: not planned, not owed to an admission (it is admitted: as the segments it
/// spans), and not silent: its consumer binds it piece by piece (gpu_span_bind) from its failure branch (pools_mu held)
void seg_straddle_refused(uint64_t lo, uint64_t hi) {
    st_seg_straddles++;
    static int logged;
    if (logged++ < 40 || st_seg_straddles % 1000 == 0)
        logf("vk: binding %#llx+%#llx is across a segment's cut: not one memory, its pieces are (gpu_span_bind) (%lld so far)",
             (unsigned long long)lo, (unsigned long long)(hi - lo), (long long)st_seg_straddles);
}
/// [lo, hi) over a segmented domain's bytes (pools_mu held)
bool seg_overlaps(uint64_t lo, uint64_t hi) {
    for (const SegDomain& d : seg_domains)
        if (d.lo < hi && lo < d.hi) return true;
    return false;
}

/// The import pool_lookup binds [lo, hi) from (pools_mu held): one holding the whole range (the last starting at or below lo, or one
/// further down: import_reach.h), else the one at the range's first chunk, which a new import takes in. covers: it holds the whole
/// range. (chunk 0, RX_VK_IMPORT_CHUNK_MB=0: imports are whole game pools, found by their start)
std::map<uint64_t, Pool>::iterator import_for(uint64_t lo, uint64_t hi, uint64_t chunk, bool& covers) {
    auto imp = imported.end();
    if (chunk) {
        for (auto c = imported.upper_bound(lo); c != imported.begin();) {
            --c;
            if (c->second.hi >= hi) {
                imp = c;
                break;
            }
            if (import_reach::beyond(live_reach, c->second.lo, hi)) break;   // (none further down reaches hi)
        }
        if (imp == imported.end()) imp = imported.find(lo / chunk * chunk);   // (a smaller one there: made again, larger)
    } else {
        imp = imported.find(lo);
    }
    covers = imp != imported.end() && imp->second.lo <= lo && imp->second.hi >= hi;
    return imp;
}

// The import a range needs. The new pool takes in every imported pool its range overlaps, and they are retired: the imported pools
// stay disjoint. A range crossing a chunk's end made the chunk's pool again, larger, over the next chunk, whose own pool stayed:
// two mirrors of the same memory. MKW's GPU culling wrote its instance data (a 2.4 MB storage buffer) through one, the draws read
// it through the other, synced from guest memory before the submission's write-back: the instances of a frame before or older,
// objects popping in and out, one-frame flashes. pool_lookup and memory_admit plan it the same way, here.
struct ImportPlan {
    uint64_t lo = 0, hi = 0;
    std::vector<uint64_t> overlapped;   // (the imports it takes in, by start: retired once it is made)
    bool escaped = false;               // (over kMergeMax: the chunks alone, the other imports it overlaps left as they are)
    bool touches_neighbour = false;     // (spanned: only the span's padding past [want_lo, want_hi) reached a live import)
};
constexpr uint64_t kMergeMax = 1ull << 30;   // (no merge larger: then as before, the chunk's pool alone, overlaps logged)
/// [pl.lo, pl.hi) grown over every import it overlaps until none reaches past it; those imports in pl.overlapped (pools_mu held).
/// want_lo < want_hi: the chunks the binding needs, so that an import only the padding reaches sets pl.touches_neighbour
void grow_over_imports(ImportPlan& pl, uint64_t want_lo = 0, uint64_t want_hi = 0) {
    for (bool grew = true; grew;) {
        grew = false;
        pl.overlapped.clear();
        auto it = imported.lower_bound(pl.hi);   // (the pools starting below hi, the last ones first)
        while (it != imported.begin()) {
            --it;
            if (it->second.hi <= pl.lo) {
                if (import_reach::beyond(live_reach, it->second.lo, pl.lo)) break;   // (none further down reaches lo)
                continue;
            }
            // A larger span anticipates future bindings. If only that padding reaches a live import, the caller may keep the
            // neighbour and plan just the chunks this binding needs (pool_lookup). A real crossing still merges the imports
            if (want_lo < want_hi && (it->second.hi <= want_lo || it->second.lo >= want_hi)) pl.touches_neighbour = true;
            pl.overlapped.push_back(it->first);
            if (it->second.lo < pl.lo) pl.lo = it->second.lo, grew = true;
            if (it->second.hi > pl.hi) pl.hi = it->second.hi, grew = true;
        }
    }
}
/// The import of the chunks [want_lo, want_hi) (keep: the import at want_lo it remakes larger, or null); spanned: with the game
/// pools across its ends (span_game_pools) (pools_mu held)
ImportPlan plan_import(uint64_t want_lo, uint64_t want_hi, const Pool* keep, uint64_t chunk, bool spanned) {
    ImportPlan pl;
    pl.lo = want_lo, pl.hi = std::max(want_hi, keep ? keep->hi : 0);
    if (spanned && chunk) span_game_pools(pl.lo, pl.hi, chunk);
    if (spanned) grow_over_imports(pl, want_lo, want_hi);
    else grow_over_imports(pl);
    if (pl.hi - pl.lo > kMergeMax) {
        static int logged_big;
        if (logged_big++ < 8)
            logf("vk: pool %#llx..%#llx would take in %zu pools, %llu MB: left overlapping", (unsigned long long)pl.lo,
                 (unsigned long long)pl.hi, pl.overlapped.size(), (unsigned long long)((pl.hi - pl.lo) >> 20));
        pl.lo = want_lo, pl.hi = std::max(want_hi, keep ? keep->hi : 0);
        pl.overlapped.clear();
        if (keep) pl.overlapped.push_back(keep->lo);
        pl.escaped = true;
    }
    return pl;
}

/// (alias isolation) An import pool_lookup was asked for outside an admission would be a second memory over bytes recorded work may
/// still reach (or leave two overlapping live imports): not made. The binding fails as an unimportable one does, and the range is
/// a debt the next admission plans, with a handoff. A binding path the operation's resolver missed: logged (pools_mu held)
void admission_guard(uint64_t lo, uint64_t hi) {
    admit_st.guarded++;
    bool owed = false;   // (one debt a range: the next admission settles it however often its binding is asked meanwhile)
    for (const AdmitRange& r : admit_debt) owed |= r.lo == lo && r.hi == hi;
    if (!owed) admit_debt.push_back({lo, hi, false});
    static int logged;
    if (logged++ < 40 || admit_st.guarded % 1000 == 0)
        logf("vk: binding %#llx+%#llx needs an import over memory recorded work may reach, outside an operation's admission: "
             "not bound now, admitted at the next operation (%lld so far)", (unsigned long long)lo, (unsigned long long)(hi - lo),
             (long long)admit_st.guarded);
}

/// A plan made (pools_mu held): imported (pl, and when that import fails the plain plan replan() gives, as pool_lookup always
/// did), the imports it takes in retired with their marks, the new one published. imported.end(): not imported (logged), or refused
/// by the guard. [ask_lo, ask_hi): the range asked for (the log, the guard's debt)
template <class Replan>
std::map<uint64_t, Pool>::iterator import_planned(uint64_t ask_lo, uint64_t ask_hi, ImportPlan pl, uint64_t chunk, Replan&& replan) {
    const uint64_t spanned_lo = pl.lo, spanned_hi = pl.hi;
    Pool p;
    bool ok = false;
    for (int pass = 0; pass < 2 && !ok; pass++) {
        if (pass) {   // (a spanned import that failed: the range without the span, as imported before)
            pl = replan();
            if (pl.lo == spanned_lo && pl.hi == spanned_hi) break;
        }
        if (alias_isolation && !admitting && (pl.escaped || alias_conflict(pl.lo, pl.hi))) {
            admission_guard(ask_lo, ask_hi);
            return imported.end();
        }
        const auto t0 = std::chrono::steady_clock::now();
        ok = import_pool(pl.lo, pl.hi, p);
        const double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
        static double total_ms;
        static int n, logged;
#if defined(__APPLE__)
        // (macOS: an ask answered from import_refusals reached no driver: not an import, not counted; a refusal says so)
        if (import_cooling) continue;
        total_ms += ms, n++;
        if ((ms >= 2.0 && logged++ < 200) || n % 256 == 0)
            logf("vk: pool %#llx+%#llx %s in %.1f ms as %#llx..%#llx (%d imports, %.0f ms in all)", (unsigned long long)ask_lo,
                 (unsigned long long)(ask_hi - ask_lo), ok ? "imported" : "refused", ms, (unsigned long long)pl.lo,
                 (unsigned long long)pl.hi, n, total_ms);
#else
        total_ms += ms, n++;
        if ((ms >= 2.0 && logged++ < 200) || n % 256 == 0)
            logf("vk: pool %#llx+%#llx imported in %.1f ms as %#llx..%#llx (%d imports, %.0f ms in all)", (unsigned long long)ask_lo,
                 (unsigned long long)(ask_hi - ask_lo), ms, (unsigned long long)pl.lo, (unsigned long long)pl.hi, n, total_ms);
#endif
    }
    if (!ok) {
        if (!import_cooling && failures++ < 16) {
#if defined(__APPLE__)
            logf("vk: pool %#llx+%#llx not imported (VkResult %d at %s; asked again once its backing changes)",
                 (unsigned long long)ask_lo, (unsigned long long)(ask_hi - ask_lo), (int)import_result, import_step);
#else
            if (import_result != VK_SUCCESS)
                logf("vk: pool %#llx+%#llx not imported (VkResult %d)", (unsigned long long)ask_lo, (unsigned long long)(ask_hi - ask_lo),
                     (int)import_result);
            else
                logf("vk: pool %#llx+%#llx not imported", (unsigned long long)ask_lo, (unsigned long long)(ask_hi - ask_lo));
#endif
        }
        return imported.end();
    }
    for (uint64_t k : pl.overlapped) {   // (the pools it took in)
        // (still over the plan's bytes: a segment an earlier plan of the same admission made may sit at a key taken in here)
        auto o = imported.find(k);
        if (o != imported.end() && o->second.lo < pl.hi && pl.lo < o->second.hi)   // (their mirrors' contents come with them; and how often the range was trimmed: mirror_trim.h)
            p.gpu_only |= o->second.gpu_only, p.gpu_written |= o->second.gpu_written, p.trims = std::max(p.trims, o->second.trims),
                p.trim_epoch = std::max(p.trim_epoch, o->second.trim_epoch),
                p.direct_write_value = std::max(p.direct_write_value, o->second.direct_write_value),
                p.direct_write_epoch = std::max(p.direct_write_epoch, o->second.direct_write_epoch), retire_pool(o);
    }
    const auto made = imported_add(std::move(p));
    guest_pages_set(made->second.lo, made->second.hi, made->second.address);
    if (chunk) prefetch_chunks(made->second.lo, made->second.hi, chunk);
    if (pl.overlapped.size() > 1) {
        static int logged_merge;
        if (logged_merge++ < 16)
            logf("vk: pool %#llx..%#llx took in %zu pools", (unsigned long long)made->second.lo, (unsigned long long)made->second.hi,
                 pl.overlapped.size());
    }
    static int logged;
    if (logged++ < 8 || imported.size() % 256 == 0) logf("vk: %zu pools imported", imported.size());
    return made;
}

Pool* pool_lookup(uint64_t guest, uint64_t size) {
    if (guest_pools.empty()) return nullptr;
    bg_drain();
    const long held = GuestPool::holding(guest_pools, guest, size);   // (the game pool holding the range)
    if (held < 0) return nullptr;
    const auto it = guest_pools.begin() + held;
    const uint64_t chunk = import_chunk();
    const GuestPool range = chunk ? GuestPool{guest, guest + size} : *it;
    if (chunk && range.hi > UINT64_MAX - (chunk - 1)) return nullptr;
    bool covers = false;
    auto imp = import_for(range.lo, range.hi, chunk, covers);
    const uint64_t want_lo = chunk ? range.lo / chunk * chunk : range.lo;
    const uint64_t want_hi = chunk ? (range.hi + chunk - 1) / chunk * chunk : range.hi;
    if (!covers) {   // (under way in the background: waited for)
        bool waited = false;
        {
            std::unique_lock lk(bg_mu);
            // (the pool's own import, a chunk of the range imported ahead, or one grown that holds it while it is being made:
            // with RX_VK_ASYNC_GROW=0 none is grown, and the first two alone are waited for, as before growth)
            auto under_way = [&] {
                for (const auto& [x, end] : bg_inflight)
                    if (import_grow::waited_for(x, end, range.lo, range.hi, want_lo, want_hi, chunk != 0,
                                                x == bg_current && async_grow_on()))
                        return true;
                return false;
            };
            if (under_way()) {
                bg_done_cv.wait(lk, [&] { return !under_way(); });
                waited = true;
                st_bg_waits++;
            }
        }
        if (waited) {
            const int64_t later = st_bg_later;
            bg_drain();
            if (st_bg_later != later) st_bg_wait_later++;   // (not at a binding: kept, and this range imported below)
            imp = import_for(range.lo, range.hi, chunk, covers);
        }
    }
    if (!covers && alias_isolation && seg_straddles(range.lo, range.hi)) return seg_straddle_refused(range.lo, range.hi), nullptr;
    if (imp == imported.end() || imp->second.hi < range.hi || imp->second.lo > range.lo) {
        // (the new pool takes in every imported pool its range overlaps, and they are retired: the imported pools stay
        // disjoint. A range crossing a chunk's end made the chunk's pool again, larger, over the next chunk, whose own
        // pool stayed: two mirrors of the same memory. MKW's GPU culling wrote its instance data (a 2.4 MB storage
        // buffer) through one, the draws read it through the other, synced from guest memory before the submission's
        // write-back: the instances of a frame before or older, objects popping in and out, one-frame flashes.)
        uint64_t lo = 0, hi = 0;
        std::vector<uint64_t> overlapped;
        bool escaped = false;   // (over kMergeMax: left overlapping, which the guard refuses outside an admission)
        auto plan = [&](bool spanned) {   // (plan_import, as memory_admit plans; true: only the span's padding met a neighbour)
            ImportPlan pl = plan_import(want_lo, want_hi, imp != imported.end() ? &imp->second : nullptr, chunk, spanned);
            lo = pl.lo, hi = pl.hi, escaped = pl.escaped, overlapped = std::move(pl.overlapped);
            return pl.touches_neighbour;
        };
        const bool prefer_narrow = plan(true);
        if (prefer_narrow) plan(false);
        const uint64_t first_lo = lo, first_hi = hi;
        Pool p;
        bool ok = false;
        for (int pass = 0; pass < 2 && !ok; pass++) {
            if (pass) {   // Retry the alternate range once if its address or size differs.
                plan(prefer_narrow);
                if (lo == first_lo && hi == first_hi) break;
            }
            if (alias_isolation && !admitting && (escaped || alias_conflict(lo, hi))) {
                admission_guard(range.lo, range.hi);   // (the next operation's admission plans it: memory_admit)
                return nullptr;
            }
            const auto t0 = std::chrono::steady_clock::now();
            ok = import_pool(lo, hi, p);
            if (!ok && import_cooling) {   // (held: no driver call, no time spent; the first and every 65536th logged)
                const int64_t held = ++st_imports_held;
                if (held == 1 || held % 65536 == 0)
                    logf("vk: pool %#llx+%#llx: its import as %#llx..%#llx failed less than %lld s ago, not tried again yet "
                         "(%lld lookups waited on a held range)",
                         (unsigned long long)range.lo, (unsigned long long)(range.hi - range.lo), (unsigned long long)lo,
                         (unsigned long long)hi, (long long)(ImportHolds::kGapMs / 1000), (long long)held);
                continue;
            }
            const double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
            static double total_ms;   // (the driver attempts' time, made or refused)
            static int n, logged;
            total_ms += ms;
            if (!ok) {   // (refused: its VkResult, the first 16 refusals; held for ImportHolds::kGapMs from now)
                const int64_t refused = ++st_imports_refused;
                if (failures++ < 16) {
                    if (import_result != VK_SUCCESS)
                        logf("vk: pool %#llx+%#llx not imported as %#llx..%#llx in %.1f ms (VkResult %d; %lld refused)",
                             (unsigned long long)range.lo, (unsigned long long)(range.hi - range.lo), (unsigned long long)lo,
                             (unsigned long long)hi, ms, (int)import_result, (long long)refused);
                    else
                        logf("vk: pool %#llx+%#llx not imported as %#llx..%#llx in %.1f ms (%lld refused)",
                             (unsigned long long)range.lo, (unsigned long long)(range.hi - range.lo), (unsigned long long)lo,
                             (unsigned long long)hi, ms, (long long)refused);
                }
                continue;
            }
            n++, st_imports_made++;
            if ((ms >= 2.0 && logged++ < 200) || n % 256 == 0) {
                // (as before when nothing was refused or held; else how many, so the count of imports reads true)
                const int64_t refused = st_imports_refused, held = st_imports_held;
                char also[96] = "";
                if (refused || held)
                    snprintf(also, sizeof also, "; %lld refused, %lld lookups held", (long long)refused, (long long)held);
                logf("vk: pool %#llx+%#llx imported in %.1f ms as %#llx..%#llx (%d imports, %.0f ms in all%s)",
                     (unsigned long long)range.lo, (unsigned long long)(range.hi - range.lo), ms, (unsigned long long)lo,
                     (unsigned long long)hi, n, total_ms, also);
            }
        }
        if (!ok) return nullptr;   // (each attempt counted and logged above)
        for (uint64_t k : overlapped) {   // (the pools it took in)
            auto o = imported.find(k);
            // (their mirrors' contents come with them; how often the range was trimmed (mirror_trim.h); and their writes in place:
            // one this part keeps the new pool's mirror from being made at its first binding, as it kept theirs)
            if (o != imported.end()) {
                p.u8_inherit(o->second);
                p.gpu_only |= o->second.gpu_only, p.gpu_written |= o->second.gpu_written, p.trims = std::max(p.trims, o->second.trims),
                    p.trim_epoch = std::max(p.trim_epoch, o->second.trim_epoch),
                    p.direct_write_value = std::max(p.direct_write_value, o->second.direct_write_value),
                    p.direct_write_epoch = std::max(p.direct_write_epoch, o->second.direct_write_epoch), retire_pool(o);
            }
        }
        imp = imported_add(std::move(p));
        const Pool& made = imp->second;
        guest_pages_set(made.lo, made.hi, made.address);
        if (chunk) prefetch_chunks(made.lo, made.hi, chunk);
        if (overlapped.size() > 1) {
            static int logged_merge;
            if (logged_merge++ < 16)
                logf("vk: pool %#llx..%#llx took in %zu pools", (unsigned long long)made.lo, (unsigned long long)made.hi,
                     overlapped.size());
        }
        static int logged;
        if (logged++ < 8 || imported.size() % 256 == 0) logf("vk: %zu pools imported", imported.size());
    }
    if (imp->second.prefetched) {   // (first bound: its neighbours ahead in turn)
        imp->second.prefetched = false;
        st_prefetch_used++;
        prefetch_chunks(imp->second.lo, imp->second.hi, chunk);
        static int64_t logged_at;
        if (st_prefetch_used / 16 != logged_at) {
            logged_at = st_prefetch_used / 16;
            logf("vk: chunks imported ahead: %lld sent, %lld bound, %lld dropped; %lld waits", (long long)st_prefetch_sent,
                 (long long)st_prefetch_used, (long long)st_prefetch_dropped, (long long)st_bg_waits);
        }
    }
    imp->second.range_lo = range.lo, imp->second.range_hi = range.hi;
    return last_pool = &imp->second;
}

// ---- the VRAM mirror (after totk-pc-recomp's vk_memory.c) ----
// An imported pool keeps vertices, indices, constants and storage buffers in system memory, so a discrete GPU reads
// them over PCIe on every draw (TOTK measured ~110 ms of GPU time a frame on a 3090 Ti). A pool bound as a buffer
// gets a device-local copy, made at the start of the next submission, and from then on its bindings use the copy at
// the same offsets:
// - CPU -> mirror: at a submission's first use of a mirror, the pages the CPU wrote since its last sync (the page
//   write generations) are copied in, in the recording's upload command buffer (submitted right before it).
// - GPU -> guest: what the submission's shaders and copies may write into a mirror is copied back into the imported
//   pool at the submission's end, so the CPU (and everything that reads guest memory) sees it.
// buffer_mirrors=Off: no mirrors; RX_VK_MIRROR_MB: their budget (default by the card: mirror_budget.h auto_bytes).
bool mirror_on() {
    static const int on = [] {
        // (device_policy.h mirrors: a discrete card, then the switch)
        // (longshot) on for GCN too (RX 400/500, Vega). k10 turned them off there (an RX 580 ran Kokiri Forest at 20 fps with them
        // and 24.5 without), but on today's renderer an RX 580 runs 28 to 54% faster with them in every area (Kokiri Forest 20.9
        // -> 29.6 fps, Hyrule Field 27.5 -> 42.3), so every discrete card has them; buffer_mirrors=Off still turns them off
        const int v = dev.policy.mirrors;
        logf("vk: VRAM mirror of buffer pools %s", v ? "on" : "off");
        return v;
    }();
    return on != 0;
}

/// (longshot, smoothness) A read binding in a chunk not imported yet: its import goes to the background thread and the binding is
/// served from a copy in the recording's stream, rather than the replay waiting for the import. Imports on the replay thread are
/// a main hitch in play (5-380 ms each). True: serve the binding its copy (async_copy_binding): an import of the range is under
/// way (sent now or before) and nothing covers it yet, or the range grown is one the driver refused not long ago (held: nothing
/// sent; import_grow.h); false: the synchronous path (covered, outside the game's pools, next to an import the range could not be
/// grown over (import_grow.h), or a range the copy cannot take now: async_copy_late, asked before anything is sent, so such a
/// binding imports its own chunk alone, as without the switch, rather than wait behind the background queue).
/// Next to an import, the range is grown over it and sent too (import_grow.h; RX_VK_ASYNC_GROW=0: not)
/// RX_VK_ASYNC_IMPORT=1 (opt-in: background imports can slow AMD) (pools_mu held)
int64_t st_async_sent, st_async_copies;
int64_t st_async_bytes, st_async_reused, st_async_late, st_async_unread;   // (async_copy_binding, below)
/// (longshot, the map-change proposal 04's B1; pools_mu held) A page of the range async_copy_binding cannot copy now (async_copy.h
/// late): a write-back the GPU has not finished, or a late capture copy. The write-backs' lock only for their own lookup (after
/// pools_mu, as note_direct_write's wb_pages_note); late_pages and late_defer are pools_mu's
bool async_copy_late(uint64_t guest, uint64_t size) {
    return async_copy::late(
        guest, size, vk_timeline_completed(),
        [](uint64_t first, uint64_t last) -> uint64_t {
            std::lock_guard wk(wb_pages_mu);
            return wb_pages.empty() ? 0 : wb_pages.max_in(first, last, nullptr);
        },
        [](uint64_t page) {
            return (!late_pages.empty() && late_pages.count((uint32_t)page)) || (!late_defer.empty() && late_defer.count((uint32_t)page));
        });
}
bool import_in_background(uint64_t guest, uint64_t size) {
    if (guest_pools.empty() || !size || !dev.external_memory_host) return false;
    bg_drain();
    if (GuestPool::holding(guest_pools, guest, size) < 0) return false;
    const uint64_t chunk = import_chunk();
    if (!chunk || guest + size > UINT64_MAX - chunk) return false;
    for (auto c = imported.upper_bound(guest); c != imported.begin();) {   // (covered: by the last one at or below it, or further down)
        --c;
        if (c->second.hi >= guest + size) return false;
        if (import_reach::beyond(live_reach, c->second.lo, guest + size)) break;
    }
    const uint64_t lo = guest / chunk * chunk, hi = (guest + size + chunk - 1) / chunk * chunk;
    // (an import there: the range grown over it, as pool_lookup's plan grows it, and the imports it holds taken in when it is
    // drained: import_grow.h. RX_VK_ASYNC_GROW=0: the synchronous path grows it, as before. At most 64 MB: the thread holds
    // the import gate for the whole import)
    const auto overlapping = [](uint64_t a, uint64_t b) {
        std::vector<import_grow::Import> over;
        for (auto o = imported.lower_bound(b); o != imported.begin();) {
            --o;
            const Pool& q = o->second;
            if (q.hi <= a) {
                if (import_reach::beyond(live_reach, q.lo, a)) break;
                continue;
            }
            over.push_back({q.lo, q.hi, q.gpu_only, q.gpu_written, q.mstate == Pool::MIRROR_ON,
                            q.direct_write_value > mem_completed, q.direct_write_epoch == mirror_epoch,
                            __atomic_load_n(&q.heat, __ATOMIC_RELAXED)});
        }
        return over;
    };
    // (over a mirror: sent only where the new pool's mirror would fit, as the drain asks before it takes it in. Else the drain
    // drops it and the next binding there sends it again; left to the synchronous path instead, as before growth)
    const auto fits = [](uint64_t a, uint64_t b, uint64_t heat) { return mirror_fits(b - a, heat, b - a); };
    const auto held = [](uint64_t a, uint64_t b) {   // (ImportHolds, as import_on_hold reads it, without its thread's note;
        std::lock_guard lk(import_holds_mu);         // and a range whose new mirror the driver refused: bg_drain)
        const int64_t now = import_now_ms();
        return !import_holds.allow(a, b, now) || !grow_holds.allow(a, b, now);
    };
    const import_grow::Range g = import_grow::grow(lo, hi, async_grow_on(), import_grow::kMost, overlapping, held, fits);
    const bool held_now = g.why == import_grow::Why::kHeld;
    if (g.why != import_grow::Why::kGrown && !held_now) {
        st_bg_grow_refused[(int)g.why]++;
        return false;
    }
    if (async_copy_late(guest, size)) {   // (before "under way" too: true promises a copy)
        st_async_late++;
        return false;
    }
    // (held: the copy, and nothing sent. The synchronous path's narrow plan is the same range, held; its spanned plan holds it,
    // and a driver call on the replay thread for it would most likely be refused too)
    if (held_now) {
        st_bg_grow_refused[(int)g.why]++;
        return true;
    }
    std::lock_guard lk(bg_mu);
    for (const auto& [x, end] : bg_inflight)   // (under way: a chunk of it, or one grown that holds it)
        if ((x >= lo && x < hi) || (x <= guest && end >= guest + size)) return true;
    for (const auto& [x, q] : bg_ready)   // (made, kept for a drain that may make its mirror (kLater): not sent again)
        if ((x >= lo && x < hi) || (q.lo <= guest && q.hi >= guest + size)) return true;
    if (bg_inflight.size() >= 16 || bg_inflight.contains(g.lo)) return false;
    bg_start();
    bg_inflight.emplace(g.lo, g.hi);
    bg_queue.push_back({g.lo, g.hi});
    bg_cv.notify_one();
    if (g.over) st_bg_grow_sent++;
    if (st_async_sent++ % 32 == 0) {
        using W = import_grow::Why;
        const auto refused = [](W w) { return (long long)st_bg_grow_refused[(int)w]; };
        logf("vk: imports in the background: %lld sent, %lld bindings served from a copy meanwhile (%lld MB; %lld more took a "
             "copy made before in their recording), %lld left to the replay thread (%lld for a page the GPU had yet to write back "
             "or a late capture copy, nothing sent; %lld unreadable, after it was sent or held); %lld sent over an import, %lld "
             "drained taking one in; over a mirror, %lld made at once, %lld dropped (no room for it) and %lld refused by the driver "
             "(wanted), %lld drains kept one for a "
             "binding (%lld after a lookup had waited for it); bindings next to "
             "one left to the replay thread: %lld the GPU wrote past its copy, %lld it wrote through its mirror, %lld it was "
             "writing in place, %lld past %llu MB, %lld its mirror would not fit, %lld RX_VK_ASYNC_GROW=0; "
             "%lld held after a refused import, nothing sent (served a copy where it could be read)",
             (long long)st_async_sent, (long long)st_async_copies, (long long)(st_async_bytes >> 20), (long long)st_async_reused,
             (long long)(st_async_late + st_async_unread), (long long)st_async_late, (long long)st_async_unread,
             (long long)st_bg_grow_sent, (long long)st_bg_grown, (long long)st_bg_mirrored, (long long)st_bg_mirror_refused,
             (long long)st_bg_mirror_failed,
             (long long)st_bg_later, (long long)st_bg_wait_later,
             refused(W::kGpuOnly), refused(W::kGpuWritten), refused(W::kWriting), refused(W::kTooLarge),
             (unsigned long long)(import_grow::kMost >> 20), refused(W::kNoRoom), refused(W::kOff), refused(W::kHeld));
    }
    return true;
}
/// (longshot, the map-change proposal 04's B1; pools_mu held) The binding a read takes while import_in_background imports its
/// chunk (or while the range it grew to is held after a refused import: nothing sent): a copy in the recording's stream of the
/// range as the submission had it (the captures' pages over guest memory, as memory_read_as_submitted reads), not as the game's
/// threads have written it since: with the render thread on, the recording is a frame behind them. Read at the physical range
/// the import will hold, so the bytes are the ones that binding would show. Only after import_in_background said yes, which it
/// does not for a range the copy cannot take now (async_copy_late). None (the synchronous path, which waits for the import, or
/// tries its own plans where none was sent) when the range cannot be read. A second binding of the range in the recording, as of
/// the same capture, takes the first's copy. Where no capture holds a page (captures off, a page the CPU has not written since,
/// a pool past capture_pool_mb not imported yet, whose pages are not captured), submitted_read_unlocked reads guest memory as it
/// is now: what the import bound in its place shows too, and later still, when the GPU reads it (BeanBot's F5 on #3412)
BufferRef async_copy_binding(uint64_t guest, uint64_t size) {
    static async_copy::Memo<BufferRef> memo;
    const uint64_t rec = recording_number(), view = cap_view_gen.load(std::memory_order_acquire);
    if (!rec || !size) return {};
    if (const BufferRef* r = memo.find(guest, size, rec, view)) {
        st_async_reused++;
        return *r;
    }
    static thread_local std::vector<uint8_t> bytes;   // (up to 4 MB: the binding's cap)
    bytes.resize(size);
    uint64_t at = 0;
    const uint8_t* live = nullptr;
    const int read = submitted_read_unlocked(guest, bytes.data(), size, at, live);
    if (!read) {
        st_async_unread++;
        return {};
    }
    if (read == 2) {
        const int64_t from = mapped_submitted_read_locked(guest, at, bytes.data(), size);
        if (!from && live) std::memcpy(bytes.data(), live, size);
        submitted_read_counted(1, from);
    }
    const BufferRef r = stream_copy(bytes.data(), size);
    if (!r) return {};
    st_async_copies++, st_async_bytes += (int64_t)size;
    memo.put(guest, size, rec, view, r);
    return r;
}
} // namespace
void import_stats_log(const char* when) {
    logf("vk: imports at %s: %lld made, %lld refused by the driver, %lld lookups waited on a held range", when,
         (long long)st_imports_made.load(), (long long)st_imports_refused.load(), (long long)st_imports_held.load());
}
bool pools_mirrored() { return mirror_on(); }
bool deck_render_thread_ok() { return dev.policy.gpu_clock_adapt; }
uint64_t test_vram_bytes(uint64_t heap) {
    static const uint64_t cap = getenv("RX_VK_TEST_VRAM_MB") ? (uint64_t)std::max(0, atoi(getenv("RX_VK_TEST_VRAM_MB"))) << 20 : 0;
    return cap && heap > cap ? cap : heap;
}
uint64_t device_vram_bytes() {
    uint64_t vram = 0;
    for (uint32_t h = 0; h < dev.memory.memoryHeapCount; h++)
        if (dev.memory.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) vram = std::max(vram, (uint64_t)dev.memory.memoryHeaps[h].size);
    return test_vram_bytes(vram);
}
// (RX_VK_MSYNC_PASS: defined after memory_end_submission)
bool msync_pass_add(Pool& p, VkBuffer buf, const std::vector<VkBufferCopy>& rs);
void msync_pass_flush();
void msync_pass_report();
namespace {
// (longshot) room past the budget for the one hottest pool the full mirrors left out, while VRAM has it (mirrors_by_heat)
uint64_t mirror_heat_extra = 0;
uint64_t mirror_budget() {
    // (by the card, the one rule: mirror_budget.h. No menu row or Quality preset sets it; the hidden mirror_budget_mb setting
    // (RX_VK_MIRROR_MB=<MB>, stored n + 1) for a test. Plus mirrors_by_heat's room for its hottest pool)
    static const uint64_t b = [] {
        if (const int32_t v = settings_start().mirror_budget_mb; v > 0) return (uint64_t)(v - 1) << 20;
        if (dev.policy.mirror_small) return uint64_t{256} << 20;   // (device_policy.h mirror_small: AMD's Windows driver on GCN)
        return mirror_rule::auto_bytes(device_vram_bytes());
    }();
    return b + mirror_heat_extra;
}
uint64_t mirror_bytes = 0, mirror_epoch = 0;
uint64_t mirror_idle_epoch = 0;   // (the submissions made while no pause of the game's is up: mirror_epoch_advance)
// (longshot, mirrors_by_heat) the mirrors, past mirror_small_pct (70) % of the budget, only for a pool the GPU binds much
// (mirror_hot_bytes): the rest stays for a hot pool. First come, first served, a hundred small pools bound at the start filled the
// 512 MB of a 4 GB card, most of them written by the GPU (never given back), and a 132 MB pool the game's indirect dispatches read
// stayed in system memory in most starts: the dispatches 4.6 ms a frame against 2.8 with it in VRAM (55 fps against 59.5, standing,
// Kokiri Forest)
uint64_t mirror_hot_bytes() {   // (the mirror_hot_mb setting, 0 Auto: 64, a pool's heat, bound bytes decayed, from which it is hot)
    static const uint64_t hot = (uint64_t)(settings_start().mirror_hot_mb > 0 ? settings_start().mirror_hot_mb : 64) << 20;
    return hot;
}
uint64_t mirror_small_cap() {
    static const uint64_t pct = [] {   // (the mirror_small_pct setting: 0 Auto, 70; 100 no cap)
        const int v = settings_start().mirror_small_pct > 0 ? settings_start().mirror_small_pct : 70;
        return (uint64_t)(v < 100 ? v : 100);
    }();
    return pct >= 100 ? UINT64_MAX : mirror_budget() / 100 * pct;
}
bool mirror_upload = false;   // (a submission is being recorded: its upload command buffer takes the syncs)
bool mem_check_recording_open() { return mirror_upload; }   // (RX_VK_MEM_CHECK: read where a take or a collection begins)
std::atomic<uint64_t> tail_stamp{0};   // (async DLSS: the frame's tail's own, 0 outside it: tail_rebind)
inline uint64_t calc_bind_stamp() {
    return tail_stamp.load(std::memory_order_relaxed) ^ pools_gen.load(std::memory_order_relaxed) ^ (mirror_epoch * 0x9E3779B97F4A7C15ull) ^
           (mirror_upload ? 0xD6E8FEB86659FD93ull : 0ull);
}
inline void update_bind_stamp_fast() {
    g_bind_stamp_fast.store(calc_bind_stamp(), std::memory_order_relaxed);
}
std::vector<Pool*> mirror_wanted, mirror_synced;
struct WriteBack {
    Pool* pool;
    uint64_t lo, hi;   // offsets in the pool
};
std::vector<WriteBack> writebacks;

// ---- (longshot) sparse mirrors (RX_VK_MIRROR_SPARSE, on by default under 16 GB of VRAM, sparse_mirror.h): memory only in the blocks a game
// pool is in. The mirrors held 243-533 MB of blocks outside every game pool, of 1.1-1.6 GB (DLAA 2560 x 1440, 4 MB import
// chunks; the most after an area change): chunk padding, and pools the game let go. Such a block's pages point at guest
// memory in the page table, so the shaders' pointers reach the game's memory itself there, as in a pool with no mirror; a
// binding that reaches one is served from guest memory too, and the block gets memory at the next submission
// (sparse_grow), filled as mirror_make fills a mirror; unless every such block it reaches is outside every game pool (a
// binding with a guessed size that runs past a pool's end): the mirror serves that one as it is. A block every game pool
// has left is given back (sparse_release) once the GPU is past the work that may have reached it. Needs sparse residency
// for buffers with strict non-resident access (reads 0, writes dropped), which nothing of the game's reaches. On by
// default (the maintainer's call; measured on an RTX 4070 SUPER with 6 and 8 GB allowances and an RTX 3060 Ti 8 GB);
// RX_VK_MIRROR_SPARSE=0 (or off, false, no: longshot_env.h's rule): whole mirrors, as before. Off on its own, and logged,
// where the device lacks strict sparse residency for buffers. Off by default on a card with 16 GB of VRAM or more
// (policy_rule::mirror_sparse, device_policy.h), where the ~0.5 GB the sparse mirrors spare is not short: making each pool's sparse
// buffer, its blocks' memory and its binds at the area change cost an RTX 5080 16 GB 3-5 frames of 50 ms or more and
// ~290 ms of them per eight-area tour (3 interleaved pairs), for 10.5 against 11.0 GB of VRAM at the most;
// RX_VK_MIRROR_SPARSE=1 keeps them sparse there ----
bool mirror_sparse_on() {
    static const bool on = [] {
        const char* v = getenv("RX_VK_MIRROR_SPARSE");
        const bool asked = v ? !env_value_off(v) : policy_rule::mirror_sparse(device_vram_bytes());
        const bool can = dev.sparse_buffers && dev.features.sparseResidencyBuffer &&
                         dev.props.sparseProperties.residencyNonResidentStrict;
        if (asked)
            logf("vk: sparse VRAM mirrors (RX_VK_MIRROR_SPARSE): %s",
                 can ? "on" : "not on this device (no strict sparse residency for buffers): whole mirrors");
        else if (!v)
            logf("vk: sparse VRAM mirrors (RX_VK_MIRROR_SPARSE): off, %llu MB of VRAM: whole mirrors",
                 (unsigned long long)(device_vram_bytes() >> 20));
        return asked && can;
    }();
    return on;
}
uint64_t mirror_size(const Pool& p) {
    return p.sparse ? p.resident_bytes : p.hi - p.lo;
}
uint64_t sparse_block(const Pool& p) {
    return p.sparse_block_bytes;
}
VkMemoryRequirements sparse_req_of(const Pool& p) {
    VkMemoryRequirements r{};
    r.size = p.sparse_size, r.alignment = p.sparse_block_bytes, r.memoryTypeBits = p.sparse_types;
    return r;
}
bool block_has(const Pool& p, size_t i) {
    return std::atomic_ref<uint8_t>(const_cast<uint8_t&>(p.has[i])).load(std::memory_order_acquire) != 0;
}
void block_has_set(Pool& p, size_t i, bool v) {
    std::atomic_ref<uint8_t>(p.has[i]).store(v ? 1 : 0, std::memory_order_release);
}
/// Whether every block [off, off + size) reaches has memory (always, for a mirror that is not sparse)
bool sparse_has(const Pool& p, uint64_t off, uint64_t size) {
    if (!p.sparse) return true;
    size_t a = 0, e = 0;
    sparse_mirror::block_span(off, size, sparse_block(p), p.has.size(), &a, &e);
    for (size_t i = a; i < e; i++)
        if (!block_has(p, i)) return false;
    return true;
}
std::vector<Pool*> sparse_wanted;   // (pools a binding found a block with no memory in: given it at the next submission)
std::unordered_set<VkBuffer> sparse_live;   // (the sparse mirrors not destroyed: a released block's unbinding skips the others)
struct DeadBlock { VkBuffer buffer; Pool* pool; size_t index; VmaAllocation alloc; uint64_t value; uint32_t gen = 0; };   // (pool null: its mirror freed)
std::deque<DeadBlock> dead_blocks;
struct DeadSparse {   // (a freed sparse mirror; binds: the binds' value then)
    VkBuffer buffer;
    uint64_t value;
    std::vector<VmaAllocation> blocks;
    uint64_t binds = 0;
    // (sparse_spare.h: what the buffer is kept as once the GPU is past it, made 0: destroyed; and what is bound to it, unbound then)
    sparse_spare::Spare<VkBuffer> spare{};
    std::vector<VkSparseMemoryBind> unbind;
};
std::deque<DeadSparse> dead_sparse;
/// (longshot, sparse_spare.h) The freed sparse mirrors' buffers kept for the next mirror of their size, and the address
/// space they may hold together, in bytes: RX_VK_SPARSE_SPARE_MB (kDefaultMb; 0: none kept, every buffer destroyed at once,
/// as before). spare_doomed: buffers to destroy once the binds' timeline has reached their value. pools_mu held
sparse_spare::List<VkBuffer> sparse_spares;
std::deque<std::pair<uint64_t, VkBuffer>> spare_doomed;
int64_t st_spare_taken = 0, st_spare_made = 0, st_spare_kept = 0, st_spare_destroyed = 0;
uint64_t sparse_spare_cap() {
    static const uint64_t cap = [] {
        const int32_t v = settings_start().sparse_spare_mb;   // (sparse_spare_mb, RX_VK_SPARSE_SPARE_MB: 0 Auto, else n + 1)
        const uint64_t asked = (uint64_t)(v > 0 ? v - 1 : (int)sparse_spare::kDefaultMb) << 20;
        // (never more than a quarter of the address space the device has for all its sparse resources together)
        const uint64_t cap = std::min<uint64_t>(asked, dev.props.limits.sparseAddressSpaceSize / 4);
        if (cap)
            logf("vk: sparse mirrors' buffers are kept for the next mirror of their size, up to %llu MB of address space "
                 "(sparse_spare_mb 1: destroyed at once, as before)", (unsigned long long)(cap >> 20));
        return cap;
    }();
    return cap;
}
/// A sparse buffer for a mirror of n bytes: the spare of that size, else a new one (vk_vma.cpp). after: a spare's value on
/// the binds' timeline (0 for a new one), which goes with it if it is given up again
bool sparse_buffer_for(uint64_t n, VkBufferUsageFlags usage, VkBuffer& buffer, VkMemoryRequirements& req, uint64_t& after) {
    sparse_spare::Spare<VkBuffer> spare;
    after = 0;
    if (sparse_spare_cap() && sparse_spares.take(n, &spare)) {
        buffer = spare.buffer, after = spare.after;
        req = {};
        req.size = spare.size, req.alignment = spare.block, req.memoryTypeBits = spare.types;
        st_spare_taken++;
        return true;
    }
    if (!create_sparse_buffer(n, usage, buffer, req)) return false;
    st_spare_made++;
    return true;
}
/// A sparse buffer no longer wanted, with nothing bound to it from `after` on: destroyed once the GPU has reached that
/// (sparse_reap), at once with no spares (as before)
void sparse_buffer_doom(VkBuffer buffer, uint64_t after) {
    if (!sparse_spare_cap()) {
        destroy_sparse_buffer(buffer);
        return;
    }
    spare_doomed.push_back({after, buffer});
}
/// The same, kept as a spare where one may be: a buffer mirror_make gave up before it bound anything to it
void sparse_buffer_unused(VkBuffer buffer, uint64_t n, const VkMemoryRequirements& req, uint64_t after) {
    std::vector<sparse_spare::Spare<VkBuffer>> gone;
    if (sparse_spare_cap() && sparse_spares.put({buffer, n, req.size, req.alignment, req.memoryTypeBits, after}, sparse_spare_cap(), &gone))
        st_spare_kept++;
    else
        sparse_buffer_doom(buffer, after);
    for (const auto& g : gone) sparse_buffer_doom(g.buffer, g.after);
}
int64_t st_sparse_mixed = 0, st_sparse_past = 0, st_sparse_in_place = 0, st_sparse_grown = 0, st_sparse_released = 0, st_sparse_binds = 0, st_sparse_refused = 0;
double st_sparse_bind_ms = 0;
// (the binds' own timeline: a bind signals the next value, every submission of recordings waits for the latest one on the GPU
// (memory_sparse_wait), and memory an unbind let go is freed once the GPU's count has passed it. Each bind waited for on the
// CPU waited for the whole queue, ~3 ms; ~170-390 of them in a run made the load's longest frame 1.0-1.2 s against 0.6-0.9)
VkSemaphore sparse_tl = VK_NULL_HANDLE;
std::atomic<uint64_t> sparse_tl_value{0};   // (the latest value a bind signals; written under dev.present_mu)
std::deque<std::pair<uint64_t, std::vector<VmaAllocation>>> sparse_frees;   // (unbound memory, freed once the count passes)
// (longshot, #1622) The sparse mirrors' block, the largest sparse_fill has seen (alignments are powers of two: every
// mirror's block divides it): sparse_bind_infos cuts RADV's unbinds on its edges
VkDeviceSize sparse_unbind_block = 0;
uint64_t sparse_tl_done() {
    uint64_t v = 0;
    if (sparse_tl) vkGetSemaphoreCounterValue(dev.device, sparse_tl, &v);
    return v;
}
/// One vkQueueBindSparse that signals the binds' next timeline value (dev.present_mu held; the timeline made at the first).
/// *next: the value. idle: the queue's work submitted before is waited for first (vk_texture.cpp's RX_VK_SPARSE_IDLE)
VkResult sparse_tl_bind(VkBindSparseInfo si, bool idle, uint64_t* next) {
    if (!sparse_tl) {   // (made under dev.present_mu, which memory_sparse_wait reads it under on the replay's submit paths)
        VkSemaphoreTypeCreateInfo ti{VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO};
        ti.semaphoreType = VK_SEMAPHORE_TYPE_TIMELINE;
        VkSemaphoreCreateInfo ci{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        ci.pNext = &ti;
        VkSemaphore made = VK_NULL_HANDLE;
        const VkResult made_res = vkCreateSemaphore(dev.device, &ci, nullptr, &made);
        if (made_res != VK_SUCCESS) return made_res;
        sparse_tl = made;
    }
    queue_flush_locked();
    if (idle) vkQueueWaitIdle(dev.queue);
    *next = sparse_tl_value.load(std::memory_order_relaxed) + 1;
    VkTimelineSemaphoreSubmitInfo tsi{VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO};
    tsi.pNext = si.pNext;
    tsi.signalSemaphoreValueCount = 1;
    tsi.pSignalSemaphoreValues = next;
    si.pNext = &tsi;
    si.signalSemaphoreCount = 1;
    si.pSignalSemaphores = &sparse_tl;
    const VkResult res = vkQueueBindSparse(dev.queue, 1, &si, VK_NULL_HANDLE);
    if (res == VK_SUCCESS) sparse_tl_value.store(*next, std::memory_order_relaxed);
    return res;
}
/// Several sparse buffers' binds (memory or none) in one call, on the queue (pools_mu held, as an import's). *signaled: the
/// value the binds' timeline reaches when they are done. Not waited for on the CPU
bool sparse_bind_infos(std::vector<VkSparseBufferMemoryBindInfo> infos, uint64_t* signaled = nullptr) {
    if (infos.empty()) return true;
    const auto t0 = std::chrono::steady_clock::now();
    // The driver accepts a contiguous range in one VkDeviceMemory. Keep the original
    // per-block lists for the caller's rollback and eventual independent unbinds.
    // (longshot, #1622) On RADV an unbind goes in ranges of at most `most`. RADV over the kernel's GEM_VA2 (SteamOS 3.10's
    // Mesa 26.2.0-devel) maps a sparse-resident buffer's unbound blocks from its 8 MiB zeroed buffer in chunks, each
    // chunk's mapping as long as the whole unbind, and the kernel refuses one past that buffer's end (EINVAL): the device
    // was lost at the first mirror given back, a run of 20 MB. RADV also joins an info's consecutive binds that meet
    // (radv_sparse_buffer_bind_memory), unbinds included, so each piece of a cut unbind goes in an info of its own. A cut
    // falls on a block's edge: the whole blocks within 8 MiB, or one block when a block is larger. Another driver: most 0,
    // its ranges as before
    const VkDeviceSize unit = std::max<VkDeviceSize>(sparse_unbind_block, 1);
    const VkDeviceSize most = dev.driver_id == VK_DRIVER_ID_MESA_RADV ? std::max<VkDeviceSize>(unit, (VkDeviceSize(8) << 20) / unit * unit) : 0;
    const VkDeviceSize cap = most ? most : ~VkDeviceSize(0);
    size_t capacity = 0;
    for (const auto& info : infos)
        for (uint32_t i = 0; i < info.bindCount; ++i) {
            const auto& b = info.pBinds[i];
            capacity += b.memory || !most ? 1 : std::max<size_t>(1, (size_t)((b.size + most - 1) / most));
        }
    std::vector<VkSparseMemoryBind> ranges;
    ranges.reserve(capacity);   // the pointers installed in the infos below must stay valid
    std::vector<VkSparseBufferMemoryBindInfo> cut;
    for (const auto& info : infos) {
        const size_t first = ranges.size();
        for (uint32_t i = 0; i < info.bindCount; ++i) {
            VkSparseMemoryBind b = info.pBinds[i];
            if (ranges.size() > first) {
                auto& last = ranges.back();
                if (last.resourceOffset + last.size == b.resourceOffset && last.memory == b.memory &&
                    last.flags == b.flags && (!b.memory || last.memoryOffset + last.size == b.memoryOffset)) {
                    const VkDeviceSize take = b.memory ? b.size : std::min(b.size, cap - std::min(last.size, cap));
                    last.size += take;
                    b.resourceOffset += take, b.size -= take;
                    if (!b.size) continue;
                }
            }
            for (; !b.memory && b.size > cap; b.resourceOffset += cap, b.size -= cap)
                ranges.push_back({b.resourceOffset, cap, VK_NULL_HANDLE, 0, b.flags});
            ranges.push_back(b);
        }
        for (size_t k = first; k < ranges.size(); ++k) {   // (a new info where an unbind meets the unbind before it)
            const bool meets = most && k > first && !ranges[k].memory && !ranges[k - 1].memory &&
                               ranges[k - 1].resourceOffset + ranges[k - 1].size == ranges[k].resourceOffset;
            if (k == first || meets) cut.push_back({info.buffer, 0, ranges.data() + k});
            cut.back().bindCount++;
        }
    }
    infos = std::move(cut);
    VkResult res;
    uint64_t next = 0;
    {   // (as the sparse textures' and the dma-buf pools' binds, on the queue under its lock. The blocks bound are reached by no
        // work submitted before: a block with no memory was left to guest memory in the page table and in bindings, one given
        // back and wanted again takes back the memory it still has, one unbound is past its GPU work; and every submission of
        // recordings after this waits for it)
        std::lock_guard qk(dev.present_mu);
        VkBindSparseInfo si{VK_STRUCTURE_TYPE_BIND_SPARSE_INFO};
        si.bufferBindCount = (uint32_t)infos.size();
        si.pBufferBinds = infos.data();
        res = sparse_tl_bind(si, false, &next);
    }
    if (signaled) *signaled = res == VK_SUCCESS ? next : 0;
    st_sparse_binds++;
    st_sparse_bind_ms += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    if (res != VK_SUCCESS) {
        static int logged;
        if (logged++ < 8) logf("vk: sparse mirrors: %zu buffers' blocks not bound (VkResult %d)", infos.size(), (int)res);
    }
    return res == VK_SUCCESS;
}
} // namespace
/// (longshot, RX_VK_MIRROR_SPARSE) The wait a submission of recordings takes for the sparse mirrors' binds before it, on the
/// GPU; false: none yet (dev.present_mu held, as the binds are made)
bool memory_sparse_wait(VkSemaphoreSubmitInfo* w) {
    const uint64_t v = sparse_tl_value.load(std::memory_order_relaxed);
    if (!sparse_tl || !v) return false;
    *w = {VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO};
    w->semaphore = sparse_tl, w->value = v, w->stageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    return true;
}
/// (longshot) A sparse texture's binds (vk_texture.cpp's sparse_flush) on the mirrors' binds timeline: the submissions after
/// them wait for them on the GPU (memory_sparse_wait), where the recording thread waited for each on a fence, which waited
/// for the whole queue (~3 ms a bind, as the mirrors' did). *signaled: the value they reach when done
VkResult memory_sparse_bind(const VkBindSparseInfo& si, bool idle, uint64_t* signaled) {
    std::lock_guard qk(dev.present_mu);
    uint64_t next = 0;
    const VkResult res = sparse_tl_bind(si, idle, &next);
    *signaled = res == VK_SUCCESS ? next : 0;
    return res;
}
/// Waits on the CPU until the binds' timeline reaches `value` (at once when it has): memory a bind may still use is not freed
void memory_sparse_done(uint64_t value) {
    if (!value || sparse_tl_done() >= value) return;
    VkSemaphoreWaitInfo wi{VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO};
    wi.semaphoreCount = 1;
    wi.pSemaphores = &sparse_tl;
    wi.pValues = &value;
    vkWaitSemaphores(dev.device, &wi, UINT64_MAX);
}
namespace {
bool sparse_bind(VkBuffer buffer, std::vector<VkSparseMemoryBind>& binds) {
    if (binds.empty()) return true;
    std::vector<VkSparseBufferMemoryBindInfo> infos{{buffer, (uint32_t)binds.size(), binds.data()}};
    return sparse_bind_infos(std::move(infos));
}
/// A new sparse mirror's memory, in the blocks live marks; false when VMA has none for one or the binding failed (nothing
/// kept then: the buffer is the caller's)
bool sparse_fill(Pool& p, VkBuffer buffer, const VkMemoryRequirements& req, const std::vector<uint8_t>& live) {
    const uint64_t b = req.alignment;
    const size_t nb = (size_t)((req.size + b - 1) / b);
    std::vector<VmaAllocation> blocks(nb, nullptr);
    std::vector<VkSparseMemoryBind> binds;
    bool ok = true;
    for (size_t i = 0; i < nb && i < live.size(); i++) {
        if (!live[i]) continue;
        VkDeviceMemory m = VK_NULL_HANDLE;
        uint64_t off = 0;
        if (!alloc_sparse_block(req, blocks[i], m, off, SparseBlock::mirror)) {
            ok = false;
            break;
        }
        const uint64_t at = (uint64_t)i * b;
        binds.push_back({at, std::min(b, req.size - at), m, off, 0});
    }
    if (ok) ok = sparse_bind(buffer, binds);
    if (!ok) {
        for (VmaAllocation a : blocks) free_sparse_block(a);
        return false;
    }
    p.sparse = true;
    p.sparse_block_bytes = req.alignment, p.sparse_size = req.size, p.sparse_types = req.memoryTypeBits;
    sparse_unbind_block = std::max<VkDeviceSize>(sparse_unbind_block, req.alignment);
    p.has.assign(nb, 0);
    p.wanted.assign(nb, 0);
    p.block_dead_since.assign(nb, 0);
    p.released.assign(nb, nullptr);
    p.release_gen.assign(nb, 0);
    p.last_bound.assign(nb, 0);
    p.any_wanted = false;
    p.resident_bytes = 0;
    for (size_t i = 0; i < nb; i++)
        if (blocks[i]) p.has[i] = 1, p.resident_bytes += b;
    p.blocks = std::move(blocks);
    p.mirror = buffer;
    p.mirror_alloc = nullptr;
    sparse_live.insert(buffer);
    return true;
}
/// The page table over a sparse mirror's blocks [first, end): its own pages where a block has memory, guest memory's where
/// it has none (deferred into the recording's uploads, as every change of the table)
void sparse_table(const Pool& p, VkDeviceAddress mirror_address, size_t first, size_t end) {
    const uint64_t b = sparse_block(p);
    for (size_t i = first; i < end;) {
        const bool has = block_has(p, i);
        size_t j = i + 1;
        while (j < end && block_has(p, j) == has) j++;
        const uint64_t lo = p.lo + (uint64_t)i * b, hi = std::min(p.hi, p.lo + (uint64_t)j * b);
        if (hi > lo) guest_pages_set(lo, hi, has ? mirror_address + (lo - p.lo) : p.address + (lo - p.lo));
        i = j;
    }
}
VkDeviceAddress buffer_address(VkBuffer buffer) {
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = buffer;
    return vkGetBufferDeviceAddress(dev.device, &da);
}
/// A binding reached blocks [off, off + size): they are in use, whatever game pool is there (a binding with a guessed size
/// runs past a pool's end), and are not given back while bindings keep reaching them (sparse_release). Without the lock too
void sparse_touch(Pool& p, uint64_t off, uint64_t size) {
    if (!p.sparse) return;
    size_t a = 0, e = 0;
    sparse_mirror::block_span(off, size, sparse_block(p), p.last_bound.size(), &a, &e);
    for (size_t i = a; i < e; i++) std::atomic_ref<uint64_t>(p.last_bound[i]).store(mirror_epoch, std::memory_order_relaxed);
}
uint64_t last_bound_of(const Pool& p, size_t i) {
    return std::atomic_ref<uint64_t>(const_cast<uint64_t&>(p.last_bound[i])).load(std::memory_order_relaxed);
}
/// Whether no block [off, off + size) reaches has memory (one that does too is counted)
bool sparse_none(const Pool& p, uint64_t off, uint64_t size) {
    size_t a = 0, e = 0;
    sparse_mirror::block_span(off, size, sparse_block(p), p.has.size(), &a, &e);
    for (size_t i = a; i < e; i++)
        if (block_has(p, i)) {
            st_sparse_mixed++;
            return false;
        }
    return true;
}
/// Whether every block [off, off + size) reaches that has no memory lies outside every game pool (pools_mu held): the usual
/// mixed binding, one with a guessed size that runs past a pool's end. The mirror serves it as it is then: those blocks read 0
/// and drop writes (residencyNonResidentStrict), and nothing of the game's is there. Within a pool, a block with none holds
/// the game's bytes in guest memory only, and the binding is served from there (sparse_want)
bool sparse_gaps_outside_pools(const Pool& p, uint64_t off, uint64_t size) {
    const uint64_t b = sparse_block(p);
    size_t a = 0, e = 0;
    sparse_mirror::block_span(off, size, b, p.has.size(), &a, &e);
    if (e <= a) return true;
    // (the blocks [a, e) within the pool, block-aligned from p.lo as the mirror's: live[i - a] is block i's)
    const uint64_t lo = p.lo + (uint64_t)a * b, hi = std::min(p.hi, p.lo + (uint64_t)e * b);
    if (hi <= lo) return true;
    thread_local std::vector<uint8_t> live;   // (kept: this runs at each such binding, and at write-backs that reach one)
    sparse_mirror::live_blocks(lo, hi, b, guest_pools.begin(), guest_pools.end(), live);
    for (size_t i = a; i < e; i++)
        if (!block_has(p, i) && i - a < live.size() && live[i - a]) return false;
    return true;
}
/// A binding reached blocks with no memory: they get it at the next submission (pools_mu held)
void sparse_want(Pool& p, uint64_t off, uint64_t size) {
    size_t a = 0, e = 0;
    sparse_mirror::block_span(off, size, sparse_block(p), p.wanted.size(), &a, &e);
    for (size_t i = a; i < e; i++)
        if (!p.blocks[i]) p.wanted[i] = 1;
    if (!p.any_wanted) p.any_wanted = true, sparse_wanted.push_back(&p);
}
void cap_pages_over(Pool& p, uint64_t lo, uint64_t hi, std::map<VkBuffer, std::vector<VkBufferCopy>>& over);   // (below, mirror_make's)
void sparse_grow_all(const std::vector<Pool*>& pools);   // (below)
void sparse_want_live();
void sparse_release();
void sparse_reap();
// (longshot, 11-07) The counter reports the replay writes into guest memory on the CPU (vk_replay.cpp NOP_REPORT_COUNTER), by
// guest address: a mirrored pool's write-back copied the GPU's mirror over them at the end of the submission, the mirror's
// stale words over the replay's newer ones, and the next render condition read those: a lighting pass left out, the whole lit
// scene black for a frame (the one-frame dark flashes, every 15-30 frames; 17 in 40 s of Kokiri, 0 with mirrors off). They are
// left out of the write-back now.
std::mutex cpu_words_mu;
// (two sorted sets with no word in both, and the words noted since the last merge: those go into the recent set, which
// goes into the big one only once it is an eighth of its size. A std::set took a node a word and freed 65536 of them at
// once when it filled, ~4% of the replay thread in a Kokiri profile; one sorted vector with every write-back's new words
// merged in moved the whole of it each time, ~2.4% on a 3900X there (11-08): report words come at new addresses all the time)
std::vector<uint64_t> cpu_words, cpu_words_recent, cpu_words_new;
wb_cpu_words_fast::CpuWordsPageSet cpu_words_set;
int cw_last_mode = -1;
void sorted_merge(std::vector<uint64_t>& into, const uint64_t* b, const uint64_t* e) {
    const size_t mid = into.size();
    into.insert(into.end(), b, e);
    std::inplace_merge(into.begin(), into.begin() + (ptrdiff_t)mid, into.end());
}
void cpu_words_merge() {   // (holding cpu_words_mu)
    if (cpu_words_new.empty()) return;
    std::sort(cpu_words_new.begin(), cpu_words_new.end());
    cpu_words_new.erase(std::unique(cpu_words_new.begin(), cpu_words_new.end()), cpu_words_new.end());
    // (only the words not kept already: the same report words come every frame)
    size_t fresh = 0;
    for (const uint64_t w : cpu_words_new)
        if (!std::binary_search(cpu_words.begin(), cpu_words.end(), w) &&
            !std::binary_search(cpu_words_recent.begin(), cpu_words_recent.end(), w))
            cpu_words_new[fresh++] = w;
    if (fresh) sorted_merge(cpu_words_recent, cpu_words_new.data(), cpu_words_new.data() + fresh);
    if (cpu_words_recent.size() > std::max<size_t>(4096, cpu_words.size() / 8)) {
        sorted_merge(cpu_words, cpu_words_recent.data(), cpu_words_recent.data() + cpu_words_recent.size());
        cpu_words_recent.clear();
    }
    cpu_words_new.clear();
}
void cw_sync_mode(int mode) {   // (holding cpu_words_mu)
    if (cw_last_mode == mode) return;
    if (cw_last_mode == -1) {
        cw_last_mode = mode;
        return;
    }
    if (cw_last_mode == wb_cpu_words_fast::kOff) {
        // 0 -> 1 or 0 -> 2: merge baseline and populate cpu_words_set
        cpu_words_merge();
        cpu_words_set.clear();
        for (const uint64_t w : cpu_words) cpu_words_set.insert_range_raw(w, 8);
        for (const uint64_t w : cpu_words_recent) cpu_words_set.insert_range_raw(w, 8);
        if (mode == wb_cpu_words_fast::kOn) cpu_words.clear(), cpu_words_recent.clear(), cpu_words_new.clear();
    } else if (cw_last_mode == wb_cpu_words_fast::kOn) {
        // 1 -> 0 or 1 -> 2: rebuild sorted baseline from cpu_words_set
        cpu_words.clear(), cpu_words_recent.clear(), cpu_words_new.clear();
        cpu_words.reserve(cpu_words_set.total_words);
        cpu_words_set.for_each_word([&](uint64_t w) { cpu_words.push_back(w); });
        std::sort(cpu_words.begin(), cpu_words.end());
        if (mode == wb_cpu_words_fast::kOff) cpu_words_set.clear();
    } else {
        // 2 -> 0 or 2 -> 1: drop whichever representation is no longer active
        if (mode == wb_cpu_words_fast::kOff) cpu_words_set.clear();
        else cpu_words.clear(), cpu_words_recent.clear(), cpu_words_new.clear();
    }
    cw_last_mode = mode;
}
void cut_cpu_words_baseline(const Pool& p, std::vector<VkBufferCopy>& runs) {
    cpu_words_merge();
    if (cpu_words.empty() && cpu_words_recent.empty()) return;
    std::vector<VkBufferCopy> out;
    for (const VkBufferCopy& r : runs) {
        uint64_t at = r.srcOffset;
        const uint64_t end = r.srcOffset + r.size;
        // A run can start inside an owned word: include that word when cutting the overlap.
        const uint64_t first = (p.lo + at) & ~7ull, last = p.lo + end;
        auto a = std::lower_bound(cpu_words.begin(), cpu_words.end(), first);
        auto b = std::lower_bound(cpu_words_recent.begin(), cpu_words_recent.end(), first);
        for (;;) {   // (both sets' words in the run, in order)
            const bool in_a = a != cpu_words.end() && *a < last, in_b = b != cpu_words_recent.end() && *b < last;
            if (!in_a && !in_b) break;
            const uint64_t w = (in_a && (!in_b || *a < *b) ? *a++ : *b++) - p.lo;
            if (w > at) out.push_back({at, at, w - at});
            at = std::max(at, w + 8);
        }
        if (end > at) out.push_back({at, at, end - at});
    }
    runs.swap(out);
}
} // namespace
void cpu_words_fast_close() {
    const uint64_t checks = st_cw_fast.checks.load(std::memory_order_relaxed);
    if (!checks) return;
    logf("vk: wb_cpu_words_fast memo check: %llu checks, %llu rejects, %llu cuts, %llu sparse_skips, %llu addr_hits, %llu mismatches",
         (unsigned long long)checks, (unsigned long long)st_cw_fast.fast_rejects.load(std::memory_order_relaxed),
         (unsigned long long)st_cw_fast.cuts.load(std::memory_order_relaxed),
         (unsigned long long)st_cw_fast.sparse_skips.load(std::memory_order_relaxed),
         (unsigned long long)st_cw_fast.addr_hits.load(std::memory_order_relaxed),
         (unsigned long long)st_cw_fast.mismatches.load(std::memory_order_relaxed));
}
void memory_cpu_owned(uint64_t guest, uint64_t size) {
    // (no mirrors: no write-back will ever cut these words out, and they piled up to 65536 to be sorted, merged and dropped)
    if (!guest || !mirror_on()) return;
    const int mode = wb_cpu_words_fast_mode();
    std::lock_guard lk(cpu_words_mu);
    cw_sync_mode(mode);
    if (mode != wb_cpu_words_fast::kOn) {
        if (cpu_words.size() + cpu_words_recent.size() + cpu_words_new.size() > 65536) {   // (as before: forgotten when it gets this big)
            cpu_words_merge();   // (which leaves cpu_words_new empty)
            if (cpu_words.size() + cpu_words_recent.size() > 65536) cpu_words.clear(), cpu_words_recent.clear();
        }
        for (uint64_t a = guest & ~7ull; a < guest + size; a += 8) cpu_words_new.push_back(a);
    }
    if (mode != wb_cpu_words_fast::kOff) cpu_words_set.insert_range(guest, size);
    // (the write itself, guest_cpu_write, has told the write-back diff's shadows)
}
namespace {
// (a write-back's runs with the replay's own words cut out of them: runs of p, offsets in the pool)
void cut_cpu_words(const Pool& p, std::vector<VkBufferCopy>& runs) {
    const int mode = wb_cpu_words_fast_mode();
    std::lock_guard lk(cpu_words_mu);
    cw_sync_mode(mode);
    if (mode == wb_cpu_words_fast::kOff) {
        cut_cpu_words_baseline(p, runs);
        return;
    }
    static thread_local std::vector<VkBufferCopy> cw_scratch;
    if (mode == wb_cpu_words_fast::kOn) {
        cpu_words_set.cut_runs(p.lo, p.hi, runs, cw_scratch);
        return;
    }
    static thread_local std::vector<VkBufferCopy> orig, fast_out;
    orig = runs;
    fast_out = orig;
    cut_cpu_words_baseline(p, runs);
    cpu_words_set.cut_runs(p.lo, p.hi, fast_out, cw_scratch);
    const uint64_t checks = st_cw_fast.checks.fetch_add(1, std::memory_order_relaxed) + 1;
    const auto eq_copy = [](const VkBufferCopy& a, const VkBufferCopy& b) {
        return a.srcOffset == b.srcOffset && a.dstOffset == b.dstOffset && a.size == b.size;
    };
    if (fast_out.size() == orig.size() && std::equal(fast_out.begin(), fast_out.end(), orig.begin(), eq_copy)) {
        st_cw_fast.fast_rejects.fetch_add(1, std::memory_order_relaxed);
    } else {
        st_cw_fast.cuts.fetch_add(1, std::memory_order_relaxed);
    }
    if (runs.size() != fast_out.size() || !std::equal(runs.begin(), runs.end(), fast_out.begin(), eq_copy)) {
        const uint64_t mm = st_cw_fast.mismatches.fetch_add(1, std::memory_order_relaxed) + 1;
        if (mm <= 16) {
            logf("vk: wb_cpu_words_fast MISMATCH on pool %#llx..%#llx: orig=%zu base=%zu fast=%zu set_words=%zu",
                 (unsigned long long)p.lo, (unsigned long long)p.hi, orig.size(), runs.size(), fast_out.size(),
                 cpu_words_set.total_words);
        }
    }
    if (checks % 2000 == 0) {
        logf("vk: wb_cpu_words_fast memo check: %llu checks, %llu rejects, %llu cuts, %llu sparse_skips, %llu addr_hits, %llu mismatches",
             (unsigned long long)checks, (unsigned long long)st_cw_fast.fast_rejects.load(std::memory_order_relaxed),
             (unsigned long long)st_cw_fast.cuts.load(std::memory_order_relaxed),
             (unsigned long long)st_cw_fast.sparse_skips.load(std::memory_order_relaxed),
             (unsigned long long)st_cw_fast.addr_hits.load(std::memory_order_relaxed),
             (unsigned long long)st_cw_fast.mismatches.load(std::memory_order_relaxed));
    }
}

// ---- a pool remade larger (a 16 MB chunk the game's next pool runs past): the old one leaves the table but stays
// alive, as this submission's bindings, its mirror syncs and its write-backs still use it. Erasing it left those
// lists pointing into a freed map node: the write-back copied with garbage handles and the device was lost (the
// daytime title scene, whose pools cross chunk ends). Retired pools are kept (a few, never reused). ----
// (Extracted from the table, not erased: the node, and the Pool in it, stay where they were, so the mirror's lists and
// the pool cache still point at a live one.)
std::deque<std::map<uint64_t, Pool>::node_type> retired_pools;

void retire_pool(std::map<uint64_t, Pool>::iterator it) {
    Pool* old = &it->second;
    shadow_free(*old);   // (its write-backs in this submission, if any, copied whole)
    guest_pages_set(old->lo, old->hi, 0);
    old->retired_value = std::max(old->last_value, mem_rec_value);
    if (alias_dirty) old->alias_ref = alias_epoch;   // (recorded work may still reach it: no memory over its bytes until a handoff)
    old->retired_ms = import_now_ms();   // (the wait before its import is given back counts from here)
    std::erase(mirror_wanted, old);   // (the new pool gets the mirror)
    if (old->any_wanted) std::erase(sparse_wanted, old), old->any_wanted = false;   // (and the blocks a binding wanted)
    if (old->mstate == Pool::MIRROR_WANTED) old->mstate = Pool::MIRROR_NONE;
    // (EvilOOT, 11-07) what the GPU wrote into its mirror and nowhere else (the culling's bare table entries past their first
    // 64 bytes, stores through the page table) was lost here: the new pool's mirror is filled from guest memory. Kokiri's
    // foliage records, written by the GPU while the scene loaded and its pools were remade larger, came out zero: every
    // count 0, the trees' leaf clusters never drawn. So the new mirror inherits them (mirror_make)
    if (old->mstate == Pool::MIRROR_ON) old->inherit_pending = true, old->retired_epoch = mirror_epoch;
    pools_gen++;
    update_bind_stamp_fast();
    retired_pools.push_back(imported_take(it));
    last_pool = nullptr;
    std::fill(std::begin(pool_cache), std::end(pool_cache), nullptr);
    static int logged;
    if (logged++ < 8 || retired_pools.size() % 64 == 0)
        logf("vk: pool %#llx remade larger (%zu retired)", (unsigned long long)old->lo, retired_pools.size());
}
int64_t st_sync_bytes, st_sync_copies, st_wb_bytes, st_mirrors;
int64_t st_mirrors_freed = 0;   // (with st_mirrors: equal while no pool has a mirror)
int64_t st_sync_live_pages, st_sync_cap_pages, st_sync_old_pages;   // (mirror syncs' dirty pages: live / this submit's capture / an earlier one's)
std::unordered_map<uint64_t, int64_t> live_by_pool;
std::unordered_map<uint64_t, std::pair<int64_t, int>> direct_by_pool;   // (bindings the GPU reads in guest memory: count, state)
std::unordered_map<uint64_t, uint64_t> direct_bytes_by_pool;           // (and the bytes of those bindings: what the GPU may read over PCIe, a binding's whole range)
int64_t live_seen = 0;   // (pool -> pages its syncs read live, since the last report)

void transfer_barrier(VkCommandBuffer cmd) {
    full_barrier(cmd, "barrier (write-back or sync)");   // (the same barrier; one right after another is left out)
}

// Captured pages in a run are copied from one buffer to one mirror. Combining only contiguous source and
// destination bytes leaves gaps, overlaps and the order of the remaining regions unchanged.
void append_capture_copy(std::vector<VkBufferCopy>& runs, const VkBufferCopy& next) {
    if (!runs.empty()) {
        VkBufferCopy& last = runs.back();
        if (last.size && next.size && last.size <= UINT64_MAX - last.srcOffset &&
            last.size <= UINT64_MAX - last.dstOffset && next.size <= UINT64_MAX - last.size &&
            next.size <= UINT64_MAX - next.srcOffset && next.size <= UINT64_MAX - next.dstOffset &&
            last.srcOffset + last.size == next.srcOffset && last.dstOffset + last.size == next.dstOffset) {
            last.size += next.size;
            return;
        }
    }
    runs.push_back(next);
}

// ---- RX_VK_MEM_CHECK: a sync's candidate pages judged by their bytes (mem_check.h) ----
// The check's records say a sync may be copying the CPU's page over words the GPU wrote. Whether it does is in the
// bytes: the mirror's page is read back as it is before the sync (a copy into a small host buffer, recorded ahead of
// the sync's own copies in the same uploads), and once the GPU is done with that recording it is compared with what the
// sync copied and with what the last sync of the page copied. Only with the switch set: none of this exists otherwise.
extern std::unordered_map<uint32_t, uint64_t> rb_pages;   // (below: the pages the game reads back)
constexpr uint32_t kProbeSlots = 16384;   // (4 KB each, 64 MB: candidates waiting for the GPU; more at once are not judged)
struct MemProbe {
    mem_check::Cand cand;
    uint64_t page = 0, pool_lo = 0, value = 0;
    uint32_t slot = 0;
    int have_prev = 0;       // (mem_check's exchange: 1 the bytes of the page's last sync, 0 its first, -1 not followed)
    size_t lo = 0, hi = 0;   // (the part of the page the sync copies)
    std::string what;
    std::vector<uint8_t> prev, cur;
};
VkBuffer probe_buf = VK_NULL_HANDLE;
VmaAllocation probe_alloc = nullptr;
uint8_t* probe_map = nullptr;
bool probe_tried = false;
std::vector<uint32_t> probe_free;
std::deque<MemProbe> probes;   // (pools_mu)
/// (pools_mu held) What the renderer knows of a page, for the log of one lost at a sync
std::string mem_check_describe(const Pool& p, uint64_t page) {
    uint64_t wb = 0, diff = 0, whole = 0, direct = 0;
    {
        std::lock_guard lk(wb_pages_mu);
        wb = wb_pages.get(page), diff = wb_diff_pages.get(page), whole = wb_whole_pages.get(page), direct = wb_direct.get(page);
    }
    char text[400];
    const int n = snprintf(text, sizeof text, "pool of %llu KB%s%s%s%s; %s; last written back by submission %llu (diff pass %llu, "
                           "whole copy %llu, in place %llu), the GPU now at %llu",
                           (unsigned long long)((p.hi - p.lo) >> 10), p.sparse ? ", sparse mirror" : "", p.shadow ? ", with a shadow" : "",
                           p.gpu_only ? ", the GPU writes it through pointers" : "", p.gpu_written ? ", a written binding" : "",
                           rb_pages.count((uint32_t)page) ? "a page the game reads back (invalidate) and waits for"
                                                          : "not a page the game reads back",
                           (unsigned long long)wb, (unsigned long long)diff, (unsigned long long)whole, (unsigned long long)direct,
                           (unsigned long long)mem_completed);
    (void)n;
    return text;
}
/// (pools_mu held) A dirty page of p's mirror is about to be synced from src (4 KB: its capture's slot, or guest memory)
/// page_gen: the page's generation, the stamp that made it dirty
void mem_check_sync(Pool& p, uint64_t page, bool from_capture, const uint8_t* src, uint64_t page_gen) {
    mem_check::Cand cand = mem_checker().sync_page(page, from_capture, p.lo, page_gen);
    if (!cand.mask) return;
    if (probe_free.empty() && !probes.empty()) mem_check_probes_resolve();   // (the ones the GPU is done with, for their slots)
    const bool wanted = (cand.mask & (mem_check::kCandGpu | mem_check::kCandGpuOnly)) != 0;
    MemProbe pr;
    pr.cur.resize(mem_check::kPage), pr.prev.resize(mem_check::kPage);
    if (!src || !guarded_copy(pr.cur.data(), src, mem_check::kPage)) {
        if (wanted) mem_checker().unjudged(cand, mem_check::kWhyOther);
        return;
    }
    pr.have_prev = mem_checker().exchange(page, pr.cur.data(), pr.prev.data());
    if (!wanted) return;
    std::string what;
    if (cand.mask & mem_check::kCandGpu) {   // (how it came to be one: by the write-backs recorded for the page now)
        uint64_t wb = 0, direct = 0;
        bool by_part = false;   // (RX_VK_LATE_BY_PART: the newest write-back's part was done when the capture was made)
        {
            std::lock_guard lk(wb_pages_mu);
            wb = wb_pages.get(page), direct = wb_direct.get(page);
            by_part = late_landed_by_part(page, cand.cap_done, cand.cap_reached);
        }
        const mem_check::Path path = wb <= cand.cap_done ? mem_check::kPathNoWriteBack
                                     : direct >= wb ? mem_check::kPathInPlace
                                     : by_part      ? mem_check::kPathByPart : mem_check::kPathMirror;
        cand.path = path;   // (judged counts a replaced word on kPathByPart apart)
        what = mem_check_describe(p, page);
        mem_checker().candidate_path(page, cand, p.lo, path, what.c_str());
    }
    if (!probe_tried) {
        probe_tried = true;
        void* map = nullptr;
        if (create_buffer((uint64_t)kProbeSlots * mem_check::kPage, VK_BUFFER_USAGE_TRANSFER_DST_BIT, true, probe_buf, probe_alloc, &map) && map) {
            probe_map = (uint8_t*)map;
            for (uint32_t s = kProbeSlots; s-- > 0;) probe_free.push_back(s);
        } else {
            logf("vk: mem check: no buffer to read the mirrors back into: its sync candidates are not judged");
        }
    }
    const uint64_t base0 = page << kPageShift, ga0 = std::max(base0, p.lo), gb0 = std::min(base0 + mem_check::kPage, p.hi);
    // (a sparse mirror's block with no memory: nothing of the GPU's can be there, and there is nothing to read back.
    // One with memory is read back like any mirror's page: the block is not let go while a recording uses it)
    if (p.mirror && p.sparse && !sparse_has(p, ga0 - p.lo, gb0 - ga0)) {
        mem_checker().unbound(cand);
        return;
    }
    if (!probe_map || !p.mirror) {
        mem_checker().unjudged(cand, mem_check::kWhyOther);
        return;
    }
    if (probe_free.empty()) {
        mem_checker().unjudged(cand, mem_check::kWhyPending);
        return;
    }
    const uint64_t base = page << kPageShift, ga = std::max(base, p.lo), gb = std::min(base + mem_check::kPage, p.hi);
    pr.cand = cand, pr.page = page, pr.pool_lo = p.lo, pr.value = mem_rec_value;
    pr.slot = probe_free.back();
    probe_free.pop_back();
    pr.lo = (size_t)(ga - base), pr.hi = (size_t)(gb - base);
    const VkBufferCopy c{ga - p.lo, (uint64_t)pr.slot * mem_check::kPage + (ga - base), gb - ga};
    vkCmdCopyBuffer(upload_command_buffer(), p.mirror, probe_buf, 1, &c);   // (ahead of the sync's copies, recorded after the pages' loop)
    pr.what = what.empty() ? mem_check_describe(p, page) : what;
    probes.push_back(std::move(pr));
}
/// (pools_mu held) The read-backs of the recordings the GPU is done with, judged
void mem_check_probes_resolve() {
    bool read = false;
    while (!probes.empty() && probes.front().value <= mem_completed) {
        MemProbe& pr = probes.front();
        if (!read) invalidate_mapped(probe_alloc, (uint64_t)kProbeSlots * mem_check::kPage), read = true;
        uint8_t mirror[mem_check::kPage];
        std::memcpy(mirror, probe_map + (uint64_t)pr.slot * mem_check::kPage, sizeof mirror);
        mem_checker().judged(pr.page, pr.cand, pr.pool_lo, pr.have_prev, pr.prev.data(), pr.cur.data(), mirror, pr.lo, pr.hi,
                             pr.what.c_str());
        probe_free.push_back(pr.slot);
        probes.pop_front();
    }
}

/// The pages of the pool the CPU wrote since its mirror's sync, copied in (the upload command buffer)
void mirror_sync(Pool& p) {
#ifdef TRACY_ENABLE
    HT_SCOPE("mirror_sync");
#endif
    late_fix_emit();   // (the late pages' fix, before this copies out of a capture's buffer)
    p.synced_epoch = mirror_epoch;
    p.synced_idle = mirror_idle_epoch;
    mirror_synced.push_back(&p);
    std::vector<VkBufferCopy> runs;   // (from guest memory)
    std::map<VkBuffer, std::vector<VkBufferCopy>> cap_runs;   // (from the captures' copies)
    uint64_t run_lo = 0, run_hi = 0;
    const uint64_t end_page = (p.hi + 4095) >> kPageShift;
    const bool note_writes = memory_wb_followed(p.lo, p.hi);   // (wb_learn.h: once a pool, not a page)
    for (uint64_t page = p.lo >> kPageShift; page < end_page;) {
        if (region_gen[page / kRegionPages] <= p.synced_gen) {   // (a clean 2 MB region, or its rest when the pool starts in it)
            page = std::min(end_page, (page / kRegionPages + 1) * kRegionPages);
            continue;
        }
        const uint64_t pg = page_gen(page);
        const bool dirty = pg > p.synced_gen;
        if (dirty && gpu_page(page)) {   // (diagnostic: see memory_stamp_gpu)
            st_sync_gpu_pages++;
            const CapEntry e0 = cap_entry(page);
            const bool live = !(e0.gen && e0.gen == pg && cap_bufs.count(e0.gen));
            st_sync_gpu_live += live;
            static int logged;
            if (logged++ < 40)
                logf("vk: a mirror sync copies the CPU's version of page %#llx over the GPU's (pool %#llx, %s, page gen %llu, "
                     "pool synced at %llu, gen now %llu)", (unsigned long long)(page << kPageShift), (unsigned long long)p.lo,
                     live ? "live" : "from a capture", (unsigned long long)pg, (unsigned long long)p.synced_gen,
                     (unsigned long long)gen_now);
        }
        // (longshot) the CPU wrote this page: in a large binding whose write-back may be left out, the copy below would bring
        // guest memory's stale rest of the page over the GPU's: that binding is written back from now on (wb_learn.h)
        if (dirty && note_writes) memory_note_cpu_access(page << kPageShift, 1ull << kPageShift, true);
        if (dirty && protect_bare_on() && prot_page_since(page, p.synced_gen)) {   // (the GPU's records kept: see prot_pages)
            st_prot_kept++;
            page++;
            continue;
        }
        if (dirty) {   // (as a capture took it, if the page was not written since)
            const CapEntry e = cap_entry(page);
            if (e.gen && e.gen == pg) {
                auto b = cap_bufs.find(e.gen);
                if (b != cap_bufs.end()) {
                    const uint64_t ga = std::max(page << kPageShift, p.lo), gb = std::min((page + 1) << kPageShift, p.hi);
                    append_capture_copy(cap_runs[b->second.buffer],
                        {(uint64_t)e.slot * 4096 + (ga - (page << kPageShift)), ga - p.lo, gb - ga});
                    b->second.last_use = std::max(b->second.last_use, cur_cap_value);
                    (e.gen == cur_cap_gen ? st_sync_cap_pages : st_sync_old_pages)++;
                    if (mem_check_on())   // (RX_VK_MEM_CHECK: over a newer GPU write?)
                        mem_check_sync(p, page, true, (const uint8_t*)b->second.map + (uint64_t)e.slot * 4096, pg);
                    page++;
                    continue;
                }
            }
        }
        if (dirty) {
            st_sync_live_pages++;   // (dirty, not in this submit's capture: guest memory as it is now)
            live_by_pool[p.lo]++;
            if (mem_check_on()) {   // (RX_VK_MEM_CHECK: a live read, by why no capture had the page)
                const CapEntry e = cap_entry(page);
                mem_check_sync(p, page, false, (const uint8_t*)host->guest_base() + (page << kPageShift), pg);
                mem_checker().live_read(page, pg, e.gen, e.gen && cap_bufs.count(e.gen));
            }
            {   // (RX_VK_LOG_LIVE=1: why, 300 lines: the page's generation, its entry's, the newest capture's)
                static const bool log_live = env_on("RX_VK_LOG_LIVE");
                static int logged;
                if (log_live && logged < 300 && (++live_seen % 97) == 0) {
                    logged++;
                    const CapEntry e = cap_entry(page);
                    logf("vk: live page %#llx: gen %llu, entry gen %llu (buffer %s), current capture %llu, pool synced at %llu, gen now %llu",
                         (unsigned long long)(page << kPageShift), (unsigned long long)pg, (unsigned long long)e.gen,
                         e.gen ? (cap_bufs.count(e.gen) ? "kept" : "gone") : "-", (unsigned long long)cur_cap_gen,
                         (unsigned long long)p.synced_gen, (unsigned long long)gen_now);
                }
            }
            const uint64_t a = std::max(page << kPageShift, p.lo) - p.lo, b = std::min((page + 1) << kPageShift, p.hi) - p.lo;
            if (run_hi == a && run_hi) run_hi = b;
            else {
                if (run_hi) runs.push_back({run_lo, run_lo, run_hi - run_lo});
                run_lo = a, run_hi = b;
            }
        }
        page++;
    }
    if (run_hi) runs.push_back({run_lo, run_lo, run_hi - run_lo});
    // These uploads supersede prior mirror-only writes. Pending GPU work still has its timeline notes.
    if (!p.u8_hidden.empty())
        for (const auto& r : runs) p.u8_reveal(p.lo + r.dstOffset, p.lo + r.dstOffset + r.size);
    for (const auto& [buf, rs] : cap_runs) {
        if (!p.u8_hidden.empty())
            for (const auto& r : rs) p.u8_reveal(p.lo + r.dstOffset, p.lo + r.dstOffset + r.size);
        if (msync_pass_on() && msync_pass_add(p, buf, rs)) {   // (as the pass's chunks: dispatched below, or after the presync's loop)
            if (p.shadow) {   // (RX_VK_PASS_TIMING: a span of their own; the copies' span below times both)
                GprofSpan gp(upload_command_buffer(), "msync shadow copies (CPU pages from a capture -> shadow)");
                gp.items = (int)rs.size();
                for (const VkBufferCopy& r : rs) gp.bytes += r.size;
                shadow_sync_copy(upload_command_buffer(), buf, p, rs);   // (the shadow as the mirror, as below: the pass writes the mirror only)
            }
            for (const VkBufferCopy& r : rs) st_sync_bytes += (int64_t)r.size;
            st_sync_copies += (int64_t)rs.size();
            continue;
        }
        GprofSpan gp(upload_command_buffer(), "msync copies (CPU pages from a capture -> mirror)");
        gp.items = (int)rs.size();
        vkCmdCopyBuffer(upload_command_buffer(), buf, p.mirror, (uint32_t)rs.size(), rs.data());
        shadow_sync_copy(upload_command_buffer(), buf, p, rs);   // (the shadow as the mirror: see shadow_sync_copy)
        for (const VkBufferCopy& r : rs) st_sync_bytes += (int64_t)r.size, gp.bytes += r.size;
        st_sync_copies += (int64_t)rs.size();
    }
    msync_pass_flush();
    if (runs.empty()) return;
    checkpoint_mark(upload_command_buffer(), p.lo, 'm');
    GprofSpan gp(upload_command_buffer(), "msync copies (CPU pages live from guest memory -> mirror)");
    gp.items = (int)runs.size();
    note_in_place_read();   // (these pages as guest memory has them when the GPU gets here)
    vkCmdCopyBuffer(upload_command_buffer(), p.buffer, p.mirror, (uint32_t)runs.size(), runs.data());
    shadow_sync_copy(upload_command_buffer(), p.buffer, p, runs);
    for (const VkBufferCopy& r : runs) st_sync_bytes += (int64_t)r.size, gp.bytes += r.size;
    st_sync_copies += (int64_t)runs.size();
}

} // namespace

// ---- (longshot) Large written bindings the CPU does not read: no write-back (RX_VK_WB_MAX_KB, wb_learn.h) ----
// The table is fed from the bindings (wb_leave_out, the replay's threads, pools_mu held), the CPU's reads (memory_note_cpu_read,
// invalidate on the game's threads) and the CPU's writes that a mirror sync copies (mirror_sync); its own mutex, taken last.
// RX_VK_WB_MAX_KB=<KB>: the size from which a binding may be left out (1024 when unset;
// 0: every written binding written back); RX_VK_WB_PROBATION=<submissions>: how many submissions write it whole before it is (8)
std::mutex wb_learn_mu;
wb_learn::Table wb_table;
int64_t st_wb_left, st_wb_left_bytes, st_wb_stale;
uint64_t wb_cap() {
    static const uint64_t v = [] {
        // (hookshot) Default to 1024 KB cap to prevent ~68 MB/frame of unread culling write-backs over PCIe
        // (the writeback_max_kb setting, RX_VK_WB_MAX_KB: 0 Auto, else n + 1, the switch's text through wb_learn::max_bytes;
        // writeback_probation, RX_VK_WB_PROBATION: 0 Auto, the table's)
        const SettingText max_kb = setting_number(settings_start().writeback_max_kb, 1);
        const uint64_t b = max_kb.c_str() ? wb_learn::max_bytes(max_kb.c_str()) : (1024ull << 10);
        if (settings_start().writeback_probation > 0) wb_table.probation = (uint32_t)settings_start().writeback_probation;
        if (b) logf("vk: written bindings over %llu KB are written back only where the CPU reads or writes them, after %u submissions "
                    "whole (RX_VK_WB_MAX_KB)", (unsigned long long)(b >> 10), wb_table.probation);
        return b;
    }();
    return v;
}
// (longshot) pages ever followed by wb_table (below 512 GB), read lock-free before taking wb_learn_mu
PageMarks<kPages, kChunkPages> wb_followed_ever;
// (a written binding [lo, hi): false, write it all back; true, only the guest ranges in keep, the parts the CPU has touched)
bool wb_leave_out(uint64_t lo, uint64_t hi, std::vector<std::pair<uint64_t, uint64_t>>& keep) {
    if (!wb_cap()) return false;
    std::lock_guard lk(wb_learn_mu);
    if (hi > lo && hi - lo > wb_cap() && lo < (kPages << kPageShift))
        wb_followed_ever.mark(lo >> kPageShift, (hi - 1) >> kPageShift);
    if (!wb_table.plan(lo, hi, wb_cap(), mirror_epoch, keep)) return false;   // (mirror_epoch: the submission)
    uint64_t kept = 0;
    for (const auto& k : keep) kept += k.second - k.first;
    st_wb_left++, st_wb_left_bytes += (int64_t)(hi - lo - kept);
    return true;
}
void memory_note_cpu_access(uint64_t guest, uint64_t size, bool write) {
    if (!size || !wb_cap()) return;
    constexpr uint64_t kLimit = kPages << kPageShift;
    if (wb_learn_fast_on() && guest < kLimit && size <= kLimit - guest &&
        !wb_followed_ever.any(guest >> kPageShift, (guest + size - 1) >> kPageShift))
        return;
    bool stale;
    {
        std::lock_guard lk(wb_learn_mu);
        // (only in a large binding followed: the CPU's other reads and writes, all over memory, would only fill the table)
        if (!wb_table.followed(guest, guest + size)) return;
        stale = wb_table.read(guest, guest + size);
        if (stale) st_wb_stale++;
    }
    static std::atomic<int> told{0};
    if (stale && told++ < 20)
        logf("vk: the CPU %s %#llx +%#llx, in a binding whose write-back was left out: written back from now on (RX_VK_WB_MAX_KB=0: "
             "every one)", write ? "wrote" : "read", (unsigned long long)guest, (unsigned long long)size);
}
void memory_note_cpu_read(uint64_t guest, uint64_t size) { memory_note_cpu_access(guest, size, false); }
bool memory_wb_followed(uint64_t lo, uint64_t hi) {
    if (!wb_cap()) return false;
    if (wb_learn_fast_on() && lo < hi && hi <= (kPages << kPageShift) &&
        !wb_followed_ever.any(lo >> kPageShift, (hi - 1) >> kPageShift))
        return false;
    std::lock_guard lk(wb_learn_mu);
    return wb_table.followed(lo, hi);
}
static void wb_learn_report() {   // (memory_end_submission, every 600 submits)
    if (!wb_cap()) return;
    std::lock_guard lk(wb_learn_mu);
    logf("vk: write-backs left out (600 submits): %lld, %.1f MB; %zu bindings followed, %zu ranges the CPU read, %llu resets; CPU reads "
         "or writes of one left out: %lld so far", (long long)st_wb_left, st_wb_left_bytes / 1048576.0, wb_table.seen(), wb_table.reads(),
         (unsigned long long)wb_table.resets(), (long long)st_wb_stale);
    st_wb_left = st_wb_left_bytes = 0;
}
// (longshot, diagnostics) RX_VK_LOG_WB_SKIPS=1: the written bindings left out, by guest range, every 600 submits
struct WbSkip { uint64_t hi, n, bytes; };
std::mutex wb_skips_mu;
std::map<uint64_t, WbSkip> wb_skips;   // (by guest start)
static bool wb_skips_log() {
    static const bool v = env_on("RX_VK_LOG_WB_SKIPS");
    return v;
}
static void wb_skip_note(uint64_t lo, uint64_t hi) {
    std::lock_guard lk(wb_skips_mu);
    WbSkip& s = wb_skips[lo];
    s.hi = std::max(s.hi, hi), s.n++, s.bytes += hi - lo;
}
static void wb_skips_report() {
    std::vector<std::pair<uint64_t, uint64_t>> top;   // (bytes, lo)
    uint64_t all = 0;
    std::lock_guard lk(wb_skips_mu);
    for (const auto& [lo, s] : wb_skips) top.push_back({s.bytes, lo}), all += s.bytes;
    std::sort(top.rbegin(), top.rend());
    std::string t;
    for (size_t i = 0; i < top.size() && i < 12; i++) {
        const WbSkip& s = wb_skips[top[i].second];
        char b[112];
        snprintf(b, sizeof b, " %#llx+%#llx: %llu, %.1f MB;", (unsigned long long)top[i].second,
                 (unsigned long long)(s.hi - top[i].second), (unsigned long long)s.n, s.bytes / 1048576.0);
        t += b;
    }
    logf("vk: write-backs skipped (RX_VK_WB_MAX_KB, 600 submits): %zu ranges, %.1f MB; the largest:%s", wb_skips.size(),
         all / 1048576.0, t.c_str());
    for (auto& kv : wb_skips) kv.second.bytes = 0, kv.second.n = 0;
}

// ---- (from PR 430, YunaraDebugs) Readback pages: GPU results the CPU reads (invalidate) and then writes, as the game's exposure meter (a
// sum the GPU adds into each frame; the CPU reads it and stores 0 back). On the console the GPU adds into that memory as it is when
// its work runs, the CPU's 0 included. Here it adds into the pool's mirror, which takes the CPU's 0 only at a mirror sync of a submit
// made after it: one made just before (the game's threads overlap) adds onto the old sum, the CPU reads 2x the next frame and 0 the
// one after, and the exposure steps (the light dimming or flaring for a frame). So each submission first copies those
// pages from guest memory into the mirror, on the GPU as its work starts, last of the uploads: what the CPU wrote by then is what the
// GPU adds to. ----
// (longshot) A recording that joined an open submission (a part after its first, or frame generation's after its write-back)
// refreshes a page only with RX_VK_FOLLOW_STORES off (stores through the page table, bound nowhere, may have written it)
namespace {
std::unordered_map<uint32_t, uint64_t> rb_pages;   // (guest page -> mirror_epoch it was last read at)
std::atomic<int64_t> st_rb_refresh{0}, st_rb_held{0};
// (the open submission the recording this thread is making joined; 0: none: it opens one, or comes after one's end)
thread_local uint64_t rb_joined = 0;
}
void memory_note_readback(uint64_t guest, uint64_t size) {
    if (!size || size > 0x4000) return;   // (small results only: meters and counters)
    std::lock_guard lk(pools_mu);
    for (uint64_t pg = guest >> kPageShift; pg <= (guest + size - 1) >> kPageShift; pg++) rb_pages[(uint32_t)pg] = mirror_epoch;
}
/// (vk_draw.cpp, RX_VK_MESH_CONV=3) Whether a part's start copies over these bytes of a pool's mirror, or its first bind would,
/// with no op of the game's stream: a page the sync takes for dirty (mirror_sync's own test), a page the game reads back
/// (memory_rb_refresh). Bytes in no pool: yes. *mirror: the mirror they are in now; 0: none, the memory is read in place and
/// nothing is copied
bool memory_part_copies(uint64_t gpu, uint64_t size, uint64_t* mirror) {
    if (mirror) *mirror = 0;
    const uint64_t guest = gpu < (1ull << 40) ? gpu : host->gpu_guest(gpu);
    if (!guest || !size) return true;
    std::lock_guard lk(pools_mu);
    auto pit = imported.upper_bound(guest);
    if (pit == imported.begin()) return true;
    --pit;
    const Pool& p = pit->second;
    if (guest < p.lo || guest + size > p.hi) return true;
    if (p.mstate != Pool::MIRROR_ON || !p.mirror) return false;
    if (mirror) *mirror = (uint64_t)p.mirror;
    for (uint64_t pg = guest >> kPageShift; pg <= (guest + size - 1) >> kPageShift; pg++)
        if (page_gen(pg) > p.synced_gen || rb_pages.count((uint32_t)pg)) return true;
    return false;
}
void memory_note_gpu_write(uint64_t gpu, uint64_t size) {
    if (!size) return;
    uint64_t guest = gpu;
    if (gpu >= (1ull << 40)) {   // (as gpu_buffer_bind)
        uint64_t avail = 0;
        if (!host->gpu_ptr(gpu, &avail) || avail < size) return;
        guest = host->gpu_guest(gpu);
    }
    memory_gpu_writes_note(guest, size);   // (ub_snapshot's guard: a uniform range among them is bound in place)
    memory_u8_writes_note(guest, size);    // (and the widening of 8-bit indices', on a card without 8-bit index buffers)
    if (mem_check_on()) mem_check_gpu_only(guest, size);   // (RX_VK_MEM_CHECK: these pages' GPU words are in the mirror alone)
    std::lock_guard lk(pools_mu);
    // and RX_VK_READBACK_EARLY's writers: a bare storage pointer's guessed range or a wide binding is written in
    // place where pools have no mirror, and no page record held it, so a read let go at an earlier writer's part could come
    // back before it (zeldaootr's review of https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/303, finding 4: on the Steam
    // Deck, Kokiri Forest to the Market, Kakariko and Hyrule Field, 3 of 637 waits for the 0x3980 camera block had 4-21 bytes
    // changed after their writer's part). Only ranges a read waited for are kept (early_in_place_write)
    ec_kind = 2;
    early_in_place_write(guest, guest + size, mem_rec_value);
    ec_kind = 0;
    // (and the pools it reaches keep their mirrors: down the table until none further down can reach guest, import_reach.h)
    for (auto it = imported.upper_bound(guest + size - 1); it != imported.begin();) {
        --it;
        if (it->second.hi > guest) {
            it->second.gpu_only = true;
            if (!dev.index_uint8 && it->second.mstate == Pool::MIRROR_ON)
                it->second.u8_hide(guest, guest + size);
        }
        else if (import_reach::beyond(live_reach, it->second.lo, guest)) break;
    }
}
void memory_rb_recording_begun() {
    std::lock_guard lk(pools_mu);
    rb_joined = mirror_upload ? mirror_epoch : 0;
}
namespace {
// (longshot) memory_rb_refresh's plan: the pool each readback page is in and each pool's copies, pages next to each other
// merged. It was made again at every recording, several parts a frame, from the same pages and pools: a lookup among the
// imports for each page, a map of vectors, a sort and a merge, 0.05-0.15 ms a frame of the replay thread (Market center,
// RX 9070 XT). Now it is kept and made again only when what it was made from changed: the pages (they only come in between
// two refreshes, memory_note_readback, and only go here: rb_pages' size), one of them old enough to go (the oldest read),
// the imports (one leaving the table counts in imports_taken, one coming in changes imported's size), or a pool a page's lookup came
// to (its range, or whether it has a mirror). Every recording still records the copies, and the shadows' after them, in its
// own uploads as before. A joined recording that holds its pages (RX_VK_FOLLOW_STORES) makes a plan without copy regions,
// made with them at the next recording that copies. RX_VK_RB_REFRESH_PLAN: 0 made at every refresh, as before; 1 (unset)
// kept; check: kept as with 1, and a plan made at every refresh all the same, compared with the kept one and used, the
// mismatches logged
struct RbPlan {
    struct Seen { Pool* p; uint64_t lo, hi; bool mirrored; };   // (a pool a page's lookup came to, as it was)
    struct Run { Pool* p; int64_t pages; std::vector<VkBufferCopy> rs; };   // (a pool's copies, by Pool* as before)
    bool made = false;
    bool copies = false;            // (its runs made: not in a joined recording's plan, which holds its pages)
    uint64_t taken = 0, oldest = 0;   // (imports_taken; the oldest read among the pages)
    size_t pools = 0, pages = 0;    // (imported's size, rb_pages')
    int64_t eligible = 0;           // (the pages with a mirror to be copied into: held instead in a joined recording)
    std::vector<Seen> seen;
    std::vector<Run> runs;
};
std::atomic<int64_t> st_rb_plan_made{0}, st_rb_plan_kept{0}, st_rb_plan_checked{0}, st_rb_plan_mismatches{0}, st_rb_plan_copying{0};
int64_t st_rb_plan_ns[2], st_rb_plan_timed[2];   // (about a 16th of the refreshes that plan, timed: [0] its plan kept, [1] made; pools_mu)
int rb_plan_mode() {   // (0 off, 1 on, 2 check: read once)
    static const int m = [] {
        const char* e = getenv("RX_VK_RB_REFRESH_PLAN");
        const int v = !e || !*e ? 1 : !strcmp(e, "check") || !strcmp(e, "2") ? 2 : env_value_off(e) ? 0 : 1;
        logf("vk: RX_VK_RB_REFRESH_PLAN=%s: the readback pages' copies %s", v == 2 ? "check" : v ? "1" : "0",
             v == 2 ? "planned at every refresh and compared with the kept plan"
                    : v ? "planned again only when their pages or pools change" : "planned at every refresh");
        return v;
    }();
    return m;
}
/// The plan of the pages and the pools as they are, the pages not read for a while let go (pools_mu held). runs false: only the
/// pages counted (a joined recording's, held, with the plan not kept: as before, no copies made to be thrown away)
void rb_plan_make(RbPlan& plan, bool keep, bool runs = true) {
    std::map<Pool*, std::vector<VkBufferCopy>> by_pool;   // (each pool a page's lookup came to, once: kept, its pages' copies)
    plan.seen.clear(), plan.runs.clear();
    plan.eligible = 0, plan.oldest = mirror_epoch, plan.copies = runs;
    for (auto it = rb_pages.begin(); it != rb_pages.end();) {
        if (it->second + 600 < mirror_epoch) { it = rb_pages.erase(it); continue; }   // (not read for a while)
        plan.oldest = std::min(plan.oldest, it->second);
        const uint64_t g = (uint64_t)it->first << kPageShift;
        ++it;
        auto pit = imported.upper_bound(g);
        if (pit == imported.begin()) continue;
        --pit;
        Pool& p = pit->second;
        const bool copied = g >= p.lo && g < p.hi && p.mstate == Pool::MIRROR_ON && p.mirror;
        plan.eligible += copied;
        if (!keep && !(copied && runs)) continue;
        std::vector<VkBufferCopy>& rs = by_pool[&p];
        if (copied && runs) {
            const uint64_t a = g - p.lo, b = std::min(g + 4096, p.hi) - p.lo;
            rs.push_back({a, a, b - a});
        }
    }
    for (auto& [pp, rs] : by_pool) {
        if (keep) plan.seen.push_back({pp, pp->lo, pp->hi, pp->mstate == Pool::MIRROR_ON && pp->mirror});
        if (rs.empty()) continue;
        const int64_t pages = (int64_t)rs.size();
        // (longshot) pages next to each other as one copy (~530 a frame in Hyrule Field, a copy a page)
        std::sort(rs.begin(), rs.end(), [](const VkBufferCopy& x, const VkBufferCopy& y) { return x.srcOffset < y.srcOffset; });
        size_t k = 0;
        for (size_t i = 1; i < rs.size(); i++)
            if (rs[k].srcOffset + rs[k].size == rs[i].srcOffset) rs[k].size += rs[i].size;
            else rs[++k] = rs[i];
        rs.resize(k + 1);
        plan.runs.push_back({pp, pages, std::move(rs)});
    }
    plan.made = true;
    plan.taken = imports_taken, plan.pools = imported.size(), plan.pages = rb_pages.size();
}
/// Whether the kept plan is the one rb_plan_make would make now (pools_mu held). Its oldest read 600 submissions back: the
/// pages walked for one rb_plan_make would let go, and with none (that page read again since) the oldest read now kept as
/// the next date to look, no plan made with nothing to let go (pages read in turn every 599 submissions: a walk a refresh)
bool rb_plan_fresh(RbPlan& plan) {
    if (plan.made && plan.oldest + 600 < mirror_epoch) {
        uint64_t oldest = mirror_epoch;
        for (const auto& kv : rb_pages) oldest = std::min(oldest, kv.second);
        if (oldest + 600 >= mirror_epoch) plan.oldest = oldest;
    }
    if (!plan.made || plan.taken != imports_taken || plan.pools != imported.size() ||
        plan.pages != rb_pages.size() || plan.oldest + 600 < mirror_epoch)
        return false;
    for (const RbPlan::Seen& s : plan.seen)   // (still in the table: none left it)
        if (s.p->lo != s.lo || s.p->hi != s.hi || (s.p->mstate == Pool::MIRROR_ON && s.p->mirror) != s.mirrored) return false;
    return true;
}
/// (the copy regions where both plans have them: a joined recording's, which holds its pages, has none)
bool rb_plan_same(const RbPlan& x, const RbPlan& y) {
    if (x.eligible != y.eligible || x.pages != y.pages) return false;   // (pages: a prune missed)
    if (!x.copies || !y.copies) return true;
    if (x.runs.size() != y.runs.size()) return false;
    for (size_t i = 0; i < x.runs.size(); i++) {
        const RbPlan::Run &a = x.runs[i], &b = y.runs[i];
        if (a.p != b.p || a.pages != b.pages || a.rs.size() != b.rs.size()) return false;
        for (size_t k = 0; k < a.rs.size(); k++)
            if (a.rs[k].srcOffset != b.rs[k].srcOffset || a.rs[k].dstOffset != b.rs[k].dstOffset || a.rs[k].size != b.rs[k].size)
                return false;
    }
    return true;
}
/// RX_VK_RB_REFRESH_PLAN=check: a plan made now against the kept one, which stays as 1 keeps it (its oldest read too, found
/// again by rb_plan_fresh's walk); the plan the refresh copies by: the one made now (its counts: rb_plan_log). runs false:
/// a joined recording's, which holds its pages, made without copy regions as 1's would be
const RbPlan& rb_plan_check(const RbPlan& kept, bool fresh, bool runs) {
    if (!fresh) return kept;
    static RbPlan now;   // (its storage kept between refreshes, as =0's)
    rb_plan_make(now, false, runs);
    st_rb_plan_checked++;
    st_rb_plan_copying += !now.runs.empty();
    if (!rb_plan_same(kept, now) && st_rb_plan_mismatches++ == 0)
        logf("vk: RX_VK_RB_REFRESH_PLAN=check: the first mismatch, submission %llu: the kept plan copies %lld pages of %zu "
             "pools, a plan made now %lld pages of %zu", (unsigned long long)mirror_epoch, (long long)kept.eligible,
             kept.runs.size(), (long long)now.eligible, now.runs.size());
    return now;
}
/// RX_VK_RB_REFRESH_PLAN=check: its counts every 5 s, at every refresh asked for (one with no page left to copy too), and
/// the buffer mirrors' policy: with none (the Steam Deck's default) no plan copies a page
void rb_plan_log() {
    static int64_t logged_ms = 0;
    if (const int64_t ms = import_now_ms(); ms - logged_ms >= 5000) {
        logged_ms = ms;
        logf("vk: RX_VK_RB_REFRESH_PLAN=check: %lld kept plans checked, %lld mismatches (plans made %lld: one a refresh); %lld of "
             "the plans checked copy pages; buffer mirrors %s, %lld made and not freed",
             (long long)st_rb_plan_checked.load(), (long long)st_rb_plan_mismatches.load(), (long long)st_rb_plan_made.load(),
             (long long)st_rb_plan_copying.load(), mirror_on() ? "on" : "off", (long long)(st_mirrors - st_mirrors_freed));
    }
}
}
/// Records the refresh copies into the submission's upload command buffer; true when it recorded any
bool memory_rb_refresh(VkCommandBuffer up) {
    std::lock_guard lk(pools_mu);
    static const bool follow_stores = env_on("RX_VK_FOLLOW_STORES");
    static const int plan_mode = rb_plan_mode();
    if (plan_mode == 2) rb_plan_log();   // (before the returns below: what was counted before the last page went is logged)
    const bool joined = rb_joined && rb_joined == mirror_epoch;
    if (rb_pages.empty() || !up) return false;
    // (no pool has a mirror, as on an integrated GPU: no page has one to be copied into, and each was still looked up among the
    // pools at every recording. The pages not read for a while still go, every 64th time)
    static uint32_t unmirrored = 0;
    if (st_mirrors == st_mirrors_freed && (++unmirrored & 63)) return false;   // (made and freed: a sparse mirror may hold no byte yet)
    static RbPlan kept, each;   // (RX_VK_RB_REFRESH_PLAN: see RbPlan; each: =0's, made at every refresh in storage kept)
    RbPlan& plan = plan_mode ? kept : each;
    const bool hold = joined && follow_stores;   // (its pages held, no copies: below)
    static uint32_t planned = 0;
    // (the planning's replay time, for the 3000th's line: about a 16th of the refreshes, a Weyl step's top bits, so a frame's
    // recordings (4 a frame, the first making the plan) are each timed in turn, not one of them always)
    const bool timed = (++planned * 0x9E3779B9u) >> 28 == 0;
    const auto t0 = timed ? std::chrono::steady_clock::now() : std::chrono::steady_clock::time_point{};
    const bool fresh = plan_mode && rb_plan_fresh(kept) && (kept.copies || hold);   // (a held one's regions: at the next to copy)
    if (!fresh) rb_plan_make(plan, plan_mode != 0, !hold);
    (fresh && plan_mode == 1 ? st_rb_plan_kept : st_rb_plan_made)++;   // (=0, and check, which uses the one it makes: every refresh)
    const RbPlan& use = plan_mode == 2 ? rb_plan_check(kept, fresh, !hold) : plan;
    if (timed) {
        const int k = !(fresh && plan_mode == 1);
        st_rb_plan_ns[k] += std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - t0).count();
        st_rb_plan_timed[k]++;
    }
    if (hold) {   // (not here: see above)
        st_rb_held += use.eligible;
        return false;
    }
    if (use.runs.empty()) return false;
    up = upload_command_buffer();
    full_barrier(up);   // (after the older submissions' write-backs into guest memory and this one's other uploads)
    GprofSpan gp(up, "rbrefresh copies (readback pages guest -> mirror)");
    gp.items = 0;
    for (const auto& [pp, pages, rs] : use.runs) {
        st_rb_refresh += pages;
        // (guest memory at the GPU's time, and not noted for the readback's part wait: see note_in_place_read)
        vkCmdCopyBuffer(up, pp->buffer, pp->mirror, (uint32_t)rs.size(), rs.data());
        gp.items += (int)rs.size();
        for (const VkBufferCopy& r : rs) gp.bytes += r.size;
    }
    // (the shadow as the mirror, from the mirror: guest memory may have newer words by a second read of it. The mirror has the
    // game's writes here before the replay takes their capture, which is what tells the shadow of them: a counter the game
    // cleared and the GPU counts up to the same value again equalled the shadow's old word, and was not written back)
    bool shadowed = false;
    for (const auto& [pp, pages, rs] : use.runs) {
        if (!pp->shadow) continue;
        if (!shadowed) transfer_barrier(up);
        shadowed = true;
        shadow_sync_copy(up, pp->mirror, *pp, rs);
    }
    static std::atomic<int64_t> n{0};
    if (++n % 3000 == 1)
        logf("vk: readback pages refreshed from guest memory: %lld pages so far (%lld held: may be written ahead in their submission); "
             "their plan kept %lld times (%.2f us each), made %lld (%.2f us each; about a 16th of each timed) (RX_VK_RB_REFRESH_PLAN)",
             (long long)st_rb_refresh.load(), (long long)st_rb_held.load(), (long long)st_rb_plan_kept.load(),
             st_rb_plan_timed[0] ? st_rb_plan_ns[0] / 1e3 / st_rb_plan_timed[0] : 0.0, (long long)st_rb_plan_made.load(),
             st_rb_plan_timed[1] ? st_rb_plan_ns[1] / 1e3 / st_rb_plan_timed[1] : 0.0);
    return true;
}

// ---- (longshot) Async DLSS: the frame's tail after the gameplay upscale, read from copies (vk_internal.h) ----
// The tail runs on the GPU after the next frame's first recordings, whose uploads would change what it reads of guest memory (the
// Market: ~100 ranges and ~19 KB a frame). So its reads are copied as they are bound. A range the GPU itself writes and has not done yet
// has no bytes to copy, and one past kTailRange is not worth it: bound in place, and that tail goes in the queue's order. What the tail
// writes in guest memory is bound in place as ever
namespace {
constexpr uint64_t kTailRange = 1u << 20, kTailBytes = 4u << 20;   // (a range's most, a tail's)
bool tail_open = false, tail_clean = true;
uint64_t tail_bytes = 0;
BufferRef tail_copy(uint64_t gpu, uint64_t guest, uint64_t size) {
    if (size > kTailRange || tail_bytes + size > kTailBytes) return memory_tail_in_place(TAIL_BIG, gpu, size), BufferRef{};
    if (memory_u8_written(guest, size)) return memory_tail_in_place(TAIL_GPU_WRITTEN, gpu, size), BufferRef{};
    static thread_local std::vector<uint8_t> bytes;
    if (bytes.size() < size) bytes.resize(size);
    BufferRef r;
    if (memory_read_as_submitted(gpu, bytes.data(), size)) r = stream_copy(bytes.data(), size);
    if (!r) return memory_tail_in_place(TAIL_NO_ROOM, gpu, size), BufferRef{};
    tail_bytes += size;
    return r;
}
} // namespace
bool memory_tail_copies() { return g_dlss_async_live.load(std::memory_order_relaxed); }
bool memory_tail_open() { return tail_open; }
/// The bindings remembered from here on are the tail's own, copies, and those from before are not bound in it. By a stamp of its own:
/// the pools are where they were, so the threads' pool caches (pools_gen) stay, and after the tail so do the bindings from before it
void tail_rebind() {
    if (!tail_open) return;
    static uint64_t n = 0;
    tail_stamp.store(++n * 0xA0761D6478BD642Full, std::memory_order_relaxed);
    update_bind_stamp_fast();
}
void memory_tail_begin() {
    tail_open = true, tail_clean = true, tail_bytes = 0;
    tail_rebind();
}
bool memory_tail_end() {
    if (!tail_open) return false;
    tail_open = false;
    tail_stamp.store(0, std::memory_order_relaxed);
    update_bind_stamp_fast();
    return tail_clean;
}
void memory_tail_in_place(TailMiss why, uint64_t at, uint64_t size) {
    if (!tail_open) return;
    tail_clean = false;
    static int said[TAIL_MISS_COUNT];
    if (said[why]++ < 4)
        logf("vk: async DLSS: a frame's end reads %#llx +%#llx in place (%s): sent in order",
             (unsigned long long)at, (unsigned long long)size, why == TAIL_BIG ? "too big to copy" : why == TAIL_GPU_WRITTEN ? "written by the GPU"
             : why == TAIL_NO_ROOM ? "not copied" : why == TAIL_POOL ? "the pool itself" : "a program that follows the game's pointers");
}

BufferRef gpu_buffer(uint64_t gpu, uint64_t size, bool written) {
    uint64_t avail = 0;
    if (!host->gpu_ptr(gpu, &avail) || avail < size) return {};
    const uint64_t guest = host->gpu_guest(gpu);
    std::lock_guard lk(pools_mu);
    Pool* p = pool_of(guest, size);
    if (!p) return {};
    if (p->last_value < mem_rec_value) p->last_value = mem_rec_value;   // (in use: not given back under it, imports_give_back)
    // (longshot, import_grow.h) a store through it (a storage texel buffer) writes the pool in place: no growth beside it
    // until the GPU is past this submission, and no mirror made of it in this part (mirror_make's guard, as note_direct_write
    // notes it): one made now would copy guest memory before the store lands, and a merge carries the part to the pool it makes)
    if (written) p->direct_write_value = std::max(p->direct_write_value, mem_rec_value), p->direct_write_epoch = mirror_epoch;
    note_in_place_read();   // (the pool itself, read by the GPU where the caller's work runs)
    memory_tail_in_place(TAIL_POOL, gpu, size);
    return {p->buffer, guest - p->lo, size, p->address + (guest - p->lo)};
}

void memory_pool_created(uint64_t gpu, uint64_t size) {
    // (RX_VK_BG_IMPORT=1 only: imported eagerly, every pool the game made, most never used by the GPU, the thread's
    // page locking stalled the game's threads (3-7 fps); chunked imports at first use are the default)
    static const bool on = env_on("RX_VK_BG_IMPORT");
    if (!on || !size || gpu >= (1ull << 40) || !dev.external_memory_host) return;   // (virtual pools are not imported)
    const uint64_t lo = gpu & ~(align - 1), hi = (gpu + size + align - 1) & ~(align - 1);
    std::lock_guard lk(bg_mu);
    bg_start();
    if (bg_inflight.contains(lo)) return;
    bg_inflight.emplace(lo, hi);
    bg_queue.push_back({lo, hi});
    bg_cv.notify_one();
}

struct DeadImport {
    VkBuffer buffer; VkDeviceMemory memory; uint64_t value; uint64_t lo, bytes; std::vector<VkDeviceMemory> pieces;
#if defined(__APPLE__)
    DarwinImportView import_view;
#endif
    uint64_t hi = 0, alias_ref = 0;   // (the range's end, and Pool::alias_ref: alias_conflict until it is freed)
};
#if defined(__APPLE__)
auto& dead_imports = *new std::deque<DeadImport>;   // (never destroyed: a present's thread may still hold an import view)
#else
std::deque<DeadImport> dead_imports;
#endif

extern std::deque<std::map<uint64_t, Pool>::node_type> evicted_pools;   // (imports_give_back's, below)
int memory_guest_imported(uint64_t lo, uint64_t hi) {
    if (hi <= lo) return 0;
    std::lock_guard lk(pools_mu);
#if defined(__APPLE__)
    return darwin_guest_imported(lo, hi);
#else
    auto it = imported.lower_bound(hi);   // (pools by lo: those starting below hi, the last ones checked first)
    while (it != imported.begin()) {
        --it;
        if (it->second.hi > lo) return 1;
        if (import_reach::beyond(live_reach, it->second.lo, lo)) break;   // (none further down reaches lo: import_reach.h)
    }
    for (const auto& nh : retired_pools)
        if (nh.mapped().memory && nh.mapped().lo < hi && lo < nh.mapped().hi) return 1;
    // (longshot, 11-13) and the idle pools given back (imports_give_back) whose memory is not freed yet: waiting for the GPU, or
    // for their wait on AMD and Intel. Not counted, the game's freed pages under them were decommitted while the driver still
    // had them imported, which faulted the device (hos_mem.c FreeMemoryPages)
    for (const auto& nh : evicted_pools)
        if (nh.mapped().memory && nh.mapped().lo < hi && lo < nh.mapped().hi) return 1;
    for (const auto& pending : dead_imports)
        if (pending.lo < hi && lo < pending.lo + pending.bytes) return 1;

    // The worker imports outside pools_mu. It moves a range from inflight to ready under bg_mu;
    // bg_drain moves it from ready to the active map while holding pools_mu.
    std::lock_guard bg_lock(bg_mu);
    for (const auto& [start, end] : bg_inflight)
        if (start < hi && lo < end) return 1;
    for (const auto& [start, p] : bg_ready)
        if (start < hi && lo < p.hi) return 1;
    return 0;
#endif
}

bool mirror_make(Pool& pool, VkBuffer made, VmaAllocation made_alloc);   // (below)
/// The mirrored pools, for the submit-time capture (memory_capture_submit) (pools_mu held)
void publish_cap_ranges() {
    std::vector<std::pair<uint64_t, uint64_t>> v;
    for (const auto& [lo, pool] : imported)
        if (pool.mstate == Pool::MIRROR_ON || pool.was_mirrored) v.push_back({pool.lo, pool.hi});
    std::lock_guard lk(cap_ranges_mu);
    cap_ranges.swap(v);
    cap_ranges_ver++;
}
// (EvilOOT, 11-07) the game's own memory pool holding a GPU address (below 1 TB, where the address is the guest's), not the
// import that happens to cover it: imports are 16 MB chunks around what was bound, and since upstream 1c7c9c7 only around
// the bound range, so the pool's end was a chunk's end: the pointer tables of the task and mesh stages (whole pools) and the
// bare entries stopped there, the grass's programs read their records 12-18 MB further on as 0 and culled every blade
static bool game_pool_of(uint64_t gpu, uint64_t& lo, uint64_t& hi) {   // (pools_mu held)
    if (gpu >= (1ull << 40) || guest_pools.empty()) return false;
    const long at = GuestPool::holding(guest_pools, gpu, 1);
    if (at < 0) return false;
    lo = guest_pools[at].lo, hi = guest_pools[at].hi;
    return true;
}
/// True when gpu sits in [lo, hi) and that span was cached from the guest-pool table this generation still is.
bool guest_span_covers(uint64_t gpu, uint64_t lo, uint64_t hi, uint64_t cached_gen, uint64_t gen) {
    return cached_gen == gen && lo < hi && gpu >= lo && gpu < hi;
}
struct GuestSpan { uint64_t lo = 1, hi = 0, gen = 0; };
thread_local GuestSpan guest_span;
bool guest_span_cached(uint64_t gpu, uint64_t* lo, uint64_t* hi) {
    if (gpu >= (1ull << 40)) return false;
    const uint64_t gen = guest_pools_gen.load(std::memory_order_relaxed);
    if (!guest_span_covers(gpu, guest_span.lo, guest_span.hi, guest_span.gen, gen)) return false;
    *lo = guest_span.lo;
    *hi = guest_span.hi;
    return true;
}
void guest_span_store(uint64_t lo, uint64_t hi) {   // (pools_mu held: the generation matches the table just read)
    guest_span = {lo, hi, guest_pools_gen.load(std::memory_order_relaxed)};
}
uint64_t gpu_pool_end(uint64_t gpu) {
    uint64_t lo, hi;
    // (storage-buffer tables ask this per entry, and the entries of one table sit in one pool: the locked lookup of a
    // pool was ~8% of replay time before buffer binds cached it)
    if (guest_span_cached(gpu, &lo, &hi)) return hi;
    std::lock_guard lk(pools_mu);   // (a pool's start and end are the game pool's)
    if (game_pool_of(gpu, lo, hi)) {
        guest_span_store(lo, hi);
        return hi;
    }
    const Pool* p = pool_of(gpu, 1);
    return p ? p->hi : 0;
}
uint64_t gpu_pool_start(uint64_t gpu) {   // (EvilOOT) where it begins
    uint64_t lo, hi;
    if (guest_span_cached(gpu, &lo, &hi)) return lo;
    std::lock_guard lk(pools_mu);
    if (game_pool_of(gpu, lo, hi)) {
        guest_span_store(lo, hi);
        return lo;
    }
    const Pool* p = pool_of(gpu, 1);
    return p ? p->lo : 0;
}
/// (longshot) How much of [gpu, gpu + n) from gpu on one import can hold: up to the end of the game pool holding gpu, since
/// pool_lookup takes a range inside one pool only (and for a virtual pool's address, from 1 TB, only as far as the host maps it
/// on). in_pool false: no pool holds gpu, so no import does, up to the next pool's start. Never 0 for n > 0 (vk_replay.cpp
/// gpu_piece_bind: the replay's own writes go on a piece at a time)
uint64_t gpu_pool_piece(uint64_t gpu, uint64_t n, bool& in_pool) {
    in_pool = false;
    uint64_t guest = gpu;
    if (gpu >= (1ull << 40)) {
        uint64_t avail = 0;
        if (!host->gpu_ptr(gpu, &avail) || !avail) return n;
        n = std::min(n, avail);
        guest = host->gpu_guest(gpu);
    }
    if (!n) return 0;
    std::lock_guard lk(pools_mu);
    // (pool_lookup's pool, GuestPool::holding: a piece up to its end is held by it, so the lookup finds that same pool for it)
    if (const long at = GuestPool::holding(guest_pools, guest, 1); at >= 0) {
        in_pool = true;
        return std::min(n, guest_pools[at].hi - guest);
    }
    const auto it = std::upper_bound(guest_pools.begin(), guest_pools.end(), guest, [](uint64_t a, const GuestPool& p) { return a < p.lo; });
    return it == guest_pools.end() ? n : std::min(n, it->lo - guest);   // (no pool: up to the next one's start)
}

// (pools leaving, a mirror made, or the next submission: a remembered read binding is looked up again)
uint64_t gpu_bind_stamp() {
    return calc_bind_stamp();
}

uint32_t bind_slot(uint64_t guest, uint64_t size) {
    // (a page-aligned range's low bits are zero: fold the rest in, or every one of them lands in one slot)
    uint64_t h = guest ^ (size * 0x9E3779B97F4A7C15ull);
    h *= 0x9E3779B97F4A7C15ull;
    h ^= h >> 32;
    h ^= h >> 16;
    return (uint32_t)(h & 255u);
}

bool bind_memo_hit(uint64_t guest, uint64_t size, uint64_t stamp, uint64_t cached_guest, uint64_t cached_size,
                   uint64_t cached_stamp, int has_buffer) {
    return has_buffer && size && guest == cached_guest && size == cached_size && stamp == cached_stamp;
}

struct BindMemo {
    uint64_t guest = 0, size = 0, stamp = 0;
    BufferRef ref{};
};
thread_local BindMemo bind_memo[256];
thread_local ReadSpan* tl_span_out = nullptr;

// Populates *tl_span_out with the widest contiguous read-only span [lo, hi) sharing the same pool_base
// and VkBuffer under the current bind stamp, respecting sparse residency and mirror sync state.
inline void maybe_populate_read_span(Pool& p, uint64_t gpu, uint64_t off, uint64_t size, VkBuffer buf,
                                     bool sparse_resident = false) {
    if (!tl_span_out) return;
    static_assert(Pool::MIRROR_NONE == (uint8_t)ReadSpanMirrorState::None);
    static_assert(Pool::MIRROR_WANTED == (uint8_t)ReadSpanMirrorState::Wanted);
    static_assert(Pool::MIRROR_ON == (uint8_t)ReadSpanMirrorState::On);
    static_assert(Pool::MIRROR_REFUSED == (uint8_t)ReadSpanMirrorState::Refused);
    const ReadSpanPoolView view{
        p.lo,
        p.hi,
        &p.heat,
        p.mirror,
        p.synced_epoch,
        (ReadSpanMirrorState)p.mstate,
        p.sparse,
        sparse_block(p),
        p.has.data(),
        p.has.size(),
        p.last_bound.size(),
    };
    mkwvk::maybe_populate_read_span(tl_span_out, view, gpu, off, size, buf, sparse_resident, gpu_bind_stamp(),
                                    mirror_on(), mirror_upload, mirror_epoch);
}

// 8-entry MRU/swap TLS span cache for non-sparse, read-only, synced mirrored pools (RX_VK_DESC_SPAN_FAST).
// Checked only after bind_memo misses so exact (guest, size) repeats stay O(1) without touching span_memo.
// Every pool removal, retirement, eviction, mirror creation/free, or new submission bumps gpu_bind_stamp(),
// so stamp == cur_stamp guarantees Pool* p is alive and non-sparse MIRROR_ON with synced_epoch == mirror_epoch.
struct SpanMemo {
    uint64_t lo = 0, hi = 0;
    VkBuffer buf = VK_NULL_HANDLE;
    Pool* p = nullptr;
    uint32_t pending_heat = 0;
    uint32_t hits = 0;
};
struct SpanMemoTable {
    uint64_t stamp = 0;
    uint32_t count = 0;
    uint32_t evict_idx = 0;
    SpanMemo entries[8]{};
};
thread_local SpanMemoTable span_memo_tbl;

Pool* span_memo_live_pool(uint64_t lo, const Pool* p) {   // (pools_mu held)
    const auto it = imported.find(lo);
    return (it != imported.end() && &it->second == p) ? &it->second : nullptr;
}

void span_memo_flush(bool mu_held) {
    const uint32_t n = std::min<uint32_t>(span_memo_tbl.count, 8u);
    bool any = false;
    for (uint32_t i = 0; i < n; i++) {
        if (span_memo_tbl.entries[i].pending_heat) {
            any = true;
            break;
        }
    }
    if (!any) return;
    std::unique_lock lk(pools_mu, std::defer_lock);
    if (!mu_held) lk.lock();
    for (uint32_t i = 0; i < n; i++) {
        SpanMemo& e = span_memo_tbl.entries[i];
        if (!e.pending_heat) continue;
        if (Pool* live = span_memo_live_pool(e.lo, e.p)) {
            __atomic_fetch_add(&live->heat, e.pending_heat, __ATOMIC_RELAXED);
        }
        e.pending_heat = 0;
        e.hits = 0;
    }
}

[[gnu::always_inline]] inline void pool_note_heat(Pool* p, uint64_t size) {
    if (mirror_on()) __atomic_fetch_add(&p->heat, Pool::heat_of(size), __ATOMIC_RELAXED);
}

bool span_memo_hit(uint64_t guest, uint64_t size, uint64_t stamp, BufferRef& out) {
    if (!size || guest + size < guest) return false;
    if (span_memo_tbl.stamp != stamp) {
        span_memo_flush(false);
        span_memo_tbl.stamp = stamp;
        span_memo_tbl.count = 0;
        span_memo_tbl.evict_idx = 0;
        return false;
    }
    const uint64_t end = guest + size;
    const uint32_t n = span_memo_tbl.count;
    for (uint32_t i = 0; i < n; i++) {
        SpanMemo& e = span_memo_tbl.entries[i];
        if (guest >= e.lo && end <= e.hi) {
            if (mirror_on()) {
                const uint64_t h = Pool::heat_of(size);
                const uint64_t total_heat = (uint64_t)e.pending_heat + h;
                if (++e.hits >= 64 || total_heat > UINT32_MAX) {
                    __atomic_fetch_add(&e.p->heat, total_heat, __ATOMIC_RELAXED);
                    e.pending_heat = 0;
                    e.hits = 0;
                } else {
                    e.pending_heat = (uint32_t)total_heat;
                }
            } else {
                note_in_place_read(!mirror_upload);
            }
            out = BufferRef{e.buf, guest - e.lo, size, 0};
            if (i > 0) std::swap(span_memo_tbl.entries[i], span_memo_tbl.entries[0]);
            return true;
        }
    }
    return false;
}

void span_memo_store(Pool* p, uint64_t stamp, bool mu_held = false) {
    if (!p || p->sparse || p->lo >= p->hi) return;
    const bool mirrored = mirror_on();
    const VkBuffer buf = mirrored ? ((p->mstate == Pool::MIRROR_ON) ? p->mirror : VK_NULL_HANDLE) : p->buffer;
    if (buf == VK_NULL_HANDLE) return;
    if (span_memo_tbl.stamp != stamp) {
        span_memo_flush(mu_held);
        span_memo_tbl.stamp = stamp;
        span_memo_tbl.count = 0;
        span_memo_tbl.evict_idx = 0;
    }
    const uint32_t n = span_memo_tbl.count;
    for (uint32_t i = 0; i < n; i++) {
        if (span_memo_tbl.entries[i].p == p) {
            span_memo_tbl.entries[i].lo = p->lo;
            span_memo_tbl.entries[i].hi = p->hi;
            span_memo_tbl.entries[i].buf = buf;
            if (i > 0) std::swap(span_memo_tbl.entries[i], span_memo_tbl.entries[0]);
            return;
        }
    }
    uint32_t slot;
    if (n < 8) {
        slot = n;
        span_memo_tbl.count = n + 1;
    } else {
        // Skip slot 0 (MRU) when picking an eviction victim; pending_heat flush is safe because stamp == cur_stamp.
        slot = span_memo_tbl.evict_idx;
        if (slot == 0 || slot >= 8) slot = 7;
        span_memo_tbl.evict_idx = (slot == 1) ? 7 : (slot - 1);
        if (mirrored && span_memo_tbl.entries[slot].pending_heat) {
            __atomic_fetch_add(&span_memo_tbl.entries[slot].p->heat, span_memo_tbl.entries[slot].pending_heat,
                               __ATOMIC_RELAXED);
        }
    }
    span_memo_tbl.entries[slot] = SpanMemo{p->lo, p->hi, buf, p, 0, 0};
    if (slot > 0) std::swap(span_memo_tbl.entries[slot], span_memo_tbl.entries[0]);
}

[[gnu::always_inline]] inline void span_memo_store_if_uma(Pool* p, bool written, bool mu_held) {
    if (!written && !mirror_on() && desc_span_fast_on() && !p->sparse) span_memo_store(p, gpu_bind_stamp(), mu_held);
}

void note_direct_write(Pool& p, uint64_t off, uint64_t size) {   // (pools_mu held)
    p.direct_write_epoch = mirror_epoch;
    p.direct_write_value = std::max(p.direct_write_value, mem_rec_value);
    early_in_place_write(p.lo + off, p.lo + std::min(off + size, p.hi - p.lo), mem_rec_value);   // (RX_VK_READBACK_EARLY)
    if (size <= (1u << 20))   // (EvilBoyce: GPU results written in place; small ones: the readbacks are)
        wb_pages_note(p.lo + off, p.lo + std::min(off + size, p.hi - p.lo), mem_rec_value, 0);
    else if (!dev.index_uint8) {   // (and big ones, for take_capture's comparison: u8_big_direct)
        if (u8_big_direct.size() >= 64) {
            u8_big_direct_floor = std::max(u8_big_direct_floor, u8_big_direct.front().value);
            u8_big_direct.erase(u8_big_direct.begin());
        }
        u8_big_direct.push_back({p.lo + off, p.lo + std::min(off + size, p.hi - p.lo), mem_rec_value});
    }
}

/// (longshot, Widen8: widen8.h) A read binding of guest range [gpu, gpu + size) only where an imported pool already holds all of it and a
/// draw's binding of it would be the pool itself (no mirror in use for it), the binding gpu_buffer_bind makes: nothing is imported,
/// made, synced or waited for (widen8_before_draw: an indirect draw's extent to its buffer's end). *to_end: the pool buffer's bytes from
/// the offset to its end. Empty: none such (a virtual pool's address, a range no one import holds, a mirror)
BufferRef gpu_buffer_bind_imported(uint64_t gpu, uint64_t size, uint64_t* to_end) {
    if (to_end) *to_end = 0;
    if (!size || gpu >= (1ull << 40) || size > UINT64_MAX - gpu) return {};
    std::lock_guard lk(pools_mu);
    auto it = imported.upper_bound(gpu);   // (the imports are disjoint: only the last one starting at or below gpu can hold it)
    if (it == imported.begin()) return {};
    Pool& p = (--it)->second;
    if (!p.buffer || gpu < p.lo || gpu >= p.hi || size > p.hi - gpu) return {};
    if (mirror_on() && mirror_upload && p.mstate != Pool::MIRROR_REFUSED) return {};
    memory_tail_in_place(TAIL_POOL, gpu, size);
    alias_dirty = true;   // (as pool_of: recorded work reaches it from here on, memory_admit)
    if (p.last_value < mem_rec_value) p.last_value = mem_rec_value;
    note_in_place_read(!mirror_upload);
    if (to_end) *to_end = p.hi - gpu;
    return {p.buffer, gpu - p.lo, size, 0};
}

BufferRef gpu_buffer_bind(uint64_t gpu, uint64_t size, bool written, bool may_copy) {
    if (written) texture_gpu_wrote(gpu, size);
    // (below 1 TB a GPU address is the guest address itself, and a pool holds the whole range or nothing: the host's
    // two translations are for the virtual pools above)
    uint64_t guest = gpu;
    if (gpu >= (1ull << 40)) {
        uint64_t avail = 0;
        if (!host->gpu_ptr(gpu, &avail) || avail < size) return {};
        guest = host->gpu_guest(gpu);
    }
    // (the same read, while that stamp still stands: the buffer and the offset are the ones found before. a miss
    // runs the lookup below, including a mirror sync, and remembers what it returned. a write is not remembered)
    auto remember = [&](BufferRef ref) {
        if (!written && ref.buffer != VK_NULL_HANDLE && size)
            bind_memo[bind_slot(guest, size)] = BindMemo{guest, size, gpu_bind_stamp(), ref};
        return ref;
    };
    if (!written) {
        if (!tl_span_out && (may_copy || !tail_open)) {   // (a tail's memo holds its copies: not for a binding that may not be one)
            const uint64_t stamp = gpu_bind_stamp();
            const BindMemo& m = bind_memo[bind_slot(guest, size)];
            if (bind_memo_hit(guest, size, stamp, m.guest, m.size, m.stamp, m.ref.buffer != VK_NULL_HANDLE))
                return m.ref;
            if (desc_span_fast_on()) {
                BufferRef span_ref{};
                if (span_memo_hit(guest, size, stamp, span_ref)) {
                    bind_memo[bind_slot(guest, size)] = BindMemo{guest, size, stamp, span_ref};
                    return span_ref;
                }
            }
        }
    }
    if (tail_open && !written && size && !may_copy) memory_tail_in_place(TAIL_POOL, gpu, size);   // (in place below, in order)
    else if (tail_open && !written && size) {   // (async DLSS: the same range again in this tail, else its copy; else in place below)
        const BindMemo& m = bind_memo[bind_slot(guest, size)];
        if (bind_memo_hit(guest, size, gpu_bind_stamp(), m.guest, m.size, m.stamp, m.ref.buffer != VK_NULL_HANDLE)) return m.ref;
        if (const BufferRef r = tail_copy(gpu, guest, size)) return remember(r);
    }
    // (a read binding of a pool this thread found before and whose mirror is in use this submission or that has none,
    // without the lock (each draw binds several uniform buffers: the pool's lookup under the lock was ~8% of the replay's
    // time in a race); the rest under it, as below)
    TlPool& tl = tl_pools[(guest >> 16) & 1023];
    if (!written && tl.p && tl.gen == pools_gen.load(std::memory_order_relaxed) && guest >= tl.p->lo &&
        guest <= tl.p->hi && size <= tl.p->hi - guest) {   // (longshot: no wrap-around for a huge size, as pool_of)
        Pool* p = tl.p;
        const uint64_t off = guest - p->lo;
        if (p->last_value < mem_rec_value) p->last_value = mem_rec_value;
        pool_note_heat(p, size);   // (longshot: mirrors_by_heat)
        if (!mirror_on() || !mirror_upload || p->mstate == Pool::MIRROR_REFUSED || p->mstate == Pool::MIRROR_WANTED) {
            maybe_populate_read_span(*p, gpu, off, size, p->buffer, false);
            note_in_place_read(!mirror_upload);
            span_memo_store_if_uma(p, false, false);
            return remember({p->buffer, off, size, 0});
        }
        if (p->mstate == Pool::MIRROR_ON && p->synced_epoch == mirror_epoch &&
            sparse_has(*p, off, size)) {   // (a sparse mirror's block with no memory: under the lock, below)
            sparse_touch(*p, off, size);
            maybe_populate_read_span(*p, gpu, off, size, p->mirror, true);
            if (desc_span_fast_on() && !p->sparse) span_memo_store(p, gpu_bind_stamp());
            return remember({p->mirror, off, size, 0});
        }
    }
    std::lock_guard lk(pools_mu);
    // (its lookups' drain may make a mirror, as this binding may below: bg_drain. Cleared before the lock is let go)
    struct MayMirror {
        MayMirror() { drain_may_mirror = true; }
        ~MayMirror() { drain_may_mirror = false; }
    } may_mirror;
    {   // (longshot, smoothness: import_in_background above. Reads up to 4 MB, as submitted: async_copy_binding)
        static const bool async_import = env_on("RX_VK_ASYNC_IMPORT");
        if (async_import && !written && may_copy && size <= (4u << 20) && guest < (1ull << 40) &&
            !(last_pool && guest >= last_pool->lo && guest + size <= last_pool->hi) && import_in_background(guest, size))
            if (const BufferRef r = async_copy_binding(guest, size)) return r;
    }
    Pool* p = pool_of(guest, size);
    if (!p) return {};
    tl = {p, pools_gen.load(std::memory_order_relaxed)};
    if (p->last_value < mem_rec_value) p->last_value = mem_rec_value;
    pool_note_heat(p, size);   // (longshot: mirrors_by_heat)
    const uint64_t off = guest - p->lo;
    if (!mirror_on() || !mirror_upload || p->mstate == Pool::MIRROR_REFUSED) {
        if (written) note_direct_write(*p, off, size);
        if (mirror_on()) { auto& e = direct_by_pool[p->lo]; e.first++, e.second = mirror_upload ? (int)p->mstate : 9; direct_bytes_by_pool[p->lo] += size; }
        // (longshot) written by the GPU in guest memory itself, past the mirror (bound outside a recording's uploads): the
        // write-back diff's shadow no longer knows those pages, and reads them again at its next write-back, after this write
        if (written) shadow_forget(*p, off, std::min(size, p->hi - p->lo - off));
        if (!written) maybe_populate_read_span(*p, gpu, off, size, p->buffer, false);
        note_in_place_read(!mirror_upload);
        span_memo_store_if_uma(p, written, true);
        return remember({p->buffer, off, size, 0});
    }
    // (a pool's mirror is made at its first binding, in this part's uploads: bound in guest memory until the next
    // submission, the GPU would read it there while the game's threads write it for their next frames, and a pass that
    // drew over the moment a write landed would come out in two (shadows dark below a line for a frame). Not when this part already wrote it in guest memory:
    // the copy at the part's start would miss that)
    if (p->mstate == Pool::MIRROR_NONE && p->direct_write_epoch != mirror_epoch && mirror_make(*p)) {
        publish_cap_ranges();
        static int64_t made_now;
        if (++made_now % 200 == 1)
            logf("vk: pool %#llx (%llu MB): mirror made at its first binding (%lld so)", (unsigned long long)p->lo,
                 (unsigned long long)((p->hi - p->lo) >> 20), (long long)made_now);
    }
    if (p->mstate == Pool::MIRROR_NONE) {   // (made at the next submission's start)
        p->mstate = Pool::MIRROR_WANTED;
        mirror_wanted.push_back(p);
    }
    if (p->mstate != Pool::MIRROR_ON) {
        auto& e = direct_by_pool[p->lo];
        e.first++, e.second = (int)p->mstate;
        direct_bytes_by_pool[p->lo] += size;
        if (written) note_direct_write(*p, off, size);
        note_in_place_read();
        return remember({p->buffer, off, size, 0});
    }
    if (p->sparse && !sparse_has(*p, off, size) && sparse_gaps_outside_pools(*p, off, size)) {
        // (longshot, RX_VK_MIRROR_SPARSE) its blocks with no memory are all outside every game pool: a binding with a guessed
        // size that runs past a pool's end. Served from the mirror below, as a mirror with memory everywhere would serve it:
        // what the GPU wrote only into the mirror is read, and a write lands there, written back where a block has memory. Not
        // wanted: no game pool is there (sparse_want_live gives them memory at the submission after one comes)
        st_sparse_past++;
    } else if (p->sparse && !sparse_has(*p, off, size)) {
        // (longshot, RX_VK_MIRROR_SPARSE) blocks of its mirror with no memory where a game pool is (one there since the mirror
        // was made, or let go and back): served from guest memory for this submission, where the page table points those pages
        // too, as a pool with no mirror yet is; they get memory at the next one (sparse_grow). One that reaches blocks with
        // memory too is counted (st_sparse_mixed): GPU-only data in those is missed by it
        sparse_want(*p, off, size);
        sparse_touch(*p, off, size);
        // (counted, read or written; written: the blocks with memory it reached are copied in again from guest memory)
        if (!sparse_none(*p, off, size) && written)
            p->refill.push_back({off, std::min(size, p->hi - p->lo - off)});
        auto& e = direct_by_pool[p->lo];
        e.first++, e.second = 10;   // (state 10 in the log: a sparse mirror's block with no memory yet)
        direct_bytes_by_pool[p->lo] += size;
        if (written) note_direct_write(*p, off, size), shadow_forget(*p, off, std::min(size, p->hi - p->lo - off));
        note_in_place_read();
        st_sparse_in_place++;
        return remember({p->buffer, off, size, 0});
    }
    sparse_touch(*p, off, size);   // (its mirror's blocks are in use: all with memory, or those without past every game pool)
    if (p->synced_epoch != mirror_epoch) mirror_sync(*p);
    if (written) {
        p->gpu_written = true;   // (its mirror kept: mirrors_give_back)
        // (longshot) a binding over RX_VK_WB_MAX_KB (1024 when unset; 0 turns it off) that the CPU has not read through its
        // probation queues no write-back: the game writes tens of MB of culling lists and per-frame buffers through the GPU that
        // the CPU never reads, and copying them back is most of a submit's memory sync (in Hyrule Field 68 -> 18 MB written
        // back a frame). Learned, not a plain size cap: the CPU does read
        // some large ones (wb_learn.h)
        const uint64_t wlo = p->lo + off, whi = p->lo + std::min(off + size, p->hi - p->lo);
        static thread_local std::vector<std::pair<uint64_t, uint64_t>> keep;
        if (!wb_leave_out(wlo, whi, keep)) writebacks.push_back({p, off, whi - p->lo});
        else {
            for (const auto& [klo, khi] : keep) writebacks.push_back({p, klo - p->lo, khi - p->lo});
            if (!dev.index_uint8) p->u8_omitted(wlo, whi, keep);
            if (wb_skips_log()) wb_skip_note(wlo, whi);
        }
    }
    if (!written) maybe_populate_read_span(*p, gpu, off, size, p->mirror, true);
    if (!written && desc_span_fast_on() && !p->sparse) span_memo_store(p, gpu_bind_stamp(), true);
    return remember({p->mirror, off, size, 0});
}

BufferRef gpu_buffer_bind_with_span(uint64_t gpu, uint64_t size, ReadSpan* span_out) {
    if (span_out) *span_out = {};
    struct Reset {
        ~Reset() { tl_span_out = nullptr; }
    } reset;
    tl_span_out = span_out;
    return gpu_buffer_bind(gpu, size, false);
}

// ---- mirrors given back ----
// A mirror was never freed: the retired pools' stayed (every pool remade larger, or taken in by a larger one, kept
// its VRAM), and pools the game no longer used kept theirs until the mirrors' budget was full; the pools after that
// stayed in system memory for good (the GPU read them over PCIe). Now a retired pool's mirror goes once the GPU is done
// with the submissions that bound it; a mirror not bound for kIdleEpochs submissions goes when a wanted one does not
// fit, or after kLongIdle; and a pool refused for the budget is tried again when it is next bound.
constexpr uint64_t kIdleEpochs = 600, kLongIdle = 6000;
uint64_t st_mirror_bytes_freed = 0;
// (longshot, issue 3851) kLongIdle counts the submissions made while no pause of the game's is up (the pause menu, game
// over: the host's HOS_OPT_GAME_PAUSED). The pause menu binds none of the world's pools: at 6 submissions a present, 20 s
// of it gave back 30-57 of their mirrors, made again at their first binding inside the first frame back's recording, and
// that frame took 44-47 ms against 25 (draws 22 ms against 4.5; RTX 5080). The other give-backs (retired, for room past
// kIdleEpochs, the imports' valves) count every submission, as before; with no pause up the two clocks go together.
// RX_VK_MIRROR_PAUSE_IDLE=0: the pause counted, as before
std::atomic<bool> mirror_game_paused{false};   // (memory_game_paused, from the host's present thread)
void mirror_epoch_advance() {   // (pools_mu held: memory_begin_submission)
    static const bool pause_idle = env_on_or("RX_VK_MIRROR_PAUSE_IDLE", 1);
    mirror_epoch++;
    if (!pause_idle || !mirror_game_paused.load(std::memory_order_relaxed)) mirror_idle_epoch++;
}
// (longshot) A freed mirror's buffer is destroyed only once the GPU is past everything recorded until then. Its pool's
// last_value counts the draws and dispatches that bound it, not the shaders that reach it through the guest page table:
// a culling or fog compute pass already running would read a mirror destroyed under it (device lost in 53caac5f and
// ee7764a6, AMD after a scene change). The table goes back to guest memory at once
struct DeadMirror { VkBuffer buffer; VmaAllocation alloc; uint64_t value; };
std::deque<DeadMirror> dead_mirrors;
// A retired pool's import, given back the same way. Each import is a userptr buffer object to amdgpu, and RADV lists every
// buffer object in every submission (buffer device addresses): the kernel checks every page of every userptr object at each
// DRM_IOCTL_AMDGPU_CS. Retired pools never given back make the pages it checks grow with each pool merge: in Kokiri
// Forest ~1.3 GB of imports, 15-45 ms a submission (3-4 fps). Its
// table entries went at its retirement, and its mirror goes before (mstate), so once the GPU is past retired_value nothing
// reaches it. The node stays (pointers to it are kept elsewhere); only its buffer and memory go. RX_VK_KEEP_RETIRED=1: kept
uint64_t st_retired_imports_freed = 0, st_retired_import_bytes_freed = 0;
uint64_t dead_import_bytes = 0;   // (queued in dead_imports: still in the heap's use until the GPU is past them)
void reap_mirrors() {   // (pools_mu held)
    while (!dead_mirrors.empty() && dead_mirrors.front().value <= mem_completed) {
        if (env_on("RX_VK_LOG_ADDR")) {
            VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
            da.buffer = dead_mirrors.front().buffer;
            logf("vk: addr mirror freed at gpu %#llx (value %llu, completed %llu)", (unsigned long long)vkGetBufferDeviceAddress(dev.device, &da),
                 (unsigned long long)dead_mirrors.front().value, (unsigned long long)mem_completed);
        }
        destroy_buffer(dead_mirrors.front().buffer, dead_mirrors.front().alloc);
        dead_mirrors.pop_front();
    }
    while (!dead_imports.empty() && dead_imports.front().value <= mem_completed) {
        destroy_import(dead_imports.front());   // (one release: its buffer, then its memory; its view's backing last)
        st_retired_imports_freed++, st_retired_import_bytes_freed += dead_imports.front().bytes;
        dead_import_bytes -= std::min(dead_import_bytes, dead_imports.front().bytes);
        dead_imports.pop_front();
    }
}
bool system_heap_usage(uint64_t* used, uint64_t* budget);   // (vk_vma.cpp; said here too: the pressure probe below runs before imports_give_back's own forward of it)
#ifdef __linux__
// A replacement can need both imports and both mirrors until the inheritance copy completes.
// Near RADV's system-heap budget, make room before importing. Only completed capture spares
// can be destroyed here. The budget and spare sizes are estimates, so leave the ordinary
// import and fallback in charge when there is too little reclaimable memory.
namespace {   // (declared in the anonymous namespace above import_dma_buf, its one caller)
void radv_import_headroom(uint64_t bytes) {
    constexpr uint64_t large_import = 64ull << 20, submit_reserve = 64ull << 20;
    if (dev.driver_id != VK_DRIVER_ID_MESA_RADV || bytes < large_import) return;
    uint64_t used = 0, budget = 0, need = 0, released = 0;
    bool probed = false;
    for (;;) {
        FreeBuf victims[64];
        size_t n = 0;
        {
            std::lock_guard lk(cap_free_mu);
            if (cap_free.empty()) break;
            if (!probed) {
                probed = true;
                if (!system_heap_usage(&used, &budget)) return;
                const uint64_t keep = budget - std::min(budget, bytes + submit_reserve);
                need = used - std::min(used, keep);
                if (!need) return;
            }
            for (size_t i = cap_free.size(); i > 0 && released < need && n < std::size(victims);) {
                const FreeBuf spare = cap_free[--i];
                if (allocation_in_vram(spare.alloc)) continue;
                victims[n++] = spare;
                cap_free.erase(cap_free.begin() + i);
                cap_free_bytes -= spare.size;
                released += spare.size;
            }
        }
        if (!n) break;
        for (size_t i = 0; i < n; i++) {
            rec::RetiredCompleted retired(victims[i].ring);
            destroy_buffer(victims[i].buffer, victims[i].alloc);
        }
        if (released >= need) break;
    }
    if (need) {
        static std::atomic<unsigned> logged{0};
        if (logged.fetch_add(1, std::memory_order_relaxed) < 16)
            logf("vk: RADV system heap %llu of %llu MB before %llu MB import: released %llu MB of capture spares, requested %llu MB",
                 (unsigned long long)(used >> 20), (unsigned long long)(budget >> 20), (unsigned long long)(bytes >> 20),
                 (unsigned long long)(released >> 20), (unsigned long long)(need >> 20));
    }
}
}  // namespace
#endif

/// Whether retired imports are kept, given back at once, or given back after a wait (retired_give_back.h)
retired_give_back::Mode retired_mode() {
    // (longshot) RX_VK_KEEP_RETIRED=1 keeps them for the session and 0, off, false or no gives them back as soon as the
    // GPU is past them, on every OS and vendor. Unset or empty: off Windows at once (the amdgpu submit above), on Windows
    // NVIDIA at once too (kept, ~20 areas of play leave GBs of retired pools imported on an 8 GB card and the device is
    // lost), and on Windows AMD and Intel after a wait: given back at once there, devices are lost right after retired
    // pools go back; kept for the session, those pools only grow, multi-GB in a long session, until the system heap's
    // budget is passed and new imports fail
#ifdef _WIN32
    constexpr bool windows = true;
#else
    constexpr bool windows = false;
#endif
    static const retired_give_back::Mode m = [] {
        const int v = settings_start().keep_retired_imports;   // (RX_VK_KEEP_RETIRED: 0 Auto, 1 Off, 2 On)
        return retired_give_back::mode(v == 1 || v == 2, v == 2, windows, dev.props.vendorID == 0x10DE);
    }();
    return m;
}
// (mem_account.h) What the pools here hold, for the budget line. texture_frame logs it without pools_mu, so the counters that
// lock guards are copied here at each submission, with it held (retired_imports_give_back); the capture spares and the staging
// blocks kept are read under their own leaf locks when the line is made, every 600 presents. Counted by no pool here, and so
// in the line's "other buffers" (vk_texture.cpp account_sample: every buffer made, less the ones a pool reports): a mirror or
// a shadow given back until the GPU is past it (dead_mirrors, dead_sparse, dead_shadows), a capture's buffer while the capture
// is being taken, the page table, the stamp blocks. A capture's staging block in use is plain memory and in no figure
extern uint64_t shadow_bytes, evicted_import_bytes;   // (below)
namespace {
struct {
    std::atomic<uint64_t> imports{0}, imports_going{0}, retired_imports{0}, retired_records{0}, mirrors{0}, shadows{0}, captures{0},
        cap_table{0};
    std::atomic<bool> captures_in_vram{false};
    uint64_t spares[mem_account::kLedgers]{};   // (memory_account_sample's look; texture_frame's thread alone)
} account;
void account_publish(uint64_t live_bytes, uint64_t retired_bytes) {   // (pools_mu held)
    const auto set = [](std::atomic<uint64_t>& a, uint64_t v) { a.store(v, std::memory_order_relaxed); };
    // (an import given back is the driver's until the GPU is past it: dead_imports and evicted_pools)
    set(account.imports_going, dead_import_bytes + evicted_import_bytes);
    set(account.imports, live_bytes + dead_import_bytes + evicted_import_bytes);
    set(account.retired_imports, retired_bytes);
    set(account.retired_records, retired_pools.size() * sizeof(Pool));
    set(account.mirrors, mirror_bytes);
    set(account.shadows, shadow_bytes);
    set(account.captures, cap_bytes);
    set(account.cap_table, cap_table_chunks * kCapChunkPages * sizeof(CapEntry));
    // (the captures' buffers are all of one kind of memory: asked of the first one kept)
    static bool asked;
    if (!asked && !cap_bufs.empty()) asked = true, account.captures_in_vram = allocation_in_vram(cap_bufs.begin()->second.alloc);
}
[[maybe_unused]] const bool account_registered = [] {
    using namespace mem_account;
    static const auto get = [](const std::atomic<uint64_t>& a) { return a.load(std::memory_order_relaxed); };
    // (guest memory the driver has pinned. It counts it in a system heap, or in the device's where that is the only one)
    static const auto pinned = [] { return system_heap_exists() ? RAM : VRAM; };
    add({"imports", [](Report& r) { r.held[pinned()] = get(account.imports), r.pending[pinned()] = get(account.imports_going); }});
    add({"retired imports", [](Report& r) { r.held[pinned()] = get(account.retired_imports); }});
    add({"retired records", [](Report& r) { r.held[RAM] = get(account.retired_records); }});
    add({"mirrors", [](Report& r) { r.held[VRAM] = get(account.mirrors); }});
    add({"shadows", [](Report& r) { r.held[VRAM] = get(account.shadows); }});
    add({"captures", [](Report& r) { r.held[account.captures_in_vram ? VRAM : RAM] = get(account.captures); }});
    // (asked first when the card is near its allowance, mem_account.h's arbiter: a spare is a buffer nothing uses. Only where
    // the spares are the device's memory, an integrated GPU's one heap: on a card with a system heap they are RAM, and giving
    // them back gives the card nothing. Once as the pressure begins, down to the 32 MB Linux's memory pressure leaves them
    // (imports_give_back): a spare taken away is made again at the next large capture, ~100 ms on AMD's driver)
    add({"capture spares", [](Report& r) { for (const auto l : {VRAM, RAM}) r.held[l] = r.reuse[l] = account.spares[l]; }, 1,
         [](const Ask& a) -> uint64_t {
             if (a.ledger != VRAM || !a.entered || !account.captures_in_vram) return 0;
             return cap_free_trim(32ull << 20);
         }});
    add({"capture staging spares", [](Report& r) {
             std::lock_guard lk(stage_mu);
             r.held[RAM] = r.reuse[RAM] = stage_free_bytes;
         }});
    add({"capture table", [](Report& r) { r.held[RAM] = get(account.cap_table); }});
    return true;
}();
}  // namespace
void memory_account_sample(uint64_t known[2]) {
    using namespace mem_account;
    // (cap_buf_get holds the lock while it makes a buffer, ~100 ms of vkAllocateMemory on AMD's driver: the line does not wait
    // for that, it says what the spares held at the last look)
    if (std::unique_lock lk(cap_free_mu, std::try_to_lock); lk.owns_lock()) {
        account.spares[VRAM] = account.spares[RAM] = 0;
        for (const FreeBuf& f : cap_free) account.spares[allocation_in_vram(f.alloc) ? VRAM : RAM] += f.size;
    }
    // (the buffers the pools here report: the mirrors, sparse ones' blocks too, the shadows, the captures kept and spare)
    known[VRAM] += account.mirrors.load(std::memory_order_relaxed) + account.shadows.load(std::memory_order_relaxed) + account.spares[VRAM];
    known[RAM] += account.spares[RAM];
    known[account.captures_in_vram ? VRAM : RAM] += account.captures.load(std::memory_order_relaxed);
}
// (longshot) the last system-heap probe wanted bytes back: retired_imports_give_back's where retired imports wait, else
// imports_give_back's. It shortens the wait of imports outside every game pool (import_dead.h) and of the idle ones given
// back where they wait (pools_mu)
static bool import_heap_pressed = false;
void retired_imports_give_back() {   // (pools_mu held)
    using retired_give_back::Mode;
    const Mode mode = retired_mode();
    // (longshot) The wait (Windows AMD and Intel, retired_mode): a retired pool's import is given back once the GPU is
    // past it and it has been retired for RX_VK_RETIRE_SECS seconds (default 30), oldest first; while the system heap
    // is past RX_VK_IMPORT_HIGH percent of its budget (default 85; 0: off) the wait is RX_VK_RETIRE_MIN_SECS seconds
    // (default 2), until what brings it down to RX_VK_IMPORT_LOW percent (75) is queued. The free itself still waits
    // for the GPU (dead_imports). Elsewhere those switches are not read and nothing waits. Unlike imports_give_back's
    // valve this one is on by default on Windows AMD and Intel and on any budget, not only under 12 GB: it frees pools nothing
    // uses any more, where that one takes pools still live but idle
    // (retire_seconds, RX_VK_RETIRE_SECS: 0 Auto; retire_min_seconds, RX_VK_RETIRE_MIN_SECS: 0 Auto, else n + 1)
    static const uint64_t idle_ms = (uint64_t)(settings_start().retire_seconds > 0 ? settings_start().retire_seconds : 30) * 1000;
    static const uint64_t floor_ms =
        (uint64_t)(settings_start().retire_min_seconds > 0 ? settings_start().retire_min_seconds - 1 : 2) * 1000;
    // (import_high_pct, RX_VK_IMPORT_HIGH: 0 Auto, else the percent plus one, 1 off as in imports_give_back; import_low_pct,
    // RX_VK_IMPORT_LOW: 0 Auto)
    static const int high = std::clamp(settings_start().import_high_pct > 0 ? settings_start().import_high_pct - 1 : 85, 0, 100);
    static const int low = std::clamp(settings_start().import_low_pct > 0 ? settings_start().import_low_pct : 75, 10, 95);
    // (the driver asked every 16th submission, as imports_give_back does. What is already queued counts as given back:
    // the heap's use does not go down until the GPU is past it, and the next probe would queue for it again)
    uint64_t want = 0;
    if (mode == Mode::GRACE && high > 0) {
        static uint64_t calls = 0;
        uint64_t used = 0, budget = 0;
        if (++calls % 16 == 0 && system_heap_usage(&used, &budget))
            want = retired_give_back::want(retired_give_back::settled(used, dead_import_bytes), budget, high, low);
        if (calls % 16 == 0) import_heap_pressed = want > 0;
    }
    // (longshot) A submit the driver refused for want of memory lately (retired_give_back.h kRefusedHoldMs) presses it too,
    // whatever the probe said: every retired pool the GPU is past and retired for the short wait goes, not only the low
    // watermark's worth, since the driver gave no figure. With the watermark valve off (RX_VK_IMPORT_HIGH=0), or where
    // they go at once or are kept, nothing changes
    const bool refused = mode == Mode::GRACE && high > 0 && submit_refused_lately();
    uint64_t refused_bytes = 0;
    size_t refused_n = 0;
    const int64_t now = mode == Mode::GRACE ? import_now_ms() : 0;
    uint64_t retired_bytes = 0;
    size_t retired_alive = 0;
    // (this runs at every part of a submission. The oldest retired pools, their imports gone, are passed once: the list only
    // grows and a retired pool is never imported again)
    static size_t gone = 0;
    while (gone < retired_pools.size() && !retired_pools[gone].mapped().memory) gone++;
    for (size_t i = gone; i < retired_pools.size(); i++) {   // (in the order they were retired: the oldest first)
        Pool& p = retired_pools[i].mapped();
        if (!p.memory) continue;
        const uint64_t idle = (uint64_t)std::max<int64_t>(0, now - p.retired_ms);
        // (longshot) a pool whose mirror was refused (over 1 GB, or no room in VRAM when it was asked for) has no mirror either:
        // its import goes as a MIRROR_NONE pool's does, as imports_give_back already lets it. Left out here, every such retired
        // pool kept its import, pinned system memory the driver counts as the GPU's shared memory, for the rest of the session;
        // the more of them the fuller VRAM was when they were refused
        if ((p.mstate == Pool::MIRROR_NONE || p.mstate == Pool::MIRROR_REFUSED) && !p.inherit_pending &&
            p.retired_value <= mem_completed &&
            p.last_value <= mem_completed && retired_give_back::due(mode, idle, idle_ms, floor_ms, want > 0 || refused)) {
            DeadImport& dead = dead_imports.emplace_back();   // A failed queue allocation leaves p's ownership intact.
            dead.buffer = p.buffer, dead.memory = p.memory, dead.value = std::max(mem_rec_value, p.last_value), dead.bytes = p.hi - p.lo;
            dead.lo = p.lo, dead.hi = p.hi, dead.alias_ref = p.alias_ref;
            dead.pieces = std::move(p.pieces);
#if defined(__APPLE__)
            dead.import_view = std::move(p.import_view);
#endif
            dead_import_bytes += p.hi - p.lo;
            p.pieces.clear();
            p.buffer = VK_NULL_HANDLE, p.memory = VK_NULL_HANDLE, p.address = 0;
            pools_gen++;
            update_bind_stamp_fast();
            if (refused && !want && idle < idle_ms) refused_n++, refused_bytes += p.hi - p.lo;   // (went for it)
            want -= std::min(want, p.hi - p.lo);   // (the short wait ends once the low watermark's worth is queued)
            continue;
        }
        retired_alive++, retired_bytes += p.hi - p.lo;
    }
    if (refused_n) {
        static int logged;
        if (logged++ < 40 || logged % 64 == 0)
            logf("vk: %zu retired imports given back before their wait for a refused submit (%llu MB)", refused_n,
                 (unsigned long long)(refused_bytes >> 20));
    }
    // (the budget line's copy, every 64th part: it is read every 600 presents, and the live pools are walked for it only then,
    // not at every part)
    static uint64_t publish_parts;
    if (publish_parts++ % 64 == 0) {
        uint64_t live = 0;
        for (auto& [lo, p] : imported) live += p.hi - p.lo;
        account_publish(live, retired_bytes);
    }
    static uint64_t logged_epoch;
    if (mirror_epoch - logged_epoch >= 1200) {
        logged_epoch = mirror_epoch;
        uint64_t live_bytes = 0;   // (only this line reads it: every live pool walked for it at every part, before)
        // (longshot) and of the live ones, those no game pool overlaps any more (the pools they were made for are gone: nothing
        // binds there until a new pool does, and their memory stays pinned) and those no submission bound for 600: where the
        // imported bytes sit idle, what giving back dead or idle imports could free (map-change proposal 01, step 0). After
        // the line's text as before, so the tools that read it still match
        size_t outside_n = 0, idle_n = 0;
        uint64_t outside_bytes = 0, idle_bytes = 0;
        for (auto& [lo, p] : imported) {
            live_bytes += p.hi - p.lo;
            if (!GuestPool::overlapping(guest_pools, p.lo, p.hi)) outside_n++, outside_bytes += p.hi - p.lo;
            if (mem_rec_value - std::min(mem_rec_value, p.last_value) >= 600) idle_n++, idle_bytes += p.hi - p.lo;
        }
        logf("vk: imports: %zu live (%llu MB), %zu retired still imported (%llu MB), %llu retired given back (%llu MB); outside "
             "every game pool %zu (%llu MB); unbound 600+ submissions %zu (%llu MB)",
             imported.size(), (unsigned long long)(live_bytes >> 20), retired_alive, (unsigned long long)(retired_bytes >> 20),
             (unsigned long long)st_retired_imports_freed, (unsigned long long)(st_retired_import_bytes_freed >> 20), outside_n,
             (unsigned long long)(outside_bytes >> 20), idle_n, (unsigned long long)(idle_bytes >> 20));
    }
}
void mirror_free(Pool& p) {
    p.was_mirrored = true;
    {   // (the table back to guest memory, for a pool still in use only: a retired one's range is another pool's now, and its
        // address there sent the foliage culling into freed memory, a device lost)
        const auto live = imported.find(p.lo);
        if (live != imported.end() && &live->second == &p) guest_pages_set(p.lo, p.hi, p.address);
    }
    const uint64_t size = mirror_size(p);
    if (p.sparse) {   // (its buffer, then its blocks' memory: sparse_reap. A released block's is in dead_blocks already)
        dead_sparse.push_back({p.mirror, std::max(mem_rec_value, p.last_value), {}, sparse_tl_value.load(std::memory_order_relaxed)});
        if (sparse_spare_cap() && p.sparse_made) {   // (sparse_spare.h: kept once the GPU is past it, what is bound to it now unbound then)
            DeadSparse& d = dead_sparse.back();
            d.spare = {p.mirror, p.sparse_made, p.sparse_size, p.sparse_block_bytes, p.sparse_types, 0};
            const uint64_t b = p.sparse_block_bytes;
            sparse_mirror::runs(
                p.blocks.size(), [&](size_t i) { return p.blocks[i] || (i < p.released.size() && p.released[i]); }, true,
                [&](size_t first, size_t count) {
                    const uint64_t at = (uint64_t)first * b, end = std::min(p.sparse_size, (uint64_t)(first + count) * b);
                    if (end > at) d.unbind.push_back({at, end - at, VK_NULL_HANDLE, 0, 0});
                });
        }
        for (VmaAllocation& a : p.blocks)
            if (a) dead_sparse.back().blocks.push_back(a), a = nullptr;
        for (VmaAllocation& a : p.released)   // (given back, still bound: freed with the buffer, after it)
            if (a) dead_sparse.back().blocks.push_back(a), a = nullptr;
        for (DeadBlock& d : dead_blocks)   // (and their entries never read this Pool again: a pool with no mirror can be evicted)
            if (d.pool == &p) d.pool = nullptr;
        std::erase(sparse_wanted, &p);
        p.sparse = false, p.any_wanted = false;
        p.blocks.clear(), p.has.clear(), p.wanted.clear(), p.refill.clear(), p.block_dead_since.clear();
        p.released.clear(), p.release_gen.clear(), p.last_bound.clear();
        p.resident_bytes = 0;
        p.sparse_made = 0;
    } else {
        dead_mirrors.push_back({p.mirror, p.mirror_alloc, std::max(mem_rec_value, p.last_value)});
    }
    shadow_free(p);
    p.mirror = VK_NULL_HANDLE, p.mirror_alloc = nullptr;
    p.cached_mirror_address = 0, p.cached_mirror_buf = VK_NULL_HANDLE;
    mirror_bytes -= std::min(mirror_bytes, size);
    st_mirror_bytes_freed += size;
    st_mirrors_freed++;
    p.mstate = Pool::MIRROR_NONE;
    pools_gen++;   // (the threads' pool caches: looked up again)
    update_bind_stamp_fast();
}
void mirrors_give_back(uint64_t want_bytes) {   // (pools_mu held)
    // (the mirrors still given back, why, and what the GPU did to them: the first 200, to see which went before a picture fault)
    static int logged_frees = 0;
    const auto told = [](const Pool& p, const char* why) {
        if (logged_frees++ < 200)
            logf("vk: mirror of pool %#llx (%llu MB) given back: %s, %llu submissions since its sync (%llu on the long-idle clock)%s%s",
                 (unsigned long long)p.lo, (unsigned long long)((p.hi - p.lo) >> 20), why,
                 (unsigned long long)(mirror_epoch - p.synced_epoch), (unsigned long long)(mirror_idle_epoch - p.synced_idle),
                 p.gpu_only ? ", GPU-only data" : "", p.gpu_written ? ", GPU-written" : "");
    };
    for (auto& nh : retired_pools) {
        Pool& p = nh.mapped();
        // (EvilOOT: kept while the pool that took it in has not made its mirror, for 600 submissions at most)
        if (p.inherit_pending && mirror_epoch - p.retired_epoch > kIdleEpochs) p.inherit_pending = false, p.inherit_lost = true;
        if (p.mstate == Pool::MIRROR_ON && p.retired_value <= mem_completed && !p.inherit_pending) {
            told(p, p.inherit_lost ? "retired, not inherited in time" : "retired");
            mirror_free(p);
        }
    }
    // (longshot) not a pool the GPU wrote past what is copied back (gpu_only), nor one it wrote through a binding (gpu_written): made
    // again, its mirror came from guest memory without that, and the GPU went on from stale data. Paused 1-2 minutes in the background, the idle pools' mirrors all went,
    // and the game came back with cyan for a few seconds (RX 5500M; gone with every mirror kept). A pool refused a mirror for
    // the budget meanwhile is read in system memory, slower, not wrong
    std::vector<Pool*> idle;
    uint64_t kept_bytes = 0;
    for (auto& [lo, p] : imported)
        if (p.mstate == Pool::MIRROR_ON && mirror_epoch - p.synced_epoch > kIdleEpochs && p.last_value <= mem_completed) {
            if (p.gpu_only || p.gpu_written) kept_bytes += p.hi - p.lo;
            else idle.push_back(&p);
        }
    std::sort(idle.begin(), idle.end(), [](const Pool* a, const Pool* b) { return a->synced_epoch < b->synced_epoch; });
    for (Pool* p : idle) {
        const bool long_idle = mirror_idle_epoch - p->synced_idle > kLongIdle;   // (no pause of the game's counted, issue 3851)
        if (long_idle || mirror_bytes + want_bytes > mirror_budget()) told(*p, long_idle ? "idle" : "idle, for room"), mirror_free(*p);
    }
    static int64_t logged_at;
    if (st_mirrors_freed / 16 != logged_at) {
        logged_at = st_mirrors_freed / 16;
        logf("vk: %lld mirrors given back (%llu MB in all); %llu MB of mirrors now, %llu MB of them idle and kept for what the GPU "
             "wrote there alone", (long long)st_mirrors_freed, (unsigned long long)(st_mirror_bytes_freed >> 20),
             (unsigned long long)(mirror_bytes >> 20), (unsigned long long)(kept_bytes >> 20));
    }
}

// ---- imports given back under pressure. The driver pins every imported pool and counts it in the system heap
// the GPU reaches, whose budget is about half the PC's RAM (7.5 GB of 16, 15.4 GB of 32): imports were kept for the session,
// the heap went past its budget (7758 of 7503 MB on an RTX 3060 with 16 GB) and new imports failed with
// VK_ERROR_OUT_OF_DEVICE_MEMORY: terrain left out, load zones stuck; on 32 GB+ Linux PCs (where the budget is 12 GB or more
// and this valve was off) 200+ idle unmirrored pools piled up over a two-hour session (7.4 GB live), bloating every amdgpu
// submit's buffer list and the submit-time capture scan. Past RX_VK_IMPORT_HIGH percent (85) of the effective budget the pools
// bound least lately give their imports back down to RX_VK_IMPORT_LOW percent (75): only pools without a mirror, not bound for
// kImportIdle submissions and done on the GPU. Under a 12 GB heap budget (16 GB PCs and the Steam Deck) the effective budget is
// the heap's own, as before; at 12 GB and above it is capped at 4500 MB by default (RX_VK_IMPORT_CAP_MB=<MB> sets another cap,
// and RX_VK_IMPORT_CAP_MB=0 turns the >= 12 GB cap off; setting RX_VK_IMPORT_HIGH or RX_VK_IMPORT_LOW explicitly without
// RX_VK_IMPORT_CAP_MB uses the full heap budget instead of the 4500 MB cap). They leave the table as a retired pool does (the
// page table's entries 0, the caches emptied) and are imported again at their next binding; their memory is freed once
// everything recorded until now is done. On by default on Linux and on Windows NVIDIA; off by default on Windows AMD and Intel.
// RX_VK_IMPORT_HIGH=0: off, =85: on anywhere against the full budget. (Caveat: last_value counts bindings, not shaders
// reaching a pool through the page table; a pool only reached that way would read zeros until it is bound again. Not seen in
// play: the pools given back were long unbound.) ----
bool system_heap_usage(uint64_t* used, uint64_t* budget);   // (vk_vma.cpp)
std::deque<std::map<uint64_t, Pool>::node_type> evicted_pools;
uint64_t evicted_import_bytes = 0;
int64_t st_imports_evicted = 0;
uint64_t st_import_bytes_evicted = 0;
constexpr uint64_t kImportIdle = 600;

/// An import out of the table, to be freed once the GPU is past this recording, or (wait) after the wait retired imports have
/// where they wait (imports_give_back): its page-table entries 0 in this recording's uploads, its memory still counted as
/// imported (memory_guest_imported) until it is freed (pools_mu held)
void import_evict(std::map<uint64_t, Pool>::iterator it, bool wait) {
    Pool& p = it->second;
    guest_pages_set(p.lo, p.hi, 0);
    // (this submission's recording is being made: freed once it is done. A held submission resumed records an older value than
    // the newest, but no signal passes a held submission's value before it is recorded (finish_recording signals only as far
    // as no older submission is unfinished), so the GPU at this value has run these uploads, the page table's 0s among them)
    p.retired_value = mem_rec_value;
    if (wait) p.retired_value = ~0ull, p.retired_ms = import_now_ms();   // (AMD, Intel on Windows: after the wait, below)
    evicted_import_bytes += p.hi - p.lo;
    evicted_pools.push_back(imported_take(it));
}
/// After imports left the table: the bindings' caches and the capture's ranges forget them (pools_mu held)
void imports_table_changed() {
    pools_gen++;
    update_bind_stamp_fast();
    last_pool = nullptr;
    std::fill(std::begin(pool_cache), std::end(pool_cache), nullptr);
    if (mirror_on()) publish_cap_ranges();
}
// (longshot, import_dead.h; the map-change proposal 01's step 1) The imports no game pool covers any more, given back by the idle
// valve's own way out (import_evict) once import_dead's wait is over: an unmirrored one only (a mirrored one's range is the mirror
// trim's, mirrors_trim), the GPU past it. Where retired imports wait (Windows AMD and Intel) these wait as the valve's do; with
// RX_VK_KEEP_RETIRED=1 none goes. Before, such an import stayed until the system heap passed the valve's watermark: a tour Field
// <-> Market twice on an RTX 3070 Ti (32 GB) left 61-82 of them, 428-728 MB, and an integrated GPU's heap fills sooner. Every
// 16th submission. RX_VK_DEAD_IMPORTS=0: off
int64_t st_dead_imports = 0;
uint64_t st_dead_import_bytes = 0;
/// (longshot) When the driver last refused a submit for want of memory (memory_submit_refused), on import_now_ms's clock; 0
/// never. Set under the queue's lock (vk_replay.cpp submit_give_back and submit_or_retry), read under pools_mu by the
/// valves
std::atomic<int64_t> submit_refused_ms{0};
/// A run of refusals began (the first after kRefusedHoldMs without one), and the capture spares are not trimmed for it yet
std::atomic<bool> refused_run_began{false};
void memory_submit_refused() {
    const int64_t now = std::max<int64_t>(1, import_now_ms());
    const int64_t before = submit_refused_ms.exchange(now, std::memory_order_relaxed);
    if (!retired_give_back::refused_lately(now, before)) refused_run_began.store(true, std::memory_order_relaxed);
}
uint64_t memory_refused_spares() {   // (texture_frame's thread)
    // (once a run of refusals, as Linux's pressure trims them once an episode. Trimmed at every refusal, a run of them (a
    // fake one every 40th submit) made 9 times main's capture buffers: each trim let go the spares the captures since had
    // given back, and the next large ones were made again)
    if (!refused_run_began.exchange(false, std::memory_order_relaxed)) return 0;
    return cap_free_trim(32ull << 20);   // (as Linux's memory pressure leaves them; none made ahead during the hold)
}
/// A submit refused for want of memory in the last kRefusedHoldMs: the system heap counts as past its watermark
/// (retired_give_back.h refused_lately). Never refused, the usual case: one load, no clock read
bool submit_refused_lately() {
    const int64_t at = submit_refused_ms.load(std::memory_order_relaxed);
    return at && retired_give_back::refused_lately(import_now_ms(), at);
}
/// The memory pressure that shortens the waits of imports given back: the last system-heap probe's, a submit the driver
/// refused for want of memory lately, or the RAM hold short (pools_mu held)
bool imports_pressed() { return import_heap_pressed || submit_refused_lately() || linux_pressure_shortfall() != 0; }
void imports_dead_give_back() {   // (pools_mu held)
    static const bool on = env_on_or("RX_VK_DEAD_IMPORTS", 1);
    static uint64_t calls = 0;
    const retired_give_back::Mode mode = retired_mode();
    if (!on || mode == retired_give_back::Mode::KEEP || ++calls % 16) return;
    if (guest_pools.empty()) return;   // (no pool table from the host: nothing can be told outside it)
    const uint64_t handed = vk_values_handed();
    const bool pressed = imports_pressed();
    // (the newest recording so far, not this one's: a held submission resumed records an older value, and an import first
    // seen outside then would have its wait counted from it)
    const uint64_t rec = std::max(mem_rec_value, mem_rec_high);
    std::vector<std::map<uint64_t, Pool>::iterator> victims;
    for (auto it = imported.begin(); it != imported.end(); ++it) {
        Pool& p = it->second;
        if ((p.mstate != Pool::MIRROR_NONE && p.mstate != Pool::MIRROR_REFUSED) || GuestPool::overlapping(guest_pools, p.lo, p.hi)) {
            p.dead_value = 0;
            continue;
        }
        if (!p.dead_value) {
            p.dead_value = std::max<uint64_t>(rec, 1), p.dead_pushed = handed;
            continue;
        }
        if (import_dead::due(p.dead_value, p.dead_pushed, rec, mem_replayed, p.last_value, mem_completed, pressed)) victims.push_back(it);
    }
    if (victims.empty()) return;
    const bool wait = mode == retired_give_back::Mode::GRACE;
    uint64_t bytes = 0;
    for (auto it : victims) bytes += it->second.hi - it->second.lo, import_evict(it, wait);
    imports_table_changed();
    st_dead_imports += (int64_t)victims.size(), st_dead_import_bytes += bytes;
    static int logged;
    if (logged++ < 40 || logged % 64 == 0)
        logf("vk: %zu imports outside every game pool given back (%llu MB)%s; %lld (%llu MB) in all (RX_VK_DEAD_IMPORTS)",
             victims.size(), (unsigned long long)(bytes >> 20), pressed ? " under memory pressure" : "", (long long)st_dead_imports,
             (unsigned long long)(st_dead_import_bytes >> 20));
}
void imports_give_back() {   // (pools_mu held)
    while (!evicted_pools.empty() && evicted_pools.front().mapped().retired_value <= mem_completed) {
        Pool& p = evicted_pools.front().mapped();
        evicted_import_bytes -= std::min(evicted_import_bytes, p.hi - p.lo);
        destroy_import(p);   // (one release of the pool's import: its pieces' memory too, a pool imported as several dma-bufs)
        evicted_pools.pop_front();
    }
    // (longshot) Default by OS and vendor: on off Windows, and on Windows NVIDIA (below); off on Windows AMD and Intel (device
    // losses on Intel Arc and AMD right after imports went back, issues 17, 309 and 571): RX_VK_IMPORT_HIGH=85 turns it on
    // there. Retired imports have their own valve at the same watermarks (retired_imports_give_back), on by default on Windows
    // AMD and Intel whatever the budget: that one frees pools nothing uses any more, this one pools still live that have been idle
    // (import_high_pct, import_low_pct and import_cap_mb, once RX_VK_IMPORT_HIGH, _LOW and _CAP_MB: each 0 Auto; high and the
    // cap their value plus one; a watermark given, the cap is the full budget's unless the cap is given too)
    static const bool watermark_given = settings_start().import_high_pct > 0 || settings_start().import_low_pct > 0;
    static const int cap_mb = settings_start().import_cap_mb > 0 ? settings_start().import_cap_mb - 1 : -1;
    // (longshot, 11-13) On on Windows NVIDIA too now. Off there, the live pools only grew: 8 to 150 imports, 0.1 to 2.3 GB, over
    // four areas on an RTX card (none given back), the process's working set with them. On Windows AMD and Intel it stays off by
    // default until it has been run there. The device losses it was turned off for came, as the retired pools' did, right after
    // the memory went back on AMD's and Intel's Windows drivers; those pools are given back after a wait there (retired_mode
    // GRACE) without them, so where RX_VK_IMPORT_HIGH turns this valve on there, the pools it takes wait the same way: held, the
    // table already off them, until RX_VK_RETIRE_SECS (30) have passed since, and only then queued for the GPU (retired_value).
    // What waits or is queued is counted as given back, so the valve does not take more for the same bytes. RX_VK_IMPORT_HIGH=0:
    // off
#ifdef _WIN32
    static const int high_default = dev.props.vendorID == 0x10DE ? 85 : 0;
#else
    static const int high_default = 85;
#endif
    static const int high =
        std::clamp(settings_start().import_high_pct > 0 ? settings_start().import_high_pct - 1 : high_default, 0, 100);
    static const int low = std::clamp(settings_start().import_low_pct > 0 ? settings_start().import_low_pct : 70, 10, 95);
    // (longshot, import_dead.h) With RX_VK_KEEP_RETIRED=1 they wait too: given back at once there, the opposite of what keeping
    // asks for. Under pressure (imports_pressed: the system heap's or the RAM hold's) the wait is RX_VK_RETIRE_MIN_SECS (2 s), as
    // for retired imports: else an integrated GPU past its budget kept them pinned 30 s
    const bool grace = retired_mode() != retired_give_back::Mode::AT_ONCE;
    if (grace) {
        static const uint64_t wait_ms = (uint64_t)(settings_start().retire_seconds > 0 ? settings_start().retire_seconds : 30) * 1000;
        static const uint64_t floor_ms =
            (uint64_t)(settings_start().retire_min_seconds > 0 ? settings_start().retire_min_seconds - 1 : 2) * 1000;
        const int64_t now = import_now_ms();
        const bool pressed = imports_pressed();
        for (auto& nh : evicted_pools) {
            Pool& p = nh.mapped();
            if (p.retired_value == ~0ull && retired_give_back::due(retired_give_back::Mode::GRACE,
                                                                   (uint64_t)std::max<int64_t>(0, now - p.retired_ms), wait_ms,
                                                                   floor_ms, pressed))
                p.retired_value = mem_rec_value;   // (its wait is over)
        }
    }
    // (what the driver still counts though it is on its way back, where they wait: every evicted pool not freed yet, its wait
    // over or not. One whose wait has just ended stays in the driver's figure until the GPU is past it, and a probe in between
    // took more live pools for the same bytes)
    const uint64_t evicted_going = grace ? evicted_import_bytes : 0;
    static uint64_t calls = 0;
    if (high <= 0 || ++calls % 16) return;   // (the driver asked every 16 submissions)
    uint64_t used = 0, budget = 0;
    if (!system_heap_usage(&used, &budget)) return;
    const uint64_t cap = retired_give_back::live_budget(budget, watermark_given, cap_mb);
    static const bool logged_cfg = [&] {
        if (!cap)
            logf("vk: imports given back past %d%% of a %llu MB system heap budget: off (RX_VK_IMPORT_CAP_MB=0)", high,
                 (unsigned long long)(budget >> 20));
        else if (cap < budget)
            logf("vk: imports given back past %d%% of a %llu MB cap (%llu MB system heap budget): on", high,
                 (unsigned long long)(cap >> 20), (unsigned long long)(budget >> 20));
        else
            logf("vk: imports given back past %d%% of a %llu MB system heap budget: on", high, (unsigned long long)(budget >> 20));
        return true;
    }();
    (void)logged_cfg;
    // (with both valves on, the other ran just before, on this same submission (the two count alike): what it queued is
    // still in the driver's figure until the GPU is past it, and live pools would go for the same bytes. Only where
    // retired imports wait; elsewhere they go back at every submission and this valve reads what it always read)
    // (the pressure, where the retired valve's probe does not run: from the driver's figure before what waits is settled, so the
    // floor lets what waits go while the heap is past its watermark, with RX_VK_KEEP_RETIRED=1 too)
    if (retired_mode() != retired_give_back::Mode::GRACE) import_heap_pressed = retired_give_back::want(used, cap, high, low) > 0;
    if (retired_mode() == retired_give_back::Mode::GRACE) used = retired_give_back::settled(used, dead_import_bytes);
    used = retired_give_back::settled(used, evicted_going);   // (on their way back: given back already)
    const uint64_t want = retired_give_back::want(used, cap, high, low);
    // (and under Linux memory pressure, once per /proc/meminfo sample (vk_texture.cpp texture_frame): the shortfall less what is
    // on its way back already, and over one episode of pressure no more in all than its deepest shortfall: linux_pressure.h
    // episode_want. Said in lines of its own, not as the system heap's)
    uint64_t linux_want = 0, over_seq = 0;
    static uint64_t last_over_seq = 0, episode_deepest = 0, episode_given = 0;
    if (const uint64_t over = linux_pressure_shortfall(&over_seq)) {
        if (over_seq != last_over_seq) {
            last_over_seq = over_seq;
            cap_free_trim(32ull << 20);
            episode_deepest = std::max(episode_deepest, over);
            linux_want = linux_pressure::episode_want(linux_pressure::import_want(over, dead_import_bytes + evicted_import_bytes),
                                                      episode_deepest, episode_given);
        }
    } else {
        episode_deepest = episode_given = 0;   // (out of pressure: the next episode starts afresh)
    }
    const bool for_linux = linux_want > want;
    const uint64_t want_bytes = std::max(want, linux_want);
    if (!want_bytes) return;
    std::vector<std::map<uint64_t, Pool>::iterator> idle;
    for (auto it = imported.begin(); it != imported.end(); ++it) {
        const Pool& p = it->second;
        if ((p.mstate == Pool::MIRROR_NONE || p.mstate == Pool::MIRROR_REFUSED) && p.last_value <= mem_completed &&
            mem_rec_value > p.last_value + kImportIdle)
            idle.push_back(it);
    }
    std::sort(idle.begin(), idle.end(), [](auto a, auto b) { return a->second.last_value < b->second.last_value; });
    uint64_t freed = 0;
    int n = 0;
    for (auto it : idle) {
        if (freed >= want_bytes) break;
        freed += it->second.hi - it->second.lo;
        n++;
        import_evict(it, grace);
    }
    if (for_linux) episode_given += freed - std::min(freed, want);
    if (!n) {
        static int logged_none;
        if (logged_none++ < 8) {
            if (for_linux)
                logf("vk: memory pressure on Linux: no idle import to give back for %llu MB (%zu imported)",
                     (unsigned long long)(linux_want >> 20), imported.size());
            else
                logf("vk: system heap %llu of %llu MB: no idle import to give back (%zu imported)", (unsigned long long)(used >> 20),
                     (unsigned long long)(budget >> 20), imported.size());
        }
        return;
    }
    imports_table_changed();
    st_imports_evicted += n, st_import_bytes_evicted += freed;
    if (for_linux) {
        static int logged_linux;
        if (logged_linux++ < 8 || logged_linux % 16 == 0)
            logf("vk: memory pressure on Linux: %d idle imports given back (%llu MB of %llu MB asked; %llu MB in this episode, "
                 "deepest shortfall %llu MB); %lld (%llu MB) in all (RX_VK_AVAIL_RESERVE_MB, RX_VK_COMMIT_RESERVE_MB)",
                 n, (unsigned long long)(freed >> 20), (unsigned long long)(linux_want >> 20),
                 (unsigned long long)(episode_given >> 20), (unsigned long long)(episode_deepest >> 20),
                 (long long)st_imports_evicted, (unsigned long long)(st_import_bytes_evicted >> 20));
    } else {
        static int logged;
        if (logged++ < 40 || logged % 64 == 0)
            logf("vk: system heap %llu of %llu MB: %d idle imports given back (%llu MB); %lld (%llu MB) in all",
                 (unsigned long long)(used >> 20), (unsigned long long)(budget >> 20), n, (unsigned long long)(freed >> 20),
                 (long long)st_imports_evicted, (unsigned long long)(st_import_bytes_evicted >> 20));
    }
}

// ---- (longshot) Admission: an operation's guest buffers, planned before it binds the first (vk_internal.h memory_admit) ----
// Alias isolation keeps one memory per guest byte within a handoff epoch: an import is replaced (grown, or a cohort changed) only
// where no recorded work may still reach it, and otherwise after the replay's handoff (vk_replay.cpp replay_admit): the
// recording ended with a device-to-host barrier, submitted and waited for, as the AliasDiscriminator's growth arms that passed.
// The plan is pool_lookup's own (import_for, plan_import, import_planned); what differs is only where its merge would pass
// kMergeMax: there pool_lookup leaves the other imports overlapping, and the planner instead takes in the imports the
// operation needs and retires the rest (a cohort: different operations whose union passes the cap get one each, with a
// handoff between, never one memory over the union). No import it makes is larger for a merge (mirror_make mirrors none past
// 1 GiB). An import a plan retires is retired whole, and the page table reaches all of it until then (design 5.5): its bytes
// no plan holds are imported again with the plan, clipped at a domain's cuts (admit_rest).
extern int trims_waiting;   // (mirrors_trim's, below: retired imports whose VRAM mirror several new pools still want, trims_settle)
namespace {
bool alias_conflict(uint64_t lo, uint64_t hi, VkDeviceMemory same) {
    // (a new memory over [lo, hi) and another one recorded work may reach in this epoch: live imports once anything was recorded
    // since the handoff (alias_dirty: a binding, or a shader through the page table); retired, evicted or queued-dead ones still
    // alive when they were retired after that (alias_ref). Views on the same memory share their bytes and never conflict)
    const auto other = [&](uint64_t a, uint64_t b, VkDeviceMemory m) { return m && m != same && a < hi && lo < b; };
#if defined(__APPLE__)
    // (a memory's bytes are its whole backing, which may reach past its view: the driver's requirements made it larger, or the view
    // is one on a backing imported for another (covering_backing). Views do not bound their backings, so the live table is read
    // whole: an admission plans an import only for a range no live import holds, which is rare)
    const auto over = [&](const auto& p) {
        const auto& k = p.import_view.backing;
        return other(k ? std::min(p.lo, k->lo) : p.lo, k ? std::max(p.hi, k->hi) : p.hi, p.memory);
    };
    if (alias_dirty)
        for (const auto& [start, p] : imported)
            if (over(p)) return true;
    for (const auto* queue : {&retired_pools, &evicted_pools})
        for (const auto& nh : *queue)
            if (nh.mapped().alias_ref == alias_epoch && over(nh.mapped())) return true;
    for (const DeadImport& d : dead_imports)
        if (d.alias_ref == alias_epoch && over(d)) return true;
    return false;
#else
    if (alias_dirty)
        for (auto it = imported.lower_bound(hi); it != imported.begin();) {
            --it;
            if (other(it->second.lo, it->second.hi, it->second.memory)) return true;
            if (it->second.hi <= lo && import_reach::beyond(live_reach, it->second.lo, lo)) break;
        }
    for (const auto* queue : {&retired_pools, &evicted_pools})
        for (const auto& nh : *queue) {
            const Pool& p = nh.mapped();
            if (p.alias_ref == alias_epoch && other(p.lo, p.hi, p.memory)) return true;
        }
    for (const DeadImport& d : dead_imports)
        if (d.alias_ref == alias_epoch && other(d.lo, d.hi, d.memory)) return true;
    return false;
#endif
}

std::vector<AdmitRange> admit_ranges;   // (an operation's ranges memory_admit holds for after its handoff)

struct AdmitPlan {
    ImportPlan pl;
    uint64_t ask_lo = 0, ask_hi = 0;           // (the range it was first planned for: the logs)
    VkDeviceMemory view_of = VK_NULL_HANDLE;   // (a view on that live memory: nothing imported; the views on it it takes in retired)
#if defined(__APPLE__)
    std::shared_ptr<DarwinImportBacking> backing;
#endif
    bool segment = false;                      // (a segment of a domain: imported exactly, no chunks around it fetched ahead)
    struct Rest { uint64_t lo, hi, from; };    // (bytes of the import at `from` it retires that no plan holds: admit_rest)
    std::vector<Rest> rest;
};
enum class Planned { Ready, Conflict };

// ---- (longshot) SegMem's planning (the domains: with the admission's state, above pool_lookup) ----
std::vector<SegDomain> admit_domains;   // (the domains an admission planned, committed with its plans: admit_apply)
int64_t st_seg_domains = 0, st_seg_extra = 0, st_seg_refused = 0;
uint64_t seg_cut_gen = 0;
uint64_t seg_granularity() { return std::max<uint64_t>(align, 16384); }   // (design 2.2: max(import alignment, 16 KiB))
/// Domain [L, H)'s segments the operation needs, planned (pools_mu held): cut where span_segments::plan puts them for the
/// operation's ranges in it, the cuts of the domains it takes in kept where it can; each segment holding one of those ranges that
/// is not a live import already, as a plan that retires every live import over its bytes (one memory per byte: the handoff's
/// conflict test, alias_conflict, decides whether it waits). Those imports' bytes in segments no range needs are imported again
/// with it, clipped at the cuts (admit_rest), never as those whole segments; the domain holds each live import over it whole
/// (admit_plan's span takes them in). The domain is committed with the plans (admit_apply). False: the planner refused the
/// domain (said, never silent): its ranges are not planned, as before SegMem
bool seg_plan(uint64_t L, uint64_t H, const std::vector<AdmitRange>& ranges, std::vector<AdmitPlan>& out) {
    namespace ss = span_segments;
    std::vector<uint64_t> previous;
    uint64_t gen = 0;
    for (const SegDomain& d : seg_domains)
        if (d.lo < H && L < d.hi) previous.insert(previous.end(), d.cuts.begin(), d.cuts.end()), gen = d.cut_gen;
    std::vector<ss::Demand> demands;
    for (const AdmitRange& r : ranges) {
        const uint64_t lo = std::max(r.lo, L), hi = std::min(r.hi, H);
        if (lo < hi) demands.push_back({lo, hi, static_cast<ss::ConsumerClass>(r.cls), r.written});
    }
    const ss::Plan p = ss::plan(L, H, max_import_size, seg_granularity(), demands, previous);
    if (!p.ok()) {
        st_seg_refused++;
        static int logged;
        if (logged++ < 16 || st_seg_refused % 1000 == 0)
            logf("vk: one operation binds %#llx..%#llx (%llu MB) at once, past the device's %llu MB import, and its segments could not "
                 "be planned (span_segments status %d): not bound (%lld so far)", (unsigned long long)L, (unsigned long long)H,
                 (unsigned long long)((H - L) >> 20), (unsigned long long)(max_import_size >> 20), (int)p.status, (long long)st_seg_refused);
        return false;
    }
    // (the cuts as they were: the same generation; any change, a new one: what a consumer remembers of the layout is stale)
    std::sort(previous.begin(), previous.end());
    previous.erase(std::unique(previous.begin(), previous.end()), previous.end());
    if (p.cuts != previous) gen = ++seg_cut_gen;
    admit_domains.push_back({L, H, p.cuts, gen, (uint32_t)p.extra,
                             (uint32_t)(p.straddled[0] + p.straddled[1] + p.straddled[2] + p.straddled[3]), (uint32_t)p.moved});
    std::vector<uint64_t> bounds{L};   // (segment j: [bounds[j], bounds[j + 1]))
    bounds.insert(bounds.end(), p.cuts.begin(), p.cuts.end());
    bounds.push_back(H);
    const size_t n = bounds.size() - 1;
    const auto each_over = [&](size_t j, auto&& fn) {   // (every live import over segment j's bytes)
        for (auto it = imported.lower_bound(bounds[j + 1]); it != imported.begin();) {
            --it;
            if (it->second.hi > bounds[j]) fn(it);
            else if (import_reach::beyond(live_reach, it->second.lo, bounds[j])) break;
        }
    };
    std::vector<uint8_t> need(n), live(n);
    for (size_t j = 0; j < n; j++) {
        const uint64_t s_lo = bounds[j], s_hi = bounds[j + 1];
        bool needed = false;
        for (const ss::Demand& m : demands) needed |= m.lo < s_hi && s_lo < m.hi;
        const auto it = imported.find(s_lo);
        need[j] = needed, live[j] = it != imported.end() && it->second.hi == s_hi;
    }
    for (size_t j = 0; j < n; j++) {
        if (!need[j] || live[j]) continue;
        AdmitPlan a;
        a.pl.lo = bounds[j], a.pl.hi = bounds[j + 1];
        each_over(j, [&](auto it) { a.pl.overlapped.push_back(it->first); });   // (retired)
        a.ask_lo = bounds[j], a.ask_hi = bounds[j + 1], a.segment = true;
        out.push_back(std::move(a));
    }
    return true;
}
/// SegMem's invariants (design 2.3) as the tables show them (pools_mu held): null when they hold, else the one that does not.
/// 1. no two live imports over a domain's bytes overlap (an epoch's memories: alias_conflict keeps the retired apart);
/// 2. every byte of a domain is in exactly one segment: the cuts ascend inside it; 3. every segment is at most the cap, which is
/// at most maxBufferSize (max_import_size); 4. frozen while a parallel replay's workers run (seg_commit asserts it)
const char* seg_invariants() {
    namespace ss = span_segments;
    uint64_t prev_hi = 0;
    for (const SegDomain& d : seg_domains) {
        if (d.lo < prev_hi || d.hi <= d.lo) return "two domains overlap, or one is empty";
        prev_hi = d.hi;
        if (ss::check_cuts(d.lo, d.hi, max_import_size, seg_granularity(), d.cuts) != ss::Status::Ok)
            return "a domain's cuts are not ascending multiples of the granularity inside it, or a segment is over the cap";
        uint64_t live_hi = d.lo;   // (the live imports over the domain, ascending: each starts at or past the one before's end)
        if (auto below = imported.lower_bound(d.lo); below != imported.begin() && std::prev(below)->second.hi > d.lo)
            live_hi = std::prev(below)->second.hi;   // (one starting below the domain, reaching into it)
        for (auto it = imported.lower_bound(d.lo); it != imported.end() && it->second.lo < d.hi; ++it) {
            if (it->second.lo < live_hi) return "two live imports over a domain's bytes overlap";
            live_hi = it->second.hi;
        }
    }
    return nullptr;
}
/// The domains an admission planned made the live ones (pools_mu held): each replaces those it took in
void seg_commit() {
    for (SegDomain& d : admit_domains) {
        static int logged;
        st_seg_extra += d.extra;
        if (logged++ < 16 || ++st_seg_domains % 256 == 0)
            logf("vk: one operation binds %#llx..%#llx (%llu MB) at once, past the device's %llu MB import: %zu segments (%u beyond the "
                 "fewest), %u views across a cut, %u cuts moved", (unsigned long long)d.lo, (unsigned long long)d.hi,
                 (unsigned long long)((d.hi - d.lo) >> 20), (unsigned long long)(max_import_size >> 20), d.cuts.size() + 1, d.extra, d.cut,
                 d.moved);
        std::erase_if(seg_domains, [&](const SegDomain& o) { return o.lo < d.hi && d.lo < o.hi; });
        seg_domains.insert(std::upper_bound(seg_domains.begin(), seg_domains.end(), d.lo,
                                            [](uint64_t lo, const SegDomain& o) { return lo < o.lo; }),
                           std::move(d));
    }
    admit_domains.clear();
    seg_live_domains.store((uint32_t)seg_domains.size(), std::memory_order_relaxed);   // (gpu_span_any: the consumers' first test)
#ifndef NDEBUG   // (design 2.3, debug builds and the fixtures: segments change only at an admission)
    if (const char* broken = seg_invariants()) {
        logf("vk: SegMem invariant broken: %s", broken);
        std::abort();
    }
#endif
}

/// [lo, hi) (keep: an import at its start it remakes, or null) grown over the live imports it overlaps that hold a range of the
/// operation; every live import over the result is in overlapped, retired when it is made (pools_mu held)
ImportPlan plan_cohort(uint64_t lo, uint64_t hi, const Pool* keep, const std::vector<AdmitRange>& ranges) {
    ImportPlan pl;
    pl.lo = lo, pl.hi = std::max(hi, keep ? keep->hi : 0);
    const auto needed = [&](const Pool& o) {
        for (const AdmitRange& r : ranges)
            if (o.lo <= r.lo && r.hi <= o.hi) return true;
        return false;
    };
    for (bool grew = true; grew;) {
        grew = false;
        pl.overlapped.clear();
        for (auto it = imported.lower_bound(pl.hi); it != imported.begin();) {
            --it;
            if (it->second.hi <= pl.lo) {
                if (import_reach::beyond(live_reach, it->second.lo, pl.lo)) break;
                continue;
            }
            pl.overlapped.push_back(it->first);
            if (!needed(it->second)) continue;   // (out of this cohort: retired, not taken in)
            if (it->second.lo < pl.lo) pl.lo = it->second.lo, grew = true;
            if (it->second.hi > pl.hi) pl.hi = it->second.hi, grew = true;
        }
    }
    return pl;
}

#if defined(__APPLE__)
/// A live import whose memory already holds [lo, hi) past its own view (its backing was imported larger, for the buffer's
/// requirements): a new view on that memory needs no import and no handoff (pools_mu held)
std::shared_ptr<DarwinImportBacking> covering_backing(uint64_t lo, uint64_t hi) {
    for (auto it = imported.upper_bound(lo); it != imported.begin();) {
        --it;
        const auto& b = it->second.import_view.backing;
        if (b && b->memory && b->lo <= lo && hi <= b->hi) return b;
        if (import_reach::beyond(live_reach, it->second.lo, lo)) break;
    }
    return {};
}
std::vector<std::weak_ptr<DarwinImportBacking>> unviewable;   // (pools_mu) backings a view on failed (admit_apply): no view on them again
/// The view on live backing b for the chunks [want_lo, want_hi) (pools_mu held): clipped to b, grown over every live view on b it
/// overlaps (one view a byte; those views retired when it is made, kept until their work is done: the same memory, so nothing waits
/// for them). False: a live import of another memory over it, or a view on b failed before: no view, the range planned as pool_lookup
/// would import it
bool view_plan(uint64_t want_lo, uint64_t want_hi, const std::shared_ptr<DarwinImportBacking>& b, ImportPlan& pl) {
    std::erase_if(unviewable, [](const std::weak_ptr<DarwinImportBacking>& w) { return w.expired(); });
    for (const auto& w : unviewable)
        if (w.lock() == b) return false;
    pl.lo = std::max(want_lo, b->lo), pl.hi = std::min(want_hi, b->hi);
    for (bool grew = true; grew;) {
        grew = false;
        pl.overlapped.clear();
        for (auto it = imported.lower_bound(pl.hi); it != imported.begin();) {
            --it;
            if (it->second.hi <= pl.lo) {
                if (import_reach::beyond(live_reach, it->second.lo, pl.lo)) break;
                continue;
            }
            if (it->second.import_view.backing != b) return false;
            pl.overlapped.push_back(it->first);
            if (it->second.lo < pl.lo) pl.lo = it->second.lo, grew = true;
            if (it->second.hi > pl.hi) pl.hi = it->second.hi, grew = true;
        }
    }
    return true;
}
#endif

/// The bytes of the live imports the plans retire that no plan holds, each import's in the first plan that retires it, imported again
/// with it (pools_mu held): a cohort (plan_cohort) retires the imports it overlaps and does not need, and a domain's segment those
/// over its bytes, whose rest may lie in segments nobody needs; the page table reaches those bytes (design 5.5). A piece in a domain
/// planned here is cut at its cuts, so it lies in one segment. A view takes its views in whole
void admit_rest(std::vector<AdmitPlan>& plans) {
    std::vector<std::pair<uint64_t, uint64_t>> held;   // (the plans, disjoint)
    for (const AdmitPlan& a : plans) held.push_back({a.pl.lo, a.pl.hi});
    std::sort(held.begin(), held.end());
    std::vector<uint64_t> seen;
    const auto add = [](AdmitPlan& a, uint64_t lo, uint64_t hi, uint64_t from) {
        for (const SegDomain& d : admit_domains)
            for (const uint64_t c : d.cuts)
                if (lo < c && c < hi) a.rest.push_back({lo, c, from}), lo = c;
        a.rest.push_back({lo, hi, from});
    };
    for (AdmitPlan& a : plans) {
        if (a.view_of) continue;
        for (const uint64_t k : a.pl.overlapped) {
            const auto o = imported.find(k);
            if (o == imported.end() || std::find(seen.begin(), seen.end(), k) != seen.end()) continue;
            seen.push_back(k);
            uint64_t at = o->second.lo;
            for (const auto& [lo, hi] : held) {
                if (hi <= at) continue;
                if (lo >= o->second.hi) break;
                if (lo > at) add(a, at, lo, k);
                at = hi;
            }
            if (at < o->second.hi) add(a, at, o->second.hi, k);
        }
    }
}

/// The operation's ranges planned (pools_mu held): each no live import holds, as pool_lookup would import it (where its merge would
/// pass kMergeMax, the cohort instead); a range a live memory already holds, as a view on it; plans that overlap one another
/// made one; a plan larger than one import, over a segmented domain, or a range one live import holds across a domain's cut, that
/// domain's segments (seg_plan); then what the plans retire and none holds (admit_rest). Conflict: a plan replaces memory recorded
/// work may reach (a handoff first)
Planned admit_plan(const std::vector<AdmitRange>& ranges, std::vector<AdmitPlan>& plans) {
    plans.clear();
    const uint64_t chunk = import_chunk();
    std::vector<std::pair<uint64_t, uint64_t>> spans;   // (SegMem's, below)
    for (const AdmitRange& r : ranges) {
        bool covers = false;
        const auto imp = import_for(r.lo, r.hi, chunk, covers);
        if (covers) {
            // (held by one live import across a domain's cut, where a view across a cut is never one memory: its domain is planned
            // with it, and the import retired)
            if (seg_straddles(r.lo, r.hi)) spans.push_back({r.lo, r.hi});
            continue;
        }
        bool planned = false;
        for (const AdmitPlan& a : plans) planned |= a.pl.lo <= r.lo && r.hi <= a.pl.hi;
        if (planned) continue;
        const uint64_t want_lo = chunk ? r.lo / chunk * chunk : r.lo, want_hi = chunk ? (r.hi + chunk - 1) / chunk * chunk : r.hi;
#if defined(__APPLE__)
        if (auto b = covering_backing(r.lo, r.hi)) {
            AdmitPlan a;
            if (view_plan(want_lo, want_hi, b, a.pl)) {
                a.ask_lo = r.lo, a.ask_hi = r.hi, a.view_of = b->memory, a.backing = std::move(b);
                plans.push_back(std::move(a));
                continue;
            }
        }
#endif
        const Pool* keep = imp != imported.end() ? &imp->second : nullptr;
        AdmitPlan a;
        a.pl = plan_import(want_lo, want_hi, keep, chunk, true);
        if (a.pl.escaped) a.pl = plan_cohort(want_lo, want_hi, keep, ranges);
        a.ask_lo = r.lo, a.ask_hi = r.hi;
        plans.push_back(std::move(a));
    }
    // (one memory per byte: two plans that overlap are one, grown over the imports again)
    for (bool merged = true; merged;) {
        merged = false;
        for (size_t i = 0; i < plans.size() && !merged; i++)
            for (size_t j = i + 1; j < plans.size() && !merged; j++) {
                ImportPlan& a = plans[i].pl;
                const ImportPlan& b = plans[j].pl;
                if (b.hi <= a.lo || a.hi <= b.lo) continue;
                ImportPlan u;
                u.lo = std::min(a.lo, b.lo), u.hi = std::max(a.hi, b.hi);
                grow_over_imports(u);
                if (u.hi - u.lo > kMergeMax) u = plan_cohort(std::min(a.lo, b.lo), std::max(a.hi, b.hi), nullptr, ranges);
                a = std::move(u);
                plans[i].view_of = VK_NULL_HANDLE;
#if defined(__APPLE__)
                plans[i].backing.reset();
#endif
                plans.erase(plans.begin() + (ptrdiff_t)j);
                merged = true;
            }
    }
    // (SegMem: a plan past the cap, or over a domain, is a domain: the domains it overlaps, every plan over them and every live import
    // over them taken in (a segment retires those whole), to a fixpoint, then its segments planned in its plans' place)
    admit_domains.clear();
    for (const AdmitPlan& a : plans)
        if (a.pl.hi - a.pl.lo > max_import_size || seg_overlaps(a.pl.lo, a.pl.hi)) spans.push_back({a.pl.lo, a.pl.hi});
    if (!spans.empty()) {
        for (bool grew = true; grew;) {
            grew = false;
            for (auto& [lo, hi] : spans) {
                const auto take = [&](uint64_t a, uint64_t b) {
                    if (a < hi && lo < b && (a < lo || b > hi)) lo = std::min(lo, a), hi = std::max(hi, b), grew = true;
                };
                for (const SegDomain& d : seg_domains) take(d.lo, d.hi);
                for (const AdmitPlan& a : plans) take(a.pl.lo, a.pl.hi);
                for (auto it = imported.lower_bound(hi); it != imported.begin();) {
                    --it;
                    if (it->second.hi > lo) take(it->second.lo, it->second.hi);
                    else if (import_reach::beyond(live_reach, it->second.lo, lo)) break;
                }
            }
            std::sort(spans.begin(), spans.end());
            for (size_t i = 1; i < spans.size();)   // (spans that overlap: one)
                if (spans[i].first < spans[i - 1].second) {
                    spans[i - 1].second = std::max(spans[i - 1].second, spans[i].second);
                    spans.erase(spans.begin() + (ptrdiff_t)i);
                    grew = true;
                } else {
                    i++;
                }
        }
        std::erase_if(plans, [&](const AdmitPlan& a) {
            for (const auto& [lo, hi] : spans)
                if (a.pl.lo < hi && lo < a.pl.hi) return true;
            return false;
        });
        for (const auto& [lo, hi] : spans) seg_plan(lo, hi, ranges, plans);
    }
    admit_rest(plans);
    for (const AdmitPlan& a : plans) {
        if (alias_conflict(a.pl.lo, a.pl.hi, a.view_of)) return Planned::Conflict;
        for (const AdmitPlan::Rest& r : a.rest)
            if (alias_conflict(r.lo, r.hi)) return Planned::Conflict;
    }
    return Planned::Ready;
}

/// The plans made (pools_mu held): views on live memory, and imports as pool_lookup makes them (import_planned: what they take in
/// retired, kept until its submissions are done), each with the bytes it retires that no plan holds (made first: one that fails
/// leaves everything as it was, as mirrors_trim's parts). What is made is the asking operation's (last_value): no give-back takes it
/// first. A plan not made keeps the imports it would retire, and no later plan retires them either (the page table keeps them). A
/// retired import with a mirror whose bytes go to several new pools (its leftovers, or more than one plan) is marked as a trim's is:
/// each of them takes its share of what the GPU wrote into that mirror (mirror_make), and trims_settle lets it go
void admit_apply(const std::vector<AdmitPlan>& plans) {
    admitting = true;
    const uint64_t chunk = import_chunk();
    std::vector<std::pair<uint64_t, VkDeviceMemory>> kept;   // (the live imports at those keys a plan not made would retire)
    const auto keeps = [&](const AdmitPlan& a, bool add) {
        bool any = false;
        for (const uint64_t k : a.pl.overlapped) {
            const auto o = imported.find(k);
            if (o == imported.end()) continue;
            for (const auto& [key, memory] : kept) any |= key == k && memory == o->second.memory;
            if (add) kept.push_back({k, o->second.memory});
        }
        return any;
    };
    std::map<uint64_t, int> successors;   // (the new pools each import a plan retires gives its bytes to: plans over it, and leftovers)
    for (const AdmitPlan& a : plans) {
        if (a.view_of) continue;
        for (const uint64_t k : a.pl.overlapped) successors[k]++;
        for (const AdmitPlan::Rest& r : a.rest) successors[r.from]++;
    }
    for (const AdmitPlan& a : plans) {
#if defined(__APPLE__)
        if (a.backing) {
            Pool v;
            if (!darwin_import_view(a.pl.lo, a.pl.hi, v, a.backing)) {
                // (not made: nothing retired; its range is imported on its own, as pool_lookup would (the binding, or the guard's debt
                // and the next admission's handoff), never as a view on that backing again)
                unviewable.push_back(a.backing);
                static int logged;
                if (logged++ < 16)
                    logf("vk: a view %#llx..%#llx on live imported memory could not be made (VkResult %d): imported on its own",
                         (unsigned long long)a.pl.lo, (unsigned long long)a.pl.hi, (int)import_result);
                continue;
            }
            for (const uint64_t k : a.pl.overlapped) {   // (the views on the same memory it takes in)
                const auto o = imported.find(k);
                if (o == imported.end() || o->second.import_view.backing != a.backing) continue;
                v.gpu_only |= o->second.gpu_only, v.gpu_written |= o->second.gpu_written;
                retire_pool(o);
            }
            const VkBuffer made = v.buffer;
            const auto it = imported_add(std::move(v));
            if (it->second.buffer != made) {   // (every view over its bytes was retired above: never so)
                logf("vk: a view %#llx..%#llx on live imported memory found another import at its start: not added",
                     (unsigned long long)a.pl.lo, (unsigned long long)a.pl.hi);
                continue;
            }
            guest_pages_set(it->second.lo, it->second.hi, it->second.address);
            it->second.last_value = mem_rec_value;
            admit_st.reused++;
            continue;
        }
#endif
        admit_st.planned++;
        if (keeps(a, false)) {
            keeps(a, true);
            continue;
        }
        std::vector<std::pair<uint64_t, VkDeviceMemory>> shared;   // (what it retires that several new pools take bytes of)
        for (const uint64_t k : a.pl.overlapped)
            if (const auto o = imported.find(k); o != imported.end() && successors[k] > 1) shared.push_back({o->second.lo, o->second.memory});
        std::vector<Pool> rest;
        for (const AdmitPlan::Rest& r : a.rest) {
            Pool np;
            if (!import_pool(r.lo, r.hi, np)) break;
            const auto o = imported.find(r.from);   // (still live: this plan retires it; its marks come with its bytes)
            if (o != imported.end())
                np.gpu_only = o->second.gpu_only, np.gpu_written = o->second.gpu_written, np.trims = o->second.trims,
                np.trim_epoch = o->second.trim_epoch, np.last_value = o->second.last_value;
            if (o != imported.end() && o->second.mstate == Pool::MIRROR_ON) np.mstate = Pool::MIRROR_WANTED;   // (as a trim's parts)
            rest.push_back(std::move(np));
        }
        const auto it = rest.size() == a.rest.size() ? import_planned(a.ask_lo, a.ask_hi, a.pl, a.segment ? 0 : chunk, [&] { return a.pl; })
                                                     : imported.end();
        if (it == imported.end()) {
            if (rest.size() != a.rest.size() && failures++ < 16)
                logf("vk: pool %#llx+%#llx: the bytes it would retire past it not imported again: not made", (unsigned long long)a.ask_lo,
                     (unsigned long long)(a.ask_hi - a.ask_lo));
            for (Pool& m : rest) destroy_import(m);
            keeps(a, true);
            continue;
        }
        it->second.last_value = std::max(it->second.last_value, mem_rec_value);
        for (const auto& [lo, memory] : shared)   // (found again among the retired, as mirrors_trim marks its own)
            for (auto r = retired_pools.rbegin(); r != retired_pools.rend(); ++r) {
                Pool& old = r->mapped();
                if (old.lo != lo || old.memory != memory) continue;
                if (old.inherit_pending && !old.trimmed) old.trimmed = true, trims_waiting++;
                break;
            }
        for (Pool& m : rest) {
            const auto r = imported_add(std::move(m));
            guest_pages_set(r->second.lo, r->second.hi, r->second.address);
            if (r->second.mstate == Pool::MIRROR_WANTED) mirror_wanted.push_back(&r->second);
        }
    }
    seg_commit();
    admitting = false;
}

/// The operation's demands as guest ranges, each inside one game pool as pool_lookup asks (and the guard's debts) (pools_mu held)
void admit_ranges_of(const BufferDemand* d, size_t n, std::vector<AdmitRange>& out) {
    out.clear();
    const uint64_t chunk = import_chunk();
    for (size_t i = 0; i < n; i++) {
        const uint64_t size = d[i].size;
        uint64_t guest = d[i].gpu;
        if (!size) continue;
        if (guest >= (1ull << 40)) {   // (as gpu_buffer_bind)
            uint64_t avail = 0;
            if (!host->gpu_ptr(guest, &avail) || avail < size) continue;
            guest = host->gpu_guest(guest);
        }
        if (size > UINT64_MAX - guest) continue;
        auto g = std::upper_bound(guest_pools.begin(), guest_pools.end(), guest, [](uint64_t a, const GuestPool& p) { return a < p.lo; });
        if (g == guest_pools.begin()) continue;
        --g;
        if (guest < g->lo || guest >= g->hi || size > g->hi - guest) continue;   // (in no game pool: pool_lookup binds nothing either)
        const uint64_t lo = chunk ? guest : g->lo, hi = chunk ? guest + size : g->hi;
        if (chunk && hi > UINT64_MAX - (chunk - 1)) continue;
        out.push_back({lo, hi, d[i].written, d[i].cls});
    }
    for (const AdmitRange& r : admit_debt) out.push_back(r);
}

} // namespace

#if LS_MAC_PATHS   // (elsewhere vk_internal.h's constant false)
bool memory_admission_on() { return alias_isolation; }
#endif

Admit memory_admit(const BufferDemand* d, size_t n) {
    if (!alias_isolation) return Admit::Ready;
    std::lock_guard lk(pools_mu);
    admit_st.ops++;
    if (!guest_pools.empty()) {
        bg_drain();
        admit_ranges_of(d, n, admit_ranges);
        std::vector<AdmitPlan> plans;
        if (admit_plan(admit_ranges, plans) == Planned::Conflict) {   // (admit_ranges kept for memory_admit_after_handoff)
            admit_st.handoffs++;
            return Admit::Handoff;
        }
        admit_apply(plans);
        if (!admit_debt.empty()) admit_st.debts_settled += (int64_t)admit_debt.size(), admit_debt.clear();
    }
    admit_ranges.clear();
    alias_dirty = true;   // (the operation records next)
    return Admit::Ready;
}

void memory_admit_after_handoff() {
    if (!alias_isolation) return;
    std::lock_guard lk(pools_mu);
    alias_epoch++;          // (every submission before the handoff is done: what they reached is reached by nothing now)
    alias_dirty = false;
    std::vector<AdmitPlan> plans;
    admit_plan(admit_ranges, plans);
    admit_apply(plans);
    if (!admit_debt.empty()) admit_st.debts_settled += (int64_t)admit_debt.size(), admit_debt.clear();
    admit_ranges.clear();
    alias_dirty = true;
}

void memory_admission_stats(AdmissionStats* out) {
    std::lock_guard lk(pools_mu);
    *out = admit_st;
}

// ---- (longshot) SegMem's consumer interface (vk_internal.h SpanRef): a view across a segment's cut, bound piece by piece ----
SpanUnusedPieceFn span_unused_piece = nullptr;   // (SegBind's {null_storage, 0, 1}, once it lands: vk_internal.h)

#if LS_MAC_PATHS   // (elsewhere vk_internal.h's constant false)
bool gpu_span_any() { return seg_live_domains.load(std::memory_order_relaxed) != 0; }
#endif

bool gpu_span_layout(uint64_t gpu, uint64_t size, SpanLayout* out) {
    if (!size || gpu >= (1ull << 40) || size > UINT64_MAX - gpu) return false;   // (a guest address: gpu_span_bind translates)
    std::lock_guard lk(pools_mu);
    const SegDomain* d = seg_domain_of(gpu, gpu + size);
    if (!d) return false;
    out->lo = d->lo, out->hi = d->hi, out->cut_gen = d->cut_gen, out->cuts = d->cuts;
    out->bind_stamp = gpu_bind_stamp();   // (with the cuts, under the lock: the pair a remembered piece buffer is keyed on)
    return true;
}

uint32_t gpu_span_pieces(uint64_t gpu, uint64_t size) {
    SpanLayout l;
    if (!gpu_span_layout(gpu, size, &l)) return 1;
    const auto first = std::upper_bound(l.cuts.begin(), l.cuts.end(), gpu);
    const auto last = std::lower_bound(first, l.cuts.end(), gpu + size);   // (cuts strictly inside (gpu, gpu + size))
    return 1 + (uint32_t)(last - first);
}

namespace {
/// [lo, hi) of a domain with layout l spans one of its cuts (gpu_span_pieces > 1, from the layout already read)
bool span_across(const SpanLayout& l, uint64_t lo, uint64_t hi) {
    const auto c = std::upper_bound(l.cuts.begin(), l.cuts.end(), lo);
    return c != l.cuts.end() && *c < hi;
}
/// The device address a binding gpu_buffer_bind gave starts at (pools_mu held). b holds guest bytes from `guest` at b.offset in
/// the buffer of the pool starting at guest - b.offset: its import, or its mirror, which is laid out as the pool. So the address is
/// that import's (Pool::address) or that mirror's, plus the offset. 0 off bufferDeviceAddress, and for a buffer that is neither: a
/// copy in the recording's stream (RX_VK_ASYNC_IMPORT=1), which a piece of an admitted span never is (import_in_background
/// refuses a range a live import covers)
VkDeviceAddress binding_address(uint64_t guest, const BufferRef& b) {
    if (!dev.vk12.bufferDeviceAddress || !b || b.offset > guest) return 0;
    const auto it = imported.find(guest - b.offset);
    if (it == imported.end()) return 0;
    const Pool& p = it->second;
    if (b.buffer == p.buffer) return p.address ? p.address + b.offset : 0;
    if (b.buffer != p.mirror) return 0;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = p.mirror;   // (made with kUsage: SHADER_DEVICE_ADDRESS, as the page table points at it, mirror_make)
    const VkDeviceAddress a = vkGetBufferDeviceAddress(dev.device, &da);
    return a ? a + b.offset : 0;
}
} // namespace

SpanRef gpu_span_bind(uint64_t gpu, uint64_t size, bool written) {
    SpanRef r;
    r.guest = gpu, r.size = size;
    if (!size || size > UINT64_MAX - gpu) return r;
    uint64_t guest = gpu;
    if (gpu >= (1ull << 40)) {   // (as gpu_buffer_bind: a virtual pool's address, the whole range in one pool of the host's)
        uint64_t avail = 0;
        if (!host->gpu_ptr(gpu, &avail) || avail < size) return r;
        guest = host->gpu_guest(gpu);
    }
    SpanLayout l;
    if (!gpu_span_layout(guest, size, &l) || !span_across(l, guest, guest + size)) {   // (one memory: the ordinary binding, one piece)
        const BufferRef b = gpu_buffer_bind(gpu, size, written);
        if (b) r.push({b.buffer, b.offset, size, 0, guest});
    } else {
        // (a piece a segment: each bound as any binding of that segment's Pool is, its mirror sync, write-back and written marks
        // included; all of them or none: a consumer never gets part of a view)
        bool all = true;
        span_segments::pieces(l.lo, l.hi, l.cuts, guest, guest + size, [&](const span_segments::Piece& p) {
            const BufferRef b = all ? gpu_buffer_bind(p.lo, p.hi - p.lo, written) : BufferRef{};
            if (!b) all = false;
            else r.push({b.buffer, b.offset, p.hi - p.lo, 0, p.lo});
        });
        if (!all) r.clear();
    }
    // (each piece's device address, from the pool its binding is of: gpu_buffer_bind returns none, its consumers bind by buffer)
    if (r && dev.vk12.bufferDeviceAddress) {
        std::lock_guard lk(pools_mu);
        for (uint32_t i = 0; i < r.count; i++) {
            SpanPiece& q = i < SpanRef::kInline ? r.inline_piece[i] : r.more[i - SpanRef::kInline];
            q.address = binding_address(q.guest, {q.buffer, q.offset, q.size, 0});
        }
    }
    return r;
}

SpanRef gpu_span(uint64_t gpu, uint64_t size) {
    SpanRef r;
    r.guest = gpu, r.size = size;
    if (!size || size > UINT64_MAX - gpu) return r;
    uint64_t guest = gpu;
    if (gpu >= (1ull << 40)) {   // (as gpu_buffer: a virtual pool's address, the whole range in one pool of the host's)
        uint64_t avail = 0;
        if (!host->gpu_ptr(gpu, &avail) || avail < size) return r;
        guest = host->gpu_guest(gpu);
    }
    const bool bda = dev.vk12.bufferDeviceAddress;   // (an address only where device addresses are in use: SpanPiece's contract)
    SpanLayout l;
    if (!gpu_span_layout(guest, size, &l) || !span_across(l, guest, guest + size)) {   // (one memory: gpu_buffer's own result)
        const BufferRef b = gpu_buffer(gpu, size);
        if (b) r.push({b.buffer, b.offset, size, bda ? b.address : 0, guest});
        return r;
    }
    // (a piece a segment, as gpu_buffer gives it: the segment's import at its offset with its device address, nothing marked,
    // synced or written back; all of them or none)
    bool all = true;
    span_segments::pieces(l.lo, l.hi, l.cuts, guest, guest + size, [&](const span_segments::Piece& p) {
        const BufferRef b = all ? gpu_buffer(p.lo, p.hi - p.lo) : BufferRef{};
        if (!b) all = false;
        else r.push({b.buffer, b.offset, p.hi - p.lo, bda ? b.address : 0, p.lo});
    });
    if (!all) r.clear();
    return r;
}

#if defined(__APPLE__)
namespace {
// pools_mu is held. The host pin already protects an in-progress import before its view can be published here;
// this informational query is never the discard/remap authority. All completed view owners use their FULL backing.
int darwin_guest_imported(uint64_t lo, uint64_t hi) {
    if (hi <= lo) return 0;
    const auto overlaps = [&](const DarwinImportView& view) {
        const auto& b = view.backing;
        return b && b->memory && darwin_import::overlaps({lo, hi}, {b->lo, b->hi});
    };
    for (const auto& [start, p] : imported) if (overlaps(p.import_view)) return 1;
    for (const auto& node : retired_pools) if (overlaps(node.mapped().import_view)) return 1;
    for (const auto& node : evicted_pools) if (overlaps(node.mapped().import_view)) return 1;
    for (const auto& p : dead_imports) if (overlaps(p.import_view)) return 1;
    std::lock_guard lk(bg_mu);
    for (const auto& [start, p] : bg_ready) if (overlaps(p.import_view)) return 1;
    return 0;
}
} // namespace
#endif

// ---- (longshot) an import trimmed back to the game's live pools (mirror_trim.h) ----
// Every 64 submissions, while VRAM is short: the mirrored import that has been mostly outside every game pool the longest
// (mirror_trim::wait) is retired, and each of its live parts imported again on its own, with a mirror wanted at once: made in
// this same submission's uploads (memory_begin_submission, right after), each takes what the GPU wrote from the old mirror
// (mirror_make's inherit, as for a pool made again larger), and the page table points at the new mirrors before anything is
// recorded. One import a call: each new part is an import in the driver, on the replay thread. Nothing is done unless the new
// mirrors fit the budget beside the old one and the mirrors already wanted, which come first. The old one goes once every part
// has its own mirror and the GPU is done with it (trims_settle).
int64_t st_trims = 0;
uint64_t st_trim_bytes = 0;
int trims_waiting = 0;   // (retired by a trim, their mirror still wanted by a part without its own: trims_settle)
bool mirrors_trim() {   // (pools_mu held; true when one was trimmed: its parts are in mirror_wanted)
    const uint64_t chunk = import_chunk();
    // (alias isolation: the parts are new memories over the old import's bytes, which recorded work may reach; and the mirrors it
    // serves are a discrete GPU's, which macOS's has not)
    if (!chunk || mirror_epoch % 64 || alias_isolation) return false;
    uint64_t used = 0, allowed = 0;
    const bool pressed = vram_usage(&used, &allowed) && mirror_trim::pressed(used, allowed);
    Pool* pick = nullptr;
    std::vector<mirror_trim::Range> parts, pick_parts;
    for (auto& [lo, p] : imported) {
        const unsigned trims = mirror_trim::counted(p.trims, mirror_epoch - p.trim_epoch);
        if (!pressed || p.mstate != Pool::MIRROR_ON || !mirror_trim::wait(trims)) {
            p.dead_since = 0;
            continue;
        }
        parts = mirror_trim::live(p.lo, p.hi, chunk, mirror_trim::kJoin, guest_pools);
        if (!mirror_trim::worth(p.hi - p.lo, parts)) {
            p.dead_since = 0;
            continue;
        }
        if (!p.dead_since) p.dead_since = mirror_epoch;
        if (mirror_epoch - p.dead_since < mirror_trim::wait(trims)) continue;
        if (!pick || p.dead_since < pick->dead_since) pick = &p, pick_parts = parts;
    }
    if (!pick) return false;
    const uint64_t kept = mirror_trim::bytes(pick_parts), size = pick->hi - pick->lo;
    // (no room for both yet, beside the mirrors already wanted, which mirror_make takes first: looked at again in 64 submissions.
    // Nor while RX_VK_MIRROR_TIGHT's rule refuses every mirror: the parts would get none)
    uint64_t wanted = 0;
    for (const Pool* w : mirror_wanted) wanted += w->hi - w->lo;
    static const bool tight_rule = env_on("RX_VK_MIRROR_TIGHT") || dev.policy.mirror_small;   // (device_policy.h)
    if (mirror_bytes + wanted + kept > mirror_budget() || (tight_rule && used > allowed / 100 * 90)) return false;
    std::vector<Pool> made;
    for (const mirror_trim::Range& r : pick_parts) {   // (all of them first: one that fails leaves everything as it was)
        Pool np;
        if (!import_pool(r.lo, r.hi, np)) {
            for (Pool& m : made) destroy_import(m);
            pick->dead_since = mirror_epoch;   // (not again for a while)
            return false;
        }
        made.push_back(std::move(np));
    }
    const uint64_t olo = pick->lo, ohi = pick->hi, waited = mirror_epoch - pick->dead_since;
    const bool gpu_only = pick->gpu_only, gpu_written = pick->gpu_written;
    const uint64_t direct_write_value = pick->direct_write_value;
    const uint8_t trims = (uint8_t)(mirror_trim::counted(pick->trims, mirror_epoch - pick->trim_epoch) + 1);
    retire_pool(imported.find(olo));   // (the page table's entries of its range 0, its shadow freed, its mirror kept to inherit)
    retired_pools.back().mapped().trimmed = true;
    trims_waiting++;
    for (Pool& m : made) {
        m.u8_inherit(retired_pools.back().mapped());
        m.gpu_only = gpu_only, m.gpu_written = gpu_written, m.trims = trims, m.trim_epoch = mirror_epoch;
        m.direct_write_value = direct_write_value;   // (its writes in place: import_grow.h)
        auto it = imported_add(std::move(m));
        guest_pages_set(it->second.lo, it->second.hi, it->second.address);
        it->second.mstate = Pool::MIRROR_WANTED;
        mirror_wanted.push_back(&it->second);
    }
    st_trims++, st_trim_bytes += size - kept;
    static int logged;
    if (logged++ < 40 || st_trims % 64 == 0)
        logf("vk: pool %#llx..%#llx (%llu MB) trimmed to its %zu live part(s), %llu MB: the rest outside every game pool for %llu "
             "submissions (%lld trims, %llu MB in all)", (unsigned long long)olo, (unsigned long long)ohi,
             (unsigned long long)(size >> 20), made.size(), (unsigned long long)(kept >> 20), (unsigned long long)waited,
             (long long)st_trims, (unsigned long long)(st_trim_bytes >> 20));
    return true;
}

// (pools_mu held, after the submission's mirrors are made) A trimmed import's old mirror waits to be inherited until every pool
// over its range has a mirror of its own. A part refused one (the budget, RX_VK_MIRROR_TIGHT, an allocation that failed) points
// at its import meanwhile; when its mirror is made later, mirror_make still copies in what the GPU wrote there from the old
// mirror, as for a pool made again larger. Let go at once, what the GPU wrote in that part and nowhere else was lost. A part
// refused for a failed allocation is tried again at its next binding while the old mirror waits. kIdleEpochs still bounds the
// wait (mirrors_give_back: inherit_lost)
void trims_settle() {
    if (!trims_waiting) return;
    for (auto& nh : retired_pools) {
        Pool& r = nh.mapped();
        if (!r.trimmed) continue;
        bool all = true;
        if (r.inherit_pending && r.mstate == Pool::MIRROR_ON) {
            auto it = imported.lower_bound(r.lo);
            if (it != imported.begin() && std::prev(it)->second.hi > r.lo) --it;
            for (; it != imported.end() && it->first < r.hi; ++it) {
                Pool& q = it->second;
                if (q.hi <= r.lo || q.mstate == Pool::MIRROR_ON) continue;
                all = false;
                if (q.mstate == Pool::MIRROR_REFUSED && q.hi - q.lo <= (1ull << 30)) q.mstate = Pool::MIRROR_NONE;
            }
        }
        if (!all) {
            static int logged;
            if (logged++ < 16)
                logf("vk: trimmed pool %#llx..%#llx: its mirror kept, a live part has none of its own yet", (unsigned long long)r.lo,
                     (unsigned long long)r.hi);
            continue;
        }
        r.trimmed = false, r.inherit_pending = false;   // (every part has its share, or the wait is over: it goes as any retired one)
        trims_waiting--;
    }
}

// (longshot, cards of 4-6 GB) The mirrors by heat. A pool gets its mirror at its first binding while the budget has room, so the
// pools bound first took it all: on a 4 GB RTX 3050 Ti (256-512 MB of mirrors) 23 small pools held the mirrors, read ~0.4 GB
// over 600 submissions, while two pools of 160 and 132 MB, 96% of the 21.9 GB the GPU read over PCIe in those submissions,
// stayed WANTED for good: mirrors_give_back only frees mirrors idle for kIdleEpochs, and the small ones are bound every frame.
// Here a wanted pool that does not fit takes the room of mirrored pools bound at least four times less (heat), freed as the
// idle ones are: done on the GPU, not GPU-only or GPU-written data, no inheritance pending (read in system memory after, slower,
// not wrong). Every 64 submissions, the hottest wanted pool first. On by default on cards of 6.5 GB or less (mirror_budget's rule
// for them), where the budget is what keeps the hot pools out; measured only on a 4 GB card, so larger cards keep first come, first
// served: their budget and the last 30 % mirror_small_cap keeps are not measured with it. the mirror_heat setting, Off / On: off / on on any card
bool mirror_heat_on() {
    static const bool on = [] {
        if (const int32_t v = settings_start().mirror_heat; v == 1 || v == 2) return v == 2;   // (0 Auto, 1 Off, 2 On)
        const uint64_t vram = device_vram_bytes();
        return vram && vram <= (6ull << 30) + (512ull << 20);
    }();
    return on;
}
void mirrors_by_heat() {   // (pools_mu held)
    std::vector<Pool*> wanted(mirror_wanted.begin(), mirror_wanted.end());
    std::sort(wanted.begin(), wanted.end(), [](const Pool* a, const Pool* b) { return a->heat > b->heat; });
    static int64_t logged, freed, made_room;
    for (Pool* w : wanted) {
        const uint64_t n = w->hi - w->lo, budget = mirror_budget(), wh = __atomic_load_n(&w->heat, __ATOMIC_RELAXED);
        if (!wh || n > budget || n > (1ull << 30) || mirror_bytes + n <= budget) continue;   // (fits already: mirror_make makes it)
        // (not hot: room made up to the budget is past the small cap, which mirror_make keeps from it, and the mirrors freed for
        // it would be made again at their next binding)
        if (wh < mirror_hot_bytes() && mirror_small_cap() < budget) continue;
        // (the room it needs from the mirrored pools that give the most room for the least heat, colder ones first by heat a
        // MB: a few small pools bound every frame can each be hotter than it, and the 23 of them held the room it needs. They
        // go only if all of their heat together is at most half of its own: what the GPU then reads over PCIe is less, and
        // they cannot take the room back from it, which would need twice its heat)
        std::vector<Pool*> cold;
        for (auto& [lo, p] : imported)
            if (p.mstate == Pool::MIRROR_ON && !p.gpu_only && !p.gpu_written && !p.inherit_pending && p.last_value <= mem_completed &&
                __atomic_load_n(&p.heat, __ATOMIC_RELAXED) < wh / 2)
                cold.push_back(&p);
        std::sort(cold.begin(), cold.end(), [](const Pool* a, const Pool* b) {   // (heat per MB of mirror given back)
            return (double)a->heat / (double)std::max<uint64_t>(1, mirror_size(*a)) <
                   (double)b->heat / (double)std::max<uint64_t>(1, mirror_size(*b));
        });
        uint64_t room = 0, cost = 0;
        size_t take = 0;
        while (take < cold.size() && mirror_bytes - std::min(room, mirror_bytes) + n > budget)
            room += mirror_size(*cold[take]), cost += __atomic_load_n(&cold[take]->heat, __ATOMIC_RELAXED), take++;
        if (mirror_bytes - std::min(room, mirror_bytes) + n > budget || cost > wh / 2) {   // (not enough colder room: as before)
            // (longshot) The hottest pool left out, the mirrors full of ones the GPU writes (never given back: what it wrote is only
            // there): it gets room past the budget, once, while the card has it. On a 4 GB RTX 3050 Ti at 512 MB, a 132 MB pool
            // bound 7 times a submission was in VRAM in some starts and not in others, first come first served: the GPU 12.4-13.6 ms
            // a frame against 15.0 (standing, Kokiri Forest), and with a budget of 640 MB for all pools the textures ran short.
            // RX_VK_MIRROR_HEAT_EXTRA=1 (a test, off: measured on one card only): on
            static const bool extra_on = env_on("RX_VK_MIRROR_HEAT_EXTRA");
            uint64_t used = 0, allowed = 0;
            if (extra_on && !mirror_heat_extra && w == wanted.front() && n <= (256ull << 20) && wh >= (16ull << 20) &&
                vram_usage(&used, &allowed) && allowed && used + n + (64ull << 20) <= allowed / 100 * 92) {
                mirror_heat_extra = n;
                logf("vk: mirrors by heat: pool %#llx (%llu MB, heat %llu KB) given room past the budget (%llu MB more; VRAM %llu of "
                     "%llu MB used) (RX_VK_MIRROR_HEAT_EXTRA)", (unsigned long long)w->lo, (unsigned long long)(n >> 20),
                     (unsigned long long)(wh >> 10), (unsigned long long)(n >> 20), (unsigned long long)(used >> 20),
                     (unsigned long long)(allowed >> 20));
                continue;
            }
            static int told;
            if (n >= (32ull << 20) && told++ < 24)
                logf("vk: mirrors by heat: pool %#llx (%llu MB, heat %llu KB) given no room: %zu colder mirrors, %llu MB of them taken "
                     "(heat %llu KB), the mirrors at %llu MB of %llu", (unsigned long long)w->lo, (unsigned long long)(n >> 20),
                     (unsigned long long)(wh >> 10), cold.size(), (unsigned long long)(room >> 20), (unsigned long long)(cost >> 10),
                     (unsigned long long)(mirror_bytes >> 20), (unsigned long long)(budget >> 20));
            continue;
        }
        for (size_t i = 0; i < take; i++) {
            Pool* p = cold[i];
            if (logged++ < 40)
                logf("vk: mirror of pool %#llx (%llu MB, heat %llu KB) given back for pool %#llx (%llu MB, heat %llu KB): the GPU reads "
                     "that one more (the mirror_heat setting Off: off)", (unsigned long long)p->lo, (unsigned long long)((p->hi - p->lo) >> 20),
                     (unsigned long long)(p->heat >> 10), (unsigned long long)w->lo, (unsigned long long)(n >> 20),
                     (unsigned long long)(wh >> 10));
            mirror_free(*p);
            freed++;
        }
        made_room++;
    }
    if (made_room && made_room % 16 == 1)
        logf("vk: mirrors by heat: room made %lld times, %lld colder mirrors given back", (long long)made_room, (long long)freed);
}

void memory_game_paused(bool paused) { mirror_game_paused.store(paused, std::memory_order_relaxed); }

void memory_begin_submission() {
    std::lock_guard lk(pools_mu);
    span_memo_flush(true);
    reap_mirrors();
    sparse_reap();   // (longshot, RX_VK_MIRROR_SPARSE: released blocks and freed sparse mirrors the GPU is past)
    retired_imports_give_back();
    mirror_epoch_advance();
    mirror_upload = true;
    update_bind_stamp_fast();
    mirror_synced.clear();
    writebacks.clear();
    imports_dead_give_back();   // (before the valve: what it queues counts as given back there, evicted_going)
    imports_give_back();
    if (tex_capture_on()) publish_tex_spans(texture_frame_no());
    if (!mirror_on()) return;
    mirrors_trim();
    if (mirror_heat_on()) {   // (longshot: mirrors_by_heat; the heat decays by a quarter every 16 submissions)
        if (mirror_epoch % 16 == 0)
            for (auto& [lo, p] : imported) __atomic_store_n(&p.heat, __atomic_load_n(&p.heat, __ATOMIC_RELAXED) / 4 * 3, __ATOMIC_RELAXED);
        if (mirror_epoch % 64 == 0 && !mirror_wanted.empty()) mirrors_by_heat();
    }
    {
        uint64_t want = 0;
        for (Pool* p : mirror_wanted) want += p->hi - p->lo;
        if (mirror_epoch % 64 == 0 || mirror_bytes + want > mirror_budget()) mirrors_give_back(want);
    }
    if (mirror_sparse_on()) {   // (longshot, RX_VK_MIRROR_SPARSE: blocks the game's pools left go, blocks bindings wanted come)
        if (mirror_epoch % 64 == 0) sparse_release();
        static uint64_t pools_seen = 0;   // (the game's pools changed: blocks a new one is in get memory before any work reaches them)
        if (const uint64_t g = guest_pools_gen.load(std::memory_order_relaxed); g != pools_seen) pools_seen = g, sparse_want_live();
        if (!sparse_wanted.empty()) {
            std::vector<Pool*> grow;
            grow.swap(sparse_wanted);
            std::erase_if(grow, [](Pool* p) {
                const auto live = imported.find(p->lo);
                if (live == imported.end() || &live->second != p || !p->sparse || p->mstate != Pool::MIRROR_ON) {
                    p->any_wanted = false;
                    if (p->sparse) std::fill(p->wanted.begin(), p->wanted.end(), 0), p->refill.clear();
                    return true;
                }
                return false;
            });
            sparse_grow_all(grow);
        }
        static uint64_t logged_epoch;
        if (mirror_epoch - logged_epoch >= 1200) {
            logged_epoch = mirror_epoch;
            uint64_t whole = 0, held = 0;
            size_t n = 0;
            for (auto& [lo, p] : imported)
                if (p.sparse && p.mstate == Pool::MIRROR_ON) n++, whole += p.hi - p.lo, held += p.resident_bytes;
            logf("vk: sparse mirrors: %zu, %llu MB with memory of %llu MB (%llu MB spared); blocks given memory later %lld, given back "
                 "%lld; bindings served from guest memory meanwhile %lld (%lld reaching blocks with memory too), from the mirror past every game pool %lld; "
                 "%lld binds (%.1f ms); %lld made whole for want of memory",
                 n, (unsigned long long)(held >> 20), (unsigned long long)(whole >> 20),
                 (unsigned long long)((whole - std::min(whole, held)) >> 20), (long long)st_sparse_grown, (long long)st_sparse_released,
                 (long long)st_sparse_in_place, (long long)st_sparse_mixed, (long long)st_sparse_past, (long long)st_sparse_binds, st_sparse_bind_ms, (long long)st_sparse_refused);
            if (sparse_spare_cap())
                logf("vk: sparse mirrors' buffers: %lld taken from the spares, %lld made new; %lld kept as spares, %lld destroyed; %zu "
                     "spares now, %llu MB of address space (RX_VK_SPARSE_SPARE_MB=%llu)",
                     (long long)st_spare_taken, (long long)st_spare_made, (long long)st_spare_kept, (long long)st_spare_destroyed,
                     sparse_spares.items.size(), (unsigned long long)(sparse_spares.held >> 20), (unsigned long long)(sparse_spare_cap() >> 20));
        }
    }
    if (mirror_wanted.empty()) {
        trims_settle();   // (a part's mirror made at its binding since)
        return;
    }
    // (longshot: the hottest first. Unsorted, the small pools mirrors_by_heat had just given back were made again first, in the room
    // it made for the hot one, and a 132 MB pool bound 7 times a submission stayed in system memory beside 353 small mirrors)
    if (mirror_heat_on())
        std::stable_sort(mirror_wanted.begin(), mirror_wanted.end(), [](const Pool* a, const Pool* b) {
            return __atomic_load_n(&a->heat, __ATOMIC_RELAXED) > __atomic_load_n(&b->heat, __ATOMIC_RELAXED);
        });
    for (Pool* p : mirror_wanted) mirror_make(*p);
    trims_settle();   // (the old mirror waits for no more only once every part has its own)
    mirror_wanted.clear();
    publish_cap_ranges();
    static uint64_t logged_at;
    if (mirror_bytes >> 28 != logged_at) {
        logged_at = mirror_bytes >> 28;
        logf("vk: %lld pools mirrored in VRAM (%llu MB)", (long long)st_mirrors, (unsigned long long)(mirror_bytes >> 20));
    }
}

/// Whether a mirror of `take` bytes, for a pool of `size` bytes and that heat, fits now: mirror_make's refusals before it
/// allocates. bg_drain asks it before it retires a mirrored import, and import_in_background before it sends one grown over
/// a mirror, for the whole range: a sparse mirror takes no more, so one that fits there fits in mirror_make (stricter than
/// mirror_make where the sparse mirror would be smaller: such a range is left to the synchronous path). (pools_mu held)
bool mirror_fits(uint64_t size, uint64_t heat, uint64_t take) {
    // (longshot: RX_VK_MIRROR_TIGHT=1, none while VRAM is 90% full. Off: 8 GB cards sit there all the time, and without their mirrors
    // the GPU read game memory over PCIe)
    static const bool tight_rule = env_on("RX_VK_MIRROR_TIGHT") || dev.policy.mirror_small;   // (device_policy.h)
    uint64_t used = 0, allowed = 0;
    const bool tight = tight_rule && vram_usage(&used, &allowed) && allowed && used > allowed / 100 * 90;
    // (longshot) the last mirror_small_pct (70) % of the budget only for a pool the GPU binds much (its heat, at least
    // mirror_hot_mb (64) MB of bound bytes, decayed: mirror_hot_bytes). Holding only the pools under 32 MB to 70 %, pools of
    // 44 to 68 MB took the rest before the 132 MB one
    const bool small_full = mirror_heat_on() && heat < mirror_hot_bytes() && mirror_bytes + take > mirror_small_cap();
    return !(mirror_bytes + take > mirror_budget() || size > (1ull << 30) || tight || small_full);
}

/// A pool's mirror made, filled in the recording's upload command buffer: all of it, then the pages a capture holds
/// as they were at their submit (pools_mu held). False over the budget (tried again when next bound, as mirrors are
/// given back) or over 1 GB (never). made: its buffer, allocated whole by the caller (bg_drain), so nothing here refuses it
bool mirror_make(Pool& pool, VkBuffer made, VmaAllocation made_alloc) {
#ifdef TRACY_ENABLE
    HT_SCOPE("mirror_make");
#endif
    Pool* p = &pool;
    if (!made && mirror_epoch < p->retry_epoch) {   // (longshot: its VRAM refused not long ago; wanted again at a later binding)
        if (p->mstate == Pool::MIRROR_WANTED) p->mstate = Pool::MIRROR_NONE;
        return false;
    }
    {
        const uint64_t n = p->hi - p->lo;
        // (longshot, RX_VK_MIRROR_SPARSE) memory only for the blocks a game pool is in: what it takes is theirs
        VkBuffer sparse_buf = VK_NULL_HANDLE;
        VkMemoryRequirements sparse_req{};
        std::vector<uint8_t> live;
        uint64_t take = n;
        uint64_t spare_after = 0;   // (a spare's value on the binds' timeline: goes back with it if it is given up, sparse_spare.h)
        if (!made && mirror_sparse_on() && n <= (1ull << 30) && sparse_buffer_for(n, pool_usage(), sparse_buf, sparse_req, spare_after)) {
            live = sparse_req.alignment ? sparse_mirror::live_blocks(p->lo, p->hi, sparse_req.alignment, guest_pools.begin(),
                                                                     guest_pools.end())
                                        : std::vector<uint8_t>{};
            if (live.empty()) {
                sparse_buffer_unused(sparse_buf, n, sparse_req, spare_after);
                sparse_buf = VK_NULL_HANDLE;
            } else {
                take = (uint64_t)std::count(live.begin(), live.end(), (uint8_t)1) * sparse_req.alignment;
            }
        }
        if (made) p->mirror = made, p->mirror_alloc = made_alloc;
        else if (!mirror_fits(n, __atomic_load_n(&p->heat, __ATOMIC_RELAXED), take)) {
            if (sparse_buf) sparse_buffer_unused(sparse_buf, n, sparse_req, spare_after);
            p->mstate = n > (1ull << 30) ? Pool::MIRROR_REFUSED : Pool::MIRROR_NONE;
            static int logged;
            if (logged++ < 8)
                logf("vk: pool %#llx (%llu MB, its mirror %llu MB) stays in system memory: the mirrors have %llu MB of %llu",
                     (unsigned long long)p->lo, (unsigned long long)(n >> 20), (unsigned long long)(take >> 20),
                     (unsigned long long)(mirror_bytes >> 20),
                     (unsigned long long)(mirror_budget() >> 20));
            return false;
        }
        if (sparse_buf && !sparse_fill(*p, sparse_buf, sparse_req, live)) {
            sparse_buffer_doom(sparse_buf, spare_after);   // (a whole one instead, as before, if the budget has room for it)
            sparse_buf = VK_NULL_HANDLE;
            st_sparse_refused++;
            if (mirror_bytes + n > mirror_budget()) {
                p->mstate = Pool::MIRROR_NONE;
                return false;
            }
        }
        if (sparse_buf) p->sparse_made = n;   // (what the next mirror of this size may take its buffer by, mirror_free)
        if (!made && !sparse_buf && !create_device_buffer(n, pool_usage(), p->mirror, p->mirror_alloc)) {
            // (longshot: again after 256, 512, ... submissions, eight times at most)
            const bool again = mirror_heat_on() && p->refusals < 8;
            p->mstate = again ? Pool::MIRROR_NONE : Pool::MIRROR_REFUSED;
            if (again) p->retry_epoch = mirror_epoch + (256ull << p->refusals), p->refusals++;
            static int logged_refused;
            if (logged_refused++ < 16)
                logf("vk: pool %#llx (%llu MB): its mirror's VRAM refused by the driver (%s)", (unsigned long long)p->lo,
                     (unsigned long long)(n >> 20), again ? "tried again later" : "never again");
            return false;
        }
        {   // (longshot) the page table points at the mirror: what the GPU wrote is there, and guest memory has it only after the write-back
            const uint64_t ma = buffer_address(p->mirror);
            if (p->sparse)
                sparse_table(*p, ma, 0, p->has.size());   // (and at guest memory where a block has no memory)
            else
                guest_pages_set(p->lo, p->hi, ma);
            if (env_on("RX_VK_LOG_ADDR"))
                logf("vk: addr mirror %#llx..%#llx at gpu %#llx..%#llx%s", (unsigned long long)p->lo, (unsigned long long)p->hi,
                     (unsigned long long)ma, (unsigned long long)(ma + n), p->sparse ? " (sparse)" : "");
        }
        {
            GprofSpan gp(upload_command_buffer(), "mmake copy (a whole pool -> its new mirror)");
            if (p->sparse) {   // (the blocks with memory)
                std::vector<VkBufferCopy> parts;
                const uint64_t b = sparse_block(*p);
                sparse_mirror::runs(p->has.size(), [&](size_t i) { return p->has[i]; }, true, [&](size_t first, size_t count) {
                    const uint64_t at = (uint64_t)first * b, end = std::min(n, (uint64_t)(first + count) * b);
                    if (end > at) parts.push_back({at, at, end - at}), gp.bytes += end - at;
                });
                note_in_place_read();
                if (!parts.empty())
                    vkCmdCopyBuffer(upload_command_buffer(), p->buffer, p->mirror, (uint32_t)parts.size(), parts.data());
            } else {
                const VkBufferCopy all{0, 0, n};
                gp.bytes = n;
                note_in_place_read();
                vkCmdCopyBuffer(upload_command_buffer(), p->buffer, p->mirror, 1, &all);   // (all of it, at this generation)
            }
        }
        {   // (EvilOOT) then the mirrors of the pools it took in, over their part: what the GPU wrote there and only there
            // (retire_pool). The captures' pages go over it after, as before: the CPU's newer writes win
            bool barrier_done = false;
            int inherited = 0;
            for (auto& nh : retired_pools) {
                Pool& r = nh.mapped();
                if (!r.inherit_pending || r.mstate != Pool::MIRROR_ON || !r.mirror || r.hi <= p->lo || r.lo >= p->hi) continue;
                if (!barrier_done) {   // (after the full copy, and after the shaders of earlier submissions wrote the old mirror)
                    VkMemoryBarrier2 mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
                    mb.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
                    mb.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT;
                    mb.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                    mb.dstAccessMask = VK_ACCESS_2_TRANSFER_READ_BIT | VK_ACCESS_2_TRANSFER_WRITE_BIT;
                    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
                    di.memoryBarrierCount = 1, di.pMemoryBarriers = &mb;
                    vkCmdPipelineBarrier2(upload_command_buffer(), &di);
                    barrier_done = true;
                }
                const uint64_t a = std::max(r.lo, p->lo), b = std::min(r.hi, p->hi);
                // (only the pages not stamped since its last sync: one the CPU wrote after it has the game's newer data in the
                // copy of guest memory above, and the old mirror's over it counted as synced, stale for good (mirror_inherit.h).
                // As mirror_sync, a page a shader wrote through a bare entry keeps the mirror's copy (RX_VK_PROTECT_BARE=1).
                // Synced in this submission: the whole part. Its synced_gen is raised only at the submission's end
                // (memory_end_submission), so what the GPU wrote in this submission's earlier parts is
                // stamped above it, and guest memory has that only after the write-back; the CPU's writes were collected
                // before the sync)
                std::vector<VkBufferCopy> parts;
                uint64_t from_guest = 0;
                const uint64_t synced = r.synced_gen;
                if (r.synced_epoch == mirror_epoch)
                    parts.push_back({a - r.lo, a - p->lo, b - a});
                else
                    from_guest = mirror_inherit::runs(a, b, r.lo, p->lo, kPageShift, kRegionPages,
                                                      [&](uint64_t region) { return region_gen[region] <= synced; },
                                                      [&](uint64_t page) {
                                                          return page_gen(page) <= synced ||
                                                                 (protect_bare_on() && prot_page_since(page, synced));
                                                      },
                                                      [&](uint64_t src, uint64_t dst, uint64_t size) { parts.push_back({src, dst, size}); });
                if (!parts.empty() && (p->sparse || r.sparse)) {
                    // (sparse: only between blocks with memory on both sides. One with none in the retired mirror read 0, over
                    // what guest memory gave the new one: its truth is guest memory, where its page table pointed. One with none
                    // in the new mirror was lost anyway)
                    std::vector<sparse_mirror::Copy> in, out;
                    for (const VkBufferCopy& c : parts) in.push_back({c.srcOffset, c.dstOffset, c.size});
                    const uint64_t b = p->sparse ? sparse_block(*p) : sparse_block(r);
                    out = sparse_mirror::clip(
                        in, b,
                        [&](uint64_t s) { return !r.sparse || (s / sparse_block(r) < r.has.size() && block_has(r, (size_t)(s / sparse_block(r)))); },
                        [&](uint64_t d) { return !p->sparse || (d / sparse_block(*p) < p->has.size() && block_has(*p, (size_t)(d / sparse_block(*p)))); });
                    if (!r.refill.empty()) {   // (a binding wrote there in guest memory and the refill never came: guest memory is newer)
                        std::vector<std::pair<uint64_t, uint64_t>> pending;
                        for (const auto& [o, l] : r.refill) pending.push_back({o, o + l});
                        out = sparse_mirror::cut_src(out, pending);
                    }
                    parts.clear();
                    for (const sparse_mirror::Copy& c : out) parts.push_back({c.src, c.dst, c.size});
                }
                if (!parts.empty())
                    vkCmdCopyBuffer(upload_command_buffer(), r.mirror, p->mirror, (uint32_t)parts.size(), parts.data());
                if (from_guest) {
                    static int told;
                    if (told++ < 40)
                        logf("vk: pool %#llx..%#llx: %llu KB the CPU wrote since retired pool %#llx's last sync kept from guest memory, "
                             "not its mirror", (unsigned long long)p->lo, (unsigned long long)p->hi, (unsigned long long)(from_guest >> 10),
                             (unsigned long long)r.lo);
                }
                if (!r.trimmed) r.inherit_pending = false;   // (a trimmed one: each of its live parts' pools takes its own, mirrors_trim)
                r.retired_value = std::max(r.retired_value, mem_rec_value);   // (in use by this upload until it is done)
                inherited++;
            }
            if (inherited) {
                static int logged;
                if (logged++ < 16)
                    logf("vk: pool %#llx..%#llx: mirror made with the GPU's contents of %d retired pool(s)", (unsigned long long)p->lo,
                         (unsigned long long)p->hi, inherited);
            }
        }
        {   // (then the pages a capture holds as they were at their submit: guest memory is the game's frame ahead)
            std::map<VkBuffer, std::vector<VkBufferCopy>> over;
            cap_pages_over(*p, p->lo, p->hi, over);
            if (!over.empty()) {
                late_fix_emit();   // (the late pages' fix, before the copies out of a capture's buffer below)
                VkMemoryBarrier2 mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};   // (after the full copy)
                mb.srcStageMask = mb.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                mb.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                mb.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
                di.memoryBarrierCount = 1;
                di.pMemoryBarriers = &mb;
                vkCmdPipelineBarrier2(upload_command_buffer(), &di);
                for (const auto& [buf, rs] : over)
                    vkCmdCopyBuffer(upload_command_buffer(), buf, p->mirror, (uint32_t)rs.size(), rs.data());
            }
        }
        p->mstate = Pool::MIRROR_ON;
        pools_gen.fetch_add(1, std::memory_order_relaxed);   // (the binding's buffer changes: guest memory, then this mirror)
        update_bind_stamp_fast();
        p->synced_gen = gen_now;
        p->synced_epoch = mirror_epoch;
        p->synced_idle = mirror_idle_epoch;
        mirror_synced.push_back(p);
        mirror_bytes += mirror_size(*p);
        st_mirrors++;
        st_sync_bytes += (int64_t)mirror_size(*p);
    }
    return true;
}

namespace {
/// The pages of guest [lo, hi) (inside p) a capture holds as they were at their submit, as copies into p's mirror by the
/// capture's buffer; a sparse mirror's blocks with no memory left out
void cap_pages_over(Pool& p, uint64_t lo, uint64_t hi, std::map<VkBuffer, std::vector<VkBufferCopy>>& over) {
    for (uint64_t page = lo >> kPageShift; page < (hi + 4095) >> kPageShift; page++) {
        const CapEntry e = cap_entry(page);
        if (!e.gen || e.gen != page_gen(page)) continue;
        auto b = cap_bufs.find(e.gen);
        if (b == cap_bufs.end()) continue;
        const uint64_t ga = std::max(page << kPageShift, lo), gb = std::min((page + 1) << kPageShift, hi);
        if (gb <= ga) continue;
        if (p.sparse) {
            const uint64_t blk = (ga - p.lo) / sparse_block(p);
            if (blk >= p.has.size() || !block_has(p, (size_t)blk)) continue;
        }
        over[b->second.buffer].push_back({(uint64_t)e.slot * 4096 + (ga - (page << kPageShift)), ga - p.lo, gb - ga});
        b->second.last_use = std::max(b->second.last_use, mem_rec_value);
    }
}

/// The blocks wanted in these sparse mirrors get memory, filled as mirror_make fills a mirror: guest memory, then the
/// captured pages over, and the page table points at them; and the ranges a binding wrote in guest memory where the blocks
/// had memory (refill) are copied in again. At a submission's start (pools_mu held): the recordings before it are done
/// with guest memory by the fill (full_barrier), and none of this one's work has run. Every mirror's binds in one call: a
/// sparse bind waits for the queue (~5 ms). A block given back whose memory is not freed yet takes it back, still bound
void sparse_grow_all(const std::vector<Pool*>& pools) {
    struct Got { Pool* p; std::vector<size_t> blocks; std::vector<VkSparseMemoryBind> binds; };
    std::vector<Got> gots;
    uint64_t taking = 0;
    bool short_of_memory = false;
    for (Pool* pp : pools) {
        Pool& p = *pp;
        p.any_wanted = false;
        Got g{&p, {}, {}};
        const uint64_t b = sparse_block(p);
        for (size_t i = 0; i < p.wanted.size(); i++) {
            if (!p.wanted[i]) continue;
            p.wanted[i] = 0;
            if (p.blocks[i]) continue;
            if (p.released[i]) {   // (given back since, its memory not freed yet: still bound, taken back as it is, with no bind)
                p.blocks[i] = p.released[i];
                p.released[i] = nullptr;
                ++p.release_gen[i];   // (its dead_blocks entry no longer acts)
                g.blocks.push_back(i);
                taking += b;
                continue;
            }
            VkDeviceMemory m = VK_NULL_HANDLE;
            uint64_t off = 0;
            if (short_of_memory || mirror_bytes + taking + b > mirror_budget() ||
                !alloc_sparse_block(sparse_req_of(p), p.blocks[i], m, off, SparseBlock::mirror)) {
                short_of_memory = true;   // (the rest stay in guest memory, read there, and are wanted again when bound)
                p.blocks[i] = nullptr;
                continue;
            }
            const uint64_t at = (uint64_t)i * b;
            g.binds.push_back({at, std::min(b, p.sparse_size - at), m, off, 0});
            g.blocks.push_back(i);
            taking += b;
        }
        if (!g.blocks.empty() || !p.refill.empty()) gots.push_back(std::move(g));
    }
    if (short_of_memory) {
        static int logged;
        if (logged++ < 8)
            logf("vk: sparse mirrors: no memory for more blocks (the mirrors have %llu MB of %llu)", (unsigned long long)(mirror_bytes >> 20),
                 (unsigned long long)(mirror_budget() >> 20));
    }
    if (gots.empty()) return;
    {   // (every mirror's new blocks bound at once)
        std::vector<VkSparseBufferMemoryBindInfo> infos;
        for (Got& g : gots)
            if (!g.binds.empty()) infos.push_back({g.p->mirror, (uint32_t)g.binds.size(), g.binds.data()});
        if (!infos.empty() && !sparse_bind_infos(std::move(infos))) {   // (none bound: their new memory back, those blocks left in guest memory)
            for (Got& g : gots)
                for (const VkSparseMemoryBind& bd : g.binds) {
                    const size_t i = (size_t)(bd.resourceOffset / sparse_block(*g.p));
                    free_sparse_block(g.p->blocks[i]);
                    g.p->blocks[i] = nullptr;
                    std::erase(g.blocks, i);
                }
        }
    }
    VkCommandBuffer up = upload_command_buffer();
    full_barrier(up, "barrier (sparse fill: after the work before it wrote guest memory)");
    bool filled = false;
    for (Got& g : gots) {
        Pool& p = *g.p;
        const uint64_t b = sparse_block(p), n = p.hi - p.lo;
        std::sort(g.blocks.begin(), g.blocks.end());
        for (size_t i : g.blocks) block_has_set(p, i, true);
        std::vector<std::pair<uint64_t, uint64_t>> ranges;   // (offsets: the new blocks whole, and the refills)
        for (size_t i : g.blocks) ranges.push_back({(uint64_t)i * b, (uint64_t)i * b + b});
        for (const auto& [off, len] : p.refill) ranges.push_back({off, off + len});
        p.refill.clear();
        std::sort(ranges.begin(), ranges.end());
        std::vector<VkBufferCopy> fill;
        for (const auto& [a, e] : ranges) {   // (only where the mirror has memory: a refill may run into a block with none)
            for (uint64_t at = a; at < std::min(e, n);) {
                const uint64_t blk = at / b, end = std::min({e, n, (blk + 1) * b});
                if (blk < p.has.size() && block_has(p, (size_t)blk)) {
                    if (!fill.empty() && fill.back().srcOffset + fill.back().size >= at)
                        fill.back().size = std::max(fill.back().srcOffset + fill.back().size, end) - fill.back().srcOffset;
                    else
                        fill.push_back({at, at, end - at});
                }
                at = end;
            }
        }
        if (!fill.empty()) {
            filled = true;
            {
                GprofSpan gp(up, "sparse fill (guest memory -> a mirror's new blocks)");
                for (const VkBufferCopy& c : fill) gp.bytes += c.size;
                note_in_place_read();
                vkCmdCopyBuffer(up, p.buffer, p.mirror, (uint32_t)fill.size(), fill.data());
            }
            // (guest memory had those pages while the GPU's pointers wrote there: the write-back diff's shadow knew none of that)
            for (const VkBufferCopy& c : fill) shadow_forget(p, c.dstOffset, c.size);
            std::map<VkBuffer, std::vector<VkBufferCopy>> over;
            for (const VkBufferCopy& c : fill) cap_pages_over(p, p.lo + c.dstOffset, p.lo + c.dstOffset + c.size, over);
            if (!over.empty()) {
                late_fix_emit();   // (the late pages' fix, before the copies out of a capture's buffer below: as mirror_make)
                VkMemoryBarrier2 mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};   // (after the fill)
                mb.srcStageMask = mb.dstStageMask = VK_PIPELINE_STAGE_2_COPY_BIT;
                mb.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                mb.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
                VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
                di.memoryBarrierCount = 1;
                di.pMemoryBarriers = &mb;
                vkCmdPipelineBarrier2(up, &di);
                for (const auto& [buf, rs] : over) vkCmdCopyBuffer(up, buf, p.mirror, (uint32_t)rs.size(), rs.data());
            }
        }
        const VkDeviceAddress ma = buffer_address(p.mirror);
        for (size_t i : g.blocks) sparse_table(p, ma, i, i + 1);
        p.resident_bytes += g.blocks.size() * b;
        mirror_bytes += g.blocks.size() * b;
        st_sparse_grown += (int64_t)g.blocks.size();
    }
    // (RX_VK_MSYNC_PASS: a mirror sync after this in the uploads reads and writes these bytes in the pass's dispatch, which
    // the copies' barrier above does not order)
    if (filled && msync_pass_on()) full_barrier(up, "barrier (sparse fill: before the mirror syncs' pass)");
    pools_gen.fetch_add(1, std::memory_order_relaxed);
    update_bind_stamp_fast();
}

/// Every live sparse mirror's blocks that one of the game's pools reaches and that have no memory: wanted, so that they get
/// it at this submission's start, before any work reaches them (the game made a pool there since; pools_mu held)
void sparse_want_live() {
    for (auto& [lo, p] : imported) {
        if (!p.sparse || p.mstate != Pool::MIRROR_ON || !p.mirror) continue;
        const std::vector<uint8_t> live = sparse_mirror::live_blocks(p.lo, p.hi, sparse_block(p), guest_pools.begin(), guest_pools.end());
        bool any = false;
        for (size_t i = 0; i < live.size() && i < p.blocks.size(); i++)
            if (live[i] && !p.blocks[i]) p.wanted[i] = 1, any = true;
        if (any && !p.any_wanted) p.any_wanted = true, sparse_wanted.push_back(&p);
    }
}

/// Blocks of live sparse mirrors that every game pool has left, and none has come back to for kSparseIdleEpochs submissions:
/// back to guest memory in the page table now, their memory given back once the GPU is past what may have reached them
/// (sparse_reap). The game frees short-lived pools and makes them again at the same addresses: given back the first time
/// none was seen there, ~28,000 blocks a Castle Town to field run were wanted again at once, ~900 binds and 1.8 s of the
/// replay's time in them. pools_mu held
constexpr uint64_t kSparseIdleEpochs = 600;
void sparse_release() {
    // (device_policy.h sparse_keep: blocks once given memory stay bound until their mirror goes, on the driver that crashed
    // in the page-table updates a give-back and a regrow make. The cost: the blocks the game left keep their VRAM)
    if (dev.policy.sparse_keep) return;
    for (auto& [lo, p] : imported) {
        if (!p.sparse || p.mstate != Pool::MIRROR_ON || !p.mirror) continue;
        const uint64_t b = sparse_block(p);
        const std::vector<uint8_t> live = sparse_mirror::live_blocks(p.lo, p.hi, b, guest_pools.begin(), guest_pools.end());
        size_t released = 0;
        for (size_t i = 0; i < p.blocks.size(); i++) {
            if (!p.blocks[i] || (i < live.size() && live[i]) || p.wanted[i] || mirror_epoch - last_bound_of(p, i) < kSparseIdleEpochs) {
                p.block_dead_since[i] = 0;
                continue;
            }
            if (!p.block_dead_since[i]) p.block_dead_since[i] = mirror_epoch;
            if (mirror_epoch - p.block_dead_since[i] < kSparseIdleEpochs) continue;
            p.block_dead_since[i] = 0;
            block_has_set(p, i, false);
            const uint64_t a = p.lo + (uint64_t)i * b, e = std::min(p.hi, a + b);
            if (e > a) guest_pages_set(a, e, p.address + (a - p.lo));
            p.released[i] = p.blocks[i];
            dead_blocks.push_back({p.mirror, &p, i, p.blocks[i], std::max(mem_rec_value, p.last_value), ++p.release_gen[i]});
            p.blocks[i] = nullptr;
            p.resident_bytes -= std::min(p.resident_bytes, b);
            mirror_bytes -= std::min(mirror_bytes, b);
            released++;
        }
        if (released) {
            st_sparse_released += (int64_t)released;
            pools_gen.fetch_add(1, std::memory_order_relaxed);
            update_bind_stamp_fast();
        }
    }
}

/// Released blocks the GPU is past: unbound from their mirror (if it is still alive and the block got no new memory since)
/// and their memory freed. pools_mu held
void sparse_reap() {
    std::map<VkBuffer, std::vector<VkSparseMemoryBind>> unbind;
    std::vector<VmaAllocation> frees;
    while (!dead_blocks.empty() && dead_blocks.front().value <= mem_completed) {
        const DeadBlock d = dead_blocks.front();
        dead_blocks.pop_front();
        // (no pool: its mirror was freed and took the memory along; taken back or given back again since: not this entry's)
        if (!d.pool || d.index >= d.pool->released.size() || d.pool->released[d.index] != d.alloc || d.pool->release_gen[d.index] != d.gen)
            continue;
        d.pool->released[d.index] = nullptr;
        if (sparse_live.count(d.buffer) && d.pool->mirror == d.buffer) {
            const uint64_t b = sparse_block(*d.pool), at = (uint64_t)d.index * b;
            unbind[d.buffer].push_back({at, std::min(b, d.pool->sparse_size - at), VK_NULL_HANDLE, 0, 0});
        }
        frees.push_back(d.alloc);
    }
    uint64_t unbound = 0;
    if (!unbind.empty()) {   // (every mirror's in one call)
        std::vector<VkSparseBufferMemoryBindInfo> infos;
        for (auto& [buf, binds] : unbind) infos.push_back({buf, (uint32_t)binds.size(), binds.data()});
        sparse_bind_infos(std::move(infos), &unbound);
    }
    // (the memory goes once the unbind is done on the GPU; the latest bind's value covers memory a destroyed buffer let go too)
    if (!frees.empty()) sparse_frees.push_back({unbound ? unbound : sparse_tl_value.load(std::memory_order_relaxed), std::move(frees)});
    const uint64_t done = sparse_tl_done();
    while (!sparse_frees.empty() && sparse_frees.front().first <= done) {
        for (VmaAllocation a : sparse_frees.front().second) free_sparse_block(a);
        sparse_frees.pop_front();
    }
    for (auto it = spare_doomed.begin(); it != spare_doomed.end();) {   // (spares given up, once nothing is bound to them on the GPU)
        if (it->first > done) {
            ++it;
            continue;
        }
        destroy_sparse_buffer(it->second);
        st_spare_destroyed++;
        it = spare_doomed.erase(it);
    }
    // (freed mirrors, as reap_mirrors, once their binds are done. sparse_spare.h: the buffer is kept for the next mirror of
    // its size: what is bound to it is unbound, every kept buffer's in one bind, and its blocks' memory goes once that is done
    // on the GPU, as a released block's above. With no spares, or when the bind fails: destroyed and its memory freed at
    // once, as before)
    std::vector<DeadSparse> keep;
    while (!dead_sparse.empty() && dead_sparse.front().value <= mem_completed && dead_sparse.front().binds <= done) {
        DeadSparse d = std::move(dead_sparse.front());
        dead_sparse.pop_front();
        sparse_live.erase(d.buffer);
        if (d.spare.made && sparse_spare_cap()) {
            keep.push_back(std::move(d));
            continue;
        }
        destroy_sparse_buffer(d.buffer);
        st_spare_destroyed++;
        for (VmaAllocation a : d.blocks) free_sparse_block(a);
    }
    if (keep.empty()) return;
    std::vector<VkSparseBufferMemoryBindInfo> infos;
    for (DeadSparse& d : keep)
        if (!d.unbind.empty()) infos.push_back({d.buffer, (uint32_t)d.unbind.size(), d.unbind.data()});
    uint64_t after = 0;
    if (!sparse_bind_infos(std::move(infos), &after)) {   // (still bound: nothing to keep them as)
        for (DeadSparse& d : keep) {
            destroy_sparse_buffer(d.buffer);
            st_spare_destroyed++;
            for (VmaAllocation a : d.blocks) free_sparse_block(a);
        }
        return;
    }
    if (!after) after = sparse_tl_value.load(std::memory_order_relaxed);   // (nothing was bound to any of them: the latest bind's)
    std::vector<VmaAllocation> blocks;
    std::vector<sparse_spare::Spare<VkBuffer>> gone;
    for (DeadSparse& d : keep) {
        blocks.insert(blocks.end(), d.blocks.begin(), d.blocks.end());
        d.spare.after = after;
        if (sparse_spares.put(d.spare, sparse_spare_cap(), &gone))
            st_spare_kept++;
        else
            gone.push_back(d.spare);   // (larger than the cap by itself)
    }
    for (const auto& g : gone) sparse_buffer_doom(g.buffer, g.after);
    if (!blocks.empty()) sparse_frees.push_back({after, std::move(blocks)});
}
} // namespace

// ---- the write-back's diff (longshot) ----
// A mirrored pool's write-back copying every written run whole from the mirror to guest memory is ~69 MB a frame in Hyrule
// Field, 4.4 ms of the GPU's ~13, at the end of the frame's last submission, which the pages of the next capture wait for (the
// capture's write-back wait above). The runs are the written bindings' whole ranges: ~82% of what they copy is zeros, and of
// the rest little changes from one frame to the next. So a pool written back keeps a shadow in
// VRAM, what guest memory holds there as far as it is known, page by page. A compute pass (shaders/wb_diff.comp) copies the
// words of a run that differ from the shadow, into guest memory and the shadow both; a page the CPU wrote since (the captures'
// pages and the replay's own words, shadow_written) is read from guest memory into the shadow first. Guest memory comes out as
// with the whole copy, or, for words the GPU left as they were and the CPU wrote since, with the CPU's words, as on the console:
// the pass only ever writes fewer words than the copy would. The pass takes ~0.7 ms there, the GPU's frame ~13.1 -> ~9.2 ms.
// (Word by word it is far slower than the copies: the GPU's writes to system memory went at ~1 GB/s; a subgroup's whole span
// written at once goes at the copies' speed or better.)
// RX_VK_WB_DIFF=0: the whole copies. RX_VK_WB_SHADOW_MB: the shadows' VRAM at most (default 1/8 of it)
// What it rests on: a shadow page it knows equals guest memory. So every CPU write of guest memory reaches shadow_written before
// the first write-back of a mirror that has it: the captures' pages (take_capture, not as they are made: a write-back recorded
// before has the mirror as it was before the write), the pages the collection finds that no capture takes (memory_collect_written:
// all of the game's writes with RX_VK_CAPTURE=0), and the replay's own writes, through guest_cpu_write / guest_cpu_wrote: the
// in-stream clears of the counters the game's conditions read, the copies, clears and updates done on the CPU, the textures
// written back into their memory, WriteTexels, the report words (memory_cpu_owned). One the shadows never heard of would leave
// the CPU's value in guest memory where the whole copy wrote the GPU's, whenever the GPU's result equalled the shadow's old word:
// a counter cleared in the stream and counted to last frame's value again would stay cleared. The 600-submit line counts the pages each kind of report made the shadows read again.
// The GPU's own writes of guest memory past the mirror do the same: a written binding given the pool's guest buffer
// (gpu_buffer_bind outside a recording's uploads), and a whole copy in place of the pass, forget the shadow's pages (shadow_forget).
std::mutex shadow_written_mu;
std::vector<uint32_t> shadow_written_pages;   // (guest pages the CPU wrote: unknown to the shadows at the next write-back)
std::vector<uint32_t> shadow_written_collected_list;   // (the same, of the collection: memory_collect_written)
std::vector<uint32_t> shadow_written_by_replay;   // (the same, of the replay's own CPU writes: guest_cpu_wrote)
bool shadow_written_all = false;              // (more than those lists hold: every page unknown at the next write-back)
int64_t st_wbd_known_game = 0, st_wbd_known_collected = 0, st_wbd_known_replay = 0;   // (pages the shadows knew when reported)
struct DeadShadow {
    VkBuffer buffer;
    VmaAllocation alloc;
    uint64_t value;
    std::vector<VmaAllocation> blocks;   // (a sparse shadow's: freed once its buffer is destroyed)
    bool sparse = false;
};
std::deque<DeadShadow> dead_shadows;
uint64_t shadow_bytes = 0;
int64_t st_wbd_runs = 0, st_wbd_bytes = 0, st_wbd_fill_pages = 0;
bool wb_diff_on() {
    // (longshot) On by default: ~20% fps (an RTX 3080 laptop 40 -> 25 fps without it). A device loss on NVIDIA's 621 driver
    // was the presents' own queue, not this. RX_VK_WB_DIFF=0: off
    // (integrated GPUs too: the whole copies are long submissions there, which can hard-reboot an Ally X. Its shadows are
    // the system's RAM on them, so at most 512 MB: shadow_room)
    static const bool on = !getenv("RX_VK_WB_DIFF") || atoi(getenv("RX_VK_WB_DIFF")) != 0;
    return on;
}
void shadow_free(Pool& p) {   // (pools_mu held: destroyed once the submissions so far are done)
    if (!p.shadow) return;
    dead_shadows.push_back({p.shadow, p.shadow_alloc, std::max(mem_rec_value, p.last_value), std::move(p.shadow_blocks), p.shadow_sparse});
    shadow_bytes -= p.shadow_held;
    p.shadow = VK_NULL_HANDLE, p.shadow_alloc = nullptr, p.shadow_address = 0;
    p.shadow_known.clear();
    p.shadow_blocks.clear(), p.shadow_sparse = false, p.shadow_held = 0;
}
void shadows_reap() {
    while (!dead_shadows.empty() && dead_shadows.front().value <= mem_completed) {
        DeadShadow& d = dead_shadows.front();
        if (d.sparse) {
            destroy_sparse_buffer(d.buffer);
            for (VmaAllocation b : d.blocks) free_sparse_block(b);
        } else {
            destroy_buffer(d.buffer, d.alloc);
        }
        dead_shadows.pop_front();
    }
}
// (longshot) The shadows' two rules read what is really allocated (the driver's count less the free space inside VMA's blocks,
// as the texture budget's 90% rule does: vram_pressure.h), not the count alone. By the count alone they would go at 95%
// and come back only under 85%. On a 12 GB card the texture cache fills VRAM to 93-98% of what the driver allows within
// minutes of play, gigabytes of it free space inside the blocks that evicting cannot give back, so the shadows would go and
// never return: the write-backs whole copies again for the rest of the session (58 fps -> 26). (The free space is of no use to the shadows
// themselves, which are allocations of their own: they are made only under the textures' lines. vram_pressure.h)
bool shadow_room(uint64_t n) {   // (the shadows' budget, and room in VRAM: the textures and the mirrors come first)
    static const uint64_t cap = [] {
        // (the writeback_shadow_mb setting, RX_VK_WB_SHADOW_MB: 0 Auto, else n + 1)
        if (const int32_t v = settings_start().writeback_shadow_mb; v > 0) return (uint64_t)(v - 1) << 20;
        uint64_t used = 0, allowed = 0;
        const uint64_t eighth = vram_usage(&used, &allowed) && allowed ? allowed / 8 : (uint64_t)512 << 20;   // (unsigned long on Linux)
        // (an integrated GPU's VRAM is the system's RAM: 512 MB at most there)
        return dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? std::min<uint64_t>(eighth, (uint64_t)512 << 20) : eighth;
    }();
    if (shadow_bytes + n > cap) return false;
    uint64_t used = 0, allowed = 0, block_free = 0;
    if (!vram_usage(&used, &allowed, &block_free) || !allowed) return true;
    return vram_pressure::shadow_fits(n, used, allowed, block_free);
}
/// (longshot) A shadow is a sparse buffer whose blocks get memory as pages are first copied into them (shadow_bind), not the
/// whole pool at once: in a five-zone tour on a 16 GB card the shadows held 107 MB on average against 307, frames as smooth
/// or smoother, the frames the same to the eye; but on a 6 GB laptop card (Linux) 2 fps fewer, its 1% low 1.3 fps lower, and one
/// device loss on the PC in its first runs with grains: off unless RX_VK_SHADOW_SPARSE=1 until that is understood. Where buffers
/// cannot be strictly sparse (an unbound block must read 0), whole shadows as before
bool shadow_sparse_on() {
    static const bool on = [] {
        const char* v = getenv("RX_VK_SHADOW_SPARSE");
        return v && !env_value_off(v) && dev.sparse_buffers && dev.features.sparseResidencyBuffer &&
               dev.props.sparseProperties.residencyNonResidentStrict;
    }();
    return on;
}
/// (pools_mu held) Whether every block of the sparse shadow that [off, off + len) reaches has memory (always, for a whole one)
bool shadow_covers(const Pool& p, uint64_t off, uint64_t len) {
    if (!p.shadow_sparse || !len) return true;
    const uint64_t b = p.shadow_req.alignment;
    for (uint64_t i = off / b; i <= (off + len - 1) / b; i++)
        if (i >= p.shadow_blocks.size() || !p.shadow_blocks[i]) return false;
    return true;
}
/// (pools_mu held) Memory for the blocks of a sparse shadow that the ranges (dstOffset, size) reach and have none, bound in one
/// call: the submissions after it wait for the binds (memory_sparse_wait). A block past the shadows' room or the memory stays
/// without: shadow_covers says so, and the caller copies those ranges whole, as with no shadow
int64_t st_shadow_bind_calls = 0, st_shadow_bind_blocks = 0;
double st_shadow_bind_ms = 0;
/// RX_VK_SHADOW_GRAIN_KB: a sparse shadow's blocks are given memory a grain at a time (1024 KB unless set; at least a block): each
/// call binds on the queue, and a write-back that reaches new blocks waits for it
uint64_t shadow_grain() {
    static const uint64_t g = [] {
        const char* e = getenv("RX_VK_SHADOW_GRAIN_KB");
        return (uint64_t)(e && atoi(e) > 0 ? atoi(e) : 1024) << 10;
    }();
    return g;
}
void shadow_bind(Pool& p, const std::vector<VkBufferCopy>& ranges) {
    if (!p.shadow_sparse) return;
    const uint64_t b = p.shadow_req.alignment;
    const uint64_t per = std::max<uint64_t>(1, shadow_grain() / b);   // (blocks a grain)
    std::vector<VkSparseMemoryBind> binds;
    std::vector<size_t> got;
    for (const VkBufferCopy& r : ranges) {
        if (!r.size) continue;
        const uint64_t first = r.dstOffset / b / per * per, last = ((r.dstOffset + r.size - 1) / b / per + 1) * per - 1;
        for (uint64_t i = first; i <= last && i < p.shadow_blocks.size(); i++) {
            if (p.shadow_blocks[i] || !shadow_room(b)) continue;
            VkDeviceMemory m = VK_NULL_HANDLE;
            uint64_t off = 0;
            if (!alloc_sparse_block(p.shadow_req, p.shadow_blocks[i], m, off, SparseBlock::shadow)) {
                p.shadow_blocks[i] = nullptr;
                break;
            }
            const uint64_t at = i * b;
            binds.push_back({at, std::min(b, p.shadow_req.size - at), m, off, 0});
            got.push_back(i);
            p.shadow_held += b, shadow_bytes += b;
        }
    }
    if (binds.empty()) return;
    const auto t0 = std::chrono::steady_clock::now();
    std::vector<VkSparseBufferMemoryBindInfo> infos{{p.shadow, (uint32_t)binds.size(), binds.data()}};
    const bool bound = sparse_bind_infos(std::move(infos));
    st_shadow_bind_calls++, st_shadow_bind_blocks += (int64_t)binds.size();
    st_shadow_bind_ms += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    if (!bound) {   // (none bound: their memory back, those blocks left without)
        for (size_t i : got) {
            free_sparse_block(p.shadow_blocks[i]);
            p.shadow_blocks[i] = nullptr;
            p.shadow_held -= b, shadow_bytes -= b;
        }
    }
}
bool shadow_make(Pool& p) {
    const uint64_t n = p.hi - p.lo;
    if (!p.mirror) return false;
    const VkBufferUsageFlags usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_STORAGE_BUFFER_BIT |
                                     VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT;
    VkMemoryRequirements req{};
    if (shadow_sparse_on() && n <= (1ull << 30) && create_sparse_buffer(n, usage, p.shadow, req) && req.alignment) {
        p.shadow_sparse = true, p.shadow_req = req;
        p.shadow_blocks.assign((size_t)((req.size + req.alignment - 1) / req.alignment), nullptr);
        p.shadow_held = 0;
    } else {
        if (p.shadow) destroy_sparse_buffer(p.shadow), p.shadow = VK_NULL_HANDLE;   // (no block size: refused)
        if (!shadow_room(n)) return false;
        if (!create_device_buffer(n, usage, p.shadow, p.shadow_alloc)) return false;
        p.shadow_held = n;
        shadow_bytes += n;
    }
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = p.shadow;
    p.shadow_address = vkGetBufferDeviceAddress(dev.device, &da);
    p.shadow_known.assign((size_t)((n >> kPageShift) + 63) / 64, 0);
    static int logged;
    if (logged++ < 16)
        logf("vk: write-back diff: a shadow for pool %#llx (%llu MB; %llu MB of shadows)", (unsigned long long)p.lo,
             (unsigned long long)(n >> 20), (unsigned long long)(shadow_bytes >> 20));
    return true;
}
// (pools_mu held) every 120 write-back submissions: every shadow given back while VRAM is really 95% full, or the driver's count
// at 99%, and the shadows of the pools that had one made again once there is room. A pool's own write-backs may each stay under
// the 256 KB a shadow is first made at, for good after a scene change, so waiting for one would never give it its shadow
// back.
void shadows_check_room() {
    static int64_t n;
    if (++n % 120) return;
    bool wanted = false;
    for (const auto& [lo, p] : imported) wanted = wanted || (p.shadow_wanted && !p.shadow && p.mirror);
    if (!shadow_bytes && !wanted) return;
    uint64_t used = 0, allowed = 0, block_free = 0;
    if (!vram_usage(&used, &allowed, &block_free) || !allowed) return;
    if (!vram_pressure::shadows_go(used, allowed, block_free)) {
        int made = 0, tries = 0;
        uint64_t made_bytes = 0;   // (what this check made, not what all the shadows are)
        for (auto& [lo, p] : imported) {
            if (!p.mirror || p.shadow || !p.shadow_wanted) continue;   // (mirror_free'd: cannot be made again, not a try)
            const uint64_t n = p.hi - p.lo;
            if (!shadow_room(shadow_sparse_on() ? (64u << 10) : n)) continue;   // (too big to fit now, or past the budget: no attempt, a later check has room)
            if (tries++ == 8) break;         // (hard cap on attempts per check: each is an allocation of the pool's whole size)
            if (shadow_make(p)) made++, made_bytes += n;
        }
        static int logged;
        if (made && logged++ < 8)
            logf("vk: write-back diff: %d shadows made again (%llu MB)", made, (unsigned long long)(made_bytes >> 20));
        return;
    }
    if (!shadow_bytes) return;
    const uint64_t had = shadow_bytes;
    for (auto& [lo, p] : imported) shadow_free(p);
    for (auto& nh : retired_pools) shadow_free(nh.mapped());
    static int logged;
    if (logged++ < 8)
        logf("vk: write-back diff: VRAM %llu of %llu MB: the shadows given back (%llu MB)", (unsigned long long)(used >> 20),
             (unsigned long long)(allowed >> 20), (unsigned long long)(had >> 20));
}
// (pools_mu held) a range of the pool (offsets) unknown to its shadow again
void shadow_forget(Pool& p, uint64_t at, uint64_t len) {
    if (!p.shadow || !len) return;
    for (uint64_t pg = at >> kPageShift; pg <= (at + len - 1) >> kPageShift; pg++) p.shadow_known[pg >> 6] &= ~(1ull << (pg & 63));
}
// (pools_mu held) the pages written since: unknown to their pools' shadows
void shadows_forget_written() {
    static thread_local std::vector<uint32_t> game, collected, replay;
    bool all;
    {
        std::lock_guard lk(shadow_written_mu);
        game.clear(), collected.clear(), replay.clear();
        game.swap(shadow_written_pages);
        collected.swap(shadow_written_collected_list);
        replay.swap(shadow_written_by_replay);
        all = shadow_written_all, shadow_written_all = false;
    }
    if (all)   // (written for a long while with no write-back to read the list: nothing of guest memory is known)
        for (auto& [lo, pool] : imported)
            if (pool.shadow) std::fill(pool.shadow_known.begin(), pool.shadow_known.end(), 0ull);
    shadow_forgotten_last.clear(), shadow_forgotten_all = all;
    if (!shadow_bytes) return;
    // (in this order, each page counted under the first that reports it: the collection's and the replay's counts are what the
    // captures alone would have left known)
    const int mode = wb_cpu_words_fast_mode();
    Pool *p0 = nullptr, *p1 = nullptr;
    for (int which = 0; which < 3; which++) {
        std::vector<uint32_t>& pages = which == 0 ? game : which == 1 ? collected : replay;
        int64_t& known = which == 0 ? st_wbd_known_game : which == 1 ? st_wbd_known_collected : st_wbd_known_replay;
        if (pages.empty()) continue;
        // (as the lists were built, not sorted: a page's bit is cleared and counted the same wherever it stands in its list. The
        // pool found for a page is kept for the pages after it, and a capture or a collection reports its pages in ascending
        // order, so the pools are looked up once a run of pages, not once a page. Sorting each list at every part's end for
        // that alone was 0.36 ms a frame of the render thread in Castle Town's market)
        Pool* p = nullptr;
        for (uint32_t pg : pages) {
            const uint64_t a = (uint64_t)pg << kPageShift;
            if (!p || a < p->lo || a >= p->hi) {
                if (mode != wb_cpu_words_fast::kOff) {
                    if (p0 && a >= p0->lo && a < p0->hi) {
                        p = p0;
                    } else if (p1 && a >= p1->lo && a < p1->hi) {
                        p = p1;
                        std::swap(p0, p1);
                    } else {
                        p = nullptr;
                        auto it = imported.upper_bound(a);
                        if (it != imported.begin()) {
                            --it;
                            if (a < it->second.hi) p = &it->second;
                        }
                        if (p) p1 = p0, p0 = p;
                    }
                    if (mode == wb_cpu_words_fast::kCheck) {
                        Pool* actual = nullptr;
                        auto it = imported.upper_bound(a);
                        if (it != imported.begin()) {
                            --it;
                            if (a < it->second.hi) actual = &it->second;
                        }
                        if (p != actual) {
                            st_cw_fast.mismatches.fetch_add(1, std::memory_order_relaxed);
                            logf("vk: wb_cpu_words_fast shadows_forget_written MISMATCH for addr %#llx", (unsigned long long)a);
                            p = actual;
                        }
                    }
                    if (!p) continue;
                } else {
                    p = nullptr;
                    auto it = imported.upper_bound(a);
                    if (it == imported.begin()) continue;
                    --it;
                    if (a < it->second.hi) p = &it->second;
                    if (!p) continue;
                }
            }
            if (!p->shadow) continue;
            const uint64_t i = (a - p->lo) >> kPageShift;
            uint64_t& bits = p->shadow_known[i >> 6];
            if (bits & (1ull << (i & 63))) known++;
            bits &= ~(1ull << (i & 63));
        }
    }
    // (the pages the capture did not take that were written since: the replay's own writes and the collection's, for the late
    // pages' summary line: a page synced from a capture and also in these has newer words in guest memory than the shadow)
    // (in the lists' order, not sorted: shadow_synced_known walks it once for the pages it asks about)
    shadow_forgotten_last.clear();
    shadow_forgotten_last.insert(shadow_forgotten_last.end(), collected.begin(), collected.end());
    shadow_forgotten_last.insert(shadow_forgotten_last.end(), replay.begin(), replay.end());
}
// (the pass's pipeline: 24 bytes of push constants and no descriptors, its buffers by address; made once)
struct WbdPipe {
    bool tried = false;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkPipeline pipe = VK_NULL_HANDLE;
} wbd_pipe;
bool wbd_pipe_ready() {
    if (wbd_pipe.tried) return wbd_pipe.pipe != VK_NULL_HANDLE;
    wbd_pipe.tried = true;
    // (the pass votes across a subgroup (shaders/wb_diff.comp): a GPU without votes in compute keeps the whole copies)
    VkPhysicalDeviceSubgroupProperties sg{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES};
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    p2.pNext = &sg;
    vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    if (!(sg.supportedOperations & VK_SUBGROUP_FEATURE_VOTE_BIT) || !(sg.supportedStages & VK_SHADER_STAGE_COMPUTE_BIT)) {
        logf("vk: write-back diff off: the GPU has no subgroup votes in compute shaders");
        return false;
    }
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 24};
    VkPipelineLayoutCreateInfo li{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    li.pushConstantRangeCount = 1;
    li.pPushConstantRanges = &pr;
    VkShaderModule m = VK_NULL_HANDLE;
    if (vkCreatePipelineLayout(dev.device, &li, nullptr, &wbd_pipe.layout) == VK_SUCCESS) {
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        const auto spv = BUILTIN_SPV(WB_DIFF_COMP_SPV);
        mi.codeSize = spv.size;
        mi.pCode = spv.code;
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, &m) == VK_SUCCESS) {
            VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
            ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
            ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
            ci.stage.module = m;
            ci.stage.pName = "main";
            ci.layout = wbd_pipe.layout;
            if (extern_guarded_compute(VK_NULL_HANDLE, &ci, &wbd_pipe.pipe) != VK_SUCCESS)
                wbd_pipe.pipe = VK_NULL_HANDLE;
            vkDestroyShaderModule(dev.device, m, nullptr);
        }
    }
    const bool ok = wbd_pipe.pipe != VK_NULL_HANDLE;
    // (longshot: the mirror syncs' pass makes it too, RX_VK_MSYNC_PASS, with the diff itself off or on)
    logf("vk: write-back diff %s", !ok           ? "off: its pipeline was not made"
                                   : wb_diff_on() ? "on (RX_VK_WB_DIFF=0: off)"
                                                  : "off (RX_VK_WB_DIFF=0); its pipeline made for the mirror syncs' pass");
    return ok;
}
void shadow_written_to(std::vector<uint32_t>& list, const uint32_t* pages, int64_t n) {
    // (no mirrors: the lists are read by a write-back's diff only, shadows_forget_written, and none is ever made. They grew
    // to 8 million pages, 32 MB, before being dropped, again and again: about 1 % of the replay thread on a Steam Deck)
    if (n <= 0 || !wb_diff_on() || !mirror_on()) return;
    std::lock_guard lk(shadow_written_mu);
    if (shadow_written_pages.size() + shadow_written_collected_list.size() + shadow_written_by_replay.size() > (8u << 20)) {
        shadow_written_all = true;   // (no write-back has read them for a long while: all of them, then)
        shadow_written_pages.clear(), shadow_written_collected_list.clear(), shadow_written_by_replay.clear();
        return;
    }
    list.insert(list.end(), pages, pages + n);
}
void shadow_written(const uint32_t* pages, int64_t n) {
    shadow_written_to(shadow_written_pages, pages, n);
}
void shadow_written_collected(const uint32_t* pages, int64_t n) {
    shadow_written_to(shadow_written_collected_list, pages, n);
}
static U8Replay* u8_overlay(uint64_t page) {
    const auto e = cap_entry(page);
    if (!e.gen || e.gen != page_gen(page)) return nullptr;
    auto it = cap_bufs.find(e.gen);
    return it == cap_bufs.end() ? nullptr : &it->second.replay;
}
void memory_u8_patch(uint64_t gpu, const void* src, uint64_t n) {
    if (dev.index_uint8) return;
    std::lock_guard lk(pools_mu);
    const uint64_t seq = u8_replay_write_seq.load(std::memory_order_relaxed) + 1;
    for (uint64_t off = 0; off < n;) {
        const uint64_t guest = host->gpu_guest(gpu + off);
        const uint64_t k = std::min<uint64_t>(n - off, 4096 - ((gpu + off) & 4095));
        if (guest) {
            const uint32_t page = (uint32_t)(guest >> 12);
            if (auto* replay = u8_overlay(page))
                replay->write(guest, static_cast<const uint8_t*>(src) + off, k);
            if (u8_replay_written.size() >= kU8ReplayWritten && !u8_replay_written.count(page))
                u8_replay_written.clear(), u8_replay_floor = seq;
            u8_replay_written[page] = seq;
            const uint64_t gen = page_gen(page);
            auto r = u8_replay_pages.find(page);
            if (r == u8_replay_pages.end()) {
                if (u8_replay_pages.size() >= kU8ReplayPages) {
                    for (auto s = u8_replay_pages.begin(); s != u8_replay_pages.end();)
                        if (s->second != page_gen(s->first)) u8_live_writes.forget(s->first), s = u8_replay_pages.erase(s);
                        else ++s;
                    if (u8_replay_pages.size() > kU8ReplayPages * 3 / 4) u8_replay_pages.clear(), u8_live_writes = {};
                }
                r = u8_replay_pages.emplace(page, gen).first;
                u8_live_writes.forget(page);
            } else if (r->second != gen) {   // (stamped since: the bytes written before are the game's page's no longer)
                r->second = gen, u8_live_writes.forget(page);
            }
            u8_live_writes.write(guest, static_cast<const uint8_t*>(src) + off, k);
        }
        off += k;
    }
    u8_replay_write_seq.store(seq, std::memory_order_release);
}
bool memory_u8_available(uint64_t gpu, uint64_t n) {
    std::lock_guard lk(pools_mu);
    if (u8_missing.empty()) return true;
    if (gpu < (1ull << 40)) return !u8_missing.contains(gpu, n);
    for (uint64_t off = 0; off < n;) {
        const uint64_t k = std::min<uint64_t>(n - off, 4096 - ((gpu + off) & 4095));
        if (u8_missing.contains(host->gpu_guest(gpu + off), k)) return false;
        off += k;
    }
    return true;
}
/// (pools_mu held) Whether a replay read of guest page `page` comes from guest memory as it is now: no kept capture holds its
/// generation (submitted_read_locked)
static bool u8_read_live(uint64_t page) {
    const auto e = cap_entry(page);
    if (!e.gen || e.gen != page_gen(page)) return true;
    auto it = cap_bufs.find(e.gen);
    return it == cap_bufs.end() || !it->second.map;
}
/// (longshot) A widening's read refused: the page may have changed since the submission (memory_u8_read). Said the first 4
/// times, then at each power of two
static bool u8_changed_left_out() {
    static std::atomic<int64_t> n{0};
    const int64_t k = ++n;
    if (k <= 4 || (k & (k - 1)) == 0)
        logf("vk: a read of 8-bit indices or their records refused for a submission: the game may have written them after its "
             "submit, and no capture holds them as submitted (the draw left out, or its count read by the GPU; %lld so far)",
             (long long)k);
    return false;
}
/// (longshot) A draw's 8-bit indices or records, read as submitted for the widening (u8_indices_widened), with the replay's
/// own writes since its capture over them (U8Replay). A page no kept capture holds is read from guest memory as it is now
/// (memory_read_as_submitted), which may be newer than the submission: the game may have written it after the submit, before
/// the replay reads it, and a native draw's mirror keeps the copy synced before (BeanBot's F2 on #3614). Such a page is read
/// only when nothing says it changed since: its generation the same across the read, the soft write watch's mark clear (read
/// after the bytes, as late_read_same does), no capture scanned and not yet taken holding it. Else the read is
/// refused for this submission, and the next capture copies the page. Marks and captures of the replay's own writes do not
/// count for the bytes they wrote (u8_replay_pages, u8_live_writes): those are read as the replay wrote them, and a page whose
/// read they cover whole needs no check; any other byte of the page is checked as above
bool memory_u8_read(uint64_t gpu, void* dst, uint64_t n) {
    const bool watched = capture_on() && captures_seen.load(std::memory_order_relaxed);
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> pages;   // (a page, and its generation before the read)
    static thread_local std::vector<std::pair<uint64_t, uint64_t>> spans;    // (and the guest bytes read on it, [lo, hi))
    pages.clear(), spans.clear();
    const auto each_piece = [&](auto&& f) {
        for (uint64_t off = 0; off < n;) {
            const uint64_t guest = host->gpu_guest(gpu + off);
            const uint64_t k = std::min<uint64_t>(n - off, 4096 - ((gpu + off) & 4095));
            f(guest, off, k);
            off += k;
        }
    };
    if (watched) {
        std::lock_guard lk(pools_mu);
        each_piece([&](uint64_t guest, uint64_t, uint64_t k) {
            if (!guest || (guest >> 12) >= kPages) return;
            if (!pages.empty() && pages.back().first == guest >> 12) {
                spans.back() = {std::min(spans.back().first, guest), std::max(spans.back().second, guest + k)};
                return;
            }
            pages.push_back({guest >> 12, page_gen(guest >> 12)});
            spans.push_back({guest, guest + k});
        });
    }
    if (!memory_read_as_submitted(gpu, dst, n)) return false;
    {
        std::lock_guard lk(pools_mu);
        const auto replay_wrote = [](uint64_t page) {   // (the replay's bytes on it are this generation's)
            const auto r = u8_replay_pages.find((uint32_t)page);
            return r != u8_replay_pages.end() && r->second == page_gen(page);
        };
        each_piece([&](uint64_t guest, uint64_t off, uint64_t k) {
            if (!guest) return;
            if (auto* replay = u8_overlay(guest >> 12)) replay->apply(guest, static_cast<uint8_t*>(dst) + off, k);
            else if (replay_wrote(guest >> 12)) u8_live_writes.apply(guest, static_cast<uint8_t*>(dst) + off, k);
        });
        size_t live = 0;
        for (size_t i = 0; i < pages.size(); i++) {
            const auto [page, gen] = pages[i];
            if (page_gen(page) != gen) return u8_changed_left_out();   // (stamped across the read: a take, a collection)
            if (!u8_read_live(page)) continue;
            if (replay_wrote(page) && u8_live_writes.covers(spans[i].first, spans[i].second - spans[i].first)) continue;
            const std::pair<uint64_t, uint64_t> keep{page, gen};
            pages[live++] = keep;
        }
        pages.resize(live);
    }
    if (pages.empty()) return true;
    {   // (no scan between taking the marks and publishing its pages, nor a collection between taking them and marking again)
        std::lock_guard ck(collect_mu);
        for (const auto& pg : pages)
            if (host->page_written(pg.first) != 0) return u8_changed_left_out();   // (written since the last scan, or not known)
        {
            std::lock_guard sk(scanned_mu);   // (before `captures`: scanned_unqueued)
            for (const auto& e : scanned_unqueued)   // (a capture's scan done, the capture not queued yet)
                for (const auto& pg : pages)
                    if (std::binary_search(e.second.begin(), e.second.end(), (uint32_t)pg.first)) return u8_changed_left_out();
        }
        std::lock_guard cq(cap_mu);
        if (captures_taking) return u8_changed_left_out();   // (one being taken, its pages not stamped yet)
        for (const auto& c : captures)   // (their pages in address order: capture_make)
            for (const auto& pg : pages)
                if (std::binary_search(c->pages.begin(), c->pages.end(), (uint32_t)pg.first)) return u8_changed_left_out();
    }
    std::lock_guard lk(pools_mu);   // (a capture taken since the look: the page may be in it, and no longer queued)
    for (const auto& pg : pages)
        if (page_gen(pg.first) != pg.second) return u8_changed_left_out();
    return true;
}
int guest_cpu_write(uint64_t gpu, const void* src, uint64_t n) {
    const int ok = host->gpu_write(gpu, src, n);
    if (ok) memory_u8_patch(gpu, src, n);
    guest_cpu_wrote(gpu, n);
    return ok;
}
void guest_cpu_wrote(uint64_t gpu, uint64_t n) {
    if (!n || !wb_diff_on() || !mirror_on()) return;   // (as shadow_written_to: nor are the pages looked up)
    uint32_t pages[64];
    int k = 0;
    for (uint64_t a = gpu & ~4095ull; a < gpu + n; a += 4096) {   // (GPU pages are mapped to guest memory page by page)
        const uint64_t g = host->gpu_guest(a);
        if (!g) continue;
        pages[k++] = (uint32_t)(g >> kPageShift);
        if (k == 64) shadow_written_to(shadow_written_by_replay, pages, k), k = 0;
    }
    if (k) shadow_written_to(shadow_written_by_replay, pages, k);
}
// ---- a texture's texels into memory the game may be using again (vk_internal.h) ----
// The game gives a drawn picture's memory to something else, and an eviction's write-back comes milliseconds after the new owner's
// first stores: its marks are there and its stamps are not, since those wait for the capture's take or the next collection. So the
// marks are asked too, page by page right before the page's write and again after it: a store made in between either makes the
// swap fail or, when it wrote what was there already, shows in the second look, and the texels come out again (but a 0 of theirs:
// guarded_write::take_out). The host's long writes for the game, a clear or a file's read, mark before their first byte too
// (host/hos.h hos_writing). The game's threads store with no lock: one stopped between a store and its mark for longer than that
// is known by its bytes only. It is why what the 8-bit index reads are told (memory_u8_patch) may be older than the page: a thread
// marks a store before anything after it, so a submission that needs the store comes after its mark, and that submission's capture
// takes the mark and drops what they were told. (Not one handed over before that waits for an event a plain store sets: no capture
// is made for it at all)
// A mark may also be older than the drawing (mark_older), and an evicted texture still leaves its page alone. A read goes in over
// it, unless it was found after the drawing was recorded (older_found), and only until a capture takes that mark: its take stamps
// the page newer than the drawing. One queued by another thread since the read's catch-up keeps the page already
namespace {
/// (collect_mu held) f(page) for each guest page of [lo, hi] whose mark a capture, or the compaction's line, took and whose stamp is
/// still to come
template <class F> void pages_unstamped(uint32_t lo, uint32_t hi, F&& f) {
    const auto in = [&](const std::vector<uint32_t>& pages) {   // (in address order: capture_make)
        for (auto it = std::lower_bound(pages.begin(), pages.end(), lo); it != pages.end() && *it <= hi; ++it) f(*it);
    };
    in(moves_marked);   // (RX_VK_TEX_MOVES; stamped under replay_mu, which a write-back holds: never in neither)
    {
        std::lock_guard sk(scanned_mu);   // (before `captures`: scanned_unqueued)
        for (const auto& e : scanned_unqueued) in(e.second);
    }
    std::lock_guard lk(cap_mu);
    for (const auto& c : captures) in(c->pages);
    if (captures_taking)   // (one being taken, its list out of reach. Not while a write-back runs: both hold replay_mu)
        for (uint32_t p = lo; p <= hi; p++) f(p);
}
/// f(offset, bytes, host memory, guest address) over [gpu, gpu + n), to each 64 KB line of the GPU address: as much as one page of a
/// virtual pool maps, and as long as collect_mu is held at once. false: some of it is not mapped (left out)
template <class F> bool guest_chunks(uint64_t gpu, uint64_t n, F&& f) {
    bool all = true;
    for (uint64_t at = 0; at < n;) {
        uint64_t avail = 0;
        uint8_t* const mem = host->gpu_ptr(gpu + at, &avail);
        const uint64_t guest = mem && avail ? host->gpu_guest(gpu + at) : 0;
        uint64_t k = std::min(n - at, 0x10000 - ((gpu + at) & 0xFFFF));
        if (guest) f(at, k = std::min(k, avail), mem, guest);
        else k = std::min(k, 4096 - ((gpu + at) & 4095)), all = false;
        at += k;
    }
    return all;
}
} // namespace
bool memory_publish(uint64_t gpu, const uint8_t* was, const uint8_t* to, uint64_t n, uint64_t gen, uint64_t marks_lo,
                    uint64_t marks_hi, bool read, uint64_t& kept, WrittenBack& back) {
    GuestRanges& wrote = back.wrote;
    const int asked = read ? 1 : 3;   // (the mark's bits that keep a page)
    return guest_chunks(gpu, n, [&](uint64_t at, uint64_t bytes, uint8_t* mem, uint64_t guest) {
        const uint64_t base = guest & ~4095ull, first = guest >> kPageShift, last = (guest + bytes - 1) >> kPageShift;
        uint32_t stamped = 0, unstamped = 0, whole = 0;   // (a bit a page of the chunk: 16 at most; whole: went in with nothing left)
        const auto each_page = [&](auto&& page) {   // (page(its number here, its first byte's offset in the chunk, its bytes))
            for (uint64_t p = first; p <= last; p++) {
                const uint64_t lo = std::max(p << kPageShift, guest), hi = std::min((p + 1) << kPageShift, guest + bytes);
                page((uint32_t)(p - first), lo - guest, hi - lo);
            }
        };
        {
            std::lock_guard lk(collect_mu);   // (no mark is taken, and no page stamped by a collection, from the questions to the last look)
            std::atomic_thread_fence(std::memory_order_acquire);   // (bytes of a write in `was`: its mark is seen here)
            pages_unstamped((uint32_t)first, (uint32_t)last, [&](uint32_t p) { unstamped |= 1u << (p - first); });
            for (uint64_t p = first; p <= last; p++) stamped |= (uint32_t)(page_gen(p) > gen) << (p - first);
            for (auto it = std::lower_bound(older_found.begin(), older_found.end(), std::pair{(uint32_t)first, uint64_t(0)});
                 it != older_found.end() && it->first <= last; ++it)
                if (it->second > gen) unstamped |= 1u << (it->first - first);   // (an older mark, but newer than this drawing)
            each_page([&](uint32_t i, uint64_t off, uint64_t k) {
                const uint64_t page = gpu + at + off - ((guest + off) & 4095);   // (its GPU address)
                const bool ask = page >= marks_lo && page + 4096 <= marks_hi;
                const auto marked = [&] {
                    const int m = ask ? host->page_written((base >> kPageShift) + i) : 0;
                    return m > 0 && (m & asked);   // (-1: not known)
                };
                if ((stamped >> i & 1) || (ask && (unstamped >> i & 1)) || marked()) {
                    kept += k;
                    return;
                }
                guarded_write::Put put;
                guarded_write::put(mem + off, was + at + off, to + at + off, (size_t)k, put);
                if (marked()) guarded_write::take_out(mem + off, was + at + off, to + at + off, (size_t)k, put), kept += k;
                else if (!put.left) whole |= 1u << i;
                const uint64_t lo = gpu + at + off;
                if (!wrote.empty() && wrote.back().second == lo) wrote.back().second = lo + k;
                else wrote.push_back({lo, lo + k});
            });
        }
        // (outside collect_mu: it takes pools_mu. Not a page the game's bytes are in as well: its mark, there or on its way, refuses
        // a widening's read of it)
        if (dev.index_uint8) return;
        uint64_t run = 0, len = 0;
        each_page([&](uint32_t i, uint64_t off, uint64_t k) {
            if (whole >> i & 1) {
                if (!len) run = off;
                len += k;
            } else if (len) memory_u8_patch(gpu + at + run, to + at + run, len), len = 0;
        });
        if (len) memory_u8_patch(gpu + at + run, to + at + run, len);
    });
}
bool memory_marked(uint64_t gpu, uint64_t n) {
    const uint64_t lo = (gpu + 4095) & ~4095ull, hi = (gpu + n) & ~4095ull;
    bool any = false;
    if (lo >= hi) return any;
    std::lock_guard lk(collect_mu);
    guest_chunks(lo, hi - lo, [&](uint64_t, uint64_t bytes, uint8_t*, uint64_t guest) {
        const uint32_t first = (uint32_t)(guest >> kPageShift), last = (uint32_t)((guest + bytes - 1) >> kPageShift);
        for (uint32_t p = first; p <= last; p++) any |= host->page_written(p) > 0;
        pages_unstamped(first, last, [&](uint32_t) { any = true; });
    });
    return any;
}
WrittenBack::~WrittenBack() {
    for (const auto& [lo, hi] : wrote) {
        guest_chunks(lo, hi - lo, [](uint64_t, uint64_t bytes, uint8_t* mem, uint64_t guest) {
            for (uint64_t at = 0; at < bytes; at += 4096 - ((guest + at) & 4095)) host->mark_older(mem + at);
        });
        guest_cpu_wrote(lo, hi - lo);
    }
}
// A run of a pool (offsets, in whole words) as the pass's chunks, in order: the words before its first 16-byte vector, the
// vectors 64 KB at most at a time, the words after the last; emit(offset, bytes, vectors). (gpu/vk/tests/writeback/diff_split.cpp)
template <class F> void wbd_split(uint64_t at, uint64_t size, F&& emit) {
    const uint64_t end = at + size;
    const uint64_t body = std::min<uint64_t>(end, (at + 15) & ~(uint64_t)15), body_end = std::max<uint64_t>(body, end & ~(uint64_t)15);
    if (body > at) emit(at, body - at, false);
    for (uint64_t a = body; a < body_end;) {
        const uint64_t len = std::min<uint64_t>(body_end - a, 64u << 10);
        emit(a, len, true);
        a += len;
    }
    if (end > body_end) emit(body_end, end - body_end, false);
}
// (pools_mu held) the shadow-follows-sync entries of a freed shadow dropped, before shadows_reap destroys it (a shadow made
// after may have its handle: the entries would mark that one's pages known, which never had the copy)
void shadow_synced_freed() {
    if (dead_shadows.empty() || shadow_synced.empty()) return;
    std::erase_if(shadow_synced, [](const ShadowSynced& s) {
        for (const DeadShadow& d : dead_shadows)
            if (d.buffer == s.shadow) return true;
        return false;
    });
}
// (pools_mu held) the late pages' fix: a stamp block whose shadow was freed counts for none: filled again and tied to its
// pool's shadow when a late page is next found there (a new shadow may have the freed one's handle and memory, and the
// stamps were the old one's)
void late_fix_shadows_freed() {
    if (dead_shadows.empty()) return;
    // (RX_VK_LATE_STAMPS_RECLAIM: a block let go with a shadow freed since has no history for its pool's next shadow, as
    // main's own block of it below, which no page's capture can use until it is filled again on the diff path: its kept
    // buffer destroyed)
    for (auto pit = stamp_let_go.begin(); pit != stamp_let_go.end();) {
        std::erase_if(pit->second, [](const auto& kv) {
            for (const DeadShadow& d : dead_shadows)
                if (d.buffer == kv.second.b.shadow) return stamp_dead(kv.second.b.buf, kv.second.b.alloc, kv.second.at), stamp_let_go_n--, true;
            return false;
        });
        pit = pit->second.empty() ? stamp_let_go.erase(pit) : std::next(pit);
    }
    if (stamp_blocks.empty()) return;
    for (auto& [key, b] : stamp_blocks) {
        if (!b.shadow) continue;
        for (const DeadShadow& d : dead_shadows)
            if (d.buffer == b.shadow) {
                b.shadow = VK_NULL_HANDLE, b.since = 0;
                break;
            }
    }
}
struct WbdChunk {   // (shaders/wb_diff.comp's Chunk)
    uint64_t mirror, shadow, guest;
    uint32_t count, vecs;   // (16-byte vectors when bit 0 is set, else words; bit 1: it has stamps, the late pages' fix:
                            // their address in a uint64 a chunk right after the table's chunks, which then has no observations)
};
bool wbd_observe_on() {
    static const bool on = env_on("RX_VK_WB_OBSERVE");
    return on;
}
constexpr uint64_t kWbdObserveChunks = 256u << 10; // At most 1 MiB of optional flags per table.
struct WbdObserved {
    uint64_t batches = 0, chunks = 0, changed = 0, bytes = 0, changed_bytes = 0, missing = 0, last_value = 0;
} wbd_observed;
void wbd_observe_missed(uint64_t chunks, const char* reason) {
    wbd_observed.missing += chunks;
    static unsigned said;
    if (said++ < 8) logf("vk: write-back observations unavailable: %s; ordinary write-back kept", reason);
}
// (the pass's tables, mapped, a ring: one is taken again once the submission that read it is done)
struct WbdTable {
    VkBuffer buf = VK_NULL_HANDLE;
    VmaAllocation alloc = nullptr;
    uint8_t* map = nullptr;
    VkDeviceAddress address = 0;
    uint64_t bytes = 0, value = 0;
    uint64_t observed_offset = 0;
    uint32_t observed_count = 0;
};
WbdTable wbd_tables[64];
int wbd_table_next = 0;
void wbd_observe_collect(WbdTable& t) {
    if (!t.observed_count || t.value > mem_completed) return;
    const uint64_t count = t.observed_count, offset = t.observed_offset;
    t.observed_count = 0; // Consume once, including a failed read. Never turn missing data into clean chunks.
    if (!t.value || !t.map || count > kWbdObserveChunks || offset != count * sizeof(WbdChunk) ||
        offset > t.bytes || count * sizeof(uint32_t) > t.bytes - offset ||
        !invalidate_mapped_checked(t.alloc, offset + count * sizeof(uint32_t))) {
        wbd_observe_missed(count, "result bounds or host visibility");
        return;
    }
    const auto* chunks = reinterpret_cast<const WbdChunk*>(t.map);
    const auto* flags = reinterpret_cast<const uint32_t*>(t.map + offset);
    uint64_t changed = 0, bytes = 0, changed_bytes = 0;
    for (uint64_t i = 0; i < count; ++i) {
        // (vecs 0 or 1 only: a table with the late pages' fix's stamps has no observations)
        const uint64_t size = (uint64_t)chunks[i].count * (chunks[i].vecs ? 16u : 4u);
        if (flags[i] > 1 || chunks[i].vecs > 1 || !size || size > (64u << 10)) {
            wbd_observe_missed(count, "incomplete or invalid GPU result");
            return;
        }
        bytes += size;
        if (flags[i]) ++changed, changed_bytes += size;
    }
    ++wbd_observed.batches;
    wbd_observed.chunks += count;
    wbd_observed.changed += changed;
    wbd_observed.bytes += bytes;
    wbd_observed.changed_bytes += changed_bytes; // Bytes covered by changed chunks, not exact changed-byte counts.
    wbd_observed.last_value = std::max(wbd_observed.last_value, t.value);
}
bool wbd_table_make(uint64_t bytes, WbdTable& t) {
    if (!bytes || bytes > UINT64_MAX - 65535) return false;
    const uint64_t n = std::max<uint64_t>(128u << 10, (bytes + 65535) & ~65535ull);
    void* map = nullptr;
    if (create_buffer(n, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                      true, t.buf, t.alloc, &map) && map) {
        VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
        da.buffer = t.buf;
        t.address = vkGetBufferDeviceAddress(dev.device, &da);
        if (t.address) {
            t.map = (uint8_t*)map;
            t.bytes = n;
            return true;
        }
    }
    if (t.buf) destroy_buffer(t.buf, t.alloc);
    t = {};
    return false;
}
// (stamps: the bytes after the chunks that the late pages' fix's stamp addresses take; a table with them has no observations)
WbdTable* wbd_table_get(uint64_t chunk_bytes, uint64_t stamps = 0) {
    WbdTable& t = wbd_tables[wbd_table_next];
    if (t.value > mem_completed) return nullptr;   // (still read by a submission the GPU has not done)
    wbd_observe_collect(t); // Before its input table or its trailing flags can be overwritten or freed.
    if (stamps > UINT64_MAX - chunk_bytes) return nullptr;
    const uint64_t bytes = chunk_bytes + stamps;
    const uint64_t count = chunk_bytes / sizeof(WbdChunk);
    const uint64_t extra = !stamps && wbd_observe_on() && mem_rec_value && chunk_bytes % sizeof(WbdChunk) == 0 &&
                           count <= kWbdObserveChunks ? count * sizeof(uint32_t) : 0;
    const uint64_t wanted = bytes <= UINT64_MAX - extra ? bytes + extra : bytes;
    if (t.bytes < wanted) {
        WbdTable next;
        if (wbd_table_make(wanted, next)) {
            if (t.buf) destroy_buffer(t.buf, t.alloc);
            t = next;
        } else if (t.bytes < bytes) {
            // Optional growth failed. Keep an existing input table when it fits; otherwise retry the ordinary
            // size after releasing the retired old buffer, as the old growth path did.
            const bool retry = t.buf || wanted != bytes;
            if (t.buf) destroy_buffer(t.buf, t.alloc);
            t = {};
            if (!retry || !wbd_table_make(bytes, t)) return nullptr;
        }
    }
    wbd_table_next = (wbd_table_next + 1) % 64;
    t.value = mem_rec_value;
    return &t;
}
VkDeviceAddress wbd_observe_begin(WbdTable& t, uint64_t count) {
    if (!wbd_observe_on()) return 0;
    const uint64_t offset = count * sizeof(WbdChunk);
    if (!count || count > kWbdObserveChunks || !t.value || !t.map || !t.address ||
        offset > t.bytes || count * sizeof(uint32_t) > t.bytes - offset || t.address > UINT64_MAX - offset) {
        wbd_observe_missed(count, "result capacity");
        return 0;
    }
    // Sentinel detects missing stores too. Input and results share this slot's existing allocation and lifetime.
    memset(t.map + offset, 0xff, (size_t)count * sizeof(uint32_t));
    if (!flush_mapped_checked(t.alloc, offset + count * sizeof(uint32_t))) {
        wbd_observe_missed(count, "host flush");
        return 0;
    }
    t.observed_offset = offset;
    t.observed_count = (uint32_t)count;
    return t.address + offset;
}

void memory_end_submission(VkCommandBuffer cmd, uint64_t part) {
    std::lock_guard lk(pools_mu);
    span_memo_flush(true);
    late_fix_shadows_freed();
    late_fix_reap();
    late_fix_emit();   // (the late pages' fix: the stamps' new blocks filled before this write-back stamps them)
    {   // (every 600 submissions: how the mirror syncs' dirty pages were read)
        static int64_t n, l_live, l_cap;
        if (++n % 600 == 0) {
            wb_learn_report();
            if (wb_skips_log()) wb_skips_report();
            static int64_t l_old;
            logf("vk: mirror syncs (600 submits): %lld dirty pages from their submits' captures, %lld from earlier ones', "
                 "%lld from guest memory as it was at the replay; %zu captures kept; %lld pages the GPU wrote copied over "
                 "(%lld live); %lld kept for the GPU (RX_VK_PROTECT_BARE)", (long long)(st_sync_cap_pages - l_cap),
                 (long long)(st_sync_old_pages - l_old), (long long)(st_sync_live_pages - l_live), cap_bufs.size(),
                 (long long)st_sync_gpu_pages, (long long)st_sync_gpu_live, (long long)st_prot_kept.load());
            l_cap = st_sync_cap_pages, l_live = st_sync_live_pages, l_old = st_sync_old_pages;
            msync_pass_report();   // (RX_VK_MSYNC_PASS: how its dispatches went)
            if (shadow_bytes || st_wbd_runs) {
                // (longshot) how much of the shadows holds anything: the pages they know, and the 1 MB parts with any page known,
                // which is what shadows made of parts would take (each is the whole pool now)
                uint64_t known_pages = 0, parts = 0;
                for (const auto& [lo, sp] : imported) {
                    if (!sp.shadow) continue;
                    uint64_t part_bits = 0;   // (256 pages a 1 MB part: 4 words of the bitmap)
                    for (size_t w = 0; w < sp.shadow_known.size(); w++) {
                        known_pages += (uint64_t)__builtin_popcountll(sp.shadow_known[w]);
                        part_bits |= sp.shadow_known[w];
                        if ((w & 3) == 3 || w + 1 == sp.shadow_known.size()) parts += part_bits != 0, part_bits = 0;
                    }
                }
                logf("vk: write-back diff (600 submits): %lld runs, %.1f MB compared; %lld pages read into the shadows; %llu MB of shadows "
                     "(%llu MB of pages known, in %llu MB of 1 MB parts); pages the shadows knew that the CPU wrote: %lld in captures, %lld "
                     "only in the collection, %lld only by the replay itself; sparse shadows' binds %lld (%lld blocks, %.1f ms)",
                     (long long)st_wbd_runs, st_wbd_bytes / 1048576.0, (long long)st_wbd_fill_pages, (unsigned long long)(shadow_bytes >> 20),
                     (unsigned long long)(known_pages * 4096 >> 20), (unsigned long long)parts,
                     (long long)st_wbd_known_game, (long long)st_wbd_known_collected, (long long)st_wbd_known_replay,
                     (long long)st_shadow_bind_calls, (long long)st_shadow_bind_blocks, st_shadow_bind_ms);
            }
            st_wbd_runs = st_wbd_bytes = st_wbd_fill_pages = 0;
            st_wbd_known_game = st_wbd_known_collected = st_wbd_known_replay = 0;
            if (wbd_observe_on()) {
                logf("vk: write-back observations (completed since last report): %llu batches, %llu chunks, %llu changed; "
                     "%.1f MB compared, %.1f MB covered by changed chunks; %llu unavailable chunks; last completed value %llu",
                     (unsigned long long)wbd_observed.batches, (unsigned long long)wbd_observed.chunks,
                     (unsigned long long)wbd_observed.changed, wbd_observed.bytes / 1048576.0,
                     wbd_observed.changed_bytes / 1048576.0, (unsigned long long)wbd_observed.missing,
                     (unsigned long long)wbd_observed.last_value);
                wbd_observed = {};
            }
            std::vector<std::pair<int64_t, uint64_t>> top;
            for (const auto& [lo, k] : live_by_pool) top.push_back({k, lo});
            std::sort(top.rbegin(), top.rend());
            std::string s;
            for (size_t i = 0; i < top.size() && i < 8; i++) {
                const auto it = imported.find(top[i].second);
                char b[160];
                bool captured = false;
                {
                    std::lock_guard ck(cap_ranges_mu);
                    for (const auto& r : cap_ranges) captured |= top[i].second >= r.first && top[i].second < r.second;
                }
                snprintf(b, sizeof b, " %#llx (%llu MB%s, state %d): %lld;", (unsigned long long)top[i].second,
                         it != imported.end() ? (unsigned long long)((it->second.hi - it->second.lo) >> 20) : 0ull,
                         captured ? ", captured" : ", NOT captured", it != imported.end() ? (int)it->second.mstate : -1,
                         (long long)top[i].first);
                s += b;
            }
            logf("vk:   read live, by pool:%s", s.c_str());
            live_by_pool.clear();
            // (and the bindings the GPU read in guest memory itself: pools with no mirror yet, or none (state 9: bound
            // outside a recording))
            std::vector<std::pair<int64_t, uint64_t>> dtop;
            for (const auto& [lo, e] : direct_by_pool) dtop.push_back({e.first, lo});
            std::sort(dtop.rbegin(), dtop.rend());
            std::string ds;
            for (size_t i = 0; i < dtop.size() && i < 8; i++) {
                const auto it = imported.find(dtop[i].second);
                char b[160];
                snprintf(b, sizeof b, " %#llx (%llu MB, state %d): %lld binds, %.0f MB;", (unsigned long long)dtop[i].second,
                         it != imported.end() ? (unsigned long long)((it->second.hi - it->second.lo) >> 20) : 0ull,
                         direct_by_pool[dtop[i].second].second, (long long)dtop[i].first,
                         direct_bytes_by_pool[dtop[i].second] / 1048576.0);
                ds += b;
            }
            if (!dtop.empty()) {
                double all = 0;
                for (const auto& [lo, bytes] : direct_bytes_by_pool) all += (double)bytes;
                logf("vk:   bound in guest memory, by pool (the GPU reads these over PCIe; binds and the bytes of their ranges over these 600 submits, "
                     "%.1f MB in all, a range counted once a submit): %s", all / 1048576.0, ds.c_str());
            }
            direct_by_pool.clear(), direct_bytes_by_pool.clear();
        }
    }
    static const bool no_writeback = env_on("RX_VK_NO_WRITEBACK");   // (an experiment: none)
    if (no_writeback) {
        if (!dev.index_uint8)
            for (const auto& w : writebacks) w.pool->u8_hide(w.pool->lo + w.lo, w.pool->lo + w.hi);
        writebacks.clear();
    }
    if (!writebacks.empty()) {
        // per pool, the ranges merged, one copy each (mirror -> the guest's pool)
        std::sort(writebacks.begin(), writebacks.end(), [](const WriteBack& a, const WriteBack& b) {
            return a.pool != b.pool ? a.pool < b.pool : a.lo < b.lo;
        });
        GprofSpan gp(cmd, "wb copies (mirror -> guest memory, with its two barriers)");   // (RX_VK_PASS_TIMING)
        gp.items = 0;
        transfer_barrier(cmd);
        const int wb_fast_mode = wb_cpu_words_fast_mode();
        static thread_local std::vector<VkBufferCopy> runs_tls;
        std::vector<VkBufferCopy> runs_local;
        std::vector<VkBufferCopy>& runs = wb_fast_mode != wb_cpu_words_fast::kOff ? runs_tls : runs_local;
        // (the write-back's diff: the runs of pools with a shadow, as chunks of 64 KB at most, for one pass after the loop)
        const bool diff = wb_diff_on() && wbd_pipe_ready();
        if (diff) shadows_forget_written(), shadow_synced_freed(), shadows_reap(), shadows_check_room(), late_fix_shadows_freed(), shadow_synced_known();
        static thread_local std::vector<WbdChunk> chunks;
        struct ChunkSrc { Pool* p; uint64_t at, len; };
        static thread_local std::vector<ChunkSrc> chunk_src;   // (for the whole copy, when no table is free)
        static thread_local std::vector<uint64_t> chunk_stamps;   // (the late pages' fix: a chunk's stamps, or 0)
        bool any_stamps = false;
        static thread_local std::vector<VkBufferCopy> fills, odd;
        chunks.clear(), chunk_src.clear(), chunk_stamps.clear();
        bool filled = false;
        for (size_t i = 0; i < writebacks.size();) {
            Pool* p = writebacks[i].pool;
            runs.clear();
            for (; i < writebacks.size() && writebacks[i].pool == p; i++) {
                const WriteBack& w = writebacks[i];
                if (!runs.empty() && w.lo <= runs.back().srcOffset + runs.back().size)
                    runs.back().size = std::max(runs.back().size, w.hi - runs.back().srcOffset);
                else
                    runs.push_back({w.lo, w.lo, w.hi - w.lo});
            }
            cut_cpu_words(*p, runs);
            if (p->sparse) {   // (longshot: never from a sparse mirror's block with no memory, which reads 0. A written binding
                               // that ran past every game pool into one, served from the mirror, has its part there dropped)
                const uint64_t sb = sparse_block(*p);
                const auto has = [&](uint64_t o) { return o / sb < p->has.size() && block_has(*p, (size_t)(o / sb)); };
                const bool fast_all = wb_fast_mode != wb_cpu_words_fast::kOff &&
                                      wb_cpu_words_fast::sparse_all_present(runs, sb, has);
                if (!(wb_fast_mode == wb_cpu_words_fast::kOn && fast_all)) {
                    static thread_local std::vector<sparse_mirror::Copy> in_tls;
                    std::vector<sparse_mirror::Copy> in_local;
                    std::vector<sparse_mirror::Copy>& in = wb_fast_mode != wb_cpu_words_fast::kOff ? in_tls : in_local;
                    in.clear();
                    for (const VkBufferCopy& r : runs) in.push_back({r.srcOffset, r.dstOffset, r.size});
                    const std::vector<sparse_mirror::Copy> out = sparse_mirror::clip(in, sb, has, has);
                    uint64_t before = 0, after = 0;
                    for (const auto& c : in) before += c.size;
                    for (const auto& c : out) after += c.size;
                    if (wb_fast_mode == wb_cpu_words_fast::kCheck) {
                        if (fast_all) st_cw_fast.sparse_skips.fetch_add(1, std::memory_order_relaxed);
                        if (fast_all != (after == before)) {
                            st_cw_fast.mismatches.fetch_add(1, std::memory_order_relaxed);
                            logf("vk: wb_cpu_words_fast sparse_all_present MISMATCH pool %#llx: fast_all=%d before=%llu after=%llu",
                                 (unsigned long long)p->lo, fast_all ? 1 : 0, (unsigned long long)before, (unsigned long long)after);
                        }
                    }
                    if (after != before) {
                        // (expected where those blocks are all outside every game pool, a binding served from the mirror past a
                        // pool's end: nothing of the game's there. Told only where a game pool is: not expected)
                        bool in_pool = false;
                        for (const auto& c : in)
                            if (!sparse_gaps_outside_pools(*p, c.src, c.size)) {
                                in_pool = true;
                                break;
                            }
                        static int logged;
                        if (in_pool && logged++ < 8)
                            logf("vk: sparse mirror of pool %#llx: %llu bytes of a write-back reached blocks with no memory where a game "
                                 "pool is: left out", (unsigned long long)p->lo, (unsigned long long)(before - after));
                        runs.clear();
                        for (const auto& c : out) runs.push_back({c.src, c.dst, c.size});
                    }
                }
            }
            if (runs.empty()) continue;
            // Only the final, clipped write-backs make guest memory current, and only when they complete.
            if (!p->u8_hidden.empty()) {
                const auto live = imported.find(p->lo);
                const bool replaced = live == imported.end() || &live->second != p;
                for (const auto& r : runs) {
                    const uint64_t a = p->lo + r.dstOffset, z = a + r.size;
                    if (replaced)
                        for (auto& [lo, q] : imported)
                            if (lo < z && q.hi > a && !q.u8_hidden.empty()) q.u8_written_back(*p, a, z);
                    if (p->u8_reveal(a, z)) memory_u8_writes_note(a, r.size);
                }
            }
            checkpoint_mark(cmd, p->lo, 'b');
            uint64_t run_bytes = 0;
            for (const VkBufferCopy& r : runs) run_bytes += r.size;
            if (diff && !p->shadow && (run_bytes >= (256u << 10) || late_shadow_wanted(p->lo))) {   // (or one the late pages' fix wants)
                // (a pool whose write-back is worth one, as VRAM allows; wanted stays after VRAM takes it, for shadows_check_room)
                p->shadow_wanted = true;
                shadow_make(*p);
            }
            if (diff && p->shadow && p->address && p->mirror) {
                VkDeviceAddress mirror_address = 0;
                if (wb_fast_mode != wb_cpu_words_fast::kOff) {
                    if (p->mirror == p->cached_mirror_buf && p->cached_mirror_address) {
                        mirror_address = p->cached_mirror_address;
                        if (wb_fast_mode == wb_cpu_words_fast::kCheck)
                            st_cw_fast.addr_hits.fetch_add(1, std::memory_order_relaxed);
                    } else {
                        VkBufferDeviceAddressInfo mda{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
                        mda.buffer = p->mirror;
                        mirror_address = vkGetBufferDeviceAddress(dev.device, &mda);
                        p->cached_mirror_buf = p->mirror;
                        p->cached_mirror_address = mirror_address;
                    }
                    if (wb_fast_mode == wb_cpu_words_fast::kCheck) {
                        VkBufferDeviceAddressInfo mda{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
                        mda.buffer = p->mirror;
                        const VkDeviceAddress actual = vkGetBufferDeviceAddress(dev.device, &mda);
                        if (mirror_address != actual) {
                            st_cw_fast.mismatches.fetch_add(1, std::memory_order_relaxed);
                            logf("vk: wb_cpu_words_fast mirror_address MISMATCH pool %#llx: cached=%#llx actual=%#llx",
                                 (unsigned long long)p->lo, (unsigned long long)mirror_address, (unsigned long long)actual);
                            mirror_address = actual;
                        }
                    }
                } else {
                    VkBufferDeviceAddressInfo mda{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
                    mda.buffer = p->mirror;
                    mirror_address = vkGetBufferDeviceAddress(dev.device, &mda);
                }
                // (a run not in whole words, as a copy of the game's may be: copied whole, its pages then unknown to the shadow. And a
                // run a sparse shadow has no memory for all of, past its room: RX_VK_SHADOW_SPARSE, shadow_bind)
                shadow_bind(*p, runs);
                const auto whole_run = [&](const VkBufferCopy& r) {
                    return ((r.dstOffset | r.size) & 3) || !shadow_covers(*p, r.dstOffset, r.size);
                };
                odd.clear();
                for (const VkBufferCopy& r : runs)
                    if (whole_run(r)) odd.push_back(r);
                // the pages of the runs the shadow does not know: from guest memory, whole, first
                fills.clear();
                const uint64_t pool_n = p->hi - p->lo;
                for (const VkBufferCopy& r : runs)
                    for (uint64_t pg = r.dstOffset >> kPageShift; !whole_run(r) && pg <= (r.dstOffset + r.size - 1) >> kPageShift; pg++) {
                        uint64_t& bits = p->shadow_known[pg >> 6];
                        if (bits & (1ull << (pg & 63))) continue;
                        bits |= 1ull << (pg & 63);
                        const uint64_t at = pg << kPageShift, len = std::min<uint64_t>(4096, pool_n - at);
                        if (!fills.empty() && fills.back().srcOffset + fills.back().size == at)
                            fills.back().size += len;
                        else
                            fills.push_back({at, at, len});
                        st_wbd_fill_pages++;
                    }
                if (!fills.empty()) {
                    vkCmdCopyBuffer(cmd, p->buffer, p->shadow, (uint32_t)fills.size(), fills.data());
                    filled = true;
                }
                if (!odd.empty()) {
                    vkCmdCopyBuffer(cmd, p->mirror, p->buffer, (uint32_t)odd.size(), odd.data());
                    for (const VkBufferCopy& r : odd) shadow_forget(*p, r.dstOffset, r.size);
                }
                // (the late pages' fix: chunks cut at its 64 KB stamp blocks; and at the ones let go idle, which come back
                // at their pages' first diff write-back, RX_VK_LATE_STAMPS_RECLAIM's stamp_come_back)
                const bool back = late_stamps_reclaim_on() && stamp_let_go.count(p->lo);
                const bool stamped = back || stamps_in(*p);
                for (const VkBufferCopy& r : runs) {
                    if (whole_run(r)) {
                        wb_kind_note(WB_WHOLE, p->lo + r.dstOffset, p->lo + r.dstOffset + r.size, mem_rec_value);
                        late_snap_whole(cmd, *p, r.dstOffset, r.size);   // (copied whole above, with the odd ones)
                        continue;
                    }
                    wb_kind_note(WB_DIFF, p->lo + r.dstOffset, p->lo + r.dstOffset + r.size, mem_rec_value);
                    wbd_split(r.dstOffset, r.size, [&](uint64_t at, uint64_t len, bool vecs) {
                        while (len) {
                            uint64_t piece = len, st = 0;
                            if (stamped) {
                                const uint64_t g = p->lo + at;
                                piece = std::min<uint64_t>(len, (((g >> kStampShift) + 1) << kStampShift) - g);
                                st = stamp_address(*p, g, true);   // (dates the block: stamp_blocks_reclaim)
                                if (!st && back) st = stamp_come_back(*p, g);   // (as it was: no fill)
                            }
                            chunks.push_back({mirror_address + at, p->shadow_address + at, p->address + at,
                                              (uint32_t)(piece / (vecs ? 16 : 4)), (vecs ? 1u : 0u) | (st ? 2u : 0u)});
                            chunk_src.push_back({p, at, piece});
                            chunk_stamps.push_back(st);
                            any_stamps |= st != 0;
                            at += piece, len -= piece;
                        }
                    });
                }
                st_wbd_runs += (int64_t)runs.size(), st_wbd_bytes += (int64_t)run_bytes;
            } else {
                vkCmdCopyBuffer(cmd, p->mirror, p->buffer, (uint32_t)runs.size(), runs.data());
                for (const VkBufferCopy& r : runs) {
                    wb_kind_note(WB_WHOLE, p->lo + r.dstOffset, p->lo + r.dstOffset + r.size, mem_rec_value);
                    late_snap_whole(cmd, *p, r.dstOffset, r.size);
                }
            }
            for (const VkBufferCopy& r : runs) st_wb_bytes += (int64_t)r.size, gp.bytes += r.size;
            gp.items += (int)runs.size();
            for (const VkBufferCopy& r : runs) wb_pages_note(p->lo + r.dstOffset, p->lo + r.dstOffset + r.size, mem_rec_value, part);   // (EvilBoyce)
            {   // (longshot) RX_VK_LOG_WRITEBACK=1: the pools written back the most, every 600 write-back submissions
                static const bool log_wb = env_on("RX_VK_LOG_WRITEBACK");
                if (log_wb) {
                    static std::unordered_map<uint64_t, std::pair<uint64_t, uint64_t>> by_pool;   // lo -> bytes, runs
                    static int64_t subs;
                    auto& e = by_pool[p->lo];
                    for (const VkBufferCopy& r : runs) e.first += r.size;
                    e.second += runs.size();
                    if (i == writebacks.size() && ++subs % 600 == 0) {
                        std::vector<std::pair<uint64_t, std::pair<uint64_t, uint64_t>>> v(by_pool.begin(), by_pool.end());
                        std::sort(v.begin(), v.end(), [](const auto& a, const auto& b) { return a.second.first > b.second.first; });
                        std::string s;
                        for (size_t k = 0; k < v.size() && k < 8; k++) {
                            char b[120];
                            const auto it = imported.find(v[k].first);
                            snprintf(b, sizeof b, " %#llx (%llu MB pool): %.1f MB in %.0f runs;", (unsigned long long)v[k].first,
                                     it != imported.end() ? (unsigned long long)((it->second.hi - it->second.lo) >> 20) : 0ull,
                                     v[k].second.first / 600.0 / 1048576.0, v[k].second.second / 600.0);
                            s += b;
                        }
                        logf("vk: write-back a submission, by pool:%s", s.c_str());
                        by_pool.clear();
                    }
                }
            }
        }
        if (!chunks.empty()) {
            WbdTable* t = wbd_table_get(chunks.size() * sizeof(WbdChunk), any_stamps ? chunks.size() * sizeof(uint64_t) : 0);
            if (!t) {   // (no table free: the whole copies, the shadows forgotten for those pages)
                if (wbd_observe_on()) wbd_observe_missed(chunks.size(), "chunk table busy or unavailable");
                for (const ChunkSrc& c : chunk_src) {
                    const VkBufferCopy r{c.at, c.at, c.len};
                    vkCmdCopyBuffer(cmd, c.p->mirror, c.p->buffer, 1, &r);
                    shadow_forget(*c.p, c.at, c.len);
                    wb_kind_note(WB_WHOLE, c.p->lo + c.at, c.p->lo + c.at + c.len, mem_rec_value);
                    late_snap_whole(cmd, *c.p, c.at, c.len);
                }
                static int logged;
                if (logged++ < 8) logf("vk: write-back diff: no chunk table free (%zu chunks): this one copied whole", chunks.size());
            }
            if (filled) transfer_barrier(cmd);   // (the shadows' pages from guest memory before the pass reads them)
            if (t) {
                memcpy(t->map, chunks.data(), chunks.size() * sizeof(WbdChunk));
                if (any_stamps) {   // (the stamps' addresses after the chunks: shaders/wb_diff.comp reads them there)
                    if (wbd_observe_on()) wbd_observe_missed(chunks.size(), "a table with stamps");
                    memcpy(t->map + chunks.size() * sizeof(WbdChunk), chunk_stamps.data(), chunks.size() * sizeof(uint64_t));
                }
                const VkDeviceAddress observations = any_stamps ? 0 : wbd_observe_begin(*t, chunks.size());
                if (!observations) flush_mapped(t->alloc, chunks.size() * (sizeof(WbdChunk) + (any_stamps ? sizeof(uint64_t) : 0)));
                GprofSpan gd(cmd, "wb diff (mirror -> guest memory where it differs from the shadow)");
                gd.items = (int)chunks.size();
                vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, wbd_pipe.pipe);
                const struct { uint64_t table; uint32_t count, pad; uint64_t observations; }
                    pc{t->address, (uint32_t)chunks.size(), (uint32_t)mem_rec_value, observations};
                vkCmdPushConstants(cmd, wbd_pipe.layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
                const uint32_t n = (uint32_t)chunks.size();
                // (its own marker: without one a fault in it reads as the last pool's copy, "write-back of pool", in the
                // device-lost logs)
                checkpoint_mark(cmd, n, 'w');
                vkCmdDispatch(cmd, std::min<uint32_t>(n, 65535u), (n + 65534u) / 65535u, 1);
                if (observations) {
                    VkMemoryBarrier2 barrier{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
                    barrier.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
                    barrier.srcAccessMask = VK_ACCESS_2_SHADER_WRITE_BIT;
                    barrier.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
                    barrier.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
                    VkDependencyInfo dependency{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
                    dependency.memoryBarrierCount = 1;
                    dependency.pMemoryBarriers = &barrier;
                    vkCmdPipelineBarrier2(cmd, &dependency);
                }
            }
        }
        transfer_barrier(cmd);
        writebacks.clear();
    }
    // (what this submission synced is current as of now: the GPU's own writes, stamped while it was recorded, are
    // in the mirror and written back; CPU writes collected at the next submission get a newer generation)
    for (Pool* p : mirror_synced) p->synced_gen = gen_now;
    mirror_synced.clear();
    mirror_upload = false;
    update_bind_stamp_fast();
}

// ---- (longshot) The mirror syncs' pages from the captures by a compute pass (RX_VK_MSYNC_PASS, on unless set off) ----
// A capture's buffer is host-cached system memory (create_buffer_cached), and a mirror sync copied its pages into the mirror as
// copy regions, one or a few pages each (append_capture_copy joins only the contiguous ones): the GPU reads each region over
// PCIe after the one before. The write-back diff's pass (shaders/wb_diff.comp) is a copy when its shadow is the destination
// itself: it reads the source, compares it with the destination, and writes it there where they differ (twice, the same
// address). So the regions go as its chunks, one workgroup a chunk, and a sync's chunks in one dispatch where their copies
// were. No barrier between the chunks: the copies had
// none either (each page of a mirror comes from one place in a sync), and the full barrier that ends the uploads
// (texture_uploads_recorded) waits for all commands, the dispatch's too; a sparse mirror's fill before it in the same uploads
// ends with one (sparse_grow_all: the copies' barrier orders copies only). The tables are blocks of host memory, each table on
// cache atoms of its own (msync_block_get), a block taken again once the submission that last read it is done; a sync whose
// table finds no room goes as the copies, as before. (Not the write-back diff's own ring, wbd_table_get: one table of 128 KB
// or more a dispatch there, and a serial replay makes about 30 of these dispatches a frame, so its 64 tables could all be in
// flight; a write-back that finds none copies whole and forgets its shadows.)
std::vector<WbdChunk> msync_chunks;   // (pools_mu)
struct MsyncCopy {
    VkBuffer src, dst;
    std::vector<VkBufferCopy> rs;
};
std::vector<MsyncCopy> msync_copies;   // (the same, as copies: for a sync whose table finds no room)
int64_t st_msync_dispatches = 0, st_msync_chunks = 0, st_msync_fallbacks = 0;
struct MsyncBlock {
    VkBuffer buf = VK_NULL_HANDLE;
    VmaAllocation alloc = nullptr;
    uint8_t* map = nullptr;
    VkDeviceAddress address = 0;
    uint64_t value = 0, fill = 0;
};
constexpr int kMsyncBlocks = 16;
constexpr uint64_t kMsyncBlockBytes = 256u << 10;   // (8192 chunks: a frame's presync took about 1,300 in the Market)
MsyncBlock msync_blocks[kMsyncBlocks];
int msync_block_cur = -1;

/// (pools_mu held) Room for a table of `bytes`, from offset `at`: in the current block, or in the next one once the GPU is
/// done with it. Each table starts on a cache atom of its own (nonCoherentAtomSize), as staging's slices do: a block's
/// memory need not be coherent, a flush covers whole atoms (vkFlushMappedMemoryRanges), and a dispatch already submitted
/// may still be reading the table before it in the block. (An atom of the block is one of its memory: VMA starts the
/// allocations of a non-coherent memory type on an atom.)
MsyncBlock* msync_block_get(uint64_t bytes, uint64_t& at) {
    if (bytes > kMsyncBlockBytes) return nullptr;
    const uint64_t align = std::max<uint64_t>(sizeof(WbdChunk), dev.props.limits.nonCoherentAtomSize);
    if (msync_block_cur >= 0) {
        MsyncBlock& b = msync_blocks[msync_block_cur];
        const uint64_t start = (b.fill + align - 1) & ~(align - 1);
        if (b.map && start + bytes <= kMsyncBlockBytes) {
            b.fill = start + bytes;
            b.value = std::max(b.value, mem_rec_value);
            at = start;
            return &b;
        }
    }
    const int next = (msync_block_cur + 1) % kMsyncBlocks;
    MsyncBlock& b = msync_blocks[next];
    if (b.map && b.value > mem_completed) return nullptr;   // (still read by a submission the GPU has not done)
    if (!b.map) {
        void* map = nullptr;
        if (!create_buffer(kMsyncBlockBytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT, true,
                           b.buf, b.alloc, &map) || !map) {
            if (b.buf) destroy_buffer(b.buf, b.alloc);
            b = {};
            return nullptr;
        }
        VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
        da.buffer = b.buf;
        b.address = vkGetBufferDeviceAddress(dev.device, &da);
        if (!b.address) {
            destroy_buffer(b.buf, b.alloc);
            b = {};
            return nullptr;
        }
        b.map = (uint8_t*)map;
    }
    msync_block_cur = next;
    b.fill = bytes;
    b.value = mem_rec_value;
    at = 0;
    return &b;
}

/// (pools_mu held) A capture buffer's runs into p's mirror (offsets: the buffer's, the pool's) as the pass's chunks, for
/// msync_pass_flush; false: none taken, the caller copies them (no pass, or a run not in whole words)
bool msync_pass_add(Pool& p, VkBuffer buf, const std::vector<VkBufferCopy>& rs) {
    if (rs.empty() || !p.mirror || !buf || !wbd_pipe_ready()) return false;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = buf;
    const VkDeviceAddress src = vkGetBufferDeviceAddress(dev.device, &da);
    da.buffer = p.mirror;
    const VkDeviceAddress dst = vkGetBufferDeviceAddress(dev.device, &da);
    if (!src || !dst) return false;
    for (const VkBufferCopy& r : rs)
        if (!r.size || ((src + r.srcOffset) | (dst + r.dstOffset) | r.size) & 3) return false;
    for (const VkBufferCopy& r : rs) {
        const uint64_t s = src + r.srcOffset, d = dst + r.dstOffset;
        if ((s ^ d) & 15) {   // (not alike within 16 bytes: words, 64 KB a chunk)
            for (uint64_t at = 0; at < r.size; at += 64u << 10) {
                const uint64_t len = std::min<uint64_t>(r.size - at, 64u << 10);
                msync_chunks.push_back({s + at, d + at, d + at, (uint32_t)(len / 4), 0u});
            }
            continue;
        }
        wbd_split(d, r.size, [&](uint64_t a, uint64_t len, bool vecs) {   // (source, shadow, destination: the shadow is the destination)
            msync_chunks.push_back({s + (a - d), a, a, (uint32_t)(len / (vecs ? 16 : 4)), vecs ? 1u : 0u});
        });
    }
    msync_copies.push_back({buf, p.mirror, rs});
    return true;
}

/// (pools_mu held) The chunks taken since as one dispatch in the upload command buffer, or as their copies when no table has room
void msync_pass_flush() {
#ifdef TRACY_ENABLE
    HT_SCOPE("msync_pass_flush");
#endif
    if (msync_chunks.empty()) {
        msync_copies.clear();
        return;
    }
    VkCommandBuffer cmd = upload_command_buffer();
    const uint64_t bytes = msync_chunks.size() * sizeof(WbdChunk);
    uint64_t at = 0;
    MsyncBlock* b = msync_block_get(bytes, at);
    if (!b) {
        for (const MsyncCopy& c : msync_copies) {
            GprofSpan gp(cmd, "msync copies (CPU pages from a capture -> mirror)");
            gp.items = (int)c.rs.size();
            vkCmdCopyBuffer(cmd, c.src, c.dst, (uint32_t)c.rs.size(), c.rs.data());
            for (const VkBufferCopy& r : c.rs) gp.bytes += r.size;
        }
        st_msync_fallbacks++;
        static int logged;
        if (logged++ < 8)
            logf("vk: mirror syncs' pass: no table room for %zu chunks: this sync as copies", msync_chunks.size());
    } else {
        memcpy(b->map + at, msync_chunks.data(), bytes);
        flush_mapped_range(b->alloc, at, bytes);
        const uint32_t n = (uint32_t)msync_chunks.size();
        GprofSpan gp(cmd, "msync pass (CPU pages from a capture -> mirror, one dispatch)");
        gp.items = (int)n;
        for (const WbdChunk& c : msync_chunks) gp.bytes += (uint64_t)c.count * (c.vecs ? 16 : 4);
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, wbd_pipe.pipe);
        const struct { uint64_t table; uint32_t count, pad; uint64_t observations; } pc{b->address + at, n, 0, 0};   // (no stamps, no observations)
        vkCmdPushConstants(cmd, wbd_pipe.layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        // (a checkpoint of its own, as the write-back diff's: else a fault in it would read in a device-lost report as
        // whatever was marked before it)
        checkpoint_mark(cmd, n, 's');
        vkCmdDispatch(cmd, std::min<uint32_t>(n, 65535u), (n + 65534u) / 65535u, 1);
        st_msync_dispatches++, st_msync_chunks += (int64_t)n;
    }
    msync_chunks.clear();
    msync_copies.clear();
}

/// (pools_mu held, every 600 submissions: memory_end_submission) How the pass's dispatches went
void msync_pass_report() {
    if (!msync_pass_on()) return;
    logf("vk: mirror syncs' pass (600 submits): %lld dispatches, %lld chunks; %lld syncs as copies (no table room)",
         (long long)st_msync_dispatches, (long long)st_msync_chunks, (long long)st_msync_fallbacks);
    st_msync_dispatches = st_msync_chunks = st_msync_fallbacks = 0;
}

void memory_stats(int64_t* mirrors, uint64_t* mirror_mb, int64_t* sync_bytes, int64_t* sync_copies, int64_t* wb_bytes) {
    *mirrors = st_mirrors, *mirror_mb = mirror_bytes >> 20, *sync_bytes = st_sync_bytes, *sync_copies = st_sync_copies;
    *wb_bytes = st_wb_bytes;
}
/// (frame overlap, vk_replay.cpp: counters) the mirror syncs' dirty pages so far that came from the capture taken last, and
/// those copied from guest memory as it was at the replay (mirror_sync)
void memory_sync_sources(int64_t* capture, int64_t* live) { *capture = st_sync_cap_pages, *live = st_sync_live_pages; }
/// (the same) The capture the next memory_take_capture takes, looked at and left: its pages (written since the capture before
/// it) and how many pools they lie in (pages in no imported pool count as one more)
void memory_capture_peek(int64_t* pages, int64_t* pools) {
    static thread_local std::vector<uint32_t> pg;
    pg.clear();
    {
        std::lock_guard lk(cap_mu);
        if (!captures.empty()) pg = captures.front()->pages;
    }
    *pages = (int64_t)pg.size(), *pools = 0;
    if (pg.empty()) return;
    std::lock_guard lk(pools_mu);
    static thread_local std::vector<uint64_t> seen;
    seen.clear();
    uint64_t lo = 1, hi = 0;
    for (uint32_t page : pg) {
        const uint64_t g = (uint64_t)page << kPageShift;
        if (g >= lo && g < hi) continue;
        uint64_t key = 0;
        lo = 1, hi = 0;
        auto it = imported.upper_bound(g);
        if (it != imported.begin() && (--it, g >= it->second.lo && g < it->second.hi)) key = lo = it->second.lo, hi = it->second.hi;
        if (std::find(seen.begin(), seen.end(), key) == seen.end()) seen.push_back(key);
    }
    *pools = (int64_t)seen.size();
}
/// (macOS) The refused imports, with the frame statistics (every `frames` presents): how many ranges are remembered, and since
/// the last report how many were refused, asked again after their backing changed, and held a frame (each range once a
/// frame, however many bindings asked). Nothing when nothing changed. Elsewhere import_holds' timed holds stand (no report)
void memory_import_refusal_report(double frames) {
#if defined(__APPLE__)
    static int64_t l_refused, l_retried, l_held, l_frames;
    std::lock_guard lk(import_holds_mu);
    const ImportRefusals& r = import_refusals;
    if (r.refused == l_refused && r.retried == l_retried && r.held == l_held && r.rows.empty()) return;
    uint64_t bytes = 0;
    for (const auto& [range, row] : r.rows) (void)row, bytes += range.second - range.first;
    logf("vk: imports refused: %zu ranges remembered (%llu MB); since the last report %lld refused, %lld asked again after "
         "their backing changed; a frame: %.1f ranges held, %.1f bindings answered from memory", r.rows.size(),
         (unsigned long long)(bytes >> 20), (long long)(r.refused - l_refused), (long long)(r.retried - l_retried),
         (r.held_frames - l_frames) / frames, (r.held - l_held) / frames);
    l_refused = r.refused, l_retried = r.retried, l_held = r.held, l_frames = r.held_frames;
#else
    (void)frames;
#endif
}
bool memory_mirrors_on() { return mirror_on(); }
} // namespace mkwvk
