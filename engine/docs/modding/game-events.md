# The game's moments: maps, saves, flags, the pause, songs and texts

`claysong/game` tells a mod when something happens in the game, so it does not have to read the state every frame
and compare: a map begins and finishes loading, the game asks for a save, a flag the mod named changes, the game is
paused or runs again, the clayflute recognises a song. Another,
`textShown`, is a [filter](reference.md#textshown) over the texts the game shows; it is in the API and the fake game,
and Preview in the game (built, not yet run there). Every one needs `state.read` (`textShown`: `state.write`). The [reference](reference.md) has each
signature; [map-journal](examples/map-journal) uses every one of them.

```ts
import { flagChanged, mapLoaded, mapLoading, saveWriting } from "claysong/game";
import log from "claysong/log";

mapLoading.on((e) => log.info(`leaving ${e.from ?? "the title screen"}`));
mapLoaded.on((e) => log.info(`in ${e.map}`));
saveWriting.on(() => log.info("the game is saving"));
flagChanged.on((e) => log.info(`life ${e.previous} -> ${e.value}`), { flag: "PlayerStatus.Life" });
```

## When they come

Each is seen at the frame's serial point after it happened, as the actors' and the items' events are, and they come
last in the frame: after `update`, the other events, the frame's writes, `dev.reloading` and `stopping`
(orders 20 to 24, and 28 for songPlayed, [the frame's order](api-schema.md#the-frames-order)). So:

- a write a listener makes (`flags.set`, `player.set`) is made at the next frame's writes, one frame later than one
  made in `update`;
- a UI change a listener makes is drawn from the next frame on.

## mapLoading and mapLoaded

`mapLoading` comes the first frame the game says a map is loading, with `from`, the map being left (`null` from the
title screen, or for the first load the mod sees). `mapLoaded` comes the first frame the load is over, with `map`, the
map now loaded, and the same `from`. Map names are the game's own (`state().map` gives the same), until Claysong's
name list exists.

- A load always has both, a frame or more apart. A map that changes with no load seen between two frames is told as
  both in the same frame.
- When a mod starts listening while Hero is already in a map, that map is not told: read `state().map`.
- A load that is under way when the mod starts listening is told only at its end, with `from` `null`.
- A load that ends with no map (back to the title screen) tells no `mapLoaded`.

## saveWriting

The game asked for a save: the player's, an autosave, or a Transition autosave the Insert menu leaves on (one it turns
off is no save). It is told the frame after the request, while the game writes; whether the write succeeds is not
told. Two requests in a frame are two events.

`storage.save`'s data goes with the save as it was when that frame began ([Storage](storage.md)): what belongs in this
save must be in `storage.save` before, at `update`. `saveWriting` is for telling the player, or starting what comes
after a save.

## paused

`paused` tells when the game is paused and when it runs again: `{ frame, paused, game, mod }`. `game` is the game's own
pause (its pause menu and the screens inside it, or its game over screen), `mod` a mod's [`pause()`](camera.md) (this
mod's or another's), `paused` either. It is told the first frame either changes, so opening the pause menu during a
mod's pause tells `game: true` with `paused` still true.

```ts
import { paused } from "claysong/game";
import log from "claysong/log";

paused.on((e) => { if (e.game) log.info("the pause menu is open"); else if (!e.paused) log.info("playing again"); });
```

- It is read from the game's **pause manager**, the one its pause menu, its loads and its events ask
  ([camera.md for contributors](../dev/reference/camera.md#the-games-pause-manager)): the menu asks for its own pause
  types, which are what `game` means. Loads, warps and cutscenes pause the game too, for their own reasons, and do not
  make it `paused`: `mapLoading` and `state().mode` (`loading`, `movie`) tell those.
- When a mod starts listening while the game is paused, that pause is not told: `state().mode` reads `paused`.
- A pause shorter than a frame is not seen. Nothing is read while no running mod listens.

## flagChanged

`flagChanged` tells a listener of **one flag it names**, and only that one: `on(listener, { flag })` without the filter,
or with an empty one, is an `ArgumentError`. The game reads only the flags some running mod's listener names, once a
frame each; nothing else costs anything. To watch several flags, subscribe once for each.

```ts
for (const flag of ["PlayerStatus.Life", "PlayerStatus.CurrentRupee"])
  flagChanged.on((e) => log.info(`${e.flag}: ${e.previous} -> ${e.value}`), { flag });
```

- `value` and `previous` are as `flags.get` reads them: a switch 0 or 1, a counter its number.
- A change and its change back within one frame are not seen: the flag is read once a frame.
- The first read of a flag after a listener names it tells nothing (there is nothing to compare with); nor do the
  frames when the game's flags do not exist yet (before the title screen).
- A name the game does not have is refused at `on()` with `UnknownNameError` once the game's flags exist (before then
  it is taken, and simply never told). A name is 1 to 256 bytes.
- At most 256 flags are watched at once, all mods together: one more is a `LimitError`. The same flag named by two
  listeners counts once.

## Songs

`songPlayed` tells which song the clayflute recognised, and how it was played: `"microphone"` (sung or played on an
instrument, through the game's own ClayFlute Mic Input option) or `"buttons"` (the controller's, the keyboard's,
Claysong's note controls, or a mod's presses). A try at the clayflute is told once, at the first frame after the game
recognised the song, whatever the song then does (a warp the player turns down, a song nothing here answers). A filter
keeps a listener to one song, one way of playing, or both:

```ts
import { songPlayed } from "claysong/game";
import log from "claysong/log";

songPlayed.on((e) => log.info(`${e.song} on the ${e.source}`));
songPlayed.on(() => log.info("the sun, sung"), { song: "sunsSong", source: "microphone" });
```

- `song` is one of the game's thirteen, in its own order: `monarchsLullaby`, `steedsSong`, `sariasSong`, `sunsSong`,
  `songOfTime`, `songOfStorms`, the six warps (`minuetOfForest` to `preludeOfLight`) and `scarecrowsSong`.
- A try is `"buttons"` when one note button went down during it (a button already held as the clayflute came out is no
  note until it is let go and pressed again), and `"microphone"` when none did and the game listened on the microphone:
  its option on, and the Insert menu's Microphone not Off.

**A flag bound to how it was played.** By the time `songPlayed` is told, the game has gone on with the song: its event
flow has already branched. A flow that must branch on how the song was played (with a [typed patch](files.md))
reads a content flag Claysong sets at the moment the song is recognised, on the game's own thread, before the flow goes
on: `bind: "clayflute.sung"` on a `bool` [content flag](content.md#flags), true heard and false on the buttons.

```ts
import { flag } from "claysong/content";

flag({ id: "Sung", kind: "bool", bind: "clayflute.sung" });   // a flow patch's "flag": ":Sung" reads it
```

Both come from the hook site `clayflute.melody`: `has("game.songPlayed")` says whether this game build has it, and so
whether a bound flag is set.

## textShown (Preview)

`textShown(filter)` lets a mod change a text the game is about to show in a message box (dialogue, a sign, GuideWisp): the
filter gets a draft `{ frame, file, label, text }` once for each new text, at the frame after the game took it from its
message file, and what the filters leave in `draft.text` is shown when the box sets it on its pane. `file` and `label`
say which message it is (as [`content.text`](content.md) names one) and cannot be changed. Filters chain in load order;
`draft.cancel()` shows an empty text and runs no later filter; `{ exclusive: true }` takes the claim `text`. It needs
`state.write`.

The text's control codes (a colour, a button's icon, a page break, the player's name) are tags in the draft, as
`content.text` writes them: a tag Claysong names by its name (`{page}`), any other by its numbers
(`{tag:<group>.<type>:<hex>}`), and `{{` and `}}` for braces. Keep the tags you do not mean to change; add one as
`content.text` takes it. A text whose tags do not read is shown as the game had it, and the log says why. A text longer
than 4,096 bytes is not filtered.

```ts
import { has } from "claysong";
import { textShown } from "claysong/game";

if (has("game.textShown"))
  textShown((draft) => {
    if (draft.file === "Test/Made.msbt") draft.text = draft.text.replace(/ {2,}/g, " ");
  });
```

**Preview**: the game side is built and tested without the game but not yet run in it, so `has("game.textShown")` is
false and subscribing is `NotAvailableError` in this build ([what a run must show](../dev/reference/game-events.md#textshown)).
Ask `has()` first, as above.

## In the fake game

[`Longshot.exe mod test`](testing.md) runs them all. What a test scripts:

| The game | In a test |
|---|---|
| A map loads | `game.setState({ mode: "loading" })`, frames, then `game.enterMap(map)`: `mapLoading` at the frame the mode became `loading`, `mapLoaded` at the frame after `enterMap` |
| A map changes with no load | `game.enterMap(map)` alone: both in one frame |
| The title screen | `game.toTitle()`: the next load's `from` is `null` |
| A save | `game.saveGame(slot)`: `saveWriting` at the next frame |
| A flag changes | `game.setFlag(name, value)`: `flagChanged` at the next frame, for a listener that named it; set the flag before the mod starts, or `on()` refuses the name, as the game does |
| A song | `game.playSong(song, { source })` (`source` `"buttons"`, the default, or `"microphone"`): the running mods' flags bound to `"clayflute.sung"` set at once (the fake game has a content flag once a test sets it: `game.setFlag(name, false, { kind: "bool" })`), `songPlayed` at the next frame |
| The game's pause | `game.setGamePaused(true)` (and `false`): `paused` with `game: true` (`false`) at the next frame; `state().mode` is set apart, with `game.setState` |
| A text shown | `game.allowTextShown()` before the first frame, then `game.showText(text, { file, label })` (the text with its tags, as the draft has it): the filters run at the next frame, and `game.texts` has `{ frame, file, label, text, shown }` |
