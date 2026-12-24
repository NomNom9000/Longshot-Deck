// A write of the replay's into a page of guest memory the game's threads may be writing too (vk_memory.cpp memory_publish).
// gpu/vk/tests/writeback/guarded_write.cpp
#pragma once
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace guarded_write {

// Each 16 bytes go in by one compare-and-swap against the bytes read before (`was`): a store of the game's since then makes it
// fail and stays, whenever its thread runs. A compare and a store after it are two steps, and a thread paused between them for
// milliseconds puts its bytes over whatever the game wrote meanwhile.
// (__sync, not std::atomic_ref: for 16 bytes that calls libatomic, which may take a lock the game's stores do not. x86's
// instruction is asked for here, function by function: the renderer is built without -mcx16. And put() and take_out(), a page a
// call, are never inlined: clang 18 puts them into a caller that does not ask for it, and calls libatomic there. Only they use
// the others)
#if defined(__x86_64__)
#define GUARDED_WRITE_FN __attribute__((target("cx16")))
#define GUARDED_WRITE_PAGE __attribute__((target("cx16"), noinline))
#else
#define GUARDED_WRITE_FN
#define GUARDED_WRITE_PAGE
#endif
#if defined(__x86_64__) || defined(__aarch64__)
__extension__ typedef unsigned __int128 Unit;
#else
typedef uint64_t Unit;
#endif
constexpr size_t kPage = 4096, kUnit = sizeof(Unit);

/// What put() did on a page
struct Put {
    uint64_t went[kPage / kUnit / 64];   // (a bit for each aligned unit of the page that went in)
    uint8_t ends[2 * kUnit];             // (1 for each byte that went in before the first aligned unit, and after the last)
    bool left;                           // (some of it did not: the game's bytes were there)
};

template <class T> GUARDED_WRITE_FN inline bool swap(uint8_t* mem, const uint8_t* from, const uint8_t* to) {
    T a, b;
    std::memcpy(&a, from, sizeof a);
    std::memcpy(&b, to, sizeof b);
    return __sync_bool_compare_and_swap(reinterpret_cast<T*>(mem), a, b);
}
inline size_t head_of(const uint8_t* mem, size_t n) {   // (bytes before the first aligned unit)
    const size_t h = (0 - reinterpret_cast<uintptr_t>(mem)) & (kUnit - 1);
    return h < n ? h : n;
}
inline size_t bit_of(const uint8_t* mem) { return (reinterpret_cast<uintptr_t>(mem) & (kPage - 1)) / kUnit; }

/// mem[0, n), on one page, from `was` to `to`: only what differs is written, and only where `was` still is
GUARDED_WRITE_PAGE inline void put(uint8_t* mem, const uint8_t* was, const uint8_t* to, size_t n, Put& p) {
    std::memset(&p, 0, sizeof p);
    const auto byte = [&](size_t i, uint8_t& went) {
        if (was[i] == to[i]) return;
        went = __sync_bool_compare_and_swap(mem + i, was[i], to[i]);
        p.left |= !went;
    };
    const size_t head = head_of(mem, n);
    size_t i = 0;
    for (; i < head; i++) byte(i, p.ends[i]);
    for (; i + kUnit <= n; i += kUnit) {
        if (!std::memcmp(was + i, to + i, kUnit)) continue;
        if (swap<Unit>(mem + i, was + i, to + i)) p.went[bit_of(mem + i) / 64] |= 1ull << bit_of(mem + i) % 64;
        else p.left = true;
    }
    for (size_t e = kUnit; i < n; i++, e++) byte(i, p.ends[e]);
}

/// A part whose texel is all 0 or all ones: what the game stores itself all the time (a clear, a small number's upper half), so
/// finding it there says nothing of who wrote it
template <class T> inline bool plain(T texel) { return texel == 0 || texel == T(~T(0)); }
inline void byte_back(uint8_t* mem, uint8_t texel, uint8_t back) {
    if (!plain(texel)) (void)__sync_bool_compare_and_swap(mem, texel, back);
}
/// A word the game has written a part of: its halves, and the bytes of one only where the other went back, which says that the
/// store was one or two bytes. Bytes at once would take a byte that is the texel's by chance out of a store of four, 1 in 256
/// each. The texels stay beside two such stores in one word, beside one of two bytes at an odd address, and beside one whose other
/// half is plain, which shows nothing. And a store that has a part of the texel by chance can lose it: one of two bytes that byte,
/// one of four that half and with it a byte of the other
GUARDED_WRITE_FN inline void swap_parts_back(uint8_t* mem, const uint8_t* to, const uint8_t* back) {
    bool went[2];
    for (size_t h = 0; h < 2; h++) {
        uint16_t texel;
        std::memcpy(&texel, to + 2 * h, 2);
        went[h] = !plain(texel) && swap<uint16_t>(mem + 2 * h, to + 2 * h, back + 2 * h);
    }
    if (went[0] == went[1]) return;
    const size_t h = went[0] ? 2 : 0;
    byte_back(mem + h, to[h], back[h]), byte_back(mem + h + 1, to[h + 1], back[h + 1]);
}
/// mem[0, n) back from `to` to `back`, in smaller and smaller parts where the game has written a part of it
template <class T> GUARDED_WRITE_FN inline void swap_back(uint8_t* mem, const uint8_t* to, const uint8_t* back) {
    if (swap<T>(mem, to, back)) return;
    if constexpr (sizeof(T) == 16) swap_back<uint64_t>(mem, to, back), swap_back<uint64_t>(mem + 8, to + 8, back + 8);
    else if constexpr (sizeof(T) == 8) swap_back<uint32_t>(mem, to, back), swap_back<uint32_t>(mem + 4, to + 4, back + 4);
    else swap_parts_back(mem, to, back);
}

/// put()'s bytes taken out again, the page turning out to be the game's: only those it put in, only where they still are. A
/// word whose texel is 0 stays 0 (and at the range's ends a byte of 0 or 0xFF): it cannot be told from one the game has just
/// cleared, which is what a new owner does first. So
/// what was there before is not put back in such a word, and is lost if it was the game's already, its mark late
GUARDED_WRITE_PAGE inline void take_out(uint8_t* mem, const uint8_t* was, const uint8_t* to, size_t n, const Put& p) {
    const size_t head = head_of(mem, n);
    size_t i = 0;
    for (; i < head; i++)
        if (p.ends[i]) byte_back(mem + i, to[i], was[i]);
    for (; i + kUnit <= n; i += kUnit) {
        if (!(p.went[bit_of(mem + i) / 64] >> bit_of(mem + i) % 64 & 1)) continue;
        uint32_t back[kUnit / 4], texel[kUnit / 4];
        std::memcpy(back, was + i, kUnit);
        std::memcpy(texel, to + i, kUnit);
        for (size_t w = 0; w < kUnit / 4; w++)
            if (!texel[w]) back[w] = 0;
        swap_back<Unit>(mem + i, to + i, reinterpret_cast<const uint8_t*>(back));
    }
    for (size_t e = kUnit; i < n; i++, e++)
        if (p.ends[e]) byte_back(mem + i, to[i], was[i]);
}

} // namespace guarded_write
