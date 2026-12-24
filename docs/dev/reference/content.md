# Content

How `longshot/content` works inside the game: the content stage that runs a mod's content module once at the start,
the files made of its declarations, the RomFS layers that serve them, and `content.read`, the game's data as the mods
left it. What a mod sees is [Content](../../modding/content.md) in the modding docs; models, skins and
animations are [Assets](assets.md).

| What | Where |
|---|---|
| The stage's declarations, the names they gave, `content.read` | `game/crates/api/src/services/content.rs`; the stage run by `api::loader` |
| The plan: declarations checked, mod-owned names, the outputs | `game/crates/content/src/plan/` |
| Typed patches (rows, texts, placements, rails, flags) applied to the game's files | `game/crates/content/src/patch/` |
| The sound links (xlink2) and a sound set's fallback (`"links"` patches, `changeActor`'s `sounds`) | `game/crates/content/src/xlink.rs` |
| A path's curve: the rail made of a mod's points | `game/crates/content/src/plan/curve.rs` |
| The RomFS layers | `game/crates/content/src/layers.rs` |
| The reader of `content.read` | `game/crates/content/src/read.rs`, `game/crates/longshot-game/src/reader.rs` |
| The content module's sync reads: the ordered view, the read set | `game/crates/api/src/loader/view.rs`, `game/crates/api/src/services/served.rs` |
| The checks | `cargo test -p content`, `cargo test -p api`; `game/crates/content/vectors/content.json` holds the game side and the fake game (`mod-tools/lib/fake-content.js`) to the same outputs |

## The stage

A mod's content module runs once while the game starts, before the game opens its first file: the loader drives it at
`game_init` (`content_begin`, the module run in the `content` context, `content_end`, or `content_abort` when it fails).
Its calls declare what the mod adds into a `content::plan::Content`; the loader makes the outputs from it, and a later
start with the same files takes the plan from the cache instead of running the module (one whose module read the
game's data at the call: only while what it read is the same, [the ordered view](#the-ordered-view)). A plan's first
line says which Longshot and game build made it (`plan_stamp`: the version, the build id, the schema's hash): the first
start on another Longshot or game build runs the module again, and the new plan takes the old one's place. A module that
fails adds nothing, and the player is told: its row says why (`Row::content_note`), and the notice as play begins counts
it (`startup_failed`). Two development builds of one commit that differ only in `game/`'s Rust have the same stamp:
delete `modcache/content/plans/` to run the modules again. Every mod's declarations are
given to the runtime's services at the first acquire phase and kept for the session, so `items.grant("owner/name:id")`,
`actors.list` and the others resolve a mod's own names, and the declarations are features (`has()`) from then on.

**Mod-owned names.** A mod's word is `M` and 8 lower-case hex digits, the FNV-1a 32 of its id (`owner/name`), the same
at every start and on every PC. A new actor's or item's game name is `<category>_<word>_<id>`, the category being the
first part of the actor it copies (`Obj`, `Enemy`, `Npc`, `Item`..., `Mod` when it has none), at most 63 bytes.
An item copied from `Obj_` can opt into `lateName: true` for a `Zed` category. This keeps its row after `Pouch_`
rows in the sorted actor tables. The stage uses the same name in the pack, rows, texts and runtime lookup. A
model's name is `<word>_<id>`; a message file's `<folder>/<word>_<name>.msbt`; a flag's `<word>.<id>`; a placement's id
the FNV-1a 64 of `longshot content place`, the mod's id, the map's file and the id, each followed by a NUL. A
placement's SRTHash is not known: the FNV-1a 32 of its scale, rotation and position stands in.

**The outputs**, in the stage's folder (`modcache/content/<key>/`): typed patches (`patches/rows-<table>.json`,
`texts-<code>-<n>.json`, `place-<n>.json`, `change-<n>.json`, `rails-<n>.json` (these four
`<name>-<part>.json`, the part four digits, when one patch cannot hold a file's ops: `Parts`, `plan/outputs.rs`), `anchors-<n>.json`, `walk-<n>.json`,
`schedule-<n>.json`,
`flags.json`, `patch-<n>.json`, `pouch.json`, `sounds-links.json`, `sounds-lists.json`), each new or changed actor's pack spec (`packs/`), behaviour-tree changes (`trees/`), the mod's files copied or made on the player's
PC by a recipe (`skins/`, `romfs/`: `bntx:`, `bwav:`, `zs:`), the player's own game files an alias copies
(`romfs/<to>` from `game:<from>`, read whole and written again, a zstd frame for a `.zs`), and `plan.json` last: a folder
that has one is taken as made whole, so it is left out when a file of the mod's was changed while the outputs were made. Beside them, `used` is an empty file whose time says when a start last took the
folder (written before anything else), and `made.txt` names the files of `modcache/content/made/` its outputs are links
to: each file a recipe or an alias made, kept once by what it is made of (its recipe, its output's path, the mod's folder, and
the file's size and last write, with its bytes' hash where that time is before 1981 and so says nothing; the game's file
by its hash; a sound by the hash of the game's stream it replaces too, and its folder's key takes the game's build). A file
with such a time is read whole at every start. The next version of a mod that is a folder takes it as it is. A package or a mod of the store has another
folder for each version, so its files are made again. `made.txt` is written before the first link is made, naming all the folder
may take, and again when the folder is whole, naming those it took.

**The sweep** (`sweep_content`, `loader/stage.rs`), after the layers are published: of the folders this run has not served,
over all mods, the newest four stay, as do those made or used in the last two days and those another run of the game uses
or is still making. The others are removed, `plan.json` first, then the made files no folder left names. Runs tell each
other by locks: `modcache/content/locks/` holds an empty file for the last three digits of a folder's key, never removed.
A start shares its folder's lock before it looks for the plan and holds it until the game ends; the sweep removes a folder
only while it holds the lock alone, and a start that chooses the folder then waits and makes it again. Where the disk has
no locks, the sweep removes nothing; a start refused its lock marks the folder (`unlocked`), and no sweep removes one so
marked, as nothing says when that run ends.

**The layers.** Layer 0 is the game's own RomFS; each mod that is on is a layer above it, in the list's order, and a
path several layers have is served the last layer's copy whole, except an archive several mods ship (a `.zs` whose
game file is a SARC): that is served as one archive, each file inside it from the mod that changed it. A file made in
`modcache/` (a merged archive, the resource size table fitted to the served files) is served in the copies' place. The
table is published whole: a game open takes it with one short read lock, so it never waits for a rebuild and never
sees half of one.

## New flags in the game's list

A content module's `flag` adds an entry to the game's flag list for the session. A **saved** flag (`saved: true`) is a
`bool64` flag only: a `Bool64bitKey` entry whose key is the id of the mod's placement of its id. The list is sorted by
key and the save writes the keys set of that list, 8 bytes each, in the room the save keeps for every entry, so the
stage puts the new entry in at its sorted place (`apply_flag64` in `patch/apply.rs`) and no offset of the save moves. A
key of 0 is refused (the game takes it for no flag). A saved flag of another kind is refused, since it would move the
save's offsets. Declaring a saved flag needs `save.flags`. A name whose hash the list already has is not added, and the
log says so.

`has("content.flag.saved")` stays false until a game run has shown the cases below.

## Sound sets

An actor's sounds are a **sound set** (an xlink2 *user*) of the sound links, `SLink2/slink2.Product.<n>.bslnk.zs`,
named by its SLink component's `UserName`; the archives the set loads are its line of the sound lists,
`Sound/ResourceListPack/BarslistPack.Product.<n>.byml.zs` (`BarslistTable/<set>/Bars` and `ChoiceAsset`). A changed
actor's `sounds` gives it another actor's set with its own as the fallback: the stage reads both actors' sets from
their packs (`GameFiles::sound_set`, the SLink component's `UserName` through the ActorParam's parents) and writes one
`"links"` patch of each file, a `fallback` op an actor. The merge applies them to the player's own files at the start:

- **The sound links** (`xlink::fallback`, `merged_user`): the set is written again as a new user at the end of the users
  (before the condition table): every call of the set it uses, then its own top-level calls whose key that set has no
  top-level call of, with their children and every call in a kept container's range, and a call its own written trigger
  plays straight out of a container that set's call replaced, whose key that set lacks; that set's action slots and
  actions, then its own written ones, each trigger pointing at the call of its key (that set's where it has one); both
  sets' properties likewise; that set's always triggers, then its own written ones, pointed likewise; its own user
  parameters. Which of its own are written is the op's choice (`patch::OwnSounds`, the op's `own`, `keep` and `drop`,
  `changeActor`'s `sounds` object): by `Own::Moves` (the default) an action that set has under no slot's name, and in
  one of those, where a trigger written (not of a `skip` or `drop` name) plays a key that set has, only the triggers of
  such keys, since the game fires one moment of the actor under several slots and the two sets name it differently; by
  `Own::All` an action that set lacks by slot and name (both sets may sound one moment); by `Own::None` none; and by
  `Moves` and `All` a property that set lacks and an always trigger whose key that set does not play always. Then every
  trigger of a `keep` name (into that set's action or property of the same name where it has one) and none of a `drop`
  name (`patch::glob`, `*` any run); an own trigger whose call (a map copy counting as the call it copies) that set's
  actions of that name (any slot), property or always triggers play already is left out, its own repeats kept; by `None`
  its top-level calls are kept only for `keep` names, and a `drop` name's call is never kept. The op's `map` (own name
  pattern to a key of that set) writes an own top-level call it takes (the first entry; not dropped, of a key that set
  lacks) as a copy of that set's call of the key under its own key and CRC-32, a container's children copied after it
  level by level (each container's range its own run, as `User::read` wants), and its triggers written by the rule (or
  `keep`) point there; a target that set lacks refuses the op. A mapped call that a kept call's range holds stays its
  own (the key once in the user). A kept container keeps all its children and range whatever `drop`, `voices` or `map`
  say of a member. By `Voices::Theirs` an own voice line (`User::voiced`, read for that op alone: an asset whose
  `GroupName` asset parameter, found by name in the parameter definitions (`Db::voice`), is a name ending in `Voice`, or
  a container all of whose children are) of a key that set lacks, neither kept nor mapped, is neither kept nor written
  by a trigger. The op's `skip` (that set's key patterns) leaves out of the new user every trigger of that set whose
  call's key it takes, and every own trigger written at such a call of that set (`writes`, the own always triggers); the
  call itself stays. No action or property of no trigger, nor slot of no action, is written: the game's file has none,
  and one (an action `skip` emptied) took the game down. Every actor whose SLink names the set plays the new one. The
  user's offset names the new block and no other user moves, so only the header's size and the positions of the
  condition and name tables change; nothing a call names outside the user (asset parameters, conditions, property and
  enum indices into the shared tables) needs remapping. The format is read after
  [dt-12345/xlink2](https://github.com/dt-12345/xlink2) and
  [shadowninja108/WoomLink](https://github.com/shadowninja108/WoomLink); a file of another version, a container of a
  type it does not size (grid, jump), or a call that names one out of its range is refused, never read past.
- **The sound lists** (`apply_sound_list` in `patch/apply.rs`): the set's lists take the names of the other's it lacks,
  at their ends, so the game loads both sets' archives with it.
- **The links only where the lists applied**: the merge patches the sound lists' targets before the sound links'
  (`Step::patches`). Once the game's lists file (`Sound/ResourceListPack/BarslistPack.Product.<n>.byml.zs` exactly, the
  name the game loads, `is_sound_lists`; a copy elsewhere never counts) is made and served, it keeps the file before its
  patches, the file as served and the (set, used set) ops of its links patches, by the game version in its name
  (`Step::record_lists`, `SoundLists`, `product`): a lists file counts for the sound links of its own version alone.
  `xlink::apply` asks for each links op, in the links' own order, whether those lists hold its half
  (`SoundLists::holds`): the lists' patches have the op, and every name of the used set's lists, in the file before its
  patches with the links ops applied so far (`patch::sound_list_needs`, `apply_sound_list_op`), is in the set's list as
  served (`sound_list_holds`). An op the links refuse (for this, or because its sets cannot be merged) is left out of
  what the next ones are judged by. A lists member of a pack is never kept: it is put in later, by `Step::write_packs`,
  which can still fail. So a set never names sounds of archives it does not load. The other way is not held (a lists op
  whose links op is refused only loads archives nothing plays).

Two mods' fallbacks of one set chain, the later mod's set first, and are never a conflict. Swapping the SLink's
`UserName` instead gives the other set alone: a trigger it has no call for plays nothing. **Seen in a run** (Windows,
adult Hyrule Field, `HOS_FS_TRACE=1`): `Player_Adult` given `Enemy_MiddleBoss_DarkLink`'s set loads `Player.bars`,
`Player_Adult.bars`, `Enemy.bars`, `Enemy_MiddleBoss_DarkLink.bars` and Dark Link's choice assets, and Link's own
streams (`SE_Player_Adult_*` swimming and water, `Vo_PlAdult_*` voice) open as he swims, rolls and is hit. The same run
with the `UserName` swapped instead never loads `Player_Adult.bars` and opens none of them. The short sounds inside
the archives play from memory, so no file trace shows which set's sound played: that is for a listening run.

## Paths and patrols

`content.path`, `content.patrol` and `content.schedule` make what the game's own scheduled characters have, read from
the game's files:

**The rail.** A map's static file (`..._Static.bcett.byml.zs`) has a `Rails` array beside its `Actors`. A walker's rail
has `Gyaml` and `Name` `Guide`, its `Hash` (a uint64), `IsClosed` and `Points`; a point has `Gyaml` `Guide`, its own
`Hash` (a uint64), `Translate`, and where the rail curves `Control0` and `Control1`, `PrevDistance` and
`NextDistance` (floats; an open rail's first point has no `PrevDistance`, its last no `NextDistance`). A point may have
a `Rotate` and a `Dynamic` with a wait (`WaitFrame`, a float), an animation (`WaitASKeyName`) and
`IsAdjustPosAndDirToPoint` (true wherever the point has a `Rotate`, and only there): a path's point with `wait` is
written so, its seconds as 30 frames each. The game's waits are on corners and on rounded points, on closed and on open
rails alike; most are 60 to 900 frames. A point may also wait for a flag (`OnFlagName`, `OffFlagName`): not written.

**The curve.** The way from a point to the next is the cubic Bezier from the point by its `Control1` and the next
point's `Control0` (a point without them standing for its own handle): over the game's 1,296 Guide spans, that curve's
length measured in ten straight pieces is the stored `NextDistance` to a millimetre at the median. So
`plan/curve.rs` measures a way the same. The game's handles are 0.20 to 0.38 of their stretch (the quartiles; the
median 0.28) and follow the slope in three points of five: the stage's are a third, along the curve's direction in
all three axes. A path's direction at a point is its two stretches' directions, each weighed by the other's length.

**The reference.** A placement that follows a rail has `Rails`: a list of `{ Dst, Gyaml: "Reference", Name:
"Reference" }`, `Dst` the rail's hash (a uint64). It also has a `MoveRadius` (a float): on the game's placements that
only follow a rail it is the distance from the placement to the rail's farthest place, and larger where the placement's
`Links` lead further. The patch applier's `follow` (`patch/apply.rs`, a placements `set` with `"rail"`) writes both
from the document it is applied to: the reference in place of one to a rail of the same `Gyaml`, the radius the rail's
reach sampled 16 times a span, never smaller than it was. It is an op of its own because a placements `set` only
changes a key the placement has, and a number inside a list a patch adds takes its type from how the JSON wrote it (a
hash under 2^63 would be an int64).

**The schedule.** An NPC's AISchedule component is a file of its own in the RomFS
(`Component/AIScheduleParam/<name>...bgyml`), not a member of its pack; the actor's `AIScheduleRef` names it, through
its ActorParam's parents (`pack::reference`). Its `DefaultSchedule/ActionSchedule` is a list of actions, each with an
`ActionTimeDivision` and an `ActionType` (uints: the MurmurHash3 x86 32 of the game's name for each, `patch::flag_hash`)
and a `Setting`; `ConditionalSchedule` is a list of the same under a flag of the story's. The game's own
single-action wanderers are `{ ActionTimeDivision: Always, ActionType: Wander1, Setting }`, 29 of them: the action that
walks the Guide rail the placement names. The stage writes that action as a keys patch of the schedule file
(`patches/schedule-<n>.json`): the list set, the two names added with `"type": "uint"`, in `DefaultSchedule` and in each
entry of `ConditionalSchedule` alike (`ConditionalSchedule/<n>/ActionSchedule`). Each of those schedules has an
`EventEntry` of its own, the events of that state of the story: `OnPlayerTalk` is what the character says when
talked to. The stage first emptied `ConditionalSchedule`, which left the default's talk in every state, and in a
run in the adult village two of four characters then did not answer the talk button. The default's talk may not be
one that save's state can play (Npc_Hylia_007_Adult's default is a talk of its group, `..._C6_GT`, while its first
story schedule has a talk of its own, `..._C0_T`), so the stage changes the actions of every schedule and nothing else
of them. In the next run Npc_Hylia_007_Adult answered; two others still did not
([what a game run has to confirm](#what-a-game-run-has-to-confirm)). Each action's `Setting` starts from the game's
own in the same schedule (`GameSchedule::game_actions`, `plan::outputs::game_setting`): its first action of the same
kind (a walk from a `Wander<n>`, a place from an `Action<n>`), else its first. Most keys are the character's
(`EquipmentStateWhenWalk`/`Wait`: the 24 Hylian soldiers' 36 actions all have `Hold`, and without it a patrolling
soldier put his spear away; talk turns, emotion, balloons). Left out are those of the game's action itself
(`ACTION_KEYS`: its `MovingAS`/`MovingUpperAS`, arrival, chase, fly, sleep, and the `Gathering*`/`Rainy*` keys; its
posture too when the base is of another kind: 8 of the game's schedules start asleep). Each key is added with its
file's type (`"type"`: most are uints, hashes of names). When the game's has none, `IsTurnToTargetFromVeryClose:
false` and, for a walk, `WaitMovePostTalkTime: 0`, as most of the game's wanderers have; then `MovingAS: "Run"` for a
run (no `MovingAS` is the actor's own walk). A run needs the
actor's clip of it: the 15 game actors whose schedules ask for `Run` each have `Def_Move_Run` (people) or `Move_Run`
(animals) in an animation file their Animation component names (`AnimationResources[].ModelProjectName`,
`Model/<name>.anim.bfres.zs`), and of the Hylian bodies looked at (`ML`, `MN`, `MO`, `WN`, `WX`) only `MN` has it; one
without it stands still, as seen in a run with Npc_Hylia_005_Adult (an `MO` body). The stage asks `GameFiles::runs` and refuses a run for an actor without the clip
(`assets::anim_named`, `plan::RUN_CLIPS`). The stage reads the
player's schedule file first (`GameFiles::schedule_of`) to set what is there and add what is not, and the map's file to
refuse a placement that is not there or is another actor's.

**A day of several actions.** The game's schedules of one action are `Always`; its days of two are a `Noon` and a
`Night` action with a start hour each; its days of more (up to twelve) are `Free` actions, each with `StartTime` and
often `StartTime_Minutes` (uints). `content.schedule` writes one action as `Always` and several as `Free` with both
times. An action that goes to a place is `Action1` to `Action9` (the hashes of those names); the character's placement
has a link (`Links`: `{ Dst, Src, Gyaml: "Reference", Name: "Reference" }`, `Src` its own hash) to a placement of the
actor `AnchorAction<n>`, which is only a place and a rotation. Its `Setting` has `ArrivalAS` (what it does there) and
`IsAlignmentWaitPosition` (it takes the anchor's rotation). The stage adds each place as such an anchor
(`patches/anchors-<n>.json`, its id [`anchor_hash`]) and links the placement to it with a placements `set` with
`"link"`: the applier's `link` replaces the link to a placement of the same actor (the game's character has an anchor
of that number already) and makes `MoveRadius` reach it.

**A mod's own actor.** A copy's ActorParam inherits the `AIScheduleRef` of the actor it copies, a file of the RomFS
both would share. The pack builder (`pack::make`) takes a component file the pack does not hold from the RomFS
(`read("romfs:<path>")`), changes it and puts the copy in the new actor's pack under its name, so a routine of a mod's
actor is a `component AIScheduleRef` line of its pack spec with the same ops, and the game's actor's file is left. A
mod's own placement is added by `place-<n>.json` before the walk's patch applies; the stage does not look for it in
the game's file.

**The order.** One mod's patches of one file apply in their files' names' order: `anchors-<n>.json`, `place-<n>.json`
and `rails-<n>.json` (the places, placements and rails added) before `walk-<n>.json` (the placement that follows and
is linked).

**Deferred ops.** A rows, placements or rails op with `where` names no key of its own: `patch::apply` resolves it when
the merge applies the file's patches, on the document as the ops before it (the layers above) left it, each match an op
keyed as if written out and counted toward `patch::OPS`. So the merge reads the conflicts after the apply, from each
patch so resolved (`Applied::resolved`, the matches that applied); `patch::conflicts` leaves an unresolved `where` op
out. `apply::matches` keeps only each match's key and hash, at most one past the ops left, and the matches are applied
by one op keyed in turn, its value (`PatchOp::raw`, an `Arc`) shared, so a large value times many matches is never
copied. It matches what a keyed op reaches (the first of a key or hash), and a map without `Actors` or `Rails` has
nothing to match. A `where` that matches nothing is logged, not counted as a failure. A relative value (`$add`, `$mul`, `$atLeast`)
is applied by `patch::Relative::change`, which `changeActor`'s components share (`pack.rs`): an integer by a whole
number in checked `i128` arithmetic, exact past 2^53 and clamped to the integer type's bounds, else through a double
and rounded once (`f64::round`); a float's result that is not finite refused. The operand (`patch::Operand`) and a
`where`'s numbers keep the whole number their text is exactly (`value::Num::whole`, read from the text, as a double
rounds past 2^53), so a `where` compares an integer exactly (`apply::same`) and `$add` changes it by the number written.

A path's points are kept at least 0.65 apart: the village tests of the hand-written rails found a walker stalling
between points closer than its reach of one.

## Reading the merged data

`content.read` answers from the game's data as the RomFS serves it, every mod's layer included. A call checks its names
and queues the read (at most 64 wait, all mods together); a reader thread reads through `longshot-game`'s
`ContentReader` and settles the Promise at a later frame.

- **Rows**: `RSDB/<table>.Product.<n>.rstbl.byml.zs`, the highest `<n>` the RomFS has. The rows are indexed once by
  their `__RowId`, sorted in byte order, so a lookup is a binary search.
- **Texts**: `Mals/<code>.Product.<n>.sarc.zs`, the archive of the language asked, else the game's own. An actor's name
  is the label `<actor>_Name` in the pouch's, the enemies' or the people's message file, else that of the actor its
  ActorInfo row names for its name (`ActorName`, read alone in the row: `Table::row_string`, so a row too large to read
  whole still names it); a map's name is its label in `LocationMsg/Location.msbt` with `_MQ`, `_Alternative`, `_Child`,
  `_Adult` taken off, else the label of its `Banc/` folder.
- **Components**: the actor's pack (`Pack/Actor/<actor>.pack.zs`), the component resolved and made a document.
- **Placements**: the map's `Dynamic` and `Static` files. A map's answer is made in parts and settles in parts; the
  reader waits while more than 8 MiB wait to be handed to the mods, and stops a read whose Promise was let go. The
  content stage's `placementsSync` makes one answer instead (`served::placements`), at most
  `content::read::PLACEMENTS_JSON` (8 MiB) as JSON, past it `LimitError`. Every other answer is one value, which the
  service parses as a value (`Json::parse`: at most 256 KiB), so each reader keeps it within that (a row, a
  component, a map page); the fake game's reader sends placements in parts too, so a test's whole map passes as the
  game's does.
- **Map frames** (`mapFrame`): the map screen's two lists, `Game/MapMenuInfo/MapMenuInfo.game__ui__MapMenuInfo.bgyml`
  (each place's maps, `BancName`, and their pictures, `TextureName`) and
  `Game/MapCaptureInfo/MapCaptureInfo.game__MapCaptureInfo.bgyml` (the top-down capture of each place, entry for entry:
  `CameraPos` the picture's middle, `Height` what it shows along Z (an area's) or across X (a dungeon's)), both served
  as they are (not compressed), and the
  picture (`UI/CustomTex/Map/Field/<picture>.bntx.zs`): its size from its BRTI, the part of it the map is drawn on from
  its pixels (`content::read::drawn_part`, decoded by the renderer's decoder if it takes them at once, else all of it).
  The picture lies over the world as a top-down view, +Z down it and +X to its right (seen in the game: Castle Town,
  Kakariko, the Lost Woods, Jabu-Jabu's Belly). A dungeon's capture (`IsDungeon`) names the stem of its
  pictures (`UI/CustomTex/Map/Dungeon/<stem>_<floor>_Back`, `_Main`, `_State00_Main`, `_Lv1_Main`..., and `<stem>_All`):
  its floors are those the game serves a picture of, probed from 9F down to B9 (`content::read::dungeon_floors`), and
  its size and drawn part the whole dungeon's picture's (`<stem>_All`), else its first floor's. Its floors' heights,
  places and rooms are the dungeons' maps file's, `Banc/BancBasedResource/MapParam.byml.zs` (decompressed at each
  call: some 116 KiB, under 0.2 ms; `content::read::floor_params`): by map name, `MinFloor` the lowest floor's
  number (0 is 1F, -1 B1), `Floor` the floors from it up, each with `TransY` (where it starts in height) and the lists
  of what its map shows on it (`TBox`, `CollectSign`, `Door`..., each item's `InstanceID` a placement's id), and
  `Room` each room's `Floor` numbers (a placement's room is its `DefaultDungeonRoomIndex`). Its lists place a few
  chests and Gold Skulltulas (five, in four dungeons) a floor lower than their height, so the lists come first.
  A Master Quest map (`<map>_MQ`) that no place of the menu names has its normal quest's map's place, picture and
  capture (`content::read::map_menu`, `master_quest_base`), and its floors are read from the maps file that has its
  page (Master Quest's, below).
- **Map pages** (`mapParam`): one page of the maps file, `Banc/BancBasedResource/MapParam.byml.zs`, decompressed at
  each call (`content::read::map_param_in`; some 120 KiB); a page that file lacks from Master Quest's,
  `AoC1/Banc/BancBasedResource/MapParam.byml.zs` (`MAP_PARAM_MQ_FILE`: the same file with Master Quest's dungeons'
  pages, `<map>_MQ`, beside the normal quest's; `served::map_param_file` picks the file, and the answer's `file` names
  it). `mapPages` lists both files' pages (`content::read::map_page_names`: the root's keys whose value is a
  dictionary and that are a page's name, the normal quest's first, a name the second repeats listed once), each with
  its file, place and capture (`served::map_pages`, `content::read::map_pages_json`); its log line counts each file's
  pages and names those with no capture. The file's root is a dictionary of pages by map; the read
  gives a fixed set of its keys, each of one type (`content::read`'s `PAGE_VALUES`, `PAGE_LISTS`, `FLOOR_LISTS`,
  `ROOM`, `ROOM_LISTS` and the entries' fields), every key the game's two files have, by their own names so a path
  read is a typed patch's path; a key of another type is left out, and a list's item that is no dictionary is `null`,
  so indices stay the file's. Beside them: the map screen's place and capture of the page's map (`map_frame`), and
  its dungeon: its map's game parameters
  (`Banc/GameBancParam/<map>.game__banc__GameBancParam.bgyml`, through `$parent` up to four deep) name a DungeonParam
  (`Scene/Component/DungeonParam/<param>.game__scene__DungeonParam.bgyml`), whose `TargetGameData` is the murmur3 of the
  dungeon's name (`DungeonInfo.<name>`: its map, compass and boss key), the param's name or that name without `_Child` or
  `_Adult` (`GerudoFortress`); `IsFieldData` marks an area's. A page is at most 256 KiB as JSON (the largest, the Spirit
  Temple's, some 18 KiB), written a value at a time into the capped JSON, and its read, the root's lookup with it,
  takes no more than 4 Mi steps (`MAP_STEPS`: first a byte of the key table each, every key's end looked for once;
  then an entry or an item looked at, a byte of a key compared, never a key's whole; a list's items may all point at
  one big entry), past it `MapPageTooLong`; a list, an entry, a value or a key
  outside the file, or a key of the key table without its end, is `DocBroken`.

The bytes may come from a mod, so nothing in them is trusted: every offset is checked, containers nest to a fixed depth
and a value's JSON is capped. A file read once (a table, a language's texts) is kept for the session.

Which files a row, a map's placements and a map page read, and how their answers are made of them, is
`api::services::served`, over a `Served` (a file, whether one is served, `Banc/`'s folders): the game's reader serves
the layers, the content stage's [ordered view](#the-ordered-view) its own.

## The ordered view

The content module's sync reads (`read.placementsSync`, `rowSync`, `mapParamSync`, `mapPagesSync`) read at the call, on the thread the
stage runs on, through the `StageReader` the stage gives the running module (`Services::content_reads`). In the game it
is `api::loader::view::StageView`: the game's files as the merge would serve them if only the mods above the module in
the list were on.

- **The layers above.** The rows before the module's that load, each as `build_layers` reads it: its content stage's
  outputs (`romfs/`, `patches/`) and its own `romfslite/`, `romfs/` and `patches/`. The module's own layer and the
  later ones are never in it, so a module never reads what it declared, and no order between modules is needed beyond
  the list's: the stage already runs them in it.
- **A file of the view.** The top whole copy among the layers above (a layer's `romfs/` over its `romfslite/` over its
  stage's `romfs/`, each path in any case; an asset patch where the layer's own folders have no whole copy, applied to
  the file its stage made at the path when there is one, an alias's copy, else to the game's own file, and passed over
  when it does not apply, the stage's file then served as it is), else the game's own; then the typed patches of it of that layer and
  those after it, by layer and then by path, through the merge's applier (`content::merge::apply_patches`, what
  `apply_quiet` applies with). A copy lower in the list wins over the patches above it, as in the merge. Made at the
  read of a path; the last `view::RECENT` made are kept (not every file of the run: a module reading every map would
  hold them all), and a table is indexed once and kept for the module's run. A copy that cannot be read serves nothing,
  as in the merge (`patch_file`: its patches are not applied, the layers serve the copy). Not in the view: `romfs_ext/`
  (IPS patches and stubs), and member files, archives several mods ship whole, what a whole pack changes in other packs
  and new packs, which change archives the sync reads do not read; and the event rows' completion (`content::evrows`,
  the merge's last step: the flows a talk can reach, added to its `SubFlowList`), so `rowSync` of `GameAnalyzedEventInfo`
  gives the list as the mods above wrote it. `Banc/`'s folders and `RSDB/`'s tables are the game's
  and those the layers above add, found by `served::banc_folders` and `served::table_files` over the reader's
  `Served::folder`, as the game's reader finds them over the served layers (a new table a mod adds is read by both). A
  file is there where the merge serves one: a whole copy, the game's own file (an asset patch alone makes none, and
  one that does not apply leaves the game's), or a new file a typed patch makes from another (its `from`), made of that
  file as the view serves it and listed in its folder (but an event flow, which no sync read reads); a path whose asset
  patch serves nothing is noted itself, so a repaired patch reads otherwise.
- **The read set.** Every file the view serves, and the `Banc/` and `RSDB/` listings, is noted with the hash of its
  inputs (`StageView::identity`): the game's build (`Rom::game_build`, the main module's build id: a game update that
  keeps a file's size still reads otherwise), each layer copy's and asset patch's mod, path, size and last write (its
  bytes when the last write is not known), the game file's size, and each patch of it with its mod, path and text (a file
  made from another: that file's inputs too); a folder by the build and its listing (each entry's name and kind). A file
  looked for and not there (a map's file in each `Banc/` folder until it is found) is noted by its folder's listing, once a folder, so a module reading many maps notes some hundred folders, not each map
  in each. The plan's key holds the `content.read` grant beside those its declarations need.
  After the module ran, the stage keeps them in its plan (`content::plan::Content::reads`, `"reads": [{ target, view
  }]`, the hash as 16 hex digits; at most `content::plan::READS`, past which no plan is kept). Before a kept plan with
  reads is taken, each is hashed again over the layers above now (`StageView::changed`): one that differs runs the
  module again, and the log names it. That reads no game file (but those a new file in a noted listing is made from):
  sizes, listings and the small patch files' texts. The patch folders are read once a staging pass (`view::PassPatches`, the start's stage or hot reload's), each indexed by
  its patches' targets as it is read (`content::patch::head_of`, the target and `from` alone): a module's view
  reads only the folders new to the pass (the outputs of a module staged in it, then shared with every module below it), and a patch
  is parsed only when a file it changes is made, once a pass; a kept plan's check parses none.
- **Hot reload.** `Loader::hot_layers` runs the stage again from the first changed mod down, in the list's order: each
  changed mod's and every content module's below it, so each reads the outputs of those above it as staged anew. A
  plan whose reads all hash the same is kept, a check of sizes, listings and patch texts. The rebuild then holds back
  the paths the size table has no room for. When it holds any (or fails) and modules were staged anew, none of their
  stage is published (`Inputs::edit`, `Rebuild::Staged`): the content stage as the reload found it (`hot::Staged`:
  each staged module's `content_out`, and the whole `content_kept`; the runtime's services get declarations only
  once published) is put back, nothing of the rebuild is published, no file either (a file that fits may be one a
  module below read; a loose `romfs/` copy is served by its path, so one edited in place is read anew at the game's
  next open all the same, as for any held path), and the modules wait in `Loader::content_waits`: the restart is offered (`Loader::changed`),
  and the next reload stages them again from the first of them. Which module read or made what is not traced: any
  held path holds all of it, so the declarations agree with what the layers serve from `modcache/` (merged
  patch files and content outputs); a loose copy edited in place is the exception above. A mod switched on or off while the game runs is checked
  against the read sets of the modules below it (`Loader::read_below`: each read's hash over the game with that mod's
  layer alone and with none): one that changes a read waits for the next start (`Wait::Reads`; switched off, the
  layers stay as they are). A module past `content::plan::READS` keeps no read set (`Content::reads_over`): it counts
  as having read every file for a switch above it. No module runs for a switch.
- **Checks.** `api::loader::tests` holds the view of every layer to the merged file, a reader below a changed mod run
  again, hot reload's order with two changed mods and a reader between, a reload that holds a path publishing
  none of its content stage (a reader that fails on the held file included), a reload that holds nothing publishing
  it live and staging the waiting modules again, a switch that changes a read waiting, a switch above a reader past
  the read limit waiting, a pass parsing only the patches a read needs, a plan kept while nothing it read changed nor the `content.read` grant nor the
  game's build, a many-maps read noting each folder once, an asset patch that serves nothing not hiding a map, a pass
  reading each patch file once, and a newer or new table of a mod above read (the new one by the game's reader too,
  `longshot-game::reader`'s tests); `script::content` the permission; the fake game
  (`modtool::testing_game`) the `ContextError` in the entry and the answers from `game.contentData`
  (`api::services::host::ReaderStage`).

## What a game run has to confirm

Built from reading the game's files; the feature tests are its only runs in the game. A first run should confirm:

- An alias's copy served at its new path, and changed there. **Seen in a run** (Windows, 2026-12-15): a map's files
  aliased under a new map's name (92 aliases), its placement and parameter files changed by typed patches of the new
  paths and its collision and volume stats files by asset patches of them (made against the aliased game files); the
  new map, entered by an exit pointed at it, loaded and played with the changes (its added collision solid).

- A new item and a new actor copied from the game's appear and behave as the copied one; a changed game actor takes its
  changes. **Seen in a run** (Windows, adult Hyrule Field): `Player_Adult` changed to Dark Link's model (`modelOf`, and
  its ModelInfo and ActorInfo row set by `components` and `rows`) is drawn with it and runs with Link's animations.
- A changed actor's `sounds`: **seen in a run** (Windows, adult Hyrule Field, [sound sets](#sound-sets)): both sets'
  archives load and the actor's own streams play where the other set has none. Still to hear, by ear: the other set's
  short sounds (steps, rolls, swings) played from its archive.
- An item of a mod in a pause menu slot shows its icon.
- A placement of a mod's appears in its map, and a changed placement takes its change.
- A placement with `bakeable` is lit by a mod-made bake entry of its id. **Seen in a run** (Windows, 2026-12-23, child
  Kokiri Forest): of four pillars with an entry each, two in the Static file and two in the Dynamic one, those with the
  flag showed their light map and those without it did not, and with the flags swapped so did the light; a fifth, with
  the flag and no entry, stayed dark. The light maps took the place of the textures the map's `Bake/Scene` file already
  names (each of the game's `Bake/Scene` files names one set of textures); ones added to its list were not loaded.
- New texts show, with the named control tags (`color`, `icon`, `page`) drawn as the game draws its own.
- A replaced music stream plays, and loops where it is set to.
- A saved flag is kept through a save and a load, an older save loads with it unset, and a save made with it loads
  with the mod off.
- A patrol: **seen in a run** (Windows, the adult village): the game's placed character walks to a closed path and
  around it, on a slope and round bends.
- Talking to a walker. **Seen in a run** with the story schedules kept: Npc_Hylia_007_Adult, who had not answered
  before, stops and talks. Npc_Hylia_052_Adult and Npc_Hylia_003_Adult did not answer while on their paths: for
  Npc_Hylia_003_Adult the talk's camera starts and lets go before the first line, and its other placement in the
  village, which follows no path, answers. Not yet known: whether those two answer at that spot on the game's own
  routine in the same save, and whether the walk is what ends the talk.
- A path's stops: the walker waits the seconds given (30 frames a second is read from the game's values, not measured),
  plays the animation and turns the way given; an open path is walked to its end and back.
- A schedule: the character changes action at each start, walks to a place by itself and stands there as given; whether
  the village's clock moves, and what a `Free` day does before its first start.
- A mod's own actor and placement: the copy patrols by the schedule in its pack while the game's actor keeps its own.
