//! The source, browse and install operations ([`crate::ops`]): the one implementation the game's channel, `mod
//! serve` and the command line share. [`perform`] answers one, for its caller.
//!
//! The game is untrusted ([`Caller::Game`]): it may not add, remove or reorder sources, add a file, import, collect
//! the store, read another profile or remove from every profile; it installs and updates only by id, configured
//! source, version and content hash, all four given and all matching what the source lists. Every caller installs
//! from configured sources only: a URL is never fetched because a request named it.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use mod_store::{ModFiles as _, RecordFiles};
use serde_json::{Value, json};

use crate::compat;
use crate::cx::BuilderCx;
use crate::download::{DOWNLOAD_MAX, ScratchDir};
use crate::net::{Net, Watch};
use crate::ops::{
    BetaArgs, Caller, DetailsArgs, Event, GcArgs, IdArgs, InstalledArgs, Op, OpError, OrderArgs, PathArgs, Pick,
    PinArgs, RefreshArgs, RemoveArgs, Replace, SearchArgs, Sort, SourceAdd, SourceOrder, SourceUrl, SourcesArgs,
    TagsArgs,
};
use crate::profile::{self, Pin, Profile};
use crate::repo::{self, Release, RepoMod};
use crate::sources::{self, Fetcher, Kind, ModBundle, Origin, Place, Source};

/// What an operation runs with: the builder's context, the network, its request's id, where its events go and
/// whether it was cancelled.
pub struct Env<'a, 'c> {
    /// The builder's context.
    pub cx: &'a BuilderCx<'c>,
    /// The network.
    pub net: Rc<dyn Net>,
    /// The request's id (its events carry it).
    pub id: u64,
    /// Where its events go.
    pub events: &'a dyn Fn(Event),
    /// Whether it was cancelled.
    pub cancelled: &'a dyn Fn() -> bool,
}

impl Env<'_, '_> {
    fn progress(&self, text: &str, done: u64, total: u64) {
        (self.events)(Event::Progress { id: self.id, text: text.to_owned(), done, total });
    }

    fn check(&self) -> Result<(), OpError> {
        if (self.cancelled)() { Err(OpError::new("cancelled", "cancelled")) } else { Ok(()) }
    }

    fn place(&self) -> Place {
        Place::new(&self.cx.cache_dir)
    }

    fn profile_dir(&self) -> Result<PathBuf, OpError> {
        Ok(profile::dir_of(self.cx)?)
    }

    /// The store of source mods, under the builder's cache.
    fn store(&self) -> mod_store::Store {
        mod_store::Store::in_cache(&self.cx.cache_dir)
    }

    /// A fetch's tools, its progress reported as `text`.
    fn with_fetcher<T>(&self, text: &str, f: impl FnOnce(&Fetcher<'_>) -> T) -> T {
        self.with_fetcher_in(text, self.place().scratch(), f)
    }

    /// [`Self::with_fetcher`] with the scratch folder given.
    fn with_fetcher_in<T>(&self, text: &str, scratch: PathBuf, f: impl FnOnce(&Fetcher<'_>) -> T) -> T {
        let progress = |done, total| self.progress(text, done, total);
        let watch = Watch { cancelled: self.cancelled, progress: &progress };
        let fetcher = Fetcher { net: &*self.net, scratch, watch: &watch };
        f(&fetcher)
    }
}

/// The mods copied into the profile's `mods/` written into its list before the player's tools switch or move it
/// ([`crate::record_mods`]). What fails here is said by the op that follows, which reads the same file.
fn record_copied(env: &Env<'_, '_>) {
    if let Ok(dir) = env.profile_dir()
        && let Err(e) = crate::record_mods(&dir, &env.cx.cache_dir)
    {
        eprintln!("mods: the copied mods are not written into the list: {e}");
    }
}

/// The ops this module answers, for `caller`; `set_mods` and `request_trust` are the profile layer's.
pub fn perform(caller: Caller, op: Op, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let game = caller == Caller::Game;
    let not_game = |what: &str| -> Result<(), OpError> {
        if game { Err(OpError::refused(format!("the game may not {what}"))) } else { Ok(()) }
    };
    match op {
        Op::Sources(a) => sources_op(&a, env),
        Op::SourceAdd(a) => {
            not_game("add a source")?;
            source_add(&a, env)
        }
        Op::SourceRemove(a) => {
            not_game("remove a source")?;
            source_remove(&a, env)
        }
        Op::SourceOrder(a) => {
            not_game("reorder the sources")?;
            source_order(&a, env)
        }
        Op::Search(a) => search(&a, env),
        Op::Tags(a) => tags(&a, env),
        Op::SourceRefresh(a) => {
            not_game("refresh a source by itself")?;
            source_refresh(&a, env)
        }
        Op::Details(a) => details(&a, env),
        Op::Installed(a) => {
            if a.profile.is_some() {
                not_game("read another profile")?;
            }
            installed(&a, env)
        }
        Op::CheckUpdates(a) => check_updates(&a, env),
        Op::Install(p) => install_fresh(caller, &p, env, false),
        Op::Update(p) => {
            if let Some(v) = pinned_at(env, &p.id) {
                return Err(OpError::refused(format!(
                    "{} is pinned at {v} (mod unpin {} lets updates move it)",
                    p.id, p.id
                )));
            }
            install_fresh(caller, &p, env, true)
        }
        Op::Pin(a) => {
            not_game("pin a mod")?;
            pin(caller, &a, env)
        }
        Op::Enable(_) | Op::Disable(_) if caller == Caller::Game => {
            Err(OpError::refused("the game switches a mod on its Mods tab"))
        }
        Op::Order(a) => {
            not_game("move a mod")?;
            record_copied(env);
            order(&a, env)
        }
        Op::Enable(a) => {
            record_copied(env);
            switch(&a, true, env)
        }
        Op::Disable(a) => {
            record_copied(env);
            switch(&a, false, env)
        }
        Op::Unpin(a) => {
            not_game("unpin a mod")?;
            unpin(&a, env)
        }
        Op::Beta(a) => {
            not_game("choose a mod's betas")?;
            beta(&a, env)
        }
        Op::Remove(a) => {
            if a.all_profiles {
                not_game("remove a mod from other profiles")?;
            }
            remove(&a, env)
        }
        Op::AddFile(a) => {
            not_game("add a file")?;
            add_file(&a, env)
        }
        Op::Import(a) => {
            not_game("import mods")?;
            import(&a, env)
        }
        Op::StoreGc(a) => {
            not_game("collect the store")?;
            store_gc(&a, env)
        }
        Op::SaveProgress(a) => {
            not_game("read a save slot's progress (its own window reads the game)")?;
            crate::progress_ops::save_progress(&env.profile_dir()?, &crate::progress_ops::catalogue(env.cx)?, &a)
        }
        Op::SaveProgressMark(a) => {
            not_game("write a save")?;
            crate::progress_ops::save_progress_mark(&env.profile_dir()?, &crate::progress_ops::catalogue(env.cx)?, &a)
        }
        Op::Gamebanana(a) => {
            not_game("turn GameBanana on or off")?;
            gamebanana::switch(&a, env)
        }
        Op::GamebananaSearch(a) => {
            not_game("browse GameBanana")?;
            gamebanana::search(&a, env)
        }
        Op::GamebananaDetails(a) => {
            not_game("browse GameBanana")?;
            gamebanana::details(&a, env)
        }
        Op::GamebananaInstall(a) => {
            not_game("install from GameBanana")?;
            gamebanana::install(&a, env)
        }
        Op::GamebananaUpdates(_) => {
            not_game("look for GameBanana's updates")?;
            gamebanana::updates(env)
        }
        Op::GamebananaAdopt(a) => {
            not_game("record where a mod came from")?;
            gamebanana::adopt(&a, env)
        }
        Op::SetMods(_) | Op::RequestTrust(_) | Op::Resolve(_) => {
            Err(OpError::new("mod_tooling_missing", "the profile layer's op"))
        }
    }
}

impl Source {
    /// The source's name in ops and lists: its URL, with `?path=` for a single mod's folder in a repository.
    #[must_use]
    pub fn spec(&self) -> String {
        match &self.path {
            Some(p) => format!("{}?path={p}", self.url),
            None => self.url.clone(),
        }
    }
}

/// The configured source a request names, or `refused`: a URL that is not one is never fetched.
fn configured<'s>(list: &'s [Source], spec: &str) -> Result<&'s Source, OpError> {
    // (a default repo's former URL, a mod installed from it before it moved, is the repo at its URL now)
    let now = sources::moved(spec.trim_end_matches('/'), None);
    list.iter()
        .find(|s| s.spec() == spec || (s.path.is_none() && s.url == now))
        .ok_or_else(|| OpError::refused(format!("{spec}: not a configured source (`mod source add` adds one)")))
}

fn source_json(s: &Source, mods: usize) -> Value {
    json!({
        "url": s.spec(), "kind": s.kind.name(), "name": s.name, "key": s.key, "mods": mods,
        "follow_branch": s.follow_branch, "fetched": s.fetched, "error": s.error,
    })
}

fn sources_list(env: &Env<'_, '_>) -> Result<Value, OpError> {
    let place = env.place();
    // (the list and the listings under one lock: every count is of one list; a read that can't take it -- a read-only
    // cache -- goes on without it, as it did before)
    let _lock = place.lock_for_read()?;
    let list = place.read()?;
    Ok(Value::Array(list.sources.iter().map(|s| source_json(s, place.listing(s).mods.len())).collect()))
}

/// Fetches one source again: its listing replaced; a failure kept in its `error` (the listing before it stays).
/// A note when an `.lsmod`'s content changed.
///
/// The download runs with no lock held. What it found is written under the sources' lock, into `sources.json` as it
/// is then: a source added, removed or moved meanwhile is kept, only this source's entry is changed, and one removed
/// meanwhile is not written back (its listing neither).
///
/// Each refresh takes a number as it starts, and so does an add ([`source_add`]); its listing keeps it: of two of them
/// on a source the one that started later is the one published, whichever finishes first.
pub(crate) fn refresh_one(s: &mut Source, env: &Env<'_, '_>) -> Result<Option<String>, OpError> {
    let place = env.place();
    // (the entry, its listing and this refresh's number as they are now, together: `s` may have been read long ago,
    // before the downloads of the sources ahead of it)
    let (before, number) = {
        let lock = place.lock()?;
        let Some(now) = place.read()?.sources.into_iter().find(|x| x.spec() == s.spec()) else {
            // (removed meanwhile: there is nothing to refresh)
            return Ok(None);
        };
        *s = now;
        let before = place.listing(s);
        let number = lock.number(before.refresh)?;
        (before, number)
    };
    let origin = sources::origin(&s.url, s.path.as_deref())?;
    // (a default repo's key is the built-in one, whatever the file says)
    let key = sources::built_in_key(&s.url, s.path.as_deref()).or_else(|| s.key.clone());
    let got = env.with_fetcher(&format!("fetching {}", s.spec()), |f| {
        f.fetch(&origin, key.as_deref(), s.follow_branch, Some(&before))
    });
    let found = match got {
        Ok(found) if found.kind != s.kind => Err(OpError::new(
            "failed",
            format!("it is a {} now, not a {}: remove it and add it again", found.kind.name(), s.kind.name()),
        )),
        other => other,
    };
    if matches!(&found, Err(e) if e.code == "cancelled") {
        return found.map(|_| None);
    }
    let _lock = place.lock()?;
    // (cancelled while it waited for the lock: nothing is published)
    env.check()?;
    let mut list = place.read()?;
    let Some(i) = list.sources.iter().position(|x| x.spec() == s.spec()) else {
        // (removed while it was downloaded: nothing of it is written back)
        return Ok(None);
    };
    let now_key = sources::built_in_key(&list.sources[i].url, list.sources[i].path.as_deref())
        .or_else(|| list.sources[i].key.clone());
    if list.sources[i].follow_branch != s.follow_branch || now_key != key {
        // (its key or follow_branch changed while it was downloaded -- switched, or removed and added again: what was
        // fetched is not of the source as it is now, so nothing is written and the next refresh fetches it again)
        return Ok(None);
    }
    // (another refresh of it was published while this one downloaded -- a second builder's, or the running game's
    // channel's. Started before this one, what it fetched is the older, and this one's is written over it; started
    // after it, or by a program that gives no number, its is the newer, and stays. A failure has nothing to publish:
    // it is dropped for either. Another's failure wrote an error alone, which this success is written over: kept, it
    // stays in the entry with a time, and `fetch_new` never tries it again)
    let now = place.listing(&list.sources[i]);
    let at = &list.sources[i];
    let changed = now != before
        || at.fetched != s.fetched
        || at.name != s.name
        || at.kind != s.kind
        || (found.is_err() && at.error != s.error);
    let over_older = found.is_ok() && before.refresh < now.refresh && now.refresh < number;
    if changed && !over_older {
        return Ok(None);
    }
    match found {
        Ok(mut found) => {
            found.listing.refresh = number;
            let note = match (&before.content, &found.listing.content) {
                (Some(a), Some(b)) if a != b => Some(format!("{}: its content changed (a new release)", s.spec())),
                _ => None,
            };
            let was = list.sources[i].clone();
            let fetched = Some(sources::now_after(was.fetched.as_deref()));
            let at = Source { name: found.name, fetched, error: None, ..was.clone() };
            // (a listing that can't be written is this source's failure, as a fetch's: kept in its error, and a search
            // that fetched it in passing goes on with the others)
            if let Err(e) = place.stage_listing(&at, &found.listing) {
                s.error = Some(format!("{}: {}", e.code, e.text));
                list.sources[i] = Source { error: s.error.clone(), ..was };
                place.write(&list)?;
                return Ok(None);
            }
            list.sources[i] = at.clone();
            place.publish(&list, &at)?;
            *s = at;
            Ok(note)
        }
        Err(e) => {
            list.sources[i].error = Some(format!("{}: {}", e.code, e.text));
            place.write(&list)?;
            // (one with no listing gets the one it showed (empty), and is not fetched again at every command; never
            // over one another builder wrote meanwhile. After its error: stopped between the two, it is fetched again,
            // never left empty with nothing to say why)
            place.write_listing_if_none(&list.sources[i], &before);
            s.error = list.sources[i].error.clone();
            Ok(None)
        }
    }
}

pub(crate) fn refresh_all(env: &Env<'_, '_>) -> Result<Vec<String>, OpError> {
    let place = env.place();
    let mut list = place.read()?;
    let mut notes = Vec::new();
    for s in &mut list.sources {
        env.check()?;
        notes.extend(refresh_one(s, env)?);
    }
    Ok(notes)
}

/// Fetches the sources never fetched (a default repo, added without a fetch), once: a failure is kept in its
/// `error`, as a refresh's.
pub(crate) fn fetch_new(env: &Env<'_, '_>) -> Result<(), OpError> {
    let place = env.place();
    let mut list = place.read()?;
    // (never fetched, or its listing not there: one from before this builder's format, or one removed, whatever
    // failed before; a fetch that fails leaves an empty listing, so it is tried once, not at every command)
    let new = |s: &Source| (s.fetched.is_none() && s.error.is_none()) || !place.has_listing(s);
    if !list.sources.iter().any(new) {
        return Ok(());
    }
    // (a cache whose lock can't be taken -- a read-only one, a filesystem without locks -- keeps nothing of a fetch: they
    // stay not fetched, and the read this is for goes on with the others)
    match place.lock() {
        Err(e) if e.code == "failed" => return Ok(()),
        taken => drop(taken?),
    }
    for s in list.sources.iter_mut().filter(|s| new(s)) {
        env.check()?;
        refresh_one(s, env)?;
    }
    Ok(())
}

fn sources_op(a: &SourcesArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    if a.refresh {
        refresh_all(env)?;
    } else {
        fetch_new(env)?;
    }
    sources_list(env)
}

fn source_add(a: &SourceAdd, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let mut origin = sources::origin(&a.url, a.path.as_deref())?;
    let (url, path) = match &origin {
        Origin::Git { url, path } => (url.clone(), path.clone()),
        Origin::RepoFile(u) | Origin::Package(u) => (u.clone(), None),
    };
    // (a default repo's former URL adds the repo at its URL now)
    let now = sources::moved(&url, path.as_deref());
    if now != url {
        origin = sources::origin(&now, None)?;
    }
    let url = now;
    if let Some(k) = &a.accept_key
        && !repo::key_ok(k)
    {
        return Err(OpError::new("bad_args", "accept_key is not an Ed25519 public key in base64"));
    }
    let place = env.place();
    // (the list before the download, for a quick refusal; read again under the lock before it is changed)
    {
        let list = place.read()?;
        if !list.sources.iter().any(|s| s.url == url && s.path == path) && list.sources.len() >= sources::SOURCES_MAX {
            return Err(OpError::new("failed", format!("{} sources at most", sources::SOURCES_MAX)));
        }
    }
    // (the key it is checked with: a default repo's, built in; the one the player accepts now; or, adding, the
    // index's own, shown for the player to accept)
    let built_in = sources::built_in_key(&url, path.as_deref());
    if let (Some(our), Some(k)) = (&built_in, &a.accept_key)
        && our != k
    {
        return Err(OpError::refused(format!("{url}: its key is built in")));
    }
    let key = built_in.or_else(|| a.accept_key.clone());
    let follow = a.follow_branch;
    // (an add takes its number as it starts, as a refresh does, with the key and `follow_branch` the source has then. A
    // call that only says what the source is takes no lock)
    let (started, was) = if a.yes {
        let lock = place.lock()?;
        let at = place.read()?.sources.into_iter().find(|s| s.url == url && s.path == path);
        let number = lock.number(at.as_ref().map_or(0, |s| place.listing(s).refresh))?;
        (number, at.map(|s| (s.key, s.follow_branch)))
    } else {
        (0, None)
    };
    let mut found =
        env.with_fetcher(&format!("fetching {}", a.url), |f| f.fetch(&origin, key.as_deref(), follow, None))?;
    let mods: Vec<&str> = found.listing.mods.iter().map(|m| m.id.as_str()).collect();
    let mut source = Source {
        url,
        path,
        kind: found.kind,
        name: found.name.clone(),
        key: found.key.clone(),
        follow_branch: follow && found.kind == Kind::Mod,
        fetched: Some(sources::now()),
        error: None,
    };
    let mut out = json!({
        "url": source.spec(), "kind": found.kind.name(), "name": found.name, "key": found.key, "mods": mods,
        "from_repo": found.kind == Kind::Repo, "added": false,
    });
    if !a.yes {
        return Ok(out);
    }
    // (cancelled while the source was read: nothing of it is kept)
    env.check()?;
    // (the list read again under the lock: one changed meanwhile -- added, removed, moved -- is kept)
    let lock = place.lock()?;
    // (cancelled while it waited for the lock: nothing is added)
    env.check()?;
    let mut list = place.read()?;
    if !list.sources.iter().any(|s| s.url == source.url && s.path == source.path)
        && list.sources.len() >= sources::SOURCES_MAX
    {
        return Err(OpError::new("failed", format!("{} sources at most", sources::SOURCES_MAX)));
    }
    let mut number = started;
    if let Some(i) = list.sources.iter().position(|s| s.url == source.url && s.path == source.path) {
        let old = &list.sources[i];
        if old.kind == Kind::Repo && old.key == found.key && a.follow_branch == old.follow_branch {
            return Err(OpError::new("failed", format!("{} is a source already", source.spec())));
        }
        let now = place.listing(old);
        if old.key != source.key || old.follow_branch != source.follow_branch {
            if was != Some((old.key.clone(), old.follow_branch)) {
                // (another add accepted a key or switched the branch while this one downloaded: that stays, and the
                // player is asked again)
                let text = format!("{}: its key or follow_branch was changed meanwhile: try again", source.spec());
                return Err(OpError::new("busy", text));
            }
            // (a new key accepted, or follow the branch switched: above every refresh going on)
            number = lock.number(now.refresh)?;
        } else if now.refresh > started {
            // (the source as it was, and what started after this add is published already: that stays)
            out["kind"] = old.kind.name().into();
            out["name"] = old.name.clone().into();
            out["from_repo"] = Value::Bool(old.kind == Kind::Repo);
            out["mods"] = now.mods.into_iter().map(|m| m.id).collect();
            out["added"] = Value::Bool(true);
            return Ok(out);
        }
        source.fetched = Some(sources::now_after(old.fetched.as_deref()));
        list.sources[i] = source.clone();
    } else {
        list.sources.push(source.clone());
    }
    found.listing.refresh = number;
    place.stage_listing(&source, &found.listing)?;
    place.publish(&list, &source)?;
    out["added"] = Value::Bool(true);
    Ok(out)
}

fn source_remove(a: &SourceUrl, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let place = env.place();
    // (the listing's folder is removed under the same lock: a source added again meanwhile is never left without its
    // listing)
    let _lock = place.lock()?;
    // (cancelled while it waited for the lock: nothing is removed)
    env.check()?;
    let mut list = place.read()?;
    let s = configured(&list.sources, &a.url)
        .map_err(|_| OpError::new("not_found", format!("{}: no such source", a.url)))?;
    let (spec, dir) = (s.spec(), place.dir_of(s));
    list.sources.retain(|s| s.spec() != spec);
    place.write(&list)?;
    let _ = std::fs::remove_dir_all(dir);
    Ok(json!({}))
}

fn source_order(a: &SourceOrder, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let place = env.place();
    {
        let _lock = place.lock()?;
        // (cancelled while it waited for the lock: no order is written)
        env.check()?;
        let mut list = place.read()?;
        let mut ordered = Vec::with_capacity(list.sources.len());
        for u in &a.urls {
            let s =
                configured(&list.sources, u).map_err(|_| OpError::new("bad_args", format!("{u}: no such source")))?;
            if ordered.iter().any(|o: &Source| o.spec() == s.spec()) {
                return Err(OpError::new("bad_args", format!("{u} twice")));
            }
            ordered.push(s.clone());
        }
        if ordered.len() != list.sources.len() {
            return Err(OpError::new("bad_args", "name every source once"));
        }
        list.sources = ordered;
        place.write(&list)?;
    }
    sources_list(env)
}

/// The profile's mods, or none when there is no profile (browsing still works without one).
fn entries_or_none(env: &Env<'_, '_>) -> Vec<profile::Entry> {
    env.profile_dir().and_then(|d| Ok(Profile::read(&d)?.mods().to_vec())).unwrap_or_default()
}

/// The version a profile pins of `id`, when it is a source mod's.
fn pinned(entries: &[profile::Entry], id: &str) -> Option<(String, String)> {
    entries.iter().find(|e| e.id() == id).and_then(|e| match e.pin() {
        Some(Pin::Source { version, hash }) => Some((version, hash)),
        _ => None,
    })
}

fn media(env: &Env<'_, '_>, url: Option<&str>) -> Value {
    let Some(url) = url else { return Value::Null };
    let watch = Watch { cancelled: env.cancelled, progress: &|_, _| {} };
    crate::media::local(&*env.net, &env.cx.cache_dir, url, &watch)
        .map_or(Value::Null, |p| Value::String(p.to_string_lossy().into_owned()))
}

/// How well a mod matches the words (0: not at all): each word must be in its id, name, tags or summary.
fn relevance(m: &RepoMod, text: &str) -> u32 {
    let name = m.name.as_deref().unwrap_or(&m.id).to_lowercase();
    let id = m.id.to_lowercase();
    let summary = m.summary.as_deref().unwrap_or("").to_lowercase();
    let mut score = 0;
    for w in text.split_whitespace().map(str::to_lowercase) {
        score += if name == w || id == w || id.rsplit('/').next() == Some(w.as_str()) {
            8
        } else if name.starts_with(&w) || id.contains(&w) {
            4
        } else if name.contains(&w) {
            3
        } else if m.tags.iter().any(|t| t.to_lowercase() == w) {
            2
        } else if summary.contains(&w) {
            1
        } else {
            return 0;
        };
    }
    score.max(1)
}

fn tags(a: &TagsArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    use std::collections::BTreeMap;
    let place = env.place();
    let list = place.read()?;
    let only = a.source.as_deref().map(|s| configured(&list.sources, s).map(Source::spec)).transpose()?;
    let (mut tags, mut categories) = (BTreeMap::<String, u64>::new(), BTreeMap::<String, u64>::new());
    for o in sources::offered(&place, &list.sources) {
        if only.as_deref().is_some_and(|u| o.source.spec() != u) {
            continue;
        }
        for t in &o.m.tags {
            *tags.entry(t.to_lowercase()).or_default() += 1;
        }
        for c in &o.m.categories {
            *categories.entry(c.to_lowercase()).or_default() += 1;
        }
    }
    let list = |m: BTreeMap<String, u64>| {
        m.into_iter().map(|(name, mods)| json!({"name": name, "mods": mods})).collect::<Vec<_>>()
    };
    Ok(json!({"tags": list(tags), "categories": list(categories)}))
}

fn source_refresh(a: &RefreshArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let place = env.place();
    let mut list = place.read()?;
    let spec = a.url.as_deref().map(|u| configured(&list.sources, u).map(Source::spec)).transpose()?;
    let mut notes = Vec::new();
    for s in &mut list.sources {
        if spec.as_deref().is_some_and(|u| s.spec() != u) {
            continue;
        }
        env.check()?;
        notes.extend(refresh_one(s, env)?);
    }
    let mut out = sources_list(env)?;
    if let (Some(u), Value::Array(all)) = (&spec, &mut out) {
        all.retain(|s| s["url"].as_str() == Some(u.as_str()));
    }
    Ok(out)
}

/// What a search's results depend on besides the sources: the player's beta preferences and what loads here. They
/// name the revision too, so a caller paging can tell when one of them changed between two pages.
fn revision_extra(betas: &compat::Betas, here: &compat::Here) -> Vec<u8> {
    // (every field by name: one added to `Here` does not build until it is here too)
    let compat::Here { longshot, nightly, api, game_build, features } = here;
    let mut text = serde_json::to_vec(betas).unwrap_or_default();
    text.extend_from_slice(format!("\n{longshot}\n{nightly:?}\n{}.{}\n", api.0, api.1).as_bytes());
    text.extend_from_slice(game_build.as_deref().unwrap_or("").as_bytes());
    text.push(b'\n');
    for f in features {
        text.extend_from_slice(f.as_bytes());
        text.push(b'\n');
    }
    text
}

fn search(a: &SearchArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    fetch_new(env)?;
    let place = env.place();
    let (here, betas) = (compat::Here::of(env.cx), compat::Betas::read(&place));
    let extra = revision_extra(&betas, &here);
    // (the list and every listing read under the sources' lock: a page is of one list, and the revision names it, so a
    // caller reading page by page can tell when a refresh changed the list between two of them; a read that can't take
    // the lock -- a read-only cache -- goes on without it)
    let (list, offered, revision) = {
        let _lock = place.lock_for_read()?;
        let list = place.read()?;
        let (offered, revision) = sources::offered_with_revision(&place, &list.sources, &extra);
        (list, offered, revision)
    };
    let only = a.source.as_deref().map(|s| configured(&list.sources, s).map(Source::spec)).transpose()?;
    // (the text first, then one pick for each mod it matched, kept for the filters and the page)
    let mut hits: Vec<Hit> = offered
        .into_iter()
        .filter(|o| only.as_deref().is_none_or(|u| o.source.spec() == u))
        .filter(|o| a.tags.iter().all(|t| o.m.tags.iter().any(|x| x.eq_ignore_ascii_case(t))))
        .filter_map(|o| {
            let r = if a.text.trim().is_empty() { 1 } else { relevance(&o.m, &a.text) };
            (r > 0).then_some((r, o))
        })
        .map(|(r, o)| {
            let beta = betas.of(&o.m.id);
            let p = compat::pick(&o.m, &o.source, &here, beta);
            let (latest, held) = (p.release.cloned(), p.held.map(|(r, h)| (r.clone(), h)));
            Hit { r, o, beta, latest, held }
        })
        .filter(|h| a.include_unsafe || !h.shown().is_some_and(crate::tier::is_unsafe))
        // (what fits: a release that loads here, unless its API is known to be another; one that names no minor stays,
        // as a content-only mod names no API and loads on every one)
        .filter(|h| !a.fits || h.latest.as_ref().is_some_and(|r| repo::fits(r) != Some(false)))
        .collect();
    let name = |h: &Hit| h.o.m.name.clone().unwrap_or_else(|| h.o.m.id.clone()).to_lowercase();
    match a.sort {
        Sort::Relevance => hits.sort_by(|x, y| y.r.cmp(&x.r).then_with(|| name(x).cmp(&name(y)))),
        Sort::Name => hits.sort_by_key(name),
        Sort::Updated => {
            hits.sort_by(|x, y| y.o.m.updated.cmp(&x.o.m.updated).then_with(|| name(x).cmp(&name(y))));
        }
    }
    let per = match a.per_page {
        0 => 50,
        n => n.min(100),
    } as usize;
    let total = hits.len();
    let entries = entries_or_none(env);
    let store = env.store();
    let page: Vec<Value> = hits
        .iter()
        .skip((a.page as usize).saturating_mul(per))
        .take(per)
        .map(|h| {
            let (o, beta, latest) = (&h.o, h.beta, h.latest.as_ref());
            // (the tier, fit and licence of the release shown: the one an install takes, else the one held back)
            let shown = h.shown();
            let have = entries.iter().find(|e| e.id() == o.m.id).map(|e| match e.pin() {
                Some(Pin::Source { version, .. }) => Value::String(version),
                _ => Value::String("manual".into()),
            });
            // (the index's icon, else the installed copy's own: the version and content hash the profile pins)
            let icon = Some(media(env, o.m.icon.as_deref())).filter(|i| !i.is_null()).or_else(|| {
                let (v, hash) = pinned(&entries, &o.m.id)?;
                let copy = stored_copy(&store, &o.m.id, &v, &hash)?;
                let man = copy_file(&copy, api::manifest::file::NAME).and_then(|b| api::manifest::file::to_value(&b).ok())?;
                Some(listing_paths(&man, stored_listing_file(&copy))["icon"].clone()).filter(|i| !i.is_null())
            });
            json!({
                "id": o.m.id, "name": o.m.name.as_deref().unwrap_or(&o.m.id), "summary": o.m.summary,
                "description": o.m.description, "source_code": o.m.source_code, "tags": o.m.tags, "icon": icon, "source": o.source.spec(),
                "from_repo": o.source.kind == Kind::Repo,
                "latest": latest.map(|r| json!({"version": r.version, "api": r.api, "sha256": r.sha256, "size": r.size,
                                                "prerelease": r.prerelease})),
                "held": held_json(h.held.as_ref().map(|(r, w)| (r, w))), "beta": beta,
                "risk": shown.map(|r| crate::tier::of(r).0), "unsafe": shown.is_some_and(crate::tier::is_unsafe),
                "replaces_game_files": shown.is_some_and(|r| r.replaces_game_files),
                "fits": shown.and_then(repo::fits),
                "licence": shown.and_then(|r| r.licence.clone()), "categories": o.m.categories,
                "installed": have, "clash": o.clash,
            })
        })
        .collect();
    Ok(json!({"total": total, "page": a.page, "revision": revision, "mods": page}))
}

/// A mod `search` matched: its relevance, its offer, and its pick (picked once, for the filters and the page).
struct Hit {
    r: u32,
    o: sources::Offered,
    beta: bool,
    latest: Option<Release>,
    held: Option<(Release, compat::Held)>,
}

impl Hit {
    /// The release shown: the one an install takes, else the newest held back.
    fn shown(&self) -> Option<&Release> {
        self.latest.as_ref().or(self.held.as_ref().map(|(r, _)| r))
    }
}

/// The mod `id` from the source named (configured) or the first by the player's order, with the other sources
/// that list it.
fn find(env: &Env<'_, '_>, id: &str, source: Option<&str>) -> Result<sources::Offered, OpError> {
    let place = env.place();
    let list = place.read()?;
    let spec = source.map(|s| configured(&list.sources, s).map(Source::spec)).transpose()?;
    let mut found: Option<sources::Offered> = None;
    let mut others = Vec::new();
    for s in &list.sources {
        let Some(m) = place.listing(s).mods.into_iter().find(|m| m.id == id) else { continue };
        if found.is_none() && spec.as_deref().is_none_or(|u| s.spec() == u) {
            found = Some(sources::Offered { source: s.clone(), m, clash: Vec::new() });
        } else {
            others.push(s.spec());
        }
    }
    let mut o = found.ok_or_else(|| OpError::new("not_found", format!("{id}: no configured source offers it")))?;
    o.clash = others;
    Ok(o)
}

/// The packages a mod vendored, as `mod vendor` records them (`vendor/longshot-vendor.json`: `{"packages": [...]}` or a
/// list), each `{name, version, licence, sha256}`.
fn vendored(bytes: Option<Vec<u8>>) -> Vec<Value> {
    let Some(v) = bytes.and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return Vec::new() };
    let list = v.get("packages").cloned().unwrap_or(v);
    list.as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    json!({"name": p.get("name"), "version": p.get("version"),
                           "licence": p.get("licence").or_else(|| p.get("license")), "sha256": p.get("sha256")})
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A file of a stored version, at most `max` bytes.
fn stored_file(store: &mod_store::Store, id: &str, version: &str, rel: &str, max: u64) -> Option<Vec<u8>> {
    let files = store.open(id, version).ok()?;
    if !files.has(rel) {
        return None;
    }
    files.read(rel, max).ok()
}

/// A stored version's files, as the loader opens a pin (`Store::check_pin`): when the store holds `version` of `id`
/// whole, with the content hash `hash` (a pin's, or the release's the index gives), never another copy of the same
/// version. Its record is read once, and every file of the answer is read through it.
pub(crate) fn stored_copy(store: &mod_store::Store, id: &str, version: &str, hash: &str) -> Option<RecordFiles> {
    match store.check_pin(id, version, hash).ok()? {
        mod_store::PinState::Ready(record) => RecordFiles::new(record, store.blobs().clone()).ok(),
        _ => None,
    }
}

/// A file of a stored copy, of at most 1 MiB (the manifest, the readme, the vendor file).
fn copy_file(files: &RecordFiles, rel: &str) -> Option<Vec<u8>> {
    files.has(rel).then(|| files.read(rel, 1 << 20).ok()).flatten()
}

/// A stored copy's listing files for [`listing_paths`]: a file's blob and its first bytes.
pub(crate) fn stored_listing_file(files: &RecordFiles) -> impl Fn(&str, u64) -> Option<(PathBuf, Vec<u8>)> + '_ {
    move |rel, limit| {
        if !files.has(rel) {
            return None;
        }
        Some((files.disk_path(rel).ok()?, files.read(rel, limit).ok()?))
    }
}

/// A copy's listing (docs/modding/manifest.md#the-mods-listing) as absolute paths of its files: `{"icon", "images",
/// "long_description"}`, `null` (`[]`) for what it does not have. `manifest` is its `mod.toml` as JSON; `file` gives a
/// file's path and its bytes, read up to a limit (`None`: not there, or not one to hand out). Each file is judged as
/// `mod check` judges it ([`api::manifest::listing`]) whether or not the mod was checked: one that fails is left out.
pub(crate) fn listing_paths(manifest: &Value, file: impl Fn(&str, u64) -> Option<(PathBuf, Vec<u8>)>) -> Value {
    use api::manifest::listing as l;
    // (one byte over the limit read: a file longer than it fails its check)
    let judged = |rel: &str, limit: u64, ok: &dyn Fn(&[u8]) -> bool| {
        let (path, bytes) = file(rel, limit + 1)?;
        ok(&bytes).then(|| std::path::absolute(&path).ok()).flatten().map(|p| p.to_string_lossy().into_owned())
    };
    let picture = |rel: &str| judged(rel, l::IMAGE_BYTES_MAX, &|b| l::check_picture(b).is_ok());
    let images: Vec<String> = manifest
        .get("images")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter_map(picture).collect())
        .unwrap_or_default();
    json!({
        "icon": manifest.get("icon").and_then(Value::as_str).and_then(picture),
        "images": images,
        "long_description": manifest.get("longDescription").and_then(Value::as_str)
            .and_then(|rel| judged(rel, l::LONG_DESCRIPTION_MAX, &|b| l::check_long_description(b).is_ok())),
    })
}

fn details(a: &DetailsArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    // (a source with no listing yet, one from before this builder's format: fetched, as search and install do)
    fetch_new(env)?;
    let o = find(env, &a.id, a.source.as_deref())?;
    let store = env.store();
    // (what is known of its files: the copy the profile pins, else the newest release the store holds, each by its
    // content hash too: a store record of the same version with other files is not it)
    let copy = pinned(&entries_or_none(env), &a.id)
        .and_then(|(v, hash)| stored_copy(&store, &a.id, &v, &hash))
        .or_else(|| o.m.releases.iter().find_map(|r| stored_copy(&store, &a.id, &r.version, &r.sha256)));
    let file = |rel: &str| copy.as_ref().and_then(|f| copy_file(f, rel));
    let manifest: Value =
        file(api::manifest::file::NAME).and_then(|b| api::manifest::file::to_value(&b).ok()).unwrap_or(Value::Null);
    let readme = file("README.md").map(|b| String::from_utf8_lossy(&b).into_owned());
    let vendored = vendored(file("vendor/longshot-vendor.json"));
    let mut licences: Vec<Value> = manifest.get("license").cloned().into_iter().collect();
    let (here, beta) = (compat::Here::of(env.cx), compat::Betas::read(&env.place()).of(&a.id));
    let picked = compat::pick(&o.m, &o.source, &here, beta);
    if let Some(l) = picked.release.and_then(|r| r.licence.clone()).map(Value::String)
        && !licences.contains(&l)
    {
        licences.push(l);
    }
    for v in &vendored {
        if let Some(l) = v.get("licence").filter(|l| !l.is_null() && !licences.contains(l)) {
            licences.push(l.clone());
        }
    }
    let versions: Vec<Value> =
        o.m.releases
            .iter()
            .map(|r| {
                let held = here.check(r).err();
                json!({"version": r.version, "api": r.api, "sha256": r.sha256, "size": r.size,
                   "permissions": r.permissions, "git": r.git, "files": r.files, "prerelease": r.prerelease,
                   "dependencies": r.dependencies, "api_minor": r.api_minor, "fits": repo::fits(r),
                   "requires": r.requires, "min_nightly": r.min_nightly, "game_builds": r.game_builds,
                   "loads": held.is_none(), "why": held.map(|h| h.text),
                   "licence": r.licence, "withdrawn": r.withdrawn,
                   "risk": crate::tier::of(r).0, "unsafe": crate::tier::is_unsafe(r),
                   "replaces_game_files": r.replaces_game_files})
            })
            .collect();
    let screenshots: Vec<Value> =
        o.m.screenshots.iter().map(|u| media(env, Some(u))).filter(|v| !v.is_null()).collect();
    let newest = picked.release;
    // (the tier and fit of the release shown: the one an install takes, else the one held back)
    let shown = newest.or(picked.held.as_ref().map(|(r, _)| *r));
    let own = copy
        .as_ref()
        .map_or_else(|| listing_paths(&Value::Null, |_, _| None), |f| listing_paths(&manifest, stored_listing_file(f)));
    // (the index's icon first: a submission can override the mod's own)
    let icon = Some(media(env, o.m.icon.as_deref())).filter(|i| !i.is_null()).unwrap_or_else(|| own["icon"].clone());
    Ok(json!({
        "id": o.m.id, "name": o.m.name.as_deref().unwrap_or(&o.m.id), "summary": o.m.summary,
        "description": o.m.description, "source_code": o.m.source_code, "manifest": manifest, "readme": readme, "icon": icon, "screenshots": screenshots,
        "images": own["images"], "long_description": own["long_description"],
        "source": o.source.spec(), "from_repo": o.source.kind == Kind::Repo, "licences": licences,
        "vendored": vendored, "versions": versions, "clash": o.clash,
        "risk": shown.map(|r| crate::tier::of(r).0), "unsafe": shown.is_some_and(crate::tier::is_unsafe),
        "replaces_game_files": shown.is_some_and(|r| r.replaces_game_files),
        "fits": shown.and_then(repo::fits),
        "latest": newest.map(|r| json!({"version": r.version, "sha256": r.sha256, "size": r.size,
                                        "prerelease": r.prerelease})),
        "held": held_json(picked.held.as_ref().map(|(r, h)| (*r, h))), "beta": beta,
        "game_api": api::bindings::API_VERSION,
        "categories": o.m.categories,
    }))
}

/// Whether `to` is another release than the installed `version` (`hash`) worth offering: a newer version, the same
/// version with other content (a single `.lsmod` whose content changed), or a followed branch's other commit
/// (`follow`: the source follows its branch).
fn is_update(version: &str, hash: &str, to: &Release, follow: bool) -> bool {
    let v = |s: &str| api::manifest::Version::parse(s.split('-').next().unwrap_or(s), false);
    to.sha256 != hash && ((follow && to.prerelease) || to.version == version || v(&to.version) > v(version))
}

/// A pick's release held back, as the ops give it: `{version, prerelease, code, why}` (`code` the loader's reason:
/// `api`, `longshot`, `game-build`, `feature`), or null.
fn held_json(held: Option<(&Release, &compat::Held)>) -> Value {
    held.map_or(
        Value::Null,
        |(r, h)| json!({"version": r.version, "prerelease": r.prerelease, "code": h.reason.code(), "why": h.text}),
    )
}

/// `beta`: the player's choice to get mod `id`'s betas, kept by the builder for every profile.
fn beta(a: &BetaArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    if !api::manifest::id_valid(&a.id) {
        return Err(OpError::new("bad_args", format!("{}: not a mod's id (owner/name)", a.id)));
    }
    let changed = compat::Betas::set(&env.place(), &a.id, a.on)?;
    Ok(json!({"id": a.id, "beta": a.on, "changed": changed}))
}

/// The version a mod is pinned at in the profile, when the player pinned it.
fn pinned_at(env: &Env<'_, '_>, id: &str) -> Option<String> {
    entries_or_none(env).into_iter().find(|e| e.id() == id && e.pinned()).and_then(|e| match e.pin() {
        Some(Pin::Source { version, .. }) => Some(version),
        _ => None,
    })
}

fn pin(caller: Caller, a: &PinArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    let at = Profile::read(&dir)?.entry(&a.id).and_then(profile::Entry::pin);
    let moved = match at {
        Some(Pin::Source { version, .. }) if version == a.version => None,
        Some(Pin::Source { .. }) => {
            let p =
                Pick { id: a.id.clone(), source: None, version: Some(a.version.clone()), sha256: None, plan: false };
            Some(install(caller, &p, env, true)?)
        }
        Some(Pin::Manual { .. }) => {
            return Err(OpError::new("failed", format!("{}: a mod of the profile's own folder has no versions", a.id)));
        }
        None => return Err(OpError::new("not_found", format!("{}: not installed", a.id))),
    };
    profile::edit(&dir, |p| {
        if let Some(e) = p.entry_mut(&a.id) {
            e.set_pinned(true);
        }
        Ok(())
    })?;
    Ok(json!({"id": a.id, "pinned": a.version, "moved": moved}))
}

/// Whether an id is a system mod's (they stay first, in their place, as the Mods tab keeps them).
fn is_system(id: &str) -> bool {
    id.starts_with("system/")
}

/// Whether the profile's entry is of a mod that asks to load last (`"order": "last"`).
fn loads_last(env: &Env<'_, '_>, dir: &Path, e: &profile::Entry) -> bool {
    profile::files_of(env.cx, dir, e).ok().and_then(|f| profile::manifest_of(&f).ok()).is_some_and(|m| m.loads_last)
}

/// A mod moved in the load order, in place under the profile's edit lock: `{id, from, to, order}` (places from 1,
/// `order` the ids as they now are). A system mod is not moved, and nothing goes before one. The mods that ask to load
/// last are put below the others first, and a move stays on its side of that line.
fn order(a: &OrderArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    if usize::from(a.up) + usize::from(a.down) + usize::from(a.to.is_some()) != 1 {
        return Err(OpError::new("bad_args", "order takes one of up, down, to"));
    }
    if is_system(&a.id) {
        return Err(OpError::new("system_mod", format!("{}: a system mod stays in its place", a.id)));
    }
    let dir = env.profile_dir()?;
    let last: Vec<String> = profile::Profile::read(&dir)
        .map(|p| p.mods().iter().filter(|e| loads_last(env, &dir, e)).map(profile::Entry::id).collect())
        .unwrap_or_default();
    let (from, to, ids) = profile::edit(&dir, |p| {
        let mut list: Vec<(String, bool)> = p.mods().iter().map(|e| (e.id(), e.on())).collect();
        list.sort_by_key(|(id, _)| last.contains(id));
        let from = list
            .iter()
            .position(|(id, _)| *id == a.id)
            .ok_or_else(|| profile::ProfileError::NotFound(format!("{}: not installed", a.id)))?;
        let first = list.iter().take_while(|(id, _)| is_system(id)).count();
        let behind = list.iter().filter(|(id, _)| last.contains(id)).count();
        // (the places on the mod's side of the line)
        let (first, end) = if last.contains(&a.id) {
            (list.len() - behind, list.len() - 1)
        } else {
            (first, (list.len() - behind).saturating_sub(1))
        };
        let to = match (a.up, a.down, a.to) {
            (true, _, _) => from.saturating_sub(1),
            (_, true, _) => from + 1,
            (_, _, Some(n)) => n.saturating_sub(1),
            _ => from,
        }
        .clamp(first, end.max(first));
        let m = list.remove(from);
        list.insert(to, m);
        p.reorder(&list)?;
        Ok((from, to, list.into_iter().map(|(id, _)| id).collect::<Vec<_>>()))
    })?;
    if from != to {
        (env.events)(Event::ProfileChanged { code_changed: true });
    }
    Ok(json!({"id": a.id, "from": from + 1, "to": to + 1, "order": ids}))
}

/// One of this build's built-in mods, a script one (`game/mods/<name>` with TypeScript) or a Rust one: its switch as
/// its manifest sets it, and whether the player may switch it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltIn {
    /// On until the player switches it (its manifest's default).
    pub on: bool,
    /// The player cannot switch it off.
    pub required: bool,
}

/// The built-in mod `id` (`system/<name>`) of this build, script or Rust; `None` for any other id.
#[must_use]
pub fn built_in(id: &str) -> Option<BuiltIn> {
    use api::system::built::{SYSTEM_MODS, SYSTEM_ON, SYSTEM_REQUIRED};
    let name = id.strip_prefix("system/")?;
    if let Some(m) = SYSTEM_MODS.iter().find(|m| m.name == name) {
        return Some(BuiltIn { on: m.flags & SYSTEM_ON != 0, required: m.flags & SYSTEM_REQUIRED != 0 });
    }
    // (a Rust one has no "off" default: on until the player switches it; its manifest parsed once, at its first use)
    let k = api::system::built::NATIVE_JSON.iter().position(|(n, _)| *n == name)?;
    Some(BuiltIn { on: true, required: api::system::built::NATIVE_MANIFESTS[k].required })
}

/// Whether the built-in mod `id` may be switched `on` (or off) by the Mods tab's rules, whether the profile has an
/// entry for it or not (it gets one at its first switch): `system_not_loaded` for an id that is no built-in mod of this
/// build, `system_required` for a required one switched off. The game's `set_mods` and `enable`/`disable` ask here.
pub fn built_in_switch(id: &str, on: bool) -> Result<(), OpError> {
    let Some(b) = built_in(id) else {
        return Err(OpError::new(
            "system_not_loaded",
            format!("{id}: this build has no such system mod: it cannot be switched"),
        ));
    };
    if !on && b.required {
        return Err(OpError::new("system_required", format!("{id} is required: it stays on")));
    }
    Ok(())
}

/// Whether a mod may be switched `on` (or off), by the Mods tab's rules; each refusal has its own code:
///
/// - `system_required`: a system mod the player cannot switch off (its `"enabled": "always"` required);
/// - `system_not_loaded`: a system mod this build does not have (it cannot load, so it cannot be switched);
/// - `not_found`: no such mod in the profile (a built-in mod of this build is one with or without an entry: its first
///   switch writes it, [`built_in_switch`]);
/// - `needs_trust`: switched on, a mod whose code (its hook sites, ExeFS patches) waits for the player's acceptance
///   of its warning, or whose required unsafe permissions are not granted (`mod allow`, the game's prompt).
///
/// Switching to what it is already is always allowed (no change). `set_mods` and `enable`/`disable` ask here.
pub(crate) fn switch_allowed(
    cx: &BuilderCx<'_>,
    dir: &Path,
    id: &str,
    entry: Option<&profile::Entry>,
    on: bool,
) -> Result<(), OpError> {
    if entry.is_some_and(|e| e.on() == on) {
        return Ok(());
    }
    if id.starts_with("system/") {
        built_in_switch(id, on)?;
        if entry.is_none() {
            return Ok(());
        }
    }
    let Some(e) = entry else {
        return Err(OpError::new("not_found", format!("{id}: not installed")));
    };
    if on && !id.starts_with("system/") && !emulator_folder(dir, e) {
        let info = profile::files_of(cx, dir, e)
            .and_then(|f| profile::inspect(&f))
            .and_then(|i| Ok((i, profile::trust_from(cx, dir, e)?)));
        let trust = profile::Trust::read(dir)?;
        let waits = match &info {
            // (what the player said yes to counts for the copy it was given to alone)
            Ok((i, from)) => {
                let code = i.code_hash().is_some_and(|h| trust.accepted(id, from).as_ref() != Some(&h));
                let had = trust.granted(id, from);
                let grants = i
                    .manifest
                    .permissions
                    .iter()
                    .map(ToString::to_string)
                    .any(|p| api::loader::trust::is_unsafe(&p) && !had.contains(&p));
                code || grants
            }
            // (files that cannot be read: what they hold cannot have been accepted)
            Err(_) => true,
        };
        if waits {
            return Err(OpError::new(
                "needs_trust",
                format!("{id}: its code or unsafe permissions wait for the player's acceptance (mod allow {id})"),
            ));
        }
    }
    Ok(())
}

/// Whether `e` is a mod of the profile's own `mods/` in an emulator's layout (no `mod.toml`): the game builds none of
/// its code in, so its switch waits for no acceptance.
fn emulator_folder(dir: &Path, e: &profile::Entry) -> bool {
    let rel = match e.pin() {
        Some(Pin::Manual { path }) if profile::check_manual_path(&path).is_ok() => path,
        None => match e.id().strip_prefix("local/") {
            Some(rel) if api::disk::rel_ok(rel).is_ok() => format!("mods/{rel}"),
            _ => return false,
        },
        _ => return false,
    };
    let at = dir.join(rel);
    !at.join(api::manifest::file::NAME).exists()
        && ["romfs", "romfslite", "romfs_ext", "exefs", "cheats"].iter().any(|p| at.join(p).is_dir())
}

/// A mod's switch set in profile.json, in place under its edit lock. Whether it changes code: a code mod's
/// switch does.
fn switch(a: &IdArgs, on: bool, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    {
        let p = Profile::read(&dir)?;
        switch_allowed(env.cx, &dir, &a.id, p.entry(&a.id), on)?;
    }
    let (was, created) = profile::edit(&dir, |p| {
        // (a built-in mod's first switch: its entry written now, at its manifest's default, then switched; the entry
        // is the change even when the switch is as the default was, since the player's choice now holds over a later
        // release's default)
        let created = p.entry(&a.id).is_none() && built_in(&a.id).inspect(|b| p.put_built_in(&a.id, b.on)).is_some();
        let e =
            p.entry_mut(&a.id).ok_or_else(|| profile::ProfileError::NotFound(format!("{}: not installed", a.id)))?;
        let was = e.on();
        e.set_on(on);
        Ok((was, created))
    })?;
    let changed = created || was != on;
    let code = was != on
        && Profile::read(&dir)?
            .entry(&a.id)
            .and_then(|e| profile::files_of(env.cx, &dir, e).ok())
            .and_then(|f| profile::inspect(&f).ok())
            .is_some_and(|i| !i.code.is_empty());
    if changed {
        (env.events)(Event::ProfileChanged { code_changed: code });
    }
    Ok(json!({"id": a.id, "on": on, "changed": changed, "code": code, "restart": code}))
}

fn unpin(a: &IdArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    let was = profile::edit(&dir, |p| {
        let e =
            p.entry_mut(&a.id).ok_or_else(|| profile::ProfileError::NotFound(format!("{}: not installed", a.id)))?;
        let was = e.pinned();
        e.set_pinned(false);
        Ok(was)
    })?;
    Ok(json!({"id": a.id, "was_pinned": was}))
}

fn installed_list(env: &Env<'_, '_>, dir: &Path) -> Result<Vec<Value>, OpError> {
    let p = Profile::read(dir)?;
    let place = env.place();
    let list = place.read()?;
    let store = env.store();
    let (here, betas) = (compat::Here::of(env.cx), compat::Betas::read(&place));
    let mut out = Vec::new();
    for e in p.mods() {
        let (id, on) = (e.id(), e.on());
        match e.pin() {
            Some(Pin::Source { version, hash }) => {
                let source = store.record(&id, &version).ok().flatten().map(|r| r.source.url);
                let src = source.as_deref().and_then(|s| configured(&list.sources, s).ok());
                let listed = src.and_then(|s| place.listing(s).mods.into_iter().find(|m| m.id == id).map(|m| (s, m)));
                let beta = betas.of(&id);
                let picked = listed.as_ref().map(|(s, m)| (s.follow_branch, compat::pick(m, s, &here, beta)));
                let update = picked
                    .as_ref()
                    .and_then(|(follow, p)| p.release.filter(|r| is_update(&version, &hash, r, *follow)));
                // (a newer release held back: said only when it is newer than the one installed)
                let held = picked
                    .as_ref()
                    .filter(|(follow, p)| p.held.as_ref().is_some_and(|(r, _)| is_update(&version, &hash, r, *follow)))
                    .map_or(Value::Null, |(_, p)| held_json(p.held.as_ref().map(|(r, h)| (*r, h))));
                let name = listed.as_ref().and_then(|(_, m)| m.name.clone()).unwrap_or_else(|| id.clone());
                let pinned = e.pinned().then(|| version.clone());
                let update = update.filter(|_| pinned.is_none());
                out.push(json!({
                    "id": id, "name": name, "version": version, "sha256": hash, "on": on, "source": source,
                    "pinned": pinned,
                    "update": update.map(|r| json!({"version": r.version, "sha256": r.sha256, "size": r.size,
                                                    "prerelease": r.prerelease})),
                    "held": held, "beta": beta,
                }));
            }
            Some(Pin::Manual { path }) => out.push(json!({
                "id": id, "name": id, "version": null, "sha256": null, "on": on, "source": null, "path": path,
                "update": null, "gamebanana": crate::gamebanana::Origin::of_entry(e),
            })),
            None => out.push(json!({
                "id": id, "name": id, "version": null, "sha256": null, "on": on, "source": null, "update": null,
            })),
        }
    }
    Ok(out)
}

/// `installed`: the document of every mod the profile's next start sees ([`crate::cmd::state::installed_document`]),
/// each with its entry's source, pin and update; the same for the game's Mods tab, `mod serve` and the command line.
fn installed(a: &InstalledArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dir = a.profile.as_ref().map(PathBuf::from).or_else(|| env.cx.profile_dir.clone());
    let entries = match &dir {
        Some(d) => installed_list(env, d)?,
        None => Vec::new(),
    };
    Ok(crate::cmd::state::installed_document(env.cx, dir, &entries))
}

fn check_updates(a: &SourcesArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    if a.refresh {
        refresh_all(env)?;
    } else {
        // (a source never fetched, a default repo just moved to its new address, read first)
        fetch_new(env)?;
    }
    let list = installed_list(env, &env.profile_dir()?)?;
    Ok(Value::Array(
        list.into_iter()
            .filter(|m| !m["update"].is_null())
            .map(|m| json!({"id": m["id"], "from": m["version"], "to": m["update"], "source": m["source"]}))
            .collect(),
    ))
}

/// A release's files fetched from wherever it has them (a git release from its host's archive of the commit, else with
/// git; then each package URL in turn), their content hash checked against the release's before anything is kept.
/// `hash_mismatch` when files were found but none had the release's hash. Each try downloads (at most
/// [`DOWNLOAD_MAX`]) and unpacks into a folder of `scratch`, removed when it fails; the bundle's files are in the one
/// that did, which `scratch`'s owner removes once they are put.
fn fetch_release(env: &Env<'_, '_>, id: &str, r: &Release, scratch: &Path) -> Result<ModBundle, OpError> {
    let mut last: Option<OpError> = None;
    let mut mismatch = None;
    let text = format!("downloading {id} {}", r.version);
    // (an archive whose files have another hash: kept, so a listing gone stale is refreshed even when git can't run)
    let mut archive_mismatch = None;
    if let Some(g) = &r.git
        && let Some(url) = crate::archive::url(&g.url, &g.commit)
    {
        // (the host's archive of the commit first: no git needed; one that is not the commit's files, or none, and git
        // fetches it below)
        let dir = scratch.join("archive");
        let got = env.with_fetcher_in(&text, dir.clone(), |f| -> Result<ModBundle, OpError> {
            let into = f.scratch.join("mod");
            let file = f.net.download(&url, DOWNLOAD_MAX, &f.scratch, f.watch).map_err(sources::net_error)?;
            let src = std::fs::File::open(&file.path)
                .map_err(|e| OpError::new("failed", format!("{}: {e}", file.path.display())))?;
            let files =
                crate::archive::read(std::io::BufReader::new(src), g.path.as_deref(), &into, f.watch.cancelled)?;
            let files = files.into_iter().map(|(rel, p)| (rel, mod_store::Data::File(p))).collect();
            ModBundle::of_watched(files, f.watch.cancelled)
        });
        drop_unless_wanted(&got, &r.sha256, &dir);
        match got {
            Ok(m) if m.sha256 == r.sha256 => return Ok(m),
            Ok(m) => archive_mismatch = Some(format!("{url} has the content hash {}", m.sha256)),
            Err(e) if e.code == "cancelled" => return Err(e),
            Err(_) => {}
        }
    }
    if let Some(g) = &r.git {
        let dir = scratch.join("git");
        let got = env.with_fetcher_in(&text, dir.clone(), |f| -> Result<ModBundle, OpError> {
            let dir = &f.scratch;
            f.net.git_fetch(&g.url, &g.commit, dir, f.watch).map_err(sources::net_error).and_then(|_| {
                sources::read_folder(
                    &g.path.as_deref().map_or_else(|| dir.clone(), |p| dir.join(p)),
                    Some(DOWNLOAD_MAX),
                    f.watch.cancelled,
                )
            })
        });
        if !got.as_ref().is_ok_and(|m| m.sha256 == r.sha256) {
            writable(&dir);
        }
        drop_unless_wanted(&got, &r.sha256, &dir);
        match got {
            Ok(m) if m.sha256 == r.sha256 => return Ok(m),
            Ok(m) => mismatch = Some(format!("{} at {} has the content hash {}", g.url, g.commit, m.sha256)),
            Err(e) if e.code == "cancelled" => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    for (n, file) in r.files.iter().enumerate() {
        env.check()?;
        let dir = scratch.join(format!("file{n}"));
        let got = env.with_fetcher_in(&text, dir.clone(), |f| -> Result<ModBundle, OpError> {
            let got = f.net.download(&file.url, DOWNLOAD_MAX, &f.scratch, f.watch).map_err(sources::net_error)?;
            sources::read_package_file(
                &got.path,
                &f.scratch,
                &sources::download_limits(),
                Some(DOWNLOAD_MAX),
                f.watch.cancelled,
            )
        });
        drop_unless_wanted(&got, &r.sha256, &dir);
        match got {
            Ok(m) if m.sha256 == r.sha256 => return Ok(m),
            Ok(m) => mismatch = Some(format!("{} has the content hash {}", file.url, m.sha256)),
            Err(e) if e.code == "cancelled" => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    // (the archive's mismatch only when nothing else was found: what failed after it, such as no git, said beside it)
    let mismatch = mismatch.or_else(|| {
        archive_mismatch.map(|a| match &last {
            Some(e) => format!("{a} (then: {})", e.text),
            None => a,
        })
    });
    match (mismatch, last) {
        (Some(m), _) => Err(OpError::new(
            "hash_mismatch",
            format!("{id} {}: {m}, not the {} its source lists: nothing was installed", r.version, r.sha256),
        )),
        (None, Some(e)) => Err(e),
        (None, None) => Err(OpError::new("not_found", format!("{id} {}: the release names no files", r.version))),
    }
}

/// A try's folder of the scratch removed unless it holds the files wanted (`sha256`'s): a try that failed, or found
/// other files, takes no room from the next one.
fn drop_unless_wanted(got: &Result<ModBundle, OpError>, sha256: &str, dir: &Path) {
    if !got.as_ref().is_ok_and(|m| m.sha256 == sha256) {
        let _ = build_base::fsx::remove_tree(dir);
    }
}

/// A store error as an op's.
fn store_error(e: &mod_store::Error) -> OpError {
    OpError::new(e.code(), e.to_string())
}

/// The release's files in the store: nothing fetched when the store has them whole with its hash; else fetched,
/// checked and put. Whether the mod changes code.
pub(crate) fn into_store(env: &Env<'_, '_>, id: &str, source: &Source, r: &Release) -> Result<bool, OpError> {
    let store = env.store();
    if let Ok(mod_store::PinState::Ready(_)) = store.check_pin(id, &r.version, &r.sha256) {
        let manifest = stored_file(&store, id, &r.version, api::manifest::file::NAME, 1 << 20)
            .and_then(|b| api::manifest::parse_toml(&b, api::manifest::Reader::Player).ok());
        let exefs = store.open(id, &r.version).is_ok_and(|f| {
            f.files().iter().any(|x| x.path.split('/').next().is_some_and(|t| t.eq_ignore_ascii_case("exefs")))
        });
        let _ = store.touch(id, &r.version, SystemTime::now());
        return Ok(manifest.is_some_and(|m| m.sites > 0) || exefs);
    }
    let scratch = ScratchDir::new(env.place().scratch())?;
    let m = fetch_release(env, id, r, scratch.path())?;
    if m.id != id {
        return Err(OpError::new("failed", format!("{id}: its files are the mod {}", m.id)));
    }
    if !r.prerelease && m.version != r.version {
        return Err(OpError::new("failed", format!("{id} {}: its mod.toml says {}", r.version, m.version)));
    }
    env.check()?;
    env.progress(&format!("storing {id} {}", r.version), 0, 0);
    let meta = mod_store::Meta {
        id: id.to_owned(),
        version: r.version.clone(),
        source: mod_store::Source {
            url: source.spec(),
            kind: Some(source.kind.name().to_owned()),
            git: r.git.as_ref().map(|g| mod_store::GitRef {
                url: g.url.clone(),
                commit: g.commit.clone(),
                path: g.path.clone().unwrap_or_default(),
            }),
            file: r.files.first().map(|f| f.url.clone()),
            extra: serde_json::Map::new(),
        },
        expected: Some(r.sha256.clone()),
    };
    let inputs = m.files.into_iter().map(|(path, data)| mod_store::Input { path, data });
    store.put(&meta, inputs.collect(), SystemTime::now()).map_err(|e| store_error(&e))?;
    // (the downloads and what was unpacked from them go now, the store holding the files)
    drop(scratch);
    Ok(m.code)
}

/// One mod an install fetches: the release, its source, and the mod that needs it (`None`: the one asked for).
#[derive(Debug, Clone)]
struct Step {
    id: String,
    source: Source,
    release: Release,
    needed_by: Option<String>,
}

/// The manifest's version a listed or pinned version stands for: a followed commit's release is listed as
/// `1.2.0-<commit>` when a tag has `1.2.0` already, and a range is checked against `1.2.0`.
fn manifest_version(listed: &str) -> Option<api::manifest::Version> {
    api::manifest::Version::parse(listed.split('-').next().unwrap_or(listed), false)
}

/// The mods an install of `first` fetches: it, then every required dependency (and theirs) that the profile does
/// not have, each the newest release its source lists that the dependency takes and that loads here
/// ([`compat::Here::check`]; never a beta), in the order they are installed (each after what it needs). What cannot be
/// had is in the second list: `{id, needs, range, why}`, the mod that needs it and the dependency as written; a
/// dependency the profile has at a version it does not take is one (an update moves it, keeping what the player
/// granted it).
fn plan(env: &Env<'_, '_>, first: Step) -> (Vec<Step>, Vec<Value>) {
    use api::manifest::Dep;
    // (a mod of mods/ only written down, off, meets no need)
    let entries: Vec<_> = entries_or_none(env).into_iter().filter(|e| !e.copied()).collect();
    let has = |id: &str, d: &Dep| {
        entries.iter().find(|e| e.id() == id).is_some_and(|e| match e.pin() {
            Some(Pin::Source { version, .. }) => manifest_version(&version).is_some_and(|v| d.takes(v)),
            // (a mod of the profile's own folder: its version is the player's business)
            _ => true,
        })
    };
    let here = compat::Here::of(env.cx);
    let mut order: Vec<Step> = Vec::new();
    let mut missing = Vec::new();
    let mut todo = vec![first];
    while let Some(step) = todo.pop() {
        if order.iter().any(|s| s.id == step.id) || order.len() > 256 {
            continue;
        }
        for text in &step.release.dependencies {
            let Ok(d) = Dep::parse(text) else { continue };
            if d.is_longshot() || !d.kind.needs() || has(&d.id, &d) {
                continue;
            }
            // (the newest release that the dependency takes listed by `source`, else a configured source)
            let taking = |source: Option<&str>, advice: bool| {
                find(env, &d.id, source).ok().and_then(|o| {
                    let release =
                        o.m.releases
                            .iter()
                            // (advice for an installed one: a branch release too, of a source that follows the
                            // branch, as an update or a pin to its version takes it)
                            .filter(|r| !r.withdrawn && (!r.prerelease || (advice && o.source.follow_branch)))
                            .filter(|r| here.check(r).is_ok())
                            .filter(|r| manifest_version(&r.version).is_some_and(|v| d.takes(v)))
                            .max_by_key(|r| manifest_version(&r.version))
                            .cloned()?;
                    Some((o.source, release))
                })
            };
            // (in the profile at a version it does not take: an update's to move, to a release it takes from the
            // source it came from (as an update keeps to it), not an install over it)
            if let Some(e) = entries.iter().find(|e| e.id() == d.id)
                && let Some(Pin::Source { version, .. }) = e.pin()
            {
                let id = &d.id;
                let came = env.store().record(id, &version).ok().flatten().map(|r| r.source.url);
                let why = match taking(came.as_deref(), true) {
                    // (pinned: `mod pin` moves it and keeps it pinned)
                    Some((_, r)) if e.pinned() => {
                        format!("{id} {version} is installed, pinned: `mod pin {id} {}` first", r.version)
                    }
                    Some((_, r)) => {
                        format!("{id} {version} is installed: `mod update {id} --version {}` first", r.version)
                    }
                    None => format!("{id} {version} is installed, and its source has no release it takes"),
                };
                missing.push(json!({"id": d.id, "needs": step.id, "range": text, "why": why}));
                continue;
            }
            if let Some(s) = order.iter().chain(&todo).find(|s| s.id == d.id) {
                if !manifest_version(&s.release.version).is_some_and(|v| d.takes(v)) {
                    missing.push(json!({"id": d.id, "needs": step.id, "range": text,
                                        "why": format!("{} {} is planned already", s.id, s.release.version)}));
                }
                continue;
            }
            let found = taking(None, false).map(|(source, release)| Step {
                id: d.id.clone(),
                source,
                release,
                needed_by: Some(step.id.clone()),
            });
            match found {
                Some(s) => todo.push(s),
                None => missing.push(json!({"id": d.id, "needs": step.id, "range": text,
                                            "why": "no configured source has a release it takes that loads here"})),
            }
        }
        order.push(step);
    }
    // (what is needed goes in before what needs it)
    order.reverse();
    (order, missing)
}

fn step_json(s: &Step) -> Value {
    json!({"id": s.id, "version": s.release.version, "sha256": s.release.sha256, "source": s.source.spec(),
           "needed_by": s.needed_by})
}

/// A release installed into a profile that does not have it: the store, then the profile's pin. Whether it changes
/// code.
fn install_step(env: &Env<'_, '_>, dir: &Path, s: &Step) -> Result<bool, OpError> {
    env.check()?;
    let code = into_store(env, &s.id, &s.source, &s.release)?;
    let pin = Pin::Source { version: s.release.version.clone(), hash: s.release.sha256.clone() };
    // (new to the profile: no grant left by an earlier mod of that id)
    forget_trust(dir, &s.id)?;
    profile::edit(dir, |prof| {
        prof.drop_copied(&s.id);
        prof.add(&s.id, &pin, true)
    })?;
    Ok(code)
}

/// [`install`], once more after the sources are fetched again when what was downloaded doesn't have the hash the kept
/// listing names: a repository republished since it was last fetched. The game names the hash it wants, so it isn't
/// retried for the game.
fn install_fresh(caller: Caller, p: &Pick, env: &Env<'_, '_>, update: bool) -> Result<Value, OpError> {
    match install(caller, p, env, update) {
        Err(e) if e.code == "hash_mismatch" && caller != Caller::Game && p.sha256.is_none() => {
            refresh_all(env)?;
            install(caller, p, env, update)
        }
        other => other,
    }
}

fn install(caller: Caller, p: &Pick, env: &Env<'_, '_>, update: bool) -> Result<Value, OpError> {
    if caller == Caller::Game && (p.source.is_none() || p.version.is_none() || p.sha256.is_none()) {
        return Err(OpError::refused("the game names the mod's source, version and sha256, as the source lists them"));
    }
    if caller != Caller::Game {
        // (a source never fetched, a default repo just moved to its new address, read first: an install or an update
        // may be the first command after the builder was updated)
        fetch_new(env)?;
    }
    let dir = env.profile_dir()?;
    // (a mod of mods/ only written down is not one installed: an install takes its place)
    let before = Profile::read(&dir)?.entry(&p.id).filter(|e| !e.copied()).map(profile::Entry::pin);
    let from = match (before, update) {
        (Some(Some(Pin::Source { version, hash })), true) => Some((version, hash)),
        (Some(Some(Pin::Manual { .. })), true) => {
            return Err(OpError::new("failed", format!("{}: a mod of the profile's own folder has no source", p.id)));
        }
        (None | Some(None), true) => return Err(OpError::new("not_found", format!("{}: not installed", p.id))),
        (Some(_), false) => {
            return Err(OpError::new("failed", format!("{} is installed already (mod update moves it)", p.id)));
        }
        (None, false) => None,
    };
    // (an update keeps to the source it came from, unless one is named)
    let stored_source =
        from.as_ref().and_then(|(v, _)| env.store().record(&p.id, v).ok().flatten()).map(|r| r.source.url);
    let o = find(env, &p.id, p.source.as_deref().or(stored_source.as_deref()))?;
    let picked = compat::pick(&o.m, &o.source, &compat::Here::of(env.cx), compat::Betas::read(&env.place()).of(&p.id));
    let release = match &p.version {
        Some(v) => o.m.releases.iter().find(|r| &r.version == v),
        None => picked.release,
    }
    .ok_or_else(|| match (&p.version, &picked.held) {
        // (none loads here: the newest said, and why)
        (None, Some((_, h))) => OpError::new("not_found", format!("{}: no release loads here ({})", p.id, h.text)),
        _ => {
            let v = p.version.as_deref().unwrap_or("at all");
            OpError::new("not_found", format!("{}: {} has no release {v}", p.id, o.source.spec()))
        }
    })?;
    if let Some(h) = &p.sha256
        && *h != release.sha256
    {
        return Err(OpError::refused(format!(
            "{} {}: {} lists another sha256",
            p.id,
            release.version,
            o.source.spec()
        )));
    }
    // (a versionless update moves only to what the listing offers as one: never back, from a beta the player no
    // longer gets betas of to an older stable, as `installed` offers no update then)
    if let Some((v, h)) = &from
        && (*h == release.sha256 || (p.version.is_none() && !is_update(v, h, release, o.source.follow_branch)))
    {
        return Ok(json!({"id": p.id, "from": v, "to": v, "code": false}));
    }
    // (an install brings what it needs: the plan, the dependencies first; an update moves one pin)
    if !update {
        let first = Step { id: p.id.clone(), source: o.source.clone(), release: release.clone(), needed_by: None };
        let (steps, missing) = plan(env, first);
        if p.plan {
            return Ok(json!({"plan": steps.iter().map(step_json).collect::<Vec<_>>(), "missing": missing}));
        }
        if let Some(m) = missing.first() {
            return Err(OpError::new(
                "not_found",
                format!(
                    "{} needs {} ({}): {}",
                    m["needs"].as_str().unwrap_or(""),
                    m["range"].as_str().unwrap_or(""),
                    m["id"].as_str().unwrap_or(""),
                    m["why"].as_str().unwrap_or("")
                ),
            ));
        }
        let mut code = false;
        let mut with = Vec::new();
        for s in &steps {
            code |= install_step(env, &dir, s)?;
            if s.needed_by.is_some() {
                with.push(step_json(s));
            }
        }
        (env.events)(Event::ProfileChanged { code_changed: code });
        return Ok(json!({"id": p.id, "version": release.version, "sha256": release.sha256, "code": code,
                         "dependencies": with}));
    }
    env.check()?;
    let code = into_store(env, &p.id, &o.source, release)?;
    let pin = Pin::Source { version: release.version.clone(), hash: release.sha256.clone() };
    if !update {
        // (new to the profile: no grant left by an earlier mod of that id)
        forget_trust(&dir, &p.id)?;
    }
    profile::edit(&dir, |prof| {
        if update {
            return prof.move_pin(&p.id, &pin).map(|_| ());
        }
        prof.drop_copied(&p.id);
        prof.add(&p.id, &pin, true)
    })?;
    (env.events)(Event::ProfileChanged { code_changed: code });
    match from {
        Some((v, _)) => {
            // (the store collected after an update: the version before stays for the store's grace period)
            let _ = store_gc(&GcArgs::default(), env);
            Ok(json!({"id": p.id, "from": v, "to": release.version, "code": code}))
        }
        None => Ok(json!({"id": p.id, "version": release.version, "sha256": release.sha256, "code": code})),
    }
}

/// A profile's source mod made whole in the store again (after the cache was cleared, or a blob went missing):
/// fetched by its hash from the source it came from. When the source no longer has that release, nothing in the
/// profile changes and the error says the newest one it has.
pub fn ensure(env: &Env<'_, '_>, id: &str, version: &str, hash: &str) -> Result<(), OpError> {
    let store = env.store();
    let state = store.check_pin(id, version, hash).map_err(|e| store_error(&e))?;
    if matches!(state, mod_store::PinState::Ready(_)) {
        return Ok(());
    }
    let source = match &state {
        mod_store::PinState::OtherHash(r) | mod_store::PinState::MissingBlobs { record: r, .. } => {
            Some(r.source.url.clone())
        }
        _ => None,
    };
    // (a source never fetched, a default repo just moved, read first: a repair may be the first thing after an update)
    fetch_new(env)?;
    let o = find(env, id, source.as_deref())?;
    let Some(r) = o.m.releases.iter().find(|r| r.version == version && r.sha256 == hash) else {
        let newest = compat::pick(&o.m, &o.source, &compat::Here::of(env.cx), false)
            .release
            .map_or_else(|| "none".to_owned(), |r| r.version.clone());
        return Err(OpError::new(
            "not_found",
            format!("{id} {version}: {} no longer has it (its newest is {newest}: mod update {id})", o.source.spec()),
        ));
    };
    into_store(env, id, &o.source, r).map(|_| ())
}

/// A mod a build needs that could not be had: its id and version, the source it is from (`None`: no configured
/// source offers it), and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable {
    /// The mod's id.
    pub id: String,
    /// The version the profile pins.
    pub version: String,
    /// Its source, as the sources list names it.
    pub source: Option<String>,
    /// Why it could not be fetched.
    pub why: OpError,
}

/// Before a build: every source mod the profile has on that the store does not hold whole (a cleared cache, a blob
/// gone) fetched again by its hash from its source ([`ensure`]). The mods fetched, or the first that could not be
/// (offline, its source gone or no longer listing that release): the build stops on it, and nothing in the profile
/// changes.
pub fn ensure_on_mods(env: &Env<'_, '_>) -> Result<Vec<String>, Unavailable> {
    let Ok(dir) = env.profile_dir() else { return Ok(Vec::new()) };
    let mut fetched = Vec::new();
    for (id, version, hash) in profile::missing_source_mods(&env.cx.cache_dir, &dir) {
        if let Err(why) = ensure(env, &id, &version, &hash) {
            let record = env.store().record(&id, &version).ok().flatten().map(|r| r.source.url);
            let source = record.or_else(|| find(env, &id, None).ok().map(|o| o.source.spec()));
            return Err(Unavailable { id, version, source, why });
        }
        fetched.push(id);
    }
    Ok(fetched)
}

fn remove(a: &RemoveArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dirs = if a.all_profiles { profile::known_profiles(env.cx) } else { vec![env.profile_dir()?] };
    let (mut removed, mut deleted) = (Vec::new(), Vec::new());
    for d in dirs {
        if Profile::read(&d)?.entry(&a.id).is_none() {
            continue;
        }
        let manual = match Profile::read(&d)?.entry(&a.id).and_then(profile::Entry::pin) {
            Some(Pin::Manual { path }) => Some(path),
            _ => None,
        };
        profile::edit(&d, |p| p.remove(&a.id).map(|_| ()))?;
        // (what the player granted it goes with it: a mod installed later under the same id asks again)
        forget_trust(&d, &a.id)?;
        if let Some(rel) = manual.filter(|rel| !a.keep_files && !another_mod(&d, &a.id, rel)) {
            delete_own(&d, &rel)?;
            deleted.push(d.join(&rel).to_string_lossy().into_owned());
        }
        removed.push(d.to_string_lossy().into_owned());
    }
    if removed.is_empty() {
        if !a.all_profiles && !a.keep_files {
            return remove_unlisted(a, env);
        }
        return Err(OpError::new("not_found", format!("{}: not installed", a.id)));
    }
    (env.events)(Event::ProfileChanged { code_changed: true });
    Ok(json!({"id": a.id, "profiles": removed, "deleted": deleted}))
}

/// Whether the folder `rel` (`mods/<name>`) of the entry `id` is, or holds, another mod to the game, found as the game
/// finds them (`code_mods::walk`): one with a `mod.toml` that reads is the id it says, any other is `local/<its folder>`,
/// whatever the entry calls it (a launcher's entry for its older `mod.json`). It is that mod's only copy, so removing the
/// entry keeps the folder. A path that is none of a manual mod's is never looked at (it may name another computer):
/// [`delete_own`] refuses it.
fn another_mod(dir: &Path, id: &str, rel: &str) -> bool {
    if profile::check_manual_path(rel).is_err() {
        return false;
    }
    let Some(name) = rel.strip_prefix("mods/") else { return false };
    let at = dir.join("mods").join(name);
    std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir())
        && code_mods::walk(&code_mods::Fs, &at, name, 1).iter().any(|s| {
            let manifest = match s.what {
                // (read as the game's loader reads it, at its limit)
                code_mods::What::Folder { manifest: true, .. } => {
                    let disk: &dyn api::disk::Disk = &api::disk::OsDisk;
                    disk.read_inside(&s.path, api::manifest::file::NAME, api::loader::MANIFEST_MAX).ok()
                }
                .and_then(|t| api::manifest::parse_toml(&t, api::manifest::Reader::Player).ok())
                .filter(|m| code_mods::folder_matches(&s.rel, &m.id)),
                _ => None,
            };
            manifest.map_or_else(|| format!("local/{}", s.rel), |m| m.id.clone()) != id
        })
}

/// A folder or file of the profile's mods/ that no entry of profile.json names, deleted under the rules of a mod of
/// one's own (only a name directly in mods/, no link followed, read-only bits cleared). `id` names it as a path
/// (`mods/<name>`, a full path in mods/, or `<name>`). Not there: `not_found`; named by an entry: `refused` (remove
/// it by its id).
fn remove_unlisted(a: &RemoveArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    let mods = dir.join("mods");
    let given = Path::new(&a.id);
    let name = if given.is_absolute() {
        // (by its text first: a network or device path the game names is never resolved, which would reach another
        // computer from the unconfined builder)
        if !local_path(given) {
            return Err(OpError::refused(format!("{}: not a path of the profile's mods/", a.id)));
        }
        let canon = |p: &Path| std::fs::canonicalize(p).ok();
        let parent = given.parent().and_then(canon);
        (parent.is_some() && parent == canon(&mods)).then(|| given.file_name()).flatten()
    } else {
        let rel = a.id.strip_prefix("mods/").unwrap_or(&a.id);
        (!rel.contains(['/', '\\'])).then(|| std::ffi::OsStr::new(rel))
    }
    .map(|n| n.to_string_lossy().into_owned())
    .filter(|n| !n.is_empty() && n != "." && n != "..");
    let not_found =
        || OpError::new("not_found", format!("{}: not installed, and no folder of the profile's mods/", a.id));
    let name = name.ok_or_else(not_found)?;
    if std::fs::symlink_metadata(mods.join(&name)).is_err() {
        return Err(not_found());
    }
    let rel = format!("mods/{name}");
    let p = Profile::read(&dir)?;
    if let Some(e) =
        p.mods().iter().find(|e| matches!(e.pin(), Some(Pin::Manual { path }) if path.trim_end_matches('/') == rel))
    {
        return Err(OpError::refused(format!("{rel} is {}'s: remove it by its id", e.id())));
    }
    delete_own(&dir, &rel)?;
    Ok(json!({"id": Value::Null, "path": rel, "profiles": [], "deleted": [dir.join(&rel).to_string_lossy()]}))
}

/// Whether an absolute path is a plain local one by its text: no `\\server\share`, `\\?\` or `\\.\` form (a `..` is
/// let be: the path is then resolved on this computer, and its folder compared with the profile's mods/).
pub(crate) fn local_path(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    let text = p.to_string_lossy();
    !text.starts_with("\\\\")
        && !text.starts_with("//")
        && p.components().all(|c| match c {
            Component::Prefix(x) => matches!(x.kind(), Prefix::Disk(_)),
            _ => true,
        })
}

/// A mod of the profile's own folder deleted: `rel` (`mods/<name>`, a folder or a file), never anything outside the
/// profile's mods/ and never through a link; read-only bits cleared first (a mod copied from a read-only place).
fn delete_own(dir: &Path, rel: &str) -> Result<(), OpError> {
    let fail = |e: std::io::Error| OpError::new("failed", format!("{rel}: {e}"));
    let name = rel.strip_prefix("mods/").filter(|n| !n.is_empty() && !n.contains(['/', '\\']) && *n != "..");
    let Some(name) = name else {
        return Err(OpError::refused(format!("{rel}: not a mod of the profile's mods/ (its files are kept)")));
    };
    let at = dir.join("mods").join(name);
    let Ok(meta) = std::fs::symlink_metadata(&at) else { return Ok(()) };
    if meta.is_symlink() || !meta.is_dir() {
        return std::fs::remove_file(&at).map_err(fail);
    }
    writable(&at);
    std::fs::remove_dir_all(&at).map_err(fail)
}

/// `p` and everything under it made removable (never through a link): on Windows the read-only attribute cleared (a
/// read-only file stops its folder's removal); on Unix only the owner's write bit added to folders (what removing
/// their files needs), a file's own mode left as it is (a hard link to it outside the mod keeps its permissions).
pub(crate) fn writable(p: &Path) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if m.is_symlink() {
        return;
    }
    let mut perm = m.permissions();
    #[cfg(windows)]
    if perm.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = std::fs::set_permissions(p, perm);
    }
    #[cfg(unix)]
    if m.is_dir() {
        use std::os::unix::fs::PermissionsExt as _;
        if perm.mode() & 0o200 == 0 {
            perm.set_mode(perm.mode() | 0o200);
            let _ = std::fs::set_permissions(p, perm);
        }
    }
    if m.is_dir() {
        for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
            writable(&e.path());
        }
    }
}

/// The name a mod's id has as a folder or file of the profile's `mods/`: `owner~name`.
pub(crate) fn folder_name(id: &str) -> String {
    id.replace('/', "~")
}

/// A mod's files written as the folder `to`, each copied in parts from its file: into a folder beside it first, read
/// back there as the profile reads a manual mod's folder (its content hash must be `sha256`: a folder the profile can't
/// open, or reads as other files, is refused, `to` left as it was), which then takes `to`'s place ([`swap_in`]: what
/// was there kept until the new folder is in, and put back if it fails). A mod added again from its own folder in the
/// profile is read whole before that folder moves. Nothing is left of the new folder on an error.
pub(crate) fn write_files(files: &[(String, mod_store::Data)], to: &Path, sha256: &str) -> Result<(), OpError> {
    stage_files(files, to, sha256)?.put()
}

/// [`write_files`]' folder beside `to`, written and checked, not yet in place.
pub(crate) fn stage_files(files: &[(String, mod_store::Data)], to: &Path, sha256: &str) -> Result<Staged, OpError> {
    let fail = |p: &Path, e: &dyn std::fmt::Display| OpError::new("failed", format!("{}: {e}", p.display()));
    let tmp = build_base::fsx::temporary(to);
    let staged = Staged::new(tmp.clone(), to);
    (|| -> Result<(), OpError> {
        for (rel, data) in files {
            let p = tmp.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).map_err(|e| fail(parent, &e))?;
            }
            match data {
                mod_store::Data::Bytes(b) => std::fs::write(&p, b).map_err(|e| fail(&p, &e))?,
                mod_store::Data::File(from) => {
                    let mut src = std::fs::File::open(from).map_err(|e| fail(from, &e))?;
                    let mut out = std::fs::File::create(&p).map_err(|e| fail(&p, &e))?;
                    std::io::copy(&mut src, &mut out).map_err(|e| {
                        if e.kind() == std::io::ErrorKind::StorageFull {
                            OpError::new("no_space", format!("{}: {e}", p.display()))
                        } else {
                            fail(&p, &e)
                        }
                    })?;
                }
            }
        }
        std::fs::create_dir_all(&tmp).map_err(|e| fail(&tmp, &e))?;
        // (the folder as the profile will open it: the same reader, the same files, the same hash)
        let back = mod_store::FolderFiles::open_with(&tmp, crate::files::ships).map_err(|e| {
            OpError::new("failed", format!("{}: the profile can't read the mod's folder: {e}", to.display()))
        })?;
        if mod_store::ModFiles::hash(&back) != sha256 {
            return Err(OpError::new(
                "failed",
                format!(
                    "{}: the folder written reads as other files ({}, not {sha256})",
                    to.display(),
                    mod_store::ModFiles::hash(&back)
                ),
            ));
        }
        drop(back);
        Ok(())
    })()?;
    Ok(staged)
}

/// A mod's new files written beside their place `to` (its folder, or its package's file) and checked, not yet there:
/// [`Staged::put`] puts them in ([`swap_in`]); dropped first, they are removed.
pub(crate) struct Staged {
    tmp: Option<PathBuf>,
    to: PathBuf,
}

impl Staged {
    /// The files at `tmp` (removed when this is dropped unless put) for `to`.
    pub(crate) fn new(tmp: PathBuf, to: &Path) -> Self {
        Self { tmp: Some(tmp), to: to.to_path_buf() }
    }

    /// The files put in their place: what was there moved aside, then removed once they are in.
    pub(crate) fn put(mut self) -> Result<(), OpError> {
        let Some(tmp) = self.tmp.take() else { return Ok(()) };
        let r = swap_in(&tmp, &self.to, &|a, b| build_base::fsx::rename(a, b));
        if r.is_err() {
            remove_staged(&tmp);
        }
        r
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(tmp) = self.tmp.take() {
            remove_staged(&tmp);
        }
    }
}

fn remove_staged(p: &Path) {
    writable(p);
    let _ = build_base::fsx::remove_tree(p);
    let _ = std::fs::remove_file(p);
}

/// The folder `new` put at `to`: what was at `to` moved aside first (never removed before the new one is in), `new`
/// renamed into its place, then the old one removed. When the second rename fails the old one is moved back, and the
/// error said: the profile keeps the mod it had. `rename` is the renaming (a test's, to fail it).
fn swap_in(new: &Path, to: &Path, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), OpError> {
    let fail = |p: &Path, e: &dyn std::fmt::Display| OpError::new("failed", format!("{}: {e}", p.display()));
    let aside = std::fs::symlink_metadata(to).is_ok().then(|| build_base::fsx::temporary(to));
    if let Some(old) = &aside {
        rename(to, old).map_err(|e| fail(to, &e))?;
    }
    if let Err(e) = rename(new, to) {
        if let Some(old) = &aside
            && let Err(back) = rename(old, to)
        {
            return Err(fail(to, &format!("{e}; the mod that was there is at {} ({back})", old.display())));
        }
        return Err(fail(to, &e));
    }
    if let Some(old) = &aside {
        writable(old);
        let _ = build_base::fsx::remove_tree(old);
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// Refused (`no_space`) when `dir`'s disk has not room for `size` more bytes.
fn room_for(dir: &Path, size: u64) -> Result<(), OpError> {
    match game_files::disk::free_bytes(dir).filter(|&f| f < size) {
        Some(free) => {
            Err(OpError::new("no_space", format!("{}: {size} bytes to write, {free} free on its disk", dir.display())))
        }
        None => Ok(()),
    }
}

/// A manual mod into the profile: added, or its path changed when the profile has it. Added (no entry of that id),
/// the trust file's grants left of an earlier mod of that id go first: the new one asks again.
/// The manual mod `id` at `rel` written into the profile (the edit lock `held` already), with its GameBanana origin
/// `origin` in the same write (`None`: none, a mod from the player's own disk).
fn add_manual(
    dir: &Path,
    held: &profile::EditGuard,
    id: &str,
    rel: &str,
    origin: Option<&Value>,
) -> Result<(), OpError> {
    if Profile::read(dir)?.entry(id).is_none_or(profile::Entry::copied) {
        forget_trust_held(dir, held, id)?;
    }
    let pin = Pin::Manual { path: rel.to_owned() };
    Ok(profile::edit_held(dir, held, |p| {
        if p.entry(id).is_none() {
            p.add(id, &pin, true)?;
            if let Some(e) = p.entry_mut(id) {
                e.set_value(crate::gamebanana::KEY, origin);
            }
            return Ok(());
        }
        let Some(e) = p.entry(id) else { return Ok(()) };
        // (one only written down as copied in: installing it is asking for it)
        let copied = e.copied();
        p.move_pin(id, &pin)?;
        if let Some(e) = p.entry_mut(id) {
            // (a mod added from the player's own disk is no longer the one GameBanana gave; one from GameBanana gets
            // its origin in this same write)
            e.set_value(crate::gamebanana::KEY, origin);
            if copied {
                e.set_on(true);
            }
        }
        Ok(())
    })?)
}

/// What a mod of the profile's own is now, by its id: its content hash (a source mod's pin, a manual mod's files as
/// they are), `None` when the profile has no such mod.
fn present_hash(env: &Env<'_, '_>, dir: &Path, id: &str) -> Option<Option<String>> {
    let p = Profile::read(dir).ok()?;
    let e = p.entry(id)?;
    Some(match e.pin() {
        Some(Pin::Source { hash, .. }) => Some(hash),
        Some(Pin::Manual { .. }) => profile::files_of(env.cx, dir, e).ok().map(|f| f.files().hash().to_owned()),
        None => None,
    })
}

fn add_file(a: &PathArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    let scratch = ScratchDir::new(env.place().scratch())?;
    let (m, keep) = read_add(Path::new(&a.path), env, scratch.path())?;
    // (one only written down is not in the profile to the player: added with no --replace)
    let checked = replaced_by(env, &dir, &m.id, None)?;
    if a.plan {
        let same = checked.as_ref().is_some_and(|h| h.as_deref() == Some(m.sha256.as_str()));
        return Ok(json!({"id": m.id, "version": m.version, "sha256": m.sha256, "replaces": checked.is_some(),
                         "same_content": same, "code": m.code, "permissions": m.permissions}));
    }
    refuse_replacing(&[(m.id.as_str(), checked.is_some())], &a.replace, false, "add")?;
    let p = prepare_add(env, &dir, m, keep.as_deref(), checked, None)?;
    drop(scratch);
    let (mut out, _) = commit(env, &dir, vec![p])?;
    Ok(out.remove(0))
}

/// The Longshot mod a file or folder `path` given to `mod add` holds, read (`scratch`: the op's own folder, which
/// holds what it reads until it is written), and the package to keep as the profile's when it is kept as one.
fn read_add(path: &Path, env: &Env<'_, '_>, scratch: &Path) -> Result<(ModBundle, Option<PathBuf>), OpError> {
    // (a .zip is unpacked into a folder of the profile's: its files may sit in a top folder, which a package may not)
    let zip = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    // (the player's own disk: no limit of bytes but its room. A package is copied into the op's scratch folder once,
    // and that copy is what is read, checked and kept: the file given may change meanwhile, a download or a build
    // writing it again. Kept as a package only when the game's own reader takes it (its limits: entries, bytes
    // unpacked); one past them is unpacked into a folder of the profile, as a .zip is)
    // (a RAR or a 7z: unpacked into the scratch folder, and its mod's folder (its root, or its one top folder) added as
    // a folder is)
    let other = path.is_file()
        && matches!(crate::unpack::Format::of(path), Some(crate::unpack::Format::Rar | crate::unpack::Format::SevenZ));
    if other {
        let dir = crate::unpack::unpack(path, &scratch.join("unpacked"), env.cancelled)?;
        let root = mod_root(&dir).ok_or_else(|| {
            OpError::new("not_found", format!("{}: no mod.toml at its root or in its one top folder", path.display()))
        })?;
        return Ok((sources::read_folder(&root, None, env.cancelled)?, None));
    }
    if path.is_dir() {
        return Ok((sources::read_folder(path, None, env.cancelled)?, None));
    }
    let staged = scratch.join("package");
    copy_package(path, &staged)?;
    let m = sources::read_package_file(
        &staged,
        &scratch.join("files"),
        // (a package's own files: no package in it, as the game's reader takes none; a Windows tool's '\' between a
        // name's parts in a .zip only, never in a package (.lsmod), which every other reader of it refuses)
        &content::archive::Limits { packages: false, backslashes: zip, ..crate::unpack::zip_limits() },
        None,
        env.cancelled,
    )?;
    let keep = (!zip && kept_as_package(&staged, &m)).then_some(staged);
    Ok((m, keep))
}

/// Whether the package `path`, read as the mod `m`, is kept as the profile's package: when the profile's own reader
/// of a package reads it as this mod, its content hash the same. A package in a top folder, or with files a mod never
/// ships (tests, dot files), reads otherwise there, and one past the game's limits not at all: those are added as the
/// folder, checked as it is written.
fn kept_as_package(path: &Path, m: &ModBundle) -> bool {
    mod_store::PackageFiles::open(path, None).is_ok_and(|p| mod_store::ModFiles::hash(&p) == m.sha256.as_str())
}

/// [`commit`]'s results, and the first mod that failed after some were put in (its id and why).
type Committed = (Vec<Value>, Option<(String, OpError)>);

/// One mod of an add, an import or a GameBanana install, its files written beside their place in the profile's
/// `mods/` and checked, before the profile's edit lock is taken: [`commit`] puts it in under the lock.
pub(crate) struct Prepared {
    id: String,
    /// Its place in the profile: `mods/<folder>` or `mods/<folder>.lsmod`.
    rel: String,
    staged: Staged,
    sha256: String,
    /// What it replaces as checked before its files were written ([`replaced_by`]): checked again under the lock.
    checked: Option<Option<String>>,
    /// The folder an import reads (`None`: a Longshot mod's).
    src: Option<PathBuf>,
    code: bool,
    origin: Option<crate::gamebanana::Origin>,
    /// Its result: `replaced`, `grants_dropped` and `gamebanana` are added when it is put in.
    row: Value,
}

/// The Longshot mod `m` prepared ([`Prepared`]): its package `keep` copied as the profile's, else its files written
/// as a folder. `checked`: what it replaces; `origin`: its GameBanana origin.
fn prepare_add(
    env: &Env<'_, '_>,
    dir: &Path,
    m: ModBundle,
    keep: Option<&Path>,
    checked: Option<Option<String>>,
    origin: Option<crate::gamebanana::Origin>,
) -> Result<Prepared, OpError> {
    env.check()?;
    let mods = dir.join("mods");
    let (rel, staged) = match keep {
        Some(package) => {
            let name = format!("{}.lsmod", folder_name(&m.id));
            (format!("mods/{name}"), stage_package(package, &mods.join(&name))?)
        }
        None => {
            let name = folder_name(&m.id);
            room_for(&mods, m.size)?;
            (format!("mods/{name}"), stage_files(&m.files, &mods.join(&name), &m.sha256)?)
        }
    };
    let row = json!({"id": m.id, "version": m.version, "sha256": m.sha256, "code": m.code, "restart": m.code});
    Ok(Prepared { id: m.id, rel, staged, sha256: m.sha256, checked, src: None, code: m.code, origin, row })
}

/// The emulator mod `src` (one of `found`, named `name`) prepared ([`Prepared`]): converted into a folder.
fn prepare_import(
    env: &Env<'_, '_>,
    dir: &Path,
    (src, name): (&Path, Option<&str>),
    found: &[PathBuf],
    checked: Option<Option<String>>,
    origin: Option<crate::gamebanana::Origin>,
) -> Result<Prepared, OpError> {
    env.check()?;
    let mut made = crate::import::convert(src, name)?;
    // (a patch set found in this mod's folder is a mod of its own: its files are not this one's left out)
    made.left_out.retain(|l| !found.iter().any(|f| f != src && f.starts_with(src) && src.join(l).starts_with(f)));
    let (staged, sha256) = made.stage(&dir.join("mods").join(&made.folder))?;
    // (code: ExeFS patches, which the next start builds in; restart: the game running must restart for it)
    let row = json!({"id": made.id, "sha256": sha256, "left_out": made.left_out, "code": made.exefs,
                     "restart": made.exefs});
    Ok(Prepared {
        rel: format!("mods/{}", made.folder),
        id: made.id,
        staged,
        sha256,
        checked,
        src: Some(src.to_path_buf()),
        code: made.exefs,
        origin,
        row,
    })
}

/// The mods `items` put in place under the profile's edit lock, taken here: what each replaces checked again first
/// (another program's change since: `busy`, nothing written), then each one's files swapped in and its entry (with its
/// origin) written, its grants dropped when it replaced other files. The results, and the first that failed after
/// some were put in (those stay; the rest are not put in). One failing first is the error.
fn commit(env: &Env<'_, '_>, dir: &Path, items: Vec<Prepared>) -> Result<Committed, OpError> {
    let held = profile::edit_lock(dir)?;
    let mut off = Vec::with_capacity(items.len());
    for it in &items {
        if replaced_by(env, dir, &it.id, it.src.as_deref())? != it.checked {
            return Err(OpError::new(
                "busy",
                format!("{}: the profile's mod of that id changed while this was written: nothing was written", it.id),
            ));
        }
        // (an import of a mod of the profile's own that the player switched off stays off)
        off.push(match &it.src {
            Some(src) => switched_off(dir, src)?,
            None => false,
        });
    }
    let mut out = Vec::with_capacity(items.len());
    let mut code = false;
    let mut failed = None;
    for (it, off) in items.into_iter().zip(off) {
        let (id, c) = (it.id.clone(), it.code);
        match commit_one(dir, &held, it, off) {
            Ok(r) => {
                code |= c;
                out.push(r);
            }
            Err(e) if out.is_empty() => return Err(e),
            Err(e) => {
                failed = Some((id, e));
                break;
            }
        }
    }
    (env.events)(Event::ProfileChanged { code_changed: code });
    Ok((out, failed))
}

fn commit_one(dir: &Path, held: &profile::EditGuard, it: Prepared, off: bool) -> Result<Value, OpError> {
    let Prepared { id, rel, staged, sha256, checked, origin, mut row, .. } = it;
    staged.put()?;
    // (its GameBanana origin, when it has one, written with its entry: never a mod installed without it)
    let origin = origin.map(|o| {
        serde_json::to_value(crate::gamebanana::Origin { sha256: sha256.clone(), ..o }).unwrap_or(Value::Null)
    });
    add_manual(dir, held, &id, &rel, origin.as_ref())?;
    if off {
        profile::edit_held(dir, held, |p| {
            if let Some(e) = p.entry_mut(&id) {
                e.set_on(false);
            }
            Ok(())
        })?;
    }
    // (put over a mod of that id with other files: what the player granted the old mod is not the new one's)
    let forgot = checked.as_ref().is_some_and(|h| h.as_deref() != Some(sha256.as_str()));
    if forgot {
        forget_grants(dir, held, &id)?;
    }
    row["replaced"] = json!(checked.is_some());
    row["grants_dropped"] = json!(forgot);
    if let Some(o) = origin {
        row["gamebanana"] = o;
    }
    Ok(row)
}

/// The folder of the mod an unpacked archive holds: the archive's root when it has `mod.toml`, else its one top folder
/// when that has it (files beside it that a file manager adds are left out of the archive already).
pub(crate) fn mod_root(dir: &Path) -> Option<PathBuf> {
    let manifest = api::manifest::file::NAME;
    if dir.join(manifest).is_file() {
        return Some(dir.to_path_buf());
    }
    let mut it = std::fs::read_dir(dir).ok()?.flatten();
    let (Some(one), None) = (it.next(), it.next()) else { return None };
    let p = one.path();
    (one.file_type().is_ok_and(|t| t.is_dir()) && p.join(manifest).is_file()).then_some(p)
}

/// The package `from` copied to `to` in parts: to a file beside it, then put over it (refused first when its disk
/// has no room; the copy removed when it fails).
fn copy_package(from: &Path, to: &Path) -> Result<(), OpError> {
    stage_package(from, to)?.put()
}

/// [`copy_package`]'s file beside `to`, copied, not yet in place.
fn stage_package(from: &Path, to: &Path) -> Result<Staged, OpError> {
    let fail = |p: &Path, e: &dyn std::fmt::Display| OpError::new("failed", format!("{}: {e}", p.display()));
    let dir = to.parent().ok_or_else(|| fail(to, &"no folder above it"))?;
    std::fs::create_dir_all(dir).map_err(|e| fail(dir, &e))?;
    let len = std::fs::metadata(from).map_err(|e| fail(from, &e))?.len();
    room_for(dir, len)?;
    let tmp = build_base::fsx::temporary(to);
    let staged = Staged::new(tmp.clone(), to);
    (|| -> std::io::Result<()> {
        let mut src = std::fs::File::open(from)?;
        let mut out = std::fs::File::create_new(&tmp)?;
        std::io::copy(&mut src, &mut out)?;
        out.sync_all()
    })()
    .map_err(|e| fail(to, &e))?;
    Ok(staged)
}

/// The trust file's acceptance, unsafe grants and confirmed origins of `id` dropped (its profile entry is gone or new).
fn forget_trust(dir: &Path, id: &str) -> Result<(), OpError> {
    let lock = profile::edit_lock(dir)?;
    forget_trust_held(dir, &lock, id)
}

/// [`forget_trust`] under the edit lock `_held` the caller holds.
fn forget_trust_held(dir: &Path, _held: &profile::EditGuard, id: &str) -> Result<(), OpError> {
    let mut t = profile::Trust::read(dir)?;
    t.forget(id)?;
    t.write()?;
    Ok(())
}

/// A mod's grants dropped: its entry's `granted`, and its trust file's acceptance and unsafe grants.
/// Under the edit lock `_held` the caller holds.
fn forget_grants(dir: &Path, _held: &profile::EditGuard, id: &str) -> Result<(), OpError> {
    // (the trust file's change made first, in memory: its one refusal comes before anything is written)
    let mut t = profile::Trust::read(dir)?;
    t.forget(id)?;
    let mut p = Profile::read(dir)?;
    if let Some(e) = p.entry_mut(id) {
        e.set_granted(&[]);
    }
    p.write()?;
    t.write()?;
    Ok(())
}

fn import(a: &PathArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let given = Path::new(&a.path);
    // (a .zip, a RAR or a 7z unpacked into a scratch folder of the cache with the archive rules, crate::unpack: this
    // import's own folder, removed when it is done)
    let scratch = ScratchDir::new(env.place().scratch())?;
    let unpacked =
        if given.is_file() { Some(crate::unpack::unpack(given, scratch.path(), env.cancelled)?) } else { None };
    let root = unpacked.as_deref().unwrap_or(given);
    // (a zip's own folder has no name of the player's: the zip's)
    let stem = given.file_stem().map(|s| s.to_string_lossy().into_owned());
    let found = crate::import::find(root);
    let result = found.and_then(|found| {
        if a.name.is_some() && found.len() != 1 {
            return Err(OpError::new("bad_args", format!("--name names one mod: {} holds {}", a.path, found.len())));
        }
        if let Some(n) =
            a.name.as_deref().filter(|n| n.trim().is_empty() || n.len() > 128 || n.chars().any(char::is_control))
        {
            return Err(OpError::new("bad_args", format!("{n:?} is not a mod's name")));
        }
        let zip_name = |d: &Path| (unpacked.is_some() && d == root).then(|| stem.clone()).flatten();
        let name_of = |d: &Path| a.name.clone().or_else(|| zip_name(d));
        if a.plan { plan_found(env, &found, name_of) } else { import_found(env, &found, name_of, &a.replace, |_| None) }
    });
    drop(scratch);
    result
}

/// Whether `src` is a mod of the profile's own `mods/` that the player switched off (not one only written down as
/// copied in): what it is imported into stays off.
fn switched_off(dir: &Path, src: &Path) -> Result<bool, OpError> {
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    let (Some(mods), Some(src)) = (canon(&dir.join("mods")), canon(src)) else { return Ok(false) };
    let Ok(rel) = src.strip_prefix(&mods) else { return Ok(false) };
    let Some(rel) = rel.to_str() else { return Ok(false) };
    let id = format!("local/{}", rel.replace('\\', "/"));
    Ok(Profile::read(dir)?.entry(&id).is_some_and(|e| !e.on() && !e.copied()))
}

/// The ids the emulator mods `found` would be imported as, refused when two would be one (nothing imported then).
fn import_ids(found: &[PathBuf], name_of: &impl Fn(&Path) -> Option<String>) -> Result<Vec<String>, OpError> {
    let ids: Vec<String> = found.iter().map(|src| crate::import::id_of(src, name_of(src).as_deref())).collect();
    for (k, id) in ids.iter().enumerate() {
        if let Some(j) = ids[..k].iter().position(|o| o == id) {
            return Err(OpError::refused(format!(
                "{} and {} would both be the mod {id}: nothing was imported. Import each folder alone, with --name to \
                 give one another name",
                found[j].display(),
                found[k].display()
            )));
        }
    }
    Ok(ids)
}

/// Refused, naming each, when any of the mods `ids` (each with whether it would replace one of the profile's) would
/// replace one that `replace` does not let it (`unset`: what not saying means for the op), before anything is written
/// (`verb`: the command the error tells the player to run again).
fn refuse_replacing(ids: &[(&str, bool)], replace: &Replace, unset: bool, verb: &str) -> Result<(), OpError> {
    let taken: Vec<&str> = ids.iter().filter(|(id, r)| *r && !replace.allows(id, unset)).map(|(id, _)| *id).collect();
    if taken.is_empty() {
        return Ok(());
    }
    let again: Vec<String> = taken.iter().map(|id| format!("--replace {id}")).collect();
    Err(OpError::refused(format!(
        "{} in the profile already and not named to be replaced: {verb} with {} (its grants go unless its files are the \
         same); nothing was written",
        taken.join(", "),
        again.join(" ")
    )))
}

/// The profile's mod `id` that a mod of that id would replace: its content hash as [`present_hash`] says it, or
/// `None` when there is none to replace. One only written down as copied in is none; for an import from `src`, nor
/// is the folder `src` itself ([`import_replaces`]).
fn replaced_by(env: &Env<'_, '_>, dir: &Path, id: &str, src: Option<&Path>) -> Result<Option<Option<String>>, OpError> {
    if let Some(src) = src {
        return import_replaces(env, dir, id, src);
    }
    let copied = Profile::read(dir)?.entry(id).is_some_and(profile::Entry::copied);
    Ok(present_hash(env, dir, id).filter(|_| !copied))
}

/// The profile's mod `id` that an import from `src` would replace: its content hash as [`present_hash`] says it, or
/// `None` when there is none to replace. One only written down as copied in is none, as for `add_file`; nor is the
/// folder `src` itself (a folder of the profile's own `mods/` converted in its place).
/// A profile that can't be read is an error, never taken as one without the mod: nothing is written over it then.
fn import_replaces(env: &Env<'_, '_>, dir: &Path, id: &str, src: &Path) -> Result<Option<Option<String>>, OpError> {
    let p = Profile::read(dir)?;
    let Some(e) = p.entry(id) else { return Ok(None) };
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    let itself = matches!(e.pin(), Some(Pin::Manual { ref path }) if canon(&dir.join(path)).is_some_and(|p| Some(p) == canon(src)));
    if e.copied() || itself {
        return Ok(None);
    }
    Ok(present_hash(env, dir, id))
}

/// What importing the emulator mods `found` would do, nothing written: for each, `{id, kind: "import", sha256,
/// replaces, same_content, code, permissions, left_out}` (`sha256`: the content hash the import gives it).
fn plan_found(
    env: &Env<'_, '_>,
    found: &[PathBuf],
    name_of: impl Fn(&Path) -> Option<String>,
) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    import_ids(found, &name_of)?;
    let mut out = Vec::new();
    for src in found {
        env.check()?;
        let mut made = crate::import::convert(src, name_of(src).as_deref())?;
        made.left_out.retain(|l| !found.iter().any(|f| f != src && f.starts_with(src) && src.join(l).starts_with(f)));
        let sha256 = made.hash()?;
        let present = import_replaces(env, &dir, &made.id, src)?;
        let same = present.as_ref().is_some_and(|h| h.as_deref() == Some(sha256.as_str()));
        let permissions: &[&str] = if made.exefs { &["exefs"] } else { &[] };
        out.push(json!({"id": made.id, "kind": "import", "sha256": sha256, "replaces": present.is_some(),
                        "same_content": same, "code": made.exefs, "permissions": permissions,
                        "left_out": made.left_out}));
    }
    Ok(Value::Array(out))
}

/// The emulator mods `found` imported into the profile's own `mods/`: refused, nothing written, when one would replace
/// a mod of the profile ([`import_replaces`]) that `replace` does not let it (not saying lets it, as `import` always
/// did). Each is converted beside its place first; then all are put in together ([`commit`]).
fn import_found(
    env: &Env<'_, '_>,
    found: &[PathBuf],
    name_of: impl Fn(&Path) -> Option<String>,
    replace: &Replace,
    origin_of: impl Fn(&Path) -> Option<crate::gamebanana::Origin>,
) -> Result<Value, OpError> {
    let dir = env.profile_dir()?;
    // (every id before anything is written: two mods of one id would leave the last alone, both reported imported)
    let ids = import_ids(found, &name_of)?;
    // (a profile that can't be read stops the import here)
    let checked =
        ids.iter().zip(found).map(|(id, src)| replaced_by(env, &dir, id, Some(src))).collect::<Result<Vec<_>, _>>()?;
    let pairs: Vec<(&str, bool)> = ids.iter().map(String::as_str).zip(checked.iter().map(Option::is_some)).collect();
    refuse_replacing(&pairs, replace, true, "import")?;
    let mut items = Vec::with_capacity(found.len());
    for (src, checked) in found.iter().zip(checked) {
        let name = name_of(src);
        items.push(prepare_import(env, &dir, (src, name.as_deref()), found, checked, origin_of(src))?);
    }
    let (out, failed) = commit(env, &dir, items)?;
    match failed {
        Some((_, e)) => Err(e),
        None => Ok(Value::Array(out)),
    }
}

/// What every known profile pins of the store: the `<cache>/mods` kind's "in use" (its collect step keeps these,
/// and mod-store's grace period, `mod_store::GRACE`, keeps a version's predecessor).
pub fn store_pins(cx: &BuilderCx<'_>) -> Result<Vec<mod_store::Ref>, OpError> {
    let pins = profile::source_pins(&profile::known_profiles(cx))?;
    Ok(pins.into_iter().map(|p| mod_store::Ref { id: p.id, version: Some(p.version), hash: Some(p.hash) }).collect())
}

/// The store collected: pins in, mod-store's report out (nothing removed when `dry_run`). The step a storage kind
/// for `<cache>/mods` wraps.
pub fn collect(cx: &BuilderCx<'_>, pins: &[mod_store::Ref], dry_run: bool) -> Result<mod_store::GcReport, OpError> {
    mod_store::Store::in_cache(&cx.cache_dir).gc(pins, SystemTime::now(), dry_run).map_err(|e| store_error(&e))
}

fn store_gc(a: &GcArgs, env: &Env<'_, '_>) -> Result<Value, OpError> {
    let report = collect(env.cx, &store_pins(env.cx)?, a.dry_run)?;
    // (GameBanana downloads a plan kept past their time: the next download reads none of them)
    if !a.dry_run {
        gamebanana::sweep_kept(env, gamebanana::KEPT_FOR);
    }
    let removed: Vec<&str> = report.removed.iter().map(|r| r.hash.as_str()).collect();
    Ok(json!({"removed": removed, "freed": report.freed, "dry_run": a.dry_run}))
}

pub(crate) mod gamebanana;

#[cfg(test)]
mod tests;
