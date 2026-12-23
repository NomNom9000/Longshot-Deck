/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once
/* Which mod's code module an address is in (exefs/subsdk<n>, built into the game), for the line the game stops with
   (hos_thread.c, a64_on_trap). The build's list of them says where each one is: exefs_modules.txt in the game folder,
   tab-separated: mod, file, hash, "built", "left" or "mod-left", note, base, size (both hex, empty for one left out),
   builder/crates/game-files/src/modules.rs list_text. Read only as the game stops. */
#include "hos_paths.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

enum {
    HOS_MOD_MODULE_LINE = 4096, /* a longer line is passed over */
    HOS_MOD_MODULE_CAP = 832,   /* a mod's id (`local/` and a folder's name, 765 bytes at most, for one added by hand) with
                                   the words around it; a longer one names no mod */
};

/* A column that is all hex digits, and not past 16 of them */
static inline int hos_mod_module_hex(const char *s, uint64_t *v) {
    const size_t n = strspn(s, "0123456789abcdef");
    if (!n || n > 16 || s[n]) return 0;
    *v = 0;
    for (size_t i = 0; i < n; i++) *v = *v << 4 | (uint64_t)(s[i] <= '9' ? s[i] - '0' : s[i] - 'a' + 10);
    return 1;
}

/* `, in the code module subsdk9 of the mod "<name>"` for the built module of the list `f` that `at` is in; "" for an
   address in none of them. The crash window reads the mod's name back out of it (builder/crates/crash/src/facts.rs) */
static inline const char *hos_mod_module_find(FILE *f, uint64_t at, char *out, size_t cap) {
    char line[HOS_MOD_MODULE_LINE];
    out[0] = 0;
    while (fgets(line, sizeof line, f)) {
        if (!strchr(line, '\n') && !feof(f)) {
            int c;
            while ((c = fgetc(f)) != EOF && c != '\n') {}
            continue;
        }
        line[strcspn(line, "\r\n")] = 0;
        char *col[7];
        int n = 0;
        for (char *p = line; p && n < 7; n++) {
            col[n] = p;
            if ((p = strchr(p, '\t'))) *p++ = 0;
        }
        uint64_t base, size;
        if (n < 7 || strcmp(col[3], "built") || !hos_mod_module_hex(col[5], &base) || !hos_mod_module_hex(col[6], &size)) continue;
        if (at < base || at - base >= size) continue;
        const int k = snprintf(out, cap, ", in the code module %s of the mod \"%s\"", col[1], col[0]);
        if (k < 0 || (size_t)k >= cap) out[0] = 0;
        break;
    }
    return out;
}

/* hos_mod_module_find in the game folder's list */
static inline const char *hos_mod_module_at(uint64_t at, char *out, size_t cap) {
    FILE *f = NULL;
    out[0] = 0;
#ifdef _WIN32
    wchar_t path[HOS_PATH_CAP + 32];
    DWORD n = hos_game_path_w(path, HOS_PATH_CAP);
    if (!n || n >= HOS_PATH_CAP) return out;
    while (n && path[n - 1] != L'\\' && path[n - 1] != L'/') n--;
    wcscpy(path + n, L"exefs_modules.txt");
    f = _wfopen(path, L"rb");
#else
    char path[HOS_PATH_CAP + 32];
    DWORD n = hos_game_path_a(path, HOS_PATH_CAP);
    if (!n || n >= HOS_PATH_CAP) return out;
    while (n && path[n - 1] != '/') n--;
    strcpy(path + n, "exefs_modules.txt");
    f = fopen(path, "rb");
#endif
    if (!f) return out;
    hos_mod_module_find(f, at, out, cap);
    fclose(f);
    return out;
}
