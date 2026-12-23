//! The localized icon entries owned by the System Guide. Use fixed pad glyphs for the startup binding snapshot.

use content::sarc;
use content::text::{Encoding, Msbt};

const GUIDE_MESSAGES: &str = "LayoutMsg/PlusMenu_00.msbt";
const PREFIX: &str = "Pa_System_00-Pa_SystemController_00-Pa_Btn";
const LIMIT: usize = 32 << 20;

// Native Guide roles in binding-table order.
const ROLES: [(&str, char, char); 16] = [
    ("A", 'R', '\u{e040}'),
    ("B", 'R', '\u{e041}'),
    ("X", 'R', '\u{e042}'),
    ("Y", 'R', '\u{e043}'),
    ("LStick", 'L', '\u{e05e}'),
    ("RStick", 'R', '\u{e05f}'),
    ("L", 'L', '\u{e044}'),
    ("R", 'R', '\u{e045}'),
    ("ZL", 'L', '\u{e046}'),
    ("ZR", 'R', '\u{e047}'),
    ("Plus", 'R', '\u{e04b}'),
    ("Minus", 'L', '\u{e04c}'),
    ("Left", 'L', '\u{e062}'),
    ("Up", 'L', '\u{e060}'),
    ("Right", 'L', '\u{e063}'),
    ("Down", 'L', '\u{e061}'),
];

fn fixed_icons(source: &[u8], face: i32, binds: &[i32; 16]) -> Option<Vec<u8>> {
    if !(0..game_core::prompts::KEYBOARD).contains(&face) {
        return None;
    }
    let mut messages = Msbt::read(source).ok()?;
    if messages.encoding != Encoding::Utf8 || messages.other {
        return None;
    }
    for (index, ((name, side, original), &pad)) in ROLES.iter().copied().zip(binds).enumerate() {
        let label = format!("{PREFIX}{name}_00-T_Icon{side}_00");
        let entry = messages.find(label.as_bytes())?;
        let bytes = &mut messages.entries[entry].text;
        let expected = [original.to_string().as_bytes(), b"\0"].concat();
        if *bytes != expected {
            return None;
        }
        let glyph = bytes.get_mut(..3)?;
        let fixed = match index {
            // The solver always places the movement and camera rows on their analog sticks.
            // The font also carries the untouched "any direction" stock glyphs (STICK_GAME in game-core).
            4 => Some('\u{f8d6}'),
            5 => Some('\u{f8dd}'),
            _ => game_core::prompts::guide_icon(face, pad),
        };
        if let Some(fixed) = fixed {
            let mut utf8 = [0; 4];
            glyph.copy_from_slice(fixed.encode_utf8(&mut utf8).as_bytes());
        } else {
            // An unbound action has no input to show, nor has a paddle an icon in a font built before them.
            // Keep the byte length without leaving a logical code that a live rebind can remap.
            glyph.fill(b' ');
        }
    }
    let updated = messages.write().ok()?;
    (updated.len() == source.len()).then_some(updated)
}

pub(super) fn with_fixed_icons(archive: &[u8], face: i32, binds: &[i32; 16]) -> Option<Vec<u8>> {
    let [source]: [&[u8]; 1] = sarc::find(archive, GUIDE_MESSAGES.as_bytes()).ok()?.try_into().ok()?;
    let icons = fixed_icons(source, face, binds)?;
    // The member is a subslice of the checked archive. Replace it in place so no archive offset or size-table
    // entry changes and none of the other members are rewritten.
    let start = source.as_ptr().addr().checked_sub(archive.as_ptr().addr())?;
    let end = start.checked_add(source.len())?;
    let mut bytes = archive.to_vec();
    bytes.get_mut(start..end)?.copy_from_slice(&icons);
    Some(bytes)
}

pub(super) fn prepare_archive(key: &str, out: &std::path::Path, face: i32, binds: &[i32; 16]) -> Option<()> {
    let archive = if let Some(path) = content::layers::LAYERS.texts().file(key, None) {
        let data = std::fs::read(path).ok()?;
        host_sys::romfs::zs_decode_named(&data, LIMIT, None)?
    } else {
        let rel = host_sys::romfs::case(key)?;
        host_sys::romfs::read_zs(&rel, LIMIT)?
    };
    let bytes = with_fixed_icons(&archive, face, binds)?;
    host_sys::files::zs_write(out, &bytes).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use content::text::Tags;

    #[test]
    fn guide_icons_are_fixed_and_action_labels_remain_localized() {
        let mut before = Msbt::new(Encoding::Utf8);
        for (name, side, glyph) in ROLES {
            before.set(&format!("{PREFIX}{name}_00-T_Icon{side}_00"), &glyph.to_string(), Tags::game()).unwrap();
        }
        before.set("EndUp", "Put Away", Tags::game()).unwrap();
        before.set("Jump", "Jump", Tags::game()).unwrap();
        let mut binds = [0; 16];
        binds[1] = 11;
        binds[2] = 12;
        binds[3] = -1;
        binds[6] = game_core::prompts::PAD_ART_N;
        binds[7] = 18; // (the left paddle)
        let bytes = before.write().unwrap();
        let patched = fixed_icons(&bytes, 3, &binds).unwrap();
        let after = Msbt::read(&patched).unwrap();
        assert_eq!(before.get(b"EndUp"), after.get(b"EndUp"));
        assert_eq!(before.get(b"Jump"), after.get(b"Jump"));
        assert_eq!(after.get(format!("{PREFIX}B_00-T_IconR_00").as_bytes()).unwrap().text, "\u{f76b}\0".as_bytes());
        assert_eq!(after.get(format!("{PREFIX}X_00-T_IconR_00").as_bytes()).unwrap().text, "\u{f76c}\0".as_bytes());
        assert_eq!(after.get(format!("{PREFIX}R_00-T_IconR_00").as_bytes()).unwrap().text, "\u{f772}\0".as_bytes());
        for role in ["Y_00-T_IconR_00", "L_00-T_IconL_00"] {
            assert_eq!(after.get(format!("{PREFIX}{role}").as_bytes()).unwrap().text, b"   \0");
        }
        for (role, glyph) in [("LStick_00-T_IconL_00", "\u{f8d6}\0"), ("RStick_00-T_IconR_00", "\u{f8dd}\0")] {
            assert_eq!(after.get(format!("{PREFIX}{role}").as_bytes()).unwrap().text, glyph.as_bytes());
        }
        let mismatched = format!("{PREFIX}X_00-T_IconR_00");
        before.set(&mismatched, "wrong role", Tags::game()).unwrap();
        assert!(fixed_icons(&before.write().unwrap(), 3, &binds).is_none());
    }
}
