//! GameDataMgr, the game's flags: its typed containers and their entries.
//!
//! A flag is named by the MurmurHash3 (x86, 32 bits, seed 0) of its name ("PlayerStatus.Life" is `0x31ab5580`) and
//! kept in one typed container of GameDataMgr. A container's header holds its entry count at +8, its entries at +16,
//! and a `{u32 hash, u32 entry}` table at +24, probed from `hash % size` (the size at +36) and walked on, a hash of 0
//! ending it. The game's own Bool getter (`f_8022d9c0`) reads the Bool entries exactly so (+24 the entries, +16 their
//! count, +32 the table, +44 its size, from the manager: the container is at +8), and the String64 getter hands back
//! the entry's text pointer (+0x68). An array flag's entry holds its value count (fixed for the run: its list's
//! `TotalSize`) at +0x20 and a pointer to the values at +0x28; the game's IntArray getter (`f_83766540`) reads element
//! `i` at `[[entry + 0x28] + 4 * i]` once `i` is below the count, and its BoolArray getter (`f_83764460`) bit `i % 32`
//! of the `i / 32`th word.

use crate::mem::Field;

/// A container of GameDataMgr: where it is in the manager, the size of its entries, and where an entry keeps its
/// value (a String64's: a pointer to its text; an array's: a pointer to its values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Container {
    /// The container's offset in GameDataMgr.
    pub at: u64,
    /// One entry's size.
    pub stride: u64,
    /// The value's offset in an entry.
    pub value: u64,
}

/// The Bool container (one byte each).
pub const BOOL: Container = Container { at: 0x008, stride: 0x18, value: 0x16 };
/// The Int container (an `s32` each).
pub const INT: Container = Container { at: 0x0c8, stride: 0x28, value: 0x1c };
/// The Float container (an `f32` each).
pub const FLOAT: Container = Container { at: 0x188, stride: 0x28, value: 0x1c };
/// The Enum container (a `u32` each).
pub const ENUM: Container = Container { at: 0x248, stride: 0x38, value: 0x1c };
/// The String64 container (a pointer to the text each).
pub const TEXT: Container = Container { at: 0x608, stride: 0x108, value: 0x68 };
/// Of [`TEXT`]'s container: how many changes made this frame wait to be put in the flags (its low 20 bits), how many the
/// list holds and the list (`f_80a9aa00`, which the game's reads look in before the flags themselves).
pub const TEXT_WAITING: Field<u32> = Field::new(0x38);
/// See [`TEXT_WAITING`].
pub const TEXT_WAITING_ROOM: Field<u32> = Field::new(0x28);
/// See [`TEXT_WAITING`].
pub const TEXT_WAITING_LIST: Field<u64> = Field::new(0x30);
/// The bits of [`TEXT_WAITING`] that count.
pub const TEXT_WAITING_MASK: u32 = 0xf_ffff;
/// One waiting change's size: its text's pointer first, its flag's hash at [`TEXT_CHANGE_HASH`].
pub const TEXT_CHANGE_SIZE: u64 = 88;
/// See [`TEXT_CHANGE_SIZE`].
pub const TEXT_CHANGE_HASH: u64 = 80;
/// The UInt container (a `u32` each).
pub const UINT: Container = Container { at: 0x788, stride: 0x28, value: 0x1c };

/// The BoolArray container (a bit each, 32 to a `u32`; its `value`, as every array's, the pointer to them).
pub const BOOL_ARRAY: Container = Container { at: 0x068, stride: 0x40, value: 0x28 };
/// The IntArray container (an `s32` each).
pub const INT_ARRAY: Container = Container { at: 0x128, stride: 0x40, value: 0x28 };
/// The EnumArray container (a `u32` each: its value's name hashed, as an Enum's).
pub const ENUM_ARRAY: Container = Container { at: 0x2a8, stride: 0x50, value: 0x28 };
/// The UIntArray container (a `u32` each).
pub const UINT_ARRAY: Container = Container { at: 0x7e8, stride: 0x40, value: 0x28 };
/// An array entry's value count.
pub const ARRAY_LENGTH: Field<u32> = Field::new(0x20);
/// An array of more values than this is no array entry: a wrong layout (the game's longest has 936).
pub const ARRAY_MAX: u32 = 4096;

/// In a container's header (from the container's offset): the entry count.
pub const HEADER_COUNT: Field<u32> = Field::new(8);
/// ... the entries.
pub const HEADER_ENTRIES: Field<u64> = Field::new(16);
/// ... the `{hash, entry}` table.
pub const HEADER_TABLE: Field<u64> = Field::new(24);
/// ... the table's size in slots.
pub const HEADER_SIZE: Field<u32> = Field::new(36);
/// The header's bytes read in one copy: from +8 (the count) to +40 (past the size).
pub const HEADER_SPAN: (u64, usize) = (8, 32);

/// One slot of a container's table: `{u32 hash, u32 entry index}`.
pub const SLOT_SIZE: u64 = 8;

/// A table larger than this many slots is a header read while it changed, or no table.
pub const TABLE_MAX: u32 = 1 << 22;

/// The Bool64bitKey container (a flag named by an actor's 64-bit placement id), in GameDataMgr: its count at +0, its
/// entries at +8.
pub const BOOL64_AT: u64 = 0xc58;
/// A Bool64bitKey entry's size: the id at +0, the value byte at +12.
pub const BOOL64_STRIDE: u64 = 16;
/// A Bool64bitKey entry's id.
pub const BOOL64_ID: u64 = 0;
/// A Bool64bitKey entry's value byte.
pub const BOOL64_VALUE: u64 = 12;
/// A Bool64bitKey entry's byte for the save: the save keeps the entries whose byte has [`BOOL64_SAVED_SET`], and a load
/// sets it with the value (a game run: an entry with the value alone was not in the save, one with this alone was).
pub const BOOL64_SAVED: u64 = 14;
/// In that byte: set in the save.
pub const BOOL64_SAVED_SET: u8 = 2;
/// A Bool64bitKey container with more entries than this is torn or no container.
pub const BOOL64_MAX: u32 = 1 << 20;

/// An actor's placement record (the event query `QueryActorGetIsRespawn` reads exactly these fields).
pub const ACTOR_PLACEMENT: Field<u64> = Field::new(0x3d8);
/// A placement record's flags: bit 3 says the save keeps it by its id.
pub const PLACEMENT_FLAGS: Field<u32> = Field::new(0x14);
/// The placement flags' bit: the save keeps it by its id.
pub const PLACEMENT_SAVED: u32 = 0x8;
/// A placement record's 64-bit id: a Bool64bitKey flag's key.
pub const PLACEMENT_ID: Field<u64> = Field::new(0x88);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_value_is_inside_its_entry() {
        for c in [BOOL, INT, FLOAT, ENUM, TEXT, UINT, BOOL_ARRAY, INT_ARRAY, ENUM_ARRAY, UINT_ARRAY] {
            assert!(c.value < c.stride, "{c:?}");
        }
        assert!(ARRAY_LENGTH.offset() + 4 <= BOOL_ARRAY.value);
        assert_eq!(HEADER_SPAN.0 + HEADER_SPAN.1 as u64, HEADER_SIZE.offset() + 4);
    }
}
