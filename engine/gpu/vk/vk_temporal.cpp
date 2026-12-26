// (claysong) A temporal upscaler in place of the game's gameplay upscale network: the frame chain (vk_temporal.h), shared by the
// engines that draw with it, NVIDIA DLSS (vk_dlss.cpp), AMD FSR 4 (vk_fsr4.cpp) and Intel XeSS (vk_xess.cpp).
// The chain was NVIDIA DLSS's: the camera, the inputs pass, the actor motion and the jitter's state, here so that DLSS and
// FSR share them.
//
// The game has no temporal upscaler of its own: its scene is drawn at a lower size and a network of its own (the program
// fd029a317a9a4b94 at 3/4, another for each other share; one dispatch, cooperative matrices) scales it up, from the
// square root of the scene's tonemapped colour, into the frame's B10G11R11 picture (before the HUD). Here that dispatch is replaced:
//  - the scene's camera is taken from the draws into the scene's colour target: their vertex stage's uniform buffer 3
//    holds the target's size at 0x120, this frame's view-projection at 0x30 (row major, clip = M * position; the projection's w row ends -1, 0 at 0xa8). The largest such target in a frame is
//    the scene (reflections and half-size passes have the same layout). The scene's depth is that draw's depth target.
//  - shaders/dlss_prep.comp makes the engine's inputs at the render size: the colour as the network samples it (LDR; with
//    the game's native HDR linear light past 1, for an engine made for that: TemporalEngine::hdr), the depth, and motion
//    vectors from the depth reprojected through the two cameras. The game has no motion vectors of its own (no velocity
//    target: the scene pass draws into one B10G11R11 target, and its upscale network samples the colour alone),
//    so that is the camera's motion, and what moves by itself would ghost. The scene camera's sub-pixel jitter
//    (the hook sites jitter.view*, while an engine draws) is read back from its projection, given to the engine and taken off the motion.
//  - actor motion (actor_motion, shaders/dlss_actor.vert): the skinned draws into the scene (vk_draw.cpp's skin_check:
//    Linking, the other characters, the animals, what the game animates with bones) are drawn again over that motion, each
//    vertex skinned with this frame's bones and the frame before's, so their pixels get their own motion. Their poses are
//    copied on the GPU from where the game has them into two buffers that take turns; a pixel is the draw's where its depth is
//    the scene's (within RX_VK_DLSS_ACTOR_TOL steps, default 64). What moves without bones (particles, water, foliage moved in
//    its vertex shader, mesh-shader draws) keeps the camera's motion.
//  - hidden meshes (vk_draw.cpp hidden_depth_draw, hidden_mesh.h): the game goes on drawing a skinned mesh into the
//    scene's depth after it stops showing it (Hero, with the camera pushed into him), so those depth draws are left out:
//    the depth and the actor motion then have no invisible body in front of the room. RX_VK_DLSS_FADED=0: drawn.
//  - the engine scales them to the output's size; shaders/dlss_out.comp squares that back to linear colour into the
//    network's output.
//  - (claysong) NVIDIA DLAA, the scene at the output's size, runs before the game's bloom and tone map instead
//    (temporal_pre_bloom; pre_bloom.h has the frame's passes and how the place is learned): on the scene's linear colour, a
//    feature made for HDR colour with its own exposure, its picture written back into the scene. The bloom, the tone map and
//    the passes after them then take the anti-aliased scene, and the network's dispatch becomes a copy, as with the Upscaler's
//    Off at 100%. A frame with no learned place runs it at the network as before. Only with the Upscaler's DLAA before the
//    bloom row on (off by default for a run).
// Anything unexpected (no camera this frame, other sizes, the engine not there or failing) leaves the network to run, the
// reason in the log when it changes.
// Also takes the RGBA16F scene's input/output (a mod's, vk_menu.h scene_rgba16f) with the supported HDR engines
// (upscaler_rows.h takes_rgba16f_scene: the engines given linear light in an HDR context). The network's perceptual
// encoding is unchanged: the HDR prep still squares it to linear, and a typed RGBA16F output pass writes it back as is.
//
// The Insert menu's Upscaler row (opts.dlss, upscaler_rows.h) chooses the engine; RX_VK_DLSS=1 / 2 (DLSS, DLAA) or
// RX_VK_FSR4=1 / 2 (FSR 4, its native anti-aliasing) or RX_VK_XESS=1 / 2 (Intel XeSS, its Native AA) over it, and =0 takes
// that engine out for the run. AMD FSR 3.1
// (vk_fsr3.cpp, the row's value 3 or RX_VK_FSR=1) is an engine of this chain too (fsr3_engine, slot 2); with
// RX_VK_FSR3_CHAIN=0 it has inputs of its own (vk_fsr3_inputs.cpp), and while it upscales so, this chain stands aside.
// The row's Off (temporal_off) takes the same dispatches with no engine: the network's input, stretched to its output with
// a linear filter and squared back to linear colour (shaders/dlss_out.comp, at the same size a copy). No camera, depth, motion
// or jitter, nothing kept from frame to frame: the network's cost and its anti-aliasing both gone, the cheapest picture there is.
// RX_VK_DLSS_DEBUG=motion: the motion vectors shown instead of the picture (|x|, |y| over 16 px as red and green, the actors'
// in it); =alternate: every other frame the game's own upscale (a test's reference beside the engine's). (The names are
// DLSS's from before FSR came: they apply to every engine of the chain, FSR 3.1 on it too.)
#include "vk_temporal.h"
#include "upscale_route.h"   // (the FPS counter footer's record of the gameplay upscale as drawn)

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "dlss_actor.h"
#include "claysong_env.h"
#include "dlss_checks.h"
#include "dlss_math.h"
#include "hidden_mesh.h"
#include "pre_bloom.h"
#include "temporal_jitter.h"
#include "upscaler_rows.h"
#include "vk_dlss.h"
#include "vk_dlssg.h"   // (NVIDIA DLSS Frame Generation: the chain's depth and motion are its inputs; the Upscaler row as it runs)
#include "vk_draw.h"
#include "fsr3_math.h"   // (claysong: FSR 3.1's depth constants from the projection)
#include "vk_fsr3.h"   // (fsr3_wanted: AMD FSR 3.1 upscales with inputs of its own; fsr3_engine: on this chain)
#include "vk_fsr3_inputs.h"   // (claysong: take_motion, this chain's motion for FSR 3.1's frame interpolation)
#include "vk_fsr3fi.h"        // (frames_wanted: that interpolation is asked for)
#include "vk_fsr4.h"
#include "vk_xess.h"
#include "xess_rules.h"
#include "vk_menu.h"
#include "vk_texture.h"
#include "vk_world_depth.h"   // (claysong: the mods' World roots tested against the scene's depth, temporal_world_depth)
#include "vk_world_layer.h"   // (claysong: the mods' world layer, world_layer_any and temporal_world_scene)
#include "vk_effects.h"       // (claysong: fx_depth_wanted, the mods' screen effects that sample the scene's depth)

#include "vk_builtin_spv.h"   // (RX_VK_SHADER_DIR)
#include "shaders/dlss_actor_frag_spv.h"
#include "shaders/dlss_actor_vert_spv.h"
#include "shaders/dlss_out_comp_spv.h"
#include "shaders/dlss_out_rgba_comp_spv.h"
#include "shaders/dlss_prep_comp_spv.h"
#include "shaders/dlss_prep_packed_comp_spv.h"
#include "reshade/fx_runtime.h"
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

namespace mkwvk {

namespace ur = upscaler_rows;

namespace {
int env_switch(const char* name) {   // (-1: unset)
    const char* e = getenv(name);
    return e && *e ? atoi(e) : -1;
}
}  // namespace

namespace {
int env_dlss() { static const int v = env_switch("RX_VK_DLSS"); return v; }   // (read at the first ask, as the others)
int env_fsr4() { static const int v = env_switch("RX_VK_FSR4"); return v; }
int env_xess() { static const int v = xess_rules::env_mode(getenv("RX_VK_XESS")); return v; }
#ifdef __ANDROID__
static std::atomic<int> g_sgsr_mode{-1};
int env_sgsr() {
    int v = g_sgsr_mode.load(std::memory_order_relaxed);
    if (v < 0) {
        const char* e = getenv("RX_VK_SGSR");
        v = std::clamp((e && *e) ? atoi(e) : 1, 0, 2);
        int expected = -1;
        if (!g_sgsr_mode.compare_exchange_strong(expected, v, std::memory_order_relaxed))
            v = expected;
    }
    return v;
}
#endif
const TemporalEngine* sgsr2_engine();
}  // namespace

int temporal_sgsr_mode() {
#ifdef __ANDROID__
    return env_sgsr();
#else
    return 0;
#endif
}

extern "C" __attribute__((visibility("default"))) void mkwvk_set_sgsr_mode(int mode) {
#ifdef __ANDROID__
    mode = std::clamp(mode, 0, 2);
    const int prev = g_sgsr_mode.exchange(mode, std::memory_order_relaxed);
    if (prev != mode) {
        logf("vk: upscaler switched live -> %d", mode);
    }
#else
    (void)mode;
#endif
}

bool temporal_env_chosen() {
    // (only where the engine asked for runs: else a saved FSR 3.1 stays, not the game's own. DLSS before FSR 4 before XeSS,
    // as below)
    if (env_dlss() > 0) return dlss_why() == DLSS_OK;
    if (env_fsr4() > 0) return fsr4_why() == FSR_OK;
    return env_xess() > 0 && xess_why() == XESS_OK;
}

int temporal_row() { return dlssg_upscaler(opts.dlss); }

int temporal_mode() {
#ifdef __ANDROID__
    if (env_sgsr() == 2) return ur::SGSR2;
#endif
    const int dlss = env_dlss(), fsr4 = env_fsr4(), xess = env_xess();
    int v = temporal_row();
    if (dlss > 0) v = dlss >= 2 ? ur::DLAA : ur::DLSS;   // (2 and up: DLAA, as RX_VK_DLSS was clamped before)
    else if (fsr4 > 0) v = fsr4 >= 2 ? ur::FSR4_AA : ur::FSR4;
    else if (xess > 0) v = xess >= 2 ? ur::XESS_AA : ur::XESS;
    // (claysong) FSR 3.1, the row's 3 or RX_VK_FSR=1, is an engine of this chain (vk_fsr3.h fsr3_on_chain): its inputs are the
    // chain's, the skinned draws' motion in them. A switch above goes over the row's FSR 3.1 (fsr3_chosen asks
    // temporal_env_chosen); RX_VK_FSR=1 goes over them
    if (fsr3_on_chain() && fsr3_chosen()) return ur::FSR3;
    // (with RX_VK_FSR3_CHAIN=0 FSR 3.1 upscales with its own inputs, vk_fsr3_inputs.cpp: the game's own as far as this chain is
    // concerned. Nor anything while it upscales: one upscaler at a time, and one camera jitter)
    if (!ur::is_dlss(v) && !ur::is_fsr4(v) && !ur::is_xess(v)) return ur::GAME;
    if (fsr3_wanted()) return ur::GAME;
    if (ur::is_dlss(v) && dlss_why() != DLSS_OK) return ur::GAME;
    if (ur::is_fsr4(v) && fsr4_why() != FSR_OK) return ur::GAME;
    if (ur::is_xess(v) && xess_why() != XESS_OK) return ur::GAME;
    return v;
}
bool temporal_wanted() { return temporal_mode() != ur::GAME; }
bool temporal_off() { return temporal_row() == ur::OFF && temporal_mode() == ur::GAME; }
bool temporal_full_scale() { return ur::full_scale(temporal_mode()); }

namespace {
/// (claysong) DLAA before the game's bloom and tone map (temporal_pre_bloom) now, the mode being DLAA: the Upscaler's DLAA
/// before the bloom row (opts.dlss_pre_bloom, off by default for a run, vk_menu.cpp). Read at
/// each call, the row changing at once; a change is logged
bool pre_bloom_wanted(int mode) {
    const bool asked = opts.dlss_pre_bloom != 0;
    static std::atomic<int> told{-1};
    const int now = asked ? 1 : 0;
    if (told.exchange(now, std::memory_order_relaxed) != now)
        logf("vk: upscaler: NVIDIA DLAA %s", now == 0 ? "after the game's bloom and tone map (DLAA before the bloom: off)"
                                                      : "before the game's bloom and tone map (DLAA before the bloom: on)");
    return asked && mode == ur::DLAA;
}
}  // namespace

bool temporal_hdr_input() { return pre_bloom_wanted(temporal_mode()); }

/// The app's SGSR sharpness (RX_VK_SHARPNESS, 0..1: its Sharpness slider / 100) as SGSR1's EdgeSharpness, 1 + it: Qualcomm's
/// range, 1 (no edge boost) .. 2 (their default). Unset: 2, the shaders as built
float sgsr_edge_sharpness() {
    static const float v = [] {
        const char* e = getenv("RX_VK_SHARPNESS");
        return e && *e ? 1.0f + std::clamp((float)std::atof(e), 0.0f, 1.0f) : 2.0f;
    }();
    return v;
}

/// A copy of an SGSR1 shader (vk_sgsr*.inc, built with EdgeSharpness 2.0) whose `EdgeSharpness * finalY` (the one OpFMul
/// by a 2.0 constant; that constant is also weightY's `x - 2.0`, so it is not changed) takes a new constant of
/// sgsr_edge_sharpness(). Unchanged at 2, or when the shader is not shaped so (logged)
std::vector<uint32_t> sgsr_with_edge_sharpness(const uint32_t* code, size_t bytes) {
    std::vector<uint32_t> w(code, code + bytes / 4);
    const float edge = sgsr_edge_sharpness();
    if (edge == 2.0f || w.size() < 5) return w;
    struct Two { size_t at; uint32_t bits; };
    std::unordered_map<uint32_t, uint32_t> width;   // (OpTypeFloat id: its bits)
    std::unordered_map<uint32_t, Two> twos;         // (a 2.0 OpConstant's id: where, its type's bits)
    int muls = 0;
    size_t mul_at = 0;
    uint32_t two = 0;
    for (size_t i = 5, n; i < w.size() && (n = w[i] >> 16) != 0; i += n) {
        const uint32_t op = w[i] & 0xffff;
        if (op == 22 && n == 3) width[w[i + 1]] = w[i + 2];   // (OpTypeFloat)
        else if (op == 43 && n == 4) {                          // (OpConstant, 16 or 32 bits)
            const auto t = width.find(w[i + 1]);
            if (t != width.end() && w[i + 3] == (t->second == 16 ? 0x4000u : 0x40000000u)) twos[w[i + 2]] = {i, t->second};
        } else if (op == 133 && n == 5)                        // (OpFMul)
            for (size_t k : {i + 3, i + 4})
                if (twos.count(w[k])) ++muls, mul_at = k, two = w[k];
    }
    if (muls != 1) {
        logf("vk: upscaler: SGSR edge sharpness not applied (%d multiplies by 2.0 in the shader, one expected)", muls);
        return w;
    }
    const Two t = twos[two];
    uint32_t bits;
    if (t.bits == 16) bits = 0x3C00u + (uint32_t)std::lround((edge - 1.0f) * 1024.0f);   // (half, 1 <= edge < 2)
    else std::memcpy(&bits, &edge, 4);
    const uint32_t id = w[3]++;   // (the module's id bound)
    w[mul_at] = id;
    const uint32_t type = w[t.at + 1];
    w.insert(w.begin() + (std::ptrdiff_t)(t.at + 4), {4u << 16 | 43u, type, id, bits});
    return w;
}

namespace {

struct Image {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    VkImageView view = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint32_t width = 0, height = 0;
    VkImageUsageFlags usage = 0;
    TemporalImage shown() const { return {image, view, format, width, height, usage}; }
};

void stage_barrier(VkCommandBuffer cmd, VkPipelineStageFlags2 src_stage, VkAccessFlags2 src_access,
                   VkPipelineStageFlags2 dst_stage, VkAccessFlags2 dst_access) {
    VkMemoryBarrier2 b{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
    b.srcStageMask = src_stage, b.srcAccessMask = src_access;
    b.dstStageMask = dst_stage, b.dstAccessMask = dst_access;
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.memoryBarrierCount = 1, di.pMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
}

struct Camera {
    float current[16]{};      // (its view-projection)
    float projection[16]{};   // (its projection, jittered: FSR 3.1's depth constants, and DLSS Frame Generation's camera, vk_dlss.cpp dlss_fg_inputs)
    float jitter[2]{};        // (the projection's offset of the picture's centre, in clip space: the hook sites jitter.view*)
    float near_z = 0, far_z = 0, fov_y = 0;   // (its projection's, 0 when it is not a plain perspective one)
    uint32_t width = 0, height = 0;
    Texture* depth = nullptr;
    uint64_t depth_gen = 0;   // (texture_destroy_generation when taken: a depth texture destroyed since is not used)
    uint64_t frame = 0;       // (texture_frame_no when taken)
    VkFormat scene_format = VK_FORMAT_UNDEFINED;
    const Texture* color = nullptr;   // (claysong: the scene's colour target, for DLAA before the bloom: temporal_pre_bloom)
    bool valid = false;
};

struct SceneDepth {
    Texture* texture = nullptr;
    uint32_t width = 0, height = 0;
    uint64_t generation = 0, frame = 0;
};

/// An engine as the chain keeps it: started once, failed for good once
struct Engine {
    const TemporalEngine* e = nullptr;
    bool started = false, ok = false;
    std::atomic<bool> failed{false};   // (atomic: temporal_jitter_size reads it on the game's thread, without the lock)
};

struct State {
    std::mutex mu;
    Engine engines[5];               // (DLSS, FSR 4, FSR 3.1, XeSS, SGSR2: engine_of)
    const TemporalEngine* drawing = nullptr;   // (the engine that drew last: another one starts a new history)
    int drawn_mode = ur::GAME;
    bool dlaa_waiting = false;
    uint64_t dlaa_wait_frame = 0;
    Image color, depth, motion, output;
    VkDescriptorSetLayout prep_set = VK_NULL_HANDLE, out_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_layout = VK_NULL_HANDLE, out_layout = VK_NULL_HANDLE;
    VkPipeline prep = VK_NULL_HANDLE, out = VK_NULL_HANDLE;
    // (dlss_prep.comp and dlss_out.comp again for an engine that takes HDR colour (TemporalEngine::hdr): linear light in,
    // not clamped to 1, and its linear picture out as it is)
    VkDescriptorSetLayout prep_hdr_set = VK_NULL_HANDLE, out_hdr_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_hdr_layout = VK_NULL_HANDLE, out_hdr_layout = VK_NULL_HANDLE;
    VkPipeline prep_hdr = VK_NULL_HANDLE, out_hdr = VK_NULL_HANDLE;
    // (claysong) dlss_prep.comp for the scene before its tone map (temporal_pre_bloom): linear light already, taken as it is
    VkDescriptorSetLayout prep_lin_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_lin_layout = VK_NULL_HANDLE;
    VkPipeline prep_lin = VK_NULL_HANDLE;
    VkDescriptorSetLayout prep_packed_set = VK_NULL_HANDLE;
    VkPipelineLayout prep_packed_layout = VK_NULL_HANDLE;
    VkPipeline prep_packed = VK_NULL_HANDLE;
    bool prep_packed_tried = false;
    VkDescriptorSetLayout out_rgba_set = VK_NULL_HANDLE;
    VkPipelineLayout out_rgba_layout = VK_NULL_HANDLE;
    VkPipeline out_rgba = VK_NULL_HANDLE;
    VkDescriptorSetLayout stretch_rgba_set = VK_NULL_HANDLE;
    VkPipelineLayout stretch_rgba_layout = VK_NULL_HANDLE;
    VkPipeline stretch_rgba = VK_NULL_HANDLE;
#ifdef __ANDROID__
    VkDescriptorSetLayout sgsr_r11_set = VK_NULL_HANDLE, sgsr_rgba_set = VK_NULL_HANDLE;
    VkPipelineLayout sgsr_r11_layout = VK_NULL_HANDLE, sgsr_rgba_layout = VK_NULL_HANDLE;
    VkPipeline sgsr_r11 = VK_NULL_HANDLE, sgsr_rgba = VK_NULL_HANDLE;
    VkDescriptorSetLayout sgsr_r11_16x8_set = VK_NULL_HANDLE;
    VkPipelineLayout sgsr_r11_16x8_layout = VK_NULL_HANDLE;
    VkPipeline sgsr_r11_16x8 = VK_NULL_HANDLE;
    VkDescriptorSetLayout sgsr_r11_16x8_lds_set = VK_NULL_HANDLE;
    VkPipelineLayout sgsr_r11_16x8_lds_layout = VK_NULL_HANDLE;
    VkPipeline sgsr_r11_16x8_lds = VK_NULL_HANDLE;
    VkDescriptorSetLayout sgsr_lite_set[2][2]{};
    VkPipelineLayout sgsr_lite_layout[2][2]{};
    VkPipeline sgsr_lite[2][2]{};
#endif
    VkSampler point = VK_NULL_HANDLE, linear = VK_NULL_HANDLE;
    bool rgba_last = false; // A scene format or input encoding change discards temporal history.
    VkFormat history_input = VK_FORMAT_UNDEFINED;
    Camera cam;               // (this frame's, since the last upscale)
    SceneDepth reshade_depth; // The upscale consumes the camera before the post-processing pass can use its depth.
    // (claysong) the frame's scene camera for the mods' world layer (temporal_world_scene), the largest of the frame as cam:
    // the world layer draws on the picture after the upscale wrote it, and every upscaler takes cam as it draws (valid
    // false), so it reads this one, which none of them takes
    Camera world_cam;
    // (the gameplay upscale's output, as last seen: the scene sizes the upscaler can take follow from it,
    // temporal_scene_size. Read on the game's draws without the lock)
    std::atomic<uint32_t> out_w{0}, out_h{0};
    std::atomic<uint64_t> last_frame{0};   // (the frame an engine last drew: read on the game's thread too)
    std::atomic<uint64_t> asked_frame{0};  // (claysong: the frame the game last asked for its gameplay upscale, temporal_scene_now)
    float last_jitter[2]{};   // (its camera's jitter: the frame before's, for the next one)
    float last_vp[16]{};      // (its camera's view-projection: the frame before's)
    TemporalJitter jitter;    // (one completed scene size, sequence and frame)
    std::unordered_map<VkImage, VkImageView> depth_views;
    uint64_t depth_views_gen = 0;
    // (claysong) DLAA before the bloom (temporal_pre_bloom, pre_bloom.h): this frame's passes, the place learned from the frame
    // before, the frame it last ran in (the network then copies), and the scene's colour views (sampled and stored in one)
    pre_bloom::Frame pre;
    uint64_t pre_frame = 0;            // (the frame `pre` lists)
    pre_bloom::Trigger pre_trigger;
    uint64_t pre_drawn = 0;
    bool pre_last = false;             // (the last evaluation was before the bloom: a change of place starts a new history)
    bool pre_last_told = false;        // (the place of the picture last logged: route_told)
    const char* pre_reason = nullptr;  // (why it ran at the network instead, as last logged)
    uint64_t status_pre = 0;           // (since the last status line: frames it drew before the bloom)
    std::unordered_map<VkImage, VkImageView> color_views;
    uint64_t color_views_gen = 0;
    // (read on every draw without the lock: the scene's colour target while DLAA before the bloom is wanted this frame)
    std::atomic<const Texture*> pre_scene{nullptr};
    std::atomic<uint64_t> pre_scene_frame{0};
    std::atomic<uint64_t> cam_fast_frame{UINT64_MAX};
    std::atomic<uint64_t> cam_fast_area{0};
    const char* reason = nullptr;
    int reason_repeats = 0;
    const TemporalEngine* told_first = nullptr;
    bool told_camera = false;
    // (claysong) frame generation's inputs with no engine drawing (fg_inputs, temporal_fg_inputs): their own camera history,
    // apart from the engine's, so neither takes the other's frame before for its own
    float fg_last_vp[16]{};
    float fg_last_jitter[2]{};
    uint64_t fg_last_frame = 0;
    bool fg_told = false;
    // (actor motion: the skinned draws into the scene since the last upscale; the poses the engine last drew, by draw: the
    // frame before's, where they were copied to in one of the two pose buffers (each frame's poses go to the other one))
    struct Skin {
        SkinnedDraw k;
        uint64_t key = 0;
        uint32_t nbones = 0;
        // (its pose as the draw saw it, read at the draw with ub_read: at this byte of pose_bytes, the origin (12 bytes, then
        // 4 of padding), then the nbones bones. kNoPose: not read, and the pose is copied from the game's memory at the upscale
        // as before)
        static constexpr uint32_t kNoPose = UINT32_MAX;
        uint32_t pose = kNoPose;
    };
    std::vector<Skin> skins;
    // (the poses of skins read at their draws, one after another: one buffer kept from frame to frame, its room reused, in
    // place of an allocation of up to 13 KB a draw. Emptied when the first of a frame's skins is noted)
    std::vector<uint8_t> pose_bytes;
    std::chrono::steady_clock::time_point poses_time{};   // (when poses (the frame before's, for the next) were taken)
    struct Pose {
        uint32_t at = 0, nbones = 0;   // (bytes into its buffer: the origin, then the bones from at + 16)
        uint64_t frame = 0;
        bool placed = false;           // (read at the draw: its place is known here, and the next frame pairs by place)
        float place[3]{};              // (dlss_actor::place_of)
    };
    std::unordered_map<uint64_t, Pose> poses;
    std::unordered_map<uint64_t, uint32_t> model_bones;   // (by model: the bones its vertices use, 0 when unreadable)
    struct PoseBuffer {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        uint64_t address = 0;
    } pose_buffers[2];
    int pose_at = 0;            // (this frame's)
    VkPipelineLayout actor_layout = VK_NULL_HANDLE;
    VkPipeline actor = VK_NULL_HANDLE;
    bool actor_tried = false;
    struct Upload {
        VkBuffer buffer = VK_NULL_HANDLE;
        VmaAllocation memory = nullptr;
        void* map = nullptr;
    } uploads[6];               // (the cameras: a ring, one in use stays so for a few frames, as what later() frees)
    int upload_at = 0;
    Upload pose_stages[6];      // (the poses read at the draws, staged for their copy into the pose buffer: a ring as the cameras')
    int pose_stage_at = 0;
    uint64_t actor_draws = 0, actor_frames = 0, actor_skipped = 0;
    // (since the last status line: the poses taken as their draws read them, and those copied from the game's memory at the
    // upscale instead (not read at the draw, or RX_VK_DLSS_ACTOR_LIVE=1))
    uint64_t poses_read = 0, poses_copied = 0;
    int64_t actor_ns = 0;       // (the CPU's time in it, since the last status line)
    uint64_t status_draws = 0, status_frames = 0;   // (actor_draws and _frames at the last status line: temporal_status)
    uint64_t status_drawn = 0, status_passed = 0;   // (since the last status line: frames an engine drew, and frames a network
                                                    // of the upscale's shape ran without it (its scene not this frame's))
    uint64_t engines_made = 0;  // (prepare's new histories: a feature or context made again, each a stall in play)
    float status_jitter[2]{};   // (the last evaluation's jitter, in render pixels, and whether it had motion)
    bool status_motion = false;
    // (value: vk_retirement_value when let go. The frames counted are the replay's: with no window (HOS_HEADLESS, as test runs
    // use) nothing waits for the present ring, and only the 48-slot recording ring bounds how far behind the GPU is, many frames
    // when a frame has few recordings, so 4 frames on did not prove the GPU done with it. Freed once both have passed; never at 0)
    struct Dead { uint64_t frame; uint64_t value; std::function<void()> free; };
    std::vector<Dead> dead;   // (what work in flight may still use: freed a few frames on)
    uint64_t asked = 0;       // (the frame an upscale last asked for an engine: temporal_idle)
    std::atomic<bool> holding{false};   // (an engine's state, images or frees still to do: temporal_idle has something to let go)
};
State& st() {
    // (never destroyed: Claysong leaves through ExitProcess / exit() with the device alive, and `dead` may still hold an
    // engine's state then (an FSR context), whose destructor would call into a library already gone)
    static State& s = *new State;
    return s;
}

/// The gameplay upscale's output size, as it is seen: the scene sizes the upscaler can take (temporal_scene_size). Until the
/// first one, none: that frame keeps the game's upscale
void note_output(const Texture* out, uint32_t level) {
    State& s = st();
    s.out_w.store(std::max(1u, out->width >> level), std::memory_order_relaxed);
    s.out_h.store(std::max(1u, out->height >> level), std::memory_order_relaxed);
}

/// The chain's slot of an Upscaler value's engine (DLSS and DLAA: DLSS's, 0; FSR 4 and its native AA: FSR 4's, 1; FSR 3.1, 2;
/// Intel XeSS and its Native AA: XeSS's, 3; Qualcomm SGSR2: 4), which temporal_jitter_sample reads too
int slot_of(int mode) {
    return ur::is_fsr4(mode) ? 1 : mode == ur::FSR3 ? 2 : ur::is_xess(mode) ? 3 : mode == ur::SGSR2 ? 4 : 0;
}
Engine& engine_of(int mode) {
    State& s = st();
    const int slot = slot_of(mode);
    Engine& k = s.engines[slot];
    if (!k.e)
        k.e = slot == 1 ? fsr4_engine()
            : slot == 2 ? fsr3_engine()
            : slot == 3 ? xess_engine()
            : slot == 4 ? sgsr2_engine()
                        : dlss_engine();
    return k;
}
const char* name_of(int mode) {
    switch (mode) {
    case ur::DLSS: return "NVIDIA DLSS";
    case ur::DLAA: return "NVIDIA DLAA";
    case ur::FSR4: return "AMD FSR 4";
    case ur::FSR4_AA: return "AMD FSR 4 Native AA";
    case ur::FSR3: return "AMD FSR 3.1";
    case ur::XESS: return "Intel XeSS";
    case ur::XESS_AA: return "Intel XeSS Native AA";
    case ur::SGSR2: return "Qualcomm SGSR 2";
    default: return "the game's own";
    }
}

bool fail(const char* why) {   // (the network runs: why, when it changes and every 600th time)
    State& s = st();
    if (why != s.reason || ++s.reason_repeats % 600 == 0)
        logf("vk: %s: the game's upscale runs (%s)", name_of(temporal_mode()), why);
    if (why != s.reason) s.reason = why, s.reason_repeats = 0;
    return false;
}

void later(std::function<void()> f) { st().dead.push_back({texture_frame_no(), vk_retirement_value(), std::move(f)}); }
void free_dead(bool all) {
    State& s = st();
    const uint64_t now = texture_frame_no(), done = vk_timeline_completed();
    for (size_t i = 0; i < s.dead.size();) {
        if (all || (now - s.dead[i].frame > 4 && s.dead[i].value && done >= s.dead[i].value)) {
            s.dead[i].free();
            s.dead[i] = std::move(s.dead.back());
            s.dead.pop_back();
        } else {
            i++;
        }
    }
}

void drop_image(Image& im) {
    if (!im.image) return;
    const Image old = im;
    later([old] {
        vkDestroyImageView(dev.device, old.view, nullptr);
        destroy_image(old.image, old.memory);
    });
    im = {};
}

bool make_image(VkCommandBuffer cmd, Image& im, VkFormat format, uint32_t w, uint32_t h, VkImageUsageFlags extra = 0) {
    if (im.image && im.format == format && im.width == w && im.height == h) return true;
    drop_image(im);
    VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ic.imageType = VK_IMAGE_TYPE_2D, ic.format = format, ic.extent = {w, h, 1}, ic.mipLevels = 1, ic.arrayLayers = 1;
    ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL;
    ic.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | extra;
    if (!create_image(ic, im.image, im.memory)) return im = {}, false;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = im.image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(dev.device, &vc, nullptr, &im.view) != VK_SUCCESS) {
        destroy_image(im.image, im.memory);
        return im = {}, false;
    }
    im.format = format, im.width = w, im.height = h, im.usage = ic.usage;
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};   // (UNDEFINED -> GENERAL, once)
    b.srcStageMask = VK_PIPELINE_STAGE_2_NONE, b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, b.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = im.image, b.subresourceRange = vc.subresourceRange;
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.imageMemoryBarrierCount = 1, di.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
    return true;
}

/// One compute pipeline with push descriptors (spec: its specialization constants, or none); what it made is destroyed
/// again when a step fails
bool make_pipeline(const uint32_t* code, size_t size, const VkDescriptorType* types, uint32_t n, uint32_t push,
                   VkDescriptorSetLayout& set, VkPipelineLayout& layout, VkPipeline& pipe,
                   const VkSpecializationInfo* spec = nullptr) {
    const auto undo = [&] {
        if (layout) vkDestroyPipelineLayout(dev.device, layout, nullptr);
        if (set) vkDestroyDescriptorSetLayout(dev.device, set, nullptr);
        set = VK_NULL_HANDLE, layout = VK_NULL_HANDLE, pipe = VK_NULL_HANDLE;
        return false;
    };
    VkDescriptorSetLayoutBinding b[8]{};
    for (uint32_t i = 0; i < n; i++) b[i] = {i, types[i], 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = n, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return set = VK_NULL_HANDLE, undo();
    const VkPushConstantRange pr{VK_SHADER_STAGE_COMPUTE_BIT, 0, push};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &layout) != VK_SUCCESS) return layout = VK_NULL_HANDLE, undo();
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = size, mi.pCode = code;
    VkShaderModule m{};
    IntelDriverGate gate;
    if (extern_guarded_shader_module(&mi, &m) != VK_SUCCESS) return undo();
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", spec};
#ifdef __ANDROID__
    if (dev.vk13.subgroupSizeControl && dev.driver_id == VK_DRIVER_ID_MESA_TURNIP)
        ci.stage.flags |= VK_PIPELINE_SHADER_STAGE_CREATE_ALLOW_VARYING_SUBGROUP_SIZE_BIT;
#endif
    ci.layout = layout;
    const bool ok = extern_guarded_compute(VK_NULL_HANDLE, &ci, &pipe) == VK_SUCCESS;
    vkDestroyShaderModule(dev.device, m, nullptr);
    return ok || undo();
}

/// The two passes' pipelines and the samplers, once (temporal_upscale stops trying when this fails)
bool make_pipelines() {
    State& s = st();
    if (s.prep && s.prep_hdr && s.prep_lin && s.out && s.out_hdr && s.point && s.linear) return true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const VkDescriptorType prep_types[5] = {S, S, I, I, I}, out_types[2] = {S, I};
    if (!s.prep && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_COMP_SPV), prep_types, 5, 84, s.prep_set, s.prep_layout, s.prep))
        return false;
    // (the HDR ones, for an engine that takes HDR colour. dlss_prep.comp squares the square-root encoded scene into linear
    // light (kSquare, its constant 1), what an HDR feature and its auto exposure are made for, and its ceiling (kColorMax,
    // constant 0) is 16384 in place of 1: the game's native HDR keeps its highlights, and a stray value stays well inside the
    // colour image's RGBA16F. dlss_out.comp then writes the engine's linear picture as it is (kSquare, its constant 0, off):
    // the same output as the LDR pair's)
    struct PrepSpec { float color_max; VkBool32 square; };
    static const PrepSpec prep_hdr_data{16384.0f, VK_TRUE};
    static const VkSpecializationMapEntry prep_hdr_entries[2] = {{0, 0, sizeof(float)}, {1, sizeof(float), sizeof(VkBool32)}};
    static const VkSpecializationInfo prep_hdr_spec{2, prep_hdr_entries, sizeof prep_hdr_data, &prep_hdr_data};
    static const VkBool32 out_hdr_square = VK_FALSE;
    static const VkSpecializationMapEntry out_hdr_entry{0, 0, sizeof(VkBool32)};
    static const VkSpecializationInfo out_hdr_spec{1, &out_hdr_entry, sizeof out_hdr_square, &out_hdr_square};
    static_assert(sizeof(PrepSpec) == sizeof(float) + sizeof(VkBool32), "dlss_prep.comp's constants, packed");
    if (!s.prep_hdr && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_COMP_SPV), prep_types, 5, 84, s.prep_hdr_set,
                                      s.prep_hdr_layout, s.prep_hdr, &prep_hdr_spec))
        return false;
    if (!s.out && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_COMP_SPV), out_types, 2, 8, s.out_set, s.out_layout, s.out))
        return false;
    if (!s.out_hdr && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_COMP_SPV), out_types, 2, 8, s.out_hdr_set,
                                     s.out_hdr_layout, s.out_hdr, &out_hdr_spec))
        return false;
    // (claysong) the scene before its tone map (temporal_pre_bloom): linear light, not squared (kSquare off), with the HDR
    // ceiling, for a feature made for HDR colour; its picture goes back by out_hdr, as it is
    static const PrepSpec prep_lin_data{16384.0f, VK_FALSE};
    static const VkSpecializationInfo prep_lin_spec{2, prep_hdr_entries, sizeof prep_lin_data, &prep_lin_data};
    if (!s.prep_lin && !make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_COMP_SPV), prep_types, 5, 84, s.prep_lin_set,
                                      s.prep_lin_layout, s.prep_lin, &prep_lin_spec))
        return false;
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_NEAREST;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (!s.point && vkCreateSampler(dev.device, &si, nullptr, &s.point) != VK_SUCCESS) return s.point = VK_NULL_HANDLE, false;
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;
    if (!s.linear && vkCreateSampler(dev.device, &si, nullptr, &s.linear) != VK_SUCCESS) return s.linear = VK_NULL_HANDLE, false;
    return true;
}

// Made only when the compatible RGBA16F route actually draws; no extra pipeline for SDR or Vanilla.
bool make_rgba_output() {
    State& s = st();
    if (s.out_rgba) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    static const VkBool32 square = VK_FALSE; // HDR prep already decoded the network colour to linear.
    static const VkSpecializationMapEntry entry{0, 0, sizeof square};
    static const VkSpecializationInfo spec{1, &entry, sizeof square, &square};
    return make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_RGBA_COMP_SPV), types, 2, 8,
                         s.out_rgba_set, s.out_rgba_layout, s.out_rgba, &spec);
}

// Off samples the network input directly, before HDR prep. Keep the shader's default square
// to decode that perceptual colour, unlike out_rgba, which receives an engine's linear output.
bool make_rgba_stretch() {
    State& s = st();
    if (s.stretch_rgba) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    return make_pipeline(BUILTIN_SPV_ARGS(DLSS_OUT_RGBA_COMP_SPV), types, 2, 8,
                         s.stretch_rgba_set, s.stretch_rgba_layout, s.stretch_rgba);
}

#ifdef __ANDROID__
#include "vk_sgsr_shaders.inc"
#include "vk_sgsr2_shaders.inc"
bool make_sgsr_stretch(bool rgba, bool use_16x8 = false) {
    State& s = st();
    if (!rgba && use_16x8) {
        if (s.sgsr_r11_16x8) return true;
        const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
        const std::vector<uint32_t> spv = sgsr_with_edge_sharpness(kSgsrR11G11B10_16x8Spv, sizeof kSgsrR11G11B10_16x8Spv);
        const bool ok = make_pipeline(spv.data(), spv.size() * 4, types, 2, 24,
                                      s.sgsr_r11_16x8_set, s.sgsr_r11_16x8_layout, s.sgsr_r11_16x8);
        if (ok) logf("vk: upscaler: Qualcomm SGSR1 (R11G11B10F 16x8 Wave128) compute pipeline ready");
        return ok;
    }
    if (rgba ? s.sgsr_rgba : s.sgsr_r11) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    const std::vector<uint32_t> spv = rgba ? sgsr_with_edge_sharpness(kSgsrRgba16fSpv, sizeof kSgsrRgba16fSpv)
                                           : sgsr_with_edge_sharpness(kSgsrR11G11B10Spv, sizeof kSgsrR11G11B10Spv);
    auto& set_l = rgba ? s.sgsr_rgba_set : s.sgsr_r11_set;
    auto& pipe_l = rgba ? s.sgsr_rgba_layout : s.sgsr_r11_layout;
    auto& pipe = rgba ? s.sgsr_rgba : s.sgsr_r11;
    const bool ok = make_pipeline(spv.data(), spv.size() * 4, types, 2, 24, set_l, pipe_l, pipe);
    if (ok) logf("vk: upscaler: Qualcomm SGSR1 (%s) compute pipeline ready", rgba ? "RGBA16F" : "R11G11B10F");
    return ok;
}
/// (RX_VK_P2_SGSR_EDGE=<n>, live, 0 off; phase 2) SGSR1's edge threshold as n/255 (the shaders'
/// constant is 8/255, half or float): `edgeVote > threshold` picks the 12-tap edge-directed path, else the pixel keeps the
/// bilinear sample. A higher n sends more flat pixels (sky, far fields) down the cheap path; whole 16x8 / 8x8 groups of flat
/// pixels skip the edge math. The same pipelines as the stock ones, the SPIR-V with one more constant used by that compare
/// only. Every frame the same (no alternation). Empty when the compare is not found exactly once (logged)
std::vector<uint32_t> sgsr_with_edge_threshold(std::vector<uint32_t> w, int n255) {
    const auto half_value = [](uint32_t b) { return std::ldexp(1.0f + (float)(b & 1023u) / 1024.0f, (int)((b >> 10) & 31u) - 15); };
    const auto half_bits = [](float v) {
        int e = 0;
        const float m = std::frexp(v, &e);   // (v = m x 2^e, m in [0.5, 1))
        uint32_t f = (uint32_t)std::lround((2.0f * m - 1.0f) * 1024.0f), x = (uint32_t)(e - 1 + 15);
        if (f == 1024) f = 0, ++x;
        return x << 10 | f;
    };
    std::unordered_map<uint32_t, uint32_t> width;   // (OpTypeFloat id: its bits)
    std::unordered_map<uint32_t, size_t> eights;    // (an 8/255 OpConstant's id: where)
    size_t cmp_at = 0;
    uint32_t eight = 0;
    int cmps = 0;
    for (size_t i = 5, k; i < w.size() && (k = w[i] >> 16) != 0; i += k) {
        const uint32_t op = w[i] & 0xffff;
        if (op == 22 && k == 3) width[w[i + 1]] = w[i + 2];   // (OpTypeFloat)
        else if (op == 43 && k == 4) {                          // (OpConstant)
            const auto t = width.find(w[i + 1]);
            if (t == width.end()) continue;
            float v;
            if (t->second == 16) v = half_value(w[i + 3]);
            else std::memcpy(&v, &w[i + 3], 4);
            if (std::fabs(v - 8.0f / 255.0f) < 2e-4f) eights[w[i + 2]] = i;
        } else if (op == 186 && k == 5 && eights.count(w[i + 4]))   // (OpFOrdGreaterThan x, 8/255)
            ++cmps, cmp_at = i + 4, eight = w[i + 4];
    }
    if (cmps != 1) {
        logf("vk: RX_VK_P2_SGSR_EDGE: %d compares with 8/255 in the shader, one expected: not applied", cmps);
        return {};
    }
    const size_t at = eights[eight];
    const uint32_t type = w[at + 1];
    const float v = (float)n255 / 255.0f;
    uint32_t bits;
    if (width[type] == 16) bits = half_bits(v);
    else std::memcpy(&bits, &v, 4);
    const uint32_t id = w[3]++;   // (the module's id bound)
    w[cmp_at] = id;
    w.insert(w.begin() + (std::ptrdiff_t)(at + 4), {4u << 16 | 43u, type, id, bits});
    return w;
}

/// The SGSR pipeline of a variant (0 R11G11B10F 8x8, 1 RGBA16F, 2 R11G11B10F 16x8, 3 its LDS form) with the edge threshold n/255;
/// made once for each variant and value (the chain's lock held). Null pipe: not made (logged once)
struct SgsrEdgePipe {
    VkDescriptorSetLayout set = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkPipeline pipe = VK_NULL_HANDLE;
};
const SgsrEdgePipe& sgsr_edge_pipe(int variant, int n255) {
    static std::unordered_map<int, SgsrEdgePipe> made;
    const int key = variant << 16 | n255;
    if (const auto it = made.find(key); it != made.end()) return it->second;
    SgsrEdgePipe& e = made[key];
    const uint32_t* code[4] = {kSgsrR11G11B10Spv, kSgsrRgba16fSpv, kSgsrR11G11B10_16x8Spv, kSgsrR11G11B10_16x8LdsSpv};
    const size_t bytes[4] = {sizeof kSgsrR11G11B10Spv, sizeof kSgsrRgba16fSpv, sizeof kSgsrR11G11B10_16x8Spv,
                             sizeof kSgsrR11G11B10_16x8LdsSpv};
    const std::vector<uint32_t> spv = sgsr_with_edge_threshold(sgsr_with_edge_sharpness(code[variant], bytes[variant]), n255);
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    const bool ok = !spv.empty() && make_pipeline(spv.data(), spv.size() * 4, types, 2, 24, e.set, e.layout, e.pipe);
    logf("vk: RX_VK_P2_SGSR_EDGE=%d: SGSR1 variant %d edge threshold 8/255 -> %d/255 %s", n255, variant, n255,
         ok ? "pipeline ready, acts" : "not made: the stock pipeline runs");
    return e;
}
bool make_sgsr_stretch_lds() {
    State& s = st();
    if (s.sgsr_r11_16x8_lds) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    const std::vector<uint32_t> spv = sgsr_with_edge_sharpness(kSgsrR11G11B10_16x8LdsSpv, sizeof kSgsrR11G11B10_16x8LdsSpv);
    const bool ok = make_pipeline(spv.data(), spv.size() * 4, types, 2, 24,
                                  s.sgsr_r11_16x8_lds_set, s.sgsr_r11_16x8_lds_layout, s.sgsr_r11_16x8_lds);
    if (ok) logf("vk: upscaler: Qualcomm SGSR1 (R11G11B10F 16x8 Wave128 + 192B LDS green tile) compute pipeline ready");
    return ok;
}
bool make_sgsr_lite(int mode, bool rgba) {
    State& s = st();
    const int m = (mode == 2) ? 1 : 0;
    const int r = rgba ? 1 : 0;
    if (s.sgsr_lite[m][r]) return true;
    const VkDescriptorType types[2] = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE};
    const uint32_t* spv = nullptr;
    size_t spv_bytes = 0;
    if (m == 0) {
        spv = rgba ? kSgsrLite5TapRgba16fSpv : kSgsrLite5TapR11G11B10Spv;
        spv_bytes = rgba ? sizeof kSgsrLite5TapRgba16fSpv : sizeof kSgsrLite5TapR11G11B10Spv;
    } else {
        spv = rgba ? kSgsrLite1TapRgba16fSpv : kSgsrLite1TapR11G11B10Spv;
        spv_bytes = rgba ? sizeof kSgsrLite1TapRgba16fSpv : sizeof kSgsrLite1TapR11G11B10Spv;
    }
    const bool ok = make_pipeline(spv, spv_bytes, types, 2, 24,
                                  s.sgsr_lite_set[m][r], s.sgsr_lite_layout[m][r], s.sgsr_lite[m][r]);
    if (ok) logf("vk: upscaler: SGSR Lite mode=%d (%s 16x8 Wave128) compute pipeline ready",
                 mode, rgba ? "RGBA16F" : "R11G11B10F");
    return ok;
}
#endif

// 32-bit B10G11R11 temporal targets for SDR FSR 3.1 (halves s.color / s.output VRAM & bandwidth).
bool packed_color_supported() {
    static const bool ok = [] {
        if (!dev.features.shaderStorageImageExtendedFormats) return false;
        VkFormatProperties props{};
        vkGetPhysicalDeviceFormatProperties(dev.physical, VK_FORMAT_B10G11R11_UFLOAT_PACK32, &props);
        constexpr VkFormatFeatureFlags need = VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT | VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT;
        return (props.optimalTilingFeatures & need) == need;
    }();
    return ok;
}

bool make_packed_prep() {
    State& s = st();
    if (s.prep_packed) return true;
    if (s.prep_packed_tried) return false;
    s.prep_packed_tried = true;
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const VkDescriptorType prep_types[5] = {S, S, I, I, I};
    return make_pipeline(BUILTIN_SPV_ARGS(DLSS_PREP_PACKED_COMP_SPV), prep_types, 5, 84,
                         s.prep_packed_set, s.prep_packed_layout, s.prep_packed);
}

VkFormat temporal_target_format(int mode, bool hdr, bool pre, bool rgba, int opt_hdr, bool packed_storage) {
    if (((mode == ur::FSR3 && opt_hdr == 0) || mode == ur::SGSR2) && !hdr && !pre && !rgba && packed_storage)
        return VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    return VK_FORMAT_R16G16B16A16_SFLOAT;
}

#ifdef __ANDROID__
struct Sgsr2State {
    VkDescriptorSetLayout conv_set = VK_NULL_HANDLE;
    VkPipelineLayout conv_layout = VK_NULL_HANDLE;
    VkPipeline conv_pipe = VK_NULL_HANDLE;
    VkDescriptorSetLayout up_r11_set = VK_NULL_HANDLE, up_rgba_set = VK_NULL_HANDLE;
    VkPipelineLayout up_r11_layout = VK_NULL_HANDLE, up_rgba_layout = VK_NULL_HANDLE;
    VkPipeline up_r11_pipe = VK_NULL_HANDLE, up_rgba_pipe = VK_NULL_HANDLE;
    Image motion_depth;   // RGBA16F, rw x rh
    Image ycocg;          // R32_UINT, rw x rh
    Image history[2];     // RGBA16F, ow x oh
    uint32_t rw = 0, rh = 0, ow = 0, oh = 0;
    uint32_t parity = 0;
};
Sgsr2State& sgsr2_st() {
    static Sgsr2State& g = *new Sgsr2State;
    return g;
}

bool sgsr2_start() {
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) return false;
    Sgsr2State& g = sgsr2_st();
    const VkDescriptorType S = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, I = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    const VkDescriptorType types[5] = {S, S, S, I, I};
    if (!g.conv_pipe && !make_pipeline(kSgsr2ConvertSpv, sizeof kSgsr2ConvertSpv, types, 5, 48,
                                       g.conv_set, g.conv_layout, g.conv_pipe))
        return false;
    if (!g.up_rgba_pipe && !make_pipeline(kSgsr2UpscaleRgba16fSpv, sizeof kSgsr2UpscaleRgba16fSpv, types, 5, 48,
                                          g.up_rgba_set, g.up_rgba_layout, g.up_rgba_pipe))
        return false;
    if (packed_color_supported() && !g.up_r11_pipe)
        make_pipeline(kSgsr2UpscaleR11G11B10Spv, sizeof kSgsr2UpscaleR11G11B10Spv, types, 5, 48,
                      g.up_r11_set, g.up_r11_layout, g.up_r11_pipe);
    return true;
}

int sgsr2_prepare(VkCommandBuffer cmd, uint32_t rw, uint32_t rh, uint32_t ow, uint32_t oh, bool /*native_aa*/,
                  uint32_t* in_w, uint32_t* in_h, const char** why) {
    *in_w = rw, *in_h = rh;
    Sgsr2State& g = sgsr2_st();
    if (g.rw == rw && g.rh == rh && g.ow == ow && g.oh == oh &&
        g.motion_depth.image && g.ycocg.image && g.history[0].image && g.history[1].image)
        return 1;
    if (!make_image(cmd, g.motion_depth, VK_FORMAT_R16G16B16A16_SFLOAT, rw, rh) ||
        !make_image(cmd, g.ycocg, VK_FORMAT_R32_UINT, rw, rh) ||
        !make_image(cmd, g.history[0], VK_FORMAT_R16G16B16A16_SFLOAT, ow, oh) ||
        !make_image(cmd, g.history[1], VK_FORMAT_R16G16B16A16_SFLOAT, ow, oh)) {
        if (why) *why = "SGSR2 images were not made";
        return -1;
    }
    g.rw = rw, g.rh = rh, g.ow = ow, g.oh = oh, g.parity = 0;
    logf("vk: sgsr2: initialized %ux%u -> %ux%u (2-pass FP16 Wave128)", rw, rh, ow, oh);
    return 2;
}

bool sgsr2_evaluate(VkCommandBuffer cmd, const TemporalFrame& f) {
    State& s = st();
    Sgsr2State& g = sgsr2_st();
    const uint32_t rw = f.render_w, rh = f.render_h;
    const uint32_t ow = f.output.width, oh = f.output.height;
    const bool packed_out = f.output.format == VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    const VkPipeline up_pipe = packed_out ? g.up_r11_pipe : g.up_rgba_pipe;
    const VkPipelineLayout up_layout = packed_out ? g.up_r11_layout : g.up_rgba_layout;
    if (!g.conv_pipe || !up_pipe) return false;

    struct Sgsr2Pc {
        float renderSize[2];
        float rcpRenderSize[2];
        float outputSize[2];
        float rcpOutputSize[2];
        float jitterOffset[2];
        float preExposure;
        uint32_t resetFlag;
    };
    static_assert(sizeof(Sgsr2Pc) == 48, "SGSR2 push constants must be 48 bytes");
    const Sgsr2Pc pc{
        {(float)rw, (float)rh},
        {1.0f / (float)rw, 1.0f / (float)rh},
        {(float)ow, (float)oh},
        {1.0f / (float)ow, 1.0f / (float)oh},
        {f.jitter[0], f.jitter[1]},
        1.0f,
        f.reset ? 1u : 0u,
    };

    // Pass 1: Convert (color -> 11-11-10 YCoCg, 3x3 depth dilation & disocclusion, motion -> UV)
    {
        const VkDescriptorImageInfo info[5] = {
            {s.point, f.color.view, VK_IMAGE_LAYOUT_GENERAL},
            {s.point, f.depth.view, VK_IMAGE_LAYOUT_GENERAL},
            {s.point, f.motion.view, VK_IMAGE_LAYOUT_GENERAL},
            {VK_NULL_HANDLE, g.motion_depth.view, VK_IMAGE_LAYOUT_GENERAL},
            {VK_NULL_HANDLE, g.ycocg.view, VK_IMAGE_LAYOUT_GENERAL},
        };
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].pImageInfo = &info[i];
            w[i].descriptorType = i < 3 ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        }
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, g.conv_pipe);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, g.conv_layout, 0, 5, w);
        vkCmdPushConstants(cmd, g.conv_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        vkCmdDispatch(cmd, (rw + 15) / 16, (rh + 7) / 8, 1);
    }

    // Narrow COMPUTE -> COMPUTE barrier between Pass 1 and Pass 2
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT,
                  VK_ACCESS_2_SHADER_SAMPLED_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                      VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT);

    // Pass 2: Temporal Upscale (3x3 YCoCg Lanczos + AABB, 5-tap Catmull-Rom history, blend -> output)
    {
        const uint32_t cur = g.parity & 1u, prev = cur ^ 1u;
        const VkDescriptorImageInfo info[5] = {
            {s.linear, g.motion_depth.view, VK_IMAGE_LAYOUT_GENERAL},
            {s.point, g.ycocg.view, VK_IMAGE_LAYOUT_GENERAL},
            {s.linear, g.history[prev].view, VK_IMAGE_LAYOUT_GENERAL},
            {VK_NULL_HANDLE, g.history[cur].view, VK_IMAGE_LAYOUT_GENERAL},
            {VK_NULL_HANDLE, f.output.view, VK_IMAGE_LAYOUT_GENERAL},
        };
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].pImageInfo = &info[i];
            w[i].descriptorType = i < 3 ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        }
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, up_pipe);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, up_layout, 0, 5, w);
        vkCmdPushConstants(cmd, up_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        vkCmdDispatch(cmd, (ow + 15) / 16, (oh + 7) / 8, 1);
        g.parity ^= 1u;
    }

    // Narrow COMPUTE -> COMPUTE barrier so dlss_out.comp sees f.output writes
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_SAMPLED_READ_BIT);
    return true;
}

void sgsr2_release() {
    Sgsr2State& g = sgsr2_st();
    drop_image(g.motion_depth);
    drop_image(g.ycocg);
    drop_image(g.history[0]);
    drop_image(g.history[1]);
    g.rw = g.rh = g.ow = g.oh = g.parity = 0;
}

uint64_t sgsr2_memory() {
    const Sgsr2State& g = sgsr2_st();
    uint64_t total = 0;
    for (const Image* im : {&g.motion_depth, &g.ycocg, &g.history[0], &g.history[1]})
        if (im->image) total += allocation_size(im->memory);
    return total;
}

const TemporalEngine* sgsr2_engine() {
    static const TemporalEngine e = {
        "Qualcomm SGSR 2",
        "SGSR2",
        sgsr2_start,
        sgsr2_prepare,
        sgsr2_evaluate,
        sgsr2_release,
        sgsr2_memory,
        nullptr,
        true,
        false,
        nullptr,
    };
    return &e;
}
#else
const TemporalEngine* sgsr2_engine() { return nullptr; }
#endif

/// A view of a depth texture's depth alone, for sampling (made once per image)
VkImageView depth_view(Texture* t) {
    State& s = st();
    const uint64_t gen = texture_destroy_generation();
    if (gen != s.depth_views_gen) {   // (a texture was destroyed: its image's view may be stale)
        auto old = std::move(s.depth_views);
        s.depth_views.clear();
        later([old] {
            for (const auto& [image, view] : old) vkDestroyImageView(dev.device, view, nullptr);
        });
        s.depth_views_gen = gen;
    }
    if (auto it = s.depth_views.find(t->image); it != s.depth_views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = t->image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = t->format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) v = VK_NULL_HANDLE;
    s.depth_views[t->image] = v;
    return v;
}

/// (claysong) A view of the scene's colour target in its own format, level 0, to sample and to store into (temporal_pre_bloom:
/// the engine's picture written back into it). Made once per image, as depth_view's
VkImageView color_view(const Texture* t) {
    State& s = st();
    const uint64_t gen = texture_destroy_generation();
    if (gen != s.color_views_gen) {   // (a texture was destroyed: its image's view may be stale)
        auto old = std::move(s.color_views);
        s.color_views.clear();
        later([old] {
            for (const auto& [image, view] : old) vkDestroyImageView(dev.device, view, nullptr);
        });
        s.color_views_gen = gen;
    }
    if (auto it = s.color_views.find(t->image); it != s.color_views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = t->image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = t->format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) v = VK_NULL_HANDLE;
    s.color_views[t->image] = v;
    return v;
}

// ---- actor motion: the skinned draws drawn again into the motion, each pixel they show moved by its own bones ----

using ActorPush = dlss_actor::Push;

/// Its pipeline, once (false: none, the motion stays the camera's)
bool make_actor_pipeline() {
    State& s = st();
    if (s.actor) return true;
    if (s.actor_tried) return false;
    s.actor_tried = true;
    VkPhysicalDeviceFeatures2 f{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    vkGetPhysicalDeviceFeatures2(dev.physical, &f);
    if (!dev.vk12.bufferDeviceAddress || !f.features.shaderInt64) {   // (its shaders read the game's buffers by their addresses)
        logf("vk: upscaler: no buffer device addresses or 64-bit integers in shaders: camera motion alone");
        return false;
    }
    VkDescriptorSetLayoutBinding b[2]{};
    b[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 2, li.pBindings = b;
    VkDescriptorSetLayout set{};
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &set) != VK_SUCCESS) return false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof(ActorPush)};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.actor_layout) != VK_SUCCESS) return false;
    IntelDriverGate gate;
    VkShaderModule m[2]{};
    const auto vert = BUILTIN_SPV(DLSS_ACTOR_VERT_SPV), frag = BUILTIN_SPV(DLSS_ACTOR_FRAG_SPV);
    const uint32_t* code[2] = {vert.code, frag.code};
    const size_t size[2] = {vert.size, frag.size};
    for (int i = 0; i < 2; i++) {
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = size[i], mi.pCode = code[i];
        if (extern_guarded_shader_module(&mi, &m[i]) != VK_SUCCESS) return false;
    }
    VkPipelineShaderStageCreateInfo stages[2]{};
    for (int i = 0; i < 2; i++) {
        stages[i] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO};
        stages[i].stage = i ? VK_SHADER_STAGE_FRAGMENT_BIT : VK_SHADER_STAGE_VERTEX_BIT;
        stages[i].module = m[i], stages[i].pName = "main";
    }
    VkPipelineVertexInputStateCreateInfo vi{VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo ia{VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
    ia.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    VkPipelineViewportStateCreateInfo vp{VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
    vp.viewportCount = vp.scissorCount = 1;
    VkPipelineRasterizationStateCreateInfo rs{VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
    rs.polygonMode = VK_POLYGON_MODE_FILL, rs.cullMode = VK_CULL_MODE_NONE, rs.lineWidth = 1.0f;
    VkPipelineMultisampleStateCreateInfo ms{VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
    ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
    VkPipelineColorBlendAttachmentState ba{};
    ba.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT;
    VkPipelineColorBlendStateCreateInfo cb{VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    cb.attachmentCount = 1, cb.pAttachments = &ba;
    const VkDynamicState dyn[2] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
    VkPipelineDynamicStateCreateInfo ds{VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO};
    ds.dynamicStateCount = 2, ds.pDynamicStates = dyn;
    const VkFormat format = VK_FORMAT_R16G16_SFLOAT;
    VkPipelineRenderingCreateInfo ri{VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
    ri.colorAttachmentCount = 1, ri.pColorAttachmentFormats = &format;
    VkGraphicsPipelineCreateInfo gi{VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    gi.pNext = &ri;
    gi.stageCount = 2, gi.pStages = stages;
    gi.pVertexInputState = &vi, gi.pInputAssemblyState = &ia, gi.pViewportState = &vp, gi.pRasterizationState = &rs;
    gi.pMultisampleState = &ms, gi.pColorBlendState = &cb, gi.pDynamicState = &ds, gi.layout = s.actor_layout;
    const bool ok = extern_guarded_graphics(VK_NULL_HANDLE, &gi, &s.actor) == VK_SUCCESS;
    for (VkShaderModule x : m) vkDestroyShaderModule(dev.device, x, nullptr);
    if (!ok) s.actor = VK_NULL_HANDLE, logf("vk: upscaler: the actor motion's pipeline was not made: camera motion alone");
    return ok;
}

/// A range of guest memory as this recording binds it, by its device address (the pools and their mirrors have them)
uint64_t device_address(const BufferRef& r) {
    if (!r) return 0;
    VkBufferDeviceAddressInfo da{VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
    da.buffer = r.buffer;
    const VkDeviceAddress base = vkGetBufferDeviceAddress(dev.device, &da);
    return base ? base + r.offset : 0;
}

constexpr uint64_t kPoseBytes = 4 << 20;   // (a pose buffer: 280 bones of 48 bytes are 13 KB a draw, 300 of them)

/// The skinned draws into the scene (cam's depth) with a pose of the frame before (the engine's last), drawn into the motion
/// image over the camera's motion. Each one's pose (bones and origin), as its draw read it (temporal_note_skinned_draw),
/// else copied on the GPU from where the game has it, goes into this frame's pose buffer, for this frame and the next.
/// before: the frame before's camera without its jitter. history:
/// the engine has the frame before. last: the frame the poses to pair with were kept at (the engine's last frame, or frame
/// generation's inputs' last: fg_inputs), a pose of any other frame not paired. Returns the draws drawn
int actor_motion(VkCommandBuffer cmd, const Camera& cam, const float* before, uint32_t rw, uint32_t rh, VkImageView dview,
                 bool history, uint64_t last) {
    State& s = st();
    struct Timed {
        State& s;
        std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
        ~Timed() { s.actor_ns += (std::chrono::steady_clock::now() - t0).count(); }
    } timed{s};
    std::vector<State::Skin> skins = std::move(s.skins);
    s.skins.clear();
    std::unordered_map<uint64_t, State::Pose> old = std::move(s.poses);
    s.poses.clear();
    if (skins.empty() || !make_actor_pipeline()) return 0;
    for (auto& b : s.pose_buffers)
        if (!b.buffer) {
            if (!create_device_buffer(kPoseBytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT,
                                      b.buffer, b.memory))
                return b = {}, 0;
            b.address = device_address({b.buffer, 0, kPoseBytes, 0});
        }
    const uint64_t now = texture_frame_no();
    const State::PoseBuffer& here = s.pose_buffers[s.pose_at];
    const State::PoseBuffer& there = s.pose_buffers[s.pose_at ^ 1];
    // (the dlss_actor_tolerance setting, RX_VK_DLSS_ACTOR_TOL: 0 Auto, 64; else the steps plus one)
    static const uint32_t tolerance =
        settings_start().dlss_actor_tolerance > 0 ? (uint32_t)(settings_start().dlss_actor_tolerance - 1) : 64u;
    std::vector<ActorPush> draws;
    std::vector<uint32_t> counts;
    // (the poses read at the draws go through a host-visible stage, copied into the pose buffer in one go after the loop: the
    // GPU's order as the copies from the game's memory had it, and no write into a buffer a frame in flight still reads)
    State::Upload& stage = s.pose_stages[s.pose_stage_at];
    s.pose_stage_at = (s.pose_stage_at + 1) % (int)(sizeof s.pose_stages / sizeof s.pose_stages[0]);
    const bool any_read =
        std::any_of(skins.begin(), skins.end(), [](const State::Skin& k) { return k.pose != State::Skin::kNoPose; });
    if (any_read && !stage.buffer &&
        !create_buffer_cached(kPoseBytes, VK_BUFFER_USAGE_TRANSFER_SRC_BIT, stage.buffer, stage.memory, &stage.map))
        stage = {};
    std::vector<VkBufferCopy> staged;
    // (which of the frame before's draws each of this frame's is. A draw with its pose read at the draw pairs by place (its
    // origin plus its bones' mean translation: dlss_actor::place_of): all copies of its model at once, the nearest pairs
    // first, or by draw order where that is as good, never further apart than the reach: dlss_actor::pair_by_place. Else
    // the same n-th draw of the model as before.
    // The reach is a speed, RX_VK_DLSS_ACTOR_REACH world units a second (default 60), times the time between the two poses,
    // that time taken as 1/60 s at the least and 1/30 s at the most. It holds for a model drawn once (Linking, Steed, a boss) too,
    // since a lone copy can be another one (a Hint Stone drawn by the other model the frame before: this model's only
    // copy then is the next stone, 2.3 away), so it must not refuse an actor that really moved: as a distance a frame, a
    // hitch or a low base frame rate (frame generation from 30 fps) took actors past it and they lost their motion for that
    // frame, ghosting the ones that move most. 60 a second is 1 a frame at 60 fps, and some ten times a running Hero (about
    // 6 a second). The 1/30 s keeps the reach (2 at the default) under the stones' 2.3 after any gap: past it, draw order,
    // which wins whenever it pairs more copies, pairs a whole row with its neighbours (each stone's frame before the next
    // one's, once a stone changes model), and a lone stone takes its neighbour. The cost: across a gap longer than 1/30 s (a
    // hitch, a base under 30 fps) an actor that moved more than 2 units keeps only the camera's motion for that frame)
    // (the dlss_actor_reach setting, RX_VK_DLSS_ACTOR_REACH in whole units: 0 Auto, 60; else the units plus one)
    static const float speed = [] {
        const int set = settings_start().dlss_actor_reach;
        if (set <= 0) return 60.0f;
        logf("vk: actor motion: copies of a model pair within %d world units a second (dlss_actor_reach)", set - 1);
        return (float)(set - 1);
    }();
    const std::chrono::steady_clock::time_point taken = std::chrono::steady_clock::now();
    const double between = s.poses_time == std::chrono::steady_clock::time_point{}
                               ? 1.0 / 60.0
                               : std::chrono::duration<double>(taken - s.poses_time).count();
    s.poses_time = taken;
    const float reach = speed * (float)std::clamp(between, 1.0 / 60.0, 1.0 / 30.0);
    const auto read_at_draw = [&](const State::Skin& k) {
        return k.pose != State::Skin::kNoPose && stage.map && (size_t)k.pose + 16 + (size_t)k.nbones * 48 <= s.pose_bytes.size();
    };
    struct Copies {
        std::vector<dlss_actor::Placed> now, then;
        std::vector<size_t> skin;    // (now's: its index in skins)
        std::vector<uint64_t> key;   // (then's: its key)
    };
    std::unordered_map<uint64_t, Copies> models;
    for (const auto& [key, p] : old)
        if (p.placed) {
            Copies& c = models[key >> 8];
            c.then.push_back({{p.place[0], p.place[1], p.place[2]}, (int)(key & 0xff)});
            c.key.push_back(key);
        }
    std::vector<float> places(skins.size() * 3, 0.0f);
    for (size_t i = 0; i < skins.size(); i++) {
        const State::Skin& k = skins[i];
        if (k.k.depth != cam.depth || !read_at_draw(k)) continue;
        float* place = &places[i * 3];
        dlss_actor::place_of(s.pose_bytes.data() + k.pose, k.nbones, place);
        Copies& c = models[k.key >> 8];
        c.now.push_back({{place[0], place[1], place[2]}, (int)(k.key & 0xff)});
        c.skin.push_back(i);
    }
    std::vector<uint64_t> pair_key(skins.size(), 0);
    std::vector<char> paired(skins.size(), 0);
    std::unordered_set<uint64_t> taken_by_place;   // (the frame before's draws paired by place: not a fallback's by n-th too)
    for (const auto& [model, c] : models) {
        if (c.now.empty() || c.then.empty()) continue;
        const std::vector<int> pairs = dlss_actor::pair_by_place(c.now, c.then, reach);
        for (size_t a = 0; a < pairs.size(); a++)
            if (pairs[a] >= 0)
                pair_key[c.skin[a]] = c.key[pairs[a]], paired[c.skin[a]] = 1, taken_by_place.insert(c.key[pairs[a]]);
    }
    uint32_t at = 0;
    for (size_t i = 0; i < skins.size(); i++) {
        const State::Skin& k = skins[i];
        if (k.k.depth != cam.depth) continue;
        const uint32_t bytes = 16 + k.nbones * 48;
        if (at + bytes > kPoseBytes) break;
        const bool placed = read_at_draw(k);
        const float* place = &places[i * 3];
        if (placed) {
            std::memcpy((uint8_t*)stage.map + at, s.pose_bytes.data() + k.pose, bytes);
            staged.push_back({at, at, bytes});
            s.poses_read++;
        } else {
            // (this frame's pose, from where the game has it now: its bones, then its origin at the object's 0x40)
            const BufferRef bones = gpu_buffer_bind(k.k.bones, (uint64_t)k.nbones * 48, false);
            const BufferRef origin = gpu_buffer_bind(k.k.object + 0x40, 12, false);
            if (!bones || !origin) {
                s.actor_skipped++;
                continue;
            }
            const VkBufferCopy c0{origin.offset, at, 12}, c1{bones.offset, at + 16, (uint64_t)k.nbones * 48};
            vkCmdCopyBuffer(cmd, origin.buffer, here.buffer, 1, &c0);
            vkCmdCopyBuffer(cmd, bones.buffer, here.buffer, 1, &c1);
            s.poses_copied++;
        }
        State::Pose& kept = s.poses[k.key];
        kept = {at, k.nbones, now, placed, {place[0], place[1], place[2]}};
        const uint32_t mine = at;
        at += (bytes + 15) & ~15u;
        // (the frame before's draw it pairs with: by place (above) when that frame's copies of its model were read at their
        // draws too, else its n-th, as before, unless that one is already another draw's by place)
        auto it = old.end();
        const auto m = placed ? models.find(k.key >> 8) : models.end();
        if (m == models.end() || m->second.then.empty()) {
            if (!taken_by_place.count(k.key)) it = old.find(k.key);
        } else if (paired[i]) {
            it = old.find(pair_key[i]);
        }
        if (!history || it == old.end() || it->second.frame != last || it->second.nbones != k.nbones) {
            s.actor_skipped++;
            continue;
        }
        // (the vertices and indices where the game has them: its buffers as this recording binds them)
        const uint64_t va = device_address(gpu_buffer_bind(k.k.vbuf, k.k.vsize, false));
        const uint64_t ia = device_address(gpu_buffer_bind(k.k.ibuf, (uint64_t)k.k.count << k.k.itype, false));
        if (!va || !ia || va % 4 || k.k.count <= 0 || k.k.itype < 0 || k.k.itype > 2) {
            s.actor_skipped++;
            continue;
        }
        ActorPush a{};
        a.vertices = va, a.count = (uint32_t)std::min<uint64_t>(k.k.vsize / k.k.stride, UINT32_MAX);
        dlss_actor::index_start(ia, k.k.itype, &a.indices, &a.first);
        a.origins[0] = here.address + mine, a.origins[1] = there.address + it->second.at;
        a.bones[0] = a.origins[0] + 16, a.bones[1] = a.origins[1] + 16;
        a.nbones = k.nbones;
        a.itype = (uint32_t)k.k.itype, a.base_vertex = k.k.base_vertex;
        a.stride = k.k.stride / 4, a.pos = k.k.pos, a.sets = (uint32_t)k.k.sets;
        for (int n = 0; n < 2; n++) a.joints[n] = k.k.joints[n], a.weights[n] = k.k.weights[n];
        a.formats = k.k.formats;
        a.tolerance = tolerance;
        draws.push_back(a);
        counts.push_back((uint32_t)k.k.count);
    }
    if (!staged.empty()) {
        flush_mapped(stage.memory, at);
        vkCmdCopyBuffer(cmd, stage.buffer, here.buffer, (uint32_t)staged.size(), staged.data());
    }
    s.pose_at ^= 1;
    if (draws.empty()) return 0;
    // (the cameras: this frame's as drawn, the frame before's without its jitter, the jitter, the render size)
    State::Upload& u = s.uploads[s.upload_at];
    s.upload_at = (s.upload_at + 1) % (int)(sizeof s.uploads / sizeof s.uploads[0]);
    if (!u.buffer && !create_buffer_cached(dlss_actor::kHeadWords * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, u.buffer, u.memory, &u.map))
        return u = {}, 0;
    float* head = (float*)u.map;
    std::memcpy(head, cam.current, 64);
    std::memcpy(head + 16, before, 64);
    head[32] = cam.jitter[0], head[33] = cam.jitter[1], head[34] = (float)rw, head[35] = (float)rh;
    flush_mapped(u.memory, dlss_actor::kHeadWords * 4);
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT);   // (the poses copied)
    VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    ca.imageView = s.motion.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
    ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, {rw, rh}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
    vkCmdBeginRendering(cmd, &ri);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.actor);
    const VkViewport viewport{0, 0, (float)rw, (float)rh, 0.0f, 1.0f};
    const VkRect2D scissor{{0, 0}, {rw, rh}};
    vkCmdSetViewport(cmd, 0, 1, &viewport);
    vkCmdSetScissor(cmd, 0, 1, &scissor);
    const VkDescriptorBufferInfo bi{u.buffer, 0, dlss_actor::kHeadWords * 4};
    const VkDescriptorImageInfo ii{s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL};
    VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
    w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, w[0].pBufferInfo = &bi;
    w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    w[1].pImageInfo = &ii;
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.actor_layout, 0, 2, w);
    for (size_t i = 0; i < draws.size(); i++) {   // (vertex i of a draw is its i-th index)
        vkCmdPushConstants(cmd, s.actor_layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, sizeof draws[i], &draws[i]);
        vkCmdDraw(cmd, counts[i], 1, 0, 0);
    }
    vkCmdEndRendering(cmd);
    s.actor_draws += draws.size(), s.actor_frames++;
    return (int)draws.size();
}

/// The bones a skinned draw's vertices use (the largest joint with a weight, plus one), read once a model; 0 when its
/// buffers cannot be read
uint32_t bones_used(const SkinnedDraw& k) {
    if (k.count <= 0 || k.count > (1 << 20) || k.itype < 0 || k.itype > 2 || !k.stride) return 0;
    std::vector<uint8_t> idx((size_t)k.count << k.itype);
    if (!memory_read_as_submitted(k.ibuf, idx.data(), idx.size())) return 0;
    uint32_t lo = UINT32_MAX, hi = 0;
    for (int i = 0; i < k.count; i++) {
        uint32_t v = 0;
        std::memcpy(&v, idx.data() + ((size_t)i << k.itype), (size_t)1 << k.itype);
        lo = std::min(lo, v), hi = std::max(hi, v);
    }
    const int64_t first = (int64_t)k.base_vertex + lo, n = (int64_t)hi - lo + 1;
    if (first < 0 || n > (1 << 20) || (uint64_t)(first + n) * k.stride > k.vsize) return 0;
    std::vector<uint8_t> v((size_t)n * k.stride);
    if (!memory_read_as_submitted(k.vbuf + (uint64_t)first * k.stride, v.data(), v.size())) return 0;
    uint32_t most = 0;
    for (int64_t i = 0; i < n; i++) {
        const uint8_t* q = v.data() + (size_t)i * k.stride;
        for (int set = 0; set < k.sets; set++)
            for (int j = 0; j < ((k.formats & (dlss_actor::kSingle << set)) ? 1 : (k.formats & (dlss_actor::kPair << set)) ? 2 : 4);
                 j++) {   // (one in a single set, two in a pair; a set without weights weighs 1)
                if (!(k.formats & (dlss_actor::kNoWeight << set)) && !q[k.weights[set] + j]) continue;
                uint32_t joint = 0;
                if (k.formats & (dlss_actor::kByteJoints << set)) joint = q[k.joints[set] + j];
                else std::memcpy(&joint, q + k.joints[set] + 2 * j, 2);
                most = std::max(most, joint + 1);
            }
    }
    return most;
}

/// The chain's images and buffers let go (the engine's own: its release)
void drop_all() {
    State& s = st();
    for (Image* im : {&s.color, &s.depth, &s.motion, &s.output}) drop_image(*im);
    for (auto& pb : s.pose_buffers)   // (the actor motion's poses and cameras)
        if (pb.buffer) {
            const State::PoseBuffer gone = pb;
            later([gone] { destroy_buffer(gone.buffer, gone.memory); });
            pb = {};
        }
    for (auto* ring : {&s.uploads, &s.pose_stages})
        for (auto& u : *ring)
            if (u.buffer) {
                const State::Upload gone = u;
                later([gone] { destroy_buffer(gone.buffer, gone.memory); });
                u = {};
            }
    s.poses.clear(), s.skins.clear(), s.model_bones.clear();
    s.pose_bytes = {}, s.poses_time = {};
    for (auto* views : {&s.depth_views, &s.color_views})   // (claysong: the scene's colour views too)
        if (!views->empty()) {
            auto old = std::move(*views);
            views->clear();
            later([old] {
                for (const auto& [image, view] : old) vkDestroyImageView(dev.device, view, nullptr);
            });
        }
}

}  // namespace

void temporal_later(std::function<void()> f) { later(std::move(f)); }

bool temporal_scene_format(VkFormat format) {
    if (format == VK_FORMAT_B10G11R11_UFLOAT_PACK32) return true;
    return format == VK_FORMAT_R16G16B16A16_SFLOAT && scene_rgba16f() &&
           (temporal_off() || ur::takes_rgba16f_scene(temporal_mode()));
}

bool temporal_colour_pair(VkFormat input, VkFormat output) {
    if (input == VK_FORMAT_B10G11R11_UFLOAT_PACK32 && output == VK_FORMAT_B10G11R11_UFLOAT_PACK32) return true;
    return input == VK_FORMAT_R16G16B16A16_SFLOAT && output == VK_FORMAT_R16G16B16A16_SFLOAT &&
           temporal_scene_format(input);
}

void temporal_note_scene_draw(const Texture* color0, uint32_t width, uint32_t height, Texture* depth, uint64_t camera,
                              uint64_t camera_size) {
    // (only a size the gameplay upscale's output can come from: 1 to 3 times smaller. A smaller target with a camera (the
    // pause screen's model views, a reflection) is never the scene; one this size that is not either is left by the checks
    // below: the format, the camera's own size and perspective, the largest in the frame, and the upscale's input)
    if (!color0 || !depth || !camera || camera_size < 0x230 || !temporal_scene_size(width, height)) return;
    // (with the Upscaler Off too: its stretch takes the fixed shares' networks only with the frame's scene as their input)
    // (and with no engine, for frame generation's inputs: temporal_fg_inputs)
    // (and for the mods' World roots' depth test: temporal_world_depth; and their world layer: temporal_world_scene)
    // (and for the mods' screen effects that sample the depth: temporal_scene_depth)
    if (!temporal_scene_format(color0->format) ||
        (!temporal_wanted() && !temporal_off() && !temporal_fg_inputs() && !world_depth_wanted() && !world_layer_any() &&
         !fx_depth_wanted() && !reshade::depth_requested.load(std::memory_order_relaxed)))
        return;
    State& s = st();
    const uint64_t now = texture_frame_no();
    const uint64_t area = (uint64_t)width * height;
    if (s.cam_fast_frame.load(std::memory_order_relaxed) == now &&
        area <= s.cam_fast_area.load(std::memory_order_relaxed))
        return;
    std::lock_guard lk(s.mu);
    if (s.cam.valid && s.cam.frame == now && area <= (uint64_t)s.cam.width * s.cam.height)
        return;   // (the largest one of the frame wins)
    // (and the world layer's: the largest of the frame too, a smaller one after the upscale took cam left out)
    const bool world = !(s.world_cam.valid && s.world_cam.frame == now &&
                         (uint64_t)width * height <= (uint64_t)s.world_cam.width * s.world_cam.height);
    float c[0x230 / 4];
    if (!memory_read_as_submitted(camera, c, sizeof c)) return;
    // (the target's size at 0x120; the projection at 0x70, its w row (0, 0, -1, 0) at 0xa0)
    if (c[0x120 / 4] != (float)width || c[0x124 / 4] != (float)height || c[0xa0 / 4] != 0.0f || c[0xa4 / 4] != 0.0f ||
        c[0xa8 / 4] != -1.0f || c[0xac / 4] != 0.0f)
        return;
    Camera& k = s.cam;
    std::memcpy(k.current, c + 0x30 / 4, sizeof k.current);
    std::memcpy(k.projection, c + 0x70 / 4, sizeof k.projection);   // (the block's projection, after the view-projection)
    // (the offset sead's projection gave the frustum, in its third column: 2 * offset, which moves the picture by -that)
    k.jitter[0] = -c[0x78 / 4], k.jitter[1] = -c[0x88 / 4];
    // (its planes and field of view, for an engine that wants them (FSR's depth heuristics): an OpenGL-style projection, depth
    // -1 to 1, P[2][2] = -(f + n) / (f - n) and P[2][3] = -2fn / (f - n); 0 when they do not read as one)
    const float p11 = c[0x84 / 4], p22 = c[0x98 / 4], p23 = c[0x9c / 4];
    const float n = p23 / (p22 - 1.0f), f = p23 / (p22 + 1.0f);
    const bool plain = std::isfinite(n) && n > 0.0f && p11 > 0.0f && (!std::isfinite(f) || f > n);
    k.near_z = plain ? n : 0.0f, k.far_z = plain ? (std::isfinite(f) ? f : 1e9f) : 0.0f;
    k.fov_y = plain ? 2.0f * std::atan(1.0f / p11) : 0.0f;
    k.width = width, k.height = height, k.depth = depth, k.depth_gen = texture_destroy_generation(), k.frame = now;
    k.scene_format = color0->format;
    k.color = color0;
    k.valid = true;
    s.cam_fast_area.store(area, std::memory_order_relaxed);
    s.cam_fast_frame.store(now, std::memory_order_relaxed);
    if (world) s.world_cam = k;
    if (reshade::depth_requested.load(std::memory_order_relaxed))
        s.reshade_depth = {depth, width, height, k.depth_gen, now};
    // (claysong) DLAA before the bloom: the scene at the output's size (as last seen: a frame that changed it runs DLAA at the
    // network), and this frame's pass list started (temporal_pre_bloom)
    const bool pre = pre_bloom_wanted(temporal_mode()) && width == s.out_w.load(std::memory_order_relaxed) &&
                     height == s.out_h.load(std::memory_order_relaxed);
    if (s.pre_frame != now) s.pre = {}, s.pre_frame = now;
    s.pre_scene_frame.store(pre ? now : 0, std::memory_order_relaxed);
    s.pre_scene.store(pre ? color0 : nullptr, std::memory_order_relaxed);
}

bool temporal_scene_size(uint32_t width, uint32_t height) {
    const State& s = st();
    return dlss_checks::scene_size_fits(width, height, s.out_w.load(std::memory_order_relaxed),
                                        s.out_h.load(std::memory_order_relaxed));
}

MkwVkJitter temporal_jitter_sample() {
    static const bool off = env_switch("RX_VK_DLSS_JITTER") == 0;
    static const bool fsr3_off = env_switch("RX_VK_FSR_JITTER") == 0;   // (claysong: FSR 3.1's own switch, on the chain too)
    State& s = st();
    const int mode = temporal_mode();
    if (off || mode == ur::GAME || (mode == ur::FSR3 && fsr3_off)) return {};
    const uint64_t last = s.last_frame.load(std::memory_order_relaxed);
    if (s.engines[slot_of(mode)].failed.load(std::memory_order_relaxed) || !last) return {};
    return s.jitter.read(texture_frame_no());
}

uint32_t temporal_jitter_size(int axis) {
    const MkwVkJitter sample = temporal_jitter_sample();
    return axis == 2 ? sample.phases : axis ? sample.height : sample.width;
}

int temporal_status(char* b, size_t n) {
    State& s = st();
    const uint64_t last = s.last_frame.load(std::memory_order_relaxed);
    const int mode = temporal_mode();
    if (mode == ur::GAME || !last || texture_frame_no() - last > 30) return 0;
    std::lock_guard lk(s.mu);
    const Engine& k = engine_of(mode);
    if (k.failed || !k.e) return 0;
    // (the chain's own video memory: the images and buffers it made here, and what the engine says it holds, when it says)
    uint64_t own = 0;
    for (const Image* im : {&s.color, &s.depth, &s.motion, &s.output})
        if (im->image) own += allocation_size(im->memory);
    for (const auto& pb : s.pose_buffers)
        if (pb.buffer) own += allocation_size(pb.memory);
    for (const auto& u : s.uploads)
        if (u.buffer) own += allocation_size(u.memory);
    const uint64_t engine = k.e->memory();
    const uint64_t draws = s.actor_draws - s.status_draws, frames = s.actor_frames - s.status_frames;
    char feature[48] = "";
    if (engine) snprintf(feature, sizeof feature, ", its own %llu MB", (unsigned long long)(engine >> 20));
    char passed[64] = "";
    if (s.status_passed) snprintf(passed, sizeof passed, ", %llu left to the game's network", (unsigned long long)s.status_passed);
    char pre[64] = "";   // (claysong: DLAA before the game's bloom and tone map, temporal_pre_bloom)
    if (s.status_pre) snprintf(pre, sizeof pre, " (%llu before the bloom)", (unsigned long long)s.status_pre);
    snprintf(b, n, "; %s: %llu frames drawn%s%s, %llu made, jitter %+.3f %+.3f px%s, actor motion %llu draws in %llu "
             "frames (%.3f ms CPU a frame; poses %llu read at the draw, %llu copied later), its images %llu MB%s",
             name_of(mode), (unsigned long long)s.status_drawn, pre, passed, (unsigned long long)s.engines_made,
             s.status_jitter[0], s.status_jitter[1], s.status_motion ? "" : " (no motion)",
             (unsigned long long)draws, (unsigned long long)frames, frames ? s.actor_ns / 1e6 / (double)frames : 0.0,
             (unsigned long long)s.poses_read, (unsigned long long)s.poses_copied, (unsigned long long)(own >> 20), feature);
    s.status_draws = s.actor_draws, s.status_frames = s.actor_frames, s.actor_ns = 0, s.status_drawn = s.status_passed = s.status_pre = 0;
    s.poses_read = s.poses_copied = 0;
    return mode;
}

bool temporal_scene_now() {
    const uint64_t asked = st().asked_frame.load(std::memory_order_relaxed);
    return asked && texture_frame_no() - asked <= 2;
}

bool temporal_camera_cut(const float reproject[16], const float projection[16]) {
    static const bool on = env_switch("RX_VK_DLSS_CUT") != 0;
    int seen = 0;
    if (!on || !dlss_math::camera_cut(reproject, projection, &seen)) return false;
    // (the chain and FSR 3.1's own inputs ask in the same frame: one line for both)
    static std::atomic<uint64_t> told{0}, cuts{0};
    const uint64_t now = texture_frame_no();
    if (told.exchange(now, std::memory_order_relaxed) != now) {
        const uint64_t n = cuts.fetch_add(1, std::memory_order_relaxed) + 1;
        if (n <= 20 || n % 100 == 0)
            logf("vk: upscaler: a camera cut at frame %llu (%llu so far): %d of 75 points of the picture were in the frame "
                 "before's: every history starts again, with no motion", (unsigned long long)now, (unsigned long long)n, seen);
    }
    return true;
}

void temporal_reset_failure() {
    State& s = st();
    std::lock_guard lk(s.mu);
    for (auto& k : s.engines) {
        k.failed.store(false, std::memory_order_relaxed);
    }
    s.reason = nullptr;
    s.reason_repeats = 0;
    s.last_frame = 0;
    dlss_retry();   // (and a DLSS feature that was not made, which is held off there, not by `failed`)
}

void temporal_idle() {
    State& s = st();
    const bool closing = dlss_nr_closing();
    if (!s.holding.load(std::memory_order_relaxed) && !dlss_nr_pending() && !closing) return;
    std::lock_guard lk(s.mu);
    dlss_nr_idle();
    if (closing) {   // (the exit, dlss_nr_close: what DLSS 5 and DLSS FG let go freed once its frames are done, also with no upscale now)
        dlss_fg_let_go();
        free_dead(false);
        return;
    }
    if (!s.holding.load(std::memory_order_relaxed)) return;
    const uint64_t now = texture_frame_no();
    if (now - s.asked <= 120) return;   // (in use, or off for under 120 frames (2 s): kept, a row stepped through comes back at once)
    // (claysong, a stutter: kept too while DLSS or FSR 4 is still the Upscaler's choice. Each area change's loading screen has no
    // gameplay upscale for 2 s and more, and DLSS's feature let go then would be made again at the next area's first frame:
    // 44-78 ms of the replay thread at every area entry. Let go once the row leaves them)
    if (temporal_wanted()) return;
    if (s.drawing) {
        logf("vk: %s: not used for 120 frames (the last at frame %llu, now %llu): what it made and its images let go; "
             "the next upscale with it makes them again", s.drawing->name, (unsigned long long)s.asked, (unsigned long long)now);
        s.drawing->release();
        s.drawing = nullptr;
    }
    drop_all();
    s.last_frame = 0;   // (a new history when it comes back)
    free_dead(false);
    s.holding = !s.dead.empty();
}

// ---- (claysong, smoothness) DLSS's feature made before the game's first 3D frame (vk_temporal.h temporal_prewarm_on) ----
namespace {
std::atomic<int64_t> prewarm_draws{1 << 30};   // (the last frame's draws: none known yet, not light)
std::atomic<uint64_t> prewarm_present{0};      // (the game's last picture, width << 32 | height)
}  // namespace

bool temporal_prewarm_on() {   // (on unless RX_VK_DLSS_PREWARM is 0, off, false or no: the switches' one rule)
    static const bool on = env_on_or("RX_VK_DLSS_PREWARM", 1);
    return on;
}
void temporal_note_frame(int64_t draws) { prewarm_draws.store(draws, std::memory_order_relaxed); }
void temporal_note_present(uint32_t width, uint32_t height) {
    prewarm_present.store((uint64_t)width << 32 | height, std::memory_order_relaxed);
}

void temporal_prewarm(VkCommandBuffer cmd) {
    static bool probed = false;   // (the replay thread's alone)
    if (!probed) {
        probed = true;
        if (dev.offscreen && env_switch("RX_VK_PROBE_HEADLESS") != 0) {
            logf("vk: upscaler: no window: the upscalers asked in the background as the start-up screen does "
                 "(RX_VK_PROBE_HEADLESS=0: at the first upscale)");
            upscalers_probe_start();
        }
    }
    // (made again when the Upscaler row or the presented size changes before the game's first 3D frame: a player who picks
    // DLSS over DLAA at the title gets DLSS's feature, not a DLAA one made for nothing. The row held for 30 frames first, so
    // stepping through it makes none; four at the most)
    static bool done = false;
    static int warmed_mode = -1, seen_mode = -1, warmed_n = 0;
    static uint64_t warmed_pic = 0, seen_since = 0;
    if (done || !cmd || !temporal_prewarm_on()) return;
    State& s = st();
    // (a gameplay upscale asked for already: too late, it makes its own)
    if (s.asked_frame.load(std::memory_order_relaxed)) {
        done = true;
        return;
    }
    const int mode = temporal_mode();
    const uint64_t frame = texture_frame_no();
    if (mode != seen_mode) seen_mode = mode, seen_since = frame;
    // (a light frame: the title, the file select, a loading screen, as texture_ahead.h's kLightDraws)
    if (prewarm_draws.load(std::memory_order_relaxed) >= 200) return;
    if (!ur::is_dlss(mode) || frame - seen_since < 30) return;   // (another Upscaler now, or the row just changed)
    const uint64_t pic = prewarm_present.load(std::memory_order_relaxed);
    if (mode == warmed_mode && pic == warmed_pic) return;   // (made for this already)
    const int ngx = dlss_ngx_ready();
    if (ngx < 0) return;   // (NGX not started yet: the probe's thread starts it)
    const uint32_t ow = (uint32_t)(pic >> 32), oh = (uint32_t)pic;
    if (ngx == 0 || !ow || !oh) {
        if (ngx == 0) done = true;
        return;
    }
    std::lock_guard lk(s.mu);
    if (s.asked || (s.drawing && warmed_mode < 0)) return void(done = true);
    warmed_mode = mode, warmed_pic = pic;
    if (++warmed_n >= 4) done = true;
    const auto t0 = std::chrono::steady_clock::now();
    Engine& engine = engine_of(mode);
    if (!engine.e || engine.failed) return;
    if (!engine.started) engine.started = true, engine.ok = engine.e->start();
    if (!engine.ok) return;
    if (!make_pipelines()) return;
    (void)make_actor_pipeline();
    // (the size the scene will have: the output's for DLAA, and for DLSS the full size too, which its scaled mode's range
    // holds (vk_dlss.cpp prepare): the Render resolution's Auto starts each area at full size)
    const bool native = ur::full_scale(mode);
    const uint32_t rw = ow, rh = oh;
    struct Disturbed {
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    full_barrier(cmd);
    uint32_t iw = rw, ih = rh;
    const char* why = nullptr;
    const int ready = engine.e->prepare(cmd, rw, rh, ow, oh, native, &iw, &ih, &why);
    if (ready <= 0) {
        logf("vk: %s: not made ahead (%s)", name_of(mode), why ? why : "not now");
        return;
    }
    s.drawing = engine.e;   // (temporal_idle lets it go if the row leaves DLSS before the game draws)
    s.holding = true;
    s.last_frame = 0;       // (the first gameplay frame starts a new history)
    const VkImageUsageFlags copied = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    if (!make_image(cmd, s.color, VK_FORMAT_R16G16B16A16_SFLOAT, iw, ih, VK_IMAGE_USAGE_TRANSFER_DST_BIT) ||
        !make_image(cmd, s.depth, VK_FORMAT_R32_SFLOAT, iw, ih, copied) ||
        !make_image(cmd, s.motion, VK_FORMAT_R16G16_SFLOAT, iw, ih, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | copied) ||
        !make_image(cmd, s.output, VK_FORMAT_R16G16B16A16_SFLOAT, native ? rw : ow, native ? rh : oh,
                    VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
        logf("vk: %s: made ahead, its images were not", name_of(mode));
        return;
    }
    // (one evaluation, a new history, on cleared images: NGX's first-evaluation work and the driver's for its kernels done
    // here too. Its picture goes nowhere; the first gameplay frame's is a new history again)
    full_barrier(cmd);
    const VkClearColorValue zero{};
    const VkImageSubresourceRange range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    for (const Image* im : {&s.color, &s.depth, &s.motion, &s.output})
        vkCmdClearColorImage(cmd, im->image, VK_IMAGE_LAYOUT_GENERAL, &zero, 1, &range);
    full_barrier(cmd);
    // (not named f: tests/test_temporal_history.py takes the first `f.reset =` in this file as draw_engine's)
    TemporalFrame warm;
    warm.color = s.color.shown(), warm.depth = s.depth.shown(), warm.motion = s.motion.shown(), warm.output = s.output.shown();
    warm.render_w = rw, warm.render_h = rh;
    warm.reset = true;
    warm.jitter_phases = (uint32_t)dlss_jitter_phases(rw, rh, native ? rw : ow, native ? rh : oh);
    const bool evaluated = engine.e->evaluate(cmd, warm);
    full_barrier(cmd);
    logf("vk: %s: its feature made ahead of the game's first 3D frame for %ux%u (%.1f ms of the replay's, a light frame%s; "
         "RX_VK_DLSS_PREWARM)",
         name_of(mode), ow, oh, std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count(),
         evaluated ? ", one evaluation" : ", its evaluation failed");
}

// ---- (claysong) the depth draws of hidden meshes (vk_draw.cpp hidden_depth_draw has the why) ----
int temporal_hidden_mesh_mode() {
    static const int mode = [] {
        const bool rule = env_switch("RX_VK_DLSS_FADED") != 0;          // (unset: on)
        const bool detail = env_switch("RX_VK_DLSS_FADED_LOG") == 1;   // (unset: off)
        if (rule)
            logf("vk: upscaler: faded: while a temporal upscaler or frame generation draws, the depth draws of a skinned mesh "
                 "that had colour and has had none for %u frames are left out until its colour is back (RX_VK_DLSS_FADED=0 "
                 "draws them)", hidden_mesh::kHiddenAfter);
        else
            logf("vk: upscaler: faded: RX_VK_DLSS_FADED=0: hidden meshes' depth draws are drawn");
        return (rule ? 1 : 0) | (detail ? 2 : 0);
    }();
    return mode;
}

bool temporal_scene_depth_is(const Texture* depth) {
    State& s = st();
    std::lock_guard lk(s.mu);
    return depth && s.cam.valid && s.cam.depth == depth && s.cam.frame == texture_frame_no();
}

VkImageView temporal_reshade_depth(VkCommandBuffer cmd, uint32_t width, uint32_t height) {
    State& s = st();
    std::lock_guard lk(s.mu);
    const auto& scene = s.reshade_depth;
    static const char* previous = nullptr;
    const auto missing = [](const char* reason) -> VkImageView {
        if (reason != previous) {
            previous = reason;
            logf("vk: ReShade: waiting for gameplay depth (%s)", reason);
        }
        return {};
    };
    // As in temporal_upscale, a present between replay batches can advance the frame counter here.
    if (!scene.texture || texture_frame_no() - scene.frame > 1) return missing("no current camera");
    if (scene.generation != texture_destroy_generation()) return missing("texture generation changed");
    auto* depth = scene.texture;
    if (!depth->image || !(depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        !(depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT) || depth->samples != VK_SAMPLE_COUNT_1_BIT ||
        depth->width != scene.width || depth->height != scene.height) return missing("depth attachment not sampleable");
    if (!dlss_checks::scene_size_fits(scene.width, scene.height, width, height) ||
        std::abs(double(scene.width) / width - double(scene.height) / height) > 0.02)
        return missing("depth does not cover the output");
    const auto view = depth_view(depth);
    if (!view) return missing("cannot make a depth-only view");
    texture_transition_layout(cmd, depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
#ifdef __ANDROID__
    texture_note_depth_sampled(cmd, depth);
#endif
    depth->last_frame = texture_frame_no();
    depth->last_value = std::max(depth->last_value, vk_retirement_value());
    return view;
}

void temporal_note_skinned_draw(const SkinnedDraw& k) {
    if ((!temporal_wanted() && !temporal_fg_inputs()) || !k.depth || !k.bones || k.bones_size < 48 || !k.object ||
        k.object_size < 0x4c)
        return;
    State& s = st();
    const std::chrono::steady_clock::time_point t0 = std::chrono::steady_clock::now();
    // (the time this draw's actor motion costs, less the time it waited for the lock: another thread's work there is counted
    // by that thread, and the wait would count it twice. Added under the lock)
    int64_t waited = 0;
    const auto take = [&] {
        const std::chrono::steady_clock::time_point w = std::chrono::steady_clock::now();
        s.mu.lock();
        waited += (std::chrono::steady_clock::now() - w).count();
    };
    const auto spent = [&] { s.actor_ns += (std::chrono::steady_clock::now() - t0).count() - waited; };
    const uint64_t model = dlss_actor::key(k.vbuf, k.ibuf, k.count, k.base_vertex, k.program, 0);
    uint32_t nbones = 0;
    {
        take();
        std::lock_guard lk(s.mu, std::adopt_lock);
        // (only the bones its vertices use are taken: a palette holds up to 280, a model uses a few dozen)
        auto mb = s.model_bones.find(model);
        if (mb == s.model_bones.end()) {
            if (s.model_bones.size() > 4096) s.model_bones.clear();
            mb = s.model_bones.emplace(model, bones_used(k)).first;
        }
        nbones = (uint32_t)std::min<uint64_t>(mb->second, std::min<uint64_t>(k.bones_size / 48, 280));
        if (!nbones) return spent();
    }
    // (its pose as this draw sees it: the origin and bones at the stream's place (ub_read: the submission's memory with the
    // uniform updates before here over it). Copied from the game's memory at the upscale instead, a draw's pose could be another
    // frame's or another draw's (the place pair_by_place needs, too). RX_VK_DLSS_ACTOR_LIVE=1: as before, for an A/B.
    // Read without the lock, into this thread's own buffer (its room kept from draw to draw); the lock is taken only to add it
    // to the frame's poses. ub_read is this recording thread's view of the stream, as the draw's own reads of its uniforms.
    // A limit: this reads what the CPU wrote, the submission's memory and the stream's inline uniform updates, so it holds for
    // bone palettes and object blocks the game writes on the CPU. Nothing here checks that no palette is written on the GPU
    // (a buffer copy or a compute pass earlier in the stream): one that is would read stale and still count as read at the
    // draw, where the copy at the upscale, from the GPU's buffer, has it right. RX_VK_DLSS_ACTOR_LIVE=1 takes that copy for
    // every draw)
    static const bool live = env_switch("RX_VK_DLSS_ACTOR_LIVE") == 1;
    thread_local std::vector<uint8_t> pose;
    bool read = false;
    if (!live) {
        pose.resize(16 + (size_t)nbones * 48);
        read = ub_read(k.object + 0x40, pose.data(), 12) && ub_read(k.bones, pose.data() + 16, (uint64_t)nbones * 48);
    }
    take();
    std::lock_guard lk(s.mu, std::adopt_lock);
    if (s.skins.size() >= 512) s.skins.clear();   // (no upscale for a while: what was kept is stale)
    if (s.skins.empty()) s.pose_bytes.clear();    // (a frame's first: the poses read before are gone with their skins)
    State::Skin d;
    d.k = k;
    d.nbones = nbones;
    if (read) {
        d.pose = (uint32_t)s.pose_bytes.size();
        s.pose_bytes.insert(s.pose_bytes.end(), pose.begin(), pose.end());
    }
    int nth = 0;   // (the same model drawn twice in a frame: the n-th draw of it is the n-th the frame before)
    for (const auto& o : s.skins) nth += dlss_actor::same_model(o.key, model);
    d.key = dlss_actor::key(k.vbuf, k.ibuf, k.count, k.base_vertex, k.program, nth);
    s.skins.push_back(std::move(d));
    spent();
}

namespace {
/// The network's input (in_view: square-root encoded) into its output (out, ow x oh), squared back to linear colour and
/// stretched with a linear filter, at the same size a copy (shaders/dlss_out.comp). The Upscaler's Off (stretch), and the network
/// after DLAA ran before the bloom (temporal_upscale). With the chain's lock held; false: its shader was not made
bool stretch_record(VkCommandBuffer cmd, VkImageView in_view, const Texture* out, VkImageView out_view, uint32_t ow, uint32_t oh,
                    uint32_t iw = 0, uint32_t ih = 0) {
    State& s = st();
    const bool rgba = out->format == VK_FORMAT_R16G16B16A16_SFLOAT;
#ifdef __ANDROID__
    const bool use_sgsr = env_sgsr() == 1 && iw > 0 && ih > 0 && (ow > iw || oh > ih);
    if (use_sgsr) {
        const int sgsr_lite = live_flag(LF_P2_SGSR_LITE);
        const bool use_lite = (sgsr_lite == 1 || sgsr_lite == 2);
        const bool use_lds = !use_lite && !rgba && live_flag(LF_G2_SGSR_LDS) != 0 && ow >= iw * 2u && oh >= ih * 2u;
        const bool use_16x8 = use_lite || (!rgba && (use_lds || live_flag(LF_W154_SGSR_16X8) != 0));
        if (!make_pipelines() ||
            !(use_lite ? make_sgsr_lite(sgsr_lite, rgba)
                       : (use_lds ? make_sgsr_stretch_lds() : make_sgsr_stretch(rgba, use_16x8)))) return false;
        struct Disturbed {
            ~Disturbed() { descriptors_disturbed(); }
        } disturbed;
        if (g_work_tls.pending_write_stages != 0 || g_work_tls.other_work_since_barrier || g_work_tls.pending_cs_nvn_barrier_eff != 0) {
            VkMemoryBarrier2 mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
            mb.srcStageMask = g_work_tls.pending_write_stages
                                  ? g_work_tls.pending_write_stages
                                  : (VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT |
                                     VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                                     VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT);
            mb.srcAccessMask = 0;
            if (mb.srcStageMask & VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT)
                mb.srcAccessMask |= VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
            if (mb.srcStageMask & VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT)
                mb.srcAccessMask |= VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT;
            if (mb.srcStageMask & (VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT))
                mb.srcAccessMask |= VK_ACCESS_2_SHADER_WRITE_BIT;
            if (mb.srcStageMask & VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT)
                mb.srcAccessMask |= VK_ACCESS_2_TRANSFER_WRITE_BIT;
            mb.dstStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
            mb.dstAccessMask = VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT;
            if (g_work_tls.pending_cs_nvn_barrier_eff != 0) {
                apply_pending_cs_nvn_barrier_masks(g_work_tls.pending_cs_nvn_barrier_eff, mb.dstStageMask, mb.dstAccessMask);
            }
            VkDependencyInfo dep{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
            dep.memoryBarrierCount = 1;
            dep.pMemoryBarriers = &mb;
            vkCmdPipelineBarrier2(cmd, &dep);
            note_narrow_barrier(cmd, true);
            clear_pending_write_stages();
        }
        struct SgsrPc {
            float vp[4];
            int32_t size[2];
        } pc{{1.0f / (float)iw, 1.0f / (float)ih, (float)iw, (float)ih}, {(int32_t)ow, (int32_t)oh}};
        const VkDescriptorImageInfo info[2] = {{s.linear, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, out_view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
        w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        w[0].pImageInfo = &info[0];
        w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        w[1].pImageInfo = &info[1];
        VkPipeline pipe = use_lite ? s.sgsr_lite[sgsr_lite - 1][rgba ? 1 : 0]
                                   : (rgba ? s.sgsr_rgba : (use_lds ? s.sgsr_r11_16x8_lds : (use_16x8 ? s.sgsr_r11_16x8 : s.sgsr_r11)));
        VkPipelineLayout layout = use_lite ? s.sgsr_lite_layout[sgsr_lite - 1][rgba ? 1 : 0]
                                           : (rgba ? s.sgsr_rgba_layout : (use_lds ? s.sgsr_r11_16x8_lds_layout : (use_16x8 ? s.sgsr_r11_16x8_layout : s.sgsr_r11_layout)));
        if (const int edge = live_flag(LF_P2_SGSR_EDGE); !use_lite && edge > 0 && edge != 8) {   // (RX_VK_P2_SGSR_EDGE: sgsr_edge_pipe)
            const SgsrEdgePipe& e = sgsr_edge_pipe(rgba ? 1 : use_lds ? 3 : use_16x8 ? 2 : 0, edge);
            if (e.pipe) pipe = e.pipe, layout = e.layout;
        }
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 2, w);
        vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        vkCmdDispatch(cmd, use_16x8 ? ((ow + 15) / 16) : ((ow + 7) / 8), (oh + 7) / 8, 1);
        st_w84c_sgsr_fast.fetch_add(1, std::memory_order_relaxed);
        {
            VkMemoryBarrier2 mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
            mb.srcStageMask = VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT;
            mb.srcAccessMask = VK_ACCESS_2_SHADER_WRITE_BIT;
            mb.dstStageMask = VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT |
                              VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT | VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
            mb.dstAccessMask = VK_ACCESS_2_SHADER_SAMPLED_READ_BIT | VK_ACCESS_2_SHADER_STORAGE_READ_BIT |
                               VK_ACCESS_2_SHADER_STORAGE_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT |
                               VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT;
            VkDependencyInfo dep{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
            dep.memoryBarrierCount = 1;
            dep.pMemoryBarriers = &mb;
            vkCmdPipelineBarrier2(cmd, &dep);
            note_narrow_barrier(cmd, true);
        }
        return true;
    }
#else
    (void)iw;
    (void)ih;
#endif
    if (!make_pipelines() || (rgba && !make_rgba_stretch())) return false;
    struct Disturbed {   // (the program's descriptor pushes are gone from the bind point and are pushed again)
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    full_barrier(cmd);   // (the scene's colour, written before)
    const int32_t pc[2] = {(int32_t)ow, (int32_t)oh};
    const VkDescriptorImageInfo info[2] = {{s.linear, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                           {VK_NULL_HANDLE, out_view, VK_IMAGE_LAYOUT_GENERAL}};
    VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
    w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    w[0].pImageInfo = &info[0];
    w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    w[1].pImageInfo = &info[1];
    const VkPipeline pipe = rgba ? s.stretch_rgba : s.out;
    const VkPipelineLayout layout = rgba ? s.stretch_rgba_layout : s.out_layout;
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 2, w);
    vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, pc);
    vkCmdDispatch(cmd, (ow + 7) / 8, (oh + 7) / 8, 1);
    full_barrier(cmd);
    return true;
}

/// (the FPS counter's footer, upscale_route.h) An engine or Off's stretch recorded the picture: rw x rh of the 3D into ow x oh
static void route_drawn(upscale_route::Route route, int engine, uint32_t rw, uint32_t rh, uint32_t ow, uint32_t oh) {
    if (!upscale_route::wanted()) return;
    upscale_route::Sample r;
    r.route = route, r.engine = engine, r.in_w = rw, r.in_h = rh, r.out_w = ow, r.out_h = oh;
    upscale_route::publish(r);
}

/// The Upscaler's Off: the gameplay upscale's input stretched into its output, in place of the network (temporal_upscale's
/// dispatches, found the same way). known: one of the gameplay networks by its key; else a network of that shape, taken only
/// when its input is this frame's scene (the camera temporal_note_scene_draw took) and its output the picture. true: written
bool stretch(VkCommandBuffer cmd, uint64_t key, bool known, Texture* in, VkImageView in_view, Texture* out, VkImageView out_view,
             uint32_t out_level) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!in || !in_view || !out || !out_view || !temporal_colour_pair(in->format, out->format)) return false;
    const bool rgba = out->format == VK_FORMAT_R16G16B16A16_SFLOAT;
    const uint32_t ow = std::max(1u, out->width >> out_level), oh = std::max(1u, out->height >> out_level);
    if (ow < in->width || oh < in->height) return false;   // (never a network that makes its picture smaller)
    if (!known) {
        // (the gameplay networks' formats, a picture larger than the input, and the input this frame's scene: as above)
        if (ow <= in->width) return false;
        note_output(out, out_level);
        const Camera& c = s.cam;
        if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height) return false;
    } else {
        note_output(out, out_level);
    }
    s.cam.valid = false;   // (each frame's own camera)
    s.cam_fast_frame.store(UINT64_MAX, std::memory_order_relaxed);
    if (!stretch_record(cmd, in_view, out, out_view, ow, oh, in->width, in->height)) {
        static bool told = false;
        if (!told) told = true, logf("vk: upscaler: Off: its shader was not made: the game's upscale runs");
        return false;
    }
    // (the log: once, and again at another size, as the dynamic resolution or the Render resolution row moves it)
    static uint64_t told = 0;
    static VkFormat told_format = VK_FORMAT_UNDEFINED;
    const uint64_t sizes = (uint64_t)in->width << 48 | (uint64_t)in->height << 32 | (uint64_t)ow << 16 | oh;
#ifdef __ANDROID__
    const bool used_sgsr = env_sgsr() == 1 && (ow > in->width || oh > in->height);
#endif
    if (told != sizes || told_format != out->format) {
        told = sizes, told_format = out->format;
#ifdef __ANDROID__
        logf("vk: upscaler: %s: network %016llx left out (%ux%u -> %ux%u), %s output",
             used_sgsr ? "SGSR1" : "Off", (unsigned long long)key, in->width, in->height, ow, oh, rgba ? "RGBA16F" : "packed");
#else
        logf("vk: upscaler: Off: network %016llx left out, its input stretched linearly (%ux%u -> %ux%u), %s output",
             (unsigned long long)key, in->width, in->height, ow, oh, rgba ? "RGBA16F" : "packed");
#endif
    }
#ifdef __ANDROID__
    route_drawn(used_sgsr ? upscale_route::Route::Sgsr1 : upscale_route::Route::Stretch, ur::OFF, in->width, in->height, ow, oh);
#else
    route_drawn(upscale_route::Route::Stretch, ur::OFF, in->width, in->height, ow, oh);
#endif
    return true;
}

/// (claysong) Frame generation's inputs with no engine drawing (temporal_fg_inputs: the game's own upscaler, or the Upscaler's
/// Off, with AMD FSR 3.1's frame interpolation asked for): the chain's motion, the camera's and the skinned draws' own
/// (actor_motion), made as an engine's would be and handed to FSR's (vk_fsr3_inputs.h take_motion), whose own is the
/// camera's alone. Nothing is upscaled: the network runs (or Off's stretch, after this), and no jitter is asked of the host
/// (s.jitter is not published), so the scene is drawn as the game draws it. The same dispatches as temporal_upscale, found
/// the same way: known, one of the gameplay networks; else one of that shape whose input is this frame's scene
void fg_inputs(VkCommandBuffer cmd, bool known, Texture* in, VkImageView in_view, Texture* out, uint32_t out_level) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!in || !in_view || !out || !temporal_colour_pair(in->format, out->format)) return;
    if (!known && (out->width >> out_level) <= in->width) return;
    note_output(out, out_level);   // (the scene sizes the camera and the skinned draws are taken at follow from it)
    const Camera cam = s.cam;
    if (!temporal_off()) {
        s.cam.valid = false;   // (each frame's own camera; with Off, the stretch after this takes it)
        s.cam_fast_frame.store(UINT64_MAX, std::memory_order_relaxed);
    }
    struct SkinsDone {   // (the skinned draws, each frame's own: actor_motion takes them, or they go here)
        State& s;
        ~SkinsDone() { s.skins.clear(); }
    } skins_done{s};
    const uint64_t now = texture_frame_no();
    if (!cam.valid || now - cam.frame > 1 || in->width != cam.width || in->height != cam.height) return;
    if (cam.depth_gen != texture_destroy_generation() || !temporal_scene_format(cam.scene_format)) return;
    const uint32_t rw = in->width, rh = in->height;
    if (cam.depth->width != rw || cam.depth->height != rh || !(cam.depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        cam.depth->samples != VK_SAMPLE_COUNT_1_BIT || !(cam.depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT))
        return;
    if (!make_pipelines()) return;
    const VkImageView dview = depth_view(cam.depth);
    if (!dview) return;
    free_dead(false);
    s.asked = now, s.holding = true;   // (temporal_idle lets them go 120 frames after the last)
    struct Disturbed {   // (from here commands are recorded: the program's descriptor pushes are pushed again after)
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    const bool packed_fg = opts.hdr == 0 && packed_color_supported() && make_packed_prep();
    const VkImageUsageFlags copied = VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (!make_image(cmd, s.color, packed_fg ? VK_FORMAT_B10G11R11_UFLOAT_PACK32 : VK_FORMAT_R16G16B16A16_SFLOAT, rw, rh) ||
        !make_image(cmd, s.depth, VK_FORMAT_R32_SFLOAT, rw, rh, copied) ||
        !make_image(cmd, s.motion, VK_FORMAT_R16G16_SFLOAT, rw, rh, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | copied))
        return;
    // (the motion as temporal_upscale makes it: from this frame's jittered clip space to the frame before's without its
    // jitter, the depth plain. The camera has no jitter here, none being asked of the host, but one is taken off if it has)
    float previous[16];
    std::memcpy(previous, s.fg_last_vp, sizeof previous);
    dlss_math::unjitter(previous, s.fg_last_jitter);
    struct {
        float reproject[16];
        float jitter[2];
        int32_t size[2];
        int32_t flags;
    } pc{};
    const bool history = s.fg_last_frame && now - s.fg_last_frame <= 2;
    // (and not across a camera cut: FSR's own inputs then start again too, the same test)
    const bool motion = history && dlss_math::reprojection(cam.current, previous, pc.reproject) &&
                        !temporal_camera_cut(pc.reproject, cam.projection);
    pc.jitter[0] = cam.jitter[0], pc.jitter[1] = cam.jitter[1];
    pc.size[0] = (int32_t)rw, pc.size[1] = (int32_t)rh;
    pc.flags = motion ? 1 : 0;
    const uint64_t fg_last = s.fg_last_frame;   // (the poses actor_motion pairs with were kept at that frame)
    s.fg_last_frame = now;
    std::memcpy(s.fg_last_vp, cam.current, sizeof s.fg_last_vp);
    s.fg_last_jitter[0] = cam.jitter[0], s.fg_last_jitter[1] = cam.jitter[1];
    // (without a frame before to move from the motion is zero and not handed over, FSR's own inputs this frame; the skinned
    // draws are drawn all the same, as their poses are the next frame's frame before)
    full_barrier(cmd);   // (the scene's colour and depth, written before)
    texture_transition_layout(cmd, cam.depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
#ifdef __ANDROID__
    texture_note_depth_sampled(cmd, cam.depth);
#endif
    {
        const VkDescriptorImageInfo info[5] = {{s.point, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                               {s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL},
                                               {VK_NULL_HANDLE, s.color.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.depth.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.motion.view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].pImageInfo = &info[i];
            w[i].descriptorType = i < 2 ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        }
        const VkPipeline fg_prep = packed_fg ? s.prep_packed : s.prep;
        const VkPipelineLayout fg_prep_layout = packed_fg ? s.prep_packed_layout : s.prep_layout;
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, fg_prep);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, fg_prep_layout, 0, 5, w);
        vkCmdPushConstants(cmd, fg_prep_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        vkCmdDispatch(cmd, (rw + 7) / 8, (rh + 7) / 8, 1);
    }
    full_barrier(cmd);
    const int actors = actor_motion(cmd, cam, previous, rw, rh, dview, motion, fg_last);
    if (actors) full_barrier(cmd);
    const bool taken = motion && fsr3_inputs::take_motion(cmd, s.motion.image, rw, rh);
    if (!s.fg_told && taken) {
        s.fg_told = true;
        logf("vk: frame generation: the chain's motion (the skinned draws' own in it: %d this frame) for AMD FSR 3.1, "
             "%ux%u, with no engine drawing", actors, rw, rh);
    }
}
/// (claysong) DLAA before the bloom did not run this frame, so it runs at the network, after the bloom and the tone map: why,
/// when it changes and every 600th time
bool pre_fail(const char* why) {
    State& s = st();
    static uint64_t repeats = 0;
    if (why != s.pre_reason || ++repeats % 600 == 0)
        logf("vk: NVIDIA DLAA: not before the bloom this frame (%s): it runs at the game's upscale", why);
    if (why != s.pre_reason) s.pre_reason = why, repeats = 0;
    return false;
}

/// (claysong) At the frame's end (its gameplay upscale): the place of the next frame's DLAA before the bloom (pre_bloom.h learn),
/// logged when it changes (the first 20 times, then every 600th)
void pre_learn(State& s) {
    const pre_bloom::Trigger t = pre_bloom::learn(s.pre);
    static uint64_t changes = 0;
    if (!(t == s.pre_trigger) && (changes++ < 20 || changes % 600 == 0)) {
        if (s.pre.late)
            logf("vk: NVIDIA DLAA: the scene was drawn into after it ran before the bloom (frame %llu): the next frame runs it "
                 "at the game's upscale", (unsigned long long)texture_frame_no());
        else if (t.valid)
            logf("vk: NVIDIA DLAA: the first pass to read the scene after its last draw is program %016llx, the scene's "
                 "reader %u of %u (in play, the bloom's first): DLAA runs before it",
                 (unsigned long long)t.key, t.place + 1, s.pre.samplers);
        else
            logf("vk: NVIDIA DLAA: no pass read the scene after its last draw this frame (%u readers): DLAA runs at the game's "
                 "upscale", s.pre.samplers);
    }
    s.pre_trigger = t;
}

/// Whether to log the engine's first picture: another engine, or (claysong) the other place, before the bloom or at the network
/// (the first 20 changes, then every 600th: a scene that moves it back and forth says so without filling the log)
bool route_told(State& s, const TemporalEngine* e, bool pre) {
    static uint64_t changes = 0;
    const bool changed = s.told_first != e || s.pre_last_told != pre;
    s.told_first = e, s.pre_last_told = pre;
    return changed && (changes++ < 20 || changes % 600 == 0);
}

/// (claysong) A change of place, before the bloom or at the network, in the log: whether that frame's motion was kept from the
/// engine's frame at the other place (moved, draw_engine), the actors drawn over it, and whether AMD FSR 3.1's frame
/// interpolation took it (vk_fsr3_inputs.h take_motion: its inputs are made at the game's upscale, so DLAA run before the
/// bloom comes ahead of them, and FSR keeps its own, the camera's). The first 20 changes, then every 600th, as route_told
void place_told(const char* name, bool pre, uint64_t now, bool made, uint64_t moved, bool motion, int actors,
                bool fsr_wanted, bool fsr_took) {
    static uint64_t changes = 0;
    if (!(changes++ < 20 || changes % 600 == 0)) return;
    char kept[128];
    if (made) snprintf(kept, sizeof kept, "a new feature: no motion");
    else if (motion) snprintf(kept, sizeof kept, "the motion kept from frame %llu, %d actors drawn over it",
                              (unsigned long long)moved, actors);
    else if (!moved || now - moved > 2) snprintf(kept, sizeof kept, "no motion: no frame before within 2");
    else snprintf(kept, sizeof kept, "no motion: no reprojection to the frame before");
    logf("vk: %s changed place, %s the game's bloom (frame %llu): a new history, %s; FSR 3.1's frame interpolation %s",
         name, pre ? "before" : "after", (unsigned long long)now, kept,
         !fsr_wanted ? "not on" : fsr_took ? "took it" : motion ? "did not take it" : "keeps its own");
}

/// The engine's evaluation of this frame, with the chain's lock held: at the gameplay upscale (pre false: in, the network's input
/// as it samples it, square-root encoded; out, its output), or before the game's bloom (pre true, temporal_pre_bloom: in and
/// out the scene's colour, linear light, the picture written back into it). key: the program it runs at, for the log. false:
/// not this frame, the reason logged (fail: the network runs; pre_fail: it runs at the network instead)
bool draw_engine(VkCommandBuffer cmd, State& s, int mode, const Camera& cam, uint64_t key, bool pre, const Texture* in,
                 VkImageView in_view, const Texture* out, VkImageView out_view, uint32_t out_level) {
    const auto no = [pre](const char* why) { return pre ? pre_fail(why) : fail(why); };
    Engine& engine = engine_of(mode);
    if (!engine.e || engine.failed) return no("it failed earlier");
    s.asked = texture_frame_no(), s.holding = true;   // (not after a failure: what it holds is let go, temporal_idle)
    if (!in || !in_view || !out || !out_view) return no("no input or output view");
    if (!cam.valid || texture_frame_no() - cam.frame > 1) return no("no scene camera this frame");
    if (!temporal_scene_format(cam.scene_format) || !temporal_scene_format(in->format))
        return no("unexpected scene colour format");
    // (before the bloom the scene is linear light whatever its format: the RGBA16F scene's route is the network's)
    const bool rgba_scene = !pre && scene_rgba16f() && ur::takes_rgba16f_scene(mode) &&
                        temporal_scene_format(VK_FORMAT_R16G16B16A16_SFLOAT);
    if (cam.depth_gen != texture_destroy_generation()) return no("the scene depth may be gone");
    const uint32_t rw = in->width, rh = in->height;
    const uint32_t ow = std::max(1u, out->width >> out_level), oh = std::max(1u, out->height >> out_level);
    if (rw != cam.width || rh != cam.height) return no("the input is not the scene's size");
    if (cam.depth->width != rw || cam.depth->height != rh || !(cam.depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        cam.depth->samples != VK_SAMPLE_COUNT_1_BIT || !(cam.depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT))
        return no("unexpected scene depth");
    if (!temporal_colour_pair(in->format, out->format) || !dlss_checks::scene_size_fits(rw, rh, ow, oh))
        return no("unexpected output");
    if (!engine.started) engine.started = true, engine.ok = engine.e->start();
    if (!engine.ok) {
        engine.failed = true;
        return no("not available");
    }
    if (!make_pipelines()) {
        engine.failed = true;
        return no("its shaders were not made");
    }
    const VkImageView dview = depth_view(cam.depth);
    if (!dview) return no("no view of the scene depth");
    // Give queued small scenes three frames to reach the requested native size.
    // Some games keep a smaller scene even at full scale: then use native AA at that size.
    // Creating DLAA for that queued scene would replace the feature twice in successive frames.
    // (claysong) The same for FSR 4's and XeSS's native AA entered from their scaled mode: the queued frames are drawn by the
    // scaled engine. Made at a queued size, FSR 4's native context can fail at the VRAM limit, and the engine then stays off
    // until the player changes the upscaler
    const bool entering_native =
        ur::full_scale(mode) && s.drawing == engine.e && s.drawn_mode == ur::engine(mode) && ur::engine(mode) != mode;
    const bool queued_native = entering_native && (rw != ow || rh != oh);
    const uint64_t frame = texture_frame_no();
    if (queued_native && !s.dlaa_waiting) s.dlaa_waiting = true, s.dlaa_wait_frame = frame;
    const bool wait_expired = queued_native && (frame < s.dlaa_wait_frame || frame - s.dlaa_wait_frame >= 3);
    if (wait_expired)
        logf("vk: %s native scene still %ux%u after three frames; using it for output %ux%u",
             mode == ur::DLAA ? "DLAA" : mode == ur::FSR4_AA ? "AMD FSR 4 Native AA" : "Intel XeSS Native AA", rw, rh, ow, oh);
    const bool waiting_for_native = queued_native && !wait_expired;
    if (!waiting_for_native) s.dlaa_waiting = false;
    const int draw_mode = waiting_for_native ? ur::engine(mode) : mode;
    if (s.drawing != engine.e) {   // (another engine than the one before: that one's state let go, and a new history)
        if (s.drawing) {
            logf("vk: upscaler: %s in place of %s (frame %llu)", engine.e->name, s.drawing->name,
                 (unsigned long long)texture_frame_no());
            s.drawing->release();
        }
        s.drawing = engine.e;
        s.last_frame = 0;
    }
    // (DLAA, FSR's native AA: the engine at the render size, anti-aliasing alone; its picture then scaled to the output's by
    // dlss_out.comp. With them the 3D is drawn at full scale, temporal_full_scale)
    const bool native = ur::full_scale(draw_mode);
    const uint32_t dw = native ? rw : ow, dh = native ? rh : oh;
    // (from here commands are recorded, the engine's own too: whichever way this returns, the program's descriptor pushes are
    // gone from the bind point and are pushed again)
    struct Disturbed {
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    uint32_t iw = rw, ih = rh;
    const char* why = nullptr;
    const int ready = engine.e->prepare(cmd, rw, rh, dw, dh, native, &iw, &ih, &why);
    if (ready < 0) {
        engine.failed = true;
        return no(why ? why : "it could not be made");
    }
    if (ready == 0) return no(why ? why : "not this frame");
    if (rgba_scene && (!engine.e->hdr || !engine.e->hdr()))
        return fail(ur::is_fsr4(mode)   ? "the RGBA16F scene waits for the native HDR FSR 4 context"
                    : ur::is_xess(mode) ? "the RGBA16F scene waits for the native HDR XeSS context"
                    : mode == ur::FSR3  ? "the RGBA16F scene waits for the native HDR FSR 3.1 path"
                                        : "the RGBA16F scene waits for the native HDR DLSS feature");
    // (claysong) the scene before its tone map goes past 1 at every highlight: only a feature made for HDR colour takes it
    // (vk_dlss.cpp prepare, temporal_hdr_input)
    if (pre && (!engine.e->hdr || !engine.e->hdr())) return no("its feature is not made for HDR colour");
    // (the pair of formats: the RGBA16F scene's network RGBA16F, or the scene's own RGBA16F before the bloom,
    // written back by the typed output pass)
    const bool rgba = pre ? in->format == VK_FORMAT_R16G16B16A16_SFLOAT
                          : rgba_scene && in->format == VK_FORMAT_R16G16B16A16_SFLOAT &&
                                out->format == VK_FORMAT_R16G16B16A16_SFLOAT;
    const uint64_t drawn = s.last_frame;   // (claysong: the engine's frame before, ahead of this frame's changes: moved)
    if (s.rgba_last != rgba_scene || s.history_input != in->format) {
        if (rgba_scene || s.rgba_last || s.history_input == VK_FORMAT_R16G16B16A16_SFLOAT)
            logf("vk: RGBA16F scene %s: %s route; scene format %u, network input %u, output %u",
                 ur::is_fsr4(mode) ? "FSR 4" : ur::is_xess(mode) ? "XeSS" : mode == ur::FSR3 ? "FSR 3.1" : "DLSS",
                 rgba ? "RGBA16F linear" : "packed", (unsigned)cam.scene_format, (unsigned)in->format, (unsigned)out->format);
        s.rgba_last = rgba_scene;
        s.history_input = in->format;
        s.last_frame = 0;
    }
    // (claysong) before the bloom or at the network: the scene's linear light or the tone-mapped picture, a history of each
    // of its own. A frame that moves it from one to the other starts a new one: the engine's, not the motion's. The
    // camera and the actors' poses are the same either side of the bloom: moved keeps the engine's frame before for the
    // motion: that frame's motion vectors are the camera's and the actors', not zeros. NGX's frame generation still
    // starts a new one with the engine's (vk_dlss.cpp dlss_fg_inputs: f.reset); DLSS Frame Generation through Streamline
    // keeps its own (vk_dlssg.cpp dlssg_inputs: told to reset, it makes no frame, and the game's frame presented alone
    // upsets the driver's pacing of the frames after it)
    uint64_t moved = 0;
    const bool placed = s.pre_last != pre;   // (for the log: place_told)
    if (s.pre_last != pre) s.pre_last = pre, s.last_frame = 0, moved = drawn;
    if (ready == 2) s.engines_made++, s.last_frame = 0, moved = 0;   // (made just now: a new history)
    // (an engine made for HDR colour, as prepare made it this frame: the game's native HDR goes past 1, and the LDR pass's
    // clamp cut every highlight at the paper white, a flat picture. It is given linear light and gives it back: the HDR pair)
    const bool hdr = engine.e->hdr && engine.e->hdr();
    const bool packed_storage = packed_color_supported();
    VkFormat color_fmt = temporal_target_format(mode, hdr, pre, rgba, opts.hdr, packed_storage);
    const bool packed_color = color_fmt == VK_FORMAT_B10G11R11_UFLOAT_PACK32 && make_packed_prep();
    if (!packed_color) color_fmt = VK_FORMAT_R16G16B16A16_SFLOAT;
    // (NVIDIA DLSS Frame Generation through NGX copies the depth and the motion each frame, vk_dlss.cpp dlss_fg_inputs: a
    // transfer's source too, always, so the Frame generation by row can turn it on at any time)
    const VkImageUsageFlags copied = VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (!make_image(cmd, s.color, color_fmt, iw, ih) ||
        !make_image(cmd, s.depth, VK_FORMAT_R32_SFLOAT, iw, ih, copied) ||
        !make_image(cmd, s.motion, VK_FORMAT_R16G16_SFLOAT, iw, ih, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | copied) ||
        !make_image(cmd, s.output, color_fmt, dw, dh, VK_IMAGE_USAGE_TRANSFER_DST_BIT))   // (FSR 3.1 copies in)
        return no("its images were not made");

    // (claysong) the projection without this frame's jitter, for an engine that makes its depth constants from it (FSR 3.1), and
    // its depth reversed for FSR's passes where the near plane is at 0 (fsr3_math.h): bit 3 of the prep's flags
    float projection[16];
    std::memcpy(projection, cam.projection, sizeof projection);
    dlss_math::unjitter(projection, cam.jitter);
    bool fsr_flip = false;
    if (engine.e->fsr_depth) {
        fsr3_math::Camera fc;
        if (!fsr3_math::camera_from_projection(projection, fc)) return no("the scene's projection is not one FSR takes");
        fsr_flip = fc.flip_depth;
    }
    const uint64_t now = texture_frame_no();
    const uint64_t last = s.last_frame;
    bool reset = !last || now - last > 2;
    struct {
        float reproject[16];
        float jitter[2];
        int32_t size[2];
        int32_t flags;
    } pc{};
    static const bool show_motion = getenv("RX_VK_DLSS_DEBUG") && !strcmp(getenv("RX_VK_DLSS_DEBUG"), "motion");
    // (the motion without the jitter: from this frame's jittered clip space to the frame before's without its jitter.
    // A jitter moves clip x by jitter * w: taken off the previous matrix's first two rows)
    // (the frame before's camera as the engine last drew it: the buffer's own slot for it, 0x180, holds zeros in this version)
    float previous[16];
    std::memcpy(previous, s.last_vp, sizeof previous);
    dlss_math::unjitter(previous, s.last_jitter);
    // (the frame the camera before was drawn at: the engine's last, or across a change of place its frame before, moved)
    const uint64_t seen = last ? last : moved;
    // (across a camera cut, temporal_camera_cut, the frame before's picture is another shot: no motion either, so DLSS Frame
    // Generation through Streamline, which learns a reset from the motion alone, starts again with the engines and NGX's)
    const bool motion = seen && now - seen <= 2 && dlss_math::reprojection(cam.current, previous, pc.reproject) &&
                        !temporal_camera_cut(pc.reproject, projection);
    if (!motion) reset = true;   // (without a valid reprojection, prior history has no mapping to this camera)
    pc.jitter[0] = cam.jitter[0], pc.jitter[1] = cam.jitter[1];
    pc.size[0] = (int32_t)rw, pc.size[1] = (int32_t)rh;
    pc.flags = (motion ? 1 : 0) | (show_motion ? 2 : 0) | (fsr_flip ? 8 : 0);
    // The network receives perceptual colour after the scene pass: decode it even when its storage is RGBA16F.
    if (rgba && !make_rgba_output()) return no("the RGBA16F output shader was not made");
    // (claysong) the scene before its tone map is linear light already: taken as it is (prep_lin), and given back as it is
    const VkPipeline prep_pipe = pre ? s.prep_lin : hdr ? s.prep_hdr : s.prep;
    const VkPipeline out_pipe = rgba ? s.out_rgba : hdr ? s.out_hdr : s.out;
    const VkPipelineLayout prep_layout = pre ? s.prep_lin_layout : hdr ? s.prep_hdr_layout : s.prep_layout;
    const VkPipelineLayout out_layout = rgba ? s.out_rgba_layout : hdr ? s.out_hdr_layout : s.out_layout;

    const auto prep = [&] {
        const VkDescriptorImageInfo info[5] = {{s.point, in_view, VK_IMAGE_LAYOUT_GENERAL},
                                               {s.point, dview, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL},
                                               {VK_NULL_HANDLE, s.color.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.depth.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, s.motion.view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[5]{};
        for (uint32_t i = 0; i < 5; i++) {
            w[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
            w[i].dstBinding = i, w[i].descriptorCount = 1, w[i].pImageInfo = &info[i];
            w[i].descriptorType = i < 2 ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        }
        if (packed_color) {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.prep_packed);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.prep_packed_layout, 0, 5, w);
            vkCmdPushConstants(cmd, s.prep_packed_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        } else {
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, prep_pipe);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, prep_layout, 0, 5, w);
            vkCmdPushConstants(cmd, prep_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, &pc);
        }
        vkCmdDispatch(cmd, (rw + 7) / 8, (rh + 7) / 8, 1);
    };
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_ACCESS_2_MEMORY_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT |
                      VK_PIPELINE_STAGE_2_VERTEX_SHADER_BIT | VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT |
                      VK_ACCESS_2_TRANSFER_READ_BIT);   // (the scene's colour, depth, and actor buffers, written before)
    texture_transition_layout(cmd, cam.depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
#ifdef __ANDROID__
    texture_note_depth_sampled(cmd, cam.depth);
#endif
    prep();
    stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                  VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT |
                      VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                  VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT |
                      VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT |
                      VK_ACCESS_2_TRANSFER_READ_BIT);
    // (what moves by itself: the skinned draws drawn again over the camera's motion, with their own)
    const int actors = actor_motion(cmd, cam, previous, rw, rh, dview, motion, seen);
    if (actors)
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT, VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
                      VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                      VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT);
    if (show_motion && actors) {   // (RX_VK_DLSS_DEBUG=motion: the motion as it is now, the actors' in it)
        pc.flags = 4;
        prep();
        stage_barrier(cmd, VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT, VK_ACCESS_2_SHADER_WRITE_BIT,
                      VK_PIPELINE_STAGE_2_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_2_TRANSFER_BIT,
                      VK_ACCESS_2_SHADER_READ_BIT | VK_ACCESS_2_SHADER_WRITE_BIT | VK_ACCESS_2_TRANSFER_READ_BIT);
    }
    TemporalFrame f;
    f.color = s.color.shown(), f.depth = s.depth.shown(), f.motion = s.motion.shown();
    f.output = s.output.shown();
    f.render_w = rw, f.render_h = rh;
    // (the jitter in render pixels, x right and y down)
    dlss_math::jitter_to_pixels(cam.jitter, rw, rh, f.jitter);
    f.reset = reset;
    if (cam.near_z > 0.0f) f.near_z = cam.near_z, f.far_z = cam.far_z, f.fov_y = cam.fov_y;
    std::memcpy(f.projection, projection, sizeof f.projection);
    f.jitter_phases = (uint32_t)dlss_jitter_phases(rw, rh, dw, dh);
    f.depth_reversed = fsr_flip;   // (the prep wrote 1 - d: bit 3 of its flags)
    if (!s.told_camera && cam.near_z > 0.0f) {
        s.told_camera = true;
        logf("vk: upscaler: the scene's camera: near %.3f, far %.1f, vertical field of view %.1f degrees", cam.near_z,
             cam.far_z, cam.fov_y * 57.29578f);
    }
    if (!engine.e->evaluate(cmd, f)) {
        if (engine.e->retry || (engine.e->retry_evaluation && engine.e->retry_evaluation())) {
            s.last_frame = 0;
            return no("its evaluation failed this frame");
        }
        logf("vk: %s: its evaluation failed: the game's upscale from now on", engine.e->name);
        engine.failed = true;
        return false;   // (the network writes its output over whatever the evaluation did)
    }
    // (claysong) DLSS 5 over the upscaler's picture, before the HUD (vk_dlss.cpp dlss_nr_chain, its own barriers): its picture
    // shown instead
    f.nr_scale = dlss_nr_scale();
    TemporalImage final_picture = f.output, nr_picture;
    if (dlss_nr_chain(cmd, f, hdr, nr_picture)) final_picture = nr_picture;
    {
        const int32_t opc[2] = {(int32_t)ow, (int32_t)oh};
        const VkDescriptorImageInfo info[2] = {{native ? s.linear : s.point, final_picture.view, VK_IMAGE_LAYOUT_GENERAL},
                                               {VK_NULL_HANDLE, out_view, VK_IMAGE_LAYOUT_GENERAL}};
        VkWriteDescriptorSet w[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
        w[0].dstBinding = 0, w[0].descriptorCount = 1, w[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        w[0].pImageInfo = &info[0];
        w[1].dstBinding = 1, w[1].descriptorCount = 1, w[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        w[1].pImageInfo = &info[1];
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, out_pipe);
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, out_layout, 0, 2, w);
        vkCmdPushConstants(cmd, out_layout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof opc, opc);
        vkCmdDispatch(cmd, (ow + 7) / 8, (oh + 7) / 8, 1);
        st_w84c_sgsr_fast.fetch_add(1, std::memory_order_relaxed);
    }
    // (NVIDIA DLSS Frame Generation through NGX, vk_dlss.cpp: this frame's depth, motion and camera for the present's made
    // frames. Nothing unless the run asked for it)
    dlss_fg_inputs(cmd, f, cam.projection, cam.current, cam.jitter, motion);
    // (claysong) and AMD FSR 3.1's frame interpolation: this motion, the skinned draws' own in it, over the camera's alone that
    // its own inputs made at this dispatch (vk_fsr3_inputs.h take_motion). Nothing unless it is asked for
    const bool fsr_wanted = fsr3fi::frames_wanted();
    const bool fsr_took = motion && fsr_wanted && fsr3_inputs::take_motion(cmd, f.motion.image, rw, rh);
    if (placed) place_told(name_of(mode), pre, now, ready == 2, moved, motion, actors, fsr_wanted, fsr_took);
    // (claysong) and NVIDIA DLSS Frame Generation through Streamline (vk_dlssg.cpp): the same inputs. Nothing without it
    dlssg_inputs(cmd, f, cam.projection, cam.current, cam.jitter, motion);
    s.last_frame = now;
    s.drawn_mode = draw_mode;
    s.last_jitter[0] = cam.jitter[0], s.last_jitter[1] = cam.jitter[1];
    // (for the status line, temporal_status: the jitter the engine was given, in render pixels)
    s.status_jitter[0] = f.jitter[0], s.status_jitter[1] = f.jitter[1], s.status_motion = motion;
    s.status_drawn++;

    std::memcpy(s.last_vp, cam.current, sizeof s.last_vp);
    s.jitter.publish(rw, rh, (uint32_t)dlss_jitter_phases(rw, rh, dw, dh), now);
    if (pre) {   // (claysong: the network copies its input this frame, temporal_upscale)
        s.pre_drawn = now, s.status_pre++;
        if (s.pre_reason) logf("vk: NVIDIA DLAA runs before the bloom again (frame %llu)", (unsigned long long)now);
        s.pre_reason = nullptr;
        if (route_told(s, engine.e, true))
            logf("vk: NVIDIA DLAA draws before the game's bloom and tone map: %ux%u, at program %016llx", rw, rh,
                 (unsigned long long)key);
        route_drawn(upscale_route::Route::Engine, mode, rw, rh, rw, rh);
        return true;
    }
    if (s.reason) logf("vk: %s draws the upscale again (frame %llu)", engine.e->name, (unsigned long long)now);
    s.reason = nullptr;
    // (RX_VK_DLSS_DEBUG=alternate, a test's reference: every other frame the game's own upscale over the engine's, which still
    // draws and keeps its history. A frame of it then has the game's picture of the frames either side to be measured against)
    static const bool alternate = getenv("RX_VK_DLSS_DEBUG") && !strcmp(getenv("RX_VK_DLSS_DEBUG"), "alternate");
    if (alternate && (now & 1)) return false;
    if (route_told(s, engine.e, false))
        logf("vk: %s draws the game's upscale: %ux%u -> %ux%u%s", name_of(mode), rw, rh, ow, oh,
             show_motion ? " (its motion shown)" : "");
    route_drawn(upscale_route::Route::Engine, mode, rw, rh, ow, oh);
    return true;
}
}  // namespace

bool temporal_fg_inputs() { return temporal_mode() == ur::GAME && fsr3fi::frames_wanted() != 0; }

void temporal_world_depth(VkCommandBuffer cmd, bool known, const Texture* in, const Texture* out, uint32_t out_level) {
    if (!world_depth_wanted() || !in || !out) return;
    State& s = st();
    std::lock_guard lk(s.mu);
    // (the gameplay networks' formats, a picture larger than the input unless the network is a known one: as temporal_upscale)
    if (!temporal_colour_pair(in->format, out->format) || (!known && (out->width >> out_level) <= in->width)) return;
    note_output(out, out_level);   // (the scene sizes temporal_note_scene_draw takes follow from it, with no engine too)
    const Camera& c = s.cam;
    if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height || !c.depth ||
        c.depth_gen != texture_destroy_generation())
        return;
    world_depth_record(cmd, c.depth->image, c.depth->format, c.depth->aspect, c.depth->samples, c.depth->width,
                       c.depth->height, c.width, c.height, c.projection);
}

bool temporal_world_scene(TemporalScene& out) {
    if (!world_layer_any()) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const Camera& c = s.world_cam;   // (not cam: the upscaler that drew this frame's upscale took it, before the world layer)
    if (!c.valid || texture_frame_no() - c.frame > 1 || !c.depth || c.depth_gen != texture_destroy_generation() || !c.width ||
        !c.height)
        return false;
    std::memcpy(out.view_projection, c.current, sizeof out.view_projection);
    std::memcpy(out.projection, c.projection, sizeof out.projection);
    out.jitter[0] = c.jitter[0], out.jitter[1] = c.jitter[1];
    out.depth = c.depth, out.width = c.width, out.height = c.height;
    return true;
}

bool temporal_scene_depth(const Texture* in, TemporalScene& out) {
    if (!in) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const Camera& c = s.cam;   // (the camera of the scene the upscale is about to take: as temporal_world_depth's)
    if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height || !c.depth ||
        c.depth_gen != texture_destroy_generation())
        return false;
    std::memcpy(out.view_projection, c.current, sizeof out.view_projection);
    std::memcpy(out.projection, c.projection, sizeof out.projection);
    out.jitter[0] = c.jitter[0], out.jitter[1] = c.jitter[1];
    out.depth = c.depth, out.width = c.width, out.height = c.height;
    return true;
}

VkImageView temporal_scene_depth_view(VkCommandBuffer cmd, Texture* depth) {
    if (!depth || !depth->image) return VK_NULL_HANDLE;
    State& s = st();
    std::lock_guard lk(s.mu);
    const VkImageView view = depth_view(depth);   // (its cache let go whenever a texture is destroyed)
    if (!view) return VK_NULL_HANDLE;
    // (as the upscalers and ReShade sample it: read-only, so a compressed depth is made readable first)
    texture_transition_layout(cmd, depth, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL);
#ifdef __ANDROID__
    texture_note_depth_sampled(cmd, depth);
#endif
    depth->last_frame = texture_frame_no();
    depth->last_value = std::max(depth->last_value, vk_retirement_value());
    return view;
}

bool temporal_upscale(VkCommandBuffer cmd, uint64_t key, bool known, Texture* in, VkImageView in_view, Texture* out,
                      VkImageView out_view, uint32_t out_level) {
    const int mode = temporal_mode();
    // (claysong) no engine, and AMD FSR 3.1's frame interpolation asked for: the chain's motion for it all the same, the
    // network (or Off's stretch) drawing the picture as before
    if (temporal_fg_inputs()) fg_inputs(cmd, known, in, in_view, out, out_level);
    if (mode == ur::GAME) return temporal_off() && stretch(cmd, key, known, in, in_view, out, out_view, out_level);
    State& s = st();
    std::lock_guard lk(s.mu);
    if (!known) {   // (another network of the upscale's shape: only the scene into the picture, the rest untouched and unsaid)
        const Camera& c = s.cam;
        // (the gameplay networks' own formats: they sample the scene's B10G11R11 colour and write the B10G11R11 picture.
        // Other cooperative-matrix networks of the same shape (one RGBA8 into A2B10G10R10, RGB9E5 into B10G11R11) are not it)
        if (!in || !out || !temporal_colour_pair(in->format, out->format) ||
            (out->width >> out_level) <= in->width)
            return false;
        note_output(out, out_level);
        // (one in the gameplay networks' formats whose input is not this frame's scene: counted for the status line)
        if (!c.valid || texture_frame_no() - c.frame > 1 || in->width != c.width || in->height != c.height)
            return s.status_passed++, false;
        static std::atomic<uint64_t> told{0};
        if (told.exchange(key) != key) logf("vk: upscaler: network %016llx is the gameplay upscale (%ux%u -> %ux%u)",
                                            (unsigned long long)key, in->width, in->height, out->width >> out_level,
                                            out->height >> out_level);
    }
    // (the game's gameplay upscale, asked for: a 3D scene this frame, whether or not an engine then draws it)
    s.asked_frame.store(texture_frame_no(), std::memory_order_relaxed);
    free_dead(false);
    if (known && in && out && temporal_colour_pair(in->format, out->format)) note_output(out, out_level);
    const Camera cam = s.cam;
    s.cam.valid = false;   // (each frame's own camera)
    s.cam_fast_frame.store(UINT64_MAX, std::memory_order_relaxed);
    struct SkinsDone {     // (the skinned draws, each frame's own too: actor_motion takes them, or they go here)
        State& s;
        ~SkinsDone() { s.skins.clear(); }
    } skins_done{s};
    // (claysong) DLAA before the bloom (temporal_pre_bloom): this frame's passes teach the next where it runs (pre_bloom.h).
    // Where it ran in this frame, the network's input is its picture through the game's bloom, tone map and the passes after
    // them: copied in place of the network (its own anti-aliasing would go over DLAA's), as the Upscaler's Off copies it
    const uint64_t now = texture_frame_no();
    if (s.pre_frame == now && s.pre_scene_frame.load(std::memory_order_relaxed) == now) pre_learn(s);
    if (s.pre_drawn == now) {
        const uint32_t ow = out ? std::max(1u, out->width >> out_level) : 0, oh = out ? std::max(1u, out->height >> out_level) : 0;
        if (!in || !in_view || !out || !out_view || !temporal_colour_pair(in->format, out->format) || ow != in->width ||
            oh != in->height || !stretch_record(cmd, in_view, out, out_view, ow, oh))
            return fail("DLAA ran before the bloom, and the network's input could not be copied");
        static std::atomic<uint64_t> told{0};
        if (told.exchange(key) != key)
            logf("vk: NVIDIA DLAA ran before the bloom: network %016llx left out, its input copied (%ux%u)",
                 (unsigned long long)key, ow, oh);
        return true;
    }
    return draw_engine(cmd, s, mode, cam, key, false, in, in_view, out, out_view, out_level);
}

bool temporal_pre_bloom(VkCommandBuffer cmd, uint64_t key, const std::vector<const Texture*>& sampled, Texture* const* colors,
                        int n) {
    State& s = st();
    const uint64_t now = texture_frame_no();
    const Texture* scene = s.pre_scene.load(std::memory_order_relaxed);
    if (!scene || s.pre_scene_frame.load(std::memory_order_relaxed) != now) return false;
    bool writes = false;
    for (int i = 0; i < n && !writes; i++) writes = colors[i] == scene;
    if (!writes && std::find(sampled.begin(), sampled.end(), scene) == sampled.end()) return false;
    std::lock_guard lk(s.mu);
    if (s.pre_frame != now) s.pre = {}, s.pre_frame = now;
    if (writes) return s.pre.scene_draw(), false;   // (a draw into the scene, reading it too or not: the scene's own)
    if (!s.pre.sampler(key, s.pre_trigger)) return false;
    // (the learned place: DLAA on the scene as it is now, its picture written back before this draw reads it)
    const int mode = temporal_mode();
    const Camera cam = s.cam;
    const auto not_here = [&](const char* why) { return s.pre.ran = false, pre_fail(why); };
    if (!pre_bloom_wanted(mode)) return not_here("DLAA is not the upscaler now");
    if (!cam.valid || cam.frame != now || cam.color != scene) return not_here("not this frame's scene");
    if (!(scene->usage & VK_IMAGE_USAGE_STORAGE_BIT) || !(scene->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
        scene->samples != VK_SAMPLE_COUNT_1_BIT)
        return not_here("the scene's colour target cannot be sampled and stored into");
    const VkImageView view = color_view(scene);
    if (!view) return not_here("no view of the scene's colour");
    end_pass(cmd);   // (compute from here: outside the open pass)
    // (from here commands of its own are recorded, whether DLAA then draws or not: true, and the draw binds all of its
    // own again, vk_draw.cpp. Not this frame: the skinned draws stay for the engine at the network)
    if (!draw_engine(cmd, s, mode, cam, key, true, scene, view, scene, view, 0)) return s.pre.ran = false, true;
    s.skins.clear();     // (actor_motion took them: the frame's own)
    full_barrier(cmd);   // (the draw then reads the scene as DLAA wrote it)
    return true;
}

} // namespace mkwvk
