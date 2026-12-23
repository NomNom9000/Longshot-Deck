// The Mods tab's texts and rules, apart from the drawing: a mod's name, its switch's words, its help on the list and
// its page, the list's own lines (Restart now, Safe start), About, the HUD page's places. Pure,
// so the drawing (main.tsx) and the tests read the same. The texts are the old drawing's (the renderer menu's draw_mods)
// and the loader's (a row's detail, note, state, warning and changes). The tab's own words are in the menu's language
// (longshot/i18n: strings/<lang>.json, keyed by the English, `{name}` a part filled in); the loader's are as it says them.

import { t } from "longshot/i18n";
import type { ModsHostMod, ModsHostSetting, ModsHostTab } from "longshot/mods-host";

/** A page of the tab. */
export type Page =
  | { readonly kind: "list" }
  | { readonly kind: "mod"; readonly id: string }
  | { readonly kind: "permissions"; readonly id: string }
  | { readonly kind: "commands" }
  | { readonly kind: "command"; readonly index: number }
  | { readonly kind: "hud" };

export const LIST: Page = { kind: "list" };

/** The page Back goes up to; null from the list (the menu closes). */
export function up(p: Page): Page | null {
  switch (p.kind) {
    case "list": return null;
    case "permissions": return { kind: "mod", id: p.id };
    case "command": return { kind: "commands" };
    default: return LIST;
  }
}

/** A row's name: its page's, else its folder under the mods folder, else its id. */
export function modName(r: ModsHostMod): string {
  if (r.page && r.page.name)
    return r.page.name;
  return r.folder || r.id;
}

/** What a mod's switch line says: on or off, waiting for permissions, not loaded, faulted. */
export function statusText(r: ModsHostMod): string {
  if (!r.enabled)
    return t("Off");
  switch (r.page?.status) {
    case "waiting": return t("On, waits for permissions");
    case "stopped": return t("On, stopped");
    case "failed": return t("On, its start failed");
    case "notLoaded": case "cannot": return t("On, not loaded");
    default: return t("On");
  }
}

/** The notice's words, as play begins, for `n` of the player's mods that did not load or start, or add their content. */
export function failedLine(n: number): string {
  return n === 1 ? t("1 mod did not load. See why in the Mods tab.")
    : t("{n} mods did not load. See why in the Mods tab.", { n });
}

/** The most bytes of UTF-8 an input's `help` takes (the UI refuses more: `longshot/ui`'s create faults). */
export const HELP_BYTES = 1024;

/** The most bytes of UTF-8 an input's `label` takes (the UI refuses more: `longshot/ui`'s create faults). */
const LABEL_BYTES = 256;

/** `s`'s length in bytes of UTF-8, as the UI counts it. */
export function utf8Bytes(s: string): number {
  let n = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0)!;
    n += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return n;
}

/** `s` in `max` bytes: whole when it fits, else cut on a character (on a space when one is in its second half) and
 *  ended with "…". */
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

/** The most bytes of UTF-8 an input's `focusKey` and a page's `page` take (the UI refuses more, as a longer label). */
const KEY_BYTES = 128;

/** `s` as an input's `label`: whole when it fits {@link LABEL_BYTES}, else cut on a character ({@link cutTo}). */
export function fitLabel(s: string): string {
  return cutTo(s, LABEL_BYTES);
}

/** `key` as an input's `focusKey` or a page's `page`, with room for `more` (what the kit adds to it: a Section's
 *  `@section:` before its id): whole when it fits {@link KEY_BYTES}, else cut and ended with `#` and a hash of the
 *  whole (FNV-1a), so a mod's long id or folder still keys its own line and page, the same each frame. */
export function fitKey(key: string, more = ""): string {
  const room = KEY_BYTES - utf8Bytes(more);
  if (utf8Bytes(key) <= room)
    return key;
  let hash = 0x811c9dc5;
  for (let i = 0; i < key.length; i++)
    hash = Math.imul(hash ^ key.charCodeAt(i), 0x01000193);
  const tag = `#${(hash >>> 0).toString(16).padStart(8, "0")}`;
  return cutTo(key, room - tag.length) + tag;
}

/** A help box's text: the parts given (trimmed, the empty ones left out), each after a blank line, in
 *  {@link HELP_BYTES}, the first cut rather than the others ({@link fitHelp}). */
export function join(...parts: string[]): string {
  const [first = "", ...rest] = parts.map((p) => p.trim());
  return fitHelp(first, rest);
}

/** A setting row's help box: its help, its option's line and why it is locked (the empty ones left out), each after a
 *  blank line, in {@link HELP_BYTES}; too long, the later ones are kept first: why it is locked whole, the option's line
 *  cut to the room that leaves, then the help (a part with less room than a few words left out). */
export function settingHelp(help: string, hint: string, locked: string): string {
  const given = [help, hint, locked].map((p) => p.trim()).filter((p) => p !== "");
  const all = given.join("\n\n");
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

/** A help box's text: `first` and `after` (said on its line, kept whole: a mod's author), then the `kept` parts (the
 *  empty ones left out), each after a blank line, in {@link HELP_BYTES}. A mod's description (up to 1024 bytes) and
 *  the lines said after it can be more, so `first` is cut to the room the others leave, and only when they alone are
 *  too long is the whole cut at its end. */
export function fitHelp(first: string, kept: readonly string[], after = ""): string {
  const tail = kept.filter((p) => p !== "").join("\n\n");
  const all = [(first + after).trim(), tail].filter((p) => p !== "").join("\n\n");
  // (a UTF-16 unit is 3 bytes of UTF-8 at most, a pair 4: short text fits uncounted, and most fits counted once)
  if (all.length * 3 <= HELP_BYTES || utf8Bytes(all) <= HELP_BYTES)
    return all;
  const room = HELP_BYTES - (tail === "" ? 0 : utf8Bytes(tail) + 2) - utf8Bytes(after);
  // (less room than a few words: the others alone)
  const head = (first === "" || room < 32 ? after : cutTo(first, room) + after).trim();
  return cutTo([head, tail].filter((p) => p !== "").join("\n\n"), HELP_BYTES);
}

/** A mod's help on the list and its page's switch: what it is, by whom, and what its keys do, then the lines `after` it
 *  (a movable line's place): all kept whole, the description alone cut when they are too long together. */
export function modHelp(listBad: boolean, r: ModsHostMod, offAsked: string | null, onPage: boolean,
  after: readonly string[] = []): string {
  const by = r.page && r.page.author ? ` ${t("By {author}.", { author: r.page.author })}` : "";
  let hint = r.note ? `${r.note} ` : "";
  if (offAsked === r.id)
    hint = `${t("Turning it off stops {mods} too: they need it. Off again turns them all off.", { mods: r.dependents.join(", ") })} `;
  else if (r.asks && r.warning)
    hint += `${r.warning} ${onPage ? t("Accept turns it on.") : t("Its page's Accept accepts it.")} `;
  else if (r.build)
    hint += `${t("It waits for a build of the game (Longshot Builder).")} `;
  if (onPage)
    hint += r.live ? t("On and Off take effect at once, while you play.") : t("Its switch takes effect at the next start.");
  else if (r.system)
    hint += t("A mod of Longshot's own: it stays first.");
  else if (r.cheatsFolder)
    hint += t("Opens its page: its switch and its cheats.");
  else
    hint += t("Opens its page: its switch, permissions and settings.");
  if (listBad && !r.listNoted)
    hint = `${t("profile.json is not a list of mods, so your switches are not read (the log says why).")} ${hint}`;
  // (a long description cut, its author kept whole after it)
  return fitHelp(r.detail.trim(), [hint.trim(), ...after.map((l) => l.trim())], by);
}

/** The list's Restart now line: its value and its help. */
export function restartLine(tab: ModsHostTab): { value: string; help: string } {
  const n = tab.rebuild.length;
  let help = t("The mods' order or switches changed: they apply at the next start.");
  if (n > 0)
    help += ` ${tab.builder
      ? (n === 1 ? t("1 mod has code that waits for a build: Longshot Builder builds the game first, then starts it again.")
        : t("{n} mods have code that waits for a build: Longshot Builder builds the game first, then starts it again.", { n }))
      : (n === 1 ? t("1 mod has code that waits for a build, and only Longshot Builder can build it: this game was not started "
        + "by it, so the code applies once you start the game from Longshot Builder.")
        : t("{n} mods have code that waits for a build, and only Longshot Builder can build it: this game was not started by "
        + "it, so the code applies once you start the game from Longshot Builder.", { n }))}`;
  return {
    value: n > 0 && tab.builder ? t("Build, then start") : t("To apply"),
    help: join(help, t("Enter saves the settings and starts the game again now. Progress since your last save is lost.")),
  };
}

/** The list's Safe start line: nothing to press (a safe start is the builder's or the game's): its label, value, help. */
export function safeLine(safe: number): { label: string; value: string; help: string } {
  if (safe === 1)
    return { label: t("Started without mods (safe start)"), value: t("Set for this game"), help: join(
      t("This game was started with Safe start (HOS_NO_MODS, the launcher's Safe start): no mods but Longshot's own."),
      t("Start the game without it to have your mods again.")) };
  if (safe === 2)
    return { label: t("Started without mods (safe start)"), value: t("From the builder"), help: join(
      t("Started without mods (safe start): Longshot Builder started this game with no mods but Longshot's own, and the "
        + "list is kept as it was."),
      t("Start the game again from Longshot Builder or the launcher to have your mods again.")) };
  return { label: t("Safe start"), value: t("From the builder"), help: t("A start with no mods but Longshot's own, for a mod "
    + "that keeps the game from starting or playing: the launcher's Safe start, or Longshot.exe play --safe-start. The list "
    + "and your mods are kept.") };
}

/** A mod's state as its line in the list says it, in a word or two; `act`: the player has something to do (or to know),
 *  drawn in the warning colour, the rest muted. */
export function listStatus(r: ModsHostMod): { text: string; act: boolean } {
  if (!r.enabled)
    return { text: t("Off"), act: false };
  if (r.asks && r.warning)
    return { text: t("Needs your OK"), act: true };
  if (r.build)
    return { text: t("Waits for a build"), act: false };
  // (a mod made for the emulators, left out of the build whole: it has no page to say so)
  if (r.held && !r.page)
    return { text: t("Not loaded"), act: true };
  const p = r.page;
  switch (p?.status) {
    case "starting": return { text: t("Starting"), act: false };
    case "waiting": return { text: t("Waits for permissions"), act: true };
    case "stopped": return { text: t("Stopped"), act: true };
    case "failed": return { text: t("Failed"), act: true };
    case "notLoaded": return { text: t("Not loaded"), act: true };
    case "cannot": return { text: t("Cannot run"), act: true };
    default: break;
  }
  return { text: t("On"), act: false };
}

/** What a mod has, from the loader's line about it ("Has: a script. Permissions: ..."): its parts, without the label
 *  the page says beside them (its permissions are a page of their own). */
function hasOf(detail: string): string {
  const m = /^Has: (.*?)\.(?: Permissions: .*)?$/.exec(detail);
  const upper = (x: string) => x.charAt(0).toUpperCase() + x.slice(1);
  return m ? `${upper(m[1] ?? "")}.` : detail;
}

/** The loader's note about a mod, without the state it starts with when the page says that. */
function noteOf(r: ModsHostMod): string {
  const state = r.page?.state.trim() ?? "";
  const note = r.note.trim();
  return state && note.startsWith(state) ? note.slice(state.length).trim() : note;
}

/** The page's About lines: label and text, each said only when it has something, and once. */
export function about(r: ModsHostMod): [string, string][] {
  const out: [string, string][] = [];
  const p = r.page;
  if (modName(r) !== r.id)
    out.push([t("ID"), r.id]);
  if (p) {
    if (p.version)
      out.push([t("Version"), p.author ? t("{version}, by {author}", { version: p.version, author: p.author }) : p.version]);
    if (p.state)
      out.push([t("State"), p.state]);
    if (p.changes)
      out.push([t("Changes"), p.changes]);
  }
  out.push([t("Has"), hasOf(r.detail) || t("Nothing Longshot uses.")]);
  if (r.modules)
    out.push([t("Code modules"), r.modules]);
  const note = noteOf(r);
  if (note)
    out.push([t("Notes"), note]);
  return out;
}

/** The HUD page's option of a place (`own`, a region, `hidden`). */
export function placeLabel(place: string): string {
  return place === "own" ? t("Its own place") : place === "hidden" ? t("Hidden") : place;
}

/** A permission's risk as a short mark beside it: a high one's alone (an unsafe one's words say what it can do). */
export function riskMark(risk: string): string {
  return risk === "high" ? t("High risk") : "";
}

/** A mod's name by its manifest id (its row's, else the id), followed by the id, "Twins (owner/name)", where it could
 *  be taken for another mod of the list's (as the mod inspector tells twins apart): another has the same name, or this
 *  one ends with another's id in brackets. At most `room` bytes of UTF-8: the name cut, the id kept whole. */
export function nameOf(tab: ModsHostTab, id: string, room = Infinity): string {
  const r = tab.mods.find((m) => m.page?.id === id);
  if (!r)
    return id;
  const name = modName(r);
  const alike = tab.mods.some((m) => m !== r
    && (modName(m) === name || (m.page !== null && name.endsWith(` (${m.page.id})`))));
  if (!alike)
    return cutTo(name, room);
  const beside = ` (${id})`;
  return cutTo(name, room - utf8Bytes(beside)) + beside;
}

/** A HUD row's control name: its mod's ({@link nameOf}), then its root's label, in {@link LABEL_BYTES}: the mod's name
 *  cut to the room the rest leaves (a name of 128 bytes, the id beside it and a label of 64 can be 326 together). */
export function hudLabel(tab: ModsHostTab, id: string, label: string): string {
  const after = `: ${label}`;
  return nameOf(tab, id, LABEL_BYTES - utf8Bytes(after)) + after;
}

/** The row id of a manifest id (what an edit names). */
export function rowIdOf(tab: ModsHostTab, id: string): string {
  return tab.mods.find((m) => m.page?.id === id)?.id ?? id;
}


/** A word of a row of the game's own (its id or action starting "$": Sound volume, Open debug page), which the game
 *  gives in English, in the menu's language from the tab's strings; a mod's own row's as it comes (the game gives those
 *  in the menu's language, from the mod's strings). */
export function hostWord(id: string, text: string): string {
  return id.startsWith("$") && text ? t(text) : text;
}

/** A setting of a mod's page with its words as the page shows them ({@link hostWord}). */
export function hostWords(s: ModsHostSetting): ModsHostSetting {
  return s.id.startsWith("$")
    ? { ...s, label: hostWord(s.id, s.label), help: s.help === null ? null : hostWord(s.id, s.help) } : s;
}

/** What a focus key names of a setting (`@setting:<id>`, or its controller box's `<id>:pad`): the rest whole, for the
 *  game to find (modsHost.settings: the whole id first, as an id may hold colons, then without `:pad`); null for none. */
export function settingOfFocus(focus: string | undefined): string | null {
  return focus?.startsWith("@setting:") ? focus.slice("@setting:".length) : null;
}

/** A page's settings by group: those of none first, then each group in the order of its first row, its rows as declared. */
export function groupsOf(settings: readonly ModsHostSetting[]): { group: string | null; of: ModsHostSetting[] }[] {
  const by = new Map<string | null, ModsHostSetting[]>();
  if (settings.some((s) => s.group === null))
    by.set(null, []);
  for (const s of settings) {
    const of = by.get(s.group);
    if (of)
      of.push(s);
    else
      by.set(s.group, [s]);
  }
  return [...by].map(([group, of]) => ({ group, of }));
}

/** A setting's label under its group's title, which it need not say again: "Lights helper: more sag" is "More sag". */
export function labelIn(group: string | null, label: string): string {
  if (group === null || !label.startsWith(group))
    return label;
  const rest = /^\s*[:：]\s*(.+)$/su.exec(label.slice(group.length))?.[1];
  return rest ? rest.charAt(0).toUpperCase() + rest.slice(1) : label;
}
