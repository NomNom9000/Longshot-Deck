// The ocarina's note icons follow the inputs that play the notes: host/prompts.c texture_runs and note_binds (cut,
// note_icons.c) choose each note's picture by its Ocarina note row's input in the column the face shows (a pad input on a
// pad face, a way of the right stick among them: its disc; a key on the keyboard face), else by its Switch button's, and by
// the note's default button where the face has no picture for that pad input (the Guide button, a paddle in a build from
// before their icons, as kPad's). The letters
// beside Talk (A B X Y) follow the buttons alone, whatever the rows, with the same default; the controls page's lines (after
// the controller's picture) the buttons with none: a paddle has no place on it.
#include "check.h"

#include <cstdint>
#include <vector>

extern "C" int note_icon_chosen(const uint8_t (*entries)[4], const uint32_t* offs, int n, const int* bind, int face, uint32_t off);
extern "C" int n64_a_built_in(const uint8_t (*entries)[4], const uint32_t* offs, int n, int cut);
extern "C" int n64_a_after_runs(int input);
extern "C" int found_built(const uint8_t (*entries)[4], const uint32_t* offs, int n, int font);
extern "C" void set_keyboard_textures(int on);
extern "C" void ring_places_of(int face, const int* bind, int place[4]);
extern "C" int sw_count(void);
extern "C" int binds_count(void);
extern "C" int note_row_pad(void);
extern "C" int note_row_key(void);

enum : uint8_t { SW_A = 0, SW_B = 1, SW_X = 2, SW_Y = 3, SW_L = 6, SW_R = 7, SOUTH = 0, EAST = 1, WEST = 2, NORTH = 3, GUIDE = 5, LSHOULDER = 9, RSHOULDER = 10, PADDLE = 17, RS_UP = 26, RS_DOWN = 27,
                 RS_LEFT = 28, RS_RIGHT = 29, N64_A = 30, ALWAYS = 0xFF };
enum { ROW_L = 0, ROW_R = 1, ROW_A = 2, ROW_Y = 3, ROW_X = 4, SWITCH = 0, XBOX = 1, STEAMDECK = 4, KEYBOARD = 5 };
// (button, pad input, flags as a u16): what textures.rs writes for a pad face, in its order; each with its run's offset
static const uint8_t kPad[][4] = {{SW_L, LSHOULDER, 1, 0}, {SW_L, RSHOULDER, 1, 0}, {SW_R, RSHOULDER, 1, 0},   // (the notes)
                                  {SW_L, RS_UP, 1, 0}, {SW_R, RS_DOWN, 1, 0},                                 // (discs)
                                  {SW_A, SOUTH, 1, 0}, {SW_A, EAST, 1, 0},   // (the A note)
                                  {SW_A, SOUTH, 0, 0}, {SW_A, EAST, 0, 0}, {ALWAYS, 0, 0, 0},   // (A's letters; the controller)
                                  {SW_A, SOUTH, 0, 0}, {SW_A, EAST, 0, 0}, {SW_A, GUIDE, 0, 0}};   // (A's line to each on it)
static const uint32_t kPadOffs[] = {100, 101, 102, 103, 104, 110, 111, 300, 302, 301, 500, 501, 502};
enum { PAD_N = sizeof kPad / sizeof *kPad };
// (the keyboard face's: the notes by key)
static const uint8_t kKeys[][4] = {{SW_L, 'F', 1, 0}, {SW_L, 'J', 1, 0}};
static const uint32_t kKeyOffs[] = {400, 401};

TEST_CASE("the note icons follow the note rows, column by column") {
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    bind[SW_A] = SOUTH, bind[SW_L] = LSHOULDER, bind[SW_R] = RSHOULDER;
    bind[sw_count() + SW_L] = 'F';
    const auto pad = [&](uint32_t off) { return note_icon_chosen(kPad, kPadOffs, PAD_N, bind.data(), XBOX, off) != 0; };
    const auto key = [&](uint32_t off) { return note_icon_chosen(kKeys, kKeyOffs, 2, bind.data(), KEYBOARD, off) != 0; };
    // (no row set: each note its button's input, no disc; the rest as bound)
    CHECK((pad(100) && !pad(101) && pad(102) && !pad(103) && !pad(104)));
    CHECK((pad(300) && pad(301)));
    CHECK((key(400) && !key(401)));
    // (the L row on the right stick's up, the R row on its down: their discs, not their buttons' inputs)
    bind[note_row_pad() + ROW_L] = RS_UP, bind[note_row_pad() + ROW_R] = RS_DOWN;
    CHECK((!pad(100) && pad(103) && !pad(102) && pad(104)));
    CHECK((key(400) && !key(401)));   // (the keyboard face: L's row has no key, so L's key plays it)
    // (the A row on another input: A's letter still follows the A button)
    bind[note_row_pad() + ROW_A] = EAST;
    CHECK(pad(300));
    // (the R row on a key alone: on a pad R's button's input again; the L row's key on the keyboard face)
    bind[note_row_pad() + ROW_R] = -1, bind[note_row_key() + ROW_R] = 'K', bind[note_row_key() + ROW_L] = 'J';
    CHECK((pad(102) && !pad(104) && pad(103)));
    CHECK((!key(400) && key(401)));
    // (a build without the keyboard face's textures: the Switch's, chosen by the buttons alone, no row's key)
    set_keyboard_textures(0);
    CHECK((key(400) && !key(401)));
    set_keyboard_textures(1);
}

TEST_CASE("a note on an input the face has no picture for shows its default button, not the game's own picture") {
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    bind[SW_A] = SOUTH, bind[SW_L] = RSHOULDER, bind[SW_R] = RSHOULDER;
    const auto pad = [&](uint32_t off) { return note_icon_chosen(kPad, kPadOffs, PAD_N, bind.data(), XBOX, off) != 0; };
    CHECK((!pad(100) && pad(101) && pad(102)));   // (L on RB)
    bind[note_row_pad() + ROW_L] = PADDLE, bind[note_row_pad() + ROW_R] = GUIDE;
    CHECK((pad(100) && !pad(101) && pad(102) && !pad(103) && !pad(104)));   // (LB, not RB, L's button's own input)
    bind[note_row_pad() + ROW_L] = RS_UP;
    CHECK((!pad(100) && pad(103)));   // (a row with a picture: that alone)
    bind[note_row_pad() + ROW_L] = -1, bind[SW_L] = PADDLE;   // (no row: the button itself on a paddle, then on nothing)
    CHECK((pad(100) && !pad(101)));
    bind[SW_L] = -1;
    CHECK((pad(100) && !pad(101)));
    // (the keyboard face: a key without a picture chooses none)
    bind[sw_count() + SW_L] = 'K';
    CHECK((!note_icon_chosen(kKeys, kKeyOffs, 2, bind.data(), KEYBOARD, 400) &&
           !note_icon_chosen(kKeys, kKeyOffs, 2, bind.data(), KEYBOARD, 401)));
}

TEST_CASE("a note and a letter on a paddle the face has a picture for show it, not the default button's") {
    static const uint8_t kPaddles[][4] = {{SW_L, LSHOULDER, 1, 0}, {SW_L, PADDLE, 1, 0}, {SW_A, EAST, 1, 0}, {SW_A, PADDLE, 1, 0},
                                          {SW_A, EAST, 0, 0}, {SW_A, PADDLE, 0, 0}, {ALWAYS, 0, 0, 0}};
    static const uint32_t offs[] = {100, 101, 102, 103, 200, 201, 300};
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    bind[SW_A] = PADDLE, bind[SW_L] = LSHOULDER, bind[note_row_pad() + ROW_L] = PADDLE;
    for (const int face : {SWITCH, XBOX, STEAMDECK}) {
        CAPTURE(face);
        const auto on = [&](uint32_t off) {
            return note_icon_chosen(kPaddles, offs, sizeof offs / sizeof *offs, bind.data(), face, off) != 0;
        };
        CHECK((!on(100) && on(101) && !on(102) && on(103) && !on(200) && on(201)));
    }
}

TEST_CASE("a letter beside Talk on an input the face has none for shows its default button; the controls page's line goes") {
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    const auto pad = [&](uint32_t off) { return note_icon_chosen(kPad, kPadOffs, PAD_N, bind.data(), XBOX, off) != 0; };
    bind[SW_A] = SOUTH;
    CHECK((pad(300) && !pad(302) && pad(500) && !pad(501) && !pad(502)));
    for (const int in : {int(PADDLE), -1}) {
        bind[SW_A] = in;
        CHECK((!pad(300) && pad(302)));   // (A's default, the east button)
        CHECK((!pad(500) && !pad(501) && !pad(502)));
    }
    bind[SW_A] = GUIDE;   // (no letter for Guide; a line to it)
    CHECK((!pad(300) && pad(302) && !pad(500) && !pad(501) && pad(502)));
    bind[SW_A] = SOUTH, bind[note_row_pad() + ROW_A] = PADDLE;   // (the A note's row is not the letter's)
    CHECK((pad(300) && !pad(302)));
}

// (Layout preset Xbox / PC, a new profile's with an Xbox pad: A B X Y on south, east, west, north; Swap Face: A and B so, X
// and Y as the Switch has them, north and west)
TEST_CASE("a button without a picture shows its default in the layout the other face buttons are on, at that place") {
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    const auto pad = [&](uint32_t off) { return note_icon_chosen(kPad, kPadOffs, PAD_N, bind.data(), XBOX, off) != 0; };
    const int place_of[4] = {1, 0, 3, 2};   // (south, east, west, north: the ring's 0 east, 1 south, 2 north, 3 west)
    const auto at_places = [&](const int (&on)[4], int face = XBOX) {
        int p[4];
        ring_places_of(face, bind.data(), p);
        for (int b = 0; b < 4; b++)
            if (p[b] != place_of[on[b]]) return false;
        return true;
    };
    const int layouts[3][4] = {{EAST, SOUTH, NORTH, WEST}, {SOUTH, EAST, WEST, NORTH}, {SOUTH, EAST, NORTH, WEST}};
    for (const auto& on : layouts) {
        for (int b = 0; b < 4; b++) {
            for (int s = 0; s < 4; s++) bind[s] = on[s];
            bind[b] = PADDLE;
            const int layout = int(&on - layouts);
            CAPTURE(layout);
            CAPTURE(b);
            CHECK(at_places(on));
            // (A's letter, and its note)
            CHECK((pad(300) == (on[SW_A] == SOUTH) && pad(302) == (on[SW_A] == EAST)));
            CHECK((pad(110) == (on[SW_A] == SOUTH) && pad(111) == (on[SW_A] == EAST)));
        }
    }
    bind[SW_A] = bind[SW_B] = PADDLE, bind[SW_X] = WEST, bind[SW_Y] = NORTH;   // (A and B both: X and Y say the layout)
    CHECK((pad(300) && !pad(302) && at_places(layouts[1])));
    bind[SW_X] = bind[SW_Y] = PADDLE;   // (nothing says one: Layout preset Auto's for the controller shown)
    CHECK((pad(300) && !pad(302) && pad(110) && !pad(111)));
    for (int face = XBOX; face <= STEAMDECK; face++) CHECK(at_places(layouts[1], face));
    CHECK((at_places(layouts[0], SWITCH) && at_places(layouts[0], KEYBOARD)));
    bind[SW_B] = GUIDE, bind[SW_X] = WEST, bind[SW_Y] = SOUTH;   // (the south button is Y's, the east one free)
    CHECK((!pad(300) && pad(302)));
}

// (A and B alone don't tell Xbox / PC from Swap Face: Xbox / PC, a new profile's with such a pad)
TEST_CASE("X and Y both without a picture show the Xbox / PC layout's with A and B as it has them, else the Switch's") {
    static const uint8_t kXy[][4] = {{SW_X, WEST, 1, 0}, {SW_X, NORTH, 1, 0}, {SW_Y, WEST, 1, 0}, {SW_Y, NORTH, 1, 0},
                                     {SW_X, WEST, 0, 0}, {SW_X, NORTH, 0, 0}, {SW_Y, WEST, 0, 0}, {SW_Y, NORTH, 0, 0}, {ALWAYS, 0, 0, 0}};
    static const uint32_t offs[] = {100, 101, 102, 103, 200, 201, 202, 203, 300};
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    bind[SW_X] = PADDLE, bind[SW_Y] = GUIDE;
    const auto shows = [&](uint32_t x, uint32_t y) {   // (X's note and letter, and Y's, those two alone)
        for (const uint32_t off : offs)
            if (off < 300 && (note_icon_chosen(kXy, offs, sizeof offs / sizeof *offs, bind.data(), XBOX, off) != 0) !=
                                 (off % 100 == x || off % 100 == y))
                return false;
        return true;
    };
    int p[4];
    bind[SW_A] = SOUTH, bind[SW_B] = EAST;
    ring_places_of(XBOX, bind.data(), p);
    CHECK((shows(0, 3) && p[SW_X] == 3 && p[SW_Y] == 2));   // (X west, Y north)
    bind[SW_A] = EAST, bind[SW_B] = SOUTH;
    ring_places_of(XBOX, bind.data(), p);
    CHECK((shows(1, 2) && p[SW_X] == 2 && p[SW_Y] == 3));   // (X north, Y west, with an Xbox pad's prompts too)
}

// (the Switch's prompts: the build writes no picture of a button on its own default input, the game's own is it already)
TEST_CASE("with the Switch's prompts a button on its own default input keeps the game's picture, whatever the others are on") {
    static const uint8_t kSwitch[][4] = {{SW_A, SOUTH, 1, 0}, {SW_A, WEST, 1, 0}, {SW_B, EAST, 1, 0}, {SW_X, WEST, 1, 0}, {SW_Y, NORTH, 1, 0},
                                         {SW_A, SOUTH, 0, 0}, {SW_A, WEST, 0, 0}, {SW_B, EAST, 0, 0}, {SW_X, WEST, 0, 0}, {SW_Y, NORTH, 0, 0},
                                         {ALWAYS, 0, 0, 0}};
    static const uint32_t offs[] = {100, 101, 102, 103, 104, 200, 201, 202, 203, 204, 300};
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    // (the notes chosen, then the letters)
    const auto chosen = [&] {
        std::vector<uint32_t> on;
        for (const uint32_t off : offs)
            if (off < 300 && note_icon_chosen(kSwitch, offs, sizeof offs / sizeof *offs, bind.data(), SWITCH, off)) on.push_back(off);
        return on;
    };
    using Runs = std::vector<uint32_t>;
    bind[SW_A] = EAST, bind[SW_B] = SOUTH, bind[SW_X] = NORTH, bind[SW_Y] = WEST;
    CHECK(chosen() == Runs{});
    // (B on a paddle, X and Y as the Xbox / PC layout has them: A is on the east button still, not on that layout's south)
    bind[SW_B] = PADDLE, bind[SW_X] = WEST, bind[SW_Y] = NORTH;
    CHECK(chosen() == Runs{103, 104, 203, 204});
    // (A on a paddle too: nothing is on the east or the south button, and X and Y say the Xbox / PC layout)
    bind[SW_A] = PADDLE;
    CHECK(chosen() == Runs{100, 102, 103, 104, 200, 202, 203, 204});
    // (the A note's row on the east button: its note is there, its letter follows the A button)
    bind[note_row_pad() + ROW_A] = EAST;
    CHECK(chosen() == Runs{102, 103, 104, 200, 202, 203, 204});
    // (none of them on an input with a picture: the game's own)
    bind[note_row_pad() + ROW_A] = -1, bind[SW_X] = bind[SW_Y] = PADDLE;
    CHECK(chosen() == Runs{});
}

// (hos_prompts_n64_a: a base older than the N64's A has no picture for it, whatever else it has; one with the font alone
// may be as old)
TEST_CASE("a build has the N64's A when an entry of its textures is for it, and not with no textures") {
    static const uint8_t kA[][4] = {{SW_L, LSHOULDER, 1, 0}, {SW_L, RS_UP, 1, 0}, {SW_L, N64_A, 1, 0}};
    CHECK(n64_a_built_in(kA, kPadOffs, 3, 0));
    CHECK(!n64_a_built_in(kPad, kPadOffs, PAD_N, 0));
    CHECK(!n64_a_built_in(kA, kPadOffs, -1, 0));
    CHECK(!n64_a_built_in(kA, kPadOffs, 3, 17));   // (the file ends before the A's entry)
    CHECK(!n64_a_built_in(kA, kPadOffs, 3, 18));   // (and inside the run before it)
    CHECK(n64_a_after_runs(N64_A));
    CHECK(!n64_a_after_runs(LSHOULDER));   // (a run's bytes are no entry)
}

TEST_CASE("the start finds the N64's A by its picture and the paddles' icons by the font") {
    static const uint8_t kA[][4] = {{SW_L, LSHOULDER, 1, 0}, {SW_L, N64_A, 1, 0}};
    static const uint8_t kBoth[][4] = {{SW_L, LSHOULDER, 1, 0}, {SW_L, PADDLE, 1, 0}, {SW_L, N64_A, 1, 0}};
    CHECK(found_built(kBoth, kPadOffs, 3, 1) == 3);
    CHECK(found_built(kA, kPadOffs, 2, 0) == 1);   // (a build from before the paddles' icons)
    CHECK(found_built(kPad, kPadOffs, PAD_N, 0) == 0);
    CHECK(found_built(kBoth, kPadOffs, -1, 1) == 2);   // (the font alone: the build does not know the game's textures)
    CHECK(found_built(kBoth, kPadOffs, -1, 0) == 0);   // (and from before them)
    CHECK(found_built(kBoth, kPadOffs, 3, -1) == 1);   // (no font: the texts have the game's own icons)
}

// (pre-#4358 textures.bin: legacy TEX_N64_NOTE (flags == 2) entries — low-D A on SW_A and the four C-button arrows on
// ALWAYS in fixed order R/Down, A/Right, Y/Left, X/Up — appear after the Switch-2 notes and before LETTERS; they must
// never flip page early, and each arrow is kept only when its corresponding note is bound to that right-stick direction)
TEST_CASE("legacy pre-#4358 TEX_N64_NOTE entries preserve right-stick arrows without overwriting button notes or letters") {
    static const uint8_t kLegacy[][4] = {
        {SW_L, LSHOULDER, 1, 0}, {SW_R, RSHOULDER, 1, 0}, {SW_A, SOUTH, 1, 0}, {SW_Y, NORTH, 1, 0}, {SW_X, WEST, 1, 0},
        {SW_A, SOUTH, 2, 0},     {SW_A, PADDLE, 2, 0},
        {ALWAYS, 0, 2, 0},       {ALWAYS, 0, 2, 0},       {ALWAYS, 0, 2, 0},   {ALWAYS, 0, 2, 0},   // (R/Down, A/Right, Y/Left, X/Up)
        {SW_A, SOUTH, 0, 0},     {SW_A, EAST, 0, 0},      {SW_X, WEST, 0, 0},  {SW_X, NORTH, 0, 0}, // (Talk letters)
        {ALWAYS, 0, 0, 0},                                                                           // (controller picture)
        {SW_A, SOUTH, 0, 0},     {SW_X, WEST, 0, 0},                                                 // (controls page lines)
    };
    static const uint32_t offs[] = {100, 101, 102, 103, 104, 200, 201, 202, 203, 204, 205, 300, 301, 302, 303, 400, 500, 501};
    enum { N = sizeof kLegacy / sizeof *kLegacy };
    std::vector<int> bind(binds_count(), 0);
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    // (Steam Deck default Xbox / PC layout: A south, B east, X west, Y north, L L1, R R1)
    bind[SW_A] = SOUTH, bind[SW_B] = EAST, bind[SW_X] = WEST, bind[SW_Y] = NORTH, bind[SW_L] = LSHOULDER, bind[SW_R] = RSHOULDER;
    const auto chosen = [&](uint32_t off) { return note_icon_chosen(kLegacy, offs, N, bind.data(), STEAMDECK, off) != 0; };
    CHECK((chosen(100) && chosen(101) && chosen(102) && chosen(103) && chosen(104)));
    CHECK((!chosen(200) && !chosen(201) && !chosen(202) && !chosen(203) && !chosen(204) && !chosen(205)));
    CHECK((chosen(300) && !chosen(301) && chosen(302) && !chosen(303)));     // (letters chosen as bound)
    CHECK((chosen(400) && chosen(500) && chosen(501)));                       // (picture and controls page lines)
    // (migrated N64-style right-stick note bindings: retain the matching legacy arrows without falling back to button notes
    //  or flipping page before the Talk letters)
    bind[note_row_pad() + ROW_R] = RS_DOWN, bind[note_row_pad() + ROW_A] = RS_RIGHT;
    bind[note_row_pad() + ROW_Y] = RS_LEFT, bind[note_row_pad() + ROW_X] = RS_UP;
    CHECK((chosen(100) && !chosen(101) && !chosen(102) && !chosen(103) && !chosen(104)));
    CHECK((!chosen(200) && !chosen(201) && chosen(202) && chosen(203) && chosen(204) && chosen(205)));
    CHECK((chosen(300) && !chosen(301) && chosen(302) && !chosen(303) && chosen(400) && chosen(500) && chosen(501)));
    // (partial right-stick binding: only the matching arrow is emitted; other notes keep their button pictures)
    bind[note_row_pad() + ROW_R] = -1, bind[note_row_pad() + ROW_A] = RS_RIGHT;
    bind[note_row_pad() + ROW_Y] = -1, bind[note_row_pad() + ROW_X] = RS_DOWN;   // (wrong direction for X -> falls back)
    CHECK((chosen(100) && chosen(101) && !chosen(102) && chosen(103) && chosen(104)));
    CHECK((!chosen(202) && chosen(203) && !chosen(204) && !chosen(205)));
    for (int r = 0; r < 5; r++) bind[note_row_pad() + r] = -1;
    // (A on a paddle: legacy SW_A/PADDLE flags==2 must not satisfy drawn_on for letters, so A falls back to SOUTH;
    //  X on WEST still uses its real letter run 302 rather than being cut off by legacy ALWAYS setting page=1)
    bind[SW_A] = PADDLE;
    CHECK((!chosen(201) && chosen(300) && !chosen(301) && chosen(302) && !chosen(500) && chosen(501)));
    // (X on a paddle, A on EAST (Nintendo): X falls back to NORTH letter 303, not left undrawn or using bind)
    bind[SW_A] = EAST, bind[SW_B] = SOUTH, bind[SW_X] = PADDLE, bind[SW_Y] = WEST;
    CHECK((!chosen(200) && !chosen(202) && chosen(301) && chosen(303) && !chosen(501)));
    // (A rebound to EAST while X/Y are Xbox/PC: drawn_on must still see letter 301 before controller picture, not fall back to SOUTH 300)
    bind[SW_A] = EAST, bind[SW_B] = PADDLE, bind[SW_X] = WEST, bind[SW_Y] = NORTH;
    CHECK((!chosen(300) && chosen(301) && chosen(302) && !chosen(303)));
    // (keyboard face on a legacy base: VK_ESCAPE == 27 == HOS_PAD_RS_DOWN must select the keyboard glyph, never the legacy arrow)
    static const uint8_t kLegacyKeys[][4] = {
        {SW_R, 27 /*VK_ESCAPE*/, 1, 0},
        {ALWAYS, 0, 2, 0}, {ALWAYS, 0, 2, 0}, {ALWAYS, 0, 2, 0}, {ALWAYS, 0, 2, 0},
    };
    static const uint32_t kLegacyKeyOffs[] = {600, 601, 602, 603, 604};
    bind[sw_count() + SW_R] = 27;
    CHECK(note_icon_chosen(kLegacyKeys, kLegacyKeyOffs, 5, bind.data(), KEYBOARD, 600));
    CHECK(!note_icon_chosen(kLegacyKeys, kLegacyKeyOffs, 5, bind.data(), KEYBOARD, 601));
}
