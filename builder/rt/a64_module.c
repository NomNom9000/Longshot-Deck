/* The game module's one export: the table the runtime reads once when it loads the module (host/game_module.c). It
   names what the runtime needs of the lifted game: the lookup, an indirect call, the page marks and the GPU page
   bitmap, the replace sites' callee, the image's boot constants (gen/image.c) and the build's named locations
   (gen/locations.c). Linked into the game's one executable it is called directly; in a game module apart from the
   runtime it is the module's only export. */
#include "a64.h"

extern const A64Image a64_image;                                   /* gen/image.c */
const char *const *a64_locations_resolved(const uint64_t **at);   /* gen/locations.c */

#if defined(_WIN32) && defined(A64_GAME_MODULE)
#define A64_EXPORT __declspec(dllexport)
#else
#define A64_EXPORT __attribute__((visibility("default")))
#endif

static const A64Module module = {
    .abi = A64_MODULE_ABI,
    .size = sizeof(A64Module),
    .lookup = a64_lookup,
    .icall = a64_icall,
    .dirty = a64_dirty,
    .gpu_pages = a64_gpu_pages,
    .site_callee_get = a64_site_callee_get,
    .site_callee_set = a64_site_callee_set,
    .image = &a64_image,
    .locations = a64_locations_resolved,
    .host_base = A64_HOST_BASE,
    .dirty_pages = A64_DIRTY_PAGES,
    .ctx_bias = A64_CTX_BIAS,
};

A64_EXPORT const A64Module *ls_game_module(uint32_t abi) { return abi == A64_MODULE_ABI ? &module : NULL; }
