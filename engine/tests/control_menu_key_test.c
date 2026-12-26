/* (tests/test_control_menu_key.py) host/control_menu_key.h: the control bridge's menu_key names as the Insert menu's keys */
#include "../host/control_menu_key.h"
#include <stdio.h>

static int fails;
static void check(const char *what, int ok) {
    if (!ok) { printf("FAIL %s\n", what); fails++; }
}

int main(void) {
    check("down is VK_DOWN", hos_menu_key_vk("down") == 0x28);
    check("confirm and enter are VK_RETURN", hos_menu_key_vk("confirm") == 0x0D && hos_menu_key_vk("enter") == 0x0D);
    check("back and esc are VK_ESCAPE", hos_menu_key_vk("back") == 0x1B && hos_menu_key_vk("ESC") == 0x1B);
    check("insert is VK_INSERT", hos_menu_key_vk("insert") == 0x2D && hos_menu_key_vk("INS") == 0x2D);
    check("the tabs are Q and E, as the menu reads them", hos_menu_key_vk("tab_prev") == 'Q' && hos_menu_key_vk("TABR") == 'E');
    check("an unknown name is 0", hos_menu_key_vk("jump") == 0 && hos_menu_key_vk("") == 0 && hos_menu_key_vk(NULL) == 0);
    check("names are exact", hos_menu_key_vk("Down") == 0 && hos_menu_key_vk("down ") == 0);
    if (!fails) printf("ok\n");
    return fails != 0;
}
