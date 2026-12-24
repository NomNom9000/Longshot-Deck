/* (longshot) The button prompts of the controller in use: the game's button-icon font (Font2/Scalable/External.*.bfotf, every
   icon in a text: dialogue, the control hints, menus) made from prompts/External.bfotf in the game folder, which
   builder/crates/build-assets/src/prompts draws with every controller face's icons at build time, and served from the game folder's cache/prompts/
   (made again whenever the face or the controls change, so a cache: longshot-game's layout.rs), with each Switch button's icon pointed
   at the face's icon of the pad input bound to it (host/nn_hid.c's controls, the menu's Layout preset and Controls page). So the
   icons say which button to press on this pad, custom controls too.

   The face: longshot_options.ini's button_prompts (the menu's Button prompts row): 0 Auto, from the first controller's type and name
   (SDL; with none, and none through XInput, the keyboard's), else 1 Switch, 2 Xbox, 3 PlayStation 4, 4 PlayStation 5, 5 Steam
   Deck, 6 Keyboard. The keyboard face (builder/crates/build-assets/src/prompts/keys.rs) points each Switch button at the icon of the first key bound to it,
   the sticks at the keys that move (the Controls page's: stick_shows) and the mouse that turns the camera. Its Ocarina note
   textures follow the same key bindings, and the Talk ring keeps the Switch's places. The game reads the font once, at its
   start; a new face or new controls are written where it keeps it, and its texts drawn again (the live part, below).

   The font as built: an OpenType font behind an 8-byte header, XORed per little-endian word with the key the header's magic
   (0x18029a7f) gives. Its cmap has, for each face, one icon per pad input at U+F700 + 32 x HOS_PROMPT_* + HOS_PAD_* and the
   face's d-pad icons at U+F700 + 32 x HOS_PROMPT_* + 24.., and each Switch button's and d-pad icon's code point in a format 4
   segment of its own, by idDelta: pointing one at another icon is that segment's idDelta. The result goes out
   as a zstd frame of raw blocks (the file name says .zs; the game's decoder takes a frame made without its dictionary).

   The font is larger than the game's, and the game drops a file larger than its entry in the resource size table: the
   table the game opens is served as the RomFS's own table of that name with the font's entry raised (own_sizes, made at the
   start), and a mod's own table with that merged into it (sizes), so a mod that grows files keeps the icons. Never a table
   made at the build: the RomFS may hold another version's tables beside the game's (a base dump with an update over it),
   or be another dump than the one the build read, and the game served a table that is not its own drops files it needs at
   the start (#1109: a crash reading guest 0x1030, the game's system object never made). Without a table of the name the game
   opens, or without a font entry in it, the game's table is its own and the font the game's. The game files the prompts
   change (the textures, the layouts) are read from the RomFS as they stream and patched by the game side
   (game_prompts_patch: game/mods/prompts/src/base.rs); the build keeps only what is needed of them besides
   (prompts/Common.bntx.base, Common.blarc.base: the game's bytes under every run), and they are left the game's when those
   were made from another game version (game_base).

   What reaches the game's memory while it runs is the game side's (the live part, below): the textures and the layouts
   the Button prompts system mod writes (game/mods/prompts), the font and the texts the core's engine callbacks
   (game/crates/game-core/src/prompts.rs). This file keeps the files served, the face, the controls and the runs they choose. */
#include "hos.h"
#include "romfs.h"
#include "hos_paths.h"
#include "options_path.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include "../gpu/vk/vk_api.h"   /* (HOS_SW_*, HOS_PAD_*, HOS_BIND_PAD) */
#include "prompts_parts.h"   /* (the parts a check compiles on their own: prompts_face.c, _binds.c, _sizes.c, _cache.c) */
#include "restbl.h"   /* (the game's size table, its font entry raised: own_sizes) */
#include "../game/game.h"   /* (the game's hooks this file calls; the prompts' bases, patch and live writes: game_prompts_*) */
#include "game_settings.h"   /* the game's settings snapshot */

uint8_t *hos_zs_read_romfs(const char *rel, size_t *n, size_t limit);   /* zs.c */
uint8_t *hos_zs_decode(const uint8_t *z, size_t zn, size_t *n, size_t limit);
int hos_zs_romfs_stream(const char *rel, int (*fn)(void *arg, const uint8_t *piece, size_t n), void *arg);
int hos_zs_keep(const char *path, const uint8_t *data, size_t n);   /* zs.c: hos_zs_write, nothing written when the file holds that */
void hos_sdl_pads_start(void);   /* pad_sdl.c */
void hos_sdl_pad_wait(int64_t deadline_ns, char *out, size_t cap, int *type, int *sdl);
void hos_sdl_pad_first(char *out, size_t cap, int *type, int *sdl);

#define FONT_PATH "font2/scalable/external.nin_ounce_nvn2.bfotf.zs"   /* (as hos_mods_romfs's keys: lower case) */
#define TEXTURES_PATH "ui/layout2archive/common.product.100.nin_ounce_nvn2.bntx.zs"
#define LAYOUTS_PATH "ui/layout2archive/common.product.100.nin_ounce_nvn2.blarc.zs"
#define SIZES_PATH "system/resource/resourcesizetable."   /* (then the version, ".rsizetable.zs") */
/* the same in the RomFS's case (the size table's keys are case-sensitive; the files' names, on Linux) */
#define FONT_ROMFS "Font2/Scalable/External.Nin_Ounce_NVN2.bfotf.zs"
#define TEXTURES_ROMFS "UI/Layout2Archive/Common.Product.100.Nin_Ounce_NVN2.bntx.zs"
#define LAYOUTS_ROMFS "UI/Layout2Archive/Common.Product.100.Nin_Ounce_NVN2.blarc.zs"
#define MAGIC 0x18029a7fu
static const char *const *const faces = hos_prompt_faces;   /* (HOS_PROMPT_*: prompts_face.c) */

static int game_dir(char *out, size_t cap) {   /* the game folder, with its separator */
    char path[MAX_PATH];
    const DWORD len = hos_game_path_a(path, MAX_PATH);
    char *slash = len ? (strrchr(path, 92) ? strrchr(path, 92) : strrchr(path, 47)) : NULL;   /* (linux: '/') */
    if (!slash) return 0;
    slash[1] = 0;
    snprintf(out, cap, "%s", path);
    return 1;
}

/* the game folder's cache/prompts/, made, with its separator: what this player's face and controls make goes there. 0 when it
   cannot be made: then nothing is written (not into the current folder) and the game keeps its own icons */
static int asset_dir(char *out, size_t cap) {
    if (!game_dir(out, cap)) return 0;
    if (!hos_organized_build()) return 1;
    size_t n = strlen(out);
    if (n + sizeof "data/" > cap) return 0;
    memcpy(out+n, "data/", sizeof "data/");
    return 1;
}

static int made_dir(char *out, size_t cap) {
    char game[MAX_PATH];
    if (!game_dir(game, sizeof game)) return 0;
    if (snprintf(out, cap, "%scache", game) >= (int)cap) return 0;
    CreateDirectoryA(out, NULL);   /* (made at the start, longshot-game's layout.rs; again here if it was deleted since) */
    if (snprintf(out, cap, "%scache/prompts", game) >= (int)cap) return 0;
    CreateDirectoryA(out, NULL);
    const DWORD a = GetFileAttributesA(out);
    if (a == INVALID_FILE_ATTRIBUTES || !(a & FILE_ATTRIBUTE_DIRECTORY)) return 0;
    const size_t n = strlen(out);
    return n + 1 < cap && (out[n] = '/', out[n + 1] = 0, 1);
}

static int keyboard_built;   /* (the build made the keyboard face: prompts/keyboard/; choose_face) */
static int keyboard_textures;   /* (older builds only made the keyboard's font and layouts) */

/* Auto's face (prompts_face.c), with the keyboard's when the build made it */
static int auto_face(const char *name, int sdl, int type) { return hos_prompts_auto_face(name, sdl, type, keyboard_built); }

/* (game_host.h: the mods' pad state's device) the kind of controller the player plays with: Auto's face of the first
   controller, an XInput pad's the Xbox's, VR controllers laid out as a gamepad (the Steam Frame's) the Xbox's too, none
   the keyboard's (whether the build drew the keyboard's face or not, and whatever the Button prompts row shows) */
int hos_pad_device(void) {
    char name[256];
    int type = 0, sdl = 0;
    hos_sdl_pad_first(name, sizeof name, &type, &sdl);
    if (name[0]) return hos_prompts_face_of_pad(name, sdl, type);
    return hos_xinput_pads() || hos_headset_gamepad() ? HOS_PROMPT_XBOX : HOS_PROMPT_KEYBOARD;
}

static uint8_t *read_all(const char *path, const char *magic, long *n);
/* the build's font (prompts/External.bfotf), decrypted behind its 8-byte header (*key: the XOR key); NULL none */
static uint8_t *font_read(const char *dir, long *n, uint32_t *key) {
    char path[MAX_PATH];
    snprintf(path, sizeof path, "%sprompts/External.bfotf", dir);
    uint8_t *b = read_all(path, NULL, n);
    if (!b || *n < 16 || *n % 4) {
        free(b);
        return NULL;
    }
    *key = rd32le(b) ^ MAGIC;
    for (long i = 8; i < *n; i += 4) wr32le(b + i, rd32le(b + i) ^ *key);
    return b;
}
/* whether a textures.bin (t, tn bytes: texture_runs) has a picture for a pad input every build has not had (the N64's A); 0
   with no file (NULL): a build with the font alone may be one from before it, whose texts would show the control's default
   button, not what plays it */
static int bin_has(const uint8_t *t, long tn, int input) {
    if (!t) return 0;
    const uint32_t count = rd32le(t + 4);
    size_t at = 8;
    for (uint32_t e = 0; e < count && at + 8 <= (size_t)tn; e++) {
        if (t[at + 1] == input) return 1;
        const uint32_t nr = rd32le(t + at + 4);
        at += 8;
        for (uint32_t r = 0; r < nr && at + 8 <= (size_t)tn; r++) {
            const uint32_t len = rd32le(t + at + 4);
            if (len > (size_t)tn - at - 8) return 0;
            at += 8 + len;
        }
    }
    return 0;
}
/* whether a textures.bin (t, tn bytes) holds pre-#4358 TEX_N64_NOTE entries (flags & 2), which texture_runs skips */
static int bin_has_legacy_n64(const uint8_t *t, long tn) {
    if (!t || tn < 8) return 0;
    const uint32_t count = rd32le(t + 4);
    size_t at = 8;
    for (uint32_t e = 0; e < count && at + 8 <= (size_t)tn; e++) {
        const int flags = t[at + 2] | t[at + 3] << 8;
        if (flags & 2) return 1;
        const uint32_t nr = rd32le(t + at + 4);
        at += 8;
        for (uint32_t r = 0; r < nr && at + 8 <= (size_t)tn; r++) {
            const uint32_t len = rd32le(t + at + 4);
            if (len > (size_t)tn - at - 8) return 0;
            at += 8 + len;
        }
    }
    return 0;
}
static int n64_a_built;   /* (hos_prompts_n64_a, set by find_built) */
int hos_prompts_n64_a(void) { return n64_a_built; }
static int paddles_built;   /* (hos_prompts_paddles, set by find_built) */
int hos_prompts_paddles(void) { return paddles_built; }
/* (the N64's A by the Switch face's textures.bin, the smallest: every pad face has the same notes' pictures. The paddles by
   the font, which the texts are drawn with: a build whose textures were not made, the game's being none it knows, has their
   icons too) */
static void find_built(const char *dir) {
    char path[MAX_PATH];
    long n = 0;
    uint32_t key;
    snprintf(path, sizeof path, "%sprompts/%s/textures.bin", dir, faces[HOS_PROMPT_SWITCH]);
    uint8_t *t = read_all(path, "HPTX", &n);
    n64_a_built = bin_has(t, n, HOS_PAD_N64_A);
    free(t);
    uint8_t *font = font_read(dir, &n, &key);
    paddles_built = font && game_prompts_font_paddles(font + 8, (size_t)n - 8);
    free(font);
}

static int configured_face(void) {
    const int choice = HOS_SETTING_START(button_prompts, 0);
    return choice >= 1 && choice <= HOS_PROMPT_N ? choice - 1 : -1;
}

/* Either the icons or the action ring layout can need the first pad. Keep the first deadline across file
   requests. The poller accounts for any time spent waiting for the builder to answer. */
static volatile LONG64 auto_deadline_ns;
static int64_t start_auto(int chosen) {
    if (chosen >= 0 && (chosen == HOS_PROMPT_KEYBOARD || HOS_SETTING_START(layout_preset, 5) != 5)) return 0;
    hos_sdl_pads_start();
    const LONG64 deadline = hos_now_ns() + HOS_PAD_DISCOVERY_NS;
    const LONG64 old = InterlockedCompareExchange64(&auto_deadline_ns, deadline, 0);
    return old ? old : deadline;
}

/* HOS_PROMPT_* (faces[]) */
static int choose_face(const char *dir) {
    char path[MAX_PATH];
    snprintf(path, sizeof path, "%sprompts/keyboard", dir);
    keyboard_built = GetFileAttributesA(path) != INVALID_FILE_ATTRIBUTES;
    game_prompts_keyboard_built(keyboard_built);   /* (the texts' sticks: game_core::prompts) */
    snprintf(path, sizeof path, "%sprompts/keyboard/textures.bin", dir);
    keyboard_textures = GetFileAttributesA(path) != INVALID_FILE_ATTRIBUTES;
    find_built(dir);
    if (!n64_a_built)
        hos_log("prompts: this build has no N64 A for the staff (made before it, or without the notes' textures): N64 ocarina button prompts show the notes as bound");
    const int chosen = configured_face();
    const int64_t deadline = start_auto(chosen);
    if (!deadline) return chosen;
    char name[128] = "";
    int type = 0, sdl = 0;
    hos_sdl_pad_wait(deadline, name, sizeof name, &type, &sdl);
    if (chosen >= 0) return chosen;
    const int face = auto_face(name, sdl, type);
    if (type == HOS_PAD_TYPE_XBOX_BUTTONS)
        hos_log("prompts: auto: controller \"%s\" (sends an Xbox pad's buttons): %s", name, faces[face]);
    else
        hos_log("prompts: auto: controller \"%s\" (SDL%d type %d): %s", name[0] ? name : "(none)", sdl, type, faces[face]);
    return face;
}

static uint8_t *read_all(const char *path, const char *magic, long *n) {   /* (the whole file, if it starts with magic: NULL any) */
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    *n = ftell(f);
    fseek(f, 0, SEEK_SET);
    uint8_t *t = *n > 8 ? (uint8_t *)malloc((size_t)*n) : NULL;
    const int got = t && fread(t, 1, (size_t)*n, f) == (size_t)*n;
    fclose(f);
    if (!got || (magic && memcmp(t, magic, 4))) {
        free(t);
        return NULL;
    }
    return t;
}

/* the RomFS's size table (System/Resource/ResourceSizeTable.*.rsizetable.zs) whose path in lower case is key; with key NULL,
   prefer the supported update over the base table in a converted NX archive. Its RomFS path into out; 0 none */
typedef struct { const char *key; char name[HOS_ROMFS_PATH]; int supported; } TableHunt;
static void table_of(void *arg, const char *name, int is_dir, uint64_t size) {
    (void)size;
    TableHunt *h = (TableHunt *)arg;
    const size_t n = strlen(name);
    char low[HOS_ROMFS_PATH];
    if (is_dir || n < 32 || (size_t)snprintf(low, sizeof low, "system/resource/%s", name) >= sizeof low) return;
    for (char *p = low; *p; p++) *p = (char)hos_romfs_fold((unsigned char)*p);
    if (strncmp(low + 16, "resourcesizetable.", 18) || strcmp(low + strlen(low) - 14, ".rsizetable.zs")) return;
    const int supported = !strcmp(low + 16, "resourcesizetable.product.111.nin_ounce_nvn2.rsizetable.zs");
    if (h->key ? !strcmp(low, h->key) : !h->supported && (supported || !h->name[0] || strcmp(name, h->name) < 0)) {
        snprintf(h->name, sizeof h->name, "%s", name);
        h->supported = supported;
    }
}
static int game_table(const char *key, char *out, size_t cap) {
    TableHunt h = {key, "", 0};
    if (hos_romfs_list("System/Resource", table_of, &h) < 0 || !h.name[0]) return 0;
    snprintf(out, cap, "System/Resource/%s", h.name);
    return 1;
}

/* mods.c, own_sizes: the entry the prompts' font (prompts/External.bfotf, every face's) needs in a size table whose entry for
   the game's font is `entry`: its size with the allowance the game's entry gives the RomFS's font (decompressed) over its
   size (builder/crates/build-assets/src/prompts's font is the game's own redrawn, so it is read as the game reads its own). `entry` when that
   fits; 0 when the game folder has no prompts' font or the RomFS no font of its own (then no font is served) */
uint32_t hos_prompts_font_entry(uint32_t entry) {   /* (prompts_sizes.c: hos_prompts_font_need) */
    char dir[MAX_PATH];
    if (!asset_dir(dir, sizeof dir) || !hos_romfs_ready()) return 0;
    return hos_prompts_font_need(dir, entry);
}

/* the size table served in the place of the one the game opens (key: its path, lower case): the RomFS's own table of that
   name with the font's entry raised to fit ours (hos_prompts_font_entry), as raw zstd blocks in cache/prompts/rsizetable.zs
   (out). 1 with it; 0 when none is needed (our font fits the game's entry, or there is none of ours); -1 when none can be
   made: the RomFS has no table of that name (another game version than the one the RomFS is), it cannot be read, it has no
   entry for the font, or the file cannot be written. Then the game's table is its own and the font is left out (the game's own
   icons): the entry would drop it. Made once, for the first table asked (another name after it: -1) */
static int own_sizes(const char *key, char *out, size_t cap) {
    static volatile LONG state;   /* 0 not made, 1 being made, 2 made, 3 none needed, 4 none can be made */
    static char of[MAX_PATH], path[MAX_PATH];
    if (InterlockedCompareExchange(&state, 1, 0) == 0) {
        snprintf(of, sizeof of, "%s", key);
        char rel[MAX_PATH], made[MAX_PATH], font_key[MAX_PATH];
        const char *why = "the game's files have no table of that name";
        LONG r = 4;
        uint32_t entry = 0, need = 0;
        if (game_table(key, rel, sizeof rel)) {
            size_t n = 0;
            uint8_t *raw = hos_zs_read_romfs(rel, &n, 64u << 20);
            Restbl *t = raw ? restbl_parse(raw, n) : NULL;
            free(raw);
            restbl_key(FONT_ROMFS, font_key, sizeof font_key);
            if (!t) {
                why = "it is not a size table this can read";
            } else if (!restbl_get(t, font_key, &entry)) {
                why = "it has no entry for the font";
            } else if ((need = hos_prompts_font_entry(entry)) <= entry) {
                r = 3;
            } else {
                size_t wn = 0;
                uint8_t *w = restbl_raise(t, font_key, need) ? restbl_write(t, &wn) : NULL;
                const int have = made_dir(made, sizeof made);
                snprintf(path, sizeof path, "%srsizetable.zs", made);
                r = w && have && hos_zs_keep(path, w, wn) ? 2 : 4;
                why = "cache/prompts/rsizetable.zs could not be written";
                free(w);
            }
            restbl_free(t);
        }
        if (r == 2)
            hos_log("prompts: %s: the game's own table, the font's entry raised from %u to %u bytes", rel, entry, need);
        else if (r == 4)
            hos_log("prompts: %s: %s: the game's own size table and its own icons in texts", key, why);
        InterlockedExchange(&state, r);
    }
    while (state == 1) Sleep(1);
    if (strcmp(of, key)) {
        static volatile LONG told;
        if (InterlockedIncrement(&told) == 1)
            hos_log("prompts: %s opened after %s: the game's own, as it is", key, of);
        return -1;
    }
    if (state == 2) snprintf(out, cap, "%s", path);
    return state == 2 ? 1 : state == 3 ? 0 : -1;
}

/* the size table served for a mod's own (mod: its file; key: the table's path, lower case): the mod's with ours (own_sizes)
   merged in, as raw zstd blocks in cache/prompts/rsizetable.mod.zs (out). 1 with it; 0 when we need none (the faces' fonts fit
   the game's entry); -1 when the mod's cannot take ours, or there is no table of ours to merge: it is served as it is, and the
   game's own icons with it. Made once, for the first mod table asked */
static int sizes(const char *key, const char *mod, char *out, size_t cap) {
    static volatile LONG state;   /* 0 not made, 1 being made, 2 made, 3 none of ours, 4 failed */
    static char from[MAX_PATH], path[MAX_PATH];
    if (InterlockedCompareExchange(&state, 1, 0) == 0) {
        snprintf(from, sizeof from, "%s", mod);
        const int own = own_sizes(key, path, sizeof path);
        LONG r = own == 0 ? 3 : 4;
        if (own < 0) hos_log("prompts: %s: no size table of the prompts' to merge: the mod's resource size table as it is", mod);
        if (own > 0) {
            long on = 0, mn = 0;
            size_t bn = 0, an = 0, n = 0;
            int raised = 0;
            char file[MAX_PATH];   /* (mods.c's paths have '\', which fopen on Linux does not take) */
            snprintf(file, sizeof file, "%s", mod);
#ifndef _WIN32
            for (char *p = file; *p; p++) if (*p == '\\') *p = '/';
#endif
            uint8_t *ours = read_all(path, NULL, &on), *theirs = read_all(file, NULL, &mn);
            uint8_t *b = ours ? hos_zs_decode(ours, (size_t)on, &bn, 64u << 20) : NULL,
                    *a = theirs ? hos_zs_decode(theirs, (size_t)mn, &an, 64u << 20) : NULL;
            uint8_t *t = a && b ? hos_prompts_merge_restbl(a, an, b, bn, &n, &raised) : NULL;
            char made[MAX_PATH];
            const int have = made_dir(made, sizeof made);
            snprintf(path, sizeof path, "%srsizetable.mod.zs", made);
            r = t && have && hos_zs_keep(path, t, n) ? 2 : 4;
            if (r == 2)
                hos_log("prompts: %s: the button prompts' sizes merged into the mod's resource size table (%d entries raised or added)",
                        mod, raised);
            else
                hos_log("prompts: %s: %s: the mod's resource size table as it is", mod,
                        !b ? "cache/prompts/rsizetable.zs could not be read" : !theirs ? "could not be read"
                        : !a ? "not a zstd frame that gives its size" : !t ? "not a resource size table as the game's"
                        : "cache/prompts/rsizetable.mod.zs could not be written");
            free(t), free(a), free(b), free(theirs), free(ours);
        }
        InterlockedExchange(&state, r);
    }
    while (state == 1) Sleep(1);
    if (strcmp(from, mod)) return -1;   /* (a second table, of another name: as it is) */
    if (state == 2) snprintf(out, cap, "%s", path);
    return state == 2 ? 1 : state == 3 ? 0 : -1;
}

static int prompt_dir(char *dir, size_t cap) {
    char path[MAX_PATH];
    if (!asset_dir(dir, cap)) return 0;
    snprintf(path, sizeof path, "%sprompts", dir);
    return GetFileAttributesA(path) != INVALID_FILE_ATTRIBUTES;
}

static volatile LONG setup_state;   /* setup's: 0 not looked, 1 looking, 2 prompts, 3 none */

/* the game folder and the face, found once; 0 when the folder has no prompts/ (built before them: the game's own icons) */
static int setup(char *dir, size_t cap, int *face) {
    static char d[MAX_PATH];
    static int f;
    if (InterlockedCompareExchange(&setup_state, 1, 0) == 0) {
        const int ok = prompt_dir(d, sizeof d);
        if (ok) {
            f = choose_face(d);
            game_binds_auto_layout();   /* (the controller is known now, and no prompt file has been served yet) */
        }
        InterlockedExchange(&setup_state, ok ? 2 : 3);
    }
    while (setup_state == 1) Sleep(1);
    snprintf(dir, cap, "%s", d);
    *face = f;
    return setup_state == 2;
}

static uint64_t fnv(uint64_t h, const void *p, size_t n) {
    for (size_t i = 0; i < n; i++) h = (h ^ ((const uint8_t *)p)[i]) * 0x100000001b3ull;
    return h;
}

static void add_run(Run **runs, size_t *nruns, size_t *cap, uint32_t off, uint32_t len, const uint8_t *data) {
    if (*nruns == *cap) {   /* (no memory for more: the run is left out, said once) */
        const size_t more = *cap ? *cap * 2 : 64;
        Run *grown = (Run *)realloc(*runs, more * sizeof **runs);
        if (!grown) {
            static int said;
            if (!said++) hos_log("prompts: no memory for the textures' runs: some icons stay the game's");
            return;
        }
        *runs = grown, *cap = more;
    }
    (*runs)[*nruns] = (Run){off, len, (uint32_t)*nruns, data};
    (*nruns)++;
}

/* cache/prompts/Common.bntx.zs: the game's textures (the RomFS's, as they stream) with the blocks of
   prompts/<face>/textures.bin that this pad's controls choose (builder/crates/build-assets/src/prompts, build-assets: "HPTX", u32 count;
   each: u8 Switch button (0xff: always), u8 pad input, u16 flags (texture_runs), u32 runs; each run: u32 offset, u32 length, the bytes; a later
   entry over an earlier). Written again only when the face, the controls or the blocks changed (cache/prompts/Common.key) */
/* the runs of a face's textures.bin (t, tn bytes) that the controls (bind: each Switch button's pad input or key) choose, in the
   file's order; *nruns of them. An entry's flags (build-assets textures.rs TEX_*): 1 an ocarina note, chosen by the input
   that plays it (notes: note_binds); 2 a pre-#4358 N64 note (TEX_N64_NOTE): its four ALWAYS arrows (emitted in fixed order
   R/Down, A/Right, Y/Left, X/Up) are kept only when the matching note is bound to that right-stick direction and never trip
   the controls-page marker, while other legacy entries are ignored. The rest up to the first drawn always (the controller's
   picture) are the letters beside Talk, by letters (letter_binds); those after it the controls page's lines to the picture's
   buttons, by bind */
static Run *texture_runs(int keys, const uint8_t *t, long tn, const int *bind, const int *notes, const int *letters, size_t *nruns) {
    static const int legacy_arrow_sw[4] = {HOS_SW_R, HOS_SW_A, HOS_SW_Y, HOS_SW_X};
    static const int legacy_arrow_in[4] = {HOS_PAD_RS_DOWN, HOS_PAD_RS_RIGHT, HOS_PAD_RS_LEFT, HOS_PAD_RS_UP};
    const uint32_t count = rd32le(t + 4);
    size_t at = 8, cap_runs = 256;
    Run *runs = (Run *)malloc(cap_runs * sizeof *runs);
    *nruns = 0;
    int page = 0, n64_arrow = 0;
    for (uint32_t e = 0; e < count && at + 8 <= (size_t)tn; e++) {
        const int sw = t[at], input = t[at + 1], flags = t[at + 2] | t[at + 3] << 8;
        const uint32_t nr = rd32le(t + at + 4);
        const int legacy = (flags & 2) != 0;
        page |= !legacy && sw == 0xff;
        const int *by = flags & 1 ? notes : page ? bind : letters;
        int on = !legacy && (sw == 0xff || (sw < HOS_SW_N && by[sw] == input));
        if (legacy && sw == 0xff && n64_arrow < 4) {
            on = !keys && notes[legacy_arrow_sw[n64_arrow]] == legacy_arrow_in[n64_arrow];
            n64_arrow++;
        }
        at += 8;
        for (uint32_t r = 0; r < nr && at + 8 <= (size_t)tn; r++) {
            const uint32_t off = rd32le(t + at), len = rd32le(t + at + 4);
            if (len > (size_t)tn - at - 8) break;
            if (on) add_run(&runs, nruns, &cap_runs, off, len, t + at + 8);
            at += 8 + len;
        }
    }
    return runs;
}

/* Older builds use the game's original textures on the keyboard face, through the Switch's default controls. */
static int texture_face(int face) { return face == HOS_PROMPT_KEYBOARD && !keyboard_textures ? HOS_PROMPT_SWITCH : face; }
static const int *texture_bind(int face, const int *bind, int *own) {
    if (face != HOS_PROMPT_KEYBOARD) return bind;
    if (keyboard_textures) return bind + HOS_SW_N;
    for (int b = 0; b < HOS_SW_N; b++) own[b] = hos_prompt_switch_pad[b];
    return own;
}
/* (longshot) an Ocarina note row's input (row: 0..4, L R A Y X, their order in BINDS) in the column the face shows: its key
   on the keyboard face (keys), its pad input on a pad face, a way of the right stick among them; -1 when it has none there,
   and host/nn_hid.c oc_notes plays the note on its Switch button's input in that column */
static int note_row_input(int keys, const int *bind, int row) {
    const int in = bind[(keys ? NOTE_ROW_KEY : NOTE_ROW_PAD) + row];
    return (keys ? in != 0 : in >= 0) ? in : -1;
}
/* the pad input whose icon Switch button b shows while its own has none (bind: the buttons' pad inputs): its default in the
   layout the other face buttons are on (game/crates/binds: Layout preset Xbox / PC has A B X Y on the inputs 0 to 3, Swap Face
   A and B there). An input another of them is on is that one's, so the free one of the two; both free or both taken, the one
   of the layout more of them are on (X and Y both without one: A and B on the south and the east say Xbox / PC, though Swap
   Face has them there too); as many on each, or none on any, Layout preset Auto's for the controller shown: the Switch's with
   its prompts (the keyboard's as the Switch's), Xbox / PC with another's. The texts choose it so too (game-core prompts.rs
   default_pad) */
static int default_pad(int face, const int *bind, int b) {
    const int own = hos_prompt_switch_pad[b];
    if (b >= 4) return own;
    int pc = 0, sw = 0, on_pc = 0, on_own = 0;
    for (int s = 0; s < 4; s++) {
        if (s == b) continue;
        pc += bind[s] == s, sw += bind[s] == hos_prompt_switch_pad[s];
        on_pc |= bind[s] == b, on_own |= bind[s] == own;
    }
    if (on_pc != on_own) return on_pc ? own : b;
    const int as_pc = pc != sw ? pc > sw : face != HOS_PROMPT_SWITCH && face != HOS_PROMPT_KEYBOARD;
    return as_pc ? b : own;
}
/* which ocarina notes (kind 1; 0: letters beside Talk) have a picture on these inputs (by) with a face (texture_face's): one
   its textures.bin (t, tn bytes: texture_runs; NULL none) draws, or the game's own, a button on its default input with the
   Switch's (build-assets textures.rs writes none for it) */
static void drawn_on(int face, const uint8_t *t, long tn, int kind, const int *by, int drawn[HOS_SW_N]) {
    static const int legacy_arrow_sw[4] = {HOS_SW_R, HOS_SW_A, HOS_SW_Y, HOS_SW_X};
    static const int legacy_arrow_in[4] = {HOS_PAD_RS_DOWN, HOS_PAD_RS_RIGHT, HOS_PAD_RS_LEFT, HOS_PAD_RS_UP};
    for (int b = 0; b < HOS_SW_N; b++) drawn[b] = face == HOS_PROMPT_SWITCH && by[b] == hos_prompt_switch_pad[b];
    const uint32_t count = t ? rd32le(t + 4) : 0;
    size_t at = 8;
    int page = 0, n64_arrow = 0;
    for (uint32_t e = 0; e < count && at + 8 <= (size_t)tn; e++) {
        const int sw = t[at], input = t[at + 1], flags = t[at + 2] | t[at + 3] << 8;
        const uint32_t nr = rd32le(t + at + 4);
        const int legacy = (flags & 2) != 0;
        page |= !legacy && sw == 0xff;
        if (legacy && sw == 0xff && n64_arrow < 4) {
            if (kind == 1 && face != HOS_PROMPT_KEYBOARD && by[legacy_arrow_sw[n64_arrow]] == legacy_arrow_in[n64_arrow])
                drawn[legacy_arrow_sw[n64_arrow]] = 1;
            n64_arrow++;
        } else if (!legacy && (flags & 1) == kind && (kind || !page) && sw < HOS_SW_N && by[sw] == input) drawn[sw] = 1;
        at += 8;
        for (uint32_t r = 0; r < nr && at + 8 <= (size_t)tn; r++) {
            const uint32_t len = rd32le(t + at + 4);
            if (len > (size_t)tn - at - 8) return;
            at += 8 + len;
        }
    }
}

/* (longshot) the inputs the ocarina's notes are drawn on (texture_runs' notes): tb, texture_bind's, with each note's (Switch
   L R A Y X, the Ocarina note rows' order in BINDS) its row's input where it has one in the column the face shows, as
   host/nn_hid.c oc_notes plays it: the row's pad input on a pad face (a way of the right stick among them: a disc,
   build-assets textures.rs WAYS), its key on the keyboard face's own textures. A pad input the face's textures (t, tn bytes)
   have no picture for (the Guide button, a stick press on the Steam Deck, a paddle in a build from before their icons, none)
   shows the note's default button, as the texts do for such a paddle and none (game-core prompts.rs pad_code; for the others
   they have the game's own icon): the game's picture of the note would name a Switch button, another one on this pad */
static const int *note_binds(int face, const int *tb, const int *bind, const uint8_t *t, long tn, int notes[HOS_SW_N]) {
    static const int note_sw[5] = {HOS_SW_L, HOS_SW_R, HOS_SW_A, HOS_SW_Y, HOS_SW_X};
    memcpy(notes, tb, HOS_SW_N * sizeof *notes);
    const int keys = face == HOS_PROMPT_KEYBOARD;
    if (keys && !keyboard_textures) return notes;   /* (the Switch's textures on the Switch's default controls) */
    for (int i = 0; i < 5; i++) {
        const int row = note_row_input(keys, bind, i);
        if (row >= 0) notes[note_sw[i]] = row;
    }
    if (keys) return notes;
    int drawn[HOS_SW_N];
    drawn_on(face, t, tn, 1, notes, drawn);
    for (int b = 0; b < HOS_SW_N; b++)
        if (!drawn[b]) notes[b] = default_pad(face, tb, b);
    return notes;
}
/* the inputs the letters beside Talk (A B X Y) are drawn on (texture_runs' letters): tb, texture_bind's, and on a pad face the
   button's default for an input the face has no letter for, as note_binds: the game's own letter names the Switch's button */
static const int *letter_binds(int face, const int *tb, const uint8_t *t, long tn, int letters[HOS_SW_N]) {
    memcpy(letters, tb, HOS_SW_N * sizeof *letters);
    if (face == HOS_PROMPT_KEYBOARD) return letters;
    int drawn[HOS_SW_N];
    drawn_on(face, t, tn, 0, letters, drawn);
    for (int b = 0; b < HOS_SW_N; b++)
        if (!drawn[b]) letters[b] = default_pad(face, tb, b);
    return letters;
}
/* (the controls the textures follow: the buttons' and the note rows', not the movement keys) */
static int texture_binds_moved(const int *was, const int *bind) {
    return memcmp(was, bind, BUTTON_BINDS * sizeof *bind) ||
           memcmp(was + NOTE_ROW_PAD, bind + NOTE_ROW_PAD, (BINDS - NOTE_ROW_PAD) * sizeof *bind);
}

static void live_textures_start(const void *base, const Run *runs, size_t nruns);
static void part_served(int p, int face, const int *bind);
enum { PART_TEXTURES, PART_LAYOUTS, PART_FONT, PARTS };
/* (the font written live: from then on the game side rewrites the texts, the ocarina's note line among them (game-core
   prompts.rs note_box, note_code), so the line shows the Ocarina note rows' inputs and follows them without another write;
   the font served at the start leaves the texts as the game has them, each button as bound, unless an In play control is set
   then (game_in_play_moves_hints: the hints of what the buttons do show its input). Written once a row or one of those is set.
   1 written (for any face or controls); -1 its write failed, tried again at the next change of face or controls) */
static int font_live;
static int rows_set(const int *bind) {
    for (int i = 0; i < 5; i++)
        if (bind[NOTE_ROW_PAD + i] >= 0 || bind[NOTE_ROW_KEY + i]) return 1;
    return 0;
}
/* (the hint spaced for the rows' icons: only with a row set and once the texts show them, font_live, so a font never
   written live leaves the hint spaced for the buttons the texts still show) */
static int lay_rows_part;
static int hint_rows(const int *bind) { return font_live > 0 && rows_set(bind); }

/* what the build kept of a game file (prompts/<name>.base: game/mods/prompts/src/base.rs) into *b, read once: 1 when it is there and made
   from the RomFS's file (rel, its size unpacked the same; its bytes are checked as it streams); else the game's own file
   is served: the RomFS is another dump or game version than the one the build read */
static int game_base(const char *dir, const char *name, const char *rel, const void **b) {
    if (*b) return 1;
    char path[MAX_PATH];
    snprintf(path, sizeof path, "%sprompts/%s.base", dir, name);
    long n = 0;
    uint8_t *bytes = read_all(path, "HPBS", &n);
    if (!bytes) return 0;
    *b = game_prompts_base_parse(bytes, (size_t)n);
    free(bytes);
    if (!*b) {
        hos_log("prompts: %s is not a base this reads: the game's own %s", path, rel);
        return 0;
    }
    const uint64_t game = hos_zs_romfs_content_size(rel), size = game_prompts_base_size(*b);
    if (size == game) return 1;
    hos_log("prompts: prompts/%s.base (%llu bytes) is not made from this game's %s (%llu bytes): the game's own", name,
            (unsigned long long)size, rel, (unsigned long long)game);
    game_prompts_base_free(*b);
    *b = NULL;
    return 0;
}

static const void *tex_base, *lay_base;   /* (read once; the live part reads them while the game runs) */
static const void *startup_guide;        /* published after both Guide files were prepared, owned for the process */
static int startup_guide_face;

typedef struct {
    const void *page;
    int face;
    int bindings[BINDS];
    Run *texture_runs;
    size_t texture_count;
    uint8_t *texture_data;
} GuideStart;

static void exclude_guide(const void *guide, int layout, Run *runs, size_t *n) {
    if (!guide) return;
    size_t kept = 0;
    for (size_t i = 0; i < *n; ++i)
        if (!game_prompts_guide_intersects(guide, layout, runs[i].off, runs[i].len)) runs[kept++] = runs[i];
    *n = kept;
}

static int append_guide(const void *guide, int layout, Run **runs, size_t *n, uint64_t *hash) {
    if (!guide) return 1;
    const size_t more = game_prompts_guide_runs(guide, layout, NULL, 0, 0);
    if (!more || more > UINT32_MAX || *n > UINT32_MAX - more ||
        more > SIZE_MAX / sizeof(Run) || *n > SIZE_MAX / sizeof(Run) - more) return 0;
    Run *all = realloc(*runs, (*n + more) * sizeof *all);
    if (!all) return 0;
    *runs = all;
    if (game_prompts_guide_runs(guide, layout, all + *n, more, (uint32_t)*n) != more) return 0;
    for (size_t i = *n; i < *n + more; ++i) {
        *hash = fnv(*hash, &all[i].off, sizeof all[i].off);
        *hash = fnv(*hash, all[i].data, all[i].len);
    }
    *n += more;
    return 1;
}

static int build_textures_for(char *out, size_t cap, GuideStart *guide) {
    char dir[MAX_PATH], path[MAX_PATH];
    int face;
    if (!setup(dir, sizeof dir, &face)) return 0;
    snprintf(path, sizeof path, "%sprompts/%s/textures.bin", dir, faces[texture_face(face)]);
    long tn;
    uint8_t *t = read_all(path, "HPTX", &tn);
    if (!t) return 0;   /* (built without the textures: the game's) */
    if (!game_base(dir, "Common.bntx", TEXTURES_ROMFS, &tex_base)) {
        free(t);
        return 0;
    }
    int bind[BINDS], own[HOS_SW_N], notes[HOS_SW_N], letters[HOS_SW_N];
    if (guide) face = guide->face, memcpy(bind, guide->bindings, sizeof bind);
    else hos_prompts_current_binds(face, bind);
    uint64_t h = fnv(fnv(fnv(fnv(0xcbf29ce484222325ull, &face, sizeof face), bind, BUTTON_BINDS * sizeof *bind),
                         bind + NOTE_ROW_PAD, (BINDS - NOTE_ROW_PAD) * sizeof *bind),
                     t, (size_t)tn);
    size_t nruns;
    const int *tb = texture_bind(face, bind, own);
    note_binds(face, tb, bind, t, tn, notes);
    letter_binds(face, tb, t, tn, letters);
    /* (another key than a file's kept from before a note or a letter without a picture showed its default button) */
    h = fnv(fnv(h, notes, sizeof notes), letters, sizeof letters);
    /* (another key than a file's kept from #4358..#4415 when a pre-#4358 textures.bin baked its legacy N64 arrows in) */
    if (bin_has_legacy_n64(t, tn)) {
        const uint8_t skip_legacy_n64 = 1;
        h = fnv(h, &skip_legacy_n64, sizeof skip_legacy_n64);
    }
    Run *runs = texture_runs(face == HOS_PROMPT_KEYBOARD, t, tn, tb, notes, letters, &nruns);
    const void *page = guide ? guide->page : NULL;
    exclude_guide(page, 0, runs, &nruns);
    if (guide) {
        guide->texture_runs = nruns ? malloc(nruns * sizeof *runs) : NULL;
        if (nruns && !guide->texture_runs) {
            free(runs);
            free(t);
            return 0;
        }
        if (nruns) memcpy(guide->texture_runs, runs, nruns * sizeof *runs);
        guide->texture_count = nruns;
        guide->texture_data = t;
    }
    if (!append_guide(page, 0, &runs, &nruns, &h)) {
        free(runs);
        return 0;
    }
    if (!guide) live_textures_start(tex_base, runs, nruns);
    char keypath[MAX_PATH], made[MAX_PATH] = "";
    const int have = made_dir(made, sizeof made);
    const char *suffix = guide ? ".guide" : "";
    snprintf(out, cap, "%sCommon%s.bntx.zs", made, suffix);
    snprintf(keypath, sizeof keypath, "%sCommon%s.key", made, suffix);
    const int ok = have && hos_prompts_write_patched(TEXTURES_ROMFS, tex_base, out, keypath, h, runs, nruns);
    hos_log("prompts: %s textures, %zu runs for this pad's controls%s", faces[face], nruns,
            ok ? "" : ": could not be written");
    if (!guide && ok) part_served(PART_TEXTURES, face, bind);
    free(runs);
    if (!guide) free(t);
    return ok;
}

static int build_textures(char *out, size_t cap) { return build_textures_for(out, cap, NULL); }

/* ---- (longshot) the prompts changed while the game runs: a new face (the Button prompts row, or Auto's controller) or new
   controls (the Controls page, a layout preset) reach what the game has loaded, at once, by the rules the start follows
   (each icon the pad input bound to its button; a mod's file never touched: only the files served here are looked for).
   This file chooses what each part shows; the game side writes it where the game keeps it (game.h's game_prompts_*):
   - The textures (Common.bntx): their data lies in a memory pool the game makes over the file. The Button prompts system
     mod (game/mods/prompts) knows it by bytes no run writes, told of each pool by nvn_native.c's memory-pool HLE.
   - The layouts (Common.blarc): where the game keeps them, found here by their first bytes near the start of an address
     region (find_layouts); written by the mod only where the game's bytes are still the file's.
   - The font (External.bfotf, every face's icons): where FreeType reads it (found by the engine callback on font.glyphRender);
     only its cmap changes (for the texts set after), and the texts' button codes are rewritten to the face's own (the engine
     callbacks on text.boxLayout and text.boxDraw: game/crates/game-core/src/prompts.rs).
   A change puts the game's own bytes back where the runs written before fall, then writes the runs the new face and controls
   choose (as the start: texture_runs, layout_runs). Only within what was found: the rest waits for the next start. */
static int in_runs(uint64_t a, uint64_t n, const Run *runs, size_t nruns) {
    for (size_t r = 0; r < nruns; r++)
        if (a < (uint64_t)runs[r].off + runs[r].len && runs[r].off < a + n) return 1;
    return 0;
}

static struct {
    int known;                            /* the file served is a texture file known: its pool is looked for */
    uint32_t found;                       /* the mod's count of the pool found, as last seen (a pool made again: as served) */
    uint8_t *bins[HOS_PROMPT_N];          /* each face's textures.bin, read when first chosen (the runs point into it) */
    long nbins[HOS_PROMPT_N];
} tex;

/* what the game is to show now (the start's, then each change's): the face and the controls; and what each part it loaded
   shows (PART_*: the start's until written over, so a part found after a change catches up). The installed font
   publishes its own snapshot on a successful write. */
static int live_face_now = -1, live_bind_now[BINDS];
static int part_face[PARTS], part_bind[PARTS][BINDS];
static int served_face[PARTS], served_bind[PARTS][BINDS];   /* (each part's file as served: what the game loads again) */
static void live_start(int face, const int *bind) {   /* (the first file served: the start's) */
    if (__atomic_load_n(&live_face_now, __ATOMIC_RELAXED) >= 0) return;
    memcpy(live_bind_now, bind, sizeof live_bind_now);
    __atomic_store_n(&live_face_now, face, __ATOMIC_RELAXED);
}
static void part_served(int p, int face, const int *bind) {   /* (its file written for this face and these controls) */
    served_face[p] = part_face[p] = face;
    memcpy(served_bind[p], bind, sizeof served_bind[p]);
    memcpy(part_bind[p], bind, sizeof part_bind[p]);
    live_start(face, bind);
}

/* (build_textures) the file's texture data and the start's runs, to the mod: it looks for their pool from now on */
static void live_textures_start(const void *base, const Run *runs, size_t nruns) {
    const int known = game_prompts_textures_served(base, runs, nruns);
    __atomic_store_n(&tex.known, known, __ATOMIC_RELEASE);
}

/* the face's textures.bin, read once (before the writes: a finalize waits for the writes alone); 0 none */
static int texture_bin(const char *dir, int face) {
    face = texture_face(face);
    if (!tex.bins[face]) {
        char path[MAX_PATH];
        snprintf(path, sizeof path, "%sprompts/%s/textures.bin", dir, faces[face]);
        tex.bins[face] = read_all(path, "HPTX", &tex.nbins[face]);
    }
    return tex.bins[face] != NULL;
}

/* the pool's textures as this face and these controls choose them; 0 when they could not be */
static int live_textures(const char *dir, int face, const int *bind) {
    if (!texture_bin(dir, face)) return 0;
    size_t nruns, written = 0, put_back = 0, outside = 0;
    int own[HOS_SW_N], notes[HOS_SW_N], letters[HOS_SW_N];
    const int *tb = texture_bind(face, bind, own);
    const uint8_t *t = tex.bins[texture_face(face)];
    const long tn = tex.nbins[texture_face(face)];
    Run *runs = texture_runs(face == HOS_PROMPT_KEYBOARD, t, tn, tb, note_binds(face, tb, bind, t, tn, notes),
                             letter_binds(face, tb, t, tn, letters), &nruns);
    exclude_guide(__atomic_load_n(&startup_guide, __ATOMIC_ACQUIRE), 0, runs, &nruns);
    const int here = game_prompts_textures_write(runs, nruns, &written, &put_back, &outside);   /* (0: finalized since) */
    free(runs);
    if (here)
        hos_log("prompts: now %s textures: %zu runs written, %zu put back%s", faces[face], written, put_back,
                outside ? " (some outside the pool: at the next start)" : "");
    return here;
}

static const void *lay_src;    /* the layouts' base once served (game_base), for find_layouts */
typedef struct {
    Run *runs;
    size_t n;
    uint64_t h;   /* (what chose them: the file's key) */
    uint8_t *ring, *hint;
    float *xs;
    int place[4], spread, rows;   /* (rows: the hint spaced for the Ocarina note rows' icons, hint_rows) */
} Layout;
static int layout_runs(const char *dir, int face, const int *bind, Layout *o);
static void layout_free(Layout *o) {
    free(o->xs);
    free(o->hint);
    free(o->runs);
    free(o->ring);
}

static Layout lay_start;      /* the runs served (until find_layouts) */
static uint8_t lay_head[32];   /* the file's first bytes (no run writes them) */
static uint64_t lay_n;         /* its length, 0 not served (set last: find_layouts reads lay_start once it is) */
static uint8_t lay_tail[64];   /* its last bytes, when no run served writes them (unpacked) */
static size_t lay_tail_n;      /* how many: 0 when a run lies over them */

/* where the game keeps the layouts: the whole Common.blarc, unpacked near the start of an address region of its own (the
   game's resources each take one: the textures' pool and the font too), its offsets made pointers where they lie. Looked
   for by the file's first bytes at the pages of each region's first 1 MB, every 2 s from when the textures' pool is known
   (the game unpacks its resources then; without the textures, at once), 30 times at most, until a copy is unpacked whole
   (unpacked: the file's last bytes there) at two looks in a row (the game makes its offsets pointers once it has unpacked
   them: by the second look it has); then the runs served that are still there are the ones a change
   puts the game's bytes back over (put_runs, guarded: never over a pointer the game made) */
/* run r's bytes at q as write_patched left them: each one the run's, or a later run's (idx) over it */
static int run_as_served(const Run *runs, size_t n, size_t r, const uint8_t *q) {
    for (uint32_t k = 0; k < runs[r].len; k++) {
        if (q[k] == runs[r].data[k]) continue;
        const uint64_t at = (uint64_t)runs[r].off + k;
        int over = 0;
        for (size_t s = 0; s < n && !over; s++) over = runs[s].idx > runs[r].idx && at >= runs[s].off && at < (uint64_t)runs[s].off + runs[s].len;
        if (!over) return 0;
    }
    return 1;
}

/* run r served at copy a, as served */
static int run_here(uint64_t a, size_t r) {
    const Run *run = &lay_start.runs[r];
    const uint8_t *q = (const uint8_t *)hos_guest_range(a + run->off, run->len);
    return q && run_as_served(lay_start.runs, lay_start.n, r, q);
}

/* how many of the runs served are at copy a as served */
static size_t runs_as_served(uint64_t a) {
    size_t kept = 0;
    for (size_t r = 0; r < lay_start.n; r++) kept += run_here(a, r);
    return kept;
}

/* copy a unpacked whole: the file's last bytes there (lay_tail: no run served writes them), else, where a run lies over
   them or they tell nothing (one byte over and over), every run served there, and some were */
static int unpacked(uint64_t a, size_t kept, uint64_t n) {
    if (!lay_tail_n) return lay_start.n && kept == lay_start.n;
    const uint8_t *q = (const uint8_t *)hos_guest_range(a + n - lay_tail_n, lay_tail_n);
    return q && !memcmp(q, lay_tail, lay_tail_n);
}

static void find_layouts(void) {
    static int tries;
    static int64_t last;
    static uint64_t regions[4096][2];
    static uint64_t whole_at;   /* (the copy unpacked whole at the last look) */
    const int64_t now = hos_now_ns();
    const uint64_t nbytes = __atomic_load_n(&lay_n, __ATOMIC_ACQUIRE);
    uint32_t pool_found = 0;
    game_prompts_textures_found(&pool_found);
    if (tries >= 30 || !nbytes || (__atomic_load_n(&tex.known, __ATOMIC_ACQUIRE) && !pool_found) ||
        now - last < 2000000000) return;
    last = now, tries++;
    int n = hos_regions(regions, 4096);
    if (n > 4096) n = 4096;
    /* (the layouts are served before the textures, so this can look before the pool is known, while the game still unpacks
       the file: its header is there before the rest. The unpacked copy with the most runs served is taken once a second
       look finds it too; with none unpacked, looked at again in 2 s while tries remain, then the copy with the header with
       the most runs served. A whole copy with every run served ends the search) */
    uint64_t best = 0, best_whole = 0;
    size_t best_kept = 0, whole_kept = 0;
    for (int i = 0; i < n && !(best_whole && whole_kept == lay_start.n); i++) {
        const uint64_t lo = regions[i][0], hi = regions[i][1];
        for (uint64_t a = lo; a - lo < (1u << 20) && a < hi && hi - a >= nbytes && !(best_whole && whole_kept == lay_start.n); a += 4096) {
            const uint8_t *q = (const uint8_t *)hos_guest_range(a, sizeof lay_head);
            if (!q || memcmp(q, lay_head, sizeof lay_head) || !hos_guest_range(a, nbytes)) continue;
            const size_t kept = runs_as_served(a);
            if (!best || kept > best_kept) best = a, best_kept = kept;
            if (unpacked(a, kept, nbytes) && (!best_whole || kept > whole_kept)) best_whole = a, whole_kept = kept;
        }
    }
    const uint64_t previous_whole = whole_at;
    whole_at = best_whole;   /* (also forget the candidate when a scan found none) */
    if (tries < 30 && (!best_whole || best_whole != previous_whole)) return;
    if (best_whole) best = best_whole;
    size_t kept = 0;
    if (best) {
        uint32_t (*ranges)[2] = lay_start.n ? malloc(lay_start.n * sizeof *ranges) : NULL;
        if (lay_start.n && !ranges) {
            if (tries < 30) return;
            best = 0;
        } else {
            for (size_t r = 0; r < lay_start.n; r++) {
                if (run_here(best, r))
                    ranges[kept][0] = lay_start.runs[r].off, ranges[kept++][1] = lay_start.runs[r].len;
            }
            game_prompts_layouts_found(lay_src, best, nbytes, (const uint32_t (*)[2])ranges, kept);
        }
        free(ranges);
    }
    if (best) {
        hos_log("prompts: the layouts at %#llx: Talk ring positioning and ocarina hint spacing can change live", (unsigned long long)best);
    } else {
        hos_log("prompts: the layouts not found among the game's %d address regions: they change at the next start", n);
    }
    if (best && kept < lay_start.n)
        hos_log("prompts: %zu of the layouts' %zu runs served are no longer as served: left as the game has them", lay_start.n - kept,
                lay_start.n);
    layout_free(&lay_start);
    memset(&lay_start, 0, sizeof lay_start);
    __atomic_store_n(&lay_n, 0, __ATOMIC_RELEASE);   /* (searched once: not again after game_prompts_layouts_gone) */
}

static int live_layouts(const char *dir, int face, const int *bind) {
    const uint64_t at = game_prompts_layouts_at();
    const uint8_t *q = (const uint8_t *)hos_guest_range(at, sizeof lay_head);
    /* (the game let the memory go: nothing written there. Unlike the textures' pool (the mod's lock), nothing holds the
       region from here to the writes: the game frees its resources' regions on its own thread, with no hook here, so a region
       let go in that moment is not seen. A new run is still written only where the bytes are the file's (guarded); the last
       change's bytes put back are not checked so) */
    if (!q || memcmp(q, lay_head, sizeof lay_head)) {
        hos_log("prompts: the layouts at %#llx are no longer there: they change at the next start", (unsigned long long)at);
        game_prompts_layouts_gone();
        return 0;
    }
    Layout o;
    if (!layout_runs(dir, face, bind, &o)) return 0;
    exclude_guide(__atomic_load_n(&startup_guide, __ATOMIC_ACQUIRE), 1, o.runs, &o.n);
    size_t written = 0, put_back = 0, outside = 0;
    game_prompts_layouts_write(o.runs, o.n, &written, &put_back, &outside);
    hos_log("prompts: now the Talk ring's A B X Y at places %d %d %d %d, the ocarina hint %s: %zu runs written, %zu put back%s",
            o.place[0], o.place[1], o.place[2], o.place[3], o.spread ? "spread" : "as is", written, put_back,
            outside ? " (some outside: at the next start)" : "");
    layout_free(&o);
    return 1;
}

/* the font with the face's icons on these controls (prompts/External.bfotf, its cmap bound by the game side's
   game_prompts_font_bind), decrypted behind its header (key: the XOR key); bound: how many buttons. NULL none */
static uint8_t *font_bound(const char *dir, int face, const int *bind, long *n, uint32_t *key, int *bound) {
    uint8_t *b = font_read(dir, n, key);
    if (!b) {
        hos_log("prompts: no %sprompts/External.bfotf: the game's own icons", dir);
        return NULL;
    }
    *bound = game_prompts_font_bind(b + 8, (size_t)*n - 8, face, bind);
    return b;
}

/* the font where the game keeps it, for this face and these controls: the texts' icons follow from then on (the game side
   rewrites their codes, keeping the keys' codes it gave out on their keys) */
static int live_font(const char *dir, int face, const int *bind) {
    long n;
    uint32_t key;
    int bound;
    uint8_t *b = font_bound(dir, face, bind, &n, &key, &bound);
    const int r = b ? game_prompts_font_write(b + 8, (size_t)n - 8, face, bind) : -1;
    if (r > 0)
        hos_log("prompts: now the %s icons in texts, %d buttons on these controls", faces[face], bound);
    else if (r == 0)
        hos_log("prompts: the font is no longer where FreeType read it: the icons in texts at the next start");
    free(b);
    return r > 0;
}

volatile int hos_prompts_row = -1;   /* nn_hid.c's live input ("!prompts <row>"): over the menu's row, -1 none */

/* the face the Button prompts row chooses now: Auto, the first controller's (none: the Switch's, as at the start) */
static int live_face(void) {
    if (__atomic_load_n(&startup_guide, __ATOMIC_ACQUIRE)) return startup_guide_face;
    const int choice = hos_prompts_row >= 0 ? hos_prompts_row : HOS_SETTING(button_prompts, -1);
    if (choice >= 1 && choice <= HOS_PROMPT_N) return choice - 1;
    if (choice < 0) return __atomic_load_n(&live_face_now, __ATOMIC_RELAXED);   /* (no menu: the start's) */
    char name[128] = "";
    int type = 0, sdl = 0;
    hos_sdl_pad_first(name, sizeof name, &type, &sdl);
    return auto_face(name, sdl, type);
}

/* nn_hid.c, as the game reads its controller (every frame; looked at every 100 ms): the face or the controls changed, or a
   part found since that still shows what was before? */
static int live_parts(void);
void hos_prompts_live(void) {
    static volatile LONG busy;
    static int64_t last;
    uint32_t found_times = 0;
    const int pool = game_prompts_textures_found(&found_times);   /* (the Button prompts mod, told of the pools by nvn_native.c) */
    if (__atomic_load_n(&live_face_now, __ATOMIC_RELAXED) < 0 || InterlockedCompareExchange(&busy, 1, 0)) return;
    if (!pool && !__atomic_load_n(&lay_n, __ATOMIC_ACQUIRE) && !game_prompts_layouts_at() && !game_prompts_font_at()) {
        InterlockedExchange(&busy, 0);
        return;
    }
    const int64_t now = hos_now_ns();
    if (now - last >= 100000000) {
        last = now;
        find_layouts();
        const int face = live_face();
        int bind[BINDS];
        hos_prompts_current_binds(face, bind);
        if ((live_parts() & HOS_PROMPTS_LIVE_ALL) != HOS_PROMPTS_LIVE_ALL) {   /* (the menu asks for a restart then:
            nothing changes before, no part on another face than the rest) */
            InterlockedExchange(&busy, 0);
            return;
        }
        __atomic_store_n(&live_face_now, face, __ATOMIC_RELAXED);
        memcpy(live_bind_now, bind, sizeof live_bind_now);
        if (found_times != tex.found) {   /* (the pool made again since: it holds the file as served; a change since is
            written now) */
            tex.found = found_times;
            part_face[PART_TEXTURES] = served_face[PART_TEXTURES];
            memcpy(part_bind[PART_TEXTURES], served_bind[PART_TEXTURES], sizeof part_bind[PART_TEXTURES]);
        }
        const int found[PARTS] = {pool, game_prompts_layouts_at() != 0, game_prompts_font_at() != 0};
        char dir[MAX_PATH];
        int start, ready = -1;
        if (pool && (part_face[PART_TEXTURES] != face || texture_binds_moved(part_bind[PART_TEXTURES], bind)) &&
            (ready = setup(dir, sizeof dir, &start)))
            texture_bin(dir, face);   /* (read before the mod's writes take its lock) */
        /* (the font before the layouts: the hint spaced for the note rows' icons in the pass the texts take them, hint_rows) */
        static const int order[PARTS] = {PART_TEXTURES, PART_FONT, PART_LAYOUTS};
        const int font_due = !font_live && (rows_set(bind) || game_in_play_moves_hints());   /* (the texts to show the rows,
            the In play controls' too: the font written live once) */
        for (int o = 0; o < PARTS; o++) {
            const int p = order[o];
            const int here = found[p];   /* (the textures' pool finalized since: the mod writes nothing, live_textures 0) */
            /* (the font follows every control the prompts do; the textures and the layouts the buttons' and the note rows'
               (the notes' pictures, the hint's spacing, hint_shift), not the movement keys) */
            const int moved = p == PART_FONT ? memcmp(part_bind[p], bind, BINDS * sizeof *bind) != 0
                                             : texture_binds_moved(part_bind[p], bind);
            if (here && (part_face[p] != face || moved || (p == PART_LAYOUTS && lay_rows_part != hint_rows(bind)) ||
                         (p == PART_FONT && font_due))) {
                if (ready < 0) ready = setup(dir, sizeof dir, &start);
                if (p == PART_FONT && !font_live) font_live = -1;   /* (written below, or failed: as part_face) */
                if (ready && p == PART_TEXTURES) live_textures(dir, face, bind);
                if (ready && p == PART_LAYOUTS) live_layouts(dir, face, bind);
                if (p == PART_LAYOUTS) lay_rows_part = hint_rows(bind);
                if (ready && p == PART_FONT && live_font(dir, face, bind)) font_live = 1;
                part_face[p] = face;   /* (also when it failed: not tried again until the next change) */
                memcpy(part_bind[p], bind, sizeof part_bind[p]);
            }
        }
    }
    InterlockedExchange(&busy, 0);
}

/* hos_prompts_romfs: the font, the textures, the layouts: 0 not built, 1 being built, 2 built, 3 none (a build without
   them, a mod's own file, a mod's size table that cannot take ours: the same whatever the face) */
static volatile LONG romfs_state[3];

/* what the Insert menu's Button prompts row can change at once (vk_api.h HOS_PROMPTS_LIVE_*): the parts the game has loaded
   from files served here, found, and the ones none was served for (a restart changes them no more); 0 with none found */
static int live_parts(void) {
    const int found = (game_prompts_textures_found(NULL) ? HOS_PROMPTS_LIVE_TEXTURES : 0) |
                      (game_prompts_layouts_at() ? HOS_PROMPTS_LIVE_LAYOUTS : 0) | (game_prompts_font_at() ? HOS_PROMPTS_LIVE_TEXTS : 0);
    if (!found) return 0;
    return found | (romfs_state[1] == 3 ? HOS_PROMPTS_LIVE_TEXTURES : 0) | (romfs_state[2] == 3 ? HOS_PROMPTS_LIVE_LAYOUTS : 0) |
           (romfs_state[0] == 3 ? HOS_PROMPTS_LIVE_TEXTS : 0);
}

int hos_prompts_live_parts(void) {
    /* Changing the face also changes the startup Guide's picture and line anchors. */
    return __atomic_load_n(&startup_guide, __ATOMIC_ACQUIRE) ? 0 : live_parts();
}

/* the face the game shows (faces[]), -1 none: the Insert menu names the pad inputs as that controller does. -1 too
   until the game has asked for a prompt file: the menu asks from the present thread, and choose_face can wait for SDL */
int hos_prompts_face(void) {
    char dir[MAX_PATH];
    int face;
    const int live_face = __atomic_load_n(&live_face_now, __ATOMIC_RELAXED);
    if (live_face >= 0) return live_face;
    return setup_state >= 2 && setup(dir, sizeof dir, &face) ? face : -1;
}

/* the Talk ring's place for each of A B X Y (0 east, 1 south, 2 north, 3 west: builder/crates/build-assets/src/prompts RING_PLACES): where its pad
   input is among the face buttons, else its default's (default_pad) when free, else the first one free */
static void ring_places(int face, const int *bind, int place[4]) {
    static const int of_pad[4] = {1, 0, 3, 2};   /* (HOS_PAD_SOUTH, EAST, WEST, NORTH) */
    int taken[4] = {0};
    for (int s = 0; s < 4; s++) {
        const int p = bind[s] >= 0 && bind[s] < 4 ? of_pad[bind[s]] : -1;
        place[s] = p >= 0 && !taken[p] ? p : -1;
        if (place[s] >= 0) taken[place[s]] = 1;
    }
    for (int s = 0; s < 4; s++) {
        if (place[s] >= 0) continue;
        int p = of_pad[default_pad(face, bind, s)];
        if (taken[p])
            for (p = 0; taken[p]; p++) {}
        place[s] = p;
        taken[p] = 1;
    }
}

/* A usable tail is present in the streamed base, unmodified by the served runs and not just padding. */
static size_t read_layout_tail(const void *base, const Run *runs, size_t n, uint8_t *tail) {
    const uint64_t size = game_prompts_base_size(base);
    if (size < sizeof lay_head + sizeof lay_tail) return 0;
    const uint64_t off = size - sizeof lay_tail;
    if (in_runs(off, sizeof lay_tail, runs, n) || !game_prompts_base_at(base, off, tail, sizeof lay_tail)) return 0;
    for (size_t i = 1; i < sizeof lay_tail; i++)
        if (tail[i] != tail[0]) return sizeof lay_tail;
    return 0;
}

/* cache/prompts/Common.blarc.zs: the game's layouts (prompts/Common.blarc) with
   - the Talk ring's A B X Y where their pad inputs are (prompts/ring.bin, builder/crates/build-assets/src/prompts: "HPRG", u32 count; each: u8
     group, u8 Switch button placed, u8 place, u8, u32 runs, the runs); in the same file, the staff's notes' parts drawn
     from their own note's picture: the blank notes whatever the controls (placed 0xff; the game draws L's from R's,
     mirrored), a note's shadows, flash and ripple (placed 0xfe, group its Switch button) while it is on an input of
     another shape than the game's (note_shape_kept) and the face has a picture for it there (drawn_on);
   - the ocarina hint's icons moved apart for the wide ones bound (prompts/<face>/hint.bin, builder/crates/build-assets/src/prompts HINTS: "HPHN",
     u32 count of pad inputs, each one's icon's extra width (f32), u32 panes; each: u32 offset, u8 slot, 3 bytes, f32 x): each
     icon the one before's extra further on, the last one where it is;
   the ring and the hint the game's own when the controls have both as the game does (served all the same: a change while it
   runs is written where the game keeps it, find_layouts) */
static int build_layouts_for(char *out, size_t cap, const GuideStart *guide) {
    char dir[MAX_PATH];
    int face;
    if (!setup(dir, sizeof dir, &face)) return 0;
    int bind[BINDS];
    if (guide) face = guide->face, memcpy(bind, guide->bindings, sizeof bind);
    else hos_prompts_current_binds(face, bind);
    Layout o;
    if (!layout_runs(dir, face, bind, &o)) return 0;
    if (!game_base(dir, "Common.blarc", LAYOUTS_ROMFS, &lay_base)) {
        layout_free(&o);
        return 0;
    }
    char keypath[MAX_PATH], made[MAX_PATH] = "";
    const int have = made_dir(made, sizeof made);
    const char *suffix = guide ? ".guide" : "";
    snprintf(out, cap, "%sCommon%s.blarc.zs", made, suffix);
    snprintf(keypath, sizeof keypath, "%sCommon%s.blarc.key", made, suffix);
    const void *page = guide ? guide->page : NULL;
    exclude_guide(page, 1, o.runs, &o.n);
    size_t write_n = o.n;
    Run *write_runs = o.runs;
    if (guide) {
        write_runs = o.n ? malloc(o.n * sizeof *write_runs) : NULL;
        if (o.n && !write_runs) {
            layout_free(&o);
            return 0;
        }
        if (o.n) memcpy(write_runs, o.runs, o.n * sizeof *write_runs);
        if (!append_guide(page, 1, &write_runs, &write_n, &o.h)) {
            free(write_runs);
            layout_free(&o);
            return 0;
        }
    }
    const int headed = game_prompts_base_at(lay_base, 0, lay_head, sizeof lay_head) &&
                       !in_runs(0, sizeof lay_head, write_runs, write_n);
    lay_tail_n = headed ? read_layout_tail(lay_base, write_runs, write_n, lay_tail) : 0;
    const int ok = have && hos_prompts_write_patched(LAYOUTS_ROMFS, lay_base, out, keypath, o.h, write_runs, write_n);
    if (guide) free(write_runs);
    hos_log("prompts: the Talk ring's A B X Y at places %d %d %d %d, the ocarina hint %s%s", o.place[0], o.place[1],
            o.place[2], o.place[3], o.spread ? "spread" : "as is", ok ? "" : ": could not be written");
    if (ok) part_served(PART_LAYOUTS, face, bind), lay_rows_part = o.rows;
    if (ok && headed) {   /* (for find_layouts: the file, and the runs served) */
        lay_src = lay_base;
        lay_start = o;
        __atomic_store_n(&lay_n, game_prompts_base_size(lay_base), __ATOMIC_RELEASE);
    } else {
        layout_free(&o);
    }
    return ok;
}

static int build_layouts(char *out, size_t cap) { return build_layouts_for(out, cap, NULL); }

/* The locale loads before the layouts and textures. Stage all three before exposing any one of them. */
static int startup_guide_files(const char *locale, char paths[3][MAX_PATH]) {
    char dir[MAX_PATH], path[MAX_PATH], made[MAX_PATH], lock[MAX_PATH];
    GuideStart guide = {0};
    if (!setup(dir, sizeof dir, &guide.face) || guide.face == HOS_PROMPT_KEYBOARD) return 0;
    if (!made_dir(made, sizeof made) || snprintf(lock, sizeof lock, "%sSystemGuide.lock", made) >= (int)sizeof lock) return 0;
    if (snprintf(path, sizeof path, "%sprompts/%s/guide.bin", dir, faces[guide.face]) >= (int)sizeof path) return 0;
    long geom_size, meta_size = 0;
    uint8_t *geom = read_all(path, "HPGF", &geom_size);
    if (!geom) return 0;
    /* (a path cut short reads no file: no meta, no guide) */
    uint8_t *meta = snprintf(path, sizeof path, "%sprompts/guides.bin", dir) < (int)sizeof path
                        ? read_all(path, "HPGD", &meta_size) : NULL;
    if (meta && game_base(dir, "Common.blarc", LAYOUTS_ROMFS, &lay_base) &&
        game_base(dir, "Common.bntx", TEXTURES_ROMFS, &tex_base)) {
        hos_prompts_current_binds(guide.face, guide.bindings);
        guide.page = game_prompts_guide_prepare(lay_base, tex_base, meta, (size_t)meta_size,
            geom, (size_t)geom_size, guide.bindings, lock);
    }
    free(meta);
    free(geom);
    if (!guide.page) return 0;
    const int room = snprintf(paths[0], MAX_PATH, "%sSystemGuide.sarc.zs", made) < MAX_PATH;
    const int ready = room && game_prompts_guide_texts(locale, paths[0], guide.face, guide.bindings) &&
                      build_textures_for(paths[1], MAX_PATH, &guide) && build_layouts_for(paths[2], MAX_PATH, &guide);
    if (ready) {
        startup_guide_face = guide.face;
        __atomic_store_n(&startup_guide, guide.page, __ATOMIC_RELEASE);
        live_textures_start(tex_base, guide.texture_runs, guide.texture_count);
        part_served(PART_TEXTURES, guide.face, guide.bindings);
        hos_log("prompts: System Guide prepared for %s at startup", faces[guide.face]);
    } else {
        game_prompts_guide_free(guide.page);
    }
    free(guide.texture_runs);
    free(guide.texture_data);
    return ready;
}

/* the ocarina hint's panes moved (shift: its five icons', then its text's) so that each icon has room for the one before
   (hint: a face's hint.bin, hn bytes: each pad input's (keyboard: key's) icon's extra width), for these controls: each
   note's icon the input on its Switch button, or with rows (the texts showing them, hint_rows) its Ocarina note row's in
   the column the face shows (a way of the right stick, the N64's A: a disc, as wide as the game's icons, past hint.bin's
   inputs), and for a pad input the texts have no icon for (none; one past hint.bin's, a paddle in a build from before their
   icons) the button's default, as they show (a keyboard's hint.bin has every key) */
static void hint_shift(const uint8_t *hint, long hn, int face, const int *bind, int rows, float shift[6]) {
    /* the hint's notes, in its order (Switch L R Y X A: the low D, F, B, the high D, A) */
    static const int notes[5] = {HOS_SW_L, HOS_SW_R, HOS_SW_Y, HOS_SW_X, HOS_SW_A};
    /* (each one's Ocarina note row, L R A Y X: a row's column plays the note in place of the button's, nn_hid.c oc_notes,
       and the texts show it, game-core prompts.rs note_code: its key on the keyboard, its pad input on a pad) */
    static const int row_of[5] = {0, 1, 3, 4, 2};
    const uint32_t npads = hn >= 8 ? rd32le(hint + 4) : 0;
    const size_t panes_at = 8 + 4 * (size_t)npads;
    const int keys = face == HOS_PROMPT_KEYBOARD;
    float extra[5];
    for (int i = 0; i < 5; i++) {
        int p = keys ? bind[HOS_SW_N + notes[i]] : bind[notes[i]];   /* (keyboard: by key) */
        const int row = rows ? note_row_input(keys, bind, row_of[i]) : -1;
        if (row >= 0) p = row;
        if (p < 0 || ((uint32_t)p >= npads && p < HOS_PAD_RS_UP)) p = default_pad(face, bind, notes[i]);
        extra[i] = 0;
        if (p >= 0 && (uint32_t)p < npads && panes_at <= (size_t)hn) memcpy(&extra[i], hint + 8 + 4 * p, 4);
    }
    shift[4] = 0;
    for (int i = 3; i >= 0; i--) shift[i] = shift[i + 1] - extra[i];   /* (an icon is drawn from its pane's left) */
    shift[5] = shift[0];   /* (the text with the first icon) */
}

/* whether an ocarina note on the staff (note: its Switch button) keeps the shape the game draws round it, on an input as a
   face (texture_face's) draws it: a round one for A B X Y (not a stick's press: the Switch's is no disc), for L and R their
   own shoulder buttons as the Switch's, whose outline no other face's has. No key does. A button that plays no note has
   nothing to keep (1: no change to the file) */
static int note_shape_kept(int note, int input, int face) {
    const int shoulder = note == HOS_SW_L ? HOS_PAD_LSHOULDER : note == HOS_SW_R ? HOS_PAD_RSHOULDER : -1;
    if (note > HOS_SW_Y && shoulder < 0) return 1;
    if (face == HOS_PROMPT_KEYBOARD) return 0;
    if (shoulder >= 0) return face == HOS_PROMPT_SWITCH && input == shoulder;
    return input <= HOS_PAD_NORTH || (input >= HOS_PAD_RS_UP && input <= HOS_PAD_RS_RIGHT);
}

/* the runs over the game's Common.blarc for this face and these controls (o: freed with layout_free); 0 without the file */
static int layout_runs(const char *dir, int face, const int *bind, Layout *o) {
    char path[MAX_PATH];
    memset(o, 0, sizeof *o);
    o->rows = hint_rows(bind);
    snprintf(path, sizeof path, "%sprompts/Common.blarc.base", dir);
    if (GetFileAttributesA(path) == INVALID_FILE_ATTRIBUTES) return 0;
    int pads[HOS_SW_N];   /* (the keyboard face: no pad input, the Switch's places) */
    for (int b = 0; b < HOS_SW_N; b++) pads[b] = face == HOS_PROMPT_KEYBOARD ? -1 : bind[b];
    ring_places(face, pads, o->place);
    const int ring_moved = !(o->place[0] == 0 && o->place[1] == 1 && o->place[2] == 2 && o->place[3] == 3);
    size_t cap_runs = 64;
    o->runs = (Run *)malloc(cap_runs * sizeof *o->runs);
    o->h = fnv(0xcbf29ce484222325ull, o->place, sizeof o->place);
    int own[HOS_SW_N], notes[HOS_SW_N], drawn[HOS_SW_N], kept[HOS_SW_N];
    /* (a note the face draws no picture for, as in a build without the notes' textures, the font alone: the staff has the
       game's own, so its shapes too) */
    snprintf(path, sizeof path, "%sprompts/%s/textures.bin", dir, faces[texture_face(face)]);
    long an = 0;
    uint8_t *art = read_all(path, "HPTX", &an);
    note_binds(face, texture_bind(face, bind, own), bind, art, an, notes);
    drawn_on(texture_face(face), art, an, 1, notes, drawn);
    free(art);
    for (int b = 0; b < HOS_SW_N; b++) kept[b] = !drawn[b] || note_shape_kept(b, notes[b], texture_face(face));
    o->h = fnv(o->h, kept, sizeof kept);
    long tn = 0, hn = 0;
    snprintf(path, sizeof path, "%sprompts/ring.bin", dir);
    uint8_t *t = o->ring = read_all(path, "HPRG", &tn);
    if (t) {
        const uint32_t count = rd32le(t + 4);
        size_t at = 8;
        for (uint32_t e = 0; e < count && at + 8 <= (size_t)tn; e++) {
            const int group = t[at], placed = t[at + 1], where = t[at + 2];
            const uint32_t nr = rd32le(t + at + 4);
            const int on = placed == 0xff || (placed == 0xfe && group < HOS_SW_N && !kept[group]) ||
                           (ring_moved && placed < 4 && o->place[placed] == where);
            at += 8;
            for (uint32_t r = 0; r < nr && at + 8 <= (size_t)tn; r++) {
                const uint32_t off = rd32le(t + at), len = rd32le(t + at + 4);
                if (len > (size_t)tn - at - 8) break;
                if (on) add_run(&o->runs, &o->n, &cap_runs, off, len, t + at + 8);
                at += 8 + len;
            }
        }
        o->h = fnv(o->h, t, (size_t)tn);
    }
    snprintf(path, sizeof path, "%sprompts/%s/hint.bin", dir, faces[face]);
    uint8_t *hint = o->hint = read_all(path, "HPHN", &hn);
    if (hint) {
        const uint32_t npads = rd32le(hint + 4);
        const size_t panes_at = 8 + 4 * (size_t)npads;
        float shift[6];
        hint_shift(hint, hn, face, bind, o->rows, shift);
        o->spread = shift[0] != 0;
        const uint32_t count = panes_at + 4 <= (size_t)hn ? rd32le(hint + panes_at) : 0;
        if (o->spread && count <= ((size_t)hn - panes_at - 4) / 12) {
            o->xs = (float *)malloc((count ? count : 1) * sizeof *o->xs);
            for (uint32_t k = 0; k < count; k++) {
                const uint8_t *e = hint + panes_at + 4 + 12 * k;
                memcpy(&o->xs[k], e + 8, 4);
                o->xs[k] += shift[e[4] < 6 ? e[4] : 5];
                add_run(&o->runs, &o->n, &cap_runs, rd32le(e), 4, (const uint8_t *)&o->xs[k]);
            }
            o->h = fnv(fnv(o->h, shift, sizeof shift), hint, (size_t)hn);
        } else {
            o->spread = 0;
        }
    }
    return 1;
}

/* the size table the game opened (hos_prompts_romfs: its path, lower case), "" none yet */
static char opened_table[MAX_PATH];

/* builds cache/prompts/External.bfotf.zs for this run; 1 when there is one */
static int build(char *out, size_t cap) {
    char dir[MAX_PATH], path[MAX_PATH];
    int face;
    if (!setup(dir, sizeof dir, &face)) return 0;
    /* The font only where the size table the game opens has room for it: the game's own with the font's entry raised
       (own_sizes), or a mod's with that merged in (sizes). The table the game opened; when the font is opened first, the
       RomFS's supported version. A table that cannot take ours cannot hold the font, which is larger than the game's */
    char table[MAX_PATH], mod[MAX_PATH];
    if (opened_table[0]) {
        snprintf(table, sizeof table, "%s", opened_table);
    } else if (game_table(NULL, table, sizeof table)) {
        for (char *p = table; *p; p++) *p = (char)hos_romfs_fold((unsigned char)*p);
    } else {
        hos_log("prompts: the game's files have no resource size table: the game's own icons in texts");
        return 0;
    }
    if (hos_mods_file(table, mod, sizeof mod) ? sizes(table, mod, path, sizeof path) < 0 : own_sizes(table, path, sizeof path) < 0) {
        hos_log("prompts: the resource size table cannot take the prompts' font: the game's own icons in texts");
        return 0;
    }
    long n;
    uint32_t key;
    int bound;
    int bind[BINDS];
    hos_prompts_current_binds(face, bind);
    uint8_t *b = font_bound(dir, face, bind, &n, &key, &bound);
    if (!b) return 0;
    /* (with an In play control set, the texts show its input from their first draw: written live, the font comes after the
       first hint with an icon, which the game may not lay out again) */
    const int follows = n >= 8 + 64 && game_in_play_moves_hints();
    if (follows) game_prompts_font_start(b + 8, (size_t)n - 8, face, bind);
    uint8_t head[64];   /* (decrypted: the font's tables' directory, which the game side knows the font by) */
    if (n >= 8 + 64) memcpy(head, b + 8, sizeof head);
    for (long i = 8; i < n; i += 4) wr32le(b + i, rd32le(b + i) ^ key);
    char made[MAX_PATH];
    const int have = made_dir(made, sizeof made);
    snprintf(out, cap, "%sExternal.bfotf.zs", made);
    const int ok = have && hos_zs_keep(out, b, (size_t)n);
    if (ok) {
        if (follows) font_live = 1;
        part_served(PART_FONT, face, bind);
        if (n >= 8 + 64) game_prompts_font_served((uint32_t)n, head);   /* (font.glyphRender looks for it from now on) */
    }
    free(b);
    hos_log("prompts: %s icons, %d buttons on these %s%s", faces[face], bound, face == HOS_PROMPT_KEYBOARD ? "keys" : "pad's controls",
            ok ? "" : ": could not be written");
    return ok;
}

static int prepare_prompt(int which, char path[MAX_PATH]) {
    static int (*const builders[3])(char *, size_t) = {build, build_textures, build_layouts};
    volatile LONG *const state = &romfs_state[which];
    if (InterlockedCompareExchange(state, 1, 0) == 0)
        InterlockedExchange(state, builders[which](path, MAX_PATH) ? 2 : 3);
    while (*state == 1) Sleep(1);
    return *state == 2;
}

static char prompt_paths[3][MAX_PATH];
static char guide_locale[MAX_PATH], guide_paths[3][MAX_PATH];
static volatile LONG guide_state;   /* 0 unchecked, 1 preparing, 2 ready, 3 use the standard files */

static int prompt_archive(const char *key) {
    if (!strcmp(key, FONT_PATH)) return 0;
    if (!strcmp(key, TEXTURES_PATH)) return 1;
    if (!strcmp(key, LAYOUTS_PATH)) return 2;
    return -1;
}

static int guide_locale_key(const char *key, size_t n) {
    return n > 13 && !strncmp(key, "mals/", 5) && !strchr(key + 5, '/') && !strcmp(key + n - 8, ".sarc.zs");
}

/* Accepted Guide resources stay paired until restart, even if a mod adds a replacement while it runs. */
int hos_prompts_startup_file(const char *key, char *out, size_t cap) {
    const int which = prompt_archive(key);
    if (which < 0 && !guide_locale_key(key, strlen(key))) return 0;
    LONG state = InterlockedCompareExchange(&guide_state, 0, 0);
    while (state == 1) {
        Sleep(1);
        state = InterlockedCompareExchange(&guide_state, 0, 0);
    }
    if (state != 2 || (which < 0 && strcmp(key, guide_locale))) return 0;
    const char *path = which == 0 ? prompt_paths[0] : guide_paths[which < 0 ? 0 : which];
    const size_t size = strlen(path) + 1;
    if (size > cap) return 0;
    memcpy(out, path, size);
    return 1;
}

/* mods.c: the file for a RomFS path the prompts replace (key: lower case, '/'), 1 with one. mod: a mod's file for it, or NULL.
   A mod's own wins, but for the size table: that gets our entries merged in (sizes) */
int hos_prompts_romfs(const char *key, const char *mod, char *out, size_t cap) {
    volatile LONG *const state = romfs_state;
    const size_t kn = strlen(key);
    if (!strncmp(key, SIZES_PATH, sizeof SIZES_PATH - 1) && kn > 14 && !strcmp(key + kn - 14, ".rsizetable.zs")) {
        /* Every face uses the same font size. Let the game load until a prompt actually needs the controller. */
        char dir[MAX_PATH];
        if (!prompt_dir(dir, sizeof dir)) return 0;
        (void)start_auto(configured_face());
        if (!opened_table[0]) snprintf(opened_table, sizeof opened_table, "%s", key);
        if (mod) return sizes(key, mod, out, cap) > 0;
        return own_sizes(key, out, cap) > 0;
    }
    const int which = prompt_archive(key);
    if (which == 0 && hos_prompts_startup_file(key, out, cap)) return 1;
    const int locale = guide_locale_key(key, kn);
    // An early font override also rules out the later Guide: the font might already be in the game.
    if (locale || which > 0 || (which == 0 && mod)) {
        if (InterlockedCompareExchange(&guide_state, 1, 0) == 0) {
            const char *overlay = getenv("HOS_FS_OVERLAY");
            const char *const files[] = {key, FONT_PATH, TEXTURES_PATH, LAYOUTS_PATH};
            int ready = 0;
            if (locale && !mod && kn < sizeof guide_locale && (!overlay || !*overlay) &&
                !hos_mods_replaces_any(files, sizeof files / sizeof files[0]) &&
                prepare_prompt(0, prompt_paths[0]) && startup_guide_files(key, guide_paths)) {
                memcpy(guide_locale, key, kn + 1);
                InterlockedExchange(&state[1], 2);
                InterlockedExchange(&state[2], 2);
                ready = 1;
            }
            InterlockedExchange(&guide_state, ready ? 2 : 3);
        }
        if (hos_prompts_startup_file(key, out, cap)) return 1;
    }
    if (which < 0) return 0;
    if (mod) {   /* (the mod's file: the same whatever the face, as one none was served for) */
        InterlockedCompareExchange(&state[which], 3, 0);
        return 0;
    }
    if (!prepare_prompt(which, prompt_paths[which])) return 0;
    snprintf(out, cap, "%s", prompt_paths[which]);
    return 1;
}
