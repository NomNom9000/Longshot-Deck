// Frame interpolation (RX_VK_FRAMEGEN=1; off by default): frames made between the game's, from its last two, shown in
// between by a display thread, so a game at 60 fps is shown at 120 (a Fixed multiplier of 3: 180). The WebGPU
// renderer's (gpu/render/rx_framegen.cpp, whose comments explain it), on Vulkan:
//   1. each frame is copied (it may be drawn over next frame) and reduced to quarter-size luma;
//   2. block matching: a vector per 16x16 pixels within +-32 pixels (the framegen_radius setting's quarter texels, default
//      8), then a 3x3 median of them;
//   3. each in-between frame at time t blends the last frame moved back along t and the new one forward along 1 - t.
// Recorded into the present's own recording, after the game's work; the display thread shows the made frames and
// then the game's, evenly over the game's recent frame time, about one frame behind the game. Loading hitches
// (frames over 100 ms apart) are not interpolated.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <deque>
#include <mutex>
#include <thread>
#include <utility>   // (std::exchange: framegen_idle)

#include <cmath>

#include "vk_framegen.h"
#ifdef TRACY_ENABLE
#include "../../host/hos_tracy.h"   // (LONGSHOT_TRACY: the profiler's zones; nothing in any other build)
#endif
#include "framegen_auto.h"   // (longshot: Auto Visual FPS target, overload guard, single-frame hitch suppression)
#include "framegen_idle.h"   // (longshot: when its images are let go, framegen_idle)
#include "framegen_route.h"   // (longshot: maker-routing boundary: caps, scene inputs, HUD-less gates)
#include "framegen_rows.h"   // (longshot: Auto's multiplier by DLSS FG, auto_dlss_multiplier / auto_settle)
#include "vk_antilag.h"   // (AMD Anti-Lag 2: which game frame a set shows, antilag_frame / antilag_present_frame)
#include "vk_dlss.h"   // (NVIDIA DLSS Frame Generation through NGX: dlss_fg_frames)
#include "vk_temporal.h"   // (temporal_scene_now: pause frame generation on 2D menus, movies and loading screens)
#include "vk_reflex.h"   // (NVIDIA Reflex: which game frame a set shows, reflex_frame / reflex_present_frame)
#include "vk_ui.h"   // (ui_modal)
#include "vk_dlssg.h"   // (NVIDIA DLSS Frame Generation through Streamline: this file's frame generation is off while it runs)
#include "vk_fsr3_inputs.h"   // (AMD FSR 3.1 / FSR 4 frame generation's depth and motion)
#include "vk_fsr3fi.h"
#include "vk_headset.h"
#include "vk_fsr4_fg.h"   // (AMD FSR 4 Frame Generation through AMD's FSR API: fsr4_fg_frames)
#include "settings/options.h"
#include "vk_present_rect.h"
#include "vk_gprof.h"
#include "vk_texture.h"
#include "thread_stack.h"

#include "vk_builtin_spv.h"   // (RX_VK_SHADER_DIR)
#include "shaders/fg_copy_comp_spv.h"
#include "shaders/fg_copy_pq_comp_spv.h"
#include "shaders/fg_flow_comp_spv.h"
#include "shaders/fg_flow_untiled_comp_spv.h"
#include "shaders/fg_hud_comp_spv.h"
#include "shaders/fg_hud_pq_comp_spv.h"   // (AMD FSR 3.1's interpolation source with the HUD marked: hud_source)
#include "shaders/fg_hud_fsr4_pq_comp_spv.h"   // (10-bit PQ HUD mask composite over FSR 4 FG frames in Native HDR)
#include "shaders/fg_hud_composite_comp_spv.h"   // (the HUD over FSR 3.1's made frames: fsr3fi_frames)
#include "shaders/fg_hud_composite_rgba8_comp_spv.h"
#include "shaders/fg_hud_layer_comp_spv.h"   // (how see-through the HUD is: hud_source)
#include "shaders/fg_hud_layer_rgba8_comp_spv.h"
#include "shaders/fg_hud_ui_comp_spv.h"   // (the HUD alone, for DLSS-G's UI recomposition: hud_source)
#include "shaders/fg_hudless_pq_comp_spv.h"   // (DLSS-G's HUD-less colour in Native HDR: hudless_pq)
#include "shaders/fg_luma_comp_spv.h"
#include "shaders/fg_median_comp_spv.h"
#include "shaders/fg_scale_comp_spv.h"
#include "shaders/fg_scale_pq_comp_spv.h"   // (fg_scale.comp with FG_SCALE_PQ: an RGB10A2 destination)
#include "shaders/fg_synth_comp_spv.h"
#include "shaders/fg_synth_pq_comp_spv.h"
#include "shaders/hdr_encode_comp_spv.h"
#include "shaders/hdr_nits_comp_spv.h"   // (the HDR pass to linear nits, for the output effects that take them)
#include "shaders/hdr_nits32_comp_spv.h"   // (the same in full floats, for those that ask for them: nitsFormat)
#include "shaders/hdr_pq_comp_spv.h"     // (and their nits to HDR10 after them)
#include "vk_effects.h"   // (the mods' output effects: fx_output_any, fx_output_run)
#ifndef LONGSHOT_ENV_H   // (env_on: the switches' one rule)
#include "longshot_env.h"
#endif
#include "vk_draw.h"   // (extern_guarded_shader_module, extern_guarded_compute)
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

#ifndef CREATE_WAITABLE_TIMER_HIGH_RESOLUTION   // (older Windows SDKs lack it: Windows 10 1803 and later take it)
#define CREATE_WAITABLE_TIMER_HIGH_RESOLUTION 0x00000002
#endif

namespace mkwvk {
int display_refresh_mhz();   // (vk_main.cpp: the window's display, mHz; outside the unnamed namespace, where it is defined)
int64_t gpu_time_ns();       // (vk_replay.cpp: the GPU's time in the timed recordings so far)
extern std::atomic<uint32_t> present_kind;   // (vk_replay.cpp: the frame log's)
extern std::mutex present_image_mu;   // (vk_replay.cpp: one present, or remake of the chain from it, at a time)
namespace {

constexpr int kMaxMult = 8;   // (up to 8x: players asked; the made frames are allocated for the multiplier chosen only)

struct Img {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation alloc = nullptr;
    VkImageView view = VK_NULL_HANDLE;
};
struct OutSet {
    Img frame[kMaxMult];
    VkImage show_image[kMaxMult] = {};   // (what display_main presents: frame[k] for made frames, fg.frames[game_ring] for the game's)
    VkImageView show_view[kMaxMult] = {};
    int game_ring = -1;                  // (index in fg.frames[] referenced by this set while busy, -1 none)
    int made = 0;   // (frame[0..made) are made frames; show_image[made] is the game's)
    bool busy = false;
    // (Auto: frame[0..shown) each at its own time, due[k] (steady clock), game[k] the game's own frame; shown < 0: the
    // fixed multipliers' frames, made + 1 of them. A fixed multiplier's set with made frames has its times on the game's
    // own timeline too, by_time (framegen_record, fixed_dues); display_main shows it at them (fixed_on_timeline; under
    // FIFO one a refresh at most, fifo_slot))
    int shown = -1;
    int64_t due[kMaxMult] = {};
    bool game[kMaxMult] = {};
    bool by_time = false;
    // (by_time: the game's frame time it was made at (smoothed), the time since the game frame before (span), the same two
    // on the render thread's hand-overs (hand_span, hand_frame: pace_feeds), and the GPU's delay its times have
    // (fg.late_ns then): for pace_delay on the display thread. lag_ns: how long after the game's thread presented its game
    // frame the render thread handed it over, -1 not known (fixed_clock), for the log; below_cap: at its hand-over because
    // the game ran below its cap, for the log. hand_due_ns: its game frame's time where its hand-over puts it, when its
    // own came before the hand-over, else 0: for FIFO's catch-up, fifo_catch_up)
    int64_t frame_ns = 0, span_ns = 0, hand_span_ns = 0, hand_frame_ns = 0, extra_ns = 0, lag_ns = -1, hand_due_ns = 0;
    bool below_cap = false;
    uint64_t reflex_id = 0;   // (NVIDIA Reflex: the game frame it was made at, 0 none: its game frame is presented with it)
    uint64_t antilag_id = 0;  // (AMD Anti-Lag 2: the same, its game frame's present stage)
};
struct Job {
    OutSet* set;
    int64_t at;
    uint64_t value;   // (the recording that makes its frames)
    int64_t queued;   // (when framegen_queue handed it to the display thread)
    uint64_t pause_display;   // visit already painted into this set, zero for presenter fallback
};
struct Pipe {
    VkDescriptorSetLayout set = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkPipeline pipe = VK_NULL_HANDLE;
};
// (a fixed multiplier's sets on the game's timeline, fixed_clock: the last game frame's present known (game), the
// render thread's lag after the presents, smoothed (lag), the set before's place (at), and the game's frame time there,
// smoothed (frame), how long the game's thread was held in its presents, smoothed (wait), and whether that puts the
// sets at their hand-over (held: below the game's cap))
struct FixedClock {
    int64_t game = 0, lag = 0, at = 0, frame = 0, wait = 0;
    bool held = false;
};
// (a set's place there: the set before's (before) and its own (at), the lag it was handed over at (-1: its present's time
// not known, or the game below its cap: at is the hand-over's), and whether it gets its times (timed))
struct ClockPlace {
    int64_t before = 0, at = 0, lag = -1;
    bool timed = false;
};

struct State {
    bool init = false;
    std::atomic<bool> failed{false};   // also read by Reflex's game-thread eligibility check
    uint32_t w = 0, h = 0;
    Pipe copy, luma, flow, median, synth;
    Pipe copy_pq, synth_pq, hud_fsr4_pq;
    bool pq_failed = false, hud_fsr4_pq_failed = false;
    VkFormat color_format = VK_FORMAT_UNDEFINED;
    VkSampler nearest = VK_NULL_HANDLE, linear = VK_NULL_HANDLE;
    static constexpr int kFrameRing = 4;   // (<= 2 other busy sets + 1 prev_ring = <= 3 pinned; 4th slot always free)
    Img frames[kFrameRing], lumas[2], flows[2];
    int frame_ring = 0;   // (allocated count in frames[]: kFrameRing for zero-copy, 2 for Auto copy fallback)
    OutSet sets[3];   // (one shown, one waiting its place on the line, one being made: the pacer never holds the game back)
    int cur = 0, prev_ring = -1, next_set = 0;
    bool have_prev = false;
    int64_t last_at = 0;
    std::mutex mu;
    std::condition_variable cv;
    std::deque<Job> jobs;
    bool thread_started = false;
    OutSet* recorded = nullptr;   // (the set the last framegen_record filled, for framegen_queue)
    int64_t recorded_at = 0;
    int mult = 0;   // (the multiplier the sets' frames were made for)
    bool auto_slots = false;   // (Auto may show mult made frames with 0 game frames; Fixed needs only mult - 1)
    int64_t game_ns = 0;     // (Auto: the game's frame time, smoothed: the delay its frames are shown at)
    FixedClock clock;   // (a fixed multiplier's sets' places on the game's timeline, fixed_clock)
    int64_t slot_next = 0;   // (Auto: the display's next refresh to be given a frame, on the game's timeline)
    int fsr4_auto_streak = 0;   // (Auto: consecutive true 2:1 midpoint frames before entering FSR 4 FG)
    // (a fixed multiplier's sets on the game's timeline: the delay past their lead (pace_lead) that the GPU asks for,
    // pace_delay. The display thread writes it, framegen_record reads it)
    std::atomic<int64_t> late_ns{0};
} fg;

// Used only by present_image, whose lock serializes direct and interpolated presents.
struct ScaleState {
    bool init = false, failed = false;
    Pipe pipe;
    Pipe pipe_pq;           // (fg_scale_pq, for the game's own HDR10 picture: framegen_scale's pq; made at its first use)
    bool pq_tried = false;
    VkSampler linear = VK_NULL_HANDLE;
    Img cropped, scaled, small;   // (small: the picture at 1/8, for ultrawide's blurred menu sides)
    uint32_t cropped_w = 0, cropped_h = 0, scaled_w = 0, scaled_h = 0, small_w = 0, small_h = 0;
    bool pq = false;        // (the images above are RGB10A2, for pq, else RGBA8)
    VkImageView output_view = VK_NULL_HANDLE;   // the final scaled image or the output effects', also read by HDR expansion
} scale;

struct HdrState {   // (longshot) the HDR10 pass (framegen_hdr)
    bool init = false, failed = false;
    Pipe pipe;
    Img out;
    uint32_t w = 0, h = 0;
    // (the output effects that take nits: the picture graded into linear nits first, then their image encoded to HDR10)
    bool nits_tried = false;
    Pipe nits_pipe, nits32_pipe, pq_pipe;
    Img nits;
    uint32_t nits_w = 0, nits_h = 0;
    VkFormat nits_format = VK_FORMAT_UNDEFINED;
} hdr;

int64_t now_ns() {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

// (longshot) Frame generation's Auto (the menu's 1): a frame for each refresh of the display, no more. Each game frame
// is given the display's refreshes that fall between it and the game's frame before (on the game's own timeline, a
// refresh period apart), and each of them a frame made at its place between the two: 45 fps on a 60 Hz display makes one
// frame for every three of the game's (3 of 4 shown are made, at 3/4, 1/2, 1/4), on 120 Hz two or three a frame; at
// 60 fps on 60 Hz none (a refresh near a game frame shows it), and faster than the display a game frame may be given no refresh and is not shown. Shown one
// game frame time later, each at its refresh's time. The sets' frames are made once for the most a game frame may be
// given (the refresh over 30 fps, 2 to 4). An unknown refresh counts as 60 Hz.
int auto_cap() {
    return mkwvk::framegen_auto::target_cap(display_refresh_mhz(), 0);
}
int multiplier() {   // (the Insert menu's, as it runs: framegen_now; 1 Auto (its most); the game's frames alone at 0)
    const int framegen = framegen_now();
    return framegen == 1 ? auto_cap() : std::clamp(framegen, 1, kMaxMult);
}
/// Auto: the display's refreshes in the game frame's interval (last, now], next the first not given a frame yet (moved
/// past them). Each one's place between the two game frames in t (1: this one) and its time in at; most of them at the
/// most, those past it skipped. A timeline outside the interval (the first frame, a hitch) starts again at now.
int auto_slots(int64_t last, int64_t now, int64_t period, int64_t& next, float* t, int64_t* at, int most) {
    if (now <= last || period <= 0) return 0;
    if (next <= last || next > now + period) next = now;
    int n = 0;
    for (; next <= now; next += period)
        if (n < most) t[n] = (float)(next - last) / (float)(now - last), at[n++] = next;
    // A refresh within a quarter period of the game's frame shows that frame itself: at the game's rate the frames come
    // a little early or late (jitter), and without this nearly every refresh got a made frame at t near 1 and some game
    // frames none (their neighbour two). The timeline is pulled an eighth of the way to the frame, so that a game at the
    // display's rate (or a whole fraction of it) stays on it while the two clocks drift apart, and other rates hardly
    // change how many frames the display is given
    const int64_t snap = period / 4;   // (not "near": windows.h defines it empty)
    if (next - now < snap) {
        n = std::min(n + 1, most);
        t[n - 1] = 1.0f, at[n - 1] = now, next += period + (now - next) / 8;
    } else if (n > 0 && now - (next - period) < snap) {
        t[n - 1] = 1.0f, at[n - 1] = now, next += (now - (next - period)) / 8;
    }
    return n;
}

/// (longshot) A fixed multiplier's set on the game's own timeline: of its made + 1 frames, frame k is shown at its place
/// between the game's frame before (last) and this one (now), (k + 1) / (made + 1) of the way, delay later (pace_lead and
/// pace_delay's). Shown evenly apart, the smoothed frame time over made + 1, the motion sped up and slowed down by as much
/// as the game's frame times vary: 15.5 to 22 ms at ~55 fps (RTX 5090, 5120x2160, DLSS Frame Gen 3x, V-Sync Off) gave
/// every set the same ~6.3 ms a frame, a stutter with the frames evenly apart. On the game's timeline each frame moves as
/// far as its time.
void fixed_dues(int64_t last, int64_t now, int made, int64_t delay, int64_t* due) {
    for (int k = 0; k <= made; k++) due[k] = last + (now - last) * (k + 1) / (made + 1) + delay;
}

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 2: the game's timeline is its presents)
/// (longshot) Where a fixed multiplier's set is on the game's timeline (fixed_dues): when the game's thread presented its
/// game frame (game_at, vk_replay.cpp present), the render thread's lag after the presents later, smoothed over 16 sets
/// (c.lag); not when the render thread handed it over (now, framegen_record). The hand-over comes after the main thread's
/// signal and the frame's replay: 4.5 ms after the present at the median, its intervals 1.1 to 1.2 ms apart (sd) where the
/// presents' were 0.27 ms (RTX 4090, DLSS Frame Gen 2x at 60 fps, FIFO, 240 Hz VRR), and the screen followed the
/// hand-overs (the game frames' intervals on it against theirs: slope 0.93 to 0.98, r 0.92 to 0.94; against the
/// presents', r 0.24). So the presents give the intervals and the smoothed lag the phase: the set's frames are made after
/// its hand-over, and the GPU's delay (pace_delay) then takes up only how much the lag varies, not the lag itself (placed
/// at the presents, a lag near a game frame, GPU-bound or near 100 fps, held the delay at its most, a game frame, and
/// the frames went out late, as they came). A present not known (0: a present made without its time, which vk_replay.cpp's
/// present gives every one it makes, queued or on the game's thread; not after the last one known, after now or more than
/// 100 ms before it): now, the lag kept, so the next set is on the presents again (now
/// is about where they put it). A hitch (the hand-over over 100 ms after the one before) takes the lag again. The set
/// gets its times (timed) after a place, not after a hitch and at most 100 ms after it (two places far apart on either
/// timeline: nothing to place it between), and only then is the frame time smoothed, as framegen_record's game_ns on the
/// hand-overs. Only while the game runs at its cap: below it its thread waits in its present (wait: from game_at until
/// its job is in vk_replay.cpp's queue, the main thread's signal that the frame's data is written, then the room
/// there), so each present comes its own work after the one before let it go, and sets placed on them took in how both
/// vary (RTX 4090 under a GPU load at 33 to 50 fps: 436 to 599 presents of 600 waited 7 to 21 ms each for the signal;
/// on one scene at about 50 fps the GPU's delay reached a game frame 10.6 times a log window on the presents, against
/// 0.5 at the hand-over, that run first; at the cap 4 to 47 waited for it, 0.1 to 0.2 ms). How long it waited, each
/// taken to 2 ms at most, is smoothed over the known presents (c.wait): over 1 ms the set is at its hand-over (c.held),
/// until it is under 0.5 ms; the lag is then taken again, so the first set on the presents is at its hand-over too. A
/// 30 ms wait once a second (a load) raises it to 0.13 ms.
/// RX_VK_FG_GAME_CLOCK=0 (env_off): now, as before, no wait taken
ClockPlace fixed_clock(FixedClock& c, int64_t game_at, int64_t wait, int64_t now, bool hitch, bool env_off) {
    ClockPlace p{c.at, now, -1, false};
    if (!env_off && game_at > 0 && game_at > c.game && game_at <= now && now - game_at <= 100000000) {
        c.wait += (std::clamp<int64_t>(wait, 0, 2000000) - c.wait) / 16;
        if (c.wait > 1000000) c.held = true;
        else if (c.wait < 500000) c.held = false;
        c.game = game_at;
        if (c.held) {
            c.lag = 0;   // (taken again on the presents: the first set there is at its hand-over)
        } else {
            const int64_t lag = now - game_at;
            c.lag = c.lag && !hitch ? (c.lag * 15 + lag) / 16 : lag;
            p.at = game_at + c.lag;
            p.lag = lag;
        }
    }
    p.timed = p.before && !hitch && p.at > p.before && p.at - p.before <= 100000000;
    if (p.timed) c.frame = c.frame ? (c.frame * 7 + (p.at - p.before)) / 8 : p.at - p.before;
    c.at = p.at;
    return p;
}

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 3: not from a long game frame, on either timeline)
/// (longshot) Whether a fixed multiplier's set feeds the GPU's delay back (pace_delay): not after a long game frame, over
/// 1.5 smoothed ones, on the game's timeline (span, frame: its first frame's time came early by the difference, which is
/// not the GPU's) nor in the render thread's hand-overs (hand_span, hand_frame: a set handed over that late came late by
/// more than the smoothed lag follows, which is not the GPU's either). With RX_VK_FG_GAME_CLOCK=0 the two are the same
bool pace_feeds(int64_t span, int64_t frame, int64_t hand_span, int64_t hand_frame) {
    return span * 2 <= frame * 3 && hand_span * 2 <= hand_frame * 3;
}

/// (longshot) A fixed multiplier's set's delay before the GPU's (pace_delay): its made frames come from the game frame that
/// came at now, so none of them can be shown before it. Delayed by made / (made + 1) of the game's frame time (frame), the
/// set's first frame is due at now when the game frame came a frame time after the one before (earlier after a longer
/// one), and its game frame that much later, where the next set's first one follows
int64_t pace_lead(int64_t frame, int made) { return made > 0 ? frame * made / (made + 1) : 0; }

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 3: the GPU's delay from sets taken as they came)
/// (longshot) The GPU's delay that a fixed multiplier's sets are shown at past their lead (fg.late_ns), from what the last
/// set needed: its own delay (extra_ns) and how late (negative: early) its first frame could be shown against its time,
/// and a millisecond to spare. The set's frames are done with the game frame's GPU work, so shown at times that did not
/// wait for it, they came past them and went out at once. Up by half of what is missing, down by a sixteenth of what is
/// left over; at most a game frame (the three sets: one shown, the next taken, one being made). A hitch (a need past four
/// game frames) is not the GPU's pace and leaves it as it was
int64_t pace_delay(int64_t extra, int64_t need, int64_t frame) {
    if (frame <= 0 || need > 4 * frame) return extra;
    extra += need > extra ? (need - extra) / 2 : (need - extra) / 16;
    return std::clamp<int64_t>(extra, 0, frame);
}

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 2: sets on the game's timeline, any mode)
/// (longshot) Whether display_main shows a fixed multiplier's set at its times on the game's timeline (by_time): whatever
/// Frame pacing says and whatever the swapchain's mode. Where it does not wait for a refresh (immediate: V-Sync Off;
/// mailbox), shown as they came, a set's frames went out within a millisecond, the made frames hardly on the screen, and
/// DLSS Frame Gen 3x at V-Sync Off looked like the game's own frame rate (RTX 5090, 165 Hz with G-Sync). Under FIFO (V-Sync
/// On, and Auto with DLSS Frame Gen) a VRR display shows each present when it comes, one a refresh at most: shown as they
/// came, a set's frames were a refresh apart and its last one stayed until the next set came (3x at 60 fps on a 240 Hz
/// G-Sync display: 4.2, 4.2 and 8.3 ms), and with Frame pacing On a set that came late went out at once and the frames
/// after it a step apart from there (RTX 5070 Ti: 3x uneven, Auto even). RX_VK_FG_TIMELINE=0 (env_off): never, as before
bool fixed_on_timeline(bool by_time, bool env_off) { return by_time && !env_off; }

/// (longshot) Under FIFO, when a frame of a set on the game's timeline is presented: at its due time, but not sooner than a
/// refresh (refresh; 0: not known) after the time the frame before was given (slot; 0: none yet). The screen shows one a
/// refresh at most, and frames presented sooner (the game's rate times the multiplier at or past the display's; a set's
/// frames due together after it came late) waited in the swapchain, the next set's copies waiting for its images. The
/// times a refresh apart from the last one given, as Auto's slots, not from when the thread presented it: a wake up to a
/// millisecond late is not added to every frame (display_main makes a present later than that the next one's slot). A
/// slot past by more than half a refresh (the thread held up) gives now: the frame goes at once, as display_main does with
/// any time already past
int64_t fifo_slot(int64_t due, int64_t slot, int64_t refresh, int64_t now) {
    if (slot <= 0 || refresh <= 0) return due;
    const int64_t next = slot + refresh;
    return std::max(due, next < now - refresh / 2 ? now : next);
}

/// (longshot) The set's frame shown k-th (0-based) when `shown` of its `frames` are shown: the frames at the even steps
/// k + 1 of shown across the set, rounded, so the frames left out are spread over it and the picture moves in even steps
/// (6x with 3 shown: the 2nd, 4th and 6th; left out at the front the picture moved 4/6, 1/6 and 1/6 of a game frame). The
/// last is always the set's last frame, the game's; all shown: frame k
int fifo_pick(int frames, int shown, int k) {
    return ((k + 1) * frames * 2 + shown) / (2 * shown) - 1;
}

/// (longshot) The time RX_VK_FG_GAME_CLOCK=0's hand-over gives a fixed set's game frame, for a set on the game's presents
/// (fixed_clock) whose game frame is due (game_due) before the hand-over (now): its due time and how far its place is
/// behind the hand-over. 0 otherwise: a game frame due after the hand-over has its own time to be held to, and at the
/// hand-over itself it is due a lead and the GPU's delay later, never before. fifo_catch_up holds the game frame to the
/// later of its own time and this one
int64_t fixed_hand_due(int64_t game_due, int64_t place_at, int64_t now) {
    return game_due < now ? game_due + (now - place_at) : 0;
}

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 6: under FIFO the made frames do not queue)
/// (longshot) FIFO's catch-up (display_main's take): how many made frames a fixed multiplier's set on the game's timeline
/// leaves out, spread over it (fifo_pick). The frames shown go a refresh apart at the least (fifo_slot), the first a
/// refresh after each of the set before's frames still to show (left, the first of them at slot; 0: all shown, slot the
/// last one's): the most kept so that the set's game frame, its last (due[made]), is shown no more than a refresh after
/// its own time. None while the game's frames times the multiplier stay under the refresh; past it as many as the
/// refresh has no room for (3x at 60 game frames a second on 165 Hz: one every few sets), unless something holds the
/// game back (RX_VK_FG_FIFO_CAP: vk_reflex.cpp fifo_min_interval_us). At most made - 1: a made frame and the game's
/// stay, as one frame alone is not presented ahead and would leave the timeline (present_ahead_wanted); so 2x (one made
/// frame) keeps it. No slot or refresh yet: 0. Without it the frames queue: 6x at 165 Hz held the game to 27.5 frames a
/// second and showed each game frame 138 ms after its hand-over. The game frame's time is hand_due where that is later
/// (0: none): a set on the game's presents (fixed_clock) whose game frame was due before the render thread handed it
/// over (its lag past the smoothed one by more than the set's lead and the GPU's delay) is held to where its hand-over
/// puts it (framegen_record; RX_VK_FG_GAME_CLOCK=0's time). Its frames cannot be shown sooner whatever the refresh, and
/// from a time already past no frames a refresh apart fit: all its made frames but one were left out and the game
/// frame went late anyway (3x and 4x on 240 Hz, a present held 50 ms in the replay, hold_ms)
int fifo_catch_up(int made, const int64_t* due, int64_t slot, int left, int64_t refresh, int64_t now, int64_t hand_due) {
    if (made < 2 || slot <= 0 || refresh <= 0) return 0;
    const int64_t own = std::max(due[made], hand_due);
    int64_t next = slot + std::max(left, 1) * refresh;
    if (next < now - refresh / 2) next = now;   // (as fifo_slot: a line fallen behind starts again from now)
    for (int shown = made + 1; shown > 2; shown--) {
        // (the frames picked, each at its slot as fifo_slot gives them: the first at next or its own time)
        int64_t at = std::max(due[fifo_pick(made + 1, shown, 0)], next);
        for (int k = 1; k < shown; k++) at = std::max(due[fifo_pick(made + 1, shown, k)], at + refresh);
        if (at - own <= refresh) return made + 1 - shown;
    }
    return made - 1;
}

void drop_pipe(Pipe& p) {
    if (p.pipe) vkDestroyPipeline(dev.device, p.pipe, nullptr);
    if (p.layout) vkDestroyPipelineLayout(dev.device, p.layout, nullptr);
    if (p.set) vkDestroyDescriptorSetLayout(dev.device, p.set, nullptr);
    p = {};
}

/// A compute pipeline over bindings of these types (push descriptors), push constants of push bytes
bool make_pipe(Pipe& p, const uint32_t* code, size_t bytes, std::initializer_list<VkDescriptorType> types, uint32_t push,
               const VkSpecializationInfo* spec = nullptr) {
    Pipe made;
    const auto undo = [&] { drop_pipe(made); return false; };
    std::vector<VkDescriptorSetLayoutBinding> b;
    for (VkDescriptorType t : types) b.push_back({(uint32_t)b.size(), t, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr});
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = (uint32_t)b.size();
    li.pBindings = b.data();
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &made.set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, std::max(push, 4u)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1;
    pi.pSetLayouts = &made.set;
    pi.pushConstantRangeCount = push ? 1 : 0;
    pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &made.layout) != VK_SUCCESS) {
        made.layout = VK_NULL_HANDLE;
        return undo();
    }
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = bytes;
    mi.pCode = code;
    VkShaderModule m = VK_NULL_HANDLE;
    VkResult r;
    {
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, &m) != VK_SUCCESS) return undo();
        VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
        ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        ci.stage.module = m;
        ci.stage.pName = "main";
        ci.stage.pSpecializationInfo = spec;
        ci.layout = made.layout;
        r = extern_guarded_compute(VK_NULL_HANDLE, &ci, &made.pipe);
    }
    vkDestroyShaderModule(dev.device, m, nullptr);
    if (r != VK_SUCCESS) return undo();
    p = made;
    return true;
}

// The optional interpolation is disabled after setup fails: retain none of its unused setup objects.
void drop_setup() {
    for (Pipe* p : {&fg.copy, &fg.luma, &fg.flow, &fg.median, &fg.synth, &fg.copy_pq, &fg.synth_pq, &fg.hud_fsr4_pq}) drop_pipe(*p);
    if (fg.nearest) vkDestroySampler(dev.device, fg.nearest, nullptr);
    if (fg.linear) vkDestroySampler(dev.device, fg.linear, nullptr);
    fg.nearest = fg.linear = VK_NULL_HANDLE;
}

/// Shared memory bytes needed by fg_flow.comp for block-matching search radius r.
constexpr uint32_t flow_lds_bytes(int r) {
    const uint32_t la = 36u, lb = la + 2u * (uint32_t)r;
    return (la * la + lb * lb) * 4u;
}

/// Whether fg_flow.comp's LDS tiles fit max_shared_bytes for search radius r (Vulkan 1.0 guarantees >= 16384 B, which fits
/// the default R=8 at 16000 B; R=9..16 need 16848..23680 B and fall back to fg_flow_untiled_comp on 16 KB devices).
constexpr bool flow_tiled_fits(int r, uint32_t max_shared_bytes) {
    return !max_shared_bytes || flow_lds_bytes(r) <= max_shared_bytes;
}

bool init() {
    if (fg.init) return !fg.failed;
    fg.init = true;
    fg.failed = true;
    const auto undo = [] { drop_setup(); return false; };
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const int radius = settings_start().framegen_radius > 0 ? std::min(settings_start().framegen_radius, 16) : 8;   // (0 Auto)
    const bool flow_tiled = flow_tiled_fits(radius, dev.props.limits.maxComputeSharedMemorySize);
    if (!flow_tiled)
        logf("vk: frame interpolation: flow search radius %d needs %u B shared memory (limit %u B), using untiled search",
             radius, flow_lds_bytes(radius), dev.props.limits.maxComputeSharedMemorySize);
    const VkSpecializationMapEntry me{0, 0, 4};
    const VkSpecializationInfo spec{1, &me, 4, &radius};
    if (!make_pipe(fg.copy, BUILTIN_SPV_ARGS(FG_COPY_COMP_SPV), {S, I}, 16) ||
        !make_pipe(fg.luma, BUILTIN_SPV_ARGS(FG_LUMA_COMP_SPV), {S, I}, 0) ||
        !(flow_tiled ? make_pipe(fg.flow, BUILTIN_SPV_ARGS(FG_FLOW_COMP_SPV), {S, S, I}, 0, &spec)
                     : make_pipe(fg.flow, BUILTIN_SPV_ARGS(FG_FLOW_UNTILED_COMP_SPV), {S, S, I}, 0, &spec)) ||
        !make_pipe(fg.median, BUILTIN_SPV_ARGS(FG_MEDIAN_COMP_SPV), {S, I}, 0) ||
        !make_pipe(fg.synth, BUILTIN_SPV_ARGS(FG_SYNTH_COMP_SPV), {S, S, S, I}, 4))
        return undo();
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    si.maxLod = 0.25f;
    if (vkCreateSampler(dev.device, &si, nullptr, &fg.nearest) != VK_SUCCESS) {
        fg.nearest = VK_NULL_HANDLE;
        return undo();
    }
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;
    if (vkCreateSampler(dev.device, &si, nullptr, &fg.linear) != VK_SUCCESS) {
        fg.linear = VK_NULL_HANDLE;
        return undo();
    }
    fg.failed = false;
    if (framegen_now() == 1)
        logf("vk: frame interpolation ready: Auto, a frame for each of the display's refreshes (%d Hz; up to %d a game frame)",
             (display_refresh_mhz() + 500) / 1000, multiplier());
    else
        logf("vk: frame interpolation ready: %dx the game's frames (made from its last two, shown evenly)", multiplier());
    return true;
}

bool init_scale() {
    if (scale.init) return !scale.failed;
    scale.init = scale.failed = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    if (make_pipe(scale.pipe, BUILTIN_SPV_ARGS(FG_SCALE_COMP_SPV), {S, I, S}, 32)) {
        VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
        si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        si.maxLod = 0.25f;
        si.magFilter = si.minFilter = VK_FILTER_LINEAR;
        if (vkCreateSampler(dev.device, &si, nullptr, &scale.linear) == VK_SUCCESS) {
            scale.failed = false;
            return true;
        }
        scale.linear = VK_NULL_HANDLE;
    }
    drop_pipe(scale.pipe);
    return false;
}

bool make_img(Img& i, uint32_t w, uint32_t h, VkFormat f, VkImageUsageFlags usage) {
    Img made;
    VkImageCreateInfo ci{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ci.imageType = VK_IMAGE_TYPE_2D;
    ci.format = f;
    ci.extent = {w, h, 1};
    ci.mipLevels = ci.arrayLayers = 1;
    ci.samples = VK_SAMPLE_COUNT_1_BIT;
    ci.usage = usage;
    if (!create_image(ci, made.image, made.alloc)) return false;
    VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vi.image = made.image;
    vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
    vi.format = f;
    vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(dev.device, &vi, nullptr, &made.view) != VK_SUCCESS) {
        destroy_image(made.image, made.alloc);
        return false;
    }
    i = made;
    return true;
}
void drop_img(Img& i) {
    if (i.view) vkDestroyImageView(dev.device, i.view, nullptr);
    if (i.image) destroy_image(i.image, i.alloc);
    i = {};
}

void to_general(VkCommandBuffer cmd, VkImage image) {
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    b.srcStageMask = b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    b.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = image;
    b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkDependencyInfo d{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    d.imageMemoryBarrierCount = 1;
    d.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &d);
}

// Pick a free slot in fg.frames[0..kFrameRing) not held as prev_ring and not referenced by any busy OutSet.
// Caller holds fg.mu and has cleared the current set's game_ring = -1 before calling.
int pick_frame_ring(bool have_prev, int prev_ring, const OutSet sets[3]) {
    for (int i = 0; i < State::kFrameRing; i++) {
        if (have_prev && i == prev_ring) continue;
        bool in_use = false;
        for (int s = 0; s < 3; s++)
            if (sets[s].busy && sets[s].game_ring == i) { in_use = true; break; }
        if (!in_use) return i;
    }
    return -1;
}

// Only after the display jobs and device have drained (ensure_size), or before any frame used these images.
void drop_size() {
    for (int i = 0; i < State::kFrameRing; i++) drop_img(fg.frames[i]);
    for (int i = 0; i < 2; i++) drop_img(fg.lumas[i]), drop_img(fg.flows[i]);
    for (OutSet& set : fg.sets) {
        for (Img& t : set.frame) drop_img(t);
        for (int k = 0; k < kMaxMult; k++) set.show_image[k] = VK_NULL_HANDLE, set.show_view[k] = VK_NULL_HANDLE;
        set.game_ring = -1;
    }
    fg.w = fg.h = 0;
    fg.color_format = VK_FORMAT_UNDEFINED;
    fg.mult = 0;
    fg.frame_ring = 0;
    fg.auto_slots = false;
    fg.have_prev = false;
    fg.prev_ring = -1;
    fg.recorded = nullptr;
}

bool init_pq_framegen() {
    if (fg.copy_pq.pipe) return true;
    if (fg.pq_failed) return false;
    constexpr VkFormat format = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    VkFormatProperties properties{};
    vkGetPhysicalDeviceFormatProperties(dev.physical, format, &properties);
    constexpr VkFormatFeatureFlags required = VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT |
                                             VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    if ((properties.optimalTilingFeatures & required) == required && dev.features.shaderStorageImageExtendedFormats &&
        make_pipe(fg.copy_pq, BUILTIN_SPV_ARGS(FG_COPY_PQ_COMP_SPV), {S, I}, 16) &&
        make_pipe(fg.synth_pq, BUILTIN_SPV_ARGS(FG_SYNTH_PQ_COMP_SPV), {S, S, S, I}, 4))
        return true;
    drop_pipe(fg.copy_pq);
    drop_pipe(fg.synth_pq);
    fg.pq_failed = true;
    logf("vk: frame interpolation: 10-bit HDR buffers unavailable; presenting the original HDR frames");
    return false;
}

bool ensure_hud_fsr4_pq() {
    if (fg.hud_fsr4_pq.pipe) return true;
    if (fg.hud_fsr4_pq_failed) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    if (make_pipe(fg.hud_fsr4_pq, BUILTIN_SPV_ARGS(FG_HUD_FSR4_PQ_COMP_SPV), {I, S, S}, 8)) return true;
    fg.hud_fsr4_pq_failed = true;
    logf("vk: AMD FSR 4 FG: 10-bit PQ HUD composite pipeline could not be made");
    return false;
}

void drain_framegen_sets() {
    std::unique_lock lk(fg.mu);
    fg.cv.wait(lk, [] { return fg.jobs.empty() && !fg.sets[0].busy && !fg.sets[1].busy && !fg.sets[2].busy; });
}

bool ensure_size(VkCommandBuffer cmd, uint32_t w, uint32_t h, VkFormat color_format) {
    const bool is_auto = framegen_now() == 1;
    if (fg.w == w && fg.h == h && fg.mult == multiplier() && fg.auto_slots == is_auto && fg.color_format == color_format)
        return true;
    drain_framegen_sets();   // (the display thread is done with the old sets first)
    {
        std::lock_guard qk(dev.present_mu);   // (every queue idle: the present queue's too, device_wait_idle_locked)
        device_wait_idle_locked();
    }
    drop_size();
    const uint32_t qw = (w + 3) / 4, qh = (h + 3) / 4, cw = (qw + 3) / 4, ch = (qh + 3) / 4;
    const VkImageUsageFlags rw = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    bool ok = true;
    for (int i = 0; i < 2; i++)
        ok = ok && make_img(fg.frames[i], w, h, color_format, rw | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    for (int i = 0; i < 2; i++) {
        ok = ok && make_img(fg.lumas[i], qw, qh, VK_FORMAT_R16_SFLOAT, rw);
        ok = ok && make_img(fg.flows[i], cw, ch, VK_FORMAT_R16G16B16A16_SFLOAT, rw);
    }
    const int mult = multiplier();
    const int set_frames = is_auto ? mult : std::max(0, mult - 1);
    for (OutSet& set : fg.sets)
        for (int k = 0; k < set_frames; k++)
            ok = ok && make_img(set.frame[k], w, h, color_format,
                                rw | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    int ring = 2;
    if (ok) {
        if (!is_auto) {
            for (int i = 2; i < State::kFrameRing; i++)
                ok = ok && make_img(fg.frames[i], w, h, color_format, rw | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
            if (ok) ring = State::kFrameRing;
        } else {
            bool ring_ok = true;
            for (int i = 2; i < State::kFrameRing; i++)
                ring_ok = ring_ok && make_img(fg.frames[i], w, h, color_format, rw | VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
            if (ring_ok) {
                ring = State::kFrameRing;
            } else {
                for (int i = 2; i < State::kFrameRing; i++) drop_img(fg.frames[i]);
                logf("vk: frame interpolation: extra ring images (%ux%u) unavailable; using copy path", w, h);
            }
        }
    }
    if (!ok) {
        fg.failed = true;
        drop_size();
        // Older submissions were drained above; ensure_size precedes every pass recorded by framegen_record.
        drop_setup();
        logf("vk: frame interpolation: its images (%ux%u) were not made: off", w, h);
        return false;
    }
    fg.w = w, fg.h = h, fg.mult = mult, fg.frame_ring = ring, fg.auto_slots = is_auto;
    fg.color_format = color_format;
    if (color_format == VK_FORMAT_A2B10G10R10_UNORM_PACK32)
        logf("vk: frame interpolation: 10-bit PQ color buffers (%ux%u, Vulkan format %u)", w, h, (unsigned)color_format);
    for (int i = 0; i < fg.frame_ring; i++) to_general(cmd, fg.frames[i].image);
    for (int i = 0; i < 2; i++) to_general(cmd, fg.lumas[i].image), to_general(cmd, fg.flows[i].image);
    for (OutSet& set : fg.sets)
        for (Img& t : set.frame)
            if (t.image) to_general(cmd, t.image);   // (only the multiplier's frames are made: a barrier on no image crashed the driver)
    fg.have_prev = false;
    fg.prev_ring = -1;
    return true;
}

/// One pass: pipe over w x h in 8x8 groups, the bindings in order (a sampler when one is given: a sampled image)
void pass(VkCommandBuffer cmd, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>> bindings,
          uint32_t w, uint32_t h, const void* push = nullptr, uint32_t push_bytes = 0) {
    VkDescriptorImageInfo ii[8];
    VkWriteDescriptorSet ws[8];
    uint32_t n = 0;
    for (const auto& [view, sampler] : bindings) {
        ii[n] = {sampler, view, VK_IMAGE_LAYOUT_GENERAL};
        ws[n] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        ws[n].dstBinding = n;
        ws[n].descriptorCount = 1;
        ws[n].descriptorType = sampler ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        ws[n].pImageInfo = &ii[n];
        n++;
    }
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, p.pipe);
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, p.layout, 0, n, ws);
    if (push_bytes) vkCmdPushConstants(cmd, p.layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, push_bytes, push);
    vkCmdDispatch(cmd, (w + 7) / 8, (h + 7) / 8, 1);
    full_barrier(cmd);
}

// (longshot) The display thread's wait for a frame's time, on a high-resolution timer. sleep_for rests on the system timer,
// whose 1 ms (timeBeginPeriod) Windows 11 does not keep for a process whose window it takes as unseen: with the presents
// no longer blocking (a present queue of their own) the thread slept before most frames and woke up to 20 ms after their time.
void wait_until_near(int64_t ns) {
    static HANDLE timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    LARGE_INTEGER d;
    d.QuadPart = -std::max<int64_t>(1, ns / 100);   // (relative, 100 ns units)
    if (timer && SetWaitableTimerEx(timer, &d, 0, nullptr, nullptr, nullptr, 0)) {
        WaitForSingleObject(timer, INFINITE);
        return;
    }
    std::this_thread::sleep_for(std::chrono::nanoseconds(ns));
}

// (longshot) RX_VK_FG_LATENCY_LOG=<file>: one CSV line for each present of the display thread, its times on the PC's
// performance counter (QueryPerformanceCounter, the clock of PresentMon's --qpc_time): its set's game frame handed over
// (framegen_record, the set's `at`), the present called and returned, and whether it shows the game's frame. A present's
// call and return hold PresentMon's start of that present, so its row gives the game frame's time from its hand-over to the
// screen; PresentMon's own latency starts at the display thread's present before, after the set's wait for its time.
// Under FIFO that join fails: NVIDIA's driver starts each present 0.5 to 100 ms after the call, on a thread of its own, so
// <file>.shown.csv has each game frame's time on screen as the driver tells it: its present carries NVIDIA Reflex's present
// id (vk_reflex.cpp reflex_present_id), and a thread of the log's own waits for that id (VK_KHR_present_wait, as the
// presenter thread does under FIFO) and notes when it is shown. The display thread only queues the id, with the swapchain
// and generation its present went to (a set presented ahead: its PendingPresent's). The thread looks every 0.25 ms with no
// wait, holding present_image_mu and the presenter thread's dev.presenter_queue_mu only when both are free (a swapchain
// is externally synchronized: never beside a present call of the display thread or of the presenter thread, which a made
// frame is handed to (RX_VK_PRESENT_THREAD), nor a remake of the chain, and never in their way; the presenter thread's own
// present wait, outside its lock, can still meet it), and lat_sc_mu, which fg_latency_swapchain_gone takes before the chain is
// made again or destroyed. No present wait (VK_KHR_present_wait): no <file>.shown.csv; with NVIDIA Reflex off it has its
// first line only (no present ids)
struct LatShown {
    VkSwapchainKHR sc;
    uint64_t generation, id;
    int64_t at, called;
};
std::mutex lat_q_mu, lat_sc_mu;
std::condition_variable lat_cv;
std::deque<LatShown> lat_q;   // (lat_q_mu)
uint64_t lat_gone = 0;        // (lat_sc_mu: the swapchains of the generations under it are gone)
std::atomic<bool> lat_waits{false};

void lat_shown_main(FILE* fl) {
    SetThreadDescription(GetCurrentThread(), L"mkw_vk latency log");
    const auto wait_for_present = (PFN_vkWaitForPresentKHR)vkGetDeviceProcAddr(dev.device, "vkWaitForPresentKHR");
    // (a timer of its own: wait_until_near's is the display thread's)
    const HANDLE timer = CreateWaitableTimerExW(nullptr, nullptr, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS);
    const auto nap = [&] {
        LARGE_INTEGER d;
        d.QuadPart = -2500;   // (0.25 ms, 100 ns units)
        if (timer && SetWaitableTimerEx(timer, &d, 0, nullptr, nullptr, nullptr, 0)) WaitForSingleObject(timer, INFINITE);
        else std::this_thread::sleep_for(std::chrono::microseconds(250));
    };
    LARGE_INTEGER freq;
    QueryPerformanceFrequency(&freq);
    std::fputs("present_id,handed_qpc,call_qpc,shown_qpc\n", fl);
    for (uint64_t lines = 1;;) {
        LatShown s;
        {
            std::unique_lock lk(lat_q_mu);
            lat_cv.wait(lk, [] { return !lat_q.empty(); });
            s = lat_q.front();
            lat_q.pop_front();
        }
        VkResult r = VK_TIMEOUT;
        for (int step = 0; step < 800 && r == VK_TIMEOUT; step++) {   // (200 ms at most)
            if (step) nap();
            std::lock_guard g(lat_sc_mu);
            if (s.generation < lat_gone) break;   // (made again since: the swapchain is gone)
            std::unique_lock busy(present_image_mu, std::try_to_lock);
            std::unique_lock handed(dev.presenter_queue_mu, std::defer_lock);
            if (busy.owns_lock() && handed.try_lock()) r = wait_for_present(dev.device, s.sc, s.id, 0);
        }
        if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) continue;   // (suboptimal: shown too, the chain to be made again)
        LARGE_INTEGER qpc;
        QueryPerformanceCounter(&qpc);
        const int64_t now = now_ns();
        const auto ticks = [&](int64_t ns) { return qpc.QuadPart - (long long)((double)(now - ns) * freq.QuadPart / 1e9); };
        std::fprintf(fl, "%llu,%lld,%lld,%lld\n", (unsigned long long)s.id, (long long)ticks(s.at), (long long)ticks(s.called),
                     (long long)qpc.QuadPart);
        if (++lines % 64 == 0) std::fflush(fl);
    }
}

void fg_latency_note(int64_t at, int64_t called, bool game, uint64_t present_id, VkSwapchainKHR sc, uint64_t generation) {
    static FILE* fl = getenv("RX_VK_FG_LATENCY_LOG") ? std::fopen(getenv("RX_VK_FG_LATENCY_LOG"), "w") : nullptr;
    static uint64_t lines;
    if (!fl) return;
    if (!lines && dev.present_wait) {
        const std::string shown = std::string(getenv("RX_VK_FG_LATENCY_LOG")) + ".shown.csv";
        if (FILE* fs = std::fopen(shown.c_str(), "w")) {
            lat_waits.store(true);
            thread_stack::thread(lat_shown_main, fs).detach();
        }
    }
    LARGE_INTEGER freq, qpc;
    QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&qpc);
    const int64_t now = now_ns();
    const auto ticks = [&](int64_t ns) { return qpc.QuadPart - (long long)((double)(now - ns) * freq.QuadPart / 1e9); };
    if (!lines) std::fputs("game,handed_qpc,call_qpc,return_qpc\n", fl);
    std::fprintf(fl, "%d,%lld,%lld,%lld\n", game ? 1 : 0, (long long)ticks(at), (long long)ticks(called), (long long)qpc.QuadPart);
    if (++lines % 64 == 0) std::fflush(fl);
    if (game && present_id && sc && lat_waits.load(std::memory_order_relaxed)) {
        std::lock_guard g(lat_q_mu);
        if (lat_q.size() < 256) lat_q.push_back({sc, generation, present_id, at, called});
        lat_cv.notify_one();
    }
}

// doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 4: the spare images a set presented ahead holds)
/// Present ahead (display_main): a set's copies go to the GPU together, ahead of their presents, which holds as many
/// swapchain images acquired at once as the set has frames, so only where the swapchain has that many to spare (an acquire
/// past them has to time out, the Vulkan spec); a set it cannot hold is shown one frame at a time. pace: Frame pacing On,
/// or the set on the game's timeline (fixed_on_timeline)
static bool present_ahead_wanted(bool pace, int shown, uint32_t spare) {
    // (2x was the only one at first; at 3x and 4x the made frames' copies queued behind the game's next frame the same way,
    // so their presents reached the screen unevenly. vk_main.cpp asks for the images the sets need: 6 spare on an NVIDIA
    // surface, sets of up to 6 frames)
    return pace && shown >= 2 && spare >= (uint32_t)shown;
}

// (Auto overload guard + Visual FPS target state, framegen_auto.h: display_main reports bunched/severely late Auto
// presents via pace_bad; framegen_record updates guard and publishes 5-second log counters via atomics)
struct AutoGuardState {
    framegen_auto::AutoGuard auto_guard;
    int64_t last_gpu_ns = 0;   // replay thread only (framegen_record)
    bool was_auto = false;     // replay thread only (framegen_record / framegen_idle)
    std::atomic<uint32_t> pace_bad{0};
    std::atomic<int> log_max_made{-1}, log_cap_made{-1}, log_target_fps{0};
    std::atomic<uint32_t> log_downs{0}, log_ups{0}, log_hitches{0};
} fg_auto;

bool auto_guard_enabled() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_FG_AUTO_GUARD");
        return !(e && env_value_off(e));
    }();
    return on;
}

void display_main() {
    SetThreadDescription(GetCurrentThread(), L"mkw_vk display");
#ifdef TRACY_ENABLE
    HT_THREAD_NAME("mkw_vk display");
#endif
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    int64_t interval = 16666667, last_at = 0;
    // (by_time: sets on the game's timeline; early: those of them taken while the set before was shown; waited: those whose
    // copies did not go to the GPU as they came; ready: the others, ready_ns their first copies' ends past their game frames,
    // summed; slotted: their frames held back under FIFO to a refresh after the one before, fifo_slot; caught: made frames
    // left out by FIFO's catch-up, fifo_catch_up; games, game_ns: the sets' game frames presented and their time from the
    // game's handing over (framegen_record) to their present call, summed; clocked, lag_ns, lag_max: the sets on the line
    // placed on the game's presents (fixed_clock) and how long after them they were handed over, summed and at most;
    // below: the others at their hand-over because the game ran below its cap; capped: the GPU's delay fed back at its
    // most, a game frame (pace_delay))
    struct { int on_time, late, skipped; int64_t since; int by_time, early, waited, ready; int64_t ready_ns; int slotted, caught,
             games; int64_t game_ns; int clocked, below; int64_t lag_ns, lag_max; int capped; } stat{};
    int64_t next_show = 0, shown_at = 0, slot = 0;   // (slot: the time the last frame was given, for fifo_slot)
    int64_t fifo_refresh = 0;   // (the last set on the line's refresh, ns: take's catch-up under FIFO)
    int hist[7] = {};   // (<2 ms apart: two presents the screen hardly tells apart)
    static const char* timeline_env = getenv("RX_VK_FG_TIMELINE");
    const bool timeline_off = timeline_env && env_value_off(timeline_env);
    // (a set the display thread has taken: how it is shown; presented ahead, its copies, how many went to the GPU so far
    // (copied), whether its first one went as the set came (as_came: within 3 ms of framegen_queue), and when that one was
    // seen done (ready_at, while the set before was shown))
    struct Taken {
        Job j{};
        bool auto_timed = false, line = false, timed = false, ahead = false, early = false, as_came = false;
        int shown = 0, copied = 0;
        int first = 0;   // (made frames left out, spread over the set: FIFO's catch-up, take; frame k shown is fifo_pick's)
        int64_t step = 0, ready_at = 0;
        int64_t refresh = 0;   // (on the game's timeline: the display's refresh, ns, for fifo_slot; 0 not known)
        uint64_t id = 0;       // (the sets taken so far, this one included: its presents' set for RX_VK_PRESENT_PROBE)
        PendingPresent pending[kMaxMult];
    };
    Taken taken[2];   // (the set being shown, and the next one, taken early: take_early)
    int held = 0;
    uint64_t sets_taken = 0;
    // A fixed multiplier's set at its times on the game's timeline (by_time): fixed_on_timeline. Its game[] marks its
    // game frame, as Auto's
    const auto on_line = [&](const OutSet* set) { return set->shown < 0 && fixed_on_timeline(set->by_time, timeline_off); };
    // Frame k of a set presented ahead: its copy into the window to the GPU now, its present at its time (present_commit)
    const auto copy = [&](Taken& s, int k) {
        const Job& j = s.j;
        const bool timed = s.timed;
        const int f = s.first ? fifo_pick(j.set->made + 1, s.shown, k) : k;   // (the set's frame: the catch-up's picks)
        present_kind.store(timed ? (j.set->game[f] ? 0 : 1) : f < j.set->made ? 1 : 0);
        reflex_present_frame = (timed ? j.set->game[f] : f == j.set->made) ? j.set->reflex_id : 0;
        antilag_present_frame = (timed ? j.set->game[f] : f == j.set->made) ? j.set->antilag_id : 0;
        present_defer_into = &s.pending[k];
        const int64_t t0 = now_ns();
        present_image(j.set->show_image[f], fg.w, fg.h, nullptr, j.set->show_view[f], false, true, fg.color_format, j.pause_display);
        present_defer_into = nullptr;
        s.pending[k].game = timed ? j.set->game[f] : f == j.set->made;   // (RX_VK_PRESENT_PROBE's columns, as at its copy)
        s.pending[k].set = s.id;
        // (as it came: taken within 3 ms of its coming, and its first copy not held in present_image over 3 ms, waiting for a
        // frame slot, a swapchain image or a new swapchain. A wait there grows with the delay; the
        // copy's own time to submit (the game's held submits, the queue's lock) is the pipeline's and counts in the delay:
        // timed from after it, a CPU that takes 3 ms to submit would leave every set out, and the delay would stay at 0)
        if (k == 0) s.as_came = t0 - j.queued <= 3000000 && now_ns() - t0 <= 3000000;
    };
    // The copies of a set presented ahead still to go to the GPU, in order, for as many of its frames as `room` (the spare
    // swapchain images not held by the set before)
    const auto copy_up_to = [&](Taken& s, int room) {
        if (!s.ahead) return;
        for (const int n = std::min(s.shown, room); s.copied < n; s.copied++) copy(s, s.copied);
    };
    // The set taken: its stats, how it is shown, and, presented ahead, its copies to the GPU for `room` of its frames
    const auto take = [&](Taken& s, const Job& j, int room, int left) {
        s = Taken{};
        s.j = j;
        s.id = ++sets_taken;
        if (last_at) {
            const int64_t d = j.at - last_at;
            if (d > 0 && d < 100000000) interval = (interval * 7 + std::clamp<int64_t>(d, 4000000, 50000000)) / 8;
        }
        last_at = j.at;
        if (!stat.since) stat.since = j.at;
        if (j.at - stat.since > 5000000000LL) {
            // (the game frame's latency here: from its handing over to its present call, the same with RX_VK_FG_TIMELINE=0, so
            // one build gives both sides. A present call, not the screen: under FIFO a present can still wait in the swapchain's
            // queue, which main's path fills more, so this reads main's side low, never the timeline's high)
            logf("vk: frame interpolation: %d frames shown on time, %d late (over 2 ms); shown apart: <2 ms %d, 2-7 %d, 7-9 %d, "
                 "9-12 %d, 12-17 %d, 17-25 %d, over 25 %d; the game's frames presented %.1f ms after the game handed them over",
                 stat.on_time, stat.late, hist[0], hist[1], hist[2], hist[3], hist[4], hist[5], hist[6],
                 stat.games ? stat.game_ns / 1e6 / stat.games : 0.0);
            if (stat.by_time)
                logf("vk: frame interpolation: %d sets on the game's timeline, %d taken early, %d with copies later than "
                     "they came (left out of the GPU's delay), %d frames held to a refresh after the one before (FIFO), %d made "
                     "frames left out to catch up (FIFO); first "
                     "copies done %.1f ms after their game frame (seen within 2 ms), %.1f ms past their lead for the GPU "
                     "(RX_VK_FG_TIMELINE=0: off)",
                     stat.by_time, stat.early, stat.waited, stat.slotted, stat.caught,
                     stat.ready ? stat.ready_ns / 1e6 / stat.ready : 0.0,
                     fg.late_ns.load(std::memory_order_relaxed) / 1e6);
            const int cap_m = fg_auto.log_cap_made.exchange(-1, std::memory_order_acquire);
            if (cap_m >= 0) {
                const int cur_m = fg_auto.log_max_made.load(std::memory_order_relaxed);
                const int tfps = fg_auto.log_target_fps.load(std::memory_order_relaxed);
                const uint32_t downs = fg_auto.log_downs.exchange(0, std::memory_order_relaxed);
                const uint32_t ups = fg_auto.log_ups.exchange(0, std::memory_order_relaxed);
                const uint32_t hitches = fg_auto.log_hitches.exchange(0, std::memory_order_relaxed);
                char target_buf[32];
                if (tfps > 0) snprintf(target_buf, sizeof target_buf, "%d FPS", tfps);
                else snprintf(target_buf, sizeof target_buf, "Display Hz");
                logf("vk: frame interpolation: Auto target %s, cap %d/%d made frames/game frame (step-downs %u, step-ups %u, "
                     "hitches capped %u; RX_VK_FG_AUTO_GUARD=%d)",
                     target_buf, cur_m, cap_m, downs, ups, hitches, auto_guard_enabled() ? 1 : 0);
            }
            if (stat.by_time && !stat.clocked)
                logf("vk: frame interpolation: none of the sets on the game's timeline placed on the game's presents, all "
                     "at their hand-over (%d with the game below its cap; RX_VK_FG_GAME_CLOCK=0, or no present's time known: "
                     "all); the GPU's delay at its most, a game frame, %d times",
                     stat.below, stat.capped);
            else if (stat.by_time)
                logf("vk: frame interpolation: %d of the sets on the game's timeline placed on the game's presents, the "
                     "others at their hand-over (%d with the game below its cap; RX_VK_FG_GAME_CLOCK=0: all); handed over "
                     "%.1f ms after their present (at most %.1f); the GPU's delay at its most, a game frame, %d times",
                     stat.clocked, stat.below, stat.lag_ns / 1e6 / stat.clocked, stat.lag_max / 1e6, stat.capped);
            memset(hist, 0, sizeof hist);
            stat = {0, 0, 0, j.at, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0};
        }
        // (longshot) The pacer. The game hands over frames 12 to 28 ms apart around a mean of 19, and shown as they came that
        // was the stutter, whatever the frame rate. Every frame now has its place on an even line, the recent frame time
        // apart, a frame early waiting for it: never more than one game frame behind what the game handed over, and a line
        // that has fallen behind what came starts again from now. Frame pacing off: as they come.
        const bool pace = settings_now().frame_pacing != 0;
        s.auto_timed = j.set->shown >= 0;   // (Auto: each frame at its own refresh's time)
        s.shown = s.auto_timed ? j.set->shown : j.set->made + 1;
        // (longshot) FIFO's catch-up: a set whose game frame would come over a refresh late leaves made frames out, spread
        // over it, and their copies (fifo_catch_up, fifo_pick). Without it, 3x at 165 Hz and 60 a second puts the game frame
        // ~80 ms from its hand-over to the screen (~50 with it); 6x: 138 ms. left: the set before's frames still to show.
        // Only a set on the timeline, which the swapchain holds whole (present_ahead_wanted): one shown a frame at a time
        // (7x and 8x under FIFO on an NVIDIA surface by the renderer's own or FSR 3.1: DLSS FG runs them at 6x) goes out
        // whole, all its frames
        if (!s.auto_timed && dev.swap_mode == VK_PRESENT_MODE_FIFO_KHR && on_line(j.set) &&
            present_ahead_wanted(true, j.set->made + 1, dev.swap_spare.load(std::memory_order_relaxed)) &&
            (s.first = fifo_catch_up(j.set->made, j.set->due, slot, left, fifo_refresh, now_ns(), j.set->hand_due_ns)))
            s.shown -= s.first, stat.caught += s.first;
        s.step = interval / std::max(s.shown, 1);
        if (s.auto_timed) note_shown_frame(true, 0);   // (the overlay's game rate: Auto counts each game frame, given a refresh or not)
        // (longshot) Present ahead. A frame's copy into the window submitted at its time sits behind the game's next frame on
        // the same queue, and is shown only once that frame's rendering is done: at 2x the game's own frames reach the screen
        // ~3 ms after the made ones, unevenly apart, and a VRR display's refresh changes every frame (flicker on OLED).
        // So a set's copies go to the GPU
        // together, the first one's end is waited for, and only the presents keep their times on the line.
        const bool line = on_line(j.set);
        s.ahead = present_ahead_wanted(pace || line, s.shown, dev.swap_spare.load(std::memory_order_relaxed));
        // (on the game's timeline only presented ahead: a set shown one frame at a time has no first copy that tells the GPU's
        // delay (pace_delay), and keeps the even line or none, as before)
        s.line = line && s.ahead;
        s.timed = s.auto_timed || s.line;
        if (s.ahead) {
            static bool said;
            if (!said) said = true, logf("vk: present ahead: a set's copies submitted at once, its presents on time");
            copy_up_to(s, room);
        }
        // (fifo_slot's refresh; whether the swapchain is FIFO is read at each present: it is made again for a new mode. Asked
        // after the copies: once a second it asks Windows, which is not the first copy's time, taken in copy)
        const int mhz = s.line ? display_refresh_mhz() : 0;
        s.refresh = mhz > 0 ? (int64_t)(1e12 / mhz) : 0;
        fifo_refresh = s.line ? s.refresh : 0;   // (the catch-up's: the last set's on the timeline; 0 off it or unknown)
    };
    // (longshot) While a set on the game's timeline waits for its frames' times, the next one is taken as soon as it comes,
    // its copies to the GPU then for as many of its frames as the swapchain has images beside the ones this set still holds
    // (left: its frames still to be presented; vk_main.cpp asks for two sets' images, but an NVIDIA surface has 6 spare,
    // under two sets of 4); the rest as this set's presents give images back. Taken once this set's frames were shown, the
    // copies queued behind the parts of the game's next frame submitted meanwhile: they were done that much later, the set
    // past its times, and the GPU's delay (pace_delay) grew with its own lateness. Not within 3 ms of this set's next frame
    // (its copies take that long to submit)
    const auto take_early = [&](int left, int64_t until) {
        if (held != 1 || !taken[0].line || until - now_ns() < 3000000) return;
        const int spare = (int)dev.swap_spare.load(std::memory_order_relaxed);
        Job j;
        {
            std::lock_guard lk(fg.mu);
            if (fg.jobs.empty()) return;
            j = fg.jobs.front();
            const int shown = j.set->made + 1;
            if (!on_line(j.set) || shown < 2 || shown > spare || spare - left < 1) return;
            fg.jobs.pop_front();
        }
        take(taken[1], j, spare - left, left);
        taken[1].early = true;
        held = 2;
    };
    for (;;) {
        if (!held) {
            Job j;
            {
                std::unique_lock lk(fg.mu);
                fg.cv.wait(lk, [] { return !fg.jobs.empty(); });
                j = fg.jobs.front();
                fg.jobs.pop_front();
            }
            take(taken[0], j, (int)dev.swap_spare.load(std::memory_order_relaxed), 0);
            held = 1;
        }
        Taken& s = taken[0];
        const Job& j = s.j;
        const bool pace = settings_now().frame_pacing != 0;
        // (taken early: its copies that the set before left no images for)
        copy_up_to(s, (int)dev.swap_spare.load(std::memory_order_relaxed));
        const bool first = s.ahead && s.pending[0].used;   // (its first copy made ahead)
        if (first) vkWaitForFences(dev.device, 1, &s.pending[0].done, VK_TRUE, 100000000ull);   // (100 ms at most)
        // (longshot) A fixed multiplier's set on the game's timeline, presented ahead (its first copy's end waited for): its own
        // delay and how late its first frame can be shown against its time, a millisecond to spare, set the delay of the sets
        // after it (pace_delay). The copy's end as seen while the set before was shown (ready_at, taken early), else now: a set
        // taken early was often done well before the set before it ended. Only from a set whose first copy went to the GPU
        // as it came (as_came): one that waited, for images or for the display thread, had its copies behind more of the
        // game's work the later the set before was shown, so the delay grew with its own lateness (at 4x a set waited for
        // the images of the one before once the delay passed 3/4 of a game frame, and the delay went up to a whole one).
        // Not from a set after a long game frame either, on the game's timeline or in the hand-overs (pace_feeds)
        if (s.line) {
            stat.by_time++;
            stat.early += s.early;
            stat.waited += !s.as_came;
            if (j.set->lag_ns >= 0)
                stat.clocked++, stat.lag_ns += j.set->lag_ns, stat.lag_max = std::max(stat.lag_max, j.set->lag_ns);
            else
                stat.below += j.set->below_cap;
            if (first && s.as_came) {
                const int64_t at = s.ready_at ? s.ready_at : now_ns();
                stat.ready++;
                stat.ready_ns += at - j.at;
                if (pace_feeds(j.set->span_ns, j.set->frame_ns, j.set->hand_span_ns, j.set->hand_frame_ns)) {
                    const int64_t extra = pace_delay(fg.late_ns.load(std::memory_order_relaxed),
                                                     j.set->extra_ns + (at - j.set->due[0]) + 1000000, j.set->frame_ns);
                    stat.capped += extra >= j.set->frame_ns;
                    fg.late_ns.store(extra, std::memory_order_relaxed);
                }
            }
        }
        const bool timed = s.timed;
        for (int k = 0; k < s.shown; k++) {
            const int f = s.first ? fifo_pick(j.set->made + 1, s.shown, k) : k;   // (the set's frame: the catch-up's picks)
            int64_t due = timed ? j.set->due[f] : pace ? next_show : 0;
            // (a frame on the game's timeline is late against its own time, below; under FIFO against its refresh slot, a
            // refresh after the slot before, also where fifo_slot starts again from now: so a set late from the GPU or a
            // held thread is counted)
            int64_t own = due;
            int64_t now = now_ns();
            if (s.refresh && dev.swap_mode == VK_PRESENT_MODE_FIFO_KHR) {   // (one a refresh at most)
                if (slot > 0) own = std::max(due, slot + s.refresh);
                const int64_t at = fifo_slot(due, slot, s.refresh, now);
                stat.slotted += at > due && at > now;
                due = at;
            }
            if (due < now) due = now;
            if (!timed && due > j.at + interval + s.step) due = j.at + interval + s.step;
            if (timed && due > now + 100000000) due = now;   // (a game frame time gone wrong: not held back)
            const int64_t slot_was = slot;
            slot = due;
            // (the wait in steps of 2 ms at most while the next set may still be taken early: at 2x it comes while this set's
            // game frame waits, which a look at the wait's start alone missed; and while a set taken early has its first copy's
            // end still to be seen, ready_at. Its copies that had no images go to the GPU as this set's presents give them back)
            for (;;) {
                take_early(s.shown - k, due);
                const bool may_see = held == 2 && !taken[1].ready_at && taken[1].pending[0].used;
                if (may_see && vkWaitForFences(dev.device, 1, &taken[1].pending[0].done, VK_TRUE, 0) == VK_SUCCESS)
                    taken[1].ready_at = now_ns();
                if (held == 2 && taken[1].copied < taken[1].shown && due - now_ns() >= 3000000)
                    copy_up_to(taken[1], (int)dev.swap_spare.load(std::memory_order_relaxed) - (s.shown - k));
                now = now_ns();
                if (due - now <= 1000000) break;
                const bool may_take = held == 1 && s.line;
                wait_until_near(may_take || may_see ? std::min<int64_t>(due - now - 1000000, 2000000) : due - now - 1000000);
            }
            while (now_ns() < due) SwitchToThread();
            const int64_t t = now_ns();
            if (t > slot + 1000000) slot = t;   // (presented late, the next set taken meanwhile: the next a refresh after it)
            if (s.ahead) {
                if (!present_commit(s.pending[k])) {   // (not shown: the line goes on, and the overlay and the counts leave it out)
                    next_show = t + s.step;
                    slot = slot_was;   // (nothing shown: its slot is not taken)
                    continue;
                }
            } else {
                present_kind.store(timed ? (j.set->game[f] ? 0 : 1) : f < j.set->made ? 1 : 0);
                // (NVIDIA Reflex: the set's game frame is presented as the game frame it was made at, made frames as none)
                reflex_present_frame = (timed ? j.set->game[f] : f == j.set->made) ? j.set->reflex_id : 0;
                antilag_present_frame = (timed ? j.set->game[f] : f == j.set->made) ? j.set->antilag_id : 0;
                present_image(j.set->show_image[f], fg.w, fg.h, nullptr, j.set->show_view[f], false, true, fg.color_format, j.pause_display);
            }
            fg_latency_note(j.at, t, timed ? j.set->game[f] : f == j.set->made, j.set->reflex_id,
                            s.ahead ? s.pending[k].swapchain : VK_NULL_HANDLE, s.ahead ? s.pending[k].swapchain_generation : 0);   // (RX_VK_FG_LATENCY_LOG)
            note_shown_frame(!s.auto_timed && f == j.set->made);
            if (timed ? j.set->game[f] : f == j.set->made) stat.games++, stat.game_ns += t - j.at;   // (the set's game frame)
            const int64_t bunch_ns = std::min<int64_t>(2000000LL, std::max<int64_t>(500000LL, s.step / 2));
            if (shown_at) {
                const int64_t d = t - shown_at;
                hist[d < 2000000 ? 0 : d < 7000000 ? 1 : d < 9000000 ? 2 : d < 12000000 ? 3 : d < 17000000 ? 4
                     : d < 25000000 ? 5 : 6]++;
                if (s.auto_timed && auto_guard_enabled() &&
                    (d < bunch_ns || (own > 0 && t - own > std::max<int64_t>(8000000LL, s.step))))
                    fg_auto.pace_bad.fetch_add(1, std::memory_order_relaxed);
            } else if (s.auto_timed && auto_guard_enabled() && own > 0 && t - own > std::max<int64_t>(8000000LL, s.step)) {
                fg_auto.pace_bad.fetch_add(1, std::memory_order_relaxed);
            }
            shown_at = t;
            next_show = t + s.step;
            (t - (s.line ? own : due) > 2000000 ? stat.late : stat.on_time)++;
        }
        {
            std::lock_guard lk(fg.mu);
            j.set->game_ring = -1;
            j.set->busy = false;
            fg.cv.notify_all();
        }
        if (held == 2) taken[0] = taken[1];
        held--;
    }
}

// (longshot) The last sets' makers (framegen_maker): each framegen_record notes its set's on the replay thread; the menu's
// thread reads the counts. A ring of kMakerSets, the counts of each maker in it
constexpr int kMakerSets = 64;
std::atomic<int> maker_count[6] = {kMakerSets, 0, 0, 0, 0, 0};   // (by FgMaker)
uint8_t maker_ring[kMakerSets] = {};
int maker_pos = 0;
std::atomic<int64_t> maker_at{0};

void note_maker(FgMaker m) {
    uint8_t& slot = maker_ring[maker_pos];
    maker_count[slot].fetch_sub(1, std::memory_order_relaxed);
    slot = (uint8_t)m;
    maker_count[slot].fetch_add(1, std::memory_order_relaxed);
    maker_pos = (maker_pos + 1) % kMakerSets;
    maker_at.store(now_ns(), std::memory_order_relaxed);
}

// (longshot) This present gave FSR 3.1 a frame (fsr3fi_frames, right before fsr3fi::generate): its own images were in use, whatever
// came of it and whichever made frames were shown. framegen_idle takes it, and clears it for the next present: both on the replay
// thread, framegen_record before framegen_idle in every present
bool fsr_given = false;
bool fsr4_given = false;

} // namespace

int framegen_capped(int framegen, int dlss_most) {
    return framegen >= 2 && dlss_most > 0 ? std::min(framegen, dlss_most + 1) : framegen;
}
namespace {
// (longshot) Frame generation as it runs where its row takes a restart (framegen_hold): the kind the game started with
// (framegen_restart_value; -1 while the row takes none, and each change runs at once), and the row's last value of that kind
// a reader saw. Read where the setting is read, on any thread: the menu, the bridge, a preset or the options file change
// the setting, and the next reader moves on with it while it stays of that kind
std::atomic<int> held_kind{-1}, held_last{0};
} // namespace
void framegen_hold() {
    held_last.store(opts.framegen);
    held_kind.store(framegen_restart_value(opts.framegen));
}
namespace {
std::atomic<int> framegen_row{0};   // (opts.framegen as the settings owner applied it: framegen_row_publish; its default, Off)
}
void framegen_row_publish(int v) { framegen_row.store(v, std::memory_order_release); }
int framegen_running() {
    const int v = framegen_row.load(std::memory_order_acquire), kind = held_kind.load(std::memory_order_relaxed);
    if (kind < 0) return v;
    // (NVIDIA Streamline makes the frames, from the row as it is: vk_dlssg.cpp rows_now. No hold then: each change runs at
    // once, and the last value seen is what ran, should Streamline give up during the run and the hold come back)
    if (framegen_restart_value(v) != kind && !dlssg_active()) return held_last.load(std::memory_order_relaxed);   // (waits)
    if (held_last.load(std::memory_order_relaxed) != v) held_last.store(v, std::memory_order_relaxed);
    return v;
}
int framegen_restart_now(int v) {
    const int kind = held_kind.load(std::memory_order_relaxed);
    return kind >= 0 && dlssg_active() ? kind : framegen_restart_value(v);   // (Streamline's: as the start's, nothing pending)
}
namespace {
// (longshot) Frame generation's Auto by NVIDIA DLSS Frame Generation: the multiplier the rule settled on (framegen_rows.h
// auto_dlss_multiplier, auto_settle), -1 none (not Auto), 0 not DLSS FG's, 1 its 2x does not fit the display at the game's
// frame rate cap, else DLSS-G's multiplier. Written by do_present's thread alone (the replay's; the game's under
// RX_VK_ASYNC=0), once a present (framegen_auto_dlss_update, before framegen_record); read anywhere
std::atomic<int> auto_dlss_settled{-1};
// (longshot) Whether Auto has run DLSS-G (its 2x and up) since it was chosen: DLSS-G's feature is kept at Auto's 1 for
// Auto's own way back only, not for one a Fixed multiplier made before Auto came at 1 (framegen_auto_dlss_keeps). Written
// with auto_dlss_settled
std::atomic<bool> auto_dlss_back{false};
bool auto_dlss_off() {   // (RX_VK_FG_AUTO_DLSS=0: Auto the renderer's own, as before)
    static const char* env = getenv("RX_VK_FG_AUTO_DLSS");
    static const bool off = env && env_value_off(env);
    return off;
}
} // namespace
void framegen_auto_dlss_update() {
    const bool off = auto_dlss_off();
    static framegen_rows::AutoSettle settle;
    const int before = settle.value;
    int rule = -1;   // (not Auto: none)
    int refresh = 0, cap = 0;   // (read at Auto alone: display_refresh_mhz asks Windows once a second)
    if (framegen_running() == 1) {   // (Streamline makes its own frames, framegen_now: none of this file's then)
        refresh = display_refresh_mhz(), cap = frame_rate_cap_now();
        // (the Visual FPS target, where it is below the display's refresh: the frames a second Auto aims for)
        if (const int target = framegen_auto::target_fps_of(framegen_target_row()) * 1000)
            refresh = std::min(refresh > 0 ? refresh : 60000, target);
        rule = off || dlssg_active() ? 0 : framegen_rows::auto_dlss_multiplier(refresh, cap, dlss_fg_most());
    }
    const int64_t ms = now_ns() / 1000000;
    const int now = framegen_rows::auto_settle(settle, rule, ms);
    if (now >= 2) auto_dlss_back.store(true, std::memory_order_relaxed);
    else if (now <= 0) auto_dlss_back.store(false, std::memory_order_relaxed);
    auto_dlss_settled.store(now, std::memory_order_relaxed);
    if (now == before || (now <= 0 && before <= 0)) return;
    char at[32], hz[48];
    if (cap > 0) snprintf(at, sizeof at, "cap %d", cap);
    else snprintf(at, sizeof at, "Uncapped");
    if (refresh > 0) snprintf(hz, sizeof hz, "%.2f Hz", refresh / 1000.0);
    else snprintf(hz, sizeof hz, "60 Hz, the display's rate unknown");   // (as the rule counts it)
    if (now >= 2)
        logf("vk: frame generation: Auto by DLSS FG at %dx (%s, %s)", now, hz, at);
    else if (now == 1)
        logf("vk: frame generation: Auto by the renderer's own (DLSS FG's 2x does not fit %s at %s)", hz, at);
    else if (framegen_running() == 1)
        logf("vk: frame generation: Auto by the renderer's own (DLSS FG does not make frames now)");
}
int framegen_auto_dlss_why() {
    const int now = auto_dlss_settled.load(std::memory_order_relaxed);
    return now == 1 ? 1 : now == 0 && auto_dlss_off() ? 2 : 0;
}
bool framegen_auto_dlss_keeps() {
    return auto_dlss_settled.load(std::memory_order_relaxed) == 1 && auto_dlss_back.load(std::memory_order_relaxed);
}
int framegen_most() {
    return framegen_route::fg_max_made_frames(dlss_fg_most(), fsr4_fg_most(), dlss_fg_forced(), fsr4_fg_forced());
}
int framegen_now() {
    if (dlssg_active()) return 0;   // (NVIDIA Streamline makes the frames and shows them, vk_dlssg.cpp: none are this file's)
    if (headset::on()) return 0;
    // (Auto, where DLSS FG's 2x fits the display at the game's frame rate cap: DLSS-G's multiplier, as the rule settled it,
    // while DLSS-G makes the frames; else the renderer's own Auto, 1)
    if (framegen_running() == 1) {
        const int m = auto_dlss_settled.load(std::memory_order_relaxed);
        if (m >= 2 && dlss_fg_most() > 0) return m;
    }
    return framegen_capped(framegen_running(), framegen_most());
}

FgMaker framegen_maker() {
    static_assert((int)FgMaker::None == (int)framegen_route::Maker::None &&
                  (int)FgMaker::BuiltIn == (int)framegen_route::Maker::BuiltIn &&
                  (int)FgMaker::Dlss == (int)framegen_route::Maker::Dlss &&
                  (int)FgMaker::Fsr3 == (int)framegen_route::Maker::Fsr3 &&
                  (int)FgMaker::DlssPaused == (int)framegen_route::Maker::DlssPaused &&
                  (int)FgMaker::Fsr4 == (int)framegen_route::Maker::Fsr4);
    if (dlssg_active()) {   // (NVIDIA Streamline's DLSS-G, vk_dlssg.cpp: its own word on whether it makes them now)
        return static_cast<FgMaker>(framegen_route::active_fg_maker(true, dlssg_making(), false, {}));
    }
    // (none recorded for half a second: Frame generation off, or the window's presents without it)
    const bool recent = now_ns() - maker_at.load(std::memory_order_relaxed) <= 500000000;
    if (!recent) return FgMaker::None;
    const framegen_route::ObservedCounts counts{
        maker_count[(int)FgMaker::BuiltIn].load(std::memory_order_relaxed),
        maker_count[(int)FgMaker::Dlss].load(std::memory_order_relaxed),
        maker_count[(int)FgMaker::Fsr3].load(std::memory_order_relaxed),
        maker_count[(int)FgMaker::DlssPaused].load(std::memory_order_relaxed),
        maker_count[(int)FgMaker::Fsr4].load(std::memory_order_relaxed),
    };
    return static_cast<FgMaker>(framegen_route::active_fg_maker(false, 0, true, counts));
}

// The Insert menu's Frame generation is off at 0. While it was ignored, every present still copied the frame and
// reduced it to luma (framegen_record), then a second thread showed it. Open areas paid for that on a full GPU and
// gained no made frames. Auto (1) and 2x and up are the interpolation; RX_VK_FRAMEGEN=0 keeps it off entirely.
bool framegen_wanted(int menu_value, int allow) {
    return allow && menu_value >= 1;   // (1: Auto)
}

bool framegen_on() {
    static const int allow = !getenv("RX_VK_FRAMEGEN") || atoi(getenv("RX_VK_FRAMEGEN")) != 0;
    // (longshot: off while NVIDIA Streamline makes DLSS FG's frames, vk_dlssg.cpp, and with the headset)
    return framegen_wanted(framegen_running(), allow) && !dev.offscreen && !fg.failed && !dlssg_active() && !headset::on();
}

void framegen_idle(bool recorded) {
    using namespace framegen_idle_rule;
    static Counts counts;
    static uint32_t fsr4_off = 0;
    const bool on = framegen_on();
    if (!on || opts.framegen != 1) fg_auto.was_auto = false;
    if (!on || opts.framegen != 1) fg.fsr4_auto_streak = 0;
    // (FSR's own images by this present's own use of them, not by `recorded`: a set the built-in or DLSS-G made leaves them unused)
    const bool fsr_used = std::exchange(fsr_given, false);
    const bool fsr4_used = std::exchange(fsr4_given, false);
    fsr4_off = next_off(fsr4_off, on && fsr4_fg_wanted(), fsr4_used);
    if (fsr4_off >= kIdlePresents) fsr4_fg_idle();
    const bool fsr_wanted = on && fsr3fi::frames_wanted() && !fsr4_used;
    if (!fsr_wanted) fsr3fi::off();   // (a refused allocation's wait forgotten at once: on again tries at once)
    const Release due = step(counts, {on, fsr_wanted, recorded, fsr_used, fg.w != 0});
    if (due.fsr) fsr3fi::release();
    if (!due.shared) return;
    {   // (as ensure_size: the display thread done with the sets, then every queue idle)
        std::unique_lock lk(fg.mu);
        fg.cv.wait(lk, [] { return fg.jobs.empty() && !fg.sets[0].busy && !fg.sets[1].busy && !fg.sets[2].busy; });
    }
    {
        std::lock_guard qk(dev.present_mu);
        device_wait_idle_locked();
    }
    const uint64_t mb = ((uint64_t)fg.w * fg.h * 4 * (2 + 3 * (uint64_t)fg.mult)) >> 20;   // (the RGBA8 frames; lumas and flows are small)
    logf("vk: frame interpolation off: its images (%ux%u, %dx) let go, about %llu MB", fg.w, fg.h, fg.mult, (unsigned long long)mb);
    drop_size();
}

// Ultrawide's menu sides: while a menu shows, the sides of the middle 16:9 to show out of focus (1) or black (2), as
// fractions of the width, and whether the frame drew the game's world (the output effects' worldDrawn and when). The game
// side decides both (the widescreen system mod, from the programs it watches: MkwVkHost.wide_sides); the renderer only
// draws them. The middle is centred: its right edge is 1 - x0. One 8-byte atomic: frame generation's display thread reads
// it (framegen_scale) while the replay thread writes it (wide_sides_tick)
struct WideSides { float x0 = 0.0f; int side = 0; };
std::atomic<WideSides> wide_now;          // (wide_sides_tick's, each present)
std::atomic<bool> wide_possible{false};   // (the sides may show: vk_replay.cpp takes the scale pass's path for them)
std::atomic<bool> world_now{true};        // (the frame drew the world: frame generation's display thread reads it too)
bool wide_sides_possible() { return wide_possible.load(std::memory_order_relaxed); }

/// How the game presents, for the output effects (mod_gfx.h MKWVK_FX_PRESENT_*)
int fx_present(bool pq) { return pq ? MKWVK_FX_PRESENT_NATIVE : dev.hdr ? MKWVK_FX_PRESENT_EXPANDED : MKWVK_FX_PRESENT_SDR; }

FxOutputFrame fx_frame(int stage, bool pq) {
    FxOutputFrame f;
    f.stage = stage, f.present = fx_present(pq);
    const LsSettings& s = settings_now();
    f.paper_white = (float)std::clamp(s.hdr_paper_white, 80, 500), f.peak = (float)std::clamp(s.hdr_peak_brightness, 400, 10000);
    f.world = world_now.load(std::memory_order_relaxed);
    return f;
}

/// The picture's last step at dw x dh: the mods' output effects of the SDR picture (vk_effects.cpp fx_output_run; the CRT
/// filter is one, game/mods/crt). Null when none ran (the caller keeps its own picture)
VkImage output_stage(VkCommandBuffer cmd, VkImageView src, uint32_t sw, uint32_t sh, uint32_t dw, uint32_t dh, bool pq) {
    FxOutputImage o;
    if (!fx_output_run(cmd, fx_frame(MKWVK_FX_STAGE_SDR, pq), src, sw, sh, dw, dh, &o)) return VK_NULL_HANDLE;
    scale.output_view = o.view;
    return o.image;
}

VkImage framegen_scale(VkCommandBuffer cmd, VkImageView src, VkImage image, uint32_t sw, uint32_t sh, const int crop[4], uint32_t dw, uint32_t dh,
                       bool pq) {
    const WideSides wide = wide_now.load(std::memory_order_relaxed);   // (wide_sides_tick, each present)
    if (!src || !image || !sw || !sh || !dw || !dh) return VK_NULL_HANDLE;
    const PresentSourceRect source = present_source_rect(sw, sh, crop);
    if (!source.w || !source.h) return VK_NULL_HANDLE;
    // (a picture larger than the window takes the pass even with the filter Off: the blit's linear filter reads 2 x 2 of the
    // picture whatever the shrink, and fine detail shimmered)
    const bool shrink = source.w > dw || source.h > dh;
    const bool scaling = opts.upscale || wide.side || shrink;
    // (the mods' output effects of the SDR picture, the CRT filter's among them; asked while the game presents Native HDR,
    // those that take only the SDR picture are marked bypassed: never applied to PQ codes)
    const bool outfx = fx_output_any(MKWVK_FX_STAGE_SDR, fx_present(pq));
    if (!scaling && !outfx) return VK_NULL_HANDLE;
    if (scaling && !init_scale()) return VK_NULL_HANDLE;
    // (pq: the game's own HDR10 picture (Native HDR), PQ codes in RGB10A2. Scaled into RGB10A2 images by fg_scale_pq: through
    // the RGBA8 ones its codes lost two bits, banding in the dark. Without that pass it is shown unscaled. The images made for
    // the other format are made again)
    if (pq && !scale.pq_tried) {
        scale.pq_tried = true;
        const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        if (!make_pipe(scale.pipe_pq, BUILTIN_SPV_ARGS(FG_SCALE_PQ_COMP_SPV), {S, I, S}, 32))
            logf("vk: the 10-bit window scaling pass could not be made: Native HDR's picture is shown unscaled");
    }
    if (pq && !scale.pipe_pq.pipe) return VK_NULL_HANDLE;
    if (scale.pq != pq) {
        scale.pq = pq;
        scale.cropped_w = scale.cropped_h = scale.scaled_w = scale.scaled_h = scale.small_w = scale.small_h = 0;
    }
    const VkFormat format = pq ? VK_FORMAT_A2B10G10R10_UNORM_PACK32 : VK_FORMAT_R8G8B8A8_UNORM;
    const Pipe& pipe = pq ? scale.pipe_pq : scale.pipe;
    // With no window effect, the output effects themselves map the finished game image to the output pixel grid.
    // They take no crop UVs, so materialize scale.cropped only on this effects-only cropped route.
    if (!scaling) {
        if (source.x || source.y || source.w != sw || source.h != sh) {
            const uint32_t cw = source.w, ch = source.h;
            if (scale.cropped_w != cw || scale.cropped_h != ch) {
                {
                    std::lock_guard qk(dev.present_mu);
                    device_wait_idle_locked();
                }
                drop_img(scale.cropped);
                scale.cropped_w = scale.cropped_h = 0;
                if (!make_img(scale.cropped, cw, ch, format, VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
                    drop_img(scale.cropped);
                    return VK_NULL_HANDLE;
                }
                scale.cropped_w = cw, scale.cropped_h = ch;
                to_general(cmd, scale.cropped.image);
            }
            if (pq) {
                VkImageCopy c{};
                c.srcSubresource = c.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                c.srcOffset = {(int)source.x, (int)source.y, 0};
                c.extent = {cw, ch, 1};
                vkCmdCopyImage(cmd, image, VK_IMAGE_LAYOUT_GENERAL, scale.cropped.image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
            } else {
                VkImageBlit b{};
                b.srcSubresource = b.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
                b.srcOffsets[0] = {(int)source.x, (int)source.y, 0};
                b.srcOffsets[1] = {(int)(source.x + cw), (int)(source.y + ch), 1};
                b.dstOffsets[1] = {(int)cw, (int)ch, 1};
                vkCmdBlitImage(cmd, image, VK_IMAGE_LAYOUT_GENERAL, scale.cropped.image, VK_IMAGE_LAYOUT_GENERAL, 1, &b, VK_FILTER_NEAREST);
            }
            full_barrier(cmd);
            src = scale.cropped.view;
        }
        return output_stage(cmd, src, source.w, source.h, dw, dh, pq);
    }
    if (scale.scaled_w != dw || scale.scaled_h != dh) {
        {
            std::lock_guard qk(dev.present_mu);   // (the queue is idle only while nothing else submits to it)
            device_wait_idle_locked();
        }
        drop_img(scale.scaled);
        scale.scaled_w = scale.scaled_h = 0;
        // (sampled too: with HDR on, framegen_hdr reads the scaled picture through a sampler. Without the usage that read is
        // undefined, and a window filter gave a black, grey or purple HDR picture where none did not)
        if (!make_img(scale.scaled, dw, dh, format,
                      VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT)) {
            drop_img(scale.scaled);
            return VK_NULL_HANDLE;
        }
        scale.scaled_w = dw, scale.scaled_h = dh;
        to_general(cmd, scale.scaled.image);
    }
    // (the window at the checked picture's own size, one picture pixel a window pixel: Catmull-Rom's and Lanczos' weights
    // are 0 at every other pixel there, so their 16 taps and weights a pixel came to the picture's own pixel, within less
    // than half an 8-bit step (gpu/vk/tests/framegen/fg_scale.cpp): the pass reads that pixel instead, exactly (fg_scale.comp's
    // mode 3, one texelFetch). Not beside an ultrawide menu, either side: its soft edge mixes the filter's own result)
    const bool one_to_one = source.w == dw && source.h == dh && !wide.side;
    const int filter = opts.upscale;   // (read once: the pass's mode and its log line, as the menu may change it meanwhile)
    struct { int mode; float x0, x1; int side; int crop[4]; } pc{
        one_to_one ? 3 : filter, wide.x0, 1.0f - wide.x0, wide.side,
        {(int)source.x, (int)source.y, (int)source.w, (int)source.h}};
    if (wide.side == 1) {   // (the blurred sides: first the picture at 1/8, each pixel the mean of its 8 x 8, which they blur)
        // (the checked source rectangle, as the crop above: the picture src now holds)
        const uint32_t smw = std::max(1u, source.w / 8), smh = std::max(1u, source.h / 8);
        if (scale.small_w != smw || scale.small_h != smh) {
            {
                std::lock_guard qk(dev.present_mu);
                device_wait_idle_locked();
            }
            drop_img(scale.small);
            scale.small_w = scale.small_h = 0;
            if (!make_img(scale.small, smw, smh, format, VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT)) {
                drop_img(scale.small);
                return VK_NULL_HANDLE;
            }
            scale.small_w = smw, scale.small_h = smh;
            to_general(cmd, scale.small.image);
        }
        pc.side = 3;   // (fg_scale.comp: make the small copy)
        pass(cmd, pipe, {{src, scale.linear}, {scale.small.view, VK_NULL_HANDLE}, {src, scale.linear}}, smw, smh, &pc, sizeof pc);
        full_barrier(cmd);
        pc.side = 1;
    }
    pass(cmd, pipe, {{src, scale.linear}, {scale.scaled.view, VK_NULL_HANDLE}, {wide.side == 1 ? scale.small.view : src, scale.linear}},
         dw, dh, &pc, sizeof pc);
    static const bool report = env_on("RX_VK_UPSCALE_LOG");
    static bool reported = false;
    if (report && !reported) {
        reported = true;
        logf("vk: upscale dispatched: mode %d (the filter %d), source %ux%u, "
             "crop request %d,%d %dx%d, destination %ux%u",
             pc.mode, filter, sw, sh, crop ? crop[0] : 0, crop ? crop[1] : 0,
             crop ? crop[2] : (int)sw, crop ? crop[3] : (int)sh, dw, dh);
    }
    if (outfx)
        if (const VkImage filtered = output_stage(cmd, scale.scaled.view, dw, dh, dw, dh, pq)) return filtered;
    scale.output_view = scale.scaled.view;
    return scale.scaled.image;
}

VkImageView framegen_scaled_view() { return scale.output_view; }

/// (longshot) The Insert menu's HDR: src's crop to a dw x dh HDR10 image (PQ, Rec. 2020, 10 bits), to be copied into an HDR10
/// swapchain's image as the SDR picture is (shaders/hdr_encode.comp); null when it cannot be made (then the SDR picture;
/// Native's scaled picture, else black).
/// src is the SDR picture, expanded, or with pq the game's own HDR10 picture (Native); either graded by the HDR contrast row
VkImage framegen_hdr(VkCommandBuffer cmd, VkImageView src, uint32_t sw, uint32_t sh, const int crop[4], uint32_t dw, uint32_t dh,
                     bool pq) {
    if (!src || !sw || !sh || !dw || !dh) return VK_NULL_HANDLE;
    const PresentSourceRect source = present_source_rect(sw, sh, crop);
    if (!source.w || !source.h) return VK_NULL_HANDLE;
    if (!hdr.init) {
        hdr.init = hdr.failed = true;
        const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        if (dev.push_descriptor && vkCmdPushDescriptorSetKHR && init_scale() &&
            make_pipe(hdr.pipe, BUILTIN_SPV_ARGS(HDR_ENCODE_COMP_SPV), {S, I}, 48))
            hdr.failed = false;
        else
            logf("vk: HDR: the HDR pass could not be made: SDR");
    }
    if (hdr.failed) return VK_NULL_HANDLE;
    if (hdr.w != dw || hdr.h != dh) {
        {
            std::lock_guard qk(dev.present_mu);
            device_wait_idle_locked();
        }
        drop_img(hdr.out);
        hdr.w = hdr.h = 0;
        if (!make_img(hdr.out, dw, dh, VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT)) {
            drop_img(hdr.out);
            static bool told;
            if (!told) told = true, logf("vk: HDR: no 10-bit storage image on this GPU: SDR");
            return VK_NULL_HANDLE;
        }
        hdr.w = dw, hdr.h = dh;
        to_general(cmd, hdr.out.image);
    }
    const float x0 = source.x / (float)sw, y0 = source.y / (float)sh;
    const float x1 = (source.x + source.w) / (float)sw, y1 = (source.y + source.h) / (float)sh;
    // (hdr_encode.comp's push constants: the crop, paper white, peak, knee, mode, contrast, exposure (1: none), pad)
    const LsSettings& s = settings_now();
    const struct { float uv[4]; float white, peak, knee, mode, contrast, exposure, pad0, pad1; } pc{
        {x0, y0, x1, y1}, (float)std::clamp(s.hdr_paper_white, 80, 500), (float)std::clamp(s.hdr_peak_brightness, 400, 10000), 0.6f,
        pq ? 1.0f : 0.0f, std::clamp(s.hdr_contrast, 50, 200) / 100.0f, 1.0f, 0.0f, 0.0f};
    // (the mods' output effects that take nits: the picture graded into linear nits (hdr_nits.comp, hdr_encode.comp's light
    // before PQ), their passes over it, then PQ (hdr_pq.comp). Without one, the one pass as before)
    if (fx_output_any(MKWVK_FX_STAGE_NITS, fx_present(pq))) {
        if (!hdr.nits_tried) {
            hdr.nits_tried = true;
            const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
            if (!make_pipe(hdr.nits_pipe, BUILTIN_SPV_ARGS(HDR_NITS_COMP_SPV), {S, I}, 48) ||
                !make_pipe(hdr.nits32_pipe, BUILTIN_SPV_ARGS(HDR_NITS32_COMP_SPV), {S, I}, 48) ||
                !make_pipe(hdr.pq_pipe, BUILTIN_SPV_ARGS(HDR_PQ_COMP_SPV), {S, I}, 0))
                logf("vk: HDR: the passes in nits could not be made: the output effects that take nits are not drawn");
        }
        // (half floats, or full ones while an effect asks for them on a GPU that is not small: only then this image's size doubles)
        const VkFormat nf = fx_output_nits_format(fx_present(pq));
        if (hdr.nits_pipe.pipe && hdr.pq_pipe.pipe && (hdr.nits_w != dw || hdr.nits_h != dh || hdr.nits_format != nf)) {
            {
                std::lock_guard qk(dev.present_mu);
                device_wait_idle_locked();
            }
            drop_img(hdr.nits);
            hdr.nits_w = hdr.nits_h = 0;
            if (make_img(hdr.nits, dw, dh, nf, VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT)) {
                hdr.nits_w = dw, hdr.nits_h = dh, hdr.nits_format = nf;
                to_general(cmd, hdr.nits.image);
            } else {
                drop_img(hdr.nits);
            }
        }
        if (hdr.nits_w == dw && hdr.nits_h == dh && hdr.nits.view) {
            const Pipe& np = hdr.nits_format == VK_FORMAT_R32G32B32A32_SFLOAT ? hdr.nits32_pipe : hdr.nits_pipe;
            pass(cmd, np, {{src, scale.linear}, {hdr.nits.view, VK_NULL_HANDLE}}, dw, dh, &pc, sizeof pc);
            FxOutputImage o;
            const VkImageView light = fx_output_run(cmd, fx_frame(MKWVK_FX_STAGE_NITS, pq), hdr.nits.view, dw, dh, dw, dh, &o)
                                          ? o.view : hdr.nits.view;
            pass(cmd, hdr.pq_pipe, {{light, scale.linear}, {hdr.out.view, VK_NULL_HANDLE}}, dw, dh);
            return hdr.out.image;
        }
    }
    pass(cmd, hdr.pipe, {{src, scale.linear}, {hdr.out.view, VK_NULL_HANDLE}}, dw, dh, &pc, sizeof pc);
    return hdr.out.image;
}

VkImage framegen_made_image(uint32_t* w, uint32_t* h, int* index) {
    if (!fg.recorded || !fg.recorded->made) return VK_NULL_HANDLE;
    *w = fg.w, *h = fg.h;
    // (RX_VK_SHOT_MADE=all: each shot the next of the set's made frames in turn, so a run of shots has every place)
    static const bool all = [] { const char* e = getenv("RX_VK_SHOT_MADE"); return e && !strcmp(e, "all"); }();
    static int turn = 0;
    const int k = all ? turn++ % fg.recorded->made : 0;
    if (index) *index = all ? k : -1;
    return fg.recorded->show_image[k];
}

namespace {
/// (longshot, #1075) Whether NVIDIA DLSS Frame Generation through NGX makes this present's frames, so it is given the
/// picture from before the HUD (vk_dlss.h DlssFgHud): its switch on (dlss_fg_hudless_wanted), DLSS FG asked and running on
/// a temporal Upscaler (dlss_fg_most: 0 otherwise, and before NGX's answer), at a multiplier of 2 or more, a Fixed one or
/// Auto's by DLSS FG (framegen_now: 1 at the renderer's own Auto, 0 while
/// NVIDIA Streamline makes them, which this file's sets do not)
bool dlss_fg_takes_hud() {
    if (!dlss_fg_hudless_wanted()) return false;
    const int dlss_most = dlss_fg_most();
    return dlss_most > 0 && framegen_route::dlss_ngx_needs_hudless(true, dlss_most, framegen_now());
}
/// (longshot, #1075) Whether NVIDIA DLSS Frame Generation through NVIDIA Streamline makes the frames now, so it is given the
/// picture from before the HUD too (vk_dlssg.h dlssg_hudless): its switch on (dlssg_hudless_wanted) and DLSS-G making them
/// (dlssg_making 1: not paused, not off), the Insert menu closed (DLSS-G is off under it). Its sets are not this file's (framegen_on is false meanwhile): the HUD-less
/// picture is made at the present, in the form the swapchain image has the picture (framegen_hudless_for_dlssg)
bool dlssg_takes_hud() {
    if (!dlssg_hudless_wanted()) return false;
    const int making = dlssg_making();
    return making == 1 && framegen_route::dlssg_needs_hudless(true, making, ui_modal());
}
} // namespace

/// (longshot, #1075; declared where it is used, vk_draw.cpp upscale_picture) Whether the HUD copies are made
/// (framegen_hud_before, hud_source): for AMD FSR 3.1's frame interpolation where it is asked (vk_fsr3fi.h frames_wanted:
/// FSR 3.1 FG, and DLSS FG's fallback), for AMD FSR 4 Frame Generation (fsr4_fg_wanted), and for NVIDIA DLSS Frame Generation's
/// HUD-less picture while it makes the frames, through NGX (dlss_fg_takes_hud, vk_dlss.h DlssFgHud) or through Streamline
/// (dlssg_takes_hud, vk_dlssg.h dlssg_hudless)
bool framegen_hud_wanted() {
    return framegen_route::fg_needs_hudless([] { return fsr3fi::frames_wanted() != 0; }, fsr4_fg_wanted, dlss_fg_takes_hud,
                                            dlssg_takes_hud);
}

// (longshot) The HUD for AMD FSR 3.1's frame interpolation. The game draws its HUD (hearts, minimap, button
// prompts) into the same picture as the scene, after its gameplay upscale, and has no HUD-less colour. Guessing the HUD
// as the pixels the same in both frames while the scene moves fails for the see-through parts (the minimap, the prompts'
// backing), the soft edges and anything animated, which are moved with the scene: a HUD that smears and shakes with every
// turn of the camera. So the picture is copied just after the upscale wrote
// it (framegen_hud_before, from vk_draw.cpp's dispatch of the upscale, whoever drew it); at the present what differs from
// that copy is the HUD, marked in the interpolation source's alpha (shaders/fg_hud.comp), and the interpolation keeps
// those pixels where they are (vk_fsr3fi.h Inputs::hud_mask). A frame without the copy (no gameplay upscale: a menu, a
// movie) keeps the guess.
// The mark alone still lets the HUD smear: the frame before's HUD stays in the interpolation's previous
// source and is dragged with the scene, and the inpainting spreads the HUD's colours into the holes a turn opens beside it.
// So the copy itself, cropped as the frame (hud.hudless), is what FSR 3.1 interpolates: its own HUD-less colour, the HUD in
// neither frame, and this frame's HUD laid over the made frame after, where the presented frame differs from it
// (vk_fsr3fi.h Inputs::present; RX_VK_FSR_FG_HUDLESS=0: the mark alone). The copy only where the HUD is: elsewhere the
// presented frame's own pixels, or FSR 3.1 finds the two different everywhere (the copy is from before the game's last
// pass) and every made frame is the presented one (shaders/fg_hud.comp).
// Laid over whole, the presented pixel still brings this frame's scene with it wherever the HUD lets the scene through
// (the hearts' glow, the item box's shadow, the faint icons, the minimap): a halo of the real frame's background around
// every HUD element of every made frame. So how see-through each HUD pixel is (T) is learned from frame to frame,
// the HUD staying where it is while the scene behind it moves (shaders/fg_hud_layer.comp: hud.layer, the HUD's own colour
// and T); FSR 3.1 is given the HUD-less colour as its present too, so it lays nothing over its made frames, and the HUD goes
// over each made frame's own scene (shaders/fg_hud_composite.comp); where T is not known, the presented pixel
// (RX_VK_FSR_FG_HUD_LAYER=0: everywhere, for an A/B).
// NVIDIA DLSS Frame Generation through NGX can have the same trouble, the HUD moved with the scene in the frames it
// makes (#1075), and takes the same remedy: the HUD-less copy is its HUDLess, the back buffer itself wherever no HUD is
// (framegen_record: vk_dlss.h DlssFgHud; RX_VK_DLSS_FG_HUDLESS=0: the frame alone, as before). The copies are made for it
// too where FSR 3.1 does not ask for them (framegen_hud_wanted). With its UI recomposition (RX_VK_DLSS_FG_UIR=1) it is
// given the HUD alone as well (hud_ui, shaders/fg_hud_ui.comp: from the mask, and from the layer where T is known), and lays
// it back over its made frames itself. In Native HDR the copies are the game's linear picture and the frame is its own
// HDR10 picture: the scene under the HUD is encoded as HDR10 too, as Longshot's own HDR10 output encodes a linear
// picture (hudless_pq, shaders/fg_hudless_pq.comp: PQ of Rec. 2020 at the paper white, as hdr_encode.comp).
// NVIDIA DLSS Frame Generation through NVIDIA Streamline (vk_dlssg.cpp) makes its frames from the swapchain image at its
// present, where frame generation here is off: it is given the same HUD-less picture (kBufferTypeHUDLessColor), from a copy
// of the frame of its own (hud.frame), taken the way the picture itself goes into the swapchain image (the window's scale,
// the HDR pass) into an image of the swapchain's size and format (hud.bb: framegen_hudless_for_dlssg, from vk_replay.cpp's
// present; RX_VK_DLSSG_HUDLESS=0: the swapchain image alone, as before).
namespace {
struct HudState {
    std::mutex mu;   // (framegen_hud_before is called from the replay's workers)
    bool init = false, failed = false;
    Pipe mask_pq;
    bool mask_pq_failed = false;
    VkFormat source_format = VK_FORMAT_UNDEFINED;
    Pipe mask;
    // (the picture after the upscale, and as presented: its format and size; two of each, this frame's at k and the frame
    // before's at k ^ 1, for the HUD layer's fit: prev says the frame before's are there and its pair)
    Img before[2], after[2];
    int k = 0;
    bool prev = false;
    Pipe fit_pipe, over_pipe, fit_pipe_rgba8, over_pipe_rgba8;
    bool layer_failed = false;
    bool layer_hdr = false;
    Img fit;     // (the HUD layer's fit, kept from frame to frame: the crop's size, RGBA16F)
    Img layer;   // (the HUD's colour and how see-through it is, the crop's size, RGBA8 in SDR / RGBA16F in HDR)
    bool layered = false;   // (this present's layer made: fsr3fi_frames lays the HUD over the made frames with it)
    uint64_t layers = 0;    // (presents with it: the 600-present line)
    Img source;          // (the interpolation source: the frame's crop in fg.color_format, the HUD's alpha 0)
    Img hudless;         // (the same crop of the picture before the HUD, FSR 3.1's HUD-less colour, DLSS-G's HUDLess)
    Pipe ui_pipe;        // (DLSS-G's UI recomposition, RX_VK_DLSS_FG_UIR=1: hud_ui)
    bool ui_failed = false;
    Img ui;              // (the HUD alone, the crop's size, RGBA8: its colour premultiplied, how opaque it is)
    bool ui_ready = false;   // (this present's made: framegen_record gives it to DLSS-G)
    // (Native HDR, DLSS-G's HUD-less colour: hudless_pq, shaders/fg_hudless_pq.comp; pq_made: this present's encoded so)
    Pipe pq_pipe;
    bool pq_failed = false, pq_told = false;
    bool pq_made = false;
    // (NVIDIA Streamline's DLSS-G, framegen_hudless_for_dlssg: the frame's crop copied as framegen_record copies it (hud.frame,
    // with the HUD passes' own nearest sampler where frame generation's is not made), and the HUD-less picture in the
    // swapchain image's form (hud.bb, its size and format)
    Pipe frame_copy;
    VkSampler nearest = VK_NULL_HANDLE;
    bool sl_failed = false, sl_fx_told = false;
    bool frame_failed = false, bb_failed = false;   // (not made at this size: tried again at another)
    bool sl_unused = false;   // (the last present could not use a copy before the HUD: framegen_hud_before makes none)
    Img frame, bb;
    VkFormat frame_format = VK_FORMAT_UNDEFINED, bb_format = VK_FORMAT_UNDEFINED;
    uint32_t frame_w = 0, frame_h = 0, bb_w = 0, bb_h = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint32_t pw = 0, ph = 0, sw = 0, sh = 0;
    VkImage picture = VK_NULL_HANDLE;   // (the picture copied: framegen_hud_before's, its image)
    const Texture* tex = nullptr;       // (and its texture, at gpu: not read unless texture_alive finds it still there)
    uint64_t gpu = 0;
    bool fresh = false;                 // (copied since the last present)
    bool ready = false;                 // (this present's source made: fsr3fi_frames gives it)
    struct Dead {
        uint64_t frame, value;
        Img img;
    };
    std::vector<Dead> dead;   // (images replaced, freed once the GPU is past them)
    bool told = false;
    uint64_t marked = 0;                // (presents given to FSR 3.1 with the HUD marked: its 600-present line)
} hud;

void hud_retire(Img& i) {
    if (i.image) hud.dead.push_back({texture_frame_no(), vk_retirement_value(), i});
    i = {};
}
void hud_free_dead() {
    const uint64_t now = texture_frame_no(), done = vk_timeline_completed();
    for (size_t i = 0; i < hud.dead.size();) {
        if (now - hud.dead[i].frame > 4 && hud.dead[i].value && done >= hud.dead[i].value) {
            drop_img(hud.dead[i].img);
            hud.dead[i] = hud.dead.back();
            hud.dead.pop_back();
        } else {
            i++;
        }
    }
}
bool hud_image(VkCommandBuffer cmd, Img& i, uint32_t w, uint32_t h, VkFormat f, VkImageUsageFlags usage) {
    if (i.image) return true;
    if (!make_img(i, w, h, f, usage)) return false;
    to_general(cmd, i.image);
    return true;
}
/// The nearest sampler of the HUD passes: frame generation's (init), else, while NVIDIA Streamline makes the frames and
/// frame generation here never started, one of the HUD's own (hud.nearest). Null: none could be made
VkSampler hud_nearest() {
    if (fg.nearest) return fg.nearest;
    if (!hud.nearest) {
        VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
        si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
        si.maxLod = 0.25f;
        if (vkCreateSampler(dev.device, &si, nullptr, &hud.nearest) != VK_SUCCESS) hud.nearest = VK_NULL_HANDLE;
    }
    return hud.nearest;
}

/// Whether the HUD goes over FSR 3.1's made frames by its layer (RX_VK_FSR_FG_HUD_LAYER, read once): with the HUD-less
/// colour only (RX_VK_FSR_FG_HUDLESS)
bool hud_layer_wanted() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_FSR_FG_HUD_LAYER");
        return !(e && *e && atoi(e) == 0);
    }();
    return on;
}
bool hudless_wanted(bool native_pq) {
    // The game captures the HUD's linear target before its HDR encode. Treating that colour as PQ
    // corrupts both the HUD-less input and the learned layer. Use the mask with the game's PQ present.
    if (native_pq) return false;
    static const bool on = [] {
        const char* e = getenv("RX_VK_FSR_FG_HUDLESS");
        return !(e && *e && atoi(e) == 0);
    }();
    return on;
}

VkFormat hud_layer_format(bool hdr_active) {
    return hdr_active ? VK_FORMAT_R16G16B16A16_SFLOAT : VK_FORMAT_R8G8B8A8_UNORM;
}

/// The HUD layer of this present (hud.layer, shaders/fg_hud_layer.comp), from this frame's pictures and the frame before's:
/// how see-through the HUD is where it is known. False: none (the HUD laid over the made frames whole, as presented)
bool hud_layer(VkCommandBuffer cmd, int x0, int y0, uint32_t w, uint32_t h, bool hdr_layer) {
    if (hud.layer_failed || !hud_layer_wanted()) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    Pipe& fit_pipe = hdr_layer ? hud.fit_pipe : hud.fit_pipe_rgba8;
    Pipe& over_pipe = hdr_layer ? hud.over_pipe : hud.over_pipe_rgba8;
    if (!fit_pipe.pipe) {
        const bool ok = hdr_layer
                            ? make_pipe(fit_pipe, BUILTIN_SPV_ARGS(FG_HUD_LAYER_COMP_SPV), {S, S, S, S, I, I}, 20) &&
                                  make_pipe(over_pipe, BUILTIN_SPV_ARGS(FG_HUD_COMPOSITE_COMP_SPV), {I, S, S}, 12)
                            : make_pipe(fit_pipe, BUILTIN_SPV_ARGS(FG_HUD_LAYER_RGBA8_COMP_SPV), {S, S, S, S, I, I}, 20) &&
                                  make_pipe(over_pipe, BUILTIN_SPV_ARGS(FG_HUD_COMPOSITE_RGBA8_COMP_SPV), {I, S, S}, 12);
        if (!ok) {
            drop_pipe(fit_pipe);
            drop_pipe(over_pipe);
            hud.layer_failed = true;
            logf("vk: fsr3fi: the HUD layer's pipelines were not made: the HUD laid over the made frames as presented");
            return false;
        }
    }
    if (hud.layer.image && hud.layer_hdr != hdr_layer) hud_retire(hud.layer);
    hud.layer_hdr = hdr_layer;
    const VkImageUsageFlags rw = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    if (!hud_image(cmd, hud.fit, w, h, VK_FORMAT_R16G16B16A16_SFLOAT, rw) ||
        !hud_image(cmd, hud.layer, w, h, hud_layer_format(hdr_layer), rw)) {
        hud.layer_failed = true;
        logf("vk: fsr3fi: the HUD layer's images (%ux%u) were not made: the HUD laid over the made frames as presented", w, h);
        return false;
    }
    const int k = hud.k, j = hud.prev ? k ^ 1 : k;   // (no frame before: this frame's bound in its place, not read)
    const int32_t pc[5] = {x0, y0, (int32_t)w, (int32_t)h, hud.prev ? 1 : 0};
    pass(cmd, fit_pipe,
         {{hud.before[k].view, fg.nearest},
          {hud.after[k].view, fg.nearest},
          {hud.before[j].view, fg.nearest},
          {hud.after[j].view, fg.nearest},
          {hud.fit.view, VK_NULL_HANDLE},
          {hud.layer.view, VK_NULL_HANDLE}},
         w, h, pc, sizeof pc);
    if (hud.layers++ == 0)
        logf("vk: fsr3fi: the HUD laid over the made frames by how see-through it is, learned from frame to frame (%ux%u)", w,
             h);
    return true;
}

/// (#1075, RX_VK_DLSS_FG_UIR=1) The HUD alone for NVIDIA DLSS Frame Generation's UI recomposition (hud.ui,
/// shaders/fg_hud_ui.comp), from this present's frame, its HUD-less copy and mask (hud_source's) and, when it was made
/// this present (layered), the HUD layer: how opaque each HUD pixel is where its see-through amount is known, else 1.
/// False: none (DLSS-G given the HUD-less picture alone)
bool hud_ui(VkCommandBuffer cmd, VkImageView frame, uint32_t w, uint32_t h, bool layered) {
    if (hud.ui_failed) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    if (!hud.ui_pipe.pipe && !make_pipe(hud.ui_pipe, BUILTIN_SPV_ARGS(FG_HUD_UI_COMP_SPV), {S, S, S, S, I}, 12)) {
        hud.ui_failed = true;
        logf("vk: DLSS Frame Gen (NGX): the HUD's UI pipeline was not made: the HUD-less picture alone");
        return false;
    }
    if (!hud_image(cmd, hud.ui, w, h, VK_FORMAT_R8G8B8A8_UNORM, VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT)) {
        hud.ui_failed = true;
        logf("vk: DLSS Frame Gen (NGX): the HUD's UI image (%ux%u) was not made: the HUD-less picture alone", w, h);
        return false;
    }
    // (the layer's kind: 0 none this present (its binding the mask's, not read), 1 RGBA16F, 2 SDR's packed RGBA8)
    const int32_t pc[3] = {(int32_t)w, (int32_t)h, layered ? (hud.layer_hdr ? 1 : 2) : 0};
    pass(cmd, hud.ui_pipe,
         {{frame, fg.nearest},
          {hud.hudless.view, fg.nearest},
          {hud.source.view, fg.nearest},
          {layered ? hud.layer.view : hud.source.view, fg.nearest},
          {hud.ui.view, VK_NULL_HANDLE}},
         w, h, pc, sizeof pc);
    return true;
}

/// (#1075, Native HDR) DLSS-G's HUD-less colour encoded as HDR10, as the frame is
/// (shaders/fg_hudless_pq.comp: under the HUD, hud.hudless written again from the linear scene, PQ of Rec. 2020 at the
/// paper white the game is given). True: this present's HUD-less colour is encoded so (pq_made)
bool hudless_pq(VkCommandBuffer cmd, int x0, int y0, uint32_t w, uint32_t h) {
    if (hud.pq_failed) return false;
    const char* who = dlssg_takes_hud() ? "Streamline DLSS Frame Generation"
                    : dlss_fg_takes_hud() ? "DLSS Frame Gen (NGX)"
                                          : "AMD FSR 4 FG";
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    if (!hud.pq_pipe.pipe && !make_pipe(hud.pq_pipe, BUILTIN_SPV_ARGS(FG_HUDLESS_PQ_COMP_SPV), {S, S, I}, 20)) {
        hud.pq_failed = true;
        logf("vk: %s: Native HDR: the HUD-less colour's pipeline was not made: no HUD-less picture there", who);
        return false;
    }
    const float white = (float)std::clamp(settings_now().hdr_paper_white, 80, 500);   // (as the game is given it: hdr_paper_white)
    struct {
        int32_t x0, y0, w, h;
        float white;
    } pc{x0, y0, (int32_t)w, (int32_t)h, white};
    const int k = hud.k;
    const VkSampler nearest = hud_nearest();
    pass(cmd, hud.pq_pipe, {{hud.before[k].view, nearest}, {hud.after[k].view, nearest}, {hud.hudless.view, VK_NULL_HANDLE}},
         w, h, &pc, sizeof pc);
    if (!hud.pq_told) {
        hud.pq_told = true;
        logf("vk: %s: Native HDR: the HUD-less picture under the HUD encoded as HDR10 (PQ of Rec. 2020 at paper white %.0f "
             "nits)", who, white);
    }
    return true;
}

/// This present's interpolation source with the HUD marked (hud.source), from the game's frame cropped into frame (in
/// frame_format: framegen_record's fg.frames[cur], or Streamline's hud.frame; at x0, y0 of the presented picture, sw x sh):
/// when this frame's upscale filled the presented texture, or for FSR 3.1 its zero-origin crop. False: the frame as it is,
/// the HUD guessed. And its HUD layer (hud_layer: hud.layered)
bool hud_source(VkCommandBuffer cmd, VkImageView frame, VkFormat frame_format, uint32_t sw, uint32_t sh, int x0, int y0,
                uint32_t w, uint32_t h, bool pq) {
    std::lock_guard lk(hud.mu);
    hud_free_dead();
    hud.ready = hud.layered = hud.ui_ready = hud.pq_made = false;
    const bool fresh = hud.fresh;
    hud.fresh = false;
    const int k = hud.k;
    // FSR 3.1 can use a compact capture that covers a zero-origin crop of the presented texture.
    const bool covers_present = hud.pw == sw && hud.ph == sh;
    const bool covers_crop = x0 == 0 && y0 == 0 && hud.pw == w && hud.ph == h;
    if (!fresh || hud.failed || !hud.picture ||
        !(covers_present ? framegen_hud_wanted() : covers_crop && (fsr3fi::frames_wanted() || fsr4_fg_wanted())) ||
        !texture_alive(hud.gpu, hud.tex, hud.picture))   // (the picture destroyed since, or moved: nothing to copy from)
        return hud.prev = false;
    if (!hud.init) {
        hud.init = true;
        const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        if (!make_pipe(hud.mask, BUILTIN_SPV_ARGS(FG_HUD_COMP_SPV), {S, S, S, I, I}, 20)) {
            hud.failed = true;
            logf("vk: fsr3fi: the HUD mask's pipeline was not made: the HUD guessed");
            return hud.prev = false;
        }
    }
    if (pq && hud.mask_pq_failed) return hud.prev = false;
    if (pq && !hud.mask_pq.pipe) {
        const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        if (!make_pipe(hud.mask_pq, BUILTIN_SPV_ARGS(FG_HUD_PQ_COMP_SPV), {S, S, S, I, I}, 20)) {
            hud.mask_pq_failed = true;
            logf("vk: fsr3fi: the 10-bit HUD mask pipeline was not made; using the 10-bit frame without a HUD mask");
            return hud.prev = false;
        }
    }
    if (hud.sw != w || hud.sh != h || hud.source_format != frame_format) {   // (the layer's fit is the crop's: started again)
        hud_retire(hud.source), hud_retire(hud.hudless), hud_retire(hud.fit), hud_retire(hud.layer), hud_retire(hud.ui);
        hud.sw = w, hud.sh = h, hud.source_format = frame_format, hud.prev = false;
    }
    const VkImageUsageFlags rw = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
    if (!hud_image(cmd, hud.after[k], hud.pw, hud.ph, hud.format, VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT) ||
        !hud_image(cmd, hud.source, w, h, frame_format, rw | VK_IMAGE_USAGE_TRANSFER_SRC_BIT) ||
        !hud_image(cmd, hud.hudless, w, h, frame_format, rw | VK_IMAGE_USAGE_TRANSFER_SRC_BIT)) {
        hud.failed = true;
        logf("vk: fsr3fi: the HUD mask's images (%ux%u) were not made: the HUD guessed", w, h);
        return hud.prev = false;
    }
    full_barrier(cmd);   // (the picture's last writes and reads, and the last readers of this source)
    const VkImageCopy c{{VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0},
                        {hud.pw, hud.ph, 1}};
    vkCmdCopyImage(cmd, hud.picture, VK_IMAGE_LAYOUT_GENERAL, hud.after[k].image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
    full_barrier(cmd);
    // (pq: the native HDR picture, already encoded as the frame is; else linear, sRGB-encoded under the HUD: fg_hud.comp)
    const int32_t pc[5] = {x0, y0, (int32_t)w, (int32_t)h, pq ? 1 : 0};
    const VkSampler nearest = hud_nearest();
    pass(cmd, pq ? hud.mask_pq : hud.mask,
         {{frame, nearest},
          {hud.before[k].view, nearest},
          {hud.after[k].view, nearest},
          {hud.source.view, VK_NULL_HANDLE},
          {hud.hudless.view, VK_NULL_HANDLE}},
         w, h, pc, sizeof pc);
    if (!hud.told) {
        hud.told = true;
        logf("vk: fsr3fi: the HUD marked for it: what the game drew over its picture after the upscale (%ux%u, format %d)",
             hud.pw, hud.ph, (int)hud.format);
    }
    // (the HUD layer: FSR 3.1's, and DLSS-G's UI recomposition's through NGX. Not for DLSS-G's HUD-less picture alone,
    // through NGX or Streamline, which needs no more than the mask pass made; in Native HDR that encoded as the game's
    // frame is, hudless_pq)
    const bool ngx = dlss_fg_takes_hud(), dlss = ngx || dlssg_takes_hud(), uir = !pq && ngx && dlss_fg_uir();
    hud.layered = ((hudless_wanted(pq) && (fsr3fi::frames_wanted() || fsr4_fg_wanted())) || uir) &&
                  hud_layer(cmd, x0, y0, w, h, pq || dev.hdr || opts.hdr != 0);
    hud.ui_ready = uir && hud_ui(cmd, frame, w, h, hud.layered);
    hud.pq_made = pq && (dlss || (fsr4_fg_wanted() && hudless_wanted(false))) && hudless_pq(cmd, x0, y0, w, h);
    // (a fit uses the preceding pair only if its layer ran; a Native HDR capture must not feed the next sRGB fit)
    hud.prev = hud.layered;
    hud.k ^= 1;
    hud.marked++;
    return hud.ready = true;
}

/// (#1075) This present's HUD for NVIDIA DLSS Frame Generation (vk_dlss.h DlssFgHud), into out: the picture from before
/// the HUD when hud_source made it this present, so DLSS-G moves the scene and not the HUD; with its UI recomposition the
/// HUD alone too. In Native HDR once it was encoded as HDR10, as the frame is (hudless_pq: the copy is the game's
/// linear picture). Null: none (no copy this present: a menu, a movie; RX_VK_DLSS_FG_HUDLESS=0)
const DlssFgHud* hud_for_dlss_fg(bool native_pq, DlssFgHud& out) {
    if (!hud.ready || !dlss_fg_hudless_wanted() || (native_pq && !hud.pq_made)) return nullptr;
    out = DlssFgHud{};
    out.hudless = hud.hudless.image, out.hudless_view = hud.hudless.view;
    if (hud.ui_ready) out.ui = hud.ui.image, out.ui_view = hud.ui.view;
    return &out;
}
/// (longshot) Shared AMD FSR 4 Frame Generation dispatch + HUD composite helper for both Auto and Fixed 2x paths.
/// Returns true if a generated frame was written into `out_frame` (`ask == 1`). When `took` is non-null, writes whether
/// FSR 4 FG accepted the frame (continuous generation or a clean reset dispatch seeding history).
bool fsr4_fg_run(VkCommandBuffer cmd, const fsr3_inputs::Frame& f, int cur_ring, Img& out_frame, uint32_t uw, uint32_t uh,
                 VkFormat color_format, int ask, bool blend, bool native_pq, uint64_t sequence, bool* took = nullptr) {
    // (Native HDR: when the HUD was captured and HUD-less separation is wanted, never feed a HUD-baked frame to FSR 4 FG
    // if hudless_pq could not produce the 10-bit PQ HUD-less source — fall back to FSR 3.1 FI's HUD-marked alpha path.)
    if (native_pq && hud.ready && !hud.pq_made && hudless_wanted(false)) {
        if (took) *took = false;
        return false;
    }
    const bool hudless = hudless_wanted(native_pq);
    const bool layered = hud.ready && hudless && hud.layered;
    const bool pq_composite =
        native_pq && color_format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 && hud.ready && hud.pq_made && ensure_hud_fsr4_pq();
    const VkImage present_src = (layered || pq_composite) ? hud.hudless.image : fg.frames[cur_ring].image;
    const VkImage hudless_src =
        (!layered && !pq_composite && hud.ready && (hudless || (native_pq && hud.pq_made))) ? hud.hudless.image
                                                                                             : VK_NULL_HANDLE;
    const float max_lum = native_pq ? (float)std::clamp(settings_now().hdr_peak_brightness, 400, 10000) : 1.0f;
    const VkImage out_img = ask == 1 ? out_frame.image : VK_NULL_HANDLE;
    const int made = fsr4_fg_frames(cmd, f, present_src, hudless_src, uw, uh, color_format, ask, out_img, blend, native_pq,
                                    max_lum, sequence);
    const bool used = made == 1 || fsr4_fg_skip() == FSR4_FG_SKIP_NONE;
    if (used) fsr4_given = true;
    if (took) *took = used;
    if (made != 1 || ask != 1) return false;
    if (layered) {
        full_barrier(cmd);
        const int32_t pc[3] = {(int32_t)uw, (int32_t)uh, native_pq ? 1 : 0};
        const Pipe& over = hud.layer_hdr ? hud.over_pipe : hud.over_pipe_rgba8;
        pass(cmd, over,
             {{out_frame.view, VK_NULL_HANDLE}, {fg.frames[cur_ring].view, fg.nearest}, {hud.layer.view, fg.nearest}}, uw, uh,
             pc, sizeof pc);
    } else if (pq_composite) {
        // (Native HDR: copy crisp 10-bit PQ HUD pixels onto the generated frame wherever hud_source marked HUD)
        full_barrier(cmd);
        const int32_t pc[2] = {(int32_t)uw, (int32_t)uh};
        pass(cmd, fg.hud_fsr4_pq,
             {{out_frame.view, VK_NULL_HANDLE}, {fg.frames[cur_ring].view, fg.nearest}, {hud.source.view, fg.nearest}}, uw, uh,
             pc, sizeof pc);
    }
    return true;
}

} // namespace

// (#1075) The copy is made while framegen_hud_wanted: for FSR 3.1's HUD mark, and for DLSS-G's HUD-less picture, through
// NGX while this file's frame generation runs, or through Streamline while it makes the frames instead (dlssg_takes_hud)
void framegen_hud_before(VkCommandBuffer cmd, Texture* picture, uint32_t level) {
    if (!picture || level || !picture->image || picture->samples != VK_SAMPLE_COUNT_1_BIT || picture->levels != 1 ||
        picture->layers != 1 || picture->type != VK_IMAGE_TYPE_2D ||
        (picture->format != VK_FORMAT_B10G11R11_UFLOAT_PACK32 && picture->format != VK_FORMAT_R16G16B16A16_SFLOAT) ||
        !(framegen_on() || dlssg_takes_hud()) || !framegen_hud_wanted())
        return;
    std::lock_guard lk(hud.mu);
    if (hud.failed) return;
    if (hud.format != picture->format || hud.pw != picture->width || hud.ph != picture->height) {
        for (int i = 0; i < 2; i++) hud_retire(hud.before[i]), hud_retire(hud.after[i]);
        hud.format = picture->format, hud.pw = picture->width, hud.ph = picture->height, hud.prev = false;
    }
    // (Streamline's present could not use it: none. The picture's size is kept above all the same, so that present sees a
    // picture of a new size, and a size changed while nothing was copied (a mod's output effect on) holds the copies off
    // no longer than what held them off)
    if (!framegen_on() && hud.sl_unused) return;
    Img& before = hud.before[hud.k];   // (this frame's: the frame before's, at k ^ 1, is the HUD layer's)
    if (!hud_image(cmd, before, hud.pw, hud.ph, hud.format, VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
        hud.failed = true;
        logf("vk: fsr3fi: the HUD mask's copy (%ux%u) was not made: the HUD guessed", hud.pw, hud.ph);
        return;
    }
    full_barrier(cmd);   // (the upscale's writes; and the last presents' mask and layer passes, which read this copy)
    const VkImageCopy c{{VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0},
                        {hud.pw, hud.ph, 1}};
    vkCmdCopyImage(cmd, picture->image, VK_IMAGE_LAYOUT_GENERAL, before.image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
    full_barrier(cmd);   // (before the game draws its HUD into the picture)
    hud.picture = picture->image, hud.tex = picture, hud.gpu = picture->gpu;
    hud.fresh = true;
}

/// (longshot, #1075; declared where it is used, vk_replay.cpp present_image_with_trial) NVIDIA DLSS Frame Generation through
/// NVIDIA Streamline's HUD-less colour (vk_dlssg.h dlssg_hudless) for this game frame's present, recorded into cmd after the
/// picture's own copy into the swapchain image: the game's picture (view, sw x sh, its crop; native_pq: the game's own
/// HDR10) copied as framegen_record copies it (hud.frame), the HUD-less picture made from it as for NGX (hud_source, and
/// hudless_pq in Native HDR), then taken the way the picture itself just went into the swapchain image: the window's scale
/// (framegen_scale, where allow_scale), the HDR pass (framegen_hdr, while the swapchain is HDR10), into rect of an image of
/// the swapchain's size and format (hud.bb, black beside rect), in VK_IMAGE_LAYOUT_GENERAL. True: *image and *out_view hold
/// it. False: none this present (DLSS-G not making frames, RX_VK_DLSSG_HUDLESS=0; no copy before the HUD since the last
/// present: a menu, a movie, a reduced Output resolution as for NGX; a mod's output effect on the picture, which would run
/// twice a present)
bool framegen_hudless_for_dlssg(VkCommandBuffer cmd, VkImageView view, uint32_t sw, uint32_t sh, const int crop[4],
                                bool native_pq, bool allow_scale, const PresentRect& rect, uint32_t full_w, uint32_t full_h,
                                VkFormat full_format, VkImage* image, VkImageView* out_view) {
    if (!dlssg_takes_hud()) {   // (no copy is made for it then, framegen_hud_before; one made before is not this frame's)
        std::lock_guard lk(hud.mu);
        return hud.fresh = false;
    }
    const PresentSourceRect source = present_source_rect(sw, sh, crop);
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const VkFormat format = native_pq ? VK_FORMAT_A2B10G10R10_UNORM_PACK32 : VK_FORMAT_R8G8B8A8_UNORM;
    const uint32_t w = source.w, h = source.h;
    const bool fx = fx_output_any(MKWVK_FX_STAGE_SDR, fx_present(native_pq)) ||
                    (dev.hdr && fx_output_any(MKWVK_FX_STAGE_NITS, fx_present(native_pq)));
    if (fx && !hud.sl_fx_told) {
        hud.sl_fx_told = true;
        logf("vk: Streamline DLSS Frame Generation: a mod's output effect is on: no HUD-less picture while it is (the "
             "effect would run twice a frame)");
    }
    {
        std::lock_guard lk(hud.mu);
        hud_free_dead();   // (the copies retired by framegen_hud_before at a new size while none were used: hud_source, which
                           // frees them too, does not run then)
        if (hud.frame_w != w || hud.frame_h != h || hud.frame_format != format) {   // (a new size: tried again)
            hud_retire(hud.frame);
            hud.frame_w = w, hud.frame_h = h, hud.frame_format = format, hud.frame_failed = false;
        }
        if (hud.bb_w != full_w || hud.bb_h != full_h || hud.bb_format != full_format) {
            hud_retire(hud.bb);
            hud.bb_w = full_w, hud.bb_h = full_h, hud.bb_format = full_format, hud.bb_failed = false;
        }
        // (what keeps this present from using a copy before the HUD, and the next ones until it changes: no view of the
        // picture, a mod's output effect, an image not made at this size, a copy that is not the presented picture's size
        // (a reduced Output resolution, as for NGX), Native HDR's mask, encode, 10-bit copy or HDR pass not made.
        // framegen_hud_before makes no copy meanwhile (sl_unused). Either way a copy left from before is not this frame's)
        hud.sl_unused = !view || !w || !h || !rect.w || !rect.h || !full_w || !full_h || fx || hud.failed || hud.sl_failed ||
                        hud.frame_failed || hud.bb_failed || (hud.pw && (hud.pw != sw || hud.ph != sh)) ||
                        (native_pq && (hud.mask_pq_failed || hud.pq_failed || hdr.failed || !init_pq_framegen()));
        if (hud.sl_unused || !hud.fresh) return hud.fresh = false;   // (not fresh: no copy before the HUD this frame)
        const VkSampler nearest = hud_nearest();
        if (!nearest ||
            (!native_pq && !hud.frame_copy.pipe &&
             !make_pipe(hud.frame_copy, BUILTIN_SPV_ARGS(FG_COPY_COMP_SPV), {S, I}, 16))) {
            hud.sl_failed = true, hud.fresh = false;
            logf("vk: Streamline DLSS Frame Generation: the HUD-less picture's sampler or copy pass was not made: none given");
            return false;
        }
        if (!hud_image(cmd, hud.frame, w, h, format, VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT)) {
            hud.frame_failed = true, hud.fresh = false;
            logf("vk: Streamline DLSS Frame Generation: the frame's copy for the HUD-less picture (%ux%u) was not made: none "
                 "given at this size", w, h);
            return false;
        }
        full_barrier(cmd);   // (the picture's copy into the swapchain image; the last present's reads of this copy)
        const int32_t pc[4] = {(int32_t)source.x, (int32_t)source.y, (int32_t)w, (int32_t)h};
        pass(cmd, native_pq ? fg.copy_pq : hud.frame_copy, {{view, nearest}, {hud.frame.view, VK_NULL_HANDLE}}, w, h, pc,
             sizeof pc);
    }
    if (!hud_source(cmd, hud.frame.view, format, sw, sh, (int)source.x, (int)source.y, w, h, native_pq) ||
        (native_pq && !hud.pq_made))
        return false;
    {
        std::lock_guard lk(hud.mu);
        if (!hud_image(cmd, hud.bb, full_w, full_h, full_format,
                       VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_SAMPLED_BIT)) {
            hud.bb_failed = true;
            logf("vk: Streamline DLSS Frame Generation: the HUD-less picture's image (%ux%u, format %d) was not made: none "
                 "given at this size", full_w, full_h, (int)full_format);
            return false;
        }
    }
    full_barrier(cmd);   // (the mask pass's and hudless_pq's writes; Streamline's copy of hud.bb at the last present)
    if (rect.x || rect.y || rect.w != full_w || rect.h != full_h) {   // (the bars beside the picture, as the swapchain image's)
        const VkClearColorValue black{{0.0f, 0.0f, 0.0f, 1.0f}};
        const VkImageSubresourceRange range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        vkCmdClearColorImage(cmd, hud.bb.image, VK_IMAGE_LAYOUT_GENERAL, &black, 1, &range);
        full_barrier(cmd);
    }
    // (as vk_replay.cpp present_image_with_trial takes the picture: the scale pass, then the HDR pass, else the picture)
    const VkImage scaled =
        allow_scale ? framegen_scale(cmd, hud.hudless.view, hud.hudless.image, w, h, nullptr, rect.w, rect.h, native_pq)
                    : VK_NULL_HANDLE;
    const VkImage hdr_image = !dev.hdr ? VK_NULL_HANDLE
                              : scaled ? framegen_hdr(cmd, framegen_scaled_view(), rect.w, rect.h, nullptr, rect.w, rect.h, native_pq)
                                       : framegen_hdr(cmd, hud.hudless.view, w, h, nullptr, rect.w, rect.h, native_pq);
    const VkImage from = hdr_image ? hdr_image : scaled ? scaled : !native_pq ? hud.hudless.image : VK_NULL_HANDLE;
    if (!from) return false;   // (Native HDR's picture without the HDR pass: the swapchain image is black)
    const bool taken = hdr_image || scaled;
    full_barrier(cmd);
    VkImageBlit b{};
    b.srcSubresource = b.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    b.srcOffsets[1] = {(int)(taken ? rect.w : w), (int)(taken ? rect.h : h), 1};
    b.dstOffsets[0] = {(int)rect.x, (int)rect.y, 0};
    b.dstOffsets[1] = {(int)(rect.x + rect.w), (int)(rect.y + rect.h), 1};
    vkCmdBlitImage(cmd, from, VK_IMAGE_LAYOUT_GENERAL, hud.bb.image, VK_IMAGE_LAYOUT_GENERAL, 1, &b, VK_FILTER_LINEAR);
    full_barrier(cmd);   // (before Streamline's copy of it, recorded into cmd next)
    *image = hud.bb.image, *out_view = hud.bb.view;
    return true;
}

/// (longshot) A set's made frames by AMD FSR 3.1's frame interpolation (vk_fsr3fi.h), from this frame's colour and the
/// scene's depth and motion (vk_fsr3_inputs.h): made frame i at t[i] between the frame before (0) and this one (1), into
/// set.frame[slot[i]]. Returns count when it made them all, 0 when it did not (no inputs this present, a reset, anything not
/// made), which leaves the set to the interpolation below. Called every present while FSR is asked (count 0 too: a set with
/// nothing to make, or nothing to blend from), so its history is the frame before whatever the set asks for next.
/// sequence: framegen_record's count of its presents (one it did not hand over, a gap among them, makes the next one a
/// reset: vk_fsr3fi.h Inputs::sequence)
int fsr3fi_frames(VkCommandBuffer cmd, OutSet& set, int cur, uint32_t uw, uint32_t uh, uint64_t sequence, bool native_pq,
                  const float* t, const int* slot, int count, const fsr3_inputs::Frame* prefetched = nullptr) {
    // (every 600 presents asked: how many sets FSR made, and how many it left to the interpolation below and why)
    static uint64_t asked = 0, made = 0, no_inputs = 0, taken_before = 0, age[2] = {}, marked_before = 0, layers_before = 0;
    if (++asked % 600 == 0) {
        const uint64_t taken = fsr3_inputs::motions_taken();
        logf("vk: fsr3fi: of the last 600 presents %llu made by FSR 3.1, %llu without its inputs (the renderer's own made "
             "them); %llu frames with the chain's motion (the skinned draws' own); inputs this frame's %llu, the frame before's "
             "%llu; %llu with the HUD marked, %llu with its HUD layer", (unsigned long long)made,
             (unsigned long long)no_inputs, (unsigned long long)(taken - taken_before), (unsigned long long)age[0],
             (unsigned long long)age[1], (unsigned long long)(hud.marked - marked_before),
             (unsigned long long)(hud.layers - layers_before));
        made = no_inputs = 0, taken_before = taken, age[0] = age[1] = 0, marked_before = hud.marked, layers_before = hud.layers;
    }
    fsr3_inputs::Frame f;
    if (prefetched) f = *prefetched;
    else if (!fsr3_inputs::take(f)) return no_inputs++, 0;
    age[texture_frame_no() - f.frame ? 1 : 0]++;   // (how old the inputs are: take gives this frame's or the one before's)
    fsr3fi::Inputs in;
    in.color = fg.frames[cur].view;
    in.color_image = fg.frames[cur].image;
    const bool hudless = hudless_wanted(native_pq);
    // (the HUD layer: FSR 3.1 given the HUD-less colour as its present too, so it lays nothing over the made frames, and the
    // HUD goes over them below by how see-through it is)
    const bool layered = hud.ready && hudless && hud.layered;
    if (hud.ready && hudless) {   // (the picture before the HUD, interpolated; this frame, HUD and all, laid over it)
        in.color = hud.hudless.view, in.color_image = hud.hudless.image;
        in.present = layered ? hud.hudless.view : fg.frames[cur].view;
    } else if (hud.ready) {   // (the same frame, the HUD marked in its alpha: hud_source)
        in.color = hud.source.view, in.color_image = hud.source.image;
        in.hud_mask = true;
    }
    in.color_format = fg.color_format;
    in.native_pq = native_pq;
    in.max_luminance = native_pq ? (float)std::clamp(settings_now().hdr_peak_brightness, 400, 10000) : 1.0f;
    in.width = uw, in.height = uh;
    in.depth = f.depth, in.motion = f.motion;
    in.render_width = f.width, in.render_height = f.height;
    in.jitter[0] = f.jitter[0], in.jitter[1] = f.jitter[1];
    in.camera = f.camera;
    in.frame_time_ms = f.frame_ms;
    in.reset = f.reset;
    in.sequence = sequence;
    // (its images in use this present from here, whatever generate makes of it: a reset, its history alone, none made)
    fsr_given = true;
    if (count <= 0) return (void)fsr3fi::generate(cmd, in, t, 0), 0;   // (its history alone)
    if ((int)fsr3fi::generate(cmd, in, t, (uint32_t)count) != count) return 0;
    const VkImageCopy c{{VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0},
                        {uw, uh, 1}};
    for (int i = 0; i < count; i++) {
        const VkImage image = fsr3fi::made_image((uint32_t)i);
        if (!image) return 0;
        vkCmdCopyImage(cmd, image, VK_IMAGE_LAYOUT_GENERAL, set.frame[slot[i]].image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
    }
    if (layered) {   // (this frame's HUD over each made frame's own scene: shaders/fg_hud_composite.comp)
        full_barrier(cmd);
        const int32_t pc[3] = {(int32_t)uw, (int32_t)uh, native_pq ? 1 : 0};
        const Pipe& over = hud.layer_hdr ? hud.over_pipe : hud.over_pipe_rgba8;
        for (int i = 0; i < count; i++)
            pass(cmd, over,
                 {{set.frame[slot[i]].view, VK_NULL_HANDLE}, {fg.frames[cur].view, fg.nearest}, {hud.layer.view, fg.nearest}},
                 uw, uh, pc, sizeof pc);
    }
    made++;
    static int told = 0;
    if (told < count) {   // (once, and again for a set of more made frames than before)
        told = count;
        logf("vk: fsr3fi: AMD FSR 3.1 makes %d frame(s) between each two of the game's (%ux%u, its depth and motion %ux%u)",
             count, uw, uh, f.width, f.height);
    }
    return count;
}

/// (longshot) No 3D gameplay scene in this frame or the two before (vk_temporal.h temporal_scene_now): the game's own
/// menus, movies and loading screens draw no 3D, so every frame generation maker holds (Auto and fixed multipliers alike).
bool fg_holds() { return !temporal_scene_now(); }

bool framegen_record(VkCommandBuffer cmd, VkImageView src, uint32_t sw, uint32_t sh, const int crop[4], bool native_pq,
                     int64_t game_at, int64_t game_wait) {
    const PresentSourceRect source = present_source_rect(sw, sh, crop);
    const int x0 = (int)source.x, y0 = (int)source.y, w = (int)source.w, h = (int)source.h;
    const VkFormat color_format = native_pq ? VK_FORMAT_A2B10G10R10_UNORM_PACK32 : VK_FORMAT_R8G8B8A8_UNORM;
    if (!src || w <= 0 || h <= 0 || !init()) return false;
    if (native_pq && !init_pq_framegen()) {
        // Finish older sets before the caller presents this frame directly. Do not blend across the fallback.
        drain_framegen_sets();
        fg.have_prev = false;
        return false;
    }
    if (!ensure_size(cmd, (uint32_t)w, (uint32_t)h, color_format)) return false;
    const Pipe& copy_pipe = native_pq ? fg.copy_pq : fg.copy;
    const Pipe& synth_pipe = native_pq ? fg.synth_pq : fg.synth;
    if (!fg.thread_started) {
        fg.thread_started = true;
        thread_stack::thread(display_main).detach();
    }
    const int64_t now = now_ns(), before = fg.last_at;
    const bool gap = fg.last_at && now - fg.last_at > 100000000;   // (a loading hitch: nothing to blend)
    if (fg.last_at && !gap)
        fg.game_ns = fg.game_ns ? (fg.game_ns * 7 + (now - fg.last_at)) / 8 : now - fg.last_at;
    fg.last_at = now;
    // (a fixed multiplier's sets: at the game's own presents, the render thread's smoothed lag later (fixed_clock), from
    // the game frame before's place there; below the game's cap at their hand-over)
    static const char* clock_env = getenv("RX_VK_FG_GAME_CLOCK");
    static const bool clock_off = clock_env && env_value_off(clock_env);
    const ClockPlace place = fixed_clock(fg.clock, game_at, game_wait, now, gap, clock_off);
    const bool zero_copy = fg.frame_ring == State::kFrameRing;
    OutSet* set;
    int cur_ring;
    {
        std::unique_lock lk(fg.mu);
        fg.cv.wait(lk, [] { return !fg.sets[fg.next_set].busy; });
        set = &fg.sets[fg.next_set];
        set->game_ring = -1;
        set->busy = true;
        fg.next_set = (fg.next_set + 1) % 3;
        if (zero_copy) {
            cur_ring = pick_frame_ring(fg.have_prev, fg.prev_ring, fg.sets);
            if (cur_ring < 0) {
                set->busy = false;
                fg.cv.notify_all();
                return false;
            }
        } else {
            cur_ring = fg.cur;
        }
    }
    // (the multiplier the sets were made for, ensure_size above: the row read again here could be one step up by now, the
    // menu runs on the display thread, and the set's last image would be one that was never made)
    const int luma_cur = fg.cur, luma_prev = luma_cur ^ 1, m = fg.mult;
    const int prev_ring = fg.prev_ring;
    const bool auto_rate = fg.auto_slots;   // (exact snapshot ensure_size allocated set->frame for)
    const bool blend = fg.have_prev && prev_ring >= 0 && !gap;
    const int set_frames = auto_rate ? m : std::max(0, m - 1);
    for (int k = 0; k < set_frames; k++) {
        set->show_image[k] = set->frame[k].image;
        set->show_view[k] = set->frame[k].view;
    }
    set->reflex_id = reflex_frame();   // (NVIDIA Reflex: the game frame this set shows, vk_reflex.cpp)
    set->antilag_id = antilag_frame();   // (AMD Anti-Lag 2: the same, vk_antilag.cpp)
    static uint64_t sequence = 0;
    sequence++;
    const uint32_t uw = (uint32_t)w, uh = (uint32_t)h;
    const uint32_t qw = (uw + 3) / 4, qh = (uh + 3) / 4, cw = (qw + 3) / 4, ch = (qh + 3) / 4;
    full_barrier(cmd);
    const int32_t pc[4] = {x0, y0, w, h};
    pass(cmd, copy_pipe, {{src, fg.nearest}, {fg.frames[cur_ring].view, VK_NULL_HANDLE}}, uw, uh, pc, sizeof pc);
    pass(cmd, fg.luma, {{fg.frames[cur_ring].view, fg.nearest}, {fg.lumas[luma_cur].view, VK_NULL_HANDLE}}, qw, qh);
    // (AMD FSR 3.1's source with the HUD marked, when it is asked: read by fsr3fi_frames below)
    hud_source(cmd, fg.frames[cur_ring].view, fg.color_format, sw, sh, x0, y0, uw, uh, native_pq);
    set->made = 0;
    set->shown = -1;
    set->by_time = false;   // (a reused set: only a fixed multiplier's below sets it)
    if (auto_rate) {   // (Auto: a frame for each of the display's refreshes or Visual FPS target, with overload guard)
        const int mhz = display_refresh_mhz();
        const int target_choice = framegen_target_row();
        const int64_t base_period = framegen_auto::target_period_ns(mhz, target_choice);
        const int eff_cap = std::min({fg.mult, kMaxMult, framegen_auto::target_cap(mhz, target_choice)});
        const int cap_made = std::max(0, eff_cap - 1);
        const bool guard_on = auto_guard_enabled();
        const bool heavy_maker = framegen_route::fg_needs_scene_inputs([] { return fsr3fi::frames_wanted() != 0; }, fsr4_fg_wanted);
        if (!fg_auto.was_auto) {
            fg_auto.was_auto = true;
            fg_auto.auto_guard.reset(cap_made, target_choice, heavy_maker);
            fg_auto.last_gpu_ns = 0;
            fg_auto.pace_bad.store(0, std::memory_order_relaxed);
        }
        const int64_t gpu_now = gpu_time_ns();
        const bool have_gpu_delta = !gap && fg_auto.last_gpu_ns > 0 && gpu_now >= fg_auto.last_gpu_ns;
        const int64_t gpu_delta = have_gpu_delta ? gpu_now - fg_auto.last_gpu_ns : 0;
        fg_auto.last_gpu_ns = gpu_now;
        const bool pace_bad = fg_auto.pace_bad.exchange(0, std::memory_order_relaxed) != 0;
        const bool held = fg_holds();
        float t[kMaxMult];
        int64_t at[kMaxMult];
        int n;
        if (blend && !held) {
            const uint32_t d0 = fg_auto.auto_guard.step_downs, u0 = fg_auto.auto_guard.step_ups, h0 = fg_auto.auto_guard.hitches_capped;
            const auto dec = fg_auto.auto_guard.step({now - before, gpu_delta, have_gpu_delta, pace_bad, cap_made,
                                                      base_period, guard_on, target_choice, heavy_maker});
            if (fg_auto.auto_guard.step_downs > d0) fg_auto.log_downs.fetch_add(fg_auto.auto_guard.step_downs - d0, std::memory_order_relaxed);
            if (fg_auto.auto_guard.step_ups > u0) fg_auto.log_ups.fetch_add(fg_auto.auto_guard.step_ups - u0, std::memory_order_relaxed);
            if (fg_auto.auto_guard.hitches_capped > h0) fg_auto.log_hitches.fetch_add(fg_auto.auto_guard.hitches_capped - h0, std::memory_order_relaxed);
            fg_auto.log_max_made.store(guard_on ? fg_auto.auto_guard.max_made : cap_made, std::memory_order_relaxed);
            fg_auto.log_target_fps.store(framegen_auto::target_fps_of(target_choice), std::memory_order_relaxed);
            fg_auto.log_cap_made.store(cap_made, std::memory_order_release);
            if (guard_on && (dec.max_made <= 0 || dec.max_made < cap_made)) {
                if (dec.max_made <= 0) {
                    n = framegen_auto::clamp_auto_made(0, 0, now, dec.period_ns, fg.slot_next, t, at);
                } else {
                    const int most = std::min({fg.mult, kMaxMult, dec.max_made + 1});
                    n = auto_slots(before, now, dec.period_ns, fg.slot_next, t, at, most);
                    n = framegen_auto::clamp_auto_made(n, dec.max_made, now, dec.period_ns, fg.slot_next, t, at);
                }
            } else {
                n = auto_slots(before, now, base_period, fg.slot_next, t, at, eff_cap);
            }
        } else {   // (nothing to blend from: the game's frame, and the timeline starts at it)
            n = 1, t[0] = 1.0f, at[0] = now, fg.slot_next = now + base_period;
        }
        // (longshot) AMD FSR 4 Frame Generation (MLFI 4.0.2, vk_fsr4_fg.cpp) when chosen or forced: generates 1 frame only on
        // a steady 2:1 midpoint cadence (true pair of 1 generated + 1 game frame, for >= 2 consecutive Auto frames). Fractional
        // rates such as 90 fps / 120 Hz ({0.75} -> {0.50} -> {0.25, 1.0}), 1x, and 3x+ skip FSR 4 FG entirely (zero wasted
        // PrepareV2, no FSR 3.1 sequence reset) and stay on FSR 3.1 FI or built-in optical flow.
        float made_t[kMaxMult];
        int made_slot[kMaxMult], made_n = 0;
        for (int k = 0; k < n; k++)
            if (t[k] <= 0.999f) made_t[made_n] = t[k], made_slot[made_n++] = k;
        fsr3_inputs::Frame prefetched{};
        bool have_prefetched = false;
        bool fsr4 = false;
        const bool pair_2to1 = !held && blend && n == 2 && made_n == 1 && t[1] > 0.999f &&
                               std::fabs(made_t[0] - 0.5f) <= 0.15f;
        fg.fsr4_auto_streak = pair_2to1 ? std::min(fg.fsr4_auto_streak + 1, 2) : 0;
        if (fg.fsr4_auto_streak >= 2 && fsr4_fg_wanted()) {
            have_prefetched = fsr3_inputs::take(prefetched);
            if (have_prefetched)
                fsr4 = fsr4_fg_run(cmd, prefetched, cur_ring, set->frame[made_slot[0]], uw, uh, color_format, 1, true,
                                   native_pq, sequence);
        }
        // (longshot) AMD FSR 3.1's frame interpolation where it is asked (vk_fsr3fi.h): each made frame at its refresh's
        // place, from the scene's depth and motion. Given every present, with none to make too, so the next set has its
        // history; a set it does not make goes to the renderer's own below. On FSR 4 FG's single reset frame entering Auto
        // 2:1 (fsr4 == false), FSR 3.1 FI seamlessly covers the transition from its warm history instead of flashing Built-in
        // optical flow. DLSS-G is not asked: it makes a fixed 2x and up
        const int fsr_n = blend && !held ? made_n : 0;
        const bool fsr = !held && !fsr4 && fsr3fi::frames_wanted() &&
                         fsr3fi_frames(cmd, *set, cur_ring, uw, uh, sequence, native_pq, made_t, made_slot, fsr_n,
                                       have_prefetched ? &prefetched : nullptr) == fsr_n &&
                         fsr_n > 0;
        bool flow = false;
        for (int k = 0; k < n; k++) {
            set->game[k] = t[k] > 0.999f;
            set->due[k] = at[k] + fg.game_ns;
            if (set->game[k]) {
                if (zero_copy) {
                    set->show_image[k] = fg.frames[cur_ring].image;
                    set->show_view[k] = fg.frames[cur_ring].view;
                    set->game_ring = cur_ring;
                } else {
                    const VkImageCopy c{{VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1},
                                        {0, 0, 0}, {uw, uh, 1}};
                    vkCmdCopyImage(cmd, fg.frames[cur_ring].image, VK_IMAGE_LAYOUT_GENERAL, set->frame[k].image,
                                   VK_IMAGE_LAYOUT_GENERAL, 1, &c);
                }
                continue;
            }
            if (fsr4 || fsr) continue;   // (made above, into this slot)
            if (!flow) {
                flow = true;
                pass(cmd, fg.flow, {{fg.lumas[luma_prev].view, fg.nearest}, {fg.lumas[luma_cur].view, fg.nearest},
                                    {fg.flows[0].view, VK_NULL_HANDLE}}, cw, ch);
                pass(cmd, fg.median, {{fg.flows[0].view, fg.nearest}, {fg.flows[1].view, VK_NULL_HANDLE}}, cw, ch);
            }
            pass(cmd, synth_pipe, {{fg.frames[prev_ring].view, fg.linear}, {fg.frames[cur_ring].view, fg.linear},
                                 {fg.flows[1].view, fg.nearest}, {set->frame[k].view, VK_NULL_HANDLE}},
                 uw, uh, &t[k], 4);
        }
        set->shown = n;
        set->made = n > 0 && !set->game[n - 1] ? n : std::max(0, n - 1);   // (for framegen_made_image: any made)
        note_maker(fsr4 ? FgMaker::Fsr4 : fsr ? FgMaker::Fsr3 : flow ? FgMaker::BuiltIn : FgMaker::None);   // (Auto: DLSS-G is not asked)
        full_barrier(cmd);
        fg.have_prev = !held;
        fg.prev_ring = cur_ring;
        fg.cur = luma_prev;
        fg.recorded = set;
        fg.recorded_at = now;
        return true;
    }
    fg_auto.was_auto = false;
    fg.fsr4_auto_streak = 0;
    const bool scene_held = fg_holds();
    // (longshot) NVIDIA DLSS Frame Generation through NGX where it runs and the Frame generation by row asks for it (vk_dlss.cpp):
    // every made frame of the set, from the scene's own depth, motion and camera. A set it does not make goes on below as before
    // (asked every present: turned off, it lets its feature go)
    if (m > 1 && !(fsr4_fg_forced() && !dlss_fg_forced())) {
        VkImage outs[kMaxMult];
        VkImageView views[kMaxMult];
        for (int k = 0; k < m - 1; k++) outs[k] = set->frame[k].image, views[k] = set->frame[k].view;
        DlssFgHud dh;   // (#1075: the picture from before the HUD, when hud_source made it: hud_for_dlss_fg)
        set->made = dlss_fg_frames(cmd, fg.frames[cur_ring].image, fg.frames[cur_ring].view, color_format,
                                   uw, uh, m - 1, outs, views, blend || scene_held, sequence,
                                   hud_for_dlss_fg(native_pq, dh));
    }
    FgMaker maker = set->made ? FgMaker::Dlss : FgMaker::None;
    // (longshot) Pause every frame generation maker on 2D menus, movies and loading screens (no 3D gameplay scene: fg_holds;
    // DLSS FG on a temporal Upscaler also notes DlssPaused via dlss_fg_holds): the game's frame alone, no made frames
    const bool dlss_held = set->made == 0 && m > 1 && dlss_fg_holds();
    const bool held = dlss_held || (set->made == 0 && m > 1 && scene_held);
    if (dlss_held) maker = FgMaker::DlssPaused;
    // (longshot) AMD FSR 4 Frame Generation (MLFI 4.0.2, vk_fsr4_fg.cpp) when chosen or forced: fixed 2x (1 generated frame)
    // from the scene's depth, motion and world-space camera basis, with HUD-less + learned HUD composite when available.
    fsr3_inputs::Frame prefetched{};
    bool have_prefetched = false;
    bool fsr4_took = false;
    if (!held && set->made == 0 && m > 1 && fsr4_fg_wanted()) {
        have_prefetched = fsr3_inputs::take(prefetched);
        if (have_prefetched &&
            fsr4_fg_run(cmd, prefetched, cur_ring, set->frame[0], uw, uh, color_format, m - 1, blend, native_pq,
                        sequence, &fsr4_took))
            set->made = 1, maker = FgMaker::Fsr4;
    }
    // (longshot) Where DLSS-G and FSR 4 FG did not make them, AMD FSR 3.1's frame interpolation where it is asked (vk_fsr3fi.h):
    // the set's made frames at k/m, 1/2 at 2x, 1/3 and 2/3 at 3x. Given every present it is asked, with none to make too
    // (nothing to blend from), so the next set has its history; any it does not make stays with the interpolation below
    const int fsr_n = blend && !held ? m - 1 : 0;
    const bool skip_fsr3_for_fsr4 = fsr4_took || (fsr_n == 0 && fsr4_fg_wanted());
    if (!held && set->made == 0 && !skip_fsr3_for_fsr4 && m > 1 && fsr3fi::frames_wanted()) {
        float made_t[kMaxMult];
        int made_slot[kMaxMult];
        for (int k = 1; k < m; k++) made_t[k - 1] = (float)k / (float)m, made_slot[k - 1] = k - 1;
        if (fsr3fi_frames(cmd, *set, cur_ring, uw, uh, sequence, native_pq, made_t, made_slot, fsr_n,
                          have_prefetched ? &prefetched : nullptr) == fsr_n &&
            fsr_n > 0)
            set->made = fsr_n, maker = FgMaker::Fsr3;
    }
    // (Skip Built-in optical flow when FSR 4 FG already ran a clean reset dispatch to seed history — e.g. on a camera cut —
    // so the display thread presents the clean game frame instead of warping optical flow across the discontinuity.)
    if (!held && set->made == 0 && !fsr4_took && blend && m > 1) {
        pass(cmd, fg.flow, {{fg.lumas[luma_prev].view, fg.nearest}, {fg.lumas[luma_cur].view, fg.nearest},
                            {fg.flows[0].view, VK_NULL_HANDLE}}, cw, ch);
        pass(cmd, fg.median, {{fg.flows[0].view, fg.nearest}, {fg.flows[1].view, VK_NULL_HANDLE}}, cw, ch);
        for (int k = 1; k < m; k++) {
            const float t = (float)k / (float)m;
            pass(cmd, synth_pipe, {{fg.frames[prev_ring].view, fg.linear}, {fg.frames[cur_ring].view, fg.linear},
                                 {fg.flows[1].view, fg.nearest}, {set->frame[k - 1].view, VK_NULL_HANDLE}},
                 uw, uh, &t, 4);
        }
        set->made = m - 1;
        maker = FgMaker::BuiltIn;
    }
    note_maker(maker);
    // (longshot) The set's times on the game's own timeline (fixed_dues, from its presents: fixed_clock): each frame at its
    // place between the two game frames, its lead (pace_lead) and the GPU's delay (pace_delay) later. display_main shows the
    // set at them (fixed_on_timeline; under FIFO one a refresh at most, fifo_slot). Without a frame before it (the first, a
    // hitch, a place far from the one before) or a made frame, none
    if (blend && place.timed && set->made > 0 && fg.clock.frame > 0) {
        const int64_t extra = fg.late_ns.load(std::memory_order_relaxed);
        fixed_dues(place.before, place.at, set->made, pace_lead(fg.clock.frame, set->made) + extra, set->due);
        for (int k = 0; k <= set->made; k++) set->game[k] = k == set->made;
        set->frame_ns = fg.clock.frame;
        set->span_ns = place.at - place.before;
        set->hand_span_ns = now - before;
        set->hand_frame_ns = fg.game_ns;
        set->lag_ns = place.lag;
        set->below_cap = place.lag < 0 && fg.clock.held;
        set->extra_ns = extra;
        // (its game frame due before its hand-over, the place that far behind it: FIFO's catch-up holds it to where the
        // hand-over puts it. Never at the hand-over itself, RX_VK_FG_GAME_CLOCK=0: a lead and a delay after it)
        set->hand_due_ns = fixed_hand_due(set->due[set->made], place.at, now);
        set->by_time = true;
    }
    set->show_image[set->made] = fg.frames[cur_ring].image;
    set->show_view[set->made] = fg.frames[cur_ring].view;
    set->game_ring = cur_ring;
    full_barrier(cmd);
    fg.have_prev = !held;
    fg.prev_ring = cur_ring;
    fg.cur = luma_prev;
    fg.recorded = set;
    fg.recorded_at = now;
    return true;
}

void framegen_queue(uint64_t value, uint64_t pause_display) {
    if (!fg.recorded) return;
    std::lock_guard lk(fg.mu);
    fg.jobs.push_back({fg.recorded, fg.recorded_at, value, now_ns(), pause_display});
    fg.recorded = nullptr;
    fg.cv.notify_all();
}

/// Each present (vk_replay.cpp): the game side's tick, and the menu sides and world it tells
void wide_sides_tick() {
    MkwVkWideSides g{0.0f, 0, 0, 1};
    if (host && host->wide_sides) host->wide_sides(&g);
    WideSides w;
    if (g.side == 1 || g.side == 2) w.x0 = std::clamp(g.x0, 0.0f, 0.5f), w.side = g.side;
    wide_now = w;
    wide_possible.store(g.possible != 0, std::memory_order_relaxed);
    world_now.store(g.world != 0, std::memory_order_relaxed);
}


/// (RX_VK_FG_LATENCY_LOG) Before the swapchain is destroyed: the log's waits for its presents end first. Every time, also
/// before the log's thread has started: its first present's id may be queued for a chain retired meanwhile
void fg_latency_swapchain_gone() {
    std::lock_guard g(lat_sc_mu);
    lat_gone = dev.swapchain_generation + 1;
}

} // namespace mkwvk
