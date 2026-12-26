/* The lift ABI's fixed choices. The runtime (the host, built once in CI) and every lift's IR agree on them, so a game
   module made on a player's PC loads into any runtime of the same ABI id (docs/dev/reference/builder.md, "The runtime
   and the game module"). builder/crates/llvm's `abi` holds the same values: a lift asked for others is refused, and the
   ABI id hashes this file. Do not define these on the command line. */
#ifndef A64_CONFIG_H
#define A64_CONFIG_H
#ifdef __ANDROID__
#define A64_HOST_BASE 0x1000000000ULL   /* 64 GiB: fits 256 GiB guest window in Android's 39-bit VA space */
#define A64_DIRTY_PAGES 0x4000000ULL   /* 256 GiB / 4 KB = 64M pages */
#else
#define A64_HOST_BASE 0x1000000000ULL   /* Claysong Android target ABI: host builder and Android runtime must match */
#define A64_DIRTY_PAGES 0x4000000ULL
#endif
#define A64_WRITE_TRACK 1   /* (stores mark their pages: always) */
#define A64_MARK_BITMAP 1   /* only stores whose first or last byte is on a GPU page mark */
#define A64_POLLING 1   /* back edges poll for an interrupt */
/* The GPU page map as a byte per page, tested at a store's first byte alone (a build-time switch, off: the bitmap).
   A lift made with CLAYSONG_MARK_BYTEMAP=1 in the lifter's build environment writes 1 here into gen/rt; a runtime
   built from builder/rt for it takes -DA64_MARK_BYTEMAP=1 (the one choice that may come from the command line: a
   mismatch fails the linking, a64_gpu_bytemap undefined, or the load, A64_MODULE_ABI) */
#ifndef A64_MARK_BYTEMAP
#define A64_MARK_BYTEMAP 1   /* (default on, W281; CLAYSONG_MARK_BYTEMAP=0 lifts and -DA64_MARK_BYTEMAP=0 runtimes go back) */
#endif
#endif
