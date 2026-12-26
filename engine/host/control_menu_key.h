/* (claysong, tests) the control bridge's menu_key command: a key's name as the Windows virtual key the Insert menu reads
   (gpu/vk/vk_menu.cpp's keys[], through MkwVkHost.take_key_press), the names RX_VK_MENU_SCRIPT's own where it has one.
   0 for a name it does not know. Header-only, so tests/control_menu_key_test.c checks it alone. */
#ifndef HOS_CONTROL_MENU_KEY_H
#define HOS_CONTROL_MENU_KEY_H

#include <string.h>

static inline int hos_menu_key_vk(const char *name) {
    static const struct { const char *name; int vk; } keys[] = {
        {"insert", 0x2D}, {"f1", 0x70}, {"up", 0x26}, {"down", 0x28}, {"left", 0x25}, {"right", 0x27},
        {"back", 0x1B}, {"esc", 0x1B}, {"confirm", 0x0D}, {"enter", 0x0D}, {"delete", 0x2E}, {"backspace", 0x08},
        {"tab_prev", 'Q'}, {"tab_next", 'E'}, {"tab", 0x09}, {"page_up", 0x21}, {"page_down", 0x22}, {"home", 0x24},
        {"end", 0x23}, {"f10", 0x79},
        /* (RX_VK_MENU_SCRIPT's names) */
        {"INS", 0x2D}, {"UP", 0x26}, {"DOWN", 0x28}, {"LEFT", 0x25}, {"RIGHT", 0x27}, {"ESC", 0x1B}, {"ENTER", 0x0D},
        {"TABL", 'Q'}, {"TABR", 'E'},
    };
    for (size_t i = 0; name && i < sizeof keys / sizeof keys[0]; i++)
        if (!strcmp(name, keys[i].name)) return keys[i].vk;
    return 0;
}

#endif
