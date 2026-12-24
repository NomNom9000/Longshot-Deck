// DLSS FG's multiplier stops at its runtime's most + 1 (vk_framegen.cpp framegen_capped): an RTX 50's 6x, an RTX 40's
// 2x; and everything that sizes or paces frame generation reads the multiplier as it runs (framegen_now), the rows' top
// is DLSS FG's (#2434 f: system/graphics' Frame generation and its multiplier, choiceTop fgMakerMost).
#include "check.h"
#include <algorithm>
#include "cut/fg_capped.inc"

TEST_CASE("DLSS FG's multiplier stops at its runtime's most + 1") {
    // (an RTX 50's runtime: 5 made frames at most, so 6x)
    CHECK((framegen_capped(8, 5) == 6 && framegen_capped(7, 5) == 6 && framegen_capped(6, 5) == 6));
    CHECK((framegen_capped(5, 5) == 5 && framegen_capped(2, 5) == 2));
    // (an RTX 40's: 1 at most, so 2x)
    CHECK((framegen_capped(8, 1) == 2 && framegen_capped(4, 1) == 2 && framegen_capped(2, 1) == 2));
    // (not known yet, or another engine: the row's)
    CHECK((framegen_capped(8, 0) == 8 && framegen_capped(3, 0) == 3));
    // (Off and Auto as they are)
    CHECK((framegen_capped(0, 5) == 0 && framegen_capped(1, 5) == 1 && framegen_capped(1, 1) == 1));
}
