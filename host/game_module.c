/* The game module: the lifted game (its units, gen/'s table, imports, image constants and named locations, and the
   lift runtime builder/rt) as the runtime sees it, through the one table the module gives (rt/a64.h A64Module).

   The runtime (this executable: the host, the game's Rust, the built-in mods) never names the module's symbols. It
   reads the table once, first thing in main, and keeps what it needs:
   - linked into one executable (today's player build), ls_game_module is called directly;
   - with LONGSHOT_GAME_MODULE=<path> (the builder's play, a module apart from the runtime: game.so / game.dll), or
     with no game linked in, from game.so / game.dll beside the executable, the module is loaded and its
     ls_game_module looked up.
   A module of another table ABI or another lift ABI (a64_config.h's base, page count and context bias) is refused with
   a sentence.
   The host's names for the image's constants (hos_image_base, the region table ...) are this file's copies of the
   module's, set at the load, before anything reads them. */
#include "hos.h"
#include "game_host.h"
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>   /* (LoadLibrary: Linux's is host/posix's, dlopen) */

uint8_t *a64_dirty_at, *a64_gpu_pages_at;
uint64_t hos_image_base, hos_image_end, hos_program_id;
int hos_region_count;
const uint64_t *hos_region_addr, *hos_region_size;
const unsigned char *hos_region_perm;
uint64_t hos_main_base, hos_main_size, hos_main_code_end;
char hos_main_build_id[HOS_BUILD_ID_MAX];
static A64Module game;
/* (the shader preparation's driver links the host without the lifted game, its names stand-ins of 256 zero bytes:
   build-compile's stand_ins_c. a64_image is read through one of them there) */
_Static_assert(sizeof(A64Image) <= 256, "an A64Image fits the preparation driver's stand-ins");
static int loaded;

/* (the linked-in game's, when the executable holds one; a runtime built apart from the game has none) */
extern const A64Module *ls_game_module(uint32_t abi) __attribute__((weak));

const A64Image *hos_game_image(void) { return game.image; }
A64Fn hos_game_lookup(uint64_t addr) { return game.lookup(addr); }
void hos_game_icall(Ctx *c, uint64_t target) {
    const HosOwn kept = hos_own(c);
    game.icall(c, target);
    hos_own_back(c, &kept);
}
uint64_t hos_site_callee_get(void) { return game.site_callee_get(); }
void hos_site_callee_set(uint64_t callee) { game.site_callee_set(callee); }
const char *const *hos_locations_resolved(const uint64_t **at) { return game.locations(at); }
int hos_game_module_apart(void) { return loaded == 2; }
static char module_path[1024];
const char *hos_game_module_path(void) { return loaded == 2 ? module_path : NULL; }

/* Why table `m` cannot be used, or NULL (hos_game_module_check: host/tests/game/module.cpp runs it on fakes) */
const char *hos_game_module_check(const A64Module *m) {
    if (!m) return "it does not speak this runtime's module ABI (" HOS_STR(A64_MODULE_ABI) ")";
    if (m->abi != A64_MODULE_ABI || m->size < sizeof(A64Module)) return "its table is of another module ABI";
    if (m->host_base != A64_HOST_BASE || m->dirty_pages != A64_DIRTY_PAGES || m->ctx_bias != A64_CTX_BIAS)
        return "it was lifted with another lift ABI (builder/rt/a64_config.h)";
    if (!m->lookup || !m->icall || !m->dirty || !m->gpu_pages || !m->site_callee_get || !m->site_callee_set ||
        !m->image || !m->locations)
        return "its table is incomplete";
    return NULL;
}

static void take(const A64Module *m, int how) {
    game = *m;
    loaded = how;
    a64_dirty_at = m->dirty;
    a64_gpu_pages_at = m->gpu_pages;
    const A64Image *im = m->image;
    hos_image_base = im->image_base, hos_image_end = im->image_end, hos_program_id = im->program_id;
    /* (the pointers first: a reader never sees a count whose table is still null) */
    hos_region_addr = im->region_addr, hos_region_size = im->region_size, hos_region_perm = im->region_perm;
    hos_region_count = im->region_count;
    hos_main_base = im->main_base, hos_main_size = im->main_size, hos_main_code_end = im->main_code_end;
    snprintf(hos_main_build_id, sizeof hos_main_build_id, "%s", im->main_build_id ? im->main_build_id : "");
    /* HOS_MARK_BITMAP_ALL=1 sets every bit of the GPU page bitmap at the start: every store marks, as without the
       bitmap, plus the test's cost (the control of an A/B: host/mark_bitmap.c) */
    if (env_on("HOS_MARK_BITMAP_ALL")) memset(a64_gpu_pages_at, 0xff, A64_DIRTY_PAGES / 8);
}

/* The module's file opened: a UTF-8 path (widened on Windows, never the ANSI code page), else NULL and why in `why` */
static HMODULE open_module(const char *path, char *why, size_t n) {
    HMODULE lib;
#ifdef _WIN32
    /* (the module's import of this executable binds to it) */
    wchar_t wide[1024];
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, wide, (int)(sizeof wide / sizeof *wide))) {
        snprintf(why, n, "The game module's path %s is not a usable UTF-8 path.", path);
        return NULL;
    }
    lib = LoadLibraryExW(wide, NULL, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    if (!lib) snprintf(why, n, "The game module %s did not load (error %lu): build the game again.", path, GetLastError());
#else
    lib = LoadLibraryA(path);
    if (!lib) snprintf(why, n, "The game module %s did not load (%s): build the game again.", path, hos_load_error());
#endif
    return lib;
}

/* The module beside this executable (game.so / game.dll, GAME_MODULE_FILE), its UTF-8 path into `out`: 0 when the
   executable's own path is not known or too long */
#ifdef _WIN32
#define GAME_MODULE_FILE "game.dll"
#else
#define GAME_MODULE_FILE "game.so"
#endif
static int beside_exe(char *out, size_t cap) {
#ifdef _WIN32
    wchar_t w[1024];
    const DWORD n = GetModuleFileNameW(NULL, w, (DWORD)(sizeof w / sizeof *w));
    if (!n || n >= sizeof w / sizeof *w || !WideCharToMultiByte(CP_UTF8, 0, w, -1, out, (int)cap, NULL, NULL)) return 0;
#else
    const DWORD n = GetModuleFileNameA(NULL, out, (DWORD)cap);
    if (!n || n >= cap) return 0;
#endif
    char *slash = strrchr(out, '/');
    char *back = strrchr(out, '\\');
    if (back > slash) slash = back;
    if (!slash || (size_t)(slash + 1 - out) + sizeof GAME_MODULE_FILE > cap) return 0;
    memcpy(slash + 1, GAME_MODULE_FILE, sizeof GAME_MODULE_FILE);
    return 1;
}

/* The game module loaded and its table taken: 1, else 0 and why in `why` (a sentence for the player). Where the game
   is, first found:
   - LONGSHOT_GAME_MODULE=<path> (the builder's play, from its store);
   - linked into this executable (one executable: today's player build);
   - game.so / game.dll beside this executable (a development build's game folder with RX_GAME_MODULE, an export) */
int hos_game_module_load(char *why, size_t n) {
    if (loaded) return 1;
    const char *env = getenv("LONGSHOT_GAME_MODULE");
    const A64Module *m = NULL;
    char beside[1024];
    const char *path = env && *env ? env : NULL;
    if (!path && !ls_game_module) {
        if (!beside_exe(beside, sizeof beside)) {
            snprintf(why, n, "This Longshot has no game in it, and LONGSHOT_GAME_MODULE names no game module: start the "
                             "game with the builder's play.");
            return 0;
        }
        path = beside;
    }
    if (path) {
        HMODULE lib = open_module(path, why, n);
        if (!lib && path == beside)
            snprintf(why, n, "This Longshot has no game in it, LONGSHOT_GAME_MODULE names no game module and %s did not "
                             "load: start the game with the builder's play.", beside);
        if (!lib) return 0;
        typedef const A64Module *(*Entry)(uint32_t);
        const Entry entry = (Entry)(void *)GetProcAddress(lib, "ls_game_module");
        if (!entry) {
            snprintf(why, n, "%s is not a game module (it has no ls_game_module): build the game again.", path);
            return 0;
        }
        m = entry(A64_MODULE_ABI);
        const char *bad = hos_game_module_check(m);
        if (bad) {
            snprintf(why, n, "The game module %s does not fit this Longshot: %s. Build the game again.", path, bad);
            return 0;
        }
        take(m, 2);
        snprintf(module_path, sizeof module_path, "%s", path);
        return 1;
    }
    m = ls_game_module(A64_MODULE_ABI);
    const char *bad = hos_game_module_check(m);
    if (bad) {
        snprintf(why, n, "The game built into this Longshot does not fit it: %s.", bad);
        return 0;
    }
    take(m, 1);
    return 1;
}
