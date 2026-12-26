# Scene (`system/scene`)

A system mod.

Whether the frame drew the game's 3D world. It watches the world's lighting composite (`gfx.programs.watch`,
`seen`), drawn in every frame of play and in no menu, map, loading screen or movie, and the game side gives the
result to the renderer each present (`game.h`'s `GameWideSides.world`): the output effects' `worldDrawn` param and
their `when` (`world`, `noWorld`). The widescreen mod's menu sides read it too. With no renderer that takes program
hooks, the world counts as drawn.

## API and permissions

A Rust system mod, under **`gfx.seen`**. No settings, no sites.

## Testing

```sh
cargo test -p sysmod-scene
```

## Why it is built in

The renderer knows no program of the game's: this was `vk_draw.cpp`'s `world_drawn_at`.
