//! The C records, function types and constants `host/game_host.h`'s declarations take ([`crate::ffi`], generated from
//! the header), each laid out as the host's header that defines it says (`game_call.h`, `input_movie.h`, `romfs.h`,
//! `game_host.h`, `mod_watch.h`, `prompt_guides.h`).

use core::ffi::{c_char, c_int, c_void};

/// `GameCallMore` of `host/game_call.h`: what a call made as the game's own code makes it adds (x8, LR, the float
/// results).
#[repr(C)]
#[derive(Debug)]
pub struct GameCallMore {
    /// Whether `x8` is given.
    pub set_x8: c_int,
    /// AAPCS64's indirect result: the address the callee writes a returned record to.
    pub x8: u64,
    /// Whether `lr` is given.
    pub set_lr: c_int,
    /// The return address the callee sees.
    pub lr: u64,
    /// Not null: the callee's s0 (the low 32 bits of v0) after the call.
    pub s0: *mut f32,
    /// Not null: the callee's s1 after the call.
    pub s1: *mut f32,
    /// How many of `vargs` are set into v0 and up (0 to 8).
    pub nvargs: c_int,
    /// The float arguments, each a vector register's low 64 bits.
    pub vargs: *const u64,
    /// Not null: four values, the low 64 bits of the callee's v0 to v3.
    pub vret: *mut u64,
}

/// One player camera update of an input recording's (`MovieCam` of `host/input_movie.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MovieCam {
    /// The camera's update, counted.
    pub n: u32,
    /// The frame it is in.
    pub f: u32,
    /// Whether the native mouse camera was on.
    pub native: u8,
    /// Whether the game left the camera free.
    pub free: u8,
    /// Whether the player's own stick turned it.
    pub held: u8,
    /// Whether the mouse turned it.
    pub moved: u8,
    /// The degrees taken off the yaw.
    pub dyaw: f32,
    /// The degrees added to the pitch.
    pub dpitch: f32,
    /// The camera's update within frame `f`.
    pub i: u32,
    /// Playing: the recording's view was written into the camera's block at this update, so the mouse camera takes
    /// the block's angles as its own.
    pub put: u32,
    /// The mouse's angles are put back only while the mouse turned a camera last; 0 in a recording from before that,
    /// whose are put back but for the stick's turns.
    pub last: u32,
}

/// One menu choice of an input recording's (`MovieMenu` of `host/input_movie.h`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct MovieMenu {
    /// The frame it is at.
    pub f: u32,
    /// 1 a focus change, 2 an item choice.
    pub kind: u8,
    /// Whether a replay took it.
    pub used: u8,
    /// The menu screen.
    pub screen: u64,
    /// A focus change's button.
    pub button: u64,
    /// An item choice's key, NUL-ended.
    pub key: [c_char; 64],
}

const _: () = {
    assert!(core::mem::offset_of!(MovieMenu, screen) == 8);
    assert!(core::mem::offset_of!(MovieMenu, key) == 24);
    assert!(core::mem::size_of::<MovieMenu>() == 88);
};

/// A file of the host's RomFS index, opened (`HosRomfsFile` of `host/romfs.h`).
#[repr(C)]
pub struct HosRomfsFile {
    _opaque: [u8; 0],
}

/// What `hos_romfs_list` calls for each entry of a folder (`HosRomfsVisit`).
pub type HosRomfsVisit = unsafe extern "C" fn(arg: *mut c_void, name: *const c_char, is_dir: c_int, size: u64);

/// The controller as the game reads it, for the mods (`HosPad` of `host/game_host.h`): the HID's button bits (A 0, B 1,
/// X 2, Y 3, LS 4, RS 5, L 6, R 7, ZL 8, ZR 9, Plus 10, Minus 11, Left 12, Up 13, Right 14, Down 15) and the sticks,
/// -32767 to 32767 an axis, y up.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HosPad {
    /// 1 when a controller is connected.
    pub connected: i32,
    /// The buttons held, the HID's bits.
    pub buttons: u32,
    /// Left x, left y, right x, right y.
    pub stick: [i32; 4],
}

const _: () = assert!(core::mem::size_of::<HosPad>() == 24);

/// A transform of what the game reads (`host/game_host.h`'s `HosPadTransform`, `hos_pad_transform`): each stick axis
/// and the native mouse camera's motion across and down times a factor (1: as read), and the motion sensor seen with
/// some of the controller's axes reversed (`motion` bits 0 to 2: x, y, z).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HosPadTransform {
    /// Left x, left y, right x, right y.
    pub stick: [f32; 4],
    /// The native mouse camera's motion across and down.
    pub mouse: [f32; 2],
    /// The controller's axes reversed for the motion sensor: bit 0 x (to its right), 1 y (toward its top edge), 2 z
    /// (out of its face).
    pub motion: u32,
    /// 0.
    pub reserved: u32,
}

impl Default for HosPadTransform {
    /// The identity: everything as read.
    fn default() -> Self {
        Self { stick: [1.0; 4], mouse: [1.0; 2], motion: 0, reserved: 0 }
    }
}
const _: () = assert!(core::mem::size_of::<HosPadTransform>() == 32);

/// One event of the mods' network engine (`HosNetEvent` of `host/game_host.h`): its strings and bytes are the host's,
/// copied out and given back with `hos_net_event_free`.
#[repr(C)]
#[derive(Debug)]
pub struct HosNetEvent {
    /// `HOS_NET_EV_*`: 1 opened, 2 data, 3 closed.
    pub kind: c_int,
    /// The game's number of the connection.
    pub conn: u32,
    /// `HOS_NET_OK` (0) or `HOS_NET_E_*`.
    pub result: c_int,
    /// (opened, a fetch) the HTTP status.
    pub status: c_int,
    /// (closed, a WebSocket) the close code, 1006 when not closed cleanly.
    pub code: c_int,
    /// (data) a binary message.
    pub binary: c_int,
    /// (opened) the URL after redirects, or null.
    pub url: *mut c_char,
    /// (opened, a fetch) `"name: value\n"` lines, names lower case, or null.
    pub headers: *mut c_char,
    /// (opened, a WebSocket) the protocol the server chose, or null.
    pub protocol: *mut c_char,
    /// (closed) the close reason, or what failed, or null.
    pub reason: *mut c_char,
    /// (data) the bytes.
    pub data: *mut u8,
    /// Their length.
    pub len: usize,
}

/// `HosInputMovieStatus` (`input_movie.h`): what is recorded or played now, as `hos_input_movie_status` fills it.
#[repr(C)]
#[derive(Debug, Clone)]
#[allow(missing_docs, reason = "each field is input_movie.h's, which says what it holds")]
pub struct HosInputMovieStatus {
    pub mode: c_int,
    pub started: c_int,
    pub held: c_int,
    pub diverged: c_int,
    pub frame: u32,
    pub end: u32,
    pub link_apart: u32,
    pub link_checked: u32,
    pub syncs: u32,
    pub anchors: u32,
    pub anchors_wanted: u32,
    pub largest: f32,
    pub path: [u8; 512],
    pub why: [u8; 128],
    pub last_over: c_int,
    pub last_clean: c_int,
    pub last_diverged: c_int,
    pub last_frame: u32,
    pub last_end: u32,
    pub last_syncs: u32,
}

/// `PgStartupPlacement` (`prompt_guides.h`): the System page's Guide's placement, which the prompts mod lays out
/// (its `guide::Placement`); host-sys hands it through.
#[repr(C)]
pub struct PgStartupPlacement {
    _opaque: [u8; 0],
}

/// `GameBinds` (game/game.h): the bindings as `longshot-game` publishes them (its binds.rs).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GameBinds {
    /// Each control's gamepad inputs (`HOS_PAD_*`, -1 none).
    pub pad: [[i8; 2]; 38],
    /// Its keys (Windows key codes, 0 none).
    pub key: [[u8; 2]; 38],
    /// Moves on when Sprint's control is reset.
    pub sprint_resets: u32,
    /// The Sprint row: 1 on.
    pub sprint: u8,
    /// Sprint's Toggle: 1 on.
    pub sprint_toggle: u8,
}
const _: () = assert!(size_of::<GameBinds>() == 160);
