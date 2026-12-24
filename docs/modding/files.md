# Files in a mod: the RomFS layers

This page is for mod authors. It says how Longshot serves the files of the mods that are on, and what happens when
several mods have the same file. [The mods reference](../dev/reference/mods.md) has the rest of the file contract: where mods live, the
list and its order, the size table and the code mods.

## Layers

The game's data is a read-only file system, the RomFS. Longshot serves it as layers:

- **Layer 0** is the game's own RomFS, extracted from your dump. A mod never ships it.
- **Each mod that is on is a layer above it**, in the order of the Insert menu's Mods tab (the profile's `profile.json`). The mod lowest
  in the list is the top layer.
- A path that no mod has is the game's own file.

Which files your game has (its models, textures, sound archives and streams, tables, maps, text archives) is in the
reference your game makes on your PC, [`Longshot.exe mod data`](tools.md#data): each row names its file in the RomFS.
- A path that several mods have is served **the last layer's copy** (the mod lowest in the list), whole. The Mods tab
  says how many of a mod's files are taken by a mod lower in the list.
- An **archive** that several mods ship whole (a `.zs` file that is a SARC archive in the game: an actor pack, a text
  archive) is made one archive of all their copies: each file inside it from the mod that changed it from the game's,
  the mod lower in the list where several did (the log names both). A file the lowest mod's copy leaves out is left
  out. A copy that cannot be read, or an archive that would be too large, leaves the lowest mod's whole copy served.

A mod's files are the ones under its `romfs` folder, at the path they have there:

```
mods/
  01-brighter-ui/romfs/UI/Some/File.bntx.zs      replaces the game's UI/Some/File.bntx.zs
  02-other/romfs/UI/Some/File.bntx.zs            lower in the list: this one is served
  03-patch/romfs/UI/Other.bntx.zs.lspatch         an asset patch of the game's UI/Other.bntx.zs (below)
```

The layers are built at each start, before the game opens its first file, and again while the game runs when a folder
mod's `romfs`, `patches` or content module changes ([hot reload](dev.md#files-content-and-patches)). The log says what
each mod's layer holds:

```
mods: local/tougher-octoroks: 0 RomFS files, 1 typed patches
mods: merged files: 3 served from modcache (0 written now), 2 ms
```

With no mod on, nothing is indexed and nothing is written: every file is the game's own.

## Pack members by their path

Many of the game's files live inside archives: an actor pack (`Pack/Actor/<Actor>.pack.zs`) holds the actor's parameter
files, and the same parameter file is often in many packs (one drop table is in about three hundred). Replacing the
whole pack to change one file inside it means shipping the game's other files, and two mods that change different files
of one pack would fight over the whole pack.

Ship the one file instead, in a folder named as the archive, at its path inside the archive:

```
mods/
  03-tougher-octorok/romfs/Pack/Actor/Enemy_Octorok.pack.zs/Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml
```

- The folder `romfs/<archive's path>/` is a folder whose name ends in `.zs`, named as the archive's file is in the RomFS.
  Use the archive's exact spelling for the member's path: names inside an archive are matched exactly, case included.
- The member goes into **every pack of the game's that carries a member of that path**, not only the one its folder
  names: the game loads a file by its path once, from whichever pack it reads first, so every copy has to agree.
- A member the named archive does not have is added to that archive alone. Its name must be printable ASCII with `/`
  between its parts. Other packs only have members they already carry replaced.
- The archive the member goes into is the one the layers serve: the game's own, a mod's whole copy of it, or the one
  archive made of several mods' copies. Each member keeps the alignment its archive gave it.
- Two mods that put the same member into one pack: the mod lower in the list wins it, in every pack. The log names
  both, and the Mods tab says the other's member is taken.
- A mod lower in the list that serves the whole pack and changes that member in it wins over a member file of a mod
  above it (last layer wins). A whole copy that leaves the member as the game has it does not. Where several mods' copies
  of the pack are made one, the copy that changed the member decides, not the lowest copy.
- A member file whose archive no mod and not the game has goes nowhere; the Mods tab says so.

**A mod that ships a whole pack** (a mod made for emulators, usually) gets the same: each file its pack changes from the
game's goes into the game's other packs that carry that file, so the mod works whichever of them the game reads first.
For example, adult and child Link share most of their behaviour files: a mod that ships `Player_Adult.pack.zs` with one
of those changed changes it for both.

- A file goes only into the packs whose copy in the unmodified game is the same as the one the mod changed. A file the
  mod adds, or leaves out, stays its own pack's.
- A mod's changed files go into a pack together or not at all, since they may need each other. They stay out of a pack
  that has its own copy of one of them or that a mod took one of them out of, and of one that lacks a file of the mod's
  pack or the game's packs that one of them now names (by its path or its name) and the game's copy does not: the game
  can stop loading for good at a file that is not there. Nor do they go where one of them lost to a mod lower in the
  list whose changes stay out for such a reason. The log says so. To have the changes in such a pack too, ship it whole
  as well, with every file they need.
- That includes the mod's own packs: one that still has the game's copy of the file gets the changed one.
- A pack a `romfs_ext/<path>.ips` patch is applied to gets no file from other packs, and what the patch changes stays
  in it.
- A mod with a pack that Longshot cannot read (see the end of this page) has none of its changes put into other packs,
  since what that pack changes is not known.
- Of two mods that change one such file, through whichever packs, member files or patches, the mod lower in the list
  wins it in all of those packs. When a whole pack's change loses, the log names both mods.
- A mod whose own packs change a file in different ways has them served as they are, and the log says so. No whole
  pack's change of that file by a mod above it in the list goes into other packs either. The game still keeps the copy
  it reads first.
- The log names the packs whose changes went into others. It says the first ten such lines, the changes that lost first,
  and how many more there are.

Longshot writes each changed pack on your PC, in `modcache/files/`, and serves it in the game's pack's place. The first
start after a change looks into the game's packs once to find which carry the members (a few seconds), and keeps what it
found in `modcache/members.txt`. A start with the same files makes nothing again.

## Asset patches

To change a game file that no typed patch covers (a texture, a model, a sound archive, a table of a format of its
own), **ship an asset patch, not the whole file**: `romfs/<game path>.lspatch`, a binary patch against the game's file:
the parts it finds in the game's file are copied from the player's copy, and the rest is stored (your changes, and
sometimes unchanged bytes around them, [the format](lspatch.md)). It is the recommended way to ship any changed game file:

- your mod carries your changes, not the game's file: what is unchanged is copied from the player's game (a few
  unchanged bytes beside an edit may be stored with it, [the format](lspatch.md));
- it is a diff of the **decompressed** file (a `.zs` file's content), so a small edit is a small patch;
- it names the game file it was made from by its SHA-256: after a game update that changed the file, it is not applied
  (the log names it, and [`mod asset status`](tools.md#asset) says so) rather than making a damaged file.

```
mods/
  04-red-tunic/romfs/Model/Link.bfres.zs.lspatch      patches the game's Model/Link.bfres.zs
```

Make one with [`Longshot.exe mod asset`](tools.md#asset): `mod asset extract Model/Link.bfres` writes the game's file,
decompressed, to `extracted-assets/Model/Link.bfres` in your mod's folder; edit it; `mod asset diff` writes the patch.
`extracted-assets/` is your game's data: a `.gitignore` of its own keeps it out of git whatever your mod's says, and it
is never packed or shipped. A mod that
already ships whole game files turns each into a patch with `mod asset to-patch <path>`.

How it is served:

- A patch applies onto **the game's own file**, never onto what a mod above it serves (the patch names the game file's
  hash, and another mod's copy is not it). The result is your mod's copy of the path, as if you shipped that file whole,
  written in `modcache/files/` once: last layer wins, an archive several mods change is made one of their copies (so an
  asset patch of a pack and another mod's whole pack merge member by member), and member files and typed patches go into
  it as into any file.
- Where your mod's [content module](content.md) makes a file at the path, a patch applies onto that file instead: an
  [alias](content.md#a-game-file-at-another-path-alias)'s copy of one of the player's game files, so a changed copy of a
  game file at a new path ships as its changes too. This holds whether or not the game has a file at the path: an
  alias whose `to` is a game path serves its copy there in the game's file's place, and the patch is of that copy.
  Make the patch against the file the alias copies (`from`, [how](content.md#a-game-file-at-another-path-alias)); its
  hash is checked against the copy as against a game file, so a game update that changes that file leaves the patch
  unapplied and the copy served as the game has it.
- A mod that ships both a file and its patch: the whole file is served (the log says so).
- Two mods that patch or replace one path: the mod lower in the list is served, and the log says which.
- The format is open: [the `.lspatch` format](lspatch.md), with test vectors, for other tools and loaders.

## Emulator mods: `romfslite` and `romfs_ext`

A mod in the emulators' layout (a folder with no `mod.toml`, or one [imported](tools.md#sources-and-the-store)) may
have the RomFS folders the emulators of yuzu's lineage read besides `romfs/`, and Longshot serves them as they do:

- **`romfslite/`** (Atmosphere 1.9.5's): a second folder of files, under the mod's `romfs/` (a path both have is
  served from `romfs/`).
- **`romfs_ext/<path>.ips`**: an IPS or IPS32 patch of the RomFS file at `<path>`, applied to **the file's bytes as
  stored**, so for a `.zs` file to its compressed frame. It patches the file the layers serve (a mod's copy, or the
  game's own). Of several mods' `.ips` for one path only the one of the mod lowest in the list applies, as an emulator
  applies one. As on the emulators, a record past the file's end refuses the whole patch, one that runs past it is cut
  there (a patch never grows a file), and a patch with no end marker is refused: the file is served as it was, and the
  log says so. The patched file is served whole, so several mods' copies of that path are not merged. Unlike on the emulators, a
  file larger than 256 MiB is not patched (the log says so).
- **`romfs_ext/<path>.stub`**: the file or folder at `<path>` is taken out of the RomFS (any mod's stub): the game's
  open of it finds nothing. A folder listing still names a removed game file.

An `.lspatch` in such a mod's `romfs/` or `romfslite/` is an asset patch, as in any mod. Prefer it to IPS for anything
new: an IPS patch works on compressed bytes and does not know which version of the file it was made for, so a game
update can turn it into a damaged file.

## Typed patches: changing keys, not whole files

Most balance and behaviour changes are a few values in a parameter file (`.bgyml`, `.byml`). Shipping the whole file
means shipping the game's file, and two mods that change different values of it fight over the whole file. A typed patch
names only the keys it changes, and Longshot applies it to your own copy of the file at the start.

Put patch files in a `patches` folder beside your mod's `romfs` folder, at any path, ending in `.json`:

```
mods/
  03-tougher-octorok/
    romfs/                                    (a mod is a folder with romfs, exefs or cheats: it may be empty)
    patches/Life/LifeParameters/Enemy_Octorok.json
```

```json
{
  "target": "Life/LifeParameters/Enemy_Octorok.game__life__LifeParameters.bgyml",
  "description": "Octoroks take three hits",
  "ops": [
    { "op": "set", "path": "MaxLife", "value": 12 },
    { "op": "set", "path": "Speed", "value": 1.5, "type": "float" },
    { "op": "add", "path": "Drops/-", "value": { "Name": "Rupee", "Count": 1 } },
    { "op": "remove", "path": "Unused" }
  ]
}
```

(`MaxLife` is the file's own key. The other three show the forms only: the file has no such keys, so the log would name
them as left out.)

- `target` is the file's path inside the RomFS, `/` between its parts (no leading `/`, no `.` or `..` part, no `\` or
  `:`). When it is a file of the RomFS (the game's own, or one a mod serves) that file is
  patched; otherwise it is a path inside the packs, and the member is patched in **every pack that carries it**, as a
  member file is.
- `ops` are applied in order. `path` names a value from the file's root, its parts between `/`: a key, an array's
  index (`-` its last item, so the ops after an `add` at `List/-` can name what it added as `List/-/...`), or a hash
  map's key as a number (`0x1A2B3C4D` or decimal). Inside a part, write `~1` for a `/` and `~0` for a `~`.
  - `set` changes the value at `path`. A number keeps the type the value has (an int stays an int, a float a float)
    and must fit it; `type` names another (`bool`, `int`, `uint`, `float`, `int64`, `uint64`, `double`, `string`,
    `null`). A container there, or a value that is an object or an array, is replaced whole by the value as `add` would
    make it: an object is a dictionary and an array an array, whatever was there (a hash map set to an object becomes a
    dictionary), unless `type` names another.
  - `add` puts a new value in: a new key of a dictionary or hash map, or into an array before the index (`-`: at its
    end). Without `type`, a whole number is an int, another number a float, an object a dictionary, an array an array.
  - An `add` may copy instead: `"from"` is the path, in the same file, of a value copied to the new place, in place of
    `value` and `type` (not with either): it is read as the file is when the op runs (after the ops before it), its
    BYML type kept. A path that is not in the file, or a copy that would make the file's containers deeper than 64 or
    all the copies of the patch more than 64 MiB, leaves the op out. With it, `"set"` (an object of paths inside the
    copy and their values, a [relative value](#deferred-ops-where-and-relative-values) allowed) changes the copy before
    it is put in, as a `rows` add that copies does: a path the copy has is set as `set` sets it (a number keeps its
    type, a container is replaced as above), and one it lacks is added as `add` adds it; a path ending in `-` adds to
    the end of that list (in a dictionary, `-` is a key like any other). A path the copy has whose set fails (a text
    into a list of floats) leaves the op out; it is not added beside what is there. So does a `"set"`, even `{}`, on a
    copy that is not a dictionary or array. The copy and its edits apply or fail as one op, and no op ever sees the
    copy unedited:

    ```json
    { "op": "add", "path": "Entries/-", "from": "Entries/0", "set": { "Name": "MyEntry", "Trans/1": { "$add": 2 } } }
    ```
  - `remove` takes the value at `path` out.
  - A `set`'s value `{ "$add": n }`, `{ "$mul": n }` or `{ "$atLeast": n }` changes the number there instead: plus or
    times `n`, or up to `n` when it is less ([relative values](#deferred-ops-where-and-relative-values)).
- Any other key is an error, except `description` and keys starting with `$`.
- An op that does not apply (its path is not in the file, its value does not fit) is left out, the others are applied,
  and the log and the Mods tab say so. A file that is not a patch file is named, with the line and what is wrong.

**Order and conflicts.** The patches of one file are applied in the order of the mods in the list, the mod lowest in the
list last, so its value wins. Two mods that change different keys of one file both apply. Two that set the same key to
different values are a **conflict** (a [relative value](#deferred-ops-where-and-relative-values) below another's write
applies on top of it, and is none): the log and both mods' lines on the Mods tab name it ("Both 01-life and
03-life-too set Octorok's Life: 03-life-too's is used"), with the value used in the end (when the lower mod's op does
not apply, the other's; when a mod lower still serves the whole file, that file's); move a mod in the list to choose. Two mods adding to the end of
one array are not a conflict: both are added. A mod lower in the list that ships the whole file (or the whole member,
or the whole pack with its own change of the member) wins over the patches of mods above it, as layers do.

The patched file is written on your PC by Longshot's own writer and kept in `modcache/files/`; the game's parser only
ever sees a well-formed file. Nothing of the game's file is in your mod: share the patch file freely.

### Rows, placements, texts, flags and rails

Five more kinds of patch file, for the files that are lists of things rather than one thing's keys. Each has its own key
in place of `ops` (one kind a file), and a script mod's [content module](content.md) writes these for you. A content
module can also give any patch file of this page as a call, [`patch`](content.md#typed-patches), which the content stage
writes as such a file of the mod.

**Rows of a table** (`"rows"`): the game's data tables (`RSDB/*.rstbl.byml.zs`) are arrays of rows, each named by its
key column (`__RowId`, or the one `"column"` names), kept in that column's order.

```json
{ "target": "RSDB/ActorInfo.Product.111.rstbl.byml.zs",
  "rows": [
    { "op": "add", "key": "Obj_M37444242_Rupee7", "from": "Obj_Rupee_Blue", "set": { "ModelVariationFmabFrame": 3.0 } },
    { "op": "set", "key": "Enemy_Octorok", "path": "CalcRadius", "value": 50.0 },
    { "op": "add", "key": "Enemy_Octorok", "path": "AnimationResources/-", "value": { "ModelProjectName": "Octorok_More" } },
    { "op": "remove", "key": "Obj_Unused" } ] }
```

`add` puts a new row in at its sorted place: the whole row (`"value"`), or a copy of the row of another key (`"from"`)
with the paths of `"set"` set where the row has them and added where not, as for keys (a set that fails, or one that
makes the row's containers deeper than 64 levels in the file, leaves the op out; a copied row's `ActorName`, when it
names the row copied, names the new row). An `add` with a `"path"` and a
`"value"` puts a value **inside** the row of `key`, as the keys' `add` does: a key the row lacks, or a place in one of
its lists (`List/0` before its first, `List/-` after its last), so two mods that each add to a list are both there.
`set` changes a path inside the row of `key` (a number keeps the value's type, as for keys), `remove` takes the row out.
A key the table has already does not add a row; a key it has not does not set, nor add inside.

**Placements in a map** (`"placements"`): a map's file (`Banc/<map>/<map>_<Child|Adult>_<Dynamic|Static>.bcett.byml.zs`)
lists its placed actors, each named by its 64-bit `Hash`, written as `"0x"` and up to 16 hex digits.

```json
{ "target": "Banc/KokiriForest/KokiriForest_Child_Dynamic.bcett.byml.zs",
  "placements": [
    { "op": "add", "hash": "0xb8d89c9c5eee78d8",
      "value": { "Gyaml": "Obj_Pot_A_01", "Translate": [-77, 117, -4], "Rotate": [0, 0.785, 0],
                 "Dynamic": { "Drop__DropActor": "Obj_Rupee_Red" } } },
    { "op": "set", "hash": "0x1234567890abcdef", "path": "Dynamic/Drop__DropActor", "value": "Obj_Rupee_Blue" } ] }
```

`add` appends the placement with its `Hash` and `Phive`/`Placement`/`ID` set to the hash (a hash the file has already
does not add), its `Translate`, `Rotate` (radians) and `Scale` numbers as floats and its `SRTHash` as a uint; `set`
changes a path inside the placement (a `Translate`, `Rotate` or `Scale` it lacks, left at the game's default, is made
first), `remove` takes it out. Choose a hash no other mod will: a content module's
placements get one made of the mod's id.

A `set` with `"rail"` in place of `path` and `value` makes the placement **follow a rail** of the same file (below):

```json
{ "op": "set", "hash": "0x1234567890abcdef", "rail": "0x9f3c2a1b4d5e6f70" }
```

Its `Rails` names that rail, in place of the rail of the same kind it named before (a walker follows one `Guide`) or
added when it named none, and its `MoveRadius` becomes the distance from where it is placed to the rail's farthest
place, unless it was larger already. A rail or a placement the file does not have does not apply. A content module's
[`patrol`](content.md#paths-and-patrols) writes these.

A `set` with `"link"` links the placement to **another placement** of the same file, as the game links a character to
the places its schedule goes to:

```json
{ "op": "set", "hash": "0x1234567890abcdef", "link": "0x0fedcba987654321" }
```

Its `Links` leads to that placement, in place of its link to a placement of the same actor (a character has one anchor
of each kind) or added when it has none, and its `MoveRadius` reaches it. A content module's
[`schedule`](content.md#a-schedule) writes these.

**Rails of a map** (`"rails"`): a map's static file also lists its rails, the lines its actors move along (a walker's
path, a moving platform's), each named by its 64-bit `Hash`.

```json
{ "target": "Banc/SomeVillage/SomeVillage_Adult_Static.bcett.byml.zs",
  "rails": [
    { "op": "add", "hash": "0x9f3c2a1b4d5e6f70",
      "value": { "Gyaml": "Guide", "Name": "Guide", "IsClosed": true, "Points": [
        { "Gyaml": "Guide", "Hash": "0x9f3c2a1b4d5e6f71", "Translate": [12, 40.2, -8],
          "Control0": [10, 40.2, -8], "Control1": [14, 40.2, -8], "PrevDistance": 9.1, "NextDistance": 8.2 },
        { "Gyaml": "Guide", "Hash": "0x9f3c2a1b4d5e6f72", "Translate": [20, 40.2, -8],
          "PrevDistance": 8.2, "NextDistance": 9.1 } ] } },
    { "op": "set", "hash": "0x1122334455667788", "path": "IsClosed", "value": false } ] }
```

`add` appends the rail with its `Hash` set to the hash (a hash the file has already does not add). The rail has
`Points`, 2 to 256, each with a `Hash` of its own (`"0x..."` or a whole number) and a `Translate`. The way from a
point to the next is a curve that leaves toward the point's `Control1` and arrives from the next point's `Control0`; a
point without them is a corner. `NextDistance` and `PrevDistance` are the length of the way to the next point and from
the one before. A point may have a `Rotate` and a `Dynamic` (a walker's wait there: `WaitFrame`, `WaitASKeyName`,
`IsAdjustPosAndDirToPoint`). The numbers are written as the game's types whatever the JSON says: a `Hash` a uint64, the
three-number lists, the distances and `WaitFrame` floats. `set` changes a path inside the rail, `remove` takes the rail out; a placement that
still names it is not changed. A content module's [`path`](content.md#paths-and-patrols) writes a `Guide` rail from
your points, handles and lengths made for you.

**Texts by label** (`"texts"`): a language's text archive (`Mals/<language>.Product.<n>.sarc.zs`) holds message files;
`"file"` names one, and its ops change labels.

```json
{ "target": "Mals/USen.Product.110.sarc.zs", "file": "ActorMsg/PouchContent.msbt",
  "texts": [ { "op": "set", "label": "Obj_Rupee_Blue_Name", "text": "Sky Rupee" },
             { "op": "remove", "label": "Obj_Unused_Name" } ] }
```

`set` gives the label its text (added when the file has none), `remove` takes the label out. A line break is `\n`; the
game's control tags are written between braces, so a brace of the text is written twice (`{{`, `}}`): a tag by its
numbers, `{tag:<group>.<type>:<hex>}`, as `read.text` with `{ tags: true }` gives the game's, and the named ones
(`{color:red}`...) once a build knows them ([control tags](content.md#control-tags)). An op whose text has an unknown
tag does not apply, and the log names the tag. `"create": true` makes the message file when the archive has none of
that name (a mod's own: [`messages`](content.md#new-message-files) writes these). `"replace": true` changes only the
labels the file has: a set of a label it lacks does not apply (the log names it) rather than adding one, as a
[game language](i18n.md#game-languages)'s texts are applied. One patch file is one language: a
content module writes one for every language the game has. Where no mod serves the archive, the patch applies to the one Longshot's build reworded for
the PC (the microphone hint), so that wording stays.

**Flags** (`"flags"`): the game's flag list (`GameData/GameDataList.Product.<n>.byml.zs`) keeps its flags in a list for
each kind, each named by the MurmurHash3 x86 32 of its name. Only `add`:

```json
{ "target": "GameData/GameDataList.Product.110.byml.zs",
  "flags": [ { "op": "add", "name": "M37444242.ChestOpened", "kind": "bool" },
             { "op": "add", "name": "M37444242.Mood", "kind": "enum", "values": ["Calm", "Angry"], "default": "Calm" } ] }
```

`kind` is `bool`, `int`, `uint`, `float`, `enum` or `string`, `default` its value at the start, `values` an enum's names,
`reset` the game's `ResetTypeValue` bits. The flag goes at the end of its kind's list and is **never saved** (its
`SaveFileIndex` is -1); a name whose hash the list has already does not add. A content module's
[`flag`](content.md#flags) writes these for you, with names no other mod has.

Kind `bool64` is the one saved yet: a placement's done flag (a chest opened, a heart taken), `"saved": true`, its `name`
the placement's 64-bit id as `"0x"` and 16 hex digits, no `default` or `values`:

```json
{ "op": "add", "name": "0x1a2b3c4d5e6f7081", "kind": "bool64", "saved": true }
```

It goes in at its sorted place in the list of such flags, which the game keeps sorted, so no offset of the save moves: a
save made with it loads without your mod (the key is skipped), and one made before it loads with it unset. A key the list
has already does not add. `"saved"` on any other kind is refused: such a flag would move the save's offsets. **Preview**:
not yet seen in a game run ([content.md](content.md#saved-flags)). A content module's `patch` with one needs the permission
`save.flags`; [`flag`](content.md#saved-flags) with `saved: true` writes one for your own placement.

Conflicts are as for keys: two mods adding one row's key, setting one path of one row, placement or rail, one label,
or adding one flag's name, to different values are named, the lower mod's used. Two mods giving one placement different
rails are one too; two links of one placement to different placements both apply.

### Deferred ops: `where` and relative values

A patch can say **which** rows, placements or rails it changes and **by how much**, rather than list them with the
values they should have. Longshot works them out at the start, on the player's own file as the mods above in the list
left it, so the patch follows the player's game and the other mods, and needs no script to read the game's data first.
One patch file raises every pot of a map by 60:

```json
{ "target": "Banc/KokiriForest/KokiriForest_Child_Dynamic.bcett.byml.zs",
  "placements": [
    { "op": "set", "where": { "actor": "Obj_Pot*" }, "path": "Translate/1", "value": { "$add": 60 } } ] }
```

**`where`**, in place of `key` (rows) or `hash` (placements, rails), on a `set` or a `remove` (an `add` names its own
key). Each field given must match; a `*` in a name stands for any run of characters:

| Kind | Name | `has` | Values |
|---|---|---|---|
| `placements` | `actor`: the actor (`Gyaml`), `"Obj_Pot*"` | a path inside its `Dynamic` | `params`: paths inside its `Dynamic` and their values |
| `rows` | `key`: the row's key, `"Enemy_*"` | a path inside the row | `fields`: paths inside the row and their values |
| `rails` | `gyaml`: the rail's `Gyaml`, `"Guide"` | a path inside the rail | `fields`: paths inside the rail and their values |

```json
{ "op": "set", "where": { "actor": "Obj_Pot*", "params": { "Drop__DropActor": "Obj_Rupee_Red" } },
  "path": "Dynamic/Drop__DropActor", "value": "Obj_Rupee_Blue" }
```

A value matches by its value (`2` matches a float 2.0), text by its text, an array item for item, an object by the keys
it gives. An int matches the whole number written exactly, however it is written: `9007199254740993.0` matches that
int64 only, never its neighbour a double rounds it to. The op applies to each match, in the file's order, as if it were
written out with that row's key or that placement's or rail's hash; the ops before it (of the same patch, and of the
mods above) are applied already, so it sees a placement an earlier op added. Only what such an op reaches can match: the
first row of a key, the first placement or rail of a hash (a placement of hash 0 too; a rail's is never 0). Each match
counts as one op toward the file's 10000: an op whose matches would take the file past that applies to none of them, and
the log says so. A `set` writes its value to each match, and the `where` ops of one file write at most 16 MiB in all (a
value's size: its strings' and keys' bytes, and 8 bytes a value inside it, times its matches; a relative value or a
`remove` writes nothing): an op past that applies to none of its matches either. A `where` that matches nothing is no
error, nor is one on a map without `Actors` or `Rails`: the log names it (`op 1's "where" matches nothing in <file>`).

**Relative values**: a `set`'s value `{ "$add": n }`, `{ "$mul": n }` or `{ "$atLeast": n }` (one of them, `n` a number)
changes the number at the path: plus `n`, times `n`, or `n` when it is less than `n` (a number that is enough already
stays, so of several mods' `$atLeast` the greatest holds, in any order; an int, or a float that cannot hold `n` itself,
is raised to the next number above `n`). It works in `ops`, `rows` (also in a copied row's `"set"`), `placements` and
`rails`. The number keeps its type: an int is rounded to the nearest (half away from zero) and clamped to its type's
range, a float stays a float; `type` is not given beside it. An int changed by a whole `n` is changed exactly, by the
`n` written (`{ "$add": -9007199254740993 }` takes 9007199254740993 to 0), past 2^53 too. A path the file lacks, a value
there that is not a number, or a float's result past its range (`$mul: 1e300`) does not apply, and the log names it;
one number of a placement's `Translate`, `Rotate` or `Scale` it lacks (`Scale/1`) is the exception: the change starts
from the game's default (`[1, 1, 1]` for `Scale`, else zeros), and the array is made, as a `set` of the whole makes
it, once the change applies.

**Conflicts** are read from what the ops do once a `where` is worked out: a `where` that sets a placement another mod sets
by its hash is a conflict as two hashes are. A match the op did not apply to (its path is not there, its value not a
number) wrote nothing, and is no conflict. A relative value applies on top of what the mods above wrote there: two mods'
`$add` on one path both apply (4, then `$add: 2`, then `$mul: 3`, makes 18), and a `$add` below a mod's `set` adds to its
value; neither is a conflict. A `set` below a relative value wins, and is named as a conflict.

### Event flows

The game's cutscenes and the scripted moments around them (a song played, a chest opened, a door's question) are **event
flows** (`Event/EventFlow/<name>.bfevfl.zs`): graphs of events, each an action of an actor, a switch on a query, a fork, a
call into another flow. A `"flow"` patch adds events to one and routes around the game's, and gives the game's events
new values for their params, by the flow's own event names, so the mod ships no part of the game's file:

```json
{ "target": "Event/EventFlow/Dm_SY_Ocarina.bfevfl.zs",
  "flow": [
    { "op": "action", "id": "Tune", "actor": "GameSystemActor", "action": "EventTriggerPlayAutoFixedTune",
      "params": { "IsLearningWarpMelodyDemo": false }, "next": "Event137" },
    { "op": "branch", "id": "TuneIfSung", "before": "Event171", "flag": ":Sung", "then": "Tune" } ] }
```

- **`action`** adds an action event: an `actor` and its `action`, by their names (the game's own, as its flows name
  them), its `params` (a bool, a whole number, another number or text each; none: no params), then `next` (an event;
  none: its branch ends there). An actor the flow does not have is added to it, bound as the game binds the actors of a
  scene it finds by name (`"actor": "Animal_Epona_Adult"` in a flow that never named her); an action an actor of the flow
  does not have is added to that actor's list, after the game's own. Nothing is added for an op that does not apply. The
  name must be one the game knows for that actor: an action the game has no code for does nothing, or stops the event.

  The game brings in a flow's actors as it loads the flow, before any of its events run, and loads with it every flow
  it calls: an actor you add to a song's flow is brought in as Link takes out the ocarina, whichever song he plays. By
  default the game makes the actor then if it is not in the scene, so it appears. `"create": false` beside `actor`
  leaves it out instead, and its events do nothing while it is not there (as Saria's Song does with Saria):

  ```json
  { "op": "action", "id": "Off", "actor": "Animal_Epona_Adult", "create": false, "action": "EventGoOffstageForUser",
    "params": { "IsWaitEnd": true } }
  ```

  It goes on the first op that names the actor. It is refused for an actor the flow has already that the game makes.

  `"instance"` beside `actor` names one actor by its own name in the scene, where several may be loaded: Link's own horse
  is the actor's name and `_Owned` (`"actor": "Animal_Epona_Adult", "instance": "Animal_Epona_Adult_Owned"`). Every op
  that means that one gives it. An op without it means the first actor of that name in the game's own flow, else the one
  a patch added without it.

  A mod that uses `create` or `instance` adds `"content.patch.flowActor"` to [`requires`](manifest.md#dependencies): an
  older Longshot refuses the whole patch, and so keeps the mod's last release that loads there. (nightly-1748 has the two
  keys and not yet the name.)
  A `GameDataName` param (the flag `EventTriggerSetGameDataBool` sets), and the `ChoiceExcludeGameData1` to `5` params
  (the flags `EventTriggerExcludeNextTalkChoice` hides the next question's answers by), may name a mod's content flag by
  its id, as a `branch` does (`":Said"`); without a `:` it is a game flag's name. A mod that names a content flag so
  adds `"content.patch.flowCalls"` to [`requires`](manifest.md#dependencies): an older Longshot takes the text as it is,
  and the event then names no flag. (A `branch`'s flag needs no such line.)
- **`branch`** checks a bool game flag before an event: whatever went to `before` goes to the check instead (the events
  before it, a switch's cases, a fork's branches, an entry point that started there), which goes on to `before` while the
  flag is clear and to `then` while it is set. (It is the game's own check, `EventQueryIsGameDataBool`, which answers 0
  for a set flag and 1 for a clear one: in a flow you read, a check's case 0 is the flag set.) A fork's join is never
  moved: the fork still waits on its own. Two checks before one event chain, the later one on the earlier one's clear
  side. A flow that never checks a flag gets the game's `GameDataActor` and its query added. The flag may be the game's
  own, by its name,
  or a mod's [content flag](content.md#flags) by its id, as the runtime takes your content: `":Sung"` is your mod's
  own, `"owner/name:Sung"` another mod's. The mod's script sets it, and the flow reads it as it gets there.
- **`params`** gives an `event` of the flow new values for params it has: an action's, a switch's query's, a subflow's
  (the values a call of another flow passes). `set` names 1 to 32 of them, as the event names them, each a value of the
  param's own type: a bool for a bool, a whole number of 32 bits for an int (`3`, not `3.0`), a number a 32-bit float
  holds for a float (any number in its range; a whole one past 16777216 only when the float holds it exactly, however
  it is written: `16777217`, `16777217.0` and `1.6777217e7` alike), text for text. A number the file cannot keep as
  written (a whole one past 64 bits, or past 2^53 where a double skips it, a nonzero one so small it reads as 0)
  refuses the patch file as it is read. The event's other params stay as they are. An event the flow does not have, a fork or a join (they have no
  params), a param the event does not have (the log lists the ones it has), a value of another type or one the param
  cannot hold, or a param that is none of those four (an argument of the flow, wide text, an array, an actor) is
  refused, the op whole. The event is named by its name in the flow alone (an `id` of this patch that is the same
  names this patch's own new event, not the flow's). It may be another mod's new event, by its name in the flow
  (`"owner/name.Tune"`), but not one of this patch's own (an `action` op gives its params itself), and a check an earlier patch's `branch` added
  keeps its flag: a `GameDataName` or `Index` set on it is refused, since the loop guard below counted on that flag.
  Two `params` ops of one event both apply, a later one's value of a param over an earlier one's. With made-up names:

  ```json
  { "op": "params", "event": "Event40", "set": { "ActorName": "Item_Made", "Count": 3 } }
  ```

  The event is written again pointing at its new values (the game's own stay in the file, unused by it). A flag's param
  may name a content flag by its id here too (`"set": { "GameDataName": ":Said" }`), as an `action`'s, and with the same
  `"content.patch.flowCalls"` in `requires`.
- **`switch`** is a new event where a query's answer picks the next event: `"actor"` and `"query"` as the flow names
  them, `"params"` the query's (as an action's), and `"cases"` the events the answers go to, answer 0 first (2 to 8).
  The game's two-way question is an `EventTalk` with `"ChoiceNumber": 2` and its answers `"ChoiceLabel1"` and
  `"ChoiceLabel2"` (the number N names the label `000N`, four digits, of the same message file), then a switch on
  `GameSystemActor`'s `EventQueryTalkChoice2` (`"cases"`: the first answer's event, then the second's). An actor or a
  query the flow does not have is added, as an `action`'s are, with `"instance"` and `"create"` as there. The game's
  bool queries answer 0 for yes: `PouchSystemActor`'s `EventQueryHasRuppe` (`"params": { "Value": 10 }`) goes to case 0
  when Link has 10 rupees, as the game's dive minigame asks.
- **`subflow`** is a new event that calls an entry point of a flow and, once it ends, goes on to `next` (none: its
  branch ends there): `"flowchart"` the flow's name (its own, or another's, as the game's subflows name them),
  `"entry"` its entry point, and `"params"` what that entry point reads (as an action's, and also an actor it binds,
  `{ "actor": "Npc_EventStarter" }`, with `"sub"` for an actor's sub name). The game's item-get scene in a talk is
  `Dm_SY_GetInEvent`'s `GetInEvent_NotTurn`, with `"Target": 3`, `"ASName": "Wait"`, the item's actor as
  `"ActorName"` (`"Obj_Rupee_Blue"`: 5 rupees, put in the purse), the NPC as `"NpcActorName": "Npc_EventStarter"`,
  `"NpcInstanceName": ""` and `"Npc_EventStarter": { "actor": "Npc_EventStarter" }`. The game starts a talk
  only when its event's row lists every flow the talk can reach, those the flows it calls call too
  (`RSDB/GameAnalyzedEventInfo.*`, its `SubFlowList`). Longshot adds the ones missing from the rows your flows and rows
  reach, so you need not list them; the log names each row it completes, and a call of a flow that does not exist.
- **`entry`** starts an entry point (`"entry": "Talk"`) at another event (`"to"`, an event of the flow or an op's
  `id`) from now on: no event is made, and what the entry point started at before is left for the events that go to it.
- **`actor`** gives the flow an actor its events can name, for the ops after it: `"actor"` its name (the game's, as its
  flows name it: `"ChallengeSystemActor"`, the quest log's), `"actions"` and `"queries"` the verbs its events call (at
  most 16 of each). The flow's own actor of that name gets the verbs it lacks; else a new actor is added, as an
  `action` adds one (an `action` or a `switch` adds what it names by itself: this op names them ahead). No event is
  made. An actor that is a character is cast as the flow starts: the game makes one where it finds none, so add a system
  actor, or give the op `"create": false` (`"instance"` works as an `action`'s too).
- Each op takes the keys named here and no other: a `subflow` with a `"create"`, say, is refused when the file is read.
- A mod that uses `switch`, `subflow`, `entry` or `actor` adds `"content.patch.flowCalls"` to
  [`requires`](manifest.md#dependencies), as with `"content.patch.flowActor"` above: an older Longshot refuses the whole
  patch file and still loads the mod, whose talk would then be the game's own, or none. A mod whose `action` or `params`
  op names a content flag by its id adds it too: an older Longshot writes that text into the flow as it is.
- An event is named by its name in the flow (`"Event171"`), by an `id` an op before it in the same patch gave, or by
  `"@<entry point>"`: where that entry point starts (`"@Talk"`, an NPC's talk, whatever its first event's name; after
  a check put before it, the check). Each op's
  `id` is the mod's own (a letter, then letters and digits, at most 24); its event's name in the flow is the mod's name,
  a `.` and the id, so two mods' ids never meet. The ops apply in order, so an op that names the id of an op after it
  (a `next` that points down the list) names none of the patch's events yet when it is applied: when the flow has no
  event of that name, it is left out, so put the op it names first. When the flow has one, the op goes to the flow's
  event, and moving the later op first would change that. `Longshot.exe mod check` warns of such an op
  ([tools](tools.md#check)).
- A `branch` may not route to itself: when `then`, followed by each event's `next` and by every case of a switch or subflow switch and a fork's
  branches (this patch's checks, an earlier patch's, the flow's own), comes to `before`, that link now goes to the check, and the event would loop forever (the game aborts). Such a check is refused, and the log names the event
  that goes back to `before`. The usual slip is an `action` whose `next` is the `before` of the branch that leads to it:
  give the action the event after `before` as its `next`, or put the check before another event. A check of a flag
  that one of the patch's checks read just before (no action between) takes only the case that flag's value takes. A check with too many routes to follow (over 65536 combinations of the
  flags its route reads) is refused too.
- An op that does not apply (an event the flow does not have, an id used twice, a text param over 65535 bytes, the
  longest a flow holds, a check that would route to itself, a param the event does not have or of another type, a
  number its param cannot hold, another patch's check's flag) is left out, the rest applied, and the log says why.
- A flow patch applies to an event flow alone, by the file's own header: one aimed at another file fails by itself, and
  that file's other patches still apply. A flow whose flowchart or events are not before its relocation table (a
  damaged file, or one in its place) takes no flow patch. The patches of one flow are applied in the order of the mods in the list, each on
  what the ones before it made. Their new events are never a conflict: each mod's events are its own. Two mods whose
  `params` ops set one param of one event to different values are: the log names it, and the later mod's value is used.
  Each mod's value is the last its patch files and ops set, as they apply.

**A flow of your own.** `"from"` beside `"target"` makes a new file: when neither the game nor a mod has the target, it
is made from the file `from` names (the player's copy, the game's own left as it is) and the patch applied to it. The
file is taken as every mod's patches leave it, whatever the two names' order. The new file is in its folder's listing,
and a content module lower in the list reads it as any other. It may be made from a new file in turn, up to 16 of them;
files that name each other are not made, and the log says so. When two mods make one target from different files, the
file of the mod higher in the list is used for both, and the log names them. A mod that uses `from` adds
`"content.patch.from"` to [`requires`](manifest.md#dependencies): an older Longshot refuses the whole patch file and
still loads the mod.

An NPC that talks through a flow of its own starts from a game talk whose only character is the one who started it
(`Npc_EventStarter`), so that no other character of the game is cast in, its `entry` op starting `Talk` at its own
events, and an EventSetting row (`RSDB/EventSetting.*`) naming the new flow (`Work/Event/EventFlow/<name>.evfc`).
`from` goes with every kind of patch but `texts` (whose `"create"` makes a message file).

```json
{ "target": "Event/EventFlow/Npc_M1a2b3c4d_Smith.bfevfl.zs", "from": "Event/EventFlow/Npc_Hylia_001_Adult.bfevfl.zs",
  "flow": [
    { "op": "action", "id": "Hello", "actor": "Npc_EventStarter", "action": "EventTalk", "params": { "...": "..." } },
    { "op": "entry", "id": "Start", "entry": "Talk", "to": "Hello" } ] }
```

To see a flow's events and their names, read your own copy of the file with any BFEVFL reader (the
[evfl](https://github.com/leoetlino/evfl) library prints them). The patched flow is written by Longshot's own writer,
keeping every byte of the game's file as it is and adding the new events (and an event's new params) after it
(`game/crates/content/src/evfl.rs` has how).

### Sound sets

Each of the game's actors plays its sounds through a **sound set** of the sound links
(`SLink2/slink2.Product.<n>.bslnk.zs`, an xlink2 database): for each thing that sets a sound off (an action, a
property's value, a sound it always plays) the set names the sound to play. A `"links"` patch gives a set another
set's sounds, its own kept for each of those the other has no sound for. Most mods give it with `changeActor`'s
[`sounds`](content.md#sounds-of-another-actor), which writes these patches itself; by hand it is two files, one for the
sound links and one for the sound lists (`Sound/ResourceListPack/BarslistPack.Product.<n>.byml.zs`, which say the
archives each set loads), each with the same op:

```json
{ "target": "SLink2/slink2.Product.111.bslnk.zs",
  "links": [ { "op": "fallback", "user": "Player_Adult", "use": "Enemy_MiddleBoss_DarkLink" } ] }
```

```json
{ "target": "Sound/ResourceListPack/BarslistPack.Product.111.byml.zs",
  "links": [ { "op": "fallback", "user": "Player_Adult", "use": "Enemy_MiddleBoss_DarkLink" } ] }
```

- **`fallback`** is the one op: `user` is the set changed, `use` the set whose sounds it plays, each a set's name (an
  actor's SLink component's `UserName`, most often the actor's own name), not the same. It may say which of `user`'s own
  sounds play beside `use`'s, as `changeActor`'s [`sounds`](content.md#sounds-of-another-actor) does: `own`, `"moves"`
  (the default), `"all"` or `"none"`; `voices`, `"own"` (the default) or `"theirs"`; `keep` and `drop`, lists of at most
  256 of its own sound names (`*` any run of characters), and `skip`, likewise of `use`'s sound names (`*` any run of
  characters); `map`, an object of at most 256 of its own sound names (`*` any run of characters), each with the name of
  `use`'s sound it plays in its place (no `*`). The sound lists' op reads them and changes nothing for them: the
  archives loaded are the same.
- **In the sound links**, `user`'s set is made again: every sound `use`'s set names, then its own as `own` says. By
  `"moves"`, its own for each moment `use` has no sound for: an action `use` has under any of its slots' names is
  `use`'s alone, and of an action of its own where one of its sounds is one `use` has (the same key), only that one, at
  `use`'s; its properties `use` lacks; its always-on sounds whose key `use` does not play always. By `"all"`, its own
  for each action (by slot and name), property and always-on sound `use` lacks by that name, though `use` may sound the
  same moment under another name. By `"none"`, none. Then every trigger of a `keep` name (into `use`'s action or
  property where `use` has it too) and none of a `drop` one. Its own sounds the triggers name are kept by their key
  where `use` has none of that key (one its own action plays straight out of a group `use` replaced too), and so are its
  other top-level sounds, which the game's code asks for by key (by `"none"`, only `keep` names; never a `drop` one),
  with its own parameters. A top-level sound of its own that a `map` entry takes (the first that does; not a `drop`
  name, nor a key `use` has) is written instead as a copy of `use`'s sound the entry names, under its own key, with
  copies of that sound's group members, so the game's code asking for it by key plays `use`'s sound, and so does a
  trigger of it written as `own` says (by `"none"`, of a `keep` name); an entry naming a sound `use` has not (or only a
  member of one of its groups) refuses the op whole. By `voices: "theirs"`, a voice line of its own (an asset whose
  `GroupName` ends in `Voice`, such as `PlayerVoice`, or a group all of whose members are), of a key `use` lacks,
  neither a `keep` name nor one a `map` entry takes, is not kept, and no trigger of its own plays it. A trigger of
  `use`'s whose sound is a `skip` name is not written, nor one of its own that would play such a sound of `use`'s; the
  sound stays in the set, for the game's code asking for it by key, and a `map` copy of it plays. When the only sounds
  `use` has in an action of its own are skipped or dropped, its own other sounds play there (`"moves"`). A trigger of
  its own that would play a sound of `use`'s (by its key, a `map` copy of it, or the same sound: a copy an earlier op's
  `map` made, or one the two sets share) where `use` plays that sound itself (its action of that name in any slot, its
  property of that name, always) is not written: no trigger plays a sound twice at once (the game's code asking for a
  sound by key plays it whatever else plays); its own two triggers of one sound in a moment stay, two moments. A sound
  kept whole keeps its group members, whatever `drop`, `voices` or `map` say of a member. An action or property left
  with no sound, and a slot left with no action, is not written: the game's file has none, and the game does not take
  one. The new set is written after the file's sets, and no other set moves or changes. What changes is the set, not one
  actor: every actor whose SLink names `user` plays the new set. A set the file has not, or a file of a format this does
  not read (other than the game's version 0x21 or 0x22), is refused, the op whole.
- **In the sound lists**, `user`'s set loads `use`'s archives and choice assets too: each of `use`'s lists' names it has
  not added at the end of its own list. A set with no line of its own gets one.
- **The links only where the lists applied**: an op applies to the sound links only where the game's sound lists
  (`Sound/ResourceListPack/BarslistPack.Product.<n>.byml.zs`, of the same game version `<n>` as the sound links; a copy
  elsewhere never counts), as they are served, hold its half (from any mod's patch of them), so a set never plays sounds
  of archives it does not load. Its half is what the used set loads at that point of the sound links: its lists in the
  game's file (or the copy a mod lower in the list ships whole), with the names the links ops applied before it gave it.
  So a mod lower in the list that gives the used set another set's sounds later asks nothing more of it, and one that
  did so earlier asks for that set's names too. A sound links op that no sound lists patch has, or whose lists' half is
  not used (a mod lower in the list serves the sound lists whole, the made lists cannot be written to the cache, or
  another mod's patch of the lists takes the names away again), is not applied, and the log says why. The sound lists
  count only as a file of their own, as the game has them: a links patch on sound lists put into a pack never lets the
  links op apply. The other way round, a lists op whose links half is not applied (refused, or a mod lower in the list
  serves the sound links whole) still makes the set load the other's archives: memory, never a silent sound.
- The patches of a file are applied in the order of the mods in the list, each on what the ones before it made: two
  mods' fallbacks of one set chain, the later mod's set first, and the later op's `own`, `voices`, `keep`, `drop` and
  `map` apply to all the set holds after the earlier op (its sounds included). They are never a conflict.
- A links patch applies to the sound links and the sound lists alone: one aimed at another file fails by itself, and
  that file's other patches still apply.

The new set is written by Longshot's own writer (`game/crates/content/src/xlink.rs` has how and the format it reads,
after [dt-12345/xlink2](https://github.com/dt-12345/xlink2) and
[shadowninja108/WoomLink](https://github.com/shadowninja108/WoomLink)).

## The merged-file cache

Everything Longshot makes from the game's files and the mods' (merged archives, packs with members put in, patched
files, the size table) stays on your PC, in the game folder's `modcache/`. It is never shipped. Each made file is named by the content of
what it was made of, so switching back to a set of mods you used before finds its files made already. Files no mod that
is on uses are removed, oldest first, at each start while `modcache/files/` holds more than about 1 GiB (the log says how
many). Deleting `modcache/` is always
safe: the next start makes what it needs again.

## The resource size table

The game sizes the memory it loads a file into from its entry in the resource size table
(`System/Resource/ResourceSizeTable.*.rsizetable.zs`). A file larger than the game's own needs a larger entry, and a file
the game does not have needs one of its own, or the game can wait at a loading screen for ever.

**Do not count on shipping a table.** Longshot computes the table from the final files at each start that needs it: the
game's entries, each served file's entry raised to fit its size, and each file inside a pack a mod serves
(`Pack/.../*.pack.zs`) the same way, against the game's copy of that pack. A member that grew is raised, one the game's
copy does not have gets an estimate, and the rest are left as they are. A table a mod ships is still read: its entries
are a floor (the larger entry wins), so an emulator mod made with its own table keeps working. A table for another
game version gives only the entries of its own mod's files.

A pack that cannot be read has its members left out of that comparison, and is named in the log: not an archive, or a
zstd frame that records no content size (some compressors write those) or names a dictionary the game has not. Its
members keep the entries they have. The pack file itself is still sized as any other file is. The same holds when the
game's copy of the pack is the one that cannot be read: the members are not estimated as if the game had no such pack.

The table is written to `modcache/rsizetable.zs` at each start that fits one, and served from there. It is never
shipped. Deleting `modcache/` is safe: the next start makes it again.
