// (longshot) UI's drawer (vk_ui.h; the contract docs/dev/reference/ui-draw-list.md, the frame's layout gpu/vk/ui_draw.h).
// The mods' UI: the game side's UI thread (game/crates/ui) lays out and paints the mods' longshot/ui trees
// into a draw list each present; the renderer only uploads what changed and draws it.
//
// Each present, ui_tick (renderer_tick, first) gathers the input (the mouse through MkwVkHost.pointer, read once a present
// here; the controller's D-pad, confirm and back as the menu answers them, with its repeat; the keys from the window's
// queue, and typed text while a field is typed into, both only while the last frame said a UI window has the focus),
// hands it over (MkwVkHost.ui_present) and keeps the frame it gets back, the host's until the next call. ui_draw
// (record_overlays, into the painter's frame list, over the game and under the Insert menu) then draws it on the painter
// (vk_paint.h: pipelines of the renderer's own, shaders/paint.vert, paint.frag and paint_gradient.frag):
//   1. the pages the frame drops, and its images, are given back (ui::user_texture_release: destroyed once no present in
//      flight samples them); a fresh page gets a kept texture (Alpha8 for coverage, RGBA32 for colour glyphs), its dirty rect
//      copied in and uploaded as only that rect; a fresh image a texture of its own. An idle frame uploads nothing, and
//      its groups but the World roots, the pause groups and the pop-outs are appended as last drawn (Runs);
//   2. each batch in order, as convex polygons with a pixel's anti-aliased fringe: a shape as its rounded rect (each corner its
//      own radius) filled inside its border's inner edge, the border a band between the two edges (each side its own width),
//      a shadow per pixel (a Gaussian in closed form) and dithered, a radial gradient per pixel and dithered, a glyph
//      as its page's part, an image (rounded), a
//      mesh's triangles with their own colours. Each is cut to its clip's scissor, and to the clip's rounded rect by
//      tessellation when it reaches one of its corners (the polygon cut by Sutherland-Hodgman, its uv and colours carried
//      along). Colours are made the painter's (sRGB, straight alpha), so the HDR and sRGB paths are the painter's own.
// While a field is typed into, the input method's composition comes from the host (MkwVkHost.text_compose, version 66) and its
// windows are placed by the field's caret (text_area); a field's selection copied or cut goes on the clipboard (clipboard_put).
// Headless (no window), the UI is ticked with no input at the shots' size and drawn into each shot by record_overlays_image, as
// the overlays are. Not done: the Colour vision mod's correction (it applies, as to the painter's other vertex colours).
#include "vk_ui.h"

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

#include "ui_draw.h"
#include "vk_game_font.h"   // (the game's own menu font, for the UI's fallbacks)
#include "vk_dlss.h"        // (dlss_probe, dlss_fg_probe: asked as the game's page first opens)
#include "vk_fsr4.h"        // (fsr4_probe)
#include "vk_fsr4_fg.h"     // (fsr4_fg_probe)
#include "vk_xess.h"        // (xess_probe)
#include "vk_paint.h"       // (the lists; user_texture, user_texture_kept: the pages' and images' textures)
#include "settings/options.h"        // (settings_now: the Menu theme)
#include "vk_ui_keys.h"   // (the buttons that confirm and go back, a held key's repeats)
#include "vk_world_depth.h"  // (World roots tested against the scene's depth)
#include "vk_world_layer.h"  // (World roots drawn in the scene: occlude "depth")
#include "world_depth.h"

// (the host's buttons are the UI's, bit for bit, the side buttons too: the pointer's are passed on masked, #3226)
static_assert(HOS_MOUSE_LEFT == MKW_UI_BUTTON_LEFT && HOS_MOUSE_RIGHT == MKW_UI_BUTTON_RIGHT && HOS_MOUSE_MIDDLE == MKW_UI_BUTTON_MIDDLE &&
              HOS_MOUSE_X1 == MKW_UI_BUTTON_X1 && HOS_MOUSE_X2 == MKW_UI_BUTTON_X2 &&
              MKW_UI_BUTTONS == (MKW_UI_BUTTON_LEFT | MKW_UI_BUTTON_RIGHT | MKW_UI_BUTTON_MIDDLE | MKW_UI_BUTTON_X1 | MKW_UI_BUTTON_X2));
// (the menu's moves, vk_ui_keys.h pad_ways: the D-pad's bits and the left stick's are the host's)
static_assert(mkwvk::ui_keys::kUp == HOS_PAD_UP && mkwvk::ui_keys::kDown == HOS_PAD_DOWN && mkwvk::ui_keys::kLeft == HOS_PAD_LEFT &&
              mkwvk::ui_keys::kRight == HOS_PAD_RIGHT && mkwvk::ui_keys::kStickUp == HOS_PAD_LS_UP &&
              mkwvk::ui_keys::kStickDown == HOS_PAD_LS_DOWN && mkwvk::ui_keys::kStickLeft == HOS_PAD_LS_LEFT &&
              mkwvk::ui_keys::kStickRight == HOS_PAD_LS_RIGHT);

namespace mkwvk {
namespace {

using paint::Col;
using paint::Vec2;
using paint::Vec4;

bool usable() { return host && host->ui_present; }
/// The host's input method and clipboard (version 66): the composition, the caret's place, a copy
bool ime_usable() { return host && host->text_compose && host->text_area && host->clipboard_put; }

// ---- the frame of this present, and what the UI asked ----

const MkwUiFrame* frame = nullptr;   // (the host's until the next ui_present: never kept past it)
std::atomic<uint32_t> asked{0};        // (MKW_UI_OUT_* of the last frame taken)

// ---- the input's state across presents ----

uint32_t held_buttons = 0, pad_held = 0;
ui_keys::PadWays menu_ways;   // (the menu's moves held across presents: a stick pushed as the menu opens is no press)
int64_t last_tick = 0;
bool pad_last = false;   // (the last input was the controller's: its glyphs)
bool text_on = false;    // (take_text is given HOS_TEXT_ON: the window's text input is on)
int theme_told = -1;
bool fonts_told = false;
ui_keys::HeldRepeats pad_repeats[4];   // (the D-pad held, or the left stick in the Insert menu: pad_ways)
// (the keys that move through a list, held: the window hands over a key's first press alone, so their repeats are made here;
//  the four at W A S D's places are the Keyboard layout's, as the UI reads them: repeat_moves)
int repeat_vks[] = {VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, 'W', 'A', 'S', 'D', VK_PRIOR, VK_NEXT};
ui_keys::HeldRepeats key_repeats[std::size(repeat_vks)];
bool told_version = false, told_room = false;
uint32_t shot_size[2] = {1280, 720};   // (headless: the size the shots are drawn at: the replay's RX_VK_SHOT_W/H, told once they are read)
float ime_told[4] = {-1, -1, -1, -1};   // (the caret's box last given to the host: text_area once it moves)
uint32_t cursor_told = MKW_UI_CURSOR_DEFAULT;   // (the cursor's shape last given to the host: cursor once it changes)
// (version 94, the pop-out windows: the windows the last present asked (UI's, alive until the next present), what the host
//  said of the shown ones at this tick's start, and each one's pixels and draw list)
const MkwUiPopoutAsk* pop_asks = nullptr;
uint32_t pop_nasks = 0;
MkwVkPopout pop_got[8];
uint32_t pop_ngot = 0;
struct PopDraw {
    paint::List* list = nullptr;
    uint32_t w = 0, h = 0;      // (its system window's pixels: its ask's size times its scale)
    uint32_t lw = 0, lh = 0;    // (the size list was drawn at)
    uint64_t seen = 0;          // (the present its root was last in the frame: ui_draw's count)
};
std::unordered_map<uint64_t, PopDraw> pop_draws;
// (what the game says this present, ui_begin: whether its screen has every input (the game's input held), whether it
//  hosts a debug page in play instead, and the keys that are its own this present)
std::atomic<bool> modal_now{false}, debug_hosted{false}, pause_hosted{false}, pause_header_shown{false};
uint32_t reserved_keys[8] = {};
bool hosted_asked = false;   // (the last present asked the game's page of UI)
/// Presents in a row whose frame had a hosted root while the menu was closed and no debug page asked (dropped,
/// ui_draw), and whether that was logged this run
uint32_t stray_hosted = 0;
bool stray_logged = false;

// ---- the textures: a page's or an image's, by its id ----

std::unordered_map<uint32_t, paint::Texture*> pages, images;
uint64_t serial_taken = 0;   // (the last frame whose textures were taken: a `same` frame changes none)
bool took_any = false;       // (serial_taken is one: told to the host as MkwUiInput.taken, MKW_UI_IN_TAKEN)
uint64_t textures_gen = 0;   // (take_textures' calls: a list kept from before one may hold a texture let go)

void let_go(std::unordered_map<uint32_t, paint::Texture*>& in, uint32_t id) {
    const auto it = in.find(id);
    if (it == in.end()) return;
    ui::user_texture_release(it->second);
    in.erase(it);
}

/// What the frame changed of the textures taken: drops, fresh pages and images, each page's dirty rect. Inside the painter's
/// frame (the textures are the painter's, uploaded by vk_paint.cpp's record)
void take_textures(const MkwUiFrame& f) {
    textures_gen++;
    for (uint32_t i = 0; i < f.ndropped_pages; i++) let_go(pages, f.dropped_pages[i]);
    for (uint32_t i = 0; i < f.ndropped_images; i++) let_go(images, f.dropped_images[i]);
    for (uint32_t i = 0; i < f.npages; i++) {
        const MkwUiPage& p = f.pages[i];
        if (p.fresh) {
            let_go(pages, p.id);
            paint::Texture* t = ui::user_texture_kept((int)p.width, (int)p.height,
                                                     p.format == MKW_UI_FORMAT_RGBA8 ? paint::Format::kRgba8 : paint::Format::kAlpha8);
            if (!t) {
                if (!told_room) told_room = true, logf("vk: UI: no room for another texture (%d at most): some glyphs not drawn", ui::kUserTextures);
                continue;
            }
            pages[p.id] = t;
        }
        const auto it = pages.find(p.id);
        if (it == pages.end() || !p.dirty[2] || !p.dirty[3] || !p.pixels) continue;
        ui::user_texture_update(it->second, (int)p.dirty[0], (int)p.dirty[1], (int)p.dirty[2], (int)p.dirty[3], p.pixels);
    }
    for (uint32_t i = 0; i < f.nimages; i++) {
        const MkwUiImage& im = f.images[i];
        if (!im.fresh || !im.rgba) continue;
        let_go(images, im.id);
        if (paint::Texture* t = ui::user_texture((int)im.width, (int)im.height, im.rgba)) images[im.id] = t;
    }
}

paint::Texture* texture_of(uint32_t code) {
    if (!code) return nullptr;
    auto& in = code & MKW_UI_PAGE_BIT ? pages : images;
    const auto it = in.find(code & ~MKW_UI_PAGE_BIT);
    return it == in.end() ? nullptr : it->second;
}

// ---- drawing on the painter ----

/// A linear premultiplied colour as the painter's (sRGB-encoded, straight alpha), times k
Col col_of(const float c[4], float k = 1.0f) {
    const float ak = c[3] * k;
    if (!(ak > 0.0f) || !(c[3] > 0.0f)) return 0;
    // (the last one asked again, bit for bit, is the last answer: a text's glyphs, a mesh's points share theirs)
    static float last[5];
    static Col last_col = 0;
    static bool known = false;
    const float in[5] = {c[0], c[1], c[2], c[3], k};
    if (known && std::memcmp(in, last, sizeof in) == 0) return last_col;
    struct SrgbLut { uint8_t t[4096]; };
    static const SrgbLut srgb_lut = [] {
        SrgbLut l{};
        for (int i = 0; i < 4096; i++) {
            const float s = (float)i / 4095.0f;
            const float e = s <= 0.0031308f ? s * 12.92f : 1.055f * std::pow(s, 1.0f / 2.4f) - 0.055f;
            l.t[i] = (uint8_t)(e * 255.0f + 0.5f);
        }
        return l;
    }();
    const float a = ak < 1.0f ? ak : 1.0f;
    const float inv_a = 1.0f / c[3];
    auto enc = [&](float v) -> int {
        const float raw = v * inv_a;
        const float s = raw > 0.0f ? (raw < 1.0f ? raw : 1.0f) : 0.0f;
        if (s <= 0.0031308f) return (int)(s * (12.92f * 255.0f) + 0.5f);
        return (int)srgb_lut.t[(int)(s * 4095.0f + 0.5f)];
    };
    const Col col = paint::rgba(enc(c[0]), enc(c[1]), enc(c[2]), (int)(a * 255.0f + 0.5f));
    std::memcpy(last, in, sizeof in), last_col = col, known = true;
    return col;
}

/// A linear premultiplied colour sRGB-encoded with straight alpha, in full precision (a gradient's ends)
void encoded(const float c[4], float out[4]) {
    const float a = std::clamp(c[3], 0.0f, 1.0f);
    for (int k = 0; k < 3; k++) {
        const float s = a > 0.0f ? std::clamp(c[k] / c[3], 0.0f, 1.0f) : 0.0f;
        out[k] = s <= 0.0031308f ? s * 12.92f : 1.055f * std::pow(s, 1.0f / 2.4f) - 0.055f;
    }
    out[3] = a;
}

/// The clip `i` of the frame pushed as a scissor (0: the whole window), over what the caller had
void push_clip(paint::List* dl, const MkwUiFrame& f, uint32_t i) {
    if (i == 0 || i >= f.nclips) {
        dl->PushClipRectFullScreen();
        return;
    }
    const MkwUiClip& c = f.clips[i];
    dl->PushClipRect(Vec2(c.rect[0], c.rect[1]), Vec2(c.rect[2], c.rect[3]), false);
}

// ---- the geometry: rounded rects as convex polygons, cut to a clip's rounded rect by Sutherland-Hodgman ----

/// A point of a polygon, with what is interpolated along it: its texture's place and its colour (linear, premultiplied)
struct Pt {
    float x, y, u, v;
    float c[4];
};
using Poly = std::vector<Pt>;

Pt lerp(const Pt& a, const Pt& b, float t) {
    Pt p{a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t, a.u + (b.u - a.u) * t, a.v + (b.v - a.v) * t, {}};
    for (int k = 0; k < 4; k++) p.c[k] = a.c[k] + (b.c[k] - a.c[k]) * t;
    return p;
}

/// Segments a quarter circle of radius r takes for an error under a third of a pixel
int arc_segments(float r) {
    if (r <= 0.5f) return r > 0 ? 1 : 0;
    const float step = 2.0f * std::acos(std::max(1.0f - 0.33f / r, -1.0f));
    return std::clamp((int)std::ceil(1.5707964f / std::max(step, 1e-3f)), 2, 32);
}

/// The rounded rect r (left, top, right, bottom) with radii (top-left, top-right, bottom-right, bottom-left), each held
/// to half the shorter side, as a convex polygon clockwise from its top-left corner's top; `segments` a corner (0: each
/// its own), so two rects of the same segments have points that pair up (a border's outer and inner edges)
void round_rect(const float r[4], const float radii[4], int segments, Poly& out) {
    out.clear();
    const float half = std::max(std::min(r[2] - r[0], r[3] - r[1]) * 0.5f, 0.0f);
    const float cx[4] = {r[0], r[2], r[2], r[0]}, cy[4] = {r[1], r[1], r[3], r[3]};
    const float sx[4] = {1, -1, -1, 1}, sy[4] = {1, 1, -1, -1};   // (towards the inside, from each corner)
    static constexpr float start[4] = {3.1415927f, 4.712389f, 0.0f, 1.5707964f};
    // (each corner's point i of n segments, its angle's cos and sin: the floats the loop below made each call, made once)
    constexpr int kMost = 32;
    static float arc[4][kMost + 1][kMost + 1][2];
    static const bool arcs_made = [] {
        for (int k = 0; k < 4; k++)
            for (int n = 0; n <= kMost; n++)
                for (int i = 0; i <= n; i++) {
                    const float a = start[k] + 1.5707964f * (n ? (float)i / (float)n : 0.0f);
                    arc[k][n][i][0] = std::cos(a), arc[k][n][i][1] = std::sin(a);
                }
        return true;
    }();
    (void)arcs_made;
    for (int k = 0; k < 4; k++) {
        const float rad = std::clamp(radii[k], 0.0f, half);
        const int n = segments > 0 ? segments : arc_segments(rad);
        const float ox = cx[k] + sx[k] * rad, oy = cy[k] + sy[k] * rad;
        for (int i = 0; i <= n; i++) {
            float c, s;
            if (n <= kMost) {
                c = arc[k][n][i][0], s = arc[k][n][i][1];
            } else {
                const float a = start[k] + 1.5707964f * ((float)i / (float)n);
                c = std::cos(a), s = std::sin(a);
            }
            out.push_back(Pt{ox + c * rad, oy + s * rad, 0, 0, {}});
            if (!n) break;
        }
    }
}

/// poly cut to the convex polygon `by` (clockwise, y down): Sutherland-Hodgman, an edge of `by` at a time
void clip_poly(Poly& poly, const Poly& by) {
    Poly in;
    for (size_t e = 0; e < by.size() && poly.size() >= 3; e++) {
        const Pt& a = by[e];
        const Pt& b = by[(e + 1) % by.size()];
        const float ex = b.x - a.x, ey = b.y - a.y;
        if (ex * ex + ey * ey < 1e-8f) continue;
        auto side = [&](const Pt& p) { return ex * (p.y - a.y) - ey * (p.x - a.x); };   // (>= 0: inside, clockwise)
        in.swap(poly);
        poly.clear();
        for (size_t i = 0; i < in.size(); i++) {
            const Pt& p = in[i];
            const Pt& q = in[(i + 1) % in.size()];
            const float dp = side(p), dq = side(q);
            if (dp >= 0) poly.push_back(p);
            if ((dp >= 0) != (dq >= 0)) poly.push_back(lerp(p, q, dp / (dp - dq)));
        }
    }
    if (poly.size() < 3) poly.clear();
}

/// What a quad or a mesh is cut to beyond its scissor: the clip's rounded rect, when it has radii and `box` reaches one
/// of its corners (else null: the scissor alone is exact)
const Poly* rounded_clip(const MkwUiFrame& f, uint32_t i, const float box[4]) {
    static Poly shape;
    static uint32_t made_for = UINT32_MAX;
    static uint64_t made_serial = 0;
    if (i == 0 || i >= f.nclips) return nullptr;
    const MkwUiClip& c = f.clips[i];
    if (!(c.radii[0] > 0 || c.radii[1] > 0 || c.radii[2] > 0 || c.radii[3] > 0)) return nullptr;
    const float* r = c.round;
    const bool in_tl = box[0] >= r[0] + c.radii[0] || box[1] >= r[1] + c.radii[0];
    const bool in_tr = box[2] <= r[2] - c.radii[1] || box[1] >= r[1] + c.radii[1];
    const bool in_br = box[2] <= r[2] - c.radii[2] || box[3] <= r[3] - c.radii[2];
    const bool in_bl = box[0] >= r[0] + c.radii[3] || box[3] <= r[3] - c.radii[3];
    if (in_tl && in_tr && in_br && in_bl) return nullptr;
    if (made_for != i || made_serial != f.serial) round_rect(r, c.radii, 0, shape), made_for = i, made_serial = f.serial;
    return &shape;
}

Vec2 iv(const Pt& p) { return Vec2(p.x, p.y); }

// Adjacent arcs can meet at the same point, as can edges after clipping. A zero-length edge makes the
// painter inset its two ends in different directions, folding a triangle over the fill. Keep paired rings intact.
void fill_points(const Poly& poly, std::vector<Vec2>& pts) {
    auto same_point = [](Vec2 a, Vec2 b) {
        return std::fabs(a.x - b.x) < 1.0f / 256 && std::fabs(a.y - b.y) < 1.0f / 256;
    };
    pts.clear();
    for (const Pt& p : poly)
        if (pts.empty() || !same_point(pts.back(), iv(p))) pts.push_back(iv(p));
    if (pts.size() > 1 && same_point(pts.front(), pts.back())) pts.pop_back();
}

/// A convex polygon in one colour, its edges anti-aliased by the painter's fringe
void fill_poly(paint::List* dl, const Poly& poly, Col col) {
    if (poly.size() < 3 || !col) return;
    static std::vector<Vec2> pts;
    fill_points(poly, pts);
    dl->AddConvexPolyFilled(pts.data(), (int)pts.size(), col);
}

/// A convex polygon of the texture over `box` (its uv), in col, its edges anti-aliased (AddImageRounded's way)
void image_poly(paint::List* dl, const Poly& poly, paint::Texture* tex, const float box[4], const float uv[4], Col col,
                const float* fade) {
    if (poly.size() < 3 || !col) return;
    dl->PushTexture(tex);
    const int first = dl->VtxBuffer.Size;
    fill_poly(dl, poly, col);
    paint::shade_linear_uv(*dl, first, Vec2(box[0], box[1]), Vec2(box[2], box[3]), Vec2(uv[0], uv[1]), Vec2(uv[2], uv[3]));
    if (fade[0] != fade[2]) {
        for (int i = first; i < dl->VtxBuffer.Size; ++i) {
            auto& v = dl->VtxBuffer[i];
            const float factor = std::clamp((fade[2] - v.pos.x) / (fade[2] - fade[0]), 0.0f, 1.0f);
            const auto alpha = (Col)((float)(v.col >> paint::kAlphaShift) * factor + 0.5f);
            v.col = (v.col & ~paint::kAlphaMask) | (alpha << paint::kAlphaShift);
        }
    }
    dl->PopTexture();
}

/// Triangles as they are, each vertex its own colour, on the white texel (no fringe: a mesh brings its own)
void fan(paint::List* dl, const Poly& poly) {
    if (poly.size() < 3) return;
    const Vec2 white = paint::white_uv();
    const int n = (int)poly.size();
    dl->PrimReserve((n - 2) * 3, n);
    const uint32_t base = (uint32_t)dl->_VtxCurrentIdx;
    for (const Pt& p : poly) dl->PrimWriteVtx(iv(p), white, col_of(p.c));
    for (int i = 1; i + 1 < n; i++) dl->PrimWriteIdx(base), dl->PrimWriteIdx((uint32_t)(base + i)), dl->PrimWriteIdx((uint32_t)(base + i + 1));
}

/// A border's band between two rounded rects whose points pair up (outer clockwise, inner inside it): with no rounded
/// clip, a strip with a pixel's fringe each side; cut to one, each piece of it cut alone, unfringed
void ring(paint::List* dl, const Poly& outer, const Poly& inner, const float c[4], const Poly* cut) {
    const size_t n = outer.size();
    if (n < 3 || inner.size() != n) return;
    if (cut) {
        Poly piece;
        for (size_t i = 0; i < n; i++) {
            const size_t j = (i + 1) % n;
            piece = {outer[i], outer[j], inner[j], inner[i]};
            for (Pt& p : piece) std::copy(c, c + 4, p.c);
            clip_poly(piece, *cut);
            fan(dl, piece);
        }
        return;
    }
    // (each point's outward normal, its two edges' averaged: the painter's own fringe's way)
    auto normals = [](const Poly& p, std::vector<Vec2>& out) {
        const size_t m = p.size();
        out.assign(m, Vec2(0, 0));
        auto apart = [](const Pt& u, const Pt& w) { return std::fabs(u.x - w.x) + std::fabs(u.y - w.y) > 1e-4f; };
        for (size_t i = 0; i < m; i++) {
            const Pt& b = p[i];
            size_t ia = (i + m - 1) % m, id = (i + 1) % m;   // (the nearest points apart from it: a square corner's repeats)
            for (size_t k = 0; k < m && !apart(p[ia], b); k++) ia = (ia + m - 1) % m;
            for (size_t k = 0; k < m && !apart(p[id], b); k++) id = (id + 1) % m;
            const Pt& a = p[ia];
            const Pt& d = p[id];
            auto edge = [](const Pt& from, const Pt& to) {
                const float x = to.y - from.y, y = from.x - to.x;   // (outward, for a clockwise polygon, y down)
                const float l = std::sqrt(x * x + y * y);
                return l > 1e-6f ? Vec2(x / l, y / l) : Vec2(0, 0);
            };
            const Vec2 e0 = edge(a, b), e1 = edge(b, d);
            Vec2 m2((e0.x + e1.x) * 0.5f, (e0.y + e1.y) * 0.5f);
            const float l2 = m2.x * m2.x + m2.y * m2.y;
            if (l2 > 1e-6f) m2.x /= std::max(l2, 0.25f), m2.y /= std::max(l2, 0.25f);   // (held at sharp corners)
            out[i] = m2;
        }
    };
    static std::vector<Vec2> no, ni;
    normals(outer, no);
    normals(inner, ni);
    const Col col = col_of(c), clear = col & ~paint::kAlphaMask;
    const Vec2 white = paint::white_uv();
    dl->PrimReserve((int)n * 18, (int)n * 4);
    const uint32_t base = (uint32_t)dl->_VtxCurrentIdx;
    for (size_t i = 0; i < n; i++) {   // (four a point: outer's fringe, outer's solid, inner's solid, inner's fringe)
        const Pt& o = outer[i];
        const Pt& in = inner[i];
        dl->PrimWriteVtx(Vec2(o.x + no[i].x * 0.5f, o.y + no[i].y * 0.5f), white, clear);
        dl->PrimWriteVtx(Vec2(o.x - no[i].x * 0.5f, o.y - no[i].y * 0.5f), white, col);
        dl->PrimWriteVtx(Vec2(in.x + ni[i].x * 0.5f, in.y + ni[i].y * 0.5f), white, col);
        dl->PrimWriteVtx(Vec2(in.x - ni[i].x * 0.5f, in.y - ni[i].y * 0.5f), white, clear);
    }
    for (size_t i = 0; i < n; i++) {
        const uint32_t a = (uint32_t)(base + i * 4), b = (uint32_t)(base + ((i + 1) % n) * 4);
        for (int k = 0; k < 3; k++) {   // (the three strips between this point's four and the next's)
            dl->PrimWriteIdx((uint32_t)(a + k)), dl->PrimWriteIdx((uint32_t)(b + k)), dl->PrimWriteIdx((uint32_t)(b + k + 1));
            dl->PrimWriteIdx((uint32_t)(a + k)), dl->PrimWriteIdx((uint32_t)(b + k + 1)), dl->PrimWriteIdx((uint32_t)(a + k + 1));
        }
    }
}

/// A rect as a polygon (a glyph's, an image's box), its corners' radii or none
void box_poly(const float r[4], const float radii[4], Poly& out) {
    static const float none[4] = {0, 0, 0, 0};
    round_rect(r, radii ? radii : none, 0, out);
}

void draw_quad(paint::List* dl, const MkwUiFrame& f, const MkwUiQuad& q, paint::Texture* tex) {
    static Poly poly, inner;
    const Poly* cut = rounded_clip(f, q.clip, q.rect);
    switch (q.kind) {
    case MKW_UI_QUAD_SHADOW: {   // (the shape's fill blurred by a Gaussian, per pixel in closed form and dithered: the
        // painter's AddShadow, drawn over the shape grown by 3 sigma, where it fades to nothing)
        const float sigma = std::max(q.blur, 0.0f), g = 3.0f * sigma + 1.0f;
        if (sigma < 0.25f) {   // (no blur to speak of: the shape itself, as the contract says)
            round_rect(q.rect, q.radii, 0, poly);
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.color));
            break;
        }
        const float r[4] = {q.rect[0] - g, q.rect[1] - g, q.rect[2] + g, q.rect[3] + g};
        float colour[4];
        encoded(q.color, colour);
        static std::vector<Vec2> pts;
        pts.clear();
        const Poly* rounded = rounded_clip(f, q.clip, r);
        // (its box cut out of it, a pixel in from its edge: a partly clear box shows the game through it, not its own
        //  shadow; not where a rounded clip cuts the shadow too)
        const float hole[4] = {q.uv[0] + 1, q.uv[1] + 1, q.uv[2] - 1, q.uv[3] - 1};
        if (!rounded && hole[2] > hole[0] && hole[3] > hole[1]) {
            // (the ring from the box to the whole of what the shadow covers: its corners' points all at that rect's corner)
            static std::vector<Vec2> ring_outer;
            const float none[4] = {0, 0, 0, 0};
            const float all[4] = {std::min(r[0], hole[0]), std::min(r[1], hole[1]), std::max(r[2], hole[2]), std::max(r[3], hole[3])};
            const int seg = std::max(arc_segments(std::max(std::max(q.radii[0], q.radii[1]), std::max(q.radii[2], q.radii[3]))), 1);
            round_rect(hole, q.radii, seg, poly);
            for (const Pt& p : poly) pts.push_back(iv(p));
            round_rect(all, none, seg, poly);
            ring_outer.clear();
            for (const Pt& p : poly) ring_outer.push_back(iv(p));
            dl->AddShadowAround(pts.data(), ring_outer.data(), (int)pts.size(), Vec2((q.rect[0] + q.rect[2]) * 0.5f, (q.rect[1] + q.rect[3]) * 0.5f),
                                Vec2(std::max(q.rect[2] - q.rect[0], 0.0f) * 0.5f, std::max(q.rect[3] - q.rect[1], 0.0f) * 0.5f),
                                q.radii, sigma, colour);
            break;
        }
        box_poly(r, nullptr, poly);
        if (rounded) clip_poly(poly, *rounded);
        if (poly.size() < 3) break;
        fill_points(poly, pts);
        dl->AddShadow(pts.data(), (int)pts.size(), Vec2((q.rect[0] + q.rect[2]) * 0.5f, (q.rect[1] + q.rect[3]) * 0.5f),
                      Vec2(std::max(q.rect[2] - q.rect[0], 0.0f) * 0.5f, std::max(q.rect[3] - q.rect[1], 0.0f) * 0.5f),
                      q.radii, sigma, colour);
        break;
    }
    case MKW_UI_QUAD_MASK:
    case MKW_UI_QUAD_IMAGE: {
        if (!tex) break;
        const bool mask = q.kind == MKW_UI_QUAD_MASK;
        const bool fade = q.border[0] != q.border[2];
        if (mask && !cut && !fade) {   // (the common case: a glyph's texels, whole pixels, no edge)
            dl->AddImage(tex, Vec2(q.rect[0], q.rect[1]), Vec2(q.rect[2], q.rect[3]), Vec2(q.uv[0], q.uv[1]),
                         Vec2(q.uv[2], q.uv[3]), col_of(q.color));
            break;
        }
        box_poly(q.rect, mask ? nullptr : q.radii, poly);
        if (cut) clip_poly(poly, *cut);
        if (fade) {
            // End geometry at the fade boundary, including when it crosses a glyph.
            const float left = std::min(q.border[0], q.border[2]);
            const float right = std::max(q.border[0], q.border[2]);
            if (q.rect[2] <= left || q.rect[0] >= right) break;
            const float band[4] = {left, q.rect[1], right, q.rect[3]};
            static Poly fade_band;
            box_poly(band, nullptr, fade_band);
            clip_poly(poly, fade_band);
        }
        image_poly(dl, poly, tex, q.rect, q.uv, col_of(q.color), q.border);
        break;
    }
    case MKW_UI_QUAD_GRADIENT: {
        box_poly(q.rect, q.radii, poly);
        if (cut) clip_poly(poly, *cut);
        if (poly.size() < 3) break;
        static std::vector<Vec2> pts;
        fill_points(poly, pts);
        paint::Gradient g;
        encoded(q.border_color, g.centre);
        encoded(q.color, g.outer);
        dl->AddGradient(pts.data(), (int)pts.size(), Vec2(q.uv[0], q.uv[1]), Vec2(q.uv[2], q.uv[3]), g);
        break;
    }
    default: {   // (a shape: its fill inside its border's inner edge, then the border's band, each side its own width)
        const bool bordered = (q.border[0] > 0 || q.border[1] > 0 || q.border[2] > 0 || q.border[3] > 0) && q.border_color[3] > 0;
        if (!bordered) {
            round_rect(q.rect, q.radii, 0, poly);
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.color));
            break;
        }
        const float in_r[4] = {q.rect[0] + q.border[0], q.rect[1] + q.border[1], q.rect[2] - q.border[2], q.rect[3] - q.border[3]};
        const float in_radii[4] = {std::max(q.radii[0] - std::max(q.border[0], q.border[1]), 0.0f),
                                   std::max(q.radii[1] - std::max(q.border[2], q.border[1]), 0.0f),
                                   std::max(q.radii[2] - std::max(q.border[2], q.border[3]), 0.0f),
                                   std::max(q.radii[3] - std::max(q.border[0], q.border[3]), 0.0f)};
        // (both edges with the same points a corner, so they pair up: the outer corner's count)
        const float most = std::max(std::max(q.radii[0], q.radii[1]), std::max(q.radii[2], q.radii[3]));
        const int seg = std::max(arc_segments(std::min(most, std::max(std::min(q.rect[2] - q.rect[0], q.rect[3] - q.rect[1]) * 0.5f, 0.0f))), 1);
        round_rect(in_r, in_radii, seg, inner);
        if (in_r[2] > in_r[0] && in_r[3] > in_r[1] && q.color[3] > 0) {
            poly = inner;
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.color));
        }
        round_rect(q.rect, q.radii, seg, poly);
        if (in_r[2] <= in_r[0] || in_r[3] <= in_r[1]) {   // (all border: the box filled in its colour)
            if (cut) clip_poly(poly, *cut);
            fill_poly(dl, poly, col_of(q.border_color));
            break;
        }
        ring(dl, poly, inner, q.border_color, cut);
        break;
    }
    }
}

/// A mesh's triangles, each with its own colours, on the white texel; each cut to the clip's rounded rect when it
/// reaches a corner of it
void draw_mesh(paint::List* dl, const MkwUiFrame& f, const MkwUiBatch& b) {
    const bool has_round_clip =
        b.clip != 0 && b.clip < f.nclips &&
        (f.clips[b.clip].radii[0] > 0 || f.clips[b.clip].radii[1] > 0 || f.clips[b.clip].radii[2] > 0 ||
         f.clips[b.clip].radii[3] > 0);
    if (!has_round_clip && b.first < f.nindices) {
        const uint32_t avail = std::min(b.count, f.nindices - b.first);
        const uint32_t nidx = (avail / 3u) * 3u;
        if (!nidx) return;
        const Vec2 white = paint::white_uv();
        uint32_t lo = UINT32_MAX, hi = 0;
        for (uint32_t i = 0; i < nidx; i++) {
            const uint32_t vi = f.indices[b.first + i];
            if (vi < lo) lo = vi;
            if (vi > hi) hi = vi;
        }
        if (lo <= hi && hi < f.nvertices && (uint64_t)(hi - lo) + 1ull <= nidx) {
            const uint32_t nv = hi - lo + 1u;
            dl->PrimReserve((int)nidx, (int)nv);
            const uint32_t base = (uint32_t)dl->_VtxCurrentIdx;
            for (uint32_t vi = lo; vi <= hi; vi++) {
                const MkwUiVertex& v = f.vertices[vi];
                dl->PrimWriteVtx(Vec2(v.pos[0], v.pos[1]), white, col_of(v.color));
            }
            for (uint32_t i = 0; i < nidx; i++) dl->PrimWriteIdx(base + (f.indices[b.first + i] - lo));
            return;
        }
        dl->PrimReserve((int)nidx, (int)nidx);
        const uint32_t base = (uint32_t)dl->_VtxCurrentIdx;
        for (uint32_t i = 0; i < nidx; i++) {
            const uint32_t vi = f.indices[b.first + i];
            const MkwUiVertex v = vi < f.nvertices ? f.vertices[vi] : MkwUiVertex{};
            dl->PrimWriteVtx(Vec2(v.pos[0], v.pos[1]), white, col_of(v.color));
            dl->PrimWriteIdx(base + i);
        }
        return;
    }
    static Poly tri;
    for (uint32_t i = 0; i + 2 < b.count; i += 3) {
        const uint32_t at = b.first + i;
        if (at + 2 >= f.nindices) break;
        tri.clear();
        float box[4] = {1e30f, 1e30f, -1e30f, -1e30f};
        for (int k = 0; k < 3; k++) {
            const uint32_t vi = f.indices[at + k];
            const MkwUiVertex v = vi < f.nvertices ? f.vertices[vi] : MkwUiVertex{};
            Pt p{v.pos[0], v.pos[1], 0, 0, {v.color[0], v.color[1], v.color[2], v.color[3]}};
            tri.push_back(p);
            box[0] = std::min(box[0], p.x), box[1] = std::min(box[1], p.y), box[2] = std::max(box[2], p.x), box[3] = std::max(box[3], p.y);
        }
        if (const Poly* cut = rounded_clip(f, b.clip, box)) clip_poly(tri, *cut);
        fan(dl, tri);
    }
}

/// The game's own menu font from the player's files, handed to the UI's fallbacks once (Libertinus is the game side's own)
void tell_fonts() {
    if (fonts_told || !host->ui_font) return;
    fonts_told = true;
    const char* off = getenv("RX_VK_UI_GAME_FONT");   // (0: Libertinus whatever the game's files have, as the menu)
    if ((off && *off == '0') || !host->romfs_read) return;
    game_font::Reader reader;
    const bool open = reader.open([](const std::string& rel, std::vector<unsigned char>& out) {
        size_t n = 0;
        uint8_t* b = host->romfs_read(rel.c_str(), &n, 256u << 20);
        if (!b) return false;
        out.assign(b, b + n);
        host->romfs_free(b);
        return !out.empty();
    });
    int given = 0;
    for (const char* name : {"ClarimoUDPE-Regular", "ClarimoUDPE-DemiBold", "CetraDisplayPro-Medium"}) {
        const std::vector<unsigned char> bytes = open ? reader.read(name) : std::vector<unsigned char>{};
        if (!bytes.empty()) host->ui_font(bytes.data(), bytes.size()), given++;   // (copied: in memory only, never written)
    }
    logf("vk: UI: %d of the game's menu fonts given to the UI%s", given, given ? "" : " (its files have none: Libertinus alone)");
}

void utf8_put(std::string& out, uint32_t c) {
    if (c < 0x80) out += (char)c;
    else if (c < 0x800) out += (char)(0xC0 | c >> 6), out += (char)(0x80 | (c & 0x3F));
    else if (c < 0x10000) out += (char)(0xE0 | c >> 12), out += (char)(0x80 | (c >> 6 & 0x3F)), out += (char)(0x80 | (c & 0x3F));
    else out += (char)(0xF0 | c >> 18), out += (char)(0x80 | (c >> 12 & 0x3F)), out += (char)(0x80 | (c >> 6 & 0x3F)), out += (char)(0x80 | (c & 0x3F));
}

}  // namespace

/// (MkwVkHost.ui_hits, version 100) where a click in the game's picture is the UI's (MkwUiOutput.hits, in the pixels of the
/// picture `tw` x `th` the UI laid out for), handed to the host when they changed: it tests each click at its own point,
/// so a click that comes before the next frame is still the UI's (or the game's) by where it is. `waiting`: a press the
/// UI was given that this output does not answer yet (the host keeps a missing left click the UI's meanwhile)
static void tell_hits(const MkwUiOutput& out, uint32_t tw, uint32_t th, bool waiting) {
    static std::vector<float> told;
    static uint32_t told_w, told_h;
    static bool told_once, told_waiting;
    if (!host->ui_hits) return;
    const uint32_t n = out.hits ? out.nhits : 0;
    const bool same = told_once && tw == told_w && th == told_h && waiting == told_waiting && told.size() == (size_t)n * 4 &&
                      (n == 0 || memcmp(told.data(), out.hits, (size_t)n * 4 * sizeof(float)) == 0);
    if (same) return;
    told.assign(out.hits, out.hits + (size_t)n * 4);
    told_w = tw, told_h = th, told_waiting = waiting, told_once = true;
    host->ui_hits(n ? told.data() : nullptr, n, tw, th, waiting ? 1u : 0u);
}

bool ui_captures_input() {
    const uint32_t a = asked.load(std::memory_order_relaxed);
    return (a & MKW_UI_OUT_FOCUS) && !(a & (MKW_UI_OUT_PASS_INPUT | MKW_UI_OUT_LEAVES_PAD));
}
bool ui_owns_text() { return (asked.load(std::memory_order_relaxed) & MKW_UI_OUT_TEXT) != 0; }

/// The cursor in the window's pixels as one in the window's image's (the swapchain's: the same size as a rule, but not
/// while a resize is on its way)
static void to_image(const MkwVkPointer& p, int* x, int* y) {
    *x = p.width > 0 ? (int)((long long)p.x * (int)dev.swap_extent.width / p.width) : p.x;
    *y = p.height > 0 ? (int)((long long)p.y * (int)dev.swap_extent.height / p.height) : p.y;
}

static uint32_t nav_of(int vk) {
    switch (vk) {
    case VK_UP: return MKW_UI_NAV_UP;
    case VK_DOWN: return MKW_UI_NAV_DOWN;
    case VK_LEFT: return MKW_UI_NAV_LEFT;
    case VK_RIGHT: return MKW_UI_NAV_RIGHT;
    default: return 0;
    }
}

/// A held list key's repeats, as presses of it: after take_keys, whose presses they follow. Not while a Keybind listens
/// (a repeat is no key chosen).
static void repeat_keys(MkwUiInput& in, std::vector<uint16_t>& keys, bool front, int64_t now) {
    const bool listens = (asked.load(std::memory_order_relaxed) & MKW_UI_OUT_LISTENS) != 0;
    for (size_t i = 0; i < std::size(repeat_vks); i++) {
        const int vk = repeat_vks[i];
        const bool pressed = std::find(keys.begin(), keys.end(), (uint16_t)vk) != keys.end();
        const bool down = !listens && front && (GetAsyncKeyState(vk) & 0x8000) != 0;
        if (!key_repeats[i].tick(pressed, down, now)) continue;
        keys.push_back((uint16_t)vk);
        in.nav |= nav_of(vk);
    }
}

/// The held keys that move the hosted page, as UI's last output names them (MkwUiOutput.moves: the keys at W A S D's
/// places on the Keyboard layout's keyboard; 0 the US letter): AZERTY's Z and Q repeat, its A (a tab key there) does not
static void repeat_moves(const uint8_t (&moves)[4]) {
    for (int i = 0; i < 4; i++) {
        const int vk = moves[i] ? moves[i] : "WASD"[i];
        if (repeat_vks[4 + i] == vk) continue;
        // (another key now: what the old one held is not the new one's press, so a key already down never repeats from it)
        repeat_vks[4 + i] = vk;
        key_repeats[4 + i] = {};
    }
}

static bool keys_taken = false;   // (whether this present's take_keys ran: ui_drop_untaken_keys)

/// Whether key vk is the game's this present (ui_begin)
static bool reserved(int vk) { return (reserved_keys[(vk >> 5) & 7] >> (vk & 31)) & 1u; }

/// Key vk one UI hears (not one of the game's own; a modifier only while a Keybind listens)
static bool ui_hears(int vk, bool listens) {
    if (vk < 0x08 || vk > 0xFE || reserved(vk)) return false;
    return listens || !((vk >= 0x10 && vk <= 0x12) || (vk >= 0xA0 && vk <= 0xA5));
}

/// Key vk pressed: into keys, and as in's moves
static void put_key(MkwUiInput& in, std::vector<uint16_t>& keys, int vk) {
    keys.push_back((uint16_t)vk);
    pad_last = false;
    in.nav |= nav_of(vk);
    switch (vk) {
    case VK_RETURN: in.nav |= MKW_UI_NAV_CONFIRM; break;
    case VK_ESCAPE: in.nav |= MKW_UI_NAV_BACK; break;
    case VK_DELETE: in.nav |= MKW_UI_NAV_RESET; break;
    // (Q and R, Home and End, the menu's tab keys, W, A, S and D (Core::menu_keys), Page Up and Page Down
    //  (Core::page_keys): UI's own, not while a text field is typed into or a Keybind listens)
    default: break;
    }
}

/// A pop-out's presses, text and navigation repeats. The UI dispatches repeats after it handles the pointer.
static void popout_keys(MkwUiInput& in, std::vector<uint16_t>& keys, std::vector<uint16_t>& repeats, std::string& typed,
                        const MkwVkPopout& pop, uint32_t last) {
    if (last & MKW_UI_OUT_TEXT) {
        for (uint32_t i = 0; i < std::min<uint32_t>(pop.ntext, MKW_VK_POPOUT_TEXT); i++) {
            const uint32_t c = pop.text[i];
            if (c & HOS_TEXT_KEY) keys.push_back((uint16_t)(c & 0xFFFF));
            else if (c >= 0x20 && c != 0x7F && !(c >= 0x80 && c < 0xA0) && c <= 0x10FFFF && !(c >= 0xD800 && c < 0xE000))
                utf8_put(typed, c);
        }
        if (!keys.empty() || !typed.empty()) pad_last = false;
        return;
    }
    const bool listens = (last & MKW_UI_OUT_LISTENS) != 0;
    for (uint32_t i = 0; i < std::min<uint32_t>(pop.nkeys, MKW_VK_POPOUT_KEYS); i++)
        if (ui_hears(pop.keys[i], listens)) put_key(in, keys, pop.keys[i]);
    if (listens) return;
    for (uint32_t i = 0; i < std::min<uint32_t>(pop.nrepeats, MKW_VK_POPOUT_REPEATS); i++) {
        const uint16_t marked = pop.repeats[i];
        if (!(marked & MKW_VK_POPOUT_REPEAT)) continue;
        const int vk = marked & ~MKW_VK_POPOUT_REPEAT;
        if (std::find(std::begin(repeat_vks), std::end(repeat_vks), vk) == std::end(repeat_vks) || !ui_hears(vk, false))
            continue;
        repeats.push_back((uint16_t)vk);
        pad_last = false;
    }
    in.repeat_keys = repeats.data(), in.nrepeat_keys = (uint32_t)repeats.size();
}

/// The keys pressed since the last present, taken from the window's queue (so the game does not see them; but its own
/// keys of this present (ui_begin), and the modifiers unless a Keybind listens: MKW_UI_OUT_LISTENS, which takes them
/// as its key), into keys and as in's moves. A headless run's too: the control bridge's menu_key presses come through the
/// same queue (l8: its headless walks never left their first tab)
static void take_keys(MkwUiInput& in, std::vector<uint16_t>& keys) {
    keys_taken = true;
    const bool listens = (asked.load(std::memory_order_relaxed) & MKW_UI_OUT_LISTENS) != 0;
    for (int vk = 0x08; vk <= 0xFE; vk++) {
        if (!ui_hears(vk, listens)) continue;
        if (!host->take_key_press(vk)) continue;
        put_key(in, keys, vk);
    }
}

/// The window latches a press until it is taken. On a present whose keys are not UI's (no screen of the game's up, a
/// text field typed into) what is latched is the game's or the field's, and is dropped: else W, A, S, D and Space pressed
/// in play moved a page as it opened and changed its rows. Not the game's own keys
static void drop_untaken_keys() {
    if (keys_taken || !host->take_key_press) return;
    for (int vk = 0x08; vk <= 0xFE; vk++)
        if (!reserved(vk)) host->take_key_press(vk);
}

// The first pointer sample after opening a menu establishes a baseline, even if it arrives several frames late.
static bool menu_pointer_moved(bool reset, int x, int y) {
    static int last_x, last_y;
    static bool sampled = false;
    const bool moved = !reset && sampled && (last_x != x || last_y != y);
    sampled = !reset;
    last_x = x, last_y = y;
    return moved;
}

/// Whether the mouse stayed still since the last read (MkwVkPointer.moves): the pointer's place can still be new, as the
/// window moved, was resized or went fullscreen under it.
static bool pointer_still(uint32_t moves) {
    static uint32_t last;
    const bool still = moves != 0 && moves == last;
    last = moves;
    return still;
}

/// What a present says of the mouse: over the window (`inside`) or not, and still or not. Still outside too: a window that
/// leaves fullscreen can leave the mouse out of it.
static uint32_t pointer_flags(bool inside, uint32_t moves) {
    return (inside ? MKW_UI_IN_POINTER_IN : 0u) | (pointer_still(moves) ? MKW_UI_IN_POINTER_STILL : 0u);
}

bool ui_modal() { return modal_now.load(std::memory_order_relaxed); }

/// The present's start with the game (MkwVkHost.ui_begin): MKW_UI_SHELL_*, and the keys that are its own
static uint32_t begin_present(bool front) {
    if (!host->ui_begin) return 0;
    const uint32_t shell = host->ui_begin((front ? MKW_UI_BEGIN_FRONT : 0u) | (dev.offscreen ? MKW_UI_BEGIN_OFFSCREEN : 0u),
                                          reserved_keys);
    const bool modal = (shell & MKW_UI_SHELL_MODAL) != 0;
    if (modal && !modal_now.load(std::memory_order_relaxed)) {
        menu_pointer_moved(true, 0, 0);
        // (what a settings page says this PC has, asked once)
        dlss_probe(), dlss_fg_probe(), fsr4_probe(), fsr4_fg_probe(), xess_probe();
        // (opened by a controller's button still held: the controller's look, its glyphs and focus from its first present)
        if (host->pad_raw && host->pad_raw() != 0) pad_last = true;
    }
    modal_now.store(modal, std::memory_order_relaxed);
    debug_hosted.store((shell & MKW_UI_SHELL_DEBUG) != 0, std::memory_order_relaxed);
    pause_hosted.store((shell & MKW_UI_SHELL_PAUSE) != 0, std::memory_order_relaxed);
    pause_header_shown.store((shell & MKW_UI_SHELL_PAUSE_HEADER) != 0, std::memory_order_relaxed);
    if (shell & MKW_UI_SHELL_KEYS) pad_last = false;
    if (shell & MKW_UI_SHELL_PAD) pad_last = true;
    return shell;
}

void ui_tick() {
    if (!usable()) return;
    keys_taken = false;
    // (the keyboard's and the pads' own, only while a window of the game's is in front)
    HWND fg = GetForegroundWindow();
    DWORD fg_pid = 0;
    if (fg) GetWindowThreadProcessId(fg, &fg_pid);
    const bool front = fg && fg_pid == GetCurrentProcessId();
    begin_present(front);
    struct DropUntaken { ~DropUntaken() { drop_untaken_keys(); } } drop_at_end;
    tell_fonts();
    if (const int theme = settings_now().menu_theme; theme_told != theme && host->ui_theme) host->ui_theme(theme), theme_told = theme;
    const uint32_t last = asked.load(std::memory_order_relaxed);
    MkwUiInput in{};
    in.version = MKW_UI_VERSION;
    const int64_t now = prof_now();
    in.dt = last_tick ? (float)std::min((now - last_tick) / 1e9, 0.25) : 1.0f / 60.0f;
    in.now_ns = host->now_ns ? host->now_ns() : 0;   // (the present on the host's clock: what a style's drift moves by)
    last_tick = now;
    // (the pop-out windows, input updated in version 99: those the last present asked opened, closed or sized by the
    //  host, and what the shown ones did since; their pictures read back since shown. Not headless: no desktop)
    const uint32_t raw = host->pad_raw ? host->pad_raw() : 0;   // (the controller, read once: whose it is and what it does)
    const bool pop_host = !dev.offscreen && host->popouts && host->popout_show && host->popouts_able;
    const MkwVkPopout *pop_ptr = nullptr, *pop_focus = nullptr;
    MkwUiPopoutIn pop_in[8];
    uint32_t npop_in = 0;
    if (pop_host) {
        pop_ngot = (uint32_t)std::clamp(host->popouts(pop_asks, pop_nasks, pop_got, 8), 0, 8);
        for (uint32_t i = 0; i < pop_ngot; i++) {
            const MkwVkPopout& g = pop_got[i];
            pop_in[npop_in++] = MkwUiPopoutIn{g.key, g.scale, g.close, {g.size[0], g.size[1]}, g.size_gen};
            if (g.pointer_in && !pop_ptr) pop_ptr = &g;
            if (g.focused && !pop_focus) pop_focus = &g;
        }
        static ui_keys::PopoutFocus pop_keeps;
        const bool used = pop_focus && (pop_focus->pressed || pop_focus->nkeys || pop_focus->nrepeats || pop_focus->ntext);
        if (!pop_keeps.tick(pop_focus ? pop_focus->key : 0, raw, used,
                            (last & (MKW_UI_OUT_TEXT | MKW_UI_OUT_LISTENS)) != 0))
            pop_focus = nullptr;
        for (auto it = pop_draws.begin(); it != pop_draws.end();) {   // (a window no longer shown: its picture let go)
            bool shown = false;
            for (uint32_t i = 0; i < pop_ngot; i++) shown |= pop_got[i].key == it->first;
            if (shown) { ++it; continue; }
            ui::popout_forget(it->first);
            delete it->second.list;
            it = pop_draws.erase(it);
        }
        ui::popouts_collect(host->popout_show);
    }
    std::vector<uint16_t> keys;
    std::vector<uint16_t> repeats;
    std::string typed;
    char compose[256];
    int compose_caret = -1, ncompose = 0;
    const auto glyphs = [](int face) {
        if (!pad_last) return 0u;
        switch (face) {
        case HOS_PROMPT_XBOX: return 1u;
        case HOS_PROMPT_PS4: case HOS_PROMPT_PS5: return 2u;
        case HOS_PROMPT_SWITCH: return 3u;
        case HOS_PROMPT_STEAMDECK: return 4u;
        default: return 0u;
        }
    };
    const bool modal = modal_now.load(std::memory_order_relaxed), debug = debug_hosted.load(std::memory_order_relaxed);
    // ((RX_VK_UI_PROMPTS=pad or keys: the prompts for screenshots of test runs, which have no controller and no focus))
    static const char* force_prompts = getenv("RX_VK_UI_PROMPTS");
    if (force_prompts) pad_last = !strcmp(force_prompts, "pad");
    const uint32_t tw = dev.offscreen ? shot_size[0] : dev.swap_extent.width, th = dev.offscreen ? shot_size[1] : dev.swap_extent.height;
    // (the game's page, while it asks one: the input's then, and its hosting is the game's to say (game_ui_present))
    hosted_asked = modal || debug;
    const bool hosting = hosted_asked && ui_hosted();
    const bool insert_visible = modal && hosting;
    const auto menu_pair = [] { return host->binding(HOS_BIND_MENU_PAD, 0, 0); };
    const auto game_binding = [](int b) { return host->binding(HOS_BIND_PAD, b ? HOS_SW_B : HOS_SW_A, 0); };
    const auto insert_prompts = host->binding && insert_visible
        ? ui_keys::face_buttons(true, menu_pair, game_binding) : ui_keys::FaceButtons{};
    const auto navigation = ui_keys::insert_face_route(modal, hosting, pop_focus != nullptr)
        ? insert_prompts : host->binding && (hosting || (last & MKW_UI_OUT_FOCUS) || pop_focus)
            ? ui_keys::face_buttons(false, menu_pair, game_binding) : ui_keys::FaceButtons{};
    const int confirm = navigation.confirm, back = navigation.back;
    const bool custom = navigation.custom;
    if (dev.offscreen) {
        // (headless: no window, no input; the UI laid out at the shots' size, drawn into each by record_image; the
        //  control bridge's menu_key presses come through the window's queue)
        if (hosting && host->take_key_press) take_keys(in, keys);
    } else if (modal && !hosting) {   // (the game has every input and no page yet: UI gives up its field's keyboard)
        MkwVkPointer ptr{};
        if (host->pointer && host->pointer(&ptr)) in.pressed = ptr.pressed & 7u;   // (a right click: the game's)
        if (text_on && host->take_text) {
            uint32_t drop[64];
            host->take_text(HOS_TEXT_OFF, drop, 64), text_on = false;
        }
        held_buttons = 0;
    } else {
        // the mouse, read once a present (its read clears its presses)
        MkwVkPointer ptr{};
        const bool in_game = host->pointer && host->pointer(&ptr);   // (read all the same: its presses cleared)
        if (!pop_ptr) in.flags |= pointer_flags(in_game, ptr.moves);
        if (pop_ptr) {   // (over a popped-out window: its pixels, its buttons; the game picture's pointer is nowhere)
            in.flags |= MKW_UI_IN_POINTER_IN;
            in.pointer_in = pop_ptr->key;
            in.pointer[0] = pop_ptr->x, in.pointer[1] = pop_ptr->y;
            in.buttons = pop_ptr->held & MKW_UI_BUTTONS;
            in.pressed = pop_ptr->pressed & MKW_UI_BUTTONS;
            in.wheel[1] = (float)pop_ptr->wheel;
            if (in.pressed || pop_ptr->wheel) pad_last = false;
        } else if (in_game) {
            int mx = 0, my = 0;
            to_image(ptr, &mx, &my);
            // (a mouse moved over a page: the mouse's look, not the controller's. Not the first read: a cursor resting
            //  over a page as it opens leaves the look alone)
            if (modal && menu_pointer_moved(false, mx, my) && !(in.flags & MKW_UI_IN_POINTER_STILL)) pad_last = false;
            in.pointer[0] = (float)mx, in.pointer[1] = (float)my;
            in.buttons = ptr.held & MKW_UI_BUTTONS;   // (HOS_MOUSE_* are MKW_UI_BUTTON_*)
            in.pressed = ptr.pressed & MKW_UI_BUTTONS;
            in.wheel[1] = (float)ptr.wheel;
            if (ptr.wheel) {   // (where it turned: what it scrolls, wherever the pointer went since)
                MkwVkPointer at = ptr;
                at.x = ptr.wheel_x, at.y = ptr.wheel_y, at.width = ptr.wheel_width, at.height = ptr.wheel_height;
                int wx = 0, wy = 0;
                to_image(at, &wx, &wy);
                in.flags |= MKW_UI_IN_WHEEL_AT;
                in.wheel_at[0] = (float)wx, in.wheel_at[1] = (float)wy;
            }
            if (in.pressed || ptr.wheel) pad_last = false;
        }
        in.released = (held_buttons & ~in.buttons) | (pop_ptr ? pop_ptr->released & MKW_UI_BUTTONS & ~in.buttons : 0u) |
                      (!pop_ptr && in_game ? ptr.released & MKW_UI_BUTTONS & ~in.buttons : 0u);   // (a tap's release too)
        held_buttons = in.buttons;
        // (the keyboard's state as the system has it)
        if (front && (GetAsyncKeyState(VK_SHIFT) & 0x8000)) in.flags |= MKW_UI_IN_SHIFT;
        if (front && (GetAsyncKeyState(VK_CONTROL) & 0x8000)) in.flags |= MKW_UI_IN_CTRL;
        // (LEAVES_PAD: the last focus was a popped-out window's, gone since)
        const bool ours = hosting || ((last & MKW_UI_OUT_FOCUS) && !(last & MKW_UI_OUT_LEAVES_PAD)) || pop_focus;
        const bool pass = ours && (last & MKW_UI_OUT_PASS_INPUT) && !(last & MKW_UI_OUT_TEXT);
        const uint32_t press = raw & ~pad_held;
        pad_held = raw;
        uint32_t ways = 0;
        const uint32_t way_press = menu_ways.tick(raw, modal, &ways);
        if (ours && !pass && !pop_focus) {
            // the controller (never a popped-out window's: the game's): its D-pad, and its left stick in the Insert menu
            // (held: repeated as the menu's), the buttons chosen for Confirm and Back, and the shoulders
            const uint32_t dirs[4] = {MKW_UI_NAV_UP, MKW_UI_NAV_DOWN, MKW_UI_NAV_LEFT, MKW_UI_NAV_RIGHT};
            for (int i = 0; i < 4; i++) {
                const bool pressed = (way_press >> i & 1) != 0;
                if (pad_repeats[i].tick(pressed, (ways >> i & 1) != 0, now) || pressed) in.nav |= dirs[i];
            }
            const uint32_t face_press = ui_keys::menu_face_presses(press, confirm, back, custom);
            if (face_press >> confirm & 1) in.nav |= MKW_UI_NAV_CONFIRM;
            if (face_press >> back & 1) in.nav |= MKW_UI_NAV_BACK;
            if (press >> HOS_PAD_LSHOULDER & 1) in.nav |= MKW_UI_NAV_TAB_PREV;
            if (press >> HOS_PAD_RSHOULDER & 1) in.nav |= MKW_UI_NAV_TAB_NEXT;
            if (press) pad_last = true;
        }
        if (ours && !pass) {
            if (pop_focus) {
                // a popped-out window has the system's focus: its own window's keys and text (the game window has none)
                popout_keys(in, keys, repeats, typed, *pop_focus, last);
            } else if (last & MKW_UI_OUT_TEXT) {
                // a field is typed into: its characters and editing keys from the window's text input (Ctrl+V pastes)
                uint32_t got_text[64];
                const int n = host->take_text ? host->take_text(HOS_TEXT_ON, got_text, 64) : 0;
                text_on = true;
                for (int i = 0; i < n; i++) {
                    const uint32_t c = got_text[i];
                    if (c & HOS_TEXT_KEY) keys.push_back((uint16_t)(c & 0xFFFF));
                    else if (c >= 0x20 && c != 0x7F && !(c >= 0x80 && c < 0xA0) && c <= 0x10FFFF && !(c >= 0xD800 && c < 0xE000))
                        utf8_put(typed, c);
                }
                if (n) pad_last = false;
                // (the input method's composition, drawn in the field; its caret)
                if (ime_usable()) ncompose = host->text_compose(compose, (int)sizeof compose, &compose_caret);
            } else if (host->take_key_press) {
                // the keys: taken from the window's queue, so the game does not see them (but its own, and the modifiers,
                // read above)
                take_keys(in, keys);
                repeat_keys(in, keys, front, now);
            }
        }
        if (text_on && !(ours && (last & MKW_UI_OUT_TEXT)) && host->take_text) {   // (the field ended: no input method open)
            uint32_t drop[64];
            host->take_text(HOS_TEXT_OFF, drop, 64), text_on = false;
        }
        // (two opposite moves in one present, such as E and Q from the control bridge's one request: they cancel, as
        // pressed one after the other they would; the nav bits keep no order, and one alone would win)
        for (const uint32_t pair : {MKW_UI_NAV_TAB_PREV | MKW_UI_NAV_TAB_NEXT, MKW_UI_NAV_UP | MKW_UI_NAV_DOWN,
                                    MKW_UI_NAV_LEFT | MKW_UI_NAV_RIGHT})
            if ((in.nav & pair) == pair) in.nav &= ~pair;
        if (pad_last) in.flags |= MKW_UI_IN_PAD;
    }
    // (the window takes text only for a field)
    if (host->take_text && !ui_owns_text()) {
        uint32_t typed_before[64];
        host->take_text(HOS_TEXT_OFF, typed_before, 64);
    }
    if (pop_host && host->popouts_able()) in.flags |= MKW_UI_IN_POPOUTS;
    in.popouts = npop_in ? pop_in : nullptr, in.npopouts = npop_in;
    in.focus_in = pop_focus ? pop_focus->key : 0;
    // Pop-out focus changes navigation only. The main Insert page keeps its own prompts.
    in.glyphs = glyphs(insert_visible ? insert_prompts.face : host->prompt_face ? host->prompt_face() : -1);
    if (in.glyphs && insert_visible) {
        in.glyphs |= (static_cast<uint32_t>(insert_prompts.confirm + 1) << 8) |
                     (static_cast<uint32_t>(insert_prompts.back + 1) << 12) |
                     (static_cast<uint32_t>(insert_prompts.compact + 1) << 16);
    }
    in.keys = keys.data(), in.nkeys = (uint32_t)keys.size();
    in.text = (const uint8_t*)typed.data(), in.ntext = (uint32_t)typed.size();
    in.compose = ncompose > 0 ? (const uint8_t*)compose : nullptr, in.ncompose = (uint32_t)std::max(ncompose, 0);
    in.compose_caret = ncompose > 0 ? compose_caret : -1;
    MkwUiOutput out{};
    // (the host hands a frame's texture changes over until told they were taken: a present with no draw loses none)
    if (took_any) in.flags |= MKW_UI_IN_TAKEN, in.taken = serial_taken;
    // (each present numbered: the output says the newest it answers, so a press handed in is known answered or not)
    static uint64_t in_serial, press_serial;
    in.serial = ++in_serial;
    if (in.pressed) press_serial = in_serial;
    frame = host->ui_present(&in, tw, th, &out);
    repeat_moves(out.moves);
    if (ime_usable()) {
        // (the input method's windows by the field's caret, when it moved; the selection copied, on the clipboard)
        if ((out.flags & MKW_UI_OUT_TEXT) && memcmp(out.ime_rect, ime_told, sizeof ime_told) != 0) {
            memcpy(ime_told, out.ime_rect, sizeof ime_told);
            host->text_area(out.ime_rect, tw, th);
        }
        if ((out.flags & MKW_UI_OUT_COPY) && out.copy && out.ncopy) host->clipboard_put((const char*)out.copy, out.ncopy);
    }
    // (the cursor's shape for what is under the pointer (version 88), when it changed: the window's thread sets it)
    if (out.cursor != cursor_told && host->cursor) host->cursor(cursor_told = out.cursor);
    // (where a click in the picture is the UI's, when it changed: the host tests each click at its own point)
    tell_hits(out, tw, th, press_serial > out.seen);
    // (the windows popped out, as UI asks them: handed to the host at the next tick; a shown one's pixels, its size times
    //  its scale, for its picture)
    pop_asks = pop_host ? out.popouts : nullptr, pop_nasks = pop_host && out.popouts ? out.npopouts : 0;
    for (uint32_t a = 0; a < pop_nasks; a++)
        for (uint32_t i = 0; i < pop_ngot; i++)
            if (pop_got[i].key == pop_asks[a].key) {
                PopDraw& d = pop_draws[pop_asks[a].key];
                const float s = pop_got[i].scale > 0 ? pop_got[i].scale : 1.0f;
                d.w = (uint32_t)std::clamp(std::lround(pop_asks[a].size[0] * s), 1L, 8192L);
                d.h = (uint32_t)std::clamp(std::lround(pop_asks[a].size[1] * s), 1L, 8192L);
            }
    if (frame && frame->version != MKW_UI_VERSION) {
        if (!told_version) told_version = true, logf("vk: UI: the game side's frames are version %u, this renderer's %u: not drawn", frame->version, MKW_UI_VERSION);
        frame = nullptr;
    }
    asked.store(out.flags, std::memory_order_relaxed);
}

bool ui_shown() {
    const MkwUiFrame* f = usable() ? frame : nullptr;
    return f && (f->nbatches > 0 || f->ndropped_pages > 0 || f->ndropped_images > 0 || !f->same);
}

// doc: docs/dev/reference/ui-draw-list.md#a-renderers-checklist (only what changed is uploaded; unchanged runs appended: Runs)
void ui_shot_size(uint32_t w, uint32_t h) {
    if (w && h) shot_size[0] = w, shot_size[1] = h;
}

namespace {

/// Batches first to first + count drawn into dl
void draw_batches(paint::List* dl, const MkwUiFrame* f, uint32_t first, uint32_t count) {
    for (uint32_t i = first; i < first + count && i < f->nbatches; i++) {
        const MkwUiBatch& b = f->batches[i];
        if (b.kind == MKW_UI_BATCH_MESH) {
            push_clip(dl, *f, b.clip);
            draw_mesh(dl, *f, b);
            dl->PopClipRect();
            continue;
        }
        paint::Texture* tex = texture_of(b.texture);
        uint32_t clip = UINT32_MAX;
        for (uint32_t k = 0; k < b.count && b.first + k < f->nquads; k++) {
            const MkwUiQuad& q = f->quads[b.first + k];
            if (q.clip != clip) {
                if (clip != UINT32_MAX) dl->PopClipRect();
                clip = q.clip;
                push_clip(dl, *f, clip);
            }
            draw_quad(dl, *f, q, tex);
        }
        if (clip != UINT32_MAX) dl->PopClipRect();
    }
}

// ---- an unchanged frame's groups appended as they were drawn ----
// A run is root groups draw_ui draws into the overlays' list one after the other with nothing of its own between them
// (no World root, which is moved and faded each present): the ordinary groups between two World roots, or the game's
// page (draw_hosted). Each is drawn into a list of its own and appended (List::append: as if drawn there). What a
// group's batches draw is the frame's lists, the textures taken (texture_of) and the full-screen clip alone, so a run's
// list is drawn again only when one of those changed or its groups did: another serial (new lists), take_textures since
// (a texture made or let go, even for the same serial), another full-screen clip (the target's size), other groups (the
// menu opened or closed, a debug page asked). Colours are made the target's at record (vk_paint.cpp draw), so the
// HDR, sRGB and Colour vision paths never reach a run's list. A shot (ui_draw_capture) keeps none and uses none.
struct Run {
    paint::List list;
    std::vector<uint32_t> roots;   // (the groups drawn, in order; kAllBatches: a frame without groups)
    uint64_t serial = 0, textures = 0;
    paint::Vec4 full{};
    bool made = false;
};
constexpr uint32_t kAllBatches = UINT32_MAX;
struct Runs {
    std::vector<std::unique_ptr<Run>> kept;   // (the last present's, in its order: each found again by its groups)
    std::vector<uint32_t> roots;              // (the open run's)
    paint::List* dl = nullptr;
    const MkwUiFrame* f = nullptr;
    size_t next = 0;
    bool keep = false;

    void begin(paint::List* into, const MkwUiFrame* of, bool keeping) {
        dl = into, f = of, keep = keeping, next = 0;
        roots.clear();
    }
    /// Group i into the open run; false when none is kept (a shot): the caller draws it as it comes
    bool add(uint32_t i) {
        if (keep) roots.push_back(i);
        return keep;
    }
    /// The open run drawn (or its list as last drawn) onto dl
    void close() {
        if (roots.empty()) return;
        // (the kept run of the same groups, wherever a run before it that came or went left it: the game's page keeps
        //  its own list whatever is drawn before it)
        size_t at = next;
        while (at < kept.size() && kept[at]->roots != roots) at++;
        if (at == kept.size()) {
            at = next;
            kept.insert(kept.begin() + (std::ptrdiff_t)next, std::make_unique<Run>());
        }
        std::swap(kept[next], kept[at]);
        Run& r = *kept[next++];
        const paint::Vec4 full = dl->full();
        const bool same_full = r.full.x == full.x && r.full.y == full.y && r.full.z == full.z && r.full.w == full.w;
        if (!r.made || r.serial != f->serial || r.textures != textures_gen || !same_full || r.roots != roots) {
            r.list.reset(full.z, full.w);   // (full's left and top are 0: reset's and set_full_clip's)
            for (const uint32_t i : roots)
                if (i == kAllBatches) draw_batches(&r.list, f, 0, f->nbatches);
                else draw_batches(&r.list, f, f->roots[i].first, f->roots[i].count);
            r.roots = roots, r.serial = f->serial, r.textures = textures_gen, r.full = full, r.made = true;
        }
        dl->append(r.list);
        roots.clear();
    }
    /// After the present's runs: the kept runs it did not draw let go (their lists' memory with them)
    void end() {
        if (keep) kept.resize(next);
    }
};
Runs runs;

/// What dl got from vertex v0 and command c0 on moved: each point p to to + (p - from) * k, and its alpha times a
void transform_since(paint::List* dl, int v0, int c0, Vec2 from, Vec2 to, Vec2 k, float a) {
    const auto at = [&](float x, float y) { return Vec2(to.x + (x - from.x) * k.x, to.y + (y - from.y) * k.y); };
    if (k.x != 1.0f || k.y != 1.0f || from.x != to.x || from.y != to.y) {
        for (int v = v0; v < dl->VtxBuffer.Size; v++) dl->VtxBuffer[v].pos = at(dl->VtxBuffer[v].pos.x, dl->VtxBuffer[v].pos.y);
        for (int i = c0; i < dl->CmdBuffer.Size; i++) {   // (its own clips: what it drew stays inside them)
            Vec4& r = dl->CmdBuffer[i].ClipRect;
            const Vec2 p0 = at(r.x, r.y), p1 = at(r.z, r.w);
            r = Vec4(p0.x, p0.y, p1.x, p1.y);
        }
    }
    if (a < 0.999f)
        for (int v = v0; v < dl->VtxBuffer.Size; v++) {
            Col& col = dl->VtxBuffer[v].col;
            const Col al = (Col)((float)((col >> paint::kAlphaShift) & 0xff) * a + 0.5f);
            col = (col & ~paint::kAlphaMask) | (al << paint::kAlphaShift);
        }
}

/// The game's picture in the window (pixels), as the present places it (letterboxed to its aspect): a World root's
/// point is a fraction of it
void picture_rect(float w, float h, float aspect, float out[4]) {
    if (!(aspect > 0) || !(aspect < 1e3f)) aspect = 16.0f / 9.0f;
    out[0] = 0, out[1] = 0, out[2] = w, out[3] = h;
    if (!(w > 0) || !(h > 0)) return;
    if (w / h > aspect) {
        const float pw = std::floor(h * aspect + 0.5f);
        out[0] = std::floor((w - pw) * 0.5f), out[2] = pw;
        return;
    }
    const float ph = std::floor(w / aspect + 0.5f);
    out[1] = std::floor((h - ph) * 0.5f), out[3] = ph;
}

// ---- World roots behind the scene (vk_world_depth.h), and drawn in it (occlude "depth": the world layer's atlas, a cell
// each, vk_world_layer.h): published each present there are such roots ----

struct Occlusion {
    float share = 1.0f, factor = 0.0f;   // (its point's taps the scene does not hide; its alpha's factor, eased)
    bool known = false;
    uint64_t since = 0, seen = 0;
};
std::unordered_map<uint64_t, Occlusion> occlusion;   // (a root group's key)
uint64_t presents = 0;
constexpr uint64_t kOcclusionUnknown = 12;   // (presents with no copy read before a root is drawn as shown)
int64_t world_last = 0;

struct SceneLabel {
    world_layer::Atlas::Cell cell;
    uint64_t seen = 0;
};
world_layer::Atlas scene_atlas;
std::unordered_map<uint64_t, SceneLabel> scene_labels;
std::vector<world_layer::Label> scene_out;
paint::List* scene_list = nullptr;
uint64_t scene_gen = 0, scene_gen_drawn = 0, scene_gen_queued = 0, scene_last = 0;
constexpr uint64_t kSceneKeep = 600;
bool scene_published = false;

/// A World group of occlude "depth" drawn into its cell of the labels' atlas and listed where it stands. False: no cell
/// (the atlas full): drawn over the picture instead, tested at its point as "hide"
bool scene_label(const MkwUiFrame* f, const MkwUiRoot& g, const float pic[4], const WorldLabelAtlas& atlas) {
    namespace wl = world_layer;
    const float tw = g.rect[2] - g.rect[0], th = g.rect[3] - g.rect[1];
    if (!(tw >= 1) || !(th >= 1)) return true;
    SceneLabel& L = scene_labels[g.key];
    if (!wl::Atlas::keeps(L.cell, (int)std::ceil(tw), (int)std::ceil(th))) {
        scene_atlas.give(L.cell, presents);
        L.cell = scene_atlas.take((int)std::ceil(tw), (int)std::ceil(th), presents);
    }
    if (!L.cell.ok()) {
        scene_labels.erase(g.key);
        static bool told = false;
        if (!told) told = true, logf("vk: UI: a World root drawn in the scene found no room in the labels' atlas: drawn over the picture");
        return false;
    }
    L.seen = presents;
    const float cx = (float)(L.cell.x + wl::Atlas::kPad), cy = (float)(L.cell.y + wl::Atlas::kPad);
    const int v0 = scene_list->VtxBuffer.Size, c0 = scene_list->CmdBuffer.Size;
    draw_batches(scene_list, f, g.first, g.count);
    transform_since(scene_list, v0, c0, Vec2(g.rect[0], g.rect[1]), Vec2(cx, cy), {1.0f, 1.0f}, 1.0f);
    wl::Label l{};
    std::memcpy(l.point, g.point, sizeof l.point);
    l.in_metres = g.metres > 0;
    l.height = l.in_metres ? g.metres : wl::label_px_1080(th, 1.0f, pic[3]);
    l.aspect = tw / th;
    l.uv[0] = cx / (float)atlas.w, l.uv[1] = cy / (float)atlas.h, l.uv[2] = (cx + tw) / (float)atlas.w, l.uv[3] = (cy + th) / (float)atlas.h;
    l.alpha = std::clamp(g.alpha, 0.0f, 1.0f), l.depth = g.depth;
    scene_out.push_back(l);
    return true;
}

/// The frame's World groups: those tested at their point handed to the recording, the newest copy read into their shares
void occlusion_tick(const MkwUiFrame* f, bool scene_ok) {
    static std::vector<WorldAnchor> anchors;
    anchors.clear();
    for (uint32_t i = 0; i < f->nroots && f->roots; i++) {
        const MkwUiRoot& g = f->roots[i];
        if (g.kind != MKW_UI_ROOT_WORLD || g.occlude == MKW_UI_OCCLUDE_NONE) continue;
        if (g.occlude == MKW_UI_OCCLUDE_DEPTH && scene_ok) continue;   // (each pixel tested in the scene)
        const auto mode = g.occlude == MKW_UI_OCCLUDE_FADE ? world_depth::kFade : world_depth::kHide;
        anchors.push_back(WorldAnchor{g.key, g.frac[0], g.frac[1], g.depth, (uint8_t)mode});
        Occlusion& o = occlusion[g.key];
        if (!o.seen) o.since = presents;
        o.seen = presents;
    }
    if (!anchors.empty() || !occlusion.empty()) world_depth_publish(anchors);
    static std::vector<std::pair<uint64_t, float>> got;
    if (!occlusion.empty() && world_depth_collect(got))
        for (const auto& [k, share] : got)
            if (const auto it = occlusion.find(k); it != occlusion.end()) it->second.share = share, it->second.known = true;
    for (auto it = occlusion.begin(); it != occlusion.end();)
        if (it->second.seen != presents) it = occlusion.erase(it);
        else ++it;
}

/// The World group g drawn over the picture: at its point on the window's picture, scaled about it, faded
void draw_world(paint::List* dl, const MkwUiFrame* f, const MkwUiRoot& g, const float pic[4], float dt) {
    float k = 1.0f;
    if (g.occlude != MKW_UI_OCCLUDE_NONE)
        if (const auto it = occlusion.find(g.key); it != occlusion.end()) {
            Occlusion& o = it->second;
            const float share = o.known ? o.share : presents - o.since > kOcclusionUnknown ? 1.0f : 0.0f;
            const auto mode = g.occlude == MKW_UI_OCCLUDE_FADE ? world_depth::kFade : world_depth::kHide;
            o.factor = world_depth::ease(o.factor, world_depth::target(mode, share), dt);
            k = o.factor;
        }
    const float a = std::clamp(g.alpha, 0.0f, 1.0f) * k;
    if (a < 0.004f || !(g.scale > 0)) return;
    const int v0 = dl->VtxBuffer.Size, c0 = dl->CmdBuffer.Size;
    draw_batches(dl, f, g.first, g.count);
    const Vec2 to(pic[0] + g.frac[0] * pic[2], pic[1] + g.frac[1] * pic[3]);
    transform_since(dl, v0, c0, Vec2(g.anchor[0], g.anchor[1]), to, {g.scale, g.scale}, a);
}

/// A popped-out window's root drawn into its own list, at its system window's pixels, and handed to the painter for its
/// picture: only when the frame changed, or its size (a `same` frame drew it already)
void draw_popout(const MkwUiFrame* f, const MkwUiRoot& g) {
    const auto it = pop_draws.find(g.key);
    if (it == pop_draws.end() || !it->second.w || !it->second.h) return;
    PopDraw& d = it->second;
    const bool kept = f->same && d.list && d.seen + 1 == presents && d.lw == d.w && d.lh == d.h;
    d.seen = presents;
    if (kept) return;
    if (!d.list) d.list = new paint::List;
    d.list->reset((float)d.w, (float)d.h);
    draw_batches(d.list, f, g.first, g.count);
    d.lw = d.w, d.lh = d.h;
    ui::popout(g.key, d.list, d.w, d.h);
}

}  // namespace

namespace {
/// The game's page and what goes with it (the root the game hosts, what it draws over it (its prompts, over the page that
/// scrolls under them), its bar): one run (Runs)
void draw_hosted(paint::List* dl, const MkwUiFrame* f) {
    for (const uint32_t kind : {(uint32_t)MKW_UI_ROOT_HOSTED, (uint32_t)MKW_UI_ROOT_OVER_HOSTED, (uint32_t)MKW_UI_ROOT_HOSTED_BAR})
        for (uint32_t i = 0; f->roots && i < f->nroots; i++)
            if (f->roots[i].kind == kind && !runs.add(i)) draw_batches(dl, f, f->roots[i].first, f->roots[i].count);
    runs.close();
}

// In a window the native game draw already contains the last published body. Headless shots have no
// preceding UI present, so draw their own body first and never publish one for a later shot.
void draw_pause(paint::List* dl, const MkwUiFrame* f, const float pic[4], const Vec4* shot) {
    if (!pause_header_shown.load(std::memory_order_relaxed)) return;
    if (!dev.offscreen && (f->width != dev.swap_extent.width || f->height != dev.swap_extent.height)) return;
    // A windowed pair is taken before the next UI tick. Its cached body and footer
    // need a matching native marker. Headless captures have already ticked their UI.
    const bool matches = !shot || dev.offscreen || pause_scene_display() == f->pause_display;
    const bool page = f->pause_display && pause_hosted.load(std::memory_order_relaxed) && matches;
    // A queued source can still show the outgoing page. Publish the new list for the
    // next native draw, but never mix its footer with a different visit's picture.
    const uint64_t scene = shot || dev.offscreen ? 0 : pause_scene_display();
    static paint::List body;
    if (page) {
        // Annotated shots draw their own body. In a window replay restores the published surface after
        // clean readback where possible. Its fallback still publishes the next frame's native layer.
        const bool publish = !shot && !dev.offscreen;
        const bool overlay = !scene;
        bool started = false;
        Vec4 back{};
        for (uint32_t i = 0; i < f->nroots; ++i) {
            const MkwUiRoot& g = f->roots[i];
            const bool under_back = g.kind == MKW_UI_ROOT_PAUSE_BACK;
            if (g.kind != MKW_UI_ROOT_PAUSE && !under_back) continue;
            // The game has already drawn the Back label into a capture. Its fill belongs only in the underlay.
            if (overlay && !under_back) draw_batches(dl, f, g.first, g.count);
            if (!publish) continue;
            if (under_back && pic[2] > 0 && pic[3] > 0) {
                back = {(g.rect[0] - pic[0]) / pic[2], (g.rect[1] - pic[1]) / pic[3],
                        (g.rect[2] - pic[0]) / pic[2], (g.rect[3] - pic[1]) / pic[3]};
            }
            if (!started) body.reset((float)f->width, (float)f->height);
            started = true;
            draw_batches(&body, f, g.first, g.count);
        }
        if (started) ui::pause_body(&body, f->width, f->height, pic, back, f->pause_display);
    }
    const bool footer = page && (!scene || scene == f->pause_display);
    for (uint32_t i = 0; i < f->nroots; ++i) {
        const MkwUiRoot& g = f->roots[i];
        if (g.kind == MKW_UI_ROOT_PAUSE_HEADER || (g.kind == MKW_UI_ROOT_PAUSE_FOOTER && footer)) {
            draw_batches(dl, f, g.first, g.count);
        }
    }
    // Pause draws first in the new capture list. The game's blit fills the entire shot with its
    // picture, excluding the window's bars. Match that blit before ordinary window clips can join ours.
    if ((shot || dev.offscreen) && pic[2] > 0 && pic[3] > 0) {
        const Vec4 target = shot ? *shot : Vec4{0, 0, (float)f->width, (float)f->height};
        transform_since(dl, 0, 0, {pic[0], pic[1]}, {target.x, target.y}, {target.z / pic[2], target.w / pic[3]}, 1.0f);
    }
}
}  // namespace

static void draw_ui(paint::List* dl, const Vec4* shot) {
    if (!usable() || !dl) return;
    const bool draw_popouts = !shot;
    const MkwUiFrame* f = frame;
    if (!f) return;
    if (!f->same || f->serial != serial_taken) take_textures(*f);   // (a `same` frame says nothing new of them)
    serial_taken = f->serial, took_any = true;
    presents++;
    const int64_t now = prof_now();
    const float dt = world_last ? (float)std::min((now - world_last) / 1e9, 0.25) : 0.0f;
    world_last = now;
    bool world = false, depth = false;
    for (uint32_t i = 0; i < f->nroots && f->roots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_WORLD) world = true, depth |= f->roots[i].occlude == MKW_UI_OCCLUDE_DEPTH;
    // (the labels drawn in the scene: the world layer's atlas, a cell each)
    WorldLabelAtlas atlas{};
    bool scene = false;
    if (depth) {
        if (scene_gen_queued && ui::offscreen_drawn()) scene_gen_drawn = scene_gen_queued;
        scene_gen_queued = 0;
        scene = world_labels_atlas(ui::overlay_format(), &atlas);
        if (scene) {
            if (atlas.generation != scene_gen) scene_labels.clear(), scene_atlas.clear(), scene_gen = atlas.generation;
            if (!scene_list) scene_list = new paint::List;
            scene_list->reset((float)atlas.w, (float)atlas.h);
            scene_out.clear();
            scene_last = presents;
        }
    }
    if (world || !occlusion.empty()) occlusion_tick(f, scene);
    float pic[4];
    picture_rect((float)f->width, (float)f->height, host->aspect_ratio ? host->aspect_ratio() : 0.0f, pic);
    // (nothing of its own: the frame's lists alone, so the menu paints nothing outside its cards and banner, whatever
    //  the bars round a picture not of the window's shape)
    // With Insert closed, a hosted root belongs to a debug page. The pause body has a group of its own.
    // A stale Insert frame is dropped once its host stops asking for it.
    const bool closed = !ui_modal(), debug = debug_hosted.load(std::memory_order_relaxed);
    bool stray = false;
    for (uint32_t i = 0; closed && !debug && f->roots && i < f->nroots; i++)
        stray |= f->roots[i].kind == MKW_UI_ROOT_HOSTED || f->roots[i].kind == MKW_UI_ROOT_OVER_HOSTED;
    stray_hosted = stray ? stray_hosted + 1 : 0;
    if (stray_hosted > 2 && !stray_logged) {
        stray_logged = true;
        uint64_t key = 0;
        for (uint32_t i = 0; f->roots && i < f->nroots; i++)
            if (f->roots[i].kind == MKW_UI_ROOT_HOSTED) key = f->roots[i].key;
        logf("vk: UI: a hosted root (mod serial %u, node %u) in %u frames in a row with no page asked, not drawn: frame "
             "%llu (same %d, taken %llu), debug page %d, a page asked %d",
             (unsigned)(key >> 32), (unsigned)key, stray_hosted, (unsigned long long)f->serial, f->same ? 1 : 0,
             (unsigned long long)serial_taken, debug ? 1 : 0, closed ? 0 : 1);
    }
    runs.begin(dl, f, !shot);   // (the runs of groups drawn into dl, kept while the frame is unchanged: a shot's are not)
    if (!f->nroots || !f->roots) {
        if (!runs.add(kAllBatches)) draw_batches(dl, f, 0, f->nbatches);
        runs.close();
    } else {
        if (closed) draw_pause(dl, f, pic, shot);
        for (uint32_t i = 0; i < f->nroots; i++) {
            const MkwUiRoot& g = f->roots[i];
            // Draw the in-game pages here and the Insert page after the rest in draw_hosted.
            // (a window popped out is drawn into its own system window, never over the game's picture)
            if (g.kind == MKW_UI_ROOT_POPOUT) {
                if (draw_popouts) draw_popout(f, g);
                continue;
            }
            if (g.kind == MKW_UI_ROOT_PAUSE || g.kind == MKW_UI_ROOT_PAUSE_BACK
                || g.kind == MKW_UI_ROOT_PAUSE_FOOTER || g.kind == MKW_UI_ROOT_PAUSE_HEADER
                || g.kind == MKW_UI_ROOT_HOSTED_BAR
                || ((g.kind == MKW_UI_ROOT_HOSTED || g.kind == MKW_UI_ROOT_OVER_HOSTED) && (!closed || !debug)))
                continue;
            if (g.kind != MKW_UI_ROOT_WORLD) {
                if (!runs.add(i)) draw_batches(dl, f, g.first, g.count);
                continue;
            }
            runs.close();   // (a World root is drawn each present, between the runs)
            if (scene && g.occlude == MKW_UI_OCCLUDE_DEPTH && scene_label(f, g, pic, atlas)) continue;
            draw_world(dl, f, g, pic, dt);
        }
        runs.close();
    }
    if (scene) {
        for (auto it = scene_labels.begin(); it != scene_labels.end();)
            if (it->second.seen != presents) scene_atlas.give(it->second.cell, presents), it = scene_labels.erase(it);
            else ++it;
        const bool fresh = scene_gen_drawn != atlas.generation;
        if (!scene_out.empty()) ui::offscreen(scene_list, atlas.image, atlas.view, atlas.w, atlas.h, fresh), scene_gen_queued = atlas.generation;
        world_labels_publish(scene_out.data(), fresh ? 0 : scene_out.size(), atlas.generation);
        scene_published = true;
    } else if (scene_published) {
        world_labels_publish(nullptr, 0, 0), scene_published = false;
        if (scene_last && presents - scene_last >= kSceneKeep) {
            world_labels_release();
            scene_labels.clear(), scene_atlas.clear();
            scene_gen = scene_gen_drawn = scene_gen_queued = scene_last = 0;
        }
    }
    if (ui_modal() && ui_hosted()) draw_hosted(dl, f);
    runs.end();
}

bool ui_hosted() {
    const MkwUiFrame* f = usable() ? frame : nullptr;
    for (uint32_t i = 0; f && f->roots && i < f->nroots; i++)
        if (f->roots[i].kind == MKW_UI_ROOT_HOSTED) return true;
    return false;
}

void ui_draw(paint::List* dl) { draw_ui(dl, nullptr); }

void ui_draw_capture(paint::List* dl, uint32_t w, uint32_t h) {
    const MkwUiFrame* f = usable() ? frame : nullptr;
    if (!dl || !f || !f->width || !f->height || !w || !h) return;
    const float source_w = (float)f->width, source_h = (float)f->height;
    const float scale = std::min(w / source_w, h / source_h);
    const Vec2 offset((w - source_w * scale) * 0.5f, (h - source_h * scale) * 0.5f);
    // Capture draws into a newly begun list. Its first command can be filled in place; the cached
    // UI's explicit clips and its full-screen clips all start in the live UI's pixel coordinates.
    dl->set_full_clip(source_w, source_h);
    // Position and size of the whole shot in the source space, before the window fit below.
    const Vec4 shot{-offset.x / scale, -offset.y / scale, w / scale, h / scale};
    draw_ui(dl, &shot);
    transform_since(dl, 0, 0, {0.0f, 0.0f}, offset, {scale, scale}, 1.0f);
    dl->set_full_clip((float)w, (float)h);
}

}  // namespace mkwvk
