# Hook sites

Longshot changes the game's code at **hook sites**: places in the game's functions, listed as data (what each site is,
once, and where it is, per game build), that the lift finds by their instructions and writes into the function's mid
IR as it builds it ([the builder](builder.md#the-whole-lift)). Nothing matches lifted text: a site that does not
resolve stops the build, naming it, where a text patch over lifted code was silently left out once the lift no longer
wrote its line. What is done another way, and why, is [below](#what-is-done-another-way-and-why).

| What | Where |
|---|---|
| The sites, a row each: what each is, its form and its callback's arguments, and where it is in each supported game build (its `builds.<id>` entry) | `game/sites/sites.toml` (the core's, with its named locations), and each built-in mod's own in `game/mods/<name>/sites.toml` |
| The reader: one, for the core and every mod (built-in or player) | `game/crates/site-table`, used by the lift, by `game-sites`' `build.rs` and by `Longshot.exe mod` |
| The resolver and the placement | `builder/crates/sites`, called by the lift (`lift::whole`) after discovery |
| Each form as mid IR, over the host's ABI | `builder/crates/edits/src/site.rs`, written in by the function builder (`builder/crates/lift`) |
| Each site's flag byte and callback slot, and what runs there | made from the site's row (every row that is not a rule; the values and tables from the core's `[[value]]` and `[[table]]`), the Rust runtime `game/crates/game-sites` (its `build.rs` makes the symbols the lifted code names; `chain` runs a site; [game/DESIGN.md](../../../game/DESIGN.md#site-chains)) |
| The core's own callbacks, on their sites from the start | `game/crates/game-core` (`game_core::engine::install`) |
| The mods' own sites (the unsafe tier: a manifest mod's `sites.toml`) | `builder/crates/sites/src/modsites.rs`, placed by the lift after the game's (`lift::whole::mod_sites`), taken by the build (`build-driver`'s `modsites.rs`); the slots they call, `game_sites::modsite` ([below](#a-mods-own-sites-the-unsafe-tier)) |
| `vslot` sites: a thunk in a vtable's slot | `builder/crates/sites/src/vslot.rs` (the slot checked and named), `game_sites::vslot` (the thunk put in at the start) ([below](#vslot-sites)) |
| The checks | `cargo test -p sites`, `cargo test -p edits`, `cargo test -p lift` (game-free tables and functions), and each feature's own: its callback run behind its hook as the lift lowers it (`longshot-builder dev site-hooks`: [the builder](builder.md#building-and-checking-the-builder)) |

The build id is main's 40-digit build id in lower case, as the lift reads it from the image (the supported dump's is
`e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348`, `e0f3ccfa` for short: a `builds` key is the id's first 8 to 40 digits). A
build no site of the core's names, and whose required core sites cannot all be found by their signatures alone, gets no
hooks. A new game build needs only its own `builds.<id>` entries (`mod
sites port` writes a mod's): the definitions, the host's callbacks and their contract stay as they are.

## The format

Every owner's sites are in one format (`format = 1`), read by one reader (`game/crates/site-table`): the core's in
`game/sites/sites.toml`, each built-in mod's (`game/mods/<name>/`) in its own `game/mods/<name>/sites.toml`, and a
player's unsafe mod's in its `sites.toml` beside its `mod.toml` ([below](#a-mods-own-sites-the-unsafe-tier)). A row a
site: its **definition**, what the site is and what its callback may expect, the same in every build; what finds it in
any build (a `signature`, its `signature_offset` and `guards`); and **where it is in each supported build**, a
`builds.<id>` entry: the function there (`fn`) and what of the rest differs there (an `offset`, other registers for its
arguments, an anchor, ...).

```toml
# game/mods/text/sites.toml
format = 1

[[site]]
name = "text.letterStep"
doc = "A text pane's letter animation is about to step: its letter count loaded, the letters' time in s0"
at = "after"
shape = "data"
thread = "worker"
args = ["x19:ptr:anim", "w9:u32:letters", "s0:f32:time"]
signature_offset = 0x74
signature = "79409289 34000009/ff00001f 37100008/fff8001f"   # (ldrh w9, [x20, #0x48]; cbz w9, *; tbnz w8, #2, *)
builds.e0f3ccfa = { fn = "f_80b1e140", offset = 0x74 }       # (ldrh w9, [x20, #0x48]; then cbz w9 to the return)
```

That is the shape of the Insert menu's Text speed and Text size (the text system mod, `game/mods/text`, TypeScript,
which holds its site and its rules over it and is named nowhere else: [Rules](#rules)), with a made-up signature in place of the table's. A
long entry may be written as a table of its own at the row's end, the same data:

```toml
[site.builds.e0f3ccfa]
fn = "f_80733120"
signature_offset = 0x68
signature = "94000000/fc000000 1e204120 1e204101 91020260"
point = { call = "f_80733620", shift = 1 }
```

A site's sites file is its owner's, and each site has one owner: the core or one mod
(`builder/crates/sites/tests/repository.rs` and its `site_owners.txt`). A mod uses only the core's sites and its own
(the same test reads each built-in mod's `mod.toml` and sources). A built-in mod's site is the game's own all the same
(a flag, a slot and its entries: one that is not a rule has its slot made from its row by `game-sites`' `build.rs` and
`Tables::host`, as a core site has, and its mod puts its handler on it by name at start). The order of the
rows (the core's, then the built-in mods' by folder name) is the order of several hooks at one instruction.

**Where a site is in a build**, by the builder, for each site:

1. its entry for the build (`builds.<id>`, the key a prefix of the build's id): there; with a signature, checked against
   it (the signature found exactly once, at that function), a mismatch stopping the build naming the site;
2. no entry: its signature alone (with its `offset` when its form is at one, and no anchor), found exactly once in the
   build's code, its guards there;
3. neither: a mod's required site turns that mod off with why (a built-in mod is held back by the game, "not available
   for your game version", a player's mod listed so in `mod_sites.txt`); an optional site (`require = false`) is not
   placed; a required site of the core's makes the build one the tables do not support (nothing is placed) when no site
   of the core's names the build, and stops the build when one does (the tables lost a site).

The game side, built before any game is, knows which sites a supported build places from the same tables
(`game_sites::placed`, the entries alone): a built-in mod that needs a site placed only by its signature in a build the
tables do not list is held back there, and `mod sites port` gives it its entry.

Each key, where it goes, and who may use it (**core**: the core's and the built-in mods' files; **mod**: a player's
mod's too, under [the mods' rules](#a-mods-own-sites-the-unsafe-tier)):

| Key | In | What | | Who |
|---|---|---|---|---|
| `name` | row | dot-separated words, each a lower-case letter then letters and digits; its C identifier is the name with `_` for `.` (`text_letterStep`) | required, unique | both |
| `doc` | row | one line: what has happened, or is about to, when the site is reached | required | both |
| `kind` | row | `code` (found in the code), or `vslot` (below) | `code` | core |
| `at` | row | the form: `entry`, `return`, `after`, `before`, `replace`, `branch`, `allow`, `jump` or `wrap` ([below](#forms)) | `entry` | both (a mod's: not `replace`, `jump`, `wrap`) |
| `can_return` | row | `entry` only: the callback's non-zero answer returns from the function at once | `false` | both (a mod's: serial sites) |
| `rule` | row | an inline data rule's template ([below](#inline-data-rules)) in place of a callback; `shape = "data"` | | both (a mod's: `mul_f32`, `scale_f32`) |
| `value` | row | a rule's host value or table, by name (a `[[value]]` or `[[table]]` of the core's file: [below](#the-values-and-tables-the-rules-read)) | | core |
| `wrapper` | row | `wrap` only, and required there: the C name of the host function the wrapper calls, `void f(Ctx *, A64Fn body)`, which calls the body with `a64_enter(body, c)` ([below](#forms)); no `engine`, no `rule` | | core |
| `engine` | row | the site is an engine feature's: the C name its callback had (`hos_site_save_request`), a label for the reader and the log; the core (or the built-in mod) installs its Rust there at start ([who may change the outcome](#who-may-change-the-outcome)) | | core and built-in mods |
| `shape` | row | `event` (tells), `filter` (may change the outcome; a serial site only) or `data` (a rule applied in C) | required | both |
| `thread` | row | `serial` or `worker`: where the site is reached. `serial` is the game's ordered flow (most often its main thread; a serial site reached on another thread is told at the next frame, game/DESIGN.md), `worker` its job threads. A filter needs `serial`; say `worker` when not sure | required | both |
| `hot` | row | `true`: known to be reached many times a frame (the UI's per-pane sites, the animation loop, the actors' update, the heaps, the barriers). Metadata for now: nothing is placed otherwise; a hit-count run will confirm the marks | `false` | both |
| `args` | row; an entry may give them again | `<register>:<type>[:<name>]` for each register the site's subscribers read: `x` registers hold `ptr`, `u64`, `i64`; `w` ones `u32`, `i32`, `u16`, `i16`, `u8`, `i8`, `bool`; `s` ones `f32`; `d` ones `f64`. An entry's are where each argument is in that build: the same names and types in the same order, perhaps other registers, so a callback never sees a difference (anything else stops the reader) | `[]` | both |
| `returns` | row | `void`, or a type: what a filter at an entry may return in x0 or s0 | `void` | core |
| `module` | row | `main`, the game's code (the SDK's functions are hooked by symbol: `builder/crates/edits/src/entry_hooks.rs`) | `main` | core |
| `require` | row | `false`: a build may have no place for the site (it is then not placed in that build). Every other site must have one in every supported build | `true` | core |
| `signature` | row or entry | the instruction words that find the function and the site (below); an entry's is that build's | one of `signature`, `within`, `fingerprint` | both |
| `signature_offset` | row or entry | bytes from the function's entry to the signature's first word, a multiple of 4 | 0 | both |
| `guards` | row or entry | code elsewhere in the function the callback relies on: `[{ offset = <bytes from the entry>, signature = "<words>" }, ...]`, each checked where the site's function is found; one that differs stops the build as a signature not found does | `[]` | both |
| `offset` | row or entry | bytes from the function's entry to the instruction of the site, a multiple of 4; the forms inside a function only | `offset` or `point` | both |
| `builds.<id>` | row | where the site is in build `<id>` (its id's first 8 to 40 hex digits; no key the start of another): a table of the entry keys | | both |
| `fn` | entry | the function's name in that build, `f_` and its address | required in an entry (but a vslot's) | both |
| `within` | entry or row | another site's name: this site is in the function that site is found in ([anchors](#anchors)) | | core |
| `fingerprint` | entry or row | what the function does, to find it by ([fingerprints](#fingerprints)); beside a `signature`, a check that both find the same function | | core |
| `point` | entry or row | the instruction of the site by what is there, in place of `offset` ([anchors](#anchors)) | | core |
| `to` | entry or row | `jump` only: bytes from the function's entry to the instruction the jump goes to, in the same function | | core |
| `vtable`, `slot` | entry or row | a `vslot` site's vtable and slot in that build ([below](#vslot-sites)) | | core |
| `site` | row | a player's mod's row naming one of the game's sites (`site = "items.pouchAdd"`, with `name` and `doc` only) | | mod |

An entry with other arguments looks like this (made up): the build keeps `anim` in x20 where the definition says x19.

```toml
builds.0123abcd = { fn = "f_80b1e2c0", offset = 0x7c, args = ["x20:ptr:anim", "w9:u32:letters", "s0:f32:time"] }
```

The reader takes each row as the build has it (its entry's keys over its own) and checks the whole before anything is
placed. It stops on the first fault, naming the file, the site and the rule: a definition's key in an entry, an entry's
`fn` outside one, other arguments than the definition's, a `builds` key that is no build's or that starts another.
Unknown keys are faults, so a misspelt key is not silently left out.

#### The values and tables the rules read

The core's file holds, after its sites and named locations, the values and tables its inline data rules read
([below](#inline-data-rules)), one table each; game-sites' `build.rs` declares each value and defines each table, and
the lift writes their symbols into the rules' code. A built-in mod's file and a player's hold none.

```toml
[[value]]
name = "frame.seconds"                 # (a rule site's value names it)
doc = "The frame's real time at the step divides, a float's bits (host/nn_vi.c)"
type = "uint32_t"                      # (its C type: the rule's, uint32_t for mul_f32, scale_f32 and or_u32, uint64_t for note_u64)
symbol = "hos_frame_seconds_bits"      # (the host's volatile C variable, defined by the feature that owns it)

[[table]]
name = "rules.life"
symbol = "hos_rules_life_table"        # (a const void *volatile game-sites defines, beside hos_table_readers_rules_life)
```

Each one's C identifier is its name with each dot an underscore. The order of the `[[value]]`s and of the
`[[table]]`s is the game side's (`game_sites::ValueId`, `TableId`). What else the host gives the sites is read from
the rows themselves: a flag and a slot for each row that is not a rule (`hos_site_on_<ident>`, `hos_site_fn_<ident>`),
an engine feature's callback where a row names one (`engine`), and the outcome sites, the rows that change the outcome
on a worker thread ([who may change the outcome](#who-may-change-the-outcome)). One file says all of it, so nothing
else has to agree with it.

### Signatures

A signature is a few of the function's instruction words, as the CPU reads them (little-endian 32-bit), written as 8 hex
digits each:

- `79409289`: this exact word;
- `9100?3fd`: `?` masks a nibble;
- `34000009/ff00001f`: a value and a mask, for the fields that are not nibbles: the bits set in the mask must match. A
  branch's target (`cbz`'s imm19: `ff00001f`; `tbz`'s imm14: `fff8001f`; `b`/`bl`'s imm26: `fc000000`) and an `adrp`'s page
  move when the game is rebuilt, so they are masked; the opcode, registers and a load's offset into a structure are what
  identify the place, and stay.

At least one word must be whole (the search starts from it), at most 16. Use as few as find the site exactly once, and put
them where the hook depends on the code: the text speed signature covers the load of the letter count from the control and
the test of that count, which the callback relies on.

### Anchors

A signature is the simplest way to find a site, but its words must say both which function it is and which instruction.
When the instruction has nothing unique near it, for example a call the function makes twice, a signature borrows other
words of the function and needs guards. An anchor says instead what the instruction **is**, and it is looked for only in
the function's own instructions as the lift found them, so it needs to be unique only there. Mixin's `@At` and
ReVanced's instruction filters do the same for Java bytecode.

```toml
[[site]]
name = "jump.takeoffVelocity"
# ...
[site.builds.e0f3ccfa]
fn = "f_804f5030"
within = "physics.driveTargetOther"   # (the function that site is found in)
point = { from = "physics.driveTargetOther", vcall = 0x190, ordinal = 1, of = 2 }
```

That is the set-velocity call through the world's vtable slot `0x190`, the second of the two after
`physics.driveTargetOther`'s point (`of = 2`: a third, or one gone, stops the lift). (The first of the two hands Havok
a zero velocity. The same call is written twice more in the function, before `physics.driveTarget`'s point and between
the two sites, at +0x920.)

`point` is one of:

| Key | The match |
|---|---|
| `words = "<words>"`, `at = <n>` | the words in a row, as a signature's ([above](#signatures)); the point is word `at` of them (0) |
| `call = "<name>"` | a `bl` whose callee, followed past PLT stubs, is the function another site is found in (that site's name), the function `f_<address>`, or the exported symbol of that name (an SDK function, the same in every build) |
| `vcall = <slot>` | a `blr xN` whose register was loaded `ldr xN, [xM, #<slot>]` in the four instructions before it (its nearest write of xN): a virtual call, by its method's slot in the vtable |
| `string = "<text>"` | the `add` of an `adrp` + `add` pair (the `add` within the four instructions after the `adrp`) that makes the address of that string, NUL-terminated, in the module's image |

and may add:

| Key | What |
|---|---|
| `from`, `to` | the slice: only matches after `from` and before `to`. Each is another site's name (its point, which must be in the same function) or an anchor of its own (with no `from` or `to`), found in the whole function |
| `ordinal` | the match to take, from 0, in address order inside the slice. Without it, there must be exactly one |
| `of` | with `ordinal`: how many matches the slice must hold. Another count stops the lift (`3 matches in f_..., not the 2 it expects`), so a match added before the point, or one gone, cannot move it unnoticed |
| `shift` | whole instructions from the match to the point, after it (negative: before it): `shift = 1` is the instruction after a call |

An anchor found other than once stops the lift with the places it found (`found 4 times in f_... (+0x4, +0xc, ...)`), or
the matches it had without its slice, and `ordinal` past the end names how many there are. A site that waits on another
(`within`, a `call`, `from` or `to` naming a site) is found after it, and a cycle is a fault. A site that names one that does
not resolve is reported with it.

`within` with an `offset`, and no `point`, needs only the other site's signature: it is found with the code alone, as a
signature is. An anchor needs the lift's functions, so it is found after discovery (`sites::locate`), where the lift has
every function's instructions.

### Fingerprints

A function can also be found by what it does, which a game rebuilt with other register allocation keeps when its masked
words change. A `fingerprint` lists tests, and the one function of the lift that passes all of them is the site's:

```toml
fingerprint = { calls = ["save.request", "_ZN2nn2os11SleepThreadENS_8TimeSpanE"], strings = ["Example_00"], size = [200, 400] }
```

| Key | The function |
|---|---|
| `calls` | calls each of these: a site's function, a function `f_<address>`, or an exported symbol, as `point.call` |
| `strings` | makes the address of each of these strings, as `point.string` |
| `words` | holds these words in a row, as a signature's |
| `size` | has `[low, high]` instructions, as the lift found them |
| `blocks` | has `[low, high]` blocks (its entry and each branch target inside it) |

At least one of `calls`, `strings` or `words` is given: those are searched in the whole module, the one with the fewest
places first, and the functions those places are in are tested against the rest. More than 256 places for that one is a
fault (too general). More than one function passing stops the lift, naming them; none stops it with the nearest misses:
each function that failed, and the tests it failed. Beside a `signature`, a fingerprint is a check: both must find the
same function. A fingerprint is for a second build, where it tells the functions apart that a signature would have to
find again, and for a site whose function is found without instruction words: `actors.guard` is found by its calls
and its size alone.

### What a table may hold

The project's rule is that no game file, and nothing made from one, leaves your PC. A table holds function names and offsets,
and a handful of instruction words per site, most of them with their operands masked, which say which instruction is
there (`ldrh w9, [x20, #0x48]`). These words are not enough to run, rebuild or recover any of the game; they are what a patch has to
name to say where it goes. Never copy more of a function into a table than the signature needs, nor data, text, assets or
any other bytes from your dump. A `string` anchor or fingerprint names a short string of the game's, such as a screen's
name: use one only where nothing else finds the site, and never more than the name.

### Forms

| `at` | Where the hook runs | As mid IR (`edits::site::SiteCode`) |
|---|---|---|
| `entry` | first, before anything of the function; with `can_return`, `if (on && fn(c)) return;` | `Entry` |
| `return` | after the function returns, by any way out (each `ret`, a tail call, an indirect jump): the function is lifted as `f_1<address>` under a wrapper `f_<address>` that calls it, then the hook | `Wrap::Return`, the wrapper |
| `after` | after the plain instruction at `offset` | `After` |
| `before` | before the instruction at `offset`, of any kind: on every way into it | `Before` |
| `replace` | in place of the plain instruction at `offset` while the site is on, the instruction itself while it is off: `if (on) fn(c); else { <the instruction> }`. A call (`bl`, `blr`) too: the hook sets x30 to the call's return address first, and the callback makes the call itself when it wants it (below) | `Replace` |
| `branch` | before the conditional branch at `offset`: a non-zero answer takes the branch, else its own test runs | `Branch` |
| `allow` | the conditional branch at `offset` taken only when its own test holds and the callback, asked only then, answers non-zero; while the site is off, the branch as the game has it: `if (<its test> && (!on \|\| fn(c))) <its goto>` | `Allow` |
| `jump` | before the instruction at `offset` (as `before`), a non-zero answer jumps to the instruction at `to`, which starts a block of its own | `Before`, with a goto to `to` |
| `wrap` | around the whole function: it is lifted as `f_1<address>` under a wrapper `f_<address>` that calls the host's `wrapper(c, f_1<address>)`, which calls the body itself (`a64_enter`, in Rust `host_sys::ctx::enter`: [a lifted function takes the context biased](builder.md#the-runtime)), with code before and after it, every way out of the body included. No flag, no slot and no callback: the row names the host function (`wrapper`), and the lift names it | `Wrap`, the wrapper |

A `wrap` site is for code around a whole function that keeps its state on the host's stack, which an `entry` and a
`return` site cannot share without a stack of their own per thread: the gameplay HUD's (`hud.screenUpdate`, around a
menu screen's update, f_802f1380; `hos_gameplay_hud_screen` in `longshot-game`'s `sysmods.rs`, the widescreen mod's
`hud_update_begin` and `hud_update_end`, [#1855](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/1855)). Its
host function is a symbol the lifted code calls, as the host's ABI's are, not a slot: it is always on, set by no one at
run time, so it is not an outcome site, and only the core's file may hold one. A function has one wrapper: a `wrap` and
a `return` site on one function, or two `wrap` sites, stop the lift (`edits::plan_edits`), and a mod's `return` site
cannot go on a wrapped function. Sites inside the function (its `entry` too) go in the body, inside the wrapper.

A `return` site's wrapper calls the body as a plain call, so the hook can run after it: a guest tail call into the
function is a native call there, its frame kept until the body returns. A loop of tail calls through the function (a
state machine's `b` back into it) grows the host's stack by the wrapper's frame each time round, where the game's
does not; put such a site where no tail call cycles through it.

The callback is `int fn(Ctx *A64_NOESC c)` for every form; only `can_return`, `branch`, `allow` and `jump` read the
answer. A callback is a host call with the context, so at the hook the guest state is synced with the context: the
registers the callback reads are there, and what it writes is read back after it (`builder/crates/llvm/src/sync.rs`).
The registers a site names as its arguments are in the context at its callback whoever wrote them: they are the
function's reads, so a caller that calls it directly stores the ones it wrote before its call (a caller that calls it
through a pointer stores what the calling convention passes alone). Of the others, count on those the function itself
uses alone. One of X19 to X28 or V8 to V15 that it does not touch is its caller's, and the context may hold anything
for it. The same holds for the registers a call passes nothing in (X9 to X17, the flags, V16 to V31): the context has
those the function's own code reads or has written, and may hold anything for another, since a function's callers keep
theirs out of the context. Away from its hooks, a function's registers stay in machine registers. Its stack may lack
what it saved of its caller's X19 to X28 and V8 to V15, which no code of the game reads: a site in it that names `x29`
keeps those saves there. At a `return` site, count on the registers a result comes back in (X0 to X7, V0 to V7) alone:
X19 to X28 and V8 to V15 are the caller's again, and for those and every other register the context may hold anything
there, named or not.

The usual shapes of a change map onto these: a call first in a function is `entry`, an early return first is `entry`
with `can_return`, code at each return is `return`, a branch's condition widened (`if (host || cond) goto`) is `branch`,
narrowed (`if (cond && host) goto`) is `allow`, `if (host) goto elsewhere;` is `jump`, a constant or an instruction's
result swapped is `replace` (or `after`, overwriting the result), code on the fall-through of a branch or after a call
is `before` the next instruction when nothing else jumps there, and a call wrapped by the host (`host(c, the callee)` in
its place) is `replace` on the call.

A replaced call: the callback is the call's wrapper ([several handlers](#several-handlers-on-one-site) wrap it in turn). It finds the callee as the guest would: for a `bl`,
`a64_lookup(hos_site_callee)`, the function the lift calls there (past any PLT stub; with a mod's code module, the
stub), which the hook stores on the thread before the callback (`game_sites::SiteCx::callee`), so the callback names no
address of this build's; for a `blr`,
`a64_icall(c, c->x[<n>])`. It calls it with the context, through `game_run` or `hos_game_icall` (the callee leaves
anything in the context's X19 to X28 and V8 to V15: these two keep them); x30 is already the return address. It may also not call it (the call
held), or call it and then change what it returned. A `bl` to a function the lift does not call plainly (no entry, or a
setjmp owner, whose call takes a host setjmp) cannot be replaced: the lift stops.

A callback that names an address of the game's, a global's slot (the time object's, the cloth's clock) or a function, belongs to the one build whose table names its site: `game_core::layout` keeps those in
one block each, named, for build e0f3ccfa. A second build's table brings its own values for them before it can reuse the callbacks. What a
callback reads elsewhere in the function (a register a loop's head loaded, a stack slot written at the entry) the site
checks with `guards`, so code that moved them does not resolve.

A jump's edge is an edge of the function's mid IR like any other, so the passes see it: its target may read flags set
before the site, and they are kept for it. Its target starts a block in every function the code is lifted in (each must
have it, or the lift stops). A `jump` is the only site before its
instruction; several `before` sites at one instruction run in the table's order, and at a branch a `before` site runs ahead of
its `branch` or `allow`. One `branch` or `allow` per branch. A `jump` back (to an offset at or before its own) is reported as a
loop; a `before` site after a call on an instruction other paths reach (a label) is reported with a warning.

### Several handlers on one site

Everything that runs at a site is one chain (`game_sites::chain`): handlers outermost, then its core: the site's owner
(the core's callback, installed at start with `chain::install_engine`, or one set at run time with `chain::set_owner`)
and its subscribers (`chain::subscribe`, in order: the engine first, then the services, then the mods by load order),
of which one answers. A Rust callback is a `fn(&mut SiteCx) -> i32` (or a shared closure, a mod's, let go after the
grace below); the host's own C features on sites are `Handler::C` (the zstd decodes, `host/hos_zstd.c`: they wrap the
native libzstd). The renderer's sites (Native HDR's `render.sceneFormat`, the dynamic resolution's `dynres.*`, the
fixed scale's `render.fixedScale*`) are Rust too, `game_core::render`, over the renderer's state the host sets at each
present (`host_sys::render`). Handlers chain around the core with `chain::add(site, priority, handler)`, as
MixinExtras' wrap handlers do where a replacement would shut every other out:

- they run lowest `priority` first, the earlier added first among equal priorities, and the site's own callback last,
  innermost;
- each runs the rest with `cx.next()`, which returns their answer, and returns the site's answer itself. A wrap of a
  call (a `replace` site on a `bl`, whose own callback makes the call) or of a return value does its work before and
  after `cx.next()`, and a condition (`allow`) answers `ok(cx) && cx.next() != 0`. A handler that does not call
  `next` stops the chain there;
- `chain::remove(handle)` takes one off (`chain::add` returns the handle, or an error for a site that changes the
  outcome on a worker thread ([below](#who-may-change-the-outcome)) or one that already holds `chain::HANDLERS`, 8).
  With none left, the site's own callback is in its slot itself again. A hook already in the site's chain on another
  thread may still run the removed handler; `chain::remove_retired(handle)` gives a guard that says when no hook that
  was in the chain at the removal is left (the site's readers, below), at the acquire phase's reclaim: where what the
  handler used may go.

While no handler is added, nothing changes: the hook calls the site's own callback, and a dormant site costs its flag's
load and a predicted branch (a C owner sits in the slot itself, a Rust owner behind the site's plain trampoline). One
Rust function's handler around an empty core (a system mod's on a site of its own, as widescreen's and sprint-walk's)
takes the plain trampoline too, counted in the site's readers as the dispatcher counts (its removal still waits for a
hook in it), but with no chain to load or walk. Otherwise, with
handlers or subscribers, the hook calls the site's dispatcher (`chain::dispatch`), one more call, and each `next`
another, and the dispatcher counts the hooks in it. A chain is published whole, so a hook that loaded the old one runs
the old one, and a replaced chain is retired with the site's readers and dropped once every hook that could have loaded it has
left. A site's readers are two counts, each on a cache line of its own, and which one new hooks count into
(`game_sites::retire::SiteReaders`): the reclaim waits for the one new hooks do not use to drain, flips them over to it,
then waits for the other, so a site that always has a hook in it still lets its old chains go. A hook reached inside a handler's
call runs its own site's chain, and the first chain goes on after it. The place in a chain is the guest context's, not
the OS thread's (a fiber resumed on another thread goes on with it), and the chain keeps the replace site's callee across
a handler's own calls into the game. Only the host changes: the lifted code is the same with or without handlers.
`game-sites`' tests check it (`cargo test -p game-sites`).

### Who may change the outcome

A site reached on a `worker` thread (the job threads: most of the game's code) runs while other threads run the game,
with no frame phase around it to hand anything over. There, a site that changes the game's outcome, where it goes
(`branch`, `allow`, `jump`, and `entry` with `can_return`) or what an instruction or a call does (`replace`: the callback
does the work in its place), is one of two things:

- **an engine feature's**: its row names the callback (`engine = "..."`), the core's own, installed at
  start (`game_core::engine::install`), or a built-in mod's in its own crate (Voice language's `options.voiceWritten`, in the
  mod's `sites.toml`: `longshot-game`'s `NATIVE_ENGINE`, installed right after, whether the mod runs or not, and
  listed in `game_core::engine::MOD_OUTCOME_SITES`); a system mod whose feature sits there sets a value the callback reads,
  never a handler on the site (Disable camera centering's `jump`, a moving floor's carry's `allow`, the zstd decodes' `can_return`, the heap
  retries' replaced calls); or
- **an inline data rule** (below): the lifter's own code over a host value, no callback at all.

Never a callback set at run time (a site with no `engine`, off until `chain::set_owner`): nothing orders its answer with
the game's other threads. The reader checks it (`sites::check_site`, with the engine sites, the rows with `engine`,
when it reads a build's table): a site with one of those forms on a worker thread that is neither stops the lift,
naming the site. Each such site is an outcome site, read from its row's keys (`site_table::row_decides_on_worker`;
game-sites' `build.rs` marks it in the site table), and the runtime refuses it an owner, a handler or a subscriber at run time (`SiteError::Outcome`). The other forms
(`entry` without `can_return`, `return`, `after`, `before`) leave the game's own instructions and branches in place
(their callbacks may still change the registers the game reads next), and are not checked here; on the `serial` thread
any form may be any site's.

### Inline data rules

A data rule on a hot path should cost a load and a branch, not a call. A site with `rule` is inlined: the lifter's own
mid IR for that template (`edits::site`, and `edits::rules` for a rule over a table), reading a host value, with no flag
and no callback (no flag and no slot; a `[[value]]` of the template's type instead, or a `[[table]]` for a rule over a
table: [the values and tables](#the-values-and-tables-the-rules-read)). Off is a value of 0: one load and a predicted branch.

| `rule` | Its `args` | Value | What it does |
|---|---|---|---|
| `mul_f32` | `sN:f32:out`, `sM:f32:in` | `uint32_t`, a float's bits | `out = in * value` when the value is not 0 (after a divide: the divide still runs, its flags as before) |
| `scale_f32` | `sN:f32:out` | `uint32_t`, a float's bits | `out *= value` unless the value is 0 or 1.0 |
| `note_u64` | `xN:...:what` | `uint64_t` | `value = what`: the game tells the host something with a store, no call |
| `or_u32` | `wN:u32:out` | `uint32_t` | `out \|= value` (a W write: zero-extended) when the value is not 0; 0 leaves the register as it was: a flag of the game's set while the host holds it (`hud.lockOnHidden`) |
| `life_rules_hit` | `xN:ptr:target`, `xN:ptr:life`, `wN:u32:old`, `wN:u32:next`, `wN:u32:hit` | a table (`[[table]]`) | for a write that lowers the life (`next < old`, tested first) while a table is published, `next = hos_rules_life(c, table, target, life, old, next, hit)`: the mods' damage rules at an actor's life write |
| `actor_writes` | `xN:ptr:actor` | a table | while a table is published, `hos_actor_writes(c, table, actor)`: the mods' writes to an actor, made at the entry of its own update |
| `actor_binds` | `xN:ptr:actor` | a table | while a table is published, `hos_actor_binds(c, table, actor)`: the mods' asked clears and binds of an actor's model bind, made at the entry of its own update |
| `actor_hold` | `xN:ptr:actor` | a table | while a table is published, `hos_actor_hold(c, table, actor)`: a held actor's frame flag that skips its update, set right after the game rebuilt its flags |
| `skeleton_pose` | `xN:ptr:skeleton` | a table | while a table is published, `hos_actor_pose(c, table, skeleton)`: the mods' poses written in a skeleton's local transforms, before it makes its world matrices |
| `actor_animate` | `xN:ptr:actor` | a table | while a table is published, `hos_actor_animate(c, table, actor)`: the mods' asked animation plays and animation variables of an actor, made at the entry of its own update by the game's own calls |
| `anim_advance` | `xN:ptr:controller` | a table | while a table is published, `hos_anim_advance(c, table, controller)`: the mods' held slot speeds written in an animation controller's slots, where it is about to advance its animations (after the game put each speed back to 1) |
| `reward_rules_drop` | `xN:ptr:drop`, `xN:ptr:info` | a table | while a table is published, `hos_rewards_drop(c, table, drop, info)`: the mods' rewards, where a placement's drop was just read |
| `reward_rules_gift` | `xN:ptr:frame`, `xN:ptr:node` | a table | while a table is published, `hos_rewards_gift(c, table, frame, node)`: the mods' gifts, where an event action is about to give an item by name |
| `reward_rules_count` | `xN:ptr:frame`, `wN:u32:count` | a table | while a table is published, `count = hos_rewards_gift_count(c, table, frame, count)`: an event gift's count, after `reward_rules_gift` wrote the gift |
| `reward_rules_text` | `xN:ptr:name` | a table | while a table is published, `hos_rewards_text(c, table, name)`: an item-get label's name (the address of its text pointer) pointed at a gift's item |
| `reward_rules_text_found` | `xN:ptr:out`, `xN:ptr:name`, `wN:u32:found` | a table | while a table is published, `found = hos_rewards_text_found(c, table, out, name, found)`: the message's label looked up; the name given back, and the builder called again with it when the gift's item has no such label |
| `reward_rules_caption_found` | `xN:ptr:out`, `xN:ptr:name`, `wN:u32:second`, `wN:u32:found` | a table | as `reward_rules_text_found`, for the caption: `found = hos_rewards_caption_found(c, table, out, name, second, found)`, a second caption the gift's item has not trying its item-get message |
| `scale_rules`, `scale_rules_by` | `wN:u32:value` (and `wM:u32:key`) | a table | while a table is published, `value = hos_rules_scale(c, table, key, value)` (`scale_rules`: key 0): the mods' scale rules (heals, falls, rupees by their reason) |
| `bottle_rules` | `wN:u32:content` | a table | while a table is published, `content = hos_rules_bottle(c, table, content)`: the mods' bottles, where an event fills an empty bottle |
| `price_rules` | `xN:ptr:node`, `xN:ptr:shop`, `xN:u64:at`, `wN:u32:price` | a table | while a table is published, `price = hos_rules_price(c, table, node, shop, at, price)`: the mods' prices, where a shop entry's price was just read |
| `actor_lights` | `xN:ptr:slot`, `wN:u32:state` | a table | while a table is published, `state = hos_actor_lights(c, table, slot, state)`: a query's answer, 2 (lit) for an actor a mod lit |
| `spawn_rules_max`, `spawn_rules_life` | `xN:ptr:target`, `xN:ptr:cell`, `wN:u32:value` | a table | while a table is published, `value = hos_rules_spawn_max(...)` / `hos_rules_spawn_life(...)`: the mods' actor-life rules at a life component's set-up |
| `query_answer` | `xN:ptr:node`, `wN:u32:answer` | a table | while a table is published, `answer = hos_query_answer(c, table, node, answer)`: a behaviour-tree query's answer, the mods' for an actor a mod answered for (one table a query) |
| `lock_on_pick` | `xN:ptr:component`, `xN:ptr:node` | a table | while a table is published, `node = hos_lock_on_pick(c, table, component, node)`, the whole X register: the candidate node Link's lock-on takes, the mods' preferred target's when it is among his attention component's candidates |
| `particle_name` | `xN:ptr:name` | a table | while a table is published, `name = hos_particle_name(c, table, name)`, the whole X register: the text of the effect the game's effect links play, a mod's replacement's or an empty text (hidden) where a rule takes the name ([particles](particles.md)) |
| `particle_id` | `xN:ptr:name`, `xN:ptr:system`, `wN:u32:resource`, `wN:u32:set` | a table | while a table is published and `name` is in the pool of replacement names (`name - hos_particles_pool <` its size, the value `particles.pool`, tested inline: the game's own names never call), `pair = hos_particle_id(c, table, name, system, resource, set)`, the pair's low 16 bits to `resource` and its high 16 to `set` ([particles](particles.md)) |

A table names a template and its registers, never code. Templates are added to `Rule`
(`game/crates/site-table/src/table.rs`) and their lowering to `builder/crates/edits/src/site.rs` (a value's) or
`builder/crates/edits/src/rules.rs` (a table's) with their first user. A rule over a table hands the context, the table
and its registers to the game side's function for it (`game/crates/longshot-game`'s `tables.rs`, each a `#[no_mangle]`
export that casts the table back to the `game-core` type it was published as); one whose function answers a register's
new value writes the answer's 32 bits, zero-extended, to that register (`lock_on_pick`'s and `particle_name`'s, an X
argument's, its whole 64 bits). Off, it costs one relaxed load of the pointer and a branch (the life rule tests first that the write lowers the
life, as most of the writes it sits at do not); on, the reader count around the call, as below.

How the game side fills a rule, with no lock on the game's side (`game_sites::rules`):

- a **value** is one word (a `[[value]]`: its name, C type and symbol, the symbol the feature already owns): the host
  stores it with one atomic store (`rules::set_value`, or the feature's own store), the hook reads it with one load and sees a
  whole value, old or new;
- a **table** (a `[[table]]`: its name and symbol, for rules over many keys: rewards, damage by source) is built
  whole by the host, never written again, and published with one atomic exchange of the pointer
  (`rules::publish`); a hook that loaded the old pointer finishes with the old table, so the old one is retired and
  freed only once no hook can still hold it (below). The rules over a table read it as `hos_table_enter` /
  `hos_table_leave` do, written out in the lifter's own code: the count's sequentially consistent add, the pointer's
  sequentially consistent load, the call, the count's release. The pointer is loaded once inside the count and its
  value lives in that block alone (the mid IR's rule), so the call is made with it as loaded, and a table unpublished
  between the relaxed look and that load reaches the game side's function as null, which answers the game's value or
  does nothing (each of `tables.rs`'s functions does), the register then kept as it was.

#### When a replaced table is freed

There is no point in the game's frame where no game thread can be inside a hook, so a table is not freed at one. The
frame phase `GAME_PHASE_ACQUIRE` (`game/phases.h`) is the main thread's alone: the game's background threads (actor
create/delete, loading, placement) run through it, and that the job workers have joined there is not proven.
A hook on any of those threads may be between its load of the pointer and its last read of the table at that moment.

Each table counts its readers instead (`hos_table_readers_<ident>`, beside the table's symbol). The pointer and the count
are each on 128 bytes of their own (`game_sites::table::OwnLine`): a busy table's readers counting in and out write
only their count's line, never the line another table's pointer is on, which that table's sites load at every call while
it is off. A rule that reads a table does, in its inlined C:

```c
const T *t = (const T *)hos_table_enter(&hos_table_readers_<ident>, &<symbol>);   /* count + 1, then the pointer */
/* ... read t; NULL: the rule is off ... */
hos_table_leave(&hos_table_readers_<ident>);                                     /* count - 1 */
```

`rules::publish` exchanges the pointer and retires the old table with its table's counter; `retire::reclaim` frees
each retired table whose counter it sees at 0, and keeps the others for its next call. Why that is safe: the enter's add
and load, the publisher's exchange and the reclaim's load of the counter are all sequentially consistent, and the
publisher's exchange comes before the reclaim (the same thread, or ordered by the retirement's lock). When the reclaim
reads 0, either it came before a reader's add in that order, so the exchange did too and the reader's load gets the new
table, or it read the 0 that reader's leave (a release) wrote, after the reader's last read of the old one. A reader can
never be left holding a freed table, and no reader waits for anything.

When it runs: `rules::publish` calls it, and the first table ever retired adds it to the acquire phase at order 20 (the
engine's range, 0 to 99), so a retired table goes within a frame of its last reader leaving. With no table replaced,
nothing is added to the phase (parity gate 5). Publishing the live table again retires nothing. The tables are Rust
values (`rules::publish`, a `#[repr(C)]` type in the layout the template reads).

The cost is on the readers: two atomic adds on a counter all of the table's readers share. A template that reads a table
on a path many threads run at once is measured before it lands, and moves to a per-thread scheme if the shared counter
shows.

### `vslot` sites

A virtual method's slot in a vtable, hooked at run time by a host thunk in the slot. Its address is data per build,
not a signature:

```toml
# game/sites/sites.toml
[[site]]
name = "actor.update"
kind = "vslot"
doc = "..."
shape = "event"         # (events and data rules only: the hook runs on the caller's thread)
thread = "worker"
args = ["x0:ptr:actor"]
builds.0123abcd = { vtable = 0x80100000, slot = 5 }   # (the vtable's guest address in this build, 8-aligned, and the
                                                     # method's index in it; made up here)
```

Nothing goes into the lifted code. The lift checks the slot (`sites::vslot`): the vtable's address plus 8 bytes a
method lies in main's data, outside its code, and holds (in the image, relocated and bound) the address of a function
the lift found; an entry's `fn`, when it gives one, is that function. A slot that does not hold stops the lift
naming the site, as a signature not found does. The slot's address goes into `gen/locations.c` as the location
`vslot.<name>`. At its start, before the guest's first instruction, the game (`game_sites::vslot::install`) puts in
each such slot the address of a host call (`host/hos_hostcall.c`) whose thunk runs the site as the lifted code runs a
code site (`if (on) slot(c)`, the same flag, slot and chain) and then calls the method the slot held, the registers as
the caller left them. So a virtual call through that slot is the site's, on the caller's thread; a direct call of the
method is not (the site is the slot, not the function). Its flag and slot are made from its row,
as a code site's are. A hooked slot costs each virtual call through it a host call's dispatch and one more indirect call,
whether the site is on or not: measure a slot the game calls often before it lands. No site of the supported build's
table is a `vslot` site yet, and none has run in the game.

## Permissions

What a mod may do at a site is rated by what a write can reach, not by who wrote the mod. Three tiers, each holding
the ones below it (`api::manifest::permission::HOOK_TIERS`; a grant of `hooks.unsafe` passes a check of `hooks.change`):

| Permission | Allows | Risk |
|---|---|---|
| `hooks.observe` | events and captures of arguments on the game's own sites | low |
| `hooks.change` | filters, rules and handlers that change a core site's vetted scalar arguments | medium |
| `hooks.unsafe` | a mod's own sites, data rules' values (`setValue`), field paths through pointers, captures of fields and strings | unsafe |

`longshot/hooks`' `listen` and `sites` take the lowest tier in the schema; `api::services::hooks` checks each row's:
a row of `sites.toml` naming one of the game's sites (`site = "items.pouchAdd"`) needs `hooks.observe` for an event and
`hooks.change` for a filter, a site of the mod's own `hooks.unsafe`. The build takes a `sites.toml` whose rows all name
the game's sites from a mod holding `hooks.observe` or above, one with a site of its own only with `hooks.unsafe`
and a `[[function]]` row (a function the mod calls) only with `hooks.call`, which no tier holds
(`sites::modsites::table_permissions`); `Longshot.exe mod check` says the same (`sites.permission`). A mod's `sites.toml` is
its code, hashed and accepted in the Mods tab before a build takes it, except an observe-only mod's: its `sites.toml`
is its only code and it asks for `hooks.observe` and no higher tier (nor `hooks.call` or `exefs`), so it can only hear the game's sites'
events and their arguments (`mods_stamp::observe_only`, which the builder's `game_files::code_mods`, `modsites::collect`
and the game's `api::loader` all ask). It is taken with no acceptance and no code warning, and never asked again when
it changes.

## The published snapshot

State crosses threads one way each: the mod's script publishes a whole snapshot once a frame it changes something,
and sites send what they capture back through bounded buffers. No mutable state is shared between a hit and the
script.

- **The snapshot** (`game_sites::snapshot`): the values and small tables the mod's `mod.toml` declares
  (`snapshot = { speed = "f32", heights = "f32[8]" }`; the layout is site-table's `snapshot::Layout`, one 64-bit
  word an element, at most 256). The mod's start claims one of 128 cells (zeros); `longshot/hooks`' `publish` sets
  the fields it names over what it published before and swaps the whole snapshot in with one pointer store. A hit
  counts itself into the cell, reads the snapshot it loaded and counts itself out, so it never sees half an update;
  the one replaced is retired with the cell's reader count ([When a replaced table is freed](#when-a-replaced-table-is-freed)).
  The mod's stop lets the cell go. A decision reaches hits after the publish: the game's job threads may still be
  running then, so some hits of that frame see the old snapshot and some the new.
- **Capture buffers** (`game_sites::capture`): one a capture of a mod at a site, a lane per game thread (one writer,
  the script the one reader; a thread that ends gives its lane back), each a last value, a count or a short ring of 16
  records (four values and up to 64 bytes of text each). Overflow is counted, never blocking. The script reads them
  at its next frame. Captured game data is game content: it never leaves the PC.
- **Per-thread scratch** (`game_sites::scratch`): 16 values a mod's handler keeps between hits on the same thread,
  for state carried from one site to the next in one chain of game work; zeros for a new claim of the mod's cell.

## Rules

A mod's rules are a fixed, minimal list of templates run natively at each hit: no arithmetic between arguments, no
variables, no jumps, so a rule's cost is bounded when it is read. They live in a `rules.toml` beside the mod's
`mod.toml` (put in place before its entry runs; a fault there stops its start), or are set from its script with
`longshot/hooks`' `setRules(text)`, in the same format. site-table's `rules` reads the text; `game_sites::program`
checks each rule against its site's arguments (its row's `args`) and the mod's snapshot, and runs them:

```toml
format = 1

[[rule]]                                    # Text speed: the step's time times the published speed
site  = "text.letterStep"
when  = { arg = "letters", ne = 0 }
scale = "time"
by    = "snapshot.speed"

[[rule]]                                    # Text size: the pane's scale from the game's own value
site = "text.letterStep"
when = [{ arg = "letters", ne = 0 }, { field = "[anim+0x28]+0x08:u64", ne = 0 }]
keep = { fields = ["[anim+0x28]+0x28:f32", "[anim+0x28]+0x38:f32"], by = "snapshot.size" }

[[rule]]                                    # a string the script reads at its next frame
site    = "text.set"
capture = { name = "line", text = { at = "text", max = 64, utf16 = true } }
```

| Template | Does |
|---|---|
| `set`, `scale`, `add`, `min`, `max`, `or`, `and` | on a place, by an operand: floats in the place's precision (`scale` floats only), whole numbers wrapping at its width (`or`, `and` whole numbers only), written back only when it changed |
| `when` | an AND of up to four comparisons (`eq`, `ne`, `lt`, `le`, `gt`, `ge`) of places with operands; a place that cannot be read (a null pointer on the way) is false |
| `keep` | f32 fields scaled from the game's own value, given back when no rule keeps them (when the table's last program goes, once no hit runs it); one engine table a field of a site (`program::KeepTable`), so several mods' factors multiply |
| `capture` | up to four places and a bounded string (UTF-8, or UTF-16 converted; at most 64 bytes, never a cut character) into the capture's buffer: `kind` `last` (the default), `count` or `ring`; the script reads it with `captures(name)` |
| `answer` | the site's answer, over the rest of the chain's but under a listener's that answered (at one of the game's sites the listeners are outside the rules' link; at a mod's slot they run first): a serial site whose form reads one only |

A **place** is an argument, by its name or its register (`"time"`, `"s0"`), or a field: a pointer argument plus an
offset, read at a type (`"anim+0x08:u32"`), through one pointer more in brackets at most (`"[anim+0x28]+0x38:f32"`):
two pointers deep; a tagged pointer read in brackets may have its tag cleared (`"[node+0xe8]&~3:ptr"`). An **operand** is a number, `true`/`false`, or a snapshot value (`"snapshot.speed"`,
`"snapshot.heights[2]"`), a float for a float place and a whole number for the rest.

Each rule needs the tier of what it reaches (`program::Tier`): a capture of a core site's arguments `hooks.observe`;
a change of one or an answer `hooks.change`; a field, a pointer argument changed, a string, or a site of the mod's
own (a built-in mod's sites are its own; a mod uses the game's sites and its own, never another mod's)
`hooks.unsafe`. An outcome site takes no rule. `Longshot.exe mod check` runs the same checks (`rules`,
`rules.permission`).

One program a site holds every running mod's rules there in load order (`program::Program`, at most 64 rules and 16
kept fields), one link of the site's chain inside the mods' listeners (events see the arguments as the game passed
them) and outside the core. A mod's start, stop or `setRules` makes every site's program again and swaps it in; the
one before is retired once no hit runs it.

A rule may name a site of the mod's own, by its name in the mod's `sites.toml` (never `modsite.s<k>`: the build numbers
the slots in the list's order, and two mods' sites may share one). The hooks service looks the name up among the mod's
own rows of `mod_sites.txt` first, as `listen` does, then among the game's sites (`program::compile_own`): a slot's row
gives the rule its arguments (by the row's names, so two mods sharing a slot each use their own); a row naming one of
the game's sites makes the rule that site's, at that site's tier; a row the build left out, a data rule or a
`[[function]]` row refuses the rule with why (the mod does not start). A rule at a slot always needs `hooks.unsafe`,
and `answer` only where the site is serial and its form reads an answer (a worker site's rules change its registers
and fields, never its answer). A slot's program is not a chain link: it is published per slot (`modsite::set_program`,
an `Arc<Program>`'s pointer swapped whole, read under the slot's own `SiteReaders` and retired as a chain is) and run in
`hos_modsite_call` on the thread that reached the slot, after the listeners: as at the game's sites, a listener hears
the game's values (a serial filter's write-back first), the rules have the last word on the arguments, and the
answer is a listener's when one gave it, else the rules', else what leaves the game's code as it was: 0, or 1 at an
`allow` slot, its branch left to its own test (`UNANSWERED`), however many listeners heard it without answering. A
listener's `false` vetoes it; a rule's `answer = 0` does when no listener answered (the rules run after the listeners'
write-back, and their answer is the slot's only then). A slot is on while it has a listener or a program, and its call
takes the hooks service's handler only while it has a listener, so a slot with rules alone records no visits. A hit now
reads two flags after its stats start (its listener's, acquire, and its program's, relaxed); with a program, the reader
count around `Program::apply` too. `Longshot.exe mod check` checks such rules against the mod's own `sites.toml` before
any build. The inline value templates (`scale_f32`, the damage rules: a load and a branch built into the slot) are
unchanged: still the fastest form for the hottest sites.

## The site runtime

A mod's handlers run at the hit, in TypeScript, when a decision needs that hit's data: its `src/sites.ts`, beside its
entry, put in place before the entry runs (`Services::handlers_start`; a fault stops the mod's start):

```ts
import { handle, fields } from "longshot/sites";
handle("shadow.fitBox", (a, snap, scratch) => {
  a.minX = Math.min(a.minX, -snap.margin);      // a draft: written back when the handler returns in budget
  scratch.last = a.minX;                         // this thread's, kept between its hits
});
```

- **One small interpreter a mod a game thread** (`script::sites`), made at the thread's first hit of one of its
  sites, its code (the transpiled file, which imports only `handle` and `fields` from `longshot/sites` and exports
  nothing) run once there; no lock and no waiting between threads. 1 MB of heap and 128 KB of stack each; no game
  API, no UI, no other module.
- **Inputs**: the site's named arguments as a draft, the mod's published snapshot (frozen, made again on a thread when
  it changed), and `scratch`, an object of that thread's interpreter. With `hooks.unsafe`, `fields.get(address,
  type)` reads a guest value and `fields.set(address, type, value)` drafts a write (64 a hit at most).
- **Drafts**: the arguments' new values and the drafted writes are applied when the handler returns in its budget
  (each read back first: a value its type cannot hold writes nothing). A handler that throws or is cut off leaves the
  hit untouched.
- **Budget**: 200 us a hit, asked every 64 interpreter steps (Longshot's `longshot_qjs_poll_every` sets the step count
  before each call and again at each ask, as upstream's resets it to 10,000). Eight hits in a row past it, or
  throwing, switch the handler off for that site, with a log line.
- **No answers**: what a handler returns is not read, and an outcome site takes none (its chain refuses them).
  Replacing a call stays native until an ordering design exists.
- **Tiers**: a handler at the game's site needs `hooks.change`, at a site of the mod's own `hooks.unsafe` (a mod
  uses the game's sites and its own only); `fields` is `undefined` without `hooks.unsafe`.
- **Reload**: a mod's stop takes its handlers off their chains (each let go once no hit runs it) and retires its
  site runtime; each thread frees its interpreter of a retired one at its next hit of any mod's handler.

Shadows' steady fit is the first measured case: `game/mods/shadows/tests/sites.ts` is its port (a test's: the mod
itself runs the native fit), and `game/mods/shadows/tests/site_runtime.rs` runs it through the site runtime on the
same written hits as the native `SteadyFit` (parity: the same boxes and basis rows), and times both (an ignored test,
through the queue).

## Hits, time and budgets

Hot is measured, not declared. Every hit of a site's dispatcher (a site whose chain holds more than a plain owner: a
mod's listener, rules, a handler) and of a mod's own site's slot is counted in the hitting thread's own lane
(`game_sites::stats`, over `game_sites::lane`: 32 live threads, a thread that ends gives its lane back), with no lock
and no contention; one hit in 16 a thread is timed and counts for the others. A site with only its owner in its slot
(the plain trampoline) counts nothing, so the game's own callbacks cost what they did; `HOS_FRAME_COST=1` counts
those too, for a measurement.

`HOS_FRAME_COST=1` (`game_sites::cost`) logs every 10 s what the game side's frame costs: each named step of the
acquire phase on the main thread's CPU clock (the loader's, each native mod's frame, each services step), then every
site's hits and time a frame, the main thread's apart from the other threads'. Its clock reads are a system call each
on Linux, about 0.5 us a step, and are in what it reports. The frame trace's `acquire_cpu_ms` is the whole phase,
theirs included while it is on: read it with the switch off for the phase's own cost
([profiling](profiling.md#the-frame-trace)).

The hooks service reads the totals once a frame (`stats::Frames`, at the hooks step): each site its mods' rows and
rules use gets its last frame's hits and time, and a site whose time stays over 0.5 ms a frame for 30 frames in a row
is said once in the log. `longshot/hooks`' `sites()` gives each of the mod's sites (its rows, then the sites its rules
use) with `hits`, `timeUs` and `overBudget`, and the mod inspector's page of a mod lists them (`inspect()`'s `sites`).

## A mod's own sites (the unsafe tier)

A manifest mod that holds `hooks.unsafe` may declare sites of its own in a `sites.toml` beside its `mod.toml`, in the
format above, read by the same reader, with the mods' rules ([unsafe.md](../../modding/unsafe.md#your-own-hook-sites-sitestoml-and-longshothooks)):
no `value`, `kind`, `module`, `point`, `within`, `fingerprint` or `require`, an entry holding only `fn`, `offset`,
`signature`, `signature_offset`, `guards` and `args`, the forms a mod may use, a worker site an event or a data rule. The build takes
the table of each mod whose code the player accepted as it is now (the hash the Mods tab keeps in the profile's `trust.json`;
`build-driver`'s `modsites::collect`, over `game_files::code_mods`), or that is observe-only (no acceptance), on or off, and hands them to the lift in the
list's order (`LiftOptions::mod_sites`; their ids, hashes and tables are in the lift's key, so a mod accepted, edited
or moved lifts again, and none changes nothing).

The lift places them after the game's own sites (`sites::modsites::place_mods`), **each mod whole or not at all**:
each site is where its entry for the build says (its signature, when it has one, checked there), or found by its
signature in main's code, exactly once; its guards are checked; it is placed by the same `place` as the game's, against the lift. One
that does not resolve or fit, or meets a site of the game's at a branch (one per branch), an instruction it replaces
or a jump, or a function the host wraps, leaves the whole mod out with why: the mod's failure, never the lift's. A
mod's site is a numbered slot of the game side's pool, placed as the site `modsite.s<k>`: its hook tests
`hos_site_on_modsite_s<k>` and calls `hos_site_fn_modsite_s<k>`, a trampoline that calls `hos_modsite_call(c, k)`, and
a data rule reads `hos_modsite_value_<k>` (`game_sites::modsite`, whose `build.rs` makes them). Sites of several mods
at one point (function, form and offset, one thread, neither a data rule, their registers read one way, at most 8
together) share one slot and one hook. A row naming one of the game's sites (`site = "items.pouchAdd"`) takes no slot:
the build checks this build places that site as a callback site that is not an outcome site on a worker thread.

A mod's table may also have `[[function]]` rows, the functions of the game it calls
([unsafe.md](../../modding/unsafe.md#calling-the-games-functions)). Each is found as a site at an entry is, must be the
entry of a function the lift made, and places nothing: the lifted code is the same with or without it.

What became of each is `gen/mod_sites.txt`, which the build puts in the game folder with a whole-mod line (`*`) for
each mod it left out before the lift: a line a site, tab-separated, `mod, hash, site, slot, thread, shape, at,
can_return, rule, args, engine, note` (format 2); and a line a function, `mod, hash, name, call, function, args,
returns, note`. The game reads it at its start (`api::services::hooks`): its slots'
arguments, and for the Mods tab ("Waits for a build", "Not available for your game version" with the note).

## How a site is placed

At lift time, after the lift has found the game's functions:

1. **Read**: `site_table::load` reads `game/sites/sites.toml` and the built-in mods' `game/mods/*/sites.toml`, each row
   as main's build has it; a built-in mod with no place for a required site in it is left out whole (the lift says so).
   A build the tables do not support, or no sites: nothing is placed, and the functions are lifted as they are. Those
   with no entry for the build are found by their signature alone (`sites::find_unlocated`), as above.
2. **Resolve**: each signature is looked for in main's code as the lift translates it (after the ExeFS patch mods are
   written into it). It must be found **exactly once**; zero or several places stop the build, naming every such site and
   up to four places, and, for a signature found nowhere, its nearest misses: the places where all its words but one
   match, and which word differs. A site at an `offset` `within` another's function is placed with that one. A hook is never
   placed by guess.
3. **Locate**: with the lift's functions, each site found by an [anchor](#anchors) or a [fingerprint](#fingerprints),
   exactly once, or the build stops naming what it found.
4. **Check against the lift**: the function found must be one the lift found, and the one the entry's `fn` names; an `after`
   point must be a plain instruction of it (a branch has no "after" inside the function: pick the instruction before it
   and test the branch's condition in the callback, as text speed does with the letter count). A rule's value must be
   a `[[value]]` (or `[[table]]`) of the rule's type, or the game would not link.
5. **Edit**: the placed site (`sites::Placed`) becomes its form's code as mid IR (`edits::site`), planned with the
   function's other edits (`edits::plan_edits`) and written in by the function builder at the instruction it belongs
   to, never by matching lifted text. A site whose instruction is lifted in several functions (code they share) is in
   each. A point inside a loop is reported in the lift's output: the hook runs each time round and needs a
   measurement.

The lift prints a line per site, its function, form and point, and how it was found (`[by signature]`, `[by signature;
point: the call to f_80733620, +1 instruction]`, `[by in physics.driveTargetOther's function; point: ...]`), then a
summary: `hooks: 132 site(s), each found exactly once and placed (130 by signature, 2 by an anchor in the function)`.
`gen/edits.txt` lists each function the edits change, its edits' key and what changes it.

The hook itself (the camera's lens, for one) does what this C would:

```c
if (hos_site_on_camera_lens) hos_site_fn_camera_lens(c);    /* the state synced with c around the call */
```

### Why a build stops here

| The lift says | Why | What to do |
|---|---|---|
| `<site>: not found` | this game's code differs at the site: another game version, or several ExeFS patch mods together (one alone is refused before the lift, below) | turn the code mods off; for a new game version, find the site again (below). The nearest misses say which word moved |
| `<site>: found N times` | the signature is not specific enough in this build | add a word, or unmask a field |
| `its point, ...: found N times in f_...` / `not found in f_...` / `no number N` / `not the N it expects` | the anchor matches other than once in its function, or other than `of` times | an `ordinal`, a slice (`from`, `to`), or more `words`; for `of`, check the function again |
| `the fingerprint matches N functions` / `no function passes the fingerprint; nearest: ...` | the fingerprint's tests do not tell one function apart | another test (a call, a string), or the failed test fixed |
| `it names <site>, which does not resolve` | the site waits on another that stops | that one first |
| `its signature finds f_..., the table names f_...` | the signature (or `within`, or the fingerprint) found a unique place, but in another function than its entry's `fn` | the entry or the signature is wrong for this build |
| `no place in build ..., which the core's other sites name` | a required site of the core's has no entry for a build the others list, and no signature to find it by | its entry, or `require = false` in its row |
| `hooks: system/<name>: left out of this build, the mod held back: ...` (not a stop) | a built-in mod's required site has no place in this build | its entry (`mod sites port`); the game says so in the Mods tab |
| `... is a cbz, not a plain instruction` | the form needs another kind of instruction there | another form (`before`, `branch`), or the instruction before |
| `... no [[value]] of the rule's type` | the core's file has no value for the rule, or one of another width; for a rule over a table, no `[[table]]` | add it, of the template's type |
| `<site>: its slot at ... is not in main's data` / `... holds ..., which is not a function the lift found` / `its slot holds f_..., the table names f_...` | a `vslot` site's vtable or slot is not this build's | find the vtable again |

## Named locations

The game side's Rust that calls one of the game's functions or reads one of its data (a global's slot, a vtable it
compares, a string it hands the game) names it, and the core's `game/sites/sites.toml` says where it is in each build,
in `[[location]]` tables after its sites:

```toml
# game/sites/sites.toml
[[location]]
name = "items.pouchAdd"      # (a function: the lift checks it is one it found)
builds.e0f3ccfa = { fn = "f_8xxxxxxx" }

[[location]]
name = "flags.manager"       # (a datum: the lift checks it lies in main's data, outside its code)
builds.e0f3ccfa = { data = 0x8xxxxxxx }

[[location]]
name = "ui.textBoxText"      # (a field: its offset in one of the game's structs, never checked against the image)
builds.e0f3ccfa = { field = 0xf0 }
```

| Key | What |
|---|---|
| `name` | dot-separated words, as a site's; its line in `game/crates/game-core/src/locations.rs`'s `locations!` list is `<ident> = "<name>"` (the ident is the name with dots made underscores) |
| `builds.<id>` | where it is in that build: `{ fn = "f_<address>" }`, a function the lift found, or `{ data = <address> }`, a guest address in main's module outside its `.text`, or `{ field = <offset> }`, a field's offset in one of the game's structs (1 to `0xfffff`) |

The Rust reads each through `game_core::locations::Location` (`.addr()`, `.func()`, and `.field::<T>()` for a field,
a `mem::Field` at its offset or `None`; `locations::fields([...])` reads several and names the ones a build lacks). The lift checks every location the build
has (`builder/crates/sites` `named`): one the game's list does not have, a function the lift did not find or a datum in
main's code stops it, naming each, as a signature not found does; the addresses go into `gen/locations.c`
(`hos_locations_resolved`, the game module's `a64_locations_resolved` through its table, written for every build: none, NULL). A build a location has no entry for has 0 for it, so
what needs it is off there. The builder, which runs no game, knows which locations each supported build has from the
same tables (`game_sites::named_in`): `version-info` judges a release's features as a game of the supported build would
([mod packs](mod-packs.md)). A field is no address, so the lift checks only its range, and the fake game gives a build's fields the table's own
offsets (`locations::fake::set_fields`, from `game_sites::NamedKind::Field`). Since 0 means "no entry", a struct's
first member (offset 0) can have no `field` row; and `.field()` reads anything above `0xfffff` (a function's or a
datum's address, asked by mistake) as none. The struct layouts the game side declares as a whole stay in
`game_core::layout`, beside what reads them. A field row is for an offset read on its own, which a build may move.

The host's C reads a few by their names too, through `hos_locations_resolved` (each still has its line in the Rust
list): `thread.wrapperEntry`, `thread.coreTlsKey` and `thread.coreTlsOwner` (`host/hos_thread.c`'s CPU pinning: the
game's thread wrapper and its core cache). No game
address of a build is written in the host's C for these; a build that names none leaves that code inert.

`turf.sceneManager` and `turf.resourceVtable` are still in the list, from the grass system mod's per-area turf profiles;
those are gone (the simulated turf is the renderer's, `gpu/vk/settings/sim_turf.cpp`), and nothing reads the two now.

## Adding a site

1. Find the function and the point, and the instructions there ([reverse engineering](reverse-engineering.md): the code
   index, the function-hit trace and the write-watch take a behaviour to its function and instruction): `gen/functions.txt` in your work folder names each
   function's unit, the unit's `.ll` holds `f_<entry>`, and `longshot-builder dev decode <hex word>` prints an instruction as
   the decoder reads it (the words from `image/image.bin`). All of it is made from your dump: it stays on your PC.
2. Write its row in `game/sites/sites.toml`, or its built-in mod's `game/mods/<name>/sites.toml`, with its line in
   `builder/crates/sites/tests/site_owners.txt` (where its feature's other sites are: that order is the order of hooks at
   one instruction), and its entry for the build (`builds.e0f3ccfa = { fn = "f_...", offset = ... }`). Find the function
   with a short signature. Find the point with an `offset` when the signature covers it, or with an [anchor](#anchors)
   when it is a call, a virtual call or a string and the signature would have to borrow words from elsewhere in the
   function. A site in a function another site already finds says `within` that site instead of repeating its words.
3. Check it: `longshot-builder dev lift --work <work folder> --repo <checkout> --exefs <work folder>/exefs` places every site as a build does and prints a line per site
   saying how it was found, or stops naming what did not resolve ([below](#why-a-build-stops-here)); with every other
   function's key unchanged it lifts only the units the new site touches. Without a lift, `longshot-builder dev sites --image
   <work folder>/image --tables host/game` places the sites over the image's own discovery, a line each, and exits 1
   naming any that does not resolve or fit, as the lift would stop.
4. Its flag and slot are made from its row. For a core feature's site, name its callback in the row (`engine =
   "hos_site_<what>"`, installed at start by `game_core::engine::install`); a site a service sets at run time, or a built-in
   mod's own, has none. A site that changes the outcome on a worker thread must be an engine feature's (the reader stops
   otherwise), and is an outcome site from its keys alone.
   The callback is a `fn(&mut SiteCx) -> i32`: it reads and writes the registers `args` names through `cx.guest()`
   (by the names in `game_core::layout`, never a number), and returns the site's answer (0 where its form takes none). A
   system mod's handler goes through the API (`hooks.unsafe`). A host feature whose state is the host's C (the
   renderer's, the NVN layer's) keeps its callback in C, `int hos_site_<what>(Ctx *c)` declared in `host/game_host.h`,
   and the core installs it as a `Handler::C` (`host_sys::sites`, listed in `game_core::engine`): the zstd decode's
   (`host/hos_zstd.c`), and the present's (`host/nvn_native.c`, `host/hos_thread.c`;
   [below](#the-present-and-the-output-preview)).
5. After a lift, read the hooked function: `gen/edits.txt` names it and what changes it, and its unit's `.ll` holds
   it (a `return` site's wrapper `f_<entry>` and its body `f_1<entry>`). It is lifted code: it stays in your work
   folder, on your PC.
6. If the change ran after a branch, the site goes on the instruction before the branch and the callback tests the
   branch's condition.
7. The [parity gates](parity-gates.md) before the pull request: gate 2 (speed, the `measure` skill: the build against
   `main`, inside the 2% band) and gate 3 (behaviour: a scripted run through the control bridge on a fixed save, map,
   position and changed flags as on `main`).

### The present and the output preview

Host code never asks which guest call reached it (an HLE matching `x30`, the return address, against an address of one
build): the call point is a site, and its callback is the host's. The game's present and the output preview's window swap
([#1859](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/1859)) are the core's `present.*` sites, their state
in `host/nvn_native.c`:

| Site | Form, at | What its C does |
|---|---|---|
| `present.eventPoll`, `present.eventPollLoop` | `replace` of the present's two `blr x8` to `nvnEventGetValue` (f_805902c0) | with the render thread (Threaded rendering, `RX_VK_ASYNC`; `HOS_PRESENT_NOWAIT` when set), answers 1 at once; otherwise makes the call (`hos_site_present_event_poll`) |
| `present.pollSleep` | `before` the poll's `bl SleepThread` | marks the thread's next sleep as the present poll's, for the FPS counter's Breakdown; `HOS_SLEEP_LOG=1` logs the first three (`host/hos_thread.c`) |
| `present.queueWait` | `before` f_834a3060's `bl ReceiveLightMessageQueue` | on the presentation thread, while the preview watches, marks its next receive as the idle wait the swap waits for |
| `present.preAcquire` | `before` the instruction after f_81207a50's `bl WaitEvent` (x19 the receiver) | publishes the preview window at an idle acquisition, or swaps the stock window back: the owner's window and textures, and the framework's graphics flag (+0x549), the framework's slot from the named location `present.framework` |
| `present.windowMade` | `replace` of f_8114e4f0's `blr x8` to `nvnWindowInitialize` (x0 the window, x19 its owner) | makes the call, then records the owner of a 1280x720 window of three textures |

An SDK function the lift reaches through its PLT (`SleepThread`, `ReceiveLightMessageQueue`, `WaitEvent`) is no
function the lift calls plainly, so its call cannot be replaced: the site is `before` the call, and leaves a mark on its
thread that the SDK function's HLE, the next thing that thread runs, takes. `host/tests/present/sites.c` checks the
rows, the installs, the callbacks' logic, and that no host C names those return addresses.

## What a site costs

- **At play**: a dormant site (its flag 0) costs one byte load and a branch the CPU predicts. A subscribed one adds an
  indirect call with the context. An inline rule costs its value's load and a branch, and its arithmetic when on, with
  no call. `entry` and `return` leave the function's body as lifted (a `return` site adds one call, the wrapper's, which
  the compiler may inline); a site inside a function syncs the guest state with the context at its hook, as any call
  out of the function does.
- **At build time**: the resolver reads main's code once and searches it once per signature; an anchor is searched in
  its function alone; a fingerprint's calls, strings or words are one more pass over the code each. It runs right
  after discovery, which takes about two seconds on the game; the sites' own share is not measured apart.
- **What builds again**: the site tables (with the core's values and tables, whose symbols the lift writes) are in the
  lift's key, and each function's edits in its own key
  ([the builder](builder.md#the-lifts-cache)), so a table changed lifts and compiles only the units of the functions
  whose sites changed. A change to the game side's Rust (`game/crates/`) alone lifts and compiles none of the game's
  units again.

## ExeFS patch mods

A mod's ExeFS patch file ([mods](mods.md)) that writes the code a site is found by (its signature's words) or hooked at (the instruction of its
point; a function's first for `entry` and `return`), or that makes its signature match a second place, would stop the
build. It is refused instead, when the read stage collects the patch files (build-driver's `clashes::refuse`): its
kind is `refused`, its note names the site, `exefs_patches.txt` and the Mods tab say so ("cannot be applied", with the
note), and the other files apply. Each file is checked on its own against the code as the game ships it; files that
stop a site only together still stop the lift, whose message says to turn the code mods off. The check covers what the
code alone finds: each signature's words, guards and point, and a site at an offset `within` another's function.
A point by an anchor, or a function by a fingerprint alone, is found only in the lift, which checks them there.

## Not yet

- Templates that read a table: added with their first users.
- Code after a call as a form of its own (today `before` the instruction after the call, when nothing else jumps there).
- An operand swapped for one instruction as a form of its own (today a `replace` site whose callback does the
  instruction's work with the host's operand: `anim.loop*`, `steer.rate*`).
- The core's own entries for a new build by a tool: `Longshot.exe mod sites port` writes a mod's (signatures first,
  then the last build's code grown into a longer signature); the core's anchored and fingerprinted sites still need a
  person, and the fingerprints' tests are what such a tool would match.

## What is done another way, and why

The output size (the Insert menu's Output resolution) and the gameplay HUD's wrapper were the builder's hand patches
(`edits::patches`) until they became sites of the core's table: `output.*` (engine sites, their callbacks in
`game_core::output`, Rust over the host's `hos_output_size` and `hos_rt_pool_size`, the pool's size the host's policy with
the sun shadows' grant; `output.nativeRebuild`'s the host's C, `hos_defer_native_output_rebuild`, whose state is
`host/nvn_native.c`'s) and `hud.screenUpdate` (a `wrap` site). No inline rule form writes what they write, so they are
engine sites, not rules. Everything below is a mid IR edit too, written by the same function builder over the same host
ABI, but not as a site of the table:
- **Boot and a thread's entry** (`host/hos_main.c` `call_guest_args`, `host/hos_thread.c`): they start the game's code on
  a fresh stack, before anything a `game_call` needs exists. Every other call the host makes into the game's functions
  goes through `game_call` (`host/game_call.h`, which `guest::call` and `game_core::call` reach through `host-sys`), or
  `game_call_more` where it needs x8, its own LR or s0 and s1 back.
- **The button prompts' textures** changed while the game runs (the Button prompts system mod, `game/mods/prompts`):
  they are GPU data in a memory pool the game makes over its texture file, and no guest code reads them where a site
  could sit. The host's NVN memory-pool HLE (`host/nvn_native.c`'s `nvnMemoryPoolInitialize` and
  `nvnMemoryPoolFinalize`) tells the mod of each pool as the game makes and finalizes it (`game.h`'s
  `game_prompts_pool`, `game_prompts_pool_gone`), and the mod knows the textures' pool by bytes no run writes. The
  texts' icons are sites: the core's callbacks on `text.boxDraw`, `text.boxLayout` and `font.glyphRender`
  (`game_core::prompts`) rewrite a text box's button codes and find the prompts' font where FreeType reads it.
- **A mod's PNG on the game's map** (`map.layer.file`): the host makes it a texture as the NVN layer makes the game's
  (`host/nvn_native.c`'s `hos_ui_texture_make`: a pool of guest memory of its own, which the renderer reads and
  watches as the game's, the texture registered in the game's texture pool past its own descriptors), and the core's
  map pictures bind its id on the place icon's panes with the game's own bind (`map.paneBind`), as they do a game
  texture found by name (`game_core::map`'s `pictures/host.rs`).
- **The SDK's functions** are hooked by symbol (`edits::entry_hooks`, from `host/`'s `ENTRY_HOOK_SYM` lines), not by
  the table: they are found by name in every build.
