/* host/prompts.c's texture_runs, note_binds and letter_binds (cut) over a textures.bin as build-assets' textures.rs writes it: what each
   entry's runs are chosen for (note_icons.cpp's cases). */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "cut/prompts_switch_buttons.inc"
;
enum { HOS_PROMPT_SWITCH = 0, HOS_PROMPT_KEYBOARD = 5 };
/* (host/prompts_parts.h: the controls' Ocarina note rows, L R A Y X, after the buttons' and the movement keys: each row's pad
   input, then each row's first key) */
#define NOTE_ROW_PAD (2 * HOS_SW_N + 4)
#define NOTE_ROW_KEY (NOTE_ROW_PAD + 5)
#define BINDS (NOTE_ROW_KEY + 5)
static int keyboard_textures = 1;   /* (a build that drew the keyboard face's textures; 0: the Switch's on its controls) */
typedef struct { uint32_t off, len, idx; const uint8_t *data; } Run;
static void hos_log(const char *f, ...) { (void)f; }
static inline uint32_t rd32le(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static inline void wr32le(uint8_t *p, uint32_t v) { for (int i = 0; i < 4; i++) p[i] = (uint8_t)(v >> 8 * i); }
enum { HOS_PAD_RS_UP = 26, HOS_PAD_RS_DOWN = 27, HOS_PAD_RS_LEFT = 28, HOS_PAD_RS_RIGHT = 29, HOS_PAD_N64_A = 30,
       MAX_PATH = 260 };   /* (host/prompts_parts.h's; the host's) */
#define MAGIC 0x18029a7fu   /* (host/prompts.c's: the font's header) */
static const char *const faces[] = {"switch"};
static uint8_t *read_all(const char *path, const char *magic, long *n);
int game_prompts_font_paddles(const uint8_t *otf, size_t n);
/* (each Switch button's pad input by default: A east, B south, X north, Y west, L and R the shoulder buttons) */
static const unsigned char hos_prompt_switch_pad[HOS_SW_N] = {
    [HOS_SW_A] = 1, [HOS_SW_B] = 0, [HOS_SW_X] = 3, [HOS_SW_Y] = 2, [HOS_SW_L] = 9, [HOS_SW_R] = 10};
#include "cut/prompts_texture_runs.inc"

void ring_places_of(int face, const int *bind, int place[4]) { ring_places(face, bind, place); }
void set_keyboard_textures(int on) { keyboard_textures = on; }
int sw_count(void) { return HOS_SW_N; }
int binds_count(void) { return BINDS; }
int note_row_pad(void) { return NOTE_ROW_PAD; }
int note_row_key(void) { return NOTE_ROW_KEY; }

/* entries of (Switch button, pad input, flags, one run at off of one byte) as a textures.bin: "HPTX", u32 count, each u8 u8
   u16 u32, u32 off, u32 len, byte; its bytes */
static size_t bin_of(uint8_t bin[8 + 32 * 17], const uint8_t (*entries)[4], const uint32_t *offs, int n) {
    size_t at = 8;
    memcpy(bin, "HPTX", 4);
    for (int i = 0; i < 4; i++) bin[4 + i] = (uint8_t)(n >> 8 * i);
    for (int e = 0; e < n; e++) {
        const uint32_t w[3] = {1, offs[e], 1};
        memcpy(bin + at, entries[e], 4);
        for (int k = 0; k < 3; k++)
            for (int i = 0; i < 4; i++) bin[at + 4 + 4 * k + i] = (uint8_t)(w[k] >> 8 * i);
        bin[at + 16] = 'x';
        at += 17;
    }
    return at;
}
/* whether they have the N64's A, the file's last `cut` bytes missing (n < 0: no file) */
int n64_a_built_in(const uint8_t (*entries)[4], const uint32_t *offs, int n, int cut) {
    uint8_t bin[8 + 32 * 17];
    if (n < 0) return bin_has(NULL, 0, HOS_PAD_N64_A);
    const size_t at = bin_of(bin, entries, offs, n);
    return bin_has(bin, (long)at - cut, HOS_PAD_N64_A);
}
/* what the start finds a build to have, 1 the N64's A, 2 the paddles' icons: its textures' entries (n < 0: no file) and its
   font (-1 none, 0 one from before the paddles' icons, 1 one with them: a word the stand-in for the game side knows, behind the
   header and under its key, as the build writes a font) */
static uint8_t built_bin[8 + 32 * 17], built_font[16];
static size_t built_bin_n, built_font_n;
static uint8_t *read_all(const char *path, const char *magic, long *n) {
    const int font = !strcmp(path, "data/prompts/External.bfotf");
    if (!font && strcmp(path, "data/prompts/switch/textures.bin")) return NULL;
    const size_t size = font ? built_font_n : built_bin_n;
    uint8_t *b = size ? malloc(size) : NULL;
    if (!b || (magic && memcmp(built_bin, magic, 4))) return free(b), NULL;
    *n = (long)size;
    return memcpy(b, font ? built_font : built_bin, size);
}
int game_prompts_font_paddles(const uint8_t *otf, size_t n) { return n == 8 && !memcmp(otf, "OTTOpads", 8); }
int found_built(const uint8_t (*entries)[4], const uint32_t *offs, int n, int font) {
    const uint32_t key = 0x5A17C3E9;
    built_bin_n = n < 0 ? 0 : bin_of(built_bin, entries, offs, n);
    built_font_n = font < 0 ? 0 : sizeof built_font;
    memcpy(built_font + 8, font > 0 ? "OTTOpads" : "OTTOnone", 8);
    wr32le(built_font, key ^ MAGIC);
    for (int i = 8; i < 16; i += 4) wr32le(built_font + i, rd32le(built_font + i) ^ key);
    find_built("data/");
    return hos_prompts_n64_a() | hos_prompts_paddles() << 1;
}
/* an entry of two runs, of 3 bytes and 5 (each byte the N64's A's number), then one for an input */
int n64_a_after_runs(int input) {
    uint8_t bin[8 + 8 + 8 + 3 + 8 + 5 + 8] = "HPTX";
    memset(bin + 24, HOS_PAD_N64_A, 3), memset(bin + 35, HOS_PAD_N64_A, 5);
    bin[4] = 2, bin[12] = 2, bin[20] = 3, bin[31] = 5, bin[41] = (uint8_t)input;
    return bin_has(bin, sizeof bin, HOS_PAD_N64_A);
}
/* the runs bind (BINDS) chooses on face (keyboard: its keys) */
int note_icon_chosen(const uint8_t (*entries)[4], const uint32_t *offs, int n, const int *bind, int face, uint32_t off) {
    uint8_t bin[8 + 32 * 17];
    const size_t at = bin_of(bin, entries, offs, n);
    size_t nruns;
    int notes[HOS_SW_N], letters[HOS_SW_N];
    const int *tb = face == HOS_PROMPT_KEYBOARD ? bind + HOS_SW_N : bind;   /* (texture_bind's, the keyboard's own textures) */
    Run *runs = texture_runs(face == HOS_PROMPT_KEYBOARD, bin, (long)at, tb, note_binds(face, tb, bind, bin, (long)at, notes),
                             letter_binds(face, tb, bin, (long)at, letters), &nruns);
    int found = 0;
    for (size_t i = 0; i < nruns; i++) found |= runs[i].off == off;
    free(runs);
    return found;
}
