# Settings: what the player chooses

A mod declares its settings in `mod.toml`, and the game draws them in the mod's page of the Mods tab, with the menu's
own rows: the player changes them there (or in the launcher, with the game closed), and the mod reads them with
`longshot/settings`. There is no settings file to write and no menu to draw; a mod that wants a page of its own mounts a
`SettingsPage` ([Surfaces](ui.md#surfaces-mount)) and the Mods tab shows it under the declared ones (`<SettingRow id>` puts
a declared setting on it as its standard row); one that wants a page
for testing mounts a `DebugPage` ([A debug page](ui.md#a-debug-page)), which the Mods tab opens from its Debug line.

The example is [rupee-alarm](examples/rupee-alarm). The rules here are the game's manifest reader's,
which the launcher keeps too (the fake game uses the game's own):
`game/crates/api/vectors/manifest.json` holds all three to the same cases.

## Declaring them

```toml
[[settings]]
id = "enabled"
type = "toggle"
label = "Alarm"
default = true
help = "Writes to the log when ..."

[[settings]]
id = "threshold"
type = "slider"
label = "Amount"
min = 0
max = 500
step = 10
default = 200
unit = "rupees"

[[settings]]
id = "style"
type = "choice"
label = "Tell me"
options = ["Once", "Every 30 seconds"]

[[settings]]
id = "tries"
type = "number"
label = "Tries"
min = 1
default = 3

[[settings]]
id = "note"
type = "text"
label = "Message"
default = "Spend some rupees!"
maxLength = 60

[[settings]]
id = "token"
type = "text"
label = "Room key"
secret = true
scope = "global"

[[settings]]
id = "badge"
type = "color"
label = "Badge color"
default = "#e0b040"

[[settings]]
id = "mute"
type = "keybind"
label = "Mute"
default = { key = "F7", pad = "Minus" }
scope = "global"
```

At most 512 settings. Every setting has:

| Field | Required | What it is |
|---|---|---|
| `id` | yes | A lower-case letter, then letters, digits and `_` (and `-` with a `store`), at most 64; unique in the mod. What `get` and `set` take, and with `store = "options"` its key in the player's `settings.toml`, under the mod's id |
| `type` | yes | `toggle`, `choice`, `slider`, `number`, `text`, `keybind` or `color` |
| `label` | yes | Its row's name, one line of 1 to 128 bytes, no line break or other control character; in the Mods tab, in the player's language from the mod's `strings/` ([In the player's language](#in-the-players-language)) |
| `help` | no | What the help box says when its row is selected, up to 1024 bytes; it may have [line breaks](manifest.md#line-breaks) (a blank line between paragraphs); in the Mods tab, translated as `label` is |
| `scope` | no | Where its value is kept: `global`, `profile` (the default) or `save` ([Scopes](#scopes)) |
| `store` | no | In place of `scope`: `"options"`, kept in the profile's `settings.toml` under its id, as Longshot's own settings are ([The options file](#the-options-file)); `"run"`, kept for the run alone (its default at every start) |
| `restart` | no | `true`: it applies at the next start, and its row says so (the mod still reads the new value at once) |
| `default` | no | Its value until the player changes it (each type's below) |
| `place` | no | Its row in the Insert menu, beside Longshot's own ([Rows in the Insert menu](#rows-in-the-insert-menu)): `{"tab": "gameplay", "before": "bug_report", "order": 500}` (`tab` required, a tab's or page's id; `section` a heading's id, the tab's untitled top when not given; one of `after` and `before`, the key of a row or link on that tab, which puts the row next to it whatever its `section`; `order` a whole number, lower first among the rows at the same anchor or section end, 0 when not given). Without one it is on the mod's page of the Mods tab alone |
| `presetExempt` | no | `true`: the Quality presets leave its row alone |
| `shownIf` | no | Its row shows only while this setting is on (not `0` or `false`): one of the mod's own by its id, or another mod's as `"<mod id>:<setting id>"` (`"system/crt:crt_filter"`). When that setting has a row of its own, this one also shows only while that row does: a row behind a hidden row is hidden too (Fast-forward toggle, behind Fast-forward trigger, behind Enable cheats) |
| `lockedBy` | no | Its row locked while another setting is on (not `0` or `false`): `{ setting = <a setting, as shownIf names one>, why = <text>, value = <a value of this setting> }`. While locked the Insert menu shows the row greyed out with `why` (which may have [line breaks](manifest.md#line-breaks)) under its help and with `value` (its own without one), and takes no change of the player's; the value kept is left as it is, and the mod itself still sets it. Without `why`, or with a `value` this setting does not take, the manifest is refused ([Locked by another setting](#locked-by-another-setting)) |
| `presetValues` | no | Its value under options of a preset setting: `{ setting = <a choice of the mod's own, by its id>, values = { <option's label> = <a value of this setting>, ... } }`. A suggestion: when the player chooses one of those options the row is filled in with that value, and stays the player's to change; the preset's row then says "<option> (changed)" while a row differs. A preset that is no choice of the mod, a label that is none of its options, a preset kept elsewhere than this setting, or a value this setting does not take is refused, as is `presetValues` on a `readOnly` setting ([Set by a preset](#set-by-a-preset)) |
| `options` | choice | (choice) a list of labels, or of tables `{ label, hint, value, needs, hidden }` (Longshot's own area mods only: `value`, `needs`, `hidden`). A table carries its own line of help (`hint`), the value it stands for in the file and the snapshot (every option gives one, whole numbers one after another from any first, in any list order: the list's order is the order the Insert menu shows), the capability it needs of this PC (`needs`) and `hidden` (shown, never picked). `hints`, `choiceNeeds`, `notPickable`, `shownOrder` and `first` go in the tables, and are refused beside them. `default` names an option by its `value` |
| `hints` | no | (choice, options as labels) a line of help an option, shown under its row in the Insert menu: as many as `options` (an empty one for none); each may have [line breaks](manifest.md#line-breaks). [`setHints`](#setting-the-hints) changes them while the mod runs |
| `defaultText` | no | (slider, number) its row's text at its default, over the number: `"100% (original)"` |
| `displayScale` | no | (slider, number) its row shows the value times this, with as many decimals as it has (at most 4): `0.1` with `unit = "x"` shows a multiplier kept in tenths, `10`, as `1.0x`. The value kept, read and set stays the unscaled one |
| `group` | no | The tab a launcher shows its row in, on the mod's settings page, and its section on the mod's page in the Mods tab, translated as `label` is: one line of 1 to 64 characters (`"World"`). In the Mods tab the rows of no group come first, under Settings; the first section is open and the others shut until opened; and a label that starts with its group's name and a colon (`"Lights: spacing"`) leaves that out there. Rows keep their declared order within a tab, and the tabs the order of their first rows ([A launcher's layout](#a-launchers-layout)) |
| `developer` | no | `true`: a developer's or a test's row, which a launcher shows only when the player asks for those rows (not `hidden`, the built-in area mods' own field: a setting with no row) |
| `experimental` | no | `true`: not yet well tested; a launcher's row carries a badge saying so |
| `heading` | no | A small heading inside its tab on a launcher's page, one line of 1 to 64 characters (`"Doors"`), drawn before the first of a run of rows with it |
| `readOnly` | no | `true`: the mod writes it (`settings.set`) and the player only reads it: a launcher shows its value to copy, the Mods tab's row is greyed out, and the player's changes are refused (`mod settings` too). Not with `place` |
| `renamedFrom` | no | Its old id, or a list of them (newest first), after a rename: a value saved under an old id, and none under its id, is read as this setting's, then saved under its id |
| `legacyId` | no | (Longshot's own system mods only, until input movies name settings by key) its old option number, which an input movie recorded before holds |
| `abi`, `needs`, `choiceNeeds`, `choicesFrom`, `codec`, `first`, `shownIn`, `verb`, `confirm`, `closesMenu`, `stopsAtEnds`, `wraps`, `commitOnRelease` | no | (Longshot's own area mods only: [The engine's settings](#the-engines-settings)) a player's mod that gives one is refused |

and the fields of its type (a field of another type is refused, so a typo does not go unnoticed; fields the reader does
not know are kept for later versions):

| Type | Its value | Its fields | Default when none |
|---|---|---|---|
| `toggle` | `true` or `false` | | `false` |
| `choice` | the index of an option, `0` to `options.length - 1` | `options`: 1 to 1024 labels, none twice | `0` |
| `slider` | a number from `min` to `max`, on a step from `min` | `min`, `max` (both required, `min` < `max`), `step` (> 0, default 1, at most 10000 steps), `unit` | `min` |
| `number` | a number, within `min` and `max` when given, on a step from `min` (or 0) when `step` is given | `min`, `max`, `step`, `unit` (up to 16 bytes) | `min`, or `0` |
| `text` | a string of at most `maxLength` bytes, no control character (no line break) | `maxLength` (1 to 4096, default 256), `secret` | `""` |
| `keybind` | `{ key, pad }`: a key's name and a controller button's name, each or both `null` | a default may be just a key's name, `"F6"`; `pad` beside it, a controller chord for its [action](input.md) while the value has no button (`"L+R"`) | `{ key: null, pad: null }` |
| `color` | `"#rrggbb"` (kept in lower case) | | `"#ffffff"` |

A default must be one of its setting's values, or the manifest is refused and the mod stays off, saying which setting.

### The options file

A setting with `store = "options"` is kept in the profile's settings file, `settings.toml`, under the mod's id as a
key of its own, `<id> = <value>`, read and written as Longshot's own settings are
([the settings file](../dev/reference/profiles.md#the-settings-file)): the player's file keeps it across updates, and
a value already there is its value. Its id is the key, so it may hold a `-`, and it never changes once players have
it. A key belongs to one mod: a mod
whose options key another mod's setting holds, or one of Longshot's own rows, does not start, and the Mods tab says
why. Omit `scope` for an options setting.

### Settings in a mod pack

A [mod pack](mod-packs.md) has its own settings. Longshot looks up each setting by **mod id and setting id**.
The game and the builder's `mod settings` command use this order, stopping at the first valid value.

1. The player's choice in this pack, in the setting's usual store.
2. The installed pack release's `release/settings.toml`, if present.
3. The Quality preset, for rows it controls.
4. The mod's declared default.

For example, a pack author could supply these starting values for two settings declared by `me/compass`.

```toml
["me/compass"]
show_distance = true
scale = 1.25
```

If the player sets `scale` to `1.5`, updating the pack keeps `1.5`. **Reset** removes the player's choice and
uses the current release's scale. Settings the player never changed follow new presets immediately. Longshot
checks each preset against the installed mod's declaration. A missing or out-of-range value falls through to the
mod default. A release cannot supply a secret.

The pack's `settings/settings.toml` holds the player's `store = "options"` overrides. Scoped settings stay in
the pack's [storage](storage.md#on-the-disk). A run-only value still lasts one run. The parent profile keeps
Longshot's own `["system/…"]` tables and `[lines]`, including controls and graphics. The pack cannot set those
tables through presets. The parent's other mods keep their settings for the next time the player starts that
profile without a pack.

**Reset to pack** clears the pack's options and the settings stored in each scope, including each slot's
settings. The game saves and the mods' other stored data stay in place.

### Rows in the Insert menu

A setting with a `place` is also a row of the Insert menu, in that tab and section, beside Longshot's own, with its
`label`, `help`, `hints` and `defaultText`; `shownIf` hides it while another setting is off, `lockedBy` locks it while
another is on, and `presetExempt` keeps the Quality presets off it. The player's change there is the same change as in the Mods tab: kept where the setting is
kept, and told to the mod by `changed` (by `"player"`). The row goes when the mod stops. Longshot's own built-in mods
declare their rows the same way (their keys are in `game/crates/api/tests/settings_keys.rs`).

Where in the tab the row goes, by its `place` (Longshot's own rows go by the same rule):

- with `after` or `before`: next to that row or link, in its section (several at one anchor by their `order`, then as
  declared);
- else at the end of its `section`, or of the tab's untitled top (before its first heading) when it names none, by its
  `order` among the rows there, then as declared; a `section` the tab has not puts it at the tab's end;
- an anchor that is not on the tab, or anchors that go round in a loop, count as none.

A section can have its own page. For example, a row placed in the Debug tab's `developer` section appears on the Developer page.

The ids of Longshot's tabs, pages and headings are in the menu mod's `game/mods/menu/src/layout.ts`, its rows' in its
system mods' `game/mods/<name>/mod.toml`.

### The engine's settings

The renderer's and the host's settings (the Graphics tab's, the Audio tab's, the controls', the menu's own, the Debug
tab's) are declared the same way, by Longshot's own **area mods**: `system/graphics`, `system/audio`,
`system/controls`, `system/interface`, `system/gameplay` and `system/developer` (`game/mods/<area>`, Rust system mods
with no code). The game owns their values as it owns every mod's; the renderer and the host read them as a typed
snapshot, `LsSettings` (`game/settings_abi.h`, made by `cargo run -p schema-gen` from these files). Their keys are the
lines players' files hold (`game/crates/api/tests/settings_keys.rs`'s FROZEN). Their own fields:

| Field | |
|---|---|
| `abi` | the native sides that read it, `"renderer"` and `"host"`: each puts the setting's field in the snapshot |
| `needs` | a capability of this PC (what the renderer reports, `game/settings_caps.h`) its row needs to be shown: `"dlss"`, `"reflex"`, `"intel"`... |
| `choiceNeeds` | (choice) a capability per option, `""` always offered: an option this PC cannot run is not listed, unless it is the value (a saved one: shown by its name, its line saying why) |
| `choicesFrom` | (choice) the list its choices go on with after its `options`: `"outputSizes"`, `"monitors"`, `"gpus"`, `"audioOutputs"`, `"reshadePresets"`... |
| `codec` | how its line is written when not as its number: `"size"` (`output_res=3840x2160`), `"device"`, `"monitor"`, `"mic"`, `"gpu"` (by the device's id line), `"aspect"`, `"view"` (no line: a view of another setting), `"language"` (`game_language=<code>`, the player's choice of the game's language: the value its place in the game's languages plus one, 0 none chosen), `"outputText"` (a text view of `output_res`: the size typed, checked, written as `output_res=WxH`), `"preset"` (the ReShade preset by its id, `reshade_preset=off`, `user` or `<mod id>:<preset>`: the value its place among the presets installed), `"theme"` (the Menu theme: a built-in one's number, a [mod's theme](themes.md) as `menu_theme=<mod id>:<theme id>`, the value its place in the themes there are), `"resolution"` (Render resolution: canonical twelfth `0` or `4..=12` in memory, serialized as legacy disk integer `1..=9` in `settings.toml` while accepting both `0..=9` and `"auto"` / `"33%"`..`"100%"` on read; external mods reading `settings.get` / `settings.readChanged` and the control bridge always see legacy resolution IDs `0` = Auto/Dynamic and `1..=9` = fixed scales, while native `native_get` returns the fixed choice index and falls back to `default` (67%) under Dynamic; implies canonical offset `4` in memory and must omit `first` in `mod.toml` so raw manifest readers do not shift its legacy `0..=9` control-bridge IDs), `"upscaler"` (Upscaler: canonical dense engine `0..=7` in memory, coupled with `resolution` at external load/save, mod API, and control bridge boundaries so legacy `0..=10` IDs including `2`/`5`/`8` Native AA and Native AA TOML names round-trip losslessly) |
| `first` | (choice, options as labels) the first option's value in the file and the snapshot (Menu size's `1`, Frame rate cap's `-1`); with option tables, the lowest `value` |
| `presets` | (slider) named values of its scale, `{ label, value, hint }` each: the Insert menu shows the row as a choice of them and Custom, with the slider itself under it while the value is none of them. One setting, one key: the value is the number (Stick dead zone's `24`, `5`, ... or any percent) |
| `legacyChoice` | (slider) the choice it was, `{ id, options = [{ label, value }] }`: its id before, and each of its options as its label and the value it meant. A value saved under that id, and none under this one, is read as that option's value, once (the options file's index, the settings file's name) |
| `shownIn` | `shownIf`'s values that show the row, when not every one but `0` (the HDR tone mapper's `[2]`) |
| `verb`, `confirm` | (button) its prompt's word, and the question asked before it acts |
| `closesMenu` | (button) its press closes the Insert menu first, so a window it opens shows over the game |
| `stopsAtEnds`, `wraps`, `commitOnRelease` | how its arrows and its slider move |

One type is theirs alone, `"binding"`: a control of the Controls page (`system/controls`' `bind_<name>`, one for each
of the host's controls). Its value is its Toggle column, `true` or `false` (on: a press holds the button until the next
press), kept as the line `toggle_<name>=1` or `0`; `pad = true` says the control takes gamepad inputs, `toggle = true`
that it has the Toggle column (one without is always `false`). Its inputs are the host's own lines, `pad_<name>=` and
`key_<name>=` (`host/nn_hid.c`), which the file keeps as they are. It names no `codec`.

The game owns these settings and the file (#2434). The Insert menu's system mod (`system/menu`) lays them out: its tabs,
pages, headings and links are its own (`game/mods/menu/src/layout.ts`), and each row goes where its `place` says
([Rows in the Insert menu](#rows-in-the-insert-menu)).

### Setting the hints

`settings.setHints(id, hints)` puts a choice's hints (shown in the Insert menu, the Mods tab and a `<SettingRow>`), a
text an option, in place of its declaration's until it is set
again; `null` puts the declaration's back, and the next start shows the declaration's. For a row whose meaning changes
with what the game does: the CRT filter's says the filter is bypassed while the game presents its own HDR.

```ts
settings.setHints("crt_filter", gfx.renderer().nativeHdr ? BYPASSED : null);
```

### Locked by another setting

A setting's `lockedBy` locks its row while another setting is on, as Longshot's Pause in background does to Mute in
background (on) and Controller in background (off):

```toml
[[settings]]
id = "mute_in_background"
type = "toggle"
label = "Mute in background"
lockedBy = { setting = "system/gameplay:pause_in_background", value = true, why = "On while Pause in background (Gameplay tab) is on." }
```

While `system/gameplay`'s `pause_in_background` is on, the row is greyed out, shows On and says why under its help, and
the player cannot change it, in the Insert menu, the Mods tab and a `<SettingRow>` of the mod's own; once it is off the row shows its own value again. Nothing is written: the value kept stays
the player's, and what reads the setting holds it to the other one itself. A lock the mod sets while it runs
(`setLocked`, below) wins over this one's reason.

### Set by a preset

A mod with a preset setting (Custom, Beginner, Standard) that sets many of its other settings says, on each row it
sets, the value under each preset. A preset is a suggestion, not a lock: choosing it fills its values in, and every
row stays the player's to change, so a launcher needs no second table of the presets:

```toml
[[settings]]
id = "preset"
type = "choice"
label = "Preset"
options = ["Custom", "Beginner", "Standard"]

[[settings]]
id = "door_of_time"
type = "choice"
label = "Door of Time"
options = ["Closed", "Open"]
presetValues = { setting = "preset", values = { Beginner = 1, Standard = 0 } }
```

When the player chooses Beginner (in the Mods tab, the Insert menu or a launcher's `mod settings --set`), Door of
Time is set to Open, as if the player had set it, and the mod hears `settings.changed` for it (`by` `player`).
Choosing Beginner again puts its values back. A row the player then changes keeps the change, and the preset's row
says "Beginner (changed)" (`presetChanged` in `mod settings`) while any row it fills in differs from Beginner's value.
An option no row names (Custom) is the player's own: leaving it for a preset first remembers the rows' values, and
choosing it again puts them back, so Custom's choices are never lost. When they cannot be remembered or put back (the
mod's settings store is full, or was written by a newer version), the option is not chosen and nothing changes. Custom's values are kept beside the rows, in the same
file, so they are written together or not at all. Choosing a preset while another is on also remembers the value of a row that has none remembered, so an update may add
`presetValues` to rows the player already set, and a renamed row (`renamedFrom`) keeps its own. A row with
nothing set is remembered as that: it comes back at its default of then, a mod update's or a mod pack's. A row locked at the time (`lockedBy`, `setLocked`) is filled in under its lock,
whose value shows until it ends. The mod's own `settings.set` of the preset fills nothing in (a mod setting its preset
itself sets the rows it wants), nor does a `<SettingRow>`, whose change is the mod's `set`; Custom's values are
remembered then too, as they are when it is set. A mod that sets Custom itself puts nothing back: the rows as they are
then are Custom's. A mod with no script fills in all the same: the values are its
manifest's. A reset of every setting in `mod settings` resets the preset first, then each row, and forgets Custom's
values.

A preset and the rows it sets are kept in the same place: all `global`, all `profile`, all `save`, all for the run
(`store = "run"`) or all in the options file (`store = "options"`). Otherwise another profile or save, or one file
written without the other, would show the preset chosen over rows that are not its own, so such a manifest is refused.
So is one whose preset has `presetValues` of its own: a preset set by another would change without the player choosing
it. A `readOnly` row takes no `presetValues`: a preset is the player's change, and such a row takes none.

A label names an option as `options` writes it, before any translation. The preset is one of the mod's own choices. A
Longshot older than `presetValues` ignores it (nothing is filled in there; a mod that applies its presets itself still
works); a mod that needs it names `settings.get.presetValues` in its `requires`, which keeps it off such a Longshot. It is not the Quality presets (`presetExempt`), the engine's own.

### Locking a row

`settings.setLocked(id, why)` locks a setting's row: the Insert menu (and the Mods tab, and a `<SettingRow>`) still
shows it, greyed, but the player cannot
change it, and `why` is shown under its help so they know what unlocks it. `null` unlocks it; the mod's stop does too,
and the next start shows it unlocked. The mod itself can still set the value. For a row that means nothing until the
game is in some state: the simulated turf's area rows, which have no area to tune on the title screen.

```ts
settings.setLocked("turf_fade_start", area ? null : "Visit an area with simulated turf to tune it.");
```

A native (Rust) system mod does the same with `cx.settings().set_locked(key, why)`.

**Keys** are named as the menu names them: `A` to `Z`, `0` to `9`, `F1` to `F24`, `Num0` to `Num9`, and `Space`,
`Enter`, `Tab`, `Backspace`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Left`, `Up`, `Right`, `Down`, `Shift`,
`Ctrl`, `Alt`, `CapsLock`, `LShift`, `RShift`, `LCtrl`, `RCtrl`, `LAlt`, `RAlt`, `Num*`, `Num+`, `Num-`, `Num.`, `Num/`,
`; = , - . / ` [ \ ] '`, the mouse's buttons `MouseLeft`, `MouseRight`, `MouseMiddle`, `Mouse4`, `Mouse5`, and the
wheel's notches `WheelUp`, `WheelDown` (one table, the `key-names` crate). A wheel's notch is never held, only pressed:
an action bound to one that is not held fires `pressed` then `released` in the same frame, a notch a press (several
the same way between two frames are one), and only while the game has the input (in play; a menu's wheel is the
menu's). The game's own controls, the engine's keys and Open debug page read keys held or from the menu's queue and
refuse a wheel name. A `Keybind` listening takes the next key or mouse button
pressed (Shift, Ctrl, Alt and Caps Lock too), and with `wheel` (a mod's keybind's, in the Mods tab and on the Bindings
page) a notch of the wheel; Esc or Back stops it, Delete clears it (its value `""`: no key). **Buttons**: The controller's own buttons, whatever the player bound the game's controls to: `l`, `r`, `zl`, `zr`, `plus`, `minus`, `ls` and `rs` (the sticks' presses), `dpadUp`, `dpadDown`, `dpadLeft`, `dpadRight`, `home`, the back paddles `gl`, `gr`, `gl2`, `gr2`, and `touchpad` (a DualShock 4's or DualSense's click); `a`, `b`, `x` and `y` are the buttons the game's A, B, X and Y are on, as the Layout preset puts them (the
`binds::chord` crate module, one reader); `Up`, `Down`, `Left`, `Right`, `LStick` and `RStick` are read as the D-pad's and
the sticks' presses too. The game does not act on a keybind by itself: the mod reads it, or turns it into an action
with `input.action(id)` of `longshot/input`, which is held while its key or its buttons are down ([Input](input.md)).

**Secrets**: a `text` with `secret: true` is shown as stars, and the game never writes its value to the log. It is still
kept in the mod's settings file on this PC, as any setting is: a password is better not kept at all.

## Reading and changing them

```ts
import settings, { changed } from "longshot/settings";
import { update } from "longshot/game";
import player from "longshot/player";
import log from "longshot/log";

update.on(() => {
  const rupees = player.state()?.rupees ?? 0;
  if (settings.get("enabled") && rupees >= settings.get("threshold")) log.info(settings.get("note"));
});

changed.on("threshold", ({ by }) => {     // by: "player", "mod" or "save"
  log.debug(`the amount is ${settings.get("threshold")} now (by ${by})`);
});

settings.set("badge", "#40a0e0"); // the mod changes one
settings.set("note", null);       // null puts back its default
```

- `get(id)` is its value now: the default while nothing is stored, and the default too when what is stored is not one
  of its values any more (a new version of the mod changed the setting's range) or was written by a newer version of the
  mod. An id `mod.toml` does not declare is `UnknownNameError`.
- `set(id, value)` keeps it at once (on the disk in the background, as [storage](storage.md) is), shows it in the
  Mods tab, and tells `changed`. A value that is not one of the setting's is `ArgumentError`, never clamped.
  `NewerDataError` when a newer version of the mod wrote the scope's settings, `QuotaError` past the scope's quota.
- `changed` fires once for each setting that changed since its last firing, after `update` and the items' events
  (order 12 of the [acquire phase](scripting.md#when-your-code-runs-phases-and-threads)): the player's changes the
  frame after they make them, the mod's own the same frame when it set them before then. `by` says who: `player`
  (the Mods tab, or the launcher), `mod` (`set`, or a SettingsPage's `useSetting`), `save` (a setting of scope `save`
  took a loaded save's value, or the game went back to the title screen).
  `get` gives the new value at once, so that frame's `update` has already read it when `changed` fires: what `update`
  works out from a setting is best kept with the value it was worked out for (rupee-alarm keeps the amount it told the
  player about), not reset from `changed`, or `update` acts on the new value twice.
- `changed.on("threshold", fn)` hears one setting, `changed.on(["text_speed", "text_size"], fn)` a few, and
  `changed.on(fn)` them all. Each id is one `mod.toml` declares: another is `UnknownNameError` when the mod subscribes,
  so a typo is said at once, not by a listener that never runs. `changed` tells only the mod's own settings.

Settings need no permission: they are the mod's own.

### Another mod's setting: `reads`

A mod may read, never change, a setting of another mod it names in `mod.toml`'s `reads`, with the permission
`settings.read` (low risk; the permission prompt and the Mods tab list each setting named, and `Longshot.exe mod check`
prints them):

```toml
permissions = ["state.write", "settings.read"]
reads = ["system/cheats:debug_tools"]
```

`settings.get("system/cheats:debug_tools")` is its value now, or `null` while that mod does not run (it is off, or not
installed). `readChanged` tells its changes, `{ mod, id, value }`: `mod` the mod whose setting it is, `id` its id as
that mod declares it, `value` the new value as `get` reads it (`changed` never tells another mod's setting). An id `reads` does not list is `UnknownNameError`. Damage taken
(`game/mods/damage`) reads the Cheats mod's Enable cheats this way. In the fake game, `game.systemMod("cheats")` is that
mod's game (a system mod named in `reads` is in the game, as one named in `dependencies` is), and its `setSetting` is
what the mod reads.

In a UI, `useSetting(id)` of `longshot/ui` is the same `get`, `set`
and `changed` as a hook ([Mods' UI](ui.md#hooks)).

### Types

`Longshot.exe mod types` (and `check --types`, which writes it too) writes `types/longshot-env.d.ts` from `mod.toml`,
with each setting's id and the type of its value:

```ts
declare module "longshot" {
  interface ModSettings {
    "enabled": boolean;
    "threshold": number;
    "style": 0 | 1;
    "mute": import("longshot").KeybindValue;
  }
}
```

so `settings.get("threshold")` is a `number`, `settings.set("style", 2)` and `settings.get("nope")` do not compile, and
`useSetting("enabled")` gives a `boolean`. A mod with no settings takes any string and any value.

### In the content module

The content module (`"content"` in mod.toml, [Content](content.md)) may `get` the mod's settings too, read only: `set`
and `changed` there are `ContextError`. A content module runs once at the start, and its declarations are kept by the
mod's files and the values of its settings marked `restart`: a change of one of those runs it again at the next start, as
does an update of Longshot.
Mark every setting the content module reads `restart`, so the Mods tab tells the player when a change takes effect.

## Scopes

A setting's value is kept with the mod's [storage](storage.md#the-three-scopes), in a store of its own beside the mod's
data (so its quota is apart, and a mod's `storage.*.keys()` never lists it):

| Scope | Kept | Use it for |
|---|---|---|
| `global` | once on this PC, for every mod list and save | the player's own choices: keys, colors, an account |
| `profile` | with the mod list (the launcher's instance) | most settings: what this setup of the game does |
| `save` | with the save slot, committed when the game saves | what belongs to one playthrough: a difficulty, a randomizer's seed |

A setting of scope `save` takes the slot's value when a save loads, and its default at the title screen (`changed`
by `save` each time). The Mods tab changes one only while the mod runs and a playthrough is open; its row says so
otherwise.

## In the Mods tab

The Mods tab is the list of mods; the player opens your mod's page from its line. The page has its switch (**Enabled**)
first, then **Permissions**, which opens a page of their own, then its settings under "Settings", one row each, drawn as
the menu's own: a toggle's two halves, a choice's arrows,
a slider, a number changed a step with Left and Right (Enter types one), a text field, a color typed as `#rrggbb`, a
keybind as a line of its key and its controller's button or chord (the kit's `BindingRow`; each cell waits for a key, or
a button, after Enter; Esc: no change). Delete puts back a setting's default, and a
row changed from its default is marked. Its help box shows `help`, then a choice's line of help of the option chosen
(`hints`, [`setHints`](#setting-the-hints)), then why its row is locked; a locked row is greyed out, shows the lock's
`value` and takes no change of the player's, as in the Insert menu ([Locked by another
setting](#locked-by-another-setting), [Locking a row](#locking-a-row)). The option's line and the lock are the running
mod's: a mod that is off or stopped shows its help alone, and its rows take the player's change. A mod that asks for
`audio` has one more row after its own, the game's: **Sound volume** (0 to 100%), how loud its sounds are
([Audio](audio.md#options)); the mod does not declare it and cannot read it. A mod that asks for `ui.settings` has one
more, the game's too, while it has a debug page mounted: **Open debug page**, a keybind with no key until the player
sets one, kept in the mod's settings store as `$debugKey` (not longshot_options.ini), which opens the page in play; the
mod cannot read it either. A key set stays set while the page is not mounted, and opens the page once it is. Then its
own settings page, when it mounts one, under the heading "Its page", or, mounted with an empty title, under the
page's own `Section`s ([A settings page](ui.md#a-settings-page)); nothing in `mod.toml` changes that heading; while it
has a debug page mounted, **Open debug page**, which opens it; and
"About": its version and author, its state, its files and notes, **Start again** for a mod stopped by its faults or
whose start failed. A mod's cheats are on its page, under Cheats, before About (a folder of the emulators' layout: a mod with
`mod.toml` brings none).
Its help box shows who made it and what its script costs a frame (the last frame's and the average). The Permissions page lists the permissions the mod needs, then those it may ask for: each a
checkbox row in its words (never its id, which the help card gives with its risk), a high-risk one marked under it;
an optional one is switched there ([Permissions](scripting.md#permissions)).

In the menu, a text is typed in printable ASCII, up to 63 characters (the menu's own field), a secret's as stars, from
the keyboard or the controller (Up and Down choose a character at the caret, the shoulders add and remove one; a number
and a color likewise, from their own characters); a longer text, or one in another script, is set by the mod or in the launcher (the menu does not open one longer than its
field, so it is never cut short by an edit). A keybind's key is set from the keyboard; its controller field records a
button or a chord: press it (or click it), then press the button, or hold the chord's buttons, and let go (`l+r`). Esc,
or five seconds with no button down (the A that started it counts as down until let go), cancels; Delete clears. A
face button is saved by the game's letter on it (`a`), any other button by its own name, even with a face moved onto it
(`l`); with Touchpad Map and Pause on, the touchpad's click is Map's or Pause's and records nothing. A change reaches
the mod's [action](input.md) at once. Every mod's keybinds are also on **Controls → Bindings**, under Mods, beside the
game's controls and the menu's shortcuts: the same value, so a change on one page is one on the other; there, one whose
key or chord another binding uses says so in its help.

### A launcher's layout

A mod with many settings can sort them for a launcher's settings page with fields of each setting: `group` puts
its row in a tab of that name, `heading` puts a small heading over a run of rows inside it, `developer` keeps a
developer's or a test's row out of sight until the player asks for those rows (a launcher's "Show test settings"),
`experimental` marks a row not yet well tested with a badge, so its help needs not say so, and `readOnly` marks a row
the mod writes for the player to read and copy (a code to share).

```toml
[[settings]]
id = "door_of_time"
type = "choice"
label = "Door of Time"
options = ["Closed", "Open"]
group = "World"
experimental = true

[[settings]]
id = "show_plan"
type = "toggle"
label = "Show the plan"
group = "World"
heading = "Testing"
developer = true
```

A launcher reads them in `mod settings` ([tools](tools.md)): the tabs in the order their first rows are declared, each
tab's rows in declared order, and the rows with no `group` as today's single list (in a tab of their own when some rows
have one). The game's own rows (the Mods tab's, the Insert menu's) read only `readOnly`. They change nothing the mod
reads, and a Longshot older than them ignores them (fields the reader does not know are kept), so the page is simply one
list there. A mod whose page needs them names `settings.get.layout` in its `requires`; that keeps it off a Longshot
older than them (it does not have the feature), so a mod that should still be playable there leaves the requirement
out and is shown as one list. `group` and `heading` are counted in characters, as the schema counts them. A
`readOnly` row takes no change of the player's anywhere, a preset's neither; on an older Longshot it is an ordinary row.

### In the player's language

A setting's `label`, `help` and a choice's `options` are shown in the menu's language when the mod's
[`strings/`](i18n.md) has them: each is looked up as a key, as `t` looks one up (the menu's language, then its first
part, then English), and shown as written when no file has it. So a mod may write its English in `mod.toml` and key
each translation by it (`fr.json`: `{ "Tell me": "Préviens-moi" }`), or write a key there and give its English in
`en.json`. The Keybinds page shows a keybind setting's label so too; the game's own rows (Sound volume, Open debug
page) are in the menu's language whatever the mod's files say. A setting's row in the Insert menu (`place`) is not
looked up so: it shows its words as written. A translation longer than its row holds is shown cut, ended with "…": in
the Mods tab a label past 256 bytes and an option past 128, on the Keybinds page a label past 128.

## What needs the game to check

The fake game reads the settings by the same rules and keeps them per scope (`game.setSetting(id, value)` as the
player, `game.setting(id)`, a `save` setting's change at `loadSlot`): a mod's tests cover what it does with them. How
the rows look and feel is the game's, and is seen in it.
