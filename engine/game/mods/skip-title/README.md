# Skip title screen (`system/skip-title`)

A system mod.

Skip title screen starts a launch straight in the most recent saved game: no title screen, no file list, no check
and no presses. With no save yet, it turns itself off, says why in the log, and the title screen shows as always.
Skip opening skips the new-game opening (the story movie and GuideWisp waking Hero) and leaves later cutscenes alone.

## How

The engine does it (`game/crates/api/src/title_skip.rs`), armed at the game's start, before the game reads its title,
by the mod's `system = { titleSkip = "skip_title_screen" }` in `mod.toml` while the row is on. The mod's script only
reads the result (`saves.titleSkip()`) and turns the row off when there was no save to start in:

1. **The save**: the launcher's slot (`HOS_START_SLOT`) when it set one, else the newest save the file list can load:
   a `slot_00` to `slot_05` folder with its `progress.sav` and `caption.sav`, the newest by `progress.sav`'s time.
2. **The title graph**: when the game opens `Sequence/NormalTitle.module.ainb`, it is served a copy whose save branch
   goes from the title's setup straight to the saved-game load (two links changed, found by the graph's shape:
   `content::ainb::title`). The title's setup still runs. A graph of another shape is left alone, and the title shows.
3. **The pick**: once the title's graph has started, the save is picked as a card of the file list picks it
   (`game_core::title`), and the game loads it its own way.

`storage.saves.titleSkip()` says where it is: `none`, `waiting`, `changed`, `picked`, `refused` or `failed`, with the
slot and why. The engine's log lines all begin `skip title:`.

## Settings and keys

- `skip_title_screen` (toggle, off; Gameplay tab; applies after a restart; legacy id 44). The mod turns it off when
  there is no save it can start in, or the pick failed.
- `skip_opening` (toggle, off; Gameplay tab; legacy id 52).

Both are kept in `longshot_options.ini`. No keys.

## For tests and development

`HOS_START_SLOT=<n>` (the launcher's save picker; a profile's `start_slot`) picks the save the run starts in while
the row is on; with the row off the title screen shows, whatever the slot (the launcher keeps the save last picked for
every run). A slot with no save the list can load leaves the title screen, with a log line.

## API and permissions

- `system.titleSkip` in `mod.toml` (system mods only): the engine's title skip, armed by its toggle.
- `claysong/storage`'s `saves.titleSkip()` and `saves.start()` (**`state.read`**).
- `claysong/rules`'s `skips`, under **`state.write`**: the opening's two events skipped.
- `claysong/settings`, `claysong/log`.

## Testing

```sh
Longshot.exe mod test game/mods/skip-title
Longshot.exe mod check game/mods/skip-title
```

The engine's parts have their own tests: `cargo test -p content ainb::title`, `cargo test -p api title_skip`.

## Known gaps

- **A failed pick has no way back to the title.** Once the graph is changed the title screen is gone, so a pick that
  cannot be made (`failed`) lets the game load the save its list last held. The row is turned off, so the next start
  shows the title.
- **Back to title loads the save again while the row is on.** The game keeps the changed title graph it loaded at the
  start and does not read the file again, so its save branch goes straight to the load once more (as in #2464;
  putting the links back while the title's selector runs takes the picture and the input in play). Turn the row off
  and restart to reach the title.

## Why it is built in

It replaces the C host's autoload, keeping its settings' keys and rows; the launcher's start slot goes through it.
