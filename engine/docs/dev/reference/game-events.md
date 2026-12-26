# Game events

How the mods' reads of the game and its moments work inside the game: `game.state`, `player.state`, `game.flags`, and
the events `mapLoading`, `mapLoaded`, `saveWriting`, `flagChanged`, `paused` and the filter `textShown`. What a mod sees
is [Game events](../../modding/game-events.md) in the modding docs.

| What | Where |
|---|---|
| The API: the reads, the events, the filter | `game/crates/api/src/services/game.rs` |
| A map's load, the save requests, the watched flags | `game/crates/game-core/src/watch.rs` |
| The game's state: mode, map, age, time of day, loads | `game/crates/game-core/src/state.rs` |
| Hero's numbers: position, velocity, life, rupees, wallet | `game/crates/game-core/src/player.rs`, `game/crates/game-core/src/layout/player.rs` |
| The texts a message box shows | `game/crates/game-core/src/texts.rs`, `game/crates/game-core/src/layout/texts.rs` |
| The pause manager behind `paused` | [Camera: the game's pause manager](camera.md#the-games-pause-manager) |
| Which features a build has | `game/crates/api/src/services/features.rs` |
| The checks | `cargo test -p api`, `cargo test -p game-core` |

## Reads and events

Every read is bounded (game-core's, never a fault), made on the main thread at the acquire phase, and carries the frame it was
made in. The events are polled once a frame while a mod listens; with no listener every watch is off and nothing of the
game is read.

- **A map load** is the game's flag `Sequence_IsLoadingBanc` going on and off again, the map being
  `Sequence_CurrentBanc` (both read by `game_core::state`). The map left is the last one read while nothing loaded and the
  game was not on the title screen. A load that starts and ends between two polls, or a map changed with no load
  seen, is told as both events.
- **A save request** is the save manager's, at the site `save.request` (past the Transition autosave's suppression):
  counted on the game's thread (`game_core::watch::note_save`) and taken at the next poll.
- **A watched flag** (up to 256, `game_core::watch::FLAGS_MAX`) is read by its hash through `game_core::flags` once a poll and
  compared with the last read. The game's flags have many writers on many threads, so no writer is hooked: a change and
  its change back between two polls are not seen.
- **`paused`** reads the game's pause manager: the pause menu's types and the game over screen's are what its `game`
  means. Loads, warps and cutscenes pause too, and are not `paused`.

## The time of day, the wallet and Hero's velocity

Three fields read from the game's code since 2026-11-20, each absent (null) when its read fails:

- **`state().timeOfDay`**, 0 up to 24: the world's clock as `QueryWorldGetCurrentTime` reads it (`game_core::state::hours`).
  The world's holder, the world, its clock and the clock's record are followed pointer by pointer, and the read is
  made only when the clock's time method in its vtable is the one the build's locations name
  (`state_worldClockTime`). The record holds whole seconds since midnight in one of two fields, chosen by a flag bit,
  taken modulo a day. Not read on the title screen.
- **`player.state().maxRupees`**: the wallet's size, the Int flag the pouch's caps' struct names for its member Rupee
  (`0xe0010a50`), which `QueryIsRupeeMax` (f_80a876a0) compares the rupees with. Left out (0) while the game has not
  set it.
- **`player.state().velocity`**: the linear velocity, in metres a second, of the body of Hero's character
  controller, reached through his actor's components. Read only when the controller's `ChangePosition` method is the
  game's (`actors_cctChangePosition`), and only while he is present; finite and within 10 km/s, else not read.

## textShown

`game.textShown` lets a mod's filter change a message box's text. It is **Preview**: built and tested without the game,
not yet run in it, so `features.rs` lists it as absent (`has("game.textShown")` is false). Two sites, both on the
game's job threads, are on only while something watches (`game_core::texts::watch`):

- **`text.opened`**, before the dialog's text lookup is tested (f_80a8c460 +0x50): the lookup answered 0, so the text is
  at the screen's text fields, from the file and label the call was given (x20, x21). The text (up to 4,096 bytes), its
  file and label are copied into a queue the main thread empties at the acquire phase. Nothing of the game is changed.
- **`text.set`**, before the screen's update hands the text to its letter animation's set-text (f_80795090 +0x4d0: x0
  the animation control, x1 the text, w2 its bytes). A text a mod changed has a buffer waiting, found by the text's
  hash and length: x1 and w2 are pointed at it. The pane keeps the pointer and copies nothing, so the buffer lives
  until that control's next text.

The buffers are a pool of 16 entries of 4,096 bytes from the system region, each free, filling, ready or shown; the
state is the only word both threads write, by compare-and-swap. A ready entry no set-text took within 600 frames is
freed.

### What a game run must show

- Whether a frame passes between the two sites. The filters run at the acquire phase between them: if the box sets the
  text in the same frame it took it, the change comes too late for that text, and the box needs holding for a frame.
- That a changed text is shown whole and the buffer is freed at the control's next text.
- That with no filter the sites stay off and cost nothing.
