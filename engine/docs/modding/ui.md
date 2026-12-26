# Mods' UI

`claysong/ui` is the mods' UI: components, hooks and a reconciler in the mod's own script, over a small set of
**primitives** whose layout (taffy), text (parley: complex scripts, bidirectional text, emoji), focus and drawing the
game does in Rust, styled by **interned styles** with **states** and the player's **theme tokens**, with a **kit** of
ready controls written in TypeScript over them. Its modules are `claysong/ui`, `claysong/ui/jsx-runtime` and
`claysong/ui/kit`. How it works inside, and its wire format, are [game/DESIGN.md](../../game/DESIGN.md)'s "The mods' UI
in Rust"; the renderer's side is [docs/dev/reference/ui-draw-list.md](../dev/reference/ui-draw-list.md).

## A first HUD and window

`tsconfig.json` as [the guide's](scripting.md#typescript-settings), with `"jsxImportSource": "claysong/ui"` (the
game compiles every `.tsx` the same way whatever it says; the line is for the type checker):

```tsx
import { Box, Text, Window, mount, styles, useGame } from "claysong/ui";
import { Button, Card, Row, Progress } from "claysong/ui/kit";
import player from "claysong/player";

const s = styles({
  hud: { padding: "$space.3", gap: "$space.2", background: "$shade", borderRadius: "$radius" },
  hearts: { color: "$danger", fontSize: "$text.large", fontWeight: "bold" },
});

function Hearts() {
  const life = useGame(() => player.state()?.life ?? 0);
  return (
    <Box style={s.hud}>
      <Text style={s.hearts}>{life / 4} hearts</Text>
      <Progress value={life} max={80} />
    </Box>
  );
}
mount(<Hearts />, { surface: "hud", region: "top-left" });

const tools = mount(
  <Window title="Tools" width={600}>
    <Card>
      <Row justify="end"><Button onPress={() => tools.close()}>Close</Button></Row>
    </Card>
  </Window>,
);
```

A HUD root, the settings page and any root that is not a `Window` or a `World` say their surface in `mount()`'s options
(`surface: "hud"`, `"settings"`, `"slot"`); a `Window` is a window unless it says `"debug"` (a
[debug page](#a-debug-page)), and a `World` goes on the world. A HUD root's options: `region`, `id` and `title`
(its name and label in the Mods tab's HUD layout, where the player may move it to another region or hide it), `anchor`
and `margin`, `hideWithGame`. A slot's: `mod` and `name` (the slot's owner and its name). Permissions are
`claysong/ui`'s: `ui.hud`, `ui.window`, `ui.settings`, and `gfx.world` for a `World`.

## The primitives

| Primitive | What it is |
|---|---|
| `Box` | a flex (or grid) container; everything a box looks like is its style |
| `Text` | text (its children), shaped by the game: complex scripts, bidirectional text, emoji; `maxLines` cuts it with an ellipsis |
| `Image`, `Icon` | a PNG of the mod's folder (`src`, `fit`, `tint`); a built-in icon (`name`) in the text's colour and size, or the game's picture of an item (`item`: `"Item_Bomb"`), `tint` either's |
| `Pressable` | what the focus reaches and the player presses (`onPress`), with any children; its states are its styles' |
| `List` | a virtualised list: `items` (or `count`), `itemSize`, `render(item, index)`, `keyOf`, `selected`, `onPress`, `onChange`, `onRange` |
| `Slider`, `Choice`, `Keybind`, `TextInput` | the inputs: controlled (`value`, `onChange`), each with `disabled`, `label`, `help`, `focusKey`, `autoFocus`, `onFocus`, `onBlur`, `onReset` |
| `Scroll` | its children scrolled (`axis`: `"block"`, `"inline"`, `"both"`; `follow: "end"` for a log) |
| `Canvas` | free drawing, `onDraw(d)` as [below](#free-drawing-canvas), its colours tokens too (`"$accent"`) |
| `ButtonPrompt` | the player's controller's glyph for an action, or a key cap (`action`, `keyName`) |
| `Window` | a window: `title`, `x`, `y`, `width`, `height`, `resizable`, `dock` (`"top"`, `"bottom"`, `"start"`, `"end"`), `passInput`, `closeOn`, `onClose`, `onMove`, `onResize` |
| `Tabs` | `titles` and its panels as children, the `selected` one shown (`onChange`; without `selected` it keeps its own) |
| `World` | a label over a point of the world: `at` (a point, or an actor the game follows), `offset`, `maxDistance`, `fade`, `occlude` (`"hide"`, `"fade"`, `"none"`, `"depth"`: drawn in the scene), `metres`; display only |
| `Slot` | a place other mods fill by its `name` (`mount(el, { surface: "slot", mod, name })`), as tall as they are; their controls join its window's focus |
| `ModPage` | another mod's settings page drawn in its place (`of`: its id), with its own events |
| `Compare` | a before and after split: its two children over each other, each on its side of a divider the player drags (`value`, 0 to 1, `onChange`; Left and Right while it has the focus) |

A `Slider` shows its value at its end: its own text of the step (`options`: `"Native"`, `"Auto"`) or the number and its
`unit`. A `Window` with `fullscreen` fills the screen and is never dragged. A `Scroll` keeps its `selected` child (an
index) in view, and a `Scroll` or a `List` with `follow: "end"` stays at its end until the player scrolls back from it.

The game does the behaviour of each in Rust: hovering and pressing, dragging a slider or a window, typing into a text
field (with the IME's composition), scrolling, the focus. The mod hears what the player did as events, and the values shown are the mod's.

### The mouse cursor

The game sets the mouse cursor's shape by what a click under it would do, with no work from the mod: a hand over a
`Pressable` (so every kit `Button`, `NavRow`, `Checkbox` and section title), a `Choice`, a `Slider`, a `Keybind`, a
`List`'s rows, a `Tabs`' titles, a dropdown's options and a window's close box, and over a row's name whose click
presses the checkbox beside it; an I-beam over a `TextInput`; left and right over a `Compare` and while a slider is
dragged; four ways while a window is dragged and corner to corner on its grip; the arrow over a disabled control,
a `Canvas`, a `Scroll` and anything else. In the keys' and the controller's mode, and with the cursor hidden or away
from the game's window, it is the arrow. A node the pointer finds (an input, `Tabs`, `Compare`, `Canvas`, `Scroll`)
takes `cursor` to set its own shape over its kind's, by CSS's names: `"default"`, `"pointer"`, `"text"`,
`"not-allowed"`, `"ew-resize"`, `"ns-resize"`, `"nwse-resize"`, `"move"`, `"crosshair"`:

```tsx
<Canvas cursor="crosshair" onPointer={aim} onDraw={drawMap} style={s.map} />
<Pressable cursor="not-allowed" onPress={explainLocked}><Text>Locked</Text></Pressable>
```

## Styles

`styles({...})` makes styles once and gives their ids; a node's `style` names one, or a list (later ones win), or
gives a plain object, which is interned the same way the first time it is seen:

```tsx
const s = styles({
  item: {
    flexDirection: "row", gap: "$space.2", padding: { left: "$space.4", right: "$space.4" },
    minSize: { height: "$row" }, borderRadius: "$radius", border: 2, borderColor: "#00000000",
    hover: { background: "$selected" },
    focus: { borderColor: "$focus" },
    press: { background: "$accent", color: "$accentInk" },
    selected: { fontWeight: "bold" },
    disabled: { opacity: 0.45 },
  },
});
<Pressable style={[s.item, done && { color: "$muted" }]} selected={chosen} onPress={pick}>...</Pressable>
```

- **States.** `hover`, `focus`, `press`, `selected` and `disabled` are blocks of properties that apply, in that order
  over the base, while the node is in that state: a `Pressable`'s own, or for anything inside one, its nearest
  `Pressable`'s (a `Text` in a button turns the button's pressed colour). Nothing runs in the mod for them: the game
  resolves them as the player moves.
- **Interned.** Each distinct definition is one id, sent to the game once with the first node that names it. Those of
  `styles()` are kept for the run; a plain object given as a `style` is counted by the nodes that name it, and let go
  (the game told, at the end of the frame's batch) once none does. A mod holds 4,096 at a time: make the lasting ones
  with `styles()` at the top of a module, and give widgets their changing numbers as props (`value`) rather than a new
  style each frame, which costs a definition sent and resolved each time.
- **Tokens.** A colour is `"#rrggbb"`, `"#rrggbbaa"` or a theme token: `$ink`, `$inkBright`, `$muted`, `$accent`,
  `$accentInk`, `$danger`, `$warn`, `$good`, `$surface`, `$surfaceRaised`, `$surfaceSunken`, `$border`, `$focus`, `$shade`, `$selected`,
  `$hover`, `$card` and `$cardCompact` (a card over the live game, 90% and 70% opaque: the Insert menu's), `$sand` (soft ink: a tab's title, a key cap), `$tab` and `$tabHover` (the selected tab's fill and one under the pointer), `$backdrop`,
  `$backdropGlow`, `$wordmark` (the last three the start-up screen's). A length is virtual px of
  the 1920 x 1080 screen, `"n%"`, `"auto"` or a size token: `$text.small`, `$text.body`, `$text.large`, `$text.title`,
  `$space.0` to `$space.8`, `$radius`, `$radius.small` (a checkbox's corners), `$radius.pill` (round ends; small corners in Classic), `$radius.card` and `$radius.tab` (a card's over the game and a tab's; every radius is the same in Modern dark and Modern blue, and smaller in Classic), `$row`, `$tab` (a header tab's height). Tokens are
  sent as tokens and resolved by the game against the theme the player chose (the Menu theme: Modern dark, Modern blue or Classic),
  so a mod styled by tokens follows it, and a theme change costs the mod nothing.
- **The keys are the libraries' own.** A resolved style is taffy's `Style` (the layout), parley's text properties and a
  small visual of UI's (fill, border colour, corners, shadow, opacity); each key is one of those fields by its own name,
  camelCase, so what taffy's and parley's documentation say of a field holds here. The sides (`padding`, `margin`,
  `inset`, `border`) are physical: one length, or `{ left, right, top, bottom }`, a side left out keeping what it had;
  sizes (`size`, `minSize`, `maxSize`, `gap`) one length or `{ width, height }`. `direction: "rtl"` (inherited) runs a
  row from the right, puts `start` alignment on the right and lays Arabic or Hebrew out as it should. A CSS name is
  refused with UI's (`width` is `size: { width }`, `borderWidth` is `border`).

The properties, by what they are part of (their values and ranges are [the wire format's](../../game/DESIGN.md),
game/DESIGN.md, "Styles"; the types say each):

- **taffy's layout**: `display`, `boxSizing`, `position`, `direction`, `overflow`, `inset`, `margin`, `padding`,
  `border`, `size`, `minSize`, `maxSize`, `aspectRatio`, `alignItems`, `alignSelf`, `justifyItems`, `justifySelf`,
  `alignContent`, `justifyContent`, `gap`, `flexDirection`, `flexWrap`, `flexBasis`, `flexGrow`, `flexShrink`,
  `gridTemplateRows`, `gridTemplateColumns`, `gridAutoFlow`, `gridRow`, `gridColumn`. A `Box` runs its children
  across (taffy's and CSS's `row`); a `Window`'s and a `Scroll`'s run down unless their style gives `flexDirection`;
- **parley's text** (inherited): `color`, `fontSize`, `fontWeight`, `fontStyle`, `lineHeight`, `letterSpacing`,
  `wordSpacing`, `textAlign`, `textWrapMode`;
- **the visual**: `background`, `borderColor`, `borderRadius` (one length, or `{ topLeft, topRight, bottomRight,
  bottomLeft }`), `boxShadow` (`{ x, y, blur, spread, color }`: the box's shape blurred by a true Gaussian, worked out per pixel in
  closed form and dithered, so even a wide, faint one shows no bands, and any blur costs the same: cheap), `radialGradient` (`{ x, y, radius, color }`: a soft
  light, `color` at `x`, `y` of the box, fractions, fading to the box's `background` `radius` virtual px away; the game
  dithers it, so it shows no bands), `opacity`, `accent`, `translate` (`{ x, y }`)
  and `scale`, which move and scale the node as painted, its children with it, keeping its place in the layout;
- **animation** ([below](#animation)): `transition`, `enter`, `exit`.

## Animation

The game animates a style, as CSS does, with no script running a frame of it: a `transition` eases a property from the
value shown to its new one when the node's style changes (a state such as `hover`, a style named or let go of, the
theme), `enter` plays as a node first shows, and `exit` as a HUD root or a window goes.

```tsx
const s = styles({
  toast: {
    background: "$surfaceRaised", padding: "$space.4", borderRadius: "$radius",
    transition: { background: 0.2, scale: { duration: 0.15, easing: "ease-out" } },
    hover: { background: "$selected", scale: 1.05 },
    enter: { opacity: 0, translate: { y: -24 }, duration: 0.3, easing: "ease-out" },
    exit: { opacity: 0, duration: 1 },
  },
});
mount(<Box style={s.toast}><Text>Saved</Text></Box>, { surface: "hud", region: "top", for: 3 });
```

- **`transition`**: seconds for every property, or each property's (and `all`'s) seconds or `{ duration, delay,
  easing }` (at most 60 seconds). The properties that animate: `opacity`, `background`, `color`, `borderColor`,
  `translate`, `scale`, a built-in Icon's `rotate` (degrees) and `size` (between two lengths of px: from or to `auto` or a percentage it changes at once).
  A change halfway eases on from where it is. A state's block gives its own (`hover: { transition: ... }`), merged
  over the base's property by property. A node's `color` eases on the node that sets it (a `Text`); its children
  inherit it as laid out.
- **`enter`** and **`exit`**: `{ opacity, translate, scale, duration, delay, easing }`. Their values are their own:
  a multiple of the node's opacity and scale and a move from its place, each one value (an enter's start, an exit's
  end; the other is none) or `[from, to]`. An enter plays when the node first shows with it (mounted, or inserted into
  a tree shown). An exit is a mounted root's (a HUD root's or a window's): `unmount()`, `close()` or its time running
  out takes it from the mod's tree at once, and the player sees it leave; a mod turned off goes at once.
- **`drift`**: `{ x, y, since, repeat: { every } }`, a move at a constant speed (`x`, `y` virtual px a second)
  since `since` (ms on the present clock: `claysong/time`'s `now()`), added to `translate` by the game at every
  present, so it is smooth at any frame rate, frame generation's too, with no script a frame; with `repeat`, it starts
  again each `every` ms. Give a new `since` (or speed) to take it over: the node jumps to the new move at once. A
  scrolling graph slides this way: drawn when a column arrives, its `since` the column's slot's start
  ([`claysong/stats` `history`](#a-graph-that-slides)).
- **Easing**: CSS's names: `"linear"`, `"ease"` (the default), `"ease-in"`, `"ease-out"`, `"ease-in-out"`,
  `"step-start"`, `"step-end"`, `"cubic-bezier(x1, y1, x2, y2)"`, `"steps(n)"` or `"steps(n, start)"`.
- **`mount(element, { for: seconds })`** shows a root for that long, then unmounts it, its exit playing: its handle's
  `isMounted` turns false. A `unmount()` before then plays it too.
- **Cost.** A node animating is painted again each frame with the values of the moment, by the game: no style is made
  or resolved for a step and nothing is sent. A `size` animating is laid out again too. Animate the painted properties
  where you can; an idle tree costs nothing, as before.
- **Testing.** In `mod test` the clock is the fake game's frames' (`frames(n, { dt })`), `now()`'s too:
  `game.ui.look(node)` gives its `opacity`, `translate` (a drift's move in it) and `scale` at that moment, a root
  leaving included (`leaving: true`).

### A graph that slides

`overflow: "clip"` cuts a node's children to its box, its rounded corners too (`borderRadius`), canvases included. A
graph that scrolls by real time is a clipped box holding a Canvas that slides by `drift`: the script draws only when
new data comes, the game moves it every present.

```tsx
import stats from "claysong/stats";
const h = stats.history(since, false);            // the new columns, stamped with their slot's start (ms)
// ...draw the complete columns into a Canvas (useCanvas, redraw) a column wider than the box on each side, the
// newest complete one just past its right edge...
const slide = { drift: { x: -w / h.slotMs * 1000, since: h.next } };   // a slot's width each slot's time
<Box style={{ size, overflow: "clip", borderRadius: 8 }}><Box style={slide}><Canvas canvas={c} .../></Box></Box>
```

A column then scrolls in at the right edge and out at the left, cut by the box, the newest drawn once complete (a
slot behind the present). A moved node's children stay cut to the box it is in, part of them showing at its edges.

`stats.history(since, raw)` reads the frames since `since` in one call as bytes for typed arrays (`new
Float64Array(h.at)`, `new Float32Array(h.ms)`, ...), `next` what to pass next time: by default the renderer's 62.5 ms
columns of the last 4 s, each with its slowest frame; with `raw` every frame presented (the last 4 s, 4096 at most),
read only while a mod asks. `claysong/time`'s `now()` is the present clock both are stamped on. The example
[sparkline](examples/sparkline) draws one.

## The kit

`claysong/ui/kit` is TypeScript Claysong ships, each control a composition of the primitives and `styles()` a mod
could write itself: `Row`, `Column`, `Stack` (its first child in the flow, the rest over it), `Grid` (`columns`),
`Spacer`, `Divider`, `Section` (`title`: a heading's rows, its title small in the accent; `rule`: a line under it; its title a row that shuts and opens it, a chevron at its end, that turns, its rows eased by their height and not there while it is shut (they cost nothing; they are drawn whole before they are eased in), shut for the session by `id` or title; `shut`: shut until the player opens it; `value`: a muted text on its title row, seen while it is shut; a click on the title leaves the focus where it was; `collapsible={false}` for a fixed one; a page's focus starts at its first row, the title over it reached by Up),
`Card` (`over`: the Insert menu's card over the live game, `compact` for its clearer one), `Badge` (`tone`), `Progress`, `Button` (`variant`: `"secondary"`, a settings row's action drawn as the inputs' well across its room; `"primary"`, an important action in the accent), `Checkbox` (on or off, the launcher's checkbox, with a `label` a whole row that a click anywhere checks; `Toggle` is the same), `Field` (a label and a control in the menu's row: every
Field's control one width, 55% of the row and at least 280, its label the rest on one line; `compact`: the control as wide as it is, the label taking all the rest (a labelled `Checkbox` is such a row); with no label, the control
across the row, from the labels' start to the controls' end), `NavRow` (a connection to another page or a row's own action: a
well across the row, its label, an optional muted `value` and a chevron; `inline` for a row
the mod lays out itself), `Page` and `PageBody` (a page whole, and its rows scrolling in the room left; `page`: its name, its place kept by it), `Pages` (pages shown one at a time, each whole from its first frame), `SubPage` (a page a connection opened: a small Back button before its title, then its rows), `Note` (a line of plain text: `tone` muted or danger, `small`) and `Fact` (a label and its value), both from where the rows' labels start, and
`SettingRow` (one of the mod's [declared settings](settings.md) as its standard row, bound to its value). The Insert
menu is built from these same parts, as any mod would use them ([A settings page](#a-settings-page)). The containers take `gap`, `padding`, `align`, `justify`, `wrap` and `grow` as props; every control
takes a `style` given after its own, so a mod restyles one without copying it. The game compiles the kit the first time a
mod imports it in a run, as it compiles a mod's own TSX.

Each control is one focus stop the keys and the pad reach with Up and Down. A second action belongs on a row of its own
under the control (a choice's verb in the Insert menu is a connection row: a well across the row, a chevron at its
end), never beside a `Slider` or a `Choice`: there Left and Right change the value, so a button beside one is reached
only by the pointer. `game.ui.reachable()` (Testing it, below) checks a page for such a control.

## A settings page

A page of settings, as the Insert menu's own pages are, is the kit's parts over the engine's controls
([settings-page](examples/settings-page) is one whole, with its tests):

```tsx
import { Choice, Slider, mount, useState } from "claysong/ui";
import { Checkbox, Field, Hero, Page, PageBody, Section } from "claysong/ui/kit";

function Look({ onOpen }: { onOpen: () => void }) {
  const [colour, setColour] = useState(0);
  const [glow, setGlow] = useState(true);
  return (
    <Page>
      <PageBody>
        <Section title="Tunic">
          <Field label="Colour">
            <Choice label="Colour" help="The tunic's colour." options={["Forest", "Fire", "Water"]} value={colour}
              onChange={setColour} />
          </Field>
          <Checkbox label="Glow" value={glow} onChange={setGlow} />
        </Section>
        <Hero label="Advanced" onPress={onOpen} />
      </PageBody>
    </Page>
  );
}
```

What each part gives, and where it lives:

- **Rows** (kit): `Field` puts a label at the start and the control in one width at the end, so every row's control
  lines up; `Checkbox` with a label is such a row, its box where the controls start, the whole row its control (a
  click anywhere on it, its label too, checks it once; the pointer lights the row); `NavRow` is a row that opens a page, and the place for a
  row's second action, under it (never beside a Slider or a Choice, whose Left and Right change the value).
- **Headings** (kit): `Section`, its title where the rows' labels start. Text of a page's own goes in a `Note` or a
  `Fact`, which start there too.
- **Sub-pages** (kit): `Pages` shows one of a page and its sub-pages at a time, and `SubPage` is a sub-page's header: a
  Back button (focus key `@back`, which Back presses), then the title on the same line. The focus starts on the
  sub-page's first row; Up from it reaches the button.

  ```tsx
  <Pages at={open ? "advanced" : "look"} keep={["look"]} page={(key, shown, end) => key === "advanced"
    ? (
      <PageBody page="advanced">
        <SubPage back="Back" title="Advanced" onBack={() => setOpen(false)}>
          <Checkbox label="Fast fade" value={fast} onChange={setFast} />
        </SubPage>
        {end}
      </PageBody>
    ) : <Look onOpen={() => setOpen(true)} end={end} />} />
  ```

  A page is drawn out of sight, over as many frames as it takes ([below](#a-big-tree-over-a-few-frames)), then shown at
  once, so no row appears after another; `end`, last in it, is how `Pages` knows. A page `keep` names stays drawn once
  left: going back to it costs nothing. What is out of sight (a panel of `Tabs` not shown, a `display: "none"` box) is not
  laid out at all. The Insert menu keeps its tabs so, and makes those not yet visited ready one at a time.
- **A page's place** (engine): a `Scroll` (or a `Box` in one) with `page` is a page by that name: where it was scrolled
  and the control focused last in it (by its `focusKey`) are kept while the game runs, and are there again when the page
  is, each page its own, two pages in one `Scroll` too. A page never shown starts at its top. Give every page's `PageBody`
  its `page`.
- **Scrolling** (engine): a `Scroll` (`PageBody`'s) scrolls the focus into view with a row to spare, eased by a
  critically damped spring that keeps its speed when the focus moves on (a held D-pad scrolls steadily); a wheel notch
  glides about 100 px and stops within 0.3 s; a touchpad moves the content 1:1 and glides gently after; an end is a
  hard stop (no overscroll). All of it runs in the engine at paint time: no script runs a frame for it, and the mod's tree is not
  rendered again.
- **Choice** (engine): with the pointer, a click opens it as a dropdown under it (Up, Down and Confirm move and choose
  in it, Back closes it); with the keys and the pad, Left and Right step it, as the arrows drawn beside its value say.
- **Tabs** (engine): each title as wide as its label, the bar scrolling when they do not fit; Left and Right on the bar
  change the tab and keep the focus there; a click changes it and leaves the focus on the bar (with no ring, as a
  browser's); Down, or the tab keys and shoulder buttons, go to the tab's first control.
- **The highlight** (engine): one look for every control, a 2 px edge in `$focus`. With the keys and the pad the
  focus lights its whole row (a Box with `focusRow`, as every labelled `Field` is: label and control together), or
  the control when it has no row; with the pointer only the control under it shows a faint edge (and its own `hover`
  style), never the row (a `Section`'s title, and a control that is its own row (`focusRow` on a `Pressable`, as a labelled
  `Checkbox` is), show the pointer by their fill alone). Hover never moves the focus, and the focus's `focus` style is the keys' and the pad's too. The focus shows as `:focus-visible` does on the web: in the keys' and the
  pad's mode, never after a click (a TextInput's always, while it is typed into). The last input decides the mode: a
  key or the pad, the keys' mode; the pointer moved, a click or the wheel, the pointer's.
- **A banner menu** (engine): a `Choice` with `banner` and an icon (`name`) is drawn in the host's banner, at its
  right end (the Insert menu's power menu: `<Choice banner name="power" options={["Restart", "Quit"]} value={-1}
  onChange={...} />`). It is the tab bar's last stop: E past the last tab or Right on it reaches it, Q or Left goes
  back; Confirm or a click opens its options as a dropdown under it, right-aligned; value -1 chooses none.
- **Page Up and Page Down** (engine): the previous and the next `Section`: its title comes to the top of the view (as far
  as the page scrolls) and has the focus, so the arrows go on from it. A shut section counts, and stays shut; the rows
  before the first title are one too. A page with no sections scrolls by a view. **Home and End** are the previous and
  the next tab, as Q and E. Not while a text field is typed into, a `Keybind` listens or a dropdown is open.
- **Keys on a hosted page** (engine): W, A, S and D are the arrows, Q and E the tab keys, Space is Enter, by the
  keys' places (AZERTY's Z, Q, S, D and A, E), except while a text field is typed into or a Keybind listens.
- **The frame** (host): a page hosted in the Insert menu (`surface: "settings"`; a mod's page in the Mods tab is a
  `ModPage` of it) sits in the menu's card (`$card` over the live game, two fifths of the screen wide), with a help card
  beside it showing the focused control's `label` and `help` (while the pointer is the last input, those of the row under it, a disabled one's too; hovering moves no focus), and a controller bar of hints in the keys'
  and the pad's mode. The page's room starts at the header's bottom edge (its rows scroll up under it) and ends at
  the bar's top while the bar shows, growing back as it slides out, the focus kept in view all the while (`PageBody`'s
  scroll takes that room). These are the host's, drawn by the engine around whatever page it hosts: a mod gets them by
  giving its controls a `label` and a `help`, and by being hosted. A page adds its own hints to the bar with
  `hints` on any node (`Page` takes it too): `[{ action: "confirm", label: "Change" }, { action: "key", keyName: "R",
  label: "Reset all" }]`, the focused control's nearest `hints` winning. They show first, with the right glyphs or
  key caps for the input's mode; the bar's own hints of other actions follow. `game.ui.hints()` reads them in a test. A floating `Window` has no card, help card or bar.
  The player's Compact menu key (Right Shift unless they bind another) or a pad's Y makes the menu **compact** (a setting, the Gameplay tab's Compact menu; it stays so the next time): the page in a card a
  quarter of the screen wide and half as high at the bottom left, everything in it at a density of 0.625. A page needs nothing for it: on a
  16:9 screen at the Small and Medium Menu sizes its layout is the full size's, scaled (at Large it is narrower) (`game.ui.nav("compact")` toggles it in a test, `game.ui.menu()` says
  where the cards are, and `game.ui.host(mod, "settings", { width, height })` hosts the page in a window of that size).

## Density

A `Window`'s `density` (a HUD root `Box`'s too) is a scale of everything in it, 0.5 to 1: its text, its controls and
their rows, its paddings, gaps, corners and its own width and height, as the compact Insert menu's page is. Nothing in the
tree changes: every length in it is still its own virtual px, the engine lays it out and draws it smaller, and the focus,
the hover and the highlight follow. A text is never drawn under 11 px of the screen for the density's sake (or under what
it is at 1, when that is less): its box wraps it, cuts it or scrolls instead.

```tsx
function Tracker({ small }: { small: boolean }) {
  return (
    <Window title="Tracker" width={600} density={small ? 0.6 : 1}>
      <Card over compact={small}><Text>3 hearts</Text></Card>
    </Window>
  );
}
```

## A big tree over a few frames

The reconciler renders until the mod's script has run 0.5 ms of CPU in the frame (every callback of the frame counted, as
the 2 ms warning counts them). A component still to render past that (one made, or one given new
props) renders at the next frame, what it showed staying till then: a page of a few hundred nodes built whole, or a
big tree drawn again, takes a few frames, and the frame stays under the 2 ms warning (the batch is committed after
the render). Each frame renders at least one component, so it always gets there. Components render in the order they
appear; a page that must appear whole is the kit's `Pages`. Under `mod test`'s fake game a frame renders 24
components at most instead, the same on every PC: a test waits for a page drawn whole until `game.ui.pending` is false
(testing.md), not a count of frames.

A component is drawn again only when its own state or a hook of its changed, or its props did. Props are compared by
their parts: each the same value, two arrays whose items are, or two elements of one type and key whose props are (a
few levels down). So a parent drawn again that gives a child `<Line style={[s.small, s.muted]}>{text}</Line>` with the
same text leaves that child alone, its whole subtree too; a function made in the render (`onPress={() => ...}`) or a new
object is new each time, and draws its component again (make it once, at the module's top or with `useMemo`, where that
matters). A frame where nothing changed renders nothing and sends nothing: an idle UI costs nothing. A value read again
on a timer and kept in state keeps its unchanged parts with `share(before, now)` (useHost does that itself), so the
components given them are not drawn again.

## Lists: only the rows that show

```tsx
<List items={log} itemSize={44} keyOf={(e) => e.id} render={(e) => <Text>{e.text}</Text>} selected={at}
  onChange={(i) => setAt(i)} style={{ size: { height: 600 } }} />
```

Every row is `itemSize` virtual px along the list, so the game knows where each is without making it: it says which
rows show (with some to spare) as the list scrolls, and the `List` renders those alone. Ten thousand rows cost the
twenty that show, in the mod's script and in the game. Each row is a component of its own (it may use hooks). Up and
Down walk the list row by row, past its view too, which scrolls the row reached into it.

## Measuring

`measure(text, style?)` is a text's size as the game lays it out, `{ width, height }` in virtual px: its fonts, its
shaping (a ligature, an Arabic word's joined letters), its line height, one line a line of the text. `onLayout` on any
node gives its laid-out size, from the game's own layout, when it changes. A `Canvas`'s `d.measure` is the same
measure.

## The focus: the controller's navigation

There is one focus model, the Insert menu's: the arrows and the D-pad move the focus to the nearest control that way on
the screen (a `List` row by row), Enter and A press, Left and Right change a `Slider` or a `Choice`, the shoulders and
Home and End switch a window's `Tabs`, Page Up and Page Down go by its page's sections, Back closes what is open inside before the window. A tab the player
switches to gives the focus to its panel's first control (not the `Tabs`) once the mod shows that panel. The mouse
hovers and clicks; typing goes to the text field with the focus. A mod hints with `focusKey` and `autoFocus`; it cannot
break the order, which is the layout's.

- **Hover is not the focus.** The control under the pointer is in its `hover` state while the focus stays where the
  keys or the controller left it. Both are one highlight the game draws on the control's own box: its edge in the
  `$focus` colour, strong with the focus, faint under the pointer (a tab bar's on the selected title); where they meet
  only the focus shows. A `Pressable`'s `hover` and `focus` blocks add to it (a fill, an ink). A click moves the focus. (The game's
  `HOVER_FOCUSES`, in game/crates/ui/src/core.rs, makes hovering move the focus instead; it is off.)
- **The last input decides the look.** Moving or clicking the mouse, or its wheel, puts the UI in the pointer's mode:
  every `Choice` a dropdown (its value at the start and a chevron at the end; a click opens its options under it, or
  over it near the screen's bottom, the one it has filled and checked, the one under the pointer lit, six at most
  shown then scrolled; a click on one chooses it, a click elsewhere, Back or a key closes it). A key or a pad button
  puts it back in the keys' mode: a `Choice`'s `‹ value ›` switcher, Left and Right stepping it, Confirm (Enter, A)
  opening the same dropdown with a cursor on its value: Up and Down move the cursor (held, they repeat; the list
  scrolls to keep it in view), Confirm chooses its option and closes it with the focus on the `Choice`, Back (Esc, B)
  closes it choosing nothing, Left and Right do nothing while it is open, and any other key closes it. The pointer
  over a row moves the same cursor. A host reads the mode from its output (`MKW_UI_OUT_POINTER` for the pointer's,
  `MKW_UI_OUT_PAD` for the controller's; the Insert menu's hint bar shows with the keys and the controller, not the
  pointer; a page the host opens starts in the keys' mode) and an open
  dropdown from `MKW_UI_OUT_DROPDOWN`.
- **Scrolling moves as a platform's does.** The focus moved past a `Scroll`'s or a `List`'s view springs it into view
  (critically damped, about 0.25 s), a row's room past the control too (`REVEAL_MARGIN`: the next row going down, the one
  before going up); a new target while it moves (a held D-pad's repeats) keeps the speed it has, so
  it scrolls steadily. A wheel notch flings it (its speed decaying with friction: a quick flick goes further); a
  touchpad's or a high-resolution wheel's fine deltas move it 1:1, then it glides. It never goes past an end: a
  glide stops there at once. Each step is the motion's exact solution over the present's real time, the same at 30 and 240 fps.
  The tunables are named constants in game/crates/ui/src/scroll.rs; there is no reduced-motion setting yet.

## Testing it: game.ui

`Longshot.exe mod test` runs UI headless with the game's own layout and text, so a test reads real sizes:

| `game.ui.` | Does |
|---|---|
| `tree()` | the mod's mounted roots as the game has them: each `{ mod, root, surface, closed, node }`, a node `{ id, kind, text, value, children }` (`text` a Text's, `value` an input's) |
| `layout(target)` | a node's laid-out box (`{ x, y, width, height }`, virtual px): what its `onLayout` hears |
| `press(target)` | the player presses a `Pressable` (or a kit control) by its text or a query |
| `nav(dir)` | the player's arrow or D-pad (`"up"`, `"down"`, `"left"`, `"right"`): the focus moves as in the game |
| `nodes(surface?)`, `find(query)`, `findAll(query)`, `query(query)`, `text(node?)` | every node shown (each with its `mod`, `root`, `surface` and `parent`), those a query matches (a text, a RegExp, or `{ kind, text, focusKey, label, title, name, of, props }`; `within` a node), and the text under a node or of every root |
| `click(target)`, `change(target, value)`, `activate(target)`, `submit(target, text)`, `reset(target)`, `type(text)`, `key(vk)` | the player clicks a node, gives a control a value at once (a Slider's number, a Tabs' tab, a List's row, a TextInput's text), presses it (wherever it is scrolled), submits a field, asks for its default (Delete), types, presses a key |
| `focused()` | `{ window, control, pointer }`: the window with the input (its root's id, null: the game has it), the focused control, and whether the last input was the pointer's |
| `reachable(options?)` | `{ reached, missed }`: the enabled controls the focus reaches from where it is by Up, Down, Left and Right as the player's keys and pad move it (Left and Right not tried on a Slider, Choice, Compare or Tabs, which they change; nothing pressed, no frame passed); `surface` to keep to one surface, `focusKeyOnly` for the controls with a `focusKey`. A test that `missed` is empty on each page is a test that a pad player can get to every control |
| `hover(target)`, `hovered()` | the pointer moved onto a node (null: off every window), and the control it hovers (its `hover` state), or null |
| `dropdown()`, `pick(index)` | the Choice open as the pointer's dropdown (`{ control, x, y, width, height, row }`, target px) and the player clicking one of its options |
| `scroll(target)` | a Scroll's or List's offset now and where it eases to (`{ offset, target }`, virtual px) |
| `look(target)`, `color(text)` | how a node is drawn now (`{ color, background, fontSize, fontWeight, opacity, translate, scale, rotate, leaving }`, as its animation has it at this frame) and a colour as the theme draws it, to compare with |
| `windows()`, `window(title)` | the windows open, back to front, each `{ mod, root, title, open, focused, x, y, width, height }` (target px), and one by its title (open or closed by the player) |
| `close(window)`, `move(window, dx, dy)`, `resize(window, dx, dy)`, `clickOutside()` | the player presses a window's close box, drags its title bar or its grip, clicks where no window is (the input back to the game) |
| `worlds()` | each World root and where the game placed it this frame (`visible`, `x`, `y`, `depth`, `alpha`, `point`), through the fake camera |
| `canvas(target?)` | a Canvas's draw list as the game keeps it, a command an object (`{ op: "circle", x, y, r, fill, ... }`), its colours as `color()` gives them |
| `image(target?)` | an image as the game has it: `{ src, state, width, height, bytes, why }` (`"ready"`, `"failed"` with the game's reason, `"loading"`) |
| `host(mod, surface?, window?)`, `menu()`, `help()`, `openDebug(mod?)`, `closeDebug()`, `debugPage()`, `setDebugKey(key)`, `pressDebugKey()` | a page hosted as the Insert menu hosts one (a settings page, its top Tabs' titles on the banner; in a window of a size of its own), the Insert menu round it (`{ compact, density, card, help, banner, tabs, hints }`, pixels), the player opening and closing the debug page, and the debug page mounted (`{ root, title, open }`) |
| `commits`, `lastBatch` | the batches the mod's UI sent, and the last one's changes (`["text", id, text]`, `["draw", id]`, ...): an idle frame sends none |
| `snapshot()` | the screen drawn by the reference renderer, as PNG bytes: compare against a file of the mod's |

Actions are events the mod gets at its next frame: step a frame after one. [ui-demo](examples/ui-demo) has a test of each.

## Pictures and icons

`<Image src>` shows a **PNG of the mod's own folder** (`"images/badge.png"`: `/` between folders, letters, digits, `.`,
`_` and `-`, no `..`), decoded by the game on a thread of its own: it shows from a frame or two after the first one that
names it, its place a dark cell until then (and when it cannot be read: the log says why). `fit` says how it fills its
box (`"contain"`, the default, `"cover"`, `"fill"`, `"none"`); `tint` multiplies its pixels. Caps: a side at most 2,048
pixels, 4 MiB decoded, a mod's images 16 MiB together and 64 at once.

`<Icon name>` is a **built-in icon** in the text's colour (or `tint`) and size: `heart`, `heart-empty`, `rupee`, the
arrows, `check`, `cross`, `plus`, `minus`, `gear`, `star`, `map-pin`, `info`, `warning`, `clock`, `eye`, `lock`, `bell`,
`home`, `search`, `person`, `flag`, `sword`, `shield`, `key`, `dot`, `circle`, `square`, and the chevrons
`chevron-left`, `chevron-right`, `chevron-up`, `chevron-down` (a `Choice`'s arrows are these). `<Icon item>` is **the game's
own icon of an item** (`item="Item_Bomb"`, as `items.held()` and `content.read` name it), read from the game's files:
the mod never sees its pixels; tinted only when `tint` is given; it counts among the mod's images.

### A live before and after

`Compare` puts its two children over each other, each shown on its side of a divider the player drags (the mouse, or
Left and Right while it has the focus): `value` 0 (all after) to 1 (all before), `onChange` the player's. For an
output effect of `claysong/gfx`, its value drives the effect's split too (`effect.setSplit`,
[gfx.md](gfx.md#output-effects)).

## Free drawing: Canvas

`<Canvas onDraw>` is a node like any other, its size its style's, and `onDraw(d)` draws in it in its own virtual px
from its top-left (what passes its box is cut): `d.rect`, `d.line`, `d.circle`, `d.path`, `d.text`, `d.image`, `d.clip`
and `d.measure`, colours `"#rrggbb"`, `"#rrggbbaa"` or tokens (`"$accent"`). The game makes its paths triangles
(lyon), anti-aliased; a `d.path`'s `fillTo` fades its fill from `fill` at its top to `fillTo` at its bottom (a graph's
area under its line: the same colour, less opaque; the colours are blended as they are, so a fade to another
colour's transparent passes through a darker one); `d.text`'s `shadow` outlines a text in a colour, for a HUD's text over any ground. `onDraw`
runs when the Canvas renders, and its list is sent only when it changed, so a still canvas costs nothing a frame. An
element kept and given again (`const plot = <Canvas .../>` made once, then `{plot}` in each render) is not looked at
again, nor anything under it: the cheap way to redraw one part of a HUD every frame and leave the rest. Change a kept
element by making a new one, never by changing its props. `onPointer(e)` hears the mouse over it while its window has the input (`e.kind`:
`"move"`, `"down"`, `"up"`, `"leave"`; `e.x`, `e.y` its own virtual px). Caps: 10,000 commands a canvas, 20,000 a mod's
canvases together, 1,024 points a path.

### Typed arrays, whole: polyline, area, rects, bars

For data, four commands take typed arrays (`Float32Array` or `Float64Array`) and hand them to the game whole: the
script never walks the numbers, the game reads and checks them and makes the shapes.

- `d.polyline(xs, ys, { n, x0, dx, color, lineWidth })`: a line through `n` points; `xs` null spaces them evenly, from
  `x0` by `dx`.
- `d.area(xs, ys, { base, fill, fillTo, ... })`: the shape under such a line, down to y `base`.
- `d.rects(r, { color })`: rectangles, `x, y, w, h` each in one array.
- `d.bars(parts, { colors, w, floor, ceil, scale, x0, n })`: stacked bars, a typed array a part (its values from the
  floor up, `scale` px a unit, cut at y `ceil`), a colour each; one shape a part.

The arrays are read when the drawing is sent, after `onDraw` (or `redraw`'s function) returns: give each command its
own array, not one changed between two commands. A canvas drawn with them counts as changed whenever it is drawn. A number that is not finite is drawn as 0, one past the canvas's range at its end.

### Drawing without rendering: useCanvas

`useCanvas()` gives a handle for a Canvas the script draws itself: `<Canvas canvas={c} style={...} />` in the tree,
then `c.redraw(d => ...)` whenever its data changes, from a timer, an event or `useFrame`. A redraw is one call to the
game: nothing renders and no tree is compared, as a browser's canvas drawn from `requestAnimationFrame`. A redraw
made while a render is asked for this frame (a `root.update` just before it, a new `drift` with it) goes in the same
batch, so both show on the same present. The example [sparkline](examples/sparkline) draws its bars and line this way,
two bulk commands a new column, and its test holds a redraw under 0.2 ms of script.

## Surfaces: mount()

```ts
mount(element, options?): Mounted
```

| Surface | Root | Notes |
|---|---|---|
| `"hud"` | any node | over the game, under the Insert menu, in a cell of the screen's 3x3 grid (`region`), `anchor` across it, `margin` from the edges; hidden with the game's HUD unless `hideWithGame: false`; never takes input; 8 a mod |
| `"world"` | a `World` | over a point of the world ([below](#world-labels-over-the-world)); 64 a mod |
| `"window"` | a `Window` | floating (or `fullscreen`), with a title bar the game draws; input only while it has the focus ([below](#windows-and-the-games-input)); 4 a mod |
| `"settings"` | any node | the mod's page, which the host lays into its place: the Insert menu's body is `system/menu`'s, a mod's page in the Mods tab is a `ModPage` of it; one a mod |
| `"debug"` | a `Window` | the mod's debug page ([below](#a-debug-page)); one a mod |
| `"slot"` | any node | into another mod's (or its own) `Slot`: `{ mod, name }` ([below](#slots-mods-ui-together)) |

Each needs its permission in `mod.toml`: `ui.hud` for the HUD, `gfx.world` for a World, `ui.window` for a window,
`ui.settings` for a settings or debug page, and any of the three for a slot; without it `mount()` throws
`PermissionError`. The handle: `update(element)`, `unmount()` (and `[Symbol.dispose]`), and for a window `open()`,
`close()` and `isOpen` (a window starts closed: `mount(el, { open: true })` opens it at once). `{ for: seconds }`
unmounts it after that long, playing its exit ([Animation](#animation)). Mount from the top of
the module, a handler or an effect, not while a component renders.

`<SettingRow id>` of the kit places one of the mod's declared settings on a page as its standard row, bound to it.

### A debug page

A `Window` mounted on `"debug"` is a page of the mod's own for what it shows while you test it. The player opens it:
the Mods tab's **Open debug page** line (the menu closes) or its key (the mod's Open debug page key, once set), in
play. The game lays it in the middle of the picture with the input, and the Window hears `onOpen` and `onClose`; Esc,
its close box or its key again closes it. Render its contents only while it is open (a state set in `onOpen`), so a
closed page costs nothing a frame.

### The HUD with the game's

A HUD root hides while the game hides its own HUD (a cutscene, a movie) and shows with it again, unless it is mounted
with `hideWithGame: false` (a speedrun timer). A mod's own `hideGameHud()` does not hide the mods' HUD. World roots
hide with it too; windows do not.

### The player's HUD layout

The player can move each HUD root to another region, or hide it, on the Mods tab's **HUD layout** page. The place is kept
with the mod by the root's `id` (else its place among the mod's HUD roots, `#1` the first mounted), and applied as the UI
is drawn; the mod's tree is not told. Give each root an `id` and a `title` so the page names it:

```tsx
mount(<Tracker />, { surface: "hud", id: "tracker", title: "Item tracker", region: "top-right" });
```

### Windows and the game's input

A window open on the screen does not take the game's input. It **has the focus** only when the player clicks it, or its
mod mounted it with `focus: true` (keep that for a window the player asked for that moment). While it has the focus the
game gets none of the player's input: the arrows and the D-pad move between its controls, Enter and A press, Home,
End and the shoulders switch its `Tabs`, Esc and B close it (what is open inside first: a field being typed into, a
`Keybind` waiting). `passInput` leaves the game its keys and controller (a strip over the live game). `closeOn` names one of the mod's own [actions](input.md) (a keybind setting's id; the host refuses any other): pressed while the window has the focus, it closes the window and does nothing else, so the key that opens a window closes it too. The player drags a
window by its title bar and, when `resizable`, resizes it; `onMove` and `onResize` tell the mod, and its `x`, `y`,
`width` and `height` props win again when they change. A `fullscreen` window fills the screen and is never dragged.
The player closing a window always closes it: `isOpen` turns false and `onClose` hears it after, as a notice.

## World: labels over the world

```tsx
<World at={actor} offset={{ x: 0, y: 1.6, z: 0 }} maxDistance={20} occlude="fade">
  <Text style={s.name}>{name}</Text>
</World>
```

mounted with `mount(el)` (its surface is the world): its children are drawn centred above where `at` is on the screen
this frame, the same size at any distance (or `metres` high in the world, smaller the farther it is). `at` is a point
(`{ x, y, z }`, metres) or an actor (its handle, a snapshot or event of it, or its key), which the game follows each
frame with no script running (`actors.read`); `offset` is metres from it. It shows within `maxDistance` metres of the
camera (30) and fades over its last `fade` metres (a fifth of it); it hides behind the camera, off the picture, beyond
`maxDistance` or with its actor gone. Display only: it never takes input.

**Behind the scene** (`occlude`): `"hide"` (the default) hides it when the scene's depth at its point is in front of
it, `"fade"` dims it, `"none"` draws it anyway; tested at its point a frame or two late, eased over about 0.1 s.

### In the scene: occlude="depth"

`"depth"` draws it **in the scene** instead: into a cell of the world layer's labels' atlas, then as a quad of the scene
at its point, each pixel tested against the scene's own depth, so a wall in front cuts it edge by edge in the same frame.
When the atlas has no room, it is drawn over the picture as `"hide"` (the log says so, once).

### What a game run must confirm

Game-free tests check the placing, the groups and the caps; only the game shows a label against the real scene: that
it sits above its actor at any distance, fades at `maxDistance`, hides behind a wall (`"hide"`), dims (`"fade"`), and is
cut by a pillar in front (`"depth"`), at 16:9 and on an ultrawide.

## Slots: mods' UI together

A `Slot` is a place other mods (and this one) fill: `<Slot name="sidebar" />` in the owner's tree, and
`mount(el, { surface: "slot", mod: "owner/mod", name: "sidebar" })` in theirs. The slot is as wide as its parent gives
it and as tall as what fills it; each filler is laid out in its width and drawn in its place, its controls in the
owner's window's focus, its events the filler's own. `<ModPage of="some/mod" />` is a slot that mod's settings page fills
(the Mods tab's page of a mod that draws its own).

## Hooks

`useState`, `useReducer`, `useRef`, `memo`, `useMemo` and `useEffect` work as React's. `useGame(selector, isEqual?)`
reads the game once a frame and renders again only when the value changed (shallow by default);
`useSetting(id)` is a declared setting and its setter; `useEvent(event, fn)` subscribes for the component's life;
`useHost(read, events, deps?)` is `read()`'s value, read again at the next frame once one of `events` fired (a
module's `changed`) or `deps` changed, once however many, never polled (until then the value read before, but
`undefined` once `deps` changed: never the old deps' value, and the read kept out of that render): what did not change keeps its objects, so a `memo` line given it is not drawn again, and
a read that changed nothing draws nothing;
`useSyncExternalStore(subscribe, getSnapshot)` reads a store of the mod's own in every render, and draws again when
`subscribe`'s callback fires and `getSnapshot()` is then not `Object.is` the value drawn (subscribed after the commit,
again when `subscribe` is another function, unsubscribed at the unmount; `getSnapshot` gives the same value while the
store is unchanged);
`useFrame(fn)` runs each frame (the one hook that costs every frame). Hooks only while a component renders, in the same
order every time.

## Settings store

`claysong/settings-host/store` (TypeScript Claysong ships, for a mod holding `settings.host`, such as the Insert menu)
keeps what `claysong/settings-host` gives, one store a mod, fed by what the game pushes: each row the mod read is
given again by `rowsChanged` when it changes, and `changed` gives the declarations' generation, whether the menu is
open and the status. A new generation forgets the declarations and rows kept (the game forgets what the mod watched).

- `useRow(key)`: a row, drawn again only when that row changes.
- `useDecls(page, lay?, keysOf?)`: a page's declarations, laid out by `lay` (kept with them), read once a generation a
  page: the declarations in one frame, the page's rows (`keysOf`, by default its rows' keys) in one `rows` call the
  next, then drawn; `undefined` until then. `page` null reads nothing. `first` false: a page made ready while another is shown, read
  after it. A declaration or a row that reads the same as in the generation before keeps its object, so its line is not
  drawn again.
- `useRows(keys, select)`: `select` of those rows as kept, drawn again only when its result changes (shallowly). After
  a new generation it gives the rows kept from before until the page is read again (a row never read is read then).
- `useStatus()`, `useStatusOf(select)`, `useMenu()`: the status, what `select` takes of it (drawn again only when that
  changes), and `{ generation, menuOpen }`.
- `row(key)`, `decls(...)`, `currentStatus()`: the same outside a component; `keptRow(key)` a row as kept, from the
  generation before too (read only when never read); `showing(keys)` tells the game the page shown is the one of those
  rows (a read of its first, unless the last read told it already): the renderer runs page-bound work, such as the
  microphone test on Audio, by it.
- A row's `useRow` reads it by itself when it was not read with its page; while a page's read is
  pending, a line draws the row it had.
