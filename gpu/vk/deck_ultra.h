// (longshot) Aggressive fixed profile for the Steam Deck LCD and OLED.
// Pure policy only: no Vulkan calls and no guest-memory reads.
#pragma once

#include "gpu_clock.h"
#include "scale_twelfth.h"
#include "upscaler_rows.h"

namespace mkwvk::deck_ultra {

struct Profile {
    bool active = false;
    int render_twelfth = 0;
    int upscaler = upscaler_rows::GAME;
    float world_lod_bias = 0.0f;
};

// The Steam Deck's RDNA2 APU is the only hardware this profile targets.
// It is deliberately narrower than "any handheld" and other AMD APUs.
inline bool active(bool integrated, gpu_clock::DeckVariant deck) {
    return integrated && deck != gpu_clock::kNotDeck;
}

inline Profile choose(bool integrated, gpu_clock::DeckVariant deck) {
    Profile p;
    p.active = active(integrated, deck);
    if (!p.active) return p;
    p.render_twelfth = 6;
    p.upscaler = upscaler_rows::SGSR2;
    p.world_lod_bias = 1.75f;
    return p;
}

} // namespace mkwvk::deck_ultra
