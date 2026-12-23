//! The mods' ExeFS patches: IPS, IPS32 and IPSwitch (`.pchtxt`) files for the game's main, applied when the game is
//! built.
//!
//! Longshot compiles the game's code ahead of time, so a patch to its instructions cannot be applied when the game
//! runs: the build reads the patch files, including those of mods that are off when it plans the restart switches.
//! The image ([`apply`]) writes the patches it takes into
//! main before it relocates it, as emulators and Atmosphere apply a patch file before the dynamic linker runs. The code
//! is then translated from the patched instructions, and the image holds the patched data. The game lists what was
//! applied in the Insert menu's Mods tab (the game's loader, api::loader::exefs, reads `exefs_patches.txt`: [`list_text`]).
//!
//! The mods are the profile's code mods, manifest mods and mods in the emulators' layout alike: the Mod API's layer
//! finds them, with their order and switches, and hands [`collect`] their folders; a mod's patch files are its
//! `exefs/*.ips` and `*.pchtxt`. A patch set in `atmosphere/exefs_patches/<name>/` has no `exefs/` and is not read here:
//! `Longshot.exe mod import` copies its files into a manifest mod's `exefs/`. Where two files
//! write different bytes at one place, the later file wins every byte, including a byte it restores to the game's.
//! The build log and the files' Mods tab notes name the place and the writers. Such mods switch at the next build.
//! A file is for the game when its build id is main's: an IPS
//! file's name, a pchtxt's `@nsobid` (trailing zeros may be left out). IPS offsets count the NSO header (0x100 bytes)
//! before main's image; a pchtxt offset adds its `@flag offset_shift` first; a pchtxt line applies between `@enabled`
//! and `@disabled`, and `@stop` ends the file.
//!
//! A file is unsupported as a whole when a write falls outside main or into the dynamic linker's tables or a function
//! pointer it binds. Bytes into a word the dynamic linker fills with an explicit addend change nothing (the relocation
//! writes over them, as on the console). A write into the padding after the code (a code cave) makes that padding
//! code. A file that would stop one of the game's hook sites resolving is refused, naming the site (build-driver's
//! `clashes::refuse`).
//!
//! A patch can call a hook with BL and use B to resume at the instruction after that call. Following the B in the
//! lifted hook would run the caller's continuation twice. After collecting the final writes and planning the switches,
//! the builder makes the B a RET in each file that writes it when the routine is patch code entered only by that call,
//! including with other files off or refused. The build log and the file's note say when a branch was made a return or
//! why it stays.
//!
//! The formats' parse follows valentderah/totk-pc-recomp's tools/exefs_patches.py (MIT, Copyright (c) 2026 Valiantsin
//! Dzerakh), through Longshot's earlier Python builder.

use crate::nso::{Nso, RelocKind};
use build_base::{Error, IoContext, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The bytes before main's image an IPS offset counts.
pub const NSO_HEADER: i64 = 0x100;

/// FNV-1a, 32 bits: a patch file's fingerprint in the list.
pub fn fnv32(data: &[u8]) -> u32 {
    data.iter().fold(0x811C_9DC5u32, |h, &b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

// ---- the mods

/// A mod whose patch files the build reads: its name (in the list the game reads, `exefs_patches.txt`), its folder,
/// and whether it is on. The Mod API's layer makes them, from a profile's manifest mods.
pub type Mod = (String, PathBuf, bool);

/// The plain files directly in a mod's `exefs/`, by their names as written: what the code a player accepts is read
/// from (`code_mods::code_files`), so the build takes nothing the acceptance did not hash (a link, an `exefs/` that is
/// one, a name that is not UTF-8, a module's name in other case).
pub fn exefs_files(mod_path: &Path) -> Vec<String> {
    let m = code_mods::InTree { tree: &code_mods::Fs, dir: mod_path };
    if code_mods::ModRead::kind(&m, "exefs") != Some(code_mods::Kind::Dir) {
        return Vec::new();
    }
    code_mods::ModRead::list(&m, "exefs")
        .into_iter()
        .filter(|(_, k)| *k == code_mods::Kind::File)
        .map(|(n, _)| n)
        .collect()
}

/// The `.ips` and `.pchtxt` files of a mod's exefs folder, by name.
pub fn patch_files(mod_path: &Path) -> Vec<String> {
    let mut names: Vec<String> = exefs_files(mod_path).into_iter().filter(|n| code_mods::patch_name(n)).collect();
    names.sort();
    names
}

// ---- the formats: offset in main's image -> byte

/// Writes: offset in main's image (may be negative or past it: refused later) to byte.
pub type Writes = BTreeMap<i64, u8>;

/// Whether `name` (hex, any case, trailing zeros left out or not) is main's build id.
pub fn same_build(name: &str, build_id: &str) -> bool {
    let n = name.trim().to_lowercase();
    !n.is_empty() && n.len() <= 64 && n.bytes().all(|c| c.is_ascii_hexdigit()) && {
        let pad = |s: &str| format!("{s:0<64}");
        pad(&n) == pad(&build_id.to_lowercase())
    }
}

/// The largest patch file read (an IPS or pchtxt of a mod is a few KB): a larger one is not a patch of main's.
pub const MAX_PATCH_FILE: u64 = 4 << 20;
/// The most bytes one file may write, runs and repeats counted (an IPS run of 64 KB is 3 bytes of the file).
pub const MAX_WRITTEN: usize = 1 << 20;

/// A file's writes, each inside main's image of `size` bytes: the first outside it, or past [`MAX_WRITTEN`], stops the
/// file (an offset or a run nothing in main could mean: a damaged or hostile file, not a patch).
struct Bounded {
    writes: Writes,
    size: u64,
    written: usize,
}

impl Bounded {
    fn new(size: u64) -> Bounded {
        Bounded { writes: Writes::new(), size, written: 0 }
    }

    fn put(&mut self, at: i64, bytes: &[u8]) -> std::result::Result<(), String> {
        let end = at.checked_add(bytes.len() as i64);
        if at < 0 || end.is_none_or(|e| e as u64 > self.size) {
            return Err(format!("a write at {at:#x} is outside main ({:#x} bytes)", self.size));
        }
        self.written += bytes.len();
        if self.written > MAX_WRITTEN {
            return Err(format!("it writes more than {} MB", MAX_WRITTEN >> 20));
        }
        for (i, &b) in bytes.iter().enumerate() {
            self.writes.insert(at + i as i64, b);
        }
        Ok(())
    }
}

/// IPS (`PATCH` ... `EOF`, 3-byte offsets) or IPS32 (`IPS32` ... `EEOF`, 4-byte offsets), writing main's image of
/// `size` bytes.
pub fn parse_ips(data: &[u8], size: u64) -> std::result::Result<Writes, String> {
    let (width, end): (usize, &[u8]) = match data.get(..5) {
        Some(b"PATCH") => (3, b"EOF"),
        Some(b"IPS32") => (4, b"EEOF"),
        _ => return Err("not an IPS or IPS32 file".into()),
    };
    let be = |b: &[u8]| b.iter().fold(0u64, |v, &x| v << 8 | u64::from(x));
    let mut writes = Bounded::new(size);
    let mut at = 5;
    loop {
        // (the end marker, and at most a 3-byte truncation record after it)
        if data.get(at..at + end.len()) == Some(end) && at + end.len() + 3 >= data.len() {
            return Ok(writes.writes);
        }
        let cut = || "the IPS file is cut short".to_string();
        let off = be(data.get(at..at + width).ok_or_else(cut)?) as i64;
        let size = be(data.get(at + width..at + width + 2).ok_or_else(cut)?) as usize;
        at += width + 2;
        let body: Vec<u8> = if size > 0 {
            let b = data.get(at..at + size).ok_or_else(cut)?.to_vec();
            at += size;
            b
        } else {
            // (a run: 2-byte length, 1 byte)
            let run = be(data.get(at..at + 2).ok_or_else(cut)?) as usize;
            let b = *data.get(at + 2).ok_or_else(cut)?;
            at += 3;
            vec![b; run]
        };
        writes.put(off - NSO_HEADER, &body)?;
    }
}

/// Python's `int(text, 0)`: decimal, or 0x/0o/0b with digits; underscores between digits.
fn int0(text: &str) -> Option<i64> {
    let (neg, t) = match text.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let lower = t.to_lowercase();
    let (radix, digits) = match lower.get(..2) {
        Some("0x") => (16, &lower[2..]),
        Some("0o") => (8, &lower[2..]),
        Some("0b") => (2, &lower[2..]),
        _ => (10, lower.as_str()),
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    if radix == 10 && digits.len() > 1 && digits.starts_with('0') && !digits.trim_start_matches(['0', '_']).is_empty() {
        return None;
    }
    let v = i64::from_str_radix(&digits.replace('_', ""), radix).ok()?;
    Some(if neg { -v } else { v })
}

/// A pchtxt value's bytes: hex digits in byte order, or a quoted string with C escapes.
pub fn pchtxt_value(token: &str) -> std::result::Result<Vec<u8>, String> {
    if let Some(rest) = token.strip_prefix('"') {
        let body = rest
            .strip_suffix('"')
            .filter(|_| token.len() >= 2)
            .ok_or_else(|| format!("a string without its closing quote: {token}"))?;
        let mut out = Vec::new();
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\\' {
                let mut b = [0u8; 4];
                // (Python's unicode_escape reads the UTF-8 bytes as Latin-1: a letter past ASCII is its UTF-8 bytes)
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
                continue;
            }
            let Some(e) = chars.next() else { return Err("a string ending in a backslash".into()) };
            match e {
                'n' => out.push(b'\n'),
                't' => out.push(b'\t'),
                'r' => out.push(b'\r'),
                '0'..='7' => {
                    let mut v = e.to_digit(8).unwrap_or(0);
                    for _ in 0..2 {
                        match chars.peek().and_then(|c| c.to_digit(8)) {
                            Some(d) => {
                                v = v * 8 + d;
                                chars.next();
                            }
                            None => break,
                        }
                    }
                    out.push(u8::try_from(v).map_err(|_| "an octal escape past 255".to_string())?);
                }
                'x' => {
                    let h: String = chars.by_ref().take(2).collect();
                    out.push(u8::from_str_radix(&h, 16).map_err(|_| format!("a bad \\x escape in {token}"))?);
                }
                'a' => out.push(7),
                'b' => out.push(8),
                'f' => out.push(12),
                'v' => out.push(11),
                '\\' | '\'' | '"' => out.push(e as u8),
                '\n' => {}
                other => {
                    out.push(b'\\');
                    let mut b = [0u8; 4];
                    out.extend_from_slice(other.encode_utf8(&mut b).as_bytes());
                }
            }
        }
        return Ok(out);
    }
    if !token.len().is_multiple_of(2) || token.is_empty() || !token.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("not a hex value: {token}"));
    }
    Ok((0..token.len()).step_by(2).map(|i| u8::from_str_radix(&token[i..i + 2], 16).unwrap_or(0)).collect())
}

/// An IPSwitch file's build id (if it names one) and writes, into main's image of `size` bytes.
pub fn parse_pchtxt(text: &str, size: u64) -> std::result::Result<(Option<String>, Writes), String> {
    let (mut bid, mut shift, mut enabled, mut writes) = (None, 0i64, false, Bounded::new(size));
    for raw in text.lines() {
        let line = raw.split("//").next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("@stop") {
            break;
        }
        if let Some(b) = line.strip_prefix("@nsobid-") {
            bid = Some(b.trim().to_string());
        } else if line.starts_with("@enabled") {
            enabled = true;
        } else if line.starts_with("@disabled") {
            enabled = false;
        } else if line.starts_with("@flag") {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() >= 3 && f[1] == "offset_shift" {
                shift = int0(f[2]).ok_or_else(|| format!("a bad offset_shift: {}", f[2]))?;
            }
        } else if line.starts_with('@') || !enabled {
            continue;
        } else {
            // ([0-9A-Fa-f]+)\s+(".*"|\S+), the whole line: else a title in brackets or a line of text
            let hex_end = line.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(line.len());
            let rest = &line[hex_end..];
            let value = rest.trim_start();
            if hex_end == 0 || rest.len() == value.len() || value.is_empty() {
                continue;
            }
            let is_value = (value.starts_with('"') && value.len() >= 2 && value.ends_with('"'))
                || !value.contains(char::is_whitespace);
            if !is_value {
                continue;
            }
            let off = i64::from_str_radix(&line[..hex_end], 16)
                .ok()
                .and_then(|o| o.checked_add(shift)?.checked_sub(NSO_HEADER))
                .ok_or_else(|| format!("an offset past any module: {line}"))?;
            writes.put(off, &pchtxt_value(value)?)?;
        }
    }
    Ok((bid, writes.writes))
}

// ---- what a write meets in main

/// A patch file's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// It writes main's code (or both code and data).
    Code,
    /// It writes main's data only.
    Data,
    /// Every byte it writes is main's already, or is relocated over.
    Empty,
    /// For another version of the game.
    Other,
    /// Not supported as a whole (the note says why).
    Unsupported,
    /// It would stop a hook site (the note names it).
    Refused,
    /// Its mod is off.
    Off,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Code => "code",
            Kind::Data => "data",
            Kind::Empty => "empty",
            Kind::Other => "other",
            Kind::Unsupported => "unsupported",
            Kind::Refused => "refused",
            Kind::Off => "off",
        }
    }

    /// Whether its writes are applied.
    pub fn applies(self) -> bool {
        matches!(self, Kind::Code | Kind::Data)
    }
}

/// main as the patches meet it: its image as loaded (before relocation), the dynamic linker's tables and the words it
/// binds.
pub struct Main<'a> {
    nso: &'a Nso,
    code_end: u64,
    tables: Vec<(u64, u64)>,
    bound: BTreeMap<u64, RelocKind>,
}

impl<'a> Main<'a> {
    /// main's tables, from its module.
    ///
    /// # Errors
    ///
    /// A dynamic table whose extent overflows or lies outside main's image: a damaged dynamic section, said,
    /// rather than added up (the extent is what a patch may not write into, so it is not read loosely).
    pub fn new(nso: &'a Nso) -> Result<Main<'a>> {
        let d = |t| nso.dyn_value(t);
        let mut tables = Vec::new();
        let rel =
            u32::from_le_bytes(nso.image[nso.mod0 as usize + 4..nso.mod0 as usize + 8].try_into().unwrap_or_default())
                as i32;
        let start = nso.mod0.wrapping_add_signed(i64::from(rel));
        let mut end = start;
        while nso.image.get(end as usize..end as usize + 8).is_some_and(|b| b != [0; 8]) {
            end += 16;
        }
        tables.push((start, end + 16));
        use crate::nso::{
            DT_JMPREL, DT_PLTRELSZ, DT_RELA, DT_RELASZ, DT_RELR, DT_RELRSZ, DT_STRSZ, DT_STRTAB, DT_SYMTAB,
        };
        let mut table = |start: u64, size: u64, what: &str| -> Result<()> {
            let end = start.checked_add(size).filter(|&end| end <= nso.image.len() as u64).ok_or_else(|| {
                Error::format(
                    &nso.name,
                    format!("the {what} table {start:#x} for {size:#x} bytes is outside the module"),
                )
            })?;
            tables.push((start, end));
            Ok(())
        };
        for ((s, n), what) in
            [((DT_RELA, DT_RELASZ), "RELA"), ((DT_JMPREL, DT_PLTRELSZ), "JMPREL"), ((DT_RELR, DT_RELRSZ), "RELR")]
        {
            if d(s) != 0 && d(n) != 0 {
                table(d(s), d(n), what)?;
            }
        }
        if d(DT_SYMTAB) != 0 && d(DT_STRTAB) > d(DT_SYMTAB) {
            table(d(DT_SYMTAB), d(DT_STRTAB) - d(DT_SYMTAB), "symbols")?;
        }
        if d(DT_STRTAB) != 0 && d(DT_STRSZ) != 0 {
            table(d(DT_STRTAB), d(DT_STRSZ), "strings")?;
        }
        Ok(Main {
            nso,
            code_end: nso.segments[1].offset,
            tables,
            bound: nso.relocs.iter().map(|r| (r.offset, r.kind)).collect(),
        })
    }

    /// One file's kind, note and writes. A code file also keeps complete instructions it supplied unchanged, so the
    /// return pass can distinguish an instruction in the patch from a gap that runs the game's own code.
    pub fn classify(&self, writes: &Writes) -> (Kind, String, Writes) {
        self.classify_with(writes, |_, _| {})
    }

    fn classify_with(&self, writes: &Writes, mut written: impl FnMut(u64, u8)) -> (Kind, String, Writes) {
        let size = self.nso.image.len() as i64;
        let mut keep = Writes::new();
        let mut relocated = 0;
        for (&off, &b) in writes {
            if !(0..size).contains(&off) {
                return (
                    Kind::Unsupported,
                    format!("it writes outside the game's code module at main+{off:X}"),
                    Writes::new(),
                );
            }
            let o = off as u64;
            if self.tables.iter().any(|&(a, e)| a <= o && o < e) {
                return (
                    Kind::Unsupported,
                    format!("it writes the dynamic linker's tables at main+{o:X}"),
                    Writes::new(),
                );
            }
            let word = (o.saturating_sub(7)..=o).find(|w| self.bound.contains_key(w));
            if let Some(w) = word {
                if self.bound[&w] == RelocKind::JumpSlot {
                    return (
                        Kind::Unsupported,
                        format!("it writes a function pointer the dynamic linker binds at main+{w:X}"),
                        Writes::new(),
                    );
                }
                // (a word the linker relocates: left out. With an explicit addend the linker writes over it, as on the
                // console; a DT_RELR word's addend was read from the module before the patch, and the image relocates
                // from that)
                relocated += usize::from(self.nso.image[o as usize] != b);
                continue;
            }
            written(o, b);
            if self.nso.image[o as usize] != b {
                keep.insert(off, b);
            }
        }
        let note = if relocated > 0 {
            format!(
                "{relocated} byte{} in words the dynamic linker relocates left out",
                if relocated == 1 { "" } else { "s" }
            )
        } else {
            String::new()
        };
        if keep.is_empty() {
            return (Kind::Empty, note, keep);
        }
        let kind = if keep.keys().any(|&o| (o as u64) < self.code_end) { Kind::Code } else { Kind::Data };
        if kind == Kind::Code {
            for &at in writes.range(..self.code_end as i64).map(|(o, _)| o).filter(|&&o| o % 4 == 0) {
                let pc = at as u64;
                if pc < self.nso.segments[0].offset
                    || pc + 4 > self.code_end
                    || keep.range(at..at + 4).next().is_some()
                    || self.bound.range(pc.saturating_sub(7)..pc + 4).next().is_some()
                {
                    continue;
                }
                let bytes = &self.nso.image[pc as usize..pc as usize + 4];
                if (at..at + 4).zip(bytes).all(|(o, b)| writes.get(&o) == Some(b)) {
                    keep.extend((at..at + 4).zip(bytes.iter().copied()));
                }
            }
        }
        (kind, note, keep)
    }

    /// One patch file (its name, its bytes): (kind, note, writes).
    pub fn classify_file(&self, name: &str, raw: &[u8]) -> (Kind, String, Writes) {
        self.read_file(name, raw, |_, _| {})
    }

    fn read_file(&self, name: &str, raw: &[u8], written: impl FnMut(u64, u8)) -> (Kind, String, Writes) {
        let parsed = if name.to_lowercase().ends_with(".ips") {
            let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if !same_build(&stem, &self.nso.build_id) {
                return (Kind::Other, String::new(), Writes::new());
            }
            parse_ips(raw, self.nso.image.len() as u64)
        } else {
            let text = String::from_utf8_lossy(raw);
            match parse_pchtxt(text.strip_prefix('\u{feff}').unwrap_or(&text), self.nso.image.len() as u64) {
                Ok((Some(bid), w)) if same_build(&bid, &self.nso.build_id) => Ok(w),
                Ok(_) => return (Kind::Other, String::new(), Writes::new()),
                Err(e) => Err(e),
            }
        };
        match parsed {
            Ok(w) => self.classify_with(&w, written),
            Err(e) => (Kind::Unsupported, e, Writes::new()),
        }
    }
}

/// One patch file, as the lift and the list see it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchFile {
    /// Its mod's name.
    #[serde(rename = "mod")]
    pub mod_name: String,
    /// The file's name in the mod's exefs folder.
    pub file: String,
    /// FNV-1a of its bytes, 8 hex digits.
    pub hash: String,
    /// What it is.
    pub kind: Kind,
    /// Where files disagree, or why a file or some of its writes were left out.
    pub note: String,
    /// Whether its mod is on.
    pub on: bool,
    /// Its writes, (offset in main's image, byte), by offset.
    pub writes: Vec<(u64, u8)>,
    /// Its mod's switch, when the build takes it behind one ([`crate::switches`]): applied whether its mod
    /// is on or off, the game setting its bytes at its start.
    #[serde(default)]
    pub switch: Option<u8>,
}

impl PatchFile {
    /// Whether the image takes its writes: code or data of a mod that is on, or of a switch ([`crate::switches`]).
    pub fn takes(&self) -> bool {
        self.kind.applies() && (self.on || self.switch.is_some())
    }
}

/// Every byte patch files write, those the game already has there too: its offset in main, the file's index, the byte;
/// in the files' order. Empty where only one file is read: there is nothing to compare.
pub type Written = [(u64, usize, u8)];

/// The patch files of `mods` in list order. The read stage refuses files that stop hook sites (`refuse`, with what each
/// file writes) before the remaining files are compared and their switches planned. Every line said goes to `log`.
pub fn collect(
    main: &Nso,
    mods: &[Mod],
    refuse: impl FnOnce(&mut [PatchFile], &Written) -> Result<()>,
    log: &mut dyn FnMut(String),
) -> Result<Vec<PatchFile>> {
    let files: Vec<(String, PathBuf, bool, String)> = mods
        .iter()
        .flat_map(|(n, p, on)| patch_files(p).into_iter().map(move |f| (n.clone(), p.clone(), *on, f)))
        .collect();
    if files.is_empty() {
        // (a mod may have a code module and no patch file)
        if !mods.is_empty() {
            refuse(&mut [], &[])?;
        }
        return Ok(Vec::new());
    }
    let m = Main::new(main)?;
    let mut out = Vec::new();
    let mut written = Vec::new();
    let compare = files.len() > 1;
    for (name, path, on, f) in files {
        let p = path.join("exefs").join(&f);
        let len = std::fs::metadata(&p).at(&p)?.len();
        let raw = if len > MAX_PATCH_FILE { Vec::new() } else { std::fs::read(&p).at(&p)? };
        // (an off mod's files are read too: one may be switched at the game's start, crate::switches)
        let (kind, note, writes) = if len > MAX_PATCH_FILE {
            (Kind::Unsupported, format!("{} MB: larger than any patch file", len >> 20), Writes::new())
        } else {
            m.read_file(&f, &raw, |off, byte| {
                if compare {
                    written.push((off, out.len(), byte));
                }
            })
        };
        out.push(PatchFile {
            mod_name: name,
            file: f,
            hash: format!("{:08x}", fnv32(&raw)),
            kind,
            note,
            on,
            writes: writes.into_iter().map(|(o, b)| (o as u64, b)).collect(),
            switch: None,
        });
    }
    refuse(&mut out, &written)?;
    let diagnostics: Vec<_> = out.iter().map(|f| f.note.clone()).collect();
    let fixed = overlaps(&m, &mut out, written, log);
    crate::switches::plan(main, &mut out, &crate::modules::mods_with_modules(mods), &fixed);
    // (the return pass reads the final writes: after the overlaps put the lower files' bytes back, which can make a file
    // code, and after the switches are planned, so it sees only the files the build takes, a mod off that is no switch
    // left out; its RETs are among the bytes the switch table lists, which is made from these writes)
    crate::returns::make_returns(main, &mut out, log)?;
    for (f, note) in out.iter().zip(diagnostics) {
        let shown = if !note.is_empty() && f.kind != Kind::Off {
            format!(" ({note})")
        } else if !f.writes.is_empty() {
            format!(" ({} bytes)", f.writes.len())
        } else {
            String::new()
        };
        let kind = if f.on { f.kind.word() } else { "off" };
        log(format!("exefs: {kind:<11} {}/exefs/{}{shown}", f.mod_name, f.file));
    }
    Ok(out)
}

/// Places where the same files write differently, in address order. Count only differing bytes, even when the
/// range includes up to three shared, equal bytes within an instruction.
#[derive(Default)]
struct Places {
    bytes: usize,
    ranges: Vec<(u64, u64)>,
}

impl Places {
    fn add(&mut self, off: u64, shared_from: u64) {
        self.bytes += 1;
        if let Some((_, end)) = self.ranges.last_mut()
            && *end >= shared_from
            && off - *end <= 4
        {
            *end = off;
        } else {
            self.ranges.push((off, off));
        }
    }

    fn describe(&self, limit: usize) -> String {
        let mut text = self
            .ranges
            .iter()
            .take(limit)
            .map(
                |(first, last)| {
                    if first == last { format!("main+{first:X}") } else { format!("main+{first:X}-{last:X}") }
                },
            )
            .collect::<Vec<_>>()
            .join(", ");
        if self.ranges.len() > limit {
            let more = self.ranges.len() - limit;
            text.push_str(&format!(" and {more} more place{}", if more == 1 { "" } else { "s" }));
        }
        text
    }
}

/// The most overlaps one file's note names; it counts the others, and the build log names every one. The game reads
/// the patch list whole (up to 16 MiB), so a note stays short however many places files write differently.
const NOTE_OVERLAPS: usize = 3;

/// Compare the files as written, including bytes equal to main's. At a byte two mods write differently every writer
/// is fixed at build time, even one currently off, and only the files that are on supply that byte or appear in its
/// overlap note. A mod's own files are switched together, so a byte only they dispute fixes nothing: all of them take
/// part, on or off (a mod that is off and no switch takes none of its files anyway).
fn overlaps(
    main: &Main<'_>,
    files: &mut [PatchFile],
    mut written: Vec<(u64, usize, u8)>,
    log: &mut dyn FnMut(String),
) -> BTreeSet<String> {
    written.retain(|&(_, i, _)| files[i].kind.applies() || files[i].kind == Kind::Empty);
    written.sort_unstable();
    let mut fixed = vec![false; files.len()];
    let mut restored = vec![false; files.len()];
    let mut places = BTreeMap::<Vec<usize>, Places>::new();
    let mut active = Vec::new();
    let mut previous = Vec::new();
    let mut shared_from = 0;
    let mut next = 0;
    for writers in written.chunk_by(|a, b| a.0 == b.0).filter(|w| w.len() > 1) {
        let (off, first_file, first) = writers[0];
        let one_mod = writers.iter().all(|w| files[w.1].mod_name == files[first_file].mod_name);
        if !one_mod && writers.iter().any(|w| w.2 != first) {
            for &(_, i, _) in writers {
                fixed[i] = true;
            }
        }
        active.clear();
        let mut last = None;
        let mut differs = false;
        let game = main.nso.image[off as usize];
        let mut changed = false;
        for &(_, i, byte) in writers {
            let file = &mut files[i];
            if !file.on && !one_mod {
                continue;
            }
            active.push(i);
            differs |= last.is_some_and(|v| v != byte);
            last = Some(byte);
            // Every lower file that restores main's byte owns that write, including the final one of several
            // that agree. A file that otherwise changed only data can now write code too.
            if byte != game {
                changed = true;
            } else if changed {
                file.writes.push((off, byte));
                restored[i] = true;
                if off < main.code_end {
                    file.kind = Kind::Code;
                } else if file.kind == Kind::Empty {
                    file.kind = Kind::Data;
                }
            }
        }
        if off != next || active != previous {
            shared_from = off;
        }
        next = off + 1;
        if differs {
            if let Some(p) = places.get_mut(&active) {
                p.add(off, shared_from);
            } else {
                places.entry(active.clone()).or_default().add(off, shared_from);
            }
        }
        std::mem::swap(&mut previous, &mut active);
    }
    let mut notes = vec![String::new(); files.len()];
    let mut named = vec![0usize; files.len()];
    for (writers, p) in places {
        let names: Vec<_> = writers.iter().map(|&i| format!("{}/exefs/{}", files[i].mod_name, files[i].file)).collect();
        let (winner, others) = names.split_last().expect("a clash has at least two writers");
        let count = if p.bytes == 1 { "1 byte differs".into() } else { format!("{} bytes differ", p.bytes) };
        let summary = format!("{winner} wins by list order where {count}");
        log(format!("exefs: {summary} ({}). Also written by {}.", p.describe(usize::MAX), others.join(", ")));
        let mut peers = others[..others.len().min(3)].join(", ");
        if others.len() > 3 {
            peers.push_str(&format!(" and {} others", others.len() - 3));
        }
        let note = format!("Overlap: {summary} ({}). Also written by {peers}. ", p.describe(3));
        for i in writers {
            if named[i] < NOTE_OVERLAPS {
                notes[i].push_str(&note);
            }
            named[i] += 1;
        }
    }
    for (note, n) in notes.iter_mut().zip(named) {
        if n > NOTE_OVERLAPS {
            let more = n - NOTE_OVERLAPS;
            let s = if more == 1 { "" } else { "s" };
            note.push_str(&format!("Overlap: {more} more overlap{s} with other files, named in the build log. "));
        }
    }
    let mut mods = BTreeSet::new();
    for (((f, fixed), restored), mut note) in files.iter_mut().zip(fixed).zip(restored).zip(notes) {
        if fixed {
            mods.insert(f.mod_name.clone());
        }
        if restored {
            // (in offset order again, once: a byte put back can be one the file keeps already, as classify keeps a
            // whole instruction a code file supplies even where it equals the game's)
            f.writes.sort_unstable();
            f.writes.dedup();
        }
        if !note.is_empty() {
            note.push_str(&f.note);
            f.note = note.trim_end().to_owned();
        }
    }
    mods
}

/// `exefs_patches.txt` in the game folder: what the build applied, a line a file (api::loader::exefs's exefs_status).
pub fn list_text(files: &[PatchFile]) -> String {
    let mut lines = vec![
        "# The mods' ExeFS patch files this game was built with (longshot-builder): mod, file, FNV-1a of its bytes, kind, note"
            .to_string(),
    ];
    lines.extend(files.iter().filter(|f| f.on || f.switch.is_some()).map(|f| {
        // (a switched file's note says so: the game sets its bytes at each start, its mod on or off)
        let note = match f.switch {
            Some(n) if f.note.is_empty() => format!("switch {n}"),
            Some(n) => format!("switch {n}; {}", f.note),
            None => f.note.clone(),
        };
        format!("{}\t{}\t{}\t{}\t{}", f.mod_name, f.file, f.hash, f.kind.word(), note.replace(['\t', '\r', '\n'], " "))
    }));
    lines.join("\n") + "\n"
}

/// The applied files as the JSON the lift's key and the image read (the code and data files only: the rest change
/// nothing in the game).
pub fn to_json(files: &[PatchFile]) -> Vec<u8> {
    let applied: Vec<&PatchFile> = files.iter().filter(|f| f.takes()).collect();
    serde_json::to_vec(&applied).unwrap_or_default()
}

/// The files of [`to_json`]'s JSON.
pub fn from_json(bytes: &[u8]) -> Result<Vec<PatchFile>> {
    serde_json::from_slice(bytes).map_err(|e| Error::format("exefs patches", e.to_string()))
}

/// What [`apply`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Bytes written.
    pub bytes: usize,
    /// Files applied.
    pub files: usize,
    /// Where main's code ends now, when a code cave made the padding after it code.
    pub cave_end: Option<u64>,
}

/// The code and data files' writes into main's image, before it is relocated (the later file wins); the padding
/// after main's code that a cave was written into becomes code (its `.text` reaches the last word written).
pub fn apply(main: &mut Nso, files: &[PatchFile]) -> Result<Applied> {
    let (text_off, text_size) = (main.segments[0].offset, main.segments[0].size);
    let rodata = main.segments[1].offset;
    let mut done = Applied::default();
    let mut cave_end = 0u64;
    for f in files.iter().filter(|f| f.takes()) {
        for &(off, b) in &f.writes {
            // (parse_ips and parse_pchtxt keep every write inside main's image: one past it is the builder's bug)
            let slot = main.image.get_mut(off as usize).ok_or_else(|| {
                Error::format(format!("{}'s {}", f.mod_name, f.file), format!("a write at {off:#x}, past main's image"))
            })?;
            *slot = b;
            done.bytes += 1;
            if (text_off + text_size..rodata).contains(&off) {
                cave_end = cave_end.max((off + 4) & !3);
            }
        }
        done.files += 1;
    }
    if cave_end != 0 {
        main.segments[0].size = cave_end - text_off;
        done.cave_end = Some(cave_end);
    }
    Ok(done)
}

#[cfg(test)]
#[path = "returns_tests.rs"]
mod returns_tests;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn ips(records: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = b"PATCH".to_vec();
        for (off, body) in records {
            out.extend_from_slice(&off.to_be_bytes()[1..]);
            out.extend_from_slice(&(body.len() as u16).to_be_bytes());
            out.extend_from_slice(body);
        }
        out.extend_from_slice(b"EOF");
        out
    }

    #[test]
    fn ips_and_ips32() {
        let w = parse_ips(&ips(&[(0x140, &[1, 2])]), 0x1000).unwrap();
        assert_eq!(w.into_iter().collect::<Vec<_>>(), [(0x40, 1), (0x41, 2)]);
        let mut run = b"IPS32".to_vec();
        run.extend_from_slice(&[0, 0, 1, 0, 0, 0, 0, 3, 9]);
        run.extend_from_slice(b"EEOF");
        assert_eq!(parse_ips(&run, 0x1000).unwrap().len(), 3);
        assert!(parse_ips(b"PATCH\x00\x01", 0x1000).is_err());
        assert!(parse_ips(b"NOPE!", 0x1000).is_err());
    }

    type Fixture<'a> = (&'a str, &'a str, bool, Vec<u8>);

    fn patch_mods(test: &str, entries: &[Fixture<'_>]) -> (Nso, Vec<PatchFile>, Vec<String>) {
        let d = crate::nup::tests::scratch(test);
        let mut main = Nso::parse("main".into(), &crate::nso::tests::synthetic(0xe0, false)).unwrap();
        let mut mods: Vec<Mod> = Vec::new();
        for (name, file, on, bytes) in entries {
            let dir = d.join(name);
            std::fs::create_dir_all(dir.join("exefs")).unwrap();
            std::fs::write(dir.join("exefs").join(file), bytes).unwrap();
            if !mods.iter().any(|(m, _, _)| m == name) {
                mods.push((name.to_string(), dir, *on));
            }
        }
        let mut log = Vec::new();
        let refuse = |files: &mut [PatchFile], _: &Written| {
            // A stand-in for the read stage's hook-site check.
            for f in files.iter_mut().filter(|f| f.mod_name == "Guarded") {
                f.kind = Kind::Refused;
                f.note = "it would stop a hook".into();
            }
            Ok(())
        };
        let files = collect(&main, &mods, refuse, &mut |l| log.push(l)).unwrap();
        apply(&mut main, &files).unwrap();
        std::fs::remove_dir_all(d).unwrap();
        (main, files, log)
    }

    #[test]
    fn overlaps_name_both_files_in_either_order() {
        let a = ("Characters", "E0.ips", true, ips(&[(0x180, &[1; 128])]));
        let b = ("HUD", "E0.ips", true, ips(&[(0x184, &[2; 120])]));
        for entries in [[a.clone(), b.clone()], [b, a]] {
            let (main, files, log) = patch_mods("patch-order", &entries);
            let winner = entries[1].0;
            assert_eq!(main.image[0x83], 1);
            assert_eq!(main.image[0xfc], 1);
            assert!(main.image[0x84..0xfc].iter().all(|&b| b == if winner == "HUD" { 2 } else { 1 }));
            for (i, f) in files.iter().enumerate() {
                assert!(f.note.contains(entries[1 - i].0) && f.note.contains("main+84-FB"), "{}", f.note);
                let row = format!("{}\t{}\t{}\tcode\t{}", f.mod_name, f.file, f.hash, f.note);
                assert!(list_text(&files).lines().any(|l| l == row));
            }
            let expected = ["Characters/exefs/E0.ips", "HUD/exefs/E0.ips", "120", "main+84-FB"];
            assert!(log.iter().any(|l| expected.iter().all(|s| l.contains(s))));
        }
    }

    #[test]
    fn overlaps_restore_game_bytes_and_reclassify_the_lower_file() {
        let word = [0x1f, 0x20, 3, 0xd5];
        for data in [false, true] {
            let mut records = vec![(0x140, word.as_slice())];
            if data {
                records.push((0x431, &[7]));
            }
            let entries =
                [("A", "E0.ips", true, ips(&[(0x140, &[0, 0, 0x80, 0xd2])])), ("B", "E0.ips", true, ips(&records))];
            let (main, files, _) = patch_mods("patch-restore", &entries);
            assert_eq!(&main.image[0x40..0x44], &word);
            assert_eq!(files[1].kind, Kind::Code, "both Empty and Data can become Code");
        }
    }

    #[test]
    fn overlaps_a_restoring_file_above_the_hook_leaves_the_hook() {
        // (the order above reversed: the file that writes the game's word back is higher in the list, so the hook
        // below it wins every byte and the higher file puts nothing back)
        let word = [0x1f, 0x20, 3, 0xd5];
        let hook = [0, 0, 0x80, 0xd2];
        let entries =
            [("Restore", "E0.ips", true, ips(&[(0x140, &word)])), ("Hook", "E0.ips", true, ips(&[(0x140, &hook)]))];
        let (main, files, log) = patch_mods("patch-reverse", &entries);
        assert_eq!(&main.image[0x40..0x44], &hook);
        assert_eq!((files[0].kind, files[1].kind), (Kind::Empty, Kind::Code));
        assert!(files[0].writes.is_empty(), "{:?}", files[0].writes);
        assert!(files.iter().all(|f| f.switch.is_none()), "both switch at the next build");
        for f in &files {
            let named = "Overlap: Hook/exefs/E0.ips wins by list order where 4 bytes differ (main+40-43)";
            assert!(f.note.starts_with(named) && f.note.contains("Also written by Restore/exefs/E0.ips"), "{}", f.note);
        }
        assert!(log.iter().any(|l| l.contains("Hook/exefs/E0.ips wins") && l.contains("main+40-43")), "{log:?}");
    }

    #[test]
    fn overlaps_report_the_final_writer_for_three_files() {
        // A=B at 0x330, A=C at 0x331, and B and C both restore the game's byte at 0x332.
        let entries = [
            ("A", "E0.ips", true, ips(&[(0x430, &[1, 1, 1])])),
            ("B", "E0.ips", true, ips(&[(0x430, &[1, 2, 0])])),
            ("C", "E0.ips", true, ips(&[(0x430, &[2, 1, 0])])),
        ];
        let (main, files, _) = patch_mods("patch-three", &entries);
        assert_eq!(&main.image[0x330..0x333], &[2, 1, 0]);
        assert!(files[1..].iter().all(|f| f.writes.contains(&(0x332, 0))));
        for f in files {
            assert!(f.note.contains("C/exefs/E0.ips wins") && f.note.contains("main+330-332"), "{}", f.note);
            assert!(f.note.contains("A/exefs/E0.ips") && f.note.contains("B/exefs/E0.ips"));
        }
    }

    #[test]
    fn overlaps_group_shared_places_and_name_files_of_one_mod() {
        let a = ips(&[(0x180, &[1; 80])]);
        let b = ips(&[(0x180, &[2, 1, 2]), (0x190, &[2]), (0x1a0, &[2]), (0x1b0, &[2]), (0x1c0, &[2])]);
        let (_, files, log) = patch_mods("patch-places", &[("M", "E0.ips", true, a), ("M", "E000.ips", true, b)]);
        let note = &files[0].note;
        assert!(note.contains("6 bytes") && note.contains("E000.ips"), "{note}");
        assert!(note.contains("main+80-82, main+90, main+A0 and 2 more places"), "{note}");
        assert!(log.iter().any(|l| l.contains("main+B0") && l.contains("main+C0")));
    }

    #[test]
    fn overlaps_keep_each_files_note_short_however_many_places_differ() {
        // (eight mods, and at each of 128 bytes another set of them writing values of their own: 128 overlaps, a file in
        // 8 to 67 of them. The game reads the list whole, up to 16 MiB, so a note names a few and counts the others;
        // the log names every one)
        let sets: Vec<u32> = (0u32..256).filter(|s| s.count_ones() >= 2).take(128).collect();
        let names: Vec<String> = (0..8).map(|m| format!("M{m}")).collect();
        let values: Vec<[u8; 1]> = (1..=8).map(|v| [v]).collect();
        let entries: Vec<Fixture<'_>> = (0..8)
            .map(|m| {
                let records: Vec<(u32, &[u8])> = (0x180..)
                    .zip(&sets)
                    .filter(|(_, s)| (**s >> m) & 1 == 1)
                    .map(|(off, _)| (off, values[m].as_slice()))
                    .collect();
                (names[m].as_str(), "E0.ips", true, ips(&records))
            })
            .collect();
        let (_, files, log) = patch_mods("patch-many", &entries);
        assert_eq!(log.iter().filter(|l| l.contains(" wins by list order ")).count(), 128);
        for f in &files {
            assert_eq!(f.note.matches(" wins by list order ").count(), 3, "{}", f.note);
            assert!(f.note.contains(" more overlaps with other files, named in the build log"), "{}", f.note);
            assert!(f.note.len() < 1024, "{} bytes: {}", f.note.len(), f.note);
        }
        assert!(list_text(&files).len() < 8 * 1024);
    }

    #[test]
    fn overlaps_ignore_equal_relocated_and_invalid_writes() {
        let entries = [
            ("A", "E0.ips", true, ips(&[(0x430, &[1]), (0x400, &[3])])),
            ("B", "E0.ips", true, ips(&[(0x430, &[1]), (0x400, &[4])])),
            ("Other", "E1.ips", true, ips(&[(0x430, &[2])])),
            ("Bad", "E0.ips", true, ips(&[(0x430, &[2]), (0x300, &[1])])),
            ("Guarded", "E0.ips", true, ips(&[(0x430, &[2])])),
        ];
        let (_, files, log) = patch_mods("patch-skip", &entries);
        assert_eq!(log.len(), 5);
        assert!(files[..2].iter().all(|f| f.note.contains("relocates") && f.writes == [(0x330, 1)]));
        assert!(files[..2].iter().all(|f| f.switch.is_some()));
        assert_eq!((files[2].kind, files[3].kind), (Kind::Other, Kind::Unsupported));
        assert_eq!((files[4].kind, files[4].note.as_str()), (Kind::Refused, "it would stop a hook"));
    }

    #[test]
    fn overlaps_fix_conflicting_mods_at_build_time() {
        for (a, b, byte) in [(false, false, 0), (true, false, 1), (false, true, 0), (true, true, 0)] {
            let entries = [
                ("A", "E0.ips", a, ips(&[(0x430, &[1])])),
                ("B", "E0.ips", b, ips(&[(0x430, &[0])])),
                ("Free", "E0.ips", false, ips(&[(0x431, &[3])])),
            ];
            let (main, files, _) = patch_mods("patch-switch", &entries);
            assert_eq!(main.image[0x330], byte);
            assert!(files[..2].iter().all(|f| f.switch.is_none()));
            assert!(files[2].switch.is_some());
            for f in &files[..2] {
                assert_eq!(f.note.contains("main+330"), a && b);
            }
            if a && b {
                assert_eq!(files[1].kind, Kind::Data);
            }
        }
    }

    #[test]
    fn a_mods_own_files_that_disagree_keep_its_switch() {
        // (one mod's two files switch together: the lower one's byte, the game's own, is put back on or off)
        for on in [false, true] {
            let entries = [
                ("A", "E0.ips", on, ips(&[(0x430, &[1])])),
                ("A", "z.pchtxt", on, b"@nsobid-E0\n@enabled\n430 00\n".to_vec()),
            ];
            let (main, files, _) = patch_mods("patch-one-mod", &entries);
            assert_eq!(main.image[0x330], 0, "the lower file's byte, the game's own");
            assert!(files.iter().all(|f| f.switch.is_some()), "{files:?}");
            assert_eq!(files[1].kind, Kind::Data);
            assert_eq!(files[1].writes, [(0x330, 0)]);
            assert!(files[0].note.contains("main+330"));
        }
    }

    #[test]
    fn a_write_outside_main_or_a_bomb_of_runs_stops_the_file() {
        assert!(parse_ips(&ips(&[(0x100 + 0xfff, &[1, 2])]), 0x1000).is_err(), "one byte past main's end");
        assert!(parse_ips(&ips(&[(0x10, &[1])]), 0x1000).is_err(), "inside the NSO header, before main's image");
        // (runs of 64 KB, each 8 bytes of the file: 20 of them write 1.3 MB)
        let mut bomb = b"PATCH".to_vec();
        for i in 0..20u32 {
            bomb.extend_from_slice(&(0x100 + (i % 16) * 0x10000).to_be_bytes()[1..]);
            bomb.extend_from_slice(&[0, 0, 0xff, 0xff, 7]);
        }
        bomb.extend_from_slice(b"EOF");
        let e = parse_ips(&bomb, 1 << 22).unwrap_err();
        assert!(e.contains("more than"), "{e}");
        assert!(parse_pchtxt("@enabled\n7fffffffffffffff 00\n", 0x1000).is_err(), "an offset that overflows");
        assert!(parse_pchtxt("@flag offset_shift 0x7fffffffffffffff\n@enabled\n10 00\n", 0x1000).is_err());
        assert!(parse_pchtxt("@enabled\n10ff 0000\n", 0x1000).is_err(), "past main");
        assert!(parse_pchtxt("@enabled\n10fe 0000\n", 0x1000).is_ok(), "main's last two bytes");
    }

    #[test]
    fn pchtxt() {
        let text = "@nsobid-E0\n@flag offset_shift 0x100\n// a comment\n[a title]\n@enabled\n00000040 1F2003D5 // nop\n44 \"A\\n\"\n@disabled\n48 FF\n@enabled\n@stop\n4c FF\n";
        let (bid, w) = parse_pchtxt(text, 0x1000).unwrap();
        assert_eq!(bid.as_deref(), Some("E0"));
        assert_eq!(
            w.into_iter().collect::<Vec<_>>(),
            [(0x40, 0x1f), (0x41, 0x20), (0x42, 0x03), (0x43, 0xd5), (0x44, b'A'), (0x45, b'\n')]
        );
        assert!(pchtxt_value("ABC").is_err() && pchtxt_value("\"open").is_err());
        assert_eq!(int0("0x10"), Some(16));
        assert_eq!(int0("-8"), Some(-8));
        assert_eq!(int0("1_000"), Some(1000));
        assert_eq!(int0("08"), None);
    }

    #[test]
    fn builds_match_with_zeros_left_off() {
        assert!(same_build("E0F3", "e0f3000000"));
        assert!(!same_build("e0f4", "e0f3"));
        assert!(!same_build("", "e0f3") && !same_build("xyz", "e0f3"));
    }

    #[test]
    fn the_mods_given_are_read_in_their_order_an_off_one_left_out() {
        let d = crate::nup::tests::scratch("patches-mods");
        let n = Nso::parse("main".into(), &crate::nso::tests::synthetic(0xe0, false)).unwrap();
        for m in ["b", "a", "c"] {
            std::fs::create_dir_all(d.join(m).join("exefs")).unwrap();
            std::fs::write(d.join(m).join("exefs/E0.ips"), ips(&[(0x140, &[0])])).unwrap();
        }
        std::fs::write(d.join("a/exefs/notes.txt"), b"not a patch file").unwrap();
        let mods: Vec<Mod> =
            [("b", true), ("a", false), ("c", true)].map(|(m, on)| (format!("owner/{m}"), d.join(m), on)).to_vec();
        let mut said = Vec::new();
        let files = collect(&n, &mods, |_, _| Ok(()), &mut |l| said.push(l)).unwrap();
        // (an off mod's file is read and classified too, its on false: one may be switched at the game's start)
        let got: Vec<(&str, &str, Kind, bool)> =
            files.iter().map(|f| (f.mod_name.as_str(), f.file.as_str(), f.kind, f.on)).collect();
        assert_eq!(
            got,
            [
                ("owner/b", "E0.ips", Kind::Code, true),
                ("owner/a", "E0.ips", Kind::Code, false),
                ("owner/c", "E0.ips", Kind::Code, true),
            ]
        );
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(collect(&n, &[], |_, _| unreachable!(), &mut |_| unreachable!()).unwrap().is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn writes_are_classified_against_main() {
        let n = Nso::parse("main".into(), &crate::nso::tests::synthetic(0xe0, false)).unwrap();
        let m = Main::new(&n).unwrap();
        let w = |v: &[(i64, u8)]| v.iter().copied().collect::<Writes>();
        assert_eq!(m.classify(&w(&[(0x40, 0)])).0, Kind::Code);
        assert_eq!(m.classify(&w(&[(0x330, 7)])).0, Kind::Data);
        assert_eq!(m.classify(&w(&[(0x40, 0x1f)])).0, Kind::Empty, "the byte is main's already");
        assert_eq!(m.classify(&w(&[(-1, 0)])).0, Kind::Unsupported);
        assert_eq!(m.classify(&w(&[(0x200, 1)])).0, Kind::Unsupported, "the dynamic section");
        assert_eq!(m.classify(&w(&[(0x309, 1)])).0, Kind::Unsupported, "a bound function pointer");
        let (k, note, _) = m.classify(&w(&[(0x301, 9)]));
        assert_eq!((k, note.as_str()), (Kind::Empty, "1 byte in words the dynamic linker relocates left out"));
        assert_eq!(m.classify_file("E0.ips", &ips(&[(0x140, &[0])])).0, Kind::Code);
        assert_eq!(m.classify_file("E1.ips", &ips(&[(0x140, &[0])])).0, Kind::Other);
    }

    #[test]
    fn a_cave_after_the_code_becomes_code() {
        let mut n = Nso::parse("main".into(), &crate::nso::tests::synthetic(0xe0, false)).unwrap();
        // (.text is 0..0x100 and .rodata starts at 0x100 here: shrink .text to make padding)
        n.segments[0].size = 0xf0;
        let files = vec![PatchFile {
            mod_name: "m".into(),
            file: "E0.ips".into(),
            hash: "0".into(),
            kind: Kind::Code,
            note: String::new(),
            on: true,
            writes: vec![(0xf4, 0xaa)],
            switch: None,
        }];
        let done = apply(&mut n, &files).unwrap();
        assert_eq!(done, Applied { bytes: 1, files: 1, cave_end: Some(0xf8) });
        assert_eq!((n.image[0xf4], n.segments[0].size), (0xaa, 0xf8));
        assert_eq!(from_json(&to_json(&files)).unwrap(), files);
        assert!(list_text(&files).ends_with("m\tE0.ips\t0\tcode\t\n"));
    }
}
