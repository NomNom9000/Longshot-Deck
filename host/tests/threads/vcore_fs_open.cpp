// nn::fs OpenFile gives its virtual core up around the host's open (issue 1929) and tells the widescreen mod a movie opened.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef _WIN32
#include <strings.h>
#define _stricmp strcasecmp
#endif
typedef void *HANDLE;
typedef unsigned long DWORD;
#define INVALID_HANDLE_VALUE ((HANDLE)(intptr_t)-1)
#define INVALID_FILE_ATTRIBUTES ((DWORD)-1)
#define GENERIC_READ 0x80000000u
#define GENERIC_WRITE 0x40000000u
#define FILE_SHARE_READ 1
#define FILE_SHARE_WRITE 2
#define OPEN_EXISTING 3
#define FILE_ATTRIBUTE_NORMAL 0x80
typedef struct { uint64_t x[32]; } Ctx;
#define HLE(sym) void imp_##sym(Ctx *c)
#define ARG(n) (c->x[n])
#define RET(v) (c->x[0] = (uint64_t)(v))
#define GP(a) ((void *)(uintptr_t)(a))
#define G64(a) (*(uint64_t *)GP(a))
#define HOS_FS_PATH 1024
#define R_PATH_NOT_FOUND 0x202
#define R_OUT_OF_MEMORY 0xCA01
static int CloseHandle(HANDLE h) { (void)h; return 1; }
static int hos_trace;
static int fs_trace(void) { return 0; }
static void hos_log(const char *f, ...) { (void)f; }
static const char *gstr(uint64_t a) { return (const char *)(uintptr_t)a; }

/* the thread's virtual core, as hos_vcore_away / hos_vcore_back keep it (host/hos_thread.c) */
static int held, takes;
int hos_vcore_away(void) { if (!held) return 0; held = 0; return 1; }
void hos_vcore_back(void) { if (!held) held = 1, takes++; }

/* resolve_path builds the prompt file on the first open. */
typedef struct { int handles, writers; char work[HOS_FS_PATH]; } Save;
enum { MOUNT_PLAIN, MOUNT_STAGED, MOUNT_DIRECT, SLOT_PROGRESS = 1, SAVE_READ = 1, SAVE_UNKNOWN_LOAD = 5 };
typedef struct { Save *owner; uint64_t serial; int mode; } SaveMount;
static Save staged;
static int mount_current(SaveMount access) { (void)access; return 1; }
static int slot_directory(const char *p) { (void)p; return -1; }
static int slot_part(const char *p) { (void)p; return 0; }
static void save_slot_note(SaveMount access, int kind, const char *relative) { (void)access; (void)kind; (void)relative; }
static void slot_changed(Save *owner, const char *p) { (void)owner; (void)p; }
static int save_path_aliased(Save *owner, const char *p) { (void)owner; (void)p; return 0; }
static int save_file_aliased(HANDLE h) { (void)h; return 0; }
static int path_ok, path_writable, held_in_path, held_in_create, create_ok, blank;
static int lock_touches, locked, locked_in_path, locked_in_create, checked_locked, held_at_lock;
static int resolve_path(const char *g, char *out, size_t cap, int *writable, SaveMount *access, char *relative) {
    held_in_path = held, locked_in_path = locked;
    snprintf(out, cap, "%s", g);
    if (writable) *writable = path_writable;
    if (path_ok == 2) { access->owner = &staged; access->serial = 1; access->mode = MOUNT_STAGED; strcpy(relative, "option.sav"); }
    return path_ok;
}
int hos_ultrawide_redirect(const char *guest, char *out, size_t cap) { (void)guest, (void)out, (void)cap; return 0; }
static int pack_checks, held_in_pack, offer_pack, pack_exists, overlay_on;
int hos_fix_pack(const char *g, const char *p, char *out, size_t n) {
    (void)g; (void)p;
    snprintf(out, n, "cached.pack.zs");
    pack_checks++;
    held_in_pack = held;
    return offer_pack;
}
static HANDLE hos_fs_open_read(const char *p) {
    return pack_exists && !strcmp(p, "cached.pack.zs") ? (HANDLE)(intptr_t)0x5678 : INVALID_HANDLE_VALUE;
}
int hos_stand_in_damaged(const char *guest, char *path, size_t cap) { (void)guest, (void)path, (void)cap; return 0; }
/* the movies told to the widescreen mod (game.h): how many, and the last */
static int movies_told;
static char movie_told[256];
void hos_movie_opened(const char *guest) { movies_told++; snprintf(movie_told, sizeof movie_told, "%s", guest); }
static int fs_overlay_path(const char *guest, char *path, size_t cap) { (void)guest, (void)path, (void)cap; return overlay_on; }
static int hos_blank_cached_icon(const char *guest, const char *host) { (void)guest, (void)host; return blank; }
static DWORD GetFileAttributesA(const char *p) { (void)p; return INVALID_FILE_ATTRIBUTES; }
static HANDLE CreateFileA(const char *p, DWORD a, DWORD s, void *sa, DWORD d, DWORD f, HANDLE t) {
    (void)p, (void)a, (void)s, (void)sa, (void)d, (void)f, (void)t;
    held_in_create = held, locked_in_create = locked;
    return create_ok ? (HANDLE)(intptr_t)0x1234 : INVALID_HANDLE_VALUE;
}
typedef struct { int writers; } SaveNote;
static int save_relative(const char *p) { (void)p; return 1; }
static int save_path(char *o, const char *r, const char *p) { (void)o; (void)r; (void)p; checked_locked = locked; return 1; }
static SaveNote *save_note(Save *s, const char *p, char k) { (void)s; (void)p; (void)k; return NULL; }
typedef int SRWLOCK;
static SRWLOCK save_lock;
static void AcquireSRWLockExclusive(SRWLOCK *l) { (void)l; lock_touches++; locked++; held_at_lock = held; }
static void ReleaseSRWLockExclusive(SRWLOCK *l) { (void)l; lock_touches++; locked--; }
/* the RomFS in the .nup (host/romfs.h): a file there opens through hos_romfs_open, not CreateFileA */
typedef struct HosRomfsFile { int unused; } HosRomfsFile;
static HosRomfsFile rom_file;
static void *hos_romfs_index;   /* (set: the RomFS is the .nup's index) */
static const char *hos_romfs_dir;
static int rom_found, held_in_rom = -1, locked_in_rom = -1;
static HosRomfsFile *hos_romfs_open(const char *rel) {
    (void)rel;
    held_in_rom = held, locked_in_rom = locked;
    return rom_found ? &rom_file : NULL;
}
static void hos_romfs_file_close(HosRomfsFile *f) { (void)f; }
typedef struct { HANDLE h; HosRomfsFile *rom; int writable, aliased; char path[HOS_FS_PATH]; Save *save; char relative[HOS_FS_PATH]; void *kept; } Handle;
static void save_kept_retry(void) {}
static void *save_kept_open(Save *s, HANDLE h, const char *relative, const char *path, int aliased) { (void)s; (void)h; (void)relative; (void)path; (void)aliased; return NULL; }
static uint64_t new_handle(Handle *h) { free(h); return 7; }
/* (which files are a save slot's: host/tests/fs/save_commit.cpp's) */
static void slot_opened(Handle *h, SaveMount access, const char *path) { (void)h; (void)access; (void)path; }
static int writes_open;

#include "cut/vc_fs_open.inc"

static int bad;
static void check(int ok, const char *what) { if (!ok) { printf("FAIL: %s\n", what); bad = 1; } }
/* one OpenFile(handle, path, mode) by a thread that holds a core (or not) */
static uint64_t open_file(const char *path, int mode, int core) {
    static uint64_t handle;
    Ctx c;
    memset(&c, 0, sizeof c);
    c.x[0] = (uint64_t)(uintptr_t)&handle, c.x[1] = (uint64_t)(uintptr_t)path, c.x[2] = (uint64_t)mode;
    pack_checks = 0, held_in_pack = -1;
    held = core, takes = 0, held_in_path = held_in_create = held_in_rom = -1;
    lock_touches = locked = checked_locked = 0, locked_in_path = locked_in_create = locked_in_rom = -1;
    imp__ZN2nn2fs8OpenFileEPNS0_10FileHandleEPKci(&c);
    return c.x[0];
}
static void set_env(const char *name, const char *value) {
#ifdef _WIN32
    _putenv_s(name, value ? value : "");
#else
    if (value) setenv(name, value, 1); else unsetenv(name);
#endif
}
int main(void) {
    set_env("HOS_NO_MOVIES", NULL);
    set_env("HOS_FS_OVERLAY", NULL);
    path_ok = 1, path_writable = 0, create_ok = 1, blank = 0;
    uint64_t r = open_file("rom:/UI/LayoutArchive/Common.bntx.zs", 1, 1);
    check(r == 0, "a file of the game opens");
    check(pack_checks == 1 && held_in_pack == 0, "read-only file corrections run without holding a core");
    check(lock_touches == 0, "an open on a RomFS mount does not touch save_lock");
    check(held_in_path == 0, "host_path (where a prompt file is built at its first open) runs without the core");
    check(held_in_create == 0, "CreateFileA runs without the core");
    check(held == 1 && takes == 1, "the core is held again after OpenFile, taken once");

    path_ok = 0;
    r = open_file("nomount:/x", 1, 1);
    check(r == R_PATH_NOT_FOUND && held_in_path == 0 && held == 1, "an unknown mount: host_path without the core, the core back");
    path_ok = 1;

    r = open_file("rom:/x", 2, 1);
    check(r == R_PATH_NOT_FOUND && held == 1 && held_in_create == -1, "a write to a mount that is not writable: the core back");

    set_env("HOS_NO_MOVIES", "1");
    r = open_file("rom:/Movie/a.webm", 1, 1);
    check(r == R_PATH_NOT_FOUND && held == 1 && held_in_create == -1, "a movie left out (HOS_NO_MOVIES): the core back");
    set_env("HOS_NO_MOVIES", NULL);

    blank = 1;
    r = open_file("rom:/UI/icon.bntx", 1, 1);
    check(r == R_PATH_NOT_FOUND && held == 1 && held_in_create == -1, "a blanked icon: the core back");
    blank = 0;

    create_ok = 0;
    r = open_file("rom:/missing.bin", 1, 1);
    check(r == R_PATH_NOT_FOUND && held_in_create == 0 && held == 1, "a file not found: the core back");
    create_ok = 1;

    r = open_file("rom:/a.bin", 1, 0);
    check(r == 0 && held == 0 && takes == 0, "a thread that held no core takes none");
    check(lock_touches == 0, "a RomFS open without a core does not touch save_lock");

    /* a RomFS that is the .nup's index: its files open through romfs.h, without the core and without save_lock */
    static int index;
    hos_romfs_index = &index, hos_romfs_dir = "rom:", rom_found = 1;
    r = open_file("rom:/UI/LayoutArchive/Common.bntx.zs", 1, 1);
    check(r == 0 && held_in_rom == 0 && held_in_create == -1, "an open in the .nup's index: hos_romfs_open without the core, no CreateFileA");
    check(held == 1 && takes == 1 && lock_touches == 0, "an open in the .nup's index: the core back, no save_lock");
    offer_pack = pack_exists = 1;
    r = open_file("rom:/Pack/Test.pack.zs", 1, 1);
    check(r == 0 && held_in_rom == -1 && held_in_create == -1, "the corrected pack opened");
    overlay_on = 1;
    r = open_file("rom:/Pack/Test.pack.zs", 1, 1);
    check(r == 0 && !pack_checks, "developer overlays take precedence");
    overlay_on = pack_exists = 0;
    r = open_file("rom:/Pack/Test.pack.zs", 1, 1);
    check(r == 0 && held_in_rom == 0, "an evicted pack falls back to the original RomFS entry");
    offer_pack = 0;
    rom_found = 0;
    r = open_file("rom:/missing.bin", 1, 1);
    check(r == R_PATH_NOT_FOUND && held_in_rom == 0 && held == 1 && held_in_create == -1, "a file the index lacks: the core back");
    hos_romfs_index = NULL, hos_romfs_dir = NULL;

    path_ok = 2, path_writable = 1;
    r = open_file("save:/option.sav", 1, 1);
    check(!pack_checks, "a save never goes through the pack correction");
    check(r == 0 && locked_in_path == 0, "a staged read-only open resolves before taking save_lock");
    check(lock_touches == 2 && checked_locked == 1 && locked_in_create == 1 && locked == 0,
          "a staged read-only open checks and opens under save_lock, then releases it");
    check(held_at_lock == 0 && held == 1 && takes == 1, "a staged open waits without a core and returns with it");

    /* the movie the widescreen mod's movie site draws: told by a .webm read open that succeeded, and by no other */
    path_ok = 1, path_writable = 0, create_ok = 1;
    static const char TITLE[] = "rom:/Event/Movie/Dm_Title_0005.webm", STORY[] = "rom:/Event/Movie/Dm_Kokiri_0000.webm";
    movies_told = 0;
    r = open_file(TITLE, 1, 1);
    check(r == 0 && movies_told == 1 && !strcmp(movie_told, TITLE), "a movie that opens is told once, by its path");
    r = open_file("rom:/UI/LayoutArchive/Common.bntx.zs", 1, 1);
    check(r == 0 && movies_told == 1, "a file that is no movie is not told");
    create_ok = 0;
    r = open_file(STORY, 1, 1);
    check(r == R_PATH_NOT_FOUND && movies_told == 1, "a movie that fails to open is not told");
    create_ok = 1;
    set_env("HOS_NO_MOVIES", "1");
    r = open_file(STORY, 1, 1);
    check(r == R_PATH_NOT_FOUND && movies_told == 1, "a movie left out (HOS_NO_MOVIES) is not told");
    set_env("HOS_NO_MOVIES", NULL);
    hos_romfs_index = &index, hos_romfs_dir = "rom:", rom_found = 0;
    r = open_file(STORY, 1, 1);
    check(r == R_PATH_NOT_FOUND && movies_told == 1, "a movie the .nup's index lacks is not told");
    hos_romfs_index = NULL, hos_romfs_dir = NULL;
    path_writable = 1;
    r = open_file(STORY, 2, 1);
    check(r == 0 && movies_told == 1, "a movie opened to write is not told");
    path_writable = 0;
    r = open_file(STORY, 1, 1);
    check(r == 0 && movies_told == 2 && !strcmp(movie_told, STORY), "the next movie that opens is told");
    if (!bad) puts("ok");
    return bad;
}
