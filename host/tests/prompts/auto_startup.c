/* The main thread opens the size table before the loader asks for the font. Advance a fake clock between opens. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "host/prompts_parts.h"

typedef long LONG;
typedef int64_t LONG64;
typedef uint32_t DWORD;
#define MAX_PATH 260
#define SIZES_PATH "system/resource/resourcesizetable."
#define FONT_PATH "font"
#define TEXTURES_PATH "textures"
#define LAYOUTS_PATH "layouts"
#define INVALID_FILE_ATTRIBUTES (-1)
#define GetFileAttributesA(path) ((void)(path), 0)
#define HOS_SETTING_START(field, fallback) setting_##field

static volatile LONG setup_state, romfs_state[3], guide_state;
static char opened_table[MAX_PATH], prompt_paths[3][MAX_PATH], guide_locale[MAX_PATH], guide_paths[3][MAX_PATH];
static const char *const faces[HOS_PROMPT_N] = {[HOS_PROMPT_SWITCH] = "switch", [HOS_PROMPT_PS5] = "ps5", [HOS_PROMPT_KEYBOARD] = "keyboard"};
static int keyboard_built, keyboard_textures, n64_a_built, face, tables;
static int setting_button_prompts, setting_layout_preset = 5, layout_ms;
static int now_ms, arrival_ms, spurious, started_ms;
static volatile LONG64 auto_deadline_ns;
static int greeting_ms;
static int64_t pad_ready_ns;
static char state_name[128];
static int state_sdl, state_type;
static void hos_sdl_pads_start(void) {
    if (started_ms < 0) {
        started_ms = now_ms;
        pad_ready_ns = greeting_ms ? -1 : 0;
    }
}
static int64_t hos_now_ns(void) { return now_ms * 1000000LL; }

static LONG InterlockedCompareExchange(volatile LONG *p, LONG value, LONG expected) {
    const LONG old = *p;
    if (old == expected) *p = value;
    return old;
}
static void InterlockedExchange(volatile LONG *p, LONG value) { *p = value; }
static LONG64 InterlockedCompareExchange64(volatile LONG64 *p, LONG64 value, LONG64 expected) {
    const LONG64 old = *p;
    if (old == expected) *p = value;
    return old;
}
static void Sleep(int ms) { (void)ms; assert(!"unexpected sleep"); }
static int asset_dir(char *out, size_t cap) { return snprintf(out, cap, "data/") > 0; }
void game_prompts_keyboard_built(int built) { assert(built); }
static void find_built(const char *dir) { (void)dir; n64_a_built = 1; }
void game_binds_auto_layout(void) { layout_ms = now_ms; }
void hos_log(const char *format, ...) { (void)format; }
static int auto_face(const char *name, int sdl, int type) {
    if (!name[0]) return HOS_PROMPT_KEYBOARD;
    assert(!strcmp(name, "DualSense") && sdl == 3 && type == 6);
    return HOS_PROMPT_PS5;
}
static void advance(int ms) {
    now_ms = ms;
    if (pad_ready_ns < 0 && now_ms >= started_ms + greeting_ms)
        pad_ready_ns = (started_ms + greeting_ms) * 1000000LL;
    if (now_ms >= arrival_ms) {
        snprintf(state_name, sizeof state_name, "DualSense");
        state_type = 6;
        state_sdl = 3;
    }
}
static int wait_for_pad(DWORD ms) {
    assert(ms && ms <= (pad_ready_ns < 0 ? 4500 : 1500));
    if (spurious) {
        spurious = 0;
        advance(now_ms + 1);
        return 1;
    }
    const int until = now_ms + (int)ms;
    if (pad_ready_ns < 0 && started_ms + greeting_ms <= until) {
        advance(started_ms + greeting_ms);
        return 1;
    }
    advance(arrival_ms < until ? arrival_ms : until);
    return state_name[0] != 0;
}
#define AcquireSRWLockShared(lock) ((void)0)
#define ReleaseSRWLockShared(lock) ((void)0)
#define SleepConditionVariableSRW(cv, lock, ms, flags) wait_for_pad(ms)
#include "cut/prompts_auto_wait.inc"

static int setup(char *dir, size_t cap, int *out);
static int prepare_prompt(int which, char *path) {
    char dir[MAX_PATH];
    assert(which == 0);
    snprintf(path, MAX_PATH, "font");
    return setup(dir, sizeof dir, &face);
}
static int own_sizes(const char *key, char *out, size_t cap) {
    (void)key;
    ++tables;
    snprintf(out, cap, "table");
    return 1;
}
static int prompt_archive(const char *key) { assert(!strcmp(key, FONT_PATH)); return 0; }
#define sizes(key, mod, out, cap) own_sizes(key, out, cap)
#define hos_prompts_startup_file(key, out, cap) 0
#define guide_locale_key(key, kn) 0
#define hos_mods_replaces_any(files, n) ((void)(files), 0)
#define startup_guide_files(key, paths) ((void)(paths), 0)
#include "cut/prompts_auto_startup.inc"

static void check(int table, int load_ms, int arrival, int expected_ms, int expected_face) {
    char path[MAX_PATH];
    setup_state = now_ms = tables = 0;
    auto_deadline_ns = pad_ready_ns = 0;
    state_name[0] = state_sdl = state_type = 0;
    spurious = 1;
    arrival_ms = arrival;
    advance(0);
    face = layout_ms = started_ms = -1;
    if (table) {
        assert(hos_prompts_romfs(SIZES_PATH "test.rsizetable.zs", NULL, path, sizeof path));
        assert(tables == 1 && !strcmp(path, "table"));
        assert(now_ms == 0 && "opening the size table waited for a controller");
        assert(layout_ms == -1 && "the size table chose the action ring layout");
    }
    advance(load_ms);
    assert(hos_prompts_romfs(FONT_PATH, NULL, path, sizeof path));
    assert(keyboard_textures && layout_ms == expected_ms);
    if (expected_ms > load_ms) assert(started_ms == (table ? 0 : load_ms));
    assert(now_ms == expected_ms && face == expected_face);
}

int main(void) {
    check(1, 300, 1000, 1000, HOS_PROMPT_PS5);
    check(1, 300, 1499, 1499, HOS_PROMPT_PS5);
    check(1, 300, 3000, 1500, HOS_PROMPT_KEYBOARD);
    check(1, 1700, 3000, 1700, HOS_PROMPT_KEYBOARD);
    check(1, 300, 0, 300, HOS_PROMPT_PS5);
    check(0, 300, 3000, 1800, HOS_PROMPT_KEYBOARD);
    greeting_ms = 1600;
    check(1, 300, 1601, 1601, HOS_PROMPT_PS5);   /* The first poll follows a slow greeting. */
    check(1, 300, 4000, 3100, HOS_PROMPT_KEYBOARD);
    greeting_ms = 600;
    check(1, 900, 1600, 1600, HOS_PROMPT_PS5);   /* The retry comes a second after the greeting failed. */
    greeting_ms = 0;
    setting_button_prompts = HOS_PROMPT_SWITCH + 1;
    check(1, 300, 1000, 1000, HOS_PROMPT_SWITCH);   /* Auto layout still needs the controller. */
    setting_layout_preset = 1;
    check(1, 300, 3000, 300, HOS_PROMPT_SWITCH);
    assert(started_ms == -1);
    setting_layout_preset = 5;
    setting_button_prompts = HOS_PROMPT_KEYBOARD + 1;
    check(1, 300, 3000, 300, HOS_PROMPT_KEYBOARD);
    assert(started_ms == -1);
    return 0;
}
