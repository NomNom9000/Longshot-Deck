/* A stand-in for the In play controls' game side (game.h game_in_play_input) for a host fixture: Link never in play, so
   each input keeps its own control, unless a case sets in_play_takes. The rules themselves are the game's
   (game/crates/game-core/src/in_play.rs, its Rust tests). Included once, after vk_api.h's keys. */
#pragma once
#include <stdint.h>
#ifndef LONGSHOT_GAME_GAME_H   /* (game.h declares it where the fixture includes it) */
typedef struct GameInPlayInput { uint32_t id, rows, down; } GameInPlayInput;
#endif
static uint64_t in_play_takes;      /* (the controls taken, a bit each from HOS_KEY_ACT_JUMP) */
static uint64_t in_play_presses;    /* (the game's buttons a taken input presses) */
static int in_play_asked;           /* (the calls made) */
static int in_play_forgot;          /* (those that end every press: no input given) */
static unsigned act_reads;          /* (host/nn_hid.c's) */
static int in_play_rolls;           /* (a roll keeps the game from finding anything: recorded, or a replay's) */
int game_in_play_rolls(void) { return in_play_rolls; }
void game_in_play_play_rolls(int rolls) { in_play_rolls = rolls; }
uint64_t game_in_play_input(int keys, const GameInPlayInput *inputs, int count, uint32_t *taken) {
    (void)keys;
    in_play_asked++;
    in_play_forgot += !count;
    *taken = 0;
    for (int i = 0; i < count; i++)
        if (inputs[i].down && (inputs[i].rows & in_play_takes)) *taken |= 1u << i;
    return *taken ? in_play_presses : 0;
}
