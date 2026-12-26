# UI cases

**A test mod, never to be published.** It holds one small UI tree per rule of `claysong/ui`'s reconciler
([Mods' UI](../../ui.md)), picked by its setting `case`, which each test sets before the mod starts
(`game.setSetting("case", "keys")`).

Its tests ([test/reconciler.test.ts](test/reconciler.test.ts)) check, through the fake game's UI (`game.ui`, which
applies each batch with the game's own host and lays it out as the game does): the first batch's changes; an idle tree
sends nothing; keyed children keep their state and move with `insert` only, and one removed is one `remove`; effects
run after the commit and are cleaned up when their component goes; a component that throws is a fault naming it, and
its mount is taken down; hooks out of order are a fault saying which; `useFrame` runs each frame; `useGame` renders
again only when its value changes; `useSetting` reads, sets and hears a declared setting, and `SettingRow` draws one,
on the mod's settings page; a `Slot` filled by a mount on it shows after the window's own children; text typed and
submitted into a `TextInput`, and a `List`'s row pressed; a batch the host refuses (a style's value out of its range)
is a fault and nothing of it is kept; a `Canvas` draws when it renders and sends its list only when it changed, an
`onDraw` that throws is a fault of the component around it, and past 10,000 commands the draw call throws; an `Image`
whose file is not there fails and keeps its place, and an `Icon` name that is no icon is refused; HUD roots mounted
from an effect (one with `hideWithGame: false`); `project()`'s `behind`; `memo`.

Run them from the root of a Claysong checkout (no game needed: they run headless on the game's own engine over a fake
game; or `Longshot.exe mod test` in this folder):

```sh
Longshot.exe mod test docs/modding/examples/ui-cases
```

It is TSX, laid out as [the guide](../../scripting.md#getting-started) says:
[src/main.tsx](src/main.tsx) and its tests in `test/*.test.ts`. The game loads `src/` from this folder and
compiles it as it loads it: there is nothing to build.
