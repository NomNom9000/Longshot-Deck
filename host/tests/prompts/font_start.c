/* host/prompts.c build and hos_prompts_live, the prompts' font as the game starts with an In play control set: a hint the
   game does not lay out again (riding Epona's) shows no icon when the font is written over after the hint was drawn, so
   the font is served ready for those controls and not written at the first pass after. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define MAX_PATH 260
typedef long LONG;
enum { PART_TEXTURES, PART_LAYOUTS, PART_FONT, PARTS, BUTTON_BINDS = 4, NOTE_ROW_PAD = 5, NOTE_ROW_KEY = 10, BINDS = 15 };
enum { HOS_PROMPTS_LIVE_TEXTURES = 1, HOS_PROMPTS_LIVE_LAYOUTS = 2, HOS_PROMPTS_LIVE_TEXTS = 4, HOS_PROMPTS_LIVE_ALL = 7 };
enum { HOS_PROMPT_KEYBOARD = 5, FONT_BYTES = 8 + 128, FACE = 1 };
static const char *const faces[] = {"switch", "xbox", "ps4", "ps5", "deck", "keyboard"};
static struct { uint32_t found; } tex;
static int act_rows;     /* (In play controls set) */
static int font_found;   /* (the game drew an icon of the font: known where it keeps it) */
static int prepared, served, fonts_written;
static uint64_t game_prompts_layouts_at(void) { return 0x10000; }
static uint64_t game_prompts_font_at(void) { return font_found ? 0x20000 : 0; }
static int game_in_play_moves_hints(void) { return act_rows; }
static int game_prompts_textures_found(uint32_t *found) { if (found) *found = 0; return 0; }
__attribute__((unused)) static void game_prompts_font_start(uint8_t *otf, size_t n, int face, const int *bind) {
    (void)bind;
    if (n == FONT_BYTES - 8 && face == FACE && !served) otf[0] = 0x5a, prepared++;
}
static void game_prompts_font_served(uint32_t n, const uint8_t *head) { served = n == FONT_BYTES ? 1 + (head[0] == 0x5a) : -1; }
static uint64_t lay_n;
static volatile LONG romfs_state[3] = {2, 3, 2};
static const void *startup_guide;
static int live_face_now = FACE, live_bind_now[BINDS], part_face[PARTS] = {FACE, FACE, FACE}, part_bind[PARTS][BINDS];
static int served_face[PARTS], served_bind[PARTS][BINDS];
static LONG InterlockedCompareExchange(volatile LONG *p, LONG v, LONG expected) { LONG old = *p; if (old == expected) *p = v; return old; }
static LONG InterlockedExchange(volatile LONG *p, LONG v) { LONG old = *p; *p = v; return old; }
static int64_t hos_now_ns(void) { static int64_t now; return now += 200000000; }
static void find_layouts(void) {}
static void hos_prompts_current_binds(int face, int *bind) {
    (void)face;
    memset(bind, 0, BINDS * sizeof *bind);
    for (int r = 0; r < 5; r++) bind[NOTE_ROW_PAD + r] = -1;
}
static int live_face(void) { return FACE; }
static int setup(char *dir, size_t n, int *start) { snprintf(dir, n, "d/"); *start = FACE; return 1; }
static void texture_bin(const char *dir, int face) { (void)dir; (void)face; }
static void live_textures(const char *dir, int face, const int *bind) { (void)dir; (void)face; (void)bind; }
static void live_layouts(const char *dir, int face, const int *bind) { (void)dir; (void)face; (void)bind; }
static int font_live, lay_rows_part;
static int live_font(const char *dir, int face, const int *bind) { (void)dir; (void)face; (void)bind; fonts_written++; return 1; }
static char opened_table[MAX_PATH] = "table";
static int game_table(const char *of, char *out, size_t n) { (void)of; (void)out; (void)n; return 0; }
static int hos_romfs_fold(unsigned char c) { return c; }
static int hos_mods_file(const char *rel, char *out, size_t n) { (void)rel; (void)out; (void)n; return 0; }
static int sizes(const char *table, const char *mod, char *path, size_t n) { (void)table; (void)mod; (void)path; (void)n; return 0; }
static int own_sizes(const char *table, char *path, size_t n) { (void)table; (void)path; (void)n; return 0; }
static uint8_t *font_bound(const char *dir, int face, const int *bind, long *n, uint32_t *key, int *bound) {
    (void)dir, (void)face, (void)bind;
    *n = FONT_BYTES, *key = 0, *bound = 0;
    return calloc(1, FONT_BYTES);
}
static uint32_t rd32le(const uint8_t *p) { uint32_t v; memcpy(&v, p, 4); return v; }
static void wr32le(uint8_t *p, uint32_t v) { memcpy(p, &v, 4); }
static int made_dir(char *out, size_t n) { snprintf(out, n, "m/"); return 1; }
static int hos_zs_keep(const char *path, const uint8_t *b, size_t n) { (void)path; (void)b; (void)n; return 1; }
static void part_served(int p, int face, const int *bind) { part_face[p] = face; memcpy(part_bind[p], bind, sizeof part_bind[p]); }
static void hos_log(const char *format, ...) { (void)format; }
#include "cut/prompts_live_pass.inc"
#include "cut/prompts_font_build.inc"
static int fail(const char *what, int got) {
    printf("%s (%d)\n", what, got);
    return 1;
}
/* the game started, its first hint with an icon drawn, then two of the host's passes */
static int start(int in_play) {
    char made[MAX_PATH];
    act_rows = in_play;
    font_live = font_found = prepared = served = fonts_written = 0;
    if (!build(made, sizeof made)) return 0;
    font_found = 1;
    hos_prompts_live();
    hos_prompts_live();
    return 1;
}
int main(void) {
    if (!start(1)) return fail("the font built", 0);
    if (fonts_written) return fail("an In play control set at the start: the font written over after the first hint was drawn", fonts_written);
    if (prepared != 1 || served != 2) return fail("an In play control set at the start: the font made ready, then served", served);
    if (!start(0)) return fail("the font built, no control set", 0);
    if (prepared || served != 1 || fonts_written) return fail("no control set: the font as it is", fonts_written);
    act_rows = 1;
    hos_prompts_live();
    if (fonts_written != 1) return fail("a control set later: the font written live, once", fonts_written);
    puts("ok");
    return 0;
}
