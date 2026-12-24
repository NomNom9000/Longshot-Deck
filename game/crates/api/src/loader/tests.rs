use std::borrow::Cow;
use std::sync::{Arc, LazyLock};

use super::*;
use crate::disk::{EditLock, FaultDisk, Locking, MemDisk, Taker};
use crate::mods::{Manifest, ModCx, ModError};
use crate::script::StartError;
use crate::value::Value;

/// The `"from"` of the mod folder `dir` on `disk`, as the loader reads it (B6: what a trust file's entry must name).
fn disk_from(disk: &dyn Disk, dir: &str) -> String {
    code_mods::from_content(&code_mods::InTree { tree: &exefs::DiskTree(disk), dir: Path::new(dir) })
}

/// The `"from"` of the mod folder `dir` on the real disk.
fn fs_from(dir: &Path) -> String {
    code_mods::from_content(&code_mods::InTree { tree: &code_mods::Fs, dir })
}

#[derive(Default)]
struct Scripts {
    started: Vec<String>,
    stopped: Vec<String>,
    fired: Vec<(u16, Option<String>)>,
    reap: Vec<(ModId, crate::script::Stop)>,
    fail: Option<String>,
    /// What the entry of `fail` threw, when not "its entry threw".
    fail_why: Option<String>,
    /// What a reload's `check` gives (`None`: the new code compiles).
    check_fails: Option<String>,
    /// What the loader asked, in order: `fire <path> <to>`, `take <id>`, `stop <id>`, `start <id>`.
    calls: Vec<String>,
    /// What `take_kept` gives.
    kept: Vec<(String, Result<crate::value::Json, String>)>,
    /// A mod whose `dev.reloading` listener faults it out.
    faults_on_reloading: Option<String>,
    /// Mods stopped by their faults, waiting for the reap.
    faulted: Vec<String>,
}

impl ScriptHost for Scripts {
    fn start(&mut self, _: &MainThread, _: &mut Services, m: &ScriptMod) -> Result<(), StartError> {
        if self.fail.as_deref() == Some(m.id.as_str()) {
            return Err(StartError(self.fail_why.clone().unwrap_or_else(|| "its entry threw".into())));
        }
        self.started.push(m.id.to_string());
        self.calls.push(format!("start {}", m.id));
        self.faulted.retain(|f| f != m.id.as_str());
        Ok(())
    }
    fn check(&mut self, m: &ScriptMod) -> Result<(), String> {
        self.calls.push(format!("check {}", m.id));
        self.check_fails.clone().map_or(Ok(()), Err)
    }
    fn frame_begin(&mut self, _: &MainThread, _: u64) {}
    fn fire(&mut self, _: &MainThread, _: &mut Services, event: u16, _: &Value, to: Option<&ModId>) {
        self.fired.push((event, to.map(ToString::to_string)));
        let path = crate::bindings::EVENTS[usize::from(event)].path;
        if matches!(path, "dev.reloading" | "stopping") {
            let to = to.map_or("all", ModId::as_str);
            self.calls.push(format!("fire {path} {to}"));
            if path == "dev.reloading" && self.faults_on_reloading.as_deref() == Some(to) {
                self.faulted.push(to.to_owned());
                self.reap.push((ModId::new(to), crate::script::Stop::plain("its listener threw 3 times")));
            }
        }
    }
    fn settle(&mut self, _: &MainThread, _: &mut Services) {}
    fn frame_end(&mut self, _: &MainThread) {}
    fn stop(&mut self, _: &MainThread, id: &ModId, why: &str) {
        self.stopped.push(id.to_string());
        self.calls.push(format!("stop {id}"));
        self.reap.push((id.clone(), crate::script::Stop::plain(why)));
    }
    fn reap(&mut self, _: &MainThread) -> Vec<(ModId, crate::script::Stop)> {
        std::mem::take(&mut self.reap)
    }
    fn take_kept(&mut self, id: &ModId) -> Vec<(String, Result<crate::value::Json, String>)> {
        self.calls.push(format!("take {id}"));
        std::mem::take(&mut self.kept)
    }
    fn stopped(&self, id: &ModId) -> bool {
        self.faulted.iter().any(|f| f == id.as_str())
    }
}

fn no_switch(_: &str) -> Option<String> {
    None
}

fn confined() -> bool {
    true
}

fn not_sandboxed() -> bool {
    false
}

pub(super) fn config(disk: &Arc<MemDisk>, native: &'static [NativeMod]) -> LoaderConfig {
    LoaderConfig {
        disk: Arc::clone(disk) as Arc<dyn Disk>,
        packages: Arc::new(NoPackages),
        game_dir: "/g".into(),
        profile: Some("/p".into()),
        dev_mods: Vec::new(),
        cache_dir: "/g/modcache".into(),
        longshot: Some(Version::new(0, 9, 0)),
        nightly: None,
        api: (0, 3),
        game_build: None,
        features: Vec::new(),
        system_table: SystemTable::default(),
        native,
        safe_start: false,
        switch: no_switch,
        confined,
        held_why: String::new,
        sandboxed: not_sandboxed,
        trust_request: None,
        systems_off: Vec::new(),
    }
}

fn script_mod(id: &str, perms: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nentry = \"main.js\"\n\
         permissions = [{perms}]\n"
    )
}

/// The services as they are with the Mods tab drawing the permission prompt.
fn prompting(services: &Services) {
    use crate::services::host::{Drawn, Hosts};
    services.set_hosts(Hosts { drawn: Drawn { prompts: true, ..Drawn::default() }, ..Hosts::default() });
}

/// A player's script in a game the sandbox could not confine is held with the sandbox's own reason (what was not
/// confined and what lets it), not a general line.
#[test]
fn a_script_held_by_the_sandbox_says_the_sandboxs_reason() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/lib/mod.toml", script_mod("a/lib", ""));
    disk.put("/p/mods/a/lib/main.js", "");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/lib\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(LoaderConfig {
        confined: || false,
        held_why: || "user namespaces are blocked (sysctl user.max_user_namespaces=0)".to_owned(),
        ..config(&disk, &[])
    });
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    let row = &l.rows()[l.row("a/lib").unwrap()];
    assert_eq!(row.state, State::Cannot);
    assert!(row.why.contains("user.max_user_namespaces=0"), "{}", row.why);
}

#[test]
fn rows_follow_the_list_and_scripts_start_one_a_frame() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/mods/a/lib/mod.toml", script_mod("a/lib", ""));
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/elsewhere/mod.toml", script_mod("b/other", "")); // (directly in mods/: any id)
    disk.put("/p/mods/c/wrong/mod.toml", script_mod("c/right", "")); // (misplaced)
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/hud\",\"on\":true,\"granted\":[\"storage\"]},{\"id\":\"a/lib\",\"on\":true}],\"later\":1}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["a/hud", "a/lib", "b/other", "local/c/wrong", "local/grass"]);
    let state = |l: &Loader, id: &str| l.rows()[l.row(id).unwrap()].state;
    assert_eq!(state(&l, "a/hud"), State::Pending);
    assert_eq!(state(&l, "b/other"), State::Off, "a manifest mod the list does not name is off");
    assert_eq!(state(&l, "local/c/wrong"), State::Broken);
    assert!(l.loads("local/grass"));
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud", "a/lib"], "in load order, one a frame");
    assert_eq!(state(&l, "a/hud"), State::Running);
    let snap = l.tab().snapshot(false);
    assert_eq!(snap.rows.len(), 5);
    assert_eq!(snap.rows[0].note, "Running.");
}

/// The start's count ([`TabSnapshot::startup_failed`]): the mods on that did not load or start, given once every mod
/// has had its start. A switch is not a failure, made while others are still starting or later.
#[test]
fn the_starts_failures_are_counted_once_every_mod_has_had_its_start() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/lib", "a/user", "a/base", "a/after", "a/bad", "a/off"] {
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    for id in ["a/lib", "a/base", "a/bad", "a/off"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
    }
    disk.put("/p/mods/a/user/mod.toml", script_mod("a/user", "") + "dependencies = [\"a/lib\"]\n");
    disk.put("/p/mods/a/after/mod.toml", script_mod("a/after", "") + "dependencies = [\"a/base\"]\n");
    disk.put("/p/mods/a/needs/mod.toml", script_mod("a/needs", "") + "dependencies = [\"a/missing\"]\n");
    disk.put("/p/mods/a/needs/main.js", "");
    disk.put("/p/mods/a/waits/mod.toml", script_mod("a/waits", "\"input.write\""));
    disk.put("/p/mods/a/waits/main.js", "");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/lib\",\"on\":true},{\"id\":\"a/user\",\"on\":true},{\"id\":\"a/base\",\"on\":true},\
         {\"id\":\"a/after\",\"on\":true},{\"id\":\"a/bad\",\"on\":true},{\"id\":\"a/needs\",\"on\":true},\
         {\"id\":\"a/waits\",\"on\":true},{\"id\":\"a/off\",\"on\":false}]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.tab().snapshot(false).startup_failed, None, "none has had its start");
    let mut s = Scripts { fail: Some("a/bad".into()), ..Scripts::default() };
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/lib", "a/user"]);
    // (while others still start: a/lib off stops a/user, which had started, and a/base off before a/after's turn)
    l.tab().edit(Edit::Switch { id: "a/lib".into(), on: false });
    l.tab().edit(Edit::Switch { id: "a/base".into(), on: false });
    assert_eq!(l.tab().snapshot(false).startup_failed, None, "others still to start");
    for _ in 0..6 {
        l.frame(&main, &mut services, &mut s);
    }
    let state = |l: &Loader, id: &str| l.rows()[l.row(id).unwrap()].state;
    assert_eq!(state(&l, "a/user"), State::NotLoaded);
    assert_eq!(state(&l, "a/after"), State::NotLoaded);
    // (a/bad's entry threw and a/needs lacks a mod; a/waits waits for the player and a/off is off)
    assert_eq!(l.tab().snapshot(false).startup_failed, Some(2));
    // (nor does a switch afterwards move it)
    l.tab().edit(Edit::Switch { id: "a/bad".into(), on: false });
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.tab().snapshot(false).startup_failed, Some(2));
}

/// A mod that failed and is switched off while others still start is off, not a failure to tell of: one the start ruled
/// out, and one whose own start failed.
#[test]
fn a_failed_mod_switched_off_before_the_count_is_given_is_left_out() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/bad", "a/one", "a/two", "a/needs", "a/kept"] {
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    for id in ["a/bad", "a/one", "a/two"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
    }
    for id in ["a/needs", "a/kept"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, "") + "dependencies = [\"a/missing\"]\n");
    }
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/bad\",\"on\":true},{\"id\":\"a/one\",\"on\":true},{\"id\":\"a/two\",\"on\":true},\
         {\"id\":\"a/needs\",\"on\":true},{\"id\":\"a/kept\",\"on\":true}]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts { fail: Some("a/bad".into()), ..Scripts::default() };
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/bad").unwrap()].state, State::Failed);
    l.tab().edit(Edit::Switch { id: "a/bad".into(), on: false });
    l.tab().edit(Edit::Switch { id: "a/needs".into(), on: false });
    assert_eq!(l.tab().snapshot(false).startup_failed, None, "others still to start");
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(s.started, ["a/one", "a/two"]);
    assert_eq!(l.tab().snapshot(false).startup_failed, Some(1), "a/kept alone");
}

#[test]
fn a_mod_without_its_grant_waits_and_the_prompt_asks() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\", \"input.write\""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let r = &l.rows()[0];
    assert_eq!(r.state, State::Waits);
    // (a medium one: the low one beside it is asked too, as the mod is not quiet)
    assert!(r.why.starts_with("it waits for the player to grant: storage, input.write."), "{}", r.why);
    let prompt = l.tab().snapshot(false).prompt.clone().expect("the game asks");
    assert_eq!(prompt.mod_id, "a/hud");
    services.perms.borrow().answer(prompt.serial, true);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud"]);
    assert_eq!(granted_in_file(&disk, "a/hud"), ["input.write", "storage"]);
}

/// The names `profile.json` grants the mod `id` (its `"granted"`).
fn granted_in_file(disk: &MemDisk, id: &str) -> Vec<String> {
    let text = disk.text("/p/profile.json").expect("profile.json");
    let list = list::ModsList::parse(text.as_bytes()).expect("a list");
    list.entry(id).and_then(|m| m.raw("granted")).map(trust::names).unwrap_or_default()
}

/// The names of the profile.json entry of `id`'s `"unasked"`: what was given it without asking (#4048).
fn unasked_in_file(disk: &MemDisk, id: &str) -> Vec<String> {
    let text = disk.text("/p/profile.json").expect("profile.json");
    let list = list::ModsList::parse(text.as_bytes()).expect("a list");
    list.entry(id).and_then(|m| m.raw("unasked")).map(trust::names).unwrap_or_default()
}

/// A mod whose permissions are all of the low risk, with no way off the PC (#4048): neither its start nor its switch in
/// the Mods tab asks; what it is given is kept in profile.json's "unasked", never in "granted", which an older Longshot
/// reads as the player's yes.
#[test]
fn a_quiet_mod_starts_and_is_switched_on_with_no_prompt_its_grants_kept() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/map/mod.toml", script_mod("a/map", "\"state.read\", \"map.draw\", \"ui.hud\""));
    disk.put("/p/mods/a/map/main.js", "");
    disk.put("/p/mods/a/later/mod.toml", script_mod("a/later", "\"storage\""));
    disk.put("/p/mods/a/later/main.js", "");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/map\",\"on\":true},{\"id\":\"a/later\",\"on\":false}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[l.row("a/map").unwrap()].state, State::Pending, "{}", l.rows()[0].why);
    assert!(l.tab().snapshot(false).prompt.is_none(), "nothing asked");
    assert_eq!(unasked_in_file(&disk, "a/map"), ["map.draw", "state.read", "ui.hud"], "kept apart");
    assert!(granted_in_file(&disk, "a/map").is_empty(), "never as the player's yes");
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/map"]);
    // (turned on in the Mods tab: on at once, granted, no prompt)
    l.tab().edit(Edit::Switch { id: "a/later".into(), on: true });
    l.frame(&main, &mut services, &mut s);
    assert!(l.tab().snapshot(false).prompt.is_none(), "nothing asked");
    assert!(l.rows()[l.row("a/later").unwrap()].enabled);
    assert_eq!(unasked_in_file(&disk, "a/later"), ["storage"]);
}

/// A permission the player took back that a mod now requires is asked for, never given without asking again (#4048):
/// at the start, and at the switch in the Mods tab.
#[test]
fn a_quiet_mod_is_asked_for_a_taken_back_one_it_now_requires() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/map/mod.toml", script_mod("a/map", "\"state.read\", \"ui.hud\""));
    disk.put("/p/mods/a/map/main.js", "");
    disk.put("/p/mods/a/later/mod.toml", script_mod("a/later", "\"storage\""));
    disk.put("/p/mods/a/later/main.js", "");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/map\",\"on\":true,\"takenBack\":[\"ui.hud\"]},\
         {\"id\":\"a/later\",\"on\":false,\"takenBack\":[\"storage\"]}]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let r = &l.rows()[l.row("a/map").unwrap()];
    assert_eq!(r.state, State::Waits, "{}", r.why);
    assert!(r.why.starts_with("it waits for the player to grant: ui.hud."), "{}", r.why);
    let prompt = l.tab().snapshot(false).prompt.clone().expect("the game asks at the start");
    assert_eq!(prompt.asked.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["ui.hud"]);
    assert_eq!(unasked_in_file(&disk, "a/map"), ["state.read"], "the other one given without asking");
    services.perms.borrow().answer(prompt.serial, false);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    // (turned on in the Mods tab: asked, not switched on before the answer)
    l.tab().edit(Edit::Switch { id: "a/later".into(), on: true });
    l.frame(&main, &mut services, &mut s);
    let prompt = l.tab().snapshot(false).prompt.clone().expect("the game asks at the switch");
    assert_eq!(prompt.mod_id, "a/later");
    assert!(!l.rows()[l.row("a/later").unwrap()].enabled);
}

/// A quiet mod's grants are kept apart as given unasked (#4048): its next version, which may reach a server, is asked
/// for everything it requires, the reads granted unasked before included, and a yes makes them the player's.
#[test]
fn a_quiet_mods_update_that_may_reach_a_server_is_asked_for_what_it_had_unasked() {
    let disk = Arc::new(MemDisk::new());
    let reads = "\"state.read\", \"map.draw\"";
    disk.put("/p/mods/a/map/mod.toml", script_mod("a/map", reads));
    disk.put("/p/mods/a/map/main.js", "");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/map\",\"on\":true}]}");
    let main = MainThread::for_tests();
    {
        let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        prompting(&services);
        let mut l = Loader::new(config(&disk, &[]));
        l.start(&main, &mut services);
        assert_eq!(l.rows()[0].state, State::Pending, "{}", l.rows()[0].why);
    }
    let text = disk.text("/p/profile.json").unwrap();
    let list = list::ModsList::parse(text.as_bytes()).unwrap();
    let unasked = list.entry("a/map").and_then(|m| m.raw("unasked")).map(trust::names).unwrap_or_default();
    assert_eq!(unasked, ["map.draw", "state.read"], "kept apart as given unasked: {text}");
    // (version 2: the same reads, and a server it may reach)
    let v2 = script_mod("a/map", reads).replace("1.0.0", "2.0.0") + "optionalPermissions = [\"net:https://x.org\"]\n";
    disk.put("/p/mods/a/map/mod.toml", v2);
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let r = &l.rows()[0];
    assert_eq!(r.state, State::Waits, "not started on grants the player never gave");
    assert!(r.why.starts_with("it waits for the player to grant: state.read, map.draw."), "{}", r.why);
    let prompt = l.tab().snapshot(false).prompt.clone().expect("the game asks");
    let mut asked: Vec<&str> = prompt.asked.iter().map(|a| a.name.as_str()).collect();
    asked.sort_unstable();
    assert_eq!(asked, ["map.draw", "state.read"], "the reads it had unasked are listed");
    services.perms.borrow().answer(prompt.serial, true);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/map"]);
    assert_eq!(granted_in_file(&disk, "a/map"), ["map.draw", "state.read"]);
    let text = disk.text("/p/profile.json").unwrap();
    let list = list::ModsList::parse(text.as_bytes()).unwrap();
    assert!(list.entry("a/map").unwrap().raw("unasked").is_none(), "the player's yes now: {text}");
}

/// A host whose renderer draws no permission prompt (`Drawn::prompts` false): a mod that lacks a grant waits, saying
/// where to grant it, and no prompt waits for an answer that cannot come.
#[test]
fn with_no_prompt_drawn_a_mod_without_its_grant_says_where_to_grant_it() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"input.write\""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let r = &l.rows()[0];
    assert_eq!(r.state, State::Waits);
    assert!(r.why.contains("cannot ask"), "{}", r.why);
    assert!(r.why.contains("\"granted\": [\"input.write\"]"), "{}", r.why);
    assert!(l.tab().snapshot(false).prompt.is_none(), "no prompt waits for an answer that cannot come");
}

#[test]
fn a_switch_in_the_tab_keeps_what_the_file_holds() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"gone/away\",\"x\":[1]},{\"id\":\"local/trees\",\"on\":true}],\"keep\":true}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/trees".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let text = disk.text("/p/profile.json").unwrap();
    assert_eq!(
        text,
        "{\n  \"mods\": [\n    { \"id\": \"gone/away\", \"on\": true, \"x\": [1] },\n    { \"id\": \"local/trees\", \
         \"on\": false },\n    { \"id\": \"local/grass\", \"on\": true, \"path\": \"mods/grass\" }\n  ],\n  \"keep\": true\n}\n"
    );
    assert_eq!(l.tab().snapshot(false).edits, 1);
}

/// A profile's list (`LONGSHOT_PROFILE`'s `profile.json`): the tab's switch is written under `"on"`, every other key
/// of the profile kept in its place, a manual mod new to it with its `"path"`; its trust file is `trust.json` beside it.
#[test]
fn the_mods_tab_writes_a_profiles_mods() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    disk.put(
        "/p/profile.json",
        "{\"v\": 1, \"name\": \"Ana\", \"mods\": [{\"id\": \"local/trees\", \"on\": true, \"x\": 7}], \"game\": \
         \"/games/game.nup\", \"upscalers\": [\"dlss\"]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert!(l.rows().iter().all(|r| r.enabled), "{:?}", l.rows().iter().map(|r| &r.id).collect::<Vec<_>>());
    l.tab().edit(Edit::Switch { id: "local/trees".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let text = disk.text("/p/profile.json").unwrap();
    assert_eq!(
        text,
        "{\n  \"v\": 1,\n  \"name\": \"Ana\",\n  \"mods\": [\n    { \"id\": \"local/trees\", \"on\": false, \"x\": 7 },\n    \
         { \"id\": \"local/grass\", \"on\": true, \"path\": \"mods/grass\" }\n  ],\n  \"game\": \"/games/game.nup\",\n  \"upscalers\": [\"dlss\"]\n}\n"
    );
    use profile_mods::ProfileMods as _;
    let p = profile_mods::parse(&text).unwrap();
    assert_eq!(
        p.mods().iter().map(|m| (m.id.as_str(), m.on)).collect::<Vec<_>>(),
        [("local/trees", false), ("local/grass", true)]
    );
    assert_eq!(l.cfg.trust_path().as_deref(), Some(Path::new("/p/trust.json")));
    assert_eq!(l.cfg.mods_dir().as_deref(), Some(Path::new("/p/mods")));
}

/// With a channel to the builder, the tab's switches and order go to it (`set_mods`): the entries the profile has, in
/// the tab's order, and the loader writes nothing.
#[test]
fn with_a_list_sink_the_tab_sends_its_switches_and_writes_nothing() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    let profile =
        "{\"v\": 1, \"mods\": [{\"id\": \"local/trees\", \"on\": true}, {\"id\": \"local/grass\", \"on\": true}]}";
    disk.put("/p/profile.json", profile);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let cfg = config(&disk, &[]);
    let mut l = Loader::new(cfg);
    type Sent = Vec<Vec<super::SinkEntry>>;
    let sent: Arc<std::sync::Mutex<Sent>> = Arc::default();
    let s = Arc::clone(&sent);
    l.set_list_sink(Box::new(move |m| {
        s.lock().unwrap().push(m.to_vec());
        true
    }));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/trees".into(), on: false });
    let mut scripts = Scripts::default();
    l.frame(&main, &mut services, &mut scripts);
    assert_eq!(
        sent.lock().unwrap().last().cloned(),
        Some(vec![
            ("local/trees".to_owned(), false, None, crate::perms::GrantExtras::default()),
            ("local/grass".to_owned(), true, None, crate::perms::GrantExtras::default())
        ])
    );
    assert_eq!(disk.text("/p/profile.json").unwrap(), profile, "the builder writes the profile");
    assert!(!l.tab().snapshot(false).unsaved);
}

/// A profile's file that is not a list is never put aside: it is the launcher's, and more than the list.
#[test]
fn a_profiles_file_that_is_no_list_is_left_as_it_is() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    let bad = "{\"v\": 1, \"name\": \"Ana\", \"mods\": 3}";
    disk.put("/p/profile.json", bad);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/grass".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(disk.text("/p/profile.json").as_deref(), Some(bad));
    assert!(disk.text("/p/profile.json.bad").is_none());
}

/// A row tells the tab its note already says the list is bad (no text matched), and names its folder (no id cut).
#[test]
fn a_rows_note_says_the_bad_list_and_it_names_its_folder() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/My Hook/mod.toml", script_mod("a/hook", ""));
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    let mut folders: Vec<(&str, &str, bool)> =
        snap.rows.iter().map(|r| (r.id.as_str(), r.folder.as_str(), r.list_noted)).collect();
    folders.sort_unstable();
    assert_eq!(folders, [("a/hook", "My Hook", false), ("local/grass", "grass", false)]);
    disk.put("/p/profile.json", "{\"v\": 1, \"mods\": 3}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    assert!(snap.list_bad);
    for r in &snap.rows {
        assert!(r.list_noted && r.note.starts_with("The profile's profile.json is not a list"), "{}", r.note);
    }
}

struct Clock;

impl Mod for Clock {
    fn start(&mut self, _cx: &mut ModCx<'_>) -> Result<(), ModError> {
        Ok(())
    }
}

static CLOCK_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| Manifest {
    id: Cow::Borrowed("system/clock"),
    name: Cow::Borrowed("Clock"),
    version: Cow::Borrowed("1.0.0"),
    permissions: Cow::Borrowed(&["state.read"]),
    sites: Cow::Borrowed(&[]),
    settings: Cow::Borrowed(&[]),
    enabled: Enabled::Always,
    required: false,
});

static CLOCK: [NativeMod; 1] =
    [NativeMod { name: "clock", json: "", parsed: &CLOCK_MANIFEST, ctor: || Box::new(Clock) }];

#[test]
fn native_system_mods_come_first_on_as_their_manifest_says() {
    let disk = Arc::new(MemDisk::new());
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    disk.make_dirs(Path::new("/p"));
    let mut l = Loader::new(config(&disk, &CLOCK));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].id, "system/clock");
    assert!(l.rows()[0].enabled, "no entry in profile.json: on, as its manifest says");
}

#[test]
fn a_native_system_mod_starts_at_the_first_frame() {
    let disk = Arc::new(MemDisk::new());
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &CLOCK));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[0].state, State::Running);
    assert!(s.started.is_empty(), "never through the script host");
    l.tab().edit(Edit::Switch { id: "system/clock".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[0].state, State::Off, "a system mod's switch takes effect at once");
}

/// `system/<name>`, native, with one setting the menu shows (`required`: the player cannot switch it off).
fn lamp_manifest(id: &'static str, required: bool) -> Manifest {
    use crate::settings::{Format, NativeUse, Section, SettingDecl, SettingKind, SettingValue, Store};
    let section = Section { tab: "graphics".into(), heading: "".into(), order: 0, after: None, before: None };
    let decl = SettingDecl {
        key: "glow".into(),
        kind: SettingKind::Toggle,
        default: SettingValue::Bool(true),
        label: "Glow".into(),
        help: "".into(),
        section,
        restart: false,
        preset_exempt: false,
        store: Store::Options,
        legacy_id: None,
        renamed_from: Vec::new(),
        shown_if: None,
        locked_by: None,
        preset_values: None,
        format: Format::PLAIN,
        native: NativeUse::default(),
    };
    Manifest {
        id: Cow::Borrowed(id),
        name: Cow::Borrowed("Lamp"),
        version: Cow::Borrowed("1.0.0"),
        permissions: Cow::Borrowed(&[]),
        sites: Cow::Borrowed(&[]),
        settings: Cow::Owned(vec![decl]),
        enabled: Enabled::Always,
        required,
    }
}

static LAMP_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| lamp_manifest("system/lamp", false));
static LAMP: [NativeMod; 1] = [NativeMod { name: "lamp", json: "", parsed: &LAMP_MANIFEST, ctor: || Box::new(Clock) }];
static PILLAR_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| lamp_manifest("system/pillar", true));
static PILLAR: [NativeMod; 1] =
    [NativeMod { name: "pillar", json: "", parsed: &PILLAR_MANIFEST, ctor: || Box::new(Clock) }];

/// The menu's rows of `id` now.
fn menu_rows_of(services: &Services, id: &str) -> usize {
    let settings = services.settings.borrow();
    settings.publish_menu(&services.storage.borrow());
    settings.menu().rows().iter().filter(|r| r.mod_id == id).count()
}

/// The menu's `glow` row of `id`, its value, when it has one.
fn glow_of(services: &Services, id: &str) -> Option<crate::settings::SettingValue> {
    let settings = services.settings.borrow();
    settings.publish_menu(&services.storage.borrow());
    settings.menu().rows().iter().find(|r| r.mod_id == id && r.key == "glow").map(|r| r.value.clone())
}

/// A script mod's `mod.toml` with one toggle `glow` (on by default) the menu shows, kept in the options file.
fn glow_mod(id: &str) -> String {
    format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nentry = \"main.js\"\n\n\
         [[settings]]\nid = \"glow\"\ntype = \"toggle\"\nlabel = \"Glow\"\ndefault = true\nstore = \"options\"\n\
         place = {{ tab = \"graphics\" }}\n"
    )
}

/// Mod `id` (switched off in `profile.json`, or failing its start while `s.fail` names it): no menu row, and never
/// running, from the first frame. Switched on it starts and its row shows; the player's value set then is kept while
/// it is off again (or fails its start), and is the row's once it runs again.
fn rows_follow_the_switch(disk: &Arc<MemDisk>, cfg: LoaderConfig, id: &str, fails: bool) {
    use crate::settings::SettingValue;
    disk.put("/p/profile.json", format!("{{\"v\":1,\"mods\":[{{\"id\":\"{id}\",\"on\":{}}}]}}", fails));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    let mut s = Scripts { fail: fails.then(|| id.to_owned()), ..Scripts::default() };
    l.start(&main, &mut services);
    assert_eq!(glow_of(&services, id), None, "{id}: no row before the first frame");
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let i = l.row(id).expect("its row");
    assert_ne!(l.rows()[i].state, State::Running);
    assert_eq!(glow_of(&services, id), None, "{id}: an off (or failed) mod's rows are not the menu's");
    let switch = |l: &mut Loader, services: &mut Services, s: &mut Scripts, on: bool| {
        l.tab().edit(Edit::Switch { id: id.into(), on });
        l.frame(&main, services, s);
        l.frame(&main, services, s);
    };
    if fails {
        switch(&mut l, &mut services, &mut s, false);
        s.fail = None;
    }
    switch(&mut l, &mut services, &mut s, true);
    assert_eq!(l.rows()[i].state, State::Running, "{id}: {}", l.rows()[i].why);
    assert_eq!(glow_of(&services, id), Some(SettingValue::Bool(true)));
    // (the player sets it, then it goes off: its row goes, its value stays)
    services.settings.borrow().menu().set(id, "glow", SettingValue::Bool(false));
    services.settings.get_mut().fire(&main, services.storage.get_mut(), &[]);
    assert_eq!(glow_of(&services, id), Some(SettingValue::Bool(false)));
    switch(&mut l, &mut services, &mut s, false);
    assert_eq!(glow_of(&services, id), None, "{id}: switched off");
    if fails {
        // (on again, its start failing: still no row)
        s.fail = Some(id.to_owned());
        switch(&mut l, &mut services, &mut s, true);
        assert_ne!(l.rows()[i].state, State::Running);
        assert_eq!(glow_of(&services, id), None, "{id}: a failed start shows no row");
        switch(&mut l, &mut services, &mut s, false);
        s.fail = None;
    }
    switch(&mut l, &mut services, &mut s, true);
    assert_eq!(l.rows()[i].state, State::Running, "{id}: {}", l.rows()[i].why);
    assert_eq!(glow_of(&services, id), Some(SettingValue::Bool(false)), "{id}: the value kept while it was off");
}

/// Two player's mods `profile.json` lists on, running; one switched off while the game runs: that one stops, and the
/// other runs on. (Their rows are made off and the list turns them on: the live switch they start
/// with is the list's, or the first switch's pass would stop every mod the start turned on.)
#[test]
fn a_mod_switched_off_while_the_game_runs_stops_alone() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/one", "a/two"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/one","on":true},{"id":"a/two","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let (one, two) = (l.row("a/one").expect("its row"), l.row("a/two").expect("its row"));
    assert_eq!(l.rows()[one].state, State::Running, "{}", l.rows()[one].why);
    assert_eq!(l.rows()[two].state, State::Running, "{}", l.rows()[two].why);
    l.tab().edit(Edit::Switch { id: "a/two".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.rows()[two].state, State::Running, "a/two: switched off");
    assert_eq!(l.rows()[one].state, State::Running, "a/one runs on: {}", l.rows()[one].why);
}

/// A switch's pass while the game runs starts nothing the start held back: a mod the list turns on whose permission
/// is not granted still waits, unstarted, when another mod is switched off (its live switch is on now, and the pass
/// starts a switched-on mod only through `can_start`'s grants and the confinement's check).
#[test]
fn a_switch_while_the_game_runs_never_starts_a_mod_that_waits_for_its_permissions() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/one/mod.toml", script_mod("a/one", "\"input.write\""));
    disk.put("/p/mods/a/one/main.js", "");
    disk.put("/p/mods/a/two/mod.toml", script_mod("a/two", ""));
    disk.put("/p/mods/a/two/main.js", "");
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/one","on":true},{"id":"a/two","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let (one, two) = (l.row("a/one").expect("its row"), l.row("a/two").expect("its row"));
    assert_eq!(l.rows()[one].state, State::Waits, "a/one waits for input.write: {}", l.rows()[one].why);
    assert_eq!(l.rows()[two].state, State::Running, "{}", l.rows()[two].why);
    l.tab().edit(Edit::Switch { id: "a/two".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.rows()[two].state, State::Running, "a/two: switched off");
    assert_eq!(l.rows()[one].state, State::Waits, "a/one still waits, unstarted: {}", l.rows()[one].why);
    assert!(
        !s.calls.iter().any(|c| c.contains("a/one") && c.starts_with("start")),
        "a/one never started: {:?}",
        s.calls
    );
}

/// In a game the sandbox did not confine, a switch's pass starts no player's script: two listed mods held by the
/// sandbox (`Cannot`), one switched off while the game runs; the other stays held, never started.
#[test]
fn a_switch_in_a_game_not_confined_never_starts_a_held_script() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/one", "a/two"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/one","on":true},{"id":"a/two","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(LoaderConfig { confined: || false, ..config(&disk, &[]) });
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    let one = l.row("a/one").expect("its row");
    assert_eq!(l.rows()[one].state, State::Cannot, "held by the sandbox: {}", l.rows()[one].why);
    l.tab().edit(Edit::Switch { id: "a/two".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[one].state, State::Cannot, "a/one still held: {}", l.rows()[one].why);
    assert!(s.started.is_empty() && !s.calls.iter().any(|c| c.starts_with("start")), "nothing started: {:?}", s.calls);
}

#[test]
fn a_native_built_in_mod_switched_off_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    rows_follow_the_switch(&disk, config(&disk, &LAMP), "system/lamp", false);
}

/// A built-in script mod `system/<name>` with [`glow_mod`]'s setting, at the folder the program's embedded copies are read at.
fn system_glow(disk: &Arc<MemDisk>, name: &str) -> LoaderConfig {
    let dir = format!("/g/system_mods/{name}");
    disk.put(format!("{dir}/mod.toml"), glow_mod(&format!("system/{name}")));
    disk.put(format!("{dir}/main.js"), "");
    disk.make_dirs(Path::new("/p"));
    let sha = "0".repeat(64);
    let mut cfg = config(disk, &[]);
    cfg.system_table = SystemTable {
        mods: vec![crate::system::SystemEntry {
            name: name.to_owned().into(),
            sha256: sha.into(),
            on: true,
            always: true,
            required: false,
        }]
        .into(),
        ipc: Vec::new().into(),
    };
    cfg
}

/// A built-in mod the profile has no entry for yet (the player never switched it), switched with a channel to the
/// builder: its switch is sent too, before the player's own mods (where the builder writes the system mods' entries),
/// so that the builder keeps it; before, only the entries the profile had were sent and the switch was lost at the next
/// start.
#[test]
fn with_a_list_sink_a_built_in_mods_first_switch_is_sent() {
    let disk = Arc::new(MemDisk::new());
    let cfg = system_glow(&disk, "glow");
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    let profile = "{\"v\": 1, \"mods\": [{\"id\": \"local/grass\", \"on\": true}]}";
    disk.put("/p/profile.json", profile);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    type Sent = Vec<Vec<super::SinkEntry>>;
    let sent: Arc<std::sync::Mutex<Sent>> = Arc::default();
    let s = Arc::clone(&sent);
    l.set_list_sink(Box::new(move |m| {
        s.lock().unwrap().push(m.to_vec());
        true
    }));
    let mut scripts = Scripts::default();
    l.start(&main, &mut services);
    l.frame(&main, &mut services, &mut scripts);
    l.tab().edit(Edit::Switch { id: "system/glow".into(), on: false });
    l.frame(&main, &mut services, &mut scripts);
    assert_eq!(
        sent.lock().unwrap().last().cloned(),
        Some(vec![
            ("system/glow".to_owned(), false, None, crate::perms::GrantExtras::default()),
            ("local/grass".to_owned(), true, None, crate::perms::GrantExtras::default())
        ])
    );
    assert_eq!(disk.text("/p/profile.json").unwrap(), profile, "the builder writes the profile");
}

/// Without a channel to the builder the loader writes the profile itself: a built-in mod's first switch gets its entry
/// with the built-in mods' at the top of the list, as the builder places it.
#[test]
fn a_built_in_mods_first_switch_is_written_with_the_built_in_ones() {
    let disk = Arc::new(MemDisk::new());
    let cfg = system_glow(&disk, "glow");
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/profile.json", "{\"v\": 1, \"mods\": [{\"id\": \"local/grass\", \"on\": true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    let mut scripts = Scripts::default();
    l.start(&main, &mut services);
    l.frame(&main, &mut services, &mut scripts);
    l.tab().edit(Edit::Switch { id: "system/glow".into(), on: false });
    l.frame(&main, &mut services, &mut scripts);
    let written = list::ModsList::parse(disk.text("/p/profile.json").unwrap().as_bytes()).unwrap();
    let mods: Vec<(&str, bool)> = written.mods.iter().map(|m| (m.id.as_str(), m.enabled)).collect();
    assert_eq!(mods, [("system/glow", false), ("local/grass", true)]);
}

#[test]
fn a_script_built_in_mod_switched_off_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    let cfg = system_glow(&disk, "glow");
    rows_follow_the_switch(&disk, cfg, "system/glow", false);
}

#[test]
fn a_built_in_mod_an_old_option_turned_off_stays_off_until_the_mods_tab_says_otherwise() {
    for (listed, on) in [(None, false), (Some(true), true)] {
        let disk = Arc::new(MemDisk::new());
        let mut cfg = system_glow(&disk, "glow");
        cfg.systems_off = vec!["system/glow".to_owned()];
        if let Some(e) = listed {
            disk.put("/p/profile.json", format!("{{\"v\":1,\"mods\":[{{\"id\":\"system/glow\",\"on\":{e}}}]}}"));
        }
        let main = MainThread::for_tests();
        let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(cfg);
        let mut s = Scripts::default();
        l.start(&main, &mut services);
        l.frame(&main, &mut services, &mut s);
        l.frame(&main, &mut services, &mut s);
        let i = l.row("system/glow").expect("its row");
        assert_eq!(l.rows()[i].enabled, on, "listed {listed:?}");
    }
}

#[test]
fn a_players_mod_switched_off_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/glow/mod.toml", glow_mod("a/glow"));
    disk.put("/p/mods/a/glow/main.js", "");
    rows_follow_the_switch(&disk, config(&disk, &[]), "a/glow", false);
}

#[test]
fn a_players_mod_whose_start_fails_hides_its_rows_and_keeps_their_values() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/glow/mod.toml", glow_mod("a/glow"));
    disk.put("/p/mods/a/glow/main.js", "");
    rows_follow_the_switch(&disk, config(&disk, &[]), "a/glow", true);
}

#[test]
fn a_reload_that_does_not_compile_keeps_the_old_instances_rows() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/glow/mod.toml", glow_mod("a/glow"));
    disk.put("/p/mods/a/glow/main.js", "");
    // (switched on: a mod the profile does not list yet is off, as every other running-mod test's profile says)
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/glow","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let i = l.row("a/glow").expect("its row");
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert!(glow_of(&services, "a/glow").is_some(), "its rows show while it runs");
    s.check_fails = Some("src/main.ts:3:7: Expected `;`".into());
    l.watch().request("a/glow").unwrap();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/glow").unwrap()].state, State::Running, "the old instance runs on");
    assert!(glow_of(&services, "a/glow").is_some(), "and its rows stay");
}

#[test]
fn a_required_built_in_mod_refuses_to_be_switched_off() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"system/pillar","on":false}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &PILLAR));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert!(l.rows()[0].enabled, "profile.json's off is not taken for a required mod");
    assert_eq!(l.rows()[0].state, State::Running, "{}", l.rows()[0].why);
    l.tab().edit(Edit::Switch { id: "system/pillar".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert!(l.rows()[0].enabled);
    assert_eq!(l.rows()[0].state, State::Running, "the Mods tab's switch is refused");
    assert_eq!(menu_rows_of(&services, "system/pillar"), 1);
}

static LOST_MANIFEST: LazyLock<Manifest> = LazyLock::new(|| Manifest {
    id: Cow::Borrowed("system/lost"),
    name: Cow::Borrowed("Lost"),
    version: Cow::Borrowed("1.0.0"),
    permissions: Cow::Borrowed(&["hooks.unsafe"]),
    sites: Cow::Borrowed(&["camera.lens", "lost.step"]),
    settings: Cow::Borrowed(&[]),
    enabled: Enabled::Always,
    required: false,
});

static LOST: [NativeMod; 1] = [NativeMod { name: "lost", json: "", parsed: &LOST_MANIFEST, ctor: || Box::new(Clock) }];

#[test]
fn a_built_in_mod_whose_site_this_build_does_not_place_is_held_with_why() {
    // (a supported build whose tables have no place for one of the mod's sites: the build left the mod out, and the
    // game holds it back saying which; a build the tables do not name holds nothing back: nothing is placed there)
    let disk = Arc::new(MemDisk::new());
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    host_sys::fake::set_build("1.0.0", "e0f3ccfaf50065ae4ea01eb5aeb13b1a45da3348");
    let mut l = Loader::new(config(&disk, &LOST));
    l.start(&main, &mut services);
    l.frame(&main, &mut services, &mut Scripts::default());
    let row = &l.rows()[0];
    assert_eq!(row.state, State::Held, "{row:?}");
    let why = row.held.clone().unwrap_or_default();
    assert!(why.contains("not available for your game version") && why.contains("lost.step"), "{why}");
    assert!(!why.contains("camera.lens"), "the core's site is placed: {why}");
    host_sys::fake::set_build("1.0.0", "0000000000000000000000000000000000000000");
    let mut l = Loader::new(config(&disk, &LOST));
    l.start(&main, &mut services);
    assert!(l.rows()[0].held.is_none(), "a build the tables do not name");
    host_sys::fake::set_build("", "");
}

#[test]
fn folders_and_their_ids() {
    assert!(folder_matches("hd-grass", "mooki/hd-grass"));
    assert!(folder_matches("mooki/hd-grass", "mooki/hd-grass"));
    assert!(folder_matches("contents/x/mooki/hd-grass", "mooki/hd-grass"));
    assert!(!folder_matches("other/hd-grass", "mooki/hd-grass"));
    assert!(!folder_matches("xmooki/hd-grass", "mooki/hd-grass"));
}

/// An emulators' layout mod a start has to make something of.
fn cheats_mod(disk: &MemDisk, name: &str) {
    files_mod(disk, name);
    disk.put(format!("/p/mods/{name}/cheats/a.txt"), "x");
}

fn files_mod(disk: &MemDisk, name: &str) {
    disk.put(format!("/p/mods/{name}/romfs/x.bin"), "x");
}

#[test]
fn the_scan_needs_no_services_and_the_start_prepares_what_it_chose() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    files_mod(&disk, "grass");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true,\"granted\":[\"storage\"]}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    assert_eq!(snap.rows.len(), 2, "the tab has rows before the first frame");
    assert_eq!(snap.rows[0].id, "a/hud");
    assert_eq!(snap.changed, 0);
    assert!(snap.rows[0].page.as_ref().is_some_and(|p| p.permissions.is_empty()), "no service yet: no permission rows");
    assert_eq!(l.rows()[0].state, State::Pending);
    assert!(l.loads("local/grass"));
    l.scan(); // (once: a second call does nothing)
    assert_eq!(l.rows().len(), 2);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Pending, "granted: it starts at the next frames");
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud"]);
}

#[test]
fn the_old_list_is_never_read() {
    // (the profile's list is the only one: the game folder's mods.json and longshot_mods.txt, the lists before it, are
    // read by neither the game nor the build, and left as they are)
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    disk.put("/g/longshot_mods.txt", "off a\n");
    disk.put("/g/mods.json", "{\"mods\":[{\"id\":\"local/a\",\"enabled\":false}]}");
    disk.put("/g/mods-trust.json", "{\"mods\":[]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.rows()[0].enabled);
    assert!(disk.get("/p/profile.json").is_none());
    assert!(disk.get("/g/longshot_mods.txt").is_some() && disk.get("/g/mods.json").is_some());
    assert_eq!(l.trust_path.as_deref(), Some(Path::new("/p/trust.json")), "never the game folder's trust file");
}

#[test]
fn a_change_of_the_order_or_a_switch_asks_for_a_restart_until_it_is_undone() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    files_mod(&disk, "b");
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    // (not watched: a files mod's switch waits for a start)
    let mut cfg = config(&disk, &[]);
    cfg.switch = |name| (name == "HOS_MODS_WATCH").then(|| "0".to_owned());
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    assert_eq!(l.changed(), 0);
    l.tab().edit(Edit::Switch { id: "local/a".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.tab().snapshot(false).changed, 0);
    l.tab().edit(Edit::Switch { id: "local/a".into(), on: true });
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.tab().snapshot(false).changed, 0);
    l.tab().edit(Edit::Move { id: "local/b".into(), up: true });
    l.frame(&main, &mut services, &mut s);
    assert_ne!(l.changed(), 0);
}

#[test]
fn a_move_takes_another_mods_place_and_no_system_mods() {
    let disk = Arc::new(MemDisk::new());
    for name in ["a", "b", "c"] {
        files_mod(&disk, name);
    }
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    // (the layers published, as the game does after the start: they serve these mods' files already)
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, None, None);
    let mut s = Scripts::default();
    let order = |l: &Loader| l.tab().snapshot(false).rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    let mut go = |l: &mut Loader, id: &str, to: &str| {
        l.tab().edit(Edit::MoveTo { id: id.into(), to: to.into() });
        l.frame(&main, &mut services, &mut s);
        order(l)
    };
    assert_eq!(go(&mut l, "local/a", "local/c"), ["local/b", "local/c", "local/a"]);
    assert_ne!(l.changed(), 0, "the order applies at the next start");
    assert_eq!(go(&mut l, "local/a", "local/b"), ["local/a", "local/b", "local/c"], "and back up");
    assert_eq!(l.changed(), 0);
    // (a row made a system mod's: it is not moved, and nothing moves to or past it)
    l.rows[0].system = true;
    assert_eq!(go(&mut l, "local/c", "local/a"), ["local/a", "local/b", "local/c"]);
    assert_eq!(go(&mut l, "local/a", "local/c"), ["local/a", "local/b", "local/c"]);
    assert_eq!(go(&mut l, "local/c", "local/b"), ["local/a", "local/c", "local/b"]);
}

#[test]
fn a_mod_that_asks_to_load_last_stays_below_the_others() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "b");
    files_mod(&disk, "c");
    for id in ["r/a", "r/d"] {
        let name = id.rsplit('/').next().unwrap();
        disk.put(
            format!("/p/mods/{name}/mod.toml"),
            format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\norder = \"last\"\n"),
        );
        disk.put(format!("/p/mods/{name}/romfs/x.bin"), "x");
    }
    disk.make_dirs(Path::new("/u"));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    let order = |l: &Loader| l.tab().snapshot(false).rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    // (by name r/a would be first: it asks to load last)
    assert_eq!(order(&l), ["local/b", "local/c", "r/a", "r/d"]);
    assert_eq!(
        l.tab().snapshot(false).rows.iter().map(|r| r.loads_last).collect::<Vec<_>>(),
        [false, false, true, true]
    );
    let mut go = |l: &mut Loader, e: Edit| {
        l.tab().edit(e);
        l.frame(&main, &mut services, &mut s);
        order(l)
    };
    let to = |id: &str, to: &str| Edit::MoveTo { id: id.into(), to: to.into() };
    // (nothing passes between the two groups; each is put in order within itself)
    assert_eq!(go(&mut l, to("r/a", "local/b")), ["local/b", "local/c", "r/a", "r/d"]);
    assert_eq!(go(&mut l, to("local/b", "r/d")), ["local/b", "local/c", "r/a", "r/d"]);
    assert_eq!(go(&mut l, Edit::Move { id: "local/c".into(), up: false }), ["local/b", "local/c", "r/a", "r/d"]);
    assert_eq!(go(&mut l, Edit::Move { id: "r/a".into(), up: true }), ["local/b", "local/c", "r/a", "r/d"]);
    assert_eq!(go(&mut l, to("r/d", "r/a")), ["local/b", "local/c", "r/d", "r/a"]);
}

#[test]
fn no_mods_folder_publishes_an_empty_tab() {
    let disk = Arc::new(MemDisk::new());
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let snap = l.tab().snapshot(false);
    assert!(snap.rows.is_empty());
    assert_eq!(snap.changed, 0);
    assert!(disk.get("/g/modcache/mods_json.txt").is_none(), "nothing written into the game folder");
}

/// A switch of the build's table names a mod by its id: no `local/` guessed in front of a folder's name, and a mod of
/// the emulators' layout is on only once its code is accepted.
#[test]
fn a_switch_names_a_mod_by_its_id() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/a.ips", "AAAA");
    disk.put("/p/mods/a/plain/mod.toml", script_mod("a/plain", ""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/plain\",\"on\":true},{\"id\":\"local/fps\",\"on\":true}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.switch_on("a/plain"), "a manifest mod that is on");
    assert!(!l.switch_on("fps"), "a folder's name is no id");
    assert!(!l.switch_on("local/fps"), "its code not accepted: off");
    assert!(!l.switch_on("a/gone"), "a mod no longer in the mods folder is off");
}

#[test]
fn a_mods_own_sites_wait_for_the_players_yes_then_for_a_build() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", ""));
    disk.put("/p/mods/a/hook/sites.toml", "[sites.one]\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let hash = format!("sha256:{}", crate::system::hex(&crate::system::sha256(b"[sites.one]\n")));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Held);
    assert!(!l.rows()[0].live, "its code is the start's");
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(row.asks && !row.build);
    assert!(row.warning.contains("a/hook brings code of its own"), "{}", row.warning);
    l.tab().edit(Edit::Accept { id: "a/hook".into() });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let trust = disk.text("/p/trust.json").expect("the yes is kept");
    assert!(trust.contains(&hash), "{trust}");
    assert!(trust.contains(&disk_from(&*disk, "/p/mods/a/hook")), "bound to its copy: {trust}");
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && row.build && row.warning.is_empty());
    assert!(s.started.is_empty(), "held until the game is built with its sites");
    // (the next start, after a build that took its sites as they are)
    disk.put(
        "/g/mod_sites.txt",
        format!("# mod_sites.txt 2: test\na/hook\t{hash}\tone\t3\tworker\tevent\tafter\t0\t-\t-\t-\t\n"),
    );
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Pending);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && !row.build);
}

/// A mod folder `dir` as `mod import` writes an ExeFS mod (`permissions = ["exefs"]`, a patch, a RomFS file), on in the
/// profile's list.
fn exefs_mod(disk: &MemDisk, dir: &str, id: &str, patch: &str) {
    disk.put(
        format!("{dir}/mod.toml"),
        format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\npermissions = [\"exefs\"]\n"),
    );
    disk.put(format!("{dir}/exefs/0123456789abcdef.ips"), patch);
    disk.put(format!("{dir}/romfs/a.bin"), "a");
}

/// A mod's row as the Mods tab reads it: whether its code asks, and its permissions granted, by name.
fn granted_row(l: &Loader, id: &str) -> (bool, Vec<String>) {
    let snap = l.tab().snapshot(false);
    let row = snap.rows.iter().find(|r| r.id == id).expect("its row");
    let page = row.page.as_ref().expect("its page");
    let mut g: Vec<String> = page.permissions.iter().filter(|p| p.granted).map(|p| p.name.clone()).collect();
    g.sort();
    (row.asks, g)
}

/// A loader started on `cfg`, its first frame done.
fn started_on(disk: &Arc<MemDisk>, cfg: LoaderConfig) -> (Loader, Services) {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    l.frame(&main, &mut services, &mut Scripts::default());
    (l, services)
}

/// The trust file's entry of `id`'s copy in `dir`: its `"accepted"` and `"granted"`.
fn trust_entry(disk: &MemDisk, id: &str, dir: &str) -> (Option<String>, Option<String>) {
    let list = list::ModsList::parse(disk.text("/p/trust.json").expect("a trust file").as_bytes()).unwrap();
    let e = trust::entry(&list, id, &disk_from(disk, dir));
    (e.and_then(|e| e.string("accepted")).flatten(), e.and_then(|e| e.raw("granted")).map(str::to_owned))
}

/// #3316: a mod with ExeFS code and no script (as `mod import` writes one) accepted in the Mods tab is granted `exefs`
/// with that yes, kept in the trust file beside the hash, so its page and the launcher do not say `exefs` is still to
/// grant, where nothing can grant it (a required permission has no switch, and the code is not asked for again). The
/// change is made from the file as it is then: a grant another program kept since the start stays, and `profile.json`
/// is not written.
#[test]
fn accepting_a_mods_exefs_code_grants_it_exefs() {
    let disk = Arc::new(MemDisk::new());
    let dir = "/p/mods/local~freecam";
    exefs_mod(&disk, dir, "local/freecam", "PATCHEOF");
    let list = "{\"mods\":[{\"id\":\"local/freecam\",\"on\":true}]}";
    disk.put("/p/profile.json", list);
    let main = MainThread::for_tests();
    let (mut l, mut services) = started_on(&disk, config(&disk, &[]));
    assert_eq!(granted_row(&l, "local/freecam"), (true, vec![]), "its code waits for the player's yes");
    // (the launcher keeps a grant of the copy's while the game runs)
    let from = disk_from(&*disk, dir);
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"local/freecam\",\"from\":\"{from}\",\"granted\":[\"memory.read\"]}}]}}"),
    );
    l.tab().edit(Edit::Accept { id: "local/freecam".into() });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(granted_row(&l, "local/freecam"), (false, vec!["exefs".to_owned()]), "granted with the yes");
    let (accepted, granted) = trust_entry(&disk, "local/freecam", dir);
    assert!(accepted.is_some_and(|h| h.starts_with("sha256:")));
    assert_eq!(granted.as_deref(), Some("[\"memory.read\",\"exefs\"]"), "added to what the file holds now");
    assert_eq!(disk.text("/p/profile.json").as_deref(), Some(list), "profile.json not written");
    // (the next start, as after the build: still granted, nothing to ask)
    let (l, _) = started_on(&disk, config(&disk, &[]));
    assert_eq!(granted_row(&l, "local/freecam"), (false, vec!["exefs".to_owned()]));
}

/// #3316: a mod whose ExeFS code a player accepted in the Mods tab before the Accept granted `exefs` (its trust file
/// entry has the hash alone) is granted it at the next start, kept in the trust file: the yes to its code was that
/// grant, and nothing would ask for it again. Code changed since (another hash) is not accepted and gets nothing. A
/// confined start and the test mode's write nothing, and the change is made only while the file still holds the yes.
#[test]
fn code_accepted_without_its_grant_is_granted_it_at_the_next_start() {
    let disk = Arc::new(MemDisk::new());
    let mods = [
        ("local~freecam", "local/freecam", "PATCHEOF"),
        ("local~other", "local/other", "PATCHEOF"),
        ("local~changed", "local/changed", "NEWBYTES"),
    ];
    let hash = code_hash(&[("exefs/0123456789abcdef.ips".into(), b"PATCHEOF".to_vec())]);
    let mut entries = Vec::new();
    let mut list = Vec::new();
    for (folder, id, patch) in mods {
        let dir = format!("/p/mods/{folder}");
        exefs_mod(&disk, &dir, id, patch);
        // (the hash of the patch the player said yes to: the second mod's patch has changed since)
        entries.push(format!("{{\"id\":\"{id}\",\"from\":\"{}\",\"accepted\":\"{hash}\"}}", disk_from(&*disk, &dir)));
        list.push(format!("{{\"id\":\"{id}\",\"on\":true}}"));
    }
    let alone = format!("{{\"mods\":[{}]}}", entries.join(","));
    disk.put("/p/trust.json", alone.clone());
    disk.put("/p/profile.json", format!("{{\"mods\":[{}]}}", list.join(",")));
    // (a confined start: nothing granted, nothing written)
    let mut cfg = config(&disk, &[]);
    cfg.sandboxed = confined;
    let (l, _) = started_on(&disk, cfg);
    assert_eq!(granted_row(&l, "local/freecam"), (false, vec![]));
    assert_eq!(disk.text("/p/trust.json").as_deref(), Some(alone.as_str()), "a confined start writes nothing");
    // (the test mode, the same mod as the development mod it tests: nothing written)
    exefs_mod(&disk, "/t/freecam", "local/freecam", "PATCHEOF");
    let mut cfg = config(&disk, &[]);
    cfg.switch = |name| (name == "HOS_MOD_TESTS").then(|| "/t/freecam".into());
    cfg.dev_mods = vec!["/t/freecam".into()];
    let (l, _) = started_on(&disk, cfg);
    assert!(l.tests_on());
    assert_eq!(disk.text("/p/trust.json").as_deref(), Some(alone.as_str()), "the test mode writes nothing");
    // (a start of the player's game: the yes grants it now, both mods in one change of the file, one lock)
    let locks = Arc::new(Locks::new(&disk, false));
    let mut cfg = config(&disk, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, _) = started_on(&disk, cfg);
    assert_eq!(locks.taken.load(std::sync::atomic::Ordering::Relaxed), 1, "the lock taken once for both");
    assert_eq!(granted_row(&l, "local/freecam"), (false, vec!["exefs".to_owned()]), "accepted before: granted now");
    assert_eq!(granted_row(&l, "local/other"), (false, vec!["exefs".to_owned()]));
    assert_eq!(granted_row(&l, "local/changed"), (true, vec![]), "its code changed: asked again, nothing granted");
    let (_, granted) = trust_entry(&disk, "local/freecam", "/p/mods/local~freecam");
    assert_eq!(granted.as_deref(), Some("[\"exefs\"]"), "kept");
    assert_eq!(trust_entry(&disk, "local/changed", "/p/mods/local~changed").1, None);
    // (the change is made from the file as it is: a yes taken back since leaves nothing to grant)
    disk.put("/p/trust.json", "{\"mods\":[]}");
    let change = TrustChange { id: "local/freecam".into(), hash, accept: false, grants: vec!["exefs".into()] };
    assert_eq!(l.trust_grant(&[change]), [Kept::No]);
    assert_eq!(disk.text("/p/trust.json").as_deref(), Some("{\"mods\":[]}"), "nothing written");
}

/// The start's grants never take the trust file to the size its readers refuse ([`list::LIST_MAX`]): of two mods due,
/// with room in the file for one grant, one is written and the other waits, and the file stays one every reader reads.
#[test]
fn the_starts_grants_keep_the_trust_file_readable() {
    let disk = Arc::new(MemDisk::new());
    let hash = code_hash(&[("exefs/0123456789abcdef.ips".into(), b"PATCHEOF".to_vec())]);
    let mut text: Option<String> = None;
    for (folder, id) in [("local~freecam", "local/freecam"), ("local~other", "local/other")] {
        let dir = format!("/p/mods/{folder}");
        exefs_mod(&disk, &dir, id, "PATCHEOF");
        let from = disk_from(&*disk, &dir);
        text = Some(trust::edit(text.as_deref().map(str::as_bytes), id, &from, "accepted", &hash).unwrap());
    }
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/freecam\",\"on\":true},{\"id\":\"local/other\",\"on\":true}]}",
    );
    // (what one grant adds to the file compact, as an edit writes one near the limit, and a padding entry that leaves
    // room for one and a half)
    let one = text.clone().unwrap();
    let from = disk_from(&*disk, "/p/mods/local~freecam");
    let with = trust::edit(Some(one.as_bytes()), "local/freecam", &from, "granted", "[\"exefs\"]").unwrap();
    let grant = trust::compact(&with).len() - trust::compact(&one).len();
    let pad = format!("content:sha256:{}", "2".repeat(64));
    let padded = |n: usize| {
        let t = trust::edit(
            Some(one.as_bytes()),
            "pad/x",
            &pad,
            "net",
            &format!("[\"net:https://{}.example\"]", "a".repeat(n)),
        );
        trust::compact(&t.unwrap())
    };
    let base = padded(0).len();
    let full = padded(list::LIST_MAX - 1 - grant - grant / 2 - base);
    assert!(full.len() + grant < list::LIST_MAX && full.len() + 2 * grant >= list::LIST_MAX);
    disk.put("/p/trust.json", full.clone());
    let (l, _) = started_on(&disk, config(&disk, &[]));
    let rows = [granted_row(&l, "local/freecam"), granted_row(&l, "local/other")];
    let exefs = (false, vec!["exefs".to_owned()]);
    assert_eq!(rows.iter().filter(|r| **r == exefs).count(), 1, "one granted, the other waits: {rows:?}");
    let now = disk.text("/p/trust.json").unwrap();
    assert!(now.len() < list::LIST_MAX, "still a file its readers read");
    assert_eq!(now.len(), full.len() + grant);
    let list = list::ModsList::parse(now.as_bytes()).expect("a list");
    assert!(list.entry("local/freecam").is_some() && list.entry("local/other").is_some(), "both yeses kept");
}

/// A disk whose profile's edit lock another program holds for the whole wait (`held`), else free, counting the times
/// it is taken.
struct Locks {
    mem: Arc<MemDisk>,
    held: std::sync::atomic::AtomicBool,
    taken: std::sync::atomic::AtomicUsize,
    /// Each write in place of the trust file takes this long (ms) once it has begun, `writes` counting those begun.
    stall_ms: std::sync::atomic::AtomicU64,
    writes: std::sync::atomic::AtomicUsize,
    /// Each read of the trust file takes this long (ms).
    read_stall_ms: std::sync::atomic::AtomicU64,
    /// The trust writer's reads of the trust file wait while this is set, `reads_held` counting those that waited.
    read_hold: std::sync::atomic::AtomicBool,
    reads_held: std::sync::atomic::AtomicUsize,
    /// The trust file's write of this number (1 the first) leaves the file part new, part old (its new bytes over the
    /// old, uncut), and waits there while `tear_hold` is set (`torn` set while it waits), then finishes; 0 none.
    tear_at: std::sync::atomic::AtomicUsize,
    tear_hold: std::sync::atomic::AtomicBool,
    torn: std::sync::atomic::AtomicBool,
    /// The trust file's write of this number (1 the first) is refused, the file as it was; 0 none.
    refuse_at: std::sync::atomic::AtomicUsize,
    /// Every write of the trust file refused.
    refuse_all: std::sync::atomic::AtomicBool,
    /// The trust file's writes refused by number: bit `n` the write `n` (1 the first).
    refuse_mask: std::sync::atomic::AtomicU64,
    /// The trust writer's reads of the trust file: one a change, confined (before its request to the builder) or not.
    worker_reads: std::sync::atomic::AtomicUsize,
}

/// Waits (ten seconds at most) until `done`.
fn wait_until(done: impl Fn() -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

impl Locks {
    fn new(mem: &Arc<MemDisk>, held: bool) -> Self {
        Locks {
            mem: Arc::clone(mem),
            held: std::sync::atomic::AtomicBool::new(held),
            taken: std::sync::atomic::AtomicUsize::new(0),
            stall_ms: std::sync::atomic::AtomicU64::new(0),
            writes: std::sync::atomic::AtomicUsize::new(0),
            read_stall_ms: std::sync::atomic::AtomicU64::new(0),
            read_hold: std::sync::atomic::AtomicBool::new(false),
            reads_held: std::sync::atomic::AtomicUsize::new(0),
            tear_at: std::sync::atomic::AtomicUsize::new(0),
            tear_hold: std::sync::atomic::AtomicBool::new(false),
            torn: std::sync::atomic::AtomicBool::new(false),
            refuse_at: std::sync::atomic::AtomicUsize::new(0),
            refuse_all: std::sync::atomic::AtomicBool::new(false),
            refuse_mask: std::sync::atomic::AtomicU64::new(0),
            worker_reads: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl Disk for Locks {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
        // (the trust file's reads alone: a job that reaches its write late)
        if path.ends_with("trust.json") {
            let ms = self.read_stall_ms.load(std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            if std::thread::current().name() == Some("mods-trust") {
                self.worker_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            if std::thread::current().name() == Some("mods-trust")
                && self.read_hold.load(std::sync::atomic::Ordering::Relaxed)
            {
                self.reads_held.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                wait_until(|| !self.read_hold.load(std::sync::atomic::Ordering::Relaxed));
            }
        }
        self.mem.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
        self.mem.read_inside(root, rel, limit)
    }
    fn list(&self, dir: &Path) -> Option<Vec<crate::disk::Entry>> {
        self.mem.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        self.mem.kind(path)
    }
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        self.mem.write_atomic(path, data)
    }
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        // (the trust file's writes alone: the profile's own are the frame's)
        if path.ends_with("trust.json") {
            let n = self.writes.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let ms = self.stall_ms.load(std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            if n == self.refuse_at.load(std::sync::atomic::Ordering::Relaxed)
                || self.refuse_all.load(std::sync::atomic::Ordering::Relaxed)
                || (n < 64 && self.refuse_mask.load(std::sync::atomic::Ordering::Relaxed) & (1 << n) != 0)
            {
                return false;
            }
            if n == self.tear_at.load(std::sync::atomic::Ordering::Relaxed) {
                // (the new bytes over the old, not yet cut: what a reader without the lock sees part way)
                let mut torn = data.to_vec();
                let old = self.mem.get(path).unwrap_or_default();
                torn.extend_from_slice(old.get(data.len()..).unwrap_or_default());
                torn.extend_from_slice(b"}]");
                self.mem.put(path, torn);
                self.torn.store(true, std::sync::atomic::Ordering::Relaxed);
                wait_until(|| !self.tear_hold.load(std::sync::atomic::Ordering::Relaxed));
            }
        }
        self.mem.write_in_place(path, data)
    }
    fn rename(&self, from: &Path, to: &Path) -> bool {
        self.mem.rename(from, to)
    }
    fn link(&self, from: &Path, to: &Path) -> bool {
        self.mem.link(from, to)
    }
    fn remove_file(&self, path: &Path) -> bool {
        self.mem.remove_file(path)
    }
    fn remove_dir(&self, path: &Path) -> bool {
        self.mem.remove_dir(path)
    }
    fn sync_dir(&self, path: &Path) {
        self.mem.sync_dir(path);
    }
    fn make_dirs(&self, path: &Path) -> bool {
        self.mem.make_dirs(path)
    }
    fn edit_lock(&self, _profile: &Path) -> Option<EditLock> {
        self.taken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (!self.held.load(std::sync::atomic::Ordering::Relaxed)).then(EditLock::none)
    }
    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        self.mem.file_lock(path, alone)
    }
}

/// The trust file is changed only under the profile's edit lock, through the game's disk as the game makes it: while
/// another program holds it, neither the start's grant nor the Accept writes it (the Accept's yes and grant last the
/// run).
#[test]
fn the_trust_file_waits_for_the_profiles_edit_lock() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/local~freecam";
    exefs_mod(&mem, dir, "local/freecam", "PATCHEOF");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/freecam\",\"on\":true}]}");
    let hash = code_hash(&[("exefs/0123456789abcdef.ips".into(), b"PATCHEOF".to_vec())]);
    let alone = format!(
        "{{\"mods\":[{{\"id\":\"local/freecam\",\"from\":\"{}\",\"accepted\":\"{hash}\"}}]}}",
        disk_from(&*mem, dir)
    );
    mem.put("/p/trust.json", alone.clone());
    let main = MainThread::for_tests();
    // (the game's disk: the system's under the mod store's and the system mods', each passing the lock on)
    let disk: Arc<dyn Disk> = Arc::new(crate::system_disk::SystemDisk::new(
        Arc::new(crate::store_disk::StoreDisk::new(Arc::new(Locks::new(&mem, true)), Path::new("/s"))),
        Path::new("/g/system_mods"),
        Vec::new(),
    ));
    assert!(disk.edit_lock(Path::new("/p")).is_none(), "the system disk's answer, passed on");
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&disk);
    let (l, _) = started_on(&mem, cfg);
    assert_eq!(granted_row(&l, "local/freecam"), (false, vec![]), "not granted: the file was not changed");
    assert_eq!(mem.text("/p/trust.json").as_deref(), Some(alone.as_str()), "the start's grant waits");
    // (a mod not accepted yet: the Accept keeps nothing, its yes and grant last the run)
    mem.put("/p/trust.json", "{\"mods\":[]}");
    let mut cfg = config(&mem, &[]);
    cfg.disk = disk;
    let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    l.tab().edit(Edit::Accept { id: "local/freecam".into() });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(granted_row(&l, "local/freecam"), (false, vec!["exefs".to_owned()]), "for this run");
    assert_eq!(mem.text("/p/trust.json").as_deref(), Some("{\"mods\":[]}"), "the Accept waits too");
}

/// An unsafe permission granted in the game (a switch on the mod's page, the prompt's yes) is kept in the trust file
/// only under the profile's edit lock, as the Accept's is: while another program holds it, the file is not written
/// (another program's change in between would be undone); once it is free, the grant is kept.
#[test]
fn an_unsafe_grant_in_the_game_waits_for_the_profiles_edit_lock() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    let main = MainThread::for_tests();
    for held in [true, false] {
        mem.put("/p/trust.json", "{\"mods\":[]}");
        let locks = Arc::new(Locks::new(&mem, held));
        let mut cfg = config(&mem, &[]);
        cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
        let (mut l, mut services) = started_on(&mem, cfg);
        let before = locks.taken.load(std::sync::atomic::Ordering::Relaxed);
        l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
        l.frame(&main, &mut services, &mut Scripts::default());
        if held {
            assert_eq!(mem.text("/p/trust.json").as_deref(), Some("{\"mods\":[]}"), "held: the file not written");
        } else {
            frames_until(&mut l, &main, &mut services, || {
                trust_entry(&mem, "a/peek", dir).1.as_deref() == Some("[\"memory.read\"]")
            });
            assert_eq!(trust_entry(&mem, "a/peek", dir).1.as_deref(), Some("[\"memory.read\"]"), "free: kept");
        }
        // (the change is made off the frame: its lock asked for at a later one)
        frames_until(&mut l, &main, &mut services, || locks.taken.load(std::sync::atomic::Ordering::Relaxed) > before);
        assert!(locks.taken.load(std::sync::atomic::Ordering::Relaxed) > before, "held {held}: the lock asked for");
    }
}

/// Frames until `done` says so, ten seconds at most: a change the loader keeps off the frame (the trust file's) lands
/// in the frames after the one that made it.
fn frames_until(l: &mut Loader, main: &MainThread, services: &mut Services, mut done: impl FnMut() -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done() && std::time::Instant::now() < until {
        l.frame(main, services, &mut Scripts::default());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// An unsafe permission taken back in the game while another program holds the profile's edit lock is not lost (else
/// the mod has it again at the next start): the change waits, off the frame, and is made in the mod's entry of the file
/// as it is once the lock is free. One that cannot be saved while the lock stays held is said in the Mods tab.
#[test]
fn an_unsafe_revocation_waits_for_the_edit_lock_and_is_kept() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    let granted = format!(
        "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{}\",\"granted\":[\"memory.read\"]}}]}}",
        disk_from(&*mem, dir)
    );
    let has_it = |mem: &MemDisk| trust_entry(mem, "a/peek", dir).1.is_some_and(|g| g.contains("memory.read"));
    let main = MainThread::for_tests();
    for frees in [true, false] {
        mem.put("/p/trust.json", granted.clone());
        let locks = Arc::new(Locks::new(&mem, true));
        let mut cfg = config(&mem, &[]);
        cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
        let (mut l, mut services) = started_on(&mem, cfg);
        assert!(has_it(&mem));
        l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: false });
        l.frame(&main, &mut services, &mut Scripts::default());
        assert!(has_it(&mem), "held: not written yet");
        if frees {
            locks.held.store(false, std::sync::atomic::Ordering::Relaxed);
            frames_until(&mut l, &main, &mut services, || !has_it(&mem));
            assert!(!has_it(&mem), "taken back in the file once the lock is free: {:?}", mem.text("/p/trust.json"));
            assert!(!l.list_note().contains("trust.json"), "saved: nothing said");
        } else {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !l.list_note().contains("trust.json") && std::time::Instant::now() < until {
                l.frame(&main, &mut services, &mut Scripts::default());
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(l.list_note().contains("trust.json"), "not saved: said in the Mods tab ({})", l.list_note());
            assert!(has_it(&mem), "the file as it was");
        }
    }
}

/// A change of a mod's unsafe grants is made in its entry as the file holds it when written, not as it was when asked:
/// a grant another change made since (the Accept's `exefs`) stays, and only what the change took back goes.
#[test]
fn a_queued_change_of_grants_keeps_what_another_change_added_since() {
    let from = "content:sha256:1";
    let text =
        format!("{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{from}\",\"granted\":[\"exefs\",\"memory.read\"]}}]}}");
    let job = |before: &str, value: &str| super::TrustJob {
        path: PathBuf::from("/p/trust.json"),
        id: "a/peek".into(),
        from: from.into(),
        key: "granted".into(),
        value: value.into(),
        before: before.into(),
        file_from: None,
        confined: false,
        seq: 0,
        follow_up: false,
    };
    // (memory.read taken back while the Accept added exefs)
    assert_eq!(super::granted_now(Some(text.as_bytes()), &job("[\"memory.read\"]", "[]")), "[\"exefs\"]");
    // (hooks.unsafe granted: the rest kept, it after them)
    assert_eq!(
        super::granted_now(Some(text.as_bytes()), &job("[\"memory.read\"]", "[\"memory.read\",\"hooks.unsafe\"]")),
        "[\"exefs\",\"memory.read\",\"hooks.unsafe\"]"
    );
    // (no entry yet: the change alone)
    assert_eq!(super::granted_now(None, &job("[]", "[\"memory.read\"]")), "[\"memory.read\"]");
}

/// The Mods tab says a mod's change of its unsafe grants was not saved until a later change of that mod is: another
/// mod's change saved since does not hide it, and the failed value is not taken as asked (the next change of it is
/// made, compared with the file).
#[test]
fn a_failed_change_of_grants_is_said_until_that_mod_is_saved() {
    let mem = Arc::new(MemDisk::new());
    let mut entries = Vec::new();
    for id in ["a/peek", "b/peek"] {
        let dir = format!("/p/mods/{id}");
        mem.put(format!("{dir}/mod.toml"), script_mod(id, "\"memory.read\""));
        mem.put(format!("{dir}/main.js"), "");
        entries
            .push(format!("{{\"id\":\"{id}\",\"from\":\"{}\",\"granted\":[\"memory.read\"]}}", disk_from(&*mem, &dir)));
    }
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true},{\"id\":\"b/peek\",\"on\":true}]}");
    mem.put("/p/trust.json", format!("{{\"mods\":[{}]}}", entries.join(",")));
    let has = |id: &str| trust_entry(&mem, id, &format!("/p/mods/{id}")).1.is_some_and(|g| g.contains("memory.read"));
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, true));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    let permission = |id: &str, on| Edit::Permission { id: id.into(), name: "memory.read".into(), on };
    let said = |l: &Loader| l.list_note().contains("trust.json");
    // (a/peek's revocation fails while the lock stays held)
    l.tab().edit(permission("a/peek", false));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !said(&l) && std::time::Instant::now() < until {
        l.frame(&main, &mut services, &mut Scripts::default());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(said(&l) && has("a/peek"), "not saved, and said");
    // (b/peek's saved once the lock is free: a/peek's failure still said)
    locks.held.store(false, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(permission("b/peek", false));
    frames_until(&mut l, &main, &mut services, || !has("b/peek"));
    for _ in 0..5 {
        l.frame(&main, &mut services, &mut Scripts::default());
    }
    assert!(!has("b/peek") && said(&l), "another mod's save does not hide a/peek's failure");
    // (a/peek taken back again: made, not skipped as asked already, and the note goes)
    l.tab().edit(permission("a/peek", true));
    l.frame(&main, &mut services, &mut Scripts::default());
    l.tab().edit(permission("a/peek", false));
    frames_until(&mut l, &main, &mut services, || !has("a/peek"));
    for _ in 0..5 {
        l.frame(&main, &mut services, &mut Scripts::default());
    }
    assert!(!has("a/peek"), "a/peek's revocation made: {:?}", mem.text("/p/trust.json"));
    assert!(!said(&l), "saved: nothing said");
}

/// A trust file the writer cannot read (one too large for its readers) is left as it is by a change of a mod's grants:
/// never taken as no file and written over with that one entry. The change is said not saved.
#[test]
fn a_trust_file_too_large_to_read_is_left_as_it_is() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    let big = format!("{{\"mods\":[],\"pad\":\"{}\"}}", "x".repeat(list::LIST_MAX));
    mem.put("/p/trust.json", big.clone());
    let main = MainThread::for_tests();
    let (mut l, mut services) = started_on(&mem, config(&mem, &[]));
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !l.list_note().contains("trust.json") && std::time::Instant::now() < until {
        l.frame(&main, &mut services, &mut Scripts::default());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(mem.text("/p/trust.json").as_deref() == Some(big.as_str()), "left as it is");
    assert!(l.list_note().contains("trust.json"), "said not saved: {}", l.list_note());
}

/// A change asked for a mod's copy whose entry in the trust file is another copy's by the time it is written (the mod
/// was replaced and the new copy accepted meanwhile) leaves that entry as it is: the replacement's acceptance and
/// grants are not taken.
#[test]
fn a_queued_change_for_a_replaced_copy_leaves_the_new_copys_entry() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    mem.put(
        "/p/trust.json",
        format!(
            "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{}\",\"granted\":[\"memory.read\"]}}]}}",
            disk_from(&*mem, dir)
        ),
    );
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, true));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    // (the revocation waits for the lock; meanwhile the mod is replaced and its new copy accepted and granted)
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: false });
    l.frame(&main, &mut services, &mut Scripts::default());
    let replaced = format!(
        "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"content:sha256:{}\",\"accepted\":\"sha256:{}\",\"granted\":[\"memory.read\"]}}]}}",
        "2".repeat(64),
        "b".repeat(64)
    );
    mem.put("/p/trust.json", replaced.clone());
    locks.held.store(false, std::sync::atomic::Ordering::Relaxed);
    // (the writer finished: the change made, or left)
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(mem.text("/p/trust.json").as_deref(), Some(replaced.as_str()), "the new copy's entry as it was");
}

/// The first unsafe grant made in the game after a mod was updated is kept: the file's entry still names the old copy,
/// and is the new copy's to take over (never taken as a replacement's left as it is).
#[test]
fn a_grant_after_an_update_takes_over_the_old_copys_entry() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    let old = format!("content:sha256:{}", "3".repeat(64));
    mem.put("/p/trust.json", format!("{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{old}\",\"granted\":[]}}]}}"));
    let main = MainThread::for_tests();
    let (mut l, mut services) = started_on(&mem, config(&mem, &[]));
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(trust_entry(&mem, "a/peek", dir).1.as_deref(), Some("[\"memory.read\"]"), "the new copy's, granted");
}

/// A replacement's entry the loader has read already (the mod replaced and its new copy accepted while the old copy
/// stays loaded until a restart) is not the old copy's to take over: a grant made for the old copy then leaves it.
#[test]
fn a_grant_for_a_loaded_old_copy_leaves_the_replacements_entry_seen_since() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    let old = disk_from(&*mem, dir);
    mem.put("/p/trust.json", format!("{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{old}\",\"granted\":[]}}]}}"));
    let main = MainThread::for_tests();
    let (mut l, mut services) = started_on(&mem, config(&mem, &[]));
    let replaced = format!(
        "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"content:sha256:{}\",\"accepted\":\"sha256:{}\",\"granted\":[\"memory.read\"]}}]}}",
        "4".repeat(64),
        "c".repeat(64)
    );
    mem.put("/p/trust.json", replaced.clone());
    // (the loader reads the file again, as a rescan or another kept change has it: the replacement's entry seen)
    l.read_trust();
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(mem.text("/p/trust.json").as_deref(), Some(replaced.as_str()), "the replacement's entry as it was");
}

/// A write under way when the game's close stops waiting is finished before the close returns, however long it takes:
/// the file is never left part written at exit. Only changes not started by then are given up.
#[test]
fn the_close_waits_for_a_write_under_way_past_its_deadline() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    mem.put("/p/trust.json", "{\"mods\":[]}");
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, false));
    locks.stall_ms.store(1500, std::sync::atomic::Ordering::Relaxed);
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    frames_until(&mut l, &main, &mut services, || locks.writes.load(std::sync::atomic::Ordering::Relaxed) > 0);
    // (the write under way: a deadline far shorter than it)
    let t = std::time::Instant::now();
    assert_eq!(l.trust_close(std::time::Duration::from_millis(100)), 0, "the write under way finished");
    assert!(t.elapsed() >= std::time::Duration::from_millis(1000), "waited past the deadline: {:?}", t.elapsed());
    assert_eq!(trust_entry(&mem, "a/peek", dir).1.as_deref(), Some("[\"memory.read\"]"), "the file whole, written");
}

/// A write under way when the game's close stops waiting is waited for until it returns, however long: past the grace
/// too (only said in the log), never left part written at exit.
#[test]
fn the_close_waits_for_a_write_under_way_past_its_grace() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    mem.put("/p/trust.json", "{\"mods\":[]}");
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, false));
    locks.stall_ms.store(1500, std::sync::atomic::Ordering::Relaxed);
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    frames_until(&mut l, &main, &mut services, || locks.writes.load(std::sync::atomic::Ordering::Relaxed) > 0);
    // (a deadline and a grace both far shorter than the write)
    l.trust_grace(std::time::Duration::from_millis(100));
    let t = std::time::Instant::now();
    assert_eq!(l.trust_close(std::time::Duration::from_millis(100)), 0, "the write under way finished");
    assert!(t.elapsed() >= std::time::Duration::from_millis(1000), "waited past the grace: {:?}", t.elapsed());
    assert_eq!(trust_entry(&mem, "a/peek", dir).1.as_deref(), Some("[\"memory.read\"]"), "the file whole, written");
}

/// The close's deadline admits no write from it on, even before the close has woken to stop them: the rule a write's
/// admission checks under the writer's lock.
#[test]
fn no_trust_write_is_admitted_past_the_closes_deadline() {
    let now = std::time::Instant::now();
    let mut st = super::TrustState::default();
    assert!(st.admits(now), "no close: admitted");
    st.deadline = Some(now + std::time::Duration::from_millis(10));
    assert!(st.admits(now), "before the deadline");
    assert!(!st.admits(now + std::time::Duration::from_millis(20)), "past it, the close not woken yet: refused");
    st.deadline = None;
    st.stopped = true;
    assert!(!st.admits(now), "stopped");
}

/// A change that reaches its write only after the close's deadline (its read of the file slow) starts none: the file is
/// as it was, and no write is begun after the close returned.
#[test]
fn a_change_reaching_its_write_past_the_closes_deadline_writes_nothing() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    mem.put("/p/trust.json", "{\"mods\":[]}");
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    // (the writer's read of the file held until the close's deadline has passed)
    locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    wait_until(|| locks.reads_held.load(std::sync::atomic::Ordering::Relaxed) > 0);
    assert_eq!(l.trust_close(std::time::Duration::from_millis(1)), 1, "given up at the deadline");
    locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    // (the change answered once its read returns: closed already, it waits no more)
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(locks.writes.load(std::sync::atomic::Ordering::Relaxed), 0, "no write begun after the deadline");
    assert_eq!(mem.text("/p/trust.json").as_deref(), Some("{\"mods\":[]}"), "the file as it was");
}

/// A revocation made while another mod's change is part way through its write is kept: the loader takes its view of
/// the file from what the writer wrote under the lock, never from a reading without it, which could find the file part
/// written, take the saved grant as none, and skip the revocation.
#[test]
fn a_revocation_made_while_another_write_is_part_way_is_kept() {
    let mem = Arc::new(MemDisk::new());
    for id in ["a/one", "b/two"] {
        mem.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, "\"memory.read\""));
        mem.put(format!("/p/mods/{id}/main.js"), "");
    }
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/one\",\"on\":true},{\"id\":\"b/two\",\"on\":true}]}");
    mem.put(
        "/p/trust.json",
        format!(
            "{{\"mods\":[{{\"id\":\"b/two\",\"from\":\"{}\",\"granted\":[\"memory.read\"]}}]}}",
            disk_from(&*mem, "/p/mods/b/two")
        ),
    );
    let has = |id: &str| trust_entry(&mem, id, &format!("/p/mods/{id}")).1.is_some_and(|g| g.contains("memory.read"));
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    // (a/one granted, then b/two's grant taken back: b/two's write, the second, held part way)
    locks.tear_at.store(2, std::sync::atomic::Ordering::Relaxed);
    locks.tear_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/one".into(), name: "memory.read".into(), on: true });
    l.tab().edit(Edit::Permission { id: "b/two".into(), name: "memory.read".into(), on: false });
    l.frame(&main, &mut services, &mut Scripts::default());
    wait_until(|| locks.torn.load(std::sync::atomic::Ordering::Relaxed));
    // (a/one's answer taken while the file is part written, and its grant taken back)
    l.frame(&main, &mut services, &mut Scripts::default());
    l.tab().edit(Edit::Permission { id: "a/one".into(), name: "memory.read".into(), on: false });
    l.frame(&main, &mut services, &mut Scripts::default());
    locks.tear_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert!(!has("b/two"), "b/two's revocation kept: {:?}", mem.text("/p/trust.json"));
    assert!(!has("a/one"), "a/one's revocation kept: {:?}", mem.text("/p/trust.json"));
}

/// The loader's view of the trust file is not lost to a reading without the lock that finds another program's write
/// part way (a change that never got the lock is read again after it): a file that is not a list then leaves the view
/// as it was, and a revocation made after it is kept.
#[test]
fn a_reading_part_way_through_another_programs_write_keeps_the_view() {
    let mem = Arc::new(MemDisk::new());
    for id in ["a/one", "b/two"] {
        mem.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, "\"memory.read\""));
        mem.put(format!("/p/mods/{id}/main.js"), "");
    }
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/one\",\"on\":true},{\"id\":\"b/two\",\"on\":true}]}");
    let whole = format!(
        "{{\"mods\":[{{\"id\":\"b/two\",\"from\":\"{}\",\"granted\":[\"memory.read\"]}}]}}",
        disk_from(&*mem, "/p/mods/b/two")
    );
    mem.put("/p/trust.json", whole.clone());
    let has = |id: &str| trust_entry(&mem, id, &format!("/p/mods/{id}")).1.is_some_and(|g| g.contains("memory.read"));
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let (mut l, mut services) = started_on(&mem, cfg);
    // (another program holds the lock and is part way through its write: a/one's grant never gets the lock)
    locks.held.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut torn = whole.clone().into_bytes();
    torn.truncate(whole.len() / 2);
    mem.put("/p/trust.json", torn);
    l.tab().edit(Edit::Permission { id: "a/one".into(), name: "memory.read".into(), on: true });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    l.frame(&main, &mut services, &mut Scripts::default());
    while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
        l.frame(&main, &mut services, &mut Scripts::default());
    }
    assert!(l.trust_queued.is_empty(), "a/one's change answered");
    // (the other program's write done, the lock let go: b/two's grant taken back)
    mem.put("/p/trust.json", whole);
    locks.held.store(false, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "b/two".into(), name: "memory.read".into(), on: false });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert!(!has("b/two"), "b/two's revocation kept: {:?}", mem.text("/p/trust.json"));
}

/// The game's close finishes the trust writer: a change waiting for the profile's edit lock waits no more (said not
/// kept, the file as it was), and one that can be written is written before the close returns, never cut short.
#[test]
fn closing_the_game_finishes_the_trust_writer() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    let has = |mem: &MemDisk| trust_entry(mem, "a/peek", dir).1.is_some_and(|g| g.contains("memory.read"));
    let main = MainThread::for_tests();
    for held in [true, false] {
        mem.put("/p/trust.json", "{\"mods\":[]}");
        let locks = Arc::new(Locks::new(&mem, held));
        let mut cfg = config(&mem, &[]);
        cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
        let (mut l, mut services) = started_on(&mem, cfg);
        l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
        l.frame(&main, &mut services, &mut Scripts::default());
        let t = std::time::Instant::now();
        let left = l.trust_close(std::time::Duration::from_secs(5));
        assert_eq!(left, 0, "held {held}: every change finished or given up");
        if held {
            assert!(t.elapsed() < std::time::Duration::from_secs(2), "no more waits for the lock: {:?}", t.elapsed());
            assert!(!has(&mem), "held: the file as it was");
        } else {
            assert!(has(&mem), "free: written before the close returned");
        }
    }
}

/// A confined game cannot write the trust file: its in-game grant is the builder's to keep, asked at once, with no wait
/// for the profile's edit lock on the frame thread first (another program holding it would hold the frame too).
#[test]
fn a_confined_games_unsafe_grant_takes_no_edit_lock() {
    let mem = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/peek";
    mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/peek\",\"on\":true}]}");
    mem.put("/p/trust.json", "{\"mods\":[]}");
    let main = MainThread::for_tests();
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    cfg.sandboxed = confined;
    let (mut l, mut services) = started_on(&mem, cfg);
    let before = locks.taken.load(std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    // (the change made off the frame: finished before the lock is counted)
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(locks.taken.load(std::sync::atomic::Ordering::Relaxed), before, "no edit lock waited for");
    assert_eq!(mem.text("/p/trust.json").as_deref(), Some("{\"mods\":[]}"), "not the game's to write");
}

/// A yes to a mod's code grants `exefs`, and nothing more: not `hooks.unsafe` for its `sites.toml` (a table may name
/// only the game's own sites), nor `memory.write`, which the code warning does not name. Those stay the permission
/// prompt's, after the Accept and at a start from the hash alone.
#[test]
fn a_yes_to_a_mods_code_grants_exefs_alone() {
    let disk = Arc::new(MemDisk::new());
    let dir = "/p/mods/a/hook";
    disk.put(
        format!("{dir}/mod.toml"),
        script_mod("a/hook", "\"hooks.change\", \"hooks.unsafe\", \"memory.write\", \"exefs\""),
    );
    disk.put(format!("{dir}/sites.toml"), "[sites.pouch]\nsite = \"items.pouchAdd\"\n");
    disk.put(format!("{dir}/exefs/0123456789abcdef.ips"), "PATCHEOF");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let (mut l, mut services) = started_on(&disk, config(&disk, &[]));
    assert!(granted_row(&l, "a/hook").0, "its code waits for the player's yes");
    l.tab().edit(Edit::Accept { id: "a/hook".into() });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(granted_row(&l, "a/hook"), (false, vec!["exefs".to_owned()]), "exefs, not hooks.unsafe or memory.write");
    let (accepted, granted) = trust_entry(&disk, "a/hook", dir);
    assert_eq!(granted.as_deref(), Some("[\"exefs\"]"));
    // (its entry the hash alone, as before the Accept granted anything: the start grants exefs, and nothing else)
    let hash = accepted.expect("the yes is kept");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/hook\",\"from\":\"{}\",\"accepted\":\"{hash}\"}}]}}", disk_from(&*disk, dir)),
    );
    let (l, _) = started_on(&disk, config(&disk, &[]));
    assert_eq!(granted_row(&l, "a/hook"), (false, vec!["exefs".to_owned()]));
    assert_eq!(trust_entry(&disk, "a/hook", dir).1.as_deref(), Some("[\"exefs\"]"));
}

#[test]
fn an_observe_only_mods_sites_ask_for_no_acceptance_and_show_no_warning() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/watch/mod.toml", script_mod("a/watch", "\"hooks.observe\""));
    disk.put("/p/mods/a/watch/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeHit\"\n");
    disk.put("/p/mods/a/change/mod.toml", script_mod("a/change", "\"hooks.change\""));
    disk.put("/p/mods/a/change/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeHit\"\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/watch\",\"on\":true},{\"id\":\"a/change\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let rows = l.tab().snapshot(false).rows.clone();
    let row = |id: &str| rows.iter().find(|r| r.id == id).unwrap().clone();
    let (watch, change) = (row("a/watch"), row("a/change"));
    assert!(!watch.asks && watch.warning.is_empty(), "observe-only: no acceptance, no warning");
    assert!(watch.build, "its sites still wait for a build that has them");
    assert!(l.rows()[l.row("a/watch").unwrap()].observe_only);
    assert!(change.asks && change.warning.contains("changes the game's code"), "hooks.change: the warning first");
    assert!(!l.rows()[l.row("a/change").unwrap()].observe_only);
    // (the stamp takes its sites with no acceptance, and the trust file is never written for it)
    let stamp = l.mods_stamp();
    assert_eq!(stamp.mods.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a/watch"]);
    assert!(disk.text("/p/trust.json").is_none());
    // (its sites changed: nothing is asked again; only a build that has them as they are now lets it start)
    disk.put("/p/mods/a/watch/sites.toml", "format = 1\n[[site]]\nsite = \"player.lifeWrite\"\n");
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let watch = l.tab().snapshot(false).rows.iter().find(|r| r.id == "a/watch").unwrap().clone();
    assert!(!watch.asks && watch.warning.is_empty() && watch.build);
}

#[test]
fn the_prompts_answer_is_an_edit_made_at_the_next_frame() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"input.write\""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    prompting(&services);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let serial = l.tab().snapshot(false).prompt.clone().expect("the game asks").serial;
    l.tab().edit(Edit::Answer { serial: serial + 1, allow: true }); // (not the one waiting: ignored)
    l.tab().edit(Edit::Answer { serial, allow: true });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.started, ["a/hud"]);
}

#[test]
fn the_starts_layers_follow_the_list_and_leave_out_links() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/x.bin", "a's");
    disk.put("/p/mods/a/romfs/UI/only_a.bin", "a");
    disk.put("/p/mods/b/romfs/UI/x.bin", "b's");
    disk.put_link("/p/mods/b/romfs/up");
    disk.put("/p/mods/off/romfs/UI/x.bin", "off");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/b\"},{\"id\":\"local/a\"},{\"id\":\"local/off\",\"on\":false}]}",
    );
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    assert_eq!(l.publish_layers(&layers, None, None), 3, "a's two and b's one; not the link, not the mod that is off");
    let table = layers.live();
    let x = table.find(&content::layers::key("UI/x.bin")).unwrap();
    assert_eq!(x.served(), Some(Path::new("/p/mods/a/romfs/UI/x.bin")), "the mod lower in the list wins");
    assert_eq!(x.copies().len(), 2);
    assert_eq!(x.top().unwrap().size, 3);
    assert!(table.find("up").is_none());
    assert!(table.find("ui").unwrap().is_dir());
}

#[test]
fn the_mods_tab_says_an_archive_is_served_as_one() {
    let disk = Arc::new(MemDisk::new());
    let pack = "Pack/Actor/A.pack.zs";
    // (a is only the higher mod's change, so an archive is made; c is the file the lower mod takes)
    disk.put(format!("/p/mods/a/romfs/{pack}"), content::sarc::build(&[("a", b"A1"), ("c", b"C1")]).unwrap());
    disk.put(format!("/p/mods/b/romfs/{pack}"), content::sarc::build(&[("a", b"A"), ("c", b"C2")]).unwrap());
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/a\"},{\"id\":\"local/b\"}]}");
    let mut game = std::collections::BTreeMap::new();
    game.insert(pack.to_owned(), content::sarc::build(&[("a", b"A"), ("c", b"C")]).unwrap());
    let rom = DiskRom { disk: Arc::clone(&disk), game, ..Default::default() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let note = |id: &str| {
        let i = l.rows().iter().position(|r| r.id == id).expect(id);
        l.texts(i, None).1
    };
    let a = note("local/a");
    let b = note("local/b");
    assert!(a.contains("1 of its archives is served as one with other mods' copies."), "{a}");
    assert!(a.contains("1 file inside them is taken by a mod lower in the list."), "{a}");
    assert!(b.contains("1 of its archives is served as one with other mods' copies."), "{b}");
    assert!(!b.contains("taken by a mod lower"), "{b}");
}

#[test]
fn no_romfs_publishes_nothing() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/a.ips", "AAAA");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    assert_eq!(l.publish_layers(&layers, None, None), 0);
    assert!(layers.live().is_empty());
}

#[test]
fn safe_start_finds_no_players_mod_and_writes_nothing() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    disk.make_dirs(Path::new("/u"));
    let mut cfg = config(&disk, &CLOCK);
    cfg.safe_start = true;
    let mut l = Loader::new(cfg);
    l.scan();
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["system/clock"], "an always system mod alone");
    assert!(disk.get("/p/profile.json").is_none(), "read again at the next start, never written");
}

fn one_mod_tested(name: &str) -> Option<String> {
    (name == "HOS_MOD_TESTS").then(|| "/t/hud".into())
}

/// The test mode's mods are the development mods it was given (`LONGSHOT_DEV_MODS`): each on and granted, the
/// profile's own mods not looked at, its list neither read nor written.
#[test]
fn a_test_run_tests_its_development_mods_alone_on_and_granted() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/t/hud/mod.toml", script_mod("a/hud", "\"storage\""));
    disk.put("/p/mods/other/mod.toml", script_mod("b/other", ""));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"b/other\",\"path\":\"mods/other\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut cfg = config(&disk, &[]);
    cfg.switch = one_mod_tested;
    cfg.dev_mods = vec!["/t/hud".into()];
    let mut l = Loader::new(cfg);
    assert!(l.tests_on());
    assert_eq!(l.cfg.list_path(), None, "the profile's list is not the test run's");
    l.start(&main, &mut services);
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["a/hud"], "only the folder tested is looked at");
    assert_eq!(l.test_row(0), TestRow::Starting, "on, though the list does not name it, and granted storage");
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.test_row(0), TestRow::Started { id: "a/hud".into(), root: "/t/hud".into() });
    assert_eq!(l.test_row(1), TestRow::End);
}

// ---- the profile's mods

/// No profile (`LONGSHOT_PROFILE` unset): the system mods alone, nothing read or written.
#[test]
fn no_profile_has_no_players_mods() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    let mut cfg = config(&disk, &CLOCK);
    cfg.profile = None;
    let mut l = Loader::new(cfg);
    l.scan();
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["system/clock"]);
    assert_eq!((l.cfg.list_path(), l.cfg.trust_path(), l.cfg.mods_dir()), (None, None, None));
}

/// A development mod (`LONGSHOT_DEV_MODS`, `mod run`'s) loads beside the profile's mods, on, and a switch of it is
/// never written into the profile's list.
#[test]
fn a_development_mod_loads_and_is_never_the_profiles() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    disk.put("/dev/hud/mod.toml", script_mod("a/hud", ""));
    disk.put(
        "/p/profile.json",
        "{\"v\": 1, \"mods\": [{\"id\": \"local/grass\", \"path\": \"mods/grass\", \"on\": true}]}",
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut cfg = config(&disk, &[]);
    let joined = std::env::join_paths(["/dev/hud", ""]).unwrap();
    cfg.dev_mods = dev_mods(joined.to_str());
    assert_eq!(cfg.dev_mods, [PathBuf::from("/dev/hud")], "an empty part left out");
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let hud = l.row("a/hud").expect("the development mod's row");
    assert!(l.rows()[hud].dev && l.rows()[hud].enabled);
    l.tab().edit(Edit::Switch { id: "local/grass".into(), on: false });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let text = disk.text("/p/profile.json").unwrap();
    assert!(text.contains("\"on\": false") && !text.contains("a/hud"), "{text}");
}

/// Without the builder's mod store (`LONGSHOT_MOD_STORE`) there are no source mods: one is left out, its entry kept,
/// and nothing is unpacked or read for it.
#[test]
fn without_the_store_a_source_mod_is_left_out() {
    let list = "{\"mods\": [{\"id\": \"a/hud\", \"version\": \"1.0.0\", \"hash\": \"sha256:aa\", \"on\": true}]}";
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/profile.json", list);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.rows().is_empty(), "no store: left out");
    assert_eq!(disk.text("/p/profile.json").as_deref(), Some(list), "its entry kept");
    assert!(disk.get("/g/modcache/sources/sha256aa/main.js").is_none(), "nothing unpacked");
}

/// A mod's `reshade/` folder is its presets only with `gfx.shader`.
#[test]
fn a_mods_reshade_folder_needs_gfx_shader() {
    let disk = Arc::new(MemDisk::new());
    for (id, perms) in [("a/looks", "\"gfx.shader\""), ("a/none", "")] {
        let manifest =
            format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\npermissions = [{perms}]\n");
        disk.put(format!("/p/mods/{id}/mod.toml"), manifest);
        disk.put(format!("/p/mods/{id}/reshade/presets/warm.ini"), "Techniques=A@a.fx\n");
        disk.put(format!("/p/mods/{id}/reshade/shaders/a.fx"), "x");
    }
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/looks\",\"on\":true},{\"id\":\"a/none\",\"on\":true}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let packs = l.reshade_packs(&[]);
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].mod_id, "a/looks");
    let files: Vec<&str> = packs[0].files.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(files, ["presets/warm.ini", "shaders/a.fx"]);
}

/// A mod folder of ReShade presets alone.
fn looks_mod(disk: &MemDisk, id: &str) {
    let manifest =
        format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\npermissions = [\"gfx.shader\"]\n");
    disk.put(format!("/p/mods/{id}/mod.toml"), manifest);
    disk.put(format!("/p/mods/{id}/reshade/presets/warm.ini"), "Techniques=A@a.fx\n");
    disk.put(format!("/p/mods/{id}/reshade/shaders/a.fx"), "x");
}

fn pack_mod(disk: &MemDisk, id: &str) {
    let manifest = format!(
        "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\npermissions = [\"gfx.textures\"]\n"
    );
    disk.put(format!("/p/mods/{id}/mod.toml"), manifest);
    disk.put(format!("/p/mods/{id}/textures/Grass.png"), "x");
}

fn packs(l: &mut Loader) -> Vec<String> {
    l.texture_packs().into_iter().map(|p| p.id).collect()
}

fn gives(l: &mut Loader) -> Vec<String> {
    l.reshade_packs(&[]).into_iter().map(|p| p.mod_id).collect()
}

/// A loader run for two frames over `disk`, its presets read as the game's start does.
fn running_looks(disk: &Arc<MemDisk>) -> (MainThread, Services, Loader, Scripts) {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.scan();
    let _ = l.reshade_packs(&[]);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    (main, services, l, s)
}

/// The Mods tab's switch, and the frame it takes effect in.
fn switch(l: &mut Loader, main: &MainThread, services: &mut Services, s: &mut Scripts, id: &str, on: bool) {
    l.tab().edit(Edit::Switch { id: id.into(), on });
    for _ in 0..2 {
        l.frame(main, services, s);
    }
}

#[test]
fn a_mod_of_presets_alone_is_switched_while_the_game_runs() {
    let disk = Arc::new(MemDisk::new());
    looks_mod(&disk, "a/looks");
    looks_mod(&disk, "a/later");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/looks\",\"on\":true},{\"id\":\"a/later\",\"on\":false}]}");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    assert!(l.rows().iter().all(|r| r.live));
    assert!(!l.take_reshade_changed(), "the start changed nothing since they were read");
    switch(&mut l, &main, &mut services, &mut s, "a/looks", false);
    assert!(l.take_reshade_changed());
    assert!(gives(&mut l).is_empty());
    assert_eq!(l.changed(), 0, "no restart offered");
    // (and one that was off at the start)
    switch(&mut l, &main, &mut services, &mut s, "a/later", true);
    assert!(l.take_reshade_changed());
    assert_eq!(gives(&mut l), ["a/later"]);
    assert!(!l.take_reshade_changed(), "asked once a change");
    assert_eq!(l.changed(), 0);
}

#[test]
fn a_script_mods_presets_follow_its_switch() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", "\"gfx.shader\""));
    disk.put("/p/mods/a/hud/main.js", "");
    disk.put("/p/mods/a/hud/reshade/presets/warm.ini", "Techniques=A@a.fx\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true,\"granted\":[\"gfx.shader\"]}]}");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    assert_eq!(gives(&mut l), ["a/hud"]);
    switch(&mut l, &main, &mut services, &mut s, "a/hud", false);
    assert!(l.take_reshade_changed());
    assert!(gives(&mut l).is_empty());
}

/// A script mod's shaders run only with the player's grant: not while it waits for it, and not once taken back.
#[test]
fn a_script_mods_presets_need_the_players_grant() {
    let disk = Arc::new(MemDisk::new());
    for id in ["a/hud", "a/waits"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, "\"gfx.shader\""));
        disk.put(format!("/p/mods/{id}/main.js"), "");
        disk.put(format!("/p/mods/{id}/reshade/presets/warm.ini"), "Techniques=A@a.fx\n");
    }
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/hud\",\"on\":true,\"granted\":[\"gfx.shader\"]},{\"id\":\"a/waits\",\"on\":true}]}",
    );
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    assert_eq!(l.rows()[l.row("a/waits").unwrap()].state, State::Waits);
    assert_eq!(gives(&mut l), ["a/hud"], "not granted: nothing of it runs on the GPU");
    let permission = |on| Edit::Permission { id: "a/hud".into(), name: "gfx.shader".into(), on };
    for (on, given) in [(false, Vec::new()), (true, vec!["a/hud".to_owned()])] {
        l.tab().edit(permission(on));
        for _ in 0..3 {
            l.frame(&main, &mut services, &mut s);
        }
        assert!(l.take_reshade_changed(), "granted {on}");
        assert_eq!(gives(&mut l), given, "granted {on}");
    }
}

/// A file that cannot be read, or one too large, leaves the mod's presets as they were rather than taking them away.
#[test]
fn a_reshade_folder_that_cannot_be_read_keeps_its_presets() {
    let disk = Arc::new(MemDisk::new());
    looks_mod(&disk, "a/looks");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/looks\",\"on\":true}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let before = l.reshade_packs(&[]);
    assert_eq!(before.len(), 1);
    disk.put("/p/mods/a/looks/reshade/shaders/big.fx", "x".repeat(crate::reshade::FILE_BYTES_MAX + 1));
    assert_eq!(l.reshade_packs(&before), before);
    assert!(l.reshade_packs(&[]).is_empty(), "never read: not used");
}

#[test]
fn a_mod_whose_switch_waits_for_a_restart_keeps_its_presets() {
    let disk = Arc::new(MemDisk::new());
    looks_mod(&disk, "a/files");
    // (a save folder of its own: made at a start)
    let manifest = disk.text("/p/mods/a/files/mod.toml").unwrap();
    disk.put("/p/mods/a/files/mod.toml", format!("{manifest}saves = \"separate\"\n"));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/files\",\"on\":true}]}");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    assert!(!l.rows()[0].live);
    switch(&mut l, &main, &mut services, &mut s, "a/files", false);
    assert!(!l.take_reshade_changed());
    assert_eq!(gives(&mut l), ["a/files"], "as the start made it");
    assert_ne!(l.changed(), 0, "the restart is offered");
}

#[test]
fn an_edit_under_a_mods_reshade_folder_asks_for_the_presets_again() {
    let disk = Arc::new(MemDisk::new());
    looks_mod(&disk, "a/looks");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/looks\",\"on\":true}]}");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    let before = l.reshade_packs(&[]);
    l.watch().start_for_tests("/p/mods", "/p/profile.json", &[]);
    disk.put("/p/mods/a/looks/reshade/shaders/a.fx", "y");
    l.watch().notice_for_tests(0, "a/looks/reshade/shaders/a.fx");
    let _ = l.watch().settle_for_tests(crate::watch::QUIET_NS);
    l.frame(&main, &mut services, &mut s);
    assert!(l.take_reshade_changed());
    assert_ne!(l.reshade_packs(&[]), before);
}

/// The profile's list changed while the game runs (the launcher's, the builder's `set_mods`): a switch it changed is
/// applied, a mod it adds or takes away waits for the next start.
#[test]
fn a_changed_profile_list_switches_its_mods() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "grass");
    files_mod(&disk, "trees");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/grass\",\"on\":true},{\"id\":\"local/trees\",\"on\":true}]}",
    );
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let now = ModsList::parse(
        b"{\"mods\":[{\"id\":\"local/grass\",\"on\":false},{\"id\":\"new/one\",\"version\":\"1.0.0\",\"hash\":\"h\"}]}",
    )
    .unwrap();
    let grass = l.row("local/grass").unwrap();
    let (switches, later) = l.list_switches(&now);
    assert_eq!(switches, [(grass, false)]);
    assert_eq!(later, ["local/trees", "new/one"]);
}

// ---- hot reload

/// A folder script mod `a/hud` running after two frames, with the services and the script host.
fn running_hud(disk: &Arc<MemDisk>) -> (MainThread, Services, Loader, Scripts) {
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", ""));
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hud\",\"on\":true},{\"id\":\"local/grass\",\"on\":true}]}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/hud").unwrap()].state, State::Running);
    s.calls.clear();
    (main, services, l, s)
}

#[test]
fn a_reload_tells_the_mod_takes_its_values_stops_it_and_starts_it_next_frame() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.kept = vec![
        ("count".into(), Ok(crate::value::Json::parse("{\"n\":3}").unwrap())),
        ("socket".into(), Err("the value.s is a function".into())),
    ];
    assert_eq!(l.watch().request("a/hud"), Ok(()));
    l.frame(&main, &mut services, &mut s);
    assert_eq!(
        s.calls,
        ["check a/hud", "fire dev.reloading a/hud", "take a/hud", "stop a/hud"],
        "no stopping at a reload"
    );
    let i = l.row("a/hud").unwrap();
    assert_eq!(l.rows()[i].state, State::Pending, "the reap of the old instance is not a stop");
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls.last().map(String::as_str), Some("start a/hud"), "a new instance at the next frame");
    assert_eq!(l.rows()[i].state, State::Running);
    assert_eq!(s.started, ["a/hud", "a/hud"]);
    let lines: Vec<String> = host_sys::fake::log_lines().into_iter().map(|(_, t)| t).collect();
    assert!(lines.iter().any(|t| t == "script runtime: a/hud: reloading (asked for)"), "{lines:?}");
    assert!(lines.iter().any(|t| t.contains("dev.keep(\"socket\") is not kept across the reload")), "{lines:?}");
}

#[test]
fn a_reload_whose_code_does_not_compile_keeps_the_old_instance_and_shows_why_until_a_fix_reloads() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.check_fails = Some("src/main.ts:3:7: Expected `;`".into());
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls, ["check a/hud"], "not told, not stopped");
    let i = l.row("a/hud").unwrap();
    assert_eq!(l.rows()[i].state, State::Running, "the old instance runs on");
    assert!(l.rows()[i].why.contains("src/main.ts:3:7: Expected `;`"), "{}", l.rows()[i].why);
    let lines: Vec<String> = host_sys::fake::log_lines().into_iter().map(|(_, t)| t).collect();
    assert!(
        lines.iter().any(|t| t.contains("a/hud: not reloaded") && t.contains("the old instance keeps running")),
        "{lines:?}"
    );
    // (fixed: the next reload replaces it, and the error is gone)
    s.check_fails = None;
    s.calls.clear();
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls, ["check a/hud", "fire dev.reloading a/hud", "take a/hud", "stop a/hud", "start a/hud"]);
    assert_eq!(l.rows()[i].state, State::Running);
    assert!(l.rows()[i].why.is_empty());
    assert_eq!(s.started, ["a/hud", "a/hud"]);
}

#[test]
fn a_mod_that_faults_in_its_reloading_listener_stays_stopped_until_asked_again() {
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.faults_on_reloading = Some("a/hud".into());
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls, ["check a/hud", "fire dev.reloading a/hud"], "neither its values taken nor stopped again");
    let i = l.row("a/hud").unwrap();
    assert_eq!(l.rows()[i].state, State::Stopped);
    // (its folder is still watched: the next reload starts it again)
    s.faults_on_reloading = None;
    l.watch().request("a/hud").unwrap();
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Running);
    assert_eq!(s.started, ["a/hud", "a/hud"]);
}

#[test]
fn only_a_folder_script_mod_can_be_reloaded() {
    let disk = Arc::new(MemDisk::new());
    let (_main, _services, l, _s) = running_hud(&disk);
    let w = l.watch();
    assert!(w.has("a/hud"));
    assert_eq!(w.request("local/grass"), Err(crate::watch::RequestError::NotWatched("local/grass".into())));
    assert!(w.request("no/such").is_err());
}

#[test]
fn a_mod_turned_off_is_watched_no_more() {
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    l.tab().edit(Edit::Switch { id: "a/hud".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/hud").unwrap()].state, State::Off);
    assert!(!l.watch().has("a/hud"));
}

#[test]
fn shift_f8_reloads_every_watched_folder_mod_once_a_press() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    host_sys::fake::set_key("F8", true);
    host_sys::fake::set_key("Shift", true);
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(s.calls.iter().filter(|c| *c == "stop a/hud").count(), 1, "held down: one press");
    assert_eq!(s.started, ["a/hud", "a/hud"]);
}

// ---- the content stage and the merged files

/// The game's files in memory, the host's on the test's disk (a `.zs` kept decoded).
#[derive(Default, Clone)]
struct DiskRom {
    disk: Arc<MemDisk>,
    game: std::collections::BTreeMap<String, Vec<u8>>,
    /// The paths written as a zstd frame (`write`'s `zs`), every clone's.
    zs: Arc<std::sync::Mutex<Vec<PathBuf>>>,
    /// A path whose write fails, as on a full disk.
    refuse: Arc<std::sync::Mutex<Option<String>>>,
    /// The game's build ([`content::merge::Rom::game_build`]).
    build: String,
    /// The host files read, every clone's, in their order.
    host_reads: Arc<std::sync::Mutex<Vec<PathBuf>>>,
    /// Files the build made for the PC in place of the game's (a reworded text archive): what
    /// [`content::merge::Rom::game`] serves, not [`content::merge::Rom::game_original`].
    reworded: std::collections::BTreeMap<String, Vec<u8>>,
}

impl DiskRom {
    /// The game as one start's stage reads it (a copy: the test may change the game between starts).
    fn stage(&self) -> Arc<dyn content::merge::Rom> {
        Arc::new(self.clone())
    }
}

impl content::merge::Rom for DiskRom {
    fn game(&self, rel: &str) -> Option<Vec<u8>> {
        let find = |m: &std::collections::BTreeMap<String, Vec<u8>>| {
            m.iter().find(|(k, _)| k.eq_ignore_ascii_case(rel)).map(|(_, v)| v.clone())
        };
        find(&self.reworded).or_else(|| find(&self.game))
    }
    fn game_original(&self, rel: &str) -> Option<Vec<u8>> {
        self.game.iter().find(|(k, _)| k.eq_ignore_ascii_case(rel)).map(|(_, v)| v.clone())
    }
    fn game_list(&self, rel: &str) -> Option<Vec<(String, bool)>> {
        let prefix = format!("{rel}/");
        let mut out: Vec<(String, bool)> = Vec::new();
        for k in self.game.keys() {
            let Some(rest) = k.strip_prefix(&prefix) else { continue };
            let (name, is_dir) = rest.split_once('/').map_or((rest, false), |(d, _)| (d, true));
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.to_owned(), is_dir));
            }
        }
        (!out.is_empty()).then_some(out)
    }
    fn game_size(&self, rel: &str) -> Option<u64> {
        self.game(rel).map(|d| d.len() as u64)
    }
    fn game_build(&self) -> String {
        self.build.clone()
    }
    fn host(&self, path: &Path, _zs: bool) -> Option<Vec<u8>> {
        self.host_reads.lock().unwrap().push(path.to_path_buf());
        self.disk.get(path)
    }
    fn exists(&self, path: &Path) -> bool {
        self.disk.get(path).is_some()
    }
    fn write(&self, path: &Path, data: &[u8], zs: bool) -> bool {
        if self.refuse.lock().unwrap().as_deref().is_some_and(|r| path.to_string_lossy().ends_with(r)) {
            return false;
        }
        if zs {
            self.zs.lock().unwrap().push(path.to_path_buf());
        }
        path.parent().is_some_and(|p| self.disk.make_dirs(p)) && self.disk.write_atomic(path, data)
    }
}

/// A call host for the stand-in content module's calls.
struct StageHost;

impl crate::call::CallHost for StageHost {
    fn promise(&mut self) -> crate::call::Promise {
        Arc::new(crate::call::Settlements::default()).promise(1)
    }
    fn call_now(&mut self, _cb: crate::value::CallbackId) -> crate::error::ApiResult<Value> {
        Err(crate::error::ApiError::host("none"))
    }
    fn keep(&mut self, _cb: crate::value::CallbackId) {}
    fn release(&mut self, _cb: crate::value::CallbackId) {}
    fn charge(&mut self, _bytes: usize) -> Option<crate::call::HeapCharge> {
        None
    }
    fn fault(&mut self, _at: &str, _what: &str) {}
}

/// A stand-in engine: a content module is lines of `<kind> <declaration's JSON>`, each declared as the module's call
/// would (`throw <why>` fails it; `if <feature> <line>` is the line where `has()` says the feature is there).
struct Declares {
    disk: Arc<MemDisk>,
    ran: Vec<String>,
}

impl crate::script::ContentRunner for Declares {
    fn run(&mut self, services: &Services, m: &crate::script::ContentModule<'_>) -> Result<(), String> {
        use crate::bindings::ContentApi;
        self.ran.push(m.id.to_string());
        let text = self.disk.text(m.root.join(m.module)).ok_or("no module")?;
        for line in text.lines() {
            let mut host = StageHost;
            let mut cx = crate::call::CallCx::elsewhere(crate::call::Context::Content, m.id, &mut host);
            let line = match line.strip_prefix("if ").and_then(|l| l.split_once(' ')) {
                Some((feature, line)) => {
                    let feature = crate::bindings::Feature::by_name(feature);
                    if !crate::bindings::LongshotApi::has(services, &mut cx, feature).map_err(|e| e.message)? {
                        continue;
                    }
                    line
                }
                None => line,
            };
            let (kind, def) = line.split_once(' ').unwrap_or((line, ""));
            if kind == "throw" {
                return Err(def.to_owned());
            }
            let def = crate::value::Json::parse(def).map_err(|e| e.message)?;
            let r = match kind {
                "item" => ContentApi::item(services, &mut cx, &def).map(drop),
                "actor" => ContentApi::actor(services, &mut cx, &def).map(drop),
                "patch" => ContentApi::patch(services, &mut cx, &def),
                "sound" => ContentApi::sound(services, &mut cx, &def).map(drop),
                "alias" => ContentApi::alias(services, &mut cx, &def).map(drop),
                "setting" => {
                    // (`settings.get(<def>)`, its answer said in `ran`)
                    let id: String = serde_json::from_str(def.as_str()).map_err(|e| e.to_string())?;
                    let v = crate::bindings::SettingsApi::get(services, &mut cx, &id).map_err(|e| e.message)?;
                    self.ran.push(format!("setting {}", v.as_str()));
                    Ok(())
                }
                "copy" => {
                    // (`{"from": <row>, "to": <row>}`: the actor table's row `from` read at the call (`read.rowSync`),
                    // its Size said in `ran` and set into the row `to` by a patch)
                    let at = |k: &str| {
                        serde_json::from_str::<serde_json::Value>(def.as_str()).ok()?[k].as_str().map(str::to_owned)
                    };
                    let (from, to) = (at("from").unwrap_or_default(), at("to").unwrap_or_default());
                    let row = crate::bindings::ContentReadApi::row_sync(services, &mut cx, "ActorInfo", &from)
                        .map_err(|e| e.message)?;
                    let size = serde_json::from_str::<serde_json::Value>(row.as_str()).ok().map(|r| r["Size"].clone());
                    let size = size.unwrap_or(serde_json::Value::Null);
                    self.ran.push(format!("read {size}"));
                    let patch = serde_json::json!({ "target": ACTOR_INFO,
                        "rows": [{ "op": "set", "key": to, "path": "Size", "value": size }] });
                    let patch = crate::value::Json::parse(&patch.to_string()).map_err(|e| e.message)?;
                    ContentApi::patch(services, &mut cx, &patch)
                }
                "named" => {
                    // (`{"from": <row>}`: the actor table's row `from` read at the call, an item `size<Size>` declared)
                    let from = serde_json::from_str::<serde_json::Value>(def.as_str())
                        .ok()
                        .and_then(|d| d["from"].as_str().map(str::to_owned));
                    let row = crate::bindings::ContentReadApi::row_sync(
                        services,
                        &mut cx,
                        "ActorInfo",
                        &from.unwrap_or_default(),
                    )
                    .map_err(|e| e.message)?;
                    let size = serde_json::from_str::<serde_json::Value>(row.as_str()).ok().map(|r| r["Size"].clone());
                    let size = size.unwrap_or(serde_json::Value::Null);
                    self.ran.push(format!("read {size}"));
                    let item = serde_json::json!({ "id": format!("size{size}"), "from": "Item_Boots_Iron" });
                    let item = crate::value::Json::parse(&item.to_string()).map_err(|e| e.message)?;
                    ContentApi::item(services, &mut cx, &item).map(drop)
                }
                _ => return Err(format!("no kind {kind}")),
            };
            r.map_err(|e| e.message)?;
        }
        Ok(())
    }
}

fn content_mod(disk: &MemDisk, id: &str, module: &str, perms: &str) {
    let dir = format!("/p/mods/{id}");
    disk.put(
        format!("{dir}/mod.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nmultiplayer = \"all\"\n\
             content = \"content.js\"\npermissions = [{perms}]\n"
        ),
    );
    disk.put(format!("{dir}/content.js"), module);
}

fn table(rows: &[&str]) -> Vec<u8> {
    use content::byml::{Dict, Document, Node};
    let rows = rows
        .iter()
        .map(|r| {
            let mut d = Dict::new();
            d.insert("__RowId", Node::string(r));
            d.insert("Size", Node::Int(1));
            Node::Dict(d)
        })
        .collect();
    Document { big_endian: false, version: 7, root: Some(Node::Array(rows)) }.write().unwrap()
}

fn actor_pack(actor: &str) -> Vec<u8> {
    use content::byml::{Dict, Document, Node};
    let mut comps = Dict::new();
    comps.insert("ModelInfoRef", Node::string("?Component/ModelInfo/X.game__component__ModelInfo.bgyml"));
    let mut root = Dict::new();
    root.insert("Components", Node::Dict(comps));
    let param = Document { big_endian: false, version: 7, root: Some(Node::Dict(root)) }.write().unwrap();
    content::sarc::build(&[(&format!("Actor/{actor}.engine__actor__ActorParam.bgyml"), &param)]).unwrap()
}

const ACTOR_INFO: &str = "RSDB/ActorInfo.Product.100.rstbl.byml.zs";

fn boots_game(disk: &Arc<MemDisk>) -> DiskRom {
    let mut game = std::collections::BTreeMap::new();
    game.insert(ACTOR_INFO.to_owned(), table(&["Enemy_Octorok", "Item_Boots_Iron"]));
    game.insert("Pack/Actor/Item_Boots_Iron.pack.zs".to_owned(), actor_pack("Item_Boots_Iron"));
    DiskRom { disk: Arc::clone(disk), game, ..Default::default() }
}

/// The bytes the layers serve at a path, `None` the game's own.
fn served(layers: &content::layers::Layers, disk: &MemDisk, rel: &str) -> Option<Vec<u8>> {
    layers.live().find(&content::layers::key(rel))?.served().and_then(|p| disk.get(p))
}

#[test]
fn a_content_mod_s_item_is_declared_its_outputs_served_and_its_name_resolves() {
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert!(l.has_content_modules());
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    assert_eq!(run.ran, ["mooki/boots"]);
    let id = ModId::new("mooki/boots");
    let name = stage.content_resolve(&id, ":boots").expect("the stage's name");
    assert!(name.starts_with("Item_M") && name.ends_with("_boots"), "{name}");
    // (its outputs served: the new actor's pack, its row in the actor table)
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let pack = served(&layers, &disk, &format!("Pack/Actor/{name}.pack.zs")).expect("its pack is served");
    let param = format!("Actor/{name}.engine__actor__ActorParam.bgyml");
    assert!(!content::sarc::find(&pack, param.as_bytes()).unwrap().is_empty(), "its own ActorParam");
    let rows = served(&layers, &disk, ACTOR_INFO).expect("the table is served patched");
    let doc = content::byml::Document::read(&rows).unwrap();
    let keys: Vec<&str> = (0..3).filter_map(|i| doc.root.as_ref()?.child(i)?.get("__RowId")?.text()).collect();
    assert_eq!(keys.len(), 3, "{keys:?}");
    assert!(keys.contains(&name.as_str()));
    // (the runtime's services are given the declarations at the start: the name resolves there too)
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(services.content_resolve(&ModId::new("other/mod"), "mooki/boots:boots"), Some(name));
    assert_eq!(l.rows()[l.row("mooki/boots").unwrap()].state, State::Content);
    // (loaded with no code: it never runs, and the services count it loaded in this run, its save flags reached)
    assert!(!services.runs(&id), "no code runs");
    assert!(services.loaded_in_run(&id), "the loader told the services it is loaded");
}

/// A mod with no code that declares save flags (a campaign's data-only root) never starts: at the game's start the
/// loader counts it loaded with its storage opened at its manifest's version, before any mod reaches its flags, so a
/// slot a newer version of it wrote is refused as a running mod's is. One with no flags has no store.
#[test]
fn a_mod_with_no_code_that_declares_save_flags_has_its_storage_opened_at_its_version() {
    let disk = Arc::new(MemDisk::new());
    let toml = |id: &str, more: &str| {
        format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.2.0\"\napi = \"0.3\"\nmultiplayer = \"all\"\n{more}")
    };
    let flags = "permissions = [\"storage\"]\n\n[[saveFlags]]\nid = \"doorOpen\"\nkind = \"switch\"\nshared = true\n";
    disk.put("/p/mods/c/root/mod.toml", toml("c/root", flags));
    disk.put("/p/mods/c/plain/mod.toml", toml("c/plain", ""));
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"c/root\",\"granted\":[\"storage\"]},{\"id\":\"c/plain\",\"granted\":[]}]}",
    );
    let mut l = Loader::new(config(&disk, &[]));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    for id in ["c/root", "c/plain"] {
        assert_eq!(l.rows()[l.row(id).unwrap()].state, State::Content, "{id}");
        assert!(services.loaded_in_run(&ModId::new(id)), "{id}");
    }
    assert_eq!(services.storage.borrow().attached_at("c/root"), Some(Version::new(1, 2, 0)));
    assert_eq!(services.storage.borrow().attached_at("c/plain"), None, "no flags: no store");
}

#[test]
fn an_item_whose_mesh_is_not_made_has_no_name_in_the_session() {
    let disk = Arc::new(MemDisk::new());
    // (the copied item's pack says no model, so the mesh has none to go into)
    content_mod(
        &disk,
        "mooki/boots",
        "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}\n\
         item {\"id\": \"lamp\", \"from\": \"Item_Boots_Iron\", \"mesh\": {\"file\": \"lamp.lsmesh\", \"shape\": \"Body\"}}",
        "\"content.add\"",
    );
    disk.put("/p/mods/mooki/boots/lamp.lsmesh", "LSMESH1");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    let id = ModId::new("mooki/boots");
    let lamp = stage.content_resolve(&id, ":lamp").expect("declared");
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    assert_eq!(served(&layers, &disk, &format!("Pack/Actor/{lamp}.pack.zs")), None, "no pack of it");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(services.content_resolve(&id, ":lamp"), None, "nor a name a script can spawn or grant");
    assert!(services.content_resolve(&id, ":boots").is_some(), "the mod's other item is there");
    // (the game name content.item() gave the module, used as it is: a reward or a grant of it is not a mod item's)
    assert!(!services.content_item(&lamp), "not an item of the mods' by its game name");
    assert!(!services.content_declares(&lamp), "nor declared content");
    let boots = services.content_resolve(&id, ":boots").unwrap();
    assert!(services.content_item(&boots) && services.content_declares(&boots), "the other item is");
    // (a later build of the layers that makes it: its name is back)
    services.content_not_added(std::collections::BTreeSet::new());
    assert_eq!(services.content_resolve(&id, ":lamp"), Some(lamp.clone()));
    assert!(services.content_item(&lamp) && services.content_declares(&lamp));
}

/// A WAV file of 16-bit mono PCM at `rate`: `frames` samples of a ramp.
fn wav(rate: u32, frames: usize) -> Vec<u8> {
    let data: Vec<u8> = (0..frames).flat_map(|i| ((i as i16).wrapping_mul(64)).to_le_bytes()).collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

/// content.sound: the mod's WAV made the game's stream (its stereo and its loop), a BWAV served in the stream's place.
#[test]
fn a_content_sound_is_made_the_games_stream_and_served() {
    const STREAM: &str = "Sound/Resource/Stream/BGM_Field.bwav";
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/tune", "sound {\"replace\": \"BGM_Field\", \"file\": \"tune.wav\"}", "\"content.add\"");
    disk.put("/p/mods/mooki/tune/tune.wav", wav(24_000, 2400));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/tune\",\"granted\":[\"content.add\"]}]}");
    let mut rom = boots_game(&disk);
    // (the game's stream: stereo, looping from its start)
    let game_pcm = vec![0i16; 2 * 4800];
    rom.game.insert(STREAM.to_owned(), content::assets::bwav::write(&game_pcm, 2, Some(0)).unwrap());
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let made = served(&layers, &disk, STREAM).expect("the stream is served the mod's");
    let s = content::assets::bwav::stream(STREAM, &made).expect("a stream's BWAV");
    assert_eq!(s, content::assets::bwav::Stream { channels: 2, loops: true }, "the game's channels and loop");
}

/// A mod whose content module declares `aliases` (each `(from, to)`), granted `content.add`.
fn alias_mod(disk: &MemDisk, aliases: &[(&str, &str)]) {
    let lines: Vec<String> =
        aliases.iter().map(|(f, t)| format!("alias {{\"from\": \"{f}\", \"to\": \"{t}\"}}")).collect();
    content_mod(disk, "mooki/alias", &lines.join("\n"), "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/alias\",\"granted\":[\"content.add\"]}]}");
}

/// One start's content stage and layers: what is served at `rel` (and at `also`), and the stage's folder.
fn alias_start(disk: &Arc<MemDisk>, rom: &DiskRom, run: &mut Declares, rel: &str) -> (Option<Vec<u8>>, PathBuf) {
    let (made, _, out) = alias_start_two(disk, rom, run, rel, rel);
    (made, out)
}

fn alias_start_two(
    disk: &Arc<MemDisk>,
    rom: &DiskRom,
    run: &mut Declares,
    rel: &str,
    also: &str,
) -> (Option<Vec<u8>>, Option<Vec<u8>>, PathBuf) {
    let mut stage = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(rom), None);
    let out = l.rows()[l.row("mooki/alias").unwrap()].content_out.clone().unwrap();
    (served(&layers, disk, rel), served(&layers, disk, also), out)
}

#[test]
fn a_content_alias_serves_the_players_game_file_at_its_path_and_a_missing_one_nowhere() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    const TO: &str = "Model/Hero_Ride.Skeleton.bfres.zs";
    let disk = Arc::new(MemDisk::new());
    alias_mod(&disk, &[(FROM, TO), ("Model/None.bin.zs", "Model/Gone.bin.zs"), ("Made/Upper.ZS", "Made/Lower.zs")]);
    let mut rom = boots_game(&disk);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    rom.game.insert("Made/Upper.ZS".to_owned(), b"upper".to_vec());
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let (made, gone, out) = alias_start_two(&disk, &rom, &mut run, TO, "Model/Gone.bin.zs");
    assert_eq!(made.as_deref(), Some(&b"the game's skeleton"[..]), "the player's own game file, at the alias's path");
    assert_eq!(gone, None, "a game file the game lacks is not served");
    let zs = rom.zs.lock().unwrap();
    assert!(zs.contains(&out.join("romfs").join(TO)), "a .zs is written as a zstd frame");
    assert!(zs.contains(&out.join("romfs/Made/Lower.zs")), "in any case: .ZS is one too");
    assert!(disk.get(out.join("romfs/Model/Gone.bin.zs")).is_none(), "a game file the game lacks is not made");
}

#[test]
fn an_asset_patch_of_an_alias_path_applies_onto_the_players_game_file_it_copies() {
    alias_patch_applies("Made/Copy.bin");
    // (the patch's path spelled in another case is the same RomFS path: the same copy, patched)
    alias_patch_applies("made/COPY.bin");
}

/// An alias to `Made/Copy.bin` and its asset patch at `patch_at` (that path in some case), over two starts.
fn alias_patch_applies(patch_at: &str) {
    use crate::services::served::Served as _;
    const FROM: &str = "Made/Source.bin";
    const TO: &str = "Made/Copy.bin";
    let disk = Arc::new(MemDisk::new());
    alias_mod(&disk, &[(FROM, TO)]);
    let mut rom = boots_game(&disk);
    let game: Vec<u8> = (0..4000u32).flat_map(u32::to_le_bytes).collect();
    rom.game.insert(FROM.to_owned(), game.clone());
    let mut edited = game.clone();
    edited[300..304].copy_from_slice(b"NEW!");
    // (the mod ships only its change of the copy, made against the game's file the alias copies)
    disk.put(
        format!("/p/mods/mooki/alias/romfs/{patch_at}{}", content::binpatch::EXTENSION),
        content::binpatch::make(&game, &edited).unwrap(),
    );
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    // (one start: what the merge serves at TO, and what a content module of a mod below reads there)
    let start = |rom: &DiskRom, run: &mut Declares| {
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
        let layers = content::layers::Layers::new();
        l.publish_layers(&layers, Some(rom), None);
        let view = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &l.layer_sources());
        (served(&layers, &disk, TO), view.file(TO).map(|f| f.to_vec()))
    };
    let (made, seen) = start(&rom, &mut run);
    assert_eq!(made.as_deref(), Some(&edited[..]), "the alias's copy, patched");
    assert_eq!(seen, made, "a reader below sees the file the merge serves");
    // (a game update that changes the file: the patch names the old one, so the copy is served as the game has it)
    let mut updated = game.clone();
    updated[0] ^= 1;
    rom.game.insert(FROM.to_owned(), updated.clone());
    let (made, seen) = start(&rom, &mut run);
    assert_eq!(made.as_deref(), Some(&updated[..]), "not applied onto another version");
    assert_eq!(seen, made, "and the reader sees the copy as it is, as the merge serves it");
}

/// An alias of a file the build rewords for the PC (a text archive) copies the reworded file the player's game serves,
/// so its asset patch is made against that copy: one made against the game's original (what `mod asset extract` gives)
/// is refused by its hash, and the copy served as it is.
#[test]
fn an_alias_of_a_reworded_file_is_patched_against_the_copy_it_makes() {
    use crate::services::served::Served as _;
    const FROM: &str = "Mals/Text.Product.sarc.zs";
    const TO: &str = "Mals/Mine.Product.sarc.zs";
    let original: Vec<u8> = (0..4000u32).flat_map(u32::to_le_bytes).collect();
    let mut reworded = original.clone();
    reworded[8..12].copy_from_slice(b"PC!!");
    let edit = |base: &[u8]| {
        let mut e = base.to_vec();
        e[300..304].copy_from_slice(b"NEW!");
        e
    };
    for (base, applies) in [(&original, false), (&reworded, true)] {
        let disk = Arc::new(MemDisk::new());
        alias_mod(&disk, &[(FROM, TO)]);
        let mut rom = boots_game(&disk);
        rom.game.insert(FROM.to_owned(), original.clone());
        rom.reworded.insert(FROM.to_owned(), reworded.clone());
        let patch = content::binpatch::make(base, &edit(base)).unwrap();
        disk.put(format!("/p/mods/mooki/alias/romfs/{TO}{}", content::binpatch::EXTENSION), patch);
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        let layers = content::layers::Layers::new();
        l.publish_layers(&layers, Some(&rom), None);
        let view = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &l.layer_sources());
        let want = if applies { edit(&reworded) } else { reworded.clone() };
        assert_eq!(served(&layers, &disk, TO), Some(want.clone()), "made against the copy: {applies}");
        assert_eq!(view.file(TO).map(|f| f.to_vec()), Some(want), "the reader sees what the merge serves");
    }
}

/// A new map's placement file served by an alias and changed by an asset patch is a map file to a placement read, the
/// patch applied or not: the alias's copy is served either way.
#[test]
fn a_patched_alias_of_a_placement_file_is_found_as_the_maps() {
    const FROM: &str = "Banc/F1/Old_Dynamic.bcett.byml.zs";
    const TO: &str = "Banc/F1/New_Dynamic.bcett.byml.zs";
    let disk = Arc::new(MemDisk::new());
    alias_mod(&disk, &[(FROM, TO)]);
    let mut rom = boots_game(&disk);
    rom.game.insert(FROM.to_owned(), b"x".to_vec());
    // (a patch made against other bytes: not applied)
    disk.put(format!("/p/mods/mooki/alias/romfs/{TO}{}", content::binpatch::EXTENSION), "not a patch of this file");
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    let view = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &l.layer_sources());
    let files = crate::services::served::map_files(&view, "New").unwrap();
    assert_eq!(files, [("dynamic", TO.to_owned())]);
}

#[test]
fn a_content_alias_is_made_again_when_the_game_file_changes_or_its_write_failed() {
    const FROM: &str = "Made/Source.bin";
    const TO: &str = "Made/Copy.bin";
    let disk = Arc::new(MemDisk::new());
    alias_mod(&disk, &[(FROM, TO)]);
    let mut rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    // (missing, then empty: two keys, the empty file served)
    let (none, out_missing) = alias_start(&disk, &rom, &mut run, TO);
    assert_eq!(none, None);
    rom.game.insert(FROM.to_owned(), Vec::new());
    let (empty, out_empty) = alias_start(&disk, &rom, &mut run, TO);
    assert_ne!(out_missing, out_empty, "a file the game lacks and an empty one are not one key");
    assert_eq!(empty.as_deref(), Some(&b""[..]));
    // (other bytes of the same size: made again)
    rom.game.insert(FROM.to_owned(), b"abc".to_vec());
    let (first, _) = alias_start(&disk, &rom, &mut run, TO);
    rom.game.insert(FROM.to_owned(), b"xyz".to_vec());
    let (second, _) = alias_start(&disk, &rom, &mut run, TO);
    assert_eq!((first.as_deref(), second.as_deref()), (Some(&b"abc"[..]), Some(&b"xyz"[..])));
    // (a write that failed: no plan, so the next start makes it)
    rom.game.insert(FROM.to_owned(), b"new".to_vec());
    *rom.refuse.lock().unwrap() = Some(TO.to_owned());
    let (_, out) = alias_start(&disk, &rom, &mut run, TO);
    assert!(disk.get(out.join("plan.json")).is_none(), "a folder with an alias not made keeps no plan");
    *rom.refuse.lock().unwrap() = None;
    let (again, out2) = alias_start(&disk, &rom, &mut run, TO);
    assert_eq!(out, out2);
    assert_eq!(again.as_deref(), Some(&b"new"[..]), "made at the next start");
    assert!(disk.get(out2.join("plan.json")).is_some());
    // (another run making the same folder holds the file it wrote there: this one's write is refused, the bytes the same;
    // the one kept of it is not there yet)
    disk.remove_file(&out2.join("plan.json"));
    let kept = String::from_utf8(disk.get(out2.join("made.txt")).unwrap()).unwrap();
    assert!(disk.remove_file(&out2.with_file_name("made").join(&kept)), "{kept}");
    *rom.refuse.lock().unwrap() = Some(TO.to_owned());
    assert_eq!(alias_start(&disk, &rom, &mut run, TO), (Some(b"new".to_vec()), out2.clone()));
    assert!(disk.get(out2.join("plan.json")).is_some(), "whole: the other run's file is this one's");
    // (every file of the folder has the writer two runs may share a folder with, its plan too)
    disk.remove_file(&out2.join("plan.json"));
    *rom.refuse.lock().unwrap() = Some("plan.json".to_owned());
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 0, "its plan refused, and none there");
}

#[test]
fn a_kept_plan_is_not_used_once_a_grant_its_declarations_need_is_taken_back() {
    let disk = Arc::new(MemDisk::new());
    disk.put(
        "/p/mods/mooki/alias/mod.toml",
        "id = \"mooki/alias\"\nname = \"a\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nmultiplayer = \
         \"all\"\ncontent = \"content.js\"\npermissions = [\"content.patch\"]\noptionalPermissions = [\"content.add\"]\n",
    );
    disk.put("/p/mods/mooki/alias/content.js", "alias {\"from\": \"Made/A.bin\", \"to\": \"Made/B.bin\"}");
    let grant =
        |g: &str| disk.put("/p/profile.json", format!("{{\"mods\":[{{\"id\":\"mooki/alias\",\"granted\":[{g}]}}]}}"));
    let mut rom = boots_game(&disk);
    rom.game.insert("Made/A.bin".to_owned(), b"a".to_vec());
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let start = |run: &mut Declares| {
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        l.content_stage(&mut stage, run, rom.stage());
    };
    grant("\"content.patch\", \"content.add\"");
    start(&mut run);
    start(&mut run);
    assert_eq!(run.ran.len(), 1, "the kept plan is used while the grants are the same");
    grant("\"content.patch\"");
    start(&mut run);
    assert_eq!(run.ran.len(), 2, "content.add taken back: the module runs again, its alias refused");
}

#[test]
fn a_content_module_reads_the_other_mods_settings_its_reads_names_and_its_plan_follows_them() {
    let disk = Arc::new(MemDisk::new());
    disk.put(
        "/p/mods/mooki/events/mod.toml",
        "id = \"mooki/events\"\nname = \"e\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nmultiplayer = \
         \"all\"\nentry = \"main.js\"\n[[settings]]\nid = \"live\"\ntype = \"toggle\"\nlabel = \"Live\"\ndefault = false\n",
    );
    disk.put("/p/mods/mooki/events/main.js", "");
    disk.put(
        "/p/mods/mooki/snow/mod.toml",
        "id = \"mooki/snow\"\nname = \"s\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nmultiplayer = \
         \"all\"\ncontent = \"content.js\"\npermissions = [\"content.patch\", \"settings.read\"]\nreads = [\"mooki/events:live\"]\n",
    );
    disk.put("/p/mods/mooki/snow/content.js", "setting \"mooki/events:live\"");
    let list = |events: bool| {
        disk.put(
            "/p/profile.json",
            format!(
                "{{\"mods\":[{{\"id\":\"mooki/snow\",\"granted\":[\"content.patch\",\"settings.read\"]}},\
                 {{\"id\":\"mooki/events\",\"on\":{events}}}]}}"
            ),
        );
    };
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut start = |live: &'static str| {
        let mut stage = Services::new(crate::services::ServicesConfig {
            setting_switch: Box::new(move |id, key| (id == "mooki/events" && key == "live").then(|| live.to_owned())),
            ..Services::config_for_tests(Arc::clone(&disk) as Arc<dyn Disk>)
        });
        run.ran.clear();
        let mut l = Loader::new(config(&disk, &[]));
        l.content_stage(&mut stage, &mut run, rom.stage());
        run.ran.clone()
    };
    list(true);
    assert_eq!(start("0"), ["mooki/snow", "setting false"]);
    assert_eq!(start("1"), ["mooki/snow", "setting true"], "the plan made while it was off is not used");
    assert!(start("1").is_empty(), "the kept plan is used while it stays");
    list(false);
    assert_eq!(start("1"), ["mooki/snow", "setting null"], "a mod switched off has no settings to read");
}

#[test]
fn the_plan_is_kept_and_a_start_with_the_same_files_runs_no_module() {
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let start = |run: &mut Declares| {
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
        let out = l.rows()[l.row("mooki/boots").unwrap()].content_out.clone().unwrap();
        (stage.content_resolve(&ModId::new("mooki/boots"), ":boots"), out)
    };
    let (first, out) = start(&mut run);
    let plan = disk.get(out.join("plan.json")).expect("the outputs end with the plan");
    let (again, out2) = start(&mut run);
    assert_eq!(run.ran.len(), 1, "the kept plan is used: the module is not run again");
    assert_eq!(first, again, "a kept plan's names resolve as the module's own");
    assert_eq!(out, out2);
    assert_eq!(disk.get(out2.join("plan.json")), Some(plan));
    // (a changed module runs again)
    disk.put("/p/mods/mooki/boots/content.js", "item {\"id\": \"shoes\", \"from\": \"Item_Boots_Iron\"}");
    start(&mut run);
    assert_eq!(run.ran.len(), 2);
}

/// Longshot or the game updated, the mod the same: the module may declare otherwise there (it asks `has()`, compares
/// the `version`, or a read answers more), so a plan another Longshot or game build made is not used (issue 4444), and
/// the new one takes its place. The Longshot before is one whose `content.item.lateName` is taken away.
#[test]
fn a_kept_plan_is_not_used_by_another_longshot_or_game_build() {
    const FEATURE: &str = "content.item.lateName";
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    content_mod(
        &disk,
        "mooki/boots",
        &format!("if {FEATURE} item {{\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}}"),
        "\"content.add\"",
    );
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    // (whether the module's item is declared after a start of the Longshot `longshot`, without the features `lacks`, on
    // the game build `build`)
    let start = |run: &mut Declares, longshot: &str, build: &str, lacks: &[&str]| {
        host_sys::fake::set_build(longshot, build);
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        stage.set_removed_features(lacks.iter().map(|f| (*f).to_owned()).collect());
        let mut l = Loader::new(config(&disk, &[]));
        assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
        stage.content_resolve(&ModId::new("mooki/boots"), ":boots").is_some()
    };
    let (old, new) = ("v1.0.0 (source aaaa)", "v1.1.0 (source bbbb)");
    assert!(!start(&mut run, old, "b1", &[FEATURE]), "has() is false: nothing declared");
    assert!(!start(&mut run, old, "b1", &[FEATURE]));
    assert_eq!(run.ran.len(), 1, "the same Longshot: the kept plan is used");
    assert!(start(&mut run, new, "b1", &[]), "updated, the feature there: the module runs again, its item declared");
    assert_eq!(run.ran.len(), 2);
    assert!(start(&mut run, new, "b1", &[]));
    assert_eq!(run.ran.len(), 2, "and its plan is kept from then on");
    start(&mut run, new, "b2", &[]);
    assert_eq!(run.ran.len(), 3, "another game build: the module runs again");
    start(&mut run, "v1.1.0 (source cccc)", "b2", &[]);
    assert_eq!(run.ran.len(), 4, "the release's name the same, its source another: the module runs again");
    assert!(!start(&mut run, old, "b1", &[FEATURE]), "back on the Longshot before: never the plan of the one after");
    assert_eq!(run.ran.len(), 5);
    let plans = disk.list(Path::new("/g/modcache/content/plans")).unwrap();
    assert_eq!(plans.len(), 1, "an update leaves no old plan behind");
    host_sys::fake::reset();
}

/// A module that ran on the Longshot before and fails on this one: its content is not added, its old plan is not used
/// in silence, and the player is told: in its row, and in the count of the start's notice.
#[test]
fn a_module_that_fails_on_another_longshot_is_told_to_the_player() {
    const FEATURE: &str = "content.item.lateName";
    host_sys::fake::reset();
    let main = MainThread::for_tests();
    let disk = Arc::new(MemDisk::new());
    content_mod(
        &disk,
        "mooki/boots",
        &format!("if {FEATURE} throw it broke\nitem {{\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}}"),
        "\"content.add\"",
    );
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    // (after a start of the Longshot `longshot`, the entry of the mod `fail` throwing: whether the module's item is
    // there, what its row says, whether the list says Not loaded, and the notice's count)
    let start = |run: &mut Declares, longshot: &str, lacks: &[&str], fail: Option<&str>| {
        host_sys::fake::set_build(longshot, "b1");
        let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        services.set_removed_features(lacks.iter().map(|f| (*f).to_owned()).collect());
        let mut l = Loader::new(config(&disk, &[]));
        l.content_stage(&mut services, run, rom.stage());
        let there = services.content_resolve(&ModId::new("mooki/boots"), ":boots").is_some();
        l.start(&main, &mut services);
        let mut s = Scripts { fail: fail.map(str::to_owned), ..Scripts::default() };
        for _ in 0..3 {
            l.frame(&main, &mut services, &mut s);
        }
        let snap = l.tab().snapshot(false);
        let row = snap.rows.iter().find(|r| r.id == "mooki/boots").unwrap();
        let not_loaded = row.page.as_ref().unwrap().status == tab::PageStatus::NotLoaded;
        (there, row.note.clone(), not_loaded, snap.startup_failed)
    };
    let (there, note, not_loaded, failed) = start(&mut run, "v1.0.0", &[FEATURE], None);
    assert!(there && !not_loaded && !note.contains("not added"), "{note}");
    assert_eq!(failed, Some(0));
    let (there, note, not_loaded, failed) = start(&mut run, "v1.1.0", &[], None);
    assert!(!there, "the plan of the Longshot before is not used");
    assert!(not_loaded, "the list says so where the notice sends the player");
    assert!(
        note.contains("not added") && note.contains("it broke") && note.contains("tell the mod's author"),
        "{note}"
    );
    assert_eq!(failed, Some(1), "counted in the notice as play begins");
    // (with an entry script: one that runs, then one that throws too)
    let toml = disk.text("/p/mods/mooki/boots/mod.toml").unwrap();
    disk.put("/p/mods/mooki/boots/mod.toml", format!("entry = \"main.js\"\n{toml}"));
    disk.put("/p/mods/mooki/boots/main.js", "");
    let (_, note, not_loaded, failed) = start(&mut run, "v1.1.0", &[], None);
    assert!(note.starts_with("Running.") && note.contains("it broke") && not_loaded, "{note}");
    assert_eq!(failed, Some(1));
    let (_, note, _, failed) = start(&mut run, "v1.1.0", &[], Some("mooki/boots"));
    assert!(note.contains("Did not start") && note.contains("it broke"), "both reasons: {note}");
    assert_eq!(failed, Some(1), "counted once");
    host_sys::fake::reset();
}

/// A content module's error of any length, its entry's before it too: the player still reads that it failed and whom to
/// tell, in the bytes the Mods tab's page and its help may hold (a Text over its cap throws in the tab itself).
#[test]
fn a_content_modules_long_error_is_cut_in_the_mods_tab() {
    let main = MainThread::for_tests();
    let disk = Arc::new(MemDisk::new());
    // (two bytes a character: 400 less the three of the "…" falls inside one)
    let long = "é".repeat(3000);
    content_mod(&disk, "a/fails", &format!("throw {long}"), "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/fails\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let check = |starts: &str| {
        let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
        let mut l = Loader::new(config(&disk, &[]));
        assert_eq!(l.content_stage(&mut services, &mut run, rom.stage()), 0);
        l.start(&main, &mut services);
        let mut s = Scripts { fail: Some("a/fails".into()), fail_why: Some(long.clone()), ..Scripts::default() };
        for _ in 0..3 {
            l.frame(&main, &mut services, &mut s);
        }
        let row = tab::row_of(&l, l.row("a/fails").unwrap(), Some(&services));
        for text in [&row.page.as_ref().unwrap().state, &row.note] {
            assert!(text.len() < game_ui::caps::HELP_BYTES, "{starts} {} bytes", text.len());
            assert!(text.starts_with(starts) && text.contains("module failed (éé"), "{text}");
            assert!(text.ends_with("Please tell the mod's author."), "{text}");
        }
    };
    check("On.");
    let toml = disk.text("/p/mods/a/fails/mod.toml").unwrap();
    disk.put("/p/mods/a/fails/mod.toml", format!("entry = \"main.js\"\n{toml}"));
    disk.put("/p/mods/a/fails/main.js", "");
    check("Did not start: éé");
}

/// content's notes: a copy of a character whose Animation component lists no files has no way of standing; the note
/// is written beside the outputs as they are made, and a start that finds them made keeps it.
#[test]
fn a_contents_notes_are_written_as_it_is_made_and_kept_with_it() {
    use content::byml::{Dict, Document, Node};
    const WALKER: &str = "Npc_Walker";
    let byml = |root: Node| Document { big_endian: false, version: 7, root: Some(root) }.write().unwrap();
    let anim = format!("Component/Animation/{WALKER}.engine__component__AnimationParam.bgyml");
    let schedule = format!("Component/AISchedule/{WALKER}.bgyml");
    let mut comps = Dict::new();
    comps.insert("AnimationRef", Node::string(&format!("?{anim}")));
    comps.insert("AIScheduleRef", Node::string(&format!("?{schedule}")));
    let mut param = Dict::new();
    param.insert("Components", Node::Dict(comps));
    let mut list = Dict::new();
    list.insert("AnimationResources", Node::Array(Vec::new()));
    let mut day = Dict::new();
    day.insert("ActionSchedule", Node::Array(Vec::new()));
    let mut days = Dict::new();
    days.insert("DefaultSchedule", Node::Dict(day));
    let pack = content::sarc::build(&[
        (&format!("Actor/{WALKER}.engine__actor__ActorParam.bgyml"), &byml(Node::Dict(param))),
        (&anim, &byml(Node::Dict(list))),
        (&schedule, &byml(Node::Dict(days))),
    ])
    .unwrap();
    let disk = Arc::new(MemDisk::new());
    content_mod(
        &disk,
        "mooki/walker",
        &format!("actor {{\"id\": \"Copy\", \"from\": \"{WALKER}\"}}"),
        "\"content.add\"",
    );
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/walker\",\"granted\":[\"content.add\"]}]}");
    let mut game = std::collections::BTreeMap::new();
    game.insert(ACTOR_INFO.to_owned(), table(&[WALKER]));
    game.insert(format!("Pack/Actor/{WALKER}.pack.zs"), pack);
    let rom = DiskRom { disk: Arc::clone(&disk), game, ..Default::default() };
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let start = |run: &mut Declares| {
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
        l.rows()[l.row("mooki/walker").unwrap()].content_out.clone().unwrap()
    };
    let out = start(&mut run);
    let notes = disk.get(out.join("notes.txt")).expect("the notes beside the outputs");
    let notes = String::from_utf8(notes).unwrap();
    assert!(notes.contains("_Copy has no way of standing (its animations have no Def_Wait or Wait clip)"), "{notes}");
    assert!(disk.get(out.join("plan.json")).is_some());
    // (the next start finds them made: the module is not run, and the notes are kept)
    assert_eq!(start(&mut run), out);
    assert_eq!(run.ran.len(), 1);
    assert_eq!(disk.get(out.join("notes.txt")), Some(notes.into_bytes()));
}

#[test]
fn a_content_module_that_fails_or_lacks_its_grant_adds_nothing() {
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "a/fails", "throw it broke", "\"content.add\"");
    content_mod(&disk, "a/ungranted", "item {\"id\": \"x\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"a/fails\",\"granted\":[\"content.add\"]},{\"id\":\"a/ungranted\"}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 0);
    assert_eq!(run.ran, ["a/fails"], "a module whose permissions are not granted is not run");
    assert!(!stage.content_staged(), "nothing of a failed module is kept");
    assert!(l.rows().iter().all(|r| r.content_out.is_none()));
    assert!(l.rows()[l.row("a/fails").unwrap()].content_note.contains("it broke"), "the Mods tab says why");
}

#[test]
fn a_mods_patches_folder_rebalances_a_served_file() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "tougher");
    disk.put(
        "/p/mods/tougher/patches/octorok.json",
        "{\"target\": \"RSDB/ActorInfo.Product.100.rstbl.byml.zs\", \"rows\": [{\"op\": \"set\", \"key\": \"Enemy_Octorok\", \"path\": \"Size\", \"value\": 3}]}",
    );
    let rom = boots_game(&disk);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let rows = served(&layers, &disk, ACTOR_INFO).expect("the table is served patched");
    let doc = content::byml::Document::read(&rows).unwrap();
    let octorok = doc.root.as_ref().unwrap().child(0).unwrap();
    assert_eq!(octorok.get("Size"), Some(&content::byml::Node::Int(3)));
    // (without the game's files, nothing is applied)
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, None, None);
    assert_eq!(served(&layers, &disk, ACTOR_INFO), None);
}

// ---- the content module's ordered reads (super::view)

/// A typed patch of the actor table: `row`'s Size set to `size`.
fn size_patch(row: &str, size: i64) -> String {
    format!(
        "{{\"target\": \"{ACTOR_INFO}\", \"rows\": [{{\"op\": \"set\", \"key\": \"{row}\", \"path\": \"Size\", \"value\": {size}}}]}}"
    )
}

/// A row's Size in a served actor table.
fn size_in(table: &[u8], row: &str) -> Option<i64> {
    let doc = content::byml::Document::read(table).unwrap();
    let root = doc.root.as_ref()?;
    let r = (0..)
        .map_while(|i| root.child(i))
        .find(|r| r.get("__RowId").and_then(content::byml::Node::text) == Some(row))?;
    match r.get("Size")? {
        content::byml::Node::Int(n) => Some(i64::from(*n)),
        _ => None,
    }
}

/// Three mods in the list: `local/above` (a patch of the Octorok's Size, 5), `me/reader` (a content module that reads
/// the Octorok's row at the call, sets the Boots' Size to it, and sets the Octorok's to 7 itself) and `local/below`
/// (the Octorok's Size, 9).
fn ordered_mods(disk: &MemDisk) {
    files_mod(disk, "above");
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 5));
    content_mod(
        disk,
        "me/reader",
        &format!(
            "copy {{\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}}\npatch {}",
            size_patch("Enemy_Octorok", 7)
        ),
        "\"content.read\", \"content.patch\"",
    );
    files_mod(disk, "below");
    disk.put("/p/mods/below/patches/size.json", size_patch("Enemy_Octorok", 9));
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"me/reader\",\"granted\":[\"content.read\",\
         \"content.patch\"]},{\"id\":\"local/below\",\"on\":true}]}",
    );
}

/// One start: the stage run, the layers published; the served actor table.
fn ordered_start(disk: &Arc<MemDisk>, rom: &DiskRom, run: &mut Declares) -> Vec<u8> {
    let mut stage = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(rom), None);
    served(&layers, disk, ACTOR_INFO).expect("the table is served patched")
}

/// The reads of `run` so far (`copy`'s `read <size>`).
fn reads_of(run: &Declares) -> Vec<&str> {
    run.ran.iter().filter_map(|r| r.strip_prefix("read ")).collect()
}

/// A content module's sync read sees the game with the changes of the mods above it in the list, never its own nor
/// a later mod's; what it declares from the read is then merged as any patch is (the mod below still wins).
#[test]
fn a_content_modules_sync_read_sees_the_mods_above_it_only() {
    let disk = Arc::new(MemDisk::new());
    ordered_mods(&disk);
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let table = ordered_start(&disk, &rom, &mut run);
    assert_eq!(reads_of(&run), ["5"], "the mod above's 5: not its own 7, not the 9 of the mod below");
    assert_eq!(size_in(&table, "Item_Boots_Iron"), Some(5), "its patch made of the read");
    assert_eq!(size_in(&table, "Enemy_Octorok"), Some(9), "the merge: the mod below wins");
    // (its module run again, its own outputs now in its layer: still not read)
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 6));
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(reads_of(&run), ["5", "6"], "its own earlier 7 is not in what it reads");
}

/// A patch above that starts with a UTF-8 byte order mark is one the merge applies, so a reader below sees it too
/// (indexed by its target as the patch itself is read), and a change of it runs the reader again.
#[test]
fn a_patch_above_with_a_byte_order_mark_is_in_what_a_reader_sees() {
    let disk = Arc::new(MemDisk::new());
    ordered_mods(&disk);
    let bom = |n: i64| format!("\u{feff}{}", size_patch("Enemy_Octorok", n));
    disk.put("/p/mods/above/patches/size.json", bom(5));
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let table = ordered_start(&disk, &rom, &mut run);
    assert_eq!(reads_of(&run), ["5"], "the mod above's patch, after its byte order mark");
    assert_eq!(size_in(&table, "Item_Boots_Iron"), Some(5));
    disk.put("/p/mods/above/patches/size.json", bom(6));
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(reads_of(&run), ["5", "6"], "a change of it runs the reader again");
}

/// The plan of a module that read keeps what it read: a start where nothing it read changed runs no module, nor one
/// where a mod above or below changed a file it did not read; a mod above that changed a file it read runs it again,
/// and so does a change of the game's file. A mod below never does.
#[test]
fn a_plan_that_read_is_kept_until_a_file_it_read_reads_otherwise() {
    let disk = Arc::new(MemDisk::new());
    ordered_mods(&disk);
    let mut rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let runs = |run: &Declares| run.ran.iter().filter(|r| *r == "me/reader").count();
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 1);
    let plan = disk
        .list(Path::new("/g/modcache/content/plans"))
        .unwrap()
        .into_iter()
        .find_map(|e| e.name)
        .and_then(|n| disk.text(Path::new("/g/modcache/content/plans").join(n)))
        .expect("the plan");
    assert!(plan.contains("\"reads\"") && plan.contains(ACTOR_INFO), "the plan names what it read: {plan}");
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 1, "nothing changed: the plan is taken");
    // (a patch above of another file, a patch below of this one: nothing it read reads otherwise)
    disk.put("/p/mods/above/patches/other.json", "{\"target\": \"Other/File.byml\", \"ops\": []}");
    disk.put("/p/mods/below/patches/size.json", size_patch("Enemy_Octorok", 10));
    let made = ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 1, "an unrelated file above, and the mod below: the plan is taken");
    assert_eq!(size_in(&made, "Item_Boots_Iron"), Some(5));
    // (the mod above changes the file it read: run again, its patch made of the new value)
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 3));
    let made = ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 2);
    assert_eq!(size_in(&made, "Item_Boots_Iron"), Some(3));
    // (a whole copy above of the file, then the game's own file of another size: each runs it again)
    disk.put(format!("/p/mods/above/romfs/{ACTOR_INFO}"), table(&["Enemy_Octorok", "Item_Boots_Iron", "Extra"]));
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 3);
    disk.remove_file(Path::new(&format!("/p/mods/above/romfs/{ACTOR_INFO}")));
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 4, "the copy gone");
    rom.game.insert(ACTOR_INFO.to_owned(), table(&["Enemy_Octorok", "Item_Boots_Iron", "Enemy_Keese"]));
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 5, "the game's file changed");
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 5);
}

/// The view of a file with every layer over it is the file the merge serves for the same layers: a whole copy lower
/// in the list over the patches above it, then its own and later patches in their order.
#[test]
fn the_view_of_every_layer_is_the_merged_file() {
    use crate::services::served::Served as _;
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "c");
    disk.put("/p/mods/c/patches/size.json", size_patch("Enemy_Octorok", 2));
    files_mod(&disk, "a");
    disk.put(format!("/p/mods/a/romfs/{ACTOR_INFO}"), table(&["Enemy_Octorok", "Enemy_Keese", "Item_Boots_Iron"]));
    disk.put("/p/mods/a/patches/size.json", size_patch("Enemy_Octorok", 4));
    files_mod(&disk, "b");
    disk.put("/p/mods/b/patches/a.json", size_patch("Enemy_Keese", 6));
    disk.put("/p/mods/b/patches/b.json", size_patch("Enemy_Octorok", 8));
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/c\",\"on\":true},{\"id\":\"local/a\",\"on\":true},{\"id\":\"local/b\",\"on\":true}]}",
    );
    let rom = boots_game(&disk);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let merged = served(&layers, &disk, ACTOR_INFO).expect("the merged table");
    let sources = l.layer_sources();
    let view = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources);
    let seen = view.file(ACTOR_INFO).expect("the view's table");
    assert_eq!(*seen, merged, "the view is the merged file");
    assert_eq!((size_in(&seen, "Enemy_Octorok"), size_in(&seen, "Enemy_Keese")), (Some(8), Some(6)));
    // (the view over the first two layers: a's copy and patch, c's patch taken by a's copy)
    let view = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources[..2]);
    let seen = view.file(ACTOR_INFO).unwrap();
    assert_eq!((size_in(&seen, "Enemy_Octorok"), size_in(&seen, "Enemy_Keese")), (Some(4), Some(1)));
}

/// The plan's key holds the `content.read` grant: an optional one granted after a start runs the module again (the plan
/// it made without reads is not kept), and taking it back never takes the plan made with it.
#[test]
fn a_kept_plan_is_not_used_once_content_read_is_granted_or_taken_back() {
    let disk = Arc::new(MemDisk::new());
    disk.put(
        "/p/mods/me/reader/mod.toml",
        "id = \"me/reader\"\nname = \"r\"\nversion = \"1.0.0\"\napi = \"0.3\"\nruntime = \"js\"\nmultiplayer = \
         \"all\"\ncontent = \"content.js\"\npermissions = [\"content.patch\"]\noptionalPermissions = [\"content.read\"]\n",
    );
    disk.put("/p/mods/me/reader/content.js", format!("patch {}", size_patch("Enemy_Octorok", 3)));
    let grant =
        |g: &str| disk.put("/p/profile.json", format!("{{\"mods\":[{{\"id\":\"me/reader\",\"granted\":[{g}]}}]}}"));
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let start = |run: &mut Declares| {
        let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        assert_eq!(l.content_stage(&mut stage, run, rom.stage()), 1);
    };
    grant("\"content.patch\"");
    start(&mut run);
    start(&mut run);
    assert_eq!(run.ran.len(), 1, "the kept plan is used while the grants are the same");
    grant("\"content.patch\", \"content.read\"");
    start(&mut run);
    assert_eq!(run.ran.len(), 2, "content.read granted: the module runs again, with its reads");
    start(&mut run);
    assert_eq!(run.ran.len(), 2);
    // (taken back: the key is the first plan's again, made without reads, never the one made with them)
    grant("\"content.patch\"");
    start(&mut run);
    assert_eq!(run.ran.len(), 2, "content.read taken back: the plan made without it is taken");
    disk.put("/p/mods/me/reader/content.js", format!("patch {}", size_patch("Enemy_Octorok", 4)));
    start(&mut run);
    grant("\"content.patch\", \"content.read\"");
    start(&mut run);
    assert_eq!(run.ran.len(), 4, "a plan made without content.read is not taken once it is granted");
}

/// A map looked for in every `Banc/` folder notes each folder's listing once, not each file it looked for: a module
/// that reads many maps keeps a read set far under `content::plan::READS`. A map file put in a folder later still
/// reads otherwise.
#[test]
fn a_read_through_many_maps_notes_each_folder_once() {
    let disk = Arc::new(MemDisk::new());
    let mut rom = DiskRom { disk: Arc::clone(&disk), ..Default::default() };
    for f in 0..120 {
        rom.game.insert(format!("Banc/F{f}/F{f}.bin"), b"x".to_vec());
    }
    let view = |rom: &DiskRom| super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &[]);
    let first = view(&rom);
    // (100 maps with no placement file: each looked for in all 120 folders, twice, 24000 files)
    for m in 0..100 {
        let read = crate::services::served::placements(&first, &format!("M{m}"), None, None, false);
        assert!(read.unwrap().is_none());
    }
    let reads = first.take_reads();
    assert_eq!(reads.len(), 121, "each folder's listing and Banc/'s");
    assert_eq!(view(&rom).changed(&reads), None, "nothing changed");
    rom.game.insert("Banc/F7/M3_Static.bcett.byml.zs".to_owned(), b"x".to_vec());
    assert_eq!(view(&rom).changed(&reads), Some("Banc/F7/"), "a map file put in later: its folder reads otherwise");
}

/// The view's tables are the game's and those the layers above add: a newer version of a table a mod above ships is
/// the one read, as the game's reader reads it, and the listing is noted.
#[test]
fn the_view_reads_a_newer_table_a_mod_above_ships() {
    use crate::services::host::{ReadJob, StageReader as _};
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    disk.put("/p/mods/a/romfs/RSDB/ActorInfo.Product.110.rstbl.byml.zs", table(&["Enemy_Octorok", "Enemy_Keese"]));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/a\",\"on\":true}]}");
    let rom = boots_game(&disk);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let sources = l.layer_sources();
    let keese = ReadJob::Row { table: "ActorInfo".to_owned(), key: "Enemy_Keese".to_owned() };
    let game = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &[]);
    assert_eq!(game.read(&keese).unwrap(), None, "the game's own version has no such row");
    let above = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources);
    assert!(above.read(&keese).unwrap().is_some(), "the mod above's version 110 is read");
    let reads = above.take_reads();
    assert!(reads.iter().any(|r| r.target == "RSDB/"), "the tables' listing is noted");
    assert!(reads.iter().any(|r| r.target.ends_with("Product.110.rstbl.byml.zs")));
}

/// A table only a mod above adds is read by name, as the game's reader reads it (`longshot-game::reader`'s
/// `a_table_a_mods_layer_adds_is_read`, the same table): both find the tables by `served::table_files`.
#[test]
fn a_table_a_mod_above_adds_is_read_by_both_readers() {
    use crate::services::host::{ReadJob, StageReader as _};
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    disk.put("/p/mods/a/romfs/RSDB/ModTable.Product.100.rstbl.byml.zs", table(&["Mod_Row"]));
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/a\",\"on\":true}]}");
    let rom = boots_game(&disk);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let sources = l.layer_sources();
    let job = ReadJob::Row { table: "ModTable".to_owned(), key: "Mod_Row".to_owned() };
    let game = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &[]);
    assert_eq!(game.read(&job).unwrap_err().0, crate::error::ErrorClass::UnknownName, "the game has no such table");
    let above = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources);
    assert!(above.read(&job).unwrap().is_some(), "the mod above's new table is read");
}

/// A file a mod above makes from another (a patch's `from`) is read, found and listed by the view as the merge serves
/// it, in either order of the mods that patch the two; and what it is made from is in what was read (#4528 review 8819).
#[test]
fn a_file_a_mod_above_makes_from_another_is_read_and_listed() {
    use crate::services::host::{ReadJob, StageReader as _};
    use crate::services::served::Served as _;
    const NEW: &str = "RSDB/ActorInfo.Product.990.rstbl.byml.zs";
    const COPY: &str = "RSDB/New/Copy.rstbl.byml.zs";
    let new = |target: &str, from: &str, size: i64| {
        let target = format!("\"target\": \"{target}\", \"from\": \"{from}\"");
        size_patch("Enemy_Octorok", size).replace(&format!("\"target\": \"{ACTOR_INFO}\""), &target)
    };
    for (makes, patches) in [("a", "b"), ("b", "a")] {
        let disk = Arc::new(MemDisk::new());
        for m in ["a", "b"] {
            files_mod(&disk, m);
        }
        disk.put(format!("/p/mods/{makes}/patches/new.json"), new(NEW, ACTOR_INFO, 7));
        disk.put(format!("/p/mods/{makes}/patches/copy.json"), new(COPY, NEW, 8));
        // (none of its ops applies; one made from itself: neither is a file)
        disk.put(
            format!("/p/mods/{makes}/patches/no.json"),
            new("RSDB/No.byml.zs", ACTOR_INFO, 1).replace("Octorok", "No"),
        );
        disk.put(format!("/p/mods/{makes}/patches/loop.json"), new("RSDB/L1.byml.zs", "RSDB/L2.byml.zs", 1));
        disk.put(format!("/p/mods/{makes}/patches/loop2.json"), new("RSDB/L2.byml.zs", "RSDB/L1.byml.zs", 1));
        let source = format!("/p/mods/{patches}/patches/source.json");
        disk.put(&source, size_patch("Item_Boots_Iron", 6));
        disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/a\",\"on\":true},{\"id\":\"local/b\",\"on\":true}]}");
        let rom = boots_game(&disk);
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        let layers = content::layers::Layers::new();
        l.publish_layers(&layers, Some(&rom), None);
        let sources = l.layer_sources();
        let view = || super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources);
        let first = view();
        for (path, octorok) in [(NEW, 7), (COPY, 8)] {
            assert!(first.exists(path), "{path} is there");
            let seen = first.file(path).unwrap_or_else(|| panic!("{path} is read"));
            assert_eq!(
                *seen,
                served(&layers, &disk, path).expect("the merge makes it"),
                "{path}: as the merge serves it"
            );
            assert_eq!((size_in(&seen, "Enemy_Octorok"), size_in(&seen, "Item_Boots_Iron")), (Some(octorok), Some(6)));
        }
        let mut added: Vec<(String, bool)> = first.folder("RSDB").unwrap();
        added.retain(|(n, _)| !rom.game.contains_key(&format!("RSDB/{n}")));
        added.sort();
        let mut merged: Vec<_> = layers.dir_extras("RSDB", None).into_iter().map(|e| (e.name, e.is_dir)).collect();
        merged.sort();
        assert_eq!(added, [("ActorInfo.Product.990.rstbl.byml.zs".to_owned(), false), ("New".to_owned(), true)]);
        assert_eq!(added, merged, "the folder's listing agrees with the merge's");
        assert!(!first.exists("RSDB/No.byml.zs") && !first.exists("RSDB/L1.byml.zs"));
        // (the newest table is the one read by name)
        let boots = ReadJob::Row { table: "ActorInfo".to_owned(), key: "Item_Boots_Iron".to_owned() };
        assert!(first.read(&boots).unwrap().is_some());
        let reads = first.take_reads();
        assert_eq!(view().changed(&reads), None);
        disk.put(&source, size_patch("Item_Boots_Iron", 5));
        assert!(view().changed(&reads).is_some(), "a patch of what it is made from: read otherwise");
    }
}

/// Files made one from another, up to the most the merge follows and one past it: the view makes those the merge makes,
/// in whatever order they are read or listed. (The view kept the files made last, and made the one past the end from the
/// one before it once that had been read.)
#[test]
fn a_chain_of_new_files_ends_where_the_merges_does_whatever_was_read_before() {
    use crate::services::served::Served as _;
    let most = content::patch::FROM_MAX;
    let link = |n: usize| if n == 0 { ACTOR_INFO.to_owned() } else { format!("RSDB/New/Link{n:02}.rstbl.byml.zs") };
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    for n in 1..=most + 1 {
        let target = format!("\"target\": \"{}\", \"from\": \"{}\"", link(n), link(n - 1));
        let size = i64::try_from(n).unwrap();
        let text = size_patch("Enemy_Octorok", size).replace(&format!("\"target\": \"{ACTOR_INFO}\""), &target);
        disk.put(format!("/p/mods/a/patches/{n:02}.json"), text);
    }
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/a\",\"on\":true}]}");
    let rom = boots_game(&disk);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let sources = l.layer_sources();
    let (last, past) = (link(most), link(most + 1));
    let merged = served(&layers, &disk, &last).expect("the merge makes the last");
    assert!(served(&layers, &disk, &past).is_none(), "and not the one past it");
    for order in [[&last, &past], [&past, &last]] {
        for listed_first in [false, true] {
            let view = super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources);
            let list = || view.folder("RSDB/New").map_or(0, |l| l.len());
            if listed_first {
                assert_eq!(list(), most);
            }
            for rel in order {
                let want = (*rel == last).then_some(&merged);
                assert_eq!(view.file(rel).as_deref(), want, "{rel}, read in the order {order:?}");
                assert_eq!(view.exists(rel), want.is_some(), "{rel}");
            }
            assert_eq!(list(), most, "the folder lists what the merge makes");
        }
    }
}

/// A kept plan is not taken on another game build, though every file it read keeps its size: a game update reads
/// otherwise with no game file read.
#[test]
fn a_game_update_that_keeps_the_files_sizes_runs_the_reader_again() {
    let disk = Arc::new(MemDisk::new());
    ordered_mods(&disk);
    let mut rom = boots_game(&disk);
    rom.build = "0123abcd".to_owned();
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let runs = |run: &Declares| run.ran.iter().filter(|r| *r == "me/reader").count();
    ordered_start(&disk, &rom, &mut run);
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 1, "the same game: the plan is taken");
    rom.build = "4567cdef".to_owned();
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 2, "another build of the game: its module runs again");
    ordered_start(&disk, &rom, &mut run);
    assert_eq!(runs(&run), 2);
}

/// A map is found where the merge serves it: an asset patch of it in an earlier `Banc/` folder whose game file is not
/// there serves nothing (the merge passes over it), so the map's file in a later folder is the one read. The patch is
/// in what was read: changed, it reads otherwise.
#[test]
fn an_asset_patch_that_serves_nothing_does_not_hide_a_map() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    let patch = "/p/mods/a/romfs/Banc/F1/M_Dynamic.bcett.byml.zs.lspatch";
    disk.put(patch, "not a patch of this game");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"local/a\",\"on\":true}]}");
    let mut rom = DiskRom { disk: Arc::clone(&disk), ..Default::default() };
    rom.game.insert("Banc/F1/Other.bin".to_owned(), b"x".to_vec());
    rom.game.insert("Banc/F2/M_Dynamic.bcett.byml.zs".to_owned(), b"x".to_vec());
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let sources = l.layer_sources();
    let view = |rom: &DiskRom| super::view::StageView::new(rom.stage(), Arc::clone(&disk) as Arc<dyn Disk>, &sources);
    let first = view(&rom);
    let files = crate::services::served::map_files(&first, "M").unwrap();
    assert_eq!(files, [("dynamic", "Banc/F2/M_Dynamic.bcett.byml.zs".to_owned())], "the later folder's, as merged");
    let reads = first.take_reads();
    assert!(reads.iter().any(|r| r.target == "Banc/F1/M_Dynamic.bcett.byml.zs"), "the patch's path is read");
    assert_eq!(view(&rom).changed(&reads), None);
    disk.put(patch, "another patch, of another size");
    assert_eq!(view(&rom).changed(&reads), Some("Banc/F1/M_Dynamic.bcett.byml.zs"), "the patch changed");
}

/// The modules of one staging pass share the patch folders read: two readers below a mod read its patch once.
#[test]
fn a_staging_pass_reads_each_patch_file_once() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 5));
    let perms = "\"content.read\", \"content.patch\"";
    content_mod(&disk, "me/b", "copy {\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}", perms);
    content_mod(&disk, "me/c", "copy {\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}", perms);
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"me/b\",\"granted\":[\"content.read\",\
         \"content.patch\"]},{\"id\":\"me/c\",\"granted\":[\"content.read\",\"content.patch\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 2);
    assert_eq!(reads_of(&run), ["5", "5"]);
    let above = Path::new("/p/mods/above/patches/size.json");
    let n = rom.host_reads.lock().unwrap().iter().filter(|p| p.as_path() == above).count();
    assert_eq!(n, 1, "read once for both modules");
}

/// A pass indexes each patch folder by its patches' targets, read alone: a module's read parses only the patches of
/// the file it reads, and a kept plan's check (which hashes their texts) parses none.
#[test]
fn a_staging_pass_parses_only_the_patches_a_read_needs() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 5));
    for n in 0..3 {
        disk.put(
            format!("/p/mods/above/patches/other{n}.json"),
            format!(
                "{{\"target\": \"UI/other{n}.bgyml\", \"ops\": [{{\"op\": \"set\", \"path\": \"A\", \"value\": 1}}]}}"
            ),
        );
    }
    let perms = "\"content.read\", \"content.patch\"";
    content_mod(&disk, "me/b", "copy {\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}", perms);
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"me/b\",\"granted\":[\"content.read\",\
         \"content.patch\"]}]}",
    );
    let rom = boots_game(&disk);
    let parsed = || super::view::PARSED.with(std::cell::Cell::get);
    let stage = |run: &mut Declares| {
        let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(&disk, &[]));
        l.scan();
        let before = parsed();
        assert_eq!(l.content_stage(&mut services, run, rom.stage()), 1);
        parsed() - before
    };
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    assert_eq!(stage(&mut run), 1, "the actor table's patch alone");
    assert_eq!(reads_of(&run), ["5"]);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    assert_eq!(stage(&mut run), 0, "the kept plan's check parses no patch");
    assert!(run.ran.is_empty(), "its plan was kept");
}

// ---- hot reload's rebuild of the layers

/// The game's parts a rebuild needs, over the test's disk and layers.
struct TestLayers {
    layers: &'static content::layers::Layers,
    rom: DiskRom,
}

impl super::LayersHost for TestLayers {
    fn layers(&self) -> &content::layers::Layers {
        self.layers
    }
    fn rom(&self) -> &dyn content::merge::Rom {
        &self.rom
    }
    fn stage_rom(&self) -> Arc<dyn content::merge::Rom> {
        self.rom.stage()
    }
    fn sizes(&self) -> Option<&dyn content::restbl::SizeHost> {
        None
    }
    fn stage(&self, loader: &mut Loader, id: &str) -> bool {
        let mut stage = Services::for_tests(Arc::clone(&self.rom.disk) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&self.rom.disk), ran: Vec::new() };
        loader.content_stage_one(&mut stage, &mut run, self.rom.stage(), id)
    }
}

#[test]
fn a_changed_folder_rebuilds_the_layers_while_the_game_runs() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/x.bin", "one");
    disk.put("/p/mods/a/romfs/UI/kept.bin", "same");
    disk.put("/p/mods/b/romfs/UI/other.bin", "b");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let rom = DiskRom { disk: Arc::clone(&disk), ..Default::default() };
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom }));
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"one"[..]));
    // (the game opened it: a change of it is noted)
    let _ = LAYERS.resolve("UI/x.bin");
    disk.put("/p/mods/a/romfs/UI/x.bin", "three");
    disk.put("/p/mods/a/romfs/UI/new.bin", "added");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), Some(2), "the changed file and the new one");
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"three"[..]), "served anew from its next load");
    assert_eq!(served(&LAYERS, &disk, "UI/new.bin").as_deref(), Some(&b"added"[..]));
    assert!(crate::services::restart_note::RESTART_NOTE.due(), "said");
    // (the Mods tab moved a mod since the start: the change waits for the next start)
    l.tab().edit(Edit::Move { id: "local/b".into(), up: true });
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    disk.put("/p/mods/a/romfs/UI/gone.bin", "x");
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), None);
    assert!(served(&LAYERS, &disk, "UI/gone.bin").is_none(), "the start's layers stay as they were");
    assert!(served(&LAYERS, &disk, "UI/x.bin").is_some());
}

/// A file the game opened before a map load, changed after it: noted as one that may need a restart, and nothing asks
/// the game for a map change to show it (dev mode's reload did, which could start a story event: Longshot #3148).
#[test]
fn a_file_changed_after_a_map_load_is_noted_and_takes_no_one_to_a_map() {
    use crate::services::restart_note::RestartNote;
    use game_core::watch::MapEvent;
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    static NOTE: RestartNote = RestartNote::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/kept.bin", "one");
    profile(&disk, &[("local/a", true)]);
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    l.restart_note = &NOTE;
    let _ = LAYERS.resolve("UI/kept.bin");
    services.map_event(&main, &mut s, MapEvent::Loading { from: "Field".into() }, 1);
    services.map_event(&main, &mut s, MapEvent::Loaded { map: "Woods".into(), from: "Field".into() }, 2);
    assert!(!NOTE.due(), "nothing changed yet");
    // (the game's map changes are asked of one queue, each ask one ticket: two of the test's own in a row mean no other)
    let before = game_core::travel::ask_teleport(0).expect("a ticket");
    disk.put("/p/mods/a/romfs/UI/kept.bin", "three");
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), Some(1));
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert!(NOTE.due(), "said, though opened on the map before");
    let after = game_core::travel::ask_teleport(0).expect("a ticket");
    assert_eq!(after.0, before.0 + 1, "no map change was asked in between");
    game_core::travel::cancel(after);
}

/// A game running over `disk` with its layers in `layers`.
fn running_layers(
    disk: &Arc<MemDisk>,
    layers: &'static content::layers::Layers,
) -> (MainThread, Services, Loader, Scripts) {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.scan();
    let rom = DiskRom { disk: Arc::clone(disk), ..Default::default() };
    l.publish_layers(layers, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers, rom }));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    (main, services, l, s)
}

#[test]
fn a_files_mod_is_added_switched_and_removed_while_the_game_runs() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass");
    disk.put("/p/mods/a/data/mod.toml", "id = \"a/data\"\nname = \"d\"\nversion = \"1.0.0\"\napi = \"0.3\"\n");
    disk.put("/p/mods/a/data/romfs/UI/y.bin", "data");
    changed_now(&mut l, &main, &mut services, &mut s);
    for id in ["local/grass", "a/data"] {
        assert!(row(&l, id).live, "{id}: {}", note(&l, id));
    }
    for id in ["local/grass", "a/data"] {
        switch(&mut l, &main, &mut services, &mut s, id, true);
    }
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"grass"[..]));
    assert_eq!(served(&LAYERS, &disk, "UI/y.bin").as_deref(), Some(&b"data"[..]));
    assert!(note(&l, "local/grass").contains("served from their next load"), "{}", note(&l, "local/grass"));
    assert_eq!(l.changed(), 0, "no restart offered");
    switch(&mut l, &main, &mut services, &mut s, "local/grass", false);
    assert!(served(&LAYERS, &disk, "UI/x.bin").is_none(), "the game's own again");
    assert_eq!(served(&LAYERS, &disk, "UI/y.bin").as_deref(), Some(&b"data"[..]));
    remove_tree(&disk, Path::new("/p/mods/a"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(served(&LAYERS, &disk, "UI/y.bin").is_none());
    assert_eq!(ids(&l), ["local/grass"]);
    assert_eq!(l.changed(), 0);
}

#[test]
fn a_mod_added_while_the_game_runs_goes_above_one_that_loads_last() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/r/mod.toml", "id = \"r/rando\"\nname = \"r\"\nversion = \"1.0.0\"\norder = \"last\"\n");
    disk.put("/p/mods/r/romfs/UI/x.bin", "rando");
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    switch(&mut l, &main, &mut services, &mut s, "r/rando", true);
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass");
    changed_now(&mut l, &main, &mut services, &mut s);
    switch(&mut l, &main, &mut services, &mut s, "local/grass", true);
    assert_eq!(ids(&l), ["local/grass", "r/rando"]);
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"rando"[..]));
    // (the place it joined at is not a reorder of the player's: nothing waits for a restart, and files still rebuild)
    assert!(!l.layers_changed(), "the join is no change of the order since the start");
    assert_eq!(l.changed(), 0, "no restart offered");
    disk.put("/p/mods/grass/romfs/UI/y.bin", "later");
    assert!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/grass")]).is_some(), "the layers rebuild");
    assert_eq!(served(&LAYERS, &disk, "UI/y.bin").as_deref(), Some(&b"later"[..]));
}

/// `order` is read from the copy that loads: the one at the id's place, not a newer one elsewhere that is left out.
#[test]
fn order_is_read_from_the_copy_that_loads() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/r/rando/mod.toml", "id = \"r/rando\"\nname = \"r\"\nversion = \"1.0.0\"\n");
    disk.put("/p/mods/copy/mod.toml", "id = \"r/rando\"\nname = \"r\"\nversion = \"2.0.0\"\norder = \"last\"\n");
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass");
    profile(&disk, &[("r/rando", true), ("local/grass", true)]);
    let (_main, _services, l, _s) = running_layers(&disk, &LAYERS);
    assert_eq!(ids(&l), ["r/rando", "local/grass"]);
}

/// All or nothing: a file the running game has no room for keeps its whole mod out until a start (here every file:
/// the start's size table cannot be checked).
#[test]
fn a_files_mod_the_game_has_no_room_for_waits_whole_for_the_next_start() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass");
    profile(&disk, &[("local/grass", false)]);
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    l.start_sizes = Some(None);
    switch(&mut l, &main, &mut services, &mut s, "local/grass", true);
    assert!(served(&LAYERS, &disk, "UI/x.bin").is_none());
    assert!(!l.loads("local/grass"));
    assert!(note(&l, "local/grass").contains("larger than what the running game made room for"));
    assert_ne!(l.changed(), 0, "the restart that applies it is offered");
    assert!(!l.layers_changed(), "and the other mods' files are still rebuilt");
    assert_eq!(switches(&disk, config(&disk, &[])), [("local/grass".to_owned(), true)], "on at the next start");
    switch(&mut l, &main, &mut services, &mut s, "local/grass", false);
    assert_eq!(l.changed(), 0, "switched off again: nothing waits");
}

/// Two emulator mods with files, both on, over `layers`.
fn two_files_mods(layers: &'static content::layers::Layers) -> (Arc<MemDisk>, MainThread, Services, Loader, Scripts) {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/a.bin", "a");
    disk.put("/p/mods/a/romfs/UI/p.bin", "from a");
    disk.put("/p/mods/b/romfs/UI/p.bin", "from b");
    profile(&disk, &[("local/a", true), ("local/b", true)]);
    let (main, services, l, s) = running_layers(&disk, layers);
    (disk, main, services, l, s)
}

fn move_up(l: &mut Loader, main: &MainThread, services: &mut Services, s: &mut Scripts, id: &str) {
    l.tab().edit(Edit::Move { id: id.into(), up: true });
    for _ in 0..2 {
        l.frame(main, services, s);
    }
}

/// While something else holds the layers (here: a mod moved), a mod switched off or removed is still served: the
/// restart is offered, its row says so, and it leaves the layers once nothing holds them.
#[test]
fn a_files_mod_switched_off_while_the_layers_are_held_leaves_them_afterwards() {
    for removed in [false, true] {
        static LAYERS: [content::layers::Layers; 2] = [content::layers::Layers::new(), content::layers::Layers::new()];
        let layers = &LAYERS[usize::from(removed)];
        let (disk, main, mut services, mut l, mut s) = two_files_mods(layers);
        move_up(&mut l, &main, &mut services, &mut s, "local/b");
        if removed {
            remove_tree(&disk, Path::new("/p/mods/a"));
            changed_now(&mut l, &main, &mut services, &mut s);
        } else {
            switch(&mut l, &main, &mut services, &mut s, "local/a", false);
            assert!(note(&l, "local/a").contains("Still served until the next start"), "{}", note(&l, "local/a"));
        }
        move_up(&mut l, &main, &mut services, &mut s, "local/a");
        assert!(served(layers, &disk, "UI/a.bin").is_none(), "removed {removed}: out once nothing holds the layers");
        if !removed {
            assert_eq!(l.changed(), 0);
        }
    }
}

#[test]
fn a_files_mod_removed_while_the_layers_are_held_offers_the_restart() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let (disk, main, mut services, mut l, mut s) = two_files_mods(&LAYERS);
    move_up(&mut l, &main, &mut services, &mut s, "local/b");
    // (the move alone offers it: what is asked is that the removal still does once the move is undone and nothing
    // can be rebuilt)
    l.layers_host = None;
    move_up(&mut l, &main, &mut services, &mut s, "local/a");
    assert_eq!(l.changed(), 0);
    remove_tree(&disk, Path::new("/p/mods/a"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_ne!(l.changed(), 0, "its files are still served");
}

/// While the layers are held, a file of theirs that is removed (with its mod's folder, or by itself) is served as the
/// game's own at once: no open is given a path with nothing there.
#[test]
fn a_removed_file_leaves_the_held_layers_at_once() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    for id in ["a", "b", "c"] {
        disk.put(format!("/p/mods/{id}/romfs/UI/{id}.bin"), id);
    }
    profile(&disk, &[("local/a", true), ("local/b", true), ("local/c", true)]);
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    let at = |rel: &str| LAYERS.live().find(&content::layers::key(rel)).and_then(|e| e.served().map(Path::to_owned));
    // (two others changed places: the layers stay held once the third is gone)
    move_up(&mut l, &main, &mut services, &mut s, "local/c");
    remove_tree(&disk, Path::new("/p/mods/a"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(at("UI/a.bin"), None, "its mod's folder removed");
    assert!(at("UI/b.bin").is_some() && at("UI/c.bin").is_some(), "the others' stay");
    // (a file removed from a folder that stays, taken in as an edit)
    assert!(disk.remove_file(Path::new("/p/mods/b/romfs/UI/b.bin")));
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/b")]), None, "still held");
    assert_eq!(at("UI/b.bin"), None, "removed by itself");
}

/// While the layers are held, a merged file made of a removed mod's files goes with them: the cache still has it.
#[test]
fn a_merged_file_of_a_removed_mod_leaves_the_held_layers() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/Pack/Made.pack.zs/one.bin", "from a");
    disk.put("/p/mods/b/romfs/Pack/Made.pack.zs/two.bin", "from b");
    disk.put("/p/mods/c/romfs/UI/c.bin", "c");
    profile(&disk, &[("local/a", true), ("local/b", true), ("local/c", true)]);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let base = content::sarc::build(&[("one.bin", b"game"), ("two.bin", b"game")]).unwrap();
    let game = std::collections::BTreeMap::from([("Pack/Made.pack.zs".to_owned(), base)]);
    let rom = DiskRom { disk: Arc::clone(&disk), game, ..Default::default() };
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom }));
    let (main, mut s) = (MainThread::for_tests(), Scripts::default());
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let at = |rel: &str| LAYERS.live().find(&content::layers::key(rel)).and_then(|e| e.served().map(Path::to_owned));
    assert!(at("Pack/Made.pack.zs").is_some(), "the made pack");
    move_up(&mut l, &main, &mut services, &mut s, "local/c");
    remove_tree(&disk, Path::new("/p/mods/a"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(at("Pack/Made.pack.zs"), None, "it held a's member: the game's own");
    assert!(at("UI/c.bin").is_some(), "a file of no merge stays");
}

/// Switched on while the layers are held: its note says why, and it applies once they are not.
#[test]
fn a_files_mod_switched_on_while_the_layers_are_held_applies_afterwards() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let (disk, main, mut services, mut l, mut s) = two_files_mods(&LAYERS);
    switch(&mut l, &main, &mut services, &mut s, "local/a", false);
    assert!(served(&LAYERS, &disk, "UI/a.bin").is_none());
    move_up(&mut l, &main, &mut services, &mut s, "local/b");
    switch(&mut l, &main, &mut services, &mut s, "local/a", true);
    assert!(served(&LAYERS, &disk, "UI/a.bin").is_none());
    let said = note(&l, "local/a");
    assert!(said.contains("order or switches") && !said.contains("larger than"), "{said}");
    move_up(&mut l, &main, &mut services, &mut s, "local/a");
    assert!(served(&LAYERS, &disk, "UI/a.bin").is_some(), "{}", note(&l, "local/a"));
    assert_eq!(l.changed(), 0);
}

/// A mod switched off, or removed, whose file covered a larger one: neither the copy that left nor the one too large
/// is served, but the game's own, and the restart is offered.
#[test]
fn a_larger_file_uncovered_while_the_game_runs_is_the_games_own_until_the_next_start() {
    static LAYERS: [content::layers::Layers; 2] = [content::layers::Layers::new(), content::layers::Layers::new()];
    for removed in [false, true] {
        let layers = &LAYERS[usize::from(removed)];
        let (disk, main, mut services, mut l, mut s) = two_files_mods(layers);
        l.start_sizes = Some(None); // (the host has no sizes: no file fits)
        if removed {
            remove_tree(&disk, Path::new("/p/mods/b"));
            changed_now(&mut l, &main, &mut services, &mut s);
        } else {
            switch(&mut l, &main, &mut services, &mut s, "local/b", false);
        }
        assert_eq!(served(layers, &disk, "UI/p.bin"), None, "removed {removed}");
        assert_ne!(l.changed(), 0, "removed {removed}: the restart is offered");
    }
}

/// All or nothing also where the path is already held back: a mod whose own copy of it cannot be served is not added.
#[test]
fn a_files_mod_that_supplies_a_held_path_waits_whole() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let (disk, main, mut services, mut l, mut s) = two_files_mods(&LAYERS);
    l.start_sizes = Some(None);
    switch(&mut l, &main, &mut services, &mut s, "local/b", false); // (p is held)
    disk.put("/p/mods/c/romfs/UI/p.bin", "from c");
    changed_now(&mut l, &main, &mut services, &mut s);
    switch(&mut l, &main, &mut services, &mut s, "local/c", true);
    assert!(!l.loads("local/c"), "{}", note(&l, "local/c"));
}

/// A rebuild for another mod's edit does not publish a switched mod's files before they are checked whole.
#[test]
fn an_edit_elsewhere_does_not_publish_a_mod_not_checked_yet() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let (disk, _main, mut services, mut l, _s) = two_files_mods(&LAYERS);
    disk.put("/p/mods/c/romfs/UI/c.bin", "c");
    let list = l.list.clone();
    let (candidates, copies) = l.look().expect("a profile");
    l.join(&mut services, candidates, copies, &list);
    let c = l.row("local/c").expect("joined");
    l.rows[c].start_enabled = true;
    disk.put("/p/mods/a/romfs/UI/a.bin", "edited");
    assert!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]).is_some());
    assert!(served(&LAYERS, &disk, "UI/c.bin").is_none());
}

#[test]
fn an_emulator_mod_that_gains_code_after_joining_is_held() {
    static LAYERS: [content::layers::Layers; 2] = [content::layers::Layers::new(), content::layers::Layers::new()];
    for (k, part) in ["exefs/a.ips", "cheats/a.txt"].into_iter().enumerate() {
        let disk = Arc::new(MemDisk::new());
        profile(&disk, &[("local/grass", true)]);
        disk.put("/p/mods/readme.txt", "x");
        let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS[k]);
        files_mod(&disk, "grass");
        changed_now(&mut l, &main, &mut services, &mut s);
        assert!(row(&l, "local/grass").live);
        disk.put(format!("/p/mods/grass/{part}"), "x");
        changed_now(&mut l, &main, &mut services, &mut s);
        changed_now(&mut l, &main, &mut services, &mut s);
        assert!(!row(&l, "local/grass").live, "{part}: {}", note(&l, "local/grass"));
        assert_ne!(l.changed(), 0, "{part}");
    }
}

/// An edit of a late data mod's files rebuilds the layers; it does not also look at every mod again.
#[test]
fn a_late_data_mods_edit_is_not_a_rescan() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[("local/grass", true)]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    l.watch().start_for_tests("/p/mods", "/p/profile.json", &[]);
    files_mod(&disk, "grass");
    changed_now(&mut l, &main, &mut services, &mut s);
    disk.put("/p/mods/grass/romfs/x.bin", "edited");
    l.watch().notice_for_tests(0, "grass/romfs/x.bin");
    let _ = l.watch().settle_for_tests(crate::watch::QUIET_NS);
    let due = l.watch().frame(&main);
    assert!(!due.content.is_empty() && !due.rescan, "{due:?}");
}

/// The start read a size table, and the rebuild cannot check against it (here: the host has no sizes): every changed
/// file is held to the next start, none served anew.
#[test]
fn a_size_table_that_cannot_be_checked_holds_every_changed_file() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/romfs/UI/x.bin", "one");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let rom = DiskRom { disk: Arc::clone(&disk), ..Default::default() };
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.start_sizes = Some(None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom }));
    disk.put("/p/mods/a/romfs/UI/x.bin", "three");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/a")]), Some(0), "held, not served anew");
}

/// A rebuild that holds an archive back (here: the size table cannot be checked) keeps the file served before: the Mods
/// tab counts that one, not the archive the rebuild made of the mods' copies. Once it is served, the tab counts it.
#[test]
fn the_mods_tab_counts_the_archive_served_not_one_held_back() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    let pack = "Pack/Actor/A.pack.zs";
    let a_copy = content::sarc::build(&[("a", b"A1"), ("c", b"C1")]).unwrap();
    disk.put(format!("/p/mods/a/romfs/{pack}"), a_copy.clone());
    disk.put("/p/mods/b/romfs/UI/b.bin", "b");
    profile(&disk, &[("local/a", true), ("local/b", true)]);
    let game = std::collections::BTreeMap::from([(
        pack.to_owned(),
        content::sarc::build(&[("a", b"A"), ("c", b"C")]).unwrap(),
    )]);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let rom = DiskRom { disk: Arc::clone(&disk), game, ..Default::default() };
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    // (b ships its own copy of the pack while the game runs: made one with a's, and held back)
    l.start_sizes = Some(None);
    disk.put(format!("/p/mods/b/romfs/{pack}"), content::sarc::build(&[("a", b"A"), ("c", b"C2")]).unwrap());
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/b")]), Some(0), "held, not served anew");
    assert_eq!(served(&LAYERS, &disk, pack), Some(a_copy), "a's whole copy, as before");
    for id in ["local/a", "local/b"] {
        let said = note(&l, id);
        assert!(!said.contains("served as one") && !said.contains("taken by a mod lower"), "{id}: {said}");
    }
    // (the table is no longer checked: the archive is served, and counted)
    l.start_sizes = None;
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/b")]), Some(1), "served anew");
    let a = note(&l, "local/a");
    assert!(a.contains("1 of its archives is served as one with other mods' copies."), "{a}");
    assert!(a.contains("1 file inside them is taken by a mod lower in the list."), "{a}");
    let b = note(&l, "local/b");
    assert!(b.contains("1 of its archives is served as one with other mods' copies."), "{b}");
}

/// Windows: a mod's folder is one path whichever separators and letter case name it. The watch hands the changed
/// folders over with `/` between their names (`watch.rs`'s `slashes`); a row's path is the profile's, joined with `\`.
#[cfg(windows)]
#[test]
fn a_folder_is_the_same_path_with_either_separator_on_windows() {
    let row = Path::new(r"C:\Users\p\Longshot\profile\mods\mooki\boots");
    assert!(same_path(row, Path::new("C:/Users/p/Longshot/profile/mods/mooki/boots")), "the watch's form");
    assert!(same_path(row, Path::new(r"c:\users\p\longshot\Profile\MODS\mooki\boots")), "another case");
    assert!(same_path(Path::new("/p/mods\\mooki\\boots"), Path::new("/p/mods/mooki/boots")), "the tests' form");
    assert!(!same_path(row, Path::new("C:/Users/p/Longshot/profile/mods/mooki/boot")), "another folder");
}

#[test]
fn a_content_mods_changed_module_runs_again_and_its_outputs_are_served() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}");
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let first = services.content_resolve(&ModId::new("x/y"), "mooki/boots:boots").unwrap();
    // (a second item: the module runs again, and its new actor's pack is served)
    disk.put(
        "/p/mods/mooki/boots/content.js",
        "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}\nitem {\"id\": \"more\", \"from\": \"Item_Boots_Iron\"}",
    );
    assert!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/mooki/boots")]).is_some_and(|n| n > 0));
    let more = services.content_resolve(&ModId::new("x/y"), "mooki/boots:more").expect("its new declaration resolves");
    assert_eq!(services.content_resolve(&ModId::new("x/y"), "mooki/boots:boots"), Some(first));
    assert!(served(&LAYERS, &disk, &format!("Pack/Actor/{more}.pack.zs")).is_some(), "its pack served anew");
}

/// Hot reload of a mod above a content module that read a file the change touches runs that module again: what it
/// declares from the new read is served.
#[test]
fn hot_reload_runs_a_reader_below_a_changed_mod_again() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    ordered_mods(&disk);
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let table = served(&LAYERS, &disk, ACTOR_INFO).unwrap();
    assert_eq!(size_in(&table, "Item_Boots_Iron"), Some(5));
    // (the mod above, a folder of files with no module, changes the size the reader read)
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 2));
    assert!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/above")]).is_some());
    let table = served(&LAYERS, &disk, ACTOR_INFO).unwrap();
    assert_eq!(size_in(&table, "Item_Boots_Iron"), Some(2), "the reader ran again and its new patch is served");
    assert_eq!(size_in(&table, "Enemy_Octorok"), Some(9), "the mod below still wins");
}

/// The content stage's declarations, each module's plan, in their order.
fn plans(l: &Loader) -> Vec<(String, String)> {
    l.content_kept.iter().map(|(m, c)| (m.as_str().to_owned(), c.plan())).collect()
}

/// Hot reload whose rebuild holds a path back (here: the size table cannot be checked, every changed file is held) with
/// content modules staged anew: none of what they staged is published. Every module's outputs and declarations are as
/// before the reload, a reader whose module fails on the new whole copy above it included, the old files stay served,
/// and the restart is offered.
#[test]
fn hot_reload_that_holds_a_path_publishes_none_of_its_content_stage() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    disk.put(format!("/p/mods/above/romfs/{ACTOR_INFO}"), table(&["Enemy_Octorok", "Item_Boots_Iron"]));
    content_mod(&disk, "me/reader", "named {\"from\": \"Enemy_Octorok\"}", "\"content.read\", \"content.add\"");
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"me/reader\",\"granted\":[\"content.read\",\
         \"content.add\"]},{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 2);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let other = ModId::new("x/y");
    let size1 = services.content_resolve(&other, "me/reader:size1").expect("the reader's item");
    let boots = services.content_resolve(&other, "mooki/boots:boots").expect("the boots");
    let outs = [row(&l, "me/reader").content_out.clone(), row(&l, "mooki/boots").content_out.clone()];
    let kept = plans(&l);
    let table = served(&LAYERS, &disk, ACTOR_INFO);
    assert_eq!(l.changed(), 0);
    // (the whole copy above replaced by one the reader's module fails on, and a second item for the boots, while every
    // changed file is held)
    l.start_sizes = Some(None);
    disk.put(format!("/p/mods/above/romfs/{ACTOR_INFO}"), "not a table");
    disk.put(
        "/p/mods/mooki/boots/content.js",
        "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}\nitem {\"id\": \"more\", \"from\": \"Item_Boots_Iron\"}",
    );
    let roots = [PathBuf::from("/p/mods/above"), PathBuf::from("/p/mods/mooki/boots")];
    assert_eq!(l.hot_layers(&mut services, &roots), None, "held: the reload waits");
    assert_eq!(served(&LAYERS, &disk, ACTOR_INFO), table, "the old copy is served");
    assert_eq!(services.content_resolve(&other, "me/reader:size1"), Some(size1), "the failed reader's declarations");
    assert_eq!(services.content_resolve(&other, "mooki/boots:boots"), Some(boots.clone()));
    assert_eq!(services.content_resolve(&other, "mooki/boots:more"), None, "nothing staged now is declared");
    assert_eq!(
        [row(&l, "me/reader").content_out.clone(), row(&l, "mooki/boots").content_out.clone()],
        outs,
        "the outputs from before"
    );
    assert_eq!(plans(&l), kept, "the stage's declarations from before");
    assert!(served(&LAYERS, &disk, &format!("Pack/Actor/{boots}.pack.zs")).is_some(), "the boots' pack still served");
    assert_ne!(l.changed(), 0, "the restart is offered");
}

/// Hot reload that holds a path while a content module is staged anew publishes no file either: a change above a reader
/// that fits (its patch on the actor table) waits with the unrelated file that does not, so the reader's declarations
/// stay those of the table served (review F20). Once nothing is held, both are published together.
#[test]
fn hot_reload_that_holds_one_path_publishes_no_file_a_reader_read() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 5));
    content_mod(&disk, "me/reader", "named {\"from\": \"Enemy_Octorok\"}", "\"content.read\", \"content.add\"");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"me/reader\",\"granted\":[\"content.read\",\
         \"content.add\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let other = ModId::new("x/y");
    let size = |services: &Services| {
        (services.content_resolve(&other, "me/reader:size5"), services.content_resolve(&other, "me/reader:size7"))
    };
    let five = size(&services).0.expect("the reader's item of the table served");
    let table = || served(&LAYERS, &disk, ACTOR_INFO).expect("the actor table");
    assert_eq!(size_in(&table(), "Enemy_Octorok"), Some(5));
    assert_eq!(l.changed(), 0);
    // (the patch above changed, which fits, and a file of its own added, which is held)
    l.hold_only = Some(vec!["UI/big.bin".to_owned()]);
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 7));
    disk.put("/p/mods/above/romfs/UI/big.bin", "big");
    let above = [PathBuf::from("/p/mods/above")];
    assert_eq!(l.hot_layers(&mut services, &above), None, "nothing rebuilt: the reload waits");
    assert_eq!(size_in(&table(), "Enemy_Octorok"), Some(5), "the table the reader's declarations were made of");
    assert!(served(&LAYERS, &disk, "UI/big.bin").is_none(), "the held file is not served");
    assert_eq!(size(&services), (Some(five), None), "the reader's declarations from before");
    assert_ne!(l.changed(), 0, "the restart is offered");
    // (nothing held: the next reload publishes both, the reader staged again)
    l.hold_only = None;
    disk.put("/p/mods/above/romfs/UI/new.bin", "new");
    assert!(l.hot_layers(&mut services, &above).is_some_and(|n| n > 0));
    assert_eq!(size_in(&table(), "Enemy_Octorok"), Some(7));
    assert_eq!(served(&LAYERS, &disk, "UI/big.bin").as_deref(), Some(&b"big"[..]));
    let (gone, seven) = size(&services);
    assert!(gone.is_none() && seven.is_some(), "the reader's declarations of the table served now");
    assert_eq!(l.changed(), 0, "nothing waits");
}

/// Hot reload whose rebuild holds nothing publishes its content stage live, and stages again the modules a reload that
/// held a path left waiting: their content is published once nothing is held, and the restart is no longer offered.
#[test]
fn hot_reload_that_holds_nothing_publishes_its_content_stage_live() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    content_mod(&disk, "mooki/boots", "item {\"id\": \"boots\", \"from\": \"Item_Boots_Iron\"}", "\"content.add\"");
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"mooki/boots\",\"granted\":[\"content.add\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let other = ModId::new("x/y");
    let boots = [PathBuf::from("/p/mods/mooki/boots")];
    let item = |n: &str| format!("item {{\"id\": \"{n}\", \"from\": \"Item_Boots_Iron\"}}");
    // (a second item, nothing held: declared and served at once)
    disk.put("/p/mods/mooki/boots/content.js", format!("{}\n{}", item("boots"), item("more")));
    assert!(l.hot_layers(&mut services, &boots).is_some_and(|n| n > 0));
    let more = services.content_resolve(&other, "mooki/boots:more").expect("declared at once");
    assert!(served(&LAYERS, &disk, &format!("Pack/Actor/{more}.pack.zs")).is_some(), "its pack served at once");
    assert_eq!(l.changed(), 0, "no restart offered");
    // (a third while every changed file is held: it waits, offered)
    l.start_sizes = Some(None);
    disk.put("/p/mods/mooki/boots/content.js", format!("{}\n{}\n{}", item("boots"), item("more"), item("third")));
    assert_eq!(l.hot_layers(&mut services, &boots), None, "held: the reload waits");
    assert_eq!(services.content_resolve(&other, "mooki/boots:third"), None);
    assert_ne!(l.changed(), 0, "the restart is offered");
    // (the table no longer checked: a change of the mod above, nothing held, stages the waiting module again)
    l.start_sizes = None;
    disk.put("/p/mods/above/romfs/UI/new.bin", "new");
    assert!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/above")]).is_some_and(|n| n > 0));
    let third = services.content_resolve(&other, "mooki/boots:third").expect("staged again and declared");
    assert!(served(&LAYERS, &disk, &format!("Pack/Actor/{third}.pack.zs")).is_some());
    assert_eq!(l.changed(), 0, "nothing waits");
}

/// A mod switched while the game runs that changes a file a content module below it read waits for the next start: one
/// turned on is not served, one turned off stays served; a mod that changes nothing it read is switched at once.
#[test]
fn a_switch_that_changes_what_a_reader_read_waits_for_the_next_start() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 5));
    files_mod(&disk, "late");
    disk.put("/p/mods/late/patches/size.json", size_patch("Enemy_Octorok", 3));
    files_mod(&disk, "plain");
    disk.put("/p/mods/plain/romfs/UI/plain.bin", "plain");
    content_mod(
        &disk,
        "me/reader",
        "copy {\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}",
        "\"content.read\", \"content.patch\"",
    );
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"local/late\",\"on\":false},{\"id\":\"local/plain\",\
         \"on\":false},{\"id\":\"me/reader\",\"granted\":[\"content.read\",\"content.patch\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    let table = served(&LAYERS, &disk, ACTOR_INFO).unwrap();
    assert_eq!(size_in(&table, "Item_Boots_Iron"), Some(5));
    switch(&mut l, &main, &mut services, &mut s, "local/plain", true);
    assert_eq!(served(&LAYERS, &disk, "UI/plain.bin").as_deref(), Some(&b"plain"[..]), "{}", note(&l, "local/plain"));
    switch(&mut l, &main, &mut services, &mut s, "local/late", true);
    assert!(note(&l, "local/late").contains("a content module read"), "{}", note(&l, "local/late"));
    assert_eq!(served(&LAYERS, &disk, ACTOR_INFO).as_ref(), Some(&table), "late's patch is not served");
    switch(&mut l, &main, &mut services, &mut s, "local/above", false);
    assert_eq!(served(&LAYERS, &disk, ACTOR_INFO).as_ref(), Some(&table), "above's patch stays served");
    assert_ne!(l.changed(), 0, "the restart is offered");
}

/// A content module that read more files than a plan keeps has no read set: it counts as having read every file, so
/// a switch of a mod above it waits for the next start, whatever the mod changes.
#[test]
fn a_switch_above_a_reader_past_the_read_limit_waits_for_the_next_start() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "plain");
    disk.put("/p/mods/plain/romfs/UI/plain.bin", "plain");
    content_mod(
        &disk,
        "me/reader",
        "copy {\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}",
        "\"content.read\", \"content.patch\"",
    );
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/plain\",\"on\":false},{\"id\":\"me/reader\",\"granted\":[\"content.read\",\
         \"content.patch\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    // (its module read past the limit: as the stage keeps it, with no read set)
    let reader = ModId::new("me/reader");
    let kept = &mut l.content_kept.iter_mut().find(|(m, _)| *m == reader).unwrap().1;
    let many = (0..=content::plan::READS).map(|n| content::plan::Read { target: format!("UI/f{n}.bin"), view: 0 });
    assert!(!kept.set_reads(many.collect()));
    assert!(kept.reads().is_empty() && kept.reads_over());
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    switch(&mut l, &main, &mut services, &mut s, "local/plain", true);
    assert!(note(&l, "local/plain").contains("a content module read"), "{}", note(&l, "local/plain"));
    assert_eq!(served(&LAYERS, &disk, "UI/plain.bin"), None, "plain's file waits");
}

/// Hot reload of two changed mods with a content module between them stages in the list's order: the lower changed
/// module reads what the one between made anew, never its outputs from before.
#[test]
fn hot_reload_restages_changed_and_reading_mods_in_the_lists_order() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "above");
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 5));
    let perms = "\"content.read\", \"content.patch\"";
    // (b: the Boots' Size from the Octorok's; c, changed too: the Octorok's from the Boots')
    content_mod(&disk, "me/b", "copy {\"from\": \"Enemy_Octorok\", \"to\": \"Item_Boots_Iron\"}", perms);
    content_mod(&disk, "me/c", "copy {\"from\": \"Item_Boots_Iron\", \"to\": \"Enemy_Octorok\"}", perms);
    disk.put(
        "/p/profile.json",
        "{\"mods\":[{\"id\":\"local/above\",\"on\":true},{\"id\":\"me/b\",\"granted\":[\"content.read\",\
         \"content.patch\"]},{\"id\":\"me/c\",\"granted\":[\"content.read\",\"content.patch\"]}]}",
    );
    let rom = boots_game(&disk);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 2);
    l.publish_layers(&LAYERS, Some(&rom), None);
    l.set_layers_host(Box::new(TestLayers { layers: &LAYERS, rom: boots_game(&disk) }));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.start(&main, &mut services);
    let table = served(&LAYERS, &disk, ACTOR_INFO).unwrap();
    assert_eq!((size_in(&table, "Item_Boots_Iron"), size_in(&table, "Enemy_Octorok")), (Some(5), Some(5)));
    disk.put("/p/mods/above/patches/size.json", size_patch("Enemy_Octorok", 2));
    let changed = [PathBuf::from("/p/mods/above"), PathBuf::from("/p/mods/me/c")];
    assert!(l.hot_layers(&mut services, &changed).is_some());
    let table = served(&LAYERS, &disk, ACTOR_INFO).unwrap();
    assert_eq!(size_in(&table, "Item_Boots_Iron"), Some(2), "b read the new 2");
    assert_eq!(size_in(&table, "Enemy_Octorok"), Some(2), "c read b's new outputs, staged after b");
}

#[test]
fn a_mods_sites_the_build_could_not_place_hold_it_with_the_builds_reason() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", ""));
    disk.put("/p/mods/a/hook/sites.toml", "format = 1\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let hash = code_hash(&[("sites.toml".into(), b"format = 1\n".to_vec())]);
    assert_eq!(hash, format!("sha256:{}", crate::system::hex(&crate::system::sha256(b"format = 1\n"))));
    let from = disk_from(&*disk, "/p/mods/a/hook");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/hook\",\"from\":\"{from}\",\"accepted\":\"{hash}\"}}]}}"),
    );
    disk.put(
        "/g/mod_sites.txt",
        format!("# mod_sites.txt 2: test\na/hook\t{hash}\tone\t-\tworker\tevent\tafter\t0\t-\t-\t-\tone: not found in this game's code\n"),
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    assert_eq!(l.rows()[0].state, State::Held);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && !row.build, "accepted, and built as it is: no build would change it");
    assert!(row.note.contains("not available for your game version: one: not found"), "{}", row.note);
}

#[test]
fn a_manifest_mods_exefs_is_its_code_under_the_permission_exefs() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/code/mod.toml", script_mod("a/code", "\"exefs\""));
    disk.put("/p/mods/a/code/exefs/E0.ips", "PATCHEOF");
    disk.put("/p/mods/a/bare/mod.toml", script_mod("a/bare", ""));
    disk.put("/p/mods/a/bare/exefs/E0.ips", "PATCHEOF");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/code\",\"on\":true},{\"id\":\"a/bare\",\"on\":true}]}");
    let hash = code_hash(&[("exefs/E0.ips".into(), b"PATCHEOF".to_vec())]);
    let main = MainThread::for_tests();
    let start = |disk: &Arc<MemDisk>| {
        let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
        let mut l = Loader::new(config(disk, &[]));
        l.start(&main, &mut services);
        l
    };
    let l = start(&disk);
    let rows = l.tab().snapshot(false).rows.clone();
    assert!(rows[0].asks, "its patches are its code: the warning first");
    assert!(!rows[1].asks && l.rows()[1].code_hash.is_none(), "without the permission its exefs/ is not its code");
    // (B6: an entry bound to no copy counts for nothing)
    disk.put("/p/trust.json", format!("{{\"mods\":[{{\"id\":\"a/code\",\"accepted\":\"{hash}\"}}]}}"));
    assert!(start(&disk).tab().snapshot(false).rows[0].asks, "an entry with no from: not accepted");
    let from = disk_from(&*disk, "/p/mods/a/code");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/code\",\"from\":\"{from}\",\"accepted\":\"{hash}\"}}]}}"),
    );
    let l = start(&disk);
    assert!(l.tab().snapshot(false).rows[0].build, "accepted: it waits for a build that takes its patches");
    // (its mod.toml edited: another copy, asked again; back as it was, accepted again)
    disk.put("/p/mods/a/code/mod.toml", format!("{}# edited\n", script_mod("a/code", "\"exefs\"")));
    assert!(start(&disk).tab().snapshot(false).rows[0].asks, "another copy of the id: asked again");
    disk.put("/p/mods/a/code/mod.toml", script_mod("a/code", "\"exefs\""));
    disk.put("/g/exefs_patches.txt", format!("# test\na/code\tE0.ips\t{:08x}\tcode\t\n", fnv32(b"PATCHEOF")));
    let l = start(&disk);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && !row.build, "built in as it is");
    assert_eq!(l.rows()[0].exefs.as_ref().map(|e| e.built), Some(1));
}

/// A mod of the emulators' layout with patches: it asks, is not held (its RomFS files work), waits for no build
/// before the player's yes, and after it is stamped and waits for one.
#[test]
fn an_emulator_mods_patches_wait_for_the_players_yes_and_its_files_do_not() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/E0.ips", "PATCHEOF");
    disk.put("/p/mods/fps/romfs/a.bin", "a");
    let start = |disk: &Arc<MemDisk>| {
        let mut l = Loader::new(config(disk, &[]));
        l.scan();
        l
    };
    let l = start(&disk);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(row.asks && !row.build && !row.warning.is_empty());
    assert!(l.rows()[0].held.is_none() && l.rebuild_needed().is_empty() && !l.switch_on("local/fps"));
    assert!(l.mods_stamp().mods.is_empty());
    let hash = code_hash(&[("exefs/E0.ips".to_owned(), b"PATCHEOF".to_vec())]);
    let from = l.from_of("local/fps").expect("bound to a copy").to_owned();
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"local/fps\",\"from\":\"{from}\",\"accepted\":\"{hash}\"}}]}}"),
    );
    let l = start(&disk);
    let row = l.tab().snapshot(false).rows[0].clone();
    assert!(!row.asks && row.build, "accepted: it waits for a build");
    assert_eq!(l.mods_stamp().mods.len(), 1);
    assert!(l.switch_on("local/fps"));
}

/// `mods/fps` beside its converted copy `mods/local~fps`: both would be `local/fps`, and the copy alone is a row, so
/// the player's yes reaches it.
#[test]
fn a_converted_copy_under_its_originals_id_is_the_one_row() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/E0.ips", "PATCHEOF");
    disk.put(
        "/p/mods/local~fps/mod.toml",
        "id = \"local/fps\"\nname = \"fps\"\nversion = \"1.0.0\"\npermissions = [\"exefs\"]\n",
    );
    disk.put("/p/mods/local~fps/exefs/E0.ips", "PATCHEOF");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let ids: Vec<&str> = l.rows().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["local/fps"]);
    assert!(l.rows()[0].is_manifest() && l.rows()[0].asks && !l.rows()[0].copied);
}

/// A converted copy under another id takes its original's place only while it brings the code: not accepted or off,
/// the original is its own mod still.
#[test]
fn a_converted_copy_replaces_its_original_only_while_it_brings_the_code() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/My Mod/exefs/E0.ips", "PATCHEOF");
    disk.put(
        "/p/mods/local~my-mod/mod.toml",
        "id = \"local/my-mod\"\nname = \"m\"\nversion = \"1.0.0\"\npermissions = [\"exefs\"]\n",
    );
    disk.put("/p/mods/local~my-mod/exefs/E0.ips", "PATCHEOF");
    let start = |disk: &Arc<MemDisk>| {
        let mut l = Loader::new(config(disk, &[]));
        l.scan();
        l
    };
    let original = |l: &Loader| l.rows()[l.row("local/My Mod").unwrap()].clone();
    let l = start(&disk);
    assert!(original(&l).asks && !original(&l).copied, "not accepted");
    let hash = code_hash(&[("exefs/E0.ips".to_owned(), b"PATCHEOF".to_vec())]);
    let from = l.from_of("local/my-mod").expect("bound to a copy").to_owned();
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"local/my-mod\",\"from\":\"{from}\",\"accepted\":\"{hash}\"}}]}}"),
    );
    disk.put("/p/profile.json", "{\"v\":1,\"mods\":[{\"id\":\"local/my-mod\",\"on\":true}]}");
    assert!(original(&start(&disk)).copied, "the copy on and accepted");
    disk.put("/p/profile.json", "{\"v\":1,\"mods\":[{\"id\":\"local/my-mod\",\"on\":false}]}");
    assert!(!original(&start(&disk)).copied, "the copy off");
}

#[test]
fn a_mods_code_modules_are_built_in_wait_or_are_left_out_as_the_build_says() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/fps/exefs/subsdk0", "AAAA");
    disk.put("/p/mods/fps/exefs/subsdk1", "BBBB");
    disk.put("/p/mods/fps/exefs/subsdk2", "CCCC");
    disk.put(
        "/g/exefs_modules.txt",
        format!(
            "# test\nlocal/fps\tsubsdk0\t{:08x}\tbuilt\t\nlocal/fps\tsubsdk1\t{:08x}\tleft\tit writes instructions\n",
            fnv32(b"AAAA"),
            fnv32(b"BBBB")
        ),
    );
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let fps = &l.rows()[l.row("local/fps").unwrap()];
    let states: Vec<ModuleBuilt> = fps.modules.iter().map(|m| m.state).collect();
    assert_eq!(states, [ModuleBuilt::Built, ModuleBuilt::Left, ModuleBuilt::Waits]);
    let note = modules_note(&fps.modules, true);
    assert!(note.contains("subsdk0: built in") && note.contains("subsdk1: left out: it writes instructions"), "{note}");
    assert!(note.contains("subsdk2: waits for a build"), "{note}");
    // (the tab: a line of their own on its page, counted in what it has, not in its note)
    let row = tab::row_of(&l, l.row("local/fps").unwrap(), None);
    assert_eq!(row.modules, note.trim_end());
    assert!(
        row.detail.contains("3 code modules") && !row.note.contains("Code module"),
        "{} / {}",
        row.detail,
        row.note
    );
}

/// A mod the build left out whole (another mod's code module needs its place) does not run half on: neither its script
/// nor its files, with a manifest or without one, and its row says why.
#[test]
fn a_mod_left_out_of_the_build_whole_does_not_load() {
    let disk = Arc::new(MemDisk::new());
    let start = |disk: &Arc<MemDisk>| {
        let mut l = Loader::new(config(disk, &[]));
        l.scan();
        l
    };
    disk.put("/p/mods/a/code/mod.toml", script_mod("a/code", "\"exefs\""));
    disk.put("/p/mods/a/code/main.js", "");
    let module = |id: &str| format!("module of {}", id.trim_start_matches("local/"));
    for m in ["a/code", "emu", "other"] {
        disk.put(format!("/p/mods/{m}/exefs/subsdk9"), module(m));
        disk.put(format!("/p/mods/{m}/romfs/x.bin"), "x");
    }
    for m in ["emu", "original", "other"] {
        disk.put(format!("/p/mods/{m}/cheats/00ff.txt"), "x");
    }
    // (the emulators' folder `a/code` was converted from, still there and on)
    disk.put("/p/mods/original/exefs/subsdk9", module("a/code"));
    disk.put("/p/mods/original/romfs/x.bin", "x");
    let probe = start(&disk);
    let trust: Vec<String> = ["a/code", "local/emu", "local/other"]
        .iter()
        .map(|id| {
            let hash = code_hash(&[("exefs/subsdk9".to_owned(), module(id).into())]);
            format!(r#"{{"id":"{id}","from":"{}","accepted":"{hash}"}}"#, probe.from_of(id).expect("bound to a copy"))
        })
        .collect();
    disk.put("/p/trust.json", format!(r#"{{"mods":[{}]}}"#, trust.join(",")));
    disk.put(
        "/p/profile.json",
        r#"{"v":1,"mods":[{"id":"a/code","on":true},{"id":"local/original","on":true},{"id":"local/emu","on":true},
            {"id":"local/other","on":true}]}"#,
    );
    let line = |id: &str, state: &str, note: &str| {
        format!("{id}\tsubsdk9\t{:08x}\t{state}\t{note}\t\t\n", fnv32(module(id).as_bytes()))
    };
    let why = "it needs the same place as local/other";
    disk.put(
        "/g/exefs_modules.txt",
        line("a/code", "mod-left", why) + &line("local/emu", "mod-left", why) + &line("local/other", "built", ""),
    );
    let mut l = start(&disk);
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.frame(&MainThread::for_tests(), &mut services, &mut Scripts::default());
    let cheats: Vec<String> = services.cheat_files("cheats").into_iter().map(|f| f.owner).collect();
    assert_eq!(cheats, ["other"], "the cheats of a mod left out run");
    for id in ["a/code", "local/emu", "local/original"] {
        let i = l.row(id).unwrap();
        assert!(!l.loads(id), "{id}: its files and its script run without its code");
        assert_eq!(l.rows()[i].state, State::Held, "{id}");
        assert!(l.rows()[i].why.contains(why), "{id}: {}", l.rows()[i].why);
        assert!(l.texts(i, None).1.contains(why), "{id}: {}", l.texts(i, None).1);
        assert!(super::tab::row_of(&l, i, None).held, "{id}: the list's line says so");
        assert_eq!(l.start_failed(i), id != "local/original", "{id}: the start counts a mod that did not load once");
    }
    assert!(l.rebuild_needed().is_empty(), "the same build again changes nothing: {:?}", l.rebuild_needed());
    assert!(l.loads("local/other"), "the mod that stayed");
    // (off: nothing to say)
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"local/emu","on":false},{"id":"a/code","on":false}]}"#);
    let l = start(&disk);
    assert!(["a/code", "local/emu"].iter().all(|id| !l.start_failed(l.row(id).unwrap())));
}

/// A scratch folder on the real disk (the builder's half of a test reads with `std::fs`).
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("api-loader-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_mods_stamp_is_the_builders() {
    let d = scratch("stamp");
    let put = |rel: &str, bytes: &[u8]| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    // (a launcher profile: a sites mod and a manifest mod with sites and ExeFS patches, both accepted; one not accepted;
    // two mods of the emulators' layout, one with ExeFS patches and a code module: the builder stamps and builds
    // manifest mods alone, so neither is in either stamp)
    put("mods/a/sites/mod.toml", script_mod("a/sites", "\"hooks.unsafe\"").as_bytes());
    put("mods/a/sites/sites.toml", b"format = 1\n");
    put("mods/a/code/mod.toml", script_mod("a/code", "\"hooks.unsafe\",\"exefs\"").as_bytes());
    put("mods/a/code/sites.toml", b"format = 1\n# code\n");
    put("mods/a/code/exefs/E0.ips", b"PATCHEOF");
    put("mods/b/asks/mod.toml", script_mod("b/asks", "\"hooks.unsafe\"").as_bytes());
    put("mods/b/asks/sites.toml", b"format = 1\n# asks\n");
    put("mods/files/romfs/x.bin", b"x");
    put("mods/emu/exefs/E1.ips", b"PATCHEOF");
    put("mods/emu/exefs/subsdk9", b"module");
    let hash = |files: &[(&str, &[u8])]| {
        code_hash(&files.iter().map(|(n, b)| ((*n).to_owned(), b.to_vec())).collect::<Vec<_>>())
    };
    let sites = hash(&[("sites.toml", b"format = 1\n")]);
    let code = hash(&[("exefs/E0.ips", b"PATCHEOF"), ("sites.toml", b"format = 1\n# code\n")]);
    put(
        "trust.json",
        format!(
            r#"{{"mods":[{{"id":"a/sites","from":"{}","accepted":"{sites}"}},{{"id":"a/code","from":"{}","accepted":"{code}"}}]}}"#,
            fs_from(&d.join("mods/a/sites")),
            fs_from(&d.join("mods/a/code"))
        )
        .as_bytes(),
    );
    put("profile.json", br#"{"v":1,"mods":[{"id":"a/code","on":true},{"id":"a/sites","on":false}]}"#);
    let game = || {
        let mut l = Loader::new(LoaderConfig {
            disk: Arc::new(crate::disk::OsDisk),
            game_dir: d.clone(),
            profile: Some(d.clone()),
            cache_dir: d.join("modcache"),
            ..config(&Arc::new(MemDisk::new()), &[])
        });
        l.scan();
        l.mods_stamp()
    };
    let builder = || game_files::code_mods::current_stamp(&d, Some(&d), None);
    let s = game();
    assert_eq!(s, builder(), "the game's stamp and the builder's");
    let ids: Vec<&str> = s.mods.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["a/code", "a/sites"], "{s:?}");
    // (switched: the sites mod on, the code mod off: still the same on both sides)
    put("profile.json", br#"{"v":1,"mods":[{"id":"a/code","on":false},{"id":"a/sites","on":true}]}"#);
    let off = game();
    assert_eq!(off, builder());
    assert_eq!(mods_stamp::compare(&s, &off), [mods_stamp::Change::Changed("a/code".into())], "its patches left out");
    std::fs::remove_dir_all(&d).unwrap();
}

/// The scratch folder of [`the_mods_stamp_is_the_builders_for_a_package_and_a_store_pin`]: a profile and a mod store
/// (the loader's switch is a plain fn, so the store's place is a static).
fn code_store() -> &'static PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| scratch("stamp-sources"))
}

fn code_store_switch(name: &str) -> Option<String> {
    (name == crate::store_disk::SWITCH).then(|| code_store().join("store").to_string_lossy().into_owned())
}

/// B9: a packaged mod and a store pin with their own sites are the game's mods with code, so the builder must find
/// them too: both stamps hold them, and agree.
#[test]
fn the_mods_stamp_is_the_builders_for_a_package_and_a_store_pin() {
    let d = code_store().clone();
    let put = |rel: &str, bytes: &[u8]| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    let packed = script_mod("a/packed", "\"hooks.unsafe\"");
    let zip = code_mods::testkit::zip_stored(&[
        ("mod.toml", packed.as_bytes()),
        ("main.js", b""),
        ("sites.toml", b"format = 1\n# packed\n"),
    ]);
    put("mods/packed.lsmod", &zip);
    let store = d.join("store");
    let stored = script_mod("a/stored", "\"hooks.unsafe\",\"exefs\"");
    let input = |p: &str, b: &[u8]| mod_store::Input { path: p.into(), data: mod_store::Data::Bytes(b.to_vec()) };
    let meta = mod_store::Meta {
        id: "a/stored".into(),
        version: "1.0.0".into(),
        source: mod_store::Source::default(),
        expected: None,
    };
    let rec = mod_store::Store::at(&store)
        .put(
            &meta,
            vec![
                input("mod.toml", stored.as_bytes()),
                input("main.js", b""),
                input("sites.toml", b"format = 1\n# stored\n"),
                input("exefs/S0.ips", b"PATCHEOF"),
            ],
            std::time::SystemTime::UNIX_EPOCH,
        )
        .unwrap();
    put(
        "profile.json",
        format!(r#"{{"v":1,"mods":[{{"id":"a/stored","version":"1.0.0","hash":"{}","on":true}}]}}"#, rec.hash)
            .as_bytes(),
    );
    let hash = |files: &[(&str, &[u8])]| {
        code_hash(&files.iter().map(|(n, b)| ((*n).to_owned(), b.to_vec())).collect::<Vec<_>>())
    };
    let p = hash(&[("sites.toml", b"format = 1\n# packed\n")]);
    let st = hash(&[("exefs/S0.ips", b"PATCHEOF"), ("sites.toml", b"format = 1\n# stored\n")]);
    put(
        "trust.json",
        format!(
            r#"{{"mods":[{{"id":"a/packed","from":"{}","accepted":"{p}"}},{{"id":"a/stored","from":"{}","accepted":"{st}"}}]}}"#,
            code_mods::from_content(&code_mods::InFiles(
                &mod_store::PackageFiles::open(&d.join("mods/packed.lsmod"), None).unwrap()
            )),
            code_mods::from_source("a/stored", &rec.source.url)
        )
        .as_bytes(),
    );
    let mut l = Loader::new(LoaderConfig {
        disk: Arc::new(crate::store_disk::StoreDisk::new(Arc::new(crate::disk::OsDisk), &store)),
        packages: Arc::new(crate::loader::ArchivePackages),
        game_dir: d.clone(),
        profile: Some(d.clone()),
        cache_dir: d.join("modcache"),
        switch: code_store_switch,
        ..config(&Arc::new(MemDisk::new()), &[])
    });
    l.scan();
    let game = l.mods_stamp();
    let builder = game_files::code_mods::current_stamp(&d, Some(&d), Some(&store));
    let ids: Vec<&str> = game.mods.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["a/stored", "a/packed"], "{game:?}");
    assert_eq!(game, builder, "the game's stamp and the builder's");
    // (and the build takes both mods' sites)
    let sites: Vec<String> =
        game_files::code_mods::ordered(Some(&d), Some(&store), &game_files::code_mods::Choices::read(Some(&d)))
            .into_iter()
            .filter(|m| m.files.iter().any(|(n, _)| n == "sites.toml"))
            .map(|m| m.id)
            .collect();
    assert_eq!(sites, ["a/stored", "a/packed"]);
    std::fs::remove_dir_all(&d).unwrap();
}

/// A loader started over `disk`, with the frames that take the tab's edits run by `edits`.
fn started(disk: &Arc<MemDisk>, edits: &[Edit]) -> Loader {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    for e in edits {
        l.tab().edit(e.clone());
        l.frame(&main, &mut services, &mut s);
    }
    l
}

#[test]
fn the_mods_tab_asks_for_a_restart_through_the_builder_only_for_code_that_waits_for_a_build() {
    let disk = Arc::new(MemDisk::new());
    // (code patches the build left out while the mod was off; a data-only mod built in behind a switch; a sites mod
    // accepted and built in; one not accepted yet)
    disk.put("/p/mods/code/exefs/C0.ips", "PATCHEOF");
    disk.put("/p/mods/data/exefs/D0.ips", "DATA");
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", "\"hooks.unsafe\""));
    disk.put("/p/mods/a/hook/sites.toml", "format = 1\n");
    disk.put("/p/mods/a/ask/mod.toml", script_mod("a/ask", ""));
    disk.put("/p/mods/a/ask/sites.toml", "format = 2\n");
    let hook = code_hash(&[("sites.toml".into(), b"format = 1\n".to_vec())]);
    let from = disk_from(&*disk, "/p/mods/a/hook");
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/hook\",\"from\":\"{from}\",\"accepted\":\"{hook}\"}}]}}"),
    );
    disk.put(
        "/g/mod_sites.txt",
        format!("# mod_sites.txt 2: test\na/hook\t{hook}\tone\t3\tworker\tevent\tafter\t0\t-\t-\t-\t\n"),
    );
    // (and code patches built in behind a switch, their mod off: the build translated their functions both ways)
    disk.put("/p/mods/swcode/exefs/S0.ips", "SWCODE");
    disk.put(
        "/g/exefs_patches.txt",
        format!(
            "# test\nlocal/data\tD0.ips\t{:08x}\tdata\tswitch 0\nlocal/swcode\tS0.ips\t{:08x}\tcode\tswitch 1\n",
            fnv32(b"DATA"),
            fnv32(b"SWCODE")
        ),
    );
    // (each start from this list: the tab writes its edits into it)
    let list = "{\"mods\":[{\"id\":\"local/code\",\"on\":false},{\"id\":\"local/data\",\"on\":true},\
         {\"id\":\"a/hook\",\"on\":true},{\"id\":\"a/ask\",\"on\":true},\
         {\"id\":\"local/swcode\",\"on\":false}]}";
    let started = |edits: &[Edit]| {
        disk.put("/p/profile.json", list);
        started(&disk, edits)
    };
    let l = started(&[]);
    assert!(l.rebuild_needed().is_empty() && l.changed() == 0, "{:?}", l.rebuild_needed());
    let switch = |id: &str, on: bool| Edit::Switch { id: id.into(), on };
    // (a switch, a sites mod, a code mod behind a switch: a restart, but no build)
    let l = started(&[switch("local/data", false), switch("a/hook", false), switch("local/swcode", true)]);
    assert!(l.rebuild_needed().is_empty(), "{:?}", l.rebuild_needed());
    assert_ne!(l.changed(), 0, "the restart question");
    // (code patches turned on: they wait for the player's yes, and then for a build)
    let l = started(&[switch("local/code", true)]);
    assert!(l.rebuild_needed().is_empty(), "{:?}", l.rebuild_needed());
    let l = started(&[switch("local/code", true), Edit::Accept { id: "local/code".into() }]);
    assert_eq!(l.rebuild_needed(), ["local/code"]);
    assert_ne!(l.changed(), 0, "the restart question");
    assert_eq!(l.tab().snapshot(false).rebuild, ["local/code"]);
    // (a mod's code accepted: it waits for a build, and the restart is asked though no switch moved)
    let l = started(&[Edit::Accept { id: "a/ask".into() }]);
    let ask = &l.rows()[l.row("a/ask").unwrap()];
    assert_eq!(l.rebuild_needed(), ["a/ask"], "{} {} {}", ask.enabled, ask.asks, ask.waits_build);
    assert_ne!(l.changed(), 0);
}

/// A folder that brings cheats names its folder in the tab (what the cheats system mod lists its cheats under), so its
/// page lists them; a folder without, and a manifest mod, name none.
#[test]
fn a_folder_with_cheats_names_its_folder_for_its_page() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/infinite/cheats/0123456789abcdef.txt", "[Rupees]\n");
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", ""));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let snap = l.tab().snapshot(false);
    let folder = |id: &str| snap.rows.iter().find(|r| r.id == id).map(|r| r.cheats_folder.clone());
    assert_eq!(folder("local/infinite").as_deref(), Some("infinite"));
    assert_eq!(folder("local/grass").as_deref(), Some(""));
    assert_eq!(folder("a/hud").as_deref(), Some(""));
}

#[test]
fn a_mods_code_is_named_by_what_it_has() {
    let f = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(code_parts(&f(&["exefs/E0.ips"]), false), "ExeFS patches", "no hook sites named for patches alone");
    assert_eq!(code_parts(&f(&["sites.toml"]), false), "hook sites (sites.toml)");
    assert_eq!(
        code_parts(&f(&["exefs/E0.ips", "sites.toml"]), true),
        "hook sites (sites.toml), ExeFS patches, code modules"
    );
}

/// The Mods tab's "Has" row lists what the mod has, never its name and version again (the description's).
#[test]
fn the_has_row_lists_what_the_mod_has() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hud/mod.toml", script_mod("a/hud", ""));
    disk.put("/p/mods/a/hud/romfs/x.bin", "x");
    disk.put("/p/mods/a/hud/sites.toml", "format = 1\n");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let i = l.row("a/hud").unwrap();
    let (has, _) = l.texts(i, None);
    assert!(has.contains("Has: a script (main.js), hook sites (sites.toml), RomFS files"), "{has}");
    assert!(!has.contains("1.0.0"), "{has}");
}

/// A confined game with no builder channel cannot keep a yes to a mod's code: the warning says where to accept it,
/// and the Mods tab's Accept keeps nothing.
#[test]
fn a_confined_game_sends_the_player_elsewhere_to_accept_code() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/hook/mod.toml", script_mod("a/hook", "\"hooks.unsafe\""));
    disk.put("/p/mods/a/hook/sites.toml", "format = 1\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/hook\",\"on\":true}]}");
    let mut cfg = config(&disk, &[]);
    cfg.sandboxed = confined;
    let mut l = Loader::new(cfg);
    l.scan();
    assert!(!l.accepts_here());
    let row = l.tab().snapshot(false).rows.iter().find(|r| r.id == "a/hook").unwrap().clone();
    assert!(row.warning.ends_with(ACCEPT_ELSEWHERE), "{}", row.warning);
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    l.accept(&mut services, "a/hook");
    assert!(disk.get("/p/trust.json").is_none(), "nothing kept");
    assert!(l.rows()[l.row("a/hook").unwrap()].asks, "still asks");
    assert!(services.perms.borrow().granted("a/hook").iter().next().is_none(), "nor its unsafe tier granted");
}

/// The tests' mod store (a real folder: the store is files), made once for the process: `owner/pinned` at 1.2.0 and
/// 1.3.0, each with a script.
fn pin_store() -> &'static (PathBuf, String, String) {
    static STORE: std::sync::OnceLock<(PathBuf, String, String)> = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/tmp")
            .join(format!("api-loader-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |v: &str| {
            let man = script_mod("owner/pinned", "").replace("1.0.0", v);
            let inputs = vec![
                mod_store::Input { path: "mod.toml".into(), data: mod_store::Data::Bytes(man.into_bytes()) },
                mod_store::Input { path: "main.js".into(), data: mod_store::Data::Bytes(v.as_bytes().to_vec()) },
            ];
            let meta = mod_store::Meta {
                id: "owner/pinned".into(),
                version: v.into(),
                source: mod_store::Source { url: "https://example.invalid/r.json".into(), ..Default::default() },
                expected: None,
            };
            mod_store::Store::at(&dir).put(&meta, inputs, std::time::SystemTime::now()).expect("put").hash
        };
        let (a, b) = (put("1.2.0"), put("1.3.0"));
        (dir, a, b)
    })
}

fn pin_switch(name: &str) -> Option<String> {
    (name == crate::store_disk::SWITCH).then(|| pin_store().0.to_string_lossy().into_owned())
}

fn pinned_profile(version: &str, hash: &str) -> String {
    format!(
        "{{\"v\": 1, \"mods\": [{{\"id\": \"owner/pinned\", \"version\": \"{version}\", \"hash\": \"{hash}\", \"on\": true}}, \
         {{\"id\": \"a/dev\", \"path\": \"mods/a/dev\", \"on\": true}}]}}"
    )
}

/// A mod from the store never changes (a new version is a new pin), so the watch leaves it out; a folder mod is
/// watched as before. The builder's `profile_changed` then brings a pin moved to another version: the restart that
/// loads it is offered.
#[test]
fn store_pins_are_not_watched_and_profile_changed_offers_the_new_pin() {
    let (store, v12, v13) = pin_store();
    let mem = Arc::new(MemDisk::new());
    mem.put("/p/mods/a/dev/mod.toml", script_mod("a/dev", ""));
    mem.put("/p/mods/a/dev/main.js", "");
    mem.put("/p/profile.json", pinned_profile("1.2.0", v12));
    let disk: Arc<dyn Disk> = Arc::new(crate::store_disk::StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, store));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut cfg = config(&mem, &[]);
    cfg.disk = disk;
    cfg.switch = pin_switch;
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut scripts = Scripts::default();
    l.frame(&main, &mut services, &mut scripts);
    assert!(scripts.started.contains(&"owner/pinned".to_owned()), "{:?}", scripts.started);
    assert!(l.pinned(&l.rows()[l.row("owner/pinned").unwrap()].path), "its row is a pin");
    assert!(!l.watch.has("owner/pinned"), "a store pin is not");
    assert_eq!(l.tab().snapshot(false).changed, 0);

    // (the builder updated it: the profile pins 1.3.0 now)
    mem.put("/p/profile.json", pinned_profile("1.3.0", v13));
    l.tab().edit(Edit::ProfileChanged);
    l.frame(&main, &mut services, &mut scripts);
    assert_eq!(l.profile_moved, ["owner/pinned"]);
    assert_ne!(l.tab().snapshot(false).changed, 0, "the restart that loads it is offered");
    assert_eq!(mem.text("/p/profile.json").unwrap(), pinned_profile("1.3.0", v13), "nothing written back");

    // (and a switch the builder changed is the row's)
    mem.put(
        "/p/profile.json",
        pinned_profile("1.3.0", v13).replace("\"mods/a/dev\", \"on\": true", "\"mods/a/dev\", \"on\": false"),
    );
    l.tab().edit(Edit::ProfileChanged);
    l.frame(&main, &mut services, &mut scripts);
    assert!(!l.rows()[l.row("a/dev").unwrap()].enabled);
}

/// A disk as the sandbox leaves the profile's `profile.json`: written in place only (a file moved over it would lose
/// the rule that names it, so no stand-in can be made beside it).
struct InPlaceOnly(Arc<MemDisk>);

impl Disk for InPlaceOnly {
    fn read(&self, path: &Path, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
        self.0.read(path, limit)
    }
    fn read_inside(&self, root: &Path, rel: &str, limit: usize) -> Result<Vec<u8>, crate::disk::DiskError> {
        self.0.read_inside(root, rel, limit)
    }
    fn list(&self, dir: &Path) -> Option<Vec<crate::disk::Entry>> {
        self.0.list(dir)
    }
    fn kind(&self, path: &Path) -> Option<EntryKind> {
        self.0.kind(path)
    }
    fn write_atomic(&self, path: &Path, data: &[u8]) -> bool {
        !path.ends_with("profile.json") && self.0.write_atomic(path, data)
    }
    fn write_in_place(&self, path: &Path, data: &[u8]) -> bool {
        self.0.write_in_place(path, data)
    }
    fn rename(&self, from: &Path, to: &Path) -> bool {
        self.0.rename(from, to)
    }
    fn link(&self, from: &Path, to: &Path) -> bool {
        self.0.link(from, to)
    }
    fn remove_file(&self, path: &Path) -> bool {
        self.0.remove_file(path)
    }
    fn remove_dir(&self, path: &Path) -> bool {
        self.0.remove_dir(path)
    }
    fn sync_dir(&self, path: &Path) {
        self.0.sync_dir(path);
    }
    fn make_dirs(&self, path: &Path) -> bool {
        self.0.make_dirs(path)
    }
    fn edit_lock(&self, profile: &Path) -> Option<EditLock> {
        self.0.edit_lock(profile)
    }
    fn file_lock(&self, path: &Path, alone: bool) -> Locking {
        self.0.file_lock(path, alone)
    }
}

/// The Mods tab's switch of a mod is kept in the profile's `profile.json`, on and off, written in place (a confined
/// game's rule names the file: a stand-in moved over it was refused, and the switch never reached the file).
#[test]
fn the_tabs_switch_reaches_the_profile_written_in_place() {
    let mem = Arc::new(MemDisk::new());
    files_mod(&mem, "code-same");
    mem.put(
        "/p/profile.json",
        "{\"v\": 1, \"mods\": [{\"id\": \"local/code-same\", \"path\": \"mods/code-same\", \"on\": false}]}",
    );
    let disk: Arc<dyn Disk> = Arc::new(InPlaceOnly(Arc::clone(&mem)));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut l = Loader::new(LoaderConfig { disk, ..config(&mem, &[]) });
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for on in [true, false, true] {
        l.tab().edit(Edit::Switch { id: "local/code-same".into(), on });
        l.frame(&main, &mut services, &mut s);
        let text = mem.text("/p/profile.json").unwrap();
        assert!(text.contains(&format!("\"on\": {on}")), "{on}: {text}");
    }
    // (its own write is no change from outside: nothing to apply)
    let now = ModsList::parse(mem.text("/p/profile.json").unwrap().as_bytes()).unwrap();
    assert_eq!(l.list_switches(&now), (Vec::new(), Vec::new()));
}

#[test]
fn a_folder_named_off_is_left_out_and_said() {
    let disk = Arc::new(MemDisk::new());
    files_mod(&disk, "a");
    files_mod(&disk, "-b");
    files_mod(&disk, "_c");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.rows().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["local/a"]);
    let skipped: Vec<&str> = l.skipped().iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(skipped, ["-b", "_c"]);
    assert!(l.skipped()[0].1.contains("starts with -"));
}

/// A stop by 3 faults, the last at `at`, as the runtime's reap gives it.
fn faults_stop(at: &str, what: &str) -> crate::script::Stop {
    crate::script::Stop {
        why: format!("stopped after 3 faults in a minute; the last, in {at}: {what}"),
        faults: Some(crate::script::FaultStop { count: 3, at: at.into(), what: what.into() }),
    }
}

/// A built-in script mod (system/menu, `always`) at the folder the program's embedded copies are read at.
fn system_menu(disk: &Arc<MemDisk>) -> LoaderConfig {
    disk.put("/g/system_mods/menu/mod.toml", script_mod("system/menu", ""));
    disk.put("/g/system_mods/menu/main.js", "");
    disk.make_dirs(Path::new("/p"));
    let sha = "0".repeat(64);
    let mut cfg = config(disk, &[]);
    cfg.system_table = SystemTable {
        mods: vec![crate::system::SystemEntry {
            name: "menu".into(),
            sha256: sha.into(),
            on: true,
            always: true,
            required: false,
        }]
        .into(),
        ipc: Vec::new().into(),
    };
    cfg
}

#[test]
fn a_built_in_mod_stopped_by_its_faults_starts_again_once_after_a_pause_then_stays_stopped() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(system_menu(&disk));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let i = l.row("system/menu").expect("its row");
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    let fault_out = |s: &mut Scripts| {
        s.faulted.push("system/menu".into());
        s.reap.push((ModId::new("system/menu"), faults_stop("longshot/ui flush", "it ran 5.7 ms of CPU")));
    };
    // (its faults stop it: stopped, and started again by itself once the pause is over, not before)
    fault_out(&mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Stopped);
    host_sys::fake::advance(SYSTEM_RESTART_NS - 1_000_000_000);
    l.frame(&main, &mut services, &mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Stopped, "still in its pause");
    host_sys::fake::advance(1_000_000_000);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert_eq!(s.started, ["system/menu", "system/menu"]);
    let lines: Vec<String> = host_sys::fake::log_lines().into_iter().map(|(_, t)| t).collect();
    assert!(
        lines.iter().any(|t| t.contains("system/menu: a built-in mod stopped by its faults: it starts again")),
        "{lines:?}"
    );
    // (stopped by its faults again inside cooldown: stays stopped during cooldown, then recovers once cooldown elapses)
    fault_out(&mut s);
    l.frame(&main, &mut services, &mut s);
    host_sys::fake::advance(10 * SYSTEM_RESTART_NS);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[i].state, State::Stopped);
    assert!(l.rows()[i].why.starts_with("stopped after 3 faults"), "{}", l.rows()[i].why);
    assert_eq!(l.rows()[i].fault_stop.as_ref().map(|f| (f.count, f.at.as_str())), Some((3, "longshot/ui flush")));
    assert_eq!(s.started.len(), 2, "still inside the 60 s cooldown");
    host_sys::fake::advance(SYSTEM_RESTART_COOLDOWN_NS - 10 * SYSTEM_RESTART_NS);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[i].state, State::Running, "recovers once cooldown elapses: {}", l.rows()[i].why);
    assert_eq!(s.started.len(), 3, "restarted after cooldown");

    // (manual restart while a retry timer is pending clears the obsolete timer)
    fault_out(&mut s);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Stopped);
    assert!(l.restart("system/menu"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[i].state, State::Running, "manual restart recovered it");
    assert_eq!(s.started.len(), 4);
    host_sys::fake::advance(SYSTEM_RESTART_COOLDOWN_NS);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(s.started.len(), 4, "no spurious extra restart from cleared timer");
}

fn system_mods_dir(name: &str) -> Option<String> {
    (name == crate::system::DIR_SWITCH).then(|| "/src/mods".to_owned())
}

#[test]
fn the_system_mods_dir_switch_runs_the_sources_and_watches_them_for_reload() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let mut cfg = system_menu(&disk);
    cfg.switch = system_mods_dir;
    // (the checkout's sources, edited since the build: they hash to another tree than the table's)
    disk.put("/src/mods/menu/mod.toml", script_mod("system/menu", ""));
    disk.put("/src/mods/menu/main.js", "edited");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let i = l.row("system/menu").expect("its row");
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert_eq!(l.control_row("system/menu").unwrap().root, Path::new("/src/mods/menu"), "the switch's folder");
    assert!(l.watch().has("system/menu"), "watched as a folder mod");
    // (a reload as a folder mod's: stopped, and started again the next frame from the same folder)
    s.calls.clear();
    assert_eq!(l.watch().request("system/menu"), Ok(()));
    l.frame(&main, &mut services, &mut s);
    assert_eq!(
        s.calls,
        ["check system/menu", "fire dev.reloading system/menu", "take system/menu", "stop system/menu"]
    );
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[i].state, State::Running, "{}", l.rows()[i].why);
    assert_eq!(s.started, ["system/menu", "system/menu"]);
}

#[test]
fn with_no_profile_the_system_mods_dir_is_what_the_watch_covers() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let mut cfg = system_menu(&disk);
    cfg.switch = system_mods_dir;
    cfg.profile = None;
    disk.put("/src/mods/menu/mod.toml", script_mod("system/menu", ""));
    disk.put("/src/mods/menu/main.js", "edited");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("system/menu").unwrap()].state, State::Running);
    assert_eq!(l.watch_root(), Some(PathBuf::from("/src/mods")), "watched with no profile");
    assert!(l.watch().has("system/menu"));
    // (with no profile and the installed copies, nothing is watched)
    let disk = Arc::new(MemDisk::new());
    let mut cfg = system_menu(&disk);
    cfg.profile = None;
    let l = Loader::new(cfg);
    assert_eq!(l.watch_root(), None);
}

#[test]
fn installed_system_mods_are_not_watched() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(system_menu(&disk));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("system/menu").unwrap()].state, State::Running);
    assert!(!l.watch().has("system/menu"));
}

#[test]
fn a_players_mod_stopped_by_its_faults_stays_stopped() {
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    let (main, mut services, mut l, mut s) = running_hud(&disk);
    s.faulted.push("a/hud".into());
    s.reap.push((ModId::new("a/hud"), faults_stop("the frame", "x")));
    l.frame(&main, &mut services, &mut s);
    host_sys::fake::advance(10 * SYSTEM_RESTART_NS);
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[l.row("a/hud").unwrap()].state, State::Stopped);
    assert_eq!(s.started, ["a/hud"]);
}

/// A mod of the unsafe tier is not labelled in its row's words (its permissions, and what each lets it do, are asked
/// about and listed on their own).
#[test]
fn an_unsafe_mods_row_has_no_label() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/mem/mod.toml", script_mod("a/mem", "\"memory.write\""));
    disk.put("/p/mods/a/mem/main.js", "");
    profile(&disk, &[("a/mem", true)]);
    let (_main, _services, l, _s) = running_looks(&disk);
    let detail = l.texts(l.row("a/mem").expect("a row"), None).0;
    assert_eq!(detail, "Has: a script (main.js). Permissions: memory.write.");
}

// ---- Menu themes

#[test]
fn the_loading_mods_themes_are_published_and_a_saved_file_is_taken_in() {
    let _g = crate::themes::TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    let disk = Arc::new(MemDisk::new());
    disk.put(
        "/p/mods/a/night/mod.toml",
        "id = \"a/night\"\nname = \"Night\"\nversion = \"1.0.0\"\nthemes = [\"themes/midnight.theme.toml\"]\n",
    );
    disk.put("/p/mods/a/night/themes/midnight.theme.toml", "name = \"Midnight\"\n[sizes]\nrow = 40\n");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/night\",\"on\":true}]}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    l.publish_themes();
    let row = |n| crate::themes::get(n).size(game_ui::style::SizeToken::Row);
    assert_eq!(crate::themes::added_names(), ["Midnight"]);
    assert_eq!(crate::themes::value_of("a/night:midnight"), 3);
    assert_eq!(row(3), 40.0);
    assert!(!l.themes_frame(1_000_000_000), "nothing changed");
    // (a save that is no theme: the values before stay)
    disk.put("/p/mods/a/night/themes/midnight.theme.toml", "name = \"Midnight\"\n[sizes]\nrow = 1\n");
    assert!(!l.themes_frame(2_000_000_000));
    assert_eq!(row(3), 40.0);
    disk.put("/p/mods/a/night/themes/midnight.theme.toml", "name = \"Midnight 2\"\n[sizes]\nrow = 64\n\n");
    assert!(!l.themes_frame(2_100_000_000), "not looked at again so soon");
    assert!(l.themes_frame(3_000_000_000));
    assert_eq!((row(3), crate::themes::added_names()), (64.0, vec!["Midnight 2".to_owned()]));
    crate::themes::publish(crate::themes::Themes::default());
}

/// A mod folder of Menu themes alone, with one theme, `Midnight`.
fn theme_mod(disk: &MemDisk, id: &str) {
    let manifest =
        format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nthemes = [\"themes/midnight.theme.toml\"]\n");
    disk.put(format!("/p/mods/{id}/mod.toml"), manifest);
    disk.put(format!("/p/mods/{id}/themes/midnight.theme.toml"), "name = \"Midnight\"\n");
}

/// A loader run for two frames over `disk`, its themes published first, as the game's start does.
fn running_themes(disk: &Arc<MemDisk>) -> (MainThread, Services, Loader, Scripts) {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(disk, &[]));
    l.scan();
    l.publish_themes();
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    (main, services, l, s)
}

#[test]
fn a_themes_mod_added_while_the_game_runs_is_switched_at_once_and_leaves_with_its_folder() {
    let _g = crate::themes::TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    crate::themes::publish(crate::themes::Themes::default());
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_themes(&disk);
    theme_mod(&disk, "a/night");
    changed_now(&mut l, &main, &mut services, &mut s);
    let r = row(&l, "a/night");
    assert!(r.live && !r.enabled, "off, as a start would have it: {}", r.why);
    assert_ne!(r.state, State::Held);
    assert_eq!(l.changed(), 0, "no restart offered");
    assert!(crate::themes::added_names().is_empty());
    // (the player's choice of it, kept in the settings by its key: Modern dark while the mod is off)
    assert_eq!(crate::themes::value_of("a/night:midnight"), 0);
    switch(&mut l, &main, &mut services, &mut s, "a/night", true);
    assert_eq!(crate::themes::added_names(), ["Midnight"]);
    assert_eq!(crate::themes::value_of("a/night:midnight"), 3);
    assert!(note(&l, "a/night").contains("Menu theme row"), "{}", note(&l, "a/night"));
    assert_eq!(l.changed(), 0);
    switch(&mut l, &main, &mut services, &mut s, "a/night", false);
    assert!(crate::themes::added_names().is_empty());
    assert_eq!(crate::themes::value_of("a/night:midnight"), 0);
    assert_eq!(l.changed(), 0);
    switch(&mut l, &main, &mut services, &mut s, "a/night", true);
    assert_eq!(crate::themes::value_of("a/night:midnight"), 3, "chosen again");
    remove_tree(&disk, Path::new("/p/mods/a/night"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty(), "{:?}", ids(&l));
    assert!(crate::themes::added_names().is_empty());
    assert_eq!(l.changed(), 0);
    // (and back again: its switch is the profile's)
    theme_mod(&disk, "a/night");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(row(&l, "a/night").enabled);
    assert_eq!(crate::themes::added_names(), ["Midnight"]);
    assert_eq!(l.changed(), 0);
    crate::themes::publish(crate::themes::Themes::default());
}

/// A themes mod that was here at the start is switched at once too; one that also brings presets joins as well, and one
/// that brings cheats still waits for a start.
#[test]
fn a_themes_mod_of_the_start_is_switched_while_the_game_runs() {
    let _g = crate::themes::TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    crate::themes::publish(crate::themes::Themes::default());
    let disk = Arc::new(MemDisk::new());
    theme_mod(&disk, "a/night");
    profile(&disk, &[("a/night", true)]);
    let (main, mut services, mut l, mut s) = running_themes(&disk);
    assert!(row(&l, "a/night").live);
    assert_eq!(crate::themes::added_names(), ["Midnight"]);
    switch(&mut l, &main, &mut services, &mut s, "a/night", false);
    assert!(crate::themes::added_names().is_empty());
    assert_eq!(l.changed(), 0);
    looks_mod(&disk, "a/both");
    disk.put(
        "/p/mods/a/both/mod.toml",
        "id = \"a/both\"\nname = \"Both\"\nversion = \"1.0.0\"\napi = \"0.3\"\npermissions = [\"gfx.shader\"]\n\
         themes = [\"day.theme.toml\"]\n",
    );
    disk.put("/p/mods/a/both/day.theme.toml", "name = \"Day\"\n");
    theme_mod(&disk, "a/files");
    disk.put("/p/mods/a/files/cheats/x.txt", "x");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(row(&l, "a/both").live, "{}", row(&l, "a/both").why);
    assert_eq!(row(&l, "a/files").state, State::Held);
    assert_ne!(l.changed(), 0, "the one with cheats offers the restart");
    switch(&mut l, &main, &mut services, &mut s, "a/both", true);
    assert_eq!(crate::themes::added_names(), ["Day"], "the held one's theme is not given");
    assert_eq!(gives(&mut l), ["a/both"]);
    crate::themes::publish(crate::themes::Themes::default());
}

// ---- mods added and removed while the game runs (arrive.rs)

/// A mod added while the game runs, granted, taken away and added again as an update: the update's first unsafe grant
/// takes over the first copy's entry, which the file named when the update was bound (never taken as a replacement's
/// and dropped, to be asked again at every start).
#[test]
fn a_grant_for_a_copy_joined_while_the_game_runs_takes_over_the_entry_it_was_bound_with() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[("a/peek", true)]);
    disk.put("/p/trust.json", "{\"mods\":[]}");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    let dir = "/p/mods/a/peek";
    let put = |disk: &MemDisk, body: &str| {
        disk.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
        disk.put(format!("{dir}/main.js"), body);
    };
    let granted = |disk: &MemDisk| trust_entry(disk, "a/peek", dir).1;
    let grant = |l: &mut Loader, services: &mut Services, s: &mut Scripts, disk: &MemDisk| {
        l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: true });
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while granted(disk).as_deref() != Some("[\"memory.read\"]") && std::time::Instant::now() < until {
            l.frame(&main, services, s);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        for _ in 0..5 {
            l.frame(&main, services, s);
        }
    };
    put(&disk, "// one");
    changed_now(&mut l, &main, &mut services, &mut s);
    grant(&mut l, &mut services, &mut s, &disk);
    assert_eq!(granted(&disk).as_deref(), Some("[\"memory.read\"]"), "the first copy granted");
    remove_tree(&disk, Path::new(dir));
    changed_now(&mut l, &main, &mut services, &mut s);
    put(&disk, "// two");
    changed_now(&mut l, &main, &mut services, &mut s);
    grant(&mut l, &mut services, &mut s, &disk);
    assert_eq!(
        granted(&disk).as_deref(),
        Some("[\"memory.read\"]"),
        "the update's entry, granted: {:?}",
        disk.text("/p/trust.json")
    );
    // (and back to the first copy: the file names the update now, so its grant is made again, not taken as asked
    // already from the first time)
    remove_tree(&disk, Path::new(dir));
    changed_now(&mut l, &main, &mut services, &mut s);
    put(&disk, "// one");
    changed_now(&mut l, &main, &mut services, &mut s);
    grant(&mut l, &mut services, &mut s, &disk);
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(
        granted(&disk).as_deref(),
        Some("[\"memory.read\"]"),
        "the first copy's entry again, granted: {:?}",
        disk.text("/p/trust.json")
    );
}

/// A mod taken away and put back while the revocation of its unsafe grant is part way through its write does not have
/// the grant again (BeanBot's L17): the loader's view of the file, kept from before the write, still names it, but the
/// change on its way is what the mod has, before the answer and after.
#[test]
fn a_mod_rejoining_while_its_revocation_is_part_way_has_no_grant() {
    let mem = Arc::new(MemDisk::new());
    profile(&mem, &[("a/peek", true)]);
    let dir = "/p/mods/a/peek";
    let put = |mem: &MemDisk| {
        mem.put(format!("{dir}/mod.toml"), script_mod("a/peek", "\"memory.read\""));
        mem.put(format!("{dir}/main.js"), "");
    };
    put(&mem);
    mem.put(
        "/p/trust.json",
        format!(
            "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{}\",\"granted\":[\"memory.read\"]}}]}}",
            disk_from(&*mem, dir)
        ),
    );
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.scan();
    let _ = l.reshade_packs(&[]);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    let has = |services: &Services| services.perms.borrow().has("a/peek", "memory.read");
    assert!(has(&services), "granted at the start");
    // (the grant taken back: its write held part way, the file torn)
    locks.tear_at.store(1, std::sync::atomic::Ordering::Relaxed);
    locks.tear_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    wait_until(|| locks.torn.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!has(&services), "taken back");
    // (the same copy taken away and put back meanwhile)
    remove_tree(&mem, Path::new(dir));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.row("a/peek").is_none(), "taken away");
    put(&mem);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.row("a/peek").is_some(), "back");
    assert!(!has(&services), "not granted again while its revocation is on its way");
    // (the write done, and answered)
    locks.tear_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
        l.frame(&main, &mut services, &mut s);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(l.trust_queued.is_empty(), "answered");
    assert!(!has(&services), "not granted after the answer either");
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(trust_entry(&mem, "a/peek", dir).1.as_deref(), Some("[]"), "{:?}", mem.text("/p/trust.json"));
}

/// A mod put back after the tools cleared its trust entry, while a change of its unsafe grants is on its way, is not
/// granted from that change (BeanBot's L18): a joining copy starts from the file as read, and the change on its way
/// only takes away; and the change, once made, adds back none of the names it left as they were.
#[test]
fn a_copy_put_back_after_its_entry_was_cleared_has_no_grant_from_a_change_on_its_way() {
    let mem = Arc::new(MemDisk::new());
    profile(&mem, &[("a/peek", true)]);
    let dir = "/p/mods/a/peek";
    let put = |mem: &MemDisk| {
        // (both optional: the mod starts with what it is granted)
        mem.put(
            format!("{dir}/mod.toml"),
            format!("{}optionalPermissions = [\"memory.read\", \"memory.write\"]\n", script_mod("a/peek", "")),
        );
        mem.put(format!("{dir}/main.js"), "");
    };
    put(&mem);
    mem.put(
        "/p/trust.json",
        format!(
            "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{}\",\"granted\":[\"memory.read\",\"memory.write\"]}}]}}",
            disk_from(&*mem, dir)
        ),
    );
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.scan();
    let _ = l.reshade_packs(&[]);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    let has = |services: &Services, p: &str| services.perms.borrow().has("a/peek", p);
    assert!(has(&services, "memory.read") && has(&services, "memory.write"), "granted at the start");
    // (memory.write taken back: its change on its way, the writer's read of the file held)
    locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.write".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    wait_until(|| locks.reads_held.load(std::sync::atomic::Ordering::Relaxed) > 0);
    assert!(has(&services, "memory.read") && !has(&services, "memory.write"), "memory.write taken back");
    // (the mod taken away, its entry cleared by the tools, the same copy put back: the file read whole)
    remove_tree(&mem, Path::new(dir));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.row("a/peek").is_none(), "taken away");
    mem.put("/p/trust.json", "{\"mods\":[]}");
    put(&mem);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.row("a/peek").is_some(), "back");
    assert!(!has(&services, "memory.read"), "not granted from the change on its way");
    assert!(!has(&services, "memory.write"));
    // (the change made, and answered)
    locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
        l.frame(&main, &mut services, &mut s);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(l.trust_queued.is_empty(), "answered");
    assert!(!has(&services, "memory.read") && !has(&services, "memory.write"), "nor after the answer");
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    let granted = trust_entry(&mem, "a/peek", dir).1;
    assert!(
        granted.as_deref().is_none_or(|g| !g.contains("memory.read")),
        "the cleared grant not written back: {:?}",
        mem.text("/p/trust.json")
    );
}

/// A grant whose write fails while a second permission is switched on and off again behind it is made all the same
/// (BeanBot's also-noticed on 5e72e7c1f): the newest change asked ends at the failed one's list, but the changes after it
/// each make only what they changed, so the failed one's own change is made again after them.
#[test]
fn a_failed_grant_is_made_again_after_changes_that_end_where_it_did() {
    let mem = Arc::new(MemDisk::new());
    profile(&mem, &[("a/peek", true)]);
    let dir = "/p/mods/a/peek";
    mem.put(
        format!("{dir}/mod.toml"),
        format!("{}optionalPermissions = [\"memory.read\", \"memory.write\"]\n", script_mod("a/peek", "")),
    );
    mem.put(format!("{dir}/main.js"), "");
    mem.put("/p/trust.json", "{\"mods\":[]}");
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.scan();
    let _ = l.reshade_packs(&[]);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    // (memory.read granted, its write refused; memory.write switched on and off behind it, the writer's reads held
    // until all three are asked)
    locks.refuse_at.store(1, std::sync::atomic::Ordering::Relaxed);
    locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    let edit = |l: &mut Loader, services: &mut Services, s: &mut Scripts, name: &str, on: bool| {
        l.tab().edit(Edit::Permission { id: "a/peek".into(), name: name.into(), on });
        l.frame(&main, services, s);
    };
    edit(&mut l, &mut services, &mut s, "memory.read", true);
    edit(&mut l, &mut services, &mut s, "memory.write", true);
    edit(&mut l, &mut services, &mut s, "memory.write", false);
    locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
        l.frame(&main, &mut services, &mut s);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(l.trust_queued.is_empty(), "answered");
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert!(locks.writes.load(std::sync::atomic::Ordering::Relaxed) >= 3, "every change written");
    assert_eq!(
        trust_entry(&mem, "a/peek", dir).1.as_deref(),
        Some("[\"memory.read\"]"),
        "the failed grant made again: {:?}",
        mem.text("/p/trust.json")
    );
}

/// Changes of the grants that are never kept end: two on their way, every write refused and the builder answering no
/// (a confined game: the builder refusing a widening, by design), give at most one change more each, never a chain of
/// them for the rest of the run.
#[test]
fn changes_of_the_grants_never_kept_end() {
    for sandboxed in [false, true] {
        let mem = Arc::new(MemDisk::new());
        profile(&mem, &[("a/peek", true)]);
        let dir = "/p/mods/a/peek";
        mem.put(
            format!("{dir}/mod.toml"),
            format!("{}optionalPermissions = [\"memory.read\", \"memory.write\"]\n", script_mod("a/peek", "")),
        );
        mem.put(format!("{dir}/main.js"), "");
        mem.put("/p/trust.json", "{\"mods\":[]}");
        let locks = Arc::new(Locks::new(&mem, false));
        let mut cfg = config(&mem, &[]);
        cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
        if sandboxed {
            cfg.sandboxed = confined;
        }
        let main = MainThread::for_tests();
        let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
        let mut l = Loader::new(cfg);
        l.scan();
        let _ = l.reshade_packs(&[]);
        l.start(&main, &mut services);
        let mut s = Scripts::default();
        for _ in 0..2 {
            l.frame(&main, &mut services, &mut s);
        }
        // (two grants on their way, the writer's reads held until both are asked; nothing kept)
        locks.refuse_all.store(true, std::sync::atomic::Ordering::Relaxed);
        locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
        for name in ["memory.read", "memory.write"] {
            l.tab().edit(Edit::Permission { id: "a/peek".into(), name: name.into(), on: true });
            l.frame(&main, &mut services, &mut s);
        }
        locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
            l.frame(&main, &mut services, &mut s);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(l.trust_queued.is_empty(), "they end (confined: {sandboxed})");
        // (each change reads the file once, a confined game's before its request to the builder: the changes made)
        let made = locks.worker_reads.load(std::sync::atomic::Ordering::Relaxed);
        let most = if sandboxed { 2 } else { 4 };
        assert!(made <= most, "at most one change more each: {made} made (confined: {sandboxed})");
        assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    }
}

/// The Mods tab says a change was not kept until the file holds what the mod was asked to have: a revocation and its
/// follow-up both not kept, a later change of another permission made behind them (from the follow-up's list) does not
/// clear the note while the revoked permission is still in the file.
#[test]
fn a_revocation_never_kept_is_said_after_a_later_change_is_kept() {
    let mem = Arc::new(MemDisk::new());
    profile(&mem, &[("a/peek", true)]);
    let dir = "/p/mods/a/peek";
    mem.put(
        format!("{dir}/mod.toml"),
        format!("{}optionalPermissions = [\"memory.read\", \"memory.write\"]\n", script_mod("a/peek", "")),
    );
    mem.put(format!("{dir}/main.js"), "");
    mem.put(
        "/p/trust.json",
        format!(
            "{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{}\",\"granted\":[\"memory.read\",\"memory.write\"]}}]}}",
            disk_from(&*mem, dir)
        ),
    );
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.scan();
    let _ = l.reshade_packs(&[]);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    let edit = |l: &mut Loader, services: &mut Services, s: &mut Scripts, name: &str, on: bool| {
        l.tab().edit(Edit::Permission { id: "a/peek".into(), name: name.into(), on });
        l.frame(&main, services, s);
    };
    // (memory.write taken back, then memory.read: the first's write refused, the second's kept; the first's follow-up
    // refused too, and memory.read granted again while it is on its way)
    locks.refuse_mask.store((1 << 1) | (1 << 3), std::sync::atomic::Ordering::Relaxed);
    locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    edit(&mut l, &mut services, &mut s, "memory.write", false);
    edit(&mut l, &mut services, &mut s, "memory.read", false);
    locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    wait_until(|| locks.writes.load(std::sync::atomic::Ordering::Relaxed) >= 2);
    let held = locks.reads_held.load(std::sync::atomic::Ordering::Relaxed);
    locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    frames_until(&mut l, &main, &mut services, || locks.reads_held.load(std::sync::atomic::Ordering::Relaxed) > held);
    edit(&mut l, &mut services, &mut s, "memory.read", true);
    locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
        l.frame(&main, &mut services, &mut s);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(l.trust_queued.is_empty(), "answered");
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    let kept_write = trust_entry(&mem, "a/peek", dir).1.is_some_and(|g| g.contains("memory.write"));
    assert!(
        !kept_write || l.trust_failed.iter().any(|f| f.0 == "a/peek"),
        "memory.write still in the file, and the tab says nothing: {:?}",
        mem.text("/p/trust.json")
    );
}

/// The Mods tab's note of a change not kept goes once a later change makes it, though another program (an Accept)
/// added a grant of its own to the entry between that change's asking and its write: only the permissions whose
/// change was not kept are compared with the file.
#[test]
fn a_change_made_again_clears_the_note_though_another_grant_was_added_meanwhile() {
    let mem = Arc::new(MemDisk::new());
    profile(&mem, &[("a/peek", true)]);
    let dir = "/p/mods/a/peek";
    mem.put(
        format!("{dir}/mod.toml"),
        format!("{}optionalPermissions = [\"memory.read\", \"memory.write\"]\n", script_mod("a/peek", "")),
    );
    mem.put(format!("{dir}/main.js"), "");
    let from = disk_from(&*mem, dir);
    let trust =
        |granted: &str| format!("{{\"mods\":[{{\"id\":\"a/peek\",\"from\":\"{from}\",\"granted\":{granted}}}]}}");
    mem.put("/p/trust.json", trust("[\"memory.read\",\"memory.write\"]"));
    let locks = Arc::new(Locks::new(&mem, false));
    let mut cfg = config(&mem, &[]);
    cfg.disk = Arc::clone(&locks) as Arc<dyn Disk>;
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.scan();
    let _ = l.reshade_packs(&[]);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..2 {
        l.frame(&main, &mut services, &mut s);
    }
    let answered = |l: &mut Loader, services: &mut Services, s: &mut Scripts| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !l.trust_queued.is_empty() && std::time::Instant::now() < until {
            l.frame(&main, services, s);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(l.trust_queued.is_empty(), "answered");
    };
    let said = |l: &Loader| l.trust_failed.iter().any(|f| f.0 == "a/peek");
    // (memory.write taken back, its write refused: said)
    locks.refuse_at.store(1, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.write".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    answered(&mut l, &mut services, &mut s);
    assert!(said(&l), "not kept, and said");
    // (memory.read taken back too, compared with the file: memory.write's change made with it; the Accept's exefs
    // added to the entry between its asking and its write)
    locks.read_hold.store(true, std::sync::atomic::Ordering::Relaxed);
    l.tab().edit(Edit::Permission { id: "a/peek".into(), name: "memory.read".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    wait_until(|| locks.reads_held.load(std::sync::atomic::Ordering::Relaxed) > 0);
    mem.put("/p/trust.json", trust("[\"memory.read\",\"memory.write\",\"exefs\"]"));
    locks.read_hold.store(false, std::sync::atomic::Ordering::Relaxed);
    answered(&mut l, &mut services, &mut s);
    assert_eq!(l.trust_close(std::time::Duration::from_secs(5)), 0);
    assert_eq!(trust_entry(&mem, "a/peek", dir).1.as_deref(), Some("[\"exefs\"]"), "{:?}", mem.text("/p/trust.json"));
    assert!(!said(&l), "made: no longer said");
}

/// The builder's `profile_changed`, and the frames it takes effect in.
fn changed_now(l: &mut Loader, main: &MainThread, services: &mut Services, s: &mut Scripts) {
    l.tab().edit(Edit::ProfileChanged);
    for _ in 0..6 {
        l.frame(main, services, s);
    }
}

fn profile(disk: &MemDisk, entries: &[(&str, bool)]) {
    let mods: Vec<String> = entries.iter().map(|(id, on)| format!("{{\"id\":\"{id}\",\"on\":{on}}}")).collect();
    disk.put("/p/profile.json", format!("{{\"mods\":[{}]}}", mods.join(",")));
}

/// A script mod's folder, with `extra` lines of its manifest.
fn add_script(disk: &MemDisk, id: &str, extra: &str) {
    disk.put(format!("/p/mods/{id}/mod.toml"), format!("{}{extra}", script_mod(id, "")));
    disk.put(format!("/p/mods/{id}/main.js"), "");
}

/// A folder removed with everything in it.
fn remove_tree(disk: &MemDisk, dir: &Path) {
    for e in disk.list(dir).unwrap_or_default() {
        let path = dir.join(e.name.expect("a name"));
        if e.kind == EntryKind::Dir {
            remove_tree(disk, &path);
        } else {
            assert!(disk.remove_file(&path));
        }
    }
    assert!(disk.remove_dir(dir), "{}", dir.display());
}

fn row<'a>(l: &'a Loader, id: &str) -> &'a Row {
    &l.rows()[l.row(id).unwrap_or_else(|| panic!("no row {id}"))]
}

fn ids(l: &Loader) -> Vec<&str> {
    l.rows().iter().map(|r| r.id.as_str()).collect()
}

fn note(l: &Loader, id: &str) -> String {
    l.texts(l.row(id).expect("a row"), None).1
}

#[test]
fn a_presets_mod_added_while_the_game_runs_is_switched_at_once_and_leaves_with_its_folder() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    assert!(l.rows().is_empty());
    looks_mod(&disk, "a/looks");
    changed_now(&mut l, &main, &mut services, &mut s);
    let r = row(&l, "a/looks");
    assert!(r.live && !r.enabled, "off, as a start would have it");
    assert_eq!(l.changed(), 0, "no restart offered");
    assert!(gives(&mut l).is_empty());
    switch(&mut l, &main, &mut services, &mut s, "a/looks", true);
    assert!(l.take_reshade_changed());
    assert_eq!(gives(&mut l), ["a/looks"]);
    assert_eq!(l.changed(), 0);
    assert!(disk.text("/p/profile.json").unwrap().contains("a/looks"), "its switch is kept");
    remove_tree(&disk, Path::new("/p/mods/a/looks"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    assert!(l.take_reshade_changed());
    assert!(gives(&mut l).is_empty());
    assert_eq!(l.changed(), 0);
    // (and back again: its switch is the profile's)
    looks_mod(&disk, "a/looks");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(row(&l, "a/looks").enabled);
    assert_eq!(gives(&mut l), ["a/looks"]);
    assert_eq!(l.changed(), 0);
}

#[test]
fn a_texture_pack_is_added_switched_edited_and_removed_while_the_game_runs() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    l.watch().start_for_tests("/p/mods", "/p/profile.json", &[]);
    assert!(packs(&mut l).is_empty());
    assert!(!l.take_textures_changed());
    pack_mod(&disk, "a/grass");
    changed_now(&mut l, &main, &mut services, &mut s);
    let r = row(&l, "a/grass");
    assert!(r.live && !r.enabled, "off, as a start would have it");
    assert_eq!(l.changed(), 0, "no restart offered");
    assert!(packs(&mut l).is_empty());
    switch(&mut l, &main, &mut services, &mut s, "a/grass", true);
    assert!(l.take_textures_changed());
    assert_eq!(packs(&mut l), ["a/grass"]);
    assert!(!l.take_textures_changed(), "asked once a change");
    assert!(note(&l, "a/grass").contains("its textures replace the game's"), "{}", note(&l, "a/grass"));
    assert_eq!(l.changed(), 0);
    // (an image edited: the packs read again)
    disk.put("/p/mods/a/grass/textures/Grass.png", "yy");
    l.watch().notice_for_tests(0, "a/grass/textures/Grass.png");
    let _ = l.watch().settle_for_tests(crate::watch::QUIET_NS);
    l.frame(&main, &mut services, &mut s);
    assert!(l.take_textures_changed());
    assert_eq!(l.changed(), 0);
    switch(&mut l, &main, &mut services, &mut s, "a/grass", false);
    assert!(l.take_textures_changed());
    assert!(packs(&mut l).is_empty());
    switch(&mut l, &main, &mut services, &mut s, "a/grass", true);
    assert!(l.take_textures_changed());
    assert_eq!(packs(&mut l), ["a/grass"]);
    remove_tree(&disk, Path::new("/p/mods/a/grass"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    assert!(l.take_textures_changed());
    assert!(packs(&mut l).is_empty());
    assert_eq!(l.changed(), 0);
}

/// A recipe sizes render targets, which a start makes; and with the mods folder not watched a pack waits as before.
#[test]
fn a_recipe_waits_for_the_next_start_and_so_does_a_pack_that_is_not_watched() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    pack_mod(&disk, "a/recipe");
    disk.put("/p/mods/a/recipe/recipe.json", "{}");
    changed_now(&mut l, &main, &mut services, &mut s);
    let r = row(&l, "a/recipe");
    assert_eq!(r.state, State::Held, "{}", r.why);
    assert!(!r.live && note(&l, "a/recipe").contains("recipe"), "{}", note(&l, "a/recipe"));
    assert_ne!(l.changed(), 0);

    let disk = Arc::new(MemDisk::new());
    pack_mod(&disk, "a/grass");
    profile(&disk, &[("a/grass", true)]);
    let mut cfg = config(&disk, &[]);
    cfg.switch = |name| (name == "HOS_MODS_WATCH").then(|| "0".to_owned());
    let mut l = Loader::new(cfg);
    l.scan();
    assert!(!row(&l, "a/grass").live, "not watched: switched at the next start");
}

#[test]
fn the_watchs_notice_of_a_new_folder_adds_it() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    l.watch().start_for_tests("/p/mods", "/p/profile.json", &[]);
    add_script(&disk, "a/hud", "");
    l.watch().notice_for_tests(0, "a/hud/mod.toml");
    let _ = l.watch().settle_for_tests(crate::watch::QUIET_NS);
    l.frame(&main, &mut services, &mut s);
    assert_eq!(ids(&l), ["a/hud"]);
}

#[test]
fn a_script_mod_added_on_starts_and_one_removed_is_stopped_and_dropped() {
    let disk = Arc::new(MemDisk::new());
    add_script(&disk, "a/here", "");
    profile(&disk, &[("a/here", true)]);
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    add_script(&disk, "a/new", "");
    profile(&disk, &[("a/here", true), ("a/new", true)]);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(row(&l, "a/new").state, State::Running);
    assert_eq!(s.started, ["a/here", "a/new"]);
    assert_eq!(l.changed(), 0);
    assert_eq!(l.tab().snapshot(false).changed, 0);
    // (one that was here at the start leaves too)
    remove_tree(&disk, Path::new("/p/mods/a/here"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(s.stopped, ["a/here"]);
    assert_eq!(ids(&l), ["a/new"]);
    assert_eq!(l.changed(), 0);
    remove_tree(&disk, Path::new("/p/mods/a/new"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    assert_eq!(l.changed(), 0);
    assert!(disk.text("/p/profile.json").unwrap().contains("a/new"), "its entry stays");
}

#[test]
fn an_added_mod_waits_for_its_permissions_as_one_at_the_start_does() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    disk.put("/p/mods/a/store/mod.toml", script_mod("a/store", "\"input.write\""));
    disk.put("/p/mods/a/store/main.js", "");
    profile(&disk, &[("a/store", true)]);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(row(&l, "a/store").state, State::Waits);
    assert!(s.started.is_empty());
    assert_eq!(l.changed(), 0);
    // (removed while it waits: gone, with its question)
    remove_tree(&disk, Path::new("/p/mods/a/store"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    // (and one whose entry grants it starts)
    disk.put("/p/mods/a/ok/mod.toml", script_mod("a/ok", "\"storage\""));
    disk.put("/p/mods/a/ok/main.js", "");
    disk.put("/p/profile.json", "{\"mods\":[{\"id\":\"a/ok\",\"on\":true,\"granted\":[\"storage\"]}]}");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(row(&l, "a/ok").state, State::Running);
}

#[test]
fn rows_are_added_at_the_end_and_the_tabs_edits_find_theirs() {
    let disk = Arc::new(MemDisk::new());
    add_script(&disk, "a/one", "");
    add_script(&disk, "a/three", "");
    profile(&disk, &[("a/one", true), ("a/three", true)]);
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    add_script(&disk, "a/two", "");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(ids(&l), ["a/one", "a/three", "a/two"]);
    switch(&mut l, &main, &mut services, &mut s, "a/three", false);
    assert!(!row(&l, "a/three").enabled && row(&l, "a/one").enabled);
    let text = disk.text("/p/profile.json").unwrap();
    assert!(text.find("a/one") < text.find("a/three") && text.find("a/three") < text.find("a/two"), "{text}");
}

#[test]
fn an_added_mod_that_a_start_must_make_waits_for_one_and_says_why() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    add_script(&disk, "a/files", "");
    disk.put("/p/mods/a/files/romfs/x.bin", "x");
    add_script(&disk, "a/saves", "saves = \"separate\"\n");
    add_script(&disk, "a/code", "");
    disk.put("/p/mods/a/code/sites.toml", "");
    disk.put("/p/mods/a/paint/mod.toml", script_mod("a/paint", "\"gfx.textures\""));
    disk.put("/p/mods/a/paint/main.js", "");
    disk.put("/p/mods/a/paint/textures/x.png", "x");
    cheats_mod(&disk, "grass");
    changed_now(&mut l, &main, &mut services, &mut s);
    for (id, why) in [
        ("a/files", "it changes the game's files"),
        ("a/saves", "it changes how the game saves"),
        ("a/code", "it brings code for the game"),
        ("a/paint", "it replaces textures"),
    ] {
        let r = row(&l, id);
        assert_eq!(r.state, State::Held, "{id}: {}", r.why);
        assert!(!r.live && note(&l, id).contains(why), "{id}: {}", note(&l, id));
        assert!(!l.loads(id), "{id}");
    }
    assert!(!l.loads("local/grass"), "an emulator mod is on, and waits too");
    assert!(row(&l, "local/grass").enabled);
    assert!(note(&l, "local/grass").contains("applies at the next start"), "{}", note(&l, "local/grass"));
    assert!(s.started.is_empty());
    assert_ne!(l.changed(), 0, "the restart that applies them is offered");
    assert!(!l.layers_changed(), "and the other mods' files are still rebuilt");
    // (switched on, it still waits)
    switch(&mut l, &main, &mut services, &mut s, "a/files", true);
    assert!(s.started.is_empty() && !l.loads("a/files"));
    // (taken away again: nothing waits)
    for dir in ["a", "grass"] {
        remove_tree(&disk, &Path::new("/p/mods").join(dir));
    }
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    assert_eq!(l.changed(), 0);
}

#[test]
fn a_playing_files_mod_removed_stays_until_the_next_start() {
    let disk = Arc::new(MemDisk::new());
    cheats_mod(&disk, "grass");
    profile(&disk, &[("local/grass", true)]);
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    remove_tree(&disk, Path::new("/p/mods/grass"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(ids(&l), ["local/grass"]);
    assert_ne!(l.changed(), 0);
    assert!(note(&l, "local/grass").contains("Removed while the game runs"));
    cheats_mod(&disk, "grass");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(l.changed(), 0, "back again: nothing waits");
}

#[test]
fn a_dependency_that_arrives_late_loads_what_waited_for_it_and_its_leaving_stops_it() {
    let disk = Arc::new(MemDisk::new());
    add_script(&disk, "a/app", "dependencies = [\"a/lib >= 1.0.0\"]\n");
    profile(&disk, &[("a/app", true), ("a/lib", true)]);
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    assert_eq!(row(&l, "a/app").state, State::NotLoaded);
    add_script(&disk, "a/lib", "");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(s.started, ["a/lib", "a/app"], "the one it needs first");
    assert_eq!(l.changed(), 0);
    remove_tree(&disk, Path::new("/p/mods/a/lib"));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(ids(&l), ["a/app"]);
    assert!(s.stopped.contains(&"a/app".to_owned()));
    assert_eq!(row(&l, "a/app").state, State::NotLoaded);
    assert_eq!(l.changed(), 0);
}

#[test]
fn a_mod_a_start_made_one_needs_is_held_with_it() {
    let disk = Arc::new(MemDisk::new());
    add_script(&disk, "a/app", "dependencies = [\"a/lib >= 1.0.0\"]\n");
    disk.put("/p/mods/a/app/romfs/x.bin", "x");
    profile(&disk, &[("a/app", true), ("a/lib", true)]);
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    add_script(&disk, "a/lib", "");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(row(&l, "a/lib").state, State::Held);
    assert!(s.started.is_empty());
    assert_ne!(l.changed(), 0);
}

#[test]
fn a_mod_still_being_copied_is_read_again() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[]);
    disk.put("/p/mods/readme.txt", "x");
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    disk.put("/p/mods/a/hud/mod.toml", "id = \"a/hud\"\n");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(l.rows().len(), 1);
    assert_eq!(l.rows()[0].state, State::Broken);
    add_script(&disk, "a/hud", "");
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(ids(&l), ["a/hud"]);
    assert!(row(&l, "a/hud").live);
    assert_eq!(l.changed(), 0);
}

/// A package whose file is its `mod.toml`, with an empty script.
struct TomlPackages(Arc<MemDisk>);

struct TomlPackage(Arc<MemDisk>, Vec<u8>);

impl Packages for TomlPackages {
    fn open(&self, path: &Path) -> Result<Box<dyn Package>, PackageError> {
        let text = self.0.get(path).ok_or(PackageError::Unsupported)?;
        Ok(Box::new(TomlPackage(Arc::clone(&self.0), text)))
    }
}

impl Package for TomlPackage {
    fn manifest(&self) -> Result<bool, PackageError> {
        Ok(true)
    }
    fn read(&self, name: &str, _limit: usize) -> Result<Vec<u8>, PackageError> {
        match name {
            "mod.toml" => Ok(self.1.clone()),
            "main.js" => Ok(Vec::new()),
            _ => Err(PackageError::Missing(name.to_owned())),
        }
    }
    fn names(&self) -> Vec<String> {
        vec!["mod.toml".into(), "main.js".into()]
    }
    fn unpack(&self, cache: &Path) -> Result<PathBuf, PackageError> {
        let dir = cache.join("unpacked");
        self.0.put(dir.join("main.js"), "");
        Ok(dir)
    }
}

#[test]
fn a_package_dropped_into_the_folder_starts_and_leaves_with_its_file() {
    let disk = Arc::new(MemDisk::new());
    profile(&disk, &[("a/packed", true)]);
    disk.put("/p/mods/readme.txt", "x");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut cfg = config(&disk, &[]);
    cfg.packages = Arc::new(TomlPackages(Arc::clone(&disk)));
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    disk.put("/p/mods/packed.lsmod", script_mod("a/packed", ""));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(s.started, ["a/packed"]);
    assert_eq!(l.changed(), 0);
    assert!(disk.remove_file(Path::new("/p/mods/packed.lsmod")));
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    assert_eq!(s.stopped, ["a/packed"]);
    assert_eq!(l.changed(), 0);
}

#[test]
fn a_store_pin_the_profile_adds_starts_and_one_it_drops_is_stopped() {
    let (store, v12, _) = pin_store();
    let mem = Arc::new(MemDisk::new());
    mem.put("/p/mods/readme.txt", "x");
    profile(&mem, &[]);
    let disk: Arc<dyn Disk> = Arc::new(crate::store_disk::StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, store));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut cfg = config(&mem, &[]);
    cfg.disk = disk;
    cfg.switch = pin_switch;
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    let pinned = format!(
        "{{\"mods\": [{{\"id\": \"owner/pinned\", \"version\": \"1.2.0\", \"hash\": \"{v12}\", \"on\": true}}]}}"
    );
    mem.put("/p/profile.json", pinned);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(s.started, ["owner/pinned"]);
    assert!(l.profile_moved.is_empty());
    assert_eq!(l.changed(), 0);
    profile(&mem, &[]);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty(), "{:?}", ids(&l));
    assert_eq!(s.stopped, ["owner/pinned"]);
    assert_eq!(l.changed(), 0);
}

/// A joined mod whose files or textures arrive after it was read (a slow copy): taken out, read again and held, with
/// the restart offered.
#[test]
fn a_joined_mod_that_gains_files_later_is_held() {
    for (part, why) in [("romfs/x.bin", "it changes the game's files"), ("textures/x.png", "it replaces textures")] {
        for on in [true, false] {
            let disk = Arc::new(MemDisk::new());
            profile(&disk, &[("a/hud", on)]);
            disk.put("/p/mods/readme.txt", "x");
            let (main, mut services, mut l, mut s) = running_looks(&disk);
            l.watch().start_for_tests("/p/mods", "/p/profile.json", &[]);
            add_script(&disk, "a/hud", "");
            changed_now(&mut l, &main, &mut services, &mut s);
            assert!(row(&l, "a/hud").live);
            assert_eq!(l.changed(), 0);
            disk.put(format!("/p/mods/a/hud/{part}"), "x");
            l.watch().notice_for_tests(0, &format!("a/hud/{part}"));
            let _ = l.watch().settle_for_tests(crate::watch::QUIET_NS);
            for _ in 0..6 {
                l.frame(&main, &mut services, &mut s);
            }
            let r = row(&l, "a/hud");
            assert_eq!(r.state, State::Held, "{part} {on}: {}", r.why);
            assert!(!r.live && note(&l, "a/hud").contains(why), "{}", note(&l, "a/hud"));
            assert_eq!(s.stopped.len(), usize::from(on), "stopped when it ran");
            assert_ne!(l.changed(), 0);
        }
    }
}

/// A script mod's unsafe grant is the trust file's: a copy of it added again in the run keeps both that and the yes.
#[test]
fn an_added_copy_keeps_the_trust_files_grants_beside_the_runs_yes() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/readme.txt", "x");
    profile(&disk, &[]);
    let (main, mut services, mut l, mut s) = running_looks(&disk);
    disk.put("/p/mods/a/mem/mod.toml", script_mod("a/mem", "\"storage\", \"memory.write\""));
    disk.put("/p/mods/a/mem/main.js", "");
    // (the yes of this run, as the prompt keeps it: the unsafe name goes to the trust file alone)
    l.granted_now.push(("a/mem".to_owned(), "[\"storage\"]".to_owned()));
    let from =
        code_mods::from_content(&code_mods::InTree { tree: &exefs::DiskTree(&*disk), dir: Path::new("/p/mods/a/mem") });
    disk.put(
        "/p/trust.json",
        format!("{{\"mods\":[{{\"id\":\"a/mem\",\"from\":\"{from}\",\"granted\":[\"memory.write\"]}}]}}"),
    );
    profile(&disk, &[("a/mem", true)]);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(row(&l, "a/mem").state, State::Running, "{}", row(&l, "a/mem").why);
}

/// A pin the profile adds that the store does not hold: no row, and the start that fetches it is offered.
#[test]
fn a_new_pin_that_cannot_be_read_offers_the_restart() {
    let (store, _, _) = pin_store();
    let mem = Arc::new(MemDisk::new());
    mem.put("/p/mods/readme.txt", "x");
    profile(&mem, &[]);
    let disk: Arc<dyn Disk> = Arc::new(crate::store_disk::StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, store));
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk));
    let mut cfg = config(&mem, &[]);
    cfg.disk = disk;
    cfg.switch = pin_switch;
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    l.frame(&main, &mut services, &mut s);
    mem.put(
        "/p/profile.json",
        "{\"mods\": [{\"id\": \"owner/absent\", \"version\": \"1.0.0\", \"hash\": \"sha256:aa\", \"on\": true}]}",
    );
    changed_now(&mut l, &main, &mut services, &mut s);
    assert!(l.rows().is_empty());
    assert_ne!(l.changed(), 0);
    assert_ne!(l.tab().snapshot(false).changed, 0);
    profile(&mem, &[]);
    changed_now(&mut l, &main, &mut services, &mut s);
    assert_eq!(l.changed(), 0);
}

// ---- a mod copied in by hand starts off

/// Each row's id and switch after a start.
fn switches(disk: &Arc<MemDisk>, cfg: LoaderConfig) -> Vec<(String, bool)> {
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(disk) as Arc<dyn Disk>);
    let mut l = Loader::new(cfg);
    l.start(&main, &mut services);
    l.rows().iter().filter(|r| !r.system).map(|r| (r.id.clone(), r.enabled)).collect()
}

fn copied_in(disk: &Arc<MemDisk>) {
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/hearts/mod.toml", script_mod("a/hearts", ""));
    disk.put("/p/mods/hearts/main.js", "");
}

fn pair(a: bool, b: bool) -> Vec<(String, bool)> {
    vec![("a/hearts".to_owned(), a), ("local/grass".to_owned(), b)]
}

/// Once the folders' mods are written down, one the list does not name is off, whatever its layout; a listed one is
/// as the list says.
#[test]
fn a_mod_copied_in_since_the_list_recorded_starts_off() {
    let disk = Arc::new(MemDisk::new());
    copied_in(&disk);
    disk.put("/p/profile.json", "{\"mods_recorded\": 1, \"mods\": []}");
    assert_eq!(switches(&disk, config(&disk, &[])), pair(false, false));
    disk.put("/p/profile.json", "{\"mods_recorded\": 1, \"mods\": [{\"id\": \"local/grass\", \"on\": true}]}");
    let mut got = switches(&disk, config(&disk, &[]));
    got.sort();
    assert_eq!(got, pair(false, true));
}

/// Before that (no list, one not yet recorded, one that cannot be read) a mod keeps what it did: an emulator mod on,
/// a manifest mod off.
#[test]
fn before_the_list_recorded_an_emulator_mod_is_on_and_a_manifest_mod_off() {
    for list in [None, Some("{\"mods\": []}"), Some("{\"mods\": 3}")] {
        let disk = Arc::new(MemDisk::new());
        copied_in(&disk);
        if let Some(l) = list {
            disk.put("/p/profile.json", l);
        }
        assert_eq!(switches(&disk, config(&disk, &[])), pair(false, true), "{list:?}");
    }
}

/// A mod `mod run` links in stays on.
#[test]
fn a_development_mod_stays_on_in_a_recorded_profile() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/dev/grass/romfs/x.bin", "x");
    disk.put("/p/profile.json", "{\"mods_recorded\": 1, \"mods\": []}");
    let cfg = LoaderConfig { dev_mods: vec!["/dev/grass".into()], ..config(&disk, &[]) };
    assert_eq!(switches(&disk, cfg), [("local/grass".to_owned(), true)]);
}

/// A mod copied in after the builder last wrote the list, switched on in the game: sent to the builder with the rest,
/// so the switch is kept. One not switched is not sent.
#[test]
fn a_switched_copied_mod_is_sent_to_the_builder() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/x.bin", "x");
    disk.put("/p/mods/trees/romfs/y.bin", "y");
    disk.put("/p/profile.json", "{\"mods_recorded\": 1, \"mods\": []}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    type Sent = Vec<Vec<super::SinkEntry>>;
    let sent: Arc<std::sync::Mutex<Sent>> = Arc::default();
    let s = Arc::clone(&sent);
    l.set_list_sink(Box::new(move |m| {
        s.lock().unwrap().push(m.to_vec());
        true
    }));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/grass".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    assert_eq!(
        sent.lock().unwrap().last().cloned(),
        Some(vec![("local/grass".to_owned(), true, None, crate::perms::GrantExtras::default())])
    );
}

/// The game writing the list itself writes a mod it found off, and was not told to switch, as only written down.
#[test]
fn the_games_own_writing_marks_an_untouched_mod_it_adds_off() {
    let disk = Arc::new(MemDisk::new());
    copied_in(&disk);
    disk.put("/p/profile.json", "{\"mods_recorded\": 1, \"mods\": []}");
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    l.tab().edit(Edit::Switch { id: "local/grass".into(), on: true });
    l.frame(&main, &mut services, &mut Scripts::default());
    let list = list::ModsList::parse(disk.text("/p/profile.json").unwrap().as_bytes()).unwrap();
    let marked = |id: &str| list.entry(id).map(|e| (e.enabled, e.raw(list::COPIED).is_some()));
    assert_eq!(marked("local/grass"), Some((true, false)));
    assert_eq!(marked("a/hearts"), Some((false, true)));
}

/// A mod copied in while the game runs starts as a start would have it: off once the list recorded, an emulator mod
/// too, and written down off if the game writes the list.
#[test]
fn an_emulator_mod_copied_in_while_the_game_runs_starts_as_a_start_would() {
    for (list, on) in [("{\"mods\": []}", true), ("{\"mods_recorded\": 1, \"mods\": []}", false)] {
        let disk = Arc::new(MemDisk::new());
        disk.put("/p/profile.json", list);
        disk.put("/p/mods/readme.txt", "x");
        let (main, mut services, mut l, mut s) = running_looks(&disk);
        cheats_mod(&disk, "grass");
        changed_now(&mut l, &main, &mut services, &mut s);
        assert_eq!(row(&l, "local/grass").enabled, on, "{list}");
        assert_ne!(l.changed(), 0, "it applies at the next start");
        assert_eq!(switches(&disk, config(&disk, &[])), [("local/grass".to_owned(), on)], "{list}");
    }
}

/// A `reshade/` folder, or one below it, that cannot be listed is an error, so the presets before are kept; one that is
/// not there holds nothing. (Root lists any folder, so there is nothing to see there.)
#[cfg(unix)]
#[test]
fn an_unreadable_reshade_folder_is_an_error_not_an_empty_one() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!("longshot-reshade-unreadable-{}", std::process::id()));
    let presets = root.join("reshade/presets");
    std::fs::create_dir_all(&presets).unwrap();
    std::fs::write(presets.join("a.ini"), "x").unwrap();
    let read = || super::reshade_files(&crate::disk::OsDisk, &root);
    let mode = |path: &Path, mode| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    for folder in [presets.clone(), root.join("reshade")] {
        mode(&folder, 0);
        if std::fs::read_dir(&folder).is_err() {
            assert!(read().is_err(), "{}", folder.display());
        }
        mode(&folder, 0o755);
    }
    assert_eq!(read().unwrap().len(), 1);
    std::fs::remove_dir_all(root.join("reshade")).unwrap();
    assert!(read().unwrap().is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}

// ---- the rebuild off the game's thread

/// [`TestLayers`] rebuilding on a thread of its own, which waits at its first read of the game while the gate is shut.
struct Threaded {
    inner: TestLayers,
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
}

impl super::LayersHost for Threaded {
    fn layers(&self) -> &content::layers::Layers {
        self.inner.layers
    }
    fn rom(&self) -> &dyn content::merge::Rom {
        let (open, cv) = &*self.gate;
        let mut open = open.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
        &self.inner.rom
    }
    fn stage_rom(&self) -> Arc<dyn content::merge::Rom> {
        self.inner.stage_rom()
    }
    fn sizes(&self) -> Option<&dyn content::restbl::SizeHost> {
        None
    }
    fn stage(&self, loader: &mut Loader, id: &str) -> bool {
        self.inner.stage(loader, id)
    }
    fn threaded(&self) -> bool {
        true
    }
}

fn set_gate(gate: &Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>, open: bool) {
    *gate.0.lock().unwrap() = open;
    gate.1.notify_all();
}

/// Frames until no rebuild runs.
fn rebuilt(l: &mut Loader, main: &MainThread, services: &mut Services, s: &mut Scripts) {
    for _ in 0..2000 {
        l.frame(main, services, s);
        if !l.rebuild_runs() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("the rebuild did not end");
}

#[test]
fn a_rebuild_runs_off_the_games_thread_and_takes_what_came_meanwhile() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass");
    disk.put("/p/mods/rock/romfs/UI/y.bin", "rock");
    profile(&disk, &[("local/grass", false), ("local/rock", false)]);
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let rom = DiskRom { disk: Arc::clone(&disk), ..Default::default() };
    l.set_layers_host(Box::new(Threaded { inner: TestLayers { layers: &LAYERS, rom }, gate: Arc::clone(&gate) }));

    switch(&mut l, &main, &mut services, &mut s, "local/grass", true);
    assert!(l.rebuild_runs(), "the frame goes on while it is built");
    assert!(served(&LAYERS, &disk, "UI/x.bin").is_none(), "not yet");
    assert_eq!(l.changed(), 0, "no restart offered meanwhile");
    // (a second switch while it runs: no second rebuild beside it, and not lost)
    switch(&mut l, &main, &mut services, &mut s, "local/rock", true);
    assert!(l.rebuild_runs());
    set_gate(&gate, true);
    rebuilt(&mut l, &main, &mut services, &mut s);
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"grass"[..]));
    assert_eq!(served(&LAYERS, &disk, "UI/y.bin").as_deref(), Some(&b"rock"[..]));
    assert_eq!(l.changed(), 0);

    // (an edit while a rebuild runs waits for it, then is built)
    set_gate(&gate, false);
    switch(&mut l, &main, &mut services, &mut s, "local/rock", false);
    assert!(l.rebuild_runs());
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass, edited");
    assert_eq!(l.hot_layers(&mut services, &[PathBuf::from("/p/mods/grass")]), None);
    set_gate(&gate, true);
    rebuilt(&mut l, &main, &mut services, &mut s);
    assert!(served(&LAYERS, &disk, "UI/y.bin").is_none(), "switched off");
    assert_eq!(served(&LAYERS, &disk, "UI/x.bin").as_deref(), Some(&b"grass, edited"[..]));
    assert_eq!(l.changed(), 0);
}

/// A mod the game has no room for is found out off the thread: it waits for the next start, and is not tried over and over.
#[test]
fn a_rebuild_off_the_thread_with_no_room_leaves_the_mod_waiting() {
    static LAYERS: content::layers::Layers = content::layers::Layers::new();
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/grass/romfs/UI/x.bin", "grass");
    profile(&disk, &[("local/grass", false)]);
    let (main, mut services, mut l, mut s) = running_layers(&disk, &LAYERS);
    let gate = Arc::new((std::sync::Mutex::new(true), std::sync::Condvar::new()));
    let rom = DiskRom { disk: Arc::clone(&disk), ..Default::default() };
    l.set_layers_host(Box::new(Threaded { inner: TestLayers { layers: &LAYERS, rom }, gate }));
    l.start_sizes = Some(None);
    switch(&mut l, &main, &mut services, &mut s, "local/grass", true);
    rebuilt(&mut l, &main, &mut services, &mut s);
    for _ in 0..5 {
        l.frame(&main, &mut services, &mut s);
        assert!(!l.rebuild_runs(), "not tried again by itself");
    }
    assert!(served(&LAYERS, &disk, "UI/x.bin").is_none());
    assert!(note(&l, "local/grass").contains("larger than what the running game made room for"));
    assert_ne!(l.changed(), 0, "the restart that applies it is offered");
}

#[test]
fn an_emulator_mods_asset_patch_is_not_served_as_a_file() {
    // (a bare `romfs/` folder, the emulators' layout: its `.lspatch` is an asset patch, as in a manifest mod)
    let disk = MemDisk::new();
    disk.put("/p/mods/grass/romfs/Data/x.bin.LSPATCH", "patch");
    disk.put("/p/mods/grass/romfs/Data/y.bin", "y");
    // (romfslite/ under romfs/, as on the emulators; romfs_ext/'s files are no RomFS files)
    disk.put("/p/mods/grass/romfslite/Data/y.bin", "lite");
    disk.put("/p/mods/grass/romfslite/Data/z.bin", "z");
    disk.put("/p/mods/grass/romfs_ext/Data/w.bin.ips", "PATCHEOF");
    disk.put("/p/mods/grass/romfs_ext/Data/v.bin.stub", "");
    disk.put("/p/mods/grass/romfslite/Data/x.bin.lspatch", "lite patch");
    let sources = [LayerSource {
        id: "local/grass".into(),
        switched: false,
        content: None,
        base: Some(PathBuf::from("/p/mods/grass")),
        language: None,
    }];
    let layers = content::layers::Layers::new();
    let mut b = layers.builder();
    let (files, n, _, _) = build_layers(&disk, Path::new("/p/modcache"), &sources, None, &mut b, None);
    assert_eq!((files, n), (5, 1));
    assert!(b.find(&content::layers::key("Data/x.bin.lspatch")).is_none(), "never served as a file");
    assert!(b.find(&content::layers::key("Data/x.bin")).is_none(), "no game files read: not applied");
    let y = b.find(&content::layers::key("Data/y.bin")).unwrap();
    assert!(y.copies().len() == 1 && y.top().unwrap().host.ends_with("romfs/Data/y.bin"), "romfs/ over romfslite/");
    assert!(b.find(&content::layers::key("Data/z.bin")).is_some());
    assert!(
        b.find(&content::layers::key("Data/w.bin.ips")).is_none()
            && b.find(&content::layers::key("Data/w.bin")).is_none()
    );
}

#[test]
fn a_package_of_the_new_romfs_folders_alone_is_unpacked_for_its_files() {
    for n in ["romfs/a.bin", "romfslite/a.bin", "romfs_ext/a.bin.ips", "romfs_ext/a.bin.stub", "patches/a.json"] {
        assert!(package_file_served(n), "{n}");
    }
    for n in ["mod.toml", "src/main.ts", "romfsx/a.bin", "romfs_extra/a"] {
        assert!(!package_file_served(n), "{n}");
    }
}

#[test]
fn a_layers_romfs_patch_takes_the_place_of_its_romfslite_one() {
    let disk = MemDisk::new();
    disk.put("/m/romfslite/Data/x.bin.lspatch", "lite");
    disk.put("/m/romfs/Data/X.bin.LSPATCH", "romfs");
    let layers = content::layers::Layers::new();
    let mut b = layers.builder();
    let mut parts = content::merge::Parts::default();
    add_tree(&disk, &mut b, Path::new("/m/romfslite"), "", 1, 0, &mut parts);
    add_tree(&disk, &mut b, Path::new("/m/romfs"), "", 1, 0, &mut parts);
    assert_eq!(parts.assets.len(), 1);
    assert!(parts.assets[0].host.ends_with("romfs/Data/X.bin.LSPATCH"));
}

/// F1 (#3774): a package whose only files are the emulators' other RomFS folders is unpacked and served.
#[test]
fn a_package_of_romfslite_alone_is_served() {
    let d = scratch("package-romfslite");
    std::fs::create_dir_all(d.join("mods")).unwrap();
    let manifest = "id = \"a/lite\"\nname = \"a/lite\"\nversion = \"1.0.0\"\napi = \"0.3\"\n";
    let zip = code_mods::testkit::zip_stored(&[
        ("mod.toml", manifest.as_bytes()),
        ("romfslite/UI/a.bin", b"lite"),
        ("romfs_ext/UI/gone.bin.stub", b""),
    ]);
    std::fs::write(d.join("mods/lite.lsmod"), zip).unwrap();
    std::fs::write(d.join("profile.json"), br#"{"v":1,"mods":[{"id":"a/lite","on":true}]}"#).unwrap();
    let mut l = Loader::new(LoaderConfig {
        disk: Arc::new(crate::disk::OsDisk),
        packages: Arc::new(crate::loader::ArchivePackages),
        game_dir: d.clone(),
        profile: Some(d.clone()),
        cache_dir: d.join("modcache"),
        ..config(&Arc::new(MemDisk::new()), &[])
    });
    l.scan();
    let layers = content::layers::Layers::new();
    assert_eq!(l.publish_layers(&layers, None, None), 1, "its romfslite/ file");
    let a = layers.live().find(&content::layers::key("UI/a.bin")).and_then(|e| e.served().map(Path::to_owned));
    assert!(a.is_some_and(|p| p.ends_with("romfslite/UI/a.bin")));
    std::fs::remove_dir_all(&d).unwrap();
}

/// The content stage's made files: a second version of a mod takes the file the first made for the same output (its key
/// the same), and the sweep keeps the newest four old folders, every folder served since the start (one a rebuild moved
/// off too) and the made files the folders left name.
#[test]
fn a_made_file_serves_the_next_version_and_the_sweep_keeps_what_is_used() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    let disk = Arc::new(MemDisk::new());
    alias_mod(&disk, &[(FROM, "Model/A.bfres.zs")]);
    let mut rom = boots_game(&disk);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    let mut run = Declares { disk: Arc::clone(&disk), ran: Vec::new() };
    let (made, first) = alias_start(&disk, &rom, &mut run, "Model/A.bfres.zs");
    assert_eq!(made.as_deref(), Some(&b"the game's skeleton"[..]));
    let base = first.parent().unwrap().to_path_buf();
    let made_dir = base.join("made");
    let key = disk.text(first.join("made.txt")).expect("the made files it uses").trim().to_owned();
    assert_eq!(disk.get(made_dir.join(&key)).as_deref(), Some(&b"the game's skeleton"[..]));
    // (a second version: its alias of the same file to the same path is the made file, not made again)
    disk.put(made_dir.join(&key), "kept");
    alias_mod(&disk, &[(FROM, "Model/A.bfres.zs"), (FROM, "Model/B.bfres.zs")]);
    let mut stage = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    let layers = content::layers::Layers::new();
    l.publish_layers(&layers, Some(&rom), None);
    let i = l.row("mooki/alias").unwrap();
    let second = l.rows()[i].content_out.clone().unwrap();
    assert_ne!(first, second);
    assert_eq!(served(&layers, &disk, "Model/A.bfres.zs").as_deref(), Some(&b"kept"[..]), "the made file, linked");
    assert_eq!(served(&layers, &disk, "Model/B.bfres.zs").as_deref(), Some(&b"the game's skeleton"[..]));
    // the sweep: old folders (their plans' times unknown here: the newest by name), each naming a made file
    let hex = |n: u64| format!("{n:016x}");
    for n in 0..6 {
        disk.put(base.join(hex(0xa0 + n)).join("plan.json"), "{}");
        disk.put(base.join(hex(0xa0 + n)).join("made.txt"), hex(0xb0 + n));
        disk.put(made_dir.join(hex(0xb0 + n)), "old");
    }
    disk.put(made_dir.join(hex(0xcc)), "named by none");
    disk.put(made_dir.join(".lslink-1-2"), "left by a run that was stopped");
    assert_eq!(l.sweep_content(), 3, "seven old folders: the newest four kept");
    for n in 0..6 {
        let gone = n < 3;
        assert_eq!(disk.get(base.join(hex(0xa0 + n)).join("plan.json")).is_none(), gone, "folder {n}");
        assert_eq!(disk.get(made_dir.join(hex(0xb0 + n))).is_none(), gone, "made file {n}");
    }
    assert!(disk.get(made_dir.join(hex(0xcc))).is_none(), "a made file no folder names");
    assert!(disk.get(made_dir.join(".lslink-1-2")).is_none(), "a link's passing name");
    assert!(disk.get(made_dir.join(&key)).is_some(), "the one the folders left name");
    assert!(disk.get(second.join("plan.json")).is_some(), "the folder in use");
    // (a rebuild while the game runs serves another folder: the one served before is kept, though it is the oldest)
    let earlier = base.join(hex(1));
    disk.put(earlier.join("plan.json"), "{}");
    l.rows[i].content_out = Some(earlier.clone());
    assert_eq!(l.sweep_content(), 0);
    l.rows[i].content_out = Some(second.clone());
    for n in 6..10 {
        disk.put(base.join(hex(0xa0 + n)).join("plan.json"), "{}");
    }
    assert_eq!(l.sweep_content(), 4, "eight old folders that were never served: the newest four kept");
    assert!(disk.get(earlier.join("plan.json")).is_some(), "a folder served since the start is kept");
}

/// The made files over the disk the game has: the system mods' over the store's over the system's. A second version of
/// a mod takes the file the first made.
#[test]
fn a_made_file_serves_the_next_version_over_the_games_own_disk() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    let mem = Arc::new(MemDisk::new());
    let store = crate::store_disk::StoreDisk::new(Arc::clone(&mem) as Arc<dyn Disk>, Path::new("/store"));
    let games = crate::system_disk::SystemDisk::new(Arc::new(store), Path::new("/g/system"), Vec::new());
    let games: Arc<dyn Disk> = Arc::new(games);
    let mut rom = boots_game(&mem);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
    let mut start = |aliases: &[(&str, &str)]| {
        alias_mod(&mem, aliases);
        let mut stage = Services::for_tests(Arc::clone(&games));
        let mut l = Loader::new(LoaderConfig { disk: Arc::clone(&games), ..config(&mem, &[]) });
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        l.rows()[l.row("mooki/alias").unwrap()].content_out.clone().unwrap()
    };
    let first = start(&[(FROM, "Model/A.bfres.zs")]);
    let key = mem.text(first.join("made.txt")).expect("the made file is kept").trim().to_owned();
    mem.put(first.with_file_name("made").join(&key), "kept");
    let second = start(&[(FROM, "Model/A.bfres.zs"), (FROM, "Model/B.bfres.zs")]);
    assert_ne!(first, second);
    assert_eq!(mem.get(second.join("romfs/Model/A.bfres.zs")).as_deref(), Some(&b"kept"[..]), "the made file, linked");
}

/// A sound made for a mod is kept by the file it is made of and by the game's stream it takes its channels and loop from:
/// a game update that changes the stream makes it again, one saved while it was made is not kept for the next, and one
/// whose last write says nothing is known by its bytes.
#[test]
fn a_made_sound_is_kept_by_its_file_and_the_games_stream() {
    const STREAM: &str = "Sound/Resource/Stream/BGM_Field.bwav";
    let mem = Arc::new(MemDisk::new());
    let put = |version: &str| {
        let more = format!("sound {{\"replace\": \"BGM_Field\", \"file\": \"tune.wav\"}}\n{version}");
        content_mod(&mem, "mooki/tune", &more, "\"content.add\"");
        mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/tune\",\"granted\":[\"content.add\"]}]}");
    };
    let lately = std::cell::Cell::new(u64::MAX / 2);
    let start = |loops: Option<usize>, saved: Option<Vec<u8>>| {
        let mut rom = boots_game(&mem);
        rom.build = format!("{loops:?}");
        rom.game.insert(STREAM.to_owned(), content::assets::bwav::write(&vec![0i16; 2 * 4800], 2, loops).unwrap());
        rom.game.insert("Model/A.bfres.zs".to_owned(), b"a".to_vec());
        let saved = saved.map(|b| ("/p/mods/mooki/tune/tune.wav".into(), b));
        let at = lately.get();
        let fault = Arc::new(FaultDisk { mem: Arc::clone(&mem), saved, at, ..Default::default() });
        let disk = Arc::clone(&fault) as Arc<dyn Disk>;
        let mut stage = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
        let mut l = Loader::new(LoaderConfig { disk, ..config(&mem, &[]) });
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        let dir = l.rows()[l.row("mooki/tune").unwrap()].content_out.clone().unwrap();
        let sound = mem.get(dir.join("romfs").join(STREAM)).expect("the sound");
        if mem.get(dir.join("plan.json")).is_none() {
            // (another run's plan was there and is removed: gone on the disk too)
            let synced = fault.synced.lock().unwrap();
            assert!(synced.last().is_some_and(|(p, _, plan)| *p == dir && !plan), "{synced:?}");
        }
        (content::assets::bwav::stream(STREAM, &sound).unwrap().loops, sound, dir)
    };
    let alias = |to: &str| format!("alias {{\"from\": \"Model/A.bfres.zs\", \"to\": \"Model/{to}.bfres.zs\"}}");
    mem.put("/p/mods/mooki/tune/tune.wav", wav(24_000, 2400));
    put("");
    assert!(start(Some(0), None).0, "the game's stream loops");
    assert!(!start(None, None).0, "the game's stream loops no longer: made again, the mod the same");
    // (saved as it was read: what was made of the old one is not the new one's)
    mem.put("/p/mods/mooki/tune/tune.wav", wav(24_000, 1200));
    put(&alias("C"));
    let (_, old, dir) = start(None, Some(wav(24_000, 600)));
    assert!(mem.get(dir.join("made.txt")).is_some_and(|t| t.len() == 16), "the alias's alone");
    put(&alias("D"));
    let (_, new, _) = start(None, None);
    assert!(new.len() < old.len(), "made of the file as it was saved: {} and {} bytes", new.len(), old.len());
    // (unpacked by a program that gives every file the package's one time: the same size, other samples)
    lately.set(0);
    let first = start(None, None).1;
    let mut other = wav(24_000, 600);
    other.iter_mut().skip(44).for_each(|b| *b ^= 0x5a);
    mem.put("/p/mods/mooki/tune/tune.wav", other);
    let second = start(None, None).1;
    assert!(second != first, "made of the other file");
    // (saved as the folder's key was taken, and then put back: the folder is not taken as made of the first)
    let mut third = wav(24_000, 600);
    third.iter_mut().skip(44).for_each(|b| *b ^= 0x33);
    mem.put("/p/mods/mooki/tune/tune.wav", third.clone());
    let (_, saved, dir) = start(None, Some(wav(24_000, 600)));
    assert_eq!(saved, first, "made of the file as it was saved");
    assert!(mem.get(dir.join("plan.json")).is_none(), "its folder is not whole");
    mem.put("/p/mods/mooki/tune/tune.wav", third);
    let (_, again, same) = start(None, None);
    assert_eq!(same, dir, "the same folder");
    assert!(again != first && again != second, "made of the file as it is");
    assert!(mem.get(dir.join("plan.json")).is_some(), "and whole now");
}

/// A sound that could not be written (a full disk, a file held): its folder is not taken as whole, and the next start
/// makes it.
#[test]
fn a_sound_not_written_is_made_at_the_next_start() {
    const STREAM: &str = "Sound/Resource/Stream/BGM_Field.bwav";
    let mem = Arc::new(MemDisk::new());
    content_mod(&mem, "mooki/tune", "sound {\"replace\": \"BGM_Field\", \"file\": \"tune.wav\"}", "\"content.add\"");
    mem.put("/p/profile.json", "{\"mods\":[{\"id\":\"mooki/tune\",\"granted\":[\"content.add\"]}]}");
    mem.put("/p/mods/mooki/tune/tune.wav", wav(24_000, 2400));
    let mut rom = boots_game(&mem);
    rom.game.insert(STREAM.to_owned(), content::assets::bwav::write(&vec![0i16; 2 * 4800], 2, None).unwrap());
    let start = || {
        let mut stage = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
        let mut l = Loader::new(config(&mem, &[]));
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        let dir = l.rows()[l.row("mooki/tune").unwrap()].content_out.clone().unwrap();
        (mem.get(dir.join("romfs").join(STREAM)).is_some(), mem.get(dir.join("plan.json")).is_some())
    };
    *rom.refuse.lock().unwrap() = Some("BGM_Field.bwav".to_owned());
    assert_eq!(start(), (false, false), "not written: not whole");
    *rom.refuse.lock().unwrap() = None;
    assert_eq!(start(), (true, true), "made at the next start");
}

/// A folder another run is preparing (stamped as it starts, its plan not written yet) is not swept, though it sorts as
/// the oldest; one that run left half made and old is.
#[test]
fn a_folder_in_the_making_is_left_by_the_sweep() {
    let disk = Arc::new(MemDisk::new());
    let base = std::path::PathBuf::from("/g/modcache/content");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    let hex = |n: u64| format!("{n:016x}");
    for n in 1..=4u64 {
        disk.put(base.join(hex(0xb0 + n)).join("plan.json"), "{}");
    }
    // (another run's, its images still being made: the stamp, some made files, no plan)
    let making = base.join(hex(0xa0));
    disk.put(making.join("used"), "");
    disk.put(making.join("romfs").join("Tex").join("a.bntx.zs"), "x");
    assert_eq!(l.sweep_content(), 0, "five old folders, one in the making: none removed");
    assert!(disk.get(making.join("romfs").join("Tex").join("a.bntx.zs")).is_some());
    // (a folder with neither: no run is making it)
    disk.put(base.join(hex(0xa1)).join("romfs").join("b"), "x");
    assert_eq!(l.sweep_content(), 1, "the one no run stamped");
    assert!(disk.get(base.join(hex(0xa1)).join("romfs").join("b")).is_none());
}

/// The content folder a start takes is stamped as in use when it is chosen: before anything else is written in it when
/// it is made, and again when it was made before (a run sweeping beside this one sees it in use, not old).
#[test]
fn a_content_folder_is_stamped_before_it_is_made_and_when_it_was_made_before() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    let mem = Arc::new(MemDisk::new());
    alias_mod(&mem, &[(FROM, "Model/A.bfres.zs")]);
    let mut rom = boots_game(&mem);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    for again in [false, true] {
        let disk = Arc::new(FaultDisk { mem: Arc::clone(&mem), ..Default::default() });
        let mut stage = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
        let mut l = Loader::new(LoaderConfig { disk: Arc::clone(&disk) as Arc<dyn Disk>, ..config(&mem, &[]) });
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        let dir = l.rows()[l.row("mooki/alias").unwrap()].content_out.clone().unwrap();
        let written = disk.written.lock().unwrap();
        let mut inside = written.iter().filter(|p| p.starts_with(&dir));
        assert_eq!(inside.next(), Some(&dir.join("used")), "made before: {again}");
        if !again {
            assert_eq!(inside.next(), Some(&dir.join("made.txt")), "the made files it takes, for a sweep beside it");
        }
        assert_eq!(inside.next().is_none(), again, "made before: nothing else is written");
    }
}

/// Each folder of a stage's outputs is on the disk, with every file in it, before the plan that says they are whole.
#[test]
fn a_content_folders_names_are_on_the_disk_before_its_plan() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    let mem = Arc::new(MemDisk::new());
    alias_mod(&mem, &[(FROM, "Model/A.bfres.zs"), (FROM, "Tex/B.bfres.zs")]);
    let mut rom = boots_game(&mem);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    let disk = Arc::new(FaultDisk { mem: Arc::clone(&mem), ..Default::default() });
    let mut stage = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
    let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
    let mut l = Loader::new(LoaderConfig { disk: Arc::clone(&disk) as Arc<dyn Disk>, ..config(&mem, &[]) });
    l.scan();
    assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
    let dir = l.rows()[l.row("mooki/alias").unwrap()].content_out.clone().unwrap();
    let synced = disk.synced.lock().unwrap();
    for (folder, file) in [("", "romfs"), ("romfs", "Tex"), ("romfs/Model", "A.bfres.zs"), ("romfs/Tex", "B.bfres.zs")]
    {
        let (_, there, plan) =
            synced.iter().find(|(p, ..)| *p == dir.join(folder)).unwrap_or_else(|| panic!("{folder}"));
        assert!(there.iter().any(|n| n == file), "{folder}: {there:?}");
        assert!(!plan, "{folder}: the plan is there already");
    }
    assert!(synced.iter().all(|(.., plan)| !plan), "none again once the plan is there");
    assert!(mem.get(dir.join("plan.json")).is_some());
}

/// A folder the sweep could not remove whole has no plan left, so a later start makes it again; one whose plan cannot be
/// removed is left as it was.
#[test]
fn a_folder_removed_in_part_is_not_taken_as_made() {
    let old = std::path::PathBuf::from("/g/modcache/content/00000000000000a0");
    // (in the order a folder is listed, before its plan, and after)
    for held in ["packs/a.txt", "romfs/b.bin", "plan.json"] {
        let mem = Arc::new(MemDisk::new());
        for f in ["packs/a.txt", "plan.json", "romfs/b.bin"] {
            mem.put(old.join(f), "x");
        }
        for n in 1..=4 {
            mem.put(old.with_file_name(format!("{:016x}", 0xb0 + n)).join("plan.json"), "{}");
        }
        let disk = Arc::new(FaultDisk { mem: Arc::clone(&mem), held: Some(old.join(held)), ..Default::default() });
        let mut l = Loader::new(LoaderConfig { disk: Arc::clone(&disk) as Arc<dyn Disk>, ..config(&mem, &[]) });
        l.scan();
        assert_eq!(l.sweep_content(), 0, "{held} is held: not removed whole");
        let left = ["packs/a.txt", "plan.json", "romfs/b.bin"].map(|f| mem.get(old.join(f)).is_some());
        if held == "plan.json" {
            assert_eq!(left, [true; 3], "its plan held: the folder is whole");
        } else {
            assert!(!left[1], "{held} held: its plan is gone");
            // (and gone on the disk before any other file goes)
            let synced = disk.synced.lock().unwrap();
            assert_eq!(*synced, [(old.clone(), vec!["packs".to_owned(), "romfs".to_owned()], false)]);
        }
    }
}

/// A folder another run chose, and stamped, while the sweep removed the ones before it was used lately: it stays.
#[test]
fn a_folder_chosen_while_the_sweep_runs_is_left() {
    let mem = Arc::new(MemDisk::new());
    let dir = |n: u64| std::path::PathBuf::from(format!("/g/modcache/content/{n:016x}"));
    for n in [0xa0, 0xa1, 0xb1, 0xb2, 0xb3, 0xb4] {
        mem.put(dir(n).join("plan.json"), "{}");
    }
    let disk = FaultDisk { mem: Arc::clone(&mem), chosen: Some(dir(0xa1)), ..Default::default() };
    let mut l = Loader::new(LoaderConfig { disk: Arc::new(disk), ..config(&mem, &[]) });
    l.scan();
    assert!(mem.get(dir(0xa1).join("used")).is_none(), "not chosen before the sweep");
    assert_eq!(l.sweep_content(), 1, "two are old, one of them chosen since");
    assert!(mem.get(dir(0xa0).join("plan.json")).is_none());
    assert!(mem.get(dir(0xa1).join("plan.json")).is_some());
}

/// A run refused the folder's lock marks it as the sweep takes its plan: the outputs it serves stay.
#[test]
fn a_folder_marked_as_the_sweep_takes_its_plan_keeps_its_outputs() {
    let mem = Arc::new(MemDisk::new());
    let dir = |n: u64| std::path::PathBuf::from(format!("/g/modcache/content/{n:016x}"));
    for n in [0xa0, 0xb1, 0xb2, 0xb3, 0xb4] {
        mem.put(dir(n).join("plan.json"), "{}");
        mem.put(dir(n).join("romfs/b.bin"), "b");
    }
    let disk = FaultDisk { mem: Arc::clone(&mem), marked: Some(dir(0xa0)), ..Default::default() };
    let mut l = Loader::new(LoaderConfig { disk: Arc::new(disk), ..config(&mem, &[]) });
    l.scan();
    assert_eq!(l.sweep_content(), 0, "the one that is old was chosen meanwhile");
    assert!(mem.get(dir(0xa0).join("romfs/b.bin")).is_some());
}

/// Another run's start that chooses a folder as the sweep looks at it has its lock, and the folder stays whole; one that
/// chooses it as the sweep removes it does not get the lock before it is gone.
#[test]
fn a_start_never_takes_a_folder_the_sweep_removes() {
    let dir = |n: u64| std::path::PathBuf::from(format!("/g/modcache/content/{n:016x}"));
    for at_removal in [false, true] {
        let mem = Arc::new(MemDisk::new());
        for n in [0xa0, 0xa1, 0xb1, 0xb2, 0xb3, 0xb4] {
            mem.put(dir(n).join("plan.json"), "{}");
        }
        let (folder, lock) = (dir(0xa1), super::stage::lock_path(&dir(0xa1)));
        let taker = Some(Taker { folder, lock, at_removal, held: std::sync::Mutex::default() });
        let disk = Arc::new(FaultDisk { mem: Arc::clone(&mem), taker, ..Default::default() });
        let mut l = Loader::new(LoaderConfig { disk: Arc::clone(&disk) as Arc<dyn Disk>, ..config(&mem, &[]) });
        l.scan();
        let swept = l.sweep_content();
        let taken = disk.taker.as_ref().unwrap().held.lock().unwrap().is_some();
        assert_eq!(taken, !at_removal, "chosen as it is removed: {at_removal}");
        assert_eq!(mem.get(dir(0xa1).join("plan.json")).is_some(), taken, "there for the one that took it alone");
        assert_eq!(swept, if taken { 1 } else { 2 });
    }
}

/// A run holds the folders it took until it ends, however old their stamps are; then a sweep may remove them.
#[test]
fn a_run_holds_the_content_folders_it_took_until_it_ends() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    let mem = Arc::new(MemDisk::new());
    alias_mod(&mem, &[(FROM, "Model/A.bfres.zs")]);
    let mut rom = boots_game(&mem);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    let start = |disk: Arc<dyn Disk>| {
        let mut stage = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
        let mut l = Loader::new(LoaderConfig { disk, ..config(&mem, &[]) });
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        let dir = l.rows()[l.row("mooki/alias").unwrap()].content_out.clone().unwrap();
        (l, dir)
    };
    let (first, dir) = start(Arc::clone(&mem) as Arc<dyn Disk>);
    // (four newer ones by name: a memory disk's files have no time, so the stamp of the first is as an old one)
    for n in 0..4 {
        mem.put(dir.with_file_name(format!("{:016x}", u64::MAX - n)).join("plan.json"), "{}");
    }
    let mut other = Loader::new(config(&mem, &[]));
    other.scan();
    assert_eq!(other.sweep_content(), 0, "a run has it");
    assert!(mem.get(dir.join("plan.json")).is_some());
    drop(first);
    assert_eq!(other.sweep_content(), 1, "the run ended");
    assert!(mem.get(dir.join("plan.json")).is_none());
    // (a sweep that holds the lock as a start chooses the folder: waited for, then the folder is made and held)
    let lock = super::stage::lock_path(&dir);
    let sweeping = mem.file_lock(&lock, true);
    let (again, same) = std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(sweeping);
        });
        start(Arc::clone(&mem) as Arc<dyn Disk>)
    });
    assert_eq!(same, dir);
    assert!(matches!(mem.file_lock(&lock, true), Locking::Busy), "held by the start that waited");
    drop(again);
    // (a disk with no locks: the start goes on, and a sweep removes nothing)
    mem.remove_file(&dir.join("plan.json"));
    let none = Arc::new(FaultDisk { mem: Arc::clone(&mem), no_locks: true, ..Default::default() });
    drop(start(Arc::clone(&none) as Arc<dyn Disk>));
    let mut other = Loader::new(LoaderConfig { disk: none, ..config(&mem, &[]) });
    other.scan();
    assert_eq!(other.sweep_content(), 0, "no lock to hold: none removed");
}

/// A start the disk refused the lock still uses its folder: a sweep that is given that lock later leaves it, also after
/// another run that had the lock has used the same folder.
#[test]
fn a_sweep_leaves_a_folder_whose_run_was_refused_its_lock() {
    const FROM: &str = "Model/Hero_Demo.Skeleton.bfres.zs";
    let mem = Arc::new(MemDisk::new());
    alias_mod(&mem, &[(FROM, "Model/A.bfres.zs")]);
    let mut rom = boots_game(&mem);
    rom.game.insert(FROM.to_owned(), b"the game's skeleton".to_vec());
    let start = |disk: Arc<dyn Disk>| {
        let mut stage = Services::for_tests(Arc::clone(&mem) as Arc<dyn Disk>);
        let mut run = Declares { disk: Arc::clone(&mem), ran: Vec::new() };
        let mut l = Loader::new(LoaderConfig { disk, ..config(&mem, &[]) });
        l.scan();
        assert_eq!(l.content_stage(&mut stage, &mut run, rom.stage()), 1);
        let dir = l.rows()[l.row("mooki/alias").unwrap()].content_out.clone().unwrap();
        (l, dir)
    };
    let refused = Arc::new(FaultDisk { mem: Arc::clone(&mem), no_locks: true, ..Default::default() });
    let (still_running, dir) = start(refused);
    for n in 0..4 {
        mem.put(dir.with_file_name(format!("{:016x}", u64::MAX - n)).join("plan.json"), "{}");
    }
    let sweep = || {
        let mut other = Loader::new(config(&mem, &[]));
        other.scan();
        other.sweep_content()
    };
    assert_eq!(sweep(), 0, "the sweep has the lock the run was refused");
    let (second, same) = start(Arc::clone(&mem) as Arc<dyn Disk>);
    assert_eq!(same, dir);
    drop(second);
    assert_eq!(sweep(), 0, "a run with the lock came and went: the first still serves the folder");
    assert!(mem.get(dir.join("plan.json")).is_some());
    drop(still_running);
}

/// A folder made or served in the last two days is not another run's to remove; one with no time known, or older, is.
#[test]
fn a_folder_used_lately_is_left_by_the_sweep() {
    let day = 24 * 3600 * 10_000_000u64;
    let now = 100 * day;
    assert!(super::stage::recently(now - day, now));
    assert!(super::stage::recently(now, now));
    assert!(!super::stage::recently(now - 3 * day, now));
    assert!(!super::stage::recently(0, now), "a time not known is no use to go by");
}

/// An evicted folder is removed whole: an alias may go 24 folders below `romfs`.
#[test]
fn an_evicted_folder_with_a_deep_alias_is_removed_whole() {
    let disk = Arc::new(MemDisk::new());
    let base = std::path::PathBuf::from("/g/modcache/content");
    let mut deep = base.join("00000000000000a0").join("romfs");
    for k in 0..24 {
        deep = deep.join(format!("d{k}"));
    }
    disk.put(deep.join("f.bin"), "x");
    disk.put(base.join("00000000000000a0").join("plan.json"), "{}");
    let mut l = Loader::new(config(&disk, &[]));
    l.scan();
    for n in 1..=4u64 {
        disk.put(base.join(format!("{:016x}", 0xb0 + n)).join("plan.json"), "{}");
    }
    assert_eq!(l.sweep_content(), 1);
    assert!(disk.get(deep.join("f.bin")).is_none());
    assert!(disk.get(base.join("00000000000000a0").join("plan.json")).is_none());
}

/// The settings page a mod mounts is told the Mods tab: under the tab's heading, or bare when its title is empty; none
/// while it has none mounted, or while the player has taken its permission back.
#[test]
fn the_mods_tab_is_told_of_a_mods_own_settings_page_while_it_may_show_one() {
    let disk = Arc::new(MemDisk::new());
    disk.put("/p/mods/a/on/mod.toml", script_mod("a/on", "") + "optionalPermissions = [\"ui.settings\"]\n");
    disk.put("/p/mods/a/on/main.js", "");
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/on","on":true,"granted":["ui.settings"]}]}"#);
    let main = MainThread::for_tests();
    let (mut l, mut services) = started_on(&disk, config(&disk, &[]));
    let told = |l: &mut Loader, services: &mut Services| {
        let _ = l.tab().snapshot(true);
        // (a switch of the player's: made in one frame, the mod's in the next)
        for _ in 0..2 {
            l.frame(&main, services, &mut Scripts::default());
        }
        let snap = l.tab().snapshot(false);
        let row = snap.rows.iter().find(|r| r.id == "a/on").expect("its row");
        crate::services::mods_host::row_json(row)["page"]["settingsPage"].clone()
    };
    let id = crate::call::ModId::new("a/on");
    services.ui.borrow_mut().mods.insert(id.clone(), crate::services::ui::UiMod::default());
    let grants = game_ui::shadow::Grants { hud: false, window: false, settings: true, world: false, pause: false };
    let none = serde_json::Value::Null;
    for (batch, page) in [
        (r#"[["create",1,"Box",null]]"#, none.clone()),
        (r#"[["mount",1,"settings",null]]"#, "headed".into()),
        (r#"[["unmount",1]]"#, none.clone()),
        (r#"[["mount",1,"settings",{"title":""}]]"#, "bare".into()),
    ] {
        services.ui_commit_text(&id, grants, batch, &[], &mut |_| false).unwrap();
        assert_eq!(told(&mut l, &mut services), page, "{batch}");
    }
    for (on, page) in [(false, none), (true, "bare".into())] {
        l.tab().edit(Edit::Permission { id: "a/on".into(), name: "ui.settings".into(), on });
        assert_eq!(told(&mut l, &mut services), page, "its permission: {on}");
    }
}

/// #4048: a mod's page in the Mods tab has its own settings' label, help and choices in the menu's language, each looked
/// up in its `strings/` (a mod not started: read from its folder; one running: as its `t` reads them), else as written;
/// the game's own rows (Sound volume) as they are, worded by the Mods tab.
#[test]
fn a_pages_settings_are_in_the_menus_language_from_the_mods_strings() {
    use host_sys::settings_link::{LsRendererStatus, fake_set};
    let _one = crate::services::settings_host::FAKE_RENDERER.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    host_sys::fake::reset();
    let mut st = LsRendererStatus::default();
    st.menu_lang[..2].copy_from_slice(b"fr");
    fake_set(None, Some(st));
    let disk = Arc::new(MemDisk::new());
    let settings = "\n[[settings]]\nid = \"speed\"\ntype = \"choice\"\nlabel = \"Speed\"\nhelp = \"How fast it goes.\"\n\
                    options = [\"Slow\", \"Fast\"]\n\n[[settings]]\nid = \"plain\"\ntype = \"toggle\"\nlabel = \"Plain\"\n";
    let fr = r#"{"Speed": "Vitesse", "How fast it goes.": "Sa vitesse.", "Fast": "Rapide", "Sound volume": "Non"}"#;
    for (id, perms) in [("a/on", "\"ui.settings\""), ("a/off", "\"audio\"")] {
        disk.put(format!("/p/mods/{id}/mod.toml"), format!("{}{settings}", script_mod(id, perms)));
        disk.put(format!("/p/mods/{id}/main.js"), "");
        disk.put(format!("/p/mods/{id}/strings/fr.json"), fr);
    }
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/on","on":true},{"id":"a/off","on":false}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[l.row("a/on").unwrap()].state, State::Running);
    assert_eq!(l.rows()[l.row("a/off").unwrap()].state, State::Off);
    let _ = l.tab().snapshot(true);
    l.frame(&main, &mut services, &mut s);
    let snap = l.tab().snapshot(false);
    for (id, labels) in [("a/on", &["Vitesse", "Plain"][..]), ("a/off", &["Vitesse", "Plain", "Sound volume"][..])] {
        let page = snap.rows.iter().find(|r| r.id == id).and_then(|r| r.page.as_ref()).expect("its page");
        let shown: Vec<&str> = page.settings.iter().map(|r| r.spec.label.as_str()).collect();
        assert_eq!(shown, labels, "{id}: its labels in French, the game's row as it is");
        assert_eq!(page.settings[0].spec.help.as_deref(), Some("Sa vitesse."), "{id}");
        assert_eq!(page.settings[1].spec.help, None, "{id}");
        let crate::manifest::SettingType::Choice { options } = &page.settings[0].spec.kind else { panic!("{id}") };
        assert_eq!(options, &["Slow", "Rapide"], "{id}: a choice its strings lack as written");
        // (#4105 F11: no debug page mounted, so neither its line nor its key's row; a/on's key kept for play)
        assert!(!page.debug_page, "{id}: no debug page mounted");
        assert!(page.debug_key_shown().is_none(), "{id}: no Open debug page key row");
        let row = crate::services::mods_host::row_json(snap.rows.iter().find(|r| r.id == id).expect("its row"));
        assert!(row["page"]["debugKey"].is_null(), "{id}: {row}");
        assert_eq!(row["page"]["settingCount"], page.settings.len(), "{id}");
    }
    let on = snap.rows.iter().find(|r| r.id == "a/on").and_then(|r| r.page.as_ref()).expect("its page");
    assert!(on.debug_key.is_some(), "a/on asks for ui.settings: its key kept, for a page it mounts later");

    // (#4105 F10: a mod that is off updated on disk, its strings changed: the page reads them again)
    disk.put("/p/mods/a/off/strings/fr.json", r#"{"Speed": "Allure", "How fast it goes.": "Son allure."}"#);
    let _ = l.tab().snapshot(true);
    l.frame(&main, &mut services, &mut s);
    let snap = l.tab().snapshot(false);
    let page = snap.rows.iter().find(|r| r.id == "a/off").and_then(|r| r.page.as_ref()).expect("its page");
    assert_eq!(page.settings[0].spec.label, "Allure", "its new strings");
    assert_eq!(page.settings[0].spec.help.as_deref(), Some("Son allure."));
    let crate::manifest::SettingType::Choice { options } = &page.settings[0].spec.kind else { panic!("a choice") };
    assert_eq!(options, &["Slow", "Fast"], "a word its new strings lack: as written");
    fake_set(None, None);
}

/// A mod with no script (it only loads: no runtime, nothing started) declares no settings at its start, but choosing
/// a preset on its page in the Mods tab still fills in the rows it sets (`presetValues`), from its manifest: every row
/// stays editable, and Custom's own values come back. Switched off, its page fills in the same.
#[test]
fn a_mod_with_no_script_fills_in_the_rows_its_preset_sets() {
    let disk = Arc::new(MemDisk::new());
    disk.put(
        "/p/mods/a/rando/mod.toml",
        "id = \"a/rando\"\nname = \"R\"\nversion = \"1.0.0\"\n\n[[settings]]\nid = \"preset\"\ntype = \"choice\"\n\
         label = \"Preset\"\noptions = [\"Custom\", \"Beginner\"]\n\n[[settings]]\nid = \"count\"\ntype = \"choice\"\n\
         label = \"Count\"\noptions = [\"One\", \"Two\", \"Three\"]\n\
         presetValues = { setting = \"preset\", values = { Beginner = 2 } }\n",
    );
    disk.put("/p/profile.json", r#"{"v":1,"mods":[{"id":"a/rando","on":true}]}"#);
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts::default();
    let frames = |l: &mut Loader, services: &mut Services, s: &mut Scripts| {
        for _ in 0..2 {
            l.frame(&main, services, s);
        }
    };
    frames(&mut l, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/rando").unwrap()].state, State::Content, "it loads, nothing started");
    assert!(s.started.is_empty());
    let row = |l: &mut Loader, services: &mut Services, s: &mut Scripts, key: &str| {
        let _ = l.tab().snapshot(true);
        l.frame(&main, services, s);
        let snap = l.tab().snapshot(false);
        let page = snap.rows.iter().find(|r| r.id == "a/rando").and_then(|r| r.page.clone()).expect("its page");
        let row = page.settings.iter().find(|r| r.spec.id == key).cloned().expect("its row");
        (row.value, row.editable, row.preset_changed)
    };
    let set = |l: &mut Loader, services: &mut Services, s: &mut Scripts, key: &str, json: &str| {
        l.tab().edit(Edit::Setting { id: "a/rando".into(), key: key.into(), json: Some(json.into()) });
        frames(l, services, s);
    };
    // (Custom: the player's Two)
    set(&mut l, &mut services, &mut s, "count", "1");
    assert_eq!(row(&mut l, &mut services, &mut s, "count"), ("1".into(), true, false));
    // (Beginner: Three filled in, still editable; changed after, the preset's row says so)
    set(&mut l, &mut services, &mut s, "preset", "1");
    assert_eq!(row(&mut l, &mut services, &mut s, "count"), ("2".into(), true, false), "Beginner's Three");
    set(&mut l, &mut services, &mut s, "count", "0");
    assert_eq!(row(&mut l, &mut services, &mut s, "count").0, "0", "the player's change taken");
    assert!(row(&mut l, &mut services, &mut s, "preset").2, "Beginner (changed)");
    // (switched off, at the next start: Beginner again fills in, Custom brings Two back)
    l.tab().edit(Edit::Switch { id: "a/rando".into(), on: false });
    frames(&mut l, &mut services, &mut s);
    assert!(services.storage.get_mut().wait_written(5_000_000_000), "written before the next start reads it");
    drop((l, services));
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    frames(&mut l, &mut services, &mut s);
    assert_eq!(l.rows()[l.row("a/rando").unwrap()].state, State::Off, "off at the next start");
    set(&mut l, &mut services, &mut s, "preset", "1");
    assert_eq!(row(&mut l, &mut services, &mut s, "count"), ("2".into(), true, false), "off: Beginner fills in");
    set(&mut l, &mut services, &mut s, "preset", "0");
    assert_eq!(row(&mut l, &mut services, &mut s, "count"), ("1".into(), true, false), "Custom: the player's Two");
}

/// Two mods sharing `items.rewards` (their rewards took it shared) and `r/rando`, which declares it in its manifest,
/// listed off: the disk and the running loader, after the start's frames.
fn sharers_and_a_declarer(rando_on: bool) -> (Arc<MemDisk>, Services, Loader, Scripts) {
    sharers_and_a_declarer_of(rando_on, false)
}

/// The same, `r/rando` with files of its own the start serves when `files`: a script mod whose switch needs a restart
/// of the game (its row is not live).
fn sharers_and_a_declarer_of(rando_on: bool, files: bool) -> (Arc<MemDisk>, Services, Loader, Scripts) {
    let disk = Arc::new(MemDisk::new());
    if files {
        disk.put("/p/mods/r/rando/romfs/UI/x.bin", "x");
    }
    for id in ["a/chests", "b/prizes"] {
        disk.put(format!("/p/mods/{id}/mod.toml"), script_mod(id, ""));
        disk.put(format!("/p/mods/{id}/main.js"), "");
    }
    disk.put("/p/mods/r/rando/mod.toml", format!("{}claims = [\"items.rewards\"]\n", script_mod("r/rando", "")));
    disk.put("/p/mods/r/rando/main.js", "");
    disk.put(
        "/p/profile.json",
        format!(
            r#"{{"v":1,"mods":[{{"id":"a/chests","on":true}},{{"id":"b/prizes","on":true}},{{"id":"r/rando","on":{rando_on}}}]}}"#
        ),
    );
    let main = MainThread::for_tests();
    let mut services = Services::for_tests(Arc::clone(&disk) as Arc<dyn Disk>);
    let mut l = Loader::new(config(&disk, &[]));
    l.start(&main, &mut services);
    let mut s = Scripts { fail: rando_on.then(|| "r/rando".to_owned()), ..Scripts::default() };
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    for id in ["a/chests", "b/prizes"] {
        let i = l.row(id).expect("its row");
        assert_eq!(l.rows()[i].state, State::Running, "{id}: {}", l.rows()[i].why);
    }
    (disk, services, l, s)
}

/// F1 of #3783: a mod that declares a shared claim (`items.rewards`, a randomizer) turned on in the Mods tab while
/// other running mods share that claim is kept off: not loaded, never started, its reason naming the claim and the
/// mods that share it, and the claim not declared for it (the sharers go on adding places). Once they stop it starts
/// by itself, the claim declared for it again (another mod's take refused naming it).
#[test]
fn a_declarer_turned_on_while_others_share_its_claim_is_kept_off_until_they_stop() {
    let main = MainThread::for_tests();
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer(false);
    for id in ["a/chests", "b/prizes"] {
        services.claims.get_mut().take_shared(&main, id, "items.rewards").unwrap();
    }
    let r = l.row("r/rando").expect("its row");
    l.tab().edit(Edit::Switch { id: "r/rando".into(), on: true });
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    let why = &l.rows()[r].why;
    assert!(why.contains("items.rewards") && why.contains("a/chests") && why.contains("b/prizes"), "{why}");
    assert!(!s.calls.iter().any(|c| c == "start r/rando"), "never started: {:?}", s.calls);
    assert_eq!(services.claims.borrow().declarer("items.rewards", "c/other"), None, "not declared for it");
    services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").expect("the sharers go on");
    // (the sharers stop: it starts, the claim its alone)
    for id in ["a/chests", "b/prizes"] {
        l.tab().edit(Edit::Switch { id: id.into(), on: false });
    }
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(services.claims.borrow().holders("items.rewards"), Vec::<&str>::new(), "given back as they stopped");
    assert_eq!(l.rows()[r].state, State::Running, "{}", l.rows()[r].why);
    let e = services.claims.get_mut().take_shared(&main, "c/other", "items.rewards").unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("r/rando"), "declared for it again");
}

/// The same at a declarer's Start again (its start failed): kept off while other mods share the claim, and started
/// once they stop with its claim declared again (a stop undeclares it; before, a restarted declarer ran undeclared
/// and shared the claim it declares).
#[test]
fn a_declarer_started_again_while_others_share_its_claim_is_kept_off_and_declared_once_it_starts() {
    let main = MainThread::for_tests();
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer(true);
    let r = l.row("r/rando").expect("its row");
    assert_eq!(l.rows()[r].state, State::Failed, "{}", l.rows()[r].why);
    services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").unwrap();
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    assert!(l.rows()[r].why.contains("a/chests"), "{}", l.rows()[r].why);
    assert!(!s.calls.iter().any(|c| c == "start r/rando"), "never started: {:?}", s.calls);
    l.tab().edit(Edit::Switch { id: "a/chests".into(), on: false });
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::Running, "{}", l.rows()[r].why);
    let e = services.claims.get_mut().take_shared(&main, "b/prizes", "items.rewards").unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("r/rando"), "declared for it again");
}

/// A declarer's Start again (its start failed) with no other mod holding its claim: it starts with the claim declared
/// for it again, so another mod's take is refused naming it (a stop undeclares its claims; before, it ran undeclared
/// and shared the claim it declares).
#[test]
fn a_declarer_started_again_declares_its_claim_again() {
    let main = MainThread::for_tests();
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer(true);
    let r = l.row("r/rando").expect("its row");
    assert_eq!(l.rows()[r].state, State::Failed, "{}", l.rows()[r].why);
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::Running, "{}", l.rows()[r].why);
    let e = services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("r/rando"), "declared for it again");
}

/// F12 of #3783: a declarer whose switch needs a restart of the game (a script mod with files the start serves: no
/// switch pass starts its row), its start failed, started again while other mods share its claim: kept off as the
/// others are, and the Start again is kept for it, tried again when the claim is given back (the sharers remove
/// their last rule, or stop). Before, the Start again was used up: the row stayed not loaded for the session, and
/// its page offered no Start again.
#[test]
fn a_restart_kept_off_by_sharers_is_tried_again_for_a_mod_whose_switch_needs_a_restart() {
    let main = MainThread::for_tests();
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer_of(true, true);
    let r = l.row("r/rando").expect("its row");
    assert!(!l.rows()[r].live, "its files are the start's: its switch needs a restart of the game");
    assert_eq!(l.rows()[r].state, State::Failed, "{}", l.rows()[r].why);
    for id in ["a/chests", "b/prizes"] {
        services.claims.get_mut().take_shared(&main, id, "items.rewards").unwrap();
    }
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    let why = l.rows()[r].why.clone();
    assert!(why.contains("items.rewards") && why.contains("a/chests") && why.contains("b/prizes"), "{why}");
    assert!(!s.calls.iter().any(|c| c == "start r/rando"), "never started: {:?}", s.calls);
    // (one of the two gives it back: the other still shares it, the row waits on)
    services.claims.get_mut().release(&main, "a/chests", "items.rewards");
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    assert!(!s.calls.iter().any(|c| c == "start r/rando"), "never started: {:?}", s.calls);
    // (the last gives it back, still running: the Start again kept for it is done now, the claim its alone)
    services.claims.get_mut().release(&main, "b/prizes", "items.rewards");
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::Running, "{}", l.rows()[r].why);
    assert_eq!(s.calls.iter().filter(|c| *c == "start r/rando").count(), 1, "started, once: {:?}", s.calls);
    let e = services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("r/rando"), "declared for it again");
}

/// The same when the sharers stop (the claim is free as the last of them goes), and a Start again the player takes
/// back by switching the mod off (off at the next start) is not done behind them.
#[test]
fn a_restart_kept_off_by_sharers_is_done_when_they_stop_and_dropped_when_the_mod_is_switched_off() {
    let main = MainThread::for_tests();
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer_of(true, true);
    let r = l.row("r/rando").expect("its row");
    services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").unwrap();
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    l.tab().edit(Edit::Switch { id: "a/chests".into(), on: false });
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::Running, "{}", l.rows()[r].why);
    let e = services.claims.get_mut().take_shared(&main, "b/prizes", "items.rewards").unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("r/rando"), "declared for it again");

    // (switched off while it waits: the claim given back starts nothing)
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer_of(true, true);
    let r = l.row("r/rando").expect("its row");
    services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").unwrap();
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    l.tab().edit(Edit::Switch { id: "r/rando".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    services.claims.get_mut().release(&main, "a/chests", "items.rewards");
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_ne!(l.rows()[r].state, State::Running, "{}", l.rows()[r].why);
    assert!(!s.calls.iter().any(|c| c == "start r/rando"), "never started: {:?}", s.calls);
}

/// F12 of #3783 (review 7556): a Start again asked of a mod already switched off for the next game start (its switch
/// needs a restart of the game, so it is still this session's mod, and a Start again with no sharer starts it now) and
/// kept off by the mods that share its claim is done once they give it back, as it would have been at once: it is not
/// left waiting behind a switch that only says what the next start loads. It stays off for that start.
#[test]
fn a_restart_kept_off_by_sharers_is_done_for_a_mod_already_switched_off_for_the_next_start() {
    let main = MainThread::for_tests();
    // (no sharer: a Start again of a mod switched off for the next start starts it in this session)
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer_of(true, true);
    let r = l.row("r/rando").expect("its row");
    l.tab().edit(Edit::Switch { id: "r/rando".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    assert!(!l.rows()[r].live && !l.rows()[r].enabled, "switched off for the next start");
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::Running, "with no sharer: {}", l.rows()[r].why);

    // (the same, kept off by a sharer: done when the claim is given back)
    let (_disk, mut services, mut l, mut s) = sharers_and_a_declarer_of(true, true);
    let r = l.row("r/rando").expect("its row");
    l.tab().edit(Edit::Switch { id: "r/rando".into(), on: false });
    l.frame(&main, &mut services, &mut s);
    services.claims.get_mut().take_shared(&main, "a/chests", "items.rewards").unwrap();
    s.fail = None;
    assert!(l.restart("r/rando"));
    for _ in 0..3 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::NotLoaded, "{}", l.rows()[r].why);
    assert!(l.rows()[r].why.contains("a/chests"), "{}", l.rows()[r].why);
    services.claims.get_mut().release(&main, "a/chests", "items.rewards");
    for _ in 0..4 {
        l.frame(&main, &mut services, &mut s);
    }
    assert_eq!(l.rows()[r].state, State::Running, "kept off, then given the claim back: {}", l.rows()[r].why);
    assert_eq!(s.calls.iter().filter(|c| *c == "start r/rando").count(), 1, "started, once: {:?}", s.calls);
    let e = services.claims.get_mut().take_shared(&main, "b/prizes", "items.rewards").unwrap_err();
    assert_eq!(e.fields[1].as_deref(), Some("r/rando"), "declared for it again");
    assert!(!l.rows()[r].enabled, "still off for the next start");
}
