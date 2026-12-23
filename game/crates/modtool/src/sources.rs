//! Mod sources: the URLs the player added, what each is (a repo of many mods or a single mod), and what each offers.
//!
//! A source is one of:
//!
//! - **a git URL** (`https://…/x.git`, a forge's repository page, `git@host:path`, `ssh://…`), fetched shallow: with
//!   `longshot-repo.json` (and its `.sig`) at its root it is a repo; with `mod.toml` at its root, or at the folder
//!   `path` names (`--path`, or `?path=sub/dir` in the URL), a single mod;
//! - **an HTTPS URL to a `longshot-repo.json`** (a static site): a repo, its signature at the same URL + `.sig`;
//! - **an HTTPS URL to an `.lsmod`**: a single mod with one release, a new release when the URL's content changes.
//!
//! A single git mod's releases are its tags, each the version its `mod.toml` has at that commit (the newest
//! [`TAGS_MAX`] tags); a tag named as a version (`v1.2.0`, `1.2.0`) is one only when its `mod.toml` says that version. With "follow the branch" the
//! default branch's newest commit is offered too, as a pre-release. A single mod's releases carry the content hash
//! of their files, computed here, so what is installed later is checked against what was listed; it has no
//! signature ("not from a repo").
//!
//! Where it is kept, per PC beside the store (as the launcher kept its repos per launcher, not per profile), all
//! under the builder's cache folder:
//!
//! - `<cache>/mods/sources.json`: `{"v": 1, "sources": [Source...]}` in the player's order;
//! - `<cache>/mods/sources/<16 hex of the source's SHA-256>/listing-2.json`: what the source offered at its last
//!   fetch (its mods as a repo index lists them, [`Listing`]); a single git mod's releases by commit are kept there
//!   too, so a refresh fetches only new tags. A source without one (its cache from before releases said what they
//!   need, `listing.json`, is not read) is fetched again. Beside it, while a new one is published,
//!   `listing-2.<16 hex>.json` ([`Place::publish`]).
//!
//! - `<cache>/mods/defaults.json`: `{"v": 1, "added": [URL...]}`, the default repos ([`repo::DEFAULT_REPOS`]) added
//!   already.
//!
//! - `<cache>/mods/sources.lock`: the lock [`Place::lock`] holds while a program reads and changes `sources.json` or a
//!   listing, so a change from another command (or the running game's) is never written over. Its text is the last
//!   refresh's number ([`SourcesLock::number`]), which orders two refreshes of a source.
//!
//! A default repo is added once, at the end of the list, the first time the sources are read without it and it was
//! never added before: its key is the built-in one (never asked for), and its listing is fetched the first time the
//! sources or their mods are listed. The player may remove it like any source; `defaults.json` remembers it was
//! added, so it does not come back, and `source add` with its URL adds it again (still with its built-in key). Only
//! its key is special: what it offers is installed through the same review and permissions as any source's.
//!
//! A default repo that moved keeps its former URLs ([`repo::DefaultRepo::former`]): a source at one of them is the
//! repo, moved to its URL when the sources are read (its key, name and place in the order kept, fetched again there),
//! and `defaults.json` naming one names the repo, so a removed one stays removed. A mod installed from it is found at
//! the URL it has now.
//!
//! Two sources may offer the same mod id: the player's source order decides which one is used, and the clash is shown
//! ([`Offered::clash`]); releases of two sources are never mixed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use mod_store::Data;

use crate::download::DOWNLOAD_MAX;
use crate::net::{Net, NetError, Watch};
use crate::ops::OpError;
use crate::repo::{self, FileRef, GitPin, Release, RepoMod};

// What a mod may weigh. Nothing of a mod's files is held in memory (but its `mod.toml`): a download is written to a
// file of the cache as it arrives, a package unpacked from that file into a scratch folder, and the files put in the
// store or the profile from there. A download, and a fetched mod's files together (a package's, a git checkout's), are
// at most `download::DOWNLOAD_MAX` (8 GiB). A mod from the player's own disk (`mod add`'s package or folder, and
// `mod import`'s emulator-layout folder or `.zip`; a 7z or RAR is extracted first) has no byte limit: only its disk's
// room, found first (`import::Converted::write`). Everywhere each file is at most `mod_store::FILE_MAX`, an archive
// keeps its reader's checks (each entry's ratio, its declared size against what it unpacks to, its path), and a mod's
// files are counted by [`crate::files::FILES_MAX`], its `mod.toml` among them.
/// The most tags of a single git mod read as releases (the newest).
pub const TAGS_MAX: usize = 32;
/// The most sources a player may add.
pub const SOURCES_MAX: usize = 200;
/// The lock's file beside `sources.json`: a change to the sources or a listing holds it while it reads and writes.
pub const LOCK: &str = "sources.lock";
/// How long a change waits for another to finish writing before it is refused as busy.
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// What a source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A repo: an index of many mods, signed.
    Repo,
    /// A single mod.
    Mod,
}

impl Kind {
    /// Its name as `sources` gives it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Mod => "mod",
        }
    }
}

/// One source the player added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Its URL, as added (without `?path=`).
    pub url: String,
    /// A single git mod's folder in the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// What it is.
    pub kind: Kind,
    /// Its name: the repo's, or the mod's.
    pub name: String,
    /// A repo's accepted key (base64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// A single git mod: its default branch's newest commit offered as a pre-release.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_branch: bool,
    /// The last good fetch's time (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched: Option<String>,
    /// Why the last fetch failed, when it did (the listing before it is still used).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The default repos: [`repo::DEFAULT_REPOS`] (in this crate's tests, the test's own, set with `set_test_defaults`:
/// none unless it does).
#[must_use]
pub fn defaults() -> Vec<repo::DefaultRepo> {
    #[cfg(test)]
    return TEST_DEFAULTS.with(|d| d.borrow().clone());
    #[cfg(not(test))]
    repo::DEFAULT_REPOS.to_vec()
}

#[cfg(test)]
thread_local! {
    static TEST_DEFAULTS: std::cell::RefCell<Vec<repo::DefaultRepo>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// This test thread's default repos.
#[cfg(test)]
pub(crate) fn set_test_defaults(d: Vec<repo::DefaultRepo>) {
    TEST_DEFAULTS.with(|t| *t.borrow_mut() = d);
}

/// The default repo a source's URL names: its URL now, or one it had before.
fn default_of(url: &str, path: Option<&str>) -> Option<repo::DefaultRepo> {
    defaults().into_iter().find(|d| path.is_none() && (d.url == url || d.former.contains(&url)))
}

/// The key built in for a source: a default repo's (at its URL now or a former one).
#[must_use]
pub fn built_in_key(url: &str, path: Option<&str>) -> Option<String> {
    default_of(url, path).map(|d| d.key.to_owned())
}

/// A source's URL now: a default repo's former URL moved to the one it has now, any other URL as it is.
#[must_use]
pub fn moved(url: &str, path: Option<&str>) -> String {
    default_of(url, path).map_or_else(|| url.to_owned(), |d| d.url.to_owned())
}

/// `defaults.json`: the default repos added already (a removed one stays removed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultsFile {
    v: u32,
    added: Vec<String>,
}

/// `sources.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourcesFile {
    /// The format: 1.
    pub v: u32,
    /// The sources in the player's order.
    pub sources: Vec<Source>,
}

/// The listing's file ([`Listing`]).
const LISTING: &str = "listing-2.json";
/// What the name of a listing not published yet starts and ends with ([`Place::staged`]).
const STAGED: &str = "listing-2.";
const JSON: &str = ".json";

/// What a source offered at its last fetch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// Its mods, as a repo index lists them.
    pub mods: Vec<RepoMod>,
    /// A single git mod's releases by commit (what a refresh needs not fetch again).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commits: BTreeMap<String, Release>,
    /// An `.lsmod` source's content hash at its last fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// The number of the refresh or add that fetched it ([`SourcesLock::number`]): of two, the greater started later.
    /// 0 in a listing by a builder that gives none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refresh: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // (serde's signature)
fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Where a source's bytes come from, by its URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A git repository (and a single mod's folder in it).
    Git {
        /// The repository's URL.
        url: String,
        /// The mod's folder.
        path: Option<String>,
    },
    /// A `longshot-repo.json` over HTTPS.
    RepoFile(String),
    /// An `.lsmod` over HTTPS.
    Package(String),
}

/// What a URL (and a path given beside it) is, or why it is refused.
pub fn origin(url: &str, path: Option<&str>) -> Result<Origin, OpError> {
    let url = url.trim();
    let (bare, query) = url.split_once('?').map_or((url, None), |(b, q)| (b, Some(q)));
    let from_query = query.and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("path="))).map(str::to_owned);
    if let (Some(a), Some(b)) = (path, from_query.as_deref())
        && a.trim_matches('/') != b.trim_matches('/')
    {
        return Err(OpError::new("bad_args", "two different paths: the URL's ?path= and --path"));
    }
    let path = path.map(str::to_owned).or(from_query).map(|p| p.trim_matches('/').to_owned()).filter(|p| !p.is_empty());
    if let Some(p) = &path
        && !repo::sub_path_ok(p)
    {
        return Err(OpError::new("bad_args", format!("{p}: not a folder inside the repository")));
    }
    let lower = bare.to_ascii_lowercase();
    if crate::net::https_ok(url) && path.is_none() {
        if lower.ends_with(&format!("/{}", repo::INDEX)) {
            return Ok(Origin::RepoFile(url.to_owned()));
        }
        if lower.ends_with(".lsmod") {
            return Ok(Origin::Package(url.to_owned()));
        }
    }
    if crate::net::git_url_ok(bare) {
        return Ok(Origin::Git { url: bare.trim_end_matches('/').to_owned(), path });
    }
    Err(OpError::refused(format!(
        "{url}: not a source (a git URL, or an https:// URL to a {} or an .lsmod)",
        repo::INDEX
    )))
}

/// What a fetch found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What the source is.
    pub kind: Kind,
    /// Its name.
    pub name: String,
    /// A repo's key (base64), as its index names it.
    pub key: Option<String>,
    /// What it offers.
    pub listing: Listing,
}

/// A fetch's tools: the network, a scratch folder (emptied after), the caller's watch.
pub struct Fetcher<'a> {
    /// The network.
    pub net: &'a dyn Net,
    /// A folder the fetch may fill (git checkouts); removed after.
    pub scratch: PathBuf,
    /// The cancel flag and the progress.
    pub watch: &'a Watch<'a>,
}

/// A network error as an op's.
pub fn net_error(e: NetError) -> OpError {
    match e {
        NetError::Cancelled => OpError::new("cancelled", "cancelled"),
        NetError::Refused(_) => OpError::refused(e.to_string()),
        NetError::NoSpace(..) => OpError::new("no_space", e.to_string()),
        NetError::TooBig(..) | NetError::Failed(_) => OpError::new("network", e.to_string()),
    }
}

/// A repo index error as an op's.
fn repo_error(e: repo::RepoError) -> OpError {
    match e {
        repo::RepoError::Bad(_) => OpError::new("failed", e.to_string()),
        repo::RepoError::Signature(_) => OpError::new("signature", e.to_string()),
        repo::RepoError::KeyChanged { .. } => OpError::new("key_changed", e.to_string()),
    }
}

impl Fetcher<'_> {
    fn check(&self) -> Result<(), OpError> {
        if (self.watch.cancelled)() { Err(OpError::new("cancelled", "cancelled")) } else { Ok(()) }
    }

    fn sub(&self, name: &str) -> Result<PathBuf, OpError> {
        let dir = self.scratch.join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| OpError::new("failed", format!("{}: {e}", dir.display())))?;
        Ok(dir)
    }

    /// The source fetched: what it is and what it offers. `key`: the repo key accepted (`None` when adding: the
    /// index's own key, shown for the player to accept). `before`: the last listing (a single git mod's releases by
    /// commit are reused).
    pub fn fetch(
        &self,
        origin: &Origin,
        key: Option<&str>,
        follow_branch: bool,
        before: Option<&Listing>,
    ) -> Result<Found, OpError> {
        let found = match origin {
            Origin::RepoFile(url) => {
                let bytes = self.net.get(url, repo::INDEX_MAX, self.watch).map_err(net_error)?;
                let sig = self.net.get(&format!("{url}.sig"), repo::SIG_MAX, self.watch).map_err(net_error)?;
                repo_found(&bytes, &sig, key)
            }
            Origin::Package(url) => self.fetch_package(url),
            Origin::Git { url, path } => self.fetch_git(url, path.as_deref(), key, follow_branch, before),
        };
        let _ = std::fs::remove_dir_all(&self.scratch);
        found
    }

    /// An `.lsmod` source fetched: its package downloaded into the scratch folder and read there. (A function of its
    /// own, so a failure on the way returns to [`Self::fetch`], which empties the scratch folder whatever happened.)
    fn fetch_package(&self, url: &str) -> Result<Found, OpError> {
        let dir = self.sub("package")?;
        let got = self.net.download(url, DOWNLOAD_MAX, &dir, self.watch).map_err(net_error)?;
        let m = read_package_file(&got.path, &dir, &download_limits(), Some(DOWNLOAD_MAX), self.watch.cancelled)?;
        let release = Release { files: vec![FileRef { url: url.to_owned() }], ..m.release(got.size) };
        let listing = Listing { content: Some(release.sha256.clone()), ..Listing::default() };
        Ok(Found {
            kind: Kind::Mod,
            name: m.name.clone(),
            key: None,
            listing: Listing { mods: vec![m.offer(vec![release])], ..listing },
        })
    }

    fn fetch_git(
        &self,
        url: &str,
        path: Option<&str>,
        key: Option<&str>,
        follow_branch: bool,
        before: Option<&Listing>,
    ) -> Result<Found, OpError> {
        let remote = self.net.git_remote(url).map_err(net_error)?;
        self.check()?;
        let head_dir = self.sub("head")?;
        let head = self.net.git_fetch(url, &remote.head, &head_dir, self.watch).map_err(net_error)?;
        if path.is_none() && head_dir.join(repo::INDEX).is_file() {
            let bytes = read_capped(&head_dir.join(repo::INDEX), repo::INDEX_MAX)?;
            let sig = read_capped(&head_dir.join(repo::SIG), repo::SIG_MAX)
                .map_err(|_| OpError::new("signature", format!("{url}: {} without {}", repo::INDEX, repo::SIG)))?;
            return repo_found(&bytes, &sig, key);
        }
        let at = |dir: &Path| path.map_or_else(|| dir.to_path_buf(), |p| dir.join(p));
        if !api::manifest::file::has(&at(&head_dir)) {
            return Err(OpError::new(
                "not_found",
                format!(
                    "{url}: neither a repo ({} at its root) nor a mod (mod.toml at {})",
                    repo::INDEX,
                    path.map_or_else(|| "its root".to_owned(), |p| format!("{p}/"))
                ),
            ));
        }
        let pin =
            |commit: &str| GitPin { url: url.to_owned(), commit: commit.to_owned(), path: path.map(str::to_owned) };
        let head_mod = read_folder(&at(&head_dir), Some(DOWNLOAD_MAX), self.watch.cancelled)?;
        let mut commits = BTreeMap::new();
        let mut releases: Vec<Release> = Vec::new();
        // (the newest tags: a tag named as a version sorted by it, the rest after in the remote's order)
        let mut tags = remote.tags.clone();
        tags.sort_by_key(|(t, _)| std::cmp::Reverse(tag_version(t)));
        for (n, (tag, commit)) in tags.iter().take(TAGS_MAX).enumerate() {
            self.check()?;
            (self.watch.progress)(n as u64, tags.len().min(TAGS_MAX) as u64);
            let known = before
                .and_then(|b| b.commits.get(commit))
                .filter(|r| r.git.as_ref().is_some_and(|g| g == &pin(commit)));
            let release = match known {
                Some(r) => r.clone(),
                None if *commit == head => Release { git: Some(pin(commit)), ..head_mod.release(head_mod.size) },
                None => {
                    let dir = self.sub(&format!("tag{n}"))?;
                    let got = self.net.git_fetch(url, commit, &dir, self.watch).map_err(net_error)?;
                    let m = match read_folder(&at(&dir), Some(DOWNLOAD_MAX), self.watch.cancelled) {
                        Ok(m) => m,
                        // (a tag without the mod, or with a manifest this builder refuses, is no release)
                        Err(_) => continue,
                    };
                    let _ = std::fs::remove_dir_all(&dir);
                    Release { git: Some(pin(&got)), ..m.release(m.size) }
                }
            };
            // (a tag named as another version than its mod.toml's is no release: its install, which checks the
            // mod.toml, would always be refused)
            if tag_version(tag).is_some_and(|v| v.to_string() != release.version) {
                continue;
            }
            // (kept by commit only for a tag that is a release)
            commits.insert(commit.clone(), release.clone());
            if !releases.iter().any(|r| r.version == release.version) {
                releases.push(release);
            }
        }
        if follow_branch && !releases.iter().any(|r| r.git.as_ref().is_some_and(|g| g.commit == head)) {
            let mut r = Release { git: Some(pin(&head)), prerelease: true, ..head_mod.release(head_mod.size) };
            // (a pre-release's version may be a tag's already: it is still a pre-release of its own)
            if releases.iter().any(|x| x.version == r.version) {
                r.version = format!("{}-{}", r.version, &head[..head.len().min(12)]);
            }
            releases.insert(0, r);
        }
        for r in &releases {
            repo::check_release(r).map_err(|e| OpError::new("failed", format!("{url}: {}: {e}", r.version)))?;
        }
        Ok(Found {
            kind: Kind::Mod,
            name: head_mod.name.clone(),
            key: None,
            listing: Listing { mods: vec![head_mod.offer(releases)], commits, ..Listing::default() },
        })
    }
}

/// A repo found: its index checked, its signature verified with the accepted key (or, when adding, its own key,
/// for the player to accept), and the key the index names kept.
fn repo_found(bytes: &[u8], sig: &[u8], key: Option<&str>) -> Result<Found, OpError> {
    let file = repo::parse(bytes).map_err(repo_error)?;
    let key = match key {
        Some(k) => {
            repo::check_key(&file, k).map_err(repo_error)?;
            k
        }
        None => file.key.as_str(),
    };
    repo::verify(bytes, sig, key).map_err(repo_error)?;
    Ok(Found {
        kind: Kind::Repo,
        name: file.name.clone(),
        key: Some(file.key.clone()),
        listing: Listing { mods: file.mods, ..Listing::default() },
    })
}

/// A version a tag's name says: `v1.2.0` or `1.2.0`.
fn tag_version(tag: &str) -> Option<api::manifest::Version> {
    api::manifest::Version::parse(tag.strip_prefix('v').unwrap_or(tag), false)
}

/// A mod read from its files: its manifest and content hash.
#[derive(Debug, Clone)]
pub struct ModBundle {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The API's major version it was made for (0: not said).
    pub api: u32,
    /// Its permissions.
    pub permissions: Vec<String>,
    /// Whether it changes code (hook sites, ExeFS patches): a change of it needs a build.
    pub code: bool,
    /// The API's minor number it was made for (`None`: not said).
    pub api_minor: Option<u32>,
    /// Its content hash.
    pub sha256: String,
    /// Its files' bytes together.
    pub size: u64,
    /// Its `dependencies`, as `mod.toml` writes them.
    pub dependencies: Vec<String>,
    /// Its `requires`: the API features it cannot run without.
    pub requires: Vec<String>,
    /// Its `minNightly`.
    pub min_nightly: Option<u32>,
    /// Its `game.builds` (`["*"]`: every build).
    pub game_builds: Vec<String>,
    /// Its licence.
    pub licence: Option<String>,
    /// Its manifest's `description`.
    pub description: Option<String>,
    /// Its manifest's `sourceCode`.
    pub source_code: Option<String>,
    /// Its shipped files: each one's path in the mod and where its bytes are (a file of a folder, never read into
    /// memory but `mod.toml`).
    pub files: Vec<(String, Data)>,
}

impl ModBundle {
    /// Of shipped files: the manifest (`mod.toml`) read with the manifest reader (a
    /// player's mod), the content hash computed (a file's bytes read in parts).
    pub fn of(files: Vec<(String, Data)>) -> Result<Self, OpError> {
        Self::of_watched(files, &|| false)
    }

    /// [`Self::of`], given up (`cancelled`) when the caller cancels: looked at between the files and between the
    /// parts of each file hashed, a mod of 8 GiB taking a while.
    pub fn of_watched(files: Vec<(String, Data)>, cancelled: &dyn Fn() -> bool) -> Result<Self, OpError> {
        use api::manifest::file;
        let (_, manifest) = files.iter().find(|(r, _)| r == file::NAME).ok_or_else(|| {
            // (a mod of the older format says so, rather than that its manifest is missing)
            if files.iter().any(|(r, _)| api::manifest::file::is_old_name(r)) {
                OpError::new("failed", api::manifest::file::OLD_FORMAT)
            } else {
                OpError::new("failed", "no mod.toml at the mod's root")
            }
        })?;
        let manifest = match manifest {
            Data::Bytes(b) => b.clone(),
            Data::File(p) => read_capped(p, api::loader::MANIFEST_MAX as u64)?,
        };
        let m = api::manifest::parse_toml(&manifest, api::manifest::Reader::Player)
            .map_err(|e| OpError::new("failed", crate::moddir::refusal(&e)))?;
        let mut digests = Vec::with_capacity(files.len());
        let mut size = 0u64;
        let mut buf = vec![0u8; 1 << 16];
        for (_, d) in &files {
            let (digest, n) = match d {
                Data::Bytes(b) => (mods_stamp::hex(&mods_stamp::sha256(b)), b.len() as u64),
                Data::File(p) => crate::hash::of_file_watched(p, &mut buf, cancelled).map_err(|e| {
                    if cancelled() {
                        OpError::new("cancelled", "cancelled")
                    } else {
                        OpError::new("failed", e.to_string())
                    }
                })?,
            };
            digests.push(digest);
            size = size.saturating_add(n);
        }
        let sha256 = mods_stamp::tree_hash_of_digests(
            files.iter().map(|(r, _)| r.as_str()).zip(digests.iter().map(String::as_str)),
        );
        // (the dependencies as written: the manifest reader has them parsed, the listing keeps their text)
        let raw = file::to_value(&manifest).unwrap_or_default();
        let dependencies = raw["dependencies"]
            .as_array()
            .map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let code = m.sites > 0
            || files.iter().any(|(r, _)| r.split('/').next().is_some_and(|t| t.eq_ignore_ascii_case("exefs")));
        Ok(Self {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.to_string(),
            api: m.api.map_or(0, |(major, _)| major),
            api_minor: m.api.map(|(_, minor)| minor),
            permissions: m.permissions.iter().map(ToString::to_string).collect(),
            code,
            sha256,
            size,
            dependencies,
            requires: m.requires.clone(),
            min_nightly: m.min_nightly,
            game_builds: m.builds.clone(),
            licence: m.license.clone(),
            description: m.description.clone(),
            source_code: m.source_code.clone(),
            files,
        })
    }

    /// Its release (no git or files yet), `size` its download's bytes.
    #[must_use]
    pub fn release(&self, size: u64) -> Release {
        Release {
            version: self.version.clone(),
            api: self.api,
            api_minor: self.api_minor,
            sha256: self.sha256.clone(),
            size,
            permissions: self.permissions.clone(),
            replaces_game_files: self.files.iter().any(|(p, _)| crate::tier::replaces_game_file(p)),
            dependencies: self.dependencies.clone(),
            requires: self.requires.clone(),
            min_nightly: self.min_nightly,
            // (every build is written as none: what an index leaves out)
            game_builds: if self.game_builds == ["*"] { Vec::new() } else { self.game_builds.clone() },
            licence: self.licence.clone(),
            ..Release::default()
        }
    }

    /// Its offer with these releases.
    #[must_use]
    pub fn offer(&self, releases: Vec<Release>) -> RepoMod {
        RepoMod {
            id: self.id.clone(),
            name: Some(self.name.clone()),
            description: self.description.clone(),
            source_code: self.source_code.clone(),
            releases,
            ..RepoMod::default()
        }
    }
}

fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, OpError> {
    let len = std::fs::metadata(path).map_err(|e| OpError::new("failed", format!("{}: {e}", path.display())))?.len();
    if len > max {
        return Err(OpError::new("failed", format!("{}: larger than {max} bytes", path.display())));
    }
    std::fs::read(path).map_err(|e| OpError::new("failed", format!("{}: {e}", path.display())))
}

/// A mod's folder read: its shipped files ([`crate::files::shipped`]), each at most `mod_store::FILE_MAX` bytes, at
/// most `max` bytes together (`None`: any, the player's own disk), never read into memory (but `mod.toml`): the
/// bundle's files are the folder's, which must stay until they are put.
pub fn read_folder(dir: &Path, max: Option<u64>, cancelled: &dyn Fn() -> bool) -> Result<ModBundle, OpError> {
    let shipped = crate::files::shipped(dir).map_err(|e| OpError::new("failed", e.to_string()))?;
    let mut files = Vec::with_capacity(shipped.len());
    let mut total = 0u64;
    for f in shipped {
        let len =
            std::fs::metadata(&f.path).map_err(|e| OpError::new("failed", format!("{}: {e}", f.path.display())))?.len();
        if len > mod_store::FILE_MAX {
            return Err(OpError::new(
                "failed",
                format!("{}: larger than {} bytes", f.path.display(), mod_store::FILE_MAX),
            ));
        }
        total = total.saturating_add(len);
        if let Some(max) = max.filter(|&m| total > m) {
            return Err(OpError::new("failed", format!("{}: more than {max} bytes", dir.display())));
        }
        files.push((f.rel, Data::File(f.path)));
    }
    ModBundle::of_watched(files, cancelled)
}

/// What a package downloaded may hold: the archive reader's defaults (each entry at most `mod_store::FILE_MAX`, the
/// ratio, the names), at most [`DOWNLOAD_MAX`] unpacked.
#[must_use]
pub fn download_limits() -> content::archive::Limits {
    content::archive::Limits { max_total: DOWNLOAD_MAX, ..content::archive::Limits::default() }
}

/// A package (an `.lsmod`, or a `.zip` of a mod's folder) read from its file `path` with the game's package reader and
/// `limits`: its shipped files chosen by their names in the archive, as a package's files are named (its one top
/// folder holding the manifest, when the manifest is not at its root, is the mod: the other entries beside it, a
/// `__MACOSX/` of `._` files, are not the mod's and never choose), each unpacked into a file of its own in `scratch`
/// (a folder of the cache: refused first, `no_space`, when its disk has no room for them), named by its place in
/// the archive, never by its name: the bundle's files keep the archive's names as they are, which a folder on a disk
/// that ignores case would not (`assets/a` and `Assets/b` in one folder). At most `max` bytes together. The bundle's
/// files are in `scratch`, which must stay until they are put. `cancelled` is looked at as each part is unpacked and
/// hashed.
pub fn read_package_file(
    path: &Path,
    scratch: &Path,
    limits: &content::archive::Limits,
    max: Option<u64>,
    cancelled: &dyn Fn() -> bool,
) -> Result<ModBundle, OpError> {
    let bad = |e: &dyn std::fmt::Display| OpError::new("failed", format!("not a mod package: {e}"));
    let gone = || OpError::new("cancelled", "cancelled");
    // (the archive closed before its file is removed: Windows removes no open file)
    let a = content::archive::Archive::open(path, Some(limits)).map_err(|e| bad(&e))?;
    let mut entries: Vec<(String, usize)> = Vec::new();
    for i in 0..a.count() {
        if a.is_folder(i) {
            continue;
        }
        let name = a.name(i).unwrap_or_default().to_owned();
        if !build_base::fsx::relative_ok(&name) {
            return Err(bad(&format!("an entry named {name}")));
        }
        entries.push((name, i));
    }
    // (a zip of the mod's folder: its one top folder, holding the manifest, is the mod; chosen by the names that ship)
    let manifest = |n: &str| api::manifest::file::is_name(n);
    let ships = |n: &str| crate::files::ships(n);
    let prefix = if entries.iter().any(|(n, _)| manifest(n)) {
        String::new()
    } else {
        match entries.iter().find_map(|(n, _)| n.split_once('/').filter(|(_, r)| manifest(r)).map(|(t, _)| t)) {
            Some(top) if entries.iter().filter(|(n, _)| ships(n)).all(|(n, _)| n.starts_with(&format!("{top}/"))) => {
                format!("{top}/")
            }
            _ => String::new(),
        }
    };
    let chosen: Vec<(String, usize)> = entries
        .into_iter()
        .filter_map(|(n, i)| n.strip_prefix(&prefix).map(|r| (r.to_owned(), i)))
        .filter(|(r, _)| ships(r))
        .collect();
    let size = chosen.iter().fold(0u64, |sum, (_, i)| sum.saturating_add(a.size(*i)));
    if let Some(max) = max.filter(|&m| size > m) {
        return Err(OpError::new("failed", format!("{}: more than {max} bytes", path.display())));
    }
    std::fs::create_dir_all(scratch).map_err(|e| OpError::new("failed", format!("{}: {e}", scratch.display())))?;
    let no_space = |free: u64| {
        OpError::new(
            "no_space",
            format!("{}: unpacks to {size} bytes, {free} free on the cache's disk", path.display()),
        )
    };
    if let Some(free) = game_files::disk::free_bytes(scratch).filter(|&f| f < size) {
        return Err(no_space(free));
    }
    let mut files = Vec::with_capacity(chosen.len());
    for (n, (rel, i)) in chosen.into_iter().enumerate() {
        if cancelled() {
            return Err(gone());
        }
        let to = scratch.join(format!("{n}.file"));
        let mut out =
            std::fs::File::create_new(&to).map_err(|e| OpError::new("failed", format!("{}: {e}", to.display())))?;
        let mut full = false;
        let got = a.extract(i, &mut |chunk| {
            if cancelled() {
                return Err(std::io::Error::other("cancelled"));
            }
            std::io::Write::write_all(&mut out, chunk).inspect_err(|e| {
                full = e.kind() == std::io::ErrorKind::StorageFull;
            })
        });
        if let Err(e) = got {
            return Err(if cancelled() {
                gone()
            } else if full {
                no_space(game_files::disk::free_bytes(scratch).unwrap_or(0))
            } else {
                bad(&e)
            });
        }
        files.push((rel, Data::File(to)));
    }
    drop(a);
    ModBundle::of_watched(files, cancelled)
}

/// The sources' file, the listings beside it.
#[derive(Debug, Clone)]
pub struct Place {
    /// `<cache>/mods`.
    pub root: PathBuf,
}

impl Place {
    /// Under the builder's cache folder.
    #[must_use]
    pub fn new(cache: &Path) -> Self {
        Self { root: cache.join("mods") }
    }

    fn file(&self) -> PathBuf {
        self.root.join("sources.json")
    }

    /// A source's own folder: its listing.
    #[must_use]
    pub fn dir_of(&self, s: &Source) -> PathBuf {
        let key = format!("{}\n{}", s.url, s.path.as_deref().unwrap_or(""));
        let hex = mods_stamp::hex(&mods_stamp::sha256(key.as_bytes()));
        self.root.join("sources").join(&hex[..16])
    }

    /// A scratch folder for a fetch.
    #[must_use]
    pub fn scratch(&self) -> PathBuf {
        build_base::fsx::temporary(&self.root.join("tmp").join("fetch"))
    }

    fn defaults_file(&self) -> PathBuf {
        self.root.join("defaults.json")
    }

    /// `sources.json` as it is, read and checked (none when it is not there yet): no moves, no defaults.
    fn read_file(&self) -> Result<SourcesFile, OpError> {
        match std::fs::read(self.file()) {
            Ok(b) => {
                let f: SourcesFile = serde_json::from_slice(&b)
                    .map_err(|e| OpError::new("failed", format!("{}: {e}", self.file().display())))?;
                if f.v != 1 {
                    return Err(OpError::new("failed", format!("{}: format {}, not 1", self.file().display(), f.v)));
                }
                Ok(f)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SourcesFile { v: 1, sources: Vec::new() }),
            Err(e) => Err(OpError::new("failed", format!("{}: {e}", self.file().display()))),
        }
    }

    /// The sources, in the player's order (none when the file is not there yet), with each default repo never added
    /// before at the end, not fetched yet.
    pub fn read(&self) -> Result<SourcesFile, OpError> {
        // (before the list, as a write records one after it: a read with no lock beside a first write finds it in one
        // of the two)
        let added = self.defaults_added()?;
        let mut f = self.read_file()?;
        // (a default repo at a former URL: moved, fetched again there; the same source twice after, kept once, first)
        for s in &mut f.sources {
            let now = moved(&s.url, s.path.as_deref());
            if now != s.url {
                let old = self.listing_file(s);
                s.url = now;
                s.fetched = None;
                s.error = None;
                // (its last verified listing comes along, the same key's: it is what it offers until the new address
                // answers, offline or if the first fetch there fails, and what `mod update` finds first)
                self.carry_listing(&old, &self.dir_of(s));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        f.sources.retain(|s| seen.insert((s.url.clone(), s.path.clone())));
        for d in defaults() {
            if added.iter().any(|u| u == d.url) || f.sources.iter().any(|s| s.url == d.url && s.path.is_none()) {
                continue;
            }
            f.sources.push(Source {
                url: d.url.to_owned(),
                path: None,
                kind: Kind::Repo,
                name: d.name.to_owned(),
                key: Some(d.key.to_owned()),
                follow_branch: false,
                fetched: None,
                error: None,
            });
        }
        Ok(f)
    }

    /// A moved source's listing, the file `from`, copied to its new folder, when that has none yet: whole (written to
    /// a temporary name, then linked in), so an interrupted copy leaves none there and the next read copies again, and
    /// a listing another builder wrote there meanwhile is never replaced. Nothing else of the folder is carried.
    fn carry_listing(&self, from: &Path, to: &Path) {
        // (under the lock, taken now when the caller holds none: a change -- a removal, say -- never runs between
        // the check and the copy, so a folder it removed is not made again. A read that cannot take it leaves the
        // listing where it is: `listing` reads a moved source's at its former URL until a read that can copies it)
        let Ok(Some(_lock)) = self.lock_for_read_within(std::time::Duration::ZERO) else { return };
        // (the list read again under the lock: a source removed while this read was going on is not given its folder
        // back; a list that cannot be read carries nothing)
        let listed = self.read_file().is_ok_and(|f| {
            f.sources.iter().any(|s| {
                let mut at = s.clone();
                at.url = moved(&at.url, at.path.as_deref());
                self.dir_of(&at) == to
            })
        });
        if !listed || to.join(LISTING).exists() {
            return;
        }
        let Ok(listing) = std::fs::read(from) else { return };
        put_new(to, &listing);
    }

    /// The listing `l` put where the source has none, never over one (another builder's, written meanwhile): what a
    /// fetch that failed leaves a source without one, so it is not fetched again at every command.
    pub fn write_listing_if_none(&self, s: &Source, l: &Listing) {
        if let Ok(text) = serde_json::to_vec(l) {
            put_new(&self.dir_of(s), &text);
        }
    }

    /// The default repos added already, each by its URL now (a former URL moved), once.
    fn defaults_added(&self) -> Result<Vec<String>, OpError> {
        let mut added = self.defaults_recorded()?;
        for u in &mut added {
            *u = moved(u, None);
        }
        let mut seen = std::collections::BTreeSet::new();
        added.retain(|u| seen.insert(u.clone()));
        Ok(added)
    }

    /// `defaults.json`'s URLs as written.
    fn defaults_recorded(&self) -> Result<Vec<String>, OpError> {
        let file = self.defaults_file();
        match std::fs::read(&file) {
            Ok(b) => {
                serde_json::from_slice::<DefaultsFile>(&b).ok().filter(|d| d.v == 1).map(|d| d.added).ok_or_else(|| {
                    OpError::new("failed", format!("{}: not a defaults file of format 1", file.display()))
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(OpError::new("failed", format!("{}: {e}", file.display()))),
        }
    }

    /// The sources written whole, and every default repo remembered as added (by its URL now): [`Self::read`] added
    /// the ones it lacked, so one that `f` does not have was removed, and stays removed.
    ///
    /// The write of `sources.json` is the change: when this fails, it is as it was. A default repo is recorded after
    /// it when `f` has it, and before it only when `f` does not. So a program stopped between the two never leaves
    /// one recorded that is not in the list, which reads as removed, unless the player did remove it.
    pub fn write(&self, f: &SourcesFile) -> Result<(), OpError> {
        // (a test's stand-in for a full disk, or a write refused after a listing was written)
        #[cfg(test)]
        if WRITE_FAILS.with(std::cell::Cell::take) {
            return Err(OpError::new("failed", "the write failed (a test's)"));
        }
        let mut text = serde_json::to_vec_pretty(f).map_err(|e| OpError::new("failed", e.to_string()))?;
        text.push(b'\n');
        // (as recorded, a former URL kept: a builder from before the move, run again, still finds the repo added, and
        // a removed one stays removed for it too)
        // (and every default repo by its URL now as well, written out, not only through a former one)
        let recorded = self.defaults_recorded()?;
        let new = defaults().into_iter().map(|d| d.url.to_owned()).filter(|u| !recorded.contains(u));
        let (listed, removed): (Vec<_>, Vec<_>) =
            new.partition(|u| f.sources.iter().any(|s| s.url == *u && s.path.is_none()));
        if !removed.is_empty() {
            self.record_defaults(&[&recorded[..], &removed].concat())?;
        }
        if let Err(e) = put(&self.file(), &text) {
            if !removed.is_empty() {
                // (put back as it was: a default the list does not have is added again by the next read)
                let _ = self.record_defaults(&recorded);
            }
            return Err(e);
        }
        if !listed.is_empty() {
            // (the change is made, whether or not this is: one in the list is not added again, and the next write
            // records it)
            let _ = self.record_defaults(&[recorded, removed, listed].concat());
        }
        Ok(())
    }

    /// `defaults.json` written, `added` its URLs.
    fn record_defaults(&self, added: &[String]) -> Result<(), OpError> {
        #[cfg(test)]
        if DEFAULTS_WRITE_FAILS.with(std::cell::Cell::take) {
            return Err(OpError::new("failed", "the defaults write failed (a test's)"));
        }
        let mut text = serde_json::to_vec_pretty(&DefaultsFile { v: 1, added: added.to_vec() })
            .map_err(|e| OpError::new("failed", e.to_string()))?;
        text.push(b'\n');
        put(&self.defaults_file(), &text)
    }

    /// A source's last listing (an empty one when it has none).
    #[must_use]
    pub fn listing(&self, s: &Source) -> Listing {
        let read = |file: PathBuf| -> Option<Listing> {
            std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok())
        };
        let of = |s: &Source| read(self.staged(s)).or_else(|| read(self.dir_of(s).join(LISTING)));
        let mut l = of(s)
            .or_else(|| {
                // (a default repo that moved, its listing not carried to its new folder yet (a drive without hard links):
                // the one last verified at a former URL, until its new address answers)
                if s.path.is_some() {
                    return None;
                }
                let d = defaults().into_iter().find(|d| d.url == s.url)?;
                // (by its entry there while the list has it: one published and not renamed yet is named by that)
                let listed = self.read_file().map(|f| f.sources).unwrap_or_default();
                d.former.iter().find_map(|former| {
                    let at = listed.iter().find(|x| x.url == *former && x.path.is_none()).cloned();
                    of(&at.unwrap_or_else(|| Source { url: (*former).to_owned(), ..s.clone() }))
                })
            })
            .unwrap_or_default();
        // (a single git mod's listing fetched before a tag named as another version than its mod.toml was left out:
        // such a release, whose commit's mod.toml says another version, left out here too)
        let Listing { mods, commits, .. } = &mut l;
        for m in mods {
            m.releases.retain(|r| {
                r.prerelease
                    || r.git.as_ref().and_then(|g| commits.get(&g.commit)).is_none_or(|c| c.version == r.version)
            });
        }
        l
    }

    /// Whether the source has a listing of its own (one fetched by this builder's format).
    #[must_use]
    pub fn has_listing(&self, s: &Source) -> bool {
        self.listing_file(s).is_file()
    }

    /// The file a source's listing is in: the one published with its entry as it is, else `listing-2.json`.
    fn listing_file(&self, s: &Source) -> PathBuf {
        let staged = self.staged(s);
        if staged.is_file() { staged } else { self.dir_of(s).join(LISTING) }
    }

    /// Where a listing waits for its source's entry: a name made of what the entry says of a fetch (its key,
    /// `follow_branch`, name and time), so it is read with that entry only, never with the one before it.
    fn staged(&self, s: &Source) -> PathBuf {
        let of = serde_json::to_vec(&(&s.key, s.follow_branch, &s.name, &s.fetched)).unwrap_or_default();
        self.dir_of(s).join(format!("{STAGED}{}{JSON}", &mods_stamp::hex(&mods_stamp::sha256(&of))[..16]))
    }

    /// A listing written for `s`, its source's entry to be, whose time is not the one it has now ([`now_after`]):
    /// nothing reads it until [`Self::publish`] writes the entry.
    pub fn stage_listing(&self, s: &Source, l: &Listing) -> Result<(), OpError> {
        let settled = self.dir_of(s).join(LISTING);
        if settled.is_dir() {
            return Err(OpError::new("failed", format!("{}: a folder is in its place", settled.display())));
        }
        put(&self.staged(s), &serde_json::to_vec(l).map_err(|e| OpError::new("failed", e.to_string()))?)
    }

    /// The sources written with `s`, one of them, its listing written before ([`Self::stage_listing`]). The write of
    /// `sources.json` publishes both: a program stopped before it leaves the entry and the listing there were, one
    /// stopped after it the new ones. Only then is the listing given its own name, `listing-2.json`, over the one
    /// before (read by the staged name until it can be), and any that was never published deleted.
    pub fn publish(&self, f: &SourcesFile, s: &Source) -> Result<(), OpError> {
        let staged = self.staged(s);
        if let Err(e) = self.write(f) {
            if !gone() {
                let _ = std::fs::remove_file(staged);
            }
            return Err(e);
        }
        let dir = self.dir_of(s);
        if !gone() {
            let _ = build_base::fsx::rename(&staged, &dir.join(LISTING));
        }
        for left in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = left.file_name();
            let is_staged = name.to_str().is_some_and(|n| n != LISTING && n.starts_with(STAGED) && n.ends_with(JSON));
            if is_staged && left.path() != staged && !gone() {
                let _ = std::fs::remove_file(left.path());
            }
        }
        Ok(())
    }

    /// A source's `listing-2.json` written, as by a builder that publishes nothing with it.
    #[cfg(test)]
    pub fn write_listing(&self, s: &Source, l: &Listing) -> Result<(), OpError> {
        put(&self.dir_of(s).join(LISTING), &serde_json::to_vec(l).unwrap())
    }

    /// The lock between processes for a change to `sources.json` or a listing: take it, read the list again, change
    /// it, write it, drop it. Never held across a download. Waits up to [`LOCK_WAIT`] for another change, then
    /// `busy`.
    ///
    /// It is an operating-system advisory lock on the lock file (`std::fs::File::try_lock`), as the profile's edit
    /// lock is: freed when the guard is dropped or the process ends however it ends, so a crashed change never keeps
    /// the next one out. Windows and Linux both have it; on Windows a second handle of the same file sees it held.
    pub fn lock(&self) -> Result<SourcesLock, OpError> {
        self.lock_within(LOCK_WAIT)
    }

    /// [`Self::lock`], waiting at most `wait` for another change.
    fn lock_within(&self, wait: std::time::Duration) -> Result<SourcesLock, OpError> {
        use std::fs::{OpenOptions, TryLockError};
        use std::time::{Duration, Instant};

        std::fs::create_dir_all(&self.root)
            .map_err(|e| OpError::new("failed", format!("{}: {e}", self.root.display())))?;
        let path = self.root.join(LOCK);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| OpError::new("failed", format!("{}: {e}", path.display())))?;
        let deadline = Instant::now() + wait;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(SourcesLock { file }),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(OpError::new(
                        "busy",
                        format!("{}: another change to the sources is going on", path.display()),
                    ));
                }
                Err(TryLockError::Error(e)) => {
                    return Err(OpError::new("failed", format!("{}: {e}", path.display())));
                }
            }
        }
    }

    /// [`Self::lock`] for a read-only op (a list, a search): a shared lock when it can be taken (many reads at once,
    /// kept out only by a change), and `None` when the lock file can't be made or opened or the system does not lock
    /// files (a read-only cache, a filesystem without locks), so the read goes on as it did before the lock existed.
    /// Another change going on is still waited for, then refused as `busy`; a change still fails whenever the lock
    /// does.
    pub fn lock_for_read(&self) -> Result<Option<SourcesLock>, OpError> {
        self.lock_for_read_within(LOCK_WAIT)
    }

    /// [`Self::lock_for_read`], waiting at most `wait` for another change.
    fn lock_for_read_within(&self, wait: std::time::Duration) -> Result<Option<SourcesLock>, OpError> {
        use std::fs::{OpenOptions, TryLockError};
        use std::time::{Duration, Instant};

        let path = self.root.join(LOCK);
        // (a folder not there yet is made, as a change's lock makes it; one that can't be -- a read-only cache -- is
        // no reason to fail a read)
        let _ = std::fs::create_dir_all(&self.root);
        let Ok(file) = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path) else {
            // (no lock file to make or open: the read goes on without it)
            return Ok(None);
        };
        let deadline = Instant::now() + wait;
        loop {
            // (shared: many reads at once, each of them kept out by a change's exclusive lock)
            match file.try_lock_shared() {
                Ok(()) => return Ok(Some(SourcesLock { file })),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(OpError::new(
                        "busy",
                        format!("{}: another change to the sources is going on", path.display()),
                    ));
                }
                // (a system that can't lock it: the read goes on without it)
                Err(TryLockError::Error(_)) => return Ok(None),
            }
        }
    }
}

/// A file of the sources' folder written whole.
fn put(path: &Path, bytes: &[u8]) -> Result<(), OpError> {
    if gone() {
        return Err(OpError::new("failed", "the program was stopped (a test's)"));
    }
    build_base::fsx::write_atomic(path, bytes).map_err(|e| OpError::new("failed", e.to_string()))
}

/// Whether a test stopped the program here ([`stop_after`]). Asked before each change to the sources' folder.
fn gone() -> bool {
    #[cfg(test)]
    return STOP.with(|s| match s.get() {
        Some((0, _)) => {
            s.set(Some((0, true)));
            true
        }
        Some((n, kept)) => {
            s.set(Some((n - 1, kept)));
            false
        }
        None => false,
    });
    #[cfg(not(test))]
    false
}

/// From now on this test thread's changes to the sources' folder stop after `changes` more, as when the program is
/// killed there: none after it is made, a clean-up neither. `None`: they go on again. Says whether the stop before
/// this kept one from being made.
#[cfg(test)]
pub(crate) fn stop_after(changes: Option<usize>) -> bool {
    STOP.with(|s| s.replace(changes.map(|n| (n, false)))).is_some_and(|(_, kept)| kept)
}

/// Holds this test thread's clock at `secs` since 1970, so what it does is all of one second. `None`: it runs again.
#[cfg(test)]
pub(crate) fn hold_clock(secs: Option<u64>) {
    HELD_CLOCK.with(|c| c.set(secs));
}

#[cfg(test)]
thread_local! {
    /// The changes left before the program is gone, and whether one was kept from being made since ([`stop_after`]).
    static STOP: std::cell::Cell<Option<(usize, bool)>> = const { std::cell::Cell::new(None) };

    /// The second this test thread's clock is held at ([`hold_clock`]).
    static HELD_CLOCK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };

    /// Makes the next [`Place::write`] on this test thread fail: a test's stand-in for a full disk, or a write refused
    /// after a listing was written.
    static WRITE_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Makes the next write of the defaults in [`Place::write`] on this test thread fail: a disk that takes the list
    /// but not the defaults beside it.
    static DEFAULTS_WRITE_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes the next [`Place::write`] on this test thread fail.
#[cfg(test)]
pub(crate) fn fail_next_write() {
    WRITE_FAILS.with(|f| f.set(true));
}

/// Makes the next write of the defaults in [`Place::write`] on this test thread fail.
#[cfg(test)]
pub(crate) fn fail_next_defaults_write() {
    DEFAULTS_WRITE_FAILS.with(|f| f.set(true));
}

/// The sources' lock, held until dropped (the operating system frees it then, or when the process ends).
#[derive(Debug)]
pub struct SourcesLock {
    file: std::fs::File,
}

impl SourcesLock {
    /// The next refresh's or add's number, under a change's lock ([`Place::lock`]): greater than every one given
    /// before, by any program on this cache, and than `last`, the source's listing's. So of two of them the one that
    /// started later is known whatever the clock says, and a source removed and added again goes on from there.
    ///
    /// The last one given is the lock file's text. One that cannot be read as a number (none given yet, or a write a
    /// crash cut short) counts as 0: `last` alone then keeps the next above what is published.
    pub fn number(&self, last: u64) -> Result<u64, OpError> {
        use std::io::{Read as _, Seek as _, Write as _};

        let mut file = &self.file;
        let mut given = Vec::new();
        if gone() {
            return Err(OpError::new("failed", "the program was stopped (a test's)"));
        }
        let mut write = || {
            file.rewind()?;
            file.take(32).read_to_end(&mut given)?;
            let given = std::str::from_utf8(&given).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0u64);
            let number = given.max(last).saturating_add(1);
            let text = format!("{number}\n");
            file.rewind()?;
            file.write_all(text.as_bytes())?;
            file.set_len(text.len() as u64)?;
            Ok(number)
        };
        write().map_err(|e: std::io::Error| OpError::new("failed", format!("{LOCK}: {e}")))
    }
}

/// `bytes` as the listing in `dir` when it has none: whole under a temporary name, then linked in, which fails if one
/// is there already (another builder's, written meanwhile, is never replaced). On a drive without hard links nothing
/// is put: the source is fetched again, as a rename could replace one written meanwhile.
fn put_new(dir: &Path, bytes: &[u8]) {
    put_new_with(dir, bytes, |a, b| std::fs::hard_link(a, b));
}

/// [`put_new`], its link made by `link`, which must refuse a name taken.
fn put_new_with(dir: &Path, bytes: &[u8], link: impl Fn(&Path, &Path) -> std::io::Result<()>) {
    let to = dir.join(LISTING);
    if to.exists() || gone() || std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = build_base::fsx::temporary(&to);
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = link(&tmp, &to);
    }
    let _ = std::fs::remove_file(&tmp);
}

/// Now, as RFC 3339 in UTC (`2026-11-24T10:00:00Z`).
#[must_use]
pub fn now() -> String {
    now_after(None)
}

/// [`now`], or a second later when that is `last`: a source fetched twice in a second has a time of its own for each.
#[must_use]
pub fn now_after(last: Option<&str>) -> String {
    let secs = seconds();
    let now = rfc3339(secs);
    if last == Some(now.as_str()) { rfc3339(secs + 1) } else { now }
}

/// Seconds since 1970.
fn seconds() -> u64 {
    #[cfg(test)]
    if let Some(held) = HELD_CLOCK.with(std::cell::Cell::get) {
        return held;
    }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Seconds since 1970 as RFC 3339 in UTC.
#[must_use]
pub fn rfc3339(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    // (the civil date of a day count: Howard Hinnant's days_from_civil, inverted)
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// One mod as the sources offer it: from the first source (by the player's order) that has it, with the other
/// sources that have it too.
#[derive(Debug, Clone)]
pub struct Offered {
    /// The source used.
    pub source: Source,
    /// The mod as that source lists it.
    pub m: RepoMod,
    /// The other sources that list the same id (not used while this one has it).
    pub clash: Vec<String>,
}

/// Every mod the sources offer, each once (the player's order decides; the clash is kept), in the sources' order.
#[must_use]
pub fn offered(place: &Place, sources: &[Source]) -> Vec<Offered> {
    offers(place, sources, None)
}

/// [`offered`], and a revision of the sources and the listings read for them: each source's spec, key and
/// `follow_branch`, and its listing, then `extra` (what else the caller's result depends on: a search's beta
/// preferences and what loads here). It changes whenever one of them does, so a caller reading `search` page by page
/// can tell that two pages are of different lists. One read of each listing names both.
#[must_use]
pub fn offered_with_revision(place: &Place, sources: &[Source], extra: &[u8]) -> (Vec<Offered>, String) {
    let mut text = Vec::new();
    let out = offers(place, sources, Some(&mut text));
    text.extend_from_slice(extra);
    (out, mods_stamp::hex(&mods_stamp::sha256(&text)))
}

/// [`offered`]'s walk: each listing read once, its part of the revision written when one is asked for.
fn offers(place: &Place, sources: &[Source], mut revision: Option<&mut Vec<u8>>) -> Vec<Offered> {
    let mut out: Vec<Offered> = Vec::new();
    for s in sources {
        let mut listing = place.listing(s);
        // (which refresh fetched it is not what it offers: the same list fetched again is the same revision)
        listing.refresh = 0;
        if let Some(text) = revision.as_deref_mut() {
            revision_part(text, s, &listing);
        }
        for m in listing.mods {
            match out.iter_mut().find(|o| o.m.id == m.id) {
                Some(o) => o.clash.push(s.spec()),
                None => out.push(Offered { source: s.clone(), m, clash: Vec::new() }),
            }
        }
    }
    out
}

/// One source's part of [`offered_with_revision`]'s revision: what search reads it by, and its listing.
fn revision_part(text: &mut Vec<u8>, s: &Source, listing: &Listing) {
    text.extend_from_slice(s.spec().as_bytes());
    text.push(b'\n');
    // (a default repo's key is the built-in one, whatever the file says: the key a refresh compares)
    let key = built_in_key(&s.url, s.path.as_deref()).or_else(|| s.key.clone());
    text.extend_from_slice(key.as_deref().unwrap_or("").as_bytes());
    text.push(b'\n');
    text.push(u8::from(s.follow_branch));
    // (each listing hashed as it is read, its digest kept: a search over many sources holds 32 bytes for each, not
    // every listing's text again)
    text.extend_from_slice(&mods_stamp::sha256(&serde_json::to_vec(listing).unwrap_or_default()));
    text.push(b'\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_url() {
        let g = |u: &str, p: Option<&str>| origin(u, p).unwrap();
        assert_eq!(g("https://h/o/r.git", None), Origin::Git { url: "https://h/o/r.git".into(), path: None });
        assert_eq!(g("https://h/o/r/", None), Origin::Git { url: "https://h/o/r".into(), path: None });
        assert_eq!(g("git@h:o/r.git", None), Origin::Git { url: "git@h:o/r.git".into(), path: None });
        assert_eq!(
            g("https://h/o/r?path=mods/hud", None),
            Origin::Git { url: "https://h/o/r".into(), path: Some("mods/hud".into()) }
        );
        assert_eq!(
            g("https://h/o/r", Some("/a/")),
            Origin::Git { url: "https://h/o/r".into(), path: Some("a".into()) }
        );
        assert_eq!(
            g("https://site/x/longshot-repo.json", None),
            Origin::RepoFile("https://site/x/longshot-repo.json".into())
        );
        assert_eq!(g("https://site/hud-1.0.0.lsmod", None), Origin::Package("https://site/hud-1.0.0.lsmod".into()));
        assert!(origin("http://h/o/r.git", None).is_err());
        assert!(origin("file:///x", None).is_err());
        assert!(origin("https://h/o/r?path=../x", None).is_err());
        assert!(origin("https://h/o/r?path=a", Some("b")).is_err());
    }

    #[test]
    fn a_listing_put_where_there_is_none_never_replaces_one() {
        let dir = crate::testing::Scratch::new("sources-put-new");
        // (a link that refuses a name taken, on any volume: a copy made only where there is none)
        let link = |a: &Path, b: &Path| -> std::io::Result<()> {
            use std::io::Write as _;
            std::fs::OpenOptions::new().write(true).create_new(true).open(b)?.write_all(&std::fs::read(a)?)
        };
        let to = dir.path().join(LISTING);
        put_new_with(dir.path(), b"mine", link);
        assert_eq!(std::fs::read(&to).unwrap(), b"mine", "put where there was none");
        // (another builder's written after the check, just before the link: it stays)
        let other = dir.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        put_new_with(&other, b"mine", |a, b| {
            std::fs::write(b, b"theirs")?;
            link(a, b)
        });
        assert_eq!(std::fs::read(other.join(LISTING)).unwrap(), b"theirs");
        let left: Vec<_> = std::fs::read_dir(&other).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(LISTING)], "no temporary file left");
    }

    #[test]
    fn a_moved_listing_is_carried_only_while_the_sources_lock_can_be_taken() {
        let dir = crate::testing::Scratch::new("sources-moved-lock");
        let place = Place::new(dir.path());
        let (old, new) = ("https://h.example/o/mods.git", "https://h.example/o/index.git");
        const FORMER: &[&str] = &["https://h.example/o/mods.git"];
        set_test_defaults(vec![repo::DefaultRepo { url: new, name: "Default", key: "k", former: FORMER }]);
        let s = Source {
            url: old.into(),
            path: None,
            kind: Kind::Repo,
            name: "Default".into(),
            key: Some("k".into()),
            follow_branch: false,
            fetched: None,
            error: None,
        };
        place.write(&SourcesFile { v: 1, sources: vec![s.clone()] }).unwrap();
        place.write_listing(&s, &Listing::default()).unwrap();
        let moved = Source { url: new.into(), ..s.clone() };
        assert!(!place.has_listing(&moved), "nothing at the new address yet");
        // (another change holds the lock, as it might while it removes the source: the read carries nothing, so it
        // never recreates the folder that change removed)
        let held = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(place.root.join(LOCK))
            .unwrap();
        held.try_lock().unwrap();
        place.read().unwrap();
        assert!(!place.has_listing(&moved), "not carried while another holds the lock");
        drop(held);
        // (the lock free: carried, as before)
        place.read().unwrap();
        assert!(place.has_listing(&moved), "carried once the lock is free");
    }

    #[test]
    fn a_list_is_not_written_when_the_defaults_before_it_are_not() {
        let dir = crate::testing::Scratch::new("sources-defaults-fail");
        let place = Place::new(dir.path());
        set_test_defaults(vec![repo::DefaultRepo {
            url: "https://h.example/o/index.git",
            name: "Default",
            key: "k",
            former: &[],
        }]);
        let s = Source {
            url: "https://h.example/o/r.git".into(),
            path: None,
            kind: Kind::Repo,
            name: "R".into(),
            key: None,
            follow_branch: false,
            fetched: None,
            error: None,
        };
        std::fs::create_dir_all(&place.root).unwrap();
        std::fs::write(place.file(), serde_json::to_vec_pretty(&SourcesFile { v: 1, sources: vec![s] }).unwrap())
            .unwrap();
        let bytes = std::fs::read(place.file()).unwrap();
        // (the defaults it would record cannot be written: the list is not written either, or the next read would add
        // a removed one again)
        fail_next_defaults_write();
        let e = place.write(&SourcesFile { v: 1, sources: Vec::new() }).unwrap_err();
        assert_eq!(e.code, "failed");
        assert_eq!(std::fs::read(place.file()).unwrap(), bytes, "the list is not written when the defaults cannot be");
    }

    #[test]
    fn a_list_is_written_when_the_defaults_after_it_are_not() {
        let dir = crate::testing::Scratch::new("sources-defaults-after-fail");
        let place = Place::new(dir.path());
        let url = "https://h.example/o/index.git";
        set_test_defaults(vec![repo::DefaultRepo { url, name: "Default", key: "k", former: &[] }]);
        std::fs::create_dir_all(&place.root).unwrap();
        let f = place.read().unwrap();
        fail_next_defaults_write();
        place.write(&f).expect("the change is made: the list has the repo");
        assert_eq!(place.read_file().unwrap().sources.len(), 1);
        assert_eq!(place.defaults_recorded().unwrap(), Vec::<String>::new(), "the write after the list failed");
        // (the next write records it)
        place.write(&f).unwrap();
        assert_eq!(place.defaults_recorded().unwrap(), [url]);
    }

    #[test]
    fn the_defaults_are_put_back_when_the_list_after_them_is_not_written() {
        let dir = crate::testing::Scratch::new("sources-list-fail");
        let place = Place::new(dir.path());
        set_test_defaults(vec![repo::DefaultRepo {
            url: "https://h.example/o/index.git",
            name: "Default",
            key: "k",
            former: &[],
        }]);
        std::fs::create_dir_all(&place.root).unwrap();
        // (the list's file cannot be written -- a folder where it should be -- once the defaults were)
        std::fs::create_dir_all(place.file()).unwrap();
        let e = place.write(&SourcesFile { v: 1, sources: Vec::new() }).unwrap_err();
        assert_eq!(e.code, "failed");
        assert_eq!(place.defaults_recorded().unwrap(), Vec::<String>::new(), "the defaults are put back as they were");
    }

    #[test]
    fn a_moved_listing_is_carried_under_a_read_lock_the_caller_holds() {
        let dir = crate::testing::Scratch::new("sources-moved-read-lock");
        let place = Place::new(dir.path());
        let (old, new) = ("https://h.example/o/mods.git", "https://h.example/o/index.git");
        const FORMER: &[&str] = &["https://h.example/o/mods.git"];
        set_test_defaults(vec![repo::DefaultRepo { url: new, name: "Default", key: "k", former: FORMER }]);
        let s = Source {
            url: old.into(),
            path: None,
            kind: Kind::Repo,
            name: "Default".into(),
            key: Some("k".into()),
            follow_branch: false,
            fetched: None,
            error: None,
        };
        place.write(&SourcesFile { v: 1, sources: vec![s.clone()] }).unwrap();
        place.write_listing(&s, &Listing::default()).unwrap();
        let moved = Source { url: new.into(), ..s };
        // (the caller holds a read lock: a read is shared, so the carry's own takes it too, and the listing comes)
        let held = place.lock_for_read().unwrap();
        assert!(held.is_some());
        place.read().unwrap();
        assert!(place.has_listing(&moved), "carried under a read lock the caller holds");
    }

    #[test]
    fn a_moved_listing_is_not_carried_into_a_source_removed_meanwhile() {
        let dir = crate::testing::Scratch::new("sources-moved-removed");
        let place = Place::new(dir.path());
        let (old, new) = ("https://h.example/o/mods.git", "https://h.example/o/index.git");
        let at_old = Source {
            url: old.into(),
            path: None,
            kind: Kind::Repo,
            name: "Default".into(),
            key: None,
            follow_branch: false,
            fetched: None,
            error: None,
        };
        let at_new = Source { url: new.into(), ..at_old.clone() };
        let from = place.dir_of(&at_old);
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join(LISTING), b"{}").unwrap();
        // (the source was removed while the read carrying its listing was going on: the list under the lock has none)
        place.write(&SourcesFile { v: 1, sources: Vec::new() }).unwrap();
        place.carry_listing(&from.join(LISTING), &place.dir_of(&at_new));
        assert!(!place.has_listing(&at_new), "nothing is carried into a removed source's folder");
    }

    #[test]
    fn a_published_listing_is_read_by_its_staged_name_until_it_has_its_own() {
        let dir = crate::testing::Scratch::new("sources-published");
        let place = Place::new(dir.path());
        let s = Source {
            url: "https://h.example/o/r.git".into(),
            path: None,
            kind: Kind::Repo,
            name: "R".into(),
            key: None,
            follow_branch: false,
            fetched: Some(now()),
            error: None,
        };
        let listing = |content: &str| Listing { content: Some(content.into()), ..Listing::default() };
        let names = || {
            let mut n: Vec<_> = std::fs::read_dir(place.dir_of(&s)).unwrap().flatten().map(|e| e.file_name()).collect();
            n.sort();
            n
        };
        place.write_listing(&s, &listing("before")).unwrap();
        // (staged for the entry to be, one second on: not read with the entry as it is)
        let next = Source { fetched: Some(now_after(s.fetched.as_deref())), ..s.clone() };
        assert_ne!(next.fetched, s.fetched);
        place.stage_listing(&next, &listing("next")).unwrap();
        assert_eq!(place.listing(&s).content.as_deref(), Some("before"));
        // (the entry written, the rename not done, whether the program stopped or Windows refused it: read)
        place.write(&SourcesFile { v: 1, sources: vec![next.clone()] }).unwrap();
        assert_eq!(place.listing(&next).content.as_deref(), Some("next"));
        assert!(place.has_listing(&next));
        assert_eq!(names().len(), 2);
        // (the entry's error changed since: still its listing)
        let failed = Source { error: Some("network: later".into()), ..next.clone() };
        assert_eq!(place.listing(&failed).content.as_deref(), Some("next"));
        // (the next publication leaves its own alone, under the listing's name)
        let last = Source { fetched: Some("2026-01-01T00:00:00Z".into()), ..next };
        place.stage_listing(&last, &listing("last")).unwrap();
        place.publish(&SourcesFile { v: 1, sources: vec![last.clone()] }, &last).unwrap();
        assert_eq!(place.listing(&last).content.as_deref(), Some("last"));
        assert_eq!(names(), [std::ffi::OsString::from(LISTING)]);
    }

    #[test]
    fn a_moved_source_s_listing_published_and_not_renamed_is_read_before_it_is_carried() {
        let dir = crate::testing::Scratch::new("sources-moved-staged");
        let place = Place::new(dir.path());
        let (old, new) = ("https://h.example/o/mods.git", "https://h.example/o/index.git");
        const FORMER: &[&str] = &["https://h.example/o/mods.git"];
        set_test_defaults(vec![repo::DefaultRepo { url: new, name: "Default", key: "k", former: FORMER }]);
        let s = Source {
            url: old.into(),
            path: None,
            kind: Kind::Repo,
            name: "Default".into(),
            key: Some("k".into()),
            follow_branch: false,
            fetched: Some("2026-01-01T00:00:00Z".into()),
            error: None,
        };
        let listing = |content: &str| Listing { content: Some(content.into()), ..Listing::default() };
        // (at its former URL, a listing published over another by the write of its entry, the rename not done)
        place.write_listing(&s, &listing("before")).unwrap();
        let next = Source { fetched: Some("2026-01-01T00:00:01Z".into()), ..s };
        place.stage_listing(&next, &listing("next")).unwrap();
        place.write(&SourcesFile { v: 1, sources: vec![next] }).unwrap();
        // (a change holds the lock, so the read carries nothing to the new folder)
        let held = place.lock().unwrap();
        let moved = place.read().unwrap().sources.remove(0);
        assert_eq!(moved.url, new);
        assert!(!place.has_listing(&moved), "not carried");
        assert_eq!(place.listing(&moved).content.as_deref(), Some("next"), "the one published last");
        drop(held);
        let moved = place.read().unwrap().sources.remove(0);
        assert!(place.has_listing(&moved), "carried");
        assert_eq!(place.listing(&moved).content.as_deref(), Some("next"));
    }

    #[test]
    fn a_revision_names_each_listing_by_its_digest() {
        let dir = crate::testing::Scratch::new("sources-revision-digest");
        let place = Place::new(dir.path());
        let s = Source {
            url: "https://h.example/o/r.git".into(),
            path: None,
            kind: Kind::Repo,
            name: "R".into(),
            key: None,
            follow_branch: false,
            fetched: None,
            error: None,
        };
        let revision = || offered_with_revision(&place, std::slice::from_ref(&s), b"").1;
        place.write_listing(&s, &Listing::default()).unwrap();
        let first = revision();
        // (the same listing, read again, is the same revision)
        place.write_listing(&s, &Listing::default()).unwrap();
        assert_eq!(revision(), first, "the same listing, the same revision");
        // (a changed listing is another revision)
        let changed = Listing { content: Some("a new release".into()), ..Listing::default() };
        place.write_listing(&s, &changed).unwrap();
        let second = revision();
        assert_ne!(second, first, "a changed listing is another revision");
        // (hashed as the listing, not the file's text: the same listing written with another layout is the same)
        std::fs::write(place.dir_of(&s).join(LISTING), serde_json::to_vec_pretty(&changed).unwrap()).unwrap();
        assert_eq!(revision(), second, "a listing's layout is not part of the revision");
    }

    #[test]
    fn one_change_to_the_sources_at_a_time_and_the_lock_is_freed() {
        let dir = crate::testing::Scratch::new("sources-lock");
        let place = Place::new(dir.path());
        let held = place.lock().unwrap();
        // (a second taker, a separate hold on the same lock file, is kept out while the first holds it)
        let busy = place.lock_within(std::time::Duration::from_millis(30)).unwrap_err();
        assert_eq!(busy.code, "busy", "{}", busy.text);
        drop(held);
        // (freed when the first is dropped: the next taker gets it, and the lock file is left in place)
        drop(place.lock().unwrap());
        assert!(place.root.join(LOCK).is_file());
    }

    #[test]
    fn a_refreshs_number_is_above_every_one_before_it() {
        let dir = crate::testing::Scratch::new("sources-number");
        let place = Place::new(dir.path());
        assert_eq!(place.lock().unwrap().number(0).unwrap(), 1, "the first, in a lock file just made");
        // (kept between two locks, and above the source's own)
        assert_eq!(place.lock().unwrap().number(0).unwrap(), 2);
        assert_eq!(place.lock().unwrap().number(41).unwrap(), 42);
        assert_eq!(place.lock().unwrap().number(7).unwrap(), 43);
        // (a lock file emptied or cut short, or no number's: above the source's own still)
        for text in ["", "4x", "not a number, and longer than one is written over"] {
            std::fs::write(place.root.join(LOCK), text).unwrap();
            assert_eq!(place.lock().unwrap().number(43).unwrap(), 44, "{text:?}");
            assert_eq!(place.lock().unwrap().number(0).unwrap(), 45, "{text:?}");
        }
    }

    #[test]
    fn a_read_takes_the_lock_when_it_can_and_goes_on_without_one_it_cannot() {
        let dir = crate::testing::Scratch::new("sources-read-lock");
        let place = Place::new(dir.path());
        assert!(place.lock_for_read().unwrap().is_some(), "a lock it can take");
        // (a lock file that can't be made -- here under a file -- is no reason to fail a read: it goes on without one)
        let file = dir.path().join("a-file");
        std::fs::write(&file, b"x").unwrap();
        assert!(Place::new(&file).lock_for_read().unwrap().is_none());
        // (a change going on is still waited for, then refused, as a change's own wait is)
        let held = place.lock().unwrap();
        let busy = place.lock_for_read_within(std::time::Duration::from_millis(30)).unwrap_err();
        assert_eq!(busy.code, "busy", "{}", busy.text);
        drop(held);
    }

    #[test]
    fn a_read_lock_is_shared_so_two_reads_go_at_once_and_a_change_waits() {
        let dir = crate::testing::Scratch::new("sources-read-shared");
        let place = Place::new(dir.path());
        let a = place.lock_for_read().unwrap();
        assert!(a.is_some());
        // (two reads at once: what they take is shared)
        let b = place.lock_for_read_within(std::time::Duration::from_millis(30));
        assert!(matches!(b, Ok(Some(_))), "a second read shares the lock: {b:?}");
        // (a change takes it alone: kept out while either read holds it)
        let busy = place.lock_within(std::time::Duration::from_millis(30)).unwrap_err();
        assert_eq!(busy.code, "busy", "{}", busy.text);
        drop((a, b));
        drop(place.lock().unwrap());
    }

    #[test]
    fn a_mod_of_the_older_format_is_told_so() {
        let files =
            |names: &[&str]| names.iter().map(|n| ((*n).to_owned(), Data::Bytes(b"{}".to_vec()))).collect::<Vec<_>>();
        let e = ModBundle::of(files(&["mod.json", "src/main.ts"])).expect_err("refused");
        assert_eq!(e.text, api::manifest::file::OLD_FORMAT);
        let e = ModBundle::of(files(&["src/main.ts"])).expect_err("refused");
        assert!(e.text.contains("no mod.toml at the mod's root"), "{}", e.text);
    }

    #[test]
    fn a_refused_package_leaves_no_scratch_folder() {
        let tmp = crate::testing::Scratch::new("package-refused");
        let net = crate::net::FakeNet::default();
        let url = "https://h/huge-1.0.0.lsmod";
        net.serve_sized(url, 0, Some(DOWNLOAD_MAX + 1));
        let watch = Watch::none();
        let scratch = tmp.path().join("fetch");
        let fetcher = Fetcher { net: &net, scratch: scratch.clone(), watch: &watch };
        let e = fetcher.fetch(&Origin::Package(url.into()), None, false, None).expect_err("refused");
        assert_eq!(e.code, "network", "{}", e.text);
        assert!(!scratch.exists(), "the scratch folder is left: {}", scratch.display());
    }

    #[test]
    fn times() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_795_000_000), "2026-11-18T11:06:40Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    }
}
