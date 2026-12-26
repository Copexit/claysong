# Damage taken (`system/damage`)

A system mod.

A Debug tool: how much health Hero loses from a hit, Half, Normal, Double or Quadruple. One last rule of
`rules.damageTaken` scales the hit after the other mods' rules, applied by the game natively where it writes Hero's
life. Half rounds up, so a quarter-heart hit still hurts; healing is never changed, and heart protection (the Cheats
mod's) comes after it.

## Settings and keys

- `damage_taken` (choice, Normal; Debug tab): kept in `longshot_options.ini` (legacy id 55). It works only while the Cheats mod's `debug_tools` is on, and is Normal otherwise.

No keys.

## API and permissions

- `claysong/rules`'s `damageTaken`, under **`state.write`**: the rule changes what a hit takes from Hero's life.
- `claysong/settings`, reading `system/cheats:debug_tools` (mod.toml's `reads`), under **`settings.read`**: the Debug
  tools switch it follows.

## Sites and hooks

None: the rule is applied at the game's own damage sites, with no script running then.

## Testing

```sh
Longshot.exe mod test game/mods/damage
```

## Why it is built in

It replaces a native mod with the same key and row. As a Debug tool, it goes with the Cheats mod's switch.
