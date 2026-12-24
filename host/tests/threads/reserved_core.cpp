// The core hos_reserved_cpus keeps for the replay (host/hos_thread.c): the last core of the fastest kind, wholly inside the
// process's affinity (#522) on Windows' enhanced and legacy paths and Linux's, none on too few cores; the cores of the
// largest L3; Linux cpulists. And the replay thread's placement (vk_replay.cpp): its log says where it really runs.
#include "check.h"
#include "source_text.h"
#include <atomic>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <vector>

// ---- the Win32 calls the cut code makes, over a fake machine ----
typedef unsigned long DWORD;
typedef unsigned short WORD;
typedef unsigned char BYTE;
typedef int BOOL;
typedef uint64_t DWORD_PTR;
typedef void* HANDLE;
enum { RelationProcessorCore = 0, RelationCache = 2, ERROR_INSUFFICIENT_BUFFER = 122, ERROR_INVALID_PARAMETER = 87 };
typedef struct { uint64_t Mask; WORD Group; WORD Reserved[3]; } GROUP_AFFINITY;
typedef struct { BYTE Flags, EfficiencyClass; BYTE Reserved[20]; WORD GroupCount; GROUP_AFFINITY GroupMask[1]; } PROCESSOR_RELATIONSHIP;
typedef struct { BYTE Level, Associativity; WORD LineSize; DWORD CacheSize; int Type; BYTE Reserved[20]; GROUP_AFFINITY GroupMask; } CACHE_RELATIONSHIP;
typedef struct { int Relationship; DWORD Size; union { PROCESSOR_RELATIONSHIP Processor; CACHE_RELATIONSHIP Cache; }; } SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX;
typedef struct { uint64_t ProcessorMask; int Relationship; uint64_t Reserved[2]; } SYSTEM_LOGICAL_PROCESSOR_INFORMATION;
struct Machine {
    int ncores = 0;
    uint64_t core[64] = {};
    unsigned char cls[64] = {};
    int nl3 = 0;
    uint64_t l3[8] = {}, l3size[8] = {};
    bool proc_ok = true;
    uint64_t proc = 0;                // (the process's mask; 0: the call gives 0, as Windows for a process in several groups)
    bool ex_fails = false;            // (GetLogicalProcessorInformationEx fails: the legacy path)
    const char* cpu_core = nullptr;   // (Linux: /sys/devices/cpu_core/cpus)
    const char* reserve = nullptr;    // (HOS_RESERVE_CORE)
    bool steam_deck = false;          // (DMI identity for the Steam Deck no-reserve policy)
    uint64_t thread = 0;              // (the calling thread's affinity)
} M;
static DWORD last_error;
DWORD GetLastError(void) { return last_error; }
HANDLE GetCurrentThread(void) { return (HANDLE)(intptr_t)-2; }
HANDLE GetCurrentProcess(void) { return (HANDLE)(intptr_t)-1; }
static uint64_t all_cpus() { uint64_t a = 0; for (int i = 0; i < M.ncores; i++) a |= M.core[i]; return a; }
BOOL GetProcessAffinityMask(HANDLE, DWORD_PTR* proc, DWORD_PTR* sys) {
    if (!M.proc_ok) return last_error = 5, 0;
    *proc = M.proc, *sys = M.proc ? all_cpus() : 0;
    return 1;
}
BOOL GetThreadGroupAffinity(HANDLE, GROUP_AFFINITY* ga) { std::memset(ga, 0, sizeof *ga), ga->Mask = M.thread; return 1; }
BOOL GetLogicalProcessorInformationEx(int rel, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX* buf, DWORD* len) {
    if (M.ex_fails) return last_error = 1, 0;
    const int n = rel == RelationProcessorCore ? M.ncores : rel == RelationCache ? M.nl3 : 0;
    const DWORD need = (DWORD)(n * sizeof *buf);
    if (!buf || *len < need) return *len = need, last_error = ERROR_INSUFFICIENT_BUFFER, 0;
    std::memset(buf, 0, need);
    for (int i = 0; i < n; i++) {
        buf[i].Relationship = rel, buf[i].Size = sizeof *buf;
        if (rel == RelationProcessorCore)
            buf[i].Processor.EfficiencyClass = M.cls[i], buf[i].Processor.GroupCount = 1, buf[i].Processor.GroupMask[0].Mask = M.core[i];
        else
            buf[i].Cache.Level = 3, buf[i].Cache.CacheSize = (DWORD)M.l3size[i], buf[i].Cache.GroupMask.Mask = M.l3[i];
    }
    *len = need;
    return 1;
}
BOOL GetLogicalProcessorInformation(SYSTEM_LOGICAL_PROCESSOR_INFORMATION* info, DWORD* len) {
    const DWORD need = (DWORD)(M.ncores * sizeof *info);
    if (*len < need) return *len = need, last_error = ERROR_INSUFFICIENT_BUFFER, 0;
    std::memset(info, 0, need);
    for (int i = 0; i < M.ncores; i++) info[i].ProcessorMask = M.core[i], info[i].Relationship = RelationProcessorCore;
    *len = need;
    return 1;
}
DWORD_PTR SetThreadAffinityMask(HANDLE, DWORD_PTR mask) {   // (Windows: within the process's mask, or refused)
    const uint64_t proc = M.proc ? M.proc : all_cpus();
    if (!mask || (mask & ~proc)) return last_error = ERROR_INVALID_PARAMETER, 0;
    const uint64_t prev = M.thread;
    M.thread = mask;
    return prev;
}
DWORD SetThreadIdealProcessor(HANDLE, DWORD) { return 0; }
static const char* fake_getenv(const char* name) {
    if (!std::strcmp(name, "HOS_RESERVE_CORE")) return M.reserve;
    if (!std::strcmp(name, "RX_VK_RT_HOME")) return "0";   // (#838's placement; the default's: rt_pin)
    return nullptr;
}
[[maybe_unused]] static int env_on(const char* n) { const char* e = fake_getenv(n); return e && std::atoi(e) != 0; }
[[maybe_unused]] static int env_on_or(const char* n, int d) { const char* e = fake_getenv(n); return e ? std::atoi(e) != 0 : d; }
#define getenv(n) fake_getenv(n)
static char fake_file;
#define fopen(p, m) (std::strcmp((p), "/sys/devices/cpu_core/cpus") || !M.cpu_core ? (FILE*)nullptr : (FILE*)&fake_file)
#define fgets(s, n, f) (std::snprintf((s), (n), "%s", M.cpu_core), (s))
#define fclose(f) ((void)(f))
static void hos_log(const char*, ...) {}

typedef enum DeckIdentity {
    DECK_ID_UNKNOWN = 0,
    DECK_ID_LCD = 1,
    DECK_ID_OLED = 2
} DeckIdentity;
static inline DeckIdentity deck_identity_read(void) {
    return M.steam_deck ? DECK_ID_LCD : DECK_ID_UNKNOWN;
}

#undef _WIN32
#define _WIN32 1
namespace win {
#include "cut/rc_hos_region.inc"
}
#undef _WIN32
namespace lin {
#include "cut/rc_hos_region.inc"
}
#define _WIN32 1

// ---- vk_replay.cpp: the replay thread's placement (rt_place, rt_pin.h) and ReplayPin ----
#include "gpu/vk/rt_pin.h"
namespace vk {
static std::vector<std::string> lines;
static void logf(const char* fmt, ...) {
    char b[512];
    va_list ap;
    va_start(ap, fmt);
    std::vsnprintf(b, sizeof b, fmt, ap);
    va_end(ap);
    lines.push_back(b);
}
struct Host { uint64_t (*reserved_cpus)(void); };
static uint64_t reserved_now, fastest;
static uint64_t reserved_fake() { return reserved_now; }
static Host host_v = {reserved_fake}, *host = &host_v;
static uint64_t fastest_kind_cpus() { return fastest; }
static bool async_on() { return false; }
static uint64_t replay_pin_mask() { return reserved_now; }
thread_local int replay_pin_depth = 0;
thread_local DWORD_PTR replay_pin_prev = 0;
#include "cut/rc_replay_pin.inc"
;
namespace rt_pin = ::mkwvk::rt_pin;
#include "cut/rc_rt_place.inc"
static void place() {
#include "cut/rc_place.inc"
}
static int count(const char* part) {
    int n = 0;
    for (auto& l : lines) n += l.find(part) != std::string::npos;
    return n;
}
}

// ---- the machines ----
static void eight_smt() {   // (a Ryzen 7 5700X3D: core k is logical processors 2k, 2k+1)
    M = Machine{};
    for (int k = 0; k < 8; k++) M.core[k] = 3ull << (2 * k);
    M.ncores = 8;
}
static void i7_12700k() {   // (8 performance cores with SMT, class 1; 4 efficiency cores, 16-19)
    M = Machine{};
    for (int k = 0; k < 8; k++) M.core[k] = 3ull << (2 * k), M.cls[k] = 1;
    for (int k = 0; k < 4; k++) M.core[8 + k] = 1ull << (16 + k), M.cls[8 + k] = 0;
    M.ncores = 12;
}
static void r9_7950x3d() {   // (with SMT: the 96 MB L3 on cores 0-7, 32 MB on 8-15)
    M = Machine{};
    for (int k = 0; k < 16; k++) M.core[k] = 3ull << (2 * k);
    M.ncores = 16;
    M.nl3 = 2, M.l3[0] = 0xFFFF, M.l3size[0] = 96u << 20, M.l3[1] = 0xFFFF0000, M.l3size[1] = 32u << 20;
}
static void ultra_265kf() {   // (Linux: 20 cores without SMT, the performance ones 0-7 in cpu_core's list)
    M = Machine{};
    for (int k = 0; k < 20; k++) M.core[k] = 1ull << k;
    M.ncores = 20, M.cpu_core = "0-7\n";
}
static uint64_t won(uint64_t proc) { M.proc = proc, M.thread = proc ? proc : all_cpus(); return win::hos_reserved_cpus(); }
static uint64_t lon(uint64_t proc) { M.proc = proc, M.thread = proc ? proc : all_cpus(); return lin::hos_reserved_cpus(); }
static void reserved(uint64_t (*call)(uint64_t), uint64_t proc, uint64_t want) {
    CAPTURE(proc);
    const uint64_t got = call(proc);
    CHECK(got == want);
    CHECK((!proc || !(got & ~proc)));   // (wholly inside the process's mask)
}

TEST_CASE("Steam Deck leaves the replay core in the guest/core pool") {
    const std::string host = read_repo_file("host/hos_thread.c");
    CHECK(src_has(host, "deck_identity_read() != DECK_ID_UNKNOWN"));
    CHECK(src_has(host, "no replay core reserved"));
    CHECK(src_has(host, "HOS_RESERVE_CORE=1 opts in"));
}

TEST_CASE("the reserved core: the last of the fastest kind, inside the process's mask") {
    eight_smt();   // Windows, GetLogicalProcessorInformationEx
    for (const auto& [proc, want] : {std::pair<uint64_t, uint64_t>{0xFFFF, 0xC000}, {0, 0xC000}, {0x0FFF, 0x0C00}, {0x00FF, 0x00C0},
                                     {0x003F, 0}, {0x5555, 0}, {0xFF00, 0xC000}})
        reserved(won, proc, want);
    M.proc_ok = false, reserved(won, 0xFFFF, 0xC000), M.proc_ok = true;   // (the mask not known: as with none)
    i7_12700k();
    for (const auto& [proc, want] : {std::pair<uint64_t, uint64_t>{0xFFFFF, 0xC000}, {0xF0FFF, 0x0C00}, {0xF00FF, 0x00C0}, {0xF003F, 0},
                                     {0xF0000, 0}, {0, 0xC000}})
        reserved(won, proc, want);
    M.proc_ok = false, reserved(won, 0xFFFFF, 0xC000), M.proc_ok = true;
    r9_7950x3d();
    reserved(won, 0xFFFFFFFF, 0);   // (the cache cores split: none)
    reserved(won, 0, 0);
    M.reserve = "1";                // (HOS_RESERVE_CORE=1: the last core; kept to the cache CCD, a core of it)
    reserved(won, 0xFFFFFFFF, 0xC0000000), reserved(won, 0x0000FFFF, 0x0000C000), reserved(won, 0, 0xC0000000);
    M.proc_ok = false, reserved(won, 0xFFFFFFFF, 0xC0000000), M.proc_ok = true;
    eight_smt();   // Windows, the legacy path (hybrid by SMT)
    M.ex_fails = true;
    for (const auto& [proc, want] : {std::pair<uint64_t, uint64_t>{0xFFFF, 0xC000}, {0x0FFF, 0x0C00}, {0x5555, 0}, {0, 0xC000}})
        reserved(won, proc, want);
    M.proc_ok = false, reserved(won, 0xFFFF, 0xC000), M.proc_ok = true;
    i7_12700k();
    M.ex_fails = true;
    for (const auto& [proc, want] : {std::pair<uint64_t, uint64_t>{0xFFFFF, 0xC000}, {0xF0FFF, 0x0C00}, {0, 0xC000}, {0x0FFFF, 0xC000}})
        reserved(won, proc, want);
    M.proc_ok = false, reserved(won, 0xFFFFF, 0xC000), M.proc_ok = true;
    ultra_265kf();   // Linux: /sys/devices/cpu_core/cpus, and the fallback without it
    for (const auto& [proc, want] : {std::pair<uint64_t, uint64_t>{0xFFFFF, 0x80}, {0xFFF3F, 0x20}, {0xFFF00, 0x80000}, {0, 0x80}})
        reserved(lon, proc, want);
    eight_smt();
    reserved(lon, 0xFFFF, 0xC000), reserved(lon, 0x0FFF, 0x0C00), reserved(lon, 0, 0xC000);
}

TEST_CASE("pick_reserved_core over core lists, any processor allowed") {
    struct Kind { int n, per, first; unsigned char cls; };
    const auto pick = [](std::initializer_list<Kind> kinds, uint64_t fast = 0, bool linux_classes = false) {
        uint64_t masks[64];
        unsigned char classes[64];
        int n = 0;
        for (const Kind& k : kinds)
            for (int i = 0; i < k.n; i++, n++) {
                masks[n] = ((1ull << k.per) - 1) << (k.first + i * k.per);
                classes[n] = linux_classes ? (masks[n] & fast) != 0 : k.cls;
            }
        return win::pick_reserved_core(masks, classes, n, ~0ull);
    };
    CHECK(pick({{12, 2, 0, 0}}) == 0xC00000);                 // Ryzen 9 3900X
    CHECK(pick({{6, 2, 0, 0}}) == 0xC00);                     // Ryzen 5 7600X
    CHECK(pick({{8, 1, 0, 0}}) == 0x80);                      // 8 cores without SMT
    CHECK(pick({{4, 2, 0, 0}}) == 0xC0);                      // 4 cores with SMT
    CHECK(pick({{6, 1, 0, 0}}) == 0);                         // 6 cores without SMT
    CHECK(pick({{8, 2, 0, 1}, {4, 1, 16, 0}}) == 0xC000);     // i7-12700K
    CHECK(pick({{8, 2, 0, 1}, {16, 1, 16, 0}}) == 0xC000);    // i9-13900K
    CHECK(pick({{4, 1, 0, 0}, {4, 2, 4, 1}}) == 0xC00);       // efficiency first
    CHECK(pick({{4, 1, 0, 1}, {4, 1, 4, 0}}) == 0x8);         // Lunar Lake
    CHECK(pick({{2, 2, 0, 1}, {8, 1, 4, 0}}) == 0);           // i5-1235U
    CHECK(pick({{2, 2, 0, 1}, {4, 1, 4, 0}}) == 0);           // i3-1215U
    CHECK(pick({{3, 2, 0, 1}, {8, 1, 6, 0}}) == 0);           // 3 fast cores
    CHECK(pick({}) == 0);
    CHECK(pick({{20, 1, 0, 0}}, lin::parse_cpu_list("0-7\n"), true) == 0x80);                  // Core Ultra 7 265KF, Linux
    CHECK(pick({{8, 2, 0, 0}, {4, 1, 16, 0}}, lin::parse_cpu_list("0-15\n"), true) == 0xC000); // i7-12700K, Linux
    CHECK(pick({{2, 2, 0, 0}, {8, 1, 4, 0}}, lin::parse_cpu_list("0-3\n"), true) == 0);        // i5-1235U, Linux
    uint64_t masks[9];
    unsigned char classes[9] = {1, 1, 1, 1, 1, 1, 1, 1, 1};
    for (int i = 0; i < 8; i++) masks[i] = 3ull << (2 * i);
    masks[8] = 0;   // (an empty mask)
    CHECK(win::pick_reserved_core(masks, classes, 9, ~0ull) == 0xC000);
}

TEST_CASE("Linux cpulists, and the cores that share the largest L3") {
    for (const auto& [text, want] : {std::pair<const char*, uint64_t>{"0-7\n", 0xFF}, {"0-11,16-19", 0xF0FFF}, {"3", 0x8}, {"0,2,4-5\n", 0x35},
                                     {"60-70", 0xF000000000000000ull}, {"", 0}, {"x", 0}, {"5-2", 0}, {"1;2", 0}}) {
        CAPTURE(text);
        CHECK(lin::parse_cpu_list(text) == want);
    }
    struct L3 { uint64_t mask, size; int per; };   // (per: logical processors a core, 2 with SMT)
    const auto cache = [](std::initializer_list<L3> l3) {
        uint64_t masks[8], sizes[8], cores[64];
        int n = 0, ncores = 0;
        for (const L3& c : l3) {
            masks[n] = c.mask, sizes[n++] = c.size;
            for (int bit = 0; bit < 64; bit += c.per)
                if (c.mask >> bit & 1) cores[ncores++] = ((1ull << c.per) - 1) << bit;
        }
        return win::pick_cache_cores(masks, sizes, n, cores, ncores);
    };
    const uint64_t MB = 1 << 20;
    CHECK(cache({{0xFF, 96 * MB, 1}, {0xFF00, 32 * MB, 1}}) == 0xFF);                // 9950X3D, SMT off: 8 cores
    CHECK(cache({{0xFFFF, 96 * MB, 2}, {0xFFFF0000, 32 * MB, 2}}) == 0xFFFF);        // 9950X3D / 7950X3D with SMT
    CHECK(cache({{0xFFFF0000, 96 * MB, 2}, {0xFFFF, 32 * MB, 2}}) == 0xFFFF0000);    // (the cache on the second CCD)
    CHECK(cache({{0xFFF, 96 * MB, 2}, {0xFFF000, 32 * MB, 2}}) == 0);                // 7900X3D: 6 cores are too few
    CHECK(cache({{0x3F, 96 * MB, 1}, {0xFC0, 32 * MB, 1}}) == 0);
    CHECK(cache({{0xFF, 16 * MB, 2}, {0xFFFF00, 8 * MB, 2}}) == 0);                  // Ryzen AI 9 HX 370
    CHECK(cache({{0xF, 16 * MB, 1}, {0xFF0, 8 * MB, 1}}) == 0);
    CHECK(cache({{0xFF, 16 * MB, 2}, {0xFF00, 8 * MB, 1}}) == 0);                    // (4 cores on the largest)
    CHECK(cache({{0xFFFF, 32 * MB, 2}, {0xFFFF0000, 32 * MB, 2}}) == 0);             // 7950X: both CCDs alike
    CHECK(cache({{0xFFFF, 96 * MB, 2}}) == 0);                                       // 9800X3D: one L3
    CHECK(cache({{0xFFFFFF, 30 * MB, 1}}) == 0);                                     // Intel hybrid: one L3
    CHECK(cache({}) == 0);
    CHECK(cache({{0xFF, 96 * MB, 1}, {0xFF00, 96 * MB, 1}, {0xFF0000, 32 * MB, 1}}) == 0xFFFF);   // (two of the largest)
    const uint64_t masks[2] = {0xFF, 0xFF00}, sizes[2] = {96 * MB, 32 * MB};
    CHECK(win::pick_cache_cores(masks, sizes, 2, nullptr, 0) == 0);   // (the cores could not be read)
}

TEST_CASE("the replay thread's log says where it really runs") {
    eight_smt();   // a reserved core outside the process's mask: refused, and said so
    M.proc = M.thread = 0x0FFF;
    vk::lines.clear(), vk::reserved_now = 0xC000, vk::fastest = 0xFFFF;
    vk::place();
    CHECK(M.thread == 0x0FFF);
    CHECK(vk::count("runs on logical processors") + vk::count("may run on logical processors") == 0);
    CHECK(vk::count("NOT kept") >= 1);
    M.proc = M.thread = 0xFFFF;   // inside it: pinned, the log's masks the thread's
    vk::lines.clear();
    vk::place();
    CHECK(M.thread == 0xFFFF);
    CHECK(vk::count("runs on logical processors 0xc000") >= 1);
    CHECK(vk::count("may run on logical processors 0xffff") >= 1);
    CHECK(vk::count("NOT kept") == 0);
    eight_smt();   // end to end under 0x0FFF
    vk::reserved_now = won(0x0FFF);
    vk::lines.clear();
    vk::place();
    CHECK(vk::reserved_now == 0x0C00);
    CHECK(M.thread == 0x0FFF);
    CHECK(vk::count("runs on logical processors 0xc00,") >= 1);
    CHECK(vk::count("may run on logical processors 0xfff") >= 1);
    eight_smt();   // ReplayPin: refused, said once and nothing to undo; held, undone after
    M.proc = M.thread = 0x0FFF;
    vk::lines.clear(), vk::reserved_now = 0xC000;
    { vk::ReplayPin a; CHECK(M.thread == 0x0FFF); }
    { vk::ReplayPin b; CHECK(M.thread == 0x0FFF); }
    CHECK(vk::count("NOT kept") == 1);
    vk::lines.clear(), vk::reserved_now = 0x0C00;
    { vk::ReplayPin c; CHECK(M.thread == 0x0C00); }
    CHECK(M.thread == 0x0FFF);
    CHECK(vk::count("NOT kept") == 0);
}
