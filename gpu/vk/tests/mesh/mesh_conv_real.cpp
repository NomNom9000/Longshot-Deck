// The real mesh_indirect_convert and fallback_record (vk_draw.cpp, cut) over stand-ins: a draw's count words copied into its
// ring slot, the slot published, and the compute fallback dispatching from it (RX_VK_MESH_CONV). And draw()'s step that
// calls it, under each RX_VK_DRAW_OVERHEAD_LEAN: a draw takes its batch's slot once, after its buffers are admitted.
#include "std_all.h"
#include "check.h"
#include "gpu/vk/mesh_conv.h"

using VkCommandBuffer = void*;
using VkBuffer = uint64_t;
using VkDeviceSize = uint64_t;
using VkDeviceAddress = uint64_t;
using VkPipeline = int;
using VkDescriptorSet = int;
using VkPipelineLayout = int;
using VkShaderStageFlags = int;
constexpr VkBuffer VK_NULL_HANDLE = 0;
constexpr uint32_t kPushSize = 16;
constexpr int VK_STRUCTURE_TYPE_MEMORY_BARRIER_2 = 1, VK_STRUCTURE_TYPE_DEPENDENCY_INFO = 2;
constexpr int VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT = 1, VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT = 2;
constexpr int VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT = 4, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT = 8;
constexpr int VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT = 16, VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT = 32;
constexpr int VK_ACCESS_2_MEMORY_WRITE_BIT = 1, VK_ACCESS_2_TRANSFER_READ_BIT = 2, VK_ACCESS_2_TRANSFER_WRITE_BIT = 4;
constexpr int VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT = 8, VK_ACCESS_2_SHADER_READ_BIT = 16, VK_ACCESS_2_SHADER_WRITE_BIT = 32;
constexpr int VK_ACCESS_2_UNIFORM_READ_BIT = 64;
constexpr int VK_PIPELINE_BIND_POINT_COMPUTE = 1, VK_SHADER_STAGE_COMPUTE_BIT = 1;
struct VkMemoryBarrier2 { int type; int srcStageMask = 0, srcAccessMask = 0, dstStageMask = 0, dstAccessMask = 0; };
struct VkDependencyInfo { int type; int memoryBarrierCount = 0; VkMemoryBarrier2* pMemoryBarriers = nullptr; };
struct VkBufferCopy { uint64_t srcOffset, dstOffset, size; };
struct DrawArgs {
    bool mesh = true;
    uint64_t indirect = 1, count_addr = 0;
    int max = 2, stride = 8, groups[3] = {};
    uint32_t first_task = 0;
    const void* op = nullptr;
    uint64_t pause_body = 0;
};
struct BufferRef { VkBuffer buffer = 0; uint64_t offset = 0; explicit operator bool() const { return buffer != 0; } };
struct Program { bool fallback_task = false; uint32_t fallback_task_threads = 1; uint64_t key = 0;
    struct Stage { int vk_stage; }; std::vector<Stage> stages{{VK_SHADER_STAGE_COMPUTE_BIT}};
    std::vector<int> fallback_compute{1}; std::atomic<int> compute_state{2};
    VkPipelineLayout layout = 0; bool uses_push = false; VkShaderStageFlags push_stages = 0; };
struct NvnState { int dummy = 0; };
struct VkWriteDescriptorSet { int dummy = 0; };
struct FallbackPending {
    NvnState s;
    DrawArgs d;
    VkBuffer records = 0;
    VkDeviceSize offset = 0;
    VkDeviceAddress payload_address = 0, records_address = 0, indirect_input = 0;
    uint64_t area = 0;
};
struct FallbackCompute {
    Program* p = nullptr;
    VkBuffer records = 0;
    VkDeviceSize offset = 0;
    VkPipeline task = 0, mesh = 0;
    VkDescriptorSet set = 0;
    std::vector<VkWriteDescriptorSet> writes;
    uint32_t task_n = 0, mesh_n = 0;
    uint8_t push[kPushSize] = {};
    uint64_t census = 0, area = 0;
};
struct FallbackBuffers { VkBuffer records = 3, payload = 0; uint64_t payload_address = 0, records_address = 3, records_bytes = 0;
    uint64_t area_words = 0; bool warp_counters_cleared = false, dropped_cleared = false; };
namespace Shader::Backend::SPIRV {
constexpr uint32_t MESH_FALLBACK_CAPACITY = 64, MESH_FALLBACK_DISPATCH_WORD = 5, MESH_FALLBACK_HEADER_WORDS = 16;
constexpr uint32_t MESH_FALLBACK_CENSUS_WORD = 8, MESH_FALLBACK_AREA_WORD = 10, MESH_FALLBACK_DROPPED_WORD = 64;
constexpr uint64_t MESH_FALLBACK_POOL_OFFSET = 100, MESH_FALLBACK_POOL_BYTES = 100, MESH_FALLBACK_POOL_HEADER_BYTES = 4;
constexpr uint64_t WARP_COUNTER_BYTES = 4;
bool MeshFallbackCounters() { return false; }
uint64_t MeshFallbackRecordsBytes() { return 128; }
inline bool mesh_fallback_global_attributes = false;   // (the pool: off)
}
struct { bool mesh_shader = false; } dev;
constexpr uint64_t kMeshRing = 4ull << 20;
VkBuffer mesh_ring = 2, mesh_conv_buf = 0, fallback_draw_records = 0;
uint64_t mesh_conv_off = 0, fallback_indirect_input = 0, fallback_payload_address = 0, fallback_records_address = 0;
int mesh_mode = 2;
std::atomic<bool> mesh_ring_filled{true};
std::atomic<uint64_t> mesh_ring_pos{0};
mesh_conv::Batch mesh_batch;
bool mesh_carried_holds(const mesh_conv::Entry&) { return true; }   // (no part's end here: every count holds)
enum { kMcOne, kMcBatched, kMcStale, kMcFallback, kMcNoMesh, kMcCount };
std::atomic<int64_t> st_mc[kMcCount];
bool mesh_args_rewrite() { return false; }
uint32_t mesh_count_word() { return 0; }
int binds = 0;
BufferRef gpu_buffer_bind(uint64_t, uint64_t, bool, bool = true) { return ++binds, BufferRef{1, 16}; }
bool mesh_ring_slot(uint32_t, uint64_t* off, uint64_t* start) { *off = 48; *start = 48; return true; }
void end_pass(VkCommandBuffer) {}

namespace perf_lines {
enum class PassEnd : uint8_t { Unnamed, MeshArgs, MeshFallback };
inline void why(PassEnd) {}
}

struct SpanPiece { VkBuffer buffer = VK_NULL_HANDLE; uint64_t offset = 0, size = 0; };
struct SpanRef {
    uint32_t count = 0;
    SpanPiece pieces[4];
    const SpanPiece& at(uint32_t i) const { return pieces[i]; }
};
bool gpu_span_any() { return false; }
SpanRef gpu_span_bind(uint64_t, uint64_t, bool) { return {}; }
namespace span_xfer {
template <class S, class F>
inline bool split(const S& s, uint64_t at, uint64_t n, F&& each) {
    if (!n) return false;
    uint64_t total = 0;
    for (uint32_t i = 0; i < s.count; i++) total += s.at(i).size;
    if (at > total || n > total - at) return false;
    uint64_t lo = 0, from = 0;
    for (uint32_t i = 0; i < s.count && from < n; i++) {
        const auto& q = s.at(i);
        const uint64_t hi = lo + q.size;
        const uint64_t a = at + from;
        if (a < hi) {
            const uint64_t k = (hi - a < n - from) ? hi - a : n - from;
            each(i, q, q.offset + (a - lo), from, k);
            from += k;
        }
        lo = hi;
    }
    return true;
}
}
struct SegArenaRef {
    VkBuffer buffer = VK_NULL_HANDLE; uint64_t offset = 0, size = 0; VkDeviceAddress address = 0;
    explicit operator bool() const { return buffer != VK_NULL_HANDLE; }
};
SegArenaRef seg_arena_take(uint64_t, uint64_t) { return {}; }
void seg_xfer_refused(const char*, uint64_t, uint64_t, const char*) {}
void seg_gather(VkCommandBuffer, const SpanRef&, const SegArenaRef&, uint64_t) {}
struct FallbackRotation {
    VkBuffer list = VK_NULL_HANDLE; uint64_t corners = 0; const char* kept = nullptr;
    uint64_t area = 0, records = 0;
    FallbackRotation() = default;
    explicit FallbackRotation(uint64_t area_words) : area(area_words), records(area_words) {}
};
thread_local FallbackRotation fallback_rotation;
FallbackRotation provoking_fallback(const Program&, const DrawArgs&, uint64_t area_words) {
    return FallbackRotation(area_words);
}
thread_local FallbackBuffers* mesh_batch_slot = nullptr;
bool mesh_batch_holds(VkCommandBuffer) { return false; }
bool mesh_batch_owed = false;
enum MeshLost : int {
    kLostRecords, kLostRewrite, kLostDescriptors, kLostBuffers, kLostCompiling, kLostRefused, kLostArena, kLostConverted, kLostBind,
    kLostHeld, kMeshLostReasons
};
struct MeshTally { std::atomic<int64_t> groups_past{0}; std::atomic<int64_t> lost[kMeshLostReasons]{}; };
MeshTally mesh_tally;
void mesh_lost(MeshLost why) { mesh_tally.lost[why]++; }
uint64_t mesh_convert_bytes(const DrawArgs& d) {
    if (mesh_args_rewrite() || !d.mesh || !d.indirect) return 0;
    const uint32_t word = mesh_count_word();
    const uint32_t n = (uint32_t)std::clamp(d.max, 1, (int)mesh_conv::kMaxRecords);
    const uint32_t stride = d.stride > 0 ? (uint32_t)d.stride : 8;
    return (uint64_t)(n - 1) * stride + 4 * (word + 1);
}
uint64_t mesh_census_row(const Program&) { return 0; }
void cmd_update_buffer(VkCommandBuffer, VkBuffer, uint64_t, uint64_t, const void*) {}
void private_memory_bound(int, const Program&, bool, int = -1) {}
bool fallback_record_count(VkCommandBuffer, Program&, const DrawArgs&, FallbackBuffers&, const FallbackRotation&) { return false; }
uint32_t fallback_draw_id = 0;
uint64_t fallback_draw_offset = 0;
uint32_t fallback_draw_count = 1;
struct GprofSpan { GprofSpan(VkCommandBuffer, const char*) {} };
#define PROF_EXACT() ((void)0)
struct StageBarrier { uint64_t src_stage, src_access, dst_stage, dst_access; std::string label; };
std::vector<StageBarrier> stage_barriers;
void full_barrier(VkCommandBuffer, const char* = nullptr) {}
void stage_barrier(VkCommandBuffer, uint64_t ss, uint64_t sa, uint64_t ds, uint64_t da, const char* label = nullptr) {
    stage_barriers.push_back({ss, sa, ds, da, label ? label : ""});
}
void note_pass_start_clean(VkCommandBuffer) {}
struct FallbackSolo { bool narrow = false; };   // (RX_VK_FALLBACK_SOLO_NARROW: off here)
FallbackSolo fallback_solo_reset(VkCommandBuffer, const Program&, const DrawArgs&, const FallbackBuffers&, bool) { return {}; }
void fallback_solo_header(VkCommandBuffer, const FallbackSolo&) {}
void fallback_solo_end(VkCommandBuffer, const FallbackSolo&) {}
bool writes_memory(const Program&) { return false; }
void vkCmdPipelineBarrier2(VkCommandBuffer, const VkDependencyInfo*) {}
struct Fill { VkBuffer buffer; uint64_t offset, size; uint32_t data; };
std::vector<Fill> fills;
void vkCmdFillBuffer(VkCommandBuffer, VkBuffer b, uint64_t off, uint64_t size, uint32_t data) { fills.push_back({b, off, size, data}); }
std::vector<VkBufferCopy> copies;
VkBuffer copy_src = 0, copy_dst = 0, dispatch_buf = 0;
uint64_t dispatch_off = 0;
VkCommandBuffer copy_cmd = nullptr;   // (the command buffer the last copy was recorded into)
void vkCmdCopyBuffer(VkCommandBuffer cmd, VkBuffer src, VkBuffer dst, uint32_t n, const VkBufferCopy* regions) {
    copy_cmd = cmd, copy_src = src; copy_dst = dst; copies.assign(regions, regions + n);
}
void vkCmdDispatchIndirect(VkCommandBuffer, VkBuffer b, uint64_t off) { dispatch_buf = b; dispatch_off = off; }
void vkCmdDispatch(VkCommandBuffer, uint32_t, uint32_t, uint32_t) {}
void vkCmdBindPipeline(VkCommandBuffer, int, int) {}
struct { Program* prog = nullptr; } descriptors;
auto& dw() { return descriptors; }
FallbackBuffers buffers;
bool fallback_buffers_of(Program&, FallbackBuffers*& f) { f = &buffers; return true; }
std::vector<FallbackBuffers>& fallback_buffers() { static std::vector<FallbackBuffers> sets; return sets; }   // (the thread's sets before `buffers`)
bool fallback_pipelines_ready(Program&) { return true; }
uint64_t fallback_buffer_address(VkBuffer b) { return b; }
bool gprof_on() { return false; }
bool bind_descriptors(VkCommandBuffer, int, Program&) { return true; }
void push_constants(VkCommandBuffer, Program&, void*, uint32_t) {}
void fallback_warp_counters(VkCommandBuffer, const FallbackBuffers&) {}
void fallback_dropped(VkCommandBuffer) {}
void mesh_census_copy(VkCommandBuffer) {}   // (the census rows' copy for the area's growth: none here)
namespace rt {   // (vk_rt.h: ray tracing off here)
bool on() { return false; }
void scene_fallback_recorded(VkCommandBuffer, const Program&) {}
}
template<class... T> void logf(const char*, T...) {}
enum LogLevel : int { log_error, log_warn, log_info, log_debug, log_trace };   // (vk_internal.h's)
template<class... T> void logf_at(int, const char*, T...) {}
std::vector<FallbackPending>& fallback_batch() { static std::vector<FallbackPending> b; return b; }
std::vector<FallbackCompute>& fallback_computes() { static std::vector<FallbackCompute> c; return c; }
std::atomic<int64_t> st_fb_batches{0}, st_fb_batched{0}, st_fb_alone{0};
VkBuffer fallback_batch_records = VK_NULL_HANDLE;
uint64_t fallback_batch_area = 0;
bool other_work_since_barrier = false;
VkCommandBuffer barrier_cmd_state = nullptr;
uint64_t barrier_epoch_state = 1, shader_write_barrier_epoch = UINT64_MAX;
bool frag_clean_state = true;
bool fallback_narrow_barriers_on() { return true; }
bool barrier_cmd_is(VkCommandBuffer cmd) { return cmd == barrier_cmd_state; }
uint64_t barrier_last_epoch() { return barrier_epoch_state; }
bool barrier_or_frag_clean(VkCommandBuffer cmd) { return cmd == barrier_cmd_state && frag_clean_state; }
void frame_overlap_op(bool) {}
void checkpoint(VkCommandBuffer, const Program&, char) {}
void vkCmdBindDescriptorSets(VkCommandBuffer, int, VkPipelineLayout, uint32_t, uint32_t, const VkDescriptorSet*, uint32_t, const uint32_t*) {}
void vkCmdPushDescriptorSetKHR(VkCommandBuffer, int, VkPipelineLayout, uint32_t, uint32_t, const VkWriteDescriptorSet*) {}
void vkCmdPushConstants(VkCommandBuffer, VkPipelineLayout, VkShaderStageFlags, uint32_t, uint32_t, const void*) {}
void descriptors_disturbed() {}
int batch_draws_executed = 0;
void draw(VkCommandBuffer, NvnState&, const DrawArgs&) { batch_draws_executed++; }
uint64_t texture_frame_no() { return 0; }

#include "cut/mesh_conv_real.inc"

// ---- draw()'s step before its pass opens ----
namespace draw_overhead_lean {
bool stats_tick_needed(bool, int, uint32_t&) { return false; }
#include "cut/mesh_conv_needed.inc"
}
namespace Shader::Backend::SPIRV { int graphics_table_loads = 0; }
uint32_t tl_gp_log_div = 0;
const char* stats_dir() { return nullptr; }
void stats_tick() {}
void gp_table_check_log(bool) {}
bool pause_body_in_scene(uint64_t) { return false; }
void mesh_count(const DrawArgs&) {}
int lean_mismatches = 0;
void draw_lean_note_check(const char*, bool ok, bool = false, uint64_t = 0, uint64_t = 0) { lean_mismatches += !ok; }
enum class DemandClass : uint8_t { Gather, Uniform, Texel, Storage };
struct BufferDemand { uint64_t gpu = 0, size = 0; DemandClass cls = DemandClass::Gather; bool written = false; };
bool admission = false;
int admissions = 0, binds_before_admission = 0;
VkCommandBuffer handoff_to = nullptr;   // (an admission that hands off: the command buffer it recorded so far submitted, the next one)
bool memory_admission_on() { return admission; }
VkCommandBuffer replay_admit(VkCommandBuffer cmd, const BufferDemand*, size_t) {
    ++admissions, binds_before_admission = binds;
    return handoff_to ? handoff_to : cmd;
}
void ConvertAtDraw(VkCommandBuffer cmd, const DrawArgs& d, int lean_mode) {
#include "cut/mesh_conv_at_draw.inc"
    (void)insert_pause;
}

TEST_CASE("the fallback copies, publishes and dispatches the converted arguments") {
    VkCommandBuffer cmd = reinterpret_cast<VkCommandBuffer>(1);
    DrawArgs d;
    Program p;
    descriptors.prog = &p;
    stage_barriers.clear();
    CHECK((mesh_indirect_convert(cmd, d)));
    CHECK((copy_src == 1 && copy_dst == mesh_ring && copies.size() == 2));
    CHECK((copies[0].srcOffset == 16 && copies[0].dstOffset == 48 && copies[0].size == 4));
    CHECK((copies[1].srcOffset == 24 && copies[1].dstOffset == 60 && copies[1].size == 4));
    CHECK((mesh_conv_buf == mesh_ring && mesh_conv_off == 48));
    // Verify mesh_indirect_convert published the transfer writes to indirect command reads.
    REQUIRE(!stage_barriers.empty());
    CHECK((stage_barriers.back().src_stage & VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT) != 0);
    CHECK((stage_barriers.back().src_access & VK_ACCESS_2_TRANSFER_WRITE_BIT) != 0);
    CHECK((stage_barriers.back().dst_stage & VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT) != 0);
    CHECK((stage_barriers.back().dst_access & VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT) != 0);
    stage_barriers.clear();
    CHECK((fallback_record(cmd, p, d)));
    CHECK((dispatch_buf == mesh_ring && dispatch_off == 48));
    // Verify fallback_record published header transfer writes to compute shader + indirect reads.
    bool saw_header = false;
    for (const StageBarrier& b : stage_barriers) {
        if ((b.src_stage & VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT) &&
            (b.src_access & VK_ACCESS_2_TRANSFER_WRITE_BIT) &&
            (b.dst_stage & VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT) &&
            (b.dst_stage & VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT) &&
            (b.dst_access & VK_ACCESS_2_SHADER_READ_BIT) &&
            (b.dst_access & VK_ACCESS_2_SHADER_WRITE_BIT) &&
            (b.dst_access & VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT))
            saw_header = true;
    }
    CHECK_MESSAGE(saw_header, "fallback_record must publish header transfer writes to compute/indirect stages");

    // Verify task-to-mesh and mesh-to-draw barriers publish compute writes to uniform reads as well as SSBO/indirect reads (F16).
    Program task_prog;
    task_prog.fallback_task = true;
    task_prog.stages = {{VK_SHADER_STAGE_COMPUTE_BIT}, {VK_SHADER_STAGE_COMPUTE_BIT}};
    task_prog.fallback_compute = {1, 2};
    descriptors.prog = &task_prog;
    stage_barriers.clear();
    CHECK((fallback_record(cmd, task_prog, d)));
    REQUIRE(stage_barriers.size() == 3);
    CHECK(stage_barriers[0].label == "barrier (fallback header)");
    CHECK(stage_barriers[1].label == "barrier (fallback mesh)");
    CHECK((stage_barriers[1].src_stage & VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT) != 0);
    CHECK((stage_barriers[1].src_access & VK_ACCESS_2_SHADER_WRITE_BIT) != 0);
    CHECK((stage_barriers[1].dst_stage & VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT) != 0);
    CHECK((stage_barriers[1].dst_stage & VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_SHADER_READ_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_SHADER_WRITE_BIT) != 0);
    CHECK_MESSAGE((stage_barriers[1].dst_access & VK_ACCESS_2_UNIFORM_READ_BIT) != 0,
                  "task-to-mesh barrier must make task shader writes visible to mesh uniform reads");
    CHECK(stage_barriers[2].label == "barrier (fallback draw)");
    CHECK((stage_barriers[2].src_stage & VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT) != 0);
    CHECK((stage_barriers[2].src_access & VK_ACCESS_2_SHADER_WRITE_BIT) != 0);
    CHECK((stage_barriers[2].dst_stage & VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT) != 0);
    CHECK((stage_barriers[2].dst_stage & VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT) != 0);
    CHECK((stage_barriers[2].dst_access & VK_ACCESS_2_UNIFORM_READ_BIT) != 0);
    CHECK((stage_barriers[2].dst_access & VK_ACCESS_2_SHADER_READ_BIT) != 0);
    CHECK((stage_barriers[2].dst_access & VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT) != 0);
}

TEST_CASE("fallback_batch_flush covers prior fragment SSBO writes and publishes task writes to mesh uniform reads") {
    VkCommandBuffer cmd = reinterpret_cast<VkCommandBuffer>(1);
    VkCommandBuffer other_cmd = reinterpret_cast<VkCommandBuffer>(2);
    Program p;
    p.fallback_task = true;
    p.stages = {{VK_SHADER_STAGE_COMPUTE_BIT}, {VK_SHADER_STAGE_COMPUTE_BIT}};
    p.fallback_compute = {1, 2};
    auto queue_one = [&] {
        fallback_batch().clear();
        fallback_computes().clear();
        FallbackPending pend{};
        pend.records = 3;
        fallback_batch().push_back(pend);
        FallbackCompute comp{};
        comp.p = &p;
        comp.records = 3;
        comp.task = 1;
        comp.mesh = 2;
        comp.task_n = 1;
        fallback_computes().push_back(comp);
        stage_barriers.clear();
        batch_draws_executed = 0;
    };

    // 1) Clean prior pass (no fragment/shader SSBO write at the current barrier epoch): narrow header barrier is allowed,
    // and both the header and task-to-mesh barriers publish to uniform reads.
    barrier_cmd_state = cmd;
    barrier_epoch_state = 5;
    shader_write_barrier_epoch = 4;
    other_work_since_barrier = false;
    frag_clean_state = true;
    queue_one();
    fallback_batch_flush(cmd);
    CHECK(batch_draws_executed == 1);
    REQUIRE(stage_barriers.size() == 4);
    CHECK(stage_barriers[1].label == "barrier (fallback batch header)");
    CHECK((stage_barriers[1].src_stage & VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT) == 0);
    CHECK((stage_barriers[1].src_stage & VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT) != 0);
    CHECK((stage_barriers[1].src_stage & VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_UNIFORM_READ_BIT) != 0);
    CHECK(stage_barriers[2].label == "barrier (fallback batch mesh)");
    CHECK((stage_barriers[2].dst_access & VK_ACCESS_2_UNIFORM_READ_BIT) != 0);
    CHECK(stage_barriers[3].label == "barrier (fallback batch draw)");
    CHECK((stage_barriers[3].dst_access & VK_ACCESS_2_UNIFORM_READ_BIT) != 0);

    // 2) Fragment/shader SSBO write followed by a fallback batch: pass-start barrier bumps epoch to 6, draw() stamps
    // shader_write_barrier_epoch = barrier_last_epoch() (6) after begin_pass(); fallback_batch_flush must escalate the
    // header barrier to ALL_COMMANDS so fragment SSBO writes are visible to fallback compute/indirect/uniform reads.
    barrier_cmd_state = cmd;
    barrier_epoch_state = 6;
    shader_write_barrier_epoch = barrier_last_epoch();
    other_work_since_barrier = false;
    queue_one();
    fallback_batch_flush(cmd);
    CHECK(batch_draws_executed == 1);
    REQUIRE(stage_barriers.size() == 4);
    CHECK(stage_barriers[1].label == "barrier (fallback batch header)");
    CHECK_MESSAGE((stage_barriers[1].src_stage & VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT) != 0,
                  "fallback batch after a fragment/shader SSBO write must barrier ALL_COMMANDS");
    CHECK((stage_barriers[1].src_access & VK_ACCESS_2_SHADER_WRITE_BIT) != 0);
    CHECK((stage_barriers[1].src_access & VK_ACCESS_2_TRANSFER_WRITE_BIT) != 0);
    CHECK((stage_barriers[1].dst_stage & VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT) != 0);
    CHECK((stage_barriers[1].dst_stage & VK_PIPELINE_STAGE_2_DRAW_INDIRECT_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_SHADER_READ_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_SHADER_WRITE_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_UNIFORM_READ_BIT) != 0);
    CHECK((stage_barriers[1].dst_access & VK_ACCESS_2_INDIRECT_COMMAND_READ_BIT) != 0);

    // 3) Unrelated command buffer (no prior barrier on this cmd): must also escalate to ALL_COMMANDS.
    barrier_cmd_state = cmd;
    shader_write_barrier_epoch = 4;
    queue_one();
    fallback_batch_flush(other_cmd);
    REQUIRE(stage_barriers.size() == 4);
    CHECK((stage_barriers[1].src_stage & VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT) != 0);
}

// (a draw asking twice gets nothing the second time: it then converted on its own, ending the pass, for every batched draw)
TEST_CASE("draw() converts an indirect mesh draw's arguments once, taking its batch's slot") {
    VkCommandBuffer cmd = reinterpret_cast<VkCommandBuffer>(1);
    const int ops[2] = {};
    for (int lean : {0, 1, 2})
        for (bool admit : {false, true}) {
            CAPTURE(lean);
            CAPTURE(admit);
            admission = admit;
            const auto reset = [&] {
                for (auto& n : st_mc) n = 0;
                copies.clear(), copy_cmd = nullptr, mesh_conv_buf = 0, mesh_conv_off = 0, binds = admissions = binds_before_admission = lean_mismatches = 0;
            };
            DrawArgs d;
            d.op = &ops[0];

            reset();   // (in the batch: its slot, nothing copied; the admission keeps the command buffer)
            mesh_batch.cmd = cmd, mesh_batch.e = {{&ops[0], 512, 512}, {&ops[1], 1024, 1024}}, mesh_batch.next = 0;
            mesh_ring_pos = 2048;
            ConvertAtDraw(cmd, d, lean);
            CHECK(st_mc[kMcBatched] == 1);
            CHECK_MESSAGE(st_mc[kMcOne] == 0, "a draw the batch converted is converted again on its own");
            CHECK(copies.empty());
            CHECK((mesh_conv_buf == mesh_ring && mesh_conv_off == 512));
            CHECK(mesh_batch.next == 1);   // (the next draw's slot still there)
            CHECK(lean_mismatches == 0);

            if (admit) {   // (an admission that hands off: the batch was in the command buffer it submitted, so converted alone, in the new one)
                reset();
                mesh_batch.cmd = cmd, mesh_batch.e = {{&ops[0], 512, 512}}, mesh_batch.next = 0;
                const VkCommandBuffer next = reinterpret_cast<VkCommandBuffer>(2);
                handoff_to = next;
                ConvertAtDraw(cmd, d, lean);
                handoff_to = nullptr;
                CHECK((st_mc[kMcOne] == 1 && st_mc[kMcBatched] == 0 && admissions == 1));
                CHECK_MESSAGE(copy_cmd == next, "the conversion is recorded into the command buffer the admission handed off");
                CHECK((mesh_conv_buf == mesh_ring && mesh_conv_off == 48));
                CHECK(lean_mismatches == 0);
            }

            reset();   // (not in a batch: converted on its own, once, after its admission)
            mesh_batch.clear();
            ConvertAtDraw(cmd, d, lean);
            CHECK(st_mc[kMcBatched] == 0);
            CHECK_MESSAGE(st_mc[kMcOne] == 1, "a draw outside the batch is not converted exactly once");
            CHECK((mesh_conv_buf == mesh_ring && mesh_conv_off == 48));
            CHECK((admissions == (admit ? 1 : 0) && binds_before_admission == 0));
            CHECK(copy_cmd == cmd);
            CHECK(lean_mismatches == 0);

            for (bool mesh : {false, true}) {   // (a draw that is not mesh, a direct mesh draw: nothing left of the one before it)
                reset();
                DrawArgs other;
                other.mesh = mesh, other.indirect = mesh ? 0 : 1;
                mesh_conv_buf = mesh_ring;
                ConvertAtDraw(cmd, other, lean);
                CHECK((st_mc[kMcOne] == 0 && st_mc[kMcBatched] == 0 && admissions == 0));
                CHECK_MESSAGE(mesh_conv_buf == VK_NULL_HANDLE, "a draw with nothing to convert keeps the last draw's records");
                CHECK(lean_mismatches == 0);
            }
        }
    admission = false;
    mesh_batch.clear();
}

// (#3920) The count of meshlets left out, in a task draw's payload: a thread's first payload starts it at 0 when first used;
// a payload it grew to takes the count of the newest one before it, so the newest holds the thread's whole count (which
// fallback_dropped reads alone); a payload already in use is left alone
namespace {
constexpr uint64_t kDroppedByte = uint64_t{Shader::Backend::SPIRV::MESH_FALLBACK_DROPPED_WORD} * 4;
bool FilledAtZero(VkBuffer payload) {
    for (const Fill& f : fills)
        if (f.buffer == payload && f.offset == kDroppedByte && f.size == 4 && f.data == 0) return true;
    return false;
}
bool FilledAtAll(VkBuffer payload) {
    for (const Fill& f : fills)
        if (f.buffer == payload) return true;
    return false;
}
void Draw(bool task) {
    VkCommandBuffer cmd = reinterpret_cast<VkCommandBuffer>(1);
    DrawArgs d;
    Program p;
    p.fallback_task = task;
    p.stages = {{VK_SHADER_STAGE_COMPUTE_BIT}, {VK_SHADER_STAGE_COMPUTE_BIT}};
    p.fallback_compute = {1, 1};
    descriptors.prog = &p;
    mesh_conv_buf = mesh_ring, mesh_conv_off = 48;   // (an indirect draw's converted arguments: this case alone, too)
    fills.clear(), copies.clear(), copy_src = copy_dst = 0;
    CHECK((fallback_record(cmd, p, d)));
}
} // namespace

TEST_CASE("a grown payload carries the count of meshlets left out of the one it outgrew (#3920)") {
    auto& sets = fallback_buffers();
    sets.clear();
    buffers = FallbackBuffers{};
    buffers.payload = 9;   // (the thread's first payload)
    Draw(true);
    CHECK_MESSAGE(FilledAtZero(9), "a thread's first payload does not start its count at 0");
    CHECK_MESSAGE(copy_src == 0, "a thread's first payload copies a count from nowhere");
    CHECK(buffers.dropped_cleared);

    Draw(true);   // (in use: left alone, its count growing)
    CHECK_MESSAGE(!FilledAtZero(9), "a payload's count went back to 0 at a later draw");
    CHECK(copy_src == 0);

    // (grown twice: two sets before it, the newest of them the one it outgrew; its own count not set yet)
    sets = {FallbackBuffers{}, FallbackBuffers{}};
    sets[0].payload = 5, sets[0].dropped_cleared = true;
    sets[1].payload = 7, sets[1].dropped_cleared = true;
    buffers = FallbackBuffers{};
    buffers.payload = 11;
    Draw(true);
    CHECK_MESSAGE((copy_src == 7 && copy_dst == 11), "a grown payload does not take the count of the one it outgrew");
    REQUIRE(copies.size() == 1);
    CHECK((copies[0].srcOffset == kDroppedByte && copies[0].dstOffset == kDroppedByte && copies[0].size == 4));
    CHECK_MESSAGE(!FilledAtAll(11), "a grown payload's count starts again at 0");
    CHECK(buffers.dropped_cleared);

    // (a set whose count was never set is not one outgrown, nor is a set with no payload, a mesh-only program's)
    sets = {FallbackBuffers{}, FallbackBuffers{}, FallbackBuffers{}};
    sets[0].payload = 5, sets[0].dropped_cleared = true;
    sets[1].payload = 7, sets[1].dropped_cleared = false;
    sets[2].payload = 0, sets[2].dropped_cleared = true;
    buffers = FallbackBuffers{};
    buffers.payload = 13;
    Draw(true);
    CHECK_MESSAGE((copy_src == 5 && copy_dst == 13), "a grown payload takes the count of a set whose count was never set");

    // (a mesh draw with no payload: nothing)
    sets.clear();
    buffers = FallbackBuffers{};
    Draw(false);
    CHECK(copy_src == 0);
    CHECK(!buffers.dropped_cleared);
    sets.clear();
    buffers = FallbackBuffers{};
}
