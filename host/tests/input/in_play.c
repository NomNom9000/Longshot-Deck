/* The In play controls' inputs (host/nn_hid.c act_step): an input the game side takes never presses its own Switch button,
   on the gamepad or the keyboard, and one it leaves does; with none bound the game side is not asked at all. What a press
   is while Link is in play is game-core's in_play.rs; that npad_states puts act_pressed in after the toggles is
   wiring.toml's rule. */
#include <stdint.h>
#include <string.h>
#include "c_check.h"
#include "cut/input_api_sw_bind.inc"
#include "cut/input_api_pad.inc"
;
#include "cut/input_api_keys.inc"
;
#include "host/tests/in_play_stub.h"
#define VK_RETURN 0x0D
#define VK_MENU 0x12
#include "host/kmap_down.h"
typedef long LONG;
static int pad_bind[HOS_KEY_N][2], key_bind[HOS_KEY_N][2];
static int sampled_pad(int i, int k) { return pad_bind[i][k]; }
static int sampled_key(int i, int k) { return key_bind[i][k]; }
static void binds_fresh(void) {}
static unsigned char held[256];
static int key(int vk) { return held[vk]; }
static int mouse_vk_slot(int vk) { (void)vk; return -1; }
static int mouse_counts[5], pause_space_reserved, used;
static void player_used(void) { used++; }
static LONG oc_consumed_keys[256];
static uint64_t oc_consumed_pads;
static unsigned char act_taken_keys[256];
static uint64_t act_pressed;
#include "cut/input_in_play.inc"
#define PAD(p) (1ULL << HOS_PAD_##p)
#define SW(b) (1ULL << HOS_SW_##b)
#define ROW(r) (1u << (HOS_KEY_ACT_##r - HOS_KEY_ACT_JUMP))

static uint64_t pads(uint64_t raw) {   /* the Switch buttons a read's pads press */
    act_pressed = 0, act_reads++;
    return bound_pad_buttons(raw & ~act_step(0, raw));
}
static uint64_t keys(void) {   /* and its keys */
    uint64_t buttons = 0;
    act_pressed = 0, act_reads++;
    act_step(1, 0);
    for (int i = 0; i < HOS_SW_N; i++)
        if (bound_down(i, 0)) buttons |= 1ULL << i;
    return buttons;
}

int main(void) {
    for (int i = 0; i < HOS_KEY_N; i++) pad_bind[i][0] = pad_bind[i][1] = -1;
    pad_bind[HOS_SW_A][0] = HOS_PAD_EAST, pad_bind[HOS_SW_B][0] = HOS_PAD_SOUTH;
    key_bind[HOS_SW_A][0] = 'E', key_bind[HOS_SW_B][0] = 'C';
    in_play_takes = ~0ull, in_play_presses = SW(X);

    /* none bound: every button as before, the game side never asked */
    held['E'] = 1;
    CHECK(pads(PAD(EAST) | PAD(SOUTH)) == (SW(A) | SW(B)) && act_pressed == 0);
    CHECK(keys() == SW(A) && act_pressed == 0);
    CHECK(in_play_asked == 0);

    /* the bottom button jumps and talks (one input, two controls), the key E jumps */
    pad_bind[HOS_KEY_ACT_JUMP][0] = pad_bind[HOS_KEY_ACT_TALK][0] = HOS_PAD_SOUTH;
    key_bind[HOS_KEY_ACT_JUMP][0] = 'E';
    CHECK(pads(PAD(EAST) | PAD(SOUTH)) == SW(A) && act_pressed == SW(X));   /* (the other button stays its own) */
    in_play_takes = ROW(TALK);
    CHECK(pads(PAD(SOUTH)) == 0 && act_pressed == SW(X));   /* (both controls given for the one input) */
    CHECK(pads(PAD(EAST)) == SW(A) && act_pressed == 0);

    held['C'] = 1, in_play_takes = ROW(JUMP), used = 0;
    CHECK(keys() == SW(B) && act_pressed == SW(X) && used == 1);
    CHECK(keys() == SW(B) && act_pressed == SW(X) && used == 1);   /* (held: the player's input as it went down only) */
    held['E'] = 0;
    CHECK(keys() == SW(B) && act_pressed == 0);   /* (let go: no longer taken) */
    held['E'] = 1;
    CHECK(keys() == SW(B) && used == 2);
    held['E'] = 0;

    /* out of play the game side takes nothing: each input is its own button again */
    in_play_takes = 0, held['E'] = 1;
    CHECK(pads(PAD(SOUTH)) == SW(B) && act_pressed == 0);
    CHECK(keys() == (SW(A) | SW(B)) && act_pressed == 0);

    /* the HUD shortcut's key and Ctrl+Space's Space press no In play control */
    in_play_takes = ~0ull;
    key_bind[HOS_KEY_TOGGLE_HUD][0] = 'E';
    CHECK(keys() == SW(B) && act_pressed == 0);
    key_bind[HOS_KEY_TOGGLE_HUD][0] = 0, key_bind[HOS_KEY_ACT_JUMP][0] = 0x20;
    held[0x20] = 1, pause_space_reserved = 1;
    CHECK(keys() == (SW(A) | SW(B)) && act_pressed == 0);
    pause_space_reserved = 0;
    CHECK(keys() == (SW(A) | SW(B)) && act_pressed == SW(X));

    /* a read that asked nothing (the window behind another one, the menu, none bound) ends the presses from before it */
    act_reads++, act_step(0, 0), act_step(1, 0);
    in_play_forgot = 0;
    act_reads++, act_step(0, 0), act_step(1, 0);
    CHECK(in_play_forgot == 0);
    act_reads++;
    act_reads++, act_step(0, 0), act_step(1, 0);
    CHECK(in_play_forgot == 2);   /* (the pads' and the keys') */
    act_reads++, act_step(0, 0), act_step(1, 0);
    CHECK(in_play_forgot == 2);
    return LS_DONE();
}
