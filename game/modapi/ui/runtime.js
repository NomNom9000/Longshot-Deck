// longshot/ui and longshot/ui/jsx-runtime: Longshot's own reconciler for mods' UI (Modding API spec 11), in JavaScript,
// run inside each mod's own runtime. It is the source of truth for both places it runs:
//
//   - the game: the script engine (game/crates/script, modules.rs) evaluates it in the mod's QuickJS context the first
//     time the mod imports "longshot/ui" or its jsx-runtime;
//   - the fake game (`Longshot.exe mod test`): the same file, run on the game's own engine over a fake game
//     (game/crates/modtool/src/testing_game/).
//
// It is one function expression (no `;` after it), called once a mod with:
//
//   native  the host's part (game/crates/script/src/natives.rs, the "ui" group): commit(ops) -> bool, notify(text, key,
//           seconds) (a notice, api::services::notices; key and seconds null for none), onEvents(fn),
//           frameCpuMs() (the mod's script CPU this frame so far, the render slice's; null: the wall clock),
//           sliceFibers() (the fake game's slice in components, 0 in the game), requestFlush(fn) (fn called once at the
//           end of this frame's update round), settings ({get(id), set(id, value), onChange(fn), spec(id)}:
//           longshot/settings' get and set, fn subscribed to its changed event, called with its payload { id, by }, and
//           a declared setting's description as JSON text for <SettingRow>, "null" for an id its manifest does not
//           declare), measure(text, style, def), hideGameHud(), showActionPrompt(button, command), project(x, y, z) -> { x, y, visible, depth } or null
//           (ui.project's: the host's projection of this frame's view), screen() -> { width, height, scale } or null
//           (the picture UI last laid out) and actorRef(v) -> [id, generation] or null (an
//           Actor handle's, for a World's at)
//   api     { game, longshot, permissions }: the mod's own (frozen) objects of the modules "longshot/game", "longshot"
//           and "longshot/permissions" (its has(): a surface's permission is asked before a root is mounted)
//
// and returns { "longshot/ui": ..., "longshot/ui/jsx-runtime": ... }: the modules' objects by specifier, frozen, whose
// own members are their exports (and the object itself their default).
//
// Its elements are UI's primitives (Box, Text, Pressable, List ...; game/DESIGN.md, "The mods' UI in Rust"), its nodes
// take interned styles (styles(), the "style" op) and its batches go to UI's host (api::services::ui).
//
// Handlers never cross to the host: a node's "onPress" is sent as true, the function stays here. The host checks every
// batch whole (game/crates/ui's ops and shadow; the wire format is game/DESIGN.md's).
// Nothing here comes from the game.
(function longshotUi(native, api) {
  "use strict";
  // (the built-ins it uses, taken once: the mod's own code runs later and may put its own names on its global)
  const ObjectC = Object, ArrayC = Array, ErrorC = Error, TypeErrorC = TypeError, JSONC = JSON, MapC = Map, SetC = Set,
    WeakSetC = WeakSet, WeakMapC = WeakMap, DateNow = Date.now, StringC = String, SymbolC = Symbol,
    RangeErrorC = RangeError, MathC = Math, Float32ArrayC = Float32Array, Float64ArrayC = Float64Array, Uint8ArrayC = Uint8Array;
  const freezeOne = ObjectC.freeze, isArray = ArrayC.isArray, is = ObjectC.is, keysOf = ObjectC.keys,
    hasOwn = ObjectC.prototype.hasOwnProperty, define = ObjectC.defineProperty, protoOf = ObjectC.getPrototypeOf,
    OBJECT_PROTO = ObjectC.prototype;
  const DISPOSE = typeof SymbolC.dispose === "symbol" ? SymbolC.dispose : null;
  const symbolFor = SymbolC.for, stringifyJSON = JSONC.stringify;
  const LABEL = "longshot/ui";
  const game = api.game, L = api.longshot, P = api.permissions;
  // (each surface's permission, spec 11.6: the host refuses a mount without it, so it is asked here first and the mod gets
  //  a PermissionError naming it; a slot is drawn in another mod's surface, and takes any of the three)
  // (World is drawn in the scene by the world layer, tested against its depth: gfx.world's, docs/modding/ui.md "World";
  //  a debug page is a page of the mod's the player opens from the Mods tab, as its settings page: ui.settings's)
  // (a map root is drawn over the game's map screens as a HUD root is over the game: ui.hud's)
  const PERMISSION_OF = { hud: "ui.hud", window: "ui.window", settings: "ui.settings", debug: "ui.settings",
    pause: "ui.pausemenu", world: "gfx.world", map: "ui.hud" };
  const UI_PERMISSIONS = ["ui.hud", "ui.window", "ui.settings"];
  const MAX_ID = 2147483647;
  const RENDER_PASSES = 50;   // re-renders of one flush before it is called an update loop
  // A flush renders until the mod's script has run SLICE_CPU_MS of CPU this frame (native frameCpuMs: what the frame's
  // 2 ms warning counts, every callback of the frame and the flush's reads included), looked at every SLICE_LOOK
  // renders: past it, a component still to render (made, or given new props) renders at the next flush, its host nodes
  // as they were till then, so a page built whole, or a big tree drawn again, takes a few frames, the frame (with its
  // commit, its effects and the collector after the slice) kept well under the warning. Each flush renders at least one fiber, so it
  // always gets there. (Where frameCpuMs is null, the wall clock's whole ms: SLICE_MS of it.)
  const SLICE_CPU_MS = 0.5, SLICE_LOOK = 2, SLICE_MS = 1;   // (a frame's script under 1 ms with its commit)
  // While the player waits on what is rendered (just after the player's input reached the mod's UI, or a window
  // opened), a slice is BURST_CPU_MS: over twice the work a frame, the commit and effects after it still under the
  // 2 ms warning (1.5 ms reached it in the game). For BURST_MS after the last input or opening (30
  // frames at 60 per second), or until nothing is left to render, whichever is first.
  const BURST_CPU_MS = 1.2, BURST_MS = 500;
  const BY_CPU = typeof native.frameCpuMs() === "number";
  // (under mod test's fake game, a count of components instead (native sliceFibers, 0 in the game): the wall clock's
  //  2 ms is stretched by a busy PC, so a test's page took more frames there; a count is the same on every PC)
  const SLICE_FIBERS = native.sliceFibers();

  // ---- elements ----

  // (one marker for both instances, old and next: an element TSX made through either jsx-runtime is an element of both)
  const ELEMENT = symbolFor("longshot/ui element");
  const FRAGMENT = symbolFor("longshot/ui fragment");
  const DRAW = SymbolC("longshot/ui draw");   // (a Canvas's draw list, made when it renders: sent as the "draw" op)
  const CANVAS = SymbolC("longshot/ui canvas");   // (a Canvas's handle, useCanvas's: never sent)
  const HOST = new MapC();    // the element components -> the host's element name

  function element(type, props, key) {
    if (typeof type !== "function")
      throw new TypeErrorC("longshot/ui: an element's type is a component (a function), such as Text or your own; "
        + "it was " + (type === null ? "null" : typeof type) + (typeof type === "string" ? " \"" + type + "\" (there "
        + "are no tag names: import the element, such as Row, from \"longshot/ui\")" : ""));
    const el = { type, props: props === null || props === undefined ? {} : props, key: key === undefined ? null : key };
    el[ELEMENT] = true;
    return el;
  }
  const isElement = (v) => v !== null && typeof v === "object" && v[ELEMENT] === true;

  /** h(type, props, ...children): what JSX compiles to without the automatic runtime, and for plain JavaScript. */
  function h(type, props, ...children) {
    let p = props === null || props === undefined ? {} : props, key = null;
    if (hasOwn.call(p, "key") || children.length) {
      const copy = {};
      for (const k of keysOf(p))
        if (k === "key")
          key = p.key;
        else
          copy[k] = p[k];
      if (children.length)
        copy.children = children.length === 1 ? children[0] : children;
      p = copy;
    }
    return element(type, p, key === undefined ? null : key);
  }

  /** The automatic runtime's jsx and jsxs (TypeScript's "jsx": "react-jsx"): the props hold the children. */
  function jsx(type, props, key) {
    return element(type, props, key === undefined ? null : key);
  }

  function Fragment(props) {
    return props.children;
  }
  Fragment[FRAGMENT] = true;
  /** Either instance's Fragment (TSX's <>...</> is the old jsx-runtime's) */
  const isFragment = (t) => t === Fragment || (typeof t === "function" && t[FRAGMENT] === true);

  const componentName = (fn) => (fn && (fn.displayName || fn.name)) || "Anonymous";

  // ---- the fibers: one per element in a mounted tree ----
  //
  // kind: HOST (a node of the host's: an element such as Row, or a string's Text), COMPONENT (a function), ROOT (a mount)

  const HOST_F = 1, COMPONENT_F = 2, ROOT_F = 3;
  let fiberSerial = 0;

  function newFiber(kind, type, key, props, parent) {
    return {
      kind, type, key, props, parent, kids: [],
      root: parent ? parent.root : null,
      depth: parent ? parent.depth + 1 : 0,
      serial: ++fiberSerial,
      alive: true, dirty: false,
      // host: the node's id, its element's name, the props sent, its handlers, its text, its children's ids
      id: 0, host: null, sent: null, handlers: null, text: null, hostKids: [], drawn: null,
      styles: null,   // (the style ids it names, counted: holdStyles)
      styleIn: undefined, styleRef: null,   // (its last style prop and that prop's ref: hostProps)
      // component: its hooks
      hooks: null,
    };
  }

  // ---- the state of the mod's UI ----

  const nodes = new MapC();       // node id -> host fiber
  const dirty = new SetC();       // fibers to render again
  const hostStale = new SetC();   // useHost hooks an event or a (re)subscription marked, read at the next flush
  const deferred = new SetC();    // components left for the next flush, the slice spent (rendered then, as dirty)
  let sliceEnd = 0;
  let sliceRenders = 0;   // (the components rendered in this slice: SLICE_FIBERS's count)
  let sliceLooked = 0, sliceSpent = false;   // (BY_CPU: the renders at the last look at the frame's CPU, and its answer)
  let sliceCpuMs = SLICE_CPU_MS;   // (this flush's slice: SLICE_CPU_MS, or BURST_CPU_MS while the player waits)
  let burstUntil = 0;   // (DateNow's time the bigger slice ends at; 0 none)
  const roots = new SetC();       // live mounts
  const pauseBodies = new MapC(); // one root per local page id, including mounts awaiting their first flush
  const mountDirty = new SetC();  // mounts whose surface state changes (open, close)
  const gameWatchers = new SetC(); // useGame hooks: {fiber, hook}
  const frameWatchers = new SetC(); // useFrame hooks
  const settingWatchers = new SetC(); // useSetting hooks
  let nextId = 1;
  let ops = [];
  // (the batch's numbers: its canvases' bulk commands' typed arrays, sent beside it as one Float32Array)
  let blobParts = [], blobLen = 0;
  /** A Canvas's draw op, its list's numbers (`list.blob`) put after the batch's */
  function pushDraw(f, list) {
    if (list && list.blob) {
      ops.push(["draw", f.id, list, blobLen]);
      blobParts.push(list.blob);
      blobLen += list.blob.length;
    } else
      ops.push(["draw", f.id, list || []]);
  }
  /** The batch's numbers, one Float32Array (each part copied natively), or null; the parts taken */
  function takeBlob() {
    if (!blobLen)
      return null;
    const b = new Float32ArrayC(blobLen);
    let at = 0;
    for (const part of blobParts) {
      b.set(part, at);
      at += part.length;
    }
    blobParts = [];
    blobLen = 0;
    return new Uint8ArrayC(b.buffer);   // (its bytes: what crosses to the game as a batch's numbers)
  }
  let effects = [];               // fibers with effects to run after the commit, children first
  let cleanups = [];              // cleanups of unmounted fibers' effects, to run after the commit
  let errors = [];                // errors of this flush, thrown (the first) once it is over
  let flushRequested = false, flushing = false, wired = false, resync = false;
  let updateSub = null, frameSub = null, settingsWired = false;

  const wrapped = new WeakSetC();

  // ---- styles (docs/modding/ui.md, Styles) ----
  //
  // A definition is interned once, by its canonical JSON (its keys sorted), as one id of the mod's: styles() returns the
  // ids, and a node's style prop names them (or gives a plain object, interned the same way on the fly). Each is sent as
  // ["style", sid, def] before the first op of a batch that names it, and again after a reset (the host forgets them all
  // with it). A style is never changed. Those of styles() are kept for the run; one interned from a plain object on the
  // fly is counted by the nodes that name it, and let go (["unstyle", sid], at the end of the flush) once none does, so
  // a style made anew for each value of a number does not fill the 4096 a mod may hold (the host's cap).

  // (the keys are the fields' own names, camelCase, of what UI resolves a style into (game/DESIGN.md, "Styles"): taffy's
  //  Style for the layout, parley's text properties, and its visual's; the sides are taffy's physical ones)
  const STYLE_PROPS = ["display", "boxSizing", "position", "direction", "overflow", "inset", "margin", "padding", "border",
    "size", "minSize", "maxSize", "aspectRatio", "alignItems", "alignSelf", "justifyItems", "justifySelf", "alignContent",
    "justifyContent", "gap", "flexDirection", "flexWrap", "flexBasis", "flexGrow", "flexShrink", "gridTemplateRows",
    "gridTemplateColumns", "gridAutoFlow", "gridRow", "gridColumn", "color", "fontSize", "fontWeight", "fontStyle",
    "lineHeight", "letterSpacing", "wordSpacing", "font", "fontVariantNumeric", "textAlign", "textWrapMode", "background", "borderColor",
    "borderRadius",
    "boxShadow", "opacity", "accent", "translate", "scale", "rotate", "transition", "enter", "exit", "drift"];
  const STYLE_STATES = ["hover", "focus", "press", "selected", "disabled", "keys"];
  // (CSS's names a mod may reach for, and UI's)
  const STYLE_HINTS = { width: "size: { width }", height: "size: { height }", minWidth: "minSize: { width }",
    maxWidth: "maxSize: { width }", minHeight: "minSize: { height }", maxHeight: "maxSize: { height }",
    paddingLeft: "padding: { left }", paddingRight: "padding: { right }", paddingTop: "padding: { top }",
    paddingBottom: "padding: { bottom }", marginLeft: "margin: { left }", marginRight: "margin: { right }",
    marginTop: "margin: { top }", marginBottom: "margin: { bottom }", left: "inset: { left }", right: "inset: { right }",
    top: "inset: { top }", bottom: "inset: { bottom }", backgroundColor: "background", borderWidth: "border",
    radius: "borderRadius", shadow: "boxShadow", grow: "flexGrow", shrink: "flexShrink", basis: "flexBasis",
    wrap: "flexWrap", justify: "justifyContent", align: "alignItems", rowGap: "gap: { height }",
    columnGap: "gap: { width }", textWrap: "textWrapMode" };
  const ALIGN_ITEMS = ["start", "end", "flexStart", "flexEnd", "center", "baseline", "stretch"];
  const ALIGN_CONTENT = ["start", "end", "flexStart", "flexEnd", "center", "stretch", "spaceBetween", "spaceAround",
    "spaceEvenly"];
  const STYLE_ENUMS = {
    display: ["flex", "grid", "block", "none"], boxSizing: ["borderBox", "contentBox"], position: ["relative", "absolute"],
    direction: ["ltr", "rtl"], alignItems: ALIGN_ITEMS, alignSelf: ["auto", ...ALIGN_ITEMS], justifyItems: ALIGN_ITEMS,
    justifySelf: ["auto", ...ALIGN_ITEMS], alignContent: ALIGN_CONTENT, justifyContent: ALIGN_CONTENT,
    flexDirection: ["row", "column", "rowReverse", "columnReverse"], flexWrap: ["noWrap", "wrap", "wrapReverse"],
    gridAutoFlow: ["row", "column", "rowDense", "columnDense"], fontStyle: ["normal", "italic"],
    textAlign: ["start", "end", "left", "right", "center", "justify"], textWrapMode: ["wrap", "noWrap"],
    font: ["ui", "game"], fontVariantNumeric: ["normal", "tabular"],
  };
  const OVERFLOW = ["visible", "clip", "hidden", "scroll"];
  const STYLE_COLORS = ["background", "borderColor", "accent", "color"];
  const STYLE_NUMBERS = ["flexGrow", "flexShrink", "aspectRatio", "opacity", "letterSpacing", "wordSpacing", "scale", "rotate"];
  const STYLE_SIDES = ["inset", "margin", "padding", "border"];
  const STYLE_SIZES = ["size", "minSize", "maxSize", "gap"];
  const TOKEN = /^\$[A-Za-z][A-Za-z0-9]*(?:\.[A-Za-z0-9]+)?$/;
  const LENGTH_TEXT = /^(?:-?\d+(?:\.\d+)?%|auto|\$[A-Za-z][A-Za-z0-9]*(?:\.[A-Za-z0-9]+)?)$/;
  const MAX_STYLES = 4096, MAX_STYLE_BYTES = 4096;
  const styleIds = new MapC();   // canonical JSON -> sid
  const frozenText = new WeakMapC();   // a deep-frozen definition -> its canonical JSON (it never changes)
  const styleDefs = new MapC();  // sid -> its definition (canonical)
  const styleSent = new SetC();  // the sids the host has, since the last reset
  const styleAt = new MapC();    // sid -> the index of its "style" op in this flush's ops (a torn-down root drops it)
  const styleText = new MapC();  // sid -> its canonical JSON (its key in styleIds)
  const styleKept = new SetC();  // the sids of styles(): never let go
  const styleUsers = new MapC(); // sid -> how many host nodes name it (the others' only)
  const styleIdle = new SetC();  // sids whose count fell to 0 (or never rose): let go at the flush's end if still so
  let nextStyle = 1;

  /** v as a style's value: plain JSON (finite numbers, text, booleans, null, arrays and plain objects of them), an
   *  object's keys sorted, so two equal definitions are one text */
  function canon(v, where, depth) {
    if (v === null || typeof v === "string" || typeof v === "boolean")
      return v;
    if (typeof v === "number") {
      if (!finite(v))
        throw new TypeErrorC(where + " is a finite number (it was " + v + ")");
      return v;
    }
    if (depth > 4 || typeof v !== "object" || !plain(v))
      throw new TypeErrorC(where + " is a plain value: a number, text, true or false, or an array or object of them");
    if (isArray(v))
      return v.map((x, i) => canon(x, where + "[" + i + "]", depth + 1));
    const out = {};
    for (const k of keysOf(v).sort())
      if (v[k] !== undefined)
        out[k] = canon(v[k], where + "." + k, depth + 1);
    return out;
  }

  const isColor = (v) => typeof v === "string" && (HEX.test(v) || TOKEN.test(v) || v === "transparent");
  const isLength = (v) => finite(v) || (typeof v === "string" && LENGTH_TEXT.test(v));

  /** One property's value checked for its shape (its range is the host's to check) */
  function styleValue(k, v, where) {
    const bad = (what) => {
      throw new TypeErrorC(where + "." + k + " is " + what + " (it was " + stringifyJSON(v) + ")");
    };
    if (v === null)
      return;
    const keysIn = (o, allowed, what) => {
      if (typeof o !== "object" || isArray(o))
        bad(what);
      for (const sk of keysOf(o))
        if (!allowed.includes(sk))
          bad(what + ": it has no \"" + sk + "\"");
    };
    const lengthOr = (x, keys, what) => {
      if (isLength(x))
        return;
      keysIn(x, keys, what);
      for (const sk of keysOf(x))
        if (!isLength(x[sk]))
          bad(what + " whose " + sk + " is a length");
    };
    if (hasOwn.call(STYLE_ENUMS, k)) {
      if (!STYLE_ENUMS[k].includes(v))
        bad(STYLE_ENUMS[k].map((x) => "\"" + x + "\"").join(", "));
    } else if (STYLE_COLORS.includes(k)) {
      if (!isColor(v))
        bad("a colour: \"#rrggbb\", \"#rrggbbaa\", \"transparent\" or a theme token such as \"$accent\"");
    } else if (STYLE_NUMBERS.includes(k)) {
      if (!finite(v))
        bad("a number");
    } else if (STYLE_SIDES.includes(k)) {
      lengthOr(v, ["left", "right", "top", "bottom"], "a length, or { left, right, top, bottom }");
    } else if (STYLE_SIZES.includes(k)) {
      lengthOr(v, ["width", "height"], "a length, or { width, height }");
    } else if (k === "overflow") {
      if (!OVERFLOW.includes(v)) {
        keysIn(v, ["x", "y"], "\"visible\", \"clip\", \"hidden\", \"scroll\", or { x, y } of them");
        for (const sk of keysOf(v))
          if (!OVERFLOW.includes(v[sk]))
            bad("{ x, y } of \"visible\", \"clip\", \"hidden\" or \"scroll\"");
      }
    } else if (k === "fontWeight") {
      if (!finite(v) && v !== "normal" && v !== "bold")
        bad("100 to 900, \"normal\" or \"bold\"");
    } else if (k === "lineHeight") {
      if (!finite(v)) {
        keysIn(v, ["px"], "a multiple of the size, or { px }");
        if (!finite(v.px))
          bad("{ px } a number");
      }
    } else if (k === "boxShadow") {
      keysIn(v, ["x", "y", "blur", "spread", "color"], "{ x, y, blur, spread, color } (or null: none)");
      if (v.color !== undefined && !isColor(v.color))
        bad("{ x, y, blur, spread, color } with a colour");
    } else if (k === "borderRadius") {
      lengthOr(v, ["topLeft", "topRight", "bottomRight", "bottomLeft"],
        "a length, or { topLeft, topRight, bottomRight, bottomLeft }");
    } else if (k === "gridTemplateColumns" || k === "gridTemplateRows") {
      const track = (x) => finite(x) || x === "auto" || (typeof x === "string" && /^\d+(?:\.\d+)?fr$/.test(x));
      if (!(finite(v) || (isArray(v) && v.length && v.every(track))))
        bad("a count of equal tracks, or an array of tracks (n, \"nfr\", \"auto\")");
    } else if (k === "gridRow" || k === "gridColumn") {
      keysIn(v, ["start", "end", "span"], "{ start, end } lines or { span }");
    } else if (k === "translate") {
      keysIn(v, ["x", "y"], "{ x, y }, virtual px");
      for (const sk of keysOf(v))
        if (!finite(v[sk]))
          bad("{ x, y } of numbers");
    } else if (k === "transition") {   // (each property's timing: the host reads them, docs/modding/ui.md, Animation)
      if (!finite(v))
        keysIn(v, ["all", "opacity", "background", "color", "borderColor", "translate", "scale", "size", "rotate"],
          "seconds, or { <property>: seconds or { duration, delay, easing } }");
    } else if (k === "drift") {   // (a move at a constant speed the host steps every present: docs/modding/ui.md, Animation)
      keysIn(v, ["x", "y", "since", "repeat"], "{ x, y, since, repeat: { every } }");
      for (const sk of ["x", "y", "since"])
        if (v[sk] !== undefined && !finite(v[sk]))
          bad("{ x, y, since } of numbers");
      if (v.repeat !== undefined) {
        keysIn(v.repeat, ["every"], "{ repeat: { every } }, ms");
        if (!finite(v.repeat.every))
          bad("{ repeat: { every } } of a number");
      }
    } else if (k === "enter" || k === "exit") {
      keysIn(v, ["opacity", "translate", "scale", "duration", "delay", "easing"],
        "{ opacity, translate, scale, duration, delay, easing }");
    } else if (!isLength(v)) {
      bad("a length: virtual px, \"n%\", \"auto\" or a size token such as \"$space.2\"");
    }
  }

  /** A style's definition (or a state's block of it) checked for its keys and its values' shapes */
  function styleBlock(def, where, inState) {
    for (const k of keysOf(def)) {
      const v = def[k];
      if (STYLE_STATES.includes(k)) {
        if (inState)
          throw new TypeErrorC(where + "." + k + ": a state's block holds properties only (states do not nest)");
        if (v === null || typeof v !== "object" || isArray(v))
          throw new TypeErrorC(where + "." + k + " is an object of the properties that apply while it is " + k
            + (k === "press" ? "ed" : k === "focus" ? "ed" : ""));
        styleBlock(v, where + "." + k, true);
        continue;
      }
      if (!STYLE_PROPS.includes(k))
        throw new TypeErrorC(where + " has no property \"" + k + "\"" + (hasOwn.call(STYLE_HINTS, k)
          ? ": it is " + STYLE_HINTS[k] + " (UI's keys are taffy's, parley's and its visual's own names)"
          : " (the properties are in docs/modding/ui.md, Styles)"));
      styleValue(k, v, where);
    }
  }

  /** A definition's id: the one it has, or a new one */
  function intern(def, where) {
    if (def === null || typeof def !== "object" || isArray(def) || !plain(def))
      throw new TypeErrorC(where + " is a style: an object of properties (and of states' blocks)");
    // (a frozen definition, all the way down, never changes: its canonical text is kept by the object, so one the kit
    //  or a mod makes once and names again is not written again each render)
    let text = frozenText.get(def);
    if (text === undefined) {
      text = stringifyJSON(canon(def, where, 0));
      if (deepFrozen(def, 0))
        frozenText.set(def, text);
    }
    const had = styleIds.get(text);
    if (had !== undefined)   // (checked when it was first interned: the same text is the same definition)
      return had;
    const c = canon(def, where, 0);
    styleBlock(c, where, false);
    if (text.length > MAX_STYLE_BYTES)
      throw new RangeErrorC(where + ": a style's definition is at most " + MAX_STYLE_BYTES + " bytes: split it into two "
        + "styles a node names together (style={[a, b]})");
    if (styleDefs.size >= MAX_STYLES)
      throw new RangeErrorC(LABEL + ": the mod has made " + MAX_STYLES + " styles, the most it may (a style made anew "
        + "for each value of a number?): make styles once with styles(), and leave changing numbers to the widgets' props");
    const sid = nextStyle++;
    styleIds.set(text, sid);
    styleDefs.set(sid, c);
    styleText.set(sid, text);
    styleIdle.add(sid);   // (until a node names it: measure()'s own, or one interned by a render that threw)
    return sid;
  }

  function deepFrozen(v, depth) {
    if (v === null || typeof v !== "object")
      return true;
    if (depth > 4 || !ObjectC.isFrozen(v))
      return false;
    const ks = keysOf(v);
    for (let i = 0; i < ks.length; i++)
      if (!deepFrozen(v[ks[i]], depth + 1))
        return false;
    return true;
  }

  /** The style ids a host fiber names now: each newly named counted, each no longer named let go of */
  function holdStyles(f, ref) {
    const had0 = f.styles;
    if (ref === null || ref === undefined) {
      if (had0 === null)
        return;
    } else if (had0 !== null) {   // (named as before, the common case of a render again: nothing to count)
      if (typeof ref === "number") {
        if (had0.length === 1 && had0[0] === ref)
          return;
      } else if (had0.length === ref.length) {
        let same = true;
        for (let i = 0; i < ref.length && same; i++)
          same = had0[i] === ref[i];
        if (same) {
          f.styles = ref;
          return;
        }
      }
    }
    const now = ref === null || ref === undefined ? [] : isArray(ref) ? ref : [ref];
    const had = f.styles || [];
    for (const sid of now)
      if (!had.includes(sid) && !styleKept.has(sid)) {
        styleUsers.set(sid, (styleUsers.get(sid) || 0) + 1);
        styleIdle.delete(sid);
      }
    for (const sid of had)
      if (!now.includes(sid))
        unholdStyle(sid);
    f.styles = now.length ? now : null;
  }

  function unholdStyle(sid) {
    if (styleKept.has(sid))
      return;
    const n = (styleUsers.get(sid) || 0) - 1;
    if (n > 0) {
      styleUsers.set(sid, n);
      return;
    }
    styleUsers.delete(sid);
    styleIdle.add(sid);
  }

  /** At a flush's end, before its batch: each interned style no node names let go of, the host told when it has it */
  function dropIdleStyles() {
    for (const sid of styleIdle) {
      if (styleKept.has(sid) || styleUsers.has(sid))
        continue;
      if (styleSent.has(sid))
        ops.push(["unstyle", sid]);
      styleSent.delete(sid);
      styleIds.delete(styleText.get(sid));
      styleText.delete(sid);
      styleDefs.delete(sid);
    }
    styleIdle.clear();
  }

  /** styles({ name: def, ... }): each definition interned, its id by its name (frozen). A def is an object of the
   *  properties and of the states' blocks (hover, focus, press, selected, disabled, keys) */
  function styles(defs) {
    if (defs === null || typeof defs !== "object" || isArray(defs))
      throw new TypeErrorC("styles() takes an object of named styles: styles({ card: { padding: 16 }, title: { ... } })");
    const out = {};
    for (const k of keysOf(defs)) {
      const sid = intern(defs[k], "styles()'s " + k);
      styleKept.add(sid);
      styleUsers.delete(sid);
      styleIdle.delete(sid);
      out[k] = sid;
    }
    return freezeOne(out);
  }

  /** A node's style prop as the host takes it: a style id, or an array of them (later ones win); null for none. It
   *  takes an id of styles(), a plain object (interned), or an array of them, with null, undefined and false as holes */
  function styleRef(v, where) {
    if (v === null || v === undefined || v === false)
      return null;
    if (typeof v === "number")   // (the common case, one id: no array made)
      return styleId(v, where);
    if (!isArray(v))
      return intern(v, where);
    const ids = [];
    addStyleRef(ids, v, 0, where);
    return ids.length === 0 ? null : ids.length === 1 ? ids[0] : ids;
  }

  function styleId(x, where) {
    if (!styleDefs.has(x))
      throw new TypeErrorC(where + ": " + x + " is no style of styles() (a style is an id styles() gave, or an "
        + "object of properties)");
    return x;
  }

  function addStyleRef(ids, x, depth, where) {
    if (x === null || x === undefined || x === false)
      return;
    if (typeof x === "number") {
      ids.push(styleId(x, where));
    } else if (isArray(x) && depth < 4) {
      for (let i = 0; i < x.length; i++)
        addStyleRef(ids, x[i], depth + 1, where);
    } else {
      ids.push(intern(x, where));
    }
  }

  /** The styles a style ref names that the host has not had since the last reset sent now, before the op naming them */
  function sendStyles(ref) {
    if (ref === null || ref === undefined)
      return;
    for (const sid of isArray(ref) ? ref : [ref])
      if (!styleSent.has(sid)) {
        styleSent.add(sid);
        styleAt.set(sid, ops.length);
        ops.push(["style", sid, styleDefs.get(sid)]);
      }
  }

  function describe(e) {
    if (e !== null && typeof e === "object" && "message" in e)
      return (e.name ? StringC(e.name) + ": " : "") + StringC(e.message);
    try {
      return StringC(e);
    } catch (x) {
      return "a thrown value";
    }
  }

  function owners(f) {
    const names = [];
    for (let p = f; p; p = p.parent)
      if (p.kind === COMPONENT_F && !isFragment(p.type) && !p.type.internal)
        names.push(componentName(p.type));
    return names.reverse().join(" > ");
  }

  /** An error of the mod's UI, saying which component (and which of its handlers or hooks) it was in. */
  function uiError(e, f, what) {
    if (wrapped.has(e))
      return e;
    let name = "";
    for (let p = f; p && !name; p = p.parent)
      if (p.kind === COMPONENT_F && !p.type.internal)
        name = componentName(p.type);
    const where = owners(f);
    const err = new ErrorC(LABEL + ": <" + (name || "root") + "> " + what + ": " + describe(e)
      + (where && where !== name ? " (in " + where + ")" : ""), { cause: e });
    wrapped.add(err);
    return err;
  }

  function newId() {
    if (nextId > MAX_ID)
      throw new ErrorC("longshot/ui: the mod has made " + MAX_ID + " nodes; ids are not used twice");
    return nextId++;
  }

  // ---- children: what a component or an element gives, flattened, each with its key ----

  /** [{key, el}] of children: arrays and Fragments flattened; null, undefined and booleans are holes; strings and numbers
   *  side by side in one list are one string, so one Text (`<Badge>{n} rupees</Badge>` shows "5 rupees") */
  function flatten(children, out, prefix, seen, f) {
    if (isArray(children)) {
      for (let i = 0; i < children.length; i++)
        one(children[i], i, out, prefix, seen, f);
    } else {
      one(children, 0, out, prefix, seen, f);
    }
    return out;
  }

  function one(c, i, out, prefix, seen, f) {
    if (c === null || c === undefined || typeof c === "boolean")
      return;
    if (typeof c === "string" || typeof c === "number") {
      const last = out.length ? out[out.length - 1] : null;
      if (last && typeof last.el === "string" && last.run === prefix && last.at === i - 1) {
        last.el += StringC(c);
        last.at = i;
      } else {
        out.push({ key: prefix + "#" + i, el: StringC(c), run: prefix, at: i });
      }
      return;
    }
    if (isArray(c)) {
      flatten(c, out, prefix + i + ":", seen, f);
      return;
    }
    if (!isElement(c))
      throw new TypeErrorC("a child is " + (typeof c === "function" ? "a function (call it, or use it as <" +
        componentName(c) + " />)" : "an object, not an element, a string or a number") );
    const key = c.key !== null ? prefix + "$" + StringC(c.key) : prefix + "#" + i;
    if (isFragment(c.type)) {
      flatten(c.props.children, out, key + ":", seen, f);
      return;
    }
    if (c.key !== null) {
      if (seen.has(key))
        throw new TypeErrorC("two children have the key " + JSONC.stringify(StringC(c.key)) + ": keys are unique among "
          + "their siblings");
      seen.add(key);
    }
    out.push({ key, el: c });
  }

  // ---- props: what is sent ----

  const isHandler = (k) => k.length > 2 && k.charCodeAt(0) === 111 && k.charCodeAt(1) === 110
    && k.charCodeAt(2) >= 65 && k.charCodeAt(2) <= 90;   // on[A-Z]

  /** The props the host gets for an element (handlers as true), and the handlers kept here */
  function hostProps(f, props) {
    const out = {};
    let handlers = null;
    const ks = keysOf(props);
    for (let i = 0; i < ks.length; i++) {
      const k = ks[i];
      if (k === "children")
        continue;   // ("key" is never in props: h() and jsx() take it out; ButtonPrompt's own key is its keyName)
      const v = props[k];
      if (k === "style") {   // (ids, interned here and sent before the op that names them)
        // (the same deeply frozen style object as the last render's (intern's own cache): its ref again)
        const ref = v !== null && typeof v === "object" && v === f.styleIn && frozenText.has(v) ? f.styleRef
          : styleRef(v, "<" + f.host + ">'s style");
        f.styleIn = v;
        f.styleRef = ref;
        holdStyles(f, ref);
        if (ref !== null) {
          sendStyles(ref);
          out.style = ref;
        }
        continue;
      }
      if (v === undefined || (v === null && isHandler(k)))
        continue;
      if (isHandler(k)) {
        if (typeof v !== "function")
          throw new TypeErrorC("<" + f.host + ">'s " + k + " is a function (it was " + typeof v + ")");
        (handlers || (handlers = {}))[k] = v;
        out[k] = true;
      } else if (typeof v === "function" || typeof v === "symbol") {
        throw new TypeErrorC("<" + f.host + ">'s " + k + " is a " + typeof v + ": props are plain values (numbers, "
          + "text, true or false, arrays of them); only on... props take functions");
      } else {
        out[k] = v;
      }
    }
    // (the reconciler always hears a window's close, and a debug page's open and close: it is how a mount knows the player
    // closed it, or opened it)
    if (f.host === "Window" || f.host === "DebugPage")
      out.onClose = true;
    if (f.host === "Window")   // (a debug page's root is a Window)
      out.onOpen = true;
    f.handlers = handlers;
    return out;
  }

  // (props are plain values; arrays, and World's at and offset objects, compared by their parts, a few levels deep)
  function sameValue(a, b, depth) {
    if (is(a, b))
      return true;
    if (a === null || b === null || typeof a !== "object" || typeof b !== "object" || (depth || 0) > 3)
      return false;
    if (isArray(a) !== isArray(b))
      return false;
    if (isArray(a)) {
      if (a.length !== b.length)
        return false;
      for (let i = 0; i < a.length; i++)
        if (!sameValue(a[i], b[i], (depth || 0) + 1))
          return false;
      return true;
    }
    if (!plain(a) || !plain(b))
      return false;
    const ka = keysOf(a), kb = keysOf(b);
    if (ka.length !== kb.length)
      return false;
    for (const k of ka)
      if (!hasOwn.call(b, k) || !sameValue(a[k], b[k], (depth || 0) + 1))
        return false;
    return true;
  }

  /** memo's default: the same props keys, each the same value by its parts (sameValue: plain objects and arrays a few
   *  levels deep; a function the same function) */
  function sameProps(a, b) {
    const ka = keysOf(a), kb = keysOf(b);
    if (ka.length !== kb.length)
      return false;
    for (let i = 0; i < ka.length; i++) {
      const k = ka[i];
      if (!hasOwn.call(b, k) || !sameValue(a[k], b[k], 0))
        return false;
    }
    return true;
  }

  const MEMO = Symbol("memo");

  /** memo(component, isEqual?): the component drawn again only when isEqual(before, now) says its props changed (by
   *  default each prop by its parts: a row read anew each frame with the same fields is the same); its own state
   *  setting it still draws it */
  function memo(type, isEqual) {
    if (typeof type !== "function")
      throw new TypeErrorC("memo(component): a function component");
    if (isEqual !== undefined && typeof isEqual !== "function")
      throw new TypeErrorC("memo(component, isEqual): isEqual is a function (before, now) => boolean");
    const eq = isEqual || sameProps;
    const m = function (props) {
      return type(props);
    };
    ObjectC.defineProperty(m, "name", { value: type.name || "Memo" });
    m[MEMO] = (a, b) => !!eq(a, b);
    return freezeOne(m);
  }

  function propsDiff(before, after) {
    let d = null;
    const ka = keysOf(after), kb = keysOf(before);
    for (let i = 0; i < ka.length; i++) {
      const k = ka[i];
      if (!hasOwn.call(before, k) || !sameValue(before[k], after[k]))
        (d || (d = {}))[k] = after[k];
    }
    for (let i = 0; i < kb.length; i++) {
      const k = kb[i];
      if (!hasOwn.call(after, k))
        (d || (d = {}))[k] = null;
    }
    return d;
  }

  // (a plain object, as an object literal or a frozen record of the API makes one, or an array: what a selector returns)
  function plain(v) {
    if (isArray(v))
      return true;
    const p = protoOf(v);
    return p === OBJECT_PROTO || p === null;
  }

  /** useGame's default: Object.is, or for two plain objects or two arrays their own keys' values by Object.is, one
   *  level deep (so { life, rupees } or [a, b] made anew each update is the same value when its parts are) */
  function shallowEqual(a, b) {
    if (is(a, b))
      return true;
    if (a === null || b === null || typeof a !== "object" || typeof b !== "object" || !plain(a) || !plain(b))
      return false;
    const ka = keysOf(a), kb = keysOf(b);
    if (ka.length !== kb.length || isArray(a) !== isArray(b))
      return false;
    for (let i = 0; i < ka.length; i++) {
      const k = ka[i];
      if (!hasOwn.call(b, k) || !is(a[k], b[k]))
        return false;
    }
    return true;
  }

  /** A component's props, its default test (memo's isEqual aside): the same keys, each value the same by Object.is,
   *  or two arrays whose items are, or two elements of one type and key whose props are, a few levels down. So
   *  <Line style={[s.small, s.muted]}>{text}</Line> made anew by a parent drawn again is the same, and its subtree is
   *  not drawn again; a new function (an arrow made in the render) or a new object is not the same. Nothing is made. */
  function sameParts(a, b, depth) {
    const d = depth || 0;
    let n = 0;
    for (const k in a) {
      if (!hasOwn.call(a, k))
        continue;
      n++;
      if (!hasOwn.call(b, k) || !samePart(a[k], b[k], d))
        return false;
    }
    for (const k in b)
      if (hasOwn.call(b, k))
        n--;
    return n === 0;
  }

  function samePart(a, b, depth) {
    if (is(a, b))
      return true;
    if (a === null || b === null || typeof a !== "object" || typeof b !== "object" || depth >= 8)
      return false;
    if (isArray(a)) {
      if (!isArray(b) || a.length !== b.length)
        return false;
      for (let i = 0; i < a.length; i++)
        if (!samePart(a[i], b[i], depth + 1))
          return false;
      return true;
    }
    // (an element: its type, key and props; a Canvas's draw list, a symbol's prop, by itself)
    return a[ELEMENT] === true && b[ELEMENT] === true && a.type === b.type && a.key === b.key
      && a.props[DRAW] === b.props[DRAW] && sameParts(a.props, b.props, depth + 1);
  }

  /** A Text's text: its children, which are strings and numbers only */
  function textOf(children) {
    if (typeof children === "string")   // (the common case: one string, no walk)
      return wellFormed(children);
    let s = "";
    const add = (c) => {
      if (c === null || c === undefined || typeof c === "boolean")
        return;
      if (typeof c === "string" || typeof c === "number")
        s += c;
      else if (isArray(c))
        c.forEach(add);
      else
        throw new TypeErrorC("<Text> holds text only (strings and numbers): put other elements beside it, in a Row");
    };
    add(children);
    return wellFormed(s);
  }

  /** s with every lone surrogate and NUL made U+FFFD: they have no place in the host's text (UTF-8, C strings), and a
   *  Text that shows a replacement character is better than a batch refused and a fault for a typo in a string */
  const ILL_FORMED = /[\0\uD800-\uDFFF]/;   // (a NUL or a surrogate: the walk below says which are lone)

  function wellFormed(s) {
    if (!ILL_FORMED.test(s))
      return s;
    let out = null;
    for (let i = 0; i < s.length; i++) {
      const c = s.charCodeAt(i);
      let bad = c === 0 || (c >= 0xDC00 && c <= 0xDFFF);
      if (c >= 0xD800 && c <= 0xDBFF) {
        const d = i + 1 < s.length ? s.charCodeAt(i + 1) : 0;
        if (d >= 0xDC00 && d <= 0xDFFF) {   // (a pair: kept whole)
          if (out !== null)
            out += s[i] + s[i + 1];
          i++;
          continue;
        }
        bad = true;
      }
      if (bad && out === null)
        out = s.slice(0, i);
      if (out !== null)
        out += bad ? "\uFFFD" : s[i];
    }
    return out === null ? s : out;
  }

  // ---- rendering ----

  let current = null;     // the component rendering now
  let hookIndex = 0;

  function sameType(f, el) {
    return typeof el === "string" ? f.kind === HOST_F && f.type === null : f.type === el.type;
  }

  function create(el, key, parent) {
    if (typeof el === "string") {   // a string's own Text
      const f = newFiber(HOST_F, null, key, null, parent);
      f.host = "Text";
      f.id = newId();
      nodes.set(f.id, f);
      f.sent = {};
      f.text = el;
      ops.push(["create", f.id, "Text", null], ["text", f.id, el]);
      return f;
    }
    const host = HOST.get(el.type);
    if (host) {
      const f = newFiber(HOST_F, el.type, key, el.props, parent);
      f.host = host;
      f.id = newId();
      nodes.set(f.id, f);
      f.sent = hostProps(f, el.props);
      ops.push(["create", f.id, host, f.sent]);
      hostBody(f, el.props, true);
      return f;
    }
    const f = newFiber(COMPONENT_F, el.type, key, el.props, parent);
    f.hooks = [];
    if (overSlice()) {   // (the slice spent: made now, rendered at the next flush)
      defer(f);
      return f;
    }
    renderComponent(f);
    return f;
  }

  function update(f, el) {
    if (typeof el === "string") {
      if (f.text !== el) {
        f.text = el;
        ops.push(["text", f.id, el]);
      }
      return;
    }
    if (f.kind === HOST_F) {
      // (the same props object, a kept element's: nothing in it or under it changed (a component under it that changed
      //  itself is dirty and renders on its own), so nothing is looked at again)
      if (el.props === f.props)
        return;
      const before = f.sent;
      f.props = el.props;
      f.sent = hostProps(f, el.props);
      const d = propsDiff(before, f.sent);
      if (d)
        ops.push(["set", f.id, d]);
      hostBody(f, el.props, false);
      return;
    }
    // a component: again only when it is dirty or its props changed (sameParts: arrays and elements by their parts; a
    // List's item by its own fields too)
    // (memo's: its own test of the props, by default each prop's value by its parts)
    const same = f.type === ListItem ? sameItem : f.type[MEMO] || sameParts;
    if (!f.dirty && ((f.props === el.props && same !== f.type[MEMO]) || same(f.props, el.props)))
      return;
    f.props = el.props;
    if (overSlice()) {   // (the slice spent: drawn as it was until the next flush renders it with these props)
      defer(f);
      return;
    }
    renderComponent(f);
  }

  /** Whether this flush's render slice is spent */
  function overSlice() {
    if (sliceEnd === 0)
      return false;
    if (SLICE_FIBERS > 0)
      return sliceRenders >= SLICE_FIBERS;
    if (!BY_CPU)
      return DateNow() >= sliceEnd;
    // (spent stays spent; looked at again only SLICE_LOOK renders after the last look)
    if (sliceSpent || sliceRenders < sliceLooked + SLICE_LOOK)
      return sliceSpent;
    sliceLooked = sliceRenders;
    sliceSpent = native.frameCpuMs() >= sliceCpuMs;
    return sliceSpent;
  }

  function defer(f) {
    f.dirty = true;
    dirty.delete(f);
    deferred.add(f);
  }

  /** A host node's text or children */
  function hostBody(f, props, created) {
    if (f.host === "Text") {
      const t = textOf(props.children);
      if (created || t !== f.text) {
        f.text = t;
        ops.push(["text", f.id, t]);
      }
    } else {
      reconcile(f, props.children);
      place(f);
    }
    if (f.host === "Canvas") {   // (its draw list: sent when it differs from the one the host has)
      const list = props[DRAW] === undefined ? null : props[DRAW];
      if (props[CANVAS] && props[CANVAS].f !== f)
        props[CANVAS].f = f;   // (its handle's canvas: redraw() sends to it)
      if (!sameDraw(f.drawn, list)) {
        f.drawn = list;
        pushDraw(f, list);
      }
    }
  }

  /** Two draw lists the same, command for command (the canvas's last one is not sent again) */
  function sameDraw(a, b) {
    if (a === b)
      return true;
    if ((a && a.blob) || (b && b.blob))
      return false;   // (typed arrays drawn: counted a change, never walked)
    const na = a ? a.length : 0, nb = b ? b.length : 0;
    if (na !== nb)
      return false;
    // (every command's own values first, a path's points after: a list redrawn with a moved line or a new number is
    //  told apart at once, before any long array of points is walked)
    for (let i = 0; i < na; i++) {
      const x = a[i], y = b[i];
      if (x.length !== y.length)
        return false;
      for (let k = 0; k < x.length; k++)
        if (!is(x[k], y[k]) && !(isArray(x[k]) && isArray(y[k]) && x[k].length === y[k].length))
          return false;
    }
    for (let i = 0; i < na; i++) {
      const x = a[i], y = b[i];
      for (let k = 0; k < x.length; k++)
        if (isArray(x[k]) && !is(x[k], y[k]) && !sameValue(x[k], y[k]))
          return false;
    }
    return true;
  }

  function renderComponent(f) {
    dirty.delete(f);
    sliceRenders++;
    let out;
    for (let pass = 0; ; pass++) {
      f.dirty = false;
      const was = current, wasIndex = hookIndex;
      current = f;
      hookIndex = 0;
      try {
        out = f.type(f.props);
        if (f.hooks.length !== hookIndex && f.rendered)
          throw new ErrorC("it called " + hookIndex + " hooks, and " + f.hooks.length + " the time before: hooks are "
            + "called in the same order every render (never in an if, a loop or after a return)");
      } catch (e) {
        throw uiError(e, f, "threw while it rendered");
      } finally {
        current = was;
        hookIndex = wasIndex;
      }
      f.rendered = true;
      if (!f.dirty)   // (its own state set while it rendered: once more, with that state)
        break;
      if (pass > 25)
        throw uiError(new ErrorC("it sets its state every time it renders"), f, "rendered for ever");
    }
    try {
      reconcile(f, out);
    } catch (e) {
      throw uiError(e, f, "gave children that cannot be shown");
    }
    if (f.effects)
      effects.push(f);
  }

  /** Children against the fiber's: by key (an element's own, or its place), the same type kept, the rest made again */
  const seenKeys = new SetC();   // (flatten's keys of one reconcile: it is done before any child renders)

  function reconcile(parent, children) {
    seenKeys.clear();
    const list = flatten(children, [], "", seenKeys, parent);
    seenKeys.clear();
    const old = parent.kids;
    const keep = new ArrayC(list.length);
    // (the same keys in the same places, each of the same type: the common case of a render again, no map made)
    let same = old.length === list.length;
    for (let i = 0; i < list.length && same; i++)
      same = old[i].key === list[i].key && sameType(old[i], list[i].el);
    if (same) {
      for (let i = 0; i < list.length; i++)
        keep[i] = old[i];
    } else {
      const byKey = new MapC();
      for (const o of old)
        byKey.set(o.key, o);
      for (let i = 0; i < list.length; i++) {
        const o = byKey.get(list[i].key);
        if (o && sameType(o, list[i].el)) {
          keep[i] = o;
          byKey.delete(list[i].key);
        }
      }
      for (const o of byKey.values())   // (gone first: the host's node count never holds both)
        unmount(o, true);
    }
    const next = new ArrayC(list.length);
    for (let i = 0; i < list.length; i++) {
      if (keep[i]) {
        update(keep[i], list[i].el);
        next[i] = keep[i];
      } else {
        next[i] = create(list[i].el, list[i].key, parent);
      }
    }
    parent.kids = next;
  }

  /** The ids of a fiber's host children, through components */
  function collect(kids, out) {
    for (const k of kids)
      if (k.kind === HOST_F)
        out.push(k.id);
      else
        collect(k.kids, out);
    return out;
  }

  /** Puts a host node's children in order with the fewest inserts: right to left, a node already before the one after
   *  it stays; any other is inserted before it (0: last). Removed ones were removed already. */
  function place(f) {
    const want = collect(f.kids, []);
    // (the same children in the same order as the host has them: nothing to insert, the common case of a render
    //  again; a node the host let go of meanwhile is no longer its child, so the walk below runs)
    const hk = f.hostKids;
    if (hk.length === want.length) {
      let same = true;
      for (let i = 0; i < want.length && same; i++) {
        const n = nodes.get(want[i]);
        same = want[i] === hk[i] && n !== undefined && n.alive;
      }
      if (same)
        return;
    }
    const had = [];
    for (const id of f.hostKids) {
      const n = nodes.get(id);
      if (n && n.alive && hostParent(n) === f)
        had.push(id);
    }
    let j = had.length - 1;
    const moved = new SetC();
    for (let i = want.length - 1; i >= 0; i--) {
      while (j >= 0 && moved.has(had[j]))
        j--;
      if (j >= 0 && had[j] === want[i]) {
        j--;
        continue;
      }
      ops.push(["insert", f.id, want[i], i + 1 < want.length ? want[i + 1] : 0]);
      moved.add(want[i]);
    }
    f.hostKids = want;
  }

  function hostParent(f) {
    let p = f.parent;
    while (p && p.kind === COMPONENT_F)
      p = p.parent;
    return p;
  }

  /** A fiber and everything under it gone: its effects' cleanups queued, its watchers dropped, its top host nodes
   *  removed (removeHost) */
  function unmount(f, removeHost) {
    if (!f.alive)
      return;
    f.alive = false;
    dirty.delete(f);
    deferred.delete(f);
    if (f.kind === HOST_F) {
      nodes.delete(f.id);
      if (removeHost && f.id)
        ops.push(["remove", f.id]);
      removeHost = false;
      holdStyles(f, null);
    }
    if (f.hooks)
      for (const hk of f.hooks) {
        if (hk.cleanup)
          cleanups.push({ f, fn: hk.cleanup });
        hk.cleanup = null;
        if (hk.watch)
          hk.watch.delete(hk);
      }
    for (const k of f.kids)
      unmount(k, removeHost);
    unwatch();
  }

  // ---- hooks ----

  function hook(kind, name) {
    const f = current;
    if (!f)
      throw new ErrorC(LABEL + " " + name + "(): hooks are called only while a component renders (in its function "
        + "body, not in a handler, an effect or at the top of a module)");
    const i = hookIndex++;
    let hk = f.hooks[i];
    if (hk === undefined) {
      if (f.rendered)
        throw new ErrorC(name + "() is a hook the last render did not call: hooks are called in the same order every "
          + "render");
      hk = { kind, f };
      f.hooks.push(hk);
      return [hk, true];
    }
    if (hk.kind !== kind)
      throw new ErrorC(name + "() was " + hk.kind + "() the last render: hooks are called in the same order every "
        + "render (never in an if, a loop or after a return)");
    return [hk, false];
  }

  function depsChanged(a, b) {
    if (a === undefined || b === undefined)
      return true;
    if (!isArray(b))
      throw new TypeErrorC("deps are an array");
    if (a.length !== b.length)
      return true;
    for (let i = 0; i < a.length; i++)
      if (!is(a[i], b[i]))
        return true;
    return false;
  }

  function markDirty(f) {
    if (!f.alive || (f.root && f.root.dead))
      return;
    f.dirty = true;
    if (f !== current)
      dirty.add(f);
    request();
  }

  function useReducer(reducer, initial, init) {
    const [hk, first] = hook("useReducer", "useReducer");
    if (first) {
      hk.value = init !== undefined ? init(initial) : initial;
      hk.dispatch = freezeOne(function dispatch(action) {
        const next = hk.reducer(hk.value, action);
        if (!is(next, hk.value)) {
          hk.value = next;
          markDirty(hk.f);
        }
      });
    }
    hk.reducer = reducer;
    return [hk.value, hk.dispatch];
  }

  function useState(initial) {
    const [hk, first] = hook("useState", "useState");
    if (first) {
      hk.value = typeof initial === "function" ? initial() : initial;
      hk.set = freezeOne(function setState(v) {
        const next = typeof v === "function" ? v(hk.value) : v;
        if (!is(next, hk.value)) {
          hk.value = next;
          markDirty(hk.f);
        }
      });
    }
    return [hk.value, hk.set];
  }

  function useRef(initial) {
    const [hk, first] = hook("useRef", "useRef");
    if (first)
      hk.value = { current: initial };
    return hk.value;
  }

  function useMemo(fn, deps) {
    const [hk, first] = hook("useMemo", "useMemo");
    if (first || depsChanged(hk.deps, deps)) {
      hk.value = fn();
      hk.deps = deps;
    }
    return hk.value;
  }

  function useEffect(fn, deps) {
    const [hk, first] = hook("useEffect", "useEffect");
    if (typeof fn !== "function")
      throw new TypeErrorC("useEffect takes a function");
    if (first || depsChanged(hk.deps, deps)) {
      hk.pending = fn;
      hk.deps = deps;
      current.effects = true;
    }
  }


  /** The value of selector(), read again at each `update`; the component renders again only when it changes: by
   *  isEqual(previous, next) when given, else shallowly (shallowEqual) */
  function useGame(selector, isEqual) {
    const [hk, first] = hook("useGame", "useGame");
    if (typeof selector !== "function")
      throw new TypeErrorC("useGame takes a selector function, such as () => player.state()?.life");
    if (isEqual !== undefined && typeof isEqual !== "function")
      throw new TypeErrorC("useGame's second argument is an equality function (previous, next) => boolean, or left out");
    hk.selector = selector;
    hk.isEqual = isEqual || shallowEqual;
    hk.value = selector();
    if (first) {
      hk.watch = gameWatchers;
      gameWatchers.add(hk);
      watch();
    }
    return hk.value;
  }

  // A host callback (the update, the frame, the events) never comes while a component renders: a `current` left set is
  // a render an interrupt or an out-of-memory cut short, where no finally ran (QuickJS-ng skips catch and finally then)
  function outsideRender() {
    current = null;
    hookIndex = 0;
  }

  // A host callback: outside any render, and a flush cut short (`flushing` left set) asks for the next one, which makes
  // the trees again (cutShort): else a UI whose state no longer changes (a press that sets what is already set) would
  // stay as the cut flush left it for good
  function fromHost() {
    outsideRender();
    if (flushing)
      request();
  }

  function onUpdate() {
    fromHost();
    for (const hk of [...gameWatchers]) {
      if (!hk.f.alive || (hk.f.root && hk.f.root.dead)) {
        gameWatchers.delete(hk);
        continue;
      }
      let v;
      try {
        v = hk.selector();
      } catch (e) {   // (its render reads it again, and says where)
        markDirty(hk.f);
        continue;
      }
      let equal;
      try {
        equal = hk.isEqual(hk.value, v);
      } catch (e) {   // (an equality function that throws: the value counts as changed, and the component renders again)
        equal = false;
      }
      if (!equal)
        markDirty(hk.f);
    }
  }

  /** fn(frame) every game frame for the component's life: the one hook that costs every frame */
  function useFrame(fn) {
    const [hk, first] = hook("useFrame", "useFrame");
    if (typeof fn !== "function")
      throw new TypeErrorC("useFrame takes a function");
    hk.fn = fn;
    if (first) {
      hk.watch = frameWatchers;
      frameWatchers.add(hk);
      watch();
    }
  }

  function onFrame(payload) {
    fromHost();
    const failed = [];
    for (const hk of [...frameWatchers]) {
      if (!hk.f.alive || (hk.f.root && hk.f.root.dead)) {
        frameWatchers.delete(hk);
        continue;
      }
      try {
        hk.fn(payload);
      } catch (e) {
        failed.push(uiError(e, hk.f, "useFrame's function threw"));
      }
    }
    if (failed.length)
      throw failed[0];
  }

  /** event.on(fn) for the component's life (an Event of the API, such as update from "longshot/game"); the newest fn
   *  is called, without subscribing again */
  function useEvent(event, fn) {
    const [hk] = hook("useEvent", "useEvent");
    if (event === null || typeof event !== "object" || typeof event.on !== "function")
      throw new TypeErrorC("useEvent takes an event of the API (such as update from \"longshot/game\") and a function");
    if (typeof fn !== "function")
      throw new TypeErrorC("useEvent takes a function after the event");
    hk.fn = fn;
    if (hk.event !== event) {
      hk.event = event;
      hk.pending = () => {
        const sub = event.on((payload) => hk.fn(payload));
        return () => sub.off();
      };
      current.effects = true;
    }
  }

  /** `now` with each part equal by value to `was`'s taken from `was` (`was` itself when nothing changed): what did not
   *  change keeps its objects, so a memo'd component given it is not drawn again. JSON-like values (plain objects and
   *  arrays; anything else, such as a Map, is `now`'s own). Nothing is made while the parts are the same (an idle read
   *  costs its comparison, no garbage): a copy is begun at the first part that differs, the ones before it `was`'s */
  function shareValue(was, now) {
    if (was === now || typeof was !== "object" || typeof now !== "object" || was === null || now === null)
      return now;
    const arr = isArray(now);
    if (arr !== isArray(was))
      return now;
    if (arr) {
      const n = now.length;
      let out = null;
      for (let i = 0; i < n; i++) {
        const v = shareValue(i < was.length ? was[i] : undefined, now[i]);
        if (out === null && (i >= was.length || v !== was[i]))
          out = was.slice(0, i);
        if (out !== null)
          out.push(v);
      }
      return out !== null ? out : n === was.length ? was : was.slice(0, n);
    }
    if (!plain(now) || !plain(was))
      return now;
    let out = null, n = 0;
    for (const k in now) {
      if (!hasOwn.call(now, k))
        continue;
      const v = shareValue(hasOwn.call(was, k) ? was[k] : undefined, now[k]);
      if (out === null && (!hasOwn.call(was, k) || v !== was[k])) {
        out = {};
        let j = 0;
        for (const p in now) {   // (the n keys before this one: each was's, the same)
          if (j === n)
            break;
          if (hasOwn.call(now, p)) {
            out[p] = was[p];
            j++;
          }
        }
      }
      if (out !== null)
        out[k] = v;
      n++;
    }
    if (out !== null)
      return out;
    for (const k in was)
      if (hasOwn.call(was, k))
        n--;
    if (n === 0)
      return was;
    out = {};   // (was had more keys: now's, each was's value)
    for (const k in now)
      if (hasOwn.call(now, k))
        out[k] = was[k];
    return out;
  }

  /** The useHost hooks an event or a deps change marked since the last flush, read again there (a throw is the component's fault) */
  function readStaleHosts() {
    const stale = [...hostStale];   // (a read that fires its own event marks it again: read at the next flush, not looped)
    hostStale.clear();
    for (const hk of stale) {
      if (!hk.f.alive || (hk.f.root && hk.f.root.dead))
        continue;
      try {
        const next = shareValue(hk.value, hk.read());
        if (next !== hk.value) {
          hk.value = next;
          markDirty(hk.f);
        }
      } catch (e) {
        errors.push(uiError(e, hk.f, "useHost's function threw"));
      }
    }
  }

  /** read()'s value: read at the first render, then again at the next flush once `deps` changed (until then
   *  undefined, never the old deps' value; the read is kept out of the render that changed them), and again at the next flush once one of `events` fired (an event of the API, or a list of them), at most
   *  once a frame however many; shared with the value before (shareValue), the component drawn again only when it
   *  changed. Once its events are (re)subscribed, after the commit, it is read again at the next flush: an event fired
   *  between the render and the subscription is never lost */
  function useHost(read, events, deps) {
    const [hk, first] = hook("useHost", "useHost");
    if (typeof read !== "function")
      throw new TypeErrorC("useHost takes a function that reads the game, such as () => modsHost.tab()");
    const list = ArrayC.isArray(events) ? events : [events];
    for (const e of list)
      if (e === null || typeof e !== "object" || typeof e.on !== "function")
        throw new TypeErrorC("useHost takes after its function an event of the API (such as changed from \"longshot/settings-host\"), or a list of them");
    hk.read = read;
    if (first) {
      hk.value = read();
      hk.deps = deps;
    } else if (depsChanged(hk.deps, deps)) {
      // (pending: the caller draws what it had, or nothing. With no deps at all, read again at each render's next
      //  flush, the value before kept meanwhile)
      if (deps !== undefined)
        hk.value = undefined;
      hk.deps = deps;
      hostStale.add(hk);
      request();
    }
    if (first || list.length !== hk.events.length || list.some((e, i) => e !== hk.events[i])) {
      hk.events = list;
      hk.pending = () => {
        const heard = () => {   // (read at the next flush: once a frame however many events fire)
          hostStale.add(hk);
          request();
        };
        const subs = list.map((e) => e.on(heard));
        heard();   // (what fired before it listened: read again)
        return () => subs.forEach((sub) => sub.off());
      };
      current.effects = true;
    }
    return hk.value;
  }

  /** getSnapshot()'s value, read in every render (no frame late); the component renders again when a store it subscribed
   *  to (subscribe(notify), which returns its unsubscribe) notifies and getSnapshot() is then not Object.is the value it
   *  drew. Subscribed after the commit, again when `subscribe` is another function, and unsubscribed at the unmount; a
   *  change between the render and the subscription is seen as it subscribes */
  function useSyncExternalStore(subscribe, getSnapshot) {
    const [hk, first] = hook("useSyncExternalStore", "useSyncExternalStore");
    if (typeof subscribe !== "function" || typeof getSnapshot !== "function")
      throw new TypeErrorC("useSyncExternalStore takes subscribe(notify) => unsubscribe and getSnapshot()");
    hk.get = getSnapshot;
    hk.value = getSnapshot();
    if (first || subscribe !== hk.subscribe) {
      hk.subscribe = subscribe;
      hk.pending = () => {
        const notify = () => {
          if (!hk.f.alive || (hk.f.root && hk.f.root.dead))
            return;
          let next;
          try {
            next = hk.get();
          } catch (e) {   // (its render reads it again, and says where)
            markDirty(hk.f);
            return;
          }
          if (!is(next, hk.value))
            markDirty(hk.f);
        };
        const off = subscribe(notify);
        notify();   // (what changed before it listened)
        return typeof off === "function" ? off : null;
      };
      current.effects = true;
    }
    return hk.value;
  }

  /** [value, set] of one of the mod's declared settings (its manifest's "settings", spec 11.5) */
  function useSetting(id) {
    const [hk, first] = hook("useSetting", "useSetting");
    const s = native.settings;
    if (first) {
      hk.watch = settingWatchers;
      settingWatchers.add(hk);
      if (!settingsWired) {
        settingsWired = true;
        s.onChange(({ id }) => {
          for (const w of settingWatchers)
            if (w.id === id && w.f.alive)
              markDirty(w.f);
        });
      }
      hk.set = freezeOne(function setSetting(v) {
        s.set(hk.id, v);
      });
    }
    hk.id = id;
    return [s.get(id), hk.set];
  }

  // (the game's events, subscribed only while a hook needs them: an idle tree costs nothing a frame)
  function watch() {
    if (gameWatchers.size && !updateSub)
      updateSub = game.update.on(onUpdate);
    if (frameWatchers.size && !frameSub)
      frameSub = game.frame.on(onFrame);
  }

  function unwatch() {
    if (!gameWatchers.size && updateSub) {
      updateSub.off();
      updateSub = null;
    }
    if (!frameWatchers.size && frameSub) {
      frameSub.off();
      frameSub = null;
    }
  }

  // ---- mounts ----

  const SURFACE_OF = { Window: "window", World: "world" };
  const SURFACES = ["hud", "window", "settings", "debug", "world", "slot", "map", "pause"];
  const MOUNT_OPTS = ["surface", "open", "focus", "hideWithGame", "region", "id", "title", "anchor", "margin", "stack", "mod",
    "name", "for", "map"];
  const MAPS = ["pause", "minimap", "both"];
  const PAUSE_MOUNT_OPTS = ["surface", "id", "underFrame"];
  const REGIONS = ["top-left", "top", "top-right", "left", "center", "right", "bottom-left", "bottom", "bottom-right"];

  function mountOpts(r, f) {
    const o = {};
    // (a HUD root's region is the mount's, its root any element)
    if (r.surface === "hud") {
      for (const k of ["region", "id", "title", "anchor", "margin", "stack"])
        if (r.opts[k] !== undefined)
          o[k] = r.opts[k];
      if (r.opts.hideWithGame === false)
        o.hideWithGame = false;
    }
    if (r.surface === "pause") {
      o.id = r.opts.id;
      if (r.opts.underFrame)
        o.underFrame = true;
    }
    // (a settings page with no heading over it: only the empty title says so, any other stays unused)
    if (r.surface === "settings" && r.opts.title === "")
      o.title = "";
    if (r.surface === "window" && r.opts.focus !== undefined)
      o.focus = !!r.opts.focus;
    if (r.surface === "slot") {   // (the main thread makes the two one hash)
      o.mod = r.opts.mod;
      o.name = r.opts.name;
    }
    if (r.surface === "map")
      o.map = r.opts.map || "pause";
    return o;
  }

  /** PermissionError unless the mod holds the surface's permission (a slot: any of the three); host names the root */
  function needSurface(surface, host) {
    if (!P || typeof P.has !== "function")
      return;
    const need = PERMISSION_OF[surface];
    if (need ? !P.has(need) : !UI_PERMISSIONS.some((p) => P.has(p)))
      throw new L.PermissionError("longshot/ui: " + (need ? "a " + host + " needs the permission \"" + need + "\""
        : "filling a slot needs ui.hud, ui.window or ui.settings") + ": its manifest's (mod.toml) \"permissions\" must ask for it, "
        + "and the player must grant it", { permission: need || "ui.hud" });
  }

  /** The root's one host node, its surface, and the mount and unmount ops its state needs */
  function placeRoot(r) {
    const ids = collect(r.fiber.kids, []);
    if (ids.length > 1)
      throw uiError(new ErrorC("it gives " + ids.length + " elements at its root; a surface takes one (put them in a "
        + "Column)"), r.fiber.kids[0], "cannot be mounted");
    const id = ids.length ? ids[0] : 0;
    if (id !== r.id) {   // (the old one was removed with its fiber)
      r.id = id;
      r.shown = false;
      r.debugOpen = false;   // (a debug page mounted anew starts closed: the host's)
    }
    if (!id)
      return;
    const f = nodes.get(id);
    // (the surface is the mount's; a window's and a debug page's root is a Window, and only theirs)
    const surface = r.opts.surface || SURFACE_OF[f.host] || null;
    if (!surface)
      throw uiError(new ErrorC("its root is a " + f.host + ": say where it goes, mount(element, { surface: \"hud\" }) "
        + "(or \"settings\"); a window's root is a Window"), f, "cannot be mounted");
    const windowed = surface === "window" || surface === "debug";
    if (windowed !== (f.host === "Window"))
      throw uiError(new ErrorC(windowed ? "a " + surface + "'s root is a Window (it was a " + f.host + ")"
        : "a Window is mounted as a window or a debug page, not on the " + surface), f, "cannot be mounted");
    if ((surface === "world") !== (f.host === "World"))
      throw uiError(new ErrorC(surface === "world" ? "a World root is a World (it was a " + f.host + ")"
        : "a World is mounted on the world, not on the " + surface), f, "cannot be mounted");
    // The registry hides a suspended pause body. Its fixed Box stays mounted so updates and
    // component state survive until regrant. A new mount still needs the permission.
    if (surface !== "pause" || !r.shown)
      needSurface(surface, f.host);
    r.surface = surface;
    syncMount(r);
  }

  function syncMount(r) {
    if (!r.id || !r.surface)
      return;
    const want = r.surface === "window" ? r.open : true;
    if (want && !r.shown) {
      if (r.surface === "window")
        burstUntil = DateNow() + BURST_MS;   // (a window opened: what it still has to render, with the bigger slice)
      ops.push(["mount", r.id, r.surface, mountOpts(r, nodes.get(r.id))]);
      if (r.opts.for !== undefined)   // (the host's clock: it unmounts it then, playing its exit, and says "expire")
        ops.push(["lifetime", r.id, r.opts.for]);
      r.shown = true;
    } else if (!want && r.shown) {
      ops.push(["unmount", r.id]);
      r.shown = false;
    }
  }

  function renderRoot(r) {
    dirty.delete(r.fiber);
    r.fiber.dirty = false;
    reconcile(r.fiber, r.element);
  }

  /** Re-renders a dirty fiber where it is, and puts its host nodes in their place */
  function renderAgain(f) {
    if (f.kind === ROOT_F)
      renderRoot(f.root);
    else
      renderComponent(f);
    const hp = hostParent(f);
    if (f.kind !== ROOT_F && hp && hp.kind === HOST_F)
      place(hp);
    else
      placeRoot(f.root);
  }

  function forgetRoot(r) {
    r.dead = true;
    roots.delete(r);
    mountDirty.delete(r);
    if (r.opts.surface === "pause" && pauseBodies.get(r.opts.id) === r) {
      pauseBodies.delete(r.opts.id);
      // Free shortcuts immediately, even when another body mounts before effect cleanup.
      if (r.footer)
        clearFooter(r, r.footer);
    }
  }

  /** A root whose rendering threw: what it emitted this time dropped, the tree as the host has it removed, and the
   *  mount gone (the handle says so) */
  function tearDown(r, mark, idMark, id) {
    ops.length = mark;
    for (const [sid, at] of [...styleAt])   // (their ops dropped with the rest: sent again by the next that names them)
      if (at >= mark) {
        styleAt.delete(sid);
        styleSent.delete(sid);
      }
    for (const [nid, f] of [...nodes])   // (made by what was dropped: the host never had them)
      if (nid >= idMark) {
        holdStyles(f, null);
        f.alive = false;
        nodes.delete(nid);
      }
    forgetRoot(r);
    unmount(r.fiber, false);
    if (id)
      ops.push(["remove", id]);
    r.id = 0;
  }

  /**
   * mount(element, opts?): shows element on a surface, which its root says (Hud, Window, SettingsPage, DebugPage,
   * World), or over the game's map screens ({ surface: "map", map: "pause" | "minimap" | "both" });
   * a slot of another mod (or of this one) is { surface: "slot", mod, name }. A window starts closed unless opts.open;
   * open() and close() show and hide it; it takes the game's input only when opts.focus or the player clicks it. The
   * player closing it hides it at once (the game's), isOpen turns false and its onClose hears it after, as a notice;
   * open() shows it again. A debug page is opened and closed by the player alone (the Mods tab, its key): isOpen
   * follows, its onOpen and onClose hear it. Returns a handle: update(element), open(), close(), isOpen, unmount() (also its
   * [Symbol.dispose], so `using win = mount(...)` unmounts at the end of the block).
   */
  /** A mount let go: its tree removed (the host plays its root's exit, if its style has one) */
  function drop(r) {
    if (r.dead)
      return;
    forgetRoot(r);
    unmount(r.fiber, true);
    r.id = 0;
    request();
  }

  function pauseContent(el) {
    return h(E.Box, { style: { font: "game", size: { width: "100%", height: "100%" } } }, el);
  }

  function clearFooter(root, footer) {
    if (root.footer !== footer)
      return;
    root.footer = null;
    // A failed effect can be retried on the same component. Never reuse a released handle.
    while (footer.items.length)
      footer.items.pop().handle.release();
  }

  // The host appends actions in registration order. Keep the matching prefix (including focus
  // and held presses) and replace only the suffix whose keys or shortcuts changed.
  function syncFooter(page, items, actions) {
    let keep = 0;
    while (keep < items.length && keep < actions.length &&
           items[keep].key === actions[keep].key && items[keep].button === actions[keep].button)
      keep++;
    while (items.length > keep)
      items.pop().handle.release();
    for (let i = 0; i < actions.length; i++) {
      const { key, label, button, onPress, visible = true, enabled = true } = actions[i];
      let item = items[i];
      if (!item) {
        const handle = page.addFooterButton(button === undefined ? { label } : { label, button });
        item = { handle, key, label, button, onPress, visible: true, enabled: true };
        items.push(item);
        handle.pressed.on((event) => {
          const press = item.onPress;
          press(event);
        });
      }
      if (item.label !== label)
        item.handle.setLabel(label);
      if (item.visible !== visible)
        item.handle.setVisible(visible);
      if (item.enabled !== enabled)
        item.handle.setEnabled(enabled);
      item.label = label;
      item.visible = visible;
      item.enabled = enabled;
      item.onPress = onPress;
    }
  }

  // A transparent kit component. The enclosing page.mount supplies the registration privately.
  function PauseMenu({ actions = [], children }) {
    const root = current && current.root;
    if (!root || !root.pausePage)
      throw new TypeErrorC("Render <PauseMenu> inside a page mounted with createPausePage().mount()");
    if (!isArray(actions))
      throw new TypeErrorC("PauseMenu actions must be an array");
    const keys = new SetC();
    for (const action of actions) {
      if (!action || typeof action.onPress !== "function")
        throw new TypeErrorC("Each PauseMenu action needs an onPress function");
      if (action.key !== undefined) {
        if ((typeof action.key !== "string" && !finite(action.key)) || keys.has(action.key))
          throw new TypeErrorC("PauseMenu action keys must be unique strings or numbers");
        keys.add(action.key);
      }
    }
    const footer = useRef({ items: [] }).current;
    useEffect(() => () => clearFooter(root, footer), []);
    useEffect(() => {
      if (root.footer && root.footer !== footer)
        throw new TypeErrorC("Use one <PauseMenu> per mounted page");
      root.footer = footer;
      function applyActions() {
        try {
          syncFooter(root.pausePage, footer.items, actions);
        } catch (e) {
          clearFooter(root, footer);
          throw e;
        }
      }
      // An existing body can still update while its optional permission is suspended. Only
      // the most recent render should register actions when the page becomes available again.
      if (P && !P.has(PERMISSION_OF.pause)) {
        const sub = P.changed.on(({ permission, granted }) => {
          if (permission === PERMISSION_OF.pause && granted && root.footer === footer && P.has(permission)) {
            sub.off();
            applyActions();
          }
        });
        return () => sub.off();
      }
      applyActions();
    });
    return children;
  }

  /** The native registration stays private. Both forms of mounting use the same body and the same cleanup. */
  function createPausePage(options, placement) {
    if (current)
      throw new ErrorC("createPausePage() cannot run while a component renders");
    // Take the id once even for a getter or an options object reused by the mod.
    const registration = { ...options };
    const id = registration.id;
    if (pauseBodies.has(id))
      throw new L.ArgumentError("A pause body is still mounted for this page id");
    let page;
    function live() {
      if (!page)
        throw new L.StaleHandleError("This pause page has been released");
      return page;
    }
    const handle = {
      onEnter: freezeOne({ on(...args) { return live().onEnter.on(...args); } }),
      onExit: freezeOne({ on(...args) { return live().onExit.on(...args); } }),
      isActive() { return live().isActive(); },
      setLabel(label) { live().setLabel(label); },
      setVisible(visible) { live().setVisible(visible); },
      mount(element, options) {
        live();
        const under = options === undefined || options === null ? undefined : options.underFrame;
        if (options !== undefined && options !== null && (typeof options !== "object"
          || keysOf(options).some((k) => k !== "underFrame")))
          throw new TypeErrorC("a pause page's mount() options are { underFrame }");
        return mountRoot(element, under === undefined ? { surface: "pause", id } : { surface: "pause", id, underFrame: under }, handle);
      },
      addFooterButton(options) {
        return game.pauseMenu.addFooterButton(live(), options);
      },
      release() {
        if (!page)
          return;
        const old = page;
        page = null;
        try {
          const body = pauseBodies.get(id);
          if (body) {
            body.footer = null; // Release the whole footer with the page in one native operation.
            drop(body);
          }
        } finally {
          old.release(); // The native page owns its footer actions.
        }
      },
    };
    if (DISPOSE)
      define(handle, DISPOSE, { value: handle.release, enumerable: false });
    freezeOne(handle);
    // Register last. Nothing that can fail while constructing the controller leaves a tab behind.
    page = game.pauseMenu.addPage(registration, placement);
    return handle;
  }

  function mount(el, opts) {
    return mountRoot(el, opts, null);
  }

  function mountRoot(el, opts, pausePage) {
    if (current)
      throw new ErrorC(LABEL + " mount(): not while a component renders (mount in an effect, a handler or at the top "
        + "of the module)");
    if (!isElement(el))
      throw new TypeErrorC("mount() takes an element, such as <Hud>...</Hud> or h(MyWindow, null)");
    const o = opts === undefined || opts === null ? {} : opts;
    if (typeof o !== "object")
      throw new TypeErrorC("mount()'s options are an object: { surface, mod, name, open, focus, hideWithGame, for }");
    const options = o.surface === "pause" ? PAUSE_MOUNT_OPTS : MOUNT_OPTS;
    for (const k of keysOf(o))
      if (!options.includes(k))
        throw new TypeErrorC("mount() has no \"" + k + "\" option for this surface");
    if (o.hideWithGame !== undefined && typeof o.hideWithGame !== "boolean")
      throw new TypeErrorC("mount()'s hideWithGame is true (the default: a HUD root hidden while the game hides its own HUD) "
        + "or false");
    if (o.surface !== undefined && !SURFACES.includes(o.surface))
      throw new TypeErrorC("mount()'s surface is " + SURFACES.slice(0, -1).map((x) => "\"" + x + "\"").join(", ")
        + " or \"" + SURFACES[SURFACES.length - 1] + "\"");
    if (o.region !== undefined && (!REGIONS.includes(o.region) || o.surface !== "hud"))
      throw new TypeErrorC("mount()'s region is a HUD root's place: " + REGIONS.map((x) => "\"" + x + "\"").join(", ")
        + ", with surface \"hud\"");
    if (o.stack !== undefined && (o.surface !== "hud" || typeof o.stack !== "boolean"))
      throw new TypeErrorC("mount()'s stack is a boolean for a HUD root");
    if (o.for !== undefined && !(finite(o.for) && o.for >= 0 && o.for <= 86400))
      throw new TypeErrorC("mount()'s for is the seconds it shows before it unmounts itself (playing its exit), 0 to "
        + "86400");
    if (o.map !== undefined && (!MAPS.includes(o.map) || o.surface !== "map"))
      throw new TypeErrorC("mount()'s map is the map screen a map root shows on: "
        + MAPS.map((x) => "\"" + x + "\"").join(", ") + ", with surface \"map\"");
    if (o.surface === "pause" && (typeof o.id !== "string" || !/^[a-z0-9_-]{1,48}$/.test(o.id)))
      throw new TypeErrorC("a pause mount needs the id of a registered page");
    if (o.underFrame !== undefined && typeof o.underFrame !== "boolean")
      throw new TypeErrorC("mount()'s underFrame is a boolean for a pause page");
    if (o.surface === "slot" && (typeof o.mod !== "string" || typeof o.name !== "string"))
      throw new TypeErrorC("a slot's mount() names its owner and the slot: { surface: \"slot\", mod: \"owner/mod\", "
        + "name: \"its-slot\" }");
    {   // (a surface mount() can see, by its options or its element: refused here, as every call is; one a component of
        // the mod's renders is refused at the flush, when its root is known)
      const host = HOST.get(el.type) || (el.type === World ? "World" : undefined);
      const surface = o.surface === "slot" ? "slot" : o.surface || SURFACE_OF[host];
      if (surface)
        needSurface(surface, host || { hud: "Hud", window: "Window", settings: "SettingsPage", debug: "DebugPage", pause: "PausePage",
          world: "World", map: "map root" }[surface]);
    }
    wire();
    const r = { element: o.surface === "pause" ? pauseContent(el) : el, opts: { surface: o.surface, mod: o.mod, name: o.name, focus: o.focus, hideWithGame: o.hideWithGame,
      region: o.region, id: o.id, title: o.title, anchor: o.anchor, margin: o.margin, stack: o.stack, for: o.for, map: o.map,
      underFrame: o.underFrame },
      open: !!o.open, id: 0, shown: false, surface: null, dead: false, debugOpen: false };
    r.fiber = newFiber(ROOT_F, null, "", null, null);
    r.fiber.root = r;
    if (r.opts.surface === "pause") {
      if (pauseBodies.has(r.opts.id))
        throw new L.LimitError("This pause page already has a body. Use update() or unmount() first");
      r.pausePage = pausePage;
      pauseBodies.set(r.opts.id, r);
    }
    roots.add(r);
    try {
      markDirty(r.fiber);
    } catch (e) {
      dirty.delete(r.fiber);
      forgetRoot(r);
      throw e;
    }
    const handle = {
      update(next) {
        if (r.dead)
          return;
        if (!isElement(next))
          throw new TypeErrorC("update() takes an element");
        r.element = r.opts.surface === "pause" ? pauseContent(next) : next;
        markDirty(r.fiber);
      },
      open() {
        if (r.dead || r.open)
          return;
        r.open = true;
        mountDirty.add(r);
        request();
      },
      close() {
        if (r.dead || !r.open)
          return;
        r.open = false;
        mountDirty.add(r);
        request();
      },
      get isOpen() {
        if (r.dead)
          return false;
        if (r.surface === "debug" || r.opts.surface === "debug")
          return r.debugOpen;   // (the player's: the Mods tab's Debug line or its key opened it, Back closed it)
        return r.surface === "window" || r.opts.surface === "window" ? r.open : true;
      },
      get isMounted() {
        return !r.dead;
      },
      unmount() {
        drop(r);
      },
    };
    if (DISPOSE)
      define(handle, DISPOSE, { value: handle.unmount, enumerable: false });
    return freezeOne(handle);
  }

  // ---- the frame: events in, one batch out ----

  const HANDLER_OF = { press: "onPress", change: "onChange", submit: "onSubmit", focus: "onFocus", blur: "onBlur",
    close: "onClose", layout: "onLayout", move: "onMove", resize: "onResize", pointer: "onPointer", open: "onOpen",
    reset: "onReset", range: "onRange", help: "onHelp", reorder: "onReorder", grab: "onGrab" };
  // (the host's events of its own, not of the player's input (a node laid out, a mount's time out, a List's rows in
  //  view changed, which its data changing does as well as a scroll): what they change renders with the usual slice;
  //  the rest (a press, a change, the focus moved, a tab chosen) with the bigger one)
  const NOT_INPUT = new SetC(["layout", "expire", "range"]);

  /** The host's events of the last frame: [[nodeId, eventName, payload], ...], each to the handler it holds */
  function onEvents(list) {
    fromHost();
    if (list.some((ev) => !NOT_INPUT.has(ev[1])))
      burstUntil = DateNow() + BURST_MS;   // (the player's input: what it changes is rendered with the bigger slice)
    const failed = [];
    for (const ev of list) {
      const f = nodes.get(ev[0]);
      if (!f || !f.alive)
        continue;   // (gone since: an event for a node removed in a batch the host had not drawn yet)
      const name = ev[1], prop = HANDLER_OF[name];
      if (name === "expire") {   // (a mount's `for` ran out: the host shows its exit; the mount is let go)
        for (const r of [...roots])
          if (r.id === f.id)
            drop(r);
        continue;
      }
      if (name === "open" || name === "close")   // (a debug page's: before its handlers, the handle says so then)
        for (const r of roots)
          if (r.id === f.id && r.surface === "debug")
            r.debugOpen = name === "open";
      if (name === "close")   // (before its onClose, which may open it again: the handle says closed then)
        for (const r of roots)
          if (r.id === f.id && r.surface === "window") {
            r.open = false;
            r.shown = false;   // (the host hid it, and keeps it mounted: mounting it again opens it again)
            mountDirty.delete(r);   // (an open() or close() this frame asked before the player's close: the close wins)
          }
      const fn = f.handlers && prop ? f.handlers[prop] : null;
      if (!fn)
        continue;
      try {
        if (ev[2] === null || ev[2] === undefined)
          fn();
        else
          fn(ev[2]);
      } catch (e) {
        failed.push(uiError(e, f, "<" + f.host + " " + prop + "> threw"));
      }
    }
    if (failed.length)
      throw failed[0];
  }

  function wire() {
    if (wired)
      return;
    native.onEvents(onEvents);
    wired = true;
  }

  // (not guarded by `flushing`: a request made while a flush runs, by an effect, is the next frame's at the host; and a
  // flush an interrupt cut short leaves `flushing` set, which must not stop the UI for good)
  function request() {
    if (flushRequested)
      return;
    native.requestFlush(flush);
    flushRequested = true;
  }

  /**
   * After a flush cut short (its finally never ran): what it was doing is dropped, and nothing of the fibers is trusted
   * (a render may have stopped half way through its children). Each root's tree is made again from its element, its
   * components' state anew, and resync resets what the host holds, whatever the cut flush's commit did (it may have
   * been applied with the answer never seen). Its effects' cleanups run, as for an unmount.
   */
  function cutShort() {
    outsideRender();
    ops = [];
    effects = [];
    errors = [];
    deferred.clear();
    for (const r of roots) {
      unmount(r.fiber, false);   // (its effects' cleanups queued: they run after this flush's commit)
      r.fiber = newFiber(ROOT_F, null, "", null, null);
      r.fiber.root = r;
      r.id = 0;
      r.shown = false;
      r.surface = null;
      r.debugOpen = false;
      r.fiber.dirty = true;
      dirty.add(r.fiber);
      mountDirty.delete(r);
    }
    nodes.clear();
    resync = true;
  }

  /** Every host node of a fiber again, with new ids (after a batch the host refused: it kept the tree as it was) */
  function reemit(f) {
    if (f.kind === HOST_F) {
      if (f.id)
        nodes.delete(f.id);
      f.id = newId();
      nodes.set(f.id, f);
      sendStyles(f.sent.style);
      ops.push(["create", f.id, f.host, f.sent]);
      if (f.host === "Text")
        ops.push(["text", f.id, f.text]);
      if (f.drawn && f.drawn.length)
        pushDraw(f, f.drawn);
    }
    for (const k of f.kids)
      reemit(k);
    if (f.kind === HOST_F && f.host !== "Text") {
      f.hostKids = [];
      place(f);
    }
  }

  /**
   * Renders what changed and commits it as one batch: at the end of the mod's update round (requestFlush), at most once
   * a frame. Then the effects run. A component that threw takes its mount down (the rest is committed) and the error
   * is thrown when the frame's work is done: a fault of the mod, naming the component.
   */
  function flush() {
    flushRequested = false;
    if (flushing)   // (the last flush was cut short: an interrupt or an out-of-memory skips catch and finally)
      cutShort();
    flushing = true;
    try {
      if (resync) {   // (everything the host holds removed, whatever it kept; every live tree sent again)
        resync = false;
        styleSent.clear();   // (a reset forgets the styles too: each sent again with its first node)
        styleAt.clear();
        ops.push(["reset"]);
        for (const r of roots) {
          r.shown = false;
          r.id = 0;
          reemit(r.fiber);
          try {
            placeRoot(r);
          } catch (e) {
            errors.push(e);
          }
        }
      }
      // (what the last slice left, rendered first, in the order it was left (the page's order: its top first); then
      //  what changed since, parents first)
      readStaleHosts();
      let carried = deferred.size ? [...deferred] : null;
      for (const f of deferred)
        dirty.add(f);
      deferred.clear();
      sliceEnd = DateNow() + SLICE_MS;   // (the wall clock's, where frameCpuMs is null: no bigger slice then)
      sliceCpuMs = burstUntil > DateNow() ? BURST_CPU_MS : SLICE_CPU_MS;
      sliceRenders = 0;
      sliceLooked = 0;
      sliceSpent = BY_CPU && native.frameCpuMs() >= sliceCpuMs;
      let renders = 0;
      for (let pass = 0; dirty.size; pass++) {
        if (renders && overSlice()) {   // (the rest at the next flush)
          for (const f of dirty)
            deferred.add(f);
          dirty.clear();
          break;
        }
        if (pass >= RENDER_PASSES) {
          errors.push(new ErrorC("longshot/ui: the UI rendered " + RENDER_PASSES + " times in one frame (a component "
            + "sets state every time it renders?): the rest waits for the next frame"));
          break;
        }
        let list = [...dirty].sort((a, b) => a.depth - b.depth);
        if (carried) {
          const first = new SetC(carried);
          list = carried.concat(list.filter((f) => !first.has(f)));
          carried = null;
        }
        for (const f of list) {
          if (!f.alive || !dirty.has(f) || (f.root && f.root.dead))
            continue;
          if (renders++ && overSlice()) {
            deferred.add(f);
            dirty.delete(f);
            continue;
          }
          const r = f.root, mark = ops.length, idMark = nextId, id = r.id;
          try {
            renderAgain(f);
          } catch (e) {
            errors.push(e);
            tearDown(r, mark, idMark, id);   // (id: the root as the host has it once the ops kept are applied)
          }
        }
      }
      sliceEnd = 0;
      for (const r of mountDirty)
        if (!r.dead)
          syncMount(r);
      mountDirty.clear();
      if (styleIdle.size)
        dropIdleStyles();
      if (ops.length) {
        const batch = ops;
        ops = [];
        styleAt.clear();
        const ok = native.commit(batch, takeBlob());
        if (!ok)   // (refused whole, a fault already, which the log explains: the host kept what it had, so that is
                   //  reset and every tree sent again, next frame)
          resync = true;
      }
      const done = cleanups;
      cleanups = [];
      for (const c of done)
        try {
          c.fn();
        } catch (e) {
          errors.push(uiError(e, c.f, "an effect's cleanup threw"));
        }
      const run = effects;
      effects = [];
      for (const f of run) {
        f.effects = false;
        if (!f.alive || (f.root && f.root.dead))
          continue;
        for (const hk of f.hooks) {
          if (!hk.pending)
            continue;
          const fn = hk.pending;
          hk.pending = null;
          try {
            if (hk.cleanup) {
              const c = hk.cleanup;
              hk.cleanup = null;
              c();
            }
            const c = fn();
            if (c !== undefined && typeof c !== "function")
              throw new TypeErrorC("an effect returns nothing or its cleanup function (it returned " + typeof c + ")");
            hk.cleanup = c || null;
          } catch (e) {
            errors.push(uiError(e, f, "an effect threw"));
          }
        }
      }
      unwatch();
    } finally {
      flushing = false;
      sliceEnd = 0;
    }
    if (dirty.size || deferred.size || mountDirty.size || resync)
      request();
    else
      burstUntil = 0;   // (nothing left to render, the effects' state too: the next input or opening starts it again)
    if (errors.length) {
      const e = errors[0];
      errors = [];
      throw e;
    }
  }

  // ---- the elements ----

  function hostElement(name) {
    const fn = { [name](props) {
      throw new TypeErrorC(name + " is an element: use it in JSX (<" + name + " />) or h(" + name + ", props), not as "
        + "a function");
    } }[name];
    HOST.set(fn, name);
    return fn;
  }

  // (the elements are UI's primitives, its kit TypeScript over them: game/modapi/ui/kit.tsx)
  const E = {};
  for (const name of ["Box", "Text", "Image", "Icon", "Pressable", "Slider", "Choice", "Keybind", "TextInput",
    "Scroll", "ButtonPrompt", "Window", "Compare"])
    E[name] = hostElement(name);
  const HostTabs = hostElement("Tabs"), HostList = hostElement("List"), HostCanvas = hostElement("Canvas"),
    HostWorld = hostElement("World"), HostSlot = hostElement("Slot"), HostMapAnchor = hostElement("MapAnchor"),
    HostMapSide = hostElement("MapSide");

  const internal = (fn, label) => {
    fn.internal = true;
    if (label)
      fn.displayName = label;
    return fn;
  };

  /** Tabs: `selected` and onChange(index) as the other inputs; without `selected` it keeps the tab itself */
  function Tabs(props) {
    const [own, setOwn] = useState(0);
    const controlled = props.selected !== undefined && props.selected !== null;
    const p = {};
    for (const k of keysOf(props))
      if (k !== "onChange")
        p[k] = props[k];
    p.selected = controlled ? props.selected : own;
    p.onChange = (i) => {
      if (!controlled)
        setOwn(i);
      if (props.onChange)
        props.onChange(i);
    };
    return element(HostTabs, p, null);
  }
  internal(Tabs, "Tabs");

  const ListItem = internal(function ListItem(p) {
    return p.render(p.item, p.index);
  }, "List item");

  /** Whether a List's item renders as it did: the same render, the same item or one whose own fields are the same
   *  (shallowEqual: a selector that makes its items anew each update keeps the rows that did not change), and the same
   *  index, unless render takes the item alone (render.length 1: a row that moved up keeps its render). Without this,
   *  every row of a List rendered again each frame its list was made anew: some 30 us a row in QuickJS, a 200-row
   *  List past the 5 ms a callback may */
  function sameItem(a, b) {
    return a.render === b.render && (a.index === b.index || b.render.length === 1) && shallowEqual(a.item, b.item);
  }


  // (the rows a List renders before the UI thread says which show: a screenful of the menu's rows)
  const LIST_FIRST_ROWS = 24;

  /** List: virtualised. `items` (an array) or `count` (render(index, index) then), every row
   *  `itemSize` virtual px along the list; render(item, index) makes a row (a component of its own: it may use hooks),
   *  keyOf(item, index) its key. Only the rows that show are rendered: the UI thread says which (its "range" event,
   *  with some to spare), and lays row k of the children out at (first + k) * itemSize. onPress(item, index),
   *  onChange(index, item) as the selection moves, onRange({ first, last }) as it scrolls */
  function VirtualList(props) {
    const items = props.items, render = props.render, keyOf = props.keyOf;
    if (items !== undefined && !isArray(items))
      throw new TypeErrorC("<List>'s items is an array (or leave it out and give count)");
    const count = items !== undefined ? items.length : props.count;
    if (typeof count !== "number" || !(count >= 0) || count % 1 !== 0)
      throw new TypeErrorC("<List> needs its items (an array) or its count (a whole number of rows)");
    if (typeof render !== "function")
      throw new TypeErrorC("<List>'s render is a function (item, index) => element");
    if (typeof props.itemSize !== "number" || !(props.itemSize > 0))
      throw new TypeErrorC("<List>'s itemSize is every row's size along the list, virtual px, more than 0: the game "
        + "lays the rows out by it, and renders only those that show");
    const [range, setRange] = useState(() => [0, LIST_FIRST_ROWS - 1]);
    const first = MathC.max(0, MathC.min(range[0], count - 1)), last = MathC.min(range[1], count - 1);
    const item = (i) => items !== undefined ? items[i] : i;
    const p = {};
    for (const k of keysOf(props))
      if (!["items", "count", "render", "keyOf", "onPress", "onChange", "onRange"].includes(k))
        p[k] = props[k];
    p.count = count;
    p.first = first;
    p.onRange = (r) => {
      const a = r !== null && typeof r === "object" ? r.first : NaN, b = r !== null && typeof r === "object" ? r.last : NaN;
      if (finite(a) && finite(b) && (a !== range[0] || b !== range[1]))
        setRange([a, b]);
      if (props.onRange)
        props.onRange(r);
    };
    if (props.onPress)
      p.onPress = (i) => props.onPress(item(i), i);
    if (props.onChange)
      p.onChange = (i) => props.onChange(i, item(i));
    const kids = [];
    for (let i = first; i <= last; i++)
      kids.push(element(ListItem, { item: item(i), index: i, render }, typeof keyOf === "function" ? keyOf(item(i), i)
        : i));
    p.children = kids;
    return element(HostList, p, null);
  }
  internal(VirtualList, "List");

  /** settingSpec(id): one of the mod's declared settings as its row takes it ({ id, type, label, help, options, min, max,
   *  step, unit, maxLength, secret, restart }), null for an id its manifest does not declare: the kit's SettingRow reads it */
  function settingSpec(id) {
    return JSONC.parse(native.settings.spec(StringC(id)));
  }

  /** settingState(id): what one of the mod's declared settings' rows says beside its help now, as the Insert menu's
   *  row says it ({ hint, locked, shown }: a choice's line of help of the option shown, why it is locked, and the value
   *  a lock shows, null for its own), null while the game cannot say: the kit's SettingRow reads it each frame */
  function settingState(id) {
    return JSONC.parse(native.settings.state(StringC(id)));
  }

  /** measure(text, style?): text's size as the game lays it out ({ width, height }, virtual px): its fonts, its
   *  shaping and its line height, in a style (an id of styles(), an object, or an array of them: their properties
   *  merged, later ones winning), on one line per line of the text */
  function measure(text, style) {
    const t = wellFormed(typeof text === "string" ? text : StringC(text));
    let sid = null;
    if (style !== undefined && style !== null) {
      const ref = styleRef(style, "measure()'s style");
      if (isArray(ref)) {   // (one style of their properties merged: the host measures by one)
        const merged = {};
        for (const id of ref)
          for (const k of keysOf(styleDefs.get(id)))
            if (!STYLE_STATES.includes(k))
              merged[k] = styleDefs.get(id)[k];
        sid = intern(merged, "measure()'s style");
      } else {
        sid = ref;
      }
    }
    // (the definition too: the host may not have had the style yet, which a batch sends with its first node)
    const r = native.measure(t, sid, sid === null ? null : stringifyJSON(styleDefs.get(sid)));
    return freezeOne({ width: r && finite(r.width) ? r.width : 0, height: r && finite(r.height) ? r.height : 0 });
  }

  /** Slot: a place other mods (and this one) fill by its name, with
   *  mount(element, { surface: "slot", mod: "<this mod's id>", name }): as wide as its parent gives it, as tall as
   *  what fills it */
  function NextSlot(props) {
    if (typeof props.name !== "string" || !props.name)
      throw new TypeErrorC("<Slot> needs its name");
    const p = {};
    for (const k of keysOf(props))
      if (k !== "children")
        p[k] = props[k];
    return element(HostSlot, p, null);
  }
  internal(NextSlot, "Slot");

  /** ModPage: another mod's settings page (its "settings" root) drawn in its place, with its own
   *  events (ui.settings; the Mods tab's) */
  function NextModPage(props) {
    if (typeof props.of !== "string" || !props.of)
      throw new TypeErrorC("<ModPage> needs of: the mod whose page it shows");
    const p = { of: props.of };
    if (props.style !== undefined)
      p.style = props.style;
    return element(HostSlot, p, null);
  }
  internal(NextModPage, "ModPage");

  // ---- Canvas: a draw list made in JavaScript when the canvas renders (spec 11.2) ----

  // The caps the host keeps (game/crates/ui's caps): over one, the call throws here, with what to do, before a batch is refused
  const CANVAS_CMDS = 10000, PATH_POINTS = 1024, DRAW_TEXT = 1024, CLIP_DEPTH = 16, COORD = 16384;
  // (the canvas's colours: "#rrggbb", "#rrggbbaa" or the theme's tokens, "$accent"; its ink "$ink")
  const INK = "$ink";
  const HEX = /^#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
  const FITS = ["contain", "cover", "fill", "none"];

  /**
   * The draw list of onDraw(d): d's calls, in order, as the "draw" op's commands (docs/modding/ui.md, Free drawing).
   * Coordinates are the canvas's own virtual px from its top-left; what passes its box is cut.
   */
  const drawColors = new SetC();   // the draw lists' colours found good (strings only)

  // (the checks, made once: a canvas drawn every frame makes no closure, no array but its commands, a command no
  //  more than its own array; each throws with what is wrong, in the old words)
  function drawNum(fn, name, v, lo, hi, dflt) {
    if (v === undefined && dflt !== undefined)
      return dflt;
    if (typeof v !== "number" || !(v >= lo && v <= hi))
      throw new TypeErrorC("d." + fn + ": " + name + " is a number from " + lo + " to " + hi + " (it was "
        + (typeof v === "number" ? v : typeof v) + ")");
    return v;
  }
  function drawColor(fn, name, v) {
    if (v === undefined || v === null)
      return null;
    if (drawColors.has(v))   // (a colour seen before: a graph's hundred bars of three colours test each once)
      return v;
    if (typeof v !== "string" || !(TOKEN.test(v) || HEX.test(v)))
      throw new TypeErrorC("d." + fn + ": " + name + " is a theme token (\"$accent\"), \"#rrggbb\" or \"#rrggbbaa\" "
        + "(it was " + StringC(v) + ")");
    if (drawColors.size < 1024)
      drawColors.add(v);
    return v;
  }
  function drawOpts(fn, o) {
    if (o === null || typeof o !== "object")
      throw new TypeErrorC("d." + fn + " takes an object of its options ({ x, y, ... })");
    return o;
  }
  /** The recording the drawing methods add to (record's; null outside an onDraw: a call then adds nothing) */
  let rec = null;
  /** Whether a drawing method's d is the canvas being drawn (a d kept past its onDraw adds nothing, as before) */
  const drawing = (self) => rec !== null && (self === undefined || self === rec.d || self === DRAW_METHODS);
  /** A command checked and made, added to the canvas being drawn: not by a d kept past its onDraw (its calls still
   *  checked and throwing as before, adding nothing) */
  function drawPush(self, c) {
    if (!drawing(self))
      return;
    if (rec.cmds.length >= CANVAS_CMDS)
      throw new RangeErrorC("a Canvas draws at most " + CANVAS_CMDS + " commands: draw fewer, or split it into Canvases");
    rec.cmds.push(c);
  }
  /** A typed array's numbers added to the canvas's (its index among them), checked natively when sent */
  function drawNums(self, fn, name, a, n) {
    if (!(a instanceof Float32ArrayC) && !(a instanceof Float64ArrayC))
      throw new TypeErrorC("d." + fn + ": " + name + " is a Float32Array or a Float64Array");
    if (a.length < n)
      throw new RangeErrorC("d." + fn + ": " + name + " has " + a.length + " numbers, fewer than " + n);
    if (!drawing(self))
      return -1;
    const at = rec.nums;
    rec.bufs.push(a.length === n ? a : a.subarray(0, n));
    rec.nums += n;
    return at;
  }
  const drawCount = (fn, v, hi) => drawNum(fn, "n", v, 0, hi) | 0;
  // (a shape with neither fill nor stroke is filled with the ink)
  const noPaint = (o) => o.fill === undefined && o.stroke === undefined;
  const C = COORD;
  /** The drawing methods, one set for every canvas */
  const DRAW_METHODS = {
    rect(o) {
      drawOpts("rect", o);
      const none = noPaint(o);
      const fill = none ? INK : drawColor("rect", "fill", o.fill);
      const stroke = none ? null : drawColor("rect", "stroke", o.stroke);
      drawPush(this, ["rect", drawNum("rect", "x", o.x, -C, C), drawNum("rect", "y", o.y, -C, C),
        drawNum("rect", "w", o.w, 0, C), drawNum("rect", "h", o.h, 0, C), fill, stroke,
        drawNum("rect", "lineWidth", o.lineWidth, 0, 64, 2), drawNum("rect", "radius", o.radius, 0, C / 2, 0)]);
    },
    line(o) {
      drawOpts("line", o);
      drawPush(this, ["line", drawNum("line", "x1", o.x1, -C, C), drawNum("line", "y1", o.y1, -C, C),
        drawNum("line", "x2", o.x2, -C, C), drawNum("line", "y2", o.y2, -C, C),
        o.color === undefined ? INK : drawColor("line", "color", o.color),
        drawNum("line", "lineWidth", o.lineWidth, 0, 64, 2)]);
    },
    circle(o) {
      drawOpts("circle", o);
      const none = noPaint(o);
      const fill = none ? INK : drawColor("circle", "fill", o.fill);
      const stroke = none ? null : drawColor("circle", "stroke", o.stroke);
      drawPush(this, ["circle", drawNum("circle", "x", o.x, -C, C), drawNum("circle", "y", o.y, -C, C),
        drawNum("circle", "r", o.r, 0, C / 2), fill, stroke, drawNum("circle", "lineWidth", o.lineWidth, 0, 64, 2)]);
    },
    path(o) {
      drawOpts("path", o);
      const pts = o.points;
      if (!isArray(pts))
        throw new TypeErrorC("d.path: points is an array of [x, y] pairs, or of numbers x0, y0, x1, y1...");
      // (flat numbers, a graph's, checked and copied in one plain loop; drawNum only to say what is wrong)
      const n = pts.length;
      let flat;
      if (n && !isArray(pts[0])) {
        flat = new ArrayC(n);
        for (let i = 0; i < n; i++) {
          const v = pts[i];
          if (typeof v === "number" && v >= -C && v <= C)
            flat[i] = v;
          else {
            flat = null;   // (a pair or a bad value among them: the general loop below, its checks and words)
            break;
          }
        }
      }
      if (!flat) {
        flat = [];
        for (let i = 0; i < n; i++) {
          const p = pts[i];
          if (isArray(p))
            flat.push(drawNum("path", "a point's x", p[0], -C, C), drawNum("path", "a point's y", p[1], -C, C));
          else
            flat.push(drawNum("path", "a coordinate", p, -C, C));
        }
      }
      if (flat.length % 2 || flat.length < 4 || flat.length > 2 * PATH_POINTS)
        throw new RangeErrorC("d.path: a path has 2 to " + PATH_POINTS + " points (it has " + flat.length / 2 + ")");
      const none = noPaint(o);
      drawPush(this, ["path", flat, none ? null : drawColor("path", "fill", o.fill),
        none ? INK : drawColor("path", "stroke", o.stroke), drawNum("path", "lineWidth", o.lineWidth, 0, 64, 2),
        o.closed === true, none || o.fillTo === undefined || o.fill === undefined || o.fill === null ? null
          : drawColor("path", "fillTo", o.fillTo)]);
    },
    text(text, o) {
      drawOpts("text", o);
      if (typeof text === "number")
        text = StringC(text);
      if (typeof text !== "string")
        throw new TypeErrorC("d.text: its first argument is the text (a string)");
      text = wellFormed(text);
      if (text.length > DRAW_TEXT)   // (a cheap first check; the host counts its UTF-8 bytes)
        throw new RangeErrorC("d.text: a text is at most " + DRAW_TEXT + " bytes");
      const align = o.align === undefined ? "start" : o.align;
      if (align !== "start" && align !== "center" && align !== "end")
        throw new TypeErrorC("d.text: align is \"start\", \"center\" or \"end\"");
      drawPush(this, ["text", drawNum("text", "x", o.x, -C, C), drawNum("text", "y", o.y, -C, C), text,
        o.color === undefined ? INK : drawColor("text", "color", o.color), textSize("text", o.size), align,
        o.weight === "bold", o.shadow === undefined ? null : drawColor("text", "shadow", o.shadow), drawFont("text", o.font),
        o.shadowWidth === undefined || o.shadowWidth === null ? null : drawNum("text", "shadowWidth", o.shadowWidth, 0, 16),
        o.shadowRing === true, ...(o.dropShadow === undefined || o.dropShadow === null ? NO_DROP : dropShadow(o.dropShadow)),
        o.tabular === true]);
    },
    image(src, o) {
      drawOpts("image", o);
      if (typeof src !== "string")
        throw new TypeErrorC("d.image: its first argument is the src, a PNG of the mod's folder (\"images/pin.png\")");
      const size = o.size === undefined ? undefined : drawNum("image", "size", o.size, 0, C);
      const fit = o.fit === undefined ? "contain" : o.fit;
      if (!FITS.includes(fit))
        throw new TypeErrorC("d.image: fit is \"contain\", \"cover\", \"fill\" or \"none\"");
      const w = drawNum("image", "w", o.w === undefined ? size : o.w, 0, C),
        h = drawNum("image", "h", o.h === undefined ? size : o.h, 0, C);
      // (x, y: its top-left; with size alone, its middle, as a marker's)
      const mid = o.w === undefined && o.h === undefined;
      const x = drawNum("image", "x", o.x, -C, C) - (mid ? w / 2 : 0),
        y = drawNum("image", "y", o.y, -C, C) - (mid ? h / 2 : 0);
      drawPush(this, ["image", src, MathC.max(-C, x), MathC.max(-C, y), w, h, drawColor("image", "tint", o.tint), fit]);
    },
    clip(o, fn) {
      drawOpts("clip", o);
      if (typeof fn !== "function")
        throw new TypeErrorC("d.clip(rect, fn): fn draws what is cut to rect");
      const r = drawing(this) ? rec : null;
      if (r !== null && r.clips >= CLIP_DEPTH)
        throw new RangeErrorC("d.clip: clips go " + CLIP_DEPTH + " deep at most");
      if (r !== null)
        drawPush(r.d, ["clip", drawNum("clip", "x", o.x, -C, C), drawNum("clip", "y", o.y, -C, C),
          drawNum("clip", "w", o.w, 0, C), drawNum("clip", "h", o.h, 0, C)]);
      if (r === null) {   // (a d kept past its onDraw: its fn called all the same, adding nothing)
        fn(this);
        return;
      }
      r.clips++;
      try {
        fn(r.d);
      } finally {
        r.clips--;
        if (r.cmds.length < CANVAS_CMDS)
          r.cmds.push(["unclip"]);
        else
          r.cmds[r.cmds.length - 1] = ["unclip"];   // (at the cap: its last command makes room for the clip's end)
      }
    },
    polyline(xs, ys, o) {
      drawOpts("polyline", o);
      const n = drawCount("polyline", o.n === undefined ? ys && ys.length : o.n, PATH_POINTS);
      const yAt = drawNums(this, "polyline", "ys", ys, n);
      const xAt = xs === null || xs === undefined ? -1 : drawNums(this, "polyline", "xs", xs, n);
      drawPush(this, ["polyline", xAt, yAt, n, drawNum("polyline", "x0", o.x0, -C, C, 0),
        drawNum("polyline", "dx", o.dx, -C, C, 1), o.color === undefined ? INK : drawColor("polyline", "color", o.color),
        drawNum("polyline", "lineWidth", o.lineWidth, 0, 64, 2)]);
    },
    area(xs, ys, o) {
      drawOpts("area", o);
      const n = drawCount("area", o.n === undefined ? ys && ys.length : o.n, PATH_POINTS);
      const yAt = drawNums(this, "area", "ys", ys, n);
      const xAt = xs === null || xs === undefined ? -1 : drawNums(this, "area", "xs", xs, n);
      drawPush(this, ["area", xAt, yAt, n, drawNum("area", "x0", o.x0, -C, C, 0), drawNum("area", "dx", o.dx, -C, C, 1),
        drawNum("area", "base", o.base, -C, C), o.fill === undefined ? INK : drawColor("area", "fill", o.fill),
        o.fillTo === undefined ? null : drawColor("area", "fillTo", o.fillTo)]);
    },
    rects(r, o) {
      drawOpts("rects", o);
      const n = drawCount("rects", o.n === undefined ? r && r.length / 4 : o.n, CANVAS_CMDS);
      const at = drawNums(this, "rects", "the rects (x, y, w, h each)", r, n * 4);
      drawPush(this, ["rects", at, n, o.color === undefined ? INK : drawColor("rects", "color", o.color)]);
    },
    bars(parts, o) {
      drawOpts("bars", o);
      if (!isArray(parts) || parts.length > 16)
        throw new TypeErrorC("d.bars: parts is an array of at most 16 typed arrays, the bars' values bottom up");
      const cols = o.colors;
      if (!isArray(cols) || cols.length !== parts.length)
        throw new TypeErrorC("d.bars: colors is an array, a colour each part");
      const n = drawCount("bars", o.n === undefined ? parts.length && parts[0].length : o.n, PATH_POINTS / 2 - 1);
      const ats = [], colors = [];
      for (let i = 0; i < parts.length; i++) {
        ats.push(drawNums(this, "bars", "a part", parts[i], n));
        colors.push(drawColor("bars", "a colour", cols[i]));
      }
      drawPush(this, ["bars", n, drawNum("bars", "x0", o.x0, -C, C, 0), drawNum("bars", "w", o.w, 0, C),
        drawNum("bars", "floor", o.floor, -C, C), drawNum("bars", "ceil", o.ceil, -C, C, -C),
        drawNum("bars", "scale", o.scale, 0, C, 1), ats, colors]);
    },
    measure(text, o) {
      const size = textSize("measure", o && o.size);
      const t = typeof text === "string" ? text : StringC(text);
      // (a style's fontSize is 6 at the least: a smaller Canvas text measured at 6 and scaled, its size in proportion,
      //  as the host measures at a virtual px a pixel)
      const at = size < 6 ? 6 : size;
      const font = drawFont("measure", o && o.font), def = { fontSize: at,
        fontWeight: o && o.weight === "bold" ? "bold" : "normal" };
      if (font !== null)
        def.font = font;
      if (o && o.tabular === true)
        def.fontVariantNumeric = "tabular";
      const m = measure(t, def);
      return at === size ? m : freezeOne({ width: m.width * size / at, height: m.height * size / at });
    },
  };

  /**
   * The draw list of onDraw(d): d's calls, in order, as the "draw" op's commands (docs/modding/ui.md, Free drawing).
   * Coordinates are the canvas's own virtual px from its top-left; what passes its box is cut.
   */
  function record(onDraw, width, height) {
    const M = DRAW_METHODS;
    const d = freezeOne({
      width: typeof width === "number" ? width : null,
      height: typeof height === "number" ? height : null,
      rect: M.rect, line: M.line, circle: M.circle, path: M.path, text: M.text, image: M.image, clip: M.clip,
      polyline: M.polyline, area: M.area, rects: M.rects, bars: M.bars, measure: M.measure,
    });
    const was = rec, mine = { cmds: [], clips: 0, d, bufs: [], nums: 0 };
    rec = mine;
    try {
      onDraw(d);
    } finally {
      rec = was;
    }
    const cmds = mine.cmds;
    if (mine.nums) {   // (the typed arrays' numbers, one Float32Array: each copied natively)
      const b = new Float32ArrayC(mine.nums);
      let at = 0;
      for (const a of mine.bufs) {
        b.set(a, at);
        at += a.length;
      }
      cmds.blob = b;
    }
    return cmds;
  }

  const NO_DROP = [null, null];
  /** A Canvas text's drop shadow, { color, y }, as its command's two parts; [null, null] none */
  function dropShadow(v) {
    if (v === undefined || v === null)
      return [null, null];
    if (typeof v !== "object")
      throw new TypeErrorC("d.text: dropShadow is { color, y }");
    return [drawColor("text", "dropShadow.color", v.color), drawNum("text", "dropShadow.y", v.y, -16, 16)];
  }
  /** A Canvas text's font: "ui" (the UI's own, the default) or "game" (the game's menu fonts first); null left out */
  function drawFont(fn, v) {
    if (v === undefined || v === null)
      return null;
    if (v === "ui" || v === "game")
      return v;
    throw new TypeErrorC("d." + fn + ": font is \"ui\" or \"game\"");
  }

  const TEXT_SIZES = { small: 21, body: 27, large: 32, title: 36 };
  function textSize(fn, v) {
    if (v === undefined || v === null)
      return TEXT_SIZES.body;
    if (typeof v === "string" && hasOwn.call(TEXT_SIZES, v))
      return TEXT_SIZES[v];
    if (typeof v === "number" && v >= 2 && v <= 96)
      return v;
    throw new TypeErrorC("d." + fn + ": size is \"small\", \"body\", \"large\", \"title\" or a number from 2 to 96");
  }

  /** Canvas: its place in the layout (width, height, grow) and what it draws: onDraw(d) is called when the Canvas renders
   *  (its props changed, or the component around it rendered it again), and the draw list it makes is sent when it
   *  changed. To animate, render it each frame (useFrame). Its drawing throwing is a fault of its component */
  function Canvas(props) {
    const p = {};
    for (const k of keysOf(props))
      if (k !== "onDraw" && k !== "children")
        p[k] = props[k];
    const onDraw = props.onDraw;
    if (onDraw !== undefined && onDraw !== null && typeof onDraw !== "function")
      throw new TypeErrorC("<Canvas>'s onDraw is a function (d) => { d.rect(...) ... }");
    const handle = props.canvas;
    if (handle !== undefined && handle !== null && !(handle instanceof CanvasHandle))
      throw new TypeErrorC("<Canvas>'s canvas is a handle of useCanvas()");
    delete p.canvas;
    p[CANVAS] = handle || null;
    // (with a handle and no onDraw: what its last redraw drew, so a render keeps it)
    p[DRAW] = onDraw ? record(onDraw, props.width, props.height) : handle ? handle.list : null;
    return element(HostCanvas, p, null);
  }
  internal(Canvas, "Canvas");

  /** A Canvas's handle (useCanvas): redraw(fn) records fn's drawing and sends it to the Canvas at once, one native
   *  call, without rendering anything: the reconciler for the tree, this for the node drawn every few frames */
  function CanvasHandle() {
    this.f = null;      // (the host fiber of the Canvas it is given to)
    this.list = null;   // (its last drawing)
  }
  CanvasHandle.prototype.redraw = function redraw(fn) {
    if (typeof fn !== "function")
      throw new TypeErrorC("redraw takes a function (d) => { ... }");
    const list = record(fn, null, null);
    this.list = list;
    const f = this.f;
    if (!f || !f.alive || !f.id)
      return false;   // (not shown yet: its Canvas draws it when it is)
    f.drawn = list;
    // (a batch being made, or one asked for this frame (a root.update just before, a new drift with it): in that one,
    //  so both land on the same present)
    if (flushing || flushRequested || ops.length || resync) {
      pushDraw(f, list);
      request();
      return true;
    }
    pushDraw(f, list);
    const batch = ops;
    ops = [];
    if (!native.commit(batch, takeBlob()))
      resync = true, request();
    return true;
  };
  freezeOne(CanvasHandle.prototype);

  /** A handle made outside a component (a mod's module-level drawing): as useCanvas's */
  function createCanvas() {
    return new CanvasHandle();
  }
  /** A handle for a Canvas drawn in the hot path: `<Canvas canvas={c} />`, then `c.redraw(d => ...)` whenever its data
   *  changes, from an event, a timer or useFrame (docs/modding/ui.md, "Drawing without rendering") */
  function useCanvas() {
    const [hk, first] = hook("useCanvas", "useCanvas");
    if (first)
      hk.value = new CanvasHandle();
    return hk.value;
  }

  /** Hides the game's own HUD (hearts, buttons, map, text boxes, ocarina) while the handle lives: a photo mode's
   *  (camera.write). The host gives
   *  `native.hideGameHud()` (a function that shows it again, api::services::ui: the game's 2D layer, counted with
   *  every mod's hides) */
  function hideGameHud() {
    let show = native.hideGameHud();   // (throws PermissionError without camera.write: the host's check)
    const handle = {
      release() {
        if (show) {
          const s = show;
          show = null;
          s();
        }
      },
    };
    if (DISPOSE)
      define(handle, DISPOSE, { value: handle.release, enumerable: false });
    return freezeOne(handle);
  }

  /** Shows a command on the game's action ring (a label of LayoutMsg/DoCommand_00.msbt: "Talk", "Check", "FatalBlow"
   *  ...) on a Switch button ("A", "B", "X" or "Y") while the handle lives, in place of the game's own (ui.hud).
   *  The host gives `native.showActionPrompt(button, command)` (a function that gives the ring back,
   *  api::services::camera: the newest prompt held, of all mods, shows) */
  function showActionPrompt(button, command) {
    return hudHandle(native.showActionPrompt(button, command));
  }

  function setHudVisibility(element, visible) {
    return hudHandle(native.setHudVisibility(element, visible));
  }

  function hudHandle(clear) {
    const handle = {
      release() {
        if (clear) {
          const c = clear;
          clear = null;
          c();
        }
      },
    };
    if (DISPOSE)
      define(handle, DISPOSE, { value: handle.release, enumerable: false });
    return freezeOne(handle);
  }

  const finite = (v) => typeof v === "number" && v === v && v !== Infinity && v !== -Infinity;

  /** notify(text, { key, seconds }): a short message at the top of the screen, drawn by the game (ui.hud): 1 to 10
   *  seconds (3), three a mod at once; key replaces the mod's notice of that key (docs/modding/ui.md) */
  function notify(text, options) {
    const o = options === undefined || options === null ? {} : options;
    if (typeof text !== "string")
      throw new TypeErrorC("notify()'s text is a string");
    if (o.key !== undefined && typeof o.key !== "string")
      throw new TypeErrorC("notify()'s key is a string");
    if (o.seconds !== undefined && !finite(o.seconds))
      throw new TypeErrorC("notify()'s seconds is a finite number");
    native.notify(text, o.key === undefined ? null : o.key, o.seconds === undefined ? null : o.seconds);
  }

  /** A position: { x, y, z } (a Vec3, an actor's position) or [x, y, z]; what names it in messages */
  function vec3(v, what) {
    if (isArray(v) && v.length === 3 && finite(v[0]) && finite(v[1]) && finite(v[2]))
      return { x: v[0], y: v[1], z: v[2] };
    if (v !== null && typeof v === "object" && finite(v.x) && finite(v.y) && finite(v.z))
      return { x: v.x, y: v.y, z: v.z };
    throw new TypeErrorC(what + " is a position: { x, y, z } or [x, y, z], metres");
  }

  /** A World's at as the host takes it: { x, y, z }, or { actor: { id, generation } } for an Actor handle, an actor's
   *  snapshot or event (its actor, or its key) or a key ("12.3") */
  function worldAt(v) {
    if (typeof v === "string") {
      const dot = v.indexOf(".");
      const id = +v.slice(0, dot), generation = +v.slice(dot + 1);
      if (dot > 0 && id >= 1 && generation >= 0 && id % 1 === 0 && generation % 1 === 0)
        return { actor: { id, generation } };
      throw new TypeErrorC("<World>'s at is a position, an actor, or an actor's key (\"12.3\"); it was "
        + JSONC.stringify(v));
    }
    if (v !== null && typeof v === "object" && !isArray(v)) {
      const ref = native.actorRef(v);
      if (isArray(ref))
        return { actor: { id: ref[0], generation: ref[1] } };
      if (hasOwn.call(v, "actor") && v.actor !== null && typeof v.actor === "object") {
        const r = native.actorRef(v.actor);
        if (isArray(r))
          return { actor: { id: r[0], generation: r[1] } };
      }
      if (typeof v.key === "string")
        return worldAt(v.key);
    }
    return vec3(v, "<World>'s at");
  }

  /** World: its children placed over the game's picture above a point of the world (at: a position, or an actor the
   *  host follows each frame with no script running), offset metres from it, shown within maxDistance metres of the
   *  camera (30 by default) and faded out over the last `fade` metres, hidden where the scene is in front of it as
   *  `occlude` says; display only (gfx.world, docs/modding/ui.md) */
  function World(props) {
    const p = {};
    for (const k of keysOf(props))
      if (k !== "at" && k !== "offset")
        p[k] = props[k];
    if (props.at === undefined || props.at === null)
      throw new TypeErrorC("<World> needs its at: a position or an actor");
    p.at = worldAt(props.at);
    if (props.offset !== undefined && props.offset !== null)
      p.offset = vec3(props.offset, "<World>'s offset");
    return element(HostWorld, p, null);
  }
  internal(World, "World");

  /** MapAnchor: its children over a spot of the map its map root is on, centred on it and moved there by the host each
   *  frame (the map scrolled, zoomed, its page slid, its floor changed) with no script running; hidden while its spot
   *  is off the map, on a page not loaded or a floor not shown. at: { page, xz: [x, z] } (the page's map space),
   *  { page?, pos } (a point of the world: the page it is on, unless page names one), or marker: { layer, id } (a
   *  marker of the mod's own map layer, followed as the layer changes); floor (none: every floor); offset [x, y]
   *  virtual px from the spot (docs/modding/ui.md "The map surface") */
  function MapAnchor(props) {
    const p = {};
    for (const k of keysOf(props))
      if (k !== "at" && k !== "marker" && k !== "floor" && k !== "offset")
        p[k] = props[k];
    const at = props.at, marker = props.marker;
    const none = (v) => v === undefined || v === null;
    if (none(at) === none(marker))
      throw new TypeErrorC("<MapAnchor> takes at ({ page, xz } or { page?, pos }) or marker ({ layer, id }): one of "
        + "them");
    if (!none(at)) {
      if (typeof at !== "object" || isArray(at))
        throw new TypeErrorC("<MapAnchor>'s at is { page, xz: [x, z] } or { page?, pos: { x, y, z } }");
      if (!none(at.page)) {
        if (typeof at.page !== "string" || at.page === "")
          throw new TypeErrorC("<MapAnchor>'s at.page is a map page's name (\"Field\", a dungeon's)");
        p.mapPage = at.page;
      }
      if (!none(at.xz)) {
        const v = at.xz;
        if (isArray(v) && v.length === 2 && finite(v[0]) && finite(v[1]))
          p.mapXz = [v[0], v[1]];
        else if (v !== null && typeof v === "object" && finite(v.x) && finite(v.z))
          p.mapXz = [v.x, v.z];
        else
          throw new TypeErrorC("<MapAnchor>'s at.xz is [x, z] or { x, z }: metres on the map's page");
        if (p.mapPage === undefined)
          throw new TypeErrorC("<MapAnchor>'s at.xz is a place on a page: give its page too");
      } else if (!none(at.pos))
        p.mapPos = vec3(at.pos, "<MapAnchor>'s at.pos");
      else
        throw new TypeErrorC("<MapAnchor>'s at needs xz (a place on the page) or pos (a point of the world)");
    } else {
      if (typeof marker !== "object" || typeof marker.layer !== "string" || marker.layer === ""
          || (typeof marker.id !== "string" && !finite(marker.id)))
        throw new TypeErrorC("<MapAnchor>'s marker is { layer, id }: a layer of the mod's own and a marker's id in it");
      p.mapLayer = marker.layer;
      p.mapMarker = StringC(marker.id);
    }
    if (!none(props.floor)) {
      if (!finite(props.floor) || props.floor % 1 !== 0)
        throw new TypeErrorC("<MapAnchor>'s floor is a whole number (leave it out: every floor)");
      p.mapFloor = props.floor;
    }
    if (!none(props.offset)) {
      const o = props.offset;
      if (isArray(o) && o.length === 2 && finite(o[0]) && finite(o[1]))
        p.mapOffset = [o[0], o[1]];
      else if (typeof o === "object" && finite(o.x) && finite(o.y))
        p.mapOffset = [o.x, o.y];
      else
        throw new TypeErrorC("<MapAnchor>'s offset is [x, y] or { x, y }, virtual px");
    }
    return element(HostMapAnchor, p, null);
  }
  internal(MapAnchor, "MapAnchor");

  /** MapSide: its children docked beside the pause map (side "right", the default, or "left"), gap virtual px from it
   *  (24), at the map's top, cut to the column beside it; not shown on the minimap (docs/modding/ui.md) */
  function MapSide(props) {
    return element(HostMapSide, props, null);
  }
  internal(MapSide, "MapSide");

  /** project(position): where a point of the world is on the screen this frame, in the 1920x1080 virtual space (a picture
   *  wider than 16:9 is 1080 high and wider than 1920), with visible false behind the camera or off the picture and behind
   *  true behind the camera (x and y then far off the picture, on the side of the camera the point is on); null
   *  when there is no gameplay view (the title screen, a load). Needs state.read */
  function project(position) {
    if (P && typeof P.has === "function" && !P.has("state.read"))
      throw new L.PermissionError("longshot/ui project(): needs the permission \"state.read\": its manifest's (mod.toml) "
        + "\"permissions\" must ask for it, and the player must grant it", { permission: "state.read" });
    const v = vec3(position, "project()'s position");
    const r = native.project(v.x, v.y, v.z);
    if (r === null || r === undefined)
      return null;
    return freezeOne({ x: r.x, y: r.y, visible: !!r.visible, behind: !!r.behind });
  }

  /** screen(): the game's picture as the UI last laid it out, { width, height } in pixels and scale, its pixels a
   *  virtual px (h / 1080, or w / 1920 on a picture narrower than 16:9); null before its first present. For what is
   *  drawn at a size of pixels, not of the virtual screen (the FPS counter's fixed sizes). */
  function screen() {
    const r = native.screen();
    if (r === null || r === undefined)
      return null;
    return freezeOne({ width: r.width, height: r.height, scale: r.scale });
  }

  // ---- the modules ----

  const seen = new SetC();
  function freeze(o) {
    if (o === null || (typeof o !== "object" && typeof o !== "function") || seen.has(o))
      return o;
    seen.add(o);
    freezeOne(o);
    for (const k of keysOf(o))
      freeze(o[k]);
    return o;
  }
  const jsxRuntime = { jsx, jsxs: jsx, jsxDEV: jsx, Fragment };

  // (UI's: docs/modding/ui.md; its kit is longshot/ui/kit, TypeScript over these)
  const ui = {
    h, Fragment, mount, createPausePage, PauseMenu, memo, share: shareValue, styles, measure, settingSpec, settingState,
    useState, useReducer, useRef, useMemo, useEffect, useGame, useSetting, useEvent, useHost, useSyncExternalStore, useFrame,
    useCanvas, createCanvas, Box: E.Box, Text: E.Text, Image: E.Image, Icon: E.Icon, Pressable: E.Pressable, List: VirtualList,
    SliderBase: E.Slider, ChoiceBase: E.Choice, KeybindBase: E.Keybind, TextInputBase: E.TextInput, Scroll: E.Scroll,
    Canvas, ButtonPrompt: E.ButtonPrompt, Window: E.Window, TabsBase: Tabs, World, Slot: NextSlot, ModPage: NextModPage, Compare: E.Compare,
    MapAnchor, MapSide,
    hideGameHud, setHudVisibility, dpadIconAnchor: (element) => native.dpadIconAnchor(element), showActionPrompt, project, screen, notify,
  };
  for (const k of keysOf(ui))
    freeze(ui[k]);
  return { "longshot/ui": freeze(ui), "longshot/ui/jsx-runtime": freeze(jsxRuntime) };
})
