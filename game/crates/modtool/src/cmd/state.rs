//! `mod installed`, `mod resolve`, `mod build-state`, `mod settings` and `mod languages`: a profile's mods as the game's next start
//! makes them, read by the game's own loader ([`crate::mods_state`]), for a launcher that shows them and keeps no copy
//! of the game's rules. Each result is a versioned document (`"format": 1`); within a format, keys are only ever
//! added. The shapes are `docs/modding/tools.md`'s ("What the game will do").

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use api::disk::{Disk, OsDisk};
use api::loader::resolve::{self, NeedState};
use api::loader::{ModuleBuilt, Row, RowKind, State, TabRow};
use api::manifest::{ModManifest, normal};
use api::settings::{OptionsFile, Settings};
use api::storage::{Storage, StorageConfig};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::mods_state::{self, ModsState, ReadOnly, TomlFile};
use crate::ops::{self, OpError};
use crate::out::Out;
use crate::profile::Trust;

/// The documents' format.
pub(crate) const FORMAT: u32 = 1;

/// A row's state, as the documents name it.
fn state_name(s: State) -> &'static str {
    match s {
        State::Off => "off",
        State::Broken => "broken",
        State::NotLoaded => "not-loaded",
        State::Content => "loads",
        State::Waits => "waits",
        State::Cannot => "cannot",
        State::Pending => "starts",
        State::Running => "running",
        State::Failed => "failed",
        State::Stopped => "stopped",
        State::Held => "held",
    }
}

/// What a row is: `system`, `dev`, `files` (a mod of the emulators' layout), `source` (from the mod store) or
/// `manual` (a folder or package of the profile's `mods/`).
fn kind_name(st: &ModsState, r: &Row) -> &'static str {
    if r.system {
        "system"
    } else if r.dev {
        "dev"
    } else if matches!(r.kind, RowKind::Files { .. }) {
        "files"
    } else if api::store_disk::is_pin(&st.places.store, &r.path) {
        "source"
    } else {
        "manual"
    }
}

/// A row's manifest whole: a built-in Rust mod's `mod.toml` read again with its settings (the loader keeps its id,
/// name, version and permissions alone), else the copy the loader chose or found first.
fn manifest_of(st: &ModsState, r: &Row) -> Option<ModManifest> {
    if matches!(r.kind, RowKind::NativeSystem(_)) {
        return crate::native::full_manifest(&r.id);
    }
    st.loader.manifest(&r.id).map(|m| (*m).clone())
}

/// A row's code and ExeFS against the game folder's last build: `{code, held, needs_build, exefs, modules}`.
///
/// `code` (its own hook sites and, with `exefs`, its ExeFS patches): `none`, `system` (Longshot's own),
/// `asks` (waits for the player to accept its warning), `waits` (accepted, not in the build as it is now), `left`
/// (the build left it out: `held` says why), `built`. `exefs`: its patch files' counts (`files`, `built`, `waiting`,
/// `other`, `bad`) and the build's `note`, `null` without an `exefs/` folder. `modules`: its code modules (`file`,
/// `state` `built`, `waits` or `left`, `note`). `needs_build`: a build would change what it has in the game.
fn build_json(r: &Row) -> Value {
    let code = if r.system {
        "system"
    } else if r.code_hash.is_none() {
        "none"
    } else if r.asks {
        "asks"
    } else if r.waits_build {
        "waits"
    } else if r.held.is_some() {
        "left"
    } else {
        "built"
    };
    let exefs = r.exefs.as_ref().map(|e| {
        json!({"files": e.files, "built": e.built, "waiting": e.waiting, "other": e.other, "bad": e.bad,
               "note": e.note})
    });
    let modules: Vec<Value> = r
        .modules
        .iter()
        .map(|m| {
            let state = match m.state {
                ModuleBuilt::Built => "built",
                ModuleBuilt::Waits => "waits",
                ModuleBuilt::Left => "left",
            };
            json!({"file": m.file, "state": state, "note": m.note})
        })
        .collect();
    let waiting = r.enabled
        && (r.exefs.as_ref().is_some_and(|e| e.waiting > 0) || r.modules.iter().any(|m| m.state == ModuleBuilt::Waits));
    json!({
        "code": code, "held": r.held, "needs_build": r.waits_build || waiting, "exefs": exefs, "modules": modules,
    })
}

/// A row's trust: `{accepted, asks, observe_only, unsafe: {required, granted, missing}}`. `accepted`: its code (when it
/// has any) is what the player accepted, or it has none, or needs no acceptance; `asks`: the game holds it until the
/// player accepts its warning; `observe_only`: its code is its `sites.toml` alone under `hooks.observe` alone
/// (`mods_stamp::observe_only`), taken with no acceptance and no warning, never asked again when it changes. A system
/// mod is Longshot's own: accepted, granted what it lists.
fn trust_json(r: &Row, m: Option<&ModManifest>, trust: Option<&Trust>, from: Option<&str>) -> Value {
    let required: Vec<String> = m
        .map(|m| m.permissions.iter().map(ToString::to_string).filter(|p| api::loader::trust::is_unsafe(p)).collect())
        .unwrap_or_default();
    let granted =
        if r.system { required.clone() } else { trust.zip(from).map(|(t, f)| t.granted(&r.id, f)).unwrap_or_default() };
    let missing: Vec<&String> = required.iter().filter(|p| !granted.contains(p)).collect();
    json!({
        "accepted": r.system || !r.asks,
        "asks": r.asks,
        "observe_only": r.observe_only,
        "unsafe": {"required": required, "granted": granted, "missing": missing},
    })
}

/// Files at most a count walks (a mod's `romfs/`): past them the count says so (`"more"`).
const COUNT_MAX: usize = 100_000;

/// The plain files under `dir` (links and what is not a file or a folder left out), at most [`COUNT_MAX`], and
/// whether there were more.
fn count_files(disk: &dyn Disk, dir: &Path) -> (usize, bool) {
    let mut n = 0usize;
    let mut todo = vec![(dir.to_path_buf(), 0usize)];
    while let Some((d, depth)) = todo.pop() {
        for e in disk.list(&d).unwrap_or_default() {
            let Some(name) = e.name else { continue };
            match e.kind {
                api::disk::EntryKind::File => {
                    n += 1;
                    if n >= COUNT_MAX {
                        return (n, true);
                    }
                }
                api::disk::EntryKind::Dir if depth < 32 => todo.push((d.join(name), depth + 1)),
                _ => {}
            }
        }
    }
    (n, false)
}

/// The cheats a mod's `cheats/` brings: each `[name]` or `{name}` header of its `.txt` files (the emulators' format,
/// as the cheats system mod reads them).
fn count_cheats(disk: &dyn Disk, dir: &Path) -> usize {
    disk.list(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.kind == api::disk::EntryKind::File)
        .filter_map(|e| e.name)
        .filter(|n| n.to_ascii_lowercase().ends_with(".txt"))
        .filter_map(|n| disk.read(&dir.join(n), 1 << 20).ok())
        .map(|b| {
            String::from_utf8_lossy(&b)
                .lines()
                .map(str::trim_start)
                .filter(|l| (l.starts_with('[') && l.contains(']')) || (l.starts_with('{') && l.contains('}')))
                .count()
        })
        .sum()
}

/// What a mod brings, for its kind's chips: `{romfs_files, romfs_more, cheats, exefs_patches, modules}`
/// (`romfs_more`: past [`COUNT_MAX`] files, not all counted).
fn content_json(st: &ModsState, r: &Row) -> Value {
    if r.path.as_os_str().is_empty() {
        return json!({"romfs_files": 0, "romfs_more": false, "cheats": 0, "exefs_patches": 0, "modules": 0});
    }
    let (romfs, more) = count_files(&*st.disk, &r.path.join("romfs"));
    let cheats = if matches!(r.kind, RowKind::Files { cheats: true, .. }) {
        count_cheats(&*st.disk, &r.path.join("cheats"))
    } else {
        0
    };
    json!({
        "romfs_files": romfs, "romfs_more": more, "cheats": cheats,
        "exefs_patches": r.exefs.as_ref().map_or(0, |e| e.files), "modules": r.modules.len(),
    })
}

/// One mod's entry of `installed`.
fn row_json(st: &ModsState, r: &Row, tab: Option<&TabRow>, trust: Option<&Trust>, order: &[String]) -> Value {
    let m = manifest_of(st, r);
    let problem = st
        .loader
        .copies()
        .into_iter()
        .find(|c| c.id == r.id && c.manifest.is_none())
        .filter(|_| r.state == State::Broken)
        .and_then(|c| c.problem.map(normal::problem));
    let warning = tab.map(|t| t.warning.clone()).filter(|w| !w.is_empty());
    json!({
        "id": r.id,
        "name": m.as_ref().map_or_else(|| r.id.clone(), |m| m.name.clone()),
        "version": m.as_ref().map(|m| m.version.to_string()),
        "kind": kind_name(st, r),
        "system": r.system,
        "native": matches!(r.kind, RowKind::NativeSystem(_)),
        "required": r.required,
        "on": r.enabled,
        "live": r.live,
        "folder": (!r.path.as_os_str().is_empty()).then(|| r.path.to_string_lossy().into_owned()),
        "state": state_name(r.state),
        "why": r.why,
        "load_order": order.iter().position(|id| *id == r.id),
        "manifest": m.as_ref().map(normal::to_json),
        "manifest_problem": problem,
        "code_hash": r.code_hash,
        "trust": trust_json(r, m.as_ref(), trust, st.loader.from_of(&r.id)),
        "warning": warning,
        "build": build_json(r),
        "content": content_json(st, r),
    })
}

/// The ids the resolver put in load order.
fn order_ids(st: &ModsState) -> Vec<String> {
    let res = st.loader.resolved();
    res.result.order.iter().filter_map(|&i| res.installed.get(i)).map(|m| m.id.clone()).collect()
}

/// The profile's trust file, when it has one that reads.
fn trust_of(st: &ModsState) -> Option<Trust> {
    st.places.profile.as_deref().and_then(|p| Trust::read(p).ok())
}

/// The `installed` document, `{format, game, mods}`: every mod the next start of the profile at `profile` would see
/// (the profile's, the built-in ones), in its list's order, each with what the profile's entry (of `entries`, the
/// service's) says of it (its source, pin and update) when it has one, then the profile's entries whose files are not
/// there (`state` `missing`).
pub(crate) fn installed_document(cx: &BuilderCx<'_>, profile: Option<PathBuf>, entries: &[Value]) -> Value {
    let st = mods_state::read_with(cx, profile, &[]);
    let snapshot = st.loader.tab().snapshot(false);
    let trust = trust_of(&st);
    let order = order_ids(&st);
    // (no game folder for the next start: Longshot's own mods come with its first build)
    let unbuilt = !st.places.game_dir.is_dir();
    let mut mods = Vec::new();
    for r in st.loader.rows() {
        let tab = snapshot.rows.iter().find(|t| t.id == r.id);
        let mut v = row_json(&st, r, tab, trust.as_ref(), &order);
        if unbuilt && r.system {
            not_built(&mut v);
        }
        mods.push(v);
    }
    if unbuilt {
        mods.extend(unbuilt_script_mods(&st, entries));
    }
    for v in &mut mods {
        let entry = entries.iter().find(|e| e["id"] == v["id"]);
        v["in_profile"] = entry.is_some().into();
        for k in ["sha256", "source", "pinned", "update", "held", "beta", "path", "gamebanana"] {
            v[k] = entry.map_or(Value::Null, |e| e[k].clone());
        }
        listing(&st, v);
        // (a mod of the emulators' layout with code is trusted by its code alone: an allow names that hash, bare as
        // any mod's, which is what `profile::plain_mod` checks)
        if v["kind"] == "files"
            && let Some(hash) = v["code_hash"].as_str()
        {
            v["sha256"] = hash.trim_start_matches("sha256:").into();
        }
    }
    let listed: Vec<Value> = mods.iter().map(|v| v["id"].clone()).collect();
    for e in entries.iter().filter(|e| !listed.contains(&e["id"])) {
        let mut v = json!({
            "id": e["id"], "name": e["name"], "version": e["version"],
            "kind": if e["path"].is_string() { "manual" } else { "source" },
            "system": false, "native": false, "required": false, "on": e["on"], "live": false, "folder": null,
            "state": "missing", "why": "its files are not there: the builder fetches a source mod again at Play",
            "load_order": null, "manifest": null, "manifest_problem": null, "code_hash": null, "trust": null,
            "warning": null, "build": null, "content": null, "in_profile": true,
        });
        for k in ["sha256", "source", "pinned", "update", "held", "beta", "path", "gamebanana"] {
            v[k] = e[k].clone();
        }
        listing(&st, &mut v);
        mods.push(v);
    }
    let skipped: Vec<Value> =
        st.loader.skipped().iter().map(|(path, why)| json!({"path": format!("mods/{path}"), "why": why})).collect();
    json!({"format": FORMAT, "game": st.places.json(), "list": list_json(&st, snapshot.list_bad), "skipped": skipped,
           "mods": mods})
}

/// A mod's listing (docs/modding/manifest.md#the-mods-listing) as absolute paths of its files, each judged as `mod
/// check` judges it, read through the disk the loader read the mod with, from its row's `folder`: a folder mod's own
/// folder (no link on the way), or a source mod's pin under the store, whose record the store's disk opened once for
/// the loader and serves every file from (the path a file's blob). `icon`, `images` and `long_description`, `null`
/// (`[]`) for what it does not have; nothing for a package (`.lsmod`) copied into the profile's `mods/` by hand.
fn listing(st: &ModsState, v: &mut Value) {
    let manifest = v["manifest"].clone();
    let folder = v["folder"].as_str().map(PathBuf::from);
    let paths = match folder {
        Some(folder) if api::store_disk::is_pin(&st.places.store, &folder) || folder.is_dir() => {
            crate::service::listing_paths(&manifest, |rel, limit| {
                let bytes = st.disk.read_inside(&folder, rel, usize::try_from(limit).ok()?).ok()?;
                Some((st.disk.host_path(&folder.join(rel)), bytes))
            })
        }
        _ => crate::service::listing_paths(&Value::Null, |_, _| None),
    };
    for k in ["icon", "images", "long_description"] {
        v[k] = paths[k].clone();
    }
}

/// Why a system mod is `not-built`.
const NOT_BUILT_WHY: &str =
    "not built yet: Longshot's own mods come with the game's build, made from your game files at the next Play";

/// A system mod's entry of `installed` said `not-built`: the game folder its next start reads is not there, so nothing
/// of it loads until the game is built.
fn not_built(v: &mut Value) {
    v["state"] = "not-built".into();
    v["why"] = NOT_BUILT_WHY.into();
    v["load_order"] = Value::Null;
}

/// The build's script system mods ([`api::system::table`]) the loader did not read (one that loads only with a mod of
/// the player's, when the profile has none), as `installed` entries `not-built`. `on` is the profile's switch
/// (`entries`), else the mod's default; their manifests are not read (`null` here).
fn unbuilt_script_mods(st: &ModsState, entries: &[Value]) -> Vec<Value> {
    api::system::table()
        .mods
        .iter()
        .map(|e| (format!("system/{}", e.name), e))
        .filter(|(id, _)| !st.loader.rows().iter().any(|r| r.id == *id))
        .map(|(id, e)| {
            let on = e.required
                || entries.iter().find(|x| x["id"] == id.as_str()).and_then(|x| x["on"].as_bool()).unwrap_or(e.on);
            let mut v = json!({
                "id": id, "name": e.name, "version": null, "kind": "system", "system": true, "native": false,
                "required": e.required, "on": on, "live": false, "folder": null, "manifest": null,
                "manifest_problem": null, "code_hash": null,
                "trust": {"accepted": true, "asks": false, "unsafe": {"required": [], "granted": [], "missing": []}},
                "warning": null,
                "build": {"code": "system", "held": null, "needs_build": false, "exefs": null, "modules": []},
                "content": {"romfs_files": 0, "romfs_more": false, "cheats": 0, "exefs_patches": 0, "modules": 0},
            });
            not_built(&mut v);
            v
        })
        .collect()
}

/// The list's own state: `{state, path, old_lists}`. `state`: `profile` (the profile's `profile.json`, the one list the
/// game reads), `none` (no profile, or no `profile.json` yet: every mod as the game takes it with none), or
/// `not-a-list` (a `profile.json` the game cannot read as a list: no switch of it is read, emulator mods on and manifest
/// mods off, as the game takes them).
/// `old_lists`: the lists from before profiles the game folder still holds (`mods.json`, `longshot_mods.txt`), which
/// neither the game nor the build reads.
fn list_json(st: &ModsState, bad: bool) -> Value {
    let path = st.places.profile.as_deref().map(|p| p.join(profile_mods::FILE));
    let state = match &path {
        _ if bad => "not-a-list",
        Some(p) if p.is_file() => "profile",
        _ => "none",
    };
    let old: Vec<&str> =
        ["mods.json", "longshot_mods.txt"].into_iter().filter(|n| st.places.game_dir.join(n).is_file()).collect();
    json!({"state": state, "path": path.map(|p| p.to_string_lossy().into_owned()), "old_lists": old})
}

/// `mod installed`: the `installed` operation's document ([`installed_document`]), a line a mod for a person.
pub(crate) fn installed(cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let r = crate::cmd::install::perform(cx, ops::Op::Installed(ops::InstalledArgs::default()))?;
    for m in r["mods"].as_array().into_iter().flatten() {
        let on = if m["on"] == true { "" } else { " [off]" };
        let pinned = if m["pinned"].is_string() { " [pinned]" } else { "" };
        let beta = if m["beta"] == true { " [betas]" } else { "" };
        let up = if m["update"].is_object() {
            format!(" (update: {})", crate::cmd::install::marked(&m["update"]))
        } else {
            String::new()
        };
        let held = m["held"]["why"].as_str().map(|w| format!(" (held back: {w})")).unwrap_or_default();
        let state = m["state"].as_str().unwrap_or_default();
        let ver = m["version"].as_str().unwrap_or("-");
        out.line(format!(
            "{} {ver}{on}{pinned}{beta}{up}{held}: {state}{}",
            m["id"].as_str().unwrap_or_default(),
            why_of(m)
        ));
    }
    out.result(r);
    Ok(())
}

fn why_of(m: &Value) -> String {
    match m["why"].as_str() {
        Some(w) if !w.is_empty() => format!(" ({w})"),
        _ => String::new(),
    }
}

/// `mod resolve`: `{format, game, order, off, needs}`, the resolver's answer at the next start. `order`: the ids that
/// load, in load order. `off`: each mod that is on and does not load, `{id, reason, other, text}`: the resolver's
/// reason code (`not-installed`, `dependency-missing`, `claim`, ...), or the loader's own, `broken` (its `mod.toml`
/// is refused, or two copies claim its id) or `held` (its code waits for its warning or a build); `other` the mod,
/// feature, build or claim the reason names; `text` the Mods tab's words. `needs`: for each manifest mod that is on,
/// its dependencies on other mods, `[{dep: {kind, id, range}, state, have}]`, `state` `loads`, `wrong-version`,
/// `missing`, `off` or `wont-load`, `have` the version that loads, else the newest there.
///
/// `--on ID` and `--off ID` (each as often as needed) preview it: the resolution as if those mods were switched so
/// (`switched`, the same list back; nothing is written). A launcher's "switch on what it needs" asks this way.
pub(crate) fn resolve_cmd(rest: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("resolve", rest, &[], &["--on", "--off"])?;
    a.at_most("resolve", 0)?;
    let mut switched: Vec<(String, bool)> = Vec::new();
    for (flag, on) in [("--on", true), ("--off", false)] {
        for id in a.values(flag) {
            if switched.iter().any(|(s, _)| s == id) {
                return Err(Error::Usage(format!("mod resolve: {id} is named twice")));
            }
            switched.push((id.to_owned(), on));
        }
    }
    if !switched.is_empty() && cx.profile_dir.is_none() {
        return Err(Error::Usage("mod resolve --on/--off: a profile's mods are switched (--profile)".into()));
    }
    let st = mods_state::read_with(cx, cx.profile_dir.clone(), &switched);
    let res = st.loader.resolved();
    let order = order_ids(&st);
    let mut off = Vec::new();
    // (a mod of the emulators' layout has no needs to resolve, but the build may have left it out whole)
    for r in st.loader.rows().iter().filter(|r| r.enabled && (r.is_manifest() || r.held.is_some())) {
        match r.state {
            State::Broken | State::Held => off.push(json!({
                "id": r.id, "reason": if r.state == State::Broken { "broken" } else { "held" }, "other": null,
                "text": r.why,
            })),
            _ => {
                if let Some(o) = res.result.off_of(&r.id) {
                    off.push(json!({"id": o.id, "reason": o.reason.code(), "other": o.other, "text": o.reason.text()}));
                }
            }
        }
    }
    let installed: Vec<&ModManifest> = res.installed.iter().map(Arc::as_ref).collect();
    let on = |id: &str| st.loader.rows().iter().any(|r| r.id == id && r.enabled);
    let mut needs = serde_json::Map::new();
    for r in st.loader.rows().iter().filter(|r| r.enabled && r.is_manifest()) {
        let Some(m) = manifest_of(&st, r) else { continue };
        let list: Vec<Value> = resolve::needs(&installed, &res.result, &m, on)
            .into_iter()
            .map(
                |n| json!({"dep": normal::dep(&n.dep), "state": n.state.code(), "have": n.have.map(|v| v.to_string())}),
            )
            .collect();
        if !list.is_empty() {
            needs.insert(r.id.clone(), Value::Array(list));
        }
    }
    out.line(format!("loads, in order: {}", if order.is_empty() { "nothing".into() } else { order.join(", ") }));
    for o in &off {
        out.line(format!("{}: not loaded: {}", o["id"].as_str().unwrap_or_default(), o["text"].as_str().unwrap_or("")));
    }
    for (id, list) in &needs {
        for n in list.as_array().into_iter().flatten() {
            if n["state"] != NeedState::Loads.code() {
                out.line(format!(
                    "{id} needs {} {}: {}",
                    n["dep"]["id"].as_str().unwrap_or_default(),
                    n["dep"]["range"].as_str().unwrap_or_default(),
                    n["state"].as_str().unwrap_or_default()
                ));
            }
        }
    }
    let switched: Vec<Value> = switched.iter().map(|(id, on)| json!({"id": id, "on": on})).collect();
    out.result(json!({
        "format": FORMAT, "game": st.places.json(), "switched": switched, "order": order, "off": off, "needs": needs,
    }));
    Ok(())
}

/// `mod build-state`: `{format, game, rebuild, mods}`, what the game folder's last build put in against what the
/// profile's mods have now. `rebuild`: the mods that are on whose code waits for a build (the Mods tab's Restart to
/// apply). `mods`: each mod with code or ExeFS patches of its own, `{id, on, ...}` with `installed`'s `build` fields.
///
/// A profile that names no game files yet has no build to compare with: refused, `no_game`.
pub(crate) fn build_state(cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let st = mods_state::read(cx);
    if !st.places.game_named {
        let profile = st.places.profile.as_deref().map_or_else(String::new, |p| format!(" {}", p.display()));
        return Err(OpError::new(
            "no_game",
            format!(
                "Longshot isn't set up yet: the profile{profile} names no game files, so nothing is built for it. Set \
                 it up with your launcher, or play once with --game <your .nup file or dump folder>"
            ),
        )
        .into());
    }
    let rebuild = st.loader.rebuild_needed();
    let mut mods = Vec::new();
    for r in st.loader.rows() {
        if r.code_hash.is_none() && r.exefs.is_none() && r.modules.is_empty() {
            continue;
        }
        let mut v = build_json(r);
        v["id"] = r.id.clone().into();
        v["on"] = r.enabled.into();
        out.line(format!(
            "{}: {}{}",
            r.id,
            v["code"].as_str().unwrap_or_default(),
            match &r.exefs {
                Some(e) => format!(", ExeFS {} of {} built, {} waiting", e.built, e.files, e.waiting),
                None => String::new(),
            }
        ));
        mods.push(v);
    }
    if !st.places.built && st.places.stamp.is_some() {
        out.line("the profile's code mods have no build yet: the next Play builds them in");
    }
    out.result(json!({"format": FORMAT, "game": st.places.json(), "rebuild": rebuild, "mods": mods}));
    Ok(())
}

/// The `languages` document, `{format, game, chosen, languages, left_out}`: the choices of the Game language row at the
/// profile's next start, for a launcher's own Game language (it keeps no list of its own). `languages`: the game's 16,
/// then each game language a mod on adds (docs/modding/i18n.md#game-languages), each `{id, name, base, mod}` (`mod` null
/// for the game's; `id` is what `game_language=` holds). `chosen`: the profile's settings' `game_language`, as written,
/// null for none. `left_out`: a mod's language the game leaves out, `{id, mod, why}`.
pub(crate) fn languages_document(st: &ModsState) -> Value {
    use api::game_languages as gl;
    let mut langs: Vec<Value> = gl::STOCK
        .iter()
        .zip(gl::STOCK_NAMES)
        .map(|(id, name)| json!({"id": id, "name": name, "base": id, "mod": null}))
        .collect();
    let (kept, left) = gl::keep(st.loader.game_languages());
    langs.extend(
        kept.iter().map(|a| json!({"id": a.lang.id, "name": a.lang.name, "base": a.lang.base, "mod": a.mod_id})),
    );
    let left: Vec<Value> = left.iter().map(|(a, why)| json!({"id": a.lang.id, "mod": a.mod_id, "why": why})).collect();
    let chosen = st.places.profile.as_deref().and_then(chosen_language);
    json!({"format": FORMAT, "game": st.places.json(), "chosen": chosen, "languages": langs, "left_out": left})
}

/// The profile's settings' `game_language`, as written (`settings/settings.toml`'s, else an older `settings.ini`'s).
fn chosen_language(profile: &Path) -> Option<String> {
    let dir = crate::packs::parent(profile).unwrap_or(profile).join(launcher_profile::SETTINGS_DIR);
    for name in ["settings.toml", "settings.ini"] {
        let Ok(text) = std::fs::read_to_string(dir.join(name)) else { continue };
        let found = text.lines().rev().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "game_language").then(|| v.trim().trim_matches('"').to_owned())
        });
        if let Some(v) = found.filter(|v| !v.is_empty()) {
            return Some(v);
        }
    }
    None
}

/// The name of the Game language row's value `n`, as the row shows it; `None` for Auto (0) or past the languages.
fn language_name(n: i64) -> Option<String> {
    use api::game_languages as gl;
    let code = gl::row_code(n)?;
    let stock = gl::STOCK.iter().zip(gl::STOCK_NAMES).find(|(c, _)| **c == code).map(|(_, name)| name.to_owned());
    stock.or_else(|| gl::find(&code).map(|a| a.lang.name))
}

/// `mod languages`: the [`languages_document`] of the profile's next start, a line a language for a person.
pub(crate) fn languages(cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let st = mods_state::read(cx);
    let doc = languages_document(&st);
    for l in doc["languages"].as_array().into_iter().flatten() {
        let from = l["mod"]
            .as_str()
            .map(|m| format!(" (from {m}, played in {})", l["base"].as_str().unwrap_or("")))
            .unwrap_or_default();
        let chosen =
            if doc["chosen"].as_str().is_some_and(|c| l["id"].as_str().is_some_and(|i| i.eq_ignore_ascii_case(c))) {
                " [chosen]"
            } else {
                ""
            };
        out.line(format!("{}: {}{from}{chosen}", l["id"].as_str().unwrap_or(""), l["name"].as_str().unwrap_or("")));
    }
    for l in doc["left_out"].as_array().into_iter().flatten() {
        out.line(format!(
            "{} of {}: left out, {}",
            l["id"].as_str().unwrap_or(""),
            l["mod"].as_str().unwrap_or(""),
            l["why"].as_str().unwrap_or("")
        ));
    }
    out.result(doc);
    Ok(())
}

/// The user folder the game keeps its mods' stores in (`host/hos_main.c`'s `saves_dir`): `%APPDATA%\Longshot` on
/// Windows, `$XDG_DATA_HOME/longshot` or `~/.local/share/longshot` elsewhere; `None` when the environment names none.
/// A portable launcher's games use their profile's `user/` instead.
fn user_dir(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if cfg!(windows) {
        return get("APPDATA").filter(|a| !a.is_empty()).map(|a| Path::new(&a).join("Longshot"));
    }
    let data = get("XDG_DATA_HOME").filter(|x| x.starts_with('/')).map(PathBuf::from);
    let home = || get("HOME").filter(|h| h.starts_with('/')).map(|h| Path::new(&h).join(".local/share"));
    data.or_else(home).map(|d| d.join("longshot"))
}

/// The mods' stores as the game opens them for the profile (`longshot_game::runtime::services_config`):
/// `<user>/modstore`, the profile's scope named by its `profile.json`'s path, the save stores under its `saves/`.
fn storage_config(user: &Path, profile: Option<&Path>, disk: Arc<dyn Disk>) -> StorageConfig {
    let pack = profile.filter(|p| crate::packs::parent(p).is_some());
    StorageConfig {
        disk,
        root: pack.unwrap_or(user).join("modstore"),
        save_root: profile.map(|p| p.join(profile_mods::SAVES).join("modstore")),
        save_profile: None,
        mods_list: profile
            .filter(|_| pack.is_none())
            .map(|p| p.join(profile_mods::FILE).to_string_lossy().into_owned()),
        save_user: Box::new(|| None),
    }
}

fn default_user(profile: Option<&Path>, game_dir: &Path) -> PathBuf {
    if let Some(data) = build_core::portable::own_data() {
        profile.unwrap_or(&data).join("user")
    } else {
        user_dir(|k| std::env::var(k).ok()).unwrap_or_else(|| game_dir.join("user"))
    }
}

mod pack_settings;
pub(crate) use pack_settings::{copy_profile_settings, pack_presets};

/// One `--set` value: JSON text (`true`, `3`, `"#ff0000"`, `{"key": "F1", "pad": null}`), else the text itself as a
/// string.
fn set_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

/// `mod settings <id> [--set KEY=VALUE]... [--reset [KEY]...] [--user DIR]`: the mod's declared settings with their
/// values now, `{format, id, version, settings: [setting + {value, is_default, editable}]}`, each setting in the
/// one-setting format ([`normal::setting`]).
///
/// `--set` and `--reset` (every key, or those named) change them the way the game's Mods tab does
/// ([`Settings::player_set`]): the options file under its key for `"store": "options"`, else the mod's own settings
/// store in its scope; a setting of scope `save` is the game's alone (it follows the save slot), one of `"store":
/// "run"` lives for a run only. While the game runs for the profile (its play holds the profile) nothing is changed:
/// the game keeps its settings in memory and would write over them (`game_running`). `--user`: the game's user folder,
/// where the mods' stores are (default the one the game chooses).
pub(crate) fn settings(rest: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("settings", rest, &["--reset"], &["--set", "--user"])?;
    let Some((id, keys)) = a.plain.split_first() else {
        return Err(Error::Usage("mod settings <id> [--set KEY=VALUE]... [--reset [KEY]...]".into()));
    };
    if !keys.is_empty() && !a.has("--reset") {
        return Err(Error::Usage(format!("mod settings: unexpected argument {}", keys[0])));
    }
    let sets: Vec<(String, Value)> = a
        .values("--set")
        .map(|s| {
            s.split_once('=')
                .map(|(k, v)| (k.trim().to_owned(), set_value(v)))
                .ok_or_else(|| Error::Usage(format!("mod settings: --set {s}: KEY=VALUE")))
        })
        .collect::<Result<_>>()?;
    let writes = !sets.is_empty() || a.has("--reset");
    let st = mods_state::read(cx);
    let row = st.loader.rows().iter().find(|r| r.id == *id && r.is_manifest());
    let Some(m) = row.and_then(|r| manifest_of(&st, r)) else {
        return Err(OpError::new("not_found", format!("{id}: no mod of that id the game would read")).into());
    };
    let profile = st.places.profile.clone();
    let user = match a.value("--user") {
        Some(u) => PathBuf::from(u),
        None => default_user(profile.as_deref(), &st.places.game_dir),
    };
    // (a change holds the profile's play lock until it is written: no game starts for the profile meanwhile, whose own
    // settings write would race this one. Held already: the game is running, and changes them itself)
    let parent = profile.as_deref().and_then(crate::packs::parent);
    let _play = match (writes, parent.or(profile.as_deref())) {
        (true, Some(p)) => match build_base::lock::ProfileLock::take(p) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => {
                return Err(OpError::new(
                    "game_running",
                    format!("{id}: the game is running for this profile: change its settings in the game's Mods tab"),
                )
                .into());
            }
            Err(e) => return Err(Error::Failed(format!("{id}: the profile's play lock: {e}"))),
        },
        _ => None,
    };
    let os: Arc<dyn Disk> = Arc::new(OsDisk);
    let disk: Arc<dyn Disk> = if writes { Arc::new(mods_state::FileDisk(os)) } else { Arc::new(ReadOnly(os)) };
    let mut storage = Storage::new(storage_config(&user, profile.as_deref(), disk));
    // (the Game language row's list goes on with the languages the mods on add, as the game's does)
    if m.settings.iter().any(|s| s.native.codec == api::settings::Codec::Language) {
        api::game_languages::publish(st.loader.game_languages());
    }
    // (a change made under the edit lock of the profile, or of the settings file's folder without one, from before the
    // file is read until it is written: two at once would undo each other's, the second's failed first write taking
    // away the file the first wrote)
    let _parent = if writes { parent.map(crate::profile::edit_lock).transpose()? } else { None };
    let _lock = match (writes, profile.as_deref(), st.places.options.parent()) {
        (true, Some(p), _) | (true, None, Some(p)) => Some(crate::profile::edit_lock(p)?),
        _ => None,
    };
    let mut options = TomlFile::open(&st.places.options, Some(&st.places.options_old));
    if let (Some(_), Some(dir)) = (parent, profile.as_deref()) {
        options.pack = Some(api::settings::pack::PackSettings::open(dir));
    }
    let options = Arc::new(options);
    let mut service = Settings::new(Arc::clone(&options) as Arc<dyn OptionsFile>, Box::new(|_, _| None));
    let mut changes: Vec<(String, Option<Value>)> = sets.into_iter().map(|(k, v)| (k, Some(v))).collect();
    // (a reset of every key: Custom's remembered values forgotten too)
    let every = a.has("--reset") && keys.is_empty();
    if a.has("--reset") {
        // (every key: those this changes, a save's and a run's left to the game and a read-only one to the mod; a key
        // named of theirs is refused)
        let named: Vec<String> = if every {
            m.settings
                .iter()
                .filter(|s| !matches!(s.store, api::settings::Store::Save | api::settings::Store::Run))
                .filter(|s| !s.layout.read_only)
                .map(|s| s.id.clone())
                .collect()
        } else {
            keys.to_vec()
        };
        // (a preset's reset first: it fills its rows in, or puts Custom's back, and the rows' own resets after it leave
        // each at its default, whatever order the manifest declares them in)
        let is_preset =
            |k: &String| m.settings.iter().any(|s| s.preset_values.as_ref().is_some_and(|p| &p.setting == k));
        let (presets, rows): (Vec<String>, Vec<String>) = named.into_iter().partition(is_preset);
        changes.extend(presets.into_iter().chain(rows).map(|k| (k, None)));
    }
    let mut changed = Vec::new();
    for (key, value) in &changes {
        let Some((_, spec)) = m.setting(key) else {
            return Err(OpError::new("not_found", format!("{id}: no setting {key}")).into());
        };
        let refuse = |why: &str| -> Result<()> { Err(OpError::refused(format!("{id}: {key}: {why}")).into()) };
        match spec.store {
            api::settings::Store::Save => refuse("a setting of scope save follows the save slot: the game changes it")?,
            api::settings::Store::Run => refuse("kept for a run alone: there is nothing to change")?,
            _ => {}
        }
        if spec.layout.read_only {
            refuse("read-only: the mod writes it")?;
        }
        if let Some(v) = value
            && let Err(why) = api::manifest::setting::value_ok(spec, v)
        {
            return Err(OpError::new("bad_args", format!("{id}: {key} (a {}): {why}", spec.kind.name())).into());
        }
        let text = value.as_ref().map(Value::to_string);
        if !service.player_set(&mut storage, id, &m, key, text.as_deref(), true) {
            return Err(OpError::new(
                "failed",
                format!("{id}: {key}: not changed (its store was written by a newer version, or is full)"),
            )
            .into());
        }
        changed.push(key.clone());
    }
    if every {
        service.forget_custom_values(&mut storage, id, &m);
    }
    if writes {
        if !storage.wait_written(5_000_000_000) {
            return Err(Error::Failed(format!("{id}: its settings store could not be written in time")));
        }
        // (a store whose file was not written: said, and the options file left as it is too)
        if storage.write_failed() {
            return Err(Error::Failed(format!("{id}: its settings store could not be written")));
        }
        options.save().map_err(|e| Error::io(&st.places.options, e))?;
    }
    let rows = service.rows(id, &m, false, false, &storage);
    let list: Vec<Value> = rows
        .iter()
        .filter(|r| m.setting(&r.spec.id).is_some())
        .map(|r| {
            let mut v = normal::setting(&r.spec);
            let value: Value = serde_json::from_str(&r.value).unwrap_or(Value::Null);
            // (a choice's value is its option's index; its text, the option's label, is read-only)
            v["text"] = match r.spec.native.codec {
                api::settings::Codec::Language => value.as_i64().and_then(language_name),
                _ => None,
            }
            .unwrap_or_else(|| api::settings::value_text(&r.spec, &value))
            .into();
            v["value"] = value;
            // (a preset's row whose option's values were changed since: a launcher says "<option> (changed)")
            v["presetChanged"] = r.preset_changed.into();
            v["is_default"] = r.is_default.into();
            v["editable"] = (r.editable && !matches!(r.spec.store, api::settings::Store::Run)).into();
            v
        })
        .collect();
    for r in &list {
        let shown = if r["secret"] == true { "(secret)".to_owned() } else { r["value"].to_string() };
        let default = if r["is_default"] == true { " (default)" } else { "" };
        out.line(format!("{} = {shown}{default}", r["id"].as_str().unwrap_or_default()));
    }
    out.result(json!({
        "format": FORMAT, "id": id, "version": m.version.to_string(), "settings": list, "changed": changed,
    }));
    Ok(())
}

#[cfg(test)]
mod tests;
