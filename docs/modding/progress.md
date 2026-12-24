# Progress: what there is to do, and where the save stands

The module `longshot/progress` gives a mod Longshot's Progress catalogue: what there is to do in the game (the story's
steps, chests, Pieces of Heart, Gold Skulltulas, quests, trades...), each line with a named id, and each line's state in
the save being played. A completion tracker, an achievements mod or a pause-menu tab is built on it. The reference is
[longshot/progress](reference.md#longshotprogress).

The catalogue is one file shipped with Longshot (`game/crates/progress/data/catalogue.tsv`), read by the game and by the
launcher alike (its `save-progress` op reads a save slot's file with the same code: [mod ops](../dev/reference/mod-ops.md)),
so a line's state is the same in both. The game works the states out once for every mod that asks.

The file names each placement (a chest, a Piece of Heart, a Gold Skulltula) by its map, its actor and its rank among
that actor's placements there, never by its id: ids are the game's data. Both readers turn those into ids from the
player's own game files: the game at the first ask of the run (a call, or a listener of `changed`), on a thread of its
own, in a fraction of a second. So `catalogue()` and `details()` return promises, and `states()` is null until then. A
placement a game lacks (a map a mod changed) leaves its line never done, with no `placements`; the log names it.

## The catalogue

```ts
import { catalogue, text } from "longshot/progress";

const lines = await catalogue();
for (const l of lines) {
  // l.id: "chest.forest_temple.boss_key_chest", l.kind: "chest", l.area: "ForestTemple", ...
  console.log(text(l.id), text(`kind.${l.kind}`));
}
```

`catalogue()` settles with the same list for the whole run. Each line has:

- `id`: `<kind>.<area>.<name>`, lower case. It is stable: save it to name a line (an achievement unlocked, a line
  pinned). A line is never renamed; a line removed from the catalogue no longer shows.
- `kind`: `story`, `quest`, `minigame`, `trade`, `chest`, `heart`, `fairy`, `bean`, `poe` or `skulltula`.
- `area`: the game's map key where it happens (`ForestTemple`, as `GameState.map` begins); `place`: the area or the list
  (`Story`, `SideQuests`) the catalogue puts it in; `chapter`: the story's chapter, from 0.
- `reward`: what it gives (`item`, `heart`, `skulltula`, `fairy`, `rupees`, `dungeon`, `upgrade`, `other`).
- `placements`: the placement ids where a map has the thing (16 hex digits, as `content.read.placements` and
  `items.checked` give them). A tracker matches a check to its line with them.
- `needs`: what it takes, as the catalogue writes it (paths, each a list of requirements, each a choice of tests).
  The game reads them for the states; a mod rarely needs them.

`details()` gives, apart because their text is large (about 400 KB), each line's `{ id, test, effects }` in the same
order: `test`, how a save tells the line is done, and `effects`, what the game writes when it is done (empty when not
known), both as the catalogue writes them (the [crate's README](../../game/crates/progress/README.md) has their
syntax). For a tool that checks or edits a save line by line.

## The lists

```ts
import { catalogue, lists, text } from "longshot/progress";

const { areas, kinds, rewards } = lists();
const lines = await catalogue();
for (const k of kinds) {
  // k.key: "chest", k.textKey: "kind.chest"; the kinds in the order an area shows them
  console.log(text(k.textKey), lines.filter((l) => l.kind === k.key).length);
}
```

`lists()` gives the catalogue's lists, each in the order the game's Progress shows them, the same for the whole run;
each entry is `{ key, textKey }`, `key` what a line says and `textKey` the key of its name for `text`:

- `chapters`: the story's chapters (`key` is a line's `chapter`, a number from 0); `places`: every key a line's
  `place` or `area` can be; `areas`: the game's areas in the order the story reaches them (an area not listed comes
  after them).
- `kinds`: the kinds of lines in the order an area shows them, each with `rewardInName` (its lines say what they give
  by their kind or name: a Piece of Heart, a token); `rewards`: the kinds of reward in a filter's order, the last
  (`other`) taking what no other fits.
- `stats`: the flags of the totals the game keeps (hearts, magic, Pieces of Heart, tokens, rupees), `{ key }` alone,
  the flag's name, read with `flags.get` (`longshot/game`). A count the catalogue does not keep, such as the enemies
  defeated (`DefeatedEnemyNum.<enemy>`), is a flag as well, read by its name the same way.
- `needsWords`: the words the needs texts use, each text (`needs.<key>`) lower case with `|` between them, in the
  language asked: `adult_only` and `child_only` (items only one age uses), `adult_has` (what an adult has had since
  the way to the Master Sword), `adult` and `child` (the words a needs text ends with after ` · ` for an age) and `or`
  (the word between two ways). A tracker that shortens the needs reads them rather than keeping its own.

## Texts

The catalogue's texts are strings by key, read with `text(key)`, in the menu's language unless `{ language }` asks for
another: a line's name under its `id`, then `<id>.reward`, `<id>.needs` and `<id>.detail` where the line has one, and
`chapter.<n>`, `place.<area>`, `kind.<kind>`, `reward.<reward>` and `needs.<word>` (each `textKey` of `lists()`). A
chest's, a Piece of Heart's, a Heart Container's, a Gold Skulltula's, a Great Fairy's, a magic bean's, a trade's and the
Skulltula House's rewards' names are short, the thing alone ("Cliff Chest", "Gohma", "Keaton Mask", "10 tokens"), for
a list that shows the kind by its icon or group; two lines of a kind in one area for the same thing say after it what is
done ("Keaton Mask: borrow", "Keaton Mask: pay"). Where a name shows alone, put its kind's word before it:
`named.<kind>` (`chest`, `boss` for a Heart Container (a heart line with a `<id>.reward`), `heart`, `fairy`, `bean`,
`skulltula`, `trade`, and `skulltula_house` for the `quest.*.skulltula_house_*` lines), none for the other kinds. They
are in English, French and Spanish for now; another language gets the English text until it has its own. An area's
name as the game writes it is `content.read.mapName(area)`: prefer it where the game has one.

## States

```ts
import { catalogue, states, changed } from "longshot/progress";

const ids = (await catalogue()).map((l) => l.id);
const now = states(); // ["done", "available", "locked", ...], or null (the title screen, the placements not resolved yet)
changed.on(({ lines }) => {
  for (const l of lines) console.log(l.id, l.previous, "->", l.state);
});
```

A line is `done`, `available` (not done, and it can be got now: every need of one of its paths is met) or `locked`.
`states()` and `changed` need the `state.read` permission.

The game reads the save's values for the catalogue only while a mod asks, and never every frame:

- While a mod listens to `changed`, a read starts once a second. It is spread over a few frames (some 64 flags a frame,
  then the placements in a frame of their own), and the states are worked out again only when a value differs from the
  last read. `changed` then tells the lines whose state moved, with their `previous` state.
- `states()` answers from the last read when it is at most 3 s old, and starts a new one (once a second at most,
  whatever the calls). With nothing that fresh (the first call after a save is loaded, or a mod that calls rarely), it
  reads the whole catalogue at once, in that frame.
- Loading a save drops what was read: the next read tells every line, with `previous` null, the save's states as a
  whole. That is also the signal to start over for a mod that keeps its own view of the save. While an area loads,
  `states()` gives the last read's states.

A change shows up to a second and a few frames after the game made it. A mod that wants a check the moment it happens
listens to `items.checked` ([Items](items.md)) and reads the line's state at its next `changed`.
