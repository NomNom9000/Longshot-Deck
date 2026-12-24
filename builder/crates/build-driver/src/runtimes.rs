//! The upscalers' vendor files a build uses and the game folder gets, which Longshot never commits or ships: NVIDIA's
//! DLSS SDK (the headers and library DLSS's build reads, and DLSS's and DLSS Frame Generation's runtimes, which go in
//! the game folder's `ngx/`), AMD's FSR 4 runtime for Vulkan and Intel's XeSS library (Windows: beside the game). Each
//! file comes from its vendor's GitHub repository at one pinned commit, checked against its SHA-256, and is kept in the
//! per-user cache (`<cache>/runtimes/<sha256>-<name>`) for every later build; nothing is downloaded until the vendor's
//! license is accepted (`--accept-licenses nvidia,amd,intel`, which a launcher passes once the player said yes to the
//! terms [`Vendor::notice`] names). A build for a profile keeps what was accepted in its profile.json (`"licenses"`:
//! each vendor's name and the pin it was accepted for, crate::play::Profile); a build for no profile takes them for
//! that run only. A pin that moves asks again. The pins are the ones the launchers show the licenses of
//! (LongshotLauncher's SettingsStepViewModel.cs names the same commits).
//!
//! NVIDIA Streamline's headers are not fetched: they are under Streamline's MIT license and in the tree
//! (third_party/streamline), and every Windows build with DLSS compiles DLSS Frame Generation through Streamline with
//! them (gpu/vk/vk_dlssg.cpp, build_compile::packages::sl_sdk). Its runtime (DLLs under NVIDIA's licenses) comes only
//! to a build asked for it: a profile that takes it, with the player's receipt for those licenses
//! (crate::play::Profile::streamline_wanted), out of the release's zip ([`SL_ZIP`]). Without it beside the game, the
//! game runs as a build without Streamline. A runtime file that can't be had leaves Streamline out of that build
//! (`streamline_skipped`), never the build itself. With a developer's `LONGSHOT_SL_SDK`, its runtime is theirs to put
//! there, and none of it is downloaded.
//!
//! A developer's `LONGSHOT_NGX_SDK` is used as it is, and nothing of NVIDIA's DLSS SDK is downloaded. FSR 4 on Linux needs no
//! download: the player's own Vulkan FSR 4 library is loaded (gpu/vk/vk_fsr4.cpp); Intel publishes no XeSS library for
//! Linux. A vendor file in the game folder that the builder did not put there (the installed note says which it did,
//! crate::folder) is the player's own, maybe newer: it is left alone with the rest of that vendor's files. One the
//! builder put there under an earlier pin is replaced by this pin's, and goes when a build no longer asks for its
//! upscaler.

use crate::options::Upscaler;
use build_base::{Error, IoContext, Result, fsx};
use build_core::report::Reporter;
use std::path::{Path, PathBuf};

/// A vendor whose license a download needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    /// NVIDIA (DLSS).
    Nvidia,
    /// AMD (FSR 4).
    Amd,
    /// Intel (XeSS).
    Intel,
}

/// NVIDIA's DLSS SDK, v310.9.16.
const DLSS_REPO: (&str, &str) = ("NVIDIA/DLSS", "9981c6350dc58c0ce21f024fd65e31e851c31689");
/// AMD's FidelityFX SDK v2.4.0: FSR 4.1.2.
const FSR_REPO: (&str, &str) = ("GPUOpen-LibrariesAndSDKs/FidelityFX-SDK", "7539ae8b6568ad29ed78a753404351daf3b5cca7");
/// Intel's XeSS, main after v3.0.2: libxess.dll 2.0.2.68 (third_party/xess's headers' commit).
const XESS_REPO: (&str, &str) = ("intel/xess", "de0fb9c1c510661c571164e1418ceca8101dab69");
/// NVIDIA Streamline 2.14.16: its release tag's commit (scripts/sl_sdk.py takes the same release's zip).
const SL_REPO: (&str, &str) = ("NVIDIA-RTX/Streamline", "625db07d4bca5abc67d781c42af7e7fb0761f1b6");

impl Vendor {
    /// Every vendor.
    pub const ALL: [Vendor; 3] = [Vendor::Nvidia, Vendor::Amd, Vendor::Intel];

    /// The vendor of a name ([`Vendor::name`]), `None` for one this builder does not know.
    pub fn of_name(name: &str) -> Option<Vendor> {
        Vendor::ALL.into_iter().find(|v| v.name() == name)
    }

    /// Its name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Vendor::Nvidia => "nvidia",
            Vendor::Amd => "amd",
            Vendor::Intel => "intel",
        }
    }

    /// `--accept-licenses`' value: vendors' names separated by commas.
    pub fn parse_list(text: &str) -> Result<Vec<Vendor>> {
        let mut out = Vec::new();
        for n in text.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            out.push(match n.to_ascii_lowercase().as_str() {
                "nvidia" => Vendor::Nvidia,
                "amd" => Vendor::Amd,
                "intel" => Vendor::Intel,
                _ => {
                    return Err(Error::player(
                        "bad_license",
                        format!("--accept-licenses: {n:?} is not one of nvidia, amd or intel."),
                    ));
                }
            });
        }
        out.dedup();
        Ok(out)
    }

    /// The pinned commit its files come from: a license accepted for one pin is asked again for the next.
    pub fn pin(self) -> &'static str {
        match self {
            Vendor::Nvidia => DLSS_REPO.1,
            Vendor::Amd => FSR_REPO.1,
            Vendor::Intel => XESS_REPO.1,
        }
    }

    /// The license's page at the pinned commit.
    pub fn license_url(self) -> String {
        let (repo, commit, path) = match self {
            Vendor::Nvidia => (DLSS_REPO.0, DLSS_REPO.1, "LICENSE.txt"),
            Vendor::Amd => (FSR_REPO.0, FSR_REPO.1, "Kits/FidelityFX/docs/license.md"),
            Vendor::Intel => (XESS_REPO.0, XESS_REPO.1, "LICENSE.txt"),
        };
        format!("https://github.com/{repo}/blob/{commit}/{path}")
    }

    /// What the player accepts: the vendor's files, their license.
    pub fn notice(self) -> String {
        let what = match self {
            Vendor::Nvidia => "NVIDIA DLSS needs NVIDIA's DLSS SDK (v310.9.16), under the NVIDIA RTX SDKs license",
            Vendor::Amd => "AMD FSR 4 needs AMD's FSR runtime for Vulkan (FSR SDK v2.4.0), under AMD's FSR SDK license",
            Vendor::Intel => {
                "Intel XeSS needs Intel's XeSS library (2.0.2.68), under the Intel Simplified Software License"
            }
        };
        format!(
            "{what}: {}. The files are the vendor's, not Longshot's; they stay on this PC, in the builder's cache and the \
             game folder. Never share a game folder built with them.",
            self.license_url()
        )
    }
}

/// One file of a vendor's repository: its path there, its SHA-256, its name or path where it goes.
#[derive(Clone, Copy, Debug)]
struct File {
    path: &'static str,
    sha256: &'static str,
    dest: &'static str,
}

const fn f(path: &'static str, sha256: &'static str, dest: &'static str) -> File {
    File { path, sha256, dest }
}

/// What every platform's DLSS build reads: the license and the headers.
const DLSS_COMMON: &[File] = &[
    f("LICENSE.txt", "d4216e39ebef5f9b50a6712ebb37beeb5379862a67733a9999c651f21592aaf0", "LICENSE.txt"),
    f(
        "include/nvsdk_ngx_defs_dlssd.h",
        "2e97fe1595b1334f71b51724f2cb67496e8c296a7a2eec5606da53055882e716",
        "include/nvsdk_ngx_defs_dlssd.h",
    ),
    f(
        "include/nvsdk_ngx_defs_dlssg.h",
        "c29765ab9e0125f9d724ae9811cc2abe03738d17486ec8eee80d78a1504549e1",
        "include/nvsdk_ngx_defs_dlssg.h",
    ),
    f(
        "include/nvsdk_ngx_defs.h",
        "ea23f33497cd274860d1c25a97644fce807dcb0037c594547203343103fad03e",
        "include/nvsdk_ngx_defs.h",
    ),
    f(
        "include/nvsdk_ngx_defs_vk.h",
        "0a24d0861ace7d6b9362a67b7f08bea1b33ea123c5ce730b19133de8a891d031",
        "include/nvsdk_ngx_defs_vk.h",
    ),
    f("include/nvsdk_ngx.h", "dc38e7467cf415379c9d12ae1b6e4a494c453ed92720fb53e92aecb523e7b848", "include/nvsdk_ngx.h"),
    f(
        "include/nvsdk_ngx_helpers_cuda.h",
        "f2851a76107bdf4fbcb7b261f3c35573c312d8ecb4bc18fb02d9e2cec7705042",
        "include/nvsdk_ngx_helpers_cuda.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_d3d.h",
        "ec75224f36ed6580baaf250fa83620405ad81a1d98c2c436654a0c9cf6a6b8ba",
        "include/nvsdk_ngx_helpers_d3d.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssd_cuda.h",
        "7e35cde214d905346a487b9a28c05d35e1c55b480e237fe3de69580a7e332730",
        "include/nvsdk_ngx_helpers_dlssd_cuda.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssd_d3d.h",
        "6df9d02c6f47feee3afc8d12340a9f554a7ddce4ddacb1b6a13a42b26c2c6293",
        "include/nvsdk_ngx_helpers_dlssd_d3d.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssd.h",
        "a25fdda925b479dfe869593aeba311ef08793da54e0391f2fe2fe756cbef5532",
        "include/nvsdk_ngx_helpers_dlssd.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssd_vk.h",
        "11df8fbda532a97fe867c8ef2b40058b49b7898183710f3468e55b1eedb8f40b",
        "include/nvsdk_ngx_helpers_dlssd_vk.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssg_d3d.h",
        "6335ebcb95de39a361e87fe0257d6ce0723e5d8deaa15db3b35afacf2b3f4220",
        "include/nvsdk_ngx_helpers_dlssg_d3d.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssg.h",
        "6881d21419c40c78ec948b326902ece09fc112b0223144d51c4905f3fced7a1f",
        "include/nvsdk_ngx_helpers_dlssg.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_dlssg_vk.h",
        "b371d90b9f4372b9a415e68a0afbdc2f31b7b552e219a9637d848749bc965316",
        "include/nvsdk_ngx_helpers_dlssg_vk.h",
    ),
    f(
        "include/nvsdk_ngx_helpers.h",
        "5bcbadfe7478b802cf6d3aca4dc5ddd7d0889b99726e69c63f9e9bd555f44471",
        "include/nvsdk_ngx_helpers.h",
    ),
    f(
        "include/nvsdk_ngx_helpers_vk.h",
        "c192bff72138f12f770db48e12c1d8f712dfc81ea0e8e055ebb27d8dd1b31623",
        "include/nvsdk_ngx_helpers_vk.h",
    ),
    f(
        "include/nvsdk_ngx_loader.h",
        "abdf5f66a692620538357d29fdf78e3e2a677ee8140b7a638962ecb766585e75",
        "include/nvsdk_ngx_loader.h",
    ),
    f(
        "include/nvsdk_ngx_params_dlssd.h",
        "d41e3ba8f1d72583b55273092c99bf426dc4a0d46de827229e25d5b1325a370e",
        "include/nvsdk_ngx_params_dlssd.h",
    ),
    f(
        "include/nvsdk_ngx_params_dlssg.h",
        "c24fa5aa68ffa2808c828b75cfa32843f1606f80a145f84055ac450d7e6c74ad",
        "include/nvsdk_ngx_params_dlssg.h",
    ),
    f(
        "include/nvsdk_ngx_params.h",
        "943bc8cc5cdae03b6303016fbad3183636f2335ae27a2d18776798c3b4efabbc",
        "include/nvsdk_ngx_params.h",
    ),
    f(
        "include/nvsdk_ngx_standalone_common.h",
        "38413c3338b0aea0202c07da95d426bfee7080a42913823fa2d9dd585b087b53",
        "include/nvsdk_ngx_standalone_common.h",
    ),
    f(
        "include/nvsdk_ngx_standalone_cuda.h",
        "b23436ed5040051ac8e81554c9af080f2463c941435bbc3b82222e5431a09499",
        "include/nvsdk_ngx_standalone_cuda.h",
    ),
    f(
        "include/nvsdk_ngx_vk.h",
        "2d364ce7132881eb669e9498fd570d74cba563b1fbebc82c235f8e1ad2dd8b6d",
        "include/nvsdk_ngx_vk.h",
    ),
];

/// DLSS's per platform: the library the build links (into `lib/`), then DLSS's runtime and DLSS Frame Generation's
/// (into `runtime/` and the game folder's `ngx/`).
const DLSS_LINUX: [File; 3] = [
    f(
        "lib/Linux_x86_64/libnvsdk_ngx.a",
        "d3c50bb0d9624fc35e502a8e929b8fc1e2b505017ebdb84c0d5b627e11a235df",
        "lib/libnvsdk_ngx.a",
    ),
    f(
        "lib/Linux_x86_64/rel/libnvidia-ngx-dlss.so.310.9.16",
        "30982c937afed85c96b8d313323de9a650a2eec6de1bb0f714b21750f4ce98f6",
        "runtime/libnvidia-ngx-dlss.so.310.9.16",
    ),
    f(
        "lib/Linux_x86_64/rel/libnvidia-ngx-dlssg.so.310.9.16",
        "574839cae01c835de4d5845c36ca9cf75361f8160bd52397142c36a24e29e6f7",
        "runtime/libnvidia-ngx-dlssg.so.310.9.16",
    ),
];
const DLSS_WINDOWS: [File; 3] = [
    // (the static NGX loader built against the static C runtime (/MT); llvm-mingw links it with vk_ngx_msvc_rt.cpp)
    f(
        "lib/Windows_x86_64/x64/nvsdk_ngx_s.lib",
        "7b9a5239c1145af5f645ab472aa066f9ea79db36ac819562312aae69d65f3765",
        "lib/nvsdk_ngx_s.lib",
    ),
    f(
        "lib/Windows_x86_64/rel/nvngx_dlss.dll",
        "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
        "runtime/nvngx_dlss.dll",
    ),
    f(
        "lib/Windows_x86_64/rel/nvngx_dlssg.dll",
        "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7",
        "runtime/nvngx_dlssg.dll",
    ),
];

/// AMD's FSR 4 runtime for Vulkan (Windows), beside the game.
const FSR_FILES: &[File] = &[
    f(
        "Kits/FidelityFX/signedbin/amd_fidelityfx_loader_vk.dll",
        "38a56a01fb3565c0757d9f5c1e4e69de4b65e5f2e5769b323b200dc1f142bab9",
        "amd_fidelityfx_loader_vk.dll",
    ),
    f(
        "Kits/FidelityFX/signedbin/amd_fidelityfx_upscaler_vk.dll",
        "4a7e895af6e0b615d40a84d59eb8c2b1054ad91cdd0c739567940270d51bdab7",
        "amd_fidelityfx_upscaler_vk.dll",
    ),
    f(
        "Kits/FidelityFX/signedbin/amd_fidelityfx_framegeneration_vk.dll",
        "d002dabff8c5e71eaa715fc99438cd4dc81230262a7897b16bc402efec3498b4",
        "amd_fidelityfx_framegeneration_vk.dll",
    ),
    f(
        "Kits/FidelityFX/docs/license.md",
        "32357259b965d6a8001e9e508ba60eda6034027c5923a7d226ffbaff813c2bfb",
        "LICENSE-AMD-FSR-SDK.md",
    ),
];

/// Intel's XeSS library (Windows), beside the game.
const XESS_FILES: &[File] = &[
    f("bin/libxess.dll", "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7", "libxess.dll"),
    f("LICENSE.txt", "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df", "LICENSE-INTEL-XESS-SDK.txt"),
    f(
        "third-party-programs.txt",
        "e8d8899dbfc4de0e8ca25560be9358e03c1405d7c956d20a1838c3c709b9b51c",
        "THIRD-PARTY-INTEL-XESS-SDK.txt",
    ),
];

/// NVIDIA Streamline 2.14.16's release zip, which its runtime comes out of: its URL and SHA-256 (scripts/sl_sdk.py's
/// URL and ZIP_SHA256, tests/py/test_sl_sdk.py).
const SL_ZIP: (&str, &str) = (
    "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip",
    "32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b",
);

/// Streamline's runtime, out of [`SL_ZIP`], beside longshot-game.exe (where gpu/vk/vk_dlssg.cpp loads sl.interposer.dll
/// from), with NVIDIA's licenses it is under: Streamline's, the NVIDIA RTX SDKs license (DLSS Frame Generation's) and
/// Reflex's, each under a name of its own in the game folder. scripts/sl_sdk.py's RUNTIME has the same files and
/// SHA-256.
const SL_RUNTIME: &[File] = &[
    f(
        "bin/x64/sl.interposer.dll",
        "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf",
        "sl.interposer.dll",
    ),
    f("bin/x64/sl.common.dll", "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75", "sl.common.dll"),
    f("bin/x64/sl.dlss_g.dll", "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f", "sl.dlss_g.dll"),
    f("bin/x64/sl.reflex.dll", "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122", "sl.reflex.dll"),
    f("bin/x64/sl.pcl.dll", "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770", "sl.pcl.dll"),
    f("bin/x64/nvngx_dlssg.dll", "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7", "nvngx_dlssg.dll"),
    f(
        "bin/x64/NvLowLatencyVk.dll",
        "2a77dc3e1c724b7eea5755be0ae7423752e79a2459fae72181a9f00e3507e5d6",
        "NvLowLatencyVk.dll",
    ),
    f(
        "license.txt",
        "7b6f23e7d6f3ad6292f9308d2b42cdc3d82ae4e9b2abb55f230279d83bedd43d",
        "LICENSE-NVIDIA-STREAMLINE.txt",
    ),
    f(
        "bin/x64/nvngx_dlss.license.txt",
        "3027f23ca5a46dd9cb8183fbd522983a86f64d7daac5982912bf9f214671f294",
        "LICENSE-NVIDIA-DLSS-FG.txt",
    ),
    f(
        "bin/x64/reflex.license.txt",
        "ebf83c07fb3b2939908c3795d887afde3161c89a28ba391724efc784ce1bdabe",
        "LICENSE-NVIDIA-REFLEX.txt",
    ),
];

/// The commit Streamline's licenses are accepted for: a profile.json's `licenses.streamline` (written by a launcher
/// once the player accepted them, never by the builder), checked by crate::play::Profile::streamline_accepted.
pub const SL_PIN: &str = SL_REPO.1;

/// A game folder record's `streamline` (crate::folder::Record::streamline), for a build that was asked for Streamline's
/// runtime: put beside the game.
pub const SL_PLACED: &str = "placed";
/// A file of Streamline's runtime in the game folder is the player's: all of it left as it is, none put in.
pub const SL_KEPT: &str = "kept";
/// Left out (offline, a download that failed, not the pinned files: `streamline_skipped`): a play tries again
/// (crate::play::RebuildReason::Streamline) when [`sl_retry_due`] says so, as a launcher's Rebuild (`build --profile`,
/// the same check); an update for any other reason tries again.
pub const SL_SKIPPED: &str = "skipped";
/// Not in the cache for a build that downloads nothing (BuildOptions::cache_only, a play's recovery of an upscaler):
/// left out without a try, and no retry at a play; a Rebuild (`build --profile`) downloads it
/// (crate::play::left_out_pending).
pub const SL_DEFERRED: &str = "deferred";

/// How long after a download of Streamline's runtime that failed a play waits before it tries again: a player back
/// online has it at their next play, one with no network (or behind a firewall that drops it, minutes a try) is not
/// held up at every play.
pub const SL_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// The last try's mark, [`sl_tried_name`]'s text: a download that failed, tried again after [`SL_RETRY_AFTER`].
const SL_TRIED_DOWNLOAD: &str = "download";
/// The mark's text for the pinned zip this PC's tar failed on (a full disk, a file held): tried again after
/// [`SL_RETRY_AFTER`] once; failing again, it is this PC's tar, and the mark says [`SL_TRIED_PINNED`].
const SL_TRIED_UNPACK: &str = "unpack";
/// The mark's text for files that are not the pinned ones (the zip, a file in it), no tar to unpack them, or a tar
/// that failed twice: not tried again at a play for this pin (276 MB each time, and no different), only by another
/// build.
const SL_TRIED_PINNED: &str = "pinned";

/// The name of the mark, in `<cache>/runtimes/`, of the last build that left Streamline's runtime out for this pin
/// (its time: when; its text: why, [`SL_TRIED_DOWNLOAD`], [`SL_TRIED_UNPACK`] or [`SL_TRIED_PINNED`]), taken away once
/// the runtime is had.
fn sl_tried_name() -> String {
    format!("sl-runtime-{}.tried", &SL_PIN[..12])
}

/// The mark of a build that left Streamline's runtime out (`why`), or none once it is had. Best effort: a cache that
/// can't be written leaves none, and a play tries again.
fn sl_tried(dir: &Path, why: Option<&str>) {
    let at = dir.join(sl_tried_name());
    match why {
        Some(w) => {
            let _ = fsx::write_atomic(&at, w.as_bytes());
        }
        None => {
            let _ = std::fs::remove_file(&at);
        }
    }
}

/// Whether a play now (`now`) tries Streamline's runtime again after a build that left it out, by the mark in `cache`
/// (`<cache>/runtimes/`, [`sl_tried_name`]): no mark (an earlier builder's, the cache's prune), or one of a download
/// that failed, or of a first tar that failed, at least [`SL_RETRY_AFTER`] ago (or dated later than now: a clock set
/// back); not for files that are not the pinned ones, no tar, or a tar that failed twice.
pub fn sl_retry_due(cache: &Path, now: std::time::SystemTime) -> bool {
    let at = cache.join("runtimes").join(sl_tried_name());
    let Ok(why) = std::fs::read_to_string(&at) else { return true };
    if why.trim() != SL_TRIED_DOWNLOAD && why.trim() != SL_TRIED_UNPACK {
        return false;
    }
    let when = std::fs::metadata(&at).and_then(|m| m.modified());
    when.map_or(true, |w| now.duration_since(w).map_or(true, |since| since >= SL_RETRY_AFTER))
}

/// What the upscalers asked for need: the vendors whose files are downloaded.
pub fn vendors(upscalers: &[Upscaler], windows: bool, own_ngx_sdk: bool) -> Vec<Vendor> {
    let mut v = Vec::new();
    if upscalers.contains(&Upscaler::Dlss) && !own_ngx_sdk {
        v.push(Vendor::Nvidia);
    }
    if windows && upscalers.contains(&Upscaler::Fsr4) {
        v.push(Vendor::Amd);
    }
    if windows && upscalers.contains(&Upscaler::Xess) {
        v.push(Vendor::Intel);
    }
    v
}

/// A refusal: a vendor's files are needed and its license was not accepted.
pub fn check_accepted(needed: &[Vendor], accepted: &[Vendor]) -> Result<()> {
    match needed.iter().find(|v| !accepted.contains(v)) {
        None => Ok(()),
        Some(v) => Err(Error::player(
            "license_not_accepted",
            format!(
                "{} Accept the license to build with it (--accept-licenses {}), or build without it.",
                v.notice(),
                v.name()
            ),
        )),
    }
}

/// The mark a build that reads a DLSS SDK folder leaves in it (its time: when the folder was last read, for the
/// cache's budget, crate::storage).
const SDK_USED: &str = ".used";

/// The runtimes fetched for a build.
#[derive(Clone, Debug, Default)]
pub struct Fetched {
    /// The DLSS SDK folder the compile reads (`LONGSHOT_NGX_SDK`'s place), when one was made.
    pub ngx_sdk: Option<PathBuf>,
    /// The files the game folder gets: (cached file, where in the game folder).
    pub files: Vec<(PathBuf, PathBuf)>,
    /// The game folder files of the vendors' that the player put there and are left alone.
    pub kept: Vec<String>,
    /// The SHA-256 each of `files`' game folder copies must have (checked on the copy itself before it is swapped in:
    /// [`crate::folder::install`]).
    pub pins: Vec<(PathBuf, &'static str)>,
    /// Streamline's runtime, for a build asked for it ([`takes_streamline`]): [`SL_PLACED`], [`SL_KEPT`] or
    /// [`SL_SKIPPED`]; `None` for one not asked for it.
    pub streamline: Option<&'static str>,
    /// The upscalers left out of this build because a file of theirs could not be downloaded (offline, a network that
    /// does not reach GitHub, a file that is not the pinned one): each with why, said to the player ([`left_out_text`]).
    pub left_out: Vec<(Upscaler, String)>,
}

/// A file's SHA-256, streamed (the DLSS runtime is 60 MB), as hex.
fn sha256_of(path: &Path) -> Option<String> {
    crate::sha256_file(path).ok().map(|(sha, _)| sha)
}

// (curl's options and the downloader are build-core's, shared with `mod`'s downloads: build_core::curl)
pub(crate) use build_core::curl::{CURL, CURL_SAFE, downloader};

/// wget's options: no .wgetrc read, HTTPS alone, a few tries, each read bounded (a stalled download ends).
const WGET: [&str; 5] = ["--no-config", "--https-only", "-q", "--tries=3", "--timeout=60"];

/// One download of `url` into `to`: curl (every Windows 10 and 11 has it, as most Linux systems), else wget; neither
/// from a folder of `avoid` ([`downloader`]).
fn download(url: &str, to: &Path, avoid: &[&Path], r: &Reporter) -> std::result::Result<(), Failed> {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let mut avoid: Vec<&Path> = avoid.to_vec();
    if let Some(e) = &exe {
        avoid.push(e);
    }
    let path = std::env::var_os("PATH");
    let run = |name: &str, cmd: &mut std::process::Command| {
        let output = build_core::child::output(cmd).map_err(|e| Failed::net(format!("{name} did not start ({e})")))?;
        for stream in [&output.stdout, &output.stderr] {
            for line in String::from_utf8_lossy(stream).lines() {
                r.log(line);
            }
        }
        if output.status.success() {
            return Ok(());
        }
        Err(Failed {
            local: local_failure(name, output.status.code()),
            why: format!("{name} failed ({})", output.status),
        })
    };
    if let Some(curl) = downloader("curl", path.clone(), &avoid) {
        let mut cmd = build_core::child::command(curl);
        cmd.args(CURL).args(build_core::curl::proxy_args(url));
        return run("curl", cmd.arg("-o").arg(to).arg(url));
    }
    let Some(wget) = downloader("wget", path, &avoid) else {
        return Err(Failed::net("neither curl nor wget is on this PC".into()));
    };
    run("wget", build_core::child::command(wget).args(WGET).arg("-O").arg(to).arg(url))
}

/// Whether downloader `name` ending with status `code` failed on this PC's disk, not the network: curl's 23 (a write
/// error) and 26 (a read error), wget's 3 (a file's).
fn local_failure(name: &str, code: Option<i32>) -> bool {
    matches!((name, code), ("curl", Some(23 | 26)) | ("wget", Some(3)))
}

/// A download that failed: why, and whether it was this PC's (`local`: the file could not be written or read), which
/// stops a build, or the download's (the network, the server), which leaves its upscaler out.
#[derive(Debug)]
struct Failed {
    local: bool,
    why: String,
}

impl Failed {
    fn net(why: String) -> Failed {
        Failed { local: false, why }
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

/// A file of the runtimes cache that could not be written or read: the build stops (it is not the download's fault).
fn cache_failed(at: &Path, why: &str) -> Error {
    Error::player(
        "runtimes_write_failed",
        format!(
            "{} could not be written or read in the builder's cache ({why}). Check the drive has room and the folder \
             can be written, and build again.",
            at.display()
        ),
    )
}

/// The file in the cache (`<dir>/<sha256>-<its name>`), downloaded and checked when it is not there.
fn cached(dir: &Path, repo: (&str, &str), file: &File, out: &Path, r: &Reporter) -> Result<PathBuf> {
    let at = dir.join(cached_name(file));
    if at.is_file() {
        if sha256_of(&at).as_deref() == Some(file.sha256) {
            crate::storage::mark_used(&at); // (its time: its last use, for the cache's budget)
            return Ok(at);
        }
        // (damaged: gone, so its name no longer says it is here, files_cached, whether the download below works or not)
        let _ = std::fs::remove_file(&at);
    }
    std::fs::create_dir_all(dir).at(dir)?;
    let url = format!("https://raw.githubusercontent.com/{}/{}/{}", repo.0, repo.1, file.path);
    r.log(format!("downloading {url}"));
    // (a name of this call's own: two builds downloading the same file never write one file)
    let part = fsx::temporary(&at);
    let failed = |why: String| {
        let _ = std::fs::remove_file(&part);
        Error::player(
            "download_failed",
            format!(
                "{} could not be downloaded ({why}). Check the connection and build again, or build without that \
                 upscaler.",
                url
            ),
        )
    };
    match download(&url, &part, &[out], r) {
        Ok(()) => {}
        Err(e) if e.local => {
            let _ = std::fs::remove_file(&part);
            return Err(cache_failed(&part, &e.why));
        }
        Err(e) => return Err(failed(e.why)),
    }
    let got = crate::sha256_file(&part).map(|(sha, _)| sha).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        cache_failed(&part, &e.to_string())
    })?;
    if got != file.sha256 {
        return Err(failed(format!("its SHA-256 is {got}, not the pinned {}", file.sha256)));
    }
    fsx::rename(&part, &at).at(&at)?;
    Ok(at)
}

/// Where a DLSS runtime goes in the game folder.
fn dlss_dest(f: &File) -> PathBuf {
    Path::new("ngx").join(f.dest.trim_start_matches("runtime/"))
}

/// The vendors' files of the pins before this builder's: (their name in the game folder, SHA-256). A file there with
/// one of these, or with this pin's, is one a builder put there, even with no installed note to say so (the note
/// unwritten, a crash before it): the next pin's replaces it. None yet: each vendor's pin is the first.
const EARLIER_PINS: &[(&str, &str)] = &[];

/// Every vendor file this builder puts in the game folder: (its name there, its SHA-256).
fn pinned_files() -> impl Iterator<Item = (String, &'static str)> {
    let dlss = DLSS_WINDOWS[1..].iter().chain(&DLSS_LINUX[1..]).map(|f| (dlss_dest(f), f.sha256));
    let rest = FSR_FILES.iter().chain(XESS_FILES).chain(SL_RUNTIME).map(|f| (PathBuf::from(f.dest), f.sha256));
    dlss.chain(rest).map(|(p, h)| (p.to_string_lossy().replace('\\', "/"), h))
}

/// The files of `dsts` in the game folder that are the player's own: there, not put there by the builder (the
/// installed note, read once), and not a pinned file of this builder's or an earlier one's (`earlier`).
fn players_with(out: &Path, dsts: impl Iterator<Item = PathBuf>, earlier: &[(&str, &str)]) -> Vec<String> {
    let rel = |d: &Path| d.strip_prefix(out).unwrap_or(d).to_string_lossy().replace('\\', "/");
    crate::folder::ours_of(out, dsts)
        .into_iter()
        .filter(|(d, ours)| d.is_file() && !ours)
        .filter(|(d, _)| {
            let (name, Some(sha)) = (rel(d), sha256_of(d)) else { return true };
            !pinned_files().any(|(n, h)| n == name && h == sha) && !earlier.iter().any(|&(n, h)| n == name && h == sha)
        })
        .map(|(d, _)| rel(&d))
        .collect()
}

fn players(out: &Path, dsts: impl Iterator<Item = PathBuf>) -> Vec<String> {
    players_with(out, dsts, EARLIER_PINS)
}

/// A vendor's files for the game folder taken (with the SHA-256 each must have there), unless one of them is the
/// player's (then all are left as they are).
fn take_or_keep(out: &Path, files: Vec<(PathBuf, PathBuf, &'static str)>, got: &mut Fetched) {
    let theirs = players(out, files.iter().map(|f| f.1.clone()));
    if theirs.is_empty() {
        for (src, dst, sha) in files {
            got.pins.push((dst.clone(), sha));
            got.files.push((src, dst));
        }
    } else {
        got.kept.extend(theirs);
    }
}

/// Every place in the game folder the builder puts a vendor's file for `upscaler` (on this platform).
pub fn game_folder_files(upscaler: Upscaler, windows: bool, out: &Path) -> Vec<PathBuf> {
    match upscaler {
        Upscaler::Dlss => {
            let platform: &[File] = if windows { &DLSS_WINDOWS } else { &DLSS_LINUX };
            platform[1..].iter().map(|f| out.join(dlss_dest(f))).collect()
        }
        Upscaler::Fsr4 if windows => FSR_FILES.iter().map(|f| out.join(f.dest)).collect(),
        Upscaler::Xess if windows => XESS_FILES.iter().map(|f| out.join(f.dest)).collect(),
        _ => Vec::new(),
    }
}

/// Whether a build puts Streamline's runtime beside the game ([`SL_RUNTIME`]): `asked` (BuildOptions::streamline: the
/// profile's choice and its receipt of NVIDIA's licenses at [`SL_PIN`]), for a Windows build with DLSS,
/// which compiles DLSS Frame Generation through Streamline from the tree's headers (third_party/streamline,
/// build_compile::packages::sl_sdk: a player's build with DLSS always has its NGX SDK), unless the developer's own
/// Streamline SDK (`LONGSHOT_SL_SDK`) is used: its runtime is the developer's to put there.
pub fn takes_streamline(upscalers: &[Upscaler], windows: bool, asked: bool, own_sl_sdk: bool) -> bool {
    asked && windows && upscalers.contains(&Upscaler::Dlss) && !own_sl_sdk
}

/// Every place in the game folder the builder puts Streamline's runtime and its licenses: a build that does not place
/// them takes out the ones it put there before (crate::folder::install: the builder's own alone).
pub fn streamline_files(out: &Path) -> Vec<PathBuf> {
    SL_RUNTIME.iter().map(|f| out.join(f.dest)).collect()
}

/// Whether the Streamline runtime the builder put in the game folder before stays there after a build whose
/// [`Fetched::streamline`] is `state`: placed or kept (the player's, left with the rest); not asked for or left out,
/// it goes (crate::build), so the game never loads a runtime that build was not made with.
pub fn streamline_stays(state: Option<&str>) -> bool {
    matches!(state, Some(SL_PLACED | SL_KEPT))
}

/// Streamline's runtime for the game folder (`files`, [`SL_RUNTIME`], out of `zip`, [`SL_ZIP`]): in `got`'s files
/// (with the SHA-256 each must have there) and its state returned. A file of it there that is the player's: all of it
/// left as it is, nothing downloaded ([`SL_KEPT`]). Else from the cache ([`sl_runtime_cached`]), and when that can't be
/// had the build goes on without it, said once (`streamline_skipped`, [`SL_SKIPPED`]).
#[allow(clippy::too_many_arguments)]
fn sl_runtime(
    dir: &Path,
    out: &Path,
    got: &mut Fetched,
    files: &'static [File],
    zip: (&str, &str),
    cache_only: bool,
    get_zip: impl FnMut(&Path) -> std::result::Result<(), String>,
    unzip: impl FnMut(&Path, &[&str], &Path) -> std::result::Result<(), String>,
    r: &Reporter,
) -> &'static str {
    let dests: Vec<PathBuf> = files.iter().map(|f| out.join(f.dest)).collect();
    // (a file there that is one of `files`, pinned, is not the player's either: SL_RUNTIME's are among pinned_files)
    let these: Vec<(&str, &str)> =
        files.iter().map(|f| (f.dest, f.sha256)).chain(EARLIER_PINS.iter().copied()).collect();
    let theirs = players_with(out, dests.iter().cloned(), &these);
    if !theirs.is_empty() {
        got.kept.extend(theirs);
        return SL_KEPT;
    }
    // (all of it there already, the pinned files: each taken from where it is, with no cache and no network (offline,
    // the cache's prune). crate::folder::install keeps one its note lists as it is, and notes again one it doesn't (a
    // note unwritten, a copy scripts/fetch.py put there), as take_or_keep takes a vendor's pinned file: the builder's,
    // so a build that takes Streamline away later takes them out)
    if files.iter().zip(&dests).all(|(f, d)| sha256_of(d).as_deref() == Some(f.sha256)) {
        for (file, dst) in files.iter().zip(dests) {
            got.pins.push((dst.clone(), file.sha256));
            got.files.push((dst.clone(), dst));
        }
        sl_tried(dir, None);
        return SL_PLACED;
    }
    match sl_runtime_cached(dir, files, zip, cache_only, get_zip, unzip, r) {
        Ok(from) => {
            for ((src, file), dst) in from.into_iter().zip(files).zip(dests) {
                got.pins.push((dst.clone(), file.sha256));
                got.files.push((src, dst));
            }
            sl_tried(dir, None);
            SL_PLACED
        }
        // (a build that downloads nothing, the runtime neither beside the game nor in the cache: deferred, with no try and
        // no retry mark; a Rebuild gets it, crate::play::left_out_pending)
        Err((kind, _)) if kind == SL_DEFERRED => {
            r.log("NVIDIA Streamline's runtime is not in the cache: left out of this build, until a Rebuild");
            SL_DEFERRED
        }
        Err((kind, why)) => {
            // (a tar that failed on the pinned zip after one that did: this PC's tar, not a moment's)
            let again = std::fs::read_to_string(dir.join(sl_tried_name())).is_ok_and(|w| w.trim() == SL_TRIED_UNPACK);
            sl_tried(dir, Some(if kind == SL_TRIED_UNPACK && again { SL_TRIED_PINNED } else { kind }));
            r.warn(
                "streamline_skipped",
                format!(
                    "DLSS Frame Generation through NVIDIA Streamline is left out of this build, which has DLSS as \
                     without it; a later update of this game folder tries again. Why: {why}"
                ),
            );
            SL_SKIPPED
        }
    }
}

/// `files` in the cache, as [`cached`] keeps a file (`<dir>/<sha256>-<name>`), in their order. When one is not there,
/// `zip` (its URL and SHA-256) is downloaded by `get_zip` and checked, the missing files taken out of it by `unzip`
/// (the zip, their paths in it, the folder they go in) and checked, then the zip and that folder deleted. The zip and
/// the folder have names of this call's own ([`fsx::temporary`]): two builds never write one file, and what a stopped
/// one left goes with the cache's prune (crate::storage).
fn sl_runtime_cached(
    dir: &Path,
    files: &[File],
    zip: (&str, &str),
    cache_only: bool,
    mut get_zip: impl FnMut(&Path) -> std::result::Result<(), String>,
    mut unzip: impl FnMut(&Path, &[&str], &Path) -> std::result::Result<(), String>,
    r: &Reporter,
) -> std::result::Result<Vec<PathBuf>, (&'static str, String)> {
    let at = |f: &File| dir.join(format!("{}-{}", f.sha256, f.path.rsplit('/').next().unwrap_or(f.path)));
    let missing: Vec<&File> = files.iter().filter(|f| sha256_of(&at(f)).as_deref() != Some(f.sha256)).collect();
    if !missing.is_empty() && cache_only {
        // (nothing downloaded: the caller defers it, BuildOptions::cache_only)
        return Err((SL_DEFERRED, "not in the cache".into()));
    }
    if !missing.is_empty() {
        std::fs::create_dir_all(dir).map_err(|e| (SL_TRIED_DOWNLOAD, format!("{}: {e}", dir.display())))?;
        let name = zip.0.rsplit('/').next().unwrap_or(zip.0);
        let archive = fsx::temporary(&dir.join(format!("{}-{name}", zip.1)));
        let unpacked = fsx::temporary(&dir.join("sl-runtime"));
        let done = (|| {
            r.log(format!("downloading {} (276 MB)", zip.0));
            get_zip(&archive).map_err(|e| (SL_TRIED_DOWNLOAD, format!("{} could not be downloaded ({e})", zip.0)))?;
            match sha256_of(&archive) {
                Some(s) if s == zip.1 => {}
                got => {
                    let got = got.unwrap_or_default();
                    return Err((SL_TRIED_PINNED, format!("{name}'s SHA-256 is {got}, not the pinned {}", zip.1)));
                }
            }
            let paths: Vec<&str> = missing.iter().map(|f| f.path).collect();
            // (the pinned zip that this PC's tar fails on (a full disk, a file held): tried again once; no tar at all:
            // not tried again at a play, no different)
            unzip(&archive, &paths, &unpacked).map_err(|e| {
                (
                    if e == NO_TAR { SL_TRIED_PINNED } else { SL_TRIED_UNPACK },
                    format!("{name} could not be unpacked ({e})"),
                )
            })?;
            for f in &missing {
                let from = unpacked.join(f.path);
                if sha256_of(&from).as_deref() != Some(f.sha256) {
                    return Err((SL_TRIED_PINNED, format!("{} in {name} is not the pinned file (SHA-256)", f.path)));
                }
                fsx::rename(&from, &at(f)).map_err(|e| (SL_TRIED_DOWNLOAD, format!("{}: {e}", at(f).display())))?;
            }
            Ok(())
        })();
        let _ = std::fs::remove_file(&archive);
        let _ = std::fs::remove_dir_all(&unpacked);
        done?;
    }
    Ok(files
        .iter()
        .map(|f| {
            let p = at(f);
            crate::storage::mark_used(&p); // (its time: its last use, for the cache's budget)
            p
        })
        .collect())
}

/// [`unzip`]'s error when this PC has no tar.
const NO_TAR: &str = "tar is not on this PC";

/// `paths` taken out of the zip at `zip` into `to`, in their places there: the system's tar (Windows 10 and 11 have
/// one in System32, which reads a zip; never one beside the program or in the game folder `out`: [`downloader`]).
fn unzip(zip: &Path, paths: &[&str], to: &Path, out: &Path) -> std::result::Result<(), String> {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let mut avoid: Vec<&Path> = vec![out];
    if let Some(e) = &exe {
        avoid.push(e);
    }
    let tar = downloader("tar", std::env::var_os("PATH"), &avoid).ok_or(NO_TAR)?;
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    // (by their names alone, from the folder they are in: the zip's and the folder's names are ASCII where the cache's
    // path may not be (a user name), and Windows' tar may read its arguments in the system's code page)
    let (Some(dir), Some(zip_name), Some(to_name)) = (zip.parent(), zip.file_name(), to.file_name()) else {
        return Err(format!("{} has no folder", zip.display()));
    };
    if to.parent() != Some(dir) {
        return Err(format!("{} is not beside {}", to.display(), zip.display()));
    }
    let mut tar = build_core::child::command(tar);
    tar.current_dir(dir).arg("-xf").arg(zip_name).arg("-C").arg(to_name).args(paths);
    let output = build_core::child::output(&mut tar).map_err(|e| format!("tar did not start ({e})"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("tar failed ({}): {}", output.status, String::from_utf8_lossy(&output.stderr).trim()))
    }
}

/// Whether an upscaler's files were had (`Ok(true)`), or it is left out of this build (`Ok(false)`, noted in `got`):
/// a file that could not be downloaded leaves it out; any other failure (a full disk, a folder that cannot be made)
/// stops the build.
fn had(fetched: Result<()>, u: Upscaler, got: &mut Fetched) -> Result<bool> {
    match fetched {
        Ok(()) => Ok(true),
        Err(e) if e.code() == "download_failed" => {
            got.left_out.push((u, e.to_string()));
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The files an upscaler's build downloads on this system, with the repository they come from (empty: none, FSR 4 on
/// Linux, which takes the driver's own library).
fn files_of(u: Upscaler, windows: bool) -> (Option<(&'static str, &'static str)>, Vec<&'static File>) {
    match u {
        Upscaler::Dlss => {
            let platform: &[File] = if windows { &DLSS_WINDOWS } else { &DLSS_LINUX };
            (Some(DLSS_REPO), DLSS_COMMON.iter().chain(platform).collect())
        }
        Upscaler::Fsr4 if windows => (Some(FSR_REPO), FSR_FILES.iter().collect()),
        Upscaler::Xess if windows => (Some(XESS_REPO), XESS_FILES.iter().collect()),
        _ => (None, Vec::new()),
    }
}

/// Whether every file upscaler `u` needs on this system is in the runtimes cache (`<cache>/runtimes`), by name alone
/// (each is checked against its SHA-256 when a build takes it): a play builds in one the last build left out once its
/// files are here (put there by `runtimes import`, or downloaded by another build).
pub fn files_cached(u: Upscaler, windows: bool, cache: &Path) -> bool {
    let dir = cache.join("runtimes");
    files_of(u, windows).1.iter().all(|f| dir.join(cached_name(f)).is_file())
}

/// Whether every file upscaler `u` needs on this system is in the runtimes cache with its pin's SHA-256 (each file
/// read whole: DLSS's are about 100 MB): what a play's recovery of an upscaler left out checks, so a damaged file
/// can't start a rebuild that would need the network or leave out one that works.
pub fn files_valid(u: Upscaler, windows: bool, cache: &Path) -> bool {
    let dir = cache.join("runtimes");
    files_of(u, windows).1.iter().all(|f| sha256_of(&dir.join(cached_name(f))).as_deref() == Some(f.sha256))
}

/// A file's name in the runtimes cache: `<sha256>-<its name>`.
fn cached_name(f: &File) -> String {
    format!("{}-{}", f.sha256, f.path.rsplit('/').next().unwrap_or(f.path))
}

/// The ZIP of the repository an upscaler's files come from, at the pinned commit: what a player with no connection to
/// GitHub here downloads elsewhere and gives `runtimes import`.
pub fn archive_url(u: Upscaler, windows: bool) -> Option<String> {
    files_of(u, windows).0.map(|(repo, commit)| format!("https://github.com/{repo}/archive/{commit}.zip"))
}

/// What the player is told of upscaler `u` left out of a build (`why`: the download's failure).
pub fn left_out_text(u: Upscaler, why: &str, windows: bool) -> String {
    let name = match u {
        Upscaler::Dlss => "NVIDIA DLSS",
        Upscaler::Fsr4 => "AMD FSR 4",
        Upscaler::Xess => "Intel XeSS",
    };
    // (the program as the player has it: Longshot.exe, longshot-builder)
    let program = std::env::current_exe()
        .ok()
        .and_then(|e| e.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "longshot-builder".into());
    let by_hand = archive_url(u, windows).map_or_else(String::new, |url| {
        format!(
            " With no connection to GitHub here, download {url} on any device, then add it: `{program} runtimes \
             import <that zip>`."
        )
    });
    format!(
        "{name} is left out of this build: its files could not be downloaded ({why}). The game is built without it. It is \
         built in at the next play once its files are on this PC: connected, choose Rebuild.{by_hand}"
    )
}

/// The most bytes `runtimes import` reads of one candidate file: a pinned file is far smaller (DLSS's runtime, the
/// largest, about 60 MB); more is not that file, and is not written.
const IMPORT_MOST: u64 = 512 << 20;

/// What `runtimes import` took.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// The pinned files put in the runtimes cache (or there already).
    pub files: usize,
    /// The upscalers whose files on this system are all in the cache now ([`files_cached`]).
    pub ready: Vec<Upscaler>,
}

/// Every pinned file an upscaler's build downloads, on either system (an import takes the other system's too: the
/// same ZIP has them).
fn importable() -> Vec<&'static File> {
    DLSS_COMMON.iter().chain(&DLSS_LINUX).chain(&DLSS_WINDOWS).chain(FSR_FILES).chain(XESS_FILES).collect()
}

/// The pinned file a path in a vendor's ZIP or folder is (`name`: `/`-separated, with or without the one folder GitHub
/// puts everything in, `<repo>-<commit>/`), if it is one.
fn pinned_at(name: &str) -> Vec<&'static File> {
    let name = name.trim_start_matches("./");
    importable()
        .into_iter()
        .filter(|f| name == f.path || name.split_once('/').is_some_and(|(_, rest)| rest == f.path))
        .collect()
}

/// `runtimes import`: the upscalers' pinned files out of `from`, a ZIP of a vendor's repository at its pinned commit
/// (GitHub's download of it, [`archive_url`], which a player with no connection to GitHub here gets elsewhere) or a
/// folder it was unpacked into, each checked against its SHA-256 and put in the runtimes cache (`<cache>/runtimes`),
/// where a build takes it as one it downloaded. Anything else in it is not read. `windows`: the system [`Imported`]'s
/// `ready` is said for.
pub fn import(from: &Path, cache: &Path, windows: bool) -> Result<Imported> {
    let dir = cache.join("runtimes");
    std::fs::create_dir_all(&dir).at(&dir)?;
    let mut taken = std::collections::BTreeSet::new();
    // (one file's bytes into the cache when they are a pinned file's: a temporary name, checked, then renamed; none
    // left behind whatever stops it; no more than IMPORT_MOST of them read: a pinned file is far smaller)
    let mut take = |wanted: Vec<&'static File>, read: &mut dyn std::io::Read| -> Result<()> {
        let part = fsx::temporary(&dir.join("import"));
        let written = (|| -> Result<Option<String>> {
            let mut hash = <sha2::Sha256 as sha2::Digest>::new();
            let mut file = std::fs::File::create(&part).at(&part)?;
            let mut buf = vec![0u8; 1 << 20];
            let mut size = 0u64;
            use std::io::Read as _;
            let mut read = std::io::Read::take(read, IMPORT_MOST + 1);
            loop {
                let n = read.read(&mut buf).at(from)?;
                if n == 0 {
                    break;
                }
                size += n as u64;
                if size > IMPORT_MOST {
                    return Ok(None);
                }
                sha2::Digest::update(&mut hash, &buf[..n]);
                std::io::Write::write_all(&mut file, &buf[..n]).at(&part)?;
            }
            Ok(Some(build_base::key::to_hex(&sha2::Digest::finalize(hash))))
        })();
        let pinned = match written {
            Ok(Some(sha)) => wanted.into_iter().find(|f| f.sha256 == sha),
            Ok(None) => None,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        let Some(f) = pinned else {
            let _ = std::fs::remove_file(&part);
            return Ok(());
        };
        if let Err(e) = fsx::rename(&part, &dir.join(cached_name(f))).at(&dir) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        taken.insert(f.sha256);
        Ok(())
    };
    if from.is_dir() {
        // (only where a pinned file would be: right under the folder, or under one folder in it (GitHub's top folder);
        // nothing else in it is opened, and a link is not followed)
        let base = std::fs::canonicalize(from).at(from)?;
        let mut roots = vec![from.to_path_buf()];
        for entry in std::fs::read_dir(from).at(from)?.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                roots.push(entry.path());
            }
        }
        for root in &roots {
            for f in importable() {
                let path = root.join(f.path);
                // (a regular file, reached by no link on the way: inside the folder chosen)
                if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file())
                    || !std::fs::canonicalize(&path).is_ok_and(|c| c.starts_with(&base))
                {
                    continue;
                }
                take(vec![f], &mut std::fs::File::open(&path).at(&path)?)?;
            }
        }
    } else {
        let bad = |e: String| {
            Error::player(
                "not_a_vendor_zip",
                format!(
                    "{} could not be read as a ZIP ({e}). Choose the ZIP you downloaded, or the folder it was unpacked into.",
                    from.display()
                ),
            )
        };
        let file = std::fs::File::open(from).at(from)?;
        let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| bad(e.to_string()))?;
        for i in 0..zip.len() {
            // (its name first: a member no pin names is never opened)
            let Some(wanted) =
                zip.name_for_index(i).and_then(|n| n.ok()).map(|n| pinned_at(&n)).filter(|w| !w.is_empty())
            else {
                continue;
            };
            let mut entry = zip.by_index(i).map_err(|e| bad(e.to_string()))?;
            if entry.is_dir() {
                continue;
            }
            take(wanted, &mut entry)?;
        }
    }
    if taken.is_empty() {
        return Err(Error::player(
            "no_vendor_files",
            format!(
                "{} holds none of the upscalers' files this Longshot uses. Download the ZIP the build named (its \
                 vendor's repository at that commit), and choose it.",
                from.display()
            ),
        ));
    }
    let ready = [Upscaler::Dlss, Upscaler::Fsr4, Upscaler::Xess]
        .into_iter()
        .filter(|u| !files_of(*u, windows).1.is_empty() && files_valid(*u, windows, cache))
        .collect();
    Ok(Imported { files: taken.len(), ready })
}

/// The files the upscalers need, fetched into `cache` (`<cache>/runtimes`): the DLSS SDK put together for the compile
/// (unless the developer's `own_ngx_sdk` is used), Streamline's runtime for one `sl_asked` ([`takes_streamline`]:
/// not with the developer's own Streamline SDK, `own_sl_sdk`), and the game folder's files. The vendors' licenses must
/// have been accepted ([`check_accepted`]); Streamline's runtime needs the player's receipt (`sl_asked`).
#[allow(clippy::too_many_arguments)]
pub fn fetch(
    upscalers: &[Upscaler],
    windows: bool,
    own_ngx_sdk: Option<&Path>,
    own_sl_sdk: bool,
    sl_asked: bool,
    cache_only: bool,
    cache: &Path,
    out: &Path,
    r: &Reporter,
) -> Result<Fetched> {
    let dir = cache.join("runtimes");
    // (cache_only: a file not in the cache, or not its pin's, stops the build instead of being downloaded)
    let cached = |dir: &Path, repo: (&str, &str), file: &File, out: &Path, r: &Reporter| -> Result<PathBuf> {
        if cache_only {
            let at = dir.join(cached_name(file));
            return if sha256_of(&at).as_deref() == Some(file.sha256) {
                Ok(at)
            } else {
                Err(Error::player(
                    "runtimes_not_cached",
                    format!(
                        "{} is not in the builder's cache any more: build again with a connection, or add it again",
                        file.path
                    ),
                ))
            };
        }
        cached(dir, repo, file, out, r)
    };
    let mut got = Fetched::default();
    if upscalers.contains(&Upscaler::Dlss) {
        let platform: &[File] = if windows { &DLSS_WINDOWS } else { &DLSS_LINUX };
        let sdk = match own_ngx_sdk {
            Some(s) => s.to_path_buf(),
            None => {
                // (the SDK folder the compile reads: the cached files, linked into the layout LONGSHOT_NGX_SDK has)
                let sdk = dir.join(format!("ngx-{}-{}", if windows { "windows" } else { "linux" }, &DLSS_REPO.1[..12]));
                let put = || -> Result<()> {
                    for file in DLSS_COMMON.iter().chain(platform) {
                        let from = cached(&dir, DLSS_REPO, file, out, r)?;
                        let to = sdk.join(file.dest);
                        if sha256_of(&to).as_deref() != Some(file.sha256) {
                            fsx::link_or_copy(&from, &to)?;
                        }
                    }
                    Ok(())
                };
                if had(put(), Upscaler::Dlss, &mut got)? {
                    // (its time of use, for another release's prune: a folder this build reads is not old)
                    let _ = fsx::write_atomic(&sdk.join(SDK_USED), b"");
                    got.ngx_sdk = Some(sdk.clone());
                }
                sdk
            }
        };
        // (DLSS's runtimes in the game folder's ngx/, where gpu/vk/vk_dlss.cpp looks first; none when it was left out)
        let placed: Vec<(PathBuf, PathBuf, &'static str)> = platform[1..]
            .iter()
            .map(|f| (sdk.join(f.dest), out.join(dlss_dest(f)), f.sha256))
            .filter(|(f, _, _)| f.is_file() && !got.left_out.iter().any(|(u, _)| *u == Upscaler::Dlss))
            .collect();
        take_or_keep(out, placed, &mut got);
    }
    // (Streamline goes with DLSS: none when DLSS was left out)
    let had_dlss: Vec<Upscaler> =
        upscalers.iter().copied().filter(|u| !got.left_out.iter().any(|(l, _)| l == u)).collect();
    if takes_streamline(&had_dlss, windows, sl_asked, own_sl_sdk) {
        let get_zip = |to: &Path| download(SL_ZIP.0, to, &[out], r).map_err(|e| e.to_string());
        let unzip = |z: &Path, p: &[&str], t: &Path| unzip(z, p, t, out);
        let state = sl_runtime(&dir, out, &mut got, SL_RUNTIME, SL_ZIP, cache_only, get_zip, unzip, r);
        got.streamline = Some(state);
    }
    for (asked, repo, files) in [(Upscaler::Fsr4, FSR_REPO, FSR_FILES), (Upscaler::Xess, XESS_REPO, XESS_FILES)] {
        if !windows || !upscalers.contains(&asked) {
            continue;
        }
        // (the player's own files there: none downloaded)
        let theirs = players(out, files.iter().map(|f| out.join(f.dest)));
        if !theirs.is_empty() {
            got.kept.extend(theirs);
            continue;
        }
        let mut theirs = Vec::new();
        let fetched = files.iter().try_for_each(|file| {
            theirs.push((cached(&dir, repo, file, out, r)?, out.join(file.dest), file.sha256));
            Ok(())
        });
        if had(fetched, asked, &mut got)? {
            for (from, dst, sha) in theirs {
                got.pins.push((dst.clone(), sha));
                got.files.push((from, dst));
            }
        }
    }
    for k in &got.kept {
        r.log(format!("{k} in the game folder is not the pinned one: left as it is (delete it to get the pinned one)"));
    }
    Ok(got)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for a vendor's pinned files: `files` with their SHA-256s made to match `bytes`, as an import tests
    /// them (the real pins name the vendors' bytes, which no test has).
    fn pin_like(f: &File, bytes: &[u8]) -> bool {
        build_base::key::to_hex(&<sha2::Sha256 as sha2::Digest>::digest(bytes)) == f.sha256
    }

    #[test]
    fn an_import_takes_only_pinned_files_by_their_path_and_bytes() {
        let d = crate::scratch("runtimes-import");
        let cache = d.join("cache");
        // (a folder as GitHub's ZIP unpacks: the repository's name and commit first; bytes that are not the pinned
        // ones, and a file no pin names)
        let root = d.join("DLSS-9981c6350dc58c0ce21f024fd65e31e851c31689");
        std::fs::create_dir_all(root.join("include")).unwrap();
        std::fs::write(root.join("LICENSE.txt"), b"not NVIDIA's text").unwrap();
        std::fs::write(root.join("README.md"), b"readme").unwrap();
        assert!(!pin_like(&DLSS_COMMON[0], b"not NVIDIA's text"));
        let e = import(&d, &cache, true).unwrap_err();
        assert_eq!(e.code(), "no_vendor_files", "{e}");
        assert!(!files_cached(Upscaler::Dlss, true, &cache));
        // (the paths it would take: with GitHub's top folder or without, either system's)
        assert_eq!(pinned_at("DLSS-abc/LICENSE.txt").len(), 2, "DLSS's and XeSS's both are LICENSE.txt");
        assert!(pinned_at("include/nvsdk_ngx.h").iter().any(|f| f.path == "include/nvsdk_ngx.h"));
        assert!(pinned_at("a/b/include/nvsdk_ngx.h").is_empty(), "only one leading folder");
        assert!(pinned_at("README.md").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_import_reads_a_zip_and_says_what_is_ready() {
        let d = crate::scratch("runtimes-import-zip");
        let cache = d.join("cache");
        std::fs::create_dir_all(&d).unwrap();
        let zip_path = d.join("x.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.add_directory("xess-de0f/", o).unwrap();
            z.start_file("xess-de0f/LICENSE.txt", o).unwrap();
            std::io::Write::write_all(&mut z, b"not Intel's text").unwrap();
            z.finish().unwrap();
        }
        // (nothing pinned in it: refused, and nothing ready)
        assert_eq!(import(&zip_path, &cache, true).unwrap_err().code(), "no_vendor_files");
        // (not a ZIP)
        std::fs::write(d.join("y.zip"), b"text").unwrap();
        assert_eq!(import(&d.join("y.zip"), &cache, true).unwrap_err().code(), "not_a_vendor_zip");
        // (the play's check: every file of an upscaler under its cached name)
        for f in files_of(Upscaler::Xess, true).1 {
            std::fs::create_dir_all(cache.join("runtimes")).unwrap();
            std::fs::write(cache.join("runtimes").join(cached_name(f)), b"").unwrap();
        }
        assert!(files_cached(Upscaler::Xess, true, &cache));
        assert!(!files_cached(Upscaler::Dlss, true, &cache));
        assert!(files_cached(Upscaler::Fsr4, false, &cache), "FSR 4 on Linux downloads nothing");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_left_out_upscaler_says_how_to_add_it_by_hand() {
        let t = left_out_text(Upscaler::Dlss, "curl failed (exit code: 7)", true);
        assert!(t.contains("NVIDIA DLSS is left out of this build"), "{t}");
        assert!(
            t.contains("https://github.com/NVIDIA/DLSS/archive/9981c6350dc58c0ce21f024fd65e31e851c31689.zip"),
            "{t}"
        );
        assert!(t.contains("runtimes import"), "{t}");
        // (FSR 4 on Linux downloads nothing: no ZIP to name)
        assert_eq!(archive_url(Upscaler::Fsr4, false), None);
    }

    #[test]
    fn a_failure_of_this_pcs_disk_is_not_the_networks() {
        assert!(local_failure("curl", Some(23)) && local_failure("curl", Some(26)) && local_failure("wget", Some(3)));
        for (name, code) in
            [("curl", Some(6)), ("curl", Some(7)), ("curl", Some(35)), ("wget", Some(4)), ("curl", None)]
        {
            assert!(!local_failure(name, code), "{name} {code:?}");
        }
        // (it stops the build: not download_failed, which `had` takes for leaving an upscaler out)
        let mut got = Fetched::default();
        assert!(had(Err(cache_failed(Path::new("/c/x"), "curl failed (23)")), Upscaler::Dlss, &mut got).is_err());
        assert!(got.left_out.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_import_opens_only_where_a_pinned_file_would_be() {
        let d = crate::scratch("runtimes-import-links");
        let root = d.join("from/DLSS-abc");
        std::fs::create_dir_all(root.join("include")).unwrap();
        // (a dangling link elsewhere, and one at a pinned path: neither opened)
        std::os::unix::fs::symlink(d.join("nowhere"), root.join("broken")).unwrap();
        std::os::unix::fs::symlink(d.join("nowhere"), root.join("include/nvsdk_ngx.h")).unwrap();
        let e = import(&d.join("from"), &d.join("cache"), false).unwrap_err();
        assert_eq!(e.code(), "no_vendor_files", "{e}");
        // (nothing left in the cache from it)
        assert_eq!(std::fs::read_dir(d.join("cache/runtimes")).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_play_s_recovery_keeps_an_installed_streamline_and_downloads_none() {
        let (files, bytes, zip) = stand_in_runtime();
        let d = crate::scratch("runtimes-sl-cache-only");
        let (cache, out) = (d.join("cache"), d.join("out"));
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let never = |_: &Path| -> std::result::Result<(), String> { panic!("downloaded") };
        let asked = std::cell::RefCell::new(Vec::new());
        // (nothing beside the game, nothing cached: deferred, no download, no retry mark)
        let state = sl_runtime(
            &cache,
            &out,
            &mut Fetched::default(),
            files,
            zip,
            true,
            never,
            stand_in_unzip(&bytes, &asked),
            &r,
        );
        assert_eq!(state, SL_DEFERRED);
        assert!(!cache.join(sl_tried_name()).exists());
        // (the pinned runtime beside the game, the cache empty: kept, as any build keeps it)
        std::fs::create_dir_all(&out).unwrap();
        for (f, b) in files.iter().zip(bytes.iter()) {
            std::fs::write(out.join(f.dest), b.1).unwrap();
        }
        let mut got = Fetched::default();
        let state = sl_runtime(&cache, &out, &mut got, files, zip, true, never, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!(state, SL_PLACED);
        assert_eq!(got.files.len(), files.len());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_play_s_recovery_takes_the_cache_alone() {
        let d = crate::scratch("runtimes-cache-only");
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        // (nothing cached: no download tried, the build stopped, not the upscaler left out)
        let e =
            fetch(&[Upscaler::Xess], true, None, false, false, true, &d.join("cache"), &d.join("out"), &r).unwrap_err();
        assert_eq!(e.code(), "runtimes_not_cached", "{e}");
        // (a damaged file under the right name: not valid, so no recovery starts for it)
        let dir = d.join("cache/runtimes");
        std::fs::create_dir_all(&dir).unwrap();
        for f in files_of(Upscaler::Xess, true).1 {
            std::fs::write(dir.join(cached_name(f)), b"damaged").unwrap();
        }
        assert!(files_cached(Upscaler::Xess, true, &d.join("cache")));
        assert!(!files_valid(Upscaler::Xess, true, &d.join("cache")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_download_that_fails_leaves_its_upscaler_out_and_another_failure_stops() {
        let mut got = Fetched::default();
        let failed = Err(Error::player("download_failed", "no connection".to_string()));
        assert!(!had(failed, Upscaler::Dlss, &mut got).unwrap());
        assert_eq!(got.left_out, [(Upscaler::Dlss, "no connection".to_string())]);
        assert!(had(Ok(()), Upscaler::Xess, &mut got).unwrap());
        let disk = Err(Error::player("disk_full", "full".to_string()));
        assert!(had(disk, Upscaler::Xess, &mut got).is_err());
        assert_eq!(got.left_out.len(), 1);
    }

    #[test]
    fn each_file_is_pinned() {
        let all = DLSS_COMMON.iter().chain(&DLSS_LINUX).chain(&DLSS_WINDOWS).chain(FSR_FILES).chain(XESS_FILES);
        for file in all.chain(SL_RUNTIME) {
            assert_eq!(file.sha256.len(), 64, "{}", file.path);
            assert!(file.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{}", file.path);
        }
        for (_, c) in [DLSS_REPO, FSR_REPO, XESS_REPO, SL_REPO] {
            assert_eq!(c.len(), 40);
        }
        assert!(SL_ZIP.0.starts_with("https://github.com/NVIDIA-RTX/Streamline/releases/download/"));
        assert_eq!(SL_ZIP.1.len(), 64);
        assert_eq!(SL_PIN, SL_REPO.1, "the receipt is the release's commit, whole");
    }

    #[test]
    fn streamline_s_files_in_the_game_folder_are_the_builder_s_and_its_licenses_named_as_nvidia_s() {
        // (pinned: one of this release's, the builder's or scripts/fetch.py streamline --game's, is never kept as the
        // player's; the builder's go when no longer asked for, fetch.py's stay: crate::folder::install)
        for f in SL_RUNTIME {
            assert!(pinned_files().any(|(n, h)| n == f.dest && h == f.sha256), "{}", f.dest);
        }
        // (beside longshot-game.exe, where vk_dlssg.cpp loads sl.interposer.dll from, and no license read as Longshot's)
        let out = Path::new("game");
        assert!(streamline_files(out).iter().all(|p| p.parent() == Some(out)));
        let licenses: Vec<&str> = SL_RUNTIME.iter().map(|f| f.dest).filter(|d| d.ends_with(".txt")).collect();
        assert_eq!(licenses.len(), 3, "Streamline's, DLSS Frame Generation's and Reflex's");
        assert!(licenses.iter().all(|d| d.starts_with("LICENSE-NVIDIA-")), "{licenses:?}");
        // (what a build that does not place it takes out of the game folder)
        assert!(streamline_stays(Some(SL_PLACED)) && streamline_stays(Some(SL_KEPT)));
        assert!(!streamline_stays(Some(SL_SKIPPED)) && !streamline_stays(None));
    }

    #[test]
    fn streamline_s_runtime_is_taken_only_when_asked_for_a_windows_build_with_dlss() {
        let dlss = [Upscaler::Dlss];
        assert!(takes_streamline(&dlss, true, true, false));
        assert!(!takes_streamline(&dlss, true, false, false), "not asked: the profile's choice, the receipt");
        assert!(!takes_streamline(&dlss, false, true, false), "Linux");
        assert!(!takes_streamline(&[Upscaler::Fsr4], true, true, false), "no DLSS");
        assert!(!takes_streamline(&dlss, true, true, true), "the developer's own LONGSHOT_SL_SDK");
        // (not asked, or asked where it is not taken: no state, nothing fetched)
        let d = crate::scratch("runtimes-sl-rt-none");
        let ngx = d.join("ngx");
        std::fs::create_dir_all(&ngx).unwrap();
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        for (windows, own_sl) in [(false, false), (true, true)] {
            let got =
                fetch(&dlss, windows, Some(&ngx), own_sl, true, false, &d.join("cache"), &d.join("out"), &r).unwrap();
            assert_eq!(got.streamline, None);
        }
        assert!(!d.join("cache/runtimes").exists(), "nothing downloaded");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_fsr_4_library_a_build_fetches_is_one_whose_models_the_renderer_selects() {
        // (main's #2331: the renderer's FSR 4 model row is on only for an upscaler library whose SHA-256 is a row of
        // gpu/vk/fsr4_models.cpp's kKnown, the one whose private layout was read; a pin moved without a row there gives
        // players Auto only)
        let known =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../gpu/vk/fsr4_models.cpp"))
                .expect("gpu/vk/fsr4_models.cpp");
        let table = &known[known.find("const KnownLibrary kKnown[] = {").expect("kKnown")..];
        let table = &table[..table.find("};").unwrap()];
        let upscaler = FSR_FILES.iter().find(|f| f.dest == "amd_fidelityfx_upscaler_vk.dll").unwrap();
        assert!(table.contains(&format!("\"{}\"", upscaler.sha256)), "{} is not in kKnown:\n{table}", upscaler.sha256);
    }

    #[test]
    fn what_needs_which_license() {
        let all = [Upscaler::Dlss, Upscaler::Fsr4, Upscaler::Xess];
        assert_eq!(vendors(&all, true, false), [Vendor::Nvidia, Vendor::Amd, Vendor::Intel]);
        assert_eq!(vendors(&all, false, false), [Vendor::Nvidia], "Linux: the player's own FSR 4, no XeSS library");
        assert_eq!(vendors(&all, false, true), [], "a developer's own NGX SDK");
        assert!(check_accepted(&[Vendor::Nvidia], &[]).is_err());
        assert!(check_accepted(&[Vendor::Nvidia], &[Vendor::Nvidia]).is_ok());
        assert_eq!(Vendor::parse_list("nvidia, AMD").unwrap(), [Vendor::Nvidia, Vendor::Amd]);
        assert!(Vendor::parse_list("acme").is_err());
    }

    #[test]
    fn the_builder_s_own_dll_of_an_earlier_pin_is_replaced_and_the_player_s_kept() {
        let d = crate::scratch("runtimes-pin");
        let (src, out) = (d.join("src"), d.join("out"));
        std::fs::create_dir_all(&src).unwrap();
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        // (each XeSS file installed by the builder under an earlier pin: other bytes than this pin's)
        let dsts = game_folder_files(Upscaler::Xess, true, &out);
        let files: Vec<(PathBuf, PathBuf)> = dsts
            .iter()
            .map(|dst| {
                let f = src.join(dst.file_name().unwrap());
                std::fs::write(&f, b"an earlier pin's").unwrap();
                (f, dst.clone())
            })
            .collect();
        crate::folder::install(&out, &files, &[], &[], None).unwrap();
        // (cached already, so nothing is downloaded: the test sees which files the build would install)
        let cache = d.join("cache");
        for file in XESS_FILES {
            let name = file.path.rsplit('/').next().unwrap();
            let at = cache.join("runtimes").join(format!("{}-{name}", file.sha256));
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, b"x").unwrap();
        }
        let theirs = players(&out, dsts.iter().cloned());
        assert!(theirs.is_empty(), "the builder's own earlier files are not the player's: {theirs:?}");
        std::fs::write(&dsts[0], b"the player's own").unwrap();
        assert_eq!(players(&out, dsts.iter().cloned()).len(), 1);
        let got = fetch(&[Upscaler::Xess], true, None, false, false, false, &cache, &out, &r);
        assert!(got.is_ok_and(|g| g.files.is_empty() && g.kept.len() == 1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_pinned_file_with_no_note_is_the_builder_s_and_any_other_the_player_s() {
        let d = crate::scratch("runtimes-earlier");
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let dst = out.join("libxess.dll");
        std::fs::write(&dst, b"a builder's, of an earlier pin").unwrap();
        let sha = sha256_of(&dst).unwrap();
        let earlier = [("libxess.dll", sha.as_str())];
        // (no installed note: the earlier pin's hash says it is the builder's; without the table it is the player's)
        assert!(players_with(&out, [dst.clone()].into_iter(), &earlier).is_empty());
        assert_eq!(players_with(&out, [dst.clone()].into_iter(), &[]), ["libxess.dll"]);
        std::fs::write(&dst, b"the player's own").unwrap();
        assert_eq!(players_with(&out, [dst].into_iter(), &earlier), ["libxess.dll"]);
        assert!(pinned_files().any(|(n, h)| n == "libxess.dll" && h == XESS_FILES[0].sha256));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_downloader_beside_the_program_or_in_the_game_folder_is_not_run() {
        if cfg!(windows) {
            return;
        }
        let d = crate::scratch("runtimes-curl");
        let (game, sys) = (d.join("game"), d.join("sys"));
        for dir in [&game, &sys] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("curl"), b"").unwrap();
        }
        let path = std::env::join_paths([Path::new("relative"), &game, &sys]).unwrap();
        assert_eq!(downloader("curl", Some(path.clone()), &[&game]), Some(sys.join("curl")));
        assert_eq!(downloader("curl", Some(path), &[&game, &sys]), None);
        assert!(CURL[0] == "-q" && CURL.contains(&"--globoff") && CURL.windows(2).any(|w| w == ["--proto", "=https"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_players_own_dll_is_left_alone() {
        let d = crate::scratch("runtimes");
        std::fs::write(d.join("libxess.dll"), b"the player's own").unwrap();
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let got = fetch(&[Upscaler::Xess], true, None, false, false, false, &d.join("cache"), &d, &r).unwrap();
        assert_eq!(got.kept, ["libxess.dll"]);
        assert!(got.files.is_empty(), "nothing downloaded or copied");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_windows_dlss_build_whose_streamline_runtime_cannot_be_had_goes_on_without_it() {
        // (Streamline's headers are the tree's: nothing of Streamline asks for a vendor's license or is downloaded for
        // a build not asked for its runtime)
        let dlss = [Upscaler::Dlss, Upscaler::Fsr4];
        assert_eq!(vendors(&dlss, true, true), [Vendor::Amd], "a developer's NGX SDK: nothing of NVIDIA's to accept");
        // (through fetch itself, no network: a cache that can't be written, as a full or read-only disk)
        let d = crate::scratch("runtimes-sl-fetch");
        let (ngx, cache) = (d.join("ngx"), d.join("cache"));
        std::fs::create_dir_all(&ngx).unwrap();
        std::fs::write(&cache, b"a file, not a folder").unwrap();
        let said = Said::default();
        let r = Reporter::to(build_core::report::Format::Json, Box::new(said.clone()));
        let got = fetch(&[Upscaler::Dlss], true, Some(&ngx), false, false, false, &cache, &d.join("out"), &r);
        let text = said.text();
        assert!(got.is_ok_and(|g| g.streamline.is_none()), "{text}");
        assert!(!text.contains("streamline_skipped"), "not asked for its runtime: nothing to say: {text}");
        // (its runtime asked for: left out, said once, nothing downloaded, the build goes on)
        let said = Said::default();
        let r = Reporter::to(build_core::report::Format::Json, Box::new(said.clone()));
        let got = fetch(&[Upscaler::Dlss], true, Some(&ngx), false, true, false, &cache, &d.join("out"), &r).unwrap();
        assert_eq!(got.streamline, Some(SL_SKIPPED));
        assert!(got.files.iter().all(|f| !f.1.ends_with("sl.interposer.dll")));
        assert_eq!(said.text().matches("\"streamline_skipped\"").count(), 1, "{}", said.text());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A stand-in for SL_RUNTIME and its zip (not NVIDIA's files: none are in the repository): the files, each one's
    /// bytes by its path in the zip, and the zip (its URL, its bytes' SHA-256).
    #[allow(clippy::type_complexity)]
    fn stand_in_runtime() -> (&'static [File], Vec<(&'static str, &'static [u8])>, (&'static str, &'static str)) {
        use sha2::Digest;
        let hex = |b: &[u8]| -> &'static str {
            Box::leak(build_base::key::to_hex(&sha2::Sha256::digest(b)).into_boxed_str())
        };
        let bytes: Vec<(&'static str, &'static [u8])> =
            vec![("bin/x64/sl.interposer.dll", &b"interposer"[..]), ("bin/x64/reflex.license.txt", &b"terms"[..])];
        let files = vec![
            f(bytes[0].0, hex(bytes[0].1), "sl.interposer.dll"),
            f(bytes[1].0, hex(bytes[1].1), "LICENSE-NVIDIA-REFLEX.txt"),
        ];
        (Box::leak(files.into_boxed_slice()), bytes, ("https://example.invalid/sdk.zip", hex(b"the zip")))
    }

    /// An unzip that writes the stand-in's bytes (`bytes`) of each path asked, and says which were.
    fn stand_in_unzip<'a>(
        bytes: &'a [(&'static str, &'static [u8])],
        asked: &'a std::cell::RefCell<Vec<String>>,
    ) -> impl FnMut(&Path, &[&str], &Path) -> std::result::Result<(), String> + 'a {
        move |zip: &Path, paths: &[&str], to: &Path| {
            assert_eq!(std::fs::read(zip).unwrap(), b"the zip");
            for p in paths {
                asked.borrow_mut().push(p.to_string());
                let (_, b) = bytes.iter().find(|(n, _)| n == p).ok_or(format!("{p} is not in the zip"))?;
                let at = to.join(p);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, b).unwrap();
            }
            Ok(())
        }
    }

    #[test]
    fn streamline_s_runtime_comes_out_of_its_zip_once_and_goes_beside_the_game() {
        let d = crate::scratch("runtimes-sl-rt");
        let (cache, out) = (d.join("runtimes"), d.join("out"));
        let (files, bytes, zip) = stand_in_runtime();
        let (downloads, asked) = (std::cell::Cell::new(0), std::cell::RefCell::new(Vec::new()));
        let get_zip = |to: &Path| {
            downloads.set(downloads.get() + 1);
            std::fs::write(to, b"the zip").map_err(|e| e.to_string())
        };
        let said = Said::default();
        let r = Reporter::to(build_core::report::Format::Json, Box::new(said.clone()));
        let mut got = Fetched::default();
        let state = sl_runtime(&cache, &out, &mut got, files, zip, false, get_zip, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!(state, SL_PLACED, "{}", said.text());
        assert_eq!(downloads.get(), 1);
        assert_eq!(
            got.files.iter().map(|f| f.1.clone()).collect::<Vec<_>>(),
            [out.join("sl.interposer.dll"), out.join("LICENSE-NVIDIA-REFLEX.txt")]
        );
        assert_eq!(
            got.pins,
            [
                (out.join("sl.interposer.dll"), files[0].sha256),
                (out.join("LICENSE-NVIDIA-REFLEX.txt"), files[1].sha256)
            ]
        );
        // (from the cache, as every vendor file: and neither the zip nor what it was unpacked into is left)
        assert_eq!(std::fs::read(&got.files[0].0).unwrap(), b"interposer");
        assert_eq!(got.files[0].0, cache.join(format!("{}-sl.interposer.dll", files[0].sha256)));
        let left: Vec<_> = std::fs::read_dir(&cache).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "the two files alone: {left:?}");
        // (the next build: from the cache, nothing downloaded; one file gone from it: that one alone taken out)
        let mut again = Fetched::default();
        let state =
            sl_runtime(&cache, &out, &mut again, files, zip, false, get_zip, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!((state, downloads.get(), again.files.len()), (SL_PLACED, 1, 2));
        std::fs::remove_file(&got.files[1].0).unwrap();
        asked.borrow_mut().clear();
        let state = sl_runtime(
            &cache,
            &out,
            &mut Fetched::default(),
            files,
            zip,
            false,
            get_zip,
            stand_in_unzip(&bytes, &asked),
            &r,
        );
        assert_eq!((state, downloads.get()), (SL_PLACED, 2));
        assert_eq!(*asked.borrow(), ["bin/x64/reflex.license.txt"]);
        assert!(!said.text().contains("streamline_skipped"), "{}", said.text());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_players_streamline_file_keeps_streamline_s_runtime_as_it_is_and_nothing_is_downloaded() {
        let d = crate::scratch("runtimes-sl-rt-kept");
        let (cache, out) = (d.join("runtimes"), d.join("out"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("sl.interposer.dll"), b"the player's own, another release's").unwrap();
        let (files, bytes, zip) = stand_in_runtime();
        let asked = std::cell::RefCell::new(Vec::new());
        let get_zip = |_: &Path| -> std::result::Result<(), String> { panic!("nothing is downloaded") };
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let mut got = Fetched::default();
        let state = sl_runtime(&cache, &out, &mut got, files, zip, false, get_zip, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!(state, SL_KEPT);
        assert_eq!(got.kept, ["sl.interposer.dll"]);
        assert!(got.files.is_empty() && got.pins.is_empty(), "none of it put beside another release's");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn streamline_s_runtime_beside_the_game_already_needs_no_cache_and_no_network() {
        // (put there by a build, then the cache's prune let the zip's files go: offline, an update keeps them)
        let d = crate::scratch("runtimes-sl-rt-there");
        let (cache, out) = (d.join("runtimes"), d.join("out"));
        let (files, bytes, zip) = stand_in_runtime();
        let asked = std::cell::RefCell::new(Vec::new());
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let good_zip = |to: &Path| std::fs::write(to, b"the zip").map_err(|e| e.to_string());
        let mut got = Fetched::default();
        let state = sl_runtime(&cache, &out, &mut got, files, zip, false, good_zip, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!(state, SL_PLACED);
        crate::folder::install(&out, &got.files, &got.pins, &[], None).unwrap();
        for (src, _) in &got.files {
            std::fs::remove_file(src).unwrap();
        }
        let offline = |_: &Path| -> std::result::Result<(), String> { Err("curl failed (exit code: 6)".into()) };
        let said = Said::default();
        let r = Reporter::to(build_core::report::Format::Json, Box::new(said.clone()));
        let mut again = Fetched::default();
        let state =
            sl_runtime(&cache, &out, &mut again, files, zip, false, offline, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!(state, SL_PLACED, "{}", said.text());
        assert!(again.kept.is_empty() && !said.text().contains("streamline_skipped"), "{}", said.text());
        let dests = streamline_files_of(files, &out);
        assert_eq!(again.files.iter().map(|f| f.1.clone()).collect::<Vec<_>>(), dests, "each from where it is");
        let count = crate::folder::install(&out, &again.files, &again.pins, &[], None).unwrap();
        assert_eq!(count.kept, dests.len(), "left as they are: nothing copied");
        assert!(crate::folder::ours_of(&out, dests.iter().cloned()).iter().all(|(_, o)| *o), "still noted as its own");
        // (the note lost, as a note unwritten or a crash before it: the pinned files there noted as the builder's
        // again, so taking Streamline away later takes them out, never leaves them for the game to load)
        std::fs::remove_file(out.join(crate::folder::RECORD_FILE)).unwrap();
        let mut lost = Fetched::default();
        let state = sl_runtime(&cache, &out, &mut lost, files, zip, false, offline, stand_in_unzip(&bytes, &asked), &r);
        assert_eq!(state, SL_PLACED);
        crate::folder::install(&out, &lost.files, &lost.pins, &[], None).unwrap();
        assert!(crate::folder::ours_of(&out, dests.iter().cloned()).iter().all(|(_, o)| *o), "noted again");
        assert!(dests.iter().all(|d| d.is_file()));
        crate::folder::install(&out, &[], &[], &dests, None).unwrap();
        assert!(dests.iter().all(|d| !d.exists()), "taken out once Streamline is not wanted");
        // (gone: from the cache, which has none, and offline: left out)
        let state = sl_runtime(
            &cache,
            &out,
            &mut Fetched::default(),
            files,
            zip,
            false,
            offline,
            stand_in_unzip(&bytes, &asked),
            &r,
        );
        assert_eq!(state, SL_SKIPPED);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn streamline_files_of(files: &[File], out: &Path) -> Vec<PathBuf> {
        files.iter().map(|f| out.join(f.dest)).collect()
    }

    #[test]
    fn a_play_tries_streamline_s_runtime_again_minutes_after_a_failed_download_and_never_for_other_files() {
        let d = crate::scratch("runtimes-sl-retry");
        let (cache, out) = (d.join("cache"), d.join("out"));
        let dir = cache.join("runtimes");
        let now = std::time::SystemTime::now;
        let later = || now() + SL_RETRY_AFTER + std::time::Duration::from_secs(60);
        assert!(sl_retry_due(&cache, now()), "no mark: an earlier builder's skipped, or the cache pruned");
        let (files, bytes, zip) = stand_in_runtime();
        let asked = std::cell::RefCell::new(Vec::new());
        let r = Reporter::to(build_core::report::Format::Text, Box::new(std::io::sink()));
        let offline = |_: &Path| -> std::result::Result<(), String> { Err("curl failed (exit code: 6)".into()) };
        let state = sl_runtime(
            &dir,
            &out,
            &mut Fetched::default(),
            files,
            zip,
            false,
            offline,
            stand_in_unzip(&bytes, &asked),
            &r,
        );
        assert_eq!(state, SL_SKIPPED);
        assert!(!sl_retry_due(&cache, now()), "a download that failed: not again at once");
        assert!(sl_retry_due(&cache, later()), "minutes later: again");
        assert!(sl_retry_due(&cache, now() - std::time::Duration::from_secs(3600)), "a clock set back: again");
        let other_zip = |to: &Path| std::fs::write(to, b"another zip").map_err(|e| e.to_string());
        let state = sl_runtime(
            &dir,
            &out,
            &mut Fetched::default(),
            files,
            zip,
            false,
            other_zip,
            stand_in_unzip(&bytes, &asked),
            &r,
        );
        assert_eq!(state, SL_SKIPPED);
        assert!(!sl_retry_due(&cache, later()), "not the pinned zip: not again at a play, for this pin");
        let good_zip = |to: &Path| std::fs::write(to, b"the zip").map_err(|e| e.to_string());
        // (the pinned zip, and this PC's tar fails on it (a full disk, a file held): this PC's, minutes later again,
        // once: failed again, it is this PC's tar, and a play does not download the same zip for it every time; no tar
        // at all: not again at a play)
        let tar_fails = |_: &Path, _: &[&str], _: &Path| -> std::result::Result<(), String> {
            Err("tar failed (exit code: 1): write error".into())
        };
        let no_tar = |_: &Path, _: &[&str], _: &Path| -> std::result::Result<(), String> { Err(NO_TAR.into()) };
        let state = sl_runtime(&dir, &out, &mut Fetched::default(), files, zip, false, good_zip, tar_fails, &r);
        assert_eq!(state, SL_SKIPPED);
        assert!(!sl_retry_due(&cache, now()) && sl_retry_due(&cache, later()), "tar failed: minutes later again");
        let state = sl_runtime(&dir, &out, &mut Fetched::default(), files, zip, false, good_zip, tar_fails, &r);
        assert_eq!(state, SL_SKIPPED);
        assert!(!sl_retry_due(&cache, later()), "tar failed again: not again at a play");
        let _ = std::fs::remove_file(dir.join(sl_tried_name()));
        let state = sl_runtime(&dir, &out, &mut Fetched::default(), files, zip, false, good_zip, no_tar, &r);
        assert_eq!(state, SL_SKIPPED);
        assert!(!sl_retry_due(&cache, later()), "no tar: not again at a play");
        let state = sl_runtime(
            &dir,
            &out,
            &mut Fetched::default(),
            files,
            zip,
            false,
            good_zip,
            stand_in_unzip(&bytes, &asked),
            &r,
        );
        assert_eq!(state, SL_PLACED);
        assert!(!dir.join(sl_tried_name()).exists() && sl_retry_due(&cache, now()), "had: the mark gone");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn streamline_s_runtime_not_had_is_left_out_said_once_and_nothing_half_made() {
        let d = crate::scratch("runtimes-sl-rt-skipped");
        let (cache, out) = (d.join("runtimes"), d.join("out"));
        let (files, bytes, zip) = stand_in_runtime();
        let asked = std::cell::RefCell::new(Vec::new());
        // (offline; a zip not the pinned one; a file in it not the pinned one)
        let offline = |_: &Path| -> std::result::Result<(), String> { Err("curl failed (exit code: 6)".into()) };
        let other_zip = |to: &Path| std::fs::write(to, b"another zip").map_err(|e| e.to_string());
        let mut wrong = bytes.clone();
        wrong[0].1 = &b"not the pinned one"[..];
        let good_zip = |to: &Path| std::fs::write(to, b"the zip").map_err(|e| e.to_string());
        for (case, why) in [(0, "curl failed"), (1, "not the pinned"), (2, "bin/x64/sl.interposer.dll in sdk.zip")] {
            let said = Said::default();
            let r = Reporter::to(build_core::report::Format::Json, Box::new(said.clone()));
            let mut got = Fetched::default();
            let state = match case {
                0 => sl_runtime(&cache, &out, &mut got, files, zip, false, offline, stand_in_unzip(&bytes, &asked), &r),
                1 => {
                    sl_runtime(&cache, &out, &mut got, files, zip, false, other_zip, stand_in_unzip(&bytes, &asked), &r)
                }
                _ => {
                    sl_runtime(&cache, &out, &mut got, files, zip, false, good_zip, stand_in_unzip(&wrong, &asked), &r)
                }
            };
            let text = said.text();
            assert_eq!(state, SL_SKIPPED, "case {case}");
            assert_eq!(text.matches("\"streamline_skipped\"").count(), 1, "case {case}: {text}");
            assert!(text.contains(why), "case {case}: {text}");
            assert!(got.files.is_empty() && got.pins.is_empty(), "case {case}");
            // (no zip, no unpacked folder left; no file of the zip in the cache that is not the pinned one)
            let left: Vec<_> = std::fs::read_dir(&cache).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(left.iter().all(|n| !n.to_string_lossy().ends_with(".tmp")), "case {case}: {left:?}");
            assert!(!cache.join(format!("{}-sl.interposer.dll", files[0].sha256)).exists(), "case {case}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What a Reporter said, as JSON lines.
    #[derive(Clone, Default)]
    struct Said(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Said {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Said {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }
}
