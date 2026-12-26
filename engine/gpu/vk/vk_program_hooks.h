// (claysong) The mods' program hooks in the renderer (game/game.h's game_program_hooks, MkwVkHost version 72; the game side's
// gfx.programs): the current table (program_hooks.h's, taken once a present when the list's generation moved), the watched
// programs' draws marked and reported, and what the draw path asks of it. Nothing is asked of a draw while no mod has a hook:
// program_hooks_now() is one relaxed load. The rules: docs/dev/reference/architecture.md#program-hooks
#pragma once

#include <cstdint>

#include "program_hooks.h"

namespace mkwvk {

/// Once a present (vk_replay.cpp do_present, beside fx_poll), on the thread that presents: the watched programs' presents
/// since their last draw told to the game side, then the newest list taken when its generation moved
void program_hooks_poll();
/// The table now (null: no hook). A table is kept 16 generations after it was current: a draw that took it may use it
/// for its whole recording
const program_hooks::Table* program_hooks_now();
/// Program key drawn or dispatched now (a watched program's last draw: any thread; nothing with none watched)
void program_hooks_drawn(uint64_t key);

} // namespace mkwvk
