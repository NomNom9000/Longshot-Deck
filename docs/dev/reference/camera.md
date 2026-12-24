# Camera

How `longshot/camera`, `game.pause` and `longshot/ui`'s `hideGameHud()` work inside the game: where the view is read,
how a mod's view replaces the game's, how a rig turns the player camera, and how the game is held still. What a mod
sees is [Camera](../../modding/camera.md) in the modding docs.

| What | Where |
|---|---|
| The API: the view each frame, an override and its rig, the pauses and hides, the projection of a world point | `game/crates/api/src/services/camera.rs` |
| The game's half: the shared records the hooks read and write, the rig worked out at the view site | `game/crates/game-core/src/camera.rs` |
| The gameplay lens (`camera.lens`'s engine callback: the mods' field-of-view factor, events, camera zero's view) | `game/crates/game-core/src/camera/lens.rs` |
| The fields a rig writes (the player camera's angles and state, the projection's near plane), the lens's links | `game/crates/game-core/src/layout/camera.rs` |
| The pause manager and the 2D layer | `game/crates/game-core/src/pause.rs`, `game/crates/game-core/src/layout/pause.rs` |
| The mouse turning the player camera (Mouse camera: Native) | [`game/crates/game-core/src/camera/mouse.rs`](../../../game/crates/game-core/src/camera/mouse.rs) (its host half: [`host/mouse_native.c`](../../../host/mouse_native.c)) |
| The sites | `camera.view`, `camera.lens`, `camera.update` in `game/sites/sites.toml` |
| Disable camera centering (`camera.followYaw`, an outcome site: the follow camera's movement yaw skipped) | the camera-centering system mod, [`game/mods/camera-centering`](../../../game/mods/camera-centering) |
| The checks | `cargo test -p api` (the rig's options, its angles, the projection), `cargo test -p game-core` (the records, the layouts) |

## Reading the view

The free camera's view site (`camera.view`: camera zero's view, after the game's own camera update) calls
`game_core::camera::view_hook` with the game's eye and target, and `matrix_hook` once the frame's view matrix is written (the
12 floats at the view's +8: world to view, row-major 3x4, rows right, up and back). The lens site (`camera.lens`, the
projection's vertical angle outside events) calls `fov_hook`. The service reads none of the game's camera itself: the
sites hand it what they already hold.

The lens site is the core's engine callback (`game_core::camera::lens::lens`). Before it tells `fov_hook`, it multiplies the
angle of camera zero's gameplay view by the mods' field-of-view factor (`setFovScale`: each mod's, a live effect in the
journal, composed on the main thread into one f32 the callback reads with a relaxed load), held to 5 to 140 degrees.
Event cameras, other views and a broken link keep the game's angle, and s0 is written only when it changes. The Field of
view setting is a TypeScript mod over that call (`game/mods/fov`).

While a feature asks for it (`lens::keep_own`: Steady model detail in `game/mods/detail`), the callback first keeps camera
zero's projection (x20) and the angle the game gave it, before anything changes it (`lens::own_lens`); the snapshots the
game builds from that projection are then known by its address, not by their angle. A projection kept that the site sees
on another camera is let go.

Last, the callback opens the angle of every 16:9 camera (the camera's own ratio, +0x140), events' too, on a picture
narrower than 16:9: a picture of another shape adds to the 16:9 frame and never crops it (Metal Goose Solid's rule). The
game holds the vertical angle, so a wider picture adds at the sides with its ratio alone (`wide.*`), and a narrower one
needs a larger angle to keep the frame's width: `2 atan(tan(angle / 2) x (16:9 / ratio))` (`framed`). The ratio is the
widescreen mod's (`set_picture`, at its start; taken back when it stops). As it comes after the factor and an override's
angle, each says what the 16:9 frame shows and means the same on every screen; what `fov_hook` records is that frame's
angle, and `Services::project` opens it the same way. It is done before the game makes its projection, so the planes it
culls by are opened with what it draws; the camera's wall clearance reads the camera's own angle and is the game's.

The hooks may run on the game's job workers, so two records are shared, each under a sequence count: the view as the
hooks last saw it (the hooks write, the main thread reads) and the override (the main thread writes, the hooks read).
A writer takes the count from even to odd with a compare-and-swap, writes and makes it even again; a reader copies
between two equal even counts and drops a torn copy (`Last::Torn`: the API keeps the last whole view). A hook skips a
record another thread is writing; the main thread's writes wait, since they must land. A watch carries a generation,
so a hook in flight across a new watch does not write over its reset.

A view built within 250 ms (`LIVE_NS`) is the camera now; an older one means none (the title screen, a load), and
`camera.state()` is null. With nothing watched or overridden each hook costs two loads (`active`).

`Services::project` turns a world point into the screen through this frame's view, for the UI's world roots and placed
sounds. It takes the recorded matrix when it was recorded with the eye and its rows are orthonormal, else builds the
rows from eye and target; points nearer than 5 cm (`PROJECT_NEAR`) are not projected.

## An override and its rig

`camera.override(rig)` takes the claim `camera` (one mod at a time), starts from the game's view now and publishes an
`game_core::camera::View`. The view hook works the rig out each time the game builds its view, so a rig on Link follows him
with no frame of delay, and the site writes the rig's eye and target in place of the game's. The override is a live
effect in the journal: a stopped mod's is taken back and the game's view returns.

| Rig option | What the code does |
|---|---|
| `attach` | `"world"`: the eye is where the mod puts it (`setPosition`). `"player"`: the eye is Link's feet plus `offset` (x to his right, y up, z ahead; default 1.5 m up, at most 100 m each way), read at the view site with bounded reads |
| `look` | `"target"`: looks at a point (`setTarget`). `"fixed"`: by yaw and pitch (`setAngles`). `"input"`: the right stick turns it, 120 degrees a second across and 90 up and down at full tilt; the default with `attach: "player"` |
| `pitchMin`, `pitchMax` | the pitch limits, default -80 to 80, within -89 to 89 |
| `blendSeconds` | a blend in from the game's view, up to 5 s |
| `fov` | 5 to 140 degrees, written at the lens site in place of the game's angle; left out, the game's |
| `near` | the near plane, 0.01 to 10 m, written into the gameplay projection (below) |
| `drivePlayerFacing` | the player camera's yaw follows the view (below) |
| `collide` | the eye is kept out of the walls between it and its pivot (below) |

`camera.follow(view, actor)` attaches the eye to an actor in Link's place: its feet and facing are read the same way.
When the actors' list no longer has it, the rig is marked gone and the game's view is drawn from then on.

### The near plane

The lens site's register x20 is the camera's `sead::PerspectiveProjection`: its near plane at +0x98, its angle at +0xa0
and its dirty byte at +0x8 (layouts in `layout/camera.rs`, read from the code). `near_hook` writes a rig's near plane
there and sets the dirty byte so the projection builds its matrix again; the game's own value is put back at the first
update with no rig asking. A projection other than the one written (a new camera) is never written back.

### Driving the player's facing

The player camera (`camera.update`, x0) holds its pitch limits at +0x178, pitch at +0x18c, yaw at +0x1a4 and state at
+0x204 (3 while it follows Link, 4 while the player turns it). With `drivePlayerFacing`, `facing_hook` sets that yaw at
`camera.update`'s entry to the view's, less the offset the game's own views showed between the two (taken as a
multiple of 90 degrees within 20 degrees of slack), so the left stick walks Link where the view looks. It does this only
while the player camera is the view (state 3 or 4) and the offset is known.

The same site is where the native mouse look (`game_core::camera::mouse`, its host half in `host/mouse_native.c`) turns the
camera with the mouse. While a rig drives
the yaw, `facing_hook` returns true and the mouse look leaves the camera alone; when the rig lets go, the mouse look has
missed updates for more than 150 ms and starts again from the camera's angles, not from where the mouse left them.
A map's load does the same: while the map loads (or at the update that sees the map's name changed, a load over
between two updates), while its arrival's events play and for 30 updates after them, the camera's angles at each update
are the mouse's start (its motion still turns them). The player camera is the same object across a load and keeps its
yaw in the map's own frame, so the angles the mouse held in the map left would point another way in the new one; this
way the new map's camera stays where the game put it, behind Link (#1728). An event
with no load (Navi's words as Link walks) leaves the mouse's angles held.

### Colliding

A colliding rig asks a ray each frame on the main thread (`collide_step`) from its pivot (`View::eye_and_pivot`;
Link read now for a rig on him) to its eye plus 0.2 m (`COLLIDE_CLEARANCE`), through the [world's rays](world.md#rays). The answer of
the last ray is its reach: the eye is pulled in along the line to stay 0.2 m in front of what it hit, and at least
0.1 m from the pivot. A ray not answered in 4 frames is cancelled and asked again. So a wall is felt a frame or two
after the eye reaches it.

### Roll and the lens

A rig's roll turns the view's right and up rows about its back row where the view site writes an override's matrix
(`debug.rs` `mod_view`, `camera::rolled`): the matrix the frame is drawn with is the rolled one, so culling, the
recorded matrix the mods' world roots and projections read, the World UI and the upscalers' motion all follow it.

A rig's lens is not put on the game's projection object: the game culls with that, and a lens must not narrow what
it culls by. It is put on the projection's rows 0 and 1 in the registers at the three jitter sites (`jitter.view*`,
`engine.rs` `lens_rows`), where the game copies each view's projection into the buffers the draws read, before the
upscalers' jitter is added: each row scaled by the zoom and its third lane moved by the zoom times the point, so the
point is drawn in the middle (`camera::lensed`). Only the gameplay view's projection is changed: one whose w row is
`0 0 -1 0` and whose row 1 lane 1 is the cotangent of the half-angle the lens site last built the gameplay projection
with (`camera::lens_angle`, within 1 %); a shadow map's or a portrait's is left alone. While no lens is on, each
jitter site costs one load. A game run (2026-11-30) took 2 x 2 tiles and the whole view at once: the tiles put side
by side are the whole view's geometry, row 0 the top (clip space's y is up), each at the output's size; the game's
screen-space lighting (its light shafts, its bloom) is worked out per tile, so it differs at the seams.

### Not yet

- A rig attached to a bone (Link's head for a first-person view): there is no known bone-matrix layout and no site
  after the skeleton update.
- Hiding Link's head for first person while keeping its shadow: `actors.setMaterialVisible` hides his hair and face
  materials through the game's own switch, which is the model's, not a view's, so very likely its shadow too
  ([hiding a part of a model](actors.md#hiding-a-part-of-a-model)). A small `near` (about 0.2 m) keeps the inside of the
  head out of view.

## Pause and the HUD

Both are asked for and given back on the game's main thread at the acquire phase, counted over all mods (32 pauses and
32 hides at most, `HOLDS_MAX`): the first hold asks the game, the last release gives it back. Each is a live effect. With
no mod holding either, nothing here runs. Each feature is offered only on the game build whose layouts are known
(`game_core::pause::features`); elsewhere `has("game.pause")` is false.

### The game's pause manager

The pause is the game's own pause manager, the one its pause menu, its loads and its events ask. A pause is asked for
by its type's name hash and counted; while a type's count is above 0, the systems its row of
`System/CombinationDataTableData/Default_engine__system__PauseConfig` marks stop (actors, effects, timers, sound,
events, the UI's update). The manager holds its count of types at +0x00, their entries at +0x08 (0x20 bytes each,
sorted by hash, the rows they stop as a 128-bit mask at +0x0c and the count of requests at +0x1c), and the rows' hash
table at +0x10/+0x18 with its capacity at +0x24. A reader (f_80428cc0) ORs the masks of the entries with a count and
tests a row's bit.

`game.pause()` takes `DebugPause`, the developers' own type: it stops the actors and the timers and keeps the 3D drawn.
It also stops the game's camera, which would leave an override nothing to write into, so while a mod holds it
`DebugPause`'s `Camera` row bit is cleared in the manager's copy of the row and put back after the release (as the
game's own `ClickPause` has it). `longshot/game`'s `paused` event reads the same manager: the pause menu's types
(`PreGamePause`, `GamePause`, `PostGamePause`) and the game over screen's are what its `game` means.

### The HUD

`hideGameHud()` hides the game's 2D layer (`Layer2D`) through the event action `OneShotSetLayerVisible` (f_82959180),
which takes the layer's lock and sets bit 0 of its flags; the layer's state before is put back after. It hides
what the game draws on that layer; the pause menu and its Map page still show. The game has more 2D layers, each with
that name, and the action takes the first; the minimap, the text boxes and the ocarina screen are not drawn on it.
While a hide is held (`game_core::pause::hud_hidden`), the screens' update leaves them undrawn as the HUD toggle does
the HUD (the widescreen mod's `hud_update_begin`, which does this with the mod off too): the screen's projection is
collapsed for the update and put back after it, so nothing of it is kept, and the update's input still runs. The
screens are told by vtable (`MOD_HIDDEN_VTABLES` in the widescreen mod's `layout.rs`): the text box
(MessageDialogScreen) and its speaker's name (UIDemoNicknameScreen), the message screens (UIMessageInGameScreen,
UIMessageDemoScreen, UIBalloonMessageScreen, UITalkScreen) and UIOcarinaScreen. The pause menu's map (the minimap's
screen), the conversation log (UIMessageLogScreen01) and UISystemWindowScreen are left alone.

The conversation log (UIMessageLogScreen01) is drawn on the hidden layer, and so is its backdrop: a picture of the
screen the log takes as the player asks for it, before the log shows. Opened during a hide the log would show nothing,
and its backdrop would stay black until it was opened again with the HUD shown. Letting the layer go as the log shows
is too late for the picture (seen in the game, both at the acquire phase and in the log's own update), so the layer is
let go for the whole conversation: the log's screen updates through it, the log open or not, and the widescreen mod's
wrap hands each screen's vtable to `game_core::pause::hud_screen_updated` while a hide is held. `hud_frame` lets the
layer go at the acquire phase while the log's screen updates, as the game last asked for it, and hides it again once
the screen has had no update for 200 ms (`MESSAGE_LOG_GONE_NS`, as the menus' screens are told closed). Meanwhile what the HUD draws on the layer is left
undrawn screen by screen: the gameplay HUD (the HUD toggle's screens), the HUD's other screens while the layer is let
go (`CONVERSATION_HIDDEN_VTABLES`: the lock-on, the counters, the timer, the item pop-up, the tips, the pointer, the
enemy's name, the cutscene's skip prompt), and the log's screen itself while it is closed or closing
(`MESSAGE_LOG_FLAGS`' `MESSAGE_LOG_SHOWN` bit clear, or `MESSAGE_LOG_STATE` closing): it draws the text box's button
guide ("Hide", "Conversation Log") then.

### The lock-on cursor

`setHudVisibility("lockOn", false)` (`longshot/ui`, `ui.hud`) hides the lock-on cursor alone, the rest of the HUD as
it is. The camera service publishes the newest request of every mod's (`game_core::hud::lock_on::hide`, on the main
thread); a mod's stop gives its request back. The cursor has two parts, each hidden where the game draws it:

- **The four arrows** round the target are effects of the attention system's own (the system `player.attention` names),
  drawn in the 3D scene, so `hideGameHud()`'s layer never had them. Its update works out each frame whether its cursor
  is hidden, a flag in a register, and gives the cursor's effects alpha 0 while it is set and their fade otherwise. The
  site `hud.lockOnHidden` is an inline `or_u32` rule ([hooks](hooks.md#inline-data-rules)) just after that flag is
  final: while the value `hud.lockOnHidden` (`hos_hud_lock_on_hidden`, host/game_host.c) is 1, the flag is set, so the
  game hides its own effects as it does when it hides the cursor itself, on whatever thread the update runs, with no
  call. Nothing else reads the flag: the lock-on, its camera, Navi and the cursor's positions (what
  `QueryAttentionSystemLockOnCursorInfo` answers) are the game's. The effects are kept and their fade goes on, so a
  release shows the cursor where the game has it at once.
- **The 2D screen**, UIAttentionLockOnScreen, is undrawn as `hideGameHud()`'s screens are: the widescreen mod's update
  wrap collapses its projection for the update while `lock_on::hidden()` (`LOCK_ON_VTABLE`), the mod on or off.

`has("ui.hud.lockOn")` and the element need both sites placed, `hud.lockOnHidden` and the update wrap `hud.screenUpdate`
(`lock_on::available()`): a build without either refuses the element (`NotAvailableError`) rather than hide one part
alone.
