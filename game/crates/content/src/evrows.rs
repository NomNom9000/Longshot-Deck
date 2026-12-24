//! The flows a game event's row lists: `RSDB/GameAnalyzedEventInfo.Product.<n>.rstbl.byml.zs`'s `SubFlowList`, by the
//! event's row id, the one its `RSDB/EventSetting.Product.<n>.rstbl.byml.zs` row (the flow and the entry point it starts
//! at) has.
//!
//! The game loads an event's flow and those its row lists, and nothing else: an event that can reach a flow its list
//! lacks does not start, a talk's box never opens. In the game's own tables (1.1.1) every list is exactly the flows the
//! event can reach from its entry point, calls of calls included, sorted by name without case, without the event's own
//! flow. A row with no entry point starts at `EntryPoint0`.
//!
//! So the rows a mod's change reaches are completed here ([`complete`]): a talk patched to call a flow plays, whatever
//! its patch listed. Nothing is taken from a list, and a row no change reaches is left as it is.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use crate::byml::{Document, Node};
use crate::evfl::Calls;

/// The entry point an event with none in its row starts at.
const ENTRY_POINT: &str = "EntryPoint0";

/// The game's two tables of the events.
pub struct Tables<'a> {
    /// GameAnalyzedEventInfo's.
    pub info: &'a Document,
    /// EventSetting's.
    pub settings: &'a Document,
}

/// What [`complete`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Completed {
    /// Each row completed, and the flows added to its list.
    pub added: Vec<(String, Vec<String>)>,
    /// The calls of a flow there is none of: the flow that calls, the name it calls.
    pub unknown: BTreeSet<(String, String)>,
}

/// A table's rows by their ids.
fn rows(doc: &Document) -> BTreeMap<&str, &Node> {
    let rows = doc.root.as_ref().and_then(Node::as_array);
    rows.into_iter().flatten().filter_map(|r| Some((r.get("__RowId")?.text()?, r))).collect()
}

/// The flow and the entry point an EventSetting row starts at.
fn starts(row: &Node) -> Option<(&str, &str)> {
    let file = row.get("FlowchartFileName")?.text()?;
    let name = file.rsplit('/').next()?.split('.').next().filter(|n| !n.is_empty())?;
    Some((name, row.get("EntryPointName").and_then(Node::text).unwrap_or(ENTRY_POINT)))
}

/// The texts of a row's `SubFlowList`.
fn listed(row: &Node) -> impl Iterator<Item = &str> {
    row.get("SubFlowList").and_then(Node::as_array).into_iter().flatten().filter_map(Node::text)
}

/// The rows of `info` that a change reaches given the flows they can reach and do not list: the rows whose flow, or one
/// they list, is one of `changed` (names in lower case), and those that are not in the game's own tables as they are
/// here (`game`; `None` when these are the game's). `calls` gives what a flow's entry points call, `None` when there is
/// no such flow.
pub fn complete(
    info: &mut Document,
    settings: &Document,
    game: Option<&Tables<'_>>,
    changed: &BTreeSet<String>,
    calls: &mut dyn FnMut(&str) -> Option<Rc<Calls>>,
) -> Completed {
    let mut out = Completed::default();
    let settings = rows(settings);
    let game = game.map(|t| (rows(t.info), rows(t.settings)));
    let Some(all) = info.root.as_mut().and_then(Node::as_array_mut) else { return out };
    for row in all {
        let Some(id) = row.get("__RowId").and_then(Node::text).map(str::to_owned) else { continue };
        let Some(setting) = settings.get(id.as_str()).copied() else { continue };
        let Some((own, entry)) = starts(setting) else { continue };
        let is_changed = |name: &str| changed.contains(&name.to_ascii_lowercase());
        let of_a_mod = game.as_ref().is_some_and(|(info, settings)| {
            info.get(id.as_str()).copied() != Some(&*row) || settings.get(id.as_str()).copied() != Some(setting)
        });
        if !of_a_mod && !is_changed(own) && !listed(row).any(is_changed) {
            continue;
        }
        let mut reached: BTreeSet<String> = BTreeSet::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        let mut next = vec![(own.to_owned(), entry.to_owned())];
        while let Some(at) = next.pop() {
            if seen.contains(&at) {
                continue;
            }
            if let Some(flow) = calls(&at.0) {
                for (flow, entry) in flow.get(&at.1).into_iter().flatten() {
                    let flow = if flow.is_empty() { &at.0 } else { flow };
                    if flow != &at.0 && calls(flow).is_none() {
                        out.unknown.insert((at.0.clone(), flow.clone()));
                        continue;
                    }
                    if flow != own {
                        reached.insert(flow.clone());
                    }
                    next.push((flow.clone(), entry.clone()));
                }
            }
            seen.insert(at);
        }
        for name in listed(row) {
            reached.remove(name);
        }
        if reached.is_empty() {
            continue;
        }
        let Some(row) = row.as_dict_mut() else { continue };
        if row.get("SubFlowList").is_none() {
            row.insert("SubFlowList", Node::Array(Vec::new()));
        }
        // (a list that is none is the mod's own mistake: left)
        let Some(list) = row.get_mut("SubFlowList").and_then(Node::as_array_mut) else { continue };
        list.extend(reached.iter().map(|n| Node::string(n)));
        list.sort_by_cached_key(|n| n.text().map(str::to_ascii_lowercase));
        out.added.push((id, reached.into_iter().collect()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::byml::Dict;

    /// A table of rows: each row's id and its other keys.
    fn table(rows: &[(&str, &[(&str, Node)])]) -> Document {
        let row = |(id, keys): &(&str, &[(&str, Node)])| {
            let mut d = Dict::new();
            d.insert("__RowId", Node::string(id));
            for (k, v) in *keys {
                d.insert(*k, v.clone());
            }
            Node::Dict(d)
        };
        Document { big_endian: false, version: 7, root: Some(Node::Array(rows.iter().map(row).collect())) }
    }
    fn list(names: &[&str]) -> Node {
        Node::Array(names.iter().map(|n| Node::string(n)).collect())
    }
    fn file(flow: &str) -> Node {
        Node::string(&format!("Work/Event/EventFlow/{flow}.evfc"))
    }
    /// Made-up flows: `Talker`'s Talk calls Shared's Greet and an entry point of its own, which calls Deep; Shared's
    /// Greet calls Deeper, whose call goes back to Shared. `Lone` calls a flow there is none of.
    fn flows(name: &str) -> Option<Rc<Calls>> {
        let flow = |entries: &[(&str, &[(&str, &str)])]| {
            let calls = |c: &[(&str, &str)]| c.iter().map(|(f, e)| ((*f).to_owned(), (*e).to_owned())).collect();
            Some(Rc::new(entries.iter().map(|(e, c)| ((*e).to_owned(), calls(c))).collect::<Calls>()))
        };
        match name {
            "Talker" => flow(&[("Talk", &[("Shared", "Greet"), ("", "Inner")]), ("Inner", &[("Deep", "EntryPoint0")])]),
            "Shared" => flow(&[("Greet", &[("Deeper", "Go")]), ("Unused", &[("Never", "Go")])]),
            "Deep" => flow(&[("EntryPoint0", &[])]),
            "Deeper" => flow(&[("Go", &[("Shared", "Greet")])]),
            "Never" => flow(&[("Go", &[])]),
            "Lone" => flow(&[("EntryPoint0", &[("Nowhere", "Go"), ("Deep", "EntryPoint0")])]),
            _ => None,
        }
    }
    fn lists(info: &Document, id: &str) -> Vec<String> {
        listed(rows(info)[id]).map(str::to_owned).collect()
    }
    fn changed(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn a_changed_talks_row_lists_every_flow_it_can_reach() {
        let settings = table(&[
            ("Talker_T", &[("FlowchartFileName", file("Talker")), ("EntryPointName", Node::string("Talk"))]),
            ("Lone", &[("FlowchartFileName", file("Lone"))]),
        ]);
        let was = table(&[("Talker_T", &[("SubFlowList", list(&["Zed", "Shared"]))]), ("Lone", &[])]);
        let mut info = was.clone();
        let out = complete(&mut info, &settings, None, &changed(&["talker"]), &mut flows);
        // (calls of calls, a call of its own entry point and one that goes round; what the row listed kept; sorted as
        // the game's lists are)
        assert_eq!(lists(&info, "Talker_T"), ["Deep", "Deeper", "Shared", "Zed"]);
        assert_eq!(out.added, [("Talker_T".to_owned(), vec!["Deep".to_owned(), "Deeper".to_owned()])]);
        assert!(out.unknown.is_empty());
        assert!(lists(&info, "Lone").is_empty(), "no change reaches it: left as it is");
        // (complete: nothing more to do)
        let again = info.clone();
        assert_eq!(complete(&mut info, &settings, None, &changed(&["talker"]), &mut flows), Completed::default());
        assert_eq!(info, again);
    }

    #[test]
    fn a_row_is_reached_through_a_flow_it_lists_too() {
        // (the flow changed is not the talk's own but one it calls)
        let settings =
            table(&[("Talker_T", &[("FlowchartFileName", file("Talker")), ("EntryPointName", Node::string("Talk"))])]);
        let mut info = table(&[("Talker_T", &[("SubFlowList", list(&["Deep", "Shared"]))])]);
        complete(&mut info, &settings, None, &changed(&["shared"]), &mut flows);
        assert_eq!(lists(&info, "Talker_T"), ["Deep", "Deeper", "Shared"]);
    }

    #[test]
    fn a_mods_own_row_is_completed_and_a_call_of_no_flow_told() {
        // (no flow changed: the row is a mod's, by either table; one with no entry point starts at EntryPoint0)
        let game = table(&[("Other", &[])]);
        let game_settings = table(&[("Other", &[("FlowchartFileName", file("Lone"))])]);
        let settings = table(&[
            ("Other", &[("FlowchartFileName", file("Lone"))]),
            ("Mine", &[("FlowchartFileName", file("Lone"))]),
        ]);
        let mut info = table(&[("Other", &[]), ("Mine", &[])]);
        let tables = Tables { info: &game, settings: &game_settings };
        let out = complete(&mut info, &settings, Some(&tables), &BTreeSet::new(), &mut flows);
        assert_eq!(lists(&info, "Mine"), ["Deep"], "the list made; a flow there is none of is not listed");
        assert!(lists(&info, "Other").is_empty(), "the game's own row");
        assert_eq!(out.unknown, BTreeSet::from([("Lone".to_owned(), "Nowhere".to_owned())]));
    }
}
