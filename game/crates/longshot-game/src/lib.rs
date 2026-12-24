//! `game/game.h`'s functions, `extern "C"`: what the game side gives the host and the renderer (game/DESIGN.md).
//!
//! This crate wires the others together: it starts the game side (`game_init`), runs its frame, and exports each
//! function the host's and the renderer's C call, each a thin layer over the crate that owns the work. It also
//! holds the native system mods' registry ([`registry`], generated from `game/mods/*` by its build).
//!
//! - [`runtime`]: the services, the loader and the script engine, made at the first acquire phase and stepped there;
//! - [`hosts`], [`host`], [`post`], [`world`], [`reader`], [`packages`]: what the services and the loader
//!   are given of the host and the renderer;
//! - [`options`], [`menu`]: the options file's game lines and the Insert menu's game rows;
//! - [`mods_host`]: the Mods tab's side of the game (the loader's rows and edits, the keys the mods bind); [`mods_store`]: its Get
//!   mods page; [`builder_link`]: the channel to the builder that started the game, which the mod operations and a
//!   restart through the builder (`game_restart_via_builder`, [`rebuild`]) go over;
//! - [`net`]: the build's system mods' IPC endpoints, for the network engine (`game_system_ipc`);
//! - [`control`], [`control_mods`]: the control bridge's game commands and mod commands;
//! - [`cheats`]: the live input's `!cheat` and an input movie's cheat action;
//! - [`run_set`]: `LONGSHOT_SET`, any mod's setting set for one run;
//! - [`input`]: the flight shortcut, the frame's numbers, the input movie's hooks;
//! - [`perf`]: the performance summary's map line and pose;
//! - [`sysmods`]: Sprint and Walk's reads, the widescreen picture, its present tick and the HUD's toggle and screens;
//! - [`romfs`], [`tables`], [`layout`], [`modtool`]: the RomFS layers and the damaged files, the inline sites' tables,
//!   the game folder's layout, `longshot --version` and `--help`;
//! - [`mod_tests`]: the game's test mode (`--mod-tests`): its start's switches, each mod's tests, the results and the
//!   exit;
#![allow(unsafe_code)]

pub mod binds;
pub mod builder_link;
pub mod cheats;
pub mod coat;
pub mod control;
pub mod control_mods;
pub mod engine_rules;
pub mod engine_text;
mod fog_palettes;
mod fog_profiles;
pub mod game_language;
pub mod host;
pub mod hosts;
pub mod in_play;
pub mod input;
pub mod inspect;
pub mod layout;
pub mod menu;
pub mod menu_fallback;
pub mod menu_input;
pub mod mod_tests;
pub mod mods_host;
pub mod mods_store;
pub mod modtool;
pub mod net;
pub mod options;
pub mod options_store;
pub mod pad_routes;
pub mod perf;
mod pipeline_share;
pub mod post;
pub mod programs;
pub mod prompts;
pub mod reader;
pub mod rebuild;
pub mod registry;
pub mod reshade_presets;
pub mod romfs;
pub mod run_set;
pub mod runtime;
pub mod safe_start;
pub mod save_notes;
pub mod screens;
pub mod settings_file;
pub mod settings_now;
pub mod switches;
pub mod sysmods;
pub mod tables;
pub mod textures;
pub mod triggers;
pub mod ui;
pub mod world;

use core::ffi::c_int;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Install the built-ins' outcome callbacks and the shared pause renderer before any mod starts.
/// Optional adjustments read the state their mod publishes while it runs.
fn install_native_engine() {
    for &(site, f) in registry::NATIVE_ENGINE.iter().flat_map(|l| l.iter()) {
        if let Some(id) = game_sites::SiteId::by_name(site) {
            game_sites::chain::install_engine(id, game_sites::Handler::Fn(f));
        }
    }
    registry::install_power_save();
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// The game side made: the core's engine callbacks installed on their sites, the host's parts worked out, the mods
/// found (the loader's scan: the list, the resolve, the Mods tab's first rows), their content modules run (the content
/// stage) and their RomFS layers published with the files made of their parts (patches, member files, new packs), and
/// the mod runtime's step added to the acquire phase (the runtime itself is made at its first run, on the game's main
/// thread, and starts the mods the scan chose). Once, on the host's main thread, after the RomFS index is read and
/// before the guest's first instruction, so the mods' files are served from the game's first read. 1, or 0 when it
/// was made before.
#[unsafe(no_mangle)]
pub extern "C" fn game_init() -> c_int {
    if host_sys::FAKE {
        // (a check build's staticlib, the stand-in host unified in: it would run the game on no host at all)
        eprintln!(
            "longshot: this game side was built with host-sys's stand-in host (the feature `fake`, unified in by a \
             workspace-wide cargo command): it cannot run the game. Build it alone: cargo build -p longshot-rs"
        );
        std::process::abort();
    }
    if STARTED.swap(true, Ordering::AcqRel) {
        return 0;
    }
    game_core::engine::install(game_core::engine::Wiring {
        save_request: save_notes::request,
        save_withdrawn: save_notes::withdrawn,
    });
    install_native_engine();
    fog_palettes::install();
    // (the vslot sites: a thunk in each one's vtable slot, before the guest's first instruction)
    let hooked = game_sites::vslot::install(&host_sys::locations::resolved());
    if !hooked.is_empty() {
        host_sys::log::info(&format!("game: vslot sites hooked in their slots: {}", hooked.join(", ")));
    }
    game_sites::chain::set_clash_handler(Some(hosts::log_clash));
    let game_dir = host_sys::paths::dir(host_sys::paths::Dir::Game).unwrap_or_else(|| std::path::PathBuf::from("."));
    let hosts = hosts::hosts();
    // (read only, for the built-in mods' engine callbacks the game reaches before the mods start)
    api::settings::options::set_early(options::early_doc() as std::sync::Arc<dyn api::settings::OptionsFile>);
    let mut loader = api::loader::Loader::new(runtime::loader_config(&game_dir, &hosts));
    // (the builder's channel, held for the run: with it the Mods tab's switches and order are its set_mods)
    if builder_link::start().is_some() {
        loader.set_list_sink(Box::new(mods_store::set_mods));
    }
    loader.scan();
    host_sys::start::mark(c"mods_found");
    // (read only, for the built-in mods' engine callbacks the game reaches before the mods start)
    api::system::set_loading(
        registry::NATIVE_MODS.iter().map(|m| format!("system/{}", m.name)).filter(|id| loader.loads(id)).collect(),
    );
    // (the game languages the mods add, before the host reads the game's language: the language chosen, a mod's,
    // is played in its base, and its mod's texts go into the base's text archive below)
    game_language::publish(&loader);
    api::game_languages::set_active(&host_sys::info::game_language_id());
    // (the mods' Menu themes, before the options file is read: a mod's theme chosen is its place in the list)
    loader.publish_themes();
    // (the ReShade presets installed, before the options file is read: its reshade_preset line names one of them.
    // Longshot's own first, then the mods' in load order)
    let _ = reshade_presets::publish(&mut loader);
    // (the game owns the options file, read here before the renderer starts: the host hands the renderer
    // the first snapshot when it loads it, and the renderer reads its lines from the game's. After the game languages
    // the mods add, so the Game language row's value of one is its place after the game's, at the start too)
    // (the host has read it already, at boot, before any of those lists were there: worked out again, else the preset,
    // theme or language chosen stays as not found, ReShade off, until a setting changes)
    settings_now::open().lists_made();
    // (the save profile before the game reads a save: a mod's own keeps the player's saves unopened)
    let saves = runtime::choose_saves(&loader);
    // (the title skip before the game reads its title graph: Skip title screen's row, or the launcher's slot)
    runtime::arm_title_skip(&loader);
    // (the mods' ExeFS patches built in behind switches: set as their mods are at this start)
    switches::apply(&loader, &game_dir);
    // (the mods' content modules, before the layers: their outputs are served as the mods' own files)
    let rom = Arc::new(content::merge::HostRom::new());
    // The resource size table and System Guide use the same compressed writer outside modcache/files.
    let modcache = game_dir.join("modcache");
    content::merge::sweep_temps(rom.as_ref(), &modcache);
    content::merge::sweep_temps(rom.as_ref(), &game_dir.join("cache/prompts"));
    runtime::content_stage(&mut loader, &saves, &rom);
    loader.publish_layers(&content::layers::LAYERS, Some(rom.as_ref()), Some((&content::restbl::HostSizes, &modcache)));
    // (hot reload: the layers rebuilt while the game runs, from the same RomFS)
    loader.set_layers_host(Box::new(runtime::HotLayers { rom, saves: saves.clone() }));
    // (texture packs and recipes: over the layers just published, before the renderer's first upload)
    textures::start(&game_dir, &loader.texture_packs());
    mods_host::set_tab(loader.tab());
    runtime::prepare(runtime::Start { hosts, game_dir, loader, saves });
    game_sites::phase::add(
        game_sites::Phase::Acquire,
        runtime::ORDER,
        Arc::new(|main, frame| {
            // (the live input's !cheat first: the Cheats mod's command, whether the runtime is made or not)
            cheats::take_live();
            runtime::frame(main, frame);
        }),
    );
    host_sys::log::info(&format!("game: the game side is made ({} native system mods)", registry::NATIVE_MODS.len()));
    1
}

/// The host is quitting: the mods' stores written. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_shutdown() {
    runtime::shutdown();
    settings_now::flush();
    // (HOS_CLOTH_DECLINES: the cloth's last counts in the log)
    cloth::end();
    // (HOS_NATIVE_OCC_RASTER=check: the compares' last counts in the log)
    occ_raster::end();
}

/// Frees memory the game side handed to the host or the renderer (a JSON answer of the control bridge's).
///
/// # Safety
///
/// `p` must be null or a pointer this crate returned as one to free with `game_free`, not freed before.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_free(p: *mut core::ffi::c_void) {
    if !p.is_null() {
        // SAFETY: the caller's contract: p is a CString this crate turned into a raw pointer (into_raw).
        drop(unsafe { std::ffi::CString::from_raw(p.cast()) });
    }
}

#[cfg(test)]
mod native_engine_tests {
    use super::registry::NATIVE_ENGINE;

    #[test]
    fn pause_rendering_is_installed_before_any_optional_mod_starts() {
        super::install_native_engine();
        for name in game_core::menus::pause_pages::RENDER_SITES {
            let site = game_sites::SiteId::by_name(name).unwrap();
            assert!(game_sites::chain::owner_is_engine(site), "{name}");
        }
    }

    #[test]
    fn power_save_checks_gameplay_without_save_slots_running() {
        use game_core::layout::{flags, state};
        use game_core::locations::{Location, fake as locations};
        use game_core::{call::OwnThread, mem, save_now};
        use host_sys::{call::CallResult, fake};

        fake::reset();
        locations::reset();
        const ROOT: u64 = 0x8600_0000;
        const FLAGS: u64 = ROOT + 0x100;
        const EVENTS: u64 = ROOT + 0x1000;
        const SAVE: u64 = ROOT + 0x2000;
        fake::map(ROOT, 0x4000);
        for (location, slot, value) in [
            (Location::flags_manager, ROOT, FLAGS),
            (Location::state_eventMgr, ROOT + 0x10, EVENTS),
            (Location::saves_managerHolder, ROOT + 0x20, SAVE),
        ] {
            locations::set(location, slot);
            fake::write_u64(slot, slot + 8);
            fake::write_u64(slot + 8, value);
        }
        for (i, (container, hash)) in
            [(flags::BOOL, state::FLAG_LOADING_BANC), (flags::TEXT, state::FLAG_CURRENT_BANC)].into_iter().enumerate()
        {
            let entry = ROOT + 0x3000 + i as u64 * 0x200;
            let header = FLAGS + container.at;
            assert!(flags::HEADER_COUNT.write(header, 1) && flags::HEADER_SIZE.write(header, 1));
            assert!(flags::HEADER_ENTRIES.write(header, entry) && flags::HEADER_TABLE.write(header, entry + 0x180));
            fake::write_u32(entry + 0x180, hash);
        }
        let text = ROOT + 0x3400;
        fake::write_u64(ROOT + 0x3200 + flags::TEXT.value, text);
        assert!(mem::write_bytes(text, 0, b"Village\0"));
        for (location, addr, result) in
            [(Location::saves_safetyManager, SAVE, SAVE), (Location::saves_restricted, SAVE + 8, 1)]
        {
            locations::set(location, addr);
            fake::add_function(addr, move |_| CallResult { x0: result, ..CallResult::default() });
        }
        fake::set_now(1_000_000_000);
        fake::set_own_sp(Some(ROOT + 0x4000));
        game_core::player::seen(ROOT);

        assert!(!api::system::loads_at_start("system/save-slots"));
        assert_eq!(save_now::restricted(&mut OwnThread), Some(true));
        super::install_native_engine();
        save_now::ask(save_now::Intent::Save);
        save_now::step(&mut OwnThread, save_now::StorageReceipt::default);
        let (_, status, reason) = save_now::status();
        assert_eq!((status, reason), ("failed", "restricted"));
    }

    #[test]
    fn the_mods_engine_callbacks_cover_outcomes_and_shared_pause_services() {
        let mut ours: Vec<&str> = NATIVE_ENGINE.iter().flat_map(|l| l.iter()).map(|(s, _)| *s).collect();
        ours.sort_unstable();
        let mut want = game_core::engine::MOD_OUTCOME_SITES.to_vec();
        want.extend(game_core::menus::pause_pages::RENDER_SITES);
        want.sort_unstable();
        assert_eq!(ours, want);
    }
}
