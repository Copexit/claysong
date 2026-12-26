// (claysong) The mods' world layer (vk_world_layer.h; docs/dev/reference/architecture.md#the-world-layer). Once a present the
// game side's newest list is taken (world_layer_poll: game_world_draws, copied into the renderer's own primitives by
// world_list.h when its generation moved); at the gameplay upscale's picture (vk_draw.cpp upscale_written, every path
// that writes it, before the screen effects after the upscale and frame generation's HUD-less copy) the list's quads
// (world_layer.h build: lines, billboards, letters) are copied into the recording's stream, the textures they name uploaded
// once (a mod's PNG as the game side decoded it, the font baked here from the bundled Libertinus Sans Bold), and one pipeline of
// the renderer's own (shaders/world.vert, world.frag) draws them into the picture with the scene's camera, its jitter taken
// out, each fragment tested against the scene's depth at its pixel. Nothing of a mod's runs on the GPU but data: no shader of
// a mod's, and nothing is read back. With no list held, or one with nothing in it, world_layer_any() is false and nothing here
// runs: the poll is one call of the game side's game_world_draws and its generation compared.
//
// World roots drawn in the scene (a <World occlude="depth">: vk_world_layer.h world_labels_*) are drawn by the same pass: the
// thread that presents draws their labels into one atlas made here (world_labels_atlas) and publishes where each stands
// (world_labels_publish); each is one quad of the frame (world_layer.h label_quad), drawn after the shapes, the nearest last.
// Before the first such root there is no atlas and the labels' bit of world_layer_any() stays clear.
//
// The mods' models (gfx.world.model: game_world_models, MkwVkHost version 56) are taken with the shapes' list (world_models.h:
// each mesh copied and checked once by its id) and drawn first in the same place (draw_models): each mesh's vertices and
// indices uploaded once into a buffer of its own and its textures into images (the copies then let go), drawn by a second
// pipeline of the renderer's own (shaders/model.vert, model.frag) with a depth image of the picture's size, cleared each
// frame, so the models hide each other; each fragment tested against the scene's depth as the shapes' are. Opaque and masked
// parts first, writing that depth, then blended ones over them, testing it only. Lit by one light from above, not the game's.
#include "vk_world_layer.h"

#include <algorithm>
#include <atomic>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

#include "vk_draw.h"
#include "vk_temporal.h"
#include "vk_texture.h"
#include "world_depth.h"
#include "world_layer.h"
#include "world_list.h"
#include "world_models.h"

#include "vk_builtin_spv.h"   // (RX_VK_SHADER_DIR)
#include "shaders/world_frag_spv.h"
#include "shaders/world_vert_spv.h"
#include "shaders/model_frag_spv.h"
#include "shaders/model_vert_spv.h"

// (the font's letters: stb_truetype (third_party/stb), a private copy in this file only)
#define STBTT_STATIC
#define STB_TRUETYPE_IMPLEMENTATION
#include "../../third_party/stb/imstb_truetype.h"

#include "vk_work.h"   // (after the others: counts the commands that do GPU work, for full_barrier)

// (the builder's generated ui_fonts.cpp: the bundled fonts, as vk_paint.cpp names them)
extern const unsigned claysong_font_strong_size;
extern const unsigned char claysong_font_strong[];

namespace mkwvk {

namespace {
namespace wl = world_layer;

constexpr int kFontPx = 48;                 // (the font baked at this line height: a billboard's text is scaled from it)
constexpr uint64_t kUploadBytes = 32ull << 20;   // (images uploaded in one frame at most; the rest the next)
constexpr uint32_t kPushBytes = 112;
constexpr uint32_t kModelPushBytes = kPushBytes + 4;   // (the world layer's, then the draw's index: model.vert's P)

struct Img {
    VkImage image = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    VkImageView view = VK_NULL_HANDLE;
    uint32_t w = 0, h = 0;
    bool ready = false;      // (uploaded: its layout SHADER_READ_ONLY_OPTIMAL)
    bool failed = false;
};

struct Dead {
    uint64_t frame, value;
    std::function<void()> free;
};

/// A model's mesh on the GPU: its vertices then its indices in one buffer, its textures (a failed one drawn untextured)
struct GpuMesh {
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation memory = nullptr;
    uint64_t vertex_bytes = 0, index_offset = 0;
    std::vector<Img> tex;
    bool copied = false, ready = false, failed = false;
};

/// One part of one model as model.vert reads it (its D: 96 bytes, std430)
struct ModelDraw {
    float r[12];      // the world from the model's space, 3 rows of 4
    float base[4];    // the part's base colour factor
    float d[4];       // far, fade, the mask's cutoff, unused
    uint32_t e[4];    // tint 0xRRGGBBAA, flags (occlude, alpha mode << 2, textured 16), unused
};
static_assert(sizeof(ModelDraw) == 96, "model.vert's D");

struct State {
    std::mutex mu;
    world_list::Store store;                // (the images the lists name, copied once)
    world_list::List list;                  // (the newest list taken, the renderer's own copy)
    const MkwVkWorldList* held = nullptr;   // (&list.l once one was taken)
    uint64_t have = 0;                      // (the game side's generation it was taken from)
    uint64_t serial = 0;                    // (one more for each list taken)
    uint64_t built = 0;                     // (the serial the quads were made from)
    std::vector<wl::Quad> quads;
    std::vector<wl::Group> groups;
    bool needs_font = false;
    // what every frame shares, made once
    bool made = false, make_failed = false;
    VkDescriptorSetLayout set = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkShaderModule vert = VK_NULL_HANDLE, frag = VK_NULL_HANDLE;
    VkSampler linear = VK_NULL_HANDLE, point = VK_NULL_HANDLE;
    std::unordered_map<int, VkPipeline> pipes;   // (by the picture's format)
    std::unordered_map<int, bool> blendable;
    // textures: the font, a white texel (for the quads without one), the mods' images by their id
    bool font_tried = false;
    wl::Glyph glyphs[wl::kChars]{};
    float ascent = 0;
    std::vector<uint8_t> font_pixels;   // (until uploaded)
    uint32_t font_w = 0, font_h = 0;
    Img font, white;
    std::unordered_map<uint32_t, Img> images;
    // views of the frame's picture and the scene's depth, made once per image (a texture destroyed makes them all stale)
    std::unordered_map<uint64_t, VkImageView> views;
    uint64_t views_gen = 0;
    std::vector<Dead> dead;
    const char* told = nullptr;   // (the last reason the layer was not drawn, said when it changes)
    bool drew_once = false;
    // World roots drawn in the scene (world_labels_*): the atlas the thread that presents draws their labels into, and the
    // labels it published last
    Img atlas;
    VkFormat atlas_format = VK_FORMAT_UNDEFINED;
    uint64_t atlas_gen = 0;
    bool atlas_srgb = false;
    bool atlas_failed = false;          // (it could not be made: said once, not tried again)
    const char* labels_off = nullptr;   // (why this device draws no label in the scene: found once, kept)
    const char* labels_told = nullptr;  // (the last reason a label was not taken, said when it changes)
    std::vector<wl::Label> labels;
    uint64_t labels_gen = 0;
    std::vector<wl::Quad> label_quads;  // (this frame's, made from labels at each draw; their room kept)
    // the models (world_models.h): the meshes copied once by id, the newest list, their buffers and textures by id, the
    // second pipeline's parts (made once, the first frame a model is drawn) and the depth image they share
    world_models::Store mstore;
    world_models::List mlist;
    std::unordered_map<uint64_t, GpuMesh> gpu;
    bool mmade = false, mmake_failed = false;
    VkDescriptorSetLayout mset = VK_NULL_HANDLE;
    VkPipelineLayout mlayout = VK_NULL_HANDLE;
    VkShaderModule mvert = VK_NULL_HANDLE, mfrag = VK_NULL_HANDLE;
    VkSampler repeat = VK_NULL_HANDLE;
    std::unordered_map<int, VkPipeline> mpipes;   // (by the picture's format, twice, and whether it writes depth)
    Img depth;
    VkFormat depth_format = VK_FORMAT_UNDEFINED;
    std::vector<ModelDraw> mdraws;      // (this frame's; their room kept)
    bool models_drew_once = false;
    std::vector<Img> atlas_gone;        // (let go by the thread that presents: dropped at the next poll, on the replay's
                                        // thread, which knows the timeline's value past their last use)
};
State& st() {
    static State* s = new State;   // (never destroyed: the renderer's threads may still ask at exit)
    return *s;
}
enum : uint8_t { kAnyList = 1, kAnyLabels = 2, kAnyModels = 4 };   // (any_on's bits: a list with something to draw; labels
                                                                    // published; models in the list)
std::atomic<uint8_t> any_on{0};
void any_set(uint8_t bit, bool on) {
    if (on) any_on.fetch_or(bit, std::memory_order_relaxed);
    else any_on.fetch_and((uint8_t)~bit, std::memory_order_relaxed);
}
std::atomic<bool> polled{false};   // (a list with a shape was ever taken: until then the poll compares a generation only)
std::atomic<uint64_t> seen_gen{0};   // (the game side's generation last looked at, until then)
std::atomic<bool> labels_made{false};   // (a labels' atlas was ever made: the poll lets old ones go from then on)

bool kill_switch() {   // (RX_VK_WORLD=0: no mod's world layer is drawn, for an A/B)
    static const bool off = [] {
        const char* v = getenv("RX_VK_WORLD");
        return v && !strcmp(v, "0");
    }();
    return off;
}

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
void drop_img(State& s, Img& im) {
    if (!im.image) return;
    const Img old = im;
    later(s, [old] {
        if (old.view) vkDestroyImageView(dev.device, old.view, nullptr);
        destroy_image(old.image, old.memory);
    });
    im = {};
}

void not_drawn(State& s, const char* why) {   // (s.mu held)
    if (why == s.told) return;
    s.told = why;
    logf("vk: mods' world layer: not drawn this frame (%s); said again when the reason changes", why);
}

/// The layouts, the two shader modules and the samplers, once. False (and never tried again) without push descriptors
bool make_shared(State& s) {
    if (s.made) return true;
    if (s.make_failed) return false;
    s.make_failed = true;
    if (!dev.push_descriptor || !vkCmdPushDescriptorSetKHR) {
        logf("vk: mods' world layer: the device has no push descriptors: no mod's world shapes are drawn");
        return false;
    }
    VkDescriptorSetLayoutBinding b[3]{};
    b[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT, nullptr};
    b[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[2] = {2, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 3, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.set) != VK_SUCCESS) return s.set = VK_NULL_HANDLE, false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, kPushBytes};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &s.set, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.layout) != VK_SUCCESS) return s.layout = VK_NULL_HANDLE, false;
    for (const auto& [spv, out] : {std::pair{BUILTIN_SPV(WORLD_VERT_SPV), &s.vert}, std::pair{BUILTIN_SPV(WORLD_FRAG_SPV), &s.frag}}) {
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = spv.size, mi.pCode = spv.code;
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, out) != VK_SUCCESS) return *out = VK_NULL_HANDLE, false;
    }
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE;
    if (vkCreateSampler(dev.device, &si, nullptr, &s.linear) != VK_SUCCESS) return s.linear = VK_NULL_HANDLE, false;
    si.magFilter = si.minFilter = VK_FILTER_NEAREST;
    if (vkCreateSampler(dev.device, &si, nullptr, &s.point) != VK_SUCCESS) return s.point = VK_NULL_HANDLE, false;
    s.made = true, s.make_failed = false;
    return true;
}

/// The pipeline drawing into a picture of this format (alpha blended, the picture's own alpha kept), or null
VkPipeline pipeline_for(State& s, VkFormat format) {
    if (auto it = s.pipes.find((int)format); it != s.pipes.end()) return it->second;
    VkPipeline pipe = VK_NULL_HANDLE;
    VkPipelineShaderStageCreateInfo stages[2]{};
    stages[0] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_VERTEX_BIT, s.vert, "main"};
    stages[1] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_FRAGMENT_BIT, s.frag, "main"};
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
    ba.blendEnable = VK_TRUE;
    ba.srcColorBlendFactor = VK_BLEND_FACTOR_SRC_ALPHA, ba.dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
    ba.colorBlendOp = VK_BLEND_OP_ADD;
    ba.srcAlphaBlendFactor = VK_BLEND_FACTOR_ZERO, ba.dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE, ba.alphaBlendOp = VK_BLEND_OP_ADD;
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
    gi.pMultisampleState = &ms, gi.pColorBlendState = &cb, gi.pDynamicState = &ds, gi.layout = s.layout;
    {
        IntelDriverGate gate;
        if (extern_guarded_graphics(VK_NULL_HANDLE, &gi, &pipe) != VK_SUCCESS) pipe = VK_NULL_HANDLE;
    }
    if (!pipe) logf("vk: mods' world layer: its pipeline for the picture's format %d was not made", (int)format);
    s.pipes[(int)format] = pipe;
    return pipe;
}

bool blendable(State& s, VkFormat format) {
    if (auto it = s.blendable.find((int)format); it != s.blendable.end()) return it->second;
    VkFormatProperties fp{};
    vkGetPhysicalDeviceFormatProperties(dev.physical, format, &fp);
    const bool ok = (fp.optimalTilingFeatures & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BLEND_BIT) != 0;
    s.blendable[(int)format] = ok;
    return ok;
}

/// The bundled Libertinus Sans Bold's letters from U+0020 to U+00FF baked into one channel, once, the first time a list has a
/// text. False: the font did not bake (texts are left out, said once)
bool bake_font(State& s) {
    if (s.font_tried) return !s.font_pixels.empty() || s.font.image;
    s.font_tried = true;
    stbtt_fontinfo info;
    if (!claysong_font_strong_size || !stbtt_InitFont(&info, claysong_font_strong, 0)) {
        logf("vk: mods' world layer: the bundled font could not be read: billboards' texts are not drawn");
        return false;
    }
    static stbtt_bakedchar baked[wl::kChars];
    for (const uint32_t h : {512u, 1024u}) {
        s.font_pixels.assign((size_t)1024 * h, 0);
        const int r = stbtt_BakeFontBitmap(claysong_font_strong, 0, (float)kFontPx, s.font_pixels.data(), 1024, (int)h,
                                           wl::kFirstChar, wl::kChars, baked);
        if (r > 0) {
            s.font_w = 1024, s.font_h = h;
            break;
        }
        s.font_pixels.clear();
    }
    if (s.font_pixels.empty()) {
        logf("vk: mods' world layer: the font's letters did not fit their atlas: billboards' texts are not drawn");
        return false;
    }
    int ascent = 0, descent = 0, gap = 0;
    stbtt_GetFontVMetrics(&info, &ascent, &descent, &gap);
    s.ascent = (float)ascent * stbtt_ScaleForPixelHeight(&info, (float)kFontPx);
    for (int i = 0; i < wl::kChars; i++)
        s.glyphs[i] = {(float)baked[i].x0, (float)baked[i].y0, (float)baked[i].x1, (float)baked[i].y1, baked[i].xoff,
                       baked[i].yoff, baked[i].xadvance};
    logf("vk: mods' world layer: its font baked (%u x %u, %d px letters)", s.font_w, s.font_h, kFontPx);
    return true;
}

bool make_img(Img& im, uint32_t w, uint32_t h, VkFormat format) {
    VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ic.imageType = VK_IMAGE_TYPE_2D, ic.format = format, ic.extent = {w, h, 1}, ic.mipLevels = 1, ic.arrayLayers = 1;
    ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL;
    ic.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    if (!create_image(ic, im.image, im.memory)) return im = {}, im.failed = true, false;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = im.image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = format;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    if (vkCreateImageView(dev.device, &vc, nullptr, &im.view) != VK_SUCCESS) {
        destroy_image(im.image, im.memory);
        return im = {}, im.failed = true, false;
    }
    im.w = w, im.h = h;
    return true;
}

void image_barrier(VkCommandBuffer cmd, VkImage image, VkImageLayout from, VkImageLayout to) {
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    b.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT, b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.oldLayout = from, b.newLayout = to;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = image, b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.imageMemoryBarrierCount = 1, di.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
}

/// pixels (w x h, bpp bytes each) into im through the recording's stream, on cmd: false when the stream had no room (tried
/// again next frame)
bool upload(VkCommandBuffer cmd, Img& im, const void* pixels, uint32_t bpp, uint64_t* budget) {
    const uint64_t bytes = (uint64_t)im.w * im.h * bpp;
    if (bytes > *budget) return false;
    const BufferRef src = stream_copy(pixels, bytes);
    if (!src) return false;
    *budget -= bytes;
    image_barrier(cmd, im.image, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    VkBufferImageCopy r{};
    r.bufferOffset = src.offset;
    r.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    r.imageExtent = {im.w, im.h, 1};
    vkCmdCopyBufferToImage(cmd, src.buffer, im.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &r);
    image_barrier(cmd, im.image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL);
    im.ready = true;
    return true;
}

/// The quads made again from the list held (its serial changed): its images' textures kept by id, made for new ones, let go
/// for those no longer named
void rebuild(State& s) {
    const MkwVkWorldList& l = *s.held;
    s.needs_font = false;
    for (uint32_t i = 0; i < l.nitems; i++) s.needs_font |= l.items[i].kind == MKWVK_WORLD_TEXT_ITEM;
    const bool font = s.needs_font && bake_font(s);
    wl::build(l, font ? s.glyphs : nullptr, (float)s.font_w, (float)s.font_h, (float)kFontPx, s.ascent, s.quads, s.groups);
    for (auto it = s.images.begin(); it != s.images.end();) {
        bool named = false;
        for (uint32_t i = 0; i < l.nimages && !named; i++) named = l.images[i].id == it->first;
        if (named) {
            ++it;
            continue;
        }
        drop_img(s, it->second);
        it = s.images.erase(it);
    }
    s.built = l.serial;
}

VkImageView view_of(State& s, VkImage image, VkFormat format, VkImageAspectFlags aspect) {
    const uint64_t gen = texture_destroy_generation();
    if (gen != s.views_gen) {
        auto old = std::move(s.views);
        s.views.clear();
        later(s, [old] {
            for (const auto& [key, view] : old) vkDestroyImageView(dev.device, view, nullptr);
        });
        s.views_gen = gen;
    }
    const uint64_t key = (uint64_t)(uintptr_t)image ^ ((uint64_t)format << 48) ^ ((uint64_t)aspect << 40);
    if (auto it = s.views.find(key); it != s.views.end()) return it->second;
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = format;
    vc.subresourceRange = {aspect, 0, 1, 0, 1};
    VkImageView v = VK_NULL_HANDLE;
    if (vkCreateImageView(dev.device, &vc, nullptr, &v) != VK_SUCCESS) v = VK_NULL_HANDLE;
    s.views[key] = v;
    return v;
}

/// Why the picture cannot be drawn on, or nullptr
const char* not_drawable(State& s, const Texture* t) {
    if (!t || !t->image) return "no picture";
    if (t->type != VK_IMAGE_TYPE_2D || t->layers != 1 || t->samples != VK_SAMPLE_COUNT_1_BIT || t->aspect != VK_IMAGE_ASPECT_COLOR_BIT)
        return "the picture is not one plain 2D image";
    if (!(t->usage & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT)) return "the picture cannot be drawn into on this path";
    if (!blendable(s, t->format)) return "the picture's format cannot be blended into on this GPU";
    return nullptr;
}


/// The overlays' formats an atlas of labels can be: 8 bits a channel, alpha too (srgb: sampled as linear colour)
bool labels_format(VkFormat f, bool* srgb) {
    switch (f) {
    case VK_FORMAT_R8G8B8A8_UNORM:
    case VK_FORMAT_B8G8R8A8_UNORM:
    case VK_FORMAT_A8B8G8R8_UNORM_PACK32: return *srgb = false, true;
    case VK_FORMAT_R8G8B8A8_SRGB:
    case VK_FORMAT_B8G8R8A8_SRGB:
    case VK_FORMAT_A8B8G8R8_SRGB_PACK32: return *srgb = true, true;
    default: return false;
    }
}
void labels_refused(State& s, const char* why) {   // (s.mu held)
    if (why == s.labels_told) return;
    s.labels_told = why;
    logf("vk: mods' World roots drawn in the scene (occlude \"depth\"): drawn over the picture instead, tested at their "
         "point (%s); said again when the reason changes", why);
}

/// The models' pipeline's layouts, modules and repeating sampler, once (make_shared's first). False: never tried again
bool make_models_shared(State& s) {
    if (s.mmade) return true;
    if (s.mmake_failed) return false;
    s.mmake_failed = true;
    VkDescriptorSetLayoutBinding b[4]{};
    b[0] = {0, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT, nullptr};
    b[1] = {1, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[2] = {2, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, nullptr};
    b[3] = {3, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_VERTEX_BIT, nullptr};
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.flags = VK_DESCRIPTOR_SET_LAYOUT_CREATE_PUSH_DESCRIPTOR_BIT_KHR;
    li.bindingCount = 4, li.pBindings = b;
    if (vkCreateDescriptorSetLayout(dev.device, &li, nullptr, &s.mset) != VK_SUCCESS) return s.mset = VK_NULL_HANDLE, false;
    const VkPushConstantRange pr{VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, kModelPushBytes};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &s.mset, pi.pushConstantRangeCount = 1, pi.pPushConstantRanges = &pr;
    if (vkCreatePipelineLayout(dev.device, &pi, nullptr, &s.mlayout) != VK_SUCCESS) return s.mlayout = VK_NULL_HANDLE, false;
    for (const auto& [spv, out] : {std::pair{BUILTIN_SPV(MODEL_VERT_SPV), &s.mvert}, std::pair{BUILTIN_SPV(MODEL_FRAG_SPV), &s.mfrag}}) {
        VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mi.codeSize = spv.size, mi.pCode = spv.code;
        IntelDriverGate gate;
        if (extern_guarded_shader_module(&mi, out) != VK_SUCCESS) return *out = VK_NULL_HANDLE, false;
    }
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = VK_FILTER_LINEAR;   // (glTF's default: repeat; the model's own samplers are not read)
    si.addressModeU = si.addressModeV = si.addressModeW = VK_SAMPLER_ADDRESS_MODE_REPEAT;
    if (vkCreateSampler(dev.device, &si, nullptr, &s.repeat) != VK_SUCCESS) return s.repeat = VK_NULL_HANDLE, false;
    // (the depth the models share: 32-bit float where it can be drawn into, else 16-bit, which every device has)
    VkFormatProperties fp{};
    vkGetPhysicalDeviceFormatProperties(dev.physical, VK_FORMAT_D32_SFLOAT, &fp);
    s.depth_format = (fp.optimalTilingFeatures & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT) ? VK_FORMAT_D32_SFLOAT
                                                                                                 : VK_FORMAT_D16_UNORM;
    s.mmade = true, s.mmake_failed = false;
    return true;
}

/// The models' pipeline into a picture of this format: alpha blended as the shapes', its own depth tested (LESS), written
/// or not (`write`: the opaque and masked parts; the blended ones test only). Both sides drawn: a glTF mesh's back faces
/// are seen through its holes, and lit as their other side
VkPipeline model_pipeline_for(State& s, VkFormat format, bool write) {
    const int key = (int)format * 2 + (write ? 1 : 0);
    if (auto it = s.mpipes.find(key); it != s.mpipes.end()) return it->second;
    VkPipeline pipe = VK_NULL_HANDLE;
    VkPipelineShaderStageCreateInfo stages[2]{};
    stages[0] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_VERTEX_BIT, s.mvert, "main"};
    stages[1] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_FRAGMENT_BIT, s.mfrag, "main"};
    VkPipelineVertexInputStateCreateInfo vi{VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo ia{VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
    ia.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    VkPipelineViewportStateCreateInfo vp{VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
    vp.viewportCount = vp.scissorCount = 1;
    VkPipelineRasterizationStateCreateInfo rs{VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
    // (the viewport flipped as the game's own draws are: a triangle counter-clockwise from its front in the game's NDC is
    // counter-clockwise on the picture, as glTF's front faces are)
    rs.polygonMode = VK_POLYGON_MODE_FILL, rs.cullMode = VK_CULL_MODE_NONE, rs.frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE;
    rs.lineWidth = 1.0f;
    VkPipelineMultisampleStateCreateInfo ms{VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
    ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
    VkPipelineDepthStencilStateCreateInfo dsi{VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO};
    dsi.depthTestEnable = VK_TRUE, dsi.depthWriteEnable = write ? VK_TRUE : VK_FALSE, dsi.depthCompareOp = VK_COMPARE_OP_LESS;
    VkPipelineColorBlendAttachmentState ba{};
    ba.blendEnable = VK_TRUE;
    ba.srcColorBlendFactor = VK_BLEND_FACTOR_SRC_ALPHA, ba.dstColorBlendFactor = VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
    ba.colorBlendOp = VK_BLEND_OP_ADD;
    ba.srcAlphaBlendFactor = VK_BLEND_FACTOR_ZERO, ba.dstAlphaBlendFactor = VK_BLEND_FACTOR_ONE, ba.alphaBlendOp = VK_BLEND_OP_ADD;
    ba.colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT | VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT;
    VkPipelineColorBlendStateCreateInfo cb{VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    cb.attachmentCount = 1, cb.pAttachments = &ba;
    const VkDynamicState dyn[2] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
    VkPipelineDynamicStateCreateInfo ds{VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO};
    ds.dynamicStateCount = 2, ds.pDynamicStates = dyn;
    VkPipelineRenderingCreateInfo ri{VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
    ri.colorAttachmentCount = 1, ri.pColorAttachmentFormats = &format, ri.depthAttachmentFormat = s.depth_format;
    VkGraphicsPipelineCreateInfo gi{VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    gi.pNext = &ri;
    gi.stageCount = 2, gi.pStages = stages;
    gi.pVertexInputState = &vi, gi.pInputAssemblyState = &ia, gi.pViewportState = &vp, gi.pRasterizationState = &rs;
    gi.pMultisampleState = &ms, gi.pDepthStencilState = &dsi, gi.pColorBlendState = &cb, gi.pDynamicState = &ds;
    gi.layout = s.mlayout;
    {
        IntelDriverGate gate;
        if (extern_guarded_graphics(VK_NULL_HANDLE, &gi, &pipe) != VK_SUCCESS) pipe = VK_NULL_HANDLE;
    }
    if (!pipe) logf("vk: mods' world layer: its models' pipeline for the picture's format %d was not made", (int)format);
    s.mpipes[key] = pipe;
    return pipe;
}

void drop_mesh(State& s, GpuMesh& g) {
    for (Img& t : g.tex) drop_img(s, t);
    if (g.buffer) {
        const VkBuffer b = g.buffer;
        VmaAllocation m = g.memory;
        later(s, [b, m] { destroy_buffer(b, m); });
    }
    g = {};
}

/// The meshes the list's models name uploaded, those not yet (their buffer, their textures), within the frame's budget;
/// a mesh's copies let go once it is up. False: none is ready to draw
bool upload_meshes(State& s, VkCommandBuffer cmd, uint64_t* budget) {
    bool any = false;
    for (const world_models::Instance& in : s.mlist.items) {
        auto mi = s.mstore.meshes.find(in.mesh);
        if (mi == s.mstore.meshes.end()) continue;
        world_models::Mesh& m = mi->second;
        GpuMesh& g = s.gpu[in.mesh];
        if (g.ready || g.failed) {
            any |= g.ready;
            continue;
        }
        const uint64_t vbytes = (uint64_t)m.vertex_count * world_models::kFloats * 4, ibytes = (uint64_t)m.index_count * 4;
        if (!g.buffer &&
            !create_buffer(vbytes + ibytes, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT |
                                                VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                           false, g.buffer, g.memory, nullptr)) {
            g.buffer = VK_NULL_HANDLE, g.memory = nullptr, g.failed = true;
            logf("vk: mods' world layer: a model's buffer (%llu bytes) could not be made: it is not drawn",
                 (unsigned long long)(vbytes + ibytes));
            continue;
        }
        g.vertex_bytes = vbytes, g.index_offset = vbytes;
        if (!g.copied && vbytes + ibytes <= *budget && m.vertices.size() * 4 == vbytes && m.indices.size() * 4 == ibytes) {
            const BufferRef v = stream_copy(m.vertices.data(), vbytes);
            const BufferRef i = v ? stream_copy(m.indices.data(), ibytes) : BufferRef{};
            if (v && i) {
                const VkBufferCopy r[2] = {{v.offset, 0, vbytes}, {i.offset, vbytes, ibytes}};
                vkCmdCopyBuffer(cmd, v.buffer, g.buffer, 1, &r[0]);
                vkCmdCopyBuffer(cmd, i.buffer, g.buffer, 1, &r[1]);
                *budget -= vbytes + ibytes;
                g.copied = true;
            }
        }
        g.tex.resize(m.textures.size());
        bool textures = true;
        for (size_t k = 0; k < m.textures.size(); k++) {
            Img& t = g.tex[k];
            const world_models::Texture& src = m.textures[k];
            if (!t.image && !t.failed) make_img(t, src.w, src.h, VK_FORMAT_R8G8B8A8_SRGB);   // (sampled as linear colour)
            if (t.image && !t.ready && !src.rgba.empty()) upload(cmd, t, src.rgba.data(), 4, budget);
            textures &= t.ready || t.failed;
        }
        if (!g.copied || !textures) continue;
        g.ready = any = true;
        // (up: the renderer's copies let go, the counts and parts kept)
        std::vector<float>().swap(m.vertices), std::vector<uint32_t>().swap(m.indices);
        for (world_models::Texture& t : m.textures) std::vector<uint8_t>().swap(t.rgba);
        m.uploaded = true;
    }
    return any;
}

void depth_barrier(VkCommandBuffer cmd, VkImage image) {
    VkImageMemoryBarrier2 b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    b.srcStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, b.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    b.srcAccessMask = VK_ACCESS_2_MEMORY_WRITE_BIT, b.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
    b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, b.newLayout = VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = image, b.subresourceRange = {VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1};
    VkDependencyInfo di{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.imageMemoryBarrierCount = 1, di.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
}

/// The list's models drawn into the picture (its view `target`), in a pass of their own with the depth image (made at the
/// picture's size, made again when it changes), the opaque and masked parts first, then the blended ones; `pc` the world
/// layer's push constants (kPushBytes). False: nothing was drawn (not made, no mesh up yet)
bool draw_models(State& s, VkCommandBuffer cmd, const Texture* picture, VkImageView target, VkImageView scene_depth,
                 const float* pc) {
    const uint32_t w = picture->width, h = picture->height;
    const VkPipeline opaque = model_pipeline_for(s, picture->format, true), blended = model_pipeline_for(s, picture->format, false);
    if (!opaque || !blended) return false;
    if (s.depth.image && (s.depth.w != w || s.depth.h != h)) drop_img(s, s.depth);
    if (!s.depth.image && !s.depth.failed) {
        Img& im = s.depth;
        VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
        ic.imageType = VK_IMAGE_TYPE_2D, ic.format = s.depth_format, ic.extent = {w, h, 1}, ic.mipLevels = 1, ic.arrayLayers = 1;
        ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL, ic.usage = VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT;
        VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = s.depth_format, vc.subresourceRange = {VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1};
        if (!create_image(ic, im.image, im.memory) ||
            ((vc.image = im.image), vkCreateImageView(dev.device, &vc, nullptr, &im.view) != VK_SUCCESS)) {
            if (im.image) destroy_image(im.image, im.memory);
            im = {}, im.failed = true;
            logf("vk: mods' world layer: the models' depth image (%ux%u) could not be made: no model is drawn", w, h);
            return false;
        }
        im.w = w, im.h = h, im.ready = true;
    }
    if (!s.depth.ready) return false;
    // (each part of each model whose mesh is up: the opaque and masked ones, then the blended ones)
    struct Item {
        const GpuMesh* g;
        const world_models::Part* part;
        uint32_t draw;
    };
    std::vector<Item> items[2];
    s.mdraws.clear();
    for (const world_models::Instance& in : s.mlist.items) {
        auto gi = s.gpu.find(in.mesh);
        auto mi = s.mstore.meshes.find(in.mesh);
        if (gi == s.gpu.end() || !gi->second.ready || mi == s.mstore.meshes.end()) continue;
        for (const world_models::Part& p : mi->second.parts) {
            ModelDraw d{};
            std::memcpy(d.r, in.transform, sizeof d.r);
            std::memcpy(d.base, p.color, sizeof d.base);
            d.d[0] = in.far_m, d.d[1] = in.fade_m, d.d[2] = p.cutoff;
            const bool textured = p.texture >= 0 && (size_t)p.texture < gi->second.tex.size() && gi->second.tex[(size_t)p.texture].ready;
            d.e[0] = in.color, d.e[1] = (uint32_t)in.occlude | p.alpha << 2 | (textured ? 16u : 0u);
            items[p.alpha == GAME_MODEL_BLEND ? 1 : 0].push_back({&gi->second, &p, (uint32_t)s.mdraws.size()});
            s.mdraws.push_back(d);
        }
    }
    if (s.mdraws.empty()) return false;
    const BufferRef draws = stream_copy(s.mdraws.data(), (uint64_t)s.mdraws.size() * sizeof(ModelDraw));
    if (!draws) return false;
    if (!s.models_drew_once)
        s.models_drew_once = true, logf("vk: mods' world layer: models drawn (%zu models, %zu parts, %llu triangles; depth %s, %ux%u)",
                                        s.mlist.items.size(), s.mdraws.size(), (unsigned long long)s.mlist.triangles,
                                        s.depth_format == VK_FORMAT_D32_SFLOAT ? "D32F" : "D16", w, h);
    depth_barrier(cmd, s.depth.image);
    VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    ca.imageView = target, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
    ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    VkRenderingAttachmentInfo da{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    da.imageView = s.depth.view, da.imageLayout = VK_IMAGE_LAYOUT_DEPTH_ATTACHMENT_OPTIMAL;
    da.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, da.storeOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    da.clearValue.depthStencil = {1.0f, 0};
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, {w, h}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
    ri.pDepthAttachment = &da;
    vkCmdBeginRendering(cmd, &ri);
    const VkViewport viewport{0, (float)h, (float)w, -(float)h, 0.0f, 1.0f};   // (upside down, as the shapes')
    const VkRect2D scissor{{0, 0}, {w, h}};
    vkCmdSetViewport(cmd, 0, 1, &viewport);
    vkCmdSetScissor(cmd, 0, 1, &scissor);
    vkCmdPushConstants(cmd, s.mlayout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, kPushBytes, pc);
    const VkDescriptorImageInfo di{s.point, scene_depth, VK_IMAGE_LAYOUT_GENERAL};
    const VkDescriptorBufferInfo dbi{draws.buffer, draws.offset, draws.size};
    for (int pass = 0; pass < 2; pass++) {
        if (items[pass].empty()) continue;
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pass == 0 ? opaque : blended);
        for (const Item& it : items[pass]) {
            const GpuMesh& g = *it.g;
            const Img* t = it.part->texture >= 0 && (size_t)it.part->texture < g.tex.size() && g.tex[(size_t)it.part->texture].ready
                               ? &g.tex[(size_t)it.part->texture]
                               : &s.white;
            const VkDescriptorBufferInfo vbi{g.buffer, 0, g.vertex_bytes};
            const VkDescriptorImageInfo ti{s.repeat, t->view, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
            VkWriteDescriptorSet wr[4]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET},
                                       {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
            wr[0].dstBinding = 0, wr[0].descriptorCount = 1, wr[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            wr[0].pBufferInfo = &vbi;
            wr[1].dstBinding = 1, wr[1].descriptorCount = 1, wr[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            wr[1].pImageInfo = &ti;
            wr[2].dstBinding = 2, wr[2].descriptorCount = 1, wr[2].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
            wr[2].pImageInfo = &di;
            wr[3].dstBinding = 3, wr[3].descriptorCount = 1, wr[3].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
            wr[3].pBufferInfo = &dbi;
            vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.mlayout, 0, 4, wr);
            vkCmdPushConstants(cmd, s.mlayout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, kPushBytes, 4, &it.draw);
            vkCmdBindIndexBuffer(cmd, g.buffer, g.index_offset, VK_INDEX_TYPE_UINT32);
            vkCmdDrawIndexed(cmd, it.part->count, 1, it.part->first, 0, 0);
        }
    }
    vkCmdEndRendering(cmd);
    return true;
}
} // namespace

bool world_layer_any() { return any_on.load(std::memory_order_relaxed) != 0; }

void world_layer_poll() {
    if (!host || !host->game_world_draws) return;
    const GameWorldList* g = host->game_world_draws();
    const uint64_t gen = g ? g->generation : 0;
    if (!polled.load(std::memory_order_relaxed) && !labels_made.load(std::memory_order_relaxed)) {
        // (no mod ever drew in the world: the game side's list is its first, empty one)
        if (gen == seen_gen.load(std::memory_order_relaxed)) return;
        seen_gen.store(gen, std::memory_order_relaxed);
        const GameWorldModelList* mg = host->game_world_models ? host->game_world_models() : nullptr;
        if ((!g || !g->count) && (!mg || !mg->count)) return;
    }
    State& s = st();
    std::lock_guard lk(s.mu);
    for (Img& im : s.atlas_gone) drop_img(s, im);   // (the labels' atlas let go: later, past the timeline's value now)
    s.atlas_gone.clear();
    free_dead(s);
    if (!g || (s.held && gen == s.have)) return;
    polled.store(true, std::memory_order_relaxed);
    // (copied now: the game side's list is valid only until its generation has changed twice)
    world_list::make(g, ++s.serial, s.store, s.list);
    s.held = &s.list.l, s.have = gen;
    // (the models, published with the shapes: the same generation. The meshes no list names any more: their buffers and
    // textures dropped, later, past the timeline's value now)
    world_models::make(host->game_world_models ? host->game_world_models() : nullptr, s.mstore, s.mlist);
    for (auto it = s.gpu.begin(); it != s.gpu.end();) {
        if (s.mstore.meshes.count(it->first)) {
            ++it;
            continue;
        }
        drop_mesh(s, it->second);
        it = s.gpu.erase(it);
    }
    if (s.mlist.items.empty() && s.depth.image) drop_img(s, s.depth);   // (no model: its depth image let go)
    any_set(kAnyModels, !s.mlist.items.empty() && !kill_switch());
    // (the images the list before named and this one does not: their textures dropped at the next rebuild)
    any_set(kAnyList, s.list.l.nitems > 0 && !kill_switch());
}

bool world_labels_atlas(VkFormat format, WorldLabelAtlas* out) {
    State& s = st();
    std::lock_guard lk(s.mu);
    bool srgb = false;
    const char* why = kill_switch() ? "RX_VK_WORLD=0: no world layer"
                      : !dev.push_descriptor || !vkCmdPushDescriptorSetKHR ? "the device has no push descriptors"
                      : dev.hdr ? "an HDR window: the overlays are drawn in its own codes"
                      : !labels_format(format, &srgb) ? "the overlays' format is not one of 8 bits a channel"
                      : s.labels_off ? s.labels_off
                      : s.atlas_failed ? "their atlas could not be made"
                                       : nullptr;
    if (why) return labels_refused(s, why), false;
    if (s.atlas.image && s.atlas_format != format) {   // (the window's format changed: made again, the old one let go)
        s.atlas_gone.push_back(s.atlas), s.atlas = {};
        s.labels.clear(), any_set(kAnyLabels, false);
    }
    if (!s.atlas.image) {
        Img& im = s.atlas;
        VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
        ic.imageType = VK_IMAGE_TYPE_2D, ic.format = format, ic.extent = {(uint32_t)wl::Atlas::kW, (uint32_t)wl::Atlas::kH, 1};
        ic.mipLevels = 1, ic.arrayLayers = 1, ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL;
        ic.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = format, vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (!create_image(ic, im.image, im.memory) || ((vc.image = im.image),
                                                       vkCreateImageView(dev.device, &vc, nullptr, &im.view) != VK_SUCCESS)) {
            if (im.image) destroy_image(im.image, im.memory);
            im = {}, s.atlas_failed = true;
            return labels_refused(s, "their atlas could not be made"), false;
        }
        im.w = ic.extent.width, im.h = ic.extent.height, im.ready = true;
        s.atlas_format = format, s.atlas_srgb = srgb, s.atlas_gen++;
        labels_made.store(true, std::memory_order_relaxed);
        logf("vk: mods' World roots drawn in the scene: their atlas made (%u x %u, format %d, %.0f MB)", im.w, im.h, (int)format,
             (double)im.w * im.h * 4 / (1 << 20));
    }
    s.labels_told = nullptr;
    out->image = s.atlas.image, out->view = s.atlas.view, out->w = s.atlas.w, out->h = s.atlas.h;
    out->generation = s.atlas_gen, out->srgb = s.atlas_srgb;
    return true;
}

void world_labels_publish(const world_layer::Label* labels, size_t n, uint64_t generation) {
    if (!n && !(any_on.load(std::memory_order_relaxed) & kAnyLabels)) return;   // (none, as before: not even the lock)
    State& s = st();
    std::lock_guard lk(s.mu);
    s.labels.assign(labels, labels + n);   // (its room kept from one present to the next)
    s.labels_gen = generation;
    any_set(kAnyLabels, n && s.atlas.image && generation == s.atlas_gen && !kill_switch());
}

void world_labels_release() {
    State& s = st();
    std::lock_guard lk(s.mu);
    any_set(kAnyLabels, false);
    std::vector<wl::Label>().swap(s.labels), std::vector<wl::Quad>().swap(s.label_quads);
    if (!s.atlas.image) return;
    s.atlas_gone.push_back(s.atlas), s.atlas = {};   // (destroyed once the GPU and the presents in flight are past it)
    s.atlas_format = VK_FORMAT_UNDEFINED;
    logf("vk: mods' World roots drawn in the scene: none for a while, their atlas let go");
}

bool world_layer_run(VkCommandBuffer cmd, Texture* picture) {
    if (!any_on.load(std::memory_order_relaxed)) return false;
    State& s = st();
    std::lock_guard lk(s.mu);
    const uint8_t on = any_on.load(std::memory_order_relaxed);
    const bool list = (on & kAnyList) && s.held;   // (the renderer's own copy: world_layer_poll)
    const bool labels = (on & kAnyLabels) && s.atlas.image && s.labels_gen == s.atlas_gen && !s.labels.empty();
    bool models = (on & kAnyModels) && !s.mlist.items.empty();
    if (!list && !labels && !models) return false;
    TemporalScene sc{};
    if (!temporal_world_scene(sc)) return not_drawn(s, "no 3D scene this frame"), false;
    if (const char* why = not_drawable(s, picture)) return not_drawn(s, why), false;
    const Texture* depth = sc.depth;
    if (!depth || !depth->image || !(depth->aspect & VK_IMAGE_ASPECT_DEPTH_BIT) || depth->samples != VK_SAMPLE_COUNT_1_BIT ||
        !(depth->usage & VK_IMAGE_USAGE_SAMPLED_BIT))
        return not_drawn(s, "the scene's depth is not an image it can sample"), false;
    const world_depth::Model model = world_depth::model_of(sc.projection);
    if (!model.ok) return not_drawn(s, "the scene's projection is not a perspective one"), false;
    if (!make_shared(s)) {
        s.labels_off = "the renderer cannot draw the world layer on this device";   // (World roots: over the picture from now on)
        return not_drawn(s, s.labels_off), false;
    }
    const VkPipeline pipe = pipeline_for(s, picture->format);
    if (!pipe) return s.labels_off = "the world layer's pipeline was not made", not_drawn(s, "its pipeline was not made"), false;
    if (list && s.built != s.held->serial) rebuild(s);
    if (labels) wl::build_labels(s.labels, s.atlas_srgb, s.label_quads);
    else s.label_quads.clear();
    const bool shapes = list && !s.quads.empty();   // (empty: everything still waiting, images loading)
    if (models && !make_models_shared(s)) models = false;
    if (!shapes && s.label_quads.empty() && !models) return false;
    const VkImageView target = view_of(s, picture->image, picture->format, VK_IMAGE_ASPECT_COLOR_BIT);
    const VkImageView depth_view = view_of(s, depth->image, depth->format, VK_IMAGE_ASPECT_DEPTH_BIT);
    if (!target || !depth_view) return not_drawn(s, "no view of the picture or of the scene's depth"), false;
    end_pass(cmd);
    struct Disturbed {   // (the draw path's pushes and bindings are gone: they are made again)
        ~Disturbed() { descriptors_disturbed(); }
    } disturbed;
    // the textures the quads name, uploaded once: the white texel, the font, the list's images
    uint64_t budget = kUploadBytes;
    if (!s.white.image && !s.white.failed && make_img(s.white, 1, 1, VK_FORMAT_R8G8B8A8_UNORM)) {
        const uint32_t texel = 0xFFFFFFFFu;
        if (!upload(cmd, s.white, &texel, 4, &budget)) drop_img(s, s.white);
    }
    if (!s.white.ready) return not_drawn(s, "its white texture could not be made"), false;
    if (shapes && s.needs_font && !s.font.ready && !s.font_pixels.empty() && !s.font.failed) {
        if (!s.font.image) make_img(s.font, s.font_w, s.font_h, VK_FORMAT_R8_UNORM);
        if (s.font.image && upload(cmd, s.font, s.font_pixels.data(), 1, &budget)) s.font_pixels = {};
    }
    std::vector<const Img*> tex(2 + (shapes ? s.held->nimages : 0), nullptr);
    tex[0] = &s.white, tex[1] = s.font.ready ? &s.font : nullptr;
    for (uint32_t i = 0; shapes && i < s.held->nimages; i++) {
        const MkwVkUiImage& im = s.held->images[i];
        if (im.state != MKWVK_UI_IMAGE_READY || !im.rgba || !im.w || !im.h) continue;
        Img& t = s.images[im.id];
        if (!t.image && !t.failed) make_img(t, im.w, im.h, VK_FORMAT_R8G8B8A8_SRGB);   // (sampled as linear colour)
        if (t.image && !t.ready) upload(cmd, t, im.rgba, 4, &budget);
        if (t.ready) tex[2 + i] = &t;
    }
    if (models) models = upload_meshes(s, cmd, &budget);   // (the models' meshes and textures, those not up yet)
    BufferRef quads{}, label_quads{};
    if (shapes) quads = stream_copy(s.quads.data(), (uint64_t)s.quads.size() * sizeof(wl::Quad));
    if (!s.label_quads.empty()) label_quads = stream_copy(s.label_quads.data(), (uint64_t)s.label_quads.size() * sizeof(wl::Quad));
    if ((shapes && !quads) || (!s.label_quads.empty() && !label_quads)) return not_drawn(s, "no room in the recording's stream"), false;
    if (!shapes && s.label_quads.empty() && !models) return false;   // (models only, none up yet)
    if (s.told) s.told = nullptr, logf("vk: mods' world layer: drawn again");
    if (!s.drew_once)
        s.drew_once = true, logf("vk: mods' world layer: drawn (%zu quads in %zu groups, %zu World roots in the scene) on the "
                                 "picture, %ux%u, the scene %ux%u", shapes ? s.quads.size() : 0, shapes ? s.groups.size() : 0,
                                 s.label_quads.size(), picture->width, picture->height, sc.width, sc.height);
    full_barrier(cmd, "mods' world layer: the picture and the scene's depth, written before");
    const uint32_t w = picture->width, h = picture->height;
    float pc[kPushBytes / 4]{};
    std::memcpy(pc, sc.view_projection, 64);
    pc[16] = sc.jitter[0], pc[17] = sc.jitter[1], pc[18] = (float)w, pc[19] = (float)h;
    pc[20] = sc.projection[0], pc[21] = sc.projection[5], pc[22] = (float)model.a, pc[23] = (float)model.b;
    pc[24] = (float)std::min(sc.width, depth->width), pc[25] = (float)std::min(sc.height, depth->height);
    pc[26] = (float)h / 1080.0f;
    // the models first (their own pass, their own depth), the shapes and labels over them
    const bool drew_models = models && draw_models(s, cmd, picture, target, depth_view, pc);
    if (!shapes && s.label_quads.empty()) {   // (models only)
        if (!drew_models) return false;
        full_barrier(cmd, "mods' world layer: drawn into the picture");
        texture_written(picture);
        return true;
    }
    if (drew_models) full_barrier(cmd, "mods' world layer: its models, drawn before its shapes");
    VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    ca.imageView = target, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
    ca.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    VkRenderingInfo ri{VK_STRUCTURE_TYPE_RENDERING_INFO};
    ri.renderArea = {{0, 0}, {w, h}}, ri.layerCount = 1, ri.colorAttachmentCount = 1, ri.pColorAttachments = &ca;
    vkCmdBeginRendering(cmd, &ri);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
    // (upside down, as the game's own draws: NVN's NDC has +y up, the picture's first row is its top; vk_draw.cpp)
    const VkViewport viewport{0, (float)h, (float)w, -(float)h, 0.0f, 1.0f};
    const VkRect2D scissor{{0, 0}, {w, h}};
    vkCmdSetViewport(cmd, 0, 1, &viewport);
    vkCmdSetScissor(cmd, 0, 1, &scissor);
    vkCmdPushConstants(cmd, s.layout, VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, kPushBytes, pc);
    const VkDescriptorImageInfo di{s.point, depth_view, VK_IMAGE_LAYOUT_GENERAL};
    // (one group: its quads, its texture, and the scene's depth pushed, then its quads drawn, six vertices each)
    const auto draw = [&](const BufferRef& b, const Img& t, uint32_t first, uint32_t count) {
        const VkDescriptorBufferInfo bi{b.buffer, b.offset, b.size};
        const VkDescriptorImageInfo ti{s.linear, t.view, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
        VkWriteDescriptorSet wr[3]{{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}, {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET},
                                   {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET}};
        wr[0].dstBinding = 0, wr[0].descriptorCount = 1, wr[0].descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
        wr[0].pBufferInfo = &bi;
        wr[1].dstBinding = 1, wr[1].descriptorCount = 1, wr[1].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        wr[1].pImageInfo = &ti;
        wr[2].dstBinding = 2, wr[2].descriptorCount = 1, wr[2].descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
        wr[2].pImageInfo = &di;
        vkCmdPushDescriptorSetKHR(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, s.layout, 0, 3, wr);
        vkCmdDraw(cmd, count * 6, 1, first * 6, 0);
    };
    for (const wl::Group& g : s.groups) {
        if (!shapes) break;
        const Img* t = g.texture < tex.size() ? tex[g.texture] : nullptr;
        if (!t) continue;   // (an image still uploading, or a font that did not bake)
        draw(quads, *t, g.first, g.count);
    }
    // the World roots drawn in the scene, after the shapes (as the UI over them), farther ones first: the atlas the thread that
    // presents drew them into, on an earlier submit of this queue (vk_paint.cpp offscreen; full_barrier above), in
    // SHADER_READ_ONLY_OPTIMAL as it leaves it
    if (!s.label_quads.empty()) draw(label_quads, s.atlas, 0, (uint32_t)s.label_quads.size());
    vkCmdEndRendering(cmd);
    full_barrier(cmd, "mods' world layer: drawn into the picture");
    texture_written(picture);   // (no reason: the picture is the upscale's output, as the effects after it write it)
    return true;
}
} // namespace mkwvk
