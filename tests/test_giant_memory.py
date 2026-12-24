"""Behind the game, the giant compiles respect the system's memory, and a lost device on the Mac is said as one (gpu/vk/
precompile_handoff.h Giants::memory and Board::memory, gpu/vk/system_memory.h; vk_draw.cpp compile_board, precompile_run;
vk_replay.cpp device_lost, wait_rec_seq, vk_timeline_wait, SlowWatch, log_slow_frame; MoltenVK's compiler_service only for the
gate).

Run 21 (reports/2026-11-14-device-lost-21.md) left the title from a save with three giant compiles in flight behind the game;
each compiler service compiling giants reached 12.7-15.1 GB, the Mac went to critical memory pressure (1% free, swap +14 GB in
15 s), Metal aborted a command buffer for want of memory and the device was lost. The capture's wait that saw it was logged as
"timed out (done 0)", and the process ended before MoltenVK's own error line was written. It runs:
- tests/giant_memory_test.cpp against the real headers with a fake memory source: behind the game no giant starts while the
  pressure is warning or critical or less than one giant's room is available, the ones in flight finish, the pause and the resume
  said once each; no more in flight than fit beside the game; play's own giant waits while critical only, still ahead of the
  precompile's; every item built once by workers while the memory comes and goes; system_memory.h's decoding and (macOS) this
  Mac's memory;
- a fixture cut from vk_replay.cpp's own wait_rec_seq and vk_timeline_wait with a wait that comes back VK_ERROR_DEVICE_LOST:
  every platform reports the lost device without a timeout line, and only the Mac calls device_lost in the wait;
  an actual timeout is still reported;
- a fixture cut from vk_replay.cpp's own device_lost: on the Mac the system memory said and 200 ms given before the end;
- the source's wiring: the gate on at the hand-off and only under compiler_service, play's wait on the board, the deferral's
  reason, the slow submit and slow frame lines' system memory on the Mac only, and every other platform's text of the waits,
  device_lost and the slow frame line as it was.
No GPU or game. python -I -B tests/test_giant_memory.py --headers <Vulkan-Headers/include> [--cxx clang++] [--arch x86_64]
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]
VK = ROOT / "gpu" / "vk"


def block(text, marker, start=0):
    """From marker to the end of the braces it opens"""
    at = text.index(marker, start)
    end = text.index("{", at) + 1
    depth = 1
    while depth:
        depth += (text[end] == "{") - (text[end] == "}")
        end += 1
    return text[at:end]


def check_source(fails):
    draw = (VK / "vk_draw.cpp").read_text(encoding="utf-8")
    replay = (VK / "vk_replay.cpp").read_text(encoding="utf-8")

    def part(marker, text):   # (a piece the source lacks is a failure said, not a stop: a tree from before shows each)
        try:
            return block(text, marker)
        except ValueError:
            fails.append("the source has no " + marker)
            return ""

    board = part("precompile_handoff::Board& compile_board() {", draw)
    if "if (giant_room()) board.memory(system_memory_read, play_memory_said);" not in board:
        fails.append("compile_board: play's giant compiles do not wait for the memory (Board::memory)")
    if 'precompile_handoff::giant_room_mb(getenv("RX_VK_GIANT_ROOM_MB"), system_memory_read().physical_mb)' not in \
            part("uint64_t giant_room() {", draw):
        fails.append("giant_room: not RX_VK_GIANT_ROOM_MB over physical memory")
    run = part("void precompile_run(void (*progress)(size_t done, size_t total)) {", draw)
    on = "pre->giants->phase(share);   // (behind the game: never every one of the share on a giant compile)\n" \
         "            // (and memory: a giant starts only while it lets one, no more of them at once than fit beside the game)\n" \
         "            pre->giants->memory(giant_room(), system_memory_read, giant_memory_said);"
    if on not in run:
        fails.append("precompile_run: the memory gate not on at the hand-off, with the share")
    elif run.index("if (!pre->hand) {") > run.index(on):
        fails.append("precompile_run: the memory gate on for a driver without compiler_service")
    if "pre->giants->memory(" in run.replace(on, ""):
        fails.append("precompile_run: the memory gate on somewhere else than the hand-off (before the game)")
    behind = part("const auto behind_worker = [pre, total, tag_of, behind_done] {", run)
    if "else if (pre->giants->memory_paused())" not in behind or "else if (pre->giants->limit_now() < pre->giants->limit())" not in \
            behind:
        fails.append("behind_worker: a giant deferred for memory not said as such")
    said = part("void giant_memory_said(const precompile_handoff::MemoryTurn& t) {", draw)
    for needle in ("giant compiles paused for memory (%s;", "giant compiles go on after %.1f s paused for memory (%s)",
                   "as many as fit beside the game (%s;"):
        if needle not in said:
            fails.append("giant_memory_said lacks: " + needle)
    if "play's compile waits while the system's memory pressure is " not in part(
            "void play_memory_said(bool waits, const SystemMemory& m, double waited_s) {", draw):
        fails.append("play_memory_said: play's wait not said")
    header = (VK / "precompile_handoff.h").read_text(encoding="utf-8")
    giants = part("class Giants {", header)
    if "bool may_start() { return !held_ && counted() < limit_ && memory_lets(true); }" not in giants or \
            "if (held_ || running_ || !memory_lets(false) || !slot().alone_go(ticket)) return false;" not in giants:
        fails.append("precompile_handoff.h Giants: a start or a try alone does not ask the memory")
    if "if (s.giant) s.memory_wait_s = memory_wait();" not in part("Span play_begin(uint64_t w, bool heavy = false) {", header):
        fails.append("precompile_handoff.h Board::play_begin: play's giant does not wait for the memory")
    mem = (VK / "system_memory.h").read_text(encoding="utf-8") if (VK / "system_memory.h").exists() else ""
    if 'get("vm.pagesize", &page)' not in mem or '"hw.pagesize"' in mem:
        fails.append("system_memory.h: the page counts not in the kernel's pages (vm.pagesize; hw.pagesize is 4096 under Rosetta)")
    # (the slow submit and slow frame lines: the system memory on the Mac only, every other platform's line as it was)
    slow = part("struct SlowWatch {", replay)
    apple = "#if defined(__APPLE__)\n        // (the Mac: the system's memory then, as run 21's loads went to critical pressure; other " \
            "platforms' line as it was)\n        if (k >= 0 && k < (int)sizeof line) system_memory_suffix(line + k, sizeof line - k);\n#endif"
    if apple not in slow:
        fails.append("SlowWatch: the slow submit line has no system memory on the Mac, or has it elsewhere")
    frame = part("void log_slow_frame() {", replay)
    if "#if defined(__APPLE__)\n        char mem[200] = \"\";\n        system_memory_suffix(mem, sizeof mem);" not in frame or \
            '"%lld uploads%s"' not in frame or "#else\n" not in frame or '"%lld uploads", (long long)presents' not in frame:
        fails.append("log_slow_frame: the slow frame line has no system memory on the Mac, or other platforms' line changed")
    if replay.count("system_memory_suffix(") != 2 or replay.count("system_memory_read(") != 1:
        fails.append("vk_replay.cpp: the system memory read somewhere else than the two slow lines and device_lost")
    # (only the Mac's wait ends the process; the other waits still use their remaining timeout. Keep the recording result
    # for vk_timeline_wait and the Mac-only memory report in device_lost.)
    for needle, what in (
            ('#if defined(__APPLE__)\n#include "system_memory.h"', "system_memory.h included off the Mac"),
            ("#else\n    const VkResult res = vkWaitSemaphores(dev.device, &wi, spent < 250000000ull ? 250000000ull - spent : 0);",
             "vk_timeline_wait's wait changed off the Mac"),
            ("#else\n        res = vkWaitSemaphores(dev.device, &wi, timeout_ns);", "wait_rec_seq's wait changed off the Mac"),
            ("perf_report_final(perf_report::kDeviceLost);", "device_lost: the performance summary not reported once"),
            ("std::call_once(once, [] {\n        perf_report_final(perf_report::kDeviceLost);",
             "device_lost: the report not once as main had it"),
            ("!dev.present_queue_supported ? \"\"\n                  : dev.present_family == dev.queue_family",
             "device_lost: main's message changed")):
        if needle not in replay:
            fails.append("vk_replay.cpp: " + what)
    if "wait_rec_result = res;" not in replay or "wait_rec_result == VK_ERROR_DEVICE_LOST" not in replay:
        fails.append("vk_replay.cpp: a lost recording wait's result no longer kept for vk_timeline_wait")


FIXTURE_WAITS = r"""
#include <vulkan/vulkan_core.h>
#include <atomic>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>
static std::vector<std::string> logs;
static void logf(const char* format, ...) {
    char line[1024];
    va_list a;
    va_start(a, format);
    std::vsnprintf(line, sizeof line, format, a);
    va_end(a);
    logs.emplace_back(line);
}
struct Lost {};
static int lost_calls = 0;
[[noreturn]] void device_lost(const char* = nullptr) {
    lost_calls++;
    throw Lost{};
}
struct Dev { VkDevice device = VK_NULL_HANDLE; } dev;
static VkSemaphore timeline = (VkSemaphore)(uintptr_t)1, rec_timeline = (VkSemaphore)(uintptr_t)2;
static const VkSemaphore& rec_done_semaphore(uint64_t) { return rec_timeline; }   // (async DLSS: no submit went past a held tail)
static VkResult wait_gives = VK_TIMEOUT;
VKAPI_ATTR VkResult VKAPI_CALL vkWaitSemaphores(VkDevice, const VkSemaphoreWaitInfo*, uint64_t) { return wait_gives; }
VKAPI_ATTR VkResult VKAPI_CALL vkGetSemaphoreCounterValue(VkDevice, VkSemaphore, uint64_t* v) {
    *v = 0;   // (MoltenVK 1.4.2 once the device is lost: the value unwritten; 0 here, as completed() read in run 21)
    return wait_gives == VK_ERROR_DEVICE_LOST ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
}
static uint64_t completed() { uint64_t v = 0; vkGetSemaphoreCounterValue(dev.device, timeline, &v); return v; }
enum { FR_VALUE, FR_WAIT };
static uint64_t queue_flush_for(int, uint64_t = 0) { return 0; }
namespace fps_stats { enum { kGpuWait }; }
struct FpsWait { explicit FpsWait(int) {} };
static int fps_gpu_wait_kind() { return 0; }
namespace rec { struct Settled { ~Settled() {} }; }
static bool wait_seq_submitted(uint64_t, uint64_t) { return true; }
static bool by_recording = true;
namespace {
/* TIME_LEFT */
/* PIECES */
}
static void wait_rec_seq(uint64_t seq, uint64_t timeout_ns, int* ok);
namespace {
bool wait_recorded(uint64_t f, uint64_t timeout_ns, int* ok) {
    if (!by_recording) return false;
    wait_rec_seq(f, timeout_ns, ok);
    return true;
}
}
/* TIMELINE_WAIT */
/* REC_SEQ */
static int fails = 0;
static bool said(const char* s) {
    for (const auto& l : logs) if (l.find(s) != std::string::npos) return true;
    return false;
}
static void lost_case(bool recording) {
    logs.clear(), lost_calls = 0, by_recording = recording, wait_gives = VK_ERROR_DEVICE_LOST;
    try { vk_timeline_wait(9646); } catch (const Lost&) {}
    const char* where = recording ? "a wait for recording 9646" : "a capture's wait for write-back 9646";
    std::string line = std::string(where) + " came back VK_ERROR_DEVICE_LOST";
    if (!said(line.c_str())) std::printf("FAIL: %s: not said as a lost device\n", where), fails++;
    if (said("timed out")) std::printf("FAIL: %s: a lost device said as a wait that timed out (done 0)\n", where), fails++;
#if defined(__APPLE__)
    const int expected_lost_calls = 1;
#else
    const int expected_lost_calls = 0;
#endif
    if (lost_calls != expected_lost_calls)
        std::printf("FAIL: %s: device_lost ran %d times (expected %d)\n", where, lost_calls, expected_lost_calls), fails++;
    for (const auto& l : logs) std::printf("  %s\n", l.c_str());
}
int main() {
    lost_case(true);
    lost_case(false);
    logs.clear(), lost_calls = 0, by_recording = true, wait_gives = VK_TIMEOUT;
    vk_timeline_wait(9597);
    if (!said("vk: a capture's wait for write-back 9597 timed out (done 0)") || lost_calls)
        std::printf("FAIL: a wait that timed out not said as before\n"), fails++;
    for (const auto& l : logs) std::printf("  %s\n", l.c_str());
    std::printf(fails ? "%d failed\n" : "waits: every check passed\n", fails);
    return fails ? 1 : 0;
}
"""

FIXTURE_LOST = r"""
#include <atomic>
#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <string>
#include <thread>
#include "lost_advice.h"
#include "system_memory.h"
static std::chrono::steady_clock::time_point t0;
static std::string said;
[[maybe_unused]] static void logf(const char* format, ...) {
    char line[1024];
    va_list a;
    va_start(a, format);
    std::vsnprintf(line, sizeof line, format, a);
    va_end(a);
    said += line, said += "\n";
}
static int reports = 0;
static void checkpoints_report() { reports++; }
namespace perf_report { enum { kDeviceLost }; }
[[maybe_unused]] static void perf_report_final(int) {}
struct Dev { bool present_queue_supported = false; uint32_t present_family = 0, queue_family = 0; } dev;
[[noreturn]] void replay_fatal(const char*) {
    const double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    std::printf("%s", said.c_str());
    std::printf("ended after %.0f ms, %d report(s)\n", ms, reports);
#if defined(__APPLE__)
    const bool ok = ms >= 190 && said.find("vk: device lost: system memory: pressure ") != std::string::npos && reports == 1;
#else
    const bool ok = ms < 100 && said.empty() && reports == 1;
#endif
    std::printf(ok ? "device_lost: every check passed\n" : "FAIL: device_lost\n");
    std::fflush(stdout);
    std::_Exit(ok ? 3 : 1);
}
/* DEVICE_LOST */
int main() {
    t0 = std::chrono::steady_clock::now();
    device_lost(nullptr);
}
"""


def build_run(cxx, arch, run, src, exe, includes, fails, what):
    built = subprocess.run([cxx, *arch, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-pthread", *includes, str(src), "-o",
                            str(exe)], capture_output=True, text=True)
    if built.returncode:
        fails.append(what + " did not build:\n" + (built.stdout + built.stderr)[-3000:])
        return None
    ran = subprocess.run([*run, str(exe)], capture_output=True, text=True, timeout=180)
    print(ran.stdout.strip())
    return ran


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--headers", type=Path, required=True)
    p.add_argument("--cxx", default="clang++")
    p.add_argument("--arch", help="build for this architecture and run under arch(1): x86_64 runs under Rosetta")
    a = p.parse_args()
    fails = []
    check_source(fails)
    arch = ["-arch", a.arch] if a.arch else []
    run = ["/usr/bin/arch", "-" + a.arch] if a.arch else []
    replay = (VK / "vk_replay.cpp").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="giant-memory-") as tmp:
        tmp = Path(tmp)
        ran = build_run(a.cxx, arch, run, ROOT / "tests/giant_memory_test.cpp", tmp / "giant_memory", ["-I" + str(VK)], fails,
                        "the giant memory fixture (gpu/vk/precompile_handoff.h, system_memory.h)")
        if ran is not None and ran.returncode:
            fails.append("the giant memory fixture failed:\n" + (ran.stdout + ran.stderr)[-3000:])
        # (the Mac's line and end of a lost wait, before vk_timeline_wait; a tree from before has neither, and its waits are cut as
        # they are, to show what they did)
        start = replay.find("thread_local VkResult wait_rec_result = VK_SUCCESS;")
        end = replay.find("} // namespace\nuint64_t vk_timeline_completed()")
        pieces = replay[start:end] if 0 <= start < end else ""
        try:
            time_left = block(replay, "uint64_t time_left(uint64_t timeout_ns, uint64_t spent) {")
            waits = FIXTURE_WAITS.replace("/* TIME_LEFT */", time_left) \
                .replace("/* PIECES */", pieces) \
                .replace("/* TIMELINE_WAIT */", block(replay, "void vk_timeline_wait(uint64_t v) {")) \
                .replace("/* REC_SEQ */", block(replay, "static void wait_rec_seq(uint64_t seq, uint64_t timeout_ns, int* ok) {"))
        except ValueError as e:
            fails.append("vk_replay.cpp: the waits could not be cut out (%s)" % e)
            waits = None
        if waits is not None:
            (tmp / "waits.cpp").write_text(waits, encoding="utf-8")
            # (vk_replay.cpp's own `VkSemaphoreWaitInfo wi{VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO};`, as the renderer builds it)
            ran = build_run(a.cxx, arch, run, tmp / "waits.cpp", tmp / "waits",
                            ["-I" + str(a.headers), "-Wno-missing-field-initializers"], fails,
                            "the waits fixture (vk_replay.cpp wait_rec_seq, vk_timeline_wait)")
            if ran is not None and ran.returncode:
                fails.append("the waits fixture failed:\n" + (ran.stdout + ran.stderr)[-3000:])
        lost = FIXTURE_LOST.replace("/* DEVICE_LOST */", block(replay, "[[noreturn]] void device_lost(const char* why) {"))
        (tmp / "lost.cpp").write_text(lost, encoding="utf-8")
        ran = build_run(a.cxx, arch, run, tmp / "lost.cpp", tmp / "lost", ["-I" + str(VK)], fails,
                        "the device_lost fixture (vk_replay.cpp device_lost)")
        if ran is not None and ran.returncode != 3:
            fails.append("the device_lost fixture failed (exit %d):\n%s" % (ran.returncode, (ran.stdout + ran.stderr)[-3000:]))
    if fails:
        raise SystemExit("FAIL:\n" + "\n".join(fails))
    print("PASS: behind the game no giant compile starts while the system's memory is short, none is dropped, play's waits only at "
          "critical pressure; lost waits are reported without a timeout, with the Mac ending the wait there and giving MoltenVK's "
          "line time")


if __name__ == "__main__":
    main()
