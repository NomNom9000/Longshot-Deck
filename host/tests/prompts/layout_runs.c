/* host/prompts.c's layout_runs (cut): what ring.bin has written over the game's layouts. The Talk ring's entries only once a
   button moved, and only those for the places the buttons are at; the staff's blank notes' (placed 0xff) whatever the
   controls; a note's shadows, flash and ripple (placed 0xfe) while its icon is of another shape than its Switch button's:
   L and R on any but the Switch's own shoulder buttons, the others off the round ones, by the input that plays it. On an
   input the face has no picture for (the Guide button on any but the Switch's, the stick presses on the Steam Deck's, a
   paddle in a build from before their icons, none) the note shows its default button, so the parts are that button's; with no key on the keyboard's it is
   the game's picture, with its own. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "cut/prompts_switch_buttons.inc"
;
enum { HOS_PROMPT_SWITCH = 0, HOS_PROMPT_XBOX = 1, HOS_PROMPT_STEAMDECK = 4, HOS_PROMPT_KEYBOARD = 5,
       MAX_PATH = 260, INVALID_FILE_ATTRIBUTES = -1 };
/* (gpu/vk/vk_api.h's pad inputs, and host/prompts_parts.h's N64 A) */
enum { HOS_PAD_SOUTH, HOS_PAD_EAST, HOS_PAD_WEST, HOS_PAD_NORTH, HOS_PAD_GUIDE = 5, HOS_PAD_LSTICK = 7, HOS_PAD_RSTICK, HOS_PAD_LSHOULDER,
       HOS_PAD_RSHOULDER, HOS_PAD_LTRIGGER = 15, HOS_PAD_RPADDLE1 = 17, HOS_PAD_LPADDLE2 = 20,
       HOS_PAD_RS_UP = 26, HOS_PAD_RS_DOWN, HOS_PAD_RS_LEFT, HOS_PAD_RS_RIGHT,
       HOS_PAD_N64_A };
/* (host/prompts_parts.h: the controls' Ocarina note rows, L R A Y X, after the buttons' and the movement keys) */
#define NOTE_ROW_PAD (2 * HOS_SW_N + 4)
#define NOTE_ROW_KEY (NOTE_ROW_PAD + 5)
#define BINDS (NOTE_ROW_KEY + 5)
static int keyboard_textures = 1;
static const int hos_prompt_switch_pad[HOS_SW_N] = {
    [HOS_SW_A] = HOS_PAD_EAST, [HOS_SW_B] = HOS_PAD_SOUTH, [HOS_SW_X] = HOS_PAD_NORTH, [HOS_SW_Y] = HOS_PAD_WEST,
    [HOS_SW_L] = HOS_PAD_LSHOULDER, [HOS_SW_R] = HOS_PAD_RSHOULDER};
#include "cut/prompts_run_type.inc"
 GamePromptsRun;
typedef GamePromptsRun Run;
#include "cut/prompts_layout_type.inc"
} Layout;
static const char *const faces[] = {"switch", "xbox", "ps5", "ps4", "steamdeck", "keyboard"};
static inline uint32_t rd32le(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static int textures = 1;   /* (whether the build has the faces' textures.bin) */
static int paddles = 1;    /* (whether they have the paddles' pictures) */
static int GetFileAttributesA(const char *path) { return strstr(path, "textures.bin") && !textures ? INVALID_FILE_ATTRIBUTES : 0; }
static void hos_log(const char *fmt, ...) { (void)fmt; }
static int hint_rows(const int *bind) { (void)bind; return 0; }
static uint64_t fnv(uint64_t h, const void *p, size_t n) {
    for (size_t i = 0; i < n; i++) h = (h ^ ((const uint8_t *)p)[i]) * 0x100000001b3ull;
    return h;
}
static int places[4];
static void ring_places(int face, const int *pads, int place[4]) { (void)face, (void)pads; memcpy(place, places, sizeof places); }
static void hint_shift(const uint8_t *hint, long hn, int face, const int *bind, int rows, float shift[6]) {
    (void)hint, (void)hn, (void)face, (void)bind, (void)rows, (void)shift;
}

/* ring.bin as build-assets' layout.rs ring_bin writes it: each entry (group, placed, place) one run of one byte */
static const uint8_t entries[][3] = {
    {0, 0, 0}, {0, 0, 1}, {1, 1, 1}, {1, 1, 0}, {0xff, 0xff, 0},   /* (A at its place and B's, B at its and A's, the blanks) */
    {HOS_SW_X, 0xfe, 0}, {HOS_SW_Y, 0xfe, 0}, {HOS_SW_A, 0xfe, 0}, {HOS_SW_L, 0xfe, 0}, {HOS_SW_R, 0xfe, 0}, {HOS_SW_B, 0xfe, 0},
};
/* (each run's offset, as written() lists them) */
static const char *const names[] = {"A0", "A1", "B1", "B0", "blanks", "x", "y", "a", "l", "r", "b"};
enum { ENTRIES = sizeof entries / sizeof *entries, ENTRY = 8 + 8 + 1 };
/* a face's textures.bin as build-assets' textures.rs face_layers writes it: a note's picture (flags 1) for each input the face
   has an icon for, but the Switch's own controls', and a letter (flags 0) no note takes; each entry one run of one byte */
static uint8_t *textures_bin(const char *path, long *n) {
    enum { MOST = 6 * 256 + 1 };
    static const int notes[] = {HOS_SW_A, HOS_SW_B, HOS_SW_X, HOS_SW_Y, HOS_SW_L, HOS_SW_R};
    const int sw = strstr(path, "/switch/") != NULL, deck = strstr(path, "/steamdeck/") != NULL,
              keys = strstr(path, "/keyboard/") != NULL;
    uint8_t *b = calloc(1, 8 + MOST * ENTRY), *e = b + 8;
    if (!b) return NULL;
    uint32_t count = 1;
    e[0] = HOS_SW_A, e[1] = HOS_PAD_RPADDLE1, e[4] = 1, e[12] = 1, e += ENTRY;
    for (int k = 0; k < 6; k++)
        for (int in = 0; in < 256; in++) {
            if (keys ? in == 0 : in > HOS_PAD_N64_A || (in >= (paddles ? HOS_PAD_LPADDLE2 + 1 : HOS_PAD_RPADDLE1) && in < HOS_PAD_RS_UP)) continue;
            if (!keys && ((in == HOS_PAD_GUIDE && !sw) || (deck && (in == HOS_PAD_LSTICK || in == HOS_PAD_RSTICK)))) continue;
            if (sw && in == hos_prompt_switch_pad[notes[k]]) continue;
            if (!keys && notes[k] == HOS_SW_B && in >= HOS_PAD_RS_UP) continue;   /* (B plays no note) */
            e[0] = (uint8_t)notes[k], e[1] = (uint8_t)in, e[2] = 1, e[4] = 1, e[12] = 1, e += ENTRY, count++;
        }
    memcpy(b, "HPTX", 4), b[4] = (uint8_t)count, b[5] = (uint8_t)(count >> 8);
    *n = (long)(e - b);
    return b;
}
static uint8_t *read_all(const char *path, const char *magic, long *n) {
    if (strstr(path, "textures.bin")) return textures ? textures_bin(path, n) : NULL;
    if (!strstr(path, "ring.bin")) return NULL;   /* (no hint.bin) */
    uint8_t *b = calloc(1, 8 + ENTRIES * ENTRY);
    if (!b) return NULL;
    memcpy(b, magic, 4), b[4] = ENTRIES;
    for (int e = 0; e < ENTRIES; e++) {
        uint8_t *p = b + 8 + e * ENTRY;
        memcpy(p, entries[e], 3), p[4] = 1, p[8] = (uint8_t)e, p[12] = 1;
    }
    *n = 8 + ENTRIES * ENTRY;
    return b;
}
#include "cut/prompts_layout_runs.inc"

static int bind[BINDS];
static uint64_t key;   /* (the served file's, at the last written()) */
static int written(int face, const char *want, const char *what) {
    Layout o;
    if (!layout_runs("", face, bind, &o)) return printf("%s: no layouts\n", what), 0;
    char got[128] = "";
    for (size_t r = 0; r < o.n; r++) snprintf(got + strlen(got), sizeof got - strlen(got), "%s ", names[o.runs[r].off]);
    key = o.h;
    layout_free(&o);
    if (strcmp(got, want)) return printf("%s: wrote %s, not %s\n", what, got, want), 0;
    return 1;
}

int main(void) {
    for (int b = 0; b < HOS_SW_N; b++) bind[b] = hos_prompt_switch_pad[b], bind[HOS_SW_N + b] = 0x41 + b;
    for (int r = 0; r < 5; r++) bind[NOTE_ROW_PAD + r] = -1;
    memcpy(places, (const int[4]){0, 1, 2, 3}, sizeof places);
    if (!written(HOS_PROMPT_SWITCH, "blanks ", "the Switch's controls and icons")) return 1;
    const uint64_t usual = key;
    bind[HOS_SW_A] = HOS_PAD_RPADDLE1, bind[HOS_SW_L] = HOS_PAD_LPADDLE2, bind[NOTE_ROW_PAD + 1] = HOS_PAD_RPADDLE1;
    if (!written(HOS_PROMPT_SWITCH, "blanks a l r ", "A, L and the R row on paddles: their own pictures' shapes") ||
        !written(HOS_PROMPT_XBOX, "blanks a l r ", "the same with an Xbox pad's icons")) return 1;
    paddles = 0;   /* (a build from before the paddles' icons) */
    if (!written(HOS_PROMPT_SWITCH, "blanks ", "A, L and the R row on paddles: the Switch's own buttons") ||
        !written(HOS_PROMPT_XBOX, "blanks l r ", "the same with an Xbox pad's icons: its B, LB and RB")) return 1;
    paddles = 1;
    bind[HOS_SW_L] = HOS_PAD_LSHOULDER, bind[NOTE_ROW_PAD + 1] = -1;
    /* (the Guide button: the Switch's has an icon, no disc; the others' none) */
    bind[HOS_SW_A] = HOS_PAD_GUIDE;
    if (!written(HOS_PROMPT_SWITCH, "blanks a ", "A on the Switch's Home button") ||
        !written(HOS_PROMPT_XBOX, "blanks l r ", "A on an Xbox pad's Guide button: its B")) return 1;
    bind[HOS_SW_A] = HOS_PAD_LSTICK;
    if (!written(HOS_PROMPT_XBOX, "blanks a l r ", "A on an Xbox pad's left stick") ||
        !written(HOS_PROMPT_STEAMDECK, "blanks l r ", "A on the Steam Deck's left stick: its B")) return 1;
    bind[HOS_SW_A] = HOS_PAD_EAST;
    memcpy(places, (const int[4]){1, 0, 2, 3}, sizeof places);
    if (!written(HOS_PROMPT_SWITCH, "A1 B0 blanks ", "A and B swapped on the ring")) return 1;
    memcpy(places, (const int[4]){0, 1, 2, 3}, sizeof places);
    /* (L on the right stick's press by its note row, R still on RB: L's alone) */
    bind[NOTE_ROW_PAD + 0] = HOS_PAD_RSTICK;
    if (!written(HOS_PROMPT_SWITCH, "blanks l ", "the L row on the right stick")) return 1;
    if (key == usual) return puts("the served file's key did not follow the notes' shapes"), 1;
    bind[NOTE_ROW_PAD + 0] = HOS_PAD_RSHOULDER, bind[NOTE_ROW_PAD + 1] = HOS_PAD_LSHOULDER;
    if (!written(HOS_PROMPT_SWITCH, "blanks l r ", "L and R on each other's shoulder buttons")) return 1;
    /* (N64 ocarina button prompts: the N64's A and the C arrows, all round) */
    static const int n64[5] = {HOS_PAD_N64_A, HOS_PAD_RS_DOWN, HOS_PAD_RS_RIGHT, HOS_PAD_RS_LEFT, HOS_PAD_RS_UP};
    memcpy(bind + NOTE_ROW_PAD, n64, sizeof n64);
    if (!written(HOS_PROMPT_XBOX, "blanks l r ", "the N64's buttons: L and R round, the others as the game's")) return 1;
    for (int r = 0; r < 5; r++) bind[NOTE_ROW_PAD + r] = -1;
    /* (another face's LB and RB are not the Switch's L and R; ZL plays no note) */
    if (!written(HOS_PROMPT_XBOX, "blanks l r ", "the Switch's controls, an Xbox pad's icons")) return 1;
    const uint64_t xbox = key;
    /* (a build with the font alone: the staff's own pictures, with the shapes the game has round them) */
    textures = 0;
    if (!written(HOS_PROMPT_XBOX, "blanks ", "no notes' textures")) return 1;
    if (key == xbox) return puts("the served file's key did not follow the notes' textures"), 1;
    textures = 1;
    bind[HOS_SW_ZL] = HOS_PAD_NORTH;
    if (!written(HOS_PROMPT_XBOX, "blanks l r ", "ZL elsewhere") || key != xbox) return puts("ZL changed the served file's key"), 1;
    /* (the others: A on LT by its row, X by its own button on LB; B, which has no row, on the left stick's press) */
    bind[NOTE_ROW_PAD + 2] = HOS_PAD_LTRIGGER, bind[HOS_SW_X] = HOS_PAD_LSHOULDER, bind[HOS_SW_B] = HOS_PAD_LSTICK;
    if (!written(HOS_PROMPT_XBOX, "blanks x a l r b ", "A on LT, X on LB, B on the left stick")) return 1;
    bind[HOS_SW_X] = -1;
    if (!written(HOS_PROMPT_XBOX, "blanks a l r b ", "X on nothing: its Y")) return 1;
    /* (the keyboard face: keys all, or the Switch's own pictures in a build without its textures) */
    if (!written(HOS_PROMPT_KEYBOARD, "blanks x y a l r b ", "the keyboard's keys")) return 1;
    bind[HOS_SW_N + HOS_SW_A] = 0;
    if (!written(HOS_PROMPT_KEYBOARD, "blanks x y l r b ", "A on no key: the game's picture")) return 1;
    keyboard_textures = 0;
    if (!written(HOS_PROMPT_KEYBOARD, "blanks ", "the keyboard on the Switch's pictures")) return 1;
    return 0;
}
