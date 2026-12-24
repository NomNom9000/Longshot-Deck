//! A stand-in host for game-free tests (the feature `fake`): what the host would give, kept in memory.
//!
//! Each test thread has its own stand-in, made empty when first used and emptied again by [`reset`]. A test sets up
//! what it needs (guest memory with [`map`] and [`write`], functions of the game with [`add_function`], RomFS files
//! with [`put_romfs`], switches, the clock) and reads back what the code under test did ([`log_lines`], [`taps`],
//! [`marks`], [`written`]).

use core::ffi::c_int;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;

use crate::Ctx;
use crate::call::CallResult;
use crate::ffi::HosPad;
use crate::log::Level;

/// A function of the fake game: its arguments in, its x0 (and s0, s1) out.
pub type FakeFn = Rc<dyn Fn(&[u64]) -> CallResult>;

/// A mapped range of the stand-in's guest memory: its guest start and length, over 8-byte words placed so that a guest
/// address aligned to 8 is a host address aligned to 8 too (`GuestPtr`'s accesses assume the guest's alignment is the
/// host's, as on the real host's window).
struct Region {
    at: u64,
    len: usize,
    words: Box<[u64]>,
}

impl Region {
    fn new(at: u64, len: usize) -> Self {
        let skew = (at % 8) as usize;
        Region { at, len, words: vec![0u64; (skew + len).div_ceil(8)].into_boxed_slice() }
    }

    /// The host address of guest `at + off`.
    fn ptr(&mut self, off: usize) -> *mut u8 {
        self.words.as_mut_ptr().cast::<u8>().wrapping_add((self.at % 8) as usize + off)
    }
}

type FakeRegsFn = Rc<dyn Fn(u64, &crate::call::Registers) -> crate::call::Returned>;

#[derive(Default)]
struct Host {
    /// Guest memory: each mapped range (never moved once made, so pointers into it stay valid until the next reset).
    regions: Vec<Region>,
    marks: Vec<(u64, u64)>,
    /// What each marked range held when it was marked (nothing when it is not mapped).
    held: Vec<Vec<u8>>,
    log: Vec<(Level, String)>,
    now: i64,
    cpu: i64,
    /// The kernel's part of `cpu`.
    sys: i64,
    functions: HashMap<u64, FakeFn>,
    regs_functions: HashMap<u64, FakeRegsFn>,
    callee: u64,
    own_ctx: Option<Box<Ctx>>,
    wakes: Vec<(u64, bool)>,
    sys_next: u64,
    sys_fail: bool,
    romfs_dir: Option<String>,
    resolved: HashMap<String, String>,
    move_stick_held: bool,
    input_events: Vec<InputEvent>,
    movie: MovieState,
    movie_menus: Vec<(u64, crate::movie::MenuChoice)>,
    mouse: MouseState,
    ab: HashMap<String, i32>,
    dirs: HashMap<crate::paths::Dir, PathBuf>,
    switches: HashMap<String, String>,
    renderer_options: HashMap<i32, i32>,
    render: Render,
    taps: Vec<String>,
    tls: [u64; 32],
    pad: PadHost,
    /// The keys a test set down or up, by virtual key.
    keys: HashMap<c_int, bool>,
    /// Keys pressed and let go between two reads (a tap): the host's press latch (`hos_key_take_presses`).
    key_taps: std::collections::HashSet<c_int>,
    input_taken: bool,
    ui_focus: bool,
    popout_focus: bool,
    romfs: BTreeMap<String, Vec<u8>>,
    files: HashMap<PathBuf, Vec<u8>>,
    version: String,
    build_id: String,
    /// The game's language and the one chosen ([`set_game_language`]).
    game_language: Option<(String, String)>,
    /// Each read of the clock moves it on by this (0: it stands until moved): code that waits on a clock it reads
    /// itself, a script's deadline, ends.
    tick: i64,
    /// The textures made for the game's UI, by slot ([`crate::textures::ui_texture_make`]).
    ui_textures: BTreeMap<u32, UiTexture>,
    /// The last string the stand-in answered with, the host's own until its next (`host::said`).
    said: CString,
    /// What the stand-in handed out as the host's allocations, by address, until `hos_free`.
    given: HashMap<usize, Box<[u8]>>,
    /// The RomFS files open (`hos_romfs_open`), each by its place one up; `None` once closed.
    romfs_open: Vec<Option<Vec<u8>>>,
}

/// A texture made for the game's UI, as the stand-in keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiTexture {
    /// Its pixels' format.
    pub format: crate::textures::UiFormat,
    /// Its size.
    pub width: u32,
    /// ...
    pub height: u32,
    /// Its pixels, rows top first.
    pub pixels: Vec<u8>,
    /// Times its slot was made.
    pub made: u32,
}

thread_local! {
    static HOST: RefCell<Host> = RefCell::new(Host::default());
}

fn with<R>(f: impl FnOnce(&mut Host) -> R) -> R {
    HOST.with(|h| f(&mut h.borrow_mut()))
}

pub(crate) mod host;
pub mod net;
mod run;
pub use run::quit_code;
use run::set_quit;

/// Empties this thread's stand-in: no memory, no log, the clock at 0, no network engine, no quit asked.
pub fn reset() {
    with(|h| *h = Host::default());
    net::reset();
    run::reset();
    crate::movies::fake::reset();
    crate::bindings::fake::reset();
}

/// Maps `len` bytes of guest memory at `addr`, zeroed.
///
/// # Panics
///
/// When the range overlaps one mapped before: a test's mistake.
pub fn map(addr: u64, len: usize) {
    with(|h| {
        let end = addr + len as u64;
        assert!(
            h.regions.iter().all(|r| end <= r.at || addr >= r.at + r.len as u64),
            "fake guest memory: {addr:#x}+{len:#x} overlaps a mapped range"
        );
        h.regions.push(Region::new(addr, len));
    });
}

/// Writes bytes into mapped guest memory (a test's setup: no marks).
///
/// # Panics
///
/// When the range is not mapped.
pub fn write(addr: u64, bytes: &[u8]) {
    let p = range(addr, bytes.len() as u64).expect("fake guest memory: write outside the mapped ranges");
    // SAFETY: range checked that the bytes are inside one of this thread's regions, which nothing else borrows.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), p.as_ptr(), bytes.len()) };
}

/// Reads bytes of mapped guest memory (a test's check).
///
/// # Panics
///
/// When the range is not mapped.
#[must_use]
pub fn read(addr: u64, len: usize) -> Vec<u8> {
    let p = range(addr, len as u64).expect("fake guest memory: read outside the mapped ranges");
    // SAFETY: as in write.
    unsafe { core::slice::from_raw_parts(p.as_ptr(), len) }.to_vec()
}

/// A u64 written into guest memory, little-endian.
pub fn write_u64(addr: u64, v: u64) {
    write(addr, &v.to_le_bytes());
}

/// A u32 written into guest memory, little-endian.
pub fn write_u32(addr: u64, v: u32) {
    write(addr, &v.to_le_bytes());
}

pub(crate) fn range(addr: u64, len: u64) -> Option<NonNull<u8>> {
    with(|h| {
        for r in &mut h.regions {
            if addr >= r.at && addr.checked_add(len)? <= r.at + r.len as u64 {
                let off = (addr - r.at) as usize;
                return NonNull::new(r.ptr(off));
            }
        }
        None
    })
}

/// The ranges the code under test marked as written, in order.
#[must_use]
pub fn marks() -> Vec<(u64, u64)> {
    with(|h| h.marks.clone())
}

/// What each of [`marks`]' ranges held at the moment it was marked: the old bytes for a mark made before its write.
#[must_use]
pub fn held_at_marks() -> Vec<Vec<u8>> {
    with(|h| h.held.clone())
}

/// A function of the game at `addr`, for `game_call`.
pub fn add_function(addr: u64, f: impl Fn(&[u64]) -> CallResult + 'static) {
    with(|h| {
        h.functions.insert(addr, Rc::new(f));
    });
}

/// A function of the game at `addr` that reads every argument register, for `game_call_regs`: it is given the stack
/// pointer the call runs on and the registers.
pub fn add_regs_function(addr: u64, f: impl Fn(u64, &crate::call::Registers) -> crate::call::Returned + 'static) {
    with(|h| {
        h.regs_functions.insert(addr, Rc::new(f));
    });
}

/// Makes the test's thread a guest thread whose own context has this stack pointer (`None`: no guest thread), for
/// `call::own_thread_sp` and `call::current_ctx` (the context lives until the next `reset` or `set_own_sp`).
pub fn set_own_sp(sp: Option<u64>) {
    with(|h| {
        h.own_ctx = sp.map(|sp| {
            let mut c = Box::new(Ctx::zeroed());
            c.x[31] = sp;
            c
        });
    });
}

/// The wakes on guest words the code under test asked for, (address, all), oldest first.
#[must_use]
pub fn wakes() -> Vec<(u64, bool)> {
    with(|h| h.wakes.clone())
}

/// Where the stand-in's system region starts (`HOS_SYSTEM_BASE`): each `mem::sys_alloc` maps its block here, upwards.
pub const SYS_BASE: u64 = 0x0100_0000;

/// Makes every `mem::sys_alloc` fail (`true`), as a full system region does.
pub fn set_sys_fail(fail: bool) {
    with(|h| h.sys_fail = fail);
}

pub(crate) fn sys_alloc(size: u64, align: u64) -> Option<u64> {
    let at = with(|h| {
        if h.sys_fail || size == 0 {
            return None;
        }
        let align = align.max(16).next_power_of_two();
        let at = h.sys_next.max(SYS_BASE).checked_add(align - 1)? & !(align - 1);
        h.sys_next = at.checked_add(size)?;
        Some(at)
    })?;
    map(at, usize::try_from(size).ok()?);
    Some(at)
}

/// Sets the host folder the RomFS is served from, for `files::romfs_rel` (`None`: no folder, a .nup).
pub fn set_romfs_dir(dir: Option<&str>) {
    with(|h| h.romfs_dir = dir.map(str::to_owned));
}

pub(crate) fn romfs_rel(path: &str) -> Option<String> {
    let dir = with(|h| h.romfs_dir.clone())?;
    let rest = path.strip_prefix(dir.as_str())?;
    (rest.is_empty() || rest.starts_with(['/', '\\'])).then(|| rest.to_owned())
}

/// Sets the host path a game path is read from, for `files::resolve_read`.
pub fn set_resolved(guest: &str, host: &str) {
    with(|h| {
        h.resolved.insert(guest.to_owned(), host.to_owned());
    });
}

pub(crate) fn resolve_read(guest: &str) -> Option<String> {
    with(|h| h.resolved.get(guest).cloned())
}

/// What the code under test gave the host's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    /// `input::stick`: the four axes and the hold.
    Stick([i32; 4], i32),
    /// `input::drag`.
    Drag(i32, i32, bool),
    /// `input::clear_toggles`.
    ClearToggles,
}

/// Sets whether the move stick is held (`input::move_stick_held`).
pub fn set_move_stick_held(held: bool) {
    with(|h| h.move_stick_held = held);
}

pub(crate) fn input_event(e: InputEvent) {
    with(|h| h.input_events.push(e));
}

/// What the code under test gave the host's input, oldest first.
#[must_use]
pub fn input_events() -> Vec<InputEvent> {
    with(|h| h.input_events.clone())
}

/// An input recording's state, as a test sets it (none by default).
#[derive(Debug, Clone, Default)]
pub struct MovieState {
    /// `movie::active`.
    pub active: bool,
    /// `movie::playing`.
    pub playing: bool,
    /// `movie::clock`.
    pub clock: Option<f64>,
    /// The menu choices a playing recording gives, by screen, in order.
    pub menus: Vec<(u64, crate::movie::MenuChoice)>,
}

/// Sets the input recording's state.
pub fn set_movie(state: MovieState) {
    with(|h| h.movie = state);
}

/// The menu choices the code under test recorded, oldest first.
#[must_use]
pub fn movie_menus() -> Vec<(u64, crate::movie::MenuChoice)> {
    with(|h| h.movie_menus.clone())
}

/// The free mouse in the game's menus, as a test sets it.
#[derive(Debug, Clone, Copy, Default)]
pub struct MouseState {
    /// `mouse::game_pointer`.
    pub pointer: Option<crate::mouse::Pointer>,
    /// The notches `mouse::wheel_take` gives next (then 0).
    pub wheel: i32,
    /// `mouse::left_held`.
    pub left_held: bool,
}

/// Sets the free mouse.
pub fn set_mouse(state: MouseState) {
    with(|h| h.mouse = state);
}

/// Runs an A/B's side 1 for a switch: `paths::ab_value` of that name gives `value` (`None`: no A/B for it).
pub fn set_ab(name: &str, value: Option<i32>) {
    with(|h| match value {
        Some(v) => {
            h.ab.insert(name.to_owned(), v);
        }
        None => {
            h.ab.remove(name);
        }
    });
}

/// The lines logged so far, oldest first.
#[must_use]
pub fn log_lines() -> Vec<(Level, String)> {
    with(|h| h.log.clone())
}

/// Sets the host's clock (and the thread's CPU time with it).
pub fn set_now(ns: i64) {
    with(|h| {
        h.now = ns;
        h.cpu = ns;
    });
}

/// Moves the host's clock on.
pub fn advance(ns: i64) {
    with(|h| {
        h.now += ns;
        h.cpu += ns;
    });
}

/// Each read of the clock moves it (and the CPU time) on by `ns` from now: for a test of code that runs until its
/// own deadline passes.
pub fn set_tick(ns: i64) {
    with(|h| h.tick = ns);
}

/// Moves the thread's CPU time on by `ns` of user time (the wall clock with it): a script's own work.
pub fn spend_user(ns: i64) {
    with(|h| {
        h.now += ns;
        h.cpu += ns;
    });
}

/// Moves the thread's CPU time on by `ns` of the kernel's time (the wall clock with it): page faults, zram.
pub fn spend_sys(ns: i64) {
    with(|h| {
        h.now += ns;
        h.cpu += ns;
        h.sys += ns;
    });
}

/// Moves the wall clock alone on by `ns`: the thread waited off its core.
pub fn wait(ns: i64) {
    with(|h| h.now += ns);
}

/// Sets the version line and the build id.
pub fn set_build(version: &str, build_id: &str) {
    with(|h| {
        h.version = version.to_owned();
        h.build_id = build_id.to_owned();
    });
}

pub(crate) fn build_id() -> String {
    with(|h| h.build_id.clone())
}

/// Sets the language the game runs in: `code`, one of the game's, and `id`, the one chosen (a mod's game language's id,
/// else `code` again).
pub fn set_game_language(code: &str, id: &str) {
    with(|h| h.game_language = Some((code.to_owned(), id.to_owned())));
}

/// Gives a folder of the game's.
pub fn set_dir(which: crate::paths::Dir, path: &Path) {
    with(|h| {
        h.dirs.insert(which, path.to_owned());
    });
}

pub(crate) fn dir(which: crate::paths::Dir) -> Option<PathBuf> {
    // (the saves' folder is the user folder's unless a test gives it one, as the host's with no profile)
    with(|h| {
        h.dirs.get(&which).cloned().or_else(|| {
            (which == crate::paths::Dir::Saves).then(|| h.dirs.get(&crate::paths::Dir::User).cloned()).flatten()
        })
    })
}

/// Sets an environment switch.
pub fn set_switch(name: &str, value: &str) {
    with(|h| {
        h.switches.insert(name.to_owned(), value.to_owned());
    });
}

pub(crate) fn switch(name: &str) -> Option<String> {
    with(|h| h.switches.get(name).cloned())
}

/// The renderer's state on the rendering sites, as `host/nn_vi.c` would hold it (`crate::render`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Render {
    /// `hos_scene_rgba16f`.
    pub scene_rgba16f: bool,
    /// `hos_scene_rgba16f_wanted`.
    pub scene_rgba16f_wanted: bool,
    /// `hos_fixed_resolution`.
    pub fixed_resolution: bool,
    /// `hos_fixed_scale_bits` (1.0 at start, as the host's).
    pub fixed_scale_bits: u32,
    /// `hos_dynres_runs`.
    pub dynamic_frames: i32,
    /// `hos_res_module`.
    pub res_module: u64,
    /// Screenshots asked for (`hos_mod_screenshot`): the last ticket given.
    pub shots: i64,
    /// What every screenshot's state is (`hos_mod_screenshot_state`): 1 written (no file is made), 2 not, 0 waiting.
    pub shot_state: i32,
}

impl Default for Render {
    fn default() -> Self {
        Render {
            scene_rgba16f: false,
            scene_rgba16f_wanted: false,
            fixed_resolution: false,
            fixed_scale_bits: 0x3f80_0000,
            dynamic_frames: 0,
            res_module: 0,
            shots: 0,
            shot_state: 1,
        }
    }
}

/// The textures made for the game's UI, by slot.
#[must_use]
pub fn ui_textures() -> BTreeMap<u32, UiTexture> {
    with(|h| h.ui_textures.clone())
}

pub(crate) fn ui_texture_put(slot: u32, format: crate::textures::UiFormat, width: u32, height: u32, pixels: &[u8]) {
    with(|h| {
        let made = h.ui_textures.get(&slot).map_or(0, |t| t.made) + 1;
        h.ui_textures.insert(slot, UiTexture { format, width, height, pixels: pixels.to_vec(), made });
    });
}

/// The renderer's state on the rendering sites now.
#[must_use]
pub fn render() -> Render {
    with(|h| h.render)
}

/// Changes the renderer's state on the rendering sites (a test sets the host's switches, or reads what the sites did
/// with [`render`]).
pub fn with_render(f: impl FnOnce(&mut Render)) {
    with(|h| f(&mut h.render));
}

/// Sets a renderer's option.
pub fn set_renderer_option(id: i32, value: i32) {
    with(|h| {
        h.renderer_options.insert(id, value);
    });
}

pub(crate) fn renderer_option(id: i32) -> Option<i32> {
    with(|h| h.renderer_options.get(&id).copied())
}

/// Sets a TLS slot of the test's one guest thread.
pub fn tls_set(slot: u32, value: u64) {
    with(|h| {
        if let Some(s) = h.tls.get_mut(slot as usize) {
            *s = value;
        }
    });
}

pub(crate) fn tap(presses: &str) {
    with(|h| h.taps.push(presses.to_owned()));
}

/// The presses tapped so far, oldest first.
#[must_use]
pub fn taps() -> Vec<String> {
    with(|h| h.taps.clone())
}

/// The mods' controller as `host/pad_mods.c` and `host/pad_sdl.c` keep it: the host's records (the HID's bits,
/// sticks of +-32767), so the tests see what the wrappers hand the host.
#[derive(Default)]
struct PadHost {
    watching: bool,
    last: Option<HosPad>,
    /// The controllers' inputs (`hos_pad_raw`'s bits) a test said are held, whatever the game's read is.
    raw: Option<u32>,
    /// The game's input is not the pads' (an exclusive source's): `hos_pad_raw_player` says none.
    excluded: bool,
    /// A replay's word given to the game (the HID's order): `hos_pad_raw_player` gives it.
    given: Option<u32>,
    torn: bool,
    set: Option<(Option<HosPad>, u32)>,
    /// The transform handed to the host (`hos_pad_transform`): `None` none (null).
    transform: Option<crate::ffi::HosPadTransform>,
    presses: [i64; 16],
    item_use: u8,
    menu_button: i32,
    menu_presses: [u32; 4],
    pointer_held: bool,
    pointer: Option<(f64, f64)>,
    rumbles: Vec<(f64, i32)>,
    motion: Option<crate::input::Motion>,
    device: i32,
    /// How `hos_pad_device` answers instead of [`Self::device`] ([`set_pad_device_read`]).
    device_read: Option<fn() -> i32>,
}

/// Sets the player's controller as the game last read it (`hos_pad_last`'s record: the HID's bits, sticks of
/// +-32767); `None`: none read since watching began.
pub fn set_pad(pad: Option<HosPad>) {
    with(|h| h.pad.last = pad);
}

/// Sets the controllers' inputs held now (`hos_pad_raw`: a bit a `HOS_PAD_*`), the buttons themselves before the
/// player's bindings; `None`: none said.
pub fn set_pad_raw(raw: Option<u32>) {
    with(|h| h.pad.raw = raw);
}

/// The controllers' inputs held: those a test said ([`set_pad_raw`]), else the inputs of the buttons the game last
/// read ([`set_pad`]) by the bindings (a test's `setPad({ buttons: { l: true } })` holds the controller's L).
pub(crate) fn pad_raw() -> u32 {
    let (raw, last) = with(|h| (h.pad.raw, h.pad.last));
    raw.unwrap_or_else(|| {
        let held = last.filter(|p| p.connected != 0).map_or(0, |p| p.buttons);
        (0..16).filter(|c| held >> c & 1 != 0).fold(0, |all, c| {
            let at = crate::bindings::pad_input(c);
            u32::try_from(at).ok().filter(|&a| a < 32).map_or(all, |a| all | 1 << a)
        })
    })
}

/// Sets whether the game's input comes from elsewhere than the pads (an exclusive source, a replay): the chords' read
/// of them (`hos_pad_raw_player`) is then none, the menu's ([`pad_raw`]) as it was.
pub fn set_pad_excluded(on: bool) {
    with(|h| h.pad.excluded = on);
}

/// Sets the word a replay gives the game (the HID's order; `None`: no replay): what the chords read then.
pub fn set_pad_given(word: Option<u32>) {
    with(|h| h.pad.given = word);
}

/// Sets the motion the game is handed (`hos_pad_motion`); `None`: a controller lying still.
pub fn set_pad_motion(motion: Option<crate::input::Motion>) {
    with(|h| h.pad.motion = motion);
}

/// Sets the kind of controller the player plays with (`hos_pad_device`'s number, `HOS_PROMPT_*`; 0, the Switch's,
/// until set).
pub fn set_pad_device(device: i32) {
    with(|h| h.pad.device = device);
}

/// Has `hos_pad_device` answer by `read`, called at each ask outside the stand-in's own state (so it may ask the host
/// or the game anything, as the real host's does: since #4182 its answer with no pad read reads the start's Headset
/// row, host/headset_pad.c hos_headset_gamepad).
pub fn set_pad_device_read(read: fn() -> i32) {
    with(|h| h.pad.device_read = Some(read));
}

/// Makes every read of the last record torn (`hos_pad_last`'s -1), or not.
pub fn set_pad_torn(torn: bool) {
    with(|h| h.pad.torn = torn);
}

/// Whether the player's reads are recorded (`hos_pad_watch`).
#[must_use]
pub fn pad_watching() -> bool {
    with(|h| h.pad.watching)
}

/// What the code under test last set for the game to read (`hos_pad_set`): the replacement, if any, and the buttons
/// kept from the game, both by the HID's bits.
#[must_use]
pub fn published_pad() -> Option<(Option<HosPad>, u32)> {
    with(|h| h.pad.set)
}

/// The transform the code under test last handed the host (`hos_pad_transform`): `None` none.
#[must_use]
pub fn published_transform() -> Option<crate::ffi::HosPadTransform> {
    with(|h| h.pad.transform)
}

/// A press of A as the host takes one on a mod's pause menu button: counted for the button the cursor is on, true when
/// it is on one.
pub fn press_menu_button() -> bool {
    with(|h| {
        let slot = usize::try_from(h.pad.menu_button - 1).ok();
        slot.and_then(|i| h.pad.menu_presses.get_mut(i)).map(|n| *n += 1).is_some()
    })
}

/// Apply the native item-trigger reservation, including waiting for both buttons to be released.
pub fn filter_item_use(raw: u32, buttons: u32) -> u32 {
    with(|h| {
        if h.pad.item_use == 0 {
            return buttons;
        }
        let triggers = (1 << 8) | (1 << 9);
        if h.pad.item_use == 2 && (raw | buttons) & triggers == 0 {
            h.pad.item_use = 0;
        }
        buttons & !triggers
    })
}

/// Until when each button is held for the game (`hos_pad_press`), by its HID bit; 0 not held.
#[must_use]
pub fn pad_presses() -> [i64; 16] {
    with(|h| h.pad.presses)
}

/// Whether a mod's pointer capture holds the mouse (`hos_pointer_hold`).
#[must_use]
pub fn pointer_held() -> bool {
    with(|h| h.pad.pointer_held)
}

/// The window captures the mouse (`Some`, with the movement the next take gives, the sensitivity applied) or not.
pub fn set_pointer(motion: Option<(f64, f64)>) {
    with(|h| h.pad.pointer = motion);
}

/// The mods' rumbles handed to the host (`hos_rumble_mod`), oldest first: strength and ms (0 ends one).
#[must_use]
pub fn rumbles() -> Vec<(f64, i32)> {
    with(|h| h.pad.rumbles.clone())
}

/// The virtual key of a key's name (`input::key_vk`).
///
/// # Panics
///
/// When the name is no key's: a test's mistake.
fn vk(name: &str) -> c_int {
    crate::input::key_vk(name).and_then(|v| c_int::try_from(v).ok()).unwrap_or_else(|| panic!("{name:?} is no key"))
}

/// Sets a key down or up, by its name ([`crate::input::key_vk`]).
pub fn set_key(name: &str, down: bool) {
    let vk = vk(name);
    with(|h| {
        h.keys.insert(vk, down);
    });
}

/// A key pressed and let go before the game's next read of it (the control bridge's key presses, a quick tap).
pub fn tap_key(name: &str) {
    let vk = vk(name);
    with(|h| {
        h.key_taps.insert(vk);
    });
}

/// Sets whether the player's input is taken from the game.
pub fn set_input_taken(taken: bool) {
    with(|h| h.input_taken = taken);
}

/// Sets whether a UI window has the focus (and the player's input with it), as the renderer's UI tells the host.
pub fn set_ui_focus(focus: bool) {
    with(|h| h.ui_focus = focus);
}

/// Sets whether the UI window with the focus is popped out beside the game, which keeps its controllers.
pub fn set_popout_focus(focus: bool) {
    with(|h| h.popout_focus = focus);
}

/// A file of the game's RomFS.
pub fn put_romfs(rel: &str, bytes: &[u8]) {
    with(|h| {
        h.romfs.insert(rel.to_owned(), bytes.to_vec());
    });
}

/// A file of the game's RomFS taken away.
pub fn remove_romfs(rel: &str) {
    with(|h| {
        h.romfs.remove(rel);
    });
}

pub(crate) fn romfs_get(rel: &str) -> Option<Vec<u8>> {
    with(|h| h.romfs.get(rel).cloned())
}

pub(crate) fn romfs_list(rel: &str) -> Option<Vec<crate::romfs::Entry>> {
    let prefix = if rel.is_empty() { String::new() } else { format!("{}/", rel.trim_end_matches('/')) };
    with(|h| {
        let mut out: Vec<crate::romfs::Entry> = Vec::new();
        for (k, v) in &h.romfs {
            let Some(rest) = k.strip_prefix(&prefix) else { continue };
            let (name, is_dir) = match rest.split_once('/') {
                Some((d, _)) => (d, true),
                None => (rest, false),
            };
            if !out.iter().any(|e| e.name == name) {
                out.push(crate::romfs::Entry {
                    name: name.to_owned(),
                    is_dir,
                    size: if is_dir { 0 } else { v.len() as u64 },
                });
            }
        }
        (!out.is_empty()).then_some(out)
    })
}

pub(crate) fn write_file(path: &Path, data: &[u8]) {
    with(|h| {
        h.files.insert(path.to_owned(), data.to_vec());
    });
}

/// A file the code under test wrote with `files::atomic_write`.
#[must_use]
pub fn written(path: &Path) -> Option<Vec<u8>> {
    with(|h| h.files.get(path).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_maps_and_refuses_outside() {
        reset();
        map(0x1000_0000, 64);
        write_u64(0x1000_0008, 0x1122_3344_5566_7788);
        assert_eq!(read(0x1000_0008, 8), 0x1122_3344_5566_7788u64.to_le_bytes());
        assert!(range(0x1000_0000, 64).is_some());
        assert!(range(0x1000_0000, 65).is_none(), "one byte past the end");
        assert!(range(0x0fff_ffff, 2).is_none(), "one byte before the start");
        assert!(range(u64::MAX, 2).is_none(), "a range that wraps");
    }

    #[test]
    fn system_allocations_are_mapped_aligned_and_apart() {
        reset();
        let a = crate::mem::sys_alloc(0x18, 16).unwrap();
        let b = crate::mem::sys_alloc(8, 0x100).unwrap();
        assert_eq!(a, SYS_BASE);
        assert!(b >= a + 0x18 && b.is_multiple_of(0x100));
        assert!(range(b, 8).is_some());
        set_sys_fail(true);
        assert_eq!(crate::mem::sys_alloc(8, 8), None);
    }

    #[test]
    fn a_path_under_the_romfs_folder_is_relative() {
        reset();
        assert_eq!(romfs_rel("/g/romfs/Tex/a.zs"), None);
        set_romfs_dir(Some("/g/romfs"));
        assert_eq!(romfs_rel("/g/romfs/Tex/a.zs").as_deref(), Some("/Tex/a.zs"));
        assert_eq!(romfs_rel("/g/romfsx/Tex/a.zs"), None);
    }

    #[test]
    fn a_playing_recordings_menu_choices_are_taken_once_by_screen() {
        use crate::movie::MenuChoice;
        reset();
        set_movie(MovieState {
            playing: true,
            menus: vec![(1, MenuChoice::Focus(0x10)), (2, MenuChoice::ItemKey("Bow".into()))],
            ..MovieState::default()
        });
        assert_eq!(crate::movie::menu_take(2, false), Some(MenuChoice::ItemKey("Bow".into())));
        assert_eq!(crate::movie::menu_take(2, false), None);
        assert_eq!(crate::movie::menu_take(1, false), Some(MenuChoice::Focus(0x10)));
        crate::movie::menu(3, &MenuChoice::Focus(4));
        assert_eq!(movie_menus(), [(3, MenuChoice::Focus(4))]);
    }

    #[test]
    fn the_wheel_is_taken_once() {
        reset();
        set_mouse(MouseState { wheel: 2, ..MouseState::default() });
        assert_eq!(crate::mouse::wheel_take(), 2);
        assert_eq!(crate::mouse::wheel_take(), 0);
        crate::input::drag(1, -2, true);
        assert_eq!(input_events(), [InputEvent::Drag(1, -2, true)]);
    }

    #[test]
    fn a_guest_thread_has_its_own_context() {
        reset();
        assert!(crate::call::current_ctx().is_null(), "no guest thread");
        set_own_sp(Some(0x7000));
        let c = crate::call::current_ctx();
        assert!(!c.is_null());
        // SAFETY: the stand-in's own context, alive until the next reset; nothing else borrows it.
        assert_eq!(unsafe { (*c).x[31] }, 0x7000);
        assert_eq!(crate::call::own_thread_sp(), Some(0x7000));
    }

    #[test]
    fn a_wait_on_a_guest_word_ends_when_it_moved_and_wakes_are_noted() {
        reset();
        map(0x1000_0000, 16);
        write_u32(0x1000_0004, 3);
        assert!(crate::mem::wait32(0x1000_0004, 2, Some(1)), "the word holds 3, not 2: at once");
        assert!(!crate::mem::wait32(0x1000_0004, 3, Some(1)), "still 3: the time runs out");
        assert!(!crate::mem::wait32(0x1000_0006, 0, None), "not aligned: no word");
        crate::mem::wake32(0x1000_0004, true);
        assert_eq!(wakes(), [(0x1000_0004, true)]);
    }

    #[test]
    fn key_names_are_the_keybind_rows() {
        use crate::input::key_vk;
        assert_eq!(key_vk("PageUp"), Some(0x21));
        assert_eq!(key_vk("Page Up"), None, "no such name");
        assert_eq!(key_vk("\\"), Some(0xDC));
        assert_eq!(key_vk("Num0"), Some(0x60));
    }

    #[test]
    fn romfs_lists_a_folder() {
        reset();
        put_romfs("Message/a.msbt", b"aa");
        put_romfs("Message/Sub/b.msbt", b"b");
        let mut names: Vec<_> = romfs_list("Message").unwrap().into_iter().map(|e| (e.name, e.is_dir)).collect();
        names.sort();
        assert_eq!(names, [("Sub".to_owned(), true), ("a.msbt".to_owned(), false)]);
        assert!(romfs_list("Nothing").is_none());
    }
}
