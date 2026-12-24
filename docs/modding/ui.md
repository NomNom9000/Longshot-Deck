# Mods' UI

`longshot/ui` is the mods' UI: components, hooks and a reconciler in the mod's own script, over a small set of
**primitives** whose layout (taffy), text (parley: complex scripts, bidirectional text, emoji), focus and drawing the
game does in Rust, styled by **interned styles** with **states** and the player's **theme tokens**, with a **kit** of
ready controls written in TypeScript over them. Its modules are `longshot/ui`, `longshot/ui/jsx-runtime` and
`longshot/ui/kit`. How it works inside, and its wire format, are [game/DESIGN.md](../../game/DESIGN.md)'s "The mods' UI
in Rust"; the renderer's side is [docs/dev/reference/ui-draw-list.md](../dev/reference/ui-draw-list.md).

## A first HUD and window

`tsconfig.json` as [the guide's](scripting.md#typescript-settings), with `"jsxImportSource": "longshot/ui"` (the
game compiles every `.tsx` the same way whatever it says; the line is for the type checker):

```tsx
import { Box, Text, Window, mount, styles, useGame } from "longshot/ui";
import { Button, Card, Row, Progress } from "longshot/ui/kit";
import player from "longshot/player";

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

For a [pause page](#pause-page-bodies), use `createPausePage()` and pass the body to `page.mount(element)`.
A HUD root, a settings page, a slot and a map root specify their surface in `mount()`'s options
(`surface: "hud"`, `"settings"`, `"slot"` or `"map"`). A `Window` is a window unless it says `"debug"` (a
[debug page](#a-debug-page)), and a `World` goes on the world.

HUD roots stack by region by default. Use `region`, `anchor` and `margin` to position a stacked root, and `id`
and `title` to identify it in [HUD layout](#the-players-hud-layout). Pass `stack: false` for a root fixed to
the top left of the screen (0, 0). It ignores `region`, `anchor` and `margin`, takes no stack space and stays
out of HUD layout. `hideWithGame` applies to both stacked and fixed roots.

A slot uses `mod` and `name` for the slot's owner and name. A map root uses `map` to choose
[which game map to draw on](#the-map-surface). `longshot/ui` uses `ui.hud` for HUD and map roots,
`ui.window` for windows, `ui.settings` for settings, `ui.pausemenu` for pause pages and `gfx.world` for a `World`.

## The primitives

| Primitive | What it is |
|---|---|
| `Box` | a flex (or grid) container; everything a box looks like is its style |
| `Text` | text (its children), shaped by the game: complex scripts, bidirectional text, emoji; `maxLines` cuts it with an ellipsis |
| `Image`, `Icon` | a PNG of the mod's folder (`src`, `fit`, `tint`) or the game's map picture of an area (`map`); a built-in icon (`name`) in the text's colour and size, the game's picture of an item (`item`: `"Item_Bomb"`) or one of its map icons or another of its small common UI textures (`mapIcon`, `mapIconFrame`, `grey`), `tint` any's |
| `Pressable` | what the focus reaches and the player presses (`onPress`), with any children; its states are its styles' |
| `List` | a virtualised list: `items` (or `count`), `itemSize`, `render(item, index)`, `keyOf`, `selected`, `onPress`, `onChange`, `onRange`, `clickSelectsFirst` |
| `ChoiceBase` | a Choice's behaviour with no look of its own: Left and Right step through `options`, A or a click opens them as a list over everything; a direct Text child with `part: "value"` makes the areas beside it step through options. A Box with `part: "step"` mirrors its horizontal chevron in right-to-left layouts |
| `SliderBase` | a Slider's behaviour with no look of its own: Left and Right step it, the pointer drags along the child with `part: "track"`, the knob with `part: "thumb"` gets its own hover fill; the engine makes the child with `part: "fill"` the value's share of its parent wide, and writes the value (its `options`' step, or its number and `unit`) into the Text with `part: "value"`, as dragged |
| `KeybindBase` | a Keybind's behaviour with no look of its own: A or a click waits for a key (or with `pad` a controller's button or chord: the controller's own buttons held, named once all are let go, as `"l+r"`, a face button by the game's letter on it, any other by its own name; with `pad: "one"` one input, the first pressed, named by its place, as `"south"` or `"l"`, as a game control's input is; Esc, or five seconds with none down, stops it), its children `selected` while it waits; Delete clears it |
| `TextInputBase` | a text field: the engine types into it (the IME's composition too) and draws its text, caret and selection; its box is its style's |
| `Scroll` | its children scrolled (`axis`: `"block"`, `"inline"`, `"both"`; `follow: "end"` for a log) |
| `Canvas` | free drawing, `onDraw(d)` as [below](#free-drawing-canvas), its colours tokens too (`"$accent"`) |
| `ButtonPrompt` | the player's controller's glyph for an action, or a key cap (`action`, `keyName`, `gameIcon`: [below](#button-prompts)) |
| `Window` | a window: `title`, `x`, `y`, `width`, `height`, `resizable`, `dock` (`"top"`, `"bottom"`, `"start"`, `"end"`), `passInput`, `closeOn`, `titleBar`, `popOut`, `popOutOnTop`, `onClose`, `onMove`, `onResize` |
| `TabsBase` | the kit's `Tabs`, for now drawn by the engine: use the kit's |
| `World` | a label over a point of the world: `at` (a point, or an actor the game follows), `offset`, `maxDistance`, `fade`, `occlude` (`"hide"`, `"fade"`, `"none"`, `"depth"`: drawn in the scene), `metres`; display only |
| `MapAnchor`, `MapSide` | on a map root: its children over a spot of the game's map (`at` a page's place or a point of the world, or `marker` a marker of the mod's own layer; `floor`, `offset`), or a panel docked inside the pause map's edge (`side`, `gap`); [below](#the-map-surface) |
| `Slot` | a place other mods fill by its `name` (`mount(el, { surface: "slot", mod, name })`), as tall as they are; their controls join its window's focus |
| `ModPage` | another mod's settings page drawn in its place (`of`: its id), with its own events |
| `Compare` | a before and after split: its two children over each other, each on its side of a divider the player drags (`value`, 0 to 1, `onChange`; Left and Right while it has the focus) |

Every input is controlled (`value`, `onChange`) and takes `disabled`, `label`, `help`, `focusKey`, `autoFocus`,
`onFocus`, `onBlur` and `onReset`. Disabled, every kit input is dimmed as a disabled Button is. The `*Base` primitives are what the kit's controls are made of: a mod takes its
controls from the kit ([below](#the-kit)), and a `*Base` only to build a control of its own look. A `Slider` shows its value at its end: its own text of the step (`options`: `"Native"`, `"Auto"`) or the number and its
`unit`. A `Window` with `fullscreen` fills the screen and is never dragged (popped out, with `popOut`, it has its `width`
and `height`). A `List`'s row takes its root's `hover` style under the pointer and its `focus` style while it is the
selected row of a List with the focus (the keys' and the pad's mode), as a `Pressable` does. `headings` names the
rows that are titles of the others: the selection passes them over. A `Scroll` keeps its `selected` child (an
index) in view, and a `Scroll` or a `List` with `follow: "end"` stays at its end until the player scrolls back from it.

The game does the behaviour of each in Rust, with as little look of its own as it can: hovering and pressing, the
focus and the controller's navigation, dragging a slider or a window, typing into a text field (with the IME's
composition), a key captured, a dropdown's list over everything, scrolling and virtual lists. The look is the kit's. The mod hears what the player did as events, and the values shown are the mod's.

### The mouse cursor

The game sets the mouse cursor's shape by what a click under it would do, with no work from the mod: a hand over a
`Pressable` (so every kit `Button`, `Link`, `Checkbox` and section title), a `Choice`, a `Slider`, a `Keybind`, a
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
  over the base, while the node is in that state: a `Pressable`'s (or a `ChoiceBase`'s) own, or for anything inside one, its nearest
  `Pressable`'s (a `Text` in a button turns the button's pressed colour). `keys` applies after them while the player
  uses the keys or the controller rather than the pointer, everywhere at once. Nothing runs in the mod for them: the game resolves them as the player moves.
- **Interned.** Each distinct definition is one id, sent to the game once with the first node that names it. Those of
  `styles()` are kept for the run; a plain object given as a `style` is counted by the nodes that name it, and let go
  (the game told, at the end of the frame's batch) once none does. A mod holds 4,096 at a time: make the lasting ones
  with `styles()` at the top of a module, and give widgets their changing numbers as props (`value`) rather than a new
  style each frame, which costs a definition sent and resolved each time.
- **Tokens.** A colour is `"#rrggbb"`, `"#rrggbbaa"`, `"transparent"` or a theme token: `$ink`, `$inkBright`, `$muted`, `$accent`,
  `$accentInk`, `$danger`, `$warn`, `$good`, `$surface`, `$surfaceRaised`, `$surfaceSunken`, `$border`, `$focus`, `$shade`, `$selected`,
  `$hover`, `$card` and `$cardCompact` (a card over the live game, 90% and 70% opaque: the Insert menu's), `$sand` (soft ink: a tab's title, a Choice's chevrons, a key cap) and `$sandInk` (text on it), `$shadow` (a raised box's soft shadow), `$tab` and `$tabHover` (the selected tab's fill and one under the pointer), `$active` (what is chosen on a page: a row, a button) and `$rowAlt` (every other row of a striped list), `$backdrop`,
  `$backdropGlow`, `$wordmark` (the last three the start-up screen's). A length is virtual px of
  the 1920 x 1080 screen, `"n%"`, `"auto"` or a size token: `$text.small`, `$text.body`, `$text.large`, `$text.title`,
  `$space.0` to `$space.8`, `$radius`, `$radius.small` (a checkbox's corners), `$radius.pill` (round ends; small corners in Classic), `$radius.card` and `$radius.tab` (a card's over the game and a tab's; every radius is the same in Modern dark and Modern blue, and smaller in Classic), `$row`, `$tab` (a header tab's height), `$icon` (a control's icon: a chevron, a check). Tokens are
  sent as tokens and resolved by the game against the theme the player chose (the Menu theme: Modern dark, Modern blue,
  Classic or one a mod adds, [Menu themes](themes.md)), so a mod styled by tokens follows it, and a theme change costs
  the mod nothing. A theme gives sizes too (`$row`, `$space.*`, `$text.*`), so lay out by the tokens, not by numbers
  that only fit Modern dark.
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
  across (taffy's and CSS's `row`); a `Window`'s and a `Scroll`'s run down unless their style gives `flexDirection`; a `Window` keeps 24 px round its contents unless its style gives `padding` (`0`: its contents against its title bar and its edges);
- **parley's text** (inherited): `color`, `fontSize`, `fontWeight`, `fontStyle`, `lineHeight`, `letterSpacing`,
  `wordSpacing`, `font`, `textAlign`, `textWrapMode`. `font` is which fonts come first: `"ui"`, the UI's own (Atkinson
  Hyperlegible Next, the default), or `"game"`, the game's menu fonts, read from the player's own files (the one
  nearest the text's weight first: its DemiBold for a bold text); where those files have none, the UI's. A letter the
  first lacks comes from the rest, as any text's. A mod never gets the fonts themselves, only the choice.
  `fontVariantNumeric: "tabular"` makes every digit as wide as the others (the font's tabular figures, where it has
  them), so a number that changes does not shift;
- **the visual**: `background`, `borderColor`, `borderRadius` (one length, or `{ topLeft, topRight, bottomRight,
  bottomLeft }`), `boxShadow` (`{ x, y, blur, spread, color }`: the box's shape blurred by a true Gaussian, worked out per pixel in
  closed form and dithered, so even a wide, faint one shows no bands, and any blur costs the same: cheap), `radialGradient` (`{ x, y, radius, color }`: a soft
  light, `color` at `x`, `y` of the box, fractions, fading to the box's `background` `radius` virtual px away; the game
  dithers it, so it shows no bands), `opacity`, `accent`, `translate` (`{ x, y }`)
  and `scale`, which move and scale the node as painted, its children with it, keeping its place in the layout;
- **animation** ([below](#animation)): `transition`, `enter`, `exit`.

### The built-in theme

A warning the player has to read must not depend on the theme they chose, which may be a mod's and may be unreadable.
A `Box` with `builtinTheme`, and everything in it, is drawn in the built-in Modern dark: its colours, corners and sizes.
The kit's `BuiltinTheme` is such a box on an opaque ground of its own (a themed ground behind built-in ink could hide it
as well). The Mods tab draws its permission prompt, a mod's permissions and a code warning with it:

```tsx
import { Text } from "longshot/ui";
import { BuiltinTheme, Button, Note } from "longshot/ui/kit";

function Wipe({ onYes }: { onYes: () => void }) {
  return (
    <BuiltinTheme padding="$space.4">
      <Note tone="danger">This deletes every marker you placed.</Note>
      <Button onPress={onYes}><Text>Delete them</Text></Button>
    </BuiltinTheme>
  );
}
```

Use it for that alone: everything else should follow the player's theme.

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
  since `since` (ms on the present clock: `longshot/time`'s `now()`), added to `translate` by the game at every
  present, so it is smooth at any frame rate, frame generation's too, with no script a frame; with `repeat`, it starts
  again each `every` ms. Give a new `since` (or speed) to take it over: the node jumps to the new move at once. A
  scrolling graph slides this way: drawn when a column arrives, its `since` the column's slot's start
  ([`longshot/stats` `history`](#a-graph-that-slides)).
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
import stats from "longshot/stats";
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
read only while a mod asks. `longshot/time`'s `now()` is the present clock both are stamped on. The example
[sparkline](examples/sparkline) draws one.

## Notices

`notify(text, { key, seconds })` says something in a short message at the top of the screen. The game draws it, so every
mod's looks the same, follows the player's theme and stacks with the others, newest first. It needs `ui.hud`.

```ts
import { notify } from "longshot/ui";

notify("Rupee bag full");
notify("Night falls", { seconds: 6 });
notify(`Combo x${count}`, { key: "combo", seconds: 2 });   // the next one replaces it
```

- **Time**: 3 seconds by default, 1 to 10; a finite number outside is held to that.
- **How many**: three of a mod's at once and five in all. The oldest makes way.
- **`key`**: a notice with the key of one of yours that still shows replaces its text and starts its time again. Use it
  for a value that changes often. It is then the newest again. A key is at most 64 bytes.
- **Text**: shown as given (translate it with `longshot/i18n`'s `t`), cut at 200 characters and three lines; a line
  break shows as a space. An empty text is refused.
- It is hidden with the game's HUD, never takes input, and a mod's notices go when it stops.

A built-in Rust mod posts one with `cx.api.notify(text, key, seconds)`, under the same bounds. For a message of your own
design, or one that stays, `mount()` a HUD root instead.

## The kit

`longshot/ui/kit` is the one place a mod takes its controls from. It is TypeScript Longshot ships, each control a
composition of the primitives and `styles()` a mod could write itself, its look all theme tokens; the engine's part
of a control is its behaviour alone. [ui-gallery](examples/ui-gallery) shows every one of them, to try with the mouse,
the keys and the controller in each theme: `BuiltinTheme` ([above](#the-built-in-theme)), `Row`, `Column`, `Stack` (its first child in the flow, the rest over it), `Grid` (`columns`),
`Spacer`, `Divider`, `Section` (`title`: a heading's rows, its title small in the accent; `rule`: a line under it; its title a row that shuts and opens it, a chevron at its end, that turns, its rows eased by their height and not there while it is shut (they cost nothing; they are drawn whole before they are eased in), shut for the session by `id` or title; `shut`: shut until the player opens it; `value`: a muted text on its title row, seen while it is shut; a click on the title leaves the focus where it was; `collapsible={false}` for a fixed one; a page's focus starts at its first row, the title over it reached by Up),
`Card` (`over`: the Insert menu's card over the live game, `compact` for its clearer one), `Badge` (`tone`), `Progress`, `Button` (`variant`: `"row"`, an action spanning the whole settings row, `"secondary"`, an action beside a label; `"primary"`, an important action in the accent; `"ghost"`, no cell until the focus or the pointer is on it), `Checkbox` (on or off, the launcher's checkbox, with a `label` a whole row that a click anywhere checks; `labelled={false}`: the box alone, as in a `compact` Field), `Choice` (one of `options` by its index: Left and Right step through them with the keys and the pad, click either arrow to step, or press A or click the value to open the list; `arrows={false}`: no arrows, a click anywhere opens the list), `Slider` (a number along a track, its value at its end), `Keybind` (a key, or with `pad` a controller button or chord, the player binds; `pad: "one"`, one input),
`BindingRow` (one binding on one line, as the Insert menu's Bindings page draws every one: its label, its key's
`Keybind`, its button's or chord's, and with `onMore` a … that opens the rest of it; the focus keys `focusKey`,
`<focusKey>:pad` and `<focusKey>:more`; a keybind setting's `SettingRow` is one; a chord shows by its buttons' labels,
`ls+rs` as `L3 + R3`, as `chordLabel(text)` gives them; `keyOff` or `padOff` a cell's value read-only, in the warning
colour with `warn`; `icon` in its label at `iconAt`, as a `Field`'s), `TextInput` (typed in the engine, the IME's too; `onSubmit` on Enter), `Tabs` (`titles` and a panel each), `Field` (a label and a control in the menu's row: every
Field's control one width, 55% of the row and at least 280, its label the rest on one line; `compact`: the control as wide as it is, the label taking all the rest (a labelled `Checkbox` is such a row); with no label, the control
across the row, from the labels' start to the controls' end; `icon`: drawn in the label's line between its first `iconAt` characters and the rest, at its end when `iconAt` is left out, in place of the `iconSpan` characters there (an icon that draws them itself, in a box of its own width, so the icons of rows one under another line up); `behind`: what is drawn behind the row's label and control, [below](#a-fill-behind-a-row)), `Link` (a link to another page or a row's own action: a
well across the row, its label, an optional muted `value` and a chevron; `inline` for a row
the mod lays out itself), `Page` and `PageBody` (a page whole, and its rows scrolling in the room left; `page`: its name, its place kept by it), `Pages` (pages shown one at a time, each whole from its first frame), `SubPage` (a page a link opened: a small Back button before its title, then its rows), `Note` (a line of plain text: `tone` muted or danger, `small`) and `Fact` (a label and its value), both from where the rows' labels start, and
`PickList` (one value of a few, each a row of its own under headings, the current one checked and focused:
a picker page), `SearchField`, `ScreenKeyboard`, `searchItems` and `searchRanks` ([a search](#a-search)), `Checklist` (what a player has, a row each under headings: a checkbox, a count's slider or a level's
`Choice`; [below](#picker-pages-and-checklists)),
`ReorderList` (a list the player puts in order, [below](#a-list-the-player-puts-in-order)),
`HintBar` (a window's controller bar at its foot, as the Insert menu's own looks: each hint's key cap or button glyph, by the input the player uses, and its label; a hint's `also`, a second glyph for the same label),
`SettingRow` (one of the mod's [declared settings](settings.md) as its standard row, bound to its value) and
`HelpLine` (the `label` and `help` of the control the player is at in its window, as the Insert menu's help card shows
them for a hosted page: a Box's `onHelp` hears them as they change). The Insert
menu is built from these same parts, as any mod would use them ([A settings page](#a-settings-page)). The containers take `gap`, `padding`, `align`, `justify`, `wrap` and `grow` as props; every control
takes a `style` given after its own, so a mod restyles one without copying it. The game compiles the kit the first time a
mod imports it in a run, as it compiles a mod's own TSX.

Each control is one focus stop the keys and the pad reach with Up and Down. A second action belongs on a row of its own
under the control (a choice's verb in the Insert menu is a link row: a well across the row, a chevron at its
end), never beside a `Slider` or a `Choice`: there Left and Right change the value, so a button beside one is reached
only by the pointer. A row of several choices (a binding's two inputs) is a `Field` with `enter`: one stop of Up and Down;
A enters it, the directions go between its controls and not out of it, A opens the one's list and B leaves it. A control
the directions change keeps those two once the row is entered: a `Slider`, a `Compare` and a `Tabs` Left and Right, a
`List` Up and Down until its ends; the other two go on to the next control. `game.ui.reachable()` (Testing it, below) checks a page for a control
the focus does not reach.

### A fill behind a row

A `Field`'s `behind` is drawn behind its label and control: across the whole row inside its edge, cut to its rounded
corners, over the row's own background (and the faint fill the focus lights it with) and under everything else of it.
It takes no room of the row's, so the row keeps the kit's layout: its label where every row's starts, its control in
the controls' column. A bar of how far along something is, or a tint for a row that needs the player's eye:

```tsx
import { Box, styles } from "longshot/ui";
import { Field, Slider } from "longshot/ui/kit";

const s = styles({ done: { size: { height: "100%" }, background: "$selected" } });

<Field label="Hearts found" behind={<Box style={[s.done, { size: { width: `${(found / 36) * 100}%` } }]} />}>
  <Slider label="Hearts found" min={0} max={36} value={found} onChange={setFound} />
</Field>
```

## A list the player puts in order

`ReorderList` draws a row an item, each with a drag handle before it. The player drags a row by its handle, or, with the
focus in a row, grabs it with Ctrl+Space or the controller's Y, moves it with Up and Down, drops it with Enter, Space or
Y, and puts it back with Esc or B. `onReorder(from, to)` says where a row was dropped: give `items` in that order then.
The rows stay where they were dropped for up to 1.5 s while you do, and go back if you do not (a move you refuse).
`words` are what the controller bar says, in your mod's language; `disabled`, or one item alone, shows no handles. Give
`keyOf` a key that stays with its item. `split` makes two groups of the one list: the items before that index and
those from it on are each ordered among themselves, and a drag stops at the line between them.

```tsx
import { useState } from "longshot/ui";
import { Link, ReorderList } from "longshot/ui/kit";

function Playlist({ songs }: { songs: readonly string[] }) {
  const [order, setOrder] = useState(songs);
  const move = (from: number, to: number) => {
    const next = [...order];
    next.splice(to, 0, ...next.splice(from, 1));
    setOrder(next);
  };
  return (
    <ReorderList items={order} keyOf={(song) => song} onReorder={move}
      render={(song) => <Link label={song} />}
      words={{ grab: "Move", move: "Move", drop: "Drop", cancel: "Cancel" }} />
  );
}
```

For a look of your own, build it from the engine's part: a `Box` with `onReorder` is such a list, its children the items
(down, with one gap between them), and a `Box` with `part="handle"` inside an item is its handle. `onReorder` is called
with `{ from, to }`, and `onGrab` with the index of the item held (-1: none), to draw it raised. `reorderSplit` is the kit's `split`: the index among the children that no item moves
across. The engine draws the
held item over the others, which make way, follows the pointer, scrolls the list's `Scroll` at its edges and keeps a row
moved by the keys in view. A `"grab"` hint (`hints`) names the key by the player's input: Ctrl+Space, or Y with a
controller. A controller's Y reaches only a page the Insert menu hosts; a `Window` of your own has the keys and the
pointer.

## Picker pages and checklists

Two pages a menu of many things needs, as the Insert menu's Cheats pages use them. A **picker page** is a `SubPage`
holding a `PickList`: opened from a `Link` whose `value` shows the choice now, it lists the values, under headings when
the list is long, with the current one checked and focused. A **checklist** is a `Checklist`: a thing had or not is a
checkbox, a countable one a slider (set as a drag ends; Left and Right step it), one that comes in levels a `Choice`.
Both work with the mouse, the keys and the controller.

```tsx
import { useState } from "longshot/ui";
import { Checklist, Link, PickList, SubPage } from "longshot/ui/kit";

const HOURS = [6, 12, 18, 0].map((h) => ({ value: h, label: `${String(h).padStart(2, "0")}:00` }));

function Camp({ open, setOpen }: { open: boolean; setOpen: (open: boolean) => void }) {
  const [hour, setHour] = useState(12);
  const [pack, setPack] = useState({ tent: true, torches: 3, boots: 1 });
  if (open) {
    return (
      <SubPage back="Back" title="Meet at" onBack={() => setOpen(false)}>
        <PickList options={HOURS} headings={[{ label: "Day", first: 6 }, { label: "Night", first: 18 }]} value={hour}
          onPick={(h) => { setHour(h); setOpen(false); }} />
      </SubPage>
    );
  }
  return (
    <>
      <Link label="Meet at" value={HOURS.find((o) => o.value === hour)?.label} onPress={() => setOpen(true)} />
      <Checklist sections={[{ title: "Pack", items: [
        { key: "tent", label: "Tent", kind: "check", value: pack.tent },
        { key: "torches", label: "Torches", kind: "count", value: pack.torches, max: 10 },
        { key: "boots", label: "Boots", kind: "level", value: pack.boots, levels: ["None", "Leather", "Iron"] },
      ] }]} onChange={(key, v) => setPack((p) => ({ ...p, [key]: key === "tent" ? v === 1 : v }))} />
    </>
  );
}
```

## A search

A long menu wants a search. `SearchField` is its text field, with a button (**ABC**) that shows a `ScreenKeyboard`
under it, so a controller types too; `searchItems(query, items)` gives the items it finds, the best first: by `label`,
then with `keywords` (put English names there, so they are found in any language), then with `help`, case, accents and
hyphens aside; `searchRanks(query, items)` gives the same, as four lists (a rank each), to merge results found
elsewhere by the same rule in their place. A field whose `focusKey` starts `@search` (the default) is not where a page's
focus starts, and Down from a tab bar passes it: Up from the first row reaches it. Put it first in the page's
`PageBody`, so it scrolls away with the rows, and draw the results under it in the same `PageBody` (hide the rows,
`display: "none"`): the field stays the same control, so it keeps the focus and the typing as the results come. Show the
results as rows, and give the one the player picks `autoFocus` where it is; a `Section` with `reveal` opens if shut.

```tsx
import { useState } from "longshot/ui";
import { Link, Note, SearchField, searchItems } from "longshot/ui/kit";

const PLACES = [{ label: "Kakariko Village", keywords: "kak" }, { label: "Zora's Domain", help: "Behind the waterfall." }];

function Places({ onPick }: { onPick: (place: string) => void }) {
  const [query, setQuery] = useState("");
  const found = query === "" ? PLACES : searchItems(query, PLACES);
  return (
    <>
      <SearchField value={query} onChange={setQuery} label="Search places" placeholder="Search places"
        keyboardLabel="On-screen keyboard" spaceLabel="Space" deleteLabel="Delete" />
      {found.map((p) => <Link key={p.label} label={p.label} onPress={() => onPick(p.label)} />)}
      {found.length ? null : <Note tone="muted">Nothing matches.</Note>}
    </>
  );
}
```

## A settings page

A page of settings, as the Insert menu's own pages are, is the kit's parts over the engine's controls
([settings-page](examples/settings-page) is one whole, with its tests):

```tsx
import { mount, useState } from "longshot/ui";
import { Checkbox, Choice, Field, Link, Page, PageBody, Section, Slider } from "longshot/ui/kit";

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
        <Link label="Advanced" onPress={onOpen} />
      </PageBody>
    </Page>
  );
}
```

What each part gives, and where it lives:

- **Rows** (kit): `Field` puts a label at the start and the control in one width at the end, so every row's control
  lines up; `Checkbox` with a label is such a row, its box where the controls start, the whole row its control (a
  click anywhere on it, its label too, checks it once; the pointer lights the row); `Link` is a row that opens a page, and the place for a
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
- **The heading over it** (host): a mod mounts one page, with as many `Section`s in it as it likes. In the Mods tab they
  are all under the tab's own heading, "Its page". Mount it with an empty title and that heading is left out, the page's
  `Section`s the headings, each with its own name:

  ```tsx
  mount(
    <Column>
      <Section title="Keybinds">{/* rows */}</Section>
      <Section title="Sounds">{/* rows */}</Section>
    </Column>,
    { surface: "settings", title: "" },
  );
  ```

  To give the one heading another name, put the whole page in one `Section` of that name: any other `title` changes
  nothing on a settings page. With the empty title, start the page with a `Section`: rows before the first one stand
  under the tab's heading above them, as if they were the tab's. A Longshot older than this option shows "Its page" for
  the empty title too.
- **A page's place** (engine): a `Scroll` (or a `Box` in one) with `page` is a page by that name: where it was scrolled
  and the control focused last in it (by its `focusKey`) are kept while the game runs, and are there again when the page
  is, each page its own, two pages in one `Scroll` too. A mod's own page in the Mods tab, which the menu scrolls, is put
  back there as well when the focus goes back into it, as with Back. Content that comes later (a `Section` that eases
  open, rows that load) is waited for: the page goes along as it grows, until it is where it was, the player moves it, or
  nothing has grown for a second. A page never shown starts at its top. Give every page's `PageBody` its `page`.
- **Scrolling** (engine): a `Scroll` (`PageBody`'s) scrolls the focus into view with a row to spare, eased by a
  critically damped spring that keeps its speed when the focus moves on (a held D-pad scrolls steadily); a wheel notch
  glides about 100 px and stops within 0.3 s; a touchpad moves the content 1:1 and glides gently after; an end is a
  hard stop (no overscroll). All of it runs in the engine at paint time: no script runs a frame for it, and the mod's tree is not
  rendered again.
- **Choice** (engine) displays a centred value between arrows. Click an arrow or use Left and Right to step.
  Click the value or press Confirm to open the list. Up and Down move within it, Confirm chooses and Back closes it.
  For a custom `ChoiceBase`, mark its central Text with `part="value"` to enable stepping on either side.
  Without that part a click anywhere opens the list.
- **Tabs** (engine): each title as wide as its label, the bar scrolling when they do not fit; Left and Right on the bar
  change the tab and keep the focus there; a click changes it and leaves the focus on the bar (with no ring, as a
  browser's); Down, or the tab keys and shoulder buttons, go to the tab's first control. `titlesAt="end"` puts the titles
  at the end of their strip, beside a title of yours at its start; `prompts` shows the tab keys' caps either side of
  them, as the Insert menu's header does (the controller's shoulders, or Q and R, which then turn a window's tabs too).
- **The highlight** (engine): one look for every control, a 2 px edge in `$focus`. With the keys and the pad the
  focus lights its whole row (a Box with `focusRow`, as every labelled `Field` is: label and control together), or
  the control when it has no row. The pointer adds a fill without an outline to the target under it.
  This covers the whole labelled checkbox row, a slider's track or thumb, the search field or one of a choice's three parts.
  Hover still shows help and never moves focus. The focus shows as `:focus-visible` does on the web: in the keys' and the
  pad's mode, never after a click (a TextInput's always, while it is typed into). The last input decides the mode: a
  key or the pad, the keys' mode; the pointer moved, a click or the wheel, the pointer's.
- **A banner menu** (engine): a `ChoiceBase` with `banner` and an icon (`name`) is drawn in the host's banner, at its
  right end (the Insert menu's power menu: `<ChoiceBase banner name="power" options={["Save", "Restart", "Quit"]} value={-1}
  onChange={...} />`). The `power` icon is drawn in the theme's danger colour. It is the tab bar's last stop: E past the last tab or Right on it reaches it, Q or Left goes
  back; Confirm or a click opens its options as a dropdown under it, right-aligned; value -1 chooses none.
  For a dialog opened from this menu, `banner` on the hosted settings root (`Page` or `Box`) hides the usual page and
  help cards. Its content can use the area below the banner, above the hints. The Exit dialog uses a `Card` with
  `alignSelf: "end"` to fit its contents against the action's right edge.
- **Headings and searches** (engine): a page's focus starts at its first row, not on what is over its rows: a
  `Section`'s title, a sub-page's Back, or a control whose `focusKey` starts `@search`. Up from the first row reaches
  them.
- **Page Up and Page Down** (engine): the previous and the next `Section`: its title comes to the top of the view (as far
  as the page scrolls) and has the focus, so the arrows go on from it. A shut section counts, and stays shut; the rows
  before the first title are one too. A page with no sections scrolls by a view. While the focus is in a `Scroll` of a
  mod's own page in the Mods tab that holds more than it shows, that one is paged, and the menu's page brings it into
  view. **Home and End** are the previous and the next tab, as Q and R. Not while a text field is typed into, a
  `Keybind` listens or a dropdown is open.
- **Keys on a hosted page** (engine): W, A, S and D are the arrows, Q and R the tab keys, Space is Enter, by the
  keys' places (AZERTY's Z, Q, S, D and A, R), except while a text field is typed into or a Keybind listens.
- **The frame** (host): a page hosted in the Insert menu (`surface: "settings"`; a mod's page in the Mods tab is a
  `ModPage` of it) sits in the menu's card (`$card` over the live game, two fifths of the screen wide), with a help card
  beside it showing the focused control's `label` and `help` (while the pointer is the last input, those of the row under it, a disabled one's too; hovering moves no focus), and a controller bar of hints in the keys'
  and the pad's mode. The page's room starts at the header's bottom edge (its rows scroll up under it) and ends at
  the bar's top while the bar shows, growing back as it slides out, the focus kept in view all the while (`PageBody`'s
  scroll takes that room). These are the host's, drawn by the engine around whatever page it hosts: a mod gets them by
  giving its controls a `label` and a `help`, and by being hosted. A page adds its own hints to the bar with
  `hints` on any node (`Page` takes it too): `[{ action: "confirm", label: "Change" }, { action: "key", keyName: "R",
  label: "Reset all" }]` (a `keyName` on `confirm`, `back` or `compact` is the key it shows with the keys, as a
  [ButtonPrompt's](#button-prompts)), the focused control's nearest `hints` winning. They show first, with the right glyphs or
  key caps for the input's mode; the bar's own hints of other actions follow. `game.ui.hints()` reads them in a test. A floating `Window` has no card, help card or bar: a `HelpLine` in it shows its controls' help.
  The player's Compact menu key (Right Shift unless they bind another) or a pad's Y makes the menu **compact** (a setting, the Gameplay tab's Compact menu; it stays so the next time): the page in a card a
  quarter of the screen wide and half as high at the bottom left, everything in it at a density of 0.625. A page needs nothing for it: on a
  16:9 screen at the Small and Medium Menu sizes its layout is the full size's, scaled (at Large it is narrower) (`game.ui.nav("compact")` toggles it in a test, `game.ui.menu()` says
  where the cards are, and `game.ui.host(mod, "settings", { width, height })` hosts the page in a window of that size).

## Density

A `Window`'s `density` (a HUD root `Box`'s too) is a scale of everything in it, 0.5 to 1.5: its text, its controls and
their rows, its paddings, gaps, corners and its own width and height, as the compact Insert menu's page is. Nothing in the
tree changes: every length in it is still its own virtual px, the engine lays it out and draws it at that scale, smaller
or larger, and the focus,
the hover and the highlight follow. A text is never drawn under 11 px of the screen for the density's sake (or under what
it is at 1, when that is less): its box wraps it, cuts it or scrolls instead. Above 1 everything is larger, for a screen
seen from afar: the Progress window is at 1.2 / 0.9 (a third larger) at the Large Menu size, as the menu is, and
`fullscreen` with it, its layout's room the screen over that.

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

The reconciler stops rendering for the frame once the mod's script has run 0.5 ms of CPU in it (every callback of the
frame counted, as the 2 ms warning counts them), looking every two components. A component still to render past that
(one made, or one given new props) renders at the next frame, what it showed staying till then: a page of a few hundred
nodes built whole, or a big tree drawn again, takes a few frames. The threshold is where rendering stops, not the
frame's whole cost: the components rendered before the look, the batch committed and the effects run after it, and
the collector, come on top. While the player waits on it, the threshold is 1.2 ms: for half a second (30 frames at 60
per second) after the player's input reached the mod's UI (a tab chosen, a button pressed, the focus moved) or a window
opened, or until nothing is left to render; a List's rows in view changing, by a scroll or by its data, keeps 0.5 ms.
Each frame renders at least one component, so it always gets there. Components render in the order they appear; a page that must appear whole is the kit's `Pages`. Under `mod test`'s fake game a frame renders 24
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
With no height in its style, a list is as tall as its rows, 480 virtual px of them at most, with its `border` round
them.

A click on a row selects it (`onChange`) as its button goes down; let go over the list, it presses the selected row
(`onPress`), wherever on the list the button went down, its blank below the last row too. Confirm (Enter, A) presses
the selected row. With `clickSelectsFirst`, a click presses only when its button went down on the row already
selected, and that row is still selected as it is let go: one that went down on another row only selects it, one on
the blank does nothing, and none presses a row the selection moved to while the button was held. A list whose press does
something to its row (marks it, deletes it) is then pressed by a click on the row selected, or by confirm, never by
the click that chose the row.

## Measuring

`measure(text, style?)` is a text's size as the game lays it out, `{ width, height }` in virtual px: its fonts, its
shaping (a ligature, an Arabic word's joined letters), its line height, one line a line of the text. `onLayout` on any
node gives its laid-out size, from the game's own layout, when it changes. A `Canvas`'s `d.measure` is the same
measure.

`screen()` is the game's picture as the UI last laid it out: `{ width, height }` in pixels and `scale`, its pixels a
virtual px (the height over 1080, or the width over 1920 on a picture narrower than 16:9); null before the first frame.
Virtual px grow with the window; `screen()` is for what keeps one size in pixels whatever the window (the FPS
counter's Small, Medium and Large): `size / scale` virtual px is `size` pixels. No event says the window changed: read it
again when you draw.

## The focus: the controller's navigation

There is one focus model, the Insert menu's: the arrows (W, A, S and D too) and the D-pad move the focus to the nearest control that way on
the screen (a `List` row by row; Left and Right in a tab to its own controls first, Up and Down not to one beside, nor out of a `Scroll` while a
control of it is out of view that way), Enter and A press, Left and Right change a `Slider` or a `Choice`, the shoulders and
Home and End (Q and R too, for a `Tabs` with `prompts`) switch a window's `Tabs`, Page Up and Page Down go by its page's sections, Back closes what is open inside before the window. A tab the player
switches to gives the focus to its panel's first control (not the `Tabs`) once the mod shows that panel. The mouse
hovers and clicks; typing goes to the text field with the focus. A mod hints with `focusKey` and `autoFocus`; it cannot
break the order, which is the layout's.

- **Hover and focus.** Hover leaves the focus where the keys or controller put it. Clicking moves focus.
  A field keeps its keyboard outline around the row. The pointer shows a fill only on the active target.
  Other controls can use `hover` and `focus` styles alongside the engine's highlight.
- **Input mode.** A `Choice` keeps both arrows and its centred value in either mode. A click on the value or
  Confirm (Enter, A) opens the dropdown below the choice, or above it near the bottom of the screen.
  The current option is checked. Up and Down move the cursor (held, they repeat and the list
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

### Button prompts

`<ButtonPrompt action>` names the control for an action as the player uses it now: the controller's button, or with the
keys and the mouse a key's cap. `keyName` is the key of `action="key"`, and the key `"confirm"`, `"back"` and
`"compact"` show with the keys in place of their own (Enter, Esc, Right Shift): a cap shows it as it is written, and
`gameIcon` finds its icon by a Keybind's name (`"Space"`, `"MouseLeft"`).

`gameIcon` draws **the game's own icon** of the button or key its cap names, from the icons of the player's Button
prompts, with no cap: the controller's face buttons, shoulders and D-pad, the keys and the mouse's buttons (two icons
for `"tabs"`, and for `"updown"` and `"leftright"` with the keys). The icons' ink is as tall as the prompt's box (1.5 em
unless its style sizes it), less where the box is too narrow for them; the prompt is as wide as the icons, and the
text's colour tints them. Where the game has no icon for it (a key with none; until the game has drawn one of its
button icons, soon after its start; in `mod test`, whose fake game has no font of the game's) the prompt is its cap.
Feature `ui.buttonPrompt.gameIcon` (a build without it refuses the prop):

```tsx
// Confirm's button on a controller, the left mouse button with the keys and the mouse
<ButtonPrompt action="confirm" keyName="MouseLeft" gameIcon />
```

## Testing it: game.ui

`Longshot.exe mod test` runs UI headless with the game's own layout and text, so a test reads real sizes:

| `game.ui.` | Does |
|---|---|
| `tree()` | the mod's mounted roots as the game has them: each `{ mod, root, surface, closed, node }`, a node `{ id, kind, text, value, children }` (`text` a Text's, `value` an input's) |
| `layout(target)` | a node's laid-out box (`{ x, y, width, height }`, virtual px): what its `onLayout` hears |
| `press(target)` | the player presses a `Pressable` (or a kit control) by its text or a query |
| `nav(dir)` | the player's arrow or D-pad (`"up"`, `"down"`, `"left"`, `"right"`): the focus moves as in the game; `"confirm"`, `"back"` and `"compact"` its A, B and Y |
| `reorder(target, to)` | the player moves the list item `target` is in to place `to` (from 0), drawn or not |
| `drag(target, onto)` | the player presses the left button on `target` (a list's handle), drags to `onto` and lets go |
| `down(target)`, `up()` | the player presses the left button on `target` and holds it, the frames after presenting it held, then lets go there: a click the mod draws between |
| `nodes(surface?)`, `find(query)`, `findAll(query)`, `query(query)`, `text(node?)` | every node shown (each with its `mod`, `root`, `surface` and `parent`), those a query matches (a text, a RegExp, or `{ kind, text, focusKey, label, title, name, of, props }`; `within` a node), and the text under a node or of every root |
| `click(target)`, `change(target, value)`, `activate(target)`, `submit(target, text)`, `reset(target)`, `type(text)`, `key(vk)` | the player clicks a node, gives a control a value at once (a Slider's number, a Tabs' tab, a List's row, a TextInput's text), presses it (wherever it is scrolled), submits a field, asks for its default (Delete), types, presses a key (`key(vk, { ctrl: true })` with Ctrl held) |
| `focused()` | `{ window, control, pointer, entered }`: the window with the input (its root's id, null: the game has it), the focused control, whether the last input was the pointer's, and the `enter` row the focus is in once A entered it (null: none) |
| `reachable(options?)` | `{ reached, missed }`: the enabled controls the focus reaches from where it is by Up, Down, Left and Right as the player's keys and pad move it (Left and Right not tried on a Slider, Choice, Compare or Tabs, which they change; a row with `enter` entered and left; nothing pressed, no frame passed); `surface` to keep to one surface, `focusKeyOnly` for the controls with a `focusKey`. A test that `missed` is empty on each page is a test that a pad player can get to every control |
| `hover(target)`, `hovered()` | the pointer moved onto a node (null: off every window), and the control it hovers (its `hover` state), or null |
| `dropdown()`, `pick(index)` | the Choice open as the pointer's dropdown (`{ control, x, y, width, height, row }`, target px) and the player clicking one of its options |
| `scroll(target)` | a Scroll's or List's offset now and where it eases to (`{ offset, target }`, virtual px) |
| `wheel(target, notches?)` | the player turns the mouse wheel over a node (the pointer moved there now), or where the pointer is (`null`); the UI gets it with the next frame, as in the game, and scrolls the Scroll or List under that place. `notches` down (1 when left out; up negative): a whole number is a mouse's notches, each a fling that glides about 100 virtual px over the frames after; a fraction (the fake game's alone: the game's renderer gives whole notches) the UI's touchpad path, 40 virtual px a unit at once, then a short glide |
| `look(target)`, `color(text)` | how a node is drawn now (`{ color, background, fontSize, fontWeight, opacity, translate, scale, rotate, leaving }`, as its animation has it at this frame) and a colour as the theme draws it, to compare with |
| `windows()`, `window(title)` | the windows open, back to front, each `{ mod, root, title, open, focused, x, y, width, height }` (target px), and one by its title (open or closed by the player) |
| `close(window)`, `move(window, dx, dy)`, `resize(window, dx, dy)`, `clickOutside()` | the player presses a window's close box (or the open debug page's: `const page = game.ui.debugPage(); if (page?.open) game.ui.close(page);`), drags its title bar or its grip, clicks where no window is (the input back to the game) |
| `worlds()` | each World root and where the game placed it this frame (`visible`, `x`, `y`, `depth`, `alpha`, `point`), through the fake camera |
| `maps()` | the map screens up (`pause`, `minimap`: `{ clip, round, alpha, cursor }`, target px, `round` always false (no map is round); null while down) and each map root: the map it shows on now (`on`: `"pause"`, `"minimap"`, null), its anchors shown (`{ node, x, y, box }`: `x` and `y` its spot's point, `box` `{ x, y, width, height }` where the anchor is drawn; one not listed is hidden) and its sides drawn (`{ node, box }`), all target px |
| `canvas(target?)` | a Canvas's draw list as the game keeps it, a command an object (`{ op: "circle", x, y, r, fill, ... }`), its colours as `color()` gives them |
| `image(target?)` | an image as the game has it: `{ src, state, width, height, bytes, why }` (`"ready"`, `"failed"` with the game's reason, `"loading"`) |
| `host(mod, surface?, window?)`, `menu()`, `help()`, `openDebug(mod?)`, `closeDebug()`, `debugPage()`, `setDebugKey(key)`, `pressDebugKey()` | a page hosted as the Insert menu hosts one (a settings page, its top Tabs' titles on the banner; in a window of a size of its own), the Insert menu round it (`{ compact, density, card, help, banner, tabs, hints }`, pixels), the player opening and closing the debug page (its close box closes it too, `close()` above; and `nav("back")` when the page passes Back on to its host, as Esc in the game: with a Choice's dropdown open Back closes the dropdown, and an enabled control of the page with the focus key `@back` or `@no` is pressed in its place), and the debug page mounted (`{ mod, root, title, open }`: the one open, else the first mounted; null with none) |
| `settingsPage()` | how the Mods tab shows the settings page the mod has mounted: `"headed"` (under "Its page"), `"bare"` (mounted with `title: ""`), `null` none or its permission taken back |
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
the mod never sees its pixels; tinted only when `tint` is given; it counts among the mod's images. `<Icon mapIcon>` is
**one of the game's map screen's icons** (`mapIcon="MapIconTreasure_00"`), or another of its common UI textures as
small, 256 px a side at most, by the name a map marker's `{ game }` picture takes (a song's note,
`OcarinaMelodyIcon_00`; a medallion, `DataFileImportantIcon_03`; feature `ui.icon.commonTexture`, a build without it
refuses a name not starting `MapIcon`): letters, digits and `_`, 1 to 63 bytes. It is read the same way: the game reads
its common UI textures for them once a run, at the first one shown (a large file: the first icon takes a moment), and
keeps the icons alone (a larger texture, a menu's background or the world map, fails as a name the game has not). A
one-channel texture, a mask, comes white, its grey the alpha, for `tint` to colour, as a Canvas's `uiTexture:` draws it.
Each is cut to its drawn part (the box of its pixels with alpha above 32), since the game draws them to different sizes
in squares of one size; the Icon's box then shows it whole, centred, its longer side the box's, so icons of one box size
look alike. `mapIconFrame` names a second icon whose drawn part the cut takes in too: give an icon and its taken variant
(the same picture with the game's check mark in a corner) each other as frame, and both are cut to one box, so the
picture stays put when it is taken:

```tsx
const [icon, other] = opened ? ["MapIconTreasure_01", "MapIconTreasure_00"] : ["MapIconTreasure_00", "MapIconTreasure_01"];
<Icon mapIcon={icon} mapIconFrame={other} />
```

`grey` shows a map icon in grey (each pixel's colour its luma, its alpha kept), for a thing not yet within reach; it is
an image of its own, the same icon's in colour and in grey each counting once among the mod's images. A `tint`
multiplies either, so `tint="#ffffff99"` fades it too.

`<Image map>` is **the game's map picture of an area** (`map={frame.picture}`, the `picture` that
[`read.mapFrame()`](content.md#reading-the-games-data) gives, with where the picture lies in the world; a dungeon's
floor's `back` and `main` too), read from the
game's files as an item's icon is. The game's pictures are larger than an image may be: the game halves one (each 2
x 2 pixels averaged) until it fits the caps above, so its pixels' size is not the file's; its proportions stay, and
`fit` places it in its box as a PNG's. A Canvas's `d.image` takes `"map:" + name` and `"mapIcon:" + name` too
(`"mapIcon:" + name + "/" + frame` for a `mapIconFrame`, then `"?grey"` for a `grey` one).

A Canvas's `d.image` also draws the game's own UI textures, so a page can be dressed as the game's menus:
`"uiTexture:" + name`, the texture whole (never cut to its drawn part, so a frame's pieces stay in place), read from the
player's game as the map icons are. A one-channel texture is a mask: it comes white, its grey the alpha, for `tint` to
colour as the game's layouts do. The names a mod draws are these (`UI_TEXTURES` in
`game/crates/api/src/services/images.rs`); any other is refused:

| Name | What it is |
|---|---|
| `NextActionWinBg_00`, `NextActionWinBg_01`, `NextActionWinBg_02`, `NextActionWinDeco_00` | the objective box: its worn edge, fill, grain and the braid down its side |
| `NextActionDot_00` | the diamond before a line |
| `LocationDecoLine_01`, `OptionSeparateMark_00` | a title's rule end (diamond and curl), the separator's knot |
| `ChallengeIndexBg_01`, `ChallengeSelect_00` | a list row's grain, the selected row's white bar |
| `ValidItemBase_00`, `ValidItemBase_01`, `SelectItemBaseGlow_00` | a slot's fill, its frame, the selected slot's glow |
| `CmnBtnCursorGlow_00`, `CmnBtnCursorLine_00` | the cursor's glow and line round a selected button |

### A live before and after

`Compare` puts its two children over each other, each shown on its side of a divider the player drags (the mouse, or
Left and Right while it has the focus): `value` 0 (all after) to 1 (all before), `onChange` the player's. For an
output effect of `longshot/gfx`, its value drives the effect's split too (`effect.setSplit`,
[gfx.md](gfx.md#output-effects)).

## Free drawing: Canvas

`<Canvas onDraw>` is a node like any other, its size its style's, and `onDraw(d)` draws in it in its own virtual px
from its top-left (what passes its box is cut): `d.rect`, `d.line`, `d.circle`, `d.path`, `d.text`, `d.image`, `d.clip`
and `d.measure`, colours `"#rrggbb"`, `"#rrggbbaa"` or tokens (`"$accent"`). The game makes its paths triangles
(lyon), anti-aliased; a `d.path`'s `fillTo` fades its fill from `fill` at its top to `fillTo` at its bottom (a graph's
area under its line: the same colour, less opaque; the colours are blended as they are, so a fade to another
colour's transparent passes through a darker one); `d.text`'s `shadow` outlines a text in a colour, for a HUD's text over any ground: four copies of it a step
off on the diagonals, the step a 28th of its size unless `shadowWidth` gives it (virtual px), eight round it with
`shadowRing`, and `dropShadow: { color, y }` adds a copy straight down, over the outline. Its `font` (and
`d.measure`'s) is a style's `font`, `"ui"` or `"game"`, and `tabular: true` its `fontVariantNumeric: "tabular"`; its
size is 2 to 96 virtual px (a text kept 12 pixels high whatever the window is 3 virtual px on an 8K screen). `onDraw`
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
| `"window"` | a `Window` | floating (or `fullscreen`), with a title bar the game draws (none with `titleBar={false}`); input only while it has the focus ([below](#windows-and-the-games-input)); 4 a mod |
| `"pause"` | content for the page body | one [body mount](#pause-page-bodies) per page id registered by this mod |
| `"settings"` | any node | the mod's page, which the host lays into its place: the Insert menu's body is `system/menu`'s, a mod's page in the Mods tab is a `ModPage` of it, under the heading "Its page" unless `title` is `""` ([above](#a-settings-page)); one a mod |
| `"debug"` | a `Window` | the mod's debug page ([below](#a-debug-page)); one a mod |
| `"slot"` | any node | into another mod's (or its own) `Slot`: `{ mod, name }` ([below](#slots-mods-ui-together)) |
| `"map"` | any node | over the game's map screens while one is up: `map` `"pause"` (the default), `"minimap"` or `"both"`; its `MapAnchor`s over their spots, its `MapSide`s docked inside the pause map's edge ([below](#the-map-surface)); 8 a mod |

The manifest declares `ui.hud` for the HUD and map roots, `gfx.world` for a World, `ui.window` for a window,
`ui.pausemenu` for a pause page, `ui.settings` for a settings or debug page, and any of `ui.hud`, `ui.window` or
`ui.settings` for a slot. Without the required permission `mount()` throws
`PermissionError`. The handle provides `update(element)`, `unmount()` and `[Symbol.dispose]`. Windows also
use `open()`, `close()` and `isOpen`. A window starts closed unless mounted with `{ open: true }`. On surfaces
other than `"pause"`, `{ for: seconds }` unmounts the root after that long and plays its exit
([Animation](#animation)). Call `mount()` at module level, in a handler or in an effect, outside component rendering.

`<SettingRow id>` of the kit places one of the mod's declared settings on a page as its standard row, bound to it. Its
control is named by the setting's `label`, and its help says what the Insert menu's row says: `help`, then a choice's
line of help of the option chosen (`hints`, `setHints`), then why it is locked (`lockedBy`, `setLocked`), the reason kept
whole when they are too long together. While locked it is greyed out, shows the lock's `value` and takes no change of
the player's: a field being typed into stops, and a press already on its way is refused (the mod's own `settings.set`
still sets it). A slider shows its value times its `displayScale`, its `unit` beside it. In a
`Window` (a debug page has no help card) put a `HelpLine` under the rows to show that help:

```tsx
function Debug() {
  const [open, setOpen] = useState(false);
  return (
    <Window title="Marks" onOpen={() => setOpen(true)} onClose={() => setOpen(false)}>
      {open ? (
        <Column>
          <SettingRow id="show_marks" />
          <SettingRow id="style" />
          <HelpLine placeholder="Select a row to see what it does." />
        </Column>
      ) : null}
    </Window>
  );
}
mount(<Debug />, { surface: "debug" });
```

### Pause page bodies

[Register a page](pause-menu.md#adding-a-page) with `createPausePage` from `longshot/ui`.
Use `page.mount(element)` for the body, or omit it for a blank page. Declare footer actions with
the kit's [`<PauseMenu actions={actions}>`](pause-menu.md#declaring-actions-in-jsx) or register
them independently with `page.addFooterButton(options)`.
The game supplies the frame, font, scaling, slide and fade. The body clips content and input to its
visible area. Keep `Window`, `World` and `Slot` outside the body.

The selected tab controls visibility. Keep the mount across tab changes and use `body.update(element)` to
replace its contents. Use `page.isActive()`, `page.onEnter.on(listener)` and `page.onExit.on(listener)`
to track the visible body. Use `page.setLabel(text)` to rename the tab and `page.setVisible(false)`
to hide it while retaining its state. [Releasing a page](pause-menu.md#hiding-clearing-or-releasing-a-page)
removes the mount, actions and registration. The
[lower-level API](pause-menu.md#using-the-lower-level-api) with separate mounts remains available.

### A debug page

A `Window` mounted on `"debug"` is a page of the mod's own for what it shows while you test it. The player opens it:
the Mods tab's **Open debug page** line, on the mod's page while the page is mounted (the menu closes), or its key (the
mod's Open debug page key, once set), in play. The game lays it in the middle of the picture with the input, and the Window hears `onOpen` and `onClose`; Esc,
its close box or its key again closes it. Render its contents only while it is open (a state set in `onOpen`), so a
closed page costs nothing a frame.

### The HUD with the game's

A HUD root hides while the game hides its own HUD (a cutscene, a movie) and shows with it again, unless it is mounted
with `hideWithGame: false` (a speedrun timer). A mod's own `hideGameHud()` does not hide the mods' HUD. World roots
hide with it too; windows do not.

### Gameplay HUD elements

Use `setHudVisibility` from `longshot/ui` with the `ui.hud` permission. For `"minimap"`, pass `true` to show
it during play or `false` to hide it. The full pause map is separate. The game controls visibility during loads,
conversations and menus. Hiding the whole HUD takes precedence.

The D-pad shortcut pictures have four independent elements. `"dpadUp"` is the mask or Lens of Truth, `"dpadDown"`
is the boots, `"dpadLeft"` is the ocarina and `"dpadRight"` is Navi. Pass `false` to hide that picture and
`true` to let the game draw it when applicable. The D-pad glyph, input and equipment assignments follow the
game's rules.

To replace a picture, hold a hide handle for that direction and read `dpadIconAnchor(element)` when drawing
your mod's HUD. It gives the centre in HUD virtual pixels from the top left of the screen, including the player's
HUD placement and any bars around the picture. Use `stack: false` so HUD Layout cannot move the origin.
Centre an `Icon`, an `Image` or another HUD node on that point. The anchor is `null` until the game draws the
shortcut, while the gameplay HUD or native shortcut is hidden, and after the hide handle is released. The example uses `ui.hud` for the
replacement and `state.read` for `useGame` to follow the anchor.

```tsx
import { Box, Icon, dpadIconAnchor, mount, setHudVisibility, useGame } from "longshot/ui";

const hideBoots = setHudVisibility("dpadDown", false);

function BootsShortcut() {
  const pos = useGame(() => dpadIconAnchor("dpadDown"),
    (before, after) => before?.x === after?.x && before?.y === after?.y);
  if (!pos) return null;
  const size = 44;
  return (
    <Box style={{ translate: { x: pos.x - size / 2, y: pos.y - size / 2 } }}>
      <Icon item="Armor_Adult_HoverBoot" style={{ size: { width: size, height: size } }} />
    </Box>
  );
}

const replacement = mount(<Box><BootsShortcut /></Box>,
  { surface: "hud", stack: false });

// When your replacement is disabled, unmount the root and release the hide.
export function restoreBootsShortcut() {
  replacement.unmount();
  hideBoots.release();
}
```

```ts
import { setHudVisibility } from "longshot/ui";

const hide = setHudVisibility("minimap", false);
// When the activity ends, give the minimap back.
hide.release();
```

`"lockOn"` is the lock-on cursor: the four arrows round the actor Link has locked on to and the
cursor's 2D screen. Pass `false` to hide it and leave the rest of the HUD as it is; `true` lets the game draw it again.
Only the cursor's drawing changes: the lock-on itself, its camera, Navi and the targeting stay the game's. The arrows
are drawn in the 3D scene, not on the HUD, so `hideGameHud()` leaves them. The game draws them round an enemy; a lock-on
to someone to talk to (a guard, a villager) has none to hide. A game build that cannot hide the cursor
has `has("ui.hud.lockOn")` false, and the call throws `NotAvailableError` there.

```ts
import { has } from "longshot";
import { setHudVisibility } from "longshot/ui";

const cursor = has("ui.hud.lockOn") ? setHudVisibility("lockOn", false) : null;
// ... cursor?.release(): the game's cursor back
```

The newest active request wins. Releasing a handle twice is safe. Unloading a mod releases its requests.
With no request, the game controls each picture and the player's saved minimap choice applies. In the fake game,
`game.lockOnHidden` says whether the lock-on cursor is hidden, and `game.allowHideLockOn(false)` makes it a game build
that cannot hide it.

### The game's action ring: showActionPrompt

The ring of face buttons the game shows near the bottom of the picture ("Check", "Talk", "Finish") is the game's own
screen. `showActionPrompt(button, command)` (`ui.hud`) puts a command on it, on one of the Switch's buttons, while the
handle is held, in place of what the game asks there:

```ts
import { showActionPrompt } from "longshot/ui";

const prompt = showActionPrompt("Y", "FatalBlow");   // "Finish" on Switch Y, as on Ganon's final blow
// ...
prompt.release();                                    // the ring is the game's again
```

The ring draws it as it draws its own: the button where the player's controls put it (the Layout preset's place on the
ring), its icon in the player's Button prompts, and the command's text in the player's language. Where the game shows no
ring (Link has nothing to talk to or check), the ring opens for the prompt, and the game does not close it while the
prompt is held. `button` is `"A"`, `"B"`, `"X"` or `"Y"` (the ring has no icon for any other). The newest prompt held,
of all mods, shows: the ring shows one command at a time, as the game's does. Releasing it gives the ring to the one held
before it, or back to the game, and a mod's prompts go when it stops.

**The command** is a label of the game's `LayoutMsg/DoCommand_00.msbt`: one of the game's (`Talk`, `Check`, `Open`,
`Grab`, `Take`, `Dive`, `Ride`, `PullOut`, `FatalBlow` ...), or one your mod adds to that file with
[`text`](content.md#texts) from its content module, in every language:

```ts
// src/content.ts
import { text } from "longshot/content";
text({ file: "LayoutMsg/DoCommand_00.msbt", label: "MyMod_Read", text: { en: "Read", fr: "Lire" } });

// src/main.ts
const prompt = showActionPrompt("Y", "MyMod_Read");
```

A name is letters, digits and `_`, at most 63 bytes. A name the file does not have sets no text: the label keeps the
last text the ring showed, so check your label's name (the game's own lookup fails quietly). The game keeps each name
it was shown for the rest of the run, so a run takes at most 256 different names, of all mods together. After that, a
new one throws `LimitError` (a name shown before still works): show a fixed set of commands, not names made up as you
go.

**The press.** A prompt is only a picture: pressing the button still does what the game would. To make the press your
mod's, take it with an [input filter](input.md#changing-what-the-game-reads-a-filter) while the prompt shows, by the
Switch button's name, which follows the player's controls as the ring does:

```ts
import { pad } from "longshot/input";

const filter = pad.intercept((draft) => {
  if (draft.buttons.y) {
    draft.buttons.y = false;   // (the game does not see it)
    // ... your action
  }
});
```

**A game build without it.** The ring takes a prompt only in the game builds Longshot places its hooks in. On another,
`showActionPrompt` throws `NotAvailableError`: catch it, and leave the button to the game there, since the player sees no
prompt for your press:

```ts
import { NotAvailableError } from "longshot";

try {
  prompt = showActionPrompt("Y", "MyMod_Read");
} catch (err) {
  if (!(err instanceof NotAvailableError))
    throw err;
  // no prompt: no filter on Y either
}
```

The example [quick-note](examples/quick-note) shows "Read" on Y in play and reads a note when it is pressed. In a mod's
tests, the fake game's `game.actionPrompt` is the prompt shown (`{ button, command }`, null for none), and
`game.allowActionPrompt(false)` is a build whose ring cannot show one.

### The player's HUD layout

On the Mods tab's **HUD layout** page, players can move stacked HUD roots to another region or hide them.
Longshot applies these choices when drawing the UI without changing the mod's tree.

Longshot saves each choice under the root's `id`. If you omit `id`, Longshot numbers only the mod's stacked
HUD roots in mount order (`#1`, `#2`, …). Fixed roots (`stack: false`) stay off the page and do not count
toward that numbering. If you mount a fixed root first, the first stacked root still gets `#1` when it has no `id`.

Give each stacked root a stable `id` so its saved position survives changes to the mount order. Use `title`
for the label players see. The page lists your roots under your mod's name, so a label need not repeat it.

```tsx
mount(<Tracker />, { surface: "hud", id: "tracker", title: "Item tracker", region: "top-right" });
```

### Windows and the game's input

A window open on the screen does not take the game's input. It **has the focus** only when the player clicks it, or its
mod mounted it with `focus: true` (keep that for a window the player asked for that moment). While it has the focus the
game gets none of the player's input: the arrows and the D-pad move between its controls, Enter and A press, Home,
End and the shoulders switch its `Tabs`, Esc and B close it (what is open inside first: a field being typed into, a
`Keybind` waiting). `passInput` leaves the game its keys and controller (a strip over the live game). `closeOn` names one of the mod's own [actions](input.md) (a keybind setting's id; the host refuses any other): pressed while the window has the focus, it closes the window and does nothing else, so the key that opens a window closes it too. The player drags a
window by its title bar and, when `resizable`, resizes it by its grip (its bottom-right corner); `onMove` and
`onResize` tell the mod, and its `x`, `y`, `width` and `height` props win again when they change. `onResize` gives the
size as the window's `width` and `height` take it (its own virtual px; the height under its title bar, and without
padding and borders with `boxSizing: "contentBox"`): writing it back keeps the window as the player left it. A `fullscreen` window fills the screen and is never dragged.
The player closing a window always closes it: `isOpen` turns false and `onClose` hears it after, as a notice.

A window stays in the game's picture unless its mod opts in with `popOut`: then, where the host can show a window in a
system window of its own (a desktop), the title bar has a pop-out box left of the close box: the player moves the
window out of the game's picture, and the same box (or its close box, or Esc) puts it back. The player plays on beside it:
a click in it gives it the keyboard, never the controller, which stays the game's whatever Controller in background says (but
while a `Keybind` with `pad` listens in it). So what it shows has to follow the game by itself. Give it to a window the
player may want beside the game (a tracker, a log, a tool); a window taking `popOut` away again while out comes back.
Out, the player can resize its system window by its edges (or the desktop's own ways, such as Alt+drag) on Linux: the
window is laid out at that size, whether or not it is `resizable`, and `onResize` tells the mod once the player lets go;
a `width` or `height` the mod gives after that wins again. Back in the game's picture it has its own size.
A popped-out window is a window like any: when the player clicks the game, the game's window covers it, so with the game
in full screen on one monitor it is out of view until the player switches to it (Alt+Tab). `popOutOnTop` asks the system
to keep it above ordinary windows instead, other programs' too while it is out (Windows: a topmost window; Linux under
X11: SDL's always on top): for a window the player keeps an eye on while playing (a timer, a tracker). It is a request,
and over the game in full screen the system decides: on Windows the game's window is an ordinary one, so the pop-out stays
above it in borderless full screen, while in exclusive full screen the driver may give exclusive mode up while the pop-out
shows (in our runs on NVIDIA it kept it and the pop-out stayed visible); under X11 the window manager decides, and one
that puts a focused full-screen window above every other covers it as soon as the player clicks the game. Two windows on
top cannot both be above each other. Native Wayland has no such request, so there it is a window like any. Leave it out
for a window the player puts on a second monitor or looks at now and then. A change applies to the window already out.
`titleBar={false}` takes the whole bar away (its title, close box and pop-out box), its contents starting at its top: a
popup or a menu of the mod's own (a window draws no fill of its own: give it a `background` in its style, such as
`$card`). The player cannot drag it, so place it with `x`, `y` or `dock`; Esc, B and its
`closeOn` key close it while it has the focus, so mount it with `focus: true` when the player opens it, and give it a
way to close a mouse can reach (a Close button). With `passInput` the game keeps the keys and the controller (popped
out and clicked, the controller alone: the keys go nowhere), so neither Back nor `closeOn` reaches it: such a window
needs a Close control (or an action of the mod's) of its own.

```tsx
// (practice_menu: a keybind setting of the mod's; its key opens the menu and, pressed in it, closes it)
mount(
  <Window titleBar={false} width={760} closeOn="practice_menu">
    <PracticeMenu />
  </Window>,
  { open: true, focus: true },
);
```

A click or the mouse wheel over a window (or over its open dropdown's list) is the window's alone, never the game's as
well, wherever the mouse is free: in the Insert menu, in play before the game takes the mouse, and on the game's own
screens (the title, the pause and item screens), which free it and give it back to the camera as they close. In play
the game takes the mouse for its camera at a click anywhere else (a window with the focus first gives the input back to
the game, at the first click outside it); while the camera has the mouse, the cursor is hidden and every click is the
camera's, until the game lets it go: Esc (when Esc does not open the Insert menu), one of its screens, or the game's
window losing the focus. On Linux the game's screens have no pointing of their own: there a click away from a window
is the mouse button's control, as the player bound it, never the camera's. The mouse's side buttons (Mouse 4 and 5) stay
the game's controls outside the Insert menu, over a window too.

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
it, `"fade"` dims it (a label wholly behind the scene keeps 55% of its alpha, so it still reads; a `gfx.world` shape keeps a
third), `"none"` draws it anyway; tested at its point a frame or two late, eased over about 0.1 s.

### In the scene: occlude="depth"

`"depth"` draws it **in the scene** instead: into a cell of the world layer's labels' atlas, then as a quad of the scene
at its point, each pixel tested against the scene's own depth, so a wall in front cuts it edge by edge in the same frame.
When the atlas has no room, it is drawn over the picture as `"hide"` (the log says so, once).

### What a game run must confirm

Game-free tests check the placing, the groups and the caps; only the game shows a label against the real scene: that
it sits above its actor at any distance, fades at `maxDistance`, hides behind a wall (`"hide"`), dims (`"fade"`), and is
cut by a pillar in front (`"depth"`), at 16:9 and on an ultrawide.

## The map surface

A map root is drawn over one of the game's map screens, the pause menu's map or the minimap in the HUD, while that map
is up. Its `MapAnchor`s sit on spots of the map and follow them as the map scrolls, zooms, slides to another page or
shows another floor; its `MapSide` is a panel at the pause map's edge, for what the player's focused icon is.

```tsx
import { Box, Icon, Image, MapAnchor, MapSide, Pressable, Text, mount, useState } from "longshot/ui";

function MapPanel({ notes }: { notes: Note[] }) {
  const [shown, setShown] = useState<Note | null>(null);
  return (
    <Box>
      <MapAnchor at={{ page: "Field", pos: { x: -1203, y: 0, z: 418 } }} floor={2}>
        <Image src="icons/navi.png" style={s.icon} />
      </MapAnchor>
      {notes.map((n) => (
        <MapAnchor key={n.id} marker={{ layer: "notes", id: n.id }} offset={[0, -24]}>
          <Pressable onPress={() => setShown(n)}>
            <Icon mapIcon="MapIconTreasure_00" style={s.icon} />
          </Pressable>
        </MapAnchor>
      ))}
      {shown && (
        <MapSide>
          <Text style={s.title}>{shown.title}</Text>
          <Text>{shown.text}</Text>
        </MapSide>
      )}
    </Box>
  );
}

mount(<MapPanel notes={notes} />, { surface: "map", map: "pause" });   // "minimap" | "both"
```

`mount(el, { surface: "map", map })` needs `ui.hud`, as a HUD root (8 map roots a mod). `map` is `"pause"` (the default),
`"minimap"`, or `"both"`: on the pause map while it is up, else on the minimap. The root is any element, laid out over
the whole screen; a root that is itself a `MapAnchor` or a `MapSide` is as large as what it holds, as one inside a `Box`
is. It shows only while its map is up, faded with the map as it slides or fades in and out; a minimap the game hides
where Link is (a grotto) takes its roots away at once, not faded. A game build where the map screens are not placed has
the features `ui.surface.map` (the pause map) and `ui.surface.minimap` false, and there a map root never shows (`has()`
them first: [features](api-guide.md#features-has-and-notavailableerror)).

**`MapAnchor`**: its children, centred on a spot of the map.

- `at={{ page, xz: [x, z] }}`: a place on a map page, by the world's X and Z (metres, as the game places its own icons;
  the same point as `at={{ page, pos }}` with that X and Z).
- `at={{ page, pos }}`: a point of the world on that page; `at={{ pos }}`: on the page the point is on, and on its floor
  unless `floor` gives one.
- `marker={{ layer, id }}`: a marker of one of the mod's own map layers, followed as the layer changes.
- `floor`: the floor the spot is on (left out: every floor). `offset={[x, y]}`: virtual px from the spot (`[0, -24]`
  puts it above the spot).

The game places every anchor each frame from where the map is drawn, with no script running: nothing renders again as
the player scrolls or zooms. An anchor is hidden while its spot is off the map's visible area, on a page the map has not
loaded, or on a floor it does not show. A mod's map roots place 512 anchors at most, the first in the tree's order. A
`MapAnchor` or `MapSide` outside a map root never shows.

**`MapSide`**: its children as a panel over the pause map, docked inside the map's visible area against its right edge
(`side` `"right"`, the default) or its left (`"left"`), `gap` virtual px in from the area's edges (24), at the area's
top. The game's map runs right to its own controls, so there is no room beside it: the panel covers the map's edge, and
is cut to the area less the gap, so it never reaches the controls. It does not show on the minimap.

**What is cut**: everything else a map root draws is cut to the map's visible area, its rectangle (on the minimap a
dungeon's square or a field's area, to whose corners the game draws its icons).

### Over the game's map, under its controls

The mods' UI is drawn over the game's finished picture: the renderer has no point between the game's map icons and its
pause-menu controls (the title, the button hints), which the game draws in one pass of its own 2D layer, and its last
point before the HUD is under the map itself. So a map root is drawn first of the mods' UI: over the World labels,
under every HUD root, window and the Insert menu. It is kept off the game's controls by where it may draw: the map's
visible area. On the pause map that is the map less the game's controls round it, each read from where the game draws
it this frame: the floor list and the area's title (left), the item column (right), the pause menu's tab bar (top) and
its button hints (bottom). The map's cursor keeps to the same area.

**The map's cursor** is Longshot's own (the game's map has none): while a mod has it on (`cursor.enable()`,
[map](map.md#the-cursor)) and the pause map is up, the UI draws its reticle where it is: a ring and a dot in the menu
theme's focus colour, each outlined in its shade, faded with the map. It is drawn over every map root and cut to
nothing, so no mod's anchor covers it.

### Clicks and the map's cursor

A `Pressable` on a map root takes the pointer's clicks (`onPress` as the button is let go over it), and a `Canvas` with
`onPointer` hears `"down"`, only on the map's visible area: a control reaching past the map's edge takes no click there,
and a press let go off the area is no press. The game and the UI test a click against the same part of the control, its
part on the map, so a click is always one's or the other's. Nothing on a map root takes the focus or the keys. While the
game's built-in map cursor is on (a mod asked for it), the pointer over the pause map is the cursor's: the mouse moved
there, the wheel (whole steps, a touchpad's small turn one step) and a click elsewhere than on a mod's control move and
confirm the cursor, never the mouse button's own control in the game as well. A mouse resting over the map leaves the
cursor to the stick until it moves or clicks again. No mod needs a window of its own over the map for it. With the
cursor off, a click on the map is the game's, as before.

### What a game run must confirm

Game-free tests check the placing, the cutting, the fade, the hiding rules, the cursor's reticle and the clicks; only
the game shows the map itself: that an anchor stays on its spot as the pause map scrolls, zooms and slides to another
page, and as the floor changes; that it hides off the map and shows to the minimap's corners; that the root fades
with the map; that the title and button hints are never covered; that the reticle sits on the cursor over every
anchor; and that a click on the map moves the cursor. While a mod has UI, the log says each map's state as it changes
(`mods: UI: the map surface: ...`): whether it is up, its area and the panes it was read from, or why it is not up.

## Slots: mods' UI together

A `Slot` is a place other mods (and this one) fill: `<Slot name="sidebar" />` in the owner's tree, and
`mount(el, { surface: "slot", mod: "owner/mod", name: "sidebar" })` in theirs. The slot is as wide as its parent gives
it and as tall as what fills it; each filler is laid out in its width and drawn in its place, cut to what of the slot
shows (and, for a filler of a slot in another filler, to what of that one's slot shows: a mod's page in the Mods tab
never past the menu's card), its controls in the owner's window's focus, its events the filler's own. A control that newly asks for the focus (`autoFocus`) in a system
mod's filler of a slot in the window's own tree takes it from the window's controls too (the Mods tab, where the menu's
search leads; not while a text is typed, and not from a filler of a filler's slot). Another mod's filler takes none. `<ModPage of="some/mod" />` is a slot that mod's settings page fills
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

`longshot/settings-host/store` (TypeScript Longshot ships, for a mod holding `settings.host`, such as the Insert menu)
keeps what `longshot/settings-host` gives, one store a mod, fed by what the game pushes: each row the mod read is
given again by `rowsChanged` when it changes, and `changed` gives the declarations' generation, whether the menu is
open and the status. A new generation forgets the declarations and rows kept (the game forgets what the mod watched).

- `useRow(key)`: a row, drawn again only when that row changes.
- `useDecls(page, lay?, keysOf?)`: a page's declarations, laid out by `lay` (kept with them), read once a generation a
  page: the declarations in one frame, the page's rows (`keysOf`, by default its rows' keys) in one `rows` call the
  next, then drawn; `undefined` until then. `page` null reads nothing. `first` false: a page made ready while another is shown, read
  after it. A declaration or a row that reads the same as in the generation before keeps its object, so its line is not
  drawn again.
- `warm(pages, lay?, keysOf?)`: pages laid out before they are wanted, one a frame while the menu is closed and again
  after each new generation (their declarations only; their rows are read as they are shown), so a page opened is drawn
  the frame after, not two. The Insert menu warms its tabs at its start.
- `useRows(keys, select)`: `select` of those rows as kept, drawn again only when its result changes (shallowly). After
  a new generation it gives the rows kept from before until the page is read again (a row never read is read then).
- `useStatus()`, `useStatusOf(select)`, `useMenu()`: the status, what `select` takes of it (drawn again only when that
  changes), and `{ generation, menuOpen }`.
- `row(key)`, `decls(...)`, `currentStatus()`: the same outside a component; `keptRow(key)` a row as kept, from the
  generation before too (read only when never read); `showing(keys)` tells the game the page shown is the one of those
  rows (a read of its first, unless the last read told it already): the renderer runs page-bound work, such as the
  microphone test on Audio, by it. `showing([])` says no settings page is shown (a `rows([])` read: the page told
  before is let go, its work stopped). It is a one-time update: a later row read (a reloaded page while the tab
  stays shown) can tell a page again.
- A row's `useRow` reads it by itself when it was not read with its page; while a page's read is
  pending, a line draws the row it had.
