use super::*;

/// A synthetic progress.sav (no game data): header, a Bool section, an Enum section, the key section's entry, then the
/// 64-bit key list.
fn save(flags: &[(u32, u32)], quests: &[(u32, u32)], keys: &[u64]) -> Vec<u8> {
    let mut table = vec![(0, 0)];
    table.extend(flags);
    table.push((0, 6));
    table.extend(quests);
    table.extend([(0, KEYS_SECTION), (KEYS_ENTRY, 0)]);
    let end = 0x20 + table.len() * 8;
    let mut d = vec![0u8; 0x20];
    d[..4].copy_from_slice(&MAGIC.to_le_bytes());
    d[8..12].copy_from_slice(&(end as u32).to_le_bytes());
    for (h, v) in table {
        d.extend(h.to_le_bytes());
        d.extend(if h == KEYS_ENTRY { end as u32 } else { v }.to_le_bytes());
    }
    for k in keys.iter().chain([&0]) {
        d.extend(k.to_le_bytes());
    }
    d
}

/// The shipped catalogue, its references resolved against made-up placements (no game data).
fn shipped() -> Catalogue {
    let r = resolve(SOURCE, &test_placements(SOURCE));
    assert!(r.unresolved.is_empty(), "{:?}", r.unresolved);
    Catalogue::read(&r.text).unwrap()
}

/// One catalogue line (chapter 0, a place, a test, its needs and its effects), read as Longshot reads it.
fn line(test: &str, needs: &str, effects: &str) -> Item {
    let text = format!("#chapter\t0\nchest.field.l\t0\tField\tField\tchest\titem\t{test}\t{needs}\t{effects}\n");
    Catalogue::read(&text).unwrap().items.remove(0)
}

#[test]
fn the_hash_is_murmur3_x86_32_with_seed_0() {
    assert_eq!(hash(b""), 0);
    assert_eq!(hash(b"hello"), 0x248b_fa47);
    assert_eq!(hash(b"The quick brown fox jumps over the lazy dog"), 0x2e4f_f723);
}

#[test]
fn the_built_in_catalogue_reads() {
    let c = shipped();
    assert!(c.chapters >= 11 && c.items.len() > 400);
    assert!(c.items.iter().all(|i| i.chapter < c.chapters));
    assert!(c.hashes.len() > 300 && c.keys.len() > 200, "{} flags, {} keys", c.hashes.len(), c.keys.len());
}

/// Every line, chapter, area, kind and reward has its name in each language; every language has every English key, non-empty.
#[test]
fn every_text_of_the_built_in_catalogue_is_written() {
    let c = shipped();
    let keys = c
        .items
        .iter()
        .map(|i| i.id.clone())
        .chain((0..c.chapters).map(|n| format!("chapter.{n}")))
        .chain(c.places.iter().chain(c.items.iter().map(|i| &i.place)).map(|p| format!("place.{p}")))
        .chain(AREA_ORDER.iter().map(|a| format!("place.{a}")))
        .chain(KINDS.iter().map(|k| format!("kind.{}", k.0)))
        .chain(REWARDS.iter().map(|r| format!("reward.{}", r.0)))
        .chain(NEEDS_WORDS.iter().map(|w| format!("needs.{w}")));
    for k in keys {
        for (n, l) in LANGUAGES.iter().enumerate() {
            assert!(STRINGS[n].get(&k).is_some_and(|t| !t.is_empty()), "{k} in {l}");
        }
    }
    for (n, l) in LANGUAGES.iter().enumerate().skip(1) {
        assert!(STRINGS[n].keys().all(|k| STRINGS[0].contains_key(k)), "a {l} key English lacks");
        assert!(STRINGS[0].keys().all(|k| STRINGS[n].get(k).is_some_and(|t| !t.is_empty())), "a {l} text is missing");
    }
    let id = &c.items[0].id;
    assert_eq!(text("fr-CA", id), text("fr", id), "a language's part before -");
    assert_eq!(text("es-419", id), text("es", id), "a language's part before -");
    assert_eq!(text("ja", id), text("en", id), "a language without its texts: English");
    assert_eq!(text("en", "no.such.key"), None);
}

/// A heart line has a reward text of its own exactly when it is a Heart Container (its effects give a container): the
/// Progress mod's rule for its group of bosses, the Pieces of Heart saying what they give by their kind.
#[test]
fn a_heart_line_has_a_reward_text_when_it_is_a_heart_container() {
    let c = shipped();
    let mut containers = 0;
    for i in c.items.iter().filter(|i| i.kind == "heart") {
        let container = i.effects.split(';').any(|op| op.trim().starts_with("container "));
        containers += usize::from(container);
        for (n, l) in LANGUAGES.iter().enumerate() {
            assert_eq!(STRINGS[n].contains_key(&format!("{}.reward", i.id)), container, "{} in {l}", i.id);
        }
    }
    assert_eq!(containers, 8, "a boss's each");
}

/// The names of the kinds a list says by its icon and group are short ("Cliff Chest", not "Piece of Heart: Cliff
/// Chest"), and each such kind has its word (`named.<kind>`) for where a name shows alone: a name never starts with it,
/// so the word and the name never say it twice. The Skulltula House's rewards (quests) alike.
#[test]
fn the_short_names_never_repeat_their_kinds_word() {
    let c = shipped();
    let en = &STRINGS[0];
    for i in &c.items {
        let house = i.kind == "quest" && i.id.split('.').nth(2).is_some_and(|n| n.starts_with("skulltula_house"));
        let named = if house {
            "skulltula_house"
        } else if en.contains_key(&format!("{}.reward", i.id)) && i.kind == "heart" {
            "boss"
        } else {
            &i.kind
        };
        let key = format!("named.{named}");
        if !en.contains_key(&key) {
            continue;
        }
        for (n, l) in LANGUAGES.iter().enumerate() {
            let strings = &STRINGS[n];
            let word = &strings[&key];
            let name = strings[&i.id].to_lowercase();
            assert!(!name.starts_with(&word.to_lowercase()), "{} in {l}: {name:?} says its kind ({word})", i.id);
            assert!(
                !name.is_empty() && strings[&i.id].chars().next().is_some_and(|ch| !ch.is_lowercase()),
                "{} in {l}: a capital",
                i.id
            );
        }
    }
    for k in ["chest", "boss", "heart", "fairy", "bean", "skulltula", "skulltula_house", "trade"] {
        let key = format!("named.{k}");
        assert!(STRINGS.iter().all(|s| s.contains_key(&key)), "{key}");
    }
}

/// A line shows under its area's name (the Progress window's lists, the side panel, the launcher's page) or by its spot
/// (the labels in the world), its detail under its name: a name never says its area again ("Lost Woods, bridge" was a
/// bean spot's), nor a short form of it ("Kakariko Shooting Gallery"), nor does a detail start by saying the name or the
/// area once more, then a comma or a colon (a start that says more of the place stays: "Central hall with the four
/// torches" for the Hall). A line listed under Story, Side quests or Trades shows with no area above it: its detail may
/// say where, never its name again.
#[test]
fn a_name_and_its_detail_never_say_its_area_or_its_name_again() {
    // (an area's short forms, in each language, as names said them)
    const SHORT: [(&str, [&str; 3]); 3] = [
        ("KakarikoVillage", ["kakariko", "cocorico", "kakariko"]),
        ("Market", ["castle town", "citadelle", "ciudadela"]),
        ("HountedWasteland", ["haunted wasteland", "désert hanté", "desierto encantado"]),
    ];
    let c = shipped();
    for i in &c.items {
        let apart = ["Story", "SideQuests", "TradingSequence"].contains(&&*i.place);
        for (n, l) in LANGUAGES.iter().enumerate() {
            let s = &STRINGS[n];
            let Some(name) = s.get(&i.id) else { continue };
            let name = name.to_lowercase();
            let area = s.get(&format!("place.{}", i.place)).filter(|_| !apart).map(|a| a.to_lowercase());
            let short = SHORT.iter().filter(|(k, _)| *k == i.place).map(|(_, w)| w[n]);
            for said in area.iter().map(String::as_str).chain(short) {
                assert!(!name.contains(said), "{} in {l}: {name:?} says its area ({said:?})", i.id);
            }
            let detail = s.get(&format!("{}.detail", i.id)).map(|d| d.to_lowercase()).unwrap_or_default();
            for said in std::iter::once(&name).chain(area.as_ref()) {
                let again = detail.strip_prefix(said.as_str()).map(str::trim_start);
                assert!(
                    !again.is_some_and(|r| r.starts_with([',', ':', ';'])),
                    "{} in {l}: its detail says {said:?} again",
                    i.id
                );
            }
        }
    }
}

/// A list shows its lines' icons and names, kind by kind, a line's detail only once it is chosen: two lines of a kind in
/// one list (the story's, or an area's: the Progress window's, its Map tab's and the launcher's) never have the same
/// name, in any language. Borrowing a mask at the Happy Mask Shop and paying for it both read "Keaton Mask", as if the
/// mask counted twice.
#[test]
fn two_lines_of_a_kind_in_a_list_never_have_the_same_name() {
    let c = shipped();
    let mut same = Vec::new();
    for (n, l) in LANGUAGES.iter().enumerate() {
        let mut named = HashMap::new();
        for i in &c.items {
            let list = if i.place == "Story" { &i.place } else { &i.area };
            let name = &STRINGS[n][&i.id];
            if let Some(other) = named.insert((list, &i.kind, name.to_lowercase()), &i.id) {
                same.push(format!("{l}: {name:?} in {list}: {other} and {}", i.id));
            }
        }
    }
    assert!(same.is_empty(), "lines a list shows alike:\n{}", same.join("\n"));
}

/// The corner panel shows a hint on one line of 278 px (companions.tsx) and cuts the rest: what a player misses must not
/// be what is cut. A limit in characters is a heuristic, not a width: the hints of this length, measured in the panel's
/// font, fit. What a hint has no room for goes in the detail.
#[test]
fn every_hint_has_at_most_43_characters() {
    for (n, l) in LANGUAGES.iter().enumerate() {
        for (key, hint) in STRINGS[n].iter().filter(|(k, _)| k.ends_with(".needs")) {
            assert!(hint.chars().count() <= 43, "{key} in {l}: {hint:?} is too long");
        }
    }
}

/// The kinds, rewards and areas are API too, in the order the Progress lists show them (the launcher's page takes it
/// from the game), with the names it showed.
#[test]
fn the_kinds_rewards_and_areas_keep_their_order_and_names() {
    let kinds: Vec<&str> = KINDS.iter().map(|k| k.0).collect();
    let rewards: Vec<&str> = REWARDS.iter().map(|r| r.0).collect();
    assert_eq!(kinds, ["story", "quest", "minigame", "trade", "chest", "heart", "fairy", "bean", "poe", "skulltula"]);
    assert_eq!(rewards, ["item", "heart", "skulltula", "fairy", "rupees", "dungeon", "upgrade", "other"]);
    assert_eq!(REWARD_IN_NAME, ["heart", "skulltula", "fairy", "bean", "poe"]);
    assert_eq!(NEEDS_WORDS, ["adult_only", "child_only", "adult_has", "adult", "child", "or"]);
    assert_eq!(
        AREA_ORDER.join(" "),
        "KokiriForest InsideTheDekuTree LostWood SacredForestMeadow HyruleField LonLonRanch Market HyruleCastle \
         KakarikoVillage Graveyard DeathMountainTrail GoronCity DodongoCavern DeathMountainCrater ZoraRiver ZoraDomain \
         ZoraFountain InsideJabuJabuBelly LakeHylia TimeTemple ForestTemple FireTemple IceCavern WaterTemple \
         BottomOfTheWell ShadowTemple GerudoValley GerudoFortress GerudoTrainingGround HountedWasteland DesertColossus \
         SpiritTemple GanonCastle InsideGanonCastle BossRush"
    );
    let names = |prefix: &str, keys: &[&str], language: &str| -> Vec<&'static str> {
        keys.iter().map(|k| text(language, &format!("{prefix}.{k}")).unwrap_or("")).collect()
    };
    // (the English labels the crate keeps beside them are the same texts)
    assert_eq!(names("kind", &kinds, "en"), KINDS.iter().map(|k| k.1).collect::<Vec<_>>());
    assert_eq!(names("reward", &rewards, "en"), REWARDS.iter().map(|r| r.1).collect::<Vec<_>>());
    assert_eq!(
        names("kind", &kinds, "en"),
        [
            "Story",
            "Side quests",
            "Minigames",
            "Trades",
            "Chests",
            "Pieces of Heart and containers",
            "Great Fairies",
            "Magic beans",
            "Big Poes",
            "Gold Skulltulas"
        ]
    );
    assert_eq!(
        names("reward", &rewards, "en"),
        [
            "One-off items",
            "Pieces of Heart and containers",
            "Gold Skulltulas",
            "Great Fairy gifts",
            "Rupees",
            "Keys and dungeon items",
            "Ammo and upgrades",
            "Everything else"
        ]
    );
    assert_eq!(names("reward", &rewards, "fr")[7], "Tout le reste");
    assert_eq!(text("fr", "needs.or"), Some("ou"));
    assert_eq!(names("reward", &rewards, "es")[7], "Todo lo demás");
    assert_eq!(text("es", "needs.or"), Some("o"));
    assert!(text("en", "needs.adult_only").is_some_and(|w| w.split('|').any(|i| i == "hookshot")));
}

/// A caption's scene gives the area the save was made in.
#[test]
fn a_caption_tells_the_area_of_its_save() {
    let mut d = vec![0u8; 2000];
    d[..4].copy_from_slice(&[4, 3, 2, 1]);
    d[684..684 + 25].copy_from_slice(b"Graveyard/Graveyard_Child");
    d[748..748 + 15].copy_from_slice(b"Graveyard_Child");
    assert_eq!(caption_area(&d).as_deref(), Some("Graveyard"));
    assert_eq!(caption_area(&d[..CAPTION_READ]).as_deref(), Some("Graveyard"), "what is read of it");
    assert_eq!(caption_area(&d[..800]), None, "cut short, its scene whole: the host reads no caption there either");
    assert_eq!(caption_area(&d[..CAPTION_READ - 1]), None, "a byte short of the host's header");
    let mut other = d.clone();
    other[0] = 5;
    assert_eq!(caption_area(&other), None, "another layout");
    other = d.clone();
    other[690] = 0xc3;
    assert_eq!(caption_area(&other), None, "not text");
    other = d.clone();
    other[750] = 0x01;
    assert_eq!(caption_area(&other), None, "the map's name not text: the host's check too");
    d[684..748].fill(0);
    assert_eq!(caption_area(&d), None, "no scene");
}

/// The ids are API: kind.area.name, each once, and the first lines' as shipped (a renamed id breaks the mods and the
/// saved achievements that name it).
#[test]
fn the_built_in_ids_are_named_and_stable() {
    let c = shipped();
    assert_eq!(c.items[0].id, "story.kokiri_forest.link_wakes_up");
    assert!(c.line("chest.shadow_temple.invisible_floormaster_chest").is_some());
    assert!(c.line("skulltula.zora_river.behind_the_rocks_at_the_rivers_end").is_some());
    for i in &c.items {
        assert!(i.id.starts_with(&format!("{}.", i.kind)), "{}", i.id);
    }
}

/// Gerudo Valley's Song of Storms grotto is in both ages' maps, its invisible chest with a flag in each, but past the
/// bridge a child cannot cross: one line, its needs the adult's, done by either age's flag. Two lines, the child's stayed
/// feasible once the chest was opened as an adult, and could never be done.
#[test]
fn the_gerudo_valley_storms_grotto_invisible_chest_is_one_line_done_by_either_ages_flag() {
    let c = shipped();
    let id = "chest.gerudo_valley.song_of_storms_grotto_invisible_chest";
    assert!(c.items.iter().all(|i| i.id != format!("{id}_child")), "a line of its own for the child's chest");
    let i = c.items.iter().find(|i| i.id == format!("{id}_adult")).unwrap();
    // each age's chest flag from the placements, not from the line itself
    let placements = test_placements(SOURCE);
    let flag = |map: &str| {
        let ids = &placements[&(map.to_owned(), "Obj_TBox_GlassTruth_A_01".to_owned())];
        assert_eq!(ids.len(), 1, "{map}");
        hash(format!("IsTreasureBoxOpen.{}", ids[0]).as_bytes())
    };
    let (adult, child) = (flag("GerudoValley_Adult"), flag("GerudoValley_Child"));
    assert_ne!(adult, child);
    for (age, f) in [("adult", adult), ("child", child)] {
        assert!(i.done(&Save::read(&save(&[(f, 1)], &[], &[])).unwrap()), "opened as {age}: {}", i.test_text);
    }
    assert!(!i.done(&Save::read(&save(&[], &[], &[])).unwrap()), "not opened");
}

/// The last two story lines on a save that finished the game: the game keeps `IsGameClear` but not always their steps
/// (a save written after the credits can have them back before Complete), so each is done by its step or by the game
/// finished. Reported on a finished save, the tapestry whole, that showed both left.
#[test]
fn the_last_story_lines_are_done_on_a_save_that_finished_the_game() {
    let c = shipped();
    let clear = hash(b"IsGameClear");
    for (id, step) in [
        ("story.inside_ganon_castle.light_and_darkness", "Step_Defeat_Ganon"),
        ("story.inside_ganon_castle.escaping_ganondorfs_collapsing_castle", "Step_EscapeFromCrumblingGanonCastle"),
    ] {
        let i = c.line(id).unwrap().1;
        assert!(i.done(&Save::read(&save(&[(clear, 1)], &[], &[])).unwrap()), "game finished: {}", i.test_text);
        let complete = save(&[], &[(hash(step.as_bytes()), hash(b"Complete"))], &[]);
        assert!(i.done(&Save::read(&complete).unwrap()), "its step complete: {}", i.test_text);
        assert!(!i.done(&Save::read(&save(&[(clear, 0)], &[], &[])).unwrap()), "neither: {}", i.test_text);
    }
}

/// The Hall of Fallen Foes' rest room chests close again each time the trials start, and the save keeps nothing of
/// one opened before: a line for them could only be done during a run. No line, and the Hall keeps its quest.
#[test]
fn the_hall_of_fallen_foes_rest_room_chests_have_no_line() {
    let c = shipped();
    assert!(c.items.iter().all(|i| !i.id.starts_with("chest.boss_rush.")), "a rest room chest's line");
    assert!(c.items.iter().any(|i| i.area == "BossRush"), "the Hall's quest gone");
}

#[test]
fn a_catalogue_with_a_bad_id_kind_or_reward_does_not_read() {
    let read = |l: &str| Catalogue::read(&format!("#chapter\t0\n{l}\n")).map(|_| ()).map_err(|e| e.to_string());
    assert!(read("chest.field.a\t0\tField\tField\tchest\titem\tbool A 0\t\t").is_ok());
    assert!(read("Chest.field.a\t0\tField\tField\tchest\titem\tbool A 0\t\t").is_err(), "upper case");
    assert!(read("chest.a\t0\tField\tField\tchest\titem\tbool A 0\t\t").is_err(), "two parts");
    assert!(read("heart.field.a\t0\tField\tField\tchest\titem\tbool A 0\t\t").is_err(), "not the id's kind");
    assert!(read("chest.field.a\t0\tField\tField\tchest\tgold\tbool A 0\t\t").is_err(), "no such reward");
    assert!(read("chest.field.a\t1\tField\tField\tchest\titem\tbool A 0\t\t").is_err(), "no chapter 1");
    let twice = "chest.field.a\t0\tField\tField\tchest\titem\tbool A 0\t\t";
    assert!(read(&format!("{twice}\n{twice}")).is_err(), "an id twice");
}

#[test]
fn a_lines_state_and_the_places_and_values_it_reads() {
    let (sword, chest) = (hash(b"IsGet.Weapon_Sword"), hash(b"IsTreasureBoxOpen.1234"));
    let l = line("bool IsTreasureBoxOpen.1234 0/gs 100", "bool IsGet.Weapon_Sword 0", "");
    assert_eq!(l.placements, [1234, 100, 102], "a chest's id, a Gold Skulltula's two");
    assert_eq!(line("not key 7", "", "").placements, Vec::<u64>::new(), "no place under not");
    assert_eq!(line("bool IsPlantedMagicBean_SmallFarm.56 0", "", "").placements, [56], "a bean soil's id");
    let with = |flags: &[(u32, u32)], keys: &[u64]| Save::read(&save(flags, &[], keys)).unwrap();
    assert_eq!(l.state(&with(&[(sword, 0), (chest, 0)], &[])), State::Locked);
    assert_eq!(l.state(&with(&[(sword, 1), (chest, 0)], &[])), State::Available);
    assert_eq!(l.state(&with(&[(sword, 0), (chest, 0)], &[102])), State::Done, "done, its needs not met: done");
    let c =
        Catalogue::read("#chapter\t0\nchest.field.a\t0\tField\tField\tchest\titem\tgs 100/bool B 0\tnot min C 0 3\t\n")
            .unwrap();
    assert_eq!((c.hashes.len(), c.keys.as_slice()), (2, &[100u64, 102][..]));
    assert_eq!(c.items[0].needs_text, [[["not min C 0 3"]]]);
}

/// The shipped catalogue names its flags: no token in a test is a bare hash (a number past what a value holds).
#[test]
fn the_built_in_catalogue_names_its_flags() {
    let text = include_str!("../data/catalogue.tsv");
    for (n, l) in text.lines().enumerate().filter(|(_, l)| !l.starts_with('#') && !l.is_empty()) {
        let col: Vec<&str> = l.split('\t').collect();
        let tests = col[6].split('/').chain(col[7].split(['|', ';', '/']));
        for test in tests.map(|t| t.trim_start_matches("not ")) {
            if test.starts_with("key ") || test.starts_with("gs ") {
                continue;
            }
            for t in test.split(' ') {
                assert!(!t.parse::<u64>().is_ok_and(|v| v > 0xffff), "line {}: {t} in {test:?}", n + 1);
            }
        }
    }
}

/// The shipped catalogue holds no placement id (the game's data): its tests, needs and effects name placements by
/// reference only, each reference well formed, and the outline reads without the player's game.
#[test]
fn the_built_in_catalogue_holds_no_placement_id() {
    for (n, l) in SOURCE.lines().enumerate().filter(|(_, l)| !l.starts_with('#') && !l.is_empty()) {
        for c in l.split('\t').skip(6) {
            // (a whole word may be a 32-bit flag hash whose name is not known, as the bottles held; a placement id is
            // 64-bit, and never a key's, a Gold Skulltula's or a part of a flag name)
            let words: Vec<&str> = c.split(' ').collect();
            for (i, w) in words.iter().enumerate() {
                let hash = w.bytes().all(|b| b.is_ascii_digit())
                    && w.parse::<u32>().is_ok()
                    && !matches!(words.get(i.wrapping_sub(1)), Some(&"key" | &"gs"));
                let digits = w.split(|ch: char| !ch.is_ascii_digit()).map(str::len).max().unwrap_or(0);
                assert!(hash || digits < 9, "line {}: a number of {digits} digits in {c:?}", n + 1);
            }
            for s in c.split('@').skip(1) {
                assert!(reference(s).is_some(), "line {}: @{s}", n + 1);
            }
        }
    }
    assert!(references(SOURCE).len() > 100);
    let outline = OUTLINE.as_ref().unwrap();
    assert_eq!(outline.items.len(), shipped().items.len());
    assert!(outline.items.iter().any(|i| i.placements.is_empty() && i.effects.is_empty()), "nothing resolved");
}

/// A reference is resolved from the placements given: the only one, or the rank-th by id, plus an offset; one that is
/// not there (or ambiguous, without a rank) is 0, and its line loses its effects so it is never marked.
#[test]
fn a_reference_resolves_from_the_players_placements() {
    let placements: Placements =
        [(("Field".into(), "Chest".into()), vec![30, 10, 20, 10]), (("Field".into(), "Heart".into()), vec![7])].into();
    let text = "#chapter\t0\n\
                chest.field.a\t0\tField\tField\tchest\titem\tbool IsTreasureBoxOpen.@Field:Chest:2 0\t\tset IsTreasureBoxOpen.@Field:Chest:2 1\n\
                heart.field.b\t0\tField\tField\theart\theart\tkey @Field:Heart\tkey @Field:Chest:3\tkey @Field:Heart ; key @Field:Heart+2\n\
                heart.field.c\t0\tField\tField\theart\theart\tgs @Field:Heart-2\t\tkey @Field:Chest\n\
                heart.field.d\t0\tField\tField\theart\theart\tkey @Cave:Heart\t\tkey @Cave:Heart";
    assert_eq!(
        references(text),
        [("Cave".into(), "Heart".into()), ("Field".into(), "Chest".into()), ("Field".into(), "Heart".into())]
    );
    let r = resolve(text, &placements);
    let lines: Vec<Vec<&str>> = r.text.lines().skip(1).map(|l| l.split('\t').collect()).collect();
    assert_eq!(lines[0][6..], ["bool IsTreasureBoxOpen.20 0", "", "set IsTreasureBoxOpen.20 1"], "by id, the 2nd");
    assert_eq!(lines[1][6..], ["key 7", "key 30", "key 7 ; key 9"], "the only one; the 3rd; an offset");
    assert_eq!(lines[2][6..], ["never", "", ""], "Field:Chest has three: no rank, no id, the line unresolved");
    assert_eq!(lines[3][6..], ["never", "", ""], "a map the game lacks");
    assert_eq!(r.unresolved, ["@Cave:Heart", "@Field:Chest"]);
    let c = Catalogue::read(&r.text).unwrap();
    assert_eq!((c.items[0].placements.as_slice(), c.items[3].placements.as_slice()), (&[20u64][..], &[][..]));
    assert!(!c.items[3].can_mark() && c.items[1].can_mark());
    assert!(Catalogue::read(text).is_err(), "a text not resolved is refused, not read with its references hashed");
}

/// An `at` reference is a map point alone: when the game lacks it, the line keeps its test and effects, only without
/// a point.
#[test]
fn a_missing_at_anchor_leaves_the_line_done_and_markable() {
    let text = "#chapter\t0\n\
                heart.field.a\t0\tField\tField\theart\theart\tbool Flag_A 0/at @Cave:Anchor:2\t\tset Flag_A 1";
    let r = resolve(text, &HashMap::new());
    assert_eq!(r.unresolved, ["@Cave:Anchor:2"]);
    let c = Catalogue::read(&r.text).unwrap();
    let i = &c.items[0];
    assert!(i.placements.is_empty() && i.can_mark());
    let got = Save::read(&save(&[(hash(b"Flag_A"), 1)], &[], &[])).unwrap();
    assert!(i.done(&got), "a save that has the flag still counts");
}

/// A line one of whose references is missing is unresolved whole, as the Lost Woods bridge chest's two maps when the
/// game lacks one: never done through the alternative that resolved (nor through a `not`), never marked.
#[test]
fn a_line_with_one_reference_of_two_missing_is_never_done() {
    let placements: Placements = [(("Field".into(), "Chest".into()), vec![10])].into();
    let text = "#chapter\t0\n\
                chest.field.a\t0\tField\tField\tchest\titem\tbool IsTreasureBoxOpen.@Field:Chest 0/bool IsTreasureBoxOpen.@Cave:Chest 0\t\tset IsTreasureBoxOpen.@Field:Chest 1\n\
                chest.field.b\t0\tField\tField\tchest\titem\tnot bool IsTreasureBoxOpen.@Cave:Chest 0\t\t";
    let r = resolve(text, &placements);
    assert_eq!(r.unresolved, ["@Cave:Chest"]);
    let c = Catalogue::read(&r.text).unwrap();
    let opened = Save::read(&save(&[(hash(b"IsTreasureBoxOpen.10"), 1)], &[], &[])).unwrap();
    for i in &c.items {
        assert!(!i.done(&opened), "{}: {}", i.id, i.test_text);
        assert!(i.placements.is_empty() && !i.can_mark(), "{}", i.id);
    }
}

/// Every Piece of Heart line gives exactly one Piece of Heart when marked, minigame rewards included (Fishing Pond and
/// the Lab Diving Test are given by the minigame's code, not by a scene).
#[test]
fn each_piece_of_heart_line_gives_one_piece() {
    let c = shipped();
    // (a heart line with no reward text of its own: a Heart Container has one)
    let pieces: Vec<&Item> =
        c.items.iter().filter(|i| i.kind == "heart" && !STRINGS[0].contains_key(&format!("{}.reward", i.id))).collect();
    assert!(pieces.len() >= 36);
    for i in pieces {
        let n = i.effects.split(';').filter(|o| o.trim().starts_with("piece ")).count();
        assert_eq!(n, 1, "{}: {}", i.id, i.effects);
    }
}

#[test]
fn a_name_reads_as_its_hash() {
    let (chest, step, after) = (hash(b"IsGet.Obj_Example"), hash(b"Step_Example"), hash(b"Done"));
    let s = Save::read(&save(&[(chest, 1)], &[(step, after)], &[])).unwrap();
    assert!(line("bool IsGet.Obj_Example 0", "", "").done(&s));
    assert!(line("enum Step_Example Start Done", "", "").done(&s));
    assert!(!line("enum Step_Example Start Later", "", "").done(&s));
    assert!(line("bool 99 0", "", "").done(&Save::read(&save(&[(99, 1)], &[], &[])).unwrap()), "digits: a number");
}

#[test]
fn a_save_cut_short_or_in_another_format_does_not_read() {
    let d = save(&[(7, 1)], &[], &[5]);
    assert!(Save::read(&d).is_some());
    assert!(Save::read(&d[..d.len() - 4]).is_none(), "the key list must end with its 0");
    assert!(Save::read(b"not a save at all, not even close").is_none());
}

#[test]
fn a_flag_missing_from_the_save_reads_as_its_default_and_a_missing_key_as_not_done() {
    let s = Save::read(&save(&[], &[], &[])).unwrap();
    assert!(!line("bool Missing 0", "", "").done(&s));
    assert!(line("bool Missing 1", "", "").done(&s));
    assert!(!line("key 12345678901234", "", "").done(&s));
}

#[test]
fn completing_a_line_writes_what_the_game_gives() {
    // a chest (its flag), a bag held (wallet 200), a counter, the rupees, a key, and the heart fields
    let (chest, wallet, wallet_big, bombs, rupees, pieces, life, max) = (1, 2, 3, 4, 5, 6, 7, 8);
    let d = save(
        &[(chest, 0), (wallet, 1), (wallet_big, 0), (bombs, 18), (rupees, 190), (pieces, 3), (life, 20), (max, 24)],
        &[],
        &[9],
    );
    let read = |d: &[u8]| Save::read(d).unwrap();
    let l = line(
        &format!("bool {chest} 0"),
        "",
        &format!(
            "set {chest} 1 ; stock {rupees} 20 bag:{wallet}=200,{wallet_big}=500|base:99 ; stock {bombs} 5 max:20 ; \
             key 5 ; piece {pieces} {life} {max}"
        ),
    );
    let s = read(&complete(&d, &l).unwrap());
    assert!(l.done(&s));
    assert_eq!(s.values[&rupees], 200, "the wallet held caps the rupees");
    assert_eq!(s.values[&bombs], 20, "a counter stops at its cap");
    assert_eq!(
        (s.values[&pieces], s.values[&max], s.values[&life]),
        (0, 28, 28),
        "four pieces make a heart, hearts full"
    );
    assert_eq!(s.keys, HashSet::from([5, 9]));
    // sorted in the file, as the game writes it (a key out of order is ignored when the game loads the save)
    let done = complete(&d, &l).unwrap();
    assert_eq!(key_list(&done, keys_start(&done).unwrap()).unwrap().0, [5, 9]);
    // done already: no going back, nothing written again
    assert!(complete(&complete(&d, &l).unwrap(), &l).is_err());
}

#[test]
fn completing_a_line_refuses_a_save_with_data_after_the_key_list() {
    let chest = 1;
    let l = line(&format!("bool {chest} 0"), "", &format!("set {chest} 1 ; key 5"));
    let d = save(&[(chest, 0)], &[], &[9]);
    assert!(complete(&d, &l).is_ok());
    // the list grows by a key: what follows it would move under any offset that pointed there
    let mut after = d.clone();
    after.extend([1u8; 8]);
    assert!(complete(&after, &l).is_err_and(|e| e.to_string().contains("after the key list")));
}

#[test]
fn completing_a_line_by_names_writes_the_named_fields() {
    let (chest, quest) = (hash(b"IsTreasureBoxOpen.Example"), hash(b"Step_Example"));
    let (start, done) = (hash(b"Start"), hash(b"Done"));
    let d = save(&[(chest, 0)], &[(quest, start)], &[]);
    let l = line(
        "bool IsTreasureBoxOpen.Example 0",
        "",
        "set IsTreasureBoxOpen.Example 1 ; step Step_Example Done Start,Done",
    );
    let s = Save::read(&complete(&d, &l).unwrap()).unwrap();
    assert_eq!((s.values[&chest], s.values[&quest]), (1, done));
}

#[test]
fn a_quest_moves_on_only_from_where_it_is_and_never_back() {
    let (step, flag, other) = (0x51, 0x52, 0x53);
    let (a, b, c, done) = (10, 11, 12, 13);
    let order = format!("{a},{b},{c},{done}");
    let effects = format!(
        "from {step} {b} {order} ; set {flag} 1 ; step {step} {b} {order} ; \
         from {step} {done} {order} ; set {other} 1 ; step {step} {done} {order}"
    );
    let l = line(&format!("enum {step} {a} {done}"), "", &effects);
    // the quest at step c already: what step b's scenes write is not written again, the rest is
    let d = save(&[(flag, 0), (other, 0)], &[(step, c)], &[]);
    let s = Save::read(&complete(&d, &l).unwrap()).unwrap();
    assert_eq!((s.values[&flag], s.values[&other], s.values[&step]), (0, 1, done));
}

/// A shipped line, its needs dropped, and a save holding every flag its effects name at 0 but `set`: the line's mark
/// read back as the save's values.
fn marked(id: &str, set: &[(&str, u32)]) -> Result<HashMap<u32, u32>> {
    let mut item = shipped().items.into_iter().find(|i| i.id == id).unwrap();
    item.needs.clear();
    let mut values: Vec<(u32, u32)> = item
        .effects
        .split([' ', ';', ',', ':', '&', '='])
        .filter(|t| t.contains('.') || t.contains('_') || t.bytes().all(|b| b.is_ascii_digit()) && t.len() > 3)
        .map(|t| (value(t).unwrap(), 0))
        .collect();
    values.sort_unstable();
    values.dedup();
    for (name, v) in set {
        let h = value(name).unwrap();
        values.iter_mut().find(|(k, _)| *k == h).unwrap().1 = *v;
    }
    Ok(Save::read(&complete(&save(&values, &[], &[]), &item)?).unwrap().values)
}

#[test]
fn a_bottle_reward_gives_a_bottle_in_the_first_free_slot() {
    let slot = |x: char, m: &str| value(&format!("PlayerStatus.AssignableItem.BottleInfo.Bottle{x}.{m}")).unwrap();
    let held = 0x8a5e_eacf;
    // no bottle yet: slot A takes it, empty, and the HUD's count reads 1
    let v = marked("minigame.kakariko_village.kakarikos_cucco_lady", &[]).unwrap();
    assert_eq!((v[&slot('A', "IsValid")], v[&slot('A', "BottleItem")], v[&held]), (1, hash(b"Empty"), 1));
    assert_eq!(v[&slot('B', "IsValid")], 0);
    // two held (one with a fairy): the third slot takes Talon's milk, the two others untouched
    let two = [
        ("PlayerStatus.AssignableItem.BottleInfo.BottleA.IsValid", 1),
        ("PlayerStatus.AssignableItem.BottleInfo.BottleA.BottleItem", hash(b"Fairy")),
        ("PlayerStatus.AssignableItem.BottleInfo.BottleB.IsValid", 1),
        ("2321476303", 2),
    ];
    let v = marked("minigame.lon_lon_ranch.talons_super_cuccos", &two).unwrap();
    assert_eq!((v[&slot('C', "IsValid")], v[&slot('C', "BottleItem")], v[&held]), (1, hash(b"MaxMilk"), 3));
    assert_eq!(v[&slot('A', "BottleItem")], hash(b"Fairy"));
    let v = marked("quest.market.potion_shop_empty_bottle", &two).unwrap();
    assert_eq!((v[&slot('C', "IsValid")], v[&slot('C', "BottleItem")]), (1, hash(b"Empty")));
    // every slot held: refused, rather than a bottle that does not show
    let all: Vec<(String, u32)> =
        "ABCDE".chars().map(|x| (format!("PlayerStatus.AssignableItem.BottleInfo.Bottle{x}.IsValid"), 1)).collect();
    let all: Vec<(&str, u32)> = all.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    assert!(marked("minigame.kakariko_village.kakarikos_cucco_lady", &all).is_err());
}

#[test]
fn a_bomb_bag_prize_gives_the_next_bag_and_fills_it() {
    let (small, medium, large) = ("IsGet.Item_BombBag_Small", "IsGet.Item_BombBag_Medium", "IsGet.Item_BombBag_Large");
    let (bombs, chus) =
        (value("PouchData.Item_Bomb.StockNum").unwrap(), value("PouchData.Item_Bombchu.StockNum").unwrap());
    let bags = |v: &HashMap<u32, u32>| [small, medium, large].map(|b| v[&value(b).unwrap()]);
    for id in ["minigame.goron_city.the_rolling_goron_bomb_bag", "minigame.market.bombchu_bowling_level_2"] {
        // the small bag: the medium one, its get event played, bombs filled to 30
        let v = marked(id, &[(small, 1), ("PouchData.Item_Bomb.StockNum", 5)]).unwrap();
        assert_eq!(bags(&v), [1, 1, 0], "{id}");
        assert_eq!(v[&value("HavePlayedGetEvent.Item_BombBag_Medium").unwrap()], 1, "{id}");
        assert_eq!((v[&bombs], v[&chus]), (30, 30), "{id}");
        // the medium bag: the large one, 40
        let v = marked(id, &[(small, 1), (medium, 1)]).unwrap();
        assert_eq!(bags(&v), [1, 1, 1], "{id}");
        assert_eq!(v[&value("HavePlayedGetEvent.Item_BombBag_Large").unwrap()], 1, "{id}");
        assert_eq!(v[&bombs], 40, "{id}");
    }
}

#[test]
fn a_line_not_feasible_or_without_effects_is_refused() {
    let (flag, need, bottle_ok, bottle) = (1, 2, 3, 4);
    let d = save(&[(flag, 0), (need, 0), (bottle_ok, 1), (bottle, 50)], &[], &[]);
    let needs = line(&format!("bool {flag} 0"), &format!("bool {need} 0"), &format!("set {flag} 1"));
    assert!(complete(&d, &needs).is_err(), "its needs are not met");
    let negated = line(&format!("bool {flag} 0"), &format!("not bool {need} 0"), &format!("set {flag} 1"));
    assert!(complete(&d, &negated).is_ok(), "\"not\" asks for something not done");
    assert!(complete(&d, &line(&format!("bool {flag} 0"), "", "")).is_err(), "no known effects");
    let poe = line(&format!("bool {flag} 0"), "", &format!("set {flag} 1 ; bottle {bottle_ok}:{bottle} 50 60"));
    let s = Save::read(&complete(&d, &poe).unwrap()).unwrap();
    assert_eq!(s.values[&bottle], 60, "the empty bottle filled");
    // no empty bottle: the line is still done (a Big Poe is sold, its bottle empties again), no bottle touched
    let full = save(&[(flag, 0), (bottle_ok, 1), (bottle, 60)], &[], &[]);
    let s = Save::read(&complete(&full, &poe).unwrap()).unwrap();
    assert_eq!((s.values[&flag], s.values[&bottle]), (1, 60));
}

#[test]
fn one_thing_kept_in_two_fields_is_done_by_either() {
    // the same chest seen from two maps: the game writes the field of the map it was opened from
    let (from_woods, from_forest) = (1, 2);
    let chest = line(&format!("bool {from_woods} 0/bool {from_forest} 0"), "", "");
    assert!(chest.done(&Save::read(&save(&[(from_woods, 0), (from_forest, 1)], &[], &[])).unwrap()));
    assert!(!chest.done(&Save::read(&save(&[(from_woods, 0), (from_forest, 0)], &[], &[])).unwrap()));
}

#[test]
fn a_line_is_feasible_when_one_path_meets_all_its_needs() {
    let (sword, boots, bow) = (1, 2, 3);
    let b = line("bool 10 0", &format!("bool {sword} 0;bool {boots} 0|bool {bow} 0"), "");
    let with = |flags: &[(u32, u32)]| Save::read(&save(flags, &[], &[])).unwrap();
    assert!(!b.feasible(&with(&[(sword, 1), (boots, 0), (bow, 0)])));
    assert!(b.feasible(&with(&[(sword, 1), (boots, 1), (bow, 0)])));
    assert!(b.feasible(&with(&[(sword, 0), (boots, 0), (bow, 1)])));
}

/// The windmill's Piece of Heart is on a platform reached by the exit of Dampé's race, which takes the Hookshot (or the
/// Longshot): an adult with neither has it locked, with either it is feasible.
#[test]
fn the_windmills_piece_of_heart_needs_the_hookshot_or_the_longshot() {
    let c = shipped();
    let (_, windmill) = c.line("heart.kakariko_village.windmill").unwrap();
    let (master, hook, long) =
        (hash(b"IsGet.Weapon_Sword_Master"), hash(b"IsGet.Item_Hookshot"), hash(b"IsGet.Item_Longshot"));
    let state = |flags: &[(u32, u32)]| windmill.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1)]), State::Locked, "an adult with neither item");
    assert_eq!(state(&[(master, 1), (hook, 1)]), State::Available, "with the Hookshot");
    assert_eq!(state(&[(master, 1), (long, 1)]), State::Available, "with the Longshot");
    assert_eq!(state(&[(hook, 1)]), State::Locked, "a child with the Hookshot");
}

/// The chest on the windmill's lookout is reached with the Longshot alone (found in play): an adult with the Hookshot
/// only still has it locked.
#[test]
fn the_windmills_top_chest_needs_the_longshot() {
    let c = shipped();
    let (_, chest) = c.line("chest.kakariko_village.kakariko_windmill_top_chest").unwrap();
    let (master, hook, long) =
        (hash(b"IsGet.Weapon_Sword_Master"), hash(b"IsGet.Item_Hookshot"), hash(b"IsGet.Item_Longshot"));
    let state = |flags: &[(u32, u32)]| chest.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1)]), State::Locked, "an adult with neither item");
    assert_eq!(state(&[(master, 1), (hook, 1)]), State::Locked, "with the Hookshot only");
    assert_eq!(state(&[(master, 1), (long, 1)]), State::Available, "with the Longshot");
    assert_eq!(state(&[(long, 1)]), State::Locked, "a child with the Longshot");
}

/// The chest of Lake Hylia's grotto appears once its three torches are lit (found in play), in the child's map as in
/// the adult's: either fire source makes it feasible, with no Master Sword; the Bow alone does not.
#[test]
fn the_lake_hylia_grottos_chest_needs_a_fire_source() {
    let c = shipped();
    let (_, chest) = c.line("chest.lake_hylia.grotto_chest").unwrap();
    let opened = hash(format!("IsTreasureBoxOpen.{}", placed("HyruleField_Adult:Obj_TBox_A_01_NoBake", 2)).as_bytes());
    let (master, bow, din, arrows) = (
        hash(b"IsGet.Weapon_Sword_Master"),
        hash(b"IsGet.Weapon_Range_Bow"),
        hash(b"IsGet.Item_DinFire"),
        hash(b"IsGet.Item_Arrow_Fire"),
    );
    let state = |flags: &[(u32, u32)]| chest.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1), (bow, 1)]), State::Locked, "without fire");
    assert_eq!(state(&[(din, 1)]), State::Available, "a child with Din's Fire");
    assert_eq!(state(&[(master, 1), (din, 1)]), State::Available, "an adult with Din's Fire");
    assert_eq!(state(&[(master, 1), (bow, 1), (arrows, 1)]), State::Available, "with Fire Arrows");
    assert_eq!(state(&[(opened, 1)]), State::Done, "opened");
}

/// A placement id [`test_placements`] gives a reference: `map:actor`'s rank-th.
fn placed(map_actor: &str, rank: u64) -> u64 {
    (u64::from(hash(map_actor.as_bytes())) << 16) + rank * 4
}

/// The save does not tell the ten Big Poes apart, so each line sits on a Big Poe of its own on the map (`at`), which
/// marks nothing done. The Giant's Knife is no part of the total.
#[test]
fn each_big_poe_has_its_own_place_on_the_map() {
    let c = shipped();
    assert!(c.line("quest.goron_city.giants_knife_medigoron").is_none(), "the Giant's Knife is not counted");
    let mut places = HashSet::new();
    for n in 1..=10u64 {
        let id = format!("poe.hyrule_field.big_poe_{n}");
        let (_, l) = c.line(&id).unwrap();
        assert_eq!(l.placements, [placed("HyruleField_Adult:Enemy_Poe_Big", n)], "{id}: its Big Poe");
        places.insert(l.placements[0]);
    }
    assert_eq!(places.len(), 10, "ten Big Poes, one each");
}

/// A Piece of Heart the save tells by a flag alone (a man, a Business Scrub, a minigame) has its place on the map: the
/// game's own `HeartPieceAnchor` of that flag (its `HeartPieceAnchor_GameDataPath`), and is done by the flag still.
#[test]
fn a_piece_of_heart_told_by_a_flag_alone_sits_on_the_games_anchor_of_it() {
    let c = shipped();
    for (id, flag, map, rank) in [
        (
            "heart.hyrule_field.field_business_scrub",
            "HyruleField_Enemy_Scrub_Business_HeartPiece_01",
            "HyruleField_Child",
            5,
        ),
        ("heart.market.richard_the_lost_dog", "SubEvent_FindRichard_GetHeartPiece", "Market_Child", 2),
        ("heart.kakariko_village.man_on_the_roof", "Npc_Hylia_001_IsGetHeartPiece", "KakarikoVillage_Adult", 2),
        (
            "heart.death_mountain_crater.crater_business_scrub",
            "DeathMountain_Enemy_Scrub_Business_HeartPiece_01",
            "DeathMountainCrater_Child",
            1,
        ),
        ("heart.goron_city.spinning_pot", "GoronLargePot_IsGetHeartPiece", "GoronCity_Child", 1),
        ("heart.lost_wood.skull_kids_gift", "Npc_SkullKid_Child_IsGetHeartPiece", "LostWood_Child", 1),
        ("heart.lost_wood.skull_kids_ocarina_game", "Minigame_SkullKidSession_IsGetHeartPiece", "LostWood_Child", 2),
        ("heart.lake_hylia.lab_diving_test", "Npc_Hylia_045_HasDived", "HyruleField_Adult", 1),
    ] {
        let (_, l) = c.line(id).unwrap();
        assert_eq!(l.placements, [placed(&format!("{map}:HeartPieceAnchor"), rank)], "{id}: its place");
        assert!(!l.done(&Save::read(&save(&[], &[], &[])).unwrap()), "{id}: not done");
        assert!(l.done(&Save::read(&save(&[(hash(flag.as_bytes()), 1)], &[], &[])).unwrap()), "{id}: done by its flag");
    }
}

/// Impa's house's Piece of Heart: a child reaches it from the roof, where Kaepora Gaebora carries him from Death
/// Mountain's entrance, past a rock bombs break (seen in play); an adult climbs the vines with a hookshot. Bombs come in
/// chapter 2, the line with them.
#[test]
fn impas_house_piece_of_heart_takes_bombs_as_a_child() {
    let c = shipped();
    let (_, l) = c.line("heart.kakariko_village.impas_house").unwrap();
    assert_eq!(l.chapter, 2, "with the bombs");
    let state = |flags: &[(u32, u32)]| l.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[]), State::Locked, "a child with no bombs");
    assert_eq!(state(&[(hash(b"IsGet.Item_BombBag_Small"), 1)]), State::Available, "with bombs");
    assert_eq!(
        state(&[(hash(b"IsGet.Item_Bombchu"), 1)]),
        State::Available,
        "with Bombchus, as the trail's other rocks"
    );
    let master = hash(b"IsGet.Weapon_Sword_Master");
    assert_eq!(state(&[(master, 1)]), State::Locked, "an adult with no hookshot");
    assert_eq!(
        state(&[(master, 1), (hash(b"IsGet.Item_Hookshot"), 1)]),
        State::Available,
        "an adult with the Hookshot"
    );
}

/// The Know-It-All Brothers' house's Gold Skulltula comes out at night (KokiriForest_Child's second Gold Skulltula), and no night
/// falls before Link has been to Hyrule Field once (seen in play): it takes that visit, in chapter 1, out of the forest.
#[test]
fn the_know_it_all_brothers_skulltula_waits_for_a_night_after_the_field() {
    let c = shipped();
    let (_, l) = c.line("skulltula.kokiri_forest.know_it_all_brothers_house").unwrap();
    assert_eq!(l.chapter, 1, "out of the forest");
    let state = |flags: &[(u32, u32)]| l.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[]), State::Locked, "before the field");
    assert_eq!(state(&[(hash(b"IsVisitLocation.HyruleField"), 1)]), State::Available, "once the field visited");
    // (the Princess's step marked in the launcher's Progress page sets the field's arrival, not its visit)
    assert_eq!(
        state(&[(hash(b"HyruleField_ArriveEntrance"), 1)]),
        State::Available,
        "the field's arrival set by a story step"
    );
}

/// Goron City's grotto brings out one chest of two, by the order its signs are cut (the event flow): one line, done
/// whichever chest is open, and it takes the Hookshot or the Longshot.
#[test]
fn goron_citys_grotto_is_one_line_done_by_either_chest() {
    let c = shipped();
    assert!(c.line("chest.goron_city.goron_city_grotto_chest_1").is_none(), "one line for the two chests");
    let (_, grotto) = c.line("chest.goron_city.goron_city_grotto_chest_2").unwrap();
    let chest =
        |rank| hash(format!("IsTreasureBoxOpen.{}", placed("GoronCity_Adult:Obj_TBox_A_01_NoBake", rank)).as_bytes());
    let (master, hook, long) =
        (hash(b"IsGet.Weapon_Sword_Master"), hash(b"IsGet.Item_Hookshot"), hash(b"IsGet.Item_Longshot"));
    let state = |flags: &[(u32, u32)]| grotto.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1)]), State::Locked, "an adult with neither hookshot");
    assert_eq!(state(&[(master, 1), (hook, 1)]), State::Available, "with the Hookshot");
    assert_eq!(state(&[(master, 1), (long, 1)]), State::Available, "with the Longshot");
    assert_eq!(state(&[(chest(1), 1)]), State::Done, "the Green Rupee chest");
    assert_eq!(state(&[(chest(2), 1)]), State::Done, "the Purple Rupee chest");
}

/// Five rewards sit behind a rock bombs do not break (Obj_BrokenRock_A_02, seen in play): each of their ways needs the
/// hammer alone, and the trail's Skulltula stays locked with bombs and opens with the hammer.
#[test]
fn the_hammer_only_rocks_need_the_hammer() {
    let c = shipped();
    for id in [
        "skulltula.death_mountain_trail.falling_rocks_path",
        "skulltula.death_mountain_trail.boulder_above_dodongo_cavern",
        "chest.gerudo_valley.gerudo_valley_chest",
        "fairy.death_mountain_crater.gift_of_doubled_magic",
        "chest.death_mountain_crater.dinolfos_grotto_chest",
    ] {
        let (_, l) = c.line(id).unwrap();
        assert!(
            l.needs_text.iter().all(|way| way.iter().any(|req| req == &["bool IsGet.Item_Hammer 0"])),
            "{id}: {:?}",
            l.needs_text
        );
    }
    let (_, gs) = c.line("skulltula.death_mountain_trail.falling_rocks_path").unwrap();
    let (master, bombs, hammer) =
        (hash(b"IsGet.Weapon_Sword_Master"), hash(b"IsGet.Item_BombBag_Small"), hash(b"IsGet.Item_Hammer"));
    let state = |flags: &[(u32, u32)]| gs.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1), (bombs, 1)]), State::Locked, "bombs alone");
    assert_eq!(state(&[(master, 1), (hammer, 1)]), State::Available, "the hammer");
}

/// The marsh grotto's Gold Skulltula is tied to the crate the Stone of Agony (the game's Echo Gem) finds, and that crate
/// holds it only once, as a child, the grotto's note was read and its wall Skulltula killed (the two switches the
/// adult map's logic for that crate reads): without any of them it stays locked.
#[test]
fn the_marsh_grottos_skulltula_needs_the_stone_of_agony_the_note_and_the_childs_kill() {
    let c = shipped();
    let (_, gs) = c.line("skulltula.hyrule_field.southeast_marsh_grotto").unwrap();
    let (master, bombs, stone, note, kill) = (
        hash(b"IsGet.Weapon_Sword_Master"),
        hash(b"IsGet.Item_BombBag_Small"),
        hash(b"IsGet.Item_AgonyStone"),
        hash(b"HaveReadHrlField_Note12_3"),
        hash(b"HaveReadHrlField_Note12_Enemy"),
    );
    let state = |flags: &[(u32, u32)]| gs.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1), (bombs, 1), (note, 1), (kill, 1)]), State::Locked, "without the Stone");
    assert_eq!(state(&[(master, 1), (bombs, 1), (stone, 1), (note, 1)]), State::Locked, "without the child's kill");
    assert_eq!(state(&[(master, 1), (bombs, 1), (stone, 1), (kill, 1)]), State::Locked, "without the note");
    assert_eq!(state(&[(master, 1), (bombs, 1), (stone, 1), (note, 1), (kill, 1)]), State::Available, "with all");
}

/// The Lost Woods' Skulltula near the theater is reached by the plant of the bean soil beside it (rank 1), not the
/// one by the bridge (rank 2).
#[test]
fn the_right_bean_soil_opens_the_lost_woods_skulltula() {
    let c = shipped();
    let (_, gs) = c.line("skulltula.lost_wood.bean_platform_near_the_theater").unwrap();
    let planted = |rank| {
        hash(format!("IsPlantedMagicBean_SmallFarm.{}", placed("LostWood_Adult:Obj_SmallFarm_A_01", rank)).as_bytes())
    };
    let master = hash(b"IsGet.Weapon_Sword_Master");
    let state = |flags: &[(u32, u32)]| gs.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1), (planted(2), 1)]), State::Locked, "the bridge's soil");
    assert_eq!(state(&[(master, 1), (planted(1), 1)]), State::Available, "its own soil");
}

/// The lab roof's Piece of Heart: with no bean planted, the Scarecrow Song's way takes the Longshot (the Hookshot does
/// not reach the scarecrow up there, seen in play); the bean planted by the lab is a way on its own.
#[test]
fn the_lab_roofs_scarecrow_way_takes_the_longshot() {
    let c = shipped();
    let (_, heart) = c.line("heart.lake_hylia.on_the_lab_roof").unwrap();
    let planted =
        hash(format!("IsPlantedMagicBean_SmallFarm.{}", placed("HyruleField_Adult:Obj_SmallFarm_A_01", 1)).as_bytes());
    let (master, song, hook, long) = (
        hash(b"IsGet.Weapon_Sword_Master"),
        hash(b"IsGet.Item_Melody_ScarecrowSong"),
        hash(b"IsGet.Item_Hookshot"),
        hash(b"IsGet.Item_Longshot"),
    );
    let state = |flags: &[(u32, u32)]| heart.state(&Save::read(&save(flags, &[], &[])).unwrap());
    assert_eq!(state(&[(master, 1), (song, 1), (hook, 1)]), State::Locked, "the song and the Hookshot");
    assert_eq!(state(&[(master, 1), (song, 1), (long, 1)]), State::Available, "the song and the Longshot");
    assert_eq!(state(&[(master, 1), (long, 1)]), State::Locked, "the Longshot without the song");
    assert_eq!(state(&[(master, 1), (planted, 1)]), State::Available, "the bean planted");
}

/// The Fire Temple's three-chest ledge and the climb before it are reached only from the scarecrow above the boulder
/// maze (the platform up to them has a wall that stops the hook from below): the Hookshot alone does not get there.
#[test]
fn the_fire_temples_three_chest_ledge_takes_the_scarecrow_song() {
    let c = shipped();
    let (master, song, hook, tunic) = (
        hash(b"IsGet.Weapon_Sword_Master"),
        hash(b"IsGet.Item_Melody_ScarecrowSong"),
        hash(b"IsGet.Item_Hookshot"),
        hash(b"IsGet.Armor_Adult_Goron"),
    );
    for id in [
        "skulltula.fire_temple.scarecrow_climb",
        "chest.fire_temple.purple_rupee_chest_on_the_three_chest_ledge",
        "chest.fire_temple.red_rupee_chest_on_the_three_chest_ledge_by_the_pillar",
        "chest.fire_temple.red_rupee_chest_on_the_three_chest_ledge_away_from_the_pillar",
    ] {
        let (_, line) = c.line(id).unwrap();
        let state = |flags: &[(u32, u32)]| line.state(&Save::read(&save(flags, &[], &[])).unwrap());
        assert_eq!(state(&[(master, 1), (hook, 1), (tunic, 1)]), State::Locked, "{id}: the Hookshot alone");
        assert_eq!(state(&[(master, 1), (hook, 1), (tunic, 1), (song, 1)]), State::Available, "{id}: with the song");
    }
}

#[test]
fn the_lens_of_truth_quest_is_done_once_the_lens_is_got() {
    // (the game sets the quest's Complete step from a trigger nothing drives: a player with the lens stays at Step07)
    let c = shipped();
    let (_, quest) = c.line("quest.bottom_of_the_well.getting_the_lenses_of_truth").unwrap();
    let (step, lens) = (hash(b"Step_SubEvent_GetGlassTruth"), hash(b"IsGet.Armor_GlassTruth"));
    let done =
        |flags: &[(u32, u32)], at: &[u8]| quest.done(&Save::read(&save(flags, &[(step, hash(at))], &[])).unwrap());
    assert!(done(&[(lens, 1)], b"Step07"), "the lens got, the quest left at its last step");
    assert!(!done(&[], b"Step07"), "the last step without the lens");
    assert!(done(&[], b"Complete"));
}

#[test]
fn each_step_of_biggorons_sword_waits_for_the_one_before_and_says_so() {
    // (each step takes the item the step before gave: its needs said only "as an adult", so a player could not tell
    // what each one waited for)
    let c = shipped();
    let steps = [
        ("kakariko_village.trade_1_of_12_pocket_egg", "Item_PocketEgg"),
        ("kakariko_village.trade_2_of_12_pocket_cucco", "Item_PocketCucco"),
        ("kakariko_village.trade_3_of_12_cojiro", "Item_CojiroCucco"),
        ("lost_wood.trade_4_of_12_odd_mushroom", "Item_OddMushroom"),
        ("kakariko_village.trade_5_of_12_odd_poultice", "Item_OddPowder"),
        ("lost_wood.trade_6_of_12_poachers_saw", "Item_PoacherSaw"),
        ("gerudo_valley.trade_7_of_12_broken_goron_sword", "Item_BrokenSword"),
        ("death_mountain_trail.trade_8_of_12_prescription", "Item_Prescription"),
        ("zora_domain.trade_9_of_12_eyeball_frog", "Item_EyeballFrog"),
        ("lake_hylia.trade_10_of_12_specialty_eye_drops", "Item_EyeDrop"),
        ("death_mountain_trail.trade_11_of_12_biggoron_receipt", "Item_ClaimCheck"),
        ("death_mountain_trail.trade_12_of_12_biggoron_sword", "Weapon_Sword_Biggoron"),
    ];
    let got = |item: &str| hash(format!("IsGet.{item}").as_bytes());
    // (all else a step takes: the Master Sword, the Longshot for the broken bridge, Blue Fire)
    let rest = [got("Weapon_Sword_Master"), got("Item_Longshot"), got("Item_Bottle_BlueFire")].map(|f| (f, 1));
    for (n, pair) in steps.windows(2).enumerate() {
        let [(before, item), (id, _)] = pair else { unreachable!() };
        let (_, l) = c.line(&format!("trade.{id}")).unwrap();
        let with = |more: &[(u32, u32)]| Save::read(&save(&[&rest[..], more].concat(), &[], &[])).unwrap();
        assert!(!l.feasible(&with(&[])), "step {}: without the step before's item", n + 2);
        assert!(l.feasible(&with(&[(got(item), 1)])), "step {}: with it", n + 2);
        for lang in ["en", "fr", "es"] {
            let (name, needs) =
                (text(lang, &format!("trade.{before}")).unwrap(), text(lang, &format!("trade.{id}.needs")));
            assert!(
                needs.is_some_and(|t| t.to_lowercase().contains(&name.to_lowercase())),
                "{lang}: step {} names {name}",
                n + 2
            );
        }
    }
    // (the quest ends at the sword: it waits for the receipt as the last step does, not only for an adult)
    let (_, quest) = c.line("quest.kakariko_village.from_a_pocket_egg_comes").unwrap();
    let with = |more: &[(u32, u32)]| Save::read(&save(&[&rest[..], more].concat(), &[], &[])).unwrap();
    assert!(!quest.feasible(&with(&[(got("Item_PocketCucco"), 1)])), "the quest: with the Pocket Cucco");
    assert!(quest.feasible(&with(&[(got("Item_ClaimCheck"), 1)])), "the quest: with the receipt");
    for lang in ["en", "fr", "es"] {
        let receipt = text(lang, "trade.death_mountain_trail.trade_11_of_12_biggoron_receipt").unwrap().to_lowercase();
        let needs = text(lang, "quest.kakariko_village.from_a_pocket_egg_comes.needs").unwrap().to_lowercase();
        assert!(needs.contains(&receipt), "{lang}: the quest names {receipt}");
        // (the Cucco Lady trades Cojiro only once Talon is awake: the game checks it on her side, so the step that
        // says to wake him is Cojiro's, not the Pocket Cucco's, which hatches by itself)
        let detail = |id: &str| text(lang, &format!("trade.kakariko_village.{id}.detail")).unwrap();
        assert!(detail("trade_3_of_12_cojiro").contains("Talon"), "{lang}: Cojiro says to wake Talon");
        assert!(!detail("trade_2_of_12_pocket_cucco").contains("Talon"), "{lang}: the Pocket Cucco hatches by itself");
    }
}

#[test]
fn the_boss_rush_says_to_start_it_from_the_gold_statue() {
    // (Npc_Dream_BossRush_Cleared is set only at the end of the run the gold statue starts: a player who beat each boss on
    // its own didn't get the line, its detail saying only to face them one after another)
    for (lang, statue) in [("en", "gold statue"), ("fr", "statue dorée"), ("es", "estatua dorada")] {
        let detail = text(lang, "quest.boss_rush.facing_all_the_bosses.detail").unwrap();
        assert!(detail.contains(statue), "{lang}: the Boss Rush names the {statue}: {detail}");
    }
}

#[test]
fn the_repaired_bridge_and_the_thawed_king_zora_open_their_trades() {
    let c = shipped();
    let with = |f: &[&[u8]]| Save::read(&save(&f.iter().map(|n| (hash(n), 1)).collect::<Vec<_>>(), &[], &[])).unwrap();
    let base: &[&[u8]] = &[b"IsGet.Weapon_Sword_Master", b"IsGet.Item_BrokenSword", b"IsGet.Item_PoacherSaw"];
    let (_, saw) = c.line("trade.gerudo_valley.trade_7_of_12_broken_goron_sword").unwrap();
    assert!(!saw.feasible(&with(base)), "no way over the broken bridge");
    assert!(saw.feasible(&with(&[base, &[b"IsGet.Item_Longshot"]].concat())));
    let mut bridge = Save::read(&save(
        &[(hash(b"IsGet.Weapon_Sword_Master"), 1), (hash(b"IsGet.Item_PoacherSaw"), 1)],
        &[(hash(b"Step_SageOfSpirit"), hash(b"Step05"))],
        &[],
    ))
    .unwrap();
    assert!(saw.feasible(&bridge), "the bridge repaired");
    bridge = with(base);
    assert!(!saw.feasible(&bridge));
    let (_, frog) = c.line("trade.zora_domain.trade_9_of_12_eyeball_frog").unwrap();
    let rest: &[&[u8]] = &[b"IsGet.Weapon_Sword_Master", b"IsGet.Item_Prescription"];
    assert!(!frog.feasible(&with(&[rest, &[b"IsGet.Item_Bottle"]].concat())), "a bottle alone: King Zora still frozen");
    assert!(frog.feasible(&with(&[rest, &[b"IsGet.Item_Bottle_BlueFire"]].concat())), "Blue Fire");
    assert!(frog.feasible(&with(&[rest, &[b"SageOfWater_Icedelete"]].concat())), "King Zora thawed already");
}

#[test]
fn a_silver_rock_or_block_waits_for_the_silver_gauntlets_not_the_goron_bracelet() {
    // (the Gerudo Valley grotto by the signboard is under a silver rock; the Spirit Temple's adult side is past a
    // silver block: a save with only the Goron Bracelet was told it could open their chests)
    let c = shipped();
    let flag = |name: &[u8]| hash(name);
    let base = [(flag(b"IsGet.Weapon_Sword_Master"), 1), (flag(b"IsGet.Item_Melody_SpiritRequiem"), 1)];
    let with = |more: &[(u32, u32)]| Save::read(&save(&[&base[..], more].concat(), &[], &[])).unwrap();
    for id in [
        "chest.gerudo_valley.octorok_grotto_chest",
        "chest.spirit_temple.corridor_invisible_chest_right",
        "chest.spirit_temple.corridor_invisible_chest_left",
        "chest.desert_colossus.mirror_shield_chest",
    ] {
        let (_, l) = c.line(id).unwrap();
        assert!(!l.feasible(&with(&[(flag(b"IsGet.Armor_Child_Gauntlet_Goron"), 1)])), "{id}: the bracelet alone");
        assert!(l.feasible(&with(&[(flag(b"IsGet.Armor_Adult_Gauntlet_Silver"), 1)])), "{id}: the silver gauntlets");
    }
}

#[test]
fn each_mask_is_borrowed_then_sold_then_paid_for_before_the_next() {
    // (the Happy Mask Salesman's steps, in the game's order: the shop open, then for each mask borrow, sell, pay)
    let c = shipped();
    let lines = [
        ("trade.market.happy_mask_shop_borrow_the_keaton_mask", "Step01_Hint"),
        ("trade.kakariko_village.trade_1_of_8_keaton_mask", "Step02"),
        ("trade.market.happy_mask_shop_pay_for_the_keaton_mask", "UntilRentMaskOfSkull"),
        ("trade.market.happy_mask_shop_borrow_the_skull_mask", "Step03_Hint"),
        ("trade.lost_wood.trade_2_of_8_skull_mask", "Step04"),
        ("trade.market.happy_mask_shop_pay_for_the_skull_mask", "UntilRentMaskOfSpooky"),
        ("trade.market.happy_mask_shop_borrow_the_spooky_mask", "Step05_Hint"),
        ("trade.graveyard.trade_3_of_8_spooky_mask", "Step06"),
        ("trade.market.happy_mask_shop_pay_for_the_spooky_mask", "UntilRentMaskOfBunny"),
        ("trade.market.happy_mask_shop_borrow_the_bunny_hood", "Step07_Hint"),
        ("trade.hyrule_field.trade_4_of_8_bunny_hood", "Step08"),
        ("trade.market.happy_mask_shop_pay_for_the_bunny_hood", "Complete"),
    ];
    let steps = [
        "NotReady",
        "Ready",
        "UntilRentMaskOfKeaton",
        "Step01_Hint",
        "Step01",
        "Step02",
        "UntilRentMaskOfSkull",
        "Step03_Hint",
        "Step03",
        "Step04",
        "UntilRentMaskOfSpooky",
        "Step05_Hint",
        "Step05",
        "Step06",
        "UntilRentMaskOfBunny",
        "Step07_Hint",
        "Step07",
        "Step08",
        "Complete",
    ];
    let rank = |s: &str| steps.iter().position(|x| *x == s).unwrap();
    // (the princess's letter, the open village gate, and what the Running Man waits for: the Zora's Sapphire, the Door of Time not yet opened)
    let flags = [
        (hash(b"IsGet.Item_ZeldaLetter"), 1),
        (hash(b"Npc_Hylia_Soldier_003_GateOpen"), 1),
        (hash(b"IsGet.Item_Stone_Water"), 1),
    ];
    for at in steps {
        let quests =
            [(hash(b"Step_SubEvent_MaskSalesman"), hash(at.as_bytes())), (hash(b"Step_DoorOfTime"), hash(b"Step03"))];
        let s = Save::read(&save(&flags, &quests, &[])).unwrap();
        // the first line not done is the one to do now; every line after it waits for it
        let next = lines.iter().position(|(_, done)| rank(at) < rank(done));
        for (n, (id, _)) in lines.iter().enumerate() {
            let (_, line) = c.line(id).unwrap_or_else(|| panic!("{id}"));
            let want = match next {
                Some(k) if n == k => State::Available,
                Some(k) if n > k => State::Locked,
                _ => State::Done,
            };
            assert_eq!(line.state(&s), want, "{id} at {at}");
        }
    }
}

#[test]
fn the_first_mask_waits_for_the_kakariko_guard_to_open_the_gate() {
    let c = shipped();
    let (_, l) = c.line("trade.market.happy_mask_shop_borrow_the_keaton_mask").unwrap();
    let letter = Save::read(&save(&[(hash(b"IsGet.Item_ZeldaLetter"), 1)], &[], &[])).unwrap();
    assert!(!l.feasible(&letter), "the letter alone: the shop is still closed");
    let gate = Save::read(&save(
        &[(hash(b"IsGet.Item_ZeldaLetter"), 1), (hash(b"Npc_Hylia_Soldier_003_GateOpen"), 1)],
        &[],
        &[],
    ))
    .unwrap();
    assert!(l.feasible(&gate), "the gate open: the shop lends it");
}

#[test]
fn the_masks_lent_for_nothing_are_not_lines() {
    // (the Goron, Zora and Gerudo masks: the shop lends them once the four sales are done, and no one buys them, so
    // borrowing one moves no quest on)
    let c = shipped();
    for id in [
        "trade.market.trade_6_of_8_goron_mask",
        "trade.market.trade_7_of_8_zora_mask",
        "trade.market.trade_8_of_8_gerudo_mask",
    ] {
        assert!(c.line(id).is_none(), "{id}");
    }
    assert!(
        c.line("trade.market.trade_5_of_8_mask_of_truth").is_some(),
        "the Mask of Truth opens a Forest Stage prize"
    );
}

#[test]
fn a_count_test_is_done_by_at_least_that_many_of_its_tests() {
    let l = line("count 2 bool 1 0,bool 2 0,bool 3 0", "", "");
    let with = |flags: &[(u32, u32)]| Save::read(&save(flags, &[], &[])).unwrap();
    assert!(!l.done(&with(&[(1, 0), (2, 1), (3, 0)])), "one of three");
    assert!(l.done(&with(&[(1, 1), (2, 0), (3, 1)])), "two of three, any two");
    assert!(l.done(&with(&[(1, 1), (2, 1), (3, 1)])), "all three");
    assert!(line("min 4 0 5/count 1 bool 1 0,bool 2 0", "", "").done(&with(&[(1, 0), (2, 1), (4, 0)])), "either");
    assert_eq!(line("count 1 key 7,gs 100", "", "").placements, [7, 100, 102], "the places it counts");
    assert_eq!(line("count 1 bool 1 0, key 7", "", "").placements, [7], "a place after \", \"");
    assert_eq!(line("count 1 bool 1 0, not key 7", "", "").placements, [0u64; 0], "no place under a not");
    let c = Catalogue::read("#chapter\t0\nchest.field.a\t0\tField\tField\tchest\titem\tcount 1 bool 1 0,key 7\t\t\n")
        .unwrap();
    assert_eq!((c.hashes.as_slice(), c.keys.as_slice()), (&[1u32][..], &[7u64][..]), "what a live reader reads");
}

#[test]
fn a_need_effect_refuses_a_mark_until_its_test_holds() {
    let (flag, before) = (1, 2);
    let l = line(&format!("bool {flag} 0"), "", &format!("need bool {before} 0 ; set {flag} 1"));
    let refused = complete(&save(&[(flag, 0), (before, 0)], &[], &[]), &l);
    assert!(refused.as_ref().is_err_and(|e| e.to_string().contains("mark it first")), "{:?}", refused.err());
    let done = complete(&save(&[(flag, 0), (before, 1)], &[], &[]), &l);
    assert!(done.as_ref().is_ok_and(|d| l.done(&Save::read(d).unwrap())), "{:?}", done.err());
}

/// The ten Big Poe lines, in order.
fn big_poes() -> Vec<Item> {
    let mut items = shipped().items;
    (1..=10)
        .map(|n| items.remove(items.iter().position(|i| i.id == format!("poe.hyrule_field.big_poe_{n}")).unwrap()))
        .collect()
}

/// A save that meets the Big Poes' needs (an adult with the Fairy Bow, Epona, the Master Sword) with `points` from the
/// Poe Collector, the `HyruleField_Defeat_BigPoe_*` flags `marked` set (all ten in the save, the others 0), a bottle
/// held for each of `bottles` (its content: `Empty`, `BigPoe`), and the Poe Collector's quest not begun.
fn poe_save(points: u32, marked: &[u32], bottles: &[&str]) -> Vec<u8> {
    let mut flags: Vec<(u32, u32)> = (1..=10)
        .map(|n| (value(&format!("HyruleField_Defeat_BigPoe_{n:02}")).unwrap(), u32::from(marked.contains(&n))))
        .collect();
    for (f, v) in [
        ("IsGet.Weapon_Range_Bow", 1),
        ("IsGet.Item_Bottle", 1),
        ("IsGet.Weapon_Sword_Master", 1),
        ("IsVisitLocation.HyruleField", 0),
        ("GhostShop_CouponNum", points),
        ("HaveTalked_Special.Npc_Hylia_048_BottleShop_Talk_Event5", 0),
        ("HaveTalked_Special.Npc_Hylia_048_BottleShop_Talk_Event181", 0),
    ] {
        flags.push((value(f).unwrap(), v));
    }
    for (i, x) in "ABCD".chars().enumerate() {
        let slot = |m: &str| value(&format!("PlayerStatus.AssignableItem.BottleInfo.Bottle{x}.{m}")).unwrap();
        let held = bottles.get(i);
        flags.push((slot("IsValid"), u32::from(held.is_some())));
        flags.push((slot("BottleItem"), held.map_or(0, |b| hash(b.as_bytes()))));
    }
    let quests = [
        (value("Step_Get_Epona").unwrap(), value("Complete").unwrap()),
        (value("Step_SubEvent_GhostShop").unwrap(), value("NotReady").unwrap()),
    ];
    save(&flags, &quests, &[])
}

/// The Big Poe lines done in a save, by their number.
fn poes_done(d: &[u8]) -> Vec<u32> {
    let s = Save::read(d).unwrap();
    (1..).zip(big_poes()).filter(|(_, p)| p.done(&s)).map(|(n, _)| n).collect()
}

/// A save's bottles' contents, A to D.
fn bottles(d: &[u8]) -> Vec<u32> {
    let s = Save::read(d).unwrap();
    "ABCD"
        .chars()
        .map(|x| s.values[&value(&format!("PlayerStatus.AssignableItem.BottleInfo.Bottle{x}.BottleItem")).unwrap()])
        .collect()
}

/// The save after the game's own sale of a Big Poe to the Poe Collector: 100 points more, its bottle emptied.
fn sell(d: &[u8]) -> Vec<u8> {
    let mut v = Save::read(d).unwrap().values;
    *v.get_mut(&value("GhostShop_CouponNum").unwrap()).unwrap() += 100;
    let bottle = "ABCD"
        .chars()
        .map(|x| value(&format!("PlayerStatus.AssignableItem.BottleInfo.Bottle{x}.BottleItem")).unwrap())
        .find(|b| v[b] == hash(b"BigPoe"))
        .expect("a Big Poe to sell");
    v.insert(bottle, hash(b"Empty"));
    save(&v.into_iter().collect::<Vec<_>>(), &[], &[])
}

/// The game records a Big Poe only when it is sold: 100 points with the Poe Collector (`GhostShop_CouponNum`); it never
/// sets `HyruleField_Defeat_BigPoe_*`, which only a mark sets (#3912: 1000 points on a save with all ten sold, 100 with
/// one, those flags 0 in both). The ten lines are "the Nth Big Poe": the points don't say which poe was sold, nor a
/// flag which line marked it, so Big Poe N is done once N are sold or N flags are set, whichever counts more.
#[test]
fn a_big_poe_is_done_once_that_many_are_sold_or_marked() {
    let first = |k: u32| (1..=k.min(10)).collect::<Vec<u32>>();
    for k in 0..=10u32 {
        assert_eq!(poes_done(&poe_save(100 * k, &[], &[])), first(k), "{k} sold");
        assert_eq!(
            poes_done(&poe_save((100 * k).saturating_sub(1), &[], &[])),
            first(k.saturating_sub(1)),
            "{k} sold, a point short"
        );
        let marked: Vec<u32> = (1..=k).collect();
        assert_eq!(poes_done(&poe_save(0, &marked, &[])), first(k), "{k} marked");
        assert_eq!(poes_done(&poe_save(100 * k, &marked, &[])), first(k), "{k} marked and sold");
    }
    for points in [1200, 65535] {
        assert_eq!(poes_done(&poe_save(points, &[], &[])), first(10), "{points} points");
    }
    // older saves, marked out of order by line: their flags count, the points too, never both added
    assert_eq!(poes_done(&poe_save(100, &[3], &[])), [1], "the third marked, then sold");
    assert_eq!(poes_done(&poe_save(0, &[3], &[])), [1], "the third marked");
    assert_eq!(poes_done(&poe_save(300, &[2, 5], &[])), [1, 2, 3], "two marked, three sold");
}

/// An adult who can catch a Big Poe can catch the next before selling the first: each line is available in the game
/// (its needs the game's), whatever the Poe Collector has bought. The mark keeps the order the lines count in: Big Poe
/// N is marked once Big Poe N - 1 is done, and a mark refused changes nothing.
#[test]
fn every_big_poe_is_available_and_marked_in_order() {
    let poes = big_poes();
    for points in [0, 100] {
        let s = Save::read(&poe_save(points, &[], &["Empty"])).unwrap();
        for (n, p) in (1..).zip(&poes).skip(points as usize / 100) {
            assert_eq!(p.state(&s), State::Available, "Big Poe {n} at {points} points");
        }
    }
    let d = poe_save(0, &[], &["Empty", "Empty", "Empty"]);
    let refused = complete(&d, &poes[2]);
    assert!(
        refused.as_ref().is_err_and(|e| e.to_string().contains("mark it first")),
        "Big Poe 3 first: {:?}",
        refused.ok().map(|d| poes_done(&d))
    );
    assert_eq!(poes_done(&d), [0u32; 0], "nothing written");
    // in order: each mark the next, none past it, and one more done each time
    let mut d = d;
    for n in 1..=10usize {
        for (m, p) in (1..).zip(&poes) {
            assert_eq!(complete(&d, p).is_ok(), m == n, "Big Poe {m} with {} done", n - 1);
        }
        d = complete(&d, &poes[n - 1]).unwrap();
        assert_eq!(poes_done(&d), (1..=n as u32).collect::<Vec<_>>(), "Big Poe {n} marked");
    }
}

/// A Big Poe marked after one sold (#3912, the review's F4): the mark bottles it and leaves the points alone, both read
/// done; the game's sale then empties the bottle for 100 points more, and the two are still two.
#[test]
fn a_big_poe_marked_after_one_sold_bottles_it_and_its_sale_counts_once() {
    let points = |d: &[u8]| Save::read(d).unwrap().values[&value("GhostShop_CouponNum").unwrap()];
    let d = complete(&poe_save(100, &[], &["Empty"]), &big_poes()[1]).unwrap();
    assert_eq!(bottles(&d)[0], hash(b"BigPoe"), "the Big Poe bottled");
    assert_eq!(points(&d), 100, "the points are the sale's");
    assert_eq!(poes_done(&d), [1, 2]);
    let sold = sell(&d);
    assert_eq!((points(&sold), bottles(&sold)[0]), (200, hash(b"Empty")));
    assert_eq!(poes_done(&sold), [1, 2], "the sale of a poe marked");
    // two sold, the third marked: the flags of the first three set, three done, and three once it is sold
    let d = complete(&poe_save(200, &[], &["Empty"]), &big_poes()[2]).unwrap();
    let s = Save::read(&d).unwrap();
    let flags: Vec<u32> =
        (1..=10).map(|n| s.values[&value(&format!("HyruleField_Defeat_BigPoe_{n:02}")).unwrap()]).collect();
    assert_eq!(flags, [1, 1, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!((points(&d), poes_done(&d)), (200, vec![1, 2, 3]));
    assert_eq!(poes_done(&sell(&d)), [1, 2, 3]);
}

/// Marking a Big Poe done bottles one, as catching it does, and reads back done: the sale and what it gives (the points,
/// rupees, the Poe Collector's steps, his bottle at 500 points) stay the game's, done when the player sells it.
#[test]
fn marking_a_big_poe_done_bottles_one_and_leaves_the_sale_to_the_game() {
    let poes = big_poes();
    for n in 1..=10u32 {
        let d = complete(&poe_save(100 * (n - 1), &[], &["Fairy", "Empty"]), &poes[n as usize - 1]).unwrap();
        assert_eq!(bottles(&d), [hash(b"Fairy"), hash(b"BigPoe"), 0, 0], "Big Poe {n}");
        assert_eq!(
            Save::read(&d).unwrap().values[&value("GhostShop_CouponNum").unwrap()],
            100 * (n - 1),
            "Big Poe {n}"
        );
    }
}

/// Marking the Poe Collector's quest moves his steps on to `Complete` with the points the game has there, all ten Big
/// Poes' 1000 (#4004): never one sale's 100 with none sold, which would read Big Poe 1 done (#3912, its review's F2).
#[test]
fn marking_the_poe_collector_gives_all_ten_sales_points() {
    let item = shipped().items.into_iter().find(|i| i.id == "quest.market.the_poe_collector").unwrap();
    let d = complete(&poe_save(0, &[], &["Empty"]), &item).unwrap();
    assert!(item.done(&Save::read(&d).unwrap()));
    assert_eq!(Save::read(&d).unwrap().values[&value("GhostShop_CouponNum").unwrap()], 1000);
    assert_eq!(poes_done(&d), (1..=10).collect::<Vec<u32>>(), "all ten Big Poes done");
}

/// A `tally N F1,F2,…` effect sets the first flags of its list that are not set yet, in its order, until N of them are:
/// none when N are already, and a flag it must set that the save lacks refuses the mark, as `set` does.
#[test]
fn a_tally_effect_sets_the_first_unset_flags_until_that_many_are_set() {
    let flags = |d: &[u8]| {
        let s = Save::read(d).unwrap();
        (1..=4).map(|f| s.values.get(&f).copied()).collect::<Vec<_>>()
    };
    let l = line("count 3 bool 1 0,bool 2 0,bool 3 0,bool 4 0", "", "tally 3 1,2,3,4");
    let d = complete(&save(&[(1, 0), (2, 1), (3, 0), (4, 0)], &[], &[]), &l).map_err(|e| e.to_string());
    assert_eq!(d.map(|d| flags(&d)), Ok(vec![Some(1), Some(1), Some(1), Some(0)]), "the first two not set, set");
    let l = line("bool 9 0", "", "tally 2 1,2,3 ; set 9 1");
    let d = complete(&save(&[(1, 1), (2, 0), (3, 1), (9, 0)], &[], &[]), &l).map_err(|e| e.to_string());
    assert_eq!(d.map(|d| flags(&d)), Ok(vec![Some(1), Some(0), Some(1), None]), "two set already: none");
    let l = line("bool 9 0", "", "tally 2 1,2,3 ; set 9 1");
    let refused = complete(&save(&[(1, 0), (3, 0), (9, 0)], &[], &[]), &l);
    assert!(refused.as_ref().is_err_and(|e| e.to_string().contains("no value")), "{:?}", refused.map(|d| flags(&d)));
}

/// A `count` that cannot mean what it says does not read (#3912's review): a wrong N, an empty test, a test of no kind
/// (a line's own test would be never done), a count within a count, a `/` in one of its tests.
#[test]
fn a_count_test_that_cannot_be_read_is_refused() {
    for bad in [
        "count 0 bool 1 0,bool 2 0",
        "count 3 bool 1 0,bool 2 0",
        "count 1 bool 1 0,,bool 2 0",
        "count 1 bool 1 0,",
        "count 1 ",
        "count 1 bool 1 0,nothing 2 0",
        "count 1 bool 1 0,count 1 bool 2 0",
        "count 1 bool 1 0,not count 1 bool 2 0",
        "count 2 bool 1 0/bool 2 0,bool 3 0",
        "min 4 0 5/count 2 bool 1 0/bool 2 0,bool 3 0",
    ] {
        assert!(read_test(bad).is_err(), "{bad:?} read as {:?}", read_test(bad));
    }
    let spaced = line("count 2 bool 1 0 , not bool 2 0,key 7", "", "");
    assert!(spaced.done(&Save::read(&save(&[(1, 1), (2, 0)], &[], &[])).unwrap()), "its tests trimmed");
}

/// A `need` or a `tally` effect that cannot be read fails the catalogue as it loads, not the mark: a `need` with a test
/// of no kind it knows anywhere in it, under a `not` or beside a `/` too.
#[test]
fn a_need_or_tally_effect_that_cannot_be_read_fails_the_catalogue() {
    let read = |effects: &str| {
        Catalogue::read(&format!("#chapter\t0\nchest.field.l\t0\tField\tField\tchest\titem\tbool 1 0\t\t{effects}\n"))
    };
    for bad in [
        "need count 0 bool 2 0 ; set 1 1",
        "need nothing 2 0 ; set 1 1",
        "need ; set 1 1",
        "need not nothing 2 0 ; set 1 1",
        "need not not nothing 2 0 ; set 1 1",
        "need bool 2 0/nothing 3 0 ; set 1 1",
        "need nothing 2 0/not bool 3 0 ; set 1 1",
        "tally 0 1,2 ; set 1 1",
        "tally 3 1,2",
        "tally 1 1,,2",
        "tally 1",
        "tally x 1,2",
        "tally 1 1,2 3",
    ] {
        assert!(read(bad).is_err(), "{bad:?} read");
    }
    assert!(read("need bool 2 0 ; tally 2 1,2,3").is_ok());
    assert!(read("need not bool 2 0/bool 3 0 ; set 1 1").is_ok(), "a known test under not and /");
}

/// The `HyruleField_Defeat_BigPoe_*` flags of a save, 01 to 10.
fn poe_flags(d: &[u8]) -> Vec<u32> {
    let s = Save::read(d).unwrap();
    (1..=10).map(|n| s.values[&value(&format!("HyruleField_Defeat_BigPoe_{n:02}")).unwrap()]).collect()
}

/// An older save marked out of order by line (#3912's review): its sparse flags count as many as they are, and the next
/// mark sets one flag more, the first not set, so it reads one more done, never the flags' line numbers.
#[test]
fn a_big_poe_marked_over_sparse_flags_counts_one_more() {
    let poes = big_poes();
    let mark = |d: Vec<u8>, n: usize| complete(&d, &poes[n - 1]).map(|d| (poes_done(&d), poe_flags(&d)));
    let three = poe_save(0, &[5, 7, 9], &["Empty"]);
    assert_eq!(poes_done(&three), [1, 2, 3], "three flags, out of order");
    assert_eq!(
        mark(three, 4).map_err(|e| e.to_string()),
        Ok((vec![1, 2, 3, 4], vec![1, 0, 0, 0, 1, 0, 1, 0, 1, 0])),
        "Big Poe 4 marked: flag 01 set, and no more"
    );
    // the third marked by an older Longshot, then sold: one done; Big Poe 2 marked makes two
    assert_eq!(
        mark(poe_save(100, &[3], &["Empty"]), 2).map_err(|e| e.to_string()),
        Ok((vec![1, 2], vec![1, 0, 1, 0, 0, 0, 0, 0, 0, 0])),
        "Big Poe 2 over the third's flag and 100 points"
    );
}

#[test]
fn the_poe_collector_quest_marks_all_ten_sales_not_one() {
    let (step, points) = ("Step_SubEvent_GhostShop", "GhostShop_CouponNum");
    // the game reaches Complete only at 1000 points (ten Big Poes sold), never at one sale's 100
    for from in [0, 100, 500] {
        let start = if from == 0 { "NotReady" } else { "Playing" };
        let v = marked("quest.market.the_poe_collector", &[(points, from), (step, value(start).unwrap())]).unwrap();
        assert_eq!(v[&value(points).unwrap()], 1000, "from {from} points");
        assert_eq!(v[&value(step).unwrap()], value("Complete").unwrap());
    }
}

/// #4054: a chest whose item is found nowhere else counts as opened once the item is owned, from the item alone (the
/// Lens of Truth chest was reported still pending once opened, for a cause not known), and a trapped chest says it
/// counts once broken (the game sets its key then, not when its lid opens and its trap freezes Link).
#[test]
fn a_chest_of_a_one_of_a_kind_item_counts_with_the_item_and_a_trapped_one_once_broken() {
    let c = shipped();
    for (id, item) in [
        ("chest.kokiri_forest.kokiri_sword_chest", "IsGet.Weapon_Sword_Kokiri"),
        ("chest.inside_the_deku_tree.fairy_slingshot_chest", "IsGet.Weapon_Range_SlingShot"),
        ("chest.dodongo_cavern.bomb_bag_chest", "IsGet.Item_BombBag_Small"),
        ("chest.inside_jabu_jabu_belly.boomerang_chest", "IsGet.Item_Boomerang"),
        ("chest.graveyard.hookshot_chest", "IsGet.Item_Hookshot"),
        ("chest.forest_temple.fairy_bow_chest", "IsGet.Weapon_Range_Bow"),
        ("chest.fire_temple.megaton_hammer_chest", "IsGet.Item_Hammer"),
        ("chest.ice_cavern.iron_boots_chest", "IsGet.Armor_Adult_HeavyBoot"),
        ("chest.water_temple.longshot_chest", "IsGet.Item_Longshot"),
        ("chest.bottom_of_the_well.lenses_of_truth_chest", "IsGet.Armor_GlassTruth"),
        ("chest.shadow_temple.hover_boots_chest", "IsGet.Armor_Adult_HoverBoot"),
        ("chest.desert_colossus.silver_gauntlets_chest", "IsGet.Armor_Adult_Gauntlet_Silver"),
        ("chest.desert_colossus.mirror_shield_chest", "IsGet.Weapon_Shield_Mirror"),
        ("chest.gerudo_training_ground.maze_path_final_chest", "IsGet.Item_Arrow_Ice"),
        ("chest.inside_ganon_castle.shadow_trial_golden_gauntlets_chest", "IsGet.Armor_Adult_Gauntlet_Gold"),
    ] {
        let (_, l) = c.line(id).unwrap();
        assert!(!l.done(&Save::read(&save(&[], &[], &[])).unwrap()), "{id}: not done in a new save");
        assert!(l.done(&Save::read(&save(&[(hash(item.as_bytes()), 1)], &[], &[])).unwrap()), "{id}: {item} owned");
    }
    for id in SOURCE
        .lines()
        .filter(|l| l.contains("@") && l.contains(":Obj_TBox_A_04"))
        .map(|l| l.split('\t').next().unwrap())
    {
        for (lang, word) in [("en", "once broken"), ("fr", "une fois cassé"), ("es", "cuenta una vez roto")] {
            let detail = text(lang, &format!("{id}.detail")).unwrap();
            assert!(detail.contains(word), "{lang}: {id} says it counts {word}: {detail}");
        }
    }
}

/// One value read in place is the value `Save::read` gives (the first pair of a hash, in any section but the keys'),
/// and a file `read` refuses gives none.
#[test]
fn one_value_read_in_place_is_what_read_gives() {
    let (a, b) = (hash(b"Flag_A"), hash(b"Count_B"));
    let d = save(&[(a, 1), (b, 7), (b, 9)], &[(hash(b"Quest_C"), 3)], &[5, 6]);
    let read = Save::read(&d).unwrap();
    for h in [a, b, hash(b"Quest_C"), hash(b"Missing"), KEYS_ENTRY] {
        assert_eq!(Save::locate(&d, h).map(|p| p.1), read.values.get(&h).copied(), "{h:#x}");
    }
    assert_eq!(Save::locate(&d, b).map(|p| p.1), Some(7), "the first pair of a hash");
    // (a key list cut short, a table past the file's end, another format: refused by both)
    for bad in [&d[..d.len() - 4], &d[..0x28], &b"save"[..]] {
        assert!(Save::read(bad).is_none());
        assert_eq!(Save::locate(bad, a), None);
    }
}

/// A value read at the place another save of the same layout held it is that save's value, from its first bytes, its
/// pairs at the two places and its last bytes alone, whatever the size of the data before its key list (the game's
/// vary, and are not always whole entries); a place that is not that hash's pair or the key list's entry inside the
/// table, a key list cut short, or a file of another format gives none, as `locate` gives none for them.
#[test]
fn a_value_read_at_its_place_is_the_files_own() {
    let (a, b) = (hash(b"Flag_A"), hash(b"Count_B"));
    let made = |values: &[(u32, u32)], keys: &[u64], data| blank_save_with_data(values, keys, data);
    let (place, seven) = Save::locate(&made(&[(a, 1), (b, 7)], &[5], 4), b).unwrap();
    assert_eq!(seven, 7);
    let read = |d: &[u8], place: Place, len: u64, h: u32| {
        let at = |o: usize| d.get(o..o + Save::PAIR).unwrap_or(&[]);
        let tail = &d[d.len().saturating_sub(Save::TAIL)..];
        Save::value_at(&d[..Save::HEAD.min(d.len())], at(place.at), at(place.keys), tail, place, len, h)
    };
    let whole = |d: &[u8]| read(d, place, d.len() as u64, b);
    for data in [0, 4, 12, 16, 1027] {
        let new = made(&[(a, 0), (b, 3600)], &[5, 6, 8], data);
        assert_eq!(whole(&new), Some(3600), "the same layout, another value, {data} bytes of data");
        assert_eq!(whole(&new), Save::locate(&new, b).map(|p| p.1));
        // (a key list cut short while the file is written, by part of an entry, a whole one or into the data before
        //  it: refused by both)
        for cut in [4, 8, 12, 32, 36] {
            let short = &new[..new.len() - cut];
            assert_eq!(Save::locate(short, b), None, "cut by {cut}, {data} bytes of data");
            assert_eq!(whole(short), None, "cut by {cut}, {data} bytes of data");
        }
    }
    let new = made(&[(a, 0), (b, 3600)], &[5, 6, 8], 4);
    let len = new.len() as u64;
    assert_eq!(read(&new, place, len, a), None, "another hash's pair");
    assert_eq!(read(&new, Place { at: place.at - 8, ..place }, len, b), None, "another place");
    assert_eq!(read(&new, Place { keys: place.at, ..place }, len, b), None, "a pair that is not the keys' entry");
    // (a pair whose value is where the key list starts, but which is not its entry: refused)
    let start = u32::from_le_bytes(new[place.keys + 4..place.keys + 8].try_into().unwrap());
    let decoy = made(&[(a, start), (b, 3600)], &[5, 6, 8], 4);
    let not_keys = Place { keys: place.at - 8, ..place };
    assert_eq!(read(&decoy, not_keys, decoy.len() as u64, b), None, "a's pair, though its value is the keys' start");
    // (a key list's entry that points inside the table, a place of it outside the table, a place in the header:
    //  refused, though the rest reads as a whole save's)
    let mut inside = new.clone();
    let table_end = u32::from_le_bytes(new[8..12].try_into().unwrap());
    let into_table = (table_end - 12).to_le_bytes(); // (whole entries from it to the end, as from the real start)
    inside[place.keys + 4..place.keys + 8].copy_from_slice(&into_table);
    assert_eq!(whole(&inside), None, "a key list starting inside the table");
    let mut beyond = new.clone();
    let start = u32::from_le_bytes(new[place.keys + 4..place.keys + 8].try_into().unwrap()) as usize;
    beyond[start..start + 8].copy_from_slice(&[KEYS_ENTRY.to_le_bytes(), (start as u32 + 8).to_le_bytes()].concat());
    assert_eq!(read(&beyond, Place { keys: start, ..place }, len, b), None, "a keys' entry past the table");
    let mut header = new.clone();
    header[0x18..0x20].copy_from_slice(&[b.to_le_bytes(), 1u32.to_le_bytes()].concat());
    assert_eq!(read(&header, Place { at: 0x18, ..place }, len, b), None, "a place in the header");
    let moved = made(&[(a, 0), (hash(b"New"), 1), (b, 60)], &[], 4);
    assert_eq!(whole(&moved), None, "a layout with a flag more before it");
    assert_eq!(read(&new, place, 0x20, b), None, "a table past the file's end");
    assert_eq!(read(b"save", place, 4, b), None, "another format");
    let mut other = new.clone();
    other[..4].copy_from_slice(&0x0403_0201u32.to_le_bytes());
    assert_eq!(whole(&other), None, "another magic");
    // (anything after the key list's end: zeros read as `locate` reads them, other bytes refused, so read whole then)
    let mut after = new.clone();
    after.extend([0; 8]);
    assert_eq!(whole(&after), Save::locate(&after, b).map(|p| p.1), "zeros after the key list's end");
    after.extend([1; 8]);
    assert_eq!((whole(&after), Save::locate(&after, b).map(|p| p.1)), (None, Some(3600)), "other bytes after it");
    // (a place half a pair on, whose words are another pair's value and the next's hash: refused as no pair's start)
    let odd = made(&[(a, b), (b, 1)], &[5], 4);
    let (first, _) = Save::locate(&odd, a).unwrap();
    let half = Place { at: first.at + 4, ..first };
    assert_eq!(read(&odd, half, odd.len() as u64, b), None, "not a pair's start, though it reads as b's");
    // (a place past the table: refused, though the bytes there read as b's)
    let mut past = made(&[(a, 0), (b, 3600)], &[5, 6, 8], 8);
    let end = u32::from_le_bytes(past[8..12].try_into().unwrap()) as usize;
    past[end..end + 8].copy_from_slice(&[b.to_le_bytes(), 9u32.to_le_bytes()].concat());
    assert_eq!(read(&past, Place { at: end, ..place }, past.len() as u64, b), None, "a place past the table");
}
