// (longshot) What a lost or hung GPU's FATAL line tells the player to do, for each system (vk_replay.cpp device_lost, for
// every reason it ends the game with). On Windows the restart, as the crash window says it (builder/crates/crash facts.rs
// Cause::GpuDriver): after a failure a driver can fail at every start until the PC restarts (AMD's, issues 3906 and 3978).
// On Linux the kernel's log. Nothing on a Mac: a GPU's reset is in neither place there. tests/fatal/lost_advice.cpp.
#pragma once

namespace lost_advice {

enum class Os { Windows, Linux, Other };

#if defined(_WIN32)
inline constexpr Os kHere = Os::Windows;
#elif defined(__linux__)
inline constexpr Os kHere = Os::Linux;
#else
inline constexpr Os kHere = Os::Other;
#endif

/// Appended to the reason, which ends with no full stop, as this does
constexpr const char* text(Os os) {
    switch (os) {
    case Os::Windows:
        return ". Restart your PC and try again: after a failure the graphics driver can keep failing until then";
    case Os::Linux:
        return " (dmesg or journalctl -k around this time names the reset or the fault, an Xid on NVIDIA)";
    case Os::Other: break;
    }
    return "";
}

}   // namespace lost_advice
