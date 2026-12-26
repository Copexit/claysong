// The types of "claysong/ui", "claysong/ui/jsx-runtime", "claysong/ui/kit" and "claysong/settings-host/store", written by hand (game/DESIGN.md, "The
// mods' UI in Rust"): the first two are modapi/ui/runtime.js, the kit modapi/ui/kit.tsx; schema-gen includes this file
// in the API's declarations. The elements are components (JSX.IntrinsicElements is empty), their props the wire
// format's (game/DESIGN.md), and the guide is docs/modding/ui.md. A tsconfig.json says "jsxImportSource": "claysong/ui".

declare module "claysong/ui" {
  import type { Event, Frame, Handle, SettingId, SettingValue } from "claysong";
  import type { Actor, ActorEvent, ActorInfo } from "claysong";

  // ---- what the Canvas, the icons and the world take ----

  export type TextSize = "small" | "body" | "large" | "title" | number;
  export type Weight = "regular" | "bold";
  export type Fit = "contain" | "cover" | "fill" | "none";
  export type IconName = "heart" | "heart-empty" | "rupee" | "arrow-up" | "arrow-down" | "arrow-left" | "arrow-right" |
    "check" | "cross" | "plus" | "minus" | "gear" | "star" | "map-pin" | "info" | "warning" | "clock" | "eye" | "lock" |
    "bell" | "home" | "search" | "person" | "flag" | "sword" | "shield" | "key" | "dot" | "circle" | "square" |
    "chevron-left" | "chevron-right" | "chevron-up" | "chevron-down" | "power";
  export type DrawColor = Color;
  export interface Paint {
    /** Neither fill nor stroke: filled with the ink. */
    fill?: DrawColor | null;
    stroke?: DrawColor | null;
    /** The stroke's width, 0 to 64 (default 2). */
    lineWidth?: number;
  }
  export interface Draw {
    /** The canvas's width and height props (null when not given). */
    readonly width: number | null;
    readonly height: number | null;
    rect(o: { x: number; y: number; w: number; h: number; radius?: number } & Paint): void;
    line(o: { x1: number; y1: number; x2: number; y2: number; color?: DrawColor; lineWidth?: number }): void;
    circle(o: { x: number; y: number; r: number } & Paint): void;
    /** Points as [x, y] pairs or x0, y0, x1, y1... (2 to 1,024); neither fill nor stroke: stroked with the ink. A
     *  fill with fillTo fades from fill at the top to fillTo at the bottom (a graph's area). */
    path(o: { points: readonly (readonly [number, number])[] | readonly number[]; closed?: boolean;
      /** The fill's colour at the shape's bottom: `fill` (at its top) fades into it down the shape's height. */
      fillTo?: DrawColor } & Paint): void;
    /** A line through `n` points (ys' length by default) from typed arrays, handed over whole: the game reads and
     *  checks them, no number at a time in script. `xs` null: x0 + i * dx. */
    polyline(xs: Float32Array | Float64Array | null, ys: Float32Array | Float64Array,
      o: { n?: number; x0?: number; dx?: number; color?: DrawColor; lineWidth?: number }): void;
    /** The shape under a polyline down to y `base`, filled (fading to `fillTo` at its bottom when given). */
    area(xs: Float32Array | Float64Array | null, ys: Float32Array | Float64Array,
      o: { base: number; n?: number; x0?: number; dx?: number; fill?: DrawColor; fillTo?: DrawColor }): void;
    /** `n` filled rectangles, x, y, w, h each in one typed array. */
    rects(r: Float32Array | Float64Array, o: { n?: number; color?: DrawColor }): void;
    /** Stacked bars: `n` bars of width `w` from x0, each part's values (units, `scale` px a unit) stacked from y
     *  `floor` up in parts' order, cut at y `ceil`; a colour each part. One shape a part, made by the game. */
    bars(parts: readonly (Float32Array | Float64Array)[], o: { colors: readonly DrawColor[]; w: number; floor: number;
      ceil?: number; scale?: number; n?: number; x0?: number }): void;
    /** y is the text's top; x its start, middle or end (align). */
    text(text: string | number, o: { x: number; y: number; color?: DrawColor; size?: TextSize; weight?: Weight;
      align?: "start" | "center" | "end";
      /** An outline in this colour round the text, drawn by the game: legible over any ground. */
      shadow?: DrawColor }): void;
    /** A PNG of the mod's folder: in the box x, y, w, h, or of `size` with (x, y) its middle (a marker's). */
    image(src: string, o: { x: number; y: number; w?: number; h?: number; size?: number; fit?: Fit; tint?: DrawColor }): void;
    /** What fn draws cut to the rectangle (16 deep at most). */
    clip(o: { x: number; y: number; w: number; h: number }, fn: (d: Draw) => void): void;
    /** An estimate of a text's size (the game's font is not the mod's to read): to place things beside a text, or use
     *  text's align to centre it exactly. */
    measure(text: string | number, o?: { size?: TextSize; weight?: Weight }): Size;
  }
  export interface PointerEvent {
    readonly x: number;
    readonly y: number;
    readonly kind: "move" | "down" | "up" | "leave";
  }
  export type WorldPoint = { x: number; y: number; z: number } | readonly [number, number, number];
  export interface Projected {
    /** In the 1920x1080 virtual space of sizes (a picture wider than 16:9 is 1080 high and wider than 1920). */
    readonly x: number;
    readonly y: number;
    /** In front of the camera and within the picture. */
    readonly visible: boolean;
    /** Behind the camera (never visible): x and y are then far off the picture, on the side of the camera the point is on
     *  (left or right, above or below), for an edge marker pointing at it. Off the picture but in front: behind false. */
    readonly behind: boolean;
  }

  /** A key: what tells siblings apart across renders (`key={item.id}`). */
  export type Key = string | number;
  /** What `h()` and JSX make: a component and its props. */
  export interface UiElement<P = any> {
    readonly type: Component<P>;
    readonly props: P;
    readonly key: Key | null;
  }
  /** What a component returns and what children are. */
  export type UiNode = UiElement | string | number | boolean | null | undefined | readonly UiNode[];
  export type Component<P = {}> = (props: P) => UiNode;
  export interface Size {
    readonly width: number;
    readonly height: number;
  }

  // ---- styles: taffy's, parley's and the visual's fields, interned (docs/modding/ui.md, Styles) ----

  /** A theme token: the player's Menu theme decides its value ("$accent", "$space.2", "$text.body"). */
  export type Token = `$${string}`;
  /** "#rrggbb", "#rrggbbaa" or a colour token: $ink, $inkBright, $muted, $accent, $accentInk, $danger, $warn, $good, $surface,
   *  $surfaceRaised, $surfaceSunken, $border, $focus, $shade, $selected, $hover, $backdrop, $backdropGlow,
   *  $wordmark, $card, $cardCompact, $sand, $tab, $tabHover. */
  export type Color = `#${string}` | Token;
  /** Virtual px of the 1920 x 1080 screen, "n%", "auto", or a size token: $text.small ... $text.title, $space.0 ...
   *  $space.8, $radius, $radius.small, $radius.pill, $radius.card, $radius.tab, $row, $tab. */
  export type Length = number | `${number}%` | "auto" | Token;
  export interface Shadow {
    x?: number;
    y?: number;
    blur?: number;
    spread?: number;
    color?: Color;
  }
  /** `color` at (`x`, `y`), fractions of the box (left out: its middle), fading to the box's background `radius`
   *  virtual px away; the game dithers it. */
  export interface RadialGradient {
    x?: number;
    y?: number;
    radius?: number;
    color: Color;
  }
  /** One length for all four sides, or each (taffy's physical sides; a side left out keeps what it had). */
  export type Sides = Length | { left?: Length; right?: Length; top?: Length; bottom?: Length };
  /** One length for both, or each. */
  export type Sizes = Length | { width?: Length; height?: Length };
  export type AlignItems = "start" | "end" | "flexStart" | "flexEnd" | "center" | "baseline" | "stretch";
  export type AlignContent = "start" | "end" | "flexStart" | "flexEnd" | "center" | "stretch" | "spaceBetween"
    | "spaceAround" | "spaceEvenly";
  export type Overflow = "visible" | "clip" | "hidden" | "scroll";
  export type Tracks = number | readonly (number | `${number}fr` | "auto")[];
  export type GridLine = { start?: number; end?: number; span?: number };
  /** The properties: each key is a field of what UI resolves a style into (game/DESIGN.md, "Styles"), by its own name:
   *  taffy's `Style` (the layout), parley's text properties, and UI's visual. Direction is taffy's: "rtl" runs a row
   *  from the right; the sides are physical. Text properties and direction are inherited. */
  export interface StyleProps {
    // (taffy's Style)
    display?: "flex" | "grid" | "block" | "none";
    boxSizing?: "borderBox" | "contentBox";
    position?: "relative" | "absolute";
    direction?: "ltr" | "rtl";
    overflow?: Overflow | { x?: Overflow; y?: Overflow };
    inset?: Sides;
    margin?: Sides;
    padding?: Sides;
    /** The border's widths (its colour is borderColor). */
    border?: Sides;
    size?: Sizes;
    minSize?: Sizes;
    maxSize?: Sizes;
    aspectRatio?: number | null;
    alignItems?: AlignItems;
    alignSelf?: AlignItems | "auto";
    justifyItems?: AlignItems;
    justifySelf?: AlignItems | "auto";
    alignContent?: AlignContent;
    justifyContent?: AlignContent;
    /** { width } between columns, { height } between rows. */
    gap?: Sizes;
    flexDirection?: "row" | "column" | "rowReverse" | "columnReverse";
    flexWrap?: "noWrap" | "wrap" | "wrapReverse";
    flexBasis?: Length;
    flexGrow?: number;
    flexShrink?: number;
    /** A count of equal tracks, or the tracks: n, "nfr", "auto". */
    gridTemplateRows?: Tracks;
    gridTemplateColumns?: Tracks;
    gridAutoFlow?: "row" | "column" | "rowDense" | "columnDense";
    gridRow?: GridLine;
    gridColumn?: GridLine;
    // (parley's text properties)
    color?: Color;
    fontSize?: Length;
    fontWeight?: number | "normal" | "bold";
    fontStyle?: "normal" | "italic";
    /** A multiple of the size, or { px }. */
    lineHeight?: number | { px: number };
    letterSpacing?: number;
    wordSpacing?: number;
    textAlign?: "start" | "end" | "left" | "right" | "center" | "justify";
    textWrapMode?: "wrap" | "noWrap";
    // (UI's visual)
    background?: Color;
    borderColor?: Color;
    borderRadius?: Length | { topLeft?: Length; topRight?: Length; bottomRight?: Length; bottomLeft?: Length };
    boxShadow?: Shadow | null;
    radialGradient?: RadialGradient | null;
    /** 0 to 1: the node and what is under it. */
    opacity?: number;
    /** A widget's fill, thumb, caret and selection. */
    accent?: Color;
    /** Its move as painted, with its children, virtual px: it keeps its place in the layout (CSS's translate). */
    translate?: { x?: number; y?: number };
    /** Its scale as painted, with its children, about its middle (1: none). */
    scale?: number;
    /** A built-in Icon's turn about its middle, degrees clockwise (an item's picture does not turn). */
    rotate?: number;
    // (animation: docs/modding/ui.md, Animation; stepped by UI, no script a frame)
    /** How a change of these properties eases from the value shown to the new one (CSS's transition): seconds for
     *  every one, or each property's (or "all"'s) seconds or timing. size eases between lengths of px. */
    transition?: number | { [P in AnimatedProperty | "all"]?: number | Timing };
    /** Played as the node first shows: each value where it starts (or [from, to]), opacity's and scale's multiples of
     *  the node's own and a move from its place. */
    enter?: Motion;
    /** Played as a HUD root or a window goes (unmount(), close(), a mount's for running out): each value where it
     *  ends (or [from, to]). Its tree is gone at once for the mod; the player sees it leave. */
    exit?: Motion;
    /** A move at a constant speed the game adds to `translate` every present, no script a frame: `x`, `y` virtual px a
     *  second since `since` (ms on the present clock, claysong/time's `now()`), starting again each `repeat.every` ms
     *  if given; with no `since`, from when the node first drifts. A new `since` or speed takes over at once: what a graph that slides by real time needs. */
    drift?: { x?: number; y?: number; since?: number; repeat?: { every: number } };
  }
  /** The properties a transition eases. */
  export type AnimatedProperty = "opacity" | "background" | "color" | "borderColor" | "translate" | "scale" | "size"
    | "rotate";
  /** CSS's easing functions. */
  export type Easing = "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end"
    | `cubic-bezier(${string})` | `steps(${string})`;
  /** How long, seconds (at most 60), after how long, and how it eases ("ease" when not given, as CSS's). */
  export interface Timing {
    duration: number;
    delay?: number;
    easing?: Easing;
  }
  /** An enter or an exit: its values (one, or [from, to]) and its timing. */
  export interface Motion extends Timing {
    opacity?: number | readonly [number, number];
    translate?: { x?: number; y?: number } | readonly [{ x?: number; y?: number }, { x?: number; y?: number }];
    scale?: number | readonly [number, number];
  }
  /** A style's definition: its properties, and those that apply while the node (or its nearest Pressable) is in a state,
   *  in this order over the base: hover, focus, press, selected, disabled. */
  export interface StyleDef extends StyleProps {
    hover?: StyleProps;
    focus?: StyleProps;
    press?: StyleProps;
    selected?: StyleProps;
    disabled?: StyleProps;
  }
  /** An interned style's id (from styles()). */
  export type StyleId = number & { readonly __style: unique symbol };
  /** A node's style: an id, a definition (interned as it is first seen, and let go once no node names it), or a list
   *  of them, later ones winning; null, undefined and false are holes (`[base, on && lit]`). */
  export type StyleRef = StyleId | StyleDef | null | undefined | false | readonly StyleRef[];
  /** Each definition interned once (sent to the game with the first node that names it) and kept for the run: its id
   *  by its name. A mod holds 4,096 styles at a time: make these once, at the top of a module. */
  export function styles<T extends Record<string, StyleDef>>(defs: T): { readonly [K in keyof T]: StyleId };
  /** A text's size as the game lays it out (its fonts, shaping and line height), in a style, one line a line. */
  export function measure(text: string | number, style?: StyleRef): Size;

  // ---- the primitives ----

  /** What every primitive takes. */
  /** A hint for the host's controller bar: what the player presses (its glyph or key cap by the input's mode) and
   *  what it does; "key" names its key (keyName: "F", "Space"). */
  export interface Hint {
    action: "confirm" | "back" | "updown" | "leftright" | "tabs" | "key" | "compact";
    label: string;
    keyName?: string;
  }
  export interface NodeProps {
    style?: StyleRef;
    /** The hints the Insert menu's controller bar shows while the focus is in this node (the focus's nearest
     *  `hints` wins; at most 8), before the bar's own of other actions. */
    hints?: readonly Hint[];
    /** Its laid-out size (virtual px), when it changes: the game's own layout. */
    onLayout?: (size: Size) => void;
  }
  export interface ChildrenProps {
    children?: UiNode;
  }
  /** The mouse cursor's shape over a node (CSS's names): "pointer" a hand, "text" an I-beam, "default" the arrow. */
  export type Cursor = "default" | "pointer" | "text" | "not-allowed" | "ew-resize" | "ns-resize" | "nwse-resize" |
    "move" | "crosshair";
  /** What the pointer finds (the inputs, Tabs, Compare, Canvas, Scroll): cursor, its shape there over its kind's (a hand
   *  over what a click works, an I-beam over a TextInput, the arrow over a disabled one, a Canvas or a Scroll). */
  export interface CursorProps {
    cursor?: Cursor;
  }
  /** What every input takes. */
  export interface InputProps extends NodeProps, CursorProps {
    disabled?: boolean;
    /** Its name (256 bytes): the help box's title while it has the focus (the Insert menu's), and a screen reader's. */
    label?: string;
    /** Shown while it has the focus (the window's help line). */
    help?: string;
    /** Its name for the focus: the same control across renders keeps the focus. */
    focusKey?: string;
    autoFocus?: boolean;
    onFocus?: () => void;
    onBlur?: () => void;
    /** Delete on it: the player asks for its default (the mod sets it). */
    onReset?: () => void;
  }
  /** A box: a flex (or grid) container, its look its style. */
  /** focusRow: it is the row of the control inside it (a settings row): in the keys' and the pad's mode the focus's
   *  highlight is drawn on it whole, label and control; the pointer's hover stays on the control alone. */
  /** onOpen: at a slot filler's root, the slot it fills chosen again by its host (its `epoch` moved on: the Insert
   *  menu's Mods tab chosen again), to go back to its top. */
  /** density: at a HUD root, everything in it at this scale, 0.5 to 1 (as a Window's density). inert: the controls in it
   *  are drawn, and take no focus and no pointer (a Section's shut rows). page: its name (128 bytes) as a page: the Scroll
   *  it is in keeps where it was scrolled on it, and it the control focused last in it (by its focusKey), while the game
   *  runs; another page in the same Scroll starts at its own place. */
  export function Box(props: NodeProps & ChildrenProps & {
    focusRow?: boolean; onOpen?: () => void; density?: number; inert?: boolean; page?: string;
  }): UiNode;
  /** Text: its children, strings and numbers. maxLines cuts it with an ellipsis. */
  export function Text(props: NodeProps & { maxLines?: number; children?: string | number | boolean | null | undefined |
    readonly (string | number | boolean | null | undefined)[] }): UiNode;
  /** A PNG of the mod's folder, its pixels times tint ("#ffffff": as it is). */
  export function Image(props: NodeProps & { src: string; fit?: "contain" | "cover" | "fill" | "none"; tint?: Color }): UiNode;
  /** A built-in icon (name), in the text's colour (or tint) and size; or the game's own picture of an item (item, its name
   *  as items.held() gives it: "Item_Bomb"), in that square, tinted only when tint is given. */
  export function Icon(props: NodeProps & ({ name: IconName; item?: never } | { item: string; name?: never }) &
    { tint?: Color }): UiNode;
  /** What the focus reaches and the player presses: any children. Its states (hover, focus, press, selected, disabled)
   *  are its styles' and its children's. focusRow: it is a row of its own (a labelled Checkbox's): the pointer shows by
   *  its `hover` style alone, with no edge; the edge is the keys' and the pad's. */
  export function Pressable(props: InputProps & ChildrenProps & {
    selected?: boolean; onPress?: () => void; focusRow?: boolean;
  }): UiNode;
  export interface ListProps<T> extends InputProps {
    /** The rows' items, or count alone (render then gets the index as its item). */
    items?: readonly T[];
    count?: number;
    /** Every row's size along the list, virtual px: the game lays row i out at i * itemSize. */
    itemSize: number;
    /** A row: a component of its own (it may use hooks). Only the rows that show are rendered. */
    render: (item: T, index: number) => UiNode;
    keyOf?: (item: T, index: number) => Key;
    selected?: number;
    onPress?: (item: T, index: number) => void;
    onChange?: (index: number, item: T) => void;
    /** The rows that show (with some to spare) changed. */
    onRange?: (range: { first: number; last: number }) => void;
    /** "end": kept at its end while it is there (a log's newest row in view). */
    follow?: "none" | "end";
  }
  /** A virtualised list: thousands of rows cost the rows that show. Up and Down walk it row by row. */
  export function List<T>(props: ListProps<T>): UiNode;
  /** A number along a track; its value shown at its end as its own text of the step (options: "Native", "Auto", one
   *  a step from min) or the number and its unit. displayScale shows the number times it, with as many decimals as it
   *  has (0.1: 40 shows as 4.0); value, min, max, step and onChange stay unscaled. */
  export function Slider(props: InputProps & { value: number; min: number; max: number; step?: number;
    unit?: string; displayScale?: number; options?: readonly string[]; commitOnRelease?: boolean;
    onChange?: (value: number) => void }): UiNode;
  /** banner: a menu in the host's banner (the Insert menu's power menu): drawn as its icon (`name`) at the banner's
   *  action place, reached from the page's top Tabs as their last stop (E past the last tab, Right on the last), its
   *  options a dropdown under it; value -1 chooses none, and onChange(index) is the option picked. */
  export function Choice(props: InputProps & { options: readonly string[]; value: number;
    onChange?: (index: number) => void; banner?: boolean; name?: IconName }): UiNode;
  /** A key (or with pad, a controller's button) the player binds: its name. */
  export function Keybind(props: InputProps & { value: string; pad?: boolean; onChange?: (key: string) => void }): UiNode;
  /** A text field: typed in Rust (IME included); onChange as it is typed, onSubmit on Enter. */
  export function TextInput(props: InputProps & { value: string; placeholder?: string; maxLength?: number;
    multiline?: boolean; onChange?: (text: string) => void; onSubmit?: (text: string) => void }): UiNode;
  /** What scrolls. follow "end": kept at its end while it is there (a log); selected: a child kept in view, by its
   *  index, scrolled to each time it changes. page: as a Box's. */
  export function Scroll(props: NodeProps & ChildrenProps & CursorProps & { axis?: "block" | "inline" | "both";
    follow?: "none" | "end"; selected?: number; page?: string }): UiNode;
  /** A before and after split: its two children over each other, each shown on its side of a divider the player drags
   *  (the mouse, or Left and Right while it has the focus): value 0 (all after) to 1 (all before). */
  export function Compare(props: NodeProps & ChildrenProps & CursorProps & { value: number; onChange?: (value: number) => void;
    disabled?: boolean; help?: string; label?: string; focusKey?: string }): UiNode;
  /** Free drawing: onDraw(d) as claysong/ui's Canvas (colours "#rrggbb", "#rrggbbaa" or tokens), its size its style's. */
  export function Canvas(props: NodeProps & CursorProps & { onDraw?: (d: Draw) => void; onPointer?: (e: PointerEvent) => void;
    /** useCanvas()'s handle: its redraw(fn) draws this Canvas at once, without rendering. */
    canvas?: CanvasHandle }): UiNode;
  /** A Canvas drawn without rendering: `<Canvas canvas={c} />`, then `c.redraw(d => ...)` when its data changes. */
  export interface CanvasHandle {
    /** fn's drawing sent to the Canvas now: one call to the game, no render, no tree compared. False when its Canvas
     *  is not shown yet (it draws this when it is). */
    redraw(fn: (d: Draw) => void): boolean;
  }
  /** A handle for a Canvas the mod draws itself, as often as its data changes (docs/modding/ui.md). */
  export function useCanvas(): CanvasHandle;
  /** The same handle made outside a component (a module's own drawing). */
  export function createCanvas(): CanvasHandle;
  export function ButtonPrompt(props: NodeProps & {
    action: "confirm" | "back" | "updown" | "leftright" | "tabs" | "key" | "compact";
    keyName?: string }): UiNode;
  /** A window: a window's and a debug page's root. The player drags it by its title bar; dock puts it at an edge;
   *  passInput leaves the game its keys and controller while it has the focus. */
  export function Window(props: NodeProps & ChildrenProps & {
    title?: string; x?: number; y?: number; width?: number; height?: number; resizable?: boolean;
    /** The whole screen, between its title bar and the edges: neither dragged nor resized. */
    fullscreen?: boolean;
    dock?: "top" | "bottom" | "start" | "end"; passInput?: boolean;
    /** Everything in it at this scale, 0.5 to 1 (1 left out): its text, controls, paddings and its own width and
     *  height, as the compact Insert menu's page is. No text goes under 11 px of the screen for it: it wraps, is cut or
     *  scrolls instead. */
    density?: number;
    /** One of the mod's own actions (a keybind setting's id): its key or chord, pressed while the window has the
     *  focus, closes it (and does nothing else); Esc, B and the close box close it too. */
    closeOn?: string;
    onClose?: () => void; onMove?: (at: { x: number; y: number }) => void;
    /** A debug page's: the player opened it (the Mods tab's line, its key); onClose hears it closed. */
    onOpen?: () => void;
    onResize?: (size: { width: number; height: number }) => void;
  }): UiNode;
  /** A label over a point of the world (gfx.world): mounted on the "world" surface (at most 64 a mod), centred above
   *  where at is on the screen this frame (a point, or an actor the game follows: actors.read), offset metres from it,
   *  shown within maxDistance metres (30) and faded over the last fade metres (a fifth of it); behind the scene's own
   *  depth, occlude "hide" (the default) hides it, "fade" dims it, "none" draws it, "depth" draws it in the scene, each
   *  pixel tested. With metres, it is that high in the world, smaller the farther it is. Display only. */
  export function World(props: NodeProps & ChildrenProps & {
    at: WorldPoint | Actor | ActorInfo | ActorEvent | string; offset?: WorldPoint; maxDistance?: number; fade?: number;
    occlude?: "hide" | "fade" | "none" | "depth" | boolean; metres?: number;
  }): UiNode;
  /** A place other mods (and this one) fill by its name, with mount(element, { surface: "slot", mod: "<this mod's id>",
   *  name }): as wide as its parent gives it, as tall as what fills it; their controls are in its window's focus. */
  /** epoch: moved on when the host chooses it again (a tab chosen again): the roots filling it hear onOpen. */
  export function Slot(props: NodeProps & { name: string; epoch?: number }): UiNode;
  /** Another mod's settings page (its "settings" root), drawn here with its own events (ui.settings): the Mods tab's. */
  export function ModPage(props: { of: string; style?: StyleRef }): UiNode;
  /** Tabs: their titles, their panels as children (the selected one shown); without selected it keeps its own. */
  export function Tabs(props: NodeProps & ChildrenProps & CursorProps & { titles: readonly string[]; selected?: number;
    onChange?: (index: number) => void }): UiNode;

  // ---- making elements, mounting them ----

  export function h<P extends object>(type: Component<P>, props?: (Omit<P, "children"> & { key?: Key }) | null,
    ...children: UiNode[]): UiElement<P>;
  export function Fragment(props: { children?: UiNode }): UiNode;
  export interface MountOptions {
    /** Where it goes: a HUD root (any element), a window or a debug page (a Window), or the settings page. A Window
     *  root is a window by default; anything else names its surface. */
    surface?: "hud" | "window" | "settings" | "debug" | "world" | "slot";
    /** A HUD root's cell of the screen (the player may move it to another, or hide it: the Mods tab's HUD layout). */
    region?: "top-left" | "top" | "top-right" | "left" | "center" | "right" | "bottom-left" | "bottom" | "bottom-right";
    /** A HUD root's name among the mod's (the player's place for it is kept by it), and what the HUD layout calls it. */
    id?: string;
    title?: string;
    /** A HUD root's place across its cell (default its column's), and its virtual px from the screen's edges (32). */
    anchor?: "start" | "center" | "end";
    margin?: number;
    /** A slot's owner (its mod's id) and name. */
    mod?: string;
    name?: string;
    open?: boolean;
    focus?: boolean;
    hideWithGame?: boolean;
    /** Seconds it shows (the game's UI clock, from when its root is mounted), after which it unmounts itself, playing
     *  its root's exit: the handle's isMounted turns false. */
    for?: number;
  }
  export interface Mounted {
    update(element: UiElement): void;
    open(): void;
    close(): void;
    readonly isOpen: boolean;
    readonly isMounted: boolean;
    unmount(): void;
    [Symbol.dispose](): void;
  }
  export function mount(element: UiElement, options?: MountOptions): Mounted;
  export function hideGameHud(): Handle;
  export function project(position: WorldPoint): Projected | null;
  /** A declared setting as its row takes it (null: its manifest declares none of that id): the kit's SettingRow's. */
  export function settingSpec(id: string): {
    readonly id: string; readonly type: "toggle" | "choice" | "slider" | "number" | "text" | "keybind" | "color";
    readonly label: string; readonly help: string | null; readonly options: readonly string[] | null;
    readonly min: number | null; readonly max: number | null; readonly step: number | null;
    readonly unit: string | null; readonly maxLength: number | null; readonly secret: boolean; readonly restart: boolean;
  } | null;

  // ---- hooks: as claysong/ui's ----

  export function useState<S>(initial: S | (() => S)): [S, (next: S | ((previous: S) => S)) => void];
  export function useReducer<S, A>(reducer: (state: S, action: A) => S, initial: S): [S, (action: A) => void];
  export function useRef<T>(initial: T): { current: T };
  export function memo<P extends object>(component: Component<P>,
    isEqual?: (before: Readonly<P>, now: Readonly<P>) => boolean): Component<P>;
  /** `now` with each part equal by value to `before`'s taken from `before` (`before` itself when nothing changed): a
   *  value read again (a timer's snapshot kept in state) keeps the objects that did not change, so the components
   *  given them are not drawn again. Plain objects and arrays; anything else is `now`'s. useHost does it itself. */
  export function share<T>(before: T, now: T): T;
  export function useMemo<T>(fn: () => T, deps: readonly unknown[]): T;
  export function useEffect(fn: () => void | (() => void), deps?: readonly unknown[]): void;
  export function useGame<T>(selector: () => T, isEqual?: (previous: T, next: T) => boolean): T;
  export function useSetting<K extends SettingId>(id: K): [SettingValue<K>, (value: SettingValue<K> | null) => void];
  export function useEvent<T>(event: Event<T>, fn: (payload: T) => void): void;
  /** read()'s value, read again at the next frame once one of `events` fired or `deps` changed (once a frame, however
   *  many): a game's data that the engine says changed (`changed` of `claysong/settings-host`, `stateChanged` of
   *  `claysong/mods-host`), never polled. Until then the value read before. Shared with
   *  the value before by value: what did not change keeps its objects (a memo'd line given it is not drawn again), and
   *  a read that changed nothing draws nothing. */
  /** read()'s value; `undefined` in a render whose `deps` changed, until the next frame's read (never the old deps' value) */
  export function useHost<T>(read: () => T, events: Event<any> | readonly Event<any>[]): T;
  export function useHost<T>(read: () => T, events: Event<any> | readonly Event<any>[], deps: readonly unknown[]): T | undefined;
  /** getSnapshot()'s value, read in each render; drawn again when the store notifies (subscribe's callback) and
   *  getSnapshot() is then not Object.is the value drawn. Subscribed after the commit (again when `subscribe` is another
   *  function), unsubscribed at the unmount. getSnapshot must give the same value while the store has not changed. */
  export function useSyncExternalStore<T>(subscribe: (notify: () => void) => () => void, getSnapshot: () => T): T;
  export function useFrame(fn: (frame: Frame) => void): void;
}

declare module "claysong/ui/jsx-runtime" {
  import type { Component, Key, UiElement } from "claysong/ui";
  export { Fragment } from "claysong/ui";
  export function jsx(type: Component<any>, props: object, key?: Key): UiElement;
  export function jsxs(type: Component<any>, props: object, key?: Key): UiElement;
  export namespace JSX {
    type Element = UiElement;
    /** Elements are components: there are no tag names. */
    type ElementType = Component<any>;
    interface ElementChildrenAttribute {
      children: {};
    }
    interface IntrinsicAttributes {
      key?: Key;
    }
    interface IntrinsicElements {}
  }
}

declare module "claysong/ui/kit" {
  import type { SettingId } from "claysong";
  import type { Hint, StyleRef, UiNode } from "claysong/ui";

  export interface FlexProps {
    gap?: number | string;
    padding?: number | string;
    align?: "start" | "center" | "end" | "stretch" | "baseline";
    justify?: "start" | "center" | "end" | "between" | "around" | "evenly";
    wrap?: boolean;
    grow?: number;
    /** Given after the kit's own: the mod's wins. */
    style?: StyleRef;
    onLayout?: (size: { width: number; height: number }) => void;
    children?: UiNode;
  }
  export function Row(props: FlexProps): UiNode;
  export function Column(props: FlexProps): UiNode;
  /** The first child in the flow, the others over it. */
  export function Stack(props: FlexProps): UiNode;
  export function Grid(props: FlexProps & { columns?: number | readonly (number | string)[] }): UiNode;
  export function Spacer(props: { size?: number }): UiNode;
  export function Divider(props: { vertical?: boolean; style?: StyleRef }): UiNode;
  /** A heading's rows: its title small in the accent, where the rows' labels start (`rule`: a line under it). */
  /** collapsible (default true): its title a row that shuts and opens it (Enter, A or a click, which leaves the focus
   *  where it was), a chevron at its end; its rows eased shut, and not there while it is (they cost nothing); shut stays
   *  shut for the session, by `id` or title. shut: shut at first, until the player opens it (this session). value: a
   *  muted text on its title row, seen while it is shut (what it holds, what needs the player). */
  export function Section(props: FlexProps & { title: string; rule?: boolean; collapsible?: boolean; id?: string;
    shut?: boolean; value?: string; valueStyle?: StyleRef }): UiNode;
  /** A page: the room its surface gives it, whole, its children down (a Tabs filling it, or a PageBody). */
  export function Page(props: { style?: StyleRef; hints?: readonly Hint[]; children?: UiNode }): UiNode;
  /** A page's rows, down, scrolling in the room left (the focus kept in view with a row to spare, momentum for the
   *  wheel and the touchpad); hosted, its room ends at the controller bar's top while the bar shows. page: its name, by
   *  which its place (its scroll, the control focused last) is kept while the game runs. */
  export function PageBody(props: { page?: string; style?: StyleRef; children?: UiNode }): UiNode;
  /** Pages shown one at a time, each whole from its first frame: `at` the one wanted, each drawn by page(key, shown, end)
   *  (`end` last in it, left out while it has nothing to show yet). One is drawn out of sight until it is whole, the page
   *  before staying; those `keep` names stay drawn once left. onWhole hears each the first time it is whole. */
  export function Pages(props: { at: string; keep?: readonly string[]; style?: StyleRef; onWhole?: (key: string) => void;
    page: (key: string, shown: boolean, end: UiNode) => UiNode }): UiNode;
  /** A page a url opened: its header, a small Back button (`back`, its word in the mod's language; focus key "@back")
   *  before its title, then the children. The focus starts at its first row; Up from it reaches Back. */
  export function SubPage(props: { back: string; title: string; onBack: () => void; children?: UiNode }): UiNode;
  /** A line of plain text among a page's rows, starting where their labels do. */
  export function Note(props: { tone?: "plain" | "muted" | "danger"; small?: boolean; style?: StyleRef;
    children?: UiNode }): UiNode;
  /** A label and its value among a page's rows, read only. */
  export function Fact(props: { label: string; value?: string; style?: StyleRef; children?: UiNode }): UiNode;
  /** A url to a page (or a row's own action): across the row as a well, its label, `value` (muted) and children,
   *  and a chevron at the end; `inline`: the well alone, not in a Field. */
  export function NavRow(props: {
    label: string; onPress?: () => void; inline?: boolean; value?: string; help?: string;
    focusKey?: string; autoFocus?: boolean; disabled?: boolean; style?: StyleRef; children?: UiNode;
  }): UiNode;
  /** A raised panel with a soft shadow; over: the Insert menu's card, over the live game, 90% opaque (compact: 70%). */
  export function Card(props: FlexProps & { over?: boolean; compact?: boolean }): UiNode;
  export function Badge(props: { tone?: "plain" | "accent" | "danger"; style?: StyleRef; children?: UiNode }): UiNode;
  /** A bar filled value / max of the way, in the accent (or tone "danger"). */
  export function Progress(props: { value: number; max?: number; tone?: "accent" | "danger"; style?: StyleRef }): UiNode;
  /** label: its name for the help box (the Insert menu's title over its help). */
  export function Button(props: {
    onPress?: () => void; disabled?: boolean; label?: string; help?: string; focusKey?: string; autoFocus?: boolean;
    onFocus?: () => void; onBlur?: () => void; onReset?: () => void; style?: StyleRef; children?: UiNode;
    /** "secondary": the inputs' well across its room (a settings row's action, as a Choice looks); "primary": an
     *  important action, the accent's fill. */
    variant?: "default" | "secondary" | "primary";
  }): UiNode;
  /** On or off as a checkbox; with a label, a settings row that is the control whole: a click anywhere on it (its
   *  label, the room between, the box) checks it once, and the pointer lights the row. labelled false: the box alone,
   *  `label` only its name for the help card (in a row the mod lays out, such as a Field's). */
  export function Checkbox(props: {
    label?: string; value: boolean; onChange?: (value: boolean) => void; disabled?: boolean; help?: string;
    focusKey?: string; autoFocus?: boolean; onReset?: () => void; style?: StyleRef; labelled?: boolean;
  }): UiNode;
  /** The same as Checkbox (its old name). */
  export function Toggle(props: {
    label?: string; value: boolean; onChange?: (value: boolean) => void; disabled?: boolean; help?: string;
    focusKey?: string; autoFocus?: boolean; onReset?: () => void; style?: StyleRef;
  }): UiNode;
  /** A label and a control in the menu's row; with no label, the control spans the row (labels' start to controls' end). */
  /** compact: the control as wide as it is (a checkbox, a small button), the label taking all the rest of the row. */
  export function Field(props: { label?: string; style?: StyleRef; compact?: boolean; children?: UiNode }): UiNode;
  /** A declared setting as its standard row, bound to its value. */
  export function SettingRow(props: { id: SettingId; style?: StyleRef }): UiNode;
}

declare module "claysong/settings-host/store" {
  import type { SettingsHostDecl, SettingsHostRow, SettingsHostStatus } from "claysong/settings-host";

  /** A page's declarations as the mod lays them out, from the game's for that page. */
  export type Lay = (decls: SettingsHostDecl[], page: string) => SettingsHostDecl[];
  /** The keys of a laid-out page whose rows the game answers. */
  export type KeysOf = (laid: readonly SettingsHostDecl[], page: string) => string[];
  export interface MenuState {
    readonly generation: number;
    readonly menuOpen: boolean;
  }
  /** A row as kept (pushed by rowsChanged), read now when it is not. */
  export function row(key: string): SettingsHostRow | null;
  /** A row as kept, even from a generation before: read now only when never read. */
  export function keptRow(key: string): SettingsHostRow | null;
  /** A page's declarations laid out, once read for this generation; undefined until then (read over the next frames). */
  export function decls(page: string, lay?: Lay, keysOf?: KeysOf, first?: boolean): SettingsHostDecl[] | undefined;
  /** The page shown is the one whose rows are `keys`: the renderer told by a read of its first row, unless told already. */
  export function showing(keys: readonly string[]): void;
  /** The status the game last gave. */
  export function currentStatus(): SettingsHostStatus;
  /** A row, drawn again only when that row changes. */
  export function useRow(key: string): SettingsHostRow | null;
  /** A page's declarations laid out by `lay`, read once a generation a page (its rows read with it, one `rows` call):
   *  undefined until read; `page` null reads nothing. first (default true) false: a page made ready while another is
   *  shown, read after it. */
  export function useDecls(page: string | null, lay?: Lay, keysOf?: KeysOf, first?: boolean):
    SettingsHostDecl[] | undefined;
  /** The menu's generation and whether it is open. */
  export function useMenu(): MenuState;
  /** The game's status, pushed with `changed`. */
  export function useStatus(): SettingsHostStatus;
  /** What select takes of the status (a number, a text, true or false), drawn again only when that changes. */
  export function useStatusOf<T>(select: (status: SettingsHostStatus) => T): T;
  /** select(the rows of `keys`), drawn again only when its result changes (shallowly). */
  export function useRows<T>(keys: readonly string[], select: (rows: readonly (SettingsHostRow | null)[]) => T): T;
}
