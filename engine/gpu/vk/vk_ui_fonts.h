// (claysong) The overlays' three fonts (vk_paint.cpp loads them for the renderer's own drawing), apart from the renderer's
// headers: vk_ui_theme.h's drawing needs only these.
#pragma once

namespace mkwvk::paint {
class Font;
}

namespace mkwvk::ui {

struct Fonts {
    paint::Font* body = nullptr;      // (rows, help, prompts)
    paint::Font* strong = nullptr;    // (the selected row, values, buttons)
    paint::Font* heading = nullptr;   // (tabs, titles, the wordmark)
};

} // namespace mkwvk::ui
