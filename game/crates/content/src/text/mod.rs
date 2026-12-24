//! The text layer: the game's message files (MSBT), the control tags a mod writes in a text, and the typed patches of
//! kind "texts" applied to a text archive. Ported from `host/mod_text.c` and `mod_text.h` at 336075ba (the named tags
//! table).
//!
//! The text archive is a SARC of message files (`Mals/<language>.Product.<n>.sarc.zs`, decompressed); a texts patch
//! names its message file (`"file"`), and its set and remove ops change labels in it; with `"create"` a file the archive
//! lacks is made (empty, in the encoding of the archive's other message files, else UTF-8) before its ops apply. A text
//! a set gives is a text with control tags ([`tags`]): its UTF-8 in the file's encoding, each tag as the file's tag
//! bytes, a terminator after it (a line break is a line break).

pub mod msbt;
pub mod tags;

pub use msbt::{Msbt, MsbtError};
pub use tags::{Tag, TagError, Tags};

use crate::patch::{OpFailure, OpKind, PatchUse};
use crate::sarc::{self, Put, PutStatus};

/// A message file's text encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Encoding {
    /// UTF-8, one byte a unit (the file's byte 12 is 0).
    Utf8 = 0,
    /// UTF-16, little-endian (byte 12 is 1).
    Utf16 = 1,
}

/// Bytes of a text archive [`apply`] writes, at most.
pub const ARCHIVE_MAX: usize = 256 << 20;

/// A text checked as a text with tags, against the game's own named tags ([`Tags::game`]): naming the tag or brace
/// that is wrong.
pub fn tagged_check(s: &str) -> Result<(), TagError> {
    tags::check_with(s, Tags::game())
}

/// What [`apply`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Applied {
    /// The archive written again, `None` when nothing applied (or nothing changed).
    pub archive: Option<Vec<u8>>,
    /// How many ops applied (0 when `archive` is `None`).
    pub applied: usize,
    /// Each op that did not apply, and why.
    pub failures: Vec<OpFailure>,
}

/// A message file written: its name, its bytes, whether it is new, and the ops (use, op) that applied to it.
type Written<'a> = (&'a str, Vec<u8>, bool, Vec<(usize, usize)>);

/// The text archive `sarc` (a decompressed SARC) with the texts patches of `uses` applied in order, each to its own
/// message file, their texts written with `tags`.
///
/// Each message file the patches name is read once, every op of every patch naming it applied in the uses' order,
/// and written back; the files are then put into the archive together (at most [`ARCHIVE_MAX`] bytes). An op that does
/// not apply is a [`OpFailure`] with why: the archive has no such file, or has it twice, or it is no message file (its
/// reason), or holds a section this does not write; a remove of a label it has not; a set whose text is not a text or
/// whose tags are wrong (naming the tag).
pub fn apply(sarc: &[u8], uses: &[PatchUse<'_>], tags: Tags<'_>) -> Applied {
    let mut out = Applied::default();
    // (each message file the patches name, once, in the order they first name it)
    let mut files: Vec<&str> = Vec::new();
    for u in uses {
        if let Some(f) = u.patch.file.as_deref()
            && !files.contains(&f)
        {
            files.push(f);
        }
    }
    let members = sarc::members(sarc).ok();
    // (the encoding of the archive's first message file: what a file made new is written in)
    let first_encoding = members.as_ref().and_then(|ms| {
        ms.iter().map(|m| m.data).find(|d| d.len() >= 0x20 && d.starts_with(b"MsgStdBn") && d[12] <= 1).map(|d| d[12])
    });
    // (each file written)
    let mut made: Vec<Written<'_>> = Vec::new();
    for &file in &files {
        let create = uses.iter().any(|u| u.patch.create && u.patch.file.as_deref() == Some(file));
        let found: Vec<&[u8]> = members
            .as_ref()
            .map(|ms| ms.iter().filter(|m| m.name == file.as_bytes()).map(|m| m.data).collect())
            .unwrap_or_default();
        let made_new = members.is_some() && found.is_empty() && create;
        let read: Result<Msbt, String> = if made_new {
            Ok(Msbt::new(if first_encoding.unwrap_or(0) > 0 { Encoding::Utf16 } else { Encoding::Utf8 }))
        } else if found.len() == 1 {
            match Msbt::read(found[0]) {
                Ok(m) if m.other => Err("its message file has a section this does not write".to_owned()),
                Ok(m) => Ok(m),
                Err(e) => Err(e.to_string()),
            }
        } else if found.len() > 1 {
            Err("the archive has that message file twice".to_owned())
        } else {
            Err("the archive has no such message file".to_owned())
        };
        let mut done = Vec::new();
        let (mut m, why) = match read {
            Ok(m) => (Some(m), String::new()),
            Err(why) => (None, why),
        };
        for (ui, u) in uses.iter().enumerate() {
            if u.patch.file.as_deref() != Some(file) {
                continue;
            }
            for (oi, op) in u.patch.ops.iter().enumerate() {
                let bad = match &mut m {
                    Some(m) => apply_op(m, op, u.patch.replace, tags),
                    None => Some(why.clone()),
                };
                match bad {
                    Some(why) => out.failures.push(OpFailure { patch: ui, op: oi, why }),
                    None => done.push((ui, oi)),
                }
            }
        }
        let Some(m) = m else { continue };
        if done.is_empty() {
            continue;
        }
        match m.write() {
            Ok(bytes) => made.push((file, bytes, made_new, done)),
            // (the C left these ops out silently, neither applied nor failed)
            Err(_) => fail_all(&mut out, &done, "the message file would be over 16 MiB"),
        }
    }
    if made.is_empty() {
        return out;
    }
    let puts: Vec<Put<'_>> =
        made.iter().map(|(name, bytes, new, _)| Put { name, data: bytes, only_replace: !*new }).collect();
    match sarc::put(sarc, &puts, ARCHIVE_MAX) {
        Ok(put) => {
            for ((_, _, _, done), status) in made.iter().zip(&put.status) {
                if *status == PutStatus::Not {
                    // (a new file the archive cannot take by that name: the C counted its ops applied)
                    fail_all(&mut out, done, "the text archive cannot take a message file of that name");
                } else {
                    out.applied += done.len();
                }
            }
            if put.archive.is_none() {
                out.applied = 0;
            }
            out.archive = put.archive;
        }
        Err(_) => {
            // (the C dropped every op here silently)
            for (_, _, _, done) in &made {
                fail_all(&mut out, done, "the text archive would be over 256 MiB");
            }
        }
    }
    out
}

/// One op on a message file read: `None` when it applied, else why not. `replace`: a set changes only a label the
/// file has.
fn apply_op(m: &mut Msbt, op: &crate::patch::PatchOp, replace: bool, tags: Tags<'_>) -> Option<String> {
    let Some(label) = op.key.as_deref() else {
        return Some("the file has no such label".to_owned());
    };
    if replace && m.find(label.as_bytes()).is_none() {
        return Some("the file has no such label".to_owned());
    }
    if op.op == OpKind::Remove {
        return (!m.remove(label.as_bytes())).then(|| "the file has no such label".to_owned());
    }
    let Some(text) = op.value.as_ref().and_then(crate::json::Json::as_str) else {
        return Some("not a text".to_owned());
    };
    m.set(label, text, tags).err().map(|e| e.to_string())
}

fn fail_all(out: &mut Applied, done: &[(usize, usize)], why: &str) {
    out.failures.extend(done.iter().map(|&(patch, op)| OpFailure { patch, op, why: why.to_owned() }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::{Patch, PatchKind, PatchOp};

    fn op(kind: OpKind, label: &str, text: Option<&str>) -> PatchOp {
        PatchOp::text(kind, label, text)
    }

    fn patch(file: &str, create: bool, ops: Vec<PatchOp>) -> Patch {
        Patch {
            target: "Mals/USen.Product.1.sarc.zs".to_owned(),
            from: None,
            ops,
            kind: PatchKind::Texts,
            column: None,
            file: Some(file.to_owned()),
            create,
            replace: false,
        }
    }

    fn archive() -> Vec<u8> {
        let mut m = Msbt::new(Encoding::Utf16);
        m.set("Old", "old text", Tags::game()).unwrap();
        m.set("Gone", "bye", Tags::game()).unwrap();
        sarc::build(&[("Msg/A.msbt", &m.write().unwrap())]).unwrap()
    }

    fn file(arc: &[u8], name: &str) -> Msbt {
        Msbt::read(sarc::find(arc, name.as_bytes()).unwrap()[0]).unwrap()
    }

    #[test]
    fn sets_removes_and_creates() {
        let a = patch(
            "Msg/A.msbt",
            false,
            vec![
                op(OpKind::Set, "Old", Some("new {color:highlight}text{/color}")),
                op(OpKind::Set, "Added", Some("added")),
                op(OpKind::Remove, "Gone", None),
            ],
        );
        let b = patch("Msg/New.msbt", true, vec![op(OpKind::Set, "Mine", Some("mine"))]);
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 2 }];
        let out = apply(&archive(), &uses, Tags::game());
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert_eq!(out.applied, 4);
        let arc = out.archive.unwrap();
        let m = file(&arc, "Msg/A.msbt");
        assert!(m.find(b"Gone").is_none());
        assert_eq!(m.entries.len(), 3, "a removed label's text stays");
        let new = file(&arc, "Msg/New.msbt");
        assert_eq!(new.encoding, Encoding::Utf16, "made in the archive's other files' encoding");
        assert_eq!(tags::tagged_text(&new.get(b"Mine").unwrap().text, new.encoding, Tags::game()), "mine");
    }

    #[test]
    fn a_replace_patch_changes_only_the_labels_the_file_has() {
        let mut a = patch(
            "Msg/A.msbt",
            false,
            vec![op(OpKind::Set, "Old", Some("retold")), op(OpKind::Set, "Typo", Some("never added"))],
        );
        a.replace = true;
        let out = apply(&archive(), &[PatchUse { patch: &a, layer: 1 }], Tags::game());
        assert_eq!(out.applied, 1);
        let whys: Vec<_> = out.failures.iter().map(|f| (f.patch, f.op, f.why.as_str())).collect();
        assert_eq!(whys, [(0, 1, "the file has no such label")]);
        let m = file(&out.archive.unwrap(), "Msg/A.msbt");
        assert!(m.find(b"Typo").is_none());
        assert_eq!(tags::tagged_text(&m.get(b"Old").unwrap().text, m.encoding, Tags::game()), "retold");
    }

    #[test]
    fn fails_each_op_that_does_not_apply() {
        let a = patch(
            "Msg/A.msbt",
            false,
            vec![
                op(OpKind::Remove, "None", None),
                op(OpKind::Set, "Old", Some("{bold}")),
                op(OpKind::Set, "Old", None),
            ],
        );
        let b = patch("Msg/Missing.msbt", false, vec![op(OpKind::Set, "X", Some("x"))]);
        let uses = [PatchUse { patch: &a, layer: 1 }, PatchUse { patch: &b, layer: 1 }];
        let out = apply(&archive(), &uses, Tags::game());
        assert!(out.archive.is_none());
        assert_eq!(out.applied, 0);
        let whys: Vec<_> = out.failures.iter().map(|f| (f.patch, f.op, f.why.as_str())).collect();
        assert_eq!(whys[0], (0, 0, "the file has no such label"));
        assert_eq!(whys[1].1, 1);
        assert!(whys[1].2.starts_with("the tag {bold} is not one Longshot knows"));
        assert_eq!(whys[2], (0, 2, "not a text"));
        assert_eq!(whys[3], (1, 0, "the archive has no such message file"));
    }

    #[test]
    fn checks_with_the_game_table() {
        assert!(tagged_check("{icon:A} to jump").is_ok());
        assert!(matches!(tagged_check("{name}"), Err(TagError::NotInBuild { .. })));
    }
}
