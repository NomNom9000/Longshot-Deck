// RangeWalk (vk_memory.cpp, cut): a cursor over the sorted captured ranges answers as the binary search it replaced for
// pages in any order, over no range to many, from 0, touching or not; the collection, capture_make and take_capture use it.
// (The old check's timing printout of both ways is left out: a measure, not a check.)
#include "check.h"
#include "std_all.h"
#include <utility>
#include "src_rules.h"
#include <random>
using Ranges = std::vector<std::pair<uint64_t, uint64_t>>;
#include "cut/late_rangewalk.inc"
;
static bool searched(const Ranges& r, uint64_t a) {   // (the binary search it replaced)
    auto it = std::upper_bound(r.begin(), r.end(), std::make_pair(a, ~uint64_t(0)));
    return it != r.begin() && a < std::prev(it)->second;
}
static Ranges ranges(std::mt19937_64& rng, int n, int shape = 0) {
    Ranges r;
    uint64_t at = shape ? uint64_t(0) : (rng() % 64) << 12;
    for (int i = 0; i < n; i++) {
        const bool gap = shape == 0 || (shape == 1 && i) || (shape == 3 && i && rng() % 2);
        if (gap) at += (1 + rng() % 256) << 12;
        const uint64_t hi = at + ((1 + rng() % 512) << 12);
        r.push_back({at, hi});
        at = hi;
    }
    return r;
}

TEST_CASE("RangeWalk answers as the binary search in every order and shape") {
    std::mt19937_64 rng(2515);
    for (int shape = 0; shape < 4; shape++)
    for (int n : {0, 1, 2, 3, 40, 700})
        for (int round = 0; round < (shape ? 50 : 200); round++) {
            const Ranges r = ranges(rng, n, shape);
            const uint64_t top = (r.empty() ? 1ull << 24 : r.back().second + (64ull << 12)) >> 12;
            std::vector<uint64_t> pages(1 + rng() % 3000);
            for (auto& p : pages) p = (rng() % top) << 12;
            if (shape) {   // (address 0 and every range's ends asked, so the start at 0 and each touching end are seen)
                pages.push_back(0);
                for (const auto& [lo, hi] : r) pages.push_back(lo), pages.push_back(hi);
            }
            for (int order = 0; order < 4; order++) {
                if (order == 0) std::sort(pages.begin(), pages.end());
                else if (order == 1) std::shuffle(pages.begin(), pages.end(), rng);
                else if (order == 2) std::sort(pages.rbegin(), pages.rend());
                else {   // (ascending with each page asked twice, then a step back: take_capture's second loop)
                    std::sort(pages.begin(), pages.end());
                    std::vector<uint64_t> twice;
                    for (uint64_t p : pages) twice.push_back(p), twice.push_back(p);
                    twice.push_back(pages[pages.size() / 2]);
                    pages = twice;
                }
                RangeWalk w{r};
                for (uint64_t a : pages) {
                    for (uint64_t at : {a, a + 4095}) {
                        if (at < a) continue;
                        const bool want = searched(r, at);
                        if (w.in(at) != want) {
                            CAPTURE(n); CAPTURE(shape); CAPTURE(order); CAPTURE(at);
                            REQUIRE(w.in(at) == want);
                        }
                    }
                }
            }
        }
}

TEST_CASE("the collection, capture_make and take_capture walk with RangeWalk, not a search") {
    const std::string src = read_repo_file("gpu/vk/vk_memory.cpp");
    const std::string collect = src_block(src, "void memory_collect_written(");
    src_has_all(collect, {"const auto& ranges = capture_ranges_merged();", "RangeWalk in_capture{ranges}, in_scan{scanned_ranges};"});
    const std::string make = src_block(src, "std::unique_ptr<Capture> capture_make(bool moves) {");
    src_has_all(make, {"RangeWalk in_texr{texr}", "in_texr.in("});
    const std::string take = src_block(src, "bool take_capture(");
    CHECK(src_count(take, "in_tex.in(") == 3);
    src_lacks(collect + take, {"upper_bound"});
    CHECK(!src_has(make, "upper_bound(texr"));
}
