// Canonical translator-switch resolver for E2 cache_key() (vk_shader.cpp).
// Resolves every translator-affecting switch live from getenv() to its effective
// boolean/integer/string value, sorts lexicographically by canonical name, and
// hashes into FNV-1a. Order-independent and =0/default-vs-unset invariant.
#pragma once
#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <string>
#include <utility>
#include <vector>

namespace mkwvk::cache_key_canon {

inline bool env_bool(const char* name, bool def_val) {
    const char* e = std::getenv(name);
    if (!e || !*e) return def_val;
    return e[0] != '0';
}

inline bool env_bool_atoi(const char* name, bool def_val) {
    const char* e = std::getenv(name);
    if (!e || !*e) return def_val;
    return std::atoi(e) != 0;
}

inline bool env_bool_eq1(const char* name) {
    const char* e = std::getenv(name);
    return e && e[0] == '1';
}

inline int64_t env_int(const char* name, int64_t def_val) {
    const char* e = std::getenv(name);
    if (!e || !*e) return def_val;
    return static_cast<int64_t>(std::strtoll(e, nullptr, 10));
}

inline std::string env_str_norm(const char* name, bool zero_is_empty = true) {
    const char* e = std::getenv(name);
    if (!e || !*e) return {};
    if (zero_is_empty && e[0] == '0' && e[1] == '\0') return {};
    return std::string(e);
}

struct Entry {
    const char* name;
    uint8_t kind; // 0 = int64/bool, 1 = string
    int64_t iv;
    std::string sv;
};

/// The game's settings that change what the translator makes, the only ones of the run's settings (CLAYSONG_SET) the key
/// holds. Each is a field the renderer reads from settings_start() into a translation input that translator_stamp
/// (vk_shader.cpp) hashes; `sw` is its switches.def SETTING row, which sets it for a run as an entry would. Cheats, damage,
/// field of view, audio, controls, UI, upscaler, resolution, shadows and grass change no program: never listed here.
/// tests/test_cache_key_settings.py checks each row against switches.def and the renderer's reads.
struct RenderSetting {
    const char* key;   // (mod id:setting key, as CLAYSONG_SET names it)
    const char* sw;
};
inline constexpr RenderSetting kRenderSettings[] = {
    // (make_profile support_float32_atomic_add: OpAtomicFAddEXT or the CAS loop; vk_main.cpp probe)
    {"system/renderer-settings:native_float_add", "RX_VK_NATIVE_FADD"},
    // (pipeline robustness on or off: fetch_bounds_buffers, the bounds checks the translation adds; vk_main.cpp probe)
    {"system/developer:robust_buffers", "RX_VK_ROBUST"},
    // (native task and mesh programs or the compute fallback's: the mesh bits; vk_main.cpp probe)
    {"system/renderer-settings:mesh_program_path", "RX_VK_MESH_SHADERS"},
    {"system/renderer-settings:task_mesh_fallback", "RX_VK_TASK_MESH_FALLBACK"},
    // (the task programs' mesh workgroup cap, "tcap"; vk_coopmat.cpp)
    {"system/renderer-settings:task_mesh_cap", "RX_VK_TASK_CAP"},
    // (the compute fallback's record layout: paged records, global attributes, strict fmul; vk_coopmat.cpp)
    {"system/renderer-settings:mesh_fallback_pages", "RX_VK_MESH_PAGES"},
    {"system/renderer-settings:mesh_global_attrs", "RX_VK_MESH_GLOBAL_ATTRS"},
    {"system/renderer-settings:mesh_strict_fmul", "RX_VK_MESH_STRICT_FMUL"},
    // (global memory through the table loop; vk_coopmat.cpp)
    {"system/renderer-settings:global_table_loop", "RX_VK_GM_LOOP"},
    // (fragment shuffles native or through broadcasts; make_profile)
    {"system/renderer-settings:frag_shuffle_fallback", "RX_VK_FRAG_SHUFFLE_FALLBACK"},
    // (the vendor fixes of the translation: invariant positions, out-of-bounds fetches, NaN tests, the gather offset;
    // device_policy_settings, then the hashed flags)
    {"system/renderer-settings:position_invariant", "RX_VK_NO_INVARIANT"},
    {"system/renderer-settings:fetch_bounds", "RX_VK_FETCH_BOUNDS"},
    {"system/renderer-settings:nan_bits", "RX_VK_NAN_BITS"},
    {"system/renderer-settings:gather_offset", "RX_VK_GATHER_OFFSET"},
};

inline std::string trimmed(const std::string& s) {
    const size_t a = s.find_first_not_of(" \t"), b = s.find_last_not_of(" \t");
    return a == std::string::npos ? std::string() : s.substr(a, b - a + 1);
}

/// The run's settings (CLAYSONG_SET, else LONGSHOT_SET), read as game/crates/claysong-game/src/run_set.rs reads them:
/// "id:key=value" entries split at commas (a backslash before one: a comma of a value), each as ("id:key", value)
inline std::vector<std::pair<std::string, std::string>> run_set_entries() {
    const char* t = std::getenv("CLAYSONG_SET");
    if (!t || !*t) t = std::getenv("LONGSHOT_SET");
    std::vector<std::pair<std::string, std::string>> out;
    if (!t || !*t) return out;
    std::vector<std::string> parts(1);
    for (const char* p = t; *p; p++) {
        if (p[0] == '\\' && p[1] == ',') parts.back() += ',', p++;
        else if (*p == ',') parts.emplace_back();
        else parts.back() += *p;
    }
    for (const std::string& part : parts) {
        const size_t eq = part.find('=');
        if (eq == std::string::npos) continue;
        const std::string target = part.substr(0, eq);
        const size_t colon = target.rfind(':');
        if (colon == std::string::npos) continue;
        const std::string id = trimmed(target.substr(0, colon)), key = trimmed(target.substr(colon + 1));
        if (id.empty() || key.empty()) continue;
        out.emplace_back(id + ":" + key, trimmed(part.substr(eq + 1)));
    }
    return out;
}

/// The render settings this run sets (kRenderSettings), each with its value as given: the run's entry (the last one) over
/// its switch, as run_set.rs has them. One the run does not set is left out (its default is the translator's own)
inline std::vector<std::pair<const char*, std::string>> render_settings_resolved() {
    const auto set = run_set_entries();
    std::vector<std::pair<const char*, std::string>> out;
    for (const RenderSetting& r : kRenderSettings) {
        const std::string* v = nullptr;
        for (const auto& kv : set)
            if (kv.first == r.key) v = &kv.second;
        if (v) out.emplace_back(r.key, "set=" + *v);
        else if (const char* e = std::getenv(r.sw); e && *e) out.emplace_back(r.key, std::string("switch=") + e);
    }
    return out;
}

template <class AddFn>
inline void hash_resolved_switches(AddFn&& add) {
    std::vector<Entry> entries;
    entries.reserve(220);
    const auto put_i = [&](const char* name, int64_t v) {
        entries.push_back(Entry{name, 0, v, {}});
    };
    const auto put_b = [&](const char* name, bool v) {
        entries.push_back(Entry{name, 0, v ? 1 : 0, {}});
    };
    const auto put_s = [&](const char* name, std::string v) {
        entries.push_back(Entry{name, 1, 0, std::move(v)});
    };
#ifdef __ANDROID__
    constexpr bool kAndroid = true;
#else
    constexpr bool kAndroid = false;
#endif

    // ---- 1. profile.h switches (130) ----
    const bool v_W66IrOptEnabled = env_bool("RX_VK_W66_IR_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W66_IR_OPT", v_W66IrOptEnabled);
    const bool v_W69IrOptEnabled = env_bool("RX_VK_W69_IR_OPT", false);
    put_b("RX_VK_W69_IR_OPT", v_W69IrOptEnabled);
    const bool v_W69BbMergeEnabled = v_W69IrOptEnabled ? env_bool("RX_VK_W69_BB_MERGE", true) : false;
    put_b("RX_VK_W69_BB_MERGE", v_W69BbMergeEnabled);
    const bool v_W69PostCpCseEnabled = v_W69IrOptEnabled ? env_bool("RX_VK_W69_POST_CP", true) : false;
    put_b("RX_VK_W69_POST_CP", v_W69PostCpCseEnabled);
    const bool v_W69CbufCoalesceEnabled = v_W69IrOptEnabled ? env_bool("RX_VK_W69_CBUF4", true) : false;
    put_b("RX_VK_W69_CBUF4", v_W69CbufCoalesceEnabled);
    const bool v_W69Wave64ShuffleEnabled = v_W69IrOptEnabled ? env_bool("RX_VK_W69_W64_SHFL", false) : false;
    put_b("RX_VK_W69_W64_SHFL", v_W69Wave64ShuffleEnabled);
    const bool v_W72PbrOptEnabled = env_bool("RX_VK_W72_PBR_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W72_PBR_OPT", v_W72PbrOptEnabled);
    const bool v_W72PhiCycleEnabled = env_bool("RX_VK_W72_PHI_CYCLE", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_PHI_CYCLE", v_W72PhiCycleEnabled);
    const bool v_W72LicmGuardEnabled = env_bool("RX_VK_W72_LICM_GUARD", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_LICM_GUARD", v_W72LicmGuardEnabled);
    const bool v_W72PbrSfuEnabled = env_bool("RX_VK_W72_PBR_SFU", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_PBR_SFU", v_W72PbrSfuEnabled);
    const bool v_W72SparseOptEnabled = env_bool("RX_VK_W72_SPARSE_OPT", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_SPARSE_OPT", v_W72SparseOptEnabled);
    const bool v_W72FragCbuf4Enabled = env_bool("RX_VK_W72_FRAG_CBUF4", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_FRAG_CBUF4", v_W72FragCbuf4Enabled);
    const bool v_W72TexCacheEnabled = env_bool("RX_VK_W72_TEX_CACHE", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_TEX_CACHE", v_W72TexCacheEnabled);
    const bool v_W72SelectF32Enabled = env_bool("RX_VK_W72_SELECT_F32", v_W72PbrOptEnabled);
    put_b("RX_VK_W72_SELECT_F32", v_W72SelectF32Enabled);
    const bool v_W73ComputeOptEnabled = env_bool("RX_VK_W73_COMPUTE_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W73_COMPUTE_OPT", v_W73ComputeOptEnabled);
    const bool v_W73C3SpecEnabled = env_bool("RX_VK_W73_C3_SPEC", v_W73ComputeOptEnabled);
    put_b("RX_VK_W73_C3_SPEC", v_W73C3SpecEnabled);
    const bool v_W73PruneConstIfEnabled = env_bool("RX_VK_W73_PRUNE_CONST_IF", v_W73ComputeOptEnabled);
    put_b("RX_VK_W73_PRUNE_CONST_IF", v_W73PruneConstIfEnabled);
    const bool v_W73CoalesceMemEnabled = env_bool("RX_VK_W73_COALESCE_MEM", v_W73ComputeOptEnabled);
    put_b("RX_VK_W73_COALESCE_MEM", v_W73CoalesceMemEnabled);
    const bool v_W73W64ShflLdsEnabled = env_bool("RX_VK_W73_W64_SHFL_LDS", v_W73ComputeOptEnabled);
    put_b("RX_VK_W73_W64_SHFL_LDS", v_W73W64ShflLdsEnabled);
    const bool v_W73MeshSparseOptEnabled = env_bool("RX_VK_W73_MESH_SPARSE_OPT", v_W73ComputeOptEnabled);
    put_b("RX_VK_W73_MESH_SPARSE_OPT", v_W73MeshSparseOptEnabled);
    const bool v_W73MeshDirectIdxVecEnabled = env_bool("RX_VK_W73_MESH_DIRECT_IDX_VEC", v_W73ComputeOptEnabled);
    put_b("RX_VK_W73_MESH_DIRECT_IDX_VEC", v_W73MeshDirectIdxVecEnabled);
    const bool v_W75VsSchedEnabled = env_bool("RX_VK_W75_VS_SCHED", (kAndroid ? true : false));
    put_b("RX_VK_W75_VS_SCHED", v_W75VsSchedEnabled);
    const bool v_W75PowFoldEnabled = env_bool("RX_VK_W75_POW_FOLD", (kAndroid ? true : false));
    put_b("RX_VK_W75_POW_FOLD", v_W75PowFoldEnabled);
    const bool v_W76ComputeMeshOptEnabled = env_bool("RX_VK_W76_COMPUTE_MESH_OPT", false);
    put_b("RX_VK_W76_COMPUTE_MESH_OPT", v_W76ComputeMeshOptEnabled);
    const bool v_W76C3SpecV2Enabled = env_bool("RX_VK_W76_C3_SPEC_V2", v_W76ComputeMeshOptEnabled);
    put_b("RX_VK_W76_C3_SPEC_V2", v_W76C3SpecV2Enabled);
    const bool v_W76CsCbufSpanEnabled = env_bool("RX_VK_W76_CS_CBUF_SPAN", v_W76ComputeMeshOptEnabled);
    put_b("RX_VK_W76_CS_CBUF_SPAN", v_W76CsCbufSpanEnabled);
    const bool v_W76CsSfuOptEnabled = env_bool("RX_VK_W76_CS_SFU_OPT", v_W76ComputeMeshOptEnabled);
    put_b("RX_VK_W76_CS_SFU_OPT", v_W76CsSfuOptEnabled);
    const bool v_W76CsScanAtomicEnabled = env_bool("RX_VK_W76_CS_SCAN_ATOMIC", false);
    put_b("RX_VK_W76_CS_SCAN_ATOMIC", v_W76CsScanAtomicEnabled);
    const bool v_W76CsPack2DirectEnabled = env_bool("RX_VK_W76_CS_PACK2_DIRECT", v_W76ComputeMeshOptEnabled);
    put_b("RX_VK_W76_CS_PACK2_DIRECT", v_W76CsPack2DirectEnabled);
    const bool v_W76MeshVertGroupEnabled = env_bool("RX_VK_W76_MESH_VERT_GROUP", v_W76ComputeMeshOptEnabled);
    put_b("RX_VK_W76_MESH_VERT_GROUP", v_W76MeshVertGroupEnabled);
    const bool v_W78ComputeMeshOptEnabled = env_bool("RX_VK_W78_COMPUTE_MESH", (kAndroid ? true : false));
    put_b("RX_VK_W78_COMPUTE_MESH", v_W78ComputeMeshOptEnabled);
    const bool v_W78PbrPhiLicmEnabled = env_bool("RX_VK_W78_PBR_PHI_LICM", false);
    put_b("RX_VK_W78_PBR_PHI_LICM", v_W78PbrPhiLicmEnabled);
    const int64_t v_W78SgWaterfallMode = env_int("RX_VK_W78_SG_WATERFALL", kAndroid ? 1 : 0);
    put_i("RX_VK_W78_SG_WATERFALL", v_W78SgWaterfallMode);
    const bool v_W78VsXmadSparseEnabled = env_bool("RX_VK_W78_VS_XMAD_SPARSE", false);
    put_b("RX_VK_W78_VS_XMAD_SPARSE", v_W78VsXmadSparseEnabled);
    const bool v_W78BoundedSamF16Enabled = env_bool("RX_VK_W78_BOUNDED_SAM_F16", (kAndroid ? true : false));
    put_b("RX_VK_W78_BOUNDED_SAM_F16", v_W78BoundedSamF16Enabled);
    const bool v_W79ComputeMeshEnabled = env_bool("RX_VK_W79_COMPUTE_MESH", (kAndroid ? true : false));
    put_b("RX_VK_W79_COMPUTE_MESH", v_W79ComputeMeshEnabled);
    const bool v_W79MeshZeroPrimExitEnabled = env_bool("RX_VK_W79_MESH_ZERO_PRIM_EXIT", v_W79ComputeMeshEnabled);
    put_b("RX_VK_W79_MESH_ZERO_PRIM_EXIT", v_W79MeshZeroPrimExitEnabled);
    const bool v_W79CsShflQuadEnabled = env_bool("RX_VK_W79_CS_SHFL_QUAD", v_W79ComputeMeshEnabled);
    put_b("RX_VK_W79_CS_SHFL_QUAD", v_W79CsShflQuadEnabled);
    const bool v_W79CsPack2IndirectEnabled = env_bool("RX_VK_W79_CS_PACK2_INDIRECT", v_W79ComputeMeshEnabled);
    put_b("RX_VK_W79_CS_PACK2_INDIRECT", v_W79CsPack2IndirectEnabled);
    const bool v_W79CsPrivSmemEnabled = env_bool("RX_VK_W79_CS_PRIV_SMEM", v_W79ComputeMeshEnabled);
    put_b("RX_VK_W79_CS_PRIV_SMEM", v_W79CsPrivSmemEnabled);
    const bool v_W82MeshAosVtxEnabled = env_bool("RX_VK_W82_MESH_AOS_VTX", false);
    put_b("RX_VK_W82_MESH_AOS_VTX", v_W82MeshAosVtxEnabled);
    const bool v_W82MeshInlineIdxEnabled = env_bool("RX_VK_W82_MESH_INLINE_IDX", (kAndroid ? true : false));
    put_b("RX_VK_W82_MESH_INLINE_IDX", v_W82MeshInlineIdxEnabled);
    const bool v_W83PanBurstMeshconvEnabled = env_bool("RX_VK_W83_PAN_BURST_MESHCONV", false);
    put_b("RX_VK_W83_PAN_BURST_MESHCONV", v_W83PanBurstMeshconvEnabled);
    const bool v_W79PredFuseEnabled = env_bool("RX_VK_W79_PRED_FUSE", (kAndroid ? true : false));
    put_b("RX_VK_W79_PRED_FUSE", v_W79PredFuseEnabled);
    const bool v_W79ExactMemoEnabled = env_bool("RX_VK_W79_EXACT_MEMO", (kAndroid ? true : false));
    put_b("RX_VK_W79_EXACT_MEMO", v_W79ExactMemoEnabled);
    const bool v_W79RoSsboNwEnabled = env_bool("RX_VK_W79_RO_SSBO_NW", (kAndroid ? true : false));
    put_b("RX_VK_W79_RO_SSBO_NW", v_W79RoSsboNwEnabled);
    const bool v_W79MainAluEnabled = env_bool("RX_VK_W79_MAIN_ALU", (kAndroid ? true : false));
    put_b("RX_VK_W79_MAIN_ALU", v_W79MainAluEnabled);
    const bool v_W79GgxSfuEnabled = env_bool("RX_VK_W79_GGX_SFU", true);
    put_b("RX_VK_W79_GGX_SFU", v_W79GgxSfuEnabled);
    const bool v_W79LoopGgxLicmEnabled = env_bool("RX_VK_W79_LOOP_GGX_LICM", true);
    put_b("RX_VK_W79_LOOP_GGX_LICM", v_W79LoopGgxLicmEnabled);
    const bool v_W79CseSfuOrderEnabled = env_bool("RX_VK_W79_CSE_SFU_ORDER", true);
    put_b("RX_VK_W79_CSE_SFU_ORDER", v_W79CseSfuOrderEnabled);
    const bool v_W79FswzImmEnabled = env_bool("RX_VK_W79_FSWZ_IMM", true);
    put_b("RX_VK_W79_FSWZ_IMM", v_W79FswzImmEnabled);
    const bool v_W79GradSingleMipEnabled = env_bool("RX_VK_W79_GRAD_SINGLE_MIP", true);
    put_b("RX_VK_W79_GRAD_SINGLE_MIP", v_W79GradSingleMipEnabled);
    const bool v_W79WarpUniformEnabled = env_bool("RX_VK_W79_WARP_UNIFORM", true);
    put_b("RX_VK_W79_WARP_UNIFORM", v_W79WarpUniformEnabled);
    const bool v_W82Ir3OptEnabled = env_bool("RX_VK_W82_IR3_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W82_IR3_OPT", v_W82Ir3OptEnabled);
    const bool v_W82VsXmadZeroBranchEnabled = env_bool("RX_VK_W82_VS_XMAD_NOBRANCH", v_W82Ir3OptEnabled);
    put_b("RX_VK_W82_VS_XMAD_NOBRANCH", v_W82VsXmadZeroBranchEnabled);
    const bool v_W82DomShflLdsEnabled = env_bool("RX_VK_W82_DOM_SHFL_LDS", v_W82Ir3OptEnabled);
    put_b("RX_VK_W82_DOM_SHFL_LDS", v_W82DomShflLdsEnabled);
    const bool v_W82Bounded16BitEnabled = env_bool("RX_VK_W82_BOUNDED_16BIT", false);
    put_b("RX_VK_W82_BOUNDED_16BIT", v_W82Bounded16BitEnabled);
    const bool v_W82FragVgprOptEnabled = env_bool("RX_VK_W82_FRAG_VGPR_OPT", v_W82Ir3OptEnabled);
    put_b("RX_VK_W82_FRAG_VGPR_OPT", v_W82FragVgprOptEnabled);
    const bool v_W82TexPrefetchOptEnabled = env_bool("RX_VK_W82_TEX_PREFETCH_OPT", v_W82Ir3OptEnabled);
    put_b("RX_VK_W82_TEX_PREFETCH_OPT", v_W82TexPrefetchOptEnabled);
    const bool v_W82SfuBarrierOptEnabled = env_bool("RX_VK_W82_SFU_BARRIER_OPT", v_W82Ir3OptEnabled);
    put_b("RX_VK_W82_SFU_BARRIER_OPT", v_W82SfuBarrierOptEnabled);
    const bool v_W82VgprMeshSpillEnabled = env_bool("RX_VK_W82_VGPR_MESH_SPILL", (kAndroid ? true : false));
    put_b("RX_VK_W82_VGPR_MESH_SPILL", v_W82VgprMeshSpillEnabled);
    const bool v_W82VgprSchedV2Enabled = env_bool("RX_VK_W82_VGPR_SCHED_V2", (kAndroid ? true : false));
    put_b("RX_VK_W82_VGPR_SCHED_V2", v_W82VgprSchedV2Enabled);
    const bool v_W82VgprCsGmRematEnabled = env_bool("RX_VK_W82_VGPR_CS_GM_REMAT", false);
    put_b("RX_VK_W82_VGPR_CS_GM_REMAT", v_W82VgprCsGmRematEnabled);
    const bool v_W82VgprLoopU16SamEnabled = env_bool("RX_VK_W82_VGPR_LOOP_U16_SAM", (kAndroid ? true : false));
    put_b("RX_VK_W82_VGPR_LOOP_U16_SAM", v_W82VgprLoopU16SamEnabled);
    const bool v_W82EarlyPreambleC1Enabled = env_bool("RX_VK_W82_EARLY_PREAMBLE_C1", (kAndroid ? true : false));
    put_b("RX_VK_W82_EARLY_PREAMBLE_C1", v_W82EarlyPreambleC1Enabled);
    const bool v_W82DynUboWinEnabled = env_bool("RX_VK_W82_DYN_UBO_WIN", false);
    put_b("RX_VK_W82_DYN_UBO_WIN", v_W82DynUboWinEnabled);
    const bool v_W82SplitTableSet1Enabled = env_bool("RX_VK_W82_SPLIT_TABLE_SET1", false);
    put_b("RX_VK_W82_SPLIT_TABLE_SET1", v_W82SplitTableSet1Enabled);
    const bool v_W82MemoCubemapRoEnabled = env_bool("RX_VK_W82_MEMO_CUBEMAP_RO", false);
    put_b("RX_VK_W82_MEMO_CUBEMAP_RO", v_W82MemoCubemapRoEnabled);
    const bool v_W83SparseBdaStoresEnabled = env_bool("RX_VK_W83_SPARSE_BDA_STORES", false);
    put_b("RX_VK_W83_SPARSE_BDA_STORES", v_W83SparseBdaStoresEnabled);
    const bool v_W83EarlyPreambleUnlockEnabled = env_bool("RX_VK_W83_EARLY_PREAMBLE_UNLOCK", false);
    put_b("RX_VK_W83_EARLY_PREAMBLE_UNLOCK", v_W83EarlyPreambleUnlockEnabled);
    const bool v_W83SparseBdaFastHiEnabled = env_bool("RX_VK_W83_SPARSE_BDA_FAST_HI", false);
    put_b("RX_VK_W83_SPARSE_BDA_FAST_HI", v_W83SparseBdaFastHiEnabled);
    const bool v_W83CsSubgroupCseEnabled = env_bool("RX_VK_W83_CS_SUBGROUP_CSE", (kAndroid ? true : false));
    put_b("RX_VK_W83_CS_SUBGROUP_CSE", v_W83CsSubgroupCseEnabled);
    const bool v_W83BoundedU16Enabled = env_bool("RX_VK_W83_BOUNDED_U16", false);
    put_b("RX_VK_W83_BOUNDED_U16", v_W83BoundedU16Enabled);
    const bool v_W84cCsEpUvec4Enabled = env_bool("RX_VK_W84C_CS_EP_UVEC4", false);
    put_b("RX_VK_W84C_CS_EP_UVEC4", v_W84cCsEpUvec4Enabled);
    const bool v_W84cCsLoadPrefetchEnabled = env_bool("RX_VK_W84C_CS_LOAD_PREFETCH", false);
    put_b("RX_VK_W84C_CS_LOAD_PREFETCH", v_W84cCsLoadPrefetchEnabled);
    const bool v_W84cCsWaveOverlapEnabled = env_bool("RX_VK_W84C_CS_WAVE_OVERLAP", (kAndroid ? true : false));
    put_b("RX_VK_W84C_CS_WAVE_OVERLAP", v_W84cCsWaveOverlapEnabled);
    const bool v_W84cMeshLoopStreamEnabled = env_bool("RX_VK_W84C_MESH_LOOP_STREAM", (kAndroid ? true : false));
    put_b("RX_VK_W84C_MESH_LOOP_STREAM", v_W84cMeshLoopStreamEnabled);
    const bool v_W84dBdaVpullQuantEnabled = env_bool("RX_VK_W84D_BDA_VPULL_QUANT", false);
    put_b("RX_VK_W84D_BDA_VPULL_QUANT", v_W84dBdaVpullQuantEnabled);
    const bool v_W84dSparseShift6Enabled = env_bool("RX_VK_W84D_SPARSE_SHIFT6", (kAndroid ? true : false));
    put_b("RX_VK_W84D_SPARSE_SHIFT6", v_W84dSparseShift6Enabled);
    const bool v_W84SinkAffinitySchedEnabled = env_bool("RX_VK_W84M_SINK_AFFINITY_SCHED", (kAndroid ? true : false));
    put_b("RX_VK_W84M_SINK_AFFINITY_SCHED", v_W84SinkAffinitySchedEnabled);
    const bool v_W84CubemapMemoTransientEnabled = env_bool("RX_VK_W84M_CUBEMAP_MEMO_TRANSIENT", (kAndroid ? true : false));
    put_b("RX_VK_W84M_CUBEMAP_MEMO_TRANSIENT", v_W84CubemapMemoTransientEnabled);
    const bool v_W86FsPhiSinkHoistEnabled = env_bool("RX_VK_W86_FS_PHI_SINK_HOIST", false);
    put_b("RX_VK_W86_FS_PHI_SINK_HOIST", v_W86FsPhiSinkHoistEnabled);
    const bool v_W86PbrIsamUboEnabled = env_bool("RX_VK_W86_PBR_ISAM_UBO", (kAndroid ? true : false));
    put_b("RX_VK_W86_PBR_ISAM_UBO", v_W86PbrIsamUboEnabled);
    const bool v_W86SparseSinkStoresEnabled = env_bool("RX_VK_W86_SPARSE_SINK_STORES", (kAndroid ? true : false));
    put_b("RX_VK_W86_SPARSE_SINK_STORES", v_W86SparseSinkStoresEnabled);
    const bool v_W86WarpShflNoLoopEnabled = env_bool("RX_VK_W86_WARP_SHFL_NO_LOOP", (kAndroid ? true : false));
    put_b("RX_VK_W86_WARP_SHFL_NO_LOOP", v_W86WarpShflNoLoopEnabled);
    const bool v_W86MeshDirectPack2Enabled = env_bool("RX_VK_W86_MESH_DIRECT_PACK2", (kAndroid ? true : false));
    put_b("RX_VK_W86_MESH_DIRECT_PACK2", v_W86MeshDirectPack2Enabled);
    const bool v_W88GuardedLoopOptEnabled = env_bool("RX_VK_W88_GUARDED_LOOP_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W88_GUARDED_LOOP_OPT", v_W88GuardedLoopOptEnabled);
    const bool v_W88SafeFp16RelaxedEnabled = env_bool("RX_VK_W88_SAFE_FP16_RELAXED", (kAndroid ? true : false));
    put_b("RX_VK_W88_SAFE_FP16_RELAXED", v_W88SafeFp16RelaxedEnabled);
    const bool v_W88MeshPack2BurstEnabled = env_bool("RX_VK_W88_MESH_PACK2_BURST", false);
    put_b("RX_VK_W88_MESH_PACK2_BURST", v_W88MeshPack2BurstEnabled);
    const bool v_W88CsUniformShflEnabled = env_bool("RX_VK_W88_CS_UNIFORM_SHFL", (kAndroid ? true : false));
    put_b("RX_VK_W88_CS_UNIFORM_SHFL", v_W88CsUniformShflEnabled);
    const bool v_W89DepthMdiUnblockEnabled = env_bool("RX_VK_W89_DEPTH_MDI_UNBLOCK", (kAndroid ? true : false));
    put_b("RX_VK_W89_DEPTH_MDI_UNBLOCK", v_W89DepthMdiUnblockEnabled);
    const bool v_W89CubemapMemoWakeEnabled = env_bool("RX_VK_W89_CUBEMAP_MEMO_WAKE", (kAndroid ? true : false));
    put_b("RX_VK_W89_CUBEMAP_MEMO_WAKE", v_W89CubemapMemoWakeEnabled);
    const bool v_W90MeshPack2FixedEnabled = env_bool("RX_VK_W90_MESH_PACK2_FIXED", false);
    put_b("RX_VK_W90_MESH_PACK2_FIXED", v_W90MeshPack2FixedEnabled);
    const bool v_W90FullscreenFuseEnabled = env_bool("RX_VK_W90_FULLSCREEN_FUSE", (kAndroid ? true : false));
    put_b("RX_VK_W90_FULLSCREEN_FUSE", v_W90FullscreenFuseEnabled);
    const bool v_W90CsUnifWakeEnabled = env_bool("RX_VK_W90_CS_UNIF_WAKE", false);
    put_b("RX_VK_W90_CS_UNIF_WAKE", v_W90CsUnifWakeEnabled);
    const bool v_W91MeshDeadAttrEnabled = env_bool("RX_VK_W91_MESH_DEAD_ATTR", (kAndroid ? true : false));
    put_b("RX_VK_W91_MESH_DEAD_ATTR", v_W91MeshDeadAttrEnabled);
    const bool v_W91VsUboWakeEnabled = env_bool("RX_VK_W91_VS_UBO_WAKE", (kAndroid ? true : false));
    put_b("RX_VK_W91_VS_UBO_WAKE", v_W91VsUboWakeEnabled);
    const bool v_W92CsUboSafeEnabled = env_bool("RX_VK_W92_CS_UBO_SAFE", false);
    put_b("RX_VK_W92_CS_UBO_SAFE", v_W92CsUboSafeEnabled);
    const bool v_W93PbrFp16ExpandEnabled = env_bool("RX_VK_W93_PBR_FP16_EXPAND", (kAndroid ? true : false));
    put_b("RX_VK_W93_PBR_FP16_EXPAND", v_W93PbrFp16ExpandEnabled);
    const bool v_W93CsPack2Fp16Enabled = env_bool("RX_VK_W93_CS_PACK2_FP16", false);
    put_b("RX_VK_W93_CS_PACK2_FP16", v_W93CsPack2Fp16Enabled);
    const bool v_W94VsFmaRelaxEnabled = env_bool("RX_VK_W94_VS_FMA_RELAX", (kAndroid ? true : false));
    put_b("RX_VK_W94_VS_FMA_RELAX", v_W94VsFmaRelaxEnabled);
    const bool v_W94TieredZeroOhEnabled = env_bool("RX_VK_W94_TIERED_ZERO_OH", (kAndroid ? true : false));
    put_b("RX_VK_W94_TIERED_ZERO_OH", v_W94TieredZeroOhEnabled);
    const bool v_W94CsFbOptEnabled = env_bool("RX_VK_W94_CS_FB_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W94_CS_FB_OPT", v_W94CsFbOptEnabled);
    const bool v_W95CubemapMemoExactEnabled = env_bool("RX_VK_W95_CUBEMAP_MEMO_EXACT", (kAndroid ? true : false));
    put_b("RX_VK_W95_CUBEMAP_MEMO_EXACT", v_W95CubemapMemoExactEnabled);
    const bool v_W96DepthBdaMdiEnabled = env_bool("RX_VK_W96_DEPTH_BDA_MDI", (kAndroid ? true : false));
    put_b("RX_VK_W96_DEPTH_BDA_MDI", v_W96DepthBdaMdiEnabled);
    const bool v_W96CsFp16AtomOptEnabled = env_bool("RX_VK_W96_CS_FP16_ATOM_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W96_CS_FP16_ATOM_OPT", v_W96CsFp16AtomOptEnabled);
    const bool v_W96CsBdaStoresEnabled = env_bool("RX_VK_W96_CS_BDA_STORES", (kAndroid ? true : false));
    put_b("RX_VK_W96_CS_BDA_STORES", v_W96CsBdaStoresEnabled);
    const bool v_W96VsVaryingF16AndMeshEnabled = env_bool("RX_VK_W96_VS_VARYING_F16_AND_MESH", (kAndroid ? true : false));
    put_b("RX_VK_W96_VS_VARYING_F16_AND_MESH", v_W96VsVaryingF16AndMeshEnabled);
    const bool v_W97FallbackMegaBurstEnabled = env_bool("RX_VK_W97_FALLBACK_MEGA_BURST", false);
    put_b("RX_VK_W97_FALLBACK_MEGA_BURST", v_W97FallbackMegaBurstEnabled);
    const bool v_W97CsPack2AndPageCseEnabled = env_bool("RX_VK_W97_CS_PACK2_AND_PAGE_CSE", (kAndroid ? true : false));
    put_b("RX_VK_W97_CS_PACK2_AND_PAGE_CSE", v_W97CsPack2AndPageCseEnabled);
    const bool v_W98CubemapF122FixEnabled = env_bool("RX_VK_W98_CUBEMAP_F122_FIX", (kAndroid ? true : false));
    put_b("RX_VK_W98_CUBEMAP_F122_FIX", v_W98CubemapF122FixEnabled);
    const bool v_W98FpSignSelectUnwrapEnabled = env_bool("RX_VK_W98_FP_SIGN_SELECT_UNWRAP", (kAndroid ? true : false));
    put_b("RX_VK_W98_FP_SIGN_SELECT_UNWRAP", v_W98FpSignSelectUnwrapEnabled);
    const bool v_W98CsSsboBoundedFp16Enabled = env_bool("RX_VK_W98_CS_SSBO_BOUNDED_FP16", (kAndroid ? true : false));
    put_b("RX_VK_W98_CS_SSBO_BOUNDED_FP16", v_W98CsSsboBoundedFp16Enabled);
    const bool v_W99SmartNanGuardEnabled = env_bool("RX_VK_W99_SMART_NAN_GUARD", false);
    put_b("RX_VK_W99_SMART_NAN_GUARD", v_W99SmartNanGuardEnabled);
    const bool v_W99MeshFallbackOptEnabled = env_bool("RX_VK_W99_MESH_FALLBACK_OPT", (kAndroid ? true : false));
    put_b("RX_VK_W99_MESH_FALLBACK_OPT", v_W99MeshFallbackOptEnabled);
    const bool v_W99PageCseExtEnabled = env_bool("RX_VK_W99_PAGE_CSE_EXT", (kAndroid ? true : false));
    put_b("RX_VK_W99_PAGE_CSE_EXT", v_W99PageCseExtEnabled);
    const bool v_W100RoEarlyZEnabled = env_bool("RX_VK_W100_RO_EARLY_Z", (kAndroid ? true : false));
    put_b("RX_VK_W100_RO_EARLY_Z", v_W100RoEarlyZEnabled);
    const bool v_W106CsFp16ExpandEnabled = env_bool("RX_VK_W106_CS_FP16_EXPAND", false);
    put_b("RX_VK_W106_CS_FP16_EXPAND", v_W106CsFp16ExpandEnabled);
    const bool v_W106CsSamFp16Enabled = env_bool("RX_VK_W106_CS_SAM_FP16", false);
    put_b("RX_VK_W106_CS_SAM_FP16", v_W106CsSamFp16Enabled);
    const bool v_W106FbPack2AtomCoalesceEnabled = env_bool("RX_VK_W106_FB_PACK2_ATOM_COALESCE", false);
    put_b("RX_VK_W106_FB_PACK2_ATOM_COALESCE", v_W106FbPack2AtomCoalesceEnabled);
    const bool v_W107FmaLoopFp16Enabled = env_bool("RX_VK_W107_FMA_LOOP_FP16", false);
    put_b("RX_VK_W107_FMA_LOOP_FP16", v_W107FmaLoopFp16Enabled);
    const bool v_W107FragExplicitSamFp16Enabled = env_bool("RX_VK_W107_FRAG_EXPLICIT_SAM_FP16", false);
    put_b("RX_VK_W107_FRAG_EXPLICIT_SAM_FP16", v_W107FragExplicitSamFp16Enabled);
    const bool v_W107SfuBoundedFwdFp16Enabled = env_bool("RX_VK_W107_SFU_BOUNDED_FWD_FP16", false);
    put_b("RX_VK_W107_SFU_BOUNDED_FWD_FP16", v_W107SfuBoundedFwdFp16Enabled);
    const bool v_W108FragSamFp16ExpandEnabled = env_bool("RX_VK_W108_FRAG_SAM_FP16_EXPAND", false);
    put_b("RX_VK_W108_FRAG_SAM_FP16_EXPAND", v_W108FragSamFp16ExpandEnabled);
    const bool v_W108FragFp16EpilogueEnabled = env_bool("RX_VK_W108_FRAG_FP16_EPILOGUE", false);
    put_b("RX_VK_W108_FRAG_FP16_EPILOGUE", v_W108FragFp16EpilogueEnabled);
    const bool v_W112MeshClipCullEnabled = env_bool("RX_VK_W112_MESH_CLIP_CULL", false);
    put_b("RX_VK_W112_MESH_CLIP_CULL", v_W112MeshClipCullEnabled);
    const bool v_W155FsFp16CloseEnabled = env_bool("RX_VK_W155_FS_FP16_CLOSE", false);
    put_b("RX_VK_W155_FS_FP16_CLOSE", v_W155FsFp16CloseEnabled);
    const bool v_W155FsFastMathEnabled = env_bool("RX_VK_W155_FS_FAST_MATH", false);
    put_b("RX_VK_W155_FS_FAST_MATH", v_W155FsFastMathEnabled);
    const bool v_W161MeshEpilogueOptEnabled = env_bool("RX_VK_W161_MESH_EPILOGUE_OPT", false);
    put_b("RX_VK_W161_MESH_EPILOGUE_OPT", v_W161MeshEpilogueOptEnabled);
    const bool v_W166MeshPack2SafeEnabled = env_bool("RX_VK_W166_MESH_PACK2_SAFE", false);
    put_b("RX_VK_W166_MESH_PACK2_SAFE", v_W166MeshPack2SafeEnabled);

    // ---- 2. emit_spirv.h switches ----
    put_b("RX_VK_W83_COMPACT_UNLOCK", env_bool("RX_VK_W83_COMPACT_UNLOCK", kAndroid));
    put_b("RX_VK_W84M_EARLY_PREAMBLE_SHIELD", env_bool("RX_VK_W84M_EARLY_PREAMBLE_SHIELD", kAndroid));
    put_b("RX_VK_W84M_BALLOT_FIRST_CSE", env_bool("RX_VK_W84M_BALLOT_FIRST_CSE", kAndroid));
    put_b("RX_VK_MESH_VFD", env_bool("RX_VK_MESH_VFD", kAndroid));
    put_b("RX_VK_W62_MESH_OPT", env_bool("RX_VK_W62_MESH_OPT", kAndroid));
    put_b("RX_VK_MESH_DIRECT_OUT", env_bool("RX_VK_MESH_DIRECT_OUT", kAndroid));
    put_b("RX_VK_MESH_PACK2", env_bool("RX_VK_MESH_PACK2", false));
    {
        // RX_VK_FS_FUSE: default 511 on Android, 0 elsewhere (+ bits from W78/W79/W90/W97)
        const char* e = std::getenv("RX_VK_FS_FUSE");
        uint64_t fs_fuse = (e && *e) ? std::strtoull(e, nullptr, 0) : (kAndroid ? 511ull : 0ull);
        put_i("RX_VK_FS_FUSE", static_cast<int64_t>(fs_fuse));
    }
    {
        const char* e = std::getenv("RX_VK_W76_CS_FUSE");
        uint64_t cs_fuse = (e && *e) ? std::strtoull(e, nullptr, 0) : (v_W76ComputeMeshOptEnabled ? 1ull : 0ull);
        put_i("RX_VK_W76_CS_FUSE", static_cast<int64_t>(cs_fuse));
    }

    // ---- 3. eden/shader_recompiler & vk_shader.cpp switches ----
    put_b("EDEN_NX2_GM_INLINE", env_bool("EDEN_NX2_GM_INLINE", true));
    put_b("EDEN_NX2_GM_LEGACY", env_bool("EDEN_NX2_GM_LEGACY", false));
    put_i("EDEN_NX2_GM_SPLIT", env_int("EDEN_NX2_GM_SPLIT", 0));
    put_b("EDEN_NX2_LOCAL_ZERO", env_bool("EDEN_NX2_LOCAL_ZERO", true));
    put_s("EDEN_NX2_TENSOR", env_str_norm("EDEN_NX2_TENSOR", true));
    put_b("EDEN_NX2_UNDEF_ZERO", env_bool("EDEN_NX2_UNDEF_ZERO", true));
    put_s("RX_VK_ALL_GLOBAL_PROGS", env_str_norm("RX_VK_ALL_GLOBAL_PROGS", true));
    put_b("RX_VK_ALLOW_CONTRACTION", env_bool("RX_VK_ALLOW_CONTRACTION", kAndroid));
    put_b("RX_VK_AUTO_EARLY_Z", env_bool("RX_VK_AUTO_EARLY_Z", true));
    put_i("RX_VK_BB_PAGE_CACHE", env_int("RX_VK_BB_PAGE_CACHE", 2));
    put_b("RX_VK_BLOCK_PROBE", env_bool_atoi("RX_VK_BLOCK_PROBE", false));
    put_b("RX_VK_CSE_CBUF_CROSS", env_bool("RX_VK_CSE_CBUF_CROSS", kAndroid));
    put_b("RX_VK_CSE_MEM", env_bool("RX_VK_CSE_MEM", true));
    put_b("RX_VK_DEPTH_ONLY_STRIP", env_bool("RX_VK_DEPTH_ONLY_STRIP", kAndroid));
    put_b("RX_VK_EARLY_FRAGMENT_TESTS", env_bool("RX_VK_EARLY_FRAGMENT_TESTS", true));
    put_b("RX_VK_FAST_MATH", env_bool_atoi("RX_VK_FAST_MATH", false));
    put_b("RX_VK_FOLD_CARRY_ADD", env_bool("RX_VK_FOLD_CARRY_ADD", kAndroid));
    put_b("RX_VK_FOLLOW_STORES", env_bool_atoi("RX_VK_FOLLOW_STORES", false));
    put_b("RX_VK_FP16_COLOR_SAM", env_bool("RX_VK_FP16_COLOR_SAM", true));
    put_b("RX_VK_FP16_COMPUTE", env_bool_atoi("RX_VK_FP16_COMPUTE", false));
    put_b("RX_VK_FP16_EPILOGUE", env_bool_eq1("RX_VK_FP16_EPILOGUE") || v_W108FragFp16EpilogueEnabled || v_W155FsFp16CloseEnabled);
    put_b("RX_VK_FP16_FRAG", env_bool_atoi("RX_VK_FP16_FRAG", false));
    put_b("RX_VK_FP16_PHI", env_bool("RX_VK_FP16_PHI", true));
    put_b("RX_VK_FP16_SFU", env_bool_eq1("RX_VK_FP16_SFU"));
    put_b("RX_VK_FP16_SFU_FRAG", env_bool_eq1("RX_VK_FP16_SFU_FRAG"));
    put_b("RX_VK_GM_ORIGINS_SCALE_FIX", env_bool("RX_VK_GM_ORIGINS_SCALE_FIX", kAndroid));
    put_b("RX_VK_GP_FAST32", env_bool_atoi("RX_VK_GP_FAST32", true));
    put_i("RX_VK_GP_TEST", env_int("RX_VK_GP_TEST", 3));
    put_b("RX_VK_HANDLE_TABLES", env_bool("RX_VK_HANDLE_TABLES", true));
    put_b("RX_VK_IF_CONVERT", env_bool("RX_VK_IF_CONVERT", true));
    put_i("RX_VK_IF_CONVERT_MAX_ALU", env_int("RX_VK_IF_CONVERT_MAX_ALU", 5));
    put_b("RX_VK_LAZY_GM_HELPERS", env_bool_atoi("RX_VK_LAZY_GM_HELPERS", true));
    put_b("RX_VK_LICM", env_bool("RX_VK_LICM", true));
    put_b("RX_VK_LICM_FULL", env_bool("RX_VK_LICM_FULL", true));
    put_b("RX_VK_LOCAL_MEM_OPT", env_bool("RX_VK_LOCAL_MEM_OPT", true));
    put_s("RX_VK_LOWER_SKIP", env_str_norm("RX_VK_LOWER_SKIP", true));
    put_b("RX_VK_MARKERS_V205", env_bool_atoi("RX_VK_MARKERS_V205", false));
    put_b("RX_VK_MESH_CONST1_FOLD", env_bool("RX_VK_MESH_CONST1_FOLD", kAndroid));
    put_b("RX_VK_MESH_CONTRACTION", env_bool("RX_VK_MESH_CONTRACTION", kAndroid));
    put_b("RX_VK_MESH_FB_OPT", env_bool("RX_VK_MESH_FB_OPT", kAndroid));
    put_b("RX_VK_MESH_FIRST", env_bool_atoi("RX_VK_MESH_FIRST", false));
    put_s("RX_VK_MESH_NOCULL", env_str_norm("RX_VK_MESH_NOCULL", true));
    put_b("RX_VK_MESH_SG_EPILOGUE", env_bool("RX_VK_MESH_SG_EPILOGUE", true));
    put_b("RX_VK_MESH_SMART_LM", env_bool_atoi("RX_VK_MESH_SMART_LM", kAndroid));
    put_b("RX_VK_MISS_LOG", env_bool_atoi("RX_VK_MISS_LOG", false));
    put_b("RX_VK_NARROW_PSB", env_bool("RX_VK_NARROW_PSB", kAndroid));
    put_s("RX_VK_NETWORK_KEEP", env_str_norm("RX_VK_NETWORK_KEEP", true));
    put_b("RX_VK_NO_F16", env_bool_atoi("RX_VK_NO_F16", false));
    put_b("RX_VK_PIN_SG64_ALL", env_bool_atoi("RX_VK_PIN_SG64_ALL", true));
    put_b("RX_VK_REDUX_CLUSTER", env_bool("RX_VK_REDUX_CLUSTER", true));
    put_b("RX_VK_SHFL_FAST_IDIOMS", env_bool("RX_VK_SHFL_FAST_IDIOMS", true));
    put_b("RX_VK_SLIM_RESOLVE_PAGE", env_bool("RX_VK_SLIM_RESOLVE_PAGE", kAndroid));
    put_b("RX_VK_STRIP_VFD_MESH", env_bool_atoi("RX_VK_STRIP_VFD_MESH", kAndroid));
    put_b("RX_VK_TERM_DEMOTE", env_bool("RX_VK_TERM_DEMOTE", true));
    put_b("RX_VK_VPC_PACK", env_bool("RX_VK_VPC_PACK", kAndroid));
    put_b("RX_VK_VS_CONTRACTION", env_bool("RX_VK_VS_CONTRACTION", true));
    put_b("RX_VK_W59_IR_OPT", env_bool("RX_VK_W59_IR_OPT", kAndroid));
    put_b("RX_VK_W60_IR_OPT", env_bool("RX_VK_W60_IR_OPT", kAndroid));
    put_b("RX_VK_W64_BCAST2", env_bool("RX_VK_W64_BCAST2", true));
    put_b("RX_VK_WG32_WARP32", env_bool_atoi("RX_VK_WG32_WARP32", true));

    // ---- 4. the game's render settings (kRenderSettings): never the rest of CLAYSONG_SET ----
    for (auto& [name, value] : render_settings_resolved()) put_s(name, std::move(value));

    // Sort lexicographically by canonical switch name (order-independent)
    std::sort(entries.begin(), entries.end(), [](const Entry& a, const Entry& b) {
        return std::strcmp(a.name, b.name) < 0;
    });

    // Domain tag + canonical sorted (name, kind, value) stream
    static constexpr char kTag[] = "CANON_SW_V1";
    add(kTag, sizeof(kTag) - 1);
    for (const Entry& e : entries) {
        add(e.name, std::strlen(e.name) + 1);
        add(&e.kind, sizeof(e.kind));
        if (e.kind == 0) {
            add(&e.iv, sizeof(e.iv));
        } else {
            const uint32_t len = static_cast<uint32_t>(e.sv.size());
            add(&len, sizeof(len));
            if (len) add(e.sv.data(), len);
        }
    }
}

} // namespace mkwvk::cache_key_canon
