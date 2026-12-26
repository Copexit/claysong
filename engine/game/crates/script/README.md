# script

Script mods: the `Engine` trait between the API and an interpreter, QuickJS-ng behind its own small bindings, budgets and faults, TypeScript compiled by oxc, and source maps.

## Main parts

- `engine`: `Engine` and `Runtime`; `host`: `QuickJsHost`, the engine as the loader drives it; `content`: `ContentModules`.
- `runtime`: one mod's QuickJS-ng runtime (`QuickJs`, `QjsRuntime`), its budgets and faults; `limits`, `budget`, `error`, `watchdog`.
- `modules`, `natives`, `ts`, `sourcemap`, `worker`, `testing`.

## Used by / uses

Used by `longshot-game` and `modtool`. Uses `api`, `game-sites` and `host-sys`.

## Tests

```
cargo test -p script
```

See [game/DESIGN.md](../../DESIGN.md) ("The script engine") and [the sandbox](../../../docs/dev/reference/sandbox.md).
