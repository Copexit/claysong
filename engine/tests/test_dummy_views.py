"""Without nullDescriptor, a texture or storage image that does not resolve must get a dummy view, never VK_NULL_HANDLE
(VUID-VkWriteDescriptorSet-descriptorType-02997). Runs the real make_dummies against stubbed Vulkan calls."""
import argparse
import subprocess
import tempfile
from pathlib import Path

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]


def block(source, marker):
    start = source.index(marker)
    at = source.index('{', start) + 1
    depth = 1
    while depth:
        depth += (source[at] == '{') - (source[at] == '}')
        at += 1
    return source[start:at]


FIXTURE = r'''
#include <vulkan/vulkan.h>
#include <cstdio>
#include <atomic>
#include <initializer_list>
#include <vector>
#include <cstdlib>
typedef struct VmaAllocation_T* VmaAllocation;
struct { VkDevice device = (VkDevice)1; bool null_descriptor = false; VkPhysicalDevice physical = (VkPhysicalDevice)1; VkPhysicalDeviceFeatures features{}; } dev;
struct Texture { bool gpu_written = false; int levels = 1; bool depth = false; };
struct Dummies { Texture* tex[7]{}; VkImageView view[7]{}, depth_view[7]{}; } dummies;
thread_local VkCommandBuffer rec_cmd = VK_NULL_HANDLE;
static int images = 0, fail_image = -1, views = 0, cleared = 0, depth_clears = 0;
static bool fail_depth_images = false, fail_depth_1d_view = false;
static int depth_images = 0, depth_1d_images = 0;
static VkFormat last_depth_view = VK_FORMAT_UNDEFINED;
static bool support_depth = false, support_d32 = true, support_cube_depth = true;
bool create_image(const VkImageCreateInfo& info, VkImage& image, VmaAllocation& mem) {
    if (images++ == fail_image) return false;
    if (info.format != VK_FORMAT_R8G8B8A8_UNORM) {
        if (fail_depth_images) return false;
        ++depth_images;
        if (info.imageType == VK_IMAGE_TYPE_1D) ++depth_1d_images;
    }
    image = (VkImage)(uintptr_t)(0x100 + images), mem = (VmaAllocation)(uintptr_t)(0x200 + images);
    return true;
}
static int destroyed = 0;
void destroy_image(VkImage, VmaAllocation) { destroyed++; }
void logf(const char*, ...) {}
void vkCmdPipelineBarrier2(VkCommandBuffer, const VkDependencyInfo*) {}
void vkCmdClearColorImage(VkCommandBuffer, VkImage, VkImageLayout, const VkClearColorValue*, uint32_t, const VkImageSubresourceRange*) { cleared++; }
void vkGetPhysicalDeviceFormatProperties2(VkPhysicalDevice, VkFormat format, VkFormatProperties2* props) {
    auto* features = static_cast<VkFormatProperties3*>(props->pNext);
    if (support_depth && (format == VK_FORMAT_D16_UNORM || (format == VK_FORMAT_D32_SFLOAT && support_d32)))
        features->optimalTilingFeatures = VK_FORMAT_FEATURE_2_SAMPLED_IMAGE_DEPTH_COMPARISON_BIT |
                                          VK_FORMAT_FEATURE_2_SAMPLED_IMAGE_BIT |
                                          VK_FORMAT_FEATURE_2_TRANSFER_DST_BIT;
}
VkResult vkGetPhysicalDeviceImageFormatProperties(VkPhysicalDevice, VkFormat, VkImageType,
                          VkImageTiling, VkImageUsageFlags, VkImageCreateFlags flags, VkImageFormatProperties* out) {
    if (!support_cube_depth && (flags & VK_IMAGE_CREATE_CUBE_COMPATIBLE_BIT)) return VK_ERROR_FORMAT_NOT_SUPPORTED;
    out->maxArrayLayers = 6;
    return VK_SUCCESS;
}
void vkCmdClearDepthStencilImage(VkCommandBuffer, VkImage, VkImageLayout, const VkClearDepthStencilValue* clear,
                                 uint32_t, const VkImageSubresourceRange* range) {
    if (clear->depth == 0.0f && range->aspectMask == VK_IMAGE_ASPECT_DEPTH_BIT) depth_clears++;
}
VkResult vkCreateImageView(VkDevice, const VkImageViewCreateInfo* info, const VkAllocationCallbacks*, VkImageView* v) {
    if (info->subresourceRange.aspectMask == VK_IMAGE_ASPECT_DEPTH_BIT) {
        if (fail_depth_1d_view && info->viewType == VK_IMAGE_VIEW_TYPE_1D) return VK_ERROR_OUT_OF_HOST_MEMORY;
        last_depth_view = info->format;
    }
    *v = (VkImageView)(uintptr_t)(0x300 + ++views);
    return VK_SUCCESS;
}
/* DUMMIES */
enum class ViewUse { Sample };
static VkFormat last_view_format;
static Texture sampled;
static const VkImageView real_view = (VkImageView)0x701;
static const VkImageView comparison_dummy = (VkImageView)0x702;
static const VkImageView color_dummy = (VkImageView)0x703;
static VkImageView texture_view_of(uint32_t, VkImageViewType, ViewUse, VkFormat, Texture** tex) {
    *tex = &sampled;
    return real_view;
}
static bool is_depth_texture(const Texture* tex) { return tex && tex->depth; }
static VkSampler sampler_for(int, bool, bool) { return (VkSampler)0x704; }
struct Output {
    struct DepthSample { Texture* texture; size_t descriptor; };
    std::vector<VkDescriptorImageInfo> imgs;
    std::vector<DepthSample> depth_samples;
};
static std::vector<Texture*>& draw_sampled() {
    static std::vector<Texture*> textures;
    return textures;
}
static VkDescriptorImageInfo descriptor(bool table, bool compare, VkFormat format) {
    const bool is_table = table;
    const auto vt = VK_IMAGE_VIEW_TYPE_2D;
    const VkImageView dummy_view = compare ? comparison_dummy : color_dummy;
    Output out;
    auto* tm_sampled = &draw_sampled();
    const bool tm_defer = false;
    [[maybe_unused]] bool upload_defer_ok = false;
    bool have_prev = false;
    uint32_t prev_handle = 0;
    VkImageView prev_view = VK_NULL_HANDLE;
    Texture* prev_tex = nullptr;
    [[maybe_unused]] int st_dummy_textures = 0;
    const struct { bool is_depth; } d{compare};
    const struct { uint64_t key; } p{0};
    const struct { VkShaderStageFlagBits vk_stage; } st{VK_SHADER_STAGE_FRAGMENT_BIT};
    const uint32_t handle = 7, k = 0;
    last_view_format = format;
    sampled.depth = format == VK_FORMAT_D16_UNORM;
    if (!table) {
        /* ORDINARY_DESCRIPTOR */
    } else {
        /* TABLE_DESCRIPTOR */
    }
    return out.imgs.at(0);
}
static void require(bool ok, const char* what) { if (!ok) { std::fprintf(stderr, "FAIL: %s\n", what); std::exit(1); } }
int main(int argc, char** argv) {
    const char* c = argc > 1 ? argv[1] : "made";
    rec_cmd = (VkCommandBuffer)1;
    if (!std::strcmp(c, "made")) {
        dev.features.imageCubeArray = VK_TRUE;
        make_dummies();
        for (int v = 0; v < 7; v++) require(dummies.view[v] != VK_NULL_HANDLE, "every view type has a dummy view");
        require(images == 3 && cleared == 3, "three images made and cleared");
        make_dummies();
        require(images == 3, "made once");
    } else if (!std::strcmp(c, "depth") || !std::strcmp(c, "depth-d16")) {
        support_depth = true;
        support_d32 = !std::strcmp(c, "depth");
        dev.features.imageCubeArray = VK_TRUE;
        make_dummies();
        make_depth_dummies();
        require(dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D] != VK_NULL_HANDLE,
                "comparison binding needs a depth view when nullDescriptor is unavailable");
        require(dummies.depth_view[VK_IMAGE_VIEW_TYPE_CUBE_ARRAY] != VK_NULL_HANDLE,
                "comparison fallback preserves the cube-array view type");
        require(dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D] != dummies.view[VK_IMAGE_VIEW_TYPE_2D],
                "comparison fallback must not use the color view");
        require(dummies.depth_view[VK_IMAGE_VIEW_TYPE_1D] && dummies.depth_view[VK_IMAGE_VIEW_TYPE_1D_ARRAY],
                "1D comparison views use the 1D image");
        require(depth_1d_images == 1 && depth_clears == 2 && last_depth_view == (support_d32 ? VK_FORMAT_D32_SFLOAT : VK_FORMAT_D16_UNORM),
                "clear a supported depth format, falling back to D16");
    } else if (!std::strcmp(c, "depth-no-cube")) {
        support_depth = true;
        support_cube_depth = false;
        dev.features.imageCubeArray = VK_TRUE;
        make_depth_dummies();
        const auto plane = dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D];
        require(plane && dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D_ARRAY],
                "ordinary 2D comparison views work when cube depth is unsupported");
        require(!dummies.depth_view[VK_IMAGE_VIEW_TYPE_CUBE] && !dummies.depth_view[VK_IMAGE_VIEW_TYPE_CUBE_ARRAY],
                "unavailable cube depth views stay absent");
        make_depth_dummies();
        require(depth_images == 2 && depth_clears == 2 && dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D] == plane,
                "keep the successful 1D and ordinary 2D fallback resources");
    } else if (!std::strcmp(c, "depth-retry")) {
        support_depth = true;
        fail_depth_images = true;
        make_dummies();
        make_depth_dummies();
        require(!dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D], "first depth allocation fails");
        fail_depth_images = false;
        fail_depth_1d_view = true;
        make_depth_dummies();
        const auto two_d = dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D];
        const auto array = dummies.depth_view[VK_IMAGE_VIEW_TYPE_1D_ARRAY];
        require(two_d && array && !dummies.depth_view[VK_IMAGE_VIEW_TYPE_1D], "preserve views made before partial failure");
        require(depth_images == 2 && depth_clears == 2, "clear each depth image once");
        fail_depth_1d_view = false;
        make_depth_dummies();
        require(dummies.depth_view[VK_IMAGE_VIEW_TYPE_1D], "retry a failed view on the next recording");
        require(dummies.depth_view[VK_IMAGE_VIEW_TYPE_2D] == two_d &&
                dummies.depth_view[VK_IMAGE_VIEW_TYPE_1D_ARRAY] == array, "keep successful image views");
        require(depth_images == 2 && depth_clears == 2, "do not allocate or clear a successful depth image again");
    } else if (!std::strcmp(c, "comparison")) {
        support_depth = true;
        for (bool table : {false, true}) {
            const auto fallback = descriptor(table, true, VK_FORMAT_R32_SFLOAT);
            require(fallback.imageView == comparison_dummy && fallback.imageLayout == VK_IMAGE_LAYOUT_GENERAL,
                    table ? "table descriptor emits depth fallback" : "ordinary descriptor emits depth fallback");
            const auto real_depth = descriptor(table, true, VK_FORMAT_D16_UNORM);
            require(real_depth.imageView == real_view && real_depth.imageLayout == VK_IMAGE_LAYOUT_DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                    "a supported comparison descriptor keeps the Vulkan image and layout");
            require(descriptor(table, false, VK_FORMAT_R32_SFLOAT).imageView == real_view,
                    "a plain R32 sample keeps the real view");
        }
        Texture texture;
        for (bool table : {false, true}) {
            auto view = (VkImageView)1;
            auto* bound = &texture;
            guard_depth_comparison(view, bound, VK_FORMAT_R32_SFLOAT, false, table, 0, 0);
            require(view && bound, "a plain sample keeps the R32 view");
            guard_depth_comparison(view, bound, VK_FORMAT_D16_UNORM, true, table, 0, 0);
            require(view && bound, "a supported comparison keeps the actual depth view");
            guard_depth_comparison(view, bound, VK_FORMAT_R32_SFLOAT, true, table, 0, 0);
            require(!view && !bound, "an unsupported comparison drops the actual R32 view");
        }
    } else if (!std::strcmp(c, "no-cube-array")) {
        make_dummies();
        require(dummies.view[VK_IMAGE_VIEW_TYPE_CUBE_ARRAY] == VK_NULL_HANDLE, "no cube array view without imageCubeArray");
        require(dummies.view[VK_IMAGE_VIEW_TYPE_2D] != VK_NULL_HANDLE, "2D view made");
    } else if (!std::strcmp(c, "null-descriptor")) {
        dev.null_descriptor = true;
        make_dummies();
        require(images == 0 && dummies.view[1] == VK_NULL_HANDLE, "nothing made with nullDescriptor");
    } else if (!std::strcmp(c, "image-fails")) {
        fail_image = 1;
        make_dummies();
        require(destroyed == 1 && dummies.view[1] == VK_NULL_HANDLE, "the images made are given back");
    }
    return 0;
}
'''


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--source', type=Path, default=ROOT)
    p.add_argument('--headers', type=Path, required=True)
    p.add_argument('--cxx', default='g++')
    a = p.parse_args()
    draw = (a.source / 'gpu/vk/vk_draw.cpp').read_text(encoding='utf-8')
    # (a storage image that does not resolve gets the dummy view too, not VK_NULL_HANDLE)
    assert 'if (!view && !dev.null_descriptor) view = VK_NULL_HANDLE;' not in draw, 'storage image written as VK_NULL_HANDLE'
    fixture = FIXTURE.replace('#include <cstdlib>', '#include <cstdlib>\n#include <cstring>\n#include <cstdint>')
    assert '    make_depth_dummies();\n}' in block(draw, 'void draw_begin_recording(')
    fixture = fixture.replace('/* DUMMIES */', '\n'.join(block(draw, marker) +
        (';' if marker.startswith('struct') else '') for marker in (
        'VkFormatFeatureFlags2 depth_compare_features(', 'void guard_depth_comparison(', 'struct DepthDummyFamily ', 'void make_depth_family(', 'void make_depth_dummies(', 'void make_dummies(')))
    descriptors = block(draw, 'void build_descriptors(')
    ordinary_start = descriptors.index('const uint32_t pre_slot_ver = texture_slot_version')
    ordinary_start = descriptors.index('Texture* tex = nullptr;', ordinary_start)
    ordinary_end = descriptors.index('const uint64_t r_now', ordinary_start)
    table_start = descriptors.index('const bool prev_fp_dummy', ordinary_end)
    table_start = descriptors.index('Texture* tex = nullptr;', table_start)
    table_resolved = descriptors.index('// (the shader clamps its index', table_start)
    table_emit = descriptors.index('const bool depth_img = view && is_depth_texture(tex);', table_resolved)
    table_end = descriptors.index('if (tm_mode == 2 && !is_table)', table_emit)
    fixture = fixture.replace('/* ORDINARY_DESCRIPTOR */', descriptors[ordinary_start:ordinary_end])
    fixture = fixture.replace('/* TABLE_DESCRIPTOR */', descriptors[table_start:table_resolved] + descriptors[table_emit:table_end])
    with tempfile.TemporaryDirectory(prefix='dummy-views-') as tmp:
        cpp, exe = Path(tmp) / 'fixture.cpp', Path(tmp) / 'fixture.exe'
        cpp.write_text(fixture, encoding='utf-8')
        subprocess.run([a.cxx, '-std=c++20', '-O1', '-Wall', '-Wextra', '-Werror', '-Wno-missing-field-initializers',
                        '-Wno-unused-parameter', '-I' + str(a.headers), str(cpp), '-o', str(exe)], check=True)
        for case in ['depth', 'depth-d16', 'depth-no-cube', 'depth-retry', 'comparison', 'made', 'no-cube-array', 'null-descriptor', 'image-fails']:
            subprocess.run([str(exe), case], check=True, timeout=15)


if __name__ == '__main__':
    main()
