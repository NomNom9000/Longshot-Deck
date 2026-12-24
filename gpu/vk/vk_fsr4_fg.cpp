// (longshot) AMD FSR 4 Frame Generation (ML Frame Interpolation 4.0.2, vk_fsr4_fg.h), through the AMD FSR API (FidelityFX
// SDK v2.4.0). Standalone integration without FFX's proxy swapchain: every frame runs the mandatory three-step sequence
// (ffxConfigure with FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY -> ffxDispatch PrepareV2 with world-space camera
// basis -> ffxDispatch FrameGeneration with numGeneratedFrames = 1) directly on the replay command buffer.
//
// Inputs (reversed R32F depth, render-pixel RG16F motion with actor motion, jitter, projection planes/FOV and world-space
// camera basis) come from vk_fsr3_inputs, so FSR 4 FG works with every Upscaler choice.
#include "vk_fsr4_fg.h"

#include <atomic>
#include <cstdlib>

#include "vk_dlss.h"
#include "vk_framegen.h"
#include "vk_internal.h"
#include "settings/options.h"

#ifdef LONGSHOT_FSR
#include <algorithm>
#include <cfloat>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>
#ifndef _WIN32
#include <dlfcn.h>
#include <unistd.h>
#endif

#include "vk_fsr3_inputs.h"
#include "vk_gprof.h"
#include "vk_paths.h"
#include "vk_texture.h"

#include "api/include/ffx_api.h"
#include "api/include/ffx_api_types.h"
#include "api/include/vk/ffx_api_vk.h"
#if defined(__GNUC__) || defined(__clang__)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunknown-pragmas"
#endif
#include "framegeneration/include/ffx_framegeneration.h"
#if defined(__GNUC__) || defined(__clang__)
#pragma GCC diagnostic pop
#endif
#endif
#include "vk_work.h"   // (last include: barriers and commands here count for full_barrier and RX_VK_RECORDER)

namespace mkwvk {

namespace {
int env_switch(const char* name) {   // (-1: unset)
    const char* e = getenv(name);
    return e && *e ? atoi(e) : -1;
}

bool fg_possible() {
    static const bool ok = env_switch("RX_VK_FSR4_FG") != 0;
    return ok;
}

bool fg_asked() {
    if (!fg_possible()) return false;
    static const int env = env_switch("RX_VK_FSR4_FG");
    if (env > 0) return true;
    return opts.framegen_by == 3;
}
}  // namespace

#ifdef LONGSHOT_FSR

namespace {

#ifdef _WIN32
constexpr const char* kLoader = "amd_fidelityfx_loader_vk.dll";
#else
constexpr const char* kLoader = "amd_fidelityfx_framegeneration_vk.so";
#endif

std::atomic<int> g_why{-1};   // (-1: not yet probed; else Fsr4FgSkip)
std::atomic<int> g_skip{FSR4_FG_SKIP_NONE};

struct Library {
    std::mutex mu;
    bool tried = false, ok = false;
    HMODULE lib = nullptr;
    PfnFfxCreateContext create = nullptr;
    PfnFfxDestroyContext destroy = nullptr;
    PfnFfxConfigure configure = nullptr;
    PfnFfxQuery query = nullptr;
    PfnFfxDispatch dispatch = nullptr;
    uint64_t version_id = 0;
    unsigned version_num[3] = {0, 0, 0};
    VkDeviceContext device_context{};
};
// (never destroyed: Longshot exits via ExitProcess / exit() with the device alive)
Library& lib() {
    static Library& l = *new Library;
    return l;
}

struct Context {
    ffxCreateBackendVKDesc backend{};
    ffxOverrideVersion version{};
    ffxCreateContextDescFrameGenerationVersion fg_version{};
    ffxCreateContextDescFrameGeneration desc{};
    ffxContext context = nullptr;
    uint32_t width = 0, height = 0;
    bool depth_infinite = false;
    bool hdr = false;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint64_t memory = 0;
    bool memory_known = false;
    ~Context() {
        if (context) {
            Library& l = lib();
            if (l.configure) {
                ffxConfigureDescFrameGeneration off{};
                off.header.type = FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATION;
                off.frameGenerationEnabled = false;
                off.flags = FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY;
                (void)l.configure(&context, &off.header);
            }
            if (l.destroy) l.destroy(&context, nullptr);
            context = nullptr;
        }
    }
};

struct DeadContext {
    uint64_t frame = 0;
    uint64_t value = 0;
    std::shared_ptr<Context> ctx;
};

struct FailedConfig {
    bool valid = false;
    uint32_t width = 0, height = 0;
    bool depth_infinite = false;
    bool hdr = false;
    VkFormat format = VK_FORMAT_UNDEFINED;
    bool matches(uint32_t w, uint32_t h, bool di, bool is_hdr, VkFormat fmt) const {
        return valid && width == w && height == h && depth_infinite == di && hdr == is_hdr && format == fmt;
    }
};

struct State {
    std::mutex mu;
    std::shared_ptr<Context> context;
    std::vector<DeadContext> dead;
    FailedConfig failed_cfg{};
    uint64_t frame_id = 0;
    uint64_t last_sequence = 0;
    bool have_frame = false;
    std::atomic<bool> closed{false};
    bool refused = false;
    int consecutive_failures = 0;
    uint64_t dispatches = 0;
    int told_resets = 0;
};
State& st() {
    static State& s = *new State;
    return s;
}

void on_message(uint32_t type, const wchar_t* message) {
    char text[512] = {};
#ifdef _WIN32
    if (message) WideCharToMultiByte(CP_UTF8, 0, message, -1, text, (int)sizeof text - 1, nullptr, nullptr);
#else
    if (message) std::wcstombs(text, message, sizeof text - 1);
#endif
    logf("vk: AMD FSR 4 FG: AMD's %s: %s", type == FFX_API_MESSAGE_TYPE_ERROR ? "error" : "warning", text);
}

#ifdef _WIN32
std::string wide_to_utf8(const wchar_t* s) {
    if (!s || !*s) return {};
    const int n = WideCharToMultiByte(CP_UTF8, 0, s, -1, nullptr, 0, nullptr, nullptr);
    if (n <= 1) return {};
    std::string out((size_t)n - 1, '\0');
    WideCharToMultiByte(CP_UTF8, 0, s, -1, out.data(), n, nullptr, nullptr);
    return out;
}

std::wstring utf8_to_wide(const std::string& s) {
    if (s.empty()) return {};
    const int n = MultiByteToWideChar(CP_UTF8, 0, s.c_str(), -1, nullptr, 0);
    if (n <= 1) return {};
    std::wstring w((size_t)n - 1, L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.c_str(), -1, w.data(), n);
    return w;
}
#endif

std::vector<std::string> library_dirs() {
    std::vector<std::string> d;
#ifdef _WIN32
    if (const std::string e = wide_to_utf8(_wgetenv(L"RX_VK_FSR_DIR")); !e.empty()) d.push_back(e);
#else
    if (const char* e = getenv("RX_VK_FSR_DIR"); e && *e) d.emplace_back(e);
#endif
    if (const std::string s = exe_module_string(); !s.empty()) d.push_back(s.substr(0, s.find_last_of("\\/")));
    if (std::string s = game_module_string(); !s.empty()) {
        s = s.substr(0, s.find_last_of("\\/"));
        if (d.empty() || d.back() != s) d.push_back(s);
    }
    return d;
}

void* symbol(HMODULE m, const char* name) {
#ifdef _WIN32
    return (void*)GetProcAddress(m, name);
#else
    return dlsym(m, name);
#endif
}

bool load() {
    Library& l = lib();
    std::lock_guard lk(l.mu);
    if (l.tried) return l.ok;
    l.tried = true;
    const auto no = [](int why) {
        g_why.store(why, std::memory_order_release);
        return false;
    };
    if (!dev.device || !dev.physical) return l.tried = false, false;
    std::string where;
    for (const std::string& dir : library_dirs()) {
        where += (where.empty() ? "" : ", ") + dir;
#ifdef _WIN32
        const std::string path = dir + "\\" + kLoader;
        const std::wstring wpath = utf8_to_wide(path);
        if (wpath.empty() || GetFileAttributesW(wpath.c_str()) == INVALID_FILE_ATTRIBUTES) continue;
        // (LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR requires a fully qualified path; resolve relative RX_VK_FSR_DIR paths first)
        std::wstring full_wpath = wpath;
        if (const DWORD need = GetFullPathNameW(wpath.c_str(), 0, nullptr, nullptr); need > 0) {
            std::wstring buf(need, L'\0');
            const DWORD got = GetFullPathNameW(wpath.c_str(), need, buf.data(), nullptr);
            if (got > 0 && got < need) {
                buf.resize(got);
                full_wpath = std::move(buf);
            }
        }
        l.lib = LoadLibraryExW(full_wpath.c_str(), nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        if (!l.lib) logf("vk: AMD FSR 4 FG: %s not loaded (Windows error %lu)", path.c_str(), (unsigned long)GetLastError());
#else
        const std::string path = dir + "/" + kLoader;
        if (access(path.c_str(), R_OK) != 0) continue;
        l.lib = (HMODULE)dlopen(path.c_str(), RTLD_NOW | RTLD_LOCAL);
        if (!l.lib) logf("vk: AMD FSR 4 FG: %s not loaded: %s", path.c_str(), dlerror());
#endif
        if (l.lib) {
            logf("vk: AMD FSR 4 FG: %s", path.c_str());
            break;
        }
    }
    if (!l.lib) {
        logf("vk: AMD FSR 4 FG: no %s in %s", kLoader, where.c_str());
        return no(FSR4_FG_SKIP_NO_LIBRARY);
    }
    l.create = (PfnFfxCreateContext)symbol(l.lib, "ffxCreateContext");
    l.destroy = (PfnFfxDestroyContext)symbol(l.lib, "ffxDestroyContext");
    l.configure = (PfnFfxConfigure)symbol(l.lib, "ffxConfigure");
    l.query = (PfnFfxQuery)symbol(l.lib, "ffxQuery");
    l.dispatch = (PfnFfxDispatch)symbol(l.lib, "ffxDispatch");
    if (!l.create || !l.destroy || !l.configure || !l.query || !l.dispatch) {
        logf("vk: AMD FSR 4 FG: %s lacks the FSR API entry points", kLoader);
        return no(FSR4_FG_SKIP_NO_LIBRARY);
    }
    // (raw vkGetDeviceProcAddr: vk_fsr4.cpp's tune:: hooks are specific to FSR 4 upscaler layers)
    l.device_context = VkDeviceContext{dev.device, dev.physical, ::vkx::vkGetDeviceProcAddr};

    // (list every frame generation provider this GPU can run; explicitly pick the newest 4.x so FSR 3.1.6 never stands in)
    ffxQueryDescGetVersions versions{};
    versions.header.type = FFX_API_QUERY_DESC_TYPE_GET_VERSIONS;
    versions.createDescType = FFX_API_CREATE_CONTEXT_DESC_TYPE_FRAMEGENERATION;
    versions.device = &l.device_context;
    uint64_t count = 0;
    versions.outputCount = &count;
    if (l.query(nullptr, &versions.header) != FFX_API_RETURN_OK || !count) {
        logf("vk: AMD FSR 4 FG: AMD's library lists no frame generation provider for this GPU (needs amd_fidelityfx_framegeneration_vk.dll)");
        return no(FSR4_FG_SKIP_NO_MODEL);
    }
    std::vector<uint64_t> ids(count);
    std::vector<const char*> names(count);
    versions.versionIds = ids.data();
    versions.versionNames = names.data();
    if (l.query(nullptr, &versions.header) != FFX_API_RETURN_OK) {
        logf("vk: AMD FSR 4 FG: frame generation providers could not be listed");
        return no(FSR4_FG_SKIP_NO_MODEL);
    }
    std::string listed;
    unsigned best[3] = {0, 0, 0};
    for (uint64_t i = 0; i < count; i++) {
        const char* name = names[i] ? names[i] : "";
        listed += (listed.empty() ? "" : ", ") + std::string(name);
        unsigned v[3] = {0, 0, 0};
        sscanf(name, "%u.%u.%u", &v[0], &v[1], &v[2]);
        if (v[0] == 4 && (!l.version_id || v[1] > best[1] || (v[1] == best[1] && v[2] > best[2]))) {
            std::memcpy(best, v, sizeof best);
            l.version_id = ids[i];
        }
    }
    if (!l.version_id) {
        logf("vk: AMD FSR 4 FG: no FSR 4.x frame generation for this GPU (AMD's library has: %s)", listed.c_str());
        return no(FSR4_FG_SKIP_NO_MODEL);
    }
    std::memcpy(l.version_num, best, sizeof best);
    logf("vk: AMD FSR 4 FG: providers %s; using %u.%u.%u", listed.c_str(), best[0], best[1], best[2]);
    l.ok = true;
    g_why.store(FSR4_FG_SKIP_NONE, std::memory_order_release);
    return true;
}

void free_dead(State& s) {
    const uint64_t now = texture_frame_no(), done = vk_timeline_completed();
    const bool closing = s.closed.load(std::memory_order_acquire);
    for (size_t i = 0; i < s.dead.size();) {
        if ((closing || now - s.dead[i].frame > 4) && s.dead[i].value && done >= s.dead[i].value) {
            s.dead[i] = std::move(s.dead.back());
            s.dead.pop_back();
        } else {
            i++;
        }
    }
}

void retire_context(State& s) {
    if (!s.context) return;
    s.dead.push_back({texture_frame_no(), vk_retirement_value(), std::move(s.context)});
    s.context.reset();
    s.have_frame = false;
}

std::shared_ptr<Context> make_context(uint32_t w, uint32_t h, bool depth_infinite, bool hdr, VkFormat color_format) {
    Library& l = lib();
    auto c = std::make_shared<Context>();
    c->backend.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK;
    c->backend.deviceContext = l.device_context;
    c->version.header.type = FFX_API_DESC_TYPE_OVERRIDE_VERSION;
    c->version.versionId = l.version_id;
    c->backend.header.pNext = &c->version.header;

    c->fg_version.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_FRAMEGENERATION_VERSION;
    c->fg_version.version = FFX_FRAMEGENERATION_VERSION;
    c->fg_version.header.pNext = &c->backend.header;

    c->desc.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_FRAMEGENERATION;
    c->desc.header.pNext = &c->fg_version.header;
    // (vk_fsr3_inputs always stores reversed [1..0] depth; motion vectors are at render resolution with jitter removed)
    c->desc.flags = FFX_FRAMEGENERATION_ENABLE_DEPTH_INVERTED;
    if (depth_infinite) c->desc.flags |= FFX_FRAMEGENERATION_ENABLE_DEPTH_INFINITE;
    if (hdr) c->desc.flags |= FFX_FRAMEGENERATION_ENABLE_HIGH_DYNAMIC_RANGE;
    c->desc.displaySize = {w, h};
    c->desc.maxRenderSize = {w, h};
    c->desc.backBufferFormat = ffxApiGetSurfaceFormatVK(color_format);

    const auto t0 = std::chrono::steady_clock::now();
    const ffxReturnCode_t r = l.create(&c->context, &c->desc.header, nullptr);
    const double made_ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
    if (r != FFX_API_RETURN_OK || !c->context) {
        logf("vk: AMD FSR 4 FG: context creation failed (%d) for %ux%u (format %d)", (int)r, w, h, (int)color_format);
        return nullptr;
    }
    c->width = w, c->height = h, c->depth_infinite = depth_infinite, c->hdr = hdr, c->format = color_format;

    ffxConfigureDescGlobalDebug dbg{};
    dbg.header.type = FFX_API_CONFIGURE_DESC_TYPE_GLOBALDEBUG;
    dbg.effectId = FFX_API_EFFECT_ID_FRAMEGENERATION;
    dbg.fpMessage = &on_message;
    dbg.debugLevel = 0;
    (void)l.configure(&c->context, &dbg.header);

    FfxApiEffectMemoryUsage usage{};
    ffxQueryDescFrameGenerationGetGPUMemoryUsage mem{};
    mem.header.type = FFX_API_QUERY_DESC_TYPE_FRAMEGENERATION_GPU_MEMORY_USAGE;
    mem.gpuMemoryUsageFrameGeneration = &usage;
    c->memory_known = l.query(&c->context, &mem.header) == FFX_API_RETURN_OK;
    if (c->memory_known) c->memory = usage.totalUsageInBytes;

    ffxQueryGetProviderVersion provider{};
    provider.header.type = FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION;
    const bool known = l.query(&c->context, &provider.header) == FFX_API_RETURN_OK && provider.versionName;
    const std::string memory = c->memory_known ? std::to_string(c->memory >> 20) + " MB" : "unavailable";
    const char* const hdr_tag = !hdr ? ""
                                     : color_format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 ? ", HDR PQ 10-bit"
                                                                                          : ", HDR PQ";
    logf("vk: AMD FSR 4 FG: FSR FG %s made for %ux%u (frame %llu, %.1f ms; its own %s%s%s)",
         known ? provider.versionName : "4.x", w, h, (unsigned long long)texture_frame_no(), made_ms, memory.c_str(),
         depth_infinite ? ", infinite depth" : "", hdr_tag);
    return c;
}

FfxApiResource resource_2d(VkImage image, VkFormat format, uint32_t w, uint32_t h, VkImageUsageFlags usage, uint32_t state) {
    VkImageCreateInfo ci{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ci.imageType = VK_IMAGE_TYPE_2D;
    ci.format = format;
    ci.extent = {w, h, 1};
    ci.mipLevels = 1;
    ci.arrayLayers = 1;
    ci.samples = VK_SAMPLE_COUNT_1_BIT;
    ci.tiling = VK_IMAGE_TILING_OPTIMAL;
    ci.usage = usage;
    ci.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    return ffxApiGetResourceVK((void*)image, ffxApiGetImageResourceDescriptionVK(image, ci, 0), state);
}

VkImageMemoryBarrier2 img_barrier(VkImage image, VkAccessFlags2 src, VkAccessFlags2 dst, VkImageLayout old_l,
                                  VkImageLayout new_l) {
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    b.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.srcAccessMask = src;
    b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.dstAccessMask = dst;
    b.oldLayout = old_l;
    b.newLayout = new_l;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = image;
    b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    return b;
}

void emit_barriers(VkCommandBuffer cmd, const VkImageMemoryBarrier2* list, uint32_t count) {
    if (!count) return;
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.imageMemoryBarrierCount = count;
    di.pImageMemoryBarriers = list;
    vkCmdPipelineBarrier2(cmd, &di);
}

int skip(int why) {
    g_skip.store(why, std::memory_order_relaxed);
    return 0;
}

}  // namespace

bool fsr4_fg_built() { return true; }

bool fsr4_fg_wanted() { return framegen_running() >= 1 && fg_asked() && fsr4_fg_unavailable() == FSR4_FG_SKIP_NONE; }

bool fsr4_fg_forced() {
    static const bool forced = env_switch("RX_VK_FSR4_FG") > 0;
    return forced && fg_possible() && fsr4_fg_unavailable() == FSR4_FG_SKIP_NONE;
}

int fsr4_fg_unavailable() {
    if (!fg_possible()) return FSR4_FG_SKIP_OFF;
    const int w = g_why.load(std::memory_order_acquire);
    return w < 0 ? FSR4_FG_SKIP_NONE : w;
}

int fsr4_fg_skip() { return g_skip.load(std::memory_order_relaxed); }

int fsr4_fg_most() {
    if (!fg_asked()) return 0;
    const int w = g_why.load(std::memory_order_acquire);
    if (w != FSR4_FG_SKIP_NONE) return 0;   // (not yet probed (-1) or unavailable: no cap)
    return 1;   // (FSR 4.0.2 generates 1 interpolated frame -> 2x)
}

void fsr4_fg_probe() {
    if (!fg_possible() || !dev.device) return;
    (void)load();
}

int fsr4_fg_frames(VkCommandBuffer cmd, const fsr3_inputs::Frame& f, VkImage present_color, VkImage hudless_color, uint32_t w,
                   uint32_t h, VkFormat color_format, int count, VkImage out_image, bool blend, bool native_pq,
                   float max_luminance, uint64_t sequence) {
    if (!fg_asked()) return skip(FSR4_FG_SKIP_OFF);
    if (!load()) return skip(fsr4_fg_unavailable());
    if (count > 1) return skip(FSR4_FG_SKIP_TOO_MANY);
    if (!present_color || !w || !h || color_format == VK_FORMAT_UNDEFINED || !f.depth_image || !f.motion_image || !f.width ||
        !f.height || !f.has_basis || f.width > w || f.height > h)
        return skip(FSR4_FG_SKIP_INPUTS);

    State& s = st();
    std::lock_guard lk(s.mu);
    if (s.closed.load(std::memory_order_acquire) || s.refused) return skip(FSR4_FG_SKIP_REFUSED);
    free_dead(s);

    const bool depth_infinite = !std::isfinite(f.camera.far_plane) || f.camera.far_plane >= FLT_MAX * 0.5f;
    if (s.failed_cfg.matches(w, h, depth_infinite, native_pq, color_format)) return skip(FSR4_FG_SKIP_REFUSED);
    bool recreated = false;
    if (!s.context || s.context->width != w || s.context->height != h || s.context->depth_infinite != depth_infinite ||
        s.context->hdr != native_pq || s.context->format != color_format) {
        retire_context(s);
        s.context = make_context(w, h, depth_infinite, native_pq, color_format);
        if (!s.context) {
            s.failed_cfg = FailedConfig{true, w, h, depth_infinite, native_pq, color_format};
            return skip(FSR4_FG_SKIP_REFUSED);
        }
        s.failed_cfg.valid = false;
        recreated = true;
    }

    Library& l = lib();
    const bool continuous = s.have_frame && sequence == s.last_sequence + 1 && blend && !f.reset && !recreated;
    // (frameID must increment by exactly 1 on consecutive frames; a jump signals discontinuity/reset)
    s.frame_id += continuous ? 1 : 2;
    const bool reset = !continuous;
    // (On !blend — first 3D frame or post-gap — continuous is false so reset is always true: dispatch FrameGeneration to
    // seed FFX color history immediately while returning 0 so the very next continuous frame interpolates with reset = false.)
    const bool generate = count == 1 && out_image != VK_NULL_HANDLE;
    const bool hudless_distinct = generate && hudless_color != VK_NULL_HANDLE && hudless_color != present_color;

    // 1. Mandatory per-frame ffxConfigure (standalone, no proxy swapchain)
    ffxConfigureDescFrameGeneration cfg{};
    cfg.header.type = FFX_API_CONFIGURE_DESC_TYPE_FRAMEGENERATION;
    cfg.swapChain = nullptr;
    cfg.presentCallback = nullptr;
    cfg.presentCallbackUserContext = nullptr;
    cfg.frameGenerationCallback = nullptr;
    cfg.frameGenerationCallbackUserContext = nullptr;
    cfg.frameGenerationEnabled = true;
    cfg.allowAsyncWorkloads = false;
    cfg.onlyPresentGenerated = false;
    cfg.flags = FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY;
    if (hudless_distinct)
        cfg.HUDLessColor = resource_2d(hudless_color, color_format, w, h, VK_IMAGE_USAGE_SAMPLED_BIT,
                                       FFX_API_RESOURCE_STATE_COMPUTE_READ);
    cfg.generationRect = {0, 0, (int32_t)w, (int32_t)h};
    cfg.frameID = s.frame_id;
    const ffxReturnCode_t rc = l.configure(&s.context->context, &cfg.header);
    if (rc != FFX_API_RETURN_OK) {
        logf("vk: AMD FSR 4 FG: ffxConfigure failed (%d)", (int)rc);
        if (++s.consecutive_failures >= 8) {
            s.refused = true;
            g_why.store(FSR4_FG_SKIP_REFUSED, std::memory_order_release);
        }
        return skip(FSR4_FG_SKIP_REFUSED);
    }

    // Transition external resources GENERAL -> SHADER_READ_ONLY_OPTIMAL (inputs) and barrier output in GENERAL
    constexpr VkImageLayout G = VK_IMAGE_LAYOUT_GENERAL, R = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    constexpr VkAccessFlags2 any = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    VkImageMemoryBarrier2 in_b[5];
    uint32_t in_n = 0;
    in_b[in_n++] = img_barrier(f.depth_image, VK_ACCESS_2_MEMORY_WRITE_BIT, VK_ACCESS_2_SHADER_READ_BIT, G, R);
    in_b[in_n++] = img_barrier(f.motion_image, VK_ACCESS_2_MEMORY_WRITE_BIT, VK_ACCESS_2_SHADER_READ_BIT, G, R);
    if (generate) in_b[in_n++] = img_barrier(present_color, VK_ACCESS_2_MEMORY_WRITE_BIT, VK_ACCESS_2_SHADER_READ_BIT, G, R);
    if (generate && hudless_distinct)
        in_b[in_n++] = img_barrier(hudless_color, VK_ACCESS_2_MEMORY_WRITE_BIT, VK_ACCESS_2_SHADER_READ_BIT, G, R);
    if (generate) in_b[in_n++] = img_barrier(out_image, any, any, G, G);
    emit_barriers(cmd, in_b, in_n);

    // 2. Mandatory ffxDispatchDescFrameGenerationPrepareV2 (with world-space camera basis for MLFI 4.0.2)
    ffxDispatchDescFrameGenerationPrepareV2 prep{};
    prep.header.type = FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION_PREPARE_V2;
    prep.frameID = s.frame_id;
    prep.flags = FFX_FRAMEGENERATION_FLAG_NO_SWAPCHAIN_CONTEXT_NOTIFY;
    prep.commandList = cmd;
    prep.renderSize = {f.width, f.height};
    prep.jitterOffset = {f.jitter[0], f.jitter[1]};
    prep.motionVectorScale = {1.0f, 1.0f};
    prep.frameTimeDelta = f.frame_ms > 0.0f ? f.frame_ms : 16.667f;
    prep.reset = reset;
    prep.cameraNear = f.camera.near_plane > 0.0f ? f.camera.near_plane : 0.1f;
    prep.cameraFar = depth_infinite ? FLT_MAX : f.camera.far_plane;
    prep.cameraFovAngleVertical = f.camera.fov_y > 0.0f ? f.camera.fov_y : 1.0f;
    prep.viewSpaceToMetersFactor = 1.0f;
    prep.depth = resource_2d(f.depth_image, VK_FORMAT_R32_SFLOAT, f.width, f.height, VK_IMAGE_USAGE_SAMPLED_BIT,
                             FFX_API_RESOURCE_STATE_COMPUTE_READ);
    prep.motionVectors = resource_2d(f.motion_image, VK_FORMAT_R16G16_SFLOAT, f.width, f.height, VK_IMAGE_USAGE_SAMPLED_BIT,
                                     FFX_API_RESOURCE_STATE_COMPUTE_READ);
    std::memcpy(prep.cameraPosition, f.basis.position, sizeof prep.cameraPosition);
    std::memcpy(prep.cameraUp, f.basis.up, sizeof prep.cameraUp);
    std::memcpy(prep.cameraRight, f.basis.right, sizeof prep.cameraRight);
    std::memcpy(prep.cameraForward, f.basis.forward, sizeof prep.cameraForward);

    ffxReturnCode_t rp = FFX_API_RETURN_OK;
    {
        GprofSpan timed(cmd, "fsr4_fg prepare");
        ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);
        rp = l.dispatch(&s.context->context, &prep.header);
        note_other_work();
    }

    // 3. ffxDispatchDescFrameGeneration (1 generated frame)
    ffxReturnCode_t rf = FFX_API_RETURN_OK;
    if (rp == FFX_API_RETURN_OK && generate) {
        ffxDispatchDescFrameGeneration disp{};
        disp.header.type = FFX_API_DISPATCH_DESC_TYPE_FRAMEGENERATION;
        disp.commandList = cmd;
        disp.presentColor = resource_2d(present_color, color_format, w, h, VK_IMAGE_USAGE_SAMPLED_BIT,
                                        FFX_API_RESOURCE_STATE_COMPUTE_READ);
        disp.outputs[0] = resource_2d(out_image, color_format, w, h,
                                      VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
                                      FFX_API_RESOURCE_STATE_UNORDERED_ACCESS);
        disp.numGeneratedFrames = 1;
        disp.reset = reset;
        disp.backbufferTransferFunction = native_pq ? FFX_API_BACKBUFFER_TRANSFER_FUNCTION_PQ
                                                    : FFX_API_BACKBUFFER_TRANSFER_FUNCTION_SRGB;
        disp.minMaxLuminance[0] = 0.0f;
        disp.minMaxLuminance[1] = max_luminance > 0.0f ? max_luminance : 1.0f;
        disp.generationRect = {0, 0, (int32_t)w, (int32_t)h};
        disp.frameID = s.frame_id;

        GprofSpan timed(cmd, "fsr4_fg generate");
        ::mkwvk::rec::boundary(::mkwvk::rec::B_DIRECT);
        rf = l.dispatch(&s.context->context, &disp.header);
        note_other_work();
    }

    // Restore layouts SHADER_READ_ONLY_OPTIMAL -> GENERAL
    VkImageMemoryBarrier2 out_b[5];
    uint32_t out_n = 0;
    out_b[out_n++] = img_barrier(f.depth_image, VK_ACCESS_2_SHADER_READ_BIT, any, R, G);
    out_b[out_n++] = img_barrier(f.motion_image, VK_ACCESS_2_SHADER_READ_BIT, any, R, G);
    if (generate) out_b[out_n++] = img_barrier(present_color, VK_ACCESS_2_SHADER_READ_BIT, any, R, G);
    if (generate && hudless_distinct) out_b[out_n++] = img_barrier(hudless_color, VK_ACCESS_2_SHADER_READ_BIT, any, R, G);
    if (generate) out_b[out_n++] = img_barrier(out_image, any, any, G, G);
    emit_barriers(cmd, out_b, out_n);

    if (rp != FFX_API_RETURN_OK || rf != FFX_API_RETURN_OK) {
        logf("vk: AMD FSR 4 FG: dispatch failed (prepare=%d, generate=%d)", (int)rp, (int)rf);
        s.have_frame = false;
        if (++s.consecutive_failures >= 8) {
            s.refused = true;
            g_why.store(FSR4_FG_SKIP_REFUSED, std::memory_order_release);
            logf("vk: AMD FSR 4 FG: refused after %d failures; falling back", s.consecutive_failures);
        }
        return skip(FSR4_FG_SKIP_REFUSED);
    }

    s.consecutive_failures = 0;
    s.last_sequence = sequence;
    // (Only mark color history valid when FrameGeneration actually received presentColor; on a reset dispatch, keep
    // have_frame = true so the next frame interpolates continuously, but return 0 so the un-interpolated frame is not shown)
    s.have_frame = generate;
    g_skip.store(FSR4_FG_SKIP_NONE, std::memory_order_relaxed);
    if (generate && (s.dispatches++ == 0 || (reset && s.told_resets < 20))) {
        if (reset) s.told_resets++;
        logf("vk: AMD FSR 4 FG: %ux%u (inputs %ux%u)%s", w, h, f.width, f.height, reset ? " (reset)" : "");
    }
    if (reset) return 0;
    return generate ? 1 : 0;
}

void fsr4_fg_idle() {
    State& s = st();
    std::lock_guard lk(s.mu);
    free_dead(s);
    if (!s.context) return;
    retire_context(s);
}

void fsr4_fg_let_go() {
    State& s = st();
    if (!s.closed.load(std::memory_order_acquire)) return;
    std::lock_guard lk(s.mu);
    if (s.context) retire_context(s);
    free_dead(s);
}

void fsr4_fg_close() {
    State& s = st();
    if (s.closed.exchange(true, std::memory_order_acq_rel)) return;
    const auto settled = [&s] {
        std::unique_lock lk(s.mu, std::try_to_lock);
        if (!lk.owns_lock()) return false;
        free_dead(s);
        return !s.context && s.dead.empty();
    };
    if (settled()) return;
    const auto started = std::chrono::steady_clock::now();
    auto last_progress = started;
    uint64_t last_done = vk_timeline_completed();
    for (;;) {
        std::this_thread::sleep_for(std::chrono::milliseconds(2));
        if (settled()) return;
        const auto now = std::chrono::steady_clock::now();
        const uint64_t done = vk_timeline_completed();
        if (done != last_done) {
            last_done = done;
            last_progress = now;
        }
        if (now - last_progress >= std::chrono::milliseconds(500)) break;
        if (now - started >= std::chrono::seconds(2)) break;
    }
    logf("vk: AMD FSR 4 FG: context still in flight at exit; leaving cleanup to process teardown");
}

#else

bool fsr4_fg_built() { return false; }
bool fsr4_fg_wanted() { return false; }
bool fsr4_fg_forced() { return false; }
int fsr4_fg_unavailable() { return FSR4_FG_SKIP_NOT_BUILT; }
int fsr4_fg_skip() { return FSR4_FG_SKIP_NOT_BUILT; }
int fsr4_fg_most() { return 0; }
void fsr4_fg_probe() {}
int fsr4_fg_frames(VkCommandBuffer, const fsr3_inputs::Frame&, VkImage, VkImage, uint32_t, uint32_t, VkFormat, int, VkImage,
                   bool, bool, float, uint64_t) {
    return 0;
}
void fsr4_fg_idle() {}
void fsr4_fg_let_go() {}
void fsr4_fg_close() {}

#endif

}  // namespace mkwvk
