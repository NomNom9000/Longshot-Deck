//! The player's game files, as the builder reads them (the read stage of `longshot-builder`).
//!
//! - [`nup`]: a .nup or .nx package (a decrypted Switch 2 dump): listed, verified, its exefs unpacked, and its romfs indexed
//!   for the game to read in place ([`romfs`]): the 26 GB are not copied;
//! - [`nso`]: the code modules, loaded (LZ4 and ZBIC segments, RELR relocations) or unpacked in place;
//! - [`zstd`]: zstd and ZBIC frames, decoded whole;
//! - [`checks`]: what a dump must be before a build starts (the modules, the supported build, the romfs's files, links,
//!   paths in the game folder), and `check`'s answer;
//! - [`patches`]: the mods' ExeFS patches, collected, listed and refused where they would stop a hook site;
//! - [`title`]: the game's own name and icon;
//! - [`disk`]: free space, and whether a folder is on a hard drive.
//!
//! Every failure a player can act on is a [`build_base::Error::Player`] with a stable code.

pub mod checks;
pub mod code_mods;
pub mod disk;
mod follow;
mod le;
pub mod links;
pub mod modules;
pub mod nso;
pub mod nup;
pub mod patches;
pub mod refs;
mod returns;
pub mod romfs;
pub mod switches;
pub mod title;
pub mod zstd;

#[cfg(test)]
mod testdata;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
