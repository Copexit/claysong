/* (issue 2274) The render targets' pool's room for the sun's larger shadow maps (host/nn_applet.c hos_rt_pool_size).

   Which size the sun's cascades take is the Shadows system mod's alone (game/mods/shadows/src/wide.rs): Highest is 4096
   at 16:9 and grows with a wider picture (4512 at 3440 x 1440, 5120 at 32:9), and HOS_SHADOW_RES=0 or =<texels> keeps
   3072 or forces a size. The pool asks it through the two functions below (game/crates/longshot-game, linked into the
   host; pure, so callable whenever the pool is sized) and keeps only what it does with the answer: how much memory a
   map takes over 3072's. Three layers of 4-byte depth: 3072 is 113 MB, 4096 201 MB, 4512 244 MB, 5120 315 MB. */
#ifndef HOS_SHADOW_RES_H
#define HOS_SHADOW_RES_H
#include <stdint.h>

#define HOS_SHADOW_RES_GAME 3072u   /* the game's highest: the pool's room is counted past it */

#ifdef __cplusplus
extern "C" {
#endif
/* HOS_SHADOW_RES's text (null when unset): -1 off, a size forced, or 0 (unset, or not understood). */
int game_shadow_res_switch(const char *text);
/* Highest's size for a picture w x h (0 x 0 for 16:9). */
uint32_t game_shadow_res_wide(uint32_t w, uint32_t h);
#ifdef __cplusplus
}
#endif

/* What a sun map of n texels a side takes over 3072's, rounded up to a MB: 0 for 3072 and less. */
static inline uint64_t hos_shadow_res_extra(uint32_t n) {
    if (n <= HOS_SHADOW_RES_GAME) return 0;
    const uint64_t more = (uint64_t)n * n * 12 - (uint64_t)HOS_SHADOW_RES_GAME * HOS_SHADOW_RES_GAME * 12;
    return (more + 0xfffff) & ~0xfffffULL;
}
#endif
