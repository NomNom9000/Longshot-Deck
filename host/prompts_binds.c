/* (longshot) The controls the button prompts follow (host/prompts.c), from the published control table (game_binds_read). host/tests/prompts/current_binds.c compiles this file. */
#include "prompts_parts.h"
#include "prompts_faces.h"   /* (HOS_PROMPT_FACE_ICONS) */
#include "game_settings.h"   /* (HOS_SETTING: N64 ocarina button prompts) */

_Static_assert(BINDS == GAME_PROMPTS_BINDS, "game.h's controls for the prompts are these");

/* the first key bound to Switch button b (a Windows key code, the second slot's when the first is clear), 0 none */
static int first_key(const GameBinds *binds, int b) {
    const int key = binds->key[b][0];
    return key != 0 ? key : binds->key[b][1];
}

/* whether the face shown has an icon for a pad input: one of its controller's (Guide: the Switch's alone; no stick's press on
   the Steam Deck; a paddle in a build with their icons, hos_prompts_paddles), or for an Ocarina note row (note) a way of the
   right stick, a disc on every face */
static int has_icon(int face, int pad, int note) {
    static const unsigned icons[HOS_PROMPT_N] = HOS_PROMPT_FACE_ICONS;
    if (pad >= HOS_PAD_RPADDLE1 && pad <= HOS_PAD_LPADDLE2 && !hos_prompts_paddles()) return 0;
    if (pad >= 0 && pad < HOS_PAD_ART_N) return icons[face] >> pad & 1;
    return note && pad >= HOS_PAD_RS_UP && pad <= HOS_PAD_RS_RIGHT;
}

/* the pad input the prompts show for control b (HOS_PAD_*), -1 none: its first, or the second slot's when the first is clear or
   has no icon on this face (Guide on most) and the second has one */
static int first_pad(const GameBinds *binds, int b, int face) {
    const int pad = binds->pad[b][0], second = binds->pad[b][1], note = b >= HOS_KEY_OC_NOTE_L;
    return pad < 0 || (!has_icon(face, pad, note) && has_icon(face, second, note)) ? second : pad;
}

/* the Ocarina note rows' pad inputs as N64 ocarina button prompts (the Controls page's General row) draw the notes, L R A
   Y X: the low D the N64's A (HOS_PAD_N64_A, a picture), F, A, B and the high D the C buttons' arrows (the right stick's
   down, right, left and up discs), as the N64 played them, whatever plays them now (host/nn_hid.c oc_notes reads the
   game's own table). Pad faces only: the keyboard face still shows keys. A runtime over a base without the A's picture
   (hos_prompts_n64_a: made before it, or with no notes' textures) shows all five as bound, in the texts, on the staff and
   in the hint's room alike */
static const int n64_rows[5] = {HOS_PAD_N64_A, HOS_PAD_RS_DOWN, HOS_PAD_RS_RIGHT, HOS_PAD_RS_LEFT, HOS_PAD_RS_UP};

/* the first pad input and first key of each Switch button, then the first movement keys, then the Ocarina note rows' first
   pad inputs (or n64_rows) and first keys: either slot presses the control (nn_hid.c), so the second's shows when the first
   is clear, or is a pad input the face has no icon for and the second's has one (first_pad). Chosen here once, for the
   texts, the staff, the letters beside Talk, their ring, the hint and the System Guide alike */
void hos_prompts_current_binds(int face, int *bind) {
    GameBinds binds = {0};
    game_binds_read(&binds);
    const int n64 = HOS_SETTING(ocarina_n64_prompts, 0) != 0 && hos_prompts_n64_a();
    for (int b = 0; b < HOS_SW_N; b++) {
        bind[b] = first_pad(&binds, b, face);
        bind[HOS_SW_N + b] = first_key(&binds, b);
    }
    for (int m = 0; m < 4; m++) bind[BUTTON_BINDS + m] = first_key(&binds, HOS_KEY_MOVE_UP + m);
    for (int r = 0; r < 5; r++) {
        const int row = HOS_KEY_OC_NOTE_L + r;
        bind[NOTE_ROW_PAD + r] = n64 ? n64_rows[r] : first_pad(&binds, row, face);
        bind[NOTE_ROW_KEY + r] = first_key(&binds, row);
    }
}
