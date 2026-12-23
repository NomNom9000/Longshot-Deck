/* Horizon OS layer, native host: process start and boot.

   What rtld and nn::init::Start do on hardware (see ports/zelda-totk/PORT.md, "How the game starts"), done here:
   map the guest window, load the relocated image (nx_image.py already linked it), make this host thread the
   guest main thread, run every module's DT_INIT in rtld's order (the SDK crt's _init: TLS registration with musl,
   then the module's constructors), then nninitStartup and nnMain.

   Usage: <game>.exe [image.bin] [--romfs <dir>] [--user <dir>] [--trace] [--prepare-shaders] [--compile-shaders all|most]
   Environment: HOS_TRACE=1 (log HLE calls), HOS_MEMORY_MB (memory the game is told it has),
                HOS_NVN_CONTINUE=1 (go on past nvnBootstrapLoader). */
#include "hos.h"
#include "romfs.h"
#include "romfs_index.h"
#ifdef TRACY_ENABLE
#include "hos_tracy.h"
#endif
#ifdef TRACY_ENABLE
/* (LONGSHOT_TRACY: the profiler's client, started by the game's main: host/hos_tracy.h) */
int hos_tracy_started;
void hos_tracy_start(void) {
    ___tracy_startup_profiler();
    hos_tracy_started = 1;
}
#endif
#ifndef LONGSHOT_ENV_H   /* (env_on: the switches' one rule) */
#include "../gpu/vk/compat/longshot_env.h"
#endif
#include "hos_paths.h"
#include "../game/game.h"   /* (the game's hooks: its start, its folder's layout, the mods, the widescreen picture) */
#include "sandbox.h"        /* (the process sandbox: hos_sandbox_start in main, hos_sandbox_log in game_main) */
#include "options_path.h"
#include "save_dir.h"       /* (the profile's saves/: the run's save folder, refused at the start when unusable) */
#include "start_timeline.h"   /* (the start-up timeline's marks) */
#include "builder_channel.h"   /* (the builder's channel: the game runs only with one) */
#include "prepare_args.h"   /* (the supervised --prepare-shaders run's arguments) */
#include "hos_wide_size.h"   /* (HOS_ASPECT's shape: game/crates/wide-size, shared with the Insert menu) */
#include "game_settings.h"   /* (the Aspect ratio as the run started: HOS_SETTING_START) */
#include "slow_stretch.h"
#include "ws_floor.h"        /* (the game's memory kept in RAM: HOS_WS_FLOOR_MB) */
#include "../gpu/vk/vk_api.h"
#include "longshot_profile.h"
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
const char *hos_version(void);   /* (host/version.c: the one file builder/crates/build-compile gives the version to) */
#ifndef LONGSHOT_VERSION   /* (a test that cuts a piece of this file out may give its own) */
#define LONGSHOT_VERSION hos_version()
#endif

#if defined(_WIN32) || defined(__EMSCRIPTEN__)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <mmsystem.h>
#else
#include <windows.h>   /* (linux: host/posix's) */
#include <sys/mman.h>
#ifdef __linux__
#include <dirent.h>
#include <sys/ioctl.h>
#include <sys/prctl.h>
#include <sys/sendfile.h>
#include <sys/sysinfo.h>
#endif
#include <fcntl.h>
#include <unistd.h>
#include <sys/syscall.h>
#include <sys/stat.h>
#endif
#include "steam_shader_env.h"
#include "hos_atomic_file.h"   /* (the files the saves' move copies, saves-moved.txt and the stand-ins' clean-up: whole or not at all) */
#if defined(__APPLE__)
#include "posix/darwin_mem.h"
#include "posix/darwin_process.h"
#include <dlfcn.h>
#include <sys/sysctl.h>
extern char **environ;
#endif
/* (linux) the separator of the paths the executable's folder is joined with */
#ifdef _WIN32
#define SEP 92
#define SEP_S "\\"
#else
#define SEP '/'
#define SEP_S "/"
#endif


#ifdef A64_MEM_ZERO
/* web: guest address = wasm address; the guest window is wasm memory below the host's data (-sGLOBAL_BASE) */
extern char __global_base;
uint64_t hos_space_end;
#define GUEST_SPACE (hos_space_end)
#else
#define GUEST_SPACE HOS_GUEST_SPACE
#endif
#define IMAGE_BASE hos_image_base   /* (the lift's: Eden's layout) */

#ifdef _WIN32
static void no_power_throttling(void) {
    if (env_on("HOS_POWER_THROTTLING")) return;
    typedef BOOL(WINAPI * SetInfo)(HANDLE, int, LPVOID, DWORD);
    SetInfo set = (SetInfo)(void *)GetProcAddress(GetModuleHandleA("kernel32.dll"), "SetProcessInformation");
    if (!set) return;
    struct { ULONG version, control, state; } s = {1, 0x1 | 0x4, 0};
    if (!set(GetCurrentProcess(), 4, &s, sizeof s)) {
        s.control = 0x1;
        set(GetCurrentProcess(), 4, &s, sizeof s);
    }
}
#endif

#ifdef _WIN32
/* (longshot) The game's memory kept in RAM under memory pressure: a soft working-set minimum (host/ws_floor.h, HOS_WS_FLOOR_MB) */
static void ws_floor(void) {
    uint64_t mb, ram_mb;
    unsigned long err;
    /* (system/memory-settings:ws_floor_mb, HOS_WS_FLOOR_MB's: 0 Auto, n + 1 n MB, as the switch's text ws_floor_mb reads) */
    const int set = HOS_SETTING_START(ws_floor_mb, 0);
    char asked[16];
    if (set > 0) snprintf(asked, sizeof asked, "%d", set - 1);
    const int r = ws_floor_apply(set > 0 ? asked : NULL, &mb, &ram_mb, &err);
    if (r > 0)
        hos_log("mem: the working set's minimum is %llu MB of the PC's %llu MB: Windows keeps that much of the game in RAM before "
                "it trims below it (HOS_WS_FLOOR_MB=0: Windows' own)", (unsigned long long)mb, (unsigned long long)ram_mb);
    else if (!r)
        hos_log("mem: the working set's minimum is Windows' own (HOS_WS_FLOOR_MB=0)");
    else
        hos_log("mem: a working set minimum of %llu MB was refused (error %lu): Windows' own stays", (unsigned long long)mb, err);
}
#endif

int hos_game_is_mkw(void) { return !strcmp(hos_main_build_id, "d00e4f399e411d0613aa8d26b1c02fef"); }

/* nn_fs.c */
extern const char *hos_romfs_dir, *hos_user_dir;

#if !defined(_WIN32) && !defined(A64_MEM_ZERO)
extern int hos_guest_memfd;   /* (below) */
#endif
#if !defined(_WIN32) && !defined(A64_MEM_ZERO) && !defined(__APPLE__)
/* (linux) Whether /dev/udmabuf opens, asked once at the start (reserve_guest). asked: the guest_memfd row (0 Auto, 1 Off,
   2 On). Permission denied warns once. Under Auto a device that does not open is said with errno's reason, and a missing
   one (ENOENT: the kernel module not loaded, or a container that hides the device) with what loads it: without the
   device every pool is a host-pointer import, 15-45 ms a submission on amdgpu (reserve_guest's comment) */
static int udmabuf_usable(int asked) {
    int usable = 0;
    const int u = open("/dev/udmabuf", O_RDWR | O_CLOEXEC);
    const int err = u < 0 ? errno : 0;
    if (u < 0 && (err == EACCES || err == EPERM)) {
        static int warned;
        if (!warned) {
            warned = 1;
            const char *warning = "WARNING: /dev/udmabuf permission denied; GPU imports may be slower, especially on AMD/RADV. "
                "Ask your administrator for access via its device group or a device-specific udev rule "
                "(see https://longshot.magicbean.dev/settings/advanced/, udmabuf). Do not run the game as root.";
            hos_log("%s (%s)", warning, strerror(err));
        }
    }
    if (u >= 0) {
        close(u);
        /* usable whatever size_limit_mb says: the renderer reads the limit itself and takes udmabuf's
           default, 64 MB, when it can't (gpu/vk/vk_memory.cpp import_dma_buf), and a limit too small only makes more
           dma-bufs. A Flatpak's or Steam's container shows /dev/udmabuf but not /sys/module */
        FILE *f = fopen("/sys/module/udmabuf/parameters/size_limit_mb", "r");
        if (f)
            fclose(f);
        else
            hos_log("mem: udmabuf's size_limit_mb cannot be read (in a container?): its default, 64 MB, assumed");
        usable = 1;
    }
    if (!usable && !asked)
        hos_log("mem: guest memory stays host-pointer imports for the GPU (slow submissions on AMD): "
                "/dev/udmabuf cannot be opened (%s)%s", strerror(err),
                err == ENOENT ? "; `sudo modprobe udmabuf` loads the device where the kernel has it as a module (see "
                                "https://longshot.magicbean.dev/settings/advanced/, udmabuf)" : "");
    return usable;
}
#endif
/* The guest window lives at the constant A64_HOST_BASE (rt/a64.h), so lifted code never loads its base. */
static int reserve_guest(void) {
#if defined(A64_MEM_ZERO)
    hos_space_end = (uint64_t)(uintptr_t)&__global_base & ~0xFFFFULL;
    return hos_space_end >= (1ULL << 30);
#elif defined(_WIN32)
    /* Committed but untouched pages cost no physical memory. Not write-watched: lifted stores and host writes mark
       their pages themselves (the soft write watch, rt/a64.h A64_MARK), and the renderer reads those marks. */
    /* mkw-recomp: 512 GB reserved, committed as the runtime hands memory out (hos_commit) or on first touch */
    void hos_commit_init(void);
    hos_commit_init();
    return VirtualAlloc((void *)A64_HOST_BASE, GUEST_SPACE, MEM_RESERVE, PAGE_NOACCESS) == (void *)A64_HOST_BASE;
#elif defined(__APPLE__)
    /* Keep the whole window RW and demand-paged, without replacing an occupant. */
    void hos_commit_init(void);
    hos_commit_init();
    const int ok = hos_posix_guest_reserve((void *)A64_HOST_BASE, GUEST_SPACE) == (void *)A64_HOST_BASE;
    if (!ok) {
        const char *why = errno == EEXIST ? "address range already occupied" : strerror(errno);
        hos_log("mem: cannot reserve macOS guest window at %#llx (%llu GiB): %s",
                (unsigned long long)A64_HOST_BASE, (unsigned long long)(GUEST_SPACE >> 30), why);
    }
    return ok;
#else
    /* (linux) the whole window readable and writable at once, its pages made as they are first touched (no commit
       step: MAP_NORESERVE). Decommitting is madvise (host/posix/win32_posix.c VirtualFree): the pages read as zero. */
    void hos_commit_init(void);
    hos_commit_init();   /* (the crash report) */
    /* The window is a memfd's, shared, so the Vulkan back end can hand the GPU the game's own pages as a dma-buf
       (udmabuf, gpu/vk/vk_memory.cpp import_dma_buf) instead of a host pointer: amdgpu checks every page of a host-pointer
       import again at each command submission, 15-45 ms a submission in Kokiri Forest. Pages of a shared mapping are freed
       with MADV_REMOVE, not MADV_DONTNEED (hos_posix_guest_discard). HOS_GUEST_MEMFD=0: anonymous memory, as before */
    {
        /* (only where /dev/udmabuf can be opened: a shared mapping's pages cannot be host-pointer imports (RADV:
           VK_ERROR_INVALID_EXTERNAL_HANDLE), so a pool udmabuf refused would be no import at all. A pool larger than udmabuf's
           size_limit_mb (64 MB unless raised) is imported as several dma-bufs bound into one sparse buffer, so no setting is
           needed. system/memory-settings:guest_memfd On (HOS_GUEST_MEMFD=1): the memfd all the same; Off (=0): anonymous) */
        const int asked = HOS_SETTING_START(guest_memfd, 0);   /* (0 Auto, 1 Off, 2 On) */
        const int usable = udmabuf_usable(asked);
        if (asked ? asked == 2 : usable) {
            const int fd = (int)syscall(SYS_memfd_create, "longshot-guest", 1u /* MFD_CLOEXEC */ | 2u /* MFD_ALLOW_SEALING */);
            if (fd >= 0 && ftruncate(fd, (off_t)GUEST_SPACE) == 0) {
                fcntl(fd, 1033 /* F_ADD_SEALS */, 0x0002 /* F_SEAL_SHRINK */ | 0x0004 /* F_SEAL_GROW */);
                void *p = mmap((void *)A64_HOST_BASE, GUEST_SPACE, PROT_READ | PROT_WRITE,
                               MAP_SHARED | MAP_FIXED_NOREPLACE | MAP_NORESERVE, fd, 0);
                if (p == (void *)A64_HOST_BASE) {
                    hos_guest_memfd = fd;
                    hos_log("mem: the guest window is a memfd's (%d), shared with the GPU as dma-bufs", fd);
                    return 1;
                }
                if (p != MAP_FAILED) munmap(p, GUEST_SPACE);
            }
            if (fd >= 0) close(fd);
            hos_log("mem: no memfd for the guest window (errno %d): anonymous memory", errno);
        }
    }
    if (mmap((void *)A64_HOST_BASE, GUEST_SPACE, PROT_READ | PROT_WRITE,
             MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE | MAP_NORESERVE, -1, 0) != (void *)A64_HOST_BASE)
        return 0;
    /* no transparent huge pages in the guest window: the renderer imports its pools as userptr memory, and every
       collapse khugepaged makes in them changes their mappings, which the kernel answers by pinning the pages again at the
       next submission: ~250 ms a submit on RADV while the GPU sits idle. HOS_THP=1: allowed */
    if (!env_on("HOS_THP")) madvise((void *)A64_HOST_BASE, GUEST_SPACE, MADV_NOHUGEPAGE);
#ifdef __linux__
    /* (HOS_NO_THP=1, experiment: none outside the window either. With THP "always" 400-450 MB of the host heap's and the binary's bss are huge
       pages, each resident whole when any of its 2 MB is touched) */
    if (env_on("HOS_NO_THP")) prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0);
#endif
    return 1;
#endif
}

#if !defined(_WIN32) && !defined(A64_MEM_ZERO)
/* the guest window's memfd for the Vulkan back end (-1: anonymous memory), and freeing guest pages so that
   they read as zero again on either kind of mapping */
int hos_guest_memfd = -1;
int hos_posix_guest_memfd(void) { return hos_guest_memfd; }
#if !defined(__APPLE__)
int hos_posix_guest_discard(void *p, size_t n) {
    return madvise(p, n, hos_guest_memfd >= 0 ? MADV_REMOVE : MADV_DONTNEED);
}
#endif
#endif

/* The guest window, for the renderer (MkwVkHost.guest_base and guest_size, host/rx_backend.c). */
uint8_t *hos_guest_base(void) { return A64_MEM; }
uint64_t hos_guest_size(void) { return GUEST_SPACE; }

/* Call guest code at `addr` as a fresh call from the top of the main thread's stack, with whatever arguments the
   caller put in x0-x7 (call_guest clears x0 and x1 first; call_guest_args keeps them). */
static void call_guest_args(Ctx *c, uint64_t addr, uint64_t sp, const char *what) {
    A64Fn f = hos_game_lookup(addr);
    if (!addr || !f) hos_fatal(c, "%s: no function at %#llx", what, (unsigned long long)addr);
    hos_log("boot: %s (%#llx)", what, (unsigned long long)addr);
    c->x[30] = 0;
    c->x[31] = sp;
    void hos_mem_checkpoint(const char *what);
    hos_mem_checkpoint(what);
    a64_enter(f, c);
}
static void call_guest(Ctx *c, uint64_t addr, uint64_t sp, const char *what) {
    c->x[0] = c->x[1] = 0;
    call_guest_args(c, addr, sp, what);
}

/* (longshot) The user folder: the builder's choice, said in its hello (build_core::user_folder, every start, confined or
   not: --user, else the working folder's user/ for a game started with an image named, else $XDG_DATA_HOME/longshot or
   %APPDATA%\Longshot, an older build's user/ beside the program moved in by the builder first, its journaled move and
   its cut states settled there). The game never moves its saves: a confined game could not, and one place decides.
   Taken before the sandbox (host/sandbox_linux.c, host/sandbox_windows.c): game_main keeps it. Its log lines go to the
   stderr the game was started with: the log is not open yet */
static void user_dir_early(void) {
    static char said[HOS_PATH_CAP];
    if (game_builder_said("user", said, sizeof said) > 0) hos_user_dir = said;
}

/* (longshot) What a write of a setting that a kill cut left (host/hos_atomic_file.h), at the start, before the game reads any
   setting: a "<name>.hosnew" beside the setting. language.txt is the game folder's (a game from before wrote it); mouse_sens.txt is the user folder's; the
   settings file is where the builder chose it (host/options_path.c: the profile's, else the game folder's). */
static void recover_writes(void) {
    char path[HOS_PATH_CAP];
    const DWORD len = hos_game_path_a(path, HOS_PATH_CAP);
    char *slash = len ? strrchr(path, SEP) : NULL;
    if (slash) {
        snprintf(slash + 1, (size_t)(path + HOS_PATH_CAP - slash - 1), "%s", hos_organized_build() ? "config/language.txt" : "language.txt");
        hos_atomic_remove_stale(path);
    }
    if (hos_options_file()[0]) hos_atomic_remove_stale(hos_options_file());
    snprintf(path, sizeof path, "%s" SEP_S "mouse_sens.txt", hos_user_dir);
    hos_atomic_remove_stale(path);
}


float hos_aspect_ratio = 0;   /* (the window's default shape: host/display.c) */
float hos_screen_ratio = 0;   /* (the main screen's shape, width over height, set before the game's settings are read: 0 none) */
/* (the widescreen system mod, game/mods/widescreen) read by the widescreen hook sites in the game's code; 0: the game's own 16:9 */
volatile uint64_t hos_wide_out, hos_wide_scene;
volatile float hos_wide_ratio, hos_wide_squeeze, hos_wide_margin;
int hos_camera_trace_enabled(void) {
    FILE *marker = fopen("camera-clearance.trace", "rb");
    if (!marker) return 0;
    fclose(marker);
    return 1;
}
/* Swap can keep a small Linux PC from running out of backing storage without keeping it responsive.
   Warn below the existing 10 GiB floor in physical RAM there too; this is not a promise that 10 GiB is enough.
   The game starts anyway, and headless runs only log the warning. Windows keeps its commit-limit check. */
#define HOS_MEMORY_NEEDED_MB 10240ull
/* unified GPU memory: begin */
#if defined(__linux__) && !defined(_WIN32)
/* An AMD APU (a BC-250, a handheld) shares its RAM with the GPU: the BIOS keeps a part of it for the GPU (its "UMA frame
   buffer"), and Linux reports only the rest as RAM. That part is memory the board has, so it counts toward the floor; a
   discrete card's own memory is not system memory and never counts. The kernel says which card is an APU through the
   amdgpu render node's device-info query (Mesa's `is_apu`), and how much it keeps through sysfs. Anything that can't be
   read counts for nothing: the warning stays. The query is written out here (checked against libdrm's header in
   host/tests/memory/low_memory.c) so the build needs no libdrm. */
#ifndef HOS_DRM_SYSFS
#define HOS_DRM_SYSFS "/sys/class/drm"
#define HOS_DRM_DEV "/dev/dri"
#define HOS_DRM_IOCTL ioctl
#endif
struct hos_amdgpu_info { uint64_t return_pointer; uint32_t return_size, query; uint32_t unused[4]; };   /* (drm_amdgpu_info) */
#define HOS_AMDGPU_INFO_REQUEST _IOW('d', 0x40 + 0x05, struct hos_amdgpu_info)   /* (DRM_IOCTL_AMDGPU_INFO) */
#define HOS_AMDGPU_DEV_INFO_QUERY 0x16   /* (AMDGPU_INFO_DEV_INFO) */
#define HOS_AMDGPU_FLAGS_AT 136          /* (where drm_amdgpu_info_device's ids_flags is) */
#define HOS_AMDGPU_FUSION 1ull           /* (AMDGPU_IDS_FLAGS_FUSION: an APU) */
static int amd_apu_node(const char *node) {
    char path[320];
    snprintf(path, sizeof path, HOS_DRM_DEV "/%s", node);
    const int fd = open(path, O_RDWR | O_CLOEXEC);
    if (fd < 0) return 0;
    unsigned char info[HOS_AMDGPU_FLAGS_AT + 8] = {0};   /* (the kernel copies what fits) */
    struct hos_amdgpu_info request = {.return_pointer = (uintptr_t)info, .return_size = sizeof info, .query = HOS_AMDGPU_DEV_INFO_QUERY};
    const int ok = HOS_DRM_IOCTL(fd, HOS_AMDGPU_INFO_REQUEST, &request) == 0;
    close(fd);
    uint64_t flags;
    memcpy(&flags, info + HOS_AMDGPU_FLAGS_AT, sizeof flags);
    return ok && (flags & HOS_AMDGPU_FUSION);
}
static unsigned long long drm_file_number(const char *node, const char *file, int base) {
    char path[400], text[64] = "";
    snprintf(path, sizeof path, HOS_DRM_SYSFS "/%s/device/%s", node, file);
    FILE *f = fopen(path, "r");
    if (!f) return 0;
    if (!fgets(text, sizeof text, f)) text[0] = 0;
    fclose(f);
    return strtoull(text, NULL, base);
}
/* (MB: the largest the APUs keep, 0 when there is none) */
static unsigned long long shared_gpu_mb(void) {
    DIR *dir = opendir(HOS_DRM_SYSFS);
    if (!dir) return 0;
    unsigned long long best = 0;
    for (const struct dirent *e; (e = readdir(dir));) {
        if (strncmp(e->d_name, "renderD", 7) || drm_file_number(e->d_name, "vendor", 16) != 0x1002) continue;
        const unsigned long long mb = drm_file_number(e->d_name, "mem_info_vram_total", 10) >> 20;
        if (mb > best && amd_apu_node(e->d_name)) best = mb;
    }
    closedir(dir);
    return best;
}
#endif
/* unified GPU memory: end */
static int memory_notice_text(unsigned long long ram_mb, unsigned long long swap_mb, char *out, size_t cap) {
#if defined(__APPLE__)
    /* (swap_mb UINT64_MAX: memory_notice could not read vm.swapusage. Physical RAM alone decides, and the text then
       claims no swap figure.) */
    if (ram_mb >= HOS_MEMORY_NEEDED_MB) return 0;
    char swap_text[64] = "; its allocated swap could not be read";
    if (swap_mb != UINT64_MAX) snprintf(swap_text, sizeof swap_text, " and currently %.1f GiB of allocated swap", swap_mb / 1024.0);
    snprintf(out, cap,
             "This Mac has %.1f GiB of RAM%s. Longshot recommends 16 GB of RAM or more; "
             "the game alone can use more than 13 GiB.\n\nmacOS manages swap dynamically; this is not a fixed memory limit. "
             "Heavy swapping can make the game and desktop unresponsive. Close other programs before playing. The game starts anyway.",
             ram_mb / 1024.0, swap_text);
    return 1;
#else
#if defined(__linux__) && !defined(_WIN32)
    if (ram_mb < HOS_MEMORY_NEEDED_MB) {
        snprintf(out, cap,
                 "This PC has %.1f GiB of RAM and %.1f GiB of swap. Longshot recommends 16 GB of RAM or more; "
                 "the game alone can use more than 13 GiB.\n\n"
                 "Swap can prevent an out-of-memory exit, but heavy swapping can make the game and desktop unresponsive. "
                 "Close other programs before playing. More swap is not a replacement for RAM. The game starts anyway.",
                 ram_mb / 1024.0, swap_mb / 1024.0);
        return 1;
    }
#endif
    if (ram_mb + swap_mb >= HOS_MEMORY_NEEDED_MB) return 0;
    snprintf(out, cap,
             "This PC has %.1f GB of memory and %.1f GB of swap (the page file on Windows). The game needs about %llu GB of the "
             "two together; with less it can close by itself while it loads.\n\nClose other programs, or add swap (on Windows: "
             "let it manage the page file's size), then start the game again. It starts now anyway.",
             ram_mb / 1024.0, swap_mb / 1024.0, HOS_MEMORY_NEEDED_MB / 1024);
    return 1;
#endif
}
#ifndef A64_MEM_ZERO
static void memory_notice(void) {
    unsigned long long ram = 0, swap = 0, gpu = 0;   /* (MB; gpu: what an APU keeps for itself, counted with the RAM) */
#ifdef _WIN32
    MEMORYSTATUSEX m = {.dwLength = sizeof m};
    if (!GlobalMemoryStatusEx(&m)) return;
    ram = m.ullTotalPhys >> 20;
    swap = m.ullTotalPageFile > m.ullTotalPhys ? (m.ullTotalPageFile - m.ullTotalPhys) >> 20 : 0;   /* (the commit limit: RAM and page file) */
#elif defined(__linux__)
    struct sysinfo si;
    if (sysinfo(&si)) return;
    ram = ((unsigned long long)si.totalram * si.mem_unit) >> 20, swap = ((unsigned long long)si.totalswap * si.mem_unit) >> 20;
    gpu = shared_gpu_mb();
#elif defined(__APPLE__)
    char swap_text[48] = "allocated swap unavailable";   /* (the boot lines' swap figure, or that there is none) */
    uint64_t physical = 0;
    struct xsw_usage usage;
    size_t size = sizeof physical;
    if (sysctlbyname("hw.memsize", &physical, &size, NULL, 0)) {
        hos_log("boot: cannot query physical RAM on macOS (%s)", strerror(errno));
        return;
    }
    ram = physical >> 20;
    size = sizeof usage;
    if (sysctlbyname("vm.swapusage", &usage, &size, NULL, 0)) {
        /* (the warning depends on physical RAM alone: still decide and show it, without a swap figure) */
        hos_log("boot: %llu MB of RAM; allocated swap is unavailable (%s)", ram, strerror(errno));
        swap = UINT64_MAX;
    } else {
        swap = usage.xsu_total >> 20;
        snprintf(swap_text, sizeof swap_text, "%llu MB of swap", swap);
        hos_log("boot: macOS manages swap dynamically; the swap figure is currently allocated, not a fixed commit limit");
    }
#else
    return;
#endif
    char text[768], counted[96] = "";
    if (gpu) snprintf(counted, sizeof counted, ", %llu MB the GPU keeps for itself (counted)", gpu);
    if (!memory_notice_text(ram + gpu, swap, text, sizeof text)) {
#if defined(__APPLE__)
        hos_log("boot: %llu MB of memory, %s", ram, swap_text);
#else
        hos_log("boot: %llu MB of memory, %llu MB of swap%s", ram, swap, counted);
#endif
        return;
    }
#if defined(__APPLE__)
    hos_log("boot: LOW MEMORY: %llu MB of memory, %s; below %llu MB of physical RAM: heavy swapping can make "
            "the game and desktop unresponsive (16 GB RAM or more recommended)", ram, swap_text, HOS_MEMORY_NEEDED_MB);
#endif
#if defined(__linux__) && !defined(_WIN32)
    if (gpu) {
        const size_t used = strlen(text);
        snprintf(text + used, sizeof text - used, "\n\nThat counts the %.1f GiB the integrated GPU keeps for itself (the BIOS's video "
                 "memory setting) with the %.1f GiB of RAM Linux reports.", gpu / 1024.0, ram / 1024.0);
    }
    hos_log("boot: LOW MEMORY: %llu MB of memory, %llu MB of swap%s; below %llu MB of physical RAM: heavy swapping can make "
            "the game and desktop unresponsive (16 GB RAM or more recommended)", ram, swap, counted, HOS_MEMORY_NEEDED_MB);
#elif !defined(__APPLE__)
    hos_log("boot: LOW MEMORY: %llu MB of memory, %llu MB of swap, below the ~%llu MB the game needs", ram, swap, HOS_MEMORY_NEEDED_MB);
#endif
    if (env_on("HOS_HEADLESS")) return;
#ifndef _WIN32
    int hos_sdl_load(void);
    hos_sdl_load();   /* (host/posix MessageBoxA shows it through the SDL already loaded) */
#endif
    MessageBoxA(NULL, text, "Longshot", MB_OK | MB_ICONWARNING);
}
#endif
/* (longshot, linux) What driver_env_choose did with the driver's environment, said again in the game's own log once it is open
   (it runs before, when stderr is still the launcher's) */
static char driver_env_said[1024];
static void driver_env_log(void) {
    if (driver_env_said[0]) hos_log("%s", driver_env_said);
}
#ifdef _WIN32
/* (longshot) On laptops with two GPUs, the drivers run a program on the dedicated one when it exports these (NVIDIA Optimus, AMD
   PowerXpress): without them a laptop could put the game on its integrated GPU, 5 fps */
__declspec(dllexport) unsigned long NvOptimusEnablement = 1;
__declspec(dllexport) int AmdPowerXpressRequestHighPerformance = 1;

/* (longshot) The game's paths are UTF-8 char strings through Windows' A functions and fopen: its manifest (builder/crates/build-compile/src/generated/res.rs)
   makes the process's code page UTF-8, from Windows 10 1903 on. Before that, or with the manifest missing, those take the system's
   ANSI code page, and a folder name it cannot spell (Japanese on a Western Windows, an emoji) comes back as "?": nothing opens and
   the game closed with no window and no log. The exe's own path through GetModuleFileNameA must name the exe (a name past HOS_PATH_CAP
   bytes fails the same way); when it does not, a message says why (none for the builder's --prepare-shaders run: its log has it). */
static int narrow_paths_ok(int argc, char **argv) {
    char a[HOS_PATH_CAP];
    const DWORD n = GetModuleFileNameA(NULL, a, HOS_PATH_CAP);
    wchar_t w[HOS_PATH_CAP] = L"";
    GetModuleFileNameW(NULL, w, HOS_PATH_CAP);
    /* (the code page not UTF-8 (the manifest's activeCodePage not applied: before Windows 10 1903, 1809 LTSC): the A
       functions take the ANSI code page's bytes, which the game's UTF-8 paths (hos_game_path_a) are only for plain ASCII.
       A path the ANSI code page spells (Zélda on a Western Windows) opened here but named nothing once made UTF-8) */
    int plain = 1;
    for (const wchar_t *c = w; *c; c++) plain &= *c < 0x80;
    if (n && n < HOS_PATH_CAP && GetFileAttributesA(a) != INVALID_FILE_ATTRIBUTES && (plain || GetACP() == CP_UTF8)) return 1;
    fprintf(stderr, "longshot: this folder's path cannot be opened (code page %u, %s): move the game to a folder with a plain name\n",
            GetACP(), n >= HOS_PATH_CAP ? "too long" : "has characters the code page lacks");
    int quiet = env_on("HOS_HEADLESS");
    quiet |= argc > 1 && !strcmp(argv[1], "--prepare-shaders");
    if (!quiet) {
        wchar_t text[HOS_PATH_CAP + 640];
        _snwprintf(text, sizeof text / sizeof text[0],
                   L"Longshot can't open its files in this folder:\n\n%ls\n\n"
                   L"%ls\n\nMove the game folder somewhere with a shorter name of plain letters and digits (for example C:\\Games\\Longshot), "
                   L"or update Windows.",
                   w, GetACP() == CP_UTF8 ? L"The path is too long."
                                          : L"Its name has characters this Windows can only give the game from Windows 10 version 1903 on.");
        text[sizeof text / sizeof text[0] - 1] = 0;
        MessageBoxW(NULL, text, L"Longshot", MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
    return 0;
}

#endif

/* (longshot) The game process runs only as the builder's child: the builder (Longshot.exe, Longshot) is the game,
   and gives the process it starts its channel (host/builder_channel.h). Started any other way (a player opening the game
   folder's longshot-game, a script), it says so and ends with 1, before it starts anything: a message box on
   Windows, SDL's on Linux (none headless), and stderr. With the channel its hello is said at once, and a builder that
   refuses it or says no start (what it decided: the settings file, the sandbox's word; an older builder) ends the start
   too: the game never works those out itself (game/game.h game_builder_started). There is no other start, in an
   AppContainer or not. docs/dev/reference/build.md, "Only the builder starts the game" */
static int started_by_builder(void) {
    if (bc_claim() == 1) {
        if (game_builder_started()) return 1;
        fprintf(stderr, "longshot: the builder's channel could not be used (the line above says why): the game does not start\n");
        return 0;
    }
#ifdef _WIN32
    MessageBoxW(NULL,
                L"This is a part of Longshot that can't be started by itself.\n\n"
                L"Start Longshot with Longshot.exe, or from the Longshot Launcher.",
                L"Longshot", MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
#else
    {   /* (host/posix's MessageBoxA: stderr, and SDL's box when not headless) */
        const char *headless = getenv("HOS_HEADLESS");
        const char *text = "This is a part of Longshot that can't be started by itself.\n\n"
                           "Start Longshot with the Longshot program in its folder, or from the Longshot Launcher.";
        if (headless && headless[0] && strcmp(headless, "0")) fprintf(stderr, "Longshot: %s\n", text);
        else MessageBoxA(NULL, text, "Longshot", MB_OK);
    }
#endif
    return 0;
}

/* (longshot) `longshot-builder game --wait-for-debugger`: LONGSHOT_WAIT_FOR_DEBUGGER=1 and the game waits here, its first
   step after the builder's check, until a debugger is attached (the builder said its process id). Taken out of the
   environment, so what it starts again does not wait */
static void wait_for_debugger(void) {
    const char *v = getenv("LONGSHOT_WAIT_FOR_DEBUGGER");
    if (!v || strcmp(v, "1")) return;
#ifdef _WIN32
    _putenv_s("LONGSHOT_WAIT_FOR_DEBUGGER", "");
    while (!IsDebuggerPresent()) Sleep(50);
#else
    unsetenv("LONGSHOT_WAIT_FOR_DEBUGGER");
    for (;;) {
        char buf[4096];
        const int fd = open("/proc/self/status", O_RDONLY | O_CLOEXEC);
        const ssize_t n = fd >= 0 ? read(fd, buf, sizeof buf - 1) : -1;
        if (fd >= 0) close(fd);
        if (n <= 0) return;
        buf[n] = 0;
        const char *t = strstr(buf, "TracerPid:");
        if (!t) return;
        t += 10;
        while (*t == ' ' || *t == '\t') t++;
        if (*t != '0') return;
        usleep(50000);
    }
#endif
}

/* The game module's table, before anything reads the image's constants or calls the game (host/game_module.c); a
   module that is missing or does not fit ends the start with its sentence. The builder's --prepare-shaders run needs
   none: it returns before the image (a runtime on its own prepares the shaders too) */
static int game_module_first(int argc, char **argv) {
    char why[1024];
    if (hos_game_module_load(why, sizeof why)) return 1;
    for (int i = 1; i < argc; i++)
        if (i == 1 && !strcmp(argv[i], "--prepare-shaders")) return 1;
    fprintf(stderr, "longshot: %s\n", why);
    return 0;
}

#ifdef _WIN32
static void win_unset_env(const char *name) {
    SetEnvironmentVariableA(name, NULL);
    char buf[128];
    if (snprintf(buf, sizeof buf, "%s=", name) < (int)sizeof buf) _putenv(buf);
}
/* Disable Fossilize before Vulkan loads. Prefer the prepared cache over an empty Steam
   cache, but keep a populated Steam cache when it may be the only warm copy. */
static void win_steam_driver_env_choose(void) {
    const SteamShaderEnvPlan plan = steam_shader_env_classify(
        getenv("SteamAppId"),
        getenv("SteamGameId"),
        getenv("ENABLE_VK_LAYER_VALVE_steam_fossilize_1"),
        getenv("__GL_SHADER_DISK_CACHE_PATH"),
        getenv("__GL_SHADER_DISK_CACHE_APP_NAME"),
        getenv("__GL_SHADER_DISK_CACHE_READ_ONLY_APP_NAME"),
        getenv("__GL_SHADER_DISK_CACHE_READ_ONLY_APP_NAME_2"));
    const int keep_nv = steam_shader_env_has_nv_drops(&plan) && steam_shader_env_keep_nv(&plan);
    const int dropped_nv = steam_shader_env_has_nv_drops(&plan) && !keep_nv;
    if (!plan.drop_fossilize && !dropped_nv && !keep_nv) return;
    if (plan.drop_fossilize) {
        SetEnvironmentVariableA("DISABLE_VK_LAYER_VALVE_steam_fossilize_1", "1");
        _putenv("DISABLE_VK_LAYER_VALVE_steam_fossilize_1=1");
        win_unset_env("ENABLE_VK_LAYER_VALVE_steam_fossilize_1");
    }
    if (dropped_nv && plan.drop_nv_path) win_unset_env("__GL_SHADER_DISK_CACHE_PATH");
    if (dropped_nv && plan.drop_nv_app_name) win_unset_env("__GL_SHADER_DISK_CACHE_APP_NAME");
    if (dropped_nv && plan.drop_nv_ro_app_name) win_unset_env("__GL_SHADER_DISK_CACHE_READ_ONLY_APP_NAME");
    if (dropped_nv && plan.drop_nv_ro_app_name_2) win_unset_env("__GL_SHADER_DISK_CACHE_READ_ONLY_APP_NAME_2");
    if (plan.drop_fossilize && dropped_nv) {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: Steam Fossilize layer disabled and Steam NVIDIA shader cache overrides dropped so NVIDIA reuses the prepared GLCache");
    } else if (plan.drop_fossilize && keep_nv) {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: Steam Fossilize layer disabled; NVIDIA cache overrides kept to preserve the Steam cache");
    } else if (plan.drop_fossilize) {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: Steam Fossilize layer disabled (DISABLE_VK_LAYER_VALVE_steam_fossilize_1=1)");
    } else if (dropped_nv) {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: Steam NVIDIA shader cache overrides dropped so NVIDIA reuses the prepared GLCache");
    } else {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: Steam NVIDIA cache overrides kept to preserve the Steam cache");
    }
    fprintf(stderr, "%s\n", driver_env_said);
}
#endif

#ifdef _WIN32
int main(int argc, char **argv) {
#else
static int game_main(int argc, char **argv) {
#endif
#ifdef _WIN32   /* (the Windows start; Linux's main below does its own) */
    hos_start_mark("main");   /* (the executable and its libraries loaded: host/start_timeline.h) */
    {   /* (longshot) --version, --help and `longshot mod` (which points at the builder's mod tools): game/game.h
           game_mod_tool, in Rust: first, so it starts nothing of the game. -1: not the tools' command line, the game starts */
        const int tool = game_mod_tool(argc, argv);
        if (tool >= 0) return tool;
    }
    if (!game_module_first(argc, argv)) return 1;
#ifdef TRACY_ENABLE
    hos_tracy_start();   /* (LONGSHOT_TRACY: the profiler's client, in the game alone: host/hos_tracy.h) */
#endif
    if (!narrow_paths_ok(argc, argv)) return 1;
    if (!started_by_builder()) return 1;   /* (and the builder's channel ends kept from what the game starts) */
    wait_for_debugger();
    hos_start_mark("channel");
    hos_game_layout();   /* (the game folder's cache/ and logs/, before anything writes there: longshot-game's layout.rs) */
    hos_profiling_env();   /* (HOS_PROFILE=1, host/profiling.c: the environment the builder gave, its file's lines in it) */
    win_steam_driver_env_choose();
    /* (longshot) the game's test mode's switches (--mod-tests <folder>, or HOS_MOD_TESTS) and --mod-dev, before the
       options file, the sandbox and the mods are looked at (game/game.h game_start_args): -1 goes on, else the run did not
       start and this is its exit code. Inside the sandbox's container it runs after hos_sandbox_start below: the test mode
       reads the folder it is given (its mod.toml, or the mods in it), which the container reaches only through the
       builder's file layer, and a start before it set LONGSHOT_DEV_MODS empty */
    if (!hos_sandbox_in_container()) {
        const int code = game_start_args(argc, argv);
        if (code >= 0) return code;
    }
#endif
    /* (the settings file the builder chose, from its hello: taken before the renderer reads it; Linux's main took it
       already: host/options_path.c) */
    hos_options_choose();
#ifdef _WIN32
    // doc: docs/dev/reference/sandbox.md#windows
    /* (longshot) the process sandbox (host/sandbox_windows.c): before the log is moved, anything starts a thread or SDL,
       Vulkan or the image are loaded, and after the settings file is chosen. Inside the container it connects to the
       builder's pipes (0); outside one, a game the builder did not confine ends the start here (-1). Not for the
       builder's preparation, which runs no game; HOS_SANDBOX=0 turns it off (the builder works the plan out itself:
       build_core::sandbox_windows::plan) */
    {
        user_dir_early();              /* (the user folder: the builder's choice, its hello's) */
        (void)hos_save_dir_choose();   /* (the save folder: the builder's, its hello's; game_main refuses a refused one) */
        const int sandbox = hos_sandbox_start(argc, argv);
        if (sandbox < 0) return 1;
        if (hos_sandbox_in_container()) {   /* (the test mode's start, its folder reached through the file layer now) */
            const int code = game_start_args(argc, argv);
            if (code >= 0) return code;
        }
    }
    {   // (the whole process, not only the window's thread: the renderer asks the window's size from its own, and on a 4K screen at 150%
        // Windows answered such a thread 2560 x 1440: the picture was that size, in the corner of the window. Longshot issues 15, 18, 20)
        typedef BOOL(WINAPI * SetAware)(void *);
        SetAware set = (SetAware)(void *)GetProcAddress(GetModuleHandleA("user32.dll"), "SetProcessDpiAwarenessContext");
        if (set && !env_on("HOS_DPI_UNAWARE")) set((void *)(intptr_t)-4);
    }
#endif
    /* (the game's log is the builder's: it turned the runs before over, made longshot_log.txt and copies everything this
       process writes to its stderr into it, redacted, and to the stderr the builder was given (build_core::game_log), so
       the game opens, moves and names no file of its logs folder. Its crash record is the builder's too: the block it
       handed the game, host/hos_crash_record.h; none in a --prepare-shaders run) */
    void hos_crash_record_start(const char *version);
    hos_crash_record_start(LONGSHOT_VERSION);
    hos_log("longshot %s", LONGSHOT_VERSION);   /* (the log's first line: which build a report comes from) */
    const char *hos_report_run_id(void);
    hos_log("run_id: %s", hos_report_run_id());
    hos_log_flush();   /* (the run's own boundary, on disk before anything written straight to stderr: on Windows
                          hos_log batches up to 250 ms, and a fast start that fails right after (no image, a guest
                          window that can't be reserved, an image that can't be opened) writes its line direct —
                          physically before the queued banner, so the crash dialog's reader gated at the run's
                          run_id would never see the failure it is there to explain. The flush costs one write at
                          start, and the report keeps both the version and the startup-failure line (issue #1374,
                          review round three)) */
    hos_game_layout_log();
    driver_env_log();
#ifndef __EMSCRIPTEN__
    {   /* (longshot) what the process sandbox did before the log was open (host/sandbox_linux.c, host/sandbox_windows.c), and
           the game side told whether this run is confined: a player's script mod starts only when files and the network both
           are, and on Linux the local services too (Landlock ABI 9, or below it the private folders: host/sandbox.h
           hos_sandbox_lets_scripts, hos_sandbox_held_why for why not; game/game.h game_set_confined; HOS_SANDBOX=0, the
           player's own choice, lets them start unconfined) */
        hos_sandbox_log();
        game_set_confined(hos_sandbox_lets_scripts());
        game_set_held_why(hos_sandbox_held_why());
        game_set_sandbox_note(hos_sandbox_note());
    }
#endif
    void hos_control_start(const char *version);
    hos_control_start(LONGSHOT_VERSION);   /* (HOS_CONTROL=<socket>: the control bridge, host/control.c) */
    const char *image = NULL;
    /* (longshot) --compile-shaders all or most: what a preparation of this run builds (gpu/vk/vk_draw.cpp compile_all), over
       compile_shaders= in longshot_options.ini; as RX_VK_COMPILE_SHADERS, set before --prepare-shaders runs, wherever it stands */
    for (int i = 1; i + 1 < argc; i++)
        if (!strcmp(argv[i], "--compile-shaders")) {
#ifdef _WIN32
            char set[64];
            snprintf(set, sizeof set, "RX_VK_COMPILE_SHADERS=%s", argv[i + 1]);
            _putenv(set);
#else
            setenv("RX_VK_COMPILE_SHADERS", argv[i + 1], 1);
#endif
        }
    hos_prepare_args_env(argc, argv);   /* (longshot) a supervised preparation's journal, skips and limit: prepare_args.h */
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--romfs") && i + 1 < argc) hos_romfs_dir = argv[++i];
        else if (!strcmp(argv[i], "--compile-shaders") && i + 1 < argc) i++;   /* (taken above) */
        else if (hos_prepare_arg_switch(argv[i]) && i + 1 < argc) i++;         /* (taken above) */
        else if (!strcmp(argv[i], "--user") && i + 1 < argc) i++;   /* (the builder's choice: user_dir_early) */
        else if (!strcmp(argv[i], "--trace")) hos_trace = 1;
        /* (longshot) a build's last step: no game. Only as the first argument, as the builder starts it
           (build_core::sandbox_linux prepare_run): anywhere else it starts no unconfined run */
        else if (i == 1 && !strcmp(argv[i], "--prepare-shaders")) {
#ifdef _WIN32
            _putenv("LONGSHOT_PREPARE_ONLY=1");
#else
            setenv("LONGSHOT_PREPARE_ONLY", "1", 1);
#endif
            int rx_prepare_shaders(void);
            if (rx_prepare_shaders()) {
                printf("@@done shaders\n");
                return 0;
            }
            printf("@@error no usable Vulkan here: the game prepares its shaders at its first start\n");
            return 3;
        }
        else if (hos_settings_arg(argv[i]) == 2 && i + 1 < argc) i++;   /* (the game's settings for the run: modtool.rs) */
        else if (hos_settings_arg(argv[i])) {}
        else if (hos_mod_arg(argv[i]) == 2 && i + 1 < argc) i++;   /* (taken by game_start_args) */
        else if (hos_mod_arg(argv[i])) {}
        else if (!image) image = argv[i];
    }
    const int romfs_given = hos_romfs_dir != NULL;
    static char beside_image[HOS_PATH_CAP], beside_romfs[HOS_PATH_CAP];
    if (!image) {   /* (longshot) started with nothing, as a game is: everything beside the executable (the builder's folder) */
        char dir[HOS_PATH_CAP];
        const DWORD len = hos_game_path_a(dir, HOS_PATH_CAP);
        char *slash = len ? strrchr(dir, SEP) : NULL;
        if (slash) {
            *slash = 0;
            SetCurrentDirectoryA(dir);
            snprintf(beside_image, HOS_PATH_CAP, "%s" SEP_S "%s", dir, hos_organized_build() ? "data/image.bin" : "image.bin");
            snprintf(beside_romfs, HOS_PATH_CAP, "%s" SEP_S "romfs", dir);
            if (GetFileAttributesA(beside_image) != INVALID_FILE_ATTRIBUTES) {
                image = beside_image;
                if (!hos_romfs_dir) hos_romfs_dir = beside_romfs;
            }
        }
    }
    if (!image) {
        fprintf(stderr, "usage: %s [image.bin] [--romfs <dir>] [--user <dir>] [--trace] [--prepare-shaders] [--compile-shaders all|most]\n",
                argv[0]);
        return 2;
    }
    {   /* (longshot) The RomFS read in place from the player's .nup (romfs_index.h): the game folder has the index the
           builder wrote beside image.bin, and no romfs folder. A .nup moved or replaced is said here, before the game starts */
        static char index_path[2048], romfs_beside[2048];
        if (!hos_romfs_index_beside(image, index_path, sizeof index_path))
            hos_fatal(NULL, "romfs_index_bad: the game folder's path is too long (%s)", image);
        /* (started as `game image.bin` with no --romfs: the romfs folder beside the image, as a start with nothing has it
           beside the executable, so the index beside the image is opened when that folder is not there) */
        if (!hos_romfs_dir && hos_romfs_dir_beside(image, romfs_beside, sizeof romfs_beside)) hos_romfs_dir = romfs_beside;
        /* (a dump the builder could not link into the game folder, read where it is: it names it beside the image. Before
           a romfs folder there: the note goes in and out with a build's swap, a folder may be half made or half removed) */
        static char noted[HOS_PATH_CAP];
        if (!romfs_given && hos_romfs_dir_noted(image, noted, sizeof noted)) {
            if (!hos_romfs_is_dir(noted))
                hos_fatal(NULL, "romfs_moved: the game reads its files from %s, which is not there. Put your dump back "
                                "there, or build the game again from where it is now.", noted);
            hos_romfs_dir = noted;
            hos_log("romfs: read in place from the dump's folder %s", noted);
        }
        if (hos_romfs_dir && GetFileAttributesA(hos_romfs_dir) == INVALID_FILE_ATTRIBUTES &&
            GetFileAttributesA(index_path) != INVALID_FILE_ATTRIBUTES) {
            extern HosRomfsIndex *hos_romfs_index;   /* nn_fs.c */
            char why[1536];
            hos_romfs_index = hos_romfs_index_open(index_path, why, sizeof why);
            if (!hos_romfs_index) hos_fatal(NULL, "%s", why);
            hos_log("romfs: %u files read in place from %s", hos_romfs_index_count(hos_romfs_index), hos_romfs_index_nup(hos_romfs_index));
        }
    }
    if (env_on("HOS_TRACE")) hos_trace = 1;
    if (env_on("HOS_HLE_STATS")) {
        void hos_hle_stats_start(void);
        hos_hle_stats_start();
    }
    if (!hos_user_dir) hos_user_dir = "user";   /* (no folder said: a start that keeps no saves) */
    /* (longshot) The run's save folder: the builder's choice, said in its hello (the profile's saves/, made and tried:
       build_core::user_folder saves_of). One it refused is a plain fatal error, never a fall back to the user folder's
       saves, which may be another profile's */
    if (!hos_save_dir_choose()) {
        hos_log("fatal: the save folder can't be used: %s", hos_save_dir_refused());
        fprintf(stderr, "longshot: the save folder can't be used: %s\n", hos_save_dir_refused());
        hos_log_flush();
        return 1;
    }
    if (hos_save_dir_chosen()) hos_log("fs: the saves are kept in %s (%s)", hos_save_dir_chosen(), hos_save_dir_source());
    recover_writes();   /* (what a write of a setting that a kill cut left: before anything reads the settings) */
    CreateDirectoryA(hos_user_dir, NULL);
    hos_options_log();   /* (the settings file the builder chose: host/options_path.c) */
    hos_start_mark("settings");
    if (!reserve_guest()) {
        fprintf(stderr, "cannot reserve the guest window\n");
        return 1;
    }
    hos_start_mark("reserve");
    void hos_crash_test_arm(void);
    hos_crash_test_arm();   /* (HOS_CRASH_TEST: a crash on purpose, once the crash handlers are set up: host/hos_crash_test.c) */
#ifdef A64_MEM_ZERO
    web_fs_init(NULL, hos_romfs_dir);
    /* (the whole file, no range: the server sends it brotli-compressed, 85 -> 26 MB) */
    const int got = web_fetch_all(image, A64_MEM + IMAGE_BASE, GUEST_SPACE - IMAGE_BASE);
    if (got < 0) {
        fprintf(stderr, "cannot fetch %s\n", image);
        return 1;
    }
    size_t n = (size_t)got;
#else
    FILE *f = fopen(image, "rb");
    if (!f) {
        fprintf(stderr, "cannot open %s\n", image);
        return 1;
    }
    /* exactly the file's size: a read into "the rest of the guest window" (~4 GB) made Windows commit physical memory
       for ~2 GB of it before the game ran (the whole heap was resident from the start, ~1.3 GB of it never used) */
    fseek(f, 0, SEEK_END);
    const long long file_size = _ftelli64(f);
    fseek(f, 0, SEEK_SET);
    if (file_size > 0) hos_commit(IMAGE_BASE, (uint64_t)file_size);
    size_t n = 0;
#ifdef __linux__
    /* (linux, the window a memfd's) the kernel copies the image straight into the window's own pages (sendfile into
       the memfd at the image's offset), not a read through the mapping: no page fault for each of its pages, no copy
       through this process. It is not mapped from the file instead: the renderer hands the GPU the memfd's pages as
       dma-bufs, so the image must be in them. A copy cut short is read again as below */
    if (hos_guest_memfd >= 0 && file_size > 0 && (uint64_t)file_size <= GUEST_SPACE - IMAGE_BASE &&
        lseek(hos_guest_memfd, (off_t)IMAGE_BASE, SEEK_SET) == (off_t)IMAGE_BASE) {
        off_t in = 0;
        while (n < (size_t)file_size) {
            const ssize_t k = sendfile(hos_guest_memfd, fileno(f), &in, (size_t)file_size - n);
            if (k <= 0) break;
            n += (size_t)k;
        }
        if (n != (size_t)file_size) n = 0;
    }
#endif
    if (!n)
        n = file_size > 0 && (uint64_t)file_size <= GUEST_SPACE - IMAGE_BASE
                ? fread(A64_MEM + IMAGE_BASE, 1, (size_t)file_size, f) : 0;
    fclose(f);
#endif
    if (IMAGE_BASE + n != hos_image_end) {
        fprintf(stderr, "%s: %zu bytes, the lifted code expects %#llx: lift and image do not match\n", image, n,
                (unsigned long long)(hos_image_end - IMAGE_BASE));
        return 1;
    }
    hos_start_mark("image");
    hos_mem_init(hos_image_end);
    {   /* (longshot) Widescreen and ultrawide (the widescreen system mod): HOS_ASPECT=<shape> (21:9, or 2.3889 for 3440x1440), else the Insert menu's
           Aspect ratio (on unless it says 0) takes the shape of the monitor the run starts on (the saved fullscreen monitor when
           Fullscreen is on, else the main one). The game's picture takes that shape at its own height (the
           world wider at the sides on an ultrawide screen, narrower on a 16:10 or 4:3 one), its 16:9 cameras the picture's ratio.
           An output that is not 16:9 takes precedence over both HOS_ASPECT and the Aspect ratio, matching the menu's picture. Wider
           than 16:9 the HUD, menus and movies keep the middle 16:9; narrower they fill the picture's width. Until now the one 16:9
           constant in the game's data was changed and the 16:9 picture stretched to the window. */
        /* (the shape as two whole numbers, never a float: the picture is then the Insert menu's to the pixel, game/crates/
           wide-size. HOS_ASPECT's "21:9" or "2.3889", hos_wide_ratio_parse; else the monitor's width and height) */
        const char *e = getenv("HOS_ASPECT");
        uint32_t want_w = 0, want_h = 0;
        if (e) hos_wide_ratio_parse(e, &want_w, &want_h);
        if (!e) {
            void hos_monitor_prepare(void);
            int hos_monitor_screen_size(int *,int *);
            int hos_monitor_main_size(int *,int *);
            hos_monitor_prepare();   /* (the monitors, without the settings) */
            int sw=0,sh=0;
            /* (the screen's shape before the game's settings are read: an older file's 16:9 on a screen narrower than 16:9
               moves to the monitor's shape there, longshot-game options_store.rs migrate's version 6. The current or main
               monitor's, since the saved fullscreen monitor is itself a setting) */
            if (!hos_monitor_main_size(&sw,&sh)) {
                sw=GetSystemMetrics(SM_CXSCREEN); sh=GetSystemMetrics(SM_CYSCREEN);
            }
            if (hos_screen_ratio <= 0.0f) hos_screen_ratio = sh > 0 ? (float)sw / (float)sh : 0.0f;   /* (Linux: set by the SDL init) */
            /* (then the settings: the saved fullscreen monitor's size, when it is the one the run starts on) */
            if (!hos_monitor_screen_size(&sw,&sh)) {
                sw=GetSystemMetrics(SM_CXSCREEN); sh=GetSystemMetrics(SM_CYSCREEN);
            }
            /* (the Aspect ratio as the run started with it: the monitor's shape unless it says the game's 16:9) */
            const int on = HOS_SETTING_START(ultrawide, 1) != 0;
            if (on && sw > 0 && sh > 0) want_w = (uint32_t)sw, want_h = (uint32_t)sh;
        }
        extern volatile uint64_t hos_wide_out, hos_wide_scene;
        extern volatile float hos_wide_ratio, hos_wide_squeeze, hos_wide_margin;
        uint32_t hos_output_size(int height);
        /* The picture for that shape (game/game.h game_wide_picture, the widescreen system mod's: an output of a shape of its
           own, or the Insert menu's Aspect ratio at the monitor's shape (21:9, 16:10, 4:3, a 32:9 surround) for a chosen
           16:9 size; an output's own
           shape is asked for over HOS_ASPECT and the Aspect ratio; a screen narrower than 16:9 keeps the game's height and is
           narrower; at most HOS_WIDE_MAX_PX pixels: game/crates/wide-size's sizes, which the Insert menu's Output and
           Render resolution rows share). The host keeps its words for the swapchain's size and the renderer (nn_applet.c,
           rx_backend.c); the game side logs it */
        /* (the game's own 2048x1152 keeps the game's 16:9: its frame is the game's 2560x1440 at graphics scale 0.8, which a
           wider or narrower camera was only squeezed into. The Output resolution's other sizes draw the monitor's shape
           for real: api services/output.rs) */
        int hos_output_chosen(void);
        /* (a headset's picture at an eye's shape, narrower than 5:4, takes it at the game's own size too: hos_wide_eye,
           rx_backend.c hos_wide_reported) */
        const int headset = HOS_SETTING_START(headset, 0) != 0;
        /* (the Handheld profile takes the shape: its own frame, the cameras at the shape, as v4.1.0 drew it) */
        const int handheld = HOS_SETTING_START(handheld_profile, 0) != 0;
        if (hos_wide_keeps_16_9(hos_output_chosen(), handheld, headset, want_w, want_h)) {
            hos_log("boot: widescreen: the game's own size keeps its 16:9 (the %s's %.4f is for a chosen size)",
                    e ? "HOS_ASPECT" : "Aspect ratio", (double)want_w / (double)want_h);
            want_w = want_h = 0;
        }
        GameWidePicture picture;
        /* (a headset's picture, the VR Headset row as the run started, may be narrower than 5:4: an eye's shape) */
        if (game_wide_picture(want_w, want_h, hos_output_size(0), hos_output_size(1), headset, &picture)) {
            hos_wide_out = (uint64_t)picture.out_h << 32 | picture.out_w;
            hos_wide_scene = (uint64_t)picture.scene_h << 32 | picture.scene_w;
            hos_wide_ratio = picture.ratio;
            hos_wide_squeeze = picture.squeeze;
            hos_wide_margin = picture.margin;
            hos_aspect_ratio = hos_wide_ratio;
        }
    }
#ifndef A64_MEM_ZERO
    if (!hos_game_is_mkw()) hos_mem_fit_rt_pool(hos_rt_pool_planned(0x13100000ULL));
#endif
    hos_log("boot: image %zu MB at %#llx, %llu MB of memory for the game", n >> 20, IMAGE_BASE,
            (unsigned long long)(hos_total_memory >> 20));
    if (hos_game_module_path()) hos_log("boot: the game module %s", hos_game_module_path());
#ifndef A64_MEM_ZERO
    memory_notice();
#endif
    /* (longshot) the game side (game/game.h, liblongshot_rs.a): the core's engine sites installed, the mods found (the
       profile's mods and profile.json, the system mods: the loader's scan) and their RomFS files published, and the mod runtime's
       step added to the acquire phase (it starts the mods at its first run). After the RomFS index, before the guest's
       first instruction */
    hos_start_mark("host");
    game_init();
    hos_start_mark("game_init");

    const A64Image *im = hos_game_image();   /* (the image's boot constants: gen/image.c, through the module's table) */
    Ctx *c = hos_boot_main_thread(im->main_stack_size);
    uint64_t sp = c->x[31];
    void hos_prof_start(void);
    hos_prof_start();   /* HOS_PROFILE_EVERY=<seconds>, the samplers, HOS_PROFILE=1 */
    hos_slow_stretch_start();   /* (longshot) a slow stretch's log line: what the PC did in it (host/slow_stretch.h) */
    void hos_code_warm_start(void);
    hos_code_warm_start();   /* (longshot) the game's code kept in memory under pressure, HOS_CODE_WARM (host/code_warm.c) */
    void hos_chain_start(void);
    hos_chain_start();  /* HOS_CHAIN=<path> */
    hos_ab_start();     /* (longshot) HOS_AB=<switch>=<value>: an A/B within the run (host/hos_ab.c), before the game's threads */
#ifdef _WIN32
    timeBeginPeriod(1);   /* 1 ms timer resolution: the 60 Hz vsync and the game's frame pacing sleep in short steps */
    no_power_throttling();
    ws_floor();   /* (the game's memory kept in RAM under memory pressure: host/ws_floor.h) */
#endif
    void hos_display_start(void);
    hos_display_start();  /* the game's window; HOS_HEADLESS=1 for none */
    hos_start_mark("display");
    /* nn::init::Start's order (sdk+0xfa060), with rtld's three callbacks done here: f1 only marks rtld initialized,
       f2 is every module's DT_INIT, f3 the DT_FINIs (not needed: we never return from nnMain to unload). */
    call_guest(c, im->entry_init_libc0, sp, "_init_libc0");
    hos_start_mark("libc0");
    c->x[0] = hos_thread_handle(hos_self());   /* the main thread's handle */
    c->x[1] = 0;                               /* program arguments: none (an unmapped address) */
    call_guest_args(c, im->entry_nnosInitialize, sp, "nnosInitialize");
    hos_start_mark("nnos");
    void hos_thread_adopt_guest(HosThread *t);
    hos_thread_adopt_guest(hos_self());
    call_guest(c, im->entry_init_libc1, sp, "_init_libc1");
    hos_start_mark("libc1");
    /* nninitInitializeSdkModule (sdk+0xfa000) only opens the SDK's service clients (sm:, diag, oe, aoc, err, fs,
       pctl) over IPC; the HLE stands in for every one of them, so it is not run. */
    call_guest(c, im->entry_nninitStartup, sp, "nninitStartup");
    hos_start_mark("nninit");
    call_guest(c, im->entry_init_libc2, sp, "_init_libc2");
    hos_start_mark("libc2");
    for (int i = 0; i < im->module_count; i++) {
        char what[64];
        snprintf(what, sizeof what, "%s DT_INIT", im->module_name[i]);
        call_guest(c, im->module_init[i], sp, what);
    }
    hos_start_mark("module_init");   /* (nnMain entered next) */
    call_guest(c, im->entry_nnMain, sp, "nnMain");
    /* (longshot) the game is over: RenHDrum's backends stop and let go of the pads (host/rumble_renhdrum.c) */
    void hos_sdl_vibration_shutdown(void);
    hos_sdl_vibration_shutdown();
    hos_log("nnMain returned");
    void hos_pad_speaker_shutdown(void);   /* (longshot) host/pad_speaker.c */
    hos_pad_speaker_shutdown();
    void hos_crash_clean_end(void);
    hos_crash_clean_end();
    return 0;
}

#ifndef _WIN32
/* (linux) The window belongs on the process's main thread (SDL), so the game runs on a thread of its own, with the
   stack the guest main thread's lifted code needs (the main thread has the system's 8 MB): host/posix/display_sdl.c */
static int game_argc;
static char **game_argv;
static DWORD WINAPI game_thread(void *p) {
    (void)p;
    const UINT result = (UINT)game_main(game_argc, game_argv);
    void hos_crash_clean_end(void);
    hos_crash_clean_end();
    ExitProcess(result);
}
/* (longshot, linux) Room in the drivers' own shader caches for what the preparation builds. The pipelines the notes predict (~43,000
   in the game, vk_draw.cpp predict_run) are built into the driver's disk cache alone, not into longshot_vk_pipelines.bin, which is read in whole
   at every start. NVIDIA's cache holds 1 GiB by default and cleans itself down to that as it is written: a full preparation filled
   it to the limit (1026 MB) and the pipelines it dropped were compiled again in play. Mesa's (RADV, ANV) has the same 1 GiB default.
   Raised for this process only, before anything loads Vulkan; a value the player set (in the environment, or longshot_env.txt through the builder) is kept. Windows: the
   NVIDIA driver takes its size from the control panel's Shader Cache Size alone (no environment variable), for every program;
   the launcher raises it through NVIDIA's driver settings (LongshotLauncher's DriverSettings.RaiseShaderCache), and the game
   reads it for the log and the pipeline cache file's rule (gpu/vk/nvidia_cache_limit.h) */
static void driver_cache_room(void) {
    setenv("__GL_SHADER_DISK_CACHE_SIZE", "10737418240", 0);   /* (10 GiB, bytes) */
    setenv("MESA_SHADER_CACHE_MAX_SIZE", "10G", 0);
#if defined(__APPLE__)
    /* (On by default here: MoltenVK's Metal device with shouldMaximizeConcurrentCompilation. Without it Metal runs 2
       compiler services for the MSL-to-library compiles, nearly all of a warm start's precompile; with it, 12 on an M4 Max.
       What chose the default was one comparison on that M4 Max: a warm start's precompile took 153 s with it and 476 s
       without, with 46% of the CPU idle without it. Its build revisions, its other settings and how many runs it took
       are not recorded here, so it is an indication, not a measurement: compare unset against
       MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION=0 before relying on it. MoltenVK reads its settings once, when it
       is loaded; a value the player set is kept, and 0 keeps it off) */
    setenv("MVK_CONFIG_SHOULD_MAXIMIZE_CONCURRENT_COMPILATION", "1", 0);
#endif
}
#include <errno.h>
#include <sys/stat.h>
/* (longshot, linux) NVIDIA's driver keeps no shader cache at all when __GL_SHADER_DISK_CACHE_PATH names a folder that does not exist:
   it neither creates it nor falls back to ~/.cache/nvidia, and every start compiles every pipeline again (a test of 300 pipelines:
   7.9 ms each at the first start and at the second, against 0.06 ms from the cache; driver 620.70). The folder a player or a
   launcher named is made here, before anything loads Vulkan. Mesa makes its own (MESA_SHADER_CACHE_DIR, parents too). Not needed:
   NVIDIA files the cache by the program's file name alone (bin/longshot), not its folder, bytes or date, nor VkApplicationInfo, so
   an update in place, a folder moved or copied and every Longshot folder on the PC share one cache (a cache of another driver or
   GPU is the driver's to drop) */
static void driver_cache_folder(void) {
    const char *dir = getenv("__GL_SHADER_DISK_CACHE_PATH");
    if (!dir || !*dir || strlen(dir) >= 4096) return;
    char path[4096];
    strcpy(path, dir);
    for (char *p = path + 1;; p++) {   /* (each parent, then the folder itself: mkdir -p) */
        const char c = *p;
        if (c != '/' && c) continue;
        *p = 0;
        if (mkdir(path, 0700) != 0 && errno != EEXIST) {
            fprintf(stderr, "vk: __GL_SHADER_DISK_CACHE_PATH %s: cannot make %s (%s): NVIDIA's driver keeps no shader cache\n", dir,
                    path, strerror(errno));
            return;
        }
        if (!c) {   /* (a file already at that name counts as made for mkdir, but the driver can't use it) */
            struct stat st;
            if (stat(path, &st) != 0 || !S_ISDIR(st.st_mode))
                fprintf(stderr, "vk: __GL_SHADER_DISK_CACHE_PATH %s: cannot make it, a file has that name: NVIDIA's driver keeps no shader cache\n", dir);
            return;
        }
        *p = '/';
    }
}
/* (longshot, linux) RADV_FORCE_VRS_CONFIG_FILE dropped before anything loads Vulkan. The Steam Deck's Game Mode sets it for
   Steam and everything it starts, naming a file it writes the Half Rate Shading rate to (/tmp/radv_vrs.<random>, "1x1" when
   off). When that file exists, RADV forces VRS for the device and puts that into every graphics pipeline's key, so nothing
   built without it is found, in the driver's cache or in ours: measured on a Steam Deck OLED (RADV, Mesa 26.2.0-devel), the
   same install compiled its 32,438 noted pipelines at about 20 a second (25-30 minutes) with the variable naming a file, empty
   or "1x1", and loaded them in 22 s without it or with it naming no file. The preparation (the Builder, a first start from the
   desktop) runs without it, so every start from Game Mode compiled again what it built. Dropped only when it names a file that
   exists, which is when RADV reads it; no other driver reads it. RX_VK_HALF_RATE_SHADING=1 keeps it: Steam's Half Rate Shading
   works for Longshot then (little: RADV leaves a fragment program that reads its position at full rate, and nearly all of
   ours do), and the starts in Game Mode compile their own pipelines. RADV_FORCE_VRS, a rate someone set by hand, is kept.
   The variable is named in LONGSHOT_DRIVER_ENV_SET for the renderer's driver cache line. A restart is a new start by the
   builder, from its environment: dropped again */
static void driver_env_choose(void) {
    const char *file = getenv("RADV_FORCE_VRS_CONFIG_FILE");
    struct stat st;
    if (!file || !*file || stat(file, &st) != 0) return;
    const char *keep = getenv("RX_VK_HALF_RATE_SHADING");
    if (keep && !strcmp(keep, "1")) {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: RADV_FORCE_VRS_CONFIG_FILE kept (RX_VK_HALF_RATE_SHADING=1): Steam's Half Rate Shading reaches the game, "
                 "and RADV gives every graphics pipeline another key than the preparation's, so they are compiled again");
    } else {
        snprintf(driver_env_said, sizeof driver_env_said,
                 "vk: RADV_FORCE_VRS_CONFIG_FILE=%.300s dropped: with it RADV gives every graphics pipeline another key than the "
                 "preparation's and compiles them all again; Steam's Half Rate Shading has no effect on Longshot "
                 "(RX_VK_HALF_RATE_SHADING=1 keeps it)", file);
        unsetenv("RADV_FORCE_VRS_CONFIG_FILE");
        setenv("LONGSHOT_DRIVER_ENV_SET", "RADV_FORCE_VRS_CONFIG_FILE", 1);
    }
    fprintf(stderr, "%s\n", driver_env_said);
}
int main(int argc, char **argv) {
    hos_start_mark("main");   /* (the executable and its libraries loaded: host/start_timeline.h) */
#ifndef __EMSCRIPTEN__
#endif
    {   /* (longshot) --version, --help and `longshot mod` (which points at the builder's mod tools): game/game.h
           game_mod_tool, in Rust: first, so it starts nothing of the game. -1: not the tools' command line, the game starts */
        const int tool = game_mod_tool(argc, argv);
        if (tool >= 0) return tool;
    }
    if (!game_module_first(argc, argv)) return 1;
    if (!started_by_builder()) return 1;   /* (and the builder's channel ends kept from what the game starts) */
    wait_for_debugger();
    hos_start_mark("channel");
#ifdef TRACY_ENABLE
    hos_tracy_start();   /* (LONGSHOT_TRACY: the profiler's client, in the game alone: host/hos_tracy.h) */
#endif
    int hos_display_init(void);
    void hos_display_loop(void);
    hos_game_layout();   /* (the game folder's cache/ and logs/, before anything writes there, --prepare-shaders too: longshot-game's layout.rs) */
    hos_profiling_env();   /* (HOS_PROFILE=1, host/profiling.c: the environment the builder gave, its file's lines in it) */
    {   /* (longshot) the game's test mode's switches (--mod-tests <folder>, or HOS_MOD_TESTS) and --mod-dev, before the
           options file, the sandbox and the mods are looked at (game/game.h game_start_args): -1 goes on, else the run
           did not start and this is its exit code */
        const int code = game_start_args(argc, argv);
        if (code >= 0) return code;
    }
    hos_options_choose();   /* (host/options_path.c) */
#if defined(__APPLE__)
    {   /* (the packaged Vulkan driver, KosmicKrisp or MoltenVK, set in the environment before any thread reads it) */
        void hos_darwin_vulkan_choose_driver(void);
        hos_darwin_vulkan_choose_driver();
        /* (RX_VK_METAL_CACHE_DIR: Metal fixes its shader cache's folder the first time anything in the process uses it, and
           with a window that was before the renderer's thread started (start #35): asked here, before SDL is loaded and makes
           the window, before the Vulkan library and before any other thread) */
        void hos_darwin_metal_cache_ask(void);
        hos_darwin_metal_cache_ask();
    }
#endif
    driver_cache_room();
    driver_cache_folder();
    driver_env_choose();
    game_argc = argc, game_argv = argv;
    int prepare_shaders = 0;
    for (int i = 1; i < argc; i++) {
        if (i == 1 && !strcmp(argv[i], "--prepare-shaders")) prepare_shaders = 1;
        else if (!strcmp(argv[i], "--romfs") || !strcmp(argv[i], "--user") || !strcmp(argv[i], "--compile-shaders") ||
                 hos_settings_arg(argv[i]) == 2) i++;
    }
#ifndef __EMSCRIPTEN__
    // doc: docs/dev/reference/sandbox.md
    /* (longshot) the game's part of the sandbox (host/sandbox_linux.c), every run: the user and save folders taken (the
       builder's choice, its hello's), then the builder's word checked with the kernel, mods' network routed to the
       builder and the seccomp filter added, before SDL, the sound or Vulkan start a thread. The builder confined the
       files before the exec. Not for the builder's preparation, which runs no game. HOS_SANDBOX=strict that cannot
       confine ends the start here */
    if (!prepare_shaders) {
        user_dir_early();
        (void)hos_save_dir_choose();   /* (the save folder: the builder's, its hello's; game_main refuses a refused one) */
        if (hos_sandbox_start(argc, argv) < 0) return 1;
    }
#endif
    /* The builder's preparation worker needs Vulkan, but no SDL display. */
    const int window = prepare_shaders ? 0 : hos_display_init();
    if (window < 0) {
        hos_log_flush();
        return 1;
    }
    HANDLE t = CreateThread(NULL, 64u << 20, game_thread, NULL, 0, NULL);
    if (!t) {
        fprintf(stderr, "cannot start the game's thread\n");
        return 1;
    }
    SetThreadDescription(t, L"Game");
    if (window) hos_display_loop();   /* (does not return: the window's events until the process ends) */
    void hos_display_wait_windowless(HANDLE game);
    hos_display_wait_windowless(t);   /* (no window: the menu's Restart now and Quit, until the game's thread ends) */
#if defined(__APPLE__)
    /* game_main may end only its pthread. Do not run C++ static destructors under the remaining
       threads/GPU work; use the same process teardown as the ordinary game/window exit paths. */
    hos_log_flush();
    void hos_crash_clean_end(void);
    hos_crash_clean_end();
    ExitProcess(0);
#else
    return 0;
#endif
}
#endif
