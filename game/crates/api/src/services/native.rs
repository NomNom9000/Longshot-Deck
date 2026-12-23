//! What a native system mod reaches past the script API (the cheats mod): each
//! call refuses any mod that is not a system mod.
//!
//! - memory written and read at once, in order (a cheat's writes land in the frame they run, never queued),
//!   ordinary writes journaled as a script's are, temporary object overrides journaled as live effects;
//! - the main module's and the heap's bases and the main module's code end (a cheat's addresses are relative to them);
//! - the player's buttons as raw `HidNpadButton` bits (the order Atmosphere's cheats test);
//! - the game's build id, and whether mods were on at the start (Safe start: off);
//! - the other mods' `cheats/` files, listed;
//! - handlers on the game's hook sites its manifest lists ([`ModApi::site_handler`]), and the log;
//! - draw suppression by graphics program key ([`ModGfx::skip_draws`]).
//!
//! And, for any built-in mod, `longshot/gfx`'s output effects over the shaders it carries and its `gfx.programs` hooks
//! ([`ModApi::gfx`]): the script API's own code, a script mod's checks.

use std::path::{Path, PathBuf};

use crate::disk::EntryKind;
use crate::error::{ApiError, ApiResult};

use super::gfx::ShaderFiles;
use super::{LogLevel, ModApi, Services};
use crate::bindings::{EffectInfo, Permission, RendererState};
use crate::journal::Live;
use crate::value::Handle;

/// The `HidNpadButton` bit of each button, in the API's order (A, B, X, Y, L, R, ZL, ZR, Plus, Minus, the left
/// stick's press, the right's, the d-pad's left, up, right, down): the host's map, `host_sys::input`'s.
pub const HID_BITS: [u32; 16] = host_sys::input::HID_BITS;

/// A pad's buttons in the API's order as `HidNpadButton` bits.
#[must_use]
pub fn hid_buttons(api: u32) -> u64 {
    u64::from(host_sys::input::hid_from_api(api))
}

/// What the loader tells the services at its start, for the native mods.
#[derive(Debug, Clone, Default)]
pub(crate) struct StartInfo {
    pub(crate) mods_dir: PathBuf,
    pub(crate) mods_on: bool,
    /// The folders of the mods that are held: nothing of theirs runs.
    pub(crate) held: Vec<PathBuf>,
}

/// A handler on a game site a system mod put on ([`ModApi::site_handler`]).
#[derive(Debug)]
#[must_use = "dropping it leaves the handler on until the mod stops; keep it to take it off sooner"]
pub struct SiteHandler {
    handle: game_sites::HandlerHandle,
    key: crate::journal::LiveKey,
}

/// One cheats file of another mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheatFile {
    /// The mod's folder's name.
    pub owner: String,
    /// The file (`<mods>/<name>/cheats/<build id>.txt`).
    pub path: PathBuf,
}

impl Services {
    /// A native mod's manifest, at its start (the loader's): [`ModApi::manifest`], and its sites the only ones
    /// [`ModApi::site_handler`] takes.
    pub fn set_native(&self, id: &crate::call::ModId, manifest: &'static crate::mods::Manifest) {
        self.natives.borrow_mut().insert(id.clone(), manifest);
    }

    /// The loader's start: where the mods are, whether they are on (`false` in Safe start), and the folders of those it
    /// holds.
    pub fn set_start(&self, mods_dir: &Path, mods_on: bool, held: Vec<PathBuf>) {
        *self.start.borrow_mut() = Some(StartInfo { mods_dir: mods_dir.to_path_buf(), mods_on, held });
    }

    /// Every `cheats/*.txt` of the mods' folders (`<mods>/<name>/cheats/`, and the emulators' layout
    /// `<mods>/contents/<title id>/<name>/cheats/`), sorted, the folder `except` and the mods the loader holds left out.
    pub(crate) fn cheat_files(&self, except: &str) -> Vec<CheatFile> {
        let Some(StartInfo { mods_dir: root, held, .. }) = self.start.borrow().clone() else { return Vec::new() };
        let mut out = Vec::new();
        let mut folders: Vec<(String, PathBuf)> = Vec::new();
        let dirs = |p: &Path| -> Vec<String> {
            self.disk
                .list(p)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.kind == EntryKind::Dir)
                .filter_map(|e| e.name)
                .filter(|n| !n.starts_with('.'))
                .collect()
        };
        for name in dirs(&root) {
            if name.eq_ignore_ascii_case("contents") {
                for title in dirs(&root.join(&name)) {
                    let t = root.join(&name).join(&title);
                    for m in dirs(&t) {
                        folders.push((m.clone(), t.join(m)));
                    }
                }
            } else {
                folders.push((name.clone(), root.join(name)));
            }
        }
        for (name, dir) in folders {
            // (a mod with a manifest never brings cheats: the C's rule)
            if name == except
                || self.disk.kind(&dir.join(crate::manifest::file::NAME)).is_some()
                || held.iter().any(|h| crate::loader::same_path(h, &dir))
            {
                continue;
            }
            let cheats = dir.join("cheats");
            for e in self.disk.list(&cheats).unwrap_or_default() {
                if e.kind == EntryKind::File
                    && let Some(n) = e.name.filter(|n| n.to_ascii_lowercase().ends_with(".txt"))
                {
                    out.push(CheatFile { owner: name.clone(), path: cheats.join(n) });
                }
            }
        }
        out.sort_by(|a, b| (&a.owner, &a.path).cmp(&(&b.owner, &b.path)));
        out
    }
}

impl ModApi<'_> {
    /// Its manifest, its `mod.toml` as the native mods' registry parsed it: set by the loader at its start.
    #[must_use]
    pub fn manifest(&self) -> Option<&'static crate::mods::Manifest> {
        self.services.natives.borrow().get(self.id).copied()
    }

    /// `handler` put on the game's hook site `site` at `priority` (lower runs first), for a mod whose manifest lists
    /// the site, by the tiers every mod's handlers have (docs/dev/reference/hooks.md#permissions): at a site of its own
    /// `hooks.unsafe`, at the core's `hooks.change`, never at another mod's. Native code runs anything at the hit, so
    /// what it reaches is the mod's code's; the permissions say what it may be pointed at. Taken off by the undo
    /// journal when the mod stops. An outcome site refuses it (game/DESIGN.md, Site chains).
    pub fn site_handler(
        &mut self,
        site: &str,
        priority: i32,
        handler: game_sites::SharedSiteFn,
    ) -> ApiResult<SiteHandler> {
        self.site_handler_of(site, priority, game_sites::Handler::Shared(handler))
    }

    /// [`Self::site_handler`] with a plain function, which needs no state of its own: a lone one on a site with no
    /// other callback is called with no chain to walk, as cheap as an engine callback.
    pub fn site_handler_fn(&mut self, site: &str, priority: i32, f: game_sites::SiteFn) -> ApiResult<SiteHandler> {
        self.site_handler_of(site, priority, game_sites::Handler::Fn(f))
    }

    fn site_handler_of(&mut self, site: &str, priority: i32, handler: game_sites::Handler) -> ApiResult<SiteHandler> {
        let listed = self.manifest().is_some_and(|m| m.sites.contains(&site));
        if !listed {
            return Err(ApiError::argument(format!("the site {site} is not one of the mod's manifest's sites")));
        }
        let id = game_sites::SiteId::by_name(site)
            .ok_or_else(|| ApiError::not_available(&format!("the hook site {site}")))?;
        let owner = id.owner();
        let own = !owner.is_empty() && owner != site_table::CORE;
        if own && owner != self.id.as_str() {
            return Err(ApiError::argument(format!(
                "the site {site} is {owner}'s: a mod uses the game's sites and its own"
            )));
        }
        self.require(if own { Permission::HooksUnsafe } else { Permission::HooksChange })?;
        let handle = game_sites::chain::add(id, priority, handler).map_err(|e| {
            ApiError::new(crate::error::ErrorClass::Host, format!("the site {site} refused the handler: {e}"))
        })?;
        let key = self.services.journal.borrow_mut().live(
            self.main,
            self.id,
            Live {
                what: format!("handler on {site}"),
                // (a hook already in the chain may still run it: the chain lets the closure go after the grace period)
                undo: Box::new(move |_, _| {
                    game_sites::chain::remove(handle);
                }),
            },
        );
        Ok(SiteHandler { handle, key })
    }

    /// A handler [`Self::site_handler`] put on, taken off before the mod stops (its journal entry ended).
    pub fn site_handler_remove(&mut self, handler: SiteHandler) {
        game_sites::chain::remove(handler.handle);
        self.services.live_end(handler.key);
    }

    /// `game.state()`: the game's mode, map, age and time of day now (`state.read`).
    pub fn game_state(&self) -> ApiResult<crate::bindings::GameState> {
        self.require(Permission::StateRead)?;
        Ok(self.services.game_state_now())
    }

    /// A line in the game's log, under the mod's id.
    pub fn log(&self, level: LogLevel, text: &str) {
        let line = format!("{}: {text}", self.id);
        match level {
            LogLevel::Debug | LogLevel::Info => host_sys::log::info(&line),
            LogLevel::Warn => host_sys::log::warn(&line),
            LogLevel::Error => host_sys::log::error(&line),
        }
    }

    fn system_only(&self, what: &str) -> ApiResult<()> {
        if self.services.is_system(self.id) {
            Ok(())
        } else {
            Err(ApiError::permission(&format!("{what} (a system mod's only)")))
        }
    }

    /// Bytes written into the game's memory now, journaled (a system mod's only; the address checked as
    /// `memory.write` checks it).
    pub fn memory_write_now(&mut self, address: u64, data: &[u8]) -> ApiResult<()> {
        self.system_only("memory written at once")?;
        self.services.memory_write_now(self.main, self.id, address, data)
    }

    /// Override a byte on a live object. On unload, restore it only if the caller still identifies the same
    /// object in the same playthrough and the byte still holds this override. End it with `journal().done(key)` when the object
    /// goes away or the mod takes the override down itself.
    pub fn memory_override_byte(
        &mut self,
        address: u64,
        before: u8,
        after: u8,
        still_current: impl FnOnce(&Services) -> bool + Send + 'static,
    ) -> ApiResult<crate::journal::LiveKey> {
        self.system_only("a live memory override")?;
        let serial = self.services.storage.get_mut().save_serial();
        self.services.memory_replace_byte(address, before, after)?;
        Ok(self.services.live_add(self.main, self.id, "live memory override".into(), move |services, _| {
            if services.storage.borrow().save_serial() == serial && still_current(services) {
                let _ = services.memory_replace_byte(address, after, before);
            }
        }))
    }

    /// Bytes of the game's memory read now (a system mod's only).
    pub fn memory_read_now(&mut self, address: u64, out: &mut [u8]) -> ApiResult<()> {
        self.system_only("memory read at once")?;
        self.services.memory_read_now(address, out)
    }

    /// The main module's base, its code's end and the heap's base, as the host maps them (a system mod's only).
    pub fn memory_bases(&self) -> ApiResult<(u64, u64, u64)> {
        self.system_only("the memory's bases")?;
        let m = self
            .services
            .hosts()
            .memory
            .clone()
            .ok_or_else(|| ApiError::not_available("the game's memory (no host mapping)"))?;
        Ok((m.main_base(), m.main_code_end(), m.heap_base()))
    }

    /// The player's buttons this frame as `HidNpadButton` bits; `None` when none was read yet (a system mod's only;
    /// the pad is read while some running mod holds `input.read`, as the cheats mod's manifest does).
    pub fn pad_hid(&self) -> ApiResult<Option<u64>> {
        self.system_only("the raw pad")?;
        Ok(match game_core::pad::last() {
            game_core::pad::PadRead::Read(p) => Some(hid_buttons(p.buttons & 0xffff)),
            _ => None,
        })
    }

    /// The game's build id (lowercase hex), as Atmosphere names a cheats file.
    #[must_use]
    pub fn build_id(&self) -> String {
        host_sys::info::build_id().to_ascii_lowercase()
    }

    /// Whether mods were on at the start (`false` in Safe start).
    #[must_use]
    pub fn mods_on_at_start(&self) -> bool {
        self.services.start.borrow().as_ref().is_some_and(|s| s.mods_on)
    }

    /// The other mods' cheats files (a system mod's only).
    pub fn cheat_files(&self) -> ApiResult<Vec<CheatFile>> {
        self.system_only("other mods' cheats")?;
        Ok(self.services.cheat_files(self.id.as_str()))
    }
}

/// A built-in mod's screen effects, through `longshot/gfx`'s own code (a script mod's `gfx.outputEffect`,
/// `Effect.set`, `info` and `release`): the shaders are the ones it carries, its `effects/*.glsl`, compiled and
/// checked as a script mod's are.
pub struct ModGfx<'m, 'a> {
    api: &'m mut ModApi<'a>,
}

impl<'a> ModApi<'a> {
    /// Its screen effects (`longshot/gfx`; the permission `gfx.shader` for each call that makes or changes one).
    pub fn gfx(&mut self) -> ModGfx<'_, 'a> {
        ModGfx { api: self }
    }
}

impl ModGfx<'_, '_> {
    /// `gfx.outputEffect(options)` over the shaders in `files` (path, bytes).
    pub fn output_effect(&mut self, options: &serde_json::Value, files: &[(&str, &[u8])]) -> ApiResult<Handle> {
        self.api.require(Permission::GfxShader)?;
        let a = &mut *self.api;
        a.services.output_effect_make(a.main, a.id, options, ShaderFiles::Given(files))
    }

    /// `Effect.set(params)`.
    pub fn set(&mut self, effect: Handle, params: &serde_json::Value) -> ApiResult<()> {
        self.api.require(Permission::GfxShader)?;
        self.api.services.effect_params_set(self.api.id, effect, params)
    }

    /// `Effect.setSplit(split)`: the before/after line, a share of the width.
    pub fn set_split(&mut self, effect: Handle, split: Option<f64>) -> ApiResult<()> {
        self.api.require(Permission::GfxShader)?;
        self.api.services.effect_split_set(self.api.id, effect, split)
    }

    /// `Effect.info()`.
    pub fn info(&self, effect: Handle) -> ApiResult<EffectInfo> {
        self.api.services.effect_info_of(self.api.id, effect)
    }

    /// `Effect.release()`.
    pub fn release(&mut self, effect: Handle) {
        self.api.services.effect_release(self.api.id, effect);
    }

    /// `gfx.renderer()`: the renderer's state now.
    #[must_use]
    pub fn renderer(&self) -> RendererState {
        self.api.services.renderer_state()
    }
    /// `gfx.programs.watch(program)` (`gfx.seen`).
    pub fn watch(&mut self, program: &str) -> ApiResult<Handle> {
        self.api.require(Permission::GfxSeen)?;
        let a = &mut *self.api;
        a.services.program_watch(a.main, a.id, program)
    }

    /// Omit the programs' graphics draws until their hooks are released or the system mod stops.
    /// A failed batch adds no hooks. Dispatches still run, but can read a skipped draw's missing output.
    pub fn skip_draws(&mut self, programs: &[u64]) -> ApiResult<Vec<Handle>> {
        self.api.system_only("skipping graphics draws")?;
        self.api.services.program_skip_draws(self.api.main, self.api.id, programs)
    }

    /// `gfx.programs.seen(program, presents)` (`gfx.seen`).
    pub fn seen(&self, program: &str, presents: i64) -> ApiResult<bool> {
        self.api.require(Permission::GfxSeen)?;
        self.api.services.program_seen(self.api.id, program, presents)
    }

    /// `gfx.programs.afterDraw(program, options)` over the shaders in `files` (`gfx.afterdraw` and `gfx.shader`).
    pub fn after_draw(
        &mut self,
        program: &str,
        options: &serde_json::Value,
        files: &[(&str, &[u8])],
    ) -> ApiResult<Handle> {
        self.api.require(Permission::GfxAfterdraw)?;
        self.api.require(Permission::GfxShader)?;
        let a = &mut *self.api;
        a.services.program_after_draw(a.main, a.id, program, options, ShaderFiles::Given(files))
    }

    /// `gfx.programs.blendHistory(program, options)` (`gfx.afterdraw`).
    pub fn blend_history(&mut self, program: &str, options: &serde_json::Value) -> ApiResult<Handle> {
        self.api.require(Permission::GfxAfterdraw)?;
        let a = &mut *self.api;
        a.services.program_history(a.main, a.id, program, options)
    }

    /// `gfx.programs.overridePipeline(options)` (`gfx.pipeline`).
    pub fn override_pipeline(&mut self, options: &serde_json::Value) -> ApiResult<Handle> {
        self.api.require(Permission::GfxPipeline)?;
        let a = &mut *self.api;
        a.services.program_pipeline(a.main, a.id, options)
    }

    /// `gfx.programs.patchCurve(options)` (`gfx.curve`), the curve as operations ([`super::curve::CurveBuilder`]).
    pub fn patch_curve(&mut self, patch: &super::gfx_programs::CurvePatch) -> ApiResult<Handle> {
        self.api.require(Permission::GfxCurve)?;
        let a = &mut *self.api;
        a.services.program_curve(a.main, a.id, patch)
    }

    /// `gfx.programs.scaleConstant(program, options)` (`gfx.constants`).
    pub fn scale_constant(&mut self, program: &str, options: &serde_json::Value) -> ApiResult<Handle> {
        self.api.require(Permission::GfxConstants)?;
        let a = &mut *self.api;
        a.services.program_constant(a.main, a.id, program, options)
    }

    /// Keep a positive uniform above or at the given minimum in this program's copy only.
    pub fn constant_minimum(&mut self, program: u64, buffer: u32, word: u32, minimum: f32) -> ApiResult<Handle> {
        self.api.system_only("setting a uniform minimum")?;
        self.api.require(Permission::GfxConstants)?;
        let a = &mut *self.api;
        a.services.program_constant_minimum(a.main, a.id, program, buffer, word, minimum)
    }

    /// `ProgramHook.setFactor(factor)` (`gfx.constants`).
    pub fn set_factor(&mut self, hook: Handle, factor: f64) -> ApiResult<()> {
        self.api.require(Permission::GfxConstants)?;
        self.api.services.program_factor_set(self.api.id, hook, factor)
    }

    /// `ProgramHook.release()`.
    pub fn release_hook(&mut self, hook: Handle) {
        self.api.services.program_hook_release(self.api.id, hook);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_buttons_become_hid_bits() {
        assert_eq!(hid_buttons(1), 1);
        // (the left stick's press: API 10, HID 4; the d-pad's down: API 15, HID 15)
        assert_eq!(hid_buttons(1 << 10), 1 << 4);
        assert_eq!(hid_buttons(1 << 15), 1 << 15);
        assert_eq!(hid_buttons(1 << 4 | 1 << 5), 1 << 6 | 1 << 7);
    }
}
