//! The mods' own hook sites at the build (the unsafe tier: `sites::modsites`, docs/modding/unsafe.md): which
//! manifest mods' `sites.toml` the lift is given, and the game folder's `mod_sites.txt`.
//!
//! A mod's sites are its code, as an ExeFS patch is: the build takes them only when its `mod.toml` asks for what its
//! rows need (`hooks.unsafe` for a site of its own, `hooks.observe` at least when every site hooks one of the game's by
//! name, `hooks.call` for a function it calls) and the player accepted its code as it is now (its hash in the trust
//! file, the one the game's Mods tab keeps: `game_files::code_mods`), unless it is observe-only
//! (`code_mods::observe_only`: its sites.toml alone, under `hooks.observe` alone), which asks for no acceptance. The
//! build takes every accepted mod, on or off (a site nobody listens to costs one byte load), so switching such a mod
//! needs no build. The lift places the taken ones (each whole or not at all)
//! and lists what became of each; the mods left out before the lift get a whole-mod line (`*`, with why), so the
//! game's Mods tab says why a mod still waits.

use game_files::code_mods::{self, Choices, HOOKS_UNSAFE, SITES};
use sites::modsites::{self, ListRow, ModTable};
use std::path::Path;

/// One manifest mod with a `sites.toml`, as the build found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its id.
    pub id: String,
    /// Its code's hash (empty when it cannot be read).
    pub hash: String,
    /// Its table, when the build takes it.
    pub text: Option<String>,
    /// Why not, when it does not.
    pub why: String,
}

/// The manifest mods of the profile at `profile` with a `sites.toml` (its folders, its packages and its pins in the
/// mod store at `store`: `code_mods::find`, the game's own set), in its list's order, each taken or not with why
/// (none without a profile). Every line said goes to `log`.
pub fn collect(profile: Option<&Path>, store: Option<&Path>, log: &mut dyn FnMut(String)) -> Vec<Found> {
    let choices = Choices::read(profile);
    let mut out = Vec::new();
    for m in code_mods::ordered(profile, store, &choices) {
        let Some(sites) = m.files.iter().find(|(n, _)| n == SITES).map(|(_, b)| b.clone()) else {
            continue;
        };
        let hash = code_mods::code_hash(&m.files);
        let text = String::from_utf8(sites).ok();
        // (the permissions its rows need: hooks.unsafe for a site of its own, hooks.observe when every site names one
        // of the game's, hooks.call for a function; a table the reader refuses needs the highest it asks for, and the
        // lift says what is wrong with it)
        let needs = text.as_deref().and_then(|t| modsites::parse_mod_table(t, SITES).ok()).map_or_else(
            || {
                let call = code_mods::holds(&m.permissions, modsites::HOOKS_CALL);
                vec![if call { modsites::HOOKS_CALL } else { HOOKS_UNSAFE }]
            },
            |rows| modsites::table_permissions(&rows),
        );
        let missing = needs.into_iter().find(|p| !code_mods::holds(&m.permissions, p));
        let why = if !choices.broken.is_empty() {
            choices.broken.clone()
        } else if let Some(tier) = missing {
            if tier == HOOKS_UNSAFE {
                "its manifest does not ask for hooks.unsafe, which a mod's own sites need".to_string()
            } else if tier == modsites::HOOKS_CALL {
                "its manifest does not ask for hooks.call, which a function to call needs".to_string()
            } else {
                format!("its manifest asks for no hooks permission ({tier} at least), which its sites.toml needs")
            }
        } else if !code_mods::observe_only(&m) && !choices.is_accepted(&m.id, &m.from, &hash) {
            let before = choices.accepted(&m.id, &m.from).is_some();
            if before {
                "not accepted yet: its code changed since it was accepted, and the Mods tab asks again".to_string()
            } else {
                "not accepted yet: the Mods tab asks first".to_string()
            }
        } else if text.is_none() {
            format!("its {SITES} is not UTF-8 text")
        } else {
            String::new()
        };
        let text = if why.is_empty() { text } else { None };
        log(match &text {
            Some(_) => format!("mod sites: {}: taken ({hash})", m.id),
            None => format!("mod sites: {}: left out: {why}", m.id),
        });
        out.push(Found { id: m.id, hash, text, why });
    }
    out
}

/// The sites of each mod the read stage left out whole (`modules`: `image::fits::keep`) left out too, with its reason.
pub fn leave_out(found: &mut [Found], modules: &[game_files::modules::ModuleFile]) {
    for f in found {
        if let Some(m) = modules.iter().find(|m| m.whole_mod && m.mod_name == f.id) {
            (f.text, f.why) = (None, m.note.clone());
        }
    }
}

/// The tables the lift is given: the taken mods', in order.
pub fn taken(found: &[Found]) -> Vec<ModTable> {
    found
        .iter()
        .filter_map(|f| f.text.as_ref().map(|t| ModTable { id: f.id.clone(), hash: f.hash.clone(), text: t.clone() }))
        .collect()
}

/// The game folder's `mod_sites.txt`: the lift's list (gen/'s, when it was given the taken mods' tables) with a
/// whole-mod line for each mod left out before it. `None` when no mod has a `sites.toml`.
pub fn list(found: &[Found], lifted: Option<&str>) -> Option<String> {
    if found.is_empty() {
        return None;
    }
    let mut text = match lifted {
        Some(t) => t.to_string(),
        None => modsites::list_text(&[]),
    };
    let left: Vec<ListRow> = found
        .iter()
        .filter(|f| f.text.is_none())
        .map(|f| ListRow { id: f.id.clone(), hash: f.hash.clone(), site: None, note: f.why.clone() })
        .collect();
    // (the header is the lift's: the rows only)
    text.extend(modsites::list_text(&left).lines().skip(1).map(|l| format!("{l}\n")));
    Some(text)
}

/// The lift's list in gen/, when the lift was given mods' tables.
pub fn lifted(gen_dir: &Path, given: bool) -> Option<String> {
    given.then(|| std::fs::read_to_string(gen_dir.join(modsites::LIST_NAME)).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    fn from_of(dir: &std::path::Path) -> String {
        ::code_mods::from_content(&::code_mods::InTree { tree: &::code_mods::Fs, dir })
    }

    /// A mod left out whole for its code module brings no hook site; one whose module alone is left out keeps its own.
    #[test]
    fn the_sites_of_a_mod_left_out_whole_are_left_out() {
        let found = |id: &str| Found { id: id.into(), hash: "h".into(), text: Some("t".into()), why: String::new() };
        let module = |id: &str, whole_mod: bool| game_files::modules::ModuleFile {
            mod_name: id.into(),
            file: "subsdk9".into(),
            hash: "0".into(),
            built: false,
            whole_mod,
            note: "why".into(),
            place: None,
            path: std::path::PathBuf::new(),
        };
        let mut list = [found("x/a"), found("x/b"), found("x/c")];
        leave_out(&mut list, &[module("x/a", true), module("x/b", false)]);
        assert_eq!((list[0].text.as_deref(), list[0].why.as_str()), (None, "why"));
        assert!(list[1..].iter().all(|f| f.text.is_some() && f.why.is_empty()));
        assert_eq!(taken(&list).len(), 2);
    }

    #[test]
    fn a_mods_sites_are_taken_once_accepted_and_listed_with_the_rest() {
        let d = crate::scratch("modsites");
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        let table = b"format = 1\n";
        put("mods/a/mod.toml", b"id = \"x/a\"\npermissions = [\"hooks.unsafe\"]\n");
        put("mods/a/sites.toml", table);
        put("mods/b/mod.toml", b"id = \"x/b\"\npermissions = []\n");
        put("mods/b/sites.toml", table);
        put("mods/c/mod.toml", b"id = \"x/c\"\npermissions = [\"hooks.unsafe\"]\n");
        put("mods/c/sites.toml", table);
        put("mods/plain/mod.toml", b"id = \"x/plain\"\n");
        let hash = format!("sha256:{}", build_base::key::to_hex(&sha2::Sha256::digest(table)));
        put(
            "trust.json",
            format!(
                r#"{{"mods":[{{"id":"x/a","from":"{}","accepted":"{hash}"}},{{"id":"x/c","from":"{}","accepted":"sha256:0"}}]}}"#,
                from_of(&d.join("mods/a")),
                from_of(&d.join("mods/c"))
            )
            .as_bytes(),
        );
        let found = collect(Some(&d), None, &mut |_| {});
        let got: Vec<(&str, bool, &str)> =
            found.iter().map(|f| (f.id.as_str(), f.text.is_some(), f.why.as_str())).collect();
        assert_eq!(got[0], ("x/a", true, ""));
        assert!(got[1].0 == "x/b" && !got[1].1 && got[1].2.contains("hooks.unsafe"), "{got:?}");
        assert!(got[2].0 == "x/c" && got[2].2.contains("changed since it was accepted"), "{got:?}");
        assert_eq!(found.len(), 3, "a mod without sites.toml is none");
        assert_eq!(taken(&found), [ModTable { id: "x/a".into(), hash: hash.clone(), text: "format = 1\n".into() }]);
        let lift = format!("# mod_sites.txt 2: lift\nx/a\t{hash}\tone\t0\tworker\tevent\tentry\t0\t-\t-\t-\t\n");
        let text = list(&found, Some(&lift)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert_eq!(&lines[..2], &lift.lines().collect::<Vec<_>>()[..]);
        assert!(lines[2].starts_with("x/b\t") && lines[2].contains("\t*\t"));
        assert_eq!(list(&[], None), None, "no mod with sites: no list");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_table_naming_only_the_games_sites_needs_the_lowest_tier() {
        let d = crate::scratch("modsites-tier");
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        let table = b"format = 1\n[[site]]\nsite = \"items.pouchAdd\"\n";
        put("mods/a/mod.toml", b"id = \"x/a\"\npermissions = [\"hooks.observe\"]\n");
        put("mods/a/sites.toml", table);
        put("mods/b/mod.toml", b"id = \"x/b\"\npermissions = [\"state.read\"]\n");
        put("mods/b/sites.toml", table);
        let hash = format!("sha256:{}", build_base::key::to_hex(&sha2::Sha256::digest(table)));
        let a = from_of(&d.join("mods/a"));
        put("trust.json", format!(r#"{{"mods":[{{"id":"x/a","from":"{a}","accepted":"{hash}"}}]}}"#).as_bytes());
        let found = collect(Some(&d), None, &mut |_| {});
        assert!(found[0].text.is_some(), "hooks.observe is enough: {found:?}");
        assert!(found[1].text.is_none() && found[1].why.contains("hooks.observe"), "{found:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_observe_only_mods_sites_are_taken_with_no_acceptance() {
        let d = crate::scratch("modsites-observe");
        let put = |rel: &str, bytes: &[u8]| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        let table = b"format = 1\n[[site]]\nsite = \"items.pouchAdd\"\n";
        put("mods/a/mod.toml", b"id = \"x/a\"\npermissions = [\"hooks.observe\"]\n");
        put("mods/a/sites.toml", table);
        put("mods/b/mod.toml", b"id = \"x/b\"\npermissions = [\"hooks.change\"]\n");
        put("mods/b/sites.toml", table);
        put("mods/c/mod.toml", b"id = \"x/c\"\npermissions = [\"hooks.observe\", \"exefs\"]\n");
        put("mods/c/sites.toml", table);
        // (no trust file at all: nothing accepted)
        let found = collect(Some(&d), None, &mut |_| {});
        assert!(found[0].id == "x/a" && found[0].text.is_some() && found[0].why.is_empty(), "observe-only: {found:?}");
        assert!(found[1].id == "x/b" && found[1].why.contains("not accepted yet"), "hooks.change asks: {found:?}");
        assert!(found[2].id == "x/c" && found[2].why.contains("not accepted yet"), "exefs asks: {found:?}");
        // (an observe-only mod with a site of its own is left out for want of hooks.unsafe, as before)
        put("mods/a/sites.toml", b"format = 1\n[[site]]\nname = \"mine\"\nsignature = \"00 00\"\n");
        let found = collect(Some(&d), None, &mut |_| {});
        assert!(found[0].text.is_none() && found[0].why.contains("hooks.unsafe"), "{found:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
