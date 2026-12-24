# progress

The Progress catalogue: what there is to do in the game, and each line's state in a save (done, can be got now, or
locked), evaluated here once for both of its readers, so they always agree:

- the game's `longshot/progress` service (`game/crates/api/src/services/progress.rs`), from the live game's values,
  for any mod ([docs/modding/progress.md](../../../docs/modding/progress.md));
- the modtool ops `save_progress` and `save_progress_mark`, from a save slot's `progress.sav`, for the launcher's
  Progress page while the game is closed ([mod-ops](../../../docs/dev/reference/mod-ops.md#a-saves-progress)).

## `data/catalogue.tsv`

Written by hand from the game's own flag names and enum value names; no game file, no text, and no placement id (an
id is the game's data). Tab separated; a line beginning `# ` is a comment.

A placement is named by reference: `@<map>:<actor>` (the only placement of that actor in that map, its `_Dynamic` and
`_Static` layers together), `@<map>:<actor>:<rank>` (the rank-th of them by id, from 1, the smallest first), either
followed by `+N` or `-N` (a number added to the id: a Gold Skulltula's other key). The map and the actor are the game's
names, as `content.read.placements` takes them. A reference stands where an id would: `key @...`, `gs @...`, a chest's
flag `IsTreasureBoxOpen.@...`. Each reader resolves the text against the player's own game files before reading it
(`resolve`: the game's service through its content reader, the modtool ops through the builder's romfs);
`Catalogue::read` refuses a text with a reference left. A reference the player's game does not have is written 0: its
line is never done, and its effects are dropped so it is never marked. The game reads the maps as its mods change them,
the modtool ops the game's own: a mod that adds a placement of the same actor to a map, with a smaller id, moves a
rank in the game only. The tests resolve against made-up ids
(`test_placements`).

- `#chapter <n>`: the story's chapters, numbered from 0 in order (names: the string `chapter.<n>`).
- `#place <key>`: an area's key, the game's map name (names: the string `place.<key>`; show the game's own,
  `content.read.mapName`, where it has one).
- `#stat <flag> <hash>`: a total the game counts to.
- A line: `id`, `chapter`, `place`, `area`, `kind`, `reward`, `test`, `needs`, `effects`.
  - `id`: `<kind>.<area>.<name>`, lower case: API from the start, mods and saved achievements refer to it, so it never
    changes once shipped. A content mod's lines, later, will carry its own id before theirs.
  - `place`: where the catalogue lists it (an area key, `Story` or `SideQuests`); `area`: the map it happens in.
  - `kind`: `story`, `quest`, `minigame`, `trade`, `chest`, `heart`, `fairy`, `bean`, `poe` or `skulltula`;
    `reward`: `item`, `heart`, `skulltula`, `fairy`, `rupees`, `dungeon`, `upgrade` or `other`.
  - `test`: how a save tells the line is done. `bool F D`, `enum F D END`, `min F D N`, `oneof F D V…`, `gs ID` (a Gold
    Skulltula: its key or the key + 2), `key ID`, `at ID` (never done: the line's place on the map, for one of several the save does not tell apart, the Big Poes), `not TEST`, `TEST/TEST` (either), `count N TEST,TEST…` (at least N of
    them, N from 1 to their number: the Nth of things alike, done in any order; its tests are of the kinds before it,
    with no `/` and no `count` in them, else the catalogue does not read). F, D, END, N and V are names, read as
    their MurmurHash3 (x86, 32 bits, seed 0, as the game hashes its names), or numbers (digits only); a flag the save
    lacks reads as its default D.
  - `needs`: what it takes: `path|path` (one is enough), a path `requirement;requirement` (all needed), a requirement
    `test/test` (either). Empty: nothing.
  - `effects`: what the game writes when it is done (`complete`, the launcher's mark); `need TEST` among them refuses
    the mark until the save meets TEST, an order the marks keep where the game keeps none (the Big Poes, the Nth
    marked after the one before). It goes before any `from` in the line's effects: a `from` gates the ones after it,
    `need` too. `tally N F1,F2,…` sets to 1 the first flags of the list not set yet, in its order, until N of them are
    (none when N are already), so the Nth marked never counts more than N. A wrong `need` (a test of no kind it
    knows anywhere in it, under a `not` or beside a `/` too) or `tally` fails the catalogue, not the mark.

## `strings/<language>.json`

The texts, by key: a line's name under its id, and `<id>.reward`, `<id>.needs`, `<id>.detail` (each only when it has
one); `chapter.<n>`, `place.<key>`, `kind.<key>`, `reward.<key>`. The names of a chest, a Piece of Heart, a Heart
Container, a Gold Skulltula, a Great Fairy, a magic bean, a trade and the Skulltula House's rewards are short, the thing
alone ("Cliff Chest", "Gohma", "Keaton Mask", "10 tokens"): a list says the kind by its icon and group. Two lines of a
kind in one area never have the same name: with the same thing, each says after it what is done ("Keaton Mask: borrow",
"Keaton Mask: pay"), in few letters, as the side panel cuts a name at the end of its line (278 px). A name never says
its area (a list shows it under its area's name, a label in the world by its spot: "Bridge Clearing", not "Lost Woods,
bridge"), and a detail, shown under its name, never starts by saying the name or the area again ("Opened at night: ...",
not "Shield grave, opened at night: ..."); a line listed under Story or Side quests keeps its area in its detail. Where a name
shows alone, its kind's word goes before it: `named.<kind>` (`chest`, `boss` for a Heart Container, `heart`, `fairy`,
`bean`, `skulltula`, `trade`, `skulltula_house`); `kind.boss` names the Heart Containers' group (the Progress
window's). English (`en.json`) has every key, French (`fr.json`) and Spanish (`es.json`) too; a language without a
key falls back to English (`text`). The other languages of the menu are to be translated into new files beside these,
and listed in `LANGUAGES`.

## The save

`Save::read` reads a `progress.sav` (header, the table of (hash, value) pairs in 33 sections, the data, then the list of
64-bit keys ended by 0; the game keeps no checksum); `complete` writes a line done as the game would have it. The
service builds a `Save` from the live game's values instead (the catalogue's `hashes` and `keys`).

Tests: `cargo test -p progress` (synthetic saves, no game data).
