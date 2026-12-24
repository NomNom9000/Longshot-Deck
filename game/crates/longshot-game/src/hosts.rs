//! The host's parts the services use (`api::services::host`), over `host-sys`, the host calls of [`crate::host`],
//! the RomFS layers and the renderer's lists: given once at start (`Services::set_hosts`).
//!
//! - [`Memory`]: the game's memory as the host maps it (`hos_mem_region`, the main module's image);
//! - [`Served`]: the files the game is served (a mod's layer's, else the dump's RomFS folder's);
//! - [`crate::post::Sink`], [`crate::world::Sink`]: the post-process passes and the world layer, for the renderer;
//! - [`Audio`]: the mods' mix goes out through `game_audio_mix`, which the host's mixer calls after its own frame;
//! - [`Ogg`]: Ogg Vorbis decoded whole and streamed, over lewton (WAV the audio service reads itself);
//! - [`crate::reader::RomfsReader`]: for `content.read`;
//! - [`InPlaceVisits`]: a mod's serial hook site's listeners told where the game reached it;

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use api::services::audio_mix::Mixer;
use api::services::hooks::HookVisit;
use api::services::host::{AudioOut, Drawn, GameMemory, Hosts, InPlace, MemPart, ServedFiles};
use game_sites::SiteId;
use game_sites::modsite::Answer;
use host_sys::paths::{self, Dir};

use crate::host::region;

pub use api::services::ogg::{Ogg, OggStream, length as ogg_length};

/// The rate of the host's audio output (`nn_audio.c`: 240-sample frames at 48 kHz).
pub const AUDIO_RATE: u32 = 48_000;

/// The game's memory as the host maps it.
#[derive(Debug, Default, Clone, Copy)]
pub struct Memory;

/// The part of the main module's image `[addr, end)` lies wholly in: its code, or what follows (taken as data: the
/// host's map does not tell read-only data from data), `Unmapped` across the two.
#[must_use]
pub fn image_part(addr: u64, end: u64, image: host_sys::info::MainImage) -> MemPart {
    if addr >= image.base && end <= image.code_end {
        MemPart::Code
    } else if addr >= image.code_end && end <= image.base + image.size {
        MemPart::Data
    } else {
        MemPart::Unmapped
    }
}

impl GameMemory for Memory {
    fn part(&self, addr: u64, len: u64) -> MemPart {
        let Some(end) = addr.checked_add(len.max(1)) else { return MemPart::Unmapped };
        match crate::host::mem_region(addr, len.max(1)) {
            region::IMAGE => image_part(addr, end, host_sys::info::main_image()),
            region::SYSTEM => MemPart::System,
            region::HEAP => MemPart::Heap,
            region::REGION => MemPart::Region,
            _ => MemPart::Unmapped,
        }
    }

    fn parts(&self) -> Vec<(u64, u64, MemPart)> {
        let i = host_sys::info::main_image();
        if i.size == 0 {
            return Vec::new();
        }
        // (the heap's and the regions' extents are the host's alone: only the image is listed)
        vec![(i.base, i.code_end - i.base, MemPart::Code), (i.code_end, i.base + i.size - i.code_end, MemPart::Data)]
    }

    fn copy_out(&self, addr: u64, out: &mut [u8]) -> bool {
        // (through the kernel on Windows: a page the game has not touched or gave back is refused, never faulted in)
        host_sys::mem::copy_out(addr, out)
    }

    fn copy_in(&self, addr: u64, data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        let Some(p) = host_sys::mem::range(addr, data.len() as u64) else { return false };
        host_sys::mem::writing(addr, data.len() as u64);
        // SAFETY: as copy_out, written instead; marked for the renderer's copies right after.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), p.as_ptr(), data.len()) };
        host_sys::mem::mark(addr, data.len() as u64);
        true
    }

    fn main_base(&self) -> u64 {
        host_sys::info::main_image().base
    }

    fn main_code_end(&self) -> u64 {
        host_sys::info::main_image().code_end
    }

    fn heap_base(&self) -> u64 {
        crate::host::HEAP_BASE
    }
}

/// The files the game is served.
#[derive(Debug, Default, Clone, Copy)]
pub struct Served;

impl ServedFiles for Served {
    fn served(&self, rel: &str) -> Option<PathBuf> {
        content::layers::LAYERS.file(rel).or_else(|| {
            let p = paths::dir(Dir::Romfs)?.join(rel);
            p.is_file().then_some(p)
        })
    }
}

/// The mods' audio output: the host's mixer pulls the mix (`game_audio_mix`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Audio;

impl AudioOut for Audio {
    fn rate(&self) -> u32 {
        AUDIO_RATE
    }

    fn groups_known(&self) -> bool {
        // (the game's sub mixes are not told apart by the host in this tree)
        false
    }

    fn set_group_gain(&self, _group: u8, _gain: f32, _fade_s: f32) {}
}

/// A mod's serial hook site reached on the game's main thread between two phases, told there and then: the main
/// thread's token from `phase::in_place`, the runtime taken without waiting (`runtime::with`'s `try_lock`: held further
/// up this thread, a script's host call reached the game's code, and the visit is missed).
#[derive(Debug, Default, Clone, Copy)]
pub struct InPlaceVisits;

impl InPlace for InPlaceVisits {
    fn visit(&self, row: usize, visit: &mut HookVisit) -> Option<Answer> {
        game_sites::phase::in_place(|main| {
            crate::runtime::with(main, |main, rt| rt.services.visit_now(main, &mut rt.scripts, row, visit))
        })
        .flatten()
    }
}

/// A clash at one of the game's sites, said once a pair in the log (`chain::ClashFn`): `holder`'s answer is used,
/// `refused`'s is not (a mod's, or the game's own).
pub fn log_clash(site: SiteId, holder: &str, refused: &str) {
    host_sys::log::warn(&format!(
        "mods: at the game's site {}, both {refused} and {holder} answer: {holder}'s answer is used",
        site.name()
    ));
}

/// Every host part, for `Services::set_hosts`.
#[must_use]
pub fn hosts() -> Hosts {
    Hosts {
        memory: Some(Arc::new(Memory)),
        files: Some(Arc::new(Served)),
        post: Some(Arc::new(crate::post::Sink)),
        world: Some(Arc::new(crate::world::Sink)),
        programs: Some(Arc::new(crate::programs::Sink)),
        coat: Some(Arc::new(crate::coat::Sink)),
        pad: Some(Arc::new(crate::pad_routes::Sink)),
        audio: Some(Arc::new(Audio)),
        decode: Some(Arc::new(Ogg)),
        streams: Some(Arc::new(Ogg)),
        reader: Some(Arc::new(crate::reader::RomfsReader::default())),
        in_place: Some(Arc::new(InPlaceVisits)),
        ui: crate::ui::sink(),
        icons: Some(Arc::new(crate::textures::ItemIcons)),
        drawn: drawn(),
        mods_tab: Some(Arc::new(crate::mods_host::Game)),
        shaders: Some(Arc::new(effect_compiler::Cached::new(mod_effects_cache()))),
        at_start: Some(Arc::new(crate::settings_now::AtStart)),
        // (the game's own map screens: game_core::map's)
        map: None,
    }
}

/// Where the mods' compiled screen effects are kept (`effect_compiler::Cached`): `mod-effects/` in the shader cache
/// folder (`LONGSHOT_SHADER_CACHE`, set by the builder's play: shared by every build on this PC), else in the game
/// folder's `cache/`; none, compiled at every start.
fn mod_effects_cache() -> Option<std::path::PathBuf> {
    use host_sys::paths::{self, Dir};
    let shared = paths::switch("LONGSHOT_SHADER_CACHE").filter(|s| !s.is_empty()).map(std::path::PathBuf::from);
    shared.or_else(|| paths::dir(Dir::Cache)).map(|d| d.join("mod-effects"))
}

/// What the renderer draws of the mods' asks: the permission prompt (the Mods tab's page 6, `gpu/vk/settings/`
/// `draw_prompt`, answered by `game_mod_prompt_answer`), a mod's shader passes (`gpu/vk/vk_effects.cpp`, which reports
/// each through `game_post_report`), the world layer (`gpu/vk/vk_world_layer.cpp`, over `game_world_draws`) and its
/// models (the same, over `game_world_models`), the program hooks (`gpu/vk/vk_program_hooks.cpp`, over
/// `game_program_hooks` and `game_programs_seen`), and a coat (`gpu/vk/vk_coat.cpp`, over `game_coat`).
#[must_use]
pub fn drawn() -> Drawn {
    Drawn { prompts: true, effects: true, world: true, models: true, programs: true, coat: true, map: false }
}

static MIXER: OnceLock<Arc<Mixer>> = OnceLock::new();

/// The services' mixer, given once the runtime is made.
pub fn set_mixer(m: Arc<Mixer>) {
    let _ = MIXER.set(m);
}

/// The mods' sounds mixed into the game's output: `frames` frames of `channels` interleaved 16-bit samples (the bus
/// goes to the first two), after the game's own frame and before the player's volume. The host's audio thread; with no
/// mod playing a sound, nothing is done.
///
/// # Safety
///
/// `pcm` null or writable for `frames * channels` samples.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_audio_mix(pcm: *mut i16, frames: usize, channels: core::ffi::c_int) {
    let (Some(m), Ok(ch)) = (MIXER.get(), usize::try_from(channels)) else { return };
    if pcm.is_null() || ch < 2 {
        return;
    }
    let Some(n) = frames.checked_mul(ch) else { return };
    // SAFETY: the caller's contract: n samples at pcm, the audio thread's own buffer for the call.
    let buf = unsafe { core::slice::from_raw_parts_mut(pcm, n) };
    m.mix(buf, ch);
}

#[cfg(test)]
mod tests {
    use super::*;
    use host_sys::info::MainImage;

    /// The renderer draws the permission prompt, a mod's shader effects and the world layer, so
    /// `permissions.request`, `gfx.effect` and `gfx.world` with its members are there.
    #[test]
    fn the_renderer_draws_the_prompt_the_effects_and_the_world() {
        let d = drawn();
        assert!(d.prompts && d.effects && d.world);
        let present = api::services::features::present(false, d);
        for name in [
            "permissions.request",
            "gfx.effect",
            "gfx.outputEffect",
            "gfx.world",
            "gfx.world.line",
            "gfx.world.billboard",
        ] {
            assert!(present.iter().any(|n| n == name), "{name}");
        }
    }

    #[test]
    fn the_image_is_code_then_data() {
        let i = MainImage { base: 0x1000, size: 0x3000, code_end: 0x2000 };
        assert_eq!(image_part(0x1000, 0x1100, i), MemPart::Code);
        assert_eq!(image_part(0x2000, 0x2100, i), MemPart::Data);
        assert_eq!(image_part(0x1ff0, 0x2010, i), MemPart::Unmapped, "across the two");
    }

    #[test]
    fn reads_copy_out_and_refuse_what_is_not_there() {
        host_sys::fake::reset();
        host_sys::fake::map(0x10_0000, 0x1000);
        host_sys::fake::write(0x10_0010, &[1, 2, 3, 4]);
        let mut out = [0u8; 4];
        assert!(Memory.copy_out(0x10_0010, &mut out));
        assert_eq!(out, [1, 2, 3, 4]);
        assert!(!Memory.copy_out(0x10_0ffe, &mut out), "past the mapped range");
        assert!(!Memory.copy_out(0x20_0000, &mut out), "nothing mapped");
        assert!(Memory.copy_out(0x20_0000, &mut []), "nothing to read");
    }

    #[test]
    fn a_write_of_more_than_a_page_is_marked_before_it_too() {
        host_sys::fake::reset();
        host_sys::fake::map(0x10_0000, 0x3000);
        assert!(Memory.copy_in(0x10_0000, &[1; 4096]));
        assert_eq!(host_sys::fake::marks(), [(0x10_0000, 4096)]);
        assert!(Memory.copy_in(0x10_0000, &[2; 4097]));
        assert_eq!(host_sys::fake::marks()[1..], [(0x10_0000, 4097); 2]);
        let held = host_sys::fake::held_at_marks();
        assert_eq!((held[1][0], held[2][0]), (1, 2), "once before the write, once after");
        assert!(!Memory.copy_in(0x10_2000, &[3; 4097]), "past the mapped range");
        assert_eq!(host_sys::fake::marks().len(), 3, "a refused write is not marked");
    }
}
