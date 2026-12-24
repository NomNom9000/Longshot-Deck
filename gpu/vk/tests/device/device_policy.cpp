// What each PC gets by being what it is (gpu/vk/device_policy.h), on made-up PCs players have, and where the renderer
// fills and reads it: device_policy() run on each PC's facts names every field of DevicePolicy (a rule leaking to a PC it
// is not for, or a new field, fails by name); the settings and switches over the defaults; the replay queue's priority
// by frame generation; the rules' edges; the log block; and the source (the facts before the device, the moved sites,
// no file of the translator's stamp). The fixture runs as its own process; its lines are read back here.
#include "self_run.h"
#include "std_all.h"
#include <tuple>
#include "gpu/vk/device_policy.h"
using namespace mkwvk;
namespace draw_fixture {
struct { DevicePolicy policy; } dev;
struct Program { uint64_t key; };
bool open;
std::string events;
void logf(const char*, ...) {}
void end_pass(int) { if (open) { events += 'E'; open = false; } }
void draw(bool enabled, uint64_t key) {
    dev.policy.maxwell_bc4_pass_split = enabled;
    Program program{key};
    Program* cp = &program;
    int cmd = 0;
#include "cut/maxwell_bc4_hook.inc"
    if (!open) { events += 'B'; open = true; }
    events += 'D';
}
}
struct D {
    const char* name;
    uint32_t vendor, device;
    VkDriverId driver;
    uint32_t version;
    VkPhysicalDeviceType type;
    const char* info;
    const char* gpu;
    int windows, deck;
    uint64_t vram_mb, allowed_mb, ram_mb;
    unsigned cpus, usable, cores;
    int mesh, bda, fadd, coop, checkpoints, io16, dynamic;
    uint32_t lanes, lanes_max, sg32;
};
static DeviceFacts facts_of(const D& d) {
    DeviceFacts f;
    f.vendor_id = d.vendor, f.device_id = d.device, f.driver_version = d.version;
    f.driver_id = d.driver, f.device_type = d.type, f.driver_info = d.info, f.device_name = d.gpu;
    f.windows = d.windows != 0, f.steam_deck_env = d.deck != 0;
    f.vram_heap = d.vram_mb << 20, f.allowed_at_start = d.allowed_mb << 20, f.ram = d.ram_mb << 20;
    f.cpus_all = d.cpus, f.cpus_usable = d.usable, f.cores_usable = d.cores;
    f.mesh_shader = d.mesh != 0, f.mesh_queries = d.mesh != 0, f.buffer_device_address = d.bda != 0;
    f.float32_atomic_add = d.fadd != 0, f.coop_matrix_ext = d.coop != 0, f.nv_checkpoints_ext = d.checkpoints != 0;
    f.storage_io16 = d.io16 != 0, f.storage_buffer_array_dynamic_indexing = d.dynamic != 0, f.robust_image_access = true;
    f.subgroup_size = d.lanes, f.subgroup_max = d.lanes_max, f.sg32_stages = d.sg32;
    return f;
}
static long long mbs(uint64_t bytes) { return bytes == ~0ull ? -1 : (long long)(bytes >> 20); }
template <class B = bool>
static uint64_t call_integrated_texture_budget(uint64_t share, uint64_t ram, B astc_on_cpu) {
    if constexpr (requires(B cpu) { policy_rule::integrated_texture_budget(share, ram, cpu); }) {
        return policy_rule::integrated_texture_budget(share, ram, astc_on_cpu);
    } else {
        (void)astc_on_cpu;
        return policy_rule::integrated_texture_budget(share, ram);
    }
}
// One queue's global priority as create_device handles it (vk_main.cpp): the level looked for x 8, + 4 where it is only
// looked for, + 2 where it is asked (chained), + 1 where frame generation's row takes a restart
static long long queue_step(uint32_t asked, bool follows, uint32_t framegen_level, bool listed) {
    const policy_rule::QueuePriorityLook l = policy_rule::queue_priority_look(asked, follows, framegen_level);
    return (long long)l.level * 8 + (l.unasked ? 4 : 0) + (policy_rule::queue_priority_chained(l, listed) ? 2 : 0) +
           (policy_rule::queue_priority_restart(l, follows, listed) ? 1 : 0);
}
// Whether the replay's queue's level follows frame generation, the Game queue priority row at Low (row) or Off, where the
// rule takes the row (before it, low followed frame generation on NVIDIA's Windows driver whatever a row said)
template <class R = bool>
static long long follows(R row, bool windows, VkDriverId driver, bool switch_set, const char* env, bool windowless) {
    if constexpr (requires { policy_rule::replay_priority_follows_framegen(row, windows, driver, switch_set, env, windowless); }) {
        return policy_rule::replay_priority_follows_framegen(row, windows, driver, switch_set, env, windowless);
    } else {
        return policy_rule::replay_priority_follows_framegen((R)windows, driver, switch_set, env, windowless);
    }
}
// Why the row's Low asks nothing (policy_rule::game_queue_low_unused, its reason by what it names): 0 none, 1 its switch
// chooses, 2 not NVIDIA's driver on Windows, 3 frame generation kept off for the run, 9 another; -1 with no such rule
static long long low_unused(bool row, bool windows, VkDriverId driver, bool switch_set, const char* env, bool windowless) {
#ifdef NO_LOW_UNUSED
    (void)row, (void)windows, (void)driver, (void)switch_set, (void)env, (void)windowless;
    return -1;
#else
    const char* why = policy_rule::game_queue_low_unused(row, windows, driver, switch_set, env, windowless);
    return !why                                        ? 0
           : std::strstr(why, "RX_VK_QUEUE_PRIORITY") ? 1
           : std::strstr(why, "NVIDIA")               ? 2
           : std::strstr(why, "kept off")             ? 3
                                                       : 9;
#endif
}
// The Game queue priority row at Low, where the facts have it (none before: the PC then asked low as the row's Low does)
template <class F = DeviceFacts>
static void set_row(F& f, bool low) {
    if constexpr (requires(F& g) { g.game_queue_low = low; }) {
        f.game_queue_low = low;
    } else {
        (void)f, (void)low;
    }
}
static void log_block(int k, const DevicePolicy& p, const DeviceFacts& f) {
    device_policy_log(p, f, [&](const char* line) { std::printf("LOG %d %zu %s\n", k, std::strlen(line), line); });
}
static std::map<std::string, std::string> env;   // (a case's environment, in place of the process's)
static LsSettings settings{};   // (a case's settings as the run started: all 0, Auto, but what the case sets)
static const char* get(const char* name) {
    auto it = env.find(name);
    return it == env.end() ? nullptr : it->second.c_str();
}
// The replay's queue's global priority, 0 where the policy has no such field (none asked, the driver's own)
template <class P = DevicePolicy>
static long long queue_priority_of(const P& p) {
    if constexpr (requires(const P& q) { q.replay_queue_priority; }) {
        return (long long)p.replay_queue_priority;
    } else {
        (void)p;
        return 0;
    }
}
// Frame generation at the start, where the facts have it (none before: the PC starts without it)
template <class F = DeviceFacts>
static void set_framegen(F& f, int fg) {
    if constexpr (requires(F& g) { g.framegen = fg; }) {
        f.framegen = fg;
    } else {
        (void)f, (void)fg;
    }
}
// A PC with frame generation at the start and the case's environment over it: the priority, the switches' bits, the block
static void fg_case(int i, const D& d, int fg, bool row) {
    DeviceFacts f = facts_of(d);
    set_framegen(f, fg);
    set_row(f, row);
    DevicePolicy p = device_policy(f);
    device_policy_settings(p, f, settings);
    device_policy_env(p, f, get);
    std::printf("FGENV %d %lld %llu\n", i, queue_priority_of(p), (unsigned long long)p.set_by_switch);
    log_block(2000 + i, p, f);
}
// A PC's policy with the case's environment over it: the fields a switch can set, the bits of those one did, and the notes
static void env_case(int i, const D& d) {
    const DeviceFacts f = facts_of(d);
    DevicePolicy p = device_policy(f);
    device_policy_settings(p, f, settings);
    device_policy_env(p, f, get);
    std::printf("ENV %d astc_on_cpu=%d batch_submits=%d compute_builds_serial=%d pcache_fetch_lock=%d split_before_draw=%d "
                "ub_snapshot=%d split_ub_flush=%d occ_copy=%d mirrors=%d fsr4_tune=%d position_invariant=%d equal_depth_bias=%g "
                "cap_spare_max=%lld staging_keep=%lld workers=%u acquire_ahead=%d mesh_fallback_strict_fmul=%d bc_copy_per_layer=%d a2c_in_pipeline=%d "
                "replay_queue_priority=%lld fetch_bounds=%d nan_bits=%d gather_offset=%d sparse_keep=%d mirror_small=%d present_gate=%d vsync_auto_fifo=%d kinds_ahead=%d import_chunk_mb=%u texture_budget=%lld set=%llu "
                "notes=%s\n",
                i, (int)p.astc_on_cpu, (int)p.batch_submits, (int)p.compute_builds_serial, (int)p.pcache_fetch_lock,
                (int)p.split_before_draw, (int)p.ub_snapshot, (int)p.split_ub_flush, (int)p.occ_copy, (int)p.mirrors, (int)p.fsr4_tune,
                (int)p.position_invariant, (double)p.equal_depth_bias, mbs(p.cap_spare_max), mbs(p.staging_keep), p.workers, (int)p.acquire_ahead,
                (int)p.mesh_fallback_strict_fmul, (int)p.bc_copy_per_layer, (int)p.a2c_in_pipeline, queue_priority_of(p),
                (int)p.fetch_bounds, (int)p.nan_bits, (int)p.gather_offset, (int)p.sparse_keep, (int)p.mirror_small, (int)p.present_gate, (int)p.vsync_auto_fifo, (int)p.kinds_ahead, (unsigned)p.import_chunk_mb, mbs(p.texture_budget), (unsigned long long)p.set_by_switch, p.switch_notes);
    if (i == 0 || p.set_by_switch) log_block(1000 + i, p, f);   // (the block with switches set: still six lines under their length)
}
template <class P>
static void print_policy(int k, const P& p) {
    std::printf("POLICY %d", k);
    if constexpr (requires(const P& dp) { dp.fetch_bounds; }) std::printf(" fetch_bounds=%d", (int)p.fetch_bounds); else std::printf(" fetch_bounds=-1");
    if constexpr (requires(const P& dp) { dp.nan_bits; }) std::printf(" nan_bits=%d", (int)p.nan_bits); else std::printf(" nan_bits=-1");
    if constexpr (requires(const P& dp) { dp.rt_fetch_default_off; }) std::printf(" rt_fetch_default_off=%d", (int)p.rt_fetch_default_off); else std::printf(" rt_fetch_default_off=-1");
    if constexpr (requires(const P& dp) { dp.mesh_fallback_strict_fmul; }) std::printf(" mesh_fallback_strict_fmul=%d", (int)p.mesh_fallback_strict_fmul); else std::printf(" mesh_fallback_strict_fmul=-1");
    if constexpr (requires(const P& dp) { dp.bc_copy_per_layer; }) std::printf(" bc_copy_per_layer=%d", (int)p.bc_copy_per_layer); else std::printf(" bc_copy_per_layer=-1");
    if constexpr (requires(const P& dp) { dp.a2c_in_pipeline; }) std::printf(" a2c_in_pipeline=%d", (int)p.a2c_in_pipeline); else std::printf(" a2c_in_pipeline=-1");
    if constexpr (requires(const P& dp) { dp.sparse_keep; }) std::printf(" sparse_keep=%d", (int)p.sparse_keep); else std::printf(" sparse_keep=-1");
    if constexpr (requires(const P& dp) { dp.mirror_small; }) std::printf(" mirror_small=%d", (int)p.mirror_small); else std::printf(" mirror_small=-1");
    if constexpr (requires(const P& dp) { dp.bc_array_no_cube; }) std::printf(" bc_array_no_cube=%d", (int)p.bc_array_no_cube); else std::printf(" bc_array_no_cube=-1");
    if constexpr (requires(const P& dp) { dp.gather_offset; }) std::printf(" gather_offset=%d", (int)p.gather_offset); else std::printf(" gather_offset=-1");
    if constexpr (requires(const P& dp) { dp.frag_shuffle_fallback; }) std::printf(" frag_shuffle_fallback=%d", (int)p.frag_shuffle_fallback); else std::printf(" frag_shuffle_fallback=-1");
    if constexpr (requires(const P& dp) { dp.position_invariant; }) std::printf(" position_invariant=%d", (int)p.position_invariant); else std::printf(" position_invariant=-1");
    if constexpr (requires(const P& dp) { dp.mesh_no_optimizer; }) std::printf(" mesh_no_optimizer=%d", (int)p.mesh_no_optimizer); else std::printf(" mesh_no_optimizer=-1");
    if constexpr (requires(const P& dp) { dp.amd_retry_no_optimizer; }) std::printf(" amd_retry_no_optimizer=%d", (int)p.amd_retry_no_optimizer); else std::printf(" amd_retry_no_optimizer=-1");
    if constexpr (requires(const P& dp) { dp.amd_cloth_no_optimizer; }) std::printf(" amd_cloth_no_optimizer=%d", (int)p.amd_cloth_no_optimizer); else std::printf(" amd_cloth_no_optimizer=-1");
    if constexpr (requires(const P& dp) { dp.fault_gate_serial; }) std::printf(" fault_gate_serial=%d", (int)p.fault_gate_serial); else std::printf(" fault_gate_serial=-1");
    if constexpr (requires(const P& dp) { dp.compute_gate_amd; }) std::printf(" compute_gate_amd=%d", (int)p.compute_gate_amd); else std::printf(" compute_gate_amd=-1");
    if constexpr (requires(const P& dp) { dp.task_mesh_fallback; }) std::printf(" task_mesh_fallback=%d", (int)p.task_mesh_fallback); else std::printf(" task_mesh_fallback=-1");
    if constexpr (requires(const P& dp) { dp.intel_compile_gate; }) std::printf(" intel_compile_gate=%d", (int)p.intel_compile_gate); else std::printf(" intel_compile_gate=-1");
    if constexpr (requires(const P& dp) { dp.compute_builds_serial; }) std::printf(" compute_builds_serial=%d", (int)p.compute_builds_serial); else std::printf(" compute_builds_serial=-1");
    if constexpr (requires(const P& dp) { dp.pcache_fetch_lock; }) std::printf(" pcache_fetch_lock=%d", (int)p.pcache_fetch_lock); else std::printf(" pcache_fetch_lock=-1");
    if constexpr (requires(const P& dp) { dp.split_before_draw; }) std::printf(" split_before_draw=%d", (int)p.split_before_draw); else std::printf(" split_before_draw=-1");
    if constexpr (requires(const P& dp) { dp.astc_on_cpu; }) std::printf(" astc_on_cpu=%d", (int)p.astc_on_cpu); else std::printf(" astc_on_cpu=-1");
    if constexpr (requires(const P& dp) { dp.inline_deku_web_loads; }) std::printf(" inline_deku_web_loads=%d", (int)p.inline_deku_web_loads); else std::printf(" inline_deku_web_loads=-1");
    if constexpr (requires(const P& dp) { dp.networks_left_out; }) std::printf(" networks_left_out=%d", (int)p.networks_left_out); else std::printf(" networks_left_out=-1");
    if constexpr (requires(const P& dp) { dp.dma_buf_imports; }) std::printf(" dma_buf_imports=%d", (int)p.dma_buf_imports); else std::printf(" dma_buf_imports=-1");
    if constexpr (requires(const P& dp) { dp.nv_checkpoints; }) std::printf(" nv_checkpoints=%d", (int)p.nv_checkpoints); else std::printf(" nv_checkpoints=-1");
    if constexpr (requires(const P& dp) { dp.maxwell_bc4_pass_split; }) std::printf(" maxwell_bc4_pass_split=%d", (int)p.maxwell_bc4_pass_split); else std::printf(" maxwell_bc4_pass_split=-1");
    if constexpr (requires(const P& dp) { dp.allowance_at_count_rule; }) std::printf(" allowance_at_count_rule=%d", (int)p.allowance_at_count_rule); else std::printf(" allowance_at_count_rule=-1");
    if constexpr (requires(const P& dp) { dp.mirrors; }) std::printf(" mirrors=%d", (int)p.mirrors); else std::printf(" mirrors=-1");
    if constexpr (requires(const P& dp) { dp.ub_snapshot; }) std::printf(" ub_snapshot=%d", (int)p.ub_snapshot); else std::printf(" ub_snapshot=-1");
    if constexpr (requires(const P& dp) { dp.split_ub_flush; }) std::printf(" split_ub_flush=%d", (int)p.split_ub_flush); else std::printf(" split_ub_flush=-1");
    if constexpr (requires(const P& dp) { dp.native_float_add; }) std::printf(" native_float_add=%d", (int)p.native_float_add); else std::printf(" native_float_add=-1");
    if constexpr (requires(const P& dp) { dp.warp64; }) std::printf(" warp64=%d", (int)p.warp64); else std::printf(" warp64=-1");
    if constexpr (requires(const P& dp) { dp.mesh_shared_warp; }) std::printf(" mesh_shared_warp=%d", (int)p.mesh_shared_warp); else std::printf(" mesh_shared_warp=-1");
    if constexpr (requires(const P& dp) { dp.batch_submits; }) std::printf(" batch_submits=%d", (int)p.batch_submits); else std::printf(" batch_submits=-1");
    if constexpr (requires(const P& dp) { dp.mma_unroll_try; }) std::printf(" mma_unroll_try=%d", (int)p.mma_unroll_try); else std::printf(" mma_unroll_try=-1");
    if constexpr (requires(const P& dp) { dp.mma_stage_b_try; }) std::printf(" mma_stage_b_try=%d", (int)p.mma_stage_b_try); else std::printf(" mma_stage_b_try=-1");
    if constexpr (requires(const P& dp) { dp.cached_page_table; }) std::printf(" cached_page_table=%d", (int)p.cached_page_table); else std::printf(" cached_page_table=-1");
    if constexpr (requires(const P& dp) { dp.global_table_loop; }) std::printf(" global_table_loop=%d", (int)p.global_table_loop); else std::printf(" global_table_loop=-1");
    if constexpr (requires(const P& dp) { dp.occ_copy; }) std::printf(" occ_copy=%d", (int)p.occ_copy); else std::printf(" occ_copy=-1");
    if constexpr (requires(const P& dp) { dp.intel_side_by_side_auto; }) std::printf(" intel_side_by_side_auto=%d", (int)p.intel_side_by_side_auto); else std::printf(" intel_side_by_side_auto=-1");
    if constexpr (requires(const P& dp) { dp.fsr4_tune; }) std::printf(" fsr4_tune=%d", (int)p.fsr4_tune); else std::printf(" fsr4_tune=-1");
    if constexpr (requires(const P& dp) { dp.fsr4_arrays_to_buffer; }) std::printf(" fsr4_arrays_to_buffer=%d", (int)p.fsr4_arrays_to_buffer); else std::printf(" fsr4_arrays_to_buffer=-1");
    if constexpr (requires(const P& dp) { dp.fsr4_postpass_wave64; }) std::printf(" fsr4_postpass_wave64=%d", (int)p.fsr4_postpass_wave64); else std::printf(" fsr4_postpass_wave64=-1");
    if constexpr (requires(const P& dp) { dp.fsr4_compact_builds; }) std::printf(" fsr4_compact_builds=%d", (int)p.fsr4_compact_builds); else std::printf(" fsr4_compact_builds=-1");
    if constexpr (requires(const P& dp) { dp.gpu_clock_adapt; }) std::printf(" gpu_clock_adapt=%d", (int)p.gpu_clock_adapt); else std::printf(" gpu_clock_adapt=-1");
    if constexpr (requires(const P& dp) { dp.readback_late_newest; }) std::printf(" readback_late_newest=%d", (int)p.readback_late_newest); else std::printf(" readback_late_newest=-1");
    if constexpr (requires(const P& dp) { dp.acquire_ahead; }) std::printf(" acquire_ahead=%d", (int)p.acquire_ahead); else std::printf(" acquire_ahead=-1");
    if constexpr (requires(const P& dp) { dp.present_gate; }) std::printf(" present_gate=%d", (int)p.present_gate); else std::printf(" present_gate=-1");
    if constexpr (requires(const P& dp) { dp.vsync_auto_fifo; }) std::printf(" vsync_auto_fifo=%d", (int)p.vsync_auto_fifo); else std::printf(" vsync_auto_fifo=-1");
    if constexpr (requires(const P& dp) { dp.kinds_ahead; }) std::printf(" kinds_ahead=%d", (int)p.kinds_ahead); else std::printf(" kinds_ahead=-1");
    if constexpr (requires(const P& dp) { dp.pcache_small_pc; }) std::printf(" pcache_small_pc=%d", (int)p.pcache_small_pc); else std::printf(" pcache_small_pc=-1");
    if constexpr (requires(const P& dp) { dp.bc_small_runs; }) std::printf(" bc_small_runs=%d", (int)p.bc_small_runs); else std::printf(" bc_small_runs=-1");
    if constexpr (requires(const P& dp) { dp.small_vram_textures; }) std::printf(" small_vram_textures=%d", (int)p.small_vram_textures); else std::printf(" small_vram_textures=-1");
    if constexpr (requires(const P& dp) { dp.astc_bc_all; }) std::printf(" astc_bc_all=%d", (int)p.astc_bc_all); else std::printf(" astc_bc_all=-1");
    if constexpr (requires(const P& dp) { dp.room_in_blocks_rule; }) std::printf(" room_in_blocks_rule=%d", (int)p.room_in_blocks_rule); else std::printf(" room_in_blocks_rule=-1");
    if constexpr (requires(const P& dp) { dp.squeeze_damped; }) std::printf(" squeeze_damped=%d", (int)p.squeeze_damped); else std::printf(" squeeze_damped=-1");
    if constexpr (requires(const P& dp) { dp.linux_hold_caps_budget; }) std::printf(" linux_hold_caps_budget=%d", (int)p.linux_hold_caps_budget); else std::printf(" linux_hold_caps_budget=-1");
    if constexpr (requires(const P& dp) { dp.dlss_cnn; }) std::printf(" dlss_cnn=%d", (int)p.dlss_cnn); else std::printf(" dlss_cnn=-1");
    if constexpr (requires(const P& dp) { dp.auto_render_third; }) std::printf(" auto_render_third=%d", (int)p.auto_render_third); else std::printf(" auto_render_third=-1");
    if constexpr (requires(const P& dp) { dp.rtx; }) std::printf(" rtx=%d", (int)p.rtx); else std::printf(" rtx=-1");
    if constexpr (requires(const P& dp) { dp.rdna4; }) std::printf(" rdna4=%d", (int)p.rdna4); else std::printf(" rdna4=-1");
    if constexpr (requires(const P& dp) { dp.threaded_auto_render; }) std::printf(" threaded_auto_render=%d", (int)p.threaded_auto_render); else std::printf(" threaded_auto_render=-1");
    if constexpr (requires(const P& dp) { dp.threaded_auto_recorder; }) std::printf(" threaded_auto_recorder=%d", (int)p.threaded_auto_recorder); else std::printf(" threaded_auto_recorder=-1");
    if constexpr (requires(const P& dp) { dp.drop_modules_small_ram; }) std::printf(" drop_modules_small_ram=%d", (int)p.drop_modules_small_ram); else std::printf(" drop_modules_small_ram=-1");
    if constexpr (requires(const P& dp) { dp.native_zstd_keep_core; }) std::printf(" native_zstd_keep_core=%d", (int)p.native_zstd_keep_core); else std::printf(" native_zstd_keep_core=-1");
    if constexpr (requires(const P& dp) { dp.set_for_tables; }) std::printf(" set_for_tables=%d", (int)p.set_for_tables); else std::printf(" set_for_tables=-1");
    if constexpr (requires(const P& dp) { dp.set_for_lengths; }) std::printf(" set_for_lengths=%d", (int)p.set_for_lengths); else std::printf(" set_for_lengths=-1");
    if constexpr (requires(const P& dp) { dp.index8_size; }) std::printf(" index8_size=%d", (int)p.index8_size); else std::printf(" index8_size=-1");
    if constexpr (requires(const P& dp) { dp.index8_raw; }) std::printf(" index8_raw=%d", (int)p.index8_raw); else std::printf(" index8_raw=-1");
    if constexpr (requires(const P& dp) { dp.worker_caches; }) std::printf(" worker_caches=%d", (int)p.worker_caches); else std::printf(" worker_caches=-1");
    if constexpr (requires(const P& dp) { dp.pcache_no_load; }) std::printf(" pcache_no_load=%d", (int)p.pcache_no_load); else std::printf(" pcache_no_load=-1");
    if constexpr (requires(const P& dp) { dp.compiler_service; }) std::printf(" compiler_service=%d", (int)p.compiler_service); else std::printf(" compiler_service=-1");
    if constexpr (requires(const P& dp) { dp.gp_split_loads; }) std::printf(" gp_split_loads=%d", (int)p.gp_split_loads); else std::printf(" gp_split_loads=-1");
    if constexpr (requires(const P& dp) { dp.demote_guard; }) std::printf(" demote_guard=%d", (int)p.demote_guard); else std::printf(" demote_guard=-1");
    if constexpr (requires(const P& dp) { dp.texel_codecs_auto; }) std::printf(" texel_codecs_auto=%d", (int)p.texel_codecs_auto); else std::printf(" texel_codecs_auto=-1");
    if constexpr (requires(const P& dp) { dp.null_emulation; }) std::printf(" null_emulation=%d", (int)p.null_emulation); else std::printf(" null_emulation=-1");
    if constexpr (requires(const P& dp) { dp.game_row_fsr3; }) std::printf(" game_row_fsr3=%d", (int)p.game_row_fsr3); else std::printf(" game_row_fsr3=-1");
    if constexpr (requires(const P& dp) { dp.mesh_nocull_list; }) std::printf(" mesh_nocull_list=%d", (int)p.mesh_nocull_list); else std::printf(" mesh_nocull_list=-1");
    if constexpr (requires(const P& dp) { dp.typeless_int_view; }) std::printf(" typeless_int_view=%d", (int)p.typeless_int_view); else std::printf(" typeless_int_view=-1");
    if constexpr (requires(const P& dp) { dp.mesh_batch; }) std::printf(" mesh_batch=%d", (int)p.mesh_batch); else std::printf(" mesh_batch=-1");
    if constexpr (requires(const P& dp) { dp.mesh_census; }) std::printf(" mesh_census=%d", (int)p.mesh_census); else std::printf(" mesh_census=-1");
    if constexpr (requires(const P& dp) { dp.drawid_indirect; }) std::printf(" drawid_indirect=%d", (int)p.drawid_indirect); else std::printf(" drawid_indirect=-1");
    if constexpr (requires(const P& dp) { dp.fan_indirect; }) std::printf(" fan_indirect=%d", (int)p.fan_indirect); else std::printf(" fan_indirect=-1");
    if constexpr (requires(const P& dp) { dp.update_via_stream; }) std::printf(" update_via_stream=%d", (int)p.update_via_stream); else std::printf(" update_via_stream=-1");
    if constexpr (requires(const P& dp) { dp.driver_census; }) std::printf(" driver_census=%d", (int)p.driver_census); else std::printf(" driver_census=-1");
    std::printf(" equal_depth_bias=%lld", (long long)p.equal_depth_bias);
    std::printf(" mesh_mode=%lld", (long long)p.mesh_mode);
    std::printf(" fallback_phi_limit=%lld", (long long)p.fallback_phi_limit);
    std::printf(" retired_mode=%lld", (long long)p.retired_mode);
    std::printf(" idle_import_high_pct=%lld", (long long)p.idle_import_high_pct);
    std::printf(" import_chunk_mb=%lld", (long long)p.import_chunk_mb);
    std::printf(" texture_budget=%lld", mbs(p.texture_budget));
    std::printf(" mirror_budget=%lld", mbs(p.mirror_budget));
    std::printf(" target_pool_mb=%lld", (long long)p.target_pool_mb);
    std::printf(" compact_min_free=%lld", mbs(p.compact_min_free));
    std::printf(" wb_shadow_cap=%lld", mbs(p.wb_shadow_cap));
    std::printf(" cap_spare_max=%lld", mbs(p.cap_spare_max));
    std::printf(" staging_keep=%lld", mbs(p.staging_keep));
    std::printf(" image_blocks_at_start=%lld", (long long)p.image_blocks_at_start);
    std::printf(" vma_block=%lld", mbs(p.vma_block));
    std::printf(" target_block=%lld", mbs(p.target_block));
    std::printf(" count_line_pct=%lld", (long long)p.count_line_pct);
    std::printf(" auto_tier=%lld", (long long)p.auto_tier);
    std::printf(" workers=%lld", (long long)p.workers);
    std::printf(" capture_helpers=%lld", (long long)p.capture_helpers);
    std::printf(" texture_threads=%lld", (long long)p.texture_threads);
    std::printf(" texture_gather_threads=%lld", (long long)p.texture_gather_threads);
    std::printf(" program_workers_in_play=%lld", (long long)p.program_workers_in_play);
    std::printf(" replay_queue_priority=%lld", queue_priority_of(p));
    std::printf("\n");
}
static int run_case(const char*) {
    for (int i = 0; i < 4; ++i) {
        draw_fixture::open = true;
        draw_fixture::events.clear();
        draw_fixture::draw(i != 2, i == 1 ? 0xdc5db6b9f2ab0da2ull : 0xdc5db6b9f2ab0da3ull);
        std::printf("HOOK %d %s\n", i, draw_fixture::events.c_str());
    }
    const D devices[] = {
        {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads", 0x10DE, 0x2204, VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "580.105.08", "NVIDIA GeForce RTX 3090", 0, 0, 24576ull, 24000ull, 32768ull, 24u, 24u, 12u, 1, 1, 1, 1, 1, 1, 1, 32u, 32u, 0x0u},
        {"RTX 4070 Laptop (8 GB), NVIDIA's Windows driver", 0x10DE, 0x2860, VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "581.57", "NVIDIA GeForce RTX 4070 Laptop GPU", 1, 0, 8188ull, 7400ull, 16200ull, 16u, 16u, 8u, 1, 1, 1, 1, 1, 1, 1, 32u, 32u, 0x0u},
        {"GTX 1650 (4 GB), NVK", 0x10DE, 0x1F82, VK_DRIVER_ID_MESA_NVK, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "Mesa 26.0.1", "NVIDIA GeForce GTX 1650 (NVK TU117)", 0, 0, 4096ull, 3900ull, 16000ull, 8u, 8u, 4u, 0, 1, 0, 0, 0, 1, 1, 32u, 32u, 0x0u},
        {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler)", 0x1002, 0x73DF, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800161u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "26.10.1 (AMD proprietary shader compiler)", "AMD Radeon RX 6700 XT", 1, 0, 12272ull, 11500ull, 32600ull, 12u, 12u, 6u, 1, 1, 0, 0, 0, 1, 1, 64u, 64u, 0xFFu},
        {"RX 9070 XT, AMD's Windows driver (LLPC)", 0x1002, 0x7550, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800161u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "26.10.1 (LLPC)", "AMD Radeon RX 9070 XT", 1, 0, 16304ull, 15300ull, 32600ull, 16u, 16u, 8u, 1, 1, 1, 1, 0, 1, 1, 64u, 64u, 0xFFu},
        {"Radeon AI PRO R9700, AMD's Windows driver (LLPC)", 0x1002, 0x7551, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800161u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "26.10.1 (LLPC)", "AMD Radeon AI PRO R9700", 1, 0, 16304ull, 15300ull, 32600ull, 16u, 16u, 8u, 1, 1, 1, 1, 0, 1, 1, 64u, 64u, 0xFFu},
        {"Radeon AI PRO R9700, AMD's proprietary driver on Linux (AMDGPU-PRO)", 0x1002, 0x7551, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800161u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "26.10.1 (LLPC)", "AMD Radeon AI PRO R9700", 0, 0, 16304ull, 15300ull, 32600ull, 16u, 16u, 8u, 1, 1, 1, 1, 0, 1, 1, 64u, 64u, 0xFFu},
        {"RX 6800 XT, RADV", 0x1002, 0x73BF, VK_DRIVER_ID_MESA_RADV, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "Mesa 26.2.5", "AMD Radeon RX 6800 XT (RADV NAVI21)", 0, 0, 16368ull, 16000ull, 32000ull, 16u, 16u, 8u, 1, 1, 1, 0, 0, 1, 1, 64u, 64u, 0xFFu},
        {"RX 9070 XT, RADV", 0x1002, 0x7550, VK_DRIVER_ID_MESA_RADV, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "Mesa 26.2.6", "AMD Radeon RX 9070 XT (RADV GFX1201)", 0, 0, 16304ull, 15300ull, 32600ull, 16u, 16u, 8u, 1, 1, 1, 0, 0, 1, 1, 64u, 64u, 0xFFu},
        {"RX 580 (8 GB), RADV on GCN", 0x1002, 0x67DF, VK_DRIVER_ID_MESA_RADV, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "Mesa 26.2.5", "AMD Radeon RX 580 Series (RADV POLARIS10)", 0, 0, 8192ull, 8000ull, 16000ull, 8u, 8u, 4u, 0, 1, 1, 0, 0, 0, 1, 64u, 64u, 0x0u},
        {"RX Vega 64 (8 GB), RADV on GFX9", 0x1002, 0x687F, VK_DRIVER_ID_MESA_RADV, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "Mesa 26.2.5", "AMD Radeon RX Vega (RADV VEGA10)", 0, 0, 8176ull, 7900ull, 16000ull, 8u, 8u, 8u, 0, 1, 1, 0, 0, 1, 1, 64u, 64u, 0x0u},
        {"Steam Deck (LCD), RADV", 0x1002, 0x163F, VK_DRIVER_ID_MESA_RADV, 0x0u, VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, "Mesa 25.1.0", "AMD Custom GPU 0405 (RADV VANGOGH)", 0, 1, 7168ull, 6800ull, 14800ull, 8u, 8u, 4u, 1, 1, 1, 0, 0, 1, 1, 64u, 64u, 0xFFu},
        {"RX 6800, AMDVLK", 0x1002, 0x73BF, VK_DRIVER_ID_AMD_OPEN_SOURCE, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "2025.Q2.1 (LLPC)", "AMD Radeon RX 6800", 0, 0, 16368ull, 16000ull, 32000ull, 12u, 12u, 6u, 1, 1, 0, 0, 0, 1, 1, 64u, 64u, 0xFFu},
        {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver", 0x8086, 0x9A78, VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x195BB0u, VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, "101.7088", "Intel(R) UHD Graphics", 1, 0, 8100ull, 7402ull, 16100ull, 4u, 4u, 2u, 0, 1, 1, 0, 0, 1, 1, 32u, 32u, 0xFFu},
        {"Arc 140V (Core Ultra 7 258V, Lunar Lake), Intel's Windows driver 101.8991", 0x8086, 0x64A0, VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x19631Fu, VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, "101.8991", "Intel(R) Arc(TM) 140V GPU (16GB)", 1, 0, 18409ull, 17641ull, 32297ull, 8u, 8u, 8u, 1, 1, 1, 1, 0, 1, 1, 32u, 32u, 0xE0u},
        {"Arc B580, Intel's Windows driver 101.9154", 0x8086, 0xE20B, VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x1963C2u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "101.9154", "Intel(R) Arc(TM) B580 Graphics", 1, 0, 12216ull, 11600ull, 32500ull, 20u, 20u, 14u, 1, 1, 1, 0, 0, 1, 1, 32u, 32u, 0xFFu},
        {"Arc B570, Intel's Windows driver 101.9175", 0x8086, 0xE20C, VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x1963D7u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "101.9175", "Intel(R) Arc(TM) B570 Graphics", 1, 0, 10074ull, 9305ull, 16311ull, 12u, 12u, 6u, 1, 1, 1, 0, 0, 1, 1, 32u, 32u, 0xFFu},
        {"Arc A750, Intel's Windows driver 101.9175", 0x8086, 0x56A1, VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x1963D7u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "101.9175", "Intel(R) Arc(TM) A750 Graphics", 1, 0, 8128ull, 7700ull, 16200ull, 12u, 12u, 6u, 1, 1, 1, 0, 0, 1, 1, 32u, 32u, 0xFFu},
        {"Iris Xe, ANV", 0x8086, 0x9A49, VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x0u, VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, "Mesa 26.0.1", "Mesa Intel(R) Xe Graphics (TGL GT2)", 0, 0, 11850ull, 10000ull, 15800ull, 8u, 8u, 4u, 0, 1, 1, 0, 0, 1, 1, 32u, 32u, 0xFFu},
        {"llvmpipe", 0x10005, 0x0, VK_DRIVER_ID_MESA_LLVMPIPE, 0x0u, VK_PHYSICAL_DEVICE_TYPE_CPU, "Mesa 26.0.1 (LLVM 20.1.8)", "llvmpipe (LLVM 20.1.8, 256 bits)", 0, 0, 32000ull, 25600ull, 32000ull, 16u, 16u, 8u, 0, 1, 0, 0, 0, 1, 1, 8u, 8u, 0x0u},
        {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver", 0x10DE, 0x2520, VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "581.57", "NVIDIA GeForce RTX 3060 Laptop GPU", 1, 0, 6144ull, 5700ull, 16200ull, 16u, 16u, 8u, 1, 1, 1, 1, 1, 1, 1, 32u, 32u, 0x0u},
        {"RTX 4090 (24 GB), NVIDIA's Windows driver", 0x10DE, 0x2684, VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x0u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "581.57", "NVIDIA GeForce RTX 4090", 1, 0, 24564ull, 23500ull, 65000ull, 32u, 32u, 16u, 1, 1, 1, 1, 1, 1, 1, 32u, 32u, 0x0u},
        {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN)", 0x1002, 0x6FDF, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800117u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "26.5.2 (AMD proprietary shader compiler)", "AMD Radeon RX 580 2048SP", 1, 0, 8176ull, 7378ull, 16300ull, 12u, 12u, 6u, 0, 1, 0, 0, 0, 1, 1, 64u, 64u, 0x0u},
        {"RX 5700 (8 GB), AMD's Windows driver (RDNA 1 compiler)", 0x1002, 0x731F, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800161u, VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU, "25.9.1 (AMD proprietary shader compiler)", "AMD Radeon RX 5700", 1, 0, 8176ull, 7378ull, 16300ull, 12u, 12u, 6u, 0, 1, 0, 0, 0, 1, 1, 64u, 64u, 0x20u},
        {"Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads", 0x1002, 0x164E, VK_DRIVER_ID_AMD_PROPRIETARY, 0x800161u, VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, "26.10.1 (AMD proprietary shader compiler)", "AMD Radeon(TM) Graphics", 1, 0, 16300ull, 10232ull, 32600ull, 24u, 8u, 4u, 1, 1, 0, 0, 0, 1, 1, 64u, 64u, 0xFFu},
        {"Radeon 860M (0x1002:0x1114), AMD's Windows driver 26.10.1 (LLPC)", 0x1002, 0x1114, VK_DRIVER_ID_AMD_PROPRIETARY, 0x8001A0u, VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU, "26.10.1 (LLPC)", "AMD Radeon(TM) 860M Graphics", 1, 0, 6144ull, 12288ull, 26283ull, 16u, 16u, 8u, 1, 1, 1, 1, 0, 1, 1, 64u, 64u, 0xF0u},
    };
    int k = 0;
    for (const D& d : devices) {
        const DeviceFacts f = facts_of(d);
        const DevicePolicy p = device_policy(f);
        print_policy(k, p);
        log_block(k, p, f);
        k++;
    }
    {   // (a driver that says a lot about itself: the lines stay under their length)
        DeviceFacts f = facts_of(devices[0]);
        const std::string wordy(300, 'x');
        f.driver_info = wordy.c_str();
        log_block(-1, device_policy(f), f);
    }
    {   // (a PC nothing is known of: the defaults do not divide by a count or a size that is 0)
        const DeviceFacts none{};
        const DevicePolicy p = device_policy(none);
        std::printf("NONE %d %d %u %lld %lld\n", (int)p.mirrors, p.auto_tier, p.workers, mbs(p.texture_budget), mbs(p.mirror_budget));
    }
    {   // (every setting and switch set at once, the switches with long values: the notes are cut, not overrun)
        env.clear();
        const std::string wordy(200, '9');
        for (const char* name : {"RX_VK_ASTC_CPU", "RX_VK_EQ_BIAS", "RX_VK_QUEUE_PRIORITY"}) env[name] = wordy;
        settings = LsSettings{};
        settings.buffer_mirrors = 2;
        settings.split_ub_flush = 2;
        settings.ub_snapshot = 2;
        settings.batch_submits = 2;
        settings.compute_builds_serial = 2;
        settings.pcache_fetch_lock = 2;
        settings.split_before_draw = 2;
        settings.occlusion_copy = 2;
        settings.acquire_ahead = 2;
        settings.mesh_strict_fmul = 2;
        settings.bc_copy_per_layer = 2;
        settings.a2c_in_pipeline = 2;
        settings.fsr4_tune = 2;
        settings.position_invariant = 2;
        settings.capture_spare_mb = 1000000;
        settings.staging_keep_mb = 1000000;
        settings.background_workers = 1000000;
        settings.fetch_bounds = 2;
        settings.nan_bits = 2;
        settings.gather_offset = 2;
        settings.equal_depth_bias = 1000000;
        settings.sparse_keep = 2;
        settings.mirror_small = 2;
        const DeviceFacts f = facts_of(devices[0]);
        DevicePolicy p = device_policy(f);
        device_policy_settings(p, f, settings);
        device_policy_env(p, f, get);
        std::printf("NOTES %zu\n", std::strlen(p.switch_notes));
        log_block(-2, p, f);
    }
    env.clear(); settings = LsSettings{}; env_case(0, devices[0]);
    env.clear(); settings = LsSettings{}; settings.batch_submits = 2; env_case(1, devices[0]);
    env.clear(); settings = LsSettings{}; settings.batch_submits = 1; env_case(2, devices[7]);
    env.clear(); settings = LsSettings{}; settings.batch_submits = 0; env_case(3, devices[7]);
    env.clear(); settings = LsSettings{}; settings.batch_submits = 3; env_case(4, devices[7]);
    env.clear(); settings = LsSettings{}; settings.compute_builds_serial = 2; env_case(5, devices[0]);
    env.clear(); settings = LsSettings{}; settings.compute_builds_serial = 1; env_case(6, devices[13]);
    env.clear(); settings = LsSettings{}; settings.compute_builds_serial = 0; env_case(7, devices[13]);
    env.clear(); settings = LsSettings{}; settings.mesh_strict_fmul = 1; env_case(8, devices[3]);
    env.clear(); settings = LsSettings{}; settings.mesh_strict_fmul = 2; env_case(9, devices[7]);
    env.clear(); settings = LsSettings{}; settings.bc_copy_per_layer = 1; env_case(10, devices[3]);
    env.clear(); settings = LsSettings{}; settings.bc_copy_per_layer = 0; env_case(11, devices[3]);
    env.clear(); settings = LsSettings{}; settings.bc_copy_per_layer = 2; env_case(12, devices[0]);
    env.clear(); settings = LsSettings{}; settings.a2c_in_pipeline = 1; env_case(13, devices[22]);
    env.clear(); settings = LsSettings{}; settings.a2c_in_pipeline = 0; env_case(14, devices[22]);
    env.clear(); settings = LsSettings{}; settings.a2c_in_pipeline = 2; env_case(15, devices[3]);
    env.clear(); settings = LsSettings{}; settings.sparse_keep = 1; env_case(16, devices[22]);
    env.clear(); settings = LsSettings{}; settings.sparse_keep = 0; env_case(17, devices[22]);
    env.clear(); settings = LsSettings{}; settings.sparse_keep = 2; env_case(18, devices[3]);
    env.clear(); settings = LsSettings{}; settings.mirror_small = 1; env_case(19, devices[22]);
    env.clear(); settings = LsSettings{}; settings.mirror_small = 0; env_case(20, devices[22]);
    env.clear(); settings = LsSettings{}; settings.mirror_small = 2; env_case(21, devices[3]);
    env.clear(); settings = LsSettings{}; settings.pcache_fetch_lock = 2; settings.split_before_draw = 2; settings.ub_snapshot = 2; env_case(22, devices[0]);
    env.clear(); settings = LsSettings{}; settings.pcache_fetch_lock = 1; settings.split_before_draw = 1; settings.ub_snapshot = 1; settings.occlusion_copy = 1; env_case(23, devices[15]);
    env.clear(); settings = LsSettings{}; settings.pcache_fetch_lock = 0; settings.split_before_draw = 0; settings.ub_snapshot = 0; settings.occlusion_copy = 0; env_case(24, devices[15]);
    env.clear(); settings = LsSettings{}; settings.occlusion_copy = 2; env_case(25, devices[0]);
    env.clear(); settings = LsSettings{}; settings.buffer_mirrors = 1; env_case(26, devices[0]);
    env.clear(); settings = LsSettings{}; settings.buffer_mirrors = 1; env_case(27, devices[15]);
    env.clear(); settings = LsSettings{}; settings.buffer_mirrors = 1; settings.split_ub_flush = 2; env_case(28, devices[15]);
    env.clear(); settings = LsSettings{}; settings.buffer_mirrors = 2; env_case(29, devices[13]);
    env.clear(); settings = LsSettings{}; settings.split_ub_flush = 2; env_case(30, devices[13]);
    env.clear(); settings = LsSettings{}; settings.split_ub_flush = 1; env_case(31, devices[0]);
    env.clear(); settings = LsSettings{}; settings.split_ub_flush = 0; env_case(32, devices[0]);
    env.clear(); settings = LsSettings{}; settings.fsr4_tune = 1; env_case(33, devices[3]);
    env.clear(); settings = LsSettings{}; settings.fsr4_tune = 2; env_case(34, devices[3]);
    env.clear(); settings = LsSettings{}; settings.fsr4_tune = 2; env_case(35, devices[0]);
    env.clear(); settings = LsSettings{}; settings.position_invariant = 1; env_case(36, devices[3]);
    env.clear(); settings = LsSettings{}; settings.position_invariant = 2; env_case(37, devices[3]);
    env.clear(); settings = LsSettings{}; settings.position_invariant = 0; env_case(38, devices[3]);
    env.clear(); settings = LsSettings{}; settings.background_workers = 1; env_case(39, devices[0]);
    env.clear(); settings = LsSettings{}; settings.background_workers = 16; env_case(40, devices[0]);
    env.clear(); settings = LsSettings{}; settings.background_workers = 17; env_case(41, devices[0]);
    env.clear(); settings = LsSettings{}; settings.background_workers = 0; env_case(42, devices[0]);
    env.clear(); settings = LsSettings{}; settings.background_workers = -3; env_case(43, devices[0]);
    env.clear(); settings = LsSettings{}; settings.capture_spare_mb = 65; env_case(44, devices[20]);
    env.clear(); settings = LsSettings{}; settings.capture_spare_mb = 1; env_case(45, devices[20]);
    env.clear(); settings = LsSettings{}; settings.capture_spare_mb = 0; env_case(46, devices[20]);
    env.clear(); settings = LsSettings{}; settings.staging_keep_mb = 257; env_case(47, devices[20]);
    env.clear(); settings = LsSettings{}; settings.staging_keep_mb = 1; env_case(48, devices[20]);
    env.clear(); settings = LsSettings{}; settings.staging_keep_mb = 0; env_case(49, devices[20]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 1; env_case(50, devices[3]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 2; env_case(51, devices[3]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 0; env_case(52, devices[3]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 1; env_case(53, devices[0]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 2; env_case(54, devices[20]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 1; env_case(55, devices[7]);
    env.clear(); settings = LsSettings{}; settings.acquire_ahead = 1; env_case(56, devices[13]);
    env.clear(); settings = LsSettings{}; env["RX_VK_PRESENT_GATE"] = "0"; env_case(57, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_PRESENT_GATE"] = ""; env_case(58, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_PRESENT_GATE"] = "1"; env_case(59, devices[7]);
    env.clear(); settings = LsSettings{}; env["RX_VK_PRESENT_GATE"] = "on"; env_case(60, devices[3]);
    env.clear(); settings = LsSettings{}; env["RX_VK_VSYNC_AUTO_FIFO"] = "0"; env_case(61, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_VSYNC_AUTO_FIFO"] = ""; env_case(62, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_VSYNC_AUTO_FIFO"] = "1"; env_case(63, devices[7]);
    env.clear(); settings = LsSettings{}; env["RX_VK_VSYNC_AUTO_FIFO"] = "on"; env_case(64, devices[3]);
    env.clear(); settings = LsSettings{}; settings.fetch_bounds = 2; settings.nan_bits = 2; settings.gather_offset = 2; env_case(65, devices[0]);
    env.clear(); settings = LsSettings{}; settings.fetch_bounds = 1; settings.gather_offset = 1; env_case(66, devices[3]);
    env.clear(); settings = LsSettings{}; settings.fetch_bounds = 0; settings.nan_bits = 0; settings.gather_offset = 0; env_case(67, devices[3]);
    env.clear(); settings = LsSettings{}; env["RX_VK_ASTC_CPU"] = "1"; env_case(68, devices[24]);
    env.clear(); settings = LsSettings{}; env["RX_VK_ASTC_CPU"] = "0"; env_case(69, devices[24]);
    env.clear(); settings = LsSettings{}; env["RX_VK_ASTC_CPU"] = ""; env_case(70, devices[24]);
    env.clear(); settings = LsSettings{}; env["RX_VK_ASTC_CPU"] = "1"; env_case(71, devices[13]);
    env.clear(); settings = LsSettings{}; env["RX_VK_ASTC_CPU"] = "yes"; env_case(72, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_ASTC_CPU"] = " OFF "; env_case(73, devices[0]);
    env.clear(); settings = LsSettings{}; settings.equal_depth_bias = 33; env_case(74, devices[0]);
    env.clear(); settings = LsSettings{}; settings.equal_depth_bias = 1; env_case(75, devices[13]);
    env.clear(); settings = LsSettings{}; settings.equal_depth_bias = 10000; env_case(76, devices[13]);
    env.clear(); settings = LsSettings{}; settings.equal_depth_bias = 20000; env_case(77, devices[13]);
    env.clear(); settings = LsSettings{}; settings.equal_depth_bias = 0; env_case(78, devices[13]);
    env.clear(); settings = LsSettings{}; settings.equal_depth_bias = -1; env_case(79, devices[13]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "0"; env_case(80, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "off"; env_case(81, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "medium"; env_case(82, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "low"; env_case(83, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = ""; env_case(84, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "lowest"; env_case(85, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "1"; env_case(86, devices[20]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "low"; env_case(87, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "high"; env_case(88, devices[7]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = " Low "; env_case(89, devices[3]);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "REALTIME"; env_case(90, devices[13]);
    env.clear(); settings = LsSettings{}; env["RX_VK_MESH_OPT"] = "1"; env["RX_VK_NATIVE_FADD"] = "0"; env["RX_VK_VRAM_MB"] = "1"; env_case(91, devices[0]);
    env.clear(); settings = LsSettings{}; settings.mesh_strict_fmul = 1; env_case(92, devices[0]);
    env.clear(); settings = LsSettings{}; env_case(93, devices[11]);
    env.clear(); settings = LsSettings{}; env["RX_VK_KINDS_AHEAD"] = ""; env_case(94, devices[11]);
    env.clear(); settings = LsSettings{}; env["RX_VK_KINDS_AHEAD"] = "1"; env_case(95, devices[11]);
    env.clear(); settings = LsSettings{}; env["RX_VK_KINDS_AHEAD"] = "0"; env_case(96, devices[11]);
    env.clear(); settings = LsSettings{}; env_case(97, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_KINDS_AHEAD"] = "0"; env_case(98, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_KINDS_AHEAD"] = "on"; env_case(99, devices[0]);
    env.clear(); settings = LsSettings{}; env["RX_VK_KINDS_AHEAD"] = "1"; env_case(100, devices[25]);
    {   // (frame generation at the start and the Game queue priority row: every PC's replay queue's priority by them, no
        // switch set)
        int k = 0;
        for (const D& d : devices) {
            for (int fg : {0, 1, 2, 8})
                for (int row : {0, 1}) {
                    DeviceFacts f = facts_of(d);
                    set_framegen(f, fg);
                    set_row(f, row != 0);
                    std::printf("FG %d %d %d %lld\n", k, fg, row, queue_priority_of(device_policy(f)));
                }
            k++;
        }
    }
    env.clear(); settings = LsSettings{}; fg_case(0, devices[21], 2, true);
    env.clear(); settings = LsSettings{}; fg_case(1, devices[21], 1, true);
    env.clear(); settings = LsSettings{}; fg_case(2, devices[20], 3, true);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "0"; fg_case(3, devices[21], 2, true);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "low"; fg_case(4, devices[21], 0, true);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "medium"; fg_case(5, devices[21], 4, true);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "lowest"; fg_case(6, devices[21], 2, true);
    env.clear(); settings = LsSettings{}; fg_case(7, devices[0], 2, true);
    env.clear(); settings = LsSettings{}; fg_case(8, devices[3], 2, true);
    env.clear(); settings = LsSettings{}; fg_case(9, devices[21], 2, false);
    env.clear(); settings = LsSettings{}; fg_case(10, devices[20], 8, false);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "low"; fg_case(11, devices[21], 2, false);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "off"; fg_case(12, devices[21], 2, false);
    env.clear(); settings = LsSettings{}; env["RX_VK_QUEUE_PRIORITY"] = "lowest"; fg_case(13, devices[21], 2, false);
    std::printf("RULE 0 %lld\n", ([](const auto& f) { const auto p = device_policy(f); if constexpr (requires { p.maxwell_bc4_pass_split; }) return (long long)p.maxwell_bc4_pass_split; else return 0LL; }([] { DeviceFacts f{}; f.vendor_id = 0x10DE; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; return f; }())));
    std::printf("RULE 1 %lld\n", ([](const auto& f) { const auto p = device_policy(f); if constexpr (requires { p.maxwell_bc4_pass_split; }) return (long long)p.maxwell_bc4_pass_split; else return 0LL; }([] { DeviceFacts f{}; f.vendor_id = 0x10DE; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_MESA_NVK; return f; }())));
    std::printf("RULE 2 %lld\n", (long long)[] { DeviceFacts f{}; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; f.windows = true; return device_policy(f).maxwell_bc4_pass_split; }());
    std::printf("RULE 3 %lld\n", (long long)[] { DeviceFacts f{}; f.device_id = 0x13b1; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; return device_policy(f).maxwell_bc4_pass_split; }());
    std::printf("RULE 4 %lld\n", mbs(policy_rule::cap_spare_max(0)));
    std::printf("RULE 5 %lld\n", mbs(policy_rule::cap_spare_max(6656 * policy_rule::kMB)));
    std::printf("RULE 6 %lld\n", mbs(policy_rule::cap_spare_max(6656 * policy_rule::kMB + 1)));
    std::printf("RULE 7 %lld\n", mbs(policy_rule::staging_keep(0)));
    std::printf("RULE 8 %lld\n", mbs(policy_rule::staging_keep(6656 * policy_rule::kMB)));
    std::printf("RULE 9 %lld\n", mbs(policy_rule::staging_keep(6656 * policy_rule::kMB + 1)));
    std::printf("RULE 10 %lld\n", (long long)policy_rule::small_vram_textures(4608 * policy_rule::kMB, false, 0));
    std::printf("RULE 11 %lld\n", (long long)policy_rule::small_vram_textures(4608 * policy_rule::kMB + 1, false, 0));
    std::printf("RULE 12 %lld\n", (long long)policy_rule::small_vram_textures(0, false, 0));
    std::printf("RULE 13 %lld\n", (long long)policy_rule::small_vram_textures(0, true, 16384 * policy_rule::kMB));
    std::printf("RULE 14 %lld\n", (long long)policy_rule::small_vram_textures(0, true, 16384 * policy_rule::kMB + 1));
    std::printf("RULE 15 %lld\n", (long long)policy_rule::small_vram_textures(0, true, 0));
    std::printf("RULE 16 %lld\n", mbs(policy_rule::wb_shadow_cap(0, false)));
    std::printf("RULE 17 %lld\n", mbs(policy_rule::wb_shadow_cap(8000 * policy_rule::kMB, true)));
    std::printf("RULE 18 %lld\n", mbs(policy_rule::wb_shadow_cap(2048 * policy_rule::kMB, true)));
    std::printf("RULE 19 %lld\n", mbs(policy_rule::wb_shadow_cap(16000 * policy_rule::kMB, false)));
    std::printf("RULE 20 %lld\n", mbs(policy_rule::mirror_budget(0)));
    std::printf("RULE 21 %lld\n", mbs(policy_rule::mirror_budget(6656 * policy_rule::kMB)));
    std::printf("RULE 22 %lld\n", mbs(policy_rule::mirror_budget(6660 * policy_rule::kMB)));
    std::printf("RULE 23 %lld\n", mbs(policy_rule::integrated_texture_budget(3000 * policy_rule::kMB, 0)));
    std::printf("RULE 24 %lld\n", mbs(policy_rule::integrated_texture_budget(512 * policy_rule::kMB, 32768 * policy_rule::kMB)));
    std::printf("RULE 25 %lld\n", mbs(policy_rule::integrated_texture_budget(6144 * policy_rule::kMB, 65536 * policy_rule::kMB)));
    std::printf("RULE 26 %lld\n", mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 16384 * policy_rule::kMB, false)));
    std::printf("RULE 27 %lld\n", mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 16384 * policy_rule::kMB, true)));
    std::printf("RULE 28 %lld\n", mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 24576 * policy_rule::kMB, false)));
    std::printf("RULE 29 %lld\n", mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 24576 * policy_rule::kMB, true)));
    std::printf("RULE 30 %lld\n", mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 26283 * policy_rule::kMB, false)));
    std::printf("RULE 31 %lld\n", mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 26283 * policy_rule::kMB, true)));
    std::printf("RULE 32 %lld\n", mbs(policy_rule::vma_block(8192 * policy_rule::kMB)));
    std::printf("RULE 33 %lld\n", mbs(policy_rule::vma_block(8192 * policy_rule::kMB + 1)));
    std::printf("RULE 34 %lld\n", mbs(policy_rule::target_block(8192 * policy_rule::kMB)));
    std::printf("RULE 35 %lld\n", mbs(policy_rule::target_block(8192 * policy_rule::kMB + 1)));
    std::printf("RULE 36 %lld\n", (long long)policy_rule::workers(0));
    std::printf("RULE 37 %lld\n", (long long)policy_rule::workers(8));
    std::printf("RULE 38 %lld\n", (long long)policy_rule::workers(9));
    std::printf("RULE 39 %lld\n", (long long)policy_rule::workers(15));
    std::printf("RULE 40 %lld\n", (long long)policy_rule::workers(16));
    std::printf("RULE 41 %lld\n", (long long)policy_rule::capture_helpers(11));
    std::printf("RULE 42 %lld\n", (long long)policy_rule::capture_helpers(12));
    std::printf("RULE 43 %lld\n", (long long)policy_rule::texture_threads(0));
    std::printf("RULE 44 %lld\n", (long long)policy_rule::texture_threads(64));
    std::printf("RULE 45 %lld\n", (long long)policy_rule::texture_gather_threads(64));
    std::printf("RULE 46 %lld\n", (long long)policy_rule::program_workers_in_play(0, 1));
    std::printf("RULE 47 %lld\n", (long long)policy_rule::program_workers_in_play(24, 24));
    std::printf("RULE 48 %lld\n", (long long)policy_rule::program_workers_in_play(4, 4));
    std::printf("RULE 49 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x2204, 0, false));
    std::printf("RULE 50 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_MESA_NVK, 0x2204, 0, false));
    std::printf("RULE 51 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x7D55, 101u << 14 | 9175u, true));
    std::printf("RULE 52 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x7D55, 101u << 14 | 9174u, true));
    std::printf("RULE 53 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20B, 101u << 14 | 9153u, true));
    std::printf("RULE 54 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080, 101u << 14 | 9150u, true));
    std::printf("RULE 55 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080, 101u << 14 | 9149u, true));
    std::printf("RULE 56 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0, 101u << 14 | 8991u, true));
    std::printf("RULE 57 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0, 101u << 14 | 8990u, true));
    std::printf("RULE 58 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x56A1, 101u << 14 | 9175u, true));
    std::printf("RULE 59 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x7D55, 0xFFFFFFFFu, false));
    std::printf("RULE 60 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x8001a0u, true));
    std::printf("RULE 61 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x8001a0u, false));
    std::printf("RULE 62 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x80019fu, true));
    std::printf("RULE 63 %lld\n", (long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x7550, 0xFFFFFFFFu, true));
    std::printf("RULE 64 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_id = 0x1114; f.driver_version = 0x8001a0; f.float32_atomic_add = true; f.windows = false; return device_policy(f).native_float_add; }());
    std::printf("RULE 65 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_id = 0x1114; f.driver_version = 0x8001a0; f.float32_atomic_add = true; f.windows = true; return device_policy(f).native_float_add; }());
    std::printf("RULE 66 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;  return device_policy(f).cached_page_table; }());
    std::printf("RULE 67 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.rebar = true; return device_policy(f).cached_page_table; }());
    std::printf("RULE 68 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.device_name = "AMD Radeon RX 6600M (RADV NAVI23)"; return device_policy(f).cached_page_table; }());
    std::printf("RULE 69 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; ++f.driver_version; return device_policy(f).cached_page_table; }());
    std::printf("RULE 70 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.device_id = 0x73bf; return device_policy(f).cached_page_table; }());
    std::printf("RULE 71 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; return device_policy(f).cached_page_table; }());
    std::printf("RULE 72 %lld\n", (long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = "AMD Radeon RX 6600 XT (RADV NAVI23)"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; return device_policy(f).cached_page_table; }());
    std::printf("RULE 73 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20Cu));
    std::printf("RULE 74 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20Bu));
    std::printf("RULE 75 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0u));
    std::printf("RULE 76 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x56A1u));
    std::printf("RULE 77 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x9A78u));
    std::printf("RULE 78 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080u));
    std::printf("RULE 79 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x9A49u));
    std::printf("RULE 80 %lld\n", (long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x2204u));
    std::printf("RULE 81 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67B0; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.amd_win() && !f.radv_gcn() && f.arch() == GpuArch::AmdGcn; }());
    std::printf("RULE 82 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x6FDF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline && p.bc_array_no_cube; }());
    std::printf("RULE 83 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline && p.bc_array_no_cube; }());
    std::printf("RULE 84 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }());
    std::printf("RULE 85 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }());
    std::printf("RULE 86 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.windows = false; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }());
    std::printf("RULE 87 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).mirror_small; }());
    std::printf("RULE 88 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x687F; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).mirror_small; }());
    std::printf("RULE 89 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).mirror_small; }());
    std::printf("RULE 90 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; return (int)device_policy(f).mirror_small; }());
    std::printf("RULE 91 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.windows = false; return (int)device_policy(f).mirror_small; }());
    std::printf("RULE 92 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).sparse_keep; }());
    std::printf("RULE 93 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.amd_win() && f.rdna2() && !f.rdna3() && !f.rdna4(); }());
    std::printf("RULE 94 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; return f.amd_win(); }());
    std::printf("RULE 95 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x731F; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.rdna1(); }());
    std::printf("RULE 96 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1114; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.rdna3(); }());
    std::printf("RULE 97 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x130F; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.storage_io16 = false; return f.radv_gcn() && f.arch() == GpuArch::AmdGcn; }());
    std::printf("RULE 98 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = "AMD Custom GPU 0932 (RADV VANGOGH)"; return device_policy(f).gpu_clock_adapt; }());
    std::printf("RULE 99 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = "AMD Custom GPU 0405 (RADV VANGOGH)"; return device_policy(f).gpu_clock_adapt; }());
    std::printf("RULE 100 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_name = "AMD Custom GPU 0932"; f.windows = true; return device_policy(f).gpu_clock_adapt; }());
    std::printf("RULE 101 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_name = "AMD Custom GPU 0405"; f.windows = true; return device_policy(f).gpu_clock_adapt; }());
    std::printf("RULE 102 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = "AMD Radeon 780M (RADV PHOENIX)"; f.steam_deck_env = true; return device_policy(f).gpu_clock_adapt; }());
    std::printf("RULE 103 %lld\n", (long long)policy_rule::framegen_at_start(3, nullptr, false));
    std::printf("RULE 104 %lld\n", (long long)policy_rule::framegen_at_start(3, "0", false));
    std::printf("RULE 105 %lld\n", (long long)policy_rule::framegen_at_start(1, "0", false));
    std::printf("RULE 106 %lld\n", (long long)policy_rule::framegen_at_start(3, "1", false));
    std::printf("RULE 107 %lld\n", (long long)policy_rule::framegen_at_start(0, "1", false));
    std::printf("RULE 108 %lld\n", (long long)policy_rule::framegen_at_start(3, nullptr, true));
    std::printf("RULE 109 %lld\n", (long long)policy_rule::framegen_at_start(1, nullptr, true));
    std::printf("RULE 110 %lld\n", (long long)policy_rule::framegen_at_start(3, "1", true));
    std::printf("RULE 111 %lld\n", follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 112 %lld\n", follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", false));
    std::printf("RULE 113 %lld\n", follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "0", false));
    std::printf("RULE 114 %lld\n", follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false));
    std::printf("RULE 115 %lld\n", follows(true, false, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 116 %lld\n", follows(true, true, VK_DRIVER_ID_AMD_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 117 %lld\n", follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, true));
    std::printf("RULE 118 %lld\n", follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", true));
    std::printf("RULE 119 %lld\n", follows(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 120 %lld\n", follows(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", false));
    std::printf("RULE 121 %lld\n", low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 122 %lld\n", low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "1", false));
    std::printf("RULE 123 %lld\n", low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false));
    std::printf("RULE 124 %lld\n", low_unused(true, false, VK_DRIVER_ID_AMD_PROPRIETARY, true, "0", true));
    std::printf("RULE 125 %lld\n", low_unused(true, false, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 126 %lld\n", low_unused(true, true, VK_DRIVER_ID_AMD_PROPRIETARY, false, nullptr, false));
    std::printf("RULE 127 %lld\n", low_unused(true, true, VK_DRIVER_ID_MESA_NVK, false, nullptr, false));
    std::printf("RULE 128 %lld\n", low_unused(true, false, VK_DRIVER_ID_AMD_PROPRIETARY, false, "0", false));
    std::printf("RULE 129 %lld\n", low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, "0", false));
    std::printf("RULE 130 %lld\n", low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, true));
    std::printf("RULE 131 %lld\n", low_unused(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false));
    std::printf("RULE 132 %lld\n", low_unused(false, false, VK_DRIVER_ID_AMD_PROPRIETARY, false, "0", true));
    std::printf("RULE 133 %lld\n", queue_step(128, true, 128, true));
    std::printf("RULE 134 %lld\n", queue_step(0, true, 128, true));
    std::printf("RULE 135 %lld\n", queue_step(0, true, 128, false));
    std::printf("RULE 136 %lld\n", queue_step(128, true, 128, false));
    std::printf("RULE 137 %lld\n", queue_step(256, false, 128, true));
    std::printf("RULE 138 %lld\n", queue_step(0, false, 128, true));
    std::printf("RULE 139 %lld\n", queue_step(0, false, 0, true));
    std::printf("RULE 140 %lld\n", queue_step(1024, false, 128, true));
    // (nothing keys on the PCI id, gpu_clock.h deck_variant: the OLED's 0x1435 under a name not a Deck's is no Deck)
    std::printf("RULE 141 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1435; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = "AMD Unknown (RADV VANGOGH)"; return device_policy(f).gpu_clock_adapt || f.handheld(); }());
    std::printf("RULE 142 %lld\n", (long long)policy_rule::mirror_sparse(0));
    std::printf("RULE 143 %lld\n", (long long)policy_rule::mirror_sparse(8192 * policy_rule::kMB));
    std::printf("RULE 144 %lld\n", (long long)policy_rule::mirror_sparse(14336 * policy_rule::kMB - 1));
    std::printf("RULE 145 %lld\n", (long long)policy_rule::mirror_sparse(14336 * policy_rule::kMB));
    std::printf("RULE 146 %lld\n", (long long)policy_rule::mirror_sparse(16303 * policy_rule::kMB));
    std::printf("RULE 147 %lld\n", (long long)policy_rule::mirror_sparse(24576 * policy_rule::kMB));
    std::printf("RULE 148 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1435; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = "AMD Custom GPU 0932 (RADV VANGOGH)"; return f.handheld() * 2 + device_policy(f).kinds_ahead; }());
    std::printf("RULE 149 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.steam_deck_env = true; return f.handheld() * 2 + device_policy(f).kinds_ahead; }());
    std::printf("RULE 150 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.steam_deck_env = true; return f.handheld() * 2 + device_policy(f).kinds_ahead; }());
    std::printf("RULE 151 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x8086; f.device_id = 0x56A0; f.driver_id = VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS; f.driver_version = 101u << 14 | 9175u; f.float32_atomic_add = true; f.windows = true; return device_policy(f).native_float_add; }());
    std::printf("RULE 152 %lld\n", (long long)[] { DeviceFacts f{}; f.vendor_id = 0x8086; f.device_id = 0x56A0; f.driver_id = VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS; f.driver_version = 101u << 14 | 9175u; f.float32_atomic_add = false; f.windows = true; return device_policy(f).native_float_add; }());
    {   // (the number switch's parser alone)
        double v = 7;
        std::string got;
        const auto say = [&](bool ok) { got += ok ? '1' : '0'; };
        say(policy_rule::parse_decimal("0.5", 10, v));
        say(v == 0.5);
        say(policy_rule::parse_decimal("10", 10, v));
        say(policy_rule::parse_decimal("10.5", 10, v));
        say(policy_rule::parse_decimal(".5", 10, v));
        say(policy_rule::parse_decimal("1.2.3", 10, v));
        say(policy_rule::parse_decimal("-1", 10, v));
        std::printf("PARSE %s\n", got.c_str());
    }
    return 0;
}
static const std::vector<std::string> kBools = {"fetch_bounds", "nan_bits", "rt_fetch_default_off", "mesh_fallback_strict_fmul", "bc_copy_per_layer", "a2c_in_pipeline", "sparse_keep", "mirror_small", "bc_array_no_cube", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_retry_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "task_mesh_fallback", "intel_compile_gate", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "astc_on_cpu", "inline_deku_web_loads", "networks_left_out", "dma_buf_imports", "nv_checkpoints", "maxwell_bc4_pass_split", "allowance_at_count_rule", "mirrors", "ub_snapshot", "split_ub_flush", "native_float_add", "warp64", "mesh_shared_warp", "batch_submits", "mma_unroll_try", "mma_stage_b_try", "cached_page_table", "global_table_loop", "occ_copy", "intel_side_by_side_auto", "fsr4_tune", "fsr4_arrays_to_buffer", "fsr4_postpass_wave64", "fsr4_compact_builds", "gpu_clock_adapt", "readback_late_newest", "acquire_ahead", "present_gate", "vsync_auto_fifo", "kinds_ahead", "pcache_small_pc", "bc_small_runs", "small_vram_textures", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "linux_hold_caps_budget", "dlss_cnn", "auto_render_third", "rtx", "rdna4", "threaded_auto_render", "threaded_auto_recorder", "drop_modules_small_ram", "native_zstd_keep_core",
    // (the port's MoltenVK fixes: off on every PC here)
    "set_for_tables", "set_for_lengths", "index8_size", "index8_raw", "worker_caches", "pcache_no_load", "compiler_service",
    "gp_split_loads", "demote_guard", "texel_codecs_auto", "null_emulation", "mesh_nocull_list", "game_row_fsr3", "typeless_int_view", "mesh_batch", "mesh_census", "drawid_indirect", "fan_indirect", "update_via_stream", "driver_census"};
static const std::vector<std::string> kNums = {"equal_depth_bias", "mesh_mode", "fallback_phi_limit", "retired_mode", "idle_import_high_pct", "import_chunk_mb", "texture_budget", "mirror_budget", "target_pool_mb", "compact_min_free", "wb_shadow_cap", "cap_spare_max", "staging_keep", "image_blocks_at_start", "vma_block", "target_block", "count_line_pct", "auto_tier", "workers", "capture_helpers", "texture_threads", "texture_gather_threads", "program_workers_in_play", "replay_queue_priority"};
struct WantPc { const char* name; std::vector<std::string> on; std::vector<long long> num; bool nvidia_windows; };
static const std::vector<WantPc> kPcs = {
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads", {"kinds_ahead", "mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "present_gate", "vsync_auto_fifo", "inline_deku_web_loads", "nv_checkpoints", "allowance_at_count_rule", "mirrors", "split_ub_flush", "native_float_add", "room_in_blocks_rule", "rtx", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 4, 11000, 3072, 768, 128, 3000, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, false},
    {"RTX 4070 Laptop (8 GB), NVIDIA's Windows driver", {"kinds_ahead", "mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "inline_deku_web_loads", "nv_checkpoints", "allowance_at_count_rule", "mirrors", "split_ub_flush", "native_float_add", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "rtx", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 4, 4776, 2047, 616, 115, 925, -1, 256, 12, 32, 16, 97, 3, 6, 4, 8, 6, 4, 0}, true},
    {"GTX 1650 (4 GB), NVK", {"kinds_ahead", "acquire_ahead", "inline_deku_web_loads", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "small_vram_textures", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder", "drop_modules_small_ram"}, {0, 0, 0, 1, 85, 4, 2200, 1365, 325, 64, 487, 32, 128, 10, 32, 16, 97, 1, 2, 2, 4, 4, 2, 0}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler)", {"kinds_ahead", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "nan_bits", "rt_fetch_default_off", "mesh_fallback_strict_fmul", "bc_copy_per_layer", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_retry_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "task_mesh_fallback", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "fsr4_tune", "fsr4_arrays_to_buffer", "fsr4_compact_builds", "room_in_blocks_rule", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 7158, 2048, 768, 128, 1437, -1, 256, 24, 64, 32, 97, 4, 4, 4, 6, 6, 3, 0}, false},
    {"RX 9070 XT, AMD's Windows driver (LLPC)", {"kinds_ahead", "mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "bc_copy_per_layer", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "mma_unroll_try", "fsr4_tune", "fsr4_postpass_wave64", "fsr4_compact_builds", "room_in_blocks_rule", "rdna4", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 11000, 3072, 768, 128, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, false},
    {"Radeon AI PRO R9700, AMD's Windows driver (LLPC)", {"kinds_ahead", "mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "bc_copy_per_layer", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "mma_unroll_try", "fsr4_tune", "fsr4_postpass_wave64", "fsr4_compact_builds", "room_in_blocks_rule", "rdna4", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 11000, 3072, 768, 128, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, false},
    {"Radeon AI PRO R9700, AMD's proprietary driver on Linux (AMDGPU-PRO)", {"kinds_ahead", "mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "fault_gate_serial", "compute_gate_amd", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "mma_unroll_try", "fsr4_tune", "room_in_blocks_rule", "rdna4", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 4, 11000, 3072, 768, 128, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, false},
    {"RX 6800 XT, RADV", {"kinds_ahead", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "batch_submits", "mma_unroll_try", "mma_stage_b_try", "fsr4_tune", "room_in_blocks_rule", "threaded_auto_render", "threaded_auto_recorder"}, {0, 2, 0, 1, 85, 4, 11000, 3072, 768, 128, 2000, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, false},
    {"RX 9070 XT, RADV", {"kinds_ahead", "acquire_ahead", "bc_small_runs", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "mma_unroll_try", "mma_stage_b_try", "fsr4_tune", "room_in_blocks_rule", "rdna4", "threaded_auto_render", "threaded_auto_recorder"}, {0, 2, 0, 1, 85, 4, 11000, 3072, 768, 128, 1912, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, false},
    {"RX 580 (8 GB), RADV on GCN", {"kinds_ahead", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "mma_unroll_try", "fsr4_tune", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder", "drop_modules_small_ram"}, {0, 2, 50000, 1, 85, 4, 4778, 2048, 666, 125, 1000, -1, 256, 12, 32, 16, 97, 1, 2, 2, 4, 4, 2, 0}, false},
    {"RX Vega 64 (8 GB), RADV on GFX9", {"kinds_ahead", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "batch_submits", "mma_unroll_try", "fsr4_tune", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder", "drop_modules_small_ram"}, {0, 2, 0, 1, 85, 4, 4769, 2044, 658, 123, 987, -1, 256, 12, 32, 16, 97, 1, 2, 2, 4, 4, 2, 0}, false},
    {"Steam Deck (LCD), RADV", {"bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "dma_buf_imports", "allowance_at_count_rule", "split_ub_flush", "warp64", "batch_submits", "mma_unroll_try", "mma_stage_b_try", "fsr4_tune", "gpu_clock_adapt", "readback_late_newest", "small_vram_textures", "astc_bc_all", "squeeze_damped", "linux_hold_caps_budget", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder", "drop_modules_small_ram"}, {0, 2, 0, 1, 85, 16, 2560, 1792, 566, 106, 512, -1, 256, 0, 32, 16, 90, 1, 2, 2, 4, 4, 2, 0}, false},
    {"RX 6800, AMDVLK", {"kinds_ahead", "mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "mesh_no_optimizer", "dma_buf_imports", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "fsr4_tune", "room_in_blocks_rule", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 4, 11000, 3072, 768, 128, 2000, -1, 256, 24, 64, 32, 97, 5, 4, 4, 6, 6, 3, 0}, false},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver", {"mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "intel_compile_gate", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "allowance_at_count_rule", "ub_snapshot", "small_vram_textures", "astc_bc_all", "squeeze_damped", "dlss_cnn", "auto_render_third", "threaded_auto_recorder", "native_zstd_keep_core"}, {64, 0, 0, 2, 0, 16, 2560, 2025, 616, 115, 512, -1, 256, 0, 32, 16, 90, 1, 2, 2, 2, 2, 2, 0}, false},
    {"Arc 140V (Core Ultra 7 258V, Lunar Lake), Intel's Windows driver 101.8991", {"mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "intel_compile_gate", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "allowance_at_count_rule", "ub_snapshot", "native_float_add", "astc_bc_all", "threaded_auto_render", "threaded_auto_recorder", "native_zstd_keep_core"}, {0, 0, 0, 2, 0, 16, 4096, 3072, 768, 128, 512, -1, 256, 0, 64, 32, 90, 1, 2, 2, 4, 4, 2, 0}, false},
    {"Arc B580, Intel's Windows driver 101.9154", {"kinds_ahead", "mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "allowance_at_count_rule", "mirrors", "ub_snapshot", "split_ub_flush", "native_float_add", "occ_copy", "intel_side_by_side_auto", "room_in_blocks_rule", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 7126, 2048, 768, 128, 1450, -1, 256, 24, 64, 32, 97, 4, 6, 4, 8, 6, 4, 0}, false},
    {"Arc B570, Intel's Windows driver 101.9175", {"kinds_ahead", "mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "allowance_at_count_rule", "mirrors", "ub_snapshot", "split_ub_flush", "native_float_add", "occ_copy", "intel_side_by_side_auto", "room_in_blocks_rule", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 5876, 2048, 768, 128, 1163, -1, 256, 24, 64, 32, 97, 3, 4, 4, 6, 6, 3, 0}, false},
    {"Arc A750, Intel's Windows driver 101.9175", {"kinds_ahead", "mesh_fallback_strict_fmul", "acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "intel_compile_gate", "compute_builds_serial", "pcache_fetch_lock", "split_before_draw", "allowance_at_count_rule", "mirrors", "ub_snapshot", "split_ub_flush", "native_float_add", "occ_copy", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder"}, {64, 0, 0, 2, 0, 4, 4741, 2032, 641, 120, 962, -1, 256, 12, 32, 16, 97, 3, 4, 4, 6, 6, 3, 0}, false},
    {"Iris Xe, ANV", {"acquire_ahead", "fetch_bounds", "networks_left_out", "gather_offset", "position_invariant", "split_before_draw", "dma_buf_imports", "allowance_at_count_rule", "ub_snapshot", "mesh_shared_warp", "global_table_loop", "small_vram_textures", "astc_bc_all", "linux_hold_caps_budget", "threaded_auto_render", "threaded_auto_recorder", "drop_modules_small_ram", "native_zstd_keep_core"}, {0, 0, 20000, 1, 85, 16, 2560, 2048, 768, 128, 512, -1, 256, 0, 64, 32, 90, 1, 2, 2, 4, 4, 2, 0}, false},
    {"llvmpipe", {"kinds_ahead", "acquire_ahead", "fetch_bounds", "networks_left_out", "position_invariant", "dma_buf_imports", "allowance_at_count_rule", "split_ub_flush", "room_in_blocks_rule", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 16, 11000, 3072, 768, 128, 3200, -1, 256, 24, 64, 32, 97, 1, 6, 4, 8, 6, 4, 0}, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver", {"kinds_ahead", "mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "inline_deku_web_loads", "nv_checkpoints", "allowance_at_count_rule", "mirrors", "split_ub_flush", "native_float_add", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "rtx", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 4, 3584, 1700, 475, 89, 712, 32, 128, 12, 32, 16, 97, 2, 6, 4, 8, 6, 4, 0}, true},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver", {"kinds_ahead", "mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "inline_deku_web_loads", "nv_checkpoints", "allowance_at_count_rule", "mirrors", "split_ub_flush", "native_float_add", "room_in_blocks_rule", "rtx", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 1, 85, 4, 11000, 3072, 768, 128, 2937, -1, 256, 24, 64, 32, 97, 5, 6, 4, 8, 6, 4, 0}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN)", {"kinds_ahead", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "nan_bits", "rt_fetch_default_off", "mesh_fallback_strict_fmul", "bc_copy_per_layer", "a2c_in_pipeline", "mirror_small", "bc_array_no_cube", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "mesh_shared_warp", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "fsr4_tune", "fsr4_arrays_to_buffer", "fsr4_compact_builds", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 4769, 2044, 614, 115, 922, -1, 256, 12, 32, 16, 97, 1, 4, 4, 6, 6, 3, 0}, false},
    {"RX 5700 (8 GB), AMD's Windows driver (RDNA 1 compiler)", {"kinds_ahead", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "nan_bits", "rt_fetch_default_off", "mesh_fallback_strict_fmul", "bc_copy_per_layer", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "allowance_at_count_rule", "mirrors", "split_ub_flush", "warp64", "fsr4_tune", "fsr4_arrays_to_buffer", "fsr4_compact_builds", "astc_bc_all", "room_in_blocks_rule", "squeeze_damped", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 4, 4769, 2044, 614, 115, 922, -1, 256, 12, 32, 16, 97, 1, 4, 4, 6, 6, 3, 0}, false},
    {"Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads", {"bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "nan_bits", "rt_fetch_default_off", "mesh_fallback_strict_fmul", "bc_copy_per_layer", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "allowance_at_count_rule", "split_ub_flush", "warp64", "fsr4_tune", "fsr4_arrays_to_buffer", "fsr4_compact_builds", "astc_bc_all", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 16, 4096, 3072, 768, 128, 512, -1, 256, 0, 64, 32, 90, 1, 6, 4, 8, 6, 4, 0}, false},
    {"Radeon 860M (0x1002:0x1114), AMD's Windows driver 26.10.1 (LLPC)", {"mesh_fallback_strict_fmul", "bc_small_runs", "acquire_ahead", "fetch_bounds", "networks_left_out", "bc_copy_per_layer", "gather_offset", "frag_shuffle_fallback", "position_invariant", "mesh_no_optimizer", "amd_cloth_no_optimizer", "fault_gate_serial", "compute_gate_amd", "allowance_at_count_rule", "split_ub_flush", "native_float_add", "warp64", "fsr4_tune", "fsr4_postpass_wave64", "fsr4_compact_builds", "astc_bc_all", "dlss_cnn", "threaded_auto_render", "threaded_auto_recorder"}, {0, 0, 0, 2, 0, 16, 4096, 1700, 768, 128, 512, -1, 256, 0, 32, 16, 90, 1, 6, 4, 8, 6, 4, 0}, false},
};
struct WantEnv { const char* what; int pc; std::vector<std::pair<std::string, std::string>> fields; long long mask; std::vector<std::string> ignored; std::vector<std::vector<std::string>> named; bool logged; };
static const std::vector<WantEnv> kEnv = {
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with nothing set", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'batch_submits': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 2ll, {}, {{"batch_submits=On"}}, true},
    {"RX 6800 XT, RADV with {'batch_submits': 1}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 2ll, {}, {{"batch_submits=Off"}}, true},
    {"RX 6800 XT, RADV with {'batch_submits': 0}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RX 6800 XT, RADV with {'batch_submits': 3}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'compute_builds_serial': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 4ll, {}, {{"compute_builds_serial=On"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'compute_builds_serial': 1}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 4ll, {}, {{"compute_builds_serial=Off"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'compute_builds_serial': 0}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'mesh_strict_fmul': 1}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 65536ll, {}, {{"mesh_strict_fmul=Off"}}, true},
    {"RX 6800 XT, RADV with {'mesh_strict_fmul': 2}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 65536ll, {}, {{"mesh_strict_fmul=On"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'bc_copy_per_layer': 1}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 131072ll, {}, {{"bc_copy_per_layer=Off"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'bc_copy_per_layer': 0}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'bc_copy_per_layer': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 131072ll, {}, {{"bc_copy_per_layer=On"}}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN) with {'a2c_in_pipeline': 1}", 22, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "1"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "4769"}}, 262144ll, {}, {{"a2c_in_pipeline=Off"}}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN) with {'a2c_in_pipeline': 0}", 22, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "1"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "1"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "4769"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'a2c_in_pipeline': 2}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "1"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 262144ll, {}, {{"a2c_in_pipeline=On"}}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN) with {'sparse_keep': 1}", 22, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "1"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "1"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "4769"}}, 536870912ll, {}, {{"sparse_keep=Off"}}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN) with {'sparse_keep': 0}", 22, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "1"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "1"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "4769"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'sparse_keep': 2}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "1"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 536870912ll, {}, {{"sparse_keep=On"}}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN) with {'mirror_small': 1}", 22, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "1"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "4769"}}, 1073741824ll, {}, {{"mirror_small=Off"}}, true},
    {"RX 580 2048SP (8 GB), AMD's Windows driver (GCN) with {'mirror_small': 0}", 22, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "1"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "1"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "4769"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'mirror_small': 2}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "1"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 1073741824ll, {}, {{"mirror_small=On"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'pcache_fetch_lock': 2, 'split_before_draw': 2, 'ub_snapshot': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 56ll, {}, {{"pcache_fetch_lock=On", "split_before_draw=On", "ub_snapshot=On"}, {"pcache_fetch_lock=On", "split_before_draw=On", "ub_snapshot=On"}, {"pcache_fetch_lock=On", "split_before_draw=On", "ub_snapshot=On"}}, true},
    {"Arc B580, Intel's Windows driver 101.9154 with {'pcache_fetch_lock': 1, 'split_before_draw': 1, 'ub_snapshot': 1, 'occlusion_copy': 1}", 15, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7126"}}, 184ll, {}, {{"pcache_fetch_lock=Off", "split_before_draw=Off", "ub_snapshot=Off", "occlusion_copy=Off"}, {"pcache_fetch_lock=Off", "split_before_draw=Off", "ub_snapshot=Off", "occlusion_copy=Off"}, {"pcache_fetch_lock=Off", "split_before_draw=Off", "ub_snapshot=Off", "occlusion_copy=Off"}, {"pcache_fetch_lock=Off", "split_before_draw=Off", "ub_snapshot=Off", "occlusion_copy=Off"}}, true},
    {"Arc B580, Intel's Windows driver 101.9154 with {'pcache_fetch_lock': 0, 'split_before_draw': 0, 'ub_snapshot': 0, 'occlusion_copy': 0}", 15, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "1"}, {"occ_copy", "1"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7126"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'occlusion_copy': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "1"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 128ll, {}, {{"occlusion_copy=On"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'buffer_mirrors': 1}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "16"}, {"texture_budget", "11000"}}, 256ll, {}, {{"buffer_mirrors=Off"}}, true},
    {"Arc B580, Intel's Windows driver 101.9154 with {'buffer_mirrors': 1}", 15, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "1"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "7126"}}, 256ll, {}, {{"buffer_mirrors=Off"}}, true},
    {"Arc B580, Intel's Windows driver 101.9154 with {'buffer_mirrors': 1, 'split_ub_flush': 2}", 15, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "1"}, {"occ_copy", "1"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "7126"}}, 320ll, {}, {{"buffer_mirrors=Off", "split_ub_flush=On"}, {"buffer_mirrors=Off", "split_ub_flush=On"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'buffer_mirrors': 2}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "2560"}}, 256ll, {}, {{"buffer_mirrors=On"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'split_ub_flush': 2}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 64ll, {}, {{"split_ub_flush=On"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'split_ub_flush': 1}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 64ll, {}, {{"split_ub_flush=Off"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'split_ub_flush': 0}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'fsr4_tune': 1}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 512ll, {}, {{"fsr4_tune=Off"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'fsr4_tune': 2}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'fsr4_tune': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'position_invariant': 1}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 1024ll, {}, {{"position_invariant=Off"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'position_invariant': 2}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'position_invariant': 0}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'background_workers': 1}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "1"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 16384ll, {}, {{"background_workers=1"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'background_workers': 16}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "16"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 16384ll, {}, {{"background_workers=16"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'background_workers': 17}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "16"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 16384ll, {}, {{"background_workers=16"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'background_workers': 0}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'background_workers': -3}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'capture_spare_mb': 65}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "64"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 4096ll, {}, {{"capture_spare_mb=65"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'capture_spare_mb': 1}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 4096ll, {}, {{"capture_spare_mb=1"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'capture_spare_mb': 0}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 0ll, {}, {}, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'staging_keep_mb': 257}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 8192ll, {}, {{"staging_keep_mb=257"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'staging_keep_mb': 1}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "0"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 8192ll, {}, {{"staging_keep_mb=1"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'staging_keep_mb': 0}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 0ll, {}, {}, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'acquire_ahead': 1}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "0"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 32768ll, {}, {{"acquire_ahead=Off"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'acquire_ahead': 2}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 32768ll, {}, {{"acquire_ahead=On"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'acquire_ahead': 0}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'acquire_ahead': 1}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "0"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 32768ll, {}, {{"acquire_ahead=Off"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'acquire_ahead': 2}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 32768ll, {}, {{"acquire_ahead=On"}}, true},
    {"RX 6800 XT, RADV with {'acquire_ahead': 1}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "0"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 32768ll, {}, {{"acquire_ahead=Off"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'acquire_ahead': 1}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "0"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 32768ll, {}, {{"acquire_ahead=Off"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_PRESENT_GATE': '0'}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 2147483648ll, {}, {{"RX_VK_PRESENT_GATE=0"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_PRESENT_GATE': ''}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RX 6800 XT, RADV with {'RX_VK_PRESENT_GATE': '1'}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 2147483648ll, {}, {{"RX_VK_PRESENT_GATE=1"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'RX_VK_PRESENT_GATE': 'on'}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 2147483648ll, {}, {{"RX_VK_PRESENT_GATE=on"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_VSYNC_AUTO_FIFO': '0'}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 4294967296ll, {}, {{"RX_VK_VSYNC_AUTO_FIFO=0"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_VSYNC_AUTO_FIFO': ''}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RX 6800 XT, RADV with {'RX_VK_VSYNC_AUTO_FIFO': '1'}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 4294967296ll, {}, {{"RX_VK_VSYNC_AUTO_FIFO=1"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'RX_VK_VSYNC_AUTO_FIFO': 'on'}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 4294967296ll, {}, {{"RX_VK_VSYNC_AUTO_FIFO=on"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'fetch_bounds': 2, 'nan_bits': 2, 'gather_offset': 2}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 7340032ll, {}, {{"fetch_bounds=On", "nan_bits=On", "gather_offset=On"}, {"fetch_bounds=On", "nan_bits=On", "gather_offset=On"}, {"fetch_bounds=On", "nan_bits=On", "gather_offset=On"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'fetch_bounds': 1, 'gather_offset': 1}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "1"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 5242880ll, {}, {{"fetch_bounds=Off", "gather_offset=Off"}, {"fetch_bounds=Off", "gather_offset=Off"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'fetch_bounds': 0, 'nan_bits': 0, 'gather_offset': 0}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 0ll, {}, {}, false},
    {"Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads with {'RX_VK_ASTC_CPU': '1'}", 24, {{"astc_on_cpu", "1"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "7162"}}, 1ll, {}, {{"RX_VK_ASTC_CPU=1"}}, true},
    {"Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads with {'RX_VK_ASTC_CPU': '0'}", 24, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "4096"}}, 1ll, {}, {{"RX_VK_ASTC_CPU=0"}}, true},
    {"Ryzen 9 7900X's graphics (32 GB), AMD's Windows driver, on 8 of 24 threads with {'RX_VK_ASTC_CPU': ''}", 24, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "4096"}}, 0ll, {}, {}, false},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'RX_VK_ASTC_CPU': '1'}", 13, {{"astc_on_cpu", "1"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 1ll, {}, {{"RX_VK_ASTC_CPU=1"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_ASTC_CPU': 'yes'}", 0, {{"astc_on_cpu", "1"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 1ll, {}, {{"RX_VK_ASTC_CPU=yes"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_ASTC_CPU': ' OFF '}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 1ll, {}, {{"RX_VK_ASTC_CPU= OFF "}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'equal_depth_bias': 33}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "32"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 2048ll, {}, {{"equal_depth_bias=33"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'equal_depth_bias': 1}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 2048ll, {}, {{"equal_depth_bias=1"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'equal_depth_bias': 10000}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "9999"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 2048ll, {}, {{"equal_depth_bias=10000"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'equal_depth_bias': 20000}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "9999"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 2048ll, {}, {{"equal_depth_bias=10000"}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'equal_depth_bias': 0}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 0ll, {}, {}, false},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'equal_depth_bias': -1}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 0ll, {}, {}, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': '0'}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=0"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': 'off'}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=off"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': 'medium'}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "256"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=medium"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': 'low'}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "128"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=low"}}, true},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': ''}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 0ll, {}, {}, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': 'lowest'}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 0ll, {"RX_VK_QUEUE_PRIORITY=lowest ignored ("}, {}, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with {'RX_VK_QUEUE_PRIORITY': '1'}", 20, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "32"}, {"staging_keep", "128"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "3584"}}, 0ll, {"RX_VK_QUEUE_PRIORITY=1 ignored ("}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_QUEUE_PRIORITY': 'low'}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "128"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=low"}}, true},
    {"RX 6800 XT, RADV with {'RX_VK_QUEUE_PRIORITY': 'high'}", 7, {{"astc_on_cpu", "0"}, {"batch_submits", "1"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "512"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=high"}}, true},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with {'RX_VK_QUEUE_PRIORITY': ' Low '}", 3, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "1"}, {"position_invariant", "1"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "4"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "1"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "128"}, {"fetch_bounds", "1"}, {"nan_bits", "1"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "4"}, {"texture_budget", "7158"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY= Low "}}, true},
    {"UHD Graphics (i3-1115G4, 16 GB, 4 threads), Intel's Windows driver with {'RX_VK_QUEUE_PRIORITY': 'REALTIME'}", 13, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "1"}, {"pcache_fetch_lock", "1"}, {"split_before_draw", "1"}, {"ub_snapshot", "1"}, {"split_ub_flush", "0"}, {"occ_copy", "0"}, {"mirrors", "0"}, {"fsr4_tune", "0"}, {"position_invariant", "1"}, {"equal_depth_bias", "64"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "2"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "1024"}, {"fetch_bounds", "1"}, {"nan_bits", "0"}, {"gather_offset", "1"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "0"}, {"vsync_auto_fifo", "0"}, {"import_chunk_mb", "16"}, {"texture_budget", "2560"}}, 524288ll, {}, {{"RX_VK_QUEUE_PRIORITY=REALTIME"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_MESH_OPT': '1', 'RX_VK_NATIVE_FADD': '0', 'RX_VK_VRAM_MB': '1'}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "1"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'mesh_strict_fmul': 1}", 0, {{"astc_on_cpu", "0"}, {"batch_submits", "0"}, {"compute_builds_serial", "0"}, {"pcache_fetch_lock", "0"}, {"split_before_draw", "0"}, {"ub_snapshot", "0"}, {"split_ub_flush", "1"}, {"occ_copy", "0"}, {"mirrors", "1"}, {"fsr4_tune", "0"}, {"position_invariant", "0"}, {"equal_depth_bias", "0"}, {"cap_spare_max", "-1"}, {"staging_keep", "256"}, {"workers", "6"}, {"acquire_ahead", "1"}, {"mesh_fallback_strict_fmul", "0"}, {"bc_copy_per_layer", "0"}, {"a2c_in_pipeline", "0"}, {"replay_queue_priority", "0"}, {"fetch_bounds", "0"}, {"nan_bits", "0"}, {"gather_offset", "0"}, {"sparse_keep", "0"}, {"mirror_small", "0"}, {"present_gate", "1"}, {"vsync_auto_fifo", "1"}, {"import_chunk_mb", "4"}, {"texture_budget", "11000"}}, 65536ll, {}, {{"mesh_strict_fmul=Off"}}, true},
    {"Steam Deck (LCD), RADV with the kinds read ahead unset", 11, {{"kinds_ahead", "0"}}, 0ll, {}, {}, false},
    {"Steam Deck (LCD), RADV with {'RX_VK_KINDS_AHEAD': ''}", 11, {{"kinds_ahead", "0"}}, 0ll, {}, {}, false},
    {"Steam Deck (LCD), RADV with {'RX_VK_KINDS_AHEAD': '1'}", 11, {{"kinds_ahead", "1"}}, 1ll << 33, {}, {{"RX_VK_KINDS_AHEAD=1"}}, true},
    {"Steam Deck (LCD), RADV with {'RX_VK_KINDS_AHEAD': '0'}", 11, {{"kinds_ahead", "0"}}, 1ll << 33, {}, {{"RX_VK_KINDS_AHEAD=0"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with the kinds read ahead unset", 0, {{"kinds_ahead", "1"}}, 0ll, {}, {}, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_KINDS_AHEAD': '0'}", 0, {{"kinds_ahead", "0"}}, 1ll << 33, {}, {{"RX_VK_KINDS_AHEAD=0"}}, true},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with {'RX_VK_KINDS_AHEAD': 'on'}", 0, {{"kinds_ahead", "1"}}, 1ll << 33, {}, {{"RX_VK_KINDS_AHEAD=on"}}, true},
    {"Radeon 860M (0x1002:0x1114), AMD's Windows driver 26.10.1 (LLPC) with {'RX_VK_KINDS_AHEAD': '1'}", 25, {{"kinds_ahead", "1"}}, 1ll << 33, {}, {{"RX_VK_KINDS_AHEAD=1"}}, true},
};
static const std::vector<int> kFgLevels = {0, 1, 2, 8};
struct WantFgEnv { const char* what; int fg; bool row; long long level; bool marked; };
static const std::vector<WantFgEnv> kFgEnv = {
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Low and nothing set", 2, true, 128, false},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 1 at the start, the Game queue priority row Low and nothing set", 1, true, 0, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with frame generation 3 at the start, the Game queue priority row Low and nothing set", 3, true, 128, false},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Low and {'RX_VK_QUEUE_PRIORITY': '0'}", 2, true, 0, true},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 0 at the start, the Game queue priority row Low and {'RX_VK_QUEUE_PRIORITY': 'low'}", 0, true, 128, true},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 4 at the start, the Game queue priority row Low and {'RX_VK_QUEUE_PRIORITY': 'medium'}", 4, true, 256, true},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Low and {'RX_VK_QUEUE_PRIORITY': 'lowest'}", 2, true, 128, false},
    {"RTX 3090 (24 GB), NVIDIA's Linux driver, 24 threads with frame generation 2 at the start, the Game queue priority row Low and nothing set", 2, true, 0, false},
    {"RX 6700 XT, AMD's Windows driver (RDNA 2 compiler) with frame generation 2 at the start, the Game queue priority row Low and nothing set", 2, true, 0, false},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Off and nothing set", 2, false, 0, false},
    {"RTX 3060 Laptop (6 GB), NVIDIA's Windows driver with frame generation 8 at the start, the Game queue priority row Off and nothing set", 8, false, 0, false},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Off and {'RX_VK_QUEUE_PRIORITY': 'low'}", 2, false, 128, true},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Off and {'RX_VK_QUEUE_PRIORITY': 'off'}", 2, false, 0, true},
    {"RTX 4090 (24 GB), NVIDIA's Windows driver with frame generation 2 at the start, the Game queue priority row Off and {'RX_VK_QUEUE_PRIORITY': 'lowest'}", 2, false, 0, false},
};
static const int kQueueBit = 19;
struct WantRule { const char* expr; long long value; };
static const std::vector<WantRule> kRules = {
    {"([](const auto& f) { const auto p = device_policy(f); if constexpr (requires { p.maxwell_bc4_pass_split; }) return (long long)p.maxwell_bc4_pass_split; else return 0LL; }([] { DeviceFacts f{}; f.vendor_id = 0x10DE; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; return f; }()))", 1},
    {"([](const auto& f) { const auto p = device_policy(f); if constexpr (requires { p.maxwell_bc4_pass_split; }) return (long long)p.maxwell_bc4_pass_split; else return 0LL; }([] { DeviceFacts f{}; f.vendor_id = 0x10DE; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_MESA_NVK; return f; }()))", 0},
    {"(long long)[] { DeviceFacts f{}; f.device_id = 0x13b0; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; f.windows = true; return device_policy(f).maxwell_bc4_pass_split; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.device_id = 0x13b1; f.driver_id = VK_DRIVER_ID_NVIDIA_PROPRIETARY; return device_policy(f).maxwell_bc4_pass_split; }()", 0},
    {"mbs(policy_rule::cap_spare_max(0))", -1},
    {"mbs(policy_rule::cap_spare_max(6656 * policy_rule::kMB))", 32},
    {"mbs(policy_rule::cap_spare_max(6656 * policy_rule::kMB + 1))", -1},
    {"mbs(policy_rule::staging_keep(0))", 256},
    {"mbs(policy_rule::staging_keep(6656 * policy_rule::kMB))", 128},
    {"mbs(policy_rule::staging_keep(6656 * policy_rule::kMB + 1))", 256},
    {"(long long)policy_rule::small_vram_textures(4608 * policy_rule::kMB, false, 0)", 1},
    {"(long long)policy_rule::small_vram_textures(4608 * policy_rule::kMB + 1, false, 0)", 0},
    {"(long long)policy_rule::small_vram_textures(0, false, 0)", 0},
    {"(long long)policy_rule::small_vram_textures(0, true, 16384 * policy_rule::kMB)", 1},
    {"(long long)policy_rule::small_vram_textures(0, true, 16384 * policy_rule::kMB + 1)", 0},
    {"(long long)policy_rule::small_vram_textures(0, true, 0)", 0},
    {"mbs(policy_rule::wb_shadow_cap(0, false))", 512},
    {"mbs(policy_rule::wb_shadow_cap(8000 * policy_rule::kMB, true))", 512},
    {"mbs(policy_rule::wb_shadow_cap(2048 * policy_rule::kMB, true))", 256},
    {"mbs(policy_rule::wb_shadow_cap(16000 * policy_rule::kMB, false))", 2000},
    {"mbs(policy_rule::mirror_budget(0))", 3072},
    {"mbs(policy_rule::mirror_budget(6656 * policy_rule::kMB))", 1700},
    {"mbs(policy_rule::mirror_budget(6660 * policy_rule::kMB))", 1665},
    {"mbs(policy_rule::integrated_texture_budget(3000 * policy_rule::kMB, 0))", 1024},
    {"mbs(policy_rule::integrated_texture_budget(512 * policy_rule::kMB, 32768 * policy_rule::kMB))", 512},
    {"mbs(policy_rule::integrated_texture_budget(6144 * policy_rule::kMB, 65536 * policy_rule::kMB))", 6144},
    {"mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 16384 * policy_rule::kMB, false))", 2560},
    {"mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 16384 * policy_rule::kMB, true))", 2560},
    {"mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 24576 * policy_rule::kMB, false))", 3584},
    {"mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 24576 * policy_rule::kMB, true))", 6144},
    {"mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 26283 * policy_rule::kMB, false))", 4096},
    {"mbs(call_integrated_texture_budget(8192 * policy_rule::kMB, 26283 * policy_rule::kMB, true))", 8192},
    {"mbs(policy_rule::vma_block(8192 * policy_rule::kMB))", 32},
    {"mbs(policy_rule::vma_block(8192 * policy_rule::kMB + 1))", 64},
    {"mbs(policy_rule::target_block(8192 * policy_rule::kMB))", 16},
    {"mbs(policy_rule::target_block(8192 * policy_rule::kMB + 1))", 32},
    {"(long long)policy_rule::workers(0)", 2},
    {"(long long)policy_rule::workers(8)", 2},
    {"(long long)policy_rule::workers(9)", 3},
    {"(long long)policy_rule::workers(15)", 4},
    {"(long long)policy_rule::workers(16)", 6},
    {"(long long)policy_rule::capture_helpers(11)", 2},
    {"(long long)policy_rule::capture_helpers(12)", 4},
    {"(long long)policy_rule::texture_threads(0)", 1},
    {"(long long)policy_rule::texture_threads(64)", 8},
    {"(long long)policy_rule::texture_gather_threads(64)", 6},
    {"(long long)policy_rule::program_workers_in_play(0, 1)", 1},
    {"(long long)policy_rule::program_workers_in_play(24, 24)", 4},
    {"(long long)policy_rule::program_workers_in_play(4, 4)", 2},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x2204, 0, false)", 1},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_MESA_NVK, 0x2204, 0, false)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x7D55, 101u << 14 | 9175u, true)", 1},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x7D55, 101u << 14 | 9174u, true)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20B, 101u << 14 | 9153u, true)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080, 101u << 14 | 9150u, true)", 1},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080, 101u << 14 | 9149u, true)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0, 101u << 14 | 8991u, true)", 1},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0, 101u << 14 | 8990u, true)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x56A1, 101u << 14 | 9175u, true)", 1},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x7D55, 0xFFFFFFFFu, false)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x8001a0u, true)", 1},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x8001a0u, false)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x1114, 0x80019fu, true)", 0},
    {"(long long)policy_rule::native_fadd_listed(VK_DRIVER_ID_AMD_PROPRIETARY, 0x7550, 0xFFFFFFFFu, true)", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_id = 0x1114; f.driver_version = 0x8001a0; f.float32_atomic_add = true; f.windows = false; return device_policy(f).native_float_add; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_id = 0x1114; f.driver_version = 0x8001a0; f.float32_atomic_add = true; f.windows = true; return device_policy(f).native_float_add; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;  return device_policy(f).cached_page_table; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.rebar = true; return device_policy(f).cached_page_table; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.device_name = \"AMD Radeon RX 6600M (RADV NAVI23)\"; return device_policy(f).cached_page_table; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; ++f.driver_version; return device_policy(f).cached_page_table; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.device_id = 0x73bf; return device_policy(f).cached_page_table; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; return device_policy(f).cached_page_table; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_id = 0x73ff; f.device_name = \"AMD Radeon RX 6600 XT (RADV NAVI23)\"; f.driver_version = 0x6803001; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; return device_policy(f).cached_page_table; }()", 0},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20Cu)", 0},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xE20Bu)", 0},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x64A0u)", 0},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x56A1u)", 64},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0x9A78u)", 64},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, 0xB080u)", 64},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, 0x9A49u)", 0},
    {"(long long)policy_rule::equal_depth_bias(VK_DRIVER_ID_NVIDIA_PROPRIETARY, 0x2204u)", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67B0; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.amd_win() && !f.radv_gcn() && f.arch() == GpuArch::AmdGcn; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x6FDF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline && p.bc_array_no_cube; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline && p.bc_array_no_cube; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.windows = false; const DevicePolicy p = device_policy(f); return p.a2c_in_pipeline || p.bc_array_no_cube; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).mirror_small; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x687F; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).mirror_small; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).mirror_small; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; return (int)device_policy(f).mirror_small; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.windows = false; return (int)device_policy(f).mirror_small; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x67DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return (int)device_policy(f).sparse_keep; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.amd_win() && f.rdna2() && !f.rdna3() && !f.rdna4(); }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x73DF; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = false; return f.amd_win(); }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x731F; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.rdna1(); }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1114; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.windows = true; return f.rdna3(); }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x130F; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.storage_io16 = false; return f.radv_gcn() && f.arch() == GpuArch::AmdGcn; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = \"AMD Custom GPU 0932 (RADV VANGOGH)\"; return device_policy(f).gpu_clock_adapt; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = \"AMD Custom GPU 0405 (RADV VANGOGH)\"; return device_policy(f).gpu_clock_adapt; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_name = \"AMD Custom GPU 0932\"; f.windows = true; return device_policy(f).gpu_clock_adapt; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_AMD_PROPRIETARY; f.device_name = \"AMD Custom GPU 0405\"; f.windows = true; return device_policy(f).gpu_clock_adapt; }()", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = \"AMD Radeon 780M (RADV PHOENIX)\"; f.steam_deck_env = true; return device_policy(f).gpu_clock_adapt; }()", 0},
    {"(long long)policy_rule::framegen_at_start(3, nullptr, false)", 3},
    {"(long long)policy_rule::framegen_at_start(3, \"0\", false)", 0},
    {"(long long)policy_rule::framegen_at_start(1, \"0\", false)", 0},
    {"(long long)policy_rule::framegen_at_start(3, \"1\", false)", 3},
    {"(long long)policy_rule::framegen_at_start(0, \"1\", false)", 0},
    {"(long long)policy_rule::framegen_at_start(3, nullptr, true)", 0},
    {"(long long)policy_rule::framegen_at_start(1, nullptr, true)", 0},
    {"(long long)policy_rule::framegen_at_start(3, \"1\", true)", 0},
    {"follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 1},
    {"follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, \"1\", false)", 1},
    {"follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, \"0\", false)", 0},
    {"follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false)", 0},
    {"follows(true, false, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 0},
    {"follows(true, true, VK_DRIVER_ID_AMD_PROPRIETARY, false, nullptr, false)", 0},
    {"follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, true)", 0},
    {"follows(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, \"1\", true)", 0},
    {"follows(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 0},
    {"follows(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, \"1\", false)", 0},
    {"low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 0},
    {"low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, \"1\", false)", 0},
    {"low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false)", 1},
    {"low_unused(true, false, VK_DRIVER_ID_AMD_PROPRIETARY, true, \"0\", true)", 1},
    {"low_unused(true, false, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, false)", 2},
    {"low_unused(true, true, VK_DRIVER_ID_AMD_PROPRIETARY, false, nullptr, false)", 2},
    {"low_unused(true, true, VK_DRIVER_ID_MESA_NVK, false, nullptr, false)", 2},
    {"low_unused(true, false, VK_DRIVER_ID_AMD_PROPRIETARY, false, \"0\", false)", 2},
    {"low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, \"0\", false)", 3},
    {"low_unused(true, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, false, nullptr, true)", 3},
    {"low_unused(false, true, VK_DRIVER_ID_NVIDIA_PROPRIETARY, true, nullptr, false)", 0},
    {"low_unused(false, false, VK_DRIVER_ID_AMD_PROPRIETARY, false, \"0\", true)", 0},
    {"queue_step(128, true, 128, true)", 1027},
    {"queue_step(0, true, 128, true)", 1029},
    {"queue_step(0, true, 128, false)", 1028},
    {"queue_step(128, true, 128, false)", 1024},
    {"queue_step(256, false, 128, true)", 2050},
    {"queue_step(0, false, 128, true)", 0},
    {"queue_step(0, false, 0, true)", 0},
    {"queue_step(1024, false, 128, true)", 8194},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1435; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = \"AMD Unknown (RADV VANGOGH)\"; return device_policy(f).gpu_clock_adapt || f.handheld(); }()", 0},
    {"(long long)policy_rule::mirror_sparse(0)", 1},
    {"(long long)policy_rule::mirror_sparse(8192 * policy_rule::kMB)", 1},
    {"(long long)policy_rule::mirror_sparse(14336 * policy_rule::kMB - 1)", 1},
    {"(long long)policy_rule::mirror_sparse(14336 * policy_rule::kMB)", 0},
    {"(long long)policy_rule::mirror_sparse(16303 * policy_rule::kMB)", 0},
    {"(long long)policy_rule::mirror_sparse(24576 * policy_rule::kMB)", 0},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_id = 0x1435; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.driver_id = VK_DRIVER_ID_MESA_RADV; f.device_name = \"AMD Custom GPU 0932 (RADV VANGOGH)\"; return f.handheld() * 2 + device_policy(f).kinds_ahead; }()", 2},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU; f.steam_deck_env = true; return f.handheld() * 2 + device_policy(f).kinds_ahead; }()", 2},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x1002; f.device_type = VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU; f.steam_deck_env = true; return f.handheld() * 2 + device_policy(f).kinds_ahead; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x8086; f.device_id = 0x56A0; f.driver_id = VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS; f.driver_version = 101u << 14 | 9175u; f.float32_atomic_add = true; f.windows = true; return device_policy(f).native_float_add; }()", 1},
    {"(long long)[] { DeviceFacts f{}; f.vendor_id = 0x8086; f.device_id = 0x56A0; f.driver_id = VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS; f.driver_version = 101u << 14 | 9175u; f.float32_atomic_add = false; f.windows = true; return device_policy(f).native_float_add; }()", 0},
};
static const std::vector<std::pair<int, std::string>> kArch = {{0, "nvidia_ampere"}, {1, "nvidia_ada"}, {2, "nvidia_turing"}, {3, "amd_rdna2"}, {4, "amd_rdna4"}, {9, "amd_gcn"}, {10, "amd_vega"}, {11, "amd_rdna2"}, {23, "amd_rdna1"}, {25, "amd_rdna3"}, {13, "intel_gen12"}, {15, "intel_battlemage"}, {17, "intel_alchemist"}, {19, "unknown"}};
static const int kAmdWin = 3, kAmdLlpc = 25;
#include "source_text.h"
#include <filesystem>
#include <regex>
#include <sstream>
namespace {
struct Out {
    std::map<int, std::map<std::string, std::string>> policies;
    std::map<int, std::vector<std::pair<int, std::string>>> logs;
    std::map<int, long long> rules;
    std::map<int, std::string> hooks;
    std::vector<std::string> none;
    std::map<int, std::pair<std::map<std::string, std::string>, std::string>> envs;
    std::map<std::tuple<int, int, int>, long long> fgs;
    std::map<int, std::pair<long long, long long>> fgenvs;
    long long notes_length = -1;
    std::string parsed;
    std::vector<std::string> unknown;
};
std::map<std::string, std::string> fields_of(const std::string& s) {
    std::map<std::string, std::string> out;
    std::stringstream in(s);
    for (std::string f; in >> f;) {
        const size_t eq = f.find('=');
        if (eq != std::string::npos) out[f.substr(0, eq)] = f.substr(eq + 1);
    }
    return out;
}
Out parse(const std::string& text) {
    Out o;
    std::stringstream lines(text);
    for (std::string line; std::getline(lines, line);) {
        const size_t sp = line.find(' ');
        const std::string word = line.substr(0, sp), rest = sp == std::string::npos ? "" : line.substr(sp + 1);
        std::stringstream r(rest);
        if (word == "ENV") {
            const size_t at = rest.find(" notes=");
            const std::string head = rest.substr(0, at), notes = at == std::string::npos ? "" : rest.substr(at + 7);
            const size_t s2 = head.find(' ');
            o.envs[std::stoi(head.substr(0, s2))] = {fields_of(head.substr(s2 + 1)), notes};
        } else if (word == "FG") {
            int k, fg, row;
            long long level;
            r >> k >> fg >> row >> level;
            o.fgs[{k, fg, row}] = level;
        } else if (word == "FGENV") {
            int i;
            long long level, mask;
            r >> i >> level >> mask;
            o.fgenvs[i] = {level, mask};
        } else if (word == "NOTES") {
            o.notes_length = std::stoll(rest);
        } else if (word == "PARSE") {
            o.parsed = rest;
        } else if (word == "POLICY") {
            const size_t s2 = rest.find(' ');
            o.policies[std::stoi(rest.substr(0, s2))] = fields_of(rest.substr(s2 + 1));
        } else if (word == "LOG") {
            int k, n;
            r >> k >> n;
            std::string t;
            std::getline(r, t);
            o.logs[k].push_back({n, t.empty() ? t : t.substr(1)});
        } else if (word == "RULE") {
            int i;
            long long v;
            r >> i >> v;
            o.rules[i] = v;
        } else if (word == "HOOK") {
            int i;
            std::string ev;
            r >> i >> ev;
            o.hooks[i] = ev;
        } else if (word == "NONE") {
            for (std::string w; r >> w;) o.none.push_back(w);
        } else {
            o.unknown.push_back(line.substr(0, 80));
        }
    }
    return o;
}
const Out& fixture() {
    static const Out out = [] {
        const SelfRun r = run_self("policy");
        REQUIRE(r.status == 0);
        return parse(r.out);
    }();
    return out;
}
std::string joined(const std::vector<std::pair<int, std::string>>& lines, size_t most = 1000) {
    std::string s;
    for (size_t i = 0; i < lines.size() && i < most; i++) s += lines[i].second;
    return s;
}
}  // namespace

TEST_CASE("every PC's DevicePolicy, field by field; the Maxwell draw hook; a PC nothing is known of") {
    const Out& o = fixture();
    for (const auto& u : o.unknown) CHECK_MESSAGE(false, "a line the check does not know: ", u);
    CHECK(o.hooks == std::map<int, std::string>{{0, "EBD"}, {1, "D"}, {2, "D"}, {3, "EBD"}});
    for (size_t k = 0; k < kPcs.size(); k++) {
        const WantPc& pc = kPcs[k];
        CAPTURE(pc.name);
        const auto got = o.policies.find((int)k);
        REQUIRE(got != o.policies.end());
        for (const auto& name : kBools) {
            CAPTURE(name);
            const bool on = std::find(pc.on.begin(), pc.on.end(), name) != pc.on.end();
            const auto f = got->second.find(name);
            CHECK((f == got->second.end() ? std::string("(none)") : f->second) == (on ? "1" : "0"));
        }
        for (size_t i = 0; i < kNums.size(); i++) {
            CAPTURE(kNums[i]);
            const auto f = got->second.find(kNums[i]);
            CHECK((f == got->second.end() ? std::string("(none)") : f->second) == std::to_string(pc.num[i]));
        }
    }
    CHECK(o.none == std::vector<std::string>{"0", "1", "2", "4096", "3072"});
    for (size_t i = 0; i < kRules.size(); i++) {
        CAPTURE(kRules[i].expr);
        const auto f = o.rules.find((int)i);
        REQUIRE(f != o.rules.end());
        CHECK(f->second == kRules[i].value);
    }
    CHECK(o.parsed == "1110000");
}

TEST_CASE("DevicePolicy's fields are the check's, each with its value on every PC") {
    const std::string header = read_repo_file("gpu/vk/device_policy.h");
    const std::string st = src_block(header, "struct DevicePolicy {");
    for (const auto* list : {&kBools, &kNums})
        for (const auto& name : *list) {
            CAPTURE(name);
            CHECK((src_has(st, name + " =") || src_has(st, name + ",") || src_has(st, name + ";")));
        }
    size_t declared = 0;
    std::stringstream lines(st);
    for (std::string line; std::getline(lines, line);) {
        std::string code = line.substr(0, line.find("//"));
        const size_t a = code.find_first_not_of(" \t"), b = code.find_last_not_of(" \t\r");
        code = a == std::string::npos ? "" : code.substr(a, b + 1 - a);
        if (src_has(code, "set_by_switch") || src_has(code, "switch_notes")) continue;   // (which switches set a field)
        if (!code.empty() && code.back() == ';' && src_has(code, "=") && !src_has(code.substr(0, code.find('=')), "("))
            declared += src_count(code, "=");
    }
    CHECK_MESSAGE(declared == kBools.size() + kNums.size(), "add a new field to the check's lists, with its value on every PC");
}

TEST_CASE("the settings and switches over the defaults: what each sets, marks and names, and what it ignores") {
    const Out& o = fixture();
    for (size_t i = 0; i < kEnv.size(); i++) {
        const WantEnv& w = kEnv[i];
        CAPTURE(w.what);
        const auto got = o.envs.find((int)i);
        REQUIRE(got != o.envs.end());
        const auto& fields = got->second.first;
        const std::string& notes = got->second.second;
        CAPTURE(notes);
        for (const auto& [name, want] : w.fields) {
            CAPTURE(name);
            const auto f = fields.find(name);
            CHECK((f == fields.end() ? std::string("(none)") : f->second) == want);
        }
        const auto set = fields.find("set");
        CHECK((set == fields.end() ? std::string("(none)") : set->second) == std::to_string(w.mask));
        for (const auto& ign : w.ignored) CHECK(src_has(notes, ign));
        CHECK(src_count(notes, " ignored (") == (int)w.ignored.size());
        for (const auto& alts : w.named) {   // (a setting or a switch that set a field is named with its value)
            bool any = false;
            for (const auto& a : alts) any |= src_has(notes, a);
            CHECK(any);
        }
        const auto log = o.logs.find(1000 + (int)i);
        if (w.logged) CHECK((log == o.logs.end() ? 0u : log->second.size()) == 6u);
        if (w.mask) {
            REQUIRE(log != o.logs.end());
            CHECK_MESSAGE(src_has(joined(log->second, 5), "*"), "the log block marks no value as set by its switch");
        }
    }
    const auto base = o.logs.find(1000);
    if (base != o.logs.end()) CHECK_MESSAGE(!src_has(joined(base->second, 5), "*"), "a value marked with no switch set");
    CHECK_MESSAGE(o.notes_length == 319, "every switch set with a long value: the notes cut at their room");
}

TEST_CASE("the replay's queue's priority by frame generation at the start and the Game queue priority row") {
    const Out& o = fixture();
    // (low with NVIDIA's driver on Windows at a fixed 2x or more and the row at Low, none elsewhere; the row Off: none)
    for (size_t k = 0; k < kPcs.size(); k++)
        for (int fg : kFgLevels)
            for (int row : {0, 1}) {
                CAPTURE(kPcs[k].name);
                CAPTURE(fg);
                CAPTURE(row);
                const auto f = o.fgs.find({(int)k, fg, row});
                REQUIRE(f != o.fgs.end());
                CHECK(f->second == (row && kPcs[k].nvidia_windows && fg >= 2 ? 128 : 0));
            }
    for (size_t i = 0; i < kFgEnv.size(); i++) {
        const WantFgEnv& w = kFgEnv[i];
        CAPTURE(w.what);
        const auto f = o.fgenvs.find((int)i);
        REQUIRE(f != o.fgenvs.end());
        CHECK(f->second.first == w.level);
        CHECK(bool(f->second.second & (1ll << kQueueBit)) == w.marked);
        const auto log = o.logs.find(2000 + (int)i);
        const std::string text = log == o.logs.end() ? "" : joined(log->second);
        CHECK(src_has(text, "frame generation " + std::to_string(w.fg) + " at the start"));
        CHECK(src_has(text, std::string("the Game queue priority row at ") + (w.row ? "Low" : "Off")));
        const char* name = w.level == 0 ? "none" : w.level == 128 ? "low" : "medium";
        CHECK(src_has(text, std::string("replay_queue_priority=") + name + (w.marked ? "*" : "")));
    }
}

TEST_CASE("the log block: six 'vk: policy: ' lines under 900 characters, the versions and arches said") {
    const Out& o = fixture();
    std::vector<int> ks;
    for (size_t k = 0; k < kPcs.size(); k++) ks.push_back((int)k);
    ks.push_back(-1), ks.push_back(-2);
    for (size_t i = 0; i < kEnv.size(); i++)
        if (o.logs.count(1000 + (int)i)) ks.push_back(1000 + (int)i);
    for (size_t i = 0; i < kFgEnv.size(); i++) ks.push_back(2000 + (int)i);
    for (int k : ks) {
        CAPTURE(k);
        const auto log = o.logs.find(k);
        const size_t n = log == o.logs.end() ? 0 : log->second.size();
        CHECK(n == 6u);
        if (log == o.logs.end()) continue;
        for (const auto& [len, text] : log->second) {
            CAPTURE(text.substr(0, 60));
            CHECK(text.rfind("vk: policy: ", 0) == 0);
            CHECK(len == (int)text.size());
            CHECK(len < 900);
        }
    }
    const std::string amd = o.logs.count(kAmdWin) ? joined(o.logs.at(kAmdWin)) : "";
    CHECK(src_has(amd, "on driver version 0x800161:"));
    CHECK(src_has(amd, "task_mesh_fallback=1(seen on 0x800161)"));
    for (const char* tok : {"fsr4_arrays_to_buffer=1", "fsr4_postpass_wave64=0", "fsr4_compact_builds=1"}) CHECK(src_has(amd, tok));
    const std::string llpc = o.logs.count(kAmdLlpc) ? joined(o.logs.at(kAmdLlpc)) : "";
    for (const char* tok : {"fsr4_arrays_to_buffer=0", "fsr4_postpass_wave64=1", "fsr4_compact_builds=1"}) CHECK(src_has(llpc, tok));
    for (const auto& [k, arch] : kArch) {
        CAPTURE(kPcs[k].name);
        const std::string facts = o.logs.count(k) && !o.logs.at(k).empty() ? o.logs.at(k)[0].second : "";
        CHECK(src_has(facts, "(arch " + arch + ")"));
    }
}
LS_SELF_MAIN(run_case)
