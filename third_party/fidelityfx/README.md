# AMD FSR API headers (FidelityFX SDK v2.4.0)

Unmodified MIT-licensed headers from AMD's FidelityFX SDK, tag `v2.4.0`
(<https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK>, `Kits/FidelityFX/api/include`,
`Kits/FidelityFX/upscalers/include` and `Kits/FidelityFX/framegeneration/include`). See `LICENSE.md`.

Only the headers are compiled in (`gpu/vk/vk_fsr4.cpp` and `gpu/vk/vk_fsr4_fg.cpp`, in a build with `LONGSHOT_FSR`).
AMD's signed `amd_fidelityfx_loader_vk.dll`, `amd_fidelityfx_upscaler_vk.dll` and `amd_fidelityfx_framegeneration_vk.dll`
(from `Kits/FidelityFX/signedbin` of the same release) are not vendored: they are loaded at run time, from
`RX_VK_FSR_DIR`, the executable's folder or the game folder, when AMD FSR 4 upscaling or frame generation is active.
