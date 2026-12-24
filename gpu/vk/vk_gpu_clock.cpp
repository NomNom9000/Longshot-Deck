// (longshot) The GPU's clock on the Steam Deck (vk_gpu_clock.h; why and when: gpu_clock.h).
//
// The device's render node (VK_EXT_physical_device_drm: /dev/dri/renderD<minor>) is opened once more, beside the driver's own
// file, and an amdgpu context is made on it with DRM_IOCTL_AMDGPU_CTX (AMDGPU_CTX_OP_ALLOC_CTX). That context asks for the
// stable power state (AMDGPU_CTX_OP_SET_STABLE_PSTATE), which the driver applies to the whole device. The file stays open
// until the process ends: then the driver frees the context and puts back the level it found (auto), whether the game closed
// or crashed. Nothing is submitted on the context. The level is read from sysfs first (/sys/dev/char/<major>:<minor>/device/
// power_dpm_force_performance_level, readable by every user), so that a level someone chose is left alone. On the Steam Deck
// only (gpu_clock.h measured_deck, checked in the probe), by default (the device policy's gpu_clock_adapt; RX_VK_GPU_CLOCK=0
// leaves the clocks to the driver): elsewhere nothing is opened or read. RX_VK_GPU_CLOCK=adaptive: the same context changes
// the state as gpu_clock.h's Adapt says, on a thread of its own (adapt_start).
#include "vk_gpu_clock.h"

#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <thread>

#ifdef __linux__
#include "deck_clock.h"
#include <dirent.h>
#include <fcntl.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>
#endif

#include "gpu_clock.h"
#include "settings/settings.h"   // (settings_start: gpu_clock)
#include "setting_text.h"
#include "vk_internal.h"

namespace mkwvk {

std::atomic<bool> gpu_clock_adapting{false};

#ifdef __linux__
namespace {

// The amdgpu context ioctl as the kernel's include/uapi/drm/amdgpu_drm.h has it (union drm_amdgpu_ctx, DRM_IOCTL_AMDGPU_CTX),
// written out so that the build needs neither libdrm nor the kernel's headers; gpu/vk/tests/device/gpu_clock.cpp compares it with the
// system's header where there is one
struct CtxIn {
    uint32_t op, flags, ctx_id;
    int32_t priority;
};
union CtxOut {
    struct {
        uint32_t ctx_id, pad;
    } alloc;
    struct {
        uint64_t flags;
        uint32_t hangs, reset_status;
    } state;
    struct {
        uint32_t flags, pad;
    } pstate;
};
union Ctx {
    CtxIn in;
    CtxOut out;
};
static_assert(sizeof(Ctx) == 16, "union drm_amdgpu_ctx is 16 bytes");
constexpr uint32_t kOpAllocCtx = 1;          // (AMDGPU_CTX_OP_ALLOC_CTX)
constexpr uint32_t kOpSetStablePstate = 6;   // (AMDGPU_CTX_OP_SET_STABLE_PSTATE)
// (DRM_IOWR(DRM_COMMAND_BASE + DRM_AMDGPU_CTX, union drm_amdgpu_ctx): DRM_IOCTL_BASE 'd', DRM_COMMAND_BASE 0x40, DRM_AMDGPU_CTX 2)
const unsigned long kIoctlAmdgpuCtx = _IOWR('d', 0x40 + 0x02, Ctx);
// (struct drm_version and DRM_IOCTL_VERSION, DRM_IOWR(0x00, struct drm_version), as the kernel's include/uapi/drm/drm.h has
// them: DRM's own call, which every DRM driver answers with its name. Asked before amdgpu's context, whose number is a
// driver's own (DRM_COMMAND_BASE + 2): another driver's node, such as virtio-gpu's in a virtual machine under RADV's
// native context, may give that number to a call of its own)
struct Version {
    int major, minor, patch;
    size_t name_len;
    char* name;
    size_t date_len;
    char* date;
    size_t desc_len;
    char* desc;
};
const unsigned long kIoctlVersion = _IOWR('d', 0x00, Version);
// (struct drm_amdgpu_info and DRM_IOCTL_AMDGPU_INFO, DRM_IOW(DRM_COMMAND_BASE + DRM_AMDGPU_INFO 5, ...), asked for
// AMDGPU_INFO_DEV_INFO: the answer is struct drm_amdgpu_info_device, of which three fields are read at their offsets in the
// kernel's include/uapi/drm/amdgpu_drm.h, as host/hos_main.c reads ids_flags; the kernel copies as much as fits)
struct Info {
    uint64_t pointer;
    uint32_t size, query;
    uint32_t rest[4];
};
static_assert(sizeof(Info) == 32, "struct drm_amdgpu_info is 32 bytes");
const unsigned long kIoctlAmdgpuInfo = _IOW('d', 0x40 + 0x05, Info);
constexpr uint32_t kInfoDevice = 0x16;                                // (AMDGPU_INFO_DEV_INFO)
constexpr size_t kCusAt = 48, kFlagsAt = 136, kBusAt = 180;           // (cu_active_number, ids_flags, vram_bit_width)
constexpr uint64_t kFusion = 1;                                       // (AMDGPU_IDS_FLAGS_FUSION)

bool read_line(const char* path, char* out, size_t n) {
    FILE* f = fopen(path, "r");
    if (!f) return false;
    const bool ok = fgets(out, (int)n, f) != nullptr;
    fclose(f);
    if (ok) out[strcspn(out, "\r\n")] = 0;
    return ok;
}

// (Adapt's rule: gpu_clock.h Worker) The device as the rule's thread asks it: the level from sysfs, the state on the
// start's context
// (the level's path, /sys/dev/char/<major>:<minor>/device/power_dpm_force_performance_level, and the render node's,
// /dev/dri/renderD<minor>: room for any device numbers, 32 bits each; a path cut short would read no level, ever)
constexpr size_t kLevelPath = 96, kNodePath = 48;
static_assert(kLevelPath >= sizeof "/sys/dev/char/4294967295:4294967295/device/power_dpm_force_performance_level" &&
                  kNodePath >= sizeof "/dev/dri/renderD4294967295",
              "the paths have room for any render node's numbers");

struct DrmIo {
    int fd;
    uint32_t id;
    std::array<char, kLevelPath> path;   // (the level's path, by value: the thread outlives the start's buffer)
    int err = 0;                 // (the refused ioctl's errno, for the log)
    static int64_t now() { return gpu_clock_now(); }
    static int64_t waited() { return gpu_clock_waits.total.load(std::memory_order_relaxed); }
    bool level(char* out, size_t n) const { return read_line(path.data(), out, n); }
    static void begin() {   // (the start's state read back at last: the game's waits sampled from here)
        gpu_clock_adapting.store(true, std::memory_order_relaxed);
        logf("vk: GPU clock: adaptive: the power level reads back the standard state: the rule begins");
    }
    bool set(unsigned state) {
        Ctx q{};
        q.in.op = kOpSetStablePstate, q.in.ctx_id = id, q.in.flags = state;
        if (ioctl(fd, kIoctlAmdgpuCtx, (void*)&q) == 0) return true;
        err = errno;
        return false;
    }
    static void unread(unsigned held) {
        logf("vk: GPU clock: adaptive: the power level could not be read; no change asked (the last asked: the %s state) "
             "until it can be", gpu_clock::name(held));
    }
    static void theirs(const char* level, unsigned held) {
        logf("vk: GPU clock: adaptive ends: the power level is %s, not the %s state it held (set elsewhere, or put back by the "
             "driver, as after a resume): it stays as it is",
             level, gpu_clock::name(held));
    }
    void refused(unsigned want, unsigned held) const {
        logf("vk: GPU clock: adaptive ends: amdgpu refused the %s power state (%s); its level stays %s, the clocks as the driver "
             "left them", gpu_clock::name(want), strerror(err), gpu_clock::name(held));
    }
    static void changed(unsigned want, const gpu_clock::Adapt& a, int changes) {
        if (want == gpu_clock::PEAK)
            logf("vk: GPU clock: adaptive: peak (the last look at the standard state scored %.1f%% waiting for the GPU, each "
                 "tick counted up to %.0f%%; the standard tried again after %.0f s at the soonest), change %d", a.share * 100,
                 gpu_clock::Adapt::kTickCap * 100, a.hold / 1e9, changes);
        else
            logf("vk: GPU clock: adaptive: standard (tried after %.0f s at the peak), change %d", a.held_for / 1e9, changes);
    }
};

// (RX_VK_GPU_CLOCK=adaptive, and Auto on the Deck) The rule's thread (gpu_clock.h Worker): a tick every half second, and a
// change of state asked there, as each takes the driver 5-11 ms (the Deck OLED, 2026-12-07: standard and peak in turn on
// one context), so that no frame of the game waits for it. On a kernel without amdgpu's fix to its context's teardown
// (stable kernels got it in 2026), the context's end gives back auto over a level someone wrote meanwhile, as with a held
// state. The thread lasts as long as the process, as the file does; with no thread to be had, the peak (gpu_clock.h
// no_worker)
void adapt_start(int fd, uint32_t id, const char* path, unsigned start, bool confirm) {
    if (!confirm) gpu_clock_adapting.store(true, std::memory_order_relaxed);   // (confirming: once the level reads back)
    DrmIo io{fd, id, {}};   // (no allocation before the try below: the renderer's new_handler ends the game)
    snprintf(io.path.data(), io.path.size(), "%s", path);
    try {
        std::thread([io, start, confirm]() mutable {
            gpu_clock::Worker<DrmIo> w(io, start, confirm);
            do std::this_thread::sleep_for(std::chrono::milliseconds(500));
            while (w.tick());
            gpu_clock_adapting.store(false, std::memory_order_relaxed);
        }).detach();
    } catch (const std::exception& e) {   // (std::system_error: no thread to be had, at a task limit)
        gpu_clock_adapting.store(false, std::memory_order_relaxed);
        switch (gpu_clock::no_worker(io, start)) {
        case gpu_clock::NoWorker::peak:
            logf("vk: GPU clock: adaptive ends: no thread for it (%s); the peak held instead, as with the render thread", e.what());
            break;
        case gpu_clock::NoWorker::unread:
            logf("vk: GPU clock: adaptive ends: no thread for it (%s); the power level could not be read: nothing more asked "
                 "(the last asked: the standard state)", e.what());
            break;
        case gpu_clock::NoWorker::theirs:
            logf("vk: GPU clock: adaptive ends: no thread for it (%s); the power level is no longer the standard state (set "
                 "elsewhere, or put back by the driver, as after a resume): it stays as it is", e.what());
            break;
        case gpu_clock::NoWorker::refused:
            logf("vk: GPU clock: adaptive ends: no thread for it (%s); amdgpu refused the peak (%s): the clocks as the driver left "
                 "them", e.what(), strerror(io.err));
            break;
        }
    }
}


// The device at its creation, as the system has it (gpu_clock.h start, which says what each is for): the render node
// VK_EXT_physical_device_drm names, its power level's file in sysfs, the node's own file, checked to be that node, and
// amdgpu's context on it, made and asked for the state
struct DrmStart {
    bool drm;   // (VK_EXT_physical_device_drm enabled on the device)
    VkPhysicalDeviceDrmPropertiesEXT props{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT};
    char path[kLevelPath] = "", node_path[kNodePath] = "";
    bool threaded = replay_render_thread_on();
    bool node() {
        if (path[0]) return true;
        if (drm) {
            VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
            p2.pNext = &props;
            vkGetPhysicalDeviceProperties2(dev.physical, &p2);
        }
        if (!props.hasRender) {
            logf(drm ? "vk: GPU clock: the driver's own (the device's render node is not known: its driver reports none)"
                     : "vk: GPU clock: the driver's own (the device's render node is not known: no VK_EXT_physical_device_drm)");
            return false;
        }
        snprintf(path, sizeof path, "/sys/dev/char/%lld:%lld/device/power_dpm_force_performance_level", (long long)props.renderMajor,
                 (long long)props.renderMinor);
        snprintf(node_path, sizeof node_path, "/dev/dri/renderD%lld", (long long)props.renderMinor);
        return true;
    }
    bool level(char* out, size_t n) const { return read_line(path, out, n); }
    bool render_thread() const { return threaded; }   // (vk_internal.h; decided once, from the settings)
    static void own(const gpu_clock::Choice& c, const char* level) {
        logf("vk: GPU clock: the driver's own: %s (the power level: %s)", c.why, level ? level : "not read");
    }
    int open() const {
        const int fd = ::open(node_path, O_RDWR | O_CLOEXEC);
        struct stat st{};
        if (fd < 0 || fstat(fd, &st) != 0 || !S_ISCHR(st.st_mode) ||
            st.st_rdev != makedev((unsigned)props.renderMajor, (unsigned)props.renderMinor)) {
            logf("vk: GPU clock: the driver's own: %s is not usable as the device's render node (%s)", node_path, fd < 0 ? strerror(errno) : "");
            if (fd >= 0) ::close(fd);
            return -1;
        }
        // (the node's driver by name: amdgpu's alone is asked amdgpu's context)
        char name[16] = "";
        Version v{};
        v.name = name, v.name_len = sizeof name - 1;
        if (ioctl(fd, kIoctlVersion, (void*)&v) != 0) {
            logf("vk: GPU clock: the driver's own: %s did not say its driver (%s)", node_path, strerror(errno));
            ::close(fd);
            return -1;
        }
        if (v.name_len != 6 || memcmp(name, "amdgpu", 6) != 0) {
            logf("vk: GPU clock: the driver's own: %s is not amdgpu's node (its driver: %.*s%s)", node_path,
                 (int)std::min(v.name_len, sizeof name - 1), name, v.name_len > sizeof name - 1 ? "..." : "");
            ::close(fd);
            return -1;
        }
        return fd;
    }
    bool context(int fd, uint32_t& id) const {
        Ctx a{};
        a.in.op = kOpAllocCtx;
        if (ioctl(fd, kIoctlAmdgpuCtx, (void*)&a) != 0) {
            logf("vk: GPU clock: the driver's own: no amdgpu context on %s (%s)", node_path, strerror(errno));
            return false;
        }
        CtxOut out;   // (the reply's bytes, copied out: a.in is the member last written here)
        memcpy(&out, &a, sizeof out);
        id = out.alloc.ctx_id;
        return true;
    }
    static bool state(int fd, uint32_t id, unsigned pstate) {
        Ctx a{};
        a.in.op = kOpSetStablePstate, a.in.ctx_id = id, a.in.flags = pstate;
        if (ioctl(fd, kIoctlAmdgpuCtx, (void*)&a) != 0) {
            logf("vk: GPU clock: the driver's own: amdgpu refused the %s power state (%s)", gpu_clock::name(pstate), strerror(errno));
            return false;
        }
        return true;
    }
    static void close(int fd) { ::close(fd); }
    // (the level read back: as asked, not read (the rule's thread reads it first), or another (it does not start))
    gpu_clock::Readback held(const gpu_clock::Choice& c, const char* level) const {
        char now[48] = "";
        if (!read_line(path, now, sizeof now)) now[0] = '\0';   // (a failed read: not read, whatever it left in the buffer)
        if (now[0] && strcmp(now, c.pstate == gpu_clock::PEAK ? "profile_peak" : "profile_standard")) {   // (set between the two)
            logf("vk: GPU clock: amdgpu's %s power state asked (%s), but the power level now reads %s (set elsewhere meanwhile, or "
                 "the driver did not take it): it stays as it is%s", gpu_clock::name(c.pstate), c.why, now,
                 c.adapt ? ", and the rule does not start" : "");
            return gpu_clock::Readback::other;
        }
        // (asked, and the level as amdgpu reads it back: amdgpu's older power management takes some states as asked without
        // setting their clocks)
        logf("vk: GPU clock: amdgpu's %s power state asked while the game runs%s (%s; the power level %s -> %s). RX_VK_GPU_CLOCK=0 "
             "leaves the clocks to the driver", gpu_clock::name(c.pstate),
             !c.adapt ? "" : now[0] ? ", then the peak where the game waits for the GPU"
                                    : ", then the peak where the game waits for the GPU once the level reads back (not read yet)",
             c.why, level ? level : "not read", now[0] ? now : "not read");
        return now[0] ? gpu_clock::Readback::as_asked : gpu_clock::Readback::unread;
    }
    void adapt(int fd, uint32_t id, unsigned pstate, bool confirm) const { adapt_start(fd, id, path, pstate, confirm); }
    // (RX_VK_GPU_CLOCK=adaptive off the Deck: gpu_clock.h Apu) amdgpu's device info on the render node, checked as for
    // the context, the system's batteries and the card's power limit; all of it said, whatever the answer
    bool handheld() const {
        gpu_clock::Apu a;
        const int fd = open();
        if (fd >= 0) {
            unsigned char info[kBusAt + 4] = {};
            Info q{};
            q.pointer = (uintptr_t)info, q.size = sizeof info, q.query = kInfoDevice;
            if (ioctl(fd, kIoctlAmdgpuInfo, (void*)&q) == 0) {
                uint64_t flags;
                memcpy(&flags, info + kFlagsAt, sizeof flags);
                memcpy(&a.cus, info + kCusAt, sizeof a.cus);
                memcpy(&a.bus_bits, info + kBusAt, sizeof a.bus_bits);
                a.read = true, a.fusion = (flags & kFusion) != 0;
            }
            ::close(fd);
        }
        a.battery = battery();
        a.power_uw = power_cap();
        const char* no = gpu_clock::not_handheld(a);
        char bus[24] = "not said", watts[48] = "no power file";
        if (a.bus_bits) snprintf(bus, sizeof bus, "%u bits", a.bus_bits);
        if (a.power_uw >= 0) snprintf(watts, sizeof watts, "%.1f W by default", a.power_uw / 1e6);
        else if (a.power_uw == -2) snprintf(watts, sizeof watts, "unavailable");
        logf("vk: GPU clock: RX_VK_GPU_CLOCK=adaptive off the Steam Deck: %s%s (amdgpu's device info: %s, %u compute units, "
             "memory bus %s; a battery: %s; the power limit: %s)", no ? "not a handheld-class AMD APU: " : "a handheld-class AMD APU",
             no ? no : "", !a.read ? "not read" : a.fusion ? "an APU" : "not an APU", a.cus, bus, a.battery ? "yes" : "no", watts);
        return !no;
    }
    // (a supply's scope file: 1 it says the system's, 0 it says Device or cannot be read (a device going away: its read
    // answers ENODEV) or opened, -1 there is none (ENOENT))
    static int system_scope(const char* path, char* scope, size_t n) {
        FILE* s = fopen(path, "r");
        if (!s) return errno == ENOENT ? -1 : 0;
        const bool read = fgets(scope, (int)n, s) != nullptr;
        fclose(s);
        if (!read) return 0;
        scope[strcspn(scope, "\r\n")] = 0;
        return strcmp(scope, "Device") != 0;
    }
    // (a power supply of type Battery that runs the system: a controller's, a mouse's or a headset's says scope Device.
    // A system battery may have no scope file, as the Deck's has none. A supply being added has its type before its scope,
    // and one being removed may lose its scope first: so with no scope file the supply's power folder must be there, which
    // the kernel makes after a device's attributes and removes before them (drivers/base/core.c device_add, device_del);
    // then the scope is asked again (the supply may have finished being added since), and with still none its type is
    // read again. Every supply is asked until one is the system's: a controller may be listed before the battery.
    // Its limits, as the switch is the player's own choice: a kernel without CONFIG_PM gives no power folder, so a
    // system battery with no scope is refused there (Adaptive stays off: the driver's own); and a controller unplugged
    // and plugged again within the check, at the same path, can still be taken for one (Adaptive on a desktop APU, as
    // asked for))
    static bool battery() {
        DIR* d = opendir("/sys/class/power_supply");
        if (!d) return false;
        bool found = false;
        for (const dirent* e; !found && (e = readdir(d));) {
            if (e->d_name[0] == '.') continue;
            char p[320], q[320], w[320], type[32] = "", scope[32] = "";
            snprintf(p, sizeof p, "/sys/class/power_supply/%s/type", e->d_name);
            if (!read_line(p, type, sizeof type) || strcmp(type, "Battery")) continue;
            snprintf(q, sizeof q, "/sys/class/power_supply/%s/scope", e->d_name);
            int says = system_scope(q, scope, sizeof scope);
            if (says < 0) {
                snprintf(w, sizeof w, "/sys/class/power_supply/%s/power", e->d_name);
                DIR* added = opendir(w);
                if (added) closedir(added);
                says = added ? system_scope(q, scope, sizeof scope) : 0;
                if (says < 0) says = read_line(p, type, sizeof type) && !strcmp(type, "Battery");
            }
            found = says > 0;
        }
        closedir(d);
        return found;
    }
    // (the card's hwmon power1_cap_default, the firmware's limit rather than one a tool set; -1: none, as on every APU
    // but Van Gogh; -2: one there that could not be opened or read, or that is not a number, and none other read, or the
    // hwmon folder there but not listed to its end)
    int64_t power_cap() const {
        char dir[96];
        snprintf(dir, sizeof dir, "/sys/dev/char/%lld:%lld/device/hwmon", (long long)props.renderMajor, (long long)props.renderMinor);
        DIR* d = opendir(dir);
        if (!d) return errno == ENOENT ? -1 : -2;   // (a folder there but not listed, as when refused: unavailable)
        int64_t uw = -1;
        bool there = false;   // (a power file seen but not read as a number, or a listing cut short: unavailable)
        for (const dirent* e; uw < 0 && (errno = 0, e = readdir(d));) {
            if (strncmp(e->d_name, "hwmon", 5)) continue;
            char p[384], text[32] = "";
            snprintf(p, sizeof p, "%s/%s/power1_cap_default", dir, e->d_name);
            char* end = nullptr;
            errno = 0;   // (an empty file's fgets ends at once, errno as it was)
            if (read_line(p, text, sizeof text)) {
                const long long v = strtoll(text, &end, 10);
                if (end != text && *end == 0 && v >= 0) uw = v;
                else there = true;
            } else if (errno != ENOENT) {
                there = true;
            }
        }
        if (uw < 0 && errno) there = true;   // (readdir's end with errno set: the listing failed before a power file)
        closedir(d);
        return uw >= 0 ? uw : there ? -2 : -1;
    }
};

} // namespace

bool gpu_clock_probe(bool drm) {
    if (!drm || dev.props.vendorID != 0x1002) return false;
    // (measured on the Steam Deck only: its own APU as the integrated GPU, by the name its driver reports for it, with
    // no firmware naming another computer. Every other machine keeps the driver's clocks, whatever the saved setting or
    // RX_VK_GPU_CLOCK asks)
    if (dev.props.deviceType != VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU) return false;
    if (!gpu_clock::measured_deck(true, deck_firmware_names_other() != 0, dev.props.deviceName)) return false;
    DrmStart io{drm};
    if (!io.node()) return false;
    const int fd = io.open();
    if (fd < 0) return false;
    io.close(fd);
    return true;
}

void gpu_clock_device_created(bool drm) {
    const VkPhysicalDeviceProperties& p = dev.props;
    gpu_clock::Facts f;
    f.amd = p.vendorID == 0x1002;
    f.deck = gpu_clock::steam_deck(p.deviceName, getenv("SteamDeck"), p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU);
    f.auto_adapt = dev.policy.gpu_clock_adapt;   // (device_policy.h: the Deck's own APU, on Linux)
    // Saved values are independent of menu order. Balanced defaults to peak (2). Maximum is opt-in (5).
    f.env = dev.policy.deck_ultra
                ? "maximum"
                : setting_word(settings_start().gpu_clock, {nullptr, "0", "peak", "standard", "adaptive", "maximum"});
    DrmStart io{drm};
    if (!f.amd || !gpu_clock::deck_apu(p.deviceName) || !gpu_clock::looked_at(f)) {
        gpu_clock::start(io, f);
        return;
    }
    // Resolve the Vulkan node now. The retry owns its paths and thread policy
    // and never looks up a Vulkan device after initialization.
    if (!io.node()) return;
    const bool maximum = f.env && !strcmp(f.env, "maximum") &&
                         p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
    static std::jthread pending;
    char path[96];
    snprintf(path, sizeof path, "/run/user/%lu/longshot-deck-gpu.lock", (unsigned long)getuid());
    const bool scheduled = gpu_clock::after_release(path, pending, [io, f, maximum]() mutable {
        if (maximum) {
            char level[48] = "";
            if (!io.level(level, sizeof level) || strcmp(level, "auto")) {
                logf("vk: GPU clock: manual or unavailable level, it stays");
                return;
            }
            if (gpu_clock::deck_maximum(io.props.renderMajor, io.props.renderMinor)) {
                logf("vk: GPU clock: SteamOS confirmed 1600 MHz");
                return;
            }
            logf("vk: GPU clock: SteamOS manual control unavailable, trying peak");
            // Re-read the level. SteamOS may have changed it while starting the service.
        }
        gpu_clock::start(io, f);
    });
    // A sandbox can deny access to the runtime directory. Skip the SteamOS
    // service and ask the driver only if the level is still automatic.
    if (!scheduled) gpu_clock::start(io, f);
}

#else
bool gpu_clock_probe(bool) { return false; }
void gpu_clock_device_created(bool) {}
#endif

} // namespace mkwvk
