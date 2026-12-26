// SPDX-License-Identifier: GPL-3.0-or-later
// A game-free policy for the renderer-owned simulated-turf record buffers. The Vulkan side supplies the raw requested count,
// installs target() when allocation succeeds, and keeps capacity() when it does not.
#pragma once

#include <algorithm>
#include <cstdint>

namespace mkwvk::sim_turf_capacity {

struct MirrorSpan {
    uint64_t source = 0;
    uint64_t destination = 0;
    uint64_t size = 0;
    bool operator==(const MirrorSpan&) const = default;
};

// The compatible stock window copied from a private list after its producer runs. Forward lists keep their first records;
// reverse lists align their ends, because record zero is addressed as capacity - 1 - reservation. This also handles a
// private buffer smaller than stock without moving its records to the wrong end of the game's list.
[[nodiscard]] constexpr MirrorSpan mirror_span(uint32_t capacity, uint32_t stock, uint32_t stride,
                                               bool reverse) noexcept {
    const uint32_t records = std::min(capacity, stock);
    if (!records || !stride) return {};
    const uint32_t source = reverse && capacity > stock ? capacity - stock : 0;
    const uint32_t destination = reverse && stock > capacity ? stock - capacity : 0;
    return {static_cast<uint64_t>(source) * stride, static_cast<uint64_t>(destination) * stride,
            static_cast<uint64_t>(records) * stride};
}

class Policy {
public:
    constexpr Policy(uint32_t stock, uint32_t maximum) noexcept
        : maximum_(std::max(stock, maximum)), capacity_(stock), target_(stock) {}

    [[nodiscard]] constexpr uint32_t capacity() const noexcept { return capacity_; }
    [[nodiscard]] constexpr uint32_t target() const noexcept { return target_; }
    constexpr void reserve(uint32_t count) noexcept { target_ = std::clamp(count, capacity_, maximum_); }
    constexpr void installed() noexcept { capacity_ = target_; }
    constexpr void install_failed() noexcept { target_ = capacity_; }

private:
    uint32_t maximum_;
    uint32_t capacity_;
    uint32_t target_;
};

} // namespace mkwvk::sim_turf_capacity
