# Grass (`system/grass`)

A system mod.

How far the short grass blades reach. It was the renderer's (`gpu/vk/grass_distance.h`). The simulated turf around
Hero (#2772: Turf renderer, Turf preset, Density, Reach, Fade start) is the renderer's, its rows system/graphics'
settings; the per-area turf profiles this mod tuned before went with the renderer's old Simulated turf page.

## Settings and keys

- `grass_distance` (choice: Game's, 2x, 3x, 4x, Phone 0.7x, None 0x; Game's; Graphics tab, Detail; None scales every word by 1/1024, the least a hook takes: no blade is handed out). The short blades' radius (22 m) and both
  of their fades (12 to about 20 m) times that factor. `LONGSHOT_SET=system/grass:grass_distance=<0 to 3>` sets it for
  one run (it replaces the switch `RX_VK_GRASS_DISTANCE`, which is gone).

It is kept in `longshot_options.ini` under the key the renderer's row had. No keys.

## API and permissions

A Rust system mod. Grass distance holds six `gfx.programs.scaleConstant` hooks (**`gfx.constants`**), word 75 of the
compute programs `383a566958350efe`'s and `b612216258832b9c`'s `c3` (the radius: the patch picker's 22 m and, where that
one doesn't run, the game's GPU culling's 30 m) and words 46 and 47 of `43ec86f35fd937b9`'s and
`8a8304edb7bdf4bf`'s (the fades, each a reciprocal: `reciprocal`), on the copy the GPU reads; at Game's it holds none,
so the renderer copies nothing. A change sets their factor (`setFactor`).

## Tests

`cargo test -p sysmod-grass` (the hooks' options as the renderer takes them, the row), and
`Longshot.exe mod test game/mods/grass` (the hooks' factor following the setting in the fake game).

## In the game

Grass distance at Game's, 2x and 4x in a field (Overworld Field, Forest Village's tufts): the blades reach that much
further, and the log says `vk: program hooks: program 383a566958350efe c3 word 75 22 -> 88` at 4x.
