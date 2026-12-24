// The RGBA16F scene (a mod's Native HDR, scene_rgba16f): taken by the temporal engines that take it (vk_temporal.cpp's
// gates), by FSR 3.1's HDR registration and by FSR frame generation's own camera (vk_fsr3_inputs.cpp), the game's
// B10G11R11 always; a change of route resets the history; FSR FG's HDR colour constants; the typed shaders' SPIR-V.
#include "check.h"
#include "source_text.h"
#include "std_all.h"
#include <cstddef>
#include <limits>
#include "gpu/vk/upscaler_rows.h"
#include "gpu/vk/framegen_route.h"
#include "gpu/vk/fsr4_models.h"
namespace ur = mkwvk::upscaler_rows;
namespace upscaler_rows = mkwvk::upscaler_rows;
namespace framegen_route = mkwvk::framegen_route;
bool fsr4_test_protect(void*, bool, uintptr_t*) { return false; }   // (fsr4_models.cpp's, for its SHA-256 alone)
using VkFormat = int;
constexpr int VK_FORMAT_B10G11R11_UFLOAT_PACK32 = 122, VK_FORMAT_R16G16B16A16_SFLOAT = 97;
struct Texture { int format = 122; };
struct { int framegen = 2; } opts;
static int mode = ur::GAME;
static bool tone = false, enabled = false;
static unsigned fg = 0;
static bool scene_rgba16f() { return tone; }
static int temporal_mode() { return mode; }
static bool temporal_spatial() { return mode == ur::OFF || mode == ur::MAKO; }
static int env_switch(const char*) { return enabled; }
namespace fsr3fi { unsigned frames_wanted() { return fg; } }
static std::string route, engine_name;
static unsigned logs;
static void logf(const char*, const char* engine, const char* value, unsigned, unsigned, unsigned) { ++logs, engine_name = engine, route = value; }
#include "cut/rs_gates.inc"

// FSR 3.1's registration and HDR callback
struct TemporalEngine {
    const char *name, *short_name;
    bool (*start)();
    int (*prepare)();
    bool (*evaluate)();
    void (*release)();
    uint64_t (*memory)();
    bool (*hdr)() = nullptr;
    bool fsr_depth = false, retry = false;
};
static bool chain_start() { return true; }
static int chain_prepare() { return 1; }
static bool chain_evaluate() { return true; }
static void chain_release() {}
static uint64_t chain_memory() { return 0; }
#include "cut/rs_fsr3_engine.inc"
};

// FSR frame generation's own camera and colour (vk_fsr3_inputs.cpp, vk_fsr3fi.cpp)
namespace independent {
static uint64_t frame = 10;
static bool fsr3_wanted() { return false; }
static bool fsr4_on = false;
static bool fsr4_fg_wanted() { return fsr4_on; }
static uint64_t texture_frame_no() { return frame; }
static uint64_t texture_destroy_generation() { return 1; }
static bool memory_read_as_submitted(uint64_t, float* c, size_t n) {
    memset(c, 0, n), c[0x120 / 4] = 1280, c[0x124 / 4] = 720, c[0xa8 / 4] = -1;
    return true;
}
template <class... T> void logf(T...) {}
#include "cut/rs_camera.inc"
;
struct State { std::mutex mu; Camera cam; uint64_t cam_takes = 0; } state;
State& st() { return state; }
#include "cut/rs_independent.inc"
#include "cut/rs_fi_colour.inc"
#define VK_NULL_HANDLE nullptr
struct { bool first_frame = true, native_pq = false, hudless = false; float max_luminance = 1; uint64_t sequence = 0; } g;
struct Input { bool reset = false, native_pq = false; float max_luminance = 1; uint64_t sequence = 1; const void* present = nullptr; };
bool reset_for(const Input& in) {
#include "cut/rs_fi_reset.inc"
    return reset;
}
bool accepted(const Input& in) {
#include "cut/rs_fi_accepted.inc"
    return true;
}
}

// the history's reset when the route changes (the DLSS chain's)
struct S { bool rgba_last = false; unsigned history_input = 122; unsigned long long last_frame = 30; };
static void transition(S& s, bool rgba_scene, unsigned format = 122) {
    struct { unsigned scene_format = 97; } cam;
    struct T { unsigned format = 122; } ti, to;
    ti.format = to.format = format;
    T *in = &ti, *out = &to;
    const bool rgba = rgba_scene && format == 97;
#include "cut/rs_switch.inc"
}

TEST_CASE("the scene gates: every engine, format pair and Native HDR") {
    for (mode = 0; mode < ur::kUpscalers; ++mode)
        for (const bool scene : {false, true}) {
            tone = scene;
            CHECK(kChainEngine.hdr() == scene);
            const bool rgba = scene && (mode == ur::OFF || mode == ur::MAKO || ur::takes_rgba16f_scene(mode));
            for (int in = 0; in < 256; ++in) {
                if (temporal_scene_format(in) != (in == 122 || (rgba && in == 97))) FAIL_CHECK("scene format " << mode << " " << in);
                for (int out = 0; out < 256; ++out) {
                    if (temporal_colour_pair(in, out) != ((in == 122 && out == 122) || (rgba && in == 97 && out == 97)))
                        FAIL_CHECK("colour pair " << mode << " " << in << " " << out);
                    if (temporal_sharpen_pair(in, out) != ((in == 122 && out == 122) || (scene && in == 97 && out == 97)))
                        FAIL_CHECK("sharpen pair " << mode << " " << in << " " << out);   // (the Sharpness row: the game's upscaler too)
                }
            }
        }
    for (const int m : {ur::DLSS, ur::FSR4, ur::FSR3, ur::XESS, ur::SGSR2}) CHECK(ur::takes_rgba16f_scene(m));
    CHECK_FALSE(ur::takes_rgba16f_scene(ur::GAME));
    CHECK_FALSE(ur::takes_rgba16f_scene(ur::MAKO));
    CHECK_FALSE(ur::takes_rgba16f_scene(ur::OFF));
    CHECK((kChainEngine.hdr && kChainEngine.fsr_depth && kChainEngine.retry));
}

TEST_CASE("FSR frame generation's own camera and colour pair") {
    using namespace independent;
    Texture depth;
    for (const bool t : {false, true})
        for (const unsigned wanted : {0u, 1u})
            for (const bool fsr4 : {false, true})
                for (const int format : {122, 97, 44, 0}) {
                    tone = t, fg = wanted, fsr4_on = fsr4, state.cam = {};
                    Texture source{format};
                    note_scene_draw(&source, 1280, 720, &depth, 1, 0x230);
                    const bool need = wanted || fsr4;
                    CHECK(state.cam.valid == (need && (format == 122 || (format == 97 && t))));
                    for (const int multiplier : {0, 1, 2, 3, 8}) {   // (any multiplier: frames_wanted / fsr4_fg_wanted say whether it is on)
                        opts.framegen = multiplier;
                        for (const int out : {0, 44, 97, 122}) {
                            CHECK(scene_format(format) == (format == 122 || (t && need && format == 97)));
                            CHECK(colour_pair(format, out) == (format == out && (format == 122 || (t && need && format == 97))));
                        }
                    }
                }
    fsr4_on = false;
}

TEST_CASE("FSR frame generation's HDR colour constants and its resets") {
    using namespace independent;
    static_assert(offsetof(Constants, back_buffer_transfer_function) == 140 && offsetof(Constants, min_max_luminance) == 144);
    static_assert(offsetof(OfConstants, back_buffer_transfer_function) == 20 && offsetof(OfConstants, min_max_luminance) == 24);
    Constants k{};
    OfConstants of{};
    for (const float peak : {400.f, 1000.f, 4000.f, 10000.f}) {
        colour_constants(k, of, true, peak);
        CHECK((k.back_buffer_transfer_function == 1 && of.back_buffer_transfer_function == 1));
        CHECK((k.min_max_luminance[0] == 0 && of.min_max_luminance[0] == 0 && k.min_max_luminance[1] == peak && of.min_max_luminance[1] == peak));
    }
    colour_constants(k, of, false, 1000);
    CHECK((k.back_buffer_transfer_function == 0 && of.back_buffer_transfer_function == 0));
    CHECK((k.min_max_luminance[1] == 1 && of.min_max_luminance[1] == 1));
    Input in;
    CHECK(reset_for(in));
    ++in.sequence;
    CHECK_FALSE(reset_for(in));
    in.native_pq = true;
    for (const float invalid : {0.f, -1.f, 10001.f, std::numeric_limits<float>::infinity(), std::numeric_limits<float>::quiet_NaN()}) {
        in.max_luminance = invalid;
        CHECK_FALSE(accepted(in));
    }
    in.max_luminance = 10000;
    CHECK(accepted(in));
    in.native_pq = false;
    // (each step a frame: the encoding, the peak and the HUD-less source reset the history; SDR ignores the HDR peak)
    const struct { bool pq; float peak; const void* present; bool reset; int frames; } steps[] = {
        {true, 1000, nullptr, true, 1}, {true, 1000, nullptr, false, 1}, {true, 4000, nullptr, true, 1}, {true, 4000, nullptr, false, 1},
        {false, 4000, nullptr, true, 1}, {false, 7000, nullptr, false, 1}, {false, 7000, nullptr, true, 2}, {false, 7000, &in, true, 1},
        {false, 7000, &in, false, 1}, {false, 7000, nullptr, true, 1}, {false, 7000, nullptr, false, 1}};
    for (const auto& s : steps) {
        in.sequence += s.frames, in.native_pq = s.pq, in.max_luminance = s.peak, in.present = s.present;
        CHECK(reset_for(in) == s.reset);
    }
    ++in.sequence, in.reset = true;
    CHECK(reset_for(in));
}

TEST_CASE("a change of the scene's route starts a new history, and says so") {
    mode = ur::DLSS;
    S s;
    s.history_input = 0;   // (the first evaluation of the game's scene: reset, no RGBA16F line)
    transition(s, false);
    CHECK((s.last_frame == 0 && logs == 0));
    s.last_frame = 30, transition(s, false);
    CHECK(s.last_frame == 30);
    transition(s, true);
    CHECK((s.last_frame == 0 && s.rgba_last && logs == 1 && route == "packed"));
    s.last_frame = 60, transition(s, true);
    CHECK(s.last_frame == 60);
    transition(s, false);
    CHECK((s.last_frame == 0 && !s.rgba_last));
    s.last_frame = 80, transition(s, true, 97);
    CHECK((s.last_frame == 0 && s.history_input == 97 && route == "RGBA16F linear"));
    s.last_frame = 90, transition(s, true, 97);
    CHECK(s.last_frame == 90);
    transition(s, true, 122);
    CHECK((s.last_frame == 0 && s.history_input == 122 && route == "packed" && engine_name == "DLSS"));
    mode = ur::FSR4, s.last_frame = 95, transition(s, true, 97);
    CHECK((s.last_frame == 0 && route == "RGBA16F linear" && engine_name == "FSR 4"));
    mode = ur::FSR3, s.last_frame = 100, transition(s, false, 122), s.last_frame = 101, transition(s, true, 97);
    CHECK((s.last_frame == 0 && route == "RGBA16F linear" && engine_name == "FSR 3.1"));
}

// a generated shader header: made from its source as it is (its SHA-256 on the first line), and its images' formats
static std::vector<uint32_t> image_formats(const std::string& header, const std::string& comp, std::map<uint32_t, uint32_t>* binding_format = nullptr) {
    const std::string h = read_repo_file("gpu/vk/shaders/" + header), src = read_repo_file("gpu/vk/shaders/" + comp);
    CHECK(src_has(h.substr(0, h.find('\n')), mkwvk::fsr4_models::sha256_hex(src.data(), src.size())));
    std::vector<uint32_t> w, formats;
    for (size_t at = h.find("0x"); at != std::string::npos; at = h.find("0x", at + 10)) w.push_back((uint32_t)std::stoul(h.substr(at, 10), nullptr, 16));
    REQUIRE((!w.empty() && w[0] == 0x07230203));
    std::map<uint32_t, uint32_t> images, pointers, variables, bindings;
    for (size_t i = 5; i < w.size();) {
        const uint32_t count = w[i] >> 16, op = w[i] & 0xffff;
        REQUIRE((count && i + count <= w.size()));
        if (op == 25) formats.push_back(w[i + 8]), images[w[i + 1]] = w[i + 8];   // (OpTypeImage)
        if (op == 32) pointers[w[i + 1]] = w[i + 3];                               // (OpTypePointer)
        if (op == 59) variables[w[i + 2]] = w[i + 1];                              // (OpVariable)
        if (op == 71 && w[i + 2] == 33) bindings[w[i + 3]] = w[i + 1];             // (OpDecorate Binding)
        i += count;
    }
    if (binding_format)
        for (const auto& [b, var] : bindings) (*binding_format)[b] = images[pointers[variables[var]]];
    return formats;
}

TEST_CASE("the typed shaders: DLSS's RGBA output and TAAU's two storage types") {
    const auto dlss = image_formats("dlss_out_rgba_comp_spv.h", "dlss_out.comp");   // (Rgba16f 2, never R11fG11fB10f 8)
    CHECK(std::count(dlss.begin(), dlss.end(), 2u) > 0);
    CHECK(std::count(dlss.begin(), dlss.end(), 8u) == 0);
    for (const bool rgba : {false, true}) {   // (output and history share one image type: both bindings followed)
        CAPTURE(rgba);
        std::map<uint32_t, uint32_t> by_binding;
        const auto f = image_formats(rgba ? "taau_upscale_rgba_comp_spv.h" : "taau_upscale_comp_spv.h", "taau_upscale.comp", &by_binding);
        CHECK(by_binding[1] == (rgba ? 2u : 8u));
        CHECK(by_binding[2] == (rgba ? 2u : 8u));
        CHECK(std::count(f.begin(), f.end(), rgba ? 8u : 2u) == 0);
    }
    CHECK(src_has(read_repo_file("gpu/vk/shaders/dlss_prep.comp"), "kSquare ? e * e : e"));   // (the decode kept at either precision)
    CHECK(src_has(read_repo_file("gpu/vk/shaders/taau_upscale.comp"), "vec3 c = s * s;"));
}
