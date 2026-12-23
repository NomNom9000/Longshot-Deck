// The System page's controller guide (host/prompt_guides.c) on every face (build-assets' faces, read by guide_faces.rs) under
// the game's controls and wild ones: one line a bound row, straight pieces that neither cross nor loop, rows inside the page
// and apart, the game's own rows for its own controls; and the builder's face geometry (HPGF) and startup plan.
#include "check.h"
#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <map>
#include <random>
extern "C" {
#include "host/prompt_guides.h"
}

static const char* const kPads[] = {"south", "east", "west", "north", "back", "guide", "start", "lstick", "rstick", "lshoulder", "rshoulder",
                                    "up", "down", "left", "right", "ltrigger", "rtrigger", "rpaddle1", "lpaddle1", "rpaddle2", "lpaddle2"};
static const char* const kSw[] = {"a", "b", "x", "y", "ls", "rs", "l", "r", "zl", "zr", "plus", "minus", "left", "up", "right", "down"};
static int pad(const std::string& n) { for (int i = 0; i < 21; i++) if (n == kPads[i]) return i; return -1; }
static int sw(const std::string& n) { for (int i = 0; i < 16; i++) if (n == kSw[i]) return i; return -1; }
using Binds = std::array<int, 16>;   // (each Switch button's pad input, -1 none)

static std::map<std::string, PgFace> faces() {
    std::map<std::string, PgFace> out;
    std::istringstream in(read_file(std::getenv("LS_GUIDE_FACES")));
    std::string name, kind;
    while (in >> name >> kind) {
        PgFace& f = out.try_emplace(name, PgFace{}).first->second;
        if (kind == "keep") {
            for (float& v : f.keep[f.nkeep]) in >> v;
            f.nkeep++;
        } else {
            PgPart& p = f.part[pad(kind)];
            int style;
            in >> p.x >> p.y >> p.r >> style;
            p.on = 1, p.from = (uint8_t)style;
        }
    }
    return out;
}

static Binds rebind(Binds b, std::initializer_list<std::pair<const char*, const char*>> changes) {   // (as hos_bind: a trade)
    for (auto [s, p] : changes) {
        const int i = sw(s), old = b[i];
        for (int& q : b) if (q == pad(p)) q = old;
        b[i] = pad(p);
    }
    return b;
}

static std::vector<std::pair<std::string, Binds>> scenarios() {
    Binds d;
    const char* def[] = {"east", "south", "north", "west", "lstick", "rstick", "lshoulder", "rshoulder", "ltrigger", "rtrigger", "start", "back",
                         "left", "up", "right", "down"};
    for (int i = 0; i < 16; i++) d[i] = pad(def[i]);
    std::vector<std::pair<std::string, Binds>> out = {
        {"default", d},
        {"secondary-cross-side", rebind(d, {{"a", "left"}, {"b", "up"}, {"x", "down"}})},
        {"abxy-swapped", rebind(d, {{"a", "south"}, {"b", "east"}, {"x", "west"}, {"y", "north"}})},
        {"face-and-dpad-swapped", rebind(d, {{"a", "right"}, {"b", "down"}, {"x", "up"}, {"y", "left"}})},
        {"shoulders-on-face", rebind(d, {{"zl", "north"}, {"l", "east"}, {"zr", "west"}, {"r", "south"}})},
        {"split-face", rebind(d, {{"zl", "north"}, {"l", "east"}, {"minus", "south"}, {"zr", "west"}})},
        {"shoulders-crossed", rebind(d, {{"zl", "rtrigger"}, {"l", "rshoulder"}, {"zr", "ltrigger"}, {"r", "lshoulder"}})},
        {"upside-down", rebind(d, {{"zl", "down"}, {"l", "left"}, {"minus", "rstick"}, {"ls", "south"}, {"zr", "up"}, {"r", "north"},
                                   {"plus", "lstick"}, {"a", "back"}, {"b", "start"}, {"rs", "ltrigger"}, {"left", "rtrigger"}, {"right", "lshoulder"}})},
        {"small-buttons", rebind(d, {{"a", "guide"}, {"b", "back"}, {"x", "start"}, {"y", "lstick"}})},
        {"paddles", rebind(d, {{"a", "rpaddle1"}, {"b", "lpaddle1"}, {"zl", "rpaddle2"}, {"minus", "lpaddle2"}})},
        // (three labels without a line on one side: on the Steam Deck the orders tried first all cross)
        {"paddles-one-side", rebind(d, {{"a", "rpaddle1"}, {"b", "lpaddle1"}, {"x", "rpaddle2"}})},
        {"paddles-dpad", rebind(d, {{"left", "rpaddle1"}, {"up", "lpaddle1"}, {"right", "rpaddle2"}})},
        {"sticks-on-face", rebind(d, {{"ls", "north"}, {"rs", "south"}, {"a", "lstick"}, {"y", "rstick"}})},
        {"mirrored", rebind(d, {{"a", "west"}, {"y", "east"}, {"zl", "rtrigger"}, {"zr", "ltrigger"}, {"l", "rshoulder"}, {"r", "lshoulder"},
                                {"minus", "start"}, {"plus", "back"}, {"ls", "rstick"}, {"left", "right"}})}};
    std::mt19937 rng(2026);
    for (int i = 0; i < 18; i++) {   // (8 with the paddles and the guide button always in, 10 of any inputs; one a button)
        std::vector<int> pool;
        for (int p = 0; p < 21; p++) if (i >= 8 || (p != 5 && p < 17)) pool.push_back(p);
        std::shuffle(pool.begin(), pool.end(), rng);
        std::vector<int> pick(pool.begin(), pool.begin() + (i < 8 ? 11 : 16));
        if (i < 8) pick.insert(pick.end(), {17, 18, 19, 20, 5});
        std::shuffle(pick.begin(), pick.end(), rng);
        Binds b;
        std::copy(pick.begin(), pick.end(), b.begin());
        out.push_back({(i < 8 ? "crazy-" : "random-") + std::to_string(i), b});
    }
    return out;
}

static void check_layout(const std::string& face, const std::string& name, const PgLayout& l) {
    CAPTURE(face);
    CAPTURE(name);
    CHECK(l.conflicts == 0);
    for (int i = 0; i < l.nline; i++) {
        std::vector<std::array<float, 2>> p(l.line_n[i]);
        for (int k = 0; k < l.line_n[i]; k++) p[k] = {l.line[i][k][0], l.line[i][k][1]};
        for (size_t k = 0; k + 1 < p.size(); k++) CHECK((p[k][0] == p[k + 1][0] || p[k][1] == p[k + 1][1]));   // (no slant)
        for (size_t j = 0; j + 1 < p.size(); j++)
            for (size_t k = j + 2; k + 1 < p.size(); k++) {   // (no loop: no piece meets another again)
                const auto &a0 = p[j], &a1 = p[j + 1], &b0 = p[k], &b1 = p[k + 1];
                CHECK(!(std::min(a0[0], a1[0]) - 6 <= std::max(b0[0], b1[0]) && std::min(b0[0], b1[0]) - 6 <= std::max(a0[0], a1[0]) &&
                        std::min(a0[1], a1[1]) - 6 <= std::max(b0[1], b1[1]) && std::min(b0[1], b1[1]) - 6 <= std::max(a0[1], a1[1])));
            }
        for (size_t k = 0; k + 2 < p.size(); k++)   // (never back on itself)
            CHECK(((p[k + 1][0] - p[k][0]) * (p[k + 2][0] - p[k + 1][0]) >= 0 && (p[k + 1][1] - p[k][1]) * (p[k + 2][1] - p[k + 1][1]) >= 0));
    }
    for (int side = 0; side < 2; side++) {   // (rows 85 apart as the game's stacks, inside the page)
        std::vector<float> col;
        for (int s = 0; s < 16; s++) if (l.row_side[s] == side) col.push_back(l.row_y[s]);
        for (int s : {0, 5}) if (l.row_side[s] == side) col.push_back(l.row_y[s] - 100);   // (Dash, Reset Camera under them)
        std::sort(col.rbegin(), col.rend());
        for (size_t k = 0; k + 1 < col.size(); k++) CHECK(col[k] - col[k + 1] >= 84.5f);
        if (!col.empty()) CHECK((col.front() <= 440.5f && col.back() >= -460.5f));
    }
    if (name == "default") {
        CHECK(l.nhop == 0);
        for (int s = 0; s < 16; s++) {
            const std::string n = kSw[s];
            CHECK(l.row_side[s] == (n == "a" || n == "b" || n == "x" || n == "y" || n == "rs" || n == "r" || n == "zr" || n == "plus"));
            if (face == "switch") CHECK(std::fabs(l.row_y[s] - pg_row_y[s]) <= 0.01f);
        }
        if (face == "switch") CHECK(l.as_game);
        if (face == "xbox") {   // (Open Menu keeps its own background; an idle shoulder group no upper face-button one)
            CHECK(l.strip_y[7] == l.row_y[sw("plus")]);
            CHECK(l.strip_h[7] == 90);
            CHECK(l.strip_h[8] == 0);
        }
    }
}

// Every action on an input has its label on the page, and a line only when the face's picture has that input (no picture shows
// the paddles, #4360: such a label has a bar of its own); an action on none has no label.
static void check_shown(const PgFace& face, const Binds& b, const PgLayout& l) {
    int lined = 0;
    for (int i = 0; i < l.nline; i++) lined |= l.line_cluster_rows[i];
    for (int s = 0; s < 16; s++) {
        const std::string action = kSw[s];
        CAPTURE(action);
        const int p = s == sw("ls") ? pad("lstick") : s == sw("rs") ? pad("rstick") : b[s];   // (the sticks themselves)
        CHECK((l.row_side[s] >= 0) == (p >= 0));
        CHECK((lined >> s & 1) == (p >= 0 && face.part[p].on));
        if (p >= 0 && !face.part[p].on) CHECK(std::count(l.box_rows, l.box_rows + l.nbox, 1 << s) == 1);
    }
}

static std::string hpgf(const PgFace& f) {
    std::string d("HPGF\x01\x00\x00\x00", 8);
    for (const PgPart& p : f.part) {
        d.append((const char*)&p.x, 12);
        const char b[4] = {(char)p.on, (char)p.from, 0, 0};
        d.append(b, 4);
    }
    d.append((const char*)&f.nkeep, 4);
    for (int i = 0; i < f.nkeep; i++) d.append((const char*)f.keep[i], 16);
    return d;
}

static void check_startup(const PgFace& face, const Binds& b) {   // (the builder's HPGF and the startup plan)
    const std::string data = hpgf(face);
    PgFace parsed{};
    REQUIRE(pg_read_face((const uint8_t*)data.data(), data.size(), &parsed));
    for (int i = 0; i < 21; i++)
        CHECK((parsed.part[i].x == face.part[i].x && parsed.part[i].y == face.part[i].y && parsed.part[i].r == face.part[i].r &&
               parsed.part[i].on == face.part[i].on && parsed.part[i].from == face.part[i].from));
    const PgFace before = parsed;
    std::string bad = data;
    const float nan = NAN;
    bad.replace(8, 4, (const char*)&nan, 4);
    CHECK(!pg_read_face((const uint8_t*)bad.data(), bad.size(), &parsed));
    CHECK(!pg_read_face((const uint8_t*)data.data(), data.size() - 1, &parsed));
    CHECK(!std::memcmp(&before, &parsed, sizeof parsed));
    PgLayout want{};
    REQUIRE(pg_solve(&face, b.data(), nullptr, &want));
    int gobs[5] = {4, 4, 4, 4, 4};
    size_t lengths[5];
    std::vector<std::vector<uint8_t>> layers(5);
    uint8_t* ptrs[5];
    for (int i = 0; i < 5; i++) lengths[i] = pg_bc4_size(PG_W, PG_H, 4), layers[i].assign(lengths[i], 0), ptrs[i] = layers[i].data();
    PgStartupPlacement got{};
    REQUIRE(pg_prepare_startup((const uint8_t*)data.data(), data.size(), b.data(), &got, ptrs, lengths, gobs));
    CHECK(!std::memcmp(got.row_y, want.row_y, sizeof got.row_y));
    CHECK(!std::memcmp(got.row_side, want.row_side, sizeof got.row_side));
    bool drawn = false;
    for (auto& l : layers) drawn |= std::any_of(l.begin(), l.end(), [](uint8_t v) { return v; });
    CHECK(drawn);
    const auto sealed = layers;
    const PgStartupPlacement kept = got;
    lengths[4]--;   // (rejected late: the accepted page unchanged)
    CHECK(!pg_prepare_startup((const uint8_t*)data.data(), data.size(), b.data(), &got, ptrs, lengths, gobs));
    CHECK(!std::memcmp(&kept, &got, sizeof got));
    CHECK(layers == sealed);
}

TEST_CASE("every face and case laid out clean") {
    const auto all = faces();
    REQUIRE(!all.empty());
    const auto cases = scenarios();
    const size_t drawn = cases.size() - 18;   // (the 18 drawn at random are shared out among the faces, one face each)
    size_t f = 0;
    for (const auto& [name, face] : all) {
        check_startup(face, cases[1].second);
        const auto paddles = std::find_if(cases.begin(), cases.end(), [](const auto& c) { return c.first == "paddles"; });
        REQUIRE(paddles != cases.end());
        check_startup(face, paddles->second);
        for (size_t i = 0; i < cases.size(); i++) {
            if (i >= drawn && (i - drawn) % all.size() != f % all.size()) continue;
            const auto& [c, b] = cases[i];
            PgLayout l{};
            CAPTURE(name);
            CAPTURE(c);
            REQUIRE(pg_solve(&face, b.data(), nullptr, &l));
            check_layout(name, c, l);
            check_shown(face, b, l);
        }
        for (int s = 0; s <= 16; s++) {   // (one action on a paddle, the rest the game's; last, one on nothing)
            Binds b = cases[0].second;
            b[s % 16] = s < 16 ? 17 + s % 4 : -1;
            PgLayout l{};
            const std::string c = std::string(kSw[s % 16]) + (s < 16 ? " on a paddle" : " on nothing");
            REQUIRE(pg_solve(&face, b.data(), nullptr, &l));
            check_layout(name, c, l);
            check_shown(face, b, l);
            CHECK((s == 16 || l.row_side[s] == pg_row_side[s]));   // (room on its own side: it stays there)
        }
        PgFace mirror = face;   // (the right stick on the left: Rotate Camera's row moves left)
        for (PgPart& p : mirror.part) p.x = PG_W - p.x;
        for (int i = 0; i < mirror.nkeep; i++) {
            const float x0 = mirror.keep[i][0];
            mirror.keep[i][0] = PG_W - mirror.keep[i][2], mirror.keep[i][2] = PG_W - x0;
        }
        PgLayout l{};
        REQUIRE(pg_solve(&mirror, cases[1].second.data(), nullptr, &l));
        check_layout("reflected-" + name, "right-stick-on-left", l);
        CHECK(l.row_side[sw("rs")] == 0);
        f++;
    }
}

// pg_read_face takes a face without its sticks. Move and Rotate Camera are always on them, so their labels have no line then.
// With a line that conflicts whatever the order, the page is solved once more without such labels, and that must end.
TEST_CASE("a face without its sticks and with a line always in conflict is laid out") {
    const Binds b = scenarios()[0].second;
    const auto all = faces();
    const auto whole = all.find("steamdeck");   // (one face: each of these solves tries every order, over a second)
    REQUIRE(whole != all.end());
    for (int gone = 1; gone < 4; gone++) {   // (the left stick, the right, both)
        CAPTURE(gone);
        PgFace face = whole->second;
        if (gone & 1) face.part[pad("lstick")].on = 0;
        if (gone & 2) face.part[pad("rstick")].on = 0;
        const PgPart& p = face.part[pad("start")];   // (a box to keep off, over a button: no line reaches it clear)
        REQUIRE(face.nkeep < PG_KEEP);
        float* const box = face.keep[face.nkeep++];
        box[0] = p.x - 40, box[1] = p.y - 40, box[2] = p.x + 40, box[3] = p.y + 40;
        PgLayout l{};
        REQUIRE(pg_solve(&face, b.data(), nullptr, &l));
        CHECK(l.conflicts > 0);
        check_shown(face, b, l);
    }
}
