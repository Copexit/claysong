"""NVIDIA DLSS Frame Generation through NGX is given the picture from before the HUD (#1075).

The game draws its HUD (the hearts, the minimap and its arrow, the button prompts) into the same picture as the scene,
after its gameplay upscale. DLSS-G was given only that picture (NGX's Backbuffer), so it can move the HUD with the
scene's motion in the frames it makes: artifacts round the HUD at each turn of the camera, which the built-in frame
generation does not make. NGX takes a HUD-less colour for this (NVSDK_NGX_DLSSG_Parameter_HUDLess: the scene before any
UI, the back buffer itself wherever no UI is), and the renderer makes exactly that for AMD FSR 3.1 already
(vk_framegen.cpp framegen_hud_before, hud_source: hud.hudless, shaders/fg_hud.comp), with DLSS FG chosen too, as FSR 3.1
is the fallback for the sets DLSS-G does not make. It was never handed over. Now framegen_record gives it to
dlss_fg_frames, which gives it to NGX as pHudless; and the copies are made for DLSS-G itself where FSR 3.1 is not asked
(RX_VK_FSR_FG=0, a GPU it does not run on).

This check cuts framegen_hud_before, hud_source and framegen_record out of gpu/vk/vk_framegen.cpp, dlss_fg_frames out of
gpu/vk/vk_dlss.cpp (and the declarations it needs out of vk_dlss.h), and runs them together, with spies for Vulkan and
for NGX's DLSS-G calls (no GPU, no NVIDIA SDK, no game):
  - a frame of play, DLSS FG making the set at 2x: NGX's evaluation is given pHudless, the mask pass's HUD-less output
    (not the frame itself), at the back buffer's size and format; the same with AMD FSR 3.1 not asked;
  - a present with no copy since (a menu, a movie: no gameplay upscale): no pHudless, not last frame's picture;
  - Native HDR (PQ): the copy is the game's linear picture, so the scene under the HUD is encoded again as the game's
    HDR10 output encodes its picture (hudless_pq: PQ of Rec. 2020 at the paper white, its maths:
    test_dlssg_hudless_pq.py), from this frame's pictures, and given as pHudless in the back buffer's format (RGB10A2);
    none on a present without a copy;
  - the renderer's own Auto, or DLSS FG not making the sets, with FSR 3.1 not asked: nothing copied, as before;
  - RX_VK_DLSS_FG_HUDLESS=0 (read once: a run of its own): no pHudless, and no copy for DLSS-G, as before;
  - RX_VK_DLSS_FG_UIR=1 (a run of its own): NGX's UI recomposition asked at the feature's creation and pUI given, the
    HUD alone (shaders/fg_hud_ui.comp, its maths: test_dlssg_hud_ui.py), made from this frame's mask and HUD layer;
    without the switch, recomposition is not asked and no pUI is given.

    python -I -B tests/test_dlssg_hudless.py --headers <Vulkan-Headers/include> [--cxx g++]
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))   # (python -I leaves the check's own folder off the path)
from srccut import block, between  # noqa: E402
from area_settings import SETTINGS_CXX  # noqa: E402

RUN_ALL_ARGS = ["--cxx", "{cxx}", "--headers", "{vulkan_headers}"]

ROOT = Path(__file__).resolve().parents[1]
SWITCHES = ("RX_VK_DLSS_FG_HUDLESS", "RX_VK_DLSS_FG_UIR", "RX_VK_DLSS_FG", "RX_VK_DLSS", "RX_VK_FSR_FG",
            "RX_VK_FSR_FG_HUDLESS", "RX_VK_FSR_FG_HUD_LAYER", "RX_VK_FG_GAME_CLOCK", "RX_VK_SHOT_MADE")

PREFIX = r'''
#include <algorithm>
#include <atomic>
#include <cfloat>
#include <climits>
#include <cmath>
#include <condition_variable>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <initializer_list>
#include <map>
#include <mutex>
#include <string>
#include <thread>
#include <utility>
#include <vector>
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan.h>
#include "vk_present_rect.h"
#include "framegen_auto.h"   // (the Auto Visual FPS target and overload guard, which framegen_record reads)
using namespace mkwvk;
int64_t gpu_time_ns() { return 0; }   // (vk_replay.cpp's: no timed recordings here)
int menu_framegen_target() { return 0; }   // (the Visual FPS target: the game's frame_generation_target, Auto)
using VmaAllocation = void*;
constexpr int kMaxMult = 8;
#define CHECK(x) do { if (!(x)) { std::fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit(1); } } while (0)
// (a failure that says what a player sees)
#define EXPECT(x, why) do { if (!(x)) { std::fprintf(stderr, "FAIL line %d: %s\n  (%s)\n", __LINE__, why, #x); \
                                         std::exit(1); } } while (0)
struct { int framegen = 2, framegen_by = 0, hdr = 0; } opts;   // (framegen_by 0: DLSS FG; the paper white: hdr_paper_white)
struct { bool hdr = false; std::mutex present_mu; } dev;
void logf(const char*, ...) {}
int env_switch(const char* name) {   // (vk_dlss.cpp's: -1 unset)
    const char* e = std::getenv(name);
    return e && *e ? std::atoi(e) : -1;
}
uint64_t next_handle = 0x1000;
template <class T> T handle() { return (T)(uintptr_t)(next_handle += 0x10); }
'''

# (NVIDIA's NGX SDK, the parts dlss_fg_frames uses: its types with their fields, and spies for its calls)
NGX = r'''
using NVSDK_NGX_Result = int;
constexpr NVSDK_NGX_Result NGX_OK = 1;
#define NVSDK_NGX_FAILED(r) ((r) != NGX_OK)
struct NVSDK_NGX_Parameter { std::map<std::string, unsigned long long> ui; };
struct NVSDK_NGX_Handle { int id; };
struct NVSDK_NGX_Resource_VK {
    VkImageView view = VK_NULL_HANDLE;
    VkImage image = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    uint32_t w = 0, h = 0;
    bool rw = false;
    VkBuffer buffer = VK_NULL_HANDLE;
};
NVSDK_NGX_Resource_VK NVSDK_NGX_Create_ImageView_Resource_VK(VkImageView view, VkImage image, VkImageSubresourceRange,
                                                             VkFormat format, unsigned w, unsigned h, bool rw) {
    NVSDK_NGX_Resource_VK r;
    r.view = view, r.image = image, r.format = format, r.w = w, r.h = h, r.rw = rw;
    return r;
}
NVSDK_NGX_Resource_VK NVSDK_NGX_Create_Buffer_Resource_VK(VkBuffer buffer, unsigned, bool rw) {
    NVSDK_NGX_Resource_VK r;
    r.buffer = buffer, r.rw = rw;
    return r;
}
struct NVSDK_NGX_DLSSG_Create_Params {
    unsigned int Width, Height, NativeBackbufferFormat, RenderWidth, RenderHeight;
    bool DynamicResolutionScaling;
};
struct NVSDK_NGX_DLSSG_Opt_Eval_Params {
    unsigned int multiFrameCount = 1, multiFrameIndex = 1;
    float cameraViewToClip[4][4], clipToCameraView[4][4], clipToLensClip[4][4], clipToPrevClip[4][4], prevClipToClip[4][4];
    float jitterOffset[2], mvecScale[2], cameraPinholeOffset[2], cameraPos[3], cameraUp[3], cameraRight[3], cameraFwd[3];
    float cameraNear, cameraFar, cameraFOV, cameraAspectRatio, motionVectorsInvalidValue;
    bool depthInverted, cameraMotionIncluded, reset, automodeOverrideReset, notRenderingGameFrames, orthoProjection,
        motionVectorsDilated, menuDetectionEnabled, colorBuffersHDR;
};
struct NVSDK_NGX_VK_DLSSG_Eval_Params {
    NVSDK_NGX_Resource_VK* pBackbuffer;
    NVSDK_NGX_Resource_VK* pDepth;
    NVSDK_NGX_Resource_VK* pMVecs;
    NVSDK_NGX_Resource_VK* pHudless;
    NVSDK_NGX_Resource_VK* pUI;
    NVSDK_NGX_Resource_VK* pUIAlpha;
    NVSDK_NGX_Resource_VK* pBidirectionalDistortionField;
    NVSDK_NGX_Resource_VK* pOutputInterpFrame;
    NVSDK_NGX_Resource_VK* pOutputRealFrame;
    NVSDK_NGX_Resource_VK* pOutputDisableInterpolation;
};
#define NVSDK_NGX_DLSSG_Parameter_Width "DLSSG.Width"
#define NVSDK_NGX_DLSSG_Parameter_Height "DLSSG.Height"
#define NVSDK_NGX_DLSSG_Parameter_InternalWidth "DLSSG.InternalWidth"
#define NVSDK_NGX_DLSSG_Parameter_InternalHeight "DLSSG.InternalHeight"
#define NVSDK_NGX_DLSSG_Parameter_DynamicResolution "DLSSG.DynamicResolution"
#define NVSDK_NGX_DLSSG_Parameter_BackbufferFrameID "DLSSG.BackbufferFrameID"
#define NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled "DLSSG.UserInterfaceRecompositionEnabled"
void NVSDK_NGX_Parameter_SetUI(NVSDK_NGX_Parameter* p, const char* name, unsigned v) { p->ui[name] = v; }
void NVSDK_NGX_Parameter_SetULL(NVSDK_NGX_Parameter* p, const char* name, unsigned long long v) { p->ui[name] = v; }
// (what NGX was asked: each feature made, with the parameters it was made with; each frame evaluated, with its inputs)
struct Made { unsigned w, h, format; std::map<std::string, unsigned long long> params; };
std::vector<Made> made_features;
struct Eval { NVSDK_NGX_Resource_VK back, hudless, ui, ui_alpha; bool has_hudless, has_ui, has_ui_alpha; uint64_t sequence; };
std::vector<Eval> evals;
NVSDK_NGX_Handle feature_store{1};
NVSDK_NGX_Result NGX_VK_CREATE_DLSSG(VkCommandBuffer, unsigned, unsigned, NVSDK_NGX_Handle** out, NVSDK_NGX_Parameter* p,
                                     NVSDK_NGX_DLSSG_Create_Params* cp) {
    made_features.push_back({cp->Width, cp->Height, cp->NativeBackbufferFormat, p->ui});
    *out = &feature_store;
    return NGX_OK;
}
NVSDK_NGX_Result NGX_VK_EVALUATE_DLSSG(VkCommandBuffer, NVSDK_NGX_Handle*, NVSDK_NGX_Parameter* p,
                                       NVSDK_NGX_VK_DLSSG_Eval_Params* ep, NVSDK_NGX_DLSSG_Opt_Eval_Params*) {
    CHECK(ep->pBackbuffer && ep->pOutputInterpFrame);
    Eval e{*ep->pBackbuffer, {}, {}, {}, ep->pHudless != nullptr, ep->pUI != nullptr, ep->pUIAlpha != nullptr,
           p->ui[NVSDK_NGX_DLSSG_Parameter_BackbufferFrameID]};
    if (ep->pHudless) e.hudless = *ep->pHudless;
    if (ep->pUI) e.ui = *ep->pUI;
    if (ep->pUIAlpha) e.ui_alpha = *ep->pUIAlpha;
    evals.push_back(e);
    return NGX_OK;
}
namespace mkwvk::rec { enum Boundary { B_DIRECT }; inline void boundary(Boundary) {} }
inline void note_other_work() {}
'''

# (vk_dlss.cpp's world around dlss_fg_frames: NGX answered yes, its runtime makes 3 frames at most, DLSS runs here)
DLSS_STUBS = r'''
enum DlssWhy { DLSS_OK, DLSS_NOT_BUILT };
DlssWhy dlss_why() { return DLSS_OK; }
bool dlssg_active() { return false; }   // (NVIDIA Streamline not making the frames: NGX's DLSS-G is)
bool temporal_wanted() { return true; }   // (DLSS or DLAA on the Upscaler row)
constexpr int kFgRefusalsOff = 3;
constexpr const char* kFgRuntime = "nvngx_dlssg.dll";
// (host-visible buffers, NGX's hint ring's: memory of their own, by their handle)
std::map<VkBuffer, std::vector<uint8_t>> buffers;
bool create_buffer_cached(uint64_t size, VkBufferUsageFlags, VkBuffer& b, VmaAllocation&, void** mapped, bool = false) {
    b = handle<VkBuffer>();
    auto& m = buffers[b];
    m.assign(size, 0);
    *mapped = m.data();
    return true;
}
void invalidate_mapped(VmaAllocation, uint64_t) {}
void vkCmdFillBuffer(VkCommandBuffer, VkBuffer, VkDeviceSize, VkDeviceSize, uint32_t) {}
std::atomic<int> fg_skip{0};
std::atomic<unsigned> fg_skip_most{0};
'''

# (after the Fg struct: what fg_start, fg_release and the rest do to it here)
DLSS_HELPERS = r'''
NVSDK_NGX_Parameter params_store;
bool fg_start(Fg& g) {
    g.tried = g.ok = true, g.most = 3, g.params = &params_store;
    g.most_known.store(3), g.answered.store(true);
    return true;
}
int releases = 0;
void fg_release(Fg& g) { g.feature = nullptr, g.held = false, g.fw = g.fh = 0, releases++; }
void fg_barrier(VkCommandBuffer) {}
void fg_put(float out[4][4], const float* m) { std::memcpy(out, m, 16 * sizeof(float)); }
'''

FG_STUBS = r'''
[[maybe_unused]] constexpr uint32_t FG_HUD_COMP_SPV[] = {0};
[[maybe_unused]] constexpr uint32_t FG_HUD_PQ_COMP_SPV[] = {5};
[[maybe_unused]] constexpr uint32_t FG_HUD_LAYER_COMP_SPV[] = {1};
[[maybe_unused]] constexpr uint32_t FG_HUD_COMPOSITE_COMP_SPV[] = {2};
[[maybe_unused]] constexpr uint32_t FG_HUD_LAYER_RGBA8_COMP_SPV[] = {3};
[[maybe_unused]] constexpr uint32_t FG_HUD_COMPOSITE_RGBA8_COMP_SPV[] = {4};
[[maybe_unused]] constexpr uint32_t FG_HUD_UI_COMP_SPV[] = {6};
[[maybe_unused]] constexpr uint32_t FG_HUDLESS_PQ_COMP_SPV[] = {7};
#define BUILTIN_SPV_ARGS(words) words, sizeof words
struct Texture {   // (vk_texture.h's, the fields framegen_hud_before reads)
    VkImage image = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkImageType type = VK_IMAGE_TYPE_2D;
    uint32_t width = 1, height = 1, levels = 1, layers = 1;
    VkSampleCountFlagBits samples = VK_SAMPLE_COUNT_1_BIT;
    uint64_t gpu = 0;
};
bool make_pipe(Pipe& p, const uint32_t*, size_t, std::initializer_list<VkDescriptorType>, uint32_t,
               const VkSpecializationInfo* = nullptr) {
    p.pipe = handle<VkPipeline>(), p.layout = handle<VkPipelineLayout>(), p.set = handle<VkDescriptorSetLayout>();
    return true;
}
// (every image made: its size and format, by its view)
struct Made_img { VkImage image; VkImageView view; uint32_t w, h; VkFormat format; };
std::vector<Made_img> images;
bool make_img(Img& i, uint32_t w, uint32_t h, VkFormat f, VkImageUsageFlags) {
    i.image = handle<VkImage>(), i.view = handle<VkImageView>();
    images.push_back({i.image, i.view, w, h, f});
    return true;
}
const Made_img* image_of(VkImageView v) {
    for (const auto& m : images)
        if (m.view == v) return &m;
    return nullptr;
}
void drop_img(Img& i) { i = {}; }
void drop_pipe(Pipe& p) { p = {}; }
void to_general(VkCommandBuffer, VkImage) {}
void full_barrier(VkCommandBuffer) {}
// (the copies: from what, into what)
struct Copy { VkImage src, dst; };
std::vector<Copy> copies;
void vkCmdCopyImage(VkCommandBuffer, VkImage src, VkImageLayout, VkImage dst, VkImageLayout, uint32_t n, const VkImageCopy*) {
    CHECK(n == 1);
    copies.push_back({src, dst});
}
// (the passes: the pipeline, the bindings, the push constants)
struct Pass { const Pipe* pipe; std::vector<VkImageView> views; int32_t pc[8]; uint32_t w, h; };
std::vector<Pass> passes;
void pass(VkCommandBuffer, const Pipe& p, std::initializer_list<std::pair<VkImageView, VkSampler>> bindings, uint32_t w,
          uint32_t h, const void* push = nullptr, uint32_t push_bytes = 0) {
    Pass r{&p, {}, {}, w, h};
    for (const auto& b : bindings) r.views.push_back(b.first);
    CHECK(push_bytes <= sizeof r.pc);
    if (push) std::memcpy(r.pc, push, push_bytes);
    passes.push_back(r);
}
uint64_t frame_no = 100;
uint64_t texture_frame_no() { return frame_no; }
std::vector<std::pair<uint64_t, const Texture*>> alive;
bool texture_alive(uint64_t gpu, const Texture* t, VkImage image) {
    for (const auto& [g, a] : alive)
        if (g == gpu && a == t) return t->image == image;
    return false;
}
uint64_t vk_retirement_value() { return 1; }
uint64_t vk_timeline_completed() { return 1; }
bool framegen_on() { return true; }
int framegen_running() { return opts.framegen; }
// (the multiplier as it runs: the row's, stopped at DLSS FG's most + 1; 0 while Streamline makes the frames)
int fg_now = 2;
int framegen_now() { return fg_now; }
// (vk_dlss.cpp dlss_fg_most: its runtime's most while DLSS-G makes the frames, 0 when it does not, or before NGX answers)
int fg_most = 3;
int dlss_fg_most() { return fg_most; }
namespace fsr3fi {
bool wanted = true;   // (DLSS FG on the row: FSR 3.1 is asked too, for the sets DLSS-G does not make)
uint32_t frames_wanted() { return wanted ? 1u : 0u; }
}
int fsr_calls = 0;
int fsr3fi_frames(VkCommandBuffer, OutSet&, int, uint32_t, uint32_t, uint64_t, bool, const float*, const int*, int) {
    return ++fsr_calls, 0;
}
int64_t clock_ns = 1000000000;
int64_t now_ns() { return clock_ns; }
bool init() { return true; }
bool init_pq_framegen() { return true; }
void drain_framegen_sets() {}
bool ensure_size(VkCommandBuffer, uint32_t, uint32_t, VkFormat format) {
    fg.mult = framegen_now(), fg.color_format = format;
    return true;
}
void display_main() { std::abort(); }   // (never started: thread_started is set)
bool env_value_off(const char* v) { return v && v[0] == '0'; }
int display_refresh_mhz() { return 60000; }
int auto_slots(int64_t, int64_t, int64_t, int64_t&, float*, int64_t*, int) { return 0; }
uint64_t reflex_frame() { return 0; }
uint64_t antilag_frame() { return 0; }
enum class FgMaker { None, BuiltIn, Dlss, Fsr3, DlssPaused, Fsr4 };
FgMaker last_maker = FgMaker::None;
void note_maker(FgMaker m) { last_maker = m; }
bool dlss_fg_holds() { return false; }
'''

CASES = r'''
const VkCommandBuffer cmd = (VkCommandBuffer)(uintptr_t)1;
const VkImageView src = (VkImageView)(uintptr_t)0x9;   // (the window's picture the present scales from)
Texture picture;   // (the gameplay upscale's output, 2560x1440: the presented picture's size)

// (one present: the gameplay upscale's picture copied first unless with_copy is false (a menu, a movie), then the present;
// DLSS-G's inputs for it taken (vk_temporal.cpp dlss_fg_inputs); the three sets free again, no display thread here)
bool present(bool with_copy = true, bool pq = false) {
    if (with_copy) framegen_hud_before(cmd, &picture, 0);
    fgs().inputs++;
    clock_ns += 16666667;
    frame_no++;
    const bool ok = framegen_record(cmd, src, 2560, 1440, nullptr, pq, 0, 0);
    for (auto& set : fg.sets) set.busy = false;
    return ok;
}
// (the mask pass of the last present: hud_source's, its fifth binding the HUD-less copy)
const Pass* last_mask() {
    for (auto it = passes.rbegin(); it != passes.rend(); ++it)
        if (it->pipe == &hud.mask || it->pipe == &hud.mask_pq) return &*it;
    return nullptr;
}
const Pass* last_of(const Pipe& p) {
    for (auto it = passes.rbegin(); it != passes.rend(); ++it)
        if (it->pipe == &p) return &*it;
    return nullptr;
}
// (the UI pass's pipeline, where the source has one: main has none, and fails before it is asked for)
template <class H> const Pass* last_ui(H& h) {
    if constexpr (requires { h.ui_pipe; }) return last_of(h.ui_pipe);
    else return nullptr;
}
// (Native HDR's pass, the scene under the HUD encoded as the frame is: likewise)
template <class H> const Pass* last_pq(H& h) {
    if constexpr (requires { h.pq_pipe; }) return last_of(h.pq_pipe);
    else return nullptr;
}
// (the UI pass's pipeline or image not made (on: hud_ui makes none from then on), and back (off))
template <class H> void refuse_ui(H& h, bool on) {
    if constexpr (requires { h.ui_failed; }) h.ui_failed = on;
}
template <class G> void reset_uir_changes(G& g) {
    if constexpr (requires { g.uir_changes; }) g.uir_changes = 0;
}
template <class H> size_t ui_passes(H& h) {
    if constexpr (requires { h.ui_pipe; })
        return (size_t)std::count_if(passes.begin(), passes.end(), [&](const Pass& p) { return p.pipe == &h.ui_pipe; });
    else return 0;
}
bool uir_of(const Made& f) {
    const auto it = f.params.find(NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled);
    return it != f.params.end() && it->second != 0;
}
// (its pass's pipeline refused by the driver: hudless_pq makes none from then on)
template <class H> void refuse_pq(H& h) {
    if constexpr (requires { h.pq_failed; }) h.pq_failed = true;
}
float pc_float(const Pass* p, int i) {
    float f;
    std::memcpy(&f, &p->pc[i], sizeof f);
    return f;
}

int main(int argc, char** argv) {
    mkwvk::test_settings().hdr_paper_white = 203;   // (the paper white the HUD-less copy is encoded at)
    const std::string mode = argc > 1 ? argv[1] : "default";   // (default, off: RX_VK_DLSS_FG_HUDLESS=0, uir: _UIR=1)
    fg.thread_started = true;
    fg.frames[0] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
    fg.frames[1] = {handle<VkImage>(), nullptr, handle<VkImageView>()};
    for (auto& set : fg.sets)
        for (Img& f : set.frame) f.image = handle<VkImage>(), f.view = handle<VkImageView>();
    Fg& g = fgs();
    g.depth = {handle<VkImage>(), nullptr, handle<VkImageView>(), 1280, 720, VK_FORMAT_R32_SFLOAT};
    g.motion = {handle<VkImage>(), nullptr, handle<VkImageView>(), 1280, 720, VK_FORMAT_R16G16_SFLOAT};
    g.rw = 1280, g.rh = 720;
    picture.image = handle<VkImage>(), picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    picture.width = 2560, picture.height = 1440, picture.gpu = 0x80000000;
    alive.push_back({picture.gpu, &picture});

    // (the first present: nothing to blend from, no set made; the second: DLSS-G makes the set's frame)
    CHECK(present() && evals.empty());
    const int fsr_first = fsr_calls;   // (FSR 3.1 given the first present, its history alone: DLSS-G had nothing to blend)
    CHECK(present() && evals.size() == 1 && last_maker == FgMaker::Dlss && fsr_calls == fsr_first);
    const Pass* mask = last_mask();
    CHECK(made_features.size() == 1 && made_features[0].w == 2560 && made_features[0].h == 1440);
    CHECK(made_features[0].format == VK_FORMAT_R8G8B8A8_UNORM);
    const auto uir = made_features[0].params.find(NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled);
    const bool uir_asked = uir != made_features[0].params.end() && uir->second != 0;
    const Eval& e = evals.back();
    CHECK(e.back.image != VK_NULL_HANDLE && e.back.format == VK_FORMAT_R8G8B8A8_UNORM && e.back.w == 2560);
    if (mode == "off") {
        EXPECT(!e.has_hudless && !e.has_ui && !uir_asked,
               "RX_VK_DLSS_FG_HUDLESS=0 still gives DLSS-G a HUD-less picture or asks UI recomposition");
    } else {
        EXPECT(mask, "no HUD-less picture made this present with DLSS FG making the frames");
        EXPECT(e.has_hudless, "DLSS-G is given no HUD-less picture (pHudless) though hud_source made one this present: "
                              "DLSS-G can move the hearts, the minimap and the prompts with the scene (#1075)");
        EXPECT(e.hudless.view == mask->views[4] && e.hudless.image != e.back.image,
               "DLSS-G's HUD-less picture is not the mask pass's HUD-less copy");
        const Made_img* m = image_of(e.hudless.view);
        CHECK(m && m->image == e.hudless.image);
        EXPECT(e.hudless.w == e.back.w && e.hudless.h == e.back.h && m->w == 2560 && m->h == 1440 &&
                   e.hudless.format == e.back.format && m->format == e.back.format && !e.hudless.rw,
               "DLSS-G's HUD-less picture is not the back buffer's size and format (NGX's HUDLess)");
        if (mode == "uir") {
            EXPECT(uir_asked, "RX_VK_DLSS_FG_UIR=1: NGX's UI recomposition is not asked at the feature's creation");
            EXPECT(e.has_ui && !e.has_ui_alpha, "RX_VK_DLSS_FG_UIR=1: DLSS-G is given no UI (the HUD alone, pUI)");
            const Pass* ui = last_ui(hud);
            CHECK(ui && ui->views.size() == 5);
            EXPECT(e.ui.view == ui->views[4] && e.ui.w == 2560 && e.ui.h == 1440 &&
                       e.ui.format == VK_FORMAT_R8G8B8A8_UNORM && !e.ui.rw,
                   "DLSS-G's UI is not the UI pass's output at the back buffer's size, RGBA8");
            // (the UI pass reads this frame as presented, its HUD-less copy, the mask and the HUD layer)
            CHECK(ui->views[0] == mask->views[0] && ui->views[1] == mask->views[4] && ui->views[2] == mask->views[3]);
            const Pass* fit = last_of(hud.fit_pipe_rgba8);
            CHECK(fit && ui->views[3] == fit->views[5] && ui->pc[2] == 2);   // (SDR: the packed RGBA8 layer)
            CHECK(ui->pc[0] == 2560 && ui->pc[1] == 1440 && ui->w == 2560 && ui->h == 1440);
            // (the UI pass's pipeline or image not made: the set is given the HUD-less picture by a feature made again
            // without UI recomposition, not by the one that wants the HUD alone with it (NGX); the HUD alone back: with it)
            refuse_ui(hud, true);
            size_t made = made_features.size();
            CHECK(present());
            EXPECT(evals.back().has_hudless && !evals.back().has_ui && made_features.size() == made + 1 &&
                       !uir_of(made_features.back()),
                   "RX_VK_DLSS_FG_UIR=1, the UI pass failed: the HUD-less picture goes without the HUD alone to a "
                   "feature made with UI recomposition (NGX wants both)");
            refuse_ui(hud, false);
            CHECK(present());
            EXPECT(evals.back().has_ui && uir_of(made_features.back()),
                   "RX_VK_DLSS_FG_UIR=1: UI recomposition not asked again once the HUD alone is back");
            // (the HUD alone coming and going: after kFgUirChangesOff features made again, UI recomposition stays off)
            for (int i = 0; i < 8; i++) {
                refuse_ui(hud, i % 2 == 0);
                CHECK(present());
            }
            made = made_features.size();
            CHECK(present() && present());
            EXPECT(made_features.size() == made && !uir_of(made_features.back()) && !evals.back().has_ui &&
                       evals.back().has_hudless,
                   "RX_VK_DLSS_FG_UIR=1: the HUD alone coming and going makes a feature again and again");
            reset_uir_changes(g);   // (the cap reached on purpose: the cases below with UI recomposition back)
        } else {
            EXPECT(!uir_asked && !e.has_ui && !e.has_ui_alpha,
                   "UI recomposition asked, or a UI given, without RX_VK_DLSS_FG_UIR=1");
        }
    }

    // (a present with no gameplay upscale since (a menu, a movie): no HUD-less picture, not last frame's)
    const size_t evals_before = evals.size();
    CHECK(present(false) && evals.size() == evals_before + 1);
    EXPECT(!evals.back().has_hudless && !evals.back().has_ui, "a present with no copy since is given last frame's HUD-less picture");

    // (FSR 3.1 not asked (RX_VK_FSR_FG=0, a GPU it does not run on): the copies are made for DLSS-G itself)
    fsr3fi::wanted = false;
    const auto picture_copies = [] {
        return std::count_if(copies.begin(), copies.end(), [](const Copy& c) { return c.src == picture.image; });
    };
    const auto copies_before = picture_copies();
    CHECK(present() && evals.size() == evals_before + 2);
    if (mode == "off") {
        EXPECT(picture_copies() == copies_before && !evals.back().has_hudless,
               "RX_VK_DLSS_FG_HUDLESS=0 still copies the picture for DLSS-G, or gives it a HUD-less picture");
    } else {
        EXPECT(evals.back().has_hudless && evals.back().hudless.view == last_mask()->views[4],
               "with AMD FSR 3.1 not asked, DLSS-G is given no HUD-less picture: the copies are made only for FSR 3.1");
    }

    // (the renderer's own Auto, or DLSS FG not making the sets (another maker, before NGX's answer), FSR 3.1 not asked:
    // nothing copied for anyone, as before)
    for (const auto& [now, most] : {std::pair{1, 3}, std::pair{2, 0}}) {
        fg_now = now, fg_most = most;
        const size_t c = copies.size(), p = passes.size();
        framegen_hud_before(cmd, &picture, 0);
        hud_source(cmd, 0, 2560, 1440, 0, 0, 2560, 1440, false);
        EXPECT(copies.size() == c && passes.size() == p,
               "the HUD copies are made with neither FSR 3.1 nor DLSS FG making the frames: memory and GPU time for none");
    }
    fg_now = 2, fg_most = 3;

    // (Native HDR, PQ: the copy is the game's linear picture, not the presented PQ frame. Under the HUD it is encoded again
    // as HDR10 (hudless_pq: PQ of Rec. 2020 at the paper white, as hdr_encode.comp), and given so)
    fsr3fi::wanted = true;
    picture.format = VK_FORMAT_R16G16B16A16_SFLOAT;
    const size_t ui_before = ui_passes(hud);
    CHECK(present(true, true));
    CHECK(present(true, true));
    EXPECT(ui_passes(hud) == ui_before,
           "Native HDR makes the HUD alone (the UI pass would read the HUD-less copy before it is encoded)");
    {
        const Eval& p = evals.back();
        CHECK(p.back.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32);
        if (mode != "off") {
            const Pass* mask = last_mask();
            const Pass* pq = last_pq(hud);
            EXPECT(pq, "Native HDR: no pass encodes the scene under the HUD as the frame is (hudless_pq)");
            EXPECT(p.has_hudless && p.hudless.view == mask->views[4] &&
                       p.hudless.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 && p.hudless.w == p.back.w &&
                       p.hudless.h == p.back.h,
                   "Native HDR: DLSS-G is given no HUD-less picture in the back buffer's format");
            EXPECT(pq->views.size() == 3 && pq->views[0] == mask->views[1] && pq->views[1] == mask->views[2] &&
                       pq->views[2] == mask->views[4] && pc_float(pq, 4) == 203.0f && pq->w == 2560 && pq->h == 1440,
                   "Native HDR: the HUD-less copy is not encoded from this frame's pictures at the paper white");
            EXPECT(!p.has_ui, "Native HDR gives DLSS-G the HUD alone (its UI recomposition is SDR's and Expanded HDR's)");
            {   // (the feature made again for the RGB10A2 back buffer: no UI recomposition asked, no HUD alone comes)
                const Made& f = made_features.back();
                const auto it = f.params.find(NVSDK_NGX_DLSSG_Parameter_UserInterfaceRecompositionEnabled);
                EXPECT(f.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 && it != f.params.end() && it->second == 0,
                       "Native HDR: NGX's UI recomposition is asked at the feature's creation, but no HUD alone is "
                       "given there (NGX wants one with each HUD-less picture)");
            }
            // (a present with no copy since: none, not last frame's)
            CHECK(present(false, true));
            EXPECT(!evals.back().has_hudless, "Native HDR: a present with no copy since is given last frame's HUD-less picture");
            // (the encode's pass not made: none, not the linear copy)
            refuse_pq(hud);
            CHECK(present(true, true));
            EXPECT(!evals.back().has_hudless, "Native HDR: the linear copy is given as HUD-less when its encode was not made");
        } else {
            EXPECT(!p.has_hudless && !last_pq(hud),
                   "RX_VK_DLSS_FG_HUDLESS=0 still encodes or gives a HUD-less picture for DLSS-G in Native HDR");
        }
    }
    picture.format = VK_FORMAT_B10G11R11_UFLOAT_PACK32;
    std::printf("dlssg hudless (%s): ok\n", mode.c_str());
    return 0;
}
'''

FG_OPTIONAL = ("bool dlss_fg_takes_hud(", "bool framegen_hud_wanted(")   # (the fix's: cut where the source has them)
HUD_OPTIONAL = ("bool hud_ui(", "bool hudless_pq(", "const DlssFgHud* hud_for_dlss_fg(")
DLSS_OPTIONAL = ("bool dlss_fg_hudless_wanted(", "bool dlss_fg_uir(")


def fixture(source):
    fg = (source / "gpu/vk/vk_framegen.cpp").read_text(encoding="utf-8")
    dlss = (source / "gpu/vk/vk_dlss.cpp").read_text(encoding="utf-8")
    header = (source / "gpu/vk/vk_dlss.h").read_text(encoding="utf-8")
    decls = block(header, "enum FgSkip {") + ";\n"
    if "struct DlssFgHud {" in header:
        decls += block(header, "struct DlssFgHud {") + ";\n"
    dlss_part = (between(dlss, "struct FgImage {", "/// Whether DLSS-G may run in this process at all") + DLSS_HELPERS +
                 "".join(block(dlss, m) + "\n" for m in DLSS_OPTIONAL if m in dlss) +
                 "".join(block(dlss, m) + "\n" for m in ("bool fg_possible()", "bool fg_chosen()", "bool fg_asked()",
                                                          "int skip(int why)", "int dlss_fg_frames(VkCommandBuffer cmd,")))
    structs = between(fg, "struct Img {", "int64_t now_ns()")
    hud = between(fg, "struct HudState {", "void hud_retire(")
    gate = "".join(block(fg, m) + "\n" for m in FG_OPTIONAL if m in fg)
    gate += between(fg, "struct AutoGuardState {", "bool auto_guard_enabled() {") + block(fg, "bool auto_guard_enabled() {") + "\n"
    hud_functions = "".join(block(fg, m) + "\n" for m in ("void hud_retire(", "void hud_free_dead(", "bool hud_image(",
                                                         "bool hud_layer_wanted(", "bool hudless_wanted(",
                                                         "VkFormat hud_layer_format(", "bool hud_layer(") + HUD_OPTIONAL
                            + ("bool hud_source(", "void framegen_hud_before(") if m in fg or m not in HUD_OPTIONAL)
    record = "".join(block(fg, m) + "\n" for m in ("void fixed_dues(", "ClockPlace fixed_clock(", "int64_t pace_lead(",
                                                  "int64_t fixed_hand_due(", "bool framegen_record("))
    return (SETTINGS_CXX + PREFIX + decls + NGX + DLSS_STUBS + dlss_part + structs + FG_STUBS + gate + hud + hud_functions + record +
            CASES)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cxx", default="g++")
    p.add_argument("--headers", type=Path, required=True)
    p.add_argument("--source", type=Path, default=ROOT)
    a = p.parse_args()
    with tempfile.TemporaryDirectory(prefix="dlssg-hudless-") as temp:
        cpp, exe = Path(temp) / "fixture.cpp", Path(temp) / "fixture.exe"
        cpp.write_text(fixture(a.source), encoding="utf-8")
        # (_CRT_SECURE_NO_WARNINGS: the MSVC CRT's getenv deprecation, as the game's own Windows build passes)
        subprocess.run([a.cxx, "-std=c++20", "-O1", "-Wall", "-Wextra", "-Werror", "-D_CRT_SECURE_NO_WARNINGS",
                        "-Wno-missing-field-initializers",
                        "-Wno-unused-function", "-Wno-unused-parameter", "-Wno-unused-variable",
                        "-Wno-unused-but-set-variable", "-pthread", "-I" + str(a.headers),
                        "-I" + str(a.source / "gpu/vk"), str(cpp), "-o", str(exe)], check=True)
        base = {k: v for k, v in os.environ.items() if k not in SWITCHES}
        for mode, switches in (("default", {}), ("off", {"RX_VK_DLSS_FG_HUDLESS": "0"}),
                               ("uir", {"RX_VK_DLSS_FG_UIR": "1"})):
            subprocess.run([str(exe), mode], check=True, env={**base, **switches}, timeout=60)


if __name__ == "__main__":
    main()
