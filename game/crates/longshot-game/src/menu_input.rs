//! The Insert menu's state (`api::services::menu_input`) over the host: the renderer's calls at each present
//! ([`game_ui_begin`], then `game_ui_present`'s input and answer) and the control bridge's status.

use core::ffi::{c_char, c_int};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, OnceLock};

use api::services::menu_input::{self as menu, Begin, Input as MenuInput, Present, Shell};
use game_core::menus::pause_pages::{self, Canvas, FooterAction, HostedPage, OverlayState};
use game_ui::core::Host;
use game_ui::input::{Input, Output, PromptIcons, flag, nav, out};
use game_ui::pause_footer::{Action, GuideStyle, GuideText, Hint, Spec};
use host_sys::bindings::{self, Set};
use host_sys::devices as host;
use host_sys::settings_link::{self as link, Preview};

/// Whether the Insert menu is open, 1 or 0. Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_insert_menu_open() -> c_int {
    c_int::from(menu::is_open())
}

/// `MKW_UI_BEGIN_*` (`gpu/vk/vk_api.h`).
const BEGIN_FRONT: u32 = 1;
const BEGIN_OFFSCREEN: u32 = 2;
/// `MKW_UI_SHELL_*`.
const SHELL_MODAL: u32 = 1;
const SHELL_DEBUG: u32 = 2;
const SHELL_KEYS: u32 = 4;
const SHELL_PAD: u32 = 8;
const SHELL_PAUSE: u32 = 16;
const SHELL_PAUSE_HEADER: u32 = 32;
/// `HOS_PROMPT_SWITCH`.
const PROMPT_SWITCH: i32 = 0;

#[derive(Clone, Copy)]
struct PresentPad {
    game: (i32, i32),
    insert: (i32, i32),
    face: i32,
    custom: bool,
}

thread_local! {
    // The renderer calls begin, the binding query, and present on the same thread.
    static PRESENT_PAD: Cell<Option<PresentPad>> = const { Cell::new(None) };
}

fn bound(settings: Option<&host_sys::settings_abi::LsSettings>) -> PresentPad {
    use binds::{Set, control};
    let (a, b) = crate::options::early_doc()
        .with_binds(|t| (t.binding(Set::Pad, control::A, 0), t.binding(Set::Pad, control::B, 0)));
    let (confirm, back) = settings.map_or((0, 0), |s| (s.menu_confirm_button, s.menu_back_button));
    let custom = (1..=4).contains(&confirm) || (1..=4).contains(&back);
    PresentPad {
        game: menu::confirm_back(a, b),
        insert: menu::menu_face_buttons(a, b, confirm, back),
        face: -1,
        custom,
    }
}

fn sampled_pad(settings: Option<&host_sys::settings_abi::LsSettings>) -> PresentPad {
    PresentPad { face: host::prompts_face(), ..bound(settings) }
}

pub(crate) fn face_positions() -> i32 {
    let pad = PRESENT_PAD.get().unwrap_or_else(|| sampled_pad(link::now()));
    let (confirm, back) = pad.insert;
    let compact = menu::compact_button(pad.face == PROMPT_SWITCH, confirm, back);
    ((pad.face + 1) << 13) | (i32::from(pad.custom) << 12) | (compact << 8) | (confirm << 4) | back
}

// A headless renderer without overlays never calls game_ui_begin. A stall between
// presents on a renderer that does tick the UI must not change who handles Back.
static FIRST_UI_TICK: OnceLock<std::time::Instant> = OnceLock::new();

pub(crate) fn has_ui_ticks() -> bool {
    FIRST_UI_TICK.get().is_some()
}

fn clock_ns() -> u64 {
    u64::try_from(FIRST_UI_TICK.get_or_init(std::time::Instant::now).elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn begin(flags: u32) -> Shell {
    let settings = link::now();
    let mut pad = bound(settings);
    let front = flags & BEGIN_FRONT != 0;
    let places = crate::ui::places();
    // (polled, not taken from the window's queue: a mod's window or page reads these presses)
    let list_keys = (0u32..)
        .zip(menu::list_keys(places))
        .filter(|&(_, k)| front && host::key_held(i32::from(k)) && host::keyboard_counts(i32::from(k)))
        .fold(0, |all, (bit, _)| all | 1 << bit);
    let at = Begin {
        front,
        list_keys,
        places,
        offscreen: flags & BEGIN_OFFSCREEN != 0,
        now_ns: clock_ns(),
        // (the shortcuts' keybinds: each its key's code and its chord, the controller's own inputs; none without a
        // snapshot but Esc, as the menu's own default)
        menu_key: settings.map_or(0, |s| s.menu_shortcut),
        menu_pad: settings.map_or(0, |s| s.menu_shortcut_pad.cast_unsigned()),
        menu_esc: settings.is_none_or(|s| s.menu_esc != 0),
        palette_key: settings.map_or(0, |s| s.command_palette_key),
        palette_pad: settings.map_or(0, |s| s.command_palette_key_pad.cast_unsigned()),
        prompt: crate::mods_host::prompt_serial(),
        pad: host::pad_raw(),
        bound: pad.insert,
        // (asked only while a script waits for it: the renderer's lock)
        preview: menu::Script::env().is_some_and(|s| s.starts_with("confirm:")) && link::preview(Preview::Seconds) > 0,
    };
    let shell = menu::with(|m| m.begin(&at, &mut host::take_key_press, &crate::mods_host::current_mod_keys));
    if shell.modal {
        pad.face = host::prompts_face();
    }
    PRESENT_PAD.set(Some(pad));
    shell
}

/// A present's start, before the renderer takes the UI's keys: the menu's keys and buttons taken and acted on
/// (`flags`: `MKW_UI_BEGIN_*`). `MKW_UI_SHELL_*`; `reserved`: eight words, a bit a virtual-key code that is the game's
/// this present.
///
/// # Safety
///
/// `reserved` null or writable for eight words. The renderer's presents, one at a time.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_ui_begin(flags: u32, reserved: *mut u32) -> u32 {
    let shell = begin(flags);
    if shell.modal || shell.debug {
        pause_pages::cover_input();
    }
    let pause_header = !shell.modal
        && !shell.debug
        && pause_pages::overlay_visible(crate::sysmods::pause_letterbox())
        && !game_core::menus::pause_page_covered();
    let pause = pause_header && pause_pages::show_custom_body();
    if !reserved.is_null() {
        // SAFETY: the caller's: eight words.
        unsafe { core::ptr::copy_nonoverlapping(shell.reserved.as_ptr(), reserved, shell.reserved.len()) };
    }
    [
        (shell.modal, SHELL_MODAL),
        (shell.debug, SHELL_DEBUG),
        (shell.keys_used, SHELL_KEYS),
        (shell.pad_used, SHELL_PAD),
        (pause, SHELL_PAUSE),
        (pause_header, SHELL_PAUSE_HEADER),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .fold(0, |all, (_, bit)| all | bit)
}

/// The renderer's input made the menu's: its page hosted, its switches, moves and unit. `unit`, `safe` and `share`
/// (the Menu size's) come back for the menu's page, unit 0 without one.
pub(crate) fn input(inp: &mut Input, width: u32, height: u32) -> (f32, f32, f32) {
    let settings = link::now();
    let pad = PRESENT_PAD.take().unwrap_or_else(|| sampled_pad(settings));
    let raw = host::pad_raw();
    // (one read of the bindings: Confirm and Back, and where the game's faces are, which a pad Keybind names by their
    // letters; the inputs it takes are the controller's own, binds::chord)
    let faces = crate::options::early_doc().with_binds(|t| t.faces());
    let read = MenuInput {
        keys: &inp.keys,
        typed: !inp.text.is_empty(),
        pressed: inp.pressed,
        compact_key: settings.map_or(0, |s| s.compact_menu_key),
        compact_pad: settings.map_or(0, |s| s.compact_menu_key_pad.cast_unsigned()),
        pad: raw,
        bound: pad.insert,
        popout_focused: inp.focus_in != 0,
        nintendo: pad.face == PROMPT_SWITCH,
        places: crate::ui::places(),
    };
    let p: Present = menu::with(|m| m.present(&read, &host::key_held, &host::keyboard_counts));
    if p.pad_held {
        inp.pad = raw & binds::chord::NOTE_INPUTS; // (the right stick's ways: an ocarina note's Keybind takes them)
        inp.pad_faces = Some(faces);
    }
    inp.pad_lost = p.pad_lost;
    let (a, b) = pad.game;
    inp.set_playstation_action_buttons(a, b, menu::compact_button(false, a, b));
    inp.prompt_icons = prompt_icons(host::prompts_face());
    let size = apply(inp, &p, width, height, settings.map_or(0, |s| s.menu_size));
    let letterbox = crate::sysmods::pause_letterbox();
    let overlay = if inp.host.is_some() || p.menu_open {
        OverlayState::Hidden
    } else {
        match pause_pages::overlay_state(letterbox) {
            OverlayState::Hidden => OverlayState::Hidden,
            _ if game_core::menus::pause_page_covered() => OverlayState::Hidden,
            state => state,
        }
    };
    apply_pause(inp, width, height, overlay, letterbox);
    size
}

fn apply_pause(inp: &mut Input, width: u32, height: u32, overlay: OverlayState, letterbox: bool) {
    let page = overlay.hosted_page();
    let visit = page.as_ref().filter(|p| p.interactive).map(|p| p.visit);
    let stalled = overlay == OverlayState::Stalled && visit.is_some();
    // Keep focus and accept in-flight answers for this visit during a stall.
    let page_presses = overlay.page_press(visit);
    if overlay != OverlayState::Visible && !stalled {
        FOOTER_CAPTIONS.take();
        return;
    }
    #[expect(clippy::cast_precision_loss, reason = "window dimensions are small")]
    let (w, h) = (width as f32, height as f32);
    let canvas = Canvas::current(w, h);
    if letterbox && !stalled {
        inp.pause_overlay.set_margins(canvas.bounds(), h);
    }
    inp.pause_overlay.previews = pause_pages::tab_previews().map(|preview| {
        preview.map(|preview| game_ui::pause_tab_preview::Spec {
            label: preview.label,
            text_edges: preview.text_edges.map(|x| canvas.x(x)),
            clip_edges: preview.clip_edges.map(|x| canvas.x(x)),
            fade_left: preview.fade_left,
            center: canvas.y(preview.center_y),
            size: canvas.vertical(preview.font_size),
            alpha: preview.alpha,
        })
    });
    let footer = page.as_ref().and_then(|page| pause_footer(page, canvas));
    if footer.is_none() {
        FOOTER_CAPTIONS.take();
    }
    if let Some(page) = page {
        let row_split = footer.as_ref().map(|footer| footer.band[1]);
        let (rect, viewport, paint) = pause_body_rects(canvas, page.slide, page.y, pause_pages::header_y(), row_split);
        inp.flags |= flag::HOSTED;
        // A fading page has no input visit yet, but live pointer filtering still applies.
        let playback = if page.interactive { page_presses.playback } else { host_sys::movie::playing() };
        let mut pause_nav = if playback || stalled || inp.focus_in != 0 {
            0
        } else {
            let pad = nav::CONFIRM | nav::BACK | nav::UP | nav::DOWN | nav::LEFT | nav::RIGHT;
            inp.nav & !(pad | nav::TAB_PREV | nav::TAB_NEXT | nav::REORDER)
        };
        if page_presses.reorder {
            pause_nav |= nav::REORDER;
        }
        for (button, action) in
            [(0, nav::CONFIRM), (1, nav::BACK), (12, nav::LEFT), (13, nav::UP), (14, nav::RIGHT), (15, nav::DOWN)]
        {
            if page_presses.buttons & (1 << host_sys::input::HID_BITS[button]) != 0 {
                pause_nav |= action;
            }
        }
        inp.host = Some(Host {
            rect,
            pause_nav: Some(pause_nav),
            pause_cancel: page_presses.cancel,
            pause_confirm: page_presses.confirm,
            pause_shortcuts: page_presses.shortcuts,
            pause_playback: playback,
            pause_display: if stalled { 0 } else { page.display },
            pause_stalled: stalled,
            pause_alpha: Some(page.opacity),
            pause_viewport: Some(viewport),
            pause_paint: Some(paint),
            density: canvas.widget_scale() / game_ui::core::screen_for(width, height).0,
            pause_footer: footer,
            ..Host::pause(page.owner, &page.id, page.interactive.then_some(page.visit))
        });
    }
}

/// Keep shortcut captions in step with the player's device and bindings without reshaping the row every present.
struct FooterCaptions {
    source: Arc<Vec<FooterAction>>,
    generation: u32,
    face: i32,
    switch2_pro: bool,
    captions: Arc<[Action]>,
}

thread_local! {
    static FOOTER_CAPTIONS: RefCell<Option<FooterCaptions>> = const { RefCell::new(None) };
}

fn guide_font() -> Option<game_ui::parley::FontData> {
    static FONT: OnceLock<game_ui::parley::FontData> = OnceLock::new();
    if let Some(font) = FONT.get() {
        return Some(font.clone());
    }
    let bytes = game_core::prompts::guide_font()?;
    let font = game_ui::parley::FontData::new(game_ui::parley::fontique::Blob::from(bytes), 0);
    Some(FONT.get_or_init(|| font).clone())
}

/// The game's icons of the controls for the UI's `gameIcon` prompts: its icon font, each pad input's and the D-pad's
/// icons on `face` and each key's, made again when the face changes. None until the game has drawn from its font.
fn prompt_icons(face: i32) -> Option<Arc<PromptIcons>> {
    use game_core::prompts::{KEYBOARD, PAD_ART_N, dpad_icon, font_at, guide_icon};
    thread_local! {
        static ICONS: RefCell<Option<(i32, Arc<PromptIcons>)>> = const { RefCell::new(None) };
    }
    ICONS.with_borrow_mut(|kept| {
        if let Some((at, icons)) = kept.as_ref()
            && *at == face
        {
            return Some(Arc::clone(icons));
        }
        // (its place is found as the game first draws one of its glyphs: none of guide_font's locks until then)
        if font_at() == 0 {
            return None;
        }
        let icons = Arc::new(PromptIcons {
            font: guide_font()?,
            // (the keyboard's face has no pad: its codes there are keys')
            pad: (0..PAD_ART_N).map(|input| guide_icon(face, input).filter(|_| face != KEYBOARD)).collect(),
            dpad: [1, 2].map(|way| dpad_icon(face, way)),
            keys: (0..256).map(|vk| guide_icon(KEYBOARD, vk)).collect(),
        });
        *kept = Some((face, Arc::clone(&icons)));
        Some(icons)
    })
}

fn footer_caption(action: &FooterAction, face: i32, switch2_pro: bool) -> Option<Action> {
    if !action.visible {
        return None;
    }
    let hint = action.button.and_then(|button| {
        let control = i32::try_from(host_sys::input::HID_BITS[usize::from(button)]).ok()?;
        let (input, name) = if face == game_core::prompts::KEYBOARD {
            // The native mouse menus reserve the three primary clicks. Side buttons still reach
            // the game (host/nn_hid.c, mouse_buttons_arm_screen).
            let vk = (0..2).map(|slot| bindings::binding(Set::Key, control, slot)).find(|&vk| {
                vk > 0
                    && (!game_core::menus::MOUSE_MENUS
                        || !key_names::MOUSE[..3].iter().any(|&(_, code)| i32::from(code) == vk))
            })?;
            (vk, bindings::key_name(vk).unwrap_or_else(|| format!("Key {vk}")))
        } else {
            let code = (0..2).map(|slot| bindings::binding(Set::Pad, control, slot)).find(|&code| code >= 0)?;
            let name = bindings::pad_name(code, face, switch2_pro);
            if name == "None" {
                return None;
            }
            (code, name.to_owned())
        };
        // (the paddles' icons say R4, L4: a Switch 2 Pro Controller's GR and GL by name)
        let named = switch2_pro && input >= bindings::PADDLE;
        Some(Hint { glyph: game_core::prompts::guide_icon(face, input).filter(|_| !named), name })
    });
    Some(Action { id: action.input_key, label: action.label.clone(), enabled: action.enabled, hint })
}

const BODY_TOP: f32 = 0.10;

fn pause_footer(page: &HostedPage, canvas: Canvas) -> Option<Spec> {
    if !pause_pages::footer_available() {
        return None;
    }
    let chrome = pause_pages::footer_chrome()?;
    let x = |v| canvas.x(v);
    let horizontal = |v| x(v) - x(0.0);
    let scale = canvas.vertical(1.0);
    let center = canvas.y(chrome.center_y);
    let half = chrome.row_height * scale * 0.5;
    let back = chrome.back.map(x);
    let actions = FOOTER_CAPTIONS.with_borrow_mut(|cache| {
        let face = host::prompts_face();
        let generation = bindings::generation();
        let switch2_pro =
            face != game_core::prompts::KEYBOARD && !page.footer.is_empty() && bindings::switch2_pro_used();
        if let Some(state) = cache
            && Arc::ptr_eq(&state.source, &page.footer)
            && state.generation == generation
            && state.face == face
            && state.switch2_pro == switch2_pro
        {
            return Arc::clone(&state.captions);
        }
        let captions = page.footer.iter().filter_map(|action| footer_caption(action, face, switch2_pro)).collect();
        *cache = Some(FooterCaptions {
            source: Arc::clone(&page.footer),
            generation,
            face,
            switch2_pro,
            captions: Arc::clone(&captions),
        });
        captions
    });
    // The native guide's cream comes from its material, after the textbox color.
    let [cream_r, cream_g, cream_b, _] = game_ui::style::rgba8(255, 253, 227, 255);
    let text = |style: pause_pages::GuideText| {
        let [r, g, b, a] = style.color;
        GuideText {
            size: style.size * scale,
            baseline: style.baseline * scale,
            color: [r * cream_r * a, g * cream_g * a, b * cream_b * a, a],
        }
    };
    let [screen_left, top, screen_right, bottom] = canvas.bounds();
    let inset = (screen_right - screen_left) * 0.035;
    Some(Spec {
        page: page.visit,
        band: [screen_left + inset, center - half, back[1].min(screen_right), center + half],
        back,
        background: chrome.background.map(|edges| edges.map(x)),
        pointer_back: !game_core::menus::MOUSE_MENUS,
        entry_gap: horizontal(chrome.entry_gap),
        top_limit: top + (bottom - top) * BODY_TOP,
        actions,
        style: GuideStyle { label: text(chrome.label), icon: text(chrome.icon), gap: horizontal(chrome.gap) },
        icon_font: guide_font(),
        alpha: page.opacity,
        interactive: page.interactive,
    })
}

/// Keep the center pane inside the fitted menu canvas and bring it to the bottom footer row's top edge; and where a page
/// mounted `underFrame` paints: the menu canvas from the header's top (as it drops in) to its foot.
fn pause_body_rects(
    canvas: Canvas,
    slide: f32,
    rise: f32,
    header_y: Option<f32>,
    row_split: Option<f32>,
) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let [left, canvas_top, right, canvas_bottom] = canvas.bounds();
    let height = canvas_bottom - canvas_top;
    let top = canvas_top + height * BODY_TOP;
    let default_bottom = canvas_top + height * 0.9375;
    let x = canvas.slide(slide);
    let y = canvas.vertical(rise);
    // The native row already follows the open and close animation. Measure the body's height before applying its rise.
    let bottom = row_split.map_or(default_bottom, |split| (split + y).clamp(default_bottom, canvas_bottom));
    // Measure the parchment's travel from the fitted menu top so the letterbox inset isn't counted twice.
    let drop = header_y.map_or(0.0, |y| (canvas.y(y) - canvas_top).max(0.0));
    let header_bottom = (top + drop).min(bottom);
    let paint = [left, (canvas_top + drop).min(bottom), right, canvas_bottom];
    ([left + x, top - y, right + x, bottom - y], [left, header_bottom, right, bottom], paint)
}

#[allow(clippy::cast_precision_loss, reason = "a window's size")]
pub(crate) fn apply(inp: &mut Input, p: &Present, width: u32, height: u32, menu_size: i32) -> (f32, f32, f32) {
    if p.menu_open {
        inp.flags |= flag::MENU_OPEN;
    }
    if p.hosting {
        inp.flags |= flag::HOSTED;
    }
    if let Some(key) = p.swallow {
        inp.keys.retain(|&k| k != key);
    }
    inp.nav |= p.nav;
    // (two opposite moves in one present cancel, as pressed one after the other they would)
    for pair in [nav::TAB_PREV | nav::TAB_NEXT, nav::UP | nav::DOWN, nav::LEFT | nav::RIGHT] {
        if inp.nav & pair == pair {
            inp.nav &= !pair;
        }
    }
    // (a right click with no page to hear it was the menu's Back)
    if p.menu_open && !p.hosting && inp.flags & flag::POINTER_IN == 0 {
        inp.pressed = 0;
    }
    let (w, h) = (width as f32, height as f32);
    let (unit, safe, share) = menu::unit(h, menu_size);
    let Some(page) = p.host.as_ref() else {
        inp.host = None;
        return (0.0, 0.0, 1.0);
    };
    let debug = page.surface == 2;
    inp.host = Some(Host {
        // (a debug page in play: in the middle of the picture)
        rect: if debug { [w * 0.15, h * 0.1, w * 0.85, h * 0.9] } else { [0.0; 4] },
        mod_id: page.mod_id.clone(),
        surface: page.surface,
        fallback: (!debug && crate::menu_fallback::MENU_MODS.contains(&page.mod_id.as_str()))
            .then(|| crate::menu_fallback::ID.to_owned()),
        // (the menu's frame's "The menu is starting.": only in a tick that hosts no page)
        unhosted: (!debug).then(|| crate::screens::menu_frame::LINE_ID.to_owned()),
        density: 1.0,
        ..Host::default()
    });
    if debug { (0.0, 0.0, 1.0) } else { (unit, safe, share) }
}

/// The UI's answer to the present: the menu's own Back and close, the mouse let go or taken back.
pub(crate) fn presented(hosted: bool, o: &Output) {
    let back = o.flags & (out::BACK | out::CLOSE) != 0;
    let focus = o.focus.as_deref().unwrap_or("");
    if let Some((free, esc_opened)) = menu::with(|m| m.presented(hosted, o.flags, back, focus))
        && host::menu_mouse(free, esc_opened)
    {
        menu::with(|m| m.mouse_told(free));
    }
}

/// What is up, for the control bridge's status: a JSON object into `out` (`cap` bytes; `{}` when it does not fit), its
/// length. Any thread.
///
/// # Safety
///
/// `out` null or writable for `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_menu_control_state(out: *mut c_char, cap: c_int) -> c_int {
    let Ok(cap) = usize::try_from(cap) else { return 0 };
    if out.is_null() || cap == 0 {
        return 0;
    }
    let mut json = menu::with(|m| m.control_state());
    if json.len() >= cap {
        json = if cap > 2 { "{}".to_owned() } else { String::new() };
    }
    // SAFETY: the caller's: cap bytes, and json.len() < cap.
    unsafe {
        core::ptr::copy_nonoverlapping(json.as_ptr(), out.cast::<u8>(), json.len());
        *out.add(json.len()) = 0;
    }
    c_int::try_from(json.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    static PAUSE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn a_stock_or_closed_menu_releases_the_previous_footer() {
        let _alone = PAUSE.lock().unwrap();
        for shown in [OverlayState::Visible, OverlayState::Hidden] {
            let source = Arc::new(Vec::new());
            let old = Arc::downgrade(&source);
            FOOTER_CAPTIONS.replace(Some(FooterCaptions {
                source,
                generation: 1,
                face: 0,
                switch2_pro: false,
                captions: Arc::from([]),
            }));
            apply_pause(&mut Input::default(), 1280, 720, shown, false);
            assert!(old.upgrade().is_none());
        }
    }

    #[test]
    fn bound_pause_buttons_navigate_a_real_body_and_back_dismisses_its_dropdown_first() {
        use game_ui::core::{Core, Msg};
        use game_ui::events::Kind;
        use game_ui::shadow::{Grants, Shadow};
        use pause_pages::{PageId, PagePlacement, testing};

        let _alone = PAUSE.lock().unwrap();
        testing::reset();
        assert!(pause_pages::add_page(
            1,
            "local/test",
            "journal",
            "Journal",
            200.0,
            PagePlacement::After(PageId::System)
        ));
        testing::select(true, Some("local/test"), "journal").unwrap();
        let batch = serde_json::json!([
            ["style", 1, {"flexDirection": "column"}],
            ["style", 2, {"size": {"width": 300, "height": 60}}],
            ["create", 1, "Box", {"style": 1}],
            ["create", 2, "Choice", {"style": 2, "autoFocus": true, "options": ["One", "Two"], "value": 0, "onChange": true}],
            ["create", 3, "Pressable", {"style": 2, "onPress": true}],
            ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "journal"}]
        ]);
        let grants = Grants { pause: true, ..Grants::default() };
        let changes = Shadow::default().commit(&batch, grants, &|_| Ok(())).unwrap();
        let mut core = Core::new();
        core.apply(Msg::Batch { mod_serial: 7, id: Arc::from("local/test"), name: Arc::from("Test"), changes });
        let tick = |core: &mut Core, buttons| {
            let native = testing::filter_held(buttons);
            let mut input = Input::default();
            apply_pause(&mut input, 1280, 720, OverlayState::Visible, false);
            let _ = core.tick(&input, 1280, 720);
            let output = core.output();
            pause_pages::set_covered_actions(&output.pause_covered_actions);
            if let Some((visit, game_ui::input::PauseNavigation::ControllerBack)) = output.pause_navigation {
                pause_pages::controller_back(visit);
            }
            (native, output.flags & out::DROPDOWN != 0)
        };
        let bit = |i: usize| 1u64 << host_sys::input::HID_BITS[i];
        let (confirm, back, up, down) = (bit(0), bit(1), bit(13), bit(15));
        tick(&mut core, 0);
        assert_eq!(core.focused().1, Some((7, 2)));
        assert_eq!(tick(&mut core, down), (0, false));
        assert_eq!(core.focused().1, Some((7, 3)));
        tick(&mut core, 0);
        assert_eq!(tick(&mut core, confirm), (0, false));
        assert!(core.take_events().iter().any(|e| e.kind == Kind::Press && e.node == 3));
        tick(&mut core, 0);
        tick(&mut core, up);
        assert_eq!(core.focused().1, Some((7, 2)));
        tick(&mut core, 0);
        assert_eq!(tick(&mut core, confirm), (0, true));
        tick(&mut core, 0);
        assert_eq!(tick(&mut core, down), (0, true));
        tick(&mut core, 0);
        assert_eq!(tick(&mut core, back), (0, false), "cancel the open choice");
        assert!(core.take_events().iter().all(|e| e.kind != Kind::Change));
        assert_eq!(tick(&mut core, back), (0, false), "holding Back cannot also close the menu");
        tick(&mut core, 0);
        assert_eq!(tick(&mut core, back), (0, false), "the UI resolves Back in order");
        assert_eq!(tick(&mut core, 0), (back, false), "the next read returns an unclaimed Back to the game");
        // A present during a draw stall must neither take nor clear this input.
        host_sys::fake::advance(80_000_000);
        assert_eq!(testing::filter_held(down), 0);
        let visit = pause_pages::hosted_page().unwrap().visit;
        let mut stalled = Input::default();
        apply_pause(&mut stalled, 1280, 720, OverlayState::Stalled, false);
        let host = stalled.host.as_ref().unwrap();
        assert_eq!(host.pause_input_page, Some(visit));
        assert_eq!(host.pause_display, 0);
        assert_eq!(host.pause_nav, Some(0));
        let _ = core.tick(&stalled, 1280, 720);
        assert_eq!(core.focused().1, Some((7, 2)));
        assert_eq!(tick(&mut core, down), (0, false));
        assert_eq!(core.focused().1, Some((7, 3)));
        tick(&mut core, 0);
        assert_eq!(testing::filter_held(up), 0);
        apply_pause(&mut Input::default(), 1280, 720, OverlayState::Hidden, false);
        assert_eq!(OverlayState::Visible.page_press(Some(visit)).buttons, 0);
        let mut resumed = Input::default();
        apply_pause(&mut resumed, 1280, 720, OverlayState::Visible, false);
        assert_ne!(resumed.host.unwrap().pause_input_page, Some(visit));
        host_sys::fake::set_movie(host_sys::fake::MovieState { active: true, playing: true, ..Default::default() });
        assert_eq!(testing::filter_held(confirm), 0);
        let mut replay = Input { nav: nav::BACK, ..Input::default() };
        apply_pause(&mut replay, 1280, 720, OverlayState::Visible, false);
        let page = replay.host.unwrap();
        assert!(page.pause_playback);
        assert_eq!(page.pause_nav, Some(nav::CONFIRM), "the tape's Confirm alone reaches the body");
        host_sys::fake::set_movie(host_sys::fake::MovieState::default());
        testing::reset();
    }

    #[test]
    fn pause_stick_and_reorder_go_through_the_games_input_bridge() {
        use game_ui::core::{Core, Msg};
        use game_ui::events::Kind;
        use game_ui::shadow::{Grants, Shadow};
        use pause_pages::{PageId, PagePlacement, testing};

        let _alone = PAUSE.lock().unwrap();
        testing::reset();
        let down = 1 << host_sys::input::HID_BITS[15];
        let y = 1 << host_sys::input::HID_BITS[3];
        assert!(pause_pages::add_page(1, "local/test", "list", "List", 100.0, PagePlacement::After(PageId::System)));
        testing::select(true, None, "items").unwrap();
        assert_eq!(testing::filter_controls(0, down, false), (0, false), "stock retains the stick");
        testing::filter_held(0);
        testing::select(true, Some("local/test"), "list").unwrap();
        let batch = serde_json::json!([
            ["style", 1, {"flexDirection": "column", "size": {"width": 260}}],
            ["style", 2, {"size": {"width": 200, "height": 40}}],
            ["create", 1, "Box", null], ["create", 2, "Box", {"style": 1, "onReorder": true, "onGrab": true}],
            ["create", 3, "Pressable", {"style": 2, "autoFocus": true}],
            ["create", 4, "Pressable", {"style": 2}],
            ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0],
            ["mount", 1, "pause", {"id": "list"}]
        ]);
        let grants = Grants { pause: true, ..Grants::default() };
        let changes = Shadow::default().commit(&batch, grants, &|_| Ok(())).unwrap();
        let mut core = Core::new();
        core.apply(Msg::Batch { mod_serial: 7, id: Arc::from("local/test"), name: Arc::from("Test"), changes });
        let mut tick = |buttons, stick, chord| {
            let (native, consumed) = testing::filter_controls(buttons, stick, chord);
            assert_eq!(native, 0);
            if stick != 0 {
                assert!(consumed);
            }
            let mut input = Input::default();
            apply_pause(&mut input, 1280, 720, OverlayState::Visible, false);
            let nav = input.host.as_ref().unwrap().pause_nav;
            let _ = core.tick(&input, 1280, 720);
            let grabbed = core.take_events().iter().any(|e| e.kind == Kind::Grab);
            (nav, core.focused().1, grabbed, core.output().pause_actions)
        };
        assert_eq!(tick(0, 0, false).1, Some((7, 3)));
        assert_eq!(tick(0, down, false).1, Some((7, 4)));
        assert_eq!(tick(0, down, false).0, Some(0), "held direction is one edge");
        assert!(tick(y, 0, false).2, "unbound Y grabs the focused row");
        tick(0, 0, false);
        assert!(tick(y, 0, false).2, "Y drops the row");
        tick(0, 0, false);
        pause_pages::add_footer_action(1, 17, Some(3), "Details").unwrap();
        let (_, _, grabbed, actions) = tick(y, 0, false);
        assert!(!grabbed);
        assert_eq!(actions.len(), 1, "a bound Y belongs to the footer");
        tick(0, 0, false);
        assert!(tick(0, 0, true).2, "Ctrl+Space can still grab the row");
        assert!(!tick(0, 0, true).2, "holding the chord must not drop it");
        testing::reset();
    }

    #[test]
    fn pause_footer_skips_pointer_clicks_but_keeps_keyboard_and_side_buttons() {
        host_sys::fake::reset();
        let action =
            FooterAction { id: 8, input_key: 10, label: "Read".into(), button: Some(3), enabled: true, visible: true };
        let hint = || footer_caption(&action, game_core::prompts::KEYBOARD, false).unwrap().hint.map(|h| h.name);
        let bind = |slot, key| assert_eq!(bindings::bind(Set::Key, 3, slot, key, false), bindings::Bound::Done);
        for (_, code) in &key_names::MOUSE[..3] {
            bind(0, Some(i32::from(*code)));
            let primary = (!game_core::menus::MOUSE_MENUS).then(|| bindings::key_name(i32::from(*code)).unwrap());
            assert_eq!(hint(), primary);
            bind(1, Some(i32::from(b'G')));
            assert_eq!(hint().as_deref(), primary.as_deref().or(Some("G")));
            bind(1, None);
        }
        for (_, code) in &key_names::MOUSE[3..] {
            let vk = i32::from(*code);
            bind(0, Some(vk));
            assert_eq!(hint(), bindings::key_name(vk));
        }
        assert_eq!(bindings::bind(Set::Pad, 3, 0, Some(17), false), bindings::Bound::Done);
        for (pro, expected) in [(true, "GR"), (false, "R4")] {
            let hint = footer_caption(&action, 0, pro).unwrap().hint.unwrap();
            assert_eq!((hint.name.as_str(), hint.glyph.is_some()), (expected, !pro));
        }
        host_sys::fake::reset();
    }

    #[test]
    fn showing_a_footer_action_restores_its_original_position() {
        let mut actions = [1, 2, 3].map(|id| FooterAction {
            id: id + 10,
            input_key: id,
            label: format!("Action {id}"),
            button: None,
            enabled: id != 3,
            visible: id != 2,
        });
        let captions = |actions: &[FooterAction]| {
            actions.iter().filter_map(|a| footer_caption(a, 0, false)).map(|a| (a.id, a.enabled)).collect::<Vec<_>>()
        };
        assert_eq!(captions(&actions), [(1, true), (3, false)]);
        actions[1].visible = true;
        actions[2].enabled = true;
        assert_eq!(captions(&actions), [(1, true), (2, true), (3, true)]);
    }

    #[test]
    fn the_pause_template_leaves_room_for_native_chrome_when_the_picture_is_letterboxed() {
        let (full, _, _) = pause_body_rects(Canvas::current(1200.0, 675.0), 0.0, 0.0, None, None);
        let (tall, viewport, paint) = pause_body_rects(Canvas::current(1200.0, 900.0), 0.0, 0.0, Some(1080.0), None);
        assert_eq!([full[0], full[2]], [0.0, 1200.0]);
        assert_eq!([tall[0], tall[2]], [0.0, 1200.0]);
        for i in [1, 3] {
            assert!((tall[i] - full[i] - 112.0).abs() < 0.001);
        }
        assert_eq!(viewport, [0.0, tall[1], 1200.0, tall[3]]);
        // (an underFrame page paints from the header's top, which drops with it, to the letterboxed canvas's foot)
        assert_eq!(paint, [0.0, viewport[1] - 675.0 * 0.10, 1200.0, Canvas::current(1200.0, 900.0).bounds()[3]]);
        let (_, wide, _) = pause_body_rects(Canvas::current(1600.0, 675.0), 0.5, 0.0, None, None);
        assert_eq!(wide, [200.0, full[1], 1400.0, full[3]]);
        let tabs_bottom = 112.5 + 675.0 * 180.0 / 2160.0;
        let footer_top = 112.5 + 675.0 * 0.94;
        assert!(tall[1] > tabs_bottom);
        assert!(tall[3] < footer_top);
        let (moving, protected, _) =
            pause_body_rects(Canvas::current(1200.0, 675.0), 0.0, 0.0, Some(1080.0 - 128.0), None);
        assert_eq!(moving, full);
        assert_eq!(protected[1], full[1] + 40.0);
    }

    #[test]
    fn the_center_pane_reaches_the_footer_row_split_and_moves_with_it() {
        let canvas = Canvas::current(1280.0, 720.0);
        let split = 679.0;
        let (rest, viewport, paint) = pause_body_rects(canvas, 0.0, 0.0, None, Some(split));
        assert_eq!([paint[1], paint[3]], [0.0, 720.0], "under the frame: past the footer row's split");
        assert_eq!(rest[3], split);
        assert_eq!(viewport[3], split);

        let rise = 30.0;
        let shift = canvas.vertical(rise);
        let (moving, _, _) = pause_body_rects(canvas, 0.0, rise, None, Some(split - shift));
        assert_eq!(moving[3], split - shift);
        assert_eq!(moving[3] - moving[1], rest[3] - rest[1]);
    }
}
