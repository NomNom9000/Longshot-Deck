# Input

The game sees one Pro Controller on Npad No. 1. [`host/nn_hid.c`](../../../host/nn_hid.c) builds it by merging every
source: SDL controllers, XInput, the keyboard and the mouse. The bindings map physical button positions to game inputs.
Player-facing controls are in [Settings](../../user/graphics-and-controls.md).

## Bindings

The bindings are the game's. [`game/crates/binds`](../../../game/crates/binds) is the table (which gamepad inputs and keys
press each control) and its rules: the defaults, what a rebind takes from other controls, Sprint's layout and the Layout
presets. `longshot-game` keeps it beside the settings (`settings_now.rs`), reads it from the file's `pad_<name>`,
`key_<name>`, `sprint_auto_bind` and `key_layout` lines, and writes them back with every change, so nothing has to report
that the bindings moved. Turning the Sprint row on or off, choosing a Layout preset or a Keyboard layout and Reset to
defaults are changes of it like a rebind. Auto uses the first controller's detected type. The Switch layout puts A on the
right, and the PC layout puts A on the bottom. When the controller changes, the automatic layout updates the live
bindings. A saved manual layout or face-button binding keeps its choices. A start changes none of them, but for the
Keyboard layout's: Windows names a letter key by the letter the system's keyboard puts on it,
so the default keys (W A S D and those about them, written by a US keyboard's places) move to the same places on the
keyboard the row names, a key the player chose staying, once the launcher's file is read. Auto is the keyboard of the
game's window (`hos_keyboard_layout`: the layout of the thread owning it, which Windows may keep apart from the app the
game was started from): until a window of the game's is in front the file's keys stay, then the game's frame lays them
out (`keyboard_when_owed`). The start writes `key_layout` and only the lines the next start would read otherwise (a key line the file held at a US
default, a default left empty; each start lays the defaults out from `key_layout`), so a default changed later still reaches the player. A default a layout left empty (a key of the player's at its new place) is remembered in `key_vacated` (a bit per slot, cleared by any edit of the slot), and a later layout without the clash gives it back. The Insert
menu's W A S D, Q and R are at the same places, and the renderer repeats the four moves held (`MkwUiOutput.moves`). On
Linux the keys are read by their place (`host/posix/display_sdl.c`) and the row is hidden: the default keys stay at
QWERTY's places whatever it names (`keys_by_place`), a choice made on Windows kept for that profile's next start there.

The host only reads: `host/nn_hid.c` copies the table when `game_binds_generation` moves (`game_binds_read`), and a read
of the controllers keeps the copy it began with. Sprint's row and Toggle are in the copy, published with the bindings
they go with. The renderer and the button prompts ask for single slots
(`game_binding`).

The In play controls (`act_*`, `HOS_KEY_ACT_*`) are outside the sharing rules, as the ocarina's notes are: an input can
be one of them and a Switch button at once. At each read `act_step` (`host/nn_hid.c`) hands the inputs bound to them to
`game_in_play_input`, and [`game_core::in_play`](../../../game/crates/game-core/src/in_play.rs) decides what a press is
as it goes down, from whether Link is in play, the prompt shown and the game's Swap Jump Controls. The press keeps that
meaning until it is let go. An input taken this way never presses its Switch button, and the button it presses instead
goes in after the Toggles. `action_prompt.rs` moves the game's own prompt to the face button that does it, and the ring
shows that control's first input, a shoulder button or a key too, in the place of the game's button
(`in_play::ring_input`). While Link carries something, the input that picks up is the game's A, unless it also puts away
and what he carries goes back in the bag (a Bombchu). The hints along the bottom of the screen ("Dive", "Put Away", "Set
Down") show the input that presses their button in play (`prompts.rs`, `in_play::hint_input`). For a roll beside
something, the site `player.doAction` has the game find nothing there while the press lasts; no game memory is written.
With none of them bound the game side is not asked. The control bridge, scripts and recordings give Switch buttons and
pass these controls by, so testing them takes a controller or a keyboard.

| Source | Code | Notes |
|---|---|---|
| SDL controllers | [`host/pad_sdl.c`](../../../host/pad_sdl.c) | Read by the builder (`build_core::pads`, SDL3 in the builder) for every start it makes, confined or not, over the pads slot; the game's own SDL opens none then, so no pad is read twice. Its own thread polls every 4 ms (on Linux, the window's thread). Also motion and rumble |
| XInput | `nn_hid.c` | Polled only while SDL has no controller open (`HOS_XINPUT=1` polls it always), and beside SDL's in Windows' Xbox mode (`xbox_mode_on`, asked of Windows once a second): there a controller's input goes only to the window in front, so the builder's SDL reads it at rest and the game reads XInput itself (#3399). On a thread of its own (`xinput_main`): every 2 ms while a pad is there, every 100 ms while none is. Never on the game's thread: asking an empty slot is slow, and the game hitched once a second for players with no controller |
| Switch 2 Pro Controller | [`build_core::switch2`](../../../builder/crates/build-core/src/switch2.rs) | Windows, USB and Bluetooth LE. Over USB, read by the builder through WinUSB (its vendor interface: start-up, calibration, the NFC reader) and HID (its reports, rumble); over Bluetooth ([`switch2::ble`](../../../builder/crates/build-core/src/switch2/ble.rs), WinRT) through its GATT service: paired with this PC when SYNC is held, woken by any button after, the same commands, reports and rumble (no NFC reader). Either way given to the builder's SDL3 as a virtual gamepad with an accelerometer and a gyroscope, so it reaches the game as any of the builder's pads, motion and rumble with it; one controller on each link. `HOS_SWITCH2=0` leaves it to a bridge program |
| GameCube controllers, through Nintendo's adapter (WUP-028) | [`build_core::gamecube`](../../../builder/crates/build-core/src/gamecube.rs) | Windows, the adapter on WinUSB (Zadig) only. SDL reads the adapter through libusb alone, which the SDL3 we ship has not, so the builder reads it through WinUSB itself (found as libusb's WinUSB backend finds a device: `build_core::winusb`), starts it, and gives each controller plugged into its four ports to the builder's SDL3 as a virtual gamepad named "Nintendo GameCube Controller" (no motion; rumble on a wired one with the adapter's grey plug in). The face buttons keep Nintendo's names (A is the game's A), Z is R, the triggers ZL and ZR; it has no L and no Minus. Its `longshot: gamecube:` lines are in the game's `longshot_log.txt`, and one says so when the adapter is still on Windows' own driver. `HOS_GAMECUBE=0` leaves the adapter to Dolphin or Delfinovin |
| Steam Input | [`host/steam_pads.h`](../../../host/steam_pads.h) | Under Steam, Valve's pads are opened too; while Steam's stand-in pad (one with a Steam Input handle, or 28de:11ff without one) is open they give only their motion. The Steam Deck's built-in controls stay ignored |
| Motion behind Steam Input | [`build_core::hid_imu`](../../../builder/crates/build-core/src/hid_imu.rs), [`host/hid_imu.h`](../../../host/hid_imu.h) | Linux and Windows, confined or not. While Motion controls is on, the builder reads the controller behind Steam's stand-in pad from its own HID node (Linux: hidraw; Windows: cfgmgr32 and the HID class driver's ioctls, which Steam's overlay doesn't hide), beside Steam, and hands its motion to the game in each pads snapshot (`game_builder_hid_imu`): the Steam Deck's built-in controls (their sensors turned on, the setting put back), the Steam Controller (2026) on a cable, over Bluetooth or through its receiver (its sensors turned on when Steam's layout leaves them off, the IMU mode setting alone, and never turned off again, since Steam sets that setting with each layout it applies; `HOS_STEAM_CONTROLLER_IMU_ON=0` leaves them), and the DualSense (and Edge) on a cable or over Bluetooth (read only). Up to four such controllers are watched at once, and the one whose own buttons or sticks moved last is read; the stand-in pad's ids, which drift from their controllers after a reconnect, decide only before any has moved. Beside a pad SDL reads the sensors of, the reader's controller is read when its own input is the newer and it is not a pad SDL reads too: the builder names the pad SDL opened on the reader's node, so a second controller of one kind is told apart by its node (`hid_imu_over_pad`). The game keeps each controller's learned gyroscope bias by the builder's device id, which changes when another device is given the node (Linux reuses `/dev/hidrawN`): the node's count of devices while the reader looks, and the device's own identity (Linux's `HID_UNIQ`: a Bluetooth address, a USB serial) while it doesn't, as with Motion controls off. The log's `pads: motion: ... found on` line gives the id. A family is its ids, its report's parser and its kill switch (`HOS_DECK_IMU`, `HOS_STEAM_CONTROLLER_IMU`, `HOS_DUALSENSE_IMU`) |
| Keyboard, captured mouse | `nn_hid.c`, [`host/mouse_native.c`](../../../host/mouse_native.c) | Only while the window has the focus. Mouse motion drives the right stick, or with Mouse camera set to Native turns the cameras' own angles: the camera that follows Link, the aim, the locked-on aim, Z-targeting and the stick-turned cameras ([below](#the-native-mouse)) |

Controllers also count while the window is in the background when Controller in background is on
(`HOS_INPUT_BACKGROUND`).

Controller software can also send the game *keys*: Steam Input's Desktop Layout, active over a game launched outside
Steam, sends a pad's A as Enter, B and Menu as Escape and View as Tab. The keyboard is read globally, so those presses are
the player's. Plus is Tab alone for that reason, a **deliberate default change** (Enter was its second key until
options_version 8: a pad's A opened the pause menu,
[#1992](https://git.magicbean.dev/MagicBeanDev/Longshot/issues/1992)): an old file's default pair moves to Tab, a Plus
chosen otherwise keeps its keys, and Tab and the pad's Start always pause. The general rule for every synthesized key, a
Keyboard row that can leave the keyboard out while a controller is connected, is
[#152](https://git.magicbean.dev/MagicBeanDev/Longshot/pulls/152).

## Vibration

The game sends a value per side: a low and a high band, an amplitude and a frequency each.
[`host/vibration.h`](../../../host/vibration.h) picks what plays each controller, and `host/pad_sdl.c` plays it:

| Vibration row | Plays |
|---|---|
| Auto (default) | Through RenHDrum, every pad it plays: a DualSense's voice coils (on a cable its own sound card, over Bluetooth HID report `0x36`), a Microsoft Xbox One or Series pad's four motors, an original Nintendo Switch Pro Controller's HD rumble, a Steam Controller (2026)'s grips (HID report `0x88`, experimental in RenHDrum). Switch pads outside the RenHDrum path use Longshot's HD rumble where SDL accepts the reports. A Steam Deck's built-in controls (28de:1205, or Steam Input's stand-in for them) play on the actuators behind its trackpads ([below](#the-steam-decks-trackpad-haptics)). Controllers whose driver refuses the reports use their motors (`rumble_map` in `nn_hid.c`) |
| Basic | Every pad's motors |
| Off | Nothing |

The builder reads the controllers for every start it makes, confined or not
([sandbox](sandbox.md#what-the-builder-does-for-the-game)), and carries every backend's output to them: the motors with
each poll; HD rumble packets, a DualSense's effects block, an Xbox pad's trigger motors, a DualSense's Bluetooth
haptics reports and a Steam Controller (2026)'s grip reports as pad outputs of their own (`build_core::pads::Out`, type
16), each checked against the kind of pad it goes to. A wired DualSense's voice coils and its speaker play through its
own sound card, which the game opens itself; the builder tells it which one (the pad's device container) and reads the
pad's headphone jack. An output adds one round trip on the pads connection (tens of microseconds; a writer thread
waits too while a poll is on it, at most the poll's own time); the builder writes HID reports on a thread of its own,
so neither the game nor its polls wait for a Bluetooth write.

DualSense HD Haptics (`dualsense_hd_haptics=`, on by default) is RenHDrum's for a DualSense
it plays: its speaker taps (channel 1 of the cable's sound card, or Opus inside Bluetooth report `0x36`) and a held L2 or
R2 kicks back (`rh_ds_triggers`, effects blocks through SDL's `SendGamepadEffect` on the cable, inside `0x36` over
Bluetooth), the motors' heavy hits a little deeper. Off: the speaker at 0, the triggers released and Bluetooth's plain
`0x32`, as RenHDrum 0.4 played.

**Game-aware triggers** (`dualsense_hd_triggers=`, on by default, under HD Haptics) put R2 under RenHDrum's trigger
director. Each poll the host asks the game side what Link holds on ZR (`game_trigger_state`,
[`game_core::triggers`](../../../game/crates/game-core/src/triggers.rs): the item's code and the arrows or seeds in the
pouch) and hands the director the item's kind, the ammunition, R2's pull and the vibration; the director does the rest:

| On ZR | RenHDrum's item | R2 |
|---|---|---|
| Slingshot, bow, fire, ice and light arrows | bow | draws with the pull, lets go on the shot; nothing when out of ammunition |
| Hookshot, Longshot | aim tool | a notch to aim at, a kick at the end of the pull |
| Megaton Hammer | heavy | heavy while pulled, a strike and its quake from the game's vibration |
| Din's Fire | spell | a rough hum that follows the game's vibration |
| Anything else, a mod's usable item | none | the vibration's kick-back, as above |

Both triggers are let go with no Link in play (a load, the title screen), in the pause menu and the panel's pages (their
screens updated within 200 ms: `game_core::menus::up_now`), while the ocarina waits for its notes (free play too; not a
song playing back) and in the Insert menu. While the director has R2 its effect replaces the kick-back. L2 is the kick-back's, but for a short pulse each time Link
loses life and has some left (the director's impact, counted by `game_core::triggers::Hits`). The
effects are on the physical R2, whatever it is bound to. The game's input is never changed.

**The controller speaker over Bluetooth:** with HD Haptics on, a Bluetooth DualSense's report `0x36` carries the
[Controller speaker](switches.md)'s sounds too: `host/pad_speaker.c` hands its mono mix to RenHDrum
(`rh_bt_speaker_write`, `renhdrum_game_audio_push`), which filters, limits and Opus-encodes it. The speaker's volume
and a Controller sync below 0 apply; a sync above 0, the half vibration under instrument sounds, the preamp gain and the
ring switches are the cable's. With headphones in the pad's jack (read from its input report, `0x31` over Bluetooth)
the sounds stay on the TV and HD Haptics' speaker taps are silent: over Bluetooth the report plays the speaker only,
which RenHDrum offers no headphone route for. (The jack is read for one Bluetooth pad, the one the Controller speaker
follows; the builder reads every other Bluetooth pad's too.) With HD Haptics off there is no speaker over Bluetooth:
RenHDrum lets sounds through only with its speaker level above 0, which also changes how its motors play.

**More than one DualSense** each plays on a stream of its own, four at most over each connection, and each plays the
Controller speaker's sounds: over Bluetooth every report carries them (with a pad on a cable too, only the cabled ones
play them); on cables the first pad's two speaker channels are
played again on the others (never while its headphones have the sound). The jack, the volume pin and the speaker's sync
are the first's. On a cable a pad's sound card is its own where the system can say (Windows), else the first found by
name that no other pad has, so two there may play each other's, which carry the same sounds. Linux has only names
(#3003): the speaker takes the card the pad's vibration plays on, else the one DualSense card; with several cards and
Vibration off it plays on none, and with several the headphone jack is not used. A Bluetooth link that
fails is tried again after 10 s.

**Light bar and microphone light** (`dualsense_light_bar=`, on): the bar flashes red for 150 ms when Link loses life and
breathes orange at one heart or less (`game_pad_light`, `game_core::pad_light`), else the bar is left as it was found, going back
to SDL's first player's blue after a flash or a breath; the
microphone light breathes while the pad runs on a battery at 20 % or less, until above 25 %. Both go in the pad's
effects block only when they change, and are given back when turned off or the game ends.

**Hookshot controls** (`hookshot_deep_fire=`, `hookshot_cancel=`, both off: they change what the game reads), with the
Hookshot or Longshot on ZR (`game_hookshot_input`, `game_core::triggers::Assist`):
squeeze to fire: past 95 % of an analog right trigger, ZR is let go for the game until the player lets go of it;
let go to cancel: ZR held 250 ms or more, never squeezed to fire, then let go, gives the game ZR and its cancel button
for 100 ms and ZR alone for 50 ms more. The cancel button is the game's: B, or X with the game's own Swap Jump Controls
on (`OptionData.IsChangeJumpButton`, which swaps B, put away, and X, Jump; `game_core::controls`, read once as each
cancel begins). The flight cheat uses the same option to choose the Jump button for double-tapping and climbing
(`game_jump_button`). It takes neither, nor L, R and the left stick, while a screen of the game's menus is up
(`game_menu_screen_up`): there they are the menu's, B its Back with the swap on. Its double-tap waits for Link in play
with no event and no menu (`game_flight_shortcut_ready`). The free camera cheat takes L and R (its height) and the
sticks in play, and neither while the Insert menu or a screen of the game's menus is up: there L and R turn the pause
menu's pages and the stick moves its cursor.

**Touchpad as Map and Pause** (`touchpad_map_pause=`, off): a click's half, by where the finger is as it begins, holds
Minus (left) or Plus (right) while the click does; that click then opens no menu. A click whose finger cannot be read opens
the menu only when the Open menu keybind's chord is the touchpad.

**RenHDrum's options:** *DualSense: accent each note* (`dualsense_crisp_notes=`, on, a USB cable only: RenHDrum's C ABI has no
setting for its Bluetooth accents, which stay off), *Lift weak
rumble* (`rumble_low_boost=`, 0 to 100, every pad RenHDrum plays) and an Xbox pad's *direct rumble*
(`xbox_rumble_direct=`, off) with its detail, accents and trigger sliders, its strength the Vibration strength. A mod's
rumble (`input.rumble`) plays on RenHDrum's pads too, at its level, while it lasts.

**A Switch Pro Controller** (`057E:2009`; Joy-Cons and other Switch pads play Longshot's own HD rumble) takes the settings
RenHDrum's store recommends, with the transport ones off: its Compatible packets, through SDL. `HOS_SWITCH_DETAILED=1`
(experimental, run on no controller) keeps them on for one Pro Controller, which gives RenHDrum's Detailed (5 ms) mode:
a thread of the game's writes report `0x10` to the pad's HID device, as upstream's patched SDL would (nothing while the
last write is under way, which the builder answers `BUSY` to; at least 10 ms apart; a rumble that goes on again every
50 ms, 150 over Bluetooth). The Vibration strength then goes into the values RenHDrum is given, so above 100 % only the
weaker ones grow. Writes that keep failing, or none taken for 2 s, put the pad back to Compatible.

`HOS_PAD_VOLUME_PIN=1` (Windows, off by default) holds a cabled DualSense's audio device at full volume while its voice
coils play, then puts the player's volume back (after an unplug, at the next close of a pinned pad in the same run).

**A Switch 2 Pro Controller on USB or Bluetooth** gets its rumble from the builder's own driver (`build_core::switch2`),
from the two motor strengths. Each motor's strength is its share of the controller's whole range (1023 for the two bands
together), as SDL plays a Switch Pro Controller's or a Joy-Con's motors, so a light rumble feels as light as on them.
`HOS_SWITCH2_HD=1` (experimental) plays RenHDrum's HD Rumble 2 reports instead, at the game's own pitches:
`host/pad_sdl.c` sends each 64-byte report `0x02` through SDL's effect call, which the builder's virtual pad takes and
its driver writes. The Vibration strength is the encoder's ceiling, so above 100 % it plays as at 100 %.

### The Steam Deck's trackpad haptics

The Deck has no rumble motors: two actuators behind its trackpads. Steam Input plays a game's rumble on them as pulse
trains made from an XInput pad's two motor strengths, which is weak and loses the game's two bands. In Auto, the pad
that is the Deck's built-in controls (their ids, which Steam Input's stand-in for them gives too) sends each side's
value as the game gave it to the builder (pad output `DECK_HAPTICS`, every 50 ms while it plays), and
[`build_core::deck_haptics`](../../../builder/crates/build-core/src/deck_haptics.rs) plays it on the controls' own HID
node, beside Steam and the motion reader, on a thread of its own: each pad a held tone (feature report `0xEA`, as SDL's
`MsgTriggerHaptic`), at the frequency of the band felt more (100 to 1000 Hz) and a gain from both bands' strength,
lifted as the motors' are, in dB under the top (0 dB, never more: more can harm the actuators; under -30 dB, silence).
A tone lasts 150 ms and is sent again every 60 ms while it plays. A side the game stopped sending to goes silent
after 250 ms (as RenHDrum's), and values the builder last got more than 200 ms ago are silence, so a game that stops
asking leaves the Deck still within 350 ms; the session's end silences both pads before it lets go. The builder takes
the node only once it has taken a report (both pads' silence), so until it has found the controls (asked again every
2 s), and where it can't write them, the pad's motors play, through Steam. A Steam Input stand-in that opens unnamed
and gives the Deck's ids later is taken for the Deck from then on, its old backend let go. Nothing else is written to
the node. On Linux and Windows.

Vibration strength (`rumble_strength=`, 25 to 200 %) applies to every backend. On a DualSense over Bluetooth and a
Steam Controller (2026) it is RenHDrum's own volume up to 100 %; above that, where the volume stops, it goes into the
values as RenHDrum's Intensity, so the weaker ones grow and the strongest stay. RenHDrum
([`host/rumble_renhdrum.c`](../../../host/rumble_renhdrum.c)) is part of the game's Rust:
[`game/crates/renhdrum`](../../../game/crates/renhdrum/Cargo.toml) builds
[`third_party/renhdrum`](../../../third_party/renhdrum)'s sources, unmodified, into `liblongshot_rs.a`, and its
Bluetooth speaker's Opus encoder is the libopus the game already compiles (`third_party/opus`), resolved at the game's
link. Its panics stop the game, as any of the game's Rust does (`panic = "abort"`).

## Sticks

1. The Stick dead zone applies to each stick as a pair, as a circle (`hos_filter_stick`).
2. (SDL controllers) An axis steers only once it has been seen at rest since the pad was opened: inside the dead zone, or pushed past its
   centre the other way (a worn stick). This stops a device whose axis reads held for good (a trigger mapped onto a
   stick, a second virtual pad) from moving Link or the camera. Rest is judged per axis, with a fixed orientation.
3. Camera inversion is applied after rest detection (SDL controllers; XInput pads get only the dead zone and
   inversion), to the output only. Inverting before it would let a settings change
   look like movement and permanently admit a phantom axis.

## Triggers

An SDL controller's trigger presses ZL or ZR past 8000 of 32767, and only once it has read let go (8000 or below) for a
second without a break since the pad was opened, each trigger on its own (`trigger_pull` in `host/pad_sdl.c`). A device
whose trigger reads held for good (#2327: a ShanWan USB receiver, 2563:0575) would otherwise hold ZL and ZR from every
pad. It would also keep the Controls page from listening for a binding, since that waits for every input to be let go.
And once the Insert menu closed, it would keep the player's own triggers from the game, since an input down at the
close waits to be let go. One let-go reading is not enough: with that receiver, "seen let go once" still let its
triggers through. A real trigger rests when its pad opens, so it counts a second later. A pull in that second, or one
held as the pad opens, counts once the trigger has been let go for a second. A DualSense's HD Haptics triggers read the
same admitted value.

The log names the pad and the reading, once each per pad and trigger:

- `hid: "<pad>": its left trigger reads 16384 of 32767 and has not read let go for a second since it was opened, so it
  does not count until it does`: not counting 3 s after the pad opened;
- `... its left trigger has read let go for a second (0 of 32767): it counts from now`: counting after that line;
- `... its left trigger has read held (16384 of 32767) for 30 s without a break`: held 30 s once it counts. This is a
  player's long pull, or a device whose trigger was let go for a while and then held, which the rule lets through.

At debug, each trigger's first reading and its first changes between let go and held (nine lines at most per trigger),
each with its time since the pad opened: `... its left trigger reads 16384 of 32767 (held), 0.004 s after it was
opened`. They show how a device's trigger reads as it opens.

## The free pointer

While the Insert menu (or, on Windows, one of the game's own menus) is open, the mouse is released (the game asks the
window: `hos_window_menu_mouse`) and the renderer
reads a pointer sample instead of the window system. [`host/display_pointer.h`](../../../host/display_pointer.h) holds
it: position and window size in physical pixels, held buttons, pending presses and wheel motion.

- The window thread publishes (`hos_pointer_publish`); the renderer consumes (`hos_pointer_take`). The lock is a short
  SRW lock (a pthread rwlock on Linux), and no window or SDL call runs while it is held.
- A take consumes presses and whole wheel notches once and keeps fractional notches. The first pending press keeps the
  position and size of its own event, so a later move or resize cannot move the click.
- Reset (focus loss, minimise, mouse capture) discards input but keeps the window size, which the renderer's
  drawable-size callback reads.
- Windows samples on its DPI-aware window thread; button messages publish their own client coordinates. The game's
  menus get a separate mailbox, so they never drain the Insert menu's input. The Insert menu has wheel priority.
- SDL (Linux, [`host/posix/display_sdl.c`](../../../host/posix/display_sdl.c)) queries window size, pixel size and the
  cursor on the main thread only. Coordinates are scaled to pixels before rounding down, so fractional and negative
  positions survive. A zero or invalid size accepts no input. Linux has no game-menu pointer.

The UI works in swapchain coordinates, independent of the game's letterbox (`vk_ui.cpp` `to_image`).

## The mods' controller

Script mods read and change the pad through `longshot/input` (the game side's input service, `game/crates/api`), which
reaches the host through `host/game_host.h`'s `hos_pad_*`, `hos_pointer_*` and `hos_rumble_mod`:

- **The watch, a replacement, presses.** [`host/pad_mods.c`](../../../host/pad_mods.c)'s hook runs in `npad_states`
  after the player's own bindings and the frame step: the player's read is recorded while a mod reads the pad, then a
  mod's replacement (`input.pad.intercept`), the buttons an action keeps (`consume`) and the buttons held until a time
  (`input.press`) are applied, on whichever thread reads. Records cross under a sequence count in 8-byte atomics; with
  no mod using input the hook is one load. A replacement lapses 250 ms after it was set, so the player's own input is
  back if the game side stops setting it.
- **The pointer capture.** While a mod's capture holds the mouse, the mouse look (`mouse_stick`, `mouse_native.c`) leaves
  the captured mouse's motion, and the mod takes it at the Mouse sensitivity (`hos_pointer_motion`).
- **Rumble.** `pad_sdl.c`'s poll plays a mod's level on both motors while it lasts, over the game's own, at the
  Vibration strength. Pads that RenHDrum plays (HD rumble, voice coils) keep the game's own.
- **The gyro and the kind of controller** (`pad.state()`'s `gyro` and `device`), read once a frame at the acquire phase
  while a mod reads the pad. `hos_pad_motion` (`nn_hid.c`) is the newest of `pad_sdl.c`'s readings by the rule
  `GetSixAxisSensorStates` hands them out with (Motion controls on, a pad with a gyroscope, its motion counting now),
  after the Motion rows; an input recording's motion is not looked at. `hos_pad_device` (`host/prompts.c`) is Auto's
  button prompts face of the first controller (an XInput pad's the Xbox's, none the keyboard's), whatever the Button
  prompts row shows. A filter cannot change either.

## The native mouse

With Mouse camera on Native, the game side's mouse look ([`game_core::camera::mouse`](../../../game/crates/game-core/src/camera/mouse.rs)
and its [`nodes`](../../../game/crates/game-core/src/camera/mouse/nodes.rs)) turns each of the player camera's nodes by the
mouse's counts, in degrees (0.1 a count at Mouse sensitivity 1.00), where the game keeps its angles: no dead zone, curve,
smoothing or top speed. A hook site hands it each node (`game/sites/sites.toml`, the core's engine callbacks in
`game/crates/game-core/src/engine.rs`):

| Site | The game's | What the mouse turns |
|---|---|---|
| `camera.update` | The camera that follows Link (`f_80644c80`) | Its yaw and pitch, put back each frame while the mouse turned a camera last, so the game's follow does not drift it |
| `camera.aim` | The aiming node (`f_827c0470`): bow, slingshot, hookshot, first person | Its pitch and goals and the shared yaw; the aim starts at the view's pitch while the mouse turned a camera last |
| `camera.aimed` | The same update, its view's angles worked out | Nothing: the view the follow camera keeps when the aim ends |
| `camera.turnYaw`, `camera.turnPitch` | The stick's turn of a frame (`f_80643e70`, `f_80643ac0`): riding, the tail, fixed and event cameras | The degrees each returns |
| `camera.lockOnAim` | The aim while locked on (`f_827de2a0`) | Its offsets and the view's angles |
| `camera.lockOn`, `camera.lockOnYaw`, `camera.lockOnPitch` | Z-targeting (`f_8072da10`), in its player's mode | The yaw offset and the pitch, and the frame's turn |

[`host/mouse_native.c`](../../../host/mouse_native.c) keeps the host's half: whose the motion is at each read of the
controller (a node's, the follow camera's or the stick's), ZR and the item wheel, after ZR goes down a wait of up to 250 ms
for the aim's first update. The aims turn by Mouse aim sensitivity (the Controls system mod's `mouse_aim_sensitivity`)
times Mouse sensitivity. A controller's right stick keeps turning every camera as the game has it, and once it has turned one
the camera is the game's own, its follow too, until the mouse moves. The item wheel (L) and R leave the motion to the stick, as As the stick has it. With Disable
camera centering, the follow camera keeps the aim's view when an aim ends, whatever turned it and whatever Mouse camera is. `HOS_MOUSE_DEBUG=1` logs whose the mouse is,
the lock-on node's mode, the aims' starts and the follow camera after each aim.

## Input recordings

An input recording writes down what the player's input does to the game, where it reaches it, and gives it back: the
same route and the same presses on every run, for tests, bug reports and `dev.py ab --route`
([`host/input_movie.h`](../../../host/input_movie.h) the format and its logic, [`host/input_movie.c`](../../../host/input_movie.c)
the switches, the controls and the file). It holds:

- each read of controller No.1 (`npad_states`), including the button word and sticks after merging pads, keys,
  the mouse as a stick, the script, the bridge and toggles, and the flight and free camera cheats' inputs.
  The recording keeps the button word and stick axes before pause routing. An optional `reorder: 1`
  marks Ctrl+Space held on a registered page, with the normal Space binding suppressed until release,
  and `rolls: 1` an In play roll that keeps the game from finding anything beside Link.
  The page derives a direction from the recorded left stick using the Insert menu's thresholds.
  Controller reads choose their source and publish the result under one lock. Playback routes the
  controls once per recorded frame and reuses both the button and stick decisions for repeated reads.
  Back or Escape handled directly by a pause editor or key binding prompt
  adds an optional `cancel: 1` to the pad sample. Playback cancels the capture after that sample and
  before the next press. If the clock skips the marked tick, playback cancels before the next
  sampled pad. The marker applies once, even when the pad is held for several frames.
  It carries no text or binding data and has no effect outside a pause capture.
- each motion read (`GetSixAxisSensorStates`): the gyroscope's readings the game is handed;
- each player camera update (`game_core::camera::mouse`, `game/crates/game-core`): whether the native mouse camera was on, whether
  the camera was free, whether a stick turned it, and the mouse's turn in degrees;
- Pause tab destinations from header clicks on Windows, and from hosted navigation and the developer
  inspector on both platforms. A `tab` line names the destination on the live pause screen. Older
  `itemkey` lines with a `tab:` prefix also follow that screen if its address changes.
  Stock tabs use their fixed names. Mod tabs use separate FNV-1a hashes of the mod ID and local page ID.
  A missing, hidden or ambiguous destination counts as missed. Old numeric registration handles are
  also missed because they can identify a different page on another run. During playback the hosted
  body and footer receive controller presses in order and ignore live clicks. The UI resolves Confirm
  and Back after earlier focus changes. An unclaimed Back goes to the same visit's native menu on the
  next controller read. Independent windows can still take and finish their own clicks and drags.
  Starting playback cancels pending live page input, including a List or Tabs selection changed by
  an unfinished UI update. The recording starts with its own button history. When it ends, the final
  recorded presses finish before new live presses on the same visit. A live button held across playback
  must be released before it can count again. Routes use controller turns only.
- the mouse in the game's menus (`game_core::menus`, `game/crates/game-core`, Windows): the focus changes and Items page choices it makes by
  calling the game (its clicks and scrolls are the controller's). A replay hands a focus only to one of the screen's
  buttons then, and an item only when it is one of Key Items'; any other is counted as not met;
- the cheats' actions where the game takes them (`game_core::debug`, `game/crates/game-core`, over the cheats system mod's settings): teleports, the age
  switch, items, Mark and Return, the hour, from the Insert menu, `HOS_INPUT_LIVE`'s `!cheat` or the control bridge;
- the cheats' rows that change what the game does (heart protection, flight, the free camera, Link's speed, damage
  taken), at the start and at each change;
- the loads (anchors), Link's positions and the camera's state (the fingerprints, below).

While a recording is made or played the aims, the locked-on aim, Z-targeting and the turned cameras take the native mouse
as the right stick, and ZR leaves the follow camera to the game, as before they took it natively: the recording holds the
stick the mouse made (the follow camera's own turns are its camera lines).

While a recording plays, the game gets it all in place of the player's devices, the script, the bridge, the mouse and the
the cheats' own actions and rows until it ends; then the input is the player's again. The player's menu changes nothing
in the replay (the game side answers those rows with the recording's), nor the replay the player's menu.

### Starting and stopping

- **In the game:** the Insert menu's Debug tab, its Input recording section (`game/crates/api/src/services/recordings.rs`).
  **Record input** starts a recording from Link's next update and stops it (to the player's folder,
  `recordings/<date>-<time>-<map>.jsonl`). **Play recording** opens a page: Stop playback while one plays (where it is,
  the corrections), Last recording (after a restart, the folder's newest), then the folder's recordings newest first, or
  No recordings yet. A recording plays from where it started: Link is taken to its age and map first (the Debug tab's age
  switch and teleport, each asked again after 12 s, up to three times) and put at its start; only a map no teleport goes
  to is refused. **The start pose:** once he is there and no event or load plays, Link is put at the recording's first
  mark (turned to its facing, when the mark has one) at 5 updates in a row, and the camera at its first view (the mouse
  camera takes those angles as its own), then the replay waits until he has stood still for 10 updates (moved under
  2 mm; still but more than 0.25 m from the mark, he is put there again, up to three rounds; 15 s at most) before frame
  0 is the frame after his next update, as from a save's load. The log says `input: playback: Link stands still after N
  updates, D m from the recording's first mark`. Link and the camera are then held to the recording for its first 30
  updates (`MOVIE_SETTLE`: the game's move of Link lands an update late), not counted as corrections. A playback from
  the switches (`HOS_INPUT_PLAY`, from a save's load) has none of this: it starts in place, as before. While it plays the menu closes; Stop playback (the Debug tab) stops it. **Drift correction** is its `HOS_INPUT_SYNC` (Off, every
  update, every second, every 5 s). The rows work with Enable cheats on or off.
- **Over the control bridge:** `record` and `play` ([the bridge](control-bridge.md)), and `status`'s `recorder`: an
  agent's or a test's way ([replay a recording](../developing.md#replay-a-recording)).
- **From the start, with the switches:**

```
HOS_INPUT_RECORD=run.jsonl LONGSHOT_SET=system/gameplay:game_speed=0 HOS_FIXED_TIME=1767225600 ./Longshot   # play, then quit
HOS_INPUT_PLAY=run.jsonl   LONGSHOT_SET=system/gameplay:game_speed=0 HOS_FIXED_TIME=1767225600 ./Longshot   # the same input again
```

### How a replay holds to its recording

- **Frames.** `f` is the game frame, by the game clock (its sixtieths of a second), in every line. The game reads the
  controller twice in most frames, from its jobs, while Link updates on another worker, so a frame has one pad:
  recording, its first read takes the input and its later reads get the same; a replay gives every read of a frame that
  frame's pad. The tape keeps the buttons before pause-menu routing. The first read routes them once and later
  reads reuse the resulting buttons, including any synthetic shoulder turn. The reads each frame had are written
  down (`frames` lines), and a replay counts the frames whose count
  differs. So a recorded run is not quite an unrecorded one: a frame's later reads skip the merge, and the script, the
  hold toggles and `HOS_INPUT_LIVE`'s file move on once a frame instead of at every read. At a cap above 60 or with Real
  time, several of the game's frames share one of the recording's: a recording made at 60 plays at its own speed in an
  uncapped run, approximately (the log says so at the start).
- **Frame 0** is the frame after Link's first update, so a load that takes more or fewer frames does not move the input.
  `HOS_INPUT_FROM=boot` starts at the game's first read instead (two runs of one nightly took 768 and 551 frames to load).
- **Loads (anchors).** Each of Link's first updates after 10 frames without one (a teleport, a door, the age switch) is
  an anchor, written down with its frame. A replay re-bases its frames at its own anchor to the recording's, and when its
  load takes longer it waits at the anchor's frame (giving that frame's pad again) until its own. The input after a load
  is where it was against the game, however long the load took. A load the recording does not have, or one that has not
  ended 15 s after the recording's, is a divergence.
- **Fingerprints.** After each of Link's updates the recording notes his position, facing and velocity when one changed
  (`mark`; the facing as `face`: radians, `atan2` of his facing's x and z, 0 toward +z; the velocity as `vel`, his
  controller's body's, metres a second), and at each
  camera update its state block (`view`: 14 words from `+0x178`) and inputs (`in`: 13 words from `+0x45c` of the object
  in the named location `camera.viewInputs`). A replay holds each update to them exactly, by its frame and its call within the frame (`i`), so one
  more or one fewer camera update, motion read or Link update in a frame (the jobs' race) leaves the frames after it
  alone. It logs the first that differs, and ends with `input: playback over at frame N of N: ...`.
- **Two modes.** A replay in a running game (the Insert menu, the bridge's `play`) with its drift correction on is
  **Follow**: it plays at the run's own speed and step and holds Link and the camera to the recording by the game
  clock's time. One from a load (`HOS_INPUT_PLAY`), one with its drift correction off (the menu's Drift correction Off,
  the bridge's `sync=0`, `dev.py ab --route --sync 0`), or any with `HOS_INPUT_VERIFY=1`, is **Verify**: the game's
  own physics, corrected (or not, at sync 0), for tests. The benchmark's route asks for Follow itself
  (`hos_input_play_follow`), whatever `HOS_INPUT_VERIFY` says, so it is followed the same way on every PC; where Follow
  cannot be had (a build without the game clock) it ends at its start, not clean, and the log says why. A default play
  in such a build is Verify. Follow pins at every n-th update as Verify corrects (the bridge's and the menu's `sync`;
  the benchmark's 1). The log says the mode at
  the start, and at the end the wall time and the game's time played against the recording's length.
- **Follow.** At Real time or a cap above 60 the game's updates fall between the recording's frames, so each frame
  takes the recording's input at the game clock's time, and at every n-th update (its `sync`; every update through the start's settle) Link is pinned to where the recording has
  him then (a mark held until the frame before the next, then a straight line to it), not to the nearest frame. The pin
  is the actor's own direct set of his position (`SeqOneShotSetPlayerPos`'s, `actors.setPositionDirect`): no sweep, no
  collision, shown two updates on after his own move of the update between. So he is set where the recording has him
  two updates of game time on, less one update of its velocity then, and his velocity is set to the recording's, on
  his controller and its body: left to the controller, a fall's speed grew at every update while he was set back, and
  he slid off a ledge the recording stood on. A mark without `vel` gives the velocity from the positions (worse at
  turns). The camera's yaw and pitch are put back past 0.05 degrees the same way, the rest of its block its own. Past
  `HOS_INPUT_SYNC_MAX` (1 m, times the update's game frames: a Deck at 22 fps pins again from ~2.8 m out, and its own
  move between pins is not read as a divergence) before a pin the replay has diverged (a load the recording does not
  have): said once,
  nothing pinned after it. The end gives the pins' count and Link's largest and mean distance before them. On a 12 s
  route with a drop and a ramp: a mean 4 mm uncapped, 1.8 cm at the 60 cap, the largest at a turn of the stick.
- **Verify (`HOS_INPUT_SYNC`, on by default).** Where a replay leaves a fingerprint, Link is moved back to the
  mark through the game's own move of his character controller (`OneShotPhysicsCctChangePosition`, as Mark and Return
  do), turned to the mark's facing where it has one (the flight's turn: the move's rotation and his pose), and the
  camera's block and inputs are written back, at every update (`HOS_INPUT_SYNC=<n>`: every n-th; `0`: never,
  the exact test). Only past `HOS_INPUT_SYNC_MIN` (0.05 m): a move is not free (it lands an update late and runs his
  collision), and one every update for a millimetre made a drift of its own. His facing is checked on its own: apart
  by more than 0.05 rad, he is turned back in place where he stands even when his position is within the minimum. Only while Link is within
  `HOS_INPUT_SYNC_MAX` (1 m) of the mark: further than that, the replay went
  another way (a hit taken, a door missed), which is not float noise. It is said once (`input: the replay diverged at
  frame N: ...`) and nothing is put back after it, so a test fails on it rather than being steered back. Velocities, other
  actors and timers stay the replay's own: a corrected replay follows a route, it does not prove the run. The end gives
  the corrections' count, the largest and the mean. As the move lands an update late, he is put at the mark of the
  next update when the recording has one (put at this update's, each correction lost him a frame of motion: the mean
  correction 0.112 m on a run through Zora's Domain, 0.028 m with the lead). A view written back is also the native mouse camera's new start
  (`MovieCam.put`, `game_core::camera::mouse`): the mouse camera holds its own angles and writes them over the camera
  every update, so without that the correction was undone in the same update and the replay's camera stayed where it
  had drifted (a route's camera off by degrees, and Link walking another way, until he diverged).
- **The native mouse camera's rule.** A recording's `cam` lines say `"last":1`: the mouse's angles are put back only while
  the mouse turned a camera last. One without it was made before that rule and is played by the one it was made with: put
  back at every update but for the stick's turns.
- **The host's own time-based choices.** Pause tab cooldowns, synthetic shoulders and timed page transitions
  follow the game clock during recording and playback. The host still uses wall time to tell whether a
  screen was drawn recently. If drawing stalls while the pause manager still holds the menu,
  the page keeps its focus and queued controller presses until drawing resumes. The stale picture
  and its click targets stay hidden. Closing or covering the menu discards pending presses.
  A run that records or plays takes the OptimizeChangeBank hold
  (`game_core::fixes::ocb_hold`) and the texture heap's compaction gap (`game_core::fixes::tex_compact`) by the game clock's time
  instead of the wall's (`hos_input_movie_time`), so they land on the same frame of a replay as of its recording. One
  that records or plays from its start has no movie pacing (`host/nn_vi.c`).
- **An exact replay** needs the same game: the 60 cap with Per frame (`LONGSHOT_SET=system/gameplay:game_speed=0`), `HOS_FIXED_TIME`, the same
  save, settings and build, and `HOS_INPUT_SYNC=0`. The game's jobs and loads still run at the PC's pace, so a replay can
  leave the recording where the game itself does not run the same twice; the fingerprints say where.
- **A replay recorded too.** `HOS_INPUT_RECORD` beside `HOS_INPUT_PLAY` records the replay's own fingerprints, to another
  file, and ends it with a `result` line (how many updates apart, the corrections, a divergence, the anchors). One that is
  the file played (its name, another spelling of it or a link to it) is refused, so the recording is kept, and the replay
  goes on unrecorded.

### Routes

A route is a recording that can be committed: `HOS_INPUT_ROUTE=1` (or the bridge's `record` with `route`) writes no guest
words and no addresses (the camera's angles alone, stock tab names but no focus, item or mod keys) and names the repository save it starts from in
its header (`HOS_INPUT_SAVE`). `dev.py route record --save <name> --name <route>` records one from a repository save into
`assets/routes/`, from the save's load. `dev.py route record --here --name <route> [--save <name>]` (kokiri-start by
default) records one that starts anywhere: the game starts from the save with route mode on but records nothing from
the load (`HOS_INPUT_HERE`); the player teleports (Insert, Debug), sets Link where the route starts, stands still and
presses Debug, Record input. That recording is a route (header `map` where Link is, `save` the session's; its first mark
holds his position and `face`, its first view the camera), stopped by Record input again or by closing the game. Played
in a running game (the bridge's `play`, the menu), Link is teleported to its map and put in that pose first (the start
pose above). `dev.py route check` holds it to what a route may contain (as `tests/py/test_routes.py` does), and
`dev.py ab --route <route>` measures while it plays. The rules are in [assets/routes](../../../assets/routes/README.md).

### Format

ls-input-recording/2: the JSON lines of mooki's [ls-workbench](https://github.com/mooki000/ls-workbench)
(`play/pilot/inputlog.py`, its version 1) with Link's velocity in each `mark` (`vel`); a version 1 file is refused: a header, then one object a line with its frame `f` and `cmd` (`pad`, `cam`, `gyro`,
`motion`, `focus`, `itemkey`, `tab`, `frames`, `view`, `mark`, `action`, `option`, `anchor`; a replay's own recording also
`result`). A replay passes over that format's bridge commands (`press`, `stick`, `sequence`, `live`), and refuses a
file with a NaN or an infinity in it. A recording other than a route holds the game's memory words: it stays on the PC.

**With nothing recorded or played** every hook returns after one load of the run's mode: nothing is locked, read from
the game or copied for a recording.

## Switches

| Switch | Effect |
|---|---|
| `HOS_NO_SDL=1` | No SDL controllers, XInput only |
| `HOS_XINPUT=1` | Poll XInput as well as SDL (Windows' Xbox mode does too, by itself) |
| `HOS_SWITCH2=0` | Leave a Switch 2 Pro Controller to a bridge program |
| `HOS_GAMECUBE=0` | Leave the GameCube controller adapter to another program (Dolphin, Delfinovin) |
| `HOS_STICK_LOG=1` | Log each press of Action with the left stick held (the first 300): the stick as the game got it and as the pad gave it, and the Stick range row. For reports of a roll that became a run (#88) |
| `HOS_INPUT_BACKGROUND` | Controllers count in the background (1) or never (0), over the menu |
| `HOS_PAD_VOLUME_PIN` | `1`: Windows holds a cabled DualSense's audio device at full volume while its voice coils play |
| `HOS_SWITCH2_HD` | `1`: a Switch 2 Pro Controller (USB or Bluetooth) through RenHDrum's HD Rumble 2 reports (experimental) |
| `HOS_SWITCH_DETAILED` | `1`: a Switch Pro Controller in RenHDrum's Detailed (5 ms) mode (experimental) |
| `HOS_RUMBLE_BACKEND` | `renhdrum`: also a DualSense whose connection SDL can't tell, through RenHDrum; `motors`: every pad's motors, a Steam Deck's too (Steam's rumble, not its trackpad haptics); `hd`: no RenHDrum (a Switch pad its own HD rumble); a Steam Deck plays its trackpad haptics in Auto, `renhdrum` and `hd` |
| `HOS_MOUSE_SENS` | The mouse sensitivity over the menu's (the Mouse camera and the inversions are settings: `LONGSHOT_SET=system/controls:mouse_camera=<0 As the stick, 1 Native, 2 Off>`, `invert_mouse_vertical`, `invert_mouse_horizontal`) |

While the item carousel is shown (`hos_mouse_item_choice`), the mouse's motion is no stick: with `system/controls:mouse_item_choice` (on by default) each 120 counts across at Mouse sensitivity 1.00 press D-pad Left or Right once, in turn with the wheel's notches (Windows): one scheduler (`item_choice_buttons`, `host/nn_hid.c`) holds a press 60 ms, starts the next 120 ms after it at the earliest, and drops what waits once the row closes or the input is no longer the game's. Motion during a step is dropped.

Scripted input for test runs (`HOS_INPUT_SCRIPT`, `HOS_INPUT_LIVE`) is in [developing](../developing.md#scripted-input). The full list is in
[`switches.def`](../../../gpu/vk/switches.def).

## Checks

| Check | Covers |
|---|---|
| `host/tests/input/stick_rest.c`, `host/tests/input/stick_dead_zone.c` | Rest detection, inversion and dead zones |
| `host/tests/input/trigger_rest.c` | A trigger presses only once seen let go; one held for good never does |
| `host/tests/input/stick_range.cpp` | The Stick range row and its scaling, its option number against the enums' values |
| `host/tests/display/pointer.cpp` | Pointer sampling and consumption on both hosts, DPI ratios, concurrent samples |
| `host/tests/display/menu_wiring.cpp`, `host/tests/display/game_menu_mouse.c` | The menu's mouse and the game-menu mailbox |
| `host/tests/input/steam_pads.c` | Steam's ignore list, and which pad is Steam's stand-in |
| `host/tests/input/hid_imu.c`, `cargo test -p build-core hid_imu` | The motion read from a controller's HID device: what `host/pad_sdl.c` asks and when, SDL's pad or the reader's controller; the reports, the controller in use, the settings written and put back |
| `cargo test -p binds plus_is_tab_alone`, `cargo test -p longshot-game migrate_controls` | Plus's default keys: Enter (Steam Input's Desktop layout key for a pad's A) is not Plus, and an older file's Tab and Enter moves to Tab alone (#1992) |
| `host/tests/input/input_movie.cpp` | Input recordings: the format, the recorder, playback, the frame alignment, loads, actions and rows, drift correction and divergence, starting and stopping at run time, routes |
| `tests/py/test_routes.py` | Routes hold only what a route may (`assets/routes/`) |
| `host/tests/input/mouse_stick.c` | The mouse as the right stick, and a mod's pointer capture leaving it the mouse's motion |
| `host/tests/input/mouse_native.c`, `cargo test -p game-core camera::mouse` | The native mouse in every camera node, its hook sites, the aim's sensitivity, and the recordings' rule |

None of these needs a controller; check a physical device in the game.
