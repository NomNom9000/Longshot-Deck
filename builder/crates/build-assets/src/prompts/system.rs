//! System guide assets. The placement data refers to native pane records and never remaps their names or messages.

use super::faces::{self, PADDLE, PADS};
use super::guides::{HAND_GUIDES, guide_at};
use super::layout::{Run, f32_at, layout_copies, layout_panes, put_runs, u32_at, u64_at};
use crate::texture::Texture;
use std::collections::{HashMap, HashSet};

const PAGE: &str = "PaSystemController_00";
const BASE: &str = "N_Basic_00";
const GROUPS: [&str; 3] = ["N_ABXY_00", "N_CrossKey_00", "N_RStick_00"];
const ROWS: [&str; 18] = [
    "N_BtnA_00",
    "N_BtnB_00",
    "N_BtnX_00",
    "N_BtnY_00",
    "N_LStick_00",
    "N_BtnRStick_00",
    "N_L_00",
    "N_R_00",
    "N_ZL_00",
    "N_ZR_00",
    "N_Plus_00",
    "N_Minus_00",
    "N_CrossKeyLeft_00",
    "N_CrossKeyUp_00",
    "N_CrossKeyRight_00",
    "N_CrossKeyDown_00",
    "N_BtnA_01",
    "N_BtnRStick_01",
];
const STRIPS: [&str; 11] = [
    "P_LineZL_01",
    "P_LineL_01",
    "P_LineMinus_01",
    "P_LineLStick_01",
    "P_LineCrossKey_01",
    "P_LineZR_01",
    "P_LineR_01",
    "P_LinePlus_01",
    "P_LineABXY_01",
    "P_LineABXY_02",
    "P_LineRStick_01",
];
const STACK_GAP: f64 = 5.0;
const RECORD: usize = 0x44;
const X: usize = 0x1c;
const Y: usize = 0x20;
const PARENT: usize = 0x28;
const HEIGHT: usize = 0x30;
const END: usize = 0x34;
const FLAGS: usize = 0x38;
const MAX_COPIES: usize = 8;

struct Row {
    record: u32,
    parent_xy: (f32, f32),
    flags: u8,
    stated: bool,
}

struct Copy {
    start: u32,
    end: u32,
    rows: Vec<Row>,
    strips: Vec<u32>,
}

pub(super) struct Guide {
    copies: Vec<Copy>,
    flatten: Vec<Run>,
}

struct Panes {
    index: HashMap<String, usize>,
    offsets: Vec<usize>,
}

impl Panes {
    fn read(layout: &[u8]) -> Option<Self> {
        let mut records = layout_panes(layout)?;
        if records.len() != u32_at(layout, 0x130)? as usize {
            return None;
        }
        records.sort_unstable_by_key(|(_, off)| *off);
        let mut index = HashMap::new();
        let mut offsets = Vec::new();
        for (name, off) in records {
            layout.get(off..off.checked_add(RECORD)?)?;
            if offsets.last().is_some_and(|last| off < last + RECORD)
                || off < 0x134
                || index.insert(name, offsets.len()).is_some()
            {
                return None;
            }
            offsets.push(off);
        }
        Some(Self { index, offsets })
    }

    fn named(&self, name: &str) -> Option<usize> {
        self.index.get(name).copied()
    }

    fn children(&self, layout: &[u8], parent: usize) -> Option<Vec<usize>> {
        let end = u32_at(layout, self.offsets[parent] + END)? as usize;
        if !(parent + 1..=self.offsets.len()).contains(&end) {
            return None;
        }
        Some(
            (parent + 1..end)
                .filter(|&child| u32_at(layout, self.offsets[child] + PARENT) == Some(parent as u32))
                .collect(),
        )
    }

    fn xy(&self, layout: &[u8], index: usize) -> Option<(f64, f64)> {
        let off = self.offsets[index];
        let x = f32_at(layout, off + X)?;
        let y = f32_at(layout, off + Y)?;
        (x.is_finite() && y.is_finite()).then_some((x.into(), y.into()))
    }

    fn parent_xy(&self, layout: &[u8], index: usize) -> Option<(f32, f32)> {
        let (mut x, mut y) = (0.0, 0.0);
        let mut child = index;
        while child > 0 {
            let parent = u32_at(layout, self.offsets[child] + PARENT)? as usize;
            if parent >= child || (u32_at(layout, self.offsets[parent] + END)? as usize) <= child {
                return None;
            }
            let (px, py) = self.xy(layout, parent)?;
            (x, y) = (x + px, y + py);
            child = parent;
        }
        let (x, y) = (x as f32, y as f32);
        (x.is_finite() && y.is_finite()).then_some((x, y))
    }
}

/// The rows whose visibility is controlled by the layout's OnOff animations.
fn stated_rows(layout: &[u8], pane_count: usize) -> Option<HashSet<usize>> {
    let mut rows = HashSet::new();
    for off in (0..layout.len().saturating_sub(0x38)).step_by(8) {
        let name = u64_at(layout, off)?;
        if name == 0 || !layout.get(name..).is_some_and(|bytes| bytes.starts_with(b"OnOff_")) {
            continue;
        }
        let count = u32_at(layout, off + 16)?;
        if !(1..=8).contains(&count)
            || [32, 48].iter().any(|&x| u32_at(layout, off + x) != Some(count))
            || [20, 36, 52].map(|x| u32_at(layout, off + x)) != [Some(8), Some(8), Some(1)]
        {
            continue;
        }
        let entries = u64_at(layout, off + 8)?;
        for i in 0..count as usize {
            let entry = u64_at(layout, entries.checked_add(8 * i)?)?;
            let code = u64_at(layout, entry)?;
            let bytes = layout.get(code..code.checked_add(4)?)?;
            if bytes[0] == 0x7f && bytes[3] == 2 {
                let encoded = u16::from_le_bytes([bytes[1], bytes[2]]) >> 3;
                let pane = ((encoded >> 5 & 15) << 4 | (encoded & 15)) as usize;
                if encoded >> 9 == 6 && pane < pane_count {
                    rows.insert(pane);
                }
            }
        }
    }
    Some(rows)
}

fn flatten(original: &[u8], panes: &Panes) -> Option<Vec<u8>> {
    let base = panes.named(BASE)?;
    let mut result = original.to_vec();
    let write_u32 = |data: &mut [u8], at: usize, value: usize| {
        data[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    };
    let move_pane = |data: &mut [u8], index: usize, x: f64, y: f64| {
        let (x, y) = (x as f32, y as f32);
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let off = panes.offsets[index];
        write_u32(data, off + PARENT, base);
        data[off + X..off + X + 4].copy_from_slice(&x.to_le_bytes());
        data[off + Y..off + Y + 4].copy_from_slice(&y.to_le_bytes());
        Some(())
    };
    let rows: HashSet<usize> = ROWS.iter().map(|name| panes.named(name)).collect::<Option<_>>()?;
    for name in GROUPS {
        let group = panes.named(name)?;
        let at = panes.offsets[group];
        if u32_at(original, at + PARENT)? as usize != base {
            return None;
        }
        let (gx, gy) = panes.xy(original, group)?;
        write_u32(&mut result, at + END, group + 1);
        for align in panes.children(original, group)? {
            if rows.contains(&align) {
                return None;
            }
            let (ax, ay) = panes.xy(original, align)?;
            let children = panes.children(original, align)?;
            if !children.iter().all(|child| rows.contains(child)) {
                return None;
            }
            let heights: Vec<f64> = children
                .iter()
                .map(|&child| {
                    let h = f32_at(original, panes.offsets[child] + HEIGHT)?;
                    (h.is_finite() && h >= 0.0).then_some(f64::from(h))
                })
                .collect::<Option<_>>()?;
            let mut top = ay + (heights.iter().sum::<f64>() + STACK_GAP * (heights.len() as f64 - 1.0)) / 2.0;
            for (child, h) in children.into_iter().zip(heights) {
                let (x, _) = panes.xy(original, child)?;
                move_pane(&mut result, child, gx + ax + x, gy + top - h / 2.0)?;
                top -= h + STACK_GAP;
            }
            write_u32(&mut result, panes.offsets[align] + END, align + 1);
            move_pane(&mut result, align, gx + ax, gy + ay)?;
        }
    }
    Some(result)
}

fn differences(start: usize, before: &[u8], after: &[u8]) -> Vec<Run> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for i in (0..before.len()).filter(|&i| before[i] != after[i]) {
        if let Some((_, end)) = spans.last_mut()
            && i.saturating_sub(*end) <= 8
        {
            *end = i + 1;
        } else {
            spans.push((i, i + 1));
        }
    }
    spans.into_iter().map(|(a, z)| (start + a, after[a..z].to_vec())).collect()
}

pub(super) fn guide(archive: &[u8]) -> Option<Guide> {
    let copies = layout_copies(archive, PAGE);
    if copies.is_empty() || copies.len() > MAX_COPIES {
        return None;
    }
    let mut guide = Guide { copies: Vec::new(), flatten: Vec::new() };
    for (start, end) in copies {
        let layout = &archive[start..end];
        let panes = Panes::read(layout)?;
        let flat = flatten(layout, &panes)?;
        let stated = stated_rows(layout, panes.offsets.len())?;
        let rows = ROWS
            .iter()
            .map(|name| {
                let i = panes.named(name)?;
                let off = panes.offsets[i];
                Some(Row {
                    record: u32::try_from(start + off).ok()?,
                    parent_xy: panes.parent_xy(&flat, i)?,
                    flags: layout[off + FLAGS],
                    stated: stated.contains(&i),
                })
            })
            .collect::<Option<_>>()?;
        let strips = STRIPS
            .iter()
            .map(|name| u32::try_from(start + panes.offsets[panes.named(name)?]).ok())
            .collect::<Option<_>>()?;
        guide.flatten.extend(differences(start, layout, &flat));
        guide.copies.push(Copy { start: u32::try_from(start).ok()?, end: u32::try_from(end).ok()?, rows, strips });
    }
    Some(guide)
}

pub(super) struct GuideTextures<'a>(Vec<(&'a Texture, usize)>);

impl<'a> GuideTextures<'a> {
    pub(super) fn read(textures: &'a HashMap<String, Texture>, len: usize) -> Option<Self> {
        let mut regions = Vec::new();
        for name in HAND_GUIDES {
            let t = textures.get(name)?;
            if (t.format, t.width, t.height) != (0x1d01, 1555, 1511) || !matches!(t.gobs, 1 | 2 | 4 | 8 | 16 | 32) {
                return None;
            }
            let (w, h) = t.blocks();
            let size = (w * 8).div_ceil(64) * h.div_ceil(8 * t.gobs) * t.gobs * 512;
            if u32::try_from(t.data).is_err()
                || t.data.checked_add(size)? > len
                || regions
                    .iter()
                    .any(|&(other, n): &(&Texture, usize)| t.data < other.data + n && other.data < t.data + size)
            {
                return None;
            }
            regions.push((t, size));
        }
        Some(Self(regions))
    }

    pub(super) fn ranges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.0.iter().map(|&(t, size)| (t.data, size))
    }
}

impl Guide {
    /// HPGD v4. The layout identity remains in the game; each record points to its own original pane.
    pub(super) fn bin(&self, textures: &GuideTextures<'_>) -> Vec<u8> {
        let mut out = b"HPGD\x04\0\0\0".to_vec();
        for &(t, _) in &textures.0 {
            out.extend((t.data as u32).to_le_bytes());
            out.extend((t.width as u16).to_le_bytes());
            out.extend((t.height as u16).to_le_bytes());
            out.extend([t.gobs as u8, 0, 0, 0]);
        }
        out.extend((self.copies.len() as u32).to_le_bytes());
        for c in &self.copies {
            out.extend(c.start.to_le_bytes());
            out.extend(c.end.to_le_bytes());
            for row in &c.rows {
                out.extend(row.record.to_le_bytes());
                out.extend(row.parent_xy.0.to_le_bytes());
                out.extend(row.parent_xy.1.to_le_bytes());
                out.extend([row.flags, u8::from(row.stated), 0, 0]);
            }
            for strip in &c.strips {
                out.extend(strip.to_le_bytes());
            }
        }
        put_runs(&mut out, &self.flatten);
        out
    }

    pub(super) fn ranges(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.copies
            .iter()
            .flat_map(|c| c.rows.iter().map(|r| r.record).chain(c.strips.iter().copied()))
            .map(|off| (off as usize, RECORD))
            .chain(self.flatten.iter().map(|(off, data)| (*off, data.len())))
    }
}

pub(super) fn face_bin(face: &str) -> Option<Vec<u8>> {
    let parts = faces::parts(face)?;
    let mut out = b"HPGF\x01\0\0\0".to_vec();
    for (input, name) in PADS.into_iter().enumerate() {
        if let Some(part) = parts.get(name) {
            let (x, y, r) = guide_at(part);
            for value in [x, y, r] {
                out.extend((value as f32).to_le_bytes());
            }
            let from = if input >= PADDLE { 2 } else { u8::from(r == 0.0) };
            out.extend([1, from, 0, 0]);
        } else {
            out.extend([0; 16]);
        }
    }
    let boxes = parts.boxes.iter().take(8).copied();
    out.extend((boxes.len() as u32).to_le_bytes());
    for (x0, y0, x1, y1) in boxes {
        let (x0, y0, _) = guide_at((x0, y0, 0.0));
        let (x1, y1, _) = guide_at((x1, y1, 0.0));
        for value in [x0, y0, x1, y1] {
            out.extend((value as f32).to_le_bytes());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let mut records = vec![("RootPane", 0), (BASE, 0)];
        for (group, alignment, children) in [
            (GROUPS[0], "AlignAB", &ROWS[..4]),
            (GROUPS[1], "AlignCross", &ROWS[12..16]),
            (GROUPS[2], "AlignStick", &[ROWS[5], ROWS[17]][..]),
        ] {
            let parent = records.len();
            records.push((group, 1));
            records.push((alignment, parent));
            let align = parent + 1;
            for &name in children {
                let row = records.len();
                records.push((name, align));
                if name == ROWS[0] {
                    records.push(("A_Text_Child", row));
                }
            }
        }
        for name in ROWS.into_iter().chain(STRIPS) {
            if !records.iter().any(|(n, _)| *n == name) {
                records.push((name, 1));
            }
        }
        let mut b = vec![0; 0x2800];
        b[..4].copy_from_slice(b"BFFH");
        let names = 0x180;
        let offsets = 0x500;
        let mut string = 0x2200;
        let put64 = |b: &mut [u8], at: usize, value: usize| {
            b[at..at + 8].copy_from_slice(&(value as u64).to_le_bytes());
        };
        let put32 = |b: &mut [u8], at: usize, value: u32| {
            b[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        put64(&mut b, 0x118, names);
        put64(&mut b, 0x120, offsets);
        put32(&mut b, 0x130, records.len() as u32);
        b[string + 1..string + 1 + PAGE.len()].copy_from_slice(PAGE.as_bytes());
        string += 2 + PAGE.len();
        for (i, (name, parent)) in records.iter().enumerate() {
            let at = 0x900 + i * RECORD;
            put64(&mut b, names + 8 * i, string);
            put64(&mut b, offsets + 8 * i, at);
            b[string..string + name.len()].copy_from_slice(name.as_bytes());
            string += name.len() + 1;
            let mut end = i + 1;
            for next in i + 1..records.len() {
                let mut ancestor = records[next].1;
                while ancestor > i {
                    ancestor = records[ancestor].1;
                }
                if ancestor != i {
                    break;
                }
                end = next + 1;
            }
            put32(&mut b, at + PARENT, *parent as u32);
            put32(&mut b, at + END, end as u32);
            put32(&mut b, at + X, 2.0f32.to_bits());
            put32(&mut b, at + HEIGHT, 20.0f32.to_bits());
            b[at + FLAGS] = 1;
        }
        let rows = Panes::read(&b).unwrap();
        let a = rows.named(ROWS[0]).unwrap() as u16;
        b[0x2700..0x2707].copy_from_slice(b"OnOff_A");
        put64(&mut b, 0x2500, 0x2700);
        put64(&mut b, 0x2508, 0x2710);
        for (at, size) in [(0x2510, 8), (0x2520, 8), (0x2530, 1)] {
            put32(&mut b, at, 1);
            put32(&mut b, at + 4, size);
        }
        put64(&mut b, 0x2710, 0x2720);
        put64(&mut b, 0x2720, 0x2730);
        let code = ((0xc00 | ((a >> 4) << 5) | (a & 15)) << 3 | 7).to_le_bytes();
        b[0x2730..0x2734].copy_from_slice(&[0x7f, code[0], code[1], 2]);
        b
    }

    #[test]
    fn page_assets_keep_the_existing_pane_identity_and_children() {
        let layout = fixture();
        let mut archive = vec![0xaa; 19];
        archive.extend(&layout);
        archive.extend(&layout);
        let guide = guide(&archive).unwrap();
        assert_eq!(guide.copies.len(), 2);
        let panes = Panes::read(&layout).unwrap();
        let a = panes.named(ROWS[0]).unwrap();
        let child = panes.named("A_Text_Child").unwrap();
        let base = panes.named(BASE).unwrap();
        let record = panes.offsets[a];
        let second = guide.copies[1].start as usize;
        assert_eq!(guide.copies[0].rows[0].record as usize, 19 + record);
        assert_eq!(guide.copies[1].rows[0].record as usize, second + record);
        assert!(guide.copies[0].rows[0].stated);
        assert!(!guide.copies[0].rows[1].stated);
        for (at, bytes) in &guide.flatten {
            archive[*at..*at + bytes.len()].copy_from_slice(bytes);
        }
        let flat = &archive[19..second];
        assert_eq!(layout_panes(flat), layout_panes(&layout));
        assert_eq!(u32_at(flat, record + PARENT), Some(base as u32));
        assert_eq!(u32_at(flat, panes.offsets[child] + PARENT), Some(a as u32));
        assert_eq!(panes.xy(flat, a), Some((6.0, 37.5)));
        let mut bad = layout;
        bad[record + HEIGHT..record + HEIGHT + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(super::guide(&bad).is_none());
    }

    #[test]
    fn descriptors_cover_whole_bc4_regions_and_use_current_deck_parts() {
        let textures: HashMap<_, _> = HAND_GUIDES
            .iter()
            .enumerate()
            .map(|(i, &name)| {
                (
                    name.to_owned(),
                    Texture { format: 0x1d01, width: 1555, height: 1511, gobs: 1, data: 0x100 + 0x130000 * i },
                )
            })
            .collect();
        let descriptors = GuideTextures::read(&textures, 0x600000).unwrap();
        assert_eq!(descriptors.ranges().next(), Some((0x100, 48 * 512 * 49)));
        let data = guide(&fixture()).unwrap().bin(&descriptors);
        assert_eq!(&data[..8], b"HPGD\x04\0\0\0");
        assert_eq!(u32_at(&data, 68), Some(1));
        assert_eq!(u32_at(&data, 72), Some(0));
        assert!(GuideTextures::read(&textures, 0x130000).is_none());
        let deck = face_bin("steamdeck").unwrap();
        assert_eq!(&deck[..8], b"HPGF\x01\0\0\0");
        let stick = 8 + 16 * faces::pad("lstick");
        assert_eq!(f32_at(&deck, stick), Some((287.0 * 1.1136 + 131.3) as f32));
        assert_eq!(u32_at(&deck, 8 + 21 * 16), Some(4));
        assert!(face_bin("keyboard").is_none());
    }
}
