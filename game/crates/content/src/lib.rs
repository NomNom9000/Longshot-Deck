//! What mods add to the game's files: the RomFS layers over the host's index, the text layer (MSBT and the named
//! tags), content packs, archives, patches and behaviour-tree edits.
//!
//! game/DESIGN.md says what this crate owns and how it fits with the others. It reaches the host only through
//! `host-sys`, holds no `unsafe`, and is used by `api`'s services (files, content, reload) and its loader.
//!
//! Every file format here is read from bytes that may come from a mod, so nothing in them is trusted: each reader
//! checks every offset and keeps the limits the C kept, and refuses with a typed error whose message is the C's.
//!
//! The formats every part shares:
//!
//! - [`json`]: the tree of a JSON file a mod brings (read by [`strict_json`]), and a writer;
//! - [`byml`]: BYML documents as a tree;
//! - [`fnv`]: FNV-1a, the hash the caches' keys, the mods' words and the placements' ids are made of;
//! - [`sarc`]: SARC archives, their members read, put and merged.
//!
//! The parts:
//!
//! - [`texts`]: the game's text archives with the console's wording made the PC's.
//! - [`layers`]: the RomFS layers over the host's index: what the game's opens are served.
//! - [`merge`]: the merged-file step: member files, typed patches and new packs made into files the layers serve.
//! - [`restbl`]: the resource size table, fitted to the files the layers serve.
//! - [`binpatch`]: asset patches (`.lspatch`), a game file's bytes changed by a mod as a binary diff of the game's own.
//! - [`ips`]: IPS and IPS32 patches, as the emulators apply an emulator mod's `romfs_ext/<path>.ips`.
//! - [`archive`]: mods' zip packages checked whole, read and unpacked once into the cache; SHA-256.
//! - [`patch`]: typed patches (keys, rows, placements, texts, flags) read and applied to BYML documents.
//! - [`assets`]: a mod's skins, models, animations and sounds checked and made into the game's files (BFRES, BNTX, PNG,
//!   KTX2, BWAV), and the output recipes that make them.
//! - [`textures`]: texture packs' and recipes' rules: the texture index, the numbers the renderer knows an upload by,
//!   `recipe.json`, an upscale recipe's job.
//! - [`text`]: the game's message files (MSBT), a text's control tags, and texts patches applied to a text archive.
//! - [`read`]: what content.read reads of the game's data: table rows, documents, placements and texts.
//! - [`ainb`]: behaviour trees (AINB) read, shown as JSON and changed in place, and a content stage's tree with its new nodes.
//! - [`pack`]: a new actor's pack (or a game actor's, changed in place) made from its content-stage spec.
//! - [`plan`]: the content stage: a mod's declarations checked and named, and the patches, pack specs and files made of them.

pub mod ainb;
/// A mod's package read and unpacked (the `mod-archive` crate, which the builder reads packages with too).
pub use mod_archive as archive;
pub mod assets;
pub mod bars;
mod bin;
pub mod binpatch;
pub mod byml;
/// CRC-32 (the `mod-archive` crate's, which its zip reader checks entries with).
pub use mod_archive::crc;
pub mod evfl;
#[cfg(feature = "runtime")]
pub mod evrows;
pub mod fnv;
pub mod ips;
pub mod json;
// (the parts that reach the host through host-sys: off in longshot-game's build script, which has no C host to link)
#[cfg(feature = "runtime")]
pub mod layers;
#[cfg(feature = "runtime")]
pub mod merge;
pub mod pack;
pub mod patch;
pub mod plan;
pub mod read;
#[cfg(feature = "runtime")]
pub mod restbl;
pub mod sarc;
pub mod text;
#[cfg(feature = "runtime")]
pub mod texts;
pub mod textures;
pub mod xlink;

/// A part of a path inside a mod, or of a file the content stage writes: what every system can hold as a name, and
/// nothing that leaves the folder or names a device (`CON`, `NUL`, `COM1`, ..., with any extension, and with a
/// superscript digit). `api`'s `disk::part_ok` is this.
#[must_use]
pub fn portable_part_ok(p: &str) -> bool {
    const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    if p.is_empty() || p == "." || p == ".." || p.ends_with(['.', ' ']) {
        return false;
    }
    if p.bytes().any(|c| c < 0x20 || c == 0x7f || b"<>:\"|?*\\".contains(&c)) {
        return false;
    }
    let stem = p.split('.').next().unwrap_or("");
    if DEVICES.iter().any(|d| stem.eq_ignore_ascii_case(d)) {
        return false;
    }
    let up = stem.to_ascii_uppercase();
    if up.starts_with("COM") || up.starts_with("LPT") {
        let tail = &stem[3..];
        if tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit() {
            return false;
        }
        if ["\u{b9}", "\u{b2}", "\u{b3}"].contains(&tail) {
            return false;
        }
    }
    true
}
