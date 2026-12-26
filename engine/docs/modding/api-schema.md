# The API schema

How Claysong's modding API is defined and what is made from it. For contributors; mod authors want
[the author's guide](scripting.md). The design is the wiki's
[Modding API Spec](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Spec) (sections 7.1, 9, 12.4 and
13 above all); this page is milestone M4's pieces 1 and 2 of the
[Plan](https://git.upstream.invalid/ClaysongDev/Claysong/wiki/Modding-API-Plan): the schema with its generator, and the
fake game with `Longshot.exe mod test`.

> **Status:** the schema, the generator and the fake game (pieces 1 and 2), and in the game the QuickJS-ng runtime and
> the loader of script mods (pieces 3 to 5), in Rust under `game/crates/` ([below](#layout); game/DESIGN.md has the
> crates' design). Every namespace's service is a file of `game/crates/api/src/services/` (`api::services`), one
> `impl` of the generated trait each, on the one `Services` value the runtime owns. `game.flags`, `game.state` and
> `player` (`api::services::game`) read the game through the `game-core` crate (`game_core::flags`, `game_core::state`, `game_core::player`);
> a field no service reads has its feature absent (`api::services::features`; `timeOfDay`, `velocity` and `maxRupees`
> are read since 2026-11-20, from the game's code:
> [game-events.md](../dev/reference/game-events.md#the-time-of-day-the-wallet-and-links-velocity)).
> `claysong/storage` is `api::storage` (the files and their writer thread) with its service in
> `api::services`' `store.rs`: three namespaces binding one interface, `Store`. Writes (M7 piece 1: `game.flags.set`
> and `player.set`, behind `state.write`) are `api::services::writes`', checked at the call and made after `update`,
> with their rules in the schema ([below](#the-write-rules); [writes.md](writes.md)). `claysong/input` and
> `claysong/camera` (M7 piece 6, with the claims of piece 8) are `api::services::input` and `api::services::camera`,
> with `api::claims`, over `game_core::pad` and `game_core::camera`; they brought the schema's [handles](#handles) and
> [filters](#filters). `claysong/rules` and `claysong/actors` (M7 pieces 2 and 4) are `api::services::rules` and
> `api::services::actors` over `game_core::rules`, `game_core::rewards` and `game_core::actors` (its spawning over `game_core::spawn`, the
> create co-op's #68 makes its bodies with; its attaching and answers over `game_core::attach` and `game_core::queries`);
> `claysong/settings`, `claysong/permissions`, `claysong/time` and `claysong/dev` (M4) are `api::settings`,
> `api::perms`, `api::services::time` and `api::services::dev`. `claysong/audio` is `api::services::audio` over
> `api::services::audio_mix` (decoding on a thread of its own, the mods' bus mixed by `host/nn_audio.c`'s mixer through
> `game_audio_mix`: [docs/dev/reference/mods-audio.md](../dev/reference/mods-audio.md)).
>
> Mods working together (M7: `claysong/mods`, `claysong/net`, `claysong/ipc`, `claysong/worker`) are modules Claysong
> ships as JavaScript, `game/modapi/together/runtime.js`, over `api::services::together` and `api::services::net` and
> the script engine's `script::worker`, `script::export` and `script::natives`
> ([mods together](mods-together.md#for-contributors), [the network](net.md), [workers](workers.md)). The UI's game
> side (`claysong/ui`'s `commit`, `onEvents`, `requestFlush`) is `api::services::ui`, and the mod inspector's members
> are `api::services::inspect`.
>
> Around the API: the game compiles a mod's TypeScript as it loads it (`script::ts`, oxc 0.157.0), reads its system
> mods from the files embedded in it (`api::system`, `api::system_disk`), reloads mods as their files change (`api::watch`, `Loader::reload`) and
> runs a mod's tests in its test mode (`script::testing`, `longshot-game::mod_tests`). The first three are in
> [docs/dev/reference/mods.md](../dev/reference/mods.md) and [system mods](system-mods.md), the test mode in
> [testing](testing.md).

## Layout

```
game/modapi/                             the modding API's definition, apart from the code that implements it
  schema/*.toml                          the one source of truth
  ui/runtime.js                          claysong/ui and its jsx-runtime: the reconciler, in JavaScript (ui.md)
  ui/claysong-ui.d.ts                    their types, by hand, included in claysong.d.ts
  ui/kit.tsx, ui/claysong-ui.d.ts        claysong/ui/kit (TypeScript the game compiles), and claysong/ui's types (ui.md)
  behaviour/runtime.js, *.d.ts           claysong/behaviour (scripted components), in JavaScript (behaviour.md)
  together/runtime.js, *.d.ts            claysong/mods, claysong/net, claysong/ipc and claysong/worker in JavaScript, and
                                         their types
  testing/runner.js                      the test runner of the game's test mode (testing.md): no module of the API
game/crates/schema/                      the schema read and checked (src/load.rs, model.rs, ty.rs), and every output
                                         made from it (src/emit/: rust.rs, dts.rs, schema_json.rs, markdown.rs, system.rs)
game/tools/schema-gen/                   writes the outputs into the repository: cargo run -p schema-gen [-- --check]
game/crates/api/                         the mod API (game/DESIGN.md, "The crates")
  build.rs                               the bindings and the system mods' table, made into $OUT_DIR at each build
  src/bindings.rs                        includes the generated bindings: what they hold (api::bindings)
  src/value.rs, error.rs, call.rs        the value model, the error classes, a call's context (CallCx), promises
  src/services/                          one file a namespace's service (game.rs, actors.rs, rules.rs, input.rs...),
                                         features.rs (what has() answers), frame.rs (the acquire phase's order),
                                         host.rs (what longshot-game gives the services), slots.rs (handles' slots)
  src/storage.rs                         claysong/storage's files under the user folder, a writer thread, the save
                                         following the game's save slots (storage.md); its service in services/store.rs
  src/settings/, perms.rs, claims.rs     settings (the game's own too), permissions and the prompt, claims (spec 9.8)
  src/journal.rs                         the undo journal: what turning a mod off undoes (scripting.md)
  src/loader/                            profile.json's list, trust.json, the resolver, the Mods tab's rows, starts and stops
  src/manifest/                          mod.toml read and checked, permissions' names and patterns
  src/system.rs                          the system mods: their table and files, embedded (generated)
  src/watch.rs                           hot reload: the profile's mods/ and profile.json watched, its changes handed to the main thread
  src/mods.rs, script.rs                 the Mod trait of native system mods; ScriptHost, the loader's view of the engine
game/crates/script/                      script mods
  src/engine.rs, runtime.rs, host.rs     the Engine trait; one QuickJS-ng runtime per mod, its heap, budgets and faults;
                                         QuickJsHost, the engine as the loader drives it
  src/bind/                              the adapter between a script and the generated tables: the API's objects, values
                                         both ways, calls, events, filters, promises; bind/prelude.js, the language cuts
  src/modules.rs, natives.rs             what a script imports; the native members of Claysong's own JavaScript
  src/export.rs, worker.rs               one mod's call of another's export; claysong/worker's pool
  src/ts.rs, sourcemap.rs                TypeScript compiled as a module loads (oxc), its cache in modcache/js; a fault's
                                         and a logged warning's frames named by the original file (dev.md#source-maps)
  src/testing.rs                         the game's test mode's runner (--mod-tests, the control bridge's mod_test)
game/crates/modtool/                     the builder's Longshot.exe mod <command> (tools.md), on the game's crates
  src/cmd/                               one file a command: init, types, check, format, test, run, pack, publish...
  src/lint.rs, scan.rs                   check's rules; what a module imports and uses of the API, read by oxc
  src/apitypes.rs                        the types a mod's types/ gets: claysong.d.ts, claysong-testing.d.ts, its env
  src/testing_game/                      mod test's fake game: the game's engine and services over a game faked in
                                         Rust (world, input, camera, ui, net, disk...); fake.js, a test's game members
third_party/quickjs-ng/                  the interpreter, unmodified, with its PROVENANCE.md (built by script's build.rs)
third_party/oxc-runtime/                 oxc's runtime helpers a compiled module may import, served by the game
game/crates/game-core/                         the game's services the API reads through (flags, state, actors, items, ...)
game/crates/game-sites/                  the hook-site runtime; modsite.rs, the mods' own site slots (unsafe.md)
game/crates/content/                     the content stage's outputs, the RomFS layers, content.read's formats
game/crates/longshot-game/               the crates wired together behind game/game.h: the services' host parts
                                         (hosts.rs), the renderer's lists (post.rs, world.rs), content.read's reader
                                         (reader.rs), the Mods tab's host part (mods_host.rs), the network connection (net.rs)
game/mods/<name>/                        the system mods: a Rust crate each, or a TypeScript folder (discord,
                                         mod-inspector), each with its mod.toml (and its own sites.toml)
                                         (system-mods.md)
docs/modding/                            the guide, and the reference and permission table (generated)
  examples/                              example mods with their tests (examples.md); heart-log is the guide's.
                                         all TypeScript (src/, .tsx for a UI; test/*.test.ts; no dist/)
    template/                            what `Longshot.exe mod init` writes (its mod.toml, src/main.ts, tsconfig.json, .gitignore; --test: test/main.test.ts)
```

Each crate's own tests are beside its code (`cargo test -p api`, `-p script`, `-p schema`: the schema's in
`game/crates/schema/tests/schema.rs`); the mod tools' are in `game/crates/modtool/` (`cargo test -p modtool`).

Why these names:

- **`game/modapi/`**, apart from the crates: the schema belongs to no one language. It feeds the Rust bindings, the
  TypeScript types, the docs and the mod tools, and later perhaps Lua (the spec's 7.1). It is under `game/` because the
  mod API is the game side's, not the host's (`host/` is generic Switch emulation: game/DESIGN.md).
- **`docs/modding/`** for what mod authors read: the docs, the examples and the template (which `mod init` carries),
  beside the developers' docs: no build ships them (`assets/` holds what one does). The game folder carries none of
  it (no `sdk/`). The system mods are crates and folders of `game/mods/`, beside the code they use.
- **`api` and `script` apart**: `api` holds the services and the loader and knows no interpreter; it starts script
  mods through its own trait (`api::script::ScriptHost`), which `script` implements. A native system mod depends on
  `api` alone. The game's own reads and writes are `game-core`'s, which `api` calls; no service touches guest memory itself.
- **`docs/modding/`** gathers every page for mod authors, read on the forge; the loader's contract, [mods.md](../dev/reference/mods.md), and
  the players' [using-mods.md](../user/using-mods.md) stay with the developers' and the players' pages in
  `docs/`, which these pages hero on the forge.
- Not `gen/`: the repository ignores `gen/` (it is the lifter's output).

## Generated files

Generated files are committed, like the SPIR-V headers in `gpu/vk/shaders/`: each names the schema's SHA-256 (over
every `game/modapi/schema/*.toml`, LF line endings) in its first lines, and `cargo run -p schema-gen -- --check` fails
when one differs from what the schema makes now. Never edit one: change the schema and run the generator. The Rust
bindings are not committed: `api`'s `build.rs` makes them again at each build.

| File | What it is |
|---|---|
| `$OUT_DIR/bindings.rs` of `api` (`api::bindings`) | The API's Rust side, made at each build by `api`'s `build.rs` through `schema::emit::rust`, with no interpreter in it. See [The Rust bindings](#the-rust-bindings) |
| `$OUT_DIR/system_mods.rs` of `api` (included by `api::system`) | The system mods the build ships (`game/mods/<name>/`): each script one's name, the hash of its files, the files themselves (`SYSTEM_FILES`) and its manifest's `system` defaults, the local endpoints they declare (`SYSTEM_IPC`) and their switches. Made from `game/mods/` by `schema::emit::system_mods_rust`, not from the schema; a library system mod's `mod.d.ts` goes into `claysong.d.ts` |
| `$OUT_DIR/claysong.d.ts` of `api` (`api::bindings::DTS`) | The API's TypeScript declarations, made at each build by `api`'s `build.rs` through `schema::emit::dts`, never checked in: `Longshot.exe mod types` writes them into a mod's `types/claysong.d.ts`. One `declare module` per module (`"claysong"`, `"claysong/game"`...), each with its named exports and its default (the namespace object); every member with its permission, context, feature, errors and `@since` in its doc comment. The shared types, the interfaces (`Store`), the closed `Feature` union, `Opt<F, T>` and the error classes are the module `"claysong"`'s |
| `docs/modding/reference.md` | The reference |
| `docs/modding/permissions.md` | The permission table, with what needs each permission |
| `docs/modding/scripting.md` | Only the blocks between `<!-- generated:NAME -->` and `<!-- /generated:NAME -->`: the namespace, permission, phase, event and feature tables. The prose around them is hand-written |

The game takes the shipped JavaScript (`game/modapi/ui/runtime.js`, `together/runtime.js`, `behaviour/runtime.js` and
`testing/runner.js`) as it is: the bindings embed each (`include_str!`) in `MODULES` (a module's `js`, with its path)
and `HOST_JS` (the test runner), and `mod test` runs the same engine, so the fake game has no copies of its own. The
generator also checks that the API package's `version` is the API's `major.minor`.

## The schema

`game/modapi/schema/api.toml` is the root: the API version, the namespaces in order, the modules, and the shared
vocabulary.

```toml
[api]
version = "0.1"
namespaces = ["claysong", "log", "game", "game.flags", "player"]

[[module]]              # what a script imports: "claysong", "claysong/game", "claysong/player", "claysong/log";
                        # js + types + guide for one Claysong ships as JavaScript ("claysong/ui", "claysong/mods"...),
                        # with the features has() answers for it and the permissions its members check;
                        # reserved = true for a name kept for later: importing it is refused, saying so
[[context]]             # where script runs: "mod" (the mod's interpreter), "worker" and "content"
[[thread]]              # the game's threads events fire on: "main"
[[phase]]               # serial points of the frame: "acquire", on the main thread (plan S1)
[[error]]               # classes: the base (ClaysongError, base = true), then ArgumentError, ContextError,
                        # PermissionError, NotAvailableError, UnknownNameError, LimitError, HostError, with fields
[[permission]]          # name, risk (low/medium/high/unsafe), told (what the player reads), since. A permission with
                        # an argument is written as its pattern: "net:<origin>" (api::manifest::permission's NET_ORIGIN), "net:*"
```

### Modules

The API is reached only by import: there is no global. A namespace lives in a module: its own `module` key in
`[namespace]`, or by default the module of its top-level name (`claysong` is the module `"claysong"`; `game` and
`game.flags` are `"claysong/game"`). Each module that is not reserved holds exactly one namespace at its top, and that
namespace's object is the module's **default export**; its members, and its nested namespaces (`flags`), are its
**named exports**. So `import game from "claysong/game"; game.flags.get(...)` and `import { flags } from
"claysong/game"` reach the same function. The module `"claysong"` also exports the error classes. A namespace nested
twice (`storage.save.flags`) is a member of its parent's object, not an export of its own: in the types, a member of
the parent's type (`save.flags.get(...)`), and it holds functions only.

A module's exports are **fixed for an API version**: the bindings make every member on every game build, and one whose
feature the build lacks throws `NotAvailableError` when called. An import therefore never fails because of the game
build, and the export lists are what the types say. A mod written for another API version never gets as far as
linking: the resolver keeps it off from its manifest's `api` (reason `api`).

**Lua** (after 1.0, spec 7.1) gets the same modules as tables: `require("claysong.game")` returns the table whose
members are the module's exports, the same objects `import game from "claysong/game"` gives JavaScript.

**Workers** (spec 7.4, [workers.md](workers.md)) import only `"claysong"`, `"claysong/log"`, `"claysong/worker"`,
`"claysong/files"` and their mod's own files (`script::modules`' `normalize`); their context is `worker`, so
the thunks refuse every function whose `contexts` does not name it.

**The content module** (spec 6.2, [content.md](content.md)) imports only `"claysong"`, `"claysong/log"`,
`"claysong/content"`, `"claysong/settings"` (its `get`), `"claysong/files"` and its mod's own files; its context is
`content`, the only one `claysong/content`'s functions name (and `claysong/content` is refused in the other two). Besides
`claysong` and `log`, only `files` (the mod's own files, read-only) and `settings.get` may name the `worker` or `content`
context: the generator refuses any other function that does. Its namespace's `ts_types` (a string of TypeScript in its
`[namespace]`) declares the shapes its `value` arguments take, beside the module's members in `claysong.d.ts`.

**Another mod's exports** are imported as `"mod:<owner>/<name>"` (spec 9.8): not a module of the schema but the callee's
manifest's `exports`, each an async function ([mods together](mods-together.md)).

### Modules implemented in JavaScript

Some of the API is better written in the language the mod runs than as schema functions: `claysong/ui`'s components,
hooks and reconciler (spec 11.1: "JavaScript that ships with the API and runs inside the mod's own sandbox"). Such a
module is a `[[module]]` with `js`, the source (one of the schema crate's `JS_SOURCES`,
`game/crates/schema/src/paths.rs`), and `types`, its hand-written declarations; it holds no namespace of the schema. The bindings embed the source
(`MODULES`' `js`), the fake game runs that same embedded source, and the declarations are included in
`claysong.d.ts`.

The source is one function expression, `(native, api) => ({ [specifier]: moduleObject })`. The game evaluates it in the
mod's context the first time the mod imports one of its modules (`script::modules`' `js_module`, from the module
loader, under the entry's budget), so a mod that never imports it never pays for it, and calls it with:

- `native`: the game's part, an object of `script::natives`' members: the UI's host side ([the
  channel](../../game/DESIGN.md)), `commit(ops)`, `onEvents(fn)` and `requestFlush(fn)` (call `fn` once at the end of this
  frame's update round; a host without it would have the reconciler commit from a promise job) and `measure(text, style, def)` (`api::services::ui`, UI); `project` and `hideGameHud`; and `settings` (`get(id)`, `set(id, value)`, `onChange(fn)`:
  `claysong/settings`' `get`, `set` and `changed.on`, the mod's own functions, so `useSetting` is the same service;
  a host without it would have `useSetting` throw `NotAvailableError`);
- `api`: `{ game, claysong, permissions }`, the mod's own frozen objects of those modules (events to subscribe to, error
  classes, and `permissions.has`, which `mount` asks for the surface's permission before it sends anything).

It returns each module's object, frozen; the engine makes a module of it as of a schema namespace (its own members
named exports, the object the default). The fake game is the same engine, so it does the same. The generated `MODULES` gives such a module its `js`
and no namespace; the prelude does not freeze it (it freezes itself). The guide for authors is [Mods' UI](ui.md).

A second source, `game/modapi/together/runtime.js` (embedded the same way),
makes `claysong/mods`, `claysong/net`, `claysong/ipc` and `claysong/worker`, in a mod's runtime or a worker's. It is
called with `native`, the together members of `script::natives` (over `api::services::together` and
`api::services::net`, with `script::worker`'s members; the list is in
[mods together](mods-together.md#for-contributors)), and `api`, `{ claysong }`. A third,
`game/modapi/behaviour/runtime.js`, makes `claysong/behaviour` ([behaviour.md](behaviour.md)), called with `native`,
`{ attached }`, and `api`, `{ claysong, actors, game, log }`. `script::modules` picks the source by its path's folder
(`ui`, `behaviour`, else the together source's; [game/DESIGN.md](../../game/DESIGN.md), "The mods' UI in Rust"). A `[[module]]` whose `js` is TypeScript (`modapi/ui/kit.tsx`, the UI's
kit, `claysong/ui/kit`) is no function expression but an ES module over the API's modules, compiled by the game's
own compiler at its first import in a run and kept in memory. Such a module's `[[module]]` also names its `guide` (the page of
`docs/modding/`), its `features` (what `has()` answers: `mods`, `net`, `net.connect`, `net.fetch`, `ipc`,
`ipc.connect`, `worker`, answered by `api::services::features`) and the `permissions` its members check (so the
permission table lists them).

Each namespace is a file named after it (`game.flags.toml`), with functions, events and constants:

```toml
[namespace]
name = "game.flags"
since = "0.1"
doc = "The game's flags, by name. ..."

[[function]]
name = "get"
since = "0.1"
permission = "state.read"          # or "none"
contexts = ["mod"]                 # only claysong and log may add "worker" and "content"; content's are ["content"]
doc = "A flag's value. A flag that is a switch reads 0 or 1."
params = [{ name = "name", type = "string", doc = "The flag's name from the name list." }]
returns = { type = "int", doc = "Its value now." }
throws = ["UnknownNameError"]      # the others are implied (below)
unknown_name = { list = "flags", param = "name" }   # what UnknownNameError's list and value say
```

```toml
[[function]]                       # in game.toml
name = "state"
cache = "frame"                    # the result is frozen and the same object within a game frame
returns = { type = "GameState", doc = "..." }      # a cached record carries its `frame`
```

```toml
[[event]]                          # in game.toml
name = "update"
since = "0.1"
permission = "state.read"          # checked when a mod subscribes
phase = "acquire"                  # where it fires; the thread comes from the phase
order = 2                          # within the phase: frame is 0, storage.save.loaded 1, update 2
payload = "Frame"                  # a record of types.toml (frame and update share it)
doc = "..."
```

```toml
[[function]]                       # in time.toml: a function that keeps a callback
name = "every"
params = [{ name = "seconds", type = "Seconds", doc = "..." }, { name = "fn", type = "callback", doc = "..." }]
returns = { type = "subscription", doc = "..." }   # off() lets the callback go; the mod's stop ends it too

[[function]]                       # in permissions.toml: an async function
name = "request"
params = [{ name = "permission", type = "string", doc = "..." }]
returns = { type = "bool", async = true, doc = "..." }   # a Promise<boolean>, settled later by the host

[[function]]                       # in settings.toml: the TypeScript signature written by hand
name = "get"
ts = "get<K extends SettingId>(id: K): SettingValue<K>"   # the bindings keep the schema's types (value)

[[event]]
name = "changed"                   # in settings.toml
scope = "mod"                      # fired to one mod by the game (an Outgoing event with its `to`), not to all
```

- **`callback`** is a parameter type: a function of the mod's the engine keeps (`api::CallbackId`, an id; at most one
  per function). The service calls it at once through the call's `CallHost::call_now` (dev.keep's `init`, its result
  as JSON), or keeps it (`CallHost::keep`) and calls it later through `ScriptHost::call_kept` (a timer's, at a serial
  point, under the mod's budget), and lets it go with `CallHost::release`. It counts among the mod's subscriptions (1024).
- **`subscription`** is a result type: the function returns a `Subscription` whose `off()` (and `[Symbol.dispose]`)
  releases its callback, as an event's `on()` does.
- **`async = true`** on a result: the thunk makes a Promise and hands the service an `api::Promise`, which it settles
  later, from any thread, with the typed `bindings::resolve::<function>(promise, value)` (or `Promise::reject`). The
  settlements are queued and delivered at the next serial point of the acquire phase (`ScriptHost::settle`, before
  `frame`), each one's continuations run there under the mod's budget: a mod's code after an `await` runs at a serial
  point, on the main thread, as the rest of it does. A mod that stops leaves its Promises pending. A Promise settles with
  a `bool`, `int`, `number`, `string`, enum, `value` or `bytes` (`files.bytes`: copied when settled, a frozen
  `ArrayBuffer` of the mod's at its frame).
- **`ts`** writes a function's TypeScript signature by hand (generics over a mod's own types: `ModSettings`); a
  param's `ts` its type. The bindings and the checks keep the schema's types.
- **`scope = "mod"`** on an event: the game fires it to one mod (`ScriptHost::fire` with the mod as `to`), for what is the mod's own (its settings, its permissions, its reload).
- A **permission's `host`** key names where it is checked when no function of the schema needs it: the UI's
  surfaces (`ui.hud`, `ui.window`, `ui.settings`, checked by the reconciler's mount and by the UI's service, `api::services::ui`). A
  JavaScript module's `permissions` (`claysong/net`'s `net:<origin>`, `net:*`, `net.lan`) are its users too: every
  permission has a user (a member, a JavaScript module, or its `host`), and one with a member or a module has no
  `host`. These features of the schema came with settings (callback, subscription, async, ts, scope, host) and with
  mods together (JavaScript modules beside `claysong/ui`'s, patterned permissions, the modules' features and guides).

**Lua**: a `callback` is a Lua function and a `subscription` the same object with `off`. An async function **yields**:
called in a coroutine (every callback the host makes runs in one), it suspends it until the host settles the Promise at
the serial point, and resumes it there with the value (or raises the error), under the resuming callback's budget, as a
JavaScript continuation runs; called outside a coroutine it is an error. So Lua's `local ok = permissions.request("ui.hud")`
reads as the JavaScript `const ok = await permissions.request("ui.hud")`.

An event is a value: the export `update` is an object whose `on(listener, options?)` returns a `Subscription`, whose
`off()` is also its `[Symbol.dispose]` (so `using sub = update.on(fn)` works). `options` is the record
`SubscribeOptions`, which has no field yet: a function that will grow takes a trailing options record from the start
(an `options = true` record in types.toml), so what it gains later is a field, not an argument. A `[[constant]]` is a
string (its `value` here; `"{api.version}"` is replaced) or a record, whose value the host gives once a runtime
(`version`).

### The write rules

`game.flags.toml` alone may also hold the rules every write keeps (spec 9.3), so that the game, the fake game and the
reference are made from one copy ([writes.md](writes.md) explains them for authors):

```toml
[[writable]]                       # a kind of flag a mod may write, and its values
kind = "bool"                      # "bool" or "int" (the game's containers, game_core::flags)
since = "0.1"
min = 0
max = 1
doc = "..."

[[deny]]                           # a flag no mod writes, by the game's name (the host compares hashes)
flag = "Sequence_IsChildhood"
since = "0.1"
doc = "Why: what Claysong drives with it, or what the game cannot recover from."

[[range]]                          # a flag bounded more than its kind
flag = "PlayerStatus.Life"
field = "life"                     # optional: the PlayerState field it is, which player.set's record writes
since = "0.1"
min = 0
max = 2147483647
maxFlag = "PlayerStatus.MaxLife"   # optional, with maxField: a flag bounding it from above, read at the write
maxField = "maxLife"
doc = "..."
```

They become `FLAG_KINDS`, `FLAG_DENY` and `FLAG_RANGES` in the bindings (`api::bindings`), `writes` in the fake
game's `schema.json`, and the reference's Writes. The game applies them in `api::services::writes`, from its own copy
of the tables (`DENY`, `RANGES`), which a change of the rules changes in the same commit. The generator checks that values
fit 32 bits, that no flag is denied twice or both denied and ranged, that `field` and `maxField` are int fields of
`PlayerState` (or units of one), and that `player.set` takes one options record (`PlayerChanges`) whose fields are
exactly the ranges' fields, and returns a bool (false: not in play now).

### Types

`types.toml` holds `[[enum]]` (string values) and `[[record]]` (named fields) types. A type expression is one of the
value model's (the spec's 7.1):

| Expression | Means | Rust (a parameter; a result) | TypeScript |
|---|---|---|---|
| `bool` | | `bool` | `boolean` |
| `int` | a whole number within ±2^53 (every language holds it exactly) | `i64` | `number` |
| `number` | a finite double: NaN and the infinities are refused, `-0` may read back as `0` | `f64` | `number` |
| `string` | UTF-8 text | `&str`; `String` | `string` |
| `bytes` | a byte buffer, at most 4 MiB (`api::value::BYTES_MAX`): a parameter takes a `Uint8Array` or an `ArrayBuffer`, copied by the adapter; a result is a fresh frozen `ArrayBuffer` (`claysong/memory`, `claysong/romfs`, `claysong/files`), the service's own storage valid until its next call (an async one's copied when it settles). Neither variadic, optional nor cached | `&[u8]`; `Vec<u8>` | `Uint8Array \| ArrayBuffer` in, `ArrayBuffer` out |
| `value` | as log's variadic parts: anything, shown as text. Anywhere else, a structured value: JSON's data within `api.toml`'s `[value]` limits (depth, bytes), crossing as checked JSON text (`Value::Json`) | `&[Value]` (parts); `&Json`, `Json` | `unknown` (parts); `Value` |
| `feature` | a feature's name (has()'s parameter): any text at run time, `None` for a name this version does not have (has() says false); the types name the closed list | `Option<Feature>` | `Feature` |
| a `[[unit]]` | an `int` or `number` with a meaning (`QuarterHearts`, `Seconds`, `Hours`), named in the types | its number type | `type QuarterHearts = number` |
| `list<T>` | as a result only, of `bool`, `int`, `number` or `string` (`storage.*.keys`), or of a record (`actors.list`: snapshots, frozen each and all) | `Vec<T>` (`Value::List`) | `readonly T[]` |
| a `[[handle]]` | a game object or a mod's resource held by reference (`Actor`, `Rule`): a parameter, a result or a field of a record that is not an options record (a field `T?` too: `lifter: Actor?`, an actor or null) | `api::Handle` (its type, id and generation, which the thunks check and set) | an interface with only its methods |
| `T?` | T or nothing | `Option<T>` | `T \| null` |
| `Name` | an enum or record | the generated `enum` or `struct` of that name (`&Name` for a record parameter) | `Name` |

A record field may name a **feature**, the path of the function returning its record (or of an event carrying it)
then the field's name (`feature = "player.state.life"`, `"actors.lifted.lifter"`): on a build without it, the field reads `null`, never a made-up 0, and its
TypeScript type is `Opt<"player.state.life", QuarterHearts>`, which a mod's `types/claysong-env.d.ts`
(`Longshot.exe mod types`, from its manifest's `requires`) narrows to the plain type. Records may contain records declared before them. An
`options = true` record is an argument's options: all its fields may be left out, and it may have none yet.

### Handles, records inside records, and filtered events

Three parts of the grammar arrived with `rules` and `actors` (M7); handles came with `input` and `camera` as well,
and are one grammar ([below](#handles)):

- **Handles of the game's.** `Actor` and `Rule` are [handles](#handles): a type a script holds by reference, whose
  methods are its module's functions with `method = true` (`actors.info(actor)` is `actor.info()`).
- **Records inside options records.** An options record's field may be another options record declared before it (a
  rule's `where`, and its `damage`): the generated struct holds it as an `Option`, the thunk checks it with the inner
  record's own reading, and the adapter hands a plain object inside a record over as `Value::Record` too, at most 4
  deep.
- **Filtered events.** An `[[event]]` with `filter = "<OptionsRecord>"` takes that record in `on(listener, filter?)` in
  place of `SubscribeOptions`. Each of its fields must be a field of the payload of the same type (bool, int, string or
  enum); a listener is called only with the payloads equal to every field it gave. The filter is checked at `on()` as
  an argument is (the generated `EventFilter`'s `parse`), kept with the subscription, and compared at each fire, field
  by field of the same name, before the payload is made into a script object.

### Interfaces

An `[[interface]]` in types.toml is a set of functions written **once** and bound by every namespace that says
`implements = "<Name>"` in its `[namespace]`. `Store` is the first: `storage.global`, `storage.profile` and
`storage.save` each bind it, and `storage.save` adds its own members (`slot`, the event `loaded`) beside it.

```toml
[[interface]]                      # in types.toml
name = "Store"
since = "0.1"
doc = "A key-value store of the mod's own data..."

[[interface.function]]             # a function as a namespace's, without cache
name = "get"
permission = "storage"
...

[namespace]                        # in storage.global.toml
name = "storage.global"
implements = "Store"
```

What each output makes of it:

- **Bindings**: each binding gets the interface's functions as its own members, first, with its own path and feature
  (`storage.global.get`), so `has()`, `requires`, permissions and the fake game see three ordinary functions. Every
  function is a plain one (no `this`): `const { get } = save` works, and so does Lua's `storage.save.get(k)` with a
  `.`, no `self`, on a table with the same members (the reason for an interface rather than a class).
- **Rust**: one trait for the interface, `StoreApi`, one method a function, told which binding was called
  (`fn get(&self, cx, binding: StoreBinding, ...)`; `StoreBinding::namespace()` names each one's namespace); each
  binding still has its own thunk and row of `FUNCTIONS`.
- **TypeScript**: `export interface Store` in the module `"claysong"`, and each binding a `const` of it
  (`export const global: Store;`), or of `Store & { ... }` when it has members of its own.
- **The reference**: the interface once, under Types (`Store (interface)`), and each binding says it is one.
- **The fake game**: the same service (`api::storage`), over the fake game's disk, kept in memory.

The interface's name is a type name (UpperCamelCase, not taken); an interface no namespace implements is refused.

### Handles

A `[[handle]]` in types.toml is a type a script holds **by reference**: in Rust an `api::Handle` (its type, an id and a
generation, never an address), in the script an object with no data of its own whose members are its
methods and events. One grammar covers both kinds, and the one key that tells them apart is `release`:

| | A **mod's resource** (`Action`, `PointerCapture`, `CameraOverride`, `GamePause`, `Rule`) | A **game object** (`Actor`) |
|---|---|---|
| `release` | names the method that ends it (also its `[Symbol.dispose]`, so `using` ends it) | absent |
| After it ends | its other members throw `StaleHandleError` (released, or the mod stopped); `release` again does nothing | the game no longer has it: its methods **answer** `null` or `false` (`info()` is `null`, `alive()` `false`), never throw |
| TypeScript | `extends Handle` when its release is its own `release()`; else `[Symbol.dispose]` beside the method | its methods only |

Both behaviours are deliberate: a mod ends its own resource, so touching it after is the mod's bug and throws; a game
object goes when the game says (an actor despawns between two frames), so asking about one is normal and answers.

The keys:

- `name`, `since`, `doc`: as any type. `release` (optional): a method of its own, or a method of its module.
- `[[handle.function]]` (optional): a method of its own, a function as a namespace's (mod context only, not cached).
  Its service gets the handle first: `CameraOverrideApi::set_position(&self, cx, this: Handle, ...)`. The
  release named among these takes nothing, returns nothing and needs no permission.
- `[[handle.event]]` (optional): an event of each handle, whose listeners hear only that handle
  (`ScriptHost::fire_handle`); a released handle's listeners go with it.
- **A namespace's** `[[function]]` with `method = true` takes the handle as its first parameter and is also its method
  (`actors.info(actor)` is `actor.info()`, `rules.remove(rule)` is `rule.remove()`). When the handle's `release` names
  it, it takes only the handle and is also the handle's `[Symbol.dispose]` (`FunctionSpec`'s `dispose`); on a handle
  with a `release`, the generator adds `StaleHandleError` to every other member.

```toml
[[handle]]
name = "CameraOverride"            # a mod's resource, with methods of its own
since = "0.1"
release = "release"
doc = "..."

[[handle.function]]
name = "setPosition"
permission = "camera.write"
contexts = ["mod"]
params = [{ name = "position", type = "Vec3", doc = "..." }]

[[handle]]
name = "Rule"                      # a mod's resource whose release is its module's function
since = "0.1"
release = "remove"                 # rules.toml: remove(rule), method = true
doc = "..."

[[handle]]
name = "Actor"                     # a game object: no release
since = "0.1"
doc = "..."
```

A function returns one by naming its type (`returns = { type = "CameraOverride" }`); a parameter or a record field may
be one too. What each output makes of it:

- **Rust**: the service fills id and generation (`api::services`' slots for a mod's resources); the thunk sets a
  result's type (`FunctionSpec`'s `result_handle`), and a parameter's thunk refuses a handle of another type, one whose
  id is 0 and anything else. Own methods are rows of `FUNCTIONS` with no namespace and `handle` their type; module
  methods have `method` their type. `HandleType` gives each type's `name()` and its `release()` (none for a game
  object's). Staleness is the service's: a mod's resource answers `StaleHandleError` (`ApiError::stale`), a game
  object's answers null or false.
- **The adapter** (`script::bind`'s `handle_object`): a frozen object of the handle class (so it crosses back as
  `Value::Handle`) whose prototype is its type's (the module methods, and the dispose of a release that is one), with
  its own methods bound to it and each event an object with `on`.
- **The fake game**: the same engine makes the same object.

Handles have no features of their own: a handle exists only where the function that made it does. A mod's resources
are given back when the mod stops (`Services::mod_stopped`: each service's per-mod state cleared, and the journal's
live effects undone).

### Filters

A `[[filter]]` in a namespace's file is spec 8.2's filter shape: `name(filter, options?)` subscribes a function that is
handed a **draft** of a record at a phase and may change it; filters chain in the mods' load order. `readonly` lists the
draft's fixed fields, and `claim` the exclusive claim `options.exclusive` takes (then that filter runs last, after every
other). Its options are the record `FilterOptions`, whose one field is `exclusive`.

```toml
[[filter]]                         # in input.pad.toml
name = "intercept"
since = "0.1"
permission = "input.write"         # a filter changes the game: it needs a permission
phase = "acquire"
order = 0                          # among the phase's filters
draft = "PadState"
readonly = ["frame", "connected"]
claim = "input.pad"
doc = "..."
```

- **Rust**: `FILTERS` (path, namespace, permission, feature, the fixed fields `readonly`, the claim, and
  `check_draft`, which checks the draft a filter left as an argument is). The service calls `ScriptHost::filter` at the
  phase with the record it made as a `Value` and uses what comes back: `None` when a filter cancelled.
- **The adapter** (`script::bind`'s `run_filter`): the draft is a plain object (nested records too), sealed, its fixed
  fields not writable, with `cancel()`. After each filter it is read back field by field: a value of another type
  (or not finite) skips that filter for the frame and counts as a fault, as a throw does.
- **TypeScript**: `export function intercept(filter: (draft: Draft<PadState, "frame" | "connected">) => void, options?:
  FilterOptions): Subscription`.
- **The fake game**: the same engine and services, the same rules.

A filter is a feature (`input.pad.intercept`), as a function is.

### Rules the generator enforces

- Every name is ASCII lowerCamelCase (types UpperCamelCase) and none is a reserved word of JavaScript, Lua or C, so
  the same names work in a Lua adapter later. (One exception, `global`, which Lua 5.5 reserves for declarations:
  `storage.global` keeps it, as the Lua adapter is to be built with `LUA_COMPAT_GLOBAL`; see the schema crate's
  `RESERVED`, `game/crates/schema/src/load.rs`.) No overloading, no default arguments, no classes: functions, records,
  enums, events.
- Every item has `since`, and every `since` is 0.x and not newer than the API's version.
- Unknown keys are errors, so a typo does not silently drop a field.
- A permission must be used by something; it arrives with its first user. So must a unit.
- Parameters are scalars, enums, structured `value`s, `bytes`, records or a trailing variadic `value`; lists and
  optionals as parameters, and a list of anything but `bool`, `int`, `number`, `string` and records as a result, are
  refused until the bindings grow them (the first user extends the argument readers of `schema::emit::rust`).
- A record parameter is an options record with fields (`options = true`: every field may be left out, none is null),
  whose fields are scalars, enums or units (`player.set`'s `PlayerChanges`), or a plain record of scalars whose every
  field must be given (`setPosition`'s `Vec3`: the thunk refuses one short of a field). The adapter hands a plain object's own
  fields over by name (`Value::Record`; a field holding `undefined` is left out, as TypeScript's optional fields are);
  the thunk checks each (known, given once, of its type) into the generated struct, an options record's fields each
  an `Option`, and the service gets a reference to it. `FunctionSpec`'s `record_args` says which arguments are
  records; the fake game's `values.js` makes the same checks.
- The last parameter, when it is an options record, may be declared `optional = true` (`items.grant`'s `options`):
  then the call may leave it out, or pass `undefined` (the adapter drops a trailing `undefined` record), and the thunk
  hands the service a record with no field given (`&R::default()`). TypeScript sees `options?: GrantOptions`.
- A structured `value` (a parameter that is not variadic, or a result) needs `api.toml`'s `[value]` table: `depth`,
  `bytes` and its `doc`. The adapter turns the script's value into JSON text, refusing what JSON cannot hold as it is
  (`script::bind::values`' `json_of`); the text is checked again as it becomes a `Json` (`Json::parse`: one well-formed
  value, finite numbers, at most `VALUE_DEPTH` deep and `VALUE_BYTES` long); a result is handed back as a fresh copy. `FunctionSpec`'s
  `json_args` says which arguments are structured. The fake game's `values.js` makes the same refusals.
- Every function also throws `ArgumentError` and `ContextError`; one with a permission `PermissionError`; one outside
  the module `claysong` `NotAvailableError`. These are added for you. One that throws `UnknownNameError` says which
  list and which argument (`unknown_name`).
- **Features**: every namespace but `claysong`'s own, every function and event in them (`game.flags.get`,
  `game.frame`), every field feature (named by its record's path), and a function's `features`, parts of what it takes
  that a game run has yet to confirm (`features = ["content.flag.saved"]`: its path, then a word; the function is there
  while the part's `has()` is false until `api::services::features` turns it on). The module `claysong`'s own members always
  exist. The types' `Feature` union is this version's closed list; at run time `has()` takes any text and answers
  `false` for a name the version does not have (a newer API's), so a mod for a newer API asks an older game.
- A function cached per frame takes nothing and returns a record that has a `frame` field.

## The Rust bindings

`api::bindings` is the spec's "bindings, with every argument validated and copied in one generated place", without the
interpreter: `api`'s `build.rs` writes them into `$OUT_DIR/bindings.rs` through `schema::emit::rust`, and
`game/crates/api/src/bindings.rs` includes them and lists what they hold. Their shape, rule by rule, is in the
emitter's own comment (`game/crates/schema/src/emit/rust.rs`).

- **The value model**: `api::Value` (`game/crates/api/src/value.rs`), which an engine converts its own values to and
  from; a service never sees an engine's value. Handles are a type, an id and a generation, never a pointer.
- **Types**: one Rust `enum` per schema `[[enum]]` and one `struct` per `[[record]]` (an options record's fields each an
  `Option`), each converted to and from a `Value` with every field checked; `Permission`, `Feature`, `Namespace`,
  `HandleType` and each interface's `<Interface>Binding`, with their names and tables (`ALL`, `name()`, `by_name()`).
- **Traits**: one `<Namespace>Api` a namespace, one `<Interface>Api` an interface, one `<Handle>Api` a handle type
  with methods of its own; each method takes `&self` and the call's `&mut CallCx`, its arguments typed, and returns
  `ApiResult<_>`. `ApiServices` has one accessor a trait, plus `granted(mod, permission)` and `has(feature)`;
  `api::services::Services` implements them all (one file of `services/` a namespace, `frame.rs` the accessors).
- **Tables**: `FUNCTIONS` (path, namespace, permission, contexts, feature, since, cached per frame, asynchronous, its
  callback argument, its handles, its structured and record arguments, and its thunk), `EVENTS` (path, permission,
  phase order, scope, payload, filter), `FILTERS`, `CONSTANTS` (a text, or a record's getter), `MODULES` (specifier,
  namespace, reserved, the JavaScript Claysong ships for it), `HOST_JS`, `ERROR_BASE` and `error_fields`, and the
  write rules (`FLAG_KINDS`, `FLAG_DENY`, `FLAG_RANGES`).
- **Thunks**: `(FUNCTIONS[i].call)(services, cx, args)` checks the context, the permission, the feature, for a
  handle's method the handle the engine puts first, the argument count and each argument (UTF-8, whole numbers
  within ±2^53, enum names, feature names, every field of a record), then calls the service's method with typed
  arguments, and makes its result a `Value` after checking it (`HostError` when the service broke the API's rules).
  The error carries what a script's error needs: the argument and why, the permission, the feature, the name list and
  the name.
- **What the services write**: every trait's methods, and `bindings::resolve::<function>` to settle an asynchronous
  function's Promise with its typed answer. The error classes (`api::ErrorClass`) and the contexts (`api::Context`)
  are written by hand; the generated code checks at compile time that the schema's lists are the same.

How the engine (`script::bind`) makes the modules: at a runtime's start it builds one object per namespace (functions,
event objects with their `on`, constants, a nested namespace on its parent) from the tables (`script::bind::tables`
reads them once), and keeps them; the prelude (`game/crates/script/src/bind/prelude.js`) adds the error classes to the
module `"claysong"`'s object and freezes them all. When a script imports `"claysong/game"`, the module loader
(`script::modules`) resolves exactly the specifiers of `MODULES` (a reserved one is refused naming why, any other bare
specifier as before) and makes a module whose exports are the frozen object's own members and `default` (the object
itself). Nothing is put on the global.

## The frame's order

Everything a script sees happens at the `acquire` phase, on the game's main thread, in one call of the game side's
runtime (`longshot-game::runtime`'s `frame`), always in this order: the loader's frame (`api::loader`'s
`Loader::frame`), then the game's test mode's (`longshot-game::mod_tests`), then the services' frame
(`api::services`' `Services::frame`, `game/crates/api/src/services/frame.rs`). Each service keeps its place by its
events' `order` in the schema; the fake game runs the same `Services::frame` (`game/crates/modtool/src/testing_game/session.rs`).

`Loader::frame`:

1. The Mods tab's edits, then the player's answers to the permission prompt; a mod that waited for a grant, or one in
   the start queue, starts (one a frame, in the resolver's load order).
2. The native system mods' `frame`.
3. `dev.reloading` (18) and the reloads ([dev.md](dev.md)), then `stopping` (19) and the Mods tab's switches
   (a mod turned off is stopped, one turned on starts at the next frame; [lifecycle](scripting.md#when-the-player-turns-your-mod-off)).
4. The mods that stopped reaped, and the Mods tab's rows published.

In the game's test mode, a mod's test runner starts or ends next ([testing.md](testing.md)).

`Services::frame`:

5. The frame begins for the engine (`ScriptHost::frame_begin`). A write of Hero's life is kept before anything reads
   it; the game's save moments (the stores and the journal follow them); then the API's Promises settled since
   (`ScriptHost::settle`, `permissions.request`'s among them).
6. `game.frame` (0), `game.textShown`'s filters, `storage.save.loaded` (1), then the timers due (`time.after`,
   `time.every`, `game.after`).
7. `game.update` (2), `items.checked` and `items.granted` (3, 4), the actors' poll and `actors.removed`, `spawned`,
   `died`, `lifted`, `thrown`, `dropped` (5 to 10), then `actors.damaged` (11), `actors.spawn`'s Promises settled from
   what the game made since; then what the mods' worker sites recorded since the last frame, to their listeners
   ([unsafe.md](unsafe.md)).
8. `settings.changed` (12), `settings.readChanged` (13) and `permissions.changed` (14), for each mod on its own.
9. Input settles to the mods: the actions' `pressed` and `released` and a pointer capture's `moved` (15 to 17), then the
   pad's filters, and what the game reads until the next frame.
10. The game's moments ([game-events.md](game-events.md)): `game.mapLoading` and `game.mapLoaded` (20, 21),
    `game.saveWriting` (22), `game.flagChanged` (23) and `game.paused` (24).
11. Mods together (`Services::together_step`): the network's events, the workers' messages, calls between mods and
    their answers, mods' events and registries.
12. The frame's writes (`api::services::writes`), the memory writes, the writes to actors, then a turned-off mod's
    changes undone as the player asked (the journal's frame, [lifecycle](scripting.md#undoing-a-mods-changes)). What an
    export, an event's listener or a flush asked to write is made in this same frame.
13. The frame's end: the data rules' tables for the game, the rays answered and the travels settled, the placed
    sounds heard from this frame's camera, the post-process passes and the world layer published, and the engine's
    end of the frame (`ScriptHost::frame_end`: its numbers and the collector).


## The fake game

`Longshot.exe mod test` (the spec's 13) runs a mod's tests over a fake game, in the builder
(`game/crates/modtool/src/testing_game/`). Nothing of the API is written twice for it:

1. The mod runs in the game's own script engine (`script`: QuickJS-ng, with its budgets and language cuts), compiled
   by the game's own compiler (`script::ts`, oxc), over the API's own services (`api::services`) and the generated
   bindings. A call checks its context, permission, feature and arguments exactly as in the game, and fails the same
   way. A function added to the schema is there as soon as its service is.
2. What is faked, in Rust, is the game under the services: its records in a stand-in host's guest memory, laid out
   as `game-core` reads them (`world.rs`), so the services read the game through the same code; the controller, keyboard
   and mouse (`input.rs`), the camera, UI's headless core (`ui.rs`), the network engine
   (`net.rs`: a test's servers), the disk (`disk.rs`) and the mapped memory of the unsafe tier (`memory.rs`).
3. Each test gets a game of its own (`session.rs`): the engine, the services, the mod started when the test asks
   (`game.start()`, or its first `frames()`). A frame is the game's: the world's frame, the permissions' switches,
   the services' acquire phase with every event, the mods that stopped reaped; then the test's code goes on.
4. The test runs in the game's own test runner (`game/modapi/testing/runner.js`, in its fake mode); `fake.js` adds the
   fake game's members to a test's `game` (`setActor`, `enterMap`, `grant`...), each a call into `hooks.rs`. Its
   types are `game/modapi/testing/claysong-testing.d.ts`, which `mod types` writes into a mod's
   `types/claysong-testing.d.ts`.

This runs the mod's code outside the game's sandbox: **it is fidelity, not security**, and the guide tells authors to
run only the tests of mods they trust.

`check` compiles and links the mod's modules without running them (an import that names no file, or a name a module
does not export, fails there), applies the lint rules (`lint.rs`: the permissions each member needs, read from the
schema, against those the manifest declares, with `scan.rs`'s reading of the source), and with `--types` runs
TypeScript 7's `tsgo --noEmit`. `pack` writes the `.lsmod` after checking its names against the game's rules for an
archive's names (`content::archive`; [packages](packages.md)). There is no `build`: the game compiles `src/` itself.
`types` writes the mod's `types/` from the API's declarations and its manifest's `requires` and `settings`; a
library's `mod.d.ts` with `--lib`, from its exports' isolated declarations (oxc's). The rest of the spec's loop is [the tools](tools.md).

## Adding to the API

1. Add the namespace's file to `game/modapi/schema/` and its name to `api.toml`'s list (a nested namespace after its
   parent), or add members to an existing file. A new module is a `[[module]]` in `api.toml` (drop `reserved` from one
   that was kept for it). New permissions go to `api.toml` with their first user. A function that will grow takes a
   trailing options record now.
2. `cargo run -p schema-gen`.
3. When a service reads a part of the game the fake game does not have yet, add it under
   `game/crates/modtool/src/testing_game/` (and a setter in `fake.js` when a test sets it up).
4. Build `api`: its `build.rs` makes the bindings again, and the new namespace's trait (`<Namespace>Api`, with the
   accessor of `ApiServices`) or the new methods of an existing one fail the build until `Services` implements them.
   Write them in a file of `game/crates/api/src/services/` (`game.rs` for `claysong/game`'s; a new namespace gets a
   file of its own, a `mod` line in `services/mod.rs` and its accessor in `services/frame.rs`); a service that reads
   or writes the game does it through `game-core`, never by an address of its own. Turn its feature on in
   `api::services::features` once the game gives what it needs: until then the function throws `NotAvailableError`
   and its feature stays absent. A service with events fires them from its step in `Services::frame`, at its order.
   Test it beside its code (the services' tests use `MainThread::for_tests()` and the fakes of `host-sys` and `game-core`).
5. Bump `[api] version` (and the API package's `version`) when the release that carries the change is cut; while the
   API is 0.x, a minor may break.

## Where the later namespaces go

| Spec section | Namespace (module) | Permission | Milestone | Notes for the schema |
|---|---|---|---|---|
| 7.6 | `dev` (`keep`), event `reloading` | none | M4 piece 5 | **In** ([dev.md](dev.md)): its own module (`claysong/dev`), with `settings`, `permissions` and `time` beside it ([settings.md](settings.md)) |
| 11 | `ui`, settings (`claysong/ui` and `claysong/ui/jsx-runtime`: JavaScript, [Modules implemented in JavaScript](#modules-implemented-in-javascript)) | `ui.*` | M4 pieces 6 and 7 | The modules are here; the permissions `ui.hud`, `ui.window`, `ui.settings` arrive with a schema user (checked at mount), and the settings registry (`native.settings`) with the settings service |
| 9.3 | `game.flags.set`, `player.set` | `state.write` | M7 piece 1 | **Done** (writes.md). Checked at the call, made after `update` (reads within a frame see its snapshot); `player.set` takes a record (`PlayerChanges`) |
| 8.2 | `once()`/`next()` and intercepting filters on events | as the event's | later | Additive on `Event<T>`; `on()`'s options record grows fields (priority). Events filtered by value (`filter`) are in |
| 8.2, 9.3 | `rules` (data rules) | `state.write` | M7 piece 2 | **In** for damage ([rules.md](rules.md), [docs/dev/reference/actors.md](../dev/reference/actors.md)): a rule is an options record argument (records inside it), `api::services::rules` makes one table per kind and the game applies it at the site (an inline table rule, [hooks.md](../dev/reference/hooks.md#inline-data-rules)); `rewards` **in** (a namespace with its own `add`, its `Rule` handles beside the damage rules', under the claim `items.rewards`: [rules.md](rules.md#rewards)); `actorLife` **in** (an actor's maximum life as the game sets it up, applied at two inline sites: [rules.md](rules.md#an-actors-health-at-spawn-actorlife)); `prices` **in**, Preview (a shop offer's price, under the claim `items.prices`: [rules.md](rules.md#prices)); `heals`, `falls`, `rupees` **in**, Preview (amounts scaled: [rules.md](rules.md#scales)); `bottles` **in**, Preview (what an empty bottle is filled with: [rules.md](rules.md#bottles)) |
| 9.1 | `items` | `items.read`, `items.grant` | **In** (checks, items, grants: [docs/dev/reference/items.md](../dev/reference/items.md)); the rest M7 piece 3 | `grant(item, options?)` takes the options record `GrantOptions` (`optional = true`: it may be left out) and answers with a Promise of a `GrantResult` (`given` when the item arrived, `known`, `dropped`); `items.rewards` is a data rule (below) |
| 6.2 | `content` (`claysong/content`), context `content` | `content.add`, `content.patch` | M5 piece 6 | **In** ([content.md](content.md), [docs/dev/reference/content.md](../dev/reference/content.md)): the first context besides `mod` and `worker`, whose functions are callable only there (the schema crate refuses another), each taking one structured `value` (its shape in the namespace's `ts_types`, TypeScript the module declares) and returning a game name; `content.read` **in** (`row`, `text`, `actorName`... under its own `content.read`: [docs/dev/reference/content.md](../dev/reference/content.md#reading-the-merged-data)); `content.patch` **in** (`patch`: a `patches/` file's JSON as a call, the stage writing it as that file, its first user) |
| 9.3 | `actors` | `actors.read`, `actors.write`, `actors.spawn` | M7 piece 4 | **In** for reading ([actors.md](actors.md)): the first handles (`Actor`, and `Rule`), a list of records, filtered events. A handle that is gone answers null and false rather than throwing `StaleHandleError` (a game object's: [Handles](#handles)); `actors.write` **in** for life and position (`setLife`, `setPosition`: methods of `Actor` with `method = true`, answering a `bool` at the call, made at the actor's own update: [actors.md](actors.md#writes)); spawning **in** under its own `actors.spawn` (`spawn`, async, its Promise settled with the list's key, and `remove` of the mod's own: [actors.md](actors.md#spawning), over the create co-op's #68 makes its bodies with: [docs/dev/reference/actors.md](../dev/reference/actors.md#spawning)); attaching **in** under `actors.write` (`attach`, `detach`, `attached`, methods too: the game's model bind made at the child's own update, [actors.md](actors.md#attaching)); answers **in** for three behaviour-tree queries (`answer`, a callback and a subscription: [actors.md](actors.md#answers)) |
| 9.9 | `input` | `input.read`, `input.write` | M7 piece 6 | **In** ([input.md](input.md)): handles that the mod releases, and the first [filter](#filters); the filter needs no site (plan S1) |
| 9.10 | `camera` | `state.read`, `camera.write` | M7 piece 6 | **In** ([camera.md](camera.md)). Spec 12.4's `camera.control`, named for what it changes as `state.write` is |
| 9.4 | `net` (`claysong/net`: JavaScript) | `net:<origin>`, `net:*`, `net.lan` | M7 | **In** ([net.md](net.md)). The permission grammar has its pattern form (`net:<origin>`); the network is the engine of `host/net_engine.h`, or its Rust port in the builder when the game is confined ([net-engine.md](../dev/reference/net-engine.md)) |
| 9.4.1 | `ipc` (`claysong/ipc`: JavaScript) | `ipc` | | **In** for system mods ([ipc.md](ipc.md)): a local endpoint the manifest's `ipc` declares, opened by the same engine; only an endpoint a system mod of this build declares (`SYSTEM_IPC`, the generated table of `api::system`) |
| 9.8 | `mods` (`claysong/mods`: JavaScript) | none | M7 | **In** ([mods-together.md](mods-together.md)): exports (`"mod:<id>"`), events, registries, claims; values cross as the value model |
| 7.4 | `worker` (`claysong/worker`: JavaScript) | none | M7 | **In** ([workers.md](workers.md)): a worker's runtime imports `claysong`, `claysong/log`, `claysong/worker` and `claysong/files` |
| 7.6 | `stopping` (of `claysong`) | none | | **In** ([its guide](scripting.md#when-the-player-turns-your-mod-off)): the Mods tab's switch while the game runs |
| 9 | `audio` | `audio` | M7 | **In** ([audio.md](audio.md)): `Sound`, a mod's resource; `Voice`, a handle that ends rather than being released (its methods answer `false`, as a game object's); `playAt`/`playOn` as module methods, since a handle's own method makes no handle yet and an options record holds no handle or `Vec3`; setters (`setVolume`) rather than properties |
| | `files` (`claysong/files`), JSON modules | none | | **In** ([data-files.md](data-files.md)): the mod's own files, read-only: `text`, `bytes` and `json` async in the mod's script (`bytes` an async `bytes` result), `textSync` and `bytesSync` in a worker and the content module, `list`, `exists` and `size` in all three; `NotFoundError`. A JSON file imported with `with { type: "json" }` (the runtime's loader takes import attributes) |
| 9.7 | `session` | `session` | M9 | |
| 10 | `gfx` (`claysong/gfx`), later `world` | `gfx.shader`, later `gfx.world` | M10 | **In** for screen effects ([gfx.md](gfx.md)): `gfx.effect(options)` takes one structured `value` (its TypeScript type `EffectOptions` written by hand with `ts`, as a record cannot hold a `value` field), checked by `api::services::gfx`; the `Effect` handle's `set` takes the params as a `value` too. The world layer **in** (`gfx.world`, under its own `gfx.world`: [world.md](world.md)); models later |
| 9 | `world` (`ray`, `rayAll`) | `state.read` | | A Promise of the first hit (or every hit, nearest first) by kind: the ground, objects, characters and water unless turned off, Hero only when turned on, an actor passed through (`ignore`), the hit actor's key for a mod with `actors.read`; cast by the game's physics step after the frame that asked it (at most 64 a frame a mod; null after 4 frames uncast) |
| 8.6 | `native` (`call`) and native source mods | none (the mod is marked unsafe) | M11 | **Removed**: native C mods are gone; Claysong's own native code is Rust system mods (game/DESIGN.md) |
| | `behaviour` (`claysong/behaviour`: JavaScript) | `actors.read` | the actor kit | **In** ([behaviour.md](behaviour.md)): scripted components on actor types |
| 8.3, 12.4 | `memory`, `romfs`, `hooks` | `memory.read`, `memory.write`, `romfs.read`, `hooks.unsafe` | M11 | **In** ([unsafe.md](unsafe.md)): `bytes` results and parameters; `hooks.listen` by the site's name in the mod's own `sites.toml` (not a namespace a site: a mod's sites are its own, and are known at the build, not to the schema) |

Each later phase (for example one after the job threads join, if plan S1's trace finds it) is a new `[[phase]]` in
`api.toml`; events name their phase, so nothing else changes.
