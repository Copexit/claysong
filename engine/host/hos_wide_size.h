/* The widescreen picture's size, worked out the same way by host/hos_main.c (hos_wide_out, at the start) and by the Insert
   menu's Output and Render resolution rows (gpu/vk/vk_menu.cpp, the sizes they show): the Output resolution's height kept, the
   width at the screen's ratio (whole multiples of 8 pixels), then at most hos_wide_max_px() pixels with the shape kept
   (hos_wide_picture keeps an output that is already a valid size of that shape, such as 7680 x 2160).
   Header only, C and C++. */
#ifndef HOS_WIDE_SIZE_H
#define HOS_WIDE_SIZE_H

#include <math.h>
#include <stdint.h>
#include <stdlib.h>

/* The host and the menu accept the same custom output shapes and pixel budget. The budget is 7680 x 2160's
   pixels (a 32:9 monitor's native size, the 57-inch dual-4K picture). It was 5120 x 2880's: 7680 x 2160 is past
   that, so the menu dropped the mode and offered 6256 x 1760, the 32:9 shape scaled to 5120 x 2160's pixels.
   5120 x 2880 and every smaller accepted size still fit. 7680 x 4320 does not. */
static inline int hos_output_size_valid(uint32_t w, uint32_t h) {
#ifdef __ANDROID__
    return w >= 480 && h >= 320 && (uint64_t)w * h <= 7680ULL * 2160 &&
           (uint64_t)w * 10 >= (uint64_t)h * 8 && (uint64_t)w * 9 <= (uint64_t)h * 48;
#else
    return w >= 640 && h >= 360 && (uint64_t)w * h <= 7680ULL * 2160 &&
           (uint64_t)w * 4 >= (uint64_t)h * 5 && (uint64_t)w * 9 <= (uint64_t)h * 48;
#endif
}

/* The Output resolution when none is chosen (no output_res= setting, none for the run): the game's docked
   picture, 2560 x 1440 (its display size at the full graphics scale: host/nn_applet.c hos_output_parse), or the main screen's
   own size where that has fewer pixels (a Steam Deck's 1280 x 800, a 1080p monitor), so the game draws no more than the screen
   shows. That size keeps the screen's shape, on purpose: 2560 x 1080 (21:9) or 2256 x 1504 (3:2) starts at its own size,
   pixel for pixel, a picture of the monitor's shape (hos_output_own_shape), the shape the Aspect ratio row's default gives a
   16:9 size too; 1280 x 800 and 1920 x 1200 did so before. A screen not known (0 x 0), or of no size the game takes, gets
   2560 x 1440 too. host/nn_applet.c at boot and the Insert menu's first start (gpu/vk/vk_menu.cpp menu_init) take it alike,
   so the run and the menu agree with no restart. */
static inline void hos_output_default(uint32_t sw, uint32_t sh, uint32_t *w, uint32_t *h) {
    *w = 2560, *h = 1440;
    sw &= ~7u, sh &= ~7u;
    if ((uint64_t)sw * sh < 2560ULL * 1440 && hos_output_size_valid(sw, sh)) *w = sw, *h = sh;
}

/* An output size of a shape of its own: more than 1 % off 16:9 (16:10, 4:3, 21:9, 32:9...), as the Insert menu's Aspect ratio
   row offers them. The picture takes that shape (its cameras and HUD as at the monitor's shape), over HOS_ASPECT and the
   Aspect ratio's ultrawide=, which then only shape a 16:9 output. The same 1 % as host/hos_main.c's screen ratio. */
static inline int hos_output_own_shape(uint32_t w, uint32_t h) {
    if (!w || !h) return 0;
    const double r = (double)w / (double)h, game = 16.0 / 9.0;
    return r > game * 1.01 || r < game * 0.99;
}

/* The screen's ratio as the picture takes it: 5:4 to 48:9. */
static inline double hos_wide_clamp(double want) {
    const double surround = 48.0 / 9.0;
#ifdef __ANDROID__
    const double floor_r = 0.8;
#else
    const double floor_r = 5.0 / 4.0;
#endif
    /* Accept the rounded value commonly used for HOS_ASPECT. */
    return want >= surround - 0.0001 ? surround : want < floor_r ? floor_r : want;
}

/* The most pixels a widescreen picture takes: 5120 x 2160's (a 21:9 screen at the 4K output, native; 7680 x 1440, 48:9 at
   1440, has as many). The game's render targets come from a pool scaled with the picture's pixels (host/nn_applet.c
   hos_rt_pool_size): 915 MB for that, from the game's 305 MB for 2560 x 1440. It was 3840 x 2160's: a 32:9 screen at the 4K
   output made a 7680 x 2160 picture whose pool at the output's size ran out as Forest Village loaded (a null pointer, issue
   1031), and a pool for that whole picture, 1.4 GB, failed the game's own reservation at boot. HOS_WIDE_MAX_PX=<pixels>
   overrides it (3840 x 2160's, 8294400, as before). */
static inline double hos_wide_max_px(void) {
    const char *e = getenv("HOS_WIDE_MAX_PX");
    const double v = e ? atof(e) : 0.0;
    return v >= 640.0 * 360.0 ? v : 5120.0 * 2160.0;
}

/* The picture for an output height at ratio r (hos_wide_clamp's): *w x *h */
static inline void hos_wide_size(unsigned out_h, double r, double max_px, unsigned *w, unsigned *h) {
    unsigned oh = out_h, ow = (unsigned)(oh * r / 8 + 0.5) * 8;
    if ((double)ow * oh > max_px) {   /* (the shape kept) */
        /* At 48:9, 24 rows keep both dimensions aligned to 8 without changing the ratio. */
        const unsigned aligned_height = r == 48.0 / 9.0 ? 24 : 8;
        oh = (unsigned)(sqrt(max_px / r) / aligned_height) * aligned_height;
        ow = (unsigned)(oh * r / 8) * 8;
    }
    *w = ow, *h = oh;
}

/* The picture for an output of ow x oh drawn at ratio r (hos_wide_clamp's), at most max_px pixels (hos_wide_size).
   An output that is already that shape and a size the game accepts keeps its own pixels when that is more than
   max_px: 7680 x 2160, so a 32:9 monitor's native mode is not scaled to 6256 x 1760. Widening a smaller 16:9
   output (3840 x 2160 at 32:9 on a 5120 x 1440 screen) is a different shape from its output and stays on the
   5120 x 2160 budget. An explicit HOS_WIDE_MAX_PX is the budget for a native output too. */
static inline void hos_wide_picture(unsigned ow, unsigned oh, double r, double max_px, unsigned *w, unsigned *h) {
    const char *e = getenv("HOS_WIDE_MAX_PX");
    hos_wide_size(oh, r, max_px, w, h);
    if (e && atof(e) >= 640.0 * 360.0) return;
    if (!oh || !hos_output_size_valid(ow, oh)) return;
    const double got = (double)ow / (double)oh;
    const double off = got > r ? got / r - 1.0 : r / got - 1.0;
    if (off <= 0.02 && (uint64_t)ow * oh > (uint64_t)(*w) * (*h)) *w = ow, *h = oh;
}

#endif
