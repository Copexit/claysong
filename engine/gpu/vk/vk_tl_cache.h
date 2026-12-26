// RX_VK_TL_CACHE: the highest value a timeline semaphore's driver query returned. A timeline only goes up, so a point at or
// below it is done without asking the driver again (on Turnip/KGSL each query takes the timeline's mutex and polls every
// pending point with an ioctl). Never above what the driver returned: the max of returned values only. The timeline is
// created once at init and never recreated; a lost device ends the process (device_lost), so there is no reset to follow.
#pragma once

#include <atomic>
#include <cstdint>

namespace mkwvk {

struct TlCache {
    std::atomic<uint64_t> known{0};
    std::atomic<uint64_t> queries{0}, hits{0};   // (the log's counts: driver queries, answers from `known`)

    /// a value the driver returned for the timeline
    void note(uint64_t v) {
        queries.fetch_add(1, std::memory_order_relaxed);
        uint64_t k = known.load(std::memory_order_relaxed);
        while (v > k && !known.compare_exchange_weak(k, v, std::memory_order_release, std::memory_order_relaxed)) {}
    }
    /// point f done? `query()` asks the driver (and calls note); off: always asks, as before
    template <class Query>
    bool at_least(uint64_t f, bool on, Query&& query) {
        if (on && known.load(std::memory_order_acquire) >= f) {
            hits.fetch_add(1, std::memory_order_relaxed);
            return true;
        }
        return query() >= f;
    }
};

} // namespace mkwvk
