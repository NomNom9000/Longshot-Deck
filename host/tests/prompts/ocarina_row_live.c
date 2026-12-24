/* host/prompts.c hos_prompts_live, the Ocarina note rows in play, the face and the controls as served:
   - a note row set writes the font where the game keeps it, once, so the game side rewrites the ocarina's note line
     (game-core prompts.rs note_box, note_code) and follows the rows from then on; with no row set the font stays as served.
     The In play controls write it live once too. A write that failed is tried again at the next change of the face or the controls, not at every pass;
   - the layouts are written again for the hint's spacing (hint_shift) once the texts show the rows' icons, and at each
     change of a row after: never spaced for icons the texts don't show (a failed write of another face's font leaves the
     texts on the font written before). */
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#define MAX_PATH 260
typedef long LONG;
/* (the controls: a button's, then a movement key, then the note rows' pad inputs and keys, as host/prompts_parts.h lays them out) */
enum { PART_TEXTURES, PART_LAYOUTS, PART_FONT, PARTS, BUTTON_BINDS = 4, NOTE_ROW_PAD = 5, NOTE_ROW_KEY = 10, BINDS = 15 };
enum { HOS_PROMPTS_LIVE_TEXTURES = 1, HOS_PROMPTS_LIVE_LAYOUTS = 2, HOS_PROMPTS_LIVE_TEXTS = 4, HOS_PROMPTS_LIVE_ALL = 7 };
static struct { uint32_t found; } tex;
static uint64_t game_prompts_layouts_at(void) { return 0x10000; }   /* (the layouts found where the game keeps them) */
static uint64_t game_prompts_font_at(void) { return 0x20000; }      /* (and the font) */
static int act_rows;   /* (In play controls on face buttons) */
static int game_in_play_moves_hints(void) { return act_rows; }
static int game_prompts_textures_found(uint32_t *found) { if (found) *found = 0; return 0; }
static uint64_t lay_n;
static volatile LONG romfs_state[3] = {2, 3, 2};   /* (the font and the layouts served; the textures a mod's) */
static const void *startup_guide;
static int live_face_now = 1, live_bind_now[BINDS], part_face[PARTS] = {1, 1, 1}, part_bind[PARTS][BINDS];
static int served_face[PARTS], served_bind[PARTS][BINDS];
static int row = 26, move, fonts_written, layouts_written, font_fails, face_now = 1, spaced_rows;   /* (row: the L row's pad input) */
static LONG InterlockedCompareExchange(volatile LONG *p, LONG v, LONG expected) { LONG old = *p; if (old == expected) *p = v; return old; }
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG old = *p; *p = v; return old; }
static int64_t hos_now_ns(void) { static int64_t now; return now += 200000000; }
static void find_layouts(void) {}
static void binds_now(int *bind) {
    memset(bind, 0, BINDS * sizeof *bind);
    for (int r = 0; r < 5; r++) bind[NOTE_ROW_PAD + r] = -1;
    bind[NOTE_ROW_PAD] = row, bind[BUTTON_BINDS] = move;
}
static void hos_prompts_current_binds(int face, int *bind) { (void)face, binds_now(bind); }
static int live_face(void) { return face_now; }   /* (the face as served, 1, unless changed) */
static int setup(char *dir, size_t n, int *start) { (void)dir; (void)n; (void)start; return 1; }
static void texture_bin(const char *dir, int face) { (void)dir; (void)face; }
static void live_textures(const char *dir, int face, const int *bind) { (void)dir; (void)face; (void)bind; }
static int font_live, lay_rows_part;   /* (as served: the font of the start, the hint spaced for the buttons) */
static int hint_rows(const int *bind);
static void live_layouts(const char *dir, int face, const int *bind) {
    (void)dir, (void)face;
    layouts_written++;
    spaced_rows = hint_rows(bind);   /* (as layout_runs spaces the hint) */
}
static int live_font(const char *dir, int face, const int *bind) {
    (void)dir, (void)face, (void)bind;
    fonts_written++;
    return !font_fails;
}
#include "cut/prompts_live.inc"
static int fail(const char *what, int got) {
    printf("%s (%d)\n", what, got);
    return 1;
}
int main(void) {
    /* (served with the L row on the right stick's up: the parts' files as served are of these controls) */
    for (int p = 0; p < PARTS; p++) binds_now(part_bind[p]);
    /* (the font can't be written: the hint stays spaced for the buttons the texts show, the write not tried at each pass) */
    font_fails = 1;
    hos_prompts_live();
    hos_prompts_live();
    if (fonts_written != 1) return fail("a row set, the font not written: tried once", fonts_written);
    if (layouts_written) return fail("a row set, the font not written: the hint as served", layouts_written);
    /* (a movement key moved, the font's alone: the font tried again and written; the hint spaced for the rows in that
       pass, though the controls the layouts follow are as they were) */
    font_fails = 0, move = 0x49;
    hos_prompts_live();
    if (fonts_written != 2) return fail("a movement key moved: the font tried again", fonts_written);
    if (layouts_written != 1 || !spaced_rows) return fail("the font written live: the hint spaced for the rows, in that pass", layouts_written);
    hos_prompts_live();
    if (fonts_written != 2 || layouts_written != 1) return fail("nothing changed: nothing written", layouts_written);
    /* (the row moved, then cleared: the font and the hint follow) */
    row = 27;
    hos_prompts_live();
    if (fonts_written != 3 || layouts_written != 2) return fail("the row moved: the font and the layouts written", layouts_written);
    row = -1;
    hos_prompts_live();
    if (fonts_written != 4 || layouts_written != 3) return fail("the row cleared: the font and the layouts written", layouts_written);
    if (spaced_rows) return fail("no row set: the hint spaced for the buttons", spaced_rows);
    /* (another face whose font can't be written: the texts keep the font written before, and so the hint its spacing) */
    font_fails = 1, face_now = 2, row = 28;
    hos_prompts_live();
    if (fonts_written != 5 || layouts_written != 4) return fail("another face: the font and the layouts written", fonts_written);
    if (!spaced_rows) return fail("another face's font not written: the hint still spaced for the rows", spaced_rows);
    /* (no note row, the In play controls set: the font written live once, the hint as served) */
    for (int p = 0; p < PARTS; p++) row = -1, binds_now(part_bind[p]), part_face[p] = face_now;
    font_live = lay_rows_part = font_fails = fonts_written = layouts_written = 0;
    hos_prompts_live();
    if (fonts_written) return fail("nothing set: the font as served", fonts_written);
    act_rows = 1;
    hos_prompts_live();
    hos_prompts_live();
    if (fonts_written != 1) return fail("the In play controls set: the font written once", fonts_written);
    if (layouts_written) return fail("the In play controls set: the hint as served", layouts_written);
    puts("ok");
    return 0;
}
