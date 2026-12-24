// The frame generation module's (gpu/vk/settings/framegen.cpp, #1633) that the rest of the menu uses (gpu/vk/settings/).
#pragma once

namespace mkwvk {
/// Whether the Frame generation by row offers DLSS FG (where it cannot, 0 and 2 are FSR 3.1 FG: set_row)
bool framegen_by_dlss_offered();
/// Whether the Frame generation by row offers AMD FSR 4 FG (3)
bool framegen_by_fsr4_offered();
/// Frame generation by with nothing to choose: RX_VK_DLSS_FG=1 or RX_VK_FSR4_FG=1 chooses for the run (row_fixed)
bool framegen_by_fixed();
/// The renderer status's LS_FG_* bits (game/settings_caps.h): NVIDIA Streamline (vk_dlssg.h: it runs, it would start or
/// stop at a restart, the Upscaler keeps it out) and Frame generation's change waiting for a restart where the replay's
/// queue's priority follows it (row_takes_restart)
unsigned framegen_status_bits();
/// What the DLSS FG through row shows (LsRendererStatus.fg_through): vk_dlssg.h dlssg_through_row, a dlssg_rules.h
/// ThroughRow
unsigned framegen_through_row();
} // namespace mkwvk
