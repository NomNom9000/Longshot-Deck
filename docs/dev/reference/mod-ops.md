# The mod operations

Everything that manages mods (sources, browsing, the store, installs, a profile's mods, trust) is in the builder, in
the crate [`modtool`](../../../game/crates/modtool), so the game, the launcher and a person at a terminal all use one
implementation. This page is the contract between them: every operation, its arguments, its result and its errors.

> Status: a draft. The ops are being built in the `modtool` crate; names and shapes here are the agreed ones, details
> may still move until the pull request lands. Each change to this page goes with the code that makes it true.

## Three front ends, one dispatcher

| Front end | Transport | Who it is |
|---|---|---|
| The game | The builder's channel: an inherited pipe named in `LONGSHOT_BUILDER_CHANNEL` | Untrusted ([the game's limits](#what-the-game-may-not-do)) |
| The launcher | `Longshot.exe mod serve`: the same JSON lines over stdin and stdout, one long-lived process | The player's |
| A person, a script | `Longshot.exe mod <command> ... [--output json]`: one operation per run | The player's |

All three reach the same dispatcher (`modtool::modhook::perform`). A command line is parsed into the same operation;
with `--output json` it prints one document, `{"ok": true, "command": ..., "result": ..., "notes": [...]}` or
`{"ok": false, "command": ..., "error": {"code": ..., "text": ...}, "notes": [...]}`, whose `result` is the
operation's result below.

## The protocol (the channel and `mod serve`)

JSON lines, UTF-8, one object per line:

- a request: `{"id": N, "op": "<name>", "args": {...}}`;
- its answer: `{"id": N, "ok": true, "result": ...}` or `{"id": N, "ok": false, "code": "<code>", "text": "..."}`;
- events, while a request runs or when something changed: `{"event": "<name>", ...}`.

The channel starts with `{"op": "hello", "v": 1}`. A line over 1 MiB closes the transport; past the pending requests'
cap the answer is `busy`. An op nobody knows is `unknown_op`; arguments an op does not take are `bad_args`.

The builder (#2286) answers `hello`, `profile`, `restart` (`args.build`: [build.md](build.md#building-again-for-the-game)), `cancel` and what it does for the confined game (`open`, `trust`, `perf_send`, `save_download`, `bug_report`, `mods_watch`, `net_channel`, `reconnect`, `settings_write`, `message_box`, `clip_cursor`: [sandbox.md](sandbox.md#what-the-builder-does-for-the-game)) itself, and holds the profile's edit
lock (`<profile>/.longshot-edit.lock`): every write below is made under it.

### Events

| Event | Fields | When |
|---|---|---|
| `progress` | `id`, `text`, `done`, `total` (0: not known) | A long request's steps and downloads |
| `done` | `id` | A request finished; its answer follows |
| `profile_changed` | `code_changed` (bool) | The profile's mods changed (installed, removed, switched, trusted). With `code_changed`, the game offers Restart to apply |

## The operations

Arguments in *italics* are optional. "Game" says whether the game may send the op over its channel.

### Sources

| Op | Args | Result | Game |
|---|---|---|---|
| `sources` | *`refresh`* (bool) | `[{url, kind, name, key, mods, fetched, error}]`: each configured source in the player's order; `kind` `"repo"` or `"mod"`; `key` the repo's Ed25519 key (base64) or null; `fetched` the last fetch's time (RFC 3339) | yes |
| `source_add` | `url`, *`path`*, *`accept_key`*, *`yes`* (bool) | `{url, kind, name, key, mods}`: what was found. Without `yes`, nothing is added (the person confirms the kind, then sends it again with `yes`) | no |
| `source_remove` | `url` | `{}` | no |
| `source_order` | `urls` (every source once) | the new `sources` list | no |
| `source_refresh` | *`url`* (none: every source) | the `sources` list (only the one named) | no |

A source is a git URL (a repo with `longshot-repo.json` at its root, or a single mod with `mod.toml` at its root or at
`path`) or an HTTPS URL (a `longshot-repo.json`, or an `.lsmod`). A repo's file is signed
(`longshot-repo.json.sig`, Ed25519 over its bytes); a changed key is refused (`key_changed`) until `source_add` is sent
again with `accept_key`. The repo format is in the modding spec's chapter 15.

### Browsing

| Op | Args | Result | Game |
|---|---|---|---|
| `search` | *`text`*, *`tags`* (all of them), *`sort`* (`"relevance"`, `"name"`, `"updated"`), *`page`* (from 0), *`per_page`* (≤ 100), *`source`*, *`unsafe`* (bool: unsafe-tier mods too), *`fits`* (bool: only mods with a release that loads here; one that names no API minor, as a content-only mod's, counts) | `{total, page, revision, mods: [Summary]}` | yes |
| `tags` | *`source`* | `{tags: [{name, mods}], categories: [{name, mods}]}` | yes |
| `details` | `id`, *`source`* | `Details` | yes |
| `installed` | *`profile`* | `{format: 1, game, mods: [...]}`, every mod the profile's next start sees as the game's loader reads it (its manifest, state, trust, warning, build), each with its entry's `sha256`, `source`, `pinned` (the version it is pinned at, or null), `update` (the newest release of the mod's source that loads here and is newer, `{version, sha256, size, prerelease}`, or null; a pinned mod: null), `held` (a newer one that does not load, as `Summary`'s) and `beta`: `docs/modding/tools.md`, "What the game will do" | yes |
| `check_updates` | *`refresh`* (bool) | `[{id, from, to: {version, sha256}, source}]` | yes |
| `resolve` | `mods`: `[{id, version?}]` | `{order: [id], missing: [{id, needs, range}], conflicts: [{a, b, why}], api: [{id, wants}]}`: the load order and what keeps a set from loading (the loader's own rules) | yes |

`search`'s `revision` names the list a page was read from: a hash of each source's spec, key, `follow_branch` and
listing, and of the player's beta preferences and of what loads here (its Longshot, nightly number, API, game build and
features). It changes when one of those does (a source added, removed, moved, re-keyed or switched, a listing refreshed,
a beta asked or dropped, a new Longshot, nightly or game build), and is the same for the same state, so a caller reading
page by page can tell that two pages are of different lists. Each page is read whole, under the sources' lock when it
can be taken (a read-only cache goes on without it, and a source never fetched stays so there). A program that changes
`sources.json` or a listing -- the Longshot Launcher included -- takes `<cache>/mods/sources.lock` first, or its change
can be written over, and leaves that file's text as it is: the last number given to a refresh or an add, by which the
one that started later on a source is kept. A source's listing is `<cache>/mods/sources/<id>/listing-2.json`, but a
`listing-2.<hash>.json` beside it is the newer one while it matches the source's entry (it was published, and not
renamed yet), so a program that changes a listing takes it into account. An older builder does not read that name: if
the rename didn't happen, it reads the previous listing until the next refresh.

`Summary`: `{id, name, summary, description, source_code, tags, categories, icon, source, from_repo, latest: {version, api, sha256, size, prerelease}, held, beta, installed,
clash, risk, unsafe, replaces_game_files, fits, licence}`. `latest` is the release an install takes: the newest that
loads here by the loader's check of a mod alone (`modtool::compat`), a beta only when the player asked for the mod's
betas (`beta`), or null; `held` `{version, prerelease, code, why}`, a newer release that does not load here and why, or
null. `icon` is a local file (below) or null; `from_repo` false for
a single-mod source ("not from a repo"); `clash` lists the other sources offering the same id (the player's source order
decides which one is used). The tier (`risk`: `low`, `medium`, `high` or `unsafe`, the riskiest permission's, one the
schema lacks counting as `unsafe`; `unsafe`; `replaces_game_files`, a whole file in `romfs/` or `romfslite/`, an asset
patch not counting: `modtool::tier::replaces_game_file` on a single-mod source's files, and for a repository the signed
index's value as it is, `false` when the index leaves it out), `fits` (this game's API takes it, by
the loader's rule; null when a 0.x release gives no minor) and `licence` are `latest`'s, or the held release's when
`latest` is null.

`Details`: `{id, name, summary, description, source_code, manifest, readme, icon, screenshots, source, from_repo, licences, vendored, versions,
clash, categories, game_api, latest, held, beta, risk, unsafe, replaces_game_files, fits}`: `readme` the text, `screenshots` local files,
`licences` the mod's, its newest release's and its vendored packages', `vendored` each `{name, version, licence,
sha256}`, `versions` each `{version, api, api_minor, sha256, size, permissions, git, files, prerelease, dependencies,
requires, game_builds, loads, why, licence, withdrawn, risk, unsafe, replaces_game_files, fits}` (`loads`: it passes
the loader's check here; `why` the sentence when it does not). A withdrawn release is never the newest, an update or a
dependency.

**Media:** the builder downloads icons and screenshots into its cache, capped in size and pixels, and answers with
local paths. The game draws them as opaque images and never fetches anything itself.

### The store and the profile

| Op | Args | Result | Game |
|---|---|---|---|
| `install` | `id`, `source`, `version`, `sha256` (the game: all four; the CLI: `id`, the rest optional, by default `Summary`'s `latest`: the newest release that loads here, `not_found` with the held one's reason when none does), *`plan`* (bool) | `{id, version, sha256, code, dependencies}`, the required dependencies installed with it first; with `plan`, only `{plan: [{id, version, sha256, source, needed_by}], missing: [{id, needs, range, why}]}` | yes |
| `update` | `id`, `source`, `version`, `sha256` (as `install`) | `{id, from, to, code}` (a pinned mod: `refused`) | yes |
| `pin` | `id`, `version` | `{id, pinned, moved}`: installed at `version` first when it is at another | no |
| `unpin` | `id` | `{id, was_pinned}` | no |
| `beta` | `id`, `on` (bool) | `{id, beta, changed}`: the player's choice to get the mod's betas (`<cache>/mods/betas.json`, every profile's; the mod need not be installed). With it on, `install` and `update` take the newest release that loads here, beta or not; a dependency never resolves to one | no |
| `enable`, `disable` | `id` | `{id, on, changed, code, restart}`: its switch in `profile.json`, in place; refused as `set_mods` is (below) | no |
| `order` | `id`, one of *`up`*, *`down`*, *`to`* (a place from 1) | `{id, from, to, order}`; a system mod: `system_mod` | no |
| `remove` | `id` (or a folder of `mods/` no entry names), *`all_profiles`* (bool; not from the game), *`keep_files`* (bool) | `{id, profiles, deleted}`: a mod of the profile's own folder has its files deleted unless `keep_files`; a folder: `{id: null, path, profiles: [], deleted}` | yes |
| `set_mods` | `mods`: `[{id, on}]`, the profile's mods in their new order | the profile's mods | yes |
| `request_trust` | `id`, *`permissions`* (names to grant), *`confirmed`* (bool: the asker's own prompt was accepted; never the game's), *`sha256`* (the content hash shown; needed with `confirmed`) | `{accepted}`; `content_changed` when the files are not `sha256` | yes |
| `add_file` | `path`: a local `.lsmod`, `.zip`, RAR, 7z or mod folder (a RAR or 7z with `mod.toml` at its root or in its one top folder), *`plan`* (bool), *`replace`* (which mods it may replace, below) | `{id, version, sha256, replaced, grants_dropped, code, restart}`: copied into the profile's `mods/`; over a mod of the same id `refused` unless `replace` lets it, and a replace with other content drops its grants (`profile.json`'s `granted`, `trust.json`'s entry). With `plan`, only `{id, version, sha256, replaces, same_content, code, permissions}` | no |
| `import` | `path`: a folder (emulator mods up to four folders deep) or a `.zip`, RAR or 7z, *`name`* (the one mod's name), *`plan`* (bool), *`replace`* (which mods it may replace, below) | `[{id, sha256, left_out, code, restart, replaced, grants_dropped}]`: each converted once into a manifest mod `local/<name>` in the profile's `mods/`. Two of one id are `refused` before anything is written, and so is one over the profile's mod of the same id that `replace` does not let it replace, all of them checked together and each named (as `add_file`: a mod only written down as copied in, or the very folder imported in its place, is none); with `replace` it takes its place (`replaced`), and one with other content drops its grants. With `plan`, nothing written: `[{id, kind: "import", sha256, replaces, same_content, code, permissions, left_out}]`, `sha256` the content hash the import would give it | no |
| `store_gc` | *`dry_run`* (bool) | `{removed: [{id, version, hash}], in_grace: [{id, version, hash}], blobs: [sha256], freed}`: versions no profile pins and the blobs only they named ([the collection's rules](mod-store.md#the-collection-store_gc)); `freed` in bytes | no |

`mod show <id>[@version]` (the command line) lists a stored version's files, its source, hash and dates: the store's
blobs have no names.

`replace` (`add_file`, `import`, `gamebanana_install`) says which of the profile's mods an op may replace (each of the
same id as a mod it adds). A list of ids, `["me/hud"]`, is what new clients send: those mods and no other, so a client
confirming a plan it showed passes the ids that plan said it replaces, and a mod of the same id that appeared since is
refused, named, not overwritten; `false` is the empty list. `true` lets it replace any, and no `replace` at all is the
op's own default, as before lists: `add_file` and `gamebanana_install` replace none, `import` any (the released
launcher imports over a mod after its own question, and adds with a bare `--replace`). On the command line a list is
`--replace ID`, once for each, and a bare `--replace` (last, or before another option) is `true`.

Each mod's files are written and checked beside their place in `mods/` first, outside the profile's edit lock. Then,
under one hold of the lock, what each replaces is checked again (another program's change since is `busy`, nothing of
the op put in), each mod's files take their place, and each entry is written with its GameBanana origin: what is
replaced is what was checked, and the lock is never held through a download or a copy.

An archive given to `add_file` or `import` (or downloaded from GameBanana, below) is known by its first bytes, not its
name, and unpacked into a scratch folder of the op's own in the cache under one set of rules (`modtool::unpack`): a ZIP
read and checked by the game's archive reader, a RAR and a 7z checked as strictly, and all three written by one writer
(no name that leads out of the folder, that is another's in another case, or whose folders are spelled two ways, such
as `HUD/mod.toml` beside `hud/a.png`; no link or special file, no password, no RAR in volumes or self-extracting, at
most as many entries as a mod has files, none larger than a mod's file may be, the sizes they declare refused first
when the cache's disk has no room, each written to exactly its declared size). Every name, whatever the format, is
held to the archive reader's name rules (no combining mark or invisible character, so no two names that differ only
in their Unicode form; no device or short name; no archive in it), but a mod's package, an `.lsmod`, is kept as a file
in all three (GameBanana's `hud.zip` holding `hud.lsmod` and a readme). A 7z's counts of files, folders and streams are
checked against a mod's files before its header is read, and its header and coders may use at most 128 MiB; only
LZMA, LZMA2 and stored 7z are read (BZip2, PPMd and Deflate, never 7-Zip's defaults, are `failed`). `__MACOSX/`, `.DS_Store`, `Thumbs.db`
and `desktop.ini` are left out. A cancel stops it part way through an entry, and leaves nothing. A name from an archive or
from GameBanana is shown in errors and progress with its control and invisible formatting characters escaped
(`modtool::gamebanana::shown`); GameBanana's file names have them taken out when the page is read.

### GameBanana

GameBanana's mods for the game, searched and installed by the builder (`modtool::gamebanana` reads the site,
`service::gamebanana` installs). It is off until the player turns it on, for the PC (`<cache>/mods/gamebanana.json`,
as the sources are per PC), and none of its ops is the game's. The switch op `gamebanana` answers while it is off (it
is how a client reads and turns it on); every other one needs it on (`gamebanana_search`, `gamebanana_details`,
`gamebanana_install`, plans included, `gamebanana_adopt`, `gamebanana_updates`, and a mod pack's GameBanana pins) and
answers `gamebanana_off` while it is off, nothing asked of the site: not `refused`, since it passes once the player
turns it on, which a client may offer. Only
GameBanana's own addresses are asked for: its API (`https://gamebanana.com/apiv11/...`,
`https://api.gamebanana.com/Core/Item/Data`) and a file's download (`https://gamebanana.com/dl/<file>`, followed over
HTTPS to wherever GameBanana serves it, at most 8 GiB, tried again after a dropped connection or a busy server, and
stopped by `cancel`). Texts are plain text (GameBanana's HTML made into paragraphs); a picture is given by its address
on `https://images.gamebanana.com/img/...` alone, for the launcher to fetch.

| Op | Args | Result | Game |
|---|---|---|---|
| `gamebanana` | *`on`* (bool: turned on or off first) | `{on}` | no |
| `gamebanana_search` | *`text`* (empty: the browse list), *`sort`* (`default`, `most_downloaded`, `most_liked`, `popular`, `newest`, `updated`; a search takes `default`, `popular`, `newest`, `updated`, the browse list `default`, `most_downloaded`, `most_liked`, `newest`, `updated`, and another is moved to its nearest), *`page`* (from 1) | `{mods: [{mod, name, author, version, page, preview, install, mature}], page, has_next}`, 15 a page. `mod`: the mod's number on GameBanana; `page`: its page's address; `preview`: its first picture's address or null; `install`: `single` (one current file, of a kind a mod is shared as), `multiple`, `none`, `unsupported` or `unknown` (the files could not be read: its page has them); `mature`: GameBanana flags it so. The browse list leaves mature mods out; a search finds them | no |
| `gamebanana_details` | `mod` | `{mod, name, author, version, category, description, licence, page, pictures, mature, files: [{file, name, size, description, version, archived, installable, url}], installed: [{id, file}]}`: archived files left out; `size` 0 when GameBanana doesn't say; `installable`: a `.zip`, `.rar`, `.7z` or `.lsmod`; `installed`: the profile's mods from this GameBanana mod, and from which file. `not_found` for a mod of another game | no |
| `gamebanana_install` | `mod`, `file`, *`id`* (only that mod of the file), *`plan`* (bool), *`replace`* (which mods it may replace, above), *`sha256`* (`{id: hash}`, the plan's rows' hashes) | `{mod, name, file: {...as details'}, plan, mods: [...]}`: the file downloaded and each mod in it added to the profile's own `mods/`, each row `add_file`'s result (`kind` `package` or `folder`) or `import`'s (`kind` `import`), with `name` and `gamebanana` (its origin, below). With `plan`, nothing written: each row is `add_file`'s plan, or `import`'s plan row for an import (its `sha256` the content hash a mod pack pins). A launcher confirming a plan passes its rows' hashes as `sha256`: the file changed on GameBanana since (a mod with another hash, one the plan did not have, or, the whole file installed, one it had missing) is `content_changed`, nothing written (show the new plan). A plan's download is kept in the cache (`<cache>/mods/gamebanana-downloads/<file>-<size>`, by the file's id and the size GameBanana lists) for the install that follows, which takes it instead of downloading again and then removes it; one not taken is removed after six hours (by the next download or `store_gc`), and all are when GameBanana is turned off. No other op keeps its download. Each op reads its own link to it (a copy where links can't be made), so one op removing it never takes it from another. GameBanana must be on before a kept download is read. Refused (`refused`), before anything is written, when any of the file's mods would replace one of the profile's that `replace` does not let it (all of them checked together, each named), for a file of another kind, or a file that holds one id twice; in a real install (never a plan, whose failure is its error), a failure after some were written is no error: those are put in, with their origins, in `mods`, and the result's `failed` (`{id, code, text}`) says which mod stopped it and why (`mod gamebanana install` prints both and exits with the failure); `not_found` for a file GameBanana no longer offers (archived or gone), one that holds no mod Longshot reads, or no mod `id` | no |
| `gamebanana_adopt` | `id` (the profile's mod), `mod`, `file` | `{id, gamebanana}`: the origin recorded on a mod already in the profile's own `mods/` (a launcher's records moved over), once the file (archived or not) is downloaded and holds that mod with the same content hash: a Longshot mod by its id; a mod in the emulators' layout converted as an install converts it, the one at the file's root under the installed mod's name or the GameBanana mod's (`named` then the name it matched). Every error it answers, by its condition and whether it is worth trying again (as it is, after a profile change, or after GameBanana's): `bad_args`: arguments it does not take (never, without other arguments); `refused`: the mod is a source mod, not one of the profile's own `mods/` (again once the player has put a manual copy of it in its place), or GameBanana's file is of a kind no mod is read from, or holds one id twice (only if GameBanana's file changes); `gamebanana_off`: GameBanana is off on this PC (again once the player turns it on, as for every op that needs it); `not_found`: the profile has no mod `id`, or it was removed while the file was read (again once it is installed); GameBanana lists no such file of that mod, or the file holds no mod `id` (only if GameBanana's page or file changes); `hash_mismatch`: the file holds the mod with other files than the profile's (again once the profile's copy is that file's, installed or replaced from it); `content_changed`: the mod's pin or files changed while the file was read, checked again under the profile's lock before the origin is written (at once: adopt it again); `network`: GameBanana or the download could not be reached; `no_space`: the cache's disk has no room to unpack the file; `busy`: the profile's edit lock is held (each at once, or soon); `cancelled`: the client cancelled it; `failed`: GameBanana's answer can't be read, the file is no archive it can unpack, or the profile or the mod's files can't be read (not until what failed is mended). The origin's `sha256` is the matched content hash. Its download is its own (a plan's kept one read when there is one), never kept | no |
| `gamebanana_updates` | | `[{id, gamebanana, files, gone, error}]`: each of the profile's mods from GameBanana whose file has an update there (`files`, newest first, as details'), or is no longer offered (`gone`). An update is a later upload of the same file (its name the same once GameBanana's `_` and five hex digits before the extension are taken off, `hero_manual_guarding_lb_35db6.zip` as `hero_manual_guarding_lb`, and a higher file id), or, the file gone, the one file the mod still offers: a mod's other files are variants, not updates; `error` when its page could not be read | no |

What a file holds is found as `add_file` and `import` find it on the player's disk: an `.lsmod` is one mod; an archive
(a ZIP, RAR or 7z) is unpacked, and in it, four folders deep, each folder with `mod.toml` and each `.lsmod` is a
Longshot mod; when it has none, its mods in the emulators' layout are, each converted as `import` converts one, the one
at the archive's root named after the GameBanana mod (its id `local/<slug>`): its name cut to 128 bytes on a character,
and one with no letter or digit an id can be made of (a name in another script) ending in ` (gb-<mod>)`, its id
`local/gb-<mod>`, never `local/mod`. When the profile has a mod whose origin is the same GameBanana mod and the same
file, or another upload of it, its `named` names it instead, and the file's one mod in the emulators' layout, at its
root or in a folder, as `import --name` names one (a name the player gave it, such as the old launcher's zip name with
GameBanana's suffix, or the mod's name before GameBanana's changed), so an update's plan says it replaces that mod,
rather than add a second copy. `gamebanana_adopt` tries the installed mod's own name first for a file's one such mod
in the same way.

A mod installed from GameBanana is a manual mod of the profile (`"path": "mods/<name>"`), its entry carrying where it
came from: `"gamebanana": {"mod": 1234, "file": 5678, "file_name": "hud.zip", "version": "1.2", "name": "Hud",
"named": "Hud", "sha256": "..."}` (`named`: only for a mod in the emulators' layout named otherwise than its folder, the name its
`mod.toml` was made with; `sha256`: the content hash the mod was checked to have from that file, by the install, the
adopt or a pack's pin, and the one `modpack export` requires of its files before it pins the file). `installed` shows it as the row's `gamebanana` (null for every other mod). Adding the same id again from the
player's own disk (`add_file`, `import`) takes it out; a `gamebanana_install` whose `replace` names it writes it again. Its
trust and grants are a manual mod's: a replace with other files drops them.

`longshot-builder info` lists `gamebanana` among the builder's capabilities.

### Where mods live

- **Mods from sources** are in the builder's cache, like the lift store: `<cache>/mods/blobs/<h[..2]>/<sha256>` (each
  file once, across versions and mods) and one record per version, `<cache>/mods/versions/<id>/<version>.json` (its
  source, its content hash, each path's blob, installed and last used). Nothing is materialised as a folder: every
  reader goes through the record. A cleared cache or a missing blob is fetched again by hash from the mod's source at
  install, the fast check or Play; when the source no longer has that version, the player is told and offered the
  newest, and nothing in the profile is deleted. The layout is in [the mod store](mod-store.md).
- **Manual mods** are the profile's own: `<profile>/mods/<folder or .lsmod>`, edited by hand, read by path, hashed at
  load for trust, never in the cache and never collected. `add_file` and `import` copy into it; a dev folder is
  linked for a run by `mod run` (the play's `extra_mod_dirs`, the game's `LONGSHOT_DEV_MODS`), not copied: the loader
  reads it where it is, on, in place of a mod of the same id, its scripts watched there for hot reload; the sandbox
  reads it too.
- **A profile only points.** `profile.json`'s `mods` entries are `{"id", "version", "hash", "on"}` for a mod from a
  source and `{"id", "path": "mods/<name>", "on"}` for a manual one, every other key kept. The same mod may be on at
  one version in one profile and off, or at another, in the next; an update moves the pin, a rollback points back.
- **`store_gc`** sweeps the cache alone: it keeps every version some profile pins, and each mod's previous version for
  14 days after it was last pinned, then the blobs no kept record uses. It runs after updates.

An emulator mod needs no conversion ([mods](mods.md#two-mod-formats)): the loader serves its files, and the loader,
the stamp and the builder take its `exefs/` code once accepted. `import` makes it a manifest mod for who wants one.

A mod's content hash is SHA-256 over `"<path>\n<the file's SHA-256>\n"` for each shipped file in the order of the
paths' bytes (the system mods' tree hash). A release's `sha256` is that hash, so the bytes may come from git or a
release file; git's SHA-1 is never what is trusted. The rebuild stamp is over content hashes too, so a pin moving
rebuilds exactly what changed. Installs never run package code and never contact npm.

`code` (bool) says whether the change touches a code mod (sites, ExeFS), which needs a build: the game offers Restart
to apply.

### Trust

`request_trust` opens the builder's confirmation window (#2286's: title, body, facts, Accept and Decline, an input
guard) with the mod's id and name, its source, its content hash and its permissions; on Accept the builder records the
trust, on Decline nothing. Every front end asks this way: the game, the launcher and the command line never record
trust themselves, and `set_mods` never changes a mod's `granted` list or the trust file.

`permissions` names what to grant on Accept (the Mods tab's permission page). The game is untrusted, so before
anything is shown: at most as many names as the schema has permissions (`TRUST_PERMISSIONS_MAX`), each a permission
the schema knows (else `bad_args`) and one the mod's `mod.toml` declares, in `permissions` or `optionalPermissions`
(else `refused`): nothing it did not declare is ever granted. Each grant is a fact of the window ("Granted on
Accept"); only Accept writes it, an unsafe one into `trust.json`'s `granted`, a safe one into the profile entry's
`granted`. What it writes into `trust.json` is bound to the copy of the mod the player was shown (the entry's `"from"`,
[the trust file](sandbox.md#the-trust-file)), checked again under the lock; another copy of the id holds none of it.

### A save's progress

The Progress catalogue (`game/crates/progress/data/catalogue.tsv`, read by the crate `progress`) against a save slot of
the profile, for the launcher's Progress page: the game reads the same catalogue for the live save (`longshot/progress`,
[its guide](../../modding/progress.md)), so the two agree. The slot's file is
`<profile>/saves/save/<uid>/slot_NN/progress.sav` (the newest, when there are several uids). The catalogue names its
placements by map, actor and rank, never by id: both ops read those maps' placements from the player's game files (the
version's romfs, as `mod data` reads it) and resolve them first, so they fail (`failed`) before the game is built. A
placement the files lack leaves its line never done and not markable (`can_mark` false).

| Op | Args | Result | Game |
|---|---|---|---|
| `save_progress` | `slot` (0 to 99), `language` (optional, `en` by default) | `{file, revision, chapters: [text], places: {key: text}, areas: [{key, name}], kinds: [{key, name, reward_in_name}], rewards: [{key, name}], stats: [{key, value}], words: {key: [word]}, saved_area, lines: [{id, chapter, place, area, kind, reward, name, gives, needs, detail, state, can_mark, placements, test, needs_tests, effects}]}`: `revision`, which save was read (its path and bytes, hashed: a mark names it); the places' names by key (each area's, and `Story` and `SideQuests`, the lists that are no area: a line's `place` is one of these keys), the areas in story order, the kinds of lines and of rewards in the order the Progress lists show them (a line's `area`, `kind` and `reward` are their keys; `reward_in_name`: its lines say what they give by their kind or name; the last reward, `other`, takes what no other fits), the totals the game keeps with their value in that save (null when it lacks the flag), the words the needs texts use in that language (`longshot/progress`' `lists().needsWords`), the area the save was made in (its slot's `caption.sav`; null without one), every line's placements, test, needs and effects as the catalogue writes them (`catalogue()`'s and `details()`'), every line of the catalogue in its order, named by its `id` (`longshot/progress`' ids), its texts in that language (English where it has none; `gives`, `needs` and `detail` empty when the line has none) and its `state` in that save (`done`, `available` or `locked`); `not_found` when the slot has no save; read under the save lock when it is free, so the save and its caption are one record; while the game plays the profile or the launcher changes its saves (the lock held), the save is read all the same, for the launcher to follow a running game, with `saved_area` null (the caption may be another save's by then), and `failed` while a save journal waits (the save is being written); refused (`refused`) while the game, not running, has a save journal to replay | no |
| `save_progress_mark` | `slot`, `line` (a line's `id`), `revision` (`save_progress`' of the save the player saw) | `{backup, unconfirmed}`: the line marked done as the game would have it (what the game writes for it, the catalogue's effects); the save first copied to `<profile>/saves/progress-backups/` (under its name only once whole), then replaced whole; once the save is the one read, what a mark cut short left there or beside the save removed (the mark's own temporary files only, `<name>.progress-mark.<pid>-<n>.tmp` of the save or of a backup's name; nothing else is touched). `unconfirmed`: null, or why the save's folder could not be flushed to the disk once the save was replaced (the mark stands, the slot's revision is another: read it again; a power cut could still bring back the save before, its backup). `bad_args` for an id the catalogue lacks. Refused (`refused`) when the slot's save is no longer the one read (its `revision`: another uid's slot made the newest since, a copy or an import, or the save written meanwhile), while the game plays the profile or the launcher changes its saves (its save lock, `.longshot-save-transfer.lock`, the one the builder's play and the launcher's transfers hold, is taken for the write, so neither starts meanwhile), while the game has a save journal to replay, or its `saves/save-work/` can't be read (`saves/save-work/*.journal`: it would put its own save back over the mark at its next start), for a line done already, not available yet or whose effects are not known | no |

`mod save-progress <slot> [language]` and `mod save-progress-mark <slot> <line> <revision>` (a line's `id`, the read's
`revision`) run the same ops from the
command line. In text mode they print a summary only (`save-progress`: the lines done and the save's path;
`save-progress-mark`: the path of the copy); the full result above is in the JSON document of `--output json`, as for
every `mod` command.

## The game's side

The game holds its channel for the whole run ([`builder_link`](../../../game/crates/longshot-game/src/builder_link.rs)):
the host claims the ends at the start (`bc_claim`) and hands them to that one client (`bc_take`), which says `hello`
and sends every op below, the builder's `restart` included. It keeps the game's limits itself first, so a
refusal is shown at once: only the ops marked "Game", never a URL, and `install`/`update` only of a release (`id`,
`source`, `version`, `sha256`) a `search` or `details` answer listed.

- **The Mods tab** sends `set_mods` for its switches and order (the loader's writer of the profile, with the channel),
  and `request_trust` when the player accepts a mod's code warning or switches a permission on (with `permissions`):
  the builder's window asks, the game never records
  trust.
- **Get mods** ([`mods_store`](../../../game/crates/longshot-game/src/mods_store.rs)): the page's model, its view to
  come on the mods' UI. `search` lists what the sources offer; install or update by the listed release; remove. On
  `profile_changed` it asks again and offers Restart to apply: a build first (`restart` with `build`) when `code_changed`
  or a result's `code` says so. A refusal's text is its status. Icons are the builder's local files; the game fetches
  nothing.
- **When the channel is closed** (the builder ended, or did not answer its `hello`) Get mods is read only and nothing
  installs. Every game has a channel: only the builder starts it ([build](build.md#only-the-builder-starts-the-game)).

The builder sends `profile_changed` with `code_changed` when a mod op made the change, without it when it only saw the
file change.

## What the game may not do

The game is untrusted on its channel. Its requests are refused (`refused`) when they:

- name a URL, or a source that is not configured (`install`, `update`, `search`, `details`);
- leave out, or do not match, the release's `version` and `sha256` as the source lists them;
- add, remove or reorder sources, `import`, `add_file`, `store_gc`, or remove from other profiles;
- carry keys an op does not take (`set_mods` with `granted`, for one).

Mods' own network is the builder's engine on a channel of its own ([the network engine](net-engine.md)); it is not an op here.

## Errors

| Code | Meaning |
|---|---|
| `system_required` | A required system mod switched off |
| `system_not_loaded` | A system mod this build does not have, switched |
| `needs_trust` | A mod switched on while its code or unsafe permissions wait for the player's acceptance |
| `system_mod` | A system mod moved |
| `content_changed` | A mod's files are not the ones the player was shown, or (`gamebanana_adopt`) changed while the op read GameBanana's file: read them again and retry |
| `unknown_op` | No such op |
| `bad_args` | Arguments the op does not take |
| `refused` | Not allowed for this caller, or for these arguments under the current conditions (the profile as it is: a mod `replace` does not name, which may be removed) |
| `gamebanana_off` | GameBanana is off on this PC: an op that needs it, until the player turns it on (`gamebanana`) |
| `not_found` | No such mod, release or source |
| `hash_mismatch` | Fetched content does not have the release's `sha256` |
| `signature` | A repo file whose signature does not verify |
| `key_changed` | A repo whose key changed; not used until accepted |
| `network` | A fetch failed |
| `cancelled` | Cancelled by `cancel` |
| `busy` | Too many requests pending (the builder's), the profile's edit lock or the sources' lock held, a source's key or `follow_branch` changed while a `source_add` of it ran, or a mod changed while an op wrote another of its id: try again |
| `mod_tooling_missing` | The op is not built in this builder |
| `failed` | Anything else, with its text |
