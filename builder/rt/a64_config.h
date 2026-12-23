/* The lift ABI's fixed choices. The runtime (the host, built once in CI) and every lift's IR agree on them, so a game
   module made on a player's PC loads into any runtime of the same ABI id (docs/dev/reference/builder.md, "The runtime
   and the game module"). builder/crates/llvm's `abi` holds the same values: a lift asked for others is refused, and the
   ABI id hashes this file. Do not define these on the command line. */
#ifndef A64_CONFIG_H
#define A64_CONFIG_H
#define A64_HOST_BASE 0x100000000000ULL   /* where guest address 0 is */
#define A64_DIRTY_PAGES 0x8000000ULL   /* the page marks' table: a byte per 4 KB page */
#define A64_DIRTY_SUM_SHIFT 8   /* the marks' summary after them: a byte per 256 pages (rt/a64.h A64_DIRTY_SUM) */
#define A64_WRITE_TRACK 1   /* (stores mark their pages: always) */
#define A64_MARK_BITMAP 1   /* only stores whose first or last byte is on a GPU page mark */
#define A64_POLLING 1   /* back edges poll for an interrupt */
#define A64_CTX_BIAS 128   /* lifted functions take (uint8_t *)ctx + 128 so x[0..31] including SP fit in x86 disp8 */
#endif
