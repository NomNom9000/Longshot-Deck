/* nvn_gpu_write (host/nvn_native.c; cut) and the move it asks about (host/rx_backend.c; cut). The game's textures are
   initialised with their own storage as the packaged data (SetPackagedTextureData). That marks it as any write does, but for
   the texture the game's heap compaction moves on this thread, within its new place, while the renderer follows the move.
   Any other source is copied and marked, page run by page run of a virtual pool, and announced (hos_writing) before its first
   byte; memory that is not mapped answers 0. Not modelled: a virtual pool's lock, the marks themselves. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

enum { RUN = 64 };
static uint8_t mem[4 * RUN];
static const int map[4] = {0, 2, 1, -1};   /* (the GPU's runs in host memory: out of order, the last not mapped) */
static uint64_t nvn_gpu_contiguous(uint64_t gpu, uint64_t n) {
    if (gpu >= 4 * RUN || map[gpu / RUN] < 0) return 0;
    const uint64_t have = RUN - gpu % RUN;
    return have < n ? have : n;
}
static void *nvn_gpu_host(uint64_t gpu) { return mem + map[gpu / RUN] * RUN + gpu % RUN; }
static uint8_t was[sizeof mem], marked[4 * RUN], announced[4 * RUN];
static int early = 1;   /* (every write announced with none of its bytes there yet, and nothing else announced) */
static void hos_writing(const void *p, size_t n) {
    const size_t at = (size_t)((const uint8_t *)p - mem);
    early &= !memcmp(p, was + at, n);
    memset(announced + at, 1, n);
}
static void HOS_WRITTEN(const void *p, size_t n) { memset(marked + ((const uint8_t *)p - mem), 1, n); }
static int follows = 1, started = 1;
static int storage_moving(uint64_t src, uint64_t dst, uint64_t n, int to_work) { return (void)src, (void)dst, (void)to_work, follows && n; }
static struct { int (*nvn_storage_moving)(uint64_t, uint64_t, uint64_t, int); } the_vk = {storage_moving}, *vk = &the_vk;
#include "cut/nvn_storage_moving.inc"
#include "cut/nvn_gpu_write.inc"

static int bad;
#define CHECK(x) ((x) ? (void)0 : (void)(bad++, printf("line %d: %s\n", __LINE__, #x)))
static int marks(int from, int n) {
    int k = 0;
    early &= !memcmp(announced, marked, sizeof marked);
    for (int i = from; i < from + n; i++) k += marked[i];
    return k;
}
static void fresh(void) {
    for (int i = 0; i < (int)sizeof mem; i++) mem[i] = (uint8_t)i;
    memcpy(was, mem, sizeof mem), memset(marked, 0, sizeof marked), memset(announced, 0, sizeof announced);
}
int main(void) {
    uint8_t src[3 * RUN];
    memset(src, 0xAB, sizeof src);
    fresh();
    CHECK(nvn_gpu_write(8, mem + 8, 40) == 1);   /* its own storage, nothing moved: marked */
    CHECK(!memcmp(mem, was, sizeof mem) && marks(8, 40) == 40 && marks(0, sizeof mem) == 40);
    fresh(), hos_texture_storage_moving(999, 8, 48, 0);
    CHECK(nvn_gpu_write(8, mem + 8, 40) == 1);   /* the one moved there */
    CHECK(!memcmp(mem, was, sizeof mem) && !marks(0, sizeof mem));
    CHECK(nvn_gpu_write(16, mem + 16, 40) == 1 && !marks(0, sizeof mem));   /* (to the place's last byte) */
    CHECK(nvn_gpu_write(17, mem + 17, 40) == 1 && marks(17, 40) == 40);   /* (one past it) */
    fresh();
    CHECK(nvn_gpu_write(7, mem + 7, 40) == 1 && marks(7, 40) == 40);   /* (from before it) */
    fresh();
    CHECK(nvn_gpu_write(8, src, 40) == 1);   /* other memory */
    CHECK(!memcmp(mem + 8, src, 40) && marks(8, 40) == 40 && marks(0, sizeof mem) == 40);
    fresh();
    CHECK(nvn_gpu_write(0, src, 3 * RUN) == 1);   /* over three runs */
    CHECK(!memcmp(mem, src, sizeof src) && marks(0, sizeof mem) == 3 * RUN);
    fresh(), hos_texture_storage_moving(999, 0, 2 * RUN, 0);
    CHECK(nvn_gpu_write(0, mem, 2 * RUN) == 1);   /* the first run is its own place, the second is not */
    CHECK(marks(0, 2 * RUN) == 0 && marks(2 * RUN, RUN) == RUN && mem[2 * RUN] == RUN);
    CHECK(nvn_gpu_write(2 * RUN, src, 2 * RUN) == 0);   /* (the last run is not mapped) */
    fresh(), hos_texture_storage_moving(0, 0, 0, 0);
    CHECK(nvn_gpu_write(8, mem + 8, 40) == 1 && marks(8, 40) == 40);   /* the move is over */
    fresh(), follows = 0, hos_texture_storage_moving(999, 8, 48, 0);
    CHECK(nvn_gpu_write(8, mem + 8, 40) == 1);   /* a move the renderer does not follow (RX_VK_TEX_MOVES=0) */
    CHECK(!memcmp(mem, was, sizeof mem) && marks(8, 40) == 40 && marks(0, sizeof mem) == 40);
    CHECK(early);
    if (!bad) puts("nvn_gpu_write: only a moved texture's own storage is left unmarked");
    return bad != 0;
}
