/* The System page's controller guide laid out from the controls at run time (prompt_guides.h). Everything here is in the
   guide textures' pixels (x right, y down) except the rows' and strips' places, which are the layout's own units (y up),
   as nx2/prompt_assets.py reads them from PaSystemController_00 and checks them against these tables. */
#include "prompt_guides.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>
#ifdef PG_DEBUG
#include <stdio.h>
#include <time.h>
#endif

/* ---- the page as the game has it ---- */
enum { SW_A, SW_B, SW_X, SW_Y, SW_LS, SW_RS, SW_L, SW_R, SW_ZL, SW_ZR, SW_PLUS, SW_MINUS, SW_LEFT, SW_UP, SW_RIGHT, SW_DOWN };
enum { PAD_SOUTH, PAD_EAST, PAD_WEST, PAD_NORTH, PAD_BACK, PAD_GUIDE, PAD_START, PAD_LSTICK, PAD_RSTICK, PAD_LSHOULDER,
       PAD_RSHOULDER, PAD_UP, PAD_DOWN, PAD_LEFT, PAD_RIGHT, PAD_LTRIGGER, PAD_RTRIGGER, PAD_RPADDLE1, PAD_LPADDLE1,
       PAD_RPADDLE2, PAD_LPADDLE2 };

/* the label rows (N_ZL_00, N_BtnA_00 ...): 8 a side. The d-pad's four are stacked by the game (A_CrossKey_00: up, left,
   right, down, 85 apart), as A's two, B X Y and RS's two are; each shows once its action is unlocked */
const int8_t pg_row_side[PG_ROWS] = {1, 1, 1, 1, 0, 1, 0, 1, 0, 1, 1, 0, 0, 0, 0, 0};
const float pg_row_y[PG_ROWS] = {140, -60, -160, -260, 140, -360, 340, 340, 440, 440, 240, 240, -85, 0, -170, -255};
const uint8_t pg_row_sub[PG_ROWS] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};   /* (A's Dash, RS's Reset Camera) */
/* Each action carries its secondary label when it moves to the other side. */
static int row_lines(int r) { return 1 + pg_row_sub[r]; }
/* the label strips (P_LineZL_01 ... P_LineRStick_01), in nx2/prompt_assets.py GUIDE_STRIPS' order */
const PgStripPane pg_strips[PG_STRIPS] = {
    {0, 1, 440}, {0, 1, 340}, {0, 1, 240}, {0, 1, 140}, {0, 4, -120},
    {1, 1, 440}, {1, 1, 340}, {1, 1, 240}, {1, 2, 90}, {1, 3, -160}, {1, 2, -410},
};
const int pg_nstrips = 11;
static const float strip_h_game[PG_STRIPS] = {90, 90, 90, 90, 410, 90, 90, 90, 190, 290, 190};
/* The game still shows and hides these panes with their original actions. Reserve them for those actions when a row
   stays in their column before fitting groups that need a spare pane. */
static const unsigned strip_actions[PG_STRIPS] = {
    1u << SW_ZL, 1u << SW_L, 1u << SW_MINUS, 1u << SW_LS,
    1u << SW_LEFT | 1u << SW_UP | 1u << SW_RIGHT | 1u << SW_DOWN,
    1u << SW_ZR, 1u << SW_R, 1u << SW_PLUS,
    1u << SW_A, 1u << SW_B | 1u << SW_X | 1u << SW_Y, 1u << SW_RS,
};

static uint32_t face_word(const uint8_t *data) {
    return (uint32_t)data[0] | (uint32_t)data[1] << 8 | (uint32_t)data[2] << 16 | (uint32_t)data[3] << 24;
}

static float face_coordinate(const uint8_t *data) {
    const uint32_t bits = face_word(data);
    float value;
    memcpy(&value, &bits, sizeof value);
    return value;
}

int pg_read_face(const uint8_t *data, size_t size, PgFace *face) {
    static const uint8_t magic[] = {'H', 'P', 'G', 'F', 1, 0, 0, 0};
    const size_t boxes = sizeof magic + 16 * PG_PADS;
    if (!data || !face || size < boxes + 4 || memcmp(data, magic, sizeof magic) != 0) return 0;
    const uint32_t count = face_word(data + boxes);
    if (count > PG_KEEP || size != boxes + 4 + 16 * count) return 0;

    PgFace parsed = {0};
    for (int p = 0; p < PG_PADS; ++p) {
        const uint8_t *entry = data + sizeof magic + 16 * p;
        if (entry[12] > 1 || entry[13] > 2 || entry[14] || entry[15]) return 0;
        const float x = face_coordinate(entry), y = face_coordinate(entry + 4), r = face_coordinate(entry + 8);
        if (!isfinite(x) || !isfinite(y) || !isfinite(r) || x < 0 || x > PG_W || y < 0 || y > PG_H || r < 0 || r > PG_W)
            return 0;
        parsed.part[p] = (PgPart){x, y, r, entry[12], entry[13]};
    }
    parsed.nkeep = (int)count;
    for (uint32_t i = 0; i < count; ++i) {
        const uint8_t *entry = data + boxes + 4 + 16 * i;
        const float x0 = face_coordinate(entry), y0 = face_coordinate(entry + 4);
        const float x1 = face_coordinate(entry + 8), y1 = face_coordinate(entry + 12);
        if (!(0 <= x0 && x0 < x1 && x1 <= PG_W && 0 <= y0 && y0 < y1 && y1 <= PG_H)) return 0;
        parsed.keep[i][0] = x0;
        parsed.keep[i][1] = y0;
        parsed.keep[i][2] = x1;
        parsed.keep[i][3] = y1;
    }
    *face = parsed;
    return 1;
}

int pg_prepare_startup(const uint8_t *geometry, size_t size, const int *bind, PgStartupPlacement *result,
                       uint8_t *const textures[PG_GUIDE_TEXTURES], const size_t lengths[PG_GUIDE_TEXTURES],
                       const int gobs[PG_GUIDE_TEXTURES]) {
    /* The stock line layers are shown with their actions as progress unlocks them. */
    static const uint8_t texture_of[PG_ROWS] = {0, 0, 0, 0, 0, 0, 4, 4, 0, 2, 0, 1, 3, 3, 3, 3};
    if (!bind || !result || !textures || !lengths || !gobs) return 0;
    for (int t = 0; t < PG_GUIDE_TEXTURES; ++t) {
        const int height = gobs[t];
        if (!textures[t] || height <= 0 || height > 32 || (height & (height - 1)) != 0 ||
            lengths[t] != pg_bc4_size(PG_W, PG_H, height)) return 0;
    }
    PgFace face;
    if (!pg_read_face(geometry, size, &face)) return 0;
    PgLayout layout;
    if (!pg_solve(&face, bind, NULL, &layout) || layout.conflicts) return 0;
    uint8_t *pixels = (uint8_t *)malloc((size_t)PG_W * PG_H);
    if (!pixels) return 0;
    for (int t = 0; t < PG_GUIDE_TEXTURES; ++t) {
        int rows = 0;
        for (int b = 0; b < PG_ROWS; ++b) if (texture_of[b] == t) rows |= 1 << b;
        pg_draw_rows(&layout, pixels, rows);
        pg_bc4(pixels, PG_W, PG_H, gobs[t], textures[t]);
    }
    free(pixels);
    memcpy(result->row_y, layout.row_y, sizeof result->row_y);
    memcpy(result->row_side, layout.row_side, sizeof result->row_side);
    memcpy(result->strip_y, layout.strip_y, sizeof result->strip_y);
    memcpy(result->strip_h, layout.strip_h, sizeof result->strip_h);
    return 1;
}

#define PITCH 100.0f          /* a row, layout units */
#define TOP_Y 440.0f          /* the first row's y */
#define BOTTOM_Y (-460.0f)    /* the lowest a row goes (RS's Reset Camera) */
#define BAR_HALF 47.0f        /* a bar reaches this far above and below its rows' middles (guide pixels) */
#define LINE_HALF 3.0f        /* a line is 6 pixels wide */
#define DOT_R 9.0f
#define FRAME_HALF 3.0f       /* a frame's stroke */
#define CLEAR 8.0f            /* a line keeps this far off a control it does not go to */
#define FRAME_CLEAR 14.0f      /* clearance to a nearby frame; wide enough to read as a separate line */
#define SPACING 14.0f         /* two lines side by side keep this far apart */
#define GAP 9.0f              /* a line's piece keeps this far off another line's */
#define MINLEG 14.0f          /* the shortest last piece of a line coming to a control from above or below */
#define BEND 60.0f            /* a bend costs as much as this much length */
#define CONFLICT 100000.0f
#define HOP_COST 20000.0f      /* a line jumping another: only when nothing else will do */
#define HOP_R 11.0f            /* the jump's half width */
#define HOP_M (HOP_R + LINE_HALF + GAP)   /* (no jump this near a piece's end or a corner) */
#ifndef PG_TRIES
#define PG_TRIES 160   /* the most orders tried for one page */
#endif

static const float bar_x[2][2] = {{141, 151}, {1405, 1415}};   /* each side's bars: left and right edges */

float pg_guide_y(float label_y) { return 825.7f - label_y * 1.1107f; }

/* ---- the controls' groups ---- */
static int group_of(int p) {
    switch (p) {
    case PAD_SOUTH: case PAD_EAST: case PAD_WEST: case PAD_NORTH: return 0;
    case PAD_UP: case PAD_DOWN: case PAD_LEFT: case PAD_RIGHT: return 1;
    case PAD_LSHOULDER: case PAD_LTRIGGER: return 2;
    case PAD_RSHOULDER: case PAD_RTRIGGER: return 3;
    default: return -1;
    }
}

static int bits(unsigned m) {
    int n = 0;
    for (; m; m &= m - 1) n++;
    return n;
}

/* ---- a cluster: the label rows on one side that share one bar and one line ---- */
typedef struct {
    int side, rows;      /* rows: a mask of HOS_SW bits */
    int nrows;           /* label lines, Dash and Reset Camera counted */
    int target;          /* a frame (100 + its index), a pad input, or -1: no line */
    float ty;            /* where its target is (guide y), for the order */
    int first;           /* its first row in the game's order (for ties) */
    float top;           /* the first row's y (layout units) once placed */
} Cluster;

typedef struct Maze Maze;

typedef struct {
    const PgFace *face;
    Maze *maze;          /* (the maze's room, one for the solve) */
    PgFrame frame[4];
    int frame_group[4], frame_pads[4], nframe;
    Cluster cl[PG_ROWS];
    int ncl;
    int order[2][PG_ROWS], nside[2];
    int quick;           /* (while orders are tried: no three-bend lines, the maze's at the end) */
    PgArea area;         /* where lines may go */
    float frame_clear;   /* (a line off a frame not its own: the game's own page as close as the game has it) */
    int8_t side[PG_ROWS];   /* each row's side here (assign_sides: a group's labels on its controls' side), -1 hidden */
} Page;

/* the rows of a side in the game's order (top first) */
static int game_rank(int r) {
    /* (rows in a side by their y, A's rows before B's etc. as the alignment stacks them) */
    return (int)(-pg_row_y[r] * 10) + r;
}

/* ---- geometry ---- */
typedef struct {
    float x0, y0, x1, y1;   /* an axis-aligned piece of a line: x0 == x1 or y0 == y1, x0 <= x1, y0 <= y1 */
} Seg;

static Seg seg(float ax, float ay, float bx, float by) {
    Seg s = {fminf(ax, bx), fminf(ay, by), fmaxf(ax, bx), fmaxf(ay, by)};
    return s;
}

/* the distance from a point to a piece */
static float seg_dist(const Seg *s, float x, float y) {
    const float dx = x < s->x0 ? s->x0 - x : x > s->x1 ? x - s->x1 : 0;
    const float dy = y < s->y0 ? s->y0 - y : y > s->y1 ? y - s->y1 : 0;
    return sqrtf(dx * dx + dy * dy);
}

/* whether a piece comes within m of a box */
static int seg_box(const Seg *s, float x0, float y0, float x1, float y1, float m) {
    return s->x1 >= x0 - m && s->x0 <= x1 + m && s->y1 >= y0 - m && s->y0 <= y1 + m;
}

/* whether a piece comes within m of a frame's outline or inside it */
static int seg_frame(const Seg *s, const PgFrame *f, float m) {
    if (!f->diamond) return seg_box(s, f->cx - f->a, f->cy - f->b, f->cx + f->a, f->cy + f->b, m);
    /* (a diamond: |dx| + |dy| <= a; the piece's least of it) */
    float best = 1e9f;
    if (s->y0 == s->y1) {
        const float dx = f->cx < s->x0 ? s->x0 - f->cx : f->cx > s->x1 ? f->cx - s->x1 : 0;
        best = dx + fabsf(s->y0 - f->cy);
    } else {
        const float dy = f->cy < s->y0 ? s->y0 - f->cy : f->cy > s->y1 ? f->cy - s->y1 : 0;
        best = dy + fabsf(s->x0 - f->cx);
    }
    return best <= f->a + m * 1.41421356f;
}

/* how far a point is out of a frame's outline (in it: below 0) */
static float frame_room(const PgFrame *f, float x, float y) {
    const float u = fabsf(x - f->cx), v = fabsf(y - f->cy);
    if (f->diamond) return (u + v - f->a) * 0.70710678f;
    return u - f->a > v - f->b ? u - f->a : v - f->b;
}

/* near its end (within NEAR_END, either way), a line may come as close to a frame as its control is (a shoulder button
   just over the face buttons' frame: a line to it has to), less a pixel; m elsewhere */
#define NEAR_END 60.0f
static float end_clear(const PgFrame *f, float x, float y, float m) {
    const float room = frame_room(f, x, y) - 1;
    return room >= m ? m : room > 0.5f ? room : 0.5f;
}

/* whether a piece comes within m of a frame, and within me of it near (ex, ey) */
static int seg_frame_end(const Seg *s, const PgFrame *f, float m, float me, float ex, float ey) {
    if (me >= m) return seg_frame(s, f, m);
    if (seg_frame(s, f, me)) return 1;
    /* (the piece's parts out of the square round the end: up to two, by the full clearance) */
    const int lvl = s->y0 == s->y1;
    const float a = lvl ? s->x0 : s->y0, b = lvl ? s->x1 : s->y1, c = lvl ? ex : ey;
    const float across = lvl ? fabsf(s->y0 - ey) : fabsf(s->x0 - ex);
    if (across >= NEAR_END) return seg_frame(s, f, m);
    const float lo = c - NEAR_END, hi = c + NEAR_END;
    if (a < lo) {
        const Seg t = lvl ? (Seg){a, s->y0, lo < b ? lo : b, s->y0} : (Seg){s->x0, a, s->x0, lo < b ? lo : b};
        if (seg_frame(&t, f, m)) return 1;
    }
    if (b > hi) {
        const Seg t = lvl ? (Seg){hi > a ? hi : a, s->y0, b, s->y0} : (Seg){s->x0, hi > a ? hi : a, s->x0, b};
        if (seg_frame(&t, f, m)) return 1;
    }
    return 0;
}

/* how two lines' pieces meet: 1 when they cross, touch, or run side by side too close */
static int seg_clash(const Seg *a, const Seg *b) {
    const int ah = a->y0 == a->y1, bh = b->y0 == b->y1;
    if (ah != bh) {
        const Seg *h = ah ? a : b, *v = ah ? b : a;
        return v->x0 >= h->x0 - GAP && v->x0 <= h->x1 + GAP && h->y0 >= v->y0 - GAP && h->y0 <= v->y1 + GAP;
    }
    if (ah) return fabsf(a->y0 - b->y0) < SPACING && a->x1 >= b->x0 - GAP && b->x1 >= a->x0 - GAP;
    return fabsf(a->x0 - b->x0) < SPACING && a->y1 >= b->y0 - GAP && b->y1 >= a->y0 - GAP;
}

/* ---- the frames: one round each group of controls with two or more of them bound ---- */
static void make_frames(Page *pg, const int *bind) {
    const PgFace *f = pg->face;
    int used[4] = {0};
    for (int r = 0; r < PG_ROWS; r++) {
        const int p = bind[r];
        if (pg_row_side[r] < 0 || p < 0 || p >= PG_PADS || !f->part[p].on) continue;
        const int g = group_of(p);
        if (g >= 0) used[g] |= 1 << p;
    }
    pg->nframe = 0;
    for (int g = 0; g < 4; g++) {
        if (bits((unsigned)used[g]) < 2) continue;
        PgFrame fr = {0};
        if (g <= 1) {   /* (the face buttons, the d-pad: a diamond round all four, as the game's) */
            static const int four[2][4] = {{PAD_SOUTH, PAD_EAST, PAD_WEST, PAD_NORTH}, {PAD_UP, PAD_DOWN, PAD_LEFT, PAD_RIGHT}};
            float sx = 0, sy = 0;
            int n = 0;
            for (int i = 0; i < 4; i++)
                if (f->part[four[g][i]].on) sx += f->part[four[g][i]].x, sy += f->part[four[g][i]].y, n++;
            fr.cx = sx / n, fr.cy = sy / n;
            float k = 0;
            for (int i = 0; i < 4; i++) {
                const PgPart *q = &f->part[four[g][i]];
                if (!q->on) continue;
                const float d = fabsf(q->x - fr.cx) + fabsf(q->y - fr.cy) + q->r * 1.41421356f + 6;
                if (d > k) k = d;
            }
            fr.a = fr.b = k;
            fr.diamond = 1;
        } else {   /* (a shoulder's two: a box round both, the points on the outline) */
            float x0 = 1e9f, y0 = 1e9f, x1 = -1e9f, y1 = -1e9f;
            for (int p = 0; p < PG_PADS; p++) {
                if (!(used[g] >> p & 1)) continue;
                const PgPart *q = &f->part[p];
                x0 = fminf(x0, q->x - q->r), y0 = fminf(y0, q->y - q->r), x1 = fmaxf(x1, q->x + q->r), y1 = fmaxf(y1, q->y + q->r);
            }
            fr.cx = (x0 + x1) / 2, fr.cy = (y0 + y1) / 2;
            fr.a = (x1 - x0) / 2 + 14, fr.b = (y1 - y0) / 2 + 14;
        }
        pg->frame_group[pg->nframe] = g;
        pg->frame_pads[pg->nframe] = used[g];
        pg->frame[pg->nframe++] = fr;
    }
}

/* whether a point is inside a frame (a diamond's own shape, not its box) */
static int in_frame(const PgFrame *f, float x, float y) {
    const float u = fabsf(x - f->cx), v = fabsf(y - f->cy);
    return f->diamond ? u + v <= f->a : u <= f->a && v <= f->b;
}

/* whether control q is group k's own: its target, or a control inside its frame (the frame stands for it) */
static int own_part(const Page *pg, const Cluster *k, int q, int *in) {
    *in = 0;
    if (k->target >= 100) {
        const PgFrame *fr = &pg->frame[k->target - 100];
        *in = (pg->frame_pads[k->target - 100] >> q & 1) || in_frame(fr, pg->face->part[q].x, pg->face->part[q].y);
        return *in;
    }
    return q == k->target;
}

static int frame_of_group(const Page *pg, int g) {
    for (int i = 0; i < pg->nframe; i++)
        if (pg->frame_group[i] == g) return i;
    return -1;
}

/* the label groups: rows of one side whose controls share a frame, or the same control */
static void make_clusters(Page *pg, const int *bind) {
    const PgFace *f = pg->face;
    int key[PG_ROWS];
    for (int r = 0; r < PG_ROWS; r++) {
        const int p = bind[r];
        key[r] = -1;
        if (pg->side[r] < 0) continue;
        if (p < 0 || p >= PG_PADS || !f->part[p].on) {
            key[r] = 2000 + r;   /* (a paddle, not on the picture: a bar of its own, no line) */
            continue;
        }
        const int fr = group_of(p) >= 0 ? frame_of_group(pg, group_of(p)) : -1;
        key[r] = fr >= 0 ? 1000 + fr : p;
    }
    int rows_by_rank[PG_ROWS], n = 0;
    for (int r = 0; r < PG_ROWS; r++)
        if (key[r] >= 0) rows_by_rank[n++] = r;
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0 && game_rank(rows_by_rank[j]) < game_rank(rows_by_rank[j - 1]); j--) {
            const int t = rows_by_rank[j];
            rows_by_rank[j] = rows_by_rank[j - 1], rows_by_rank[j - 1] = t;
        }
    pg->ncl = 0;
    for (int i = 0; i < n; i++) {
        const int r = rows_by_rank[i];
        int c = 0;
        for (; c < pg->ncl; c++)
            if (pg->cl[c].side == pg->side[r] && key[(int)__builtin_ctz((unsigned)pg->cl[c].rows)] == key[r]) break;
        if (c == pg->ncl) {
            Cluster *k = &pg->cl[pg->ncl++];
            memset(k, 0, sizeof *k);
            k->side = pg->side[r];
            k->first = i;
            const int p = bind[r];
            if (key[r] >= 2000) k->target = -1, k->ty = 1e6f;
            else if (key[r] >= 1000) k->target = 100 + (key[r] - 1000), k->ty = pg->frame[key[r] - 1000].cy;
            else k->target = p, k->ty = f->part[p].y;
        }
        pg->cl[c].rows |= 1 << r;
        pg->cl[c].nrows += row_lines(r);
    }
}

/* ---- the sides ---- */
/* Which side each action goes on. Keep at most eight main labels per side. Either side has room for the
   two secondary labels as well. One group's rows (bound
   to one frame, or to one control) stay together, on the side of their controls; the fewest rows moved from the game's
   side breaks ties, so the game's own controls keep the game's own sides. With no way to keep each group whole, groups
   are split by control, then by row */
#define SPLIT_COST 1500.0f   /* a group's labels on both sides: as bad as this much longer lines */
#define WRONG_SIDE 100000.0f /* a label away from its control's side (left half: left): only when that side's slots run out */
static void assign_sides(Page *pg, const int *bind) {
    const PgFace *f = pg->face;
    int cap[2] = {0, 0};   /* (each side's panes: its labels, at most) */
    for (int r = 0; r < PG_ROWS; r++) {
        const int p = bind[r];
        /* (no input bound: no label; one the picture does not show, a paddle: its label with no line) */
        pg->side[r] = p >= 0 && p < PG_PADS ? pg_row_side[r] : -1;
        if (pg_row_side[r] >= 0) cap[pg_row_side[r]]++;
    }
    float overall = 1e30f;
    int8_t best_side[PG_ROWS];
    memcpy(best_side, pg->side, sizeof best_side);
    for (int split = 0; split < 3; split++) {
        int unit_rows[PG_ROWS], n = 0, key_of[PG_ROWS];
        float unit_x[PG_ROWS];
        int game_left[PG_ROWS];
        for (int r = 0; r < PG_ROWS; r++) {
            if (pg->side[r] < 0) continue;
            const int p = bind[r];
            const int on = p >= 0 && p < PG_PADS && f->part[p].on;
            int key = 2000 + r;
            if (on && split < 2) {
                const int fr = split == 0 && group_of(p) >= 0 ? frame_of_group(pg, group_of(p)) : -1;
                key = fr >= 0 ? 1000 + fr : p;
            }
            int u = 0;
            while (u < n && key_of[u] != key) u++;
            if (u == n) {
                key_of[n] = key, unit_rows[n] = 0, game_left[n] = 0, n++;
                unit_x[u] = !on ? PG_W / 2.0f : key >= 1000 && key < 2000 ? pg->frame[key - 1000].cx : f->part[p].x;
            }
            unit_rows[u] |= 1 << r;
            game_left[u] += pg_row_side[r] == 0;
        }
        float best = 1e30f;
        unsigned pick = 0;
        for (unsigned m = 0; m < 1u << n; m++) {   /* (m: the units on the left) */
            int rows = 0, all = 0;
            float cost = 0;
            for (int u = 0; u < n && cost < best; u++) {
                const int nr = __builtin_popcount((unsigned)unit_rows[u]);
                all += nr;
                if (m >> u & 1) {
                    rows += nr;
                    cost += nr * (unit_x[u] - bar_x[0][1] + (unit_x[u] > PG_W / 2.0f ? WRONG_SIDE : 0)) + (nr - game_left[u]);
                } else {
                    cost += nr * (bar_x[1][0] - unit_x[u] + (unit_x[u] < PG_W / 2.0f ? WRONG_SIDE : 0)) + game_left[u];
                }
            }
            if (rows <= cap[0] && all - rows <= cap[1] && cost < best) best = cost, pick = m;
        }
        if (best >= 1e29f) continue;
        /* (a group split only when that saves much more than the second bar and line it costs) */
        int8_t side[PG_ROWS];
        memcpy(side, pg->side, sizeof side);
        for (int u = 0; u < n; u++)
            for (int r = 0; r < PG_ROWS; r++)
                if (unit_rows[u] >> r & 1) side[r] = (int8_t)!(pick >> u & 1);
        int halves = 0;   /* (groups now on both sides) */
        for (int g = 0; g < 2000 && split > 0; g++) {
            int on[2] = {0, 0};
            for (int r = 0; r < PG_ROWS; r++) {
                const int p = bind[r];
                if (pg_row_side[r] < 0 || p < 0 || p >= PG_PADS || !f->part[p].on) continue;
                const int gr = group_of(p) >= 0 ? frame_of_group(pg, group_of(p)) : -1;
                const int key = gr >= 0 ? 1000 + gr : p;
                if (key == g) on[side[r]] = 1;
            }
            halves += on[0] && on[1];
        }
        best += SPLIT_COST * halves;
        if (best < overall) overall = best, memcpy(best_side, side, sizeof best_side);
    }
    memcpy(pg->side, best_side, sizeof best_side);
}

/* ---- the rows' places ---- */
static int as_game_order(const Page *pg) {
    /* (the game's rows, its shoulders' two in one group as the d-pad's and the face buttons' are) */
    static const int game[2][4] = {
        {1 << SW_ZL | 1 << SW_L, 1 << SW_MINUS, 1 << SW_LS, 1 << SW_LEFT | 1 << SW_UP | 1 << SW_RIGHT | 1 << SW_DOWN},
        {1 << SW_ZR | 1 << SW_R, 1 << SW_PLUS, 1 << SW_A | 1 << SW_B | 1 << SW_X | 1 << SW_Y, 1 << SW_RS}};
    for (int s = 0; s < 2; s++) {
        if (pg->nside[s] != 4) return 0;
        for (int i = 0; i < 4; i++)
            if (pg->cl[pg->order[s][i]].rows != game[s][i]) return 0;
    }
    return 1;
}

static void place(Page *pg, int game) {
    for (int s = 0; s < 2; s++) {
        const int n = pg->nside[s];
        float y = TOP_Y;
        for (int i = 0; i < n; i++) {
            Cluster *k = &pg->cl[pg->order[s][i]];
            k->top = y;
            y -= PITCH * k->nrows;
        }
        if (game) {   /* (the game's own places: the d-pad's rows lower down) */
            for (int i = 0; i < n; i++) {
                Cluster *k = &pg->cl[pg->order[s][i]];
                k->top = -1e9f;
                for (int r = 0; r < PG_ROWS; r++)
                    if (k->rows >> r & 1) k->top = fmaxf(k->top, pg_row_y[r]);
            }
            continue;
        }
        /* each group's middle level with its control, as near as the order and the page allow: least squares with
           the tops kept a group apart (z: the top plus the rows above it, which must not rise down the side) */
        float z[PG_ROWS], w[PG_ROWS], above = 0;
        for (int i = 0; i < n; i++) {
            const Cluster *k = &pg->cl[pg->order[s][i]];
            const float span = PITCH * (k->nrows - 1);
            const float want = k->target >= 0 ? (825.7f - k->ty) / 1.1107f + span / 2 : k->top;
            z[i] = want + above, w[i] = k->target >= 0 ? (float)k->nrows : 0.05f;
            above += PITCH * k->nrows;
        }
        float bz[PG_ROWS], bw[PG_ROWS];
        int bn[PG_ROWS], nb = 0;
        for (int i = 0; i < n; i++) {   /* (blocks merged while one rises above the one before) */
            bz[nb] = z[i], bw[nb] = w[i], bn[nb] = 1, nb++;
            while (nb > 1 && bz[nb - 1] > bz[nb - 2]) {
                const float tw = bw[nb - 2] + bw[nb - 1];
                bz[nb - 2] = (bz[nb - 2] * bw[nb - 2] + bz[nb - 1] * bw[nb - 1]) / tw, bw[nb - 2] = tw, bn[nb - 2] += bn[nb - 1];
                nb--;
            }
        }
        above = 0;
        for (int b = 0, i = 0; b < nb; b++)
            for (int j = 0; j < bn[b]; j++, i++) {
                Cluster *k = &pg->cl[pg->order[s][i]];
                const float lo = BOTTOM_Y + PITCH * (n > 0 ? 0 : 0);
                float t = roundf((bz[b] - above) / 10) * 10;
                (void)lo;
                k->top = t;
                above += PITCH * k->nrows;
            }
        /* (inside the page: the whole side moved down from the top, then up from the bottom) */
        float shift = 0;
        if (n) {
            const Cluster *first = &pg->cl[pg->order[s][0]], *last = &pg->cl[pg->order[s][n - 1]];
            if (first->top > TOP_Y) shift = TOP_Y - first->top;
            for (int i = 0; i < n; i++) pg->cl[pg->order[s][i]].top += shift;
            const float bottom = last->top - PITCH * (last->nrows - 1);
            if (bottom < BOTTOM_Y)
                for (int i = 0, up = 0; i < n; i++) (void)up;
        }
        /* (a side too low: each group pushed up from the bottom, never closer than a group apart) */
        float ceiling = BOTTOM_Y;
        for (int i = n - 1; i >= 0; i--) {
            Cluster *k = &pg->cl[pg->order[s][i]];
            const float span = PITCH * (k->nrows - 1);
            if (k->top - span < ceiling) k->top = ceiling + span;
            ceiling = k->top + PITCH;
        }
        for (int i = 1; i < n; i++) {   /* (and from the top again, the rows a pitch apart) */
            Cluster *p = &pg->cl[pg->order[s][i - 1]], *k = &pg->cl[pg->order[s][i]];
            if (k->top > p->top - PITCH * p->nrows) k->top = p->top - PITCH * p->nrows;
        }
    }
}

/* ---- the lines ---- */
typedef struct {
    Seg s[PG_PTS - 1];
    int n;
    float pts[PG_PTS][2];
    int npts;
    float cost;
    int conflicts;
    int hops;   /* (crossings drawn as a jump over the other line: the last resort) */
} Path;

typedef struct {
    float x, y, lo, hi;   /* where it ends; lo..hi: the range it may end in along the outline (lo == hi: fixed) */
    int kind;             /* 0 from the side (the bar's), 1 from above, 2 from below, 3 from the far side (round it: the maze's) */
} End;

static int ends_of(const Page *pg, const Cluster *k, End *e) {
    const float dir = k->side == 0 ? 1.0f : -1.0f;
    int n = 0;
    if (k->target >= 100) {
        const PgFrame *f = &pg->frame[k->target - 100];
        if (f->diamond) {
            e[n++] = (End){f->cx - dir * f->a, f->cy, f->cy, f->cy, 0};
            e[n++] = (End){f->cx, f->cy - f->b, f->cx, f->cx, 1};
            e[n++] = (End){f->cx, f->cy + f->b, f->cx, f->cx, 2};
            e[n++] = (End){f->cx + dir * f->a, f->cy, f->cy, f->cy, 3};
        } else {
            e[n++] = (End){f->cx - dir * f->a, f->cy, f->cy - f->b + 14, f->cy + f->b - 14, 0};
            e[n++] = (End){f->cx, f->cy - f->b, f->cx - f->a + 14, f->cx + f->a - 14, 1};
            e[n++] = (End){f->cx, f->cy + f->b, f->cx - f->a + 14, f->cx + f->a - 14, 2};
            e[n++] = (End){f->cx + dir * f->a, f->cy, f->cy - f->b + 14, f->cy + f->b - 14, 3};
        }
    } else if (k->target >= 0) {
        const PgPart *q = &pg->face->part[k->target];
        if (k->target == PAD_LSTICK || k->target == PAD_RSTICK) {   /* (a stick: to its middle, as the game's) */
            e[n++] = (End){q->x, q->y, q->y, q->y, 0};
            e[n++] = (End){q->x, q->y, q->x, q->x, 1};
            e[n++] = (End){q->x, q->y, q->x, q->x, 2};
        } else if (q->r > 0) {
            e[n++] = (End){q->x - dir * q->r, q->y, q->y, q->y, 0};
            e[n++] = (End){q->x, q->y - q->r, q->x, q->x, 1};
            e[n++] = (End){q->x, q->y + q->r, q->x, q->x, 2};
            e[n++] = (End){q->x + dir * q->r, q->y, q->y, q->y, 3};
        } else {   /* (a point on the outline: from above, or from below for a paddle behind a grip) */
            e[n++] = (End){q->x, q->y, q->x, q->x, q->from == 2 ? 2 : 1};
        }
    }
    return n;
}

static void path_add(Path *p, float x, float y) {
    if (p->npts) {
        const float px = p->pts[p->npts - 1][0], py = p->pts[p->npts - 1][1];
        if (px == x && py == y) return;
        p->s[p->n++] = seg(px, py, x, y);
    }
    p->pts[p->npts][0] = x, p->pts[p->npts][1] = y;
    p->npts++;
}

/* conflicts of a path with the controls it does not go to, the frames, the boxes to keep off and the lines laid */
#ifdef PG_DEBUG
static int why;   /* (the reasons printed, for the final count) */
#define WHY(...) (why ? (void)fprintf(stderr, "    why: " __VA_ARGS__) : (void)0)
#else
#define WHY(...) ((void)0)
#endif
/* a crossing of two pieces at right angles, clear of both pieces' ends: one a jump can take (*x, *y: where) */
static int hop_at(const Seg *a, const Seg *b, float *x, float *y) {
    const int ah = a->y0 == a->y1, bh = b->y0 == b->y1;
    if (ah == bh) return 0;
    const Seg *h = ah ? a : b, *v = ah ? b : a;
    if (!(v->x0 > h->x0 + HOP_M && v->x0 < h->x1 - HOP_M && h->y0 > v->y0 + HOP_M && h->y0 < v->y1 - HOP_M)) return 0;
    *x = v->x0, *y = h->y0;
    return 1;
}

/* what is wrong with a line among the others: the conflicts, and (hops not NULL) the crossings a jump takes counted
   there instead */
static int path_conflicts(const Page *pg, const Cluster *k, const Path *p, const Path *laid, int nlaid, int *hops) {
    const PgFace *f = pg->face;
    int c = 0;
    if (hops) *hops = 0;
    for (int i = 0; i < p->n; i++) {
        const Seg *s = &p->s[i];
        const int last = i == p->n - 1;
        if (s->y0 < pg->area.top || s->y1 > pg->area.bottom || s->x0 < pg->area.left || s->x1 > pg->area.right)
            c++, WHY("piece %d off the page\n", i);
        for (int q = 0; q < PG_PADS; q++) {
            if (!f->part[q].on) continue;
            int in;
            const int mine = own_part(pg, k, q, &in);
            if (in) continue;   /* (inside its own frame: the frame's outline is checked) */
            if (mine && (last || q == PAD_LSTICK || q == PAD_RSTICK)) continue;   /* (a line goes over its stick to the middle) */
            if (seg_dist(s, f->part[q].x, f->part[q].y) < f->part[q].r + (mine ? 1 : CLEAR)) c++, WHY("piece %d by part %d\n", i, q);
        }
        for (int j = 0; j < pg->nframe; j++) {
            if (k->target == 100 + j && last) continue;
            const float m = k->target == 100 + j ? 0.5f : pg->frame_clear, *e = p->pts[p->npts - 1];
            if (seg_frame_end(s, &pg->frame[j], m, end_clear(&pg->frame[j], e[0], e[1], m), e[0], e[1]))
                c++, WHY("piece %d by frame %d\n", i, j);
        }
        for (int j = 0; j < f->nkeep; j++)
            if (seg_box(s, f->keep[j][0], f->keep[j][1], f->keep[j][2], f->keep[j][3], CLEAR)) c++, WHY("piece %d by keep %d\n", i, j);
        for (int t = i + 2; t < p->n; t++)   /* (a line never comes back on itself: no loop, no piece over its own) */
            if (seg_clash(s, &p->s[t])) c++, WHY("piece %d by its own piece %d\n", i, t);
        if (i + 1 < p->n) {   /* (nor turns back along its last piece) */
            const float *a = p->pts[i], *b = p->pts[i + 1], *e = p->pts[i + 2];
            if ((b[0] - a[0]) * (e[0] - b[0]) < 0 || (b[1] - a[1]) * (e[1] - b[1]) < 0) c++, WHY("piece %d doubles back\n", i);
        }
        for (int l = 0; l < nlaid; l++)
            for (int t = 0; t < laid[l].n; t++) {
                /* (two lines to one control meet at its end, from two ways: no crossing) */
                const float *ea = p->pts[p->npts - 1], *eb = laid[l].pts[laid[l].npts - 1];
                if (last && t == laid[l].n - 1 && fabsf(ea[0] - eb[0]) < 1 && fabsf(ea[1] - eb[1]) < 1 &&
                    (s->y0 == s->y1) != (laid[l].s[t].y0 == laid[l].s[t].y1))
                    continue;
                if (!seg_clash(s, &laid[l].s[t])) continue;
                float hx, hy;
                if (hops && hop_at(s, &laid[l].s[t], &hx, &hy)) (*hops)++, WHY("piece %d jumps line %d piece %d\n", i, l, t);
                else c++, WHY("piece %d by line %d piece %d\n", i, l, t);
            }
    }
    return c;
}

/* a line's conflicts and jumps, and what they cost */
static void score(const Page *pg, const Cluster *k, Path *p, const Path *laid, int nlaid) {
    p->conflicts = path_conflicts(pg, k, p, laid, nlaid, &p->hops);
    p->cost += CONFLICT * p->conflicts + HOP_COST * p->hops;
}

static float path_len(const Path *p) {
    float len = 0;
    for (int i = 0; i < p->n; i++) {
        const float l = (p->s[i].x1 - p->s[i].x0) + (p->s[i].y1 - p->s[i].y0);
        if (p->n > 1 && l < MINLEG) len += CONFLICT;   /* (no jogs: every piece of a bent line a real one) */
        len += l;
    }
    return len + BEND * (p->n - 1);
}

/* the cheapest way for a group's line: straight, one bend (to a control from above or below) or two (to its side) */
static Path route(const Page *pg, const Cluster *k, const Path *laid, int nlaid) {
    Path best = {0};
    best.cost = 1e30f;
    if (k->target < 0) return best;
    const int s = k->side;
    const float dir = s == 0 ? 1.0f : -1.0f, x0 = s == 0 ? bar_x[0][1] : bar_x[1][0];
    const float gtop = pg_guide_y(k->top), gbot = pg_guide_y(k->top - PITCH * (k->nrows - 1));
    const float elo = k->nrows > 1 ? gtop - BAR_HALF + 14 : gtop, ehi = k->nrows > 1 ? gbot + BAR_HALF - 14 : gtop;
    End ends[4];
    const int ne = ends_of(pg, k, ends);
    for (int ei = 0; ei < ne; ei++) {
        const End *e = &ends[ei];
        if (e->kind == 3 || dir * (e->x - x0) < 4) continue;   /* (round to its far side: the maze's; behind the bar) */
        float ys[24];
        int ny = 0;
        if (e->kind == 0) {
            /* straight: a level both the bar and the end reach */
            const float lo = fmaxf(elo, e->lo), hi = fminf(ehi, e->hi);
            if (lo <= hi) {
                const float mid = fminf(fmaxf(e->y, lo), hi);
                ys[ny++] = mid;
                for (float d = 14; d < 200 && ny < 24; d += 14) {
                    if (mid - d >= lo) ys[ny++] = mid - d;
                    if (mid + d <= hi && ny < 24) ys[ny++] = mid + d;
                }
                for (int i = 0; i < ny; i++) {
                    Path p = {0};
                    path_add(&p, x0, ys[i]);
                    path_add(&p, e->x, ys[i]);
                    p.cost = path_len(&p);
                    score(pg, k, &p, laid, nlaid);
                    if (p.cost < best.cost) best = p;
                }
            }
            /* two bends: out of the bar, down or up a column, into the end's side */
            ny = 0;
            const float ye = fminf(fmaxf(e->y, elo), ehi);
            ys[ny++] = ye;
            for (float d = 14; d < 160 && ny < 24; d += 14) {
                if (ye - d >= elo) ys[ny++] = ye - d;
                if (ye + d <= ehi && ny < 24) ys[ny++] = ye + d;
            }
            for (int i = 0; i < ny; i++)
                for (float c = e->x - dir * 30; dir * (c - x0) > 24; c -= dir * 14) {
                    const float yt = fminf(fmaxf(ys[i], e->lo), e->hi);
                    if (fabsf(yt - ys[i]) < 1) continue;   /* (straight: done above) */
                    Path p = {0};
                    path_add(&p, x0, ys[i]);
                    path_add(&p, c, ys[i]);
                    path_add(&p, c, yt);
                    path_add(&p, e->x, yt);
                    p.cost = path_len(&p);
                    if (p.cost >= best.cost) continue;
                    score(pg, k, &p, laid, nlaid);
                    if (p.cost < best.cost) best = p;
                }
        } else {
            /* one bend: along at a level the bar reaches, then down (or up) to the end */
            const float up = e->kind == 1 ? 1.0f : -1.0f;   /* (1: from above: the level is above the end) */
            const float lim = e->y - up * MINLEG;
            for (float y = e->kind == 1 ? fminf(ehi, lim) : fmaxf(elo, lim); y >= elo - 0.5f && y <= ehi + 0.5f && ny < 24;
                 y -= up * 14) ys[ny++] = y;
            float xs[16];
            int nx = 0;
            const float near = dir > 0 ? e->lo : e->hi;   /* (the end nearest the bar first: shorter) */
            for (float x = near; nx < 16 && x >= e->lo - 0.5f && x <= e->hi + 0.5f; x += dir * 14) xs[nx++] = x;
            if (!nx) xs[nx++] = e->x;
            for (int i = 0; i < ny; i++)
                for (int j = 0; j < nx; j++) {
                    if (dir * (xs[j] - x0) < 4) continue;
                    Path p = {0};
                    path_add(&p, x0, ys[i]);
                    path_add(&p, xs[j], ys[i]);
                    path_add(&p, xs[j], e->y);
                    p.cost = path_len(&p);
                    if (p.cost >= best.cost) continue;
                    score(pg, k, &p, laid, nlaid);
                    if (p.cost < best.cost) best = p;
                }
            /* three bends, when one will not do: out of the bar, up (or down) its own column to a level clear of the other
               lines (above the controller, under it, or between), across, then down (or up) to the end */
            if (best.conflicts || best.hops || best.cost >= 1e29f) {
                /* (quick, while orders are ranked: the columns by the bar and coarse levels only) */
                const float ye = (elo + ehi) / 2, cstep = 18, ystep = pg->quick ? 42 : 14;
                const int ncols = pg->quick ? 4 : 1 << 20;
                int col = 0;
                for (float c = x0 + dir * 36; dir * (e->x - c) > 2 * MINLEG && col < ncols; c += dir * cstep, col++)
                    for (float yc = e->y - up * MINLEG; yc > pg->area.top + 6 && yc < pg->area.bottom - 6; yc -= up * ystep) {
                        if (fabsf(yc - ye) < MINLEG) continue;
                        Path p = {0};
                        path_add(&p, x0, ye);
                        path_add(&p, c, ye);
                        path_add(&p, c, yc);
                        path_add(&p, e->x, yc);
                        path_add(&p, e->x, e->y);
                        p.cost = path_len(&p);
                        if (p.cost >= best.cost) continue;
                        score(pg, k, &p, laid, nlaid);
                        if (p.cost < best.cost) best = p;
                    }
            }
        }
    }
    return best;
}

/* every group's line in one order (0 the easiest first, 1 from the page's top down); the page's cost (length, and
   conflicts far above) */
static float route_in(const Page *pg, Path *paths, int mode) {
    int todo[PG_ROWS], n = 0;
    float ideal[PG_ROWS];
    for (int c = 0; c < pg->ncl; c++) {
        paths[c] = (Path){0};
        if (pg->cl[c].target < 0) continue;
        if (mode == 0) {
            const Path p = route(pg, &pg->cl[c], NULL, 0);
            ideal[c] = p.cost;
        } else {
            ideal[c] = -pg->cl[c].top;
        }
        todo[n++] = c;
    }
    for (int i = 1; i < n; i++)
        for (int j = i; j > 0 && ideal[todo[j]] < ideal[todo[j - 1]]; j--) {
            const int t = todo[j];
            todo[j] = todo[j - 1], todo[j - 1] = t;
        }
    Path laid[PG_ROWS];
    int nlaid = 0;
    float total = 0;
    for (int i = 0; i < n; i++) {
        const int c = todo[i];
        paths[c] = route(pg, &pg->cl[c], laid, nlaid);
        total += paths[c].cost;
#ifdef PG_DEBUG
        fprintf(stderr, "  cluster rows %#x side %d top %.0f target %d: %d pts, conflicts %d, cost %.0f:", pg->cl[c].rows,
                pg->cl[c].side, pg->cl[c].top, pg->cl[c].target, paths[c].npts, paths[c].conflicts, paths[c].cost);
        for (int k = 0; k < paths[c].npts; k++) fprintf(stderr, " (%.0f,%.0f)", paths[c].pts[k][0], paths[c].pts[k][1]);
        fprintf(stderr, "\n");
#endif
        laid[nlaid++] = paths[c];
    }
    return total;
}

static float route_all(const Page *pg, Path *paths) {
    Path other[PG_ROWS];
    const float a = route_in(pg, paths, 0);
    if (a < HOP_COST) return a;
    const float b = route_in(pg, other, 1);
    if (b < a) {
        memcpy(paths, other, sizeof other);
        return b;
    }
    return a;
}

/* the groups whose controls are on the far half of the picture at the top (above the middle) or the bottom of their
   side, the others between, each lot by its controls' height */
static void sort_side_far_out(Page *pg, int s, float mid_x, float mid_y) {
    int *o = pg->order[s];
    float key[PG_ROWS];
    for (int i = 0; i < pg->nside[s]; i++) {
        const Cluster *k = &pg->cl[o[i]];
        float tx = mid_x;
        if (k->target >= 100) tx = pg->frame[k->target - 100].cx;
        else if (k->target >= 0) tx = pg->face->part[k->target].x;
        const int far = s == 0 ? tx > mid_x : tx < mid_x;
        key[i] = k->ty + (far ? (k->ty < mid_y ? -10000.0f : 10000.0f) : 0);
    }
    for (int i = 1; i < pg->nside[s]; i++)
        for (int j = i; j > 0 && key[j] < key[j - 1]; j--) {
            const float tk = key[j];
            key[j] = key[j - 1], key[j - 1] = tk;
            const int t = o[j];
            o[j] = o[j - 1], o[j - 1] = t;
        }
}

/* the groups whose lines go furthest in first (from above, such lines never cross: each turns down before the next one's
   end); those without a line last */
static void sort_side_far_in(Page *pg, int s) {
    int *o = pg->order[s];
    float key[PG_ROWS];
    for (int i = 0; i < pg->nside[s]; i++) {
        const Cluster *k = &pg->cl[o[i]];
        float tx = s == 0 ? -1e6f : 1e6f;   /* (no line: last) */
        if (k->target >= 100) tx = pg->frame[k->target - 100].cx;
        else if (k->target >= 0) tx = pg->face->part[k->target].x;
        key[i] = s == 0 ? -tx : tx;
    }
    for (int i = 1; i < pg->nside[s]; i++)
        for (int j = i; j > 0 && key[j] < key[j - 1]; j--) {
            const float tk = key[j];
            key[j] = key[j - 1], key[j - 1] = tk;
            const int t = o[j];
            o[j] = o[j - 1], o[j - 1] = t;
        }
}

static void sort_side_by_target(Page *pg, int s) {
    int *o = pg->order[s];
    for (int i = 1; i < pg->nside[s]; i++)
        for (int j = i; j > 0; j--) {
            const Cluster *a = &pg->cl[o[j]], *b = &pg->cl[o[j - 1]];
            if (a->ty < b->ty || (a->ty == b->ty && a->first < b->first)) {
                const int t = o[j];
                o[j] = o[j - 1], o[j - 1] = t;
            } else break;
        }
}

/* ---- the strips behind the labels: one per group as far as the panes go, each in the pane drawn for its rows or the nearest
   above (SystemGuideBase_00 to 03: 1 to 4 rows; a pane stretched far from its own rows smears its edges) ---- */
static void strips(const Page *pg, PgLayout *out, int game) {
    for (int i = 0; i < pg_nstrips; i++) out->strip_y[i] = pg_strips[i].y, out->strip_h[i] = game ? strip_h_game[i] : 0;
    if (game) return;
    for (int s = 0; s < 2; s++) {
        int panes[PG_STRIPS], np = 0;
        for (int i = 0; i < pg_nstrips; i++)
            if (pg_strips[i].side == s) panes[np++] = i;
        /* runs of groups, merged next to each other until the panes go round */
        float top[PG_ROWS], rows[PG_ROWS];
        unsigned actions[PG_ROWS];
        int n = pg->nside[s];
        for (int i = 0; i < n; i++) {
            const Cluster *k = &pg->cl[pg->order[s][i]];
            top[i] = k->top, rows[i] = (float)k->nrows;
            actions[i] = (unsigned)k->rows;
        }
        while (n > np) {
            int best = 0;
            for (int i = 1; i + 1 < n; i++)
                if (rows[i] + rows[i + 1] < rows[best] + rows[best + 1]) best = i;
            rows[best] = (top[best] - top[best + 1]) / PITCH + rows[best + 1];
            actions[best] |= actions[best + 1];
            for (int i = best + 1; i + 1 < n; i++) {
                top[i] = top[i + 1], rows[i] = rows[i + 1];
                actions[i] = actions[i + 1];
            }
            n--;
        }
        int used[PG_STRIPS] = {0}, assigned[PG_ROWS] = {0}, by[PG_ROWS];
        for (int i = 0; i < n; i++) by[i] = i;
        for (int i = 1; i < n; i++)
            for (int j = i; j > 0 && rows[by[j]] > rows[by[j - 1]]; j--) {
                const int t = by[j];
                by[j] = by[j - 1], by[j - 1] = t;
            }
        for (int own = 1; own >= 0; own--) {
            for (int q = 0; q < n; q++) {
                const int i = by[q];
                if (assigned[i]) continue;
                int pick = -1;
                float score = 1e9f;
                for (int j = 0; j < np; j++) {
                    const int pane = panes[j];
                    if (used[j] || (own && !(actions[i] & strip_actions[pane]))) continue;
                    const float d = (float)pg_strips[pane].rows - rows[i];
                    const float sc = d >= 0 ? d : 10 - d;   /* (a texture drawn for as many rows or more first) */
                    if (sc < score) score = sc, pick = j;
                }
                if (pick < 0) continue;
                used[pick] = assigned[i] = 1;
                out->strip_y[panes[pick]] = top[i] - PITCH * (rows[i] - 1) / 2;
                out->strip_h[panes[pick]] = PITCH * rows[i] - 10;
            }
        }
    }
}

static void add_box(PgLayout *l, float x0, float y0, float x1, float y1, int rows) {
    if (l->nbox < PG_SEGS) l->box_rows[l->nbox] = rows, l->box[l->nbox++] = (PgBox){x0, y0, x1, y1};
}

/* ---- the maze: a line round everything else, on a grid, when the shapes above will not do ---- */
#define MG 7   /* the grid's pitch (guide pixels) */
#define MW ((PG_W + MG - 1) / MG)
#define MH ((PG_H + MG - 1) / MG)
#define RUN 4                         /* (cells: no piece shorter than 28 px, no jog) */
#define NS (4 * (RUN + 1))            /* states a cell */
#define SLACK 0.0f                    /* (the cells' middles stand for the cells: the margins this much wider) */

typedef struct {
    float f;
    int s;
} Heap;

#ifndef MAZE_POPS
#define MAZE_POPS 150000      /* the most states one search looks at */
#endif
#ifndef MAZE_BUDGET
#define MAZE_BUDGET 6000000L  /* and one look at the orders: then it settles for what it has (jumps), never runs on
                                 (pg_solve: up to three looks, two of them for labels without a line) */
#endif
struct Maze {
    float g[MW * MH * NS];
    int from[MW * MH * NS];
    uint32_t seen[MW * MH * NS], stamp;
    Heap heap[MW * MH * NS];
    int popped;
    long spent;   /* (states looked at in this look at the orders) */
};

static void heap_push(Heap *h, int *n, float f, int s) {
    int i = (*n)++;
    while (i > 0 && h[(i - 1) / 2].f > f) h[i] = h[(i - 1) / 2], i = (i - 1) / 2;
    h[i] = (Heap){f, s};
}

static Heap heap_pop(Heap *h, int *n) {
    const Heap top = h[0], last = h[--(*n)];
    int i = 0;
    for (;;) {
        int c = 2 * i + 1;
        if (c >= *n) break;
        if (c + 1 < *n && h[c + 1].f < h[c].f) c++;
        if (h[c].f >= last.f) break;
        h[i] = h[c], i = c;
    }
    h[i] = last;
    return top;
}

static void mark_seg(uint8_t *grid, const Seg *s, float m, uint8_t v) {
    const int i0 = (int)floorf((s->x0 - m) / MG), i1 = (int)ceilf((s->x1 + m) / MG), j0 = (int)floorf((s->y0 - m) / MG),
              j1 = (int)ceilf((s->y1 + m) / MG);
    for (int j = j0 < 0 ? 0 : j0; j <= j1 && j < MH; j++)
        for (int i = i0 < 0 ? 0 : i0; i <= i1 && i < MW; i++)
            if (seg_dist(s, (i + 0.5f) * MG, (j + 0.5f) * MG) < m && grid[j * MW + i] < v) grid[j * MW + i] = v;
}

/* a line for group k round the controls, the frames, the boxes to keep off and the lines laid (soft: crossable at a
   cost); 0 when there is no way */
/* (pres < 0: the other lines are walls; else crossing near one costs pres a cell, and hist what the cell has cost
   before, PathFinder's negotiation) */
static int maze(const Page *pg, const Cluster *k, const Path *laid, int nlaid, const float *hist, float pres, int hop, Path *out) {
    const PgFace *f = pg->face;
    const int s = k->side;
    const float dir = s == 0 ? 1.0f : -1.0f, x0 = s == 0 ? bar_x[0][1] : bar_x[1][0];
    const float gtop = pg_guide_y(k->top), gbot = pg_guide_y(k->top - PITCH * (k->nrows - 1));
    const float elo = k->nrows > 1 ? gtop - BAR_HALF + 14 : gtop, ehi = k->nrows > 1 ? gbot + BAR_HALF - 14 : gtop;
    End ends[4];
    const int ne = ends_of(pg, k, ends);
    if (!ne) return 0;
    uint8_t *grid = (uint8_t *)calloc((size_t)MW * MH, 1);   /* 0 free, 2 blocked, else 2 + how many other lines are near */
    Maze *z = pg->maze;
    float *g = z->g;
    int *from = z->from;
    Heap *heap = z->heap;
    if (!grid) return 0;
    const uint32_t stamp = ++z->stamp;   /* (a state's g and from hold for this search only when its stamp is this) */
    /* outside the page between the bars, and above or below where lines go */
    const float xl = bar_x[0][1], xr = bar_x[1][0];
    for (int j = 0; j < MH; j++)
        for (int i = 0; i < MW; i++) {
            const float x = (i + 0.5f) * MG, y = (j + 0.5f) * MG;
            if (x < xl || x > xr || x < pg->area.left + 6 || x > pg->area.right - 6 || y < pg->area.top + 6 ||
                y > pg->area.bottom - 6)
                grid[j * MW + i] = 2;
        }
    for (int q = 0; q < PG_PADS; q++) {
        if (!f->part[q].on) continue;
        int in;
        const int mine = own_part(pg, k, q, &in);
        if (in) continue;   /* (inside its frame: the frame's) */
        if (mine && (q == PAD_LSTICK || q == PAD_RSTICK || f->part[q].r <= 0)) continue;
        const Seg pt = {f->part[q].x, f->part[q].y, f->part[q].x, f->part[q].y};
        mark_seg(grid, &pt, mine ? f->part[q].r - MG : f->part[q].r + CLEAR + SLACK, 2);
    }
    for (int j = 0; j < pg->nframe; j++) {
        const PgFrame *fr = &pg->frame[j];
        const float mf = (k->target == 100 + j ? 0.5f : pg->frame_clear) + SLACK;   /* (its own: no nearer than path_conflicts takes) */
        for (int jj = 0; jj < MH; jj++)
            for (int i = 0; i < MW; i++) {
                const float x = (i + 0.5f) * MG, y = (jj + 0.5f) * MG;
                float m = mf;
                for (int e = 0; e < ne; e++)   /* (near an end: as near as that end is, end_clear) */
                    if (fabsf(x - ends[e].x) < NEAR_END && fabsf(y - ends[e].y) < NEAR_END) {
                        const float me = end_clear(fr, ends[e].x, ends[e].y, mf);
                        if (me < m) m = me;
                    }
                const float u = fabsf(x - fr->cx), v = fabsf(y - fr->cy);
                const int in = fr->diamond ? u + v <= fr->a + m * 1.41421356f : u <= fr->a + m && v <= fr->b + m;
                if (in) grid[jj * MW + i] = 2;
            }
    }
    for (int j = 0; j < f->nkeep; j++) {
        const Seg b = {f->keep[j][0], f->keep[j][1], f->keep[j][2], f->keep[j][3]};
        mark_seg(grid, &b, CLEAR + SLACK, 2);
    }
    for (int l = 0; l < nlaid; l++) {
        if (!laid[l].n) continue;
        const float *eb = laid[l].pts[laid[l].npts - 1];
        int shared = 0;   /* (a line to the same end: they may meet there) */
        for (int e = 0; e < ne; e++) shared |= fabsf(ends[e].x - eb[0]) < 1 && fabsf(ends[e].y - eb[1]) < 1;
        for (int t = 0; t < laid[l].n; t++) {
            Seg sg = laid[l].s[t];
            if (shared && t == laid[l].n - 1) {   /* (its last piece short of the end) */
                if (sg.y0 == sg.y1) {
                    if (fabsf(sg.x0 - eb[0]) < 1) sg.x0 += 2 * SPACING; else sg.x1 -= 2 * SPACING;
                } else {
                    if (fabsf(sg.y0 - eb[1]) < 1) sg.y0 += 2 * SPACING; else sg.y1 -= 2 * SPACING;
                }
                if (sg.x0 > sg.x1 || sg.y0 > sg.y1) continue;
            }
            if (hop) {   /* (near a piece: crossable at right angles (4 a level piece, 5 an upright one), not near its ends) */
                const int lvl = sg.y0 == sg.y1;
                const float m = SPACING + SLACK;
                const int i0 = (int)floorf((sg.x0 - m) / MG), i1 = (int)ceilf((sg.x1 + m) / MG), j0 = (int)floorf((sg.y0 - m) / MG),
                          j1 = (int)ceilf((sg.y1 + m) / MG);
                for (int j = j0 < 0 ? 0 : j0; j <= j1 && j < MH; j++)
                    for (int i = i0 < 0 ? 0 : i0; i <= i1 && i < MW; i++) {
                        const float x = (i + 0.5f) * MG, y = (j + 0.5f) * MG;
                        if (seg_dist(&sg, x, y) >= m) continue;
                        uint8_t *cell = &grid[j * MW + i];
                        const int clear = lvl ? x > sg.x0 + HOP_M && x < sg.x1 - HOP_M : y > sg.y0 + HOP_M && y < sg.y1 - HOP_M;
                        const uint8_t v = clear ? (uint8_t)(lvl ? 4 : 5) : 2;
                        *cell = *cell == 0 || *cell == v ? v : 2;
                    }
                continue;
            }
            if (pres < 0) {
                mark_seg(grid, &sg, SPACING + SLACK, 2);
                continue;
            }
            /* (one more line near each cell it passes, once a line) */
            const float m = SPACING + SLACK;
            const int i0 = (int)floorf((sg.x0 - m) / MG), i1 = (int)ceilf((sg.x1 + m) / MG), j0 = (int)floorf((sg.y0 - m) / MG),
                      j1 = (int)ceilf((sg.y1 + m) / MG);
            for (int j = j0 < 0 ? 0 : j0; j <= j1 && j < MH; j++)
                for (int i = i0 < 0 ? 0 : i0; i <= i1 && i < MW; i++) {
                    uint8_t *cell = &grid[j * MW + i];
                    if (*cell == 2 || *cell >= 250 || seg_dist(&sg, (i + 0.5f) * MG, (j + 0.5f) * MG) >= m) continue;
                    *cell = *cell ? (uint8_t)(*cell + 1) : 3;
                }
        }
    }
    /* (the ends' cells open, also on a frame's outline or a control's edge) */
    for (int e = 0; e < ne; e++) {
        const int i = (int)(ends[e].x / MG), j = (int)(ends[e].y / MG);
        const int lo = (int)(ends[e].lo / MG), hi = (int)(ends[e].hi / MG);
        const int side = ends[e].kind == 0 || ends[e].kind == 3;
        for (int t = lo; t <= hi; t++) {
            const int ci = side ? i : t, cj = side ? t : j;
            if (ci >= 0 && cj >= 0 && ci < MW && cj < MH && grid[cj * MW + ci] == 2) grid[cj * MW + ci] = 0;
        }
    }
    /* the search: a state is a cell, the way it was entered (0 +x, 1 -x, 2 +y, 3 -y) and how many cells it has gone
       that way (up to RUN: no turn before, so no piece shorter than MINLEG) */
    int nh = 0;
    z->popped = 0;
    const int in_dir = dir > 0 ? 0 : 1;
    const int ci0 = (int)((x0 + dir * MG * 0.5f) / MG);
    for (float y = elo; y <= ehi + 0.01f; y += MG) {
        const int j = (int)(y / MG);
        if (j < 0 || j >= MH || grid[j * MW + ci0] == 2) continue;
        const int st = (j * MW + ci0) * NS + in_dir * (RUN + 1) + 1;
        g[st] = 0, from[st] = -1, z->seen[st] = stamp;
        heap_push(heap, &nh, 0, st);
        if (ehi - elo < 1) break;
    }
    static const int dx[4] = {1, -1, 0, 0}, dy[4] = {0, 0, 1, -1};
    int goal = -1, goal_end = -1;
    while (nh) {
        const Heap h = heap_pop(heap, &nh);
        const int st = h.s, cell = st / NS, d = st % NS / (RUN + 1), run = st % (RUN + 1), ci = cell % MW, cj = cell / MW;
        if (h.f > g[st] + 1e6f) continue;
        if (++z->popped > MAZE_POPS || ++z->spent > MAZE_BUDGET) break;   /* (no way, too far round, or the solve's work spent) */
        /* a goal: an end's cell, entered its way */
        for (int e = 0; e < ne && goal < 0; e++) {
            const End *en = &ends[e];
            const int want = en->kind == 0 ? in_dir : en->kind == 3 ? in_dir ^ 1 : en->kind == 1 ? 2 : 3;
            if (d != want || run < RUN) continue;
            const float cx = (ci + 0.5f) * MG, cy = (cj + 0.5f) * MG;
            const int along = (en->kind == 0 || en->kind == 3) ? fabsf(cx - en->x) <= MG * 0.5f && cy >= en->lo - MG * 0.5f && cy <= en->hi + MG * 0.5f
                                            : fabsf(cy - en->y) <= MG * 0.5f && cx >= en->lo - MG * 0.5f && cx <= en->hi + MG * 0.5f;
            if ((en->kind == 1 || en->kind == 2) && en->lo == en->hi && fabsf(cx - en->x) > MG * 0.5f) continue;
            if ((en->kind == 0 || en->kind == 3) && en->lo == en->hi && fabsf(cy - en->y) > MG * 0.5f) continue;
            if (along) goal = st, goal_end = e;
        }
        if (goal >= 0) break;
        for (int nd = 0; nd < 4; nd++) {
            if ((d ^ nd) == 1 && d / 2 == nd / 2) continue;   /* (no turning back) */
            if (nd != d && run < RUN) continue;               /* (nor a turn too soon) */
            const int ni = ci + dx[nd], nj = cj + dy[nd];
            if (ni < 0 || nj < 0 || ni >= MW || nj >= MH) continue;
            const uint8_t c = grid[nj * MW + ni];
            if (c == 2) continue;
            float extra = c > 2 && !hop ? pres * (c - 2) : 0;
            if (hop && c >= 4) {   /* (across a piece only, straight on: along it or a turn by it, no) */
                const int upright = nd >= 2;
                if (upright != (c == 4) || nd != d || grid[cell] == (c == 4 ? 5 : 4)) continue;
                extra = grid[cell] == c ? 0 : HOP_COST;   /* (the jump paid once, going in) */
            }
            if (hop && nd != d && grid[cell] >= 4) continue;
            const float cost = g[st] + MG + (nd != d ? BEND : 0) + extra + (hist ? hist[nj * MW + ni] : 0);
            const int ns = (nj * MW + ni) * NS + nd * (RUN + 1) + (nd != d ? 1 : run < RUN ? run + 1 : RUN);
            if (z->seen[ns] == stamp && cost >= g[ns]) continue;
            g[ns] = cost, from[ns] = st, z->seen[ns] = stamp;
            float hx = 1e30f;
            for (int e = 0; e < ne; e++) hx = fminf(hx, fabsf((ni + 0.5f) * MG - ends[e].x) + fabsf((nj + 0.5f) * MG - ends[e].y));
            heap_push(heap, &nh, cost + hx, ns);
        }
    }
    int ok = 0;
    if (goal >= 0) {
        int chain[MW + MH + 4096], n = 0;
        for (int st = goal; st >= 0 && n < (int)(sizeof chain / sizeof *chain); st = from[st]) chain[n++] = st;
        Path p = {0};
        for (int i = n - 1; i >= 0; i--) {   /* (the corners only) */
            const int st = chain[i], cell = st / NS;
            const float x = (cell % MW + 0.5f) * MG, y = (cell / MW + 0.5f) * MG;
            const int last = i == 0, turn = !last && chain[i - 1] % NS / (RUN + 1) != st % NS / (RUN + 1);
            if (i == n - 1 || last || turn) {
                if (p.npts >= PG_PTS) break;
                p.pts[p.npts][0] = x, p.pts[p.npts][1] = y, p.npts++;
            }
        }
        /* the ends exact: out of the bar, onto the end */
        const End *en = &ends[goal_end];
        if (p.npts >= 2) {
            p.pts[0][0] = x0;
            float ex = en->x, ey = en->y;
            const int side_end = en->kind == 0 || en->kind == 3;
            if (side_end) ey = en->lo == en->hi ? en->y : p.pts[p.npts - 1][1];
            else ex = en->lo == en->hi ? en->x : p.pts[p.npts - 1][0];
            if (side_end) p.pts[p.npts - 2][1] = ey; else p.pts[p.npts - 2][0] = ex;
            p.pts[p.npts - 1][0] = ex, p.pts[p.npts - 1][1] = ey;
            if (p.npts == 2) p.pts[0][1] = ey;
            Path q = {0};
            for (int i = 0; i < p.npts; i++) path_add(&q, p.pts[i][0], p.pts[i][1]);
            q.cost = path_len(&q);
            *out = q;
            ok = 1;
        }
    }
    free(grid);
    return ok;
}

/* every line's conflicts, each pair counted once */
static int count_conflicts(const Page *pg, Path *paths) {   /* every line's conflicts and jumps, each pair once */
    int total = 0;
    for (int c = 0; c < pg->ncl; c++) {
        if (!paths[c].n) continue;
        Path others[PG_ROWS];
        int n = 0;
        for (int o = 0; o < c; o++)
            if (paths[o].n) others[n++] = paths[o];
        paths[c].conflicts = path_conflicts(pg, &pg->cl[c], &paths[c], others, n, &paths[c].hops);
        total += paths[c].conflicts * 1000 + paths[c].hops;
    }
    return total;   /* (conflicts first, then jumps) */
}

/* the lines laid again until none conflicts: each round every line round all the others, crossing them costing more
   each round and the cells fought over before costing more for good (PathFinder's negotiation); the best round kept */
static void reroute(const Page *pg, Path *paths) {
    int best = count_conflicts(pg, paths);
    if (!best) return;
    Path keep[PG_ROWS];
    memcpy(keep, paths, sizeof keep);
    float *hist = (float *)calloc((size_t)MW * MH, sizeof(float));
    uint8_t *use = (uint8_t *)malloc((size_t)MW * MH);
    if (!hist || !use) {
        free(hist), free(use);
        return;
    }
    float pres = 800;
    for (int round = 0, stale = 0; round < 8 && best && stale < 4; round++, pres *= 1.6f) {
        for (int c = 0; c < pg->ncl; c++) {
            if (!paths[c].n) continue;
            Path others[PG_ROWS], p;
            int n = 0;
            for (int o = 0; o < pg->ncl; o++)
                if (o != c && paths[o].n) others[n++] = paths[o];
            int hops;
            if (!path_conflicts(pg, &pg->cl[c], &paths[c], others, n, &hops) && !hops) continue;   /* (only those in a conflict move) */
            if (maze(pg, &pg->cl[c], others, n, hist, pres, 0, &p)) paths[c] = p;
#ifdef PG_DEBUG
            else fprintf(stderr, "    maze: no way for rows %#x (%d looked at)\n", pg->cl[c].rows, pg->maze->popped);
#endif
        }
        const int now = count_conflicts(pg, paths);
#ifdef PG_DEBUG
        fprintf(stderr, "  negotiation round %d: %d conflicts, %d jumps\n", round, now / 1000, now % 1000);
#endif
        if (now < best) best = now, stale = 0, memcpy(keep, paths, sizeof keep);
        else stale++;
        /* the cells two lines are near: dearer from now on */
        memset(use, 0, (size_t)MW * MH);
        for (int c = 0; c < pg->ncl; c++)
            for (int t = 0; t < paths[c].n; t++) {
                const Seg *sg = &paths[c].s[t];
                const float m = SPACING / 2;
                for (int j = (int)fmaxf(0, floorf((sg->y0 - m) / MG)); j <= (int)ceilf((sg->y1 + m) / MG) && j < MH; j++)
                    for (int i = (int)fmaxf(0, floorf((sg->x0 - m) / MG)); i <= (int)ceilf((sg->x1 + m) / MG) && i < MW; i++)
                        if (seg_dist(sg, (i + 0.5f) * MG, (j + 0.5f) * MG) < m && use[j * MW + i] < 255) use[j * MW + i]++;
            }
        for (int i = 0; i < MW * MH; i++)
            if (use[i] > 1) hist[i] += 60;
    }
    memcpy(paths, keep, sizeof keep);
    /* the last resort: what still conflicts jumps the lines in its way, at right angles, clear of their ends */
    for (int pass = 0; pass < 3 && best >= 1000; pass++) {
        for (int c = 0; c < pg->ncl; c++) {
            if (!paths[c].n) continue;
            Path others[PG_ROWS], p;
            int n = 0;
            for (int o = 0; o < pg->ncl; o++)
                if (o != c && paths[o].n) others[n++] = paths[o];
            int was_h, now_h;
            const int was = path_conflicts(pg, &pg->cl[c], &paths[c], others, n, &was_h);
            if (!was || !maze(pg, &pg->cl[c], others, n, NULL, -1, 1, &p)) continue;
            const int now = path_conflicts(pg, &pg->cl[c], &p, others, n, &now_h);
            if (now < was || (now == was && now_h < was_h)) paths[c] = p;
        }
        best = count_conflicts(pg, paths);
    }
    count_conflicts(pg, paths);
#ifdef PG_DEBUG
    why = 1;
    count_conflicts(pg, paths);
    why = 0;
    for (int c = 0; c < pg->ncl; c++) {
        fprintf(stderr, "FINAL rows %#x side %d top %.0f target %d conflicts %d:", pg->cl[c].rows, pg->cl[c].side, pg->cl[c].top,
                pg->cl[c].target, paths[c].conflicts);
        if (paths[c].hops) fprintf(stderr, " (%d jumps)", paths[c].hops);
        for (int k = 0; k < paths[c].npts; k++) fprintf(stderr, " (%.0f,%.0f)", paths[c].pts[k][0], paths[c].pts[k][1]);
        fprintf(stderr, "\n");
    }
#endif
    free(hist), free(use);
}

/* the best few orders seen, cheapest first */
#define PG_POOL 12
typedef struct {
    int n;
    int order[PG_POOL][2][PG_ROWS], game[PG_POOL];
    float cost[PG_POOL];
} Pool;

/* two orders the same but for the groups without a line (the back paddles on a picture without them): one page for the
   pool, else its few places fill up with one page */
static int same_lines(const Page *pg, const int a[2][PG_ROWS], const int b[2][PG_ROWS]) {
    for (int s = 0; s < 2; s++)
        for (int i = 0, j = 0;; i++, j++) {
            while (i < pg->nside[s] && pg->cl[a[s][i]].target < 0) i++;
            while (j < pg->nside[s] && pg->cl[b[s][j]].target < 0) j++;
            if (i >= pg->nside[s] || j >= pg->nside[s]) {
                if (i < pg->nside[s] || j < pg->nside[s]) return 0;
                break;
            }
            if (a[s][i] != b[s][j]) return 0;
        }
    return 1;
}

static void pool_add(const Page *pg, Pool *p, int order[2][PG_ROWS], int game, float cost) {
    for (int i = 0; i < p->n; i++)
        if (same_lines(pg, (const int (*)[PG_ROWS])p->order[i], (const int (*)[PG_ROWS])order)) {
            if (p->cost[i] <= cost) return;
            memmove(p->order[i], p->order[i + 1], (size_t)(p->n - i - 1) * sizeof p->order[0]);   /* (this one better: in its place) */
            memmove(&p->game[i], &p->game[i + 1], (size_t)(p->n - i - 1) * sizeof p->game[0]);
            memmove(&p->cost[i], &p->cost[i + 1], (size_t)(p->n - i - 1) * sizeof p->cost[0]);
            p->n--;
            break;
        }
    int at = p->n < PG_POOL ? p->n : PG_POOL;
    while (at > 0 && p->cost[at - 1] > cost) at--;
    if (at >= PG_POOL) return;
    const int keep = (p->n < PG_POOL ? p->n : PG_POOL - 1) - at;
    memmove(p->order[at + 1], p->order[at], (size_t)keep * sizeof p->order[0]);
    memmove(&p->game[at + 1], &p->game[at], (size_t)keep * sizeof p->game[0]);
    memmove(&p->cost[at + 1], &p->cost[at], (size_t)keep * sizeof p->cost[0]);
    memcpy(p->order[at], order, sizeof p->order[at]);
    p->game[at] = game, p->cost[at] = cost;
    if (p->n < PG_POOL) p->n++;
}

/* the best page laid out in full so far */
typedef struct {
    int order[2][PG_ROWS], game;
    int n;       /* its conflicts and jumps (count_conflicts) */
    float len;   /* its lines' length */
    Path paths[PG_ROWS];
} Laid;

/* an order laid out in full (the maze round what still crosses), kept when it has fewer crossings, or as many and shorter */
static void lay_order(Page *pg, int order[2][PG_ROWS], int game, Laid *best) {
    Path paths[PG_ROWS];
    memcpy(pg->order, order, sizeof pg->order);
    place(pg, game);
    route_all(pg, paths);
    reroute(pg, paths);
    int n = 0;
    float len = 0;
    for (int c = 0; c < pg->ncl; c++)
        n += paths[c].conflicts * 1000 + paths[c].hops, len += paths[c].n ? path_len(&paths[c]) : 0;
#ifdef PG_DEBUG
    fprintf(stderr, "laid: %d conflicts, %.0f long\n", n, len);
#endif
    if (n > best->n || (n == best->n && len >= best->len)) return;
    best->n = n, best->len = len, best->game = game;
    memcpy(best->order, order, sizeof best->order);
    memcpy(best->paths, paths, sizeof best->paths);
}

/* a side's groups in the order they have on a page solved without those that have no line, which go to the side's ends: the
   first `top` of them to the top, the others to the bottom */
static void order_bare_at_ends(const Page *pg, int *order, int side, const PgLayout *without, int top) {
    float key[PG_ROWS];   /* (the higher on the page, the greater) */
    int n = 0, bare = 0;
    for (int c = 0; c < pg->ncl; c++) {
        const Cluster *k = &pg->cl[c];
        if (k->side != side) continue;
        float y = without->row_y[__builtin_ctz((unsigned)k->rows)];
        if (k->target < 0) y = (bare < top ? 1e6f : -1e6f) - (float)bare, bare++;
        int at = n++;
        for (; at > 0 && key[at - 1] < y; at--) key[at] = key[at - 1], order[at] = order[at - 1];
        key[at] = y, order[at] = c;
    }
}

const PgArea pg_area_default = {PG_AREA_LEFT, PG_AREA_TOP, PG_AREA_RIGHT, PG_AREA_BOTTOM};

/* the page for these inputs, the sticks' rows as given too (pg_solve puts them on the sticks). It calls itself at most once:
   without the labels that have no line, so the inner page has none and never calls again */
static int solve(const PgFace *face, const int *bind, const PgArea *area, PgLayout *out) {
    memset(out, 0, sizeof *out);
    for (int r = 0; r < PG_ROWS; r++) out->row_y[r] = pg_row_y[r];
    Page pg;
    memset(&pg, 0, sizeof pg);
    pg.face = face;
    pg.area = area ? *area : pg_area_default;
    pg.frame_clear = CLEAR;
    pg.quick = 1;   /* (lines still crossing after the search: the maze, reroute) */
    int any = 0;
    for (int p = 0; p < PG_PADS; p++) any |= face->part[p].on;
    if (!any) return 0;
    make_frames(&pg, bind);
    assign_sides(&pg, bind);
    make_clusters(&pg, bind);
    for (int c = 0; c < pg.ncl; c++) {
        const int s = pg.cl[c].side;
        pg.order[s][pg.nside[s]++] = c;
    }
    /* the game's order first; then by where the controls are; then swaps of neighbours while the page gets better */
    Path paths[PG_ROWS], try_paths[PG_ROWS];
    int best_order[2][PG_ROWS];
    int game = as_game_order(&pg);
    place(&pg, game);
    float best = route_all(&pg, paths);
    memcpy(best_order, pg.order, sizeof best_order);
    int best_game = game;
    if (!(game && best < HOP_COST) && (pg.maze = (Maze *)malloc(sizeof(Maze)))) {
        pg.frame_clear = FRAME_CLEAR;
        best = route_all(&pg, paths);
        pg.maze->stamp = 0, pg.maze->spent = 0;
        memset(pg.maze->seen, 0, sizeof pg.maze->seen);
        /* the orders tried, the best few kept (quick lines: they only rank them); each of those then laid out in full
           (the maze round what still crosses), the one with the fewest crossings, then the shortest, kept */
        Pool pool = {0};
        pool_add(&pg, &pool, pg.order, game, best);
        Page alt = pg;
        sort_side_by_target(&alt, 0);
        sort_side_by_target(&alt, 1);
        place(&alt, 0);
        pool_add(&pg, &pool, alt.order, 0, route_all(&alt, try_paths));
        /* (and each group put first on its side: a group whose line can only come from above, a stick under the face
           buttons, else needs several moves) */
        int by_target[2][PG_ROWS];
        memcpy(by_target, alt.order, sizeof by_target);
        for (int s = 0; s < 2; s++)
            for (int i = 1; i < pg.nside[s]; i++) {
                memcpy(alt.order, by_target, sizeof by_target);
                int *o = alt.order[s];
                const int t = o[i];
                memmove(&o[1], &o[0], (size_t)i * sizeof *o);
                o[0] = t;
                place(&alt, 0);
                pool_add(&pg, &pool, alt.order, 0, route_all(&alt, try_paths));
            }
        sort_side_far_out(&alt, 0, PG_W / 2.0f, 850);
        sort_side_far_out(&alt, 1, PG_W / 2.0f, 850);
        place(&alt, 0);
        pool_add(&pg, &pool, alt.order, 0, route_all(&alt, try_paths));
        sort_side_far_in(&alt, 0);
        sort_side_far_in(&alt, 1);
        int far_in[2][PG_ROWS];
        memcpy(far_in, alt.order, sizeof far_in);
        /* (a group moved to another place on its side, from the best so far, while that gets better and the tries last) */
        int tries = 0;
        for (int round = 0; round < 4 && pool.cost[0] >= HOP_COST; round++) {
            int from[2][PG_ROWS], better = 0;
            memcpy(from, pool.order[0], sizeof from);
            const float was = pool.cost[0];
            for (int s = 0; s < 2; s++)
                for (int i = 0; i < pg.nside[s]; i++)
                    for (int j = 0; j < pg.nside[s] && tries < PG_TRIES; j++) {
                        if (i == j) continue;
                        memcpy(alt.order, from, sizeof from);
                        int *o = alt.order[s];
                        const int t = o[i];
                        if (i < j) memmove(&o[i], &o[i + 1], (size_t)(j - i) * sizeof *o);
                        else memmove(&o[j + 1], &o[j], (size_t)(i - j) * sizeof *o);
                        o[j] = t;
                        const int g = as_game_order(&alt);
                        place(&alt, g);
                        tries++;
                        const float cc = route_all(&alt, try_paths);
                        pool_add(&pg, &pool, alt.order, g, cc);
                        better |= cc + 0.5f < was;
                    }
            if (!better) break;
        }
        /* (laid: the best ranked, then the furthest in first, then the others; the quick lines rank that one badly when
           only the maze finds its way, and the maze's work runs out on the others first) */
        Pool lay = {0};
        for (int i = -1; i < pool.n; i++) {   /* (-1: the furthest in first, put after the first) */
            const int at = i < 0 ? 0 : i == 0 ? -1 : i;
            int(*o)[PG_ROWS] = at < 0 ? far_in : pool.order[at];
            int dup = lay.n == PG_POOL;
            for (int j = 0; j < lay.n; j++) dup |= same_lines(&pg, (const int(*)[PG_ROWS])lay.order[j], (const int(*)[PG_ROWS])o);
            if (dup) continue;
            memcpy(lay.order[lay.n], o, sizeof lay.order[0]);
            lay.game[lay.n] = at < 0 ? 0 : pool.game[at], lay.cost[lay.n] = at < 0 ? -1 : pool.cost[at];
            lay.n++;
        }
        pool = lay;
        Laid laid = {.n = 1 << 30, .len = 1e30f};
        for (int i = 0; i < pool.n && laid.n; i++)   /* (until one is clean) */
            lay_order(&alt, pool.order[i], pool.game[i], &laid);
        /* (every order crosses: a label without a line takes a place on its side all the same, and the pool has one page
           for all of its places (same_lines). The page is solved without those labels, then they go on their side's ends) */
        int bare[2] = {0, 0}, lined[PG_ROWS];
        memcpy(lined, bind, sizeof lined);
        for (int c = 0; c < pg.ncl; c++) {
            if (pg.cl[c].target >= 0) continue;
            bare[pg.cl[c].side]++;
            for (int r = 0; r < PG_ROWS; r++)
                if (pg.cl[c].rows >> r & 1) lined[r] = -1;
        }
        PgLayout without;
        if (laid.n >= 1000 && bare[0] + bare[1] && solve(face, lined, area, &without)) {
            pg.maze->spent = 0;   /* (the first orders may have spent the maze's work) */
            for (int l = 0; l <= bare[0] && laid.n >= 1000; l++)
                for (int r = 0; r <= bare[1] && laid.n >= 1000; r++) {
                    int order[2][PG_ROWS];
                    order_bare_at_ends(&pg, order[0], 0, &without, l);
                    order_bare_at_ends(&pg, order[1], 1, &without, r);
                    lay_order(&alt, order, 0, &laid);
                }
        }
        memcpy(best_order, laid.order, sizeof best_order), memcpy(paths, laid.paths, sizeof paths), best_game = laid.game;
        memcpy(pg.order, best_order, sizeof best_order);
        place(&pg, best_game);
        free(pg.maze);
        pg.maze = NULL;
    }
    out->as_game = best_game;
    for (int r = 0; r < PG_ROWS; r++) out->row_side[r] = pg.side[r];

    /* the rows' places, the strips, the bars, the lines, the ends */
    for (int c = 0; c < pg.ncl; c++) {
        const Cluster *k = &pg.cl[c];
        float y = k->top;
        for (int r = 0; r < PG_ROWS; r++) {   /* (in the game's order inside a group) */
            int pick = -1;
            for (int q = 0; q < PG_ROWS; q++)
                if ((k->rows >> q & 1) && (pick < 0 || game_rank(q) < game_rank(pick))) pick = q;
            if (pick < 0) break;
            out->row_y[pick] = best_game ? pg_row_y[pick] : y;   /* (the game's own: its stacks' rows 85 apart) */
            y -= PITCH * row_lines(pick);
            ((Cluster *)k)->rows &= ~(1 << pick);
            (void)r;
        }
    }
    make_clusters(&pg, bind);   /* (the masks again, spent above) */
    memcpy(pg.order, best_order, sizeof best_order);
    place(&pg, best_game);
    strips(&pg, out, best_game);
    for (int c = 0; c < pg.ncl; c++) {
        const Cluster *k = &pg.cl[c];
        const float gtop = pg_guide_y(k->top), gbot = pg_guide_y(k->top - PITCH * (k->nrows - 1));
        add_box(out, bar_x[k->side][0], gtop - BAR_HALF, bar_x[k->side][1], gbot + BAR_HALF, k->rows);
        if (k->target >= 100 && k->target - 100 < 4) out->frame_rows[k->target - 100] |= k->rows;
        const Path *p = &paths[c];
        if (!p->n) continue;
        out->conflicts += p->conflicts;
        for (int i = 0; i < p->n; i++) {
            const Seg *s = &p->s[i];
            const int first = i == 0;
            float x0 = s->x0 - LINE_HALF - (first && k->side == 0 ? 2 : 0);
            const float x1 = s->x1 + LINE_HALF + (first && k->side == 1 ? 2 : 0);
            if (s->y0 == s->y1) {   /* (a level piece: a gap where it jumps another line's upright one, left to right) */
                float at[PG_HOPS];
                int n = 0;
                for (int o = 0; o < pg.ncl; o++)
                    for (int t = 0; o != c && t < paths[o].n && n < PG_HOPS; t++) {
                        float hx, hy;
                        if (seg_clash(s, &paths[o].s[t]) && hop_at(s, &paths[o].s[t], &hx, &hy)) at[n++] = hx;
                    }
                for (int a = 1; a < n; a++)
                    for (int b = a; b > 0 && at[b] < at[b - 1]; b--) {
                        const float t = at[b];
                        at[b] = at[b - 1], at[b - 1] = t;
                    }
                for (int a = 0; a < n; a++) {
                    add_box(out, x0, s->y0 - LINE_HALF, at[a] - HOP_R, s->y1 + LINE_HALF, k->rows);
                    x0 = at[a] + HOP_R;
                    if (out->nhop < PG_HOPS)
                        out->hop_rows[out->nhop] = k->rows, out->hop[out->nhop][0] = at[a], out->hop[out->nhop][1] = s->y0, out->nhop++;
                }
            }
            add_box(out, x0, s->y0 - LINE_HALF, x1, s->y1 + LINE_HALF, k->rows);
        }
        const int l = out->nline++;
        out->line_n[l] = p->npts;
        out->line_cluster_rows[l] = k->rows;
        for (int i = 0; i < p->npts && i < PG_PTS; i++) out->line[l][i][0] = p->pts[i][0], out->line[l][i][1] = p->pts[i][1];
        if (k->target < 100) {
            const float *e = p->pts[p->npts - 1];
            out->dot_rows[out->ndot] = k->rows, out->dot[out->ndot][0] = e[0], out->dot[out->ndot][1] = e[1];
            out->ndot++;
        }
    }
    out->nframe = pg.nframe;
    memcpy(out->frame, pg.frame, sizeof pg.frame);
    return 1;
}

int pg_solve(const PgFace *face, const int *bind_in, const PgArea *area, PgLayout *out) {
    /* (Move and Rotate Camera are the sticks themselves, whatever the LS and RS rows' clicks are on: a row bound to a stick's
       click is in their group) */
    int bind[PG_ROWS];
    memcpy(bind, bind_in, sizeof bind);
    bind[SW_LS] = PAD_LSTICK, bind[SW_RS] = PAD_RSTICK;
    return solve(face, bind, area, out);
}

/* ---- drawing ---- */
static void plot(uint8_t *img, int x, int y, float a) {
    if (x < 0 || y < 0 || x >= PG_W || y >= PG_H || a <= 0) return;
    const int v = (int)(a * 255 + 0.5f);
    uint8_t *q = &img[(size_t)y * PG_W + x];
    if (v > *q) *q = (uint8_t)(v > 255 ? 255 : v);
}

static void fill_box(uint8_t *img, const PgBox *b) {
    const int x0 = (int)floorf(b->x0), x1 = (int)ceilf(b->x1), y0 = (int)floorf(b->y0), y1 = (int)ceilf(b->y1);
    for (int y = y0; y < y1; y++) {
        const float cy = fminf(b->y1, (float)y + 1) - fmaxf(b->y0, (float)y);
        if (cy <= 0) continue;
        for (int x = x0; x < x1; x++) {
            const float cx = fminf(b->x1, (float)x + 1) - fmaxf(b->x0, (float)x);
            if (cx > 0) plot(img, x, y, cx * cy);
        }
    }
}

/* a shape by its signed distance (inside negative), sampled 4x4 a pixel over its box */
typedef float (*Dist)(const void *shape, float x, float y);

static void fill_dist(uint8_t *img, Dist d, const void *shape, float x0, float y0, float x1, float y1) {
    for (int y = (int)floorf(y0); y < (int)ceilf(y1); y++)
        for (int x = (int)floorf(x0); x < (int)ceilf(x1); x++) {
            int in = 0;
            for (int sy = 0; sy < 4; sy++)
                for (int sx = 0; sx < 4; sx++) in += d(shape, x + (sx + 0.5f) / 4, y + (sy + 0.5f) / 4) <= 0;
            if (in) plot(img, x, y, in / 16.0f);
        }
}

static float dot_dist(const void *s, float x, float y) {
    const float *c = (const float *)s;
    return hypotf(x - c[0], y - c[1]) - DOT_R;
}

/* a jump: the upper half of a ring as wide as a line, from one end of the gap to the other */
static float hop_dist(const void *s, float x, float y) {
    const float *c = (const float *)s;
    if (y > c[1]) return fabsf(x - c[0]) - HOP_R <= LINE_HALF && fabsf(x - c[0]) >= HOP_R - LINE_HALF ? y - c[1] - LINE_HALF : 1;
    return fabsf(hypotf(x - c[0], y - c[1]) - HOP_R) - LINE_HALF;
}

/* a rounded box's outline (rotated 45 degrees for a diamond) */
static float frame_dist(const void *s, float x, float y) {
    const PgFrame *f = (const PgFrame *)s;
    float u = x - f->cx, v = y - f->cy, a = f->a, b = f->b;
    const float r = 16;
    if (f->diamond) {
        const float k = 0.70710678f, ru = (u + v) * k, rv = (u - v) * k;
        u = ru, v = rv;
        a = b = f->a * k + r * (1 - k);   /* (its corners, rounded, still at a from the middle) */
    }
    const float qx = fabsf(u) - (a - r), qy = fabsf(v) - (b - r);
    const float out = hypotf(fmaxf(qx, 0), fmaxf(qy, 0)) + fminf(fmaxf(qx, qy), 0) - r;
    return fabsf(out) - FRAME_HALF;
}

void pg_draw(const PgLayout *l, uint8_t *img) { pg_draw_rows(l, img, -1); }

void pg_draw_rows(const PgLayout *l, uint8_t *img, int rows) {
    memset(img, 0, (size_t)PG_W * PG_H);
    for (int i = 0; i < l->nbox; i++)
        if (l->box_rows[i] & rows) fill_box(img, &l->box[i]);
    for (int i = 0; i < l->ndot; i++)
        if (l->dot_rows[i] & rows) fill_dist(img, dot_dist, l->dot[i], l->dot[i][0] - DOT_R - 1, l->dot[i][1] - DOT_R - 1, l->dot[i][0] + DOT_R + 1,
                  l->dot[i][1] + DOT_R + 1);
    for (int i = 0; i < l->nframe; i++) {
        if (!(l->frame_rows[i] & rows)) continue;
        const PgFrame *f = &l->frame[i];
        const float a = f->a + 6, b = f->b + 6;
        fill_dist(img, frame_dist, f, f->cx - a, f->cy - b, f->cx + a, f->cy + b);
    }
    for (int i = 0; i < l->nhop; i++) {
        if (!(l->hop_rows[i] & rows)) continue;
        const float *h = l->hop[i], r = HOP_R + LINE_HALF + 1;
        fill_dist(img, hop_dist, h, h[0] - r, h[1] - r, h[0] + r, h[1] + LINE_HALF);
    }
}

/* ---- BC4, block-linear ---- */
/* a byte's place in a block-linear texture (x in bytes, y in rows of blocks): the Switch 2's GOB (nx2/prompt_assets.py
   gob_offset) */
static size_t gob_offset(size_t x, size_t y, size_t gobs, size_t pitch) {
    const size_t a = (y / (8 * gobs)) * 512 * gobs * pitch + (x / 64) * 512 * gobs + (y % (8 * gobs) / 8) * 512;
    return a + (((x & 63) >> 5) << 8 | ((y & 7) >> 2) << 7 | ((x & 31) >> 4) << 6 | ((y >> 1) & 1) << 5 | (y & 1) << 4 | (x & 15));
}

size_t pg_bc4_size(int w, int h, int gobs) {
    const size_t bw = (size_t)(w + 3) / 4, bh = (size_t)(h + 3) / 4, pitch = (bw * 8 + 63) / 64;
    const size_t rows = (bh + 8 * (size_t)gobs - 1) / (8 * (size_t)gobs);
    return rows * 512 * (size_t)gobs * pitch;
}

size_t pg_bc4(const uint8_t *img, int w, int h, int gobs, uint8_t *out) {
    const size_t bw = (size_t)(w + 3) / 4, bh = (size_t)(h + 3) / 4, pitch = (bw * 8 + 63) / 64;
    const size_t n = pg_bc4_size(w, h, gobs);
    memset(out, 0, n);
    for (size_t by = 0; by < bh; by++)
        for (size_t bx = 0; bx < bw; bx++) {
            int v[16], hi = 0, lo = 255;
            for (int i = 0; i < 16; i++) {
                const size_t x = bx * 4 + (size_t)(i & 3), y = by * 4 + (size_t)(i >> 2);
                v[i] = x < (size_t)w && y < (size_t)h ? img[y * (size_t)w + x] : 0;
                if (v[i] > hi) hi = v[i];
                if (v[i] < lo) lo = v[i];
            }
            uint8_t *b = out + gob_offset(bx * 8, by, (size_t)gobs, pitch);
            b[0] = (uint8_t)hi, b[1] = (uint8_t)lo;
            uint64_t idx = 0;
            if (hi > lo) {   /* (0 the lightest, 1 the darkest, 2..7 between: nx2/prompt_assets.py encode_bc4) */
                for (int i = 0; i < 16; i++) {
                    const int t = (int)lrintf((float)(v[i] - lo) * 7 / (float)(hi - lo));
                    const uint64_t code = t == 7 ? 0 : t == 0 ? 1 : (uint64_t)(8 - t);
                    idx |= code << (3 * i);
                }
            }
            for (int i = 0; i < 6; i++) b[2 + i] = (uint8_t)(idx >> (8 * i));
        }
    return n;
}
