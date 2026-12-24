//! The game itself, typed: its addresses and fields, its structs, calls into it, the game services and the core fixes.
//!
//! game/DESIGN.md says what this crate owns and how it fits with the others. In short:
//!
//! - [`layout`]: every named guest address and field offset, and the `#[repr(C)]` mirrors of the game's structs.
//!   No raw offset is written anywhere else; [`mem`] reads and writes them, bounded.
//! - [`locations`]: the functions and data each game build names; [`call`]: calling the game's functions.
//! - [`flags`] and the game services the API reads through: [`actors`], [`attach`], [`camera`], [`items`], [`pad`],
//!   [`pause`], [`player`], [`queries`], [`rays`], [`rewards`], [`rules`], [`skips`], [`songs`], [`spawn`],
//!   [`state`], [`texts`], [`watch`], [`travel`].
//! - The core, always on: [`fixes`], [`state_tap`], [`menus`], [`session`], [`heart_protection`], [`invincible`], and
//!   [`engine::install`], which installs every engine callback of the site tables (a row's `engine`) that belongs to the core.
//!
//! There is no `unsafe` here and nothing exported: guest memory is the `guest` crate's, the host is `host-sys`'s.

pub mod call;
pub mod layout;
pub mod locations;
pub mod log_lines;
pub mod mem;
mod note_ring;

pub mod flag_exp;
pub mod flags;
pub mod guard;

pub mod action_prompt;
pub mod actors;
pub mod anim;
pub mod attach;
pub mod bridge;
pub mod camera;
pub mod controls;
pub mod debug;
pub mod edits;
pub mod heart_gauge;
pub mod heart_protection;
pub mod hud;
pub mod in_play;
pub mod invincible;
pub mod items;
pub mod layouts;
pub mod magic;
pub mod map;
pub mod materials;
pub mod menus;
pub mod narration;
pub mod nav;
pub mod ocarina;
pub mod output;
pub mod pad;
pub mod pad_light;
pub mod particles;
pub mod pause;
pub mod pause_buttons;
pub mod player;
pub mod pose;
pub mod prompts;
pub mod queries;
pub mod quick_select;
pub mod rays;
pub mod render;
pub mod rewards;
pub mod rules;
pub mod save_now;
pub mod session;
pub mod skips;
pub mod songs;
pub mod sounds;
pub mod spawn;
pub mod state;
pub mod state_tap;
pub mod texts;
pub mod title;
pub mod title_menu;
pub mod travel;
pub mod triggers;
pub mod video;
pub mod watch;

pub mod engine;
pub mod equipment;
pub mod fixes;
pub mod foveated;
pub mod gear;

/// A mutex's lock, taken whether or not a holder panicked (the game build aborts on a panic; tests go on).
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
