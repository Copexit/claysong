# Misbehaving: a test mod, never to be published

> **This is not an example to follow, and not a mod to install or publish.** It breaks the modding API's rules on
> purpose, so that its tests can check the fake game turns each misdeed into the fault the docs promise, and goes on.
> Its `mod.toml` says so in a field of its own (`x-test-only`) and has no `license`, which the portal requires.

**It is TypeScript, as every example is, and its wrong calls are marked so**: it passes the API wrong types
(`has(42)`, `flags.has()` with no argument, `player.set({ mana: 1 })`, an assignment to the frozen module), which the type
check (`Longshot.exe mod check --types`) and the editor refuse, and those calls are exactly what its tests are for. Each carries a `// @ts-expect-error` saying
what the types catch: the type check passes only while they still catch it, and the game, which strips the types and checks
none, runs each wrong call as written. (An option `on()` does not have, `update.on(fn, { once: true })`, the
types let through: `SubscribeOptions` is an empty object type, and the game's `ArgumentError` is what refuses it.)

Each update, the mod does what the name of Hero's map says (the tests pick the map):

| Map | Misdeed | What it becomes |
|---|---|---|
| (the test revokes `state.read`) | `update.on()` without its permission | `PermissionError` naming `state.read`; the mod does not start |
| `misbehave-flood` | 150 log lines in one frame | no error: the first 100 are kept, the rest dropped, and once the second is over the log says `50 log lines dropped` |
| `misbehave-loop` | a listener that never returns | cut off after 2 s: a `Timeout` fault, and the next frames run normally |
| `misbehave-wrong-type` | `has(42)` | `ArgumentError`: the feature must be a string |
| `misbehave-unknown-feature` | `has("player.state.mana")` | no error: `false`, as for a feature of a newer API (the types list this version's names, so TypeScript marks it) |
| `misbehave-no-argument` | `flags.has()` | `ArgumentError`: it takes 1 argument |
| `misbehave-lone-surrogate` | `log.info("\uD83D")` | `ArgumentError`: not well-formed text; nothing logged |
| `misbehave-bad-option` | `update.on(fn, { once: true })` | `ArgumentError`, naming the option API 0.1 does not have |
| `misbehave-assign` | `game.state = ...` on the module's object | a `TypeError`: the API's objects are frozen |
| `misbehave-throw` | a listener that throws | a fault carrying the mod's own error |
| `misbehave-write-denied` | `flags.set("Sequence_IsChildhood", 0)`, a flag on the deny list | `WriteRefusedError` (`reason` `deny`); the flag untouched |
| `misbehave-write-too-much` | `player.set({ rupees: 1, life: maxLife + 4 })` | `ArgumentError`, naming the range: refused, not clamped, and the rupees not written either (all or nothing) |
| `misbehave-write-no-field` | `player.set({ mana: 1 })` | `ArgumentError`: a field `PlayerChanges` does not have |
| `misbehave-write-enum` | `flags.set` on a flag the test makes an enum | `WriteRefusedError` (`reason` `kind`): a kind no mod writes |
| `misbehave-write-overflow` | `flags.set` of a counter to 2^31 | `ArgumentError`: past its 32 bits |
| `misbehave-write-paused` | `flags.set` with the game paused, logging what it returns | no error: `false`, nothing written (in play: `true`, made after update); with `state.write` revoked, `PermissionError` first |

The fault count is checked with a lenient fake game (`strict: false`, as the game counts): three faults in a minute
stop the mod (and a stopped mod gets no more frames), three spread over more than a minute do not, and every kind of
fault above counts.

**A non-finite number** (`NaN`, an infinity) cannot be passed by a mod in API 0.1: no function takes a number. The
tests show the check where it applies today, on the test's own `setPlayer` and `setState`; a mod-side case comes with
the first function that takes a number.

Run the tests from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a
fake game; or `Longshot.exe mod test` in this folder); the endless loop takes 2 s:

```sh
Longshot.exe mod test docs/modding/examples/misbehaving
```

It is TypeScript, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.ts](src/main.ts) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
