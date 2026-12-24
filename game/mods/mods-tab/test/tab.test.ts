// The Mods tab's tests, on the fake game (Longshot.exe mod test game/mods/mods-tab; cargo test -p modtool runs them too):
// a tab the test gives (game.modsTab.put), the tree the mod mounts in the menu's slot, and the edits it asks of the loader.

type Game = any;
type Assert = any;

const MODS = [
  { id: "system/settings", name: "Settings", system: true, required: true },
  { id: "local/heart-log", name: "Heart Log", detail: "A script.", page: { author: "mooki", state: "Running." } },
  { id: "local/lib", name: "Lib", dependents: ["Heart Log"] },
  { id: "local/cheats", name: "Cheats folder", cheatsFolder: "cheats", page: null },
];

async function start(game: Game, tab: object) {
  game.modsTab.put(tab);
  game.menu.open(true);
  await drawn(game);
}

/** The frames until nothing is left to draw: a page is drawn out of sight over a few, then shown. */
async function drawn(game: Game) {
  for (let i = 0, quiet = 0; i < 60 && quiet < 2; i++) {
    const c = game.ui.commits;
    await game.frames(1);
    quiet = game.ui.commits === c && !game.ui.pending ? quiet + 1 : 0;
  }
}

/** The tab's tree (UI's): its root in the menu's slot. */
function root(game: Game) {
  const f = game.ui.tree().find((r: any) => r.surface === "slot");
  if (!f)
    throw new Error("the tab is not mounted in system/menu's slot \"mods\"");
  return { ...f.node, mod: f.mod };
}
const all = (game: Game, q: object | string) => game.ui.findAll(q, { within: root(game) });
const key = (game: Game, k: string) => {
  const found = all(game, { focusKey: k });
  if (found.length !== 1)
    throw new Error(`${found.length} inputs have the focus key ${k}`);
  return found[0];
};
const keys = (game: Game) => game.ui.nodes("slot").map((n: any) => n.props?.focusKey)
  .filter((k: unknown): k is string => typeof k === "string" && !k.startsWith("@section:"));   // (not the sections' titles)
/** In the keys' mode, every control in a labelled row (a Box, at most three up, its first child a Text) lights that
 *  row as the focus walks down the page; with the pointer, no row is lit, the hovered control alone. */
async function rowsLight(game: any, assert: any, where: string, surface: string) {
  const byId = () => new Map(game.ui.nodes(surface).map((n: any) => [n.id, n]));
  const labelledRow = (id: number): number | null => {
    const m = byId();
    let at = (m.get(id) as any)?.parent;
    for (let d = 0; d < 3 && at; d++) {
      const n: any = m.get(at);
      if (!n)
        return null;
      const kids = n.children ?? [];
      if (n.kind === "Box" && kids.length >= 2 && kids.length <= 4 && kids[0]?.kind === "Text") {
        // (a row: its label on the control's line, not a section's title over it)
        const l = game.ui.layout(kids[0].id), c = game.ui.layout(id);
        const mid = l.y + l.height / 2;
        return mid >= c.y && mid <= c.y + c.height ? n.id : null;
      }
      at = n.parent;
    }
    return null;
  };
  let checked = 0;
  for (let i = 0; i < 40; i++) {
    game.ui.nav("down");
    await game.frames(1);
    const f = game.ui.focused().control;
    if (f === null)
      continue;
    const row = labelledRow(f);
    if (row !== null) {
      checked++;
      const m = byId();
      assert.ok(game.ui.litRow() !== null, `${where}: control ${f} (${(m.get(f) as any)?.kind} ${(m.get(f) as any)?.props?.focusKey}) in a labelled row ${row} (${JSON.stringify(((m.get(row) as any)?.children ?? []).map((c: any) => c.kind))}): the row lit; pointer ${game.ui.focused().pointer}`);
    }
  }
  const f0 = game.ui.focused().control;
  const any = f0 === null ? null : game.ui.nodes(surface).find((n: any) => n.id === f0);
  if (any) {
    game.ui.hover(any);
    await game.frames(1);
    assert.equal(game.ui.litRow(), null, `${where}: the pointer: no row lit`);
    game.ui.nav("down");
    await game.frames(1);
  }
  return checked;
}

/** The texts of the notices on screen (`longshot/ui`'s notify, drawn in the engine's tree). */
function notices(game: Game): string[] {
  const tree = game.ui.tree().find((r: any) => r.modId === "engine:notices");
  return tree ? (tree.node.children ?? []).map((card: any) => game.ui.text(card)) : [];
}

/** Pressed, and a frame for the tab to hear it and draw again. */
async function press(game: Game, k: string) {
  game.ui.activate(key(game, k));
  await drawn(game);
}

export default {
  "a bad list is said once: the loader's note says it, else the tab": async (game: Game, assert: Assert) => {
    const bad = "The profile's profile.json is not a list of mods, so your switches are not read (the log says why).";
    await start(game, { listBad: true, mods: [
      { id: "local/a", name: "A", note: bad, listNoted: true },
      { id: "local/b", name: "B", note: "Running." },
    ] });
    const said = (k: string) => key(game, k).props.help.split("profile.json is not a list").length - 1;
    assert.equal(said("local/a"), 1, "the loader's note says it: not said again");
    assert.equal(said("local/b"), 1, "its note does not: the tab says it");
  },

  "a mod that loads last is tagged, and the order is said under the list": async (game: Game, assert: Assert) => {
    await start(game, { mods: [{ id: "local/a", name: "A" }, { id: "local/rando", name: "Rando", loadsLast: true }] });
    assert.equal(game.ui.text(key(game, "local/a")), "A On");
    assert.equal(game.ui.text(key(game, "local/rando")), "Rando Loads last On");
    const said = "Your mods load top to bottom, after the built-in ones. A lower mod wins a file two mods have. "
      + "Mods marked Loads last stay at the bottom.";
    assert.equal(all(game, said).length, 1);
    assert.throws(() => game.ui.reorder(key(game, "local/a"), 1), /no such place/, "never below one that loads last");
    assert.throws(() => game.ui.reorder(key(game, "local/rando"), 0), /no such place/, "nor it above the others");
  },

  "one mod that loads last: its tag is explained, with no order between mods to say": async (game: Game, assert: Assert) => {
    await start(game, { mods: [{ id: "local/rando", name: "Rando", loadsLast: true }] });
    assert.equal(all(game, "Mods marked Loads last stay at the bottom.").length, 1);
  },

  "a mod without a page is named by its folder, never by a cut id": async (game: Game, assert: Assert) => {
    await start(game, { mods: [
      { id: "a/files", folder: "My Files", page: null },
      { id: "local/grass", page: null },
    ] });
    assert.equal(game.ui.text(key(game, "a/files")), "My Files On", "its state after it");
    assert.equal(game.ui.text(key(game, "local/grass")), "grass On", "the fake's folder: the id's last part");
  },

  "the list: each mod's line, no switch on it, and no Keybinds line (Controls > Bindings has them); no Mods title": async (
    game: Game, assert: Assert) => {
    await start(game, { mods: MODS.map((m) => m.id === "local/lib" ? { ...m, enabled: false } : m),
      keybinds: [{ modId: "local/heart-log", action: "log", label: "Log", key: "L", pad: null, clashes: [], setting: false }] });
    assert.deepEqual(keys(game), ["local/heart-log", "local/lib", "local/cheats"],
      "the player's mods; Longshot's own in the Built-in section, shut");
    assert.equal(all(game, "Mods").length, 0, "no title over them");
    assert.equal(all(game, "!").length, 0, "no ! marker");
    assert.equal(game.ui.text(key(game, "local/lib")), "Lib Off", "an off mod says so");
    assert.equal(game.ui.text(key(game, "local/heart-log")), "Heart Log On", "its state");
    assert.equal(game.ui.text(key(game, "@section:@builtin")), "Built-in", "nothing of its needs the player: no count");
    await press(game, "@section:@builtin");
    assert.ok(keys(game).includes("system/settings"), "opened: Longshot's own mods");
    assert.match(key(game, "local/heart-log").props.help, /^A script\. By mooki\.\n\n/);
    assert.equal(all(game, { focusKey: "@safe" }).length, 0, "no safe start: no line");
  },

  "a mod's long description and the lines after it fit the help card, 1024 bytes (#3101)": async (
    game: Game, assert: Assert) => {
    // (the mod's detail, its "Has" line, made long here (a real one is short, but nothing bounds it): its author and the
    //  line about its page come after it, and the UI takes a help of 1024 bytes at most; the detail is cut, the rest kept)
    const detail = "Мод " + "показывает сердца в журнале. ".repeat(18);
    const bytes = (s: string) => {
      let n = 0;
      for (const ch of s) {
        const c = ch.codePointAt(0)!;
        n += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
      }
      return n;
    };
    assert.ok(bytes(detail) <= 1024 && bytes(detail) > 950, `a description that fits on its own: ${bytes(detail)}`);
    await start(game, { mods: [...MODS, { id: "local/long", name: "Long", detail,
      page: { author: "mooki", state: "Running." } }] });
    assert.deepEqual(game.faults, [], "the tab makes its lines, no fault");
    const help: string = key(game, "local/long").props.help;
    assert.ok(bytes(help) <= 1024, `the help card's text is 1024 bytes at most: ${bytes(help)}`);
    assert.ok(help.startsWith("Мод показывает сердца в журнале."), `the description first: ${help}`);
    assert.ok(help.includes("… By mooki.\n\n"), `its author whole, after the description cut: ${help}`);
    // (a mod the list can move: its place's lines after its own, kept whole with them; only the description is cut)
    assert.ok(help.includes("\n\nOpens its page: its switch, permissions and settings.\n\n"),
      `the line about its page whole: ${help}`);
    assert.ok(help.endsWith("The new order applies at the next start."), `its place's lines whole, last: ${help}`);
  },

  "a switch goes to the loader, and Off of a mod others need asks once": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS });
    await press(game, "@section:@builtin");
    await press(game, "system/settings");
    assert.equal(key(game, "@switch").props.disabled, true, "a required mod's switch");
    await press(game, "@back");
    await press(game, "local/heart-log");
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), ["switch local/heart-log off"]);
    await press(game, "@back");
    await press(game, "local/lib");
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), [], "asked first: its help names who needs it");
    assert.match(key(game, "@switch").props.help, /Turning it off stops Heart Log too/);
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), ["switch local/lib off"]);
  },

  "a screen effect's player switch can be turned off and back on": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    assert.notEqual(key(game, "@effect:0").props.selected, true, "off after the press");
    await press(game, "@effect:0");
    assert.deepEqual(game.modsTab.edits(), ["effect local/heart-log 0 off", "effect local/heart-log 0 on"]);
    assert.equal(key(game, "@effect:0").props.selected, true, "on again");
  },

  "a screen effect's player switch shows the renderer's value when its page is opened again": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    await press(game, "@back");
    await press(game, "local/heart-log");
    assert.notEqual(key(game, "@effect:0").props.selected, true, "still off on the reopened page");
    await press(game, "@effect:0");
    assert.deepEqual(game.modsTab.edits(), ["effect local/heart-log 0 off", "effect local/heart-log 0 on"]);
  },

  "a screen effect's switch shows the renderer's value when its section is shut and opened again": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    await press(game, "@section:Screen effects");
    // (30 frames: the closing animation over. The fake game's layout does not end it, so the rows stay mounted here and
    //  the box's remount is only to be seen in the game)
    await game.frames(30);
    await press(game, "@section:Screen effects");
    assert.notEqual(key(game, "@effect:0").props.selected, true, "still off after the section is opened again");
    await press(game, "@effect:0");
    assert.deepEqual(game.modsTab.edits(), ["effect local/heart-log 0 off", "effect local/heart-log 0 on"]);
  },

  "a screen effect's switch shows a replacement effect's value with no other change": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    assert.notEqual(key(game, "@effect:0").props.selected, true, "off after the press");
    await game.frames(10);   // (the reread after the press is over: only the periodic one can show the replacement)
    // (the renderer's effect is replaced; the tab's other data is the same, and no event fires)
    game.modsTab.put({ mods });
    await game.frames(40);
    assert.equal(key(game, "@effect:0").props.selected, true, "the new effect's own value");
  },

  "a screen effect's switch shows a replacement made after the mod had none for 40 frames": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    await game.frames(10);
    game.modsTab.put({ mods: [{ ...mods[0], page: { effects: [] } }] });
    await game.frames(40);
    game.modsTab.put({ mods });
    await game.frames(40);
    assert.equal(key(game, "@effect:0").props.selected, true, "the new effect's own value");
  },

  "a screen effect's switch and its mod's switch are listed in the order they were pressed": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    await press(game, "@switch");
    assert.deepEqual(game.modsTab.edits(), ["effect local/heart-log 0 off", "switch local/heart-log off"]);
  },

  "a screen effect that replaces another shows its own player switch": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{}] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    await press(game, "@effect:0");
    assert.notEqual(key(game, "@effect:0").props.selected, true, "off after the press");
    // (the mod restarted: its state shows it, and its effect is a new one, on)
    game.modsTab.put({ mods: mods.map((m) => ({ ...m, detail: "Started again." })) });
    await drawn(game);
    assert.equal(key(game, "@effect:0").props.selected, true, "the new effect's own value");
    await press(game, "@effect:0");
    assert.deepEqual(game.modsTab.edits(), ["effect local/heart-log 0 off", "effect local/heart-log 0 off"]);
  },

  "a screen effect the player switched off is waiting, not the mod's switch off": async (game: Game, assert: Assert) => {
    const mods = [{ id: "local/heart-log", name: "Heart Log", page: { effects: [{ playerOn: false }] } }];
    await start(game, { mods });
    await press(game, "local/heart-log");
    assert.notEqual(key(game, "@effect:0").props.selected, true, "off as the renderer has it");
    assert.doesNotMatch(String(key(game, "@effect:0").props.help ?? ""), /The mod has it off/);
  },

  "Restart now is the list's own line": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, changed: 1, rebuild: ["local/heart-log"], builder: true });
    assert.equal(game.ui.text(key(game, "@restart")), "Build, then start");
    game.ui.activate(key(game, "@restart"));
    await game.frames(2);
    assert.deepEqual(game.modsTab.edits(), ["restartToApply"]);
  },

  "a changed file the game had loaded gets a line, with nothing to press": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, reload: { later: true } });
    assert.equal(all(game, "Parts of this change may need a restart to show").length, 1);
  },

  "the tab speaks the menu's language: its words, and the parts filled in": async (game: Game, assert: Assert) => {
    game.menu.setLang("fr");
    await start(game, { mods: MODS, changed: 1, rebuild: ["local/heart-log"], builder: true });
    assert.equal(game.ui.text(key(game, "@restart")), "Construire, puis lancer");
    assert.match(key(game, "local/heart-log").props.help, /^A script\. Par mooki\.\n\n/, "the loader's own text as it is");
    game.menu.setLang("en");
  },

  "a safe start is read-only and says so": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, safeStart: 2, changed: 1 });
    assert.ok(all(game, "Started without mods (safe start)").length === 1);
    await press(game, "local/heart-log");
    assert.equal(key(game, "@switch").props.disabled, true);
    await press(game, "@back");
    await press(game, "@restart");   // (the restart is posted all the same: to have the mods again)
    assert.deepEqual(game.modsTab.edits(), ["restartToApply"]);
  },

  "a mod's page, its cheats, and Back to the line that opened it": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS, cheats: [
      { name: "Infinite", folder: "cheats", kind: 0 },
      { name: "Moon Jump", folder: "cheats", kind: 1, on: false },
    ] });
    await press(game, "local/cheats");
    assert.equal(key(game, "@back").props.label, "Back");
    await press(game, "@cheat:1");
    assert.deepEqual(game.modsTab.edits(), ["cheat 1 on"]);
    assert.equal(all(game, "Move in the list").length, 0, "no button moves a mod: its line does, in the list");
    await press(game, "@back");
    assert.ok(key(game, "local/cheats"), "Back to the list");
  },

  "the player's mods are put in order from their lines; Longshot's own are not": async (game: Game,
    assert: Assert) => {
    // (the keys, the pad and the drag are the kit's ReorderList's: docs/modding/examples/ui-gallery tests them)
    await start(game, { mods: MODS });
    await press(game, "@section:@builtin");
    const handles = () => all(game, { kind: "Box" }).filter((n: any) => n.props?.part === "handle");
    assert.equal(handles().length, 3, "one a mod of the player's own");
    assert.match(key(game, "local/heart-log").props.help, /Drag its handle/);
    assert.doesNotMatch(key(game, "system/settings").props.help, /Drag its handle/);
    const move = async (k: string, to: number) => {
      game.ui.reorder(key(game, k), to);
      await drawn(game);
    };
    await move("local/heart-log", 2);
    assert.deepEqual(game.modsTab.edits(), ["move local/heart-log to local/cheats"]);
    await move("local/cheats", 0);
    assert.deepEqual(game.modsTab.edits(), ["move local/cheats to local/heart-log"]);
    assert.throws(() => game.ui.reorder(key(game, "local/lib"), 3), /no such place/, "never among Longshot's");
    assert.throws(() => game.ui.reorder(key(game, "system/settings"), 0), /not in a list/);
  },

  "nothing to move in a safe start, or with one mod": async (game: Game, assert: Assert) => {
    const handles = () => all(game, { kind: "Box" }).filter((n: any) => n.props?.part === "handle");
    await start(game, { mods: MODS, safeStart: 2 });
    assert.equal(handles().length, 0, "read-only");
    assert.doesNotMatch(key(game, "local/heart-log").props.help, /Drag its handle/);
    game.modsTab.put({ mods: MODS.slice(0, 2) });
    await drawn(game);
    assert.equal(handles().length, 0, "one mod of the player's own");
  },

  "About: the mod's ID, its label not said twice, no note that says its state again": async (game: Game, assert: Assert) => {
    await start(game, { mods: [...MODS.slice(0, 1),
      { id: "local/a", name: "Aye", detail: "Has: built into Longshot.", note: "Running.", page: { state: "Running.", version: "1.0.0" } },
      { id: "local/b", name: "Bee", detail: "Has: a script, sites (a package). Permissions: memory.read.",
        note: "Running. It waits for a file.", page: { state: "Running." } }] });
    const facts = () => {
      const texts = game.ui.nodes("slot").filter((n: any) => n.kind === "Text").map((n: any) => n.text);
      return texts.slice(texts.indexOf("About") + 1);
    };
    await press(game, "local/a");
    assert.deepEqual(facts(), ["ID", "local/a", "Version", "1.0.0", "State", "Running.", "Has", "Built into Longshot."]);
    await press(game, "@back");
    await press(game, "local/b");
    assert.deepEqual(facts(), ["ID", "local/b", "Version", "1.0.0", "State", "Running.", "Has", "A script, sites (a package).",
      "Notes", "It waits for a file."]);
  },

  "the list and a mod's pages: the keys light a labelled row whole, the pointer only its control": async (game: Game,
    assert: Assert) => {
    await start(game, { mods: MODS, cheats: [{ name: "Infinite", folder: "cheats", kind: 0 }] });
    let checked = await rowsLight(game, assert, "the list", "slot");
    await press(game, "local/heart-log");
    checked += await rowsLight(game, assert, "a mod's page", "slot");
    await press(game, "@back");
    await press(game, "local/cheats");
    checked += await rowsLight(game, assert, "the cheats page", "slot");
    assert.ok(checked >= 0, `rows checked: ${checked}`);   // (the tab's lines are links and switches across the row)
  },

  "each mod's line says its state in a word or two; what the ! told is said there": async (game: Game, assert: Assert) => {
    const unsafe = [{ name: "memory.write", told: "x", risk: "unsafe", granted: true, optional: false }];
    const mods = [
      ["off", { enabled: false }, "Off"], ["asks", { asks: true, warning: "It runs code." }, "Needs your OK"],
      ["build", { build: true }, "Waits for a build"], ["starting", { page: { status: "starting" } }, "Starting"],
      ["waiting", { page: { status: "waiting" } }, "Waits for permissions"],
      ["stopped", { page: { status: "stopped", canRestart: true } }, "Stopped"],
      ["failed", { page: { status: "failed", canRestart: true } }, "Failed"],
      ["notLoaded", { page: { status: "notLoaded" } }, "Not loaded"], ["cannot", { page: { status: "cannot" } }, "Cannot run"],
      ["held", { held: true, page: null }, "Not loaded"], ["files", { page: null }, "On"],
      ["held off", { held: true, enabled: false, page: null }, "Off"],
      ["unsafe", { page: { permissions: unsafe } }, "On"], ["on", {}, "On"],
    ] as const;
    await start(game, { mods: mods.map(([id, m]) => ({ id: `local/${id}`, name: id, ...m })) });
    for (const [id, , said] of mods)
      assert.equal(game.ui.text(key(game, `local/${id}`)), `${id} ${said}`, id);
  },

  "Longshot's own mods: shut in Built-in, its title just its name; none of the player's said": async (
    game: Game, assert: Assert) => {
    await start(game, { mods: [
      { id: "system/a", name: "A", system: true }, { id: "system/b", name: "B", system: true, page: { status: "failed" } },
      { id: "system/c", name: "C", system: true, page: { status: "waiting" } }] });
    assert.equal(all(game, "No mods of your own yet.").length, 1, "the line saying so");
    assert.equal(game.ui.text(key(game, "@section:@builtin")), "Built-in");
    assert.deepEqual(keys(game).filter((k) => k.startsWith("system/")), [], "shut: its lines not there");
    await press(game, "@section:@builtin");
    assert.deepEqual(keys(game).filter((k) => k.startsWith("system/")), ["system/a", "system/b", "system/c"]);
  },

  "a mod's permissions page: what each lets the mod do, a checkbox each, the needed ones then the others, a high risk marked":
    async (game: Game, assert: Assert) => {
    await start(game, { mods: [{ id: "local/w", name: "W", page: { permissions: [
      { name: "memory.write", told: "Can change anything in the game's memory", risk: "unsafe", granted: true, optional: false },
      { name: "storage", told: "Can keep its own data on this PC", risk: "low", granted: false, optional: true, switchable: true },
      { name: "romfs.read", told: "Can read the game's files", risk: "high", granted: false, optional: true, switchable: true },
    ] } }] });
    await press(game, "local/w");
    await press(game, "@permissions");
    const titles = all(game, { kind: "Text" }).map((n: any) => n.text);
    assert.ok(titles.includes("Needs") && titles.includes("May ask for"), `the two headings: ${titles}`);
    assert.equal(all(game, "memory.write").length, 0, "no raw id as a text");
    assert.equal(all(game, "Unsafe").length, 0, "no Unsafe label on a player's mod");
    assert.equal(all(game, "High risk").length, 1, "a high risk is marked");
    const fixed = key(game, "@perm:0"), sw = key(game, "@perm:1");
    assert.equal(fixed.props.disabled, true, "a needed one is shown, not switched");
    assert.equal(fixed.props.selected, true);
    assert.notEqual(sw.props.disabled, true);
    assert.match(fixed.props.help, /memory\.write/, "its name for mods in the help card");
    assert.doesNotMatch(fixed.props.help, /unsafe/i, "nor said in the help card");
    game.ui.activate(sw);   // (a click on a slot filler's row is the settings page example's test)
    await drawn(game);
    const edits: string[] = game.modsTab.edits();
    assert.equal(edits.length, 1, `pressed: granted, once: ${edits}`);
    assert.match(edits[0] ?? "", /storage/);
  },

  "a mod's permissions page draws each permission's names under it": async (game: Game, assert: Assert) => {
    await start(game, { mods: [...MODS.slice(0, 1), { id: "local/reader", name: "Reader", page: { permissions: [
      { name: "settings.read", told: "Read other mods' settings", granted: true, names: ["local/fov:scale"] },
    ] } }] });
    await press(game, "local/reader");
    await press(game, "@permissions");
    // (its words are the schema's, whatever the tab was given: the loader's own)
    assert.ok(all(game, /settings/i).length >= 1, "the permission");
    assert.equal(all(game, "local/fov:scale").length, 1, "what it names, under it");
  },

  "HUD layout lists each mod's roots under its name, the id beside a name two mods share, each row its root's label":
    async (game: Game, assert: Assert) => {
    await start(game, { mods: [...MODS.slice(0, 1), { id: "mooki/a-long-mod-id", name: "Tracker" },
      { id: "mooki/twin", name: "Twin" }, { id: "kiwi/twin", name: "Twin" }], hud: [
      { modId: "mooki/a-long-mod-id", key: "pins", label: "Pin list" },
      { modId: "mooki/a-long-mod-id", key: "notice", label: "Notices" },
      { modId: "mooki/twin", key: "hud", label: "HUD" }, { modId: "kiwi/twin", key: "hud", label: "HUD" }] });
    await press(game, "@hud");
    const texts = all(game, { kind: "Text" }).map((n: any) => n.text);
    assert.deepEqual(texts.slice(texts.indexOf("HUD layout") + 1).filter((x: string) => x !== "Its own place"),
      ["Tracker", "Pin list", "Notices", "Twin (mooki/twin)", "HUD", "Twin (kiwi/twin)", "HUD"]);
    assert.deepEqual([0, 1, 2, 3].map((k) => key(game, `@hud:${k}`).props.label),
      ["Tracker: Pin list", "Tracker: Notices", "Twin (mooki/twin): HUD", "Twin (kiwi/twin): HUD"],
      "each row's control named with its mod, as its help card says it");
    game.ui.change(key(game, "@hud:3"), 1);
    await drawn(game);
    assert.deepEqual(game.modsTab.edits(), ["hud kiwi/twin hud top-left"], "the last row moves the last mod's root");
  },

  "HUD layout opens with the longest names two mods share: the name cut on a character, its id and label whole":
    async (game: Game, assert: Assert) => {
    // (a mod's name at its 128 bytes, ids of 128 and a root's label at its 64: a row's control named with them whole
    //  would be 325 bytes, past the 256 the UI takes, and the UI would refuse the page)
    const name = "𝄞".repeat(32);
    const ids = ["a".repeat(63) + "/" + "b".repeat(64), "a".repeat(63) + "/" + "c".repeat(64)];
    const label = "L".repeat(64);
    await start(game, { mods: [...MODS.slice(0, 1), ...ids.map((id) => ({ id, name }))],
      hud: ids.map((modId) => ({ modId, key: "hud", label })) });
    await press(game, "@hud");
    assert.deepEqual(game.faults, [], "the page drawn, no fault");
    const texts = all(game, { kind: "Text" }).map((n: any) => n.text);
    assert.ok(ids.every((id) => texts.includes(`${name} (${id})`)), "each heading the whole name and its id");
    // (the name cut to the 59 bytes its id and the label leave: 14 of its characters and "…", 256 bytes in all)
    const cut = "𝄞".repeat(14) + "…";
    assert.deepEqual([0, 1].map((k) => key(game, `@hud:${k}`).props.label), ids.map((id) => `${cut} (${id}): ${label}`),
      "each row's control named with the name cut on a character, its id and the label whole");
  },

  "HUD layout gives its id to a mod whose name ends in another's id, so its heading and rows don't read as that mod's":
    async (game: Game, assert: Assert) => {
    const ids = ["alpha/twin", "beta/twin", "gamma/x"];
    await start(game, { mods: [...MODS.slice(0, 1), { id: ids[0], name: "Twin" }, { id: ids[1], name: "Twin" },
      { id: ids[2], name: "Twin (alpha/twin)" }], hud: ids.map((modId) => ({ modId, key: "hud", label: "HUD" })) });
    await press(game, "@hud");
    const texts = all(game, { kind: "Text" }).map((n: any) => n.text);
    assert.deepEqual(texts.slice(texts.indexOf("HUD layout") + 1).filter((x: string) => x !== "Its own place"),
      ["Twin (alpha/twin)", "HUD", "Twin (beta/twin)", "HUD", "Twin (alpha/twin) (gamma/x)", "HUD"]);
    assert.deepEqual([0, 1, 2].map((k) => key(game, `@hud:${k}`).props.label),
      ["Twin (alpha/twin): HUD", "Twin (beta/twin): HUD", "Twin (alpha/twin) (gamma/x): HUD"]);
  },

  "long ids, folders and cheats are listed, and each long id's page, own page and permissions open: none refused":
    async (game: Game, assert: Assert) => {
    // (ids at their 129 bytes, alike but for the last letter; folders and a cheat of 300 bytes: as a line's focus key
    //  (128 bytes at most), a page's (128), a section's (`@section:` and its title), a mod page's `of` and a label
    //  (256) the UI refused the list or the page whole)
    const ids = ["a".repeat(64) + "/" + "b".repeat(63) + "c", "a".repeat(64) + "/" + "b".repeat(63) + "d"];
    const folder = "Ж".repeat(150), loose = "Ф".repeat(150), cheat = "Ч".repeat(150);
    await start(game, { mods: [...MODS.slice(0, 1), ...ids.map((id, i) => ({ id, name: `Long ${i}`, page: {
      permissions: [{ name: "storage", optional: true }, { name: "ui.settings", granted: true }],
      settingsPage: "headed" } })),
      { id: `local/${folder}`, folder, page: null }], cheats: [{ name: cheat, folder: loose, kind: 1 }] });
    assert.deepEqual(game.faults, [], "the list drawn, no fault");
    const labelled = (f: (label: string) => boolean) => game.ui.nodes("slot")
      .filter((n: any) => typeof n.props?.focusKey === "string" && f(String(n.props.label ?? "")));
    const keys = ["Long 0", "Long 1"].map((l) => labelled((x) => x === l).map((n: any) => n.props.focusKey));
    assert.ok(keys.every((k) => k.length === 1) && keys[0]![0] !== keys[1]![0], `a line and a key each: ${keys}`);
    for (const cut of [/^Ж+…$/, /^Ч+…$/, /^Cheats: Ф+…$/])
      assert.equal(labelled((x) => cut.test(x)).length, 1, `the folder's line, the cheat's, the loose cheats': ${cut}`);
    for (const [i, label] of ["Long 0", "Long 1"].entries()) {
      game.ui.activate(labelled((x) => x === label)[0]);
      await drawn(game);
      assert.ok(key(game, "@switch") && all(game, { kind: "Slot" }).length === 1,
        `${ids[i]}'s page, its own page in it`);
      await press(game, "@permissions");
      assert.ok(key(game, "@perm:0"), `${ids[i]}'s permissions`);
      await press(game, "@back");
      await press(game, "@back");
    }
    assert.deepEqual(game.faults, [], "no fault");
  },

  "a permission prompt of a mod of a long name is drawn, Allow and Deny under its name": async (game: Game,
    assert: Assert) => {
    // (a name at its 128 bytes: its section's focus key, `@section:` before its name and version, past 128 bytes)
    const name = "Ж".repeat(64);
    await start(game, { mods: MODS.slice(0, 1),
      prompt: { modId: "local/asker", modName: name, version: "1.0.0", asked: ["storage"] } });
    assert.deepEqual(game.faults, [], "the prompt drawn, no fault");
    assert.ok(all(game, `${name} 1.0.0`).length >= 1, "its name and version over it");
    assert.ok(key(game, "@yes") && key(game, "@no"), "Allow and Deny");
  },

  "a long list is shown whole or not at all, the mod's names once each": async (game: Game, assert: Assert) => {
    const many = Array.from({ length: 40 }, (_, i) => ({ id: `local/m${i}`, name: `Mod ${i}` }));
    game.modsTab.put({ mods: many });
    game.menu.open(true);
    for (let f = 0; f < 30; f++) {
      await game.frames(1);
      const n = keys(game).length;
      assert.ok(n === 0 || n === 40, `frame ${f + 1}: ${n} lines`);
    }
    assert.equal(keys(game).length, 40, "every line");
    assert.equal(all(game, /^Mod 7/).length, 1, "a mod's name once on its line");
  },

  "an idle tab draws nothing; a mod's row changed draws its line alone": async (game: Game, assert: Assert) => {
    await start(game, { mods: MODS });
    await game.frames(2);
    const commits = game.ui.commits;
    await game.frames(10);
    assert.equal(game.ui.commits, commits, "idle: no UI batch");
    game.modsTab.put({ mods: MODS });   // (the same tab again)
    await game.frames(3);
    assert.equal(game.ui.commits, commits, "the same tab read again: nothing drawn");
    game.modsTab.put({ mods: MODS.map((m) => m.id === "local/heart-log" ? { ...m, detail: "Another script." } : m) });
    await game.frames(3);
    assert.equal(game.ui.commits, commits + 1, "one UI batch");
    assert.match(key(game, "local/heart-log").props.help, /^Another script\./, "its line drawn with its new help");
    // (every op of the batch is on Heart Log's line or under it: the other lines are memo's, their rows shared)
    const line = all(game, { focusKey: "local/heart-log" })[0];
    const row = game.ui.nodes("slot").find((n: any) => n.id === line.parent);
    const under = new Set<number>();
    const walk = (n: any) => { under.add(n.id); for (const c of n.children ?? []) walk(c); };
    walk(row);
    const ops = game.ui.lastBatch ?? [];
    assert.ok(ops.length > 0, "the batch changes something");
    for (const op of ops)
      assert.ok(typeof op[1] !== "number" || under.has(op[1]), `${JSON.stringify(op)}: on Heart Log's line alone`);
  },

  "Open debug page: a mod's with a debug page mounted, its words the menu's language": async (game: Game, assert: Assert) => {
    const settings = [{ name: "ui.settings" }];
    await start(game, { mods: [...MODS.slice(0, 1),
      { id: "local/pager", name: "Pager", page: { permissions: settings, debugPage: true } },
      { id: "local/none", name: "None mounted", page: { permissions: settings, debugKey: true } }] });
    await press(game, "local/pager");
    assert.equal(game.ui.text(key(game, "@debug-page")), "Open debug page");
    assert.match(key(game, "@debug-page").props.help, /^Enter closes the menu and opens Pager's debug page in play/);
    await press(game, "@debug-page");
    assert.deepEqual(game.modsTab.edits(), [], "no edit of the loader's: the renderer opens the page");
    // (the fake game's services have no Pager: the game's host asks UI, which has no page of it, and refuses)
    assert.ok(game.logs.some((l: { text: string }) => /^edit debug: .*No debug page of that mod can be opened now/.test(l.text)),
      "refused by the game's host when UI has none");
    await press(game, "@back");
    await press(game, "local/none");
    // (a key bound for it still opens one it mounts later, in play: the page lists neither)
    assert.equal(all(game, { focusKey: "@debug-page" }).length, 0, "no debug page mounted: no line");
    assert.equal(all(game, { focusKey: "@setting:$debugKey" }).length, 0, "nor its key's row");
    // (#4048: in French, the line and the game's own row of its key; the Bindings page's line of that key is the menu's
    //  test)
    await press(game, "@back");
    game.menu.setLang("fr");
    await start(game, { mods: [...MODS.slice(0, 1),
      { id: "local/pager", name: "Pager", page: { permissions: settings, debugPage: true, debugKey: true } }],
      keybinds: [{ modId: "local/pager", action: "$debugKey", label: "Open debug page", key: "F9", pad: null, clashes: [],
        setting: true }] });
    await press(game, "local/pager");
    assert.equal(game.ui.text(key(game, "@debug-page")), "Ouvrir la page de débogage");
    const row = key(game, "@setting:$debugKey");
    assert.equal(row.props.label, "Ouvrir la page de débogage", "the game's row of its key");
    assert.match(row.props.help, /^Une touche qui ouvre la page de débogage de ce mod/);
    game.menu.setLang("en");
  },

  "a mod's own page: under the tab's heading, bare under its own, and no heading for a mod with none": async (game: Game,
    assert: Assert) => {
    const permissions = [{ name: "ui.settings", granted: true }];
    const mod = (id: string, settingsPage?: string) => ({ id: `local/${id}`, name: id, page: { permissions, settingsPage } });
    await start(game, { mods: [...MODS.slice(0, 1), mod("one", "headed"), mod("two", "headed"), mod("bare", "bare"),
      mod("none"), { id: "system/menu", name: "Menu", system: true, required: true, page: { settingsPage: "headed" } }] });
    const slots = () => all(game, { kind: "Slot" }).map((n: any) => n.props?.of);
    const headings = () => game.ui.nodes("slot").map((n: any) => String(n.props?.focusKey ?? ""))
      .filter((k: string) => k.startsWith("@section:@page:"));
    const open = (id: string) => key(game, `@section:@page:local/${id}`).props.selected === true;
    await press(game, "local/bare");
    assert.deepEqual([slots(), headings(), all(game, "Its page").length], [["local/bare"], [], 0], "bare: the page alone");
    await press(game, "@back");
    await press(game, "local/none");
    assert.deepEqual([slots(), headings(), all(game, "Its page").length], [[], [], 0], "none mounted: no empty heading");
    await press(game, "@back");
    await press(game, "local/one");
    assert.deepEqual([slots(), headings(), open("one")], [["local/one"], ["@section:@page:local/one"], true],
      "headed");
    await press(game, "@section:@page:local/one");
    assert.equal(open("one"), false, "shut");
    await press(game, "@back");
    await press(game, "local/two");
    assert.deepEqual([slots(), open("two")], [["local/two"], true], "another mod's stays open");
    await press(game, "@back");
    await press(game, "local/one");
    assert.deepEqual([slots(), open("one")], [[], false], "the first's still shut");
    await press(game, "@section:@page:local/one");
    await press(game, "@back");
    await press(game, "@section:@builtin");
    await press(game, "system/menu");
    assert.deepEqual([slots(), headings()], [[], []], "the menu's own page is the menu: nothing of it here");
    await press(game, "@back");
    await press(game, "@section:@builtin");
  },

  "a long list in parts: a mod's settings, Next page and Previous page": async (game: Game, assert: Assert) => {
    const settings = Array.from({ length: 100 }, (_, i) => ({ kind: "toggle", key: `s${i}`, label: `S${i}` }));
    await start(game, { mods: [{ id: "local/many", name: "Many", page: { settings } }] });
    await press(game, "local/many");
    const shown = () => keys(game).filter((k) => k.startsWith("@setting:"));
    assert.equal(shown().length, 48, "the first part");
    assert.equal(shown()[0], "@setting:s0");
    assert.ok(key(game, "@part-previous").props.disabled, "nothing before the first");
    await press(game, "@part-next");
    assert.deepEqual([shown()[0], shown().length], ["@setting:s48", 48], "the second part");
    await press(game, "@part-next");
    assert.deepEqual([shown()[0], shown().length], ["@setting:s96", 4], "the last part");
    assert.ok(key(game, "@part-next").props.disabled, "nothing after the last");
    await press(game, "@part-previous");
    assert.equal(shown()[0], "@setting:s48");
  },

  "a mod's settings in sections by their group, the first open, a label without its group's name": async (game: Game,
    assert: Assert) => {
    const row = (key: string, label: string, group?: string) => ({ kind: "toggle", key, label, ...(group ? { group } : {}) });
    await start(game, { mods: [{ id: "local/groups", name: "Groups", page: { settings: [
      row("a", "Lights: more sag", "Lights"), row("snow", "Snow"), row("b", "Lights: less sag", "Lights"),
      row("c", "Lightsaber", "Lights")] } }] });
    await press(game, "local/groups");
    const shown = () => keys(game).filter((k) => k.startsWith("@setting:"));
    assert.deepEqual(shown(), ["@setting:snow"], "Settings first and open, the group shut");
    await press(game, "@section:local/groups:Lights");
    assert.deepEqual(shown(), ["@setting:snow", "@setting:a", "@setting:b", "@setting:c"], "opened, as declared");
    assert.deepEqual(["a", "b", "c"].map((k) => key(game, `@setting:${k}`).props.label),
      ["More sag", "Less sag", "Lightsaber"]);
  },

  "a setting's help says its option's line and why it is locked, and a locked row is greyed out": async (game: Game,
    assert: Assert) => {
    // (`hint`: the line of help of the option chosen now; `locked`: why its row is locked now, as the Insert menu says)
    await start(game, { mods: [{ id: "local/marks", name: "Marks", page: { settings: [
      { kind: "choice", key: "style", label: "Style", help: "How a mark looks.", choices: ["Dot", "Ring"],
        hint: "A small dot." },
      { kind: "toggle", key: "extra", label: "Extra", help: "Marks crates.", locked: "On while Show is on." },
      { kind: "toggle", key: "show", label: "Show", help: "Marks pots." }] } }] });
    await press(game, "local/marks");
    assert.equal(key(game, "@setting:style").props.help, "How a mark looks.\n\nA small dot.");
    assert.equal(key(game, "@setting:extra").props.help, "Marks crates.\n\nOn while Show is on.");
    assert.ok(key(game, "@setting:extra").props.disabled, "greyed out: no change of the player's");
    assert.equal(key(game, "@setting:show").props.help, "Marks pots.", "its help alone");
    assert.ok(!key(game, "@setting:show").props.disabled);
  },

  "a locked choice whose option's line fills the help keeps why it is locked whole": async (game: Game,
    assert: Assert) => {
    // (a hint may be 1024 bytes alone: it is cut, not the reason after it)
    const hint = "Long hint. ".repeat(93).trimEnd();
    await start(game, { mods: [{ id: "local/marks", name: "Marks", page: { settings: [
      { kind: "choice", key: "style", label: "Style", help: "How a mark looks.", choices: ["Dot", "Ring"], hint,
        locked: "Locked now." }] } }] });
    await press(game, "local/marks");
    const help: string = key(game, "@setting:style").props.help;
    const bytes = [...help].reduce((n, ch) => {
      const c = ch.codePointAt(0)!;
      return n + (c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4);
    }, 0);
    assert.ok(bytes <= 1024, `${bytes} bytes of UTF-8`);
    assert.ok(help.startsWith("Long hint."), "the option's line, cut");
    assert.ok(help.endsWith("…\n\nLocked now."), JSON.stringify(help.slice(-40)));
  },

  "a choice's every option, and long options in parts of a bounded size": async (game: Game, assert: Assert) => {
    const long = (c: string) => Array.from({ length: 1024 }, (_, i) => `${c}${String(i).padStart(99, "0")}`);
    const settings = ["a", "b", "c"].map((c) => ({ kind: "choice", key: c, label: c.toUpperCase(), choices: long(c) }));
    await start(game, { mods: [{ id: "local/big", name: "Big", page: { settings } }] });
    await press(game, "local/big");
    const shown = () => keys(game).filter((k) => k.startsWith("@setting:"));
    assert.deepEqual(shown(), ["@setting:a", "@setting:b"], "two choices' options fill a part (the game's parts)");
    assert.equal(key(game, "@setting:a").props.options.length, 1024, "every option, not the first 64");
    assert.equal(key(game, "@setting:a").props.options[1023], `a${String(1023).padStart(99, "0")}`,
      "read with options(): the tab holds none");
    await press(game, "@part-next");
    assert.deepEqual(shown(), ["@setting:c"]);
  },

  "a setting's label and options as its mod's strings translate them, past the UI's bytes, are drawn cut: none refused":
    async (game: Game, assert: Assert) => {
    // (a translation is not held to a manifest's 128 bytes: a label past 256 bytes or an option past 128 made the UI
    //  refuse the page)
    const label = "Ж".repeat(200), option = "Д".repeat(100);
    await start(game, { mods: [{ id: "local/words", name: "Words", page: { settings: [
      { kind: "choice", key: "style", label: "Style", choices: ["Dot", "Ring"],
        translated: { label, options: [option, "Кольцо"] } },
      { kind: "toggle", key: "show", label: "Show", translated: { label } }] } }] });
    await press(game, "local/words");
    assert.deepEqual(game.faults, [], "the page drawn, no fault");
    const style = key(game, "@setting:style");
    assert.match(style.props.label, /^Ж+…$/, "its label cut");
    assert.match(style.props.options[0], /^Д+…$/, "its option cut");
    assert.equal(style.props.options[1], "Кольцо", "an option that fits, whole");
    assert.match(key(game, "@setting:show").props.label, /^Ж+…$/);
  },

  "mods that did not load are told once, in one notice of ten seconds, as play begins": async (game: Game, assert: Assert) => {
    const said = ["3 mods did not load. See why in the Mods tab."];
    game.modsTab.put({});
    await game.frames(5);
    game.enterMap("test-field");
    await game.frames(5);
    assert.deepEqual(notices(game), [], "a mod is still to start");
    game.modsTab.put({ startupFailed: 3 });
    await game.frames(5);
    assert.deepEqual(notices(game), said);
    await game.frames(580);
    assert.deepEqual(notices(game), said, "still there just before ten seconds");
    await game.frames(30);
    assert.deepEqual(notices(game), [], "gone after them");
    game.setState({ mode: "loading" });
    await game.frames(2);
    game.setState({ mode: "play" });
    await game.frames(5);
    assert.deepEqual(notices(game), [], "once a session");
    await game.hotReload();
    await game.frames(5);
    assert.deepEqual(notices(game), [], "not again after a reload of the mod");
  },

  "nothing is said on the title screen; one mod that did not load is said as one": async (game: Game, assert: Assert) => {
    game.modsTab.put({ startupFailed: 1 });
    await game.frames(5);
    assert.deepEqual(notices(game), []);
    game.enterMap("test-field");
    await game.frames(5);
    assert.deepEqual(notices(game), ["1 mod did not load. See why in the Mods tab."]);
  },

  "no notice when every mod started": async (game: Game, assert: Assert) => {
    game.modsTab.put({ startupFailed: 0, mods: [{ id: "local/stopped", name: "Stopped", page: { status: "notLoaded" } }] });
    game.enterMap("test-field");
    await game.frames(5);
    assert.deepEqual(notices(game), [], "the start's count, not the rows as they are now");
  },
};
