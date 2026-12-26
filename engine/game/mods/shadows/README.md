# Shadows (`system/shadows`)

A system mod.

The sun's shadow maps at larger sizes than the game's, and its nearest shadow map kept steady in the world, so the
edges of thin shadows (fences, chains, leaves) do not crawl as the camera moves. Turning it off gives the game its own
shadows from the next frame: nothing is left written.

## Settings and keys

- `shadow_resolution` (choice: Auto, Game's, High (2200), Highest; Auto; Graphics tab, Detail). Highest is the game's 3072
  at 16:9 and narrower and grows with a wider picture (4512 at 21:9, 5120 at 32:9) when the render targets' pool has room for it
  (host/nn_applet.c, host/shadow_res.h); with none it is the game's 3072.
- `shadow_steady_fit` (choice: Off, With Highest, Always; With Highest): where the steady fit of the nearest cascade
  runs.

Both are kept in `longshot_options.ini`. No keys.

Four more, for the run alone (`"store": "run"`, set with `LONGSHOT_SET=system/shadows:<key>=<value>`), on the renderer
through `gfx.programs` (`src/draw.rs`; they were the renderer's switches `RX_VK_SHADOW_BIAS`, `RX_VK_CASCADE_BIAS`,
`RX_VK_MASK_BLEND` and `RX_VK_MASK_RADIUS`):

- `character_shadow_bias` (text, `250000,0`): a depth bias `<units>,<slope>` on the characters' shadow maps (square,
  depth only, 768 and less).
- `sun_shadow_bias` (text, empty): the same on the sun's cascades (past 768); empty is 3,4 past 4096 only, `0,0` none.
- `tree_shadow_smoothing` (slider 0 to 95 %, 0): the tree-shadow pass's mask (`3427a1dbefd5e02c`, its G and B) blended
  with its last result. Off by default (a GPU hang near Overworld Castle with it on, 2026-11-11).
- `tree_shadow_radius` (slider 0 to 4, 0): that history bounded by a (2r+1)^2 neighbourhood.

Two switches, read at start: `HOS_SHADOW_RES` (`0`: Highest stays 3072; `<texels>`: that size at every choice) and
`HOS_SHADOW_SPLITS` (`0`: the game's cascade splits; `<c0>,<c1>`: where cascades 0 and 1 end, in metres). By default
cascade 0 ends at 15 m at 16:9 (12 m at 32:9) and cascade 1 at 45 m (`src/splits.rs`). docs/dev/reference/switches.md
has the rest.

## API and permissions

A Rust system mod. Under **`hooks.unsafe`** it sets handlers on its own sites: they are not outcome sites, and they change
registers and values of the game's code, which only the unsafe tier allows. **`gfx.pipeline`** for the shadow maps'
depth bias (`overridePipeline` by target shape) and **`gfx.afterdraw`** for the mask's smoothing (`blendHistory`).

## Sites and hooks

Its own sites (`sites.toml`): `shadow.cascadeSize` (the map's size), `shadow.fitSplits` (the cascade splits),
`shadow.fitBasis` and `shadow.fitBox` (the steady fit). Each handler is journaled, so the mod's stop takes it away.

## Testing

```sh
cargo test -p sysmod-shadows
Longshot.exe mod check game/mods/shadows
```

## Why it is built in

It keeps the old option's key (56). It needs the unsafe tier, which only a built-in mod gets without the player's code warning.
