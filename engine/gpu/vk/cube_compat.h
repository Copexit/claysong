// Whether a 2D image is made cube compatible (vk_texture.cpp, where a guest texture's image is made).
//
// A square 2D image of six layers or more is, so a draw can view it, or six of its layers, as a cube. AMD's Windows driver on
// GCN sampled one kind wrong with the bit set, as coloured speckles and missing foliage (HillVillage's trees, Forest Village on an
// RX 580 2048SP; issues 717 and 2520): an ordinary BC-compressed 2D array whose layer count is not a multiple of six, which is
// no stack of cubes (a material's three 128 x 128 arrays of 88 layers: BC3, BC5, BC4). There, and only there
// (device_policy.h bc_array_no_cube), such an image is made without the bit: nothing is wrong on the other drivers, and a cube
// view of the first six layers of one, which they allow, would be refused. An image made without the bit has no cube view:
// vk_texture.cpp's view lookup refuses one, and logs it.
#pragma once

#include <cstdint>

namespace cube_compat {

/// shape: a 2D image of 6 layers or more, square, one sample. no_cube_arrays: the driver's rule (bc_array_no_cube).
/// array_target: the guest made it as a 2D array (not as a cube or a cube array). block_compressed: BC1 to BC7.
constexpr bool compatible(bool shape, bool no_cube_arrays, bool array_target, bool block_compressed, uint32_t layers) {
    if (!shape) return false;
    return !(no_cube_arrays && array_target && block_compressed && layers % 6 != 0);
}

}  // namespace cube_compat
