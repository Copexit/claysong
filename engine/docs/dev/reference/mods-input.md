# Mods' input

How `claysong/input` works inside the game: a mod's actions, the controller as the game reads it, a filter's draft,
presses, rumble and the pointer's capture. The player's own input (the controllers, the keyboard, the mouse camera) is
[Input](input.md); what a mod sees is [Input](../../modding/input.md) in the modding docs.

| What | Where |
|---|---|
| The API: actions, `pad.state`, `pad.intercept`, `press`, `rumble`, `pointer.capture` | `game/crates/api/src/services/input.rs` |
| The game side's hand-over to the host | `game/crates/game-core/src/pad.rs` |
| The host's half, applied at every controller read | [`host/pad_mods.c`](../../../host/pad_mods.c), [`host/pad_mods.h`](../../../host/pad_mods.h), `host/nn_hid.c`'s `npad_states` |
| Keys, rumble and the pointer as the host gives them | `game/crates/host-sys/src/input.rs` (`host_sys::input`) |
| The checks | `cargo test -p api` (input), `cargo test -p game-core` (pad) |

## The frame

Everything in the API runs on the main thread. The input step comes after `update` (`input_step`): the actions'
pressed and released events, the pointer's moves, then the filters (`input.pad.intercept`) on a draft of the controller.
A camera rig that looks by the right stick turns by the player's own stick there, before any filter
([Camera](camera.md#an-override-and-its-rig)). With no mod holding an input permission and none of these in use, the
step looks at the running mods' grants and returns, and the game reads its controller as it always did.

An action, a capture and a press are a mod's own: its stop takes them back (the journal's live effects).

## Actions

An action is a keybind setting's key or controller chord (64 actions in all, 16 a mod). A key is read with
`host_sys::input::key_down`, which reads every key as up while the player's input is not the game's (the Insert menu
has it, or another window is in front). A key or chord held from such a time gives no press until it is let go. A
chord is the controller's buttons by name joined with `+`. An action with `consume` keeps its chord's buttons from the
game while the chord holds it.

## The hand-over to the host

The game reads the controller through the host, on whichever thread reads (its job workers too), so the service hands
the host what the mods want at the acquire phase (`game_core::pad`), and `npad_states` applies it at every read:

- **a replacement** of the whole read (the filters' draft) and the buttons kept from it (actions' `consume`):
  `game_core::pad::set`. It lapses 250 ms after it was set: the acquire phase sets it again every frame while a mod wants it,
  so if the phase stops, the player's own controller is back;
- **buttons held until a time** (`input.press`, up to 256 presses at once and 64 calls a mod a frame), added after the
  replacement: `press`, `press_set`;
- **the mouse's movement** taken from the mouse look while a mod captures the pointer (`pointer_hold`). A capture
  applies only while the mod's own window is open.

Each side copies whole records under a sequence count (one writer at a time, readers retry a torn copy), as 8-byte
atomic words, so no lock is taken on the game's read. With nothing watched, set or pressed, the host's read costs one
load.

The player's controller as the game last read it is read once a frame for `pad.state()` and the filters (a torn read
keeps the last). Buttons are in the API's order of 16, the sticks -1 to 1 an axis, y up.

## Rumble

`input.rumble` goes to the host's rumble (`host_sys::input::rumble`), at most 10 a second a mod (more are dropped,
not refused). A stopped mod's rumble is ended.
