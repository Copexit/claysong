#include "menu/caps_name.h"   // (a name cut on a UTF-8 character's boundary)
#include "menu_module.h"
#include "reshade/fx_builtin.h"

#include "menu/reshade.h"
#include "reshade/fx_runtime.h"
#include "vk_menu_hit.h"
#include "vk_ui_theme.h"
#include "menu/settings_apply.h"

namespace mkwvk {
namespace {

// (the User preset file row: 1 + its file's place in user_names, 0 none. The file itself is reshade/selected.txt, the
// runtime's: this number only places the row on it, filled from that file when the row is first shown, so the line save()
// writes for it is never what the row shows)
int user_pick = 0;

const std::vector<const char*>& preset_choices() {
    static const auto choices = [] {
        // (in the order of their numbers, fx_builtin.h: the Clarity looks last)
        std::vector<const char*> values{"Off", "Warm", "Cool", "User", "HDR Vibrance", "Depth View", "Depth Haze"};
        for (const auto& preset : reshade::clarity_presets) values.push_back(preset.name);
        return values;
    }();
    return choices;
}

std::vector<std::string> user_names;
enum CompareControl { Enabled, Back, Preset, UserFile };
struct Comparison {
    bool open = false;
    bool enabled = true;
    CompareControl focus = Enabled;
    int preset = 1;
    bool files_scanned = false;
    std::vector<std::string> files;
    size_t file = 0;

    bool has_user_row() const { return preset == reshade::user_preset; }
};
Comparison comparison;

void preview_preset() {
    std::string name;
    if (comparison.has_user_row()) {
        if (!comparison.files_scanned) {
            comparison.files = reshade::user_presets();
            const auto current = std::ranges::find(comparison.files, reshade::user_selection());
            if (current != comparison.files.end()) comparison.file = current - comparison.files.begin();
            comparison.files_scanned = true;
        }
        if (!comparison.files.empty()) name = comparison.files[comparison.file];
    }
    reshade::preview_select(comparison.preset, std::move(name));
    logf("vk: ReShade comparison preset %d, user file %zu/%zu", comparison.preset,
         comparison.has_user_row() && !comparison.files.empty() ? comparison.file + 1 : 0,
         comparison.has_user_row() ? comparison.files.size() : 0);
}

void start_comparison() {
    comparison = {};
    comparison.open = true;
    comparison.enabled = opts.reshade != 0;
    comparison.preset = std::clamp(opts.reshade, 1, reshade::last_builtin_preset);
    reshade::preview_bypass(!comparison.enabled);
    preview_preset();
    logf("vk: ReShade comparison opened");
}

bool user_listed = false;   // (user_names read: at the row's first showing, then again by each Rescan)

void list_user_presets() {
    user_names = reshade::user_presets();
    const auto current = std::ranges::find(user_names, reshade::user_selection());
    user_pick = current == user_names.end() ? 0 : static_cast<int>(current - user_names.begin()) + 1;
    user_listed = true;
}

void scan_presets() {
    list_user_presets();
    if (opts.reshade == reshade::user_preset) reshade::select(reshade::user_preset);
}

void user_picked(int choice) {
    if (choice > 0 && static_cast<size_t>(choice) <= user_names.size()) {
        reshade::select_user(user_names[choice - 1]);
        if (opts.reshade == reshade::user_preset) reshade::select(reshade::user_preset);
    }
}


}  // namespace

namespace reshade_menu {

bool comparing() { return comparison.open; }

bool update_comparison(int horizontal, int vertical, bool confirm, bool cancel, const menu_hit::Hit& click) {
    auto next = comparison.focus;
    const bool clicked = click.part == menu_hit::kButton && click.index >= Enabled &&
                         click.index <= (comparison.has_user_row() ? UserFile : Preset);
    if (clicked) {
        next = static_cast<CompareControl>(click.index);
        horizontal = click.side;
        confirm = true;
    } else if (vertical) {
        const int rows = comparison.has_user_row() ? 3 : 2;
        const int row = next >= Preset ? next - Preset + 1 : 0;
        const CompareControl first[] = {Enabled, Preset, UserFile};
        next = first[(row + vertical + rows) % rows];
        horizontal = 0;
    } else if (horizontal && next < Preset) {
        next = horizontal > 0 ? Back : Enabled;
    }
    if (cancel || (confirm && next == Back)) {
        comparison.open = false;
        reshade::preview_end(opts.reshade);
        logf("vk: ReShade comparison closed");
        return true;
    }
    const bool moved = next != comparison.focus;
    comparison.focus = next;
    if (next == Enabled && confirm) {
        comparison.enabled = !comparison.enabled;
        reshade::preview_bypass(!comparison.enabled);
        logf("vk: ReShade comparison: %s", comparison.enabled ? "Enabled" : "Disabled");
        return true;
    }
    if (next == Preset && horizontal) {
        const int count = reshade::last_builtin_preset;
        comparison.preset = 1 + (comparison.preset - 1 + horizontal + count) % count;
        preview_preset();
        return true;
    }
    if (next == UserFile && horizontal && comparison.files.size() > 1) {
        const size_t count = comparison.files.size();
        comparison.file = (comparison.file + (horizontal > 0 ? 1 : count - 1)) % count;
        preview_preset();
        return true;
    }
    return moved;
}

void draw_comparison(ui::Ctx& c, menu_hit::Map& hits) {
    const float s = c.s, width = std::min(660.0f * s, c.w - 2 * c.safe);
    const float row = 34 * s, gap = 5 * s;
    const float height = (row + gap) * (comparison.has_user_row() ? 3 : 2) + gap;
    const float x = (c.w - width) * 0.5f, y = c.h - c.safe - height;
    const ui::Vec2 start(x, y), end(x + width, y + height);
    c.d->AddRectFilled(start, end, ui::kBox, 4 * s);
    c.d->AddRect(start, end, ui::kEdge, 4 * s);
    hits.clear(start.x, start.y, end.x, end.y);
    c.d->PushClipRect(start, end, true);
    auto control = [&](CompareControl id, ui::Vec2 a, ui::Vec2 b, const char* label, bool arrows = false) {
        const bool focused = id == comparison.focus;
        if (focused) ui::gold(c, a, b);
        else c.d->AddRectFilled(a, b, ui::kCellName);
        c.d->AddRect(a, b, focused ? ui::kGoldHi : ui::kEdge, 0, std::max(1.0f, s));
        const ui::Col ink = focused ? ui::kGoldInk : ui::kInk;
        const float arrow = arrows ? std::min(38 * s, (b.x - a.x) * 0.22f) : 0;
        c.d->PushClipRect(ui::Vec2(a.x + arrow, a.y), ui::Vec2(b.x - arrow, b.y), true);
        ui::text_mid_centre(c, c.f.strong, 16 * s, (a.x + b.x) * 0.5f, (a.y + b.y) * 0.5f,
                            ink, label);
        c.d->PopClipRect();
        hits.add(a.x, a.y, b.x, b.y, menu_hit::kButton, id);
        if (arrows) {
            const float mid = (a.y + b.y) * 0.5f;
            ui::text_mid_centre(c, c.f.strong, 18 * s, a.x + arrow * 0.5f, mid, ink, "<");
            ui::text_mid_centre(c, c.f.strong, 18 * s, b.x - arrow * 0.5f, mid, ink, ">");
            hits.add(a.x, a.y, a.x + arrow, b.y, menu_hit::kButton, id, -1);
            hits.add(b.x - arrow, a.y, b.x, b.y, menu_hit::kButton, id, 1);
        }
    };
    const float top = y + gap, middle = x + width * 0.5f;
    control(Enabled, {x + gap, top}, {middle - gap * 0.5f, top + row},
            comparison.enabled ? "Enabled · On" : "Enabled · Off");
    control(Back, {middle + gap * 0.5f, top}, {end.x - gap, top + row}, "Back");
    const float second = top + row + gap;
    control(Preset, {x + gap, second}, {end.x - gap, second + row}, preset_choices()[comparison.preset], true);
    if (comparison.has_user_row()) {
        const float third = second + row + gap;
        const auto& files = comparison.files;
        const char* label = files.empty() ? "No user presets" : files[comparison.file].c_str();
        control(UserFile, {x + gap, third}, {end.x - gap, third + row}, label, files.size() > 1);
    }
    c.d->PopClipRect();
    if (comparison.enabled && (!comparison.has_user_row() || !comparison.files.empty())) {
        const auto status = reshade::status();
        if (!status.empty() && !status.starts_with("Ready")) {
            const ui::Vec2 a(x, y - 28 * s), b(end.x, y - gap);
            c.d->AddRectFilled(a, b, ui::kBox, 4 * s);
            c.d->PushClipRect(a, b, true);
            ui::text_mid_centre(c, c.f.body, 13 * s, middle, (a.y + b.y) * 0.5f, ui::kSoft, status.c_str());
            c.d->PopClipRect();
        }
    }
}

}  // namespace reshade_menu


// (#2434: the preset, then the user's file, from the game's snapshot, in that order as the rows had them)
MENU_SETTINGS(reshade, "reshade_preset", "reshade_user_pick") {
    // (the presets this build has, and the user's file a place in the files listed now: the renderer's lists)
    if (take_setting(opts.reshade, std::clamp(now.reshade_preset, 0, reshade::last_builtin_preset)))
        reshade::select(opts.reshade);
    if (take_setting(user_pick, std::clamp(now.reshade_user_pick, 0, static_cast<int>(user_names.size())))) user_picked(user_pick);
}

// (#2434: its buttons by their keys, apart from the rows: the game's typed press)
MENU_PRESS(reshade_compare, "reshade_compare", false) { start_comparison(); }
MENU_PRESS(reshade_rescan, "reshade_rescan", false) { scan_presets(); }

/// The User preset file's files, in its order, for the capabilities
void menu_caps_reshade(LsCapabilities* out) {
    if (!user_listed) list_user_presets();
    out->n_reshade_files = 0;
    for (const std::string& n : user_names) {
        if (out->n_reshade_files >= LS_CAPS_LIST) break;
        caps_name(out->reshade_files[out->n_reshade_files++], LS_CAPS_NAME_BYTES, n.c_str());
    }
}

}  // namespace mkwvk
