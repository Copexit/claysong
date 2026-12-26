// Live-switch registry for Claysong (ported from Upstream's HcFlag / hc_names / hc_set).
// Each flag is initialized once from its startup environment variable (identical behavior when unset)
// and read via a relaxed atomic load on the hot path. host/control.c updates flags live through
// the exported C symbols rx_vk_live_set / rx_vk_live_list (resolved via dlsym without touching MkwVkRenderer ABI).
#pragma once

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#ifdef __ANDROID__
#include <unistd.h>   // (sysconf: render_pin_default)
#endif

#ifndef CLAYSONG_ENV_H
#include "compat/claysong_env.h"
#endif

namespace mkwvk {

enum LiveFlag : int {
    LF_CPU_REC_SPIN_US = 0,
    LF_FB_BURST_MAX_STEPS,
    LF_W76_HW3_BURST,
    LF_HOIST_MESH_BURST,
    LF_W122_FB_BURST,
    LF_W122_CS_BARRIER_OPT,
    LF_W125_CM_MEMO_RELAX,
    LF_PHONE_MESH_SHADOW_SKIP,
    LF_PHONE_CUBEMAP_RATE,
    LF_PHONE_SAMPLER_OPT,
    LF_PHONE_SHADOW_SCALE,
    LF_RAM_EMERG_MB,
    LF_RAM_EMERG_KEEP,
    LF_RAM_EMERG_AGE,
    LF_PAN_DEFER_OCC_SSBO,
    LF_SGSR,
    LF_SGSR_PRESENT,
    LF_TEX_LOD_BIAS_CENTI,
    LF_ANISO_OVERRIDE,
    LF_PHONE_SHADOW_HALFRATE,
    LF_PHONE_SMALL_SHADOW_HALF_RATE,
    LF_FB_COMPACT_SLOTS,
    LF_NO_READBACK_WAIT,
    LF_PART_MIN,
    LF_PART_MAX,
    LF_PART_FIRST,
    LF_RECORDER_PIN,
    LF_DEPTH_BATCH,
    LF_W78_MDI_UNBLOCK,
    LF_W78_PRUNE_DEAD_DRAWS,
    LF_W78_HW1_PREFIX,
    LF_W97_ZPRE_TINYFS_MDI,
    LF_OCC_COALESCE,
    LF_COMPUTE_OVERLAP,
    LF_HOST_READ_NARROW,
    LF_REC_TIMELINE_WAIT,
    LF_FB_BIG_SLOTS,
    LF_W153_SKIP_EMPTY_SUBMIT,
    LF_W153_SMART_PART_SPLIT,
    LF_W154_SGSR_16X8,
    LF_PART_W_DISP,
    LF_PART_W_MESH,
    LF_PASS_AWARE_SPLIT,
    LF_W89_GLUE_CS_OVERLAP,
    LF_WAIT_GPU,
    LF_PRESENT_AFTER_SIGNAL,
    LF_W158_EV_CPU_WAKE,
    LF_W158_ZPRE_UNSPLIT,
    LF_W159_ZPRE_ALPHA_MDI,
    LF_W163_FAST_PRESENT_RCAS,
    LF_W164_COMPACT_BUDGET_MS,
    LF_W164_PLACE_BUDGET_MS,
    LF_W165_LOAD_PAGEOUT_NO_YIELD,
    LF_W167_DEPTH_MDI_UNBLOCK,
    LF_W168_PIPE_ZONE_EVICT,
    LF_W168_STREAM_CAP_MB,
    LF_ARRIVAL_BURST,
    LF_ARRIVAL_BURST_BUDGET_MB,
    LF_ARRIVAL_MAX_FRAME_MS,
    LF_ARRIVAL_HOLD,
    LF_TEX_MEMO_WIDE,
    LF_ADPF_TARGET_MS,
    LF_POLL_SETTLE,
    LF_PERF_HUD,
    LF_RECORD_OVERLAP,
    LF_CM_MISS_LOG,
    LF_CM_MEMO2,
    LF_DESC_CACHE,
    LF_HDR_DIRECT_PRESENT,
    LF_PQ_PRESENT_WIDE,
    LF_PQ_DECODE_LUT,
    LF_PQ_ROUNDTRIP_SKIP,
    LF_PICK_OP_MEMO,
    LF_ANSWER_FMT_MEMO,
    LF_ZONE_WARM,
    LF_LIGHT_CAP,
    LF_LIGHT_COUNT_STATS,
    LF_ASTC_ZERO_VOID,
    LF_PLAY_NO_PUT_OFF,
    LF_TL_CACHE,
    LF_MESH_CLIP_CULL,
    LF_RENDER_PIN,
    LF_RENDER_PIN_OTHERS,
    LF_MESHCONV_MERGE,
    LF_XFER_SITES,
    LF_TU_MEMSTORE,
    LF_TABLE_ANSWER_L1,
    LF_REC_TL_CACHE,
    LF_CHAIN_CENSUS,
    LF_CHAIN_MEMO,
    LF_PASS_TIDY,
    LF_FB_PRESCAN_EARLY,
    LF_FB_SLOT_FIRST,
    LF_DESC_STALE_EXACT,
    LF_DESC_MEMO_SGSR,
    LF_EXTRAS_SGSR_FAST,
    LF_EXTRAS_NOTE_SKIP,
    LF_PART_MERGE,
    LF_OCC_GPU_COND,
    LF_BOUNDARY,
    LF_BND_FIRST,
    LF_BND_FIRST_US,
    LF_G2_IDLE_PIPE_TRIM,
    LF_G2_FAST_SCAN,
    LF_G2_DESC_DELTA,
    LF_FB_WAVE_PAYLOAD,
    LF_G2_SHADOW_MEMO,
    LF_G2_SGSR_LDS,
    LF_G2_HDR_WIDE_FAST,
    LF_G2_CS_MEMO,
    LF_G2_OCC_POLL_COND,
    LF_G2_PAN_SMOOTH,
    LF_LOAD_FAST,
    LF_FRAME_DUMP_N,
    LF_P2_CENSUS,
    LF_P2_ZPRE_TRIM,
    LF_ZONE_WARM_FULL,
    LF_POST_ARRIVAL_UPLOAD_MS,
    LF_SLOW_CREATE_LOG_MS,
    LF_RETIRE_FLOOR,
    LF_P2_FOG_NEAR,
    LF_P2_CBUF_PCT,
    LF_P2_SHADOW_CULL,
    LF_P2_SHADOW_CENSUS,
    LF_P2_GAME_AA,
    LF_P2_SSAO_PAIRS,
    LF_P2_CONTACT_STEPS,
    LF_P2_OCC_SKIP,
    LF_P2_OCC_BOX,
    LF_P2_VRS,
    LF_P2_VRS_FOL,
    LF_P2_OCC_MIN,
    LF_P2_FROXEL_RES,
    LF_P2_FROXEL_RES_XY,
    LF_P2_SGSR_EDGE,
    LF_P2_OCC_GROUP,
    LF_P2_OCC_SYSMEM,
    LF_P2_PART_PX,
    LF_P2_PART_MAXPX,
    LF_P2_CS_RUN_NOSPLIT,
    LF_P2_CS_PACK2_NOBATCH,
    LF_P2_OCC_LAZY,
    LF_P2_TL_ONCE,
    LF_P2_OCC_MDI_SKIP,
    LF_P2_OCC_MDI_PRE,
    LF_P2_EQ_LE,
    LF_P2_MAT_CENSUS,
    LF_P2_ORDER_IDLE,
    LF_P2_HELPER_PIN,
    LF_P2_OCC_PRE_MDI,
    LF_PRESET_NON_EXACT,
    LF_P2_FROXEL_RATE,
    LF_P2_CUBE_SH_RATE,
    LF_P2_SIM512_RATE,
    LF_P2_BLOOM_PYRAMID_RATE,
    LF_P2_TEX_LOD_NONHUD,
    LF_P2_SHADOW_TINY_CULL,
    LF_P2_SHADOW_RATE,
    LF_P2_TURF_REACH,
    LF_P2_HALFRES_RATE,
    LF_P2_SSAO_RATE,
    LF_P2_TILE_MASK_RATE,
    LF_P2_SHADOW_MASK_RATE,
    LF_P2_MESH_ZPRE_SKIP,
    LF_P2_CUBE_DIRTY,
    LF_P2_MESH_AUX_SKIP,
    LF_P2_GPL_TRIM_FAST,
    LF_P2_GRASS_TASK_SCALE,
    LF_P2_VFX_INSTANCE_SCALE,
    LF_P2_MAIN_TINY_BLEND_CULL,
    LF_P2_INSTANCED_PROP_SCALE,
    LF_P2_SCUDO_DECAY_1S,
    LF_P2_SSAO_STEPS,
    LF_P2_SIM512_STEPS,
    LF_P2_FROXEL_STEPS,
    LF_P2_BLOOM_SKIP,
    LF_P2_SSAO_SKIP,
    LF_P2_SGSR_LITE,
    LF_P2_TREE_MASK_SKIP,
    LF_P2_POST_685A_26FE_SKIP,
    LF_P2_SCUDO_DEEP_TRIM,
    LF_P2_GRASS_COLLIDER_CAP,
    LF_P2_SHADOW_ALPHA_SKIP,
    LF_P2_SHADOW_SPLIT_SCALE,
    LF_P2_SAMPLER_SPATIAL,
    LF_P2_SIM512_HALF,
    LF_P2_CUBE_RES_HALF,
    LF_P2_BOOT_PIPE_REAP,
    LF_COUNT
};

inline const char* const live_flag_names[LF_COUNT] = {
    "RX_VK_CPU_REC_SPIN_US",
    "RX_VK_FB_BURST_MAX_STEPS",
    "RX_VK_W76_HW3_BURST",
    "RX_VK_HOIST_MESH_BURST",
    "RX_VK_W122_FB_BURST",
    "RX_VK_W122_CS_BARRIER_OPT",
    "RX_VK_W125_CM_MEMO_RELAX",
    "RX_VK_PHONE_MESH_SHADOW_SKIP",
    "RX_VK_PHONE_CUBEMAP_RATE",
    "RX_VK_PHONE_SAMPLER_OPT",
    "RX_VK_PHONE_SHADOW_SCALE",
    "RX_VK_RAM_EMERG_MB",
    "RX_VK_RAM_EMERG_KEEP",
    "RX_VK_RAM_EMERG_AGE",
    "RX_VK_PAN_DEFER_OCC_SSBO",
    "RX_VK_SGSR",
    "RX_VK_SGSR_PRESENT",
    "RX_VK_TEX_LOD_BIAS_CENTI",
    "RX_VK_ANISO_OVERRIDE",
    "RX_VK_PHONE_SHADOW_HALFRATE",
    "RX_VK_PHONE_SMALL_SHADOW_HALF_RATE",
    "RX_VK_FB_COMPACT_SLOTS",
    "RX_VK_NO_READBACK_WAIT",
    "RX" "_VK_PART_MIN",
    "RX" "_VK_PART_MAX",
    "RX" "_VK_PART_FIRST",
    "RX_VK_RECORDER_PIN",
    "RX_VK_DEPTH_BATCH",
    "RX_VK_W78_MDI_UNBLOCK",
    "RX_VK_W78_PRUNE_DEAD_DRAWS",
    "RX_VK_W78_HW1_PREFIX",
    "RX_VK_W97_ZPRE_TINYFS_MDI",
    "RX_VK_OCC_COALESCE",
    "RX_VK_COMPUTE_OVERLAP",
    "RX_VK_HOST_READ_NARROW",
    "RX_VK_REC_TIMELINE_WAIT",
    "RX_VK_FB_BIG_SLOTS",
    "RX_VK_W153_SKIP_EMPTY_SUBMIT",
    "RX_VK_W153_SMART_PART_SPLIT",
    "RX_VK_W154_SGSR_16X8",
    "RX_VK_PART_W_DISP",
    "RX_VK_PART_W_MESH",
    "RX_VK_PASS_AWARE_SPLIT",
    "RX_VK_W89_GLUE_CS_OVERLAP",
    "RX_VK_WAIT_GPU",
    "RX_VK_PRESENT_AFTER_SIGNAL",
    "RX_VK_W158_EV_CPU_WAKE",
    "RX_VK_W158_ZPRE_UNSPLIT",
    "RX_VK_W159_ZPRE_ALPHA_MDI",
    "RX_VK_W163_FAST_PRESENT_RCAS",
    "RX_VK_W164_COMPACT_BUDGET_MS",
    "RX_VK_W164_PLACE_BUDGET_MS",
    "RX_VK_W165_LOAD_PAGEOUT_NO_YIELD",
    "RX_VK_W167_DEPTH_MDI_UNBLOCK",
    "RX_VK_W168_PIPE_ZONE_EVICT",
    "RX_VK_W168_STREAM_CAP_MB",
    "RX_VK_ARRIVAL_BURST",
    "RX_VK_ARRIVAL_BURST_BUDGET_MB",
    "RX_VK_ARRIVAL_MAX_FRAME_MS",
    "RX_VK_ARRIVAL_HOLD",
    "RX_VK_TEX_MEMO_WIDE",
    "RX_VK_ADPF_TARGET_MS",
    "RX_VK_POLL_SETTLE",
    "RX_VK_PERF_HUD",
    "RX_VK_RECORD_OVERLAP",
    "RX_VK_CM_MISS_LOG",
    "RX_VK_CM_MEMO2",
    "RX_VK_DESC_CACHE",
    "RX_VK_HDR_DIRECT_PRESENT",
    "RX_VK_PQ_PRESENT_WIDE",
    "RX_VK_PQ_DECODE_LUT",
    "RX_VK_PQ_ROUNDTRIP_SKIP",
    "RX_VK_PICK_OP_MEMO",
    "RX_VK_ANSWER_FMT_MEMO",
    "RX_VK_ZONE_WARM",
    "RX_VK_LIGHT_CAP",
    "RX_VK_LIGHT_COUNT_STATS",
    "RX_VK_ASTC_ZERO_VOID",
    "RX_VK_PLAY_NO_PUT_OFF",
    "RX_VK_TL_CACHE",
    "RX_VK_MESH_CLIP_CULL",
    "RX_VK_RENDER_PIN",
    "RX_VK_RENDER_PIN_OTHERS",
    "RX_VK_MESHCONV_MERGE",
    "RX_VK_XFER_SITES",
    "RX_VK_TU_MEMSTORE",
    "RX_VK_TABLE_ANSWER_L1",
    "RX_VK_REC_TL_CACHE",
    "RX_VK_CHAIN_CENSUS",
    "RX_VK_CHAIN_MEMO",
    "RX_VK_PASS_TIDY",
    "RX_VK_FB_PRESCAN_EARLY",
    "RX_VK_FB_SLOT_FIRST",
    "RX_VK_DESC_STALE_EXACT",
    "RX_VK_DESC_MEMO_SGSR",
    "RX_VK_EXTRAS_SGSR_FAST",
    "RX_VK_EXTRAS_NOTE_SKIP",
    "RX_VK_PART_MERGE",
    "RX_VK_OCC_GPU_COND",
    "RX_VK_BOUNDARY",
    "RX_VK_BND_FIRST",
    "RX_VK_BND_FIRST_US",
    "RX_VK_G2_IDLE_PIPE_TRIM",
    "RX_VK_G2_FAST_SCAN",
    "RX_VK_G2_DESC_DELTA",
    "RX_VK_FB_WAVE_PAYLOAD",
    "RX_VK_G2_SHADOW_MEMO",
    "RX_VK_G2_SGSR_LDS",
    "RX_VK_G2_HDR_WIDE_FAST",
    "RX_VK_G2_CS_MEMO",
    "RX_VK_G2_OCC_POLL_COND",
    "RX_VK_G2_PAN_SMOOTH",
    "RX_VK_LOAD_FAST",
    "RX_VK_FRAME_DUMP_N",
    "RX_VK_P2_CENSUS",
    "RX_VK_P2_ZPRE_TRIM",
    "RX_VK_ZONE_WARM_FULL",
    "RX_VK_POST_ARRIVAL_UPLOAD_MS",
    "RX_VK_SLOW_CREATE_LOG_MS",
    "RX_VK_RETIRE_FLOOR",
    "RX_VK_P2_FOG_NEAR",
    "RX_VK_P2_CBUF_PCT",
    "RX_VK_P2_SHADOW_CULL",
    "RX_VK_P2_SHADOW_CENSUS",
    "RX_VK_P2_GAME_AA",
    "RX_VK_P2_SSAO_PAIRS",
    "RX_VK_P2_CONTACT_STEPS",
    "RX_VK_P2_OCC_SKIP",
    "RX_VK_P2_OCC_BOX",
    "RX_VK_P2_VRS",
    "RX_VK_P2_VRS_FOL",
    "RX_VK_P2_OCC_MIN",
    "RX_VK_P2_FROXEL_RES",
    "RX_VK_P2_FROXEL_RES_XY",
    "RX_VK_P2_SGSR_EDGE",
    "RX_VK_P2_OCC_GROUP",
    "RX_VK_P2_OCC_SYSMEM",
    "RX_VK_P2_PART_PX",
    "RX_VK_P2_PART_MAXPX",
    "RX_VK_P2_CS_RUN_NOSPLIT",
    "RX_VK_P2_CS_PACK2_NOBATCH",
    "RX_VK_P2_OCC_LAZY",
    "RX_VK_P2_TL_ONCE",
    "RX_VK_P2_OCC_MDI_SKIP",
    "RX_VK_P2_OCC_MDI_PRE",
    "RX_VK_P2_EQ_LE",
    "RX_VK_P2_MAT_CENSUS",
    "RX_VK_P2_ORDER_IDLE",
    "RX_VK_P2_HELPER_PIN",
    "RX_VK_P2_OCC_PRE_MDI",
    "RX_VK_PRESET_NON_EXACT",
    "RX_VK_P2_FROXEL_RATE",
    "RX_VK_P2_CUBE_SH_RATE",
    "RX_VK_P2_SIM512_RATE",
    "RX_VK_P2_BLOOM_PYRAMID_RATE",
    "RX_VK_P2_TEX_LOD_NONHUD",
    "RX_VK_P2_SHADOW_TINY_CULL",
    "RX_VK_P2_SHADOW_RATE",
    "RX_VK_P2_TURF_REACH",
    "RX_VK_P2_HALFRES_RATE",
    "RX_VK_P2_SSAO_RATE",
    "RX_VK_P2_TILE_MASK_RATE",
    "RX_VK_P2_SHADOW_MASK_RATE",
    "RX_VK_P2_MESH_ZPRE_SKIP",
    "RX_VK_P2_CUBE_DIRTY",
    "RX_VK_P2_MESH_AUX_SKIP",
    "RX_VK_P2_GPL_TRIM_FAST",
    "RX_VK_P2_GRASS_TASK_SCALE",
    "RX_VK_P2_VFX_INSTANCE_SCALE",
    "RX_VK_P2_MAIN_TINY_BLEND_CULL",
    "RX_VK_P2_INSTANCED_PROP_SCALE",
    "RX_VK_P2_SCUDO_DECAY_1S",
    "RX_VK_P2_SSAO_STEPS",
    "RX_VK_P2_SIM512_STEPS",
    "RX_VK_P2_FROXEL_STEPS",
    "RX_VK_P2_BLOOM_SKIP",
    "RX_VK_P2_SSAO_SKIP",
    "RX_VK_P2_SGSR_LITE",
    "RX_VK_P2_TREE_MASK_SKIP",
    "RX_VK_P2_POST_685A_26FE_SKIP",
    "RX_VK_P2_SCUDO_DEEP_TRIM",
    "RX_VK_P2_GRASS_COLLIDER_CAP",
    "RX_VK_P2_SHADOW_ALPHA_SKIP",
    "RX_VK_P2_SHADOW_SPLIT_SCALE",
    "RX_VK_P2_SAMPLER_SPATIAL",
    "RX_VK_P2_SIM512_HALF",
    "RX_VK_P2_CUBE_RES_HALF",
    "RX_VK_P2_BOOT_PIPE_REAP",
};

inline bool live_ascii_ieq(const char* a, const char* b) {
    if (!a || !b) return false;
    while (*a && *b) {
        char ca = *a++, cb = *b++;
        if (ca >= 'A' && ca <= 'Z') ca = (char)(ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z') cb = (char)(cb - 'A' + 'a');
        if (ca != cb) return false;
    }
    return *a == '\0' && *b == '\0';
}

// Startup preset selector: RX_VK_PRESET=optimized-lossy (old name phone-optimized-non-exact, kept as an alias) enables the
// "Optimized lossy" preset without touching CLAYSONG_SHADER_STAMP or any exact preset.
inline bool preset_non_exact_env() {
    const char* e = getenv("RX_VK_PRESET");
    return e && (live_ascii_ieq(e, "optimized-lossy") || live_ascii_ieq(e, "phone-optimized-non-exact"));
}

struct NonExactPresetEntry {
    LiveFlag flag;
    int exact_val;
    int non_exact_val;
};

// Phase 2 non-exact optimization flags. Each entry defaults to exact_val (0) on exact presets,
// defaults to non_exact_val when RX_VK_PRESET=optimized-lossy (or RX_VK_PRESET_NON_EXACT=1),
// is individually overridable via its own env var or rx_vk_live_set(), and flips as a group when
// RX_VK_PRESET_NON_EXACT is toggled live.
inline constexpr NonExactPresetEntry kNonExactPresetEntries[] = {
    { LF_PHONE_MESH_SHADOW_SKIP, 0, 1 },
    { LF_P2_CUBE_DIRTY,          0, 1 },
    { LF_P2_OCC_SKIP,            0, 8 },
    { LF_P2_OCC_GROUP,           0, 8 },
    { LF_P2_OCC_MIN,             0, 16 },
    { LF_P2_GAME_AA,             0, 1 },
    { LF_COUNT, 0, 0 },
};

inline std::atomic<int> live_flag_vals[LF_COUNT];
inline int live_flag_start[LF_COUNT];
inline std::atomic<bool> live_flag_inited{false};
inline std::once_flag live_flag_once;

inline bool live_env_android_default_on(const char* name) {
#ifdef __ANDROID__
    return env_on_or(name, 1);
#else
    return env_on_or(name, 0);
#endif
}

// (RX_VK_RENDER_PIN unset on Android) The mask of the single highest-capacity CPU, 0 when the top capacity is shared (8 Elite:
// two primes), there are fewer than 6 CPUs, or the top CPU is past the flag's 16-bit mask. *why gets the start-up line's text.
inline int render_pin_prime_mask(const long* cap, int n, char* why, size_t why_n) {
    if (n < 6) { snprintf(why, why_n, "off (%d CPUs, fewer than 6)", n); return 0; }
    int top = 0, ties = 0;
    for (int i = 1; i < n; i++) {
        if (cap[i] > cap[top]) { top = i; ties = 0; }
        else if (cap[i] == cap[top]) ties++;
    }
    if (cap[top] <= 0) { snprintf(why, why_n, "off (no CPU capacity readable)"); return 0; }
    if (ties) { snprintf(why, why_n, "off (%d CPUs share the top capacity %ld, no single prime core)", ties + 1, cap[top]); return 0; }
    if (top >= 16) { snprintf(why, why_n, "off (prime core cpu%d past the 16-bit mask)", top); return 0; }
    long second = 0;
    for (int i = 0; i < n; i++)
        if (i != top) second = std::max(second, cap[i]);
    snprintf(why, why_n, "cpu%d (capacity %ld of max %ld, next %ld, single prime core) -> mask %#x", top, cap[top], cap[top], second, 1u << top);
    return 1 << top;
}
inline char render_pin_default_note[192];   // (logged once by vk_replay.cpp render_pin_tick: the host's log is not up at flag init)
inline int render_pin_default() {
#ifdef __ANDROID__
    long cap[64] = {};
    const int n = std::min<long>(64, sysconf(_SC_NPROCESSORS_CONF));
    // (cpu_capacity on every CPU, else cpuinfo_max_freq on every CPU: one unit for the comparison)
    for (const char* leaf : {"cpu_capacity", "cpufreq/cpuinfo_max_freq"}) {
        bool all = n > 0;
        for (int i = 0; i < n; i++) {
            char path[96];
            snprintf(path, sizeof path, "/sys/devices/system/cpu/cpu%d/%s", i, leaf);
            FILE* f = fopen(path, "r");
            cap[i] = 0;
            if (!f || fscanf(f, "%ld", &cap[i]) != 1) all = false;
            if (f) fclose(f);
        }
        if (all) break;
    }
    return render_pin_prime_mask(cap, n, render_pin_default_note, sizeof render_pin_default_note);
#else
    snprintf(render_pin_default_note, sizeof render_pin_default_note, "off (not Android)");
    return 0;
#endif
}

inline int live_flag_clamp(int idx, int val) {
    switch (idx) {
    case LF_CPU_REC_SPIN_US:    return std::clamp(val, 0, 1000000);
    case LF_FB_BURST_MAX_STEPS: return std::clamp(val, 0, 131072);
    case LF_PHONE_CUBEMAP_RATE: return std::clamp(val, 0, 16);
    case LF_PHONE_SAMPLER_OPT:  return std::clamp(val, 0, 2);
    case LF_PHONE_SHADOW_SCALE: return std::clamp(val, 0, 2);
    case LF_RAM_EMERG_MB:       return std::clamp(val, 0, 16384);
    case LF_RAM_EMERG_KEEP:     return std::clamp(val, 0, 4096);
    case LF_RAM_EMERG_AGE:      return std::clamp(val, 0, 3600);
    case LF_SGSR:               return std::clamp(val, 0, 2);
    case LF_BOUNDARY:           return std::clamp(val, 0, 2);
    case LF_BND_FIRST:          return std::clamp(val, 0, 16384);
    case LF_BND_FIRST_US:       return std::clamp(val, 0, 1000000);
    case LF_G2_SHADOW_MEMO:     return std::clamp(val, 0, 2);
    case LF_LOAD_FAST:          return std::clamp(val, 0, 1);
    case LF_FRAME_DUMP_N:       return std::clamp(val, 0, 1024);
    case LF_PRESET_NON_EXACT:   return std::clamp(val, 0, 1);
    case LF_P2_FROXEL_RATE:     return std::clamp(val, 0, 4);
    case LF_P2_CUBE_SH_RATE:    return std::clamp(val, 0, 16);
    case LF_P2_SIM512_RATE:     return std::clamp(val, 0, 4);
    case LF_P2_BLOOM_PYRAMID_RATE: return std::clamp(val, 0, 2);
    case LF_P2_TEX_LOD_NONHUD:  return std::clamp(val, 0, 2);
    case LF_P2_SHADOW_TINY_CULL: return std::clamp(val, 0, 4096);
    case LF_P2_SHADOW_RATE:     return std::clamp(val, 0, 3);
    case LF_P2_TURF_REACH:      return std::clamp(val, 0, 100);
    case LF_P2_HALFRES_RATE:    return std::clamp(val, 0, 3);
    case LF_P2_SSAO_RATE:       return std::clamp(val, 0, 4);
    case LF_P2_TILE_MASK_RATE:  return std::clamp(val, 0, 4);
    case LF_P2_SHADOW_MASK_RATE: return std::clamp(val, 0, 4);
    case LF_P2_MESH_ZPRE_SKIP:  return std::clamp(val, 0, 1);
    case LF_P2_CUBE_DIRTY:      return std::clamp(val, 0, 1);
    case LF_P2_MESH_AUX_SKIP:   return std::clamp(val, 0, 7);
    case LF_P2_GPL_TRIM_FAST:   return std::clamp(val, 0, 1);
    case LF_P2_GRASS_TASK_SCALE: return std::clamp(val, 0, 100);
    case LF_P2_VFX_INSTANCE_SCALE: return std::clamp(val, 0, 100);
    case LF_P2_MAIN_TINY_BLEND_CULL: return std::clamp(val, 0, 1024);
    case LF_P2_INSTANCED_PROP_SCALE: return std::clamp(val, 0, 100);
    case LF_P2_SCUDO_DECAY_1S: return std::clamp(val, 0, 1);
    case LF_P2_SSAO_STEPS:     return std::clamp(val, 0, 100);
    case LF_P2_SIM512_STEPS:   return std::clamp(val, 0, 100);
    case LF_P2_FROXEL_STEPS:   return std::clamp(val, 0, 100);
    case LF_P2_BLOOM_SKIP:     return std::clamp(val, 0, 2);
    case LF_P2_SSAO_SKIP:      return std::clamp(val, 0, 3);
    case LF_P2_SGSR_LITE:      return std::clamp(val, 0, 2);
    case LF_P2_TREE_MASK_SKIP: return val ? 1 : 0;
    case LF_P2_POST_685A_26FE_SKIP: return std::clamp(val, 0, 3);
    case LF_P2_SCUDO_DEEP_TRIM: return std::clamp(val, 0, 1);
    case LF_P2_GRASS_COLLIDER_CAP: return std::clamp(val, 0, 2);
    case LF_P2_SHADOW_ALPHA_SKIP:  return std::clamp(val, 0, 2);
    case LF_P2_SHADOW_SPLIT_SCALE: return std::clamp(val, 0, 99);
    case LF_P2_SAMPLER_SPATIAL:    return std::clamp(val, 0, 3);
    case LF_P2_SIM512_HALF:        return val ? 1 : 0;
    case LF_P2_CUBE_RES_HALF:      return val ? 1 : 0;
    case LF_P2_BOOT_PIPE_REAP:     return val ? 1 : 0;
    case LF_FB_WAVE_PAYLOAD:    return std::clamp(val, 0, 2);
    case LF_SGSR_PRESENT:       return std::clamp(val, 0, 1);
    case LF_TEX_LOD_BIAS_CENTI: return std::clamp(val, -300, 100);
    case LF_ANISO_OVERRIDE:     return std::clamp(val, -1, 16);
    case LF_PHONE_SHADOW_HALFRATE: return std::clamp(val, 0, 3);
    case LF_PHONE_SMALL_SHADOW_HALF_RATE: return std::clamp(val, 0, 1);
    case LF_FB_COMPACT_SLOTS:   return std::clamp(val, 16, 48);
    case LF_FB_BIG_SLOTS:       return std::clamp(val, 0, 8);
    case LF_W153_SKIP_EMPTY_SUBMIT: return std::clamp(val, 0, 1);
    case LF_W153_SMART_PART_SPLIT:  return std::clamp(val, 0, 3);
    case LF_W154_SGSR_16X8:         return std::clamp(val, 0, 1);
    case LF_PART_W_DISP:            return std::clamp(val, 1, 64);
    case LF_PART_W_MESH:            return std::clamp(val, 1, 64);
    case LF_PASS_AWARE_SPLIT:       return std::clamp(val, 0, 1);
    case LF_W89_GLUE_CS_OVERLAP:    return std::clamp(val, 0, 1);
    case LF_WAIT_GPU:               return std::clamp(val, 0, 4);
    case LF_PRESENT_AFTER_SIGNAL:   return std::clamp(val, 0, 1);
    case LF_W158_EV_CPU_WAKE:       return std::clamp(val, 0, 1);
    case LF_W158_ZPRE_UNSPLIT:      return std::clamp(val, 0, 1);
    case LF_W159_ZPRE_ALPHA_MDI:    return std::clamp(val, 0, 2);
    case LF_W163_FAST_PRESENT_RCAS: return std::clamp(val, 0, 2);
    case LF_W164_COMPACT_BUDGET_MS: return std::clamp(val, 0, 100);
    case LF_W164_PLACE_BUDGET_MS:   return std::clamp(val, 0, 100);
    case LF_W165_LOAD_PAGEOUT_NO_YIELD: return std::clamp(val, 0, 1);
    case LF_W167_DEPTH_MDI_UNBLOCK: return std::clamp(val, 0, 1);
    case LF_W168_PIPE_ZONE_EVICT:   return std::clamp(val, 0, 1);
    case LF_W168_STREAM_CAP_MB:     return std::clamp(val, 0, 2048);
    case LF_ARRIVAL_BURST:          return std::clamp(val, 0, 60);
    case LF_ARRIVAL_BURST_BUDGET_MB: return std::clamp(val, 0, 4096);
    case LF_ARRIVAL_MAX_FRAME_MS:   return std::clamp(val, 1, 2000);
    case LF_ARRIVAL_HOLD:           return std::clamp(val, 0, 3);
    case LF_TEX_MEMO_WIDE:          return std::clamp(val, 0, 1);
    case LF_CM_MEMO2:               return std::clamp(val, 0, 1);
    case LF_DESC_CACHE:             return std::clamp(val, 0, 1);
    case LF_HDR_DIRECT_PRESENT:     return std::clamp(val, 0, 1);
    case LF_PQ_PRESENT_WIDE:        return std::clamp(val, 0, 1);
    case LF_PQ_DECODE_LUT:          return std::clamp(val, 0, 1);
    case LF_PQ_ROUNDTRIP_SKIP:      return std::clamp(val, 0, 1);
    case LF_PICK_OP_MEMO:           return std::clamp(val, 0, 1);
    case LF_ANSWER_FMT_MEMO:        return std::clamp(val, 0, 1);
    case LF_LIGHT_CAP:              return std::clamp(val, 0, 64);
    case LF_P2_ZPRE_TRIM:           return std::clamp(val, 0, 1 << 20);
    case LF_RETIRE_FLOOR: return std::clamp(val, 0, 36000);
    case LF_P2_FOG_NEAR: return std::clamp(val, 0, 2000);
    case LF_P2_CBUF_PCT: return std::clamp(val, 0, 1000);
    case LF_P2_SHADOW_CULL: return std::clamp(val, 0, 4);
    case LF_P2_SHADOW_CENSUS: return std::clamp(val, 0, 1);
    case LF_P2_GAME_AA: return std::clamp(val, 0, 2);
    case LF_P2_SSAO_PAIRS: return std::clamp(val, 0, 64);
    case LF_P2_CONTACT_STEPS: return std::clamp(val, 0, 256);
    case LF_P2_OCC_SKIP: return val < 2 ? 0 : std::min(val, 64);
    case LF_P2_OCC_BOX: return val < 2 ? 0 : std::min(val, 64);
    case LF_P2_VRS: case LF_P2_VRS_FOL: return std::clamp(val, 0, 3);
    case LF_P2_OCC_MIN: return std::clamp(val, 0, 4096);
    case LF_P2_FROXEL_RES: case LF_P2_FROXEL_RES_XY: return val <= 0 || val >= 100 ? 0 : std::max(val, 10);
    case LF_P2_SGSR_EDGE: return std::clamp(val, 0, 255);
    case LF_P2_OCC_GROUP: return val < 2 ? 0 : std::min(val, 64);
    case LF_P2_OCC_SYSMEM: return std::clamp(val, 0, 4096);
    case LF_P2_OCC_MDI_SKIP: return val < 2 ? 0 : std::min(val, 64);
    case LF_P2_OCC_MDI_PRE: return std::clamp(val, 0, 1);
    case LF_P2_OCC_PRE_MDI: return std::clamp(val, 0, 1);
    case LF_P2_PART_PX: case LF_P2_PART_MAXPX: return std::clamp(val, 0, 4096);
    case LF_P2_CS_RUN_NOSPLIT: return std::clamp(val, 0, 1024);
    case LF_P2_CS_PACK2_NOBATCH: return std::clamp(val, 0, 1);
    case LF_P2_OCC_LAZY: case LF_P2_TL_ONCE: return std::clamp(val, 0, 1);
    case LF_P2_EQ_LE: case LF_P2_MAT_CENSUS: return std::clamp(val, 0, 1);
    case LF_P2_ORDER_IDLE: return std::clamp(val, 0, 1);
    case LF_P2_HELPER_PIN: return std::clamp(val, 0, 0xFFFF);
    case LF_SLOW_CREATE_LOG_MS: return std::clamp(val, 0, 10000);
    case LF_POST_ARRIVAL_UPLOAD_MS: return std::clamp(val, 0, 60000);
    case LF_ZONE_WARM_FULL: return std::clamp(val, 0, 1);
    case LF_ASTC_ZERO_VOID:         return std::clamp(val, 0, 1);
    case LF_PLAY_NO_PUT_OFF:        return std::clamp(val, 0, 1);
    case LF_TL_CACHE:               return std::clamp(val, 0, 1);
    case LF_MESH_CLIP_CULL:         return std::clamp(val, 0, 2);
    case LF_RENDER_PIN:             return std::clamp(val, 0, 0xFFFF);   // (a CPU mask, hex on the env: vk_replay.cpp render_pin_tick)
    case LF_RENDER_PIN_OTHERS:      return std::clamp(val, 0, 1);
    case LF_MESHCONV_MERGE:         return std::clamp(val, 0, 1);
    case LF_XFER_SITES:             return std::clamp(val, 0, 1);
    case LF_TU_MEMSTORE:            return std::clamp(val, -1, 1);
    case LF_TABLE_ANSWER_L1:        return std::clamp(val, 0, 2);
    case LF_REC_TL_CACHE:           return std::clamp(val, 0, 1);
    case LF_FB_PRESCAN_EARLY:       return std::clamp(val, 0, 1);
    case LF_FB_SLOT_FIRST:          return std::clamp(val, 0, 1);
    case LF_DESC_STALE_EXACT:       return std::clamp(val, 0, 1);
    case LF_DESC_MEMO_SGSR:         return std::clamp(val, 0, 1);
    case LF_EXTRAS_SGSR_FAST:       return std::clamp(val, 0, 1);
    case LF_EXTRAS_NOTE_SKIP:       return std::clamp(val, 0, 1);
    case LF_PART_MERGE:             return std::clamp(val, 0, 16);
    case LF_CHAIN_CENSUS:           return std::clamp(val, 0, 1);
    case LF_CHAIN_MEMO:             return std::clamp(val, 0, 2);
    case LF_PASS_TIDY:              return std::clamp(val, 0, 1);
    case LF_G2_IDLE_PIPE_TRIM:      return std::clamp(val, 0, 1);
    case LF_G2_FAST_SCAN:           return std::clamp(val, 0, 1);
    case LF_G2_DESC_DELTA:          return std::clamp(val, 0, 1);
    case LF_G2_HDR_WIDE_FAST:       return std::clamp(val, 0, 1);
    case LF_G2_CS_MEMO:             return std::clamp(val, 0, 2);
    case LF_ADPF_TARGET_MS:         return std::clamp(val, 0, 100);
    case LF_PERF_HUD:               return std::clamp(val, 0, 2);
    case LF_NO_READBACK_WAIT:   return std::clamp(val, 0, 1);
    case LF_PART_MIN:           return std::clamp(val, -1, 16384);
    case LF_PART_MAX:           return std::clamp(val, -1, 32768);
    case LF_PART_FIRST:         return std::clamp(val, -1, 16384);
    case LF_RECORDER_PIN:       return val > 0 ? (val & 0x7FFFFFFF) : 0;
    default:                    return val != 0 ? 1 : 0;
    }
}

// Helper for individual Phase 2 non-exact flags inside live_flag_default_env():
// explicit env var always wins; otherwise follows LF_PRESET_NON_EXACT (which is initialized first).
inline int non_exact_flag_default(LiveFlag f, int exact_val, int non_exact_val) {
    const char* e = getenv(live_flag_names[f]);
    if (e && *e) return live_flag_clamp(f, atoi(e));
    return live_flag_vals[LF_PRESET_NON_EXACT].load(std::memory_order_relaxed) ? non_exact_val : exact_val;
}

inline int live_flag_default_env(int idx) {
    switch (idx) {
    case LF_CPU_REC_SPIN_US: {
        if (const char* sp = getenv("RX_VK_CPU_REC_SPIN_US"); sp && *sp)
            return live_flag_clamp(idx, atoi(sp));
        if (const char* s = getenv("RX_VK_RECORDER_SPIN_US"); s && *s)
            return live_flag_clamp(idx, atoi(s));
        return 10;
    }
    case LF_FB_BURST_MAX_STEPS: {
        if (const char* e = getenv("RX_VK_FB_BURST_MAX_STEPS"); e && *e)
            return live_flag_clamp(idx, atoi(e));
        return env_on("RX_VK_W97_FALLBACK_MEGA_BURST") ? 65536 : 32768;
    }
    case LF_W76_HW3_BURST:
        return live_env_android_default_on("RX_VK_W76_HW3_BURST") ? 1 : 0;
    case LF_HOIST_MESH_BURST: {
        const char* e = getenv("RX_VK_HOIST_MESH_BURST");
        return e ? (atoi(e) != 0 ? 1 : 0) : 1;
    }
    case LF_W122_FB_BURST:
        return live_env_android_default_on("RX_VK_W122_FB_BURST") ? 1 : 0;
    case LF_W122_CS_BARRIER_OPT:
        return env_on("RX_VK_W122_CS_BARRIER_OPT") ? 1 : 0;
    case LF_W125_CM_MEMO_RELAX:
        return live_env_android_default_on("RX_VK_W125_CM_MEMO_RELAX") ? 1 : 0;
    case LF_PHONE_MESH_SHADOW_SKIP:
        return non_exact_flag_default(LF_PHONE_MESH_SHADOW_SKIP, 0, 1);
    case LF_PHONE_CUBEMAP_RATE: {
        const char* e = getenv("RX_VK_PHONE_CUBEMAP_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PHONE_SAMPLER_OPT: {
        const char* e = getenv("RX_VK_PHONE_SAMPLER_OPT");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PHONE_SHADOW_SCALE: {
        const char* e = getenv("RX_VK_PHONE_SHADOW_SCALE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_RAM_EMERG_MB: {
        const char* e = getenv("RX_VK_RAM_EMERG_MB");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_RAM_EMERG_KEEP: {
        const char* e = getenv("RX_VK_RAM_EMERG_KEEP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_RAM_EMERG_AGE: {
        const char* e = getenv("RX_VK_RAM_EMERG_AGE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PAN_DEFER_OCC_SSBO:
        return env_on("RX_VK_PAN_DEFER_OCC_SSBO") ? 1 : 0;
    case LF_SGSR: {
        const char* e = getenv("RX_VK_SGSR");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 1;
    }
    case LF_SGSR_PRESENT:
        return env_on("RX_VK_SGSR_PRESENT") ? 1 : 0;
    case LF_TEX_LOD_BIAS_CENTI: {
        const char* e = getenv("RX_VK_TEX_LOD_BIAS_CENTI");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_ANISO_OVERRIDE: {
        const char* e = getenv("RX_VK_ANISO_OVERRIDE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : -1;
    }
    case LF_PHONE_SHADOW_HALFRATE: {
        const char* e = getenv("RX_VK_PHONE_SHADOW_HALFRATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PHONE_SMALL_SHADOW_HALF_RATE:
        return env_on("RX_VK_PHONE_SMALL_SHADOW_HALF_RATE") ? 1 : 0;
    case LF_FB_COMPACT_SLOTS: {
        const char* e = getenv("RX_VK_FB_COMPACT_SLOTS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 16;
    }
    case LF_NO_READBACK_WAIT:
        return env_on("RX_VK_NO_READBACK_WAIT") ? 1 : 0;
    case LF_PART_MIN:
    case LF_PART_MAX:
    case LF_PART_FIRST:
        return -1;
    case LF_RECORDER_PIN:
        return 0;
    case LF_DEPTH_BATCH:
        return live_env_android_default_on("RX_VK_DEPTH_BATCH") ? 1 : 0;
    case LF_W78_MDI_UNBLOCK:
        return live_env_android_default_on("RX_VK_W78_MDI_UNBLOCK") ? 1 : 0;
    case LF_W78_PRUNE_DEAD_DRAWS:
        return live_env_android_default_on("RX_VK_W78_PRUNE_DEAD_DRAWS") ? 1 : 0;
    case LF_W78_HW1_PREFIX:
        return live_env_android_default_on("RX_VK_W78_HW1_PREFIX") ? 1 : 0;
    case LF_W97_ZPRE_TINYFS_MDI:
        return env_on("RX_VK_W97_ZPRE_TINYFS_MDI") ? 1 : 0;
    case LF_OCC_COALESCE:
        return live_env_android_default_on("RX_VK_OCC_COALESCE") ? 1 : 0;
    case LF_COMPUTE_OVERLAP:
        return live_env_android_default_on("RX_VK_COMPUTE_OVERLAP") ? 1 : 0;
    case LF_HOST_READ_NARROW:
        return live_env_android_default_on("RX_VK_HOST_READ_NARROW") ? 1 : 0;
    case LF_REC_TIMELINE_WAIT:
        return live_env_android_default_on("RX_VK_REC_TIMELINE_WAIT") ? 1 : 0;
    case LF_FB_BIG_SLOTS: {
        const char* e = getenv("RX_VK_FB_BIG_SLOTS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_W153_SKIP_EMPTY_SUBMIT:
        return env_on("RX_VK_W153_SKIP_EMPTY_SUBMIT") ? 1 : 0;
    case LF_W153_SMART_PART_SPLIT: {
        const char* e = getenv("RX_VK_W153_SMART_PART_SPLIT");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_W154_SGSR_16X8:
        return env_on("RX_VK_W154_SGSR_16X8") ? 1 : 0;
    case LF_PART_W_DISP: {
        const char* e = getenv("RX_VK_PART_W_DISP");
        if (e && *e) return live_flag_clamp(idx, atoi(e));
        return env_on("RX_VK_W89_GLUE_CS_OVERLAP") ? 6 : 16;
    }
    case LF_PART_W_MESH: {
        const char* e = getenv("RX_VK_PART_W_MESH");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 8;
    }
    case LF_PASS_AWARE_SPLIT: {
        const char* e = getenv("RX_VK_PASS_AWARE_SPLIT");
        return (!e || atoi(e) != 0) ? 1 : 0;
    }
    case LF_W89_GLUE_CS_OVERLAP:
        return env_on("RX_VK_W89_GLUE_CS_OVERLAP") ? 1 : 0;
    case LF_WAIT_GPU: {
        const char* e = getenv("RX_VK_WAIT_GPU");
        if (!e || !*e) return 0;
        const long count = std::strtol(e, nullptr, 10);
        return (int)std::clamp<long>(count, 0, 4);
    }
    case LF_PRESENT_AFTER_SIGNAL:
        return env_on_or("RX_VK_PRESENT_AFTER_SIGNAL", true) ? 1 : 0;
    case LF_W158_EV_CPU_WAKE:
        return env_on("RX_VK_W158_EV_CPU_WAKE") ? 1 : 0;
    case LF_W158_ZPRE_UNSPLIT:
        return env_on("RX_VK_W158_ZPRE_UNSPLIT") ? 1 : 0;
    case LF_W159_ZPRE_ALPHA_MDI: {
        const char* e = getenv("RX_VK_W159_ZPRE_ALPHA_MDI");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_W163_FAST_PRESENT_RCAS: {
        const char* e = getenv("RX_VK_W163_FAST_PRESENT_RCAS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_W164_COMPACT_BUDGET_MS: {
        const char* e = getenv("RX_VK_W164_COMPACT_BUDGET_MS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_W164_PLACE_BUDGET_MS: {
        const char* e = getenv("RX_VK_W164_PLACE_BUDGET_MS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_W165_LOAD_PAGEOUT_NO_YIELD:
        return env_on("RX_VK_W165_LOAD_PAGEOUT_NO_YIELD") ? 1 : 0;
    case LF_W167_DEPTH_MDI_UNBLOCK:
        return env_on("RX_VK_W167_DEPTH_MDI_UNBLOCK") ? 1 : 0;
    case LF_W168_PIPE_ZONE_EVICT:
        return env_on("RX_VK_W168_PIPE_ZONE_EVICT") ? 1 : 0;
    case LF_W168_STREAM_CAP_MB: {
        const char* e = getenv("RX_VK_W168_STREAM_CAP_MB");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_ARRIVAL_BURST: {   // (seconds after a zone's world is back that the upload budget stays lifted; 0 off)
        const char* e = getenv("RX_VK_ARRIVAL_BURST");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_ARRIVAL_BURST_BUDGET_MB: {   // (a frame's upload MB during the burst in play; 0 unbounded. Loading frames: none)
        const char* e = getenv("RX_VK_ARRIVAL_BURST_BUDGET_MB");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_ARRIVAL_MAX_FRAME_MS: {   // (a frame's upload time during the burst, the stall cap)
        const char* e = getenv("RX_VK_ARRIVAL_MAX_FRAME_MS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 250;
    }
    case LF_ARRIVAL_HOLD: {   // (1: after a zone load the window stays black until the zone is ready, texture_arrival_frame; 0 off.
                              // RX_VK_ARRIVAL_HOLD_MAX_MS and _FRAMES tune it. 2: black while the game re-writes the textures
                              // drawn: RX_VK_ARRIVAL_HOLD_REWRITE_KB, _REWRITE_FRAMES, _REWRITE_MAX_MS. 3: black from the world's
                              // first frame until no texture is drawn for the first time since the load: _FIRSTDRAW_QUIET,
                              // _FIRSTDRAW_MIN_KB, _FIRSTDRAW_MAX_MS)
        const char* e = getenv("RX_VK_ARRIVAL_HOLD");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_TEX_MEMO_WIDE:   // (texture_get's memo: 1024 slots, every key bit hashed, instead of 128 slots keyed on gpu bits 17-22)
        return env_on("RX_VK_TEX_MEMO_WIDE") ? 1 : 0;
    case LF_ADPF_TARGET_MS: {   // (the presenting thread's performance hint target, ms a frame; 0 off. Android 13+)
        const char* e = getenv("RX_VK_ADPF_TARGET_MS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_POLL_SETTLE:   // (the game's present poll lets the stopped queues on itself, on the presenting thread: vk_replay.cpp wait_event_part)
        return env_on("RX_VK_POLL_SETTLE") ? 1 : 0;
    case LF_BOUNDARY: {   // (the frame boundary: 1 logs its chain (vk_replay.cpp bnd_*), 2 also has the present poll's GPU wait look at the stopped queues every 1 ms)
        const char* e = getenv("RX_VK_BOUNDARY");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_BND_FIRST: {   // (the first part after a CPU-met let on ends at its n-th draw or dispatch, inside a render pass too; 0 off: vk_replay.cpp bnd_first_due)
        const char* e = getenv("RX_VK_BND_FIRST");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_BND_FIRST_US: {   // (the same once n us have gone since the let on; 0 off)
        const char* e = getenv("RX_VK_BND_FIRST_US");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PERF_HUD: {   // (the app's Perf HUD: 0 off, 1 the frame rate and timings, 2 full; unset 2. Its cycle button sets it live)
        const char* e = getenv("RX_VK_PERF_HUD");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 2;
    }
    case LF_RECORD_OVERLAP:   // (counters only: what recording a frame ahead of its CPU signal could hide, serial replay: vk_replay.cpp ro_*)
        return env_on("RX_VK_RECORD_OVERLAP") ? 1 : 0;
    case LF_CM_MISS_LOG:   // (log only: why the 128x128 cubemap face memo missed, 64 lines a switch-on: vk_replay.cpp w96_try_cubemap_probe_memo)
        return env_on("RX_VK_CM_MISS_LOG") ? 1 : 0;
    case LF_CM_MEMO2:   // (the exact 128x128 cubemap face-run memo, v1 off while on: vk_replay.cpp cm2_try)
        return env_on("RX_VK_CM_MEMO2") ? 1 : 0;
    case LF_DESC_CACHE:   // (the program descriptor memo kept per bound texture/sampler/image state: vk_draw.cpp desc_cache_on)
        return env_on("RX_VK_DESC_CACHE") ? 1 : 0;
    case LF_HDR_DIRECT_PRESENT:   // (HDR10 swapchain: the HDR pass stores into the swapchain's image, no blit: vk_replay.cpp want_hdr_direct)
        return env_on("RX_VK_HDR_DIRECT_PRESENT") ? 1 : 0;
    case LF_PQ_PRESENT_WIDE:   // (the HDR pass in 16x8 groups, wave128, the same full-float math: vk_framegen.cpp framegen_hdr_route)
        return env_on("RX_VK_PQ_PRESENT_WIDE") ? 1 : 0;
    case LF_PQ_DECODE_LUT:   // (Native graded: the PQ decode by a 1024-code table the GPU fills once, the same floats: vk_framegen.cpp framegen_hdr)
        return env_on("RX_VK_PQ_DECODE_LUT") ? 1 : 0;
    case LF_PQ_ROUNDTRIP_SKIP:   // (Native graded: the game's PQ output pass left out, the present grades and encodes its linear picture once: vk_framegen.cpp framegen_pq_skip_draw)
        return env_on("RX_VK_PQ_ROUNDTRIP_SKIP") ? 1 : 0;
    case LF_PICK_OP_MEMO:   // (a draw op's second program pick, after the depth batch declined, reuses the first: vk_draw.cpp PickOpScope)
        return env_on("RX_VK_PICK_OP_MEMO") ? 1 : 0;
    case LF_ZONE_WARM:   // (each zone's pipelines learned, and at an arrival those of the zone it matches linked on a worker: vk_draw.cpp zone_warm)
        return env_on("RX_VK_ZONE_WARM") ? 1 : 0;
    case LF_ANSWER_FMT_MEMO:   // (still_valid's texture answers kept per handle and slot versions, no registry mutex: vk_shader_runtime.cpp)
        return env_on("RX_VK_ANSWER_FMT_MEMO") ? 1 : 0;
    case LF_LIGHT_CAP: {   // (picture-changing: the PBR light loop at most n lights a cluster, c6[452] in the draw's copy: light_cap.h)
        const char* e = getenv("RX_VK_LIGHT_CAP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_LIGHT_COUNT_STATS:   // (log only: the lights per cluster, from the list buffer once a second: light_cap.h)
        return env_on("RX_VK_LIGHT_COUNT_STATS") ? 1 : 0;
    case LF_ASTC_ZERO_VOID: {   // (native ASTC all-zero blocks staged as void-extent (0,0,0,0), unset 0 (W280: no zero block ever staged, uploads +19-37%): vk_texture.cpp astc_zero_void_copy)
        const char* e = getenv("RX_VK_ASTC_ZERO_VOID");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PLAY_NO_PUT_OFF: {   // (in play, 10 s after a zone's world is back: no texture put off for the upload budget, unset 1: vk_texture.cpp play_no_put_off)
        const char* e = getenv("RX_VK_PLAY_NO_PUT_OFF");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 1;
    }
    case LF_TL_CACHE:   // (a timeline point at or below the highest value the driver returned is done without asking it again: vk_replay.cpp done_at_least)
        return env_on("RX_VK_TL_CACHE") ? 1 : 0;
    case LF_MESH_CLIP_CULL: {   // (the fallback's exact clip cull, in programs translated with RX_VK_W112_MESH_CLIP_CULL=1 only: 1 on, 2 every
                                // triangle (the engagement check, grass gone), 0 off: vk_draw.cpp fallback_hdr_clip_cull)
        const char* e = getenv("RX_VK_MESH_CLIP_CULL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_RENDER_PIN: {   // (the presenting thread's CPU mask, hex; 0: left as it is; unset: Android's single prime core or 0: vk_replay.cpp render_pin_tick)
        const char* e = getenv("RX_VK_RENDER_PIN");
        if (e && *e) {
            snprintf(render_pin_default_note, sizeof render_pin_default_note, "set by RX_VK_RENDER_PIN=%s", e);
            return live_flag_clamp(idx, (int)strtol(e, nullptr, 16));
        }
        return live_flag_clamp(idx, render_pin_default());   // (Android: the single prime core, else 0: render_pin_default)
    }
    case LF_RENDER_PIN_OTHERS: {   // (with RX_VK_RENDER_PIN set: 1 the other threads on the whole process mask are moved off it,
                                   // 0 only the presenting thread is pinned; unset 1: vk_replay.cpp render_pin_tick)
        const char* e = getenv("RX_VK_RENDER_PIN_OTHERS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 1;
    }
    case LF_MESHCONV_MERGE:   // (a mesh conversion batch's copies as one call per source buffer, not one per run: vk_draw.cpp mesh_conv_batch)
        return env_on("RX_VK_MESHCONV_MERGE") ? 1 : 0;
    case LF_TU_MEMSTORE: {   // (ClaysongTurnip's KGSL memstore shortcut, written into the driver: vk_replay.cpp tu_memstore_tick; -1 untouched)
        const char* e = getenv("RX_VK_TU_MEMSTORE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : -1;
    }
    case LF_XFER_SITES:   // (log only: the transfer calls by call site a frame, every 120 frames: vk_work.h MKWVK_XFER_SITE)
        return env_on("RX_VK_XFER_SITES") ? 1 : 0;
    case LF_TABLE_ANSWER_L1: {   // (the program L1's shortcuts for programs whose only handle-table answers still_valid skips: vk_draw.cpp; 2 = 1 + verify)
        const char* e = getenv("RX_VK_TABLE_ANSWER_L1");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_FB_SLOT_FIRST:   // (fallback_burst_emit takes the draw's arena slot before its convert and descriptors: vk_draw.cpp)
        return env_on("RX_VK_FB_SLOT_FIRST") ? 1 : 0;
    case LF_DESC_STALE_EXACT:   // (a program descriptor memo entry stands across texture destroys that spare its textures: vk_draw.cpp prog_desc_memo_lookup)
        return env_on("RX_VK_DESC_STALE_EXACT") ? 1 : 0;
    case LF_DESC_MEMO_SGSR:   // (the program descriptor memo also in recordings whose only per-draw extra is the SGSR scene note: vk_draw.cpp draw)
        return env_on("RX_VK_DESC_MEMO_SGSR") ? 1 : 0;
    case LF_EXTRAS_SGSR_FAST:   // (W78 dead-draw pruning also in recordings whose only per-draw extra is the SGSR scene note: vk_draw.cpp draw)
        return env_on("RX_VK_EXTRAS_SGSR_FAST") ? 1 : 0;
    case LF_PART_MERGE: {   // (n >= 2: a submission's parts held while the GPU is busy and sent n at a time in one vkQueueSubmit2, the last part at once: vk_replay.cpp part_merge)
        const char* e = getenv("RX_VK_PART_MERGE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 4;   // (claimed state C-3: 4 unless set)
    }
    case LF_OCC_GPU_COND:   // (a render condition on a samples-passed count not collected yet: its draws predicated on the GPU's count, VK_EXT_conditional_rendering: vk_replay.cpp occ_gc, occ_gpu_cond.h)
        return env_on("RX_VK_OCC_GPU_COND") ? 1 : 0;
    case LF_EXTRAS_NOTE_SKIP:   // (a draw in a recording whose only per-draw extra is the SGSR scene note runs the note, not the rest of the extras chain: vk_draw.cpp draw)
    {   const char* e = getenv("RX_VK_EXTRAS_NOTE_SKIP"); return (e && *e) ? (atoi(e) ? 1 : 0) : 1; }   // (claimed state C-3: on unless set to 0)
    case LF_FB_PRESCAN_EARLY:   // (the fallback burst's pre-scan stops at its first mesh draw(s), all its answer needs: vk_replay.cpp try_fallback_burst)
        return env_on("RX_VK_FB_PRESCAN_EARLY") ? 1 : 0;
    case LF_REC_TL_CACHE:   // (RX_VK_TL_CACHE for the recordings' timeline: wait_rec_seq's done check answered from the highest value seen: vk_replay.cpp)
        return env_on("RX_VK_REC_TL_CACHE") ? 1 : 0;
    case LF_CHAIN_CENSUS:   // (log only: the 512x512 and cube filter chains' exact keys, same as last frame or not: vk_draw.cpp chain_census)
        return env_on("RX_VK_CHAIN_CENSUS") ? 1 : 0;
    case LF_CHAIN_MEMO: {   // (exact skip of a chain dispatch whose key and outputs are unchanged; 1 image-only, 2 also storage buffers: vk_draw.cpp)
        const char* e = getenv("RX_VK_CHAIN_MEMO");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PASS_TIDY:   // (clear-only passes folded, depth clears a full copy overwrites dropped, empty recordings not submitted: vk_draw.cpp, vk_xfer.cpp, vk_replay.cpp)
        return env_on("RX_VK_PASS_TIDY") ? 1 : 0;
    case LF_G2_IDLE_PIPE_TRIM:   // (live, default 1 on Android: evict GPL-evictable pipelines & GPL libs idle >=300f after steady-state settle + off-thread Scudo purge: vk_draw.cpp)
        return live_env_android_default_on("RX_VK_G2_IDLE_PIPE_TRIM") ? 1 : 0;
    case LF_G2_FAST_SCAN:   // (live, default 0: O(1) MDI static-inelig reject + fallback_draw_writes_memory TLS cache: vk_draw.cpp)
        return env_on("RX_VK_G2_FAST_SCAN") ? 1 : 0;
    case LF_G2_DESC_DELTA:   // (live, default 0: 8-way 128-bit stage-sig ProgDescMemo reuse across tex_gen/parts: vk_draw.cpp)
        return env_on("RX_VK_G2_DESC_DELTA") ? 1 : 0;
    case LF_FB_WAVE_PAYLOAD: {   // (live, default 1 on Android: 1=wave-reuse 4 compact task payloads across 4 waves @ baseline 1024 steps (0% CPU cost), 2=also bump burst steps to 4096: vk_draw.cpp/vk_replay.cpp)
        const char* e = getenv("RX_VK_FB_WAVE_PAYLOAD");
#ifdef __ANDROID__
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 1;
#else
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
#endif
    }
    case LF_G2_SHADOW_MEMO: {   // (live, default 0: 0=off, 1=census/log-only, 2=skip exact 768x768 & 1600x1600 depth-only shadow passes: vk_draw.cpp/vk_replay.cpp)
        const char* e = getenv("RX_VK_G2_SHADOW_MEMO");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_G2_SGSR_LDS:   // (live, default 0: Qualcomm SGSR1 16x8 Wave128 + 192B LDS green tile, 100% bit-exact HW bilinear RGB: vk_temporal.cpp)
        return env_on("RX_VK_G2_SGSR_LDS") ? 1 : 0;
    case LF_G2_HDR_WIDE_FAST:   // (live, default 1 on Android: 16x8 Wave128 + 1:1 texelFetch + hoisted shoulder constants for HDR_LINEAR present pass: vk_framegen.cpp)
        return live_env_android_default_on("RX_VK_G2_HDR_WIDE_FAST") ? 1 : 0;
    case LF_G2_CS_MEMO: {   // (live, default 0: 0=off, 1=census/log-only exact hit rate, 2=skip exact hits on targeted SSAO/mask & Froxel 3D CS: vk_draw.cpp)
        const char* e = getenv("RX_VK_G2_CS_MEMO");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_G2_OCC_POLL_COND:   // (live, default 0: non-blocking occ_collect() poll on !occ_host when NOP_RENDER_COND reads stale kOccVisible: vk_replay.cpp)
        return env_on("RX_VK_G2_OCC_POLL_COND") ? 1 : 0;
    case LF_G2_PAN_SMOOTH:   // (live, default 0: async progcache fadvise/readahead + >=2 play load workers + giant >=4MB tex 1/frame cap with off-thread zRAM prefault: vk_progcache/vk_programs/vk_texture)
        return env_on("RX_VK_G2_PAN_SMOOTH") ? 1 : 0;
    case LF_LOAD_FAST: {   // (live, unset 1: the load throttles go by the Heimdall headroom governor, 0: beta8 behaviour exactly: vk_texture.cpp load_gov_fast)
        const char* e = getenv("RX_VK_LOAD_FAST");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 1;
    }
    case LF_P2_CENSUS:   // (log only: the prepass draws by size and occlusion scope, the trim's reach, square depth draws, and the
                         // constant words of the phase-2 lead programs, every 300 presents: vk_draw.cpp p2_frame_end, p2_trim.h)
        return env_on("RX_VK_P2_CENSUS") ? 1 : 0;
    case LF_P2_ZPRE_TRIM: {   // (picture-changing: prepass draws of at most n indices left out once their material is known, the
                              // material drawn LEQUAL + write instead of EQUAL: vk_draw.cpp p2_zpre_op, p2_trim.h; 0 off)
        const char* e = getenv("RX_VK_P2_ZPRE_TRIM");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_ZONE_WARM_FULL: {   // (RX_VK_ZONE_WARM's warm, unset 1: a learned state whose program play holds in memory (its records taken from
                                // the cache file under RX_VK_MEM_SHADER_RECLAIM) is linked from that program, and the most used states go first; 0: as before: vk_draw.cpp zone_warm_run::warm)
        const char* e = getenv("RX_VK_ZONE_WARM_FULL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 1;
    }
    case LF_POST_ARRIVAL_UPLOAD_MS: {   // (for n ms after an arrival hold releases, a frame's texture uploads stop at the upload budget (12 ms) even with the
                                        // load governor fast and RX_VK_PLAY_NO_PUT_OFF on, the rest put off to later frames; 0 off: vk_texture.cpp post_arrival_cap)
        const char* e = getenv("RX_VK_POST_ARRIVAL_UPLOAD_MS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_SLOW_CREATE_LOG_MS: {   // (log only: a texture texture_get made that took n ms or more to make and upload, with whether the memory cap
                                    // retired it before; 0 off: vk_texture.cpp slow_create)
        const char* e = getenv("RX_VK_SLOW_CREATE_LOG_MS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_RETIRE_FLOOR: {   // (in play, the memory cap's pass leaves an uploaded texture drawn in the last n presents; near OOM or past the
                              // hard cap + 128 MB it goes as before; 0 off: vk_texture.cpp, the budget pass)
        const char* e = getenv("RX_VK_RETIRE_FLOOR");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_FOG_NEAR: {   // (picture-changing: the sky/fog composite 1a7482c0 shades only pixels farther than n metres, a depth test
                             // against the scene's depth at a fixed fragment depth; 0 off: vk_draw.cpp dynamic_state, p2_fog_near)
        const char* e = getenv("RX_VK_P2_FOG_NEAR");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SSAO_PAIRS: {   // (picture-changing: the SSAO dispatch 171c34b2's sample pair count, game 5, lowered to n in the copy
                               // of its c3 the GPU reads (with its 1/count word); 0 off: vk_draw.cpp p2_light_quality)
        const char* e = getenv("RX_VK_P2_SSAO_PAIRS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CONTACT_STEPS: {   // (picture-changing: the full-res screen-space shadow march ba798e13's step count, game 16, lowered
                                  // to n in the copy of its c3 the GPU reads; 0 off: vk_draw.cpp p2_light_quality)
        const char* e = getenv("RX_VK_P2_CONTACT_STEPS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_OCC_MIN: {   // (picture-changing: an occlusion count of 1 to n-1 samples is written as 0, so the game leaves that
                            // shape out as if occluded (hysteresis: shown again at 2n); 1: census only, exact; 0 off:
                            // vk_replay.cpp p2_occ_min)
        return non_exact_flag_default(LF_P2_OCC_MIN, 0, 16);   // (RX_VK_PRESET=optimized-lossy: 16)
    }
    case LF_P2_FROXEL_RES:      // (picture-changing: the froxel fog volumes' used depth fraction (slices), times n/100, in every
    case LF_P2_FROXEL_RES_XY: { // copy of the constant buffer the GPU reads that holds it; _XY the same for width and height.
                                // The game's own dynamic-resolution path: every froxel pass and fog reader scales by these words.
                                // 0 off: vk_draw.cpp p2_froxel_res)
        const char* e = getenv(idx == LF_P2_FROXEL_RES ? "RX_VK_P2_FROXEL_RES" : "RX_VK_P2_FROXEL_RES_XY");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SGSR_EDGE: {   // (picture-changing: SGSR1's edge threshold, n/255 (shader 8/255): pixels whose edge vote is under it
                              // take the bilinear path, not the 12-tap edge path; 0 off: vk_temporal.cpp sgsr_edge_pipe)
        const char* e = getenv("RX_VK_P2_SGSR_EDGE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_OCC_GROUP: {   // (exact: up to n depth-writing occlusion runs whose last count was 0 share one GPU query; a sum of 0
                              // is each one's 0, a sum not 0 reads "visible" for all of them for one frame; 0 off: vk_replay.cpp p2occ_group)
        return non_exact_flag_default(LF_P2_OCC_GROUP, 0, 8);   // (RX_VK_PRESET=optimized-lossy: 8)
    }
    case LF_P2_OCC_SYSMEM: {   // (exact: a render pass that begins its n-th occlusion query gets an empty vertex-stage barrier, so
                               // Turnip renders it in sysmem: each query's end waits for idle once, not once a bin; 0 off: vk_draw.cpp)
        const char* e = getenv("RX_VK_P2_OCC_SYSMEM");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_OCC_MDI_SKIP: {   // (exact: a query-only occlusion run (bounding boxes) in the occlusion MDI batch whose last count was not
                                 // 0 goes without its box draws on n-1 of n presents, its report that last count; 0 off: vk_replay.cpp
                                 // p2occ_mdi)
        const char* e = getenv("RX_VK_P2_OCC_MDI_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_OCC_MDI_PRE: {   // (exact, CPU: a draw inside an occlusion run that writes depth is not offered to the occlusion MDI
                                // batch, which always refuses it (depth_batch_eligible); 0 off: vk_replay.cpp try_depth_batch)
        const char* e = getenv("RX_VK_P2_OCC_MDI_PRE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_OCC_PRE_MDI: {   // (exact, GPU: the depth-writing (prepass) runs of the occlusion queries counted by the occlusion MDI
                                // batch (early-tested fragments, one atomic a wave), not by GPU queries, whose in-pass ends wait for
                                // idle once a bin on Turnip; depth writes kept. 0 off: vk_replay.cpp try_depth_batch, p2_occ.h)
        const char* e = getenv("RX_VK_P2_OCC_PRE_MDI");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_PART_PX:      // (picture-changing: GPU particle emitters whose size on screen is under 2n pixels shrink, under n
    case LF_P2_PART_MAXPX: { // are left out; _MAXPX: emitters over n pixels drawn n pixels big. 0 off: vk_draw.cpp p2_part_factor)
        const char* e = getenv(idx == LF_P2_PART_PX ? "RX_VK_P2_PART_PX" : "RX_VK_P2_PART_MAXPX");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CS_RUN_NOSPLIT: {   // (exact: a part end due inside a run of dispatches waits for the run's end, at most n ends a
                                   // part; only where a submission is cut moves. 0 off: vk_replay.cpp p2_run_hold)
        const char* e = getenv("RX_VK_P2_CS_RUN_NOSPLIT");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CS_PACK2_NOBATCH: {   // (exact: the W84C batched pack2 fixup at a game barrier is not recorded; dispatch() drops the
                                     // batch before any take, so its results were never read. 0 off: vk_replay.cpp cs_pack2_conv_at_barrier)
        const char* e = getenv("RX_VK_P2_CS_PACK2_NOBATCH");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_OCC_LAZY: {   // (exact, CPU: occ_collect reads the occlusion pool only as far as the reports it can write this call,
                             // in chunks that double, not every waiting query at each call; 0 off: vk_replay.cpp occ_collect)
        const char* e = getenv("RX_VK_P2_OCC_LAZY");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_TL_ONCE: {   // (exact, CPU: one timeline query a collect (occ_mdi_collect + occ_collect asked up to three), and
                            // get_replayed's hold answered from the highest value seen when that reaches it; 0 off: vk_replay.cpp)
        const char* e = getenv("RX_VK_P2_TL_ONCE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_EQ_LE: {   // (exact: a colour draw that tests EQUAL without writing depth and does not blend tests LESS_OR_EQUAL (or
                          // GREATER_OR_EQUAL) in the direction its depth image was written in, so Turnip keeps the LRZ test on for the
                          // materials; 0 off: vk_draw.cpp p2_eq_le)
        const char* e = getenv("RX_VK_P2_EQ_LE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_ORDER_IDLE: {   // (exact, CPU: the order thread (sync_watch) sleeps on blocked_n while no queue is stopped, woken by
                               // update_blocked, not a 1 ms tick that finds nothing to do; 0 off: vk_replay.cpp sync_watch)
        const char* e = getenv("RX_VK_P2_ORDER_IDLE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_HELPER_PIN: {   // (placement: the order and presenter threads on this CPU mask, hex in the env; 0 off, their mask
                               // as before: vk_replay.cpp helper_pin_tick)
        const char* e = getenv("RX_VK_P2_HELPER_PIN");
        return (e && *e) ? live_flag_clamp(idx, (int)strtol(e, nullptr, 16)) : 0;
    }
    case LF_P2_MAT_CENSUS: {   // (log only: the main scene passes' draws by depth test, write and blend, a line every 600 frames:
                               // vk_draw.cpp p2_mat_census)
        const char* e = getenv("RX_VK_P2_MAT_CENSUS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CBUF_PCT: {   // (probe: the float words RX_VK_P2_CBUF_TARGET names, in the copy of a constant buffer the GPU reads,
                             // times n/100; 0 off: vk_draw.cpp p2_cbuf_scale)
        const char* e = getenv("RX_VK_P2_CBUF_PCT");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_CULL: {   // (picture-changing: shadow casters drawn with no face culling get it, 1/2 back/front in the sun's
                                // cascades 1+, 3/4 in every D16 square shadow target; 0 off: vk_draw.cpp p2_shadow_cull)
        const char* e = getenv("RX_VK_P2_SHADOW_CULL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_CENSUS: {   // (log only: the shadow passes' draws by bucket, a line every 600 frames: vk_draw.cpp p2_shadow_census)
        const char* e = getenv("RX_VK_P2_SHADOW_CENSUS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_GAME_AA: {   // (picture-changing: the game's SMAA-like post AA, 1 edge + weights passes left out (the blend passes
                            // the scene through), 2 also the blend copied; 0 off: vk_draw.cpp p2_game_aa)
        return non_exact_flag_default(LF_P2_GAME_AA, 0, 1);   // (RX_VK_PRESET=optimized-lossy: 1)
    }
    case LF_P2_OCC_SKIP: {   // (an occlusion run whose draws write depth (the prepass inside the game's queries) and whose last count was not 0
                             // goes without its GPU query on n-1 of n presents, its report "visible"; 0 off: vk_replay.cpp p2occ)
        return non_exact_flag_default(LF_P2_OCC_SKIP, 0, 8);   // (RX_VK_PRESET=optimized-lossy: 8)
    }
    case LF_P2_OCC_BOX: {   // (the same for query-only runs (no depth, colour or stencil written: bounding boxes), whose draws are
                            // then left out too; 0 off: vk_replay.cpp p2occ)
        const char* e = getenv("RX_VK_P2_OCC_BOX");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_VRS:        // (picture-changing: coarse shading of the listed programs' draws, 1 = 2x1, 2 = 1x2, 3 = 2x2; 0 off.
    case LF_P2_VRS_FOL: {  // Needs RX_VK_PHONE_VRS=cap at start, else no effect: vk_draw.cpp p2_vrs_draw)
        const char* e = getenv(idx == LF_P2_VRS ? "RX_VK_P2_VRS" : "RX_VK_P2_VRS_FOL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_FRAME_DUMP_N: {   // (live, 0: dump the next n presents to RX_VK_FRAME_DUMP's directory, then back to 0: vk_replay.cpp fd_due)
        const char* e = getenv("RX_VK_FRAME_DUMP_N");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_PRESET_NON_EXACT: {   // (live, 0=exact presets untouched, 1=optimized-lossy group toggle; startup default from RX_VK_PRESET=optimized-lossy)
        const char* e = getenv("RX_VK_PRESET_NON_EXACT");
        if (e && *e) return live_flag_clamp(idx, atoi(e));
        return preset_non_exact_env() ? 1 : 0;
    }
    case LF_P2_FROXEL_RATE: {
        const char* e = getenv("RX_VK_P2_FROXEL_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CUBE_SH_RATE: {
        const char* e = getenv("RX_VK_P2_CUBE_SH_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SIM512_RATE: {
        const char* e = getenv("RX_VK_P2_SIM512_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_BLOOM_PYRAMID_RATE: {
        const char* e = getenv("RX_VK_P2_BLOOM_PYRAMID_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_TEX_LOD_NONHUD: {
        const char* e = getenv("RX_VK_P2_TEX_LOD_NONHUD");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_TINY_CULL: {
        const char* e = getenv("RX_VK_P2_SHADOW_TINY_CULL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_RATE: {
        const char* e = getenv("RX_VK_P2_SHADOW_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_TURF_REACH: {
        const char* e = getenv("RX_VK_P2_TURF_REACH");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_HALFRES_RATE: {
        const char* e = getenv("RX_VK_P2_HALFRES_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SSAO_RATE: {
        const char* e = getenv("RX_VK_P2_SSAO_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_TILE_MASK_RATE: {
        const char* e = getenv("RX_VK_P2_TILE_MASK_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_MASK_RATE: {
        const char* e = getenv("RX_VK_P2_SHADOW_MASK_RATE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_MESH_ZPRE_SKIP: {
        const char* e = getenv("RX_VK_P2_MESH_ZPRE_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CUBE_DIRTY:
        return non_exact_flag_default(LF_P2_CUBE_DIRTY, 0, 1);
    case LF_P2_MESH_AUX_SKIP: {
        const char* e = getenv("RX_VK_P2_MESH_AUX_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_GPL_TRIM_FAST: {
        const char* e = getenv("RX_VK_P2_GPL_TRIM_FAST");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_GRASS_TASK_SCALE: {
        const char* e = getenv("RX_VK_P2_GRASS_TASK_SCALE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_VFX_INSTANCE_SCALE: {
        const char* e = getenv("RX_VK_P2_VFX_INSTANCE_SCALE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_MAIN_TINY_BLEND_CULL: {
        const char* e = getenv("RX_VK_P2_MAIN_TINY_BLEND_CULL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_INSTANCED_PROP_SCALE: {
        const char* e = getenv("RX_VK_P2_INSTANCED_PROP_SCALE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SCUDO_DECAY_1S: {
        const char* e = getenv("RX_VK_P2_SCUDO_DECAY_1S");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SSAO_STEPS: {
        const char* e = getenv("RX_VK_P2_SSAO_STEPS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SIM512_STEPS: {
        const char* e = getenv("RX_VK_P2_SIM512_STEPS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_FROXEL_STEPS: {
        const char* e = getenv("RX_VK_P2_FROXEL_STEPS");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_BLOOM_SKIP: {
        const char* e = getenv("RX_VK_P2_BLOOM_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SSAO_SKIP: {
        const char* e = getenv("RX_VK_P2_SSAO_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SGSR_LITE: {
        const char* e = getenv("RX_VK_P2_SGSR_LITE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_TREE_MASK_SKIP: {
        const char* e = getenv("RX_VK_P2_TREE_MASK_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_POST_685A_26FE_SKIP: {
        const char* e = getenv("RX_VK_P2_POST_685A_26FE_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SCUDO_DEEP_TRIM: {
        const char* e = getenv("RX_VK_P2_SCUDO_DEEP_TRIM");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_GRASS_COLLIDER_CAP: {
        const char* e = getenv("RX_VK_P2_GRASS_COLLIDER_CAP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_ALPHA_SKIP: {
        const char* e = getenv("RX_VK_P2_SHADOW_ALPHA_SKIP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SHADOW_SPLIT_SCALE: {
        const char* e = getenv("RX_VK_P2_SHADOW_SPLIT_SCALE");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SAMPLER_SPATIAL: {
        const char* e = getenv("RX_VK_P2_SAMPLER_SPATIAL");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_SIM512_HALF: {
        const char* e = getenv("RX_VK_P2_SIM512_HALF");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_CUBE_RES_HALF: {
        const char* e = getenv("RX_VK_P2_CUBE_RES_HALF");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    case LF_P2_BOOT_PIPE_REAP: {
        const char* e = getenv("RX_VK_P2_BOOT_PIPE_REAP");
        return (e && *e) ? live_flag_clamp(idx, atoi(e)) : 0;
    }
    default:
        return 0;
    }
}

inline void live_flags_init() {
    std::call_once(live_flag_once, [] {
        const int ne = live_flag_default_env(LF_PRESET_NON_EXACT);
        live_flag_start[LF_PRESET_NON_EXACT] = ne;
        live_flag_vals[LF_PRESET_NON_EXACT].store(ne, std::memory_order_relaxed);
        for (int i = 0; i < LF_COUNT; i++) {
            if (i == LF_PRESET_NON_EXACT) continue;
            const int v = live_flag_default_env(i);
            live_flag_start[i] = v;
            live_flag_vals[i].store(v, std::memory_order_relaxed);
        }
        live_flag_inited.store(true, std::memory_order_release);
    });
}

inline int live_flag(LiveFlag f) {
    if (!live_flag_inited.load(std::memory_order_acquire)) live_flags_init();
    return live_flag_vals[f].load(std::memory_order_relaxed);
}

} // namespace mkwvk
