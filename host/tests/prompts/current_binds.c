/* host/prompts_binds.c hos_prompts_current_binds, the controls the prompts follow: each button's pad input and first key
   (each the second slot's when the first is clear), then the first key of each way the keys move, then each Ocarina note
   row's pad input and first key (each the second slot's when the first is clear); one snapshot read a call. With N64
   ocarina button prompts on, the note rows' pad inputs are the N64's A and C buttons' (the low D HOS_PAD_N64_A, then the
   right stick's down, right, left, up), whatever they are bound to; their keys and every button as bound. Where the build
   has no N64 A (hos_prompts_n64_a), every row as bound. A first input the face shown has no icon for (Guide but with the
   Switch's; a stick's press on the Steam Deck; a paddle where the build has none for them, hos_prompts_paddles) gives way to
   a second it has one for. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "c_check.h"
#include "host/prompts_parts.h"
static int move_key[4][2], reads;
static const int *pair;   /* (set: A's and the L note row's pad slots, in place of theirs below) */
/* (button, pad slots; the rest unbound: B on both, X on the second alone, Y on a paddle, L on the second's 0) */
static const int pads[5][3] = {{HOS_SW_A, 0, -1}, {HOS_SW_B, 10, 4}, {HOS_SW_X, -1, 9}, {HOS_SW_Y, 17, -1}, {HOS_SW_L, -1, 0}};
static const int keys[5][3] = {{0, 0x45, 0}, {1, 0, 0x01}, {2, 0x07, 0}, {4, 0, 0x46}, {5, 0, 0}};   /* (button, slots) */
/* (the note rows L R A Y X: pad slots, key slots; L on a pad input, R on its second slot's and a key, A on a key's second
   slot, Y and X unset) */
static const int rows[5][4] = {{11, -1, 0, 0}, {-1, 13, 0x4B, 0}, {-1, -1, 0, 0x4A}, {-1, -1, 0, 0}, {-1, -1, 0, 0}};
void game_binds_read(GameBinds *out) {
    reads++;
    *out = (GameBinds){0};
    for (int b = 0; b < HOS_SW_N; b++) out->pad[b][0] = out->pad[b][1] = -1;
    for (int i = 0; i < 5; i++) out->pad[pads[i][0]][0] = (int8_t)pads[i][1], out->pad[pads[i][0]][1] = (int8_t)pads[i][2];
    for (int i = 0; i < 5; i++) out->key[keys[i][0]][0] = keys[i][1], out->key[keys[i][0]][1] = keys[i][2];
    for (int m = 0; m < 4; m++)
        out->key[HOS_KEY_MOVE_UP + m][0] = (uint8_t)move_key[m][0], out->key[HOS_KEY_MOVE_UP + m][1] = (uint8_t)move_key[m][1];
    for (int r = 0; r < 5; r++) {
        const int row = HOS_KEY_OC_NOTE_L + r;
        out->pad[row][0] = (int8_t)rows[r][0], out->pad[row][1] = (int8_t)rows[r][1];
        out->key[row][0] = (uint8_t)rows[r][2], out->key[row][1] = (uint8_t)rows[r][3];
    }
    for (int s = 0; pair && s < 2; s++) out->pad[HOS_SW_A][s] = out->pad[HOS_KEY_OC_NOTE_L][s] = (int8_t)pair[s];
}
static int first(int a, int b) { if (a <= 0 || a > 0xFF) a = b; return a > 0 && a <= 0xFF ? a : 0; }
static LsSettings settings;
static int settings_on;   /* (0: no game yet, game_settings NULL) */
const LsSettings *game_settings(void) { return settings_on ? &settings : NULL; }
static int a_built = 1;
int hos_prompts_n64_a(void) { return a_built; }
static int paddles_built;
int hos_prompts_paddles(void) { return paddles_built; }

int main(void) {
    static const int moves[5][4][2] = {   /* W A S D; up on I; up on I's second slot; up unbound; down on K */
        {{0x57, 0}, {0x53, 0}, {0x41, 0}, {0x44, 0}}, {{0x49, 0}, {0x53, 0}, {0x41, 0}, {0x44, 0}},
        {{0, 0x49}, {0x53, 0}, {0x41, 0}, {0x44, 0}}, {{0, 0}, {0x53, 0}, {0x41, 0}, {0x44, 0}},
        {{0x57, 0}, {0x4B, 0}, {0x41, 0}, {0x44, 0}}};
    int got[5][BINDS];
    CHECK(BINDS == 2 * HOS_SW_N + 4 + 2 * 5);
    CHECK(NOTE_ROW_PAD == 2 * HOS_SW_N + 4 && NOTE_ROW_KEY == NOTE_ROW_PAD + 5);
    for (int s = 0; s < 5; s++) {
        memcpy(move_key, moves[s], sizeof move_key);
        reads = 0;
        hos_prompts_current_binds(HOS_PROMPT_XBOX, got[s]);
        CHECK(reads == 1);
        int want[BINDS];
        for (int b = 0; b < HOS_SW_N; b++) want[b] = -1, want[HOS_SW_N + b] = 0;
        for (int i = 0; i < 5; i++) want[pads[i][0]] = pads[i][1] >= 0 ? pads[i][1] : pads[i][2];
        for (int i = 0; i < 5; i++) want[HOS_SW_N + keys[i][0]] = first(keys[i][1], keys[i][2]);
        for (int m = 0; m < 4; m++) want[2 * HOS_SW_N + m] = first(moves[s][m][0], moves[s][m][1]);
        for (int r = 0; r < 5; r++)
            want[NOTE_ROW_PAD + r] = rows[r][0] >= 0 ? rows[r][0] : rows[r][1], want[NOTE_ROW_KEY + r] = first(rows[r][2], rows[r][3]);
        CHECK(!memcmp(got[s], want, sizeof want));
    }
    /* (N64 ocarina button prompts: off as bound; on, the note rows' pad inputs the N64's, the rest as bound) */
    int as_bound[BINDS], n64[BINDS];
    memcpy(move_key, moves[0], sizeof move_key);
    settings_on = 1;
    settings.ocarina_n64_prompts = 0;
    hos_prompts_current_binds(HOS_PROMPT_XBOX, as_bound);
    CHECK(!memcmp(as_bound, got[0], sizeof as_bound));
    settings.ocarina_n64_prompts = 1;
    hos_prompts_current_binds(HOS_PROMPT_XBOX, n64);
    static const int n64_pads[5] = {HOS_PAD_N64_A, HOS_PAD_RS_DOWN, HOS_PAD_RS_RIGHT, HOS_PAD_RS_LEFT, HOS_PAD_RS_UP};
    CHECK(HOS_PAD_N64_A == 30 && HOS_PAD_RS_DOWN == 27 && HOS_PAD_RS_RIGHT == 29 && HOS_PAD_RS_LEFT == 28 && HOS_PAD_RS_UP == 26);
    for (int i = 0; i < BINDS; i++) {
        const int row = i - NOTE_ROW_PAD;
        CHECK(n64[i] == (row >= 0 && row < 5 ? n64_pads[row] : as_bound[i]));
    }
    /* (a build older than the A: every row as bound, the low D on its row's own input (11), not L's button's) */
    a_built = 0;
    hos_prompts_current_binds(HOS_PROMPT_XBOX, n64);
    CHECK(as_bound[NOTE_ROW_PAD] == 11 && as_bound[HOS_SW_L] != 11);
    CHECK(!memcmp(n64, as_bound, sizeof n64));
    a_built = 1;
    settings_on = 0;
    /* (a first input without an icon on the face shown gives way to a second with one; a way of the right stick has one for a
       note alone: face, slots, the button's, the note's) */
    enum { UP = HOS_PAD_NORTH, PADDLE = HOS_PAD_RPADDLE1, OTHER = HOS_PAD_LPADDLE2, WAY = HOS_PAD_RS_UP };
    static const int cases[][5] = {
        {HOS_PROMPT_XBOX, PADDLE, UP, UP, UP}, {HOS_PROMPT_SWITCH, PADDLE, UP, UP, UP}, {HOS_PROMPT_KEYBOARD, PADDLE, UP, UP, UP},
        {HOS_PROMPT_XBOX, HOS_PAD_GUIDE, UP, UP, UP}, {HOS_PROMPT_PS5, HOS_PAD_GUIDE, UP, UP, UP},
        {HOS_PROMPT_SWITCH, HOS_PAD_GUIDE, UP, HOS_PAD_GUIDE, HOS_PAD_GUIDE},
        {HOS_PROMPT_KEYBOARD, HOS_PAD_GUIDE, UP, HOS_PAD_GUIDE, HOS_PAD_GUIDE},
        {HOS_PROMPT_STEAMDECK, HOS_PAD_LSTICK, UP, UP, UP}, {HOS_PROMPT_STEAMDECK, HOS_PAD_RSTICK, UP, UP, UP},
        {HOS_PROMPT_XBOX, HOS_PAD_LSTICK, UP, HOS_PAD_LSTICK, HOS_PAD_LSTICK},
        {HOS_PROMPT_XBOX, UP, PADDLE, UP, UP}, {HOS_PROMPT_XBOX, UP, HOS_PAD_WEST, UP, UP},
        /* (neither has one: the first, unless it is empty) */
        {HOS_PROMPT_XBOX, PADDLE, OTHER, PADDLE, PADDLE}, {HOS_PROMPT_XBOX, PADDLE, HOS_PAD_GUIDE, PADDLE, PADDLE},
        {HOS_PROMPT_XBOX, PADDLE, -1, PADDLE, PADDLE}, {HOS_PROMPT_XBOX, -1, PADDLE, PADDLE, PADDLE}, {HOS_PROMPT_XBOX, -1, -1, -1, -1},
        {HOS_PROMPT_XBOX, PADDLE, WAY, PADDLE, WAY}, {HOS_PROMPT_XBOX, WAY, UP, UP, WAY}};
    for (size_t c = 0; c < sizeof cases / sizeof *cases; c++) {
        int shown[BINDS];
        pair = cases[c] + 1;
        hos_prompts_current_binds(cases[c][0], shown);
        if (shown[HOS_SW_A] != cases[c][3] || shown[NOTE_ROW_PAD] != cases[c][4])
            printf("face %d, inputs %d and %d: the button on %d, not %d; the note on %d, not %d\n", cases[c][0], pair[0], pair[1],
                   shown[HOS_SW_A], cases[c][3], shown[NOTE_ROW_PAD], cases[c][4]);
        CHECK(shown[HOS_SW_A] == cases[c][3] && shown[NOTE_ROW_PAD] == cases[c][4]);
        CHECK(shown[HOS_SW_B] == 10);   /* (another button as before) */
    }
    /* (a build with the paddles' icons: a paddle first shows, and a paddle second in place of an input without one) */
    static const int with[][4] = {
        {HOS_PROMPT_SWITCH, PADDLE, UP, PADDLE}, {HOS_PROMPT_XBOX, PADDLE, UP, PADDLE}, {HOS_PROMPT_PS4, PADDLE, UP, PADDLE},
        {HOS_PROMPT_PS5, OTHER, UP, OTHER}, {HOS_PROMPT_STEAMDECK, OTHER, UP, OTHER}, {HOS_PROMPT_KEYBOARD, PADDLE, UP, PADDLE},
        {HOS_PROMPT_XBOX, HOS_PAD_GUIDE, PADDLE, PADDLE}, {HOS_PROMPT_STEAMDECK, HOS_PAD_LSTICK, OTHER, OTHER},
        {HOS_PROMPT_XBOX, UP, PADDLE, UP}, {HOS_PROMPT_XBOX, HOS_PAD_GUIDE, UP, UP}};
    paddles_built = 1;
    for (size_t c = 0; c < sizeof with / sizeof *with; c++) {
        int shown[BINDS];
        pair = with[c] + 1;
        hos_prompts_current_binds(with[c][0], shown);
        CHECK(shown[HOS_SW_A] == with[c][3] && shown[NOTE_ROW_PAD] == with[c][3]);
    }
    return LS_DONE();
}
