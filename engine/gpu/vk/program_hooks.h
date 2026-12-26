// (claysong) The mods' program hooks (game/game.h's GameProgramHookList, MkwVkHost version 72, HISTORY 73; gfx.programs on the game
// side), taken into the renderer's own copy and matched against the draws. Game-free and Vulkan-free: the renderer knows
// a program only by its key, and nothing of what it draws; the mod that names a key does (a system mod's feature: the
// grass's reach, the shadows' bias and mask history, a tone map's curve). gpu/vk/vk_program_hooks.cpp keeps the current table
// (refreshed once a present when the list's generation moved) and reports the watched programs; vk_draw.cpp asks it at
// each draw. tests/program_hooks_test.cpp runs the matching and the patch. The rules:
// docs/dev/reference/architecture.md#program-hooks
#pragma once

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <memory>
#include <vector>

#include "../../game/game.h"

namespace program_hooks {

/// A draw's targets, as a PIPELINE hook by shape matches them
struct Targets {
    uint32_t colors = 0;
    bool depth = false;
    uint32_t width = 0, height = 0;
};

/// Whether targets t are of shape s (each field GAME_HOOK_ANY or what it must be)
inline bool shape_matches(const GameTargetShape& s, const Targets& t) {
    if (s.colors != GAME_HOOK_ANY && s.colors != t.colors) return false;
    if (s.depth != GAME_HOOK_ANY && (s.depth != 0) != t.depth) return false;
    if (s.square != GAME_HOOK_ANY && (s.square != 0) != (t.width == t.height)) return false;
    if (s.min_side && t.width < s.min_side) return false;
    if (s.max_side && t.width > s.max_side) return false;
    return true;
}

/// A draw's depth bias: Vulkan's constant, clamp and slope factors (vk_draw.cpp DynState's order) and whether it is on
struct Bias {
    float constant = 0, clamp = 0, slope = 0;
    bool on = false;
};

struct Pipeline {
    bool by_shape = false;
    uint64_t program = 0;
    GameTargetShape shape{};
    float constant = 0, slope = 0, clamp = 0;
    bool replace = false;
};

struct Constant {
    uint64_t program = 0;
    uint32_t buffer = 0, word = 0;
    float factor = 1;
    int32_t power = 1;
};

/// The 32-bit words a program's code holds, at any byte, as a set that may say yes wrongly but never no wrongly (a CURVE
/// hook's find constants are looked for in it: a wrong yes costs that program only its own key and a pass that leaves it
/// as it is)
struct Words {
    uint64_t bits[64]{};
    static uint32_t mix(uint32_t w, uint32_t k) {
        uint32_t h = (w ^ k) * 0x9e3779b1u;
        return (h ^ (h >> 15)) & 4095u;
    }
    void add(uint32_t w) {
        const uint32_t a = mix(w, 0), b = mix(w, 0x85ebca6bu);
        bits[a >> 6] |= 1ull << (a & 63), bits[b >> 6] |= 1ull << (b & 63);
    }
    bool has(uint32_t w) const {
        const uint32_t a = mix(w, 0), b = mix(w, 0x85ebca6bu);
        return (bits[a >> 6] >> (a & 63) & 1) && (bits[b >> 6] >> (b & 63) & 1);
    }
    /// The words of n bytes at p, at every byte
    static Words of(const uint8_t* p, size_t n) {
        Words s;
        for (size_t i = 0; i + 4 <= n; i++) {
            uint32_t w;
            std::memcpy(&w, p + i, 4);
            s.add(w);
        }
        return s;
    }
};

/// A CURVE hook: what a program must hold and how its channels are told apart, and the curve that replaces its colour
struct Curve {
    uint64_t id = 0;
    std::vector<float> find;   // (find[0] and find[1]: each channel's fit's FMA)
    float weights[3]{};
    std::vector<uint32_t> ops;   // (GAME_CURVE_*, 4 words each)
    uint64_t hash = 0;           // (of find, weights and ops: in the key of every program it takes)
    /// Whether code holding words may be one this curve takes
    bool may_take(const Words& words) const {
        for (const float f : find) {
            uint32_t w;
            std::memcpy(&w, &f, 4);
            if (!words.has(w)) return false;
        }
        return true;
    }
};

/// A CURVE hook's limits: its find constants (2 to 16), and its operations
constexpr uint32_t kCurveFindMax = 16, kCurveOpsMax = 4096;

/// Whether CURVE operation op is a comparison or a logical one (a bool, not a float)
inline bool curve_op_bool(uint32_t op) { return op == GAME_CURVE_GT || op == GAME_CURVE_LT || op == GAME_CURVE_EQ || op == GAME_CURVE_AND; }
/// How many operands CURVE operation op takes (0: no such operation; IMM's one is its float)
inline int curve_op_args(uint32_t op) {
    switch (op) {
    case GAME_CURVE_IMM: case GAME_CURVE_NEG: case GAME_CURVE_ABS: case GAME_CURVE_SQRT: case GAME_CURVE_LOG2:
    case GAME_CURVE_EXP2: return 1;
    case GAME_CURVE_ADD: case GAME_CURVE_SUB: case GAME_CURVE_MUL: case GAME_CURVE_DIV: case GAME_CURVE_MIN:
    case GAME_CURVE_MAX: case GAME_CURVE_GT: case GAME_CURVE_LT: case GAME_CURVE_EQ: case GAME_CURVE_AND: return 2;
    case GAME_CURVE_FMA: case GAME_CURVE_SELECT: return 3;
    default: return 0;
    }
}
/// Why the n operations at ops are not a curve (null: they are): each operand an earlier value of the type it takes, the
/// last three floats
inline const char* curve_ops_refuse(const uint32_t* ops, uint32_t n) {
    if (!ops || n < 3) return "its curve has fewer than three operations";
    if (n > kCurveOpsMax) return "its curve has too many operations";
    std::vector<bool> is_bool(GAME_CURVE_INPUTS + n, false);
    for (uint32_t i = 0; i < n; i++) {
        const uint32_t* o = ops + 4 * i;
        const int args = curve_op_args(o[0]);
        if (!args) return "its curve has an operation the renderer does not know";
        if (o[0] == GAME_CURVE_IMM) {
            float f;
            std::memcpy(&f, &o[1], 4);
            if (!std::isfinite(f)) return "its curve has a constant that is not a number";
        } else {
            for (int a = 0; a < args; a++) {
                if (o[1 + a] >= GAME_CURVE_INPUTS + i) return "its curve uses a value before it is made";
                const bool want_bool = o[0] == GAME_CURVE_AND || (o[0] == GAME_CURVE_SELECT && a == 0);
                if (is_bool[o[1 + a]] != want_bool) return "its curve uses a value of the wrong type";
            }
        }
        is_bool[GAME_CURVE_INPUTS + i] = curve_op_bool(o[0]);
    }
    for (uint32_t i = n - 3; i < n; i++)
        if (is_bool[GAME_CURVE_INPUTS + i]) return "its curve's colour is not three floats";
    return nullptr;
}

/// A HISTORY hook: the program's first colour target blended with its own last result after each of its draws
struct History {
    uint64_t program = 0;
    float weight = 0;
    uint32_t radius = 0, channels = 0;
};
/// A HISTORY hook's weight, at most (its history never wholly in place of the frame's)
constexpr float kHistoryWeightMax = 0.95f;
/// A constant hook's factor, at most this far from 1 either way (a finite reach the GPU's floats keep)
constexpr float kFactorMax = 1024.0f;

/// The hooks of one generation of the game side's list, copied (nothing points into the list). Read-only once made:
/// the draw threads share it
struct Table {
    uint64_t generation = 0;
    std::vector<uint64_t> watched;   // (sorted, no repeats)
    std::vector<Pipeline> pipelines;
    std::vector<Constant> constants;   // (sorted by program, then buffer, then word)
    std::vector<std::shared_ptr<const Curve>> curves;   // (shared: a program being translated keeps its own)
    uint64_t curves_hash = 0;   // (of every curve's: 0 none; a change drops the programs picked before it)
    std::vector<History> histories;
    bool pipelines_by_program = false;   // (a PIPELINE hook by program: one the draw's packed state does not hold)
    std::vector<const char*> refused;   // (a reason for each hook left out, for the log)

    bool empty() const {
        return watched.empty() && pipelines.empty() && constants.empty() && curves.empty() && histories.empty();
    }

    bool is_watched(uint64_t key) const { return std::binary_search(watched.begin(), watched.end(), key); }

    /// The draw's depth bias with the hooks that match it: those by program first, then those by shape, in the list's
    /// order. True when any matched
    bool bias(uint64_t key, const Targets& t, Bias& b) const {
        bool any = false;
        for (const Pipeline& p : pipelines) {
            if (p.by_shape ? !shape_matches(p.shape, t) : p.program != key) continue;
            const bool some = p.constant != 0 || p.slope != 0;
            if (p.replace) b = {p.constant, p.clamp, p.slope, some};   // (a bias of 0 in its place: none)
            else b.constant += p.constant, b.slope += p.slope, b.clamp += p.clamp, b.on = b.on || some;
            any = true;
        }
        return any;
    }

    bool has_constants(uint64_t key) const {
        const auto it = std::lower_bound(constants.begin(), constants.end(), key,
                                         [](const Constant& c, uint64_t k) { return c.program < k; });
        return it != constants.end() && it->program == key;
    }

    /// Program key's uniform buffer `buffer` as uploaded, size bytes at data: each hook's word times its factor^power
    /// where it is positive (and finite). changed(word, was, now) for each word changed. The words changed
    template <class Changed>
    int patch(uint64_t key, uint32_t buffer, void* data, size_t size, Changed changed) const {
        int n = 0;
        auto it = std::lower_bound(constants.begin(), constants.end(), key,
                                   [](const Constant& c, uint64_t k) { return c.program < k; });
        for (; it != constants.end() && it->program == key; ++it) {
            if (it->buffer != buffer) continue;
            const size_t at = size_t(it->word) * 4;
            if (at + 4 > size) continue;
            auto* bytes = static_cast<unsigned char*>(data);
            float was;
            std::memcpy(&was, bytes + at, 4);
            if (!(was > 0.0f) || !std::isfinite(was)) continue;
            const float now = it->power >= 0 ? was * it->factor : was / it->factor;
            if (!std::isfinite(now)) continue;
            std::memcpy(bytes + at, &now, 4);
            changed(it->word, was, now);
            n++;
        }
        return n;
    }

    /// The history blend after program key's draws, or null
    const History* history(uint64_t key) const {
        for (const History& h : histories)
            if (h.program == key) return &h;
        return nullptr;
    }

    /// The curve that may take a fragment program whose code holds words (the first in the list's order), or null
    std::shared_ptr<const Curve> curve_for(const Words& words) const {
        for (const auto& c : curves)
            if (c->may_take(words)) return c;
        return nullptr;
    }
};

/// FNV-1a's start, its offset basis, in decimal: the renderer names no 16-digit program key in hex
/// (tests/test_program_hooks.py)
inline constexpr uint64_t hash_start = 14695981039346656037ull;

/// FNV-1a over n bytes, on from h
inline uint64_t hash_on(const void* p, size_t n, uint64_t h) {
    const auto* b = static_cast<const unsigned char*>(p);
    for (size_t i = 0; i < n; i++) h = (h ^ b[i]) * 0x100000001b3ull;
    return h;
}

/// Why hook h is left out (null: it is taken)
inline const char* refuse(const GameProgramHook& h) {
    switch (h.kind) {
    case GAME_HOOK_WATCH:
        return h.program ? nullptr : "it names no program";
    case GAME_HOOK_PIPELINE:
        if (!h.by_shape && !h.program) return "it names no program";
        if (!std::isfinite(h.bias_constant) || !std::isfinite(h.bias_slope) || !std::isfinite(h.bias_clamp))
            return "its depth bias is not a number";
        return nullptr;
    case GAME_HOOK_CURVE:
        if (!h.curve_find || h.curve_find_count < 2 || h.curve_find_count > kCurveFindMax)
            return "its curve has not 2 to 16 constants to find";
        for (uint32_t i = 0; i < h.curve_find_count; i++)
            if (!std::isfinite(h.curve_find[i])) return "its curve has a constant to find that is not a number";
        for (const float w : h.curve_weights)
            if (!std::isfinite(w)) return "its curve's channel weights are not numbers";
        if (h.curve_weights[0] == h.curve_weights[1] || h.curve_weights[1] == h.curve_weights[2] ||
            h.curve_weights[0] == h.curve_weights[2])
            return "its curve's channel weights do not tell the channels apart";
        return curve_ops_refuse(h.curve_ops, h.curve_op_count);
    case GAME_HOOK_CONSTANT:
        if (!h.program) return "it names no program";
        if (h.buffer < 3 || h.buffer >= 3 + 16) return "its buffer is not one of the program's uniform buffers (3 to 18)";
        if (h.word >= 65536 / 4) return "its word is past a uniform buffer's 64 KiB";
        if (!(h.factor >= 1.0f / kFactorMax && h.factor <= kFactorMax)) return "its factor is out of range";
        if (h.power != 1 && h.power != -1) return "its power is neither 1 nor -1";
        return nullptr;
    case GAME_HOOK_HISTORY:
        if (!h.program) return "it names no program";
        if (!(h.history_weight > 0.0f && h.history_weight <= kHistoryWeightMax)) return "its weight is not above 0 and at most 0.95";
        if (h.history_radius > 4) return "its radius is past 4";
        if (!h.history_channels || h.history_channels > 0xF) return "its channels are none of R, G, B and A";
        return nullptr;
    default:
        return "it is of a kind the renderer does not know";
    }
}

/// The table of list l (null: none)
inline std::shared_ptr<const Table> take(const GameProgramHookList* l) {
    auto t = std::make_shared<Table>();
    if (!l) return t;
    t->generation = l->generation;
    for (uint32_t i = 0; l->hooks && i < l->count; i++) {
        const GameProgramHook& h = l->hooks[i];
        if (const char* why = refuse(h)) {
            t->refused.push_back(why);
            continue;
        }
        switch (h.kind) {
        case GAME_HOOK_WATCH: t->watched.push_back(h.program); break;
        case GAME_HOOK_PIPELINE:
            t->pipelines.push_back({h.by_shape != 0, h.by_shape ? 0 : h.program, h.shape, h.bias_constant, h.bias_slope,
                                    h.bias_clamp, h.bias_replace != 0});
            break;
        case GAME_HOOK_CURVE: {
            auto c = std::make_shared<Curve>();
            c->id = h.id;
            c->find.assign(h.curve_find, h.curve_find + h.curve_find_count);
            std::memcpy(c->weights, h.curve_weights, sizeof c->weights);
            c->ops.assign(h.curve_ops, h.curve_ops + 4 * size_t(h.curve_op_count));
            uint64_t k = hash_start;
            k = hash_on(c->find.data(), c->find.size() * 4, k);
            k = hash_on(c->weights, sizeof c->weights, k);
            k = hash_on(c->ops.data(), c->ops.size() * 4, k);
            c->hash = k ? k : 1;
            t->curves_hash = hash_on(&c->hash, 8, t->curves_hash ? t->curves_hash : hash_start);
            t->curves.push_back(std::move(c));
            break;
        }
        case GAME_HOOK_CONSTANT: t->constants.push_back({h.program, h.buffer, h.word, h.factor, h.power}); break;
        case GAME_HOOK_HISTORY:
            if (t->history(h.program)) {   // (one history a program: the first in the list's order)
                t->refused.push_back("another hook blends the same program's history");
                break;
            }
            t->histories.push_back({h.program, h.history_weight, h.history_radius, h.history_channels});
            break;
        default: break;
        }
    }
    t->pipelines_by_program = std::any_of(t->pipelines.begin(), t->pipelines.end(), [](const Pipeline& p) { return !p.by_shape; });
    std::sort(t->watched.begin(), t->watched.end());
    t->watched.erase(std::unique(t->watched.begin(), t->watched.end()), t->watched.end());
    // (stable: two hooks on one word both apply, in the list's order)
    std::stable_sort(t->constants.begin(), t->constants.end(), [](const Constant& a, const Constant& b) {
        return a.program != b.program ? a.program < b.program : a.buffer != b.buffer ? a.buffer < b.buffer : a.word < b.word;
    });
    return t;
}

/// The watched programs' last draws: marked from any draw thread, read once a present. Made for one table's watched
/// list, which it keeps in the same order
class Seen {
public:
    explicit Seen(std::vector<uint64_t> keys) : keys_(std::move(keys)), at_(new std::atomic<int64_t>[keys_.size()]) {
        for (size_t i = 0; i < keys_.size(); i++) at_[i].store(-1, std::memory_order_relaxed);
    }
    const std::vector<uint64_t>& keys() const { return keys_; }
    /// Program key drawn at present `present` (no-op for one not watched)
    void mark(uint64_t key, int64_t present) {
        const auto it = std::lower_bound(keys_.begin(), keys_.end(), key);
        if (it == keys_.end() || *it != key) return;
        at_[size_t(it - keys_.begin())].store(present, std::memory_order_relaxed);
    }
    /// The presents since each was drawn at present `now` (-1: never), into ago (keys().size() of them)
    void ago(int64_t now, int64_t* out) const {
        for (size_t i = 0; i < keys_.size(); i++) {
            const int64_t a = at_[i].load(std::memory_order_relaxed);
            out[i] = a < 0 ? -1 : std::max<int64_t>(0, now - a);
        }
    }
    /// A new list's: the keys both watch keep their last draw
    void carry(const Seen& from) {
        for (size_t i = 0; i < keys_.size(); i++) {
            const auto it = std::lower_bound(from.keys_.begin(), from.keys_.end(), keys_[i]);
            if (it != from.keys_.end() && *it == keys_[i])
                at_[i].store(from.at_[size_t(it - from.keys_.begin())].load(std::memory_order_relaxed),
                             std::memory_order_relaxed);
        }
    }

private:
    std::vector<uint64_t> keys_;
    std::unique_ptr<std::atomic<int64_t>[]> at_;
};

} // namespace program_hooks
