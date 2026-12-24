//! Layouts extended as the game builds them: a part pane added to a layout, a copy of one it has (#2642).
//!
//! A screen's layout is built (`f_81545b60`, the site `layout.build` at its entry) from a resource the game parsed
//! from the layout's file when its archive loaded, and keeps for every screen that builds it again. The resource
//! (`res`, `[[x1]]` at the build) has its name at `+0x18` and one table for its panes and one for each kind of pane,
//! four words each: the names (an array of C strings), the objects, the names' hashes, and the count (low 32 bits; the
//! high 32 bits are the element size, 8). The panes' table is at `+0x20`; the part panes' (kind 6) at `+0xc0` in the
//! game's layouts. A pane's record (0x44 bytes) has its parent's index at `+0x28` (u32, -1 for the root), the end of
//! its subtree at `+0x34` (u32: the panes are in pre-order, a pane's subtree runs from it to before that index) and its
//! index in its kind's table at `+0x42` (i16). A part's object (0x58 bytes) names its part layout at `+0x00`, points at
//! its own `+0x48` (an empty list of overrides) from `+0x38`, and has its pane's index at `+0x40` (u32).
//!
//! [`add_part_copy`] asks for a part pane named `name` as a copy of the part pane `source`, the last of its parent's
//! children. At the first build of that layout after the ask, the resource gets the copy: its record (the source's,
//! with the new part's index and its own subtree), its part (the source's, pointing at itself, with the new pane's
//! index), both tables grown by one in new arrays (guest memory from the system region, never freed: the resource lives
//! as long as the run), and the subtree ends of the parent and its ancestors raised by one. That holds when the
//! parent's subtree is the last of the layout (every ancestor's end is the count): the copy is appended to the panes in
//! pre-order. A layout where it is not is left as it is and the log says so. Built after that, the layout has the pane
//! and every screen that counts its parts by name sees it (the system overlay's `Pa_Guide_00`, `01` ...: 3 guide
//! slots with `Pa_Guide_02`). Its name's hash is not the game's own (its function is not known here): nothing in the
//! game looks a pane added this way up by its hash, only by its name, as a screen built from the layout does.
//!
//! A build copies its panes' kinds, flags and places from a template, a layout the holder built from the resource
//! before (by the pane's index), when it has one; and a resource can have several holders, each with its own. A
//! template built before the copy has a pane fewer, and the copy would take whatever lies past its last pane (built as
//! a null pane). So at each build of an extended layout, a holder whose template has fewer panes than the resource lets
//! it go, and the layout is built from the resource's records, as the template itself was (a little more work at each
//! build).
//!
//! The ocarina's hints ("Play a note" and the notes' icons) are built once, as the area loads, and shown and hidden
//! from then on, while the prompts space their icons in the layouts' file as the game holds it (`host/prompts.c`),
//! whenever the buttons change (#4416). [`place_hint_icon`] puts a built icon where the resource's record, which is the
//! file's, has it now.
//!
//! The resource is shared: a layout extended once stays extended for the run, and a copy asked for twice is made once.

use std::sync::Mutex;

use game_sites::{SiteCx, SiteFn};

use crate::lock;
use crate::{layout::menus, mem};

/// The resource's name.
const RES_NAME: u64 = menus::RES_NAME.offset();
/// The panes' table.
const PANES: u64 = menus::RES_PANE_NAMES.offset();
/// The kinds' tables: the first, the one after the last, and the space between two.
const KIND_TABLES: (u64, u64, u64) = (0x40, 0x100, 0x20);
/// The text boxes' table, and in one's object the pointer to its text.
const TEXTS: u64 = 0x80;
const TEXT_SHOWN: u64 = 0x10;
/// A table's names, objects, hashes and count words.
const T_NAMES: u64 = 0;
const T_OBJECTS: u64 = 8;
const T_HASHES: u64 = 0x10;
const T_COUNT: u64 = 0x18;
/// A pane's record: its size, its parent's index, its subtree's end, its index in its kind's table.
const REC_SIZE: usize = 0x44;
const REC_PARENT: u64 = 0x28;
const REC_END: u64 = 0x34;
const REC_KIND_INDEX: u64 = 0x42;
/// ... its place across, from its parent (f32).
const REC_X: u64 = 0x1c;
/// The ocarina's hints (as `builder/crates/build-assets/src/prompts/layout.rs` has them).
const HINTS: [&str; 3] = ["PaGuideKeyOcarinaInput_00", "PaGuideKeyOcarinaInput_01", KEY_HINT];
/// The hint of what buttons do now ([`tells_play_buttons`]); the scarecrow's song uses it too.
const KEY_HINT: &str = "PaGuideKeyCapture_00";
/// Their icons that stay where they are built: the text and the first two are their animations' to place, which the
/// game reads from the file.
const HINT_ICONS: [&str; 3] = ["T_Icon_02", "T_Icon_03", "T_Icon_04"];
/// A part's object: its size, its overrides' pointer, where that points in a part with none, its pane's index.
const PART_SIZE: usize = 0x58;
const PART_OVERRIDES: u64 = 0x38;
const PART_OVERRIDES_OWN: u64 = 0x48;
const PART_PANE: u64 = 0x40;
/// The build's register with its build information (`[x1]` the resource's holder, `[[x1]]` the resource).
const BUILD_INFO_REG: usize = 1;
/// The holder's template: a layout built from the resource before, whose panes a build copies its panes' kinds and
/// flags from, by index (`f_81545d60`: `[[x1]+0xa0]`); 0 none, and the build makes each pane from its record.
const HOLDER_TEMPLATE: u64 = 0xa0;
/// The template's layout (`[template+0x40]`, `f_807920f0`) and its count of panes (u16, as a built layout keeps it).
const TEMPLATE_LAYOUT: u64 = 0x40;
const LAYOUT_PANE_COUNT: u64 = menus::LAYOUT_COUNT.offset();
/// The most panes a layout's table is read for (the game's have tens).
const MAX_PANES: u32 = 4096;

/// A part pane asked for: `name`, a copy of the part pane `source` of the layout `layout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartCopy {
    /// The layout's name, as its resource has it (`SystemOverlay_00`).
    pub layout: &'static str,
    /// The part pane copied (`Pa_Guide_01`).
    pub source: &'static str,
    /// The new pane's name (`Pa_Guide_02`).
    pub name: &'static str,
}

/// The copies asked for.
static WANTED: Mutex<Vec<PartCopy>> = Mutex::new(Vec::new());

/// Asks for a part pane copied into a layout from its next build on (any thread; asked twice, made once).
pub fn add_part_copy(copy: PartCopy) {
    let mut w = lock(&WANTED);
    if !w.contains(&copy) {
        w.push(copy);
    }
}

/// The copy no longer asked for (a resource extended already keeps its pane).
pub fn remove_part_copy(copy: PartCopy) {
    lock(&WANTED).retain(|c| *c != copy);
}

/// The panes whose subtree ends are raised for a pane appended under `parent`: the parent and its ancestors, when
/// each one's subtree reaches the end of the `n` panes (`records`: each pane's parent, -1 none, and subtree end);
/// `None` when one does not (the copy would not be in pre-order) or the tree is not one.
#[must_use]
pub fn ends_to_raise(records: &[(i32, u32)], parent: usize) -> Option<Vec<usize>> {
    let n = u32::try_from(records.len()).ok()?;
    let mut out = Vec::new();
    let mut at = i32::try_from(parent).ok()?;
    while at >= 0 {
        let (up, end) = *records.get(usize::try_from(at).ok()?)?;
        if end != n || out.len() > records.len() {
            return None;
        }
        out.push(usize::try_from(at).ok()?);
        at = up;
    }
    Some(out)
}

/// The 64-bit FNV-1a of a name: the copy's hash (not the game's function: see the module's notes).
#[must_use]
pub fn name_hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// A C string at `addr` (at most 128 bytes).
fn text(addr: u64) -> Option<String> {
    let mut buf = [0u8; 128];
    if addr == 0 || !mem::read_bytes(addr, 0, &mut buf) {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0)?;
    String::from_utf8(buf[..end].to_vec()).ok()
}

/// A table of the resource: its names', objects' and hashes' arrays and its count word.
#[derive(Debug, Clone, Copy)]
struct Table {
    at: u64,
    names: u64,
    objects: u64,
    hashes: u64,
    count_word: u64,
}

impl Table {
    fn read(res: u64, at: u64) -> Option<Self> {
        Some(Self {
            at,
            names: mem::read_ptr(res, at + T_NAMES)?,
            objects: mem::read_ptr(res, at + T_OBJECTS)?,
            hashes: mem::read::<u64>(res, at + T_HASHES)?,
            count_word: mem::read::<u64>(res, at + T_COUNT)?,
        })
    }

    #[allow(clippy::cast_possible_truncation, reason = "the count is the word's low 32 bits")]
    fn count(&self) -> u32 {
        self.count_word as u32
    }

    fn name(&self, i: u32) -> Option<String> {
        text(mem::read_ptr(self.names, 8 * u64::from(i))?)
    }

    fn index_of(&self, name: &str) -> Option<u32> {
        (0..self.count().min(MAX_PANES)).find(|&i| self.name(i).as_deref() == Some(name))
    }

    /// The table grown by one in new arrays at `to` (three of `count + 1` words): the old entries, then the new one.
    fn grown(&self, res: u64, to: u64, name: u64, object: u64, hash: u64) -> bool {
        let n = u64::from(self.count());
        let len = 8 * n;
        let mut copy = vec![0u8; usize::try_from(len).unwrap_or(0)];
        let room = 8 * (n + 1);
        let (names, objects, hashes) = (to, to + room, to + 2 * room);
        let mut ok = true;
        for (from, into, last) in
            [(self.names, names, name), (self.objects, objects, object), (self.hashes, hashes, hash)]
        {
            ok &= from != 0 && mem::read_bytes(from, 0, &mut copy) && mem::write_bytes(into, 0, &copy);
            ok &= mem::write::<u64>(into, len, last);
        }
        ok && mem::write::<u64>(res, self.at + T_NAMES, names)
            && mem::write::<u64>(res, self.at + T_OBJECTS, objects)
            && mem::write::<u64>(res, self.at + T_HASHES, hashes)
            && mem::write::<u64>(res, self.at + T_COUNT, self.count_word + 1)
    }
}

/// The copy made in the resource `res` (its name checked): `Ok(true)` made, `Ok(false)` not this layout or made
/// already, `Err` why it cannot be.
fn extend(res: u64, copy: PartCopy) -> Result<bool, String> {
    if text(mem::read_ptr(res, RES_NAME).unwrap_or(0)).as_deref() != Some(copy.layout) {
        return Ok(false);
    }
    let panes = Table::read(res, PANES).ok_or("its panes' table is not readable")?;
    let n = panes.count();
    if n == 0 || n > MAX_PANES {
        return Err(format!("{n} panes"));
    }
    if panes.index_of(copy.name).is_some() {
        return Ok(false);
    }
    let src = panes.index_of(copy.source).ok_or_else(|| format!("no pane {}", copy.source))?;
    // (its kind's table: the one of the kinds' that names it)
    let (first, last, step) = KIND_TABLES;
    let parts = (0..(last - first) / step)
        .filter_map(|k| Table::read(res, first + k * step))
        .find(|t| t.count() <= MAX_PANES && t.index_of(copy.source).is_some())
        .ok_or_else(|| format!("{} is in no kind's table", copy.source))?;
    let part = parts.index_of(copy.source).unwrap_or(0);
    let records: Vec<(u64, (i32, u32))> = (0..n)
        .map(|i| {
            let r = mem::read_ptr(panes.objects, 8 * u64::from(i)).unwrap_or(0);
            (r, (mem::read::<i32>(r, REC_PARENT).unwrap_or(-2), mem::read::<u32>(r, REC_END).unwrap_or(0)))
        })
        .collect();
    let (src_rec, (parent, _)) = records[src as usize];
    let tree: Vec<(i32, u32)> = records.iter().map(|(_, t)| *t).collect();
    let raise = usize::try_from(parent)
        .ok()
        .and_then(|p| ends_to_raise(&tree, p))
        .ok_or_else(|| format!("{}'s parent's panes are not the last of the layout", copy.source))?;
    if mem::read::<i16>(src_rec, REC_KIND_INDEX).map(i64::from) != Some(i64::from(part)) {
        return Err(format!("{}'s record and its part disagree", copy.source));
    }
    let part_obj = mem::read_ptr(parts.objects, 8 * u64::from(part)).ok_or("its part is not readable")?;

    // One block: the name, the record, the part, then the two tables' arrays.
    let name_len = copy.name.len() as u64 + 1;
    let rec_at = (name_len + 15) & !15;
    let part_at = rec_at + ((REC_SIZE as u64 + 15) & !15);
    let panes_at = part_at + PART_SIZE as u64;
    let parts_at = panes_at + 3 * 8 * (u64::from(n) + 1);
    let size = parts_at + 3 * 8 * (u64::from(parts.count()) + 1);
    let block = host_sys::mem::sys_alloc(size, 16).ok_or("the system region is full")?;
    let (name, rec, new_part) = (block, block + rec_at, block + part_at);

    let mut bytes = copy.name.as_bytes().to_vec();
    bytes.push(0);
    let mut rec_bytes = [0u8; REC_SIZE];
    let mut part_bytes = [0u8; PART_SIZE];
    let new_index = u16::try_from(parts.count()).map_err(|_| "too many parts")?;
    let own = mem::read_ptr(part_obj, PART_OVERRIDES) == Some(part_obj + PART_OVERRIDES_OWN);
    let copied = mem::write_bytes(name, 0, &bytes)
        && mem::read_bytes(src_rec, 0, &mut rec_bytes)
        && mem::write_bytes(rec, 0, &rec_bytes)
        && mem::write::<u32>(rec, REC_END, n + 1)
        && mem::write::<u16>(rec, REC_KIND_INDEX, new_index)
        && mem::read_bytes(part_obj, 0, &mut part_bytes)
        && mem::write_bytes(new_part, 0, &part_bytes)
        && (!own || mem::write::<u64>(new_part, PART_OVERRIDES, new_part + PART_OVERRIDES_OWN))
        && mem::write::<u32>(new_part, PART_PANE, n);
    if !copied {
        return Err("its record or part could not be copied".to_owned());
    }
    let hash = name_hash(copy.name);
    if !(parts.grown(res, block + parts_at, name, new_part, hash)
        && panes.grown(res, block + panes_at, name, rec, hash))
    {
        return Err("its tables could not be grown".to_owned());
    }
    for i in raise {
        let _ = mem::write::<u32>(records[i].0, REC_END, n + 1);
    }
    Ok(true)
}

/// The ring's L given its icon in the resource `res`, when it is the ring's: the game has a text box there and leaves
/// it empty. `None` with nothing to do: another layout, or given already.
fn give_ring_icon(res: u64) -> Option<()> {
    if mem::read_ptr(res, RES_NAME).and_then(text)? != RING {
        return None;
    }
    let texts = Table::read(res, TEXTS)?;
    let box_ = mem::read_ptr(texts.objects, 8 * u64::from(texts.index_of("T_KeyL_00")?))?;
    if mem::read::<u8>(mem::read_ptr(box_, TEXT_SHOWN)?, 0)? != 0 {
        return None;
    }
    let icon = host_sys::mem::sys_alloc(16, 16)?;
    let bytes = crate::prompts::switch_icon(crate::in_play::ALONE);
    (mem::write_bytes(icon, 0, &bytes) && mem::write::<u64>(box_, TEXT_SHOWN, icon)).then_some(())
}

/// `layout.build` (a layout about to be built; x1 its build information): the copies asked for this layout made in
/// its resource first.
fn on_layout_build(cx: &mut SiteCx<'_, '_>) -> i32 {
    let wanted = lock(&WANTED).clone();
    let info = cx.guest().x(BUILD_INFO_REG);
    let Some(holder) = mem::read_ptr(info, 0) else { return 0 };
    let Some(res) = mem::read_ptr(holder, 0) else { return 0 };
    // (one build at a time extends: a resource two threads build at once is extended once)
    static EXTENDING: Mutex<()> = Mutex::new(());
    let _one = lock(&EXTENDING);
    let _ = give_ring_icon(res);
    let mut extended = false;
    for copy in wanted {
        match extend(res, copy) {
            Ok(true) => {
                extended = true;
                host_sys::log::info(&format!(
                    "layouts: {} has {} now, a copy of {}",
                    copy.layout, copy.name, copy.source
                ));
            }
            Ok(false) => {
                extended |= Table::read(res, PANES).is_some_and(|p| p.index_of(copy.name).is_some());
            }
            Err(why) => host_sys::log::info(&format!(
                "layouts: {} cannot have {} ({why}): left as it is",
                copy.layout, copy.name
            )),
        }
    }
    if extended {
        let_stale_template_go(holder, res);
    }
    0
}

/// A built pane of an ocarina's hint put where its layout's file has it now, when it is one of the icons the hint keeps
/// where it was built; `true` when it moved (its transform is then to be made again).
pub(crate) fn place_hint_icon(pane: u64) -> bool {
    let moved = || {
        let layout = menus::PANE_LAYOUT.read_ptr(pane)?;
        let res = menus::LAYOUT_RES.read_ptr(layout)?;
        let from = pane.checked_sub(menus::LAYOUT_PANES.read_ptr(layout)?)?;
        let (i, count) = (from / menus::PANE_SIZE, menus::LAYOUT_COUNT.read(layout)?);
        let panes = Table::read(res, PANES)?;
        if from % menus::PANE_SIZE != 0 || i >= u64::from(count) || panes.count() != u32::from(count) {
            return None;
        }
        let x = mem::read::<f32>(mem::read_ptr(panes.objects, 8 * i)?, REC_X).filter(|x| x.is_finite())?;
        // (there already, as at nearly every draw: its names are left unread)
        if menus::OVERLAY_LOCAL_X.read(pane)?.to_bits() == x.to_bits() {
            return None;
        }
        let ours = HINT_ICONS.contains(&panes.name(u32::try_from(i).ok()?)?.as_str())
            && HINTS.contains(&text(mem::read_ptr(res, RES_NAME)?)?.as_str());
        (ours && menus::OVERLAY_LOCAL_X.write(pane, x)).then_some(())
    };
    moved().is_some()
}

/// The left button's label ends beside its icon. The other three start there. The game caches both
/// the pane's anchor and the text box's alignment when it builds the ring.
fn align_ring_label(pane: u64, record: u64) -> Option<u32> {
    use crate::layout::action_prompt as ring;

    // The file numbers the two anchor points from one. Live panes number them from zero.
    let (anchor, align) = match ring::ANCHOR.read(record)? {
        0x49 => (0x38, 0),
        0x59 => (0x48, ring::RIGHT_ALIGNED),
        _ => return None,
    };
    if ring::LIVE_ANCHOR.read(pane)? == anchor {
        return Some(0);
    }
    let label = ring::LINK_BOX.read_ptr(ring::TEXT_LINK.read_ptr(pane)?)?;
    if ring::BOX_PANE.read_ptr(label)? != pane {
        return None;
    }
    let style = ring::BOX_STYLE.read(label)?;
    let _ = ring::BOX_STYLE.write(label, (style & !ring::HORIZONTAL) | align);
    let _ = ring::LIVE_ANCHOR.write(pane, anchor);
    Some(menus::OVERLAY_DIRTY_TRANSFORM | ring::RELAYOUT_TEXT)
}

/// Each background shades the three small icons and leaves a gap for the active button.
/// Only exchange materials the four pictures already use on this screen.
fn ring_backgrounds(table: u64, live: u64, panes: Table) -> Option<()> {
    use crate::layout::action_prompt as ring;

    let materials = ring::MATERIALS.read_ptr(table)?;
    let mut pictures = [0; 4];
    let mut current = [0; 4];
    let mut wanted = [0; 4];
    for (i, base) in ring::BASES.into_iter().enumerate() {
        let record = mem::read_ptr(panes.objects, 8 * base)?;
        let index = ring::MATERIAL_INDEX.read(record)?;
        let picture = ring::PICTURE.read_ptr(live.checked_add(base * menus::PANE_SIZE)?)?;
        pictures[i] = picture;
        current[i] = ring::PICTURE_MATERIAL.read_ptr(picture)?;
        wanted[i] = materials.checked_add(u64::from(index) * ring::MATERIAL_SIZE)?;
    }
    let mut before = current;
    let mut after = wanted;
    before.sort_unstable();
    after.sort_unstable();
    if before != after {
        return None;
    }
    for (i, picture) in pictures.into_iter().enumerate() {
        if current[i] != wanted[i] {
            let _ = ring::PICTURE_MATERIAL.write(picture, wanted[i]);
        }
    }
    Some(())
}

/// Update the copies the ring made of the layout. Its animation owns opacity and visibility.
pub(crate) fn place_ring(screen: u64) -> Option<()> {
    use crate::layout::action_prompt as ring;
    use crate::layout::map::{PANE_SCALE_X, PANE_SCALE_Y};

    let table = menus::OVERLAY_TABLE.read_ptr(menus::SCREEN_LAYOUT.read_ptr(screen)?)?;
    let res = menus::LAYOUT_RES.read_ptr(table)?;
    let live = menus::LAYOUT_PANES.read_ptr(table)?;
    let panes = Table::read(res, PANES)?;
    if panes.count() < 48
        || panes.count() != u32::from(menus::LAYOUT_COUNT.read(table)?)
        || text(menus::RES_NAME.read_ptr(res)?)? != RING
    {
        return None;
    }
    // Check all four bases before touching the screen, as ring_entries does when building ring.bin.
    let record = |i| mem::read_ptr(panes.objects, 8 * i);
    for base in ring::BASES {
        let r = record(base)?;
        if ring::WIDTH.read(r)? != 320.0 || ring::HEIGHT.read(r)? != 320.0 {
            return None;
        }
    }
    let _ = ring_backgrounds(table, live, panes);
    for base in ring::BASES {
        for slot in 0..10 {
            let pane = live.checked_add((base + slot) * menus::PANE_SIZE)?;
            let r = record(base + slot)?;
            let mut dirty = 0;
            let mut copy = |field: mem::Field<f32>, value: f32| {
                if value.is_finite() && field.read(pane) != Some(value) && field.write(pane, value) {
                    dirty |= menus::OVERLAY_DIRTY_TRANSFORM;
                }
            };
            // The three small letters and the active button move around the ring. Its five children
            // follow the banner to the other side when the button moves to or from the left.
            if slot != 0 {
                copy(menus::OVERLAY_LOCAL_X, mem::read(r, REC_X)?);
            }
            if (1..=4).contains(&slot) {
                copy(menus::OVERLAY_LOCAL_Y, mem::read(r, REC_X + 4)?);
            } else if slot == 0 || slot == 5 || slot == 7 {
                copy(PANE_SCALE_X, ring::SCALE_X.read(r)?);
                copy(PANE_SCALE_Y, ring::SCALE_Y.read(r)?);
            }
            if slot == 8 {
                dirty |= align_ring_label(pane, r).unwrap_or(0);
            }
            if dirty != 0 {
                let flags = menus::OVERLAY_DIRTY.read(pane)?;
                let _ = menus::OVERLAY_DIRTY.write(pane, flags | dirty);
            }
        }
    }
    Some(())
}

/// The cards of the special actions ("Roll Attack"), as Link learns one and on the pause menu's page of them.
const ACTION_CARDS: [&str; 2] = ["PaTutorialGuide_00", "PaActionGuide_01"];
/// The action ring ("Pick Up").
const RING: &str = "DoCommand_00";
/// The labels right of the pause menu's Basic Controls picture, the face buttons' among them.
const PICTURE: &str = "PaControllerKeyR_00";

/// When what a built pane is of tells the buttons of play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tells {
    /// While Link is in play: the hint of what they do now, along the bottom of the screen ("Throw", "Set Down").
    InPlay,
    /// Always, whatever Link holds: a special action's card.
    Card,
    /// As a card does, on the picture prepared at the start ([`crate::prompts::set_picture`]).
    Picture,
    /// The action ring: its prompt's input ([`crate::in_play::ring_input`]).
    Ring,
}

/// When the layout a built pane is of tells the buttons of play, `None` for one that never does.
pub(crate) fn tells_play_buttons(pane: u64) -> Option<Tells> {
    let name = menus::PANE_LAYOUT
        .read_ptr(pane)
        .and_then(|layout| menus::LAYOUT_RES.read_ptr(layout))
        .and_then(|res| text(mem::read_ptr(res, RES_NAME)?));
    match name?.as_str() {
        KEY_HINT => Some(Tells::InPlay),
        PICTURE => Some(Tells::Picture),
        RING => Some(Tells::Ring),
        n if ACTION_CARDS.contains(&n) => Some(Tells::Card),
        _ => None,
    }
}

/// The holder's template let go when it has fewer panes than the extended resource (built before the copy).
fn let_stale_template_go(holder: u64, res: u64) {
    let template = mem::read::<u64>(holder, HOLDER_TEMPLATE).unwrap_or(0);
    if template == 0 {
        return;
    }
    let built = mem::read_ptr(template, TEMPLATE_LAYOUT).and_then(|l| mem::read::<u16>(l, LAYOUT_PANE_COUNT));
    let panes = Table::read(res, PANES).map(|p| p.count());
    if let (Some(built), Some(panes)) = (built, panes)
        && u32::from(built) < panes
    {
        let _ = mem::write::<u64>(holder, HOLDER_TEMPLATE, 0);
        let name = text(mem::read_ptr(res, RES_NAME).unwrap_or(0)).unwrap_or_default();
        host_sys::log::info(&format!(
            "layouts: {name}'s template of {built} panes let go ({panes} now): built from its resource from now on"
        ));
    }
}

/// The layouts' engine callbacks, by site.
pub(crate) const ENGINE_CALLBACKS: &[(&str, SiteFn)] = &[("layout.build", on_layout_build)];

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up layout's tree in pre-order, (parent, subtree end) of its 8 panes: a root (0) with a header (1: panes
    /// 2 and 3) and a footer (4: pane 5, and a row 6 holding a guide, 7) after it.
    const TREE: [(i32, u32); 8] = [(-1, 8), (0, 4), (1, 3), (1, 4), (0, 8), (4, 6), (4, 8), (6, 8)];

    #[test]
    fn a_guide_appended_under_the_last_row_raises_it_and_its_ancestors() {
        // (under the row, 6, under the footer, 4, under the root)
        assert_eq!(ends_to_raise(&TREE, 6), Some(vec![6, 4, 0]));
    }

    #[test]
    fn a_parent_whose_panes_are_not_the_last_is_refused() {
        // (the header, 1: the footer's panes come after its own)
        assert_eq!(ends_to_raise(&TREE, 1), None);
        assert_eq!(ends_to_raise(&TREE, 99), None);
    }

    #[test]
    fn the_rings_l_is_given_its_icon_once() {
        use host_sys::fake;
        fake::reset();
        let (res, names, objects, box_, strings) = (0x10_0000u64, 0x10_1000, 0x10_1100, 0x10_1200, 0x10_2000);
        fake::map(res, 0x4000);
        let string = |i: u64, s: &str| {
            fake::write(strings + 0x20 * i, format!("{s}\0").as_bytes());
            strings + 0x20 * i
        };
        fake::write_u64(names, string(1, "T_KeyL_00"));
        fake::write_u64(objects, box_);
        for (at, v) in [(T_NAMES, names), (T_OBJECTS, objects), (T_HASHES, names), (T_COUNT, 8 << 32 | 1)] {
            fake::write_u64(res + TEXTS + at, v);
        }
        fake::write_u64(box_ + TEXT_SHOWN, string(2, ""));
        fake::write_u64(res + RES_NAME, string(3, "PaGuideKey_00"));
        assert_eq!(give_ring_icon(res), None, "another layout");
        fake::write_u64(res + RES_NAME, string(3, RING));
        assert_eq!(give_ring_icon(res), Some(()));
        let shown = mem::read_ptr(box_, TEXT_SHOWN).unwrap();
        assert_eq!(fake::read(shown, 4), "\u{e044}\0".as_bytes(), "the game's L");
        assert_eq!(give_ring_icon(res), None, "it has one now");
    }

    #[test]
    fn a_copy_asked_twice_is_one() {
        let c = PartCopy { layout: "L", source: "A", name: "B" };
        add_part_copy(c);
        add_part_copy(c);
        assert_eq!(WANTED.lock().unwrap().iter().filter(|x| **x == c).count(), 1);
        remove_part_copy(c);
        assert!(!WANTED.lock().unwrap().contains(&c));
    }

    #[test]
    fn the_hash_is_fnv_1a() {
        assert_eq!(name_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(name_hash("Pa_Guide_02"), name_hash("Pa_Guide_01"));
    }
}
