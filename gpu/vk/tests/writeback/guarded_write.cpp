// gpu/vk/guarded_write.h: a page's texels in by compare-and-swap, and out again, at any start and length
#include "check.h"
#include "std_all.h"
#include "cut/gw_header.inc"
using namespace guarded_write;
alignas(4096) static uint8_t page[kPage];
static std::vector<uint8_t> was(kPage), to(kPage);
static Put p;
static void fill() {
    for (size_t i = 0; i < kPage; i++) was[i] = (uint8_t)(i * 7 + 1), to[i] = i % 96 < 32 ? was[i] : (uint8_t)(i * 13 + i / 256 + 2);
    std::memcpy(page, was.data(), kPage);
}

TEST_CASE("every range goes in whole and comes out whole, its neighbours untouched") {
    for (size_t at = 0; at < 40; at++)
        for (const size_t n : {size_t(0), size_t(1), size_t(3), size_t(15), size_t(16), size_t(17), size_t(47), size_t(900), kPage - at}) {
            CAPTURE(at);
            CAPTURE(n);
            fill();
            put(page + at, was.data() + at, to.data() + at, n, p);
            CHECK(!p.left);
            CHECK(!std::memcmp(page + at, to.data() + at, n));
            CHECK((!std::memcmp(page, was.data(), at) && !std::memcmp(page + at + n, was.data() + at + n, kPage - at - n)));
            for (uint8_t& b : to) b = (uint8_t)((b & 0x7E) | 1);   // (no texel of 0 or of all ones: those stay)
            std::memcpy(page, was.data(), kPage);
            put(page + at, was.data() + at, to.data() + at, n, p);
            take_out(page + at, was.data() + at, to.data() + at, n, p);
            CHECK(!std::memcmp(page, was.data(), kPage));
        }
}

TEST_CASE("the game's store before the texels keeps its unit, and the undo leaves it") {
    fill();
    page[0x105] = 0xEE;
    put(page, was.data(), to.data(), kPage, p);
    CHECK(p.left);
    CHECK(page[0x105] == 0xEE);
    CHECK((!std::memcmp(page + 0x100, was.data() + 0x100, 5) && !std::memcmp(page + 0x110, to.data() + 0x110, 16)));
    page[0x105] = to[0x105];   // (the texels' own bytes over the whole unit, by the game: not put there by this write)
    std::memcpy(page + 0x100, to.data() + 0x100, 16);
    take_out(page, was.data(), to.data(), kPage, p);
    CHECK(!std::memcmp(page + 0x100, to.data() + 0x100, 16));
}

TEST_CASE("the undo keeps a store of the game's to four bytes, and gives the twelve beside it back") {
    for (size_t w = 0; w < 4; w++) {
        CAPTURE(w);
        fill();
        for (uint8_t& b : to) b = (uint8_t)((b & 0x7E) | 1);
        put(page, was.data(), to.data(), kPage, p);
        std::memset(page + 0x120 + 4 * w, 0xEE, 4);
        take_out(page, was.data(), to.data(), kPage, p);
        auto want = was;
        std::memset(want.data() + 0x120 + 4 * w, 0xEE, 4);
        CHECK(!std::memcmp(page, want.data(), kPage));
    }
}

/// The page's texels go in, the game stores n bytes at `at`, and the undo comes. false: the bytes beside the store are not `was`
static bool beside_given_back(size_t at, const void* store, size_t n) {
    put(page, was.data(), to.data(), kPage, p);
    std::memcpy(page + at, store, n);
    take_out(page, was.data(), to.data(), kPage, p);
    CHECK(!std::memcmp(page + at, store, n));
    auto want = was;
    std::memcpy(want.data() + at, store, n);
    return !std::memcmp(page, want.data(), kPage);
}
TEST_CASE("the undo gives the bytes beside a store of one or two bytes back too") {
    const uint8_t ee[2] = {0xEE, 0xEE};
    for (const size_t n : {size_t(1), size_t(2)})
        for (size_t i = 0; i + n <= 16; i += n) {
            CAPTURE(n);
            CAPTURE(i);
            fill();
            for (uint8_t& b : to) b = (uint8_t)((b & 0x7E) | 1);   // (no texel byte of 0, 0xFF or 0xEE)
            CHECK(beside_given_back(0x120 + i, ee, n));
        }
}

TEST_CASE("the undo leaves a store of four bytes whole, its bytes the texel's or not") {
    const auto stays = [](uint32_t texel, uint32_t store) {
        fill();
        std::memcpy(to.data() + 0x120, &texel, 4);
        beside_given_back(0x120, &store, 4);
    };
    for (const uint32_t texel : {0xFFFFFFFFu, 0xFF000000u, 0xFF808080u, 0x3F800000u, 0x11223344u, 0x0000FFFFu})
        for (const uint32_t store : {0u, 1u, 5u, 300u, 0xFFFFFFFEu, 0xFFFFFED4u, 0x00000011u, 0x11AA33BBu, 0x40000000u, 0x3F000000u, 0x80000080u}) {
            CAPTURE(texel);
            CAPTURE(store);
            if (store != texel) stays(texel, store);
        }
}

TEST_CASE("a word of 0 stays 0: the game may have cleared it") {
    fill();
    std::memset(to.data() + 0x124, 0, 4);
    put(page, was.data(), to.data(), kPage, p);
    std::memset(page + 0x124, 0, 4);
    take_out(page, was.data(), to.data(), kPage, p);
    CHECK((page[0x124] == 0 && page[0x127] == 0));
    CHECK((!std::memcmp(page + 0x120, was.data() + 0x120, 4) && !std::memcmp(page + 0x128, was.data() + 0x128, 8)));
}

TEST_CASE("the ends that are not a whole unit: a byte of the game's stays, going in and coming out") {
    fill();
    for (uint8_t& b : to) b = (uint8_t)((b & 0x7E) | 1);
    std::memset(was.data(), 0x20, 64), std::memset(page, 0x20, 64);
    page[5] = 0xEE, page[50] = 0xEE;
    put(page + 3, was.data() + 3, to.data() + 3, 48, p);   // (3 to 51: 13 bytes, two units, 3 bytes)
    CHECK((p.left && page[5] == 0xEE && page[50] == 0xEE && page[4] == to[4] && page[49] == to[49]));
    page[4] = 0xDD;
    take_out(page + 3, was.data() + 3, to.data() + 3, 48, p);
    CHECK((page[4] == 0xDD && page[5] == 0xEE && page[50] == 0xEE && page[3] == 0x20 && page[49] == 0x20));
}

TEST_CASE("padding the texels do not change is not written, whatever is there now") {
    fill();
    std::memset(page + 96, 0xEE, 32);   // (to is `was` there)
    put(page, was.data(), to.data(), kPage, p);
    CHECK((!p.left && page[96] == 0xEE && page[127] == 0xEE));
}
