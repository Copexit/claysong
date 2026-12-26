# Widescreen UI (`system/widescreen`)

A system mod.

The game on a wide or ultrawide screen: its picture at the screen's shape, the HUD laid out for it, the menus kept in
the middle 16:9 or extended to the screen's edges, movies and their sides, the pause menu's background and the area
title card reaching the picture's sides. While it is off, the game is drawn as it shipped.

## Settings and keys

Graphics tab:
- `ultrawide_menus` (choice: Full width, Centred with blurred sides, Centred with black bars, Extended; Centred, blurred
  sides).
- `hud_layout` (choice: Screen's edges, Middle 16:9, Custom; Screen's edges).
- Custom placement: `hud_health_x`/`_y`/`_scale`, `hud_buttons_x`/`_y`/`_scale`, `hud_minimap_x`/`_y`/`_scale`
  (offsets 0, scales 100), and `reset_hud_placement`.

The HUD toggle's key reaches it through the host.

## API and permissions

A Rust system mod. Under **`hooks.unsafe`** it handles its own sites, which change the game's sizes, ratios and UI
panes. The host reaches it through `game.h` at its start (`set_picture`), each present, the HUD screens' update and the
HUD toggle.

Under **`gfx.seen`** it watches the item wheel's background (`gfx.programs.watch`, `seen`; `src/sides.rs`); whether
the frame drew the world is the scene mod's (`system/scene`). A frame that draws neither is a menu (the pause and
system menus, the map, a loading screen, a movie): with Centred menus the renderer shows the middle 16:9's sides
blurred or black then, and at no other time. Each present it tells the renderer those sides (`game.h`'s
`GameWideSides`); the renderer knows no program and no menu. Without either watch there are no sides.

## Sites and hooks

Its own sites (`sites.toml`): the `wide.*` sites (output and scene sizes, camera and projection ratios, clearance, HUD, bubble, movie, save picture) and the `ui.*` sites (panes' dirtiness, parents, placement and size, picture constants and draw, layout built).

## Testing

```sh
cargo test -p sysmod-widescreen
Longshot.exe mod check game/mods/widescreen
```

## Why it is built in

It replaces `host/hos_wide_ui.c`, the C widescreen sites, the widescreen part of `host/hos_main.c` and the renderer's menu sides, and the host calls into it each present.
