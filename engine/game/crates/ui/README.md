# game-ui

The mods' UI in Rust (`claysong/ui`): the ops a mod's reconciler commits, checked whole; its trees and styles; layout by taffy; text shaped by parley and rasterised into an atlas; widgets, focus and input; and each root's draw list, the renderer's contract. The package is `game-ui`.

## Main parts

- The main thread: `ops` (the wire format) and `shadow` (a mod's tree as far as checking a batch needs).
- The UI thread: `core::Core` (synchronous: tests and `mod test` drive it) inside `thread::UiThread`.
- The parts: `style`, `doc`, `layout`, `text`, `atlas`, `canvas`, `icons`, `paint`, `widgets`, `nav`, `input`, `events`, `draw`.
- `examples/`: size and timing measurements.

## Used by / uses

Used by `api`, `longshot-game` and `modtool`. Uses no other crate of ours.

## Tests

```
cargo test -p game-ui
```

See [the UI draw list](../../../docs/dev/reference/ui-draw-list.md) and [docs/modding/ui.md](../../../docs/modding/ui.md).
