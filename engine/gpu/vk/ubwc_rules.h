// (RX_VK_UBWC_AUDIT) Why ClaysongTurnip on the test phone's Adreno 750 (a7xx gen3) makes an image without UBWC, from its create
// info alone. Mirrors the shipped driver (work/claysong-turnip/mesa-ship): tu_image.cc ubwc_possible() 325-432 and
// tu_image_init() 528-760, fdl/fd6_layout.c 128-161, a7xx props in common/freedreno_devices.py (a7xx_base 755 sets no
// has_8bpp_ubwc, so it is false; a7xx_gen3 855: ubwc_all_formats_compatible, supports_uav_ubwc, unorm/snorm compatible).
// nullptr = eligible. Not covered: per-level linear fallback of mips under 16 texels wide (fdl_level_linear), the separate
// stencil plane of D32_SFLOAT_S8_UINT, AHB/gralloc images. Tests: tests/ubwc_rules_test.cpp
#pragma once
#include <vulkan/vulkan.h>

namespace ubwc_rules {

inline bool compressed(VkFormat f) {
    return (f >= VK_FORMAT_BC1_RGB_UNORM_BLOCK && f <= VK_FORMAT_ASTC_12x12_SRGB_BLOCK) ||   // (BC, ETC2, EAC, ASTC)
           ((int)f >= 1000066000 && (int)f <= 1000066013) ||                                     // (ASTC HDR)
           ((int)f >= 1000054000 && (int)f <= 1000054007);                                       // (PVRTC)
}

// tu_image.cc:350-353 compressed, E5B9G9R9, S8_UINT; 363-366 8 bpp single-plane without has_8bpp_ubwc; 427 R64
inline const char* format_why(VkFormat f) {
    if (compressed(f)) return "compressed format (tu_image.cc:350)";
    if (f == VK_FORMAT_E5B9G9R9_UFLOAT_PACK32) return "E5B9G9R9 (tu_image.cc:351)";
    if (f == VK_FORMAT_S8_UINT) return "S8_UINT (tu_image.cc:352)";
    if (f == VK_FORMAT_R4G4_UNORM_PACK8 || (f >= VK_FORMAT_R8_UNORM && f <= VK_FORMAT_R8_SRGB) || f == (VkFormat)1000470001 /*A8_UNORM*/)
        return "8 bpp, no has_8bpp_ubwc on a7xx (tu_image.cc:363)";
    if (f == VK_FORMAT_R64_UINT || f == VK_FORMAT_R64_SINT) return "R64 (tu_image.cc:427)";
    // fd6_layout.c:129: 3-component formats (cpp not a power of two)
    if ((f >= VK_FORMAT_R8G8B8_UNORM && f <= VK_FORMAT_B8G8R8_SRGB) ||
        (f >= VK_FORMAT_R16G16B16_UNORM && f <= VK_FORMAT_R16G16B16_SFLOAT) ||
        (f >= VK_FORMAT_R32G32B32_UINT && f <= VK_FORMAT_R32G32B32_SFLOAT) ||
        (f >= VK_FORMAT_R64G64B64_UINT && f <= VK_FORMAT_R64G64B64_SFLOAT))
        return "3-component format (fd6_layout.c:129)";
    return nullptr;
}

inline bool depth_or_stencil(VkFormat f) { return f >= VK_FORMAT_D16_UNORM && f <= VK_FORMAT_D32_SFLOAT_S8_UINT; }

inline const char* why_not(const VkImageCreateInfo& ci) {
    if (ci.tiling == VK_IMAGE_TILING_LINEAR) return "linear tiling (tu_image.cc:547)";
    if (ci.imageType == VK_IMAGE_TYPE_1D) return "1D image (tu_image.cc:557)";
    if (ci.flags & VK_IMAGE_CREATE_SPARSE_RESIDENCY_BIT) return "sparse residency (tu_image.cc:344)";
    if (ci.usage & 0x00400000u) return "host transfer usage (tu_image.cc:401)";
    if (const char* w = format_why(ci.format)) return w;
    if (ci.imageType == VK_IMAGE_TYPE_3D && ci.mipLevels > 1) return "3D with mips (tu_image.cc:368)";
    if (ci.extent.width < 16 && !compressed(ci.format)) return "under 16 texels wide (fd6_layout.c:155)";
    // tu_image.cc:604-663: a mutable colour image keeps UBWC only with a format list whose every format can have it
    // (a7xx gen3: ubwc_all_formats_compatible, so the formats need not share a compat class)
    if ((ci.flags & VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT) && !depth_or_stencil(ci.format)) {
        const VkImageFormatListCreateInfo* list = nullptr;
        for (auto* p = (const VkBaseInStructure*)ci.pNext; p; p = p->pNext)
            if (p->sType == VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO) list = (const VkImageFormatListCreateInfo*)p;
        if (!list || !list->viewFormatCount) return "MUTABLE without a format list (tu_image.cc:500)";
        if (list->viewFormatCount > 1)
            for (uint32_t i = 0; i < list->viewFormatCount; i++)
                if (format_why(list->pViewFormats[i])) return "format list holds a non-UBWC format (tu_image.cc:512)";
    }
    return nullptr;
}

}  // namespace ubwc_rules
