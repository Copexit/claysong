// The Insert menu's output (#1633), the Graphics tab's Resolution and upscaling section's first rows: the picture's shape (the
// Aspect ratio), its size (the Output resolution: the game's own, the screen's display modes and the common sizes of their
// shapes, or the player's own, typed in Custom output size, vk_menu.cpp's text field) and the console's Profile. The output
// engine with them: the screen's sizes, the sizes offered, the shapes, the picture each choice makes and the size shown
// (gpu/vk/menu/output.h: what the menu's options file, the bug report, the pipeline share and the upscaler rows use of it).
#include "menu_module.h"

#include "menu/output.h"
#include "upscaler_rows.h"   // (the 3D's size at a share)

#include "../../host/hos_wide_size.h"   // (the widescreen picture's size, as host/hos_main.c works it out)
#include "vk_internal.h"   // (host: its screen)
#ifdef _WIN32
#include <windows.h>
#endif

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>

namespace mkwvk {

#ifdef _WIN32
HWND app_window();   // (vk_main.cpp: the game's window)
#endif
namespace dm = display_modes;
/// The host's screen: the main one, whose shape host/hos_main.c gives a 16:9 Output resolution at the start with ultrawide=1
/// (Windows: the primary's size; Linux: SDL's primary desktop, MkwVkHost.screen_size): false where it is not known
bool host_screen_size(uint32_t* w, uint32_t* h) {
#ifdef _WIN32
    const int sw = GetSystemMetrics(SM_CXSCREEN), sh = GetSystemMetrics(SM_CYSCREEN);
    if (sw > 0 && sh > 0) return *w = (uint32_t)sw, *h = (uint32_t)sh, true;
#endif
    int hw = 0, hh = 0;
    if (host && host->screen_size && host->screen_size(&hw, &hh) && hw > 0 && hh > 0)
        return *w = (uint32_t)hw, *h = (uint32_t)hh, true;
    return false;
}
#ifdef _WIN32
/// The monitor the game's window is on (the nearest), with its size; false before there is a window
bool window_monitor(MONITORINFOEXW& mi) {
    const HWND wnd = app_window();
    mi = {};
    mi.cbSize = sizeof mi;
    return wnd && GetMonitorInfoW(MonitorFromWindow(wnd, MONITOR_DEFAULTTONEAREST), &mi) && mi.rcMonitor.right > mi.rcMonitor.left &&
           mi.rcMonitor.bottom > mi.rcMonitor.top;
}
#endif
/// The screen the Aspect ratio and Output resolution rows mark ("(monitor's)", "(native)"): the one the game's window is on,
/// its size now (a desktop size changed while running is followed: outputs_follow_screen); the host's before there is a
/// window, and on Linux. False where neither is known
bool screen_size(uint32_t* w, uint32_t* h) {
#ifdef _WIN32
    MONITORINFOEXW mi;
    if (window_monitor(mi))
        return *w = (uint32_t)(mi.rcMonitor.right - mi.rcMonitor.left), *h = (uint32_t)(mi.rcMonitor.bottom - mi.rcMonitor.top), true;
#endif
    return host_screen_size(w, h);
}
/// That screen's display modes, each as Windows lists it (every refresh rate and depth: display_modes.h keeps each size once);
/// the primary's before there is a window; none where they are not known (Linux)
std::vector<display_modes::Size> screen_modes() {
    std::vector<display_modes::Size> v;
#ifdef _WIN32
    MONITORINFOEXW mi;
    const wchar_t* device = window_monitor(mi) ? mi.szDevice : nullptr;
    DEVMODEW m{};
    m.dmSize = sizeof m;
    for (DWORD i = 0; EnumDisplaySettingsW(device, i, &m); i++) v.push_back({(uint32_t)m.dmPelsWidth, (uint32_t)m.dmPelsHeight});
#endif
    return v;
}
// The Output resolution's choices: 0 the game's own (2048x1152), then the sizes the main screen offers (display_modes.h: its
// display modes and its own size, each side rounded down to 8, those the game accepts, with the common sizes of the shapes
// they have, 1440p, 4K and 5K at 16:9 on a 1080p screen too, by width then height; HOS_DISPLAY_MODES=<w>x<h>,... for a run;
// where they are not known, the sizes offered before: 1920x1080, 2560x1440, 3840x2160, 5120x1440, 5120x2880), then, last,
// a size of the player's own from longshot_options.ini (output_res=<width>x<height>, host/nn_applet.c hos_output_parse: the
// same rules) when it is none of them. The ini keeps the size, not the choice's number: output_res=3840x2160 (the game's
// own: kGameOutput, menu/output.h)
// (the sizes offered before the screen's: output_res=0 to 5 as saved then, and where the screen's are not known, by width then
// height. longshot-builder share OUTPUTS mirrors it)
constexpr Out kOutputs[] = {{2048, 1152}, {2560, 1440}, {3840, 2160}, {1920, 1080}, {5120, 1440}, {5120, 2880}};
Out outputs_screen{0, 0};   // (the window's screen's size the choices were read for: outputs_follow_screen)
/// A screen's own size among the modes, and its shape at the most pixels a picture of another shape takes when the size itself
/// is past what the game accepts: a 7680x4320 screen is offered scaled down, so its shape is still offered. A 7680x2160
/// 32:9 screen is itself a size the game takes (hos_output_size_valid)
void add_screen_size(std::vector<dm::Size>& modes, uint32_t sw, uint32_t sh) {
    modes.push_back({sw, sh});
    unsigned w = 0, h = 0;
    if (sh && !hos_output_size_valid(sw & ~7u, sh & ~7u)) {
        hos_wide_size(sh, hos_wide_clamp((double)sw / sh), hos_wide_max_px(), &w, &h);
        if (dm::ratio_name({w, h}) == dm::ratio_name({sw, sh})) modes.push_back({w, h});
    }
}
const std::vector<Out>& outputs() {
    static const std::vector<Out> v = [] {
        const char* e = getenv("HOS_DISPLAY_MODES");
        std::vector<Out> o{kGameOutput};
        std::vector<dm::Size> modes = e ? dm::parse_list(e) : screen_modes();
        if (!e) {
            uint32_t sw = 0, sh = 0, hw = 0, hh = 0;
            const bool screen = screen_size(&sw, &sh), host_screen = host_screen_size(&hw, &hh);
            // (no modes but a screen's size (Linux): the sizes offered before, with the screen's)
            if (modes.empty() && (screen || host_screen))
                for (int i = 1; i < (int)std::size(kOutputs); i++) modes.push_back({kOutputs[i].w, kOutputs[i].h});
            if (screen) add_screen_size(modes, sw, sh), outputs_screen = {sw, sh};
            if (host_screen) add_screen_size(modes, hw, hh);   // (the host's shape, which ultrawide=1 gives a 16:9 size)
        }
        for (dm::Size s : dm::with_common(dm::offered(modes)))
            if (!(s.w == kGameOutput.w && s.h == kGameOutput.h)) o.push_back({s.w, s.h});
        if (o.size() == 1) {
            o.insert(o.end(), std::begin(kOutputs) + 1, std::end(kOutputs));
            std::sort(o.begin() + 1, o.end(), [](Out a, Out b) { return a.w != b.w ? a.w < b.w : a.h < b.h; });
        }
        return o;
    }();
    return v;
}
int custom_index() { return (int)outputs().size(); }   // (the player's own size's choice: after the sizes offered)
Out custom_output{0, 0};   // (the player's own size; 0 x 0: none)
// (a screen's sizes found while running, the window moved to another monitor or its desktop size changed: after the player's
// own, so the choices' numbers before them keep their sizes; outputs_follow_screen)
std::vector<Out> output_extras;
int last_choice() { return custom_index() + (int)output_extras.size(); }
int output_choice(int v) {
    const int c = custom_index();
    return v >= 0 && (v < c || (v == c && custom_output.w) || (v > c && v <= last_choice())) ? v : 0;
}
Out output_at(int v) {
    v = output_choice(v);
    const int c = custom_index();
    return v < c ? outputs()[v] : v == c ? custom_output : output_extras[v - c - 1];
}
/// The choice of size w x h: one of the sizes offered (or found since), else the player's own from now on
int output_choice_of(uint32_t w, uint32_t h) {
    for (int i = 0; i < custom_index(); i++)
        if (outputs()[i].w == w && outputs()[i].h == h) return i;
    for (int i = 0; i < (int)output_extras.size(); i++)
        if (output_extras[i].w == w && output_extras[i].h == h) return custom_index() + 1 + i;
    custom_output = {w, h};
    return custom_index();
}
/// output_res= (or a run's, LONGSHOT_SET) to a choice: "<width>x<height>" (each side a multiple of 8, rounded down; at least 640 x 360,
/// at most 5120 x 2880's pixels, 5:4 to 48:9), one of the sizes offered or the player's own (custom_output); the numbers saved
/// before (0 to 5: 2048x1152, 2560x1440, 3840x2160, 1920x1080, 5120x1440, 5120x2880) as those sizes; anything else the game's
/// own (host/nn_applet.c hos_output_parse: the same rules)
int parse_output(const char* text) {
    unsigned w = 0, h = 0;
    if (text && sscanf(text, "%u%*[xX]%u", &w, &h) == 2) {
        w &= ~7u, h &= ~7u;
        if (!hos_output_size_valid(w, h))
            return 0;
        return output_choice_of(w, h);
    }
    const int v = text ? atoi(text) : 0;
    return v >= 1 && v < (int)std::size(kOutputs) ? output_choice_of(kOutputs[v].w, kOutputs[v].h) : 0;
}
dm::Size size_of(Out o) { return {o.w, o.h}; }
/// Every choice there is, in order (the player's own when there is one, then the sizes found while running)
std::vector<int> output_ids() {
    std::vector<int> v;
    for (int i = 0; i <= last_choice(); i++)
        if (output_choice(i) == i) v.push_back(i);
    return v;
}
/// Their sizes, in the same order
std::vector<dm::Size> output_sizes() {
    std::vector<dm::Size> v;
    for (int i : output_ids()) v.push_back(size_of(output_at(i)));
    return v;
}
/// The shapes of the choices, narrowest first: made again only when the player's own size changes (the sizes offered are
/// fixed once read), as the rows ask for them at every frame they are drawn
const std::vector<dm::Shape>& output_shapes() {
    static std::vector<dm::Shape> v;
    static Out made_for{~0u, ~0u};
    static size_t extras = ~size_t(0);
    if (made_for.w != custom_output.w || made_for.h != custom_output.h || extras != output_extras.size())
        v = dm::shapes(output_sizes()), made_for = custom_output, extras = output_extras.size();
    return v;
}
/// The monitor's shape: the main screen's (as host/hos_main.c takes it), when it is one of output_shapes; "" where the screen's
/// size is not known (Linux) or its shape is not offered (a portrait screen): the row then has a Monitor's shape value of its own
std::string monitor_shape() {
    uint32_t sw = 0, sh = 0;
    if (!screen_size(&sw, &sh)) return std::string();
    const std::string name = dm::ratio_name({sw, sh});
    for (const dm::Shape& s : output_shapes())
        if (s.name == name) return name;
    return std::string();
}
/// The Aspect ratio row's values: output_shapes' places, the monitor's own marked; where monitor_shape is not known, one more
/// after them, Monitor's shape (ultrawide=1 with a 16:9 size, as host/hos_main.c takes the screen's shape), as on main
int aspect_monitor_value() { return monitor_shape().empty() ? (int)output_shapes().size() : -1; }
int aspect_last() { return std::max(0, (int)output_shapes().size() - 1 + (aspect_monitor_value() >= 0 ? 1 : 0)); }
/// The shape the Aspect ratio row's value v names (Monitor's shape where the monitor's is not known: 16:9 sizes)
std::string aspect_shape(int v) {
    const std::vector<dm::Shape>& shapes = output_shapes();
    if (shapes.empty() || v == aspect_monitor_value()) return std::string("16:9");
    return shapes[std::clamp(v, 0, (int)shapes.size() - 1)].name;
}
/// The row's value for shape name (16:9's when it is not one of them)
int aspect_index(const std::string& name) {
    const std::vector<dm::Shape>& shapes = output_shapes();
    for (int i = 0; i < (int)shapes.size(); i++)
        if (shapes[i].name == name) return i;
    for (int i = 0; i < (int)shapes.size(); i++)
        if (shapes[i].name == "16:9") return i;
    return 0;
}
/// Whether the row's value v is the monitor's shape: the window's screen's, marked "(monitor's)"
bool aspect_is_monitors(int v) {
    const std::string m = monitor_shape();
    return m.empty() ? v == aspect_monitor_value() : aspect_shape(v) == m;
}
/// The host's screen's shape when it is one of output_shapes ("" otherwise): what ultrawide=1 gives a 16:9 size at the start
std::string host_shape() {
    uint32_t w = 0, h = 0;
    if (!host_screen_size(&w, &h)) return std::string();
    const std::string name = dm::ratio_name({w, h});
    for (const dm::Shape& s : output_shapes())
        if (s.name == name) return name;
    return std::string();
}
/// Whether the row's value v is saved as ultrawide=1: the host's shape (a 16:9 size then takes it at the next start, as it
/// shows), or Monitor's shape where the monitor's is not known. The same as the mark where the window is on the host's screen
bool aspect_follows_host(int v) {
    if (v == aspect_monitor_value()) return true;
    const std::string h = host_shape();
    return h.empty() ? aspect_is_monitors(v) : aspect_shape(v) == h;
}
/// The Aspect ratio row's value for Output resolution choice v: a size of a shape of its own is that shape; a 16:9 one is the
/// monitor's shape when ultrawide (0 or 1, as host/hos_main.c started with it) follows the monitor, else 16:9
int aspect_of_choice(int v, int ultrawide) {
    const Out o = output_at(v);
    if (hos_output_own_shape(o.w, o.h)) return aspect_index(dm::ratio_name(size_of(o)));
    if (ultrawide != 1) return aspect_index("16:9");
    const std::string h = host_shape(), m = monitor_shape();   // (the shape the host gives it: its screen's)
    return !h.empty() ? aspect_index(h) : m.empty() ? aspect_monitor_value() : aspect_index(m);
}
int aspect_started = -1;   // (the Aspect ratio row's value at the start, from the size the run started with: outputs_sync)
/// The picture an Output resolution choice makes: a size not 16:9 (the Aspect ratio row's 21:9, 16:10, 4:3...) takes its own
/// shape; a 16:9 one, at the monitor's own Aspect ratio, the screen's. Both keep at most hos_wide_max_px() pixels, unless the
/// choice is already that shape and a size the game accepts (7680x2160), matching host/hos_main.c at startup
/// (host/hos_wide_size.h hos_wide_picture); otherwise the 16:9 output. The game's own choice (0) as the game draws it,
/// its 2048x1152 widened the same way (2728x1152 at a 5120x2160 screen's 21:9). *native: the screen's own size
Out picture_for(int v, bool* native) {
    v = output_choice(v);
    Out o = output_at(v);
    uint32_t sw = 0, sh = 0;
    if (native) *native = false;
    const bool own = hos_output_own_shape(o.w, o.h);
    screen_size(&sw, &sh);
    uint32_t hw = 0, hh = 0;
    const bool have_host = host_screen_size(&hw, &hh);
    if (!settings_start().handheld_profile && (own || aspect_follows_host(opts.ultrawide))) {
        const double want = own ? (double)o.w / o.h : have_host ? (double)hw / hh : 0.0;   // (the host's screen: hos_main.c)
        const double game = 16.0 / 9.0;
#ifdef __ANDROID__
        const bool narrow_ok = want >= 0.8;
#else
        const bool narrow_ok = want > 1.0;
#endif
        if (want > game * 1.01 || (narrow_ok && want < game * 0.99)) {
            unsigned w = 0, h = 0;
            hos_wide_picture(o.w, o.h, hos_wide_clamp(want), hos_wide_max_px(), &w, &h);
            o = Out{w, h};
        }
    }
    if (native && v && !settings_start().handheld_profile) *native = sw && o.w == (sw & ~7u) && o.h == (sh & ~7u);
    return o;
}
Out shown_output() {
#ifdef __ANDROID__
    static const bool direct_native = env_on("RX_VK_DIRECT_NATIVE_OUT") ||
                                      (env_on("HOS_RENDER_SCREEN_ASPECT") && env_on("HOS_NATIVE_HUD"));
    if (direct_native) {
        uint32_t sw = 0, sh = 0;
        if (host_screen_size(&sw, &sh) && sw >= 480 && sh >= 320) return Out{sw & ~7u, sh & ~7u};
    }
#endif
    return settings_start().handheld_profile ? Out{1536, 864} : picture_for(opts.output_res);   // (the real picture)
}
// The size the game draws the 3D at for a fixed scale of its output, a twelfth of it (upscaler_rows.h share_size)
int twelfths(float scale) { return upscaler_rows::twelfths(scale); }
void game_size(float scale, uint32_t& w, uint32_t& h) {
    const Out o = shown_output();
    upscaler_rows::share_size(o.w, o.h, scale, w, h);
}
/// The 3D's size at Render resolution value v under the Upscaler now, at the picture shown (upscaler_rows.h render_size)
bool render_size_of(int v, uint32_t& w, uint32_t& h) {
    const Out o = shown_output();
    return upscaler_rows::render_size(upscaler(), v, o.w, o.h, w, h);
}

/// The Aspect ratio's values for the capabilities: each its shape, and which is the monitor's own
void menu_caps_output(LsCapabilities* out) {
    out->n_aspects = 0, out->aspect_monitors = 0;
    for (int v = 0; v <= aspect_last() && out->n_aspects < LS_CAPS_LIST; v++) {
        const bool unknown = v == aspect_monitor_value();
        snprintf(out->aspects[out->n_aspects], LS_CAPS_NAME_BYTES, "%s", unknown ? "" : aspect_shape(v).c_str());
        if (unknown || aspect_is_monitors(v)) out->aspect_monitors |= (uint16_t)(1u << out->n_aspects);
        out->n_aspects++;
    }
}

} // namespace mkwvk
