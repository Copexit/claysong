// The Vulkan back end's start: vulkan-1.dll, the instance, the device (Vulkan 1.3 and the extensions the NVN replay
// wants where the GPU has them: mesh shaders, host memory import, graphics pipeline libraries), the window's
// swapchain, and the rx_* table (vk_api.h). The NVN replay itself is vk_replay.cpp.
#include "../../host/cs_sym.h"
#include "vk_paths.h"
#include "vk_loader.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <ctime>
#include <cwchar>
#include <mutex>
#include <new>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>
#if defined(__ANDROID__) || defined(__GLIBC__)
#include <malloc.h>   // (mallinfo, malloc_info: RX_VK_MEM_ACCOUNT)
#endif
#ifndef _WIN32
#include <unistd.h>   // (sysconf: the RAM, auto_profile)
#endif

#include "vk_api.h"
#include "../../host/launcher_startup.h"
#include "vk_draw.h"
#include "vk_texture.h"
#include "vk_framegen.h"
#include "vk_internal.h"
#include "vk_gprof.h"   // (dlabel_init: RX_VK_DEBUG_LABELS)
#include "vk_menu_i18n.h"   // (i18n::played_language: the host's game language)
#include "setting_text.h"   // (mesh_shaders, native_float_add and task_mesh_fallback as their old switches' text)
#include "vk_new.h"
#include "cxx_escape.h"
#include "renderer_guard.h"
#include "gpu_choice.h"
#include "vk_menu.h"
#include "vk_bug_report.h"
#include "auto_settings.h"
#include "vk_dlss.h"
#include "vk_dlssg.h"
#include "vk_dlssg_layer.h"
#include "vk_fsr4.h"
#include "vk_xess.h"
#include "vk_headset.h"
#include "vk_reflex.h"
#include "vk_antilag.h"
#include "hdr_metadata.h"   // (claysong: the HDR10 swapchain's metadata)
#include "vk_gpu_clock.h"
#include "vk_progress.h"
#include "vk_programs.h"
#include "vk_progcache.h"   // (program_cache_publish: the prepare run's end)
#include "mesh_mode.h"
#include "crash_markers.h"   // (mkwvk_close_asked: a close is not a crash)
#include "prepare_journal.h"   // (kExitEntryLimit: the journalled preparation's exit status for one entry past its limit)
#include "prepare_steps.h"   // (claysong: the whole preparation's steps, prepare_step_begin)
#include "vk_fps.h"
#include "memory_priority.h"
#include "part_adaptive_fast.h"
#ifndef CLAYSONG_ENV_H   // (env_on: the switches' one rule)
#include "claysong_env.h"
#endif
#include "wb_cpu_words_fast.h"
#include "claysong_no_gpu.h"   // (why Vulkan listed no GPU, where the PC says: pick_device)
#include "switches.h"   // (the switches' table: what the run has set, said at the start)
#ifndef _WIN32
extern char** environ;
#endif

namespace vkx {
#define VKX_DEFINE(f) PFN_##f f;
VKX_GLOBAL(VKX_DEFINE)
VKX_INSTANCE(VKX_DEFINE)
VKX_DEVICE(VKX_DEFINE)
VKX_DEVICE2(VKX_DEFINE)
VKX_DEVICE3(VKX_DEFINE)
#undef VKX_DEFINE

static PFN_vkGetInstanceProcAddr get_instance_proc;

bool load_global() {
    // (claysong: NVIDIA DLSS Frame Generation through Streamline, vk_dlssg.cpp) NVIDIA Streamline's loader in place of
    // vulkan-1.dll's when the rows as saved ask DLSS FG for frames and it started: it hooks the instance, the device, the
    // swapchain and the present, and gives vulkan-1.dll's own for the rest. Null in a build without it
    get_instance_proc = mkwvk::dlssg_load();
#ifdef _WIN32
    // Windows Vulkan shims can intercept the executable's imports but miss calls from this DLL.
    if (get_instance_proc) {
        // (Streamline loads vulkan-1.dll itself)
    } else if (mkwvk::host && mkwvk::host->vulkan_loader_proc) {
        get_instance_proc = reinterpret_cast<PFN_vkGetInstanceProcAddr>(mkwvk::host->vulkan_loader_proc());
    } else {
        // Older hosts leave System32 loader resolution to the renderer. The loader chooses the drivers in use.
        HMODULE m = LoadLibraryExA("vulkan-1.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!m) return false;
        get_instance_proc = (PFN_vkGetInstanceProcAddr)(void*)GetProcAddress(m, "vkGetInstanceProcAddr");
    }
#else
    HMODULE m = LoadLibraryA("vulkan-1.dll");   // (linux: libvulkan.so.1, host/posix/win32_posix.c)
    if (!m) return false;
    get_instance_proc = (PFN_vkGetInstanceProcAddr)(void*)GetProcAddress(m, "vkGetInstanceProcAddr");
#endif
    if (!get_instance_proc) return false;
#define VKX_LOAD(f) f = (PFN_##f)get_instance_proc(nullptr, #f);
    VKX_GLOBAL(VKX_LOAD)
#undef VKX_LOAD
    return vkCreateInstance != nullptr;
}
PFN_vkGetInstanceProcAddr instance_proc_addr() { return get_instance_proc; }
void load_instance(VkInstance instance) {
#define VKX_LOAD(f) f = (PFN_##f)get_instance_proc(instance, #f);
    VKX_INSTANCE(VKX_LOAD)
#undef VKX_LOAD
}
void load_device(VkDevice device) {
#define VKX_LOAD(f) f = (PFN_##f)vkGetDeviceProcAddr(device, #f);
    VKX_DEVICE(VKX_LOAD)
    VKX_DEVICE2(VKX_LOAD)
    VKX_DEVICE3(VKX_LOAD)
#undef VKX_LOAD
    ::mkwvk::mem_account_wrap_device();   // (RX_VK_MEM_ACCOUNT: the driver's modules and pipelines counted; nothing when off)
}
} // namespace vkx

namespace mkwvk {

bool predicted_complete();   // vk_draw.cpp: completion of explicit All preparation, including zero keys

int display_refresh_mhz();   // (below, outside the unnamed namespace)

std::vector<std::string> gpu_device_names;
std::vector<gpu_choice::Card> gpu_device_cards;
const MkwVkHost* host;

std::string options_path() {
    if (host && host->options_path) {
        const char* p = host->options_path();
        return p ? p : "";
    }
    const std::string np = game_folder_path() + "claysong_options.ini";
    const std::string op = game_folder_path() + "longshot_options.ini";
    claysong_migrate_legacy_file(np.c_str(), op.c_str());
    return np;
}
int64_t prof_ns[PROF_COUNT];
Device dev;
PFN_vkGetInstanceProcAddr instance_proc() { return vkx::instance_proc_addr(); }
/// (claysong) The driver as it names itself (VkPhysicalDeviceDriverProperties: "NVIDIA 580.95.05", "radv Mesa 25.2.4"), else its
/// version number: the log's "vk: driver:" line and the menu's Save my pipeline list (vk_menu.cpp)
std::string driver_text() {
    VkPhysicalDeviceDriverProperties drv{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    p2.pNext = &drv;
    if (dev.physical) vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    std::string name(drv.driverName, strnlen(drv.driverName, sizeof drv.driverName)),
        info(drv.driverInfo, strnlen(drv.driverInfo, sizeof drv.driverInfo));
    if (name.empty() && info.empty()) {
        char b[32];
        snprintf(b, sizeof b, "%#x", dev.props.driverVersion);
        return b;
    }
    return info.empty() ? name : name.empty() ? info : name + " " + info;
}

std::string device_name_text() { return std::string(dev.props.deviceName, strnlen(dev.props.deviceName, sizeof dev.props.deviceName)); }

static std::mutex g_probe_mu;
static std::atomic<bool> g_dev_props_probed{false};
static std::string g_probed_driver_build_id;

void prepare_get_driver_build_id(char* out, size_t cap) {
    if (!out || cap == 0) return;
    out[0] = '\0';
    if (!dev.physical) {
        ensure_device_props_probed();
        if (g_dev_props_probed.load(std::memory_order_acquire) && !g_probed_driver_build_id.empty()) {
            snprintf(out, cap, "%s", g_probed_driver_build_id.c_str());
            return;
        }
        snprintf(out, cap, "unknown");
        return;
    }
    char uuid_hex[33] = {0};
    for (int i = 0; i < 16; i++) {
        snprintf(uuid_hex + i * 2, 3, "%02x", (unsigned)dev.props.pipelineCacheUUID[i]);
    }
    const std::string drv = driver_text();
    snprintf(out, cap, "%s@%#x:%s", drv.c_str(), dev.props.driverVersion, uuid_hex);
}

void prepare_get_engine_build_id(char* out, size_t cap) {
    if (!out || cap == 0) return;
#ifdef CLAYSONG_VERSION
    const char* ver = CLAYSONG_VERSION;
#else
    const char* ver = "claysong-0.1";
#endif
#ifdef CLAYSONG_SHADER_STAMP
    const unsigned long long stamp = (unsigned long long)(CLAYSONG_SHADER_STAMP);
#else
    const unsigned long long stamp = 0ull;
#endif
    snprintf(out, cap, "%s-%012llx", ver, stamp & 0xffffffffffffull);
}

int part_adaptive_mode() {
    static const int base = part_adaptive_fast::parse_part_adaptive_mode(getenv("RX_VK_PART_ADAPTIVE"));
    const int v = host && host->ab_value ? host->ab_value("RX_VK_PART_ADAPTIVE", base) : base;
    return std::clamp(v, 0, 2);
}

/// (claysong) Milliseconds on the steady clock: the log's last line and the preparation's watchdog
int64_t steady_ms() {
    return std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}
std::atomic<int> native_zstd_default{0};
static int parse_wb_cpu_words_fast_env() {
    return mkwvk::wb_cpu_words_fast::parse_mode_value(getenv("RX_VK_WB_CPU_WORDS_FAST"));
}
int wb_cpu_words_fast_mode() {
    static const int env = parse_wb_cpu_words_fast_env();
    // (HOS_AB=RX_VK_WB_CPU_WORDS_FAST=<v>: live per call, synchronized under cpu_words_mu)
    const int v = host && host->ab_value ? host->ab_value("RX_VK_WB_CPU_WORDS_FAST", env) : env;
    return std::clamp(v, 0, 2);
}
std::atomic<int64_t> last_log_ms{0};   // (when logf last wrote: the preparation's status line comes after a silence)
static void vlogf(LogLevel level, const char* fmt, std::va_list a) {
    static const char* const tags[] = {"[error] ", "[warn] ", "", "[debug] ", "[trace] "};
    char b[1024];
    const int n = std::snprintf(b, sizeof b, "%s", tags[level >= log_error && level <= log_trace ? level : log_info]);
    std::vsnprintf(b + n, sizeof b - n, fmt, a);
    last_log_ms.store(steady_ms(), std::memory_order_relaxed);
    if (host) host->log(b);
}
void logf(const char* fmt, ...) {
    std::va_list a;
    va_start(a, fmt);
    vlogf(log_info, fmt, a);
    va_end(a);
}
void logf_at(LogLevel level, const char* fmt, ...) {
    std::va_list a;
    va_start(a, fmt);
    vlogf(level, fmt, a);
    va_end(a);
}

// ---- (claysong, RX_VK_MEM_ACCOUNT) The malloc heap by holder (vk_internal.h mem_account_level). The driver's share is counted
// at its door: a shader module keeps a copy of its SPIR-V in the driver's heap until it is destroyed (Mesa vk_shader_module),
// and a pipeline its compiled shaders; the wrappers below count them, installed only when the level is set ----
int mem_account_level() {
    static const int level = [] { const char* e = getenv("RX_VK_MEM_ACCOUNT"); return e ? atoi(e) : 0; }();
    return level;
}
namespace mem_account_driver {
std::mutex mu;
std::unordered_map<uint64_t, uint64_t> module_bytes;   // (a live module's SPIR-V size)
std::atomic<uint64_t> spirv{0}, peak_spirv{0};
std::atomic<int64_t> pipelines{0}, modules_made{0}, pipelines_made{0};
PFN_vkCreateShaderModule real_csm;
PFN_vkDestroyShaderModule real_dsm;
PFN_vkCreateGraphicsPipelines real_cgp;
PFN_vkCreateComputePipelines real_ccp;
PFN_vkDestroyPipeline real_dp;
VKAPI_ATTR VkResult VKAPI_CALL csm(VkDevice d, const VkShaderModuleCreateInfo* ci, const VkAllocationCallbacks* a, VkShaderModule* m) {
    const VkResult r = real_csm(d, ci, a, m);
    if (r == VK_SUCCESS && *m) {
        std::lock_guard lk(mu);
        module_bytes[(uint64_t)*m] = ci->codeSize;
        const uint64_t now = spirv += ci->codeSize;
        if (now > peak_spirv.load(std::memory_order_relaxed)) peak_spirv.store(now, std::memory_order_relaxed);
        modules_made++;
    }
    return r;
}
VKAPI_ATTR void VKAPI_CALL dsm(VkDevice d, VkShaderModule m, const VkAllocationCallbacks* a) {
    if (m) {
        std::lock_guard lk(mu);
        if (const auto it = module_bytes.find((uint64_t)m); it != module_bytes.end()) spirv -= it->second, module_bytes.erase(it);
    }
    real_dsm(d, m, a);
}
int64_t made(uint32_t n, const VkPipeline* p) {
    int64_t k = 0;
    for (uint32_t i = 0; i < n; i++) k += p[i] != VK_NULL_HANDLE;
    return k;
}
VKAPI_ATTR VkResult VKAPI_CALL cgp(VkDevice d, VkPipelineCache c, uint32_t n, const VkGraphicsPipelineCreateInfo* ci,
                                   const VkAllocationCallbacks* a, VkPipeline* p) {
    const VkResult r = real_cgp(d, c, n, ci, a, p);
    const int64_t k = made(n, p);
    pipelines += k, pipelines_made += k;
    return r;
}
VKAPI_ATTR VkResult VKAPI_CALL ccp(VkDevice d, VkPipelineCache c, uint32_t n, const VkComputePipelineCreateInfo* ci,
                                   const VkAllocationCallbacks* a, VkPipeline* p) {
    const VkResult r = real_ccp(d, c, n, ci, a, p);
    const int64_t k = made(n, p);
    pipelines += k, pipelines_made += k;
    return r;
}
VKAPI_ATTR void VKAPI_CALL dp(VkDevice d, VkPipeline p, const VkAllocationCallbacks* a) {
    if (p) pipelines--;
    real_dp(d, p, a);
}
}   // namespace mem_account_driver
void mem_account_wrap_device() {
    if (!mem_account_level()) return;
    namespace m = mem_account_driver;
    if (vkx::vkCreateShaderModule == m::csm) return;   // (a second device: wrapped already)
    m::real_csm = vkx::vkCreateShaderModule, vkx::vkCreateShaderModule = m::csm;
    m::real_dsm = vkx::vkDestroyShaderModule, vkx::vkDestroyShaderModule = m::dsm;
    m::real_cgp = vkx::vkCreateGraphicsPipelines, vkx::vkCreateGraphicsPipelines = m::cgp;
    m::real_ccp = vkx::vkCreateComputePipelines, vkx::vkCreateComputePipelines = m::ccp;
    m::real_dp = vkx::vkDestroyPipeline, vkx::vkDestroyPipeline = m::dp;
}
#if defined(__ANDROID__)
// (level 2) scudo's live blocks by their asked size (malloc_info: <alloc size="n" count="c"/>, blocks under the primary's
// largest class, 64 KB; the secondary's are its mallinfo total less these): the biggest sizes by bytes, and the bytes by
// power-of-two band. A size that is one struct's (720 a Program, 552 a state list record) names its holder
static void mem_account_sizes() {
    char* text = nullptr;
    size_t len = 0;
    FILE* f = open_memstream(&text, &len);
    if (!f) return;
    malloc_info(0, f);
    fclose(f);
    std::vector<std::pair<uint64_t, uint64_t>> sizes;   // (size, count)
    uint64_t band[17]{}, all = 0;
    for (const char* p = text; p && (p = strstr(p, "<alloc size=\"")); p++) {
        unsigned long long s = 0, c = 0;
        if (sscanf(p, "<alloc size=\"%llu\" count=\"%llu\"", &s, &c) != 2) continue;
        sizes.push_back({s, c});
        int b = 0;
        while (b < 16 && (2ull << b) <= s) b++;
        band[b] += s * c, all += s * c;
    }
    free(text);
    std::sort(sizes.begin(), sizes.end(), [](const auto& a, const auto& b) { return a.first * a.second > b.first * b.second; });
    std::string top;
    char t[64];
    for (size_t i = 0; i < sizes.size() && i < 16; i++) {
        std::snprintf(t, sizeof t, " %llu B x%llu = %.1f MB;", (unsigned long long)sizes[i].first, (unsigned long long)sizes[i].second,
                      sizes[i].first * sizes[i].second / 1048576.0);
        top += t;
    }
    logf("vk: mem account: heap blocks under 64 KB %.1f MB, the biggest sizes:%s", all / 1048576.0, top.c_str());
    std::string bands;
    for (int b = 0; b < 17; b++) {
        if (band[b] < (1u << 20)) continue;
        std::snprintf(t, sizeof t, " %llu-%llu B %.1f MB;", 1ull << b, (2ull << b) - 1, band[b] / 1048576.0);
        bands += t;
    }
    logf("vk: mem account: heap blocks by size:%s", bands.c_str());
}
#endif
void mem_account_tick() {
    if (!mem_account_level()) return;
    static int64_t next_ms = 0;
    const int64_t now = steady_ms();
    if (now < next_ms) return;
    next_ms = now + 60000;
    namespace m = mem_account_driver;
    char heap[160] = "";
#if defined(__ANDROID__) || defined(__GLIBC__)
    const struct mallinfo a = mallinfo();
    std::snprintf(heap, sizeof heap, "heap %llu MB in use, %llu MB free, %llu MB mapped; ", (unsigned long long)((size_t)a.uordblks >> 20),
                  (unsigned long long)((size_t)a.fordblks >> 20), (unsigned long long)((size_t)a.hblkhd >> 20));
#endif
    size_t modules = 0;
    {
        std::lock_guard lk(m::mu);
        modules = m::module_bytes.size();
    }
    logf("vk: mem account: %sdriver: %zu shader modules live (%.1f MB of SPIR-V, at most %.1f MB; %lld made), %lld pipelines live "
         "(%lld made)", heap, modules, m::spirv.load() / 1048576.0, m::peak_spirv.load() / 1048576.0, (long long)m::modules_made.load(),
         (long long)m::pipelines.load(), (long long)m::pipelines_made.load());
    logf("vk: mem account: programs:%s", progcache_mem_account().c_str());
    logf("vk: mem account: programs' index:%s", programs_mem_account().c_str());
    logf("vk: mem account: draws:%s", draw_mem_account().c_str());
    logf("vk: mem account: textures:%s", texture_mem_account().c_str());
    logf("vk: mem account: memory:%s", memory_mem_account().c_str());
#if defined(__ANDROID__)
    if (mem_account_level() >= 2) mem_account_sizes();
#endif
}

// (claysong, issue 1280) The renderer's C++ allocations at Windows' commit limit (RAM plus the page file full). operator new gets
// nothing from malloc and throws std::bad_alloc; nothing catches it (often nothing can: the unwind itself fails on its way up,
// 0xc00000ff), and the game ends with exception 0x20474343, "An unexpected error", with no wait and no out-of-memory notice.
// The host's own allocations wait there (host/mkw_glue.c hos_alloc_failed); this is the same for the renderer's.
// new_refused is the renderer's new_handler (mkwvk_init): operator new calls it each time malloc refuses and tries again when it
// returns. It returns after 50 ms, for up to 5 s, while the textures give commit back; then the host's out-of-memory line and
// notice, and the game stops (MkwVkHost out_of_memory, version 28; an older host: thrown). A refusal more than
// kNewApartMs after this thread's last try is a new one, with a whole wait of its own. In a NewNothrow scope (vk_new.h) it
// throws at once: that nothrow new's caller has a fallback for its null.
// HOS_TEST_ALLOC_REFUSE=<text> (host/mkw_glue.c's test) whose text is in kNewWhat: at the 600th present one allocation too large
// for any PC is asked for, to see the wait, the line, the notice and the stop in a run (new_refuse_test)
static constexpr int kNewTries = 100;            // (100 x 50 ms: 5 s, as the host's hos_alloc_failed and commit_wait)
static constexpr int kNewTryMs = 50;
static constexpr int64_t kNewApartMs = 250;
static constexpr char kNewWhat[] = "the renderer's C++ allocations";
constinit thread_local int t_new_tries = 0;
constinit thread_local int64_t t_new_last_ms = 0;
static std::atomic<bool (*)(int)> g_new_reclaim_fn{nullptr};
constinit thread_local bool t_in_new_reclaim = false;
void register_new_reclaim(bool (*fn)(int level)) { g_new_reclaim_fn.store(fn, std::memory_order_release); }
static void new_sleep_ms(int ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); }
void new_refused() {
    if (t_new_nothrow) throw std::bad_alloc();   // (libc++'s and libstdc++'s nothrow new: the caller's null)
    if (t_new_tries && steady_ms() - t_new_last_ms > kNewApartMs) t_new_tries = 0;
    if (!t_new_tries) {
        static std::atomic<int> said{0};
        if (said.fetch_add(1, std::memory_order_relaxed) < 8)
            logf("vk: a C++ allocation refused (at the commit limit?): tried again for up to %d s", kNewTries * kNewTryMs / 1000);
    }
    if (t_new_tries < kNewTries) {
        t_new_tries++;
        bool waited = false;
        if (!t_in_new_reclaim) {
            if (auto fn = g_new_reclaim_fn.load(std::memory_order_acquire)) {
                struct Guard { bool& f; Guard(bool& v) : f(v) { f = true; } ~Guard() { f = false; } } guard(t_in_new_reclaim);
                const int level = (t_new_tries >= 2) ? 2 : 1;
                waited = fn(level);
            }
        }
        if (!waited) new_sleep_ms(kNewTryMs);
        t_new_last_ms = steady_ms();
        return;   // (operator new asks malloc again)
    }
    t_new_tries = 0;
    if (host && host->out_of_memory) host->out_of_memory(kNewWhat);   // (does not return)
    throw std::bad_alloc();
}
void new_refuse_test(int64_t presents) {   // (the replay's present, its count)
    static const char* const e = getenv("HOS_TEST_ALLOC_REFUSE");
    if (!e || !*e || presents != 600 || !std::strstr(kNewWhat, e)) return;
    logf("vk: HOS_TEST_ALLOC_REFUSE: one C++ allocation of 1 PB, refused on any PC, to see what a player sees at the commit limit");
    static void* volatile kept;   // (kept: a new and delete of nothing else may be left out by the compiler)
    kept = ::operator new(size_t(1) << 50);
    ::operator delete(kept);
}

static bool hdr_metadata_ext = false;   // (claysong) VK_EXT_hdr_metadata enabled on the device

/// (claysong) The HDR10 swapchain's metadata (hdr_metadata.h: Rec. 2020, the peak the game is told as the mastering peak and
/// MaxCLL, the paper white as MaxFALL), set when the swapchain, the peak or the paper white changes: create_swapchain and each
/// present (vk_replay.cpp do_present). Without it Android's compositor guesses the content's range. RX_VK_HDR_METADATA=0: none,
/// for an A/B of the compositor's own tone mapping
void hdr_metadata_apply() {
    if (!dev.hdr || !dev.swapchain || !hdr_metadata_ext) return;
    static const bool off = [] { const char* e = getenv("RX_VK_HDR_METADATA"); return e && atoi(e) == 0; }();
    static VkSwapchainKHR set_on = VK_NULL_HANDLE;
    static int set_peak = -1, set_white = -1;
    const int peak = hdr_meta::peak_nits(settings_now().hdr_peak_brightness), white = hdr_meta::paper_white_nits(settings_now().hdr_paper_white);
    if (off || (set_on == dev.swapchain && set_peak == peak && set_white == white)) return;
    static VkDevice loaded_for = VK_NULL_HANDLE;
    static PFN_vkSetHdrMetadataEXT set_hdr_metadata = nullptr;
    if (loaded_for != dev.device)
        loaded_for = dev.device, set_hdr_metadata = (PFN_vkSetHdrMetadataEXT)vkGetDeviceProcAddr(dev.device, "vkSetHdrMetadataEXT");
    if (!set_hdr_metadata) return;
    const hdr_meta::Meta m = hdr_meta::make(peak, white);
    VkHdrMetadataEXT md{VK_STRUCTURE_TYPE_HDR_METADATA_EXT};
    md.displayPrimaryRed = {m.red[0], m.red[1]}, md.displayPrimaryGreen = {m.green[0], m.green[1]};
    md.displayPrimaryBlue = {m.blue[0], m.blue[1]}, md.whitePoint = {m.white[0], m.white[1]};
    md.maxLuminance = m.max_luminance, md.minLuminance = m.min_luminance;
    md.maxContentLightLevel = m.max_cll, md.maxFrameAverageLightLevel = m.max_fall;
    set_hdr_metadata(dev.device, 1, &dev.swapchain, &md);
    set_on = dev.swapchain, set_peak = peak, set_white = white;
    logf("vk: HDR metadata: Rec. 2020, mastering peak %d nits, MaxCLL %d, MaxFALL %d (paper white %d nits = PQ %.3f)", peak,
         (int)m.max_cll, (int)m.max_fall, white, hdr_meta::pq_encode((float)white));
}

namespace {

const char* mesh_note = "not offered by the driver";   // (the device line's: mesh_rule::device_note, set by create_device)

bool has_extension(const std::vector<VkExtensionProperties>& all, const char* name) {
    for (const auto& e : all)
        if (!std::strcmp(e.extensionName, name)) return true;
    return false;
}

bool create_instance() {
    uint32_t version = VK_API_VERSION_1_0;
    if (vkEnumerateInstanceVersion) vkEnumerateInstanceVersion(&version);
    if (version < VK_API_VERSION_1_3) {
        logf("vk: the Vulkan loader is %u.%u: 1.3 is needed", VK_VERSION_MAJOR(version), VK_VERSION_MINOR(version));
        return false;
    }
#ifdef _WIN32
    const char* exts[] = {VK_KHR_SURFACE_EXTENSION_NAME, VK_KHR_WIN32_SURFACE_EXTENSION_NAME};
    const uint32_t n_exts = 2;
#else
    // (linux: every window system's surface the loader has, for whichever one SDL's window is on: X11 or Wayland)
    const char* exts[4] = {VK_KHR_SURFACE_EXTENSION_NAME};
    uint32_t n_exts = 1;
    {
        uint32_t n = 0;
        vkEnumerateInstanceExtensionProperties(nullptr, &n, nullptr);
        std::vector<VkExtensionProperties> all(n);
        vkEnumerateInstanceExtensionProperties(nullptr, &n, all.data());
        for (const char* want : {"VK_KHR_xlib_surface", "VK_KHR_xcb_surface", "VK_KHR_wayland_surface", "VK_KHR_android_surface"})
            if (has_extension(all, want)) exts[n_exts++] = want;
    }
#endif
#ifndef _WIN32
    // (claysong) Mesa's Intel compiler (driconf shader_spilling_rate, read when the driver loads, ignored by the others): when a
    // program does not fit its registers it spills some and allocates the whole program again, rounds of one at first and then
    // of (spilled so far / rate). Held to 32 lanes an Iris Xe has 32 registers a lane, and MKW's large compute programs spill
    // thousands: at Mesa's default one is not built after 20 minutes and 13 GB, at 2 in 32 s and 1.7 GB (3 and 4 are much
    // slower). The programs that do not spill are built the same; the driver's estimate of those that do goes from 12% better
    // to 53% worse. A value the player set is kept
    setenv("shader_spilling_rate", "2", 0);
#ifdef __ANDROID__
    if (env_on("RX_VK_TU_ICACHE_MISS"))
        setenv("tu_independent_icache_miss", "true", 0);
    if (env_on("RX_VK_TU_FAST_BORDER"))
        setenv("tu_enable_fast_border_color_for_undefined_formats", "true", 0);
    if (env_on("RX_VK_TU_OOB_UBO"))
        setenv("tu_allow_oob_indirect_ubo_loads", "true", 0);
    if (env_on("RX_VK_TU_DISABLE_CONS_LRZ"))
        setenv("disable_conservative_lrz", "true", 0);
    if (env_on("RX_VK_TU_UBWC_FLAG_HINT"))
        setenv("FD_DEV_FEATURES", "enable_tp_ubwc_flag_hint=1", 0);
#endif
#endif
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.pApplicationName = "mkw-recomp";
    app.apiVersion = VK_API_VERSION_1_3;
    VkInstanceCreateInfo ci{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ci.pApplicationInfo = &app;
    std::vector<const char*> ext_list(exts, exts + n_exts);
    std::vector<const char*> layers;
    // (claysong) Claysong's own layer under NVIDIA Streamline, while that makes DLSS FG's frames (vk_dlssg_layer.h): the
    // instance is made without it, and without what it asks, when the loader refuses it
    const char* const dlssg_layer = dlssg_instance_layer();
    size_t without_layer = 0;
    {   // (claysong) what NVIDIA DLSS needs (vk_dlss.cpp; nothing in a build without it)
        uint32_t n = 0;
        vkEnumerateInstanceExtensionProperties(nullptr, &n, nullptr);
        std::vector<VkExtensionProperties> all(n);
        vkEnumerateInstanceExtensionProperties(nullptr, &n, all.data());
        dlss_instance_extensions(ext_list, all);
        xess_instance_extensions(ext_list, all, app.apiVersion);   // (claysong: Intel XeSS's, when its library is there: vk_xess.cpp)
        headset::instance_extensions(ext_list, all);   // (claysong: the headset's runtime's, with the Headset row on: vk_headset.cpp)
        // (claysong) the HDR10 colour space for the Insert menu's HDR (the menu's settings are read after the instance is made, so
        // whenever the driver has it; the SDR choice in create_swapchain keeps to the sRGB surface)
        if (has_extension(all, VK_EXT_SWAPCHAIN_COLOR_SPACE_EXTENSION_NAME))
            ext_list.push_back(VK_EXT_SWAPCHAIN_COLOR_SPACE_EXTENSION_NAME), dev.swapchain_colorspace = true;
        // (RX_VK_DEBUG_LABELS=1, diag: the passes' and dispatches' labels, vk_gprof.cpp dlabel_*)
        if (env_on("RX_VK_DEBUG_LABELS") && has_extension(all, VK_EXT_DEBUG_UTILS_EXTENSION_NAME))
            ext_list.push_back(VK_EXT_DEBUG_UTILS_EXTENSION_NAME);
        without_layer = ext_list.size();
        if (dlssg_layer) dlssg_layer_instance_extensions(ext_list, all);
    }
    ci.ppEnabledExtensionNames = ext_list.data();
    // RX_VK_VALIDATION=1: the Khronos validation layer (when installed)
    if (env_on("RX_VK_VALIDATION")) layers.push_back("VK_LAYER_KHRONOS_validation");
    VkResult made = VK_ERROR_INITIALIZATION_FAILED;
    for (int with_layer = dlssg_layer ? 1 : 0; with_layer >= 0 && made != VK_SUCCESS; with_layer--) {
        if (with_layer) layers.push_back(dlssg_layer);
        ci.enabledExtensionCount = (uint32_t)(with_layer ? ext_list.size() : without_layer);
        ci.enabledLayerCount = (uint32_t)layers.size();
        ci.ppEnabledLayerNames = layers.empty() ? nullptr : layers.data();
        made = vkCreateInstance(&ci, nullptr, &dev.instance);
        if (with_layer) layers.pop_back();
        if (with_layer && made != VK_SUCCESS)
            logf("vk: the instance was not made with Claysong's layer under Streamline (VkResult %d): made without it", (int)made);
    }
    if (made != VK_SUCCESS) {
        logf("vk: vkCreateInstance failed");
        return false;
    }
    load_instance(dev.instance);
    dlabel_init();   // (RX_VK_DEBUG_LABELS: vk_gprof.cpp)
    return true;
}

bool pick_device() {
    menu_init();
    uint32_t n = 0;
    vkEnumeratePhysicalDevices(dev.instance, &n, nullptr);
    std::vector<VkPhysicalDevice> all(n);
    vkEnumeratePhysicalDevices(dev.instance, &n, all.data());
    if (!n) {   // (claysong) no device at all: no Vulkan driver lists a GPU. Why, where the PC says (NVIDIA's driver not loaded, a
                // real-time kernel): the window after the start reads this line (builder/crates/crash/src/facts.rs)
        ClaysongNoGpu why;
#ifdef _WIN32
        claysong_no_gpu_probe(nullptr, &why);
#else
        claysong_no_gpu_probe("", &why);
#endif
        char line[400];
        claysong_no_gpu_line(line, sizeof line, &why);
        logf("vk: %s", line);
    }

    std::vector<uint32_t> valid_gpus;
    gpu_device_names.clear();
    gpu_device_cards.clear();
    for (uint32_t i = 0; i < n; i++) {
        VkPhysicalDeviceProperties p;
        vkGetPhysicalDeviceProperties(all[i], &p);
        logf("vk: device %u: %s, Vulkan %u.%u, driver %#x, type %d, id %04x:%04x", i, p.deviceName,
             VK_API_VERSION_MAJOR(p.apiVersion), VK_API_VERSION_MINOR(p.apiVersion), p.driverVersion, (int)p.deviceType,
             p.vendorID, p.deviceID);
        if (p.apiVersion >= VK_API_VERSION_1_3) {
            valid_gpus.push_back(i);
            gpu_device_names.push_back(p.deviceName);
            gpu_device_cards.push_back({p.vendorID, p.deviceID});   // (the row's saved card: gpu_choice.h card_id)
        }
    }
    menu_set_gpu_count((int)valid_gpus.size());

    // (AMD laptops) With AMD graphics in the processor and an AMD card, Windows has two AMD drivers installed, one an
    // adapter, and each one's Vulkan driver lists every AMD GPU: the card shows up twice. It came first through the
    // processor graphics' driver, which the card's own update leaves as it was: on an RX 7700S that older driver
    // (amdvlk64.dll 32.0.11036.4002) crashed in its shader compiler (0xc0000409) on the game's compute pipelines while
    // the card's 32.0.32015.7029 built them. The same kind of GPU twice: the one with the newer driver wins.
    // RX_VK_DEVICE=<n> or opts.gpu_device: that device, as listed in the log
    int best = -1, best_score = -1;
    uint32_t best_driver = 0;
    int target_raw_idx = -1;
    if (const char* want = getenv("RX_VK_DEVICE")) {
        if (*want) target_raw_idx = atoi(want);
    } else if (const int k = gpu_choice::menu_device(opts.gpu_device, (int)valid_gpus.size()); k >= 0) {
        target_raw_idx = (int)valid_gpus[k];
    }

    for (uint32_t i : valid_gpus) {
        VkPhysicalDeviceProperties p;
        vkGetPhysicalDeviceProperties(all[i], &p);
        if (target_raw_idx >= 0) {
            if ((int)i == target_raw_idx) best = (int)i, best_score = 3;
            continue;
        }
        const int score = p.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ? 2 :
                          p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? 1 : 0;
        if (score > best_score || (score == best_score && p.driverVersion > best_driver))
            best = (int)i, best_score = score, best_driver = p.driverVersion;
    }
    if (best < 0 && target_raw_idx >= 0) {
        logf("vk: preferred device %d not available or lacks Vulkan 1.3, falling back to auto selection", target_raw_idx);
        for (uint32_t i : valid_gpus) {
            VkPhysicalDeviceProperties p;
            vkGetPhysicalDeviceProperties(all[i], &p);
            const int score = p.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ? 2 :
                              p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? 1 : 0;
            if (score > best_score || (score == best_score && p.driverVersion > best_driver))
                best = (int)i, best_score = score, best_driver = p.driverVersion;
        }
    }
    if (best < 0) {
        logf("vk: no Vulkan 1.3 GPU");
        return false;
    }
    dev.physical = all[best];
    vkGetPhysicalDeviceProperties(dev.physical, &dev.props);
    vkGetPhysicalDeviceMemoryProperties(dev.physical, &dev.memory);
    return true;
}

/// (claysong) Whether the shaders' float adds to storage buffers are asked to be the GPU's own atomic (create_device):
/// RX_VK_NATIVE_FADD by the switches' rule (claysong_env.h env_value_off: 0, false, off, no or empty is off, any other
/// value on); unset, with NVIDIA's driver, with AMD's Windows driver on Radeon 860M/840M (0x1114) from 0x8001a0
/// (Adrenalin 26.10.1), and with Intel's Windows driver on the GPU families it was run on: the Xe-LPG
/// iGPUs of Meteor Lake and Arrow Lake (PCI device 0x7Dxx) from driver 101.9175 on (Intel's Windows driverVersion is
/// 101 << 14 | 9175); the Arc B-series cards, Battlemage (PCI device 0xE2xx), from 101.9154 on; the Xe3 iGPUs of
/// Panther Lake (PCI device 0xB0xx) from 101.9150 on; and the Xe2 iGPUs of Lunar Lake (PCI device 0x64xx) from 101.8991
/// on (an Arc 140V, 0x64A0). There the loop loses the device, or loses adds, in the sky's light
/// sums (499dbfd0): exposure far too high, a milky white haze. Intel's other GPUs on Windows (Iris Xe and UHD, Arc A-series), older drivers, AMD's other GPUs
/// and Mesa's Intel driver report the feature too but were not tried: they keep the loop unless the switch asks,
/// until runs on them say otherwise
static bool native_fadd_wanted(const char* env, VkDriverId driver, uint32_t device, uint32_t version, bool windows) {
    if (env) return !env_value_off(env);
    return policy_rule::native_fadd_listed(driver, device, version, windows);   // (device_policy.h: the one list of drivers and families)
}

bool present_queue2_on() {
    static const bool on = [] {
        const char* e = getenv("RX_VK_PRESENT_QUEUE2");
#ifdef __ANDROID__
        return !e || atoi(e) != 0;
#else
        return e && atoi(e) != 0;
#endif
    }();
    return on;
}

bool create_device() {
    dlssg_device(dev.physical);   // (claysong: Streamline asked whether DLSS FG runs on the GPU chosen; no: it gives up, vk_dlssg.cpp)
    uint32_t n = 0;
    vkEnumerateDeviceExtensionProperties(dev.physical, nullptr, &n, nullptr);
    std::vector<VkExtensionProperties> exts(n);
    vkEnumerateDeviceExtensionProperties(dev.physical, nullptr, &n, exts.data());
    std::vector<const char*> want = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    auto optional = [&](const char* name, bool& flag) {
        flag = has_extension(exts, name);
        if (flag) want.push_back(name);
    };
    // (the driver, asked once before anything is decided by it: the mesh mode and the float add below, and the facts)
    VkPhysicalDeviceDriverProperties fadd_driver{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    {
        VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
        p2.pNext = &fadd_driver;
        vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    }
    // (how task and mesh programs run, mesh_mode.h: the mesh_program_path setting (RX_VK_MESH_SHADERS=native or compute),
    // read at the start; Auto, Automatic. RX_VK_FORCE_MESH_FALLBACK=1, a test, is Compute over it: mesh shaders not used where they are, so the no-mesh
    // fallback the GTX 10xx and RX 5000 cards run can be tried on any GPU)
    static const mesh_rule::Choice mesh_choice = mesh_rule::choose(setting_word(settings_start().mesh_program_path, {nullptr, "native", "compute"}),
                                                                   getenv("RX_VK_FORCE_MESH_FALLBACK"));
    const int mesh_mode = mesh_choice.mode;
    // (claysong) RADV's native task/mesh path deadlocks the GPU: the gfx ring and RADV's gang compute ring
    // end up waiting on each other, and a mesh-only draw hangs with the compute queue empty (devcoredumps on an
    // RX 6800: no VM fault; waves stuck on gfx in the second). Task + mesh draws alone on the fallback still crash, so
    // only full Compute is stable there, and the reports span Navi 2x (RX 6800, RX 6600 XT) and the APUs (the Steam Deck
    // OLED's Van Gogh, RDNA2; the ROG Xbox Ally X, RDNA3.5). With RADV, Automatic picks Compute; Native stays a choice
    // (RX_VK_MESH_SHADERS=native). RDNA1 and older have no mesh shaders on RADV: for them a no-op. The log says the driver
    // offers them all the same (mesh_rule::device_note). (By the driver, device_policy.h mesh_mode: AMDVLK, which does
    // not show the deadlock, keeps native as its Automatic)
    // (the card's own, before the mode below: whether it has task and mesh shaders, for the Quality preset Auto (this PC), which
    // must not put a card that has them on Minimum because this run uses Compute)
    if (has_extension(exts, VK_EXT_MESH_SHADER_EXTENSION_NAME)) {
        VkPhysicalDeviceMeshShaderFeaturesEXT m{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MESH_SHADER_FEATURES_EXT};
        VkPhysicalDeviceFeatures2 f2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &m};
        vkGetPhysicalDeviceFeatures2(dev.physical, &f2);
        dev.mesh_capable = m.meshShader && m.taskShader;
    }
    int mesh_mode_used = mesh_mode;
    if (mesh_mode_used == 0 && fadd_driver.driverID == VK_DRIVER_ID_MESA_RADV) mesh_mode_used = 2;
    const bool radv_compute = mesh_mode == 0 && mesh_mode_used == 2;
    if (mesh_mode_used == 2) dev.mesh_shader = false;
    else optional(VK_EXT_MESH_SHADER_EXTENSION_NAME, dev.mesh_shader);
    optional(VK_EXT_EXTERNAL_MEMORY_HOST_EXTENSION_NAME, dev.external_memory_host);
    optional(VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME, dev.external_memory_fd);   // (guest memory as udmabufs: vk_memory.cpp import_dma_buf)
    if (dev.external_memory_fd) optional(VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME, dev.dma_buf_import);
    optional(VK_KHR_PIPELINE_LIBRARY_EXTENSION_NAME, dev.pipeline_library);
    bool module_id = false;   // (not a field of dev: vk_state.h is part of the translator's stamp)
    optional(VK_EXT_SHADER_MODULE_IDENTIFIER_EXTENSION_NAME, module_id);
    if (dev.pipeline_library) optional(VK_EXT_GRAPHICS_PIPELINE_LIBRARY_EXTENSION_NAME, dev.graphics_pipeline_library);
    optional(VK_EXT_CUSTOM_BORDER_COLOR_EXTENSION_NAME, dev.custom_border_color);
    optional(VK_EXT_EXTENDED_DYNAMIC_STATE_3_EXTENSION_NAME, dev.dynamic_state3);
    optional(VK_EXT_DEPTH_CLIP_CONTROL_EXTENSION_NAME, dev.depth_clip_control);
    optional(VK_EXT_ROBUSTNESS_2_EXTENSION_NAME, dev.null_descriptor);
    optional(VK_EXT_PIPELINE_ROBUSTNESS_EXTENSION_NAME, dev.pipeline_robustness);
    optional(VK_EXT_INDEX_TYPE_UINT8_EXTENSION_NAME, dev.index_uint8);
    optional(VK_KHR_PUSH_DESCRIPTOR_EXTENSION_NAME, dev.push_descriptor);
    optional(VK_EXT_CONDITIONAL_RENDERING_EXTENSION_NAME, dev.conditional_rendering);
    optional(VK_EXT_PROVOKING_VERTEX_EXTENSION_NAME, dev.provoking_vertex);
    optional(VK_EXT_VERTEX_ATTRIBUTE_DIVISOR_EXTENSION_NAME, dev.vertex_divisor);
    optional(VK_EXT_SHADER_STENCIL_EXPORT_EXTENSION_NAME, dev.stencil_export);
    optional(VK_EXT_MEMORY_BUDGET_EXTENSION_NAME, dev.memory_budget);
    // (claysong, RX_VK_MEMORY_PRIORITY, off by default: memory_priority.h. The extension is asked for only with the switch on)
    if (memory_priority::parse(getenv("RX_VK_MEMORY_PRIORITY")).on) optional(VK_EXT_MEMORY_PRIORITY_EXTENSION_NAME, dev.memory_priority);
#ifdef VK_KHR_pipeline_executable_properties
    const bool want_pipe_exec_props = env_on("RX_VK_IR3_STATS");
    // (RX_VK_IR3_DISASM=<file of program keys>|all, diag: the same extension, for the listed programs' ir3 alone: vk_draw.cpp)
    const char* const ir3_disasm_env = getenv("RX_VK_IR3_DISASM");
    const bool want_ir3_disasm = ir3_disasm_env && *ir3_disasm_env && strcmp(ir3_disasm_env, "0") != 0;
    if (want_pipe_exec_props || want_ir3_disasm)
        optional(VK_KHR_PIPELINE_EXECUTABLE_PROPERTIES_EXTENSION_NAME, dev.pipe_exec_props);
#else
    const bool want_pipe_exec_props = false, want_ir3_disasm = false;
#endif
    // Wave 111 (RX_VK_PHONE_VRS, opt-in default off): hardware VRS (2x1 or 2x2) on 3D scene passes only.
    const char* const vrs_env = getenv("RX_VK_PHONE_VRS");
    uint32_t want_vrs_w = 1, want_vrs_h = 1;
    if (vrs_env && !strcmp(vrs_env, "2x1")) want_vrs_w = 2, want_vrs_h = 1;
    else if (vrs_env && !strcmp(vrs_env, "2x2")) want_vrs_w = 2, want_vrs_h = 2;
    // (phase 2: RX_VK_PHONE_VRS=cap: the extension and the pipelines' dynamic shading rate only, every pass at 1x1; the live
    // RX_VK_P2_VRS / RX_VK_P2_VRS_FOL pick coarse rates per program at draw. Not in any cache stamp: Turnip's pipeline hash
    // (tu_hash_shaders) has no dynamic state, translator_stamp no VRS)
    const bool want_vrs = (want_vrs_w > 1 || want_vrs_h > 1) || (vrs_env && !strcmp(vrs_env, "cap"));
    bool want_vrs_ext = false;
    if (want_vrs) optional(VK_KHR_FRAGMENT_SHADING_RATE_EXTENSION_NAME, want_vrs_ext);
    optional(VK_EXT_IMAGE_2D_VIEW_OF_3D_EXTENSION_NAME, dev.view_2d_of_3d);
    // (claysong) off by default: a marker before each draw and dispatch costs recording time on every draw (an A/B on
    // an RTX 3090 at 1080p, Overworld Field: +8 % fps with them off, within the runs' spread). They once kept the device from being lost on
    // NVIDIA Windows (nvlddmkm event 153, every run without them; the extension alone, RX_VK_CHECKPOINTS=ext, did not
    // keep it): the race they hide is not found yet, so a device lost there is the thing to look for first.
    // RX_VK_CHECKPOINTS=1 (or ext: the extension alone): on
    if (const char* c = getenv("RX_VK_CHECKPOINTS"); c && strcmp(c, "0") != 0)
        optional(VK_NV_DEVICE_DIAGNOSTIC_CHECKPOINTS_EXTENSION_NAME, dev.checkpoints);
    // (asked for only: a marker written twice a draw, where the NV ones are not there to hide a race)
    if (const char* c = getenv("RX_VK_CHECKPOINTS"); !dev.checkpoints && c && strcmp(c, "0") != 0 && strcmp(c, "ext") != 0)
        optional(VK_AMD_BUFFER_MARKER_EXTENSION_NAME, dev.buffer_marker);
    optional(VK_EXT_DEVICE_FAULT_EXTENSION_NAME, dev.device_fault);
    optional(VK_KHR_COOPERATIVE_MATRIX_EXTENSION_NAME, dev.coop_matrix);
    // (claysong) f16 pair dot products into f32 (v_dot2_f32_f16 on RADV): the software multiplies' Dot2 form, vk_coopmat.cpp
    // choose_software_form. Asked for only where that form can be tried, by its own rules (software_dot2_extension_wanted:
    // RADV and AMD RDNA 4 on AMD's proprietary driver, RX_VK_MMA_UNROLL and RX_VK_MMA_DOT2 over them), as whether the
    // multiplies run in software (no cooperative matrices, or their tests failing) is known only once the device is made.
    // Only with Vulkan headers that have it (1.4.345 does)
#ifdef VK_VALVE_shader_mixed_float_dot_product
    if (software_dot2_extension_wanted(fadd_driver.driverID, dev.props))
        optional(VK_VALVE_SHADER_MIXED_FLOAT_DOT_PRODUCT_EXTENSION_NAME, dev.mixed_dot_f16);
#endif
    optional(VK_KHR_MAINTENANCE_5_EXTENSION_NAME, dev.maintenance5);
    optional(VK_KHR_LOAD_STORE_OP_NONE_EXTENSION_NAME, dev.load_store_op_none);
    if (!dev.load_store_op_none)
        optional(VK_EXT_LOAD_STORE_OP_NONE_EXTENSION_NAME, dev.load_store_op_none);
    bool want_unused_att = false;
    optional(VK_EXT_DYNAMIC_RENDERING_UNUSED_ATTACHMENTS_EXTENSION_NAME, want_unused_att);
    bool wg_explicit = false;
    optional(VK_KHR_WORKGROUP_MEMORY_EXPLICIT_LAYOUT_EXTENSION_NAME, wg_explicit);
    bool sg_uniform_cf_ext = false;
#ifdef VK_KHR_shader_subgroup_uniform_control_flow
    optional(VK_KHR_SHADER_SUBGROUP_UNIFORM_CONTROL_FLOW_EXTENSION_NAME, sg_uniform_cf_ext);
#else
    optional("VK_KHR_shader_subgroup_uniform_control_flow", sg_uniform_cf_ext);
#endif
    // (claysong) the GPU's own float add on storage buffers: the game's RED/ATOM.ADD.F32 become one OpAtomicFAddEXT instead
    // of a compare-exchange loop, which gives up after CAS_LOOP_MAX_TRIES attempts and loses that add (eden
    // spirv_emit_context.cpp DefineStorageBuffers). By default with NVIDIA's driver, AMD's Windows driver on 0x1114 from 0x8001a0, and Intel's Windows driver on the
    // Meteor Lake, Arrow Lake, Panther Lake and Lunar Lake iGPUs and the Arc B-series (native_fadd_wanted); the native_float_add setting (RX_VK_NATIVE_FADD) On asks for it on any GPU,
    // Off keeps the loop on every one, the extension not even enabled
    const SettingText fadd_setting = setting_choice(settings_start().native_float_add);
    const char* const fadd_env = fadd_setting.c_str();
#ifdef _WIN32
    constexpr bool fadd_windows = true;
#else
    constexpr bool fadd_windows = false;
#endif
    const bool fadd_wanted = native_fadd_wanted(fadd_env, fadd_driver.driverID, dev.props.deviceID, dev.props.driverVersion, fadd_windows);
    bool atomic_float = false;
    if (fadd_wanted) optional(VK_EXT_SHADER_ATOMIC_FLOAT_EXTENSION_NAME, atomic_float);
    optional(VK_KHR_SWAPCHAIN_MUTABLE_FORMAT_EXTENSION_NAME, dev.swap_mutable);   // (claysong: the overlays, vk_paint.cpp)
    optional(VK_EXT_HDR_METADATA_EXTENSION_NAME, hdr_metadata_ext);   // (claysong: the HDR10 swapchain's metadata, hdr_metadata_apply)
    dlss_device_extensions(want, exts);   // (claysong: NVIDIA DLSS's, vk_dlss.cpp)
    dlss_fg_device_extensions(want, exts);   // (claysong: NVIDIA DLSS Frame Generation's through NGX, asked of NGX)
    bool fsr_descriptor_buffer = false;   // (claysong, linux: only with a Vulkan FSR 4 library beside the game, vk_fsr4.cpp)
    if (fsr4_wants_descriptor_buffer()) optional(VK_EXT_DESCRIPTOR_BUFFER_EXTENSION_NAME, fsr_descriptor_buffer);
    xess_device_extensions(want, exts);   // (claysong: Intel XeSS's, when its library is there and the instance took its own)
    reflex_device_extensions(want, exts);   // (claysong: NVIDIA Reflex's, vk_reflex.cpp)
    dlssg_layer_device_extensions(want, exts);   // (claysong: present timing for Claysong's layer under Streamline, vk_dlssg_layer.cpp)
    antilag_device_extensions(want, exts);   // (claysong: AMD Anti-Lag 2's, vk_antilag.cpp)
    headset::device_extensions(want, exts);   // (claysong: the headset's runtime's, vk_headset.cpp)

    // the queue: one family for graphics, compute and transfer
    vkGetPhysicalDeviceQueueFamilyProperties(dev.physical, &n, nullptr);
    std::vector<VkQueueFamilyProperties> families(n);
    vkGetPhysicalDeviceQueueFamilyProperties(dev.physical, &n, families.data());
    dev.queue_family = UINT32_MAX;
    for (uint32_t i = 0; i < n && dev.queue_family == UINT32_MAX; i++)
        if ((families[i].queueFlags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) ==
            (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT))
            dev.queue_family = i;
    if (dev.queue_family == UINT32_MAX) return false;
    const float priority = 1.0f;
    VkDeviceQueueCreateInfo q{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    q.queueFamilyIndex = dev.queue_family;
    q.queueCount = 1;
    q.pQueuePriorities = &priority;
    // (claysong) The presents on a queue of a compute family of their own, beside the replay's: the Present queue row (off
    // by default on every PC). On the replay's queue vkQueuePresentKHR blocks with dev.present_mu
    // held, ~0.8 ms a present with frame interpolation at 4x and up to 8, and the game's main and presentation threads wait
    // there to submit. A second queue of the graphics family takes that lock off the presents, but its presents block longer
    // (~2-4 ms: the graphics work of the two queues takes turns on the GPU) and the made frames are shown late more often.
    // A compute family's queue runs beside the graphics work: ~10% more fps in Overworld Field at 4x, far fewer long frames, and
    // evenly shown made frames. The swapchain's images are shared by both families (vk_main.cpp create_swapchain), and a
    // family that cannot present to the window leaves it off.
    // Off by default: it loses the GPU on some NVIDIA cards (RTX 4090, RTX 5080) seconds after frame generation starts, a
    // fault never placed; the row Off (LONGSHOT_SET=system/developer:present_queue=false for a run) stops it.
    // The Debug tab's Present queue row chooses: the game's value as the run started (the run's --set or LONGSHOT_SET over the
    // file's).
    uint32_t compute_family = UINT32_MAX;
    {
        const bool want = settings_start().present_queue != 0;
        for (uint32_t i = 0; want && i < n && compute_family == UINT32_MAX; i++)
            if ((families[i].queueFlags & VK_QUEUE_COMPUTE_BIT) && !(families[i].queueFlags & VK_QUEUE_GRAPHICS_BIT))
                compute_family = i;
    }
    static const float priorities[2] = {1.0f, 1.0f};
    std::vector<VkDeviceQueueCreateInfo> qs;
    auto queues = [&](uint32_t family, uint32_t count) {
        for (auto& x : qs)
            if (x.queueFamilyIndex == family) { x.queueCount = std::max(x.queueCount, count); return; }
        VkDeviceQueueCreateInfo x{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
        x.queueFamilyIndex = family, x.queueCount = count, x.pQueuePriorities = priorities;
        qs.push_back(x);
    };
    queues(dev.queue_family, 1);
    if (compute_family != UINT32_MAX) queues(compute_family, 1);
    const bool use_present_queue2 = compute_family == UINT32_MAX && dev.queue_family < n &&
                                    families[dev.queue_family].queueCount >= 2 && present_queue2_on();
    if (use_present_queue2) queues(dev.queue_family, 2);
    (void)q;
    // (the presenter thread's waits for its presents to be shown: VK_KHR_present_id + VK_KHR_present_wait, where the driver has them)
    const bool want_present_wait = has_extension(exts, VK_KHR_PRESENT_ID_EXTENSION_NAME) &&
                                   has_extension(exts, VK_KHR_PRESENT_WAIT_EXTENSION_NAME);
    if (want_present_wait)
        for (const char* name : { VK_KHR_PRESENT_ID_EXTENSION_NAME, VK_KHR_PRESENT_WAIT_EXTENSION_NAME }) {
            bool listed = false;
            for (const char* w : want) {
                if (!strcmp(w, name)) { listed = true; break; }
            }
            if (!listed) want.push_back(name);
        }

    // features: what the hardware has of what the replay uses (all of them on the GPUs MKW-class hardware maps to)
    VkPhysicalDeviceMeshShaderFeaturesEXT mesh{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MESH_SHADER_FEATURES_EXT};
    VkPhysicalDeviceRobustness2FeaturesEXT robust2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT};
    VkPhysicalDeviceIndexTypeUint8FeaturesEXT u8{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_INDEX_TYPE_UINT8_FEATURES_EXT};
    VkPhysicalDeviceVulkan13Features f13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    VkPhysicalDeviceVulkan12Features f12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
    VkPhysicalDeviceVulkan11Features f11{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES};
    VkPhysicalDeviceFeatures2 f{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    f.pNext = &f11, f11.pNext = &f12, f12.pNext = &f13;
    VkPhysicalDeviceExtendedDynamicState3FeaturesEXT eds3{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_EXTENDED_DYNAMIC_STATE_3_FEATURES_EXT};
    VkPhysicalDeviceCustomBorderColorFeaturesEXT border{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CUSTOM_BORDER_COLOR_FEATURES_EXT};
    VkPhysicalDeviceDepthClipControlFeaturesEXT clip{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEPTH_CLIP_CONTROL_FEATURES_EXT};
    VkPhysicalDeviceConditionalRenderingFeaturesEXT cond{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_CONDITIONAL_RENDERING_FEATURES_EXT};
    VkPhysicalDeviceProvokingVertexFeaturesEXT pv{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROVOKING_VERTEX_FEATURES_EXT};
    VkPhysicalDeviceGraphicsPipelineLibraryFeaturesEXT gpl{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_GRAPHICS_PIPELINE_LIBRARY_FEATURES_EXT};
    void** tail = &f13.pNext;
    // (claysong: the load at a program's create call makes a pipeline from the caches by its module's identifier, without the
    // program's code: vk_programs.h. Nothing else uses it)
    VkPhysicalDeviceShaderModuleIdentifierFeaturesEXT module_idf{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_MODULE_IDENTIFIER_FEATURES_EXT};
    if (module_id) *tail = &module_idf, tail = &module_idf.pNext;
    if (dev.mesh_shader) *tail = &mesh, tail = &mesh.pNext;
    if (dev.null_descriptor) *tail = &robust2, tail = &robust2.pNext;
    VkPhysicalDevicePipelineRobustnessFeaturesEXT pipe_robust{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PIPELINE_ROBUSTNESS_FEATURES_EXT};
    if (dev.pipeline_robustness) *tail = &pipe_robust, tail = &pipe_robust.pNext;
    if (dev.index_uint8) *tail = &u8, tail = &u8.pNext;
    if (dev.dynamic_state3) *tail = &eds3, tail = &eds3.pNext;
    if (dev.custom_border_color) *tail = &border, tail = &border.pNext;
    if (dev.depth_clip_control) *tail = &clip, tail = &clip.pNext;
    if (dev.conditional_rendering) *tail = &cond, tail = &cond.pNext;
    if (dev.provoking_vertex) *tail = &pv, tail = &pv.pNext;
    VkPhysicalDeviceVertexAttributeDivisorFeaturesEXT vdiv{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VERTEX_ATTRIBUTE_DIVISOR_FEATURES_EXT};
    if (dev.vertex_divisor) *tail = &vdiv, tail = &vdiv.pNext;
    if (dev.graphics_pipeline_library) *tail = &gpl, tail = &gpl.pNext;
    VkPhysicalDeviceFaultFeaturesEXT fault{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FAULT_FEATURES_EXT};
    if (dev.device_fault) *tail = &fault, tail = &fault.pNext;
    VkPhysicalDeviceImage2DViewOf3DFeaturesEXT v2d3d{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_IMAGE_2D_VIEW_OF_3D_FEATURES_EXT};
    if (dev.view_2d_of_3d) *tail = &v2d3d, tail = &v2d3d.pNext;
    VkPhysicalDeviceMemoryPriorityFeaturesEXT mem_priority{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PRIORITY_FEATURES_EXT};
    if (dev.memory_priority) *tail = &mem_priority, tail = &mem_priority.pNext;
#ifdef VK_KHR_pipeline_executable_properties
    VkPhysicalDevicePipelineExecutablePropertiesFeaturesKHR pipe_exec{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PIPELINE_EXECUTABLE_PROPERTIES_FEATURES_KHR};
    if (dev.pipe_exec_props) *tail = &pipe_exec, tail = &pipe_exec.pNext;
#endif
    VkPhysicalDeviceFragmentShadingRateFeaturesKHR vrs_feat{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FRAGMENT_SHADING_RATE_FEATURES_KHR};
    if (want_vrs_ext) *tail = &vrs_feat, tail = &vrs_feat.pNext;
    VkPhysicalDeviceCooperativeMatrixFeaturesKHR coop{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_FEATURES_KHR};
    if (dev.coop_matrix) *tail = &coop, tail = &coop.pNext;
#ifdef VK_VALVE_shader_mixed_float_dot_product
    VkPhysicalDeviceShaderMixedFloatDotProductFeaturesVALVE mixed_dot{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_MIXED_FLOAT_DOT_PRODUCT_FEATURES_VALVE};
    if (dev.mixed_dot_f16) *tail = &mixed_dot, tail = &mixed_dot.pNext;
#endif
    VkPhysicalDeviceMaintenance5FeaturesKHR m5{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_5_FEATURES_KHR};
    if (dev.maintenance5) *tail = &m5, tail = &m5.pNext;
    VkPhysicalDeviceDynamicRenderingUnusedAttachmentsFeaturesEXT unused_att{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_UNUSED_ATTACHMENTS_FEATURES_EXT};
    if (want_unused_att) *tail = &unused_att, tail = &unused_att.pNext;
    VkPhysicalDeviceWorkgroupMemoryExplicitLayoutFeaturesKHR wg_layout{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_WORKGROUP_MEMORY_EXPLICIT_LAYOUT_FEATURES_KHR};
    if (wg_explicit) *tail = &wg_layout, tail = &wg_layout.pNext;
#ifdef VK_KHR_shader_subgroup_uniform_control_flow
    VkPhysicalDeviceShaderSubgroupUniformControlFlowFeaturesKHR sg_ucf{
        VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_SUBGROUP_UNIFORM_CONTROL_FLOW_FEATURES_KHR};
    if (sg_uniform_cf_ext) *tail = &sg_ucf, tail = &sg_ucf.pNext;
#endif
    VkPhysicalDeviceShaderAtomicFloatFeaturesEXT afloat{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_ATOMIC_FLOAT_FEATURES_EXT};
    if (atomic_float) *tail = &afloat, tail = &afloat.pNext;
    VkPhysicalDeviceDescriptorBufferFeaturesEXT descriptor_buffer{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_BUFFER_FEATURES_EXT};
    if (fsr_descriptor_buffer) *tail = &descriptor_buffer, tail = &descriptor_buffer.pNext;
    reflex_device_features(tail);   // (present ids, when NVIDIA Reflex's extensions are there)
    dlssg_layer_device_features(tail);   // (claysong: present timing's, when its extensions were added)
    VkPhysicalDevicePresentIdFeaturesKHR present_id{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PRESENT_ID_FEATURES_KHR};
    VkPhysicalDevicePresentWaitFeaturesKHR present_wait{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PRESENT_WAIT_FEATURES_KHR};
    if (want_present_wait) {
        if (!reflex_present_id_features()) *tail = &present_id, tail = &present_id.pNext;   // (one of each struct in the chain)
        *tail = &present_wait, tail = &present_wait.pNext;
    }
    antilag_device_features(tail);   // (AMD Anti-Lag 2's, when its extension is there)
    vkGetPhysicalDeviceFeatures2(dev.physical, &f);
    f13.shaderZeroInitializeWorkgroupMemory = VK_FALSE;
    f13.robustImageAccess = VK_FALSE;
    if (module_id && module_idf.shaderModuleIdentifier) module_ids_on();
    descriptor_buffer.descriptorBufferCaptureReplay = VK_FALSE;
    dev.view_2d_of_3d = dev.view_2d_of_3d && v2d3d.sampler2DViewOf3D;
    dev.memory_priority = dev.memory_priority && mem_priority.memoryPriority;
#ifdef VK_KHR_pipeline_executable_properties
    dev.pipe_exec_props = dev.pipe_exec_props && pipe_exec.pipelineExecutableInfo;
    pipe_exec.pipelineExecutableInfo = dev.pipe_exec_props ? VK_TRUE : VK_FALSE;
    // (the feature on for either switch; pipe_exec_props stays RX_VK_IR3_STATS's own: every pipeline captured, no caches)
    dev.ir3_disasm = dev.pipe_exec_props && want_ir3_disasm;
    dev.pipe_exec_props = dev.pipe_exec_props && want_pipe_exec_props;
    if (want_pipe_exec_props)
        logf("vk: RX_VK_IR3_STATS=1: VK_KHR_pipeline_executable_properties %s",
             dev.pipe_exec_props ? "active" : "unavailable on device");
    if (want_ir3_disasm)
        logf("vk: RX_VK_IR3_DISASM: VK_KHR_pipeline_executable_properties %s",
             dev.ir3_disasm ? "active (perf/ir3/<key>.txt)" : "unavailable on device");
#else
    (void)want_pipe_exec_props, (void)want_ir3_disasm;
#endif
    const bool vrs_feat_ok = want_vrs_ext && vrs_feat.pipelineFragmentShadingRate;
    vrs_feat.pipelineFragmentShadingRate = vrs_feat_ok ? VK_TRUE : VK_FALSE;
    vrs_feat.primitiveFragmentShadingRate = VK_FALSE;
    vrs_feat.attachmentFragmentShadingRate = VK_FALSE;
    // (VK_KHR_maintenance5 needs dynamic rendering; kept only where A1B5G5R5, NVN's RGB5A1 bit for bit, is sampled and
    // rendered to: vk_formats.cpp. Else RGB5A1 stays A1R5G5B5 with the view's R/B swap, vk_texture.cpp)
    // (nor where custom border colors are made without a format, below: a sampler with one must not sample an A1B5G5R5
    // view, VUID-VkSamplerCustomBorderColorCreateInfoEXT-format-04015)
    const bool no_formatless_border = env_on("RX_VK_NO_FORMATLESS_BORDER");
    if (no_formatless_border && border.customBorderColorWithoutFormat) {
        border.customBorderColorWithoutFormat = VK_FALSE;
        logf("vk: RX_VK_NO_FORMATLESS_BORDER=1 -> customBorderColorWithoutFormat disabled at VkDevice create");
    }
    const bool formatless_borders = dev.custom_border_color && border.customBorderColors &&
                                    border.customBorderColorWithoutFormat;
    dev.maintenance5 = dev.maintenance5 && m5.maintenance5 && f13.dynamicRendering && !formatless_borders;
    if (dev.maintenance5) {
        VkFormatProperties fp{};
        vkGetPhysicalDeviceFormatProperties(dev.physical, VK_FORMAT_A1B5G5R5_UNORM_PACK16_KHR, &fp);
        const VkFormatFeatureFlags need = VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT | VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT;
        if ((fp.optimalTilingFeatures & need) != need) dev.maintenance5 = false;
    }
    m5.maintenance5 = dev.maintenance5;
    dev.unused_attachments = want_unused_att && unused_att.dynamicRenderingUnusedAttachments && f13.dynamicRendering;
    unused_att.dynamicRenderingUnusedAttachments = dev.unused_attachments ? VK_TRUE : VK_FALSE;
    if (dev.unused_attachments) logf("vk: VK_EXT_dynamic_rendering_unused_attachments active");
    dev.workgroup_explicit_layout = wg_explicit && wg_layout.workgroupMemoryExplicitLayout;
    dev.workgroup_8bit = dev.workgroup_explicit_layout && wg_layout.workgroupMemoryExplicitLayout8BitAccess;
    dev.workgroup_16bit = dev.workgroup_explicit_layout && wg_layout.workgroupMemoryExplicitLayout16BitAccess;
#ifdef VK_KHR_shader_subgroup_uniform_control_flow
    dev.subgroup_uniform_control_flow = sg_uniform_cf_ext && sg_ucf.shaderSubgroupUniformControlFlow;
    sg_ucf.shaderSubgroupUniformControlFlow = dev.subgroup_uniform_control_flow ? VK_TRUE : VK_FALSE;
#else
    (void)sg_uniform_cf_ext;
    dev.subgroup_uniform_control_flow = false;
#endif
    coop.cooperativeMatrixRobustBufferAccess = VK_FALSE;
#ifdef VK_VALVE_shader_mixed_float_dot_product
    {   // (only the f16 one into f32 on: the one the Dot2 form emits)
        dev.mixed_dot_f16 = dev.mixed_dot_f16 && mixed_dot.shaderMixedFloatDotProductFloat16AccFloat32;
        mixed_dot.shaderMixedFloatDotProductFloat16AccFloat32 = dev.mixed_dot_f16 ? VK_TRUE : VK_FALSE;
        mixed_dot.shaderMixedFloatDotProductFloat16AccFloat16 = VK_FALSE;
        mixed_dot.shaderMixedFloatDotProductBFloat16Acc = VK_FALSE;
        mixed_dot.shaderMixedFloatDotProductFloat8AccFloat32 = VK_FALSE;
    }
#endif
    dev.coop_matrix = dev.coop_matrix && coop.cooperativeMatrix &&
                      f12.vulkanMemoryModel && f12.vulkanMemoryModelDeviceScope;
    {   // (only the float add on buffers on: the one the translator emits)
        dev.float_atomic_add = atomic_float && afloat.shaderBufferFloat32AtomicAdd;
        void* const next = afloat.pNext;
        afloat = VkPhysicalDeviceShaderAtomicFloatFeaturesEXT{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_ATOMIC_FLOAT_FEATURES_EXT};
        afloat.pNext = next;
        afloat.shaderBufferFloat32AtomicAdd = dev.float_atomic_add ? VK_TRUE : VK_FALSE;
        const char* const how = dev.float_atomic_add ? "native (VK_EXT_shader_atomic_float)"
                                : !fadd_wanted       ? "compare-exchange loop"
                                : atomic_float       ? "compare-exchange loop (no shaderBufferFloat32AtomicAdd)"
                                                     : "compare-exchange loop (no VK_EXT_shader_atomic_float)";
        if (fadd_env) logf("vk: float atomic add on storage buffers: %s, native_float_add %s", how, fadd_env[0] == '1' ? "On" : "Off");
        else logf("vk: float atomic add on storage buffers: %s, %s", how,
                  !fadd_wanted ? "by default only with NVIDIA's driver, Intel's Windows driver on Meteor Lake, Arrow Lake, Panther Lake, Lunar Lake and Battlemage, "
                                 "and AMD's Windows driver on Radeon 860M/840M (RX_VK_NATIVE_FADD=1: native where the GPU has it)"
                  : fadd_driver.driverID == VK_DRIVER_ID_NVIDIA_PROPRIETARY ? "NVIDIA's driver"
                  : fadd_driver.driverID == VK_DRIVER_ID_AMD_PROPRIETARY    ? "AMD's Windows driver, Radeon 860M/840M (0x1114) from 0x8001a0"
                                                                            : "Intel's Windows driver, Meteor Lake, Arrow Lake, Panther Lake, Lunar Lake or Battlemage");
    }
    // (bounds-checked buffer access: an out-of-range access dropped instead of faulting the device. On by default: the GPU
    // culling pass 53caac5f can fault the device while a save loads, and the scene's lighting reads garbage for single frames
    // (black flashes); with it, neither, at the same GPU time.
    // The Robust buffers row chooses, as the run started (0 Auto: on, on every vendor; 1 Off; 2 On;
    // LONGSHOT_SET=system/developer:robust_buffers=<value> for a run). Off is null descriptors only: some NVIDIA cards run
    // slower with it on)
    static const bool robust = settings_start().robust_buffers != 1;   // (Auto and On: on)
    const bool robust_hw = robust && robust2.robustBufferAccess2 && f.features.robustBufferAccess;
#ifdef __ANDROID__
    const bool use_pipe_robust = robust_hw && dev.pipeline_robustness && pipe_robust.pipelineRobustness &&
                                 fadd_driver.driverID == VK_DRIVER_ID_MESA_TURNIP && !env_on("RX_VK_NO_PIPE_ROBUST");
#else
    const bool use_pipe_robust = false;
#endif
    dev.pipeline_robustness = use_pipe_robust;
    const bool robust_ok = robust_hw && !use_pipe_robust;
    robust2.robustBufferAccess2 = robust_ok ? VK_TRUE : VK_FALSE;
#ifdef __ANDROID__
    {
        const char* ri2 = getenv("RX_VK_ROBUST_IMAGE2");
        const bool want_ri2 = !ri2 || atoi(ri2) != 0;
        const bool ri2_ok = want_ri2 && robust2.robustImageAccess2;
        robust2.robustImageAccess2 = ri2_ok ? VK_TRUE : VK_FALSE;
        dev.robust_image_access2 = ri2_ok;
        if (ri2_ok) logf("vk: robustImageAccess2 enabled (hardware OOB texelFetch bounds -> software fetch_bounds off)");
    }
    if (use_pipe_robust)
        logf("vk: VK_EXT_pipeline_robustness active (UBO/vertex unchecked, SSBO/texelBuf/image scoped per pipeline)");
#else
    robust2.robustImageAccess2 = VK_FALSE;
#endif
    dev.null_descriptor = dev.null_descriptor && robust2.nullDescriptor;
    pv.transformFeedbackPreservesProvokingVertex = VK_FALSE;
    dev.provoking_vertex = dev.provoking_vertex && pv.provokingVertexLast;
    dev.vertex_divisor = dev.vertex_divisor && vdiv.vertexAttributeInstanceRateDivisor;   // (a divisor over 1 needs the feature, not only the extension)
    dev.conditional_rendering = dev.conditional_rendering && cond.conditionalRendering;
    // (claysong) the occlusion queries' real counts (vk_replay.cpp, RX_VK_OCC_QUERIES): a sample count, not only "any", and
    // their reset from the CPU once read (both on when the device has them: the queried chain is what it is created with)
    dev.occlusion_precise = f.features.occlusionQueryPrecise == VK_TRUE;
    dev.host_query_reset = f12.hostQueryReset == VK_TRUE;
    dev.custom_border_color = dev.custom_border_color && border.customBorderColors && border.customBorderColorWithoutFormat;
    dev.depth_clip_control = dev.depth_clip_control && clip.depthClipControl;
    dev.graphics_pipeline_library = dev.graphics_pipeline_library && gpl.graphicsPipelineLibrary;
    if (dev.graphics_pipeline_library) {
        VkPhysicalDeviceGraphicsPipelineLibraryPropertiesEXT lp{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_GRAPHICS_PIPELINE_LIBRARY_PROPERTIES_EXT};
        VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
        p2.pNext = &lp;
        vkGetPhysicalDeviceProperties2(dev.physical, &p2);
        dev.graphics_pipeline_library = lp.graphicsPipelineLibraryFastLinking != VK_FALSE;
    }
    const uint32_t eds3_mask = [] {
        const char* e = getenv("RX_VK_EDS3_MASK");
        return e ? (uint32_t)strtoul(e, nullptr, 0) : 0xFu;
    }();
    dev.eds3_polygon = (eds3_mask & 1u) && dev.dynamic_state3 && eds3.extendedDynamicState3PolygonMode;
    dev.eds3_clamp = (eds3_mask & 2u) && dev.dynamic_state3 && eds3.extendedDynamicState3DepthClampEnable;
    dev.eds3_a2c = (eds3_mask & 4u) && dev.dynamic_state3 && eds3.extendedDynamicState3AlphaToCoverageEnable;
    dev.eds3_blend = (eds3_mask & 8u) && dev.dynamic_state3 && eds3.extendedDynamicState3ColorBlendEnable &&
                     eds3.extendedDynamicState3ColorBlendEquation && eds3.extendedDynamicState3ColorWriteMask;
    dev.vk12 = f12;
    dev.vk13 = f13;
    dev.shader_draw_parameters = f11.shaderDrawParameters == VK_TRUE;
    {   // (claysong, after TotK Recomp's vk_caps.c) NVN's programs are written for 32 lanes: the translator is told 32, and the lane
        // shuffles of the game's networks and the lane masks of its mesh programs depend on it. NVIDIA's GPUs have no other size; AMD's
        // default to 64 where they like, and the networks' output came out as coloured noise (Claysong issues 10 and 14)
        VkPhysicalDeviceFloatControlsProperties fc{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FLOAT_CONTROLS_PROPERTIES};
        VkPhysicalDeviceDriverProperties drv{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
        drv.pNext = &fc;
        VkPhysicalDeviceSubgroupSizeControlProperties sc{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES};
        sc.pNext = &drv;
        VkPhysicalDeviceSubgroupProperties sg{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES};
        sg.pNext = &sc;
        VkPhysicalDeviceMeshShaderPropertiesEXT mesh_props{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MESH_SHADER_PROPERTIES_EXT};
        VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
        p2.pNext = &sg;
        if (dev.mesh_shader) fc.pNext = &mesh_props;   // (with the extension on only)
        vkGetPhysicalDeviceProperties2(dev.physical, &p2);
        if (dev.mesh_shader) dev.max_mesh_groups = std::min(mesh_props.maxMeshWorkGroupCount[0], mesh_props.maxMeshWorkGroupTotalCount);
        const bool pin = f13.subgroupSizeControl && sc.minSubgroupSize <= 32 && sc.maxSubgroupSize >= 32 && !env_on("RX_VK_NO_SUBGROUP_PIN");
        dev.sg32_stages = pin ? sc.requiredSubgroupSizeStages : 0;
        dev.sg64_compute = f13.subgroupSizeControl && sc.minSubgroupSize <= 64 && sc.maxSubgroupSize >= 64 &&
                           (sc.requiredSubgroupSizeStages & VK_SHADER_STAGE_COMPUTE_BIT) != 0 && !env_on("RX_VK_NO_SUBGROUP_PIN");
        dev.max_workgroup_subgroups = sc.maxComputeWorkgroupSubgroups;
        dev.subgroup_size = sg.subgroupSize;
        dev.subgroup_min = sc.minSubgroupSize;
        dev.subgroup_stages = sg.supportedStages;
        dev.subgroup_ops = sg.supportedOperations;
        fc.pNext = nullptr;
        dev.float_controls = fc;
        dev.subgroup_max = sc.maxSubgroupSize > sg.subgroupSize ? sc.maxSubgroupSize : sg.subgroupSize;
        dev.driver_id = drv.driverID;
        // (RADV on GCN 1-4, GFX6-8: no 16-bit shader inputs and outputs there, which RADV has from GFX9 (packed 16-bit math) on.
        // Its compiler cannot build the biggest mesh fallback programs: fallback_size_policy.h)
        dev.radv_gcn = drv.driverID == VK_DRIVER_ID_MESA_RADV && !f11.storageInputOutput16;
        logf("vk: subgroups: default %u lanes, %u-%u, pinned to 32 on stages %#x; RADV on GCN 1-4: %s", sg.subgroupSize, sc.minSubgroupSize,
             sc.maxSubgroupSize, (unsigned)dev.sg32_stages, dev.radv_gcn ? "yes" : "no");
        logf("vk: shader caps: subgroup stages %#x; denorm independence %d, fp32 denorm preserve %u flush %u, signed zero fp16 %u fp32 %u; "
             "int64 buffer atomics %u", (unsigned)sg.supportedStages, (int)fc.denormBehaviorIndependence, fc.shaderDenormPreserveFloat32,
             fc.shaderDenormFlushToZeroFloat32, fc.shaderSignedZeroInfNanPreserveFloat16, fc.shaderSignedZeroInfNanPreserveFloat32,
             dev.vk12.shaderBufferInt64Atomics);
        if (drv.driverID == VK_DRIVER_ID_INTEL_OPEN_SOURCE_MESA && getenv("shader_spilling_rate"))
            logf("vk: Mesa's Intel compiler spills at rate %s (driconf shader_spilling_rate: 2 unless set)", getenv("shader_spilling_rate"));
#ifdef __ANDROID__
        if (drv.driverID == VK_DRIVER_ID_MESA_TURNIP) {
            const char* icache = getenv("tu_independent_icache_miss");
            const char* fborder = getenv("tu_enable_fast_border_color_for_undefined_formats");
            const char* oob_ubo = getenv("tu_allow_oob_indirect_ubo_loads");
            const char* cons_lrz = getenv("disable_conservative_lrz");
            const char* fd_feat = getenv("FD_DEV_FEATURES");
            logf("vk: Turnip driconf: icache_miss=%s fast_border=%s oob_ubo=%s disable_cons_lrz=%s fd_features=%s",
                 icache ? icache : "default", fborder ? fborder : "default", oob_ubo ? oob_ubo : "default",
                 cons_lrz ? cons_lrz : "default", fd_feat ? fd_feat : "default");
        }
#endif
    }
    if (!f13.dynamicRendering || !f13.synchronization2 || !f12.timelineSemaphore) {
        logf("vk: the GPU lacks dynamic rendering, synchronization2 or timeline semaphores");
        return false;
    }
    mesh.multiviewMeshShader = mesh.primitiveFragmentShadingRateMeshShader = VK_FALSE;   // (not used)
    dev.mesh_shader = dev.mesh_shader && mesh.meshShader && mesh.taskShader;
    // (task and mesh shader counts in pipeline statistics, a feature of their own: RADV has it off on RDNA2, and a query
    // pool made with those counts all the same can hang the GPU)
    dev.mesh_queries = dev.mesh_shader && mesh.meshShaderQueries;
    // (claysong) RDNA1 and older GPUs: no mesh shaders, but task and mesh programs run as compute shaders
    // that write their vertices to buffers, drawn through an ordinary graphics pipeline. It needs buffer device addresses.
    dev.mesh_fallback = !dev.mesh_shader && f12.bufferDeviceAddress && !env_on("RX_VK_NO_MESH_FALLBACK");
    if (dev.mesh_fallback)
        logf("vk: mesh shaders %s: task and mesh programs run as compute shaders (issue 640 fallback)",
             dev.mesh_capable ? "offered by the driver but not used" : "not offered by the driver");
    bool task_mesh_fallback = false;
#ifdef _WIN32
    // AMD's Windows driver can time out on Navi 21 to 23 on task + mesh draws and on mesh-only draws: mesh_mode.h
    task_mesh_fallback = mesh_rule::task_mesh_fallback_default(dev.props.vendorID, dev.props.deviceID);
#endif
    const bool rdna2_windows = task_mesh_fallback;
    if (mesh_mode == 1) task_mesh_fallback = false;   // (Native: the card's own mesh shaders for every draw)
    // (the task_mesh_fallback setting, RX_VK_TASK_MESH_FALLBACK: Off or On over the rule; Auto, the rule)
    if (const int32_t v = settings_start().task_mesh_fallback; v == 1 || v == 2) task_mesh_fallback = v == 2;
    dev.task_mesh_fallback = task_mesh_fallback && dev.mesh_shader && f12.bufferDeviceAddress && !env_on("RX_VK_NO_MESH_FALLBACK");
    dev.mesh_only_fallback = dev.task_mesh_fallback && rdna2_windows;
    if (dev.task_mesh_fallback)
        logf("vk: %s programs use the compute fallback (RX_VK_TASK_MESH_FALLBACK=0: native)",
             dev.mesh_only_fallback ? "mesh-only and task + mesh" : "task + mesh");
    logf("vk: mesh shaders: %s, from %s: %s", mesh_mode == 2 ? "Compute" : mesh_mode == 1 ? "Native" : "Automatic",
         mesh_choice.why, dev.mesh_shader ? (dev.mesh_only_fallback ? "mesh-only and task + mesh draws on the compute path"
                            : dev.task_mesh_fallback ? "native, task + mesh draws on the compute path" : "native")
                         : dev.mesh_fallback ? (radv_compute ? "the compute path (RADV's own can hang the GPU, issue 2245)"
                                                            : "the compute path")
                                             : "none");
    mesh_note = mesh_rule::device_note(dev.mesh_capable, dev.mesh_shader, mesh_mode, radv_compute);
    if (robust) logf("vk: robust buffer access %s", robust_ok ? "on" : "not supported");
    f.features.robustBufferAccess = robust_ok ? VK_TRUE : VK_FALSE;   // (off by default: the game's accesses stay in their buffers)
    dev.features = f.features;
    const bool queue_sparse = (families[dev.queue_family].queueFlags & VK_QUEUE_SPARSE_BINDING_BIT) != 0;
    dev.sparse_images = queue_sparse && f.features.sparseBinding &&
                        f.features.sparseResidencyImage2D && !(getenv("RX_VK_SPARSE") && !atoi(getenv("RX_VK_SPARSE")));
    dev.sparse_binding = queue_sparse && f.features.sparseBinding;
    dev.sparse_residency_buffer = dev.sparse_binding && f.features.sparseResidencyBuffer;
    dev.sparse_residency_aliased = dev.sparse_binding && f.features.sparseResidencyAliased;
    dev.sparse_residency_non_resident_strict = dev.props.sparseProperties.residencyNonResidentStrict != VK_FALSE;
    dev.max_push_constants = dev.props.limits.maxPushConstantsSize;
    dev.sparse_buffers = dev.sparse_binding;
    {   // (claysong) what this PC is, learnt once, and the defaults it gets by it: device_policy.h. Most sites still ask the
        // device their own way and decide for themselves; the log's "vk: policy:" lines show what the rules give this PC
        dev.driver = fadd_driver;   // (asked above; kept, as the facts point at its driverInfo)
        dev.driver.pNext = nullptr;
        DeviceFacts& pf = dev.facts;
        pf.vendor_id = dev.props.vendorID, pf.device_id = dev.props.deviceID, pf.driver_version = dev.props.driverVersion;
        pf.driver_id = dev.driver.driverID;
        pf.device_type = dev.props.deviceType;
        pf.driver_info = dev.driver.driverInfo;
        pf.device_name = dev.props.deviceName;
        const char* const deck = getenv("SteamDeck");
        pf.steam_deck_env = deck && atoi(deck) == 1;
        pf.vram_heap = device_vram_bytes();
        uint32_t vram_heap_index = UINT32_MAX;
        for (uint32_t h = 0; h < dev.memory.memoryHeapCount; h++)
            if ((dev.memory.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) &&
                (vram_heap_index == UINT32_MAX || dev.memory.memoryHeaps[h].size > dev.memory.memoryHeaps[vram_heap_index].size))
                vram_heap_index = h;
        for (uint32_t t = 0; t < dev.memory.memoryTypeCount; t++) {
            const VkMemoryPropertyFlags both = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT;
            if (dev.memory.memoryTypes[t].heapIndex == vram_heap_index && (dev.memory.memoryTypes[t].propertyFlags & both) == both)
                pf.rebar = dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;
        }
        {   // (the allowance as vram_usage will answer once VMA is there: the driver's budgets, or VMA's 80% of each heap)
            VkPhysicalDeviceMemoryBudgetPropertiesEXT budget{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT};
            VkPhysicalDeviceMemoryProperties2 m2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2};
            m2.pNext = &budget;
            const auto ask = !dev.memory_budget ? nullptr
                             : (PFN_vkGetPhysicalDeviceMemoryProperties2)instance_proc()(dev.instance, "vkGetPhysicalDeviceMemoryProperties2");
            if (ask) ask(dev.physical, &m2);
            uint64_t allowed = 0;
            for (uint32_t h = 0; h < dev.memory.memoryHeapCount; h++)
                if (dev.memory.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT)
                    allowed += ask ? std::min<uint64_t>(budget.heapBudget[h], test_vram_bytes(dev.memory.memoryHeaps[h].size))
                                   : test_vram_bytes(dev.memory.memoryHeaps[h].size) * 8 / 10;   // (RX_VK_TEST_VRAM_MB bounds it too)
            // (RX_VK_TEST_ALLOWED_MB, as vram_usage has it)
            const uint64_t test_allowed = getenv("RX_VK_TEST_ALLOWED_MB") ? (uint64_t)atoi(getenv("RX_VK_TEST_ALLOWED_MB")) << 20 : 0;
            pf.allowed_at_start = test_allowed && allowed > test_allowed ? test_allowed : allowed;
        }
#ifdef _WIN32
        pf.windows = true;
        MEMORYSTATUSEX ram{};
        ram.dwLength = sizeof ram;
        if (GlobalMemoryStatusEx(&ram)) pf.ram = ram.ullTotalPhys;
#else
        const long pages = sysconf(_SC_PHYS_PAGES), page = sysconf(_SC_PAGE_SIZE);
        if (pages > 0 && page > 0) pf.ram = (uint64_t)pages * (uint64_t)page;
#endif
        pf.cpus_all = std::thread::hardware_concurrency();
        pf.cpus_usable = usable_cpus();
        pf.cores_usable = usable_cores();   // (claysong: Threaded rendering's Auto counts by it)
        pf.mesh_shader = dev.mesh_capable;
        pf.mesh_queries = dev.mesh_queries;
        pf.buffer_device_address = f12.bufferDeviceAddress;
        if (has_extension(exts, VK_EXT_SHADER_ATOMIC_FLOAT_EXTENSION_NAME)) {   // (the card's, whether this run asks for it or not)
            VkPhysicalDeviceShaderAtomicFloatFeaturesEXT af{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_ATOMIC_FLOAT_FEATURES_EXT};
            VkPhysicalDeviceFeatures2 card{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &af};
            vkGetPhysicalDeviceFeatures2(dev.physical, &card);
            pf.float32_atomic_add = af.shaderBufferFloat32AtomicAdd;
        }
        pf.coop_matrix_ext = has_extension(exts, VK_KHR_COOPERATIVE_MATRIX_EXTENSION_NAME);
        pf.nv_checkpoints_ext = has_extension(exts, VK_NV_DEVICE_DIAGNOSTIC_CHECKPOINTS_EXTENSION_NAME);
        pf.storage_io16 = f11.storageInputOutput16;
        pf.storage_buffer_array_dynamic_indexing = f.features.shaderStorageBufferArrayDynamicIndexing;
        pf.robust_image_access = f13.robustImageAccess;
        pf.subgroup_size = dev.subgroup_size, pf.subgroup_max = dev.subgroup_max;
        pf.sg32_stages = dev.sg32_stages;
        // (frame generation as the run starts: the menu's row, loaded by pick_device's menu_init with RX_VK_FRAMEGEN_MULT
        // over it; RX_VK_FRAMEGEN=0 keeps it off for the run, and so does a run with no window, HOS_HEADLESS as the host
        // reads it: vk_framegen.cpp framegen_on, never offscreen)
        pf.framegen = policy_rule::framegen_at_start(opts.framegen, getenv("RX_VK_FRAMEGEN"), env_on("HOS_HEADLESS"));
        // (the Debug tab's Game queue priority as the run started, RX_VK_QUEUE_PRIORITY over it: Low asks low for the
        // replay's queue where device_policy.h's rules let it, Off, the default, nothing)
        pf.game_queue_low = settings_start().game_queue_priority != 0;
        dev.policy = device_policy(pf);
        // (and the system/developer mod's hidden settings over them, as the run started, then the three switches still
        // over them, each read once by one rule: device_policy_settings, device_policy_env)
        device_policy_settings(dev.policy, pf, settings_start());
        device_policy_env(dev.policy, pf, [](const char* name) -> const char* { return getenv(name); });
        // (alpha-to-coverage in the pipeline, not dynamic state: AMD's Windows driver on GCN applies it when the state says off)
        if (dev.policy.a2c_in_pipeline) dev.eds3_a2c = false;
        native_zstd_default.store(dev.policy.native_zstd_keep_core ? 2 : 1, std::memory_order_release);
        logf("vk: vendor fixes for %s (%s): out-of-bounds texel fetches 0 %d, NaN tests by bits %d, gather offset %d",
             dev.driver.driverName, dev.driver.driverInfo, (int)dev.policy.fetch_bounds, (int)dev.policy.nan_bits,
             (int)dev.policy.gather_offset);
    }
    // (claysong) The queues' global priority (VK_KHR_global_priority, else VK_EXT_global_priority): the replay's queue's is
    // the device policy's (device_policy.h replay_queue_priority: none by default; with the Debug tab's Game queue priority
    // row at Low, low with NVIDIA's driver on Windows and a fixed frame generation multiplier at the start; its switch over
    // it), the presents' own queue's (RX_VK_PRESENT_QUEUE=1)
    // RX_VK_PRESENT_QUEUE_PRIORITY's, for a diagnosis: low, medium, high or realtime, unset none. A level the queue's family
    // does not list is not asked (device_policy.h's queue_priority_listed, tests/test_queue_priority.py), and a device not
    // made with them is made again without them (said refused only for the spec's refusals, its queue_priority_refused); the
    // log says what was asked and what the device was made with, and the policy's level is 0 where none was (the policy's
    // log block, after the device, shows the level the replay's queue has).
    // The device keeps the level it is made with. Where the row's level follows frame generation (the row at Low, NVIDIA's
    // driver on Windows, its switch unset, RX_VK_FRAMEGEN not 0, a window: device_policy.h replay_priority_follows_framegen;
    // never with the row at Off), the level frame generation would have is looked for even with it off or at Auto at the
    // start, unasked; where the family lists it, turning frame generation on or off in the menu then asks for a restart
    // (menu_row_takes_restart, once the device is made). What is asked and what takes a restart are device_policy.h's
    // queue_priority_look, _chained and _restart. The presents' own queue's family is a compute family without graphics
    // (above), so never the replay's: each queue's level is its own create info's
    VkDeviceQueueGlobalPriorityCreateInfoKHR queue_priority[2] = {{VK_STRUCTURE_TYPE_DEVICE_QUEUE_GLOBAL_PRIORITY_CREATE_INFO_KHR},
                                                                  {VK_STRUCTURE_TYPE_DEVICE_QUEUE_GLOBAL_PRIORITY_CREATE_INFO_KHR}};
    const char* priority_ext = nullptr;   // (set when a priority is chained: the extension added to `want`)
    bool fg_restart = false;              // (the replay's queue's level follows frame generation, and the family lists it)
    {
        const DeviceFacts& pf = dev.facts;
        const uint32_t fg_level = policy_rule::replay_queue_priority(pf.game_queue_low, pf.windows, pf.driver_id, 2);
        const bool follows_fg = policy_rule::replay_priority_follows_framegen(
            pf.game_queue_low, pf.windows, pf.driver_id, dev.policy.set(Sw::replay_queue_priority), getenv("RX_VK_FRAMEGEN"),
            env_on("HOS_HEADLESS"));
        // (the row at Low asking nothing of the replay's queue: why, once; the row at Off says nothing, as on main)
        if (const char* why = policy_rule::game_queue_low_unused(pf.game_queue_low, pf.windows, pf.driver_id,
                                                                 dev.policy.set(Sw::replay_queue_priority),
                                                                 getenv("RX_VK_FRAMEGEN"), env_on("HOS_HEADLESS")))
            logf("vk: the Game queue priority row is at Low, but %s", why);
        const char* const whose[2] = {"the replay's queue", "the presents' own queue"};
        const char* const by[2] = {dev.policy.set(Sw::replay_queue_priority) ? "its switch"
                                   : follows_fg ? "the Game queue priority row at Low with frame generation at 2x or more"
                                                : "the Game queue priority row",
                                   "RX_VK_PRESENT_QUEUE_PRIORITY"};
        const uint32_t family_of[2] = {dev.queue_family, compute_family};
        uint32_t asked[2] = {dev.policy.replay_queue_priority, 0};
        if (const char* e = getenv("RX_VK_PRESENT_QUEUE_PRIORITY"); e && *e && !policy_rule::parse_queue_priority(e, asked[1]))
            logf("vk: RX_VK_PRESENT_QUEUE_PRIORITY=%s: not low, medium, high, realtime or off; no priority asked for the presents' "
                 "own queue", e);
        const char* const ext = has_extension(exts, VK_KHR_GLOBAL_PRIORITY_EXTENSION_NAME)   ? VK_KHR_GLOBAL_PRIORITY_EXTENSION_NAME
                                : has_extension(exts, VK_EXT_GLOBAL_PRIORITY_EXTENSION_NAME) ? VK_EXT_GLOBAL_PRIORITY_EXTENSION_NAME
                                                                                             : nullptr;
        const bool can_list = has_extension(exts, VK_KHR_GLOBAL_PRIORITY_EXTENSION_NAME) ||
                              has_extension(exts, VK_EXT_GLOBAL_PRIORITY_QUERY_EXTENSION_NAME);
        for (int k = 0; k < 2; k++) {
            const bool follows = k == 0 && follows_fg;   // (the replay's queue's level follows frame generation)
            const policy_rule::QueuePriorityLook look = policy_rule::queue_priority_look(asked[k], follows, fg_level);
            const uint32_t level = look.level;
            if (!level) continue;
            const char* const name = policy_rule::queue_priority_name(level);
            if (family_of[k] == UINT32_MAX) {
                logf("vk: global priority %s for %s (by %s): the presents have no queue of their own (RX_VK_PRESENT_QUEUE); not "
                     "asked", name, whose[k], by[k]);
                continue;
            }
            if (!ext) {
                logf("vk: global priority %s for %s (by %s): the driver has no VK_KHR_global_priority nor "
                     "VK_EXT_global_priority; not asked", name, whose[k], by[k]);
                continue;
            }
            std::string listed;   // (the family's levels, where its list is read)
            std::vector<VkQueueFamilyGlobalPriorityPropertiesKHR> gp;   // (the families' lists, where the driver gives them)
            if (can_list) {
                auto props2 = (PFN_vkGetPhysicalDeviceQueueFamilyProperties2)instance_proc()(dev.instance,
                                                                                            "vkGetPhysicalDeviceQueueFamilyProperties2");
                uint32_t count = 0;
                if (props2) props2(dev.physical, &count, nullptr);
                if (props2 && family_of[k] < count) {
                    gp.assign(count, {VK_STRUCTURE_TYPE_QUEUE_FAMILY_GLOBAL_PRIORITY_PROPERTIES_KHR});
                    std::vector<VkQueueFamilyProperties2> fp(count, {VK_STRUCTURE_TYPE_QUEUE_FAMILY_PROPERTIES_2});
                    for (uint32_t i = 0; i < count; i++) fp[i].pNext = &gp[i];
                    props2(dev.physical, &count, fp.data());
                    const VkQueueFamilyGlobalPriorityPropertiesKHR& g = gp[family_of[k]];
                    for (uint32_t i = 0; i < g.priorityCount && i < VK_MAX_GLOBAL_PRIORITY_SIZE_KHR; i++) {
                        listed += (listed.empty() ? "" : "/");
                        listed += policy_rule::queue_priority_name((uint32_t)g.priorities[i]);
                    }
                    if (listed.empty()) listed = "none";
                }
            }
            // (the family's gate, device_policy.h's; no list read: the level asked unlisted, the device made again without it
            // if refused)
            const VkQueueFamilyGlobalPriorityPropertiesKHR* const g = gp.empty() ? nullptr : &gp[family_of[k]];
            const bool in_list = policy_rule::queue_priority_listed(level, g ? g->priorities : nullptr, g ? g->priorityCount : 0);
            const bool restart = policy_rule::queue_priority_restart(look, follows, in_list);
            const bool chained = policy_rule::queue_priority_chained(look, in_list);
            const char* const said_restart = restart ? "; turning frame generation on or off in the menu takes a restart" : "";
            if (g)
                logf("vk: global priority %s for %s (family %u, by %s): the family lists %s%s%s", name, whose[k], family_of[k],
                     by[k], listed.c_str(),
                     !in_list       ? "; not asked"
                     : look.unasked ? "; not asked: frame generation is not at a fixed multiplier (2x or more) at the start"
                                    : "",
                     said_restart);
            else   // (the driver gives no list, or one it says it gives could not be read: no call, or not that family)
                logf("vk: global priority %s for %s (family %u, by %s): %s; %s%s", name, whose[k], family_of[k], by[k],
                     can_list ? "no list of the family's levels could be read"
                              : "the driver gives no list of the family's levels (no VK_KHR_global_priority nor "
                                "VK_EXT_global_priority_query)",
                     look.unasked ? "unlisted, not asked: frame generation is not at a fixed multiplier (2x or more) at the start"
                                  : "asked unlisted",
                     said_restart);
            if (restart) fg_restart = true;
            if (!chained) continue;
            for (auto& x : qs)
                if (x.queueFamilyIndex == family_of[k]) {
                    queue_priority[k].globalPriority = (VkQueueGlobalPriorityKHR)level;
                    x.pNext = &queue_priority[k];
                    priority_ext = ext;
                }
        }
        if (priority_ext && std::find_if(want.begin(), want.end(), [&](const char* w) { return !strcmp(w, priority_ext); }) == want.end())
            want.push_back(priority_ext);
        if (!queue_priority[0].globalPriority) dev.policy.replay_queue_priority = 0;   // (none asked: the driver's own)
    }
    // (claysong) Intel XeSS's features (vk_xess.cpp), last, into the chain as it will be made: the library sets what it needs in
    // the renderer's structures and adds what it lacks (VK_EXT_mutable_descriptor_type's); nothing without its library, and a
    // refusal leaves the chain as it was and XeSS out for the run
    void* chain = &f;
    xess_device_features(&chain, tail);
    VkDeviceCreateInfo ci{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    ci.pNext = chain;
    ci.queueCreateInfoCount = (uint32_t)qs.size();
    ci.pQueueCreateInfos = qs.data();
    ci.enabledExtensionCount = (uint32_t)want.size();
    ci.ppEnabledExtensionNames = want.data();
    VkResult made = vkCreateDevice(dev.physical, &ci, nullptr, &dev.device);
    if (priority_ext) {   // (the queues' global priority, asked above)
        if (made == VK_SUCCESS) {
            const std::string presents = compute_family == UINT32_MAX
                                             ? std::string("the presents on the replay's queue (none of their own)")
                                             : std::string("the presents' own ") +
                                                   policy_rule::queue_priority_name((uint32_t)queue_priority[1].globalPriority);
            logf("vk: the device was made with the queues' global priority asked (%s; the replay's %s, %s)", priority_ext,
                 policy_rule::queue_priority_name((uint32_t)queue_priority[0].globalPriority), presents.c_str());
        } else {
            if (policy_rule::queue_priority_refused(made))   // (the spec's: no privilege, or no resources, for the level)
                logf("vk: vkCreateDevice refused the queues' global priority (VkResult %d): made again without it", (int)made);
            else
                logf("vk: vkCreateDevice failed (VkResult %d) with the global priority asked: made again without it, the cause "
                     "may be another", (int)made);
            for (auto& x : qs) x.pNext = nullptr;
            want.erase(std::remove_if(want.begin(), want.end(), [&](const char* w) { return !strcmp(w, priority_ext); }), want.end());
            ci.enabledExtensionCount = (uint32_t)want.size();
            ci.ppEnabledExtensionNames = want.data();
            dev.policy.replay_queue_priority = 0;   // (made without it: the driver's own)
            fg_restart = false;                     // (nor would a restart have it)
            made = vkCreateDevice(dev.physical, &ci, nullptr, &dev.device);
        }
    }
    if (made != VK_SUCCESS) {
        logf("vk: vkCreateDevice failed");
        return false;
    }
    // (claysong) Frame generation's row asks for a restart where the replay's queue's level follows it (above): the device
    // keeps the level it was made with, and frame generation keeps the kind it started with until then (framegen_hold).
    // With no room left in the menu for the row, each change runs at once, as without the level
    if (fg_restart && menu_row_takes_restart(&opts.framegen)) framegen_hold();
    else if (fg_restart)
        logf("vk: frame generation's row has no slot left in the menu to take a restart: turning frame generation on or off "
             "applies at once, and the replay's queue keeps the global priority it was made with (%s) until the next start",
             policy_rule::queue_priority_name(dev.policy.replay_queue_priority));


    load_device(dev.device);
    if (want_vrs) {
        if (vrs_feat_ok && vkx::vkCmdSetFragmentShadingRateKHR) {
            dev.vrs_enabled = true;
            dev.vrs_w = want_vrs_w;
            dev.vrs_h = want_vrs_h;
            logf("vk: w111_vrs: enabled mode=%s (%ux%u)", vrs_env, dev.vrs_w, dev.vrs_h);
        } else {
            dev.vrs_enabled = false;
            dev.vrs_w = 1;
            dev.vrs_h = 1;
            logf("vk: w111_vrs: unsupported (mode=%s ext=%d feat=%d fn=%d)", vrs_env,
                 (int)want_vrs_ext, (int)vrs_feat.pipelineFragmentShadingRate,
                 (int)(vkx::vkCmdSetFragmentShadingRateKHR != nullptr));
        }
    }
    // (claysong: when programs are loaded, vk_programs.h. Without mesh shaders, or with the task + mesh draws through the
    // fallback, a start keeps the fallback's programs ready, and loads at create have not been shown to be as good there)
    programs_load_decide(dev.mesh_shader && !dev.mesh_fallback && !dev.task_mesh_fallback);
    vkGetDeviceQueue(dev.device, dev.queue_family, 0, &dev.queue);
    dev.present_queue = VK_NULL_HANDLE;
    dev.present_family = dev.queue_family;
    if (compute_family != UINT32_MAX) vkGetDeviceQueue(dev.device, compute_family, 0, &dev.present_queue), dev.present_family = compute_family;
    else if (use_present_queue2) vkGetDeviceQueue(dev.device, dev.queue_family, 1, &dev.present_queue), dev.present_family = dev.queue_family;
    {
        const VkPhysicalDevicePresentIdFeaturesKHR* pid = reflex_present_id_features();
        dev.present_wait = want_present_wait && (pid ? pid->presentId : present_id.presentId) && present_wait.presentWait;
        logf("vk: the presenter thread waits for its presents to be shown: %s", dev.present_wait ? "yes (VK_KHR_present_wait)" : "no");
    }
    if (dev.buffer_marker) buffer_markers_init();
    coopmat_init();
    reflex_device_created();
    dlssg_device_made();   // (claysong: Streamline's plugins are loaded now: their functions, vk_dlssg.cpp)
    antilag_device_created();
    // (claysong: on the Steam Deck the GPU held at amdgpu's peak power state while the game runs (RX_VK_GPU_CLOCK=0: not), gpu_clock.h;
    // the device's render node from VK_EXT_physical_device_drm, which needs no enabling to be asked)
    gpu_clock_device_created(has_extension(exts, VK_EXT_PHYSICAL_DEVICE_DRM_EXTENSION_NAME));
    if (dev.push_descriptor) {
        VkPhysicalDevicePushDescriptorPropertiesKHR pp{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PUSH_DESCRIPTOR_PROPERTIES_KHR};
        VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
        p2.pNext = &pp;
        vkGetPhysicalDeviceProperties2(dev.physical, &p2);
        dev.max_push_descriptors = pp.maxPushDescriptors;
    }
    if (dev.vertex_divisor) {
        VkPhysicalDeviceVertexAttributeDivisorPropertiesEXT vp{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VERTEX_ATTRIBUTE_DIVISOR_PROPERTIES_EXT};
        VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
        p2.pNext = &vp;
        vkGetPhysicalDeviceProperties2(dev.physical, &p2);
        dev.max_vertex_divisor = vp.maxVertexAttribDivisor;
    }
    return true;
}

void probe_device_props_locked() {
    if (!vkCreateInstance && !vkx::load_global()) return;
    uint32_t version = VK_API_VERSION_1_0;
    if (vkEnumerateInstanceVersion) vkEnumerateInstanceVersion(&version);
    if (version < VK_API_VERSION_1_3) return;

    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.pApplicationName = "mkw-recomp";
    app.apiVersion = VK_API_VERSION_1_3;
    VkInstanceCreateInfo ci{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ci.pApplicationInfo = &app;
    VkInstance tmp_inst = VK_NULL_HANDLE;
    if (vkCreateInstance(&ci, nullptr, &tmp_inst) != VK_SUCCESS || !tmp_inst) return;
    struct InstGuard {
        VkInstance inst;
        ~InstGuard() {
            if (inst && vkDestroyInstance) vkDestroyInstance(inst, nullptr);
        }
    } guard{tmp_inst};
    vkx::load_instance(tmp_inst);

    uint32_t n = 0;
    vkEnumeratePhysicalDevices(tmp_inst, &n, nullptr);
    if (!n) return;
    std::vector<VkPhysicalDevice> all(n);
    vkEnumeratePhysicalDevices(tmp_inst, &n, all.data());

    std::vector<uint32_t> valid_gpus;
    for (uint32_t i = 0; i < n; i++) {
        VkPhysicalDeviceProperties p{};
        vkGetPhysicalDeviceProperties(all[i], &p);
        if (p.apiVersion >= VK_API_VERSION_1_3) valid_gpus.push_back(i);
    }
    int best = -1, best_score = -1;
    uint32_t best_driver = 0;
    int target_raw_idx = -1;
    if (const char* want = getenv("RX_VK_DEVICE")) {
        if (*want) target_raw_idx = atoi(want);
    }
    for (uint32_t i : valid_gpus) {
        VkPhysicalDeviceProperties p{};
        vkGetPhysicalDeviceProperties(all[i], &p);
        if (target_raw_idx >= 0) {
            if ((int)i == target_raw_idx) best = (int)i, best_score = 3;
            continue;
        }
        const int score = p.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ? 2 :
                          p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? 1 : 0;
        if (score > best_score || (score == best_score && p.driverVersion > best_driver))
            best = (int)i, best_score = score, best_driver = p.driverVersion;
    }
    if (best < 0 && target_raw_idx >= 0) {
        for (uint32_t i : valid_gpus) {
            VkPhysicalDeviceProperties p{};
            vkGetPhysicalDeviceProperties(all[i], &p);
            const int score = p.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ? 2 :
                              p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? 1 : 0;
            if (score > best_score || (score == best_score && p.driverVersion > best_driver))
                best = (int)i, best_score = score, best_driver = p.driverVersion;
        }
    }
    if (best < 0) return;

    VkPhysicalDevice phys = all[best];
    vkGetPhysicalDeviceProperties(phys, &dev.props);
    vkGetPhysicalDeviceMemoryProperties(phys, &dev.memory);

    uint32_t ext_n = 0;
    vkEnumerateDeviceExtensionProperties(phys, nullptr, &ext_n, nullptr);
    std::vector<VkExtensionProperties> exts(ext_n);
    if (ext_n) vkEnumerateDeviceExtensionProperties(phys, nullptr, &ext_n, exts.data());

    uint32_t qn = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(phys, &qn, nullptr);
    std::vector<VkQueueFamilyProperties> families(qn);
    if (qn) vkGetPhysicalDeviceQueueFamilyProperties(phys, &qn, families.data());
    uint32_t qfam = UINT32_MAX;
    for (uint32_t i = 0; i < qn && qfam == UINT32_MAX; i++) {
        if ((families[i].queueFlags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) ==
            (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT))
            qfam = i;
    }

    VkPhysicalDeviceFloatControlsProperties fc{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FLOAT_CONTROLS_PROPERTIES};
    VkPhysicalDeviceDriverProperties drv{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    drv.pNext = &fc;
    VkPhysicalDeviceSubgroupSizeControlProperties sc{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES};
    sc.pNext = &drv;
    VkPhysicalDeviceSubgroupProperties sg{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES};
    sg.pNext = &sc;
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    p2.pNext = &sg;
    vkGetPhysicalDeviceProperties2(phys, &p2);

    const bool has_mesh_ext = has_extension(exts, VK_EXT_MESH_SHADER_EXTENSION_NAME);
    const bool has_robust2 = has_extension(exts, VK_EXT_ROBUSTNESS_2_EXTENSION_NAME);
    const bool has_pipe_robust = has_extension(exts, VK_EXT_PIPELINE_ROBUSTNESS_EXTENSION_NAME);
    const bool has_wg_explicit = has_extension(exts, VK_KHR_WORKGROUP_MEMORY_EXPLICIT_LAYOUT_EXTENSION_NAME);
#ifdef VK_KHR_shader_subgroup_uniform_control_flow
    const bool has_sg_ucf = has_extension(exts, VK_KHR_SHADER_SUBGROUP_UNIFORM_CONTROL_FLOW_EXTENSION_NAME);
#else
    const bool has_sg_ucf = has_extension(exts, "VK_KHR_shader_subgroup_uniform_control_flow");
#endif
    const bool has_coop = has_extension(exts, VK_KHR_COOPERATIVE_MATRIX_EXTENSION_NAME);
#ifdef VK_VALVE_shader_mixed_float_dot_product
    const bool has_mixed_dot = software_dot2_extension_wanted(drv.driverID, dev.props) &&
                               has_extension(exts, VK_VALVE_SHADER_MIXED_FLOAT_DOT_PRODUCT_EXTENSION_NAME);
#else
    const bool has_mixed_dot = false;
#endif
    const SettingText fadd_setting = setting_choice(settings_start().native_float_add);
#ifdef _WIN32
    constexpr bool fadd_windows = true;
#else
    constexpr bool fadd_windows = false;
#endif
    const bool fadd_wanted = native_fadd_wanted(fadd_setting.c_str(), drv.driverID, dev.props.deviceID, dev.props.driverVersion, fadd_windows);
    const bool has_atomic_float = has_extension(exts, VK_EXT_SHADER_ATOMIC_FLOAT_EXTENSION_NAME);

    VkPhysicalDeviceVulkan13Features f13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
    VkPhysicalDeviceVulkan12Features f12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
    VkPhysicalDeviceVulkan11Features f11{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES};
    VkPhysicalDeviceFeatures2 f{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
    f.pNext = &f11, f11.pNext = &f12, f12.pNext = &f13;
    void** tail = &f13.pNext;
    VkPhysicalDeviceMeshShaderFeaturesEXT mesh{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MESH_SHADER_FEATURES_EXT};
    if (has_mesh_ext) *tail = &mesh, tail = &mesh.pNext;
    VkPhysicalDeviceRobustness2FeaturesEXT robust2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ROBUSTNESS_2_FEATURES_EXT};
    if (has_robust2) *tail = &robust2, tail = &robust2.pNext;
    VkPhysicalDevicePipelineRobustnessFeaturesEXT pipe_robust{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PIPELINE_ROBUSTNESS_FEATURES_EXT};
    if (has_pipe_robust) *tail = &pipe_robust, tail = &pipe_robust.pNext;
    VkPhysicalDeviceWorkgroupMemoryExplicitLayoutFeaturesKHR wg_layout{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_WORKGROUP_MEMORY_EXPLICIT_LAYOUT_FEATURES_KHR};
    if (has_wg_explicit) *tail = &wg_layout, tail = &wg_layout.pNext;
#ifdef VK_KHR_shader_subgroup_uniform_control_flow
    VkPhysicalDeviceShaderSubgroupUniformControlFlowFeaturesKHR sg_ucf{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_SUBGROUP_UNIFORM_CONTROL_FLOW_FEATURES_KHR};
    if (has_sg_ucf) *tail = &sg_ucf, tail = &sg_ucf.pNext;
#endif
    VkPhysicalDeviceShaderAtomicFloatFeaturesEXT afloat{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_ATOMIC_FLOAT_FEATURES_EXT};
    if (has_atomic_float) *tail = &afloat, tail = &afloat.pNext;
    VkPhysicalDeviceCooperativeMatrixFeaturesKHR coop{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_COOPERATIVE_MATRIX_FEATURES_KHR};
    if (has_coop) *tail = &coop, tail = &coop.pNext;
#ifdef VK_VALVE_shader_mixed_float_dot_product
    VkPhysicalDeviceShaderMixedFloatDotProductFeaturesVALVE mixed_dot{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_MIXED_FLOAT_DOT_PRODUCT_FEATURES_VALVE};
    if (has_mixed_dot) *tail = &mixed_dot, tail = &mixed_dot.pNext;
#endif
    vkGetPhysicalDeviceFeatures2(phys, &f);
    f13.shaderZeroInitializeWorkgroupMemory = VK_FALSE;
    f13.robustImageAccess = VK_FALSE;

    dev.external_memory_host = has_extension(exts, VK_EXT_EXTERNAL_MEMORY_HOST_EXTENSION_NAME);
    dev.external_memory_fd = has_extension(exts, VK_KHR_EXTERNAL_MEMORY_FD_EXTENSION_NAME);
    dev.dma_buf_import = dev.external_memory_fd && has_extension(exts, VK_EXT_EXTERNAL_MEMORY_DMA_BUF_EXTENSION_NAME);
    dev.memory_budget = has_extension(exts, VK_EXT_MEMORY_BUDGET_EXTENSION_NAME);
    dev.workgroup_explicit_layout = has_wg_explicit && wg_layout.workgroupMemoryExplicitLayout;
    dev.workgroup_8bit = dev.workgroup_explicit_layout && wg_layout.workgroupMemoryExplicitLayout8BitAccess;
    dev.workgroup_16bit = dev.workgroup_explicit_layout && wg_layout.workgroupMemoryExplicitLayout16BitAccess;
#ifdef VK_KHR_shader_subgroup_uniform_control_flow
    dev.subgroup_uniform_control_flow = has_sg_ucf && sg_ucf.shaderSubgroupUniformControlFlow;
#else
    dev.subgroup_uniform_control_flow = false;
#endif
#ifdef VK_VALVE_shader_mixed_float_dot_product
    dev.mixed_dot_f16 = has_mixed_dot && mixed_dot.shaderMixedFloatDotProductFloat16AccFloat32;
#else
    dev.mixed_dot_f16 = false;
#endif
    dev.coop_matrix = has_coop && coop.cooperativeMatrix &&
                      f12.vulkanMemoryModel && f12.vulkanMemoryModelDeviceScope;
    dev.float_atomic_add = fadd_wanted && has_atomic_float && afloat.shaderBufferFloat32AtomicAdd;

    const bool robust = settings_start().robust_buffers != 1;
    const bool robust_hw = robust && has_robust2 && robust2.robustBufferAccess2 && f.features.robustBufferAccess;
#ifdef __ANDROID__
    const bool use_pipe_robust = robust_hw && has_pipe_robust && pipe_robust.pipelineRobustness &&
                                 drv.driverID == VK_DRIVER_ID_MESA_TURNIP && !env_on("RX_VK_NO_PIPE_ROBUST");
#else
    const bool use_pipe_robust = false;
#endif
    dev.pipeline_robustness = use_pipe_robust;
    const bool robust_ok = robust_hw && !use_pipe_robust;
#ifdef __ANDROID__
    {
        const char* ri2 = getenv("RX_VK_ROBUST_IMAGE2");
        const bool want_ri2 = !ri2 || atoi(ri2) != 0;
        dev.robust_image_access2 = want_ri2 && has_robust2 && robust2.robustImageAccess2;
    }
#else
    dev.robust_image_access2 = false;
#endif
    f.features.robustBufferAccess = robust_ok ? VK_TRUE : VK_FALSE;
    dev.features = f.features;
    dev.vk12 = f12;
    dev.vk13 = f13;
    dev.shader_draw_parameters = f11.shaderDrawParameters == VK_TRUE;

    const bool pin = f13.subgroupSizeControl && sc.minSubgroupSize <= 32 && sc.maxSubgroupSize >= 32 && !env_on("RX_VK_NO_SUBGROUP_PIN");
    dev.sg32_stages = pin ? sc.requiredSubgroupSizeStages : 0;
    dev.sg64_compute = f13.subgroupSizeControl && sc.minSubgroupSize <= 64 && sc.maxSubgroupSize >= 64 &&
                       (sc.requiredSubgroupSizeStages & VK_SHADER_STAGE_COMPUTE_BIT) != 0 && !env_on("RX_VK_NO_SUBGROUP_PIN");
    dev.max_workgroup_subgroups = sc.maxComputeWorkgroupSubgroups;
    dev.subgroup_size = sg.subgroupSize;
    dev.subgroup_min = sc.minSubgroupSize;
    dev.subgroup_stages = sg.supportedStages;
    dev.subgroup_ops = sg.supportedOperations;
    fc.pNext = nullptr;
    dev.float_controls = fc;
    dev.subgroup_max = sc.maxSubgroupSize > sg.subgroupSize ? sc.maxSubgroupSize : sg.subgroupSize;
    dev.driver_id = drv.driverID;
    dev.radv_gcn = drv.driverID == VK_DRIVER_ID_MESA_RADV && !f11.storageInputOutput16;

    const mesh_rule::Choice mesh_choice = mesh_rule::choose(setting_word(settings_start().mesh_program_path, {nullptr, "native", "compute"}),
                                                            getenv("RX_VK_FORCE_MESH_FALLBACK"));
    const int mesh_mode = mesh_choice.mode;
    dev.mesh_capable = has_mesh_ext && mesh.meshShader && mesh.taskShader;
    int mesh_mode_used = mesh_mode;
    if (mesh_mode_used == 0 && drv.driverID == VK_DRIVER_ID_MESA_RADV) mesh_mode_used = 2;
    dev.mesh_shader = (mesh_mode_used != 2) && dev.mesh_capable;
    dev.mesh_queries = dev.mesh_shader && mesh.meshShaderQueries;
    dev.mesh_fallback = !dev.mesh_shader && f12.bufferDeviceAddress && !env_on("RX_VK_NO_MESH_FALLBACK");
    bool task_mesh_fallback = false;
#ifdef _WIN32
    task_mesh_fallback = mesh_rule::task_mesh_fallback_default(dev.props.vendorID, dev.props.deviceID);
#endif
    const bool rdna2_windows = task_mesh_fallback;
    if (mesh_mode == 1) task_mesh_fallback = false;
    if (const int32_t v = settings_start().task_mesh_fallback; v == 1 || v == 2) task_mesh_fallback = v == 2;
    dev.task_mesh_fallback = task_mesh_fallback && dev.mesh_shader && f12.bufferDeviceAddress && !env_on("RX_VK_NO_MESH_FALLBACK");
    dev.mesh_only_fallback = dev.task_mesh_fallback && rdna2_windows;

    const bool queue_sparse = qfam != UINT32_MAX && (families[qfam].queueFlags & VK_QUEUE_SPARSE_BINDING_BIT) != 0;
    dev.sparse_binding = queue_sparse && f.features.sparseBinding;
    dev.sparse_residency_buffer = dev.sparse_binding && f.features.sparseResidencyBuffer;
    dev.sparse_residency_aliased = dev.sparse_binding && f.features.sparseResidencyAliased;
    dev.sparse_residency_non_resident_strict = dev.props.sparseProperties.residencyNonResidentStrict != VK_FALSE;
    dev.max_push_constants = dev.props.limits.maxPushConstantsSize;
    dev.sparse_buffers = dev.sparse_binding;

    dev.driver = drv;
    dev.driver.pNext = nullptr;
    DeviceFacts& pf = dev.facts;
    pf = DeviceFacts{};
    pf.vendor_id = dev.props.vendorID;
    pf.device_id = dev.props.deviceID;
    pf.driver_version = dev.props.driverVersion;
    pf.driver_id = dev.driver.driverID;
    pf.device_type = dev.props.deviceType;
    pf.driver_info = dev.driver.driverInfo;
    pf.device_name = dev.props.deviceName;
    const char* const deck = getenv("SteamDeck");
    pf.steam_deck_env = deck && atoi(deck) == 1;
    pf.vram_heap = device_vram_bytes();
    uint32_t vram_heap_index = UINT32_MAX;
    for (uint32_t h = 0; h < dev.memory.memoryHeapCount; h++)
        if ((dev.memory.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) &&
            (vram_heap_index == UINT32_MAX || dev.memory.memoryHeaps[h].size > dev.memory.memoryHeaps[vram_heap_index].size))
            vram_heap_index = h;
    for (uint32_t t = 0; t < dev.memory.memoryTypeCount; t++) {
        const VkMemoryPropertyFlags both = VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT | VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT;
        if (dev.memory.memoryTypes[t].heapIndex == vram_heap_index && (dev.memory.memoryTypes[t].propertyFlags & both) == both)
            pf.rebar = dev.props.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;
    }
#ifdef _WIN32
    pf.windows = true;
    MEMORYSTATUSEX ram{};
    ram.dwLength = sizeof ram;
    if (GlobalMemoryStatusEx(&ram)) pf.ram = ram.ullTotalPhys;
#else
    const long pages = sysconf(_SC_PHYS_PAGES), page = sysconf(_SC_PAGE_SIZE);
    if (pages > 0 && page > 0) pf.ram = (uint64_t)pages * (uint64_t)page;
#endif
    pf.cpus_all = std::thread::hardware_concurrency();
    pf.cpus_usable = usable_cpus();
    pf.cores_usable = usable_cores();
    pf.mesh_shader = dev.mesh_capable;
    pf.mesh_queries = dev.mesh_queries;
    pf.buffer_device_address = f12.bufferDeviceAddress;
    pf.float32_atomic_add = has_atomic_float && afloat.shaderBufferFloat32AtomicAdd;
    pf.coop_matrix_ext = has_coop;
    pf.nv_checkpoints_ext = has_extension(exts, VK_NV_DEVICE_DIAGNOSTIC_CHECKPOINTS_EXTENSION_NAME);
    pf.storage_io16 = f11.storageInputOutput16;
    pf.storage_buffer_array_dynamic_indexing = f.features.shaderStorageBufferArrayDynamicIndexing;
    pf.robust_image_access = f13.robustImageAccess;
    pf.subgroup_size = dev.subgroup_size;
    pf.subgroup_max = dev.subgroup_max;
    pf.sg32_stages = dev.sg32_stages;
    pf.framegen = policy_rule::framegen_at_start(opts.framegen, getenv("RX_VK_FRAMEGEN"), env_on("HOS_HEADLESS"));
    pf.game_queue_low = settings_start().game_queue_priority != 0;
    dev.policy = device_policy(pf);
    device_policy_settings(dev.policy, pf, settings_start());
    device_policy_env(dev.policy, pf, [](const char* name) -> const char* { return getenv(name); });
    coopmat_probe_settings(sg.quadOperationsInAllStages != VK_FALSE);

    char uuid_hex[33] = {0};
    for (int i = 0; i < 16; i++)
        snprintf(uuid_hex + i * 2, 3, "%02x", (unsigned)dev.props.pipelineCacheUUID[i]);
    std::string name(drv.driverName, strnlen(drv.driverName, sizeof drv.driverName));
    std::string info(drv.driverInfo, strnlen(drv.driverInfo, sizeof drv.driverInfo));
    std::string drv_str;
    if (name.empty() && info.empty()) {
        char b[32];
        snprintf(b, sizeof b, "%#x", dev.props.driverVersion);
        drv_str = b;
    } else {
        drv_str = info.empty() ? name : name.empty() ? info : name + " " + info;
    }
    char full_id[320];
    snprintf(full_id, sizeof full_id, "%s@%#x:%s", drv_str.c_str(), dev.props.driverVersion, uuid_hex);
    g_probed_driver_build_id = full_id;
    dev.physical = VK_NULL_HANDLE;
    g_dev_props_probed.store(true, std::memory_order_release);
}

} // namespace

void ensure_device_props_probed() {
    if (dev.physical != VK_NULL_HANDLE || g_dev_props_probed.load(std::memory_order_acquire)) return;
    std::lock_guard lk(g_probe_mu);
    if (dev.physical != VK_NULL_HANDLE || g_dev_props_probed.load(std::memory_order_relaxed)) return;
    probe_device_props_locked();
}

std::string device_report_text() {
    if (!dev.physical) return "";
    VkPhysicalDeviceDriverProperties drv{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES};
    VkPhysicalDeviceProperties2 p2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2};
    p2.pNext = &drv;
    vkGetPhysicalDeviceProperties2(dev.physical, &p2);
    // (driverName and driverInfo: "NVIDIA" "580.95.05", "radv" "Mesa 25.2.4", "Intel Corporation" "101.6130")
    std::string text = std::string(p2.properties.deviceName) + ", " + drv.driverName;
    if (drv.driverInfo[0]) text += std::string(" ") + drv.driverInfo;
    return text;
}
/// (claysong) The UNORM format of an sRGB one (the same bytes, read and written as they are), else the format itself
VkFormat unorm_of(VkFormat f) {
    switch (f) {
    case VK_FORMAT_B8G8R8A8_SRGB: return VK_FORMAT_B8G8R8A8_UNORM;
    case VK_FORMAT_R8G8B8A8_SRGB: return VK_FORMAT_R8G8B8A8_UNORM;
    case VK_FORMAT_A8B8G8R8_SRGB_PACK32: return VK_FORMAT_A8B8G8R8_UNORM_PACK32;
    default: return f;
    }
}
/// (claysong) The views of the swapchain's images let go (before the swapchain they view: the device idle already)
void swap_views_drop() {
    for (auto view : dev.swap_views)
        if (view) vkDestroyImageView(dev.device, view, nullptr);
    dev.swap_views.clear();
    for (auto view : dev.swap_storage_views)
        if (view) vkDestroyImageView(dev.device, view, nullptr);
    dev.swap_storage_views.clear();
}
/// (claysong) A view of each of the swapchain's images, for the painter's overlays (vk_paint.cpp), when they can be drawn into,
/// in the format given (the swapchain's, or its UNORM one when the swapchain was made mutable)
void swap_views_make(VkImageUsageFlags usage, VkFormat format) {
    swap_views_drop();
    dev.swap_views.assign(dev.swap_images.size(), VK_NULL_HANDLE);
    dev.swap_storage_views.assign(dev.swap_images.size(), VK_NULL_HANDLE);
    dev.swap_view_format = format;
    if (usage & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT) {
        for (size_t i = 0; i < dev.swap_images.size(); i++) {
            VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
            vi.image = dev.swap_images[i];
            vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
            vi.format = format;
            vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            if (vkCreateImageView(dev.device, &vi, nullptr, &dev.swap_views[i]) != VK_SUCCESS) dev.swap_views[i] = VK_NULL_HANDLE;
        }
    }
    if (usage & VK_IMAGE_USAGE_STORAGE_BIT) {
        for (size_t i = 0; i < dev.swap_images.size(); i++) {
            VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
            vi.image = dev.swap_images[i];
            vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
            vi.format = dev.swap_format;
            vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            if (vkCreateImageView(dev.device, &vi, nullptr, &dev.swap_storage_views[i]) != VK_SUCCESS)
                dev.swap_storage_views[i] = VK_NULL_HANDLE;
        }
    }
}

/// (claysong) Frame generation as the swapchain is made for it: the fixed multiplier, 2 to 4 (more takes no more images), or 0
/// for off and Auto, as it runs (vk_framegen.h framegen_now: at most DLSS FG's top while it makes the frames). Its present
/// mode under V-Sync Auto and its spare images follow it; present_image makes the swapchain again when it changes
int swapchain_framegen() { const int framegen = framegen_now(); return framegen >= 2 ? std::min(framegen, 4) : 0; }

/// (claysong) Whether the swapchain is made for NVIDIA DLSS Frame Generation: a fixed multiplier, and DLSS-G making the sets
/// (vk_dlss.cpp dlss_fg_runs: asked for, on a device it runs on, its runtime making as many frames as the multiplier asks).
/// V-Sync Auto is FIFO for it, where it was measured; the renderer's own methods and other GPUs keep Auto's mailbox (or
/// immediate). present_image makes the swapchain again when it changes: NGX's answer comes at the start-up screen or the
/// first present with a multiplier, so a swapchain made for DLSS-G before a no is made once more without. (The set's made
/// frames are the multiplier as it runs less 1, framegen_now: never more than its runtime makes, since the multiplier stops
/// at that + 1 while DLSS-G makes the frames. swapchain_framegen stops at 4, for the images)
bool swapchain_dlssg() { return swapchain_framegen() >= 2 && dlss_fg_runs(framegen_now() - 1); }

void retire_swapchain() {
    if (!dev.swapchain) return;
    device_wait_idle_locked();
    reflex_swapchain_destroyed();
    fg_latency_swapchain_gone();   // (RX_VK_FG_LATENCY_LOG's waits for its presents)
    swap_views_drop();
    for (auto semaphore : dev.swap_rendered) vkDestroySemaphore(dev.device, semaphore, nullptr);
    vkDestroySwapchainKHR(dev.device, dev.swapchain, nullptr);
    dev.swapchain = VK_NULL_HANDLE;
    ++dev.swapchain_generation;
    dev.swap_rendered.clear();
    dev.swap_images.clear();
    dev.swap_spare = 0;
    dev.swap_slots = 3;
}

bool invalidate_lost_surface(VkResult result) {
    if (result != VK_ERROR_SURFACE_LOST_KHR) return false;
    // (claysong, review) the same rule as the close and create_swapchain, at this third choke:
    // retire clears the vector the presenter thread reads after its waits. A present in the making
    // keeps surface and chain: handled anyway -- the next frame asks again (acquire answers lost
    // again, present_out reports again), so a wedge costs frames, never a destroyed chain
    if (!swapchain_made_ready()) {
        static unsigned told = 0;
        if (told++ < 8) logf("vk: the surface is lost but a present is in the making: surface and chain wait for it");
        return true;
    }
    retire_swapchain();
    if (dev.surface) vkDestroySurfaceKHR(dev.instance, dev.surface, nullptr);
    dev.surface = VK_NULL_HANDLE;
    dev.present_queue_supported = false;
    static unsigned logged = 0;
    if (logged++ < 8) logf("vk: presentation surface lost; will retry with a replacement");
    return true;
}

namespace {
bool open_window_surface(bool log_failure);
void window_size(uint32_t* width, uint32_t* height);
int system_hdr_on(std::string* display);
}

bool create_swapchain(uint32_t width, uint32_t height) {
    // (claysong, review) the drain's answer is not decoration: the presenter thread holds this
    // chain's image index across its fence and shown-waits and reads dev.swap_rendered[index]
    // after, and this function's retire (oldSwapchain passes even on a failed create) destroys the
    // chain and clears that vector. A present still in the making keeps its chain: answer not-made,
    // and the resize path re-publishes its request for the next frame (vk_replay.cpp)
    if (!swapchain_made_ready()) return false;
    if (!dev.surface) {
        window_size(&width, &height);
        if (!width || !height) return false;
        using Clock = std::chrono::steady_clock;
        static Clock::time_point next_attempt;
        const auto now = Clock::now();
        if (now < next_attempt) return false;
        next_attempt = now + std::chrono::milliseconds(250);
        if (!open_window_surface(false)) return false;
    }
    VkSurfaceCapabilitiesKHR caps;
    VkResult result = vkGetPhysicalDeviceSurfaceCapabilitiesKHR(dev.physical, dev.surface, &caps);
    if (invalidate_lost_surface(result)) return false;
    if (result != VK_SUCCESS) {
        logf("vk: querying surface capabilities failed (VkResult %d)", (int)result);
        return false;
    }
    if (caps.currentExtent.width != UINT32_MAX) width = caps.currentExtent.width, height = caps.currentExtent.height;
    logf("vk: surface caps images %u..%u extent %ux%u..%ux%u usage %#x alpha %#x transform %#x",
         caps.minImageCount, caps.maxImageCount, caps.minImageExtent.width, caps.minImageExtent.height,
         caps.maxImageExtent.width, caps.maxImageExtent.height, caps.supportedUsageFlags,
         caps.supportedCompositeAlpha, caps.supportedTransforms);
    if (!(caps.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_DST_BIT)) {
        logf("vk: surface does not support transfer-destination swapchain images");
        return false;
    }
    if (!width || !height) return false;
    uint32_t n = 0;
    result = vkGetPhysicalDeviceSurfaceFormatsKHR(dev.physical, dev.surface, &n, nullptr);
    if (invalidate_lost_surface(result)) return false;
    if (result != VK_SUCCESS || !n) {
        logf("vk: querying surface formats failed (VkResult %d, count %u)", (int)result, n);
        return false;
    }
    std::vector<VkSurfaceFormatKHR> formats(n);
    result = vkGetPhysicalDeviceSurfaceFormatsKHR(dev.physical, dev.surface, &n, formats.data());
    if (invalidate_lost_surface(result) || result != VK_SUCCESS || !n) return false;
    formats.resize(n);
    VkSurfaceFormatKHR fmt = formats[0];
    for (const auto& f : formats)   // (an UNORM target: the game's window textures are presented as they are)
        // (in sRGB: RADV on Wayland lists every format again with PASS_THROUGH_EXT and the compositor's colour spaces,
        // and the last UNORM entry left the compositor an untagged surface, a grey picture. Still the last sRGB one, so
        // a driver that lists only sRGB (NVIDIA, X11, Windows) keeps the format it had.)
        if ((f.format == VK_FORMAT_B8G8R8A8_UNORM || f.format == VK_FORMAT_R8G8B8A8_UNORM) &&
            f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR)
            fmt = f;
    // (claysong) the Insert menu's HDR: a 10-bit HDR10 surface when the display lists one (Windows: "Use HDR" on in its display
    // settings), the picture then written by framegen_hdr. Otherwise the SDR one above, and why (dev.hdr_sdr_why: Windows'
    // own setting tells "HDR off" from "the driver lists none with HDR on", as NVIDIA's can), said
    // again when the reason or the display asked about changes, and when the menu's HDR was turned off in between
    dev.hdr = false;
    dev.hdr_sdr_why = hdr_sdr_none;
    static int told = -1;   // (the HdrSdrWhy last said, hdr_sdr_none an HDR10 surface; -1 nothing yet, or HDR off since)
    static std::string told_display;
    if (!opts.hdr) told = -1;
    if (opts.hdr) {
        const bool headset_on = headset::on();   // (its picture is the game's SDR one)
        // (A2B10G10R10 when it is listed, in any order: gamescope's WSI layer lists A2R10G10B10 too, but makes a swapchain
        // only in a format the driver has, and NVIDIA's has A2B10G10R10 alone, so A2R10G10B10 was refused (#1682). The HDR
        // picture is blitted in (present_image_with_trial), so either one shows the same colours)
        for (const auto& f : formats)
            if (f.colorSpace == VK_COLOR_SPACE_HDR10_ST2084_EXT && !headset_on &&
                (f.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 ||
                 (f.format == VK_FORMAT_A2R10G10B10_UNORM_PACK32 && !(dev.hdr && fmt.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32))))
                fmt = f, dev.hdr = true;
        std::string display;   // (the display Windows was asked about, named in the line: a PC can have several)
        if (!dev.hdr) {
            const int system_hdr = dev.swapchain_colorspace && !headset_on ? system_hdr_on(&display) : -1;
            dev.hdr_sdr_why = headset_on            ? hdr_sdr_headset
                              : !dev.swapchain_colorspace ? hdr_sdr_no_extension
                              : system_hdr == 0     ? hdr_sdr_os_off
                              : system_hdr == 1     ? hdr_sdr_driver
                                                    : hdr_sdr_unknown;
            if (!display.empty()) display = " (" + display + ")";
        }
        if ((int)dev.hdr_sdr_why != told || display != told_display) {
            told = dev.hdr_sdr_why, told_display = display;
            static const char* const why[] = {
                "", " (no VK_EXT_swapchain_colorspace)", " (HDR is off for this display in Windows' display settings)",
                (" though Windows has HDR on for this display: the graphics driver offers the game none (a clean reinstall of "
                 "the driver, then a restart: claysong.upstream.invalid/help)"),
                " (is HDR on in the display settings?)", ""};
            static_assert(sizeof why / sizeof *why == hdr_sdr_count, "create_swapchain: a line for each HdrSdrWhy");
            if (dev.hdr)
                logf("vk: HDR: an HDR10 surface (format %d), paper white %d nits, peak %d nits, contrast %d%%", (int)fmt.format,
                     settings_now().hdr_paper_white, settings_now().hdr_peak_brightness,
                     std::clamp(settings_now().hdr_contrast, 50, 200));   // (as vk_framegen.cpp's HDR pass takes it)
            else if (headset_on)
                logf("vk: HDR: the headset is on: SDR");
            else
                logf("vk: HDR: the display%s lists no HDR10 surface%s: SDR", display.c_str(), why[dev.hdr_sdr_why]);
        }
    }
    // mailbox when the driver has it (latest frame, no tear). The game paces itself (nn_vi.c).
    n = 0;
    result = vkGetPhysicalDeviceSurfacePresentModesKHR(dev.physical, dev.surface, &n, nullptr);
    std::vector<VkPresentModeKHR> modes;
    if (result == VK_SUCCESS && n) {
        modes.resize(n);
        result = vkGetPhysicalDeviceSurfacePresentModesKHR(dev.physical, dev.surface, &n, modes.data());
    }
    if (invalidate_lost_surface(result)) return false;
    if (result != VK_SUCCESS || modes.empty())
        logf("vk: querying present modes failed (VkResult %d, count %u); trying mandatory FIFO mode", (int)result, n);
    // (claysong) the Insert menu's V-Sync (menu_vsync): On is FIFO, as on a
    // card or driver with vsync forced; Auto and Off as below. FIFO is the one mode every driver has
    VkPresentModeKHR mode = VK_PRESENT_MODE_FIFO_KHR;
    const int vsync = menu_vsync();
    // (claysong) V-Sync Auto with DLSS Frame Generation at 2x and up: FIFO. Mailbox, NVIDIA's Fast Sync, puts the made frames on
    // the refresh grid whenever they come slower than the display (DLSS Frame Gen 3x: ~135 shown on a 165 Hz screen), so evenly
    // timed presents still reached the screen unevenly; FIFO on a VRR display shows each one when it is presented. Only where
    // that was measured (swapchain_dlssg): the renderer's own frame generation and other GPUs keep Auto as it was, also when
    // DLSS-G is asked for but the renderer's own makes the frames (NGX's no, or given up; a multiplier over what its runtime
    // makes runs at its most + 1 once NGX has answered, framegen_now)
    const bool fg_fifo = vsync == 0 && swapchain_dlssg();
    if (fg_fifo) logf("vk: V-Sync Auto with DLSS Frame Generation at %dx: FIFO", framegen_now());   // (not the images' 4 at most)
    else if (vsync == 0 && swapchain_framegen() >= 2 && dlss_fg_wanted() && dlss_why() == DLSS_OK)
        logf("vk: V-Sync Auto with frame generation at %dx, its frames the renderer's own (DLSS-G does not make them): Auto's "
             "mode, as without DLSS-G", framegen_now());
    if (vsync != 1) {
        if (!fg_fifo)
            for (auto m : modes)
                if (m == VK_PRESENT_MODE_MAILBOX_KHR) mode = m;
        // (Windows, no mailbox: AMD's driver has none, and FIFO held anything under 60 fps at 30.
        //  Linux: immediate on NVIDIA's X11 path turns vblank off for every output, so the other
        //  monitor and other programs tear: Auto leaves it to V-Sync Off, which asks for it.)
        const bool want_immediate = vsync == 2;
#ifdef _WIN32
        if (want_immediate || (mode == VK_PRESENT_MODE_FIFO_KHR && !fg_fifo))
#else
        if (want_immediate)
#endif
            for (auto m : modes)
                if (m == VK_PRESENT_MODE_IMMEDIATE_KHR) mode = m;
    }
    VkSwapchainCreateInfoKHR ci{VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
    ci.surface = dev.surface;
    ci.minImageCount = std::max(caps.minImageCount, 4u);   // (claysong: mailbox with frame interpolation: an image always free)
    // doc: docs/dev/reference/architecture.md#frame-generations-presents (rule 4: two sets' spare images on the timeline)
    // (claysong) A fixed frame generation multiplier's set is presented ahead (vk_framegen.cpp present_ahead_wanted): each
    // of its frames holds an image from the copy to its present, so the set needs as many spare images as it has frames. 3x
    // and 4x ask for that many over the surface's least (an NVIDIA surface: 5 and 6 images); a set the chain cannot hold is
    // shown one at a time as before. Two sets' worth while the sets are on the game's timeline, whatever the present mode:
    // the next set's copies go to the GPU as soon as it comes, while this one is still shown (display_main's take_early; an
    // NVIDIA surface: 6 images at 2x, its most, 8, from 3x up; at 4x, under two sets, the next set's later copies wait for
    // images). Under FIFO with one set's, the copies go to the GPU once the set before is shown, behind the game's next
    // frame, and the GPU's delay (vk_framegen.cpp pace_delay) grows with its own lateness. RX_VK_FG_TIMELINE=0 (the sets
    // one at a time, display_main): one set's. Under FIFO a set with more frames than the chain can ever hold spare (an NVIDIA
    // surface, 8 images: 7x and 8x) is not presented ahead and goes out as it comes: two sets' images there only deepen
    // FIFO's queue, two refreshes more delay: one set's. (present_image makes the chain
    // again when the multiplier changes past 4x too. The multiplier as it runs, framegen_now: a saved 7x or 8x that DLSS FG
    // makes at 6x is a set of 6)
    static const char* timeline_env = getenv("RX_VK_FG_TIMELINE");
    const bool timeline = !(timeline_env && env_value_off(timeline_env));
    const bool set_too_big = mode == VK_PRESENT_MODE_FIFO_KHR && caps.maxImageCount &&
                             (uint32_t)std::max(framegen_now(), 0) > caps.maxImageCount - std::min(caps.maxImageCount, caps.minImageCount);
    // (under FIFO, display_main holds the frames a refresh apart (vk_framegen.cpp fifo_slot), which needs the display's refresh.
    // With none known (display_refresh_mhz 0) the frames go as they come, and two sets' images would only let FIFO queue more
    // of them than one set does: more delay, nothing gained. One set's there)
    const bool fifo_unpaced = mode == VK_PRESENT_MODE_FIFO_KHR && display_refresh_mhz() <= 0;
    const uint32_t fg_sets = timeline && !set_too_big && !fifo_unpaced ? 2 : 1;
    // (at most kPresentSlotsMax over the least, present_image's frame slots: an image past them would share a slot with
    // the set still shown (docs/dev/reference/architecture.md, frame generation's presents, rule 4) and cost video memory for nothing. swapchain_framegen stops at
    // 4, so two sets ask for 8 today; the cap keeps that so if it changes)
    if (swapchain_framegen() >= 3 || (swapchain_framegen() >= 2 && fg_sets == 2))
        ci.minImageCount = std::max(ci.minImageCount, caps.minImageCount + std::min<uint32_t>(fg_sets * (uint32_t)swapchain_framegen(),
                                                                                           (uint32_t)kPresentSlotsMax));
    // (present_image's frame slots for the same sets: a slot per frame of two where the next set is taken early, else 3 as
    // before. The chain is made again when the multiplier, V-Sync or RX_VK_FG_TIMELINE change, so the count changes only
    // with it. Stored with the chain below: retire_swapchain sets 3 for the old one)
    const uint32_t slots_made = (uint32_t)present_slots_for(swapchain_framegen(), fg_sets == 2);
    if (caps.maxImageCount) ci.minImageCount = std::min(ci.minImageCount, caps.maxImageCount);
    ci.imageFormat = fmt.format;
    ci.imageColorSpace = fmt.colorSpace;
    ci.imageExtent = {width, height};
    ci.imageArrayLayers = 1;
    ci.imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    // The renderer copies into swapchain images. Readback is optional and only available on surfaces that allow it.
    if (caps.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_SRC_BIT)
        ci.imageUsage |= VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    // (claysong) the overlays the painter draws (vk_paint.cpp) render into it. Every surface allows it (the Vulkan spec)
    if (caps.supportedUsageFlags & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT)
        ci.imageUsage |= VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    // Wave 163: request STORAGE_BIT on swapchain images when supported by both surface and format
    // so RX_VK_W163_FAST_PRESENT_RCAS=2 can write directly to the swapchain without vkCmdCopyImage.
    if (caps.supportedUsageFlags & VK_IMAGE_USAGE_STORAGE_BIT) {
        VkFormatProperties fp{};
        vkGetPhysicalDeviceFormatProperties(dev.physical, fmt.format, &fp);
        if (fp.optimalTilingFeatures & VK_FORMAT_FEATURE_STORAGE_IMAGE_BIT)
            ci.imageUsage |= VK_IMAGE_USAGE_STORAGE_BIT;
    }
#ifdef __ANDROID__
    ci.preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
#else
    ci.preTransform = caps.currentTransform;
#endif
    ci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    if (!(caps.supportedCompositeAlpha & ci.compositeAlpha)) {
        for (VkCompositeAlphaFlagBitsKHR alpha : {VK_COMPOSITE_ALPHA_PRE_MULTIPLIED_BIT_KHR,
                                                  VK_COMPOSITE_ALPHA_POST_MULTIPLIED_BIT_KHR,
                                                  VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR})
            if (caps.supportedCompositeAlpha & alpha) { ci.compositeAlpha = alpha; break; }
    }
    ci.presentMode = mode;
    dev.swap_mode = mode;
    uint32_t sharing[3] = {dev.queue_family};
    uint32_t sharing_n = 1;
    auto share = [&](uint32_t family) {
        for (uint32_t i = 0; i < sharing_n; i++)
            if (sharing[i] == family) return;
        sharing[sharing_n++] = family;
    };
    if (dev.present_queue_supported) share(dev.present_family);
    if (sharing_n > 1) {   // (presented from another family: no ownership moves)
        ci.imageSharingMode = VK_SHARING_MODE_CONCURRENT;
        ci.queueFamilyIndexCount = sharing_n;
        ci.pQueueFamilyIndices = sharing;
    }
    ci.clipped = VK_TRUE;
#if defined(_WIN32)
    // Streamline can release the old swapchain's images inside its create hook.
    // Retire explicitly on NVIDIA so the game and overlay release their views first.
    if (dev.props.vendorID == 0x10de) retire_swapchain();
#elif defined(__ANDROID__)
    // Retire the old swapchain cleanly before vkCreateSwapchainKHR so ANativeWindow
    // releases old gralloc buffers before allocating the new swapchain.
    retire_swapchain();
#endif
    ci.oldSwapchain = dev.swapchain;
    // (claysong) an sRGB swapchain (some drivers list no UNORM format) made mutable when the driver can: the overlays draw
    // through UNORM views, their colours as they are, as on a UNORM swapchain. Without it, vk_paint.cpp makes them linear
    const VkFormat view_formats[2] = {fmt.format, unorm_of(fmt.format)};
    VkImageFormatListCreateInfo format_list{VK_STRUCTURE_TYPE_IMAGE_FORMAT_LIST_CREATE_INFO};
    const bool mutable_view = dev.swap_mutable && view_formats[1] != fmt.format && (ci.imageUsage & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT);
    if (mutable_view) {
        ci.flags |= VK_SWAPCHAIN_CREATE_MUTABLE_FORMAT_BIT_KHR;
        format_list.viewFormatCount = 2;
        format_list.pViewFormats = view_formats;
        format_list.pNext = ci.pNext;
        ci.pNext = &format_list;
    }
    reflex_swapchain_info(ci);   // (NVIDIA Reflex: latency mode on)
    VkSwapchainKHR sc;
    if (dev.swapchain) fg_latency_swapchain_gone();   // (oldSwapchain: RX_VK_FG_LATENCY_LOG's waits on it end first)
    result = vkCreateSwapchainKHR(dev.device, &ci, nullptr, &sc);
    // Passing oldSwapchain retires it even when creation fails. Nothing may acquire from it again.
    retire_swapchain();
    if (invalidate_lost_surface(result)) return false;
    if (result != VK_SUCCESS) {
        logf("vk: vkCreateSwapchainKHR failed (VkResult %d, extent %ux%u, format %d, usage %#x, mode %d, images %u)",
             (int)result, width, height, (int)fmt.format, ci.imageUsage, (int)mode, ci.minImageCount);
        return false;
    }
    if (vkGetSwapchainImagesKHR(dev.device, sc, &n, nullptr) != VK_SUCCESS || !n) {
        vkDestroySwapchainKHR(dev.device, sc, nullptr);
        return false;
    }
    std::vector<VkImage> images(n);
    if (vkGetSwapchainImagesKHR(dev.device, sc, &n, images.data()) != VK_SUCCESS || !n) {
        vkDestroySwapchainKHR(dev.device, sc, nullptr);
        return false;
    }
    images.resize(n);
    std::vector<VkSemaphore> rendered(n, VK_NULL_HANDLE);
    VkSemaphoreCreateInfo si{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    for (auto& semaphore : rendered) {
        if (vkCreateSemaphore(dev.device, &si, nullptr, &semaphore) != VK_SUCCESS) {
            for (auto made : rendered)
                if (made) vkDestroySemaphore(dev.device, made, nullptr);
            vkDestroySwapchainKHR(dev.device, sc, nullptr);
            return false;
        }
    }
    dev.swapchain = sc;
    dev.swap_rendered = std::move(rendered);
    dev.swap_format = fmt.format;
    dev.swap_readable = (ci.imageUsage & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) != 0;
    dev.swap_extent = {width, height};
    dev.swap_images = std::move(images);
    dev.swap_spare = n > caps.minImageCount ? n - caps.minImageCount : 0;
    dev.swap_slots = slots_made;
    logf("vk: swapchain %ux%u, %u images, %s (V-Sync %s)", width, height, n,
         mode == VK_PRESENT_MODE_MAILBOX_KHR ? "mailbox" : mode == VK_PRESENT_MODE_IMMEDIATE_KHR ? "immediate" : "fifo",
         vsync == 1 ? "On" : vsync == 2 ? "Off" : "Auto");
    swap_views_make(ci.imageUsage, mutable_view ? view_formats[1] : fmt.format);
    reflex_swapchain_created(sc);   // (NVIDIA Reflex: its sleep mode on the new swapchain)
    dlssg_swapchain_made();   // (claysong: Streamline's DLSS FG, the toggle's hold from the screen's VRR floor, vk_dlssg.cpp)
    hdr_metadata_apply();   // (claysong: the HDR10 swapchain's metadata)
    return true;
}

void say_setting_flag(int i);   // (below: an app setting's line)
float sgsr_edge_sharpness();   // (vk_temporal.cpp: the app's SGSR sharpness as SGSR1's EdgeSharpness)
int perf_hud_level();   // (vk_menu.cpp: 0 off, 1 the frame rate and timings, 2 all)

namespace {

HWND main_window = nullptr;
#ifdef _WIN32
// (claysong) Windows 11 24H2's advanced colour info (DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2 and the names of its numbers in
// the Windows SDK), written out for headers that lack it or keep it behind NTDDI_VERSION. tests/test_hdr_sdr_why.py holds
// the layout and the numbers against the SDK's own
struct AdvancedColorInfo2 {
    DISPLAYCONFIG_DEVICE_INFO_HEADER header;
    UINT32 flags, color_encoding, bits_per_color_channel, active_color_mode;
};
enum : UINT32 {
    kGetAdvancedColorInfo2 = 15,   // (DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2)
    kAdvancedColorModeHdr = 2      // (DISPLAYCONFIG_ADVANCED_COLOR_MODE_HDR; 0 SDR, 1 wide colour)
};
#endif
// (claysong) whether the system has HDR on for the window's display: 1 on, 0 off, -1 not known. Windows' own setting ("Use
// HDR"), as its display settings show it: create_swapchain's word on why the swapchain is SDR. *display is given the
// display's name (the monitor's, else Windows' "\.\DISPLAYn") once it is found, for the log. Windows 11 24H2 tells the mode
// (activeColorMode). An older one only tells "advanced colour", which is HDR or the wide colour an SDR display is given:
// off is off, on without "wide colour enforced" is HDR, and on with it is not told apart here (not known, so the old
// question and no wrong word). Elsewhere not known (a Linux compositor lists HDR10 when it has HDR on).
// Asked at each swapchain while HDR is on and the surface SDR: a few hundredths of a millisecond (tests/test_hdr_sdr_why.py
// prints it), beside a swapchain's tens, and an answer kept could outlive Windows' setting
int system_hdr_on(std::string* display) {
#ifdef _WIN32
    MONITORINFOEXW mi{};
    mi.cbSize = sizeof mi;
    if (!main_window || !GetMonitorInfoW(MonitorFromWindow(main_window, MONITOR_DEFAULTTONEAREST), &mi)) return -1;
    std::vector<DISPLAYCONFIG_PATH_INFO> paths;
    std::vector<DISPLAYCONFIG_MODE_INFO> modes;
    LONG r = ERROR_INSUFFICIENT_BUFFER;
    for (int tries = 0; r == ERROR_INSUFFICIENT_BUFFER && tries < 4; tries++) {   // (the displays can change in between)
        UINT32 np = 0, nm = 0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &np, &nm) != ERROR_SUCCESS) return -1;
        paths.resize(np), modes.resize(nm);
        r = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &np, paths.data(), &nm, modes.data(), nullptr);
        paths.resize(np), modes.resize(nm);
    }
    if (r != ERROR_SUCCESS) return -1;
    for (const DISPLAYCONFIG_PATH_INFO& p : paths) {
        DISPLAYCONFIG_SOURCE_DEVICE_NAME source{};
        source.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, sizeof source, p.sourceInfo.adapterId, p.sourceInfo.id};
        if (DisplayConfigGetDeviceInfo(&source.header) != ERROR_SUCCESS || wcscmp(source.viewGdiDeviceName, mi.szDevice)) continue;
        if (display) {
            DISPLAYCONFIG_TARGET_DEVICE_NAME target{};
            target.header = {DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, sizeof target, p.targetInfo.adapterId, p.targetInfo.id};
            const bool named = DisplayConfigGetDeviceInfo(&target.header) == ERROR_SUCCESS && target.monitorFriendlyDeviceName[0];
            char utf8[256] = "";
            WideCharToMultiByte(CP_UTF8, 0, named ? target.monitorFriendlyDeviceName : mi.szDevice, -1, utf8, sizeof utf8 - 1,
                                nullptr, nullptr);
            *display = utf8;
        }
        AdvancedColorInfo2 info2{};
        info2.header = {(DISPLAYCONFIG_DEVICE_INFO_TYPE)kGetAdvancedColorInfo2, sizeof info2, p.targetInfo.adapterId,
                        p.targetInfo.id};
        if (DisplayConfigGetDeviceInfo(&info2.header) == ERROR_SUCCESS) return info2.active_color_mode == kAdvancedColorModeHdr;
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO info{};
        info.header = {DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, sizeof info, p.targetInfo.adapterId, p.targetInfo.id};
        if (DisplayConfigGetDeviceInfo(&info.header) != ERROR_SUCCESS) return -1;
        return !info.advancedColorEnabled ? 0 : info.wideColorEnforced ? -1 : 1;
    }
#else
    (void)display;
#endif
    return -1;
}
// (claysong) claysong --prepare-shaders (a builder, after a build): the same work with no game, its progress as
// "@@progress" lines on stdout. A skip there leaves claysong_prepare_skipped beside the game: its own starts then
// leave the work out too (what was not prepared is built when first drawn), until a --prepare-shaders run ends it
bool prepare_only() { return claysong_env_on("CLAYSONG_PREPARE_ONLY", "LONGSHOT_PREPARE_ONLY"); }
std::string skipped_path() { return cache_path("claysong_prepare_skipped"); }
// (claysong) The --prepare-shaders run's watchdog, for any GPU and any part of it.
// - What it waits on, in the log the builder shows: every 30 s that nothing has moved, the part, its count, and whether the
//   GPU driver faulted; a driver fault as soon as it is caught. (The pipeline steps log their own progress every 10 s,
//   vk_draw.cpp prepare_progress_log; this adds the shader programs' count when the log has been quiet for 30 s), so the
//   builder's details tell a slow driver from a stuck one.
// - When it stops for good: a driver that faults inside a pipeline compile (caught by guarded_graphics: "the driver faulted
//   compiling", above) can leave that compile unfinished inside it, and builds behind it then wait for ever (on AMD, any build of
//   the same program), seen on AMD and NVIDIA. Whatever
//   the cause, a part that needs the stuck driver cannot go on. So when nothing has moved for RX_VK_PREPARE_STALL_S seconds
//   (300; 0: never stopped. Long: some steps read the caches or decide the predictions for a while with no count, on a slow
//   disk or CPU too. While a driver compile is under way and the process keeps half a CPU or more busy, the compiler at work,
//   three times that, and twelve times on Mesa's Intel driver (prepare_long_compiles): on an Iris Xe one variant of
//   abccf81b45c5eb50, a program MKW dispatches in play, was not done after 15 minutes held to 32 lanes. A compile that uses no
//   CPU is stuck on a lock, and stops at the ordinary limit on every driver),
//   the run says where it stopped and why, leaves
//   claysong_prepare_skipped so the game's own starts do not stop in the same place (what was not prepared is built when first
//   drawn), and ends at once with exit status 4 (longshot-builder: "the GPU driver stopped responding"). Not through exit(): that
//   unloads the driver, which can wait on the same lock. Without this longshot-builder would stop it after 15 minutes with no
//   line, and the game's first start would stop in the same place
// - The pipeline cache's save, the last part, has no count and can take minutes on a large cache. When the run went on from a
//   part and left workers inside the driver (prepare_left_workers), or the driver faulted, the save can wait on them for ever
//   (vkGetPipelineCacheData), and so can exit() unloading the driver: then the save is stopped too, after twice the parts' limit
//   (600 s), and a run that gets through it ends at once (prepare_end). Twice: a fault AMD's retry recovered from ("recovered
//   with optimization disabled") counts as one, so on such a card every run is risky, and a save that is only slow should not be
//   stopped at the parts' limit. Otherwise the save is only reported, and its lines stop after the parts' 300 s so that
//   longshot-builder's 15 minutes with no line (build-driver shaders.rs SILENCE) still stop a save that never ends
/// (where the run is, for the watchdog: under one lock, so it reads a part with its own count)
struct PrepareSeen {
    int part = -1;
    size_t done = 0, total = 0;
    int64_t moved_ms = 0;
};
std::mutex prepare_seen_mu;
PrepareSeen prepare_seen;
/// A part's count, from its progress: the watchdog's clock starts again when the part or its count changes. Part 3: the save
void prepare_moved(int part, size_t done, size_t total) {
    std::lock_guard lk(prepare_seen_mu);
    if (part != prepare_seen.part || done != prepare_seen.done || !prepare_seen.moved_ms)
        prepare_seen = {part, done, total, steady_ms()};
}
/// (claysong) A driver compile that ended (vk_draw.cpp ComputeTurn): the driver answers, so the watchdog's clock starts again though
/// the part's count has not moved. The compute warm's count moves when a program's variants are all done, up to 64 of them,
/// not as each one ends: on an Iris Xe one held to 32 lanes can take minutes, and the watchdog stopped a preparation whose
/// driver was compiling all along
void prepare_compiled_seen() {
    std::lock_guard lk(prepare_seen_mu);
    if (prepare_seen.moved_ms) prepare_seen.moved_ms = steady_ms();
}
static std::atomic<int> g_prepare_exit_code{0};

/// The run ends now: the log written out, then TerminateProcess, not exit(), which unloads a driver that can still hold workers
/// (@@DONE/@@ERROR + final prepare_status.json first so callers always observe the terminal state)
[[noreturn]] void prepare_end(int code) {
    g_prepare_exit_code.store(code, std::memory_order_release);
    if (code == 0) {
        prepare_status_set_phase("done", 1, 1, 0, "", true);
    } else if (code == 2) {
        prepare_status_set_phase("cancelled", 0, 0, 2, "", true);
    } else {
        char err[96];
        snprintf(err, sizeof err, "prepare terminated with code %d", code);
        prepare_status_set_phase("error", 0, 0, code, err, true);
    }
    if (host && host->log_flush) host->log_flush();
    if (std::string step; !code && prepare_cut_short_count(&step))
        std::printf("@@DONE cut_short=%llu step=%s\n@@done shaders\n", (unsigned long long)prepare_cut_short_count(nullptr), step.c_str());
    else if (!code) std::printf("@@DONE\n@@done shaders\n");
    else if (code != 2) std::printf("@@ERROR prepare exited with code %d\n", code);
    std::fflush(stdout);
    std::fflush(stderr);
#ifdef _WIN32
    TerminateProcess(GetCurrentProcess(), (UINT)code);
#endif
    std::_Exit(code);
}
std::atomic<int> driver_faults_seen{0};
/// (claysong) The CPU time this process has used, in ms (-1: the system does not say): a driver compile that is working keeps a CPU
/// busy, one that is stuck on a lock uses none
int64_t process_cpu_ms() {
#ifdef _WIN32
    FILETIME created, ended, kernel, user;
    if (!GetProcessTimes(GetCurrentProcess(), &created, &ended, &kernel, &user)) return -1;
    const auto ms = [](const FILETIME& f) { return (int64_t)((((uint64_t)f.dwHighDateTime << 32) | f.dwLowDateTime) / 10000); };
    return ms(kernel) + ms(user);
#else
    timespec t;
    if (clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &t)) return -1;
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
#endif
}
/// (claysong) The watchdog's last look at the CPU: half a CPU or more busy over its window (prepare_compiler_busy, for
/// precompile_run's own limit)
std::atomic<bool> prepare_cpu_busy{false};
void prepare_watchdog() {
    static const int stall_s = getenv("RX_VK_PREPARE_STALL_S") ? atoi(getenv("RX_VK_PREPARE_STALL_S")) : 300;
    // (a status line after this long with no other line; RX_VK_PREPARE_STATUS_S=<s>, for the tests)
    static const int64_t quiet_s = getenv("RX_VK_PREPARE_STATUS_S") ? std::max(1, atoi(getenv("RX_VK_PREPARE_STATUS_S"))) : 30;
    prepare_moved(0, 0, 0);
    std::thread([] {
        static const char* const parts[] = {"the shader programs", "the predicted pipelines", "the noted pipelines",
                                            "the pipeline cache's save", "the FSR 4 pipelines"};
        const int64_t limit_s = stall_s > 0 ? stall_s : 300;   // (the save's lines stop after this, whatever RX_VK_PREPARE_STALL_S)
        const int save_stall_s = stall_s * 2;   // (a risky save's stop: twice the parts', above)
        const int64_t compile_stall_s = stall_s * 3;   // (a compile with a CPU at work: three times, 900 s by default)
        const int64_t long_compile_stall_s = stall_s * 12;   // (the same on Mesa's Intel driver: an hour by default)
        // (the CPU the process used over the last window, 30 s by default: half a CPU or more is a compiler at work)
        const int64_t busy_window_ms = std::clamp<int64_t>((int64_t)stall_s * 100, 1000, 30000);
        int64_t cpu_then = process_cpu_ms(), cpu_then_ms = steady_ms();
        bool cpu_busy = false;
        for (;;) {
            Sleep(1000);
            const int64_t now = steady_ms();
            if (now - cpu_then_ms >= busy_window_ms) {
                const int64_t cpu = process_cpu_ms();
                cpu_busy = cpu >= 0 && cpu_then >= 0 && (cpu - cpu_then) * 2 >= now - cpu_then_ms;
                cpu_then = cpu, cpu_then_ms = now;
                prepare_cpu_busy.store(cpu_busy, std::memory_order_relaxed);
            }
            // (whether a compile is under way, read before the progress below: a compile that ends moves the progress's time and
            // then leaves the list (vk_draw.cpp ComputeTurn), so one that ended between the two reads is in the time read here.
            // Read the other way round, a compile that ended between them left an old time and no compile under way, and a
            // healthy run was stopped at the short limit)
            const bool under_way = prepare_compiling();
            PrepareSeen at;
            {
                std::lock_guard lk(prepare_seen_mu);
                at = prepare_seen;
            }
            const char* what = at.part >= 0 && at.part < (int)std::size(parts) ? parts[at.part] : "the preparation";
            const int64_t still = (now - at.moved_ms) / 1000;
            const int faults = driver_faults();
            const bool left = prepare_left_workers();
            const bool risky = faults > 0 || left;   // (the driver may be stuck: the save too can wait for ever)
            const bool saving = at.part == 3;
            const bool compiling = !saving && cpu_busy && under_way;   // (a compile at work; one with no CPU is stuck)
            const int64_t part_stall_s = !compiling ? stall_s : prepare_long_compiles() ? long_compile_stall_s : compile_stall_s;
            // (what it waits on: after a fault in the driver, most likely the driver; else the driver or the disk, a slow one
            // reading the caches)
            const char* waiting_on = faults ? "waiting on the GPU driver, which faulted (above)"
                                     : left ? "waiting on the GPU driver, which still has pipelines it did not finish"
                                     : compiling ? "waiting on the GPU driver, which is compiling (a CPU busy)"
                                                             : "waiting on the GPU driver or the disk";
            if (faults != driver_faults_seen.exchange(faults))
                logf("vk: preparation: the GPU driver faulted %d time%s so far (above): a driver can stop responding after one, so a "
                     "stop here would be why", faults, faults == 1 ? "" : "s");
            if (stall_s > 0 && (!saving ? still >= part_stall_s : risky && still >= save_stall_s)) {
                if (!saving)
                    logf("vk: preparation: STOPPED: nothing moved for %lld s in %s (%zu of %zu): the GPU driver stopped responding%s. "
                         "The rest is built in play, when first drawn; updating the GPU driver may help", (long long)part_stall_s, what,
                         at.done, at.total, faults ? " after it faulted (above)" : "");
                else
                    logf("vk: preparation: STOPPED: %s waited %d s on the GPU driver, %s. The pipelines are made; only this "
                         "file is left out. Updating the GPU driver may help", what, save_stall_s,
                         faults ? "which faulted (above)" : "which still has pipelines it did not finish");
                if (FILE* f = fopen(skipped_path().c_str(), "wb")) fclose(f);
                prepare_end(4);
            }
            // (its own lines, at most one every quiet_s: while nothing has moved, what it waits on, whatever else the log says (the
            // pipeline steps' own lines, vk_draw.cpp prepare_progress_log, come every 10 s and repeat their count while it is
            // stuck); while the shader programs move, their count when the log has been quiet (the pipeline steps log theirs);
            // the save, below)
            static int64_t said_ms = 0;
            if (now - said_ms < quiet_s * 1000) continue;
            const bool quiet = now - last_log_ms.load(std::memory_order_relaxed) >= quiet_s * 1000;
            if (saving) {
                if (!quiet) continue;
                if (risky)
                    logf("vk: preparation: still writing %s (%lld s), %s. Stopped at %d s if it does not end", what,
                         (long long)still, waiting_on, save_stall_s);
                else if (still < limit_s)
                    logf("vk: preparation: still writing %s (%lld s): every pipeline is made, this is the disk", what,
                         (long long)still);
                else
                    continue;   // (silent from here: longshot-builder's 15 minutes with no line stop a save that never ends)
            } else if (still >= quiet_s) {
                if (stall_s > 0)
                    logf("vk: preparation: waiting: nothing in %s has finished for %lld s (%zu of %zu), %s. Stopped at %lld s if "
                         "nothing moves", what, (long long)still, at.done, at.total, waiting_on, (long long)part_stall_s);
                else
                    logf("vk: preparation: waiting: nothing in %s has finished for %lld s (%zu of %zu), %s", what,
                         (long long)still, at.done, at.total, waiting_on);
            } else if (at.part == 0 && quiet) {
                logf("vk: preparation: still working on %s: %zu of %zu", what, at.done, at.total);
            } else {
                continue;
            }
            said_ms = now;
            if (host && host->log_flush) host->log_flush();
        }
    }).detach();
}
// (claysong) The journalled run's own limit, per entry (prepare_journal.h, --prepare-entry-limit <s>): the watchdog above
// stops a run in which nothing moves and cannot say which shader the driver is stuck in, so the whole preparation was given
// up for one shader. With a journal, an entry that has been inside the driver for longer than one gets is named in the
// journal and the run ends at once with exit status 6 (prepare_journal::kExitEntryLimit), through prepare_end as the
// watchdog's stop: the supervisor (build-driver supervisor.rs) starts it again without that program. Looked at once a
// second, on a thread of its own: the watchdog's is compiled alone by its check. No journal, or no limit: nothing to do
void prepare_entry_watch() {
    const char* limit = getenv("CLAYSONG_PREPARE_ENTRY_S");
    const char* journal = getenv("CLAYSONG_PREPARE_JOURNAL");
    if (!limit || atoi(limit) <= 0 || !journal || !*journal) return;
    std::thread([] {
        for (;;) {
            Sleep(1000);
            if (prepare_journal_overdue()) prepare_end(prepare_journal::kExitEntryLimit);
        }
    }).detach();
}
/// Before the parts of a --prepare-shaders run: what one the supervisor started needs. The entry watch; and, started again
/// past a shader the run before died or hung in (--prepare-from), that run taken off the steps' crash markers before the
/// steps read them (vk_draw.cpp prepare_restart_forgive). Nothing in a game run
void prepare_supervised() {
    if (!prepare_only()) return;
    prepare_entry_watch();
    prepare_restart_forgive();
}
// (claysong) The first start after an update prepares every shader (prepare_run) and the pipelines the last sessions noted
// (precompile_run): a minute and more, before the game's first frame. They run on a thread of their own while this one, the
// renderer's start, shows the window at once with what they are doing on it, and keeps it shown and sized; on Windows it is also
// the window's thread, and handles its messages meanwhile (it would not answer otherwise). Closing the window stops them
// (mkwvk_close_asked): what was made is kept, the next start goes on from there. A start without a window
// (offscreen) prepares all of it before anything else (and a console with the count on Windows)
std::atomic<int> prep_stage{0};   // 0 the programs, 1 the pipelines the notes predict (a first start), 2 the noted pipelines
std::atomic<size_t> prep_done{0}, prep_total{0};
// (the parts' guesses before they run, and the parts that do not run: the one bar's total, PrepareBar)
std::atomic<size_t> prep_guess[3]{};
std::atomic<bool> prep_skip[3]{};
std::atomic<bool> prep_running{false}, prep_finished{false};
HANDLE prep_ended = nullptr;
#ifndef _WIN32
const MkwVkWindow* prep_window = nullptr;   // (its size)
#endif
void prep_progress(size_t done, size_t total) {
    prep_done.store(done, std::memory_order_relaxed);
    prep_total.store(total, std::memory_order_relaxed);
}
/// The window's size now (0x0: minimized, or unknown)
void window_size(uint32_t* w, uint32_t* h) {
    *w = *h = 0;
#ifdef _WIN32
    RECT r{};
    if (main_window && GetClientRect(main_window, &r)) *w = (uint32_t)(r.right - r.left), *h = (uint32_t)(r.bottom - r.top);
#else
    int width = 0, height = 0;
    if (prep_window) prep_window->drawable_size(prep_window->window, &width, &height);
    if (width > 0 && height > 0) *w = (uint32_t)width, *h = (uint32_t)height;
#endif
}
void prepare_with_screen() {
    const bool launcher = launcher_startup();
    prep_ended = CreateEventA(nullptr, TRUE, FALSE, nullptr);
    prep_running.store(true);
    std::thread worker([] {
        const bool update = prepare_is_update();   // (an update, RX_VK_PREPARE_BACKGROUND=1: what the notes name now, the rest in play)
        {
            size_t guess[3];
            prepare_guess(guess);
            for (int k = 0; k < 3; k++) prep_guess[k].store(guess[k]);
        }
        if (update) prep_skip[0].store(true), prep_skip[1].store(true);
        // (Compile shaders on Most, the default: no prediction runs, and its guess, half again the programs, is not in the total
        // while the programs are prepared. Left in, it shrank their share of the bar, and the bar jumped once they were done)
        if (!compile_all()) prep_skip[1].store(true);
        const bool prepared = !update && prepare_run(prep_progress, false);
        if (!prepared) prep_skip[0].store(true);
        // (a first start, or one after a start that did not finish them: the pipelines the notes predict, into the driver's cache)
        if ((prepared || (!update && predict_pending())) && compile_all() && !prepare_stopped()) {
            prep_done.store(0), prep_total.store(0);
            prep_stage.store(1);
            predict_run(prep_progress);
        } else {
            prep_skip[1].store(true);
        }
        if (!prepare_stopped()) {
            if (update) state_list_run();   // (the shipped list's pipelines, as a start with no screen makes them)
            prep_done.store(0), prep_total.store(0);
            prep_stage.store(2);
            precompile_run(prep_progress);
        }
        if (prepare_stopped()) pipeline_cache_save(true);   // (the driver's part built so far, for the next start)
        else if (update) prepare_background();
        prep_finished.store(true, std::memory_order_release);
        SetEvent(prep_ended);
    });
    // (the screen is drawn and presented on a thread of its own: a present can wait for as long as the window cannot be seen (FIFO
    // on Wayland, a locked screen), and that must hold neither the window's messages nor the game's start)
    using clock = std::chrono::steady_clock;
    const auto t0 = clock::now();
    static std::atomic<bool> paint_stop{false};
    HANDLE painted = CreateEventA(nullptr, TRUE, FALSE, nullptr);
    std::thread painter([t0, painted, launcher] {
        ProgressClock eta;   // (over the whole bar: its units, PrepareBar)
        PrepareBar bar;
        double next_log = 10, next_progress = 0;
        int announced_stage = -1;
        bool prepared = false;   // (this start prepares the programs: a first start after an update, two steps)
        uint32_t last_w = dev.swap_extent.width, last_h = dev.swap_extent.height;
        for (;;) {
            const bool finished = prep_finished.load(std::memory_order_acquire);
            const double secs = std::chrono::duration<double>(clock::now() - t0).count();
            const int stage = prep_stage.load();
            const size_t done = prep_done.load(std::memory_order_relaxed), total = prep_total.load(std::memory_order_relaxed);
            for (int k = 0; k < 3; k++) {
                bar.guess(k, prep_guess[k].load(std::memory_order_relaxed));
                if (prep_skip[k].load(std::memory_order_relaxed)) bar.skip(k);
            }
            if (total) bar.at(stage, done, total);
            else bar.reach(stage);
            if (finished) bar.finish();
            const double whole = bar.fraction();
            eta.note(secs, (size_t)(bar.units_done() * 100), (size_t)(bar.units_total() * 100));
            const double left = eta.left();
            if (secs >= next_log && total) {
                logf("vk: start-up: %s %zu of %zu, %.0f%% of all%s%s", stage == 2 ? "pipelines" : stage ? "predicted pipelines" : "shaders", done,
                     total, whole * 100, left >= 0 ? ", " : "", left_text(left).english().c_str());
                next_log = secs + 10;
            }
            if (launcher) {
                // No acquire or present on a hidden surface. The launcher shows this same progress.
                if (secs >= next_progress || stage != announced_stage || finished) {
                    const char* step = prep_skip[0].load() || stage ? "pipelines" : "shaders";
                    if (left >= 0 && std::isfinite(left))
                        printf("{\"v\":1,\"type\":\"startup_progress\",\"stage\":\"%s\",\"permille\":%d,\"seconds\":%.0f}\n",
                               step, (int)(whole * 1000), std::ceil(left));
                    else
                        printf("{\"v\":1,\"type\":\"startup_progress\",\"stage\":\"%s\",\"permille\":%d}\n",
                               step, (int)(whole * 1000));
                    fflush(stdout);
                    next_progress = secs + 0.25;
                    announced_stage = stage;
                }
                if (finished) break;
                Sleep(33);
                continue;
            }
            if (stage == 0 && total) prepared = true;
            StartupState st;
            st.stage = stage, st.done = done, st.total = total, st.left = left, st.secs = secs;
            st.prepared = prepared, st.finished = finished, st.stopping = prepare_stopped();
            st.saving = prepare_saving();
            st.whole = whole;
            const StartupView view = startup_view(st);
            startup_screen(&view);
            uint32_t w, h;
            window_size(&w, &h);
            if (w && h && (w != last_w || h != last_h)) {   // (resized: the window's thread leaves it to the renderer, not started yet)
                dev.swap_resize.store((uint64_t)w << 32 | h, std::memory_order_release);
                last_w = w, last_h = h;
            }
            if (w && h) present_image(nullptr, dev.swap_extent.width, dev.swap_extent.height, nullptr);
            if (finished || paint_stop.load()) break;
            Sleep(33);
        }
        if (launcher) {
            SetEvent(painted);
            return;
        }
        // (the end: a fade to black over 0.4 s, so the game's first frame comes out of black, not cut in over the screen; none
        // after a screen of under 1.5 s, a blink, or when the window is not shown (paint_stop: its presents wait))
        const double shown = std::chrono::duration<double>(clock::now() - t0).count();
        if (shown >= 1.5 && !paint_stop.load()) {
            const auto f0 = clock::now();
            for (;;) {
                const double f = std::chrono::duration<double>(clock::now() - f0).count() / 0.4;
                startup_fade_to((float)std::min(f, 1.0));
                uint32_t w, h;
                window_size(&w, &h);
                if (w && h) present_image(nullptr, dev.swap_extent.width, dev.swap_extent.height, nullptr);
                if (f >= 1 || paint_stop.load()) break;
                Sleep(8);
            }
        }
        SetEvent(painted);
    });
    // (this thread: the window's messages on Windows, until the work is done)
    for (;;) {
#ifdef _WIN32
        MSG m;
        while (PeekMessageA(&m, nullptr, 0, 0, PM_REMOVE)) {
            TranslateMessage(&m);
            DispatchMessageA(&m);
        }
#endif
        if (WaitForSingleObject(prep_ended, 33) == WAIT_OBJECT_0) break;
    }
    worker.join();
    // (the painter ends by itself once the work is finished, after its fade; it is told to stop only when it has not by then)
    if (WaitForSingleObject(painted, 1500) == WAIT_OBJECT_0) painter.join();
    else {
        paint_stop.store(true);   // (its present waits for the window to be seen: the game's own presents will, too)
        logf("vk: start-up: the window is not being shown; the game starts without waiting for it");
        painter.detach();
    }
    startup_screen(nullptr);
    prep_running.store(false);
    logf("vk: start-up: the shaders took %.1f s", std::chrono::duration<double>(clock::now() - t0).count());
}
bool started_up() {
    if (const char* e = getenv("RX_VK_START_DELAY")) Sleep((DWORD)atoi(e) * 1000);   // (diagnosis: a long start, as the first one is)
    if (!replay_start()) return false;
    driver_cache_log("at the start");
    prepare_supervised();   // (a --prepare-shaders run the Builder's supervisor started: its entry watch, the run before forgiven)
    if (prepare_only()) {
        // E4: Ensure line-buffered stdout / unbuffered stderr for live @@STEP / @@PROGRESS / @@PAUSED / @@RESUMED / @@DONE / @@ERROR.
        setvbuf(stdout, nullptr, _IOLBF, 0);
        setvbuf(stderr, nullptr, _IONBF, 0);
        g_prepare_exit_code.store(0, std::memory_order_release);
        prepare_progress_set_active(true);
        // (three parts: the programs, the pipelines the notes predict, then those they name, on one bar whose total has all three
        // from the start: PrepareBar. The fixed shares it had (70%, 20%, 10%) kept the predicted pipelines' minutes in a fifth)
        static int part;
        static PrepareBar bar;
        prepare_watchdog();
        const auto progress = [](size_t done, size_t total) {
            static int last = -1;
            prepare_moved(part, done, total);
            if (total) bar.at(part, done, total);
            prepare_progress_bar(done, total);   // (the step's count, unless it counts its own: prepare_step_begin)
            if (!total) return;
            const int at = (int)(bar.fraction() * 1000);
            if (at == last) return;
            last = at;
            printf("@@progress %.3f\n", at / 1000.0);
            fflush(stdout);
        };
        printf("@@stage shaders Preparing shaders\n");
        fflush(stdout);
        // (claysong) the steps of the whole preparation, prepare_steps.h: the seed (1) was the app's, the translation's begins with
        // reading the shader list. A step with nothing to do is begun and ended on the way to the next
        prepare_step_begin(prepare_steps::kTranslate, "scanning", "items");
        // The FSR driver may need several GB of commit before the game shader cache is loaded.
        prepare_moved(4, 0, 0);
        fsr4_prepare_shaders();
        prepare_moved(0, 0, 0);
        {
            size_t guess[3];
            prepare_guess(guess);
            for (int k = 0; k < 3; k++) bar.guess(k, guess[k]);
        }
        if (!compile_all()) bar.skip(1);   // (Most: no prediction, and no guess of it in the total while the programs run)
        part = 0;
        const bool prepared = prepare_run(progress, false, true);
        if (prepare_is_cancelled()) {
            program_cache_flush();
            g_prepare_exit_code.store(2, std::memory_order_release);
            prepare_status_set_phase("cancelled", 0, 0, 2, "", true);
            return true;
        }
        // (or the last run did not finish the prediction; Compile shaders on Most: never, compile_all)
        // An explicit All request also upgrades a folder prepared on Most. Completed All work stays skipped.
        const bool predict = compile_all() && (prepared || predict_pending() || !predicted_complete());
        if (!prepared && !bar.counted[0]) bar.skip(0);   // (an already prepared seed can still import pipeline states)
        // (no prediction: its part of the bar goes. On Most after a preparation too: left in, the step to the noted pipelines
        // counted it done at its guess, and the bar jumped by the prediction's share, about half of it)
        if (!predict) bar.skip(1);
        part = 1;
        prepare_moved(1, 0, 0);
        if (predict && !prepare_stopped()) {
            prepare_step_begin(prepare_steps::kPipelines, "predicting", "pipelines");
            predict_run(progress);
        }
        if (prepare_is_cancelled()) {
            program_cache_flush();
            g_prepare_exit_code.store(2, std::memory_order_release);
            prepare_status_set_phase("cancelled", 0, 0, 2, "", true);
            return true;
        }
        part = 2;
        prepare_moved(2, 0, 0);
        bar.reach(2);
        if (!prepare_stopped()) {
            prepare_step_begin(prepare_steps::kPipelines, "precompiling", "pipelines");
            precompile_run(progress);
        }
        if (prepare_is_cancelled()) {
            program_cache_flush();
            g_prepare_exit_code.store(2, std::memory_order_release);
            prepare_status_set_phase("cancelled", 0, 0, 2, "", true);
            return true;
        }
        prepare_step_begin(prepare_steps::kFinish, "finalizing", "items", 4);
        prepare_moved(3, 0, 0);   // (the pipeline cache written out: the watchdog reports it, and stops it only when risky)
#ifndef __ANDROID__
        // E4: On Android, play sets RX_VK_PCACHE_LOAD=0 and uses Mesa's disk cache only; skip unused VkPipelineCache.
        pipeline_cache_save(true);
#endif
        prepare_progress_tick("finalizing", 1, 4, "items", true);
        program_cache_flush();
        prepare_progress_tick("finalizing", 2, 4, "items", true);
        program_cache_publish();   // (the next game folder begins from it: vk_progcache.cpp seed_path)
        prepare_progress_tick("finalizing", 3, 4, "items", true);
        // E3: Only after a successful prepare (rc == 0), prune older programs-<other_key>.bin/.idx files.
        program_cache_prune_stale();
        remove(skipped_path().c_str());
        prepare_progress_tick("finalizing", 4, 4, "items", true);
        g_prepare_exit_code.store(0, std::memory_order_release);
        prepare_status_set_phase("done", 1, 1, 0, "", true);
        if (prepare_left_workers() || driver_faults() > 0) {   // (exit() would unload a driver that may still hold workers)
            logf("vk: preparation: done; the run ends at once (%s)",
                 prepare_left_workers() ? "pipelines left in the driver" : "the driver faulted");
            prepare_end(0);
        }
        return true;
    }
    if (FILE* f = fopen(skipped_path().c_str(), "rb")) {
        fclose(f);
        logf("vk: the shaders' preparation was skipped at the build: left to when each is first drawn");
        return true;
    }
    if (precompile_wanted()) {   // (a release build, before the game: nothing to build during play)
        if (!dev.offscreen) {
            prepare_with_screen();
            return true;
        }
        // (a console while it lasts: there is no window yet, and a long wait with nothing on screen looks like a hang)
        static HANDLE console = nullptr;
        const auto progress = [](size_t done, size_t total) {
            static bool tried = false;
            if (!total) return;
            if (!tried) {
                tried = true;
                if (AllocConsole()) {
#ifdef _WIN32
                    // This console is ours. Selection must not block preparation's progress writes.
                    const HANDLE input = CreateFileA("CONIN$", GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                                                     nullptr, OPEN_EXISTING, 0, nullptr);
                    if (input != INVALID_HANDLE_VALUE) {
                        DWORD mode;
                        if (GetConsoleMode(input, &mode))
                            SetConsoleMode(input, (mode & ~ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS);
                        CloseHandle(input);
                    }
#endif
                    SetConsoleTitleA("Claysong");
                    console = CreateFileA("CONOUT$", GENERIC_WRITE, FILE_SHARE_WRITE, nullptr, OPEN_EXISTING, 0, nullptr);
                    if (console == INVALID_HANDLE_VALUE) console = nullptr;
                }
            }
            {   // (in the log too, every 10 s: a run with no window has nothing else to show it)
                static DWORD next_log = 0;
                const DWORD now = GetTickCount();
                if (!next_log) next_log = now + 10000;
                if ((int32_t)(now - next_log) >= 0) {
                    logf("vk: start-up: %zu of %zu", done, total);
                    next_log = now + 10000;
                }
            }
            if (!console) return;
            char line[80];
            const int n = snprintf(line, sizeof line, "%cPreparing shaders: %zu of %zu (%zu%%)   ", 13, done, total, done * 100 / total);
            DWORD wrote = 0;
            WriteFile(console, line, (DWORD)n, &wrote, nullptr);
        };
        const bool update = prepare_is_update();   // (an update: what the notes name now, the rest in play)
        if (!update && (prepare_run(progress, false) || predict_pending()) && compile_all()) predict_run(progress);
        if (update) state_list_run();
        precompile_run(progress);
        if (update) prepare_background();
        if (console) CloseHandle(console), console = nullptr, FreeConsole();
    }
    return true;
}
// (the window's surface made: the presents' own queue kept where its family can present to it, create_device)
static void choose_present_queue() {
    dev.present_queue_supported = false;
    if (!dev.present_queue) return;
    VkBool32 ok = VK_FALSE;
    if (vkGetPhysicalDeviceSurfaceSupportKHR(dev.physical, dev.present_family, dev.surface, &ok) != VK_SUCCESS || !ok) {
        logf("vk: queue family %u cannot present to the window: presents on the replay's queue", dev.present_family);
        return;
    }
    dev.present_queue_supported = true;
    logf("vk: presents on a queue of their own, of %s family %u%s",
         dev.present_family == dev.queue_family ? "graphics" : "compute", dev.present_family,
         dev.present_family == dev.queue_family ? " (queue 1, RX_VK_PRESENT_QUEUE2)"
                                              : " (the Debug tab's Present queue row)");
}

bool open_window_surface(bool log_failure) {
    VkSurfaceKHR surface = VK_NULL_HANDLE;
#ifdef _WIN32
    VkWin32SurfaceCreateInfoKHR si{VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR};
    si.hinstance = GetModuleHandleA(nullptr);
    si.hwnd = main_window;
    if (!IsWindow(main_window) || vkCreateWin32SurfaceKHR(dev.instance, &si, nullptr, &surface) != VK_SUCCESS) return false;
#else
    const MkwVkWindow* w = prep_window;
    if (!w || !w->create_surface(w->window, (void*)dev.instance, (void*)&surface)) {
        if (log_failure)
            logf("vk: SDL_Vulkan_CreateSurface failed; check SDL_VIDEODRIVER and the Vulkan window-system extensions");
        return false;
    }
#endif
    VkBool32 ok = VK_FALSE;
    const VkResult result = vkGetPhysicalDeviceSurfaceSupportKHR(dev.physical, dev.queue_family, surface, &ok);
    if (result != VK_SUCCESS || !ok) {
        if (log_failure) logf("vk: queue-family present support failed (VkResult %d, supported %u)", (int)result, ok);
        vkDestroySurfaceKHR(dev.instance, surface, nullptr);
        return false;
    }
    dev.surface = surface;
    choose_present_queue();
    return true;
}

/// (claysong) What this PC reports about itself, for the Quality preset Auto (this PC) (auto_settings.h, vk_menu.cpp
/// menu_auto_for_gpu): once, when the window is known (its screen's size and refresh), the card already chosen
void auto_profile() {
    static bool done;
    if (done) return;
    done = true;
    ::auto_settings::Hardware hw;
    const VkPhysicalDeviceProperties& p = dev.props;
    hw.vendor = p.vendorID == 0x10de ? ::auto_settings::NVIDIA : p.vendorID == 0x1002 ? ::auto_settings::AMD
              : p.vendorID == 0x8086 ? ::auto_settings::INTEL : ::auto_settings::OTHER;
    hw.integrated = p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU;
    for (uint32_t i = 0; i < dev.memory.memoryHeapCount; i++)
        if (dev.memory.memoryHeaps[i].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT)
            hw.vram_mb = std::max<uint32_t>(hw.vram_mb, (uint32_t)(test_vram_bytes(dev.memory.memoryHeaps[i].size) >> 20));
    hw.mesh_native = dev.mesh_capable;   // (the card's, not this run's mode: Linux AMD's Automatic is Compute)
    hw.mesh_as_compute = dev.mesh_capable && !dev.mesh_shader;
    hw.rtx = hw.vendor == ::auto_settings::NVIDIA && strstr(p.deviceName, "RTX");
    hw.rdna4 = is_rdna4(p.vendorID, p.deviceID, p.deviceName);
    // (the Steam Deck's APU, LCD and OLED, or Steam's flag on an integrated GPU: Steam sets SteamDeck=1 wherever it runs as on a
    // Deck, Gaming Mode sessions on desktops with a discrete card too, which are no handheld)
    const char* deck = getenv("SteamDeck");
    hw.handheld = (deck && atoi(deck) == 1 && hw.integrated) || strstr(p.deviceName, "Custom GPU 0405") ||
                  strstr(p.deviceName, "Custom GPU 0932");
    hw.dlss_built = dlss_built();
    hw.fsr4_built = fsr4_built();
    hw.xess_ready = xess_library_loaded();
    hw.threads = (int)std::thread::hardware_concurrency();
#ifdef _WIN32
    MEMORYSTATUSEX m{};
    m.dwLength = sizeof m;
    if (GlobalMemoryStatusEx(&m)) hw.ram_mb = (uint32_t)(m.ullTotalPhys >> 20);
    MONITORINFOEXW mi{};
    mi.cbSize = sizeof mi;
    DEVMODEW dm{};
    dm.dmSize = sizeof dm;
    // (no window, the Builder's shader preparation and a headless start: the primary monitor, MonitorFromWindow(NULL, ...).
    // A 0x0 screen makes a fingerprint no options file has, so such a run would choose Auto again for no screen and write it
    // over the player's settings)
    if (GetMonitorInfoW(MonitorFromWindow(main_window, MONITOR_DEFAULTTOPRIMARY), &mi) &&
        EnumDisplaySettingsW(mi.szDevice, ENUM_CURRENT_SETTINGS, &dm)) {
        hw.screen_w = (int)dm.dmPelsWidth, hw.screen_h = (int)dm.dmPelsHeight;
        if (!main_window && dm.dmDisplayFrequency > 1) hw.refresh_hz = (int)dm.dmDisplayFrequency;   // (as display_refresh_mhz)
    }
#else
    const long pages = sysconf(_SC_PHYS_PAGES), page = sysconf(_SC_PAGE_SIZE);
    if (pages > 0 && page > 0) hw.ram_mb = (uint32_t)(((uint64_t)pages * (uint64_t)page) >> 20);
    const MkwVkWindow* w = (const MkwVkWindow*)main_window;
    if (w && w->version >= 3 && w->desktop_size) w->desktop_size(w->window, &hw.screen_w, &hw.screen_h);
#endif
    if (main_window || !hw.refresh_hz) hw.refresh_hz = (display_refresh_mhz() + 500) / 1000;
    menu_auto_for_gpu(p, hw);
}

int start(void* hwnd) {
    main_window = (HWND)hwnd;
    {   // (which switches the run has set, and any RX_ name set that is none: switches.h)
#ifdef _WIN32
        const char* const* env = _environ;
#else
        const char* const* env = environ;
#endif
        switches::report(env, [](const char* line) { logf("%s", line); });
    }
    {   // (the app's settings as applied, one short line each: the app's settings check reads them)
        say_setting_flag(LF_PHONE_SHADOW_HALFRATE);
        say_setting_flag(LF_ANISO_OVERRIDE);
        say_setting_flag(LF_TEX_LOD_BIAS_CENTI);
        if (const char* e = getenv("RX_VK_SHARPNESS"); e && *e)   // (the app's, as every SGSR1 pass takes it)
            logf("vk: upscaler: SGSR sharpness %.2f (SGSR1 edge sharpness %.2f)", std::atof(e), sgsr_edge_sharpness());
        say_setting_flag(LF_PERF_HUD);
        say_setting_flag(LF_PRESET_NON_EXACT);
    }
    auto_profile();   // (the Quality preset Auto (this PC): before the game first asks its mode, which reads the options)
    headset::start();   // (claysong: before the window's swapchain, which follows it: V-Sync Auto, Frame generation)
    if (!hwnd) {   // (HOS_HEADLESS: no window; the frames are rendered all the same, RX_VK_SHOTS writes them out)
        dev.offscreen = true;
        dev.swap_extent = {1920, 1080};
        dev.swap_format = VK_FORMAT_R8G8B8A8_UNORM;
        logf("vk: no window: presents render offscreen (%ux%u)", dev.swap_extent.width, dev.swap_extent.height);
        if (!started_up()) return 0;
        pipeline_cache_play();   // (play begins: what is made from now on goes into the play files)
        return 1;
    }
#ifdef _WIN32
    if (!open_window_surface(true)) return 0;
    RECT r{};
    GetClientRect((HWND)hwnd, &r);
    {
        // (claysong) the same guard as the SDL path below: hos_win runs the renderer on its own
        // thread, so the window's close (display.c, main thread) can be asked while the initial
        // chain is being made. The close takes present_image_mu through its retire; take it here
        // and check its flag -- a window already closing gets no chain.
        std::lock_guard pi(present_image_mu);
        if (dev.closing.load(std::memory_order_acquire)) return 0;
        if (!create_swapchain((uint32_t)(r.right - r.left), (uint32_t)(r.bottom - r.top))) return 0;
    }
#else
    const MkwVkWindow* w = (const MkwVkWindow*)hwnd;
    prep_window = w;
    if (w->version < 1 || w->version > MKWVK_WINDOW_VERSION) {   // (1: no refresh_mhz)
        logf("vk: unsupported SDL window bridge version %u (expected %u)", w->version, MKWVK_WINDOW_VERSION);
        return 0;
    }
    if (!open_window_surface(true)) return 0;
    int width = 0, height = 0;
    w->drawable_size(w->window, &width, &height);
    if (width <= 0 || height <= 0) {
        logf("vk: SDL returned zero drawable size %dx%d", width, height);
        return 0;
    }
    {
        // (claysong) the close (mkwvk_close_asked) can be asked while the renderer is still coming
        // up: SDL runs it on the window's thread. present_image's guard covers presents, but the
        // initial chain is made here, outside any present -- so take the same lock the close takes
        // and check its flag, the same order present_image uses (present_image_mu, then present_mu
        // inside). A window already closing gets no chain: the host ends the process next either way.
        std::lock_guard pi(present_image_mu);
        if (dev.closing.load(std::memory_order_acquire)) return 0;
        if (!create_swapchain((uint32_t)width, (uint32_t)height)) {
            logf("vk: swapchain creation failed for drawable %dx%d", width, height);
            return 0;
        }
    }
#endif
    if (!started_up()) {
        logf("vk: renderer startup failed after window and swapchain initialization");
        return 0;
    }
    pipeline_cache_play();   // (play begins: what is made from now on goes into the play files)
    return 1;
}

// (the window's thread: only noted. The swapchain is remade by whoever presents next, in present_image: made here, it went from under a
// frame between its acquire and its submit, and the frame's commands named images of the swapchain just destroyed: a lost device)
void resize(int width, int height) {
    if (dev.offscreen || width <= 0 || height <= 0) return;
    dev.swap_resize.store((uint64_t)(uint32_t)width << 32 | (uint32_t)height, std::memory_order_release);
}

const char* describe() {
    static std::string d;
    d = std::string(dev.props.deviceName) + " (Vulkan, native)";
    return d.c_str();
}

MkwVkRenderer table;

} // namespace
/// (claysong) The shaders are being prepared (the start-up screen): the performance summary's "map" then (perf_report.cpp)
bool shaders_preparing() { return prep_running.load(std::memory_order_relaxed); }
/// (vk_internal.h: the driver compile that ended, for the watchdog above)
void prepare_compiled() { prepare_compiled_seen(); }
/// (vk_internal.h: the CPU at work, as the watchdog above last saw it; false where no watchdog runs, a game start)
bool prepare_compiler_busy() { return prepare_cpu_busy.load(std::memory_order_relaxed); }
int prepare_exit_code() { return g_prepare_exit_code.load(std::memory_order_acquire); }
/// One of the app's settings that is a live flag, said in the log as applied (at the start and when rx_vk_live_set
/// changes it): far shadows, anisotropy, texture LOD bias, perf HUD. Others: nothing.
void say_setting_flag(int i) {
    const int v = live_flag((LiveFlag)i);
    if (i == LF_PHONE_SHADOW_HALFRATE) logf("vk: far shadows every %d frames", v >= 2 ? v : 1);
    else if (i == LF_ANISO_OVERRIDE) logf("vk: anisotropy override %d", v);
    else if (i == LF_TEX_LOD_BIAS_CENTI) logf("vk: texture LOD bias %d", v);
    else if (i == LF_PERF_HUD)
        logf("vk: perf HUD level %d (%s)", v, v == 0 ? "off" : v == 1 ? "frame rate and timings" : "full");
    else if (i == LF_PRESET_NON_EXACT)
        logf("vk: preset %s (RX_VK_PRESET_NON_EXACT=%d); lossy switches: RX_VK_PHONE_MESH_SHADOW_SKIP=%d RX_VK_P2_CUBE_DIRTY=%d "
             "RX_VK_P2_OCC_SKIP=%d RX_VK_P2_OCC_GROUP=%d RX_VK_P2_OCC_MIN=%d RX_VK_P2_GAME_AA=%d", v ? "optimized-lossy" : "exact", v,
             live_flag(LF_PHONE_MESH_SHADOW_SKIP), live_flag(LF_P2_CUBE_DIRTY), live_flag(LF_P2_OCC_SKIP), live_flag(LF_P2_OCC_GROUP),
             live_flag(LF_P2_OCC_MIN), live_flag(LF_P2_GAME_AA));
}
} // namespace mkwvk

// (claysong) The window is being closed (host/display.c, host/posix/display_sdl.c, before they end the process), or the game quit
// (the Insert menu's Quit and Restart now, host/control.c's quit, which end it the same way). First the files that count the
// starts that crashed in a step are put back as this start found them (crash_markers.h): a quit is not a crash. Then, while the
// shaders are prepared, their workers are stopped and what they made is kept (10 s at most: a driver can take longer on one
// pipeline). Looked up by name, so an executable and a back end of different versions still close
// (claysong) With NVIDIA Streamline's loader as the renderer's (vk_dlssg.cpp), Streamline is shut down instead of the
// swapchain's retire below: it holds the presents and the queue until the process ends (dlssg_shutdown).
extern "C"
#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
void mkwvk_close_asked(void) {
    using namespace mkwvk;
    // (before anything that takes time: the caches' saves below and the 10 s for the workers, with the window not answering. A
    // player who quits again then ends the process (Force Quit, End task), and so does the system at a log-out: that end comes
    // after a quit, and must not count as a crash either)
    crash_markers::close();
    programs_census_log("close");
    perf_report_final(-1);    // (the performance summary's last: ExitProcess is _exit on Linux, so no atexit runs there)
    descriptor_arrays_log("close");   // (the indexed descriptor arrays of the programs translated or read: vk_programs.cpp)
    module_ids_flush();
    page_table_census_log("close");   // (the guest pools the page table cannot reach: how many came, vk_memory.cpp)
    page_table_check_close();         // (RX_VK_GP_TABLE: its bindings covered, and with =2 the loads checked, vk_draw.cpp)
    texture_btree_fast_close();       // (RX_VK_TEX_BTREE_GET_FAST=check: parity summary, vk_texture.cpp)
    part_adaptive_close();            // (RX_VK_PART_ADAPTIVE=check summary, vk_replay.cpp)
    cpu_words_fast_close();           // (RX_VK_WB_CPU_WORDS_FAST: =check summary if any checks ran, vk_memory.cpp)
    pipe_fast_close();                // (RX_VK_PIPE_FAST: pipeline L1 cache summary and check counts, vk_draw.cpp)
    present_probe_close();            // (RX_VK_PRESENT_PROBE: its lines queued written, its file flushed and closed, vk_replay.cpp)
    import_stats_log("close");        // (guest-memory imports made, refused by the driver, held after a refusal: vk_memory.cpp)
    fsr4_close();             // (AMD FSR 4's tuned layers: their background builds stopped first, what they made then saved below)
    pipeline_cache_close();   // (in play: the pipelines made since the last save, kept for the next start)
    if (prep_running.load() && !prepare_stopped()) {
        logf("vk: the window was closed while the shaders were prepared: stopping, what is done is kept");
        prepare_stop();
        if (WaitForSingleObject(prep_ended, 10000) != WAIT_OBJECT_0) logf("vk: the preparation did not stop within 10 s: closing anyway");
    }
    dlss_nr_close();   // (DLSS 5: made no more, let go once its frames are done on the GPU, while frames still come, vk_dlss.cpp)
    dlss_fg_close();   // (NVIDIA DLSS Frame Generation through NGX: its feature let go before the process exits, vk_dlss.cpp)
    headset::close();   // (claysong: the headset's session ended, its thread joined)
    if (dlssg_shutdown()) return;   // (Streamline: its own shutdown, which keeps the present and queue locks to the end)
    // (claysong) let go of the window's swapchain and everything it pins while the process is still here. The compositor
    // (gamescope on the Deck, any Wayland/X server) reprograms the display right as the window goes away, and on the Deck an
    // atomic commit there failed with ENOMEM after a long run had this process holding most of the system's memory: the
    // commit's own allocation failed, the modeset failed, and the player saw the emulator's last frames as garbage over the
    // Game Mode UI until the display was rebuilt by a mode switch. Freeing the swapchain's images (the VRAM they hold) and
    // idling the device before we exit is that headroom. Deliberate, not a crash path: dev.closing above tells every
    // presenter not to make a chain again; the lost-surface path stays for when the compositor itself dies. The presenter
    // thread is drained first and present_image_mu is held through the retire (the same lock order present_image itself
    // uses: present_image_mu, then present_mu), so no present is mid-acquire on an image being destroyed.
    dev.closing.store(true, std::memory_order_release);
    // (claysong) a present can hold this mutex for as long as its fences run (the lost-window
    // acquire waits UINT64_MAX under it): the close must not hang behind one and stop the window
    // from closing at all. Take the mutex with a few seconds of patience; no mutex, or a presenter
    // thread that does not land its hand-offed present, leaves the chain to the process exit --
    // which is exactly what happened before this block existed -- rather than destroy under a
    // present that is still running (present_commit's swapchain check guards the stale one, not
    // one mid-flight).
    const auto give_up_at = std::chrono::steady_clock::now() + std::chrono::seconds(5);   // (one patience budget for both locks)
    std::unique_lock pi(present_image_mu, std::try_to_lock);   // (vk_replay.cpp: every present, direct and frame generated, is under this)
    for (int waited = 0; !pi.owns_lock() && waited < 5000; waited += 50) {
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        std::unique_lock attempt(present_image_mu, std::try_to_lock);
        if (attempt.owns_lock()) pi = std::move(attempt);
    }
    if (!pi.owns_lock() || !present_thread_drain()) {
        logf("vk: the window is closing with a present still running: the swapchain goes with the process, as it always did");
        return;
    }
    // (claysong) and the queue's lock on the same patience: queue_flush holds dev.present_mu across
    // vkQueueSubmit2 (vk_replay.cpp), so a submit the driver stalled leaves the image mutex free and the
    // presenter idle: both checks above pass and an unbounded wait here would hold the window thread
    // open instead of letting the window close. No lock: the chain goes with the process, as the two
    // checks above already do (the DLSS close waits for this same mutex the same way).
    std::unique_lock qk(dev.present_mu, std::defer_lock);
    while (!qk.try_lock() && std::chrono::steady_clock::now() < give_up_at) {
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    if (!qk.owns_lock()) {
        logf("vk: the window is closing with the queue busy: the swapchain goes with the process, as it always did");
        return;
    }
    if (dev.device && present_probe_has_resources() && device_idle_for_probe_locked()) present_probe_retire();
    const bool had = dev.swapchain != VK_NULL_HANDLE;   // (a window that never presented: nothing was ever made)
    retire_swapchain();   // (device_wait_idle_locked, the rendered semaphores, the chain: vk_main.cpp above)
    c3_spec_shutdown();
    occ_mdi_shutdown();
    w83_hot_mod_ring_flush();
    if (had) logf("vk: the window is closing: the swapchain is let go with its images (what the compositor needs back for its final frames)");
}

static MkwVkHost host_storage;

static const MkwVkRenderer* init_body(const MkwVkHost* h);
extern "C"
#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
const MkwVkRenderer* mkwvk_init(const MkwVkHost* h) {
    try {
        return init_body(h);
    } catch (const std::exception& e) {
        mkwvk::cxx_escape::escaped("mkwvk_init", e);   // (said, then the game stops; before the hooks are set, on stderr)
    }
}
/// mkwvk_init's work, behind its catch
static const MkwVkRenderer* init_body(const MkwVkHost* h) {
    using namespace mkwvk;
    if (!h) return nullptr;
    // (the host and the renderer are built together: one version, never another's)
    if (h->version != MKWVK_API_VERSION) {
        std::fprintf(stderr, "vk: host version mismatch: host has %u, expected %u\n", h->version, MKWVK_API_VERSION);
        return nullptr;
    }
    host_storage = *h;
    host = &host_storage;
    cs_sym_hook = host->host_symbol;   // (version 91: the host's functions by name; dlsym across the libraries fails on Android)
    live_flags_init();
    i18n::played_language = host->game_language;   // (the language the game plays in, as the host chose it)
    std::set_new_handler(new_refused);   // (a refused C++ allocation waits, then says out of memory)
    // (a C++ exception out of the renderer: said with its type and what(), then out of memory or the FATAL line: cxx_escape.h)
    cxx_escape::g_hooks.log = [](const char* line) { logf("%s", line); };
    cxx_escape::g_hooks.out_of_memory = [](const char* what) {
        if (host && host->out_of_memory) host->out_of_memory(what);   // (does not return)
    };
    cxx_escape::g_hooks.fatal = fatal_end;   // (vk_replay.cpp's replay_fatal: the crash window reads its "vk: FATAL:")
    // (#2434: the settings before anything reads them. Once: load_global's dlssg_load and create_device ask settings_start();
    // before menu_init, its start pass reads the same snapshots)
    if (host->game_settings && host->game_settings_at_start)
        (void)menu_settings_apply(host->game_settings(), host->game_settings_at_start());
    if (!load_global()) {
#ifdef _WIN32
        logf("vk: load_global failed (Vulkan loader library or vkCreateInstance missing)");
#else   // (linux: why libvulkan.so.1 did not load, kept by LoadLibraryA, which read the one message; "" if it loaded)
        const char* why = hos_load_error();
        logf("vk: load_global failed (Vulkan loader library or vkCreateInstance missing)%s%s", *why ? ": " : "", why);
#endif
        return nullptr;
    }
    if (!create_instance()) {
        logf("vk: create_instance failed");
        return nullptr;
    }
    if (!pick_device()) {
        logf("vk: pick_device failed");
        return nullptr;
    }
    if (!create_device()) {
        logf("vk: create_device failed");
        return nullptr;
    }
    if (mem_new_reclaim_on()) {
        register_new_reclaim([](int level) {
            return reaper_request_emergency_reclaim(level, kNewTryMs);
        });
    }
    logf("vk: %s, Vulkan %u.%u, driver %#x; mesh shaders %s, host memory import %s, pipeline libraries %s, "
         "maintenance5 %s",
         dev.props.deviceName, VK_VERSION_MAJOR(dev.props.apiVersion), VK_VERSION_MINOR(dev.props.apiVersion),
         dev.props.driverVersion, mesh_note, dev.external_memory_host ? "yes" : "no",
         dev.graphics_pipeline_library ? "yes" : "no", dev.maintenance5 ? "yes" : "no");
    logf("vk: driver: %s", driver_text().c_str());   // (the builders' Save my pipeline list reads it: longshot-builder share)
    // (what this PC is, what it gets for it, and which of those a switch set: device_policy.h)
    device_policy_log(dev.policy, dev.facts, [](const char* line) { logf("%s", line); });
    // (the crash report's facts, as the bug report words them: builder/crates/crash/src/facts.rs reads the last of each)
    logf("report: gpu %s", device_report_text().c_str());
    logf("report: cpu %s", mkwvk::bug_report::cpu_text().c_str());
    logf("report: os %s", mkwvk::bug_report::os_text().c_str());
    if (!dev.mesh_shader && !dev.mesh_fallback) {
        // (the game draws its foliage, grass and many effects with mesh shaders: without them those draws are left out and the
        // picture is broken ("static"-like scenes). Said once, on its own thread, and the game goes on.)
        // (a GPU with no buffer device addresses has no fallback to run either)
        logf("vk: this GPU has no mesh shaders: the game's foliage, grass and many effects cannot be drawn");
#ifdef _WIN32
        std::thread([name = std::string(dev.props.deviceName)] {
            const std::string text = "Your graphics card (" + name + ") or its driver has no mesh shader support, which the game "
                "uses for foliage, grass and many effects, so parts of the picture will be missing or broken.\n\nClaysong needs a GPU "
                "with mesh shaders: NVIDIA GeForce RTX 20 series or newer, AMD Radeon RX 6000 series or newer, or Intel Arc. If your "
                "card is one of those, update its driver.";
            MessageBoxA(nullptr, text.c_str(), "Claysong: graphics card", MB_OK | MB_ICONWARNING | MB_TOPMOST);
        }).detach();
#endif
    }
    table.version = h->version;
    table.start = start;
    table.resize = resize;
    table.describe = describe;
    fill_replay_table(table);
    guard_renderer(table);   // (each function's exceptions said and stopped on, not left to the host's C: renderer_guard.h)
    return &table;
}

namespace mkwvk {
HWND app_window() { return main_window; }   // (claysong: the Insert menu's Fullscreen row)

/// (claysong) The refresh rate of the display the window is on, in mHz; 0 when not known (frame generation's Auto). Asked
/// again once a second at most: the window may move to another display, and Windows' answer costs a few system calls
int display_refresh_mhz() {
    static std::atomic<int> cached{0};
    static std::atomic<int64_t> asked_at{0};
    const int64_t now = std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count();
    const int64_t last = asked_at.load(std::memory_order_relaxed);
    if (last && now - last < 1000) return cached.load(std::memory_order_relaxed);
    asked_at.store(now, std::memory_order_relaxed);
    int mhz = 0;
#ifdef _WIN32
    MONITORINFOEXW mi{};
    mi.cbSize = sizeof mi;
    DEVMODEW dm{};
    dm.dmSize = sizeof dm;
    if (main_window && GetMonitorInfoW(MonitorFromWindow(main_window, MONITOR_DEFAULTTONEAREST), &mi) &&
        EnumDisplaySettingsW(mi.szDevice, ENUM_CURRENT_SETTINGS, &dm) && dm.dmDisplayFrequency > 1)   // (0 and 1: the default)
        // (whole Hz: a 59.94 Hz mode often says 59, and Auto would then make a frame too few a second. One under a
        // multiple of 6 (24, 30, 60, 120, 144, 240 Hz) is taken as that rate's /1.001)
        mhz = (dm.dmDisplayFrequency + 1) % 6 == 0 ? (int)((dm.dmDisplayFrequency + 1) * 1000000ull / 1001)
                                                    : (int)dm.dmDisplayFrequency * 1000;
#else
    const MkwVkWindow* w = (const MkwVkWindow*)main_window;
    if (w && w->version >= 2 && w->refresh_mhz) mhz = w->refresh_mhz(w->window);
#endif
    cached.store(mhz, std::memory_order_relaxed);
    return mhz;
}
} // namespace mkwvk

extern "C" {
#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
void rx_vk_get_driver_build_id(char* out, size_t cap) {
    mkwvk::ensure_device_props_probed();
    mkwvk::prepare_get_driver_build_id(out, cap);
}

#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
void rx_vk_get_engine_build_id(char* out, size_t cap) {
    mkwvk::prepare_get_engine_build_id(out, cap);
}

#ifdef _WIN32
__declspec(dllexport)
#else
__attribute__((visibility("default")))
#endif
int rx_vk_prepare_exit_code(void) {
    return mkwvk::prepare_exit_code();
}
}
