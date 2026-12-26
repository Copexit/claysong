// (claysong) Script mods' screen effects (vk_effects.h; docs/dev/reference/architecture.md#screen-effects). At a point of the
// gameplay upscale (vk_draw.cpp: its input before any upscaler takes it, its output once whichever upscaler drew it), the
// picture is copied into an image of the effects' own as linear RGBA16F (shaders/fx_load.comp), each effect of that point
// draws one full-screen triangle (shaders/fx.vert and the mod's fragment shader) from one such image into the other, and the
// last is written back into the picture in its own format (shaders/fx_store.comp). Each effect's pass is timed with two GPU
// timestamps; one over its budget is stopped for the session. The game side's list (game_post_passes' GAME_PASS_SHADER
// passes, fx_list.h) is read once a present, and taken again only when its generation moved: with no mod's effect ever
// listed, fx_poll compares one number and fx_any is false, so nothing else runs.
//
// Output effects (gfx.outputEffect, MKWVK_FX_OUTPUT) run at present instead, through fx_output_run: the window's scaling
// (vk_framegen.cpp framegen_scale) hands them the finished picture, frame generation's made frames and the HUD in it, and
// takes their last image for the window (and the HDR pass, framegen_hdr, its nits stage's). Each pass of one draws a
// full-screen triangle into its own image (a size and format of the mod's) or, the last, into the stage's (RGBA8 for the
// SDR picture, RGBA16F for nits), sampling up to four inputs (the pass before's, the picture, an earlier pass's), nearest
// or linear, clamped or black outside; the params named SourceSize, OutputSize, FinalViewportSize, hdr, paperWhite and
// peakNits are written by the renderer each frame, and worldDrawn: whether the frame drew the game's 3D world (as the game
// side tells it: vk_framegen.cpp wide_sides_tick), by which an effect may also be drawn only with it or only without it. An effect without `hdr` runs on the SDR picture, before the HDR
// expansion, and not at all while the game presents its own HDR (unsupported, saying so).
#include "vk_effects.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <mutex>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "fx_list.h"
#include "fx_spirv.h"
#include "vk_draw.h"
#include "vk_temporal.h"   // (temporal_scene_depth: the scene's depth for an effect that asked, gfx.effect's inputs: ["depth"])
#include "vk_texture.h"

#include "vk_builtin_spv.h"   // (RX_VK_SHADER_DIR)
#include "shaders/fx_load_comp_spv.h"
#include "shaders/fx_store_comp_spv.h"
#include "shaders/fx_store_rgba_comp_spv.h"
#include "shaders/fx_vert_spv.h"
#include "shaders/fx_copy_frag_spv.h"   // (an output effect's split: the picture as given, left of its line)
#include "menu/settings_apply.h"   // (settings_start: fx_budget_us)
#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

namespace mkwvk {

namespace {

constexpr int kRing = 4;              // (timestamp pairs an effect has in flight)
constexpr int kSpikes = 3;            // (samples in a row far over the budget that stop an effect)
constexpr int kSamples = 8;           // (GPU times measured before the average is judged)

struct Img {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    VkImageView view = VK_NULL_HANDLE;
    uint32_t w = 0, h = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
};

struct OutStep {                      // (one pass of an output effect)
    GameOutStep out{};
    uint32_t push_bytes = 0;
    uint8_t params[MKWVK_FX_PARAM_BYTES]{};
    VkPipeline pipe[3]{};             // [0 RGBA16F, 1 RGBA8, 2 RGBA32F]: by the format of the image it draws (GAME_OUT_*)
    Img img;                          // (its own image; the last pass draws the stage's)
};

struct Effect {
    MkwVkEffect e{};                  // (the game side's last copy)
    VkPipeline pipe = VK_NULL_HANDLE;
    std::vector<OutStep> steps;       // (an output effect's passes: e.point MKWVK_FX_OUTPUT; pipe unused)
    int hdr = 0;                      // (an output effect takes nits while the game presents HDR)
    int when = GAME_OUT_ALWAYS;       // (and whether it is drawn by the frame's world)
    float split = -1.0f;              // (its before/after line, 0 to 1 of the width; below 0 none: Effect.setSplit)
    fx_depth::Ask depth;              // (a beforeUpscale effect that samples the scene's depth at binding 1: fx_depth.h)
    const char* depth_told = nullptr; // (why it last went undrawn for want of the depth, as logged; null drawn)
    bool failed = false;              // (stopped for the session: refused here, or over the budget)
    bool unsupported = false;         // (its point was not reached in a form it can be drawn on, the last time)
    std::string why;
    int slot = -1;                    // (its queries: slot * kRing * 2 on)
    struct Stamp { bool used = false; uint64_t frame = 0; } ring[kRing];
    int ring_at = 0;
    double avg_us = 0;
    int samples = 0;
    int spikes = 0;                   // (samples in a row over 8 times the budget)
    uint64_t ran = 0;                 // (the texture frame it last drew in, 0 never)
    int told_state = -1;
    uint32_t told_us = 0;
    uint64_t told_at = 0;
};

struct Dead {
    uint64_t frame, value;
    std::function<void()> free;
};

struct State {
    std::mutex mu;
    uint64_t gen = 0;
    std::vector<Effect> fx;           // (in the game side's order: the order they run)
    bool slots[MKWVK_FX_MAX]{};
    bool made = false, make_failed = false;
    VkDescriptorSetLayout set = VK_NULL_HANDLE, cset = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE, clayout = VK_NULL_HANDLE;
    VkShaderModule vert = VK_NULL_HANDLE;
    VkPipeline load = VK_NULL_HANDLE, load_square = VK_NULL_HANDLE;
    VkPipeline store[2][2]{};         // [RGBA16F][square root]
    VkSampler linear = VK_NULL_HANDLE, point = VK_NULL_HANDLE;
    VkSampler black[2]{};             // (an output effect's input with a black edge: [linear, nearest])
    VkDescriptorSetLayout oset = VK_NULL_HANDLE;   // (an output effect's pass: four samplers)
    VkPipelineLayout olayout = VK_NULL_HANDLE;
    Img img[3][2];                    // [0 the render size, 1 the output size, 2 after a draw][ping, pong]
    Img out[2][2];                    // (the output effects' stages: [SDR RGBA8, nits RGBA16F][ping, pong], at the output size)
    VkPipeline copy[3]{};             // (a split's left side, fx_copy.frag: [RGBA16F, RGBA8, RGBA32F])
    bool told_small = false;          // (full-float nits refused on a small or integrated GPU: said once)
    std::unordered_map<uint64_t, VkImageView> views;   // (the pictures' views, by image and format)
    uint64_t views_gen = 0;
    VkQueryPool pool = VK_NULL_HANDLE;
    uint64_t ts_mask = 0;
    std::vector<Dead> dead;
    uint32_t budget_us = MKWVK_FX_BUDGET_US;
    std::unordered_set<uint64_t> player_off;   // (the effects the player switched off in the Mods tab: fx_player_set)
};
State& st() {
    static State* s = new State;   // (never destroyed: the renderer's threads may still ask at exit)
    return *s;
}
std::atomic<bool> any_on{false};      // (an effect of the gameplay upscale's points runs)
std::atomic<bool> any_out{false};     // (an output effect runs)
std::atomic<bool> any_depth{false};   // (an effect that samples the scene's depth runs: the scene camera is kept for it)
constexpr int kAfterKeys = 16;
std::atomic<int> after_n{0};          // (the programs an effect after their draws runs for: after_keys' first after_n)
std::atomic<uint64_t> after_keys[kAfterKeys]{};
std::atomic<bool> ever{false};          // (a mod's effect was listed once: until then fx_poll compares the generation only)
std::atomic<uint64_t> seen_gen{0};      // (the game side's list's generation last looked at, while none was)

void later(State& s, std::function<void()> f) { s.dead.push_back({texture_frame_no(), vk_retirement_value(), std::move(f)}); }
void free_dead(State& s) {
    const uint64_t now = texture_frame_no(), done = vk_timeline_completed();
    for (size_t i = 0; i < s.dead.size();) {
        if (now - s.dead[i].frame > 4 && s.dead[i].value && done >= s.dead[i].value) {
            s.dead[i].free();
            s.dead[i] = std::move(s.dead.back());
            s.dead.pop_back();
        } else {
            i++;
        }
    }
}

bool kill_switch() {   // (RX_VK_FX=0: no mod's effect is drawn, for an A/B)
    static const bool off = [] {
        const char* v = getenv("RX_VK_FX");
        return v && !strcmp(v, "0");
    }();
    return off;
}

/// One compute pipeline of the effects' copies (binding 0 a sampler, 1 a storage image, 8 bytes of push constants)
bool make_compute(State& s, const BuiltinSpv& spv, bool flag, VkPipeline& pipe) {
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = spv.size, mi.pCode = spv.code;
    VkShaderModule m{};
    IntelDriverGate gate;
    if (extern_guarded_shader_module(&mi, &m) != VK_SUCCESS) return false;
    const VkBool32 value = flag ? VK_TRUE : VK_FALSE;
    const VkSpecializationMapEntry entry{0, 0, sizeof value};
    const VkSpecializationInfo spec{1, &entry, sizeof value, &value};
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", &spec};
    ci.layout = s.clayout;
    const bool ok = extern_guarded_compute(VK_NULL_HANDLE, &ci, &pipe) == VK_SUCCESS;
    vkDestroyShaderModule(dev.device, m, nullptr);
    if (!ok) pipe = VK_NULL_HANDLE;
    return ok;
}

VkPipeline graphics(State& s, VkShaderModule frag, VkPipelineLayout layout, VkFormat format);   // (below)

/// An output effect image's format by its GAME_OUT_* (RGBA16F, RGBA8, RGBA32F)
VkFormat out_format(int f) {
    return f == GAME_OUT_RGBA8 ? VK_FORMAT_R8G8B8A8_UNORM : f == GAME_OUT_RGBA32F ? VK_FORMAT_R32G32B32A32_SFLOAT
                                                                                 : VK_FORMAT_R16G16B16A16_SFLOAT;
}

/// What every effect shares, once: the layouts, the vertex stage, the copies, the samplers, the timestamps. False (and
/// never tried again) when the device lacks what they need
bool make_shared(State& s) {
    if (s.made) return true;
    if (s.make_failed) return false;
    s.make_failed = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) {
        logf("vk: screen effects: the device has no push descriptors: no mod's effect is drawn");
        return false;
    }
    VkDescriptorSetLayoutBinding b{0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 1, li.pBindings = &b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.set) != VK_SUCCESS) return s.set = VK_NULL_HANDLE, false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_FRAGMENT_BIT, 0, MKWVK_FX_PARAM_BYTES};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &s.set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.layout) != VK_SUCCESS) return s.layout = VK_NULL_HANDLE, false;
    VkDescriptorSetLayoutBinding cb[2]{};
    cb[0] = {0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
    cb[1] = {1, VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, VK_SHADER_STAGE_COMPUTE_BIT, nullptr};
    li.bindingCount = 2, li.pBindings = cb;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.cset) != VK_SUCCESS) return s.cset = VK_NULL_HANDLE, false;
    const VkPushConstantRange cpr{VK_SHADER_STAGE_COMPUTE_BIT, 0, 8};
    pi.pSetLayouts = &s.cset, pi.pPushConstantRanges = &cpr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.clayout) != VK_SUCCESS) return s.clayout = VK_NULL_HANDLE, false;
    {
        const auto vert = BUILTIN_SPV(FX_VERT_SPV);
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = vert.size, mi.pCode = vert.code;
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, &s.vert) != VK_SUCCESS) return s.vert = VK_NULL_HANDLE, false;
    }
    if (!make_compute(s, BUILTIN_SPV(FX_LOAD_COMP_SPV), false, s.load) ||
        !make_compute(s, BUILTIN_SPV(FX_LOAD_COMP_SPV), true, s.load_square) ||
        !make_compute(s, BUILTIN_SPV(FX_STORE_COMP_SPV), false, s.store[0][0]) ||
        !make_compute(s, BUILTIN_SPV(FX_STORE_COMP_SPV), true, s.store[0][1]) ||
        !make_compute(s, BUILTIN_SPV(FX_STORE_RGBA_COMP_SPV), false, s.store[1][0]) ||
        !make_compute(s, BUILTIN_SPV(FX_STORE_RGBA_COMP_SPV), true, s.store[1][1])) {
        logf("vk: screen effects: their copies' pipelines were not made: no mod's effect is drawn");
        return false;
    }
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (vkCreateSampler(dev.device, &si, nullptr, &s.linear) != VK_SUCCESS) return s.linear = VK_NULL_HANDLE, false;
    si.magFilter = si.minFilter = VK_FILTER_NEAREST;
    if (vkCreateSampler(dev.device, &si, nullptr, &s.point) != VK_SUCCESS) return s.point = VK_NULL_HANDLE, false;
    // (an output effect's inputs with a black edge: opaque black outside, as the CRT filters were written for)
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER;
    si.borderColor = VK_BORDER_COLOR_FLOAT_OPAQUE_BLACK;
    si.maxLod = 0.0f;
    for (int nearest = 0; nearest < 2; nearest++) {
        si.magFilter = si.minFilter = nearest ? VK_FILTER_NEAREST : VK_FILTER_LINEAR;
        if (vkCreateSampler(dev.device, &si, nullptr, &s.black[nearest]) != VK_SUCCESS) return s.black[nearest] = VK_NULL_HANDLE, false;
    }
    {   // (an output effect's pass: bindings 0 to 3, a sampler each, and the params)
        VkDescriptorSetLayoutBinding ob[GAME_OUT_INPUTS]{};
        for (uint32_t i = 0; i < GAME_OUT_INPUTS; i++)
            ob[i] = {i, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
        VkDescriptorSetLayoutCreateInfo oi{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
        oi.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
        oi.bindingCount = GAME_OUT_INPUTS, oi.pBindings = ob;
        if (vkCreateDescriptorSetLayout(dev.device, &oi, nullptr, &s.oset) != VK_SUCCESS) return s.oset = VK_NULL_HANDLE, false;
        VkPipelineLayoutCreateInfo opi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
        opi.setLayoutCount = 1, opi.pSetLayouts = &s.oset, opi.pushConstantRangeCount = 1, opi.pPushConstantRanges = &pr;
        if (vkCreatePipelineLayout(dev.device, &opi, nullptr, &s.olayout) != VK_SUCCESS) return s.olayout = VK_NULL_HANDLE, false;
    }
    // (the timestamps: on the replay's queue family, where it has them. Without, effects run unmeasured: info() says null)
    uint32_t nq = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(dev.physical, &nq, nullptr);
    std::vector<VkQueueFamilyProperties> qf(nq);
    vkGetPhysicalDeviceQueueFamilyProperties(dev.physical, &nq, qf.data());
    const uint32_t bits = dev.queue_family < nq ? qf[dev.queue_family].timestampValidBits : 0;
    if (bits && dev.props.limits.timestampPeriod > 0) {
        VkQueryPoolCreateInfo qi{VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO};
        qi.queryType = VK_QUERY_TYPE_TIMESTAMP, qi.queryCount = MKWVK_FX_MAX * kRing * 2;
        if (vkCreateQueryPool(dev.device, &qi, nullptr, &s.pool) != VK_SUCCESS) s.pool = VK_NULL_HANDLE;
        s.ts_mask = bits >= 64 ? ~0ull : (1ull << bits) - 1;
    }
    {   // (an output effect's split: the picture it was given, copied left of its line)
        const auto copy = BUILTIN_SPV(FX_COPY_FRAG_SPV);
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = copy.size, mi.pCode = copy.code;
        VkShaderModule m{};
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, &m) != VK_SUCCESS) return s.made = false;
        for (int f = 0; f < 3; f++) s.copy[f] = graphics(s, m, s.olayout, out_format(f));
        vkDestroyShaderModule(dev.device, m, nullptr);
        if (!s.copy[0] || !s.copy[1] || !s.copy[2]) return s.made = false;
    }
    if (const int us = settings_start().fx_budget_us; us > 0) s.budget_us = (uint32_t)us;   // (fx_budget_us, RX_VK_FX_BUDGET_US)
    s.made = true, s.make_failed = false;
    logf("vk: screen effects: ready (budget %u us an effect a frame%s)", s.budget_us,
         s.pool ? "" : "; no GPU timestamps here: not measured");
    return true;
}

/// A full-screen pass's pipeline over `frag`: the effects' vertex stage, one colour attachment of `format`, viewport and
/// scissor dynamic. VK_NULL_HANDLE when the driver did not make it
VkPipeline graphics(State& s, VkShaderModule frag, VkPipelineLayout layout, VkFormat format) {
    VkPipelineShaderStageCreateInfo stages[2]{};
    stages[0] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_VERTEX_BIT, s.vert, "main"};
    stages[1] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_FRAGMENT_BIT, frag, "main"};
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
    ba.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT | VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;
    VkPipelineColorBlendStateCreateInfo cb{VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    cb.attachmentCount = 1, cb.pAttachments = &ba;
    const VkDynamicState dyn[2] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
    VkPipelineDynamicStateCreateInfo ds{VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO};
    ds.dynamicStateCount = 2, ds.pDynamicStates = dyn;
    VkPipelineRenderingCreateInfo ri{VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
    ri.colorAttachmentCount = 1, ri.pColorAttachmentFormats = &format;
    VkGraphicsPipelineCreateInfo gi{VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    gi.pNext = &ri;
    gi.stageCount = 2, gi.pStages = stages;
    gi.pVertexInputState = &vi, gi.pInputAssemblyState = &ia, gi.pViewportState = &vp, gi.pRasterizationState = &rs;
    gi.pMultisampleState = &ms, gi.pColorBlendState = &cb, gi.pDynamicState = &ds, gi.layout = layout;
    VkPipeline pipe = VK_NULL_HANDLE;
    if (extern_guarded_graphics(VK_NULL_HANDLE, &gi, &pipe) != VK_SUCCESS) return VK_NULL_HANDLE;
    return pipe;
}

/// The mod's fragment shader's pipeline: true, or false with ef.why
bool make_effect(State& s, Effect& ef, const uint32_t* words, size_t n) {
    FxShaderInfo info;
    char why[300];
    // (the game side checked these words at gfx.effect(); checked again here before any driver sees them)
    if (!fx_spirv_check(words, n, &info, why, sizeof why)) return ef.why = std::string("its shader breaks the template: ") + why, false;
    if (info.push_bytes != ef.e.push_bytes) return ef.why = "its params block is not the one the game side read", false;
    if (!fx_depth::inputs_ok(info.inputs, ef.depth.depth))
        return ef.why = ef.depth.depth ? "its shader samples more than the picture and the scene's depth"
                                       : "its shader samples more than the picture (an output effect's pass may; the depth is asked with inputs: [\"depth\"])",
               false;
    const auto t0 = std::chrono::steady_clock::now();
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = n * 4, mi.pCode = words;
    VkShaderModule frag{};
    IntelDriverGate gate;
    if (extern_guarded_shader_module(&mi, &frag) != VK_SUCCESS) return ef.why = "the driver did not take its shader", false;
    // (one that samples the depth: the output effects' layout, its bindings 0 and 1 pushed)
    ef.pipe = graphics(s, frag, ef.depth.depth ? s.olayout : s.layout, VK_FORMAT_R16G16B16A16_SFLOAT);
    vkDestroyShaderModule(dev.device, frag, nullptr);
    if (!ef.pipe) return ef.why = "the driver did not make its pipeline", false;
    const long long ms_taken = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - t0).count();
    logf("vk: screen effects: %s's effect %016llx made (%zu words, %d params, loops %u turns at most; %lld ms)", ef.e.mod,
         (unsigned long long)ef.e.id, n, info.nparams, info.loop_cost, ms_taken);
    return true;
}

/// An output effect's passes' pipelines, each in the format of the image it draws (the last: RGBA8 for the SDR picture,
/// and RGBA16F too for one that takes nits): true, or false with ef.why
bool full_floats_here(State& s);   // (below: full-float nits on this GPU)

bool make_output(State& s, Effect& ef, std::vector<fx_list::TakenStep>& steps) {
    const auto t0 = std::chrono::steady_clock::now();
    size_t words = 0;
    for (size_t k = 0; k < steps.size(); k++) {
        fx_list::TakenStep& t = steps[k];
        FxShaderInfo info;
        char why[300];
        if (!fx_spirv_check(t.words.data(), t.words.size(), &info, why, sizeof why))
            return ef.why = "pass " + std::to_string(k) + "'s shader breaks the template: " + why, false;
        if (info.push_bytes != t.push_bytes) return ef.why = "a pass's params block is not the one the game side read", false;
        if (info.inputs & ~((1u << t.out.ninputs) - 1)) return ef.why = "a pass's shader samples a binding its inputs do not give", false;
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = t.words.size() * 4, mi.pCode = t.words.data();
        VkShaderModule frag{};
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, &frag) != VK_SUCCESS) return ef.why = "the driver did not take a pass's shader", false;
        OutStep st;
        st.out = t.out, st.push_bytes = t.push_bytes;
        std::memcpy(st.params, t.params, sizeof st.params);
        const bool last = k + 1 == steps.size();
        for (int f = 0; f < 3; f++) {
            // (the last pass: RGBA8 for the SDR picture, and the nits formats an effect that takes them may draw: full floats'
            // falls back to half floats on a small GPU)
            const bool want = last ? f == GAME_OUT_RGBA8 || (ef.hdr && f == GAME_OUT_RGBA16F) || (ef.hdr == 2 && f == GAME_OUT_RGBA32F)
                                   : (int)t.out.format == f;
            if (want && !(st.pipe[f] = graphics(s, frag, s.olayout, out_format(f)))) {
                vkDestroyShaderModule(dev.device, frag, nullptr);
                ef.steps.push_back(st);   // (its pipelines let go with the effect)
                return ef.why = "the driver did not make a pass's pipeline", false;
            }
        }
        vkDestroyShaderModule(dev.device, frag, nullptr);
        ef.steps.push_back(st);
        words += t.words.size();
    }
    const long long ms_taken = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - t0).count();
    // (the nits format it gets in HDR, so a run's log tells the fallback: full floats (its nitsFormat "rgba32f") on a GPU
    // that is not small, half floats on a small or integrated one (RX_VK_TEST_VRAM_MB=4096 makes one); half floats asked)
    const char* nits = ef.hdr == 2 ? (full_floats_here(s) ? ", HDR nits in rgba32f"
                                                          : ", HDR nits in rgba16f (rgba32f asked: a small or integrated GPU)")
                     : ef.hdr ? ", HDR nits in rgba16f" : ", SDR only";
    logf("vk: screen effects: %s's output effect %016llx made (%zu passes, %zu words%s; %lld ms)", ef.e.mod,
         (unsigned long long)ef.e.id, ef.steps.size(), words, nits, ms_taken);
    return true;
}

void drop_img(State& s, Img& im) {
    if (!im.image) return;
    const Img old = im;
    later(s, [old] {
        vkDestroyImageView(dev.device, old.view, nullptr);
        destroy_image(old.image, old.memory);
    });
    im = {};
}

void drop_effect(State& s, Effect& ef) {
    if (ef.pipe) {
        const VkPipeline p = ef.pipe;
        later(s, [p] { vkDestroyPipeline(dev.device, p, nullptr); });
        ef.pipe = VK_NULL_HANDLE;
    }
    for (OutStep& st : ef.steps) {
        for (VkPipeline& p : st.pipe)
            if (p) {
                const VkPipeline q = p;
                later(s, [q] { vkDestroyPipeline(dev.device, q, nullptr); });
                p = VK_NULL_HANDLE;
            }
        drop_img(s, st.img);
    }
    ef.steps.clear();
    if (ef.slot >= 0) s.slots[ef.slot] = false, ef.slot = -1;
}

/// The game side's list taken again: effects kept by id, new ones made, gone ones let go
void refresh(State& s, const GamePassList* l) {
    std::vector<fx_list::Taken> list = fx_list::take(l, FX_SPIRV_MAX_WORDS);
    std::vector<Effect> next;
    next.reserve(list.size());
    for (fx_list::Taken& t : list) {
        auto it = std::find_if(s.fx.begin(), s.fx.end(), [&](const Effect& x) { return x.e.id == t.e.id; });
        if (it != s.fx.end()) {
            next.push_back(std::move(*it));
            s.fx.erase(it);
            // (its params and switch; its shader is the one it was made with: an effect's shader never changes)
            Effect& kept = next.back();
            if (!t.why) kept.e = t.e;
            if (!t.why) kept.split = t.split;
            if (!t.why && kept.steps.size() == t.steps.size())
                for (size_t k = 0; k < t.steps.size(); k++) std::memcpy(kept.steps[k].params, t.steps[k].params, MKWVK_FX_PARAM_BYTES);
            continue;
        }
        Effect ef;
        ef.e = t.e;
        ef.hdr = t.hdr;
        ef.when = t.when;
        ef.split = t.split;
        ef.depth = t.depth;
        for (int k = 0; k < MKWVK_FX_MAX && ef.slot < 0; k++)
            if (!s.slots[k]) s.slots[k] = true, ef.slot = k;
        if (t.why) ef.failed = true, ef.why = t.why;
        else if (!make_shared(s)) ef.failed = true, ef.why = "the renderer cannot draw screen effects on this device";
        else if (ef.e.point == MKWVK_FX_OUTPUT ? !make_output(s, ef, t.steps) : !make_effect(s, ef, t.words.data(), t.words.size()))
            ef.failed = true;
        if (ef.failed) logf("vk: screen effects: %s's effect %016llx is stopped: %s", ef.e.mod, (unsigned long long)ef.e.id,
                            ef.why.c_str());
        next.push_back(std::move(ef));
    }
    for (Effect& gone : s.fx) drop_effect(s, gone);
    s.fx = std::move(next);
    for (auto it = s.player_off.begin(); it != s.player_off.end();) {   // (the switches of effects that are gone)
        const uint64_t id = *it;
        if (std::none_of(s.fx.begin(), s.fx.end(), [&](const Effect& x) { return x.e.id == id; })) it = s.player_off.erase(it);
        else ++it;
    }
}

/// Whether the effect runs now: the mod's switch and the player's on, not stopped, its pipeline made
bool runs(const State& s, const Effect& ef) {
    return ef.e.on && !ef.failed && (ef.pipe || !ef.steps.empty()) && !s.player_off.count(ef.e.id);
}

/// The effects' switches told to the dispatch path and to present (relaxed atomics: fx_any, fx_output_any)
void tell_on(const State& s) {
    bool on = false, out = false, depth = false;
    int after = 0;
    for (const Effect& ef : s.fx) {
        if (ef.e.point == MKWVK_FX_AFTER_DRAW) {
            if (!runs(s, ef) || kill_switch()) continue;
            bool have = false;
            for (int i = 0; i < after; i++) have |= after_keys[i].load(std::memory_order_relaxed) == ef.e.program;
            if (!have && after < kAfterKeys) after_keys[after++].store(ef.e.program, std::memory_order_relaxed);
            continue;
        }
        (ef.e.point == MKWVK_FX_OUTPUT ? out : on) |= runs(s, ef);
        depth |= ef.depth.depth && runs(s, ef);
    }
    after_n.store(after, std::memory_order_release);
    any_on.store(on && !kill_switch(), std::memory_order_relaxed);
    any_out.store(out && !kill_switch(), std::memory_order_relaxed);
    any_depth.store(depth && !kill_switch(), std::memory_order_relaxed);
}

/// Whether a mod's effects are kept whatever their GPU time: Claysong's own system mods' ("system/<name>", an id no
/// installed mod can have)
bool fx_budget_exempt(const char* mod) { return mod && std::strncmp(mod, "system/", 7) == 0; }

/// What the renderer says of the effect now (MKWVK_FX_*), and why (null: no reason to give)
int state_of(const State& s, const Effect& ef, uint64_t now, const char** why) {
    *why = ef.why.empty() ? nullptr : ef.why.c_str();
    if (ef.failed) return MKWVK_FX_STOPPED;
    if (s.player_off.count(ef.e.id)) return *why = "switched off by the player (the Mods tab)", MKWVK_FX_WAITING;
    if (ef.unsupported) return MKWVK_FX_UNSUPPORTED;
    return ef.e.on && ef.ran && now - ef.ran <= 3 ? MKWVK_FX_RUNNING : MKWVK_FX_WAITING;
}

/// The effects' GPU times read back (never waited for), judged, and each one's state told to the game side when it changed
void read_times(State& s) {
    const uint64_t now = texture_frame_no();
    const double period = (double)dev.props.limits.timestampPeriod;
    for (Effect& ef : s.fx) {
        for (int r = 0; s.pool && ef.slot >= 0 && r < kRing; r++) {
            if (!ef.ring[r].used) continue;
            uint64_t q[4]{};   // (each query's value, then its availability)
            const uint32_t first = (uint32_t)(ef.slot * kRing + r) * 2;
            const VkResult res = vkGetQueryPoolResults(dev.device, s.pool, first, 2, sizeof q, q, 2 * sizeof(uint64_t),
                                                       VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WITH_AVAILABILITY_BIT);
            if (res != VK_SUCCESS && res != VK_NOT_READY) continue;
            if (!q[1] || !q[3]) {
                if (now - ef.ring[r].frame > 240) ef.ring[r].used = false;   // (never done: a recording dropped)
                continue;
            }
            ef.ring[r].used = false;
            const double us = (double)((q[2] - q[0]) & s.ts_mask) * period / 1000.0;
            ef.avg_us = ef.samples ? ef.avg_us * 0.9 + us * 0.1 : us;
            ef.samples++;
            ef.spikes = us > 8.0 * s.budget_us ? ef.spikes + 1 : 0;
            // (Claysong's own effects, the CRT and colour-vision filters, are never stopped: a setting the menu shows
            // on stays on. Another mod's is stopped over its average, or after 3 samples in a row far over: one slow
            // frame, a shader compile or a hitch, does not stop it for the session)
            if (!ef.failed && !fx_budget_exempt(ef.e.mod) &&
                ((ef.samples >= kSamples && ef.avg_us > s.budget_us) || ef.spikes >= kSpikes)) {
                char why[160];
                snprintf(why, sizeof why, "over its GPU time budget: %.2f ms a frame, more than %.2f ms",
                         (ef.samples >= kSamples ? ef.avg_us : us) / 1000.0, s.budget_us / 1000.0);
                ef.failed = true, ef.why = why;
                logf("vk: screen effects: %s's effect %016llx is stopped: %s", ef.e.mod, (unsigned long long)ef.e.id, why);
            }
        }
        const char* why = nullptr;
        const int state = state_of(s, ef, now, &why);
        const uint32_t us = ef.samples ? std::max(1u, (uint32_t)ef.avg_us) : 0;
        // (told when it changed, and its time every 60 presents)
        if (state != ef.told_state || (us != ef.told_us && now - ef.told_at >= 60)) {
            host->game_post_report(ef.e.id, state, us, why);
            ef.told_state = state, ef.told_us = us, ef.told_at = now;
        }
    }
}

bool make_image(VkCommandBuffer cmd, State& s, Img& im, uint32_t w, uint32_t h,
                VkFormat format = VK_FORMAT_R16G16B16A16_SFLOAT) {
    if (im.image && im.w == w && im.h == h && im.format == format) return true;
    drop_img(s, im);
    VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ic.imageType = VK_IMAGE_TYPE_2D, ic.format = format, ic.extent = {w, h, 1}, ic.mipLevels = 1;
    ic.arrayLayers = 1, ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL;
    ic.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
               VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    if (!create_image(ic, im.image, im.memory)) return im = {}, false;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = im.image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = ic.format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(dev.device, &vc, nullptr, &im.view) != VK_SUCCESS) {
        destroy_image(im.image, im.memory);
        return im = {}, false;
    }
    im.w = w, im.h = h, im.format = format;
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

/// A view of the picture's level 0 in its own format, to sample and to store into (made once per image, as vk_temporal.cpp's
/// color_view: a texture destroyed makes them all stale)
VkImageView picture_view(State& s, const Texture* t) {
    const uint64_t gen = texture_destroy_generation();
    if (gen != s.views_gen) {
        auto old = std::move(s.views);
        s.views.clear();
        later(s, [old] {
            for (const auto& [key, view] : old) vkDestroyImageView(dev.device, view, nullptr);
        });
        s.views_gen = gen;
    }
    const uint64_t key = (uint64_t)(uintptr_t)t->image ^ ((uint64_t)t->format << 48);
    if (auto it = s.views.find(key); it != s.views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = t->image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = t->format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) v = VK_NULL_HANDLE;
    s.views[key] = v;
    return v;
}

void copy_pass(VkCommandBuffer cmd, State& s, VkPipeline pipe, VkImageView from, VkImageView to, uint32_t w, uint32_t h) {
    const VkDescriptorImageInfo info[2] = {{s.point, from, VK_IMAGE_LAYOUT_GENERAL}, {VK_NULL_HANDLE, to, VK_IMAGE_LAYOUT_GENERAL}};
    VkWriteDescriptorSet wr[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
    wr[0].dstBinding = 0, wr[0].descriptorCount = 1, wr[0].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
    wr[0].pImageInfo = &info[0];
    wr[1].dstBinding = 1, wr[1].descriptorCount = 1, wr[1].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
    wr[1].pImageInfo = &info[1];
    const int32_t pc[2] = {(int32_t)w, (int32_t)h};
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
    vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, s.clayout, 0, 2, wr);
    vkCmdPushConstants(cmd, s.clayout, VK_SHADER_STAGE_COMPUTE_BIT, 0, sizeof pc, pc);
    vkCmdDispatch(cmd, (w + 7) / 8, (h + 7) / 8, 1);
}

/// Why `target` cannot be drawn on at this point, or nullptr
const char* not_drawable(const Texture* t, VkFormat view_format) {
    if (!t || !t->image) return "no picture";
    if (t->type != VK_IMAGE_TYPE_2D || t->levels != 1 || t->layers != 1 || t->samples != VK_SAMPLE_COUNT_1_BIT)
        return "the picture is not one plain 2D image";
    if (t->format != VK_FORMAT_B10G11R11_UFLOAT_PACK32 && t->format != VK_FORMAT_R16G16B16A16_SFLOAT)
        return "the picture is in a format the effects do not write";
    if (view_format != VK_FORMAT_UNDEFINED && view_format != t->format)
        return "the upscale reads this picture in another format (its bits are RGB9E5 at this Render resolution)";
    if (!(t->usage & VK_IMAGE_USAGE_SAMPLED_BIT) || !(t->usage & VK_IMAGE_USAGE_STORAGE_BIT))
        return "the picture cannot be stored into on this path";
    return nullptr;
}

} // namespace

bool fx_any() { return any_on.load(std::memory_order_relaxed); }
bool fx_depth_wanted() { return any_depth.load(std::memory_order_relaxed); }
bool fx_output_on() { return any_out.load(std::memory_order_relaxed); }

bool fx_output_ran_of(const char* mod) {
    if (!mod || !any_out.load(std::memory_order_relaxed)) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const uint64_t now = texture_frame_no();
    for (const Effect& ef : s.fx)
        if (ef.e.point == MKWVK_FX_OUTPUT && ef.ran && now - ef.ran <= 3 && !std::strncmp(ef.e.mod, mod, MKWVK_FX_MOD - 1))
            return true;
    return false;
}

void fx_poll() {
    if (!host || !host->game_post_passes || !host->game_post_report) return;
    const GamePassList* l = host->game_post_passes();
    const uint64_t gen = l ? l->generation : 0;
    if (!ever.load(std::memory_order_relaxed)) {   // (no mod's effect ever: the list is the CRT filter's at most)
        if (gen == seen_gen.load(std::memory_order_relaxed)) return;
        seen_gen.store(gen, std::memory_order_relaxed);
        if (!fx_list::any_shader(l)) return;
        ever.store(true, std::memory_order_relaxed);
    }
    State& s = st();
    std::lock_guard lk(s.mu);
    free_dead(s);
    if (gen != s.gen) s.gen = gen, refresh(s, l);
    read_times(s);
    tell_on(s);
}

std::vector<FxSummary> fx_effects_of(const char* mod) {
    std::vector<FxSummary> out;
    if (!mod || !ever.load(std::memory_order_relaxed)) return out;
    State& s = st();
    std::lock_guard lk(s.mu);
    const uint64_t now = texture_frame_no();
    for (const Effect& ef : s.fx) {
        if (std::strncmp(ef.e.mod, mod, MKWVK_FX_MOD - 1)) continue;
        FxSummary f;
        f.id = ef.e.id, f.point = ef.e.point, f.on = ef.e.on != 0, f.player_on = !s.player_off.count(ef.e.id);
        const char* why = nullptr;
        f.state = state_of(s, ef, now, &why);
        f.gpu_ms = ef.samples ? ef.avg_us / 1000.0 : 0.0;
        f.why = why ? why : "";
        out.push_back(std::move(f));
    }
    return out;
}

void fx_player_set(uint64_t id, bool on) {
    State& s = st();
    std::lock_guard lk(s.mu);
    if (std::none_of(s.fx.begin(), s.fx.end(), [&](const Effect& x) { return x.e.id == id; })) return;
    if (on) s.player_off.erase(id);
    else s.player_off.insert(id);
    logf("vk: screen effects: effect %016llx switched %s by the player", (unsigned long long)id, on ? "on" : "off");
    tell_on(s);   // (at once: the next frame's dispatch asks fx_any first)
}

namespace {
bool run_effects(State& s, VkCommandBuffer cmd, int point, const std::vector<Effect*>& run, Texture* target,
                 VkFormat view_format);
}

bool fx_run(VkCommandBuffer cmd, int point, Texture* target, VkFormat view_format) {
    if (!any_on.load(std::memory_order_relaxed)) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    std::vector<Effect*> run;
    const auto take = [&](int p) {
        for (Effect& ef : s.fx)
            if (ef.e.point == p && runs(s, ef)) run.push_back(&ef);
    };
    if (point == MKWVK_FX_BEFORE_UPSCALE) take(MKWVK_FX_BEFORE_UPSCALE);
    else take(MKWVK_FX_AFTER_UPSCALE), take(MKWVK_FX_BEFORE_HUD);
    return run_effects(s, cmd, point, run, target, view_format);
}

bool fx_after_any(uint64_t key) {
    const int n = after_n.load(std::memory_order_acquire);
    for (int i = 0; i < n; i++)
        if (after_keys[i].load(std::memory_order_relaxed) == key) return true;
    return false;
}

bool fx_run_after(VkCommandBuffer cmd, uint64_t key, Texture* target) {
    if (!fx_after_any(key)) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    std::vector<Effect*> run;
    for (Effect& ef : s.fx)
        if (ef.e.point == MKWVK_FX_AFTER_DRAW && ef.e.program == key && runs(s, ef)) run.push_back(&ef);
    return run_effects(s, cmd, MKWVK_FX_AFTER_DRAW, run, target, VK_FORMAT_UNDEFINED);
}

namespace {
/// The effects of run over target, outside a pass (fx_run's and fx_run_after's)
bool run_effects(State& s, VkCommandBuffer cmd, int point, const std::vector<Effect*>& run, Texture* target,
                 VkFormat view_format) {
    if (run.empty() || !s.made) return false;
    const char* why = not_drawable(target, view_format);
    const VkImageView view = why ? VK_NULL_HANDLE : picture_view(s, target);
    if (!why && !view) why = "no view of the picture";
    const int c = point == MKWVK_FX_BEFORE_UPSCALE ? 0 : point == MKWVK_FX_AFTER_DRAW ? 2 : 1;
    const uint32_t w = target ? target->width : 0, h = target ? target->height : 0;
    if (!why) {
        end_pass(cmd);
        if (!make_image(cmd, s, s.img[c][0], w, h) || !make_image(cmd, s, s.img[c][1], w, h)) why = "no room for its images";
    }
    for (Effect* ef : run) {
        const bool was = ef->unsupported;
        ef->unsupported = why != nullptr;
        if (why && (!was || ef->why != why)) {
            ef->why = why;
            logf("vk: screen effects: %s's effect %016llx is not drawn at this point now: %s", ef->e.mod,
                 (unsigned long long)ef->e.id, why);
        }
        if (!why) ef->why.clear();
    }
    if (why) return false;
    // (the effects that sample the scene's depth: this frame's, at the render size, or they are not drawn this frame)
    float depth_model[4]{};
    VkImageView depth_view = VK_NULL_HANDLE;
    if (std::any_of(run.begin(), run.end(), [](const Effect* ef) { return ef->depth.depth; })) {
        const char* dwhy = nullptr;
        TemporalScene sc{};
        if (point != MKWVK_FX_BEFORE_UPSCALE) dwhy = "the scene's depth is offered before the upscale only";
        else if (!temporal_scene_depth(target, sc) || !sc.depth) dwhy = "no scene depth this frame (not the gameplay scene, or its camera was not found)";
        else if (sc.depth->samples != VK_SAMPLE_COUNT_1_BIT || !(sc.depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT) ||
                 !(sc.depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT))
            dwhy = "the scene's depth cannot be sampled on this path";
        else if (!fx_depth::model(sc.projection, sc.width, sc.height, sc.depth->width, sc.depth->height, depth_model))
            dwhy = "the scene's projection is not a plain perspective one";
        else if (!(depth_view = temporal_scene_depth_view(cmd, sc.depth))) dwhy = "no view of the scene's depth";
        std::vector<Effect*> kept;
        for (Effect* ef : run) {
            if (!ef->depth.depth || !dwhy) {
                if (ef->depth.depth) ef->depth_told = nullptr;
                kept.push_back(ef);
                continue;
            }
            if (ef->depth_told != dwhy)
                ef->depth_told = dwhy, logf("vk: screen effects: %s's effect %016llx is not drawn now: %s", ef->e.mod, (unsigned long long)ef->e.id, dwhy);
            ef->unsupported = true, ef->why = dwhy;
        }
        if (kept.empty()) return false;
        if (kept.size() != run.size()) return run_effects(s, cmd, point, kept, target, view_format);
    }
    struct Disturbed {   // (the draw path's pushes and bindings, pipeline and layout too, are gone: they are made again)
        ~Disturbed() { draw_state_disturbed(); }
    } disturbed;
    const bool root = point == MKWVK_FX_BEFORE_UPSCALE;   // (the gameplay upscale's input: square-root encoded)
    full_barrier(cmd);
    copy_pass(cmd, s, root ? s.load_square : s.load, view, s.img[c][0].view, w, h);
    full_barrier(cmd);
    int at = 0;
    const uint64_t now = texture_frame_no();
    for (Effect* ef : run) {
        const int r = ef->ring_at;
        const bool timed = s.pool && ef->slot >= 0 && !ef->ring[r].used;
        const uint32_t q = (uint32_t)(ef->slot * kRing + r) * 2;
        if (timed) {
            vkCmdResetQueryPool(cmd, s.pool, q, 2);
            vkCmdWriteTimestamp2(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, s.pool, q);
        }
        VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
        ca.imageView = s.img[c][at ^ 1].view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
        ca.loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
        VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
        ri.renderArea = {{0, 0}, {w, h}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
        vkCmdBeginRendering(cmd, &ri);
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, ef->pipe);
        const VkViewport viewport{0, 0, (float)w, (float)h, 0.0f, 1.0f};
        const VkRect2D scissor{{0, 0}, {w, h}};
        vkCmdSetViewport(cmd, 0, 1, &viewport);
        vkCmdSetScissor(cmd, 0, 1, &scissor);
        // (binding 0 the picture; an effect that asked, binding 1 the scene's depth, nearest, read-only as the upscalers
        // and ReShade sample it (temporal_scene_depth_view moved it there), and its depthModel filled)
        const bool deep = ef->depth.depth;
        const VkPipelineLayout layout = deep ? s.olayout : s.layout;
        const VkDescriptorImageInfo ii[2] = {{s.linear, s.img[c][at].view, VK_IMAGE_LAYOUT_GENERAL},
                                             {s.point, depth_view, VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL}};
        VkWriteDescriptorSet wr[2]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
        for (uint32_t b = 0; b < 2; b++) {
            wr[b].dstBinding = b, wr[b].descriptorCount = 1, wr[b].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            wr[b].pImageInfo = &ii[b];
        }
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, layout, 0, deep ? 2 : 1, wr);
        uint8_t params[MKWVK_FX_PARAM_BYTES];
        std::memcpy(params, ef->e.params, sizeof params);
        if (deep && ef->depth.fill >= 0) std::memcpy(params + ef->depth.fill, depth_model, sizeof depth_model);
        vkCmdPushConstants(cmd, layout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, MKWVK_FX_PARAM_BYTES, params);
        vkCmdDraw(cmd, 3, 1, 0, 0);
        vkCmdEndRendering(cmd);
        if (timed) {
            vkCmdWriteTimestamp2(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, s.pool, q + 1);
            ef->ring[r] = {true, now};
            ef->ring_at = (r + 1) % kRing;
        }
        ef->ran = now;
        full_barrier(cmd);
        at ^= 1;
    }
    const bool rgba = target->format == VK_FORMAT_R16G16B16A16_SFLOAT;
    copy_pass(cmd, s, s.store[rgba][root], s.img[c][at].view, view, w, h);
    full_barrier(cmd);
    texture_written(target);   // (no reason: the picture is the upscale's output, as the upscalers' stand-ins write it)
    return true;
}
} // namespace

namespace {

/// Whether an output effect runs at that stage while the game presents so: an effect without `hdr` on the SDR picture
/// (in SDR, and before the expansion in Expanded HDR), one with it on the SDR picture in SDR and on nits in HDR
bool in_stage(const Effect& ef, int stage, int present) {
    if (present == MKWVK_FX_PRESENT_SDR) return stage == MKWVK_FX_STAGE_SDR;
    return ef.hdr ? stage == MKWVK_FX_STAGE_NITS : stage == MKWVK_FX_STAGE_SDR && present == MKWVK_FX_PRESENT_EXPANDED;
}

/// An output effect's state at this present: not drawn here (with why), or drawn
void note_drawable(Effect& ef, const char* why) {
    const bool was = ef.unsupported;
    ef.unsupported = why != nullptr;
    if (why && (!was || ef.why != why)) {
        ef.why = why;
        logf("vk: screen effects: %s's output effect %016llx is not drawn now: %s", ef.e.mod, (unsigned long long)ef.e.id, why);
    }
    if (!why && was) ef.why.clear();
}

constexpr const char* kNativeWhy = "the game presents its own HDR (Native HDR): this effect takes the SDR picture only";

} // namespace

namespace {

/// Whether this GPU keeps nits in full floats: not on a small card (the textures' low-VRAM rule, device_policy.h
/// small_vram_textures) nor an integrated GPU, where they take half floats, said once
bool full_floats_here(State& s) {
    const bool small = dev.policy.small_vram_textures || dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
    if (small && !s.told_small) {
        s.told_small = true;
        logf("vk: screen effects: a small or integrated GPU: output effects' nits are kept in half floats, not full ones");
    }
    return !small;
}

/// The nits stage's format (GAME_OUT_*): full floats while a running effect of it asks for them and the GPU is not small
int nits_format(State& s, int present) {
    for (const Effect& ef : s.fx)
        if (ef.e.point == MKWVK_FX_OUTPUT && ef.hdr == 2 && runs(s, ef) && in_stage(ef, MKWVK_FX_STAGE_NITS, present))
            return full_floats_here(s) ? GAME_OUT_RGBA32F : GAME_OUT_RGBA16F;
    return GAME_OUT_RGBA16F;
}

} // namespace

VkFormat fx_output_nits_format(int present) {
    if (!any_out.load(std::memory_order_relaxed)) return VK_FORMAT_R16G16B16A16_SFLOAT;
    State& s = st();
    std::lock_guard lk(s.mu);
    return out_format(nits_format(s, present));
}

bool fx_output_any(int stage, int present) {
    if (!any_out.load(std::memory_order_relaxed)) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    bool any = false;
    for (Effect& ef : s.fx) {
        if (ef.e.point != MKWVK_FX_OUTPUT || !runs(s, ef)) continue;
        if (in_stage(ef, stage, present)) any = true;
        // (the SDR picture's stage asked while the game presents Native HDR: an effect without hdr is bypassed, said so)
        else if (stage == MKWVK_FX_STAGE_SDR && present == MKWVK_FX_PRESENT_NATIVE && !ef.hdr) note_drawable(ef, kNativeWhy);
    }
    return any && s.made;
}

bool fx_output_run(VkCommandBuffer cmd, const FxOutputFrame& f, VkImageView src, uint32_t sw, uint32_t sh, uint32_t dw,
                   uint32_t dh, FxOutputImage* out) {
    if (!any_out.load(std::memory_order_relaxed) || !src || !sw || !sh || !dw || !dh || !out) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    std::vector<Effect*> run;
    for (Effect& ef : s.fx)
        if (ef.e.point == MKWVK_FX_OUTPUT && runs(s, ef) && in_stage(ef, f.stage, f.present) &&
            (ef.when == GAME_OUT_ALWAYS || (ef.when == GAME_OUT_WORLD) == f.world))   // (by the frame's world: waiting otherwise)
            run.push_back(&ef);
    if (run.empty() || !s.made) return false;
    const int c = f.stage == MKWVK_FX_STAGE_NITS ? 1 : 0;
    const int stage_fi = c ? nits_format(s, f.present) : GAME_OUT_RGBA8;
    const VkFormat stage_format = out_format(stage_fi);
    // (the images: the stage's two at the output size, and each pass's own but the last's. A size changed: the GPU waited
    // for first, under the present queue's lock, as the window's scaling does: frame generation's display thread may still
    // read the old ones)
    bool resize = false;
    const auto stale = [&](const Img& im, uint32_t w, uint32_t h, VkFormat fmt) {
        return im.image && (im.w != w || im.h != h || im.format != fmt);
    };
    for (int k = 0; k < 2; k++) resize |= stale(s.out[c][k], dw, dh, stage_format);
    for (Effect* ef : run)
        for (size_t k = 0; k + 1 < ef->steps.size(); k++) {
            const fx_list::StepSize z = fx_list::step_size(ef->steps[k].out, false, dw, dh);
            resize |= stale(ef->steps[k].img, z.w, z.h, out_format((int)ef->steps[k].out.format));
        }
    if (resize) {
        {
            std::lock_guard qk(dev.present_mu);
            device_wait_idle_locked();
        }
        for (int k = 0; k < 2; k++)
            if (stale(s.out[c][k], dw, dh, stage_format)) {
                vkDestroyImageView(dev.device, s.out[c][k].view, nullptr);
                destroy_image(s.out[c][k].image, s.out[c][k].memory);
                s.out[c][k] = {};
            }
        for (Effect* ef : run)
            for (OutStep& st : ef->steps)
                if (st.img.image) {
                    vkDestroyImageView(dev.device, st.img.view, nullptr);
                    destroy_image(st.img.image, st.img.memory);
                    st.img = {};
                }
    }
    const char* why = nullptr;
    if (!make_image(cmd, s, s.out[c][0], dw, dh, stage_format) || !make_image(cmd, s, s.out[c][1], dw, dh, stage_format))
        why = "no room for its images";
    for (Effect* ef : run)
        for (size_t k = 0; !why && k + 1 < ef->steps.size(); k++) {
            OutStep& st = ef->steps[k];
            const fx_list::StepSize z = fx_list::step_size(st.out, false, dw, dh);
            if (!make_image(cmd, s, st.img, z.w, z.h, out_format((int)st.out.format)))
                why = "no room for its images";
        }
    for (Effect* ef : run) note_drawable(*ef, why);
    if (why) return false;
    full_barrier(cmd);
    const uint64_t now = texture_frame_no();
    struct View { VkImageView view; uint32_t w, h; };
    View picture{src, sw, sh};
    int at = 0;
    for (Effect* ef : run) {
        const int r = ef->ring_at;
        const bool timed = s.pool && ef->slot >= 0 && !ef->ring[r].used;
        const uint32_t q = (uint32_t)(ef->slot * kRing + r) * 2;
        if (timed) {
            vkCmdResetQueryPool(cmd, s.pool, q, 2);
            vkCmdWriteTimestamp2(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, s.pool, q);
        }
        std::vector<View> made;   // (each pass's image, as later passes sample it)
        for (size_t k = 0; k < ef->steps.size(); k++) {
            OutStep& st = ef->steps[k];
            const bool last = k + 1 == ef->steps.size();
            const View target = last ? View{s.out[c][at].view, dw, dh} : View{st.img.view, st.img.w, st.img.h};
            const int fi = last ? stage_fi : (int)st.out.format;
            VkDescriptorImageInfo ii[GAME_OUT_INPUTS]{};
            VkWriteDescriptorSet wr[GAME_OUT_INPUTS]{};
            View first{};
            for (uint32_t i = 0; i < st.out.ninputs; i++) {
                const GameOutInput& in = st.out.inputs[i];
                const View v = in.from == GAME_OUT_FROM_PICTURE || (in.from == GAME_OUT_FROM_PREVIOUS && k == 0) ? picture
                               : in.from == GAME_OUT_FROM_STEP ? made[in.step] : made.back();
                if (!i) first = v;
                const VkSampler smp = in.black_edge ? s.black[in.nearest ? 1 : 0] : in.nearest ? s.point : s.linear;
                ii[i] = {smp, v.view, VK_IMAGE_LAYOUT_GENERAL};
                wr[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
                wr[i].dstBinding = i, wr[i].descriptorCount = 1, wr[i].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                wr[i].pImageInfo = &ii[i];
            }
            uint8_t block[MKWVK_FX_PARAM_BYTES];
            std::memcpy(block, st.params, sizeof block);
            for (uint32_t i = 0; i < st.out.nfills; i++) {   // (the renderer's params: fx_list took them inside the block)
                const GameOutFill& fl = st.out.fills[i];
                const auto size4 = [](uint32_t w, uint32_t h) {
                    return std::array<float, 4>{(float)w, (float)h, 1.0f / (float)w, 1.0f / (float)h};
                };
                std::array<float, 4> v{};
                uint32_t n = 4;
                switch (fl.what) {
                case GAME_FILL_SOURCE_SIZE: v = size4(first.w, first.h); break;
                case GAME_FILL_OUTPUT_SIZE: v = size4(target.w, target.h); break;
                case GAME_FILL_FINAL_VIEWPORT_SIZE: v = size4(dw, dh); break;
                case GAME_FILL_HDR: v[0] = c ? 1.0f : 0.0f, n = 1; break;
                case GAME_FILL_PAPER_WHITE: v[0] = c ? f.paper_white : 80.0f, n = 1; break;
                case GAME_FILL_PEAK_NITS: v[0] = c ? f.peak : 80.0f, n = 1; break;
                case GAME_FILL_WORLD_DRAWN: v[0] = f.world ? 1.0f : 0.0f, n = 1; break;
                default: n = 0; break;
                }
                if (fl.offset + 4 * n <= sizeof block) std::memcpy(block + fl.offset, v.data(), 4 * n);
            }
            VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
            ca.imageView = target.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
            ca.loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
            VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
            ri.renderArea = {{0, 0}, {target.w, target.h}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
            vkCmdBeginRendering(cmd, &ri);
            const VkViewport viewport{0, 0, (float)target.w, (float)target.h, 0.0f, 1.0f};
            VkRect2D scissor{{0, 0}, {target.w, target.h}};
            vkCmdSetViewport(cmd, 0, 1, &viewport);
            // (a split: the picture as the effect was given it left of the line, its last pass right of it)
            const uint32_t line = last && ef->split >= 0.0f ? std::min(target.w, (uint32_t)(ef->split * (float)target.w + 0.5f)) : 0;
            if (line) {
                const VkDescriptorImageInfo pi{s.linear, picture.view, VK_IMAGE_LAYOUT_GENERAL};
                VkWriteDescriptorSet pw{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
                pw.dstBinding = 0, pw.descriptorCount = 1, pw.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
                pw.pImageInfo = &pi;
                float size[MKWVK_FX_PARAM_BYTES / 4]{};
                size[0] = (float)target.w, size[1] = (float)target.h, size[2] = 1.0f / (float)target.w, size[3] = 1.0f / (float)target.h;
                const VkRect2D left{{0, 0}, {line, target.h}};
                vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.copy[fi]);
                vkCmdSetScissor(cmd, 0, 1, &left);
                vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.olayout, 0, 1, &pw);
                vkCmdPushConstants(cmd, s.olayout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, MKWVK_FX_PARAM_BYTES, size);
                vkCmdDraw(cmd, 3, 1, 0, 0);
                scissor = {{(int32_t)line, 0}, {target.w - line, target.h}};
            }
            vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, st.pipe[fi]);
            vkCmdSetScissor(cmd, 0, 1, &scissor);
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.olayout, 0, st.out.ninputs, wr);
            vkCmdPushConstants(cmd, s.olayout, VK_SHADER_STAGE_FRAGMENT_BIT, 0, MKWVK_FX_PARAM_BYTES, block);
            vkCmdDraw(cmd, 3, 1, 0, 0);
            vkCmdEndRendering(cmd);
            full_barrier(cmd);
            made.push_back(target);
        }
        if (timed) {
            vkCmdWriteTimestamp2(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, s.pool, q + 1);
            ef->ring[r] = {true, now};
            ef->ring_at = (r + 1) % kRing;
        }
        ef->ran = now;
        picture = {s.out[c][at].view, dw, dh};
        at ^= 1;
    }
    out->image = s.out[c][at ^ 1].image;
    out->view = s.out[c][at ^ 1].view;
    return true;
}

} // namespace mkwvk
