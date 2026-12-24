// The types of "longshot/ui", "longshot/ui/jsx-runtime", "longshot/ui/kit" and "longshot/settings-host/store", written by hand (game/DESIGN.md, "The
// mods' UI in Rust"): the first two are modapi/ui/runtime.js, the kit modapi/ui/kit.tsx; schema-gen includes this file
// in the API's declarations. The elements are components (JSX.IntrinsicElements is empty), their props the wire
// format's (game/DESIGN.md), and the guide is docs/modding/ui.md. A tsconfig.json says "jsxImportSource": "longshot/ui".

declare module "longshot/ui" {
  import type { Event, Frame, Handle, SettingId, SettingValue } from "longshot";
  import type { Actor, ActorEvent, ActorInfo } from "longshot";
  import type { PauseMenuFooterButton, PauseMenuFooterOptions, PauseMenuPage, PauseMenuPageOptions,
    PauseMenuPagePlacement, PauseMenuPress } from "longshot";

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
      shadow?: DrawColor;
      /** The fonts tried first, as a style's `font`: "ui" (the default) or "game", the game's menu fonts. */
      font?: "ui" | "game";
      /** The outline's step, virtual px from the text to each copy of it in `shadow`'s colour (0 to 16; left out: a
       *  28th of the size, a pixel at least). */
      shadowWidth?: number;
      /** The outline all round the text, eight copies (the sides too), not the four diagonal ones. */
      shadowRing?: boolean;
      /** A copy `y` virtual px straight down in this colour, over the outline and under the text: a drop shadow. */
      dropShadow?: { color: DrawColor; y: number };
      /** Its digits all one width, as a style's `fontVariantNumeric: "tabular"`. */
      tabular?: boolean }): void;
    /** A PNG of the mod's folder, or the game's own map picture (`"map:" + name`) or map icon (`"mapIcon:" + name`, then
     *  `"/" + frame` for a mapIconFrame, then `"?grey"` for a grey one), as `<Image map>` and `<Icon mapIcon>` show them, or one of
     *  the game's UI textures (`"uiTexture:" + name`: its menus' frames, rules and cursors, whole; a one-channel mask
     *  comes white, for `tint` to colour; the names are listed in docs/modding/ui.md): in the box x, y, w, h, or of
     *  `size` with (x, y) its middle (a marker's). */
    image(src: string, o: { x: number; y: number; w?: number; h?: number; size?: number; fit?: Fit; tint?: DrawColor }): void;
    /** What fn draws cut to the rectangle (16 deep at most). */
    clip(o: { x: number; y: number; w: number; h: number }, fn: (d: Draw) => void): void;
    /** An estimate of a text's size (the game's font is not the mod's to read): to place things beside a text, or use
     *  text's align to centre it exactly. */
    measure(text: string | number, o?: { size?: TextSize; weight?: Weight; font?: "ui" | "game"; tabular?: boolean }): Size;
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
  /** "#rrggbb", "#rrggbbaa", "transparent" or a colour token: $ink, $inkBright, $muted, $accent, $accentInk, $danger, $warn, $good, $surface,
   *  $surfaceRaised, $surfaceSunken, $border, $focus, $shade, $selected, $hover, $backdrop, $backdropGlow,
   *  $wordmark, $card, $cardCompact, $sand, $sandInk, $tab, $tabHover, $active, $rowAlt, $shadow. */
  export type Color = `#${string}` | "transparent" | Token;
  /** Virtual px of the 1920 x 1080 screen, "n%", "auto", or a size token: $text.small ... $text.title, $space.0 ...
   *  $space.8, $radius, $radius.small, $radius.pill, $radius.card, $radius.tab, $row, $tab, $icon (a control's icon). */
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
    /** The fonts tried first: "ui", the UI's own (Atkinson Hyperlegible Next, the default), or "game", the game's
     *  menu fonts from the player's own files (the one nearest the text's weight first; the UI's where the files have
     *  none). A letter the first lacks comes from the rest, as any text's. Inherited, as the other text properties. */
    font?: "ui" | "game";
    /** "tabular": every digit as wide as the others, the font's tabular figures (where it has them): a number that
     *  changes does not shift. Inherited. */
    fontVariantNumeric?: "normal" | "tabular";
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
     *  second since `since` (ms on the present clock, longshot/time's `now()`), starting again each `repeat.every` ms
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
  /** A style's definition: its properties, and those that apply while the node (or its nearest Pressable or Choice) is in
   *  a state, in this order over the base: hover, focus, press, selected, disabled; then keys, while the player uses the
   *  keys or the controller rather than the pointer. */
  export interface StyleDef extends StyleProps {
    hover?: StyleProps;
    focus?: StyleProps;
    press?: StyleProps;
    selected?: StyleProps;
    disabled?: StyleProps;
    keys?: StyleProps;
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
   *  what it does; "key" names its key (keyName: "F", "Space"), and keyName the key "confirm", "back" and "compact"
   *  show with the keys (else Enter, Esc, Right Shift); "grab" is a reorderable list's, shown as Ctrl+Space, or with
   *  the controller as its Y. */
  export interface Hint {
    action: "confirm" | "back" | "updown" | "leftright" | "tabs" | "key" | "compact" | "grab";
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
    /** Its help: shown under its label on the Insert menu's help card while it has the focus, or is under the pointer,
     *  in a hosted page (a floating Window shows none). */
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
   *  highlight is drawn on it whole, label and control; pointer feedback stays on the clickable part. focusEnter (with
   *  focusRow): its controls are one stop of Up and Down. Confirm enters it: the directions then go between them and not
   *  out of the row, Confirm is the control's, and Back leaves it. Left and Right step no Choice there; a Slider, a
   *  Compare and a Tabs keep them, and a List keeps Up and Down until its ends. */
  /** onOpen: at a slot filler's root, the slot it fills chosen again by its host (its `epoch` moved on: the Insert
   *  menu's Mods tab chosen again), to go back to its top. */
  /** density: at a HUD root, everything in it at this scale, 0.5 to 1.5 (as a Window's density). inert: the controls in it
   *  are drawn, and take no focus and no pointer (a Section's shut rows). page: its name (128 bytes) as a page: the Scroll
   *  it is in keeps where it was scrolled on it, and it the control focused last in it (by its focusKey), while the game
   *  runs; another page in the same Scroll starts at its own place. */
  /** part: what it is of the SliderBase it is in, "track", "thumb" or "fill"; "step" for a Choice arrow cell
   *  whose chevron mirrors in RTL, or "handle" for the drag handle of an item in a list with onReorder. */
  /** onReorder: the box is a list the player puts in order, its children the items. The pointer drags an item by its
   *  handle (part "handle"); with the focus in an item, Ctrl+Space or the controller's Y grabs it, Up and Down move it,
   *  Enter, Space or Y drop it, Esc or B put it back. Told once an item is dropped at another place; give the children
   *  in the new order then (they are shown there meanwhile, for 1.5 s at most). onGrab: the index of the item held, -1
   *  when none: for its look. reorderSplit: the children before this index and those from it on are ordered apart, no
   *  item moved across. The kit's ReorderList does all of it. */
  /** builtinTheme: it and everything in it is drawn in the built-in theme (Modern dark as Longshot ships it), whatever
   *  Menu theme the player chose: for a warning or a question no mod's theme may hide. Give it a background of its own
   *  (the kit's BuiltinTheme does). */
  export function Box(props: NodeProps & ChildrenProps & {
    /** At the menu's settings root, use the room under the banner action and draw your own card. */
    banner?: boolean;
    focusRow?: boolean; focusEnter?: boolean; onOpen?: () => void; density?: number; inert?: boolean; page?: string;
    part?: "track" | "thumb" | "fill" | "step" | "handle"; builtinTheme?: boolean;
    onReorder?: (move: { from: number; to: number }) => void; onGrab?: (item: number) => void; reorderSplit?: number;
    /** The label and help of the control the player is at in this root (the focused one, or with the pointer the one
     *  under it), as they change; both "" for none. The kit's HelpLine shows them. */
    onHelp?: (help: { label: string; help: string }) => void;
  }): UiNode;
  /** Text: its children, strings and numbers. maxLines cuts it with an ellipsis. */
  export function Text(props: NodeProps & { maxLines?: number; part?: "value"; children?: string | number | boolean | null | undefined |
    readonly (string | number | boolean | null | undefined)[] }): UiNode;
  /** A PNG of the mod's folder (src), or the game's own map picture of an area (map, the picture read.mapFrame() of
   *  longshot/content gives), its pixels times tint ("#ffffff": as it is). */
  export function Image(props: NodeProps & ({ src: string; map?: never } | { map: string; src?: never }) &
    { fit?: "contain" | "cover" | "fill" | "none"; tint?: Color }): UiNode;
  /** A built-in icon (name), in the text's colour (or tint) and size; or the game's own picture of an item (item, its name
   *  as items.held() gives it: "Item_Bomb") or one of its map screen's icons (mapIcon: "MapIconTreasure_00", or another
   *  common UI texture of 256 px a side or less, "OcarinaMelodyIcon_00": feature `ui.icon.commonTexture`; cut to its
   *  drawn part, and to mapIconFrame's too when given: "MapIconTreasure_01" framed by "MapIconTreasure_00" lies as it),
   *  in that square, tinted only when tint is given. A map icon is grey with grey (its luma: a thing not yet in reach);
   *  a one-channel texture, a mask, comes white, its grey the alpha, for tint to colour. */
  export function Icon(props: NodeProps & ({ name: IconName; item?: never; mapIcon?: never } |
    { item: string; name?: never; mapIcon?: never } |
    { mapIcon: string; mapIconFrame?: string; grey?: boolean; name?: never; item?: never }) & { tint?: Color }): UiNode;
  /** What the focus reaches and the player presses: any children. Its states (hover, focus, press, selected, disabled)
   *  are its styles' and its children's. focusRow: it is a row of its own (a labelled Checkbox's): hover fills the row. Keys and the pad outline it. */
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
    /** A click presses only when its button went down on the selected row: one that went down on another row only
     *  selects it (onChange, no onPress), one on the list's blank does nothing, and the selection moved while the
     *  button is held presses nothing; confirm (Enter, A) presses the selected
     *  row. Without it a click selects its row and, let go over the list, presses the selected row, a click on the
     *  blank too. */
    clickSelectsFirst?: boolean;
    /** The rows that are titles of the others (256 at most): Up and Down pass them over, and a click does nothing on one. */
    headings?: readonly number[];
    /** The rows that show (with some to spare) changed. */
    onRange?: (range: { first: number; last: number }) => void;
    /** "end": kept at its end while it is there (a log's newest row in view). */
    follow?: "none" | "end";
  }
  /** A virtualised list: thousands of rows cost the rows that show. Up and Down walk it row by row. */
  export function List<T>(props: ListProps<T>): UiNode;
  /** The behaviour of the kit's Slider, with no look of its own: Left and Right step it, the pointer drags along its
   *  track. Its children are its look: a Box with part "track" is what a drag maps onto the range, one with part
   *  "fill" inside it is made the value's share of it wide (as dragged), a Text with part "value" shows the value as
   *  the Slider words it (its options' text of the step, or the number times displayScale and its unit). */
  export function SliderBase(props: InputProps & ChildrenProps & { value: number; min: number; max: number;
    step?: number; unit?: string; displayScale?: number; options?: readonly string[]; commitOnRelease?: boolean;
    onChange?: (value: number) => void }): UiNode;
  /** The behaviour of the kit's Choice, with no look of its own: its children are its look (they take its states, as a
   *  Pressable's do). Left and Right step through the options (round at the ends), A opens them as a list over
   *  everything, a click opens that list. With a direct Text child marked part="value", clicks to its left and right step it.
   *  banner: a menu in the host's banner (the Insert menu's power menu): drawn as its icon (`name`) at the banner's
   *  action place, reached from the page's top Tabs as their last stop (E past the last tab, Right on the last), its
   *  options a dropdown under it; value -1 chooses none, and onChange(index) is the option picked. */
  export function ChoiceBase(props: InputProps & { options: readonly string[]; value: number;
    onChange?: (index: number) => void; banner?: boolean; name?: IconName }): UiNode;
  /** The behaviour of the kit's Keybind, with no look of its own: A or a click waits for the next key (or with pad, a
   *  controller's button or chord: the controller's own buttons held, named once all are let go, `"l+r"`; with
   *  `pad: "one"`, one input, named by its place, `"south"`, `"l"`; with ways too a way of the right stick, `"rsUp"`,
   *  `"rsDown"`, `"rsLeft"`, `"rsRight"`, which only an ocarina note takes), Delete clears it (""). Five seconds with
   *  no button pressed stops a pad one; with wheel, a notch of the wheel is a key too ("WheelUp", "WheelDown": for an
   *  action, which reads presses; a key read held never sees one). Its children are its look; they are `selected` while it waits. */
  export function KeybindBase(props: InputProps & ChildrenProps & { value: string; pad?: boolean | "one"; wheel?: boolean;
    ways?: boolean; onChange?: (key: string) => void }): UiNode;
  /** The behaviour of the kit's TextInput: its text, caret and selection drawn by the engine, its box its style's. A text field: typed in Rust (IME included); onChange as it is typed, onSubmit on Enter. */
  export function TextInputBase(props: InputProps & { value: string; placeholder?: string; maxLength?: number;
    multiline?: boolean; onChange?: (text: string) => void; onSubmit?: (text: string) => void }): UiNode;
  /** What scrolls. follow "end": kept at its end while it is there (a log); selected: a child kept in view, by its
   *  index, scrolled to each time it changes. page: as a Box's. */
  export function Scroll(props: NodeProps & ChildrenProps & CursorProps & { axis?: "block" | "inline" | "both";
    follow?: "none" | "end"; selected?: number; page?: string }): UiNode;
  /** A before and after split: its two children over each other, each shown on its side of a divider the player drags
   *  (the mouse, or Left and Right while it has the focus): value 0 (all after) to 1 (all before). */
  export function Compare(props: NodeProps & ChildrenProps & CursorProps & { value: number; onChange?: (value: number) => void;
    disabled?: boolean; help?: string; label?: string; focusKey?: string }): UiNode;
  /** Free drawing: onDraw(d) as longshot/ui's Canvas (colours "#rrggbb", "#rrggbbaa" or tokens), its size its style's. */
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
  /** The control for an action as the player uses it now: the controller's button, or with the keys a key's cap.
   *  keyName: the key of "key", and the key "confirm", "back" and "compact" show with the keys (else Enter, Esc, Right
   *  Shift), by a Keybind's name ("MouseLeft"). gameIcon: the game's own icon of the button or key its cap names, no
   *  cap; its cap where the game has none (feature `ui.buttonPrompt.gameIcon`). */
  export function ButtonPrompt(props: NodeProps & {
    action: "confirm" | "back" | "updown" | "leftright" | "tabs" | "key" | "compact";
    keyName?: string; gameIcon?: boolean }): UiNode;
  /** A window: a window's and a debug page's root. The player drags it by its title bar; dock puts it at an edge;
   *  W, A, S and D are the arrows there and Space is Enter, as in the Insert menu; passInput leaves the game its keys and
   *  controller while it has the focus. */
  export function Window(props: NodeProps & ChildrenProps & {
    title?: string; x?: number; y?: number; width?: number; height?: number; resizable?: boolean;
    /** The whole screen, between its title bar and the edges: neither dragged nor resized. */
    fullscreen?: boolean;
    dock?: "top" | "bottom" | "start" | "end"; passInput?: boolean;
    /** false: no title bar (no title, close box or pop-out box), its contents from its top: the player cannot drag it,
     *  and closes it with Back (Esc, B) or its closeOn key while it has the focus (with passInput neither reaches it:
     *  give it a Close control of its own). Place it with x, y or dock. */
    titleBar?: boolean;
    /** true: a pop-out box in its title bar, where the host can show it in a system window of its own. Left out or
     *  false: it stays in the game's picture (one popped out comes back). */
    popOut?: boolean;
    /** true: popped out, its window asks to stay above ordinary windows, other programs' too (Windows: topmost;
     *  Linux on X11: always on top; native Wayland has no such request). Over the game in full screen the system
     *  decides: Windows keeps it above borderless full screen, the driver may give up exclusive full screen while it
     *  shows, and an X11 window manager may put the focused full-screen game above it. Left out: a window like any,
     *  which the game's covers when the player clicks the game (in full screen on one monitor it is gone from view
     *  until Alt+Tab). A change applies to the window out. */
    popOutOnTop?: boolean;
    /** Everything in it at this scale, 0.5 to 1.5 (1 left out): its text, controls, paddings and its own width and
     *  height, as the compact Insert menu's page is (smaller) or a window for a TV across the room (larger). No text
     *  goes under 11 px of the screen for it: it wraps, is cut or scrolls instead. */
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
  /** Where a MapAnchor sits: a place on a map page (`xz`, metres in the page's own map space, as
   *  `content.read.mapFrame` places a page over the world), or a point of the world (`pos`) on the page it is on (or
   *  on `page` when given). */
  export type MapAt =
    | { page: string; xz: readonly [number, number] | { x: number; z: number } }
    | { page?: string; pos: WorldPoint };
  /** On a map root (`mount(el, { surface: "map" })`): its children centred over a spot of the map, moved there by the
   *  game each frame as the map scrolls, zooms, slides its pages and changes floors, with no script running. `at` a
   *  place or a point, or `marker` a marker of one of the mod's own map layers (`map.layer`), followed as the layer
   *  changes. `floor`: the floor it is on (left out: every floor). `offset`: virtual px from the spot (`[0, -24]`
   *  above it). Hidden while its spot is off the map's visible area, on a page not loaded, or on a floor not shown;
   *  cut to the map's visible area. A Pressable in it takes clicks; nothing in it takes the focus. */
  export function MapAnchor(props: NodeProps & ChildrenProps & (
    | { at: MapAt; marker?: undefined }
    | { marker: { layer: string; id: string | number }; at?: undefined }
  ) & { floor?: number; offset?: readonly [number, number] | { x: number; y: number } }): UiNode;
  /** On a map root: its children as a panel over the pause map, docked inside its visible area against its right edge
   *  (`side` "right", the default) or its left ("left"), `gap` virtual px in from the area's edges (24), at its top; cut
   *  to the area less that gap, so never over the game's own controls round the map (the floor list, the title, the item
   *  column, the tab bar, the button hints). Not shown on the minimap. The place for what the player's focused icon is. */
  export function MapSide(props: NodeProps & ChildrenProps & { side?: "right" | "left"; gap?: number }): UiNode;
  /** A place other mods (and this one) fill by its name, with mount(element, { surface: "slot", mod: "<this mod's id>",
   *  name }): as wide as its parent gives it, as tall as what fills it; their controls are in its window's focus. */
  /** epoch: moved on when the host chooses it again (a tab chosen again): the roots filling it hear onOpen. */
  export function Slot(props: NodeProps & { name: string; epoch?: number }): UiNode;
  /** Another mod's settings page (its "settings" root), drawn here with its own events (ui.settings): the Mods tab's. */
  export function ModPage(props: { of: string; style?: StyleRef }): UiNode;
  /** The kit's Tabs (import it from longshot/ui/kit); its look is still the engine's. Their titles, their panels as
   *  children (the selected one shown); without selected it keeps its own.
   *  titlesAt "end": the titles at the end of their strip, not its start (a title of the mod's beside them). prompts: the
   *  tab keys' caps either side of the titles, the player's controller's or Q and R, as the Insert menu's header has them;
   *  Q and R then turn the tabs while the window has the focus (Home and End always do). For a window of the mod's own,
   *  one Tabs in it: on a page in the Insert or the pause menu, and in a window with passInput, those keys are not its. */
  export function TabsBase(props: NodeProps & ChildrenProps & CursorProps & { titles: readonly string[]; selected?: number;
    titlesAt?: "start" | "end"; prompts?: boolean; onChange?: (index: number) => void }): UiNode;

  // ---- making elements, mounting them ----

  export function h<P extends object>(type: Component<P>, props?: (Omit<P, "children"> & { key?: Key }) | null,
    ...children: UiNode[]): UiElement<P>;
  export function Fragment(props: { children?: UiNode }): UiNode;
  export interface MountOptions {
    /** Where it goes: a HUD root (any element), a window or a debug page (a Window), the settings page, or over the
     *  game's map screens (`"map"`, any element: `ui.hud`). A Window root is a window by default; anything else names
     *  its surface. */
    surface?: "hud" | "window" | "settings" | "debug" | "world" | "slot" | "map";
    /** A map root's map screen: the pause menu's map (the default), the HUD's minimap, or both (the pause map while it
     *  is up, else the minimap). It shows only while that map is up, faded with it. */
    map?: "pause" | "minimap" | "both";
    /** A stacked HUD root's cell. Players can move or hide it in the Mods tab's HUD layout. */
    region?: "top-left" | "top" | "top-right" | "left" | "center" | "right" | "bottom-left" | "bottom" | "bottom-right";
    /** HUD layout saves the player's choice by id. Fallback numbers (#1, #2, ...) count only stacked roots. */
    id?: string;
    /** The label for this stacked root in HUD layout. A settings page's: `""` leaves out the Mods tab's "Its page" heading
     *  over it, so its own Sections are the headings; any other text is not used there. */
    title?: string;
    /** A stacked HUD root's place across its cell (default its column's) and distance from the screen edges (32 virtual px). */
    anchor?: "start" | "center" | "end";
    margin?: number;
    /** Pass false for a fixed screen origin (0, 0). Ignores region, anchor and margin and skips HUD Layout. */
    stack?: boolean;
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
  /** Mount one optional body inside a page registered by this mod (ui.pausemenu). Only surface and id are
   *  accepted. The game supplies the frame, font, scaling and transitions. Keep Window, World and Slot outside
   *  the body. See docs/modding/pause-menu.md#adding-a-page. */
  export interface PauseMountOptions {
    surface: "pause";
    /** The same id passed to pauseMenu.addPage before mounting. */
    id: string;
    /** It paints under the menu's frame: up to the header's top and the menu's foot, where the game's frame and
     *  footer row draw over it, as the stock Map's parchment runs. Its layout and input stay in the body: an
     *  element reaches there by a negative margin or inset. False by default. */
    underFrame?: boolean;
  }
  /** One footer action. Supply a stable key for actions that can move or be replaced. */
  export interface PauseMenuAction extends PauseMenuFooterOptions {
    readonly key?: Key;
    readonly visible?: boolean;
    readonly enabled?: boolean;
    readonly onPress: (event: PauseMenuPress) => void;
  }
  /** Use once inside page.mount(). Its children fill the existing pane. Removing the component
   *  releases only its own actions. Back is provided by the game. Also exported by longshot/ui/kit. */
  export function PauseMenu(props: { actions?: readonly PauseMenuAction[]; children?: UiNode }): UiNode;
  /** A registered tab that owns its optional body and footer. Keep it across menu closes.
   *  Use isActive(), onEnter.on(listener) and onExit.on(listener) to follow the selected body.
   *  setVisible(false) keeps the registration and its state. release() or [Symbol.dispose]() unmounts the body,
   *  removes the tab and releases its actions. A repeated release is safe. Other calls after release throw
   *  StaleHandleError. Stopping the mod cleans up the registration, body and actions. */
  export interface PausePage extends Handle, Pick<PauseMenuPage, "onEnter" | "onExit" | "isActive" | "setLabel" | "setVisible"> {
    /** Mount once, then use the returned handle's update() to change the contents. unmount() leaves a blank
     *  body and allows another mount. isMounted and isOpen do not indicate which tab is active. */
    mount(element: UiElement, options?: Pick<PauseMountOptions, "underFrame">): Mounted;
    /** Adds an action beside Back. Subscribe with pressed.on(listener). The handle exposes setLabel(),
     *  setVisible(), setEnabled() and release(). Hidden and disabled actions keep their shortcut until release. */
    addFooterButton(options: PauseMenuFooterOptions): PauseMenuFooterButton;
  }
  /** Register a tab through game.pauseMenu.addPage with ui.pausemenu. Call once at startup, outside rendering.
   *  For example, createPausePage({ id: "journal", label: "Journal" }, { before: "items" }).
   *  Choose before or after a stock tab, or omit placement to append after System. The body starts blank
   *  with Back in the footer. Mount <PauseMenu actions={...}> for declarative actions or call
   *  page.addFooterButton(options). Both forms use game.pauseMenu.addFooterButton. */
  export function createPausePage(options: PauseMenuPageOptions, placement?: PauseMenuPagePlacement): PausePage;
  export interface Mounted {
    update(element: UiElement): void;
    open(): void;
    close(): void;
    readonly isOpen: boolean;
    readonly isMounted: boolean;
    unmount(): void;
    [Symbol.dispose](): void;
  }
  /** Mount a UI tree and keep the handle to update() or unmount() it. A pause body stays mounted across tab
   *  changes. The selected tab controls visibility. createPausePage handles cleanup on release. When using
   *  pauseMenu.addPage directly, unmount the body before releasing the page. */
  export function mount(element: UiElement, options?: MountOptions | PauseMountOptions): Mounted;
  export interface NotifyOptions {
    /** Replaces this mod's notice of the same key that still shows, and starts its time again (at most 64 bytes). */
    key?: string;
    /** How long it shows: 1 to 10 seconds, 3 by default; a finite number outside is held to that. */
    seconds?: number;
  }
  /** A short message at the top of the screen, drawn by the game in the player's theme (`ui.hud`): at most 200
   *  characters, three of a mod's at once and five in all, the oldest making way. A mod's go when it stops. */
  export function notify(text: string, options?: NotifyOptions): void;
  export function hideGameHud(): Handle;

  export type DpadHudElement = "dpadUp" | "dpadDown" | "dpadLeft" | "dpadRight";
  /** Override a gameplay HUD element until release or unload. The newest request wins. Requires ui.hud.
   *  `"lockOn"` is the lock-on cursor: the four arrows round the target and its 2D screen, the rest of the HUD as it
   *  is (the lock-on itself, the camera and Navi are the game's). Throws NotAvailableError for an element the game
   *  build cannot hide (`has("ui.hud.lockOn")` says whether the lock-on cursor can be). */
  export function setHudVisibility(element: "minimap" | "lockOn" | DpadHudElement, visible: boolean): Handle;
  /** A hidden D-pad shortcut's centre in HUD virtual pixels, or null until the game draws its HUD. Requires ui.hud. */
  export function dpadIconAnchor(element: DpadHudElement): { readonly x: number; readonly y: number } | null;
  /** The Switch's buttons the action ring has a place for: the controls put each where its pad input is. */
  export type ActionButton = "A" | "B" | "X" | "Y";
  /** Shows `command` on the game's action ring, on the Switch button `button`, in place of what the game shows there,
   *  while the handle is held (`ui.hud`): the ring's own icon, place and animation, and the command's text in the
   *  player's language. `command` is a label of the game's `LayoutMsg/DoCommand_00.msbt` (`"Talk"`, `"Check"`,
   *  `"Open"`, `"FatalBlow"` ..., or a label of your own added with longshot/content's `text`: letters, digits and `_`,
   *  at most 63); one the file does not have sets no text (the label keeps its last). Where the game shows no ring, it
   *  opens for the prompt. Only the picture changes: take the press yourself with longshot/input's `pad.intercept`.
   *  The newest prompt held, of all mods, shows; releasing it gives the ring back to the one before, or to the game.
   *  A mod's go when it stops. Throws ArgumentError for another button or such a name, and NotAvailableError on a
   *  game build whose ring cannot show one (leave the button to the game there). */
  export function showActionPrompt(button: ActionButton, command: string): Handle;
  export function project(position: WorldPoint): Projected | null;
  /** The game's picture as the UI last laid it out: its width and height in pixels, and `scale`, its pixels a virtual
   *  px (height / 1080, or width / 1920 on a picture narrower than 16:9); null before the first present. For what is
   *  drawn at a size of pixels rather than of the virtual screen (the FPS counter's fixed sizes). Read it again when
   *  drawing: the player may resize the window. */
  export function screen(): { readonly width: number; readonly height: number; readonly scale: number } | null;
  /** A declared setting as its row takes it (null: its manifest declares none of that id): the kit's SettingRow's. */
  export function settingSpec(id: string): {
    readonly id: string; readonly type: "toggle" | "choice" | "slider" | "number" | "text" | "keybind" | "color";
    readonly label: string; readonly help: string | null; readonly options: readonly string[] | null;
    readonly min: number | null; readonly max: number | null; readonly step: number | null;
    readonly unit: string | null; readonly displayScale: number | null; readonly maxLength: number | null;
    readonly secret: boolean; readonly restart: boolean;
  } | null;
  /** What a declared setting's row says beside its help now, as the Insert menu's row says it: `hint`, a choice's line
   *  of help of the option shown (its `setHints`, else its `hints`); `locked`, why the row is locked (its `setLocked`,
   *  else its `lockedBy` while that other setting is on), empty when it is not; `shown`, the value a `lockedBy` shows
   *  meanwhile, null for its own. Null while the game cannot say. The kit's SettingRow reads it each frame. */
  export function settingState(id: string): {
    readonly hint: string; readonly locked: string; readonly shown: unknown;
  } | null;

  // ---- hooks: as longshot/ui's ----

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
   *  many): a game's data that the engine says changed (`changed` of `longshot/settings-host`, `stateChanged` of
   *  `longshot/mods-host`), never polled. Until then the value read before. Shared with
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

declare module "longshot/ui/jsx-runtime" {
  import type { Component, Key, UiElement } from "longshot/ui";
  export { Fragment } from "longshot/ui";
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

declare module "longshot/ui/kit" {
  export { PauseMenu, type PauseMenuAction } from "longshot/ui";
  import type { SettingId } from "longshot";
  import type { Hint, InputProps, StyleRef, UiNode } from "longshot/ui";
  import type { TabsBase } from "longshot/ui";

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
  /** Children down on an opaque ground, drawn in the built-in theme whatever Menu theme the player chose: for a warning
   *  or a question that a mod's theme must not hide. */
  export function BuiltinTheme(props: FlexProps): UiNode;
  /** The first child in the flow, the others over it. */
  export function Stack(props: FlexProps): UiNode;
  export function Grid(props: FlexProps & { columns?: number | readonly (number | string)[] }): UiNode;
  export function Spacer(props: { size?: number }): UiNode;
  export function Divider(props: { vertical?: boolean; style?: StyleRef }): UiNode;
  /** A heading's rows: its title small in the accent, where the rows' labels start (`rule`: a line under it).
   *  collapsible (default true): its title a row that shuts and opens it (Enter, A or a click, which leaves the focus
   *  where it was), a chevron at its end; its rows eased shut, and not there while it is (they cost nothing); shut stays
   *  shut for the session, by `id` or title. shut: shut at first, until the player opens it (this session). value: a
   *  muted text on its title row, seen while it is shut (what it holds, what needs the player). */
  export function Section(props: FlexProps & { title: string; rule?: boolean; collapsible?: boolean; id?: string;
    shut?: boolean; value?: string; valueStyle?: StyleRef; reveal?: boolean }): UiNode;
  /** A page: the room its surface gives it, whole, its children down (a Tabs filling it, or a PageBody). */
  export function Page(props: { style?: StyleRef; hints?: readonly Hint[]; banner?: boolean; children?: UiNode }): UiNode;
  /** A window's controller bar, as the Insert menu's own looks (the game draws that one for the menu alone): solid,
   *  48 px tall, each hint its key cap or button glyph on the sand, then its label in sand; the whole width. inset: its
   *  hints' start from the left edge (default 22); a hint's also: a second action's glyph beside its first, for one
   *  label. "grab" shows as the controller's Y (compact's), or Ctrl+Space with the keys. */
  export function HintBar(props: { hints: readonly (Hint & { also?: Hint["action"] })[]; inset?: number;
    style?: StyleRef }): UiNode;
  /** A page's rows, down, scrolling in the room left (the focus kept in view with a row to spare, momentum for the
   *  wheel and the touchpad); hosted, its room ends at the controller bar's top while the bar shows. page: its name, by
   *  which its place (its scroll, the control focused last) is kept while the game runs. */
  export function PageBody(props: { page?: string; style?: StyleRef; children?: UiNode }): UiNode;
  /** Pages shown one at a time, each whole from its first frame: `at` the one wanted, each drawn by page(key, shown, end)
   *  (`end` last in it, left out while it has nothing to show yet). One is drawn out of sight until it is whole, the page
   *  before staying; those `keep` names stay drawn once left. onWhole hears each the first time it is whole. */
  export function Pages(props: { at: string; keep?: readonly string[]; style?: StyleRef; onWhole?: (key: string) => void;
    page: (key: string, shown: boolean, end: UiNode) => UiNode }): UiNode;
  /** A page a link opened: its header, a small Back button (`back`, its word in the mod's language; focus key "@back")
   *  before its title, then the children. The focus starts at its first row; Up from it reaches Back. */
  export function SubPage(props: { back: string; title: string; onBack: () => void; children?: UiNode }): UiNode;
  /** A line of plain text among a page's rows, starting where their labels do. */
  export function Note(props: { tone?: "plain" | "muted" | "danger"; small?: boolean; style?: StyleRef;
    children?: UiNode }): UiNode;
  /** A label and its value among a page's rows, read only. */
  export function Fact(props: { label: string; value?: string; style?: StyleRef; children?: UiNode }): UiNode;
  /** A link to a page (or a row's own action): across the row as a well, its label, `value` (muted) and children,
   *  and a chevron at the end; `inline`: the well alone, not in a Field. */
  export function Link(props: {
    label: string; onPress?: () => void; inline?: boolean; value?: string; help?: string;
    focusKey?: string; autoFocus?: boolean; disabled?: boolean; style?: StyleRef; children?: UiNode;
  }): UiNode;
  /** A raised panel with a soft shadow; over: the Insert menu's card, over the live game, 90% opaque (compact: 70%). */
  export function Card(props: FlexProps & { over?: boolean; compact?: boolean }): UiNode;
  export function Badge(props: { tone?: "plain" | "accent" | "danger"; style?: StyleRef; children?: UiNode }): UiNode;
  /** A bar filled value / max of the way, in the accent (or its tone, or fillStyle's colour); style is the track's. */
  export function Progress(props: { value: number; max?: number; tone?: "accent" | "danger" | "warn" | "good";
    fillStyle?: StyleRef; style?: StyleRef }): UiNode;
  /** label: its name for the help box (the Insert menu's title over its help). */
  export function Button(props: {
    onPress?: () => void; disabled?: boolean; label?: string; help?: string; focusKey?: string; autoFocus?: boolean;
    onFocus?: () => void; onBlur?: () => void; onReset?: () => void; style?: StyleRef; children?: UiNode;
    /** "row" fills a settings row, "secondary" fills the space beside a label, "primary" marks an important
     *  action and "ghost" stays clear until hovered or focused. */
    variant?: "default" | "secondary" | "primary" | "ghost" | "row";
  }): UiNode;
  /** On or off as a checkbox; with a label, a settings row that is the control whole: a click anywhere on it (its
   *  label, the room between, the box) checks it once, and the pointer lights the row. labelled false: the box alone,
   *  `label` only its name for the help card (in a row the mod lays out, such as a Field's). */
  export function Checkbox(props: {
    label?: string; value: boolean; onChange?: (value: boolean) => void; disabled?: boolean; help?: string;
    focusKey?: string; autoFocus?: boolean; onReset?: () => void; style?: StyleRef; labelled?: boolean;
  }): UiNode;
  /** One of `options` by its index `value` (-1: none): with the keys and the pad Left and Right step through them and A
   *  opens the list; click an arrow to step or the value to open the list. arrows: false, with no arrows: a click
   *  anywhere on it opens the list (in a Field with `enter`, where Left and Right do not step it). */
  export function Choice(props: InputProps & { options: readonly string[]; value: number; valueText?: string; arrows?: boolean;
    onChange?: (index: number) => void }): UiNode;
  /** A number along a track: its value shown at its end as its own text of the step (options) or the number and its
   *  unit; displayScale shows the number times it. commitOnRelease: onChange once, as a drag ends. */
  export function Slider(props: InputProps & { value: number; min: number; max: number; step?: number; unit?: string;
    displayScale?: number; options?: readonly string[]; commitOnRelease?: boolean; onChange?: (value: number) => void }):
    UiNode;
  /** A controller chord's text (a keybind setting's `pad`, `ls+rs`) as the player reads it, `L3 + R3`: each name as its
   *  button's label. A Keybind with pad and a BindingRow's button show their value so. */
  export function chordLabel(text: string): string;
  /** A key (or with pad, a controller's button or chord, shown by chordLabel; `pad: "one"`, one input) the player
   *  binds: its name; "Press a key" or "Press a button" while it waits. With wheel, a notch of the wheel is a key too
   *  (an action's). */
  export function Keybind(props: InputProps & { value: string; pad?: boolean | "one"; wheel?: boolean; ways?: boolean;
    onChange?: (key: string) => void }): UiNode;
  /** One binding on one line, as the Insert menu's Bindings page draws every one: its label, its keyboard key, its
   *  controller's button or chord (`pad: "one"`: one input), and with onMore a … button that opens the rest of it.
   *  Delete on a cell clears it, onReset puts the default back. Focus keys `focusKey` (the key's), `<focusKey>:pad`, `:more`; `keyOff`
   *  or `padOff` shows that cell's value with no Keybind, in the warning colour with `warn` (it shares an input with
   *  another binding: a cell with a Keybind says so in its help); `wheel` lets the key's cell take a notch of the wheel;
   *  `ways` lets the button's cell take a way of the right stick (an ocarina note's); `icon` is drawn in the label at
   *  `iconAt`, in place of its `iconSpan` characters there (Field's). */
  export function BindingRow(props: { label: string; focusKey: string; help?: string; disabled?: boolean;
    autoFocus?: boolean; icon?: UiNode; iconAt?: number; iconSpan?: number; keyValue: string; padValue: string; pad?: true | "one"; wheel?: boolean; ways?: boolean;
    keyOff?: boolean; padOff?: boolean;
    warn?: boolean; moreLabel?: string; onKey?: (key: string) => void; onPad?: (pad: string) => void; onReset?: () => void;
    onMore?: () => void; style?: StyleRef }): UiNode;
  /** A text field (typed in the engine, input methods included): onChange as it is typed, onSubmit on Enter. */
  export function TextInput(props: InputProps & { value: string; placeholder?: string; maxLength?: number;
    multiline?: boolean; onChange?: (text: string) => void; onSubmit?: (text: string) => void }): UiNode;
  /** Tabs: their titles, their panels as children (the selected one shown); without selected it keeps its own. */
  export const Tabs: typeof TabsBase;
  /** Keys on the screen: `layouts`, each rows of characters (a key goes to the next when there are more);
   *  onKey(character), a space too, and onDelete. focusKey: each key's is `<focusKey>:<character>`. */
  export function ScreenKeyboard(props: { layouts: readonly (readonly string[])[]; onKey: (character: string) => void;
    onDelete: () => void; spaceLabel: string; deleteLabel: string; focusKey?: string; style?: StyleRef }): UiNode;
  /** A search's text field (Enter calls onSubmit) with a button that shows a ScreenKeyboard under it. A page's focus
   *  does not start on it, and Down from a tab bar passes it: Up from the first row reaches it. focusKey (default "@search") starts "@search". */
  export function SearchField(props: { value: string; onChange: (value: string) => void;
    onSubmit?: (value: string) => void; label: string; placeholder?: string; help?: string; keyboardLabel: string;
    spaceLabel: string; deleteLabel: string; layouts?: readonly (readonly string[])[]; focusKey?: string;
    style?: StyleRef }): UiNode;
  /** The items `query` finds, the best first: by the label, then with `keywords`, then with `help`; case, accents and
   *  hyphens aside, every word of the query. An empty query finds nothing. */
  export function searchItems<T extends { readonly label: string; readonly keywords?: string; readonly help?: string }>(
    query: string, items: readonly T[]): T[];
  /** What searchItems finds, by rank: its four lists, in its order (by the label's start, by the label, with
   *  `keywords`, with `help`), so results found elsewhere by the same rule are merged in their place. */
  export function searchRanks<T extends { readonly label: string; readonly keywords?: string; readonly help?: string }>(
    query: string, items: readonly T[]): T[][];
  /** One value of a few, each a row of its own that is pressed whole, under headings (each before the option whose value is
   *  its `first`): the one whose value is `value` checked and focused as the list opens; A or a click calls onPick.
   *  focusKey: each button's is `<focusKey>:<value>`. */
  export function PickList(props: { options: readonly { readonly value: number; readonly label: string }[];
    headings?: readonly { readonly label: string; readonly first: number }[]; value?: number;
    onPick?: (value: number) => void; focusKey?: string; help?: string; disabled?: boolean }): UiNode;
  /** One row of a Checklist, by its key (its focus key too): a thing had or not, a count along a Slider (set as a drag
   *  ends), one of its levels by index, or disabled text. */
  export type ChecklistItem =
    & { readonly key: string; readonly label: string; readonly help?: string; readonly disabled?: boolean;
      readonly autoFocus?: boolean }
    & (
      | { readonly kind: "check"; readonly value: boolean }
      | { readonly kind: "count"; readonly value: number; readonly min?: number; readonly max: number;
        readonly step?: number }
      | { readonly kind: "level"; readonly value: number; readonly levels: readonly string[] }
      | { readonly kind: "text"; readonly text: string }
    );
  /** What a player has, a row each, under headings. onChange(key, value): a check's 1 or 0, a count, a level's index. */
  export function Checklist(props: {
    sections: readonly { readonly title?: string; readonly id?: string; readonly items: readonly ChecklistItem[] }[];
    onChange?: (key: string, value: number) => void }): UiNode;
  /** A list the player puts in order, a drag handle before each row: dragged by its handle, or, with the focus in a
   *  row, grabbed by Ctrl+Space or the controller's Y, moved by Up and Down, dropped by Enter, Space or Y, put back by
   *  Esc or B. onReorder(from, to): give `items` in that order then. words: the controller bar's, in the mod's language.
   *  disabled (or one item alone): no handles. split: the items before this index and those from it on are ordered
   *  apart, none moved across. */
  export function ReorderList<T>(props: { items: readonly T[]; keyOf: (item: T) => string;
    render: (item: T, index: number) => UiNode; onReorder: (from: number, to: number) => void;
    words: { readonly grab: string; readonly move: string; readonly drop: string; readonly cancel: string };
    split?: number; disabled?: boolean; style?: StyleRef }): UiNode;
  /** The help of the control the player is at in its window (the focused one, or the one under the pointer): its
   *  label and its help, muted, as the Insert menu's help card shows them for a hosted page; `placeholder` while none
   *  has help. */
  export function HelpLine(props: { placeholder?: string; style?: StyleRef }): UiNode;
  /** A label and a control in the menu's row; with no label, the control spans the row (labels' start to controls' end).
   *  compact: the control as wide as it is (a checkbox, a small button), the label taking all the rest of the row.
   *  enter: for a row of several controls: one stop of Up and Down that Confirm enters (Box's focusEnter).
   *  behind: what is drawn behind the row's label and control, across the row inside its edge, cut to its corners (a
   *  bar of progress, a tint).
   *  icon: drawn in the label's line, between its first `iconAt` characters and the rest (its end when left out:
   *  "Note (L" icon ")" with iconAt 7), in place of the `iconSpan` characters there (none when left out: an icon that
   *  draws its own, in a box of its own width); a row with no label has none. */
  export function Field(props: { label?: string; icon?: UiNode; iconAt?: number; iconSpan?: number; style?: StyleRef;
    compact?: boolean; enter?: boolean; behind?: UiNode; children?: UiNode }): UiNode;
  /** A declared setting as its standard row, bound to its value. */
  export function SettingRow(props: { id: SettingId; style?: StyleRef }): UiNode;
}

declare module "longshot/settings-host/store" {
  import type { SettingsHostDecl, SettingsHostRow, SettingsHostStatus } from "longshot/settings-host";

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
  /** Pages to have laid out by `lay` before they are wanted: one a frame while the menu is closed, again after each new
   *  generation (their rows read as they are shown). */
  export function warm(list: readonly string[], lay?: Lay, keysOf?: KeysOf): void;
  /** The page shown is the one whose rows are `keys`: the renderer told by a read of its first row, unless told already;
   *  no keys: no settings page is shown (told by a read of no row). */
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
