/* A stand-in for the game's controls' bindings (game.h game_binds_generation, game_binds_read, game_binding, game_bind)
   for a host fixture: the defaults, and a slot set as a case needs it (a key taken from the other controls, but the
   ocarina's notes, the In play controls and the HUD shortcut; no mouse button on the first two). The rules themselves are the game's
   (game/crates/binds, its Rust tests). Included once, after vk_api.h. */
#pragma once
#include <stdint.h>
#include <string.h>

#ifndef LONGSHOT_GAME_GAME_H   /* (game.h declares it where a fixture includes it) */
typedef struct GameBinds {
    int8_t pad[HOS_KEY_N][2];
    uint8_t key[HOS_KEY_N][2];
    uint32_t sprint_resets;
    uint8_t sprint, sprint_toggle;
} GameBinds;
#endif

static GameBinds stub_binds;
static uint32_t stub_binds_generation;

static void stub_binds_defaults(void) {
    stub_binds.sprint_toggle = 1;   /* (the row off, its Toggle on: the defaults) */
    static const signed char pad[HOS_SW_N] = {1, 0, 3, 2, 7, 8, 9, 10, 15, 16, 6, 4, 13, 11, 14, 12};
    static const unsigned char key[HOS_KEY_N][2] = {
        {'E'}, {0x10}, {0x20}, {0x01}, {0x11}, {'C'}, {'Q'}, {'R'}, {'Z', 0x02}, {'X', 'F'},
        {0x09}, {'M'}, {'1'}, {'2'}, {'3'}, {'4'}, {'W'}, {'S'}, {'A'}, {'D'}, {0x26, 'I'}, {0x28, 'K'},
        {0x25, 'J'}, {0x27, 'L'}, {0}, {0}, {0}, {0}, {0}, {0x14}};
    for (int i = 0; i < HOS_KEY_N; i++) {
        stub_binds.pad[i][0] = i < HOS_SW_N ? pad[i] : -1;
        stub_binds.pad[i][1] = -1;
        memcpy(stub_binds.key[i], key[i], 2);
    }
    stub_binds_generation++;
}

uint32_t game_binds_generation(void) {
    if (!stub_binds_generation) stub_binds_defaults();
    return stub_binds_generation;
}

void game_binds_read(GameBinds *out) {
    (void)game_binds_generation();
    *out = stub_binds;
}

int game_binding(int set, int button, int slot) {
    (void)game_binds_generation();
    /* The stub has no menu overrides; an invalid pair falls back to the game bindings. */
    if (set == HOS_BIND_MENU_PAD) return 0;
    return set == HOS_BIND_PAD ? stub_binds.pad[button][slot] : stub_binds.key[button][slot];
}

void game_bind(int set, int button, int slot, int code) {
    (void)game_binds_generation();
    const int note = (button >= HOS_KEY_OC_NOTE_L && button <= HOS_KEY_OC_NOTE_X) || button >= HOS_KEY_ACT_JUMP;
    if (set == HOS_BIND_PAD) {
        stub_binds.pad[button][slot] = (int8_t)code;
    } else {
        if (note && (code == 1 || code == 2 || (code >= 4 && code <= 6))) return;
        for (int i = 0; i < HOS_KEY_N && code && !note && button != HOS_KEY_TOGGLE_HUD; i++)
            for (int k = 0; k < 2; k++)
                if (!(i >= HOS_KEY_OC_NOTE_L && i <= HOS_KEY_OC_NOTE_X) && i < HOS_KEY_ACT_JUMP && i != HOS_KEY_TOGGLE_HUD &&
                    stub_binds.key[i][k] == code)
                    stub_binds.key[i][k] = 0;
        stub_binds.key[button][slot] = (uint8_t)code;
    }
    stub_binds_generation++;
}
