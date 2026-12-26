# Button prompts (`system/prompts`)

A system mod, always on: the button prompts' textures and layouts changed where the game keeps them while it runs
(#2434).

The host builds the prompts' files at the start (`host/prompts.c`: the face, the controls, the files served from
`cache/prompts/`) and chooses the runs a change writes. This mod owns what reaches the game's memory:

- `base.rs`: what the builder keeps of the game's files (`prompts/<file>.base`) and the patch of a file as it streams
  out of the RomFS (the files served).
- `live.rs`: the textures' memory pool, known by bytes no run writes, from the host's events as the game makes and
  finalizes its NVN memory pools (`game_prompts_pool`, `game_prompts_pool_gone`, from `host/nvn_native.c`); the
  layouts where the host found them; a change's runs written there, the game's own bytes put back first.

The swap is GPU data with no guest code point, so it is no site: the host's memory-pool HLE tells the mod.

The texts' icons (the font, the text boxes' codes) are the core's engine callbacks on `text.boxDraw`,
`text.boxLayout` and `font.glyphRender` (`game/crates/game-core/src/prompts.rs`).

## Settings

None of its own. The Button prompts row is the Controls mod's (`button_prompts`); the host reads it.

## API and permissions

A Rust system mod with no site and no permission: the host's events reach it through `game.h`
(`longshot-game/src/sysmods.rs`).

## Testing

```sh
cargo test -p sysmod-prompts
Longshot.exe mod check game/mods/prompts
```
