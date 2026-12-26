// The simulated turf around Hero (#2772): the renderer's own turf population (sim_turf_population.h, vk_draw.cpp), which
// takes Hero's place from the game side (MkwVkHost.turf_actor_position). Its settings are system/graphics' (game/mods/
// graphics/mod.toml, the sim_turf_actor_* rows of the Simulated turf page: game/mods/menu layout.ts), offered where the
// renderer can draw it (LS_CAP_SIM_TURF: sim_turf_pools_available); the Turf preset and the rows it sets are the game's
// rules (game/crates/api/src/settings/sim_turf.rs). The renderer takes the game's settings here (MENU_SETTINGS).
#include "menu_module.h"
#include "menu/sim_turf.h"
#include "sim_turf_population.h"

#include <algorithm>
#include <atomic>

#include "menu/settings_apply.h"   // (#2434: MENU_SETTINGS)
#include "vk_internal.h"

namespace mkwvk {
namespace {
using namespace sim_turf_population;

int turf_density = sim_turf_population::default_density;
int turf_reach = sim_turf_population::default_reach;
int turf_fade_start = sim_turf_population::default_settings.fade_start;
int turf_renderer = 0;
std::atomic<bool> turf_actor_selected{false};

void select_turf_renderer(int renderer) {
    turf_actor_selected.store(renderer == 1, std::memory_order_relaxed);
}

void sim_turf_sync_options() {
    settings_key.store(pack_settings({turf_density, turf_reach, turf_fade_start}), std::memory_order_relaxed);
}
} // namespace

void sim_turf_init_options() {
    select_turf_renderer(turf_renderer);
    sim_turf_sync_options();
}

bool sim_turf_actor_selected() { return turf_actor_selected.load(std::memory_order_relaxed); }

// (the game's snapshot: the renderer chosen and the three values the turf is drawn with (in their ranges: the game's,
// sim_turf_population.h's maxima); they apply live, the renderer's first switch to Claysong's preparing the turf's shaders)
MENU_SETTINGS(sim_turf, "sim_turf_actor_renderer", "sim_turf_actor_blades", "sim_turf_actor_reach",
              "sim_turf_actor_fade_start") {
    take_setting(turf_renderer, now.sim_turf_actor_renderer);
    take_setting(turf_density, now.sim_turf_actor_blades);
    take_setting(turf_reach, now.sim_turf_actor_reach);
    take_setting(turf_fade_start, now.sim_turf_actor_fade_start);
    select_turf_renderer(turf_renderer);
    sim_turf_sync_options();
}
} // namespace mkwvk
