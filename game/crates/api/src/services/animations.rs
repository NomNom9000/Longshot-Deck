//! `longshot/actors`' animations and faces: an actor's slots read (`animation`, `faceNames`), an animation played
//! (`play`, `expression`), a slot's speed held (`setAnimRate`), the animation controller's variables set
//! (`setAnimVar`), the game's own plays changed or cancelled by rules (`setAnimationRules`) and told (`animated`),
//! over `game_core::anim`. A held speed and a mod's rules are live effects in the journal: a mod that stops takes them
//! with it. One mod holds a slot's speed at once. An actor the list removes ends every speed held on it.

use game_sites::MainThread;

use crate::bindings::{
    ActorAnimation, AnimPlayOptions, AnimRateOptions, AnimSlots, AnimationResult, AnimationRule, AnimationSlot,
    GameMode, Permission,
};
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::journal::LiveKey;
use crate::script::ScriptHost;
use crate::value::{Handle, Json, ToValue};

use super::Services;

/// A mod's speeds held at once.
pub const RATES_PER_MOD: usize = 64;
/// A mod's rules at once.
pub const RULES_PER_MOD: usize = 16;
/// Different names the engine keeps for one mod.
pub const NAMES_PER_MOD: usize = 128;
/// The highest slot index a call may name.
pub const SLOT_MAX: i64 = 31;

/// One mod's held speed of one slot of one actor.
pub(crate) struct RateHold {
    owner: ModId,
    actor: Handle,
    address: u64,
    slot: u32,
    live: LiveKey,
}

/// One mod's rules.
pub(crate) struct RuleSet {
    owner: ModId,
    asks: Vec<game_core::anim::Ask>,
    live: LiveKey,
}

/// The animations' state of the actors service.
#[derive(Default)]
pub(crate) struct Anims {
    rates: Vec<RateHold>,
    rule_sets: Vec<RuleSet>,
    /// The names each mod has had kept (at most [`NAMES_PER_MOD`]).
    names: std::collections::BTreeMap<ModId, std::collections::BTreeSet<String>>,
    /// The states read in each actor's slots, until the list removes it or is emptied (no longer watched).
    seen: std::collections::HashMap<Handle, SeenStates>,
}

/// The states read in one actor's slots while its animation set was the one it has: the game found each of them, so it
/// finds it again, whether or not a record of its graphs names it. No more of them than the set has: no slot keeps the
/// name of a state the game did not find.
#[derive(Default)]
struct SeenStates {
    /// The set they were read with, by its graphs ([`game_core::anim::graphs`]).
    graphs: Vec<u64>,
    names: std::collections::BTreeSet<String>,
}

impl SeenStates {
    /// `name` read in a slot while the actor's set had `graphs`: with another set, what was read before is forgotten.
    /// With no graph read there is no set to tell another from, so nothing is kept.
    fn note(&mut self, name: &str, graphs: &[u64]) {
        if self.graphs != graphs {
            *self = Self { graphs: graphs.to_vec(), names: std::collections::BTreeSet::new() };
        }
        if !graphs.is_empty() && !self.names.contains(name) {
            self.names.insert(name.to_owned());
        }
    }

    /// Whether the state was read on the actor with the set it has now, of `graphs`.
    fn has(&self, name: &str, graphs: &[u64]) -> bool {
        self.graphs == graphs && self.names.contains(name)
    }
}

impl Anims {
    /// Nothing held or ruled.
    pub(crate) fn is_empty(&self) -> bool {
        self.rates.is_empty() && self.rule_sets.is_empty()
    }

    /// The actors' list was emptied, telling of no actor removed: no handle of it comes back, so their states go.
    pub(crate) fn list_emptied(&mut self) {
        self.seen.clear();
    }
}

/// The slot a call names, 0 to [`SLOT_MAX`].
fn slot_arg(slot: i64) -> ApiResult<u32> {
    u32::try_from(slot).ok().filter(|&s| i64::from(s) <= SLOT_MAX).ok_or_else(|| {
        ApiError::argument(format!("slot is 0 to {SLOT_MAX} (animSlots.body, face, voice, mask, or an index)"))
    })
}

fn name_arg(what: &str, name: &str) -> ApiResult<()> {
    if game_core::anim::name_ok(name) {
        Ok(())
    } else {
        Err(ApiError::argument(format!(
            "{what} is the animation state's name, 1 to {} bytes of printable ASCII with no space",
            game_core::anim::NAME_MAX - 1
        )))
    }
}

fn number_arg(what: &str, v: Option<f64>, max: f32) -> ApiResult<Option<f32>> {
    match v {
        None => Ok(None),
        Some(v) if v.is_finite() && (0.0..=f64::from(max)).contains(&v) => Ok(Some(narrow(v))),
        Some(_) => Err(ApiError::argument(format!("{what} is a finite number, 0 to {max}"))),
    }
}

#[allow(clippy::cast_possible_truncation, reason = "checked within its limits: the game's f32")]
fn narrow(v: f64) -> f32 {
    v as f32
}

fn is_link(type_name: &str) -> bool {
    type_name == "Player"
}

fn outcome(o: game_core::anim::Outcome) -> AnimationResult {
    match o {
        game_core::anim::Outcome::Played => AnimationResult::Played,
        game_core::anim::Outcome::Changed => AnimationResult::Changed,
        game_core::anim::Outcome::Cancelled => AnimationResult::Cancelled,
    }
}

impl Services {
    /// The slots' stable names (`animSlots`).
    pub(crate) fn anim_slots_value() -> AnimSlots {
        AnimSlots {
            body: i64::from(game_core::anim::SLOT_BODY),
            face: i64::from(game_core::anim::SLOT_FACE),
            voice: i64::from(game_core::anim::SLOT_VOICE),
            mask: i64::from(game_core::anim::SLOT_MASK),
        }
    }

    pub(crate) fn animation_read(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<Vec<AnimationSlot>>> {
        let main = cx.main()?;
        let Some(a) = Self::pose_actor(main, actor) else { return Ok(None) };
        let link = is_link(&a.type_name);
        let slots = game_core::anim::slots(a.address);
        self.anim_seen(actor, a.address, slots.as_deref().unwrap_or_default());
        Ok(slots.map(|slots| {
            slots
                .into_iter()
                .map(|s| AnimationSlot {
                    slot: i64::from(s.slot),
                    label: link.then(|| game_core::anim::slot_label(s.slot)).flatten().map(str::to_owned),
                    name: s.name,
                    rate: s.rate.map(f64::from),
                })
                .collect()
        }))
    }

    /// The states playing in the actor's slots remembered as its own ([`Anims::seen`]).
    fn anim_seen(&self, actor: Handle, address: u64, slots: &[game_core::anim::SlotRead]) {
        let mut playing = slots.iter().filter_map(|s| s.name.as_deref()).peekable();
        if playing.peek().is_none() {
            return;
        }
        let graphs = game_core::anim::graphs(address);
        let mut s = self.actors.borrow_mut();
        let seen = s.anims.seen.entry(actor).or_default();
        for name in playing {
            seen.note(name, &graphs);
        }
    }

    /// Whether the state was read on the actor, with the set it has now.
    fn anim_was_seen(&self, actor: Handle, address: u64, name: &str) -> bool {
        let s = self.actors.borrow();
        s.anims.seen.get(&actor).is_some_and(|seen| seen.has(name, &game_core::anim::graphs(address)))
    }

    pub(crate) fn anim_face_names(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<Vec<String>>> {
        let main = cx.main()?;
        let Some(a) = Self::pose_actor(main, actor) else { return Ok(None) };
        Ok(game_core::anim::face_names(a.address))
    }

    /// The actor, in play, for a call that asks the game to do something to its animations.
    fn anim_actor(&self, cx: &mut CallCx<'_>, actor: Handle) -> ApiResult<Option<game_core::actors::Actor>> {
        let main = cx.main()?;
        let Some(a) = Self::pose_actor(main, actor) else { return Ok(None) };
        if self.game_mode() != GameMode::Play {
            return Ok(None);
        }
        Ok(Some(a))
    }

    pub(crate) fn anim_play(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        slot: i64,
        name: &str,
        options: &AnimPlayOptions,
    ) -> ApiResult<bool> {
        let slot = slot_arg(slot)?;
        name_arg("name", name)?;
        let blend = number_arg("options.blend", options.blend, game_core::anim::BLEND_MAX)?;
        let rate = number_arg("options.rate", options.rate, game_core::anim::RATE_MAX)?;
        let Some(a) = self.anim_actor(cx, actor)? else { return Ok(false) };
        Self::slot_there(a.address, slot)?;
        let main = cx.main()?;
        // (the list misses the states no record names, the `Wait` of some characters: one the game played on this actor
        // is taken too, playing now or read by `animation` before)
        self.anim_seen(actor, a.address, &game_core::anim::slots(a.address).unwrap_or_default());
        if let Some(names) = game_core::anim::names(a.address)
            && !names.iter().any(|n| n == name)
            && !self.anim_was_seen(actor, a.address, name)
        {
            return Err(ApiError::argument(format!(
                "the actor's animation set has no state named {name:?} (it has {} of them: `faceNames` lists the face's)",
                names.len()
            )));
        }
        let holder = self.anim_keep(main, &cx.mod_id.clone(), name)?;
        Ok(game_core::anim::play(main, a.address, slot, holder, blend, rate))
    }

    pub(crate) fn anim_expression(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        name: &str,
        options: &AnimPlayOptions,
    ) -> ApiResult<bool> {
        name_arg("name", name)?;
        let blend = number_arg("options.blend", options.blend, game_core::anim::BLEND_MAX)?;
        let rate = number_arg("options.rate", options.rate, game_core::anim::RATE_MAX)?;
        let Some(a) = self.anim_actor(cx, actor)? else { return Ok(false) };
        let main = cx.main()?;
        let Some(face) = game_core::anim::face_slot(a.address) else {
            return Err(ApiError::argument("the actor has no face slot"));
        };
        let Some(faces) = game_core::anim::face_names(a.address) else {
            return Err(ApiError::argument("the actor's face animations cannot be read"));
        };
        if !faces.iter().any(|n| n == name) {
            let shown: Vec<&str> = faces.iter().take(24).map(String::as_str).collect();
            return Err(ApiError::argument(format!(
                "the actor has no face animation named {name:?}; it has {}{}",
                shown.join(", "),
                if faces.len() > shown.len() { ", ..." } else { "" }
            )));
        }
        let holder = self.anim_keep(main, &cx.mod_id.clone(), name)?;
        Ok(game_core::anim::play(main, a.address, face, holder, blend, rate))
    }

    /// The name kept for the mod: at most [`NAMES_PER_MOD`] different ones a mod, one mod not taking the session's.
    fn anim_keep(&self, main: &MainThread, id: &ModId, name: &str) -> ApiResult<u64> {
        {
            let mut s = self.actors.borrow_mut();
            let mine = s.anims.names.entry(id.clone()).or_default();
            if !mine.contains(name) && mine.len() >= NAMES_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod has at most {NAMES_PER_MOD} different animation names kept"
                )));
            }
        }
        let holder = game_core::anim::intern(main, name).map_err(Self::name_error)?;
        self.actors.borrow_mut().anims.names.entry(id.clone()).or_default().insert(name.to_owned());
        Ok(holder)
    }

    /// The slot is one the actor's controller has.
    fn slot_there(address: u64, slot: u32) -> ApiResult<()> {
        match game_core::anim::slot_total(address) {
            Some(n) if slot >= n => {
                Err(ApiError::argument(format!("the actor has {n} animation slots: slot is 0 to {}", n - 1)))
            }
            _ => Ok(()),
        }
    }

    fn name_error(e: game_core::anim::NameError) -> ApiError {
        match e {
            game_core::anim::NameError::Invalid => {
                ApiError::argument("the name is 1 to 63 bytes of printable ASCII, no space")
            }
            game_core::anim::NameError::Full => ApiError::limit(format!(
                "the engine keeps at most {} different animation names for the session",
                game_core::anim::NAMES_MAX
            )),
            game_core::anim::NameError::NoMemory => {
                ApiError::limit("the engine has no room left to keep an animation name")
            }
        }
    }

    pub(crate) fn anim_set_var(&self, cx: &mut CallCx<'_>, actor: Handle, name: &str, value: &Json) -> ApiResult<bool> {
        name_arg("name", name)?;
        let value = match value.to_value()? {
            serde_json::Value::Bool(b) => game_core::anim::VarValue::Bool(b),
            serde_json::Value::Number(n) => match (n.as_i64().and_then(|i| i32::try_from(i).ok()), n.as_f64()) {
                (Some(i), _) => game_core::anim::VarValue::Int(i),
                (None, Some(f)) if f.is_finite() && f.abs() <= 1e9 => game_core::anim::VarValue::Float(narrow(f)),
                _ => return Err(ApiError::argument("value is a number within +-1e9, or a boolean")),
            },
            _ => return Err(ApiError::argument("value is a number or a boolean")),
        };
        let Some(a) = self.anim_actor(cx, actor)? else { return Ok(false) };
        let main = cx.main()?;
        let holder = self.anim_keep(main, &cx.mod_id.clone(), name)?;
        Ok(game_core::anim::set_var(main, a.address, holder, value))
    }

    pub(crate) fn anim_stop(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        slot: i64,
        options: &AnimPlayOptions,
    ) -> ApiResult<bool> {
        let slot = slot_arg(slot)?;
        let blend = number_arg("options.blend", options.blend, game_core::anim::BLEND_MAX)?;
        let Some(a) = self.anim_actor(cx, actor)? else { return Ok(false) };
        Self::slot_there(a.address, slot)?;
        Ok(game_core::anim::stop(cx.main()?, a.address, slot, blend))
    }

    pub(crate) fn anim_set_rate(&self, cx: &mut CallCx<'_>, actor: Handle, slot: i64, rate: f64) -> ApiResult<bool> {
        let slot = slot_arg(slot)?;
        let rate = number_arg("rate", Some(rate), game_core::anim::RATE_MAX)?.unwrap_or(1.0);
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        {
            let s = self.actors.borrow();
            if let Some(o) = s.anims.rates.iter().find(|r| r.owner != id && r.actor == actor && r.slot == slot) {
                return Err(ApiError::argument(format!(
                    "the slot's speed is held by another mod ({}): it stays as that mod set it",
                    o.owner
                )));
            }
            let again = s.anims.rates.iter().any(|r| r.owner == id && r.actor == actor && r.slot == slot);
            if !again && s.anims.rates.iter().filter(|r| r.owner == id).count() >= RATES_PER_MOD {
                return Err(ApiError::limit(format!(
                    "a mod holds at most {RATES_PER_MOD} speeds at once (clearAnimRate first)"
                )));
            }
        }
        let Some(a) = self.anim_actor(cx, actor)? else { return Ok(false) };
        Self::slot_there(a.address, slot)?;
        if !game_core::anim::set_rate(main, a.address, slot, rate) {
            return Ok(false);
        }
        if self.actors.borrow().anims.rates.iter().any(|r| r.owner == id && r.actor == actor && r.slot == slot) {
            return Ok(true); // (the same mod's speed again: its live effect stands)
        }
        let what = if a.type_name.is_empty() { "an actor".to_owned() } else { a.type_name.clone() };
        let owner = id.clone();
        let live = self.live_add(main, &id, format!("the speed of slot {slot} of {what}"), move |s, main| {
            s.anim_rate_drop(main, &owner, actor, Some(slot));
        });
        self.actors.borrow_mut().anims.rates.push(RateHold { owner: id, actor, address: a.address, slot, live });
        Ok(true)
    }

    /// This mod's speeds on the actor (one slot's, or all) ended: their live effects' keys.
    fn anim_rate_drop(&self, main: &MainThread, id: &ModId, actor: Handle, slot: Option<u32>) -> Vec<LiveKey> {
        let mut s = self.actors.borrow_mut();
        let mut keys = Vec::new();
        s.anims.rates.retain(|r| {
            let gone = &r.owner == id && r.actor == actor && slot.is_none_or(|x| x == r.slot);
            if gone {
                game_core::anim::clear_rate(main, r.address, Some(r.slot));
                keys.push(r.live);
            }
            !gone
        });
        keys
    }

    pub(crate) fn anim_clear_rate(
        &self,
        cx: &mut CallCx<'_>,
        actor: Handle,
        options: &AnimRateOptions,
    ) -> ApiResult<bool> {
        let slot = options.slot.map(slot_arg).transpose()?;
        let main = cx.main()?;
        let keys = self.anim_rate_drop(main, cx.mod_id, actor, slot);
        let any = !keys.is_empty();
        for k in keys {
            self.live_end(k);
        }
        Ok(any)
    }

    pub(crate) fn anim_set_rules(&self, cx: &mut CallCx<'_>, rules: &[AnimationRule]) -> ApiResult<bool> {
        if rules.is_empty() {
            return self.anim_clear_rules(cx);
        }
        if rules.len() > RULES_PER_MOD {
            return Err(ApiError::limit(format!("a mod sets at most {RULES_PER_MOD} animation rules")));
        }
        let main = cx.main()?;
        let id = cx.mod_id.clone();
        {
            let s = self.actors.borrow();
            let others: usize = s.anims.rule_sets.iter().filter(|x| x.owner != id).map(|x| x.asks.len()).sum();
            if others + rules.len() > game_core::anim::RULES_MAX {
                return Err(ApiError::limit(format!(
                    "the mods together set at most {} animation rules",
                    game_core::anim::RULES_MAX
                )));
            }
        }
        // (every check before a name is kept: a refused call keeps none)
        for r in rules {
            Self::anim_check(r)?;
        }
        if !game_core::anim::features().hook {
            return Ok(false);
        }
        let mut asks = Vec::with_capacity(rules.len());
        for r in rules {
            asks.push(self.anim_ask(main, &id, r)?);
        }
        let had = self.actors.borrow().anims.rule_sets.iter().position(|x| x.owner == id);
        match had {
            Some(i) => self.actors.borrow_mut().anims.rule_sets[i].asks = asks,
            None => {
                let owner = id.clone();
                let live = self.live_add(main, &id, "animation rules".to_owned(), move |s, main| {
                    s.anim_rules_drop(main, &owner);
                });
                self.actors.borrow_mut().anims.rule_sets.push(RuleSet { owner: id, asks, live });
            }
        }
        self.anim_push_rules(main);
        Ok(true)
    }

    /// A rule's fields checked, nothing kept.
    fn anim_check(r: &AnimationRule) -> ApiResult<()> {
        r.slot.map(slot_arg).transpose()?;
        for n in [&r.name, &r.replace].into_iter().flatten() {
            name_arg("rule.name and rule.replace are", n)?;
        }
        number_arg("rule.blend", r.blend, game_core::anim::BLEND_MAX)?;
        number_arg("rule.rate", r.rate, game_core::anim::RATE_MAX)?;
        if !r.cancel.unwrap_or(false) && r.replace.is_none() && r.blend.is_none() && r.rate.is_none() {
            return Err(ApiError::argument(
                "a rule cancels the play (`cancel`) or changes it (`replace`, `blend`, `rate`)",
            ));
        }
        Ok(())
    }

    fn anim_ask(&self, main: &MainThread, id: &ModId, r: &AnimationRule) -> ApiResult<game_core::anim::Ask> {
        let text = |what: &str, v: &Option<String>| -> ApiResult<Option<String>> {
            match v {
                Some(s) if s.is_empty() || s.len() > 128 => {
                    Err(ApiError::argument(format!("rule.{what} is 1 to 128 bytes")))
                }
                other => Ok(other.clone()),
            }
        };
        let slot = r.slot.map(slot_arg).transpose()?.map(|s| i32::try_from(s).unwrap_or(0));
        if let Some(n) = &r.name {
            name_arg("rule.name", n)?;
        }
        let replace = match &r.replace {
            Some(n) => {
                name_arg("rule.replace", n)?;
                self.anim_keep(main, id, n)?;
                Some(n.clone())
            }
            None => None,
        };
        let blend = number_arg("rule.blend", r.blend, game_core::anim::BLEND_MAX)?;
        let rate = number_arg("rule.rate", r.rate, game_core::anim::RATE_MAX)?;
        let cancel = r.cancel.unwrap_or(false);
        if !cancel && replace.is_none() && blend.is_none() && rate.is_none() {
            return Err(ApiError::argument(
                "a rule cancels the play (`cancel`) or changes it (`replace`, `blend`, `rate`)",
            ));
        }
        Ok(game_core::anim::Ask {
            filter: game_core::anim::Filter {
                type_name: text("type", &r.r#type)?,
                file: text("file", &r.file)?,
                key: text("key", &r.key)?,
            },
            slot,
            name: r.name.clone(),
            cancel,
            replace,
            blend,
            rate,
        })
    }

    /// Every mod's rules, in the mods' load order, handed to the game side.
    fn anim_push_rules(&self, main: &MainThread) {
        let order = std::rc::Rc::clone(&self.load_order.borrow());
        let s = self.actors.borrow();
        let mut all = Vec::new();
        for id in order.iter() {
            if let Some(x) = s.anims.rule_sets.iter().find(|x| &x.owner == id) {
                all.extend(x.asks.iter().cloned());
            }
        }
        // (a mod the load order does not name yet: after the rest)
        for x in s.anims.rule_sets.iter().filter(|x| !order.contains(&x.owner)) {
            all.extend(x.asks.iter().cloned());
        }
        game_core::anim::set_rules(main, all);
    }

    /// This mod's rules ended: their live effect's key, `None` when it had none.
    fn anim_rules_drop(&self, main: &MainThread, id: &ModId) -> Option<LiveKey> {
        let key = {
            let mut s = self.actors.borrow_mut();
            let i = s.anims.rule_sets.iter().position(|x| &x.owner == id)?;
            s.anims.rule_sets.remove(i).live
        };
        self.anim_push_rules(main);
        Some(key)
    }

    pub(crate) fn anim_clear_rules(&self, cx: &mut CallCx<'_>) -> ApiResult<bool> {
        let main = cx.main()?;
        Ok(self.live_end(self.anim_rules_drop(main, cx.mod_id)))
    }

    /// The list removed the actor: every speed held on it ends, and its states are forgotten.
    pub(crate) fn anims_actor_gone(&self, main: &MainThread, actor: Handle) {
        self.actors.borrow_mut().anims.seen.remove(&actor);
        let gone: Vec<(LiveKey, u64, u32)> = {
            let mut s = self.actors.borrow_mut();
            let mut gone = Vec::new();
            s.anims.rates.retain(|r| {
                let keep = r.actor != actor;
                if !keep {
                    gone.push((r.live, r.address, r.slot));
                }
                keep
            });
            gone
        };
        for (k, address, slot) in gone {
            game_core::anim::clear_rate(main, address, Some(slot));
            self.live_end(k);
        }
    }

    /// The frame's tables published, the actors a rule names found by their type, file or key.
    pub(crate) fn anims_frame(&self, main: &MainThread) {
        game_core::anim::frame(main, &mut |f| {
            let n = game_core::actors::count(main);
            (0..n)
                .filter_map(|i| game_core::actors::at(main, i))
                .filter(|a| {
                    f.type_name.as_ref().is_none_or(|t| &a.type_name == t)
                        && f.file.as_ref().is_none_or(|x| &a.file == x)
                        && f.key.as_ref().is_none_or(|k| *k == super::actors::key_of(a))
                })
                .map(|a| a.address)
                .collect()
        });
    }

    /// The plays noted since the last frame, told as `animated` events.
    pub(crate) fn fire_animated(&mut self, main: &MainThread, scripts: &mut dyn ScriptHost) {
        loop {
            let notes = game_core::anim::take(main, 64);
            let n = notes.len();
            if n > 0 {
                let mut by: std::collections::HashMap<u64, game_core::actors::Actor> = std::collections::HashMap::new();
                for i in 0..game_core::actors::count(main) {
                    if let Some(a) = game_core::actors::at(main, i)
                        && let Some(c) = game_core::anim::controller(a.address)
                    {
                        by.insert(c, a);
                    }
                }
                for p in notes {
                    let Some(a) = by.get(&p.controller) else { continue };
                    let slot = u32::try_from(p.slot).unwrap_or(u32::MAX);
                    let e = ActorAnimation {
                        actor: super::actors::handle_of(a),
                        key: super::actors::key_of(a),
                        r#type: a.type_name.clone(),
                        file: a.file.clone(),
                        slot: i64::from(p.slot),
                        label: is_link(&a.type_name)
                            .then(|| game_core::anim::slot_label(slot))
                            .flatten()
                            .map(str::to_owned),
                        name: p.name,
                        blend: p.blend.map(f64::from),
                        rate: f64::from(p.rate),
                        flags: i64::from(p.flags),
                        result: outcome(p.outcome),
                        frame: self.frame_no(),
                    };
                    scripts.fire(main, self, crate::bindings::EventId::ActorsAnimated as u16, &e.to_value(), None);
                }
            }
            if n < 64 {
                break;
            }
        }
    }

    /// Whether a running mod that holds `actors.read` listens to `animated`.
    pub(crate) fn animated_listened(&self, scripts: &mut dyn ScriptHost) -> bool {
        self.perms.borrow().running_bits() & Permission::ActorsRead.bit() != 0
            && scripts
                .subscriptions(crate::bindings::EventId::ActorsAnimated as u16)
                .iter()
                .any(|(id, _)| self.holds_p(id, Permission::ActorsRead))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::game::tests::Deaf;

    const SET: [u64; 2] = [0x100, 0x200];

    /// A state counts for the set it was read with: another set forgets it, even the first one come back.
    #[test]
    fn the_states_read_are_forgotten_with_the_set() {
        let mut seen = SeenStates::default();
        seen.note("Wait", &SET[..1]);
        seen.note("Talk", &SET[..1]);
        assert!(seen.has("Wait", &SET[..1]) && seen.has("Talk", &SET[..1]));
        assert!(!seen.has("Wait", &SET) && !seen.has("Wait", &SET[1..]), "not read with this set");
        seen.note("Talk", &SET);
        assert!(seen.has("Talk", &SET) && !seen.has("Wait", &SET), "read again with the new set, or not");
        seen.note("Talk", &SET[..1]);
        assert!(!seen.has("Wait", &SET[..1]), "the set it had, but another in between");
    }

    /// With no graph read there is no set: a state read then counts for none.
    #[test]
    fn a_state_read_with_no_graph_counts_for_no_set() {
        let mut seen = SeenStates::default();
        seen.note("Wait", &[]);
        assert!(!seen.has("Wait", &SET) && !seen.has("Wait", &[]));
    }

    /// The list removed an actor: its states go, another's stay.
    #[test]
    fn the_states_read_go_with_their_actor() {
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()));
        let (gone, stays) = (Handle { ty: 0, id: 7, generation: 1 }, Handle { ty: 0, id: 8, generation: 1 });
        for h in [gone, stays] {
            s.actors.get_mut().anims.seen.entry(h).or_default().note("Wait", &SET);
        }
        s.anims_actor_gone(&main, gone);
        let seen = &s.actors.get_mut().anims.seen;
        assert!(!seen.contains_key(&gone) && seen[&stays].has("Wait", &SET));
    }

    /// The last mod that reads the actors stops: the list is emptied, with no actor told removed, and the states read on
    /// its actors go with it.
    #[test]
    fn the_states_read_go_when_the_actors_are_no_longer_watched() {
        host_sys::fake::reset();
        game_core::locations::fake::reset();
        // (the list is watched only where the actors' update was found, a function of the game's)
        host_sys::fake::add_function(0x8400_0000, |_| host_sys::call::CallResult::default());
        game_core::locations::fake::set(game_core::locations::Location::actors_update, 0x8400_0000);
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()));
        let id = ModId::new("local/reader");
        let m = crate::manifest::parse(
            br#"{"id":"local/reader","name":"R","version":"1.0.0","permissions":["actors.read"]}"#,
            crate::manifest::Reader::Player,
        )
        .unwrap();
        let grants = crate::perms::Grants::from_names(["actors.read"]);
        s.mod_starting(&main, &id, &std::sync::Arc::new(m), &grants, false);
        s.actors_step(&main, &mut Deaf);
        assert!(game_core::actors::watching(), "a mod reads the actors");
        s.actors.get_mut().anims.seen.entry(Handle { ty: 0, id: 7, generation: 1 }).or_default().note("Wait", &SET);
        s.actors_step(&main, &mut Deaf);
        assert_eq!(s.actors.get_mut().anims.seen.len(), 1, "kept while the list is watched");
        s.mod_stopped(&main, &id);
        s.actors_step(&main, &mut Deaf);
        assert!(!game_core::actors::watching());
        assert!(s.actors.get_mut().anims.seen.is_empty(), "forgotten with the list");
    }
}
