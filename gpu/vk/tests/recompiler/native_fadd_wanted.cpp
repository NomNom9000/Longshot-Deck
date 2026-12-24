// Whether a float add to a storage buffer is the GPU's own OpAtomicFAddEXT (native_fadd_wanted, vk_main.cpp, over
// device_policy.h's list): unset, NVIDIA's driver, Intel's Windows driver on Meteor Lake and Arrow Lake (0x7Dxx) from
// 101.9175, Battlemage (0xE2xx) from 101.9154, Panther Lake (0xB0xx, issue 618's milky haze) from 101.9150, Lunar Lake
// (0x64xx) from 101.8991 and the Arc A-series (0x56xx, issues 2479 and 4008's device loss) from 101.9175, AMD's Windows
// driver on 0x1114 from 0x8001a0; set, RX_VK_NATIVE_FADD by #2042's rule on any driver.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include "check.h"
#include "gpu/vk/compat/longshot_env.h"
#include "device_policy.h"
using namespace mkwvk;
static_assert(VK_DRIVER_ID_AMD_PROPRIETARY == 1 && VK_DRIVER_ID_MESA_RADV == 3 && VK_DRIVER_ID_NVIDIA_PROPRIETARY == 4 &&
              VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS == 5 && VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA == 6 && VK_DRIVER_ID_MESA_NVK == 24);
#include "cut/native_fadd_wanted.inc"

TEST_CASE("the native float add is wanted on the drivers and GPUs it was run on, RX_VK_NATIVE_FADD over them") {
    constexpr VkDriverId AMD = VK_DRIVER_ID_AMD_PROPRIETARY, RADV = VK_DRIVER_ID_MESA_RADV, NV = VK_DRIVER_ID_NVIDIA_PROPRIETARY,
                         WIN = VK_DRIVER_ID_INTEL_PROPRIETARY_WINDOWS, MESA = VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA, NVK = VK_DRIVER_ID_MESA_NVK;
    constexpr uint32_t MEASURED = 101u << 14 | 9175, BMG_MEASURED = 101u << 14 | 9154, PTL = 0xB080, PTL_MEASURED = 101u << 14 | 9150,
                       LNL_MEASURED = 101u << 14 | 8991;
    constexpr uint32_t MTL = 0x7D55, ARL = 0x7D51, LNL = 0x64A0, IRIS_XE = 0x9A49, ARC_A770 = 0x56A0, ARC_A580 = 0x56A2, ARC_A380 = 0x56A5, ARC_A370M = 0x5693,
                       BMG = 0xE20B, BMG_B570 = 0xE20C;
    struct Case { const char* env; VkDriverId driver; uint32_t device, version; bool want; };
    std::vector<Case> cases = {
        {nullptr, NV, 0x2684, 0, true},
        {nullptr, WIN, MTL, MEASURED, true}, {nullptr, WIN, ARL, MEASURED + 100, true},
        {nullptr, WIN, MTL, 101u << 14 | 9174, false}, {nullptr, WIN, MTL, 101u << 14 | 6000, false},
        {nullptr, WIN, IRIS_XE, MEASURED, false},
        {nullptr, WIN, ARC_A770, MEASURED, true}, {nullptr, WIN, ARC_A770, MEASURED + 86, true},
        {nullptr, WIN, ARC_A580, MEASURED, true}, {nullptr, WIN, ARC_A380, MEASURED, true}, {nullptr, WIN, ARC_A370M, MEASURED, true},
        {nullptr, WIN, ARC_A770, MEASURED - 1, false}, {nullptr, MESA, ARC_A770, MEASURED, false},
        {"0", WIN, ARC_A770, MEASURED, false},
        {nullptr, WIN, BMG, BMG_MEASURED, true}, {nullptr, WIN, BMG_B570, MEASURED, true},
        {nullptr, WIN, BMG, 101u << 14 | 9153, false}, {nullptr, WIN, ARC_A770, BMG_MEASURED, false},
        {nullptr, MESA, BMG, BMG_MEASURED, false}, {"0", WIN, BMG, BMG_MEASURED, false},
        {nullptr, WIN, PTL, PTL_MEASURED, true}, {nullptr, WIN, 0xB0A0, MEASURED, true},
        {nullptr, WIN, PTL, PTL_MEASURED - 1, false}, {nullptr, WIN, MTL, PTL_MEASURED, false},
        {nullptr, MESA, PTL, PTL_MEASURED, false}, {"0", WIN, PTL, PTL_MEASURED, false},
        {nullptr, WIN, LNL, LNL_MEASURED, true}, {nullptr, WIN, 0x6420, MEASURED, true},
        {nullptr, WIN, LNL, LNL_MEASURED - 1, false}, {nullptr, WIN, MTL, LNL_MEASURED, false},
        {nullptr, WIN, PTL, LNL_MEASURED, false}, {nullptr, MESA, LNL, LNL_MEASURED, false}, {"0", WIN, LNL, LNL_MEASURED, false},
        {nullptr, AMD, 0x1114, 0x8001a0, true}, {nullptr, AMD, 0x1114, 0x80019f, false},
        {nullptr, AMD, 0x7550, 0x8001a0, false}, {"0", AMD, 0x1114, 0x8001a0, false},
        {"1", MESA, MTL, 0, true}, {"1", WIN, IRIS_XE, 0, true},
        {"0", RADV, 0, 0, false}, {"off", AMD, 0, 0, false}, {"0", WIN, MTL, MEASURED, false},
    };
    for (VkDriverId d : {AMD, RADV, MESA, NVK}) cases.push_back({nullptr, d, MTL, MEASURED, false});   // (the other drivers)
    for (const char* v : {"1", "on", "yes", "true", "2"})
        for (VkDriverId d : {RADV, NV}) cases.push_back({v, d, 0, 0, true});
    for (const char* v : {"1", "on"}) cases.push_back({v, AMD, 0, 0, true});
    for (const char* v : {"0", " 0 ", "off", "OFF", "false", "no", ""}) cases.push_back({v, NV, 0, 0, false});
    for (const Case& c : cases) {
        CAPTURE(c.env ? c.env : "(unset)"); CAPTURE(static_cast<int>(c.driver)); CAPTURE(c.device); CAPTURE(c.version);
        CHECK(native_fadd_wanted(c.env, c.driver, c.device, c.version, true) == c.want);
        if (!c.env && c.driver == AMD && c.device == 0x1114)   // (AMD's Linux proprietary driver: not by default)
            CHECK(!native_fadd_wanted(c.env, c.driver, c.device, c.version, false));
    }
}
