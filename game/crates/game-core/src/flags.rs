//! The game's flags (the game's GameDataMgr): the one reader and writer of them on the game side.
//!
//! The Debug tab's tools and the map line, the control bridge's samples and their changes scan
//! ([`crate::state_tap`]), the boss heart containers, the Voice Language option and the mods' writes all come here.
//! [`crate::layout::flags`] has the containers' layout.
//!
//! Every read is bounded: an address outside the guest window, a pointer whose field's address wraps past 2^64, a
//! table larger than 1 << 22 slots or an entry past the count reads as no flag, and is never written. It never
//! faults, so any thread may read; the values are as the game left them at that moment (the game's own writes are not
//! locked against).
//!
//! (On Windows the C copied a flag read or written by name through the kernel, since the game may give a page back
//! under a mod's poll; that copy is the host's and is not in `host-sys` yet: see the crate's report. Elsewhere the
//! window is mapped whole, and the copy is a plain one, as here.)

use crate::call::{self, Caller, GameCallError};
use crate::layout::flags::{self as layout, Container};
use crate::locations::Location;
use crate::mem;

/// A flag's type: which container of GameDataMgr keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlagKind {
    /// A switch, one byte.
    Bool,
    /// A signed 32-bit number.
    Int,
    /// A float.
    Float,
    /// An enum's value, unsigned 32 bits.
    Enum,
    /// A String64's text.
    Text,
    /// An unsigned 32-bit number.
    UInt,
}

impl FlagKind {
    /// Every kind, in the containers' order.
    pub const ALL: [FlagKind; 6] =
        [FlagKind::Bool, FlagKind::Int, FlagKind::Float, FlagKind::Enum, FlagKind::Text, FlagKind::UInt];

    /// Its container's layout.
    #[must_use]
    pub const fn container(self) -> Container {
        match self {
            FlagKind::Bool => layout::BOOL,
            FlagKind::Int => layout::INT,
            FlagKind::Float => layout::FLOAT,
            FlagKind::Enum => layout::ENUM,
            FlagKind::Text => layout::TEXT,
            FlagKind::UInt => layout::UINT,
        }
    }

    /// Its number in the C's `GameFlagKind` (Bool 0 ... UInt 5), as the control bridge names a kind.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The kind of that number, `None` past UInt.
    #[must_use]
    pub fn from_index(i: usize) -> Option<Self> {
        Self::ALL.get(i).copied()
    }
}

/// An array flag's type: which container of GameDataMgr keeps it, and what each of its values is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArrayKind {
    /// Switches, a bit each.
    Bool,
    /// Signed 32-bit numbers.
    Int,
    /// Enum values, each its name's hash.
    Enum,
    /// Unsigned 32-bit numbers.
    UInt,
}

impl ArrayKind {
    /// Every kind, in the containers' order.
    pub const ALL: [ArrayKind; 4] = [ArrayKind::Bool, ArrayKind::Int, ArrayKind::Enum, ArrayKind::UInt];

    /// Its container's layout.
    #[must_use]
    pub const fn container(self) -> Container {
        match self {
            ArrayKind::Bool => layout::BOOL_ARRAY,
            ArrayKind::Int => layout::INT_ARRAY,
            ArrayKind::Enum => layout::ENUM_ARRAY,
            ArrayKind::UInt => layout::UINT_ARRAY,
        }
    }
}

/// Why a flag was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FlagError {
    /// The game has made no GameDataMgr yet (the title, before a file).
    #[error("the game's flags are not made yet")]
    NoManager,
    /// No flag of that name in its container.
    #[error("no flag {0:#010x} of that kind")]
    NoFlag(u32),
    /// The flag is there but its value could not be written.
    #[error("the flag {0:#010x} could not be written")]
    NotWritten(u32),
    /// The game's own setter was not called.
    #[error("the game's flag setter was not called: {0}")]
    Call(#[from] GameCallError),
}

impl FlagError {
    /// A stable number for the error: 1 no manager, 2 no flag, 3 not written, 100 and up a refused call (100 +
    /// [`GameCallError::code`]).
    #[must_use]
    pub fn code(&self) -> u32 {
        match self {
            FlagError::NoManager => 1,
            FlagError::NoFlag(_) => 2,
            FlagError::NotWritten(_) => 3,
            FlagError::Call(e) => 100 + e.code(),
        }
    }
}

/// The hash a flag is named by: MurmurHash3 (x86, 32 bits, seed 0) of its name's bytes.
#[must_use]
pub fn hash(name: &[u8]) -> u32 {
    const C1: u32 = 0xcc9e_2d51;
    const C2: u32 = 0x1b87_3593;
    let mix = |mut k: u32| {
        k = k.wrapping_mul(C1);
        k = k.rotate_left(15);
        k.wrapping_mul(C2)
    };
    let mut h = 0u32;
    let (chunks, tail) = name.as_chunks::<4>();
    for &c in chunks {
        h ^= mix(u32::from_le_bytes(c));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    if !tail.is_empty() {
        let mut k = 0u32;
        for (i, &b) in tail.iter().enumerate() {
            k |= u32::from(b) << (8 * i);
        }
        h ^= mix(k);
    }
    // (the length as the C's u32: a name is never 4 GB long)
    h ^= name.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// The Bool a game chest keeps its opened state in: `IsTreasureBoxOpen.<its placement's 64-bit id, in decimal>`, 0
/// until it is opened, then 1 (every save has one for each chest; its Bool64bitKey entry stays 0). A placement that is
/// no chest has no Bool of that name. The name made on the stack, not allocated: the checks' list makes one per
/// Bool64bitKey entry.
#[must_use]
pub fn chest_flag(id: u64) -> u32 {
    const PREFIX: &[u8] = b"IsTreasureBoxOpen.";
    // (u64::MAX has 20 digits)
    let mut name = [0u8; PREFIX.len() + 20];
    name[..PREFIX.len()].copy_from_slice(PREFIX);
    let mut digits = [0u8; 20];
    let mut n = id;
    let mut len = 0;
    loop {
        digits[len] = b'0' + (n % 10) as u8;
        len += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for (i, d) in digits[..len].iter().rev().enumerate() {
        name[PREFIX.len() + i] = *d;
    }
    hash(&name[..PREFIX.len() + len])
}

/// How an entry index at or past its container's count is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PastCount {
    /// As no flag: the bounded reader's rule.
    Refuse,
    /// As entry 0, as the game's own getters read it (when the container has any entry).
    AsGame,
}

/// A container's header, read whole and checked: what a scan of its table works from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagTable {
    kind: FlagKind,
    /// The entries' guest address.
    pub entries: u64,
    /// The `{hash, entry}` table's guest address.
    pub table: u64,
    /// The entry count.
    pub count: u32,
    /// The table's size in slots.
    pub size: u32,
}

/// One slot of a container's table, as [`FlagTable::slot`] read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// A flag: its hash, and its value (a Bool's byte, or the 32 bits of the others).
    Flag {
        /// The flag's hash.
        key: u32,
        /// Its value's bits.
        value: u32,
    },
    /// An empty slot.
    Empty,
    /// Unreadable, or torn: the slot changed while it was read, or names an entry past the count.
    Torn,
}

impl FlagTable {
    /// Its kind.
    #[must_use]
    pub fn kind(&self) -> FlagKind {
        self.kind
    }

    /// One slot of the table. The pair is read again after the value, so a slot rewritten while it was read (which
    /// would name another entry's value) reads as torn.
    #[must_use]
    pub fn slot(&self, slot: u32) -> Slot {
        if slot >= self.size {
            return Slot::Torn;
        }
        let off = u64::from(slot) * layout::SLOT_SIZE;
        let Some(pair) = read_pair(self.table, off) else { return Slot::Torn };
        if pair[0] == 0 {
            return Slot::Empty;
        }
        if pair[1] >= self.count {
            return Slot::Torn;
        }
        let c = self.kind.container();
        let at = u64::from(pair[1]) * c.stride + c.value;
        let value = if self.kind == FlagKind::Bool {
            mem::read::<u8>(self.entries, at).map(u32::from)
        } else {
            mem::read::<u32>(self.entries, at)
        };
        let Some(value) = value else { return Slot::Torn };
        match read_pair(self.table, off) {
            Some(again) if again == pair => Slot::Flag { key: pair[0], value },
            _ => Slot::Torn,
        }
    }
}

/// A table slot's `{hash, entry}`.
fn read_pair(table: u64, off: u64) -> Option<[u32; 2]> {
    let mut b = [0u8; 8];
    mem::read_bytes(table, off, &mut b)
        .then(|| [u32::from_le_bytes([b[0], b[1], b[2], b[3]]), u32::from_le_bytes([b[4], b[5], b[6], b[7]])])
}

/// A Bool64bitKey id's hash for a map of ids: the id itself (the game's ids are hashes already).
#[derive(Default)]
struct IdHash(u64);

impl std::hash::Hasher for IdHash {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = v;
    }
}

/// Where a Bool64bitKey flag was found, so a read after the first is one entry, not a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bool64Cursor(Option<u32>);

/// The game's GameDataMgr: every flag of the running game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GameData(u64);

/// An Int flag's change `by` as what the game's adder takes ([`GameData::add_int_queued`]: 32 bits a call), in order:
/// one part, or more for a change past them (any i32 to any i32 is up to 2^32 - 1), every value between in i32's range.
pub fn int_parts(by: i64) -> impl Iterator<Item = i32> {
    let mut left = by;
    std::iter::from_fn(move || {
        #[allow(clippy::cast_possible_truncation, reason = "clamped to i32's range")]
        let part = left.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        left -= i64::from(part);
        (part != 0).then_some(part)
    })
}

impl GameData {
    /// The game's GameDataMgr now, `None` before the game made it.
    #[must_use]
    pub fn current() -> Option<Self> {
        let holder = mem::read_ptr(Location::flags_manager.addr(), 0)?;
        mem::read_ptr(holder, 0).map(GameData)
    }

    /// A GameDataMgr at a known guest address (a test's, or one the caller read).
    #[must_use]
    pub const fn at(addr: u64) -> Self {
        Self(addr)
    }

    /// Its guest address.
    #[must_use]
    pub const fn addr(self) -> u64 {
        self.0
    }

    /// The header of a container, checked: `(entries, table, count, size)`.
    fn header(self, c: Container) -> Option<(u64, u64, u32, u32)> {
        let (from, len) = layout::HEADER_SPAN;
        let base = c.at;
        let mut h = [0u8; 32];
        debug_assert_eq!(len, h.len());
        if self.0 == 0 || !mem::read_bytes(self.0, base + from, &mut h) {
            return None;
        }
        // (offsets in the header from the container: count +8, entries +16, table +24, size +36)
        let at = |f: u64| (f - from) as usize;
        let u32_at = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        let u64_at = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&h[i..i + 8]);
            u64::from_le_bytes(b)
        };
        Some((
            u64_at(at(layout::HEADER_ENTRIES.offset())),
            u64_at(at(layout::HEADER_TABLE.offset())),
            u32_at(at(layout::HEADER_COUNT.offset())),
            u32_at(at(layout::HEADER_SIZE.offset())),
        ))
    }

    fn entry_of(self, c: Container, hash: u32, past: PastCount) -> Option<u64> {
        let (entries, table, count, size) = self.header(c)?;
        if entries == 0 || table == 0 || size == 0 || size > layout::TABLE_MAX || hash == 0 {
            return None;
        }
        let stride = c.stride;
        let mut slot = hash % size;
        for _ in 0..size {
            let pair = read_pair(table, u64::from(slot) * layout::SLOT_SIZE)?;
            if pair[0] == 0 {
                return None;
            }
            if pair[0] == hash {
                let index = if pair[1] < count {
                    pair[1]
                } else if past == PastCount::AsGame && count > 0 {
                    0
                } else {
                    return None;
                };
                // (the whole entry in the window: its address and every value's offset in it, which is less than
                // the stride, do not wrap)
                let off = u64::from(index) * stride;
                return mem::at(entries, off, stride).map(|_| entries + off);
            }
            slot = if slot + 1 == size { 0 } else { slot + 1 };
        }
        None
    }

    /// The guest address of the entry of flag `hash` in its kind's container, `None` when it has none.
    #[must_use]
    pub fn entry(self, kind: FlagKind, hash: u32) -> Option<u64> {
        self.entry_of(kind.container(), hash, PastCount::Refuse)
    }

    fn number_at(entry: Option<u64>, kind: FlagKind) -> Option<i64> {
        let e = entry?;
        let at = kind.container().value;
        match kind {
            FlagKind::Bool => mem::read::<u8>(e, at).map(i64::from),
            FlagKind::Int => mem::read::<i32>(e, at).map(i64::from),
            FlagKind::Enum | FlagKind::UInt => mem::read::<u32>(e, at).map(i64::from),
            FlagKind::Float | FlagKind::Text => None,
        }
    }

    /// A Bool, Int, Enum or UInt flag (an Int signed, the others unsigned; a Bool's byte as it is), `None` when none
    /// (or the kind is Float or Text).
    #[must_use]
    pub fn number(self, kind: FlagKind, hash: u32) -> Option<i64> {
        Self::number_at(self.entry_of(kind.container(), hash, PastCount::Refuse), kind)
    }

    /// [`number`](Self::number), but an entry index past the container's count read as entry 0, as the game's own
    /// getters read it (the Voice Language option, which the game reads that way; `number` refuses such an index).
    #[must_use]
    pub fn number_as_game(self, kind: FlagKind, hash: u32) -> Option<i64> {
        Self::number_at(self.entry_of(kind.container(), hash, PastCount::AsGame), kind)
    }

    /// A Bool flag (its low bit), `None` when none.
    #[must_use]
    pub fn bool(self, hash: u32) -> Option<bool> {
        self.number(FlagKind::Bool, hash).map(|v| v & 1 != 0)
    }

    /// A Float flag, `None` when none or not a finite number.
    #[must_use]
    pub fn float(self, hash: u32) -> Option<f32> {
        self.float_found(hash).flatten()
    }

    /// Like [`Self::text_found`], distinguish an absent flag from an unreadable value in one lookup.
    #[must_use]
    pub fn float_found(self, hash: u32) -> Option<Option<f32>> {
        let e = self.entry(FlagKind::Float, hash)?;
        Some(mem::read::<f32>(e, FlagKind::Float.container().value).filter(|f| f.is_finite()))
    }

    /// A String64 flag's text: at most 63 bytes, up to its first NUL (the 64 bytes read in one copy, as the C), `None`
    /// when none or unreadable. Bytes that are not UTF-8 are replaced.
    #[must_use]
    pub fn text(self, hash: u32) -> Option<String> {
        self.text_found(hash).flatten()
    }

    /// [`text`](Self::text) with one lookup that tells the two `None`s apart: `None` when there is no String64 flag of
    /// that hash, `Some(None)` when there is one but its text cannot be read now.
    #[must_use]
    pub fn text_found(self, hash: u32) -> Option<Option<String>> {
        Some(Self::text_at(self.entry(FlagKind::Text, hash)?))
    }

    /// The kind of the array flag of that hash, `None` when there is none.
    #[must_use]
    pub fn array_kind(self, hash: u32) -> Option<ArrayKind> {
        ArrayKind::ALL.into_iter().find(|k| self.entry_of(k.container(), hash, PastCount::Refuse).is_some())
    }

    /// An array flag's values, as [`number`](Self::number) reads one of its kind (a switch 0 or 1, an Int signed, an
    /// Enum's value hash and a UInt unsigned): `None` when there is no array flag of that hash, `Some((kind, None))`
    /// when there is one but its values cannot be read now (more than [`layout::ARRAY_MAX`] of them: no values).
    #[must_use]
    pub fn array_found(self, hash: u32) -> Option<(ArrayKind, Option<Vec<i64>>)> {
        ArrayKind::ALL.into_iter().find_map(|k| {
            let e = self.entry_of(k.container(), hash, PastCount::Refuse)?;
            Some((k, Self::array_at(e, k)))
        })
    }

    fn array_at(e: u64, kind: ArrayKind) -> Option<Vec<i64>> {
        let len = layout::ARRAY_LENGTH.read(e).filter(|&n| n <= layout::ARRAY_MAX)? as usize;
        if len == 0 {
            return Some(Vec::new());
        }
        let count = if kind == ArrayKind::Bool { len.div_ceil(32) } else { len };
        let values = mem::read_ptr(e, kind.container().value)?;
        let words = (0..count as u64).map(|w| mem::read::<u32>(values, w * 4)).collect::<Option<Vec<u32>>>()?;
        Some(
            (0..len)
                .map(|i| match kind {
                    ArrayKind::Bool => i64::from((words[i / 32] >> (i % 32)) & 1),
                    ArrayKind::Int => i64::from(words[i] as i32),
                    ArrayKind::Enum | ArrayKind::UInt => i64::from(words[i]),
                })
                .collect(),
        )
    }

    /// A String64 flag's text as the game's own reads give it this frame: a change that waits to be put in the flag (the
    /// latest one), else [`text`](Self::text). A frame ahead of it when the flag has just changed.
    #[must_use]
    pub fn text_this_frame(self, hash: u32) -> Option<String> {
        self.text_waiting(hash).or_else(|| self.text(hash))
    }

    fn text_waiting(self, hash: u32) -> Option<String> {
        /// More than a frame ever has: a list read while it changes.
        const MOST: u32 = 4096;
        let container = self.0.checked_add(layout::TEXT.at).filter(|_| self.0 != 0 && hash != 0)?;
        let n = layout::TEXT_WAITING.read(container)? & layout::TEXT_WAITING_MASK;
        if n == 0 || n > layout::TEXT_WAITING_ROOM.read(container)?.min(MOST) {
            return None;
        }
        let list = layout::TEXT_WAITING_LIST.read(container).filter(|&l| l != 0)?;
        (0..u64::from(n))
            .rev()
            .map(|i| i * layout::TEXT_CHANGE_SIZE)
            .find(|&at| mem::read::<u32>(list, at + layout::TEXT_CHANGE_HASH) == Some(hash))
            .and_then(|at| Self::text_from(list, at))
    }

    fn text_at(e: u64) -> Option<String> {
        Self::text_from(e, FlagKind::Text.container().value)
    }

    /// The text whose pointer is at `at` from `base`.
    fn text_from(base: u64, at: u64) -> Option<String> {
        let p = mem::read_ptr(base, at)?;
        let mut buf = [0u8; 64];
        if !mem::read_bytes(p, 0, &mut buf) {
            return None;
        }
        buf[63] = 0;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(63);
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    /// Writes a Bool flag's live byte. The game's own setter also queues the save's copy; this does not (see
    /// [`set_bool_queued`](Self::set_bool_queued)).
    pub fn set_bool(self, hash: u32, value: bool) -> Result<(), FlagError> {
        let e = self.entry(FlagKind::Bool, hash).ok_or(FlagError::NoFlag(hash))?;
        if mem::write::<u8>(e, FlagKind::Bool.container().value, u8::from(value)) {
            Ok(())
        } else {
            Err(FlagError::NotWritten(hash))
        }
    }

    /// Writes an Int flag's live value in place (32 bits: no setter of the game's is known for Int flags), in one
    /// store when it is aligned.
    pub fn set_int(self, hash: u32, value: i32) -> Result<(), FlagError> {
        let e = self.entry(FlagKind::Int, hash).ok_or(FlagError::NoFlag(hash))?;
        if mem::write::<i32>(e, FlagKind::Int.container().value, value) {
            Ok(())
        } else {
            Err(FlagError::NotWritten(hash))
        }
    }

    /// Sets a Bool flag through the game's own Bool setter `(GameDataMgr, value, hash)`: the one write of a switch
    /// that reaches the save. The setter queues the change for the live value and the save's copy, and the game
    /// applies the queue at its next update. (The teleport found it for the minimap flag: writing only the live
    /// byte restores the HUD until the next load, but saves keep the old hidden value.)
    ///
    /// From a guest thread only (the acquire phase's main thread is one).
    pub fn set_bool_queued(self, caller: &mut impl Caller, hash: u32, value: bool) -> Result<(), FlagError> {
        if self.0 == 0 {
            return Err(FlagError::NoManager);
        }
        if hash == 0 {
            return Err(FlagError::NoFlag(hash));
        }
        call::at(caller, Location::flags_setBool, &[self.0, u64::from(value), u64::from(hash)])?;
        Ok(())
    }

    /// Sets an Enum flag through the game's own Enum setter `(GameDataMgr, value, hash)`, `value` the hash of the
    /// value's name: queued for the live value and the save's copy, as [`set_bool_queued`](Self::set_bool_queued).
    pub fn set_enum_queued(self, caller: &mut impl Caller, hash: u32, value: u32) -> Result<(), FlagError> {
        if self.0 == 0 {
            return Err(FlagError::NoManager);
        }
        if hash == 0 {
            return Err(FlagError::NoFlag(hash));
        }
        call::at(caller, Location::flags_setEnum, &[self.0, u64::from(value), u64::from(hash)])?;
        Ok(())
    }

    /// Adds `delta` to an Int flag through the game's own Int adder `(GameDataMgr, delta, hash)`: queued for the live
    /// value and the save's copy, as [`set_bool_queued`](Self::set_bool_queued).
    pub fn add_int_queued(self, caller: &mut impl Caller, hash: u32, delta: i32) -> Result<(), FlagError> {
        if self.0 == 0 {
            return Err(FlagError::NoManager);
        }
        if hash == 0 {
            return Err(FlagError::NoFlag(hash));
        }
        #[allow(
            clippy::cast_sign_loss,
            reason = "the adder takes the delta's 32 bits, as the C passed (uint32_t)delta"
        )]
        call::at(caller, Location::flags_addInt, &[self.0, u64::from(delta as u32), u64::from(hash)])?;
        Ok(())
    }

    /// A Bool64bitKey flag, named by an actor's 64-bit placement id: `Some(set)`, or `None` when not known.
    /// `cursor` keeps where `id` was found, so a read after the first is one entry, not a search.
    pub fn bool64(self, id: u64, cursor: &mut Bool64Cursor) -> Option<bool> {
        // (the list is read a part at a time: 256 entries a copy)
        const PART: u32 = 256;
        if self.0 == 0 {
            return None;
        }
        let count = mem::read::<u32>(self.0, layout::BOOL64_AT)?;
        let entries = mem::read::<u64>(self.0, layout::BOOL64_AT + 8)?;
        if count == 0 || count > layout::BOOL64_MAX || entries < guest::NULL_PAGE_END {
            return None;
        }
        let stride = layout::BOOL64_STRIDE;
        mem::at(entries, 0, u64::from(count) * stride)?;
        let entry = |i: u32, b: &[u8]| -> Option<bool> {
            let at = i as usize * stride as usize;
            let mut k = [0u8; 8];
            k.copy_from_slice(&b[at + layout::BOOL64_ID as usize..at + layout::BOOL64_ID as usize + 8]);
            (u64::from_le_bytes(k) == id).then(|| b[at + layout::BOOL64_VALUE as usize] != 0)
        };
        if let Some(i) = cursor.0.filter(|&i| i < count) {
            let mut e = [0u8; 16];
            if mem::read_bytes(entries, u64::from(i) * stride, &mut e)
                && let Some(v) = entry(0, &e)
            {
                return Some(v);
            }
        }
        let mut buf = vec![0u8; PART as usize * stride as usize];
        let mut i = 0;
        while i < count {
            let m = (count - i).min(PART);
            let part = &mut buf[..m as usize * stride as usize];
            if !mem::read_bytes(entries, u64::from(i) * stride, part) {
                return None;
            }
            for j in 0..m {
                if let Some(v) = entry(j, part) {
                    cursor.0 = Some(i + j);
                    return Some(v);
                }
            }
            i += m;
        }
        None
    }

    /// Many Bool64bitKey flags in one pass over the list: for each of `ids`, `Some(set)`, or `None` when not in it.
    /// `None` as a whole when there is no list to read.
    pub fn bool64_many(self, ids: &[u64]) -> Option<Vec<Option<bool>>> {
        const PART: u32 = 256;
        if self.0 == 0 {
            return None;
        }
        let count = mem::read::<u32>(self.0, layout::BOOL64_AT)?;
        let entries = mem::read::<u64>(self.0, layout::BOOL64_AT + 8)?;
        if count == 0 || count > layout::BOOL64_MAX || entries < guest::NULL_PAGE_END {
            return None;
        }
        let stride = layout::BOOL64_STRIDE;
        mem::at(entries, 0, u64::from(count) * stride)?;
        // (each of the list's entries is looked up: an id is already a hash, so it is its own, not SipHash's)
        let mut wanted: std::collections::HashMap<u64, Vec<usize>, std::hash::BuildHasherDefault<IdHash>> =
            std::collections::HashMap::default();
        for (i, id) in ids.iter().enumerate() {
            wanted.entry(*id).or_default().push(i);
        }
        let mut out = vec![None; ids.len()];
        let mut left = wanted.len();
        let mut buf = vec![0u8; PART as usize * stride as usize];
        let mut i = 0;
        while i < count && left > 0 {
            let m = (count - i).min(PART);
            let part = &mut buf[..m as usize * stride as usize];
            if !mem::read_bytes(entries, u64::from(i) * stride, part) {
                return None;
            }
            for j in 0..m as usize {
                let at = j * stride as usize;
                let mut k = [0u8; 8];
                k.copy_from_slice(&part[at + layout::BOOL64_ID as usize..at + layout::BOOL64_ID as usize + 8]);
                if let Some(slots) = wanted.remove(&u64::from_le_bytes(k)) {
                    let v = part[at + layout::BOOL64_VALUE as usize] != 0;
                    for s in slots {
                        out[s] = Some(v);
                    }
                    left -= 1;
                }
            }
            i += m;
        }
        Some(out)
    }

    /// Whether a placement is done, as the save keeps it (`flags.placement`): a game chest by its own Bool
    /// ([`chest_flag`]), set once it is opened (its Bool64bitKey entry stays 0), anything else by its Bool64bitKey
    /// flag ([`bool64`](Self::bool64)). A chest's Bool, when read, is the answer whatever its Bool64bitKey entry says
    /// (the game opens and shows a chest by that Bool alone). `None` when neither is known.
    pub fn placement(self, id: u64, cursor: &mut Bool64Cursor) -> Option<bool> {
        match self.bool(chest_flag(id)) {
            Some(open) => Some(open),
            None => self.bool64(id, cursor),
        }
    }

    /// [`placement`](Self::placement) of many: each one's chest Bool looked up, the others' Bool64bitKey flags read
    /// in one pass ([`bool64_many`](Self::bool64_many)). The chests are answered when the Bool64bitKey list is not
    /// there, as [`placement`](Self::placement) answers them.
    #[must_use]
    pub fn placements(self, ids: &[u64]) -> Vec<Option<bool>> {
        let mut done: Vec<Option<bool>> = ids.iter().map(|&id| self.bool(chest_flag(id))).collect();
        if done.iter().any(Option::is_none) {
            let listed = self.bool64_many(ids).unwrap_or_default();
            for (d, l) in done.iter_mut().zip(listed) {
                if d.is_none() {
                    *d = l;
                }
            }
        }
        done
    }

    /// Every Bool64bitKey flag of the list, by its id, read in one pass (a page that reads many: a miss of
    /// [`bool64`](Self::bool64) walks the whole list). `None` when the list cannot be read.
    #[must_use]
    pub fn bool64_all(self) -> Option<std::collections::HashMap<u64, bool>> {
        const PART: u32 = 256;
        if self.0 == 0 {
            return None;
        }
        let count = mem::read::<u32>(self.0, layout::BOOL64_AT)?;
        let entries = mem::read::<u64>(self.0, layout::BOOL64_AT + 8)?;
        if count > layout::BOOL64_MAX || (count > 0 && entries < guest::NULL_PAGE_END) {
            return None;
        }
        let stride = layout::BOOL64_STRIDE as usize;
        let mut out = std::collections::HashMap::with_capacity(count as usize);
        let mut buf = vec![0u8; PART as usize * stride];
        let mut i = 0;
        while i < count {
            let m = (count - i).min(PART);
            let part = &mut buf[..m as usize * stride];
            if !mem::read_bytes(entries, u64::from(i) * stride as u64, part) {
                return None;
            }
            for e in part.chunks_exact(stride) {
                let at = layout::BOOL64_ID as usize;
                let mut k = [0u8; 8];
                k.copy_from_slice(&e[at..at + 8]);
                out.insert(u64::from_le_bytes(k), e[layout::BOOL64_VALUE as usize] != 0);
            }
            i += m;
        }
        Some(out)
    }

    /// Writes a Bool64bitKey flag in place, its value and the byte the save is written from (the value alone is lost at
    /// the next load), its entry found as [`bool64`](Self::bool64) finds it: no setter of the game's is known for this
    /// kind.
    /// `Err(NoFlag)` when the game's data has no entry of `id`: nothing is written then. (The error names the id's low 32
    /// bits.)
    pub fn set_bool64(self, id: u64, value: bool, cursor: &mut Bool64Cursor) -> Result<(), FlagError> {
        let none = FlagError::NoFlag(id as u32);
        self.bool64(id, cursor).ok_or(none)?;
        let i = cursor.0.ok_or(none)?;
        let entries = mem::read::<u64>(self.0, layout::BOOL64_AT + 8).ok_or(none)?;
        let at = u64::from(i) * layout::BOOL64_STRIDE;
        let saved = mem::read::<u8>(entries, at + layout::BOOL64_SAVED).ok_or(none)?;
        let saved = if value { saved | layout::BOOL64_SAVED_SET } else { saved & !layout::BOOL64_SAVED_SET };
        if mem::write::<u8>(entries, at + layout::BOOL64_SAVED, saved)
            && mem::write::<u8>(entries, at + layout::BOOL64_VALUE, u8::from(value))
        {
            Ok(())
        } else {
            Err(FlagError::NotWritten(id as u32))
        }
    }

    /// A container's header, read whole and checked (its table and entries mapped, its size at most 1 << 22, its
    /// count at most its size): what the changes scan works from. A scan reads it again after a pass, to know the
    /// pass saw one table.
    #[must_use]
    pub fn table(self, kind: FlagKind) -> Option<FlagTable> {
        let (entries, table, count, size) = self.header(kind.container())?;
        let ok = entries >= guest::NULL_PAGE_END
            && table >= guest::NULL_PAGE_END
            && size != 0
            && size <= layout::TABLE_MAX
            && count <= size
            && host_sys::mem::range(table, u64::from(size) * layout::SLOT_SIZE).is_some()
            && (count == 0 || host_sys::mem::range(entries, u64::from(count) * kind.container().stride).is_some());
        ok.then_some(FlagTable { kind, entries, table, count, size })
    }
}

/// An actor's placement id, the key of its Bool64bitKey flags, `None` when it has none the save keeps: the actor's
/// placement record, whose flags' bit 3 says the save keeps it by its id. Bounded reads: any thread.
#[must_use]
pub fn actor_placement_id(actor: u64) -> Option<u64> {
    if actor == 0 {
        return None;
    }
    let record = layout::ACTOR_PLACEMENT.read_ptr(actor)?;
    let flags = layout::PLACEMENT_FLAGS.read(record)?;
    if flags & layout::PLACEMENT_SAVED == 0 {
        return None;
    }
    layout::PLACEMENT_ID.read(record)
}

/// An actor's placement id whether or not its record has bit 3 (the saved-by-id bit): the place's id, as a check list
/// names it (and the chest's opened flag, `IsTreasureBoxOpen.<id>`), which a chest's record carries though its bit 3 is
/// clear. `None` with no record, or an id that reads 0 or all ones (an actor no placement made: a system actor, an
/// item made by the game). Bounded reads: any thread.
#[must_use]
pub fn actor_placement_key(actor: u64) -> Option<u64> {
    if actor == 0 {
        return None;
    }
    let record = layout::ACTOR_PLACEMENT.read_ptr(actor)?;
    layout::PLACEMENT_ID.read(record).filter(|&id| id != 0 && id != u64::MAX)
}

/// A fake game's GameDataMgr with these Bool flags (hash, value), in the fake host's memory from `base` (`0x3000`
/// bytes), made [`GameData::current`] for this test thread.
#[cfg(any(test, feature = "fake"))]
pub fn fake_bools(base: u64, flags: &[(u32, bool)]) {
    use host_sys::fake;
    let (mgr, table, entries) = (base + 0x100, base + 0x1000, base + 0x2000);
    let c = FlagKind::Bool.container();
    let size = 16u32;
    assert!(flags.len() < size as usize && (flags.len() as u64) * c.stride <= 0x1000);
    fake::map(base, 0x3000);
    fake::write_u64(base, base + 0x10);
    fake::write_u64(base + 0x10, mgr);
    crate::locations::fake::set(Location::flags_manager, base);
    fake::write_u32(mgr + c.at + layout::HEADER_COUNT.offset(), flags.len() as u32);
    fake::write_u64(mgr + c.at + layout::HEADER_ENTRIES.offset(), entries);
    fake::write_u64(mgr + c.at + layout::HEADER_TABLE.offset(), table);
    fake::write_u32(mgr + c.at + layout::HEADER_SIZE.offset(), size);
    for (i, &(h, v)) in flags.iter().enumerate() {
        let mut s = h % size;
        while fake::read(table + u64::from(s) * layout::SLOT_SIZE, 4) != [0; 4] {
            s = (s + 1) % size;
        }
        fake::write_u32(table + u64::from(s) * layout::SLOT_SIZE, h);
        fake::write_u32(table + u64::from(s) * layout::SLOT_SIZE + 4, i as u32);
        fake::write(entries + i as u64 * c.stride + c.value, &[u8::from(v)]);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use host_sys::fake;

    const MGR: u64 = 0x8000_0000;
    const TABLE: u64 = 0x8001_0000;
    const ENTRIES: u64 = 0x8002_0000;

    /// A GameDataMgr with one container of `kind`: `size` slots, and `flags` (hash, entry index) placed by probing.
    fn container(kind: FlagKind, count: u32, size: u32, flags: &[(u32, u32)]) {
        table_in(kind.container(), count, size, flags);
    }

    fn table_in(c: Container, count: u32, size: u32, flags: &[(u32, u32)]) {
        fake::reset();
        fake::map(MGR, 0x1000);
        fake::map(TABLE, 0x1000);
        fake::map(ENTRIES, 0x2000);
        fake::write_u32(MGR + c.at + 8, count);
        fake::write_u64(MGR + c.at + 16, ENTRIES);
        fake::write_u64(MGR + c.at + 24, TABLE);
        fake::write_u32(MGR + c.at + 36, size);
        for &(h, i) in flags {
            let mut s = h % size;
            while fake::read(TABLE + u64::from(s) * 8, 4) != [0; 4] {
                s = (s + 1) % size;
            }
            fake::write_u32(TABLE + u64::from(s) * 8, h);
            fake::write_u32(TABLE + u64::from(s) * 8 + 4, i);
        }
    }

    #[test]
    fn the_hash_is_murmur3() {
        assert_eq!(hash(b"PlayerStatus.Life"), 0x31ab_5580);
        assert_eq!(hash(b""), 0);
        // (MurmurHash3_x86_32's published vectors, seed 0)
        assert_eq!(hash(b"a"), 0x3c25_69b2);
        assert_eq!(hash(b"abc"), 0xb3dd_93fa);
        assert_eq!(hash(b"Hello, world!"), 0xc036_3e43);
    }

    #[test]
    fn a_flag_is_found_by_probing_past_a_collision() {
        // two hashes in the same slot: the second is one slot on
        container(FlagKind::Int, 2, 16, &[(0x10, 0), (0x20, 1)]);
        fake::write_u32(ENTRIES + 0x1c, (-5i32) as u32);
        fake::write_u32(ENTRIES + 0x28 + 0x1c, 9);
        let g = GameData::at(MGR);
        assert_eq!(g.number(FlagKind::Int, 0x10), Some(-5), "an Int is signed");
        assert_eq!(g.number(FlagKind::Int, 0x20), Some(9));
        assert_eq!(g.number(FlagKind::Int, 0x30), None, "an empty slot ends the walk");
        assert_eq!(g.number(FlagKind::Int, 0), None, "a hash of 0 is no flag");
        assert_eq!(g.number(FlagKind::Float, 0x10), None, "no number for a Float");
    }

    /// Where [`text_changing`] has the list of waiting changes, and the texts.
    const LIST: u64 = 0x8003_0000;
    const WORDS: u64 = 0x8004_0000;

    /// The game's data with one String64 flag, `now`, that a waiting change makes `next`.
    pub(crate) fn text_changing(hash: u32, now: &str, next: &str) -> GameData {
        container(FlagKind::Text, 1, 8, &[(hash, 0)]);
        fake::map(LIST, 0x1000);
        fake::map(WORDS, 0x1000);
        for (at, word) in [(0u64, now), (0x40, next)] {
            assert!(mem::write_bytes(WORDS + at, 0, format!("{word}\0").as_bytes()));
        }
        fake::write_u64(ENTRIES + layout::TEXT.value, WORDS);
        fake::write_u64(LIST, WORDS + 0x40);
        fake::write_u32(LIST + layout::TEXT_CHANGE_HASH, hash);
        let c = MGR + layout::TEXT.at;
        fake::write_u32(c + 0x28, 16);
        fake::write_u64(c + 0x30, LIST);
        fake::write_u32(c + 0x38, 1);
        GameData::at(MGR)
    }

    #[test]
    fn a_text_changed_this_frame_is_read_before_the_flag_has_it() {
        let g = text_changing(0x42, "Empty", "Talk");
        assert!(mem::write_bytes(WORDS + 0x80, 0, b"Have\0"));
        let waiting = MGR + layout::TEXT.at + 0x38;
        fake::write_u32(waiting, 0);
        assert_eq!(g.text_this_frame(0x42).as_deref(), Some("Empty"), "nothing waits: the flag's own");
        // (two changes of it and one of another flag's between them)
        for (i, (hash, at)) in [(0x42u32, 0x40u64), (0x43, 0), (0x42, 0x80)].into_iter().enumerate() {
            fake::write_u64(LIST + i as u64 * 88, WORDS + at);
            fake::write_u32(LIST + i as u64 * 88 + 80, hash);
        }
        fake::write_u32(waiting, 0x4030_0000 | 3);
        assert_eq!(g.text_this_frame(0x42).as_deref(), Some("Have"), "the latest");
        assert_eq!(g.text(0x42).as_deref(), Some("Empty"), "the flag is a frame behind");
        fake::write_u32(waiting, 17);
        assert_eq!(g.text_this_frame(0x42).as_deref(), Some("Empty"), "more than the list holds: not read");
    }

    #[test]
    fn an_entry_past_the_count_is_no_flag_but_the_game_reads_entry_0() {
        container(FlagKind::Enum, 1, 8, &[(0x42, 5)]);
        fake::write_u32(ENTRIES + 0x1c, 3);
        let g = GameData::at(MGR);
        assert_eq!(g.number(FlagKind::Enum, 0x42), None);
        assert_eq!(g.number_as_game(FlagKind::Enum, 0x42), Some(3), "the Voice Language rule");
        container(FlagKind::Enum, 0, 8, &[(0x42, 5)]);
        assert_eq!(GameData::at(MGR).number_as_game(FlagKind::Enum, 0x42), None, "no entry 0 to read");
    }

    #[test]
    fn a_table_too_large_or_a_full_walk_is_no_flag() {
        container(FlagKind::Bool, 1, layout::TABLE_MAX + 1, &[]);
        assert_eq!(GameData::at(MGR).entry(FlagKind::Bool, 1), None);
        // every slot taken by others: the walk stops after size probes
        container(FlagKind::Bool, 1, 4, &[(1, 0), (2, 0), (3, 0), (4, 0)]);
        assert_eq!(GameData::at(MGR).entry(FlagKind::Bool, 9), None);
    }

    #[test]
    fn bools_floats_and_texts() {
        container(FlagKind::Bool, 1, 8, &[(0x7, 0)]);
        fake::write(ENTRIES + 0x16, &[3]);
        let g = GameData::at(MGR);
        assert_eq!(g.number(FlagKind::Bool, 7), Some(3), "the byte as it is");
        assert_eq!(g.bool(7), Some(true), "its low bit");
        g.set_bool(7, false).unwrap();
        assert_eq!(fake::read(ENTRIES + 0x16, 1), [0]);
        assert_eq!(g.set_bool(8, true), Err(FlagError::NoFlag(8)));

        container(FlagKind::Float, 1, 8, &[(0x9, 0)]);
        assert_eq!(g.float_found(8), None);
        fake::write_u32(ENTRIES + 0x1c, f32::NAN.to_bits());
        assert_eq!(g.float_found(9), Some(None));
        assert_eq!(GameData::at(MGR).float(9), None, "not finite");
        fake::write_u32(ENTRIES + 0x1c, 2.5f32.to_bits());
        assert_eq!(g.float_found(9), Some(Some(2.5)));
        assert_eq!(GameData::at(MGR).float(9), Some(2.5));

        container(FlagKind::Text, 1, 8, &[(0xa, 0)]);
        fake::write_u64(ENTRIES + 0x68, ENTRIES + 0x1000);
        fake::write(ENTRIES + 0x1000, &[b'x'; 64]);
        assert_eq!(GameData::at(MGR).text(0xa).map(|t| t.len()), Some(63), "at most 63 bytes");
        fake::write(ENTRIES + 0x1000, b"Hyrule\0");
        assert_eq!(GameData::at(MGR).text(0xa).as_deref(), Some("Hyrule"));
        // (one lookup that tells no such flag from a text it cannot read)
        assert_eq!(GameData::at(MGR).text_found(0xa), Some(Some("Hyrule".to_owned())));
        assert_eq!(GameData::at(MGR).text_found(0xb), None, "no String64 flag of that hash");
        fake::write_u64(ENTRIES + 0x68, 0);
        assert_eq!(GameData::at(MGR).text_found(0xa), Some(None), "the flag is there, its text is not readable");
    }

    #[test]
    fn arrays() {
        let int = ArrayKind::Int.container();
        let (length, values) = (ENTRIES + layout::ARRAY_LENGTH.offset(), ENTRIES + 0x1000);
        table_in(int, 1, 8, &[(0x9, 0)]);
        let g = GameData::at(MGR);
        assert_eq!(g.array_found(8), None, "no array flag of that hash");
        fake::write_u32(length, 3);
        assert_eq!(g.array_found(9), Some((ArrayKind::Int, None)), "values with no pointer to them");
        fake::write_u32(length, 0);
        assert_eq!(g.array_found(9), Some((ArrayKind::Int, Some(Vec::new()))), "none");
        fake::write_u64(ENTRIES + int.value, values);
        fake::write_u32(length, 3);
        for (i, v) in [1i32, -1, 10].into_iter().enumerate() {
            fake::write_u32(values + 4 * i as u64, v as u32);
        }
        assert_eq!(g.array_found(9), Some((ArrayKind::Int, Some(vec![1, -1, 10]))));
        assert_eq!(g.array_kind(9), Some(ArrayKind::Int));
        fake::write_u32(length, layout::ARRAY_MAX + 1);
        assert_eq!(g.array_found(9), Some((ArrayKind::Int, None)), "more values than an array has");
        fake::write_u32(length, 3);
        fake::write_u64(ENTRIES + int.value, 0x7000_0000);
        assert_eq!(g.array_found(9), Some((ArrayKind::Int, None)), "values outside the window");

        let bools = ArrayKind::Bool.container();
        table_in(bools, 1, 8, &[(0x9, 0)]);
        fake::write_u64(ENTRIES + bools.value, values);
        fake::write_u32(length, 33);
        fake::write_u32(values, 0b101);
        fake::write_u32(values + 4, 1);
        let mut bits = vec![0; 33];
        (bits[0], bits[2], bits[32]) = (1, 1, 1);
        assert_eq!(g.array_found(9), Some((ArrayKind::Bool, Some(bits))), "bit i % 32 of the word i / 32");
    }

    #[test]
    fn an_int_write_is_one_store() {
        container(FlagKind::Int, 1, 8, &[(0x5, 0)]);
        GameData::at(MGR).set_int(5, -2).unwrap();
        assert_eq!(fake::read(ENTRIES + 0x1c, 4), (-2i32).to_le_bytes());
        assert_eq!(fake::marks(), [(ENTRIES + 0x1c, 4)]);
    }

    #[test]
    fn a_torn_header_pointer_does_not_wrap() {
        container(FlagKind::Int, 1, 8, &[]);
        fake::write_u64(MGR + FlagKind::Int.container().at + 16, u64::MAX);
        fake::write_u32(TABLE + 5 * 8, 5);
        assert_eq!(GameData::at(MGR).entry(FlagKind::Int, 5), None);
    }

    #[test]
    fn the_table_scan_reads_slots_and_refuses_torn_ones() {
        container(FlagKind::Int, 1, 8, &[(0x3, 0)]);
        fake::write_u32(ENTRIES + 0x1c, 77);
        let t = GameData::at(MGR).table(FlagKind::Int).unwrap();
        assert_eq!(t.slot(3), Slot::Flag { key: 3, value: 77 });
        assert_eq!(t.slot(4), Slot::Empty);
        assert_eq!(t.slot(8), Slot::Torn, "past the size");
        fake::write_u32(TABLE + 4 * 8, 0x99);
        fake::write_u32(TABLE + 4 * 8 + 4, 1);
        assert_eq!(t.slot(4), Slot::Torn, "an entry past the count");
    }

    #[test]
    fn a_chests_flag_is_its_id_in_decimal() {
        for id in [0, 7, 0x0a1b_2c3d_4e5f_6071, u64::MAX] {
            assert_eq!(chest_flag(id), hash(format!("IsTreasureBoxOpen.{id}").as_bytes()), "{id}");
        }
    }

    #[test]
    fn bool64_finds_then_remembers() {
        fake::reset();
        fake::map(MGR, 0x1000);
        fake::map(ENTRIES, 0x2000);
        fake::write_u32(MGR + layout::BOOL64_AT, 300);
        fake::write_u64(MGR + layout::BOOL64_AT + 8, ENTRIES);
        let at = ENTRIES + 270 * 16;
        fake::write_u64(at, 0xabcd);
        fake::write(at + 12, &[1]);
        let g = GameData::at(MGR);
        let mut cursor = Bool64Cursor::default();
        assert_eq!(g.bool64(0xabcd, &mut cursor), Some(true), "found in the second part");
        assert_eq!(cursor, Bool64Cursor(Some(270)));
        fake::write(at + 12, &[0]);
        assert_eq!(g.bool64(0xabcd, &mut cursor), Some(false), "read at the cursor");
        assert_eq!(g.bool64(0x1234, &mut Bool64Cursor::default()), None);
    }

    #[test]
    fn a_bool64_is_written_in_its_entry_and_only_there() {
        fake::reset();
        fake::map(MGR, 0x1000);
        fake::map(ENTRIES, 0x2000);
        fake::write_u32(MGR + layout::BOOL64_AT, 300);
        fake::write_u64(MGR + layout::BOOL64_AT + 8, ENTRIES);
        let at = ENTRIES + 270 * 16;
        fake::write_u64(at, 0xabcd);
        // (a byte of the game's own after it, and another bit of the save's: left as they are)
        fake::write(at + 14, &[4, 17]);
        let g = GameData::at(MGR);
        let mut cursor = Bool64Cursor::default();
        assert!(g.set_bool64(0xabcd, true, &mut cursor).is_ok());
        assert_eq!(g.bool64(0xabcd, &mut Bool64Cursor::default()), Some(true), "its value set");
        assert_eq!(fake::read(at + 12, 4), vec![1, 0, 6, 17], "its value, and the save's bit: a save keeps it");
        assert!(g.set_bool64(0xabcd, false, &mut cursor).is_ok());
        assert_eq!(g.bool64(0xabcd, &mut cursor), Some(false));
        assert_eq!(fake::read(at + 12, 4), vec![0, 0, 4, 17], "cleared in the save too");
        assert!(matches!(g.set_bool64(0x1234, true, &mut Bool64Cursor::default()), Err(FlagError::NoFlag(0x1234))));
    }

    #[test]
    fn the_manager_is_read_through_its_holder() {
        fake::reset();
        crate::locations::fake::reset();
        assert_eq!(GameData::current(), None, "no location: nothing read");
        fake::map(MGR, 0x100);
        crate::locations::fake::set(Location::flags_manager, MGR);
        assert_eq!(GameData::current(), None, "the holder is empty");
        fake::write_u64(MGR, MGR + 0x10);
        fake::write_u64(MGR + 0x10, MGR + 0x80);
        assert_eq!(GameData::current(), Some(GameData::at(MGR + 0x80)));
    }

    #[test]
    fn a_placement_id_needs_the_saved_bit() {
        fake::reset();
        fake::map(MGR, 0x1000);
        let (actor, record) = (MGR, MGR + 0x800);
        fake::write_u64(actor + 0x3d8, record);
        fake::write_u64(record + 0x88, 0x55);
        assert_eq!(actor_placement_id(actor), None);
        assert_eq!(actor_placement_key(actor), Some(0x55), "the place's id, saved by it or not");
        fake::write_u32(record + 0x14, 0x8);
        assert_eq!(actor_placement_id(actor), Some(0x55));
        fake::write_u64(record + 0x88, 0);
        assert_eq!(actor_placement_key(actor), None, "an id of 0 names no place");
        fake::write_u64(record + 0x88, u64::MAX);
        assert_eq!(actor_placement_key(actor), None, "nor does an id of all ones");
    }
}
