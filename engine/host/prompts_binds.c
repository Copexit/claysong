/* (claysong) The controls the button prompts follow (host/prompts.c), as the Controls page sets them (host/nn_hid.c's
   hos_binding). tests/test_prompt_current_binds.py compiles this file. */
#include "prompts_parts.h"

_Static_assert(BINDS == GAME_PROMPTS_BINDS, "game.h's controls for the prompts are these");

/* the first key bound to Switch button b (a Windows key code, the second slot's when the first is clear), 0 none */
static int first_key(int b) {
    int k = hos_binding(HOS_BIND_KEY, b, 0);
    if (k <= 0 || k > 0xFF) k = hos_binding(HOS_BIND_KEY, b, 1);
    return k > 0 && k <= 0xFF ? k : 0;
}

/* the controls now (BINDS: hos_binding's, as the Controls page sets them): the pad input bound to each Switch button, then its
   first key, then the first key of each way the keys move */
void hos_prompts_current_binds(int *bind) {
    for (int b = 0; b < HOS_SW_N; b++) bind[b] = hos_binding(HOS_BIND_PAD, b, 0), bind[HOS_SW_N + b] = first_key(b);
    for (int m = 0; m < 4; m++) bind[BUTTON_BINDS + m] = first_key(HOS_KEY_MOVE_UP + m);
}
