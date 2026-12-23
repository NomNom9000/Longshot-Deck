//! The mods' code modules (`exefs/subsdk0` .. `subsdk9`, the Modding API spec's 8.5), built into the game: the port
//! of nx2/exefs_modules.py.
//!
//! A console or an emulator lays a mod's `exefs` folder over the game's, so a `subsdk` file in it is one more module:
//! loaded with the game's, relocated, its imports bound and its start routine called. Longshot translates code ahead
//! of time, so a module is taken when the game is built: the image builder places it **where the console's loader
//! does**, by its file name in the loader's order (rtld, main, subsdk0..9, sdk): after the game's modules up to that
//! name, before `sdk` (`image::build::layout`). A mod made for the console links its module there and its patch in main
//! branches to it by a fixed distance, so no other place works for it; the game's `sdk` moves up by the modules' room
//! (and is translated again). The image builder relocates and binds it as it does the game's, the lift translates it,
//! and the game calls its start routine in that order, as rtld does (its init in `gen/image.c`). A module reaches the game through what the build already has: a pointer the mod's patch file
//! reads, the game's functions called by address, the system calls the host has.
//!
//! A module is taken from a mod that is on, and for a manifest mod only under the permission `exefs` with its code
//! accepted (its modules are in its code's hash: `code_mods::code_files`). It is **left out**, with why, and never
//! stops the build, when the build cannot take it: it is not an NSO the loader reads, it is larger than any module,
//! its `.text` does not start and end on a 4-byte boundary, its segments are out of order or overlap, a relocation is
//! of a kind the image builder does not apply or points outside the module or names no symbol, its two headers
//! disagree about its size, or the code it runs makes a system call the host does not answer (the same bits in a
//! literal are not one). A system call that makes or maps code memory is one of those (exlaunch and the like), looked
//! for in every word: it writes branches into the game's code at its start-up, and translated code has no
//! instructions to write into. (Running that start-up once at build time in a confined processor emulator, and taking
//! the bytes it writes as a patch file's, is the spec's plan; it is deferred: game/DESIGN.md, "Deferred".) An import
//! (a name its symbol relocations bind) nothing placed before the module exports, a relative relocation past the
//! address space at the base the module would get, and the room the modules take ([`TOTAL_MAX`]) are decided once the
//! game's modules and the host's functions are known (`image::build::take_modules`); the list is updated then. The
//! game's own modules are untouched by any of this: one the image builder cannot place still stops the build.
//! A replacement `main`, `sdk` or `rtld` is never loaded: it would be the game's own code.
//!
//! What became of each is `exefs_modules.txt` in the game folder ([`list_text`]), which the game reads for the Mods
//! tab: "built in", "waits for a build" (a file the list does not have with these bytes), or "left out" with why; and
//! as it stops, for which module an address is in (host/mod_module.h).

use crate::nso::Nso;
use crate::patches::{self, fnv32};
use std::path::{Path, PathBuf};

/// The list's name, in the game folder.
pub const LIST: &str = "exefs_modules.txt";
/// The file names a mod's code module may have.
pub const NAMES: [&str; 10] =
    ["subsdk0", "subsdk1", "subsdk2", "subsdk3", "subsdk4", "subsdk5", "subsdk6", "subsdk7", "subsdk8", "subsdk9"];
/// The game's own modules, which a mod's file never replaces.
pub const REPLACED: [&str; 4] = ["main", "main.npdm", "sdk", "rtld"];
/// A module file's most bytes (a mod's module is a few hundred KB).
pub const FILE_MAX: u64 = 64 << 20;
/// All the modules one build takes, in bytes of their files: one that would pass it with those taken before it is left
/// out, in the list's order. A module left out for another reason takes none of it (`image::build::take_modules`
/// applies it, once the modules it cannot place are known).
pub const TOTAL_MAX: u64 = 128 << 20;
/// The system calls a module uses to write instructions while the game runs.
pub const CODE_WRITERS: [(u32, &str); 5] = [
    (0x4B, "CreateCodeMemory"),
    (0x4C, "ControlCodeMemory"),
    (0x73, "SetProcessMemoryPermission"),
    (0x74, "MapProcessMemory"),
    (0x77, "MapProcessCodeMemory"),
];
/// The system calls `host/hos_svc.c`'s `a64_svc` answers, in number order. A mod's module that uses any other is left
/// out: the game would stop at it. The tests read the C's `case` labels and compare them with this list, so the two
/// cannot drift.
pub const HOST_SVCS: [u32; 31] = [
    0x01, 0x02, 0x03, 0x06, 0x07, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x16, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F,
    0x21, 0x24, 0x25, 0x26, 0x27, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 0x34, 0x35,
];

/// One code module file of a mod, as the build found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleFile {
    /// Its mod's name (an emulator mod's folder, a manifest mod's id), as `exefs_patches.txt` names it.
    pub mod_name: String,
    /// The file's name in the mod's `exefs` folder.
    pub file: String,
    /// FNV-1a of its bytes, 8 hex digits.
    pub hash: String,
    /// Built into the game.
    pub built: bool,
    /// Its whole mod is left out with it, another mod's module needing its place (`image::fits::keep`): the game does
    /// not run the rest of the mod either.
    pub whole_mod: bool,
    /// Why not, when it is not.
    pub note: String,
    /// Where the image has it: its base and its size, in bytes (`image::build::take_modules`; `None` before that, and
    /// for one left out). The game names the mod by it when it stops in the module's code (`host/mod_module.h`).
    pub place: Option<(u64, u64)>,
    /// The file.
    pub path: PathBuf,
}

/// Why a module's bytes cannot be built in, or `None` when they can. An import nothing placed before it exports, a
/// relative relocation past the address space, and the modules' room ([`TOTAL_MAX`]) need the game's modules and the
/// base the module would get, so they are decided later (see the module docs) and the list is updated then.
pub fn refusal(name: &str, raw: &[u8]) -> Option<String> {
    let nso = match Nso::parse(name.into(), raw) {
        Ok(n) => n,
        Err(e) => return Some(format!("it is not a module the loader reads ({e})")),
    };
    if nso.image.len() as u64 > FILE_MAX {
        return Some(format!("{} MB: larger than any code module", nso.image.len() >> 20));
    }
    refusal_parsed(&nso)
}

/// Why a loaded module cannot be built in. The room it is given is `image::build::eden_size`: `.data`'s end plus the
/// header's bss, in pages.
fn refusal_parsed(nso: &Nso) -> Option<String> {
    use crate::nso::RelocKind;
    let [text, ro, data] = &nso.segments;
    if text.offset % 4 != 0 {
        return Some(format!("its .text starts at {:#x}, not on a 4-byte boundary", text.offset));
    }
    if text.size % 4 != 0 {
        return Some(format!("its .text is {} bytes, not a multiple of 4", text.size));
    }
    if !(text.offset <= ro.offset && ro.offset <= data.offset) {
        return Some(format!(
            "its segments are out of order (.text at {:#x}, .rodata at {:#x}, .data at {:#x})",
            text.offset, ro.offset, data.offset
        ));
    }
    for (a, b) in [(text, ro), (text, data), (ro, data)] {
        if segments_overlap(a, b) {
            return Some(format!(
                "its {} and {} overlap ({:#x}..{:#x} and {:#x}..{:#x})",
                a.name,
                b.name,
                a.offset,
                a.offset + a.size,
                b.offset,
                b.offset + b.size
            ));
        }
    }
    let slot = (data.offset + data.size + nso.bss_size).div_ceil(0x1000) * 0x1000;
    if nso.image.len() as u64 > slot {
        return Some(format!(
            "its two headers disagree about its size ({:#x} bytes loaded, {:#x} in the file's header)",
            nso.image.len(),
            slot
        ));
    }
    for r in &nso.relocs {
        if let RelocKind::Other(t) = r.kind {
            return Some(format!("it has a relocation of a kind the build does not apply ({t})"));
        }
    }
    for r in &nso.relocs {
        if r.offset.checked_add(8).is_none_or(|end| end > slot) {
            return Some(format!(
                "a relocation of it points outside the module (at +{:#x} of {:#x} bytes)",
                r.offset, slot
            ));
        }
    }
    for r in &nso.relocs {
        let symbol_reloc = matches!(r.kind, RelocKind::Abs64 | RelocKind::GlobDat | RelocKind::JumpSlot);
        if symbol_reloc && nso.symbol_of(r).is_none() {
            return Some(format!("a symbol relocation at {:#x} has no symbol", r.offset));
        }
    }
    let code = nso.image.get(text.offset as usize..(text.offset + text.size) as usize).unwrap_or_default();
    let words = code.as_chunks::<4>().0;
    let mut writers = Vec::new();
    let mut unknown = Vec::new();
    for (k, w) in words.iter().map(|b| u32::from_le_bytes(*b)).enumerate() {
        // (svc #imm: 0xd4000001 | imm16 << 5)
        if w & 0xFFE0_001F != 0xD400_0001 {
            continue;
        }
        let imm = (w >> 5) & 0xFFFF;
        if let Some((_, what)) = CODE_WRITERS.iter().find(|(n, _)| *n == imm) {
            writers.push((imm, *what));
        } else if HOST_SVCS.binary_search(&imm).is_err() {
            unknown.push((k, imm));
        }
    }
    // (one that writes code is looked for in every word, as before; one the host lacks only where the code runs)
    if let Some((_, what)) = writers.iter().min_by_key(|w| w.0) {
        return Some(format!(
            "it writes instructions into the game at its start-up ({what}, as exlaunch and the like do): running that \
             start-up when the game is built is not supported yet"
        ));
    }
    let missing: std::collections::BTreeSet<u32> = if unknown.is_empty() {
        std::collections::BTreeSet::new()
    } else {
        let runs = runs(nso, words);
        unknown.iter().filter(|(k, _)| runs[*k]).map(|(_, imm)| *imm).collect()
    };
    if !missing.is_empty() {
        let shown = missing.iter().map(|n| format!("{n:#x}")).collect::<Vec<_>>().join(", ");
        let plural = if missing.len() == 1 { "" } else { "s" };
        return Some(format!("it uses system call{plural} {shown}, which the host does not have"));
    }
    None
}

/// Which of `.text`'s `words` the module's code runs: each run from a place code starts (`.text`'s start, an unwind
/// start, a function or untyped symbol, DT_INIT and DT_FINI, a relative relocation's target, the target of any branch
/// or call in `.text`) to the first word the code does not go on after (B, BR, RET, BRK, HLT, UDF). A word no run
/// reaches is data, such as a literal after a function's return. Code reached only through a jump table, or from the
/// game's patched code, is not seen.
fn runs(nso: &Nso, words: &[[u8; 4]]) -> Vec<bool> {
    use crate::nso::{DT_FINI, DT_INIT, RelocKind};
    let text = nso.segments[0].offset;
    let mut live = vec![false; words.len()];
    let mut start = |off: u64| {
        if let Some(k) = off.checked_sub(text).filter(|d| d % 4 == 0).and_then(|d| usize::try_from(d / 4).ok())
            && let Some(s) = live.get_mut(k)
        {
            *s = true;
        }
    };
    start(text);
    nso.eh_funcs.iter().for_each(|&f| start(f));
    nso.symbols.iter().filter(|s| s.defined && matches!(s.kind, 0 | 2)).for_each(|s| start(s.value));
    [DT_INIT, DT_FINI].iter().filter_map(|t| nso.dynamic.get(t)).flatten().for_each(|&o| start(o));
    nso.relocs.iter().filter(|r| r.kind == RelocKind::Relative).for_each(|r| start(r.addend as u64));
    for (k, b) in words.iter().enumerate() {
        if let Some(t) = branch_target(u32::from_le_bytes(*b), text + 4 * k as u64) {
            start(t);
        }
    }
    let mut on = false;
    for (k, b) in words.iter().enumerate() {
        on |= live[k];
        live[k] = on;
        on &= goes_on(u32::from_le_bytes(*b));
    }
    live
}

/// The target of the B, BL, B.cond, CBZ, CBNZ, TBZ or TBNZ `w` at `pc`.
fn branch_target(w: u32, pc: u64) -> Option<u64> {
    let (imm, bits) = if w & 0x7C00_0000 == 0x1400_0000 {
        (w & 0x03FF_FFFF, 26)
    } else if w & 0xFF00_0010 == 0x5400_0000 || w & 0x7E00_0000 == 0x3400_0000 {
        ((w >> 5) & 0x7_FFFF, 19)
    } else if w & 0x7E00_0000 == 0x3600_0000 {
        ((w >> 5) & 0x3FFF, 14)
    } else {
        return None;
    };
    let shift = 64 - bits;
    Some(pc.wrapping_add_signed(((i64::from(imm) << shift) >> shift) * 4))
}

/// Whether the code goes on to the next word after `w`: not after B, a branch to a register other than BLR (BR, RET,
/// ERET ...), BRK, HLT or UDF.
fn goes_on(w: u32) -> bool {
    let b = w & 0xFC00_0000 == 0x1400_0000;
    let to_register = w & 0xFE00_0000 == 0xD600_0000 && (w >> 21) & 7 != 1;
    let trap = matches!(w & 0xFFE0_001F, 0xD420_0000 | 0xD440_0000) || w >> 16 == 0;
    !(b || to_register || trap)
}

/// Both ranges nonempty and sharing a byte. A zero-size segment overlaps nothing.
fn segments_overlap(a: &crate::nso::Segment, b: &crate::nso::Segment) -> bool {
    let (a0, a1) = (a.offset, a.offset + a.size);
    let (b0, b1) = (b.offset, b.offset + b.size);
    a0 < a1 && b0 < b1 && a0 < b1 && b0 < a1
}

/// The code module files of the mods (`mods`: [`crate::code_mods::exefs_mods`]'s, name, folder, on), each taken or
/// left out, in the list's order, as [`patches::collect`] reads their patches. Every line said goes to `log`.
pub fn collect(mods: &[patches::Mod], log: &mut dyn FnMut(String)) -> Vec<ModuleFile> {
    let mut out = Vec::new();
    for (name, path, _) in mods.iter().filter(|m| m.2) {
        let dir = path.join("exefs");
        let present = patches::exefs_files(path);
        for file in NAMES.iter().chain(REPLACED.iter()) {
            if !present.iter().any(|n| n == file) {
                continue;
            }
            let p = dir.join(file);
            let len = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX);
            let raw = if len > FILE_MAX { Vec::new() } else { std::fs::read(&p).unwrap_or_default() };
            let note = if REPLACED.contains(file) {
                format!("a replacement of the game's own {file} is never loaded: it would be the game's code")
            } else if len > FILE_MAX {
                format!("{} MB: larger than any code module", len >> 20)
            } else {
                refusal(file, &raw).unwrap_or_default()
            };
            let built = note.is_empty();
            log(format!(
                "exefs: {} {name}/exefs/{file}{}",
                if built { "module    " } else { "left out  " },
                if built { String::new() } else { format!(" ({note})") }
            ));
            out.push(ModuleFile {
                mod_name: name.clone(),
                file: (*file).to_string(),
                hash: format!("{:08x}", fnv32(&raw)),
                built,
                whole_mod: false,
                note,
                place: None,
                path: p,
            });
        }
    }
    out
}

/// The modules the image takes, in order, each named for the image (`mod<n>.<file>`: no game module's name).
pub fn load(files: &[ModuleFile]) -> build_base::Result<Vec<Nso>> {
    files
        .iter()
        .filter(|f| f.built)
        .enumerate()
        .map(|(i, f)| {
            let raw = std::fs::read(&f.path)
                .map_err(|e| build_base::Error::format(f.path.display().to_string(), e.to_string()))?;
            Nso::parse(format!("mod{i}.{}", f.file), &raw)
        })
        .collect()
}

/// `exefs_modules.txt`: a line a module file (mod, file, FNV-1a, `built`, `left` or `mod-left` (its whole mod
/// with it), note, and where the image has it: base and size, empty for one left out).
pub fn list_text(files: &[ModuleFile]) -> String {
    let mut out = String::from(
        "# The mods' code modules this game was built with (longshot-builder): mod, file, FNV-1a of its bytes, built, \
         left or mod-left (its whole mod with it), note, its base and size in the image\n",
    );
    for f in files {
        let (base, size) = f.place.map_or_else(Default::default, |(b, s)| (format!("{b:x}"), format!("{s:x}")));
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{base}\t{size}\n",
            f.mod_name,
            f.file,
            f.hash,
            match (f.built, f.whole_mod) {
                (true, _) => "built",
                (false, false) => "left",
                (false, true) => "mod-left",
            },
            f.note.replace(['\t', '\r', '\n'], " ")
        ));
    }
    out
}

/// The mods of `mods` (as [`collect`]'s) with a code module file, on or off (their patches are never switched:
/// [`crate::switches::plan`]).
pub fn mods_with_modules(mods: &[patches::Mod]) -> std::collections::BTreeSet<String> {
    mods.iter().filter(|(_, path, _)| has_modules(path)).map(|(name, _, _)| name.clone()).collect()
}

/// Whether `dir` (a mod's folder) has a code module file.
pub fn has_modules(dir: &Path) -> bool {
    patches::exefs_files(dir).iter().any(|f| NAMES.contains(&f.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_are_taken_or_left_out_with_why() {
        let d = crate::nup::tests::scratch("modules");
        let module = crate::nso::tests::synthetic(0xe0, false);
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        put("a/exefs/subsdk9", &module);
        put("a/exefs/main", b"x");
        put("b/exefs/subsdk1", b"not a module");
        put("off/exefs/subsdk0", &module);
        let mods = vec![
            ("a".to_string(), d.join("a"), true),
            ("b".to_string(), d.join("b"), true),
            ("off".to_string(), d.join("off"), false),
        ];
        let got = collect(&mods, &mut |_| {});
        let shown: Vec<(&str, &str, bool)> =
            got.iter().map(|f| (f.mod_name.as_str(), f.file.as_str(), f.built)).collect();
        assert_eq!(
            shown,
            [("a", "subsdk9", true), ("a", "main", false), ("b", "subsdk1", false)],
            "an off mod's are none"
        );
        assert!(got[1].note.contains("never loaded") && got[2].note.contains("not a module"));
        let loaded = load(&got).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "mod0.subsdk9");
        let text = list_text(&got);
        assert!(text.lines().nth(1).unwrap().starts_with("a\tsubsdk9\t") && text.contains("\tbuilt\t"));
        // (where the image has it, for the line the game stops with: none before the image places it)
        assert!(text.lines().nth(1).unwrap().ends_with("\tbuilt\t\t\t"), "{text}");
        let mut got = got;
        got[0].place = Some((0x84fa_0000, 0x3_f000));
        assert!(list_text(&got).lines().nth(1).unwrap().ends_with("\tbuilt\t\t84fa0000\t3f000"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_module_that_writes_code_at_its_start_is_left_out() {
        let mut raw = crate::nso::tests::synthetic(0xe0, false);
        assert_eq!(refusal("m", &raw), None);
        // (svc #0x77, MapProcessCodeMemory, over a nop of .text (0x44 in its image), its hash no longer checked)
        let at = u32::from_le_bytes(raw[0x10..0x14].try_into().unwrap()) as usize + 0x44;
        raw[at..at + 4].copy_from_slice(&(0xD400_0001u32 | 0x77 << 5).to_le_bytes());
        raw[0xC] &= !8;
        let why = refusal("m", &raw).expect("refused");
        assert!(why.contains("MapProcessCodeMemory"), "{why}");
    }

    /// `svc #imm` over a nop of `.text`, and `.text`'s hash not checked.
    fn with_svc(imm: u32) -> Vec<u8> {
        let mut raw = crate::nso::tests::synthetic(1, false);
        let at = u32::from_le_bytes(raw[0x10..0x14].try_into().unwrap()) as usize + 0x44;
        raw[at..at + 4].copy_from_slice(&(0xD400_0001u32 | imm << 5).to_le_bytes());
        raw[0xC] &= !8;
        raw
    }

    #[test]
    fn a_system_call_the_host_lacks_leaves_the_module_out() {
        assert_eq!(refusal("m", &with_svc(0x06)), None, "QueryMemory is one the host answers");
        let why = refusal("m", &with_svc(0x7F)).expect("left out");
        assert!(why.contains("0x7f") && why.contains("does not have"), "{why}");
        let mut two = with_svc(0x7F);
        let at = u32::from_le_bytes(two[0x10..0x14].try_into().unwrap()) as usize + 0x48;
        two[at..at + 4].copy_from_slice(&(0xD400_0001u32 | 0x80 << 5).to_le_bytes());
        let why = refusal("m", &two).expect("left out");
        assert!(why.contains("0x7f") && why.contains("0x80"), "{why}");
        let host = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../host/hos_svc.c")).unwrap();
        let start = host.find("void a64_svc(").expect("a64_svc");
        let mut cases = std::collections::BTreeSet::new();
        for line in host[start..].lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("case 0x") else { continue };
            let hex = rest.split(':').next().unwrap_or("");
            cases.insert(u32::from_str_radix(hex, 16).expect(hex));
        }
        let listed: std::collections::BTreeSet<u32> = HOST_SVCS.iter().copied().collect();
        assert_eq!(cases, listed, "host/hos_svc.c's cases and HOST_SVCS drifted");
        assert!(CODE_WRITERS.iter().all(|(n, _)| !listed.contains(n)));
    }

    #[test]
    fn a_malformed_segment_layout_is_left_out() {
        let mut odd = crate::nso::tests::synthetic(1, false);
        let size = u32::from_le_bytes(odd[0x18..0x1C].try_into().unwrap());
        let file_off = u32::from_le_bytes(odd[0x10..0x14].try_into().unwrap()) as usize;
        odd[0x18..0x1C].copy_from_slice(&(size + 1).to_le_bytes());
        odd[0x60..0x64].copy_from_slice(&(size + 1).to_le_bytes());
        odd[0xC] &= !8;
        odd.insert(file_off + size as usize, 0);
        for i in 1..3 {
            let at = 0x10 + 0x10 * i;
            let off = u32::from_le_bytes(odd[at..at + 4].try_into().unwrap());
            odd[at..at + 4].copy_from_slice(&(off + 1).to_le_bytes());
        }
        let why = refusal("m", &odd).expect("a .text of 4*n+1 bytes is built in");
        assert!(why.contains("not a multiple of 4"), "{why}");

        let mut order = crate::nso::tests::synthetic(1, false);
        order[0x34..0x38].copy_from_slice(&0x30u32.to_le_bytes());
        // (the image now ends at .rodata's 0x300: the header's bss made 0x80, so MOD0's bss 0x340..0x380 stays inside
        // the module, #2533's check, and the order is all that is wrong)
        order[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let why = refusal("m", &order).expect("segments out of order are built in");
        assert!(why.contains("out of order"), "{why}");

        let mut over = crate::nso::tests::synthetic(1, false);
        over[0x34..0x38].copy_from_slice(&0x2C0u32.to_le_bytes());
        over[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes()); // (as above: the image ends at 0x300)
        let why = refusal("m", &over).expect("overlapping segments are built in");
        assert!(why.contains("overlap"), "{why}");

        let mut long = crate::nso::tests::synthetic(1, false);
        let text = u32::from_le_bytes(long[0x10..0x14].try_into().unwrap()) as usize;
        long[text + 0x1C..text + 0x20].copy_from_slice(&0x4FF0u32.to_le_bytes());
        long[0xC] &= !8;
        // (MOD0's bss past the header's: refused when it is read since #2533, the image never grown to it)
        let why = refusal("m", &long).expect("headers that disagree are built in");
        assert!(why.contains("not a module the loader reads") && why.contains("0x5000"), "{why}");
        let mut grown = Nso::parse("m".into(), &crate::nso::tests::synthetic(1, false)).unwrap();
        grown.image.resize(0x5000, 0);
        let why = refusal_parsed(&grown).expect("headers that disagree are built in");
        assert!(why.contains("disagree"), "{why}");

        let mut nso = Nso::parse("m".into(), &crate::nso::tests::synthetic(1, false)).unwrap();
        nso.segments[0].offset = 2;
        let why = refusal_parsed(&nso).expect("an unaligned .text start is built in");
        assert!(why.contains("4-byte boundary"), "{why}");

        let ro = |raw: &[u8]| u32::from_le_bytes(raw[0x20..0x24].try_into().unwrap()) as usize;
        let mut tls = crate::nso::tests::synthetic(1, false);
        let at = ro(&tls) + (0x188 - 0x100);
        tls[at..at + 8].copy_from_slice(&1030u64.to_le_bytes());
        tls[0xC] &= !(8 << 1);
        let why = refusal("m", &tls).expect("TLSDESC is built in");
        assert!(why.contains("does not apply") && why.contains("1030"), "{why}");

        let mut far = crate::nso::tests::synthetic(1, false);
        let at = ro(&far) + (0x180 - 0x100);
        far[at..at + 8].copy_from_slice(&0x3020u64.to_le_bytes());
        far[0xC] &= !(8 << 1);
        let why = refusal("m", &far).expect("a relocation into the next module is built in");
        assert!(why.contains("outside") && why.contains("0x3020"), "{why}");

        let mut bare = crate::nso::tests::synthetic(1, false);
        let at = ro(&bare) + (0x1A0 - 0x100);
        bare[at..at + 8].copy_from_slice(&1026u64.to_le_bytes());
        bare[0xC] &= !(8 << 1);
        let why = refusal("m", &bare).expect("a symbol relocation with no symbol is built in");
        assert!(why.contains("no symbol"), "{why}");
    }

    #[test]
    fn a_literal_shaped_like_a_system_call_is_not_one() {
        // (.text runs from DT_INIT's 0x40 through nops to a bl at 0x60, and from its target 0x70, a ret. svc #0x7f's
        // bits at 0x74, after that ret, are a literal the ldr w1 at 0x58 reads: nothing runs them)
        let mut raw = crate::nso::tests::synthetic(1, false);
        let text = u32::from_le_bytes(raw[0x10..0x14].try_into().unwrap()) as usize;
        let put = |raw: &mut [u8], at: usize, w: u32| raw[text + at..text + at + 4].copy_from_slice(&w.to_le_bytes());
        put(&mut raw, 0x74, 0xD400_0001 | 0x7F << 5);
        put(&mut raw, 0x58, 0x1800_00E1); // ldr w1, 0x74
        raw[0xC] &= !8;
        assert_eq!(refusal("m", &raw), None, "a literal after the code's ret leaves the module out");
        // (the same word where the code branches, from 0x50: a system call it makes)
        put(&mut raw, 0x50, 0x1400_0009); // b 0x74
        let why = refusal("m", &raw).expect("a system call the code branches to is built in");
        assert!(why.contains("0x7f") && why.contains("does not have"), "{why}");
    }
}
