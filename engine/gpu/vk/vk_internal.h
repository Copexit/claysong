// The Vulkan back end's shared state (gpu/vk).
#pragma once

#include <cstdint>
#include <cstdio>
#include <array>
#include <atomic>
#include <mutex>
#include <string>
#include <vector>

#include "vk_loader.h"
#include "vk_api.h"
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "compat/claysong_env.h"
#endif
#include "device_policy.h"
#include "gpu_choice.h"
#include "vk_live_flags.h"   // (LF_COUNT sizes inline arrays: a new flag rebuilds every object, so this line changes with it; last: RX_VK_FRAME_DUMP_N)

#if defined(_MSC_VER) && (defined(_M_X64) || defined(_M_IX86))
#include <intrin.h>
#define CLAYSONG_RDTSC() ((uint64_t)__rdtsc())
#define CLAYSONG_PAUSE() _mm_pause()
#elif defined(__x86_64__) || defined(__i386__)
#include <x86intrin.h>
#define CLAYSONG_RDTSC() ((uint64_t)__rdtsc())
#define CLAYSONG_PAUSE() _mm_pause()
#elif defined(__aarch64__)
static inline uint64_t claysong_arm64_rdtsc() {
    uint64_t v;
    __asm__ __volatile__("mrs %0, cntvct_el0" : "=r"(v));
    return v;
}
#define CLAYSONG_RDTSC() claysong_arm64_rdtsc()
#define CLAYSONG_PAUSE() __asm__ __volatile__("isb" ::: "memory")
#endif

typedef struct VmaAllocation_T* VmaAllocation;   // (vk_mem_alloc.h's handle)

namespace mkwvk {

extern std::vector<std::string> gpu_device_names;
extern std::vector<gpu_choice::Card> gpu_device_cards;   // (the same GPUs' models, for the row's saved card: gpu_choice.h)
extern const MkwVkHost* host;
void logf(const char* fmt, ...);
// (claysong) A line at another level than info, as host/hos.h's hos_log_at: "[trace] " leads its text, after the host's thread tag
enum LogLevel : int { log_error, log_warn, log_info, log_debug, log_trace };
void logf_at(LogLevel level, const char* fmt, ...);
void new_refused();                       // (vk_main.cpp: the renderer's new_handler)
void new_refuse_test(int64_t presents);   // (vk_main.cpp: HOS_TEST_ALLOC_REFUSE's allocation, at the replay's present)
void queue_flush_locked();   // (vk_replay.cpp, batch_submits: held submits out; dev.present_mu held)
void queue_flush();          // (the same, taking dev.present_mu)
std::pair<VkSemaphore, uint64_t> replay_last_submitted_rec_tl_locked();   // (vk_replay.cpp; dev.present_mu held, after queue_flush_locked)
uint64_t replay_rec_seq_fence_upper_bound();                              // (vk_replay.cpp; allocated rec_seq + open recording)
void replay_request_cmd_pool_release();                                   // (vk_replay.cpp; W104 RELEASE_RESOURCES on next pool reset)
uint64_t replay_rec_timeline_completed();                                 // (vk_replay.cpp; completed rec_timeline value, or UINT64_MAX if none)
bool replay_flush_upload(VkCommandBuffer& cur, bool sync = false);   // (vk_replay.cpp: submits the recording's upload command buffer chunk and advances cur; sync=true waits on fence and resets pool)
void replay_upload_begin();                       // (vk_replay.cpp: lazily begins the recording's upload command buffer before its first command)
int part_adaptive_mode();                         // (vk_main.cpp, RX_VK_PART_ADAPTIVE: 0 off, 1 on, 2 check; HOS_AB-wired)
void part_adaptive_close();                       // (vk_replay.cpp: logs RX_VK_PART_ADAPTIVE=check summary at window close)
bool spv_dump_wants_key(uint64_t key);            // (vk_shader.cpp: true when RX_VK_DUMP_SPV_DIR + RX_VK_DUMP_SPV_KEYS match key)
// (claysong) held submits out, then vkDeviceWaitIdle with the present queue's lock taken too (dev.present_mu held): the device's
// every queue is synchronized by the host around it
void device_wait_idle_locked();
bool device_idle_for_probe_locked();
// (claysong) why the swapchain is SDR though the Insert menu's HDR is on (Device::hdr_sdr_why): no VK_EXT_swapchain_colorspace;
// HDR off in Windows' display settings; HDR on there but the driver lists no HDR10 surface
// (docs/user/common-issues.md); the display lists none and the system's setting is not known (Linux, or a Windows that doesn't say);
// the Headset row on (vk_headset.h on: its picture is the SDR one).
// hdr_sdr_count: how many, for the log's and the menu's line for each
enum HdrSdrWhy : int { hdr_sdr_none, hdr_sdr_no_extension, hdr_sdr_os_off, hdr_sdr_driver, hdr_sdr_unknown, hdr_sdr_headset, hdr_sdr_count };

/// (claysong) What a queue's lock tells the recorder thread (vk_recorder.h queue_lock_event, installed by vk_replay.cpp; null:
/// nothing, as in the checks): 0 before the lock is taken (lock(), not try_lock()), 3 when it is held by another and the thread
/// blocks for it, 1 once it is taken, 2 before it is let go
inline void (*queue_lock_hook)(int phase, bool settles) = nullptr;
/// (claysong) A queue's lock: a std::mutex that says when it is taken and let go (queue_lock_hook). With RX_VK_RECORDER_PARTS the
/// recorder thread makes a part's submit under dev.present_mu itself: a thread about to take that lock first waits until the parts
/// handed to the recorder are submitted (settles: the queue's order), and a thread holding any queue lock never waits for a
/// recorder that waits for it (docs/dev/reference/threads.md, The hand-off by part)
struct QueueMutex {
    std::mutex m;
    const bool settles = true;
    QueueMutex() = default;
    explicit QueueMutex(bool s) : settles(s) {}
    void lock() {
        if (queue_lock_hook) queue_lock_hook(0, settles);
        if (!m.try_lock()) {
            if (queue_lock_hook) queue_lock_hook(3, settles);
            m.lock();
        }
        if (queue_lock_hook) queue_lock_hook(1, settles);
    }
    /// (no wait for the parts: a try is not to block. Its caller waits for them itself where the queue's order needs it:
    /// vk_dlssg.cpp dlssg_shutdown, before its tries)
    bool try_lock() {
        if (!m.try_lock()) return false;
        if (queue_lock_hook) queue_lock_hook(1, settles);
        return true;
    }
    void unlock() {
        if (queue_lock_hook) queue_lock_hook(2, settles);
        m.unlock();
    }
};

struct Device {
    VkInstance instance = VK_NULL_HANDLE;
    VkPhysicalDevice physical = VK_NULL_HANDLE;
    VkPhysicalDeviceProperties props{};
    VkPhysicalDeviceMemoryProperties memory{};
    VkPhysicalDeviceFeatures features{};
    VkDevice device = VK_NULL_HANDLE;
    uint32_t queue_family = 0;
    VkQueue queue = VK_NULL_HANDLE;
    // extensions in use
    bool mesh_shader = false, mesh_queries = false, external_memory_host = false, external_memory_fd = false, dma_buf_import = false, pipeline_library = false,
         graphics_pipeline_library = false, custom_border_color = false, dynamic_state3 = false,
         depth_clip_control = false, null_descriptor = false, robust_image_access2 = false, pipeline_robustness = false, index_uint8 = false, push_descriptor = false,
         conditional_rendering = false, occlusion_precise = false, host_query_reset = false, provoking_vertex = false, vertex_divisor = false, stencil_export = false, memory_budget = false,
         checkpoints = false,   // (RX_VK_CHECKPOINTS: VK_NV_device_diagnostic_checkpoints)
         buffer_marker = false, // (RX_VK_CHECKPOINTS=1 without the NV extension: VK_AMD_buffer_marker, AMD and Intel)
         device_fault = false,  // (VK_EXT_device_fault: what a lost device faulted on)
         sparse_images = false, // (sparse resident 2D images on the queue: the terrain's huge arrays)
         sparse_buffers = false, // (sparse-bound buffers on the queue: a pool imported as several dma-bufs)
         sparse_binding = false,
         sparse_residency_buffer = false,
         sparse_residency_aliased = false,
         sparse_residency_non_resident_strict = false,
         view_2d_of_3d = false, // (VK_EXT_image_2d_view_of_3d: a 3D texture a 2D sample instruction reads)
         memory_priority = false, // (VK_EXT_memory_priority with its feature, asked for by RX_VK_MEMORY_PRIORITY: vk_vma.cpp)
         coop_matrix = false,   // (VK_KHR_cooperative_matrix with its feature)
         native_mma = false,    // (HMMA on it: the cooperative matrix test passed, vk_coopmat.cpp)
         // (claysong) VK_VALVE_shader_mixed_float_dot_product with shaderMixedFloatDotProductFloat16AccFloat32: the software
         // multiplies' Dot2 form (mma_software.h; v_dot2_f32_f16 on RADV, RDNA 2 and later)
         mixed_dot_f16 = false,
         maintenance5 = false;  // (VK_KHR_maintenance5 with A1B5G5R5 sampled and rendered to: NVN's RGB5A1 as is)
    bool float_atomic_add = false;   // (claysong) VK_EXT_shader_atomic_float's shaderBufferFloat32AtomicAdd: the translator's float adds
    bool pipe_exec_props = false;    // (RX_VK_IR3_STATS=1: VK_KHR_pipeline_executable_properties enabled on device)
    bool ir3_disasm = false;         // (RX_VK_IR3_DISASM=<key file>|all: the same extension, the listed programs' ir3 written out: vk_draw.cpp)
    bool eds3_polygon = false, eds3_clamp = false, eds3_blend = false, eds3_a2c = false;
    bool swapchain_colorspace = false;   // (claysong) VK_EXT_swapchain_colorspace: HDR10 surfaces are listed
    bool hdr = false;                    // (claysong) the swapchain is HDR10 (ST 2084, Rec. 2020): framegen_hdr writes it
    // (claysong) why it is SDR with HDR on, for the log and the menu's hint: written by create_swapchain and read by the menu on
    // the presenting thread both (menu_record), as hdr is
    HdrSdrWhy hdr_sdr_why = hdr_sdr_none;
    bool mesh_fallback = false;   // (claysong) no VK_EXT_mesh_shader: task and mesh programs as compute shaders (vk_shader.cpp)
    bool task_mesh_fallback = false;
    bool mesh_only_fallback = false;   // (the Windows RDNA 2 workaround includes mesh-only programs)
    bool mesh_capable = false;    // (claysong) the card has task and mesh shaders, whatever the Mesh shaders mode this run uses
                                  // (mesh_shader): the Quality preset Auto (this PC)'s tier, vk_main.cpp auto_profile
    bool uses_mesh_fallback(bool has_task) const {
        return mesh_fallback || (task_mesh_fallback && (has_task || mesh_only_fallback));
    }
    VkPhysicalDeviceVulkan12Features vk12{};
    VkPhysicalDeviceVulkan13Features vk13{};
    VkPhysicalDeviceFloatControlsProperties float_controls{};   // (the float execution modes shaders may declare: make_profile)
    VkShaderStageFlags subgroup_stages = 0;   // (subgroupSupportedStages: the stages subgroup operations may be used in)
    VkSubgroupFeatureFlags subgroup_ops = 0;  // (supportedOperations: shuffle relative, quad, etc.)
    VkShaderStageFlags sg32_stages = 0;   // (stages that run at 32 lanes when asked: the size the translated programs assume)
    uint32_t subgroup_min = 0;            // (the fewest lanes a stage can be held to: fallback_lanes.h)
    uint32_t subgroup_size = 32, subgroup_max = 32;   // (the lanes a stage not pinned runs at, and the most it can have)
    uint32_t max_workgroup_subgroups = 0;   // (maxComputeWorkgroupSubgroups: a workgroup held to 32 lanes has at most 32 times this)
    bool sg64_compute = false;              // (Turnip: compute stages can be pinned to 64 lanes via requiredSubgroupSize=64)
    uint32_t max_mesh_groups = UINT32_MAX;   // (the workgroups {x, 1, 1} a native mesh draw may ask for: sim_turf_max_records)
    VkDriverId driver_id{};
    bool radv_gcn = false;   // (claysong) RADV on a GCN 1-4 card (GFX6-8: RX 400/500, R9 2xx/3xx/Fury): fallback_size_policy.h
    // (claysong) what create_device learnt of this PC and the defaults it gets by it (device_policy.h); driver is what facts'
    // driver_info points into. Here and not in vk_state.h, which is part of the translator's stamp
    VkPhysicalDeviceDriverProperties driver{};
    DeviceFacts facts{};
    DevicePolicy policy{};
    uint32_t max_push_descriptors = 0;
    uint32_t max_push_constants = 0;
    uint32_t max_vertex_divisor = 0;   // (maxVertexAttribDivisor, with dev.vertex_divisor)
    // no window (HOS_HEADLESS): presents go to an image of their own, which RX_VK_SHOTS can write out
    bool offscreen = false;
    // the window
    VkSurfaceKHR surface = VK_NULL_HANDLE;
    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    uint64_t swapchain_generation = 0;   // (under the presentation lock)
    VkFormat swap_format = VK_FORMAT_UNDEFINED;
    bool swap_readable = false;   // (the swapchain's images take TRANSFER_SRC: RX_VK_FRAME_DUMP reads the window's image back)
    VkExtent2D swap_extent{};
    std::vector<VkImage> swap_images;
    // (claysong) how many of its images may be held acquired at once with no acquire timeout: the count less the surface's
    // minImageCount (the Vulkan spec's limit). vk_framegen.cpp's present ahead holds two
    std::atomic<uint32_t> swap_spare{0};
    // (claysong) present_image's frame slots while frame generation runs, as create_swapchain made the chain for frame
    // generation's sets (present_slots_for: 3, or a slot per frame of two sets where the chain is made for two)
    std::atomic<uint32_t> swap_slots{3};
    std::vector<VkImageView> swap_views;   // (claysong) a view of each, for the painter's overlays (VK_NULL_HANDLE: none)
    std::vector<VkImageView> swap_storage_views;   // Wave 163: storage views of swapchain images for direct compute present (VK_NULL_HANDLE: none)
    VkFormat swap_view_format = VK_FORMAT_UNDEFINED;   // (their format: the UNORM one of an sRGB swapchain when it can be)
    bool swap_mutable = false;   // (VK_KHR_swapchain_mutable_format: an sRGB swapchain's images viewed as UNORM)
    std::vector<VkSemaphore> swap_rendered;   // present waits belong to acquired images, not frame slots
    QueueMutex present_mu;   // (the swapchain: presents and resizes; the replay's queue's submits)
    std::atomic<uint64_t> swap_resize{0};   // (a new window size, width << 32 | height: the next present makes the swapchain)
    // (claysong) the window is closing (mkwvk_close_asked, host/display.c, host/posix/display_sdl.c): the close retires the
    // swapchain itself and drains every presenter, so after that there is nothing to present to and present_image must not
    // make a new chain. Only a close sets this (a window closed by the compositor's own death takes the lost-surface path)
    std::atomic<bool> closing{false};
    // (claysong) a queue of a compute family for vkQueuePresentKHR alone (vk_main.cpp create_device).
    // VK_NULL_HANDLE: presents go on `queue` under present_mu. Its own lock: taken after present_mu, never before it
    VkQueue present_queue = VK_NULL_HANDLE;
    bool present_queue_supported = false;
    QueueMutex present_queue_mu{false};
    uint32_t present_family = 0;   // (present_queue's family, the swapchain's images shared with it)
    // (claysong) the presenter thread's use of the swapchain (vk_replay.cpp presenter_loop): held over its present call, which it
    // makes on the presents' own queue under that queue's lock (present_mu or present_queue_mu), so taken after both, never before
    QueueMutex presenter_queue_mu{false};
    bool present_wait = false;   // (VK_KHR_present_id + VK_KHR_present_wait enabled: the presenter waits for each present to be shown)
    VkPresentModeKHR swap_mode = VK_PRESENT_MODE_FIFO_KHR;   // (the swapchain's present mode, as made)
    bool workgroup_explicit_layout = false, workgroup_8bit = false, workgroup_16bit = false;
    bool load_store_op_none = false;
    bool unused_attachments = false;
    bool shader_draw_parameters = false;
    bool subgroup_uniform_control_flow = false;
    // Wave 111 (RX_VK_PHONE_VRS, opt-in default off): hardware VRS (VK_KHR_fragment_shading_rate)
    bool vrs_enabled = false;
    uint32_t vrs_w = 1;
    uint32_t vrs_h = 1;
};
extern Device dev;

/// (claysong) Windows Intel's compiler (igvk64, UHD and Arc) faults when two threads hand it shaders at once (four compute
/// pipelines can freeze the PC; on a UHD, a read of address 0x170 inside igvk64 during the first scene's compiles, outside
/// guarded_graphics). One thread enters vkCreateShaderModule and vkCreate*Pipelines.
/// Other vendors, and Intel on other systems, are not held. The Intel shader compiles row's Side by side, its Auto on
/// the Arc B-series (intel_compiles.h: where side by side was measured): side by side.
/// ask: a create that compiles nothing (VK_PIPELINE_CREATE_FAIL_ON_PIPELINE_COMPILE_REQUIRED_BIT), on the replay thread so a
/// draw or dispatch never waits for a compile. It never waits here either: while a worker holds the gate, busy is set and
/// the caller answers VK_PIPELINE_COMPILE_REQUIRED (cold) without asking the driver.
/// (The UHD's 0x170 read was the pipeline cache's data fetched beside builds, #252, which pcache_fetch_lock keeps apart
/// on its own: the preparation's graphics builds pass the gate on Auto from driver 101.9175, IntelPrepareLane below.)
bool intel_compiles_side_by_side();   // (vk_menu.cpp: the row as this run started with it)
bool intel_quick_compute();   // (vk_menu.cpp: the Intel quick compute builds row, as it is now: vk_draw.cpp compute_optimize)
inline bool intel_gate_on() {
#ifdef _WIN32
    static const bool on = [] {
        if (dev.props.vendorID == 0x8086 && intel_compiles_side_by_side())   // (said once: which it is shows in every log)
            logf("vk: Intel's compiler is entered side by side (Intel shader compiles row: Side by side, its Auto on the Arc "
                 "B-series)");
        return !intel_compiles_side_by_side() && dev.props.vendorID == 0x8086;
    }();
    return on;
#else
    return false;
#endif
}
/// (claysong) The shader preparation's threads (vk_draw.cpp prepare_run, precompile_warm, precompile_run) while they build:
/// where intel_prepare_open, their graphics pipelines and shader modules pass the gate side by side (intel_compiles.h
/// intel_prepare_side_by_side_chosen: on Auto from driver 101.9175, #1706, #2011). Their compute pipelines still take it
inline thread_local bool intel_prepare_lane_on = false;
struct IntelPrepareLane {
    bool was = intel_prepare_lane_on;
    explicit IntelPrepareLane(bool on = true) { intel_prepare_lane_on = was || on; }   // (on false: as it was)
    ~IntelPrepareLane() { intel_prepare_lane_on = was; }
    IntelPrepareLane(const IntelPrepareLane&) = delete;
    IntelPrepareLane& operator=(const IntelPrepareLane&) = delete;
};
bool intel_prepare_side_by_side();   // (menu/intel.cpp: the row as this run started with it, the GPU and its driver)
/// Whether the preparation's graphics builds pass a gate that is on (said once)
inline bool intel_prepare_open() {
    static const bool open = [] {
        const bool o = intel_gate_on() && intel_prepare_side_by_side();
        if (o)
            logf("vk: Intel's compiler is given the shader preparation's graphics pipelines side by side (Intel shader "
                 "compiles row: Auto, driver 101.9175 or newer); its compute pipelines and play one at a time");
        return o;
    }();
    return open;
}
struct IntelDriverGate {
    std::unique_lock<std::mutex> hold;
    bool busy = false;
    /// prepare_ok: a graphics pipeline or a shader module, which a preparation thread builds side by side where
    /// intel_prepare_open (never a compute pipeline)
    explicit IntelDriverGate(bool ask = false, bool prepare_ok = false) {
        if (!intel_gate_on()) return;
        if (prepare_ok && intel_prepare_lane_on && intel_prepare_open()) return;
        static std::mutex mu;
        static std::once_flag once;
        std::call_once(once, [] {
            logf("vk: Intel's compiler is entered by one thread (the Intel shader compiles row: Side by side)");
        });
        if (ask) {
            hold = std::unique_lock<std::mutex>(mu, std::try_to_lock);
            busy = !hold.owns_lock();
        } else {
            hold = std::unique_lock<std::mutex>(mu);
        }
    }
};

/// (claysong) Whether a stage of this many invocations runs at 32 lanes (pin_subgroup, profile_pinned, profile_graphics): one
/// the GPU pins, and for a stage with a workgroup (compute, task, mesh) 32-lane subgroups that cover it, at most
/// requiredSubgroupSize * maxComputeWorkgroupSubgroups invocations (VUID-VkPipelineShaderStageCreateInfo-pNext-02756), a
/// limit the spec sets no minimum for. The default, 64: a task or mesh workgroup has 63 threads at most (a 6-bit count), and
/// the mesh fallback runs the same workgroups as compute shaders
inline bool pins_32(VkShaderStageFlags stage, uint64_t invocations = 64) {
    if (!(dev.sg32_stages & stage)) return false;
    const VkShaderStageFlags workgroup = VK_SHADER_STAGE_COMPUTE_BIT | VK_SHADER_STAGE_TASK_BIT_EXT | VK_SHADER_STAGE_MESH_BIT_EXT;
    return !(stage & workgroup) || invocations <= 32ull * dev.max_workgroup_subgroups;
}

/// (claysong) Where a storage buffer binding starts: the address rounded down to this, the shaders' offsets counted from there
/// (vk_shader.cpp make_profile / host_info, the translator's ssbo_align_mask; vk_draw.cpp's descriptor writer). At least 16
/// bytes, whatever the device allows: the translator reads 8- and 16-byte accesses through vector views (offset >> 3, >> 4),
/// exact only while a binding starts on a 16-byte boundary. At AMD's 4 bytes an aligned access could start at any word of the
/// binding and the view read the vector before it: the game's light colours shifted (green lighting, cyan sky). Found for Lichii
/// (zortos293/Lichii#295, Fritchii 57ed438cd, from Matt Artist and sharkiix); NVIDIA's own alignment is 16 already
inline uint64_t storage_binding_align() {
    return dev.props.limits.minStorageBufferOffsetAlignment > 16 ? dev.props.limits.minStorageBufferOffsetAlignment : 16;
}

/// A range of guest memory as the GPU sees it: a buffer (an imported pool), the offset in it, and its device address
struct BufferRef {
    VkBuffer buffer = VK_NULL_HANDLE;
    uint64_t offset = 0, size = 0;
    VkDeviceAddress address = 0;
    explicit operator bool() const {
        return buffer != VK_NULL_HANDLE;
    }
};
bool memory_init();                                   // vk_memory.cpp
/// (vk_memory.cpp memory_table_cover, RX_VK_GP_TABLE) a storage buffer's pages in the guest page table: they already gave its memory,
/// were made to, were made to over another binding's this submission, or cannot be: outside the table's windows (or no address),
/// or the binding reads a copy rather than a pool's memory or its mirror's
enum class TableCover : uint8_t { Held, Written, Conflict, Outside, Copy };
TableCover memory_table_cover(uint64_t gpu, uint64_t n, uint64_t address);
void page_table_check_close();   // (vk_draw.cpp: RX_VK_GP_TABLE's last line, the GPU waited for with =2)
void present_probe_close();   // (vk_replay.cpp: RX_VK_PRESENT_PROBE's lines queued written, its file closed; at the window's close)
bool present_probe_has_resources();  // (present_image_mu held, after close)
void present_probe_retire();  // (after probe close, with present_image_mu held and the device successfully idle)
void memory_cpu_owned(uint64_t guest, uint64_t size);   // (claysong: words the replay writes on the CPU, left out of write-backs)
int wb_cpu_words_fast_mode();                            // (vk_main.cpp: RX_VK_WB_CPU_WORDS_FAST, live via host->ab_value)
void cpu_words_fast_close();                             // (vk_memory.cpp: RX_VK_WB_CPU_WORDS_FAST=check close summary)
// (claysong) The replay's own CPU writes of guest memory, by GPU address: every one goes through guest_cpu_write (or, for a
// write made in pieces, host->gpu_write and then guest_cpu_wrote over the whole range), so that the write-back diff's shadows
// hear of it before this submission's write-back (vk_memory.cpp, "the write-back's diff"). tests/test_wb_diff_cpu_writes.py
int guest_cpu_write(uint64_t gpu, const void* src, uint64_t n);
void guest_cpu_wrote(uint64_t gpu, uint64_t n);
void memory_table_begin();                         // (claysong: a recording's page table changes held back for its upload commands)
bool memory_table_flush();
uint64_t memory_guest_pages();                        // (claysong: the device address of guest memory's page table, 0: none)
bool sparse_bda_active();
bool sparse_bda_compute_on();
bool sparse_bda_stamp_on();
bool sparse_bda_compute_stamp_on();
uint64_t memory_sparse_bda_gen();
void memory_sparse_bda_push_data(uint64_t deltas[7], uint64_t& zero_page_bda, uint64_t& sink_page_bda);

inline bool env_android_default_on(const char* name) {
#ifdef __ANDROID__
    return env_on_or(name, 1);
#else
    return env_on_or(name, 0);
#endif
}
inline bool cpu_fast_master_on() {
    static const bool on = env_android_default_on("RX_VK_CPU_FAST");
    return on;
}
inline bool cpu_feature_on(const char* name) {
    const char* m = std::getenv("RX_VK_CPU_FAST");
    if (m && *m && env_value_off(m)) return false;
    const char* v = std::getenv(name);
    if (v && *v) return !env_value_off(v);
    return cpu_fast_master_on();
}
inline bool cpu_prog_l1_on() {
    static const bool on = cpu_feature_on("RX_VK_CPU_PROG_L1");
    return on;
}
inline bool cpu_desc_memo_on() {
    static const bool on = cpu_feature_on("RX_VK_CPU_DESC_MEMO");
    return on;
}
inline bool cpu_replay_fast_on() {
    static const bool on = cpu_feature_on("RX_VK_CPU_REPLAY_FAST");
    return on;
}
inline bool cpu_dyn_vb_fast_on() {
    static const bool on = cpu_feature_on("RX_VK_CPU_DYN_VB_FAST");
    return on;
}
inline bool cpu_present_settled_on() {
    static const bool on = cpu_feature_on("RX_VK_CPU_PRESENT_SETTLED");
    return on;
}
inline bool mem_new_reclaim_on() {
    static const bool on = env_android_default_on("RX_VK_MEM_NEW_RECLAIM");
    return on;
}
inline bool mem_pcache_turnip_on() {
    static const bool on = env_android_default_on("RX_VK_MEM_PCACHE_TURNIP");
    return on;
}
inline bool mem_shader_reclaim_on() {
    static const bool on = env_android_default_on("RX_VK_MEM_SHADER_RECLAIM");
    return on;
}
inline bool drop_spirv_modules_on() {
    static const bool on = env_android_default_on("RX_VK_DROP_SPIRV_MODULES");
    return on;
}
inline bool shrink_bss_tls_on() {
    static const bool on = env_android_default_on("RX_VK_SHRINK_BSS_TLS");
    return on;
}
inline bool lazy_mod_variants_on() {
    static const bool on = env_android_default_on("RX_VK_W79_LAZY_MOD_VARIANTS");
    return on;
}
inline bool placed_unback_on() {
    static const bool on = env_android_default_on("RX_VK_W79_PLACED_UNBACK");
    return on;
}
inline bool mem_uma_trim_on() {
    static const bool on = env_android_default_on("RX_VK_MEM_UMA_TRIM");
    return on;
}
inline bool mem_pageout_gate_on() {
    static const bool on = env_android_default_on("RX_VK_MEM_PAGEOUT_GATE");
    return on;
}
inline bool mem_compact_pools_on() {
    static const bool on = env_android_default_on("RX_VK_MEM_COMPACT_POOLS");
    return on;
}
inline bool w74_mdi_opt_on() {
    static const bool on = env_android_default_on("RX_VK_W74_MDI_OPT");
    return on;
}
inline bool w74_wrote_image_barrier_on() {
    static const bool on = env_android_default_on("RX_VK_W74_WROTE_IMAGE_BARRIER");
    return on;
}
inline bool w74_zero_alloc_on() {
    static const bool on = env_android_default_on("RX_VK_W74_ZERO_ALLOC");
    return on;
}
inline bool unused_attachments_on() {
    static const bool on = env_android_default_on("RX_VK_UNUSED_ATTACHMENTS");
    return on;
}
inline bool w75_early_z_ro_on() {
    static const bool on = env_android_default_on("RX_VK_W75_EARLY_Z_RO");
    return on;
}
inline bool w75_single_mip_lod_on() {
    static const bool on = env_android_default_on("RX_VK_W75_SINGLE_MIP_LOD");
    return on;
}
inline bool w76_lazy_cs_barrier_on() {
    static const bool on = env_android_default_on("RX_VK_W76_LAZY_CS_BARRIER");
    return on;
}
inline bool w76_fb_slots_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W76_FB_SLOTS_FIX");
    return on;
}
inline bool w76_hw3_burst_on() {
    return live_flag(LF_W76_HW3_BURST) != 0;
}
inline bool w83_tex_pressure_cap_on() {
    static const bool on = env_android_default_on("RX_VK_W83_TEX_PRESSURE_CAP");
    return on;
}
inline bool w83_placed_fine_slice_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PLACED_FINE_SLICE");
    return on;
}
inline bool w83_async_pageout_on() {
    static const bool on = env_android_default_on("RX_VK_W83_ASYNC_PAGEOUT");
    return on;
}
inline bool w83_staging_no_sync_on() {
    static const bool on = env_android_default_on("RX_VK_W83_STAGING_NO_SYNC");
    return on;
}
inline bool w83_neon_unswizzle_on() {
    static const bool on = env_android_default_on("RX_VK_W83_NEON_UNSWIZZLE");
    return on;
}
inline bool w83_par_layers_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PAR_LAYERS");
    return on;
}
inline bool w83_gpu_comp_unswizzle_on() {
    static const bool on = env_android_default_on("RX_VK_W83_GPU_COMP_UNSWIZZLE");
    return on;
}
inline bool w83_defer_before_create_on() {
    static const bool on = env_android_default_on("RX_VK_W83_DEFER_BEFORE_CREATE");
    return on;
}
inline bool w83_memo_pinpoint_on() {
    static const bool on = env_android_default_on("RX_VK_W83_MEMO_PINPOINT");
    return on;
}
inline bool w83_compact_unlock_on() {
    static const bool on = env_android_default_on("RX_VK_W83_COMPACT_UNLOCK");
    return on;
}
inline bool w76_hw3_mesh_conv_on() {
    static const bool on = env_android_default_on("RX_VK_W76_HW3_MESH_CONV");
    return on;
}
inline bool w76_hw3_depth_stencil_on() {
    static const bool on = env_android_default_on("RX_VK_W76_HW3_DEPTH_STENCIL");
    return on;
}
inline bool w76_hw4_pass_dirty_texs_on() {
    static const bool on = env_android_default_on("RX_VK_W76_HW4_PASS_DIRTY_TEXS");
    return on;
}
inline bool w76_hw4_color_dont_care_on() {
    static const bool on = env_android_default_on("RX_VK_W76_HW4_COLOR_DONT_CARE");
    return on;
}
inline bool w78_hw1_prefix_on() {
    return live_flag(LF_W78_HW1_PREFIX) != 0;
}
inline bool w78_mdi_unblock_on() {
    return live_flag(LF_W78_MDI_UNBLOCK) != 0;
}
inline bool w82_mdi_unblock_on() {
    static const bool on = env_android_default_on("RX_VK_W82_MDI_UNBLOCK");
    return on;
}
inline bool w82_shadow_strip_info_on() {
    static const bool on = env_android_default_on("RX_VK_W82_SHADOW_STRIP_INFO");
    return on;
}
inline bool w82_nonmain_pass_opt_on() {
    static const bool on = env_android_default_on("RX_VK_W82_NONMAIN_PASS_OPT");
    return on;
}
inline bool w82_fix_lazy_early_z_ro_on() {
    static const bool on = env_on_or("RX_VK_W82_FIX_LAZY_EARLY_Z_RO", 0);
    return on;
}
inline bool w83_gmem_pass_restore_on() {
    static const bool on = env_on_or("RX_VK_W83_GMEM_PASS_RESTORE", 0);
    return on;
}
inline bool w83_burst_disp_ind_on() {
    static const bool on = env_on_or("RX_VK_W83_BURST_DISP_IND", 0);
    return on;
}
int64_t w83_total_draws();
uint32_t w83_fs_fuse_mode();
inline bool w82_cfb_overlap_on() {
    static const bool on = env_android_default_on("RX_VK_W82_CFB_OVERLAP");
    return on;
}
inline bool w82_xfer_overwrite_elide_on() {
    static const bool on = env_android_default_on("RX_VK_W82_XFER_OVERWRITE_ELIDE");
    return on;
}
inline bool w82_gpl_pure_opt1_on() {
    static const bool on = env_android_default_on("RX_VK_W82_GPL_PURE_OPT1");
    return on;
}
enum class DepthBatchMode : uint8_t {
    DepthOnly = 0,
    Color = 1,
    OccMdi = 2,
    LayeredShadow = 3,
};

inline bool w82_occ_mdi_on() {
    static const bool on = env_android_default_on("RX_VK_W82_OCC_MDI");
    return on;
}
inline bool w82_color_mdi_fs_c4_on() {
    static const bool on = env_android_default_on("RX_VK_W82_COLOR_MDI_FS_C4");
    return on;
}
inline bool w82_mdi_streams_mesh_on() {
    static const bool on = env_android_default_on("RX_VK_W82_MDI_STREAMS_MESH");
    return on;
}
inline bool w82_synth_zprepass_on() {
    static const bool on = env_android_default_on("RX_VK_W82_SYNTH_ZPREPASS");
    return on;
}
inline bool w82_layered_shadow_mdi_on() {
    static const bool on = env_android_default_on("RX_VK_W82_LAYERED_SHADOW_MDI");
    return on;
}
inline bool w84d_bda_vpull_fix_on() {
    static const bool on = env_on_or("RX_VK_W84D_BDA_VPULL_FIX", 0);
    return on;
}
inline bool w84d_color_mdi_set1_on() {
    static const bool on = env_android_default_on("RX_VK_W84D_COLOR_MDI_SET1");
    return on;
}
inline bool w84d_occ_mdi_wake_on() {
    static const bool on = env_on_or("RX_VK_W84D_OCC_MDI_WAKE", 0);
    return on;
}
inline bool w84d_zpre_wake_on() {
    static const bool on = env_on_or("RX_VK_W84D_ZPRE_WAKE", 0);
    return on;
}
void w84d_note_bda_vpull_draws(uint32_t draws);
void w84d_note_bda_quant_prog();
void w84d_note_occ_woken_draws(uint32_t draws);
void w84d_note_op5_fast_skip();
void w84d_note_set1_mdi_draws(uint32_t draws);
void w84d_note_fb_ready_saved();
void w84d_note_layered_view_cached();
void w84d_log_frame(uint64_t label_f);
struct NvnState;
bool depth_batch_pending_depth_clear(NvnState& s, float& out_d, uint32_t& out_s,
                                     uint32_t& out_dm, uint32_t& out_sm);
inline bool w84_main_zprepass_on() {
    static const bool on = env_on("RX_VK_W84M_MAIN_ZPREPASS");
    return on;
}
inline bool w85_async_pipe_shield_on() {
    static const bool on = env_android_default_on("RX_VK_W85_ASYNC_PIPE_SHIELD");
    return on;
}
inline bool w85_cpu_affinity_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W85_CPU_AFFINITY_FIX");
    return on;
}
inline bool w85_cpu_desc_fast_on() {
    static const bool on = env_android_default_on("RX_VK_W85_CPU_DESC_FAST");
    return on;
}
inline bool w85_cpu_draw_packet_on() {
    static const bool on = env_android_default_on("RX_VK_W85_CPU_DRAW_PACKET");
    return on;
}
inline bool w85_cpu_prof_split_on() {
    static const bool on = env_android_default_on("RX_VK_W85_CPU_PROF_SPLIT");
    return on;
}
inline bool w85_cpu_scan_slice_on() {
    static const bool on = env_android_default_on("RX_VK_W85_CPU_SCAN_SLICE");
    return on;
}
inline bool w85_pan_tex_hysteresis_on() {
    static const bool on = env_android_default_on("RX_VK_W85_PAN_TEX_HYSTERESIS");
    return on;
}
inline bool w85_part_coalesce_on() {
    static const bool on = env_android_default_on("RX_VK_W85_PART_COALESCE");
    return on;
}
inline bool w85_placed_lockfree_slice_on() {
    static const bool on = env_android_default_on("RX_VK_W85_PLACED_LOCKFREE_SLICE");
    return on;
}
inline bool w86_burst_unsplit_on() {
    static const bool on = env_on("RX_VK_W86_BURST_UNSPLIT");
    return on;
}
inline bool w86_occ_hybrid_vram_on() {
    static const bool on = env_on("RX_VK_W86_OCC_HYBRID_VRAM");
    return on;
}
inline bool w88_mesh_pack2_burst_on() {
    static const bool on = env_on("RX_VK_W88_MESH_PACK2_BURST");
    return on;
}
inline bool w88_uma_tex_cap_on() {
    static const bool on = env_android_default_on("RX_VK_W88_UMA_TEX_CAP");
    return on;
}
inline bool w89_depth_mdi_unblock_on() {
    static const bool on = env_android_default_on("RX_VK_W89_DEPTH_MDI_UNBLOCK");
    return on;
}
inline bool w89_cubemap_memo_wake_on() {
    static const bool on = env_android_default_on("RX_VK_W89_CUBEMAP_MEMO_WAKE");
    return on;
}
inline bool w85_placed_trim_on() {
    static const bool on = env_on("RX_VK_W85_PLACED_TRIM");
    return on;
}
inline bool w89_glue_cs_overlap_on() {
    return live_flag(LF_W89_GLUE_CS_OVERLAP) != 0;
}
inline bool w89_tour_stability_on() {
    static const bool on = env_on("RX_VK_W89_TOUR_STABILITY");
    return on;
}
struct W89Telemetry {
    std::atomic<uint64_t> vsubo_c5c6_mdi{0};
    std::atomic<uint64_t> memo_ub_hits{0};
    std::atomic<uint64_t> cs_unpoison_skip{0};
    std::atomic<uint64_t> dlayout_kept_w89{0};
    std::atomic<uint64_t> la_kept_w89{0};
};
inline W89Telemetry& w89_stats() {
    static W89Telemetry s;
    return s;
}
inline bool w90_mesh_pack2_fixed_on() {
    static const bool on = env_on("RX_VK_W90_MESH_PACK2_FIXED");
    return on;
}
inline bool w90_fullscreen_fuse_on() {
    static const bool on = env_android_default_on("RX_VK_W90_FULLSCREEN_FUSE");
    return on;
}
inline bool w90_cpu_sub15ms_on() {
    static const bool on = env_android_default_on("RX_VK_W90_CPU_SUB15MS");
    return on;
}
inline bool w90_cs_unif_wake_on() {
    static const bool on = env_on("RX_VK_W90_CS_UNIF_WAKE");
    return on;
}
inline bool w91_cubemap_memo_on() {
    static const bool on = env_android_default_on("RX_VK_W91_CUBEMAP_MEMO");
    return on;
}
inline bool w91_mesh_dead_attr_on() {
    static const bool on = env_android_default_on("RX_VK_W91_MESH_DEAD_ATTR");
    return on;
}
inline bool w91_cpu_desc_memo_on() {
    static const bool on = env_android_default_on("RX_VK_W91_CPU_DESC_MEMO");
    return on;
}
inline bool w91_vs_ubo_wake_on() {
    static const bool on = env_android_default_on("RX_VK_W91_VS_UBO_WAKE");
    return on;
}
inline bool w92_cs_ubo_safe_on() {
    static const bool on = env_on("RX_VK_W92_CS_UBO_SAFE");
    return on;
}
inline bool w93_fb_burst_expand_on() {
    static const bool on = env_android_default_on("RX_VK_W93_FB_BURST_EXPAND");
    return on;
}
inline bool w93_cs_pack2_fp16_on() {
    static const bool on = env_on("RX_VK_W93_CS_PACK2_FP16");
    return on;
}
inline bool w94_ondemand_pipes_on() {
    static const bool on = env_android_default_on("RX_VK_W94_ONDEMAND_PIPES");
    return on;
}
inline bool w94_region_flush_on() {
    static const bool on = env_android_default_on("RX_VK_W94_REGION_FLUSH");
    return on;
}
inline bool w94_occ_fixed_opt_on() {
    static const bool on = env_android_default_on("RX_VK_W94_OCC_FIXED_OPT");
    return on;
}
inline bool w94_occ_large_pass_on() {
    static const bool on = env_android_default_on("RX_VK_W94_OCC_LARGE_PASS");
    return on;
}
inline bool w94_tiered_zero_oh_on() {
    static const bool on = env_android_default_on("RX_VK_W94_TIERED_ZERO_OH");
    return on;
}
inline bool w94_cs_fb_opt_on() {
    static const bool on = env_android_default_on("RX_VK_W94_CS_FB_OPT");
    return on;
}
inline bool w94_cubemap_memo_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W94_CUBEMAP_MEMO_FIX");
    return on;
}
inline bool w95_placed_no_wake_on() {
    static const bool on = env_android_default_on("RX_VK_W95_PLACED_NO_WAKE");
    return on;
}
inline bool w95_placed_bg_gate_on() {
    static const bool on = env_on("RX_VK_W95_PLACED_BG_GATE");
    return on;
}
inline bool w95_pageout_load_on() {
    static const bool on = env_android_default_on("RX_VK_W95_PAGEOUT_LOAD");
    return on;
}
inline bool w95_occ_mdi_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W95_OCC_MDI_FIX");
    return on;
}
inline bool w95_cubemap_memo_exact_on() {
    static const bool on = env_android_default_on("RX_VK_W95_CUBEMAP_MEMO_EXACT");
    return on;
}
inline bool w95_main_span_merge_on() {
    static const bool on = env_android_default_on("RX_VK_W95_MAIN_SPAN_MERGE");
    return on;
}
inline bool w95_cs_barrier_trim_on() {
    static const bool on = env_android_default_on("RX_VK_W95_CS_BARRIER_TRIM");
    return on;
}
inline bool w96_depth_bda_mdi_on() {
    static const bool on = env_android_default_on("RX_VK_W96_DEPTH_BDA_MDI");
    return on;
}
inline bool w96_cubemap_memo_unblock_on() {
    static const bool on = env_android_default_on("RX_VK_W96_CUBEMAP_MEMO_UNBLOCK");
    return on;
}
inline bool w96_main_span_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W96_MAIN_SPAN_FIX");
    return on;
}
inline bool w96_cs_fp16_atom_opt_on() {
    static const bool on = env_android_default_on("RX_VK_W96_CS_FP16_ATOM_OPT");
    return on;
}
inline bool w96_cs_bda_stores_on() {
    static const bool on = env_android_default_on("RX_VK_W96_CS_BDA_STORES");
    return on;
}
inline bool w96_vs_varying_f16_and_mesh_on() {
    static const bool on = env_android_default_on("RX_VK_W96_VS_VARYING_F16_AND_MESH");
    return on;
}
inline bool w97_trust_nvn_cs_barrier_on() {
    static const bool on = env_on("RX_VK_W97_TRUST_NVN_CS_BARRIER");
    return on;
}
inline bool w97_fallback_mega_burst_on() {
    static const bool on = env_on("RX_VK_W97_FALLBACK_MEGA_BURST");
    return on;
}
inline bool w97_cs_pack2_and_page_cse_on() {
    static const bool on = env_android_default_on("RX_VK_W97_CS_PACK2_AND_PAGE_CSE");
    return on;
}
inline bool w97_zpre_tinyfs_mdi_on() {
    return live_flag(LF_W97_ZPRE_TINYFS_MDI) != 0;
}
inline int w159_zpre_alpha_mdi_mode() {
    return live_flag(LF_W159_ZPRE_ALPHA_MDI);
}
inline bool w159_zpre_alpha_mdi_on() {
    return w159_zpre_alpha_mdi_mode() != 0;
}
inline bool w167_depth_mdi_unblock_on() {
    return live_flag(LF_W167_DEPTH_MDI_UNBLOCK) != 0;
}
inline bool w168_pipe_zone_evict_on() {
    return live_flag(LF_W168_PIPE_ZONE_EVICT) != 0;
}
inline uint32_t w168_stream_cap_mb() {
    return (uint32_t)std::max(0, live_flag(LF_W168_STREAM_CAP_MB));
}
inline bool w98_cubemap_f122_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W98_CUBEMAP_F122_FIX");
    return on;
}
inline bool w98_rt_evict_cap_on() {
    static const bool on = env_android_default_on("RX_VK_W98_RT_EVICT_CAP");
    return on;
}
inline bool w99_cubemap_memo_fix_on() {
    static const bool on = env_android_default_on("RX_VK_W99_CUBEMAP_MEMO_FIX");
    return on;
}
// High-nibble format class bits encoded into color_types[i] when W99SmartNanGuardEnabled() is on.
// Low nibble (0x0Fu) always holds Shader::AttributeType (0..5).
inline constexpr uint8_t kColorTypeAttrMask = 0x0Fu;
inline constexpr uint8_t kColorTypeW99Valid = 0x10u;
inline constexpr uint8_t kColorTypeW99Float = 0x20u;
inline constexpr uint8_t kColorTypeW99UFloat = 0x40u;

struct W99CmRejStats {
    std::atomic<uint64_t> fmt{0};
    std::atomic<uint64_t> occ{0};
    std::atomic<uint64_t> op{0};
    std::atomic<uint64_t> empty{0};
    std::atomic<uint64_t> c3{0};
    std::atomic<uint64_t> wg{0};
    std::atomic<uint64_t> sw{0};
    std::atomic<uint64_t> meta{0};
    std::atomic<uint64_t> diff{0};
    std::atomic<uint64_t> warm{0};
    std::atomic<uint64_t> hit{0};
    // (RX_VK_CM_MEMO2, the exact face-run memo, vk_replay.cpp cm2_try: runs skipped, their draws, those of 2+ passes,
    // runs drawn; m2_miss by reason (cm2_why_name): 0 no full clear at the run's start, 1 an op the key cannot cover,
    // 2 a draw whose inputs cannot be proven, 3 a mesh or indirect draw, 4 depth or stencil read after the run, 5 limits,
    // 6 first sight, 7 inputs differ, 8 face written since its entry, 9 a later pass of a run being drawn, 10 depth target
    // changes within the run)
    std::atomic<uint64_t> m2_hit{0};
    std::atomic<uint64_t> m2_draws{0};
    std::atomic<uint64_t> m2_multi{0};
    std::atomic<uint64_t> m2_miss{0};
    std::atomic<uint64_t> m2_why[11]{};
};
inline W99CmRejStats& w99_cm_rej_stats() {
    static W99CmRejStats s;
    return s;
}
inline bool w100_tour_mem_survival_on() {
    static const bool on = env_android_default_on("RX_VK_W100_TOUR_MEM_SURVIVAL");
    return on;
}
inline bool w100_cubemap_memo_unblock_on() {
    static const bool on = env_android_default_on("RX_VK_W100_CUBEMAP_MEMO_UNBLOCK");
    return on;
}
inline bool w101_cubemap_no_clear_memo_on() {
    static const bool on = env_android_default_on("RX_VK_W101_CUBEMAP_NO_CLEAR_MEMO");
    return on;
}
inline bool w101_zone_pool_purge_on() {
    static const bool on = env_android_default_on("RX_VK_W101_ZONE_POOL_PURGE");
    return on;
}
inline bool w102_cubemap_occ_unlock_on() {
    static const bool on = env_android_default_on("RX_VK_W102_CUBEMAP_OCC_UNLOCK");
    return on;
}
inline bool w102_slim_fallback_and_zone_free_on() {
    static const bool on = env_android_default_on("RX_VK_W102_SLIM_FALLBACK_AND_ZONE_FREE");
    return on;
}
inline bool w103_cubemap_memo_max_on() {
    static const bool on = env_android_default_on("RX_VK_W103_CUBEMAP_MEMO_MAX");
    return on;
}
inline bool w103_zone_import_trim_on() {
    static const bool on = env_android_default_on("RX_VK_W103_ZONE_IMPORT_TRIM");
    return on;
}
inline bool w104_tour_vram_diet_on() {
    static const bool on = env_android_default_on("RX_VK_W104_TOUR_VRAM_DIET");
    return on;
}
inline bool w104_main_span_unsplit_on() {
    static const bool on = env_android_default_on("RX_VK_W104_MAIN_SPAN_UNSPLIT");
    return on;
}
inline bool w104_cs_memo_wake_on() {
    static const bool on = env_on_or("RX_VK_W104_CS_MEMO_WAKE", 0);
    return on;
}
inline bool w105_tour_21_seal_on() {
    static const bool on = env_on_or("RX_VK_W105_TOUR_21_SEAL", 0);
    return on;
}
inline bool w105_cs_memo_time_mask_on() {
    static const bool on = env_on_or("RX_VK_W105_CS_MEMO_TIME_MASK", 0);
    return on;
}
inline bool w106_uma_cap_slim_on() {
    static const bool on = env_android_default_on("RX_VK_W106_UMA_CAP_SLIM");
    return on;
}
inline bool w106_fb_shared_payload_on() {
    static const bool on = env_on("RX_VK_W106_FB_SHARED_PAYLOAD");
    return on;
}
inline bool w106_fb_tiered_promo_on() {
    static const bool on = env_on("RX_VK_W106_FB_TIERED_PROMO");
    return on;
}
inline bool w106_fb_zone_free_on() {
    static const bool on = env_android_default_on("RX_VK_W106_FB_ZONE_FREE");
    return on;
}
inline bool w106_vma_diet_on() {
    static const bool on = env_android_default_on("RX_VK_W106_VMA_DIET");
    return on;
}
inline bool w106_tex_cap_enforce_on() {
    static const bool on = env_android_default_on("RX_VK_W106_TEX_CAP_ENFORCE");
    return on;
}
inline bool w106_placed_slice_2m_on() {
    static const bool on = env_on_or("RX_VK_W106_PLACED_SLICE_2M", 0);
    return on;
}
inline bool w106_emerg_import_trim_on() {
    static const bool on = env_android_default_on("RX_VK_W106_EMERG_IMPORT_TRIM");
    return on;
}
inline bool w106_zone_placed_unback_on() {
    static const bool on = env_on_or("RX_VK_W106_ZONE_PLACED_UNBACK", 0);
    return on;
}
inline bool w106_no_deferred_pass_barrier_split_on() {
    static const bool on = env_on_or("RX_VK_W106_NO_DEFERRED_PASS_BARRIER_SPLIT", 0);
    return on;
}
inline bool w106_deferred_midpass_barrier_on() {
    static const bool on = env_on_or("RX_VK_W106_DEFERRED_MIDPASS_BARRIER", 0);
    return on;
}
inline bool w106_fb_pack2_fixup_overlap_on() {
    static const bool on = env_android_default_on("RX_VK_W106_FB_PACK2_FIXUP_OVERLAP");
    return on;
}
inline bool w107_placed_fine_512k_on() {
    static const bool on = env_on_or("RX_VK_W107_PLACED_FINE_512K", 0);
    return on;
}
inline bool w107_zone_placed_unback_on() {
    static const bool on = env_on_or("RX_VK_W107_ZONE_PLACED_UNBACK", 0);
    return on;
}
inline bool w107_readback_late_settle_fix_on() {
    static const bool on = env_on_or("RX_VK_W107_READBACK_LATE_SETTLE_FIX", 0);
    return on;
}
inline bool w107_par_upload_unswizzle_on() {
    static const bool on = env_on_or("RX_VK_W107_PAR_UPLOAD_UNSWIZZLE", 0);
    return on;
}
inline bool w107_zero_kb_reupload_skip_on() {
    static const bool on = env_on_or("RX_VK_W107_ZERO_KB_REUPLOAD_SKIP", 0);
    return on;
}
inline bool w107_present_reset_settled_on() {
    static const bool on = env_android_default_on("RX_VK_W107_PRESENT_RESET_SETTLED");
    return on;
}
inline bool w107_gfx_to_cs_dirty_skip_on() {
    static const bool on = env_on_or("RX_VK_W107_GFX_TO_CS_DIRTY_SKIP", 0);
    return on;
}
inline bool w108_fb_compact_slots_128_on() {
    static const bool on = env_on("RX_VK_W108_FB_COMPACT_SLOTS_128");
    return on;
}
/// RX_VK_LOAD_FAST (live, unset 1; Android only): the load throttles keyed on MemAvailable (pacing sleep, opt0, low-mem mutex,
/// W120/W162 load pageout) are gone and the others follow the load governor; 0: beta8 behaviour
inline bool load_fast_on() {
#ifdef __ANDROID__
    return live_flag(LF_LOAD_FAST) != 0;
#else
    return false;
#endif
}
/// The Samsung Heimdall headroom: RX_VK_HEIMDALL_MB (6144) minus RssAnon + VmSwap of the process, MB (/proc/self/status read
/// at most every 250 ms); -1 not known. Also moves the load governor (vk_texture.cpp)
int64_t heimdall_headroom_mb();
/// RX_VK_LOAD_FAST on and the governor fast: headroom above RX_VK_LOAD_GOV_FAST_MB (1024), until it drops below
/// RX_VK_LOAD_GOV_SAFE_MB (600). Fast: the load throttles are lifted
bool load_gov_fast();
inline bool w120_load_pageout_on() {
    static const bool on = env_android_default_on("RX_VK_W120_LOAD_PAGEOUT");
    return on;
}
inline bool w122_fb_burst_on() {
    return live_flag(LF_W122_FB_BURST) != 0;
}
inline bool w122_cs_barrier_opt_on() {
    return live_flag(LF_W122_CS_BARRIER_OPT) != 0;
}
struct W100CmPreStats {
    std::atomic<uint64_t> op_mesh{0};
    std::atomic<uint64_t> pt_off{0};
    std::atomic<uint64_t> no_clear{0};
    std::atomic<uint64_t> view_mm{0};
    std::atomic<uint64_t> layout{0};
    std::atomic<uint64_t> sparse{0};
    std::atomic<uint64_t> layers_lt6{0};
    std::atomic<uint64_t> lvl_nz{0};
    std::atomic<uint64_t> layer_hi{0};
    std::atomic<uint64_t> passed_to_w96{0};
};
inline W100CmPreStats& w100_cm_pre_stats() {
    static W100CmPreStats s;
    return s;
}
struct W104CsMemoStats {
    std::atomic<uint64_t> hits{0};
    std::atomic<uint64_t> tm_hits{0};
    std::atomic<uint64_t> probes{0};
    std::atomic<uint64_t> rej_gm{0};
    std::atomic<uint64_t> rej_cbuf{0};
    std::atomic<uint64_t> rej_ssbo{0};
    std::atomic<uint64_t> rej_img_hp{0};
    std::atomic<uint64_t> rej_pc{0};
    std::atomic<uint64_t> rej_rmw{0};
    std::atomic<uint64_t> rej_miss{0};
    std::atomic<uint64_t> rej_backoff{0};
};
inline W104CsMemoStats& w104_cs_memo_stats() {
    static W104CsMemoStats s;
    return s;
}
inline bool occ_hybrid_vram_active() {
    return w86_occ_hybrid_vram_on() || w94_occ_fixed_opt_on();
}
struct W91Telemetry {
    std::atomic<uint64_t> memo_rej_op{0};
    std::atomic<uint64_t> memo_rej_prog{0};
    std::atomic<uint32_t> memo_rej_prog_mask{0};
    std::atomic<uint64_t> memo_rej_cbuf{0};
    std::atomic<uint64_t> memo_rej_tex{0};
    std::atomic<uint64_t> memo_rej_ssbo{0};
    std::atomic<uint64_t> memo_rej_vbib{0};
    std::atomic<uint64_t> memo_rej_miss{0};
    std::atomic<uint32_t> memo_last_op{0};
    std::atomic<uint64_t> cpu_desc_cross_pool_hits{0};
};
inline W91Telemetry& w91_stats() {
    static W91Telemetry s;
    return s;
}
inline bool mesh_pack2_burst_active() {
    return w88_mesh_pack2_burst_on() || w90_mesh_pack2_fixed_on();
}
struct W90Telemetry {
    std::atomic<uint64_t> mesh_dead_attr_pruned{0};
    std::atomic<uint64_t> cpu_desc_memo_hits{0};
    std::atomic<uint64_t> spd_bloom_w90{0};
    std::atomic<uint64_t> hud_quad_w90{0};
};
inline W90Telemetry& w90_stats() {
    static W90Telemetry s;
    return s;
}
struct W86S1Telemetry {
    std::atomic<uint64_t> burst_unsplits{0};
    std::atomic<uint64_t> med_arena_hits{0};
    std::atomic<uint64_t> occ_vram_draws{0};
    std::atomic<uint64_t> occ_frustum_culled{0};
    std::atomic<uint64_t> occ_giant_hwq{0};
    std::atomic<uint64_t> occ_rej_off{0};
    std::atomic<uint64_t> occ_rej_ovf{0};
    std::atomic<uint64_t> occ_rej_elig{0};
    std::atomic<uint64_t> occ_rej_single{0};
    std::atomic<uint64_t> occ_rej_loop{0};
};
inline W86S1Telemetry& w86_s1_stats() {
    static W86S1Telemetry s;
    return s;
}
void w86_s1_log_frame(uint64_t label_f);
struct W85CpuTelemetry {
    std::atomic<uint64_t> pin_noop{0};
    std::atomic<uint64_t> pin_total{0};
    std::atomic<uint64_t> fast_draw{0};
    std::atomic<uint64_t> ub_env_kept{0};
    std::atomic<uint64_t> slotgen_kept{0};
    std::atomic<uint64_t> rt_hit{0};
    std::atomic<uint64_t> rt_total{0};
    std::atomic<uint64_t> mdi_op5_skip{0};
    std::atomic<uint64_t> slice_saved_bytes{0};
    std::atomic<uint64_t> quick_opt0{0};
    std::atomic<uint64_t> quick_opt0_upgraded{0};
    std::atomic<uint64_t> placed_lf_hit{0};
    std::atomic<uint64_t> placed_lf_total{0};
    std::atomic<uint64_t> parts_emitted{0};
    std::atomic<uint64_t> pkts_emitted{0};
    std::atomic<uint64_t> queue_submits{0};   // (the replay's vkQueueSubmit2 calls, submit_or_retry: RX_VK_PART_MERGE's count)
};
inline W85CpuTelemetry& w85_cpu_stats() {
    static W85CpuTelemetry s;
    return s;
}
void w85_cpu_log_frame(uint64_t label_f, double frames);
void w82_note_la_kept();
void w82_note_xfer_elided(uint64_t bytes);
void w82_note_occ_mdi(uint32_t draws);
void w82_note_occ_big_skip();
void w82_note_fs_c4_mdi_draws(uint32_t draws);
void w82_note_mat_mdi_draws(uint32_t draws);
void w82_note_mesh_mdi_draws(uint32_t draws);
void w82_note_ib_coalesce();
void w82_note_zpre_run(uint32_t draws);
void w82_note_layered_shadow_passes(uint32_t passes_saved);
inline bool w83_pan_shader_pipe_smooth_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PAN_SHADER_PIPE_SMOOTH");
    return on;
}
inline bool w83_pan_readback_quick_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PAN_READBACK_QUICK");
    return on;
}
inline bool w83_pan_recorder_zero_wait_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PAN_RECORDER_ZERO_WAIT");
    return on;
}
inline bool w83_pan_async_pool_swizzle_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PAN_ASYNC_POOL_SWIZZLE");
    return on;
}
inline bool w83_pan_burst_meshconv_on() {
    static const bool on = env_on_or("RX_VK_W83_PAN_BURST_MESHCONV", 0);
    return on;
}
inline bool w83_pan_progfast_hooks_on() {
    static const bool on = env_android_default_on("RX_VK_W83_PAN_PROGFAST_HOOKS");
    return on;
}
extern std::atomic<int64_t> st_w83_cache_probe_hits;
extern std::atomic<int64_t> st_w83_hot_mod_hits;
extern std::atomic<int64_t> st_w83_hurry_skips;
extern std::atomic<int64_t> st_w83_late_settle_saved;
extern std::atomic<int64_t> st_w83_inv_quick_late;
extern std::atomic<int64_t> st_w83_acq_settled;
extern std::atomic<int64_t> st_w83_async_buf_reaps;
extern std::atomic<int64_t> st_w83_bg_pool_placed;
extern std::atomic<int64_t> st_w83_wb_swiz_deferred;
extern std::atomic<int64_t> st_w83_op48_continued;
extern std::atomic<int64_t> st_w83_med_arena_hits;
extern std::atomic<int64_t> st_w83_meshconv_cross_cb;
extern std::atomic<int64_t> st_w83_progfast_ubo_hits;
extern std::atomic<int64_t> st_w83_memo_woken;
extern std::atomic<int64_t> st_w83_rt_pad_reuse;
void w83_pan_log_frame(uint64_t frame_no);
inline bool w84c_cs_wave_overlap_on() {
    static const bool on = env_android_default_on("RX_VK_W84C_CS_WAVE_OVERLAP");
    return on;
}
inline bool w84c_fb_task_coalesce_on() {
    static const bool on = env_on_or("RX_VK_W84C_FB_TASK_COALESCE", 0);
    return on;
}
inline bool w84c_glue_sgsr_drain_on() {
    static const bool on = env_android_default_on("RX_VK_W84C_GLUE_SGSR_DRAIN");
    return on;
}
inline bool w84c_hud_quad_batch_on() {
    static const bool on = env_android_default_on("RX_VK_W84C_HUD_QUAD_BATCH");
    return on;
}
inline bool w84c_shadow_span_pool_on() {
    static const bool on = env_android_default_on("RX_VK_W84C_SHADOW_SPAN_POOL");
    return on;
}
inline bool w84c_spd_memo_unblock_on() {
    static const bool on = env_android_default_on("RX_VK_W84C_SPD_MEMO_UNBLOCK");
    return on;
}
extern std::atomic<uint64_t> st_w84c_cs_pack2_batched;
extern std::atomic<uint64_t> st_w84c_fb_pipe_sorts;
extern std::atomic<uint64_t> st_w84c_fb_mconv_coalesced;
extern std::atomic<uint64_t> st_w84c_fb_pack2_batched;
extern std::atomic<uint64_t> st_w84c_sgsr_fast;
extern std::atomic<uint64_t> st_w84c_pool_clr_saved;
extern std::atomic<uint64_t> st_w84c_spd_fusions;
extern std::atomic<uint64_t> st_w84c_bloom_fusions;
extern std::atomic<uint64_t> st_w84c_hud_quad_draws;
extern std::atomic<uint64_t> st_w84c_shd_spans_saved;
extern std::atomic<uint64_t> st_w84c_shd_alias_hits;
void w84c_log_frame(uint64_t frame_no);
inline bool w78_prune_dead_draws_on() {
    return live_flag(LF_W78_PRUNE_DEAD_DRAWS) != 0;
}
inline bool w79_barrier_quirk_opt_on() {
    static const bool on = env_android_default_on("RX_VK_W79_BARRIER_QUIRK_OPT");
    return on;
}
inline bool w79_subres_dirty_on() {
    static const bool on = env_android_default_on("RX_VK_W79_SUBRES_DIRTY");
    return on;
}
inline bool w79_lrz_cull_stencil_on() {
    static const bool on = env_android_default_on("RX_VK_W79_LRZ_CULL_STENCIL");
    return on;
}
inline bool w79_robust_tighten_on() {
    static const bool on = env_android_default_on("RX_VK_W79_ROBUST_TIGHTEN");
    return on;
}
inline bool android_opt0_upgrade_on() {
    static const bool on = env_android_default_on("RX_VK_ANDROID_OPT0_UPGRADE");
    return on && !load_fast_on();   // (RX_VK_LOAD_FAST: no opt0 upgrade, Turnip ignores opt0 anyway)
}
inline bool fb_tiered_arena_on() {
    static const bool on = env_android_default_on("RX_VK_FB_TIERED_ARENA");
    return on;
}
inline bool w79_compute_mesh_on() {
    static const bool on = env_android_default_on("RX_VK_W79_COMPUTE_MESH");
    return on;
}
inline bool w79_cs_barrier_overlap_on() {
    static const bool on = [] {
        const char* const e = getenv("RX_VK_W79_CS_BARRIER_OVERLAP");
        return (e && *e) ? !env_value_off(e) : w79_compute_mesh_on();
    }();
    return on;
}
inline bool w79_cs_pack2_indirect_on() {
    static const bool on = [] {
        const char* const e = getenv("RX_VK_W79_CS_PACK2_INDIRECT");
        return (e && *e) ? !env_value_off(e) : w79_compute_mesh_on();
    }();
    return on;
}
inline bool w79_mesh_burst_opt_on() {
    static const bool on = [] {
        const char* const e = getenv("RX_VK_W79_MESH_BURST_OPT");
        return (e && *e) ? !env_value_off(e) : w79_compute_mesh_on();
    }();
    return on;
}
inline bool w79_exact_memo_on() {
    static const bool on = env_android_default_on("RX_VK_W79_EXACT_MEMO");
    return on;
}
inline bool w79_spd_pyramid_on() {
    static const bool on = env_android_default_on("RX_VK_W79_SPD_PYRAMID");
    return on;
}
struct DrawArgs;
struct NvnState;
struct Texture;
struct W79PassMemoState;
struct W79MemoUbEntry {
    uint64_t lo = 0;
    uint64_t hi = 0;
    const uint8_t* data = nullptr;
};
bool w79_memo_pass_begin_probe(const NvnState& s, const uint8_t* p, const uint8_t* end,
                               W79PassMemoState& out, uint64_t& h0, uint64_t& h1);
bool w79_memo_hash_draw(const NvnState& sim, const W79PassMemoState& pass_info, const DrawArgs& da,
                        uint64_t& h0, uint64_t& h1, uint64_t& vb_ib_bytes, uint64_t* dedup_keys, int& dedup_n,
                        const W79MemoUbEntry* ub_ov = nullptr, size_t ub_ov_n = 0);
/// RX_VK_CM_MEMO2 (vk_replay.cpp cm2_try): a full pending clear of colour target 0 and of every aspect of the depth target
/// (the run's earlier texels are no input); mixes the targets and clear values into h0/h1. depth: the depth target or null
bool cm2_clean_slate(const NvnState& s, uint64_t& h0, uint64_t& h1, Texture*& depth, bool& stencil);
bool w79_memo_check_hit_and_discard_clear(const W79PassMemoState& st);
void w96_memo_discard_pending_clear_and_count(uint32_t draws, bool discard_clear = true);
void vma_w101_audit_stats(uint64_t* blocks_bytes, uint64_t* used_bytes, uint64_t* tex_blocks_bytes);
void memory_w101_audit_stats(uint64_t* mirrors_bytes, uint64_t* captures_bytes,
                             uint64_t* imports_bytes, uint64_t* placed_bytes);
void texture_w101_audit_stats(uint64_t* tex_bytes, uint64_t* target_pool_bytes, uint64_t* staging_bytes);
void texture_zone_pool_purge();
void memory_w102_zone_trim();
void memory_w103_zone_trim_imports(bool emerg_only = false);
void memory_w106_zone_placed_unback();
void memory_w105_zone_pageout_cold_guest();
void memory_w120_loading_guest_pageout(bool active_play = false);
void w101_vram_audit_log(const char* why, uint64_t frame_no);
void w79_memo_stamp_pass(const W79PassMemoState& st);
void w79_memo_note_ineligible(const W79PassMemoState& st);
int64_t w79_memo_skips_now();
void w79_memo_stats_log();
struct Texture;
struct W79SpdStepInfo {
    Texture* tex = nullptr;
    const nvn_tex* ntex = nullptr;
    Texture* src_tex = nullptr;
    nvn_tex src_ntex{};
    uint32_t src_level = 0, dst_level = 0, src_layer = 0, layer = 0;
    uint32_t src_w = 0, src_h = 0, dst_w = 0, dst_h = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint8_t y_flip = 0;
};
bool w79_spd_inspect_draw(const NvnState& s, const DrawArgs& da, W79SpdStepInfo& out);
bool w79_spd_dispatch_pyramid(VkCommandBuffer cmd, const W79SpdStepInfo* steps, uint32_t k_mips);
bool w82_bloom_dispatch_pyramid(VkCommandBuffer cmd, const W79SpdStepInfo* steps, uint32_t k_mips);
void w82_note_discard_512_hit();
bool w89_compute_track_is_clean();
void w82m_maybe_log_frame(uint64_t fnow);
uint32_t sampler_aniso_override();
void page_table_census_log(const char* when);         // (claysong: the guest pools outside the page table's windows, page_table_census.h)
void import_stats_log(const char* when);              // (claysong, #859: guest-memory imports made, refused by the driver, held)
void memory_sync();                                   // (at each submit: pools the game made or let go)
extern std::atomic<int> native_zstd_default;          // (LsRendererStatus.native_zstd: 1 or 2 once the device's policy is made, 0 before)
extern std::atomic<int64_t> memsync_lock_wait_ns;     // (claysong, diagnostics: time memory_sync waited for its two locks; the slow-submit line)
extern std::atomic<int64_t> memsync_part_ns[3];       // (claysong, diagnostics: submit_memory_work's memory_sync, memory_take_capture, memory_collect_written)
BufferRef gpu_buffer(uint64_t gpu, uint64_t size);   // (empty when no pool holds the range)
BufferRef gpu_buffer_if_placed(uint64_t gpu, uint64_t size);   // (non-waking: empty if deferred in placed_later)
/// A range as a binding of the replay sees it: the pool's VRAM mirror when it has one (vk_memory.cpp), else the
/// imported pool. written: the GPU may write it (copied back to guest memory at the submission's end).
BufferRef gpu_buffer_bind(uint64_t gpu, uint64_t size, bool written);
BufferRef stream_copy(const void* src, uint64_t n);   // vk_draw.cpp: bytes in the recording's stream, as a binding
/// Authored constants in the recording's stream: never recycled until its recording completes.
/// Fill mapped, then flush memory through binding.offset + binding.size before GPU use.
struct UniformUpload {
    BufferRef binding;
    uint8_t* mapped = nullptr;
    VmaAllocation memory = nullptr;
};
UniformUpload uniform_upload(uint64_t size);   // empty: no recording or no room; no history consumed
/// Changes when a read binding remembered earlier must be looked up again (a pool left, a mirror was made, a new submission)
uint64_t gpu_bind_stamp();
/// RX_VK_DESC_SPAN_FAST: per-recording toggle for 8-entry pool-span cache, non-wiping tex_desc_memo, and unchanged-UBO skip.
bool desc_span_fast_on();
/// Around each submission's recording: mirrors wanted since the last one are made (begin), what the GPU wrote into
/// mirrors goes back to guest memory (end, outside any pass, before the closing barrier)
void memory_begin_submission();
bool probe_on();                                // (claysong: vk_draw.cpp, RX_VK_PROBE)
void probe_dump_all(const char* why);
void probe_log(uint64_t frame);
void memory_end_submission(VkCommandBuffer cmd, uint64_t part = 0);   // (part: the recording cmd is, for the pages it writes back)
/// The game made a memory pool (gpu address, bytes): imported in the background, before it is used
/// RX_VK_CHECKPOINTS: the draws the GPU reached, logged once the device is lost (vk_draw.cpp)
void checkpoints_report();
/// RX_VK_CHECKPOINTS=1 (buffer markers): the markers read while the GPU stalls, the device not lost (gpu_hang_watch_start)
void checkpoints_stall_report();
/// The device is lost: that report once, then the process ends (vk_replay.cpp). why: the FATAL line, when it is not that the
/// driver returned VK_ERROR_DEVICE_LOST (a hang it never reported: gpu_hang_watch_start)
[[noreturn]] void device_lost(const char* why = nullptr);
/// The renderer cannot go on for a reason that is not the device's (vk_main.cpp: a C++ exception out of it): the FATAL
/// line why, the log written out and the process ended with exit code 3, as vk_replay.cpp's replay_fatal, which this is
[[noreturn]] void fatal_end(const char* why);
/// VK_AMD_buffer_marker's buffer, for RX_VK_CHECKPOINTS on a device without the NV checkpoints (vk_draw.cpp)
void buffer_markers_init();
void coopmat_init();   // vk_coopmat.cpp (once the device is made)
void coopmat_probe_settings(bool quad_in_all_stages);   // vk_coopmat.cpp (headless physical-device probe)
void ensure_device_props_probed();   // vk_main.cpp (one-shot physical-device probe before vk_init)
/// Whether create_device asks for VK_VALVE_shader_mixed_float_dot_product: where the software multiplies' Dot2 form can be tried,
/// by the same rules choose_software_form uses (vk_coopmat.cpp software_unroll_wanted, software_dot2_wanted: RX_VK_MMA_UNROLL,
/// RX_VK_MMA_DOT2), as whether they run in software is known only once the device is made
bool software_dot2_extension_wanted(VkDriverId driver, const VkPhysicalDeviceProperties& props);
/// A marker of another kind of GPU work (m: mirror sync, b: write-back, u: texture upload, g: GPU unswizzle; key: its
/// pool or texture), RX_VK_CHECKPOINTS
void checkpoint_mark(VkCommandBuffer cmd, uint64_t key, char kind);

void memory_pool_created(uint64_t gpu, uint64_t size);
void memory_pool_destroyed(uint64_t gpu, uint64_t size, uint32_t flags);
void memory_region_change_give_back();
bool memory_is_placed_range(uint64_t lo, uint64_t hi);
void memory_w83_placed_stats(uint64_t* bytes, uint32_t* slice_kb, uint64_t* sub_unback_n, uint64_t* sub_unback_bytes);
void register_new_reclaim(bool (*fn)(int level));
bool reaper_request_emergency_reclaim(int level, uint64_t wait_ms);
size_t pipeline_cache_emergency_drop_try();
size_t program_cache_drop_modules_try();
uint64_t memory_emergency_trim_try(bool aggressive);
void codes_trim_android();
void shader_release_thread_spare_pools();
extern std::atomic<uint64_t> g_cached_avail_bytes;
inline uint64_t memory_cached_avail_bytes() {
    return g_cached_avail_bytes.load(std::memory_order_relaxed);
}
inline int64_t memory_cached_avail_mb() {
    const uint64_t b = g_cached_avail_bytes.load(std::memory_order_relaxed);
    return b == UINT64_MAX ? -1 : (int64_t)(b >> 20);
}
extern std::atomic<uint64_t> g_cached_swap_bytes;
extern std::atomic<uint64_t> g_cached_swap_free_bytes;
extern std::atomic<int64_t> g_last_frame_draws;
extern std::atomic<int64_t> g_last_present_count;
extern std::atomic<uint64_t> g_w148_cubemap_zone_gen;
extern std::atomic<uint64_t> g_p2_cubemap_rendered_frame;
extern std::atomic<uint64_t> g_p2_cubemap_skipped_frame;
extern std::atomic<bool> g_replay_ab_arm_b;
extern std::atomic<uint32_t> g_draw_present_frame;
extern std::atomic<int64_t> g_draw_world_present;
void texture_enqueue_pageout(uint64_t gpu, uintptr_t host_lo, size_t len);
void texture_request_compact_now();
void texture_pool_destroyed(uint64_t lo, uint64_t hi);
/// Whether guest memory in [lo, hi) is in an imported pool, live or retired (the GPU may read or write it)
int memory_guest_imported(uint64_t lo, uint64_t hi);
bool memory_spill_range(uintptr_t lo, size_t n);   // (HOS_FILE_BACKED_PAGES: vk_memory.cpp)
bool memory_spilled_overlaps(uint64_t lo, uint64_t hi);
void memory_app_swap_report();   // (HOS_APP_SWAP_MB: every 600 presents, vk_memory.cpp)
void memory_stats(int64_t* mirrors, uint64_t* mirror_mb, int64_t* sync_bytes, int64_t* sync_copies, int64_t* wb_bytes);
// Page write generations (vk_memory.cpp, after totk-pc-recomp's vk_memory.c): at each submit the guest pages the CPU
// wrote since the last one (the soft write watch) are stamped with a new generation; a texture uploaded at
// generation g is stale when a page of its storage carries a newer one. GPU writes into guest memory that textures
// may be read from (storage buffers, buffer copies) are stamped the same way.
void memory_collect_written();
/// RX_VK_CAPTURE (on with the mirrors; =0 off): at a submit, on the submitting thread, the pages the CPU wrote since the
/// last one, and a copy of them as they are then; the replay stamps them and fills the mirrors from that copy
void memory_capture_submit();
/// The replay of the next submit: its capture (false: none, the pages are collected now as before)
bool memory_take_capture(uint64_t value, uint64_t completed);
int64_t memory_late_wait_ns();   // (claysong: RX_VK_FRAME_TRACE's late_wait_ms)
void take_shown_samples(double& sum_ms, int64_t& count);   // (present-to-shown confirmations since the last summary)
bool memory_capture_now(uint64_t value, uint64_t completed);   // (claysong: made and taken at once)
uint64_t memory_captures_begun();   // (claysong: how many captures have been begun so far; any thread)
// (RX_VK_MEM_CHECK=1, mem_check.h: off, each returns at once) the number of the capture this thread's last
// memory_capture_submit queued; the replay, before a take: the capture the submission's own submit made; a submission's
// memory work done
uint64_t memory_check_capture_seq();
void memory_check_expect_capture(uint64_t seq);
void memory_check_submit(uint64_t value);
void memory_check_writer(int kind, uint64_t key);   // (before a memory_stamp_gpu: what writes, mem_check::Writer, and a program's key)
/// The submission the replay records next (bindings note it: a pool's mirror is in use until it is done)
void memory_recording_value(uint64_t value, uint64_t completed);
// (claysong) The recording being made, as vk_replay.cpp numbers them (Recording::part), and the newest of them in which
// the GPU reads guest memory in place (a pool bound with no mirror, a mirror's dirty pages copied from guest memory, a
// mirror made): a CPU read of GPU results that returned before such a part let the game write what that part still reads
void memory_recording_part(uint64_t part);
uint64_t memory_in_place_part();
/// RX_VK_TEX_CAPTURE (on with the capture; =0 off): the storage of a texture uploaded from guest memory joins the
/// capture (its pool up to 256 MB, else its 2 MB regions), and what the capture took of it is kept for the uploads
void memory_note_texture_upload(uint64_t guest, uint64_t size);
/// Whether [guest, guest + n) has pages kept as a capture took them
bool memory_has_shadow(uint64_t guest, uint64_t n);
/// A read of guest memory by the replay as the submission being recorded had it: the pages a kept capture holds from
/// there (the game writes several submits ahead of the replay), the rest from guest memory. False when unreadable
bool memory_read_as_submitted(uint64_t gpu, void* dst, uint64_t n);
struct SubmittedRead { uint64_t gpu; void* dst; uint64_t n; };
void memory_read_as_submitted_many(const SubmittedRead* reads, size_t count);   // (pools_mu once for all of them)
bool pools_mirrored();   // (vk_memory.cpp mirror_on: the buffer pools have VRAM mirrors)
bool memory_sparse_wait(VkSemaphoreSubmitInfo* w);   // (vk_memory.cpp, RX_VK_MIRROR_SPARSE: a submission's wait for the sparse binds; dev.present_mu held)
void memory_drain_pending_sparse_binds();   // (PAN-W83-4: drains background-staged <=1 MB placements before dev.present_mu + memory_sparse_wait)
uint64_t memory_capture_view();          // (bumped when a capture is published or any page is stamped)
uint64_t memory_page_stamp(uint64_t gpu); // (that address's page only)
uint64_t gpu_pool_end(uint64_t gpu);   // (claysong) where the memory pool holding that address ends, 0: in none (vk_memory.cpp)
uint64_t gpu_pool_start(uint64_t gpu); // (EvilOOT) and where it begins
uint64_t gpu_pool_piece(uint64_t gpu, uint64_t n, bool& in_pool);   // (claysong) how much of a range from gpu one import can hold (vk_memory.cpp)
bool create_buffer_cached(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VmaAllocation& allocation,
                          void** mapped, bool dedicated = false);   // (vk_vma.cpp: cached host memory, mapped)
void flush_mapped(VmaAllocation allocation, uint64_t size);
bool host_cached(VmaAllocation allocation);   // (its memory type has VK_MEMORY_PROPERTY_HOST_CACHED_BIT)
bool host_coherent(VmaAllocation allocation);   // (its memory type has VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)
void flush_mapped_range(VmaAllocation allocation, uint64_t offset, uint64_t size);
void invalidate_mapped(VmaAllocation allocation, uint64_t size);   // (the CPU is to read what the GPU wrote: a no-op in coherent memory)
bool flush_mapped_checked(VmaAllocation allocation, uint64_t size);
bool invalidate_mapped_checked(VmaAllocation allocation, uint64_t size);
void memory_stamp_gpu(uint64_t guest, uint64_t size);   // (a GPU write: memory_stamp, and the pages noted)
void memory_protect_gpu(uint64_t guest, uint64_t size);  // (RX_VK_PROTECT_BARE=1: pages a shader writes through a table pointer)
/// (vk_replay.cpp) guest memory as the stream's place sees it: as submitted, the stream's uniform updates before it over it
bool ub_read(uint64_t addr, void* dst, uint64_t n);
/// [guest, guest + n) as of the submit being replayed: live itself, or scratch holding it with the kept pages over it
const uint8_t* memory_as_submitted(uint64_t guest, const uint8_t* live, uint64_t n, std::vector<uint8_t>& scratch);
void memory_drop_shadow(uint64_t guest, uint64_t size);   // (a write the capture did not take: the copies go)
/// (EvilBoyce) the newest submission value whose write-back reaches into [guest, guest + size) (0: none ever); *ever set
/// when any write-back ever did
uint64_t memory_writeback_value(uint64_t guest, uint64_t size, bool* ever, uint64_t* part = nullptr, uint64_t* whole = nullptr);
bool memory_writeback_ever(uint64_t guest, uint64_t size);   // (claysong) its *ever without a lock: invalidate_quick
void memory_note_readback(uint64_t guest, uint64_t size);   // a CPU read of GPU results: see memory_rb_refresh
bool texture_storage_any(uint64_t gpu, uint64_t size);   // (vk_replay.cpp) a texture the game made has its storage there
bool replay_render_thread_on();   // (vk_replay.cpp) the replay runs on the render thread (RX_VK_ASYNC, Threaded rendering)
// (claysong, diagnostics) RX_VK_LOG_RB_WRITERS=1: what wrote the pages a readback waits for. The replay says what it is recording
// (memory_writer_note: the op, kRbWriterUb for the uniform updates written at a recording's end, a program's key for a storage
// buffer it writes) and counts its draws and dispatches (memory_count_work); every page a write-back is noted for keeps the
// first and the last such writer of its newest submission. memory_rb_writers: those of a range (false: none known)
constexpr uint32_t kRbWriterUb = 0x10000, kRbWriterWb = 0x10001;
struct RbWriter {
    uint64_t value = 0, part = 0, work = 0, key = 0;
    uint32_t what = 0;
};
bool rb_writers_on();
void memory_writer_note(uint32_t what, uint64_t key);
void memory_writer_key(uint64_t key);   // (the program of the draw or dispatch noted: its key)
void memory_count_work();
uint64_t memory_work_count();
bool memory_rb_writers(uint64_t guest, uint64_t size, RbWriter& first, RbWriter& last, int* pages);
// (claysong) RX_VK_READBACK_EARLY=1 (opt-in): a CPU read of pages the GPU wrote in place (no mirror: the Steam Deck) waits for the
// part their last writer was recorded in, not for the whole submission. The ranges whose reads waited are noted
// (memory_rb_waited); a GPU write in place to them keeps its part (early_in_place_write, note_direct_write's) and asks for that
// part to end right after it (memory_split_wanted; memory_rb_waited_range for a uniform update the stream makes).
// memory_in_place_writer_part: that part, when the newest write in place it knows is the range's newest (whole), else 0
bool readback_early_on();
/// (RX_VK_LOG_EARLY_CHECK, vk_replay.cpp: log only) a GPU write in place the replay records now (kind 0 a binding, a copy or clear;
/// 1 over 1 MiB; 2 a bare or wide storage range); the pages the soft write watch reported (full: memory_collect_written's, begun as
/// collection gen, from early_check_collect_begin: 0 when the check is off)
void early_check_gpu_write(uint64_t lo, uint64_t hi, uint64_t value, uint64_t part, int kind);
/// (claysong, vk_replay.cpp: frame overlap) a draw or a dispatch is recorded now (vk_draw.cpp push_constants); follows: a
/// dispatch, or a draw whose program follows pointers into the game's memory: its recording reads it at the GPU's time
void frame_overlap_op(bool follows);
/// (claysong, vk_memory.cpp, for vk_replay.cpp's frame ahead counters) the mirror syncs' dirty pages so far from the capture
/// taken last and from guest memory as it was at the replay; and the next capture to be taken, looked at: its pages and pools
void memory_sync_sources(int64_t* capture, int64_t* live);
int64_t memory_cur_capture_reads();   // (CPU reads of pages the newest capture holds, so far: RX_VK_RECORD_OVERLAP)
void memory_capture_peek(int64_t* pages, int64_t* pools);
void early_check_cpu_pages(const uint32_t* pages, int64_t n, bool full, uint32_t gen);
uint32_t early_check_collect_begin();
void early_in_place_write(uint64_t lo, uint64_t hi, uint64_t value);
uint64_t memory_in_place_writer_part(uint64_t guest, uint64_t size, uint64_t whole);
void memory_rb_waited(uint64_t guest, uint64_t size);
bool memory_rb_waited_range(uint64_t guest, uint64_t size);
bool memory_split_wanted();
bool memory_readback_early_active();   // (a read of pages written in place has waited: the tracking is in use)
void memory_note_cpu_read(uint64_t guest, uint64_t size);   // (invalidate) a CPU read: a large binding over it keeps its write-back
void memory_note_cpu_access(uint64_t guest, uint64_t size, bool write);   // (and a CPU write a mirror sync copies: wb_learn.h)
bool memory_wb_followed(uint64_t lo, uint64_t hi);   // (whether a large binding wb_learn.h follows overlaps [lo, hi))
bool memory_rb_refresh(VkCommandBuffer up);
void memory_rb_recording_begun();   // (claysong) at a recording's start, on its thread: the submission it joins (memory_rb_refresh)
/// (claysong) a range a program may write in the mirror that is not bound as written (not copied back): memory_rb_refresh
void memory_note_gpu_write(uint64_t gpu, uint64_t size);
/// (claysong, ub_snapshot's guard, vk_memory.cpp) the GPU writes this thread's recordings have noted that guest memory
/// may not have yet: the submission being recorded's, in all its parts, and earlier submissions' until the GPU has done them.
/// Begun at a submission's start (not at a part's); asked by uniform_range for a uniform range (0 none, 1 in the submission
/// being recorded, 2 in an earlier one the GPU has not done)
void memory_gpu_writes_begin();
int memory_gpu_written(uint64_t guest, uint64_t size);
bool memory_gpu_writes_any();
/// (RX_VK_REPLAY_AB's state restore, vk_memory.cpp) note the guest ranges the GPU writes while on; keep their bytes (the
/// GPU idle; false: over budget_mb, nothing kept); put them back (the GPU idle); free them
void memory_ab_track(bool on);
bool memory_ab_snapshot(uint64_t budget_mb, int* ranges, double* mb);
void memory_ab_restore();
void memory_ab_release();
/// (Wave 68-B: RX_VK_HOST_READ_NARROW) Whether the current recording part emitted any GPU write to a host-readable buffer.
inline thread_local bool part_wrote_host_read = false;
inline void memory_reset_part_host_read() { part_wrote_host_read = false; }
inline void memory_note_part_host_read() { part_wrote_host_read = true; }
inline bool memory_part_wrote_host_read() { return part_wrote_host_read; }
/// (vk_draw.cpp) whether uniform buffers are copied into the stream as submitted (ub_snapshot; every Intel GPU)
bool uniform_snapshot_on();
/// (vk_replay.cpp) The GPU's progress on the recordings' timeline, and a wait for it to reach v
uint64_t vk_timeline_completed();
bool vk_timeline_done(uint64_t v);   // (vk_timeline_completed() >= v; RX_VK_TL_CACHE: from the highest value seen when it reaches v)
/// A future submission completion covering images retired during replay; zero: no safe value.
uint64_t vk_retirement_value();
void vk_timeline_wait(uint64_t v);
/// (vk_replay.cpp) Waits (at most timeout_ns) for one part of a submission recorded so far (Recording::part, as memory_recording_part
/// gives it) to be done on the GPU: 1 when it is, 0 when the wait ran out, -1 when that part cannot be waited for (the recordings
/// have no timeline of their own, RX_VK_PER_QUEUE_FENCES=0, no part number, or the part is not known)
int vk_part_wait(uint64_t part, uint64_t timeout_ns);
uint64_t memory_generation();
/// 1: a page of [guest, guest + size) was written after generation gen; 0: none was
bool memory_written_since(uint64_t guest, uint64_t size, uint64_t gen);
void memory_stamp(uint64_t guest, uint64_t size);   // a write the watch does not see (GPU writes, host writes)
/// The page runs of [guest, guest + size) written after gen, as byte ranges from guest (appended to out)
void memory_written_runs(uint64_t guest, uint64_t size, uint64_t gen, std::vector<std::pair<uint64_t, uint64_t>>& out);
uint64_t memory_pages_collected();                  // (statistics)

/// An NVN format as Vulkan stores it (vk_formats.cpp): ASTC is decoded to RGBA8, block_w x block_h
/// Bytes per block and block size of an NVN format (ASTC blocks are 16 bytes)
int nvn_block_size(int format, int* bw, int* bh);

struct VkFormatInfo {
    VkFormat format;
    bool astc;
    int block_w, block_h;
};
VkFormatInfo vk_format(int nvn_format);
bool is_depth_format(VkFormat f);
bool has_stencil(VkFormat f);

// device memory (vk_vma.cpp, Vulkan Memory Allocator)
bool vma_init(PFN_vkGetInstanceProcAddr gipa);
/// What an image of this create info needs (size, alignment, memory types), without making one; false where the driver
/// cannot say (vkGetDeviceImageMemoryRequirements, Vulkan 1.3) or the image must have memory of its own
bool image_requirements(const VkImageCreateInfo& ci, VkMemoryRequirements* mr);
/// An image's requirements, asked of the driver once however often they are read (create: the take by size, the size class and
/// create_image's check of the targets' pool's memory type)
struct ImageNeed {
    const VkImageCreateInfo* ci;
    VkMemoryRequirements mr{};
    int8_t asked = -1;
    const VkMemoryRequirements* get() {
        if (asked < 0) asked = image_requirements(*ci, &mr) ? 1 : 0;
        return asked > 0 ? &mr : nullptr;
    }
};
/// (textures: from the textures' own pool, the one image_compact_* moves allocations in: vk_texture.cpp's compaction; need: the
/// image's requirements where the caller asked already, read for the targets' pool's memory type)
bool create_image(const VkImageCreateInfo& ci, VkImage& image, VmaAllocation& allocation, bool dedicated = false, bool target = false,
                  bool textures = false, ImageNeed* need = nullptr);
// (claysong) the textures' pool compacted: VMA's defragmentation, a pass at a time (vk_texture.cpp's compact_step)
struct ImageMove {
    VmaAllocation src;   // (the allocation to move: it stays the texture's, and points at the new place once the pass ends)
};
/// The free space inside the textures' pool's blocks, what the blocks hold in all, and the size of those made at the start
/// (kept whatever is in them); false without the pool
bool textures_pool_usage(uint64_t* block_bytes, uint64_t* free_bytes, uint64_t* kept_bytes = nullptr);
bool image_compact_begin(uint64_t max_bytes_a_pass, uint32_t max_moves_a_pass);
bool image_compact_active();
/// A pass begun: the moves VMA asks for. False: nothing left to move, the compaction is over (then *freed_bytes and
/// *freed_blocks say what went back to the driver in all)
bool image_compact_pass(std::vector<ImageMove>& moves, uint64_t* freed_bytes, uint32_t* freed_blocks);
/// The new image of move i bound at its new place; false: not bound (the caller destroys the image and ignores the move)
bool image_compact_bind(size_t i, VkImage image);
void image_compact_ignore(size_t i);
/// The pass ended (its old images destroyed by the caller, nothing of the pool freed since it began). False: that was
/// the last one; then *freed_bytes and *freed_blocks say what went back to the driver in all
bool image_compact_pass_end(uint64_t* freed_bytes, uint32_t* freed_blocks);
void destroy_image(VkImage image, VmaAllocation allocation);
/// (claysong) An image nothing can use again destroyed on the reaper's thread (vk_vma.cpp), with its views, a buffer and memory
/// objects that go with it: a vmaDestroyImage is a kernel call of a millisecond and more on NVIDIA's Windows driver. Never while
/// the textures' compaction has a pass open. RX_VK_REAPER=0: at once, here
void destroy_image_later(VkImage image, VmaAllocation allocation, std::vector<VkImageView> views = {}, VkBuffer buffer = VK_NULL_HANDLE,
                         VmaAllocation buffer_alloc = nullptr, std::vector<VkDeviceMemory> memory = {});
void destroy_buffer_later(VkBuffer buffer, VmaAllocation buffer_alloc);
size_t images_to_reap();    // (how many it has yet to: queued, and the frees in flight; 0 with RX_VK_REAPER=0)
/// (mem_account.h) What the reaper's queue and its frees in flight hold, by ledger ([0] VRAM, [1] system memory): the images'
/// allocations, and the buffers that go with them
void reaper_bytes(uint64_t images[2], uint64_t buffers[2]);
/// (the arbiter, near the VRAM allowance) Queued entries with something in that ledger destroyed now, on this thread, until what
/// they give back to the driver (their dedicated allocations) covers `want`; none while a compaction pass is open. Returns that:
/// a share of a block freed gives the driver nothing back, so the arbiter goes on asking the other pools
uint64_t reap_now(uint64_t want, bool vram);
/// What an allocation really takes (VkMemoryRequirements.size: padding, alignment, the driver's metadata), 0 for none
uint64_t allocation_size(VmaAllocation allocation);
/// A memory object of its own (VMA's dedicated memory), which its free gives back to the driver whole; false for a share of a
/// block, whose free leaves the block with VMA, and for none
bool allocation_dedicated(VmaAllocation allocation);
/// (mem_account.h) What the images create_image made and destroy_image has not destroyed take, by allocation_size: those in a
/// device-local heap, or those in system memory; whether an allocation's memory is in a device-local heap (false for none);
/// and whether the device has a heap that is not device-local (an integrated GPU with one heap has none: the driver counts all
/// the renderer holds as the device's)
uint64_t images_made_bytes(bool in_vram);
/// (and the same of every buffer made by create_buffer, create_buffer_cached and create_device_buffer, and of the sparse
/// mirrors' blocks. vk_memory.cpp: what its pools hold of those is added to known, by ledger ([0] VRAM, [1] system memory),
/// and the capture spares are looked at for it)
uint64_t buffers_made_bytes(bool in_vram);
void memory_account_sample(uint64_t known[2]);
/// (claysong, RX_VK_MEM_ACCOUNT) The process's malloc heap by holder: 0 off (nothing counted, no wrapper installed); 1 a
/// "vk: mem account:" line set once a minute (texture_frame's thread): the heap's totals, the driver's live shader modules
/// (their SPIR-V, which the driver keeps a copy of) and pipelines, and the biggest containers of each file; 2 also the heap's
/// live blocks by size (malloc_info: the allocator stops every thread's malloc for the walk, tens of ms)
int mem_account_level();
void mem_account_tick();   // (vk_main.cpp: texture_frame calls it each present, it logs once a minute)
void mem_account_wrap_device();   // (vk_main.cpp load_device: the module and pipeline counts, only when the level is set)
std::string progcache_mem_account();   // (vk_progcache.cpp) the programs in memory, their stages, modules and the record tables
std::string draw_mem_account();        // (vk_draw.cpp) pipelines, libraries, note and state sets
std::string texture_mem_account();     // (vk_texture.cpp) the texture table and its side maps
std::string memory_mem_account();      // (vk_memory.cpp) capture staging, page maps, shadow pages
std::string programs_mem_account();    // (vk_programs.cpp) the load-at-create index and lives
/// The heap bytes a container holds, estimated: a vector its capacity, a hash table its nodes (value, next pointer, cached hash)
/// and buckets, any other node container its values and three pointers each. The values' own heap is not followed
template <class C>
uint64_t mem_of(const C& c) {
    using V = typename C::value_type;
    if constexpr (requires { c.bucket_count(); })
        return (uint64_t)c.size() * (sizeof(V) + 16) + (uint64_t)c.bucket_count() * sizeof(void*);
    else if constexpr (requires { c.capacity(); })
        return (uint64_t)c.capacity() * sizeof(V);
    else
        return (uint64_t)c.size() * (sizeof(V) + 3 * sizeof(void*));
}
/// " name n MB" for a container, the account lines' field
inline std::string mem_field(const char* name, uint64_t n, uint64_t bytes) {
    char b[96];
    std::snprintf(b, sizeof b, " %s %llu %.1f MB;", name, (unsigned long long)n, bytes / 1048576.0);
    return b;
}
template <class C>
std::string mem_field(const char* name, const C& c) { return mem_field(name, (uint64_t)c.size(), mem_of(c)); }
bool allocation_in_vram(VmaAllocation allocation);
bool system_heap_exists();
// (claysong, RX_VK_TARGET_REUSE_MEMORY) a render target's image on the memory of a pooled one: vk_texture.cpp's pool_take_memory
/// What target_pool::fits reads of an allocation: its size, its offset in its memory object, its memory type, and whether it
/// is to be taken as memory of its own (anything but a share of the render targets' blocks, which create_image tags); false for none
bool allocation_fit_info(VmaAllocation allocation, uint64_t* bytes, uint64_t* offset, uint32_t* memory_type, bool* dedicated);
/// The size of the render targets' pool's blocks: an image larger has memory of its own (target_images_pool)
uint64_t target_block_bytes();
/// The memory types in VRAM (DEVICE_LOCAL), as a mask
uint32_t device_local_types();
/// A render target's image of the pooled kind on an allocation of its size class (target_pool::class_bytes) in the targets'
/// blocks, so a later image of the class fits it; false where it cannot be (no pool, over a block, refused: create_image then)
bool create_image_in_class(ImageNeed& need, VkImage& image, VmaAllocation& allocation);
/// A new image bound at the start of an allocation another image held (vmaCreateAliasingImage); that one must be past its last
/// use. The allocation stays the caller's: destroy_image frees it with the new image
bool create_aliasing_image(const VkImageCreateInfo& ci, VmaAllocation allocation, VkImage& image);
/// (dedicated: its own memory object, not a share of a 64 MB block: for the 16 to 32 MB ones that fit two to a block and leave
/// the rest of it free) (min_align: demand this minimum alignment from the allocator, 0 = VMA's choice; the fallback records
/// demand 16 because the packed4 layout's vector accesses promise Aligned 16 to SPIR-V, #1477 CS-1)
bool create_buffer(uint64_t size, VkBufferUsageFlags usage, bool host_visible, VkBuffer& buffer,
                   VmaAllocation& allocation, void** mapped, bool dedicated = false, uint64_t min_align = 0);
void destroy_buffer(VkBuffer buffer, VmaAllocation allocation);
/// A buffer in VRAM only (within the driver's budget), or false
bool create_device_buffer(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VmaAllocation& allocation, bool dedicated = false);
// (vk_vma.cpp, RX_VK_MIRROR_SPARSE: a sparse-resident buffer, and its blocks' memory one at a time)
bool create_sparse_buffer(uint64_t size, VkBufferUsageFlags usage, VkBuffer& buffer, VkMemoryRequirements& req);
bool alloc_sparse_block(const VkMemoryRequirements& req, VmaAllocation& allocation, VkDeviceMemory& memory, uint64_t& offset);
void free_sparse_block(VmaAllocation allocation);
void destroy_sparse_buffer(VkBuffer buffer);
/// Device-local memory this process uses and what the driver allows it now (VK_EXT_memory_budget), summed over the
/// device-local heaps; false when unknown
bool vram_usage(uint64_t* used, uint64_t* budget, uint64_t* block_free = nullptr);
/// (vk_memory.cpp) the largest device-local heap's size: the card's video memory (0: none)
uint64_t device_vram_bytes();
/// (a test: RX_VK_TEST_VRAM_MB=<n> takes the card's VRAM as at most n MB wherever the renderer sizes something by it: the
/// texture pool's blocks at the start, the mirrors' budget, the texture budget's rule, the auto settings, and the driver's
/// allowance, at the start (the policy's small_vram_textures and the rest) and in play (vram_usage), which is never more than
/// the card has. So a large card plays a small one's whole policy; RX_VK_TEST_ALLOWED_MB lowers the allowance alone. Unset:
/// the card's own)
uint64_t test_vram_bytes(uint64_t heap);
/// vram_usage asked of the driver now (VMA asks again for a new frame index), for the status line; false when the driver
/// gives no budget (VK_EXT_memory_budget): used is then the game's own allocations
bool vram_usage_now(uint64_t* used, uint64_t* budget);
void vma_log_heaps();
void vma_log_image_blocks();   // (the image pools' blocks: what they hold, and their free ranges)
PFN_vkGetInstanceProcAddr instance_proc();   // vk_main.cpp
/// (claysong, the Insert menu's Bug report) The device the game runs on and its driver, as the issue form asks them: "NVIDIA
/// GeForce RTX 4090, NVIDIA 580.95.05" (vk_main.cpp; the log has only the driver's packed number)
std::string device_report_text();
/// (claysong, the Insert menu's Bug report: its picture) A PNG of the next present, as the control bridge's shots are taken
/// (vk_replay.cpp shot_ask: an image and a buffer of their own, copied from the game's frame, read back once the GPU is past it)
int shot_ask_next(const char* path, void (*done)(void* ctx, int64_t present, int ok), void* ctx);

bool create_swapchain(uint32_t width, uint32_t height);
bool present_thread_drain();   // (vk_replay.cpp: the presenter thread's present made, RX_VK_PRESENT_THREAD. true: the presenter is idle, nothing mid-flight; false: gave up after 5 s -- the close must not destroy under a present still running)
bool swapchain_made_ready();   // (vk_replay.cpp: the same rule, factored: drain, and say whether the chain may be let go and made again now. The resize, out-of-date and startup-retry paths retire through create_swapchain, and retire clears the very vector the presenter thread reads -- a present in the making keeps its chain)
extern std::mutex present_image_mu;   // (vk_replay.cpp: one present at a time, direct or made; held over acquire and present)
int swapchain_framegen();   // (vk_main.cpp: frame generation's fixed multiplier as the swapchain is made for it, 0 none)
/// (claysong) present_image's frame slots (vk_replay.cpp frames[]), at most; the painter keeps one more vertex buffer, and the
/// overlays keep what they let go one more present (vk_paint.cpp kRing, kFramesLater)
constexpr int kPresentSlotsMax = 8;
int present_slots_for(int framegen, bool two_sets);   // (vk_replay.cpp: the slots present_image uses; create_swapchain's)
bool swapchain_dlssg();     // (vk_main.cpp: and DLSS-G makes its sets: V-Sync Auto's FIFO)
void retire_swapchain();   // (dev.present_mu held)
bool invalidate_lost_surface(VkResult result);   // (dev.present_mu held)
bool replay_start();                          // vk_replay.cpp
bool sim_turf_pools_on();                      // vk_shader.cpp
bool precompile_wanted();                     // vk_draw.cpp
void precompile_run(void (*progress)(size_t done, size_t total));
void texture_pipelines_warm();                 // (vk_texture.cpp: the ASTC decoder, BC encoders and GPU unswizzle made before the game)
bool prepare_run(void (*progress)(size_t done, size_t total), bool background, bool refresh_states = false);
bool prepare_is_update();
void prepare_background();
void state_list_run();                        // (an update: the state list's pipelines noted before precompile_run)
/// (claysong) A prediction a start began and did not finish (closed, or ended in it): the next start runs it again
bool predict_pending();   // vk_draw.cpp
void predict_run(void (*progress)(size_t done, size_t total));   // (after a prepare_run that prepared: the notes' predictions)
/// (claysong) Compile shaders: whether a preparation builds the predicted pipelines too (All), or leaves them out (Most, the
/// default). RX_VK_COMPILE_SHADERS=all or most (the game's --compile-shaders), else compile_shaders= in longshot_options.ini
/// (1 All, 0 Most)
bool compile_all();   // vk_draw.cpp
/// (claysong) The CPUs this process may run on: its affinity mask (sched_getaffinity on Linux, through host/posix), not every CPU
/// the PC has. The prepare's pools are sized from it: a process limited to 12 of 24 CPUs ran 24 threads on them
unsigned usable_cpus();   // vk_progcache.cpp
/// (claysong) The physical cores among those CPUs, a core's SMT siblings counted once (usable_cpus where they cannot be read):
/// Threaded rendering's Auto counts by it (threaded_rendering.h)
unsigned usable_cores();   // vk_progcache.cpp
/// (claysong) Half the PC's CPUs (one a core where a core runs two threads: the translation's and the stage libraries' workers, at
/// below normal priority), and never more than usable_cpus: on 12 of 24 CPUs, 6 workers made the translation 40% slower than 12
unsigned half_cpus();   // vk_progcache.cpp
/// (claysong) The workers of the preparation's first part (prepare_run): half_cpus, or with the segment heap every usable CPU as far
/// as the free memory allows (gpu/vk/prepare_workers.h, where the measurements are)
unsigned prepare_cpus();   // vk_progcache.cpp
bool segment_heap();       // vk_progcache.cpp (the process heap is the segment heap: builder/crates/build-compile/src/generated/res.rs)
/// (claysong) The driver's shader cache folders' size, logged with when: at the start, after the prediction
void driver_cache_log(const char* when);   // vk_draw.cpp
void driver_env_note();   // vk_draw.cpp: (Linux) the environment the pipelines were built in, for later starts
/// (claysong) At the start after a preparation, behind the game: a sample of its predicted pipelines asked of the driver without
/// compiling, "the driver's shader cache kept N of M" (none: this driver keeps nothing the prediction builds)
void predicted_check();   // vk_draw.cpp
void prepare_guess(size_t out[3]);   // (the three parts' counts from the files, before they run: PrepareBar)
/// (claysong) The window was closed while the shaders were prepared: prepare_run and precompile_run take nothing more and return,
/// what is done kept (the program cache, the driver's) and not counted as a start that ended inside them
void prepare_stop();
bool prepare_stopped();
/// (claysong) MemAvailable at or over RX_VK_PREPARE_FLOOR_MB (600 on Android, else 0: off), after up to 3 s of reclaim. False:
/// the step degrades and says so
bool prepare_memory_floor_ok(const char* step);
bool prepare_worker_keeps_on(const char* step, std::atomic<unsigned>& left);   // (false: this worker lets go, one a dip, logged)
/// (claysong) A step the memory floor ended with work left (the rest at the next start): counted, with the first one's step id,
/// into prepare_status.json's cut_short / cut_short_step and the @@DONE line; the app keeps Play off while it is over 0
void prepare_note_cut_short(const char* step);
uint64_t prepare_cut_short_count(std::string* step);
bool prepare_is_cancelled();
void prepare_poll_pause();
void prepare_progress_set_active(bool on);
/// (claysong) Step `step` of the whole preparation begins (prepare_steps.h: its id and place out of prepare_steps::kTotal; a step
/// skipped on the way is begun and ended at once, one before the step under way is ignored). phase: the old phase name, kept in
/// prepare_status.json for older readers. own_count: the step ticks its own count, and prepare_progress_bar's are left out of it
void prepare_step_begin(int step, const char* phase, const char* unit, size_t total = 0, bool own_count = false);
/// (claysong) The start-up bar's progress (vk_main.cpp), into the status as the step's count unless the step counts its own
void prepare_progress_bar(size_t done, size_t total);
void prepare_progress_tick(const char* phase, size_t done, size_t total, const char* unit = nullptr, bool force = false);
void prepare_status_set_phase(const char* phase, size_t done, size_t total, int rc, const char* error, bool force);
void prepare_status_record(uint64_t states_add, uint64_t gfx_add, uint64_t cs_add, uint64_t failed_add);
void prepare_get_driver_build_id(char* out, size_t cap);
void prepare_get_engine_build_id(char* out, size_t cap);
void prepare_compiled();   // (claysong, vk_main.cpp) a driver compile ended: the preparation's watchdog sees the driver answer
bool prepare_compiling();   // (claysong, vk_draw.cpp) a driver compile is under way: a slow one gets longer before a stop
/// (claysong, vk_main.cpp) The preparation's watchdog saw the process keep half a CPU or more busy: a compile under way is at
/// work, not stuck on a lock. False in a game start, which has no watchdog
bool prepare_compiler_busy();
/// (claysong, vk_draw.cpp) The driver's compiler takes minutes over one large program while it works (Mesa's Intel driver:
/// a 32-lane variant was not done after 15 minutes on an Iris Xe): the watchdog waits an hour for a compile at work, not 900 s
bool prepare_long_compiles();
/// (claysong, vk_draw.cpp) The pipeline cache is being written out before the game (precompile_warm, a GB and more): every
/// pipeline is counted by then, and the start-up screen says what it waits on
bool prepare_saving();
int driver_faults();   // (claysong, vk_draw.cpp) the driver faults the pipeline compiles caught so far (guarded_graphics, guarded_compute)
/// (claysong, vk_draw.cpp) the pipelines the driver refused for want of memory so far (VK_ERROR_OUT_OF_DEVICE_MEMORY or
/// _HOST_MEMORY): texture_frame gives textures up when it grows
extern std::atomic<int64_t> st_driver_out_of_memory;
/// (claysong, vk_draw.cpp) The --prepare-shaders run's journal (prepare_journal.h): an entry has been inside the driver for
/// longer than one gets, and its line is written: the run ends with prepare_journal::kExitEntryLimit (vk_main.cpp)
bool prepare_journal_overdue();
/// (claysong, vk_draw.cpp) A run the supervisor started again (--prepare-from): the run before is taken off the crash markers
void prepare_restart_forgive();
void prepare_left_workers_note();   // (claysong, vk_draw.cpp) predict_run or precompile_run left workers inside the driver
bool prepare_left_workers();
void fill_replay_table(MkwVkRenderer& t);     // vk_replay.cpp
struct NvnState;
/// Per-stage uniform-buffer binding generation sidecar for NvnState (vk_replay.cpp), kept out of vk_state.h so NvnState layout stays unchanged.
const uint64_t* state_ubo_gen(const NvnState& s);
struct StateFastMeta {
    uint64_t prog_sd_sig = 0;
    uint64_t vattr_hash = 0;
    uint64_t vp_sc_gen = 0;
    uint64_t rast_ds_gen = 0;
    uint64_t blend_gen = 0;
    uint16_t tex_hi[8]{};
    uint16_t samp_hi[8]{};
};
const StateFastMeta* state_fast_meta(const NvnState& s);
bool cs_c0_is_tex_or_img_word(const NvnState& s, uint32_t offset);
/// Runtime A/B switch RX_VK_CMD_FAST (read at draw_begin_recording): descriptor update templates, push-constant dedup, pass target serials, and vertex state slice.
bool cmd_fast_on();

} // namespace mkwvk

// ---- a scoped timer per phase of the replay (logged per frame with the frame statistics) ----
namespace mkwvk {
enum ProfPhase { PROF_SUBMIT, PROF_PRESENT, PROF_DRAW, PROF_DESC, PROF_TEXGET, PROF_UPLOAD, PROF_PIPE, PROF_PROGRAM,
                 PROF_CMDS, PROF_DISPATCH, PROF_MEMSYNC, PROF_QSUBMIT, PROF_SLOTWAIT,
                 PROF_MDI, PROF_FBBURST, PROF_LOOKAHEAD, PROF_PARTSPLIT, PROF_COUNT };
extern int64_t prof_ns[PROF_COUNT];
/// Nanoseconds from a performance-counter reading. An integer number of nanoseconds per tick is a multiply, so a
/// reading past 2^53 does not lose its low bits the way the double divide does.
inline int64_t perf_ticks_to_ns(int64_t ticks, int64_t freq) {
    if (freq > 0 && 1000000000LL % freq == 0)
        return ticks * (1000000000LL / freq);
    if (freq <= 0) return 0;
    return (int64_t)((double)ticks * 1e9 / (double)freq);
}
// A cheap nanosecond clock for the per-phase replay timers. Ten QueryPerformanceCounter reads a draw were ~4% of
// the GPU thread (gpu/render/rx_internal.h). The hot path reads the invariant TSC; the counter calibrates the scale once.
inline int64_t prof_now() {
#if defined(CLAYSONG_RDTSC)
    struct Scale { double ns_per; bool ok; };
    static const Scale scale = [] {
        LARGE_INTEGER f, a, b;
        QueryPerformanceFrequency(&f);
        const uint64_t c0 = CLAYSONG_RDTSC();
        QueryPerformanceCounter(&a);
        volatile int sink = 0;
        for (int i = 0; i < 400000; i++) { CLAYSONG_PAUSE(); sink += 1; }
        const uint64_t c1 = CLAYSONG_RDTSC();
        QueryPerformanceCounter(&b);
        const int64_t dns = perf_ticks_to_ns(b.QuadPart - a.QuadPart, f.QuadPart);
        Scale s;
        s.ok = c1 > c0 && dns > 0 && sink > 0;
        s.ns_per = s.ok ? (double)dns / (double)(c1 - c0) : 0.0;
        return s;
    }();
    if (scale.ok) return (int64_t)((double)CLAYSONG_RDTSC() * scale.ns_per);
#endif
    LARGE_INTEGER t;
    QueryPerformanceCounter(&t);
    static const int64_t freq = [] { LARGE_INTEGER f; QueryPerformanceFrequency(&f); return f.QuadPart; }();
    return perf_ticks_to_ns(t.QuadPart, freq);
}
// (claysong) The per-draw phases (PROF_HOT) run a few thousand times a frame, and each timer is two counter reads: ~25k
// reads a frame were ~2% of the replay thread. One draw in eight is timed, picked at random per thread, and counted eight
// times: the outermost PROF_HOT on the thread picks, and those nested in it follow, so a phase never reads more than the
// one around it. What is slow and rare inside (a program or pipeline made, a texture created or uploaded, a wait) is timed
// by PROF / PROF_EXACT and counted once as it is, sampled draw or not: the PROF_HOT scopes around it weigh only the rest.
// Every scope timed (prof_full): RX_VK_PROF_ALL=1, RX_VK_SLOW_LOG, and while RX_VK_BENCH replays its frame.
inline std::atomic<int> prof_full{env_on("RX_VK_PROF_ALL") || getenv("RX_VK_SLOW_LOG") ? 1 : 0};
struct ProfThread {
    uint32_t rng;    // (xorshift32, seeded at the thread's first pick)
    int open, k;     // (the PROF_HOT scopes open, and the outermost one's weight: 0 not timed)
    int64_t exact;   // (the nanoseconds PROF / PROF_EXACT timed on this thread so far)
};
inline constinit thread_local ProfThread prof_t{};
struct ProfScope {
    int phase;   // (-1: PROF_EXACT, no phase of its own)
    int64_t t0, x0;
    explicit ProfScope(int p) : phase(p), t0(prof_now()), x0(prof_t.exact) {}
    ~ProfScope() {
        const int64_t dt = prof_now() - t0;
        if (phase >= 0) prof_ns[phase] += dt;
        prof_t.exact = x0 + dt;   // (what was exact inside is part of dt: not counted twice)
    }
};
/// A thread's first state: splitmix64 of a counter, so the threads' sequences are unrelated; never 0, xorshift's fixed point
inline uint32_t prof_seed() {
    static std::atomic<uint64_t> threads{0};
    uint64_t z = (threads.fetch_add(1, std::memory_order_relaxed) + 1) * 0x9E3779B97F4A7C15ull;
    z = (z ^ z >> 30) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ z >> 27) * 0x94D049BB133111EBull;
    return (uint32_t)((z ^ z >> 31) >> 32) | 1u;
}
inline int prof_pick(ProfThread& t) {   // (the weight: 8 one time in eight, else 0; 1 when every scope is timed)
    if (prof_full.load(std::memory_order_relaxed)) return 1;
    if (!t.rng) t.rng = prof_seed();
    t.rng ^= t.rng << 13, t.rng ^= t.rng >> 17, t.rng ^= t.rng << 5;
    return t.rng >> 29 ? 0 : 8;   // (the top bits: xorshift's low ones are its weakest)
}
struct ProfScopeHot {
    int phase, k;
    int64_t t0, x0;
    explicit ProfScopeHot(int p) : phase(p) {
        ProfThread& t = prof_t;
        if (!t.open++) t.k = prof_pick(t);
        k = t.k, x0 = t.exact, t0 = k ? prof_now() : 0;
    }
    ~ProfScopeHot() {
        ProfThread& t = prof_t;
        const int64_t x = t.exact - x0;   // (timed exactly inside: once, as it is)
        if (k) prof_ns[phase] += (prof_now() - t0 - x) * k + x;
        else if (x) prof_ns[phase] += x;
        t.open--;
    }
};
} // namespace mkwvk
#define PROF(phase) ::mkwvk::ProfScope prof_scope_##phase(::mkwvk::phase)
#define PROF_HOT(phase) ::mkwvk::ProfScopeHot prof_scope_##phase(::mkwvk::phase)   // (the per-draw phases: sampled, above)
#define PROF_EXACT() ::mkwvk::ProfScope prof_scope_exact(-1)   // (a slow, rare path inside them: timed exactly, above)
