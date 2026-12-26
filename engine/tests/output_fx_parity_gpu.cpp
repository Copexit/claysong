// The CRT filter's and Colour vision's output effects (game/mods/crt, game/mods/colour-vision) against the renderer's old
// passes (tests/fixtures/output_fx_parity), on a Vulkan device, over the same synthetic pictures: each case drawn both
// ways, as the renderer drew the old pass (vk_framegen.cpp record_crt, vk_colour_vision.cpp, hdr_encode.comp's fused
// correction) and as it draws an output effect (vk_effects.cpp fx_output_run: its fragment passes, their images and
// samplers, the params it fills; framegen_hdr's nits stage), read back and compared channel by channel.
// tests/test_output_fx_parity.py compiles the shaders and runs this. No game, no game data.
//
//   output_fx_parity_gpu <spirv dir> [--device NAME]
#include <vulkan/vulkan.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <string>
#include <vector>

#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL:%d %s\n", __LINE__, #x); std::exit(1); } } while (0)
#define VK(x) CHECK((x) == VK_SUCCESS)

namespace {

VkInstance inst;
VkPhysicalDevice phys;
VkDevice dev;
VkQueue queue;
uint32_t family;
VkCommandPool pool;
VkDescriptorPool dpool;
std::string dir;

struct Image {
    VkImage image = VK_NULL_HANDLE;
    VkDeviceMemory memory = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;
    uint32_t w = 0, h = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
};

uint32_t memory_type(uint32_t bits, VkMemoryPropertyFlags want) {
    VkPhysicalDeviceMemoryProperties mp;
    vkGetPhysicalDeviceMemoryProperties(phys, &mp);
    for (uint32_t i = 0; i < mp.memoryTypeCount; i++)
        if ((bits >> i & 1) && (mp.memoryTypes[i].propertyFlags & want) == want) return i;
    CHECK(false);
    return 0;
}

VkCommandBuffer begin() {
    VkCommandBufferAllocateInfo ai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    ai.commandPool = pool, ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, ai.commandBufferCount = 1;
    VkCommandBuffer cmd;
    VK(vkAllocateCommandBuffers(dev, &ai, &cmd));
    VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    VK(vkBeginCommandBuffer(cmd, &bi));
    return cmd;
}

void barrier(VkCommandBuffer cmd) {
    VkMemoryBarrier mb{VK_STRUCTURE_TYPE_MEMORY_BARRIER};
    mb.srcAccessMask = mb.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
    vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 1, &mb, 0, nullptr,
                         0, nullptr);
}

void end(VkCommandBuffer cmd) {
    VK(vkEndCommandBuffer(cmd));
    VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO};
    si.commandBufferCount = 1, si.pCommandBuffers = &cmd;
    VK(vkQueueSubmit(queue, 1, &si, VK_NULL_HANDLE));
    VK(vkQueueWaitIdle(queue));
    vkFreeCommandBuffers(dev, pool, 1, &cmd);
}

uint32_t texel_bytes(VkFormat f) {
    return f == VK_FORMAT_R32G32B32A32_SFLOAT ? 16 : f == VK_FORMAT_R16G16B16A16_SFLOAT ? 8 : 4;
}

Image image(uint32_t w, uint32_t h, VkFormat f) {
    Image im;
    im.w = w, im.h = h, im.format = f;
    VkImageCreateInfo ic{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ic.imageType = VK_IMAGE_TYPE_2D, ic.format = f, ic.extent = {w, h, 1}, ic.mipLevels = 1, ic.arrayLayers = 1;
    ic.samples = VK_SAMPLE_COUNT_1_BIT, ic.tiling = VK_IMAGE_TILING_OPTIMAL;
    ic.usage = VK_IMAGE_USAGE_STORAGE_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT |
               VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    VK(vkCreateImage(dev, &ic, nullptr, &im.image));
    VkMemoryRequirements mr;
    vkGetImageMemoryRequirements(dev, im.image, &mr);
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.allocationSize = mr.size, ai.memoryTypeIndex = memory_type(mr.memoryTypeBits, 0);
    VK(vkAllocateMemory(dev, &ai, nullptr, &im.memory));
    VK(vkBindImageMemory(dev, im.image, im.memory, 0));
    VkImageViewCreateInfo vc{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
    vc.image = im.image, vc.viewType = VK_IMAGE_VIEW_TYPE_2D, vc.format = f;
    vc.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VK(vkCreateImageView(dev, &vc, nullptr, &im.view));
    VkCommandBuffer cmd = begin();
    VkImageMemoryBarrier b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    b.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, b.newLayout = VK_IMAGE_LAYOUT_GENERAL;
    b.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = im.image, b.subresourceRange = vc.subresourceRange;
    vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, nullptr, 0,
                         nullptr, 1, &b);
    end(cmd);
    return im;
}

void drop(Image& im) {
    vkDestroyImageView(dev, im.view, nullptr);
    vkDestroyImage(dev, im.image, nullptr);
    vkFreeMemory(dev, im.memory, nullptr);
    im = {};
}

struct Staging {
    VkBuffer buf;
    VkDeviceMemory mem;
    void* map;
};
Staging staging(VkDeviceSize n) {
    Staging s;
    VkBufferCreateInfo bc{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bc.size = n, bc.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    VK(vkCreateBuffer(dev, &bc, nullptr, &s.buf));
    VkMemoryRequirements mr;
    vkGetBufferMemoryRequirements(dev, s.buf, &mr);
    VkMemoryAllocateInfo ai{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
    ai.allocationSize = mr.size;
    ai.memoryTypeIndex = memory_type(mr.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
    VK(vkAllocateMemory(dev, &ai, nullptr, &s.mem));
    VK(vkBindBufferMemory(dev, s.buf, s.mem, 0));
    VK(vkMapMemory(dev, s.mem, 0, n, 0, &s.map));
    return s;
}
void drop(Staging& s) {
    vkUnmapMemory(dev, s.mem);
    vkDestroyBuffer(dev, s.buf, nullptr);
    vkFreeMemory(dev, s.mem, nullptr);
}

void upload(const Image& im, const std::vector<uint32_t>& px) {
    Staging s = staging((VkDeviceSize)px.size() * 4);
    std::memcpy(s.map, px.data(), px.size() * 4);
    VkCommandBuffer cmd = begin();
    const VkBufferImageCopy c{0, 0, 0, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {im.w, im.h, 1}};
    vkCmdCopyBufferToImage(cmd, s.buf, im.image, VK_IMAGE_LAYOUT_GENERAL, 1, &c);
    end(cmd);
    drop(s);
}

std::vector<uint32_t> download(const Image& im) {
    const size_t n = (size_t)im.w * im.h * texel_bytes(im.format) / 4;
    Staging s = staging((VkDeviceSize)n * 4);
    VkCommandBuffer cmd = begin();
    barrier(cmd);
    const VkBufferImageCopy c{0, 0, 0, {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, {0, 0, 0}, {im.w, im.h, 1}};
    vkCmdCopyImageToBuffer(cmd, im.image, VK_IMAGE_LAYOUT_GENERAL, s.buf, 1, &c);
    end(cmd);
    std::vector<uint32_t> out(n);
    std::memcpy(out.data(), s.map, n * 4);
    drop(s);
    return out;
}

std::vector<uint32_t> spirv(const std::string& name) {
    std::ifstream f(dir + "/" + name, std::ios::binary);
    CHECK(f.good());
    std::vector<char> b((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    CHECK(b.size() % 4 == 0 && !b.empty());
    std::vector<uint32_t> w(b.size() / 4);
    std::memcpy(w.data(), b.data(), b.size());
    return w;
}

VkShaderModule module(const std::string& name) {
    const std::vector<uint32_t> w = spirv(name);
    VkShaderModuleCreateInfo mi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
    mi.codeSize = w.size() * 4, mi.pCode = w.data();
    VkShaderModule m;
    VK(vkCreateShaderModule(dev, &mi, nullptr, &m));
    return m;
}

VkSampler sampler(VkFilter filter, VkSamplerAddressMode mode, float max_lod) {
    VkSamplerCreateInfo si{VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
    si.magFilter = si.minFilter = filter;
    si.addressModeU = si.addressModeV = si.addressModeW = mode;
    si.borderColor = VK_BORDER_COLOR_FLOAT_OPAQUE_BLACK;
    si.maxLod = max_lod;
    VkSampler s;
    VK(vkCreateSampler(dev, &si, nullptr, &s));
    return s;
}

/// One binding: a sampled image (sampler set) or a storage image
struct Bind {
    const Image* im;
    VkSampler smp;
};

struct Pipe {
    VkDescriptorSetLayout set;
    VkPipelineLayout layout;
    VkPipeline pipe;
};

VkDescriptorSetLayout set_layout(const std::vector<Bind>& b, VkShaderStageFlags stage) {
    std::vector<VkDescriptorSetLayoutBinding> lb;
    for (uint32_t i = 0; i < b.size(); i++)
        lb.push_back({i, b[i].smp ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 1, stage, nullptr});
    VkDescriptorSetLayoutCreateInfo li{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
    li.bindingCount = (uint32_t)lb.size(), li.pBindings = lb.data();
    VkDescriptorSetLayout s;
    VK(vkCreateDescriptorSetLayout(dev, &li, nullptr, &s));
    return s;
}

VkPipelineLayout pipe_layout(VkDescriptorSetLayout s, VkShaderStageFlags stage, uint32_t push) {
    const VkPushConstantRange pr{stage, 0, push ? push : 4};
    VkPipelineLayoutCreateInfo pi{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
    pi.setLayoutCount = 1, pi.pSetLayouts = &s, pi.pushConstantRangeCount = push ? 1 : 0, pi.pPushConstantRanges = &pr;
    VkPipelineLayout l;
    VK(vkCreatePipelineLayout(dev, &pi, nullptr, &l));
    return l;
}

VkDescriptorSet descriptors(VkDescriptorSetLayout layout, const std::vector<Bind>& b) {
    VkDescriptorSetAllocateInfo ai{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
    ai.descriptorPool = dpool, ai.descriptorSetCount = 1, ai.pSetLayouts = &layout;
    VkDescriptorSet set;
    VK(vkAllocateDescriptorSets(dev, &ai, &set));
    std::vector<VkDescriptorImageInfo> ii(b.size());
    std::vector<VkWriteDescriptorSet> ws(b.size());
    for (uint32_t i = 0; i < b.size(); i++) {
        ii[i] = {b[i].smp, b[i].im->view, VK_IMAGE_LAYOUT_GENERAL};
        ws[i] = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        ws[i].dstSet = set, ws[i].dstBinding = i, ws[i].descriptorCount = 1;
        ws[i].descriptorType = b[i].smp ? VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER : VK_DESCRIPTOR_TYPE_STORAGE_IMAGE;
        ws[i].pImageInfo = &ii[i];
    }
    vkUpdateDescriptorSets(dev, (uint32_t)ws.size(), ws.data(), 0, nullptr);
    return set;
}

/// A compute pass as vk_framegen.cpp's pass() records it: (w + 7) / 8 groups of 8 x 8
void compute(const std::string& shader, const std::vector<Bind>& b, const void* push, uint32_t bytes, uint32_t w, uint32_t h) {
    VkShaderModule m = module(shader);
    const VkDescriptorSetLayout sl = set_layout(b, VK_SHADER_STAGE_COMPUTE_BIT);
    const VkPipelineLayout pl = pipe_layout(sl, VK_SHADER_STAGE_COMPUTE_BIT, bytes);
    VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
    ci.stage = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_COMPUTE_BIT, m, "main", nullptr};
    ci.layout = pl;
    VkPipeline p;
    VK(vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &ci, nullptr, &p));
    const VkDescriptorSet set = descriptors(sl, b);
    VkCommandBuffer cmd = begin();
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, p);
    vkCmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pl, 0, 1, &set, 0, nullptr);
    if (bytes) vkCmdPushConstants(cmd, pl, VK_SHADER_STAGE_COMPUTE_BIT, 0, bytes, push);
    vkCmdDispatch(cmd, (w + 7) / 8, (h + 7) / 8, 1);
    barrier(cmd);
    end(cmd);
    vkDestroyPipeline(dev, p, nullptr);
    vkDestroyPipelineLayout(dev, pl, nullptr);
    vkDestroyDescriptorSetLayout(dev, sl, nullptr);
    vkDestroyShaderModule(dev, m, nullptr);
    VK(vkResetDescriptorPool(dev, dpool, 0));
}

/// A full-screen triangle into `target` (dynamic rendering, its layout GENERAL), as vk_effects.cpp's output passes and
/// vk_colour_vision.cpp's present pass draw it
void fragment(const std::string& vert, const std::string& frag, const std::vector<Bind>& b, const void* push, uint32_t bytes,
              const Image& target) {
    VkShaderModule vm = module(vert), fm = module(frag);
    const VkDescriptorSetLayout sl = set_layout(b, VK_SHADER_STAGE_FRAGMENT_BIT);
    const VkPipelineLayout pl = pipe_layout(sl, VK_SHADER_STAGE_FRAGMENT_BIT, bytes);
    VkPipelineShaderStageCreateInfo st[2]{};
    st[0] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_VERTEX_BIT, vm, "main", nullptr};
    st[1] = {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, nullptr, 0, VK_SHADER_STAGE_FRAGMENT_BIT, fm, "main", nullptr};
    VkPipelineVertexInputStateCreateInfo vi{VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
    VkPipelineInputAssemblyStateCreateInfo ia{VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
    ia.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
    const VkViewport viewport{0, 0, (float)target.w, (float)target.h, 0.0f, 1.0f};
    const VkRect2D scissor{{0, 0}, {target.w, target.h}};
    VkPipelineViewportStateCreateInfo vp{VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
    vp.viewportCount = vp.scissorCount = 1, vp.pViewports = &viewport, vp.pScissors = &scissor;
    VkPipelineRasterizationStateCreateInfo rs{VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
    rs.polygonMode = VK_POLYGON_MODE_FILL, rs.cullMode = VK_CULL_MODE_NONE, rs.lineWidth = 1.0f;
    VkPipelineMultisampleStateCreateInfo ms{VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
    ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
    VkPipelineColorBlendAttachmentState ba{};
    ba.colorWriteMask = 0xf;
    VkPipelineColorBlendStateCreateInfo cb{VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
    cb.attachmentCount = 1, cb.pAttachments = &ba;
    VkPipelineRenderingCreateInfo ri{VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
    ri.colorAttachmentCount = 1, ri.pColorAttachmentFormats = &target.format;
    VkGraphicsPipelineCreateInfo gi{VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO};
    gi.pNext = &ri, gi.stageCount = 2, gi.pStages = st;
    gi.pVertexInputState = &vi, gi.pInputAssemblyState = &ia, gi.pViewportState = &vp, gi.pRasterizationState = &rs;
    gi.pMultisampleState = &ms, gi.pColorBlendState = &cb, gi.layout = pl;
    VkPipeline p;
    VK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &gi, nullptr, &p));
    const VkDescriptorSet set = descriptors(sl, b);
    VkCommandBuffer cmd = begin();
    VkRenderingAttachmentInfo ca{VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
    ca.imageView = target.view, ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
    ca.loadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    VkRenderingInfo rinfo{VK_STRUCTURE_TYPE_RENDERING_INFO};
    rinfo.renderArea = scissor, rinfo.layerCount = 1, rinfo.colorAttachmentCount = 1, rinfo.pColorAttachments = &ca;
    vkCmdBeginRendering(cmd, &rinfo);
    vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, p);
    vkCmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pl, 0, 1, &set, 0, nullptr);
    if (bytes) vkCmdPushConstants(cmd, pl, VK_SHADER_STAGE_FRAGMENT_BIT, 0, bytes, push);
    vkCmdDraw(cmd, 3, 1, 0, 0);
    vkCmdEndRendering(cmd);
    barrier(cmd);
    end(cmd);
    vkDestroyPipeline(dev, p, nullptr);
    vkDestroyPipelineLayout(dev, pl, nullptr);
    vkDestroyDescriptorSetLayout(dev, sl, nullptr);
    vkDestroyShaderModule(dev, vm, nullptr);
    vkDestroyShaderModule(dev, fm, nullptr);
    VK(vkResetDescriptorPool(dev, dpool, 0));
}

/// The renderer's fill of a size (vk_effects.cpp fx_output_run's size4)
void size4(float* to, uint32_t w, uint32_t h) {
    to[0] = (float)w, to[1] = (float)h, to[2] = 1.0f / (float)w, to[3] = 1.0f / (float)h;
}

/// A deterministic picture of w x h, RGBA8: gradients, colour bars, a fine checker, saturated corners, grey steps
std::vector<uint32_t> picture(uint32_t w, uint32_t h, uint32_t seed) {
    std::vector<uint32_t> px((size_t)w * h);
    uint32_t r = seed * 2654435761u + 1;
    for (uint32_t y = 0; y < h; y++)
        for (uint32_t x = 0; x < w; x++) {
            uint32_t c[3];
            const uint32_t band = y * 6 / h;
            r = r * 1664525u + 1013904223u;
            if (band == 0) c[0] = x * 255 / std::max(1u, w - 1), c[1] = y * 255 / std::max(1u, h - 1), c[2] = 128;
            else if (band == 1) { const uint32_t bar = x * 8 / w; c[0] = bar & 1 ? 255 : 0, c[1] = bar & 2 ? 255 : 0, c[2] = bar & 4 ? 255 : 0; }
            else if (band == 2) c[0] = c[1] = c[2] = (x + y) & 1 ? 230 : 20;
            else if (band == 3) c[0] = r >> 24, c[1] = r >> 16 & 255, c[2] = r >> 8 & 255;
            else if (band == 4) c[0] = c[1] = c[2] = (x * 16 / w) * 17;
            else c[0] = 255 - x * 255 / std::max(1u, w - 1), c[1] = (x * 7 + y * 3) & 255, c[2] = x * 255 / std::max(1u, w - 1);
            px[(size_t)y * w + x] = c[0] | c[1] << 8 | c[2] << 16 | 0xFFu << 24;
        }
    return px;
}

/// The same as 10-bit codes (A2B10G10R10): the game's own HDR10 picture, PQ codes
std::vector<uint32_t> picture10(uint32_t w, uint32_t h) {
    std::vector<uint32_t> px = picture(w, h, 7);
    for (uint32_t& p : px) {
        const uint32_t r = (p & 255) * 4 + 1, g = (p >> 8 & 255) * 4 + 2, b = (p >> 16 & 255) * 4 + 3;
        p = std::min(r, 1023u) | std::min(g, 1023u) << 10 | std::min(b, 1023u) << 20 | 3u << 30;
    }
    return px;
}

struct Diff {
    uint32_t max = 0;
    size_t differ = 0, n = 0;
};

Diff compare8(const std::vector<uint32_t>& a, const std::vector<uint32_t>& b) {
    CHECK(a.size() == b.size());
    Diff d;
    for (size_t i = 0; i < a.size(); i++) {
        bool any = false;
        for (int c = 0; c < 3; c++) {
            const int x = (int)(a[i] >> (8 * c) & 255), y = (int)(b[i] >> (8 * c) & 255);
            d.max = std::max(d.max, (uint32_t)std::abs(x - y));
            any |= x != y;
        }
        d.differ += any, d.n++;
    }
    return d;
}

Diff compare10(const std::vector<uint32_t>& a, const std::vector<uint32_t>& b, uint32_t w = 0) {
    CHECK(a.size() == b.size());
    Diff d;
    int said = 0;
    for (size_t i = 0; i < a.size(); i++) {
        bool any = false;
        uint32_t most = 0;
        for (int c = 0; c < 3; c++) {
            const int x = (int)(a[i] >> (10 * c) & 1023), y = (int)(b[i] >> (10 * c) & 1023);
            most = std::max(most, (uint32_t)std::abs(x - y));
            any |= x != y;
        }
        d.max = std::max(d.max, most);
        // (the first pixels off by more than a code, where they are and what each side wrote: what a failure needs)
        if (most > 1 && w && said < 6) {
            said++;
            std::printf("  at %zu,%zu old %u %u %u new %u %u %u\n", i % w, i / w, a[i] & 1023, a[i] >> 10 & 1023,
                        a[i] >> 20 & 1023, b[i] & 1023, b[i] >> 10 & 1023, b[i] >> 20 & 1023);
        }
        d.differ += any, d.n++;
    }
    return d;
}

int failures = 0;
void report(const char* what, const Diff& d, uint32_t allowed) {
    const bool ok = d.max <= allowed;
    std::printf("%s %s: %zu of %zu pixels differ, by at most %u (allowed %u)\n", ok ? "PASS" : "FAIL", what, d.differ, d.n,
                d.max, allowed);
    failures += !ok;
}

VkSampler nearest_black, linear_black, linear_clamp, scale_linear;

/// The CRT filter: the renderer's old pass (record_crt: crt_downsample.comp, then the filter's compute shader, RGBA8 images)
/// and the mod's output effect (downsample.glsl into its RGBA8 raster, the filter's fragment pass at the output's size)
void crt_case(uint32_t sw, uint32_t sh, uint32_t dw, uint32_t dh, int lines, int mode) {
    const uint32_t want[] = {240, 480, 720};
    const uint32_t rh = std::min(want[lines], std::max(1u, dh / 2));
    const uint32_t rw = std::max(1u, (uint32_t)(((uint64_t)dw * rh + dh / 2) / dh));
    Image src = image(sw, sh, VK_FORMAT_R8G8B8A8_UNORM);
    upload(src, picture(sw, sh, (uint32_t)(sw + lines * 7 + mode)));
    const char* names[] = {"", "lottes", "lottes", "hyllian", "zfast"};
    const VkSampler filter_sampler = mode == 4 ? linear_black : nearest_black;
    // (old)
    Image raster = image(rw, rh, VK_FORMAT_R8G8B8A8_UNORM), out = image(dw, dh, VK_FORMAT_R8G8B8A8_UNORM);
    compute("old_crt_downsample.spv", {{&src, nearest_black}, {&raster, VK_NULL_HANDLE}}, nullptr, 0, rw, rh);
    struct { float source[4], output[4]; uint32_t style; } pc{};
    size4(pc.source, rw, rh), size4(pc.output, dw, dh), pc.style = (uint32_t)mode;
    compute(std::string("old_crt_") + names[mode] + ".spv", {{&raster, filter_sampler}, {&out, VK_NULL_HANDLE}}, &pc, 36, dw, dh);
    const std::vector<uint32_t> old_px = download(out);
    // (new: the output effect's two passes, the renderer's fills)
    Image raster2 = image(rw, rh, VK_FORMAT_R8G8B8A8_UNORM), out2 = image(dw, dh, VK_FORMAT_R8G8B8A8_UNORM);
    float ds[4];
    size4(ds, rw, rh);
    fragment("fx_vert.spv", "new_downsample.spv", {{&src, linear_clamp}}, ds, 16, raster2);
    struct { float source[4], output[4]; float style; } np{};
    size4(np.source, rw, rh), size4(np.output, dw, dh), np.style = (float)mode;
    fragment("fx_vert.spv", std::string("new_") + names[mode] + ".spv", {{&raster2, filter_sampler}}, &np, 36, out2);
    char what[160];
    std::snprintf(what, sizeof what, "CRT %s style %d, %u lines, %ux%u picture to %ux%u (raster %ux%u)", names[mode], mode,
                  want[lines], sw, sh, dw, dh, rw, rh);
    report((std::string(what) + ", the raster").c_str(), compare8(download(raster), download(raster2)), 1);
    report(what, compare8(old_px, download(out2)), 1);
    drop(src), drop(raster), drop(out), drop(raster2), drop(out2);
}

/// Colour vision on the SDR picture: the renderer's old present pass (clear.vert, colour_vision.frag into the window's
/// RGBA8 image) and the mod's output effect (correct.glsl, hdr 0)
void cv_sdr_case(uint32_t sw, uint32_t sh, uint32_t dw, uint32_t dh, int mode) {
    Image src = image(sw, sh, VK_FORMAT_R8G8B8A8_UNORM);
    upload(src, picture(sw, sh, 11u + (uint32_t)mode));
    Image a = image(dw, dh, VK_FORMAT_R8G8B8A8_UNORM), b = image(dw, dh, VK_FORMAT_R8G8B8A8_UNORM);
    struct { float uv[4], rect[4]; int mode, source_linear, target_srgb; } old{};
    old.uv[2] = old.uv[3] = 1.0f, old.rect[2] = 1.0f / (float)dw, old.rect[3] = 1.0f / (float)dh, old.mode = mode;
    fragment("clear_vert.spv", "old_cv.spv", {{&src, linear_clamp}}, &old, 44, a);
    struct { float output[4]; float hdr, mode; } np{};
    size4(np.output, dw, dh), np.hdr = 0.0f, np.mode = (float)mode;
    fragment("fx_vert.spv", "new_cv.spv", {{&src, linear_clamp}}, &np, 24, b);
    char what[120];
    std::snprintf(what, sizeof what, "colour vision mode %d, SDR, %ux%u picture to %ux%u", mode, sw, sh, dw, dh);
    report(what, compare8(download(a), download(b)), 1);
    drop(src), drop(a), drop(b);
}

/// Colour vision in HDR: the renderer's old HDR pass with the correction fused in (hdr_encode.comp) and the new nits stage
/// (hdr_encode.comp's HDR_NITS variant, the mod's correct.glsl with hdr 1 into RGBA16F, hdr_pq.comp), Expanded or Native
void cv_hdr_case(bool native, float contrast, int mode) {
    const uint32_t w = 640, h = 360;
    Image src = image(w, h, native ? VK_FORMAT_A2B10G10R10_UNORM_PACK32 : VK_FORMAT_R8G8B8A8_UNORM);
    upload(src, native ? picture10(w, h) : picture(w, h, 23u + (uint32_t)mode));
    struct { float uv[4]; float white, peak, knee, mode, contrast, exposure, colour_vision, pad1; } pc{
        {0, 0, 1, 1}, 200.0f, 1000.0f, 0.6f, native ? 1.0f : 0.0f, contrast, 1.0f, (float)mode, 0.0f};
    Image a = image(w, h, VK_FORMAT_A2B10G10R10_UNORM_PACK32);
    compute("old_hdr.spv", {{&src, scale_linear}, {&a, VK_NULL_HANDLE}}, &pc, 48, w, h);
    // (the colour vision mod asks for its nits in full floats, nitsFormat: the HDR pass's HDR_NITS32 variant and RGBA32F
    // images, as on a GPU that is not small)
    Image nits = image(w, h, VK_FORMAT_R32G32B32A32_SFLOAT), fixed = image(w, h, VK_FORMAT_R32G32B32A32_SFLOAT);
    Image b = image(w, h, VK_FORMAT_A2B10G10R10_UNORM_PACK32);
    pc.colour_vision = 0.0f;   // (pad0 now)
    compute("hdr_nits32.spv", {{&src, scale_linear}, {&nits, VK_NULL_HANDLE}}, &pc, 48, w, h);
    struct { float output[4]; float hdr, mode; } np{};
    size4(np.output, w, h), np.hdr = 1.0f, np.mode = (float)mode;
    fragment("fx_vert.spv", "new_cv.spv", {{&nits, linear_clamp}}, &np, 24, fixed);
    compute("hdr_pq.spv", {{&fixed, scale_linear}, {&b, VK_NULL_HANDLE}}, nullptr, 0, w, h);
    char what[120];
    std::snprintf(what, sizeof what, "colour vision mode %d, %s HDR, contrast %.2f (10-bit PQ codes)", mode,
                  native ? "Native" : "Expanded", contrast);
    report(what, compare10(download(a), download(b), w), mode || !native ? 1 : 2);
    drop(src), drop(a), drop(nits), drop(fixed), drop(b);
}

void setup(const char* want) {
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.apiVersion = VK_API_VERSION_1_3;
    VkInstanceCreateInfo ic{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ic.pApplicationInfo = &app;
    if (vkCreateInstance(&ic, nullptr, &inst) != VK_SUCCESS) {
        std::puts("UNAVAILABLE: no Vulkan instance");
        std::exit(77);
    }
    uint32_t n = 0;
    vkEnumeratePhysicalDevices(inst, &n, nullptr);
    std::vector<VkPhysicalDevice> all(n);
    vkEnumeratePhysicalDevices(inst, &n, all.data());
    phys = VK_NULL_HANDLE;
    for (VkPhysicalDevice p : all) {
        VkPhysicalDeviceProperties pr;
        vkGetPhysicalDeviceProperties(p, &pr);
        std::string name = pr.deviceName, lower = name, w = want ? want : "";
        std::transform(lower.begin(), lower.end(), lower.begin(), ::tolower);
        std::transform(w.begin(), w.end(), w.begin(), ::tolower);
        if (pr.apiVersion < VK_API_VERSION_1_3 || (want && lower.find(w) == std::string::npos)) continue;
        phys = p;
        std::printf("deviceName = %s\n", pr.deviceName);
        break;
    }
    if (!phys) {
        std::puts("UNAVAILABLE: no Vulkan 1.3 device (by that name)");
        std::exit(77);
    }
    uint32_t qn = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &qn, nullptr);
    std::vector<VkQueueFamilyProperties> qf(qn);
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &qn, qf.data());
    family = 0;
    while (family < qn && !(qf[family].queueFlags & VK_QUEUE_GRAPHICS_BIT && qf[family].queueFlags & VK_QUEUE_COMPUTE_BIT)) family++;
    CHECK(family < qn);
    const float prio = 1.0f;
    VkDeviceQueueCreateInfo qi{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    qi.queueFamilyIndex = family, qi.queueCount = 1, qi.pQueuePriorities = &prio;
    VkPhysicalDeviceVulkan13Features f13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    f13.dynamicRendering = VK_TRUE;
    VkPhysicalDeviceFeatures2 f2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    f2.pNext = &f13;
    f2.features.shaderStorageImageExtendedFormats = VK_TRUE;
    VkDeviceCreateInfo dc{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    dc.pNext = &f2, dc.queueCreateInfoCount = 1, dc.pQueueCreateInfos = &qi;
    VK(vkCreateDevice(phys, &dc, nullptr, &dev));
    vkGetDeviceQueue(dev, family, 0, &queue);
    VkCommandPoolCreateInfo pc{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    pc.queueFamilyIndex = family, pc.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    VK(vkCreateCommandPool(dev, &pc, nullptr, &pool));
    const VkDescriptorPoolSize sizes[2] = {{VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 16}, {VK_DESCRIPTOR_TYPE_STORAGE_IMAGE, 16}};
    VkDescriptorPoolCreateInfo dp{VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
    dp.maxSets = 4, dp.poolSizeCount = 2, dp.pPoolSizes = sizes;
    VK(vkCreateDescriptorPool(dev, &dp, nullptr, &dpool));
    // (the old CRT's samplers: opaque black outside, LOD 0; the effects' black-edge ones are the same; the old present pass's
    // and the effects' clamped linear one; the window scaling's, which the HDR pass samples with)
    nearest_black = sampler(VK_FILTER_NEAREST, VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER, 0.0f);
    linear_black = sampler(VK_FILTER_LINEAR, VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_BORDER, 0.0f);
    linear_clamp = sampler(VK_FILTER_LINEAR, VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, 0.0f);
    scale_linear = sampler(VK_FILTER_LINEAR, VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, 0.25f);
}

} // namespace

int main(int argc, char** argv) {
    CHECK(argc >= 2);
    dir = argv[1];
    const char* device = argc >= 4 && !std::strcmp(argv[2], "--device") ? argv[3] : nullptr;
    setup(device);
    for (int mode = 1; mode <= 4; mode++)
        for (int lines = 0; lines < 3; lines++) {
            crt_case(1280, 720, 1280, 720, lines, mode);
            crt_case(1920, 1080, 1920, 1080, lines, mode);
        }
    crt_case(2048, 1152, 1600, 900, 1, 2);   // (a picture larger than the window, as the scale pass's)
    crt_case(640, 360, 3840, 2160, 2, 3);    // (one smaller than the raster)
    // (mode 0: no correction, the nits stage's round trip alone; Native's old pass wrote its codes as they were, so its
    // new one is a decode and an encode through RGBA16F: two codes allowed)
    cv_hdr_case(false, 1.0f, 0);
    cv_hdr_case(false, 1.5f, 0);
    cv_hdr_case(true, 1.0f, 0);
    for (int mode = 1; mode <= 3; mode++) {
        cv_sdr_case(1280, 720, 1280, 720, mode);
        cv_sdr_case(1600, 900, 1280, 720, mode);
        cv_hdr_case(false, 1.0f, mode);
        cv_hdr_case(false, 1.5f, mode);
        cv_hdr_case(true, 1.0f, mode);
    }
    if (failures) {
        std::printf("FAIL: %d cases differ past their allowance\n", failures);
        return 1;
    }
    std::puts("PASS: the CRT and colour-vision output effects draw what the renderer's old passes drew");
    return 0;
}
