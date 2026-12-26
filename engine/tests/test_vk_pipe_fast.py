"""RX_VK_PIPE_FAST (gpu/vk/pipe_fast.h): EDS3-aware 256x2 L1 pipeline cache, 128x2 loads cache, and direct key computation.

Cuts real vertex_info, target_write_mask, key_inputs, and pipeline_key from gpu/vk/vk_draw.cpp, compiles
gpu/vk/pipe_fast.h + gpu/vk/draw_key.h against stub runtime types, verifies bit-exact compute_pipeline_key ==
draw_key.h::pipeline_key across all 16 EDS3 flag combinations, mesh/fallback vs graphics, active vs inactive
vloads_mask attributes, divisor[0..15], write_masks, ABA safety on Program*, 256x2 MRU eviction, dynamic state
non-invalidation under EDS3, a 1,500-draw randomized trace vs oracle, source wiring, and 9 broken variants.

python -I -B tests/test_vk_pipe_fast.py [--cxx clang++] [--headers <Vulkan headers>]
"""
import argparse
import glob
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from srccut import block  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]

MUST_FAIL = (
    "skip_divisor_check",
    "skip_nvattr_check",
    "ignore_prog_variant",
    "ignore_eds3_blend_in_key",
    "ignore_blend_en_upper_bits",
    "ignore_write_masks",
    "ignore_depth_format",
    "ignore_poly_mode_in_key",
    "ignore_active_vattr_check",
    "broken_mru_evict_mru",
)


def fail(what):
    raise SystemExit("FAIL: " + what)


def find_vulkan_headers(explicit):
    if explicit:
        return explicit
    env = os.environ.get("CLAYSONG_VULKAN_HEADERS")
    if env and (Path(env) / "vulkan" / "vulkan_core.h").exists():
        return Path(env)
    local = os.environ.get("LOCALAPPDATA")
    if local:
        pattern = str(Path(local) / "claysong-dev" / "tools-store" / "*" / "tools" / "cpm" / "vulkanheaders" / "*" / "include")
        for match in sorted(glob.glob(pattern), reverse=True):
            if (Path(match) / "vulkan" / "vulkan_core.h").exists():
                return Path(match)
    for p in ("/usr/include", "/usr/local/include"):
        if (Path(p) / "vulkan" / "vulkan_core.h").exists():
            return Path(p)
    return None


def nvn_types_from_header(src):
    nvn = (src / "gpu" / "render" / "rx_nvn.h").read_text(encoding="utf-8")
    names = ("nvn_color_st", "nvn_chmask_st", "nvn_blend_st", "nvn_ms_st", "nvn_poly_st", "nvn_vs_st")
    out = []
    for name in names:
        m = re.search(r"(?m)^typedef struct \{[^\n]*\} %s;" % name, nvn)
        if not m:
            fail("missing %s in gpu/render/rx_nvn.h" % name)
        out.append(m.group(0))
    return "\n".join(out)


HARNESS = r"""
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <unordered_map>
#include <vector>

#include "draw_key.h"
#include "pipe_fast.h"

namespace Shader {
struct LoadsMask {
    uint16_t mask = 0;
    bool Generic(size_t i) const { return i < 16 && ((mask >> i) & 1u) != 0; }
};

struct Info {
    LoadsMask loads{};
    bool stores_frag_color[8]{};
    uint8_t frag_color_components[8]{};
};
} // namespace Shader

namespace mkwvk {

@NVN_TYPES@

struct Stage {
    VkShaderStageFlagBits vk_stage = VK_SHADER_STAGE_VERTEX_BIT;
    Shader::Info info{};
};

struct Program {
    uint64_t key = 0;
    uint64_t variant = 0;
    bool mesh = false;
    bool fallback = false;
    std::vector<Stage> stages{};
};

struct NvnState {
    nvn_blend_st blend[8]{};
    nvn_color_st color{};
    nvn_chmask_st chmask{0xffffffffu};
    nvn_ms_st ms{};
    nvn_poly_st poly{};
    uint32_t vattr[16]{};
    int nvattr = 0;
    nvn_vs_st vstream[16]{};
    bool depth_clamp = false;
};

struct Targets {
    VkFormat color_format[8]{};
    VkFormat depth_format = VK_FORMAT_UNDEFINED;
    int n = 0;
    VkSampleCountFlagBits samples = VK_SAMPLE_COUNT_1_BIT;
};

struct Device {
    bool eds3_blend = false;
    bool eds3_polygon = false;
    bool eds3_clamp = false;
    bool eds3_a2c = false;
};
Device dev;
inline bool chmask0_no_fs_on() { return false; }
inline bool chmask_all_zero(int, uint32_t) { return false; }
inline bool program_can_strip_fs(const Program&) { return false; }
inline bool nonpoint_strip_ps_on() { return false; }
inline bool program_can_strip_ps(const Program&, int, uint32_t) { return false; }
inline bool early_z_ro_for(const Program&, const NvnState&, const Targets&) { return false; }

struct PipeEntry {
    uint64_t id = 0;
    bool ready = false;
};

@TARGET_WRITE_MASK@
@VERTEX_INFO@
@KEY_INPUTS@
@PIPELINE_KEY@

} // namespace mkwvk

using namespace mkwvk;

static int g_fails = 0;
#define CHECK(cond)                                                                                   \
    do {                                                                                              \
        if (!(cond)) {                                                                                \
            std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #cond);                              \
            ++g_fails;                                                                                \
        }                                                                                             \
    } while (0)

static uint64_t xorshift64(uint64_t& s) {
    s ^= s >> 12;
    s ^= s << 25;
    s ^= s >> 27;
    return s * 0x2545F4914F6CDD1Dull;
}

static Program make_program(uint64_t key, uint64_t var, bool mesh, bool fallback, uint16_t vloads,
                            uint8_t stores_mask, const uint8_t comps[8]) {
    Program p;
    p.key = key;
    p.variant = var;
    p.mesh = mesh;
    p.fallback = fallback;
    if (!mesh) {
        Stage vs;
        vs.vk_stage = fallback ? VK_SHADER_STAGE_COMPUTE_BIT : VK_SHADER_STAGE_VERTEX_BIT;
        vs.info.loads.mask = vloads;
        p.stages.push_back(vs);
    } else {
        Stage ms;
        ms.vk_stage = VK_SHADER_STAGE_MESH_BIT_EXT;
        p.stages.push_back(ms);
    }
    Stage fs;
    fs.vk_stage = VK_SHADER_STAGE_FRAGMENT_BIT;
    for (int i = 0; i < 8; i++) {
        fs.info.stores_frag_color[i] = ((stores_mask >> i) & 1u) != 0;
        fs.info.frag_color_components[i] = comps ? comps[i] : 0xFu;
    }
    p.stages.push_back(fs);
    return p;
}

static void check_key_equivalence() {
    static constexpr VkPrimitiveTopology topos[] = {
        VK_PRIMITIVE_TOPOLOGY_POINT_LIST,
        VK_PRIMITIVE_TOPOLOGY_LINE_LIST,
        VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
        VK_PRIMITIVE_TOPOLOGY_PATCH_LIST,
    };
    static constexpr VkSampleCountFlagBits samples[] = {
        VK_SAMPLE_COUNT_1_BIT, VK_SAMPLE_COUNT_2_BIT, VK_SAMPLE_COUNT_4_BIT, VK_SAMPLE_COUNT_8_BIT,
    };
    static constexpr VkFormat fmts[] = {
        VK_FORMAT_UNDEFINED, VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_B8G8R8A8_SRGB,
        VK_FORMAT_R16G16B16A16_SFLOAT, VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_FORMAT_R32_UINT,
    };
    pipe_fast::StateT<PipeEntry> st;
    uint64_t rng = 0x123456789abcdef0ull;
    const uint8_t comps[8]{0xFu, 0x7u, 0x3u, 0x0u, 0xAu, 0x5u, 0xCu, 0xFu};

    for (int eds = 0; eds < 16; eds++) {
        dev.eds3_blend = (eds & 1) != 0;
        dev.eds3_polygon = (eds & 2) != 0;
        dev.eds3_clamp = (eds & 4) != 0;
        dev.eds3_a2c = (eds & 8) != 0;
        const uint8_t eds_mask = pipe_fast::make_eds_mask(dev.eds3_blend, dev.eds3_polygon, dev.eds3_clamp, dev.eds3_a2c);

        for (int mode = 0; mode < 3; mode++) {
            const bool mesh = (mode == 1);
            const bool fb = (mode == 2);
            const uint16_t vloads = (uint16_t)(xorshift64(rng) & 0xFFFFu);
            Program p = make_program(xorshift64(rng), xorshift64(rng), mesh, fb, vloads, 0xDBu, comps);

            for (int n = -1; n <= 9; n++) {
                NvnState s{};
                s.nvattr = (int)(xorshift64(rng) % 20);
                for (int i = 0; i < 16; i++) {
                    s.vattr[i] = (uint32_t)xorshift64(rng);
                    s.vstream[i].divisor = (uint32_t)(xorshift64(rng) % 5);
                }
                s.color.blend_en = (uint32_t)(xorshift64(rng) & 0xFFu);
                s.chmask.mask = (uint32_t)xorshift64(rng);
                s.poly.mode = (uint32_t)(xorshift64(rng) & 3u);
                s.depth_clamp = (xorshift64(rng) & 1u) != 0;
                s.ms.a2c = (uint8_t)(xorshift64(rng) & 0xFFu);
                for (int i = 0; i < 8; i++) {
                    uint64_t b = xorshift64(rng);
                    std::memcpy(&s.blend[i], &b, 8);
                }
                Targets at{};
                at.n = n;
                at.samples = samples[xorshift64(rng) % 4];
                at.depth_format = (xorshift64(rng) & 1u) ? VK_FORMAT_D32_SFLOAT : VK_FORMAT_D24_UNORM_S8_UINT;
                for (int i = 0; i < 8 && i < n; i++) {
                    at.color_format[i] = fmts[xorshift64(rng) % 6];
                }
                const VkPrimitiveTopology topo = topos[xorshift64(rng) % 4];
                const int topo_c = topology_class(topo);

                const uint64_t want = pipeline_key(p, s, at, topo);
                const uint64_t got = pipe_fast::compute_pipeline_key(st, p, s, at, topo_c, eds_mask);
                CHECK(got == want);
                const uint8_t eds_mask_ps = pipe_fast::make_eds_mask(dev.eds3_blend, dev.eds3_polygon, dev.eds3_clamp, dev.eds3_a2c, false, true);
                CHECK(pipe_fast::compute_pipeline_key(st, p, s, at, topo_c, eds_mask_ps) ==
                      ((n < 0 || n > 8) ? 0ull : pipe_fast::key_mix(want, 0x6e6f7073ull)));
                const uint8_t eds_mask_ez = pipe_fast::make_eds_mask(dev.eds3_blend, dev.eds3_polygon, dev.eds3_clamp, dev.eds3_a2c, false, false, true);
                CHECK(pipe_fast::compute_pipeline_key(st, p, s, at, topo_c, eds_mask_ez) ==
                      ((n < 0 || n > 8) ? 0ull : pipe_fast::key_mix(want, 0x657a726full)));
            }
        }
    }
}

static void check_eds3_and_masks() {
    const uint8_t comps[8]{0x7u, 0xFu, 0x0u, 0xFu, 0xFu, 0xFu, 0xFu, 0xFu};
    // Graphics program: loads attrs 0 and 2 (mask 0b101), writes targets 0 (RGB), 1 (RGBA), leaves 2 unwritten.
    Program gfx = make_program(0x1111ull, 0x2222ull, false, false, 0x0005u, 0x03u, comps);
    Program mesh = make_program(0x3333ull, 0x4444ull, true, false, 0xFFFFu, 0xFFu, comps);
    Program fb = make_program(0x5555ull, 0x6666ull, false, true, 0xFFFFu, 0xFFu, comps);

    NvnState s{};
    s.nvattr = 3;
    s.vattr[0] = 0x101u;
    s.vattr[1] = 0x202u;
    s.vattr[2] = 0x303u;
    s.vstream[0].divisor = 1;
    s.vstream[14].divisor = 2;
    s.color.blend_en = 0x82u; // target 1 enabled, target 0 disabled, bit 7 set (> n)
    s.chmask.mask = 0x0000FF77u;
    s.poly.mode = 1;
    s.depth_clamp = false;
    s.ms.a2c = 1;
    uint64_t b0 = 0xAAAABBBBCCCCDDDDull, b1 = 0x1111222233334444ull;
    std::memcpy(&s.blend[0], &b0, 8);
    std::memcpy(&s.blend[1], &b1, 8);

    Targets at{};
    at.n = 2;
    at.samples = VK_SAMPLE_COUNT_1_BIT;
    at.color_format[0] = VK_FORMAT_R8G8B8A8_UNORM;
    at.color_format[1] = VK_FORMAT_R16G16B16A16_SFLOAT;
    at.depth_format = VK_FORMAT_D32_SFLOAT;

    // 1. All EDS3 ON: blend, chmask, poly, depth_clamp, a2c, inactive vattr[1], and nvattr 3->5 must NOT invalidate L1.
    {
        dev.eds3_blend = dev.eds3_polygon = dev.eds3_clamp = dev.eds3_a2c = true;
        const uint8_t eds = pipe_fast::make_eds_mask(true, true, true, true);
        pipe_fast::StateT<PipeEntry> st;
        PipeEntry pe{1, true};
        uint16_t vl = 0;
        uint32_t fwm = 0;
        const uint64_t k0 = pipe_fast::compute_pipeline_key(st, gfx, s, at, 2, eds, &vl, &fwm);
        CHECK(vl == 0x0005u);
        pipe_fast::store(st, &pe, gfx, s, at, 2, eds, vl, fwm);
        CHECK(pipe_fast::lookup(st, gfx, s, at, 2, eds) == &pe);

        NvnState s2 = s;
        s2.vattr[1] = 0x999999u;       // inactive in vloads_mask
        s2.nvattr = 10;                // still >= all active bits (0, 2)
        s2.color.blend_en = 0xFFu;     // dynamic under eds3_blend
        s2.chmask.mask = 0u;           // dynamic under eds3_blend
        std::memset(s2.blend, 0x5A, sizeof s2.blend);
        s2.poly.mode = 2;              // dynamic under eds3_polygon
        s2.depth_clamp = true;         // dynamic under eds3_clamp
        s2.ms.a2c = 0;                 // dynamic under eds3_a2c
        Targets at2 = at;
        at2.color_format[2] = VK_FORMAT_R32_SFLOAT; // index >= n (unused)
        CHECK(pipe_fast::compute_pipeline_key(st, gfx, s2, at2, 2, eds) == k0);
        CHECK(pipe_fast::lookup(st, gfx, s2, at2, 2, eds) == &pe);

        // Active vattr[2] change MUST miss L1
        NvnState s3 = s;
        s3.vattr[2] ^= 1u;
        CHECK(pipe_fast::lookup(st, gfx, s3, at, 2, eds) == nullptr);

        // nvattr crossing active bit 2 (3 -> 2) MUST miss L1
        NvnState s4 = s;
        s4.nvattr = 2;
        CHECK(pipe_fast::lookup(st, gfx, s4, at, 2, eds) == nullptr);

        // Any divisor[0..15] change MUST miss L1 for graphics
        NvnState s5 = s;
        s5.vstream[15].divisor = 7;
        CHECK(pipe_fast::lookup(st, gfx, s5, at, 2, eds) == nullptr);

        // Depth format change (even on an L1 set collision) MUST miss L1
        Targets at3 = at;
        const uint32_t gfx_set = pipe_fast::l1_set_index(
            (uint64_t)(uintptr_t)&gfx, gfx.key, gfx.variant, 2, (uint32_t)at.samples, (uint8_t)at.n,
            (uint32_t)at.depth_format, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u);
        uint32_t col_df = (uint32_t)VK_FORMAT_D16_UNORM;
        while (col_df == (uint32_t)at.depth_format ||
               pipe_fast::l1_set_index(
                   (uint64_t)(uintptr_t)&gfx, gfx.key, gfx.variant, 2, (uint32_t)at.samples, (uint8_t)at.n,
                   col_df, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u) != gfx_set) {
            col_df++;
        }
        at3.depth_format = (VkFormat)col_df;
        CHECK(pipe_fast::lookup(st, gfx, s, at3, 2, eds) == nullptr);
    }

    // 2. Mesh & fallback programs: ALL vattr, nvattr, divisor[0..15] ignored!
    for (Program* mp : {&mesh, &fb}) {
        dev.eds3_blend = dev.eds3_polygon = dev.eds3_clamp = dev.eds3_a2c = true;
        const uint8_t eds = pipe_fast::make_eds_mask(true, true, true, true);
        pipe_fast::StateT<PipeEntry> st;
        PipeEntry pe{2, true};
        uint16_t vl = 0;
        uint32_t fwm = 0;
        const uint64_t km = pipe_fast::compute_pipeline_key(st, *mp, s, at, 2, eds, &vl, &fwm);
        CHECK(vl == 0u);
        pipe_fast::store(st, &pe, *mp, s, at, 2, eds, vl, fwm);
        NvnState sm = s;
        sm.nvattr = 0;
        for (int i = 0; i < 16; i++) {
            sm.vattr[i] ^= 0xDEADBEEFu;
            sm.vstream[i].divisor = (uint32_t)(i + 3);
        }
        CHECK(pipe_fast::compute_pipeline_key(st, *mp, sm, at, 2, eds) == km);
        CHECK(pipe_fast::lookup(st, *mp, sm, at, 2, eds) == &pe);
    }

    // 3. EDS3 all OFF: blend_en (incl. upper bits), active blend[i], write_masks, poly, clamp, a2c!
    {
        dev.eds3_blend = dev.eds3_polygon = dev.eds3_clamp = dev.eds3_a2c = false;
        const uint8_t eds = pipe_fast::make_eds_mask(false, false, false, false);
        pipe_fast::StateT<PipeEntry> st;
        PipeEntry pe{3, true};
        uint16_t vl = 0;
        uint32_t fwm = 0;
        const uint64_t kb = pipe_fast::compute_pipeline_key(st, gfx, s, at, 2, eds, &vl, &fwm);
        pipe_fast::store(st, &pe, gfx, s, at, 2, eds, vl, fwm);
        CHECK(pipe_fast::lookup(st, gfx, s, at, 2, eds) == &pe);

        // Inactive blend[0] (blend_en bit 0 is 0) and unwritten chmask bits (target 0 bit 3, targets >= n) do NOT miss!
        NvnState sb = s;
        std::memset(&sb.blend[0], 0x12, 8);
        std::memset(&sb.blend[2], 0x34, 8);
        sb.chmask.mask |= 0xFFFF0008u; // target 0 alpha (unwritten by shader), targets 4..7 (>= n)
        CHECK(pipe_fast::compute_pipeline_key(st, gfx, sb, at, 2, eds) == kb);
        CHECK(pipe_fast::lookup(st, gfx, sb, at, 2, eds) == &pe);

        // Active blend[1] change MUST miss
        NvnState sb1 = s;
        uint64_t b1_new = b1 ^ 1ull;
        std::memcpy(&sb1.blend[1], &b1_new, 8);
        CHECK(pipe_fast::lookup(st, gfx, sb1, at, 2, eds) == nullptr);

        // Upper blend_en bit change MUST miss (affects key!)
        NvnState sb2 = s;
        sb2.color.blend_en ^= 0x40u;
        CHECK(pipe_fast::lookup(st, gfx, sb2, at, 2, eds) == nullptr);

        // Active chmask bit change MUST miss
        NvnState sb3 = s;
        sb3.chmask.mask ^= 0x1u;
        CHECK(pipe_fast::lookup(st, gfx, sb3, at, 2, eds) == nullptr);

        // poly.mode, depth_clamp, a2c MUST miss
        NvnState sb4 = s;
        sb4.poly.mode ^= 1u;
        CHECK(pipe_fast::lookup(st, gfx, sb4, at, 2, eds) == nullptr);
        NvnState sb5 = s;
        sb5.depth_clamp = !sb5.depth_clamp;
        CHECK(pipe_fast::lookup(st, gfx, sb5, at, 2, eds) == nullptr);
        NvnState sb6 = s;
        sb6.ms.a2c ^= 1u;
        CHECK(pipe_fast::lookup(st, gfx, sb6, at, 2, eds) == nullptr);
    }
}

static void check_aba_and_mru() {
    const uint8_t eds = pipe_fast::make_eds_mask(true, true, true, true);
    const uint8_t comps[8]{0xFu, 0xFu, 0xFu, 0xFu, 0xFu, 0xFu, 0xFu, 0xFu};
    pipe_fast::StateT<PipeEntry> st;
    NvnState s{};
    Targets at{};
    at.n = 1;
    at.samples = VK_SAMPLE_COUNT_1_BIT;
    at.color_format[0] = VK_FORMAT_R8G8B8A8_UNORM;

    // 1. ABA safety on Program* reuse: same address, different key or different variant
    Program p = make_program(0x1000ull, 0x1ull, false, false, 0x0001u, 0x01u, comps);
    PipeEntry pe_a{10, true};
    uint16_t vl = 0;
    uint32_t fwm = 0;
    (void)pipe_fast::compute_pipeline_key(st, p, s, at, 2, eds, &vl, &fwm);
    CHECK(vl == 0x0001u);
    pipe_fast::store(st, &pe_a, p, s, at, 2, eds, vl, fwm);
    CHECK(pipe_fast::lookup(st, p, s, at, 2, eds) == &pe_a);

    const uint32_t s_a = pipe_fast::l1_set_index(
        (uint64_t)(uintptr_t)&p, p.key, p.variant, 2, (uint32_t)at.samples, (uint8_t)at.n,
        (uint32_t)at.depth_format, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u);
    uint64_t colliding_var = 0x2ull;
    while (pipe_fast::l1_set_index(
               (uint64_t)(uintptr_t)&p, p.key, colliding_var, 2, (uint32_t)at.samples, (uint8_t)at.n,
               (uint32_t)at.depth_format, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u) != s_a) {
        colliding_var++;
    }
    p.variant = colliding_var;
    CHECK(pipe_fast::lookup(st, p, s, at, 2, eds) == nullptr);
    p.stages[0].info.loads.mask = 0x0003u;
    (void)pipe_fast::compute_pipeline_key(st, p, s, at, 2, eds, &vl, &fwm);
    CHECK(vl == 0x0003u); // LoadsEntry missed due to variant change!

    uint64_t colliding_key = 0x2000ull;
    p.variant = 0x1ull;
    while (pipe_fast::l1_set_index(
               (uint64_t)(uintptr_t)&p, colliding_key, p.variant, 2, (uint32_t)at.samples, (uint8_t)at.n,
               (uint32_t)at.depth_format, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u) != s_a) {
        colliding_key++;
    }
    p.key = colliding_key;
    CHECK(pipe_fast::lookup(st, p, s, at, 2, eds) == nullptr);
    (void)pipe_fast::compute_pipeline_key(st, p, s, at, 2, eds, &vl, &fwm);
    CHECK(vl == 0x0003u); // LoadsEntry missed due to key change!

    // 2. 256x2 MRU eviction: find 3 programs mapping to the exact same L1 set!
    Program pa = make_program(0xAA00ull, 1ull, false, false, 0x1u, 1u, comps);
    const uint32_t target_set = pipe_fast::l1_set_index(
        (uint64_t)(uintptr_t)&pa, pa.key, pa.variant, 2, (uint32_t)at.samples, (uint8_t)at.n,
        (uint32_t)at.depth_format, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u);
    std::vector<std::unique_ptr<Program>> pool;
    for (uint64_t k = 1; pool.size() < 2; k++) {
        auto cand = std::make_unique<Program>(make_program(0xCC0000ull + k, 1ull, false, false, 0x1u, 1u, comps));
        const uint32_t set = pipe_fast::l1_set_index(
            (uint64_t)(uintptr_t)cand.get(), cand->key, cand->variant, 2, (uint32_t)at.samples, (uint8_t)at.n,
            (uint32_t)at.depth_format, eds, 1u, (uint32_t)at.color_format[0], 0u, 0u, 0u, 0u);
        if (set == target_set) pool.push_back(std::move(cand));
    }
    Program& pb = *pool[0];
    Program& pc = *pool[1];
    PipeEntry pe1{101, true}, pe2{102, true}, pe3{103, true};
    pipe_fast::store(st, &pe1, pa, s, at, 2, eds, 0x1u, 0xFu);
    pipe_fast::store(st, &pe2, pb, s, at, 2, eds, 0x1u, 0xFu);
    // Both pa and pb must hit; looking up pa makes pa MRU and pb LRU!
    CHECK(pipe_fast::lookup(st, pb, s, at, 2, eds) == &pe2);
    CHECK(pipe_fast::lookup(st, pa, s, at, 2, eds) == &pe1);
    // Storing pc MUST evict pb (LRU), keeping pa (MRU)!
    pipe_fast::store(st, &pe3, pc, s, at, 2, eds, 0x1u, 0xFu);
    CHECK(pipe_fast::lookup(st, pa, s, at, 2, eds) == &pe1);
    CHECK(pipe_fast::lookup(st, pc, s, at, 2, eds) == &pe3);
    CHECK(pipe_fast::lookup(st, pb, s, at, 2, eds) == nullptr);
}

static void check_randomized_trace() {
    static constexpr VkPrimitiveTopology topos[] = {
        VK_PRIMITIVE_TOPOLOGY_POINT_LIST,
        VK_PRIMITIVE_TOPOLOGY_LINE_LIST,
        VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
        VK_PRIMITIVE_TOPOLOGY_PATCH_LIST,
    };
    static constexpr VkFormat fmts[] = {
        VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_B8G8R8A8_SRGB,
        VK_FORMAT_R16G16B16A16_SFLOAT, VK_FORMAT_R32_SFLOAT,
    };
    std::vector<Program> progs;
    for (int i = 0; i < 24; i++) {
        uint8_t comps[8];
        for (int j = 0; j < 8; j++) comps[j] = (uint8_t)((i + j) & 0xFu);
        progs.push_back(make_program(
            0x90000000ull + (uint64_t)i * 17ull,
            (uint64_t)(i % 4),
            (i % 5) == 0,
            (i % 7) == 0,
            (uint16_t)(0x10Fu ^ (i * 19u)),
            (uint8_t)(0xFFu ^ (i & 3u)),
            comps));
    }

    uint64_t rng = 0xCAFEBABE12345678ull;
    struct DrawTpl {
        size_t prog_idx;
        NvnState s;
        Targets at;
        VkPrimitiveTopology topo;
    };
    std::vector<DrawTpl> pool;
    pool.reserve(600);
    for (int i = 0; i < 600; i++) {
        DrawTpl d{};
        d.prog_idx = (size_t)(xorshift64(rng) % progs.size());
        d.s.nvattr = (int)(xorshift64(rng) % 6) + 2;
        for (int j = 0; j < 16; j++) {
            d.s.vattr[j] = (uint32_t)(xorshift64(rng) % 3);
            d.s.vstream[j].divisor = (uint32_t)(xorshift64(rng) % 2);
        }
        d.s.color.blend_en = (uint32_t)(xorshift64(rng) & 0xFu);
        d.s.chmask.mask = (uint32_t)(xorshift64(rng) & 0xFFu);
        d.s.poly.mode = (uint32_t)(xorshift64(rng) & 1u);
        d.s.depth_clamp = (xorshift64(rng) & 1u) != 0;
        d.s.ms.a2c = (uint8_t)(xorshift64(rng) & 1u);
        for (int j = 0; j < 8; j++) {
            uint64_t b = xorshift64(rng) % 2ull;
            std::memcpy(&d.s.blend[j], &b, 8);
        }
        d.at.n = (int)(xorshift64(rng) % 3) + 1;
        d.at.samples = (xorshift64(rng) & 1u) ? VK_SAMPLE_COUNT_1_BIT : VK_SAMPLE_COUNT_4_BIT;
        d.at.depth_format = (xorshift64(rng) & 1u) ? VK_FORMAT_D32_SFLOAT : VK_FORMAT_UNDEFINED;
        for (int j = 0; j < d.at.n; j++) d.at.color_format[j] = fmts[xorshift64(rng) % 4];
        d.topo = topos[xorshift64(rng) % 4];
        pool.push_back(d);
    }

    for (int eds_regime = 0; eds_regime < 2; eds_regime++) {
        dev.eds3_blend = (eds_regime == 1);
        dev.eds3_polygon = (eds_regime == 1);
        dev.eds3_clamp = (eds_regime == 1);
        dev.eds3_a2c = (eds_regime == 1);
        const uint8_t eds = pipe_fast::make_eds_mask(dev.eds3_blend, dev.eds3_polygon, dev.eds3_clamp, dev.eds3_a2c);

        pipe_fast::StateT<PipeEntry> st;
        std::unordered_map<uint64_t, std::unique_ptr<PipeEntry>> oracle;
        uint64_t next_id = 1;
        uint64_t l1_hits = 0, mine_hits = 0;

        for (int step = 0; step < 1500; step++) {
            // Mix hot subset (idx < 32) and full 600-draw pool (causes L1 evictions -> mine hits)
            const size_t idx = (step % 3 == 0) ? (size_t)(xorshift64(rng) % 24) : (size_t)(xorshift64(rng) % pool.size());
            const DrawTpl& tpl = pool[idx];
            const Program& p = progs[tpl.prog_idx];
            NvnState s = tpl.s;
            if (eds_regime == 1 && (step & 1)) {
                // Perturb dynamic state when EDS3 is active; must still hit L1 when resident!
                s.chmask.mask ^= 0xFFFFu;
                s.poly.mode ^= 1u;
                s.depth_clamp = !s.depth_clamp;
                s.ms.a2c ^= 1u;
            }
            const Targets& at = tpl.at;
            const VkPrimitiveTopology topo = tpl.topo;
            const int topo_c = topology_class(topo);

            const uint64_t oracle_key = pipeline_key(p, s, at, topo);
            PipeEntry* got = pipe_fast::lookup(st, p, s, at, topo_c, eds);
            if (got) {
                l1_hits++;
                auto it = oracle.find(oracle_key);
                CHECK(it != oracle.end() && it->second.get() == got);
            } else {
                uint16_t vl = 0;
                uint32_t fwm = 0;
                const uint64_t fast_key = pipe_fast::compute_pipeline_key(st, p, s, at, topo_c, eds, &vl, &fwm);
                CHECK(fast_key == oracle_key);
                if (auto m = st.mine.find(fast_key); m != st.mine.end()) {
                    mine_hits++;
                    got = m->second;
                    auto it = oracle.find(oracle_key);
                    CHECK(it != oracle.end() && it->second.get() == got);
                } else {
                    auto& slot = oracle[oracle_key];
                    if (!slot) slot = std::make_unique<PipeEntry>(PipeEntry{next_id++, true});
                    got = slot.get();
                    st.mine[fast_key] = got;
                }
                pipe_fast::store(st, got, p, s, at, topo_c, eds, vl, fwm);
            }
        }
        CHECK(l1_hits > 0 && mine_hits > 0);
    }
}

int main() {
    check_key_equivalence();
    check_eds3_and_masks();
    check_aba_and_mru();
    check_randomized_trace();
    if (g_fails) {
        std::fprintf(stderr, "FAILED %d checks\n", g_fails);
        return 1;
    }
    std::printf("PASS: gpu/vk/pipe_fast.h verified (EDS3, mesh/fallback, vloads/divisor/write_masks, ABA, 256x2 MRU, 3000-draw oracle)\n");
    return 0;
}
"""


def mutate_header(text, variant):
    if not variant:
        return text
    subs = {
        "skip_divisor_check": (
            "if (s.vstream[i].divisor != e.divisor[i]) return false;",
            "if (false && s.vstream[i].divisor != e.divisor[i]) return false;",
        ),
        "skip_nvattr_check": (
            "if (nvattr_mask(s.nvattr, e.vloads_mask) != e.vattr_en_mask) return false;",
            "if (false && nvattr_mask(s.nvattr, e.vloads_mask) != e.vattr_en_mask) return false;",
        ),
        "ignore_prog_variant": (
            "e.prog_ptr != prog_ptr || e.prog_key != prog_key || e.prog_variant != prog_variant ||",
            "e.prog_ptr != prog_ptr || e.prog_key != prog_key || false ||",
        ),
        "ignore_eds3_blend_in_key": (
            "const bool eds3_blend = (eds_mask & kEdsBlend) != 0;",
            "const bool eds3_blend = true;",
        ),
        "ignore_blend_en_upper_bits": (
            "const uint32_t blend_en = (uint32_t)s.color.blend_en;",
            "const uint32_t blend_en = (uint32_t)s.color.blend_en & ((at.n >= 8 ? 0xFFu : ((1u << at.n) - 1u)));",
        ),
        "ignore_write_masks": (
            "if ((s.chmask.mask & e.fs_write_mask & n_mask) != e.write_masks) return false;",
            "if (false && (s.chmask.mask & e.fs_write_mask & n_mask) != e.write_masks) return false;",
        ),
        "ignore_depth_format": (
            "e.topo_c != topo_c || e.samples != samples || e.n != n || e.depth_format != depth_format ||",
            "e.topo_c != topo_c || e.samples != samples || e.n != n || false ||",
        ),
        "ignore_poly_mode_in_key": (
            "if (!(eds_mask & kEdsPolygon)) key = key_mix(key, (uint64_t)s.poly.mode);",
            "if (false) key = key_mix(key, (uint64_t)s.poly.mode);",
        ),
        "ignore_active_vattr_check": (
            "if (s.vattr[i] != e.vattr[i]) return false;",
            "if (false && s.vattr[i] != e.vattr[i]) return false;",
        ),
        "broken_mru_evict_mru": (
            "uint8_t dst_w = w1;",
            "uint8_t dst_w = w0;",
        ),
    }
    old, new = subs[variant]
    if text.count(old) != 1:
        fail("pipe_fast.h no longer matches broken variant %s: %r" % (variant, old))
    return text.replace(old, new)


def source_checks(src):
    sw = (src / "gpu/vk/switches.def").read_text(encoding="utf-8")
    if "SW(RX_VK_PIPE_FAST," not in sw:
        fail("gpu/vk/switches.def is missing SW(RX_VK_PIPE_FAST, ...)")
    draw = (src / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    if '#include "pipe_fast.h"' not in draw:
        fail('gpu/vk/vk_draw.cpp does not #include "pipe_fast.h"')
    if "pipe_fast_begin_recording();" not in block(draw, "void draw_begin_recording("):
        fail("draw_begin_recording does not call pipe_fast_begin_recording()")
    gp = block(draw, "PipeEntry* graphics_pipeline(")
    for needle in ("mkwvk::pipe_fast::lookup(", "mkwvk::pipe_fast::compute_pipeline_key(",
                   "mkwvk::pipe_fast::store(", "pipe_fast_check_record("):
        if needle not in gp:
            fail("graphics_pipeline does not wire " + needle)
    draw_h = (src / "gpu/vk/vk_draw.h").read_text(encoding="utf-8")
    if "void pipe_fast_close();" not in draw_h:
        fail("gpu/vk/vk_draw.h is missing pipe_fast_close()")
    main_cpp = (src / "gpu/vk/vk_main.cpp").read_text(encoding="utf-8")
    if "pipe_fast_close();" not in main_cpp:
        fail("gpu/vk/vk_main.cpp does not call pipe_fast_close()")
    ab_test = (src / "tests/test_hos_ab.py").read_text(encoding="utf-8")
    if '"RX_VK_PIPE_FAST": "gpu/vk/vk_draw.cpp"' not in ab_test:
        fail('tests/test_hos_ab.py WIRED does not list "RX_VK_PIPE_FAST"')


def build_and_run(cxx, src, vk_headers, tmp, variant=None):
    vdir = tmp / (variant or "good")
    vdir.mkdir(parents=True, exist_ok=True)
    draw = (src / "gpu/vk/vk_draw.cpp").read_text(encoding="utf-8")
    pipe_fast_h = (src / "gpu/vk/pipe_fast.h").read_text(encoding="utf-8")
    (vdir / "pipe_fast.h").write_text(mutate_header(pipe_fast_h, variant), encoding="utf-8")
    (vdir / "draw_key.h").write_text((src / "gpu/vk/draw_key.h").read_text(encoding="utf-8"), encoding="utf-8")
    (vdir / "flat_map.h").write_text((src / "gpu/vk/flat_map.h").read_text(encoding="utf-8"), encoding="utf-8")
    (vdir / "render").mkdir(parents=True, exist_ok=True)
    (vdir / "render" / "nvn_api.h").write_text((src / "gpu/render/nvn_api.h").read_text(encoding="utf-8"), encoding="utf-8")
    # draw_key.h does `#include "../render/nvn_api.h"`, so put vk_inc as vdir/vk and copy nvn_api.h under vdir/render
    vk_sub = vdir / "vk"
    vk_sub.mkdir(parents=True, exist_ok=True)
    for fn in ("pipe_fast.h", "draw_key.h", "flat_map.h"):
        shutil.copyfile(vdir / fn, vk_sub / fn)

    src_cpp = (
        HARNESS
        .replace("@NVN_TYPES@", nvn_types_from_header(src))
        .replace("@TARGET_WRITE_MASK@", block(draw, "uint32_t target_write_mask(const Program& p, const NvnState& s, int i) {"))
        .replace("@VERTEX_INFO@", block(draw, "const Shader::Info* vertex_info(const Program& p) {"))
        .replace("@KEY_INPUTS@", block(draw, "KeyInputs key_inputs(const Program& p, const NvnState& s, const Targets& at, VkPrimitiveTopology topo) {"))
        .replace("@PIPELINE_KEY@", block(draw, "uint64_t pipeline_key(const Program& p, const NvnState& s, const Targets& at, VkPrimitiveTopology topo) {"))
    )
    cpp = vdir / "test.cpp"
    cpp.write_text(src_cpp, encoding="utf-8")
    exe = vdir / ("test_vk_pipe_fast.exe" if os.name == "nt" else "test_vk_pipe_fast")
    quiet = ["-Wno-unused-parameter", "-Wno-unused-variable", "-Wno-unused-but-set-variable"] if variant else []
    cmd = [cxx, "-std=c++20", "-O2", "-Wall", "-Wextra", "-Werror", "-Wno-missing-field-initializers"] + quiet + [
           "-I", str(vk_sub), "-I", str(vk_headers), str(cpp), "-o", str(exe)]
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=180, creationflags=flags)
    if r.returncode:
        print(r.stdout + r.stderr)
        fail("compile failed for " + (variant or "good"))
    env = None
    if os.name == "nt":
        cxx_dir = str(Path(cxx).resolve().parent)
        if Path(cxx_dir).is_dir():
            env = dict(os.environ)
            env["PATH"] = cxx_dir + os.pathsep + env.get("PATH", "")
    r = subprocess.run([str(exe)], capture_output=True, text=True, timeout=60, env=env, creationflags=flags)
    return r.returncode, (r.stdout + r.stderr).strip()


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--cxx", default=os.environ.get("CXX") or shutil.which("clang++") or shutil.which("g++") or "g++")
    p.add_argument("--headers", type=Path, default=None)
    p.add_argument("--source", type=Path, default=ROOT)
    a = p.parse_args()
    cxx = shutil.which(a.cxx)
    if not cxx:
        raise SystemExit("C++ compiler not found: " + a.cxx)
    vk_headers = find_vulkan_headers(a.headers)
    if not vk_headers:
        raise SystemExit("Vulkan headers not found (pass --headers or set CLAYSONG_VULKAN_HEADERS)")
    src = a.source
    source_checks(src)
    with tempfile.TemporaryDirectory(prefix="claysong-vk-pipe-fast-") as folder:
        tmp = Path(folder)
        rc, out = build_and_run(cxx, src, vk_headers, tmp, None)
        print(out)
        if rc != 0:
            fail("pipe_fast verification failed")
        for v in MUST_FAIL:
            rc, out = build_and_run(cxx, src, vk_headers, tmp, v)
            if rc == 0:
                fail("broken variant %s was not caught" % v)
            print("caught broken variant %s: %s" % (v, out.splitlines()[0] if out else "nonzero exit"))
    print("PASS: gpu/vk/pipe_fast.h verified with %d broken variants" % len(MUST_FAIL))


if __name__ == "__main__":
    main()
