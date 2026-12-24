//! The action ring's screen (`UIDoCommandScreen`, the layout `DoCommand_00`): what its update reads to show a command
//! on a face button (build e0f3ccfa).
//!
//! Each frame the screen's update (`f_80a8bb30`) reads the game data's struct flag that holds the ring's command, as the
//! game's own behaviour nodes (`OneShotOpenDoCommand`, `OneShotCloseDoCommand`) last wrote it: first the button, an
//! enum's value (its name's hash) put in the screen at `+0x2d0`, and later the command's name, a String64 member whose
//! text pointer goes in a stack slot (`[x29 + 24]`). The command is a label of `LayoutMsg/DoCommand_00.msbt` (`Talk`,
//! `Check`, `FatalBlow` ...), whose text the screen puts on the button's label pane; `Empty` shows none.

use crate::mem::Field;

/// The screen's "read the ring's flags again" byte: 1 makes its per-frame update (`f_80a8b620`) run the read and apply
/// (`f_80a8bb30`) at once; otherwise that runs only when the game's setters mark one of the flags changed.
pub const SCREEN_REAPPLY: Field<u8> = Field::new(0x2dd);
/// The screen's record at the per-frame update's entry: x0.
pub const UPDATE_SCREEN_REG: usize = 0;
/// The screen's mode as the game's open node last set it (its second argument; 0 once the close node closed a mode-1
/// ring): a ring the game has not opened is 0.
pub const SCREEN_MODE: Field<u32> = Field::new(0x2e0);
/// The screen's own open in its table: `(screen, 1)` plays its In.
pub const SCREEN_OPEN_SLOT: u64 = 0x28;
/// In the game's close node (`OneShotCloseDoCommand`, `f_80464a90`), after it found the screen: the screen (x0).
pub const CLOSE_SCREEN_REG: usize = 0;
/// ... and the mode it closes (x19, its argument).
pub const CLOSE_MODE_REG: usize = 19;
/// The screen's button, as its update read it: an enum value's hash (one of [`BUTTONS`]).
pub const SCREEN_BUTTON: Field<u32> = Field::new(0x2d0);
/// The text the screen last put on a label, by its place in [`COMMANDS_FILE`]: the update skips a command whose text this
/// is, whichever button it is on now. [`NO_TEXT`] for none.
pub const SCREEN_TEXT: Field<u64> = Field::new(0x2e8);
/// No text ([`SCREEN_TEXT`]), as the update has it before it looks one up.
pub const NO_TEXT: u64 = u64::MAX;
/// The screen's record: x19 in its update.
pub const SCREEN_REG: usize = 19;
/// The update's frame pointer, x29: the command's text pointer is at `+24` from it.
pub const FRAME_REG: usize = 29;
/// The command's text pointer, from the frame pointer.
pub const COMMAND_SLOT: Field<u64> = Field::new(24);
/// The member read's answer, w0: bit 0 when the struct had the member.
pub const FOUND_REG: usize = 0;
/// The button enum's values by the Switch's button (the hashes of their names, as the update compares them). The enum
/// and the layout have an L too, but the ring draws no icon for it: a mod is not given it.
pub const BUTTONS: [(&str, u32); 4] = [("A", 0x54dc_f7ce), ("B", 0xcca6_6a8a), ("X", 0x2814_d70c), ("Y", 0xdd29_f651)];
/// The enum's L, which the ring shows alone, with no face buttons around it.
pub const L: u32 = 0xf339_7f3f;
/// The game's message file of the commands: its labels are the commands' names.
pub const COMMANDS_FILE: &str = "LayoutMsg/DoCommand_00.msbt";
/// The command that shows nothing.
pub const EMPTY: &str = "Empty";
/// The most bytes a command's name has (the game keeps it in a String64: 63 and its end).
pub const COMMAND_MAX: usize = 63;
