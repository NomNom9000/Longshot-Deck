// UI's kit, the module "longshot/ui/kit": TypeScript Longshot ships over longshot/ui's primitives and
// styles, so every control here is a composition a mod could write itself (docs/modding/ui.md, The kit). The game
// compiles it with its own compiler the first time a mod imports it in a run (script::modules' shipped TypeScript),
// as it compiles a mod's own TSX; its types are modapi/ui/longshot-ui.d.ts's "longshot/ui/kit".
//
// Every look is a style of the theme's tokens ("$accent", "$space.3"): the player's Menu theme decides the colours, and
// a mod restyles a control by giving its own style after the kit's (style={[mine]} is added after the kit's own).

import {
  Box, ButtonPrompt, ChoiceBase, Icon, KeybindBase, ModPage, Pressable, Scroll, SliderBase, TabsBase, Text, TextInputBase,
  settingSpec, settingState, styles, memo, useEffect, useFrame, useRef, useSetting, useState,
} from "longshot/ui";
import type { Hint, InputProps, StyleRef, UiNode } from "longshot/ui";

// The runtime binds this component to the enclosing page without exposing its native handle.
export { PauseMenu } from "longshot/ui";

// Choices and sliders sit directly on their row. Editors and bindings have their own edge.
const INPUT = {
  flexDirection: "row", alignItems: "center", size: { width: "100%" }, minSize: { width: 0, height: "$row" },
  color: "$ink", disabled: { opacity: 0.45 },
} as const;
const WELL = {
  ...INPUT, background: "$surfaceSunken", border: 2, borderColor: "$border", borderRadius: "$radius",
  hover: { borderColor: "$focus" },
  focus: { borderColor: "$focus" },
} as const;

const s = styles({
  // (HintBar: the menu's controller bar's look, screens/menu_frame.rs's bar_style and its prompts)
  hintBar: { flexDirection: "row", alignItems: "center", gap: 24, flexShrink: 0, size: { width: "100%", height: 48 },
    background: "$backdrop", overflow: "hidden" },
  hint: { flexDirection: "row", alignItems: "center", gap: 8, flexShrink: 0 },
  hintCap: { fontSize: 16, fontWeight: "bold", color: "$sandInk", background: "$sand", borderRadius: "$radius",
    size: { height: 30 }, minSize: { width: 30 }, padding: { left: 6, right: 6 }, alignItems: "center",
    justifyContent: "center" },
  hintLabel: { fontSize: 19, color: "$sand" },
  row: { flexDirection: "row", alignItems: "center", gap: "$space.3" },
  column: { flexDirection: "column", gap: "$space.3" },
  stack: { position: "relative" },
  builtin: { flexDirection: "column", gap: "$space.3", background: "$surface", borderRadius: "$radius" },
  over: { position: "absolute", inset: 0 },
  grow: { flexGrow: 1 },
  divider: { size: { height: 2 }, alignSelf: "stretch", background: "$border", margin: { bottom: "$space.1" } },
  dividerAcross: {
    size: { width: 2 }, alignSelf: "stretch", background: "$border", margin: { left: "$space.1", right: "$space.1" },
  },
  card: {
    flexDirection: "column", gap: "$space.3", padding: "$space.4", background: "$surfaceRaised", borderRadius: "$radius",
    boxShadow: { x: 0, y: 4, blur: 12, spread: 0, color: "$shadow" },
  },
  // (a card over the live game, as the Insert menu's: partly clear, the launcher's corners; compact: clearer)
  cardOver: {
    padding: "$space.5", background: "$card", borderRadius: "$radius.card",
    boxShadow: { x: 0, y: 6, blur: 24, spread: 0, color: "$shade" },
  },
  cardOverCompact: { background: "$cardCompact" },
  // (more room above a heading than under it, no rule (the rows' spacing parts them); its title starts where the rows'
  //  labels do: a row's 12 px padding and 2 px edge)
  section: { flexDirection: "column", gap: "$space.2", margin: { top: "$space.6" } },
  sectionTitle: {
    color: "$accent", fontSize: "$text.small", fontWeight: "bold", letterSpacing: 1.5,
    padding: { left: 14, bottom: "$space.1" },
  },
  // (a collapsible section's title row: its title, its chevron floated to the row's end, both in the row's middle; lit
  //  as every row with the keys and the pad, its fill alone under the pointer)
  sectionHead: {
    flexDirection: "row", alignItems: "center", justifyContent: "spaceBetween", border: 2, borderColor: "transparent",
    borderRadius: "$radius", minSize: { height: 40 }, padding: { right: 12 },
    hover: { background: "$hover" },
    focus: { background: "$hover" },
  },
  sectionTitleIn: { padding: { left: 12, bottom: 0 }, flexGrow: 1 },
  // (what a section holds, said on its title row: seen while it is shut)
  sectionValue: { color: "$muted", fontSize: "$text.small", flexShrink: 1, minSize: { width: 0 }, margin: { right: "$space.3" } },
  sectionChevron: { color: "$muted", fontSize: "$icon", flexShrink: 0, transition: { rotate: { duration: 0.18, easing: "ease-out" } } },
  sectionChevronShut: { rotate: -90 },
  // (its rows: down, at their own height inside the part that eases open and shut)
  sectionRows: { flexDirection: "column", gap: "$space.1", flexShrink: 0 },
  // (a page: the room it is given whole, down; its body as tall as the room left and no taller, so it scrolls)
  page: { flexDirection: "column", size: { width: "100%", height: "100%" } },
  pageFill: { flexGrow: 1, flexDirection: "column", size: { width: "100%" }, minSize: { height: 0 } },
  // (its rows down, their room at the top inside the scroll (the first row clear of the header when scrolled to the
  //  top, the rows scrolling up under it after); a hosted page's room already ends at the controller bar's top)
  pageRows: {
    flexDirection: "column", gap: "$space.1",
    padding: { left: "$space.4", right: "$space.4", top: 24, bottom: "$space.4" },
  },
  // (a link to a page: its Field supplies the background unless the link stands alone)
  link: {
    flexDirection: "row", alignItems: "center", gap: "$space.3", minSize: { height: "$row" },
    padding: { left: "$space.4", right: 16 },
    background: "$surfaceSunken", border: 2, borderColor: "$border", borderRadius: "$radius", color: "$ink",
    hover: { background: "$hover" },
    focus: { background: "$hover" },
    press: { background: "$hover" },
    disabled: { opacity: 0.45 },
  },
  // (across a row: the link covers its Field edge to edge, the Field's own padding and border moved into it, so the
  //  pointer's fill and the press reach the row's edges; the focus is the Field's to show)
  linkField: { padding: 0, border: 0 },
  linkInRow: {
    flexDirection: "row", alignItems: "center", gap: "$space.3", minSize: { height: "$row" },
    padding: { left: "$space.3", right: 18 }, border: 2, borderColor: "transparent", borderRadius: "$radius", color: "$ink",
    press: { background: "$hover" },
    disabled: { opacity: 0.45 },
  },
  linkName: { flexGrow: 1, flexShrink: 1, minSize: { width: 0 } },
  linkValue: { color: "$muted", textWrapMode: "noWrap" },
  // (a sub-page's header: its Back button, aligned with the row edge, then its title, on one line)
  pageHead: {
    flexDirection: "row", alignItems: "center", gap: "$space.5",
    margin: { bottom: "$space.2" },
  },
  pageBack: {
    alignItems: "center", justifyContent: "center", size: { width: 44, height: 44 }, flexShrink: 0,
    background: "$surfaceSunken", border: 2, borderColor: "$border", borderRadius: "$radius", color: "$ink",
    hover: { background: "$hover" },
    focus: { background: "$hover" },
    press: { background: "$hover" },
  },
  pageTitle: { flexShrink: 1, minSize: { width: 0 }, color: "$inkBright", fontSize: "$text.large", fontWeight: "bold" },
  // (a page of Pages: as tall as the room left; one not shown: not laid out)
  pagesPage: { flexGrow: 1, flexDirection: "column", size: { width: "100%" }, minSize: { height: 0 } },
  gone: { display: "none" },
  // (plain text and a label with its value: from where the rows' labels start to where their controls end)
  note: { padding: { left: 14, right: 14 } },
  noteMuted: { color: "$muted" },
  noteDanger: { color: "$danger" },
  noteSmall: { fontSize: "$text.small" },
  fact: { flexDirection: "row", alignItems: "start", gap: "$space.4", padding: { left: 14, right: 14 } },
  factLabel: { size: { width: "34%" }, flexShrink: 0, color: "$muted" },
  factValue: { flexGrow: 1, flexShrink: 1, minSize: { width: 0 } },
  chevron: { color: "$muted", fontSize: "$icon", flexShrink: 0 },
  badge: {
    flexDirection: "row", alignItems: "center", borderRadius: "$radius.pill", background: "$surfaceSunken",
    padding: { left: "$space.2", right: "$space.2", top: "$space.1", bottom: "$space.1" },
  },
  badgeAccent: { background: "$accent", color: "$accentInk" },
  badgeDanger: { background: "$danger", color: "$inkBright" },
  badgeText: { fontSize: "$text.small", textWrapMode: "noWrap" },
  track: { size: { width: 240, height: 12 }, background: "$surfaceSunken", borderRadius: "$radius.pill", overflow: "clip" },
  fill: { size: { height: "100%" }, background: "$accent", borderRadius: "$radius.pill" },
  fillDanger: { background: "$danger" },
  fillWarn: { background: "$warn" },
  fillGood: { background: "$good" },
  button: {
    flexDirection: "row", alignItems: "center", justifyContent: "center", gap: "$space.2", minSize: { height: "$row" },
    padding: { left: "$space.5", right: "$space.5", top: "$space.2", bottom: "$space.2" }, borderRadius: "$radius",
    background: "$surfaceRaised", border: 2, borderColor: "$border", color: "$ink",
    // (its edge lit by the game's one highlight, the focus's or the pointer's: hover and focus add a faint fill alone)
    hover: { background: "$hover" },
    focus: { background: "$hover" },
    press: { background: "$accent", color: "$accentInk" },
    disabled: { opacity: 0.45 },
  },
  // (secondary: a button across its room, its text at the start)
  buttonSecondary: {
    alignSelf: "stretch", justifyContent: "start", padding: { left: "$space.4", right: "$space.4" },
    background: "$surfaceSunken", borderColor: "$border",
    press: { background: "$hover", color: "$ink" },
  },
  // (ghost: no cell of its own until the focus or the pointer is on it)
  buttonGhost: { background: "transparent", borderColor: "transparent" },
  buttonRow: { alignSelf: "stretch", disabled: { opacity: 0.45 }, press: { background: "$hover" } },
  // (primary: an important action, the accent's fill)
  buttonPrimary: { background: "$accent", borderColor: "$accent", color: "$accentInk", hover: { background: "$accent" } },
  label: { textWrapMode: "noWrap" },
  // (a checkbox, the launcher's: a small rounded well, sand-edged under the pointer, sage (the theme's good colour)
  //  with a dark check when on)
  check: {
    alignItems: "center", justifyContent: "center", alignSelf: "end", size: { width: 28, height: 28 }, flexShrink: 0,
    borderRadius: "$radius.small",
    border: 2, borderColor: "$border", background: "$surfaceSunken",
    hover: { borderColor: "$muted", background: "$selected" },
    selected: { borderColor: "$good", background: "$good" },
    disabled: { opacity: 0.45 },
  },
  // (always there, shown when on: a change of the value restyles it, nothing created or removed)
  checkMark: { color: "$accentInk", fontSize: "$icon", opacity: 0, selected: { opacity: 1 } },
  well: WELL,
  choice: INPUT,
  choiceEnd: {
    alignSelf: "stretch", alignItems: "center", justifyContent: "center", flexShrink: 0, size: { width: "$row" },
    maxSize: { width: "25%" },
  },
  choiceMark: { color: "$sand", fontSize: "$icon" },
  choiceValue: { flexGrow: 1, flexShrink: 1, minSize: { width: 0 }, textWrapMode: "noWrap", textAlign: "center" },
  // (a Slider: its track from 24 px in to where its value's text starts, the text at its end; the fill its value's
  //  share of the track (the engine sizes it, as dragged), the thumb a disc on its end, over it on either side)
  slider: { ...INPUT, gap: "$space.5", padding: { left: 24, right: 24 } },
  sliderTrack: {
    flexGrow: 7, flexBasis: 0, flexDirection: "row", alignItems: "center", size: { height: 12 }, background: "$border",
    borderRadius: 6,
  },
  sliderFill: {
    flexDirection: "row", alignItems: "center", justifyContent: "end", flexShrink: 0, size: { height: "100%" },
    background: "$accent", borderRadius: 6,
  },
  sliderThumbAt: { alignItems: "center", justifyContent: "center", flexShrink: 0, size: { width: 0, height: 0 } },
  sliderThumb: { flexShrink: 0, size: { width: 26, height: 26 }, borderRadius: 13, background: "$accent" },
  sliderValue: { flexShrink: 1, flexBasis: 128, maxSize: { width: "42%" }, minSize: { width: 0 }, textAlign: "end", textWrapMode: "noWrap" },
  // (a HelpLine: from where the rows' labels start, its label over its help)
  helpLine: { flexDirection: "column", gap: "$space.1", padding: { left: 14, right: 14 }, minSize: { height: "$row" } },
  helpLabel: { color: "$inkBright", fontWeight: "bold" },
  helpMuted: { color: "$muted", fontSize: "$text.small" },
  // (a multiline TextInput: three rows tall)
  wellTall: { ...WELL, minSize: { width: 0, height: 180 } },
  // (a Keybind: its key's name bold in the middle; while it waits for a key (selected), "Press a key" in the accent)
  keybind: { ...WELL, justifyContent: "center" },
  // (a BindingRow's two Keybinds: halves of its control's room, each giving way to the label; its … the size it is)
  bindCells: { flexDirection: "row", alignItems: "center", gap: "$space.2" },
  bindCell: { flexGrow: 1, flexShrink: 1, minSize: { width: 0 } },
  bindMore: { flexShrink: 0 },
  keyName: { fontWeight: "bold", textWrapMode: "noWrap", selected: { display: "none" } },
  keyWarn: { color: "$warn" },
  keyWait: {
    display: "none", fontWeight: "bold", color: "$accent", textWrapMode: "noWrap", selected: { display: "flex" },
  },
  // (a row: its label and its control; in the keys' and the pad's mode the focus lights it whole (focusRow))
  field: {
    flexDirection: "row", alignItems: "center", gap: "$space.4", minSize: { height: "$row" },
    padding: { left: "$space.3" }, background: "$surfaceSunken", border: 2, borderColor: "transparent",
    borderRadius: "$radius",
  },
  // (a Field's: its text in the room its control leaves (wrapping a word a line past it))
  fieldLabel: { flexShrink: 1, flexGrow: 1, minSize: { width: 0 }, color: "$ink" },
  // (a label with an icon in its line (Field's iconAt): the label's room, its text before the icon cut first)
  fieldLabelLine: { flexDirection: "row", alignItems: "center", flexShrink: 1, flexGrow: 1, minSize: { width: 0 } },
  fieldLabelHead: { flexShrink: 1, minSize: { width: 0 }, color: "$ink" },
  fieldLabelTail: { flexShrink: 0, color: "$ink" },
  // (the row's end: one width for every control, 55% of the row and at least 280, so every row's control starts and
  //  ends where its neighbours' do, whatever its label; the label takes the rest, cut with an ellipsis)
  fieldControl: {
    flexDirection: "column", flexShrink: 0, size: { width: "55%" }, minSize: { width: 280 }, margin: { left: "auto" },
  },
  // (a compact control's (a checkbox's, a small button's): as wide as it is, at the row's end, the label taking all
  //  the rest)
  // (smaller than the row: the room after it the row's start has, inside the focus's highlight)
  fieldCompact: { flexDirection: "column", flexShrink: 0, margin: { left: "auto", right: "$space.3" } },
  // (a Field with no label: its control across the whole row, from where the labels start to where the controls end)
  fieldWhole: { flexDirection: "column", flexGrow: 1, minSize: { width: 0 } },
  // (what a Field draws behind its row: out of the row's flow, over all of it inside its edge, cut to its corners; its
  //  label and control drawn after it, over it)
  fieldBehind: { position: "absolute", inset: 0, overflow: "clip", borderRadius: "$radius" },
  // (a PickList's button: its name at the start, the check of the value chosen at its end)
  pickName: { flexGrow: 1, flexShrink: 1, minSize: { width: 0 }, textWrapMode: "noWrap" },
  pickMark: { color: "$good", fontSize: "$icon", flexShrink: 0 },
  // (a SearchField: its field the room left beside the keyboard's button; the on-screen keyboard under them)
  search: { flexDirection: "column", gap: "$space.2", flexShrink: 0, size: { width: "100%" } },
  searchRow: { flexDirection: "row", alignItems: "center", gap: "$space.2", size: { width: "100%" } },
  searchIcon: { color: "$muted", fontSize: 20, flexShrink: 0 },
  searchText: { flexGrow: 1, flexShrink: 1, minSize: { width: 0 } },
  // (a search's field: lower than a row, no frame but while the focus is on it, its text at the start beside the icon)
  searchInput: {
    textAlign: "start", minSize: { width: 0, height: 40 }, fontSize: "$text.small", background: "transparent", borderColor: "transparent",
    hover: { borderColor: "transparent", background: "$hover" }, focus: { borderColor: "$focus" },
  },
  searchButton: {
    minSize: { height: 40 }, padding: { left: "$space.3", right: "$space.3", top: "$space.1", bottom: "$space.1" },
    fontSize: "$text.small",
  },
  keys: { flexDirection: "column", gap: "$space.1", flexShrink: 0, size: { width: "100%" } },
  keyRow: { flexDirection: "row", justifyContent: "center", gap: "$space.1" },
  keyCap: {
    alignItems: "center", justifyContent: "center", flexGrow: 1, flexShrink: 1, flexBasis: 0,
    minSize: { width: 0, height: 44 }, maxSize: { width: 72 }, borderRadius: "$radius.small", border: 2,
    borderColor: "$border", background: "$surfaceSunken", color: "$ink", hover: { background: "$hover" },
    focus: { background: "$hover" }, press: { background: "$accent", color: "$accentInk" },
  },
  keyWide: { flexGrow: 3, maxSize: { width: 216 } },
  // (a ReorderList: its items down, each its handle then its row; the held one raised, its edge lit. The edge is there
  //  at every time, so holding an item moves nothing)
  reorder: { flexDirection: "column", gap: "$space.3" },
  reorderItem: {
    flexDirection: "row", alignItems: "center", gap: "$space.1", border: 2, borderColor: "transparent",
    borderRadius: "$radius",
  },
  reorderHeld: {
    background: "$surfaceRaised", borderColor: "$focus",
    boxShadow: { x: 0, y: 6, blur: 14, spread: 0, color: "$shadow" },
  },
  reorderHandle: {
    flexDirection: "column", alignItems: "center", justifyContent: "center", gap: 4, alignSelf: "stretch",
    flexShrink: 0, size: { width: 36 },
  },
  reorderDots: { flexDirection: "row", gap: 4 },
  reorderDot: { size: { width: 4, height: 4 }, borderRadius: 2, background: "$muted" },
  reorderDotHeld: { background: "$focus" },
  reorderBody: { flexDirection: "column", flexGrow: 1, flexShrink: 1, minSize: { width: 0 } },
});

/** A style ref given after the kit's own, as an array the host takes: the kit's first, the mod's winning */
function withStyle(own: StyleRef, given: StyleRef | undefined): StyleRef {
  return given === undefined || given === null ? own : [own, given];
}

/** What every container of the kit takes: gap, padding, align and justify as a style of their own, and a mod's style */
export interface FlexProps {
  gap?: number | string;
  padding?: number | string;
  align?: "start" | "center" | "end" | "stretch" | "baseline";
  justify?: "start" | "center" | "end" | "between" | "around" | "evenly";
  wrap?: boolean;
  grow?: number;
  style?: StyleRef;
  onLayout?: (size: { width: number; height: number }) => void;
  children?: UiNode;
}

/** Frozen style objects by their text: made once, so the reconciler does not write the same definition again each render
 *  (a frozen definition's text is kept by the object) */
const made = new Map<string, StyleRef>();
function once(o: Record<string, unknown>): StyleRef {
  const k = JSON.stringify(o);
  let v = made.get(k);
  if (v === undefined) {
    for (const [name, x] of Object.entries(o))   // (a copy of a mod's array or object: theirs is left as it is)
      if (x !== null && typeof x === "object")
        o[name] = Object.freeze(Array.isArray(x) ? [...x] : { ...x });
    v = Object.freeze(o) as StyleRef;
    if (made.size < 512)
      made.set(k, v);
  }
  return v;
}

/** The props of a container as one style object (interned by its values: the same values are the same style) */
function flex(p: FlexProps): StyleRef | undefined {
  const o: Record<string, unknown> = {};
  if (p.gap !== undefined) o.gap = p.gap;
  if (p.padding !== undefined) o.padding = p.padding;
  if (p.align !== undefined) o.alignItems = p.align;
  if (p.justify !== undefined)
    o.justifyContent = ({ between: "spaceBetween", around: "spaceAround", evenly: "spaceEvenly" } as Record<string, string>)[p.justify]
      ?? p.justify;
  if (p.wrap !== undefined) o.flexWrap = p.wrap ? "wrap" : "noWrap";
  if (p.grow !== undefined) o.flexGrow = p.grow;
  return Object.keys(o).length ? once(o) : undefined;
}

/** Children along the line, in the text's direction (right to left in an RTL page) */
export function Row(p: FlexProps): UiNode {
  return <Box style={[s.row, flex(p), p.style]} onLayout={p.onLayout}>{p.children}</Box>;
}

/** Children down */
export function Column(p: FlexProps): UiNode {
  return <Box style={[s.column, flex(p), p.style]} onLayout={p.onLayout}>{p.children}</Box>;
}

/** Children down on an opaque ground, drawn in the built-in theme whatever Menu theme the player chose: for a warning
 *  or a question that a mod's theme must not hide */
export function BuiltinTheme(p: FlexProps): UiNode {
  return <Box builtinTheme style={[s.builtin, flex(p), p.style]} onLayout={p.onLayout}>{p.children}</Box>;
}

/** Children over each other: the first in the flow (it gives the Stack its size), each other over it, filling it */
export function Stack(p: FlexProps): UiNode {
  const kids = Array.isArray(p.children) ? p.children : [p.children];
  return (
    <Box style={[s.stack, flex(p), p.style]} onLayout={p.onLayout}>
      {kids.map((c, i) => (i === 0 ? c : <Box key={"over" + i} style={s.over}>{c}</Box>))}
    </Box>
  );
}

/** Cells of `columns` equal tracks (or the tracks given), rows as tall as their tallest */
export function Grid(p: FlexProps & { columns?: number | readonly (number | string)[] }): UiNode {
  return (
    <Box style={[once({ display: "grid", gridTemplateColumns: p.columns ?? 2, gap: p.gap ?? "$space.3" }), flex(p), p.style]}
      onLayout={p.onLayout}>
      {p.children}
    </Box>
  );
}

/** Room: `size` virtual px along its parent, or all the free room there is */
export function Spacer(p: { size?: number }): UiNode {
  return <Box style={p.size === undefined ? s.grow : once({ size: { width: p.size, height: p.size }, flexShrink: 0 })} />;
}

/** A fine line across its parent (`vertical`: down a Row) */
export function Divider(p: { vertical?: boolean; style?: StyleRef }): UiNode {
  return <Box style={withStyle(p.vertical ? s.dividerAcross : s.divider, p.style)} />;
}

/** Told (`on`) once everything before it on its page has been drawn: a big page is drawn over a few frames, its parts in
 *  order, and this is the last of them */
function Whole(p: { on: () => void }): UiNode {
  useEffect(() => { p.on(); }, []);
  return null;
}

/** A heading's rows: its title small in the accent colour, starting where the rows' labels do, then them (`rule`: a
 *  line under the title) */
export function Section(p: FlexProps & { title: string; rule?: boolean; collapsible?: boolean; id?: string;
  shut?: boolean; value?: string; valueStyle?: StyleRef; reveal?: boolean }): UiNode {
  if (p.collapsible !== false)
    return <ShutSection {...p} />;
  return (
    <Box style={[s.section, flex(p), p.style]} onLayout={p.onLayout}>
      <Text style={s.sectionTitle}>{p.title}</Text>
      {p.rule ? <Divider /> : null}
      {p.children}
    </Box>
  );
}

/** A Section the player shuts and opens. Shut, its rows are not there: they cost nothing until it is opened, then they
 *  are drawn whole before they are eased in */
function ShutSection(p: FlexProps & { title: string; rule?: boolean; id?: string; shut?: boolean; value?: string;
  valueStyle?: StyleRef; reveal?: boolean }): UiNode {
  const key = p.id ?? p.title;
  const [shut, setShut] = useState(shutSections.get(key) ?? p.shut === true);
  const [opened] = useState(!shut);                  // (open as it was made: its rows at their own height at once)
  const [rows, setRows] = useState(!shut);           // (its rows are there: while it is open, and while it eases shut)
  const [whole, setWhole] = useState(!shut);         // (drawn whole: they may be eased in)
  const [tall, setTall] = useState<number | null>(null);
  // (another mod's page: its height is that mod's script's, heard here a frame or more after it is drawn. Open and at
  //  rest (`still`), its box has none of its own, so a page the mod turns to is there whole at once)
  const only = p.children as { type?: unknown } | null | undefined;
  const live = typeof only === "object" && only !== null && only.type === ModPage;
  const [still, setStill] = useState(live && !shut);
  const rowsTall = useRef(0), boxTall = useRef(0);
  const toggle = () => {
    shutSections.set(key, !shut);
    setShut(!shut);
    if (shut)
      setRows(true);
    else if (still && rowsTall.current > 1)
      setTall(rowsTall.current);
    else if (still) {
      setStill(false);
      setRows(false);
      setWhole(false);
    }
  };
  // (a row in it wanted, as a search's result: opened)
  useEffect(() => {
    if (p.reveal && shut)
      toggle();
  }, [p.reveal]);
  // (eased by its rows' height, the chevron by its turn (the engine's transitions); shut, its rows are inert: cut away
  //  whole, and neither the focus nor the pointer takes them)
  // (one at rest is shut from a pixel under its rows' height: a size eases only from a size, and that it was drawn at
  //  this one is heard)
  const height = still ? (shut ? (tall ?? 1) - 1 : null) : shut || !whole ? 0 : tall ?? (opened ? null : 0);
  const ease = once({
    flexDirection: "column", overflow: "clip", flexShrink: 0, ...(height !== null ? { size: { height } } : {}),
    ...(tall !== null ? { transition: { size: { duration: 0.18, easing: "ease-out" } } } : {}),
  });
  // (heard of either: the box's size and its rows' come in any order, and one that did not change does not come)
  const arrived = () => {
    if (live && !still && !shut && whole && rowsTall.current > 0 && Math.abs(boxTall.current - rowsTall.current) < 0.5)
      setStill(true);
  };
  const eased = (z: { height: number }) => {
    boxTall.current = z.height;
    if (shut && still) {
      if (tall !== null && Math.abs(z.height - (tall - 1)) < 0.5)
        setStill(false);
    } else if (shut && rows && z.height < 1) {
      setRows(false);
      setWhole(false);
    }
    arrived();
  };
  const measured = (z: { height: number }) => {
    rowsTall.current = z.height;
    if (!still)
      setTall(z.height);
    arrived();
  };
  return (
    <Box style={[s.section, flex(p), p.style]} onLayout={p.onLayout}>
      <Pressable style={s.sectionHead} label={p.title} focusKey={`@section:${key}`} selected={!shut} onPress={toggle}>
        <Text style={[s.sectionTitle, s.sectionTitleIn]}>{p.title}</Text>
        {p.value ? <Text style={[s.sectionValue, p.valueStyle]} maxLines={1}>{p.value}</Text> : null}
        <Icon name="chevron-down" style={[s.sectionChevron, shut ? s.sectionChevronShut : null]} />
      </Pressable>
      {p.rule ? <Divider /> : null}
      <Box style={ease} inert={shut || !whole} onLayout={eased}>
        {rows ? (
          // (every size heard: two in one batch of events may end where they started; setTall ignores the same)
          <Box style={s.sectionRows} onLayout={measured}>
            {p.children}
            {whole ? null : <Whole on={() => setWhole(true)} />}
          </Box>
        ) : null}
      </Box>
    </Box>
  );
}

/** The sections shut this session, by their id (or title): a Section shut stays shut while the game runs */
const shutSections = new Map<string, boolean>();

/**
 * Pages shown one at a time, each whole from its first frame: `at` is the one wanted, drawn by `page(key, shown, end)`
 * (`end` goes last in it, left out while it has nothing to show yet). It is drawn out of sight until it is whole, the
 * page before staying, then shown at once; the pages `keep` names stay drawn out of sight once left, so going back to
 * them costs nothing. `onWhole` hears each page the first time it is whole
 */
export function Pages(p: { at: string; keep?: readonly string[]; style?: StyleRef; onWhole?: (key: string) => void;
  page: (key: string, shown: boolean, end: UiNode) => UiNode }): UiNode {
  const [whole, setWhole] = useState<readonly string[]>([]);
  const last = useRef<string | null>(null);
  if (whole.includes(p.at))
    last.current = p.at;
  const shown = last.current;
  // (those it draws now; one let go of is no longer whole: drawn anew when it is wanted again)
  const kept = whole.filter((k) => k === p.at || k === shown || p.keep?.includes(k));
  const keys = kept.includes(p.at) ? kept : [...kept, p.at];
  const done = (key: string) => {
    setWhole((was) => [...was.filter((k) => k !== key && (p.keep ?? []).includes(k)), key]);
    p.onWhole?.(key);
  };
  return (
    <>
      {keys.map((k) => (
        <Box key={k} style={[s.pagesPage, p.style, k === shown ? null : s.gone]}>
          {p.page(k, k === shown, kept.includes(k) ? null : <Whole key="@whole" on={() => done(k)} />)}
        </Box>
      ))}
    </>
  );
}

/** A page: the room its surface gives it, whole, its children down (a `Tabs` filling it, or a `PageBody`); `hints`:
 *  what the controller bar shows while the focus is in it */
export function Page(p: { style?: StyleRef; hints?: readonly Hint[]; banner?: boolean; children?: UiNode }): UiNode {
  return <Box style={withStyle(s.page, p.style)} hints={p.hints} banner={p.banner}>{p.children}</Box>;
}

/** A window's controller bar, as the Insert menu's own looks (the game draws that one for the menu alone): solid,
 *  48 px tall, each hint its key cap or button glyph on the sand, then its label in sand. For a window's foot, the
 *  whole width; `inset` its hints' start from the left edge (default 22). A hint's `also`: a second action's glyph
 *  beside its first, for one label (a map's points, moved up and down and sideways) */
export function HintBar(p: { hints: readonly (Hint & { also?: Hint["action"] })[]; inset?: number; style?: StyleRef }):
  UiNode {
  // ("grab", a reorderable list's: the controller's Y, which is "compact"'s, or Ctrl+Space with the keys, as the menu's
  //  bar shows it)
  const cap = (action: Hint["action"], keyName: string | undefined): UiNode => (
    <ButtonPrompt style={s.hintCap} action={action === "grab" ? "compact" : action}
      keyName={action === "grab" ? keyName ?? "Ctrl+Space" : keyName} />
  );
  return (
    <Box style={withStyle([s.hintBar, { padding: { left: p.inset ?? 22, right: p.inset ?? 22 } }], p.style)}>
      {p.hints.map((h) => (
        <Box key={`${h.action}:${h.also ?? ""}:${h.keyName ?? ""}:${h.label}`} style={s.hint}>
          {cap(h.action, h.keyName)}
          {h.also ? cap(h.also, undefined) : null}
          <Text style={s.hintLabel} maxLines={1}>{h.label}</Text>
        </Box>
      ))}
    </Box>
  );
}

/** A page's rows, down, scrolling in the room left: the focus scrolled into view with a row to spare, the wheel and
 *  the touchpad gliding (the engine's Scroll); hosted, its room is the column from the header's edge to the
 *  controller bar's top, growing as the bar slides out. `page`: its name, by which where it was scrolled and the control
 *  focused last are kept while the game runs */
export function PageBody(p: { page?: string; style?: StyleRef; children?: UiNode }): UiNode {
  return <Scroll style={s.pageFill} page={p.page}><Box style={withStyle(s.pageRows, p.style)}>{p.children}</Box></Scroll>;
}

/** A page a link opened: its header, a small Back button (`back`: its word, in the mod's language; Back presses it) with
 *  the page's title after it, then its rows. Every sub-page's shape; the focus starts at its first row, Up from it
 *  reaches Back */
export function SubPage(p: { back: string; title: string; onBack: () => void; children?: UiNode }): UiNode {
  return (
    <>
      <Box style={s.pageHead}>
        <Pressable style={s.pageBack} label={p.back} focusKey="@back" onPress={p.onBack}>
          <Icon name="chevron-left" style={s.chevron} />
        </Pressable>
        <Text style={s.pageTitle} maxLines={1}>{p.title}</Text>
      </Box>
      {p.children}
    </>
  );
}

/** A line of plain text among a page's rows, starting where their labels do (a description, a notice, "none yet") */
export function Note(p: { tone?: "plain" | "muted" | "danger"; small?: boolean; style?: StyleRef; children?: UiNode }):
  UiNode {
  const tone = p.tone === "muted" ? s.noteMuted : p.tone === "danger" ? s.noteDanger : null;
  return <Text style={[s.note, tone, p.small ? s.noteSmall : null, p.style]}>{p.children}</Text>;
}

/** A label and its value among a page's rows, read only (About's) */
export function Fact(p: { label: string; value?: string; style?: StyleRef; children?: UiNode }): UiNode {
  return (
    <Box style={withStyle(s.fact, p.style)}>
      <Text style={s.factLabel}>{p.label}</Text>
      {p.children ?? <Text style={s.factValue}>{p.value ?? ""}</Text>}
    </Box>
  );
}

/** A link to another page (or any action of its own row): across the row from the labels' start to the controls'
 *  end, drawn as the inputs' wells are, its label at the start and a chevron at the end, `value` (muted) and any
 *  children before the chevron; `inline`: the well alone, not in a Field's row (for a row a mod lays out itself) */
export function Link(p: {
  label: string; onPress?: () => void; inline?: boolean; value?: string; help?: string;
  focusKey?: string; autoFocus?: boolean; disabled?: boolean; style?: StyleRef; children?: UiNode;
}): UiNode {
  const well = (
    <Pressable style={withStyle(p.inline ? s.link : s.linkInRow, p.style)} focusRow={!p.inline} label={p.label}
      help={p.help} focusKey={p.focusKey} autoFocus={p.autoFocus} disabled={p.disabled} onPress={p.onPress}>
      <Text style={s.linkName} maxLines={1}>{p.label}</Text>
      {p.children ?? null}
      {p.value ? <Text style={s.linkValue}>{p.value}</Text> : null}
      <Icon name="chevron-right" style={s.chevron} />
    </Pressable>
  );
  return p.inline ? well : <Field style={s.linkField}>{well}</Field>;
}

/** A raised panel with a soft shadow; `over`: the Insert menu's card, over the live game, 90% opaque (`compact`: 70%) */
export function Card(p: FlexProps & { over?: boolean; compact?: boolean }): UiNode {
  return (
    <Box style={[s.card, p.over ? s.cardOver : null, p.over && p.compact ? s.cardOverCompact : null, flex(p), p.style]}
      onLayout={p.onLayout}>
      {p.children}
    </Box>
  );
}

/** A small pill of text */
export function Badge(p: { tone?: "plain" | "accent" | "danger"; style?: StyleRef; children?: UiNode }): UiNode {
  const tone = p.tone === "accent" ? s.badgeAccent : p.tone === "danger" ? s.badgeDanger : null;
  return <Box style={[s.badge, tone, p.style]}><Text style={s.badgeText}>{p.children}</Text></Box>;
}

const FILL_TONE = { accent: null, danger: s.fillDanger, warn: s.fillWarn, good: s.fillGood };

/** A track and its fill: value of max (default 1), in its tone (or fillStyle's colour); style is the track's. The
 *  fill's share is a whole percent, so at most 101 styles */
export function Progress(p: {
  value: number; max?: number; tone?: keyof typeof FILL_TONE; fillStyle?: StyleRef; style?: StyleRef;
}): UiNode {
  const max = p.max ?? 1;
  const v = p.value / max;
  const share = max > 0 && Number.isFinite(v) ? Math.round(Math.min(1, Math.max(0, v)) * 100) : 0;
  const fill = [s.fill, FILL_TONE[p.tone ?? "accent"], p.fillStyle ?? null,
    once({ size: { width: share + "%", height: "100%" } })];
  return <Box style={withStyle(s.track, p.style)}><Box style={fill} /></Box>;
}

/** A button: its label (children) on the theme's raised cell, its edge lit by the game's highlight, filled while
 *  pressed; label is its name for the help box (its text, when left out, is not) */
export function Button(p: {
  onPress?: () => void; disabled?: boolean; label?: string; help?: string; focusKey?: string; autoFocus?: boolean;
  onFocus?: () => void; onBlur?: () => void; onReset?: () => void; style?: StyleRef; children?: UiNode;
  /** "row" fills a settings row, "secondary" fills the space beside a label, "primary" marks an important
   *  action and "ghost" stays clear until hovered or focused. */
  variant?: "default" | "secondary" | "primary" | "ghost" | "row";
}): UiNode {
  const label = typeof p.children === "string" || typeof p.children === "number"
    ? <Text style={s.label}>{p.children}</Text> : p.children;
  return (
    <Pressable style={withStyle(p.variant === "row" ? [s.field, s.buttonRow]
      : p.variant === "secondary" ? [s.button, s.buttonSecondary]
      : p.variant === "primary" ? [s.button, s.buttonPrimary]
      : p.variant === "ghost" ? [s.button, s.buttonGhost] : s.button, p.style)} onPress={p.onPress} disabled={p.disabled} label={p.label}
      help={p.help} focusKey={p.focusKey} autoFocus={p.autoFocus} onFocus={p.onFocus} onBlur={p.onBlur}
      onReset={p.onReset} focusRow={p.variant === "row"}>
      {label}
    </Pressable>
  );
}

/** On or off: a checkbox, the launcher's (a small well, a check on the theme's good colour when on). With a label, a
 *  settings row: the label at the start and the box where every row's control starts (a click on the label checks it
 *  too); onChange(!value) when pressed */
export function Checkbox(p: {
  label?: string; value: boolean; onChange?: (value: boolean) => void; disabled?: boolean; help?: string;
  focusKey?: string; autoFocus?: boolean; onReset?: () => void; style?: StyleRef; labelled?: boolean;
}): UiNode {
  const press = p.onChange ? () => p.onChange?.(!p.value) : undefined;
  if (p.label === undefined || p.labelled === false) {
    return (
      <Pressable style={withStyle(s.check, p.style)} selected={p.value} disabled={p.disabled} label={p.label} help={p.help}
        focusKey={p.focusKey} autoFocus={p.autoFocus} onReset={p.onReset} onPress={press}>
        <Icon name="check" style={s.checkMark} />
      </Pressable>
    );
  }
  // (labelled: the whole row is the control, so a click anywhere on it (its label, the room between, the box) checks
  //  it once. The box inside takes the row's states)
  return (
    <Pressable style={withStyle(s.field, p.style)} focusRow selected={p.value} disabled={p.disabled} label={p.label}
      help={p.help} focusKey={p.focusKey} autoFocus={p.autoFocus} onReset={p.onReset} onPress={press}>
      <Text style={s.fieldLabel} maxLines={1}>{p.label}</Text>
      <Box style={s.fieldCompact}><Box style={s.check}><Icon name="check" style={s.checkMark} /></Box></Box>
    </Pressable>
  );
}

/** One of `options`, by its index `value` (-1: none); onChange(index) as the player picks. With the keys and the pad
 *  Left and Right step through them (round at the ends) and A opens the list; click an arrow to step or the value to open the list. Its
 *  look is the kit's, over longshot/ui's ChoiceBase (its behaviour and its list over everything) */
export function Choice(p: InputProps & { options: readonly string[]; value: number; valueText?: string; arrows?: boolean;
  onChange?: (index: number) => void }): UiNode {
  const { valueText, arrows, ...input } = p;
  const text = valueText ?? p.options[p.value] ?? "";
  return (
    <ChoiceBase {...input} style={withStyle(s.choice, p.style)}>
      {arrows === false ? <Text style={s.choiceValue} maxLines={1}>{text}</Text> : <ChoiceFace text={text} />}
    </ChoiceBase>
  );
}

// (the controls' insides, drawn again only when what they show changes: a page of rows drawn again costs their Bases)
const ChoiceFace = memo(function ChoiceFace(p: { text: string }): UiNode {
  return (
    <>
      <Box style={s.choiceEnd} part="step"><Icon name="chevron-left" style={s.choiceMark} /></Box>
      <Text part="value" style={s.choiceValue} maxLines={1}>{p.text}</Text>
      <Box style={s.choiceEnd} part="step"><Icon name="chevron-right" style={s.choiceMark} /></Box>
    </>
  );
});

const SliderFace = memo(function SliderFace(p: { text: boolean }): UiNode {
  return (
    <>
      <Box style={s.sliderTrack} part="track">
        <Box style={s.sliderFill} part="fill">
          <Box style={s.sliderThumbAt}><Box style={s.sliderThumb} part="thumb" /></Box>
        </Box>
      </Box>
      {p.text ? <Text style={s.sliderValue} part="value" maxLines={1}>{""}</Text> : null}
    </>
  );
});

/** The labels of a controller chord's names (`binds::chord`'s, any case), as the controller's buttons say them. */
const CHORD_LABELS: Readonly<Record<string, string>> = {
  a: "A", b: "B", x: "X", y: "Y", l: "L", r: "R", zl: "ZL", zr: "ZR", plus: "Plus", minus: "Minus", ls: "L3", rs: "R3",
  dpadleft: "D-pad Left", dpadup: "D-pad Up", dpadright: "D-pad Right", dpaddown: "D-pad Down", home: "Home", gl: "GL",
  gr: "GR", gl2: "GL2", gr2: "GR2", touchpad: "Touchpad", south: "Bottom button", east: "Right button",
  west: "Left button", north: "Top button", lstick: "L3", rstick: "R3",
};

/** A controller chord's text (`ls+rs`, as a keybind setting's `pad` holds it) as the player reads it: `L3 + R3`. A
 *  name it does not know, or a text with no `+` that is no name (a label already), is kept as it is. */
export function chordLabel(text: string): string {
  return text.split("+").map((n) => CHORD_LABELS[n.trim().toLowerCase()] ?? n).join(" + ");
}

const KeybindFace = memo(function KeybindFace(p: { name: string; pad?: boolean | "one" }): UiNode {
  return (
    <>
      <Text style={s.keyName} maxLines={1}>{p.pad ? chordLabel(p.name) : p.name}</Text>
      <Text style={s.keyWait} maxLines={1}>{p.pad ? "Press a button" : "Press a key"}</Text>
    </>
  );
});

/** A number along a track, its value at its end: its own text of the step (`options`), or the number (times
 *  `displayScale`) and its `unit`. Left and Right step it; the pointer drags its thumb or clicks along the track
 *  (`commitOnRelease`: onChange once, as the drag ends). Its look is the kit's, over longshot/ui's SliderBase */
export function Slider(p: InputProps & { value: number; min: number; max: number; step?: number; unit?: string;
  displayScale?: number; options?: readonly string[]; commitOnRelease?: boolean; onChange?: (value: number) => void }):
  UiNode {
  const text = (p.options !== undefined && p.options.length > 0) || p.unit !== undefined;
  return (
    <SliderBase {...p} style={withStyle(s.slider, p.style)}><SliderFace text={text} /></SliderBase>
  );
}

/** A key (or with `pad`, a controller's button) the player binds: its name; A or a click waits for the next key
 *  ("Press a key", "Press a button": the controller's own buttons, held together for a chord; five seconds with none
 *  pressed stops it), Delete clears it; with `wheel`, a notch of the wheel is a key too (`WheelUp`, `WheelDown`: an
 *  action's, never a key read held). Its look is the kit's, over longshot/ui's KeybindBase */
export function Keybind(p: InputProps & { value: string; pad?: boolean | "one"; wheel?: boolean; ways?: boolean;
  onChange?: (key: string) => void }): UiNode {
  return (
    <KeybindBase {...p} style={withStyle(s.keybind, p.style)}><KeybindFace name={p.value === "" ? "-" : p.value} pad={p.pad} /></KeybindBase>
  );
}

/** One binding on one line, as the Insert menu's Bindings page draws every one: its label, its keyboard key, its
 *  controller's button or chord (`pad: "one"`: one input, a game control's), and with onMore a … button that opens
 *  the rest of it (a second key, a Toggle, Reset). Each cell listens as a Keybind does; Delete on one clears it, or
 *  with onReset puts the default back. Its focus keys are `focusKey` (the key's cell), `<focusKey>:pad` and
 *  `<focusKey>:more`; `keyOff` or `padOff` shows that cell's value, not focusable (a binding with no such input);
 *  `wheel` lets the key's cell take a notch of the wheel (a mod's action's keybind); `ways` lets the button's cell
 *  (`pad: "one"`) take a way of the right stick (an ocarina note's); `icon` is drawn in the label at `iconAt`, in place
 *  of its `iconSpan` characters there (Field's). */
export function BindingRow(p: { label: string; focusKey: string; help?: string; disabled?: boolean; autoFocus?: boolean;
  icon?: UiNode; iconAt?: number; iconSpan?: number;
  keyValue: string; padValue: string; pad?: true | "one"; wheel?: boolean; ways?: boolean; keyOff?: boolean; padOff?: boolean;
  moreLabel?: string; warn?: boolean; onKey?: (key: string) => void; onPad?: (pad: string) => void; onReset?: () => void;
  onMore?: () => void; style?: StyleRef }): UiNode {
  // (a cell with no Keybind: its value read-only, in the warning colour with warn, as it has no focus to show its help)
  const off = (value: string) => (
    <Box style={[s.keybind, s.bindCell]}>
      <Text style={p.warn ? [s.keyName, s.keyWarn] : s.keyName} maxLines={1}>{value || "-"}</Text>
    </Box>
  );
  // (a chord's names as their buttons' labels, as the cell that listens shows them)
  return (
    <Field label={p.label} icon={p.icon} iconAt={p.iconAt} iconSpan={p.iconSpan} style={p.style}>
      <Box style={s.bindCells}>
        {p.keyOff ? off(p.keyValue) : (
          <Keybind label={p.label} focusKey={p.focusKey} help={p.help} disabled={p.disabled} autoFocus={p.autoFocus}
            style={s.bindCell} wheel={p.wheel} value={p.keyValue} onChange={p.onKey} onReset={p.onReset} />
        )}
        {p.padOff ? off(chordLabel(p.padValue)) : (
          <Keybind label={p.label} focusKey={`${p.focusKey}:pad`} help={p.help} disabled={p.disabled}
            autoFocus={p.keyOff ? p.autoFocus : undefined} style={s.bindCell} pad={p.pad ?? true} ways={p.ways}
            value={p.padValue} onChange={p.onPad} onReset={p.onReset} />
        )}
        {p.onMore ? (
          <Button label={p.moreLabel ?? p.label} focusKey={`${p.focusKey}:more`} help={p.help} variant="ghost"
            style={s.bindMore} onPress={p.onMore}><Text>{"…"}</Text></Button>
        ) : null}
      </Box>
    </Field>
  );
}

/** A text field: typed in the engine (the input method's too), onChange as it is typed, onSubmit on Enter; `multiline`
 *  three rows high. Its well is the kit's; its text, caret and selection the engine's (TextInputBase) */
export function TextInput(p: InputProps & { value: string; placeholder?: string; maxLength?: number;
  multiline?: boolean; onChange?: (text: string) => void; onSubmit?: (text: string) => void }): UiNode {
  return <TextInputBase {...p} style={withStyle(p.multiline ? s.wellTall : s.well, p.style)} />;
}

/** Tabs (longshot/ui's TabsBase: its look is still the engine's) */
export const Tabs = TabsBase;

/** The help of the control the player is at in its window (the focused one, or the one under the pointer): its label
 *  bold, its help muted under it, as the Insert menu's help card shows them for a hosted page (that card is the host's,
 *  drawn beside the page it hosts); `placeholder` while none has help */
export function HelpLine(p: { placeholder?: string; style?: StyleRef }): UiNode {
  const [at, setAt] = useState({ label: "", help: "" });
  const none = at.help === "";
  return (
    <Box style={withStyle(s.helpLine, p.style)} onHelp={setAt}>
      {none ? <Text style={s.helpMuted}>{p.placeholder ?? ""}</Text> : (
        <>
          <Text style={s.helpLabel} maxLines={1}>{at.label}</Text>
          <Text style={s.helpMuted}>{at.help}</Text>
        </>
      )}
    </Box>
  );
}

/** A labelled row: the label at the start, the control at the end, the menu's row height. With no label, its control
 *  spans the row: from where the other rows' labels start to where their controls end. `behind`: what is drawn
 *  behind the row's label and control, across the row inside its edge and cut to its corners (a bar of progress, a
 *  tint), so a mod fills a row and keeps the kit's layout. `icon`: drawn in the label's line, between its first
 *  `iconAt` characters and the rest (its end when left out: "Note (L" icon ")" with iconAt 7), in place of the
 *  `iconSpan` characters there (none when left out: an icon that draws its own, in a box of its own width); a row
 *  with no label has none */
export function Field(p: { label?: string; icon?: UiNode; iconAt?: number; iconSpan?: number; style?: StyleRef;
  compact?: boolean; enter?: boolean; behind?: UiNode; children?: UiNode }): UiNode {
  // (iconAt and iconSpan kept inside the label: a negative or NaN one would slice from its end or lose it)
  const len = p.label?.length ?? 0, clamp = (v: number) => Number.isNaN(v) ? len : Math.max(0, Math.min(v, len));
  const at = clamp(p.iconAt ?? len), past = clamp(at + Math.max(0, p.iconSpan || 0));
  const behind = p.behind === undefined || p.behind === null ? null : <Box style={s.fieldBehind}>{p.behind}</Box>;
  if (p.label === undefined)
    return (
      <Box style={withStyle(s.field, p.style)} focusRow focusEnter={p.enter}>
        {behind}
        <Box style={s.fieldWhole}>{p.children}</Box>
      </Box>
    );
  return (
    <Box style={withStyle(s.field, p.style)} focusRow focusEnter={p.enter}>
      {behind}
      {p.icon === undefined || p.icon === null ? <Text style={s.fieldLabel} maxLines={1}>{p.label}</Text> : (
        <Box style={s.fieldLabelLine}>
          <Text style={s.fieldLabelHead} maxLines={1}>{p.label.slice(0, at)}</Text>
          {p.icon}
          {past < p.label.length ? <Text style={s.fieldLabelTail} maxLines={1}>{p.label.slice(past)}</Text> : null}
        </Box>
      )}
      <Box style={p.compact ? s.fieldCompact : s.fieldControl}>{p.children}</Box>
    </Box>
  );
}

/** A declared setting's value as it is kept (longshot/settings): a keybind's is an object */
type Kept = boolean | number | string | { key: string | null; pad: string | null } | null;

/** The most bytes of UTF-8 a control's help takes (the UI refuses more: the commit faults) */
const HELP_BYTES = 1024;

/** `s`'s length in bytes of UTF-8, as the UI counts it */
function utf8Bytes(s: string): number {
  let n = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0)!;
    n += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return n;
}

/** `s` in `max` bytes: whole when it fits, else cut on a character (on a space when one is in its second half) and
 *  ended with "…" */
function cutTo(s: string, max: number): string {
  if (utf8Bytes(s) <= max)
    return s;
  let out = "", n = 0;
  for (const ch of s) {
    const b = utf8Bytes(ch);
    if (n + b > max - 3)   // (room for the "…", 3 bytes)
      break;
    out += ch;
    n += b;
  }
  const space = out.search(/\s\S*$/);
  return (space > out.length / 2 ? out.slice(0, space) : out).trimEnd() + "…";
}

/** A control's help: the `parts` (the empty ones left out), each after a blank line, in {@link HELP_BYTES}; too long,
 *  the later ones are kept first: why it is locked whole, the option's line cut to the room that leaves, then the help
 *  (a part with less room than a few words left out) */
function fitHelp(parts: readonly string[]): string {
  const given = parts.filter((t) => t !== "");
  const all = given.join("\n\n");
  // (a UTF-16 unit is 3 bytes of UTF-8 at most, a pair 4: short text fits uncounted)
  if (all.length * 3 <= HELP_BYTES || utf8Bytes(all) <= HELP_BYTES)
    return all;
  const out: string[] = [];
  let room = HELP_BYTES;
  for (let i = given.length - 1; i >= 0; i--) {
    const space = room - (out.length === 0 ? 0 : 2);
    if (space < 32)
      break;
    const part = cutTo(given[i]!, space);
    out.unshift(part);
    room = space - utf8Bytes(part);
  }
  return out.join("\n\n");
}

/** A row's state beside its help (settingState's), the same when its texts and its shown value are */
type RowState = { readonly hint: string; readonly locked: string; readonly shown: unknown } | null;
const sameState = (a: RowState, b: RowState) =>
  a === b || (a !== null && b !== null && a.hint === b.hint && a.locked === b.locked
    && JSON.stringify(a.shown) === JSON.stringify(b.shown));

/** One of the mod's declared settings (its manifest's "settings", by id) as its standard row, bound to its value as
 *  useSetting binds it: a toggle a Checkbox, a choice a Choice, a slider a Slider (its value times its `displayScale`,
 *  its unit beside it), a keybind a BindingRow (its key and its controller's button or chord); a number, a text and a
 *  colour a TextInput whose Enter sets it. Its control is named by the setting's label and says what the Insert menu's
 *  row says: its help, then a choice's line of help of the option shown (`hints`, `setHints`), then why it is locked
 *  (`lockedBy`, `setLocked`), that last kept whole when they are too long; while locked it is greyed out, takes no change
 *  of the player's (one already on its way too) and shows the lock's value (a HelpLine shows them in a window of the
 *  mod's own) */
export function SettingRow(p: { id: string; style?: StyleRef }): UiNode {
  const spec = settingSpec(p.id);
  const [kept, set] = useSetting(p.id) as [Kept, (v: Kept) => void];
  // (read again each frame, which needs no permission: its mod's setHints and setLocked, and another mod's setting
  // that locks it, tell no event)
  const [state, setState] = useState<RowState>(() => settingState(p.id));
  const [draft, setDraft] = useState<string | null>(null);
  useFrame(() => {
    const now = settingState(p.id);
    if (!sameState(state, now))
      setState(now);
    // (locked while typed into: what was typed is let go, the field shows the lock's value)
    if ((now?.locked ?? "") !== "" && draft !== null)
      setDraft(null);
  });
  // (the player's change: refused when the row is locked as it comes, though the row has not shown it yet, a press
  // queued before its frame's read; the mod's own settings.set is its own)
  const playerSet = (v: Kept) => {
    const now = settingState(p.id);
    if ((now?.locked ?? "") !== "") {
      setDraft(null);
      if (!sameState(state, now))
        setState(now);
      return;
    }
    set(v);
  };
  if (spec === null)
    throw new TypeError(`<SettingRow id="${p.id}">: its manifest (mod.toml) declares no setting "${p.id}"`);
  const disabled = (state?.locked ?? "") !== "";
  const value = state !== null && state.shown !== null && state.shown !== undefined ? state.shown as Kept : kept;
  const help = fitHelp([spec.help ?? "", state?.hint ?? "", state?.locked ?? ""]) || undefined;
  const label = spec.label;
  const typed = (parse: (t: string) => Kept | undefined, hidden: boolean, show: (v: Kept) => string = String) => {
    const shown = hidden || value === null || value === undefined ? "" : show(value);
    return (
      <Field label={label} style={p.style}>
        <TextInput label={label} help={help} disabled={disabled} maxLength={spec.maxLength ?? undefined}
          placeholder={hidden && value ? "(set)" : undefined}
          value={!disabled && draft !== null ? draft : shown}
          onChange={(t: string) => setDraft(t)}
          onSubmit={(t: string) => {
            setDraft(null);
            // (Enter on the value as it shows sets nothing: a scaled number's places are not its whole value)
            if (!hidden && t === shown)
              return;
            const v = parse(t);
            if (v === undefined) return;
            try {
              playerSet(v);
            } catch {
              // (not one of its values: the row shows the value it keeps)
            }
          }} />
      </Field>
    );
  };
  switch (spec.type) {
    case "toggle":
      return (
        <Checkbox label={label} help={help} disabled={disabled} value={value === true} onChange={(v) => playerSet(v)}
          style={p.style} />
      );
    case "choice":
      return (
        <Field label={label} style={p.style}>
          <Choice label={label} help={help} disabled={disabled} options={spec.options ?? []}
            value={typeof value === "number" ? value : 0} onChange={(i: number) => playerSet(i)} />
        </Field>
      );
    case "slider":
      return (
        <Field label={label} style={p.style}>
          <Slider label={label} help={help} disabled={disabled} min={spec.min ?? 0} max={spec.max ?? 1}
            step={spec.step ?? undefined} unit={spec.unit ?? undefined} displayScale={spec.displayScale ?? undefined}
            value={typeof value === "number" ? value : spec.min ?? 0} onChange={(v: number) => playerSet(v)} />
        </Field>
      );
    case "keybind": {
      const bound = value !== null && typeof value === "object" ? value : null;
      return (
        // (its key and its controller's button or chord, as the Bindings page shows it)
        <BindingRow label={label} focusKey={`@setting:${p.id}`} help={help} disabled={disabled} style={p.style}
          keyValue={bound && bound.key ? bound.key : ""} padValue={bound && bound.pad ? bound.pad : ""}
          onKey={(k: string) => playerSet({ key: k === "" ? null : k, pad: bound ? bound.pad : null })}
          onPad={(b: string) => playerSet({ key: bound ? bound.key : null, pad: b === "" ? null : b })} />
      );
    }
    case "number": {
      // (shown times its displayScale with as many places as it has, as the Insert menu shows it: 40 at 0.1 is 4.0;
      // what is typed is read back so, 1.5 keeping 15)
      const scale = spec.displayScale ?? null;
      const places = scale === null ? 0 : (String(scale).split(".")[1] ?? "").length;
      return typed((t) => {
        const n = Number(t);
        if (t.trim() === "" || !Number.isFinite(n))
          return undefined;
        // (to 15 significant places, as many as a number holds exactly: 1.5 / 0.1 keeps 15, not 15.000000000000002,
        // and 1.25 / 1000000 or 1234567890.123 / 0.001 every place)
        return scale === null ? n : Number((n / scale).toPrecision(15));
      }, false, (v) => scale !== null && typeof v === "number" ? (v * scale).toFixed(places) : String(v));
    }
    case "color":
      return typed((t) => t, false);
    default:
      return typed((t) => t, spec.secret === true);
  }
}

/** One value of a few, each a row of its own that is pressed whole: `options`, under `headings` (each a title before the
 *  option whose value is its `first`), the one whose value is `value` checked and focused as the list opens; A or a click
 *  calls onPick. `focusKey`: each button's is `<focusKey>:<value>`; `help`: shown for each. A picker page is a SubPage
 *  holding one */
export function PickList(p: {
  options: readonly { readonly value: number; readonly label: string }[];
  headings?: readonly { readonly label: string; readonly first: number }[]; value?: number;
  onPick?: (value: number) => void; focusKey?: string; help?: string; disabled?: boolean;
}): UiNode {
  const heads = new Map((p.headings ?? []).map((h) => [h.first, h.label]));
  const out: UiNode[] = [];
  let title: string | null = null;
  let rows: UiNode[] = [];
  const flush = () => {
    if (title === null)
      out.push(...rows);
    else
      out.push(<Section key={`@pick:${title}`} title={title} collapsible={false}>{rows}</Section>);
    rows = [];
  };
  for (const o of p.options) {
    const head = heads.get(o.value);
    if (head !== undefined) {
      flush();
      title = head;
    }
    const chosen = o.value === p.value;
    rows.push(
      <Button key={o.value} variant="row" label={o.label} help={p.help} disabled={p.disabled} autoFocus={chosen || undefined}
        focusKey={p.focusKey === undefined ? undefined : `${p.focusKey}:${o.value}`} onPress={() => p.onPick?.(o.value)}>
        <Text style={s.pickName}>{o.label}</Text>
        {chosen ? <Icon name="check" style={s.pickMark} /> : null}
      </Button>,
    );
  }
  flush();
  return <>{out}</>;
}

/** One row of a Checklist, by its `key` (its focus key too): a thing had or not (`check`), a count along a Slider
 *  (`count`, set as a drag ends), one of its `levels` (`level`, by index), or disabled `text` */
type ChecklistItem =
  & { readonly key: string; readonly label: string; readonly help?: string; readonly disabled?: boolean;
    readonly autoFocus?: boolean }
  & (
    | { readonly kind: "check"; readonly value: boolean }
    | { readonly kind: "count"; readonly value: number; readonly min?: number; readonly max: number;
      readonly step?: number }
    | { readonly kind: "level"; readonly value: number; readonly levels: readonly string[] }
    | { readonly kind: "text"; readonly text: string }
  );

interface ChecklistRowProps {
  readonly item: ChecklistItem;
  readonly onChange: (key: string, value: number) => void;
}

/** The same row to draw: each part of the item equal, a `levels` list by its texts */
function sameRow(a: Readonly<ChecklistRowProps>, b: Readonly<ChecklistRowProps>): boolean {
  const x = a.item as unknown as Record<string, unknown>;
  const y = b.item as unknown as Record<string, unknown>;
  const keys = Object.keys(y);
  return a.onChange === b.onChange && keys.length === Object.keys(x).length && keys.every((k) => {
    const v = x[k], w = y[k];
    return Array.isArray(v) && Array.isArray(w)
      ? v.length === w.length && v.every((t, i) => t === w[i]) : Object.is(v, w);
  });
}

const ChecklistRow = memo(function ChecklistRow({ item, onChange }: ChecklistRowProps): UiNode {
  const common = { label: item.label, focusKey: item.key, help: item.help, disabled: item.disabled,
    autoFocus: item.autoFocus };
  if (item.kind === "check")
    return <Checkbox {...common} value={item.value} onChange={(on) => onChange(item.key, on ? 1 : 0)} />;
  if (item.kind === "text")
    return (
      <Field label={item.label}>
        <Button {...common} variant="secondary" disabled>{item.text}</Button>
      </Field>
    );
  return (
    <Field label={item.label}>
      {item.kind === "count" ? (
        <Slider {...common} value={item.value} min={item.min ?? 0} max={item.max} step={item.step ?? 1} unit=""
          commitOnRelease onChange={(v) => onChange(item.key, Math.round(v))} />
      ) : (
        <Choice {...common} options={item.levels} value={item.value} onChange={(i) => onChange(item.key, i)} />
      )}
    </Field>
  );
}, sameRow);

/** What a player has, a row each, under headings: `sections`, each its `title` (none: its rows alone; `id`: what its
 *  shut state is kept by) and its items. onChange(key, value) as the player changes a row: a check's 1 or 0, a count, a
 *  level's index. Only a row whose item changed is drawn again */
export function Checklist(p: {
  sections: readonly { readonly title?: string; readonly id?: string; readonly items: readonly ChecklistItem[] }[];
  onChange?: (key: string, value: number) => void;
}): UiNode {
  const change = useRef(p.onChange);
  change.current = p.onChange;
  const [onChange] = useState(() => (key: string, value: number) => change.current?.(key, value));
  const out: UiNode[] = [];
  for (const sec of p.sections) {
    if (!sec.items.length)
      continue;
    const rows = sec.items.map((item) => <ChecklistRow key={item.key} item={item} onChange={onChange} />);
    if (sec.title === undefined)
      out.push(...rows);
    else {
      out.push(
        <Section key={`@check:${sec.id ?? sec.title}`} id={sec.id} title={sec.title}
          reveal={sec.items.some((item) => item.autoFocus === true)}>{rows}</Section>,
      );
    }
  }
  return <>{out}</>;
}

/** Keys on the screen, for typing with a controller or the pointer: `layouts`, each a list of rows of characters, the
 *  first shown and a key going to the next when there are more; onKey(character) as one is pressed (a space too),
 *  onDelete for the last one's removal. `focusKey`: each key's is `<focusKey>:<character>` */
export function ScreenKeyboard(p: {
  layouts: readonly (readonly string[])[]; onKey: (character: string) => void; onDelete: () => void;
  spaceLabel: string; deleteLabel: string; focusKey?: string; style?: StyleRef;
}): UiNode {
  const [at, setAt] = useState(0);
  const rows = p.layouts[at % Math.max(p.layouts.length, 1)] ?? [];
  const next = p.layouts.length > 1 ? p.layouts[(at + 1) % p.layouts.length] : undefined;
  // (what the next layout types, by its second row's first letters: "qwe", "йцу")
  const switchTo = next ? [...(next[1] ?? next[0] ?? "")].slice(0, 3).join("") : "";
  const base = p.focusKey ?? "@keys";
  const key = (id: string, label: string, onPress: () => void, wide = false) => (
    <Pressable key={id} style={wide ? [s.keyCap, s.keyWide] : s.keyCap} label={label} focusKey={`${base}:${id}`}
      onPress={onPress}>
      <Text maxLines={1}>{label}</Text>
    </Pressable>
  );
  return (
    <Box style={withStyle(s.keys, p.style)}>
      {rows.map((row, i) => (
        <Box key={`${at}:${i}`} style={s.keyRow}>{[...row].map((c) => key(c, c, () => p.onKey(c)))}</Box>
      ))}
      <Box style={s.keyRow}>
        {next ? key("@layout", switchTo, () => setAt(at + 1), true) : null}
        {key("@space", p.spaceLabel, () => p.onKey(" "), true)}
        {key("@delete", p.deleteLabel, p.onDelete, true)}
      </Box>
    </Box>
  );
}

const LATIN: readonly (readonly string[])[] = [["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"]];

/** A search over a list or a menu: a text field, typed into with the keyboard (Enter calls onSubmit), and beside it a
 *  button that shows a ScreenKeyboard under them, to type with a controller or the pointer. A page's focus does not
 *  start on it: Up from the first row reaches it. `focusKey` (default "@search") starts "@search", which says so */
export function SearchField(p: {
  value: string; onChange: (value: string) => void; onSubmit?: (value: string) => void; label: string;
  placeholder?: string; help?: string; keyboardLabel: string; spaceLabel: string; deleteLabel: string;
  layouts?: readonly (readonly string[])[]; focusKey?: string; style?: StyleRef;
}): UiNode {
  const [keys, setKeys] = useState(false);
  const base = p.focusKey ?? "@search";
  return (
    <Box style={withStyle(s.search, p.style)}>
      <Box style={s.searchRow}>
        <Icon name="search" style={s.searchIcon} />
        <Box style={s.searchText}>
          <TextInput style={s.searchInput} label={p.label} help={p.help} focusKey={base} value={p.value}
            placeholder={p.placeholder} maxLength={64} onChange={p.onChange} onSubmit={p.onSubmit} />
        </Box>
        <Button variant="ghost" style={s.searchButton} label={p.keyboardLabel} help={p.keyboardLabel} focusKey={`${base}:keys`}
          onPress={() => setKeys(!keys)}>
          ABC
        </Button>
      </Box>
      {keys ? (
        <ScreenKeyboard layouts={p.layouts ?? LATIN} focusKey={`${base}:key`} spaceLabel={p.spaceLabel}
          deleteLabel={p.deleteLabel} onKey={(c) => p.onChange(p.value + c)}
          onDelete={() => p.onChange([...p.value].slice(0, -1).join(""))} />
      ) : null}
    </Box>
  );
}

/** Letters that fold to others and that no decomposition reaches */
const PLAIN: Readonly<Record<string, string>> = { "ł": "l", "ø": "o", "đ": "d", "ß": "ss", "æ": "ae", "œ": "oe" };

/** A text as a search compares it: in lower case, its accents off */
function folded(text: string): string {
  // (hyphens dropped: "antialiasing" finds "Anti-aliasing", as "anti aliasing" does)
  const low = text.toLowerCase().replace(/-/g, "");
  // (plain ASCII, most of what is searched: nothing to take off)
  return /[^\x00-\x7f]/.test(low)
    ? low.normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/[łøđßæœ]/g, (c) => PLAIN[c] ?? c) : low;
}

/** An item as a search compares it, kept with the item: folded once, not at each letter typed (again when its texts
 *  changed) */
interface Folded {
  readonly of: readonly [string, string | undefined, string | undefined];
  readonly label: string;
  readonly named: string;
  readonly all: string;
}
const foldedItems = new WeakMap<object, Folded>();
function foldedItem(item: { readonly label: string; readonly keywords?: string; readonly help?: string }): Folded {
  let f = foldedItems.get(item);
  if (!f || f.of[0] !== item.label || f.of[1] !== item.keywords || f.of[2] !== item.help) {
    const label = folded(item.label);
    const named = `${label} ${folded(item.keywords ?? "")}`;
    f = { of: [item.label, item.keywords, item.help], label, named, all: `${named} ${folded(item.help ?? "")}` };
    foldedItems.set(item, f);
  }
  return f;
}

/** The items `query` finds, the best first: those whose label starts with it, then whose label has every word of it,
 *  then label and `keywords` together, then with `help` too; case, accents and hyphens aside. An empty query finds nothing;
 *  items as good keep their order */
export function searchItems<T extends { readonly label: string; readonly keywords?: string; readonly help?: string }>(
  query: string, items: readonly T[]): T[] {
  return searchRanks(query, items).flat();
}

/** What searchItems finds, by rank: the four lists it joins, in its order (label starting with it, label, label and
 *  `keywords`, with `help`) */
export function searchRanks<T extends { readonly label: string; readonly keywords?: string; readonly help?: string }>(
  query: string, items: readonly T[]): T[][] {
  const ranks: T[][] = [[], [], [], []];
  const whole = folded(query).trim();
  const words = whole.split(/\s+/).filter((w) => w !== "");
  if (!words.length)
    return ranks;
  const has = (text: string) => {
    for (const w of words)
      if (!text.includes(w))
        return false;
    return true;
  };
  for (const item of items) {
    const { label, named, all } = foldedItem(item);
    // (the widest text first: most items are not found, and are looked through once)
    if (has(all))
      ranks[label.startsWith(whole) ? 0 : has(label) ? 1 : has(named) ? 2 : 3]!.push(item);
  }
  return ranks;
}

// (a handle's six dots)
const Grip = memo(function Grip(p: { held: boolean }): UiNode {
  const dot = [s.reorderDot, p.held ? s.reorderDotHeld : null];
  return (
    <Box style={s.reorderHandle} part="handle">
      {[0, 1, 2].map((row) => <Box key={row} style={s.reorderDots}><Box style={dot} /><Box style={dot} /></Box>)}
    </Box>
  );
});

/** A list the player puts in order, a row each with a drag handle before it. The pointer drags a row by its handle; with
 *  the focus in a row, Ctrl+Space or the controller's Y grabs it, Up and Down move it, Enter, Space or Y drop it and
 *  Esc or B put it back (the UI's own: a Box's onReorder). onReorder(from, to) once a row is dropped at another place:
 *  give `items` in that order then (the rows stay where they were dropped for a moment, and go back if you do not).
 *  `split`: the items before this index and those from it on are ordered apart, none dragged or moved across.
 *  `words`: what the controller bar says, in the mod's language. `disabled` (or one item alone): no handles */
export function ReorderList<T>(p: {
  items: readonly T[]; keyOf: (item: T) => string; render: (item: T, index: number) => UiNode;
  onReorder: (from: number, to: number) => void;
  words: { readonly grab: string; readonly move: string; readonly drop: string; readonly cancel: string };
  split?: number; disabled?: boolean; style?: StyleRef;
}): UiNode {
  const [grabbed, setGrabbed] = useState(-1);
  const on = !p.disabled && p.items.length > 1;
  // (turned off while a row is held: the engine ends the hold, and no one is left to tell)
  useEffect(() => { if (!on) setGrabbed(-1); }, [on]);
  const idle: readonly Hint[] = [{ action: "grab", label: p.words.grab }];
  const holding: readonly Hint[] = [
    { action: "updown", label: p.words.move }, { action: "confirm", label: p.words.drop },
    { action: "back", label: p.words.cancel }, { action: "grab", label: p.words.drop },
  ];
  return (
    <Box style={withStyle(s.reorder, p.style)} reorderSplit={p.split} onGrab={on ? setGrabbed : undefined}
      onReorder={on ? (m: { from: number; to: number }) => p.onReorder(m.from, m.to) : undefined}>
      {p.items.map((item, i) => {
        const held = on && grabbed === i;
        return (
          <Box key={p.keyOf(item)} style={held ? [s.reorderItem, s.reorderHeld] : s.reorderItem}
            hints={on ? held ? holding : idle : undefined}>
            {on ? <Grip held={held} /> : null}
            <Box style={s.reorderBody}>{p.render(item, i)}</Box>
          </Box>
        );
      })}
    </Box>
  );
}
