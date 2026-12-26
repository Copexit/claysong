// (claysong) The mods' world layer's models as the game side lists them (game/game.h game_world_models: each a mod's glTF
// mesh at a transform, tinted) made the renderer's own: each mesh copied once by its id, checked (every index below its
// vertices, every part's triangles inside its indices, every texture's pixels its size: nothing the GPU reads is out of
// range, whatever the list says), and kept in the Store while a list names it; each model an Instance naming its mesh.
// The game side's list is valid only until its generation has changed twice and the renderer draws what it took a frame
// or more later, so everything is copied. No Vulkan: gpu/vk/vk_world_layer.cpp makes a list once a present when the
// generation moved (its meshes' copies let go once uploaded), and tests/world_models_test.cpp (tests/test_gfx_world.py)
// runs it.
#pragma once

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <iterator>
#include <unordered_map>
#include <vector>

#include "../../game/game.h"
#include "world_list.h"

namespace world_models {

// The renderer's caps, past which a mesh or a model is left out (the game side's are lower: 200,000 triangles and 2,000
// shapes a mod)
constexpr uint32_t kVertices = 1u << 21;       // a mesh's vertices
constexpr uint32_t kIndices = 3u * 400000u;    // a mesh's indices
constexpr uint32_t kParts = 4096;              // a mesh's parts
constexpr uint32_t kTextures = 64;             // a mesh's textures
constexpr uint32_t kSide = 4096;               // a texture's side
constexpr uint32_t kModels = 16384;            // models a list
constexpr uint64_t kTriangles = 4000000;       // triangles a list draws, every model together
constexpr int kFloats = 8;                     // a vertex: position, normal, uv

struct Part {
    uint32_t first = 0, count = 0;
    float color[4]{};
    int32_t texture = -1;
    uint32_t alpha = GAME_MODEL_OPAQUE;
    float cutoff = 0.5f;
};
struct Texture {
    uint32_t w = 0, h = 0;
    std::vector<uint8_t> rgba;
};
/// A mesh as the renderer keeps it: its copy (let go by the renderer once uploaded: `uploaded`), its counts
struct Mesh {
    uint32_t vertex_count = 0, index_count = 0;
    std::vector<float> vertices;
    std::vector<uint32_t> indices;
    std::vector<Part> parts;
    std::vector<Texture> textures;
    bool uploaded = false;   // (the renderer's: its copies let go)
    bool bad = false;        // (refused by bad_mesh: kept by its id so it is not checked again, never drawn)
    bool named = false;      // (by the list being made)
};
/// The meshes the lists name, by the game side's id, kept from one list to the next (copied once)
struct Store {
    std::unordered_map<uint64_t, Mesh> meshes;
};
/// One model to draw: its mesh's id, where, its tint, its occlusion and distances (as world_list.h's primitives')
struct Instance {
    uint64_t mesh = 0;
    float transform[12]{};
    uint32_t color = 0xFFFFFFFFu;
    uint8_t occlude = MKWVK_WORLD_OCCLUDE_HIDE;
    float far_m = 0, fade_m = 0;
};
/// One list the renderer holds
struct List {
    std::vector<Instance> items;
    uint64_t triangles = 0;
    uint32_t models = 0, dropped = 0;   // (the models listed; those left out: a bad mesh or number, past the caps)
};

/// Why a mesh of the game side's cannot be drawn, or nullptr
inline const char* bad_mesh(const GameModelMesh& m) {
    if (!m.id || !m.vertices || !m.indices || !m.vertex_count || !m.index_count || m.index_count % 3) return "empty";
    if (m.vertex_count > kVertices || m.index_count > kIndices || m.part_count > kParts || m.texture_count > kTextures)
        return "over the renderer's caps";
    if ((m.part_count && !m.parts) || (m.texture_count && !m.textures)) return "no parts or textures where it says";
    for (uint32_t i = 0; i < m.index_count; i++)
        if (m.indices[i] >= m.vertex_count) return "an index past its vertices";
    for (uint32_t i = 0; i < m.part_count; i++) {
        const GameModelPart& p = m.parts[i];
        if (p.first % 3 || p.count % 3 || p.first > m.index_count || p.count > m.index_count - p.first)
            return "a part past its indices";
        if (p.texture >= 0 && (uint32_t)p.texture >= m.texture_count) return "a part's texture past its textures";
    }
    for (uint32_t i = 0; i < m.texture_count; i++) {
        const GameModelTexture& t = m.textures[i];
        if (!t.rgba || !t.width || !t.height || t.width > kSide || t.height > kSide) return "a texture of no size or too large";
    }
    for (uint64_t i = 0; i < (uint64_t)m.vertex_count * kFloats; i++)
        if (!std::isfinite(m.vertices[i])) return "a vertex that is not a finite number";
    return nullptr;
}

/// The mesh copied
inline Mesh copy(const GameModelMesh& m) {
    Mesh out;
    out.vertex_count = m.vertex_count, out.index_count = m.index_count;
    out.vertices.assign(m.vertices, m.vertices + (size_t)m.vertex_count * kFloats);
    out.indices.assign(m.indices, m.indices + m.index_count);
    for (uint32_t i = 0; i < m.part_count; i++) {
        const GameModelPart& p = m.parts[i];
        Part q;
        q.first = p.first, q.count = p.count, q.texture = p.texture;
        q.alpha = p.alpha <= (uint32_t)GAME_MODEL_BLEND ? p.alpha : (uint32_t)GAME_MODEL_OPAQUE;
        q.cutoff = std::isfinite(p.cutoff) ? p.cutoff : 0.5f;
        for (int k = 0; k < 4; k++) q.color[k] = std::isfinite(p.color[k]) ? std::fmin(std::fmax(p.color[k], 0.0f), 1.0f) : 1.0f;
        if (q.count) out.parts.push_back(q);
    }
    for (uint32_t i = 0; i < m.texture_count; i++) {
        const GameModelTexture& t = m.textures[i];
        Texture x;
        x.w = t.width, x.h = t.height;
        x.rgba.assign(t.rgba, t.rgba + (size_t)t.width * t.height * 4);
        out.textures.push_back(std::move(x));
    }
    return out;
}

/// The triangles a mesh draws: its parts' together
inline uint64_t triangles_of(const Mesh& m) {
    uint64_t n = 0;
    for (const Part& p : m.parts) n += p.count / 3;
    return n;
}

/// The game side's list `g` (null: none) as the renderer's, into `out`; the meshes it names taken into `store` (copied
/// the first time, a bad one never: its models left out), those it no longer names let go
inline void make(const GameWorldModelList* g, Store& store, List& out) {
    out.items.clear();
    out.triangles = 0, out.models = 0, out.dropped = 0;
    for (auto& [id, m] : store.meshes) m.named = false;
    for (uint32_t i = 0; g && g->models && i < g->count; i++) {
        const GameWorldModel& d = g->models[i];
        out.models++;
        bool ok = d.mesh != nullptr && out.items.size() < (size_t)kModels;
        for (int k = 0; ok && k < 12; k++) ok = std::isfinite(d.transform[k]) && std::fabs(d.transform[k]) <= 4.0 * MKWVK_WORLD_FAR_ORIGIN;
        Mesh* mesh = nullptr;
        if (ok) {
            auto it = store.meshes.find(d.mesh->id);
            if (it == store.meshes.end()) {   // (new: checked, then copied once; a bad one kept as bad)
                Mesh bad;
                bad.bad = true;
                it = store.meshes.emplace(d.mesh->id, bad_mesh(*d.mesh) ? std::move(bad) : copy(*d.mesh)).first;
            }
            it->second.named = true;
            ok = !it->second.bad;
            if (ok) mesh = &it->second;
        }
        const uint64_t tris = mesh ? triangles_of(*mesh) : 0;
        if (!ok || out.triangles + tris > kTriangles) {
            out.dropped++;
            continue;
        }
        out.triangles += tris;
        Instance in;
        in.mesh = d.mesh->id;
        std::memcpy(in.transform, d.transform, sizeof in.transform);
        in.color = world_list::rgba8(d.color);
        in.occlude = d.occlude <= MKWVK_WORLD_OCCLUDE_NONE ? (uint8_t)d.occlude : (uint8_t)MKWVK_WORLD_OCCLUDE_HIDE;
        in.far_m = d.max_distance > 0.0f && std::isfinite(d.max_distance) ? d.max_distance : (float)(4.0 * MKWVK_WORLD_FAR_ORIGIN);
        in.fade_m = d.fade >= 0.0f && std::isfinite(d.fade) ? std::fmin(d.fade, in.far_m) : in.far_m * 0.2f;
        out.items.push_back(in);
    }
    for (auto it = store.meshes.begin(); it != store.meshes.end();)   // (those no list names any more: let go)
        it = it->second.named ? std::next(it) : store.meshes.erase(it);
}

}  // namespace world_models
