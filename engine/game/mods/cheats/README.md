# Cheats (`system/cheats`)

A system mod.

The Debug tab's tools (heart protection, no-clip flight, a free camera, movement speed, marking and returning to a
position, the clock, pouch amounts, teleports, switching age, the inventory) and the mods' Atmosphere cheat files.
Each mod that was on at the start may hold `cheats/<build id>.txt`. Its data cheats run in a VM modelled on
Atmosphere's dmnt (opcodes 0 to A and C0 to C3) at every frame while their switch is on. A cheat that writes the game's
code is listed as not supported: the code is compiled ahead of time (an ExeFS patch can do it).

## Settings and keys

The Debug tab's rows: `debug_tools` (toggle, off), which the other rows and other mods (`system/damage`) follow;
`heart_protection`, `no-clip_flight`, `free_camera` (toggles, off); `movement_speed` (1x to 3x, 1x); `clock_hour`
(12:00) with `set_time`; `pouch_item` and `pouch_change` with `change_quantity`; `teleport_to` with `teleport`;
`switch_age`; `mark_position` and `return_to_mark`; the `inventory_*` choices and `inventory_amount`. Buttons do their
action when pressed. The cheats' own switches are kept in the mod's storage, by each cheat's key.

## API and permissions

A Rust system mod.
- **`memory.read`** and **`memory.write`**: the cheat VM and the cheats read and write the game's memory.
- **`input.read`**: cheats conditioned on the buttons held.
- **`storage`**: each cheat's switch.

## Sites and hooks

None.

## Testing

```sh
cargo test -p sysmod-cheats
Longshot.exe mod check game/mods/cheats
```

## Why it is built in

It replaces `host/cheats.c` and the cheat rows of `gpu/vk/vk_menu.cpp`. Raw memory access is of the unsafe tier, which a built-in mod holds without the player's code warning.
