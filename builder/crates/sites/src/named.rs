//! The named locations (docs/dev/reference/hooks.md, "Named locations"): a function or a datum of the game's, or a
//! field's offset in one of its structs, that the game side's Rust reads by its name
//! (`game/crates/game-core/src/locations.rs`, `Location`), and where each is in each build:
//! the core's `game/sites/sites.toml`, its `[[location]]` tables beside its sites, each with a `builds` entry a build. The port of nx2/hooks.py's
//! `parse_named`, `check_named` and `locations_table_c`.
//!
//! A location's entry for a build (`builds.e0f3ccfa = { fn = "f_<address>" }`) names its function there (one the lift
//! must find) or its datum (`{ data = <address> }`, which must lie in main's read-only data, data or bss), or a field's
//! offset in one of the game's structs (`{ field = <offset> }`: a number, never an address, where that build has the
//! field; what the game side read in its own struct by a name, as `layout/`'s fields are, so that a build with no entry
//! turns the feature off as one with no address does). The lift checks every one and writes them into
//! `gen/locations.c` ([`locations_c`]): the host's `hos_locations_resolved`, which the game's Rust reads once.

use crate::table::{FILE_KEYS, FORMAT, TableError, function_address, ident, is_name, parse_toml, top};
use site_table::{build_entry, is_build_key};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::ops::Range;
use toml::Value;

/// The keys a `[[location]]` table may have.
const KEYS: &[&str] = &["name", "builds"];
/// The keys of a location's entry for one build.
const ENTRY_KEYS: &[&str] = &["fn", "data", "field"];
/// The largest field offset a `field` entry gives: a struct's, never an address.
pub const FIELD_MAX: u64 = 0xf_ffff;

/// What a named location is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedKind {
    /// A function of the game's: one the lift must find.
    Function,
    /// A datum of the game's (a global's slot, a vtable, a string): in main's read-only data, data or bss.
    Data,
    /// A field's offset in one of the game's structs (1 to [`FIELD_MAX`]): its `address` is the offset.
    Field,
}

/// A build's named location: its name and its guest address in that build (for a field, its offset in its struct).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// Its name, dot-separated words as a site's (`items.pouchAdd`).
    pub name: String,
    /// A function, a datum or a field.
    pub kind: NamedKind,
    /// Its guest address in the build.
    pub address: u64,
}

/// A `[[location]]` table at fault: the file and what is wrong, naming the location.
fn fault(place: &str, label: &str, what: impl std::fmt::Display) -> TableError {
    TableError { place: place.into(), site: None, what: format!("location {label}: {what}") }
}

/// The core's `[[location]]` tables (in `game/sites/sites.toml`, beside its sites) as build `build_id` has them,
/// checked, in the file's order: each `{ name, builds = { <build> = { fn = "f_<address>" }, { data = <address> } or
/// { field = <offset> } } }`, nothing else; no name twice. A location with no entry for the build is not in it.
pub fn parse_named(text: &str, place: &str, build_id: &str) -> Result<Vec<Named>, TableError> {
    let doc = parse_toml(text, place)?;
    top(&doc, place, FILE_KEYS, FORMAT, None)?;
    let raw = match doc.get("location") {
        None => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => {
            return Err(TableError {
                place: place.into(),
                site: None,
                what: "location is an array of tables ([[location]])".into(),
            });
        }
    };
    let mut out: Vec<Named> = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, r) in raw.iter().enumerate() {
        let table = r.as_table();
        let name = table.and_then(|t| t.get("name")).and_then(Value::as_str);
        let label = name.map_or_else(|| format!("#{}", i + 1), String::from);
        let (Some(t), Some(name)) = (table, name.filter(|n| is_name(n))) else {
            return Err(fault(place, &label, "a location is a table with a name of dot-separated words"));
        };
        let mut unknown: Vec<&str> = t.keys().map(String::as_str).filter(|k| !KEYS.contains(k)).collect();
        if !unknown.is_empty() {
            unknown.sort_unstable();
            return Err(fault(place, &label, format!("{} unknown", unknown.join(", "))));
        }
        match t.get("builds") {
            Some(Value::Table(b)) if b.iter().all(|(k, v)| is_build_key(k) && v.is_table()) => {}
            _ => {
                return Err(fault(
                    place,
                    &label,
                    "builds: a table from each build (its id's first 8 or more hex digits) to { fn = \"f_<address>\" }, \
                     { data = <address> } or { field = <offset> }",
                ));
            }
        }
        if !seen.insert(name.to_string()) {
            return Err(fault(place, &label, "named twice"));
        }
        let Some(e) = build_entry(t, build_id) else { continue };
        if let Some(k) = e.keys().find(|k| !ENTRY_KEYS.contains(&k.as_str())) {
            return Err(fault(place, &label, format!("builds: {k} unknown (fn, data or field)")));
        }
        let (kind, address) = match (e.get("fn"), e.get("data"), e.get("field")) {
            (Some(f), None, None) => {
                let a = f.as_str().and_then(function_address).ok_or_else(|| {
                    fault(place, &label, "fn: the function's name in this build, f_ and 8 hex digits")
                })?;
                (NamedKind::Function, a)
            }
            (None, Some(d), None) => {
                let a = d
                    .as_integer()
                    .filter(|&a| a > 0)
                    .ok_or_else(|| fault(place, &label, "data: the datum's guest address in this build"))?;
                (NamedKind::Data, a.unsigned_abs())
            }
            (None, None, Some(f)) => {
                let o = f.as_integer().filter(|&o| o > 0 && o.unsigned_abs() <= FIELD_MAX).ok_or_else(|| {
                    fault(
                        place,
                        &label,
                        format!("field: the field's offset in its struct in this build, 1 to {FIELD_MAX:#x}"),
                    )
                })?;
                (NamedKind::Field, o.unsigned_abs())
            }
            _ => {
                return Err(fault(
                    place,
                    &label,
                    "one of fn (\"f_<address>\"), data (an address) or field (an offset)",
                ));
            }
        };
        out.push(Named { name: name.to_string(), kind, address });
    }
    Ok(out)
}

/// The names the game's Rust reads (`game/crates/game-core/src/locations.rs`): each `<ident> = "<name>",` line of its
/// `locations!` list, by its identifier. A name's identifier is the name with each dot an underscore.
pub fn game_list(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if !inside {
            inside = line.starts_with("locations! {");
            continue;
        }
        if line == "}" {
            break;
        }
        // (a trailing comment and the last line's missing comma are Rust's to allow: both taken)
        let line = line.split_once("//").map_or(line, |(code, _)| code.trim_end());
        let Some((id, rest)) = line.split_once(" = \"") else { continue };
        let Some(name) = rest.strip_suffix("\",").or_else(|| rest.strip_suffix('"')) else { continue };
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.contains('"') {
            out.insert(id.to_string(), name.to_string());
        }
    }
    out
}

/// Main's data in `image`: every address of its module that is not its code (its read-only data, data and bss).
pub fn main_data(image: &image::Image) -> Vec<Range<u64>> {
    let Some(m) = image.module("main") else { return Vec::new() };
    let whole = m.base..m.base.saturating_add(m.size);
    match m.text() {
        Some(code) => [whole.start..code.start.max(whole.start), code.end.min(whole.end)..whole.end]
            .into_iter()
            .filter(|r| !r.is_empty())
            .collect(),
        None => vec![whole],
    }
}

/// The faults of a build's named locations: a line each, naming the location; empty when every one holds.
/// `is_function`: whether the lift found a function there. `data`: main's data ([`main_data`]). `list`: the names the
/// game's Rust reads ([`game_list`]); `None` leaves that check out.
pub fn check_named(
    locs: &[Named],
    is_function: &dyn Fn(u64) -> bool,
    data: &[Range<u64>],
    list: Option<&BTreeMap<String, String>>,
) -> Vec<String> {
    let mut bad = Vec::new();
    for l in locs {
        if let Some(list) = list
            && list.get(&ident(&l.name)) != Some(&l.name)
        {
            bad.push(format!(
                "  {}: game/crates/game-core/src/locations.rs has no {} = \"{}\" line (the game would never read it)",
                l.name,
                ident(&l.name),
                l.name
            ));
        } else if l.kind == NamedKind::Function && !is_function(l.address) {
            bad.push(format!("  {}: f_{:08x} is not a function the lift found", l.name, l.address));
        } else if l.kind == NamedKind::Data && !data.iter().any(|r| r.contains(&l.address)) {
            bad.push(format!("  {}: {:#x} is not in main's data (read-only data, data or bss)", l.name, l.address));
        }
    }
    bad
}

/// `gen/locations.c`: `a64_locations_resolved`, the game module's (the runtime's `hos_locations_resolved`,
/// `host/game_host.h`, asks it through the module's table), the names, in name order, and each one's address. With none it answers none (NULL), and every location is 0 in the game.
pub fn locations_c(locs: &[Named]) -> String {
    let mut pairs: Vec<(&str, u64)> = locs.iter().map(|l| (l.name.as_str(), l.address)).collect();
    pairs.sort_unstable();
    let mut s = String::from(
        "/* Written by longshot-builder: the build's named locations, each one's guest address (game/sites/\n   \
         sites.toml's [[location]] tables, each one's builds entry for the build; game/crates/game-core's Location reads them\n   \
         through host_sys::locations). */\n\
         #include <stdint.h>\n\
         const char *const *a64_locations_resolved(const uint64_t **at);\n",
    );
    if pairs.is_empty() {
        s.push_str(
            "const char *const *a64_locations_resolved(const uint64_t **at) {\n    \
             /* (this build names none: every location is 0) */\n    \
             if (at) *at = 0;\n    return 0;\n}\n",
        );
        return s;
    }
    s.push_str("static const char *const names[] = {\n");
    for (n, _) in &pairs {
        let _ = writeln!(s, "    \"{n}\",");
    }
    s.push_str("    0,\n};\nstatic const uint64_t where[] = {\n");
    for (_, a) in &pairs {
        let _ = writeln!(s, "    {a:#x}ULL,");
    }
    s.push_str(
        "};\nconst char *const *a64_locations_resolved(const uint64_t **at) {\n    \
         if (at) *at = where;\n    return names;\n}\n",
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILD: &str = "00ff00ff00ff00ff00ff00ff00ff00ff00ff00ff";

    fn file(locations: &str) -> String {
        format!("format = 1\n\n{locations}")
    }

    /// `[[location]]` tables written as `function = ...` / `data = ...` lines, each made the build's entry.
    fn entries(text: &str) -> String {
        let key = &BUILD[..8];
        let mut out = String::new();
        for line in text.split_inclusive('\n') {
            match line.split_once(" = ") {
                Some(("function", v)) => out.push_str(&format!("builds.{key} = {{ fn = {} }}\n", v.trim())),
                Some(("data", v)) => out.push_str(&format!("builds.{key} = {{ data = {} }}\n", v.trim())),
                Some(("field", v)) => out.push_str(&format!("builds.{key} = {{ field = {} }}\n", v.trim())),
                _ => out.push_str(line),
            }
        }
        out
    }

    fn parsed(locations: &str) -> Result<Vec<Named>, TableError> {
        parse_named(&file(&entries(locations)), "game/sites/sites.toml", BUILD)
    }

    fn fails(locations: &str, words: &[&str]) {
        let e = parsed(locations).expect_err(locations).to_string();
        for w in words {
            assert!(e.contains(w), "{w:?} not in {e:?}");
        }
    }

    #[test]
    fn a_function_and_a_datum_in_the_files_order() {
        let locs = parsed(
            "[[location]]\nname = \"items.pouchAdd\"\nfunction = \"f_8112d570\"\n\
             [[location]]\nname = \"flags.manager\"\ndata = 0x84c9e180\n",
        )
        .unwrap();
        assert_eq!(
            locs,
            [
                Named { name: "items.pouchAdd".into(), kind: NamedKind::Function, address: 0x8112_d570 },
                Named { name: "flags.manager".into(), kind: NamedKind::Data, address: 0x84c9_e180 },
            ]
        );
        assert_eq!(parsed("").unwrap(), []);
    }

    /// A field's offset in one of the game's structs, by its name: a number where that build has it, never checked
    /// against the image as an address is; out of its range, or beside fn or data, a fault naming the location.
    #[test]
    fn a_fields_offset_by_its_name() {
        let locs = parsed("[[location]]\nname = \"actors.frozenDamage\"\nfield = 0x2bc\n").unwrap();
        assert_eq!(locs, [Named { name: "actors.frozenDamage".into(), kind: NamedKind::Field, address: 0x2bc }]);
        fails(
            "[[location]]\nname = \"a.b\"\nfield = 0\n",
            &["location a.b", "field: the field's offset", "1 to 0xfffff"],
        );
        fails("[[location]]\nname = \"a.b\"\nfield = 0x84c9e180\n", &["field: the field's offset"]);
        let both = format!("[[location]]\nname = \"a.b\"\nbuilds.{} = {{ data = 0x1000, field = 8 }}\n", &BUILD[..8]);
        let e = parse_named(&file(&both), "game/sites/sites.toml", BUILD).expect_err("both").to_string();
        assert!(e.contains("or field (an offset)"), "{e}");
        // (no image check: a field is no address, so neither \"not a function\" nor \"not in main's data\")
        let list: BTreeMap<String, String> = [("actors_frozenDamage".into(), "actors.frozenDamage".into())].into();
        assert_eq!(check_named(&locs, &|_| false, &[], Some(&list)), Vec::<String>::new());
    }

    #[test]
    fn each_rule_of_the_format() {
        fails("location = 1\n", &["array of tables"]);
        fails("[[location]]\nfunction = \"f_80001000\"\n", &["#1", "a name of dot-separated words"]);
        fails("[[location]]\nname = \"Bad\"\ndata = 1\n", &["location Bad", "dot-separated"]);
        fails("[[location]]\nname = \"a.b\"\n", &["location a.b", "builds"]);
        let both =
            format!("[[location]]\nname = \"a.b\"\nbuilds.{} = {{ fn = \"f_80001000\", data = 1 }}\n", &BUILD[..8]);
        let e = parse_named(&file(&both), "game/sites/sites.toml", BUILD).expect_err("both").to_string();
        assert!(e.contains("one of fn"), "{e}");
        fails("[[location]]\nname = \"a.b\"\nfunction = \"80001000\"\n", &["f_ and 8 hex digits"]);
        fails("[[location]]\nname = \"a.b\"\ndata = 0\n", &["the datum's guest address"]);
        fails("[[location]]\nname = \"a.b\"\ndata = \"0x10\"\n", &["the datum's guest address"]);
        fails("[[location]]\nname = \"a.b\"\ndata = 1\nsignature = \"d503201f\"\n", &["signature unknown"]);
        fails("[[location]]\nname = \"a.b\"\ndata = 1\n[[location]]\nname = \"a.b\"\ndata = 2\n", &["named twice"]);
        let other = file("[[location]]\nname = \"a.b\"\nbuilds.11ff00ff = { data = 1 }\n");
        assert_eq!(parse_named(&other, "x", BUILD).unwrap(), [], "another build's entry: not in this one");
    }

    #[test]
    fn the_games_list_is_its_macros_lines() {
        let text = "use x;\nlocations! {\n    // ---- the items\n    /// The pouch's add.\n    \
                    items_pouchAdd = \"items.pouchAdd\",\n    flags_manager = \"flags.manager\",\n}\n\
                    const NOT = \"inside\",\n";
        let list = game_list(text);
        assert_eq!(list.len(), 2);
        assert_eq!(list["items_pouchAdd"], "items.pouchAdd");
        assert_eq!(list["flags_manager"], "flags.manager");
        let text = "locations! {\n    a_b = \"a.b\", // (a note)\n    c_d = \"c.d\"\n}\n";
        let list = game_list(text);
        assert_eq!(
            (list["a_b"].as_str(), list["c_d"].as_str()),
            ("a.b", "c.d"),
            "a trailing note, a last line's comma"
        );
    }

    #[test]
    fn the_checks_name_each_location_at_fault() {
        let locs = parsed(
            "[[location]]\nname = \"a.fn\"\nfunction = \"f_80001000\"\n\
             [[location]]\nname = \"a.gone\"\nfunction = \"f_80002000\"\n\
             [[location]]\nname = \"a.datum\"\ndata = 0x80010000\n\
             [[location]]\nname = \"a.code\"\ndata = 0x80000010\n\
             [[location]]\nname = \"a.unread\"\ndata = 0x80010000\n",
        )
        .unwrap();
        let list: BTreeMap<String, String> =
            ["a.fn", "a.gone", "a.datum", "a.code"].iter().map(|n| (ident(n), (*n).to_string())).collect();
        let data = 0x8000_8000..0x8002_0000;
        let bad = check_named(&locs, &|a| a == 0x8000_1000, std::slice::from_ref(&data), Some(&list));
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(bad[0].contains("a.gone") && bad[0].contains("not a function the lift found"));
        assert!(bad[1].contains("a.code") && bad[1].contains("not in main's data"));
        assert!(bad[2].contains("a.unread") && bad[2].contains("locations.rs has no a_unread"));
        assert_eq!(check_named(&locs[..1], &|_| true, &[], None), Vec::<String>::new());
    }

    #[test]
    fn the_c_table_in_name_order_or_none() {
        let locs = [
            Named { name: "b.two".into(), kind: NamedKind::Data, address: 0x84c9_e180 },
            Named { name: "a.one".into(), kind: NamedKind::Function, address: 0x8112_d570 },
        ];
        let c = locations_c(&locs);
        let (a, b) = (c.find("\"a.one\"").unwrap(), c.find("\"b.two\"").unwrap());
        assert!(a < b, "{c}");
        let (x, y) = (c.find("0x8112d570ULL").unwrap(), c.find("0x84c9e180ULL").unwrap());
        assert!(x < y, "{c}");
        assert!(c.contains("*at = where;") && c.contains("return names;"));
        let none = locations_c(&[]);
        assert!(none.contains("a64_locations_resolved") && none.contains("return 0;") && !none.contains("names[]"));
    }
}
