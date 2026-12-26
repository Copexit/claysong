// The exact clip cull of a fallback triangle (RX_VK_W112_MESH_CLIP_CULL, live RX_VK_MESH_CLIP_CULL). emit_spirv_mesh.cpp
// EmitTriangleClipCullTest emits these same comparisons (FOrd: a NaN never culls); tests/mesh_clip_cull_test.cpp checks
// this one against a sampled clip volume.
//
// Why it is exact: Vulkan clips a triangle in homogeneous space to -w <= x <= w, -w <= y <= w (and z, left out here:
// depth clamp may be on, and the z range differs between conventions). The triangle there is the set of convex
// combinations of its three vertices. If all three are strictly outside the same half-space (x < -w, x > w, y < -w or
// y > w), every combination is too, whatever the signs of w, so no point of it survives clipping. If all three have
// w <= 0, every combination has w <= 0, and the only points with |x|, |y| <= w are w = x = y = 0: no area. The viewport's
// y flip (negative height) and its rectangle come after clipping and are symmetric in these planes; on-plane vertices
// (x == -w) are inside and never cull.
#pragma once

namespace Shader::Backend::SPIRV::MeshClipCull {

/// p[i] = {x, y, z, w} of vertex i in clip space, as the fallback's records hold it (before any depth conversion).
inline bool Outside(const float (&p)[3][4]) {
    const auto all = [&](auto f) { return f(p[0]) && f(p[1]) && f(p[2]); };
    return all([](const float (&v)[4]) { return v[3] <= 0.0f; }) ||
           all([](const float (&v)[4]) { return v[0] < -v[3]; }) ||
           all([](const float (&v)[4]) { return v[0] > v[3]; }) ||
           all([](const float (&v)[4]) { return v[1] < -v[3]; }) ||
           all([](const float (&v)[4]) { return v[1] > v[3]; });
}

} // namespace Shader::Backend::SPIRV::MeshClipCull
