//! The host's reads for the In play controls (host/nn_hid.c `act_step`): what their inputs press now.

use core::ffi::c_int;
use game_core::in_play::{self, INPUTS, Input, Presses};
use std::sync::{Mutex, PoisonError};

/// Whether the In play controls may move a hint's icon off the button it is of: the texts are to follow them then
/// (host/prompts.c `hos_prompts_live`).
#[unsafe(no_mangle)]
pub extern "C" fn game_in_play_moves_hints() -> c_int {
    c_int::from(in_play::moves_hints())
}

/// Whether an In play roll keeps the game from finding anything beside Link now: a recording writes it with the frame's
/// buttons (host/input_movie.h).
#[unsafe(no_mangle)]
pub extern "C" fn game_in_play_rolls() -> c_int {
    c_int::from(in_play::rolling())
}

/// [`game_in_play_rolls`] as a recording had it, at each read a replay gives.
#[unsafe(no_mangle)]
pub extern "C" fn game_in_play_play_rolls(rolls: c_int) {
    in_play::play_rolling(rolls != 0);
}

/// An input the In play controls hold, at one read of the controllers.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GameInPlayInput {
    /// Which it is: a `HOS_PAD_*`, or a Windows key code.
    pub id: u32,
    /// The controls it is bound to, a bit each from `HOS_KEY_ACT_JUMP`.
    pub rows: u32,
    /// Whether it is down.
    pub down: u32,
}

/// `game_in_play_input(keys, inputs, count, taken)`: the game's buttons the inputs of the In play controls press now.
/// `keys` is 1 for the keyboard's inputs and 0 for the gamepads', each with presses of its own. `taken` gets a bit for
/// each input, by its place, that is not the button it is bound to. The input thread.
///
/// # Safety
/// `inputs` is null or `count` readable records, `taken` null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_in_play_input(
    keys: c_int,
    inputs: *const GameInPlayInput,
    count: c_int,
    taken: *mut u32,
) -> u64 {
    static PRESSES: Mutex<Option<[Presses; 2]>> = Mutex::new(None);
    let count = usize::try_from(count).unwrap_or(0).min(INPUTS);
    // SAFETY: the caller's contract.
    let given = if inputs.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(inputs, count) } };
    let mut all = [Input::default(); INPUTS];
    for (to, i) in all.iter_mut().zip(given) {
        *to = Input { id: i.id, rows: i.rows, down: i.down };
    }
    let mut presses = PRESSES.lock().unwrap_or_else(PoisonError::into_inner);
    let presses = &mut presses.get_or_insert_with(Default::default)[usize::from(keys != 0)];
    let (buttons, took) = presses.step(&all[..given.len()], in_play::read);
    in_play::note_rolls(presses);
    // SAFETY: the caller's contract.
    if let Some(taken) = unsafe { taken.as_mut() } {
        *taken = took;
    }
    buttons
}
