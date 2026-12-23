/* A fake game module for module.cpp: rt/a64.h's table with an image, a function, the marks and the
   callee, shaped by -D: FAKE_ABI (the table's), FAKE_BASE and FAKE_CTX_BIAS (a64_config.h's base and context bias),
   FAKE_INCOMPLETE, FAKE_NO_ENTRY. */
#include "a64.h"
#include <string.h>

#ifndef FAKE_ABI
#define FAKE_ABI A64_MODULE_ABI
#endif
#ifndef FAKE_BASE
#define FAKE_BASE A64_HOST_BASE
#endif
#ifndef FAKE_CTX_BIAS
#define FAKE_CTX_BIAS A64_CTX_BIAS
#endif
/* (the marks and their summary; an ABI-2 module's marks alone, as one built before the summary has them) */
static uint8_t dirty[FAKE_ABI == 2 ? A64_DIRTY_PAGES : A64_DIRTY_BYTES], gpu_pages[A64_DIRTY_PAGES / 8];
static _Thread_local uint64_t callee;
static void fn(A64CtxBiased *A64_NOESC c) { a64_ctx_unbias(c)->x[0] = 42; }
static A64Fn lookup(uint64_t a) { return a == 0x80001000 ? fn : NULL; }
static void icall(Ctx *A64_NOESC c, uint64_t t) { const A64Fn f = lookup(t); if (f) a64_enter(f, c); }
static uint64_t callee_get(void) { return callee; }
static void callee_set(uint64_t v) { callee = v; }
static const uint64_t inits[] = {0x80000010ULL};
static const char *const names[] = {"main"};
static const A64Image image = {.image_base = 0x80000000ULL, .image_end = 0x80100000ULL, .module_count = 1,
                               .module_init = inits, .module_name = names, .program_id = 0x0100ULL,
                               .main_build_id = "fakebuild", .main_base = 0x80004000ULL};
static const char *const location_names[] = {"a.place", 0};
static const uint64_t location_at[] = {0x80002000ULL};
__attribute__((unused)) static const char *const *locations(const uint64_t **at) { if (at) *at = location_at; return location_names; }
__attribute__((unused)) static const A64Module module = {
    .abi = FAKE_ABI, .size = sizeof(A64Module), .lookup = lookup, .icall = icall, .dirty = dirty, .gpu_pages = gpu_pages,
    .site_callee_get = callee_get, .site_callee_set = callee_set, .image = &image,
#ifndef FAKE_INCOMPLETE
    .locations = locations,
#endif
    .host_base = FAKE_BASE, .dirty_pages = A64_DIRTY_PAGES, .ctx_bias = FAKE_CTX_BIAS,
};
int fake_page_marked(void) { return dirty[3] == 1; }
#ifndef FAKE_NO_ENTRY
/* (as builder/rt/a64_module.c answers, built at its own ABI: its table for that ABI alone. A runtime that asked an older
   module for its ABI would get the table) */
const A64Module *ls_game_module(uint32_t abi) { return abi == FAKE_ABI ? &module : NULL; }
#endif
