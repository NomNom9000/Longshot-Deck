#pragma once
// (longshot) The queue family that binds a guest pool imported as several dma-bufs (vk_memory.cpp import_dma_buf_pieces).
#include <vulkan/vulkan_core.h>
#include <cstdint>

namespace mkwvk {
/// The graphics family where it binds sparse memory; else another that does, for RADV before Mesa 25.1, which has a family for
/// sparse binding alone. The presents' own family (UINT32_MAX: none) only when no other does: a present may hold that queue's
/// lock for a refresh or longer, and the bind would wait for it with the replay's lock held. UINT32_MAX: no family does.
inline uint32_t dma_buf_sparse_family(const VkQueueFamilyProperties* families, uint32_t n, uint32_t graphics, uint32_t presents) {
    const auto binds = [&](uint32_t i) { return i < n && families[i].queueCount && (families[i].queueFlags & VK_QUEUE_SPARSE_BINDING_BIT); };
    if (binds(graphics)) return graphics;
    for (uint32_t i = 0; i < n; i++)
        if (i != presents && binds(i)) return i;
    return binds(presents) ? presents : UINT32_MAX;
}
} // namespace mkwvk
