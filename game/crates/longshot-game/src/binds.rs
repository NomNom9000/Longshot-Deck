//! The controls' bindings, the game's (`binds::Table`, kept by [`DocOptions`] beside the settings file's lines): the
//! `game.h` entries through which the host reads them and the menu changes them. Every change is written to the
//! file's `pad_` and `key_` lines where it is made.

use core::ffi::c_int;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use binds::Set;

use crate::settings_now::DocOptions;

/// Moves on when the copy the host takes changes (never 0, the host's "none taken yet").
static GENERATION: AtomicU32 = AtomicU32::new(1);
/// The copy the host takes: the bindings with Sprint's row and Toggle as they were published with them.
static PUBLISHED: Mutex<Option<GameBinds>> = Mutex::new(None);
/// Moved on when Sprint's control is reset: a toggled sprint ends.
static SPRINT_RESETS: AtomicU32 = AtomicU32::new(0);
/// The keyboard the default keys are laid out for (`binds::KEYBOARDS`), for the Insert menu's keys.
static KEYBOARD: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
thread_local! {
    /// (a test's own: the tests run side by side, each document laying its keys out)
    static TEST_KEYBOARD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The keyboard the bindings were laid out for: set as they change.
pub(crate) fn set_keyboard(keyboard: usize) {
    #[cfg(test)]
    TEST_KEYBOARD.set(keyboard);
    KEYBOARD.store(keyboard, Ordering::Relaxed);
}

/// The keyboard the default keys are laid out for (`binds::KEYBOARDS`). Any thread.
pub(crate) fn keyboard() -> usize {
    #[cfg(test)]
    {
        TEST_KEYBOARD.get()
    }
    #[cfg(not(test))]
    {
        KEYBOARD.load(Ordering::Relaxed)
    }
}

/// The bindings, Sprint's row and its Toggle made the host's copy, together.
pub(crate) fn publish(slots: binds::Slots, sprint: bool, sprint_toggle: bool) {
    game_core::in_play::set_faces([false, true].map(|keys| slots.act_faces(keys)));
    game_core::in_play::set_inputs([false, true].map(|keys| slots.act_inputs(keys)));
    let next = GameBinds {
        pad: slots.pad,
        key: slots.key,
        sprint_resets: SPRINT_RESETS.load(Ordering::Acquire),
        sprint: u8::from(sprint),
        sprint_toggle: u8::from(sprint_toggle),
    };
    let mut held = PUBLISHED.lock().unwrap_or_else(PoisonError::into_inner);
    if *held != Some(next) {
        *held = Some(next);
        // (never 0, also past the last)
        if GENERATION.fetch_add(1, Ordering::AcqRel) == u32::MAX {
            GENERATION.fetch_add(1, Ordering::AcqRel);
        }
    }
}

/// The bindings as the host copies them: each control's gamepad inputs (`HOS_PAD_*`, -1 none) and keys (Windows key
/// codes, 0 none), by control (`HOS_SW_*`, then `HOS_KEY_*`), with Sprint's row and Toggle.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameBinds {
    /// The gamepad's inputs.
    pub pad: [[i8; 2]; 38],
    /// The keys.
    pub key: [[u8; 2]; 38],
    /// Moves on when Sprint's control is reset.
    pub sprint_resets: u32,
    /// The Sprint row: 1 on.
    pub sprint: u8,
    /// Sprint's Toggle: 1 on.
    pub sprint_toggle: u8,
}

fn doc() -> std::sync::Arc<DocOptions> {
    crate::options::early_doc()
}

fn control(button: c_int) -> Option<usize> {
    usize::try_from(button).ok().filter(|&b| b < binds::N)
}

fn set_of(set: c_int) -> Option<Set> {
    match set {
        0 => Some(Set::Pad),
        1 => Some(Set::Key),
        _ => None,
    }
}

/// The automatic layout made the first controller's now, before the prompts' files are served: the game places the
/// action ring's buttons once, as it makes the ring, so a layout that comes with the first frame is too late for them.
/// A layout of the player's choice is left alone. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_binds_auto_layout() {
    doc().refresh_controller_layout();
}

/// Moves on when the bindings change: `game_binds_read` again. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_binds_generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}

/// The bindings now, copied into `out`. Any thread.
///
/// # Safety
///
/// `out` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_binds_read(out: *mut GameBinds) {
    // SAFETY: the caller's contract.
    let Some(out) = (unsafe { out.as_mut() }) else { return };
    let _opened = doc(); // (the first read may come before game_init: opening publishes)
    if let Some(copy) = *PUBLISHED.lock().unwrap_or_else(PoisonError::into_inner) {
        *out = copy;
    }
}

/// A control's slot (0 or 1): `set` 0 the gamepad's input (-1 none), 1 the key (0 none); `set` 2, Sprint's layout
/// moves (button and slot unused); set 3 asks for the Insert menu's face positions, with Back, Confirm and Compact in
/// ascending nibbles, bit 12 when a custom choice is active, and face + 1 in bits 13–15. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_binding(set: c_int, button: c_int, slot: c_int) -> c_int {
    if set == 2 {
        return c_int::try_from(doc().with_binds(binds::Table::sprint_auto)).unwrap_or(0);
    }
    if set == 3 {
        return crate::menu_input::face_positions();
    }
    let none = if set == 0 { -1 } else { 0 };
    let (Some(set), Some(button), Ok(slot)) = (set_of(set), control(button), usize::try_from(slot)) else {
        return none;
    };
    doc().with_binds(|t| t.binding(set, button, slot))
}

/// A control's slot set as an edit sets it (-1 or 0 clears it).
#[unsafe(no_mangle)]
pub extern "C" fn game_bind(set: c_int, button: c_int, slot: c_int, code: c_int) {
    let (Some(set), Some(button), Ok(slot)) = (set_of(set), control(button), usize::try_from(slot)) else { return };
    doc().change_binds(|t| t.set(set, button, slot, code));
}

/// A rebind that asks first (`binds::Table::rebind`): 1 when it bound, `conflicts` the controls that use the input.
///
/// # Safety
///
/// `conflicts` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_rebind_control(
    set: c_int,
    button: c_int,
    slot: c_int,
    code: c_int,
    approved: u64,
    conflicts: *mut u64,
) -> c_int {
    let mut out = (false, 0);
    if let (Some(set), Some(button), Ok(slot)) = (set_of(set), control(button), usize::try_from(slot)) {
        out = if approved & binds::REBIND_PROBE != 0 {
            doc().with_binds(|t| t.clone().rebind(set, button, slot, code, approved))
        } else {
            doc().change_binds(|t| t.rebind(set, button, slot, code, approved))
        };
    }
    // SAFETY: the caller's contract.
    if let Some(c) = unsafe { conflicts.as_mut() } {
        *c = out.1;
    }
    c_int::from(out.0)
}

/// Whether a control's inputs are its defaults, with Sprint as it is now.
#[unsafe(no_mangle)]
pub extern "C" fn game_binding_is_default(button: c_int) -> c_int {
    let Some(button) = control(button) else { return 1 };
    let d = doc();
    let sprint = d.sprint_on();
    let pc_layout = d.controller_defaults_use_pc();
    c_int::from(d.with_binds(|t| t.is_default(button, sprint, pc_layout)))
}

/// One control's inputs back to its defaults.
#[unsafe(no_mangle)]
pub extern "C" fn game_binding_reset(button: c_int) {
    let Some(button) = control(button) else { return };
    let d = doc();
    let sprint = d.sprint_on();
    if button == binds::control::SPRINT {
        SPRINT_RESETS.fetch_add(1, Ordering::AcqRel);
    }
    let pc_layout = d.controller_defaults_use_pc();
    d.change_binds(|t| t.reset(button, sprint, pc_layout));
}
