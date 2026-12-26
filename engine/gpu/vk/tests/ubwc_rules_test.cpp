// Game-free check of ubwc_rules.h against the shipped Turnip's rules for the Adreno 750.
// g++ -std=c++17 -I gpu/vk gpu/vk/tests/ubwc_rules_test.cpp -o /tmp/ubwc_rules_test && /tmp/ubwc_rules_test
#include <cstdio>
#include <cstring>

#include "../ubwc_rules.h"

static int failures = 0;
static void expect(const char* name, const VkImageCreateInfo& ci, const char* want_prefix) {
    const char* got = ubwc_rules::why_not(ci);
    const bool ok = want_prefix ? got && !std::strncmp(got, want_prefix, std::strlen(want_prefix)) : !got;
    if (ok) return;
    std::fprintf(stderr, "%s: got %s, wanted %s\n", name, got ? got : "eligible", want_prefix ? want_prefix : "eligible");
    failures++;
}

int main() {
    VkImageCreateInfo rt{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    rt.imageType = VK_IMAGE_TYPE_2D, rt.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32, rt.extent = {982, 844, 1};
    rt.mipLevels = rt.arrayLayers = 1, rt.samples = VK_SAMPLE_COUNT_1_BIT, rt.tiling = VK_IMAGE_TILING_OPTIMAL;
    rt.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT;
    expect("plain RT with storage (a7xx: supports_uav_ubwc)", rt, nullptr);

    VkImageCreateInfo c = rt;
    c.flags = VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
    expect("mutable, no list", c, "MUTABLE without");
    const VkFormat e5[2] = {VK_FORMAT_B10G11R11_UFLOAT_PACK32, VK_FORMAT_E5B9G9R9_UFLOAT_PACK32};
    VkImageFormatListCreateInfo list{VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO};
    list.viewFormatCount = 2, list.pViewFormats = e5;
    c.pNext = &list;
    expect("mutable, list with E5B9G9R9 (the main RT)", c, "format list holds");
    const VkFormat u32[2] = {VK_FORMAT_B10G11R11_UFLOAT_PACK32, VK_FORMAT_R32_UINT};
    list.pViewFormats = u32;
    expect("mutable, list B10G11R11 + R32_UINT (all formats compatible)", c, nullptr);
    const VkFormat srgb[2] = {VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_R8G8B8A8_SRGB};
    c.format = VK_FORMAT_R8G8B8A8_UNORM, list.pViewFormats = srgb;
    expect("RGBA8 unorm/srgb list", c, nullptr);

    c = rt, c.format = VK_FORMAT_D32_SFLOAT, c.flags = VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT;
    expect("depth, mutable without list (depth skips the mutable rule)", c, nullptr);
    c = rt, c.format = VK_FORMAT_R8_UNORM, c.extent = {192, 192, 1};
    expect("R8 target", c, "8 bpp");
    c = rt, c.format = VK_FORMAT_ASTC_8x8_UNORM_BLOCK;
    expect("ASTC texture", c, "compressed");
    c = rt, c.format = VK_FORMAT_BC1_RGB_UNORM_BLOCK;
    expect("BC1 texture", c, "compressed");
    c = rt, c.tiling = VK_IMAGE_TILING_LINEAR;
    expect("linear", c, "linear");
    c = rt, c.extent = {8, 8, 1};
    expect("8x8", c, "under 16");
    c = rt, c.imageType = VK_IMAGE_TYPE_3D, c.mipLevels = 3;
    expect("3D with mips", c, "3D with mips");
    c = rt, c.format = VK_FORMAT_R16G16B16_SFLOAT;
    expect("3-component", c, "3-component");
    c = rt, c.format = VK_FORMAT_R16_SFLOAT;
    expect("R16F (16 bpp)", c, nullptr);
    c = rt, c.flags = VK_IMAGE_CREATE_SPARSE_BINDING_BIT | VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT;
    expect("sparse", c, "sparse");

    if (failures) return 1;
    std::puts("ubwc_rules_test: ok");
    return 0;
}
