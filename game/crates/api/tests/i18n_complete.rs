//! Every text a player sees has a translation in every language the game ships: the Insert menu's rows as the mods'
//! mod.toml declare them (label, help, choices, hints, the *When texts ...; a text of paragraphs a text each) in the menu
//! mod's strings/; the t("...") texts of the menu and Mods tab mods in their own strings/; the permissions' words
//! (game/modapi/schema/api.toml `told`, and the risk names) and the host's own rows of a mod's page (Sound volume, Open
//! debug page) in the Mods tab's; the engine's tr("...") texts
//! (game/crates/longshot-game) in game/strings. Left in English on purpose: NAMES, the developer tools' rows, the
//! cheats' place and item names, and the same word in the languages SAME_WORD lists.
mod common;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MODS: &str = "game/mods";
/// (the languages but English: vk_menu_i18n.cpp kLangs)
const LANGS: usize = 13;
const TEXT_FIELDS: [&str; 7] = ["label", "help", "confirm", "verb", "unit", "defaultText", "restartLabel"];
const LIST_FIELDS: [&str; 2] = ["options", "hints"];
const WHEN_FIELDS: [&str; 5] = ["hintWhen", "textWhen", "noteWhen", "lockedWhen", "restartWhen"];
/// Developer tools: their rows stay English.
const DEVELOPER_MODS: [&str; 3] = ["developer", "fps-counter", "mod-inspector"];
const DEVELOPER_TABS: [&str; 2] = ["debug", "recordings"];

/// Names: the same in every language.
const NAMES: [&str; 50] = [
    "A",
    "B",
    "X",
    "Y",
    "L",
    "R",
    "ZL",
    "ZR",
    "HDR",
    "V-Sync",
    "NVIDIA",
    "NVIDIA DLSS",
    "NVIDIA Reflex",
    "NGX",
    "Streamline",
    "AMD Anti-Lag 2",
    "AMD FSR 3.1",
    "MAKO Scaler",
    "AMD FSR 4",
    "Intel XeSS",
    "Snapdragon GSR 2",
    "DLSS 5",
    "DLSS FG",
    "DLSS FG (Streamline)",
    "FSR 3.1 FG",
    "FSR 4 FG",
    "CNN (E)",
    "CNN (F)",
    "FP16",
    "DualSense HD Haptics",
    "PlayStation 4",
    "PlayStation 5",
    "Steam Deck",
    "QWERTY",
    "AZERTY",
    "QWERTZ",
    "Dvorak",
    "Colemak",
    "Nintendo",
    "Switch",
    "Switch 2 Pro",
    "Xbox",
    "Catmull-Rom",
    "Lanczos",
    "zfast CRT",
    "Hyllian Fast",
    "PsychoV35",
    "Vanilla",
    "Longshot",
    "DLAA before the bloom",
];

/// Texts some languages write the same as English (their strings file leaves them out): the languages that may.
const SAME_WORD: [(&str, &[&str]); 21] = [
    ("Handheld", &["de", "nl"]),
    ("Microphone", &["fr"]),
    ("Minimum (4GB)", &["de", "nl"]),
    ("Minus", &["de", "pl"]),
    ("Mono", &["de", "es-419", "es", "fr", "it", "nl", "pl", "pt-BR"]),
    ("Native", &["fr", "nl"]),
    ("Normal", &["de", "es-419", "es", "fr", "pt-BR"]),
    ("Ocarina", &["es-419", "es", "fr", "it", "nl", "pt-BR"]),
    ("Per frame", &["nl"]),
    ("Plus", &["de", "fr", "nl", "pl"]),
    ("Preset %c (RX_VK_DLSS_PRESET)", &["de", "es-419", "es", "it", "nl", "pt-BR"]),
    ("Restart", &["pl"]),
    ("Standard", &["de", "fr", "it"]),
    ("Stereo", &["de", "it", "nl", "pl"]),
    ("Teleport", &["de", "nl", "pl"]),
    ("Transformer (K)", &["de", "es-419", "es", "fr", "it", "ja", "nl", "pl", "pt-BR", "zh-Hans", "zh-Hant"]),
    ("Transformer 2 (L)", &["de", "es-419", "es", "fr", "it", "ja", "nl", "pl", "pt-BR", "zh-Hans", "zh-Hant"]),
    ("Transformer 2 (M)", &["de", "es-419", "es", "fr", "it", "ja", "nl", "pl", "pt-BR", "zh-Hans", "zh-Hant"]),
    ("Ultra (16GB+)", &["de", "es-419", "es", "it", "nl", "pl", "pt-BR"]),
    ("Volume", &["fr", "it", "nl", "pt-BR"]),
    ("Xbox / PC", &["de", "es-419", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt-BR", "zh-Hans", "zh-Hant"]),
];

fn same_word(text: &str, lang: &str) -> bool {
    SAME_WORD.iter().any(|(t, langs)| *t == text && langs.contains(&lang))
}

const CONVERSION: &str = r"%[-+#0]*\d*(?:\.\d+)?[lhz]*[sducxgf%]";

/// Whether a text has words to translate (not "%dx%d", "4x" or " ms" alone).
fn wordy(text: &str) -> bool {
    let bare = Regex::new(CONVERSION).unwrap().replace_all(text, "");
    Regex::new(r"[A-Za-z]{2}").unwrap().is_match(&bare)
}

/// A text and, when it has paragraphs, each of them (the menu looks a paragraph up on its own).
fn paragraphs(text: &str) -> Vec<String> {
    let mut out = vec![text.to_owned()];
    if text.contains("\n\n") {
        out.extend(text.split("\n\n").map(str::to_owned));
    }
    out
}

/// {text: [where]}: every text of a shown row that is not a developer tool's.
fn row_texts() -> BTreeMap<String, Vec<String>> {
    // (the cheats' choices that are the game's own place and item names: Teleport's places and the inventory's rows)
    let named_choices = Regex::new(r"^(teleport_to|inv_.*)$").unwrap();
    let named_rows = Regex::new(r"^inv_").unwrap();
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (folder, m) in common::manifests() {
        if DEVELOPER_MODS.contains(&folder.as_str()) {
            continue;
        }
        for s in common::settings(&m) {
            let id = common::str_of(&s, "id").unwrap();
            let tab = s.get("place").and_then(|p| p.get("tab")).and_then(Value::as_str);
            if s.get("hidden") == Some(&Value::Bool(true)) || tab.is_some_and(|t| DEVELOPER_TABS.contains(&t)) {
                continue;
            }
            let mut texts: Vec<String> = TEXT_FIELDS
                .iter()
                .filter(|f| !(**f == "label" && named_rows.is_match(id)))
                .filter_map(|f| common::str_of(&s, f).map(str::to_owned))
                .collect();
            for h in s.get("headings").and_then(Value::as_array).into_iter().flatten() {
                texts.extend(common::str_of(h, "label").map(str::to_owned));
            }
            for f in LIST_FIELDS {
                if f == "options" && named_choices.is_match(id) {
                    continue;
                }
                texts.extend(
                    s.get(f)
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_owned)),
                );
            }
            for f in WHEN_FIELDS {
                let list: Vec<&Value> = match s.get(f) {
                    Some(Value::Array(a)) => a.iter().collect(),
                    Some(v @ Value::Object(_)) => vec![v],
                    _ => vec![],
                };
                texts.extend(list.into_iter().filter_map(|e| common::str_of(e, "text").map(str::to_owned)));
            }
            for t in texts {
                for p in paragraphs(&t) {
                    out.entry(p).or_default().push(format!("{folder} {id}"));
                }
            }
        }
    }
    out
}

/// The literal texts a source passes to `call` ("t", "tr"), "a" + "b" joined, escapes read.
fn string_literals(source: &str, call: &str) -> BTreeSet<String> {
    let source = Regex::new(r"\\\n\s*").unwrap().replace_all(source, "");
    let source = Regex::new(r#""\s*\+\s*""#).unwrap().replace_all(&source, "");
    Regex::new(&format!(r#"\b{call}\(\s*"((?:[^"\\\n]|\\.)*)""#))
        .unwrap()
        .captures_iter(&source)
        .map(|m| serde_json::from_str::<String>(&format!("\"{}\"", &m[1])).unwrap_or_else(|e| panic!("{}: {e}", &m[1])))
        .collect()
}

/// The files under a folder whose names contain `ext`, recursively, sorted.
fn files(dir: &str, ext: &str) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![common::root().join(dir)];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                todo.push(e.path());
            } else if e.file_name().to_string_lossy().contains(ext) {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

fn mod_t_texts(m: &str) -> BTreeSet<String> {
    files(&format!("{MODS}/{m}/src"), ".ts")
        .iter()
        .flat_map(|p| string_literals(&std::fs::read_to_string(p).unwrap(), "t"))
        .collect()
}

/// The permissions' words as the Mods tab shows them.
fn told_texts() -> BTreeSet<String> {
    fn walk(v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(t)) = o.get("told") {
                    out.insert(t.clone());
                }
                o.values().for_each(|x| walk(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let api = mod_manifest::to_value(common::read("game/modapi/schema/api.toml").as_bytes()).expect("api.toml");
    let mut out = BTreeSet::new();
    walk(&api, &mut out);
    out
}

/// ['text: languages'] of the texts some language of `folder`'s strings lacks.
fn missing(texts: &BTreeSet<String>, folder: &str, allowed: impl Fn(&str, &str) -> bool) -> Vec<String> {
    let tables = common::strings(folder, true);
    assert_eq!(tables.len(), LANGS, "{folder}: a language with no strings file");
    let mut out = Vec::new();
    for text in texts {
        let langs: Vec<&str> = tables
            .iter()
            .filter(|(lang, t)| !t.contains_key(text) && !allowed(text, lang))
            .map(|(l, _)| l.as_str())
            .collect();
        if !langs.is_empty() {
            out.push(format!("{text:?}: {}", langs.join(", ")));
        }
    }
    out
}

#[test]
fn rows_are_translated() {
    let texts: BTreeSet<String> =
        row_texts().into_keys().filter(|t| wordy(t) && !NAMES.contains(&t.as_str())).collect();
    let m = missing(&texts, "game/mods/menu/strings", same_word);
    assert!(
        m.is_empty(),
        "rows' texts with no translation (translate them in game/mods/menu/strings, or, for a name, put it on NAMES):\n{}",
        m.join("\n")
    );
}

#[test]
fn menu_and_mods_tab_texts_are_translated() {
    for m in ["menu", "mods-tab"] {
        let texts: BTreeSet<String> = mod_t_texts(m).into_iter().filter(|t| wordy(t)).collect();
        assert!(!texts.is_empty(), "{m}");
        let gaps = missing(&texts, &format!("{MODS}/{m}/strings"), same_word);
        assert!(gaps.is_empty(), "{m}: t() texts with no translation:\n{}", gaps.join("\n"));
    }
}

/// The host's own rows of a mod's page (Sound volume, Open debug page), which the Mods tab words in its own strings.
#[test]
fn host_rows_are_translated() {
    let texts: BTreeSet<String> =
        api::settings::service::host_rows().into_iter().flat_map(|s| [Some(s.label), s.help]).flatten().collect();
    assert_eq!(texts.len(), 4);
    let gaps = missing(&texts, "game/mods/mods-tab/strings", |_, _| false);
    assert!(gaps.is_empty(), "the host's rows with no translation in the Mods tab's strings:\n{}", gaps.join("\n"));
}

#[test]
fn permissions_are_translated() {
    let mut texts = told_texts();
    texts.extend(["low", "medium", "high", "unsafe"].map(str::to_owned));
    assert!(texts.len() > 40);
    let gaps = missing(&texts, "game/mods/mods-tab/strings", |_, _| false);
    assert!(gaps.is_empty(), "permissions' words with no translation in the Mods tab's strings:\n{}", gaps.join("\n"));
    // (and the Mods tab looks them up: a told text drawn as it comes is English in every language)
    let source = common::read("game/mods/mods-tab/src/main.tsx");
    assert!(!Regex::new(r"\{\s*\w+\.told\s*\|\|").unwrap().is_match(&source), "a permission's told drawn untranslated");
    assert!(
        !Regex::new(r">\s*\{\s*\w+\.risk\s*\}").unwrap().is_match(&source),
        "a permission's risk drawn untranslated"
    );
}

#[test]
fn engine_texts_are_translated() {
    let texts: BTreeSet<String> = files("game/crates/longshot-game/src", ".rs")
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .flat_map(|p| string_literals(&std::fs::read_to_string(p).unwrap(), "tr"))
        .collect();
    assert!(!texts.is_empty());
    let en: BTreeMap<String, String> = serde_json::from_str(&common::read("game/strings/en.json")).unwrap();
    let lacking: Vec<&String> = texts.iter().filter(|t| !en.contains_key(*t)).collect();
    assert!(lacking.is_empty(), "engine texts game/strings/en.json lacks: {lacking:?}");
    let gaps = missing(&en.into_keys().collect(), "game/strings", |_, _| false);
    assert!(gaps.is_empty(), "engine texts with no translation in game/strings:\n{}", gaps.join("\n"));
}

#[test]
fn lists_are_current() {
    let shown = row_texts();
    let stale: Vec<&str> = SAME_WORD.iter().map(|(t, _)| *t).filter(|t| !shown.contains_key(*t)).collect();
    assert!(stale.is_empty(), "SAME_WORD texts no row shows: {stale:?}");
    let names: Vec<&str> = NAMES.iter().copied().filter(|t| !shown.contains_key(*t)).collect();
    assert!(names.is_empty(), "NAMES no row shows: {names:?}");
    let tables = common::strings("game/mods/menu/strings", true);
    let translated: Vec<&str> =
        SAME_WORD.iter().map(|(t, _)| *t).filter(|t| tables.iter().all(|(_, table)| table.contains_key(*t))).collect();
    assert!(translated.is_empty(), "SAME_WORD texts every language translates now: {translated:?}");
}

#[test]
fn placeholders_kept() {
    // (the Mods tab's and the engine's strings: the menu's are its translations.test.ts's)
    let marks_re = Regex::new(&format!(r"\{{[!\w|]*\}}|<\w+>|{CONVERSION}")).unwrap();
    let marks = |s: &str| {
        let mut v: Vec<String> = marks_re.find_iter(s).map(|m| m.as_str().to_owned()).collect();
        v.sort();
        v
    };
    for folder in ["game/mods/mods-tab/strings", "game/strings"] {
        for (lang, table) in common::strings(folder, true) {
            for (en, text) in table {
                assert!(!text.is_empty(), "{folder} {lang}: {en:?} is empty");
                assert_eq!(marks(&en), marks(&text), "{folder} {lang}: {en:?}");
            }
        }
    }
}
