// tex_move (gpu/vk/tex_move.h): a texture the game's heap compaction moved keeps its image. Which texture is the one the game
// said it moves, what counts as a write at its new place, and when the image may go along. The renderer's functions that use
// it: tex_move_renderer.cpp
#include "check.h"
#include "gpu/vk/tex_move.h"

#include "std_all.h"

using tex_move::Found;
using tex_move::Moving;
using tex_move::Place;
using tex_move::Watches;
using tex_move::Why;

namespace {
constexpr uint64_t kHeap = 0x10aa350000ull, kWork = 0x1140350000ull;
Place out() { return {kHeap, kWork, 0x4000, true, 9}; }
}  // namespace

TEST_CASE("the texture the game says it moves is the object finalized at the old place and made at the new one") {
    Moving m;
    m.begin(out());
    CHECK_MESSAGE(m.made(1, kWork, 0x4000) == 0, "not finalized yet");
    m.released(1, kHeap);
    CHECK(m.made(1, kWork, 0x4000) == kHeap);
    CHECK(m.place().to_work);
    CHECK_MESSAGE(m.made(1, kWork, 0x4000) == 0, "once");
    CHECK_MESSAGE(m.end() == 0, "its watch was taken over");
}
TEST_CASE("another texture is never the one that moves") {
    Moving m;
    CHECK_MESSAGE((m.released(1, kHeap), m.made(1, kWork, 0x4000)) == 0, "no move said");
    m.begin(out());
    m.released(1, kHeap);
    CHECK_MESSAGE(m.made(2, kWork, 0x4000) == 0, "another object, the same place, size and moment");
    CHECK_MESSAGE(m.made(1, kWork + 0x200, 0x1000) == 0, "another offset");
    CHECK_MESSAGE(m.made(1, kWork, 0x5000) == 0, "more than was copied");
    CHECK_MESSAGE(m.made(1, kHeap, 0x4000) == 0, "the old place");
    CHECK(m.end() == 9);
    CHECK_MESSAGE(m.made(1, kWork, 0x4000) == 0, "the move is over");
    m.begin(out());
    m.released(1, kHeap + 0x4000);
    CHECK_MESSAGE(m.made(1, kWork, 0x4000) == 0, "finalized somewhere else");
    m.begin(out());
    CHECK_MESSAGE(m.made(1, kWork, 0x4000) == 0, "a move before it does not lend its object");
}
TEST_CASE("a texture inside the moved storage keeps its offset") {
    Moving m;
    m.begin(out());
    m.released(1, kHeap + 0x10);
    CHECK(m.made(1, kWork + 0x10, 0x3ff0) == kHeap + 0x10);
}
TEST_CASE("what is no move of guest storage is refused") {
    CHECK(out().valid());
    for (const Place& p : {Place{0, kWork, 1}, Place{kHeap, 0, 1}, Place{kHeap, kWork, 0}, Place{kHeap, kHeap, 1},
                           Place{1ull << 41, kWork, 1}, Place{kHeap, 1ull << 41, 1}, Place{kHeap, kWork, ~0ull}})
        CHECK_FALSE(p.valid());
}
TEST_CASE("a mark on any page of a move's places is a write, one beside them is not") {
    const auto page = [](uint64_t at) { return (uint32_t)(at >> 12); };
    constexpr uint64_t kOld = kHeap + 0x800, kNew = kWork + 0x800, kN = 0x2000;   // (three pages each: the first and the last shared)
    struct : Watches {   // (no mark left uncollected at the move's turn, unless said)
        using Watches::close;
        Written close(uint64_t id) { return close(id, [](uint64_t) { return false; }); }
    } w;
    w.copying(kOld, kN);
    const std::vector<uint32_t> beside = {page(kOld) - 1, page(kOld) + 3, page(kNew) - 1, page(kNew) + 3};
    w.taken(beside.data(), (int64_t)beside.size());
    SUBCASE("none") {
        const uint64_t id = w.open(kOld, kNew, kN);
        CHECK(id != 0);
        w.taken(beside.data(), (int64_t)beside.size());
        w.taken(nullptr, 0);
        const auto r = w.close(id);
        CHECK_FALSE((r.old_place || r.new_place));
        CHECK(w.moves() == 0);
        CHECK_MESSAGE((w.close(id).old_place && w.close(id).new_place), "not known counts as written");
    }
    SUBCASE("each page, each side, before and after the new address") {
        for (uint32_t i = 0; i < 3; i++) {
            const uint32_t at_old = page(kOld) + i, at_new = page(kNew) + i;
            w.copying(kOld, kN);
            w.taken(&at_new, 1);   // (the copy's own marks, taken before the texture has the place)
            uint64_t id = w.open(kOld, kNew, kN), other = w.open(kOld, kNew + 0x100000, kN);
            w.taken(&at_new, 1);
            Watches::Written r = w.close(id);
            CHECK((!r.old_place && r.new_place));
            w.taken(&at_old, 1);
            r = w.close(other);
            CHECK((r.old_place && !r.new_place));
            r = w.close(w.open(kOld, kNew, kN));
            CHECK_MESSAGE((r.old_place && !r.new_place), "written between the copy and the new address");
            w.copying(kOld, kN);
            r = w.close(w.open(kOld, kNew, kN), [&](uint64_t p) { return p == at_old; });
            CHECK_MESSAGE((r.old_place && r.page == at_old), "one nobody took by the move's turn");
            r = w.close(w.open(kOld, kNew, kN), [&](uint64_t p) { return p == beside[0] || p == beside[1] || p == at_new; });
            CHECK_FALSE((r.old_place || r.new_place));
        }
    }
    SUBCASE("a place whose copy was not said, or is larger than it") {
        CHECK(w.close(w.open(kOld + 0x100000, kNew, kN)).old_place);
        CHECK(w.close(w.open(kOld, kNew, kN + 1)).old_place);
        CHECK_FALSE(w.close(w.open(kOld + 0x100, kNew + 0x100, kN - 0x100)).old_place);
    }
    SUBCASE("the list is bounded") {
        for (uint64_t i = 0; i < 1000; i++) w.copying(kHeap + i * 0x10000, 0x1000);
        CHECK(w.sources() == Watches::kMost);
    }
}
TEST_CASE("the captured ranges on the moves' pages") {
    std::vector<tex_move::Range> out;
    const std::vector<tex_move::Range> all = {{0x1000, 0x5800}, {0x5800, 0x9000}, {0x20000, 0x30000}};
    tex_move::on_pages_of(all, {{0x5900, 0x5a00}, {0x2010, 0x2020}, {0x2ff0, 0x3001}, {0x10000, 0x20001}, {0x40000, 0x41000}}, out);
    CHECK(out == std::vector<tex_move::Range>{{0x2000, 0x4000}, {0x5000, 0x5800}, {0x5800, 0x6000}, {0x20000, 0x21000}});
    tex_move::on_pages_of(all, {{0, 0x100000}}, out);
    CHECK(out == all);
    tex_move::on_pages_of(all, {}, out);
    CHECK(out.empty());
    tex_move::on_pages_of({}, {{0, 0x100000}}, out);
    CHECK(out.empty());
    Watches w;
    w.copying(kHeap + 0x100, 0x1000);
    w.open(kHeap + 0x100, kWork, 0x1000);
    std::vector<tex_move::Range> places;
    w.places(places);
    CHECK(places == std::vector<tex_move::Range>{{kHeap, kHeap + 0x2000}, {kHeap, kHeap + 0x2000}, {kWork, kWork + 0x1000}});
}
TEST_CASE("the image goes along only when it is what the storage held") {
    Found good;
    good.image = good.uploaded = true;
    CHECK(tex_move::verdict(good) == Why::Kept);
    CHECK(tex_move::verdict(Found{}) == Why::NoImage);
    Found f = good;
    f.uploaded = false;
    CHECK(tex_move::verdict(f) == Why::NotUploaded);
    const std::pair<bool Found::*, Why> each[] = {{&Found::gpu_written, Why::GpuWritten}, {&Found::special, Why::Special},
        {&Found::written, Why::Written}, {&Found::written_new, Why::WrittenNew}, {&Found::stopped, Why::Stopped},
        {&Found::taken_kept, Why::Taken}};
    for (const auto& [field, why] : each) {
        f = good;
        f.*field = true;
        CHECK(tex_move::verdict(f) == why);
    }
    for (size_t i = 0; i < (size_t)Why::Count; i++) CHECK(std::string(tex_move::name((Why)i)) != "?");
}
