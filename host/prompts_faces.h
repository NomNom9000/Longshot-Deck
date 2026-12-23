/* Generated from builder/crates/build-assets/src/prompts/faces.rs (all_faces, PADS, SW, DEFAULT, FACES' icons: c_header). Do not
   edit: change faces.rs and run PROMPTS_FACES_H=write cargo test -p build-assets prompts_faces_h. Included by
   host/prompts_face.c and prompts_binds.c after gpu/vk/vk_api.h: the build makes its files by these numbers, so vk_api.h numbering a
   face, a pad input or a Switch button otherwise stops the host's compile. */
#pragma once

/* each face's name (its folder under prompts/), in HOS_PROMPT_* order */
#define HOS_PROMPT_FACE_NAMES {"switch", "xbox", "ps4", "ps5", "steamdeck", "keyboard"}
/* the pad input whose icon an unbound Switch button shows (DEFAULT), in HOS_SW_* order */
#define HOS_PROMPT_SWITCH_PADS {HOS_PAD_EAST, HOS_PAD_SOUTH, HOS_PAD_NORTH, HOS_PAD_WEST, HOS_PAD_LSTICK, HOS_PAD_RSTICK, HOS_PAD_LSHOULDER, HOS_PAD_RSHOULDER, HOS_PAD_LTRIGGER, HOS_PAD_RTRIGGER, HOS_PAD_START, HOS_PAD_BACK, HOS_PAD_LEFT, HOS_PAD_UP, HOS_PAD_RIGHT, HOS_PAD_DOWN}
/* the pad inputs each face has an icon for (bit HOS_PAD_*; the paddles' on all), in HOS_PROMPT_* order; the keyboard's shows the
   Switch's for a button on no key */
#define HOS_PROMPT_FACE_ICONS {0x1fffff, 0x1fffdf, 0x1fffdf, 0x1fffdf, 0x1ffe5f, 0x1fffff}

_Static_assert(HOS_PROMPT_N == 6, "faces.rs: 6 faces");
_Static_assert(HOS_PROMPT_SWITCH == 0, "faces.rs all_faces: switch");
_Static_assert(HOS_PROMPT_XBOX == 1, "faces.rs all_faces: xbox");
_Static_assert(HOS_PROMPT_PS4 == 2, "faces.rs all_faces: ps4");
_Static_assert(HOS_PROMPT_PS5 == 3, "faces.rs all_faces: ps5");
_Static_assert(HOS_PROMPT_STEAMDECK == 4, "faces.rs all_faces: steamdeck");
_Static_assert(HOS_PROMPT_KEYBOARD == 5, "faces.rs all_faces: keyboard");
_Static_assert(HOS_PAD_ART_N == 21, "faces.rs: 21 pad inputs");
_Static_assert(HOS_PAD_SOUTH == 0, "faces.rs PADS: south");
_Static_assert(HOS_PAD_EAST == 1, "faces.rs PADS: east");
_Static_assert(HOS_PAD_WEST == 2, "faces.rs PADS: west");
_Static_assert(HOS_PAD_NORTH == 3, "faces.rs PADS: north");
_Static_assert(HOS_PAD_BACK == 4, "faces.rs PADS: back");
_Static_assert(HOS_PAD_GUIDE == 5, "faces.rs PADS: guide");
_Static_assert(HOS_PAD_START == 6, "faces.rs PADS: start");
_Static_assert(HOS_PAD_LSTICK == 7, "faces.rs PADS: lstick");
_Static_assert(HOS_PAD_RSTICK == 8, "faces.rs PADS: rstick");
_Static_assert(HOS_PAD_LSHOULDER == 9, "faces.rs PADS: lshoulder");
_Static_assert(HOS_PAD_RSHOULDER == 10, "faces.rs PADS: rshoulder");
_Static_assert(HOS_PAD_UP == 11, "faces.rs PADS: up");
_Static_assert(HOS_PAD_DOWN == 12, "faces.rs PADS: down");
_Static_assert(HOS_PAD_LEFT == 13, "faces.rs PADS: left");
_Static_assert(HOS_PAD_RIGHT == 14, "faces.rs PADS: right");
_Static_assert(HOS_PAD_LTRIGGER == 15, "faces.rs PADS: ltrigger");
_Static_assert(HOS_PAD_RTRIGGER == 16, "faces.rs PADS: rtrigger");
_Static_assert(HOS_PAD_RPADDLE1 == 17, "faces.rs PADS: rpaddle1");
_Static_assert(HOS_PAD_LPADDLE1 == 18, "faces.rs PADS: lpaddle1");
_Static_assert(HOS_PAD_RPADDLE2 == 19, "faces.rs PADS: rpaddle2");
_Static_assert(HOS_PAD_LPADDLE2 == 20, "faces.rs PADS: lpaddle2");
_Static_assert(HOS_SW_N == 16, "faces.rs: 16 Switch buttons");
_Static_assert(HOS_SW_A == 0, "faces.rs SW: a");
_Static_assert(HOS_SW_B == 1, "faces.rs SW: b");
_Static_assert(HOS_SW_X == 2, "faces.rs SW: x");
_Static_assert(HOS_SW_Y == 3, "faces.rs SW: y");
_Static_assert(HOS_SW_LS == 4, "faces.rs SW: ls");
_Static_assert(HOS_SW_RS == 5, "faces.rs SW: rs");
_Static_assert(HOS_SW_L == 6, "faces.rs SW: l");
_Static_assert(HOS_SW_R == 7, "faces.rs SW: r");
_Static_assert(HOS_SW_ZL == 8, "faces.rs SW: zl");
_Static_assert(HOS_SW_ZR == 9, "faces.rs SW: zr");
_Static_assert(HOS_SW_PLUS == 10, "faces.rs SW: plus");
_Static_assert(HOS_SW_MINUS == 11, "faces.rs SW: minus");
_Static_assert(HOS_SW_LEFT == 12, "faces.rs SW: left");
_Static_assert(HOS_SW_UP == 13, "faces.rs SW: up");
_Static_assert(HOS_SW_RIGHT == 14, "faces.rs SW: right");
_Static_assert(HOS_SW_DOWN == 15, "faces.rs SW: down");
