"""AMD FSR 4's pipeline-creation, unroll-worker, destroy, bind, and dispatch hooks (gpu/vk/vk_fsr4.cpp), cut from the
file and built against recording stand-ins for the driver's calls:
- bind/dispatch: a dispatch goes by what its bind really bound, also when a background job publishes the unrolled
  pipeline between the two (tail written when library's pipeline was bound; none when unrolled was bound; AMD's own
  when the tail cannot be read);
- create_compute_pipelines -> build_unrolled: a wave64 layer arrives at the pipeline-creation callback with 64 lanes,
  the postpass is queued and arrives with its requested 32 lanes, and a pass with no subgroup-size requirement keeps
  a null pNext and preserves ALLOW_VARYING_SUBGROUP_SIZE_BIT;
- two-tier headroom: compact folded shaders (<= kCompactUnrollWords) request kCompactHeadroom (256 MiB), while larger
  shaders still require kBuildHeadroom (8 GiB);
- worker dispatch isolation: build_unrolled calls worker_fn.* exclusively (never real_csm/real_dsm/real_dp);
- handle reuse cancellation: a stale job whose pipeline was destroyed (even after the driver reuses the same handle
  for a newer job) destroys its stale pipeline and never overwrites the newer job's token or better[] entry.
No game or GPU required.

python -I -B tests/test_fsr4_bind_dispatch.py [--cxx g++] --headers <folder holding vulkan/vulkan.h>
"""
RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

import argparse
import os
import re
import struct
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

DRIVER = r'''#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>
#include "fsr4_tune.h"
#include "spirv_unroll.h"
#include "spirv_unroll_legacy.h"

static int fails;
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); fails++; } } while (0)
static struct {
    VkDevice device = VK_NULL_HANDLE;
    uint32_t subgroup_max = 64;
    struct { VkBool32 pipelineCreationCacheControl = VK_TRUE; } vk13;
} dev;
static void logf(const char*, ...) {}
template <class T> static T handle(uintptr_t v) { return reinterpret_cast<T>(v); }

static void VKAPI_CALL vkDestroyPipelineLayout(VkDevice, VkPipelineLayout, const VkAllocationCallbacks*) {}
static void VKAPI_CALL vkDestroyDescriptorSetLayout(VkDevice, VkDescriptorSetLayout, const VkAllocationCallbacks*) {}

static const uint32_t kPostpassSpv[] = { /* POSTPASS_SPV */ };
static const uint32_t kPass1Spv[] = { /* PASS1_SPV */ };
static const uint32_t kPass2Spv[] = { /* PASS2_SPV */ };
static const uint32_t kWrittenSpv[] = { /* WRITTEN_SPV */ };

enum Fsr4Model { FSR4_MODEL_AUTO = 0, FSR4_MODEL_LITE = 1 };
namespace fsr4_models {
enum Model : int { MODEL_FP8 = 0, MODEL_INT8, MODEL_INT8_NAVI2, MODEL_LITE, MODEL_UNKNOWN };
enum Selection : int { SELECT_AUTO = 0, SELECT_LITE = 1 };
static Model mock_native = MODEL_UNKNOWN;
static Selection last_selected = SELECT_AUTO;
static Model native_model() { return mock_native; }
static void set_model(Selection s) { last_selected = s; }
}  // namespace fsr4_models
static std::atomic<bool> g_standin{false};

namespace tune {
bool expanded_unroll = true;
bool compact_builds = true;
bool arrays_to_buffer_on = true;
bool postpass_wave64 = false;
static bool mock_tune_on = true;
std::atomic<bool> lite_context{false};
static const VkPipeline kOwn = handle<VkPipeline>(0x77);   // (AMD's own, as make_plain makes it)
static int plains_made;
std::mutex mu;
constexpr uint64_t kTail = 64 << 10;
/* WORKER_DISPATCH */
/* BIG */
/* SET_LAYOUT_INFO */
/* LAYOUT_INFO */
/* LAYOUT_COPY */
/* MODULE */
/* PLAIN */
/* TAILPIPE */
std::unordered_map<uint64_t, Big> bigs;
std::unordered_map<VkBuffer, uint64_t> big_of;
uint64_t cur = 0, next_gen = 1;
std::unordered_set<uint64_t> told;
std::unordered_map<VkDescriptorSetLayout, SetLayoutInfo> set_layouts;
std::unordered_map<VkPipelineLayout, LayoutInfo> layouts;
std::unordered_map<VkShaderModule, Module> modules;
std::unordered_map<VkPipeline, TailPipe> tail_pipes;
std::atomic<int> tail_count{0};
/* BOUND */
int layers64 = 0;
std::unordered_map<VkPipeline, VkPipeline> better;
std::unordered_map<VkPipeline, uint64_t> pending_token;
uint64_t next_job_token = 1;
std::atomic<int> better_count{0};
/* JOBS */
/* JOBS_FN */
std::atomic<bool> closing{false};
std::atomic<bool> suppressed{false};
/* CONSTS */
static bool on() { return mock_tune_on; }
static void suppress(bool v) { suppressed.store(v, std::memory_order_relaxed); }
static void set_lite(bool v) { lite_context.store(v, std::memory_order_relaxed); }
/* BEGIN_CONTEXT */

static VkPipeline make_plain(const Plain&) { return plains_made++, kOwn; }

// (the driver's calls, recorded)
static std::mutex rec_mu;
static int updates, barriers, dispatches;
static VkPipeline last_bound;
static int worker_csm_calls, worker_dsm_calls, worker_dp_calls;
static int real_csm_calls, real_dsm_calls, real_dp_calls;
static uint64_t next_pipe_id = 0x1000, next_own_pipe_id = 0x2000, next_buf_id = 0x3000;
static uint64_t mock_avail = 16ull << 30;
static VkDeviceSize last_cb_size = 0;
static VkBufferUsageFlags last_cb_usage = 0;
static std::vector<uint64_t> headroom_wants;

struct RecordedPipe {
    std::string entry;
    bool has_req = false;
    uint32_t req_lanes = 0;
    VkPipelineShaderStageCreateFlags stage_flags = 0;
    VkPipelineCreateFlags flags = 0;
};
static std::vector<RecordedPipe> sync_pipes, own_pipes;

static RecordedPipe capture_ci(const VkComputePipelineCreateInfo& ci) {
    RecordedPipe rp;
    rp.entry = ci.stage.pName ? ci.stage.pName : "";
    rp.stage_flags = ci.stage.flags;
    rp.flags = ci.flags;
    for (const VkBaseInStructure* s = (const VkBaseInStructure*)ci.stage.pNext; s; s = s->pNext) {
        if (s->sType == VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO) {
            rp.has_req = true;
            rp.req_lanes = ((const VkPipelineShaderStageRequiredSubgroupSizeCreateInfo*)s)->requiredSubgroupSize;
        }
    }
    return rp;
}

static VkResult VKAPI_CALL rec_csm_real(VkDevice, const VkShaderModuleCreateInfo*, const VkAllocationCallbacks*, VkShaderModule* m) {
    std::lock_guard lk(rec_mu);
    real_csm_calls++;
    *m = handle<VkShaderModule>(0x900 + real_csm_calls);
    return VK_SUCCESS;
}
static void VKAPI_CALL rec_dsm_real(VkDevice, VkShaderModule, const VkAllocationCallbacks*) {
    std::lock_guard lk(rec_mu);
    real_dsm_calls++;
}
static VkResult VKAPI_CALL rec_csm_worker(VkDevice, const VkShaderModuleCreateInfo*, const VkAllocationCallbacks*, VkShaderModule* m) {
    std::lock_guard lk(rec_mu);
    worker_csm_calls++;
    *m = handle<VkShaderModule>(0xa00 + worker_csm_calls);
    return VK_SUCCESS;
}
static void VKAPI_CALL rec_dsm_worker(VkDevice, VkShaderModule, const VkAllocationCallbacks*) {
    std::lock_guard lk(rec_mu);
    worker_dsm_calls++;
}
static void VKAPI_CALL rec_dp_worker(VkDevice, VkPipeline, const VkAllocationCallbacks*) {
    std::lock_guard lk(rec_mu);
    worker_dp_calls++;
}
static void VKAPI_CALL rec_dp_real(VkDevice, VkPipeline, const VkAllocationCallbacks*) {
    std::lock_guard lk(rec_mu);
    real_dp_calls++;
}
static VkResult VKAPI_CALL rec_cdsl(VkDevice, const VkDescriptorSetLayoutCreateInfo*, const VkAllocationCallbacks*, VkDescriptorSetLayout* out) {
    *out = handle<VkDescriptorSetLayout>(0x501);
    return VK_SUCCESS;
}
static VkResult VKAPI_CALL rec_cpl(VkDevice, const VkPipelineLayoutCreateInfo*, const VkAllocationCallbacks*, VkPipelineLayout* out) {
    *out = handle<VkPipelineLayout>(0x601);
    return VK_SUCCESS;
}
static VkResult VKAPI_CALL rec_ccp(VkDevice, VkPipelineCache, uint32_t n, const VkComputePipelineCreateInfo* ci,
                                   const VkAllocationCallbacks*, VkPipeline* p) {
    std::lock_guard lk(rec_mu);
    for (uint32_t i = 0; i < n; i++) {
        sync_pipes.push_back(capture_ci(ci[i]));
        p[i] = handle<VkPipeline>(next_pipe_id++);
    }
    return VK_SUCCESS;
}
static void VKAPI_CALL rec_bind(VkCommandBuffer, VkPipelineBindPoint, VkPipeline p) { last_bound = p; }
static void VKAPI_CALL rec_dispatch(VkCommandBuffer, uint32_t, uint32_t, uint32_t) { dispatches++; }
static void VKAPI_CALL rec_update(VkCommandBuffer, VkBuffer, VkDeviceSize, VkDeviceSize, const void*) { updates++; }
static void VKAPI_CALL rec_barrier(VkCommandBuffer, VkPipelineStageFlags, VkPipelineStageFlags, VkDependencyFlags, uint32_t,
                                   const VkMemoryBarrier*, uint32_t, const VkBufferMemoryBarrier*, uint32_t,
                                   const VkImageMemoryBarrier*) { barriers++; }

static VkResult VKAPI_CALL rec_cb(VkDevice, const VkBufferCreateInfo* ci, const VkAllocationCallbacks*, VkBuffer* b) {
    std::lock_guard lk(rec_mu);
    last_cb_size = ci->size;
    last_cb_usage = ci->usage;
    *b = handle<VkBuffer>(next_buf_id++);
    return VK_SUCCESS;
}
static void VKAPI_CALL rec_db(VkDevice, VkBuffer, const VkAllocationCallbacks*) {}

PFN_vkCreateBuffer real_cb = rec_cb;
PFN_vkDestroyBuffer real_db = rec_db;
PFN_vkCreateShaderModule real_csm = rec_csm_real;
PFN_vkDestroyShaderModule real_dsm = rec_dsm_real;
PFN_vkCreateComputePipelines real_ccp = rec_ccp;
PFN_vkCreateDescriptorSetLayout real_cdsl = rec_cdsl;
PFN_vkCreatePipelineLayout real_cpl = rec_cpl;
PFN_vkCmdBindPipeline real_bind = rec_bind;
PFN_vkCmdDispatch real_dispatch = rec_dispatch;
PFN_vkCmdUpdateBuffer real_update = rec_update;
PFN_vkCmdPipelineBarrier real_barrier = rec_barrier;
PFN_vkDestroyPipeline real_dp = rec_dp_real;

size_t own_cache_saved = 0;
static VkPipelineCache own_cache() { return handle<VkPipelineCache>(0x88); }
static bool own_pipeline_cache_save(VkPipelineCache, const char*, size_t*) { return true; }
static bool save_own_cache() { return own_pipeline_cache_save(own_cache(), kOwnCacheFile, &own_cache_saved); }
static VkResult own_cache_sdk_pipelines(PFN_vkCreateComputePipelines create, VkDevice device, VkPipelineCache cache, uint32_t count,
                                        const VkComputePipelineCreateInfo* infos, const VkAllocationCallbacks* allocator, VkPipeline* pipelines) {
    return create(device, cache, count, infos, allocator, pipelines);
}
static void device_lost(const char*) {}
static VkResult own_cache_compute_pipeline(VkPipelineCache, const VkComputePipelineCreateInfo* ci, VkPipeline* out) {
    if (ci->flags & VK_PIPELINE_CREATE_FAIL_ON_PIPELINE_COMPILE_REQUIRED_BIT) return VK_PIPELINE_COMPILE_REQUIRED;
    std::lock_guard lk(rec_mu);
    own_pipes.push_back(capture_ci(*ci));
    *out = handle<VkPipeline>(next_own_pipe_id++);
    return VK_SUCCESS;
}
static bool build_headroom(uint64_t* avail, uint64_t want = kBuildHeadroom) {
    std::lock_guard lk(rec_mu);
    headroom_wants.push_back(want);
    *avail = mock_avail;
    return *avail >= want;
}

/* BUFFER_HOOKS */
/* MODULE_HOOKS */
/* LAYOUT_HELPERS */
/* UNROLLED_LANES */
/* BUILD_UNROLLED */
/* CREATE_PIPES */
/* DESTROY_PIPE */
/* HOOKS */
}  // namespace tune
using namespace tune;

struct MockContext {
    Fsr4Model effective = FSR4_MODEL_AUTO;
    bool tuned = false;
};
static MockContext eval_make_context_tune(bool tune_enabled, bool standin_flag, Fsr4Model effective, fsr4_models::Model native) {
    mock_tune_on = tune_enabled;
    g_standin.store(standin_flag, std::memory_order_relaxed);
    fsr4_models::mock_native = native;
    fsr4_models::last_selected = fsr4_models::SELECT_AUTO;
    suppressed.store(false, std::memory_order_relaxed);
    lite_context.store(false, std::memory_order_relaxed);
    MockContext ctx;
    MockContext* c = &ctx;
/* MAKE_CONTEXT_TUNE */
    return ctx;
}

// (one library pipeline that reads the tail of generation 1, its Big as `bound_state` says, and its unrolled one)
static const VkPipeline kLib = handle<VkPipeline>(0x10), kUnrolled = handle<VkPipeline>(0x11);
static void reset(int bound_state) {
    bigs.clear(), told.clear(), tail_pipes.clear(), better.clear(), bound.clear(), pending_token.clear();
    Big& big = bigs[1];
    big.buffer = handle<VkBuffer>(0x20), big.size = 1 << 20, big.tail.assign(1000, 7), big.due = true, big.bound = bound_state;
    tail_pipes[kLib].gen = 1;
    tail_pipes[kLib].plain = std::make_shared<Plain>();
    tail_count = 1, better_count = 0;
    updates = barriers = dispatches = plains_made = 0, last_bound = VK_NULL_HANDLE;
}
static void publish() { better[kLib] = kUnrolled, better_count = 1; }   // (build_unrolled, on its own thread)

static void wait_jobs() {
    Jobs& j = jobs();
    std::unique_lock lk(j.mu);
    j.cv.wait(lk, [&j] { return j.running == 0; });
}

int main() {
    dev.device = handle<VkDevice>(0x1);
    worker_fn = {rec_csm_worker, rec_dsm_worker, rec_dp_worker};

    const VkCommandBuffer cb = handle<VkCommandBuffer>(0x30);
    // 1. bound before the unrolled one arrived, dispatched after: the library's pipeline runs, so its tail first
    reset(1);
    cmd_bind_pipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, kLib);
    CHECK(last_bound == kLib);
    publish();
    cmd_dispatch(cb, 1, 1, 1);
    CHECK(updates > 0 && barriers == 1 && !bigs[1].due && dispatches == 1);
    CHECK(last_bound == kLib);

    // 2. the unrolled one bound: it reads no tail, so none is written and the next reader still has it due
    reset(1);
    publish();
    cmd_bind_pipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, kLib);
    CHECK(last_bound == kUnrolled);
    cmd_dispatch(cb, 1, 1, 1);
    CHECK(updates == 0 && bigs[1].due && dispatches == 1 && last_bound == kUnrolled);

    // 3. the tail cannot be read (its buffer bound without it), the unrolled one arrives between: AMD's own in its place
    reset(-1);
    cmd_bind_pipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, kLib);
    publish();
    cmd_dispatch(cb, 1, 1, 1);
    CHECK(plains_made == 1 && last_bound == kOwn && updates == 0 && dispatches == 1);

    // 4. create_compute_pipelines -> build_unrolled: wave64 layer gets 64 lanes, postpass gets queued with its
    //    requested 32 lanes, and a pass with no subgroup-size requirement keeps pNext == nullptr and ALLOW_VARYING
    reset(1);
    auto spv = std::make_shared<const std::vector<uint32_t>>(kPostpassSpv, kPostpassSpv + sizeof(kPostpassSpv) / 4);
    const VkDescriptorSetLayout dsl = handle<VkDescriptorSetLayout>(0x401);
    const VkPipelineLayout pl_lay = handle<VkPipelineLayout>(0x402);
    set_layouts[dsl] = SetLayoutInfo{};
    layouts[pl_lay] = LayoutInfo{{dsl}, {}};

    const VkShaderModule m_layer = handle<VkShaderModule>(0x701);
    const VkShaderModule m_post32 = handle<VkShaderModule>(0x702);
    const VkShaderModule m_post0 = handle<VkShaderModule>(0x703);
    modules[m_layer] = Module{3, 1, spv, "fsr4_model_test_pass1"};
    modules[m_post32] = Module{2, 1, spv, "fsr4_model_test_postpass"};
    modules[m_post0] = Module{2, 1, spv, "fsr4_model_test_postpass_nosg"};

    VkPipelineShaderStageRequiredSubgroupSizeCreateInfo sg32_a{VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO};
    sg32_a.requiredSubgroupSize = 32;
    VkPipelineShaderStageRequiredSubgroupSizeCreateInfo sg32_b{VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO};
    sg32_b.requiredSubgroupSize = 32;

    VkComputePipelineCreateInfo cis[3]{};
    for (int i = 0; i < 3; i++) {
        cis[i].sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
        cis[i].stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        cis[i].stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        cis[i].stage.flags = VK_PIPELINE_SHADER_STAGE_CREATE_ALLOW_VARYING_SUBGROUP_SIZE_BIT;
        cis[i].layout = pl_lay;
    }
    cis[0].stage.module = m_layer;  cis[0].stage.pName = "fsr4_model_test_pass1";        cis[0].stage.pNext = &sg32_a;
    cis[1].stage.module = m_post32; cis[1].stage.pName = "fsr4_model_test_postpass";     cis[1].stage.pNext = &sg32_b;
    cis[2].stage.module = m_post0;  cis[2].stage.pName = "fsr4_model_test_postpass_nosg"; cis[2].stage.pNext = nullptr;

    // Another FSR 4 version keeps the postpass on the original path.
    expanded_unroll = false;
    VkPipeline fallback{};
    CHECK(create_compute_pipelines(dev.device, VK_NULL_HANDLE, 1, &cis[1], nullptr, &fallback) == VK_SUCCESS);
    wait_jobs();
    CHECK(worker_csm_calls == 0 && pending_token.count(fallback) == 0);
    destroy_pipeline(dev.device, fallback, nullptr);
    sync_pipes.clear();
    real_dp_calls = 0;
    expanded_unroll = true;

    // A suppressed context passes through without queueing unroll jobs.
    suppressed = true;
    VkPipeline untuned{};
    CHECK(create_compute_pipelines(dev.device, VK_NULL_HANDLE, 1, &cis[0], nullptr, &untuned) == VK_SUCCESS);
    wait_jobs();
    CHECK(worker_csm_calls == 0 && pending_token.count(untuned) == 0 && sync_pipes.size() == 1 && sync_pipes[0].req_lanes == 32);
    sync_pipes.clear();
    suppressed = false;

    VkPipeline created[3]{};
    CHECK(create_compute_pipelines(dev.device, VK_NULL_HANDLE, 3, cis, nullptr, created) == VK_SUCCESS);
    wait_jobs();

    CHECK(sync_pipes.size() == 3);
    CHECK(sync_pipes[0].has_req && sync_pipes[0].req_lanes == 64);
    CHECK((sync_pipes[0].stage_flags & VK_PIPELINE_SHADER_STAGE_CREATE_ALLOW_VARYING_SUBGROUP_SIZE_BIT) == 0);
    CHECK(sync_pipes[1].has_req && sync_pipes[1].req_lanes == 32);
    CHECK(!sync_pipes[2].has_req);

    CHECK(own_pipes.size() == 3);
    auto find_own = [](const char* name) -> const RecordedPipe* {
        for (const auto& r : own_pipes) if (r.entry == name) return &r;
        return nullptr;
    };
    const RecordedPipe* rp_layer = find_own("fsr4_model_test_pass1");
    const RecordedPipe* rp_post32 = find_own("fsr4_model_test_postpass");
    const RecordedPipe* rp_post0 = find_own("fsr4_model_test_postpass_nosg");
    CHECK(rp_layer && rp_layer->has_req && rp_layer->req_lanes == 64);
    CHECK(rp_layer && (rp_layer->stage_flags & VK_PIPELINE_SHADER_STAGE_CREATE_ALLOW_VARYING_SUBGROUP_SIZE_BIT) == 0);
    CHECK(rp_post32 && rp_post32->has_req && rp_post32->req_lanes == 32);
    CHECK(rp_post32 && (rp_post32->stage_flags & VK_PIPELINE_SHADER_STAGE_CREATE_ALLOW_VARYING_SUBGROUP_SIZE_BIT) == 0);
    CHECK(rp_post0 && !rp_post0->has_req);
    CHECK(rp_post0 && (rp_post0->stage_flags & VK_PIPELINE_SHADER_STAGE_CREATE_ALLOW_VARYING_SUBGROUP_SIZE_BIT) != 0);

    // 5. worker dispatch isolation (L14) & two-tier headroom (L11)
    CHECK(worker_csm_calls == 3 && worker_dsm_calls == 3);
    CHECK(real_csm_calls == 0 && real_dsm_calls == 0 && real_dp_calls == 0);
    CHECK(kBuildHeadroom == (8ull << 30) && kCompactHeadroom == (256ull << 20) && kCompactUnrollWords == 60000);
    CHECK(headroom_wants.size() == 3);
    for (uint64_t w : headroom_wants) CHECK(w == kCompactHeadroom);
    // (256 MiB only for a compact build by the expanded unroller on the compilers that were measured)
    CHECK(build_want(true, kCompactUnrollWords) == kCompactHeadroom);
    CHECK(build_want(true, kCompactUnrollWords + 1) == kBuildHeadroom);
    CHECK(build_want(false, kCompactUnrollWords) == kBuildHeadroom);
    compact_builds = false;
    CHECK(build_want(true, kCompactUnrollWords) == kBuildHeadroom);
    compact_builds = true;

    // 6. handle reuse & stale token cancellation (L13)
    const VkPipeline kReuse = handle<VkPipeline>(0x9999);
    {
        std::lock_guard lk(mu);
        pending_token[kReuse] = 500;
    }
    destroy_pipeline(dev.device, kReuse, nullptr);
    {
        std::lock_guard lk(mu);
        CHECK(pending_token.count(kReuse) == 0);
        // (driver reuses the same handle for a brand-new context with token 501)
        pending_token[kReuse] = 501;
    }
    const int dp_before = worker_dp_calls;
    VkComputePipelineCreateInfo job_ci = cis[1];
    job_ci.pNext = nullptr, job_ci.stage.pNext = nullptr;
    { std::lock_guard lk(jobs().mu); jobs().running++; }
    build_unrolled(kReuse, 500, spv, "fsr4_model_test_postpass", job_ci, 32, handle<VkPipelineLayout>(0x601), {}, true);
    {
        std::lock_guard lk(mu);
        CHECK(worker_dp_calls == dp_before + 1);
        CHECK(better.count(kReuse) == 0);
        CHECK(pending_token.count(kReuse) == 1 && pending_token[kReuse] == 501);
    }
    { std::lock_guard lk(jobs().mu); jobs().running++; }
    build_unrolled(kReuse, 501, spv, "fsr4_model_test_postpass", job_ci, 32, handle<VkPipelineLayout>(0x601), {}, true);
    {
        std::lock_guard lk(mu);
        CHECK(better.count(kReuse) == 1);
        CHECK(pending_token.count(kReuse) == 0);
    }

    // 7. direct-unroll path when fsr4_arrays_to_buffer == false (AMD LLPC INT8 Lite):
    //    no Big tail growth/upload, selective wave64 (pass1/postpass 64, pass2 32), direct unroll via kind&4,
    //    better[original] swap, and compact <= 60k-word headroom builds at 256 MiB available commit memory.
    bigs.clear(), big_of.clear(), cur = 0, modules.clear(), tail_pipes.clear(), better.clear(), bound.clear(), pending_token.clear();
    tail_count = 0, better_count = 0;
    updates = barriers = dispatches = plains_made = 0, last_bound = VK_NULL_HANDLE;
    sync_pipes.clear(), own_pipes.clear(), headroom_wants.clear();
    arrays_to_buffer_on = false;
    postpass_wave64 = true;
    set_lite(true);
    expanded_unroll = true;
    compact_builds = true;
    suppressed = false;
    mock_avail = 256ull << 20;

    VkBufferCreateInfo bci{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
    bci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
    bci.size = 128ull << 20;
    VkBuffer buf_big = VK_NULL_HANDLE, buf_lite = VK_NULL_HANDLE;
    CHECK(create_buffer(dev.device, &bci, nullptr, &buf_big) == VK_SUCCESS);
    CHECK(last_cb_size == (128ull << 20) && (last_cb_usage & VK_BUFFER_USAGE_TRANSFER_DST_BIT) == 0);
    bci.size = 24ull << 20;
    CHECK(create_buffer(dev.device, &bci, nullptr, &buf_lite) == VK_SUCCESS);
    CHECK(last_cb_size == (24ull << 20) && (last_cb_usage & VK_BUFFER_USAGE_TRANSFER_DST_BIT) == 0);
    CHECK(bigs.empty() && big_of.empty());

    auto make_mod = [&](const uint32_t* words, size_t byte_size) {
        VkShaderModuleCreateInfo mci{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        mci.codeSize = byte_size, mci.pCode = words;
        VkShaderModule out = VK_NULL_HANDLE;
        CHECK(create_shader_module(dev.device, &mci, nullptr, &out) == VK_SUCCESS);
        return out;
    };
    const VkShaderModule dm_p1 = make_mod(kPass1Spv, sizeof kPass1Spv);
    const VkShaderModule dm_p2 = make_mod(kPass2Spv, sizeof kPass2Spv);
    const VkShaderModule dm_post = make_mod(kPostpassSpv, sizeof kPostpassSpv);
    const VkShaderModule dm_written = make_mod(kWrittenSpv, sizeof kWrittenSpv);
    CHECK(modules.count(dm_p1) == 1 && (modules[dm_p1].kind & 2) == 0 && (modules[dm_p1].kind & 1) != 0 && (modules[dm_p1].kind & 4) != 0);
    CHECK(modules.count(dm_p2) == 1 && (modules[dm_p2].kind & 2) == 0 && (modules[dm_p2].kind & 1) == 0 && (modules[dm_p2].kind & 4) != 0);
    CHECK(modules.count(dm_post) == 1 && (modules[dm_post].kind & 2) == 0 && (modules[dm_post].kind & 1) != 0 && (modules[dm_post].kind & 4) != 0);
    CHECK(modules.count(dm_written) == 0 || (modules[dm_written].kind & (2 | 4)) == 0);

    VkPipelineShaderStageRequiredSubgroupSizeCreateInfo dsg[3]{};
    VkComputePipelineCreateInfo dcis[3]{};
    const VkShaderModule dmods[3] = {dm_p1, dm_p2, dm_post};
    const char* dnames[3] = {"fsr4_model_test_pass1", "fsr4_model_test_pass2", "fsr4_model_test_postpass"};
    for (int i = 0; i < 3; i++) {
        dsg[i].sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO;
        dsg[i].requiredSubgroupSize = 32;
        dcis[i].sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
        dcis[i].stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        dcis[i].stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        dcis[i].stage.module = dmods[i];
        dcis[i].stage.pName = dnames[i];
        dcis[i].stage.pNext = &dsg[i];
        dcis[i].layout = pl_lay;
    }
    VkPipeline dpipes[3]{};
    CHECK(create_compute_pipelines(dev.device, VK_NULL_HANDLE, 3, dcis, nullptr, dpipes) == VK_SUCCESS);
    wait_jobs();
    CHECK(tail_pipes.empty() && tail_count.load() == 0);
    CHECK(sync_pipes.size() == 3);
    CHECK(sync_pipes[0].req_lanes == 64 && sync_pipes[1].req_lanes == 32 && sync_pipes[2].req_lanes == 64);
    CHECK(own_pipes.size() == 3 && better_count.load() == 3);
    const RecordedPipe* dp1 = find_own("fsr4_model_test_pass1");
    const RecordedPipe* dp2 = find_own("fsr4_model_test_pass2");
    const RecordedPipe* dpost = find_own("fsr4_model_test_postpass");
    CHECK(dp1 && dp1->has_req && dp1->req_lanes == 64);
    CHECK(dp2 && dp2->has_req && dp2->req_lanes == 32);
    CHECK(dpost && dpost->has_req && dpost->req_lanes == 64);
    CHECK(headroom_wants.size() == 3);
    for (uint64_t w : headroom_wants) CHECK(w == (256ull << 20));
    // Swapping better[original] cleanly on bind with zero tail upload on dispatch
    for (int i = 0; i < 3; i++) {
        CHECK(better.count(dpipes[i]) == 1);
        cmd_bind_pipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, dpipes[i]);
        CHECK(last_bound == better[dpipes[i]]);
        cmd_dispatch(cb, 1, 1, 1);
    }
    CHECK(updates == 0 && barriers == 0 && plains_made == 0 && dispatches == 3);

    // Below 256 MiB available commit memory, compact build is skipped safely
    mock_avail = (256ull << 20) - 1;
    own_pipes.clear();
    VkPipeline low_mem_pipe = VK_NULL_HANDLE;
    CHECK(create_compute_pipelines(dev.device, VK_NULL_HANDLE, 1, &dcis[1], nullptr, &low_mem_pipe) == VK_SUCCESS);
    wait_jobs();
    CHECK(own_pipes.empty() && better.count(low_mem_pipe) == 0);
    mock_avail = 16ull << 30;

    // 8. make_context suppress lifting: AMD INT8 Lite (stand-in, forced, native) is tuned; non-AMD / RX_VK_FSR4_TUNE=0 untouched
    {
        const MockContext standin_amd = eval_make_context_tune(true, true, FSR4_MODEL_AUTO, fsr4_models::MODEL_UNKNOWN);
        CHECK(!suppressed.load() && standin_amd.tuned && fsr4_models::last_selected == fsr4_models::SELECT_LITE);

        const MockContext forced_amd = eval_make_context_tune(true, false, FSR4_MODEL_LITE, fsr4_models::MODEL_INT8);
        CHECK(!suppressed.load() && forced_amd.tuned && fsr4_models::last_selected == fsr4_models::SELECT_LITE);

        const MockContext native_lite = eval_make_context_tune(true, false, FSR4_MODEL_AUTO, fsr4_models::MODEL_LITE);
        CHECK(!suppressed.load() && native_lite.tuned && fsr4_models::last_selected == fsr4_models::SELECT_AUTO);

        const MockContext non_amd_or_off = eval_make_context_tune(false, true, FSR4_MODEL_AUTO, fsr4_models::MODEL_UNKNOWN);
        CHECK(suppressed.load() && !non_amd_or_off.tuned);

        const MockContext auto_off = eval_make_context_tune(false, false, FSR4_MODEL_AUTO, fsr4_models::MODEL_INT8);
        CHECK(suppressed.load() && !auto_off.tuned);
    }

    // 9. Auto -> Lite model switch on RDNA 1/2 (arrays_to_buffer_on=true): begin_context() clears cur so Lite's smaller
    //    (<= 64 MiB) buffer never binds Lite's shaders against the prior live Auto context's > 64 MiB Big tail.
    {
        bigs.clear(), big_of.clear(), cur = 0, next_gen = 1, modules.clear();
        arrays_to_buffer_on = true;
        postpass_wave64 = false;
        suppressed = false;
        set_lite(false);
        VkBufferCreateInfo abci{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
        abci.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        abci.size = 128ull << 20;
        VkBuffer auto_big = VK_NULL_HANDLE;
        CHECK(create_buffer(dev.device, &abci, nullptr, &auto_big) == VK_SUCCESS);
        CHECK(cur == 1 && bigs.count(1) == 1 && bigs[1].tail.empty());
        const size_t tail_before = bigs[1].tail.size();
        // Switch Auto -> Lite before Context 1 is destroyed (as prepare() does before release()/temporal_later):
        const MockContext lite_ctx = eval_make_context_tune(true, false, FSR4_MODEL_LITE, fsr4_models::MODEL_INT8);
        CHECK(!suppressed.load() && lite_ctx.tuned && cur == 0 && bigs.count(1) == 1);
        abci.size = 24ull << 20;
        VkBuffer lite_buf = VK_NULL_HANDLE;
        CHECK(create_buffer(dev.device, &abci, nullptr, &lite_buf) == VK_SUCCESS);
        CHECK(cur == 0 && bigs.count(1) == 1);
        const VkShaderModule lm_p2 = make_mod(kPass2Spv, sizeof kPass2Spv);
        const VkShaderModule lm_post = make_mod(kPostpassSpv, sizeof kPostpassSpv);
        CHECK(modules.count(lm_p2) == 1 && (modules[lm_p2].kind & 2) == 0 && (modules[lm_p2].kind & 4) != 0);
        CHECK(modules.count(lm_post) == 1 && (modules[lm_post].kind & 2) == 0 && (modules[lm_post].kind & 4) != 0);
        CHECK(bigs[1].tail.size() == tail_before);
    }

    // 10. Non-4.1.2 (expanded_unroll=false) with postpass_wave64=true: postpass gets Wave64 (kind=1|4) but must NOT be
    //     sent to spirv_unroll_legacy (legacy unroller is for network layers only).
    {
        bigs.clear(), big_of.clear(), cur = 0, modules.clear(), tail_pipes.clear(), better.clear(), pending_token.clear();
        tail_count = 0, better_count = 0;
        own_pipes.clear(), sync_pipes.clear();
        arrays_to_buffer_on = false;
        postpass_wave64 = true;
        set_lite(true);
        expanded_unroll = false;
        compact_builds = true;
        suppressed = false;
        const VkShaderModule np_post = make_mod(kPostpassSpv, sizeof kPostpassSpv);
        CHECK(modules.count(np_post) == 1 && (modules[np_post].kind & 1) != 0 && (modules[np_post].kind & 4) != 0);
        VkPipelineShaderStageRequiredSubgroupSizeCreateInfo nsg{VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_REQUIRED_SUBGROUP_SIZE_CREATE_INFO};
        nsg.requiredSubgroupSize = 32;
        VkComputePipelineCreateInfo nci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
        nci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        nci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        nci.stage.module = np_post;
        nci.stage.pName = "fsr4_model_test_postpass";
        nci.stage.pNext = &nsg;
        nci.layout = pl_lay;
        const int wc_before = worker_csm_calls;
        VkPipeline np_pipe = VK_NULL_HANDLE;
        CHECK(create_compute_pipelines(dev.device, VK_NULL_HANDLE, 1, &nci, nullptr, &np_pipe) == VK_SUCCESS);
        wait_jobs();
        CHECK(worker_csm_calls == wc_before && own_pipes.empty() && pending_token.count(np_pipe) == 0 && better.count(np_pipe) == 0);
        CHECK(sync_pipes.size() == 1 && sync_pipes[0].req_lanes == 64);
    }

    return fails ? 1 : 0;
}
'''


def block(source, marker):
    start = source.index(marker)
    end = source.index("{", start) + 1
    depth = 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


def rename_spv_entry(raw_bytes, new_name):
    words = list(struct.unpack("<%dI" % (len(raw_bytes) // 4), raw_bytes))
    out = list(words[:5])
    i = 5
    while i < len(words):
        n, op = words[i] >> 16, words[i] & 0xFFFF
        ins = words[i:i + n]
        if op == 15 and n > 3 and ins[1] == 5:   # OpEntryPoint GLCompute
            # Keep execution model, entry id, and interface ids after the NUL-terminated name
            name_end = 3
            while name_end < n:
                b = struct.pack("<I", ins[name_end])
                name_end += 1
                if b"\0" in b:
                    break
            enc = new_name.encode("utf-8") + b"\0"
            while len(enc) % 4:
                enc += b"\0"
            name_words = list(struct.unpack("<%dI" % (len(enc) // 4), enc))
            iface = ins[name_end:]
            new_ins = [0, ins[1], ins[2]] + name_words + iface
            new_ins[0] = (len(new_ins) << 16) | 15
            out.extend(new_ins)
        else:
            out.extend(ins)
        i += n
    return ", ".join(str(w) for w in out)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default=os.environ.get("CXX") or "g++")
    p.add_argument("--headers", required=True)
    a = p.parse_args()
    src = (ROOT / "gpu/vk/vk_fsr4.cpp").read_text(encoding="utf-8")
    tune = block(src, "namespace tune {")
    make_ctx = block(src, "std::shared_ptr<Context> make_context(")
    mc_start = make_ctx.index("const bool standin =")
    mc_end = make_ctx.index(";", make_ctx.index("c->tuned =")) + 1
    make_ctx_tune = make_ctx[mc_start:mc_end]
    # (the per-command-buffer record of binds: the map, and the type of its entries where it has one of its own)
    bound = re.search(r"(?:struct Bind \{.*?\n\};\n)?std::unordered_map<VkCommandBuffer, \w+> bound;", tune, re.S)
    if not bound:
        raise SystemExit("FAIL: tune::bound not found in gpu/vk/vk_fsr4.cpp")
    bound = bound.group(0)
    consts = "\n".join(line for line in re.findall(r"^constexpr [^;]+;.*$", tune, re.M) if "kTail" not in line)
    buffer_hooks = "\n".join(block(tune, sig) for sig in (
        "void forget_locked(",
        "VKAPI_ATTR VkResult VKAPI_CALL create_buffer(",
        "VKAPI_ATTR void VKAPI_CALL destroy_buffer(",
    ))
    module_hooks = block(tune, "VKAPI_ATTR VkResult VKAPI_CALL create_shader_module(")
    layout_helpers = "\n".join(block(tune, sig) for sig in ("bool layout_copy_locked(", "bool make_layout("))
    hooks = "\n".join(block(tune, "VKAPI_ATTR void VKAPI_CALL " + name + "(") for name in ("cmd_bind_pipeline", "cmd_dispatch"))
    postpass_bytes = (ROOT / "tests/fsr4_tune/postpass.spv").read_bytes()
    layer_bytes = (ROOT / "tests/fsr4_tune/layer.spv").read_bytes()
    written_bytes = (ROOT / "tests/fsr4_tune/written.spv").read_bytes()
    postpass_init = ", ".join(str(w) for w in struct.unpack("<%dI" % (len(postpass_bytes) // 4), postpass_bytes))
    pass1_init = rename_spv_entry(layer_bytes, "fsr4_model_test_pass1")
    pass2_init = rename_spv_entry(layer_bytes, "fsr4_model_test_pass2")
    written_init = ", ".join(str(w) for w in struct.unpack("<%dI" % (len(written_bytes) // 4), written_bytes))

    code = (DRIVER
            .replace("/* POSTPASS_SPV */", postpass_init)
            .replace("/* PASS1_SPV */", pass1_init)
            .replace("/* PASS2_SPV */", pass2_init)
            .replace("/* WRITTEN_SPV */", written_init)
            .replace("/* WORKER_DISPATCH */", block(tune, "struct WorkerDispatch {") + " worker_fn;")
            .replace("/* BIG */", block(tune, "struct Big {") + ";")
            .replace("/* SET_LAYOUT_INFO */", block(tune, "struct SetLayoutInfo {") + ";")
            .replace("/* LAYOUT_INFO */", block(tune, "struct LayoutInfo {") + ";")
            .replace("/* LAYOUT_COPY */", block(tune, "struct LayoutCopy {") + ";")
            .replace("/* MODULE */", block(tune, "struct Module {") + ";")
            .replace("/* PLAIN */", block(tune, "struct Plain {") + ";")
            .replace("/* TAILPIPE */", block(tune, "struct TailPipe {") + ";")
            .replace("/* BOUND */", bound)
            .replace("/* JOBS */", block(tune, "struct Jobs {") + ";")
            .replace("/* JOBS_FN */", block(tune, "Jobs& jobs()"))
            .replace("/* CONSTS */", consts)
            .replace("/* BEGIN_CONTEXT */", block(tune, "void begin_context("))
            .replace("/* BUFFER_HOOKS */", buffer_hooks)
            .replace("/* MODULE_HOOKS */", module_hooks)
            .replace("/* LAYOUT_HELPERS */", layout_helpers)
            .replace("/* UNROLLED_LANES */", block(tune, "uint32_t unrolled_lanes("))
            .replace("/* BUILD_UNROLLED */", block(tune, "uint64_t build_want(") + "\n" + block(tune, "void build_unrolled("))
            .replace("/* CREATE_PIPES */", block(tune, "VKAPI_ATTR VkResult VKAPI_CALL create_compute_pipelines("))
            .replace("/* DESTROY_PIPE */", block(tune, "VKAPI_ATTR void VKAPI_CALL destroy_pipeline("))
            .replace("/* HOOKS */", hooks)
            .replace("/* MAKE_CONTEXT_TUNE */", make_ctx_tune))
    with tempfile.TemporaryDirectory(prefix="fsr4-bind-") as tmp:
        cpp, exe = Path(tmp) / "bind.cpp", Path(tmp) / "bind.exe"
        cpp.write_text(code, encoding="utf-8")
        extra = ["-static"] if os.name == "nt" else ["-pthread"]
        subprocess.run([a.cxx, "-std=c++17", "-O1", "-Wall", "-Wextra", "-Werror", "-Wno-missing-field-initializers",
                        "-I" + a.headers, "-I" + str(ROOT / "gpu/vk"), str(cpp), "-o", str(exe)] + extra, check=True)
        r = subprocess.run([str(exe)], capture_output=True, text=True)
        if r.returncode:
            raise SystemExit("FAIL: FSR 4's hooks:\n" + r.stdout + r.stderr)
    print("PASS: FSR 4's bind/dispatch, subgroup-size preservation (wave64 layer -> 64, postpass -> 32 / none), "
          "two-tier headroom, worker dispatch isolation, and handle-reuse token cancellation all hold")


if __name__ == "__main__":
    main()
