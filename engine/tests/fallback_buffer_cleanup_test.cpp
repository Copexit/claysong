// Authored allocation/address failures, no Vulkan device or driver. The struct and
// initialization/BDA functions are included verbatim from current vk_draw.cpp.
#include <algorithm>
#include <array>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <stdexcept>
#include <string>
#include <unordered_map>
#include <vector>

using VkBuffer = uint64_t;
using VkBufferUsageFlags = uint32_t;
struct Allocation { unsigned id = 0; };
using VmaAllocation = Allocation*;
constexpr VkBuffer VK_NULL_HANDLE = 0;
constexpr VkBufferUsageFlags VK_BUFFER_USAGE_STORAGE_BUFFER_BIT = 1;
constexpr VkBufferUsageFlags VK_BUFFER_USAGE_TRANSFER_DST_BIT = 2;
constexpr VkBufferUsageFlags VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT = 4;
constexpr VkBufferUsageFlags VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT = 8;
constexpr VkBufferUsageFlags VK_BUFFER_USAGE_TRANSFER_SRC_BIT = 16;
constexpr int VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO = 1;
struct VkBufferDeviceAddressInfo { int sType; VkBuffer buffer = 0; };
struct { int device = 1; } dev;
namespace Shader::Backend::SPIRV {
constexpr uint64_t MESH_FALLBACK_CAPACITY = 5, MESH_FALLBACK_HEADER_WORDS = 8, MESH_FALLBACK_RECORD_WORDS = 16;
// (mma_layout.h mesh_fallback_global_attributes: the records buffer then holds the attribute regions' pool past the records)
constexpr uint64_t MESH_FALLBACK_POOL_OFFSET = 128, MESH_FALLBACK_POOL_BYTES = 64;
constexpr uint64_t MESH_FALLBACK_RECORDS_LIMIT = 1024;   // (the largest records buffer made: these all fit)
inline bool mesh_fallback_global_attributes = false;
// (mma_layout.h mesh_fallback_shared_warp: its counters past the records, or past the pool; the pool's own wait counts there too)
constexpr uint64_t WARP_COUNTER_BYTES = 16;
inline bool mesh_fallback_shared_warp = false;
inline bool MeshFallbackCounters() { return mesh_fallback_shared_warp || mesh_fallback_global_attributes; }
}
struct Program {
    uint32_t fallback_vertices_per_workgroup = 3;
    uint32_t fallback_record_words = 4;
    uint32_t fallback_payload_words = 2;
    uint32_t fallback_task_threads = 2;
    bool fallback_task = true;
};

static std::array<Allocation, 16> allocations;
static Allocation poison;
static std::unordered_map<VkBuffer, VmaAllocation> live;
static unsigned create_calls, destroy_calls, address_calls;
static unsigned fail_create, zero_address, crooked_address;
static VkBufferUsageFlags records_usage;   // (the first buffer made: the records)
[[maybe_unused]] static void logf(const char*, ...) {}   // (the rejected-base note; the fixture reads outcome through the returns)
static void require(bool condition, const char* message) {
    if (!condition) throw std::runtime_error(message);
}
static bool create_buffer(uint64_t size, VkBufferUsageFlags usage, bool,
                          VkBuffer& buffer, VmaAllocation& allocation, void**, bool = false, uint64_t min_align = 0) {
    // (the records buffer is the one carrying the indirect header: its allocation must keep demanding 16, the base
    // half of the packed4 vectors' Aligned-16 promise; the payload keeps the header's default of no request)
    require(!(usage & VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT) || min_align == 16,
            "the records allocation no longer demands 16-byte alignment");
    require(size != 0, "fixture received a zero allocation size");
    ++create_calls;
    if (create_calls == 1) records_usage = usage;
    if (create_calls == fail_create) {
        // An output written on failure must never be treated as a confirmed allocation.
        buffer = 0xffff;
        allocation = &poison;
        return false;
    }
    require(create_calls < allocations.size(), "fixture allocation limit");
    buffer = create_calls;
    allocation = &allocations[create_calls];
    allocation->id = create_calls;
    require(live.emplace(buffer, allocation).second, "duplicate mock handle");
    return true;
}
[[maybe_unused]] static void destroy_buffer(VkBuffer buffer, VmaAllocation allocation) {
    const auto it = live.find(buffer);
    require(it != live.end() && it->second == allocation,
            "destroyed an unconfirmed or already-destroyed allocation");
    ++destroy_calls;
    live.erase(it);
}
static uint64_t vkGetBufferDeviceAddress(int device, const VkBufferDeviceAddressInfo* info) {
    require(device == 1 && info->sType == VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO,
            "invalid authored BDA request");
    require(live.contains(info->buffer), "queried an unconfirmed allocation");
    if (++address_calls == zero_address) return 0;
    if (address_calls == crooked_address) return info->buffer * 4096 + 4;   // (a base VMA placed at a 4-mod-16 offset)
    return info->buffer * 4096;
}

#include "fallback_actual.inc"

// (the buffers are a recording thread's, not a program's (#1383): a failure is not remembered, the next draw tries again, and
// with the injected failure spent that try succeeds; an invalid program still allocates nothing)
static void no_retry(const Program& p, FallbackBuffers*& out) {
    const auto calls = create_calls;
    const bool ok = fallback_buffers_of(p, out);
    if (!p.fallback_record_words || !p.fallback_vertices_per_workgroup)
        require(!ok && create_calls == calls, "an invalid program allocated on a retry");
    else
        require(ok && out && out->records_address, "a retry after a failure did not recover");
}
static void cleaned(const Program& p, unsigned expected_destroyed) {
    require(live.empty(), "failed initialization retained a successfully created buffer");
    require(destroy_calls == expected_destroyed, "wrong confirmed-allocation cleanup count");
    (void)p;
    require(fallback_buffers().empty(), "a failed pair was kept for later draws");
}
static void success_reuse(bool task) {
    Program p;
    p.fallback_task = task;
    FallbackBuffers* out = nullptr;
    require(fallback_buffers_of(p, out), "valid initialization failed");
    require(out && out->records_address, "successful result incomplete");
    require(out->records_bytes == 96, "expected a fixed record arena with an indirect command header");
    require(live.size() == (task ? 2u : 1u) && destroy_calls == 0,
            "successful allocations were destroyed");
    if (task) {
        require(out->payload_address != 0, "successful payload address missing");
        require(out->payload_bytes == 44, "expected a slot map and a payload for each task group, including a partial last group");
    }
    const auto calls = create_calls;
    auto* same = out;
    require(fallback_buffers_of(p, out) && out == same && create_calls == calls,
            "successful reuse changed");
}
static void run(const std::string& name) {
    Program p;
    FallbackBuffers* out = nullptr;
    if (name == "initial_allocation_failure") {
        fail_create = 1;
        require(!fallback_buffers_of(p, out), "first allocation failure was accepted");
        require(!out && live.empty() && destroy_calls == 0, "unconfirmed first output was destroyed");
        no_retry(p, out);
    } else if (name == "payload_allocation_failure") {
        fail_create = 2;
        require(!fallback_buffers_of(p, out), "payload allocation failure was accepted");
        require(!out, "failed result was published");
        cleaned(p, 1);
        no_retry(p, out);
    } else if (name == "records_address_zero") {
        zero_address = 1;
        require(!fallback_buffers_of(p, out), "zero records address was accepted");
        require(!out, "zero-address result was published");
        cleaned(p, 1);   // (the payload is not made once the records have no address)
        no_retry(p, out);
    } else if (name == "records_address_crooked") {
        // (#1477 CS-1: a records base that is not a multiple of 16 breaks the packed4 vectors' Aligned-16 promise: the
        // draw is left out like any other impossible case, the buffer is destroyed, the next draw tries again)
        crooked_address = 1;
        require(!fallback_buffers_of(p, out), "a 4-mod-16 records address was accepted");
        require(!out, "crooked-address result was published");
        cleaned(p, 1);
        no_retry(p, out);
    } else if (name == "aligned_base_shared_on_growth") {
        // (the reuse conditions hold across growth: the shared records base is the first one, still 16-aligned. The
        // first set's pointer must not be read after the second call: sets.push_back can move the vector)
        require(fallback_buffers_of(p, out), "first task pair failed");
        const VkBuffer records = out->records;
        const uint64_t base = out->records_address, payload_bytes = out->payload_bytes;
        require(!(base & 15), "a fresh records base is not 16-aligned");
        Program big = p;
        big.fallback_payload_words = 40;   // (a bigger payload than the first pair's: records go with it, shared)
        FallbackBuffers* grown = nullptr;
        require(fallback_buffers_of(big, grown), "payload growth failed");
        require(grown->records == records && grown->records_address == base && !(grown->records_address & 15),
                "the shared records base is not the first 16-aligned one");
        require(grown->payload_bytes > payload_bytes, "growth did not make a bigger payload");
    } else if (name == "records_only_address_zero") {
        p.fallback_task = false;
        zero_address = 1;
        require(!fallback_buffers_of(p, out), "zero records-only address was accepted");
        cleaned(p, 1);
        no_retry(p, out);
    } else if (name == "payload_address_zero") {
        zero_address = 2;
        require(!fallback_buffers_of(p, out), "zero required payload address was accepted");
        require(!out, "zero-payload result was published");
        cleaned(p, 2);
        no_retry(p, out);
    } else if (name == "records_only_success") {
        success_reuse(false);
    } else if (name == "task_success") {
        success_reuse(true);
    } else if (name == "pool_records") {
        // (the attribute regions' pool: the records buffer reaches its end, then the counters its wait counts in; the payload as
        // without it)
        Shader::Backend::SPIRV::mesh_fallback_global_attributes = true;
        require(fallback_buffers_of(p, out) && out && out->records_address, "initialization with the pool failed");
        require(out->records_bytes == 128 + 64 + 16, "the records buffer does not hold the pool, and its counters, past the records");
        require(out->payload_bytes == 44, "the pool changed the payload buffer");
        require(records_usage & VK_BUFFER_USAGE_TRANSFER_SRC_BIT, "the pool's counters cannot be copied out of the records");
    } else if (name == "warp_counters" || name == "warp_counters_pool") {
        // (the shared warp's counters: right past the records' regular end, with the pool or without, and the buffer a copy's source)
        Shader::Backend::SPIRV::mesh_fallback_shared_warp = true;
        Shader::Backend::SPIRV::mesh_fallback_global_attributes = name == "warp_counters_pool";
        require(fallback_buffers_of(p, out) && out && out->records_address, "initialization with the shared warp failed");
        require(out->records_bytes == (name == "warp_counters_pool" ? 128 + 64 : 96) + 16,
                "the records buffer has no room for the shared warp's counters");
        require(!out->warp_counters_cleared, "a new records buffer's counters count as cleared");
        require(records_usage & VK_BUFFER_USAGE_TRANSFER_SRC_BIT, "the counters cannot be copied out of the records");
        require(out->payload_bytes == 44, "the shared warp changed the payload buffer");
    } else if (name == "invalid_program") {
        p.fallback_record_words = 0;
        require(!fallback_buffers_of(p, out), "invalid program was accepted");
        require(!out && create_calls == 0 && destroy_calls == 0, "invalid program allocated resources");
        no_retry(p, out);
    } else if (name == "program_isolation") {
        fail_create = 2;
        require(!fallback_buffers_of(p, out), "first program payload failure was accepted");
        cleaned(p, 1);
        Program next;
        require(fallback_buffers_of(next, out) && out && out->records_address, "another program inherited failure");
        require(live.size() == 2 && destroy_calls == 1, "another program's buffers were freed or leaked");
    } else if (name == "payload_growth_keeps_records") {
        // (the record arena is the same size for every program: a program whose payloads need more takes a bigger payload
        // buffer, and the records it has already)
        require(fallback_buffers_of(p, out) && out && out->payload_bytes == 44 && create_calls == 2, "first program's pair");
        const VkBuffer records = out->records;
        const uint64_t records_address = out->records_address;
        Program bigger;
        bigger.fallback_payload_words = 8;
        require(fallback_buffers_of(bigger, out) && out && out->payload_bytes == 116, "a bigger payload was not made");
        require(out->records == records && out->records_address == records_address && create_calls == 3 && live.size() == 3,
                "a bigger payload made another record arena");
        const auto calls = create_calls;
        require(fallback_buffers_of(p, out) && out->payload_bytes == 116 && create_calls == calls, "the smaller program made more");
    } else if (name == "shared_records_payload_failure") {
        // (a growth step that shares the record arena and then cannot make its payload: its create fails, and on a retry its
        // address comes back 0. The shared arena must stay, and the set before it still serve. Passes on main trivially, where a
        // growth makes its own arena and never shares; guards that the fix's cleanup leaves a shared arena alone)
        require(fallback_buffers_of(p, out) && out && create_calls == 2 && address_calls == 2, "first program's pair");
        const VkBuffer records = out->records;
        const uint64_t payload_bytes = out->payload_bytes;
        const auto still_usable = [&](const char* why) {
            const auto calls = create_calls;
            require(live.contains(records), why);
            require(fallback_buffers_of(p, out) && out->records == records && out->payload_bytes == payload_bytes &&
                    create_calls == calls, why);
        };
        Program bigger;
        bigger.fallback_payload_words = 8;
        fail_create = 3;
        require(!fallback_buffers_of(bigger, out), "a failed payload create was accepted");
        require(live.size() == 2 && destroy_calls == 0, "a failed payload create destroyed the shared record arena");
        still_usable("the set before a failed payload create is gone");
        zero_address = address_calls + 1;   // (the next address asked: the payload's when the arena is shared)
        require(!fallback_buffers_of(bigger, out), "a payload with no address was accepted");
        require(create_calls == 4 && destroy_calls == 1 && live.size() == 2,
                "a payload with no address left a buffer or took the shared record arena");
        still_usable("the set before a payload with no address is gone");
    } else throw std::runtime_error("unknown authored case");
}
int main(int argc, char** argv) {
    if (argc != 2) return 2;
    try {
        run(argv[1]);
        std::printf("PASS %s\n", argv[1]);
        return 0;
    } catch (const std::exception& e) {
        std::fprintf(stderr, "FAIL %s: %s\n", argv[1], e.what());
        return 1;
    }
}
