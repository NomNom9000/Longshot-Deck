//! The source, browse and install ops on a fake network: every source kind, repos' keys and signatures, a single
//! git mod's tags and branch, `.lsmod` sources, installs checked by their content hash, updates, removes, a clash
//! between two sources, and the game's forged requests.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use serde_json::{Value, json};

use super::{Env, perform};
use crate::download::Downloaded;
use crate::net::{FakeNet, FakeRepo, Net, NetError, Remote, Watch};
use crate::ops::{
    Caller, DetailsArgs, GcArgs, InstalledArgs, Op, OpError, PathArgs, Pick, PinArgs, RemoveArgs, Replace, SearchArgs,
    Sort, SourceAdd, SourceOrder, SourceUrl, SourcesArgs,
};
use crate::profile::{Pin, Profile};
use crate::repo::tests::{keys, sign};
use crate::sources::{Kind, Listing, Place, Source};
use crate::testing::{FakeBuilder, Scratch};

/// A zip of `files`, stored: a made-up `.lsmod`.
fn lsmod(files: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }
    let n = |v: usize| u32::try_from(v).expect("small");
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let offset = n(out.len());
        let crc = crc32(data);
        let head = |sig: u32, out: &mut Vec<u8>, central: bool| {
            out.extend_from_slice(&sig.to_le_bytes());
            if central {
                out.extend_from_slice(&20u16.to_le_bytes());
            }
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0x0800u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&n(data.len()).to_le_bytes());
            out.extend_from_slice(&n(data.len()).to_le_bytes());
            out.extend_from_slice(&u16::try_from(name.len()).expect("short").to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            if central {
                out.extend_from_slice(&[0u8; 6]);
                // (a name ending in '/' is a folder's entry)
                let mode: u32 = if name.ends_with('/') { 0o040_755 } else { 0o100_644 };
                out.extend_from_slice(&(mode << 16).to_le_bytes());
                out.extend_from_slice(&offset.to_le_bytes());
            }
            out.extend_from_slice(name.as_bytes());
        };
        head(0x0403_4b50, &mut out, false);
        out.extend_from_slice(data);
        head(0x0201_4b50, &mut central, true);
    }
    let cd_offset = n(out.len());
    out.extend_from_slice(&central);
    let count = u16::try_from(files.len()).expect("few");
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&n(central.len()).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// A mod's files: its manifest and a file of its own.
fn mod_files(id: &str, version: &str, extra: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        ("README.md".to_owned(), format!("# {id} {extra}\n").into_bytes()),
        ("mod.toml".to_owned(), format!("id = \"{id}\"\nname = \"{id}\"\nversion = \"{version}\"\n").into_bytes()),
    ]
}

fn borrowed(files: &[(String, Vec<u8>)]) -> Vec<(&str, &[u8])> {
    files.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect()
}

fn hash(files: &[(String, Vec<u8>)]) -> String {
    crate::hash::of_files(borrowed(files))
}

/// `a/hud`'s entry of an `installed` document.
fn hud(inst: &Value) -> &Value {
    inst["mods"].as_array().and_then(|m| m.iter().find(|e| e["id"] == "a/hud")).unwrap_or(&Value::Null)
}

/// A hook run once inside a fetch: what another process does to the sources meanwhile.
type Hook = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// The fake network with a hook run once, before its next fetch: what another command (a second builder, the running
/// game's channel) does to the sources while this one downloads. The tests' deterministic stand-in for two processes
/// changing the same files at once: no threads and no sleeps.
struct HookedNet {
    inner: Rc<FakeNet>,
    hook: Hook,
}

impl HookedNet {
    fn run(&self) {
        if let Some(hook) = self.hook.borrow_mut().take() {
            hook();
        }
    }
}

impl Net for HookedNet {
    fn get(&self, url: &str, cap: u64, watch: &Watch<'_>) -> Result<Vec<u8>, NetError> {
        self.run();
        self.inner.get(url, cap, watch)
    }

    fn download(&self, url: &str, cap: u64, dir: &Path, watch: &Watch<'_>) -> Result<Downloaded, NetError> {
        self.run();
        self.inner.download(url, cap, dir, watch)
    }

    fn git_remote(&self, url: &str) -> Result<Remote, NetError> {
        self.run();
        self.inner.git_remote(url)
    }

    fn git_fetch(&self, url: &str, rev: &str, into: &Path, watch: &Watch<'_>) -> Result<String, NetError> {
        self.run();
        self.inner.git_fetch(url, rev, into, watch)
    }
}

/// A source as the list holds it, for a path (`dir_of`) or as another process would add it.
fn source_at(url: &str, name: &str) -> Source {
    Source {
        url: url.into(),
        path: None,
        kind: Kind::Repo,
        name: name.into(),
        key: None,
        follow_branch: false,
        fetched: None,
        error: None,
    }
}

/// A cancel flag that turns true while the sources' lock is held: a caller cancelling an op once it has the lock (or
/// while it waits for it), the moment the check after the wait is the only one that can see it.
fn cancelled_under_lock(cache: std::path::PathBuf) -> impl Fn() -> bool {
    move || {
        let path = Place::new(&cache).root.join(crate::sources::LOCK);
        let Ok(file) = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path)
        else {
            return false;
        };
        // (the probe's own hold, if it gets one, ends with the file at the end of this call)
        file.try_lock().is_err()
    }
}

/// A test's world: the builder (its cache), a profile and the fake network.
struct World {
    b: FakeBuilder,
    net: Rc<FakeNet>,
    hook: Hook,
    _profiles: Scratch,
}

impl World {
    fn new(name: &str) -> Self {
        let mut b = FakeBuilder::new(name);
        let profiles = Scratch::new(&format!("{name}-profiles"));
        let dir = profiles.path().join("profiles").join("one");
        std::fs::create_dir_all(&dir).unwrap();
        b.profile_dir = Some(dir);
        Self { b, net: Rc::new(FakeNet::default()), hook: Rc::default(), _profiles: profiles }
    }

    /// Runs `f` inside the next fetch this world's ops make.
    fn hook(&self, f: impl FnOnce() + 'static) {
        *self.hook.borrow_mut() = Some(Box::new(f));
    }

    fn net_for_op(&self) -> Rc<dyn Net> {
        Rc::new(HookedNet { inner: self.net.clone(), hook: self.hook.clone() })
    }

    fn op(&self, caller: Caller, op: Op) -> Result<Value, OpError> {
        let net = self.net_for_op();
        self.b.with(|cx| {
            let env = Env { cx, net, id: 7, events: &|_| {}, cancelled: &|| false };
            perform(caller, op, &env)
        })
    }

    /// [`Self::op`] with the caller's cancel flag `cancelled` (asked as the op goes: a test's look at its middle).
    fn op_watched(&self, op: Op, cancelled: &dyn Fn() -> bool) -> Result<Value, OpError> {
        let net = self.net_for_op();
        self.b.with(|cx| {
            let env = Env { cx, net, id: 7, events: &|_| {}, cancelled };
            perform(Caller::Cli, op, &env)
        })
    }

    /// The fetches' scratch folders in the cache now.
    fn scratch_dirs(&self) -> Vec<std::path::PathBuf> {
        let tmp = self.b.cache.path().join("mods").join("tmp");
        std::fs::read_dir(tmp).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
    }

    fn cli(&self, op: Op) -> Value {
        self.op(Caller::Cli, op).unwrap_or_else(|e| panic!("{}: {}", e.code, e.text))
    }

    /// [`Self::cli`] on the cache folder `cache`: a second program's command on another world's sources.
    fn cli_on(&self, cache: &Path, op: Op) -> Value {
        let net = self.net_for_op();
        self.b.with(|cx| {
            let cx = crate::cx::BuilderCx {
                profile_dir: cx.profile_dir.clone(),
                game_input: None,
                version_dir: cx.version_dir.clone(),
                builds_dir: cx.builds_dir.clone(),
                release: cx.release.clone(),
                cache_dir: cache.to_path_buf(),
                output: cx.output,
                play: cx.play,
                confirm: cx.confirm,
            };
            let env = Env { cx: &cx, net, id: 8, events: &|_| {}, cancelled: &|| false };
            perform(Caller::Cli, op, &env).unwrap_or_else(|e| panic!("{}: {}", e.code, e.text))
        })
    }

    fn add(&self, url: &str) -> Value {
        self.cli(Op::SourceAdd(SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() }))
    }

    fn profile(&self) -> Profile {
        Profile::read(self.b.profile_dir.as_ref().unwrap()).unwrap()
    }

    fn pin(&self, id: &str) -> Option<Pin> {
        self.profile().entry(id).and_then(crate::profile::Entry::pin)
    }

    fn store(&self) -> mod_store::Store {
        mod_store::Store::in_cache(self.b.cache.path())
    }

    /// A signed static repo at `url` with `mods` (a repo index's `mods` JSON), signed by key `seed`.
    fn serve_repo(&self, url: &str, seed: u8, mods: &Value) -> String {
        let (sk, pk) = keys(seed);
        let text = serde_json::to_vec(&json!({"v": 1, "name": "Repo", "key": pk, "mods": mods})).unwrap();
        self.net.serve(url, text.clone());
        self.net.serve(&format!("{url}.sig"), sign(&sk, &text));
        pk
    }

    /// A git repository at `url` with each version's files a commit, each tagged `v<version>`.
    fn serve_git_mod(&self, url: &str, id: &str, versions: &[&str]) -> FakeRepo {
        let mut repo = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
        for v in versions {
            let files = mod_files(id, v, "");
            repo.commit(&borrowed(&files));
            repo.tag(&format!("v{v}"));
        }
        self.net.serve_git(url, repo.clone());
        repo
    }
}

/// This game's API, `(major, minor)`: a fixture's releases are for it, so they load here.
const API: (u16, u16) = (api::bindings::API_VERSION_MAJOR, api::bindings::API_VERSION_MINOR);

/// A repo's release of this game's API (one that loads here).
fn release(version: &str, sha: &str, url: &str) -> Value {
    json!({"version": version, "api": API.0, "api_minor": API.1, "sha256": sha, "size": 10, "files": [{"url": url}]})
}

#[test]
fn each_kind_of_source_is_found_and_shown() {
    let w = World::new("kinds");
    let found = |url: &str| w.cli(Op::SourceAdd(SourceAdd { url: url.into(), ..SourceAdd::default() }));
    // (a git repo with longshot-repo.json at its root)
    let (sk, pk) = keys(1);
    let index = serde_json::to_vec(&json!({"v": 1, "name": "Git repo", "key": pk, "mods": []})).unwrap();
    let mut g = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    let sig = sign(&sk, &index);
    g.commit(&[("longshot-repo.json", index.as_slice()), ("longshot-repo.json.sig", sig.as_slice())]);
    w.net.serve_git("https://forge.example/o/repo.git", g);
    let r = found("https://forge.example/o/repo.git");
    assert_eq!(
        (r["kind"].as_str(), r["added"].as_bool(), r["key"].as_str()),
        (Some("repo"), Some(false), Some(pk.as_str()))
    );
    // (a single mod at a git repo's root, at a folder of one, and the forge's page URL with ?path=)
    w.serve_git_mod("https://forge.example/o/hud", "o/hud", &["1.0.0"]);
    let r = found("https://forge.example/o/hud");
    assert_eq!((r["kind"].as_str(), r["mods"][0].as_str()), (Some("mod"), Some("o/hud")));
    let files = mod_files("o/deep", "1.0.0", "");
    let mut mono = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    mono.commit(&[("mods/deep/mod.toml", files[1].1.as_slice()), ("mods/deep/README.md", files[0].1.as_slice())]);
    w.net.serve_git("https://forge.example/o/mono", mono);
    assert_eq!(
        found("https://forge.example/o/mono?path=mods/deep")["url"],
        "https://forge.example/o/mono?path=mods/deep"
    );
    // (a static site's longshot-repo.json, an .lsmod)
    w.serve_repo("https://site.example/longshot-repo.json", 2, &json!([]));
    assert_eq!(found("https://site.example/longshot-repo.json")["kind"], "repo");
    w.net.serve("https://site.example/hud.lsmod", lsmod(&borrowed(&mod_files("o/pkg", "2.0.0", ""))));
    assert_eq!(found("https://site.example/hud.lsmod")["kind"], "mod");
    // (nothing was added without --yes; a repository with neither is refused, as is plain http)
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())), json!([]));
    w.net.serve_git("https://forge.example/o/empty", FakeRepo { branch: "main".into(), ..FakeRepo::default() });
    w.net.edit_git("https://forge.example/o/empty", |r| {
        r.commit(&[("notes.txt", &b"x"[..])]);
    });
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: "https://forge.example/o/empty".into(), ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "not_found");
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: "http://site.example/x.lsmod".into(), ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
}

#[test]
fn a_repo_whose_key_changed_is_refused_until_accepted() {
    let w = World::new("keys");
    let url = "https://site.example/longshot-repo.json";
    let files = mod_files("a/hud", "1.0.0", "");
    let mods =
        json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), "https://site.example/hud.lsmod")]}]);
    let pk1 = w.serve_repo(url, 1, &mods);
    assert_eq!(w.add(url)["added"], true);
    // (the repo signs with another key now: the refresh fails, the listing before stays)
    let pk2 = w.serve_repo(url, 2, &json!([]));
    let list = w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert!(list[0]["error"].as_str().unwrap().starts_with("key_changed"), "{list}");
    assert_eq!((list[0]["key"].as_str(), list[0]["mods"].as_u64()), (Some(pk1.as_str()), Some(1)));
    // (accepted: the new key kept, the listing fetched again)
    let r = w.cli(Op::SourceAdd(SourceAdd {
        url: url.into(),
        accept_key: Some(pk2.clone()),
        yes: true,
        ..SourceAdd::default()
    }));
    assert_eq!(r["added"], true);
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!((list[0]["key"].as_str(), list[0]["mods"].as_u64()), (Some(pk2.as_str()), Some(0)));
    // (a signature that is not the repo's own)
    let (other, _) = keys(9);
    let text = serde_json::to_vec(&json!({"v": 1, "name": "Repo", "key": pk2, "mods": []})).unwrap();
    w.net.serve(&format!("{url}.sig"), sign(&other, &text));
    w.net.serve(url, text);
    let list = w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert!(list[0]["error"].as_str().unwrap().starts_with("signature"), "{list}");
    // (a new repo of a format this builder does not read is refused; an unknown field alone is ignored: repo.rs)
    let (sk, pk) = keys(3);
    let bad = serde_json::to_vec(&json!({"v": 2, "name": "R", "key": pk, "mods": []})).unwrap();
    w.net.serve("https://bad.example/longshot-repo.json", bad.clone());
    w.net.serve("https://bad.example/longshot-repo.json.sig", sign(&sk, &bad));
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: "https://bad.example/longshot-repo.json".into(), ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "failed");
}

#[test]
fn a_single_git_mod_releases_its_tags_and_follows_its_branch() {
    let w = World::new("tags");
    let url = "https://forge.example/o/hud.git";
    let repo = w.serve_git_mod(url, "o/hud", &["1.0.0", "1.1.0"]);
    let head_files = mod_files("o/hud", "1.2.0", "wip");
    w.net.edit_git(url, |r| {
        r.commit(&borrowed(&head_files));
    });
    w.add(url);
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    let versions: Vec<&str> = d["versions"].as_array().unwrap().iter().filter_map(|v| v["version"].as_str()).collect();
    assert_eq!(versions, ["1.1.0", "1.0.0"]);
    assert_eq!(d["from_repo"], false);
    assert_eq!(d["versions"][0]["git"]["commit"], repo.tags[1].1.as_str());
    assert_eq!(d["versions"][0]["sha256"], hash(&mod_files("o/hud", "1.1.0", "")));
    // (follow the branch: its newest commit, a pre-release, is the newest)
    w.cli(Op::SourceAdd(SourceAdd { url: url.into(), follow_branch: true, yes: true, ..SourceAdd::default() }));
    let r = w.cli(Op::Install(Pick { id: "o/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!((r["version"].as_str(), r["sha256"].as_str()), (Some("1.2.0"), Some(hash(&head_files).as_str())));
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    assert_eq!(d["versions"][0]["prerelease"], true);
    assert_eq!(d["readme"], "# o/hud wip\n", "the installed version's readme");
}

#[test]
fn a_followed_branch_commit_with_a_tags_version_is_its_own_pre_release() {
    let w = World::new("tag-again");
    let url = "https://forge.example/o/hud.git";
    w.serve_git_mod(url, "o/hud", &["1.0.0", "1.1.0"]);
    // (a commit after tagging v1.1.0, its mod.toml's version not moved yet: the common case)
    let head_files = mod_files("o/hud", "1.1.0", "wip");
    let mut head = String::new();
    w.net.edit_git(url, |r| head = r.commit(&borrowed(&head_files)));
    w.cli(Op::SourceAdd(SourceAdd { url: url.into(), follow_branch: true, yes: true, ..SourceAdd::default() }));
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    let followed = format!("1.1.0-{}", &head[..12]);
    let versions: Vec<&str> = d["versions"].as_array().unwrap().iter().filter_map(|v| v["version"].as_str()).collect();
    assert_eq!(versions, [followed.as_str(), "1.1.0", "1.0.0"]);
    assert_eq!(d["versions"][0]["prerelease"], true);
    assert_eq!(d["versions"][0]["git"]["commit"], head.as_str());
    assert_eq!(d["versions"][1]["prerelease"], false);
    let r = w.cli(Op::Install(Pick { id: "o/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(
        (r["version"].as_str(), r["sha256"].as_str()),
        (Some(followed.as_str()), Some(hash(&head_files).as_str()))
    );
    assert_eq!(w.pin("o/hud"), Some(Pin::Source { version: followed, hash: hash(&head_files) }));
}

#[test]
fn an_lsmod_source_is_one_release_updated_when_its_content_changes() {
    let w = World::new("lsmod");
    let url = "https://site.example/pkg.lsmod";
    let one = mod_files("o/pkg", "1.0.0", "first");
    w.net.serve(url, lsmod(&borrowed(&one)));
    w.add(url);
    let r = w.cli(Op::Install(Pick {
        id: "o/pkg".into(),
        source: Some(url.into()),
        version: None,
        sha256: None,
        plan: false,
    }));
    assert_eq!(r["sha256"], hash(&one));
    assert_eq!(w.pin("o/pkg"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&one) }));
    assert!(matches!(w.store().check_pin("o/pkg", "1.0.0", &hash(&one)), Ok(mod_store::PinState::Ready(_))));
    // (the same version with other content: an update, once the source is fetched again)
    let two = mod_files("o/pkg", "1.0.0", "second");
    w.net.serve(url, lsmod(&borrowed(&two)));
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let ups = w.cli(Op::CheckUpdates(SourcesArgs::default()));
    assert_eq!(ups[0]["to"]["sha256"], hash(&two), "{ups}");
    let r = w.cli(Op::Update(Pick { id: "o/pkg".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["to"], "1.0.0");
    assert_eq!(w.pin("o/pkg"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&two) }));
}

#[test]
fn installs_from_git_and_from_files_are_checked_by_their_hash() {
    let w = World::new("hash");
    let git = "https://forge.example/o/hud.git";
    let repo = w.serve_git_mod(git, "o/hud", &["1.0.0"]);
    let hud = mod_files("o/hud", "1.0.0", "");
    let pkg = mod_files("o/pkg", "1.0.0", "");
    w.net.serve("https://cdn.example/pkg.lsmod", lsmod(&borrowed(&pkg)));
    let bad = mod_files("o/bad", "1.0.0", "");
    w.net.serve("https://cdn.example/bad.lsmod", lsmod(&borrowed(&bad)));
    let mods = json!([
        {"id": "o/hud", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&hud), "size": 1,
                                       "git": {"url": git, "commit": repo.head}}]},
        {"id": "o/pkg", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&pkg), "size": 1,
            "files": [{"url": "https://mirror.example/gone.lsmod"}, {"url": "https://cdn.example/pkg.lsmod"}]}]},
        {"id": "o/bad", "releases": [release("1.0.0", &"0".repeat(64), "https://cdn.example/bad.lsmod")]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    for id in ["o/hud", "o/pkg"] {
        let r = w.cli(Op::Install(Pick { id: id.into(), source: None, version: None, sha256: None, plan: false }));
        assert_eq!(r["version"], "1.0.0", "{id}");
        assert!(matches!(w.pin(id), Some(Pin::Source { .. })), "{id}");
    }
    assert!(
        w.net.log.lock().unwrap().iter().any(|l| l == "https://mirror.example/gone.lsmod"),
        "the first mirror tried"
    );
    let e = w.op(
        Caller::Cli,
        Op::Install(Pick { id: "o/bad".into(), source: None, version: None, sha256: None, plan: false }),
    );
    assert_eq!(e.unwrap_err().code, "hash_mismatch");
    assert_eq!(w.pin("o/bad"), None);
    assert!(w.store().record("o/bad", "1.0.0").unwrap().is_none(), "nothing kept");
}

#[test]
fn a_git_release_on_a_known_host_installs_from_its_archive_falls_back_to_git_and_keeps_its_hash_mismatch() {
    let w = World::new("archive");
    let targz = crate::archive::tests::targz;
    // (o/hud: the host's archive is the commit's files, and the repository is served nowhere: no git is needed)
    let hud = mod_files("o/hud", "1.0.0", "");
    let hud_commit = "1".repeat(40);
    let hud_tar = format!("https://github.com/o/hud/archive/{hud_commit}.tar.gz");
    let mut entries: Vec<(String, Option<Vec<u8>>)> = vec![(format!("hud-{hud_commit}/"), None)];
    entries.extend(hud.iter().map(|(p, b)| (format!("hud-{hud_commit}/{p}"), Some(b.clone()))));
    let borrowed_entries: Vec<(&str, Option<&[u8]>)> =
        entries.iter().map(|(p, b)| (p.as_str(), b.as_deref())).collect();
    w.net.serve(&hud_tar, targz(&borrowed_entries));
    // (o/lfs: its archive lacks a file the commit has (a `.gitattributes` export-ignore), so git fetches it)
    let lfs_git = "https://github.com/o/lfs.git";
    let repo = w.serve_git_mod(lfs_git, "o/lfs", &["1.0.0"]);
    let lfs = mod_files("o/lfs", "1.0.0", "");
    let lfs_tar = format!("https://github.com/o/lfs/archive/{}.tar.gz", repo.head);
    let manifest = lfs.iter().find(|(p, _)| p == "mod.toml").unwrap();
    w.net.serve(&lfs_tar, targz(&[("lfs/mod.toml", Some(&manifest.1))]));
    let mods = json!([
        {"id": "o/hud", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&hud), "size": 1,
                                       "git": {"url": "https://github.com/o/hud.git", "commit": hud_commit}}]},
        {"id": "o/lfs", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&lfs), "size": 1,
                                       "git": {"url": lfs_git, "commit": repo.head}}]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    for id in ["o/hud", "o/lfs"] {
        let r = w.cli(Op::Install(Pick { id: id.into(), source: None, version: None, sha256: None, plan: false }));
        assert_eq!(r["version"], "1.0.0", "{id}");
    }
    // (o/stale: the listing's hash is not the archive's, and there is no git: a hash mismatch, which refreshes the
    // listing, not only git's error)
    let stale_commit = "2".repeat(40);
    let stale = mod_files("o/stale", "1.0.0", "");
    let stale_entries: Vec<(String, Option<Vec<u8>>)> =
        stale.iter().map(|(p, b)| (format!("stale/{p}"), Some(b.clone()))).collect();
    let borrowed_stale: Vec<(&str, Option<&[u8]>)> =
        stale_entries.iter().map(|(p, b)| (p.as_str(), b.as_deref())).collect();
    w.net.serve(&format!("https://github.com/o/stale/archive/{stale_commit}.tar.gz"), targz(&borrowed_stale));
    let mods2 = json!([{"id": "o/stale", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": "0".repeat(64),
        "size": 1, "git": {"url": "https://github.com/o/stale.git", "commit": stale_commit}}]}]);
    w.serve_repo("https://other.example/longshot-repo.json", 2, &mods2);
    w.add("https://other.example/longshot-repo.json");
    let e = w.op(
        Caller::Cli,
        Op::Install(Pick { id: "o/stale".into(), source: None, version: None, sha256: None, plan: false }),
    );
    assert_eq!(e.unwrap_err().code, "hash_mismatch");
    let log = w.net.log.lock().unwrap().clone();
    assert!(log.contains(&hud_tar), "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("git https://github.com/o/hud")), "no git for o/hud: {log:?}");
    let at = |l: &str| log.iter().position(|x| x == l).unwrap_or_else(|| panic!("{l} never fetched: {log:?}"));
    assert!(at(&lfs_tar) < at(&format!("git {lfs_git} {}", repo.head)), "archive first, then git: {log:?}");
}

#[test]
fn a_repository_republished_since_it_was_fetched_is_fetched_again_and_the_install_goes_through() {
    let w = World::new("republished");
    let url = "https://cdn.example/hl.lsmod";
    let index = "https://site.example/longshot-repo.json";
    let old = mod_files("o/hl", "0.1.0", "old");
    w.net.serve(url, lsmod(&borrowed(&old)));
    w.serve_repo(index, 1, &json!([{"id": "o/hl", "releases": [release("0.1.0", &hash(&old), url)]}]));
    w.add(index);
    // (the repository republishes 0.1.0 with other content; this PC's listing is still the old one)
    let new = mod_files("o/hl", "0.1.0", "new");
    w.net.serve(url, lsmod(&borrowed(&new)));
    w.serve_repo(index, 1, &json!([{"id": "o/hl", "releases": [release("0.1.0", &hash(&new), url)]}]));
    let r = w.cli(Op::Install(Pick { id: "o/hl".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["sha256"], hash(&new), "{r}");
    assert_eq!(w.pin("o/hl"), Some(Pin::Source { version: "0.1.0".into(), hash: hash(&new) }));
    // (the game names the hash it wants: no refetch for it, and still nothing installed on a mismatch)
    let e = w.op(
        Caller::Game,
        Op::Install(Pick {
            id: "o/hl".into(),
            source: Some(index.into()),
            version: Some("0.1.0".into()),
            sha256: Some(hash(&old)),
            plan: false,
        }),
    );
    assert!(e.is_err());
}

#[test]
fn update_and_remove() {
    let w = World::new("update");
    let (one, two) = (mod_files("a/hud", "1.0.0", ""), mod_files("a/hud", "1.1.0", ""));
    w.net.serve("https://cdn.example/1.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://cdn.example/2.lsmod", lsmod(&borrowed(&two)));
    let (mut first, mut second) = (
        release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod"),
        release("1.1.0", &hash(&two), "https://cdn.example/2.lsmod"),
    );
    (first["size"], second["size"]) = (json!(1_000), json!(2_000));
    let mods = json!([{"id": "a/hud", "releases": [first, second]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    w.cli(Op::Install(Pick {
        id: "a/hud".into(),
        source: None,
        version: Some("1.0.0".into()),
        sha256: None,
        plan: false,
    }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!(hud(&inst)["update"]["version"], "1.1.0");
    assert_eq!(hud(&inst)["update"]["size"], 2_000, "the update's size, not the installed one's");
    assert_eq!(hud(&inst)["source"], "https://site.example/longshot-repo.json");
    let r = w.cli(Op::Update(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!((r["from"].as_str(), r["to"].as_str()), (Some("1.0.0"), Some("1.1.0")));
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.1.0".into(), hash: hash(&two) }));
    assert_eq!(w.cli(Op::CheckUpdates(SourcesArgs::default())), json!([]));
    // (the version before stays its grace period; a dry collection names nothing else)
    assert!(w.store().record("a/hud", "1.0.0").unwrap().is_some());
    w.cli(Op::StoreGc(GcArgs { dry_run: true }));
    let r = w.cli(Op::Remove(RemoveArgs { id: "a/hud".into(), all_profiles: false, keep_files: false }));
    assert_eq!(r["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(w.pin("a/hud"), None);
    let e = w.op(Caller::Cli, Op::Remove(RemoveArgs { id: "a/hud".into(), all_profiles: false, keep_files: false }));
    assert_eq!(e.unwrap_err().code, "not_found");
}

#[test]
fn two_sources_with_one_mod_clash_and_the_order_decides() {
    let w = World::new("clash");
    let files = mod_files("a/hud", "1.0.0", "");
    let mods = json!([{"id": "a/hud", "name": "HUD", "tags": ["ui"],
                       "releases": [release("1.0.0", &hash(&files), "https://cdn.example/hud.lsmod")]}]);
    w.serve_repo("https://one.example/longshot-repo.json", 1, &mods);
    w.serve_repo("https://two.example/longshot-repo.json", 2, &mods);
    w.add("https://one.example/longshot-repo.json");
    w.add("https://two.example/longshot-repo.json");
    let search = |text: &str| w.cli(Op::Search(SearchArgs { text: text.into(), ..SearchArgs::default() }));
    let r = search("hud");
    assert_eq!(r["total"], 1);
    assert_eq!(r["mods"][0]["source"], "https://one.example/longshot-repo.json");
    assert_eq!(r["mods"][0]["clash"], json!(["https://two.example/longshot-repo.json"]));
    assert_eq!(r["mods"][0]["installed"], Value::Null);
    assert_eq!(search("nothing-like-it")["total"], 0);
    let tagged = w.cli(Op::Search(SearchArgs { tags: vec!["UI".into()], ..SearchArgs::default() }));
    assert_eq!(tagged["total"], 1);
    w.cli(Op::SourceOrder(SourceOrder {
        urls: vec!["https://two.example/longshot-repo.json".into(), "https://one.example/longshot-repo.json".into()],
    }));
    assert_eq!(search("hud")["mods"][0]["source"], "https://two.example/longshot-repo.json");
    let e =
        w.op(Caller::Cli, Op::SourceOrder(SourceOrder { urls: vec!["https://two.example/longshot-repo.json".into()] }));
    assert_eq!(e.unwrap_err().code, "bad_args");
}

#[test]
fn the_games_forged_requests_are_refused() {
    let w = World::new("forged");
    let files = mod_files("a/hud", "1.0.0", "");
    let sha = hash(&files);
    w.net.serve("https://cdn.example/hud.lsmod", lsmod(&borrowed(&files)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &sha, "https://cdn.example/hud.lsmod")]}]);
    let src = "https://site.example/longshot-repo.json";
    w.serve_repo(src, 1, &mods);
    w.add(src);
    let game = |op: Op| w.op(Caller::Game, op).map_err(|e| e.code);
    let pick = |source: Option<&str>, version: Option<&str>, sha256: Option<&str>| {
        Op::Install(Pick {
            id: "a/hud".into(),
            source: source.map(str::to_owned),
            version: version.map(str::to_owned),
            sha256: sha256.map(str::to_owned),
            plan: false,
        })
    };
    let refused = Err("refused".to_owned());
    assert_eq!(game(pick(Some("https://evil.example/longshot-repo.json"), Some("1.0.0"), Some(&sha))), refused);
    assert_eq!(game(pick(Some("https://cdn.example/hud.lsmod"), Some("1.0.0"), Some(&sha))), refused, "a URL");
    assert_eq!(game(pick(Some(src), Some("1.0.0"), None)), refused, "no sha256");
    assert_eq!(game(pick(Some(src), None, Some(&sha))), refused, "no version");
    assert_eq!(game(pick(Some(src), Some("1.0.0"), Some(&"1".repeat(64)))), refused, "another sha256");
    assert_eq!(
        game(Op::SourceAdd(SourceAdd {
            url: "https://evil.example/x.lsmod".into(),
            yes: true,
            ..SourceAdd::default()
        })),
        refused
    );
    assert_eq!(game(Op::AddFile(PathArgs { path: "/x.lsmod".into(), ..PathArgs::default() })), refused);
    assert_eq!(game(Op::Import(PathArgs { path: "/x".into(), ..PathArgs::default() })), refused);
    assert_eq!(game(Op::StoreGc(GcArgs::default())), refused);
    assert_eq!(game(Op::Remove(RemoveArgs { id: "a/hud".into(), all_profiles: true, keep_files: false })), refused);
    assert_eq!(game(Op::Installed(InstalledArgs { profile: Some("/other".into()) })), refused);
    assert!(w.net.log.lock().unwrap().iter().all(|u| !u.contains("evil")), "nothing the game named was fetched");
    assert_eq!(w.pin("a/hud"), None);
    // (all four, as the source lists them: installed)
    assert_eq!(game(pick(Some(src), Some("1.0.0"), Some(&sha))).unwrap()["sha256"], sha.as_str());
}

#[test]
fn a_cleared_cache_is_fetched_again_by_hash() {
    let w = World::new("ensure");
    let files = mod_files("a/hud", "1.0.0", "");
    w.net.serve("https://cdn.example/hud.lsmod", lsmod(&borrowed(&files)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), "https://cdn.example/hud.lsmod")]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    let ensure = |version: &str, h: &str| {
        let net: Rc<dyn crate::net::Net> = w.net.clone();
        w.b.with(|cx| {
            super::ensure(&Env { cx, net, id: 1, events: &|_| {}, cancelled: &|| false }, "a/hud", version, h)
        })
    };
    std::fs::remove_file(w.store().record_path("a/hud", "1.0.0").unwrap()).unwrap();
    ensure("1.0.0", &hash(&files)).unwrap();
    assert!(matches!(w.store().check_pin("a/hud", "1.0.0", &hash(&files)), Ok(mod_store::PinState::Ready(_))));
    let e = ensure("0.9.0", &"2".repeat(64)).unwrap_err();
    assert_eq!(e.code, "not_found");
    assert!(e.text.contains("its newest is 1.0.0"), "{}", e.text);
}

#[test]
fn the_command_line_adds_installs_and_answers_in_json() {
    let mut w = World::new("cli");
    let files = mod_files("a/hud", "1.0.0", "");
    w.net.serve("https://cdn.example/hud.lsmod", lsmod(&borrowed(&files)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), "https://cdn.example/hud.lsmod")]}]);
    let src = "https://site.example/longshot-repo.json";
    w.serve_repo(src, 1, &mods);
    let net: Rc<dyn crate::net::Net> = w.net.clone();
    let (r, text) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["source", "add", src]));
    assert!(r.is_ok() && text.contains("a repo") && text.contains("--yes"), "{text}");
    let (r, _) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["source", "add", src, "--yes"]));
    assert!(r.is_ok());
    w.b.output = crate::OutputMode::Json;
    let (r, text) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["install", "a/hud"]));
    assert!(r.is_ok(), "{text}");
    let doc: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(doc["result"]["sha256"], hash(&files));
    let (r, text) = crate::net::with_test(Rc::clone(&net), || w.b.run(&["install", "a/nope"]));
    assert!(r.is_err());
    let doc: Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(doc["error"]["code"], "not_found");
}

#[test]
fn a_file_and_emulator_mods_go_into_the_profiles_own_folder() {
    let w = World::new("manual");
    let src = Scratch::new("manual-src");
    let pkg = mod_files("me/own", "0.1.0", "");
    let file = src.write("own.lsmod", lsmod(&borrowed(&pkg)));
    let r = w.cli(Op::AddFile(PathArgs { path: file.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&pkg));
    assert_eq!((r["code"].as_bool(), r["restart"].as_bool()), (Some(false), Some(false)));
    assert_eq!(w.pin("me/own"), Some(Pin::Manual { path: "mods/me~own.lsmod".into() }));
    src.write("emu/Grass/romfs/a.bin", "a");
    src.write("emu/Speed/exefs/b.ips", "PATCH");
    let r = w.cli(Op::Import(PathArgs {
        path: src.path().join("emu").to_string_lossy().into_owned(),
        ..PathArgs::default()
    }));
    let ids: Vec<&str> = r.as_array().unwrap().iter().filter_map(|m| m["id"].as_str()).collect();
    assert_eq!(ids, ["local/grass", "local/speed"]);
    assert_eq!(
        (r[0]["code"].as_bool(), r[1]["code"].as_bool(), r[1]["restart"].as_bool()),
        (Some(false), Some(true), Some(true))
    );
    assert_eq!(w.pin("local/speed"), Some(Pin::Manual { path: "mods/local~speed".into() }));
    let made = w.b.profile_dir.as_ref().unwrap().join("mods/local~speed/mod.toml");
    let m = api::manifest::parse_toml(&std::fs::read(made).unwrap(), api::manifest::Reader::Player).unwrap();
    assert_eq!(m.permissions, [api::manifest::ManifestPermission::Plain(api::bindings::Permission::Exefs)]);
}

#[test]
fn a_build_fetches_a_cleared_mod_again_or_stops_naming_it() {
    let w = World::new("ensure-on");
    let files = mod_files("a/hud", "1.0.0", "");
    let url = "https://cdn.example/hud.lsmod";
    w.net.serve(url, lsmod(&borrowed(&files)));
    let src = "https://site.example/longshot-repo.json";
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&files), url)]}]);
    w.serve_repo(src, 1, &mods);
    w.add(src);
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    let ensure_on = || {
        let net: Rc<dyn crate::net::Net> = w.net.clone();
        w.b.with(|cx| super::ensure_on_mods(&Env { cx, net, id: 1, events: &|_| {}, cancelled: &|| false }))
    };
    assert_eq!(ensure_on(), Ok(vec![]), "all there: nothing fetched");
    // (the cache cleared: fetched again by its hash)
    std::fs::remove_file(w.store().record_path("a/hud", "1.0.0").unwrap()).unwrap();
    assert_eq!(ensure_on(), Ok(vec!["a/hud".to_owned()]));
    assert!(matches!(w.store().check_pin("a/hud", "1.0.0", &hash(&files)), Ok(mod_store::PinState::Ready(_))));
    // (cleared again, and its release file gone from the net: the build stops on it, naming it and its source)
    std::fs::remove_file(w.store().record_path("a/hud", "1.0.0").unwrap()).unwrap();
    w.net.files.lock().unwrap().remove(url);
    let e = ensure_on().unwrap_err();
    assert_eq!((e.id.as_str(), e.version.as_str(), e.source.as_deref()), ("a/hud", "1.0.0", Some(src)));
    assert_eq!(e.why.code, "network");
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&files) }), "kept");
    // (a mod that is off is not fetched)
    crate::profile::edit(w.b.profile_dir.as_ref().unwrap(), |p| {
        p.entry_mut("a/hud").unwrap().set_on(false);
        Ok(())
    })
    .unwrap();
    assert_eq!(ensure_on(), Ok(vec![]));
}

#[test]
fn the_build_reads_code_mods_from_a_cache_and_profile_of_its_own() {
    // (a non-default cache and profile: the paths given, never the default layout's)
    let w = World::new("code-own");
    let mut files = mod_files("a/code", "1.0.0", "");
    files[1].1 =
        crate::testing::toml_of(r#"{"id": "a/code", "name": "a/code", "version": "1.0.0", "permissions": ["exefs"]}"#)
            .into_bytes();
    files.push(("exefs/0123.ips".to_owned(), b"PATCHEOF".to_vec()));
    files.sort();
    let url = "https://cdn.example/code.lsmod";
    w.net.serve(url, lsmod(&borrowed(&files)));
    let src = "https://site.example/longshot-repo.json";
    w.serve_repo(src, 1, &json!([{"id": "a/code", "releases": [release("1.0.0", &hash(&files), url)]}]));
    w.add(src);
    w.cli(Op::Install(Pick { id: "a/code".into(), source: None, version: None, sha256: None, plan: false }));
    let profile = w.b.profile_dir.clone().unwrap();
    let mut log = Vec::new();
    let got = crate::profile::store_code_mods(w.b.cache.path(), &profile, &mut |l| log.push(l));
    assert_eq!(got.len(), 1, "{log:?}");
    assert_eq!(got[0].0, "a/code");
    assert!(got[0].1.starts_with(w.b.cache.path()), "under the cache given");
    assert!(got[0].1.join("exefs/0123.ips").is_file() && got[0].1.join("mod.toml").is_file());
    assert!(!got[0].2, "not taken: its code not accepted");
    assert!(crate::profile::missing_source_mods(w.b.cache.path(), &profile).is_empty());
}

#[test]
fn search_leaves_unsafe_mods_out_unless_asked_and_details_say_each_tier() {
    let w = World::new("tier");
    let mods = json!([
        {"id": "a/safe", "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/s.lsmod")]},
        {"id": "a/code", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": "2".repeat(64), "size": 1,
            "permissions": ["exefs"], "replaces_game_files": true, "files": [{"url": "https://cdn.example/c.lsmod"}]}]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let ids = |r: &Value| {
        r["mods"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    let r = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(ids(&r), ["a/safe"]);
    assert_eq!((r["mods"][0]["risk"].as_str(), r["mods"][0]["unsafe"].as_bool()), (Some("low"), Some(false)));
    let r = w.cli(Op::Search(SearchArgs { include_unsafe: true, ..SearchArgs::default() }));
    assert_eq!(ids(&r), ["a/code", "a/safe"]);
    let d = w.cli(Op::Details(DetailsArgs { id: "a/code".into(), source: None }));
    assert_eq!(
        (d["risk"].as_str(), d["unsafe"].as_bool(), d["replaces_game_files"].as_bool()),
        (Some("unsafe"), Some(true), Some(true))
    );
    assert_eq!(d["versions"][0]["risk"], "unsafe");
}

#[test]
fn install_plans_and_brings_its_dependencies() {
    let w = World::new("deps");
    let lib = mod_files("a/lib", "1.2.0", "");
    let mut app = mod_files("a/app", "1.0.0", "");
    app[1].1 = crate::testing::toml_of(
        r#"{"id": "a/app", "name": "a/app", "version": "1.0.0", "dependencies": ["a/lib>=1.1.0", "?a/extra"]}"#,
    )
    .into_bytes();
    w.net.serve("https://cdn.example/lib.lsmod", lsmod(&borrowed(&lib)));
    w.net.serve("https://cdn.example/app.lsmod", lsmod(&borrowed(&app)));
    let mods = json!([
        {"id": "a/lib", "releases": [release("1.0.0", &"3".repeat(64), "https://cdn.example/old.lsmod"),
                                     release("1.2.0", &hash(&lib), "https://cdn.example/lib.lsmod")]},
        {"id": "a/app", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&app), "size": 1,
            "dependencies": ["a/lib>=1.1.0", "?a/extra"], "files": [{"url": "https://cdn.example/app.lsmod"}]}]},
        {"id": "a/broken", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": "4".repeat(64), "size": 1,
            "dependencies": ["a/gone"], "files": [{"url": "https://cdn.example/b.lsmod"}]}]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let pick =
        |id: &str, plan: bool| Op::Install(Pick { id: id.into(), source: None, version: None, sha256: None, plan });
    let p = w.cli(pick("a/app", true));
    let ids: Vec<(&str, &str)> = p["plan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["id"].as_str().unwrap(), s["version"].as_str().unwrap()))
        .collect();
    assert_eq!(ids, [("a/lib", "1.2.0"), ("a/app", "1.0.0")], "what it needs first, the optional one not");
    assert_eq!(p["plan"][0]["needed_by"], "a/app");
    assert_eq!(w.pin("a/lib"), None, "a plan does nothing");
    let r = w.cli(pick("a/app", false));
    assert_eq!(r["dependencies"][0]["id"], "a/lib");
    assert_eq!(w.pin("a/lib"), Some(Pin::Source { version: "1.2.0".into(), hash: hash(&lib) }));
    assert!(w.pin("a/app").is_some());
    let p = w.cli(pick("a/broken", true));
    assert_eq!((p["missing"][0]["id"].as_str(), p["missing"][0]["needs"].as_str()), (Some("a/gone"), Some("a/broken")));
    assert_eq!(w.op(Caller::Cli, pick("a/broken", false)).unwrap_err().code, "not_found");
    let d = w.cli(Op::Details(DetailsArgs { id: "a/app".into(), source: None }));
    assert_eq!(d["versions"][0]["dependencies"], json!(["a/lib>=1.1.0", "?a/extra"]));
}

/// A dependency the profile has at a version the mod does not take is not installed over (its pin is there, and what
/// the player accepted for it was dropped first): the install names it, to update, and its acceptance stays.
#[test]
fn a_dependency_installed_too_old_is_named_and_keeps_its_trust() {
    let w = World::new("deps-old");
    let old = mod_files("a/lib", "1.0.0", "");
    let lib = mod_files("a/lib", "1.2.0", "");
    let mut app = mod_files("a/app", "1.0.0", "");
    app[1].1 = crate::testing::toml_of(
        r#"{"id": "a/app", "name": "a/app", "version": "1.0.0", "dependencies": ["a/lib>=1.1.0"]}"#,
    )
    .into_bytes();
    w.net.serve("https://cdn.example/old.lsmod", lsmod(&borrowed(&old)));
    w.net.serve("https://cdn.example/lib.lsmod", lsmod(&borrowed(&lib)));
    w.net.serve("https://cdn.example/app.lsmod", lsmod(&borrowed(&app)));
    let mods = json!([
        {"id": "a/lib", "releases": [release("1.0.0", &hash(&old), "https://cdn.example/old.lsmod"),
                                     release("1.2.0", &hash(&lib), "https://cdn.example/lib.lsmod")]},
        {"id": "a/app", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&app), "size": 1,
            "dependencies": ["a/lib>=1.1.0"], "files": [{"url": "https://cdn.example/app.lsmod"}]}]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let pick = |id: &str, version: Option<&str>, plan: bool| {
        Op::Install(Pick { id: id.into(), source: None, version: version.map(Into::into), sha256: None, plan })
    };
    w.cli(pick("a/lib", Some("1.0.0"), false));
    let dir = w.b.profile_dir.clone().unwrap();
    let accepted = format!("sha256:{}", "a".repeat(64));
    let copy = format!("source:sha256:{}", "b".repeat(64));
    let mut t = crate::profile::Trust::read(&dir).unwrap();
    t.set("a/lib", &copy, "accepted", &accepted).unwrap();
    t.write().unwrap();

    let p = w.cli(pick("a/app", None, true));
    let ids: Vec<&str> = p["plan"].as_array().unwrap().iter().filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(ids, ["a/app"], "{p}");
    assert_eq!(p["missing"][0]["id"], "a/lib", "{p}");
    // (the update named takes a release the dependency takes, not the newest whatever it is)
    assert!(p["missing"][0]["why"].as_str().is_some_and(|w| w.contains("`mod update a/lib --version 1.2.0`")), "{p}");
    let e = w.op(Caller::Cli, pick("a/app", None, false)).unwrap_err();
    assert_eq!(e.code, "not_found", "{}", e.text);
    assert!(e.text.contains("1.0.0 is installed"), "{}", e.text);
    assert_eq!(w.pin("a/lib"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&old) }));
    assert_eq!(w.pin("a/app"), None);
    assert_eq!(
        crate::profile::Trust::read(&dir).unwrap().accepted("a/lib", &copy),
        Some(accepted),
        "what the player accepted for it is kept"
    );
}

/// The release a dependency at a version it does not take is told to move to is one its range takes, not the newest
/// (here older than the one installed), and a pinned one is told to `mod pin` it there.
#[test]
fn a_dependency_it_does_not_take_is_told_the_release_that_fits() {
    let w = World::new("deps-advice");
    let lib = mod_files("a/lib", "1.2.0", "");
    let lib3 = mod_files("a/lib", "3.0.0", "");
    let mut app = mod_files("a/app", "1.0.0", "");
    app[1].1 = crate::testing::toml_of(
        r#"{"id": "a/app", "name": "a/app", "version": "1.0.0", "dependencies": ["a/lib<2.0.0"]}"#,
    )
    .into_bytes();
    w.net.serve("https://cdn.example/lib.lsmod", lsmod(&borrowed(&lib)));
    w.net.serve("https://cdn.example/lib3.lsmod", lsmod(&borrowed(&lib3)));
    w.net.serve("https://cdn.example/app.lsmod", lsmod(&borrowed(&app)));
    let mods = json!([
        {"id": "a/lib", "releases": [release("1.2.0", &hash(&lib), "https://cdn.example/lib.lsmod"),
                                     release("3.0.0", &hash(&lib3), "https://cdn.example/lib3.lsmod"),
                                     release("3.1.0", &"3".repeat(64), "https://cdn.example/lib31.lsmod")]},
        {"id": "a/app", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&app), "size": 1,
            "dependencies": ["a/lib<2.0.0"], "files": [{"url": "https://cdn.example/app.lsmod"}]}]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let pick = |id: &str, version: Option<&str>, plan: bool| {
        Op::Install(Pick { id: id.into(), source: None, version: version.map(Into::into), sha256: None, plan })
    };
    w.cli(pick("a/lib", Some("3.0.0"), false));
    let why = |p: &Value| p["missing"][0]["why"].as_str().unwrap_or_default().to_owned();
    let p = w.cli(pick("a/app", None, true));
    assert!(why(&p).contains("`mod update a/lib --version 1.2.0`"), "{p}");
    w.cli(Op::Pin(PinArgs { id: "a/lib".into(), version: "3.0.0".into() }));
    let p = w.cli(pick("a/app", None, true));
    assert!(why(&p).contains("pinned: `mod pin a/lib 1.2.0`"), "{p}");
}

/// A single git mod's tag named as another version than its `mod.toml` says is not offered: its install would always
/// be refused (the store checks the `mod.toml`), and as the newest it would be every install's and update's.
#[test]
fn a_git_tag_named_as_another_version_than_its_manifest_is_no_release() {
    let w = World::new("tag-other");
    let url = "https://forge.example/o/hud.git";
    let mut repo = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    repo.commit(&borrowed(&mod_files("o/hud", "1.0.0", "")));
    repo.tag("v1.0.0");
    // (tagged v1.2.0, its mod.toml not moved on)
    repo.commit(&borrowed(&mod_files("o/hud", "1.1.0", "next")));
    repo.tag("v1.2.0");
    w.net.serve_git(url, repo);
    w.add(url);
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    let versions: Vec<&str> = d["versions"].as_array().unwrap().iter().filter_map(|v| v["version"].as_str()).collect();
    assert_eq!(versions, ["1.0.0"], "{d}");
    let r = w.cli(Op::Install(Pick { id: "o/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["version"], "1.0.0");

    // (a listing kept from before, which offered the tag under its name, offers it no longer, with no fetch)
    let sources = w.b.cache.path().join("mods").join("sources");
    let file = std::fs::read_dir(&sources).unwrap().next().unwrap().unwrap().path().join("listing-2.json");
    let mut l: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    // (the commit whose tag was invalid is not kept by a fetch now: only the valid tag's)
    assert!(l["commits"].as_object().unwrap().values().all(|r| r["version"] != "1.1.0"), "{l}");
    let mut old = l["mods"][0]["releases"][0].clone();
    old["git"]["commit"] = json!("f".repeat(40));
    l["commits"].as_object_mut().unwrap().insert("f".repeat(40), {
        let mut c = old.clone();
        c["version"] = json!("1.1.0");
        c
    });
    old["version"] = json!("1.2.0");
    l["mods"][0]["releases"].as_array_mut().unwrap().insert(0, old);
    std::fs::write(&file, serde_json::to_vec(&l).unwrap()).unwrap();
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    let versions: Vec<&str> = d["versions"].as_array().unwrap().iter().filter_map(|v| v["version"].as_str()).collect();
    assert_eq!(versions, ["1.0.0"], "{d}");
}

/// A source whose listing is not there (a cache from before this builder's format) is fetched by `details` too, not
/// answered as a mod no source offers; and a followed commit's listed version (`1.2.0-<commit>`) stands for its
/// manifest's version in a dependency's range.
#[test]
fn details_fetches_a_source_with_no_listing_and_a_suffixed_version_is_its_manifest_s() {
    let w = World::new("details-old-cache");
    let url = "https://forge.example/o/hud.git";
    let mut repo = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    repo.commit(&borrowed(&mod_files("o/hud", "1.0.0", "")));
    repo.tag("v1.0.0");
    w.net.serve_git(url, repo);
    w.add(url);
    let sources = w.b.cache.path().join("mods").join("sources");
    let file = std::fs::read_dir(&sources).unwrap().next().unwrap().unwrap().path().join("listing-2.json");
    std::fs::remove_file(&file).unwrap();
    let d = w.cli(Op::Details(DetailsArgs { id: "o/hud".into(), source: None }));
    assert_eq!(d["versions"][0]["version"], "1.0.0", "{d}");
    assert!(file.is_file(), "the listing is written again");
    let v = super::manifest_version;
    assert_eq!(v("1.2.0-0123456789ab"), api::manifest::Version::parse("1.2.0", false));
    assert_eq!(v("1.2.0"), api::manifest::Version::parse("1.2.0", false));
    assert_eq!(v("x"), None);
}

/// An installed mod's own listing (icon, images, long description) comes as absolute paths of its stored files, in
/// `details`, `search` (the icon, when the index has none) and `installed`; a picture that is not one is left out, as
/// one the mod lacks.
#[test]
fn an_installed_mods_listing_is_given_as_its_files() {
    let w = World::new("listing");
    let mut files = mod_files("a/pics", "1.0.0", "");
    files[1].1 = crate::testing::toml_of(
        r#"{"id": "a/pics", "name": "Pics", "version": "1.0.0", "icon": "media/icon.png",
            "images": ["media/cover.png", "media/gone.png", "media/text.png"], "longDescription": "DESCRIPTION.md"}"#,
    )
    .into_bytes();
    let (icon, cover) = (png(256, 256), png(1920, 1080));
    files.push(("media/icon.png".into(), icon.clone()));
    files.push(("media/cover.png".into(), cover.clone()));
    files.push(("media/text.png".into(), b"not a picture".to_vec()));
    files.push(("DESCRIPTION.md".into(), b"# Pics\n".to_vec()));
    w.net.serve("https://cdn.example/pics.lsmod", lsmod(&borrowed(&files)));
    let mods =
        json!([{"id": "a/pics", "releases": [release("1.0.0", &hash(&files), "https://cdn.example/pics.lsmod")]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let read = |p: &Value| std::fs::read(p.as_str().unwrap_or_else(|| panic!("a path: {p}"))).unwrap();
    let d = w.cli(Op::Details(DetailsArgs { id: "a/pics".into(), source: None }));
    assert_eq!((&d["icon"], &d["images"], &d["long_description"]), (&Value::Null, &json!([]), &Value::Null));
    let _ = w.cli(Op::Install(Pick { id: "a/pics".into(), source: None, version: None, sha256: None, plan: false }));
    let d = w.cli(Op::Details(DetailsArgs { id: "a/pics".into(), source: None }));
    assert_eq!(read(&d["icon"]), icon);
    assert_eq!(d["images"].as_array().map(Vec::len), Some(1), "the file it lacks left out: {d}");
    assert_eq!(read(&d["images"][0]), cover);
    assert_eq!(read(&d["long_description"]), b"# Pics\n");
    assert!(std::path::Path::new(d["icon"].as_str().unwrap()).is_absolute());
    let r = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(read(&r["mods"][0]["icon"]), icon);
    let i = w.cli(Op::Installed(InstalledArgs::default()));
    let row = i["mods"].as_array().unwrap().iter().find(|m| m["id"] == "a/pics").expect("installed").clone();
    assert_eq!(read(&row["icon"]), icon, "{row}");
    assert_eq!(read(&row["images"][0]), cover, "{row}");
    assert_eq!(read(&row["long_description"]), b"# Pics\n", "{row}");
}

/// A PNG's whole header, of this size: what a listing's picture is judged by.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

#[test]
fn each_release_says_whether_it_fits_this_game() {
    let w = World::new("fits");
    let (major, minor) = (api::bindings::API_VERSION_MAJOR, api::bindings::API_VERSION_MINOR);
    let rel = |v: &str, api: u32, minor: Option<u16>, h: char| {
        let mut r = release(v, &h.to_string().repeat(64), "https://cdn.example/x.lsmod");
        r["api"] = json!(api);
        // (no minor: left out, as the index does for a mod that names no API)
        match minor {
            Some(m) => r["api_minor"] = json!(m),
            None => drop(r.as_object_mut().unwrap().remove("api_minor")),
        }
        r
    };
    let mods = json!([
        {"id": "a/fits", "releases": [rel("1.0.0", major.into(), Some(minor), '1')]},
        {"id": "a/old", "releases": [rel("1.0.0", u32::from(major) + 1, Some(0), '2')]},
        {"id": "a/content", "releases": [rel("1.0.0", major.into(), None, '3')]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let r = w.cli(Op::Search(SearchArgs { fits: true, ..SearchArgs::default() }));
    let ids: Vec<&str> = r["mods"].as_array().unwrap().iter().filter_map(|m| m["id"].as_str()).collect();
    // (a content-only mod names no API, so its release gives no minor: it loads on every one)
    assert_eq!((r["total"].as_u64(), ids), (Some(2), vec!["a/content", "a/fits"]));
    let d = w.cli(Op::Details(DetailsArgs { id: "a/old".into(), source: None }));
    assert_eq!((d["fits"].as_bool(), d["versions"][0]["fits"].as_bool()), (Some(false), Some(false)));
    assert_eq!(d["game_api"], api::bindings::API_VERSION);
}

#[test]
fn a_withdrawn_release_is_never_the_newest_and_releases_say_their_licence() {
    let w = World::new("withdrawn");
    let mut bad = release("1.1.0", &"5".repeat(64), "https://cdn.example/bad.lsmod");
    bad["withdrawn"] = json!(true);
    bad["size"] = json!(2_222);
    let mut good = release("1.0.0", &"6".repeat(64), "https://cdn.example/good.lsmod");
    good["size"] = json!(1_111);
    good["licence"] = json!("MIT");
    let mods = json!([{"id": "a/hud", "categories": ["ui"], "tags": ["hud"], "releases": [good, bad]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let r = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(r["mods"][0]["latest"]["version"], "1.0.0", "the withdrawn 1.1.0 is not offered");
    assert_eq!(r["mods"][0]["latest"]["size"], 1_111, "the offered release's size, not the withdrawn one's");
    assert_eq!((r["mods"][0]["licence"].as_str(), r["mods"][0]["categories"][0].as_str()), (Some("MIT"), Some("ui")));
    let d = w.cli(Op::Details(DetailsArgs { id: "a/hud".into(), source: None }));
    assert_eq!(d["versions"][1]["withdrawn"], true);
    assert_eq!(d["licences"], json!(["MIT"]));
}

#[test]
fn installs_and_updates_take_the_newest_release_that_loads_and_say_why_a_newer_one_is_held_back() {
    let w = World::new("held");
    let files = |v: &str| mod_files("a/hud", v, "");
    let (one, two, three) = (files("1.0.0"), files("1.1.0"), files("1.2.0"));
    for (n, f) in [(1, &one), (2, &two), (3, &three)] {
        w.net.serve(&format!("https://cdn.example/{n}.lsmod"), lsmod(&borrowed(f)));
    }
    let first = release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod");
    let mut beta = release("1.1.0", &hash(&two), "https://cdn.example/2.lsmod");
    beta["prerelease"] = json!(true);
    let mut later = release("1.2.0", &hash(&three), "https://cdn.example/3.lsmod");
    later["requires"] = json!(["not.in.this.build"]);
    let mods = json!([{"id": "a/hud", "releases": [first, beta, later]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let held = "1.2.0 needs the API feature not.in.this.build, which this Longshot does not have";
    // (search and details: the newest that loads, the newer one held back and why; no beta asked)
    let s = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(
        (s["mods"][0]["latest"]["version"].as_str(), s["mods"][0]["beta"].as_bool()),
        (Some("1.0.0"), Some(false))
    );
    assert_eq!(
        (s["mods"][0]["held"]["version"].as_str(), s["mods"][0]["held"]["why"].as_str()),
        (Some("1.2.0"), Some(held))
    );
    assert_eq!(s["mods"][0]["held"]["code"], "feature");
    let d = w.cli(Op::Details(DetailsArgs { id: "a/hud".into(), source: None }));
    assert_eq!((d["versions"][2]["loads"].as_bool(), d["versions"][2]["why"].as_str()), (Some(false), Some(held)));
    assert_eq!(d["versions"][0]["loads"], true);
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&one) }));
    // (no update: the beta was not asked for, and 1.2.0 does not load; the held one is said)
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!((hud(&inst)["update"].clone(), hud(&inst)["held"]["version"].as_str()), (Value::Null, Some("1.2.0")));
    assert_eq!(w.cli(Op::CheckUpdates(SourcesArgs::default())), json!([]));
    // (betas asked for: the beta is the update, marked so)
    let b = w.cli(Op::Beta(crate::ops::BetaArgs { id: "a/hud".into(), on: true }));
    assert_eq!((b["beta"].as_bool(), b["changed"].as_bool()), (Some(true), Some(true)));
    assert_eq!(
        w.op(Caller::Game, Op::Beta(crate::ops::BetaArgs { id: "a/hud".into(), on: false })).unwrap_err().code,
        "refused"
    );
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!(
        (hud(&inst)["update"]["version"].as_str(), hud(&inst)["update"]["prerelease"].as_bool()),
        (Some("1.1.0"), Some(true))
    );
    assert_eq!(hud(&inst)["beta"], true);
    let r = w.cli(Op::Update(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["to"], "1.1.0");
    // (betas off again: nothing offered back down, the installed beta stays)
    w.cli(Op::Beta(crate::ops::BetaArgs { id: "a/hud".into(), on: false }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!((hud(&inst)["version"].as_str(), hud(&inst)["update"].clone()), (Some("1.1.0"), Value::Null));
    // (nor does a named update move it back to the older stable)
    let r = w.cli(Op::Update(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(r["to"], "1.1.0");
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.1.0".into(), hash: hash(&two) }));
}

#[test]
fn an_install_refuses_when_no_release_loads_here_and_a_dependency_is_never_a_beta() {
    let w = World::new("none-loads");
    let mut only = release("2.0.0", &"7".repeat(64), "https://cdn.example/x.lsmod");
    only["dependencies"] = json!(["longshot < 0.0.1"]);
    let lib = mod_files("a/lib", "1.1.0", "");
    w.net.serve("https://cdn.example/lib.lsmod", lsmod(&borrowed(&lib)));
    let mut lib_beta = release("1.1.0", &hash(&lib), "https://cdn.example/lib.lsmod");
    lib_beta["prerelease"] = json!(true);
    let mut app = release("1.0.0", &"8".repeat(64), "https://cdn.example/app.lsmod");
    app["dependencies"] = json!(["a/lib >= 1.0.0"]);
    let mods = json!([
        {"id": "a/old", "releases": [only]},
        {"id": "a/lib", "releases": [lib_beta]},
        {"id": "a/app", "releases": [app]},
    ]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    let e = w.op(
        Caller::Cli,
        Op::Install(Pick { id: "a/old".into(), source: None, version: None, sha256: None, plan: false }),
    );
    let e = e.unwrap_err();
    assert_eq!(e.code, "not_found");
    assert!(e.text.contains("no release loads here (2.0.0 needs Longshot < 0.0.1"), "{}", e.text);
    w.cli(Op::Beta(crate::ops::BetaArgs { id: "a/lib".into(), on: true }));
    let plan = w.cli(Op::Install(Pick { id: "a/app".into(), source: None, version: None, sha256: None, plan: true }));
    assert_eq!(plan["missing"][0]["id"], "a/lib", "a dependency never resolves to a beta, betas asked or not");
}

#[test]
fn a_pinned_mod_stays_at_its_version() {
    let w = World::new("pins");
    let (one, two) = (mod_files("a/hud", "1.0.0", ""), mod_files("a/hud", "1.1.0", ""));
    w.net.serve("https://cdn.example/1.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://cdn.example/2.lsmod", lsmod(&borrowed(&two)));
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod"),
                                                   release("1.1.0", &hash(&two), "https://cdn.example/2.lsmod")]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    w.cli(Op::Install(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }));
    // (pinned at the older release: it moves there once, then updates leave it)
    let r = w.cli(Op::Pin(crate::ops::PinArgs { id: "a/hud".into(), version: "1.0.0".into() }));
    assert_eq!(r["moved"]["to"], "1.0.0");
    assert_eq!(w.pin("a/hud"), Some(Pin::Source { version: "1.0.0".into(), hash: hash(&one) }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!((hud(&inst)["pinned"].as_str(), hud(&inst)["update"].is_null()), (Some("1.0.0"), true));
    assert_eq!(w.cli(Op::CheckUpdates(SourcesArgs::default())), json!([]));
    let e = w.op(
        Caller::Cli,
        Op::Update(Pick { id: "a/hud".into(), source: None, version: None, sha256: None, plan: false }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
    assert_eq!(w.op(Caller::Game, Op::Unpin(crate::ops::IdArgs { id: "a/hud".into() })).unwrap_err().code, "refused");
    w.cli(Op::Unpin(crate::ops::IdArgs { id: "a/hud".into() }));
    let inst = w.cli(Op::Installed(InstalledArgs::default()));
    assert_eq!((hud(&inst)["pinned"].is_null(), hud(&inst)["update"]["version"].as_str()), (true, Some("1.1.0")));
}

#[test]
fn tags_and_categories_across_the_sources_and_one_source_refreshed() {
    let w = World::new("tag-counts");
    let r = |h: char| release("1.0.0", &h.to_string().repeat(64), "https://cdn.example/x.lsmod");
    let one = json!([{"id": "a/hud", "tags": ["HUD", "ui"], "categories": ["ui"], "releases": [r('1')]}]);
    let two = json!([{"id": "b/map", "tags": ["ui"], "categories": ["maps"], "releases": [r('2')]}]);
    w.serve_repo("https://one.example/longshot-repo.json", 1, &one);
    w.serve_repo("https://two.example/longshot-repo.json", 2, &two);
    w.add("https://one.example/longshot-repo.json");
    w.add("https://two.example/longshot-repo.json");
    let t = w.cli(Op::Tags(crate::ops::TagsArgs::default()));
    assert_eq!(t["tags"], json!([{"name": "hud", "mods": 1}, {"name": "ui", "mods": 2}]));
    assert_eq!(t["categories"], json!([{"name": "maps", "mods": 1}, {"name": "ui", "mods": 1}]));
    // (one source fetched again: the other's listing is not)
    let before = w.net.log.lock().unwrap().len();
    let r = w
        .cli(Op::SourceRefresh(crate::ops::RefreshArgs { url: Some("https://two.example/longshot-repo.json".into()) }));
    assert_eq!(r.as_array().unwrap().len(), 1);
    let fetched: Vec<String> = w.net.log.lock().unwrap()[before..].to_vec();
    assert!(fetched.iter().all(|u| u.starts_with("https://two.example/")), "{fetched:?}");
    let all = w.cli(Op::SourceRefresh(crate::ops::RefreshArgs::default()));
    assert_eq!(all.as_array().unwrap().len(), 2);
}

#[test]
fn a_source_added_or_removed_while_another_refreshes_is_kept() {
    let w = World::new("refresh-race");
    let (a, b, c) = (
        "https://a.example/longshot-repo.json",
        "https://b.example/longshot-repo.json",
        "https://c.example/longshot-repo.json",
    );
    let listing =
        |id: &str| json!([{"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}]);
    w.serve_repo(a, 1, &listing("a/one"));
    w.serve_repo(b, 2, &listing("b/two"));
    w.serve_repo(c, 3, &listing("c/three"));
    for u in [a, b] {
        w.add(u);
    }
    let cache = w.b.cache.path().to_path_buf();
    let b_dir = Place::new(&cache).dir_of(&source_at(b, "Repo"));
    let gone = b_dir.clone();
    // (another command -- a second builder, or the game's channel -- adds c and removes b while a is downloaded)
    w.hook(move || {
        let place = Place::new(&cache);
        let mut list = place.read().unwrap();
        list.sources.retain(|s| s.url != b);
        list.sources.push(source_at(c, "Repo"));
        place.write(&list).unwrap();
        let _ = std::fs::remove_dir_all(&gone);
    });
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    let urls: Vec<&str> = list.as_array().unwrap().iter().filter_map(|s| s["url"].as_str()).collect();
    assert_eq!(urls, [a, c], "the added source is kept and the removed one stays removed: {list}");
    assert!(!b_dir.exists(), "the removed source's listing is not written back");
    assert!(list[0]["error"].is_null() && list[0]["fetched"].is_string(), "a was refreshed: {list}");
}

#[test]
fn a_key_or_follow_branch_changed_while_a_source_refreshes_leaves_the_listing_alone() {
    type Change = fn(&mut Source);
    let cases: [(&str, Change); 2] =
        [("key", |s| s.key = Some("changed".into())), ("follow_branch", |s| s.follow_branch = true)];
    for (what, change) in cases {
        let w = World::new(&format!("refresh-changed-{what}"));
        let url = "https://a.example/longshot-repo.json";
        let listing = |ids: &[&str]| {
            Value::Array(
                ids.iter()
                    .map(|id| {
                        json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]})
                    })
                    .collect(),
            )
        };
        w.serve_repo(url, 1, &listing(&["a/one"]));
        w.add(url);
        let cache = w.b.cache.path().to_path_buf();
        // (another command -- a second builder, or the game's channel -- changes it while it is downloaded)
        w.hook(move || {
            let place = Place::new(&cache);
            let mut list = place.read().unwrap();
            change(&mut list.sources[0]);
            place.write(&list).unwrap();
        });
        // (it answers another list now: not written, since it was fetched under the old key or follow_branch)
        w.serve_repo(url, 1, &listing(&["a/one", "a/two"]));
        w.cli(Op::Sources(SourcesArgs { refresh: true }));
        let list = w.cli(Op::Sources(SourcesArgs::default()));
        assert_eq!(list[0]["mods"], 1, "{what}: the stale listing is not written: {list}");
        if what == "key" {
            assert_eq!(list[0]["key"], "changed", "{list}");
        } else {
            assert_eq!(list[0]["follow_branch"], true, "{list}");
        }
    }
}

#[test]
fn search_names_the_list_it_read_so_two_pages_can_be_told_apart() {
    let w = World::new("search-revision");
    let url = "https://site.example/longshot-repo.json";
    let mods = |ids: &[&str]| {
        Value::Array(
            ids.iter()
                .map(|id| {
                    json!({"id": id, "name": id,
                           "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]})
                })
                .collect(),
        )
    };
    w.serve_repo(url, 1, &mods(&["a/one", "a/two"]));
    w.add(url);
    let page =
        |n: u32| w.cli(Op::Search(SearchArgs { sort: Sort::Name, per_page: 1, page: n, ..SearchArgs::default() }));
    let first = page(0);
    assert_eq!(first["mods"][0]["id"], "a/one");
    // (the source refreshed between the pages: the second page is read from another list)
    w.serve_repo(url, 1, &mods(&["a/one", "a/three"]));
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let second = page(1);
    assert_eq!(second["mods"][0]["id"], "a/three", "a/two is gone and a/three is in: {second}");
    assert_ne!(second["revision"], first["revision"], "the caller can tell the two pages are of different lists");
    // (the same list names the same revision, and a changed follow_branch is another list)
    assert_eq!(page(1)["revision"], second["revision"], "the same state, the same revision");
    {
        let place = Place::new(w.b.cache.path());
        let mut list = place.read().unwrap();
        list.sources[0].follow_branch = true;
        place.write(&list).unwrap();
    }
    let switched = page(1);
    assert_eq!(switched["mods"][0]["id"], "a/three");
    assert_ne!(switched["revision"], second["revision"], "follow_branch is part of the revision");
}

#[test]
fn the_same_list_fetched_again_is_the_same_search_revision() {
    let w = World::new("search-revision-again");
    let url = "https://site.example/longshot-repo.json";
    w.serve_repo(url, 1, &json!([{"id": "a/one", "releases": []}]));
    w.add(url);
    let revision = || w.cli(Op::Search(SearchArgs::default()))["revision"].clone();
    let first = revision();
    // (another refresh, another number, the same list: a caller reading page by page goes on)
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert_eq!(revision(), first, "the refresh that fetched a listing is no part of the revision");
}

#[test]
fn search_names_the_beta_preferences_it_read() {
    let w = World::new("search-revision-betas");
    let url = "https://site.example/longshot-repo.json";
    let mods = json!([{"id": "a/one", "name": "One",
                       "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod"),
                                    {"version": "1.1.0", "prerelease": true, "api": API.0, "api_minor": API.1,
                                     "sha256": "2".repeat(64), "size": 10, "files": [{"url": "https://cdn.example/y.lsmod"}]}]}]);
    w.serve_repo(url, 1, &mods);
    w.add(url);
    let revision = || w.cli(Op::Search(SearchArgs::default()))["revision"].clone();
    let first = revision();
    // (a beta asked between two pages changes which release they can show: the revision says the list changed)
    w.cli(Op::Beta(crate::ops::BetaArgs { id: "a/one".into(), on: true }));
    let second = revision();
    assert_ne!(second, first, "the beta preference is part of the revision");
    w.cli(Op::Beta(crate::ops::BetaArgs { id: "a/one".into(), on: false }));
    assert_eq!(revision(), first, "and dropping it names the first list again");
}

#[test]
fn search_names_the_nightly_it_judged_the_list_for() {
    let mut w = World::new("search-revision-nightly");
    let url = "https://site.example/longshot-repo.json";
    let mut needs = release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod");
    needs["min_nightly"] = json!(1748);
    w.serve_repo(url, 1, &json!([{"id": "a/one", "name": "One", "releases": [needs]}]));
    w.b.release = Some("nightly-1747-8283a504".into());
    w.add(url);
    let search = |w: &World| w.cli(Op::Search(SearchArgs::default()));
    let before = search(&w);
    assert_eq!(before["mods"][0]["latest"], Value::Null, "held on the older nightly: {before}");
    // (Longshot updated between two pages: another release loads, so the revision says the list changed)
    w.b.release = Some("nightly-1748-0e5fdd4a".into());
    let after = search(&w);
    assert_eq!(after["mods"][0]["latest"]["version"], "1.0.0", "offered on the newer one: {after}");
    assert_ne!(after["revision"], before["revision"], "the nightly is part of the revision");
}

#[test]
fn an_older_refresh_does_not_write_over_a_newer_listing() {
    let w = World::new("refresh-older");
    let url = "https://a.example/longshot-repo.json";
    let listing = |ids: &[&str]| {
        Value::Array(
            ids.iter()
                .map(|id| json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}))
                .collect(),
        )
    };
    w.serve_repo(url, 1, &listing(&["a/one"]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    let place = Place::new(&cache);
    let newer = "2100-01-01T00:00:00Z";
    // (another command -- a second builder, or the running game's channel -- refreshed it while this one downloads:
    // its listing and time are newer than what this one fetched)
    w.hook(move || {
        let place = Place::new(&cache);
        let mut list = place.read().unwrap();
        let i = list.sources.iter().position(|x| x.url == url).unwrap();
        list.sources[i].fetched = Some(newer.into());
        place.write(&list).unwrap();
        place.write_listing(&list.sources[i], &Listing::default()).unwrap();
    });
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let now = place.read().unwrap();
    let entry = now.sources.iter().find(|x| x.url == url).unwrap();
    assert_eq!(entry.fetched.as_deref(), Some(newer), "the newer refresh's time stays: {entry:?}");
    assert!(place.listing(entry).mods.is_empty(), "the newer listing stays, not this one's");
}

#[test]
fn a_refresh_that_succeeds_publishes_over_a_failed_one_of_its_source() {
    let w = World::new("refresh-over-failed");
    let url = "https://a.example/longshot-repo.json";
    let listing = |ids: &[&str]| {
        Value::Array(
            ids.iter()
                .map(|id| json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}))
                .collect(),
        )
    };
    w.serve_repo(url, 1, &listing(&["a/one"]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (another command -- a second builder, or the running game's channel -- refreshed it while this one downloads,
    // and its fetch failed: it keeps the listing it had and says why in `error`, with no new time)
    let hook_cache = cache.clone();
    w.hook(move || {
        let place = Place::new(&hook_cache);
        let mut list = place.read().unwrap();
        let i = list.sources.iter().position(|x| x.url == url).unwrap();
        list.sources[i].error = Some("failed: its index did not answer".into());
        place.write(&list).unwrap();
    });
    // (what this one downloads has another mod: a success, which the failure is not newer than)
    w.serve_repo(url, 1, &listing(&["a/one", "a/two"]));
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let place = Place::new(&cache);
    let entry = place.read().unwrap().sources.into_iter().find(|x| x.url == url).unwrap();
    assert!(entry.error.is_none(), "the successful refresh clears the failed one's error: {entry:?}");
    assert_eq!(place.listing(&entry).mods.len(), 2, "and writes its listing: {entry:?}");
}

#[test]
fn a_refresh_does_not_write_over_a_listing_another_wrote_meanwhile() {
    let w = World::new("refresh-listing-race");
    let url = "https://a.example/longshot-repo.json";
    let listing = |ids: &[&str]| {
        Value::Array(
            ids.iter()
                .map(|id| json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}))
                .collect(),
        )
    };
    w.serve_repo(url, 1, &listing(&["a/one"]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (another command wrote its listing while this one downloads, with the entry's time and error as they were: the
    // listing alone says it is newer)
    let hook_cache = cache.clone();
    w.hook(move || {
        let place = Place::new(&hook_cache);
        let mut list = place.read().unwrap();
        let s = list.sources.iter_mut().find(|x| x.url == url).unwrap();
        place.write_listing(s, &Listing::default()).unwrap();
    });
    w.serve_repo(url, 1, &listing(&["a/one", "a/two"]));
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let place = Place::new(&cache);
    let entry = place.read().unwrap().sources.into_iter().find(|x| x.url == url).unwrap();
    assert!(place.listing(&entry).mods.is_empty(), "the listing written meanwhile stays: {entry:?}");
}

/// A repo's mods, each `ids` with one release.
fn mods_named(ids: &[&str]) -> Value {
    ids.iter()
        .map(|id| json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}))
        .collect()
}

#[test]
fn a_refresh_started_later_is_published_over_one_started_earlier_that_finished_first() {
    let w = World::new("refresh-started-later");
    let url = "https://a.example/longshot-repo.json";
    w.serve_repo(url, 1, &mods_named(&["a/one", "a/withdrawn"]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (a second program's refresh starts, and is held in its download, which has the withdrawn mod still)
    let (started, wait_started) = std::sync::mpsc::channel();
    let (go, wait_go) = std::sync::mpsc::channel();
    let earlier = std::thread::spawn({
        let cache = cache.clone();
        move || {
            let w = World::new("refresh-started-earlier");
            w.serve_repo(url, 1, &mods_named(&["a/one", "a/withdrawn", "a/other"]));
            w.hook(move || {
                started.send(()).unwrap();
                wait_go.recv().unwrap();
            });
            w.cli_on(&cache, Op::Sources(SourcesArgs { refresh: true }));
        }
    });
    wait_started.recv().unwrap();
    // (this one starts after it and downloads the list without the mod; the earlier one is published meanwhile)
    w.serve_repo(url, 1, &mods_named(&["a/one"]));
    w.hook(move || {
        go.send(()).unwrap();
        earlier.join().unwrap();
    });
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let place = Place::new(&cache);
    let entry = place.read().unwrap().sources.into_iter().find(|s| s.url == url).unwrap();
    let ids: Vec<String> = place.listing(&entry).mods.into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["a/one"], "the refresh started last has the newest list: the withdrawn mod is gone");
}

#[test]
fn a_source_another_refreshed_before_its_turn_in_a_refresh_of_all_is_refreshed() {
    let w = World::new("refresh-all-turn");
    let (a, b) = ("https://a.example/longshot-repo.json", "https://b.example/longshot-repo.json");
    w.serve_repo(a, 1, &mods_named(&["a/one"]));
    w.serve_repo(b, 2, &mods_named(&["b/one"]));
    w.add(a);
    w.add(b);
    let cache = w.b.cache.path().to_path_buf();
    // (fetched last a while ago: the times below are of other seconds)
    let place = Place::new(&cache);
    let mut list = place.read().unwrap();
    list.sources[1].fetched = Some("2026-01-01T00:00:00Z".into());
    place.write(&list).unwrap();
    // (while a is downloaded another program refreshes b: b's own download, after it, is the newer one)
    w.hook({
        let cache = cache.clone();
        move || {
            let other = World::new("refresh-all-turn-other");
            other.serve_repo(b, 2, &mods_named(&["b/one", "b/withdrawn"]));
            other.cli_on(&cache, Op::SourceRefresh(crate::ops::RefreshArgs { url: Some(b.into()) }));
        }
    });
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let entry = place.read().unwrap().sources.into_iter().find(|s| s.url == b).unwrap();
    let ids: Vec<String> = place.listing(&entry).mods.into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["b/one"], "b as it was downloaded last");
}

#[test]
fn a_failed_refresh_leaves_no_error_over_a_good_one_of_the_same_second() {
    let w = World::new("refresh-failed-same-second");
    let url = "https://a.example/longshot-repo.json";
    w.serve_repo(url, 1, &mods_named(&["a/one"]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (another program's refresh is published while this one downloads, in the second the source was fetched in
    // before: its time, whole seconds, and its list are what they were. This one's download then fails)
    w.serve_repo(url, 9, &json!([]));
    w.hook({
        let cache = cache.clone();
        move || {
            let place = Place::new(&cache);
            let before = place.read().unwrap().sources[0].fetched.clone();
            let other = World::new("refresh-failed-same-second-other");
            other.serve_repo(url, 1, &mods_named(&["a/one"]));
            other.cli_on(&cache, Op::Sources(SourcesArgs { refresh: true }));
            let mut list = place.read().unwrap();
            list.sources[0].fetched = before;
            place.write(&list).unwrap();
        }
    });
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let entry = Place::new(&cache).read().unwrap().sources.remove(0);
    assert_eq!(entry.error, None, "the refresh published meanwhile succeeded: {entry:?}");
}

#[test]
fn a_refresh_is_not_published_over_its_source_removed_and_added_again() {
    let w = World::new("refresh-readded");
    let url = "https://a.example/longshot-repo.json";
    w.serve_repo(url, 1, &mods_named(&["a/one"]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (while this one downloads the older list, the source is removed and added again with the key it had, in the
    // second it was added in before: its entry and its listing are what they were)
    w.serve_repo(url, 1, &mods_named(&["a/one", "a/withdrawn"]));
    w.hook({
        let cache = cache.clone();
        move || {
            let place = Place::new(&cache);
            let before = place.read().unwrap().sources[0].fetched.clone();
            let other = World::new("refresh-readded-other");
            other.serve_repo(url, 1, &mods_named(&["a/one"]));
            other.cli_on(&cache, Op::SourceRemove(SourceUrl { url: url.into() }));
            other.cli_on(&cache, Op::SourceAdd(SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() }));
            let mut list = place.read().unwrap();
            list.sources[0].fetched = before;
            place.write(&list).unwrap();
        }
    });
    w.cli(Op::Sources(SourcesArgs { refresh: true }));
    let place = Place::new(&cache);
    let entry = place.read().unwrap().sources.remove(0);
    let ids: Vec<String> = place.listing(&entry).mods.into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["a/one"], "the listing it was added again with stays");
}

#[test]
fn a_cancel_while_a_refresh_waits_for_the_lock_writes_nothing() {
    let w = World::new("refresh-cancel-locked");
    let url = "https://a.example/longshot-repo.json";
    let listing = |ids: &[&str]| {
        Value::Array(
            ids.iter()
                .map(|id| json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}))
                .collect(),
        )
    };
    w.serve_repo(url, 1, &listing(&["a/one"]));
    w.add(url);
    // (what it downloads now has another mod: written unless the cancel after the lock is seen)
    w.serve_repo(url, 1, &listing(&["a/one", "a/two"]));
    let cache = w.b.cache.path().to_path_buf();
    let cancelled = cancelled_under_lock(cache.clone());
    let r = w.op_watched(Op::Sources(SourcesArgs { refresh: true }), &cancelled);
    assert_eq!(r.unwrap_err().code, "cancelled");
    let place = Place::new(&cache);
    let entry = place.read().unwrap().sources.into_iter().find(|s| s.url == url).unwrap();
    assert_eq!(place.listing(&entry).mods.len(), 1, "nothing of the cancelled refresh is written");
}

#[test]
fn a_cancel_while_adding_waits_for_the_lock_adds_nothing() {
    let w = World::new("add-cancel-locked");
    let url = "https://a.example/longshot-repo.json";
    w.serve_repo(url, 1, &json!([{"id": "a/one", "releases": []}]));
    let cache = w.b.cache.path().to_path_buf();
    let cancelled = cancelled_under_lock(cache.clone());
    let r = w.op_watched(Op::SourceAdd(SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() }), &cancelled);
    assert_eq!(r.unwrap_err().code, "cancelled");
    assert!(Place::new(&cache).read().unwrap().sources.iter().all(|s| s.url != url), "the cancelled add is not kept");
}

#[test]
fn a_cancel_while_removing_or_reordering_waits_for_the_lock_changes_nothing() {
    let w = World::new("sources-change-cancel-locked");
    let (a, b) = ("https://a.example/longshot-repo.json", "https://b.example/longshot-repo.json");
    w.serve_repo(a, 1, &json!([]));
    w.serve_repo(b, 2, &json!([]));
    w.add(a);
    w.add(b);
    let urls = |w: &World| -> Vec<String> {
        w.cli(Op::Sources(SourcesArgs::default()))
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["url"].as_str().unwrap().to_owned())
            .collect()
    };
    let cache = w.b.cache.path().to_path_buf();
    let r = w.op_watched(Op::SourceRemove(SourceUrl { url: a.into() }), &cancelled_under_lock(cache.clone()));
    assert_eq!(r.unwrap_err().code, "cancelled");
    assert_eq!(urls(&w), [a, b], "the cancelled removal is not kept");
    let r = w.op_watched(Op::SourceOrder(SourceOrder { urls: vec![b.into(), a.into()] }), &cancelled_under_lock(cache));
    assert_eq!(r.unwrap_err().code, "cancelled");
    assert_eq!(urls(&w), [a, b], "the cancelled order is not kept");
}

#[test]
fn a_refresh_whose_list_cannot_be_written_keeps_its_listing() {
    let w = World::new("refresh-half-written");
    let url = "https://a.example/longshot-repo.json";
    let listing = |ids: &[&str]| {
        Value::Array(
            ids.iter()
                .map(|id| json!({"id": id, "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}))
                .collect(),
        )
    };
    w.serve_repo(url, 1, &listing(&["a/one"]));
    w.add(url);
    let place = Place::new(w.b.cache.path());
    let s = place.read().unwrap().sources.into_iter().find(|s| s.url == url).unwrap();
    let before = place.listing(&s);
    // (another mod is downloaded, then the list cannot be written: the listing downloaded is not published)
    w.serve_repo(url, 1, &listing(&["a/one", "a/two"]));
    crate::sources::fail_next_write();
    let e = w.op(Caller::Cli, Op::Sources(SourcesArgs { refresh: true })).unwrap_err();
    assert_eq!(e.code, "failed");
    assert_eq!(place.listing(&s), before, "the listing and its metadata still agree");
    let left: Vec<_> = std::fs::read_dir(place.dir_of(&s)).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, [std::ffi::OsString::from("listing-2.json")], "the listing that was not published is removed");
}

#[test]
fn an_add_whose_list_cannot_be_written_leaves_no_listing() {
    let w = World::new("add-half-written");
    let url = "https://a.example/longshot-repo.json";
    let mods = json!([{"id": "a/one", "releases": [release("1.0.0", &"1".repeat(64), "https://cdn.example/x.lsmod")]}]);
    w.serve_repo(url, 1, &mods);
    crate::sources::fail_next_write();
    let e =
        w.op(Caller::Cli, Op::SourceAdd(SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() })).unwrap_err();
    assert_eq!(e.code, "failed");
    let place = Place::new(w.b.cache.path());
    assert!(!place.has_listing(&source_at(url, "Repo")), "no listing is left for a source not in the list");
    let left = std::fs::read_dir(place.dir_of(&source_at(url, "Repo"))).into_iter().flatten().count();
    assert_eq!(left, 0, "the listing that was not published is removed");
}

/// Runs `op` in a new `world` with the program stopped before its first change to the sources' folder, then in another
/// before its second, and so on until it makes them all, and gives `check` each world as the next program finds it.
fn stopped_at_each_change(world: impl Fn() -> World, op: impl Fn() -> Op, check: impl Fn(&World, &str)) {
    for n in 0.. {
        let w = world();
        crate::sources::stop_after(Some(n));
        let r = w.op(Caller::Cli, op());
        let stopped = crate::sources::stop_after(None);
        check(&w, &format!("stopped after {n} changes"));
        if !stopped {
            assert!(n > 0 && r.is_ok(), "it changes the folder, and is done once it is not stopped: {n} {r:?}");
            return;
        }
    }
}

#[test]
fn a_refresh_stopped_at_any_change_has_its_listing_and_its_time_agree() {
    let (url, before) = ("https://a.example/longshot-repo.json", "2026-01-01T00:00:00Z");
    let world = || {
        let w = World::new("refresh-stopped");
        w.serve_repo(url, 1, &mods_named(&["a/one"]));
        w.add(url);
        let place = Place::new(w.b.cache.path());
        let mut list = place.read().unwrap();
        list.sources[0].fetched = Some(before.into());
        list.sources[0].error = Some("network: from before".into());
        place.write(&list).unwrap();
        w.serve_repo(url, 1, &mods_named(&["a/one", "a/two"]));
        w
    };
    stopped_at_each_change(
        world,
        || Op::Sources(SourcesArgs { refresh: true }),
        |w, at| {
            let place = Place::new(w.b.cache.path());
            let s = place.read().unwrap().sources.remove(0);
            let is_before = (s.fetched.as_deref() == Some(before), s.error.is_some(), place.listing(&s).mods.len());
            assert!(matches!(is_before, (true, true, 1) | (false, false, 2)), "{at}: {is_before:?} {s:?}");
        },
    );
}

#[test]
fn an_accepted_key_stopped_at_any_change_has_the_listing_of_its_key() {
    let url = "https://a.example/longshot-repo.json";
    let (one, two) = (keys(1).1, keys(2).1);
    let world = || {
        let w = World::new("accept-stopped");
        w.serve_repo(url, 1, &mods_named(&["a/one"]));
        w.add(url);
        w.serve_repo(url, 2, &mods_named(&["a/one", "a/two"]));
        w
    };
    stopped_at_each_change(
        world,
        || {
            let accept_key = Some(keys(2).1);
            Op::SourceAdd(SourceAdd { url: url.into(), accept_key, yes: true, ..SourceAdd::default() })
        },
        |w, at| {
            let place = Place::new(w.b.cache.path());
            let s = place.read().unwrap().sources.remove(0);
            let mods = place.listing(&s).mods.len();
            assert_eq!(mods, if s.key.as_ref() == Some(&one) { 1 } else { 2 }, "{at}: {s:?}");
            assert!(s.key.as_ref() == Some(&one) || s.key.as_ref() == Some(&two), "{at}: {s:?}");
        },
    );
}

#[test]
fn a_failed_refresh_stopped_at_any_change_says_so_or_is_tried_again() {
    let url = "https://a.example/longshot-repo.json";
    let world = || {
        let w = World::new("refresh-failed-stopped");
        w.serve_repo(url, 1, &mods_named(&["a/one"]));
        w.add(url);
        // (its listing not there, as from before this builder's format; it does not answer with a repo now)
        let place = Place::new(w.b.cache.path());
        std::fs::remove_file(place.dir_of(&place.read().unwrap().sources[0]).join("listing-2.json")).unwrap();
        w.net.serve(url, "not a repo");
        w
    };
    stopped_at_each_change(
        world,
        || Op::Sources(SourcesArgs::default()),
        |w, at| {
            let place = Place::new(w.b.cache.path());
            let s = place.read().unwrap().sources.remove(0);
            assert!(s.error.is_some() || !place.has_listing(&s), "{at}: an empty listing that says nothing: {s:?}");
        },
    );
}

/// A single mod added, a release of it out since, and `again` (which reads it) stopped at each change, the clock held
/// at the second it was added in: its entry and its listing are always of one fetch.
fn fetched_again_in_the_same_second(name: &str, again: impl Fn(String) -> Op) {
    let url = "https://forge.example/o/timer";
    crate::sources::hold_clock(Some(1_795_000_000));
    let added = crate::sources::rfc3339(1_795_000_000);
    let world = || {
        let w = World::new(name);
        w.serve_git_mod(url, "a/timer", &["1.0.0"]);
        w.add(url);
        w.serve_git_mod(url, "a/timer", &["1.0.0", "2.0.0"]);
        w
    };
    stopped_at_each_change(
        world,
        || again(url.to_owned()),
        |w, at| {
            let place = Place::new(w.b.cache.path());
            let s = place.read().unwrap().sources.remove(0);
            let releases: usize = place.listing(&s).mods.iter().map(|m| m.releases.len()).sum();
            let got = (s.fetched.as_deref() == Some(added.as_str()), releases);
            assert!(matches!(got, (true, 1) | (false, 2)), "{at}: {got:?} {s:?}");
        },
    );
    crate::sources::hold_clock(None);
}

#[test]
fn a_refresh_of_the_same_second_stopped_at_any_change_has_its_listing_and_its_time_agree() {
    fetched_again_in_the_same_second("refresh-same-second", |_| Op::Sources(SourcesArgs { refresh: true }));
}

#[test]
fn an_add_again_of_the_same_second_stopped_at_any_change_has_its_listing_and_its_time_agree() {
    fetched_again_in_the_same_second("add-same-second", |url| {
        Op::SourceAdd(SourceAdd { url, yes: true, ..SourceAdd::default() })
    });
}

#[test]
fn a_default_repo_is_there_after_a_stop_at_any_change_unless_the_player_removed_it() {
    let (one, two) = ("https://one.example/index.git", "https://two.example/index.git");
    let default = |url| crate::repo::DefaultRepo {
        url,
        name: "Default",
        key: Box::leak(keys(4).1.into_boxed_str()),
        former: &[],
    };
    let urls = |w: &World| -> Vec<String> {
        Place::new(w.b.cache.path()).read().unwrap().sources.into_iter().map(|s| s.url).collect()
    };
    // (a folder with nothing in it, its first read; and one from a version that had the first repo alone)
    for upgraded in [false, true] {
        let world = || {
            let w = World::new("defaults-stopped");
            if upgraded {
                crate::sources::set_test_defaults(vec![default(one)]);
                w.cli(Op::Sources(SourcesArgs::default()));
            }
            crate::sources::set_test_defaults(vec![default(one), default(two)]);
            w
        };
        stopped_at_each_change(
            world,
            || Op::Sources(SourcesArgs::default()),
            |w, at| assert_eq!(urls(w), [one, two], "{at}, upgraded: {upgraded}"),
        );
        // (the first command removes one of the two: only that one is ever gone, and once it is, it stays so)
        stopped_at_each_change(
            world,
            || Op::SourceRemove(SourceUrl { url: one.into() }),
            |w, at| {
                let left = urls(w);
                assert!(left == [one, two] || left == [two], "{at}, upgraded: {upgraded}: {left:?}");
            },
        );
        let w = world();
        w.cli(Op::SourceRemove(SourceUrl { url: one.into() }));
        w.cli(Op::Sources(SourcesArgs::default()));
        assert_eq!(urls(&w), [two], "the removed one stays removed, upgraded: {upgraded}");
    }
}

/// The entry of the source at `url` and its listing, as the next program reads them.
fn entry_and_listing(cache: &Path, url: &str) -> (Source, Listing) {
    let place = Place::new(cache);
    let s = place.read().unwrap().sources.into_iter().find(|s| s.url == url).unwrap();
    let listing = place.listing(&s);
    (s, listing)
}

/// The versions the source at `url` offers.
fn versions_at(cache: &Path, url: &str) -> Vec<String> {
    entry_and_listing(cache, url).1.mods.into_iter().flat_map(|m| m.releases).map(|r| r.version).collect()
}

#[test]
fn an_add_does_not_write_over_the_listing_of_a_refresh_started_after_it() {
    let w = World::new("add-older");
    let url = "https://forge.example/o/timer";
    w.serve_git_mod(url, "a/timer", &["1.0.0"]);
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (the source is added again, and while that downloads the mod is renamed and released, and a second program
    // refreshes)
    w.hook({
        let cache = cache.clone();
        move || {
            let other = World::new("add-older-other");
            other.serve_git_mod(url, "a/renamed", &["1.0.0", "2.0.0"]);
            other.cli_on(&cache, Op::Sources(SourcesArgs { refresh: true }));
        }
    });
    let added = w.add(url);
    assert_eq!(versions_at(&cache, url), ["2.0.0", "1.0.0"], "the refresh started last has the newest releases");
    // (and the add says what the source now is)
    assert_eq!(
        (&added["added"], &added["name"], &added["mods"]),
        (&json!(true), &json!("a/renamed"), &json!(["a/renamed"]))
    );
}

#[test]
fn a_refresh_started_while_a_source_is_added_again_is_published_after_the_add() {
    let w = World::new("add-during");
    let url = "https://forge.example/o/timer";
    w.serve_git_mod(url, "a/timer", &["1.0.0"]);
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (the source is added again; while that downloads a second program's refresh starts, and it is held in its own
    // download until the add is done)
    let (started, wait_started) = std::sync::mpsc::channel();
    let (go, wait_go) = std::sync::mpsc::channel();
    let refresh = Rc::new(RefCell::new(None));
    w.hook({
        let (cache, refresh) = (cache.clone(), refresh.clone());
        move || {
            *refresh.borrow_mut() = Some(std::thread::spawn(move || {
                let other = World::new("add-during-other");
                other.serve_git_mod(url, "a/timer", &["1.0.0", "2.0.0"]);
                other.hook(move || {
                    started.send(()).unwrap();
                    wait_go.recv().unwrap();
                });
                other.cli_on(&cache, Op::Sources(SourcesArgs { refresh: true }));
            }));
            wait_started.recv().unwrap();
        }
    });
    w.add(url);
    go.send(()).unwrap();
    refresh.take().unwrap().join().unwrap();
    assert_eq!(versions_at(&cache, url), ["2.0.0", "1.0.0"], "the refresh started last is published");
}

#[test]
fn an_add_that_switches_follow_branch_is_published_over_a_refresh_started_after_it() {
    let w = World::new("add-follow");
    let url = "https://forge.example/o/timer";
    w.serve_git_mod(url, "a/timer", &["1.0.0"]);
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (the branch has a commit past the tag, and the source is added again to follow it; while that downloads a second
    // program refreshes the source as it still is)
    let head = mod_files("a/timer", "1.1.0", "wip");
    w.net.edit_git(url, |r| {
        r.commit(&borrowed(&head));
    });
    let theirs = Rc::new(std::cell::Cell::new(0));
    w.hook({
        let (cache, theirs) = (cache.clone(), theirs.clone());
        move || {
            let other = World::new("add-follow-other");
            other.serve_git_mod(url, "a/timer", &["1.0.0"]);
            other.cli_on(&cache, Op::Sources(SourcesArgs { refresh: true }));
            theirs.set(entry_and_listing(&cache, url).1.refresh);
        }
    });
    w.cli(Op::SourceAdd(SourceAdd { url: url.into(), follow_branch: true, yes: true, ..SourceAdd::default() }));
    let (s, listing) = entry_and_listing(&cache, url);
    assert!(s.follow_branch, "the switch is kept: {s:?}");
    assert_eq!(versions_at(&cache, url).len(), 2, "with the branch's commit");
    // (numbered above the refresh too, so none that was going on is taken for a newer one)
    assert!(listing.refresh > theirs.get(), "{} above {}", listing.refresh, theirs.get());
}

#[test]
fn an_add_does_not_undo_a_key_accepted_while_it_downloaded() {
    let w = World::new("add-key-race");
    let url = "https://a.example/longshot-repo.json";
    let accept = |key: &str| {
        Op::SourceAdd(SourceAdd { url: url.into(), accept_key: Some(key.into()), yes: true, ..SourceAdd::default() })
    };
    w.serve_repo(url, 1, &json!([]));
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (a second key is accepted, and while that downloads a second program accepts a third)
    let second = w.serve_repo(url, 2, &json!([]));
    let theirs = Rc::new(RefCell::new(None));
    w.hook({
        let (cache, theirs) = (cache.clone(), theirs.clone());
        move || {
            let other = World::new("add-key-race-other");
            let sha = "a".repeat(64);
            let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &sha, "https://cdn.example/1.lsmod")]}]);
            let third = other.serve_repo(url, 3, &mods);
            other.cli_on(&cache, accept(&third));
            *theirs.borrow_mut() = Some((third, entry_and_listing(&cache, url)));
        }
    });
    let e = w.op(Caller::Cli, accept(&second)).unwrap_err();
    assert_eq!(e.code, "busy", "{}", e.text);
    let (third, published) = theirs.take().unwrap();
    assert_eq!(published.0.key, Some(third));
    assert_eq!(entry_and_listing(&cache, url), published, "the key accepted meanwhile stays, with its listing");
    // (asked again, now that nothing else changes it: accepted)
    w.cli(accept(&second));
    assert_eq!(entry_and_listing(&cache, url).0.key, Some(second));
}

#[test]
fn an_add_does_not_undo_follow_branch_switched_while_it_downloaded() {
    let w = World::new("add-follow-race");
    let url = "https://forge.example/o/timer";
    w.serve_git_mod(url, "a/timer", &["1.0.0"]);
    w.add(url);
    let cache = w.b.cache.path().to_path_buf();
    // (the source is added again as it is, and while that downloads a second program switches it to its branch)
    w.hook({
        let cache = cache.clone();
        move || {
            let other = World::new("add-follow-race-other");
            other.serve_git_mod(url, "a/timer", &["1.0.0"]);
            let follow = SourceAdd { url: url.into(), follow_branch: true, yes: true, ..SourceAdd::default() };
            other.cli_on(&cache, Op::SourceAdd(follow));
        }
    });
    let again = SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() };
    let e = w.op(Caller::Cli, Op::SourceAdd(again)).unwrap_err();
    assert_eq!(e.code, "busy", "{}", e.text);
    assert!(entry_and_listing(&cache, url).0.follow_branch, "the switch made meanwhile stays");
}

#[test]
fn reads_go_on_without_a_source_never_fetched_when_the_lock_cannot_be_taken() {
    let w = World::new("read-no-lock");
    let url = "https://a.example/longshot-repo.json";
    let sha = "a".repeat(64);
    w.serve_repo(
        url,
        1,
        &json!([{"id": "a/hud", "releases": [release("1.0.0", &sha, "https://cdn.example/1.lsmod")]}]),
    );
    w.add(url);
    // (a default repo never fetched, and a lock file that cannot be opened: a folder in its place)
    let (sk, pk) = keys(4);
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    w.net.serve_git(MOVED_TO, default_index(&sk, &pk, &[]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo {
        url: MOVED_TO,
        name: "Default",
        key,
        former: &[],
    }]);
    let lock = Place::new(w.b.cache.path()).root.join(crate::sources::LOCK);
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!((&list[0]["mods"], &list[1]["fetched"]), (&json!(1), &Value::Null), "{list}");
    assert_eq!(w.cli(Op::Search(SearchArgs::default()))["mods"][0]["id"], "a/hud");
    w.cli(Op::Details(DetailsArgs { id: "a/hud".into(), source: None }));
    // (a change still fails)
    let e = w.op(Caller::Cli, Op::Sources(SourcesArgs { refresh: true })).unwrap_err();
    assert_eq!(e.code, "failed", "{}", e.text);
    // (the lock there again: fetched)
    std::fs::remove_dir(&lock).unwrap();
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert!(list[1]["fetched"].is_string(), "{list}");
}

#[test]
fn a_source_only_looked_at_takes_no_lock() {
    let w = World::new("add-looked-at");
    let url = "https://a.example/longshot-repo.json";
    w.serve_repo(url, 1, &json!([]));
    let r = w.cli(Op::SourceAdd(SourceAdd { url: url.into(), ..SourceAdd::default() }));
    assert_eq!(r["added"], false);
    let lock = Place::new(w.b.cache.path()).root.join(crate::sources::LOCK);
    assert!(!lock.exists(), "no lock is made or taken: a read-only cache can still be asked what a source is");
}

#[test]
fn adding_over_a_mod_asks_first_and_a_new_one_loses_the_old_grants() {
    let w = World::new("replace");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("replace-src");
    let one = mod_files("me/own", "0.1.0", "first");
    let f1 = src.write("one.lsmod", lsmod(&borrowed(&one)));
    let add = |f: &std::path::Path, plan: bool, replace: bool| {
        let replace = if replace { Replace::Only(vec!["me/own".to_owned()]) } else { Replace::Unset };
        w.op(Caller::Cli, Op::AddFile(PathArgs { path: f.to_string_lossy().into_owned(), plan, replace, name: None }))
    };
    add(&f1, false, false).unwrap();
    // (the player granted it things)
    crate::profile::edit(&dir, |p| {
        p.entry_mut("me/own").unwrap().set_granted(&["storage".to_owned()]);
        Ok(())
    })
    .unwrap();
    let own = crate::profile::from_in(&dir, "me/own");
    let mut t = crate::profile::Trust::read(&dir).unwrap();
    t.set("me/own", &own, "granted", r#"["exefs"]"#).unwrap();
    t.write().unwrap();
    // (the same files again: a replace that keeps them)
    let p = add(&f1, true, false).unwrap();
    assert_eq!((p["replaces"].as_bool(), p["same_content"].as_bool()), (Some(true), Some(true)));
    assert_eq!(add(&f1, false, false).unwrap_err().code, "refused", "a replace needs --replace");
    let r = add(&f1, false, true).unwrap();
    assert_eq!(r["grants_dropped"], false);
    assert_eq!(crate::profile::Trust::read(&dir).unwrap().granted("me/own", &own), ["exefs"]);
    // (other files: the grants go)
    let two = mod_files("me/own", "0.2.0", "second");
    let f2 = src.write("two.lsmod", lsmod(&borrowed(&two)));
    let p = add(&f2, true, false).unwrap();
    assert_eq!(
        (p["version"].as_str(), p["same_content"].as_bool(), p["code"].as_bool()),
        (Some("0.2.0"), Some(false), Some(false))
    );
    let r = add(&f2, false, true).unwrap();
    assert_eq!((r["replaced"].as_bool(), r["grants_dropped"].as_bool()), (Some(true), Some(true)));
    assert!(crate::profile::Trust::read(&dir).unwrap().granted("me/own", &own).is_empty());
    assert!(
        crate::profile::Trust::read(&dir)
            .unwrap()
            .granted("me/own", &crate::profile::from_in(&dir, "me/own"))
            .is_empty()
    );
    assert!(Profile::read(&dir).unwrap().entry("me/own").unwrap().granted().is_empty());
    // (the released launcher's bare --replace, `true`: any mod it meets; a list of another id refuses)
    let three = src.write("three.lsmod", lsmod(&borrowed(&mod_files("me/own", "0.3.0", "third"))));
    let path = three.to_string_lossy().into_owned();
    let other = PathArgs { path: path.clone(), replace: Replace::Only(vec!["me/else".into()]), ..PathArgs::default() };
    assert_eq!(w.op(Caller::Cli, Op::AddFile(other)).unwrap_err().code, "refused");
    let any = PathArgs { path, replace: Replace::Any, ..PathArgs::default() };
    assert_eq!(w.op(Caller::Cli, Op::AddFile(any)).unwrap()["replaced"], true);
}

#[test]
fn replace_reads_as_true_false_a_list_or_nothing() {
    let read = |v: Value| serde_json::from_value::<PathArgs>(json!({"path": "p", "replace": v})).map(|a| a.replace);
    assert_eq!(read(json!(true)).unwrap(), Replace::Any);
    assert_eq!(read(json!(false)).unwrap(), Replace::Only(Vec::new()));
    assert_eq!(read(json!(["a/b"])).unwrap(), Replace::Only(vec!["a/b".into()]));
    assert_eq!(read(Value::Null).unwrap(), Replace::Unset);
    assert!(read(json!(1)).is_err());
    let none: PathArgs = serde_json::from_value(json!({"path": "p"})).unwrap();
    assert_eq!(none.replace, Replace::Unset);
    assert_eq!(serde_json::to_value(&none).unwrap(), json!({"path": "p", "plan": false, "name": null}));
    // (unset: the op's own default; a list: those ids alone)
    assert!(Replace::Unset.allows("a/b", true) && !Replace::Unset.allows("a/b", false));
    assert!(Replace::Any.allows("a/b", false));
    assert!(!Replace::Only(vec!["c/d".into()]).allows("a/b", true));
}

/// What a mod replaces is checked again under the profile's lock before its files go in: another program's change
/// since its files were written is `busy`, and nothing of it is put in.
#[test]
fn a_mod_changed_while_another_was_written_refuses_it_and_writes_nothing() {
    let w = World::new("recheck");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("recheck-src");
    let f1 = src.write("one.lsmod", lsmod(&borrowed(&mod_files("me/own", "0.1.0", "first"))));
    let f2 = src.write("two.lsmod", lsmod(&borrowed(&mod_files("me/own", "0.2.0", "second"))));
    let add = |f: &std::path::Path| PathArgs { path: f.to_string_lossy().into_owned(), ..PathArgs::default() };
    w.cli(Op::AddFile(add(&f1)));
    let net: Rc<dyn crate::net::Net> = Rc::new(FakeNet::default());
    w.b.with(|cx| {
        let env = Env { cx, net, id: 7, events: &|_| {}, cancelled: &|| false };
        let scratch = Scratch::new("recheck-scratch");
        let (m, keep) = super::read_add(&f2, &env, scratch.path()).unwrap();
        let checked = super::replaced_by(&env, &dir, "me/own", None).unwrap();
        let p = super::prepare_add(&env, &dir, m, keep.as_deref(), checked, None).unwrap();
        // (the mod removed meanwhile)
        crate::profile::edit(&dir, |p| {
            p.remove("me/own").unwrap();
            Ok(())
        })
        .unwrap();
        let e = super::commit(&env, &dir, vec![p]).unwrap_err();
        assert_eq!(e.code, "busy", "{}", e.text);
    });
    assert!(Profile::read(&dir).unwrap().entry("me/own").is_none(), "nothing put in");
    let left: Vec<_> = std::fs::read_dir(dir.join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, [std::ffi::OsString::from("me~own.lsmod")], "the staged copy is gone");
}

#[test]
fn a_removed_mods_grants_go_with_it_and_a_new_one_of_its_id_asks_again() {
    let w = World::new("remove-grants");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("remove-grants-src");
    let one = mod_files("me/held", "0.1.0", "first");
    let f1 = src.write("one.lsmod", lsmod(&borrowed(&one)));
    let add = |f: &std::path::Path| {
        w.op(Caller::Cli, Op::AddFile(PathArgs { path: f.to_string_lossy().into_owned(), ..PathArgs::default() }))
    };
    let grant = |from: &str| {
        let mut t = crate::profile::Trust::read(&dir).unwrap();
        t.set("me/held", from, "granted", r#"["memory.write"]"#).unwrap();
        t.write().unwrap();
    };
    add(&f1).unwrap();
    let first = crate::profile::from_in(&dir, "me/held");
    grant(&first);
    w.cli(Op::Remove(RemoveArgs { id: "me/held".into(), all_profiles: false, keep_files: false }));
    assert!(crate::profile::Trust::read(&dir).unwrap().granted("me/held", &first).is_empty(), "removed: its grants go");
    // (a grant left in the trust file with no entry, as a remove before this fix left it: a new add asks again)
    grant(&first);
    let other = mod_files("me/held", "9.0.0", "someone else's");
    add(&src.write("other.lsmod", lsmod(&borrowed(&other)))).unwrap();
    let now = crate::profile::from_in(&dir, "me/held");
    assert_ne!(now, first, "another copy");
    assert!(crate::profile::Trust::read(&dir).unwrap().granted("me/held", &now).is_empty(), "a new mod of that id");
}

#[test]
fn remove_never_resolves_a_network_or_device_path() {
    assert!(super::local_path(std::path::Path::new("/home/p/mods/x")));
    assert!(!super::local_path(std::path::Path::new("//host/share/mods/x")));
    #[cfg(windows)]
    for bad in [r"\\host\share\x", r"\\?\UNC\host\x", r"\\.\pipe\x"] {
        assert!(!super::local_path(std::path::Path::new(bad)), "{bad}");
    }
    let w = World::new("remove-unc");
    let e = w.op(
        Caller::Cli,
        Op::Remove(RemoveArgs { id: "//host/share/mods/x".into(), all_profiles: false, keep_files: false }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
}

#[test]
fn a_zip_is_added_or_imported_through_the_archive_readers_rules() {
    let w = World::new("zips");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("zips-src");
    // (a zip of a mod's folder: its top folder holds mod.toml)
    let files = mod_files("me/zipped", "1.0.0", "");
    let inner: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (format!("zipped/{p}"), b.clone())).collect();
    let z = src.write("zipped.zip", lsmod(&borrowed(&inner)));
    let r = w.cli(Op::AddFile(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&files), "the same mod as its folder");
    assert_eq!(w.pin("me/zipped"), Some(Pin::Manual { path: "mods/me~zipped".into() }));
    assert!(dir.join("mods/me~zipped/mod.toml").is_file());
    // (an emulator mod's zip: named by the zip)
    let z = src.write("Green Grass.zip", lsmod(&[("romfs/a.bin", &b"a"[..])]));
    let r = w.cli(Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r[0]["id"], "local/green-grass");
    // (an entry out of its folder is refused)
    let z = src.write("evil.zip", lsmod(&[("../evil/romfs/a.bin", &b"a"[..])]));
    assert!(
        w.op(Caller::Cli, Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }))
            .is_err()
    );
}

/// A zip a Windows tool wrote with '\' between a name's parts (PowerShell 5.1's Compress-Archive): added and imported
/// as its folders, the same mod as with '/'; one whose '\' leads out of its folder still refused.
#[test]
fn a_zip_written_with_windows_separators_is_added_or_imported() {
    let w = World::new("zips-backslash");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("zips-backslash-src");
    let files = mod_files("me/zipped", "1.0.0", "");
    let inner: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (format!("zipped\\{p}"), b.clone())).collect();
    let z = src.write("zipped.zip", lsmod(&borrowed(&inner)));
    let r = w.cli(Op::AddFile(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&files), "the same mod as its folder");
    assert!(dir.join("mods/me~zipped/mod.toml").is_file());
    let z = src.write("Green Grass.zip", lsmod(&[("Green Grass\\romfs\\a.bin", &b"a"[..])]));
    let r = w.cli(Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r[0]["id"], "local/green-grass");
    let z = src.write("evil.zip", lsmod(&[("..\\evil\\romfs\\a.bin", &b"a"[..])]));
    let e = w
        .op(Caller::Cli, Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }))
        .unwrap_err();
    assert!(e.code == "failed" && e.text.contains("\"..\" part"), "{e:?}");
}

/// A package (.lsmod) with '\' in a name, which no other reader of a package takes, stays refused: added, and imported
/// (import reads any archive by its bytes: an emulator mod in it is not taken either).
#[test]
fn a_package_written_with_windows_separators_is_refused_added_or_imported() {
    let w = World::new("packages-backslash");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("packages-backslash-src");
    let mut package = mod_files("me/package", "1.0.0", "");
    package.push(("assets\\icon.png".to_owned(), b"png".to_vec()));
    let p = src.write("me.package_1.0.0.lsmod", lsmod(&borrowed(&package)));
    let e = w
        .op(Caller::Cli, Op::AddFile(PathArgs { path: p.to_string_lossy().into_owned(), ..PathArgs::default() }))
        .unwrap_err();
    assert!(e.text.contains("a backslash in assets\\icon.png"), "{e:?}");
    assert!(!dir.join("mods/me~package").exists());
    let mut bonus = mod_files("me/bonus", "1.0.0", "");
    bonus.push(("bonus\\romfs\\a.bin".to_owned(), b"a".to_vec()));
    let p = src.write("me.bonus_1.0.0.lsmod", lsmod(&borrowed(&bonus)));
    let e = w
        .op(Caller::Cli, Op::Import(PathArgs { path: p.to_string_lossy().into_owned(), ..PathArgs::default() }))
        .unwrap_err();
    assert!(e.text.contains("a backslash in bonus\\romfs\\a.bin"), "{e:?}");
    assert!(!dir.join("mods/local~bonus").exists());
}

/// The player's own zip of an emulator mod imports under the import's limits, its files copied; a zip
/// bomb (an entry far past the archive reader's ratio) is still refused.
#[test]
fn a_large_emulator_zip_imports_and_a_zip_bomb_does_not() {
    let w = World::new("zips-large");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("zips-large-src");
    // (a zip over the archive reader's default 50,000 entries passes the import's reading of it; unpacking that many
    // files takes minutes in a debug build, so it stops there)
    let names: Vec<String> = (0..=content::archive::MAX_ENTRIES).map(|i| format!("romfs/{i}")).collect();
    let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    let z = src.write("Many.zip", lsmod(&many));
    assert!(content::archive::Archive::open(&z, None).is_err(), "over the default");
    let a = content::archive::Archive::open(&z, Some(&crate::unpack::zip_limits())).unwrap();
    assert_eq!(a.count(), names.len());
    let z = src.write("Randomizer.zip", lsmod(&[("romfs/a.bin", &b"r"[..])]));
    let r = w.cli(Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert_eq!(r[0]["id"], "local/randomizer");
    // (8 MiB of zeros deflated to a few KiB: past the ratio of 200)
    let z = src.write("bomb.zip", deflated_zip("romfs/a.bin", &vec![0u8; 8 << 20]));
    let e = w.op(Caller::Cli, Op::Import(PathArgs { path: z.to_string_lossy().into_owned(), ..PathArgs::default() }));
    assert!(e.is_err(), "a zip bomb is refused");
    assert!(!dir.join("mods/local~bomb").exists());
}

/// A zip of one deflated file.
fn deflated_zip(name: &str, data: &[u8]) -> Vec<u8> {
    let body = miniz_oxide::deflate::compress_to_vec(data, 9);
    let n = |v: usize| u32::try_from(v).expect("small");
    let crc = content::assets::png::crc32(data);
    let head = |sig: u32, out: &mut Vec<u8>, central: bool| {
        out.extend_from_slice(&sig.to_le_bytes());
        if central {
            out.extend_from_slice(&20u16.to_le_bytes());
        }
        for v in [20u16, 0x0800, 8, 0, 0x21] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, n(body.len()), n(data.len())] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&u16::try_from(name.len()).expect("short").to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        if central {
            out.extend_from_slice(&[0u8; 6]);
            out.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(name.as_bytes());
    };
    let mut out = Vec::new();
    head(0x0403_4b50, &mut out, false);
    out.extend_from_slice(&body);
    let mut central = Vec::new();
    head(0x0201_4b50, &mut central, true);
    let cd_offset = n(out.len());
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&n(central.len()).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn import_names_one_mod_as_asked() {
    let w = World::new("import-name");
    let src = Scratch::new("import-name-src");
    src.write("x1/romfs/a.bin", "a");
    let one = src.path().join("x1").to_string_lossy().into_owned();
    let r = w.cli(Op::Import(PathArgs { path: one, name: Some("Better Grass".into()), ..PathArgs::default() }));
    assert_eq!(r[0]["id"], "local/better-grass");
    let made = w.b.profile_dir.as_ref().unwrap().join("mods/local~better-grass/mod.toml");
    let m = api::manifest::parse_toml(&std::fs::read(made).unwrap(), api::manifest::Reader::Player).unwrap();
    assert_eq!(m.name, "Better Grass");
    src.write("x2/romfs/b.bin", "b");
    let both = src.path().to_string_lossy().into_owned();
    let e = w.op(Caller::Cli, Op::Import(PathArgs { path: both, name: Some("One".into()), ..PathArgs::default() }));
    assert_eq!(e.unwrap_err().code, "bad_args", "one name, two mods");
}

/// `import`'s plan: each mod's id, content hash (the import's), code and permissions, whether it replaces one,
/// nothing written. A second import of the same id is refused without `replace`, and no empty trust file is left.
#[test]
fn import_plans_and_replaces_only_when_asked() {
    let w = World::new("import-plan");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("import-plan-src");
    src.write("Grass/romfs/a.bin", "a");
    src.write("Grass/exefs/main.ips", "PATCH");
    let path = src.path().join("Grass").to_string_lossy().into_owned();
    let plan = w.cli(Op::Import(PathArgs { path: path.clone(), plan: true, ..PathArgs::default() }));
    assert_eq!(plan[0]["id"], "local/grass", "{plan}");
    assert_eq!(
        (&plan[0]["kind"], &plan[0]["replaces"], &plan[0]["code"]),
        (&json!("import"), &json!(false), &json!(true))
    );
    assert_eq!(plan[0]["permissions"], json!(["exefs"]));
    assert!(!dir.join("mods/local~grass").exists(), "a plan writes nothing");
    let r = w.cli(Op::Import(PathArgs { path: path.clone(), ..PathArgs::default() }));
    assert_eq!(r[0]["sha256"], plan[0]["sha256"], "the plan's hash is the import's");
    assert!(!dir.join(crate::profile::TRUST_FILE).exists(), "no empty trust file");
    let again = w.cli(Op::Import(PathArgs { path: path.clone(), plan: true, ..PathArgs::default() }));
    assert_eq!((&again[0]["replaces"], &again[0]["same_content"]), (&json!(true), &json!(true)), "{again}");
    // (a list names the only mods it may replace: an empty one, `false`, none. Not saying replaces any, as `import`
    // always did: the released launcher imports over a mod after its own question)
    let none = PathArgs { path: path.clone(), replace: Replace::Only(Vec::new()), ..PathArgs::default() };
    let e = w.op(Caller::Cli, Op::Import(none)).unwrap_err();
    assert_eq!(e.code, "refused", "{}", e.text);
    let named =
        PathArgs { path: path.clone(), replace: Replace::Only(vec!["local/grass".into()]), ..PathArgs::default() };
    assert_eq!(w.cli(Op::Import(named))[0]["replaced"], true);
    let r = w.cli(Op::Import(PathArgs { path: path.clone(), ..PathArgs::default() }));
    assert_eq!(r[0]["replaced"], true);
    // (a profile that can't be read stops the import before anything is written, replace or not)
    let before = std::fs::read(dir.join("mods/local~grass/exefs/main.ips")).unwrap();
    std::fs::write(dir.join("profile.json"), "{not json").unwrap();
    src.write("Grass/exefs/main.ips", "OTHER");
    for replace in [Replace::Unset, Replace::Only(vec!["local/grass".to_owned()])] {
        let e = w.op(Caller::Cli, Op::Import(PathArgs { path: path.clone(), replace, ..PathArgs::default() }));
        assert!(e.as_ref().is_err_and(|e| e.code != "refused"), "{e:?}");
        assert_eq!(std::fs::read(dir.join("mods/local~grass/exefs/main.ips")).unwrap(), before);
    }
}

/// A pack with a mod at its root (`romfs/`) and an Atmosphere patch set in it: both are imported, the set as a mod of
/// its own with its patches in `exefs/`, whether the pack or the folder holding it is given. The root mod's left-out
/// files do not name the set's.
#[test]
fn a_pack_with_a_root_romfs_and_a_patch_set_imports_both() {
    let src = Scratch::new("import-root-set-src");
    src.write("Pack/romfs/a.bin", "a");
    src.write("Pack/atmosphere/exefs_patches/fps/e0.ips", "PATCHEOF");
    src.write("Pack/readme.txt", "hi");
    for (world, given) in
        [("import-root-set", src.path().join("Pack")), ("import-root-set-up", src.path().to_path_buf())]
    {
        let w = World::new(world);
        let dir = w.b.profile_dir.clone().unwrap();
        let r = w.cli(Op::Import(PathArgs { path: given.to_string_lossy().into_owned(), ..PathArgs::default() }));
        let ids: Vec<&str> = r.as_array().unwrap().iter().filter_map(|m| m["id"].as_str()).collect();
        assert_eq!(ids, ["local/pack", "local/fps"], "{world}: the set inside the root mod is found");
        assert_eq!(r[0]["left_out"], json!(["readme.txt"]), "{world}");
        assert_eq!((r[0]["code"].as_bool(), r[1]["code"].as_bool()), (Some(false), Some(true)), "{world}");
        assert_eq!(std::fs::read(dir.join("mods/local~fps/exefs/e0.ips")).unwrap(), b"PATCHEOF");
        assert!(dir.join("mods/local~pack/romfs/a.bin").is_file());
        assert!(!dir.join("mods/local~pack/atmosphere").exists(), "{world}: the set is not the root mod's too");
    }
}

/// Two mods found in one import that would be one id (two packs' patch sets of one name) are refused before anything
/// is written, naming both; one at a time with `--name`, each is a mod of its own. Imported again, a mod replaces the
/// profile's mod of its id (an earlier import of it), and the result says so.
#[test]
fn two_sets_of_one_name_are_refused_before_anything_is_written() {
    let w = World::new("import-collide");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("import-collide-src");
    src.write("A/atmosphere/exefs_patches/fps/e0.ips", "PATCH-A");
    src.write("B/atmosphere/exefs_patches/FPS/e0.ips", "PATCH-B");
    src.write("B/contents/0100F2C0115B6000/Grass/romfs/a.bin", "a");
    let path = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let r = w.op(Caller::Cli, Op::Import(PathArgs { path: path(src.path()), ..PathArgs::default() }));
    assert_eq!(r.as_ref().map_err(|e| e.code.as_str()).err(), Some("refused"), "both would be local/fps: {r:?}");
    let text = r.unwrap_err().text;
    assert!(text.contains("local/fps") && text.contains("--name"), "{text}");
    for set in ["A/atmosphere/exefs_patches/fps", "B/atmosphere/exefs_patches/FPS"] {
        let at = set.split('/').fold(src.path().to_path_buf(), |p, c| p.join(c));
        assert!(text.contains(&path(&at)), "names {set}: {text}");
    }
    assert!(
        !dir.join("mods").exists() || std::fs::read_dir(dir.join("mods")).unwrap().next().is_none(),
        "nothing written"
    );
    assert!(w.pin("local/fps").is_none() && w.pin("local/grass").is_none());
    let one = |set: &str, name: Option<&str>| {
        let path = path(&src.path().join(set));
        w.cli(Op::Import(PathArgs { path, name: name.map(str::to_owned), ..PathArgs::default() }))
    };
    let a = one("A/atmosphere/exefs_patches/fps", None);
    assert_eq!((a[0]["id"].as_str(), a[0]["replaced"].as_bool()), (Some("local/fps"), Some(false)));
    let b = one("B/atmosphere/exefs_patches/FPS", Some("fps B"));
    assert_eq!((b[0]["id"].as_str(), b[0]["replaced"].as_bool()), (Some("local/fps-b"), Some(false)));
    assert_eq!(std::fs::read(dir.join("mods/local~fps/exefs/e0.ips")).unwrap(), b"PATCH-A");
    assert_eq!(std::fs::read(dir.join("mods/local~fps-b/exefs/e0.ips")).unwrap(), b"PATCH-B");
    // (the same id again: refused by a list without it; named, the profile's mod of that id is replaced, and the
    // result says so)
    let b_path = path(&src.path().join("B/atmosphere/exefs_patches/FPS"));
    let none = PathArgs { path: b_path.clone(), replace: Replace::Only(Vec::new()), ..PathArgs::default() };
    let e = w.op(Caller::Cli, Op::Import(none)).unwrap_err();
    assert_eq!(e.code, "refused", "{}", e.text);
    assert_eq!(std::fs::read(dir.join("mods/local~fps/exefs/e0.ips")).unwrap(), b"PATCH-A");
    let again = w.cli(Op::Import(PathArgs {
        path: b_path,
        replace: Replace::Only(vec!["local/fps".into()]),
        ..PathArgs::default()
    }));
    assert_eq!((again[0]["id"].as_str(), again[0]["replaced"].as_bool()), (Some("local/fps"), Some(true)));
    assert_eq!(std::fs::read(dir.join("mods/local~fps/exefs/e0.ips")).unwrap(), b"PATCH-B");
}

#[test]
fn removing_a_mod_of_ones_own_deletes_its_folder_unless_kept() {
    let w = World::new("remove-own");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("remove-own-src");
    src.write("a/romfs/x.bin", "x");
    src.write("b/romfs/y.bin", "y");
    let imp = |n: &str| {
        w.cli(Op::Import(PathArgs { path: src.path().join(n).to_string_lossy().into_owned(), ..PathArgs::default() }))
    };
    imp("a");
    imp("b");
    let f = dir.join("mods/local~a/romfs/x.bin");
    let mut perm = std::fs::metadata(&f).unwrap().permissions();
    perm.set_readonly(true);
    std::fs::set_permissions(&f, perm).unwrap();
    let r = w.cli(Op::Remove(RemoveArgs { id: "local/a".into(), all_profiles: false, keep_files: false }));
    assert_eq!(r["deleted"].as_array().unwrap().len(), 1);
    assert!(!dir.join("mods/local~a").exists(), "deleted, read-only file and all");
    w.cli(Op::Remove(RemoveArgs { id: "local/b".into(), all_profiles: false, keep_files: true }));
    assert!(dir.join("mods/local~b/romfs/y.bin").is_file());
}

#[test]
fn removing_an_entry_keeps_a_folder_that_is_another_mod_to_the_game() {
    // (a launcher's entry for a folder whose mod.json nothing reads any more: the game lists the folder by its name)
    let w = World::new("remove-unlabelled");
    let dir = w.b.profile_dir.clone().unwrap();
    for n in ["Grass", "trees"] {
        std::fs::create_dir_all(dir.join("mods").join(n).join("romfs")).unwrap();
        std::fs::write(dir.join("mods").join(n).join("romfs/x.bin"), "x").unwrap();
    }
    std::fs::write(dir.join("mods/Grass/mod.json"), r#"{"id":"local/grass"}"#).unwrap();
    let add = |id: &str, path: &str| {
        crate::profile::edit(&dir, |p| p.add(id, &Pin::Manual { path: path.into() }, true)).unwrap();
    };
    add("local/grass", "mods/Grass");
    add("local/trees", "mods/trees");
    let rm = |id: &str| w.cli(Op::Remove(RemoveArgs { id: id.into(), all_profiles: false, keep_files: false }));
    let r = rm("local/grass");
    assert_eq!(r["deleted"], json!([]), "the mod's only copy");
    assert!(dir.join("mods/Grass/romfs/x.bin").is_file());
    assert!(Profile::read(&dir).unwrap().entry("local/grass").is_none());
    // (no entry names the folder now: the row the game lists is removed as any folder is)
    assert_eq!(rm("mods/Grass")["path"], "mods/Grass");
    assert!(!dir.join("mods/Grass").exists());
    // (an entry of the folder's own id still takes its folder with it)
    assert_eq!(rm("local/trees")["deleted"].as_array().unwrap().len(), 1);
    assert!(!dir.join("mods/trees").exists());
}

#[test]
fn removing_an_entry_keeps_a_folder_that_holds_another_mod() {
    let w = World::new("remove-nested");
    let dir = w.b.profile_dir.clone().unwrap();
    let mods = dir.join("mods");
    let write = |rel: &str, text: &str| {
        std::fs::create_dir_all(mods.join(rel).parent().unwrap()).unwrap();
        std::fs::write(mods.join(rel), text).unwrap();
    };
    write("Pack/Grass/romfs/x.bin", "x");
    write("Set/exefs_patches/fps/a.ips", "PATCHEOF");
    write("Owned/me/good/mod.toml", "id = \"me/good\"\nname = \"Good\"\nversion = \"1.0.0\"\n");
    write("Zips/a.lsmod", "a package");
    write("Empty/readme.txt", "no mod");
    write("Whole/mod.toml", "id = \"me/whole\"\nname = \"Whole\"\nversion = \"1.0.0\"\n");
    write("Whole/romfs/x.bin", "x");
    write("Named/mod.toml", "id = \"me/named\"\nname = \"Named\"\nversion = \"1.0.0\"\n");
    // (the most bytes the game reads of a mod.toml)
    let big = "id = \"me/big\"\nname = \"Big\"\nversion = \"1.0.0\"\n#";
    write("Big/mod.toml", &format!("{big}{}", "x".repeat(api::loader::MANIFEST_MAX - big.len())));
    write("Broken/mod.toml", "id = ");
    write("Broken/romfs/x.bin", "x");
    write("Bad/mod.toml", "id = ");
    for (id, name) in [
        ("local/pack", "Pack"),
        ("local/set", "Set"),
        ("local/owned", "Owned"),
        ("local/zips", "Zips"),
        ("local/empty", "Empty"),
        ("me/whole", "Whole"),
        // (its mod.toml is another mod's; one that cannot be read is the game's by its folder's name)
        ("local/old", "Named"),
        ("local/Big", "Big"),
        ("me/broken", "Broken"),
        ("local/Bad", "Bad"),
    ] {
        let pin = Pin::Manual { path: format!("mods/{name}") };
        crate::profile::edit(&dir, |p| p.add(id, &pin, true)).unwrap();
        let r = w.cli(Op::Remove(RemoveArgs { id: id.into(), all_profiles: false, keep_files: false }));
        let kept = !matches!(name, "Empty" | "Whole" | "Bad");
        assert_eq!(mods.join(name).exists(), kept, "{name}: {r}");
        assert_eq!(r["deleted"].as_array().unwrap().is_empty(), kept, "{name}: {r}");
    }
}

#[test]
fn removing_an_entry_never_looks_at_a_path_outside_mods() {
    let w = World::new("remove-outside");
    let dir = w.b.profile_dir.clone().unwrap();
    // (a folder that would be another mod, were it looked at: the answer is the refusal, as for a network path)
    let outside = Scratch::new("remove-outside-src");
    outside.write("Grass/romfs/x.bin", "x");
    let there = outside.path().join("Grass");
    let there_text = there.to_string_lossy().into_owned();
    let network = r"\\server\share\Grass";
    for path in [
        // (joined to mods/, an absolute path replaces it)
        format!("mods/{there_text}"),
        there_text,
        "mods/../mods/Grass".to_owned(),
        network.to_owned(),
        format!("mods/{network}"),
    ] {
        let doc = json!({"v": 1, "name": "T", "mods": [{"id": "local/grass", "path": path, "on": true}]});
        std::fs::write(dir.join("profile.json"), doc.to_string()).unwrap();
        let e = w.op(
            Caller::Cli,
            Op::Remove(RemoveArgs { id: "local/grass".into(), all_profiles: false, keep_files: false }),
        );
        assert_eq!(e.unwrap_err().code, "refused", "{path}");
    }
    assert!(there.join("romfs/x.bin").is_file());
}

#[test]
fn enable_and_disable_switch_a_mod_in_place() {
    let w = World::new("switch");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("switch-src");
    src.write("a/romfs/x.bin", "x");
    w.cli(Op::Import(PathArgs { path: src.path().join("a").to_string_lossy().into_owned(), ..PathArgs::default() }));
    let id = || crate::ops::IdArgs { id: "local/a".into() };
    let r = w.cli(Op::Disable(id()));
    assert_eq!(
        (r["on"].as_bool(), r["changed"].as_bool(), r["code"].as_bool()),
        (Some(false), Some(true), Some(false))
    );
    assert!(!Profile::read(&dir).unwrap().entry("local/a").unwrap().on());
    assert_eq!(w.cli(Op::Disable(id()))["changed"], false);
    w.cli(Op::Enable(id()));
    assert!(Profile::read(&dir).unwrap().entry("local/a").unwrap().on());
    assert_eq!(w.op(Caller::Game, Op::Enable(id())).unwrap_err().code, "refused");
    let e = w.op(Caller::Cli, Op::Enable(crate::ops::IdArgs { id: "a/none".into() }));
    assert_eq!(e.unwrap_err().code, "not_found");
}

#[test]
fn order_moves_a_mod_in_place() {
    let w = World::new("order");
    let src = Scratch::new("order-src");
    for n in ["a", "b", "c"] {
        src.write(&format!("{n}/romfs/x.bin"), n);
        w.cli(Op::Import(PathArgs { path: src.path().join(n).to_string_lossy().into_owned(), ..PathArgs::default() }));
    }
    let mv = |up, down, to| w.op(Caller::Cli, Op::Order(crate::ops::OrderArgs { id: "local/c".into(), up, down, to }));
    let r = mv(true, false, None).unwrap();
    assert_eq!((r["from"].as_u64(), r["to"].as_u64()), (Some(3), Some(2)));
    assert_eq!(r["order"], json!(["local/a", "local/c", "local/b"]));
    assert_eq!(mv(false, false, Some(1)).unwrap()["order"], json!(["local/c", "local/a", "local/b"]));
    assert_eq!(mv(false, true, None).unwrap()["order"], json!(["local/a", "local/c", "local/b"]));
    assert_eq!(mv(true, true, None).unwrap_err().code, "bad_args");
    let none =
        w.op(Caller::Cli, Op::Order(crate::ops::OrderArgs { id: "a/none".into(), up: true, ..Default::default() }));
    assert_eq!(none.unwrap_err().code, "not_found");
    assert_eq!(
        w.op(Caller::Game, Op::Order(crate::ops::OrderArgs { id: "local/c".into(), up: true, ..Default::default() }))
            .unwrap_err()
            .code,
        "refused"
    );
    let p = Profile::read(w.b.profile_dir.as_ref().unwrap()).unwrap();
    assert_eq!(p.mods().iter().map(crate::profile::Entry::id).collect::<Vec<_>>(), ["local/a", "local/c", "local/b"]);
}

#[test]
fn order_keeps_a_mod_that_loads_last_below_the_others() {
    let w = World::new("order-last");
    let dir = w.b.profile_dir.clone().unwrap();
    for (folder, id, order) in [("rando", "r/rando", "order = \"last\"\n"), ("a", "x/a", ""), ("b", "x/b", "")] {
        let at = dir.join("mods").join(folder);
        std::fs::create_dir_all(&at).unwrap();
        let text = format!("id = \"{id}\"\nname = \"{folder}\"\nversion = \"1.0.0\"\n{order}");
        std::fs::write(at.join("mod.toml"), text).unwrap();
        let path = format!("mods/{folder}");
        crate::profile::edit(&dir, |p| p.add(id, &Pin::Manual { path }, true)).unwrap();
    }
    let mv = |id: &str, to| {
        w.op(Caller::Cli, Op::Order(crate::ops::OrderArgs { id: id.into(), up: false, down: false, to: Some(to) }))
            .unwrap()["order"]
            .clone()
    };
    // (added first, so first in profile.json: put below at the first move; no move crosses the line)
    assert_eq!(mv("x/b", 1), json!(["x/b", "x/a", "r/rando"]));
    assert_eq!(mv("x/b", 3), json!(["x/a", "x/b", "r/rando"]));
    assert_eq!(mv("r/rando", 1), json!(["x/a", "x/b", "r/rando"]));
}

#[test]
fn remove_deletes_a_folder_of_mods_that_no_entry_names() {
    let w = World::new("remove-unlisted");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("remove-unlisted-src");
    src.write("a/romfs/x.bin", "x");
    w.cli(Op::Import(PathArgs { path: src.path().join("a").to_string_lossy().into_owned(), ..PathArgs::default() }));
    std::fs::create_dir_all(dir.join("mods/stray/romfs")).unwrap();
    std::fs::write(dir.join("mods/stray/romfs/y.bin"), "y").unwrap();
    let rm =
        |id: &str| w.op(Caller::Cli, Op::Remove(RemoveArgs { id: id.into(), all_profiles: false, keep_files: false }));
    assert_eq!(rm("mods/local~a").unwrap_err().code, "refused", "an entry's folder goes by its id");
    assert_eq!(rm("../outside").unwrap_err().code, "not_found");
    assert_eq!(rm("mods/none").unwrap_err().code, "not_found");
    let r = rm(&dir.join("mods/stray").to_string_lossy()).unwrap();
    assert_eq!(r["path"], "mods/stray");
    assert!(!dir.join("mods/stray").exists());
    assert!(dir.join("mods/local~a/romfs/x.bin").is_file());
}

#[test]
fn a_default_repo_is_there_unasked_its_key_built_in_and_a_removal_is_remembered() {
    let w = World::new("defaults");
    let url = "https://forge.example/official/mods.git";
    let (sk, pk) = keys(4);
    let timer = mod_files("official/timer", "1.0.0", "");
    w.net.serve("https://forge.example/timer.lsmod", lsmod(&borrowed(&timer)));
    let index = |sk: &ed25519_dalek::SigningKey, pk: &str| {
        let mods = json!([{"id": "official/timer", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1,
            "sha256": hash(&timer), "size": 1, "permissions": ["state.read"],
            "files": [{"url": "https://forge.example/timer.lsmod"}]}]}]);
        let text = serde_json::to_vec(&json!({"v": 1, "name": "Official", "key": pk, "mods": mods})).unwrap();
        let sig = sign(sk, &text);
        let mut g = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
        g.commit(&[("longshot-repo.json", text.as_slice()), ("longshot-repo.json.sig", sig.as_slice())]);
        g
    };
    w.net.serve_git(url, index(&sk, &pk));
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url, name: "Default", key, former: &[] }]);
    // (there without being added, fetched the first time the sources are listed, its key the built-in one)
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    assert_eq!(
        (list[0]["url"].as_str(), list[0]["key"].as_str(), list[0]["name"].as_str(), list[0]["mods"].as_u64()),
        (Some(url), Some(key), Some("Official"), Some(1))
    );
    // (the game's Mods tab sees its mods too)
    let found = w.op(Caller::Game, Op::Search(SearchArgs::default())).unwrap();
    assert_eq!(found["mods"][0]["id"], "official/timer", "{found}");
    // (another key is never accepted for it, and a repo signed by another key is refused)
    let e = w.op(
        Caller::Cli,
        Op::SourceAdd(SourceAdd { url: url.into(), accept_key: Some(keys(5).1), yes: true, ..SourceAdd::default() }),
    );
    assert_eq!(e.unwrap_err().code, "refused");
    let (sk2, pk2) = keys(6);
    w.net.serve_git(url, index(&sk2, &pk2));
    let list = w.cli(Op::Sources(SourcesArgs { refresh: true }));
    assert!(list[0]["error"].as_str().unwrap().starts_with("key_changed"), "{list}");
    assert_eq!((list[0]["key"].as_str(), list[0]["mods"].as_u64()), (Some(key), Some(1)));
    w.net.serve_git(url, index(&sk, &pk));
    // (installing from it is an install as from any source: nothing granted)
    let r = w.cli(Op::Install(Pick {
        id: "official/timer".into(),
        source: None,
        version: None,
        sha256: None,
        plan: false,
    }));
    assert_eq!(r["version"], "1.0.0");
    let dir = w.b.profile_dir.clone().unwrap();
    assert!(w.profile().entry("official/timer").unwrap().granted().is_empty(), "no permission granted");
    let trust = std::fs::read_to_string(dir.join(crate::profile::TRUST_FILE)).unwrap_or_default();
    assert!(!trust.contains("official/timer"), "nothing accepted for it: {trust}");
    // (removed: it stays removed, through another source's add)
    w.cli(Op::SourceRemove(SourceUrl { url: url.into() }));
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())), json!([]));
    w.serve_repo("https://site.example/longshot-repo.json", 7, &json!([]));
    w.add("https://site.example/longshot-repo.json");
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list.as_array().map(Vec::len), Some(1), "{list}");
    // (added again: its key still the built-in one, never asked for)
    let r = w.add(url);
    assert_eq!((r["added"].as_bool(), r["key"].as_str()), (Some(true), Some(key)));
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list[1]["url"], url, "{list}");
}

/// A default repo's URL before it moved, and after.
const MOVED_FROM: &str = "https://forge.example/official/mods.git";
const MOVED_TO: &str = "https://forge.example/official/index.git";
/// The moved repo's former URLs.
const MOVED: &[&str] = &[MOVED_FROM];

/// A mod a default repo's index lists: id, version, files.
type Listed<'a> = (&'a str, &'a str, &'a [(String, Vec<u8>)]);

/// A default repo's index as a git repository, listing `mods` (`[(id, version, files)]`), signed with `sk`.
fn default_index(sk: &ed25519_dalek::SigningKey, pk: &str, mods: &[Listed<'_>]) -> FakeRepo {
    let mods: Vec<Value> = mods
        .iter()
        .map(|(id, version, files)| {
            json!({"id": id, "releases": [{"version": version, "api": API.0, "api_minor": API.1, "sha256": hash(files), "size": 1,
                "permissions": [], "files": [{"url": format!("https://forge.example/{version}.lsmod")}]}]})
        })
        .collect();
    let text = serde_json::to_vec(&json!({"v": 1, "name": "Official", "key": pk, "mods": mods})).unwrap();
    let sig = sign(sk, &text);
    let mut g = FakeRepo { branch: "main".into(), ..FakeRepo::default() };
    g.commit(&[("longshot-repo.json", text.as_slice()), ("longshot-repo.json.sig", sig.as_slice())]);
    g
}

#[test]
fn a_default_repo_that_moved_is_one_source_at_its_new_url_its_key_and_mods_kept() {
    let w = World::new("defaults-moved");
    let (old, new) = (MOVED_FROM, MOVED_TO);
    let (sk, pk) = keys(4);
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    let one = mod_files("official/timer", "1.0.0", "");
    let two = mod_files("official/timer", "1.1.0", "");
    w.net.serve("https://forge.example/1.0.0.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://forge.example/1.1.0.lsmod", lsmod(&borrowed(&two)));
    w.net.serve_git(old, default_index(&sk, &pk, &[("official/timer", "1.0.0", &one)]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: old, name: "Default", key, former: &[] }]);
    w.cli(Op::Sources(SourcesArgs::default()));
    w.cli(Op::Install(Pick { id: "official/timer".into(), source: None, version: None, sha256: None, plan: false }));
    // (the repo moves: its index at a new URL, the old one remembered as its former)
    w.net.serve_git(new, default_index(&sk, &pk, &[("official/timer", "1.1.0", &two)]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: new, name: "Default", key, former: MOVED }]);
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list.as_array().map(Vec::len), Some(1), "one source, not the old and the new: {list}");
    assert_eq!(
        (list[0]["url"].as_str(), list[0]["key"].as_str(), list[0]["name"].as_str(), list[0]["mods"].as_u64()),
        (Some(new), Some(key), Some("Official"), Some(1)),
        "{list}"
    );
    let defaults = std::fs::read_to_string(w.b.cache.path().join("mods/defaults.json")).unwrap();
    assert!(defaults.contains(new) && defaults.contains(old), "the old one kept for a builder from before: {defaults}");
    // (the mod installed from its old URL is updated from the new one)
    let ups = w.cli(Op::CheckUpdates(SourcesArgs::default()));
    assert_eq!(ups[0]["to"]["version"], "1.1.0", "{ups}");
    w.cli(Op::Update(Pick { id: "official/timer".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(w.pin("official/timer"), Some(Pin::Source { version: "1.1.0".into(), hash: hash(&two) }));
    // (added by its old URL, it is the repo at its new one: no second source)
    let e = w.op(Caller::Cli, Op::SourceAdd(SourceAdd { url: old.into(), yes: true, ..SourceAdd::default() }));
    assert_eq!(e.unwrap_err().code, "failed", "a source already");
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())).as_array().map(Vec::len), Some(1));
}

#[test]
fn a_default_repo_removed_at_its_old_url_stays_removed_once_it_moved() {
    let w = World::new("defaults-moved-removed");
    let (old, new) = (MOVED_FROM, MOVED_TO);
    let (sk, pk) = keys(4);
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    w.net.serve_git(old, default_index(&sk, &pk, &[]));
    w.net.serve_git(new, default_index(&sk, &pk, &[]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: old, name: "Default", key, former: &[] }]);
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())).as_array().map(Vec::len), Some(1));
    w.cli(Op::SourceRemove(SourceUrl { url: old.into() }));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: new, name: "Default", key, former: MOVED }]);
    assert_eq!(w.cli(Op::Sources(SourcesArgs::default())), json!([]));
    w.serve_repo("https://site.example/longshot-repo.json", 7, &json!([]));
    w.add("https://site.example/longshot-repo.json");
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!(list.as_array().map(Vec::len), Some(1), "still removed after a write: {list}");
    let defaults = std::fs::read_to_string(w.b.cache.path().join("mods/defaults.json")).unwrap();
    assert!(defaults.contains(old), "a builder from before the move, run again, keeps it removed: {defaults}");
}

#[test]
fn an_update_first_thing_after_the_move_uses_the_new_address() {
    let w = World::new("defaults-moved-update-first");
    let (old, new) = (MOVED_FROM, MOVED_TO);
    let (sk, pk) = keys(4);
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    let one = mod_files("official/timer", "1.0.0", "");
    let two = mod_files("official/timer", "1.1.0", "");
    w.net.serve("https://forge.example/1.0.0.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://forge.example/1.1.0.lsmod", lsmod(&borrowed(&two)));
    w.net.serve_git(old, default_index(&sk, &pk, &[("official/timer", "1.0.0", &one)]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: old, name: "Default", key, former: &[] }]);
    w.cli(Op::Sources(SourcesArgs::default()));
    w.cli(Op::Install(Pick { id: "official/timer".into(), source: None, version: None, sha256: None, plan: false }));
    w.net.serve_git(new, default_index(&sk, &pk, &[("official/timer", "1.1.0", &two)]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: new, name: "Default", key, former: MOVED }]);
    // (no list first: the update itself reads the moved source at its new address)
    w.cli(Op::Update(Pick { id: "official/timer".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(w.pin("official/timer"), Some(Pin::Source { version: "1.1.0".into(), hash: hash(&two) }));
}

#[test]
fn a_moved_source_keeps_its_last_listing_while_the_new_address_fails() {
    let w = World::new("defaults-moved-offline");
    let (old, new) = (MOVED_FROM, MOVED_TO);
    let (sk, pk) = keys(4);
    let key: &'static str = Box::leak(pk.clone().into_boxed_str());
    let one = mod_files("official/timer", "1.0.0", "");
    w.net.serve_git(old, default_index(&sk, &pk, &[("official/timer", "1.0.0", &one)]));
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: old, name: "Default", key, former: &[] }]);
    w.cli(Op::Sources(SourcesArgs::default()));
    // (moved, and the new address doesn't answer: nothing served there)
    crate::sources::set_test_defaults(vec![crate::repo::DefaultRepo { url: new, name: "Default", key, former: MOVED }]);
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!((list[0]["url"].as_str(), list[0]["mods"].as_u64()), (Some(new), Some(1)), "{list}");
    // (not carried at all, as on a drive without hard links: the listing at its former URL is read)
    let place = crate::sources::Place::new(w.b.cache.path());
    let moved = place.read().unwrap().sources.remove(0);
    // (absent already where hard links aren't, which is the case this covers)
    match std::fs::remove_file(place.dir_of(&moved).join("listing-2.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("{e}"),
        _ => (),
    }
    let list = w.cli(Op::Sources(SourcesArgs::default()));
    assert_eq!((list[0]["url"].as_str(), list[0]["mods"].as_u64()), (Some(new), Some(1)), "{list}");
}

/// The profile's switch of `id`.
fn on(w: &World, id: &str) -> Option<bool> {
    w.profile().entry(id).map(crate::profile::Entry::on)
}

#[test]
fn a_copied_mod_is_written_down_off_switched_by_enable_and_on_once_imported_or_added() {
    let w = World::new("copied");
    let dir = w.b.profile_dir.clone().unwrap();
    std::fs::write(dir.join("profile.json"), "{\"mods_recorded\": 1, \"mods\": []}").unwrap();
    let put = |rel: &str, text: &str| {
        let p = dir.join("mods").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put("grass/romfs/x.bin", "x");
    put("Big Trees/romfs/y.bin", "y");
    put("rocks/exefs/z.pchtxt", "z");
    let record = || crate::record_mods(&dir, &dir.join("cache")).expect("record");
    record();
    for id in ["local/grass", "local/Big Trees", "local/rocks"] {
        assert_eq!(on(&w, id), Some(false), "{id}");
    }
    // (an emulator mod's code is not built in: its switch waits for no acceptance)
    w.cli(Op::Enable(crate::ops::IdArgs { id: "local/rocks".into() }));
    assert_eq!(on(&w, "local/rocks"), Some(true));
    // (imported: asked for, on, though it was written down off)
    let import = |n: &str| {
        let path = dir.join("mods").join(n).to_string_lossy().into_owned();
        w.cli(Op::Import(PathArgs { path, ..PathArgs::default() }))
    };
    import("grass");
    assert_eq!(on(&w, "local/grass"), Some(true));
    assert_eq!(w.pin("local/grass"), Some(Pin::Manual { path: "mods/local~grass".into() }));
    // (one of another name than its id's: a new entry, on)
    import("Big Trees");
    assert_eq!(on(&w, "local/big-trees"), Some(true));
    // (a Longshot mod copied in, then added: on)
    let src = Scratch::new("copied-src");
    src.write("mod.toml", "id = \"me/hand\"\nname = \"Hand\"\nversion = \"1.0.0\"\n");
    put("me~hand/mod.toml", "id = \"me/hand\"\nname = \"Hand\"\nversion = \"1.0.0\"\n");
    record();
    assert_eq!(on(&w, "me/hand"), Some(false));
    let path = src.path().to_string_lossy().into_owned();
    w.cli(Op::AddFile(PathArgs { path, replace: Replace::Only(vec!["me/hand".into()]), ..PathArgs::default() }));
    assert_eq!(on(&w, "me/hand"), Some(true));
}

#[test]
fn importing_a_mod_the_player_switched_off_keeps_it_off() {
    let w = World::new("copied-off");
    let dir = w.b.profile_dir.clone().unwrap();
    std::fs::create_dir_all(dir.join("mods/Old Grass/romfs")).unwrap();
    std::fs::write(dir.join("mods/Old Grass/romfs/x.bin"), "x").unwrap();
    // (a used profile: the mod already there is on)
    std::fs::create_dir_all(dir.join("settings")).unwrap();
    std::fs::write(dir.join("settings/settings.ini"), "vsync=1\n").unwrap();
    // (disable writes it down first, on as it was)
    w.cli(Op::Disable(crate::ops::IdArgs { id: "local/Old Grass".into() }));
    let path = dir.join("mods/Old Grass").to_string_lossy().into_owned();
    w.cli(Op::Import(PathArgs { path, ..PathArgs::default() }));
    assert_eq!(on(&w, "local/old-grass"), Some(false));
}

/// The first writing down of a profile's mods: one written off then is not the player's choice, so installing it is
/// not refused and switches it on.
#[test]
fn a_mod_written_off_the_first_time_is_installed_over_without_replace() {
    let w = World::new("first-off");
    let dir = w.b.profile_dir.clone().unwrap();
    let put = |rel: &str, bytes: &[u8]| {
        let p = dir.join("mods").join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    // (the first time each keeps what it did until then: the emulator mod on, the two manifest mods off)
    put("grass/romfs/x.bin", b"x");
    for (rel, bytes) in mod_files("me/hand", "1.0.0", "") {
        put(&format!("hand/{rel}"), &bytes);
    }
    for (rel, bytes) in mod_files("o/hud", "1.0.0", "") {
        put(&format!("hud/{rel}"), &bytes);
    }
    crate::record_mods(&dir, &dir.join("cache")).expect("record");
    assert_eq!(on(&w, "local/grass"), Some(true));
    for id in ["me/hand", "o/hud"] {
        assert_eq!(on(&w, id), Some(false), "{id}");
    }
    let path = dir.join("mods/grass").to_string_lossy().into_owned();
    w.cli(Op::Import(PathArgs { path, ..PathArgs::default() }));
    assert_eq!(on(&w, "local/grass"), Some(true));

    let src = Scratch::new("first-off-src");
    for (rel, bytes) in mod_files("me/hand", "2.0.0", "") {
        src.write(&rel, bytes);
    }
    let path = src.path().to_string_lossy().into_owned();
    let r = w.cli(Op::AddFile(PathArgs { path, ..PathArgs::default() }));
    assert_eq!(r["replaced"], false);
    assert_eq!(on(&w, "me/hand"), Some(true));

    w.serve_git_mod("https://forge.example/o/hud", "o/hud", &["1.0.0"]);
    w.add("https://forge.example/o/hud");
    w.cli(Op::Install(Pick { id: "o/hud".into(), source: None, version: None, sha256: None, plan: false }));
    assert_eq!(on(&w, "o/hud"), Some(true));
    assert!(matches!(w.pin("o/hud"), Some(Pin::Source { .. })));
}

/// A path given to an op, as the command line gives it.
fn arg(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

/// F1: a mod added again, with --replace, from its own folder in the profile is read whole before that folder is
/// replaced: before, the folder was removed first and its files with it.
#[test]
fn a_mod_added_again_from_its_own_folder_keeps_its_files() {
    let w = World::new("readd-own");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("readd-own-src");
    for (rel, bytes) in mod_files("me/own", "0.1.0", "") {
        src.write(&format!("own/{rel}"), bytes);
    }
    w.cli(Op::AddFile(PathArgs { path: arg(&src.path().join("own")), ..PathArgs::default() }));
    let own = dir.join("mods/me~own");
    assert!(own.join("mod.toml").is_file());
    let r = w.cli(Op::AddFile(PathArgs {
        path: arg(&own),
        replace: Replace::Only(vec!["me/own".into()]),
        ..PathArgs::default()
    }));
    assert_eq!(r["sha256"], hash(&mod_files("me/own", "0.1.0", "")));
    assert!(own.join("mod.toml").is_file() && own.join("README.md").is_file(), "its files are still there");
    assert_eq!(w.pin("me/own"), Some(Pin::Manual { path: "mods/me~own".into() }));
    let left: Vec<_> = std::fs::read_dir(dir.join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "no folder left beside it: {left:?}");
}

/// F3: a package the game's own reader refuses (more entries than its limit) is never kept as a package in the profile,
/// where the game and the store reopen it with their limits: it is added as a folder.
#[test]
fn a_package_past_the_game_s_limits_is_added_as_a_folder() {
    let w = World::new("add-wide");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("add-wide-src");
    let files = mod_files("me/wide", "1.0.0", "");
    // (folders' entries: counted by the reader's limit, nothing to unpack)
    let folders: Vec<String> = (0..=content::archive::MAX_ENTRIES).map(|i| format!("data/{i}/")).collect();
    let mut entries = borrowed(&files);
    entries.extend(folders.iter().map(|f| (f.as_str(), &b""[..])));
    let f = src.write("wide.lsmod", lsmod(&entries));
    assert!(content::archive::Archive::open(&f, None).is_err(), "past the game's limits");
    let r = w.cli(Op::AddFile(PathArgs { path: arg(&f), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&files));
    assert_eq!(w.pin("me/wide"), Some(Pin::Manual { path: "mods/me~wide".into() }));
    assert!(dir.join("mods/me~wide/mod.toml").is_file());
    assert!(!dir.join("mods/me~wide.lsmod").exists());
    // (one within them stays a package)
    let small = mod_files("me/small", "1.0.0", "");
    let f = src.write("small.lsmod", lsmod(&borrowed(&small)));
    w.cli(Op::AddFile(PathArgs { path: arg(&f), ..PathArgs::default() }));
    assert_eq!(w.pin("me/small"), Some(Pin::Manual { path: "mods/me~small.lsmod".into() }));
}

/// F6: what is kept is the package that was read and checked, even when the file given changes meanwhile (a download or
/// a build writing it again): the add reads a copy of its own.
#[test]
fn the_package_kept_is_the_one_that_was_read() {
    let w = World::new("add-staged");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("add-staged-src");
    let one = mod_files("me/staged", "1.0.0", "first");
    let first = lsmod(&borrowed(&one));
    let f = src.write("staged.lsmod", &first);
    let other = lsmod(&borrowed(&mod_files("me/staged", "2.0.0", "second, written over it")));
    let written = std::cell::Cell::new(false);
    // (the file written again as the add reads it: at the op's first look at its cancel flag)
    let r = w
        .op_watched(Op::AddFile(PathArgs { path: arg(&f), ..PathArgs::default() }), &|| {
            if !written.replace(true) {
                std::fs::write(&f, &other).unwrap();
            }
            false
        })
        .unwrap_or_else(|e| panic!("{}: {}", e.code, e.text));
    assert!(written.get());
    assert_eq!(r["sha256"], hash(&one));
    assert_eq!(std::fs::read(dir.join("mods/me~staged.lsmod")).unwrap(), first, "the bytes read, not the new ones");
}

/// F4: a zip of a mod's folder with other entries beside it that never ship (a Mac's `__MACOSX/` of `._` files) is
/// still that folder's mod: the top folder is chosen by the names that ship.
#[test]
fn a_wrapped_mod_with_mac_metadata_beside_it_is_found() {
    let src = Scratch::new("wrapped-macos");
    let files = mod_files("me/wrapped", "1.0.0", "");
    let mut entries: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (format!("MyMod/{p}"), b.clone())).collect();
    entries.push(("__MACOSX/MyMod/._mod.toml".into(), b"mac".to_vec()));
    entries.push(("__MACOSX/._MyMod".into(), b"mac".to_vec()));
    let f = src.write("wrapped.zip", lsmod(&borrowed(&entries)));
    let m = crate::sources::read_package_file(
        &f,
        &src.path().join("scratch"),
        &content::archive::Limits::default(),
        None,
        &|| false,
    )
    .unwrap_or_else(|e| panic!("{}: {}", e.code, e.text));
    assert_eq!(m.id, "me/wrapped");
    assert_eq!(m.sha256, hash(&files));
}

/// F5: a package's files keep the names its archive gives them, each unpacked into a file named by its place in the
/// archive: a folder on a disk that ignores case would have given `assets/a` and `Assets/b` one spelling and so
/// another content hash.
#[test]
fn a_package_s_files_keep_the_archive_s_names() {
    let src = Scratch::new("package-names");
    let mut files = mod_files("me/names", "1.0.0", "");
    files.push(("assets/a.txt".into(), b"a".to_vec()));
    files.push(("Assets/b.txt".into(), b"b".to_vec()));
    let f = src.write("names.lsmod", lsmod(&borrowed(&files)));
    let m = crate::sources::read_package_file(
        &f,
        &src.path().join("scratch"),
        &content::archive::Limits::default(),
        None,
        &|| false,
    )
    .unwrap_or_else(|e| panic!("{}: {}", e.code, e.text));
    let mut names: Vec<&str> = m.files.iter().map(|(r, _)| r.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Assets/b.txt", "README.md", "assets/a.txt", "mod.toml"]);
    assert_eq!(m.sha256, hash(&files));
    for (rel, data) in &m.files {
        let mod_store::Data::File(p) = data else { panic!("{rel}: in memory") };
        assert_eq!(p.parent(), Some(src.path().join("scratch").as_path()), "{rel}: {}", p.display());
        assert!(p.file_name().unwrap().to_string_lossy().ends_with(".file"), "{rel}: named by its place");
    }
}

/// F10: a package's unpacking and hashing look at the cancel flag, and a source cancelled while it was read is not
/// added: before, a cancel after the download was seen only once the source was saved.
#[test]
fn a_cancel_while_a_package_is_unpacked_adds_nothing() {
    let src = Scratch::new("package-cancel");
    let f = src.write("c.lsmod", lsmod(&borrowed(&mod_files("me/c", "1.0.0", ""))));
    let limits = content::archive::Limits::default();
    let e = crate::sources::read_package_file(&f, &src.path().join("s"), &limits, None, &|| true).unwrap_err();
    assert_eq!(e.code, "cancelled");
    let w = World::new("source-cancel");
    let url = "https://site.example/c-1.0.0.lsmod";
    w.net.serve(url, std::fs::read(&f).unwrap());
    // (cancelled once the first of the package's files is unpacked, the download done)
    let unpacked = || {
        w.scratch_dirs()
            .iter()
            .any(|d| walk(d).iter().any(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(".file"))))
    };
    let e = w.op_watched(Op::SourceAdd(SourceAdd { url: url.into(), yes: true, ..SourceAdd::default() }), &unpacked);
    assert_eq!(e.unwrap_err().code, "cancelled");
    let sources = w.cli(Op::Sources(SourcesArgs::default()));
    assert!(!sources.to_string().contains(url), "not added: {sources}");
}

/// Every file under `d`.
fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

/// F7: a mirror whose package has another content hash leaves nothing in the scratch folder while the next mirror is
/// tried: each try's room is the next one's.
#[test]
fn a_mirror_with_other_files_takes_no_room_from_the_next() {
    let w = World::new("mirror-room");
    let good = mod_files("o/m", "1.0.0", "");
    let other = mod_files("o/m", "1.0.0", "someone else's");
    w.net.serve("https://bad.example/m.lsmod", lsmod(&borrowed(&other)));
    w.net.serve("https://good.example/m.lsmod", lsmod(&borrowed(&good)));
    let mods = json!([{"id": "o/m", "releases": [{"version": "1.0.0", "api": API.0, "api_minor": API.1, "sha256": hash(&good), "size": 1,
        "files": [{"url": "https://bad.example/m.lsmod"}, {"url": "https://good.example/m.lsmod"}]}]}]);
    w.serve_repo("https://site.example/longshot-repo.json", 1, &mods);
    w.add("https://site.example/longshot-repo.json");
    // (looked at as the second mirror's package is unpacked: the first's folder must be gone)
    let both = std::cell::Cell::new(false);
    let seen = std::cell::Cell::new(false);
    let r = w.op_watched(
        Op::Install(Pick { id: "o/m".into(), source: None, version: None, sha256: None, plan: false }),
        &|| {
            for d in w.scratch_dirs() {
                if d.join("file1").exists() {
                    seen.set(true);
                    if d.join("file0").exists() {
                        both.set(true);
                    }
                }
            }
            false
        },
    );
    assert_eq!(r.unwrap_or_else(|e| panic!("{}: {}", e.code, e.text))["version"], "1.0.0");
    assert!(seen.get(), "the second mirror was tried");
    assert!(!both.get(), "the first mirror's files were still in the scratch folder");
}

/// F11: an `.lsmod` source and its install fetch the package with the download (to the disk, up to 8 GiB), never with
/// the small-file fetch held in memory under the old 512 MiB.
#[test]
fn an_lsmod_source_and_its_install_download_up_to_8_gib() {
    let w = World::new("lsmod-cap");
    let url = "https://site.example/big-1.0.0.lsmod";
    let files = mod_files("o/big", "1.0.0", "");
    w.net.serve(url, lsmod(&borrowed(&files)));
    w.add(url);
    w.cli(Op::Install(Pick { id: "o/big".into(), source: None, version: None, sha256: None, plan: false }));
    let downloads = w.net.downloads.lock().unwrap().clone();
    let fetched = w.net.log.lock().unwrap().iter().filter(|l| *l == url).count();
    assert!(downloads.len() >= 2, "the source and the install: {downloads:?}");
    assert!(downloads.iter().all(|(u, cap)| u == url && *cap == crate::download::DOWNLOAD_MAX), "{downloads:?}");
    assert_eq!(fetched, downloads.len(), "every fetch of it a download");
}

/// F1 (round 2): when the new folder can't be put in place, the mod that was there is put back: it is moved aside,
/// never removed, until the new one is in.
#[test]
fn a_failed_swap_puts_the_old_mod_back() {
    let tmp = Scratch::new("swap-fails");
    let to = tmp.write("mods/me~own/mod.toml", "old");
    let to = to.parent().unwrap().to_path_buf();
    let new = tmp.write("new/mod.toml", "new");
    let new = new.parent().unwrap().to_path_buf();
    let calls = std::cell::Cell::new(0);
    let e = super::swap_in(&new, &to, &|a, b| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 { Err(std::io::Error::other("injected")) } else { std::fs::rename(a, b) }
    })
    .unwrap_err();
    assert!(e.text.contains("injected"), "{}", e.text);
    assert_eq!(std::fs::read_to_string(to.join("mod.toml")).unwrap(), "old", "the old mod is back");
    let left: Vec<_> = std::fs::read_dir(tmp.path().join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "nothing left aside: {left:?}");
    // (and when it goes through, the old one goes)
    super::swap_in(&new, &to, &|a, b| std::fs::rename(a, b)).unwrap();
    assert_eq!(std::fs::read_to_string(to.join("mod.toml")).unwrap(), "new");
    let left: Vec<_> = std::fs::read_dir(tmp.path().join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

/// F3 (round 2): a folder `mod add` writes is read back as the profile reads it before it takes the mod's place: one
/// the profile would read as other files (here a test file, which a mod never ships) is refused, and the mod that was
/// there stays.
#[test]
fn a_folder_the_profile_reads_otherwise_is_refused_and_the_old_mod_stays() {
    let tmp = Scratch::new("folder-reread");
    let to = tmp.write("mods/me~own/mod.toml", "old");
    let to = to.parent().unwrap().to_path_buf();
    let files: Vec<(String, Vec<u8>)> =
        vec![("mod.toml".into(), b"id = \"me/own\"\n".to_vec()), ("test/a.test.ts".into(), b"x".to_vec())];
    let data: Vec<(String, mod_store::Data)> =
        files.iter().map(|(p, b)| (p.clone(), mod_store::Data::Bytes(b.clone()))).collect();
    let e = super::write_files(&data, &to, &hash(&files)).unwrap_err();
    assert!(e.text.contains("reads as other files"), "{}", e.text);
    assert_eq!(std::fs::read_to_string(to.join("mod.toml")).unwrap(), "old");
    let left: Vec<_> = std::fs::read_dir(tmp.path().join("mods")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
    // (the same files without it: written, and the profile's reader gives the hash)
    let ok = &data[..1];
    super::write_files(ok, &to, &hash(&files[..1])).unwrap();
    assert_eq!(std::fs::read_to_string(to.join("mod.toml")).unwrap(), "id = \"me/own\"\n");
}

/// F16: a package the profile's reader would read as other files than the mod (its files in a top folder, or with
/// files a mod never ships) is added as the mod's folder, never kept as a package whose hash would not be the mod's.
#[test]
fn a_package_the_profile_reads_otherwise_is_added_as_a_folder() {
    let w = World::new("add-otherwise");
    let dir = w.b.profile_dir.clone().unwrap();
    let src = Scratch::new("add-otherwise-src");
    // (a top folder)
    let files = mod_files("me/wrapped", "1.0.0", "");
    let inner: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (format!("MyMod/{p}"), b.clone())).collect();
    let f = src.write("wrapped.lsmod", lsmod(&borrowed(&inner)));
    let r = w.cli(Op::AddFile(PathArgs { path: arg(&f), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&files));
    assert_eq!(w.pin("me/wrapped"), Some(Pin::Manual { path: "mods/me~wrapped".into() }));
    assert!(dir.join("mods/me~wrapped/mod.toml").is_file() && !dir.join("mods/me~wrapped.lsmod").exists());
    // (files a mod never ships beside its own)
    let files = mod_files("me/extra", "1.0.0", "");
    let mut with: Vec<(String, Vec<u8>)> = files.clone();
    with.push(("test/a.test.ts".into(), b"test".to_vec()));
    with.push((".gitignore".into(), b"x".to_vec()));
    let f = src.write("extra.lsmod", lsmod(&borrowed(&with)));
    let r = w.cli(Op::AddFile(PathArgs { path: arg(&f), ..PathArgs::default() }));
    assert_eq!(r["sha256"], hash(&files));
    assert_eq!(w.pin("me/extra"), Some(Pin::Manual { path: "mods/me~extra".into() }));
    assert!(!dir.join("mods/me~extra/test").exists(), "what never ships is not written");
}

#[test]
fn pack_plan_and_install_can_use_a_pin_published_since_the_last_fetch() {
    let mut w = World::new("pack-fresh-pin");
    let index = "https://site.example/longshot-repo.json";
    let url = "https://site.example/hud.lsmod";
    let key = w.serve_repo(index, 1, &json!([]));
    w.add(index);
    let files = mod_files("o/hud", "1.0.0", "");
    let content = hash(&files);
    w.net.serve(url, lsmod(&borrowed(&files)));
    w.serve_repo(index, 1, &json!([{"id":"o/hud","releases":[release("1.0.0",&content,url)]}]));
    let text = format!(
        r#"v=1
id="o/practice"
name="Practice"
version="1.0.0"
summary=""
description=""
longshot=">= 1.0.0"
[[mods]]
id="o/hud"
version="1.0.0"
sha256="{content}"
repo="{index}"
key="{key}"
"#
    );
    let file = w._profiles.write("pack.lsmodpack", lsmod(&[("modpack.toml", text.as_bytes())]));
    w.b.output = crate::OutputMode::Json;
    crate::net::with_test(w.net.clone(), || {
        for op in ["plan", "install"] {
            let (r, text) = w.b.run(&["modpack", op, file.to_str().unwrap()]);
            assert!(r.is_ok(), "{text}");
            let doc: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(doc["result"]["missing"], json!([]));
            assert_eq!(w.store().open("o/hud", "1.0.0").is_ok(), op == "install");
        }
        // Another pack must not replace the installed version's record behind the first pack.
        let altered = mod_files("o/hud", "1.0.0", "changed");
        let other = hash(&altered);
        w.net.serve(url, lsmod(&borrowed(&altered)));
        w.serve_repo(index, 1, &json!([{"id":"o/hud","releases":[release("1.0.0",&other,url)]}]));
        let replacement = text.replace(&content, &other);
        let file = w._profiles.write("different.lsmodpack", lsmod(&[("modpack.toml", replacement.as_bytes())]));
        let (r, text) = w.b.run(&["modpack", "install", file.to_str().unwrap(), "--copy"]);
        assert!(r.is_err() && text.contains("different hash"), "{text}");
        assert!(matches!(w.store().check_pin("o/hud", "1.0.0", &content).unwrap(), mod_store::PinState::Ready(_)));
    });
}

#[test]
fn signed_pack_preview_shows_a_withdrawn_release_without_installing_it() {
    let mut w = World::new("pack-withdrawn");
    let index = "https://site.example/longshot-repo.json";
    let url = "https://site.example/practice.lsmodpack";
    let key = w.serve_repo(index, 3, &json!([]));
    w.add(index);
    let manifest =
        b"v=1\nid='o/practice'\nname='Practice'\nversion='1.0.0'\nsummary=''\ndescription=''\nlongshot='>= 1.0.0'\n";
    let files = [("modpack.toml", manifest.as_slice())];
    w.net.serve(url, lsmod(&files));
    let release = json!({"version":"1.0.0","sha256":crate::hash::of_files(files),"size":manifest.len(),
        "mods":[], "longshot":">= 1.0.0", "withdrawn":true,"files":[{"url":url}]});
    let bytes = serde_json::to_vec(&json!({"v":1,"name":"Example","key":key,"packs":[{
        "id":"o/practice","name":"Practice","summary":"","description":"","releases":[release]
    }]}))
    .unwrap();
    w.net.serve("https://site.example/longshot-packs.json.sig", sign(&keys(3).0, &bytes));
    w.net.serve("https://site.example/longshot-packs.json", bytes);
    w.b.output = crate::OutputMode::Json;
    crate::net::with_test(w.net.clone(), || {
        let (r, text) = w.b.run(&["modpack", "plan", "o/practice@1.0.0", "--source", index]);
        assert!(r.is_ok(), "{text}");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["result"]["withdrawn"], true);
        assert!(w.b.run(&["modpack", "plan", "o/practice", "--source", index]).0.is_err());
        assert!(!w.b.profile_dir.as_ref().unwrap().join("modpacks").exists());
    });
}

/// A source marked fetched whose listing is not there (a cache from before this builder's format, or one removed)
/// is fetched again by the next command that reads the sources.
#[test]
fn a_source_without_its_listing_is_fetched_again() {
    let w = World::new("refetch-listing");
    let one = mod_files("a/hud", "1.0.0", "");
    w.net.serve("https://cdn.example/1.lsmod", lsmod(&borrowed(&one)));
    let url = "https://site.example/longshot-repo.json";
    let mods = json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod")]}]);
    w.serve_repo(url, 1, &mods);
    w.add(url);
    let place = crate::sources::Place::new(w.b.cache.path());
    let s = place.read().unwrap().sources.into_iter().find(|s| s.url == url).unwrap();
    assert!(s.fetched.is_some());
    std::fs::remove_file(place.dir_of(&s).join("listing-2.json")).unwrap();
    let found = w.cli(Op::Search(SearchArgs::default()));
    assert_eq!(found["mods"][0]["id"], "a/hud", "{found}");
    assert!(place.has_listing(&s));
}

/// A source whose listing can't be written (a folder in its way) keeps that as its error, and a search goes on with
/// the other sources; one with a saved error from before and no listing is fetched once more.
#[test]
fn a_listing_that_cant_be_written_is_its_sources_error_and_search_goes_on() {
    let w = World::new("blocked-listing");
    let (one, two) = (mod_files("a/hud", "1.0.0", ""), mod_files("b/map", "1.0.0", ""));
    w.net.serve("https://cdn.example/1.lsmod", lsmod(&borrowed(&one)));
    w.net.serve("https://cdn.example/2.lsmod", lsmod(&borrowed(&two)));
    let (good, bad) = ("https://good.example/longshot-repo.json", "https://bad.example/longshot-repo.json");
    w.serve_repo(
        good,
        1,
        &json!([{"id": "a/hud", "releases": [release("1.0.0", &hash(&one), "https://cdn.example/1.lsmod")]}]),
    );
    w.serve_repo(
        bad,
        2,
        &json!([{"id": "b/map", "releases": [release("1.0.0", &hash(&two), "https://cdn.example/2.lsmod")]}]),
    );
    w.add(good);
    w.add(bad);
    let place = crate::sources::Place::new(w.b.cache.path());
    let mut list = place.read().unwrap();
    let at = |url: &str| place.dir_of(list.sources.iter().find(|s| s.url == url).unwrap());
    let (good_dir, bad_dir) = (at(good), at(bad));
    // (the bad source: its listing gone, a folder in its way, and an error saved from before)
    std::fs::remove_file(bad_dir.join("listing-2.json")).unwrap();
    std::fs::create_dir(bad_dir.join("listing-2.json")).unwrap();
    list.sources.iter_mut().find(|s| s.url == bad).unwrap().error = Some("failed: from before".into());
    place.write(&list).unwrap();
    let found = w.cli(Op::Search(SearchArgs { source: Some(good.into()), ..SearchArgs::default() }));
    assert_eq!(found["mods"][0]["id"], "a/hud", "{found}");
    let bad_now = place.read().unwrap().sources.into_iter().find(|s| s.url == bad).unwrap();
    assert!(bad_now.error.is_some_and(|e| e.contains("listing-2.json")), "tried again, its failure kept");
    assert!(good_dir.join("listing-2.json").is_file());
}
