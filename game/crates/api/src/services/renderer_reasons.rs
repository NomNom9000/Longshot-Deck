//! Why the renderer locks a setting, or does not offer an upscaler: it says a code, the text the menu shows (a
//! translation key) is here. The renderer's codes: `gpu/vk/settings/`'s locks and `caps_upscaler`.

use host_sys::settings_link::{LsCapabilities, c_text};

/// Each code and its text.
const TEXTS: &[(&str, &str)] = &[
    // (locks)
    ("gpu_clock_driver", "GPU performance is available on Steam Deck only. Your system manages clocks on this device."),
    ("dlss_preset_env", "Set for this run by RX_VK_DLSS_PRESET."),
    ("not_dlss", "Used by NVIDIA DLSS and DLAA: choose one in the Upscaler row."),
    ("not_fsr4", "Used by AMD FSR 4: choose it in the Upscaler row."),
    (
        "not_dlaa",
        "DLAA only: set the Render resolution to Native. DLSS's other modes draw the 3D smaller than the picture, which this cannot go back into.",
    ),
    ("framegen_2x", "DLSS Frame Generation runs at 2x on this GPU."),
    ("framegen_2x_fsr4", "FSR 4 Frame Generation runs at 2x."),
    (
        "window_is_output",
        "The window is the Output resolution's size: nothing to scale. The choice is kept for another size.",
    ),
    (
        "queue_priority_env",
        "Set by RX_VK_QUEUE_PRIORITY (longshot_env.txt or the environment): remove that line to choose here.",
    ),
    // (why DLSS and DLAA are not offered: vk_dlss.h DlssWhy)
    ("dlss:1", "DLSS and DLAA: not in this build (built without NVIDIA's DLSS SDK, see the readme)."),
    ("dlss:2", "DLSS and DLAA: off for this run (RX_VK_DLSS=0)."),
    ("dlss:3", "DLSS and DLAA: need an NVIDIA RTX GPU."),
    ("dlss:4", "DLSS and DLAA: need a newer NVIDIA driver."),
    ("dlss:5", "DLSS and DLAA: DLSS's runtime was not found (the game folder's ngx folder, see the readme)."),
    (
        "dlss:6",
        "DLSS and DLAA: NVIDIA's NGX on Linux loads DLSS's runtime only from a folder named in ASCII (see the readme).",
    ),
    ("dlss:7", "DLSS and DLAA: NVIDIA's NGX could not start DLSS (the log says why)."),
    // (why FSR 4 is not: vk_fsr4.h FsrWhy)
    ("fsr4:1", "AMD FSR 4: not in this build (see the readme)."),
    ("fsr4:2", "AMD FSR 4: off for this run (RX_VK_FSR4=0)."),
    ("fsr4:3", "AMD FSR 4: AMD's files were not found beside the game (see the readme)."),
    ("fsr4:4", "AMD FSR 4: AMD's files have no FSR 4 for this GPU."),
    // (why XeSS is not: vk_xess.h XessWhy)
    ("xess:1", "Intel XeSS: Windows only (Intel makes no XeSS library for Linux)."),
    ("xess:2", "Intel XeSS: off for this run (RX_VK_XESS=0)."),
    ("xess:3", "Intel XeSS: Intel's libxess.dll was not found beside the game (see the readme)."),
    ("xess:4", "Intel XeSS: the GPU or its Vulkan driver lacks what XeSS needs."),
    ("xess:5", "Intel XeSS: Intel's library does not run on this GPU or driver."),
];

/// The text of a code; `""` for none, and for a code not known.
#[must_use]
pub fn text(code: &str) -> &'static str {
    TEXTS.iter().find(|(c, _)| *c == code).map_or("", |(_, t)| t)
}

/// The field's code replaced by its text, NUL-ended, cut at a character's end.
fn replace(field: &mut [u8]) {
    let t = text(&c_text(field));
    let mut n = t.len().min(field.len().saturating_sub(1));
    while !t.is_char_boundary(n) {
        n -= 1;
    }
    field.fill(0);
    field[..n].copy_from_slice(&t.as_bytes()[..n]);
}

/// The renderer's codes in the capabilities replaced by their texts.
pub fn capabilities(c: &mut LsCapabilities) {
    for why in &mut c.upscaler_why {
        replace(why);
    }
    let n = usize::from(c.n_locked);
    for lock in c.locked.iter_mut().take(n) {
        replace(&mut lock.why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renderers_code_reads_as_its_text() {
        let mut c = LsCapabilities::default();
        c.upscaler_why[0][..6].copy_from_slice(b"dlss:3");
        c.n_locked = 1;
        c.locked[0].key[..10].copy_from_slice(b"dlss_model");
        c.locked[0].why[..8].copy_from_slice(b"not_dlss");
        capabilities(&mut c);
        assert_eq!(c.upscaler_why(), ["DLSS and DLAA: need an NVIDIA RTX GPU.", "", ""].map(str::to_owned));
        assert_eq!(c.locked()[0].1, "Used by NVIDIA DLSS and DLAA: choose one in the Upscaler row.");
        assert_eq!(text("nothing"), "");
    }

    #[test]
    fn every_code_the_renderer_says_has_its_text() {
        // (the renderer's sources: each lock's code, and the reasons' ranges by their enums)
        let vk = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../gpu/vk");
        for file in ["settings/upscaler.cpp", "settings/framegen.cpp", "settings/threads.cpp", "settings/settings.cpp"]
        {
            let source = std::fs::read_to_string(vk.join(file)).expect("the renderer's source");
            for line in source.lines().filter(|l| l.contains("// (reason code)")) {
                let code = line.split('"').nth(1).expect("a code in quotes");
                assert!(!text(code).is_empty(), "{file}: no text for {code}");
            }
        }
    }
}
