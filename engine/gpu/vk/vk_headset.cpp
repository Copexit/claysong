// (claysong) The headset (vk_headset.h, docs/dev/reference/headset.md): the OpenXR loader and the runtime's session on the
// renderer's device, and the thread that runs it. The game's picture is shown on a screen set in the room: the newest one the GPU
// has done (vk_headset_picture.cpp) copied into the screen's swapchain when it is another than the one there, and a frame ended
// each time the runtime asks for one, whatever the game's own rate.
//
// The loader (Khronos' openxr_loader, third_party/openxr) is opened by name at run time, so a PC without one runs as before.
// The session is on the replay's own queue: the runtime may use it inside the calls held() makes (XR_KHR_vulkan_enable), each
// under dev.present_mu as the replay's submits are and none of them with a wait inside (vk_headset_picture.h queue_hold).
#include "vk_headset.h"
#include "menu/settings_apply.h"   // (settings_start: the Headset row as the run started)

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <future>
#include <mutex>
#include <string>
#include <thread>
#ifndef _WIN32
#include <dlfcn.h>
#endif

#include "headset_rules.h"
#include "claysong_env.h"
#include "vk_headset_picture.h"
#include "vk_internal.h"
#include "vk_paths.h"

#define XR_NO_PROTOTYPES   // (each function is asked of the runtime: XR_CALLS)
#define XR_USE_GRAPHICS_API_VULKAN
#include "../../third_party/openxr/include/openxr/openxr_platform.h"

namespace mkwvk {

VkFormat unorm_of(VkFormat f);   // (vk_main.cpp)

namespace headset {

std::atomic<bool> on_flag{false};

namespace {
namespace rules = headset_rules;

// (the row is on and the runtime answered: from instance_extensions until a step of the start fails or the headset is over)
std::atomic<bool> wanted{false};

// (start and close, one at a time: the renderer's start and the game's close are on threads of their own, and a window can
// close while the start makes the session. Once close is asked no thread is started; the thread is there once it is made)
std::mutex life;
bool close_asked = false;   // (under life)
// (under life; never destroyed, as the State: an exit that skips the close, which Windows ends with the renderer's static
// destructors, would find it joinable, and a joinable std::thread's destructor calls std::terminate)
std::thread& worker = *new std::thread;

#define XR_CALLS(X)                                                                                                         \
    X(xrDestroyInstance) X(xrGetInstanceProperties) X(xrGetSystem) X(xrGetSystemProperties) X(xrPollEvent)                  \
    X(xrGetVulkanInstanceExtensionsKHR) X(xrGetVulkanDeviceExtensionsKHR) X(xrGetVulkanGraphicsDeviceKHR)                   \
    X(xrGetVulkanGraphicsRequirementsKHR) X(xrGetViewConfigurationProperties) X(xrEnumerateViewConfigurationViews)          \
    X(xrEnumerateEnvironmentBlendModes) X(xrCreateSession) X(xrDestroySession) X(xrBeginSession) X(xrEndSession)            \
    X(xrRequestExitSession) X(xrCreateReferenceSpace) X(xrLocateSpace) X(xrLocateViews) X(xrEnumerateSwapchainFormats)      \
    X(xrCreateSwapchain) X(xrDestroySwapchain) X(xrEnumerateSwapchainImages) X(xrAcquireSwapchainImage)                     \
    X(xrWaitSwapchainImage) X(xrReleaseSwapchainImage) X(xrWaitFrame) X(xrBeginFrame) X(xrEndFrame)
#define XR_POINTER(f) PFN_##f f = nullptr;
XR_CALLS(XR_POINTER)
#undef XR_POINTER

constexpr XrViewConfigurationType kViews = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
constexpr auto kEndWait = std::chrono::seconds(1);     // (how long the runtime has to stop a session the game's close ended)
constexpr auto kCloseWait = std::chrono::seconds(2);   // (how long the game's close waits for the headset's thread)

struct Screen {
    XrSwapchain chain = XR_NULL_HANDLE;
    uint32_t w = 0, h = 0;
    std::vector<VkImage> images;
};

struct State {
    XrInstance instance = XR_NULL_HANDLE;
    XrSystemId system = XR_NULL_SYSTEM_ID;
    XrSession session = XR_NULL_HANDLE;
    XrSpace room = XR_NULL_HANDLE, head = XR_NULL_HANDLE;
    XrEnvironmentBlendMode blend = XR_ENVIRONMENT_BLEND_MODE_OPAQUE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    std::vector<std::string> instance_exts, device_exts;   // (kept: the renderer's lists hold their pointers)
    std::promise<void> ended;
    std::atomic<bool> closing{false};
    // the headset thread's
    bool running = false, over = false, said_eyes = false;   // (running: the session is begun; over: the thread ends)
    bool in_flight = false;      // (a copy submitted that its fence has not been seen to finish)
    VkCommandPool pool = VK_NULL_HANDLE;
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;
    Screen screen;
    uint64_t shown = 0;          // (the picture in the screen's swapchain: Picture::value)
    bool placing = true;         // (the screen is set in front of the head at the next frame shown)
    XrTime place_at = 0;         // (and again from then on: the runtime's recenter; 0 none)
    rules::Pose place{{}, {0, 0, -rules::kScreenMetres}};
};
State& st() {
    static State& s = *new State;   // (never destroyed: the thread may outlive a close that gave up)
    return s;
}

/// A runtime call that may use the queue
template <class F, class... A>
XrResult held(F call, A... args) {
    const auto queue = queue_hold();
    return call(args...);
}

/// Whether a call of the headset's thread succeeded; one that did not ends the headset for this run
bool ok(XrResult r, const char* call) {
    if (XR_SUCCEEDED(r)) return true;
    logf_at(log_warn, "vk: headset: %s failed (%d): the game goes on in its window, a restart brings the headset back", call, (int)r);
    return st().over = true, false;
}
bool ok(VkResult r, const char* call) {
    if (r == VK_SUCCESS) return true;
    logf_at(log_warn, "vk: headset: %s failed (%d): the game goes on in its window", call, (int)r);
    return st().over = true, false;
}

void let_go() {
    State& s = st();
    if (s.session) held(xrDestroySession, s.session);
    if (s.instance) xrDestroyInstance(s.instance);
    s.session = XR_NULL_HANDLE, s.instance = XR_NULL_HANDLE;
    wanted = false;
}
/// The start gives up: the headset is off for this run
bool give_up(const char* why, int result = 0) {
    logf_at(log_warn, "vk: headset: %s (%d): off this run", why, result);
    return let_go(), false;
}

/// The runtime could not be reached: the sandbox's part said (a confined game starts no process, so a runtime whose
/// client starts its own service, as SteamVR's starts vrstartup, does not start from the game; docs/dev/reference/sandbox.md)
void say_no_process() {
    logf_at(log_warn, "vk: headset: with the sandbox on the game starts no process: a runtime that starts its own service "
                      "from the game (SteamVR) does not start; start it before the game");
}

// ---- the start ----

/// The Headset row as the run started (the game's snapshot), before the menu is loaded.
bool asked() {
    if (claysong_env_on("CLAYSONG_PREPARE_ONLY", "LONGSHOT_PREPARE_ONLY")) return false;   // (the Builder's shader preparation: no game)
    return settings_start().headset != 0;
}

PFN_xrGetInstanceProcAddr open_loader() {
#ifdef _WIN32   // (no system library there: in the executable's folder, then the game folder, as Intel's XeSS library)
    HMODULE m = LoadLibraryExA("openxr_loader.dll", nullptr, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    if (!m) m = LoadLibraryExA((game_folder_path() + "openxr_loader.dll").c_str(), nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    return m ? (PFN_xrGetInstanceProcAddr)(void*)GetProcAddress(m, "xrGetInstanceProcAddr") : nullptr;
#else
    void* m = dlopen("libopenxr_loader.so.1", RTLD_NOW | RTLD_LOCAL);
    return m ? (PFN_xrGetInstanceProcAddr)dlsym(m, "xrGetInstanceProcAddr") : nullptr;
#endif
}

/// The runtime and its headset
bool connect() {
    State& s = st();
    const PFN_xrGetInstanceProcAddr proc = open_loader();
    PFN_xrCreateInstance create = nullptr;
    if (!proc || XR_FAILED(proc(XR_NULL_HANDLE, "xrCreateInstance", (PFN_xrVoidFunction*)&create)) || !create)
#ifdef _WIN32
        return give_up("the OpenXR loader (openxr_loader.dll) is not in the game folder, or cannot be opened");
#else
        return give_up("the OpenXR loader (libopenxr_loader.so.1) is not installed, or cannot be opened");
#endif
    const char* const ext = XR_KHR_VULKAN_ENABLE_EXTENSION_NAME;
    XrInstanceCreateInfo ci{XR_TYPE_INSTANCE_CREATE_INFO};
    std::strcpy(ci.applicationInfo.applicationName, "Claysong");
    std::strcpy(ci.applicationInfo.engineName, "Claysong");
    ci.applicationInfo.apiVersion = XR_MAKE_VERSION(1, 0, 0);
    ci.enabledExtensionCount = 1;
    ci.enabledExtensionNames = &ext;
    if (const XrResult r = create(&ci, &s.instance); XR_FAILED(r)) {
        s.instance = XR_NULL_HANDLE;
        say_no_process();
#ifdef _WIN32
        return give_up("no OpenXR runtime is active, or it cannot be reached", (int)r);
#else
        return give_up("no OpenXR runtime is active, or the sandbox keeps it out (docs/dev/reference/headset.md)", (int)r);
#endif
    }
    bool all = true;
#define XR_LOAD(f) all = XR_SUCCEEDED(proc(s.instance, #f, (PFN_xrVoidFunction*)&f)) && f && all;
    XR_CALLS(XR_LOAD)
#undef XR_LOAD
    if (!all) {
        if (!xrDestroyInstance) s.instance = XR_NULL_HANDLE;
        return give_up("the OpenXR runtime lacks a function");
    }
    XrSystemGetInfo sg{XR_TYPE_SYSTEM_GET_INFO};
    sg.formFactor = XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY;
    if (const XrResult r = xrGetSystem(s.instance, &sg, &s.system); XR_FAILED(r))
        return say_no_process(), give_up("the OpenXR runtime has no headset", (int)r);
    XrInstanceProperties ip{XR_TYPE_INSTANCE_PROPERTIES};
    xrGetInstanceProperties(s.instance, &ip);
    logf("vk: headset: OpenXR runtime %s %u.%u.%u", ip.runtimeName, (unsigned)XR_VERSION_MAJOR(ip.runtimeVersion),
         (unsigned)XR_VERSION_MINOR(ip.runtimeVersion), (unsigned)XR_VERSION_PATCH(ip.runtimeVersion));
    XrGraphicsRequirementsVulkanKHR req{XR_TYPE_GRAPHICS_REQUIREMENTS_VULKAN_KHR};
    const XrResult r = xrGetVulkanGraphicsRequirementsKHR(s.instance, s.system, &req);   // (it must be asked before the session)
    if (XR_FAILED(r) || req.minApiVersionSupported > XR_MAKE_VERSION(1, 3, 0)) return give_up("the OpenXR runtime takes no Vulkan 1.3", (int)r);
    return true;
}

/// The names the runtime asks for (a call of the two-call kind), added to want; have lacks one of them: false, the headset off
template <class F>
bool add_names(F ask, std::vector<std::string>& kept, std::vector<const char*>& want, const std::vector<VkExtensionProperties>& have) {
    State& s = st();
    uint32_t n = 0;
    ask(s.instance, s.system, 0, &n, nullptr);
    std::string list(n, '\0');
    if (const XrResult r = ask(s.instance, s.system, n, &n, list.data()); XR_FAILED(r)) return give_up("the runtime's extensions cannot be asked", (int)r);
    kept = rules::words(list);
    const auto is = [](const std::string& e) { return [&e](const char* x) { return e == x; }; };
    for (const std::string& e : kept)
        if (std::none_of(have.begin(), have.end(), [&](const VkExtensionProperties& p) { return is(e)(p.extensionName); }))
            return give_up(("the runtime asks for " + e + ", which this PC's Vulkan has not").c_str());
    for (const std::string& e : kept)
        if (std::none_of(want.begin(), want.end(), is(e))) want.push_back(e.c_str());
    return true;
}

/// The session, its spaces and the copies' format and size
bool make_session() {
    State& s = st();
    XrGraphicsBindingVulkanKHR gb{XR_TYPE_GRAPHICS_BINDING_VULKAN_KHR};
    gb.instance = dev.instance;
    gb.physicalDevice = dev.physical;
    gb.device = dev.device;
    gb.queueFamilyIndex = dev.queue_family;
    XrSessionCreateInfo ci{XR_TYPE_SESSION_CREATE_INFO};
    ci.next = &gb;
    ci.systemId = s.system;
    if (const XrResult r = held(xrCreateSession, s.instance, (const XrSessionCreateInfo*)&ci, &s.session); XR_FAILED(r))
        return s.session = XR_NULL_HANDLE, give_up("no session", (int)r);
    XrReferenceSpaceCreateInfo rs{XR_TYPE_REFERENCE_SPACE_CREATE_INFO};
    rs.poseInReferenceSpace.orientation.w = 1;
    rs.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_LOCAL;
    XrResult r = xrCreateReferenceSpace(s.session, &rs, &s.room);
    rs.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
    if (XR_SUCCEEDED(r)) r = xrCreateReferenceSpace(s.session, &rs, &s.head);
    if (XR_FAILED(r)) return give_up("no reference spaces", (int)r);

    uint32_t n = 0;
    xrEnumerateSwapchainFormats(s.session, 0, &n, nullptr);
    std::vector<int64_t> formats(n);
    xrEnumerateSwapchainFormats(s.session, n, &n, formats.data());
    // (sRGB: the game's picture holds display-encoded values, copied bit for bit; the runtime is told so by the format. A runtime
    // with UNORM alone may show it too bright)
    s.format = (VkFormat)rules::pick<int64_t>({VK_FORMAT_R8G8B8A8_SRGB, VK_FORMAT_B8G8R8A8_SRGB, VK_FORMAT_R8G8B8A8_UNORM,
                                               VK_FORMAT_B8G8R8A8_UNORM}, formats, VK_FORMAT_UNDEFINED);
    if (s.format == VK_FORMAT_UNDEFINED) return give_up("the runtime offers no RGBA8 swapchain");
    XrViewConfigurationView views[2] = {{XR_TYPE_VIEW_CONFIGURATION_VIEW}, {XR_TYPE_VIEW_CONFIGURATION_VIEW}};
    r = xrEnumerateViewConfigurationViews(s.instance, s.system, kViews, 2, &n, views);
    if (XR_FAILED(r) || n != 2) return give_up("no view for each eye", (int)r);
    XrEnvironmentBlendMode modes[8];
    if (XR_SUCCEEDED(xrEnumerateEnvironmentBlendModes(s.instance, s.system, kViews, 8, &n, modes)) && n)
        s.blend = rules::pick<XrEnvironmentBlendMode>({XR_ENVIRONMENT_BLEND_MODE_OPAQUE}, {modes, modes + n}, modes[0]);
    XrViewConfigurationProperties vp{XR_TYPE_VIEW_CONFIGURATION_PROPERTIES};
    xrGetViewConfigurationProperties(s.instance, s.system, kViews, &vp);
    XrSystemProperties sp{XR_TYPE_SYSTEM_PROPERTIES};
    if (XR_FAILED(xrGetSystemProperties(s.instance, s.system, &sp))) return give_up("no system properties");
    // (the screen is narrower than an eye's view, so a picture as wide as the eye's recommended one is finer than the display)
    const uint32_t wide = std::max(views[0].recommendedImageRectWidth, views[1].recommendedImageRectWidth);
    picture_setup(unorm_of(s.format), std::min(wide, sp.graphicsProperties.maxSwapchainImageWidth),
                  sp.graphicsProperties.maxSwapchainImageHeight);
    logf("vk: headset: %s: %ux%u an eye, FOV %s, swapchain format %d of %zu, on the replay's queue", sp.systemName,
         views[0].recommendedImageRectWidth, views[0].recommendedImageRectHeight, vp.fovMutable ? "mutable" : "fixed", (int)s.format,
         formats.size());
    return true;
}

// ---- the headset's thread ----

bool make_commands() {
    State& s = st();
    VkCommandPoolCreateInfo pc{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    pc.queueFamilyIndex = dev.queue_family;
    if (!ok(vkCreateCommandPool(dev.device, &pc, nullptr, &s.pool), "vkCreateCommandPool")) return false;
    VkCommandBufferAllocateInfo ca{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    ca.commandPool = s.pool;
    ca.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    ca.commandBufferCount = 1;
    const VkFenceCreateInfo fi{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    return ok(vkAllocateCommandBuffers(dev.device, &ca, &s.cmd), "vkAllocateCommandBuffers") &&
           ok(vkCreateFence(dev.device, &fi, nullptr, &s.fence), "vkCreateFence");
}

bool make_screen(Screen& c, uint32_t w, uint32_t h) {
    State& s = st();
    XrSwapchainCreateInfo ci{XR_TYPE_SWAPCHAIN_CREATE_INFO};
    ci.usageFlags = XR_SWAPCHAIN_USAGE_TRANSFER_DST_BIT | XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT;
    ci.format = s.format;
    ci.sampleCount = 1;
    ci.width = w, ci.height = h;
    ci.faceCount = ci.arraySize = ci.mipCount = 1;
    if (!ok(held(xrCreateSwapchain, s.session, (const XrSwapchainCreateInfo*)&ci, &c.chain), "xrCreateSwapchain")) return false;
    uint32_t n = 0;
    xrEnumerateSwapchainImages(c.chain, 0, &n, nullptr);
    std::vector<XrSwapchainImageVulkanKHR> images(n, {XR_TYPE_SWAPCHAIN_IMAGE_VULKAN_KHR});
    if (!ok(xrEnumerateSwapchainImages(c.chain, n, &n, (XrSwapchainImageBaseHeader*)images.data()), "xrEnumerateSwapchainImages")) return false;
    for (const auto& i : images) c.images.push_back(i.image);
    c.w = w, c.h = h;
    return true;
}

/// (the driver's own call: vk_headset_picture.cpp's goes through the recorder)
void barrier(VkCommandBuffer cmd, VkImage image, VkImageLayout from, VkImageLayout to) {
    const VkImageMemoryBarrier2 b = layout_change(image, from, to);
    VkDependencyInfo d{VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    d.imageMemoryBarrierCount = 1, d.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &d);
}

/// The command buffer submitted and done. A GPU that is slow is waited for as long as it takes, but not past the game's close
bool submit_and_wait() {
    State& s = st();
    VkCommandBufferSubmitInfo cb{VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO};
    cb.commandBuffer = s.cmd;
    VkSubmitInfo2 si{VK_STRUCTURE_TYPE_SUBMIT_INFO_2};
    si.commandBufferInfoCount = 1;
    si.pCommandBufferInfos = &cb;
    VkResult r = vkResetFences(dev.device, 1, &s.fence);
    if (r == VK_SUCCESS) {
        const auto queue = queue_hold();
        r = vkQueueSubmit2(dev.queue, 1, &si, s.fence);
    }
    if (!ok(r, "vkQueueSubmit2")) return false;
    s.in_flight = true;
    do r = vkWaitForFences(dev.device, 1, &s.fence, VK_TRUE, 100000000);
    while (r == VK_TIMEOUT && !s.closing.load(std::memory_order_relaxed));
    if (r == VK_SUCCESS) return s.in_flight = false, true;
    if (r == VK_TIMEOUT) return s.over = true, false;   // (the game closes, the GPU still at it: run() leaves its targets)
    return ok(r, "vkWaitForFences");
}

/// The next image of the screen's swapchain: the picture (the first layer of it, bit for bit), or black with none
bool fill(Screen& c, const Picture* p) {
    State& s = st();
    uint32_t index = 0;
    const XrSwapchainImageAcquireInfo ai{XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO};
    if (!ok(held(xrAcquireSwapchainImage, c.chain, &ai, &index), "xrAcquireSwapchainImage")) return false;
    XrSwapchainImageWaitInfo wi{XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO};
    wi.timeout = XR_INFINITE_DURATION;
    if (!ok(xrWaitSwapchainImage(c.chain, &wi), "xrWaitSwapchainImage")) return false;
    VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (!ok(vkResetCommandPool(dev.device, s.pool, 0), "vkResetCommandPool") || !ok(vkBeginCommandBuffer(s.cmd, &bi), "vkBeginCommandBuffer"))
        return false;
    const VkImage dst = c.images[index];
    barrier(s.cmd, dst, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL);
    if (p) {
        VkImageCopy copy{};
        copy.srcSubresource = copy.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        copy.extent = {c.w, c.h, 1};
        vkCmdCopyImage(s.cmd, p->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, dst, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &copy);
    } else {
        const VkClearColorValue black{{0, 0, 0, 1}};
        const VkImageSubresourceRange range{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        vkCmdClearColorImage(s.cmd, dst, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &black, 1, &range);
    }
    barrier(s.cmd, dst, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL);
    if (!ok(vkEndCommandBuffer(s.cmd), "vkEndCommandBuffer") || !submit_and_wait()) return false;
    const XrSwapchainImageReleaseInfo ri{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
    return ok(held(xrReleaseSwapchainImage, c.chain, &ri), "xrReleaseSwapchainImage");
}

/// The screen with another picture in it (black before the first), in a swapchain of that picture's size
bool show(const Picture* p) {
    State& s = st();
    const uint32_t w = p ? p->w : 16, h = p ? p->h : 9;
    if (s.screen.chain && s.screen.w == w && s.screen.h == h) return fill(s.screen, p);
    Screen c;
    if (!make_screen(c, w, h) || !fill(c, p)) return false;
    if (s.screen.chain) held(xrDestroySwapchain, s.screen.chain);
    s.screen = std::move(c);
    return true;
}
bool show_newest() {
    State& s = st();
    if (!s.screen.chain && !show(nullptr)) return false;   // (never a frame without a layer: a runtime took one for an app that stopped)
    Picture p;
    if (!picture_take(s.shown, p)) return true;
    if (!show(&p)) return false;   // (not given back: the GPU may still read it)
    picture_give();
    s.shown = p.value;
    return true;
}

/// The screen set in front of the head: at the first frame shown, after the headset was taken off, and after a recenter
void place(XrTime time) {
    State& s = st();
    if (s.place_at && time >= s.place_at) s.place_at = 0, s.placing = true;
    if (!s.placing) return;
    XrSpaceLocation l{XR_TYPE_SPACE_LOCATION};
    if (XR_FAILED(xrLocateSpace(s.head, s.room, time, &l)) || !(l.locationFlags & XR_SPACE_LOCATION_ORIENTATION_VALID_BIT)) return;
    rules::Pose head;
    head.turn = {l.pose.orientation.x, l.pose.orientation.y, l.pose.orientation.z, l.pose.orientation.w};
    if (l.locationFlags & XR_SPACE_LOCATION_POSITION_VALID_BIT) head.place = {l.pose.position.x, l.pose.position.y, l.pose.position.z};
    s.place = rules::screen_place(head);
    s.placing = false;
}

/// Each eye as the runtime locates it, said once: what a report of a wrong picture needs
void say_eyes(XrTime time) {
    State& s = st();
    XrViewLocateInfo li{XR_TYPE_VIEW_LOCATE_INFO};
    li.viewConfigurationType = kViews;
    li.displayTime = time;
    li.space = s.head;
    XrViewState vs{XR_TYPE_VIEW_STATE};
    XrView v[2] = {{XR_TYPE_VIEW}, {XR_TYPE_VIEW}};
    uint32_t n = 0;
    if (s.said_eyes || XR_FAILED(xrLocateViews(s.session, &li, &vs, 2, &n, v)) || !(vs.viewStateFlags & XR_VIEW_STATE_ORIENTATION_VALID_BIT)) return;
    s.said_eyes = true;
    constexpr float deg = 57.29578f;
    for (int e = 0; e < 2; e++)
        logf("vk: headset: %s eye at %.1f mm, %s, FOV %.1f %.1f %.1f %.1f degrees (left, right, up, down)", e ? "right" : "left",
             v[e].pose.position.x * 1000, rules::eye_turned({v[e].pose.orientation.x, v[e].pose.orientation.y, v[e].pose.orientation.z,
             v[e].pose.orientation.w}) ? "turned" : "straight", v[e].fov.angleLeft * deg, v[e].fov.angleRight * deg, v[e].fov.angleUp * deg,
             v[e].fov.angleDown * deg);
}

bool frame() {
    State& s = st();
    const XrFrameWaitInfo wi{XR_TYPE_FRAME_WAIT_INFO};
    XrFrameState fs{XR_TYPE_FRAME_STATE};
    if (!ok(xrWaitFrame(s.session, &wi, &fs), "xrWaitFrame")) return false;
    const XrFrameBeginInfo bi{XR_TYPE_FRAME_BEGIN_INFO};
    if (!ok(held(xrBeginFrame, s.session, &bi), "xrBeginFrame")) return false;
    if (fs.shouldRender) place(fs.predictedDisplayTime), say_eyes(fs.predictedDisplayTime);
    if ((fs.shouldRender || !s.screen.chain) && !show_newest()) return false;
    XrCompositionLayerQuad q{XR_TYPE_COMPOSITION_LAYER_QUAD};
    q.space = s.room;
    q.eyeVisibility = XR_EYE_VISIBILITY_BOTH;
    q.subImage.swapchain = s.screen.chain;
    q.subImage.imageRect.extent = {(int32_t)s.screen.w, (int32_t)s.screen.h};
    q.pose = {{s.place.turn.x, s.place.turn.y, s.place.turn.z, s.place.turn.w}, {s.place.place.x, s.place.place.y, s.place.place.z}};
    const rules::Size size = rules::screen_size(s.screen.w, s.screen.h);
    q.size = {size.w, size.h};
    const XrCompositionLayerBaseHeader* const layers[] = {(const XrCompositionLayerBaseHeader*)&q};
    XrFrameEndInfo ei{XR_TYPE_FRAME_END_INFO};
    ei.displayTime = fs.predictedDisplayTime;
    ei.environmentBlendMode = s.blend;
    ei.layerCount = 1;
    ei.layers = layers;
    return ok(held(xrEndFrame, s.session, (const XrFrameEndInfo*)&ei), "xrEndFrame");
}

void session_state(XrSessionState state) {
    State& s = st();
    logf("vk: headset: session state %d", (int)state);
    if (rules::session_places((int)state)) s.placing = true;
    switch (rules::session_act((int)state)) {
    case rules::Act::Begin: {
        XrSessionBeginInfo bi{XR_TYPE_SESSION_BEGIN_INFO};
        bi.primaryViewConfigurationType = kViews;
        s.running = ok(held(xrBeginSession, s.session, (const XrSessionBeginInfo*)&bi), "xrBeginSession");
        break;
    }
    case rules::Act::End:
        ok(held(xrEndSession, s.session), "xrEndSession");
        s.running = false;
        break;
    case rules::Act::Quit:
        s.over = true;
        if (!s.closing) logf_at(log_warn, "vk: headset: the session is over: the game goes on in its window, a restart brings the headset back");
        break;
    case rules::Act::None: break;
    }
    picture_wanted(s.running);
}

void events() {
    State& s = st();
    XrEventDataBuffer ev{XR_TYPE_EVENT_DATA_BUFFER};
    while (!s.over && xrPollEvent(s.instance, &ev) == XR_SUCCESS) {
        if (ev.type == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED) {
            session_state(((const XrEventDataSessionStateChanged*)&ev)->state);
        } else if (ev.type == XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING) {
            const auto* e = (const XrEventDataReferenceSpaceChangePending*)&ev;
            if (e->referenceSpaceType == XR_REFERENCE_SPACE_TYPE_LOCAL) s.place_at = std::max<XrTime>(e->changeTime, 1);
        } else if (ev.type == XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING) {
            s.over = true;
            logf_at(log_warn, "vk: headset: the OpenXR runtime is going: the game goes on in its window, a restart brings the headset back");
        }
        ev = {XR_TYPE_EVENT_DATA_BUFFER};
    }
}

/// The game closes: the runtime is asked to stop the session, and frames go on until it has, kEndWait at most
bool close_wait_over() {
    State& s = st();
    static bool ask = true;
    static std::chrono::steady_clock::time_point until;
    if (!s.running) return true;
    if (ask) ask = false, until = std::chrono::steady_clock::now() + kEndWait, xrRequestExitSession(s.session);
    return std::chrono::steady_clock::now() > until;
}

void run() {
    State& s = st();
    if (make_commands())
        for (;;) {
            events();
            if (s.over || (s.closing.load(std::memory_order_acquire) && close_wait_over())) break;
            if (!s.running) std::this_thread::sleep_for(std::chrono::milliseconds(20));
            else if (!frame()) break;
        }
    picture_wanted(false);
    // (a copy the GPU may still be making into the screen's swapchain, a close's or a lost device's: the session, which owns
    // the swapchain, and the copy's pool and fence are left for the process's exit, which follows)
    if (s.in_flight && vkWaitForFences(dev.device, 1, &s.fence, VK_TRUE, 0) != VK_SUCCESS) {
        wanted = false;
    } else {
        if (s.pool) {
            vkDestroyFence(dev.device, s.fence, nullptr);
            vkDestroyCommandPool(dev.device, s.pool, nullptr);
        }
        let_go();
    }
    on_flag.store(false, std::memory_order_relaxed);
    s.ended.set_value();
}

}  // namespace

// doc: docs/dev/reference/headset.md#off
void instance_extensions(std::vector<const char*>& want, const std::vector<VkExtensionProperties>& have) {
    wanted = asked() && connect() && add_names(xrGetVulkanInstanceExtensionsKHR, st().instance_exts, want, have);
}

void device_extensions(std::vector<const char*>& want, const std::vector<VkExtensionProperties>& have) {
    if (!wanted) return;
    State& s = st();
    VkPhysicalDevice theirs = VK_NULL_HANDLE;
    const XrResult r = xrGetVulkanGraphicsDeviceKHR(s.instance, s.system, dev.instance, &theirs);
    if (XR_FAILED(r) || theirs != dev.physical) return (void)give_up("the runtime drives another GPU than the game's (choose it in GPU device)", (int)r);
    add_names(xrGetVulkanDeviceExtensionsKHR, s.device_exts, want, have);
}

void start() {
    if (!wanted) return;
    {
        std::lock_guard lk(life);
        if (close_asked) return let_go();   // (the game closes already: no session)
    }
    if (!make_session()) return;
    std::lock_guard lk(life);
    if (close_asked) return let_go();   // (the game closed while the session was made: it never runs)
    on_flag.store(true, std::memory_order_relaxed);
    worker = std::thread(run);
}

void close() {
    std::unique_lock lk(life);
    close_asked = true;
    if (!worker.joinable()) return;   // (the row off, the start refused, or a close already under way)
    std::thread t = std::move(worker);
    lk.unlock();
    State& s = st();
    s.closing.store(true, std::memory_order_release);
    if (s.ended.get_future().wait_for(kCloseWait) == std::future_status::ready) return t.join();
    t.detach();
    logf_at(log_warn, "vk: headset: the OpenXR runtime did not close in time: the game closes anyway");
}

}  // namespace headset
}  // namespace mkwvk
