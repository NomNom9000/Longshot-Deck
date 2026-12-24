// The Mods tab, a system mod (system/mods-tab): the loader's list of mods, each mod's page, the lines across mods, the
// cheats folders bring and the permission prompt (longshot/mods-host), drawn with longshot/ui in the menu's Mods tab (it
// fills the slot "mods" of system/menu, which the menu hosts as its body). A mod's own page (its "settings" root) is
// drawn on its page here through a ModPage. The tab is read with useHost: again when the game says it changed, what did
// not change keeping its objects, so a mod's line (ModLine, memo's) is drawn again only when its own row changed.
// Its texts are the old drawing's (gpu/vk/settings/ draw_mods) and the loader's (src/view.ts).
//
// Pages: the list (Restart now, the player's mods, then Longshot's own in a Built-in section
// shut by default, each a link to its page with its state as its value; the player's mods are put in order there, each
// dragged by its handle or grabbed with Ctrl+Space or Y (the kit's ReorderList); the cheats of no mod's; Across mods:
// Commands, HUD layout; in a safe start, "Started without mods (safe start)" last, nothing to press); a mod's page (its
// switch, its code's warning and Accept, Permissions, its settings as inputs, its cheats, About, Start again);
// Permissions; Commands (a command with arguments opens its page of them, then Run); HUD layout; and the permission
// prompt over all of them while one waits. Each page but the list has a Back button (focusKey "@back"; the focus starts at the first row);
// Back up a page focuses the line that opened it. Read-only (a Safe start): the tab says why and changes nothing.
// The menu's search leads here: the menu's event `goto` ({ page, focus }) shows that page with that control focused.
// TSX, compiled by the game as it loads it.

import { Box, ModPage, Text, memo, mount, notify, styles, useEffect, useFrame, useHost, useRef, useState } from "longshot/ui";
import type { UiNode } from "longshot/ui";
import { BindingRow, BuiltinTheme, Button, Checkbox, Choice, Column, Fact, Field, Link, Note, Pages, ReorderList, Row, Section,
 Slider, SubPage, TextInput } from "longshot/ui/kit";
import * as host from "longshot/mods-host";
import type { ModsHostArg, ModsHostMod, ModsHostPage, ModsHostPermission, ModsHostSetting, ModsHostTab } from "longshot/mods-host";
import dev from "longshot/dev";
import game, { update } from "longshot/game";
import log from "longshot/log";
import { event } from "longshot/mods";
import { lang as langNow, t } from "longshot/i18n";
import { LIST, about, failedLine, fitKey, fitLabel, groupsOf, hostWords, hudLabel, join, labelIn,
  listStatus, modHelp, modName, nameOf,
  placeLabel, restartLine, riskMark, rowIdOf, safeLine, settingHelp, settingOfFocus, statusText, up } from "./view.ts";
import type { Page } from "./view.ts";

/** The slot of the menu's tree the tab is drawn in (its Mods tab's body), and its owner. */
const SLOT = { mod: "system/menu", name: "mods" } as const;
/** An Off asked once (the mod is needed by running mods) turns it off when asked again within this. */
const OFF_ASKED_MS = 5000;
/** The frames a control the menu's search led to keeps asking for the focus, once its page is shown. */
const ASKS = 30;

const look = styles({
  grow: { flexGrow: 1 },
  muted: { color: "$muted" },
  danger: { color: "$danger" },
  attention: { color: "$warn" },
  /** A mod that asks to load last, marked before its state. */
  tag: { color: "$muted", fontSize: "$text.small", margin: { right: "$space.3" } },
  /** A permission's risk, beside what it lets the mod do. */
  risk: { color: "$warn", fontSize: "$text.small", padding: { left: 14, right: 14 } },
  /** A row of a page's own, from where the rows' labels start to where their controls end. */
  line: { padding: { left: 14, right: 14 } },
  /** A permission's names, under it. */
  names: { flexDirection: "column", padding: { left: "$space.5" } },
  page: { flexDirection: "column", size: { width: "100%" } },
  // (its top room small: the menu's search over it has its own under it)
  tab: {
    flexDirection: "column", gap: "$space.3", size: { width: "100%" },
    padding: { left: "$space.4", right: "$space.4", top: "$space.1", bottom: "$space.4" },
  },
});

/** Where a screen effect runs, as its line says it. */
const EFFECT_POINT = { beforeUpscale: "before upscaling", afterUpscale: "after upscaling", beforeHud: "before the HUD" } as const;

const told = new Set<string>();
function settle(what: string, p: Promise<boolean>) {
  p.catch((e: unknown) => {
    const why = e instanceof Error ? e.message : String(e);
    if (!told.has(what)) {
      told.add(what);
      log.warn(`${what}: ${why}`);
    }
  });
}

const edit = (op: string, args: Record<string, unknown>) =>
  settle(`edit ${op}`, host.edit(op, args as Parameters<typeof host.edit>[1]));

/** What the tab keeps between frames. */
interface State {
  readonly page: Page;
  /** A mod whose Off was asked once, and when. */
  readonly offAsked: { readonly id: string; readonly at: number } | null;
  /** The focus key of the control the menu's search led to, while it asks for the focus. */
  readonly target?: string;
  /** The part of each page's long list shown (the game's, modsHost.settings), by the page's key: 0 when not there. */
  readonly parts?: Readonly<Record<string, number>>;
}

const START: State = { page: LIST, offAsked: null };

/** A page's name: what its place (its scroll, its focus) is kept by. */
const keyOf = (p: Page): string => "id" in p ? `${p.kind}:${p.id}` : p.kind === "command" ? `command:${p.index}` : p.kind;

interface Cx {
  readonly tab: ModsHostTab;
  readonly st: State;
  readonly set: (next: State) => void;
  readonly writable: boolean;
  /** The menu's language (longshot/i18n lang). */
  readonly lang: string;
}

/** An input's props shared by all: its focus key (what the line Back comes up to has the focus again by), its help,
 *  and whether the menu's search led to it. */
const focusOf = (cx: Cx, key: string, help?: string) =>
  ({ focusKey: key, help: help || undefined, autoFocus: cx.st.target === key || undefined });

/** The tab's state and its setter as last drawn: what a memo'd line's handlers read when pressed (not its props, so that
 *  a line is drawn again only when its own row changed). */
const cur: { st: State; set: (next: State) => void; tab: ModsHostTab | null } =
  { st: START, set: () => undefined, tab: null };

/** How many times the tab is to be read again, once a frame: after a screen effect's switch the renderer's value comes
 *  a frame or two later and fires no event. */
const reread = { frames: 0, bump: () => undefined as void };
const REREAD_FRAMES = 6;
/** How many mod pages with screen effects are open, and the frames since the tab was last read for them: while any is open the tab
 *  is read again about twice a second, since a mod restarted (its effect replaced) fires no event either. */
const shown = { n: 0, idle: 0 };
const REREAD_EVERY = 30;
function rereadTab() {
  reread.frames = REREAD_FRAMES;
  reread.bump();
}

function open(_cx: Cx | null, page: Page) {
  cur.set({ ...cur.st, page, target: undefined });
}

/** Ends a search's ask for the focus ASKS frames after its page is shown: the control has it by then, and one that
 *  kept asking would take it again each time the tab is drawn again. */
function Asked() {
  const frames = useRef(0);
  useFrame(() => {
    if (++frames.current === ASKS)
      cur.set({ ...cur.st, target: undefined });
  });
  return null;
}

/** A line of the list's own: its name, a value button (or its value, nothing to press), its help. */
function ActionLine({ cx, focus, name, value, help, onPress }: { cx: Cx; focus: string; name: string; value: string;
  help: string; onPress: (() => void) | null }) {
  return (
    <Row align="center" style={look.line}>
      <Text style={look.grow}>{name}</Text>
      {onPress ? <Button {...focusOf(cx, focus, help)} onPress={onPress}><Text>{value}</Text></Button>
        : <Text style={look.muted}>{value}</Text>}
    </Row>
  );
}

function OpenLine({ cx, focus, name, value, page }: { cx: Cx; focus: string; name: string; value: string; page: Page }) {
  return (
    <Link {...focusOf(cx, focus)} label={name} value={value} onPress={() => open(cx, page)} />
  );
}

function switchMod(r: ModsHostMod, on: boolean) {
  if (on && !r.enabled) {
    settle(`switch ${r.id}`, host.setMods([{ id: r.id, on: true }]));
  } else if (!on && r.enabled && !r.required) {
    // (Off for a mod that running mods need: asked once, its help names them; Off again within 5 s turns it off)
    const st = cur.st;
    const asked = st.offAsked?.id === r.id && Date.now() - st.offAsked.at < OFF_ASKED_MS;
    if (r.dependents.length > 0 && r.live && !asked) {
      cur.set({ ...st, offAsked: { id: r.id, at: Date.now() } });
    } else {
      cur.set({ ...st, offAsked: null });
      settle(`switch ${r.id}`, host.setMods([{ id: r.id, on: false }]));
    }
  }
}

/** The cheats a folder brings (`folder` "": the ones no mod's), as lines: a heading's text, a data cheat's Toggle. */
function CheatLines({ cx, folder }: { cx: Cx; folder: string }) {
  const lines = cx.tab.cheats.filter((c) => c.folder === folder);
  return (
    <>
      {lines.map((c) => c.kind === "data"
        ? <Checkbox key={`cheat${c.index}`} label={fitLabel(c.name)} {...focusOf(cx, `@cheat:${c.index}`, join(c.note))}
            value={c.on} disabled={!cx.writable} onChange={(on) => edit("cheat", { index: c.index, on })} />
        : <Note key={`cheat${c.index}`} tone={c.kind === "heading" ? "plain" : "muted"}>
            {c.kind === "heading" ? c.name : `${c.name}${c.note ? `: ${c.note}` : ""}`}
          </Note>)}
    </>
  );
}

/** What the player is told a permission lets a mod do (the schema's `told`, a key of strings/), in the menu's language;
 *  its name when it has none. */
function toldOf(p: { readonly told: string; readonly name: string }): string {
  return p.told ? t(p.told) : p.name;
}

/** A permission's names (settings.read's other mods' settings), one a line under it. */
function Names({ names }: { names: readonly string[] }) {
  if (!names.length)
    return null;
  return <Column gap={0} style={look.names}>{names.map((n) => <Note key={n} tone="muted" small>{n}</Note>)}</Column>;
}

interface ModLineProps {
  readonly r: ModsHostMod;
  /** The profile's list is bad (its help says so, unless the loader's note does). */
  readonly listBad: boolean;
  /** The player can move it: its help says how. */
  readonly movable: boolean;
  /** The menu's language: its words drawn again in another. */
  readonly lang: string;
}

/** One mod's line: a link to its page (off, it says so). */
function ModLineOf({ r, listBad, movable }: ModLineProps) {
  const state = listStatus(r);
  // (its place's lines after the mod's own, kept whole with them: only the description is cut, Longshot #3149)
  const help = modHelp(listBad, r, null, false, movable ? [moveHelp()] : []);
  return (
    <Link focusKey={fitKey(r.id)} help={help} label={fitLabel(modName(r))}
      onPress={() => open(null, { kind: "mod", id: r.id })}>
      {r.loadsLast ? <Text style={look.tag}>{t("Loads last")}</Text> : null}
      <Text style={state.act ? look.attention : look.muted}>{state.text}</Text>
    </Link>
  );
}
/** A mod's line, drawn again only when its props changed (useHost keeps an unchanged row's object). */
const ModLine = memo(ModLineOf);

/** What a movable mod's help says of its place and how to change it. */
const moveHelp = () => join(t("Its place in the load order: a mod lower in the list wins a file two mods have."),
  t("Drag its handle to move it, or press Ctrl+Space (Y on a controller), then Up and Down; Enter drops it and Esc "
  + "puts it back. The new order applies at the next start."));

/** The list: the mods, the loose cheats, the other lines across mods and the safe start. */
function List({ cx }: { cx: Cx }) {
  const { tab } = cx;
  const restart = tab.changed !== 0 ? restartLine(tab) : null;
  const folders = new Set(tab.mods.map((m) => m.cheatsFolder).filter((f) => f !== ""));
  const loose = [...new Set(tab.cheats.map((c) => c.folder))].filter((f) => !folders.has(f));
  const safe = safeLine(tab.safeStart);
  const across = tab.commands.length > 0 || tab.hud.length > 0;
  const mine = tab.mods.filter((r) => !r.system), builtIn = tab.mods.filter((r) => r.system);
  const movable = cx.writable && mine.length > 1;
  const line = (r: ModsHostMod) => (
    <ModLine key={r.id} r={r} listBad={tab.listBad} movable={movable && !r.system} lang={cx.lang} />
  );
  // (a mod dropped at a place of the player's own takes the mod's there; Longshot's own, in a list of their own below,
  //  are never moved, nor passed)
  const move = (from: number, to: number) => {
    const id = mine[from]?.id, onto = mine[to]?.id;
    if (id !== undefined && onto !== undefined)
      edit("moveTo", { id, to: onto });
  };
  return (
    <Column>
      {/* (the sandbox off or partial, in the host's words: turned off, not confined and why, files left unprotected) */}
      {tab.sandbox ? <BuiltinTheme><Note tone="danger">{tab.sandbox}</Note></BuiltinTheme> : null}
      {/* (said, and nothing to press) */}
      {tab.reload.later ? <Text style={look.muted}>{t("Parts of this change may need a restart to show")}</Text> : null}
      {restart ? <ActionLine cx={cx} focus="@restart" name={t("Restart now")} value={restart.value} help={restart.help}
        onPress={() => settle("restart", host.restartToApply())} /> : null}
      {/* (the player's own mods, then Longshot's own in a section shut until the player opens it) */}
      {mine.length ? (
        <ReorderList items={mine} keyOf={(r) => r.id} render={line} onReorder={move} disabled={!movable}
          split={mine.filter((r) => !r.loadsLast).length}
          words={{ grab: t("Move"), move: t("Move"), drop: t("Drop"), cancel: t("Cancel") }} />
      ) : <Note tone="muted">{t("No mods of your own yet.")}</Note>}
      {builtIn.length ? (
        <Section id="@builtin" title={t("Built-in")} shut>
          {builtIn.map(line)}
        </Section>
      ) : null}
      {/* (under the mods: which of two wins) */}
      {mine.length > 1 || mine.some((r) => r.loadsLast) ? (
        <Note tone="muted" small>
          {[mine.length > 1 ? t("Your mods load top to bottom, after the built-in ones. A lower mod wins a file two mods have.") : "",
            mine.some((r) => r.loadsLast) ? t("Mods marked Loads last stay at the bottom.") : ""].filter(Boolean).join(" ")}
        </Note>
      ) : null}
      {loose.map((f) => {
        const title = t("Cheats: {folder}", { folder: f });
        return (
          <Section key={`cheats:${f}`} id={fitKey(title, "@section:")} title={fitLabel(title)}
            reveal={tab.cheats.some((c) => c.folder === f && cx.st.target === `@cheat:${c.index}`)}>
            <CheatLines cx={cx} folder={f} />
          </Section>
        );
      })}
      {across ? (
        <Section title={t("Across mods")} reveal={cx.st.target === "@commands" || cx.st.target === "@hud"}>
          {tab.commands.length ? <OpenLine cx={cx} focus="@commands" name={t("Commands")} page={{ kind: "commands" }}
            value={tab.commands.length === 1 ? t("1 command") : t("{n} commands", { n: tab.commands.length })} /> : null}
          {tab.hud.length ? <OpenLine cx={cx} focus="@hud" name={t("HUD layout")} page={{ kind: "hud" }}
            value={tab.hud.length === 1 ? t("1 root") : t("{n} roots", { n: tab.hud.length })} /> : null}
        </Section>
      ) : null}
      {tab.safeStart !== 0 ? (
        // (a safe start is the builder's (LONGSHOT_SAFE_START) or the game's: nothing to press, a line for its help)
        <Row align="center" style={look.line}>
          <Text style={look.grow}>{safe.label}</Text>
          <Button focusKey="@safe" help={safe.help} disabled><Text style={look.muted}>{safe.value}</Text></Button>
        </Row>
      ) : null}
    </Column>
  );
}

/** A page's header (its Back button, its title) and its first rows. */
function Head({ cx, title, children }: { cx: Cx; title: string; children?: UiNode }) {
  const back = () => {
    const u = up(cx.st.page);
    if (u)
      cx.set({ ...cx.st, page: u, target: undefined });
  };
  return (
    <SubPage back={t("Back")} title={title} onBack={back}>{children}</SubPage>
  );
}

/** Previous page and Next page under a long list's part, when it has more than one: `go` shows another. */
function PartNav({ part, parts, go }: { part: number; parts: number; go: (to: number) => void }) {
  return parts > 1 ? (
    <Row align="center" style={look.line}>
      <Button focusKey="@part-previous" disabled={part === 0} onPress={() => go(part - 1)}>
        <Text>{t("Previous page")}</Text>
      </Button>
      <Text style={[look.grow, look.muted]}>{t("Page {n} of {all}", { n: part + 1, all: parts })}</Text>
      <Button focusKey="@part-next" disabled={part === parts - 1} onPress={() => go(part + 1)}>
        <Text>{t("Next page")}</Text>
      </Button>
    </Row>
  ) : null;
}

/** The part of this page's long list shown from now: kept by the page's key. */
const goPart = (key: string) => (to: number) =>
  cur.set({ ...cur.st, parts: { ...cur.st.parts, [key]: to }, target: undefined });

/** A mod's settings: those of no group under Settings, then a section a group (the first section open, the others shut
 *  until the player opens them or a search leads into them), and the way to the next part. */
function SettingSections({ cx, modId, settings, nav }: { cx: Cx; modId: string; settings: readonly ModsHostSetting[];
  nav: UiNode }) {
  const wanted = cx.st.target?.startsWith("@setting:") ? settingOfFocus(cx.st.target) : null;
  const groups = groupsOf(settings);
  const rows = (of: readonly ModsHostSetting[]) => of.map((s) => <SettingInput key={s.id} cx={cx} modId={modId} s={s} />);
  if (groups.length < 2 && !groups[0]?.group)
    return <Section title={t("Settings")} reveal={wanted !== null}>{rows(settings)}{nav}</Section>;
  return (
    <Column>
      {groups.map(({ group, of }, i) => (
        <Section key={group ?? ""} id={`${modId}:${group ?? ""}`} title={group ?? t("Settings")} shut={i > 0}
          reveal={of.some((s) => s.id === wanted)}>{rows(of)}</Section>
      ))}
      {nav}
    </Column>
  );
}

/** A mod's setting as its input: a toggle, a choice, a slider, a number or a text (a color's too), a keybind. */
function SettingInput({ cx, modId, s: row }: { cx: Cx; modId: string; s: ModsHostSetting }) {
  // (the game's own rows in the menu's language: a mod's own come in it already)
  const s = hostWords(row);
  const label = fitLabel(labelIn(s.group, s.label));
  const set = (value: unknown) => edit("setting", { id: modId, key: s.id, value });
  // (a choice's labels read for its row alone, while it is shown: the tab holds none of them)
  const options = useHost(() => s.type === "choice" ? host.options(modId, s.id) : [],
    [host.stateChanged, host.profileChanged], [modId, s.id, s.type]) ?? [];
  // (Delete on it: its default)
  // (its help, then the line of help of the option shown, then why it is locked, as the Insert menu's help card says them)
  const props = { label, ...focusOf(cx, `@setting:${s.id}`, settingHelp(s.help ?? "", s.hint, s.locked)),
    disabled: !s.editable || !cx.writable,
    onReset: () => set(null) };
  switch (s.type) {
    case "toggle":
      return <Checkbox {...props} value={s.value === true} onChange={set} />;
    case "choice":
      return (
        <Field label={label}>
          <Choice {...props} options={options} value={typeof s.value === "number" ? s.value : 0}
            valueText={s.presetChanged && options[s.value as number] !== undefined
              ? t("{option} (changed)", { option: options[s.value as number]! }) : undefined}
            onChange={set} />
        </Field>
      );
    case "slider":
      return (
        <Field label={label}>
          <Slider {...props} value={typeof s.value === "number" ? s.value : s.min ?? 0} min={s.min ?? 0}
            max={s.max ?? 1} step={s.step ?? 1} unit={s.unit ?? undefined} onChange={set} />
        </Field>
      );
    case "number":
      return (
        <Field label={label}>
          <TextInput {...props} value={s.value === null ? "" : String(s.value)}
            onSubmit={(t) => { const n = Number(t.trim()); if (t.trim() !== "" && Number.isFinite(n)) set(n); }} />
        </Field>
      );
    case "color":
    case "text":
      return (
        <Field label={label}>
          <TextInput {...props} value={s.secret ? "" : typeof s.value === "string" ? s.value : ""}
            maxLength={s.maxLength === null ? undefined : Math.min(Math.max(s.maxLength, 1), 4096)} onSubmit={set} />
        </Field>
      );
    case "keybind": {
      const v = s.value as { key?: string | null; pad?: string | null } | null;
      // (its key (the wheel's notches too: an action reads presses; never Open debug page's, `$debugKey`, which the
      //  renderer's key queue reads and the wheel never reaches), and its controller's button or chord: the Bindings
      //  page's line, the same value)
      return (
        <BindingRow {...props} wheel={s.id !== "$debugKey"} focusKey={props.focusKey ?? `@setting:${s.id}`} keyValue={v?.key ?? ""}
          padValue={v?.pad ?? ""} onKey={(key) => set({ key: key === "" ? null : key, pad: v?.pad ?? null })}
          onPad={(pad) => set({ key: v?.key ?? null, pad: pad === "" ? null : pad })} />
      );
    }
    default:
      return null;
  }
}

function ModView({ cx, r }: { cx: Cx; r: ModsHostMod }) {
  const p = r.page;
  // (once this page has had a screen effect, the tab is read again about twice a second while the page is open, even
  //  while its effect list is empty: a mod that replaces its effect releases the old one before making the new one)
  const hadEffects = useRef(false);
  if (p && p.effects.length)
    hadEffects.current = true;
  const polled = hadEffects.current;
  useEffect(() => {
    if (!polled)
      return undefined;
    shown.n++;
    return () => { shown.n--; };
  }, [polled]);
  const offAsked = cx.st.offAsked && Date.now() - cx.st.offAsked.at < OFF_ASKED_MS ? cx.st.offAsked.id : null;
  const help = modHelp(cx.tab.listBad, r, offAsked, true);
  const granted = p ? p.permissions.filter((q) => q.granted).length : 0;
  const optional = p ? p.permissions.filter((q) => q.optional).length : 0;
  // (its settings a part at a time, read of the game for the part shown: the tab holds none of them; the part of the
  //  setting a search led to while it asks for the focus)
  const key = keyOf(cx.st.page);
  const wanted = cx.st.parts?.[key] ?? 0;
  const asked = settingOfFocus(cx.st.target) ?? "";
  const read = useHost(() => host.settings(r.id, wanted, asked), [host.stateChanged, host.profileChanged],
    [r.id, wanted, asked]);
  // (the part read before kept while the same part is read again (the search's ask over): its rows not gone for a frame,
  //  which would take the focus off the control the search led to)
  const last = useRef<{ id: string; part: number; got: NonNullable<typeof read> } | null>(null);
  if (read !== undefined)
    last.current = { id: r.id, part: wanted, got: read };
  const got = read ?? (last.current?.id === r.id && last.current.part === wanted ? last.current.got : undefined);
  const settings = got?.settings ?? [];
  // (a search led to the switch of a mod whose switch cannot be pressed: the focus on the next thing that can)
  if (cx.st.target === "@switch" && ((r.required && r.enabled) || !cx.writable)) {
    const first = settings.find((s) => s.editable && cx.writable);
    cx = { ...cx, st: { ...cx.st, target: p?.permissions.length ? "@permissions"
      : first ? `@setting:${first.id}` : undefined } };
  }
  return (
    <Column>
      <Head cx={cx} title={modName(r)}>
        <Checkbox label={statusText(r)} {...focusOf(cx, "@switch", help)} value={r.enabled}
          disabled={(r.required && r.enabled) || !cx.writable} onChange={(on) => switchMod(r, on)} />
        {/* (a warning and its yes: in the built-in theme, so no mod's theme hides them) */}
        {r.asks && r.warning ? (
          <BuiltinTheme>
            <Note tone="danger">{r.warning}</Note>
            {!r.acceptElsewhere ? (
              <Button {...focusOf(cx, "@accept", join(r.warning))} disabled={!cx.writable}
                onPress={() => edit("accept", { id: r.id })}><Text>{t("Accept")}</Text></Button>
            ) : null}
          </BuiltinTheme>
        ) : null}
        {p && p.permissions.length ? (
          <Link {...focusOf(cx, "@permissions", join(t("What {name} may do: what it needs, granted when it was turned "
            + "on, and what it may ask for while it runs ({n} optional).", { name: modName(r), n: optional }),
            t("Enter shows them, with their risks; the optional ones are switched there.")))}
            label={t("Permissions")} value={t("{n} of {all} granted", { n: granted, all: p.permissions.length })}
            onPress={() => open(cx, { kind: "permissions", id: r.id })} />
        ) : null}
      </Head>
      {p && p.settingCount ? (
        <SettingSections cx={cx} modId={r.id} settings={settings}
          nav={<PartNav part={got?.part ?? 0} parts={got?.parts ?? 1} go={goPart(key)} />} />
      ) : null}
      {/* (the page the mod draws itself, while it has one mounted: its own nodes and events; the menu's is the menu) */}
      {!p?.settingsPage || p.id === SLOT.mod ? null : p.settingsPage === "bare" ? <ModPage of={p.id} /> : (
        // (shut, it is this mod's alone that stays shut; the page is its only child: the kit follows that one's height)
        <Section title={t("Its page")} id={fitKey(`@page:${p.id}`, "@section:")}><ModPage of={p.id} /></Section>
      )}
      {p && p.debugPage ? (
        // (its debug page, while it has one mounted: the menu closes and the page opens in play, as its key opens it)
        <Button {...focusOf(cx, "@debug-page", t("Enter closes the menu and opens {name}'s debug page in play, if it has "
          + "one. Its key (above) opens and closes it too; Esc closes it.", { name: modName(r) }))}
          onPress={() => edit("debug", { id: p.id })}>
          <Text>{t("Open debug page")}</Text>
        </Button>
      ) : null}
      {p && p.effects.length ? (
        <Section title={t("Screen effects")}>
          {p.effects.map((f) => (
            <EffectSwitch key={`fx${f.index}`} cx={cx} id={p.id} f={f} />
          ))}
        </Section>
      ) : null}
      {r.cheatsFolder && cx.tab.cheats.some((c) => c.folder === r.cheatsFolder)
        ? (
          <Section title={t("Cheats")} reveal={cx.st.target?.startsWith("@cheat:") === true}>
            <CheatLines cx={cx} folder={r.cheatsFolder} />
          </Section>
        ) : null}
      <Section title={t("About")}>
        {about(r).map(([label, text]) => (
          <Fact key={label} label={label} value={text} />
        ))}
      </Section>
      {p && p.canRestart ? (
        <Button {...focusOf(cx, "@restart-mod", join(p.state,
          t("Enter starts it again at the next frame, its script afresh. Its storage and settings are kept.")))}
          disabled={!cx.writable} onPress={() => edit("restart", { id: r.id })}>
          <Text>{t("Start {name} again", { name: modName(r) })}</Text>
        </Button>
      ) : null}
    </Column>
  );
}

/** A mod's permissions: what each lets it do, in plain words, a checkbox each (granted or not; one the player cannot
 *  switch is shown, not changed), the risky ones marked under it; the needed ones, then those it may ask for. The help
 *  card says the rest: the risk, whether it can be changed and how, its name for mods. */
function PermissionsPage({ cx, r }: { cx: Cx; r: ModsHostMod }) {
  const all = r.page?.permissions ?? [];
  const one = (p: ModsHostPermission) => {
    const k = all.indexOf(p);
    const mark = riskMark(p.risk);
    const how = p.switchable ? (cx.writable ? t("Enter grants it or takes it back.") : "")
      : p.optional ? t("The mod asks for it while it runs.") : t("The mod needs it: it is granted as the mod is turned on.");
    const help = join(toldOf(p), mark ? `${mark}: ${t("high")}.` : "", how, t("Its name for mods: {id}", { id: p.name }));
    return (
      <Column key={p.name} gap={0}>
        <Checkbox label={toldOf(p)} {...focusOf(cx, `@perm:${k}`, help)} value={p.granted}
          disabled={!p.switchable || !cx.writable}
          onChange={(on) => edit("permission", { id: r.id, name: p.name, on })} />
        {mark ? <Text style={look.risk}>{mark}</Text> : null}
        <Names names={p.names} />
      </Column>
    );
  };
  const needed = all.filter((p) => !p.optional), asked = all.filter((p) => p.optional);
  return (
    <Column>
      <Head cx={cx} title={t("{name}: Permissions", { name: modName(r) })}>
        {/* (what the mod may do, its risks said: in the built-in theme, so no mod's theme hides them) */}
        <BuiltinTheme>
          {needed.length ? <Section title={t("Needs")} collapsible={false}>{needed.map(one)}</Section> : null}
          {asked.length ? <Section title={t("May ask for")} collapsible={false}>{asked.map(one)}</Section> : null}
        </BuiltinTheme>
      </Head>
    </Column>
  );
}

function CommandsPage({ cx }: { cx: Cx }) {
  return (
    <Column>
      <Head cx={cx} title={t("Commands")}>
        {cx.tab.commands.map((c, k) => c.args.length ? (
          // (a command with arguments opens their page: a link; one with none runs: a button)
          <Link key={`${c.modId}:${c.id}`} {...focusOf(cx, `@command:${k}`, join(c.help))} disabled={!cx.writable}
            label={c.label} onPress={() => open(cx, { kind: "command", index: k })} />
        ) : (
          <Button key={`${c.modId}:${c.id}`} {...focusOf(cx, `@command:${k}`, join(c.help))} disabled={!cx.writable}
            onPress={() => edit("command", { id: c.modId, command: c.id, args: null })}><Text>{c.label}</Text></Button>
        ))}
      </Head>
    </Column>
  );
}

/** An argument's input, its value the page's own until Run. */
function ArgInput({ a, value, set }: { a: ModsHostArg; value: unknown; set: (v: unknown) => void }) {
  const props = { label: a.label, focusKey: `@arg:${a.name}` };
  switch (a.kind) {
    case "toggle":
      return <Checkbox {...props} value={value === true} onChange={set} />;
    case "choice": {
      const i = Math.max(a.options.indexOf(String(value)), 0);
      return (
        <Field label={a.label}>
          <Choice {...props} options={a.options.slice(0, CHOICES)} value={i} onChange={(k) => set(a.options[k])} />
        </Field>
      );
    }
    case "number":
      return (
        <Field label={a.label}>
          {a.min !== null && a.max !== null
            ? <Slider {...props} value={typeof value === "number" ? value : a.min} min={a.min} max={a.max}
                step={a.step || 1} onChange={set} />
            : <TextInput {...props} value={String(value ?? "")}
                onSubmit={(t) => { const n = Number(t); if (Number.isFinite(n)) set(n); }} />}
        </Field>
      );
    default:
      return <Field label={a.label}><TextInput {...props} value={String(value ?? "")} onSubmit={set} /></Field>;
  }
}

function CommandPage({ cx, index }: { cx: Cx; index: number }) {
  const c = cx.tab.commands[index];
  const [args, setArgs] = useState<Record<string, unknown>>(() =>
    Object.fromEntries((c?.args ?? []).map((a) => [a.name, a.default])));
  if (!c)
    return <List cx={cx} />;
  return (
    <Column>
      <Head cx={cx} title={c.label}>
        {c.help ? <Note tone="muted">{c.help}</Note> : null}
        {c.args.map((a) => <ArgInput key={a.name} a={a} value={args[a.name]}
          set={(v) => setArgs({ ...args, [a.name]: v })} />)}
        <Button focusKey="@run" disabled={!cx.writable}
          onPress={() => edit("command", { id: c.modId, command: c.id, args })}><Text>{t("Run")}</Text></Button>
      </Head>
    </Column>
  );
}

function HudPage({ cx }: { cx: Cx }) {
  const options = cx.tab.hudPlaces.map(placeLabel);
  const mods = [...new Set(cx.tab.hud.map((h) => h.modId))];
  return (
    <Column>
      <Head cx={cx} title={t("HUD layout")}>
        {mods.map((id) => {
          const name = nameOf(cx.tab, id);
          // (a row's control named with its mod, as the Bindings page's: its help card and a screen reader say whose)
          return (
            <Section key={id} title={name} collapsible={false}>
              {cx.tab.hud.map((h, k) => h.modId !== id ? null : (
                <Field key={h.key} label={h.label}>
                  <Choice label={hudLabel(cx.tab, id, h.label)} {...focusOf(cx, `@hud:${k}`)} options={options}
                    value={Math.max(cx.tab.hudPlaces.indexOf(h.place), 0)} disabled={!cx.writable}
                    onChange={(i) => edit("hud", { id: h.modId, key: h.key, place: cx.tab.hudPlaces[i] ?? "own" })} />
                </Field>
              ))}
            </Section>
          );
        })}
      </Head>
    </Column>
  );
}

/** The permission prompt waiting, over every page: what the mod asks for, Allow or Deny (Back denies). */
function Prompt({ tab }: { tab: ModsHostTab }) {
  const p = tab.prompt;
  if (!p)
    return null;
  const says = p.kind === "request" ? "{name} asks for:" : p.kind === "update" ? "{name} now needs:" : "{name} needs:";
  const title = `${p.modName} ${p.version}`;
  // (in the built-in theme: no mod's theme can hide or dress up what is asked)
  return (
    <BuiltinTheme>
      {/* (its id beside its name: a name is the mod's own to choose, and may be another's, "Longshot" even) */}
      <Section id={fitKey(title, "@section:")} title={title}>
        <Note>{t(says, { name: `${p.modName} (${p.modId})` })}</Note>
        {p.asked.map((a) => (
          <Column key={a.name} gap="$space.1">
            <Row style={look.line}><Text style={look.grow}>{toldOf(a)}</Text><Text style={a.risk === "low" ? look.muted : look.danger}>
              {t(a.risk)}</Text></Row>
            <Names names={a.names} />
          </Column>
        ))}
        <Row style={look.line}>
          <Button focusKey="@yes" onPress={() => edit("answer", { serial: p.serial, allow: true })}><Text>{t("Allow")}</Text></Button>
          <Button focusKey="@no" autoFocus onPress={() => edit("answer", { serial: p.serial, allow: false })}>
            <Text>{t("Deny")}</Text>
          </Button>
        </Row>
      </Section>
    </BuiltinTheme>
  );
}

/** A screen effect's player switch, shown as the renderer has it: the tab is read again after each press (see
 *  ModsTab), since the renderer's change fires no event. Nothing is kept here, so a box drawn again (its section opened
 *  again, its mod restarted) shows the renderer's value, never an earlier press; the tab is read when a box is drawn
 *  and about twice a second while one is shown. */
function EffectSwitch({ cx, id, f }: { cx: Cx; id: string; f: ModsHostPage["effects"][number] }) {
  // (drawn, or drawn again as its section is opened: the renderer's value is read now, not the one the tab was read with)
  useEffect(() => { rereadTab(); }, []);
  return (
    <Checkbox label={t("Effect {n} ({where})", { n: f.index + 1, where: t(EFFECT_POINT[f.point]) })}
      {...focusOf(cx, `@effect:${f.index}`, join(f.why, f.gpuMs > 0 ? t("{ms} ms of the GPU a frame.", { ms: f.gpuMs.toFixed(2) }) : "",
        f.on ? "" : t("The mod has it off.")))}
      value={f.playerOn} disabled={!cx.writable}
      onChange={(on) => { edit("effect", { id, index: f.index, on }); rereadTab(); }} />
  );
}

/** A page's body. */
function Body({ cx, p }: { cx: Cx; p: Page }) {
  const r = "id" in p ? cx.tab.mods.find((m) => m.id === p.id) : undefined;
  switch (p.kind) {
    case "mod": return r ? <ModView cx={cx} r={r} /> : <List cx={cx} />;
    case "permissions": return r ? <PermissionsPage cx={cx} r={r} /> : <List cx={cx} />;
    case "commands": return <CommandsPage cx={cx} />;
    case "command": return <CommandPage cx={cx} index={p.index} />;
    case "hud": return <HudPage cx={cx} />;
    default: return <List cx={cx} />;
  }
}

function ModsTab() {
  const [st, set] = useState<State>(START);
  const pages = useRef(new Map<string, Page>());
  const [again, setAgain] = useState(0);
  reread.bump = () => setAgain((n) => n + 1);
  useFrame(() => {
    if (shown.n > 0 && ++shown.idle >= REREAD_EVERY) {
      shown.idle = 0;
      reread.frames = Math.max(reread.frames, 1);
    }
    if (reread.frames > 0) {
      reread.frames--;
      setAgain((n) => n + 1);
    }
  });
  const read = useHost(host.tab, [host.stateChanged, host.profileChanged], [again]);
  // (undefined in the render whose `again` moved on: the tab drawn last stays until the next frame's read)
  const kept = useRef<ModsHostTab | null>(null);
  const tab = read ?? kept.current ?? host.tab();
  kept.current = tab;
  const state = useHost(host.state, [host.stateChanged, host.profileChanged]);
  cur.st = st;
  cur.set = set;
  cur.tab = tab;
  const cx: Cx = { tab, st, set, writable: state.channel, lang: langNow() };
  if (tab.prompt)
    return <Prompt tab={tab} />;
  const at = keyOf(st.page);
  pages.current.set(at, st.page);
  // (the menu's Mods tab chosen again (its slot's epoch moved on): back to the list, as a tab chosen again does)
  return (
    <Box style={look.tab} onOpen={() => set({ ...START })}>
      {!state.channel && state.why && tab.safeStart === 0 ? <Note tone="muted">{state.why}</Note> : null}
      <Pages at={at} keep={[LIST.kind]} page={(key, shown, end) => (
        <Box page={fitKey(key)} style={look.page}>
          <Body cx={cx} p={pages.current.get(key) ?? LIST} />
          {shown && key === at && st.target ? <Asked key={st.target} /> : null}
          {end}
        </Box>
      )} />
    </Box>
  );
}

// A mod of the player's that did not load or start, or whose content was not added, would just seem to do nothing: said
// once a session, in one notice, as play first begins (not on the title screen, which Skip title screen leaves at
// once). The loader counts them once every mod has had its start (not tab(), which writes every mod's page: too large with many); the reason is on the
// mod's page here. Kept through a hot reload of this mod's sources, so it is not said again.
const start = dev.keep("startNotice", () => ({ said: false }));
if (!start.said) {
  const atPlay = update.on(() => {
    if (game.state().mode !== "play")
      return;
    const n = host.startupFailed();
    if (n === null)   // (a mod still to start: a later frame)
      return;
    atPlay.off();
    start.said = true;
    if (n > 0) {
      log.info(`told the player that ${n} of their mods did not load`);
      notify(failedLine(n), { seconds: 10 });
    }
  });
}

// (the menu's search chose something of the tab's: its page, the control asking for the focus; only system/menu can
// emit this)
// (the part of a long list holding that control kept, so it stays shown once the control stops asking for the focus)
event<{ readonly page: Page; readonly focus: string }>("system/menu:goto").on((to) => {
  const setting = to.page.kind === "mod" ? settingOfFocus(to.focus) : null;
  const part = setting !== null && to.page.kind === "mod" ? host.settings(to.page.id, 0, setting).part : null;
  cur.set({ page: to.page, offAsked: null, target: to.focus,
    parts: part === null ? cur.st.parts : { ...cur.st.parts, [keyOf(to.page)]: part } });
});

// (the strings files read at the start, under its longer budget, not in the menu's first open)
t("Commands");
mount(<ModsTab />, { surface: "slot", mod: SLOT.mod, name: SLOT.name });
