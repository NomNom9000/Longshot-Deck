use serde_json::{Value, json};

use super::*;
use crate::input::Popout;
use crate::input::nav as navb;
use crate::shadow::{Grants, Shadow};

const ALL: Grants = Grants { hud: true, window: true, settings: true, world: true, pause: true };

struct Ui {
    core: Core,
    shadow: Shadow,
}

impl Ui {
    fn new() -> Self {
        Self { core: Core::new(), shadow: Shadow::default() }
    }

    fn commit(&mut self, b: Value) {
        let changes = self.shadow.commit(&b, ALL, &|_| Ok(())).expect("a batch the main thread keeps");
        self.core.apply(Msg::Batch { mod_serial: 1, id: Arc::from("test"), name: Arc::from("Test"), changes });
    }

    fn tick(&mut self, i: &Input) -> Option<Frame> {
        self.core.tick(i, 1920, 1080)
    }
}

#[test]
fn an_idle_tree_makes_no_frame_and_paints_nothing() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"padding": 8, "background": "$surface", "borderRadius": 6}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Text", null], ["insert", 1, 2, 0], ["text", 2, "Hello"],
        ["mount", 1, "hud", {"region": "top-left"}]]));
    let idle = Input::default();
    let f = u.tick(&idle).expect("the first frame");
    assert!(!f.list.quads.is_empty(), "a box and glyphs");
    let painted = u.core.work.paints;
    for _ in 0..100 {
        assert!(u.tick(&idle).is_none());
    }
    assert_eq!(u.core.work.paints, painted, "nothing painted again");
    assert_eq!(u.core.work.idle, 100);
    u.commit(json!([["text", 2, "Hello again"]]));
    assert!(u.tick(&idle).is_some());
    assert_eq!(u.core.work.paints, painted + 1, "the one root painted again");
}

#[test]
fn another_menu_language_lays_every_text_out_again_in_its_fonts_once() {
    // (#3152: the texts' locale says which font draws a Han letter first; Japanese keeps English's text sizes, so no
    //  retheme hides a missing relayout)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Text", null], ["text", 1, "設定"], ["mount", 1, "hud", null]]));
    let idle = Input::default();
    u.tick(&idle).expect("the first frame");
    assert!(!u.core.texts.is_empty(), "the text laid out");
    let painted = u.core.work.paints;
    u.core.apply(Msg::Language("ja".into()));
    assert!(u.core.texts.is_empty(), "the texts laid out in the other language are dropped");
    assert!(u.core.mods[&1].all_dirty, "the mod's roots are laid out again");
    assert!(!u.core.fonts.set_language("ja"), "the fonts are in Japanese");
    assert!(u.tick(&idle).is_some());
    assert_eq!(u.core.work.paints, painted + 1, "painted again in Japanese");
    u.core.apply(Msg::Language("ja".into()));
    assert!(u.tick(&idle).is_none(), "the same language again changes nothing");
}

#[test]
fn a_box_is_laid_out_by_its_style() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 100}, "padding": 10}],
        ["style", 2, {"flexGrow": 1}], ["create", 1, "Box", {"style": 1}], ["create", 2, "Box", {"style": 2}],
        ["insert", 1, 2, 0], ["mount", 1, "hud", null]]));
    u.tick(&Input::default());
    let r = u.core.layout_of(1, 1).unwrap();
    assert_eq!((r[2], r[3]), (300.0, 100.0));
    let c = u.core.layout_of(1, 2).unwrap();
    assert_eq!((c[0] - r[0], c[1] - r[1]), (10.0, 10.0));
    assert_eq!(c[2], 280.0);
}

#[test]
fn rtl_mirrors_a_row_and_its_inline_padding() {
    let mut u = Ui::new();
    u.commit(
        json!([["style", 1, {"size": {"width": 400}, "flexDirection": "row", "padding": {"right": 20}, "direction": "rtl"}],
        ["style", 2, {"size": {"width": 50, "height": 10}}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Box", {"style": 2}], ["create", 3, "Box", {"style": 2}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "hud", null]]),
    );
    u.tick(&Input::default());
    let root = u.core.layout_of(1, 1).unwrap();
    let first = u.core.layout_of(1, 2).unwrap();
    let second = u.core.layout_of(1, 3).unwrap();
    assert_eq!(first[0] - root[0], 400.0 - 20.0 - 50.0, "the first child at the right, inside the right padding");
    assert!(second[0] < first[0]);
}

fn window(u: &mut Ui) {
    u.commit(json!([["create", 1, "Window", {"title": "W", "onClose": true, "popOut": true}],
        ["create", 2, "Pressable", {"onPress": true, "onFocus": true}], ["create", 3, "Pressable", {"onPress": true}],
        ["style", 91, {"size": {"width": 540, "height": 60}}], ["create", 4, "Slider", {"style": 91, "min": 0, "max": 10, "step": 1, "value": 5, "onChange": true}],
        ["style", 1, {"size": {"height": 60}}], ["set", 2, {"style": 1}], ["set", 3, {"style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}]]));
}

#[test]
fn a_window_mounted_with_the_focus_walks_by_the_controller() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))), "its first control");
    assert!(u.core.output().flags & out::FOCUS != 0);
    let evs = u.core.take_events();
    assert!(evs.iter().any(|e| e.node == 2 && e.kind == Ev::Focus));
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 3)));
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
    let e = u.core.take_events();
    assert!(e.iter().any(|e| e.node == 4 && e.payload == Payload::Number(6.0)), "{e:?}");
    u.tick(&Input { nav: navb::BACK, ..Input::default() });
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close));
    assert_eq!(u.core.focused().0, None, "the game has the input back");
}

/// A row of two Choices with `focusEnter` is one stop: Up and Down pass it by its first, Left and Right do nothing until
/// Confirm enters it. The directions go between the two then, changing neither and never out of the row, Confirm opens the
/// one's list, and Back leaves the row, not the window.
#[test]
fn a_focus_enter_row_is_one_stop_that_confirm_enters_and_back_leaves() {
    let mut u = Ui::new();
    let mut ops = vec![
        json!(["create", 1, "Window", {"title": "W"}]),
        json!(["style", 1, {"flexDirection": "row", "gap": 8}]),
        json!(["style", 2, {"size": {"width": 120, "height": 40}}]),
    ];
    for id in [3, 6] {
        ops.push(json!(["create", id, "Box", {"style": 1, "focusRow": true, "focusEnter": true}]));
        for c in [id + 1, id + 2] {
            ops.push(
                json!(["create", c, "Choice", {"style": 2, "options": ["None", "L"], "value": 0, "onChange": true}]),
            );
            ops.push(json!(["insert", id, c, 0]));
        }
        ops.push(json!(["insert", 1, id, 0]));
    }
    ops.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(json!(ops));
    u.tick(&Input::default());
    let mut go = |nav: u32| {
        u.tick(&Input { nav, ..Input::default() });
        let changed = u.core.take_events().iter().any(|e| e.kind == Ev::Change);
        assert!(!changed, "no value changed");
        (u.core.focused().1.map(|k| k.1), u.core.widgets.popup.is_some())
    };
    assert_eq!(go(navb::DOWN), (Some(7), false), "Down: the next row's first");
    assert_eq!(go(navb::UP), (Some(4), false), "Up: back to the first row's");
    assert_eq!(go(navb::RIGHT), (Some(4), false), "Right before Confirm: nothing");
    assert_eq!(go(navb::CONFIRM), (Some(4), false), "Confirm enters the row");
    assert_eq!(go(navb::RIGHT), (Some(5), false));
    assert_eq!(go(navb::RIGHT), (Some(5), false), "its last");
    assert_eq!(go(navb::CONFIRM), (Some(5), true), "Confirm again: the second's list");
    assert_eq!(go(navb::BACK), (Some(5), false), "Back shuts the list");
    assert_eq!(go(navb::LEFT), (Some(4), false), "the row still entered");
    assert_eq!(go(navb::DOWN), (Some(5), false), "Down: the one after, as Right");
    assert_eq!(go(navb::DOWN), (Some(5), false), "and not out of the row");
    assert_eq!(go(navb::UP), (Some(4), false), "Up: the one before, as Left");
    assert_eq!(go(navb::UP), (Some(4), false));
    assert_eq!(go(navb::RIGHT), (Some(5), false));
    assert_eq!(go(navb::BACK), (Some(5), false), "Back leaves the row");
    assert_eq!(go(navb::DOWN), (Some(7), false), "then Down goes to the next one's first");
    assert_eq!(go(navb::RIGHT), (Some(7), false), "which is not entered");
    assert_eq!(go(navb::CONFIRM), (Some(7), false));
    assert_eq!(go(navb::BACK), (Some(7), false), "Back leaves the row, not the window");
    go(navb::BACK);
    assert_eq!(u.core.focused().0, None, "Back again: the window's");
}

/// A wrapped `focusEnter` row, its two buttons one over the other, is one stop all the same: Down from its first goes past
/// the row, not to its second and back, and Up from the button under it goes to its first.
#[test]
fn a_wrapped_focus_enter_row_is_passed_in_one_step() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"size": {"width": 200}, "flexDirection": "row", "flexWrap": "wrap"}],
        ["style", 2, {"size": {"width": 150, "height": 40}}],
        ["create", 2, "Box", {"style": 1, "focusRow": true, "focusEnter": true}],
        ["create", 3, "Pressable", {"style": 2, "onPress": true}], ["create", 4, "Pressable", {"style": 2, "onPress": true}],
        ["create", 5, "Pressable", {"style": 2, "onPress": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["insert", 1, 5, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let top = |u: &Ui, id: u32| u.core.hit((1, id)).unwrap().rect[1];
    assert!(top(&u, 4) > top(&u, 3), "the row wraps");
    let mut go = |nav: u32| {
        u.tick(&Input { nav, ..Input::default() });
        u.core.focused().1.map(|k| k.1)
    };
    assert_eq!(go(0), Some(3));
    assert_eq!(go(navb::DOWN), Some(5), "Down: past the row");
    assert_eq!(go(navb::UP), Some(3), "Up: the row, at its first");
    go(navb::CONFIRM);
    assert_eq!(go(navb::DOWN), Some(4), "entered, Down: its second");
    assert_eq!(go(navb::DOWN), Some(4), "and not out of it");
    go(navb::BACK);
    assert_eq!(go(navb::DOWN), Some(5), "left at its second, Down: past the row");
}

/// Back in a window closes that window, whatever row is entered in another one.
#[test]
fn a_row_entered_in_one_window_takes_no_back_from_another() {
    let mut u = Ui::new();
    u.commit(json!([["style", 2, {"size": {"width": 150, "height": 40}}],
        ["create", 10, "Window", {"title": "Other", "x": 900, "y": 100, "width": 300, "onClose": true}],
        ["create", 11, "Pressable", {"style": 2, "onPress": true}], ["insert", 10, 11, 0], ["mount", 10, "window", null],
        ["create", 1, "Window", {"title": "W", "x": 100, "y": 100, "width": 600, "onClose": true}],
        ["create", 2, "Box", {"focusRow": true, "focusEnter": true}],
        ["create", 3, "Pressable", {"style": 2, "onPress": true}], ["create", 4, "Pressable", {"style": 2, "onPress": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    let other = u.core.window_frame((1, 10)).unwrap();
    let title = [other[0] + 60.0, other[1] + 10.0];
    let at = Input { pointer: title, flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at.clone() });
    u.tick(&Input { released: button::LEFT, ..at });
    assert_eq!(u.core.focused().0, Some((1, 10)), "the other window has the input");
    u.core.take_events();
    u.tick(&Input { nav: navb::BACK, ..Input::default() });
    let closed: Vec<u32> = u.core.take_events().iter().filter(|e| e.kind == Ev::Close).map(|e| e.node).collect();
    assert_eq!(closed, [10], "the first Back closes it");
}

/// In an entered row a control that the directions alone work keeps them: Left and Right step a Slider, Up and Down walk
/// a List's items. The other two directions go between the controls, and Down past a List's last item too.
#[test]
fn an_entered_rows_slider_and_list_keep_the_directions_that_change_them() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 900}],
        ["style", 1, {"flexDirection": "row", "gap": 8}], ["style", 2, {"size": {"width": 200, "height": 80}}],
        ["create", 2, "Box", {"style": 1, "focusRow": true, "focusEnter": true}],
        ["create", 3, "Slider", {"style": 2, "min": 0, "max": 10, "step": 1, "value": 5, "onChange": true}],
        ["create", 4, "List", {"style": 2, "count": 2, "itemSize": 40, "selected": 0, "onChange": true}],
        ["create", 5, "Pressable", {"style": 2, "onPress": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 2, 5, 0], ["insert", 1, 2, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let mut go = |nav: u32| {
        u.tick(&Input { nav, ..Input::default() });
        let changed = u.core.take_events().into_iter().find(|e| e.kind == Ev::Change).map(|e| e.payload);
        (u.core.focused().1.map(|k| k.1), changed)
    };
    assert_eq!(go(navb::RIGHT), (Some(3), None), "not entered: the Slider keeps its value");
    assert_eq!(go(navb::CONFIRM), (Some(3), None));
    assert_eq!(go(navb::RIGHT), (Some(3), Some(Payload::Number(6.0))), "Right steps the Slider");
    assert_eq!(go(navb::DOWN), (Some(4), None), "Down: the List");
    assert_eq!(go(navb::DOWN), (Some(4), Some(Payload::Number(1.0))), "Down: its second item");
    assert_eq!(go(navb::DOWN), (Some(5), None), "past its last: the button");
    assert_eq!(go(navb::LEFT), (Some(4), None), "Left: back to the List");
    assert_eq!(go(navb::LEFT), (Some(3), None), "Left: on to the Slider");
}

/// A `focusEnter` row whose first control is a List is passed in one step too, its item unchanged, until Confirm enters it.
#[test]
fn a_focus_enter_row_that_starts_with_a_list_is_passed_in_one_step() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 900}],
        ["style", 1, {"flexDirection": "row", "gap": 8}], ["style", 2, {"size": {"width": 200, "height": 80}}],
        ["create", 2, "Pressable", {"style": 2, "onPress": true}],
        ["create", 3, "Box", {"style": 1, "focusRow": true, "focusEnter": true}],
        ["create", 4, "List", {"style": 2, "count": 3, "itemSize": 40, "selected": 1, "onChange": true}],
        ["create", 5, "Pressable", {"style": 2, "onPress": true}], ["create", 6, "Pressable", {"style": 2, "onPress": true}],
        ["insert", 3, 4, 0], ["insert", 3, 5, 0], ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 6, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let mut go = |nav: u32| {
        u.tick(&Input { nav, ..Input::default() });
        let changed = u.core.take_events().into_iter().find(|e| e.kind == Ev::Change).map(|e| e.payload);
        (u.core.focused().1.map(|k| k.1), changed)
    };
    assert_eq!(go(navb::DOWN), (Some(4), None), "the row, at its List");
    assert_eq!(go(navb::DOWN), (Some(6), None), "Down: past the row, the List's item kept");
    assert_eq!(go(navb::UP), (Some(4), None));
    assert_eq!(go(navb::UP), (Some(2), None), "Up: past the row, the List's item kept");
    go(navb::DOWN);
    go(navb::CONFIRM);
    assert_eq!(go(navb::DOWN), (Some(4), Some(Payload::Number(2.0))), "entered, Down: the List's next item");
}

/// Left and Right on an entered row's Tabs stay on them past either end, on a page whose banner has a menu too: the tab
/// bar's way to that menu is not the row's, which Back alone leaves.
#[test]
fn an_entered_rows_tabs_do_not_go_to_the_banners_menu() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 900}],
        ["style", 1, {"flexDirection": "row", "gap": 8}], ["style", 2, {"size": {"width": 300, "height": 80}}],
        ["create", 2, "Choice", {"options": ["Save", "Quit"], "value": -1, "banner": true, "name": "power", "onChange": true}],
        ["create", 3, "Box", {"style": 1, "focusRow": true, "focusEnter": true}],
        ["create", 4, "Pressable", {"style": 2, "onPress": true}],
        ["create", 5, "Tabs", {"style": 2, "titles": ["A", "B"], "selected": 1, "onChange": true}],
        ["insert", 3, 4, 0], ["insert", 3, 5, 0], ["insert", 1, 2, 0], ["insert", 1, 3, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.core.set_focus(Some((1, 4)));
    // (the tab asked for is set, as a page does)
    let mut go = |nav: u32| {
        u.tick(&Input { nav, ..Input::default() });
        let tab = u.core.take_events().into_iter().find(|e| e.node == 5 && e.kind == Ev::Change).map(|e| e.payload);
        if let Some(Payload::Number(n)) = tab {
            u.commit(json!([["set", 5, {"selected": u32::from(n > 0.0)}]]));
            u.tick(&Input::default());
        }
        (u.core.focused().1.map(|k| k.1), u.core.entered.is_some(), tab)
    };
    let to = |n: f64| Some(Payload::Number(n));
    assert_eq!(go(navb::CONFIRM), (Some(4), true, None), "the row entered");
    assert_eq!(go(navb::RIGHT), (Some(5), true, None), "its Tabs");
    assert_eq!(go(navb::RIGHT), (Some(5), true, to(0.0)), "Right on the last tab: round to the first");
    assert_eq!(go(navb::LEFT), (Some(5), true, to(1.0)), "Left on the first tab: round to the last");
    assert_eq!(go(navb::LEFT), (Some(5), true, to(0.0)));
    assert_eq!(go(navb::BACK), (Some(5), false, None), "Back leaves the row");
}

#[test]
fn a_click_presses_and_a_click_outside_gives_the_input_back() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    let r = u.core.hit((1, 3)).unwrap().rect;
    let p = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: p, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
    u.tick(&Input { pointer: [5.0, 5.0], pressed: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.focused().0, None);
}

/// A window's own padding (WINDOW_PAD) when its style gives none; a style's padding, 0 included, instead (a page
/// against its title bar and its edges: the Progress window's header).
#[test]
fn a_windows_padding_is_its_styles_zero_included() {
    for (style, pad) in [
        (json!({"size": {"height": 200}}), crate::layout::WINDOW_PAD),
        (json!({"size": {"height": 200}, "padding": 0}), 0.0),
    ] {
        let mut u = Ui::new();
        u.commit(json!([["style", 1, style], ["create", 1, "Window", {"style": 1}],
            ["style", 2, {"size": {"height": 50}}], ["create", 2, "Box", {"style": 2}],
            ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
        u.tick(&Input::default());
        let w = u.core.window_frame((1, 1)).unwrap();
        let b = u.core.layout_of(1, 2).unwrap();
        assert!((b[0] - w[0] - pad).abs() < 0.5 && (b[1] - w[1] - TITLE_BAR - pad).abs() < 0.5, "{pad}: {w:?} {b:?}");
    }
}

#[test]
fn a_lists_row_clicked_is_selected_and_pressed() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", null], ["style", 1, {"size": {"height": 200}}],
        ["create", 2, "List", {"count": 3, "itemSize": 40, "style": 1, "onPress": true, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.core.take_events();
    let r = u.core.hit((1, 2)).unwrap().rect;
    let p = [(r[0] + r[2]) * 0.5, r[1] + 60.0]; // (row 1: 40 to 80 px down; at 1080 lines a virtual px is one)
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: p, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    let e = u.core.take_events();
    assert!(e.iter().any(|e| e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Number(1.0)), "{e:?}");
    assert!(e.iter().any(|e| e.node == 2 && e.kind == Ev::Press && e.payload == Payload::Number(1.0)), "{e:?}");
}

#[test]
fn a_list_that_clicks_select_first_presses_only_its_selected_row() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", null], ["style", 1, {"size": {"height": 200}}],
        ["create", 2, "List", {"count": 3, "itemSize": 40, "style": 1, "selected": 0, "clickSelectsFirst": true,
            "onPress": true, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.core.take_events();
    let r = u.core.hit((1, 2)).unwrap().rect;
    let p = [(r[0] + r[2]) * 0.5, r[1] + 60.0]; // (row 1)
    let click = |u: &mut Ui, redraw: bool| {
        let down = Input {
            pointer: p,
            pressed: button::LEFT,
            buttons: button::LEFT,
            flags: flag::POINTER_IN,
            ..Input::default()
        };
        u.tick(&down);
        if redraw {
            // (the mod draws the row chosen before the button is let go)
            u.commit(json!([["set", 2, {"selected": 1}]]));
            u.tick(&Input { pointer: p, buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
        }
        u.tick(&Input { pointer: p, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
        u.core.take_events()
    };
    let e = click(&mut u, true);
    assert!(e.iter().any(|e| e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Number(1.0)), "{e:?}");
    assert!(!e.iter().any(|e| e.kind == Ev::Press), "a click on a row not selected only selects it: {e:?}");
    let e = click(&mut u, false);
    assert!(e.iter().any(|e| e.node == 2 && e.kind == Ev::Press && e.payload == Payload::Number(1.0)), "{e:?}");
    assert!(!e.iter().any(|e| e.kind == Ev::Change), "{e:?}");
    // (a click on the list's blank below its last row: no row chosen, none pressed)
    let blank = [p[0], r[1] + 160.0];
    u.tick(&Input {
        pointer: blank,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: blank, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    let e = u.core.take_events();
    assert!(!e.iter().any(|e| e.kind == Ev::Press || e.kind == Ev::Change), "the blank presses nothing: {e:?}");
    // (a click on row 2 whose release never came (the button let go away from the game), then a click on row 2, now
    //  selected: that one presses it)
    let row2 = [p[0], r[1] + 100.0];
    u.tick(&Input {
        pointer: row2,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input::default());
    u.core.take_events();
    u.tick(&Input {
        pointer: row2,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: row2, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    let e = u.core.take_events();
    assert!(e.iter().any(|e| e.node == 2 && e.kind == Ev::Press && e.payload == Payload::Number(2.0)), "{e:?}");
    // (a click down on row 2, selected, then the selection moved to row 0 (a D-pad move, the mod's redraw) before it is
    //  let go: it presses neither)
    u.tick(&Input {
        pointer: row2,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.commit(json!([["set", 2, {"selected": 0}]]));
    u.tick(&Input { pointer: row2, buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input { pointer: row2, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    let e = u.core.take_events();
    assert!(!e.iter().any(|e| e.kind == Ev::Press), "the selection moved while held: no press: {e:?}");
}

#[test]
fn a_virtualised_list_asks_for_the_items_that_show() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", null], ["style", 1, {"size": {"height": 400}}],
        ["create", 2, "List", {"count": 10000, "itemSize": 40, "style": 1, "onRange": true, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let e = u.core.take_events();
    assert!(e.iter().any(|e| e.node == 2 && e.payload == Payload::Range(0, 14)), "{e:?}");
    u.tick(&Input::default());
    // (the focus is on the list, the window's first control: Down walks its selection past its view, and far enough
    //  that the rows asked for, four to spare each side, no longer start at 0)
    for _ in 0..20 {
        u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    }
    // (its scroll eases to the row reached: there a moment later)
    u.tick(&Input { dt: 1.0, ..Input::default() });
    let e = u.core.take_events();
    assert!(e.iter().any(|e| e.kind == Ev::Change && e.payload == Payload::Number(0.0)), "the first Down: row 0 {e:?}");
    assert!(e.iter().any(|e| e.kind == Ev::Change && e.payload == Payload::Number(19.0)), "{e:?}");
    assert!(e.iter().any(|e| e.kind == Ev::Range && matches!(e.payload, Payload::Range(f, _) if f > 0)), "{e:?}");
}

/// A mod moving a List's `selected` past the row the player stepped to (a heading skipped) scrolls that row into view.
#[test]
fn a_list_scrolls_to_the_row_its_mod_moves_selected_to() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", null], ["style", 1, {"size": {"height": 400}}],
        ["create", 2, "List", {"count": 100, "itemSize": 40, "style": 1, "selected": 0, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    // (Down to a row at the viewport's bottom edge, the mod following the selection as Progress does)
    for row in 1..=12u32 {
        u.tick(&Input { nav: navb::DOWN, ..Input::default() });
        u.commit(json!([["set", 2, {"selected": row}]]));
        u.tick(&Input { dt: 1.0, ..Input::default() });
    }
    u.tick(&Input { dt: 1.0, ..Input::default() });
    // (Down onto row 13, then the mod moves it one row beyond the one stepped to, as past a heading)
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    u.commit(json!([["set", 2, {"selected": 14}]]));
    u.tick(&Input { dt: 1.0, ..Input::default() });
    u.tick(&Input { dt: 1.0, ..Input::default() });
    let (_, off) = u.core.scroll_of((1, 2));
    let view = 100.0 * 40.0 - u.core.scroll_most((1, 2));
    assert!(off + view >= 15.0 * 40.0 - 0.5, "row 14 in view: scroll {off}, view {view}");
    assert!(off <= 14.0 * 40.0, "and not scrolled past it: {off}");
}

/// A window with a Scroll or a List (node 2) 100 high in `style`, of `rows` rows 30 high (nodes 10 on, Pressables) and
/// `props` more, at rest.
fn bordered(kind: &str, style: &Value, rows: u32, props: &Value) -> Ui {
    let mut outer = json!({"size": {"width": 200, "height": 100}, "flexShrink": 0, "flexDirection": "column"});
    outer.as_object_mut().unwrap().extend(style.as_object().unwrap().clone());
    let mut own = if kind == "List" { json!({"count": rows, "itemSize": 30}) } else { json!({}) };
    own.as_object_mut().unwrap().extend(props.as_object().unwrap().clone());
    own["style"] = json!(1);
    let mut b = vec![
        json!(["style", 1, outer]),
        json!(["style", 2, {"size": {"height": 30}, "flexShrink": 0}]),
        json!(["create", 1, "Window", null]),
        json!(["create", 2, kind, own]),
        json!(["insert", 1, 2, 0]),
    ];
    for id in 10..10 + rows {
        b.push(json!(["create", id, if kind == "List" { "Box" } else { "Pressable" }, {"style": 2}]));
        b.push(json!(["insert", 2, id, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    let mut u = Ui::new();
    u.commit(Value::Array(b));
    at_rest(&mut u);
    u
}

fn at_rest(u: &mut Ui) {
    for _ in 0..4 {
        u.tick(&Input { dt: 1.0, ..Input::default() });
    }
}

/// How far row `n`'s top and bottom are inside [`bordered`]'s borders (`top` and `bottom` wide), as scrolled now.
fn room_round(u: &Ui, n: u32, top: f32, bottom: f32) -> [f32; 2] {
    let (all, row) = (u.core.layout_of(1, 2).unwrap(), u.core.layout_of(1, 10 + n).unwrap());
    let at = row[1] - u.core.scroll_of((1, 2)).0;
    [at - (all[1] + top), all[1] + all[3] - bottom - (at + row[3])]
}

/// A Scroll and a List with a border scroll until the end of what they hold is at the border's inner edge, and what
/// fits inside the border does not scroll.
#[test]
fn a_bordered_scroll_and_list_scroll_to_their_very_end() {
    for (border, top, bottom) in [
        (json!(0), 0.0, 0.0),
        (json!(1), 1.0, 1.0),
        (json!(8), 8.0, 8.0),
        (json!({"top": 6}), 6.0, 0.0),
        (json!({"bottom": 6}), 0.0, 6.0),
        (json!({"left": 6, "right": 6}), 0.0, 0.0),
    ] {
        for kind in ["Scroll", "List"] {
            let case = format!("{kind}, {border}");
            let u = bordered(kind, &json!({"border": border}), 5, &json!({"follow": "end"}));
            assert_eq!(u.core.scroll_most((1, 2)), 5.0 * 30.0 - (100.0 - top - bottom), "{case}");
            assert_eq!(room_round(&u, 4, top, bottom)[1], 0.0, "{case}: the last row's foot is at the border");
            // (three rows take 90: they fit until the border leaves them less)
            let most = (90.0 - (100.0 - top - bottom)).max(0.0);
            assert_eq!(
                bordered(kind, &json!({"border": border}), 3, &json!({})).core.scroll_most((1, 2)),
                most,
                "{case}"
            );
        }
        // (its padding scrolls with what it holds: all of it shows past the last row)
        let style = json!({"border": border, "padding": 12});
        let u = bordered("Scroll", &style, 5, &json!({"follow": "end"}));
        assert_eq!(room_round(&u, 4, top, bottom)[1], 12.0, "{border}: the padding under the last row");
        assert_eq!(bordered("Scroll", &style, 2, &json!({})).core.scroll_most((1, 2)), 0.0, "{border}: two rows fit");
    }
}

/// What exactly fits inside a border of a fraction of a pixel does not scroll by what rounding the layout adds, wherever
/// the box is.
#[test]
fn what_fits_inside_a_border_of_a_fraction_does_not_scroll() {
    for kind in ["Scroll", "List"] {
        for border in [0.4f32, 0.5, 1.3, 1.5, 2.6] {
            for over in [0.0f32, 0.2, 0.3, 0.5, 0.7] {
                let high = 90.0 + 2.0 * border;
                let style = json!({"border": border, "margin": {"top": over}, "size": {"width": 200, "height": high}});
                let most = bordered(kind, &style, 3, &json!({})).core.scroll_most((1, 2));
                assert_eq!(most, 0.0, "{kind}, a border of {border}, {over} down");
            }
        }
    }
}

/// A List with no height of its own is as tall as its rows and its border: all of each row shows.
#[test]
fn a_bordered_list_with_no_height_is_as_tall_as_its_rows_and_its_border() {
    for sizing in ["borderBox", "contentBox"] {
        for (count, high) in [(3, 90.0), (100, 480.0)] {
            let mut u = Ui::new();
            u.commit(json!([["style", 1, {"border": {"top": 2, "bottom": 5}, "boxSizing": sizing, "flexShrink": 0}],
                ["create", 1, "Window", null], ["create", 2, "List", {"count": count, "itemSize": 30, "style": 1}],
                ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
            u.tick(&Input::default());
            assert_eq!(u.core.layout_of(1, 2).map(|r| r[3]), Some(high + 7.0), "{sizing}, {count}");
            #[allow(clippy::cast_precision_loss)]
            let most = count as f32 * 30.0 - high;
            assert_eq!(u.core.scroll_most((1, 2)), most, "{sizing}, {count}");
        }
    }
    // (a border in percent is of its parent's width: 10 of 200)
    for sizing in ["borderBox", "contentBox"] {
        let mut u = Ui::new();
        u.commit(json!([["style", 1, {"border": {"top": "5%", "bottom": "5%"}, "boxSizing": sizing, "flexShrink": 0}],
            ["style", 2, {"size": {"width": 200}, "flexDirection": "column"}], ["create", 1, "Window", null],
            ["create", 3, "Box", {"style": 2}], ["insert", 1, 3, 0],
            ["create", 2, "List", {"count": 3, "itemSize": 30, "style": 1}], ["insert", 3, 2, 0],
            ["mount", 1, "window", {"focus": true}]]));
        for count in [3, 4] {
            u.commit(json!([["set", 2, {"count": count}]]));
            u.tick(&Input::default());
            #[allow(clippy::cast_precision_loss)]
            let high = count as f32 * 30.0 + 20.0;
            assert_eq!(u.core.layout_of(1, 2).map(|r| r[3]), Some(high), "{sizing}, {count} in percent");
            assert_eq!(u.core.layout_of(1, 3).map(|r| r[3]), Some(high), "{sizing}, {count}: the box round it");
            assert_eq!(u.core.scroll_most((1, 2)), 0.0, "{sizing}, {count} in percent");
        }
    }
}

/// A List that is another List's row keeps the row's height whatever its border, and scrolls to its own last row.
#[test]
fn a_bordered_list_in_a_lists_row_keeps_the_rows_height() {
    for (border, edges) in [(json!({"top": "5%", "bottom": "5%"}), 20.0), (json!({"top": 10, "bottom": 10}), 20.0)] {
        let mut u = Ui::new();
        u.commit(json!([["style", 1, {"border": border}], ["style", 2, {"size": {"width": 200, "height": 160}}],
            ["create", 1, "Window", null], ["create", 2, "List", {"count": 2, "itemSize": 60, "style": 2}],
            ["insert", 1, 2, 0], ["create", 3, "List", {"count": 3, "itemSize": 30, "style": 1}], ["insert", 2, 3, 0],
            ["create", 4, "Box", {}], ["insert", 2, 4, 0], ["mount", 1, "window", {"focus": true}]]));
        u.tick(&Input::default());
        let at = |id| u.core.layout_of(1, id).unwrap();
        assert_eq!(at(3)[3], 60.0, "{border}: as tall as the row");
        assert_eq!(at(3)[1] + at(3)[3], at(4)[1], "{border}: the next row under it");
        assert_eq!(u.core.scroll_most((1, 3)), 90.0 - (60.0 - edges), "{border}: to its last row");
    }
}

/// A bordered List's scroll bar, partly out of the view of the Scroll round it, is taken where it is painted: a click on
/// what shows of its thumb is no click on a row.
#[test]
fn a_scrollbar_cut_by_the_view_round_it_is_taken_where_it_is_painted() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 300, "height": 200}, "flexShrink": 0, "flexDirection": "column"}],
        ["style", 2, {"size": {"width": 200, "height": 100}, "border": 8, "flexShrink": 0}],
        ["style", 3, {"size": {"height": 400}, "flexShrink": 0}],
        ["create", 1, "Window", null], ["create", 3, "Scroll", {"style": 1}], ["insert", 1, 3, 0],
        ["create", 2, "List", {"count": 3, "itemSize": 30, "style": 2, "onChange": true}], ["insert", 3, 2, 0],
        ["create", 4, "Box", {"style": 3}], ["insert", 3, 4, 0], ["mount", 1, "window", {"focus": true}]
    ]));
    let at = |p: [f32; 2]| Input { pointer: p, flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&at([0.0; 2]));
    // (the outer view 30 down: the list's box is cut by 30, its thumb, from 16 down in it, by 14)
    u.core.ease_scroll((1, 3), 30.0);
    for _ in 0..4 {
        u.tick(&Input { dt: 1.0, ..at([0.0; 2]) });
    }
    u.core.take_events();
    let h = u.core.hit((1, 2)).unwrap();
    assert!((h.visible[1] - h.rect[1] - 30.0).abs() < 0.01, "cut by the view round it: {h:?}");
    let p = [h.rect[2] - 14.0, h.rect[1] + 33.0];
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at(p) });
    let e = u.core.take_events();
    assert!(!e.iter().any(|e| e.kind == Ev::Change), "no row chosen: {e:?}");
    assert!(matches!(u.core.widgets.drag, Some(Drag::Scroll((1, 2), ..))), "its thumb held");
}

/// A Scroll's `selected` child, a row a List's `selected` or the D-pad goes to, and a control in a bordered Scroll that
/// is itself in another Scroll are brought in to the border's inner edge, not under the border.
#[test]
fn a_row_brought_into_a_bordered_view_shows_whole() {
    let style = json!({"border": {"top": 8, "bottom": 10}});
    let inside = |u: &Ui, n: u32, at: usize, case: &str| {
        let room = room_round(u, n, 8.0, 10.0);
        assert!(room[at].abs() < 0.01, "{case}: {room:?} round row {n}");
    };
    for kind in ["Scroll", "List"] {
        let mut u = bordered(kind, &style, 6, &json!({"selected": 0}));
        // (down to it: its foot at the view's; back up: its top at the view's)
        for (row, at) in [(4, 1), (1, 0)] {
            u.commit(json!([["set", 2, {"selected": row}]]));
            at_rest(&mut u);
            inside(&u, row, at, kind);
        }
    }
    let mut u = bordered("List", &style, 6, &json!({"onChange": true}));
    for (key, row, at) in [(navb::DOWN, 5, 1), (navb::UP, 0, 0)] {
        for _ in 0..6 {
            u.tick(&Input { nav: key, ..Input::default() });
        }
        at_rest(&mut u);
        inside(&u, row, at, "by the D-pad");
    }
}

/// The same for a control in a bordered Scroll in another Scroll: its row shows whole at both ends.
#[test]
fn the_focus_in_a_bordered_scroll_in_another_shows_whole() {
    let mut b = vec![
        json!(["style", 1, {"size": {"width": 300, "height": 400}, "flexShrink": 0, "flexDirection": "column"}]),
        json!(["style", 2, {"size": {"width": 200, "height": 100}, "flexShrink": 0, "flexDirection": "column",
            "border": 40}]),
        json!(["style", 3, {"size": {"height": 18}, "flexShrink": 0}]),
        json!(["create", 1, "Window", null]),
        json!(["create", 3, "Scroll", {"style": 1}]),
        json!(["insert", 1, 3, 0]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 3, 2, 0]),
    ];
    for id in 10..16 {
        b.push(json!(["create", id, "Pressable", {"style": 3, "onPress": true}]));
        b.push(json!(["insert", 2, id, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    let mut u = Ui::new();
    u.commit(Value::Array(b));
    at_rest(&mut u);
    for (key, row) in [(navb::DOWN, 15), (navb::UP, 10)] {
        for _ in 0..6 {
            u.tick(&Input { nav: key, ..Input::default() });
            at_rest(&mut u);
            let h = u.core.hit(u.core.focus.expect("a focus")).expect("on screen");
            let shown = h.visible[3] - h.visible[1];
            assert!((shown - 18.0).abs() < 0.01, "{shown} of node {} shows", h.id);
        }
        assert_eq!(u.core.focus, Some((1, row)));
    }
}

/// The row under the pointer in a List with a border is the one painted there, up to each row's last pixel.
#[test]
fn the_row_under_the_pointer_in_a_bordered_list_is_the_one_shown_there() {
    // (from the box's top: the rows start 8 down)
    for (y, row) in [(9.0, 0.0), (37.0, 0.0), (39.0, 1.0), (67.0, 1.0), (69.0, 2.0)] {
        let mut u = bordered("List", &json!({"border": 8}), 6, &json!({"onChange": true}));
        let r = u.core.hit((1, 2)).unwrap().rect;
        u.core.take_events();
        let p = [r[0] + 60.0, r[1] + y];
        u.tick(&Input {
            pointer: p,
            pressed: button::LEFT,
            buttons: button::LEFT,
            flags: flag::POINTER_IN,
            ..Input::default()
        });
        let e = u.core.take_events();
        assert!(e.iter().any(|e| e.kind == Ev::Change && e.payload == Payload::Number(row)), "{y} down: {e:?}");
    }
}

#[test]
fn a_list_that_grows_changes_and_is_emptied_lays_out_again() {
    // (link-hud's rupee log: a row, then a new one before it, then all gone. Its rows are out of flow, which taffy keeps
    //  in a list of the List's own; laid out with no children the List kept the removed rows there and rounding the
    //  layout read them: "invalid SlotMap key used")
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", null], ["style", 1, {"size": {"height": 200}}],
        ["create", 2, "List", {"count": 1, "itemSize": 40, "style": 1}], ["insert", 1, 2, 0],
        ["create", 10, "Box", null], ["insert", 2, 10, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.commit(json!([["set", 2, {"count": 2}], ["create", 11, "Box", null], ["insert", 2, 11, 10]]));
    u.tick(&Input::default());
    assert_eq!(u.core.layout_of(1, 10).map(|r| r[3]), Some(40.0), "a row is an item high");
    u.commit(json!([["set", 2, {"count": 0}], ["remove", 10], ["remove", 11]]));
    u.tick(&Input::default());
    assert!(u.core.layout_of(1, 10).is_none());
    u.commit(json!([["set", 2, {"count": 1}], ["create", 12, "Box", null], ["insert", 2, 12, 0]]));
    u.tick(&Input::default());
    assert!(u.core.layout_of(1, 12).is_some(), "a row again");
}

#[test]
fn layout_events_say_a_nodes_size_once() {
    let mut u = Ui::new();
    u.commit(
        json!([["style", 1, {"size": {"width": 120, "height": 30}}], ["create", 1, "Box", {"style": 1, "onLayout": true}],
        ["mount", 1, "hud", null]]),
    );
    u.tick(&Input::default());
    let e = u.core.take_events();
    assert_eq!(e.iter().filter(|e| e.kind == Ev::Layout).count(), 1);
    assert!(e.iter().any(|e| e.payload == Payload::Size(120.0, 30.0)));
    u.commit(json!([["set", 1, {"style": 1}]]));
    u.tick(&Input::default());
    assert!(u.core.take_events().is_empty(), "the same size: no event");
}

#[test]
fn a_hud_root_hides_with_the_games_hud_unless_alone() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 10, "height": 10}, "background": "#ff0000"}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Box", {"style": 1}],
        ["mount", 1, "hud", null], ["mount", 2, "hud", {"hideWithGame": false}]]));
    let f = u.tick(&Input::default()).unwrap();
    assert_eq!(f.list.quads.len(), 2);
    u.core.apply(Msg::HudHidden(true));
    let f = u.tick(&Input::default()).unwrap();
    assert_eq!(f.list.quads.len(), 1);
}

#[test]
fn an_unstacked_hud_root_neither_uses_nor_takes_stack_space() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 30}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Box", {"style": 1}],
        ["create", 3, "Box", {"style": 1}],
        ["mount", 1, "hud", {"region": "top-left", "margin": 0}],
        ["mount", 2, "hud", {"region": "top-left", "margin": 0, "stack": false}],
        ["mount", 3, "hud", {"region": "top-left", "margin": 0}]
    ]));
    u.tick(&Input::default());
    assert_eq!(u.core.layout_of(1, 1).unwrap()[..2], [0.0, 0.0]);
    assert_eq!(u.core.layout_of(1, 2).unwrap()[..2], [0.0, 0.0]);
    assert_eq!(u.core.layout_of(1, 3).unwrap()[..2], [0.0, 42.0]);

    // A saved Bottom Right placement must not offset screen coordinates.
    for id in [2, 3] {
        u.core.apply(Msg::HudPlace { mod_serial: 1, id, region: Some(8), hidden: false });
    }
    u.core.tick(&Input::default(), 3440, 1440);
    assert_eq!(u.core.layout_of(1, 2).unwrap()[..2], [0.0, 0.0]);
    assert!(u.core.layout_of(1, 3).unwrap()[0] > 0.0);
}

#[test]
fn the_screen_is_1080_high_and_wider_on_a_wide_one() {
    let (s, v) = screen_for(3840, 2160);
    assert_eq!((s, v), (2.0, [1920.0, 1080.0]));
    let (s, v) = screen_for(3440, 1440);
    assert!((s - 1440.0 / 1080.0).abs() < 1e-5);
    assert!(v[0] > 1920.0);
}

#[test]
fn a_window_painted_before_its_controls_takes_the_focus_when_the_first_shows() {
    // (the Insert menu's page is "Loading…" for a frame or two: its Tabs, when they come, get the focus)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["create", 2, "Text", {}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.output().focus, None, "nothing to focus yet");
    u.commit(json!([["remove", 2], ["create", 3, "Tabs", {"titles": ["Video", "Audio"], "selected": 0}],
        ["insert", 1, 3, 0]]));
    u.tick(&Input::default());
    assert_eq!(u.core.output().focus.as_deref(), Some("Video"), "the first control that shows");
}

#[test]
fn the_focused_controls_name_is_its_label_else_its_tabs_shown_title_else_its_focus_key() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Tabs", {"titles": ["Video", "Audio"], "selected": 1}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let o = u.core.output();
    assert_eq!((o.label.as_deref(), o.focus.as_deref()), (None, Some("Audio")), "a Tabs: no help box title, its tab");
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["create", 2, "Pressable", {"focusKey": "@back"}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let o = u.core.output();
    assert_eq!((o.label.as_deref(), o.focus.as_deref()), (None, Some("@back")));
    let c = o.c();
    assert_eq!(c.nfocus, 5);
}

#[test]
fn a_fields_selection_is_copied_once_and_the_focused_controls_label_and_help_are_said() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 91, {"size": {"width": 540, "height": 60}}], ["create", 2, "TextInput", {"style": 91, "value": "hello world", "label": "Name", "help": "Who it is", "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let o = u.core.output();
    assert_eq!((o.label.as_deref(), o.help.as_deref()), (Some("Name"), Some("Who it is")));
    assert_eq!(o.focus.as_deref(), Some("Name"), "the status's name: its label");
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert!(u.core.output().flags & out::TEXT != 0, "typed into");
    let ctrl = |k: u16| Input { flags: flag::CTRL, keys: vec![k], ..Input::default() };
    u.tick(&ctrl(vk::A));
    u.tick(&ctrl(vk::C));
    let o = u.core.output();
    assert_eq!(o.copy.as_deref(), Some("hello world"));
    assert!(o.c().flags & out::COPY != 0 && o.c().ncopy == 11);
    assert_eq!(u.core.output().copy, None, "said once");
    u.tick(&ctrl(vk::X));
    assert_eq!(u.core.output().copy.as_deref(), Some("hello world"), "cut");
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Text(String::new())),
        "the cut emptied it: {evs:?}"
    );
}

#[test]
fn a_world_root_shows_where_the_main_thread_placed_it_in_a_group_of_its_own() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 100, "height": 20}}],
        ["create", 1, "World", {"at": {"x": 1, "y": 2, "z": 3}, "occlude": "fade", "style": 1}],
        ["mount", 1, "world", null]]));
    assert!(u.tick(&Input::default()).is_none_or(|f| f.roots.is_empty()), "not placed yet: not shown");
    let place = WorldPlace { fx: 0.5, fy: 0.5, depth: 4.0, alpha: 0.75, metres_px: 0.0, point: [1.0, 2.0, 3.0] };
    u.core.apply(Msg::World { mod_serial: 1, id: 1, place: Some(place) });
    let f = u.tick(&Input::default()).expect("a frame");
    let g = f.roots.first().expect("its group");
    assert_eq!((g.kind, g.occlude, g.alpha), (root::WORLD, u32::from(crate::ops::occlude::FADE), 0.75));
    assert_eq!(g.anchor, [960.0, 540.0]);
    assert_eq!(u.core.layout_of(1, 1).map(|r| [r[0], r[1]]), Some([910.0, 520.0]), "centred above its point");
    u.core.apply(Msg::World { mod_serial: 1, id: 1, place: None });
    assert!(u.tick(&Input::default()).expect("a frame without it").roots.is_empty());
}

#[test]
fn a_slot_is_filled_by_another_mods_root_and_the_focus_walks_into_it() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"onPress": true}], ["create", 3, "Slot", {"name": "body"}],
        // (a width of its own: a window is as wide as what it holds, and a slot as wide as its window, so with no width
        //  the filler's control would be laid out 0 wide, never shown to the focus)
        ["style", 1, {"size": {"width": 120, "height": 40}}], ["set", 2, {"style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let mut other = Shadow::default();
    // (the filler's page runs down, as a page does: a Box's row would leave its Pressable no width to be reached)
    let b = json!([["style", 1, {"size": {"height": 30}}], ["style", 2, {"flexDirection": "column"}],
        ["create", 5, "Box", {"style": 2}],
        ["create", 6, "Pressable", {"onPress": true, "style": 1}], ["insert", 5, 6, 0],
        ["mount", 5, "slot", {"hash": hash}]]);
    let changes = other.commit(&b, ALL, &|_| Ok(())).unwrap();
    u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("other"), name: Arc::from("Other"), changes });
    for _ in 0..3 {
        u.tick(&Input::default());
    }
    assert_eq!(u.core.focused().1, Some((1, 2)));
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((2, 6)), "into the filler's control");
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert!(u.core.take_events().iter().any(|e| e.mod_serial == 2 && e.node == 6 && e.kind == Ev::Press));
    let slot = u.core.layout_of(1, 3).unwrap();
    assert_eq!(slot[3], 30.0, "as tall as what fills it");
}

/// A control the filler of a window's slot newly asks the focus for (the Mods tab's, led there by the menu's search)
/// takes it from the window's own control; one already asking does not take it back. Another mod's filler takes none.
#[test]
fn a_fillers_new_autofocus_takes_the_focus_from_its_windows_control() {
    fillers_autofocus("system/other", true);
    fillers_autofocus("other", false);
}

fn fillers_autofocus(filler: &str, takes: bool) {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"onPress": true}], ["create", 3, "Slot", {"name": "body"}],
        ["style", 1, {"size": {"width": 120, "height": 40}}], ["set", 2, {"style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let mut other = Shadow::default();
    let b = json!([["style", 1, {"size": {"height": 30}}], ["style", 2, {"flexDirection": "column"}],
        ["create", 5, "Box", {"style": 2}],
        ["create", 6, "Pressable", {"onPress": true, "style": 1}], ["insert", 5, 6, 0],
        ["mount", 5, "slot", {"hash": hash}]]);
    let mut send = |u: &mut Ui, b: serde_json::Value| {
        let changes = other.commit(&b, ALL, &|_| Ok(())).unwrap();
        u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from(filler), name: Arc::from("Other"), changes });
        for _ in 0..3 {
            u.tick(&Input::default());
        }
    };
    send(&mut u, b);
    assert_eq!(u.core.focused().1, Some((1, 2)), "the window's own");
    send(&mut u, json!([["set", 6, {"autoFocus": true}]]));
    if !takes {
        assert_eq!(u.core.focused().1, Some((1, 2)), "another mod's filler takes nothing");
        return;
    }
    assert_eq!(u.core.focused().1, Some((2, 6)), "the filler's, newly asking");
    u.tick(&Input { nav: navb::UP, ..Input::default() });
    send(&mut u, json!([["set", 6, {"label": "again"}]]));
    assert_eq!(u.core.focused().1, Some((1, 2)), "still asking, not newly: the focus stays");
    // (hidden and shown again, its layout kept meanwhile: back, its control asks anew and takes the focus, as when the
    //  filler first came)
    send(&mut u, json!([["unmount", 5]]));
    assert_eq!(u.core.focused().1, Some((1, 2)));
    send(&mut u, json!([["mount", 5, "slot", {"hash": hash}]]));
    assert_eq!(u.core.focused().1, Some((2, 6)), "shown again: its control's ask is new again");
}

/// A slot's epoch moved on (its host chose it again: a tab chosen again) tells each root filling it, onOpen at its root.
#[test]
fn a_slots_epoch_moved_on_opens_its_filler_again() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["create", 3, "Slot", {"name": "body", "epoch": 0}],
        ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let mut other = Shadow::default();
    let b = json!([["create", 5, "Box", {"onOpen": true}], ["mount", 5, "slot", {"hash": hash}]]);
    let changes = other.commit(&b, ALL, &|_| Ok(())).unwrap();
    u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("other"), name: Arc::from("Other"), changes });
    for _ in 0..3 {
        u.tick(&Input::default());
    }
    let opened =
        |u: &mut Ui| u.core.take_events().iter().any(|e| e.mod_serial == 2 && e.node == 5 && e.kind == Ev::Open);
    assert!(!opened(&mut u), "not at first");
    u.commit(json!([["set", 3, {"epoch": 1}]]));
    u.tick(&Input::default());
    assert!(opened(&mut u), "its epoch moved on: opened again");
    u.tick(&Input::default());
    assert!(!opened(&mut u), "once");
}

#[test]
fn the_hosted_page_takes_the_menus_input_and_says_back_it_did_not_take() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Pressable", {"onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = |nav| Input { flags: flag::MENU_OPEN | flag::HOSTED, nav, host: host.clone(), ..Input::default() };
    let f = u.tick(&menu(0)).expect("a frame");
    assert!(f.roots.iter().any(|g| g.kind == root::HOSTED));
    assert_eq!(u.core.layout_of(1, 1).map(|r| [r[0], r[1]]), Some([100.0, 100.0]), "laid into its rect");
    u.tick(&menu(0));
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))));
    u.tick(&menu(navb::BACK));
    assert!(u.core.output().flags & out::BACK != 0, "no @back control: the menu goes back");
    assert!(u.core.output().flags & out::BACK == 0, "said once");
}

#[test]
fn a_pause_page_keeps_widget_focus_and_leaves_the_game_in_control() {
    let mut u = Ui::new();
    u.commit(json!([["style", 9, {"size": {"width": 140, "height": 46}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"onPress": true, "autoFocus": true, "style": 9}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]]));
    let host = Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 3,
        pause_page: Some(crate::ops::slot_hash("", "test")),
        pause_input_page: Some(7),
        ..Host::default()
    };
    let mut frame = Input { flags: flag::HOSTED, host: Some(host), ..Input::default() };
    u.tick(&frame);
    u.tick(&frame);
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))));
    let output = u.core.output();
    assert_eq!(output.flags & (out::FOCUS | out::PASS_INPUT), out::PASS_INPUT);
    assert_eq!(output.hits, vec![u.core.window_frame((1, 1)).unwrap()], "the UI owns the page body only");
    let button = middle(u.core.hit((1, 2)).unwrap().rect);
    click(&mut u, &frame, button);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
    frame.nav = navb::CONFIRM;
    u.tick(&frame);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
    assert_eq!(u.core.output().flags & (out::FOCUS | out::PASS_INPUT), out::PASS_INPUT);
}

#[test]
fn pause_widgets_and_their_hits_follow_the_fitted_body_without_easing() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"padding": 20, "flexDirection": "column"}],
        ["style", 2, {"size": {"width": 200, "height": 60}, "background": "#ff0088"}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Pressable", {"style": 2, "onPress": true}],
        ["create", 3, "Choice", {"style": 2, "options": ["A", "B", "C"], "value": 0, "onChange": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut input = Input {
        flags: flag::HOSTED,
        host: Some(Host {
            mod_id: "test".into(),
            surface: 3,
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            ..Host::default()
        }),
        ..Input::default()
    };
    // The target stays 1920 × 1080 while the fitted picture changes and the page moves.
    for (left, density) in [(100.0, 1.0), (200.0, 0.75), (200.0, 0.5)] {
        let host = input.host.as_mut().unwrap();
        host.rect = [left, 100.0, left + 900.0, 700.0];
        host.density = density;
        let frame = u.tick(&input).expect("the page follows the new fit on its first frame");
        let inset = 3.0 * density;
        assert_eq!(frame.list.quads[0].border, [0.0; 4]);
        let inner = [left + inset, 100.0 + inset, left + 900.0 - inset, 700.0 - inset];
        assert_eq!(u.core.output().hits, [inner]);
        let x = inner[0] + 20.0 * density;
        let y = inner[1] + 20.0 * density;
        let button = [x, y, x + 200.0 * density, y + 60.0 * density];
        assert_eq!(u.core.hit((1, 2)).unwrap().rect, button);
        assert!(frame.list.quads.iter().any(|q| q.rect == button));
        assert!(u.core.dense.is_none());
    }

    click(&mut u, &input, [330.0, 125.0]); // Inside the previous size only.
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    click(&mut u, &input, [305.0, 125.0]);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));

    let choice = u.core.hit((1, 3)).unwrap().rect;
    click(&mut u, &input, middle(choice));
    let (_, popup, row) = u.core.dropdown().expect("the scaled choice opens");
    assert_eq!(row, POPUP_ROW * 0.5);
    assert_eq!([popup[0], popup[2]], [choice[0], choice[2]]);
    click(&mut u, &input, [popup[0] + 10.0, popup[1] + row * 2.5]);
    assert!(
        u.core
            .take_events()
            .iter()
            .any(|e| { e.node == 3 && e.kind == Ev::Change && e.payload == Payload::Number(2.0) })
    );
}

#[test]
fn a_pause_page_ignores_insert_menu_shortcuts() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 140, "height": 46}}],
        ["create", 1, "Box", null],
        ["create", 2, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut input = Input {
        flags: flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 700.0],
            mod_id: "test".into(),
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            pause_nav: Some(0),
            ..Host::default()
        }),
        ..Input::default()
    };
    u.tick(&input);
    u.tick(&input);
    input.keys.push(0x20); // Space was already handled by the game's bindings.
    u.tick(&input);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    input.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&input);
    assert_eq!(u.core.take_events().iter().filter(|e| e.kind == Ev::Press).count(), 1);
    input.host.as_mut().unwrap().pause_nav = Some(0);
    let button = middle(u.core.hit((1, 2)).unwrap().rect);
    input.pointer = button;
    input.flags |= flag::POINTER_IN;
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..input.clone() });
    input.host.as_mut().unwrap().pause_input_page = None;
    u.tick(&Input { released: button::LEFT, ..input.clone() });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press), "a held click ends with the page");
    click(&mut u, &input, button);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press), "a departing body is passive");
}

#[test]
fn a_pause_button_without_an_action_still_shows_its_press() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}, "background": "#100e0d66"}],
        ["style", 2, {"size": {"width": 140, "height": 46}, "press": {"background": "#ff0000"}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Pressable", {"style": 2, "autoFocus": true}],
        ["insert", 1, 2, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut input = Input {
        flags: flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 700.0],
            mod_id: "test".into(),
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            ..Host::default()
        }),
        ..Input::default()
    };
    let initial = u.tick(&input).expect("the page opens");
    let background = initial.list.quads.first().expect("a translucent body fill");
    assert_eq!(background.rect, [100.0, 100.0, 900.0, 700.0]);
    assert!((background.color[3] - 0.4).abs() < 0.001);
    u.tick(&input);
    input.nav = navb::CONFIRM;
    let pressed = u.tick(&input).expect("confirm paints the pressed style");
    assert!(pressed.list.quads.iter().any(|q| q.color == [1.0, 0.0, 0.0, 1.0]));
    assert!(!u.core.take_events().iter().any(|ev| ev.kind == Ev::Press));
    input.nav = 0;
    input.dt = 0.13;
    let released = u.tick(&input).expect("the button returns to its resting style");
    assert!(!released.list.quads.iter().any(|q| q.color == [1.0, 0.0, 0.0, 1.0]));
}

#[test]
fn a_pause_page_cannot_draw_a_translated_widget_outside_its_body() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"background": "#ff0088", "size": {"width": 900, "height": 700},
                     "translate": {"x": -60, "y": -80}}],
        ["create", 1, "Box", null], ["create", 2, "Box", {"style": 1}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut input = Input {
        flags: flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 650.0],
            mod_id: "test".into(),
            surface: 3,
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            ..Host::default()
        }),
        ..Input::default()
    };
    let frame = u.tick(&input).expect("a new frame");
    let body = [100.0, 100.0, 900.0, 650.0];
    assert_eq!(frame.roots[0].kind, root::PAUSE);
    assert!(!frame.list.batches.is_empty());
    for batch in frame.list.batches {
        let clip = frame.list.clips[batch.clip as usize].rect;
        assert_eq!(crate::draw::intersect(clip, body), clip, "every batch is clipped to the body");
    }
    let host = input.host.as_mut().unwrap();
    host.pause_viewport = Some(body);
    host.rect[1] -= 50.0;
    host.rect[3] -= 50.0;
    let frame = u.tick(&input).expect("a new frame while the body moves");
    let visible = [100.0, 100.0, 900.0, 600.0];
    let inner = crate::draw::intersect(u.core.pause_body.unwrap().inner(u.core.scale), visible);
    assert_eq!(u.core.output().hits, [inner]);
    for batch in frame.list.batches {
        let clip = frame.list.clips[batch.clip as usize].rect;
        assert_eq!(crate::draw::intersect(clip, visible), clip, "the page stays below the header as it moves");
    }
}

#[test]
fn an_under_frame_pause_page_paints_up_to_the_frame_and_keeps_its_input_in_the_body() {
    let page = |under: bool| {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"background": "#ff0088", "position": "absolute",
                         "inset": {"left": 0, "right": 0, "top": -400, "bottom": -400}}],
            ["create", 1, "Box", null], ["create", 2, "Box", {"style": 1}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test", "underFrame": under}]
        ]));
        let input = Input {
            flags: flag::HOSTED | flag::POINTER_IN,
            pointer: [500.0, 300.0],
            host: Some(Host {
                rect: [100.0, 150.0, 900.0, 600.0],
                pause_viewport: Some([100.0, 150.0, 900.0, 600.0]),
                pause_paint: Some([100.0, 60.0, 900.0, 700.0]),
                mod_id: "test".into(),
                surface: 3,
                pause_page: Some(crate::ops::slot_hash("", "test")),
                pause_input_page: Some(7),
                ..Host::default()
            }),
            ..Input::default()
        };
        let frame = u.tick(&input).expect("a new frame");
        let reach = frame
            .list
            .batches
            .iter()
            .map(|b| frame.list.clips[b.clip as usize].rect)
            .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, c| {
                [a[0].min(c[0]), a[1].min(c[1]), a[2].max(c[2]), a[3].max(c[3])]
            });
        (reach, u.core.output().hits)
    };
    let (body, hits) = page(false);
    assert!(body[1] >= 150.0 && body[3] <= 600.0, "a page as it was: its body alone ({body:?})");
    let (under, under_hits) = page(true);
    assert_eq!([under[1], under[3]], [60.0, 700.0], "up to the header's top and down to the menu's foot");
    assert_eq!(under_hits, hits, "its pointer targets stay the body's");
    assert!(
        crate::ops::parse(&json!([["create", 1, "Box", null], ["mount", 1, "pause", {"id": "a", "underFrame": 1}]]))
            .is_err(),
        "underFrame is a boolean"
    );
}

#[test]
fn a_blank_pause_body_owns_wheel_input_without_a_focusable_root() {
    let mut u = Ui::new();
    let mut input = Input {
        flags: flag::HOSTED | flag::POINTER_IN,
        pointer: [500.0, 300.0],
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 650.0],
            pause_viewport: Some([150.0, 140.0, 850.0, 600.0]),
            surface: 3,
            mod_id: "test".into(),
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            ..Host::default()
        }),
        ..Input::default()
    };
    u.tick(&input);
    // SDL sends wheel events only in the hit rectangles published by the UI.
    let out = u.core.output();
    assert_eq!(out.hits, [[150.0, 140.0, 850.0, 600.0]]);
    assert_eq!(u.core.window_focus, None);
    input.wheel = [0.0, -1.0];
    u.tick(&input);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Turn(true))));
    input.host.as_mut().unwrap().pause_nav = Some(navb::BACK);
    u.tick(&input);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::ControllerBack)));
    input.host.as_mut().unwrap().pause_nav = None;
    input.wheel_at = Some([120.0, 120.0]);
    u.tick(&input);
    assert_eq!(u.core.output().pause_navigation, None);
    input.host.as_mut().unwrap().pause_input_page = None;
    input.wheel_at = None;
    u.tick(&input);
    let inactive = u.core.output();
    assert!(inactive.hits.is_empty());
    assert_eq!(inactive.pause_navigation, None);
}

#[test]
fn right_click_on_pause_goes_back_unless_a_window_owns_it() {
    let mut u = Ui::new();
    let input = Input { pointer: [500.0, 300.0], ..overlapping_pause_footer() };
    let right = Input { pressed: button::RIGHT, released: button::RIGHT, ..input.clone() };
    u.tick(&input);
    u.tick(&right);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Back)));
    assert_eq!(u.core.output().pause_navigation, None);
    u.commit(json!([["create", 100, "Box", null], ["mount", 100, "pause", {"id": "test"}]]));
    u.tick(&input);
    u.tick(&right);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Back)));

    u.commit(json!([
        ["create", 1, "Window", {"title": "Controls", "x": 350, "y": 200, "width": 360, "height": 180}],
        ["style", 91, {"size": {"width": 200, "height": 60}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]
    ]));
    u.tick(&input);
    let pointer = middle(u.core.hit((1, 2)).unwrap().rect);
    u.tick(&Input { pointer, ..right.clone() });
    assert_eq!(u.core.output().pause_navigation, None);
    u.tick(&Input { nav: navb::CONFIRM, ..input });
    assert_ne!(u.core.output().flags & out::LISTENS, 0);
    u.tick(&Input { pointer, ..right });
    assert_eq!(changes(&mut u), [Payload::Text("MouseRight".into())]);
    assert_eq!(u.core.output().pause_navigation, None);
}

#[test]
fn wheel_over_the_exposed_pause_body_waits_for_the_focused_window_to_close() {
    let mut u = Ui::new();
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.commit(json!([
        ["create", 1, "Window", {"title": "Controls", "x": 350, "y": 200, "width": 360, "height": 180}],
        ["mount", 1, "window", {"focus": true}]
    ]));
    u.tick(&frame);
    let wheel = Input { pointer: [180.0, 500.0], wheel: [0.0, -1.0], ..frame.clone() };
    assert!(u.core.pause_window_focused());
    assert_eq!(u.core.window_at(wheel.pointer), None);
    u.tick(&wheel);
    assert_eq!(u.core.output().pause_navigation, None);
    u.tick(&Input { nav: navb::BACK, ..frame.clone() });
    u.tick(&frame);
    u.tick(&wheel);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Turn(true))));
}

#[test]
fn the_pause_wheel_turns_tabs_outside_scrollable_content() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["style", 2, {"size": {"width": 200, "height": 150}}],
        ["style", 3, {"size": {"width": "100%", "height": 600}, "flexShrink": 0}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Scroll", {"style": 2}],
        ["create", 3, "Box", {"style": 3}],
        ["insert", 2, 3, 0],
        ["insert", 1, 2, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let input = Input {
        flags: flag::HOSTED | flag::POINTER_IN,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 650.0],
            surface: 3,
            mod_id: "test".into(),
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            ..Host::default()
        }),
        ..Input::default()
    };
    u.tick(&input);
    let at = [500.0, 300.0];
    let over_body = Input { pointer: at, wheel: [0.0, -1.0], ..input.clone() };
    u.tick(&over_body);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Turn(true))));
    assert_eq!(u.core.output().pause_navigation, None, "the same notch turns only once");

    u.tick(&Input { wheel: [0.0, 1.0], ..over_body.clone() });
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Turn(false))));

    let list = middle(u.core.hit((1, 2)).unwrap().rect);
    u.tick(&Input { wheel_at: Some(list), ..over_body.clone() });
    assert_eq!(u.core.output().pause_navigation, None, "the inner scroller owns this notch");
    assert!(u.core.scroll_of((1, 2)).1 > 0.0);
    u.tick(&Input { wheel_at: Some([50.0, 50.0]), ..over_body });
    assert_eq!(u.core.output().pause_navigation, None, "the tab strip and margins use native routing");
}

#[test]
fn pause_text_scroll_uses_directions_before_yielding_to_the_footer() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 200, "height": 120}}],
        ["style", 2, {"size": {"height": 360}, "flexShrink": 0}],
        ["create", 1, "Box", null], ["create", 2, "Scroll", {"style": 1}],
        ["create", 3, "Text", {"style": 2}], ["text", 3, "A long journal entry"],
        ["insert", 2, 3, 0], ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    let direction = |nav| {
        let mut i = frame.clone();
        i.host.as_mut().unwrap().pause_nav = Some(nav);
        i.dt = 1.0;
        i
    };
    u.tick(&frame);
    let view = (1, 2);
    let most = u.core.scroll_most(view);
    assert!(most > 120.0);
    u.tick(&direction(navb::DOWN));
    let to = u.core.scroll_of(view).1;
    assert!(to > 0.0 && to <= 120.0);
    assert_eq!(u.core.output().pause_footer_focus, None);
    u.tick(&direction(navb::UP));
    assert_eq!(u.core.scroll_of(view).1, 0.0);
    for _ in 0..10 {
        if u.core.scroll_of(view).1 >= most {
            break;
        }
        u.tick(&direction(navb::DOWN));
        assert_eq!(u.core.output().pause_footer_focus, None);
    }
    assert_eq!(u.core.scroll_of(view).1, most);
    u.tick(&direction(navb::DOWN));
    assert_eq!(u.core.output().pause_footer_focus, Some(7));
    u.tick(&direction(navb::UP));
    u.tick(&direction(navb::UP));
    assert!(u.core.scroll_of(view).1 < most);
}

#[test]
fn pause_wheel_skips_a_view_with_no_vertical_overflow() {
    for kind in ["Scroll", "List"] {
        let mut u = Ui::new();
        let props = if kind == "List" { json!({"style": 1, "itemSize": 40, "count": 3}) } else { json!({"style": 1}) };
        u.commit(json!([
            ["style", 1, {"size": {"width": 240, "height": 120}}],
            ["create", 1, "Box", null], ["create", 2, kind, props],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        // Node ids are local to each mod. The same id in a floating window has content to scroll.
        let window = json!([
            ["style", 1, {"size": {"width": 240, "height": 120}}],
            ["create", 1, "Window", {"x": 500, "y": 120, "passInput": true}],
            ["create", 2, "List", {"style": 1, "itemSize": 40, "count": 10}],
            ["insert", 1, 2, 0], ["mount", 1, "window", null]
        ]);
        commit_mod(&mut u, &mut Shadow::default(), 2, window);
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        assert_eq!(u.core.scroll_most((1, 2)), 0.0);
        assert!(u.core.scroll_most((2, 2)) > 0.0);
        let pointer = middle(u.core.hit((1, 2)).unwrap().visible);
        u.tick(&Input { pointer, wheel: [0.0, -1.0], ..frame });
        assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Turn(true))), "{kind}");
        assert_eq!(u.core.scroll_of((1, 2)), (0.0, 0.0));
    }
}

#[test]
fn a_pause_capture_can_separate_the_native_back_background_from_other_prompts() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"background": "#ff0088", "size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut input = overlapping_pause_footer();
    for with_action in [true, false] {
        let host = input.host.as_mut().unwrap();
        let spec = host.pause_footer.as_mut().unwrap();
        if !with_action {
            spec.actions = Arc::from([]);
        }
        let frame = u.tick(&input).unwrap();
        let mut backs = frame.roots.iter().filter(|r| r.kind == root::PAUSE_BACK);
        let back = backs.next().expect("Back can be skipped independently when its native label was captured");
        assert!(backs.next().is_none());
        assert_eq!(back.count, 1);
        let batch = frame.list.batches[back.first as usize];
        assert_eq!((batch.kind, batch.count), (crate::draw::batch::QUADS, 1));
        assert_eq!(back.rect, frame.list.quads[batch.first as usize].rect);
        assert_eq!(back.rect, [765.0, 671.8, 830.0, 698.2]);
        assert!(back.rect[1] > u.core.pause_body.unwrap().rect[3]);
        assert_eq!(u.core.pause_footer.hit_rects().count(), usize::from(with_action));
    }
}

#[test]
fn the_pause_footer_wraps_above_back_and_renders_after_the_body() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"background": "#ff0088", "size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let input = Input {
        flags: flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 672.0],
            mod_id: "test".into(),
            surface: 3,
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(1),
            pause_viewport: Some([100.0, 100.0, 900.0, 672.0]),
            pause_footer: Some(crate::pause_footer::Spec {
                page: 1,
                band: [150.0, 670.0, 830.0, 700.0],
                back: [765.0, 830.0],
                background: None,
                pointer_back: false,
                top_limit: 100.0,
                entry_gap: 9.0,
                style: crate::pause_footer::GuideStyle::default(),
                icon_font: None,
                actions: (0..14)
                    .map(|id| crate::pause_footer::Action {
                        id,
                        label: format!("Action {id}"),
                        enabled: true,
                        hint: None,
                    })
                    .collect(),
                alpha: 1.0,
                interactive: true,
            }),
            ..Host::default()
        }),
        ..Input::default()
    };
    let frame = u.tick(&input).expect("a new frame");
    let [chrome, body, background, back, footer] = frame.roots.as_slice() else {
        panic!("expected separate body, button backgrounds and captions");
    };
    assert_eq!(
        (chrome.kind, body.kind, background.kind, back.kind, footer.kind),
        (root::PAUSE, root::PAUSE, root::PAUSE, root::PAUSE_BACK, root::PAUSE_FOOTER)
    );
    assert_eq!(chrome.first + chrome.count, body.first);
    assert_eq!(body.first + body.count, background.first);
    assert_eq!(background.first + background.count, back.first);
    assert_eq!(back.first + back.count, footer.first);
    let buttons = &frame.list.batches[background.first as usize];
    assert_eq!(buttons.kind, crate::draw::batch::QUADS);
    assert_eq!(buttons.count, 14, "each action gets a background independent of Back");
    let action_quad = frame.list.quads[buttons.first as usize];
    let back_quad = frame.list.quads[frame.list.batches[back.first as usize].first as usize];
    assert_eq!(back_quad.color, action_quad.color);
    assert_eq!(back_quad.radii, action_quad.radii);
    assert_eq!(back_quad.border, action_quad.border);
    assert_eq!(back_quad.border_color, action_quad.border_color);
    let hits = u.core.output().hits;
    let body_bottom = u.core.pause_body.unwrap().inner(u.core.scale)[3];
    assert_eq!(hits[0][3], body_bottom, "the body reaches its content inset");
    let wrapped = hits[1..].iter().position(|r| r[1] < 670.0).unwrap();
    assert!(wrapped > 4, "short actions can share the bottom row with Back");
    assert_eq!(hits[1][2], 762.0, "a gap before native Back");
    assert_eq!(hits[1 + wrapped][2], 830.0, "the next row aligns with Back");
    let body_batches = &frame.list.batches[body.first as usize..(body.first + body.count) as usize];
    assert!(
        body_batches.iter().any(|b| {
            let clip = frame.list.clips[b.clip as usize].rect;
            clip[0] <= 150.0 && clip[1] <= 640.0 && clip[2] >= 830.0 && clip[3] == body_bottom
        }),
        "the body draws its full bounds under the native footer"
    );

    u.tick(&Input {
        flags: input.flags | flag::POINTER_IN,
        pressed: button::LEFT,
        released: button::LEFT,
        pointer: [790.0, 655.0],
        ..input
    });
    assert_eq!(u.core.output().pause_actions, [(1, wrapped as u64)], "the overlapping footer takes the click");
}

#[test]
fn a_pause_page_repaints_each_opacity_change_without_a_widget_update() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"background": "#ffffff", "size": {"width": 200, "height": 80}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "pause", {"id": "test"}]]));
    let host = Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 3,
        pause_page: Some(crate::ops::slot_hash("", "test")),
        pause_alpha: Some(0.0),
        ..Host::default()
    };
    let mut input = Input { flags: flag::HOSTED, host: Some(host), ..Input::default() };
    for alpha in [0.0, 0.25, 1.0, 0.5, 0.0] {
        input.host.as_mut().unwrap().pause_alpha = Some(alpha);
        let frame = u.tick(&input).expect("a new frame for the native fade");
        let background = frame.list.quads.last().expect("the page's widget");
        if alpha > 0.0 {
            let pane = &frame.list.quads[0];
            assert_eq!(pane.color, crate::style::rgba8(16, 14, 13, 102).map(|c| c * alpha));
            assert_eq!(pane.border, [0.0; 4]);
        }
        assert_eq!(background.color[3], alpha);
    }
}

#[test]
fn an_unmounted_pause_body_has_the_shared_frame() {
    let mut u = Ui::new();
    let mut input = Input {
        flags: flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 650.0],
            surface: 3,
            mod_id: "test".into(),
            pause_page: Some(crate::ops::slot_hash("", "test")),
            ..Host::default()
        }),
        ..Input::default()
    };
    let frame = u.tick(&input).expect("an empty pause page still has its frame");
    assert_eq!(frame.roots.len(), 1);
    assert_eq!(frame.roots[0].kind, root::PAUSE);
    let chrome = &frame.list.quads[0];
    assert_eq!(chrome.rect, [100.0, 100.0, 900.0, 650.0]);
    assert_eq!(chrome.color, crate::style::rgba8(16, 14, 13, 102));
    assert_eq!(chrome.border_color, [0.0; 4]);
    assert_eq!(chrome.border, [0.0; 4]);
    assert_eq!(u.core.output().focus, None);
    input.host.as_mut().unwrap().density = 0.75;
    let resized = u.tick(&input).expect("a density change also repaints an empty page");
    assert_eq!(resized.list.quads[0].border, [0.0; 4]);
    assert_eq!(u.core.pause_body.unwrap().inner(1.0), [102.25, 102.25, 897.75, 647.75]);
    assert_eq!(resized.list.quads[0].rect, chrome.rect);
    input.host = None;
    let closed = u.tick(&input).expect("closing redraws the frame");
    assert!(closed.roots.is_empty());
}

#[test]
fn a_window_opened_over_a_pause_page_keeps_pointer_and_controller_focus() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 200, "height": 50}}],
        ["create", 1, "Box", null],
        ["create", 2, "Pressable", {"style": 1, "label": "First", "onPress": true}],
        ["create", 3, "Pressable", {"style": 1, "label": "Read", "onPress": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut input = Input {
        flags: flag::HOSTED | flag::POINTER_IN,
        host: Some(Host {
            rect: [100.0, 100.0, 1200.0, 850.0],
            surface: 3,
            mod_id: "test".into(),
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            pause_nav: Some(0),
            ..Host::default()
        }),
        ..Input::default()
    };
    u.tick(&input);
    u.core.set_focus(Some((1, 3)));
    u.commit(json!([
        ["create", 10, "Window", {"title": "Details", "x": 200, "y": 250, "width": 360, "height": 180}],
        ["create", 11, "Pressable", {"style": 1, "focusKey": "details", "label": "Details", "autoFocus": true, "onPress": true}],
        ["insert", 10, 11, 0],
        ["mount", 10, "window", {"focus": true}]
    ]));
    u.tick(&input);
    assert_eq!(u.core.window_focus, Some((1, 10)));
    let pointer = middle(u.core.hit((1, 11)).expect("the window's button").rect);
    u.tick(&Input { pointer, pressed: button::LEFT, released: button::LEFT, ..input.clone() });
    assert_eq!(u.core.window_focus, Some((1, 10)));
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    // The same mod refreshes the body while its window owns the keys.
    u.commit(json!([
        ["create", 4, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
        ["insert", 1, 4, 0]
    ]));
    u.tick(&input);
    assert_eq!(u.core.focused(), (Some((1, 10)), Some((1, 11))));
    u.tick(&Input { nav: navb::CONFIRM, ..input.clone() });
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    u.tick(&Input { nav: navb::BACK, ..input.clone() });
    u.tick(&input);
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 3))));
    assert_eq!(u.core.output().focus.as_deref(), Some("Read"));
    input.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&input);
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
}

/// A window that opens takes the light from the row lit in another window's slot: that row is lit no more once the new
/// window has the keys, though it has no control yet, and then the new window's row is the one lit.
#[test]
fn a_window_that_opens_takes_the_light_from_another_windows_slot() {
    let (mut u, mut other) = (Ui::new(), Shadow::default());
    u.commit(json!([["create", 1, "Window", {"title": "A"}], ["create", 2, "Slot", {"name": "body"}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    let mut change = |u: &mut Ui, b: Value| {
        ModPage::mount(u, &mut other, 2, "other", b);
        u.tick(&Input::default()).expect("a frame")
    };
    let mut filler = vec![json!(["style", 1, {"flexDirection": "column", "size": {"width": 600}}])];
    filler.push(json!(["create", 1, "Box", {"style": 1}]));
    filler.extend(ModPage::labelled(1, 50));
    filler.push(json!(["mount", 1, "slot", {"hash": format!("{:x}", crate::ops::slot_hash("test", "body"))}]));
    change(&mut u, Value::Array(filler));
    let focus = u.core.color("$focus").expect("the theme's focus colour");
    let row = |u: &Ui, id: u32| {
        let r = u.core.layout_of(2, id).expect("the row laid out");
        [r[0], r[1], r[0] + r[2], r[1] + r[3]]
    };
    u.core.set_focus(Some((2, 52)));
    u.tick(&Input { nav: navb::LEFT, ..Input::default() });
    let f = change(&mut u, json!([["text", 51, "Its name"]]));
    assert_eq!((u.core.focused(), u.core.lit_row()), ((Some((1, 1)), Some((2, 52))), Some((2, 50))));
    assert!(edged(&f, focus, row(&u, 50)) && ModPage::has_focus_style(&u, (2, 52)), "the slot's row");
    let f = change(&mut u, json!([["create", 60, "Window", {"title": "B"}], ["mount", 60, "window", {"focus": true}]]));
    assert_eq!(u.core.focused(), (Some((2, 60)), Some((2, 52))), "the window has no control for the focus yet");
    assert!(
        !edged(&f, focus, row(&u, 50)) && u.core.lit_row().is_none() && !ModPage::has_focus_style(&u, (2, 52)),
        "the keys go to the window, in its first frame"
    );
    change(&mut u, Value::Array(ModPage::labelled(60, 70)));
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    let f = change(&mut u, json!([["text", 51, "Its name"], ["text", 71, "Its name"]]));
    assert_eq!((u.core.focused().1, u.core.lit_row()), (Some((2, 72)), Some((2, 70))), "the window's control, its row");
    assert!(edged(&f, focus, row(&u, 70)) && !edged(&f, focus, row(&u, 50)), "its row alone is lit");
}

/// The light goes with the keys, in the frame that moves them, whatever else of the row's page stays as it was: from a
/// popped-out window to the game and back.
#[test]
fn a_popped_out_windows_row_is_lit_while_it_has_the_keys() {
    let mut u = Ui::new();
    let mut b = vec![json!(["create", 1, "Window", {"title": "W", "popOut": true}])];
    b.extend(ModPage::labelled(1, 50));
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: u.core.scale, close: false, size: None, size_gen: 0 }],
        focus_in: POPPED,
        ..can
    };
    u.tick(&Input { nav: navb::DOWN, ..shown.clone() });
    for _ in 0..30 {
        u.tick(&shown);
    }
    assert_eq!((u.core.focused().1, u.core.lit_row()), (Some((1, 52)), Some((1, 50))));
    assert!(ModPage::has_focus_style(&u, (1, 52)));
    let focus = u.core.color("$focus").expect("the theme's focus colour");
    let r = u.core.layout_of(1, 50).expect("the row laid out");
    for (focus_in, lit) in [(0, None), (POPPED, Some((1, 50)))] {
        let input = Input { focus_in, ..shown.clone() };
        let f = u.tick(&input).expect("a frame for the light alone");
        assert_eq!(edged(&f, focus, [r[0], r[1], r[0] + r[2], r[1] + r[3]]), lit.is_some());
        assert_eq!((u.core.lit_row(), ModPage::has_focus_style(&u, (1, 52))), (lit, lit.is_some()));
        assert!(u.tick(&input).is_none(), "and none after it");
    }
}

/// The first control of a window that has the focus already is lit in the frame it comes in.
#[test]
fn an_empty_windows_first_control_is_lit_in_its_first_frame() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "A"}], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused(), (Some((1, 1)), None));
    u.commit(json!([
        ["style", 2, {"size": {"width": 540, "height": 60}, "background": "#000000", "focus": {"background": "#445566"}}],
        ["create", 2, "Pressable", {"style": 2, "onPress": true, "autoFocus": true}], ["insert", 1, 2, 0],
        ["create", 3, "Pressable", {"style": 2, "onPress": true}], ["insert", 1, 3, 0]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 2)));
    let look = |id| u.core.look_of(1, id).expect("laid out")["background"].clone();
    assert_ne!(look(2), look(3), "the focused one alone has the focus's look");
}

/// A field typed into, or a Keybind that listens, keeps its look while an empty window that opened has the focus, since
/// the keys still go to it, but not when they go to the game (`passInput`), from the frame the window says so; and loses
/// it once it is done.
#[test]
fn a_control_that_takes_the_keys_stays_lit_when_a_window_opens() {
    for (kind, passes) in [("TextInput", false), ("Keybind", false), ("TextInput", true), ("Keybind", true)] {
        let mut u = Ui::new();
        u.commit(json!([["create", 1, "Window", {"title": "A"}],
            ["style", 2, {"size": {"width": 540, "height": 60}, "background": "#000000", "focus": {"background": "#445566"}}],
            ["create", 2, kind, {"style": 2, "onChange": true}], ["insert", 1, 2, 0],
            ["mount", 1, "window", {"focus": true}]]));
        u.tick(&Input::default());
        u.core.set_focus(Some((1, 2)));
        u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
        u.tick(&Input::default());
        let look = |u: &Ui| u.core.look_of(1, 2).expect("laid out")["background"].clone();
        let lit = look(&u);
        u.commit(json!([["create", 60, "Window", {"title": "B", "passInput": passes}],
            ["mount", 60, "window", {"focus": true}]]));
        u.tick(&Input::default());
        assert_eq!(u.core.focused(), (Some((1, 60)), Some((1, 2))), "{kind}");
        assert_eq!(look(&u) == lit, !passes, "{kind}, passInput {passes}");
        for passes in [!passes, passes] {
            u.commit(json!([["set", 60, {"title": "B", "passInput": passes}]]));
            u.tick(&Input::default());
            assert_eq!(look(&u) == lit, !passes, "{kind}, passInput made {passes} while the window is open");
        }
        if passes {
            continue;
        }
        u.core.take_events();
        let done = if kind == "TextInput" { vk::RETURN } else { b'K'.into() };
        u.tick(&Input { text: "k".into(), ..Input::default() });
        u.tick(&Input { keys: vec![done], ..Input::default() });
        assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Change), "{kind} has the keys");
        u.tick(&Input::default());
        assert!(u.core.editor.is_none() && u.core.widgets.listening.is_none(), "{kind}");
        assert_ne!(look(&u), lit, "{kind}: the keys are the window's now");
    }
}

/// A window closed with a control focused makes no frame past the one it goes in.
#[test]
fn a_window_closed_with_its_row_lit_leaves_no_frame_to_draw() {
    let mut u = Ui::new();
    let mut b = vec![json!(["create", 1, "Window", {"title": "W"}])];
    b.extend(ModPage::labelled(1, 50));
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    for _ in 0..30 {
        u.tick(&Input::default());
    }
    assert!(u.tick(&Input { nav: navb::BACK, ..Input::default() }).is_some());
    assert_eq!((u.core.focused().0, u.core.lit_row()), (None, None));
    assert!(u.tick(&Input::default()).is_none());
    // (nor once another window takes the keys, the closed one's control being the last focused)
    u.commit(json!([["create", 60, "Window", {"title": "B"}], ["mount", 60, "window", {"focus": true}]]));
    assert!(u.tick(&Input::default()).is_some());
    assert!(u.tick(&Input::default()).is_none());
}

#[test]
fn pause_body_and_focused_window_can_open_together() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"title": "Journal", "x": 400, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", {"focus": true}]
    ]));
    let mut input = overlapping_pause_footer();
    input.host.as_mut().unwrap().pause_nav = Some(0);
    u.tick(&input);
    assert_eq!(u.core.focused(), (Some((1, 10)), Some((1, 11))));
    u.tick(&Input { nav: navb::CONFIRM, ..input.clone() });
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    u.tick(&Input { nav: navb::BACK, ..input.clone() });
    u.tick(&input);
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))));
}

#[test]
fn a_window_above_pause_keeps_its_own_tab_keys() {
    let mut u = Ui::new();
    u.commit(json!([["create", 100, "Box", null], ["mount", 100, "pause", {"id": "test"}]]));
    let input = overlapping_pause_footer();
    u.tick(&input);
    tabbed(&mut u);
    u.tick(&input);
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 10))));
    for (key, node) in [(0x52, 10), (vk::END, 20), (vk::HOME, 10)] {
        u.tick(&Input { keys: vec![key], ..input.clone() });
        u.tick(&input);
        assert_eq!(u.core.focused().1, Some((1, node)), "key {key}");
    }
}

#[test]
fn a_dropdown_outside_its_window_takes_clicks_and_wheel_above_another_mods_pause_body() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["style", 2, {"size": {"width": 600, "height": 1400}, "flexShrink": 0}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Scroll", {"style": 1}],
        ["create", 3, "Box", {"style": 2}], ["insert", 1, 2, 0], ["insert", 2, 3, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let input = overlapping_pause_footer();
    u.tick(&input);
    let options = (0..30).map(|i| i.to_string()).collect::<Vec<_>>();
    let mut other = Shadow::default();
    let window = json!([
        ["create", 1, "Window", {"title": "Details", "x": 150, "y": 130}],
        ["style", 90, {"size": {"width": 300, "height": 40}}],
        ["create", 2, "Choice", {"style": 90, "options": options, "value": 0, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]
    ]);
    commit_mod(&mut u, &mut other, 2, window);
    u.tick(&input);
    let choice = middle(u.core.hit((2, 2)).unwrap().rect);
    click(&mut u, &input, choice);
    let (list, row) = u.core.popup_at().expect("open list");
    let point = [(list[0] + list[2]) / 2.0, list[1] + 2.5 * row];
    assert!(point[1] > u.core.window_frame((2, 1)).unwrap()[3]);
    assert!(inside(u.core.hit((1, 2)).unwrap().visible, point));
    u.tick(&Input { wheel_at: Some(point), wheel: [0.0, -0.1], ..input.clone() });
    assert!(u.core.widgets.popup.unwrap().scroll > 0.0);
    assert_eq!(u.core.scroll_of((1, 2)), (0.0, 0.0));
    click(&mut u, &input, point);
    assert!(
        u.core
            .take_events()
            .iter()
            .any(|e| { e.mod_serial == 2 && e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Number(2.0) })
    );
}

/// The Insert menu's page clicked, then the menu closed: the page is gone from the frame, not left over the game as a
/// window of its own (the click raised it among the windows, and the menu's close never took it out of them).
#[test]
fn the_hosted_page_clicked_is_gone_from_the_frame_when_the_menu_closes() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Pressable", {"onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = |pressed, released| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: [200.0, 150.0],
        pressed,
        released,
        host: host.clone(),
        ..Input::default()
    };
    u.tick(&menu(0, 0));
    u.tick(&menu(button::LEFT, 0));
    u.tick(&menu(0, button::LEFT));
    assert!(u.core.layout_of(1, 2).is_some(), "the page shows while the menu is open");
    let closed: Vec<Frame> = (0..3).filter_map(|_| u.tick(&Input::default())).collect();
    assert!(u.core.layout_of(1, 2).is_none(), "the page is not shown with the menu closed");
    let f = closed.last().expect("the menu's close changes the frame");
    assert!(!f.roots.iter().any(|g| g.key == 1 << 32 | 1), "no root of the page with the menu closed: {:?}", f.roots);
}

#[test]
fn the_hosted_pages_top_tabs_are_drawn_in_its_hosts_banner_and_clicked_there() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {"titles": ["A", "B"], "onChange": true}],
        ["create", 3, "Pressable", {"onPress": true}], ["insert", 1, 2, 0], ["insert", 2, 3, 0],
        ["mount", 1, "settings", null]]));
    let bar = [0.0, 0.0, 1920.0, 80.0];
    let host = |bar| {
        Some(Host {
            rect: [100.0, 100.0, 900.0, 700.0],
            mod_id: "test".into(),
            surface: 1,
            bar,
            fallback: None,
            unhosted: None,
            hint_bar: 0.0,
            lift: false,
            action: None,
            density: 1.0,
            ..Host::default()
        })
    };
    let menu = |bar, pressed, released| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: [975.0, 40.0], // (B: the right one of the two titles centred in the banner)
        pressed,
        released,
        host: host(bar),
        ..Input::default()
    };
    u.tick(&menu(None, 0, 0));
    let strip = u.core.layout_of(1, 3).unwrap()[1] - u.core.layout_of(1, 2).unwrap()[1];
    assert!(strip > 0.0, "its own strip of titles without a banner");
    let f = u.tick(&menu(Some(bar), 0, 0)).expect("a frame");
    let g = f.roots.iter().find(|g| g.kind == root::HOSTED_BAR).expect("the titles' group");
    assert_eq!(g.rect, bar);
    assert!(g.count > 0);
    assert_eq!(u.core.layout_of(1, 3).unwrap()[1], u.core.layout_of(1, 2).unwrap()[1], "no strip in the page");
    u.tick(&menu(Some(bar), button::LEFT, 0));
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| e.node == 2 && e.kind == Ev::Change && matches!(e.payload, Payload::Number(v) if v == 1.0)),
        "B, clicked in the banner: {evs:?}"
    );
}

#[test]
fn hosted_banner_fades_both_cut_names_but_neither_the_selected_name_nor_the_keys() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null],
        ["create", 2, "Tabs", {"titles": ["WWWWWWWW", "WWWWWWWW", "WWWWWWWW"], "selected": 1}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    u.tick(&Input {
        flags: flag::MENU_OPEN | flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 700.0],
            mod_id: "test".into(),
            surface: 1,
            bar: Some([100.0, 0.0, 544.0, 80.0]),
            fallback: None,
            unhosted: None,
            hint_bar: 0.0,
            lift: false,
            action: None,
            density: 1.0,
            ..Host::default()
        }),
        ..Input::default()
    });
    let [left, right] = u.core.widgets.banner.as_ref().unwrap().cells[1];
    let mut edges = [Vec::new(), Vec::new()];
    let mut whole = 0;
    for q in &u.core.roots[&(1, 1)].painted.bar.quads {
        if q.kind != crate::draw::quad::MASK {
            continue;
        }
        let x = f32::midpoint(q.rect[0], q.rect[2]);
        if q.clip == 0 || (left..right).contains(&x) {
            assert_eq!(q.color[3], 1.0);
            assert_eq!(q.border, [0.0; 4]);
            whole += 1;
        } else {
            edges[usize::from(x >= right)].push([q.border[0], q.border[2]]);
        }
    }
    assert!(whole >= 10);
    for (i, edge) in edges.iter().enumerate() {
        let [opaque, clear] = edge[0];
        assert!(edge.iter().all(|e| *e == [opaque, clear]));
        assert!(if i == 0 { opaque > clear } else { opaque < clear });
    }
}

#[test]
fn hosted_banner_wheel_selects_recentres_and_hits_only_the_visible_fragment() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
        "titles": ["Graphics", "Controls", "Interface", "Gameplay", "Camera", "Advanced", "Accessibility"],
        "onChange": true
    }], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let menu = |wheel| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        dt: 1.0 / 60.0,
        pointer: [300.0, 40.0],
        wheel_at: Some([300.0, 40.0]),
        wheel: [0.0, wheel],
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 700.0],
            mod_id: "test".into(),
            surface: 1,
            bar: Some([100.0, 0.0, 500.0, 80.0]),
            fallback: None,
            unhosted: None,
            hint_bar: 0.0,
            lift: false,
            action: None,
            density: 1.0,
            ..Host::default()
        }),
        ..Input::default()
    };
    let settle = |u: &mut Ui| {
        for _ in 0..60 {
            if !u.core.widgets.banner.as_ref().unwrap().moving() {
                return;
            }
            assert!(u.tick(&menu(0.0)).is_some());
        }
        panic!("banner never settled");
    };
    let cells = |u: &Ui| u.core.widgets.banner.as_ref().unwrap().cells.clone();
    u.tick(&menu(0.0));
    u.tick(&menu(0.0));
    u.core.take_events();
    let first = cells(&u);
    u.tick(&menu(-0.5));
    assert_eq!(cells(&u), first);
    assert!(changes(&mut u).is_empty());
    u.tick(&menu(-0.5));
    assert_eq!(changes(&mut u), vec![Payload::Number(1.0)], "the panel changes immediately");
    assert_eq!(cells(&u), first, "the strip starts at the last paint");
    assert_ne!(u.core.output().flags & out::ANIMATING, 0);
    let layouts = u.core.work.layouts;
    u.tick(&menu(0.0));
    let during = cells(&u);
    assert_eq!(u.core.work.layouts, layouts);
    assert!(during[0][0] < first[0][0]);
    u.tick(&menu(0.0));
    assert!(cells(&u)[0][0] < during[0][0]);
    u.tick(&menu(-30.0));
    u.tick(&menu(0.0));
    assert_eq!(changes(&mut u), vec![Payload::Number(6.0)]);
    let layouts = u.core.work.layouts;
    let hovered = u.core.hover_tab;
    settle(&mut u);
    u.tick(&menu(0.0));
    assert_ne!(u.core.hover_tab, hovered, "titles crossed the stationary pointer");
    assert_eq!(u.core.work.layouts, layouts, "changing the hovered title only needs paint");
    assert_eq!(u.core.output().flags & out::ANIMATING, 0);
    let end = cells(&u);
    let hit = u.core.hit((1, 2)).unwrap().clone();
    assert!(end[0][1] <= hit.rect[0]);
    assert_eq!(u.core.tab_at(&hit, [hit.rect[0] - 1.0, 40.0]), None);
    u.tick(&menu(-3.0));
    u.tick(&Input { pointer: [300.0, 40.0], ..menu(0.0) });
    assert_eq!(cells(&u), end);
    assert!(changes(&mut u).is_empty(), "at the end without reselecting");
    u.tick(&menu(1.0));
    u.tick(&menu(0.0));
    assert_eq!(changes(&mut u), vec![Payload::Number(5.0)]);
    u.tick(&Input { nav: navb::TAB_NEXT, ..menu(0.0) });
    u.tick(&menu(0.0));
    assert_eq!(changes(&mut u), vec![Payload::Number(6.0)]);
    settle(&mut u);
    assert_eq!(cells(&u), end);
    let left = hit.rect[0];
    let index = end.iter().position(|c| c[0] < left && c[1] > left).expect("a clipped title");
    u.tick(&Input { pointer: [f32::midpoint(left, end[index][1]), 40.0], pressed: button::LEFT, ..menu(0.0) });
    assert_eq!(changes(&mut u), vec![Payload::Number(f64::from(u32::try_from(index).unwrap()))]);
    assert!(u.core.widgets.banner.as_ref().unwrap().moving());
    u.tick(&menu(0.0));
    let moving = cells(&u);
    let i = moving.iter().position(|c| c[0] <= 300.0 && c[1] > 300.0).unwrap();
    u.tick(&Input { pointer: [300.0, 40.0], pressed: button::LEFT, ..menu(0.0) });
    assert_eq!(changes(&mut u), vec![Payload::Number(f64::from(u32::try_from(i).unwrap()))]);
    u.tick(&Input::default());
    assert!(u.core.widgets.banner.is_none());
}

#[test]
fn banner_extra_titles_stay_between_the_original_prompts() {
    let stock = ["Display", "Graphics", "Gameplay", "Audio", "Controls", "NFC", "Mods", "Debug"];
    for (names, compact) in [(stock, false), (stock, true), (["AB"; 8], false)] {
        let mut titles = names.to_vec();
        let mut u = Ui::new();
        u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {"titles": titles}],
            ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
        let m = crate::menu_layout::Screen { w: 3440.0, h: 1440.0, unit: 1.8, safe: 36.0, compact, bar: false };
        let mut input = menu_input(compact, 0);
        m.place_page(input.host.as_mut().unwrap(), 1.0);
        let bounds = |u: &mut Ui| {
            u.core.tick(&input, 3440, 1440).unwrap();
            u.core.hit((1, 2)).unwrap().visible
        };
        let before = bounds(&mut u);
        titles.extend(["Additional page"; 8]);
        u.commit(json!([["set", 2, {"titles": titles}]]));
        let after = bounds(&mut u);
        assert!((before[0] - after[0]).abs() < 0.01 && (before[2] - after[2]).abs() < 0.01, "{before:?} to {after:?}");
        assert!(u.core.widgets.banner.as_ref().unwrap().cells.last().unwrap()[1] > after[2]);
    }
}

#[test]
fn banner_wheel_keeps_key_capture_on_its_visible_page() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null],
        ["create", 2, "Tabs", {"titles": ["Controls", "Audio"], "onChange": true}],
        ["create", 3, "Keybind", {"onChange": true}],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    u.core.set_focus(Some((1, 3)));
    u.tick(&menu_input(false, navb::CONFIRM));
    assert_ne!(u.core.output().flags & out::LISTENS, 0);
    let wheel = Input { wheel_at: Some([960.0, 36.0]), wheel: [0.0, -1.0], ..menu_input(false, 0) };
    u.tick(&wheel);
    assert!(changes(&mut u).is_empty(), "the active binding must stay visible");
    assert_eq!(u.core.focused().1, Some((1, 3)));
    assert_ne!(u.core.output().flags & out::LISTENS, 0);
    u.tick(&menu_input(false, navb::BACK));
    u.tick(&wheel);
    assert_eq!(changes(&mut u), [Payload::Number(1.0)]);
}

#[test]
fn banner_wheel_keeps_the_latest_request_across_intermediate_selections() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
        "titles": ["Display", "Graphics", "Gameplay", "Audio"], "selected": 0, "onChange": true
    }], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    let wheel = Input { wheel_at: Some([960.0, 36.0]), wheel: [0.0, -1.0], ..menu_input(false, 0) };
    // Input still sees the previous paint on the tick a reply arrives.
    for i in 1..=3 {
        u.tick(&wheel);
        assert_eq!(changes(&mut u), [Payload::Number(f64::from(i))]);
        u.commit(json!([["set", 2, {"selected": i}]]));
    }
    u.tick(&wheel);
    assert!(changes(&mut u).is_empty(), "already requested the last tab");
}

#[test]
fn banner_resize_preserves_pending_choices_and_fractional_wheel_input() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
        "titles": ["Display", "Graphics", "Gameplay", "Audio"], "selected": 0, "onChange": true
    }], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    let mut input = Input { wheel_at: Some([960.0, 36.0]), wheel: [0.0, -1.5], ..menu_input(false, 0) };
    u.tick(&input);
    assert_eq!(changes(&mut u), [Payload::Number(1.0)]);
    input.host.as_mut().unwrap().bar = Some([720.0, 0.0, 1200.0, 80.0]);
    input.wheel[1] = 0.0;
    u.tick(&input);
    input.wheel[1] = -0.5;
    u.tick(&input);
    assert_eq!(changes(&mut u), [Payload::Number(2.0)]);
}

#[test]
fn banner_wheel_reversals_survive_late_replies() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
        "titles": ["Display", "Graphics", "Gameplay", "Audio"], "selected": 0, "onChange": true
    }], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    let wheel = |delta| Input { wheel_at: Some([960.0, 36.0]), wheel: [0.0, delta], ..menu_input(false, 0) };
    for delta in [-1.0, -1.0, 1.0] {
        u.tick(&wheel(delta));
    }
    assert_eq!(changes(&mut u), [Payload::Number(1.0), Payload::Number(2.0), Payload::Number(1.0)]);
    for selected in [1, 2] {
        u.commit(json!([["set", 2, {"selected": selected}]]));
        u.tick(&menu_input(false, 0));
    }
    u.tick(&wheel(-1.0));
    assert_eq!(changes(&mut u), [Payload::Number(2.0)], "the last request was back to 1");
}

#[test]
fn banner_input_during_resize_uses_the_last_painted_titles() {
    for wheel in [false, true] {
        let mut u = Ui::new();
        u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
            "titles": vec!["WWWW"; 7], "selected": 3, "onChange": true
        }], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
        let mut input = menu_input(false, 0);
        input.flags |= flag::POINTER_IN;
        input.host.as_mut().unwrap().bar = Some([720.0, 0.0, 1200.0, 80.0]);
        u.tick(&input);
        let [left, right] = u.core.widgets.banner.as_ref().unwrap().cells[4];
        input.pointer = [f32::midpoint(left, right), 40.0];
        let smaller = [600.0, 0.0, 1020.0, 80.0];
        assert!(input.pointer[0] > smaller[2]);
        input.host.as_mut().unwrap().bar = Some(smaller);
        if wheel {
            input.wheel[1] = -1.0;
        } else {
            input.pressed = button::LEFT;
        }
        u.core.tick(&input, 1620, 1080);
        assert_eq!(changes(&mut u), [Payload::Number(4.0)], "wheel {wheel}");
    }
}

#[test]
fn fitting_banner_keeps_its_title_spacing_while_only_the_side_space_changes() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
        "titles": ["Display", "Graphics", "Gameplay", "Audio", "Controls", "NFC", "Mods", "Debug"]
    }], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let mut positions = |width: u16| {
        let w = f32::from(width);
        let m = crate::menu_layout::Screen { w, h: 1440.0, unit: 1.8, safe: 36.0, ..Default::default() };
        let mut input = menu_input(false, 0);
        m.place_page(input.host.as_mut().unwrap(), 1.0);
        u.core.tick(&input, u32::from(width), 1440).unwrap();
        let strip = u.core.widgets.banner.as_ref().unwrap();
        let hit = u.core.hit((1, 2)).unwrap();
        assert!(!strip.moving());
        strip
            .cells
            .iter()
            .map(|&[left, right]| {
                assert!(left >= hit.visible[0] - 0.01 && right <= hit.visible[2] + 0.01);
                [left - w * 0.5, right - w * 0.5]
            })
            .collect::<Vec<_>>()
    };
    let original = positions(3440);
    for w in [3000, 2560, 5120, 3440] {
        let cells = positions(w);
        assert_eq!(cells.len(), original.len());
        for (now, before) in cells.iter().flatten().zip(original.iter().flatten()) {
            assert!((now - before).abs() < 0.01, "title moved relative to centre at {w}");
        }
    }
}

#[test]
fn wheel_on_fitting_banner_changes_controlled_tabs_and_respects_prompts_and_popups() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {
        "titles": ["Display", "Graphics", "Gameplay", "Audio"], "selected": 0, "onChange": true
    }], ["create", 3, "Choice", {"banner": true, "label": "Exit", "options": ["Quit", "Restart"]}],
    ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "settings", null]]));
    let wheel = |x, delta| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: [100.0, 300.0],
        wheel_at: Some([x, 36.0]),
        wheel: [0.0, delta],
        ..menu_input(false, 0)
    };
    u.tick(&wheel(960.0, 0.0));
    u.tick(&wheel(960.0, 0.0));
    u.core.take_events();
    let cells = u.core.widgets.banner.as_ref().unwrap().cells.clone();
    u.tick(&wheel(cells[0][0] - 32.0, -1.0));
    u.tick(&wheel(960.0, 1.0));
    assert!(changes(&mut u).is_empty(), "prompt and first-tab end stop");
    u.tick(&wheel(960.0, -1.0));
    u.tick(&wheel(960.0, -1.0));
    assert_eq!(changes(&mut u), vec![Payload::Number(1.0), Payload::Number(2.0)]);
    let selected = |u: &Ui| u.core.widgets.tab_of((1, 2), &u.core.hit((1, 2)).unwrap().props);
    assert_eq!(selected(&u), 0, "the page controls selection");
    u.commit(json!([["set", 2, {"selected": 2}]]));
    u.tick(&wheel(960.0, 0.0));
    assert_eq!(selected(&u), 2);
    assert_eq!(u.core.widgets.banner.as_ref().unwrap().cells, cells, "fitting titles stay put");
    u.tick(&wheel(960.0, 1.0));
    assert_eq!(changes(&mut u), vec![Payload::Number(1.0)]);
    u.commit(json!([["set", 2, {"selected": 1}]]));
    u.tick(&wheel(960.0, 0.0));
    let exit = u.core.middle_of((1, 3)).unwrap();
    u.tick(&Input { pointer: exit, pressed: button::LEFT, ..wheel(960.0, 0.0) });
    assert!(u.core.dropdown().is_some());
    u.tick(&wheel(960.0, -1.0));
    assert!(changes(&mut u).is_empty(), "the dropdown keeps priority");
}

/// The menu's script in a headless run (RX_VK_MENU_SCRIPT: its TABR and TABL, the renderer's ui_host_nav) moves the
/// hosted page's top Tabs drawn in its host's banner, as Q and R do: l8's boot walk stayed on its first tab.
#[test]
fn the_hosted_pages_banner_tabs_move_by_the_tab_keys() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Tabs", {"titles": ["A", "B"], "onChange": true}],
        ["create", 3, "Pressable", {"onPress": true}], ["insert", 1, 2, 0], ["insert", 2, 3, 0],
        ["mount", 1, "settings", null]]));
    let bar = [0.0, 0.0, 1920.0, 80.0];
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: Some(bar),
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = |nav| Input { flags: flag::MENU_OPEN | flag::HOSTED, nav, host: host.clone(), ..Input::default() };
    u.tick(&menu(0));
    u.tick(&menu(0));
    u.core.take_events();
    u.tick(&menu(navb::TAB_NEXT));
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| e.node == 2 && e.kind == Ev::Change && matches!(e.payload, Payload::Number(v) if v == 1.0)),
        "B, by the next tab's key: {evs:?}"
    );
}

#[test]
fn a_slider_shows_its_value_and_a_compare_moves_by_the_arrows() {
    let mut p = crate::ops::NodeProps { min: 0.0, max: 2.0, step: 1.0, ..Default::default() };
    p.options = Arc::from([Arc::from("Off"), Arc::from("Low"), Arc::from("High")]);
    assert_eq!(crate::paint::slider_text(&p, 1.0).as_deref(), Some("Low"));
    p.options = Arc::from([]);
    p.unit = Some(Arc::from("%"));
    assert_eq!(crate::paint::slider_text(&p, 50.0).as_deref(), Some("50 %"));
    p.unit = Some(Arc::from("x"));
    p.scale = Some(0.1);
    assert_eq!(crate::paint::slider_text(&p, 40.0).as_deref(), Some("4.0 x"), "times its displayScale, one decimal");
    p.scale = Some(0.01);
    assert_eq!(crate::paint::slider_text(&p, 5.0).as_deref(), Some("0.05 x"));
    p.scale = Some(0.0001 / 10.0);
    assert_eq!(crate::paint::slider_text(&p, 5.0).as_deref(), Some("0.00005 x"), "half of one shown times 0.0001");
    assert_eq!(crate::ops::decimals(0.000_000_001), None, "more decimals than a slider writes");
    p.scale = None;
    p.unit = Some(Arc::from("%"));
    let mut u = Ui::new();
    u.commit(
        json!([["create", 1, "Window", {"title": "W"}], ["create", 2, "Compare", {"value": 0.5, "onChange": true}],
        ["create", 3, "Box", null], ["create", 4, "Box", null], ["insert", 2, 3, 0], ["insert", 2, 4, 0],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]),
    );
    u.tick(&Input::default());
    u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| e.node == 2
            && e.kind == Ev::Change
            && matches!(e.payload, Payload::Number(v) if (v - 0.55).abs() < 1e-9)),
        "{evs:?}"
    );
}

#[test]
fn down_on_a_scrolling_page_reaches_the_controls_past_its_view_and_reveals_them() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["create", 1, "Window", {"title": "W"}]),
        // (rows that keep their height: an empty control has no content to stop flex shrinking it into the view)
        json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["style", 2, {"size": {"height": 130}}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..6 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 1}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 10)));
    let past = u.core.hit((1, 13)).unwrap().visible;
    assert!(past[3] <= past[1], "the fourth row starts wholly past the view");
    for row in 11..16 {
        u.tick(&Input { nav: navb::DOWN, ..Input::default() });
        u.tick(&Input { dt: 1.0, ..Input::default() }); // (the scroll eased there)
        assert_eq!(u.core.focused().1, Some((1, row)), "Down reaches row {row}");
        let v = u.core.hit((1, row)).unwrap().visible;
        assert!(v[3] > v[1], "row {row} scrolled into the view");
    }
}

/// The wheel scrolls what it turned over: a press on a button elsewhere in the same present (a notch, a move and a
/// click before the renderer read) leaves the list it turned over scrolling, and the button pressed.
#[test]
fn the_wheel_scrolls_the_list_it_turned_over_though_the_pointer_pressed_elsewhere_since() {
    let build = || {
        let mut u = Ui::new();
        let mut b = vec![
            json!(["create", 1, "Window", {"title": "W"}]),
            json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0}]),
            json!(["style", 2, {"size": {"height": 130}}]),
            json!(["create", 2, "Scroll", {"style": 2}]),
            json!(["insert", 1, 2, 0]),
            json!(["create", 40, "Pressable", {"onPress": true, "style": 1}]),
            json!(["insert", 1, 40, 0]),
        ];
        for i in 0..6 {
            b.push(json!(["create", 10 + i, "Pressable", {"style": 1}]));
            b.push(json!(["insert", 2, 10 + i, 0]));
        }
        b.push(json!(["mount", 1, "window", null]));
        u.commit(Value::Array(b));
        u.tick(&Input::default());
        u
    };
    let mut u = build();
    let list = middle(u.core.hit((1, 2)).unwrap().rect);
    let button = middle(u.core.hit((1, 40)).unwrap().rect);
    assert!(list != button);
    u.core.take_events();
    let read = Input {
        pointer: button,
        pressed: button::LEFT,
        buttons: button::LEFT,
        wheel: [0.0, -1.0],
        flags: flag::POINTER_IN,
        ..Input::default()
    };
    u.tick(&Input { wheel_at: Some(list), ..read.clone() });
    u.tick(&Input { pointer: button, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert!(u.core.scroll_of((1, 2)).1 > 0.0, "the list scrolls: {:?}", u.core.scroll_of((1, 2)));
    assert!(u.core.take_events().iter().any(|e| e.node == 40 && e.kind == Ev::Press), "the button pressed");
    // (the same with no point of its own: at the pointer, over the button, which does not scroll)
    let mut v = build();
    v.tick(&read);
    assert!(v.core.scroll_of((1, 2)).1 <= 0.0, "at the button: {:?}", v.core.scroll_of((1, 2)));
}

/// Two windows overlapping: the wheel turned over the front one's list, then, in the same present, a click on the part
/// of the rear one that shows raises it over the list. The notch scrolls the list it turned over, looked up before the
/// click.
#[test]
fn the_wheel_scrolls_the_front_windows_list_though_a_click_raises_the_rear_one_in_the_same_present() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["create", 1, "Window", {"title": "Rear", "x": 100, "y": 100, "width": 600, "height": 400}]),
        json!(["mount", 1, "window", null]),
        json!(["create", 50, "Window", {"title": "Front", "x": 150, "y": 150, "width": 300}]),
        json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["style", 2, {"size": {"height": 130}}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 50, 2, 0]),
    ];
    for i in 0..6 {
        b.push(json!(["create", 10 + i, "Pressable", {"style": 1}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 50, "window", null]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    let list = middle(u.core.hit((1, 2)).unwrap().rect);
    let rear = u.core.window_frame((1, 1)).unwrap();
    assert_eq!(u.core.window_at(list), Some((1, 50)), "the front window over the list");
    let shown = [rear[2] - 10.0, rear[3] - 10.0]; // (the rear window's foot, past the front one)
    assert_eq!(u.core.window_at(shown), Some((1, 1)));
    u.tick(&Input {
        pointer: shown,
        pressed: button::LEFT,
        buttons: button::LEFT,
        wheel: [0.0, -1.0],
        wheel_at: Some(list),
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    assert_eq!(u.core.window_at(list), Some((1, 1)), "the click raised the rear window over the list");
    assert!(u.core.scroll_of((1, 2)).1 > 0.0, "the list scrolled: {:?}", u.core.scroll_of((1, 2)));
}

/// The output names the newest input it answers: the renderer knows a press it handed in was ticked.
#[test]
fn the_output_says_the_newest_input_it_answers() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input { serial: 7, ..Input::default() });
    assert_eq!(u.core.output().seen, 7);
    u.tick(&Input { serial: 9, pressed: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.output().seen, 9);
}

#[test]
fn a_canvas_is_told_the_pointers_moves_over_it_and_its_leaving() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 1, {"size": {"width": 200, "height": 100}}],
        ["create", 2, "Canvas", {"style": 1, "onPointer": true}], ["insert", 1, 2, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.core.take_events();
    let r = u.core.hit((1, 2)).unwrap().rect;
    let at = |dx: f32| Input { pointer: [r[0] + dx, r[1] + 10.0], flags: flag::POINTER_IN, ..Input::default() };
    let kinds = |u: &mut Ui| -> Vec<&'static str> {
        u.core
            .take_events()
            .into_iter()
            .filter(|e| e.node == 2)
            .filter_map(|e| match e.payload {
                Payload::Pointer(_, _, k) => Some(k),
                _ => None,
            })
            .collect()
    };
    u.tick(&at(10.0));
    assert_eq!(kinds(&mut u), ["move"]);
    u.tick(&at(10.0));
    assert!(kinds(&mut u).is_empty(), "no move while the pointer stays");
    u.tick(&at(30.0));
    assert_eq!(kinds(&mut u), ["move"]);
    u.tick(&Input { released: button::LEFT, ..at(30.0) });
    assert_eq!(kinds(&mut u), ["up"]);
    u.tick(&Input { pointer: [1900.0, 1000.0], flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(kinds(&mut u), ["leave"]);
    u.tick(&at(30.0));
    assert_eq!(kinds(&mut u), ["move"]);
    u.tick(&Input { pointer: [r[0] + 30.0, r[1] + 10.0], ..Input::default() });
    assert_eq!(kinds(&mut u), ["leave"], "the pointer out of the picture");
}

#[test]
fn a_windows_close_on_action_closes_it_only_while_it_has_the_focus() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "onClose": true, "closeOn": "toggle"}],
        ["create", 2, "Pressable", {"onPress": true}], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().0, Some((1, 1)));
    u.core.take_events();
    let close_on = |a: &str| Msg::CloseOn { mod_serial: 1, action: Arc::from(a) };
    u.core.apply(close_on("other"));
    u.core.apply(Msg::CloseOn { mod_serial: 2, action: Arc::from("toggle") });
    u.tick(&Input::default());
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Close), "another action, another mod's: no close");
    assert_eq!(u.core.focused().0, Some((1, 1)));
    u.core.apply(close_on("toggle"));
    u.tick(&Input::default());
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close));
    assert_eq!(u.core.focused().0, None, "the game has the input back");
}

/// The host's hint bar ends the hosted page's room at its top while it shows (keys and pad), eased with its slide: a
/// focused row and the next are kept above it, never under it; the pointer's mode gives the room back.
#[test]
fn the_hint_bar_shrinks_the_hosted_pages_room_and_the_focus_stays_clear_of_it() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["style", 1, {"flexDirection": "column", "size": {"width": "100%", "height": "100%"}}]),
        json!(["style", 2, {"flexGrow": 1, "minSize": {"height": 0}}]),
        json!(["style", 3, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["create", 1, "Box", {"style": 1}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..20 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 3}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "settings", null]));
    u.commit(Value::Array(b));
    let bar = 80.0;
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: None,
        hint_bar: bar,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = |nav, dt, pointer: [f32; 2]| Input {
        flags: flag::MENU_OPEN | flag::HOSTED,
        host: host.clone(),
        nav,
        dt,
        pointer,
        ..Input::default()
    };
    for _ in 0..4 {
        u.tick(&menu(0, 0.0, [0.0; 2]));
    }
    // (nothing focused: the bar has nothing to say, the page keeps its room)
    u.core.set_focus(None);
    for _ in 0..10 {
        u.tick(&menu(0, 0.05, [0.0; 2]));
    }
    assert!((u.core.layout_of(1, 2).unwrap()[3] - 600.0).abs() < 0.5, "no focus: no bar");
    u.core.set_focus(Some((1, 10)));
    // (the keys' mode, a control focused: the bar slides in over 0.18 s, the room easing with it)
    u.tick(&menu(0, 0.05, [0.0; 2]));
    let mid = u.core.layout_of(1, 2).unwrap()[3];
    assert!(mid < 600.0 && mid > 520.0, "easing: {mid}");
    for _ in 0..20 {
        u.tick(&menu(0, 0.05, [0.0; 2]));
    }
    assert!((u.core.layout_of(1, 2).unwrap()[3] - 520.0).abs() < 0.5, "the room above the bar");
    let bar_top = 700.0 - bar;
    u.tick(&menu(0, 0.05, [0.0; 2]));
    for i in 1..12 {
        u.tick(&menu(navb::DOWN, 0.05, [0.0; 2]));
        for _ in 0..20 {
            u.tick(&menu(0, 0.05, [0.0; 2]));
        }
        assert_eq!(u.core.focused().1, Some((1, 10 + i)));
        let r = u.core.hit((1, 10 + i)).unwrap().rect;
        assert!(r[3] + 60.0 <= bar_top + 0.5, "row {i} and the next above the bar: {r:?}");
    }
    // (the pointer's mode: the bar slides out, the room grows back, the focused row still shown)
    for _ in 0..20 {
        u.tick(&menu(0, 0.05, [400.0, 400.0]));
        u.tick(&menu(0, 0.05, [420.0, 420.0]));
    }
    assert!((u.core.layout_of(1, 2).unwrap()[3] - 600.0).abs() < 0.5, "the room back");
    let r = u.core.hit((1, 21)).unwrap().rect;
    assert!(r[1] >= 100.0 - 0.5 && r[3] <= 700.0 + 0.5, "the focused row in view: {r:?}");
}

/// Compact (`Host::lift`): the hint bar pushes the whole page up as it slides in, eased with it, its room kept; the
/// pointer's mode brings it back down.
#[test]
fn the_hint_bar_pushes_a_lifted_page_up_and_keeps_its_room() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["style", 1, {"flexDirection": "column", "size": {"width": "100%", "height": "100%"}}]),
        json!(["style", 2, {"flexGrow": 1, "minSize": {"height": 0}}]),
        json!(["style", 3, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["create", 1, "Box", {"style": 1}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..20 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 3}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "settings", null]));
    u.commit(Value::Array(b));
    let bar = 80.0;
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        hint_bar: bar,
        lift: true,
        density: 1.0,
        ..Host::default()
    });
    let menu = |dt, pointer: [f32; 2]| Input {
        flags: flag::MENU_OPEN | flag::HOSTED,
        host: host.clone(),
        dt,
        pointer,
        ..Input::default()
    };
    for _ in 0..4 {
        u.tick(&menu(0.0, [0.0; 2]));
    }
    u.core.set_focus(None);
    for _ in 0..10 {
        u.tick(&menu(0.05, [0.0; 2]));
    }
    let top = |u: &mut Ui| u.core.hit((1, 10)).unwrap().rect[1];
    assert!((top(&mut u) - 100.0).abs() < 0.5, "no bar: at its rect");
    u.core.set_focus(Some((1, 10)));
    u.tick(&menu(0.05, [0.0; 2]));
    let mid = top(&mut u);
    assert!(mid < 100.0 && mid > 100.0 - bar, "easing up: {mid}");
    for _ in 0..20 {
        u.tick(&menu(0.05, [0.0; 2]));
    }
    assert!((top(&mut u) - (100.0 - bar)).abs() < 0.5, "pushed up by the bar");
    assert!((u.core.layout_of(1, 2).unwrap()[3] - 600.0).abs() < 0.5, "its room kept");
    for _ in 0..20 {
        u.tick(&menu(0.05, [400.0, 400.0]));
        u.tick(&menu(0.05, [420.0, 420.0]));
    }
    assert!((top(&mut u) - 100.0).abs() < 0.5, "back down");
}

/// A Scroll's scrollbar (the pointer's mode): its thumb dragged 1:1, held off the track, at its ends at most.
#[test]
fn a_scrollbars_thumb_drags_its_scroll_one_to_one() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["create", 1, "Window", {"title": "W"}]),
        json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["style", 2, {"size": {"width": 400, "height": 300}}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..20 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 1}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    let move_to = |u: &mut Ui, p: [f32; 2], pressed: u32| {
        u.tick(&Input { pointer: p, pressed, buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() })
    };
    move_to(&mut u, [5.0, 5.0], 0);
    move_to(&mut u, [9.0, 9.0], 0);
    assert!(u.core.pointer_mode());
    let (thumb, track) = u.core.scrollbar_of((1, 2)).expect("a scrollbar");
    let most = u.core.scroll_most((1, 2));
    // (its track inset from the scroll's top and bottom, the thumb inside it at both ends)
    let view = u.core.hit((1, 2)).unwrap().visible;
    assert!(track[1] >= view[1] + 6.0 && track[3] <= view[3] - 6.0, "inset: {track:?} in {view:?}");
    let (vh, ch) = (view[3] - view[1], view[3] - view[1] + most);
    let end = paint::scrollbar_thumb(view, vh, ch, most, 1.0).unwrap();
    assert!(thumb[1] >= track[1] - 0.01 && (end[3] - track[3]).abs() < 0.01, "the thumb's travel is the track");
    let travel = (track[3] - track[1]) - (thumb[3] - thumb[1]);
    let at = [(thumb[0] + thumb[2]) * 0.5, thumb[1] + 5.0];
    move_to(&mut u, at, button::LEFT);
    let layouts = u.core.work.layouts;
    for dy in [10.0, 50.0, 120.0] {
        move_to(&mut u, [at[0] + 300.0, at[1] + dy], 0);
        let (now, _) = u.core.scroll_of((1, 2));
        assert!((now - dy / travel * most).abs() < 0.5, "{dy}: {now}");
    }
    assert_eq!(u.core.work.layouts, layouts, "the thumb dragged: the page painted again, not laid out");
    move_to(&mut u, [at[0], at[1] + 5000.0], 0);
    assert!((u.core.scroll_of((1, 2)).0 - most).abs() < 0.5, "at its end at most");
}

/// The row highlight is every page's by default: a control beside a label (a row-wise Box, its first child a Text) lights
/// that row in the keys' mode with no focusRow, and none with the pointer.
#[test]
fn a_labelled_rows_control_lights_its_row_by_default() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"flexDirection": "row", "size": {"width": 600, "height": 60}}],
        ["create", 2, "Box", {"style": 1}], ["create", 3, "Text", null], ["text", 3, "Name"],
        ["create", 4, "Pressable", {"onPress": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.core.set_focus(Some((1, 4)));
    u.tick(&Input { nav: navb::LEFT, ..Input::default() });
    assert_eq!(u.core.lit_row(), Some((1, 2)), "the keys: its row");
    u.tick(&Input { pointer: [300.0, 300.0], flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input { pointer: [320.0, 320.0], flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.lit_row(), None, "the pointer: none");
}

/// W, A, S and D move the focus on a hosted page as the arrows do; in a text field they type.
#[test]
fn wasd_are_the_arrows_on_a_hosted_page_but_not_in_a_text_field() {
    let mut u = Ui::new();
    u.commit(json!([["style", 2, {"flexDirection": "column"}], ["create", 1, "Box", {"style": 2}],
        ["style", 1, {"size": {"height": 60}}],
        ["create", 2, "Pressable", {"onPress": true, "style": 1, "autoFocus": true}],
        ["create", 3, "Pressable", {"onPress": true, "style": 1}],
        ["create", 4, "TextInput", {"style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, ..Host::default() });
    let menu =
        |keys: Vec<u16>| Input { flags: flag::MENU_OPEN | flag::HOSTED, host: host.clone(), keys, ..Input::default() };
    u.tick(&menu(vec![]));
    u.tick(&menu(vec![]));
    u.core.set_focus(Some((1, 2)));
    u.tick(&menu(vec![0x53]));
    assert_eq!(u.core.focused().1, Some((1, 3)), "S: down");
    u.tick(&menu(vec![0x57]));
    assert_eq!(u.core.focused().1, Some((1, 2)), "W: up");
    u.tick(&menu(vec![0x20]));
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press), "Space: pressed, as Enter");
    u.core.set_focus(Some((1, 4)));
    u.tick(&Input { nav: navb::CONFIRM, ..menu(vec![]) });
    assert!(u.core.editor.is_some(), "typing into it");
    u.tick(&menu(vec![0x57]));
    assert_eq!(u.core.focused().1, Some((1, 4)), "typing: W is a letter");
}

/// A hosted page's moves and tab keys are at W A S D Q R's places on the Keyboard layout's keyboard (the input's
/// `places`): on AZERTY Z Q S D move and A R change the tab, and W is a letter; with none given, the US letters.
#[test]
fn a_hosted_pages_keys_are_at_the_keyboard_layouts_places() {
    let u = Ui::new();
    let hosted = Some((1, 1));
    let nav = |k: u16, places: [u16; 6]| {
        u.core.menu_keys(&Input { keys: vec![k], places, ..Input::default() }, hosted).map_or(0, |i| i.nav)
    };
    let azerty = [0x5A, 0x51, 0x53, 0x44, 0x41, 0x52];
    assert_eq!(nav(0x5A, azerty), navb::UP, "Z: up");
    assert_eq!(nav(0x51, azerty), navb::LEFT, "Q: left");
    assert_eq!(nav(0x53, azerty), navb::DOWN, "S: down");
    assert_eq!(nav(0x44, azerty), navb::RIGHT, "D: right");
    assert_eq!(nav(0x41, azerty), navb::TAB_PREV, "A: the previous tab");
    assert_eq!(nav(0x52, azerty), navb::TAB_NEXT, "R: the next tab");
    assert_eq!(nav(0x57, azerty), 0, "W: nothing on AZERTY");
    assert_eq!(nav(0x20, azerty), navb::CONFIRM, "Space");
    let dvorak = [0xBC, 0x41, 0x4F, 0x45, 0xDE, 0x50];
    assert_eq!(nav(0xBC, dvorak), navb::UP, "Dvorak's comma: up");
    assert_eq!(nav(0x45, dvorak), navb::RIGHT, "Dvorak's E: right");
    assert_eq!(nav(0x50, dvorak), navb::TAB_NEXT, "Dvorak's P, at R's place: the next tab");
    assert_eq!(nav(0x52, dvorak), 0, "Dvorak's R: no tab key");
    assert_eq!(nav(0x57, [0; 6]), navb::UP, "none given: W");
    assert_eq!(nav(0x41, [0; 6]), navb::LEFT, "none given: A");
    // (a popped-out window's held keys go through the same places: its repeats' moves)
    assert_eq!(u.core.menu_key_nav(0x5A, true, azerty), navb::UP, "a held Z repeats up on AZERTY");
    assert_eq!(u.core.menu_key_nav(0x57, true, azerty), 0, "a held W repeats nothing on AZERTY");
    assert_eq!(u.core.menu_key_nav(0x57, true, [0; 6]), navb::UP, "a held W repeats up with none given");
}

/// The tab keys' caps (the keys' Tabs prompt, a hosted page's banner) name the keys that change tabs on the Keyboard
/// layout's keyboard: AZERTY's A, not the Q that moves left there.
#[test]
fn the_tab_keys_caps_name_the_keyboard_layouts_keys() {
    let mut u = Ui::new();
    assert_eq!(u.core.tab_keys, "Q R", "none given: a US keyboard's");
    let azerty = [0x5A, 0x51, 0x53, 0x44, 0x41, 0x52];
    let _ = u.core.tick(&Input { places: azerty, ..Input::default() }, 1280, 720);
    assert_eq!(u.core.tab_keys, "A R");
    assert_eq!(crate::paint::prompt_text(crate::ops::Action::Tabs, None, &u.core.tab_keys, 0), "A R");
    assert_eq!(crate::paint::prompt_text(crate::ops::Action::Tabs, None, &u.core.tab_keys, 1), "LB RB", "a pad's");
    assert_eq!(tab_keys([0xBC, 0x41, 0x4F, 0x45, 0xDE, 0x50]), "' P", "Dvorak");
    let _ = u.core.tick(&Input::default(), 1280, 720);
    assert_eq!(u.core.tab_keys, "Q R", "back to US's places: named again");
}

/// A text field disabled while it is typed into (a SettingRow's row locking) stops taking the keys: the edit ends,
/// and the field shows its value again, not what was typed.
#[test]
fn a_text_field_disabled_while_typed_into_ends_its_edit() {
    let mut u = Ui::new();
    u.commit(json!([["style", 2, {"flexDirection": "column"}], ["create", 1, "Box", {"style": 2}],
        ["style", 1, {"size": {"height": 60}}],
        ["create", 4, "TextInput", {"style": 1, "value": "kept", "onChange": true}],
        ["insert", 1, 4, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, ..Host::default() });
    let menu =
        |keys: Vec<u16>| Input { flags: flag::MENU_OPEN | flag::HOSTED, host: host.clone(), keys, ..Input::default() };
    u.tick(&menu(vec![]));
    u.core.set_focus(Some((1, 4)));
    u.tick(&Input { nav: navb::CONFIRM, ..menu(vec![]) });
    assert!(u.core.editor.is_some(), "typing into it");
    u.commit(json!([["set", 4, {"disabled": true}]]));
    u.tick(&menu(vec![]));
    assert!(u.core.editor.is_none(), "its edit ended as it was disabled");
}

/// Whether the frame draws the focus's edge (`focus`, the theme's colour of it) round `r`.
fn edged(f: &Frame, focus: [f32; 4], r: [f32; 4]) -> bool {
    f.list.quads.iter().any(|q| {
        q.border[0] > 0.0
            && (0..3).all(|i| (q.border_color[i] - focus[i] * q.border_color[3] / focus[3].max(1e-3)).abs() < 0.02)
            && (0..4).all(|i| (q.rect[i] - r[i]).abs() < 0.5)
    })
}

/// One highlight, by the input's mode: with the keys and the pad the focus lights its whole row (a focusRow Box);
/// with the pointer neither the row nor its control is lit.
#[test]
fn the_keys_light_the_whole_row_and_the_pointer_lights_neither_box() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"flexDirection": "row", "size": {"width": 600, "height": 60}}],
        ["style", 2, {"size": {"width": 100, "height": 40}}],
        ["create", 2, "Box", {"style": 1, "focusRow": true}], ["create", 3, "Text", null], ["text", 3, "Name"],
        ["create", 4, "Pressable", {"onPress": true, "style": 2}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    let f = u.tick(&Input::default()).unwrap();
    let focus = u.core.color("$focus").unwrap();
    let edged = |f: &Frame, r: [f32; 4]| edged(f, focus, r);
    let row = u.core.layout_of(1, 2).unwrap();
    let row = [row[0], row[1], row[0] + row[2], row[1] + row[3]];
    let ctl = u.core.hit((1, 4)).unwrap().rect;
    assert_eq!(u.core.focused().1, Some((1, 4)));
    assert!(edged(&f, row) && !edged(&f, ctl), "keys: the row lit, not the control alone, in the window's first frame");
    assert!(u.tick(&Input { nav: navb::LEFT, ..Input::default() }).is_none(), "and nothing to draw again");
    let at = [(ctl[0] + ctl[2]) * 0.5, (ctl[1] + ctl[3]) * 0.5];
    let f = u.tick(&Input { pointer: at, flags: flag::POINTER_IN, ..Input::default() }).unwrap();
    assert!(u.core.pointer_mode());
    assert!(!edged(&f, ctl) && !edged(&f, row), "pointer: no highlight");
}

#[test]
fn the_fallback_page_is_hosted_in_the_mods_place_while_it_has_one() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["mount", 1, "settings", null]]));
    let fallback = |b: Value| {
        let mut sh = Shadow::default();
        let changes = sh.commit(&b, ALL, &|_| Ok(())).expect("kept");
        Msg::Batch { mod_serial: 2, id: Arc::from("engine:fb"), name: Arc::from("fb"), changes }
    };
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: Some("engine:fb".into()),
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = Input { flags: flag::MENU_OPEN | flag::HOSTED, host, ..Input::default() };
    u.tick(&menu);
    assert_eq!(u.core.hosted.map(|h| h.0), Some((1, 1)), "no fallback page: the mod's");
    u.core.apply(fallback(json!([["create", 5, "Box", null], ["mount", 5, "settings", null]])));
    u.tick(&menu);
    assert_eq!(u.core.hosted.map(|h| h.0), Some((2, 5)), "the fallback's, first");
    u.core.apply(fallback(json!([["reset"]])));
    u.tick(&menu);
    assert_eq!(u.core.hosted.map(|h| h.0), Some((1, 1)), "taken down: the mod's again");
}

#[test]
fn an_unhosted_screen_shows_only_in_a_tick_that_hosts_no_page() {
    let mut u = Ui::new();
    let mut sh = Shadow::default();
    let mut changes = sh.commit(&json!([["create", 4, "Box", null]]), ALL, &|_| Ok(())).expect("kept");
    changes.push(Change::Mount(4, Surface::Screen));
    u.core.apply(Msg::Batch { mod_serial: 3, id: Arc::from("engine:line"), name: Arc::from("line"), changes });
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: Some("engine:line".into()),
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = Input { flags: flag::MENU_OPEN | flag::HOSTED, host, ..Input::default() };
    u.tick(&menu);
    assert!(u.core.hosted.is_none() && u.core.roots.contains_key(&(3, 4)), "no page: the screen shows");
    u.commit(json!([["create", 1, "Box", null], ["mount", 1, "settings", null]]));
    u.tick(&menu);
    assert_eq!(u.core.hosted.map(|h| h.0), Some((1, 1)));
    assert!(!u.core.roots.contains_key(&(3, 4)), "the page hosted in this tick: the screen is not drawn over it");
    u.commit(json!([["reset"]]));
    u.tick(&menu);
    assert!(u.core.hosted.is_none() && u.core.roots.contains_key(&(3, 4)), "the page gone: the screen again");
}

// ---- animation (crate::anim): stepped by the presents' dt, no batch a frame ----

fn at(dt: f32) -> Input {
    Input { dt, ..Input::default() }
}

fn opacity(u: &Ui, id: u32) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    let o = u.core.look_of(1, id).expect("laid out")["opacity"].as_f64().unwrap() as f32;
    o
}

#[test]
fn a_transition_eases_a_style_change_painting_again_without_laying_out() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 100, "height": 40}, "background": "#ffffff",
            "transition": {"opacity": {"duration": 1, "easing": "linear"}}}],
        ["style", 2, {"opacity": 0}],
        ["create", 1, "Box", {"style": [1]}], ["mount", 1, "hud", null]]));
    u.tick(&at(0.0));
    assert_eq!(opacity(&u, 1), 1.0, "first shown: no transition");
    u.commit(json!([["set", 1, {"style": [1, 2]}]]));
    u.tick(&at(0.0));
    let (layouts, paints) = (u.core.work.layouts, u.core.work.paints);
    assert!(u.core.output().flags & out::ANIMATING != 0, "it asks for the next present");
    assert!(u.tick(&at(0.5)).is_some());
    assert!((opacity(&u, 1) - 0.5).abs() < 1e-3, "{}", opacity(&u, 1));
    assert_eq!((u.core.work.layouts, u.core.work.paints), (layouts, paints + 1), "painted again, not laid out");
    u.tick(&at(0.6));
    assert_eq!(opacity(&u, 1), 0.0);
    assert!(u.core.output().flags & out::ANIMATING == 0, "over");
    assert!(u.tick(&at(0.1)).is_none(), "idle again");
}

#[test]
fn a_size_transition_lays_out_each_step() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 100, "height": 40}, "transition": {"size": {"duration": 1, "easing": "linear"}}}],
        ["style", 2, {"size": {"width": 300}}],
        ["create", 1, "Box", {"style": [1]}], ["mount", 1, "hud", null]]));
    u.tick(&at(0.0));
    u.commit(json!([["set", 1, {"style": [1, 2]}]]));
    u.tick(&at(0.0));
    assert_eq!(u.core.layout_of(1, 1).unwrap()[2], 100.0, "laid out where it eases from");
    u.tick(&at(0.5));
    let w = u.core.layout_of(1, 1).unwrap()[2];
    assert!((w - 200.0).abs() < 1.0, "{w}");
    assert_eq!(u.core.layout_of(1, 1).unwrap()[3], 40.0);
    u.tick(&at(1.0));
    assert_eq!(u.core.layout_of(1, 1).unwrap()[2], 300.0);
}

#[test]
fn an_enter_plays_as_a_root_first_shows_and_an_exit_as_it_goes() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 100, "height": 40}, "background": "#ffffff",
            "enter": {"opacity": 0, "translate": {"y": -20}, "duration": 1, "easing": "linear"},
            "exit": {"opacity": 0, "scale": 0.5, "duration": 2, "easing": "linear"}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null]]));
    u.tick(&at(0.0));
    assert_eq!(opacity(&u, 1), 0.0);
    u.tick(&at(0.25));
    let l = u.core.look_of(1, 1).unwrap();
    assert!((opacity(&u, 1) - 0.25).abs() < 1e-3);
    assert!((l["translate"][1].as_f64().unwrap() + 15.0).abs() < 1e-3, "{l}");
    let f = u.tick(&at(0.25)).unwrap();
    let q = f.list.quads[0];
    assert!((q.rect[1] - (32.0 - 10.0)).abs() < 0.01, "moved up by what is left of the enter's move: {:?}", q.rect);
    assert!((q.color[3] - 0.5).abs() < 1e-3);
    u.tick(&at(1.0));
    assert_eq!(opacity(&u, 1), 1.0);
    // (unmounted and removed: gone from the mod's tree at once, its exit drawn from its last list)
    u.commit(json!([["unmount", 1], ["remove", 1]]));
    let f = u.tick(&at(0.0)).unwrap();
    assert_eq!(f.roots.len(), 1, "its exit's group");
    assert!(u.core.tree().as_array().unwrap().is_empty());
    let f = u.tick(&at(1.0)).unwrap();
    let q = f.list.quads[0];
    assert!((q.color[3] - 0.5).abs() < 1e-3, "half faded: {:?}", q.color);
    assert!(((q.rect[2] - q.rect[0]) - 75.0).abs() < 0.01, "scaled about its middle: {:?}", q.rect);
    let l = u.core.look_of(1, 1).expect("a test sees it leave");
    assert_eq!(l["leaving"], true);
    assert!((l["opacity"].as_f64().unwrap() - 0.5).abs() < 1e-3);
    assert!(u.core.output().flags & out::ANIMATING != 0);
    let f = u.tick(&at(1.0)).unwrap();
    assert!(f.roots.is_empty() && f.list.quads.is_empty(), "over");
    assert!(u.core.look_of(1, 1).is_none());
    assert!(u.tick(&at(1.0)).is_none());
}

#[test]
fn a_root_with_no_exit_goes_at_once() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 10, "height": 10}, "background": "#ffffff"}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null]]));
    u.tick(&at(0.0));
    u.commit(json!([["remove", 1]]));
    assert!(u.tick(&at(0.0)).unwrap().roots.is_empty());
}

#[test]
fn a_mount_for_seconds_plays_its_exit_and_tells_its_mod() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 100, "height": 40}, "background": "#ffffff",
            "exit": {"opacity": 0, "duration": 1, "easing": "linear"}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null], ["lifetime", 1, 3]]));
    u.tick(&at(0.0));
    for _ in 0..29 {
        u.tick(&at(0.1));
    }
    assert!(u.core.take_events().is_empty(), "2.9 s: still shown");
    assert_eq!(opacity(&u, 1), 1.0);
    u.tick(&at(0.1));
    let ev = u.core.take_events();
    assert_eq!((ev.len(), ev[0].node, ev[0].kind), (1, 1, Ev::Expire), "its mod hears its time ran out");
    assert_eq!(u.core.tree()[0]["closed"], true, "not shown, though its mod has it till it unmounts it");
    u.tick(&at(0.5));
    assert!((opacity(&u, 1) - 0.5).abs() < 1e-3, "fading");
    // (the reconciler unmounts it: the exit already playing goes on, not again)
    u.commit(json!([["unmount", 1], ["remove", 1]]));
    let f = u.tick(&at(0.0)).unwrap();
    assert_eq!(f.roots.len(), 1);
    u.tick(&at(0.5));
    assert!(u.core.look_of(1, 1).is_none(), "gone at 4 s");
}

#[test]
fn a_lifetime_is_a_mounted_roots() {
    let mut s = Shadow::default();
    let e = s.commit(&json!([["create", 1, "Box", null], ["lifetime", 1, 3]]), ALL, &|_| Ok(())).unwrap_err();
    assert!(e.to_string().contains("not mounted"), "{e}");
}

#[test]
fn translate_and_scale_move_a_node_and_its_children_as_painted() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 100, "height": 100}, "translate": {"x": 50}, "scale": 2}],
        ["style", 2, {"size": {"width": 10, "height": 10}, "background": "#ffffff"}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Box", {"style": 2}], ["insert", 1, 2, 0],
        ["mount", 1, "hud", {"region": "top-left", "margin": 0}]]));
    let f = u.tick(&at(0.0)).unwrap();
    // (the child at 0..10 of the box, scaled 2 about the box's middle (50, 50), then 50 across)
    assert_eq!(f.list.quads[0].rect, [0.0, -50.0, 20.0, -30.0]);
    assert_eq!(u.core.layout_of(1, 2).unwrap()[..2], [0.0, 0.0], "its place in the layout kept");
}

#[test]
fn a_click_beside_a_banner_dialog_button_does_not_press_it() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 2, {"flexDirection": "column"}],
        ["create", 1, "Box", {"banner": true, "style": 2}],
        ["style", 1, {"alignSelf": "end", "size": {"width": 360, "height": 48}}],
        ["create", 2, "Pressable", {"style": 1, "onPress": true, "focusKey": "@no", "autoFocus": true}],
        ["create", 3, "Pressable", {"style": 1, "onPress": true, "focusKey": "@yes"}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "settings", null]
    ]));
    for compact in [false, true] {
        let input = menu_input(compact, 0);
        u.tick(&input);
        let quit = u.core.hit((1, 3)).unwrap().visible;
        let p = middle(quit);
        let beside = [quit[0] - 60.0, p[1]];
        assert!(inside(u.core.window_frame((1, 1)).unwrap(), beside));
        assert!(u.core.top_hit((1, 1), beside, &Hit::pointer_target).is_none());
        click(&mut u, &input, beside);
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press), "blank space pressed a button");
        click(&mut u, &input, p);
        assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
    }
}

#[test]
fn a_click_on_a_rows_name_focuses_its_control() {
    // (a Field: its label, then its control on the same line. The label is no control: a click on it focuses the
    // control beside it, as an HTML label's does; the Insert menu's rows are Fields)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"flexDirection": "row", "size": {"width": 600, "height": 40}}], ["style", 2, {"size": {"width": 200}}],
        ["create", 2, "Box", {"style": 1}], ["create", 3, "Text", {"style": 2}], ["text", 3, "Sharpness"],
        ["create", 4, "Slider", {"min": 0, "max": 10, "step": 1, "value": 5, "onChange": true, "style": 2}],
        ["create", 5, "Pressable", {"onPress": true, "autoFocus": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["insert", 1, 5, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let field = u.core.hit((1, 4)).unwrap().rect;
    assert_eq!(u.core.focused().1, Some((1, 5)), "its autoFocus control first");
    let p = [field[0] - 100.0, (field[1] + field[3]) * 0.5]; // (on the name, left of the slider)
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: p, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 4)), "the name's control focused");
    assert!(!u.core.take_events().iter().any(|e| e.node == 4 && e.kind == Ev::Change), "focused only, not changed");
}

/// A Slider's drag is exact: the thumb's centre under the pointer at every point, the ends too, and off the track
/// the drag still holds (clamped); a press beside the thumb jumps it there.
#[test]
fn a_slider_drag_keeps_the_thumbs_centre_under_the_pointer() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 2, {"size": {"width": 600, "height": 60}}],
        ["create", 4, "Slider", {"min": 0, "max": 1000, "step": 0.001, "value": 500, "onChange": true, "style": 2}],
        ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let r = u.core.hit((1, 4)).unwrap().rect;
    let y = (r[1] + r[3]) * 0.5;
    let props = u.core.mods.get(&1).and_then(|d| d.nodes.get(&4)).map(|n| Arc::clone(&n.props)).unwrap();
    let thumb = |u: &Ui| {
        let v = u.core.widgets.pending.get(&(1, 4)).copied().unwrap_or(props.value);
        let t = paint::slider_track(r, paint::slider_text(&props, v).is_some(), false);
        #[allow(clippy::cast_possible_truncation)]
        let share = (v / 1000.0) as f32;
        (t, t[0] + (t[1] - t[0]) * share)
    };
    let (t, _) = thumb(&u);
    let x0 = t[0] + 40.0;
    u.tick(&Input {
        pointer: [x0, y],
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    assert!((thumb(&u).1 - x0).abs() < 1.0, "a press beside it: the thumb jumps under the pointer");
    for x in [t[0], t[0] + 1.0, (t[0] + t[1]) * 0.5, t[1] - 3.0, t[1], t[0] + 123.4] {
        u.tick(&Input { pointer: [x, y], buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
        assert!((thumb(&u).1 - x).abs() < 1.0, "at {x}: the thumb at {}", thumb(&u).1);
    }
    // (off the track and off the control: held, at its end)
    u.tick(&Input {
        pointer: [r[2] + 200.0, y + 300.0],
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    assert!((thumb(&u).1 - t[1]).abs() < 1.0, "past the end: at its end");
}

#[test]
fn a_control_gone_from_an_open_window_gives_the_focus_to_its_autofocus_one() {
    // (the Insert menu's restart question: the page's rows swapped for its two buttons in the same hosted page)
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 2)));
    u.commit(json!([["remove", 2], ["remove", 3], ["remove", 4],
        ["create", 6, "Pressable", {"onPress": true}], ["create", 7, "Pressable", {"onPress": true, "autoFocus": true}],
        ["insert", 1, 6, 0], ["insert", 1, 7, 0]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 7)), "the autoFocus control");
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert!(u.core.take_events().iter().any(|e| e.node == 7 && e.kind == Ev::Press), "Enter presses it");
}

#[test]
fn a_tab_switched_from_a_row_focuses_the_new_pages_first_row() {
    // (the Insert menu: E on a row switches the tab; the row goes with its page, and the focus lands on the new page's
    // first row, not nowhere; on the tab strip it stays there)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Tabs", {"titles": ["Video", "Audio"], "selected": 0}],
        ["create", 3, "Pressable", {"onPress": true, "autoFocus": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 3)), "a row of Video");
    u.commit(json!([["set", 2, {"selected": 1}], ["remove", 3], ["create", 4, "Pressable", {"onPress": true}],
        ["create", 5, "Pressable", {"onPress": true}], ["insert", 1, 4, 0], ["insert", 1, 5, 0]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 4)), "Audio's first row");
    u.tick(&Input { nav: navb::UP, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 2)), "up to the strip");
    u.commit(json!([["set", 2, {"selected": 0}], ["remove", 4], ["remove", 5],
        ["create", 6, "Pressable", {"onPress": true}], ["insert", 1, 6, 0]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 2)), "on the strip: it stays there");
}

#[test]
fn a_trees_going_makes_a_frame_without_it() {
    // (the start-up screen and the menu's frame end with `Msg::Gone`; with nothing else changing, the renderer was
    // given the last frame, theirs still in it, again)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Text", null], ["insert", 1, 2, 0],
        ["text", 2, "Hello"], ["mount", 1, "hud", {"region": "top-left"}]]));
    let idle = Input::default();
    assert!(!u.tick(&idle).expect("the first frame").list.batches.is_empty());
    u.core.apply(Msg::Gone(1));
    let f = u.tick(&idle).expect("a frame for the tree gone");
    assert!(f.list.batches.is_empty(), "nothing of it drawn");
    assert!(u.tick(&idle).is_none(), "then idle");
}

#[test]
fn an_autofocus_list_drawn_after_the_window_opened_takes_the_focus() {
    // (the mod inspector: its window's first controls drawn in one flush, its table, a List with autoFocus, in the next
    // (a render slice cut short); the table takes the focus from the first control, as it would have had it come first)
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 2)), "the first control, none asking");
    u.commit(json!([["style", 2, {"size": {"height": 200}}],
        ["create", 9, "List", {"count": 3, "itemSize": 40, "style": 2, "onChange": true, "autoFocus": true}],
        ["insert", 1, 9, 3]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 9)), "the autoFocus List");
}

/// A box's shadow is one SHADOW quad: the box moved by its offset and grown by its spread, its blur's sigma half the
/// blur, its corners the box's; drawn (the reference, as the renderer's shader) as the Gaussian in closed form: whole
/// inside, half at its edge, nothing three sigma past it.
#[test]
fn a_box_shadow_is_one_quad_of_the_blurred_shape() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 100, "height": 40}, "background": "#ffffff", "borderRadius": 8,
            "boxShadow": {"x": 4, "y": 6, "blur": 20, "spread": 2, "color": "#00000080"}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null]]));
    let f = u.tick(&Input::default()).unwrap();
    let b = u.core.layout_of(1, 1).unwrap();
    let q = f.list.quads[0];
    assert_eq!(q.kind, crate::draw::quad::SHADOW);
    let want = [b[0] + 4.0 - 2.0, b[1] + 6.0 - 2.0, b[0] + b[2] + 4.0 + 2.0, b[1] + b[3] + 6.0 + 2.0];
    for k in 0..4 {
        assert!((q.rect[k] - want[k]).abs() < 0.01, "{:?} against {want:?}", q.rect);
    }
    assert!((q.blur - 10.0).abs() < 1e-3, "sigma: half the blur");
    assert_eq!(q.radii, [8.0; 4]);
    assert!((q.color[3] - 128.0 / 255.0).abs() < 0.01);
    #[cfg(feature = "reference")]
    {
        let mid = [(q.rect[0] + q.rect[2]) * 0.5, (q.rect[1] + q.rect[3]) * 0.5];
        let wide = [q.rect[0] - 200.0, q.rect[1] - 200.0, q.rect[2] + 200.0, q.rect[3] + 200.0];
        assert!(crate::reference::shadow(wide, mid, q.blur, 8.0) > 0.99);
        let edge = crate::reference::shadow(q.rect, [mid[0], q.rect[1]], q.blur, 8.0);
        assert!((edge - 0.5).abs() < 0.15, "half at the edge: {edge}");
        assert!(crate::reference::shadow(q.rect, [mid[0], q.rect[1] - 3.0 * q.blur - 1.0], q.blur, 8.0) < 0.01);
    }
}

/// Tabs with a control on each panel, in a window with the focus: (its Tabs is node 2, the panels' controls 10 and 20).
fn tabbed(u: &mut Ui) {
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Tabs", {"titles": ["A", "B"], "onChange": true}],
        ["create", 3, "Box", null], ["create", 4, "Box", null],
        ["style", 1, {"size": {"width": 200, "height": 60}}],
        ["create", 10, "Pressable", {"onPress": true, "style": 1}], ["create", 20, "Pressable", {"onPress": true, "style": 1}],
        ["create", 21, "Pressable", {"onPress": true, "style": 1}],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 3, 10, 0], ["insert", 4, 20, 0],
        ["insert", 4, 21, 0], ["mount", 1, "window", {"focus": true}]]));
}

#[test]
fn a_tab_switched_to_gives_the_focus_to_its_first_control_not_the_tabs() {
    let mut u = Ui::new();
    tabbed(&mut u);
    u.tick(&Input::default());
    u.tick(&Input::default());
    // (Right on the tab bar: the next tab, the focus staying on the bar; Down: that tab's first control)
    u.core.set_focus(Some((1, 2)));
    u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 2)), "still the tab bar");
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 20)), "B's first control");
    u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 21)));
    u.tick(&Input { nav: navb::TAB_NEXT, ..Input::default() });
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 10)), "A's first control");
}

/// A click shows no focus ring, in the very frame it lands, as `:focus-visible`: the click is the pointer's mode at
/// once, the ring the keys' and the pad's alone (the ring flashed on a clicked tab for a frame).
#[test]
fn a_click_in_the_keys_mode_draws_no_focus_ring_in_its_frame() {
    let mut u = Ui::new();
    tabbed(&mut u);
    u.tick(&Input::default());
    u.core.set_focus(Some((1, 2)));
    let focus = u.core.color("$focus").unwrap();
    let rings = |f: &crate::core::Frame| {
        f.list
            .quads
            .iter()
            .filter(|q| q.border[0] > 0.0 && (0..4).all(|i| (q.border_color[i] - focus[i]).abs() < 1e-3))
            .count()
    };
    let f = u.tick(&Input { nav: navb::RIGHT, ..Input::default() }).unwrap();
    assert!(!u.core.pointer_mode());
    assert!(rings(&f) > 0, "the keys' mode: the tab bar's ring shows");
    let r = u.core.hit((1, 2)).unwrap().rect;
    let at = [r[0] + 12.0, r[1] + 6.0];
    let f = u.tick(&Input { pointer: at, pressed: button::LEFT, flags: flag::POINTER_IN, ..Input::default() }).unwrap();
    assert!(u.core.pointer_mode(), "the click: the pointer's mode");
    assert_eq!(rings(&f), 0, "no ring in the click's frame");
    if let Some(f) = u.tick(&Input { pointer: at, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() })
    {
        assert_eq!(rings(&f), 0, "nor after");
    }
}

#[test]
fn the_focus_scrolls_into_view_eased_and_a_held_pad_retargets() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["create", 1, "Window", {"title": "W"}]),
        json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["style", 2, {"size": {"height": 130}}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..8 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 1}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    let (now, to) = u.core.scroll_of((1, 2));
    assert!(to > now, "it eases to where the third row shows: {now} to {to}");
    let first = to;
    // (a held pad's next repeat, before it got there: the target moves on, from where it was going)
    u.tick(&Input { nav: navb::DOWN, dt: 0.03, ..Input::default() });
    let (mid, to) = u.core.scroll_of((1, 2));
    assert!(to > first && mid > now && mid < to, "{now} {mid} {first} {to}");
    let row = u.core.hit((1, 13)).unwrap().rect;
    u.tick(&Input { dt: 1.0, ..Input::default() });
    let (end, _) = u.core.scroll_of((1, 2));
    assert!((end - to).abs() < 1e-3, "there: {end} {to}");
    assert!(u.core.output().flags & out::ANIMATING == 0, "nothing eases now");
    let v = u.core.hit((1, 13)).unwrap().visible;
    assert!(v[3] > v[1] && (v[3] - v[1] - (row[3] - row[1])).abs() < 1.0, "the fourth row wholly in view");
}

#[test]
fn the_pointer_hovers_a_control_and_leaves_it_and_the_focus_stays() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    let r = u.core.hit((1, 3)).unwrap().rect;
    let over = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.tick(&Input { pointer: over, flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.hovered(), Some((1, 3)));
    assert_eq!(u.core.focused().1, Some((1, 2)), "hover is not the focus (HOVER_FOCUSES off)");
    assert!(u.core.pointer_mode());
    u.tick(&Input { pointer: [1900.0, 1070.0], flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.hovered(), None);
    u.tick(&Input { pointer: [1900.0, 1070.0], nav: navb::DOWN, ..Input::default() });
    assert!(!u.core.pointer_mode(), "a key: the keys' look again");
}

/// A dropdown shows up to POPUP_ROWS options at once where they fit, flipping up when there is more room above.
#[test]
fn a_dropdown_shows_up_to_eleven_rows_where_they_fit() {
    let (r, row) = crate::widgets::popup_rect([100.0, 100.0, 500.0, 160.0], 30, [0.0, 0.0, 1920.0, 1080.0], 1.0);
    assert!((r[3] - r[1] - 11.0 * row).abs() < 0.5, "eleven rows under it: {r:?}");
    let (r, _) = crate::widgets::popup_rect([100.0, 900.0, 500.0, 960.0], 30, [0.0, 0.0, 1920.0, 1080.0], 1.0);
    assert!(r[3] <= 900.0 && (r[3] - r[1] - 11.0 * row).abs() < 0.5, "near the bottom: above it, eleven rows: {r:?}");
    let (r, _) = crate::widgets::popup_rect([100.0, 100.0, 500.0, 160.0], 4, [0.0, 0.0, 1920.0, 1080.0], 1.0);
    assert!((r[3] - r[1] - 4.0 * row).abs() < 0.5, "a short list: as long as it is");
}

/// A long dropdown's list scrolls as every Scroll does: its scrollbar (the shared one) dragged 1:1, the wheel's glide.
#[test]
fn a_long_dropdowns_list_has_the_shared_scrollbar_dragged_one_to_one() {
    let mut u = Ui::new();
    let options: Vec<String> = (0..30).map(|i| format!("Option {i}")).collect();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 90, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Choice", {"style": 90, "options": options, "value": 0, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let r = u.core.hit((1, 2)).unwrap().rect;
    let mid = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    let at = |p: [f32; 2], pressed: u32| Input {
        pointer: p,
        pressed,
        buttons: if pressed != 0 { button::LEFT } else { 0 },
        flags: flag::POINTER_IN,
        ..Input::default()
    };
    u.tick(&at(mid, button::LEFT));
    u.tick(&Input { pointer: mid, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    let (_, list, _) = u.core.dropdown().expect("open");
    let all = 30.0 * crate::widgets::POPUP_ROW;
    let view = list[3] - list[1];
    let thumb = paint::scrollbar_thumb(list, view, all, 0.0, 1.0).expect("its scrollbar");
    let track = paint::scrollbar_track(list, 1.0);
    let travel = (track[3] - track[1]) - (thumb[3] - thumb[1]);
    let grab = [(thumb[0] + thumb[2]) * 0.5, thumb[1] + 4.0];
    u.tick(&at(grab, button::LEFT));
    assert!(u.core.dropdown().is_some(), "a press on its scrollbar keeps it open");
    for dy in [20.0, 80.0] {
        u.tick(&Input {
            pointer: [grab[0], grab[1] + dy],
            buttons: button::LEFT,
            flags: flag::POINTER_IN,
            ..Input::default()
        });
        let now = u.core.widgets.popup.unwrap().scroll;
        assert!((now - dy / travel * (all - view)).abs() < 0.5, "{dy}: {now}");
    }
}

#[test]
fn the_output_tells_where_a_click_is_the_uis_its_windows_and_an_open_dropdown_not_a_popped_out_window() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "x": 100, "y": 100, "passInput": true, "popOut": true}],
        ["style", 90, {"size": {"width": 300, "height": 40}}],
        ["create", 2, "Choice", {"style": 90, "options": ["A", "B", "C", "D", "E", "F", "G", "H"], "value": 0, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}],
        ["create", 10, "Window", {"title": "Out", "x": 900, "y": 100, "popOut": true}], ["mount", 10, "window", null],
        ["create", 20, "Box", {"style": 90}], ["mount", 20, "hud", {"region": "top-left"}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    let (w, out_w) = (u.core.window_frame((1, 1)).unwrap(), u.core.window_frame((1, 10)).unwrap());
    let hits = u.core.output().hits;
    assert!(hits.contains(&w) && hits.contains(&out_w), "both windows: {hits:?}");
    assert_eq!(hits.len(), 2, "no HUD root (it never takes a click): {hits:?}");
    // (the second window popped out: its clicks are its own system window's, not the picture's)
    let p = middle(u.core.pop_box((1, 10)).expect("its box"));
    click(&mut u, &can, p);
    let shown = Input {
        popouts: vec![Popout { key: 1 << 32 | 10, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    assert!(u.core.popped_out((1, 10)), "popped out");
    assert_eq!(u.core.output().hits, vec![w], "only the window still in the picture");
    // (a dropdown opened at the window's foot: its list, which may hang past the window, is the UI's too)
    let r = u.core.hit((1, 2)).unwrap().rect;
    let mid = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    let at = |pressed: u32, released: u32| Input {
        pointer: mid,
        pressed,
        buttons: pressed,
        released,
        flags: flag::POINTER_IN | flag::POPOUTS,
        ..shown.clone()
    };
    u.tick(&at(button::LEFT, 0));
    u.tick(&at(0, button::LEFT));
    let (_, list, _) = u.core.dropdown().expect("open");
    let hits = u.core.output().hits;
    assert!(hits.contains(&list), "its list's box: {list:?} in {hits:?}");
    assert!(list[3] > w[3], "the list hangs past its window's foot, for this case: {list:?} {w:?}");
    assert_eq!(hits.len(), 2, "the window and its list: {hits:?}");
}

#[test]
fn a_window_holding_the_input_makes_every_click_the_uis_until_a_click_elsewhere_takes_its_focus_away() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "x": 100, "y": 100}],
        ["style", 90, {"size": {"width": 300, "height": 40}}], ["create", 2, "Box", {"style": 90}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let all = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
    let w = u.core.window_frame((1, 1)).unwrap();
    assert_eq!(u.core.output().hits, vec![w, all], "its frame and the whole picture while it has the input");
    // (a click on the scene, away from it: the UI's, which takes the focus away; then only its frame)
    let away = [w[2] + 200.0, w[3] + 200.0];
    let at = |pressed: u32, released: u32| Input {
        pointer: away,
        pressed,
        buttons: pressed,
        released,
        flags: flag::POINTER_IN,
        ..Input::default()
    };
    u.tick(&at(button::LEFT, 0));
    u.tick(&at(0, button::LEFT));
    assert_eq!(u.core.output().hits, vec![w], "the focus gone: the camera's again outside the window");
    // (a passInput window with the focus leaves the rest of the picture to the game)
    let mut p = Ui::new();
    p.commit(
        json!([["create", 1, "Window", {"title": "P", "passInput": true}], ["mount", 1, "window", {"focus": true}]]),
    );
    p.tick(&Input::default());
    assert_eq!(p.core.output().hits, vec![p.core.window_frame((1, 1)).unwrap()], "passInput: its frame alone");
}

#[test]
fn a_tap_whose_press_and_release_come_in_one_tick_presses_a_button_once() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    let r = u.core.hit((1, 2)).unwrap().rect;
    let mid = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.core.take_events();
    // (a touch tap, or a click between two frames: both edges, no button held)
    u.tick(&Input {
        pointer: mid,
        pressed: button::LEFT,
        released: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    let presses = u.core.take_events().iter().filter(|e| e.node == 2 && e.kind == Ev::Press).count();
    assert_eq!(presses, 1);
}

#[test]
fn a_controller_open_keeps_the_row_lit_when_the_cursor_first_appears() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", {"focusRow": true}],
        ["create", 2, "Pressable", {"onPress": true}], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    u.tick(&Input { pointer: [30.0, 20.0], flags: flag::POINTER_IN, ..Input::default() });
    let mut menu = menu_input(false, 0);
    menu.flags |= flag::PAD;
    u.tick(&menu);
    menu.flags |= flag::POINTER_IN;
    menu.pointer = [600.0, 300.0];
    u.tick(&menu);
    assert_eq!(u.core.lit_row(), Some((1, 1)));
    menu.pointer[0] += 20.0;
    u.tick(&menu);
    assert!(u.core.pointer_mode());
}

#[test]
fn choice_arrows_step_and_only_the_value_opens_the_list() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"flexDirection": "row", "size": {"width": 360, "height": 60}}],
        ["style", 2, {"size": {"width": 50}}], ["style", 3, {"flexGrow": 1}],
        ["create", 2, "Choice", {"style": 1, "options": ["Low", "Medium", "High"], "value": 0, "onChange": true}],
        ["create", 3, "Box", {"style": 2}], ["create", 4, "Text", {"part": "value", "style": 3}],
        ["text", 4, "Low"], ["create", 5, "Box", {"style": 2}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 2, 5, 0],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let [l, t, r, b] = u.core.hit((1, 2)).unwrap().rect;
    let [left, right] = u.core.hit((1, 2)).unwrap().span.unwrap();
    let fill = u.core.color("$hover").unwrap();
    for (start, end) in [(l, left), (left, right), (right, r)] {
        let frame = u.tick(&Core::pointer_input([(start + end) * 0.5, (t + b) * 0.5])).expect("hover repaints");
        let fills: Vec<_> = frame.list.quads.iter().filter(|q| q.color == fill).map(|q| q.rect).collect();
        assert_eq!(fills, [[start, t, end, b]], "only the active part is filled");
        assert!(!frame.list.quads.iter().any(|q| q.rect == [l, t, r, b] && q.border_color[3] > 0.0));
    }
    for (x, expected) in [(l + 10.0, Some(2.0)), (r - 10.0, Some(1.0)), ((l + r) * 0.5, None)] {
        let at = Input { pointer: [x, (t + b) * 0.5], flags: flag::POINTER_IN, ..Input::default() };
        u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at.clone() });
        u.tick(&Input { released: button::LEFT, ..at });
        let events = u.core.take_events();
        let mut changes = events.iter().filter(|e| e.node == 2 && e.kind == Ev::Change);
        assert_eq!(changes.next().map(|e| &e.payload), expected.map(Payload::Number).as_ref());
        assert!(changes.next().is_none());
        assert_eq!(u.core.dropdown().is_some(), expected.is_none());
    }
}

#[test]
fn rtl_choice_tracks_the_transformed_value_and_reverses_mouse_steps() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"direction":"rtl","flexDirection":"row", "size":{"width":300,"height":60}}],
        ["style", 2, {"size":{"width":100}}], ["style", 3, {"size":{"width":100},"translate":{"x":55},"scale":0.8}],
        ["create", 2, "Choice", {"style":1,"options":["One","Two","Three"],"value":0,"onChange":true}],
        ["create", 3, "Box", {"style":2}], ["create", 4, "Text", {"part":"value","style":3}],
        ["text",4,"One"],["create",5,"Box",{"style":2}],
        ["insert",2,3,0],["insert",2,4,0],["insert",2,5,0],["insert",1,2,0],
        ["mount",1,"window",{"focus":true}]]));
    u.tick(&Input::default());
    let h = u.core.hit((1, 2)).unwrap();
    let [l, t, r, b] = h.rect;
    let x = |at: f32| l + (r - l) * at / 300.0;
    let [start, end] = h.span.unwrap();
    assert!((start - x(165.0)).abs() < 1.0 && (end - x(245.0)).abs() < 1.0);
    for (at, expected) in [(15.0, Some(1.0)), (280.0, Some(2.0)), (225.0, None)] {
        let input = Core::pointer_input([x(at), (t + b) * 0.5]);
        u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..input.clone() });
        u.tick(&Input { released: button::LEFT, ..input });
        let events = u.core.take_events();
        let change = events.iter().find(|e| e.node == 2 && e.kind == Ev::Change);
        assert_eq!(change.map(|e| &e.payload), expected.map(Payload::Number).as_ref());
        assert_eq!(u.core.dropdown().is_some(), expected.is_none());
    }
}

#[test]
fn a_button_inside_a_field_keeps_its_hover_style_without_an_outline() {
    let mut u = Ui::new();
    u.commit(json!([["create",1,"Window",{"title":"W"}],["create",2,"Box",{"focusRow":true}],
        ["style",1,{"size":{"width":240,"height":50},"hover":{"background":"$hover"}}],
        ["create",3,"Pressable",{"style":1,"onPress":true}],["insert",2,3,0],["insert",1,2,0],
        ["mount",1,"window",{"focus":true}]]));
    u.tick(&Input::default());
    let mid = u.core.middle_of((1, 3)).unwrap();
    let r = u.core.hit((1, 3)).unwrap().rect;
    let fill = u.core.color("$hover").unwrap();
    let frame = u.tick(&Core::pointer_input(mid)).unwrap();
    assert!(frame.list.quads.iter().any(|q| q.rect == r && q.color == fill));
    assert!(!frame.list.quads.iter().any(|q| q.rect == r && q.border[0] > 0.0 && q.border_color[3] > 0.0));
}

#[test]
fn a_click_opens_a_choice_as_a_dropdown_and_a_click_on_an_option_chooses_it() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 90, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Choice", {"style": 90, "options": ["Low", "Medium", "High", "Ultra"], "value": 1, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let r = u.core.hit((1, 2)).unwrap().rect;
    let mid = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    let click = |p: [f32; 2]| Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    };
    let up = |p: [f32; 2]| Input { pointer: p, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&click(mid));
    u.tick(&up(mid));
    let (k, list, row) = u.core.dropdown().expect("open");
    assert_eq!(k, (1, 2));
    assert!(list[1] >= r[3], "under its control");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change), "opening it changes nothing");
    // (the third option, High: index 2)
    let p = [(list[0] + list[2]) * 0.5, list[1] + row * 2.5];
    u.tick(&Input { pointer: p, flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&click(p));
    u.tick(&up(p));
    let evs = u.core.take_events();
    assert!(evs.iter().any(|e| e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Number(2.0)), "{evs:?}");
    assert!(u.core.dropdown().is_none(), "closed");
    // (a click outside it closes it, choosing nothing; so does Back)
    u.tick(&click(mid));
    u.tick(&up(mid));
    assert!(u.core.dropdown().is_some());
    u.tick(&click([1900.0, 1070.0]));
    assert!(u.core.dropdown().is_none());
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change));
    u.tick(&click(mid));
    u.tick(&up(mid));
    u.tick(&Input { pointer: mid, nav: navb::BACK, ..Input::default() });
    assert!(u.core.dropdown().is_none());
    assert_eq!(u.core.focused().0, Some((1, 1)), "Back closed the dropdown, not the window");
}

/// The hosted page has no title bar: a click on its first row, at its top, was taken as a drag of a window's title bar
/// and the row never heard it (the Insert menu's top Choice could not be clicked).
#[test]
fn a_click_at_the_hosted_pages_top_is_its_rows_and_opens_its_dropdown() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null],
        ["style", 90, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Choice", {"style": 90, "options": ["A", "B", "C"], "value": 0, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: Some([0.0, 0.0, 1920.0, 80.0]),
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let at = |p: [f32; 2], pressed, released| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: p,
        pressed,
        released,
        host: host.clone(),
        ..Input::default()
    };
    u.tick(&at([0.0, 0.0], 0, 0));
    u.tick(&at([0.0, 0.0], 0, 0));
    let r = u.core.hit((1, 2)).unwrap().rect;
    assert!(r[1] - 100.0 < TITLE_BAR, "the row at the page's top");
    let m = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.tick(&at(m, 0, 0));
    u.tick(&at(m, button::LEFT, 0));
    u.tick(&at(m, 0, button::LEFT));
    assert_eq!(u.core.dropdown().map(|d| d.0), Some((1, 2)), "open");
    let p = u.core.dropdown_option_at(1).unwrap();
    u.tick(&at(p, button::LEFT, 0));
    u.tick(&at(p, 0, button::LEFT));
    assert!(
        u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Number(1.0))
    );
    assert!(u.core.dropdown().is_none());
}

/// A mod's debug page as the game hosts it in play: a Window (1) with one row (2), laid into its host's rect. The
/// input of a present that shows it.
fn debug_page(u: &mut Ui, fullscreen: bool) -> Input {
    let window = json!({"title": "Dbg", "fullscreen": fullscreen, "onOpen": true, "onClose": true, "onMove": true});
    debug_page_of(u, window, &json!({}))
}

/// [`debug_page`] with the Window's own props and its style (80).
fn debug_page_of(u: &mut Ui, mut window: Value, style: &Value) -> Input {
    window["style"] = json!(80);
    u.commit(json!([["style", 80, style], ["create", 1, "Window", window],
        ["style", 90, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Pressable", {"style": 90, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "debug", null]]));
    let host = Host { rect: [288.0, 108.0, 1632.0, 972.0], mod_id: "test".into(), surface: 2, ..Host::default() };
    Input { flags: flag::MENU_OPEN | flag::HOSTED, host: Some(host), ..Input::default() }
}

/// A hosted Window's title bar as `f` draws it (a fill a title bar high from the Window's left), and the scissor it
/// is cut to (none: the whole target).
fn drawn_bar(f: &Frame, left: f32) -> ([f32; 4], [f32; 4]) {
    let q = f
        .list
        .quads
        .iter()
        .find(|q| (q.rect[0] - left).abs() < 0.5 && (q.rect[3] - q.rect[1] - TITLE_BAR).abs() < 0.5)
        .expect("its title bar is drawn");
    let cut = f.list.clips.get(q.clip as usize).filter(|_| q.clip != 0).map_or([0.0, 0.0, 1920.0, 1080.0], |c| c.rect);
    (q.rect, cut)
}

/// A click at `p` on the page `shown` hosts: whether it asked its host to close it.
fn closes(u: &mut Ui, shown: &Input, p: [f32; 2]) -> bool {
    click(u, shown, p);
    u.core.output().flags & out::CLOSE != 0
}

/// A debug page's Window wider than its host's rect is drawn past it, its close box with it: the box closes it there
/// (the pointer outside the rect was no pointer over the page: the click was nobody's).
#[test]
fn a_hosted_debug_page_wider_than_its_hosts_rect_closes_by_its_close_box_drawn_past_the_rect() {
    use crate::input::cursor as c;
    let mut u = Ui::new();
    let shown = debug_page_of(&mut u, json!({"title": "Dbg", "width": 1450, "onClose": true}), &json!({}));
    let first = u.tick(&shown).expect("its first frame");
    u.tick(&shown);
    let host = shown.host.as_ref().unwrap().rect;
    let (bar, cut) = drawn_bar(&first, host[0]);
    assert!(bar[2] - TITLE_BAR > host[2], "its close box is drawn right of its host's rect: {bar:?}");
    let p = middle([bar[2] - TITLE_BAR, bar[1], bar[2], bar[3]]);
    assert!(cut[0] <= p[0] && p[0] <= cut[2] && cut[1] <= p[1] && p[1] <= cut[3], "and not cut away: {cut:?}");
    let over = Input { pointer: p, flags: shown.flags | flag::POINTER_IN, ..shown.clone() };
    u.tick(&over);
    u.tick(&Input { pointer: [p[0] + 1.0, p[1]], ..over });
    assert_eq!(u.core.output().cursor, c::POINTER, "over its close box");
    assert!(closes(&mut u, &shown, p), "a click on its close box, past its host's rect, asks its host to close it");
    // (right of the Window, past the rect: nothing of the page's)
    let mut u = Ui::new();
    let shown = debug_page_of(&mut u, json!({"title": "Dbg", "width": 1450, "onClose": true}), &json!({}));
    u.tick(&shown);
    u.tick(&shown);
    assert!(!closes(&mut u, &shown, [bar[2] + 20.0, p[1]]), "a click past its bar closes nothing");
}

/// The close box is where the Window is drawn, not where it is laid out: a Window its style moves (`translate`) has
/// its box moved with it, and one drawn fully clear (`opacity: 0`) has none to click.
#[test]
fn a_hosted_debug_pages_close_box_is_where_its_window_is_drawn() {
    let mut u = Ui::new();
    let style = json!({"translate": {"y": 80}});
    let shown = debug_page_of(&mut u, json!({"title": "Dbg", "onClose": true}), &style);
    let first = u.tick(&shown).expect("its first frame");
    u.tick(&shown);
    let f = laid(&u, 1);
    let (bar, _) = drawn_bar(&first, f[0]);
    assert!((bar[1] - (f[1] + 80.0)).abs() < 0.5, "drawn 80 px lower than it is laid out: {bar:?} {f:?}");
    let laid_box = middle([f[2] - TITLE_BAR, f[1], f[2], f[1] + TITLE_BAR]);
    assert!(!closes(&mut u, &shown, laid_box), "where its box would be unmoved: no box is drawn there");
    let drawn = middle([bar[2] - TITLE_BAR, bar[1], bar[2], bar[3]]);
    assert!(closes(&mut u, &shown, drawn), "a click on its close box as drawn asks its host to close it");

    let mut u = Ui::new();
    let shown = debug_page_of(&mut u, json!({"title": "Dbg", "onClose": true}), &json!({"opacity": 0}));
    u.tick(&shown);
    u.tick(&shown);
    let f = laid(&u, 1);
    assert!(!u.core.has_title_bar((1, 1)), "drawn fully clear: no bar to click");
    assert!(!closes(&mut u, &shown, middle([f[2] - TITLE_BAR, f[1], f[2], f[1] + TITLE_BAR])), "nor a close box");
}

/// Mod 1's node `id` as laid out: left, top, right, bottom (the tests' target is a virtual px a pixel).
fn laid(u: &Ui, id: u32) -> [f32; 4] {
    let r = u.core.layout_of(1, id).expect("laid out");
    [r[0], r[1], r[0] + r[2], r[1] + r[3]]
}

/// A mod's debug page is a Window its host lays out: its title bar and its close box are drawn, and a click on the
/// close box did nothing (the hosted page was taken as having no bar, as the Insert menu's page has none). It asks its
/// host to close it, as Esc does, and its mod hears onClose once, when its host lets it go. The box is where it is
/// drawn: at the end of the Window's own bar, which is the host's rect's only when the Window is `fullscreen`.
#[test]
fn a_hosted_debug_pages_close_box_asks_its_host_to_close_it() {
    use crate::input::cursor as c;
    for fullscreen in [false, true] {
        let mut u = Ui::new();
        let shown = debug_page(&mut u, fullscreen);
        let first = u.tick(&shown).expect("its first frame");
        u.tick(&shown);
        assert_eq!(u.core.hosted(), Some((1, 1)));
        let f = laid(&u, 1);
        assert_eq!(f[2] - f[0] > 1000.0, fullscreen, "as wide as its host's rect only when fullscreen: {f:?}");
        // (its bar: a fill across its top, a bar high)
        let bar = [f[0], f[1], f[2], f[1] + TITLE_BAR];
        assert!(
            first.list.quads.iter().any(|q| q.rect.iter().zip(bar).all(|(a, b)| (a - b).abs() < 0.5)),
            "its title bar is drawn: {bar:?}"
        );
        let events = |u: &mut Ui, kind: Ev| u.core.take_events().iter().filter(|e| e.kind == kind).count();
        assert_eq!(events(&mut u, Ev::Close), 0, "open");
        let p = middle([f[2] - TITLE_BAR, f[1], f[2], f[1] + TITLE_BAR]);
        click(&mut u, &shown, p);
        let asked = u.core.output().flags;
        assert!(asked & out::CLOSE != 0, "a click on its close box asks its host to close it ({fullscreen})");
        assert!(u.core.output().flags & (out::CLOSE | out::BACK) == 0, "asked once");
        assert_eq!(events(&mut u, Ev::Close), 0, "its host closes it: not closed twice");
        assert_eq!(laid(&u, 1), f, "shown until its host lets it go");
        // (the pointer over its close box: a click there does something)
        let over = Input { pointer: p, flags: shown.flags | flag::POINTER_IN, ..shown.clone() };
        u.tick(&Input { pointer: [p[0] + 1.0, p[1]], ..over });
        assert_eq!(u.core.output().cursor, c::POINTER, "over its close box");
        // (its host lets it go, as the game does on that ask)
        u.tick(&Input::default());
        assert_eq!(u.core.hosted(), None);
        assert_eq!(events(&mut u, Ev::Close), 1, "its mod hears onClose once");
    }
}

/// A debug page's Window with `closeOn`: its action, while the page has the focus, asks its host to close it, and its
/// mod hears onClose once, when its host lets it go. It heard it twice: from the Window's own close, then from its
/// host's.
#[test]
fn a_hosted_debug_page_closed_by_its_close_on_action_hears_on_close_once() {
    let mut u = Ui::new();
    let shown = debug_page_of(&mut u, json!({"title": "Dbg", "onClose": true, "closeOn": "toggle"}), &json!({}));
    u.tick(&shown);
    u.tick(&shown);
    assert_eq!(u.core.hosted(), Some((1, 1)));
    let row = middle(laid(&u, 2));
    click(&mut u, &shown, row);
    assert_eq!(u.core.focused().0, Some((1, 1)), "the page has the focus");
    u.core.take_events();
    u.core.apply(Msg::CloseOn { mod_serial: 1, action: Arc::from("toggle") });
    u.tick(&shown);
    assert!(u.core.output().flags & out::CLOSE != 0, "its host is asked to close it");
    // (its host lets it go, as the game does on that ask)
    u.tick(&Input::default());
    assert_eq!(u.core.hosted(), None);
    let closes = u.core.take_events().iter().filter(|e| e.node == 1 && e.kind == Ev::Close).count();
    assert_eq!(closes, 1, "its mod hears onClose once");
}

/// A debug page closed by its Window's `closeOn` action while one of its fields is typed into, or its Keybind listens
/// for a key, lets the typing or the listening go, as a window's own close does: the keys are the game's again (no text
/// input asked of the host, no listening said to it), and its mod hears onClose once.
#[test]
fn a_debug_page_closed_by_its_close_on_action_while_typing_or_listening_lets_the_keys_go() {
    for (kind, captures, flag) in [("TextInput", "typing", out::TEXT), ("Keybind", "listening", out::LISTENS)] {
        let mut u = Ui::new();
        u.commit(json!([["style", 80, {}], ["create", 1, "Window", {"title": "Dbg", "onClose": true, "closeOn": "toggle", "style": 80}],
            ["style", 90, {"size": {"width": 540, "height": 60}}],
            ["create", 2, kind, {"style": 90, "onChange": true}],
            ["insert", 1, 2, 0], ["mount", 1, "debug", null]]));
        let host = Host { rect: [288.0, 108.0, 1632.0, 972.0], mod_id: "test".into(), surface: 2, ..Host::default() };
        let shown = Input { flags: flag::MENU_OPEN | flag::HOSTED, host: Some(host), ..Input::default() };
        u.tick(&shown);
        u.tick(&shown);
        assert_eq!(u.core.hosted(), Some((1, 1)));
        let at = middle(laid(&u, 2));
        click(&mut u, &shown, at);
        u.tick(&shown);
        assert_ne!(u.core.output().flags & flag, 0, "{kind}: {captures} before the close");
        u.core.take_events();
        u.core.apply(Msg::CloseOn { mod_serial: 1, action: Arc::from("toggle") });
        u.tick(&shown);
        assert!(u.core.output().flags & out::CLOSE != 0, "{kind}: its host is asked to close it");
        assert_eq!(u.core.output().flags & flag, 0, "{kind}: no longer {captures} once closed");
        // (its host lets it go, as the game does on that ask)
        u.tick(&Input::default());
        assert_eq!(u.core.hosted(), None);
        assert_eq!(u.core.output().flags & (out::TEXT | out::LISTENS), 0, "{kind}: the keys are the game's");
        let closes = u.core.take_events().iter().filter(|e| e.node == 1 && e.kind == Ev::Close).count();
        assert_eq!(closes, 1, "{kind}: its mod hears onClose once");
    }
}

/// The rest of a hosted page's frame stays its host's: a debug page's title bar drags nothing (its host lays it out)
/// and presses nothing under it, a click in its host's rect beside a Window narrower than it closes nothing, and the
/// Insert menu's page, no Window, has no close box in its corner.
#[test]
fn a_hosted_pages_title_bar_moves_nothing_and_a_page_that_is_no_window_has_no_close_box() {
    let mut u = Ui::new();
    let shown = debug_page(&mut u, false);
    u.tick(&shown);
    u.tick(&shown);
    let f = laid(&u, 1);
    let row = laid(&u, 2);
    assert!(row[1] >= f[1] + TITLE_BAR - 0.5, "its first row is under its bar: {row:?} {f:?}");
    u.core.take_events();
    let held = |p: [f32; 2], pressed: u32| Input {
        pointer: p,
        pressed,
        buttons: button::LEFT,
        flags: shown.flags | flag::POINTER_IN,
        ..shown.clone()
    };
    let at = [f[0] + 20.0, f[1] + TITLE_BAR * 0.5];
    u.tick(&held(at, button::LEFT));
    u.tick(&held([at[0] + 120.0, at[1] + 90.0], 0));
    assert_ne!(u.core.output().cursor, crate::input::cursor::MOVE, "no drag of its bar");
    u.tick(&Input { released: button::LEFT, buttons: 0, ..held([at[0] + 120.0, at[1] + 90.0], 0) });
    assert_eq!(laid(&u, 1), f, "not moved: its place is its host's");
    // (the corner of its host's rect, right of its bar: no close box is drawn there)
    let host = shown.host.as_ref().unwrap().rect;
    assert!(host[2] - TITLE_BAR > f[2], "its Window is narrower than its host's rect: {f:?}");
    click(&mut u, &shown, [host[2] - TITLE_BAR * 0.5, host[1] + TITLE_BAR * 0.5]);
    assert!(u.core.output().flags & (out::CLOSE | out::BACK) == 0, "nothing asked of its host");
    let evs = u.core.take_events();
    assert!(!evs.iter().any(|e| matches!(e.kind, Ev::Press | Ev::Close | Ev::Move)), "{evs:?}");

    // (the Insert menu's page: a Box, its first row across its top, its right end where a window's close box is)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": "100%"}}], ["create", 1, "Box", {"style": 1}],
        ["style", 90, {"size": {"width": "100%", "height": 60}}],
        ["create", 2, "Pressable", {"style": 90, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let host = Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, ..Host::default() };
    let menu = Input { flags: flag::MENU_OPEN | flag::HOSTED, host: Some(host), ..Input::default() };
    u.tick(&menu);
    u.tick(&menu);
    assert!(!u.core.has_title_bar((1, 1)), "no Window: no bar");
    let (f, row) = (laid(&u, 1), laid(&u, 2));
    let p = middle([f[2] - TITLE_BAR, f[1], f[2], f[1] + TITLE_BAR]);
    assert!(row[0] <= p[0] && p[0] <= row[2] && row[1] <= p[1] && p[1] <= row[3], "its row there: {row:?} {p:?}");
    click(&mut u, &menu, p);
    assert!(u.core.output().flags & (out::CLOSE | out::BACK) == 0, "no close box: nothing asked of its host");
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press), "the click is its row's");
}

/// The Insert menu's Mods tab (#3348): the hosted page (mod 1) holds a Slot, another mod (2) fills it with a Choice (6)
/// and six rows (11 on) under it, which its open list covers. The host's input at `p`, pressed and released.
fn mods_tab_choice(u: &mut Ui) -> impl Fn([f32; 2], u32, u32) -> Input + use<> {
    mods_tab(u, plain_page(), ChoiceAt { over: 0, under: 6, nested: false }).1
}

/// The hosted page of [`mods_tab`]: a Box the card's size, the Slot (3) in it.
fn plain_page() -> Value {
    let column = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
    json!([["style", 1, column], ["create", 1, "Box", {"style": 1}],
        ["create", 3, "Slot", {"name": "body"}], ["insert", 1, 3, 0], ["mount", 1, "settings", null]])
}

/// Where [`mods_tab`]'s Choice is in its filler's column: `over` and `under` it rows (Pressables 60 high, 10 on, its
/// own place skipped); in a filler (mod 3) of a slot of the filler's own (mod 2) when `nested`.
struct ChoiceAt {
    over: u32,
    under: u32,
    nested: bool,
}

/// [`mods_tab_choice`] with the hosted page `page` (mod 1's ops: a Slot "body" in it) and the Choice where `c` says,
/// opened by a click on the part of it shown. The Choice's key, and the host's input at `p`, pressed and released.
fn mods_tab(u: &mut Ui, page: Value, c: ChoiceAt) -> (Key, impl Fn([f32; 2], u32, u32) -> Input + use<>) {
    u.commit(page);
    let mount = |u: &mut Ui, serial: u32, id: &str, b: Vec<Value>| {
        let changes = Shadow::default().commit(&Value::Array(b), ALL, &|_| Ok(())).unwrap();
        u.core.apply(Msg::Batch { mod_serial: serial, id: Arc::from(id), name: Arc::from(id), changes });
    };
    let column = json!(["style", 1, {"flexDirection": "column", "size": {"width": "100%"}}]);
    let body = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let (serial, hash) = if c.nested {
        // (the Mods tab's page a Slot of its own, which a third mod fills)
        let inner = json!(["create", 4, "Slot", {"name": "inner"}]);
        let b = [inner, json!(["insert", 5, 4, 0]), json!(["mount", 5, "slot", {"hash": body}])];
        mount(
            u,
            2,
            "mods-tab",
            [column.clone(), json!(["create", 5, "Box", {"style": 1}])].into_iter().chain(b).collect(),
        );
        (3, format!("{:x}", crate::ops::slot_hash("mods-tab", "inner")))
    } else {
        (2, body)
    };
    let mut b = vec![
        column,
        json!(["style", 2, {"size": {"width": 540, "height": 60}, "flexShrink": 0}]),
        json!(["create", 5, "Box", {"style": 1}]),
    ];
    let choice = json!({"style": 2, "options": ["Small", "Medium", "Large", "Huge"], "value": 0, "onChange": true});
    let row = json!({"onPress": true, "style": 2});
    for i in 0..=c.over + c.under {
        let (id, kind, props) = if i == c.over { (6, "Choice", &choice) } else { (10 + i, "Pressable", &row) };
        b.extend([json!(["create", id, kind, props]), json!(["insert", 5, id, 0])]);
    }
    b.push(json!(["mount", 5, "slot", {"hash": hash}]));
    mount(u, serial, "filler", b);
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let at = move |p: [f32; 2], pressed, released| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: p,
        pressed,
        released,
        buttons: if pressed != 0 { button::LEFT } else { 0 },
        host: host.clone(),
        ..Input::default()
    };
    for _ in 0..5 {
        u.tick(&at([0.0, 0.0], 0, 0));
    }
    let k = (serial, 6);
    let r = u.core.hit(k).expect("the filler's Choice is shown").visible;
    let m = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.tick(&at(m, 0, 0));
    u.tick(&at(m, button::LEFT, 0));
    u.tick(&at(m, 0, button::LEFT));
    assert_eq!(u.core.dropdown().map(|d| d.0), Some(k), "open");
    (k, at)
}

/// #3348: a click on an option of a Choice in a slot's filler (a mod's setting in the Insert menu's Mods tab) chooses
/// it, as the keys do; the hosted page under the pointer is the filler's window, not another mod's over the list.
#[test]
fn a_click_on_an_option_of_a_choice_in_a_slots_filler_chooses_it() {
    let mut u = Ui::new();
    let at = mods_tab_choice(&mut u);
    u.core.take_events();
    let p = u.core.dropdown_option_at(2).unwrap();
    u.tick(&at(p, 0, 0));
    u.tick(&at(p, button::LEFT, 0));
    u.tick(&at(p, 0, button::LEFT));
    let evs = u.core.take_events();
    assert!(
        evs.iter()
            .any(|e| e.mod_serial == 2 && e.node == 6 && e.kind == Ev::Change && e.payload == Payload::Number(2.0)),
        "the clicked option reaches the filler's Choice: {evs:?}"
    );
    assert!(!evs.iter().any(|e| e.kind == Ev::Press), "the rows under the list hear nothing: {evs:?}");
    assert!(u.core.dropdown().is_none(), "closed");
}

/// #3348: the pointer over the open list of a filler's Choice is the list's: its cursor follows it, and the filler's
/// rows under the list are not hovered.
#[test]
fn the_pointer_over_the_list_of_a_choice_in_a_slots_filler_is_the_lists() {
    let mut u = Ui::new();
    let at = mods_tab_choice(&mut u);
    let p = u.core.dropdown_option_at(3).unwrap();
    assert!((10..20).filter_map(|id| u.core.hit((2, id))).any(|h| inside(h.visible, p)), "the list covers a row");
    u.tick(&at(p, 0, 0));
    assert_eq!(u.core.hover, None, "no row under the list hovered");
    assert_eq!(u.core.dropdown_cursor(), Some(3), "the cursor under the pointer");
}

/// #3348's rule kept: where another mod's window is over the open list of a Choice in a window's slot filler, the
/// pointer there is that window's (its row hovered), and a click there chooses nothing.
#[test]
fn another_mods_window_over_the_list_of_a_fillers_choice_has_the_pointer() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 600, "x": 100, "y": 100}],
        ["create", 3, "Slot", {"name": "body"}], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let mount = |u: &mut Ui, serial, id: &str, b: Value| {
        let changes = Shadow::default().commit(&b, ALL, &|_| Ok(())).unwrap();
        u.core.apply(Msg::Batch { mod_serial: serial, id: Arc::from(id), name: Arc::from(id), changes });
        for _ in 0..3 {
            u.tick(&Input::default());
        }
    };
    mount(
        &mut u,
        2,
        "filler",
        json!([["style", 1, {"size": {"width": 540, "height": 60}}],
        ["create", 6, "Choice", {"style": 1, "options": ["A", "B", "C", "D", "E", "F"], "value": 0, "onChange": true}],
        ["mount", 6, "slot", {"hash": hash}]]),
    );
    // (a third mod's window just under the first, which the list opens over)
    let below = u.core.window_frame((1, 1)).unwrap()[3] + 5.0;
    mount(
        &mut u,
        3,
        "third",
        json!([["style", 1, {"size": {"width": 600, "height": 400}}],
        ["create", 1, "Window", {"title": "T", "width": 600, "x": 100, "y": below}],
        ["create", 2, "Pressable", {"onPress": true, "style": 1}], ["insert", 1, 2, 0], ["mount", 1, "window", null]]),
    );
    let r = u.core.hit((2, 6)).unwrap().rect;
    click(&mut u, &Input::default(), [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5]);
    assert_eq!(u.core.dropdown().map(|d| d.0), Some((2, 6)), "open");
    let row = u.core.hit((3, 2)).unwrap().visible;
    let p = (0..6).filter_map(|i| u.core.dropdown_option_at(i)).find(|p| inside(row, *p)).expect("an option over it");
    assert_eq!(u.core.window_at(p), Some((3, 1)), "the other window over the list there");
    u.core.take_events();
    u.tick(&Input { pointer: p, flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.hover, Some((3, 2)), "its row hovered");
    click(&mut u, &Input::default(), p);
    let evs = u.core.take_events();
    assert!(!evs.iter().any(|e| e.kind == Ev::Change), "nothing chosen: {evs:?}");
    assert!(u.core.dropdown().is_none(), "closed");
}

/// #3348, as deep as fillers go: a click on an option of a Choice in a filler of the Mods tab's own slot (a third mod's
/// page in it) chooses it too.
#[test]
fn a_click_on_an_option_of_a_choice_in_a_fillers_filler_chooses_it() {
    let mut u = Ui::new();
    let (k, at) = mods_tab(&mut u, plain_page(), ChoiceAt { over: 0, under: 6, nested: true });
    u.core.take_events();
    let p = u.core.dropdown_option_at(2).unwrap();
    u.tick(&at(p, 0, 0));
    assert_eq!(u.core.dropdown_cursor(), Some(2), "the cursor under the pointer");
    u.tick(&at(p, button::LEFT, 0));
    u.tick(&at(p, 0, button::LEFT));
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| (e.mod_serial, e.node) == k && e.kind == Ev::Change && e.payload == Payload::Number(2.0)),
        "the clicked option reaches the inner filler's Choice: {evs:?}"
    );
    assert!(!evs.iter().any(|e| e.kind == Ev::Press), "the rows under the list hear nothing: {evs:?}");
}

/// #4048: a filler's filler (a mod's own page in the Mods tab, which fills the menu's slot) is cut to every slot it is
/// in: its rows the menu's Scroll hides are neither drawn past the Scroll (over the card's edge) nor reached there (the
/// page's control under the Scroll takes the click).
#[test]
fn a_fillers_filler_is_cut_to_the_slot_its_owner_is_in() {
    let mut u = Ui::new();
    u.commit(scroll_page(0.0, 200.0));
    let mount = |u: &mut Ui, serial: u32, id: &str, b: Value| {
        let changes = Shadow::default().commit(&b, ALL, &|_| Ok(())).unwrap();
        u.core.apply(Msg::Batch { mod_serial: serial, id: Arc::from(id), name: Arc::from(id), changes });
    };
    let column = json!(["style", 1, {"flexDirection": "column", "size": {"width": "100%"}}]);
    let body = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let tab = json!([column, ["create", 5, "Box", {"style": 1}], ["create", 4, "Slot", {"name": "inner"}],
        ["insert", 5, 4, 0], ["mount", 5, "slot", {"hash": body}]]);
    mount(&mut u, 2, "mods-tab", tab);
    // (the inner page: 8 red rows 60 high, 480 in all, in the Scroll's 200)
    let inner = format!("{:x}", crate::ops::slot_hash("mods-tab", "inner"));
    let row = json!({"size": {"width": 540, "height": 60}, "flexShrink": 0, "background": "#ff0000"});
    let mut b = vec![column, json!(["style", 2, row]), json!(["create", 5, "Box", {"style": 1}])];
    for i in 0..8 {
        b.extend([
            json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 2}]),
            json!(["insert", 5, 10 + i, 0]),
        ]);
    }
    b.push(json!(["mount", 5, "slot", {"hash": inner}]));
    mount(&mut u, 3, "page", Value::Array(b));
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        density: 1.0,
        ..Host::default()
    });
    let at = |p: [f32; 2], pressed, released| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: p,
        pressed,
        released,
        buttons: if pressed != 0 { button::LEFT } else { 0 },
        host: host.clone(),
        ..Input::default()
    };
    let mut frame = None;
    for _ in 0..5 {
        frame = u.tick(&at([0.0, 0.0], 0, 0)).or(frame);
    }
    let f = frame.expect("a frame");
    let shown = scroll_box(&u);
    let red: Vec<_> = f.list.quads.iter().filter(|q| q.color[0] > 0.5 && q.color[1] < 0.1).collect();
    assert!(!red.is_empty(), "the inner page's rows drawn");
    for q in red {
        let c = f.list.clips[q.clip as usize].rect;
        assert!(c[1] >= shown[1] - 0.5 && c[3] <= shown[3] + 0.5, "cut to the menu's Scroll {shown:?}: {c:?}");
    }
    // (under the Scroll, where a row of the inner page is laid out: the page's own control)
    let p = [(shown[0] + shown[2]) * 0.5, shown[3] + 20.0];
    let s = u.core.scale;
    let there = (10..18).filter_map(|id| u.core.layout_of(3, id)).any(|r| r[1] * s <= p[1] && (r[1] + r[3]) * s > p[1]);
    assert!(there, "a row laid out there");
    u.core.take_events();
    u.tick(&at(p, 0, 0));
    u.tick(&at(p, button::LEFT, 0));
    u.tick(&at(p, 0, button::LEFT));
    let evs = u.core.take_events();
    assert!(evs.iter().any(|e| (e.mod_serial, e.node) == (1, 7) && e.kind == Ev::Press), "the page's control: {evs:?}");
    assert!(!evs.iter().any(|e| e.mod_serial == 3), "no row the Scroll hides: {evs:?}");
}

/// The hosted page of [`mods_tab`] as the Insert menu's: its Slot (3) in a Scroll (2) `view` high, a Pressable (4)
/// `above` high over it and one (7) 250 high under it.
fn scroll_page(above: f32, view: f32) -> Value {
    let column = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
    let tall = |h: f32| json!({"flexShrink": 0, "size": {"width": "100%", "height": h}});
    json!([["style", 1, column], ["style", 2, tall(view)], ["style", 3, tall(above)], ["style", 4, tall(250.0)],
        ["create", 1, "Box", {"style": 1}], ["create", 4, "Pressable", {"onPress": true, "style": 3}],
        ["create", 2, "Scroll", {"style": 2}], ["create", 3, "Slot", {"name": "body"}],
        ["create", 7, "Pressable", {"onPress": true, "style": 4}],
        ["insert", 2, 3, 0], ["insert", 1, 4, 0], ["insert", 1, 2, 0], ["insert", 1, 7, 0],
        ["mount", 1, "settings", null]])
}

/// The box of [`scroll_page`]'s Scroll, target px.
fn scroll_box(u: &Ui) -> [f32; 4] {
    let v = u.core.layout_of(1, 2).unwrap();
    let s = u.core.scale;
    [v[0] * s, v[1] * s, (v[0] + v[2]) * s, (v[1] + v[3]) * s]
}

/// #3348: a filler's list is drawn cut to what its slot shows (the menu's Scroll): the part of it the Scroll hides is
/// not the list's but the page's under it. Here the Scroll shows less of the Choice than a row of its list, so the list
/// is all outside it: the pointer there hovers the page's control and a click there chooses nothing.
#[test]
fn the_part_of_a_fillers_list_its_slot_hides_has_no_pointer() {
    let mut u = Ui::new();
    let (_, at) = mods_tab(&mut u, scroll_page(250.0, 40.0), ChoiceAt { over: 0, under: 0, nested: false });
    let shown = scroll_box(&u);
    let p = u.core.dropdown_option_at(0).unwrap();
    assert!(!inside(shown, p), "the option outside the Scroll: {p:?} {shown:?}");
    let under = [4, 7].into_iter().find(|id| inside(u.core.hit((1, *id)).unwrap().visible, p));
    assert!(under.is_some(), "a control of the page under it");
    u.core.take_events();
    u.tick(&at(p, 0, 0));
    assert_eq!(u.core.hover, under.map(|id| (1, id)), "the page's control hovered");
    u.tick(&at(p, button::LEFT, 0));
    u.tick(&at(p, 0, button::LEFT));
    let evs = u.core.take_events();
    assert!(!evs.iter().any(|e| e.kind == Ev::Change), "nothing chosen: {evs:?}");
    assert!(u.core.dropdown().is_none(), "closed");
}

/// #3348: the list of a filler's Choice low in the menu's Scroll turns up, inside the card and the Scroll (which it is
/// drawn cut to), rather than run down out of it over the page's control below; its options are then the pointer's.
#[test]
fn the_list_of_a_fillers_choice_low_in_its_scroll_turns_up_inside_it() {
    let mut u = Ui::new();
    let (k, at) = mods_tab(&mut u, scroll_page(0.0, 400.0), ChoiceAt { over: 5, under: 0, nested: false });
    let c = u.core.hit(k).unwrap().rect;
    let shown = scroll_box(&u);
    let s = u.core.scale;
    let (_, r, _) = u.core.dropdown().unwrap();
    assert!(r[3] <= c[1], "over its Choice: {r:?} {c:?}");
    for room in [[100.0 * s, 100.0 * s, 900.0 * s, 700.0 * s], shown] {
        assert!(r[0] >= room[0] && r[1] >= room[1] && r[2] <= room[2] && r[3] <= room[3], "inside {room:?}: {r:?}");
    }
    u.core.take_events();
    let p = u.core.dropdown_option_at(3).unwrap();
    u.tick(&at(p, 0, 0));
    u.tick(&at(p, button::LEFT, 0));
    u.tick(&at(p, 0, button::LEFT));
    let evs = u.core.take_events();
    assert!(evs.iter().any(|e| (e.mod_serial, e.node) == k && e.payload == Payload::Number(3.0)), "chosen: {evs:?}");
}

#[test]
fn tab_titles_take_their_texts_width_and_scroll_to_the_selected_one_when_they_pass_the_strip() {
    let mut f = crate::text::Fonts::new();
    let titles: Vec<Arc<str>> = ["NFC", "A much longer title", "Mods"].into_iter().map(Arc::from).collect();
    let (c, _) = paint::tab_cells(&mut f, &titles, 0, [0.0, 2000.0], 1.0, 0.5, false, 0.0, 1.0);
    let w = |c: [f32; 2]| c[1] - c[0];
    assert!(w(c[1]) > w(c[0]) * 2.0, "as wide as its text: {c:?}");
    assert!((c[0][0] - (2000.0 - c[2][1])).abs() < 1.0, "the group centred: {c:?}");
    // (a strip narrower than them: the last selected shows whole, the first scrolled out)
    let (c, _) = paint::tab_cells(&mut f, &titles, 2, [0.0, 300.0], 1.0, 0.5, false, 0.0, 1.0);
    assert!(c[2][0] >= 0.0 && c[2][1] <= 300.5, "the selected one in view: {c:?}");
    assert!(c[0][0] < 0.0);
}

#[test]
fn switching_tabs_moves_no_tab_title_whether_they_fit_tight_or_scroll() {
    let mut f = crate::text::Fonts::new();
    let titles: Vec<Arc<str>> =
        ["General", "Graphics", "Audio", "Controls", "Mods"].into_iter().map(Arc::from).collect();
    let (wide, _) = paint::tab_cells(&mut f, &titles, 0, [0.0, 4000.0], 1.0, 0.5, false, 0.0, 1.0);
    let natural = wide[4][1] - wide[0][0];
    // (they fit; they fit only with less room either side; they pass the strip and scroll)
    for (case, room) in [4000.0, natural - 40.0, natural * 0.5].into_iter().enumerate() {
        let (first, mut off) = paint::tab_cells(&mut f, &titles, 0, [0.0, room], 1.0, 0.5, false, 0.0, 1.0);
        if case == 1 {
            assert!(first[0][0] >= 0.0 && first[4][1] <= room + 0.5, "less room either side, no scroll: {first:?}");
        }
        let mut cells = first.clone();
        for sel in 1..5 {
            let (c, o) = paint::tab_cells(&mut f, &titles, sel, [0.0, room], 1.0, 0.5, false, off, 1.0);
            let whole = cells[sel][0] >= -0.5 && cells[sel][1] <= room + 0.5;
            if whole {
                assert_eq!(c, cells, "tab {sel} was in view: nothing moves (room {room})");
            } else {
                assert!(c[sel][0] >= -0.5 && c[sel][1] <= room + 0.5, "tab {sel} brought into view: {c:?}");
            }
            (cells, off) = (c, o);
        }
        // (back to the first and on to the second: the second, whole in view, moves nothing)
        let (c, o) = paint::tab_cells(&mut f, &titles, 0, [0.0, room], 1.0, 0.5, false, off, 1.0);
        let (d, _) = paint::tab_cells(&mut f, &titles, 1, [0.0, room], 1.0, 0.5, false, o, 1.0);
        if c[1][0] >= -0.5 && c[1][1] <= room + 0.5 {
            assert_eq!(c, d, "room {room}");
        }
    }
}

/// A Choice with the focus, in a window: (its Choice is node 2, value 1 of 8).
fn choice(u: &mut Ui) {
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 90, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Choice", {"style": 90, "options": ["A", "B", "C", "D", "E", "F", "G", "H"], "value": 1, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    u.core.set_focus(Some((1, 2)));
}

fn changes(u: &mut Ui) -> Vec<Payload> {
    u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).map(|e| e.payload).collect()
}

#[test]
fn enter_opens_a_choice_on_its_value_down_moves_and_enter_picks_with_the_focus_staying() {
    let mut u = Ui::new();
    choice(&mut u);
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert_eq!(u.core.dropdown().map(|d| d.0), Some((1, 2)), "open");
    assert_eq!(u.core.dropdown_cursor(), Some(1), "on its value");
    assert!(u.core.output().flags & out::DROPDOWN != 0);
    assert!(changes(&mut u).is_empty(), "opening it changes nothing");
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    // (Left and Right are eaten while it is open)
    u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
    assert_eq!(u.core.dropdown_cursor(), Some(3));
    assert!(changes(&mut u).is_empty());
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert_eq!(changes(&mut u), vec![Payload::Number(3.0)]);
    assert!(u.core.dropdown().is_none(), "closed");
    assert!(u.core.output().flags & out::DROPDOWN == 0);
    assert_eq!(u.core.focused().1, Some((1, 2)), "the focus on the row");
}

#[test]
fn the_cursor_stops_at_the_ends_and_the_list_eases_to_keep_it_in_view() {
    let mut u = Ui::new();
    choice(&mut u);
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    u.tick(&Input { nav: navb::UP, ..Input::default() });
    u.tick(&Input { nav: navb::UP, ..Input::default() });
    assert_eq!(u.core.dropdown_cursor(), Some(0));
    for _ in 0..12 {
        u.tick(&Input { nav: navb::DOWN, dt: 0.016, ..Input::default() });
    }
    assert_eq!(u.core.dropdown_cursor(), Some(7));
    u.tick(&Input { dt: 1.0, ..Input::default() });
    assert!(u.core.dropdown_option_at(7).is_some(), "the last row in view");
    // (eight options: all of them shown at once, up to eleven; nothing scrolls)
    assert!(u.core.dropdown_option_at(0).is_some(), "the first in view too");
}

#[test]
fn back_closes_an_open_choice_unchanged_and_left_right_on_the_closed_one_step() {
    let mut u = Ui::new();
    choice(&mut u);
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    u.tick(&Input { nav: navb::BACK, ..Input::default() });
    assert!(u.core.dropdown().is_none());
    assert!(changes(&mut u).is_empty(), "Back chooses nothing");
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))), "Back closed the dropdown, not the window");
    u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
    assert_eq!(changes(&mut u), vec![Payload::Number(2.0)]);
    u.tick(&Input { nav: navb::LEFT, ..Input::default() });
    assert_eq!(changes(&mut u), vec![Payload::Number(0.0)]);
    assert!(u.core.dropdown().is_none(), "the closed row steps, it does not open");
}

#[test]
fn up_from_a_panels_first_control_reaches_the_tabs_titles_and_down_comes_back_and_the_panel_is_no_stop() {
    let mut u = Ui::new();
    tabbed(&mut u);
    u.tick(&Input::default());
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 10)));
    let tabs = u.core.hit((1, 2)).unwrap().rect;
    let row = u.core.hit((1, 10)).unwrap().rect;
    assert!(tabs[3] <= row[1] + 0.5, "the Tabs' hit is its strip of titles, above its panel: {tabs:?} {row:?}");
    u.tick(&Input { nav: navb::UP, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 2)), "Up: the titles");
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 10)), "Down: the first control again");
    // (a click on the panel's ground, under the titles and beside the control, is no stop)
    let p = [row[2] + 5.0, row[1] + 5.0];
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    assert_ne!(u.core.focused().1, Some((1, 2)), "the panel never takes the focus");
}

/// The Insert menu's page shows its tab bar alone for a frame or two ("Loading…"): the titles take the focus then, and
/// hand it to the first row once the rows show.
#[test]
fn a_page_whose_tab_bar_shows_first_gives_the_focus_to_its_first_row_when_it_comes() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Tabs", {"titles": ["A", "B"], "onChange": true}], ["create", 3, "Box", null],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 2)), "the titles, all it has");
    u.commit(json!([["style", 1, {"size": {"width": 200, "height": 60}}],
        ["create", 10, "Pressable", {"onPress": true, "style": 1}], ["insert", 3, 10, 0]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    assert_eq!(u.core.focused().1, Some((1, 10)), "its first row");
}

#[test]
fn a_reveal_keeps_the_next_row_in_view_too() {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["create", 1, "Window", {"title": "W"}]),
        json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0}]),
        json!(["style", 2, {"size": {"height": 400}}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..12 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 1}]));
        b.push(json!(["insert", 2, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    for _ in 0..7 {
        u.tick(&Input { nav: navb::DOWN, ..Input::default() });
        u.tick(&Input { dt: 1.0, ..Input::default() });
    }
    assert_eq!(u.core.focused().1, Some((1, 17)));
    // (the row after the focused one shows whole: a reveal keeps REVEAL_MARGIN past it)
    let next = u.core.hit((1, 18)).unwrap();
    assert!(next.visible[3] - next.visible[1] >= 59.0, "the next row in view: {:?}", next.visible);
    // (at the last row the offset is the end's: nothing past it)
    for _ in 0..6 {
        u.tick(&Input { nav: navb::DOWN, ..Input::default() });
        u.tick(&Input { dt: 1.0, ..Input::default() });
    }
    assert_eq!(u.core.focused().1, Some((1, 21)));
    let last = u.core.hit((1, 21)).unwrap();
    assert!(last.visible[3] - last.visible[1] >= 59.0);
}

/// The Insert menu's host on a 1920 x 1080 target, full size or compact (`menu_layout`).
fn menu_of(compact: bool) -> Host {
    let m = crate::menu_layout::Screen { w: 1920.0, h: 1080.0, unit: 1.35, safe: 27.0, compact, bar: false };
    let mut host = Host { mod_id: "test".into(), surface: 1, ..Host::default() };
    m.place_page(&mut host, 1.0);
    host
}

fn menu_input(compact: bool, nav: u32) -> Input {
    Input {
        flags: flag::MENU_OPEN | flag::HOSTED,
        nav,
        dt: 1.0 / 60.0,
        host: Some(menu_of(compact)),
        ..Input::default()
    }
}

/// Whether the player's asks so far leave the menu compact.
fn is_compact(u: &mut Ui) -> bool {
    u.core.output().compacts % 2 == 1
}

#[test]
fn the_compact_key_toggles_the_hosted_menu_but_not_while_typing_or_binding() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"flexDirection": "column"}], ["create", 1, "Box", {"style": 1}],
        ["style", 91, {"size": {"width": 540, "height": 60}}], ["create", 2, "TextInput", {"style": 91, "onChange": true}], ["create", 3, "Keybind", {"style": 91, "onChange": true}], ["insert", 1, 2, 0], ["insert", 1, 3, 0],
        ["mount", 1, "settings", null]]));
    u.tick(&Input { nav: navb::COMPACT, ..Input::default() });
    assert!(!is_compact(&mut u), "no menu: nothing");
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 2)));
    u.tick(&menu_input(false, navb::COMPACT));
    assert!(is_compact(&mut u));
    assert_eq!(u.core.focused().1, Some((1, 2)), "the focus stays");
    u.tick(&menu_input(true, navb::COMPACT));
    assert!(!is_compact(&mut u), "and back");
    u.tick(&menu_input(false, navb::CONFIRM));
    assert_ne!(u.core.output().flags & out::TEXT, 0, "typing");
    u.tick(&menu_input(false, navb::COMPACT));
    assert!(!is_compact(&mut u), "not while a text is typed");
    assert_ne!(u.core.output().flags & out::TEXT, 0, "still typing");
    u.tick(&menu_input(false, navb::BACK));
    u.tick(&menu_input(false, navb::DOWN));
    assert_eq!(u.core.focused().1, Some((1, 3)));
    u.tick(&menu_input(false, navb::CONFIRM));
    u.tick(&menu_input(false, navb::COMPACT));
    assert!(!is_compact(&mut u), "not while a Keybind listens");
    u.tick(&menu_input(false, navb::BACK));
    u.tick(&menu_input(false, navb::COMPACT));
    assert!(is_compact(&mut u), "once it has its key");
    // (an output read twice asks once)
    assert_eq!(u.core.output().compacts, u.core.output().compacts);
}

#[test]
fn a_hosted_pages_density_scales_it_eased_with_one_layout() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"height": 60, "width": 400}, "flexShrink": 0}], ["create", 1, "Box", null],
        ["create", 2, "Pressable", {"style": 1, "onPress": true}], ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    for _ in 0..3 {
        u.tick(&menu_input(false, 0));
    }
    let full = u.core.layout_of(1, 2).unwrap();
    u.tick(&menu_input(true, 0));
    let small = u.core.layout_of(1, 2).unwrap();
    assert!(
        (small[2] - full[2] * 0.625).abs() < 0.01 && (small[3] - full[3] * 0.625).abs() < 0.01,
        "{full:?} {small:?}"
    );
    let h = u.core.hit((1, 2)).unwrap().rect;
    assert!((h[2] - h[0] - 250.0).abs() < 0.5, "the pointer's and the focus's box too: {h:?}");
    // (its picture eases from the full size: frames, no more layouts)
    let (layouts, frames) = (u.core.work.layouts, u.core.work.frames);
    for _ in 0..30 {
        u.tick(&menu_input(true, 0));
    }
    assert!(u.core.work.frames > frames + 5, "it moved");
    assert_eq!(u.core.work.layouts, layouts, "laid out once");
    let frames = u.core.work.frames;
    u.tick(&menu_input(true, 0));
    assert_eq!(u.core.work.frames, frames, "and still");
    // (toggled back on its way: its picture goes on from where it shows, no jump)
    let shown = |f: &Frame| f.list.quads[0].rect[2] - f.list.quads[0].rect[0];
    u.tick(&menu_input(false, 0));
    let mut was = shown(&u.tick(&menu_input(false, 0)).unwrap());
    for _ in 0..3 {
        was = shown(&u.tick(&menu_input(false, 0)).unwrap());
    }
    let turned = shown(&u.tick(&menu_input(true, 0)).unwrap());
    assert!((turned - was).abs() < 60.0, "no jump: {was} to {turned}");
}

#[test]
fn compact_is_not_toggled_while_the_pointer_holds_a_slider() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["style", 1, {"size": {"width": 400, "height": 60}}],
        ["create", 2, "Slider", {"style": 1, "min": 0, "max": 10, "value": 5, "onChange": true}], ["insert", 1, 2, 0],
        ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    let p = u.core.middle_of((1, 2)).unwrap();
    let held = |nav, pressed| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer: p,
        pressed,
        buttons: button::LEFT,
        ..menu_input(false, nav)
    };
    u.tick(&held(0, button::LEFT));
    u.tick(&held(navb::COMPACT, 0));
    assert!(!is_compact(&mut u), "the thumb held: not now");
}

#[test]
fn slider_checkbox_and_search_hover_have_a_fill_and_no_outline() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"size": {"width": 300, "height": 60}}],
        ["style", 2, {"size": {"width": 300, "height": 60}, "hover": {"background": "$hover"}}],
        ["create", 2, "Slider", {"style": 1, "min": 0, "max": 100, "value": 25, "onChange": true}],
        ["style", 3, {"size": {"width": 180, "height": 12}, "margin": {"left": 24, "top": 24}}],
        ["create", 5, "Box", {"style": 3, "part": "track"}], ["insert", 2, 5, 0],
        ["style", 4, {"size": {"width": 26, "height": 26}, "margin": {"left": 32}}],
        ["create", 6, "Box", {"style": 4, "part": "thumb"}], ["insert", 5, 6, 0],
        ["create", 3, "Pressable", {"style": 1, "focusRow": true, "onPress": true}],
        ["create", 4, "TextInput", {"style": 2, "focusKey": "@search", "onChange": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let fill = u.core.color("$hover").unwrap();
    for id in 2..=4 {
        let r = u.core.hit((1, id)).unwrap().rect;
        let mid = u.core.middle_of((1, id)).unwrap();
        let frame = u.tick(&Core::pointer_input(mid)).unwrap();
        let mut fills = frame.list.quads.iter().filter(|q| q.color == fill);
        if id == 2 {
            let track = fills.next().expect("slider track hover").rect;
            assert!(track[0] > r[0] && track[2] < r[0] + (r[2] - r[0]) * 0.8, "keep the value clear");
            assert!(track[1] > r[1] && track[3] < r[3], "hug the track");
            assert!(fills.next().is_none());
        } else {
            assert!(fills.any(|q| q.rect == r), "fill on {id}");
        }
        assert!(
            !frame.list.quads.iter().any(|q| q.rect == r && q.border_color[3] > 0.0 && q.border[0] > 0.0),
            "edge on {id}"
        );
    }
    let slider = u.core.hit((1, 2)).unwrap();
    let [l, t, r, b] = slider.thumb.unwrap();
    let value = [slider.rect[2] - 5.0, (t + b) * 0.5];
    let mid = u.core.middle_of((1, 2)).unwrap();
    u.tick(&Core::pointer_input(mid));
    let frame = u.tick(&Core::pointer_input([(l + r) * 0.5, (t + b) * 0.5])).unwrap();
    let mut fills = frame.list.quads.iter().filter(|q| q.color == fill);
    let halo = fills.next().expect("thumb hover").rect;
    assert!(halo[0] < l && halo[2] > r && halo[2] < mid[0]);
    assert!(fills.next().is_none(), "only the thumb");
    let frame = u.tick(&Core::pointer_input(value)).unwrap();
    assert!(!frame.list.quads.iter().any(|q| q.color == fill), "the value stays clear");
}

#[test]
fn a_control_that_is_its_own_row_has_no_edge_under_the_pointer() {
    for compact in [false, true] {
        let mut u = Ui::new();
        u.commit(
            json!([["style", 1, {"flexDirection": "column"}], ["style", 2, {"size": {"width": 200, "height": 60}}],
            ["create", 1, "Box", {"style": 1}],
            ["create", 2, "Pressable", {"style": 2, "onPress": true, "focusKey": "first"}],
            ["create", 3, "Pressable", {"style": 2, "onPress": true, "focusKey": "check", "focusRow": true}],
            ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "settings", null]]),
        );
        let tick = |u: &mut Ui, i: Input| {
            u.tick(&i);
            u.tick(&Input { nav: 0, pressed: 0, released: 0, keys: Vec::new(), ..i });
        };
        let outlined = |u: &Ui, id: u32| {
            let r = u.core.hit((1, id)).unwrap().rect;
            let painted = &u.core.roots[&(1, 1)].painted;
            painted.list.quads.iter().any(|q| q.rect == r && q.border[0] > 0.0 && q.border_color[3] > 0.0)
        };
        tick(&mut u, menu_input(compact, 0));
        let i = Input {
            flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
            pointer: u.core.middle_of((1, 3)).unwrap(),
            ..menu_input(compact, 0)
        };
        tick(&mut u, i);
        assert!(!outlined(&u, 3), "hovered: no edge");
        tick(&mut u, menu_input(compact, navb::DOWN));
        assert!(outlined(&u, 3), "a key: the focus's edge");
    }
}

#[test]
fn a_sections_title_is_outlined_by_the_keys_and_the_pads_focus_alone() {
    for compact in [false, true] {
        let mut u = Ui::new();
        u.commit(
            json!([["style", 1, {"flexDirection": "column"}], ["style", 2, {"size": {"width": 200, "height": 60}}],
            ["create", 1, "Box", {"style": 1}],
            ["create", 2, "Pressable", {"style": 2, "onPress": true, "selected": true, "focusKey": "@section:A"}],
            ["create", 3, "Pressable", {"style": 2, "onPress": true, "focusKey": "row"}],
            ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "settings", null]]),
        );
        let tick = |u: &mut Ui, i: Input| {
            u.tick(&i);
            u.tick(&Input { nav: 0, pressed: 0, released: 0, keys: Vec::new(), ..i });
        };
        // (its box's edge, drawn: the quads of it with a border that shows)
        let outlined = |u: &Ui, id: u32| {
            let r = u.core.hit((1, id)).unwrap().rect;
            let painted = &u.core.roots[&(1, 1)].painted;
            painted.list.quads.iter().any(|q| q.rect == r && q.border[0] > 0.0 && q.border_color[3] > 0.0)
        };
        let at = |u: &Ui, id: u32, pressed: u32, released: u32| Input {
            flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
            pointer: u.core.middle_of((1, id)).unwrap(),
            pressed,
            released,
            ..menu_input(compact, 0)
        };
        tick(&mut u, menu_input(compact, 0));
        assert!(!outlined(&u, 2) && outlined(&u, 3), "the focus starts on the row");
        let i = at(&u, 2, 0, 0);
        tick(&mut u, i);
        assert!(!outlined(&u, 2), "hovered: no outline");
        let i = at(&u, 3, 0, 0);
        tick(&mut u, i);
        assert!(outlined(&u, 3), "a row's is the pointer's too");
        let i = at(&u, 2, button::LEFT, 0);
        tick(&mut u, i);
        let i = at(&u, 2, 0, button::LEFT);
        tick(&mut u, i);
        assert!(!outlined(&u, 2), "clicked: no outline");
        assert_eq!(u.core.focused().1, Some((1, 2)), "its row was the focus's: the keys go on from the title");
        tick(&mut u, menu_input(compact, navb::UP));
        assert!(outlined(&u, 2), "a key: the focus's");
        let i = at(&u, 3, 0, 0);
        tick(&mut u, i);
        assert!(!outlined(&u, 2), "the mouse takes over: gone");
        let pad = Input { flags: flag::MENU_OPEN | flag::HOSTED | flag::PAD, ..menu_input(compact, navb::UP) };
        tick(&mut u, pad);
        assert!(outlined(&u, 2), "the pad: the focus's");
    }
}

#[test]
fn what_is_not_shown_costs_nothing_and_a_page_keeps_its_place() {
    let mut u = Ui::new();
    let mut ops = vec![
        json!(["style", 1, {"size": {"width": 400, "height": 200}}]),
        json!(["style", 2, {"display": "none"}]),
        json!(["style", 3, {"size": {"width": 200, "height": 60}, "flexShrink": 0}]),
        json!(["create", 1, "Box", null]),
        json!(["mount", 1, "settings", null]),
    ];
    for (page, first) in [("a", 10u32), ("b", 30u32)] {
        ops.push(json!(["create", first, "Scroll", {"style": if page == "a" { json!([1]) } else { json!([1, 2]) }, "page": page}]));
        ops.push(json!(["insert", 1, first, 0]));
        for n in 1..=8 {
            let id = first + n;
            ops.push(
                json!(["create", id, "Pressable", {"style": 3, "onPress": true, "focusKey": format!("{page}{n}")}]),
            );
            ops.push(json!(["insert", first, id, 0]));
        }
    }
    u.commit(json!(ops));
    let settle = |u: &mut Ui| {
        for _ in 0..90 {
            u.tick(&menu_input(false, 0));
        }
    };
    settle(&mut u);
    assert!(u.core.layout_of(1, 31).is_none(), "the page not shown: not laid out");
    assert_eq!(u.core.focused().1, Some((1, 11)));
    for _ in 0..5 {
        u.tick(&menu_input(false, navb::DOWN));
    }
    settle(&mut u);
    let off = u.core.scroll_of((1, 10)).0;
    assert!(off > 10.0, "scrolled: {off}");
    u.commit(json!([["set", 10, {"style": [1, 2]}], ["set", 30, {"style": [1]}]]));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 31)), "the other page's first");
    assert!(u.core.layout_of(1, 11).is_none());
    u.commit(json!([["set", 30, {"style": [1, 2]}], ["set", 10, {"style": [1]}]]));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 16)), "come back to: its control");
    assert!((u.core.scroll_of((1, 10)).0 - off).abs() < 0.01, "and its scroll, from the first frame");
    // (a Scroll made anew for the page: its place by its name)
    u.commit(json!([["remove", 10], ["create", 50, "Scroll", {"style": [1], "page": "a"}], ["insert", 1, 50, 0]]));
    for n in 1..=8 {
        u.commit(json!([["create", 50 + n, "Pressable", {"style": 3, "onPress": true, "focusKey": format!("a{n}")}],
            ["insert", 50, 50 + n, 0]]));
    }
    u.tick(&menu_input(false, 0));
    assert!((u.core.scroll_of((1, 50)).0 - off).abs() < 0.01, "{:?}", u.core.scroll_of((1, 50)));
    assert_eq!(u.core.focused().1, Some((1, 56)));
}

#[test]
fn a_windows_density_scales_its_box_and_its_controls() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 600, "x": 100, "y": 100, "density": 0.5}],
        ["create", 2, "Pressable", {"onPress": true}], ["insert", 1, 2, 0], ["mount", 1, "window", null]]));
    u.tick(&Input::default());
    let w = u.core.windows();
    assert_eq!(w[0]["width"].as_f64(), Some(300.0), "{w}");
    assert_eq!(w[0]["x"].as_f64(), Some(100.0), "where it was put");
    let h = u.core.hit((1, 2)).unwrap().rect;
    assert!(h[0] >= 100.0 && h[2] <= 400.0, "inside it: {h:?}");
}

#[test]
fn a_fullscreen_windows_density_above_one_lays_it_out_in_the_screen_over_it() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 200, "height": 60}}],
        ["create", 1, "Window", {"title": "W", "fullscreen": true, "density": 1.25}],
        ["create", 2, "Pressable", {"style": 1, "onPress": true}], ["insert", 1, 2, 0], ["mount", 1, "window", null]]));
    u.tick(&Input::default());
    let w = u.core.windows();
    assert_eq!((w[0]["x"].as_f64(), w[0]["y"].as_f64()), (Some(0.0), Some(0.0)), "{w}");
    assert_eq!((w[0]["width"].as_f64(), w[0]["height"].as_f64()), (Some(1920.0), Some(1080.0)), "the screen: {w}");
    let h = u.core.hit((1, 2)).unwrap().rect;
    assert!(((h[2] - h[0]) - 250.0).abs() < 0.01 && ((h[3] - h[1]) - 75.0).abs() < 0.01, "its control larger: {h:?}");
}

#[test]
fn an_inert_boxs_controls_take_no_focus_and_no_pointer() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 200, "height": 60}}], ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"style": 1, "onPress": true}], ["create", 3, "Box", {"inert": true}],
        ["create", 4, "Pressable", {"style": 1, "onPress": true}],
        ["create", 5, "Pressable", {"style": 1, "onPress": true}], ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 3, 4, 0],
        ["insert", 1, 5, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert!(u.core.hit((1, 4)).is_none(), "no place to hit");
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 5)), "walked past");
    u.commit(json!([["set", 3, {"inert": null}]]));
    u.tick(&Input::default());
    assert!(u.core.hit((1, 4)).is_some());
}

#[test]
fn a_pages_focus_starts_at_its_first_row_not_its_sections_title() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"flexDirection": "column"}], ["style", 2, {"size": {"width": 200, "height": 60}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Pressable", {"style": 2, "onPress": true, "focusKey": "@section:A"}],
        ["create", 3, "Pressable", {"style": 2, "onPress": true}], ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 3)));
    u.tick(&menu_input(false, navb::UP));
    assert_eq!(u.core.focused().1, Some((1, 2)), "Up reaches the title");
}

#[test]
fn a_pages_focus_starts_at_its_first_row_not_a_search_over_it() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"flexDirection": "column"}], ["style", 2, {"size": {"width": 200, "height": 60}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "TextInput", {"style": 2, "value": "", "focusKey": "@search"}],
        ["create", 3, "Pressable", {"style": 2, "onPress": true}], ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 3)));
    u.tick(&menu_input(false, navb::UP));
    assert_eq!(u.core.focused().1, Some((1, 2)), "Up reaches the search");
}

#[test]
fn down_from_a_tab_bar_passes_a_search_over_the_rows_and_up_reaches_it() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"flexDirection": "column"}], ["style", 2, {"size": {"width": 200, "height": 60}}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Tabs", {"titles": ["A", "B"], "selected": 0}],
        ["create", 5, "Box", {"style": 1}], ["create", 3, "TextInput", {"style": 2, "value": "", "focusKey": "@search"}],
        ["create", 4, "Pressable", {"style": 2, "onPress": true}], ["insert", 1, 2, 0], ["insert", 2, 5, 0],
        ["insert", 5, 3, 0], ["insert", 5, 4, 0], ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 4)), "the first row");
    u.tick(&menu_input(false, navb::UP));
    assert_eq!(u.core.focused().1, Some((1, 3)), "Up: the search");
    u.tick(&menu_input(false, navb::UP));
    assert_eq!(u.core.focused().1, Some((1, 2)), "Up again: the tab bar");
    u.tick(&menu_input(false, navb::DOWN));
    assert_eq!(u.core.focused().1, Some((1, 4)), "Down: the first row, the search passed");
}

#[test]
fn a_search_drawn_before_the_rows_does_not_take_the_pages_first_focus() {
    // (the Insert menu's first paint: the search and the tab bar, its rows read a frame later)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "TextInput", {"value": "", "focusKey": "@search"}],
        ["create", 3, "Tabs", {"titles": ["A", "B"], "selected": 0}], ["insert", 1, 2, 0], ["insert", 1, 3, 0],
        ["mount", 1, "settings", null]]));
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    assert_ne!(u.core.focused().1, Some((1, 2)), "not the search");
    u.commit(json!([["create", 4, "Pressable", {"onPress": true}], ["insert", 3, 4, 0]]));
    u.tick(&menu_input(false, 0));
    u.tick(&menu_input(false, 0));
    assert_eq!(u.core.focused().1, Some((1, 4)), "the first row, once drawn");
}

#[test]
fn a_header_tabs_button_is_lower_than_the_bar_and_as_the_launchers() {
    let theme = crate::style::Theme::default();
    for (bar, s) in [(76.0, 1.0), (57.0, 0.625), (50.0, 0.667), (102.0, 1.333)] {
        let b = crate::paint::tab_button(&theme, [100.0, 220.0], [0.0, bar], s);
        assert!(b[3] - b[1] < bar && b[1] > 0.0 && b[3] < bar, "in {bar}: {b:?}");
        assert!(b[0] > 100.0 && b[2] < 220.0, "a gap between two");
    }
    let b = crate::paint::tab_button(&theme, [0.0, 100.0], [0.0, 94.5], 1.0);
    assert_eq!(b[3] - b[1], 57.0, "42 of the launcher's px in its 70 high header");
}

#[test]
fn a_cards_tokens_are_the_launchers_black_at_90_and_70_percent() {
    let u = Ui::new();
    let is = |t: &str, hex: &str| assert_eq!(u.core.color(t), u.core.color(hex), "{t}");
    is("$card", "#0d0a08e6");
    is("$cardCompact", "#0d0a08b3");
    for n in 0..3 {
        let t = crate::style::Theme::by_number(n, 1);
        let a = |k| t.color(crate::style::Color::Token(k))[3];
        assert!((a(crate::style::ColorToken::Card) - 0.9).abs() < 0.005, "theme {n}");
        assert!((a(crate::style::ColorToken::CardCompact) - 0.7).abs() < 0.005, "theme {n}");
    }
}

#[test]
fn a_shadow_is_cut_out_under_its_box() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 200}, "background": "$card",
        "boxShadow": {"x": 0, "y": 6, "blur": 24, "color": "#000000"}}], ["create", 1, "Box", {"style": 1}],
        ["mount", 1, "hud", {"region": "center"}]]));
    let f = u.tick(&Input::default()).unwrap();
    let q = f.list.quads.iter().find(|q| q.kind == crate::draw::quad::SHADOW).expect("its shadow");
    let b = f.list.quads.iter().find(|q| q.kind == crate::draw::quad::SHAPE).expect("its fill");
    assert_eq!(q.uv, b.rect, "none of it under the box");
    // (on the screen: the card's own opacity in its middle and near its edge, the shadow as before outside it)
    let at = |f: &Frame, x: f32, y: f32| {
        let p = crate::reference::render(f, &crate::reference::Textures::default());
        p.px[(y as usize) * p.width as usize + x as usize]
    };
    let [x0, y0, x1, y1] = b.rect;
    for (x, y) in [((x0 + x1) * 0.5, (y0 + y1) * 0.5), (x0 + 4.0, (y0 + y1) * 0.5), ((x0 + x1) * 0.5, y1 - 4.0)] {
        let a = at(&f, x, y)[3];
        assert!((a - 0.9).abs() < 0.005, "90% at {x},{y}: {a}");
    }
    let mut whole = f.clone();
    whole.list.quads.iter_mut().filter(|q| q.kind == crate::draw::quad::SHADOW).for_each(|q| q.uv = [0.0; 4]);
    for (x, y) in [(x0 - 2.0, y0 + 50.0), (x1 + 8.0, y1 + 5.0), ((x0 + x1) * 0.5, y1 + 12.0), (x0 + 20.0, y0 - 6.0)] {
        assert_eq!(at(&f, x, y), at(&whole, x, y), "the same outside, at {x},{y}");
    }
    u.commit(json!([["style", 2, {"size": {"width": 300, "height": 200}, "background": "$cardCompact",
        "boxShadow": {"x": 0, "y": 6, "blur": 24, "color": "#000000"}}], ["set", 1, {"style": 2}]]));
    let f = u.tick(&Input::default()).unwrap();
    let a = at(&f, (x0 + x1) * 0.5, (y0 + y1) * 0.5)[3];
    assert!((a - 0.7).abs() < 0.005, "70% compact: {a}");
}

/// The host's input as the renderer sends it (vk_ui.cpp: a pad's D-pad as nav bits with MKW_UI_IN_PAD, a key as its VK
/// in `keys` and nav bits): the output's mode, which the Insert menu's controller bar follows (out::POINTER clear: the
/// keys' or the pad's hints; out::PAD: the pad's).
#[test]
fn the_output_says_the_last_inputs_mode_keys_pad_or_pointer() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    assert_eq!(u.core.output().flags & out::POINTER, 0, "the keys' mode at the start (a key opened it)");
    u.tick(&Input { pointer: [300.0, 300.0], flags: flag::POINTER_IN, ..Input::default() });
    assert_ne!(u.core.output().flags & out::POINTER, 0, "the pointer moved");
    // (a key the renderer took from the window: its VK, Down as a nav bit)
    u.tick(&Input { pointer: [300.0, 300.0], keys: vec![0x28], nav: navb::DOWN, ..Input::default() });
    let f = u.core.output().flags;
    assert_eq!(f & out::POINTER, 0, "a key: the keys' mode");
    assert_eq!(f & out::PAD, 0, "not the pad's");
    u.tick(&Input { pointer: [400.0, 300.0], flags: flag::POINTER_IN, ..Input::default() });
    // (the pad's D-pad: nav bits, MKW_UI_IN_PAD)
    u.tick(&Input { pointer: [400.0, 300.0], nav: navb::UP, flags: flag::PAD, ..Input::default() });
    let f = u.core.output().flags;
    assert_eq!(f & out::POINTER, 0, "the pad: no pointer");
    assert_ne!(f & out::PAD, 0, "the pad's mode");
    // (a key that is no move (a letter): still the keys')
    u.tick(&Input { pointer: [500.0, 300.0], flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input { pointer: [500.0, 300.0], keys: vec![u16::from(b'Q')], ..Input::default() });
    assert_eq!(u.core.output().flags & out::POINTER, 0);
}

/// A drift moves a node by the present clock alone: the same time reached by presents of any length (30, 60 or 144 a
/// second, or one long one) gives the same move, and a new `since` takes it over at once; `repeat` starts it again.
#[test]
#[allow(clippy::cast_possible_truncation)]
fn a_drift_moves_by_the_present_clock_whatever_the_frame_rate() {
    let at = |dts: &[f32]| {
        let mut u = Ui::new();
        u.commit(json!([["style", 1, {"size": {"width": 10, "height": 10}, "background": "#ffffff",
                "drift": {"x": -100, "y": 50, "since": 1000}}],
            ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null]]));
        let mut now = 1_000_000_000_i64;
        u.tick(&Input { now_ns: now, dt: 0.0, ..Input::default() });
        for &dt in dts {
            now += (f64::from(dt) * 1e9) as i64;
            u.tick(&Input { now_ns: now, dt, ..Input::default() });
        }
        let l = u.core.look_of(1, 1).unwrap();
        (l["translate"][0].as_f64().unwrap(), l["translate"][1].as_f64().unwrap())
    };
    let thirty = at(&[1.0 / 30.0; 30]);
    let sixty = at(&[1.0 / 60.0; 60]);
    let fast = at(&[1.0 / 144.0; 144]);
    let once = at(&[1.0]);
    for (x, y) in [thirty, sixty, fast, once] {
        assert!((x + 100.0).abs() < 0.5 && (y - 50.0).abs() < 0.5, "a second's move: ({x}, {y})");
    }
    // (taken over: a new since moves it from there; repeat starts it again each period)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 10, "height": 10}, "drift": {"x": 10, "since": 0,
            "repeat": {"every": 500}}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "hud", null]]));
    u.tick(&Input { now_ns: 1_250_000_000, dt: 0.0, ..Input::default() });
    let x = u.core.look_of(1, 1).unwrap()["translate"][0].as_f64().unwrap();
    assert!((x - 2.5).abs() < 0.01, "1250 ms modulo 500, at 10 px a second: {x}");
    u.commit(json!([["style", 2, {"size": {"width": 10, "height": 10}, "drift": {"x": 10, "since": 1250}}],
        ["set", 1, {"style": 2}]]));
    u.tick(&Input { now_ns: 1_350_000_000, dt: 0.1, ..Input::default() });
    let x = u.core.look_of(1, 1).unwrap()["translate"][0].as_f64().unwrap();
    assert!((x - 1.0).abs() < 0.01, "from the new since: {x}");
    assert!(u.core.output().flags & out::ANIMATING != 0, "drifting: animating, painted again each present");
}

/// The cursor's shape is what a click under the pointer would do, a node's own `cursor` over its kind's; the arrow
/// with the keys, with the pointer away and over nothing.
#[test]
fn the_cursor_shows_what_a_click_under_the_pointer_does() {
    use crate::input::cursor as c;
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"size": {"width": 300, "height": 60}, "flexShrink": 0}],
        ["create", 2, "Pressable", {"onPress": true, "style": 1}],
        ["create", 3, "TextInput", {"value": "x", "onChange": true, "style": 1}],
        ["create", 4, "Slider", {"min": 0, "max": 10, "step": 1, "value": 5, "onChange": true, "style": 1}],
        ["create", 5, "Pressable", {"onPress": true, "disabled": true, "style": 1}],
        ["create", 6, "Canvas", {"style": 1}],
        ["create", 7, "Canvas", {"style": 1, "cursor": "crosshair"}],
        ["create", 8, "Pressable", {"onPress": true, "style": 1, "cursor": "not-allowed"}],
        ["create", 9, "Compare", {"value": 0.5, "style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["insert", 1, 5, 0], ["insert", 1, 6, 0],
        ["insert", 1, 7, 0], ["insert", 1, 8, 0], ["insert", 1, 9, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let mid = |u: &Ui, id: u32| {
        let r = u.core.hit((1, id)).unwrap().visible;
        [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5]
    };
    let over = |u: &mut Ui, p: [f32; 2]| {
        u.tick(&Input { pointer: p, flags: flag::POINTER_IN, ..Input::default() });
        u.core.output().cursor
    };
    for (id, want) in [
        (2, c::POINTER),
        (3, c::TEXT),
        (4, c::POINTER),
        (5, c::DEFAULT),
        (6, c::DEFAULT),
        (7, c::CROSSHAIR),
        (8, c::NOT_ALLOWED),
        (9, c::EW_RESIZE),
    ] {
        let p = mid(&u, id);
        assert_eq!(over(&mut u, p), want, "over {id}");
        assert_eq!(u.core.output().c().cursor, want, "its C view");
    }
    // (a Window's own: the close box a hand, the title bar the arrow; outside every window the arrow)
    let w = u.core.window_frame((1, 1)).unwrap();
    assert_eq!(over(&mut u, [w[2] - 4.0, w[1] + 4.0]), c::POINTER, "the close box");
    assert_eq!(over(&mut u, [w[0] + 40.0, w[1] + 4.0]), c::DEFAULT, "the title bar");
    assert_eq!(over(&mut u, [w[2] + 200.0, w[3] + 200.0]), c::DEFAULT, "outside");
    // (the pointer gone, and the keys' mode, give the arrow back over a button)
    let p = mid(&u, 2);
    assert_eq!(over(&mut u, p), c::POINTER);
    u.tick(&Input { pointer: p, ..Input::default() });
    assert_eq!(u.core.output().cursor, c::DEFAULT, "the pointer left the window");
    assert_eq!(over(&mut u, [p[0] + 10.0, p[1]]), c::POINTER);
    u.tick(&Input { pointer: [p[0] + 10.0, p[1]], flags: flag::POINTER_IN, nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.output().cursor, c::DEFAULT, "the keys' mode");
    // (a Slider's thumb dragged: left and right, wherever the pointer goes)
    let s = mid(&u, 4);
    let press =
        Input { pointer: s, pressed: button::LEFT, buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&press);
    let away = [s[0], s[1] + 400.0];
    u.tick(&Input { pointer: away, buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(u.core.output().cursor, c::EW_RESIZE, "dragging the slider");
    u.tick(&Input { pointer: away, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert_ne!(u.core.output().cursor, c::EW_RESIZE, "let go");
    // (a row's name beside a checkbox: a click there presses it, so a hand)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"flexDirection": "row", "size": {"width": 500}}],
        ["style", 2, {"size": {"width": 200, "height": 40}}], ["style", 3, {"size": {"width": 40, "height": 40}}],
        ["create", 2, "Box", {"style": 1}], ["create", 3, "Text", {"style": 2}], ["text", 3, "Fullscreen"],
        ["create", 4, "Pressable", {"onPress": true, "style": 3}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let r = u.core.hit((1, 4)).unwrap().visible;
    assert_eq!(over(&mut u, [r[0] - 100.0, (r[1] + r[3]) * 0.5]), c::POINTER, "its row's name");
}

/// A drift with no `since` starts where the node first drifts, and keeps that start while it drifts on.
#[test]
fn a_drift_with_no_since_starts_when_the_node_first_drifts() {
    let d = crate::anim::drift(&serde_json::json!({"x": 10}), "drift").unwrap();
    let first = d.settle(None, 5000.0);
    assert!((first.since - 5000.0).abs() < 1e-9);
    assert!((d.settle(Some(first), 9000.0).since - 5000.0).abs() < 1e-9);
}

/// B13: a Keybind listening says so to the host (which then sends the modifiers too), takes Shift, Caps Lock and a mouse
/// button pressed after it began as its key, and Delete clears it.
#[test]
fn a_listening_keybind_takes_modifiers_and_mouse_buttons_and_delete_clears_it() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 60}}], ["create", 2, "Keybind", {"style": 91, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let listen = |u: &mut Ui| {
        u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
        assert_ne!(u.core.output().flags & out::LISTENS, 0, "listening, said to the host");
    };
    let changes = |u: &mut Ui| -> Vec<Payload> {
        u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).map(|e| e.payload).collect()
    };
    for (code, name) in [(0x10u16, "Shift"), (0x14, "CapsLock"), (0xA2, "LCtrl")] {
        listen(&mut u);
        u.tick(&Input { keys: vec![code], ..Input::default() });
        assert_eq!(changes(&mut u), [Payload::Text(name.into())]);
        assert_eq!(u.core.output().flags & out::LISTENS, 0, "it has its key");
    }
    listen(&mut u);
    u.tick(&Input { pressed: button::RIGHT, buttons: button::RIGHT, ..Input::default() });
    assert_eq!(changes(&mut u), [Payload::Text("MouseRight".into())]);
    listen(&mut u);
    u.tick(&Input { keys: vec![vk::DELETE], ..Input::default() });
    assert_eq!(changes(&mut u), [Payload::Text(String::new())], "Delete clears it");
}

/// #3226: a Keybind listening takes the mouse's side buttons as Mouse4 and Mouse5, as it takes the other buttons; a side
/// button pressed while no Keybind listens presses nothing (only the left button clicks).
#[test]
fn a_listening_keybind_takes_the_mouse_side_buttons() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 60}}], ["create", 2, "Keybind", {"style": 91, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let events = |u: &mut Ui| -> Vec<(Ev, Payload)> {
        u.core.take_events().into_iter().filter(|e| e.node == 2).map(|e| (e.kind, e.payload)).collect()
    };
    for (bit, name) in [(button::X1, "Mouse4"), (button::X2, "Mouse5")] {
        u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
        assert_ne!(u.core.output().flags & out::LISTENS, 0, "listening");
        events(&mut u);
        u.tick(&Input { pressed: bit, buttons: bit, ..Input::default() });
        assert_eq!(events(&mut u), [(Ev::Change, Payload::Text(name.into()))], "{name}");
        assert_eq!(u.core.output().flags & out::LISTENS, 0, "{name}: it has its key");
        u.tick(&Input { released: bit, ..Input::default() });
    }
    // (not listening: the side button over the Keybind neither starts it listening nor changes it)
    let r = u.core.hit((1, 2)).unwrap().rect;
    let p = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    for bit in [button::X1, button::X2] {
        u.tick(&Input { pointer: p, pressed: bit, buttons: bit, flags: flag::POINTER_IN, ..Input::default() });
        u.tick(&Input { pointer: p, released: bit, flags: flag::POINTER_IN, ..Input::default() });
        assert_eq!(u.core.output().flags & out::LISTENS, 0, "a side button is no click");
        assert!(events(&mut u).iter().all(|(k, _)| *k != Ev::Change && *k != Ev::Press));
    }
}

/// A Keybind with wheel (a mod's action's) listening takes a notch of the wheel as WheelUp or WheelDown; one without
/// (the game's controls, read held) lets the wheel by and keeps listening.
#[test]
fn a_listening_keybind_with_wheel_takes_a_notch_and_one_without_does_not() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 120}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true, "wheel": true}],
        ["create", 3, "Keybind", {"style": 91, "onChange": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let changes = |u: &mut Ui, node: u32| -> Vec<Payload> {
        u.core.take_events().into_iter().filter(|e| e.node == node && e.kind == Ev::Change).map(|e| e.payload).collect()
    };
    for (turn, name) in [(1.0, "WheelUp"), (-1.0, "WheelDown")] {
        u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
        assert_ne!(u.core.output().flags & out::LISTENS, 0, "listening");
        changes(&mut u, 2);
        u.tick(&Input { wheel: [0.0, turn], ..Input::default() });
        assert_eq!(changes(&mut u, 2), [Payload::Text(name.into())], "{name}");
        assert_eq!(u.core.output().flags & out::LISTENS, 0, "{name}: it has its key");
    }
    // (the one without wheel: the notch is no key, and it still listens for one)
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(u.core.focused().1, Some((1, 3)), "the second Keybind");
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    changes(&mut u, 3);
    u.tick(&Input { wheel: [0.0, 1.0], ..Input::default() });
    assert!(changes(&mut u, 3).is_empty(), "no wheel key without wheel");
    assert_ne!(u.core.output().flags & out::LISTENS, 0, "still listening");
}

/// A pad Keybind listens for the controller's inputs: given wheel too, a notch of the wheel is no input of its own, and
/// it keeps listening (the caller wants a controller's button, never WheelUp).
#[test]
fn a_pad_keybind_with_wheel_lets_the_wheel_by() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 120}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true, "pad": true, "wheel": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
    assert_ne!(u.core.output().flags & out::LISTENS, 0, "listening");
    u.core.take_events();
    u.tick(&Input { wheel: [0.0, 1.0], ..Input::default() });
    let changes: Vec<Payload> =
        u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).map(|e| e.payload).collect();
    assert!(changes.is_empty(), "no WheelUp for a controller's input: {changes:?}");
    assert_ne!(u.core.output().flags & out::LISTENS, 0, "still listening");
}

/// A pad Keybind (`pad`: a keybind setting's second field in the Mods tab) takes the controller's buttons, never a key
/// (the setting's check refuses a key's name as a `pad`: "\"pad\" is a button's name"). The inputs pressed while it
/// listens are its chord, named by `binds::chord::name` once all are let go; the button held as it began (the A that
/// started it) is no part of it; the controller's moves do nothing meanwhile (B is a button to take). The keyboard's
/// Esc stops it, Delete clears it. A key Keybind still takes a key.
#[test]
fn a_pad_keybind_keeps_the_let_gos_between_two_ticks() {
    // (presents the UI did not take yet are merged into one tick: Left, nothing, Right was dpadLeft+dpadRight)
    // (the controller's own inputs, HOS_PAD_*: the game's A on the right one, B on the bottom one, the defaults)
    const A: u32 = 1 << 1;
    const B: u32 = 1;
    const L: u32 = 1 << 9;
    const R: u32 = 1 << 10;
    const LEFT: u32 = 1 << 13;
    const UP: u32 = 1 << 11;
    const RIGHT: u32 = 1 << 14;
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true, "pad": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let changes = |u: &mut Ui| -> Vec<Payload> {
        u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).map(|e| e.payload).collect()
    };
    let pad = |pad: u32| Input { pad, flags: flag::PAD, ..Input::default() };
    let merged = |presents: &[u32]| {
        presents.iter().skip(1).fold(pad(presents[0]), |earlier, &p| {
            let mut now = pad(p);
            now.absorb(earlier);
            now
        })
    };
    let listen = |u: &mut Ui| {
        u.tick(&Input { nav: navb::CONFIRM, ..pad(A) });
        u.tick(&pad(0));
        assert!(u.core.output().flags & out::LISTENS_PAD != 0, "listening");
    };
    listen(&mut u);
    let m = merged(&[LEFT, 0, RIGHT]);
    assert_eq!((m.pad, m.pad_trail.iter().collect::<Vec<_>>()), (RIGHT, vec![LEFT, 0]));
    u.tick(&m);
    assert_eq!(changes(&mut u), [Payload::Text("dpadLeft".into())], "Left let go ended it: Right came after");
    u.tick(&pad(0));
    // (several let-gos in one tick: R let go first does not end L+R; then all let go, then Up)
    listen(&mut u);
    u.tick(&merged(&[L | R, R, 0, UP]));
    assert_eq!(changes(&mut u), [Payload::Text("l+r".into())], "ended at the let-go of both, before Up");
    u.tick(&pad(0));
    // (the A that started it let go in the same tick as two taps: the first tap is the button)
    u.tick(&Input { nav: navb::CONFIRM, ..pad(A) });
    u.tick(&merged(&[A, 0, LEFT, 0, RIGHT, 0, UP]));
    assert_eq!(changes(&mut u), [Payload::Text("dpadLeft".into())]);
    u.tick(&pad(0));
    // (a tap between two ticks is still taken)
    listen(&mut u);
    u.tick(&merged(&[B, 0]));
    assert_eq!(changes(&mut u), [Payload::Text("b".into())]);
    // (L, L+R, R, nothing: one chord, let go one button at a time)
    listen(&mut u);
    u.tick(&merged(&[L, L | R, R, 0]));
    assert_eq!(changes(&mut u), [Payload::Text("l+r".into())]);
    // (nothing let go: one chord held, as before)
    listen(&mut u);
    u.tick(&merged(&[L, L | R]));
    u.tick(&pad(0));
    assert_eq!(changes(&mut u), [Payload::Text("l+r".into())]);
    // (the game's window no longer in front: what was held is not let go, nothing is kept)
    listen(&mut u);
    u.tick(&pad(L));
    u.tick(&Input { pad_lost: true, ..pad(0) });
    assert_eq!(changes(&mut u), [], "no chord from a lost front");
    assert!(u.core.output().flags & out::LISTENS == 0, "it stopped");
    // (the trail keeps its first changes; past them, the newest last)
    let mut t = crate::input::PadTrail::default();
    for p in 1..=20 {
        t.push(p);
        t.push(p);
    }
    let kept: Vec<u32> = t.iter().collect();
    assert_eq!(kept.len(), crate::input::PadTrail::N);
    assert_eq!((kept[0], kept[14], kept[15]), (1, 15, 20));
}

#[test]
fn a_pad_keybind_takes_a_chord_of_the_controllers_buttons_not_a_key() {
    // (the controller's own inputs, HOS_PAD_*: the game's A on the right one, B on the bottom one, the defaults)
    const A: u32 = 1 << 1;
    const B: u32 = 1;
    const L: u32 = 1 << 9;
    const R: u32 = 1 << 10;
    const F2: u16 = 0x71;
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true, "pad": true}],
        ["create", 3, "Keybind", {"style": 91, "onChange": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let changes = |u: &mut Ui, node: u32| -> Vec<Payload> {
        u.core.take_events().into_iter().filter(|e| e.node == node && e.kind == Ev::Change).map(|e| e.payload).collect()
    };
    let listens = |u: &mut Ui| u.core.output().flags & out::LISTENS != 0;
    let pad = |pad: u32, nav: u32| Input { pad, nav, flags: flag::PAD, ..Input::default() };
    // (A pressed on it: it listens, the A still held)
    u.tick(&pad(A, navb::CONFIRM));
    assert!(listens(&mut u), "listening");
    u.tick(&Input { keys: vec![F2], nav: 0, pad: A, ..Input::default() });
    assert_eq!(changes(&mut u, 2), [], "a key is no button");
    assert!(listens(&mut u), "still listening after a key");
    // (L with the A still held, then R as the A is let go; L let go first: nothing until R is too)
    u.tick(&pad(A | L, navb::TAB_PREV));
    u.tick(&pad(L | R, navb::TAB_NEXT));
    u.tick(&pad(R, 0));
    assert_eq!(changes(&mut u, 2), [], "a button still held");
    assert!(listens(&mut u), "still listening while a button is held");
    u.tick(&pad(0, 0));
    assert_eq!(changes(&mut u, 2), [Payload::Text("l+r".into())], "the chord, without the A that started it");
    assert!(!listens(&mut u), "it has its chord");
    // (B, the Back button, is a button to take)
    u.tick(&pad(A, navb::CONFIRM));
    u.tick(&pad(0, 0));
    u.tick(&pad(B, navb::BACK));
    assert!(listens(&mut u), "B does not stop it");
    u.tick(&pad(0, 0));
    assert_eq!(changes(&mut u, 2), [Payload::Text("b".into())]);
    // (the keyboard's Esc stops it, Delete clears it)
    u.tick(&pad(A, navb::CONFIRM));
    u.tick(&Input { keys: vec![vk::ESCAPE], nav: navb::BACK, pad: A, ..Input::default() });
    assert!(!listens(&mut u), "Esc stops it");
    assert_eq!(changes(&mut u, 2), []);
    u.tick(&pad(0, 0));
    u.tick(&pad(A, navb::CONFIRM));
    u.tick(&Input { keys: vec![vk::DELETE], nav: navb::RESET, ..Input::default() });
    assert_eq!(changes(&mut u, 2), [Payload::Text(String::new())], "Delete clears it");
    // (a key Keybind, clicked: it takes a key as before)
    let r = u.core.hit((1, 3)).unwrap().rect;
    let p = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: p, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert!(listens(&mut u), "the key Keybind listens");
    u.tick(&Input { pointer: p, keys: vec![F2], flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(changes(&mut u, 3), [Payload::Text("F2".into())], "a key Keybind takes a key");
}

/// A pad Keybind takes the controller's own inputs: one the game's controls are not on (Home, a paddle) is a button
/// too, a face by the letter of the game's face on it, and with nothing pressed it stops by itself, the controller's way
/// out (B is a button to take).
#[test]
fn a_pad_keybind_names_the_controllers_own_inputs_and_stops_by_itself() {
    const SOUTH: u32 = 1;
    const HOME: u32 = 1 << 5;
    const GL: u32 = 1 << 18;
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["style", 91, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true, "pad": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let changes = |u: &mut Ui| -> Vec<Payload> {
        u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).map(|e| e.payload).collect()
    };
    let listens = |u: &mut Ui| u.core.output().flags & out::LISTENS != 0;
    let at = |pad: u32, now_ns: i64| Input { pad, now_ns, flags: flag::PAD, ..Input::default() };
    let listen = |u: &mut Ui, now_ns: i64| {
        u.tick(&Input { nav: navb::CONFIRM, ..at(SOUTH, now_ns) });
        u.tick(&at(0, now_ns + 1));
        assert!(listens(u), "listening");
    };
    listen(&mut u, 1);
    u.tick(&at(HOME | GL, 2));
    u.tick(&at(0, 3));
    assert_eq!(changes(&mut u), [Payload::Text("home+gl".into())]);
    // (the Xbox / PC layout: the bottom button is the game's A)
    listen(&mut u, 10);
    let xbox = Some([1 << 0, 1 << 1, 1 << 2, 1 << 3]);
    u.tick(&Input { pad_faces: xbox, ..at(SOUTH, 11) });
    u.tick(&Input { pad_faces: xbox, ..at(0, 12) });
    assert_eq!(changes(&mut u), [Payload::Text("a".into())]);
    // (nothing pressed for five seconds: it stops, with no change)
    let s = 1_000_000_000;
    listen(&mut u, 20);
    u.tick(&at(0, 20 + 4 * s));
    assert!(listens(&mut u), "still listening after four seconds");
    u.tick(&at(GL, 20 + 4 * s + 1));
    u.tick(&at(GL, 20 + 9 * s + 2));
    assert!(listens(&mut u), "a button held is no quiet");
    u.tick(&at(0, 20 + 9 * s + 3));
    assert_eq!(changes(&mut u), [Payload::Text("gl".into())]);
    listen(&mut u, 30 * s);
    u.tick(&at(0, 30 * s + 2));
    u.tick(&at(0, 35 * s + 3));
    assert!(!listens(&mut u), "five seconds of nothing: it stopped");
    assert_eq!(changes(&mut u), []);
    // (the A that started it held on: no quiet while it is down; let go and pressed again, it is taken)
    u.tick(&Input { nav: navb::CONFIRM, ..at(SOUTH, 40 * s) });
    u.tick(&at(SOUTH, 40 * s + 1));
    u.tick(&at(SOUTH, 46 * s));
    assert!(listens(&mut u), "Confirm held six seconds: still listening");
    u.tick(&at(0, 46 * s + 1));
    u.tick(&at(SOUTH, 47 * s));
    u.tick(&at(0, 47 * s + 1));
    assert_eq!(changes(&mut u), [Payload::Text("b".into())], "pressed again: taken (B, the Switch's bottom button)");
}

#[test]
fn playstation_face_caps_render_the_bound_buttons_at_both_screen_scales() {
    use crate::icons::PlayStationButton::{Circle, Cross, Square, Triangle};
    for (width, height) in [(1920, 1080), (3840, 2160)] {
        let (scale, _) = screen_for(width, height);
        for ((confirm, back, compact), buttons) in [
            ((0, 1, 3), [Cross, Circle, Triangle]),
            ((1, 0, 3), [Circle, Cross, Triangle]), // Nintendo's A east and B south.
            ((3, 1, 2), [Triangle, Circle, Square]), // Triangle confirms, leaving Square for Compact.
        ] {
            let mut u = Ui::new();
            u.commit(json!([["style", 1, {"flexDirection": "row", "gap": 8}],
                ["style", 2, {"fontSize": 16, "color": "#ffffff", "background": "#000000", "size": {"width": 30, "height": 30}}],
                ["create", 1, "Box", {"style": 1}],
                ["create", 2, "ButtonPrompt", {"style": 2, "action": "confirm"}],
                ["create", 3, "ButtonPrompt", {"style": 2, "action": "back"}],
                ["create", 4, "ButtonPrompt", {"style": 2, "action": "compact"}],
                ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0],
                ["mount", 1, "hud", null]]));
            let mut input = Input { glyphs: 2, ..Input::default() };
            input.set_playstation_action_buttons(confirm, back, compact);
            let f = u.core.tick(&input, width, height).expect("three face caps");
            assert!(!f.list.quads.iter().any(|q| q.kind == crate::draw::quad::MASK), "face icons use no glyph font");
            for (id, button) in (2..=4).zip(buttons) {
                let [x, y, w, h] = u.core.layout_of(1, id).unwrap().map(|v| v * scale);
                let ink: Vec<_> = f
                    .list
                    .vertices
                    .iter()
                    .map(|v| v.pos)
                    .filter(|&[vx, vy]| vx >= x && vx <= x + w && vy >= y && vy <= y + h)
                    .collect();
                let side = 16.0 * 1.3 * scale;
                let (left, top) = (x + (w - side) * 0.5, y + (h - side) * 0.5);
                let mut expected = DrawList::new();
                crate::icons::paint_playstation(
                    button,
                    [left, top, left + side, top + side],
                    [1.0; 4],
                    0,
                    &mut expected,
                );
                assert!(!ink.is_empty());
                assert_eq!(ink.len(), expected.vertices.len(), "the bound shape in cap {id} at {height}p");
                for ([x, y], v) in ink.into_iter().zip(expected.vertices) {
                    assert!(
                        (x - v.pos[0]).abs() < 0.01 && (y - v.pos[1]).abs() < 0.01,
                        "the bound shape scales with cap {id} at {height}p"
                    );
                }
            }
        }
    }
}

#[test]
fn playstation_tabs_name_the_shoulders() {
    assert_eq!(paint::prompt_text(crate::ops::Action::Tabs, None, "Q R", 2), "L1 R1");
    assert_eq!(paint::prompt_text(crate::ops::Action::Tabs, None, "Q R", 1), "LB RB");
    assert_eq!(paint::prompt_text(crate::ops::Action::Tabs, None, "Q R", 0), "Q R");
    assert_eq!(paint::prompt_text(crate::ops::Action::Tabs, None, "A R", 2), "L1 R1", "a pad's, on AZERTY too");
}

#[test]
fn a_game_icon_prompt_names_the_games_icon_of_the_control_in_use() {
    use crate::ops::Action::{Back, Compact, Confirm, Key, LeftRight, Tabs, UpDown};
    let icons = crate::input::PromptIcons {
        font: parley::FontData::new(parley::fontique::Blob::from(Vec::new()), 0),
        pad: (0..17).map(|input| char::from_u32(0xF700 + input)).collect(),
        dpad: [Some('\u{F719}'), Some('\u{F71A}')],
        keys: (0..256).map(|vk| char::from_u32(0xF800 + vk)).collect(),
    };
    let pad = |input: u32| char::from_u32(0xF700 + input);
    let key = |vk: u8| char::from_u32(0xF800 + u32::from(vk));
    let icon = |a, name, glyphs| paint::game_icons(a, name, "Q R", glyphs, &icons);
    // (a controller: the face button the glyphs put the action on, else the family's own; a pair's two inputs)
    assert_eq!(icon(Confirm, Some("MouseLeft"), 2), Some((pad(0).unwrap(), None)), "the cross, south");
    assert_eq!(icon(Back, None, 2), Some((pad(1).unwrap(), None)), "the circle, east");
    assert_eq!(icon(Confirm, None, 3), Some((pad(1).unwrap(), None)), "the Switch's A, east");
    assert_eq!(icon(Back, None, 3), Some((pad(0).unwrap(), None)), "the Switch's B, south");
    assert_eq!(icon(Compact, None, 3), Some((pad(2).unwrap(), None)), "the Switch's Y, west");
    assert_eq!(icon(Compact, None, 2 | 3 << 16), Some((pad(2).unwrap(), None)), "the square, where Compact is");
    assert_eq!(icon(Tabs, None, 1), Some((pad(9).unwrap(), pad(10))), "the shoulders");
    assert_eq!(icon(UpDown, None, 1), Some(('\u{F719}', None)), "the D-pad's icon of up and down");
    assert_eq!(icon(LeftRight, None, 1), Some(('\u{F71A}', None)), "the D-pad's icon of left and right");
    // (the keys: Enter and Esc, or the key the prompt names; the tab keys and the arrows)
    assert_eq!(icon(Confirm, None, 0), Some((key(0x0D).unwrap(), None)));
    assert_eq!(icon(Confirm, Some("MouseLeft"), 0), Some((key(0x01).unwrap(), None)));
    assert_eq!(icon(Back, None, 0), Some((key(0x1B).unwrap(), None)));
    assert_eq!(icon(Compact, None, 0), Some((key(0xA1).unwrap(), None)), "Right Shift");
    assert_eq!(icon(Tabs, None, 0), Some((key(b'Q').unwrap(), key(b'R'))));
    let azerty = paint::game_icons(Tabs, None, "A R", 0, &icons);
    assert_eq!(azerty, Some((key(b'A').unwrap(), key(b'R'))), "the Keyboard layout's tab keys");
    assert_eq!(icon(LeftRight, None, 0), Some((key(0x25).unwrap(), key(0x27))));
    assert_eq!(icon(Key, Some("F"), 2), Some((key(b'F').unwrap(), None)), "a key is a key with a controller too");
    // (none where the game has no icon: a name that is no key's, an icon missing)
    assert_eq!(icon(Key, Some("Hold E"), 0), None);
    let no_q = crate::input::PromptIcons {
        keys: (0..=255).map(|vk| key(vk).filter(|_| vk != b'Q')).collect(),
        ..icons.clone()
    };
    assert_eq!(paint::game_icons(Tabs, None, "Q R", 0, &no_q), None, "one of the pair has none");
    // (the cap names the key too, for the keys alone)
    assert_eq!(paint::prompt_text(Confirm, Some("MouseLeft"), "Q R", 0), "MouseLeft");
    assert_eq!(paint::prompt_text(Confirm, Some("MouseLeft"), "Q R", 1), "A");
    // (the game's icon font is a CFF font: its ink is read from the outline)
    let cff = parley::FontData::new(
        parley::fontique::Blob::from(
            include_bytes!("../../../../../third_party/kenney_input/kenney_input_playstation_series.otf").to_vec(),
        ),
        0,
    );
    let ((first, _), wide) = paint::game_icon_row(&cff, ('\u{E000}', None)).expect("a CFF icon's ink");
    assert!(first.em > 1.0 && wide > 0.5, "{first:?}, {wide} wide");
}

#[test]
fn a_game_icon_prompt_shows_the_games_own_icon_and_no_cap() {
    let font = parley::FontData::new(
        parley::fontique::Blob::from(
            include_bytes!(
                "../../../../../third_party/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Regular.ttf"
            )
            .to_vec(),
        ),
        0,
    );
    // (a stand-in for the game's icons: letters of another shape for the pad's south, the left button, Enter)
    let (mut pad, mut keys) = (vec![None; 17], vec![None; 256]);
    pad[0] = Some('A');
    keys[0x01] = Some('W');
    keys[0x0D] = Some('I');
    let icons = Some(Arc::new(crate::input::PromptIcons { font: font.clone(), pad, dpad: [None; 2], keys }));
    let mut u = Ui::new();
    u.commit(
        json!([["style", 1, {"flexDirection": "row", "gap": 8}], ["style", 2, {"fontSize": 16, "color": "#ffffff"}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "ButtonPrompt", {"style": 2, "action": "confirm", "gameIcon": true, "keyName": "MouseLeft"}],
        ["create", 3, "ButtonPrompt", {"style": 2, "action": "confirm", "gameIcon": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0],
        ["mount", 1, "hud", null]]),
    );
    let w = |u: &Ui, id: u32| u.core.layout_of(1, id).unwrap()[2];
    // (as wide as the icon whose ink is the prompt's 1.5 em high)
    let wide = |c: char| paint::game_icon_row(&font, (c, None)).unwrap().1 * 24.0;
    u.tick(&Input { glyphs: 2, ..Input::default() });
    assert_eq!(w(&u, 2), 16.0, "before the game's font is read: the cross's cap");
    let f = u.tick(&Input { glyphs: 2, prompt_icons: icons.clone(), ..Input::default() }).expect("the icons drawn");
    let (scale, _) = screen_for(1920, 1080);
    for id in [2, 3] {
        assert!((w(&u, id) - wide('A')).abs() < 1.0, "node {id}: the pad's south, {} wide", w(&u, id));
        let [x, y, w, h] = u.core.layout_of(1, id).unwrap().map(|v| v * scale);
        let inside: Vec<_> = f
            .list
            .quads
            .iter()
            .filter(|q| {
                q.rect[0] >= x - 2.0 && q.rect[2] <= x + w + 2.0 && q.rect[1] >= y - 2.0 && q.rect[3] <= y + h + 2.0
            })
            .collect();
        assert!(
            inside.len() == 1 && inside[0].kind == crate::draw::quad::MASK,
            "node {id}: one glyph, no cap: {inside:?}"
        );
        let [_, top, _, bottom] = inside[0].rect;
        assert!(((top + bottom) * 0.5 - (y + h * 0.5)).abs() <= 1.0, "node {id}: the icon centred");
        assert!((bottom - top - h).abs() <= 2.0, "node {id}: the icon's ink as tall as the prompt");
    }
    u.tick(&Input { prompt_icons: icons, ..Input::default() });
    assert!((w(&u, 2) - wide('W')).abs() < 1.0, "the keys: the left button it names, {} wide", w(&u, 2));
    assert!((w(&u, 3) - wide('I')).abs() < 1.0, "the keys: Enter, {} wide", w(&u, 3));
}

#[test]
fn a_game_icon_past_the_atlas_s_largest_glyph_is_still_drawn_as_tall_as_its_prompt() {
    let font = parley::FontData::new(
        parley::fontique::Blob::from(
            include_bytes!(
                "../../../../../third_party/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Regular.ttf"
            )
            .to_vec(),
        ),
        0,
    );
    let mut pad = vec![None; 17];
    pad[0] = Some('A');
    let icons = Some(Arc::new(crate::input::PromptIcons { font, pad, dpad: [None; 2], keys: vec![None; 256] }));
    let mut u = Ui::new();
    // (a prompt the mod sizes: 360 virtual px high, 720 px of ink at 4K, past the atlas's 512)
    u.commit(json!([["style", 1, {"color": "#ffffff", "size": {"width": 600, "height": 360}}],
        ["create", 1, "Box", null],
        ["create", 2, "ButtonPrompt", {"style": 1, "action": "confirm", "gameIcon": true}],
        ["insert", 1, 2, 0], ["mount", 1, "hud", null]]));
    let input = Input { glyphs: 2, prompt_icons: icons, ..Input::default() };
    let f = u.core.tick(&input, 3840, 2160).expect("the icon drawn");
    let (scale, _) = screen_for(3840, 2160);
    let [_, y, _, h] = u.core.layout_of(1, 2).unwrap().map(|v| v * scale);
    assert!(h > 512.0, "{h} px high: past the atlas's largest glyph");
    let glyphs: Vec<_> = f.list.quads.iter().filter(|q| q.kind == crate::draw::quad::MASK).collect();
    assert_eq!(glyphs.len(), 1, "the icon, not nothing");
    let [_, top, _, bottom] = glyphs[0].rect;
    assert!((bottom - top - h).abs() <= 4.0, "as tall as the prompt: {} of {h}", bottom - top);
    assert!(((top + bottom) * 0.5 - (y + h * 0.5)).abs() <= 2.0, "centred on it");
}

#[test]
fn a_large_game_icon_scrolled_half_out_of_view_still_shows_its_part_in_view() {
    let font = parley::FontData::new(
        parley::fontique::Blob::from(
            include_bytes!(
                "../../../../../third_party/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Regular.ttf"
            )
            .to_vec(),
        ),
        0,
    );
    let mut pad = vec![None; 17];
    pad[0] = Some('A');
    let icons = Some(Arc::new(crate::input::PromptIcons { font, pad, dpad: [None; 2], keys: vec![None; 256] }));
    let mut u = Ui::new();
    // (a 360 virtual px prompt in a Scroll that shows its top 60: at 4K its icon is rasterised smaller than it is
    //  drawn, and the smaller one would lie wholly below the view)
    u.commit(json!([["style", 1, {"size": {"width": 600, "height": 60}}],
        ["style", 2, {"color": "#ffffff", "size": {"width": 600, "height": 360}, "flexShrink": 0}],
        ["create", 1, "Box", null], ["create", 2, "Scroll", {"style": 1}],
        ["create", 3, "ButtonPrompt", {"style": 2, "action": "confirm", "gameIcon": true}],
        ["insert", 2, 3, 0], ["insert", 1, 2, 0], ["mount", 1, "hud", null]]));
    let input = Input { glyphs: 2, prompt_icons: icons, ..Input::default() };
    let f = u.core.tick(&input, 3840, 2160).expect("drawn");
    let (scale, _) = screen_for(3840, 2160);
    let [_, top, _, h] = u.core.layout_of(1, 3).unwrap().map(|v| v * scale);
    let glyphs: Vec<_> = f.list.quads.iter().filter(|q| q.kind == crate::draw::quad::MASK).collect();
    assert_eq!(glyphs.len(), 1, "the icon's top, in view");
    assert!((glyphs[0].rect[1] - top).abs() <= 4.0 && (glyphs[0].rect[3] - glyphs[0].rect[1] - h).abs() <= 4.0);
}

#[test]
fn each_button_prompt_is_as_wide_as_the_cap_it_shows_for_the_keys_and_the_pads_glyphs() {
    // (the menu's hint bar's caps: 16 px bold, 30 px high, at least square, 6 px either side)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"flexDirection": "row", "alignItems": "center", "gap": 8}],
        ["style", 2, {"fontSize": 16, "fontWeight": "bold", "background": "$sand", "size": {"height": 30},
            "minSize": {"width": 30}, "padding": {"left": 6, "right": 6}, "flexShrink": 0}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "ButtonPrompt", {"style": 2, "action": "compact"}],
        ["create", 3, "ButtonPrompt", {"style": 2, "action": "confirm"}],
        ["create", 4, "ButtonPrompt", {"style": 2, "action": "compact", "keyName": "Right Ctrl"}],
        ["create", 5, "ButtonPrompt", {"style": 2, "action": "tabs"}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["insert", 1, 5, 0],
        ["mount", 1, "hud", null]]));
    let w = |u: &Ui, id: u32| u.core.layout_of(1, id).unwrap()[2];
    u.tick(&Input::default());
    // (the keyboard's: "Right Shift" wider than "Enter", "Right Ctrl" a little less wide)
    let (shift, enter, ctrl) = (w(&u, 2), w(&u, 3), w(&u, 4));
    assert!(shift > enter + 16.0 && shift > ctrl && ctrl > enter, "{shift} {enter} {ctrl}");
    assert!(shift < 130.0, "Right Shift's cap holds its text and little more: {shift}");
    for glyphs in [1, 2] {
        u.tick(&Input { glyphs, ..Input::default() });
        // (the pad's: Y (or the triangle) and A (or the cross) square caps, whatever key the keyboard's names)
        for id in [2, 3, 4] {
            // (square, or a pixel or two over for a wide letter)
            assert!((30.0..=33.0).contains(&w(&u, id)), "glyphs {glyphs}: node {id} is {} wide, not a cap", w(&u, id));
        }
        assert!(w(&u, 5) > 30.0 && w(&u, 5) < 70.0, "LB RB: {}", w(&u, 5));
    }
    // (back to the keyboard's: as wide as before)
    u.tick(&Input::default());
    assert_eq!(w(&u, 2), shift);
}

#[test]
fn insert_face_positions_stay_on_the_hosted_page_and_its_bar() {
    let mut u = Ui::new();
    u.commit(json!([
        ["create", 1, "Box", null],
        ["create", 2, "ButtonPrompt", {"action": "confirm"}],
        ["create", 3, "Window", {"title": "Mod"}],
        ["create", 4, "ButtonPrompt", {"action": "confirm"}],
        ["create", 5, "Box", null],
        ["create", 6, "ButtonPrompt", {"action": "confirm"}],
        ["insert", 1, 2, 0], ["insert", 3, 4, 0], ["insert", 5, 6, 0],
        ["mount", 1, "settings", null], ["mount", 3, "window", {"focus": false}],
    ]));
    u.core.apply(Msg::Batch {
        mod_serial: 1,
        id: "test".into(),
        name: "Test".into(),
        changes: vec![crate::ops::Change::Mount(5, Surface::ScreenOverHost)],
    });
    let host = Some(Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, ..Host::default() });
    let presenting =
        |glyphs| Input { glyphs, flags: flag::MENU_OPEN | flag::HOSTED, host: host.clone(), ..Input::default() };
    let masks = |u: &Ui, root| {
        u.core.roots[&(1, root)]
            .painted
            .list
            .quads
            .iter()
            .filter(|q| q.kind == crate::draw::quad::MASK)
            .map(|q| q.uv)
            .collect::<Vec<_>>()
    };
    u.tick(&presenting(1)); // Xbox defaults, including A for Confirm.
    let (page, window, bar) = (masks(&u, 1), masks(&u, 3), masks(&u, 5));
    assert!(!page.is_empty() && !window.is_empty() && !bar.is_empty());
    u.tick(&presenting(1 | (4 << 8))); // Top (Y) now confirms in Insert.
    assert_ne!(masks(&u, 1), page, "the hosted page uses Insert Confirm");
    assert_ne!(masks(&u, 5), bar, "the Insert bar uses the same Confirm");
    assert_eq!(masks(&u, 3), window, "the independent mod window keeps its original prompt");

    let mut ps = presenting(2 | (4 << 8)); // Triangle in Insert, Square in the game binding table.
    ps.set_playstation_action_buttons(2, 1, 3);
    u.tick(&ps);
    let confirm = |root| {
        let key = (1, root);
        let glyphs = u.core.glyphs_for_root(key, u.core.roots[&key].surface);
        paint::playstation_button(crate::ops::Action::Confirm, glyphs)
    };
    use crate::icons::PlayStationButton::{Square, Triangle};
    assert!(matches!(confirm(1), Some(Triangle)));
    assert!(matches!(confirm(5), Some(Triangle)));
    assert!(matches!(confirm(3), Some(Square)), "an independent window keeps the game's bound PlayStation button");
}

#[test]
fn a_page_opened_by_a_key_or_a_button_shows_its_focus_though_the_pointer_jumped_as_it_opened() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Pressable", {"onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = |pointer| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN,
        pointer,
        host: host.clone(),
        ..Input::default()
    };
    // (in play, the pointer where the game left it; the menu opens by the pad's Home and the host shows the pointer
    //  elsewhere (moved into the menu's column, or back from hiding): no move of the player's)
    u.tick(&Input { flags: flag::POINTER_IN, pointer: [40.0, 30.0], ..Input::default() });
    u.tick(&menu([960.0, 540.0]));
    assert!(!u.core.pointer_mode(), "opened by a key or a button: the keys' look, its focus ring");
    u.tick(&menu([960.0, 540.0]));
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))));
    assert!(!u.core.pointer_mode(), "the focused control shows its focus from the first present");
    // (a move of the player's after: the pointer's look, as before)
    u.tick(&menu([1000.0, 600.0]));
    assert!(u.core.pointer_mode());
}

/// The Fullscreen row pressed with Enter: the window grows under a still mouse, whose place in it changes. The focused row
/// keeps its ring; the mouse moved by the player after hides it.
#[test]
fn a_window_resized_under_a_still_mouse_keeps_the_keys_focus_ring() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["style", 1, {"size": {"height": 60}}],
        ["create", 2, "Pressable", {"onPress": true, "style": 1, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let host = Some(Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, ..Host::default() });
    let menu = |pointer, flags, nav| Input {
        flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN | flags,
        pointer,
        nav,
        host: host.clone(),
        ..Input::default()
    };
    u.tick(&menu([700.0, 500.0], 0, 0));
    u.tick(&menu([700.0, 500.0], flag::POINTER_STILL, navb::CONFIRM));
    assert!(!u.core.pointer_mode(), "Enter: the keys' look");
    u.tick(&menu([960.0, 640.0], flag::POINTER_STILL, 0));
    assert!(!u.core.pointer_mode(), "the window moved, the mouse did not: the ring stays");
    // (a window that leaves fullscreen and no longer covers the mouse: no place in it, the mouse still)
    let out = Input { flags: flag::MENU_OPEN | flag::HOSTED | flag::POINTER_STILL, ..menu([0.0, 0.0], 0, 0) };
    u.tick(&out);
    assert!(!u.core.pointer_mode(), "the mouse out of the window: the ring stays");
    u.tick(&menu([960.0, 640.0], flag::POINTER_STILL, 0));
    assert!(!u.core.pointer_mode(), "and back under it");
    u.tick(&menu([960.0, 700.0], 0, 0));
    assert!(u.core.pointer_mode(), "the mouse moved: the pointer's look");
}

/// The window's key as the host has it (`PopoutAsk::key`, `Popout::key`).
const POPPED: u64 = 1 << 32 | 1;

fn popped_out_list() -> (Ui, Input) {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "popOut": true}], ["style", 1, {"size": {"height": 120}}],
        ["create", 2, "List", {"count": 3, "itemSize": 40, "style": 1, "autoFocus": true,
            "onPress": true, "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: u.core.scale, close: false, size: None, size_gen: 0 }],
        focus_in: POPPED,
        ..can
    };
    u.tick(&shown);
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))));
    (u, shown)
}

#[test]
fn a_popped_out_window_with_the_focus_leaves_the_game_its_controller() {
    let (mut u, shown) = popped_out_list();
    let flags = |u: &mut Ui| u.core.output().flags & (out::FOCUS | out::LEAVES_PAD);
    assert_eq!(flags(&mut u), out::FOCUS | out::LEAVES_PAD, "its keys are its, the controller the game's");
    u.tick(&Input { focus_in: 0, ..shown.clone() });
    assert_eq!(flags(&mut u), 0, "the game's window in front");
    u.tick(&shown);
    assert_eq!(flags(&mut u), out::FOCUS | out::LEAVES_PAD);
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "popOut": true}], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input { flags: flag::POPOUTS, ..Input::default() });
    assert_eq!(flags(&mut u), out::FOCUS, "in the game's picture it has both");
}

#[test]
fn a_pads_keybind_listening_in_a_popped_out_window_takes_the_controller() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "popOut": true}], ["style", 1, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Keybind", {"style": 1, "pad": true, "autoFocus": true, "onChange": true}], ["insert", 1, 2, 0],
        ["mount", 1, "window", {"focus": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: u.core.scale, close: false, size: None, size_gen: 0 }],
        focus_in: POPPED,
        ..can
    };
    u.tick(&shown);
    assert_ne!(u.core.output().flags & out::LEAVES_PAD, 0);
    u.tick(&Input { nav: navb::CONFIRM, keys: vec![vk::RETURN], ..shown });
    let flags = u.core.output().flags;
    assert_eq!(flags & (out::LISTENS_PAD | out::LEAVES_PAD), out::LISTENS_PAD, "the button pressed is its answer");
}

#[test]
fn a_popped_out_list_confirms_the_current_row_with_a_down_repeat_queued() {
    let (mut u, shown) = popped_out_list();
    let events = |u: &mut Ui| -> Vec<(Ev, Payload)> {
        u.core.take_events().into_iter().filter(|e| e.node == 2).map(|e| (e.kind, e.payload)).collect()
    };
    u.tick(&Input { nav: navb::DOWN, keys: vec![vk::DOWN], ..shown.clone() });
    assert_eq!(events(&mut u), [(Ev::Change, Payload::Number(0.0))]);
    u.tick(&Input { repeat_keys: vec![vk::DOWN], ..shown.clone() });
    assert_eq!(events(&mut u), [(Ev::Change, Payload::Number(1.0))]);
    u.tick(&Input { nav: navb::CONFIRM, keys: vec![vk::RETURN], repeat_keys: vec![vk::DOWN], ..shown });
    assert_eq!(events(&mut u), [(Ev::Press, Payload::Number(1.0))]);
}

#[test]
fn a_fresh_up_moves_a_popped_out_list_with_a_down_repeat_queued() {
    let (mut u, shown) = popped_out_list();
    u.tick(&Input { nav: navb::DOWN, keys: vec![vk::DOWN], ..shown.clone() });
    u.tick(&Input { repeat_keys: vec![vk::DOWN], ..shown.clone() });
    u.core.take_events();

    u.tick(&Input { nav: navb::UP, keys: vec![vk::UP], repeat_keys: vec![vk::DOWN], ..shown });
    let changes: Vec<_> = u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].payload, Payload::Number(0.0));
}

#[test]
fn a_choice_in_a_popped_out_windows_slot_takes_repeats_and_back() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 600, "popOut": true}],
        ["create", 3, "Slot", {"name": "body"}], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let b = json!([["style", 1, {"size": {"width": 540, "height": 60}}],
        ["create", 6, "Choice", {"style": 1, "options": ["A", "B", "C", "D"], "value": 0, "onChange": true}],
        ["mount", 6, "slot", {"hash": hash}]]);
    let changes = Shadow::default().commit(&b, ALL, &|_| Ok(())).unwrap();
    u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("filler"), name: Arc::from("Filler"), changes });
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    for _ in 0..3 {
        u.tick(&can);
    }
    pop_box_pressed(&mut u, &can);
    let mut shown = Input {
        flags: flag::POPOUTS | flag::POINTER_IN,
        popouts: vec![Popout { key: POPPED, scale: u.core.scale, close: false, size: None, size_gen: 0 }],
        focus_in: POPPED,
        pointer_in: POPPED,
        ..can
    };
    u.tick(&shown);
    shown.pointer = middle(u.core.hit((2, 6)).unwrap().visible);
    click(&mut u, &shown, shown.pointer);
    assert_eq!(u.core.dropdown().map(|d| d.0), Some((2, 6)), "the filler's Choice opened");
    u.tick(&Input { nav: navb::DOWN, keys: vec![vk::DOWN], ..shown.clone() });
    assert_eq!(u.core.dropdown_cursor(), Some(1), "the first Down press");
    for cursor in 2..=3 {
        u.tick(&Input { repeat_keys: vec![vk::DOWN], ..shown.clone() });
        assert_eq!(u.core.dropdown_cursor(), Some(cursor), "the held Down advances the dropdown");
    }
    u.tick(&Input { nav: navb::BACK, keys: vec![vk::ESCAPE], repeat_keys: vec![vk::DOWN], ..shown });
    assert!(u.core.dropdown().is_none(), "Escape closes the dropdown even with a repeat in the batch");
    assert!(u.core.popped_out((1, 1)), "Escape leaves the window popped out");
    assert_eq!(u.core.output().popouts.len(), 1, "the host is still asked to keep the pop-out");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change), "Escape chooses no option");
}

#[test]
fn a_popout_repeat_cannot_bind_a_key_on_the_click_that_starts_listening() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "popOut": true}], ["style", 91, {"size": {"width": 540, "height": 60}}],
        ["create", 2, "Keybind", {"style": 91, "onChange": true}], ["insert", 1, 2, 0],
        ["create", 3, "Pressable", {"style": 91}], ["insert", 1, 3, 0],
        ["mount", 1, "window", {"focus": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        flags: flag::POPOUTS | flag::POINTER_IN,
        popouts: vec![Popout { key: POPPED, scale: u.core.scale, close: false, size: None, size_gen: 0 }],
        focus_in: POPPED,
        pointer_in: POPPED,
        ..can
    };
    u.tick(&shown);
    assert_eq!(u.core.focused().1, Some((1, 2)));
    u.tick(&Input { repeat_keys: vec![vk::DOWN], ..shown.clone() });
    assert_eq!(u.core.focused().1, Some((1, 3)), "a repeat navigates when nothing is listening");
    let pointer = middle(u.core.hit((1, 2)).unwrap().rect);
    let changes = |u: &mut Ui| -> Vec<Payload> {
        u.core.take_events().into_iter().filter(|e| e.node == 2 && e.kind == Ev::Change).map(|e| e.payload).collect()
    };
    assert_eq!(u.core.output().flags & out::LISTENS, 0);
    u.tick(&Input {
        pointer,
        buttons: button::LEFT,
        pressed: button::LEFT,
        repeat_keys: vec![vk::DOWN],
        ..shown.clone()
    });
    assert_ne!(u.core.output().flags & out::LISTENS, 0);
    assert!(changes(&mut u).is_empty());
    u.tick(&Input { pointer, released: button::LEFT, keys: vec![vk::X], repeat_keys: vec![vk::DOWN], ..shown });
    assert_eq!(changes(&mut u), [Payload::Text("X".into())]);
    assert_eq!(u.core.output().flags & out::LISTENS, 0);
}

fn middle(r: [f32; 4]) -> [f32; 2] {
    [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5]
}

fn pop_box_pressed(u: &mut Ui, base: &Input) {
    let p = middle(u.core.pop_box((1, 1)).expect("its pop-out box"));
    click(u, base, p);
}

fn click(u: &mut Ui, base: &Input, p: [f32; 2]) {
    let at = Input { pointer: p, flags: base.flags | flag::POINTER_IN, ..base.clone() };
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at.clone() });
    u.tick(&Input { released: button::LEFT, ..at });
}

#[test]
fn a_window_has_no_pop_out_box_unless_its_mod_gives_it_pop_out() {
    let mut u = Ui::new();
    u.commit(
        json!([["create", 1, "Window", {"title": "W", "onClose": true}], ["mount", 1, "window", {"focus": true}]]),
    );
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    assert_eq!(u.core.pop_box((1, 1)), None, "left out: no box, the window stays in the game's picture");
    u.commit(json!([["set", 1, {"popOut": true}]]));
    u.tick(&can);
    assert!(u.core.pop_box((1, 1)).is_some(), "popOut: its box");
}

#[test]
fn a_window_has_a_pop_out_box_only_where_its_host_can_pop_windows_out() {
    let mut u = Ui::new();
    window(&mut u);
    u.tick(&Input::default());
    assert_eq!(u.core.pop_box((1, 1)), None, "no host that can: no box");
    let f = u.core.window_frame((1, 1)).unwrap();
    let b = [f[2] - 2.0 * TITLE_BAR * u.core.scale, f[1] + 4.0];
    click(&mut u, &Input::default(), b);
    assert!(u.core.output().popouts.is_empty(), "the title bar there moves nothing out");
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    let painted = u.core.work.paints;
    u.tick(&can);
    assert!(u.core.work.paints > painted, "its title bar painted again, with the box");
    let pb = u.core.pop_box((1, 1)).expect("its box, left of the close box");
    assert!(pb[2] <= f[2] - TITLE_BAR * u.core.scale + 0.01 && pb[0] >= f[0]);
    // (a fullscreen window too, with `popOut`)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "fullscreen": true, "popOut": true}]]));
    u.tick(&can);
    assert!(u.core.pop_box((1, 1)).is_some());
}

#[test]
fn a_window_popped_out_is_its_hosts_system_window_with_its_own_pointer_keys_and_pixels() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    let was = u.core.window_frame((1, 1)).unwrap();
    let control = u.core.hit((1, 3)).unwrap().rect;
    // (its box pressed: asked of the host, its size and title bar in its own virtual px)
    pop_box_pressed(&mut u, &can);
    let asks = u.core.output().popouts;
    assert_eq!(asks.len(), 1, "{asks:?}");
    let a = &asks[0];
    assert_eq!(a.key, POPPED);
    assert_eq!(&*a.title, "Test: W");
    let s = u.core.scale;
    assert!((a.size[0] * s - (was[2] - was[0])).abs() < 0.5 && (a.size[1] * s - (was[3] - was[1])).abs() < 0.5);
    assert_eq!(a.drag[1], 0.0);
    assert!((a.drag[3] - TITLE_BAR).abs() < 0.01 && a.drag[2] < a.size[0]);
    // (still in the game's picture until the host shows it)
    assert_eq!(u.core.window_frame((1, 1)), Some(was));
    // (the host shows it at twice the pixels: its top-left at 0, 0 of its own, its group the popped-out kind)
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 2.0 * s, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    let fr = u.tick(&shown).expect("a frame with it popped out");
    let g = fr.roots.iter().find(|g| g.key == POPPED).unwrap();
    assert_eq!(g.kind, root::POPOUT);
    let now = u.core.window_frame((1, 1)).unwrap();
    assert_eq!([now[0], now[1]], [0.0, 0.0]);
    assert!(((now[2] - now[0]) - 2.0 * (was[2] - was[0])).abs() < 1.0, "{now:?} {was:?}");
    assert_eq!(g.rect, now);
    assert_eq!(u.core.output().popouts[0].size, a.size, "the same size asked, in its own virtual px");
    // (the game picture's pointer never reaches it; the pointer in its system window does, in its pixels)
    let inner = u.core.hit((1, 3)).unwrap().rect;
    assert!(((inner[2] - inner[0]) - 2.0 * (control[2] - control[0])).abs() < 1.0);
    u.core.take_events();
    click(&mut u, &shown, middle(inner));
    assert!(!u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press), "the game's pointer");
    let inside = Input { pointer_in: POPPED, ..shown.clone() };
    click(&mut u, &inside, middle(inner));
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press), "its own pointer");
    // (its title bar is its host's to move it by: the UI moves nothing)
    let bar = [now[0] + 40.0, now[1] + 4.0];
    u.tick(&Input { pointer: bar, pressed: button::LEFT, buttons: button::LEFT, ..inside.clone() });
    u.tick(&Input { pointer: [bar[0] + 300.0, bar[1] + 200.0], buttons: button::LEFT, ..inside.clone() });
    u.tick(&Input { pointer: [bar[0] + 300.0, bar[1] + 200.0], released: button::LEFT, ..inside.clone() });
    assert_eq!(u.core.window_frame((1, 1)), Some(now));
    // (the keys: its own while its system window has the system's focus, the game's once it has not)
    u.tick(&Input { focus_in: POPPED, ..shown.clone() });
    assert_eq!(u.core.focused().0, Some((1, 1)));
    u.tick(&shown);
    assert_eq!(u.core.focused().0, None, "the game has the input back");
    // (its system window closed: back in the game's picture where it was, asked no more)
    let fr = u.tick(&Input {
        popouts: vec![Popout { key: POPPED, scale: 2.0 * s, close: true, size: None, size_gen: 0 }],
        ..can.clone()
    });
    let g = fr.expect("a frame with it back").roots.into_iter().find(|g| g.key == POPPED).unwrap();
    assert_eq!(g.kind, root::SCREEN);
    assert_eq!(u.core.window_frame((1, 1)), Some(was));
    assert!(u.core.output().popouts.is_empty());
}

#[test]
fn the_pop_in_box_brings_a_popped_out_window_back_and_a_host_that_cannot_any_window() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    let was = u.core.window_frame((1, 1)).unwrap();
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.5, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    assert_eq!(u.core.window_frame((1, 1)).map(|f| [f[0], f[1]]), Some([0.0, 0.0]));
    // (its pop-in box, pressed in its system window)
    let inside = Input { pointer_in: POPPED, ..shown.clone() };
    pop_box_pressed(&mut u, &inside);
    assert!(u.core.output().popouts.is_empty(), "asked no more: its host closes its system window");
    assert_eq!(u.core.window_frame((1, 1)), Some(was));
    // (popped out again, then a host that can no longer: every window back in the picture)
    pop_box_pressed(&mut u, &can);
    u.tick(&shown);
    assert_eq!(u.core.output().popouts.len(), 1);
    u.tick(&Input { popouts: shown.popouts.clone(), ..Input::default() });
    assert!(u.core.output().popouts.is_empty());
    assert_eq!(u.core.window_frame((1, 1)), Some(was));
}

#[test]
fn a_popped_out_window_made_fullscreen_without_pop_out_comes_back_over_the_whole_screen() {
    // (the Progress window at the Large Menu size: popped out at Medium, then popOut off, fullscreen and denser)
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.5, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    assert_eq!(u.core.output().popouts.len(), 1, "out");
    u.commit(
        json!([["set", 1, {"title": "W", "onClose": true, "popOut": false, "fullscreen": true, "density": 1.25}]]),
    );
    u.tick(&shown);
    assert!(u.core.output().popouts.is_empty(), "asked no more: its host closes its system window");
    u.tick(&can);
    let s = u.core.scale;
    let f = u.core.window_frame((1, 1)).unwrap();
    assert_eq!([f[0], f[1]], [0.0, 0.0]);
    assert!((f[2] - 1920.0 * s).abs() < 0.5 && (f[3] - 1080.0 * s).abs() < 0.5, "the whole screen: {f:?}");
}

#[test]
fn a_popped_out_window_is_laid_out_at_the_size_the_player_gives_its_system_window() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "popOut": true, "onResize": true}],
        ["create", 2, "Pressable", {"onPress": true}], ["style", 1, {"size": {"height": 60}}], ["set", 2, {"style": 1}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let at = |size, size_gen| Input {
        popouts: vec![Popout { key: POPPED, scale: 1.5, close: false, size, size_gen }],
        ..can.clone()
    };
    u.tick(&at(None, 0));
    let own = u.core.output().popouts[0].size;
    assert_eq!(u.core.output().popouts[0].size_gen, 0, "no resize of the player's answered yet");
    // (the player gives it the size it has: nothing changes or is told)
    u.tick(&at(Some(own), 1));
    assert_eq!(u.core.output().popouts[0].size, own);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Resize));
    // (the player resizes it: laid out at that size, in its system window's pixels, and asked back answering that resize,
    //  so the host keeps it)
    let big = [own[0] + 200.0, own[1] + 100.0];
    u.tick(&at(Some(big), 2));
    let ask = u.core.output().popouts[0].size;
    assert!((ask[0] - big[0]).abs() < 0.01 && (ask[1] - big[1]).abs() < 0.01, "{ask:?} {big:?}");
    assert_eq!(u.core.output().popouts[0].size_gen, 2, "the ask answers the player's newest resize");
    let f = u.core.window_frame((1, 1)).unwrap();
    assert!(((f[2] - f[0]) - big[0] * 1.5).abs() < 0.5 && ((f[3] - f[1]) - big[1] * 1.5).abs() < 0.5, "{f:?}");
    assert!(u.core.output().flags & out::ANIMATING != 0, "ticked until its onResize is told");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Resize), "not while the player may still drag");
    // (settled: its mod told the size, its height under its title bar)
    u.tick(&Input { dt: 0.5, ..at(Some(big), 2) });
    let e = u.core.take_events();
    let told = e.iter().find(|e| e.node == 1 && e.kind == Ev::Resize).expect("onResize");
    let laid = big.map(|v| v / u.core.pop_own((1, 1)));
    assert_eq!(told.payload, Payload::Size(laid[0], laid[1] - TITLE_BAR));
    u.tick(&Input { dt: 0.5, ..at(Some(big), 2) });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Resize), "told once");
    assert_eq!(u.core.output().popouts[0].size, ask, "the same size said again: kept");
    // (smaller than its title bar's boxes: no smaller than the least, nor than its contents, which the host then sizes
    //  its system window to)
    u.tick(&at(Some([20.0, 10.0]), 3));
    let least = u.core.output().popouts[0].size;
    assert!(least[0] == POP_MIN[0] && least[1] >= POP_MIN[1] && least[1] < big[1], "{least:?}");
    // (its mod gives it a width of its own: that wins again)
    u.commit(json!([["set", 1, {"title": "W", "popOut": true, "onResize": true, "width": 500}]]));
    u.tick(&at(Some([20.0, 10.0]), 3));
    let mine = u.core.output().popouts[0].size;
    assert!((mine[0] - 500.0 * u.core.pop_own((1, 1))).abs() < 0.5, "{mine:?}");
    // (brought back and popped out again: its own size)
    let inside = Input { pointer_in: POPPED, ..at(Some([20.0, 10.0]), 3) };
    pop_box_pressed(&mut u, &inside);
    pop_box_pressed(&mut u, &can);
    u.tick(&at(None, 0));
    assert_eq!(u.core.output().popouts[0].size, mine);
}

#[test]
fn the_player_giving_a_popped_out_window_the_size_it_had_before_its_mods_wins_again() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "popOut": true}],
        ["create", 2, "Pressable", {"onPress": true}], ["style", 1, {"size": {"height": 60}}], ["set", 2, {"style": 1}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let at = |size, size_gen| Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size, size_gen }],
        ..can.clone()
    };
    u.tick(&at(None, 0));
    let own = u.core.output().popouts[0].size;
    // (the player resizes it to A)
    let a = [own[0] + 200.0, own[1] + 100.0];
    u.tick(&at(Some(a), 1));
    let near = |x: [f32; 2], y: [f32; 2]| (x[0] - y[0]).abs() < 0.5 && (x[1] - y[1]).abs() < 0.5;
    assert!(near(u.core.output().popouts[0].size, a), "laid out at A");
    // (its mod gives it a width of its own, B: that wins, the host still saying A)
    u.commit(json!([["set", 1, {"title": "W", "popOut": true, "width": 400}]]));
    u.tick(&at(Some(a), 1));
    let b = u.core.output().popouts[0].size;
    assert!(!near(b, a), "laid out at the mod's B: {b:?}");
    // (the desktop gives it A again in one step: the same size as before, a new resize of the player's)
    u.tick(&at(Some(a), 2));
    let ask = u.core.output().popouts[0].clone();
    assert!(near(ask.size, a), "laid out at A again, not B: {:?}", ask.size);
    assert_eq!(ask.size_gen, 2);
    let f = u.core.window_frame((1, 1)).unwrap();
    assert!(near([f[2] - f[0], f[3] - f[1]], a), "hit and drawn at A: {f:?}");
}

#[test]
fn a_popped_out_windows_picture_holds_its_own_lists_alone_never_a_hud_roots() {
    let mut u = Ui::new();
    window(&mut u);
    // (a mod's corner panel: a HUD root of the same mod, which the game's picture draws under its windows)
    u.commit(json!([["style", 92, {"size": {"width": 420, "height": 120}, "background": "#120f0bec"}],
        ["create", 10, "Box", {"style": 92}], ["mount", 10, "hud", {"region": "right"}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    let fr = u.tick(&shown).expect("a frame with it popped out");
    let pop = fr.roots.iter().find(|g| g.key == POPPED).expect("its group");
    let hud = fr.roots.iter().find(|g| g.key == 1 << 32 | 10).expect("the panel's group");
    assert_eq!(pop.kind, root::POPOUT);
    assert_eq!(hud.kind, root::SCREEN, "the panel stays in the game's picture");
    let (p, h) = (pop.first..pop.first + pop.count, hud.first..hud.first + hud.count);
    assert!(pop.count > 0 && hud.count > 0);
    assert!(p.end <= h.start || h.end <= p.start, "none of the panel's batches in the window's picture: {p:?} {h:?}");
}

/// Window (1, 1)'s close box, target px.
fn close_box(u: &Ui) -> [f32; 4] {
    let f = u.core.window_frame((1, 1)).expect("its frame");
    [f[2] - TITLE_BAR * u.core.scale_of((1, 1)), f[1], f[2], f[1] + TITLE_BAR * u.core.scale_of((1, 1))]
}

#[test]
fn a_window_with_title_bar_false_has_no_bar_box_or_drag_and_back_still_closes_it() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    let titled = u.tick(&can).expect("its first frame");
    let was = u.core.window_frame((1, 1)).unwrap();
    let top = u.core.hit((1, 2)).unwrap().rect[1];
    // (its bar: a fill across its top, a bar high)
    let bar_at = |fr: &crate::core::Frame, f: [f32; 4], s: f32| {
        fr.list.quads.iter().any(|q| {
            (q.rect[0] - f[0]).abs() < 0.5
                && (q.rect[2] - f[2]).abs() < 0.5
                && (q.rect[1] - f[1]).abs() < 0.5
                && (q.rect[3] - (f[1] + TITLE_BAR * s)).abs() < 0.5
        })
    };
    assert!(bar_at(&titled, was, u.core.scale_of((1, 1))), "titled: its bar painted");
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "titleBar": false}]]));
    let bare = u.tick(&can).expect("painted again");
    assert!(!u.core.has_title_bar((1, 1)));
    let f0 = u.core.window_frame((1, 1)).unwrap();
    assert!(!bar_at(&bare, f0, u.core.scale_of((1, 1))), "no bar painted");
    assert!(bare.list.quads.len() < titled.list.quads.len(), "its bar and its icons not painted");
    assert_eq!(u.core.pop_box((1, 1)), None, "no bar: no pop-out box, even where the host can pop windows out");
    let f = u.core.window_frame((1, 1)).unwrap();
    let s = u.core.scale_of((1, 1));
    // (its contents a bar higher in it: from its top)
    let moved_up = (top - was[1]) - (u.core.hit((1, 2)).unwrap().rect[1] - f[1]);
    assert!((moved_up - TITLE_BAR * s).abs() < 0.01, "its contents start at its top: {moved_up}");
    assert!((was[3] - was[1]) - (f[3] - f[1]) > TITLE_BAR * s - 0.01, "as much shorter: {was:?} {f:?}");
    u.core.take_events();
    // (where its close box was: its first control's, pressed, no close)
    let pr = u.core.hit((1, 2)).unwrap().rect;
    let p = [pr[2] - 2.0, pr[1] + 2.0];
    assert!(p[0] > f[2] - TITLE_BAR * s && p[1] < f[1] + TITLE_BAR * s, "under the old close box: {p:?} {f:?}");
    click(&mut u, &can, p);
    let evs = u.core.take_events();
    assert!(evs.iter().any(|e| e.node == 2 && e.kind == Ev::Press), "{evs:?}");
    assert!(!evs.iter().any(|e| e.kind == Ev::Close));
    assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false));
    // (a drag from its top moves nothing: no bar to drag it by)
    let held = |p: [f32; 2], pressed: u32| Input {
        pointer: p,
        pressed,
        buttons: button::LEFT,
        flags: flag::POPOUTS | flag::POINTER_IN,
        ..Input::default()
    };
    let at = [f[0] + 20.0, f[1] + 4.0];
    u.tick(&held(at, button::LEFT));
    u.tick(&held([at[0] + 120.0, at[1] + 90.0], 0));
    u.tick(&Input { released: button::LEFT, ..held([at[0] + 120.0, at[1] + 90.0], 0) });
    assert_eq!(u.core.window_frame((1, 1)), Some(f), "not moved");
    // (Back, while it has the focus, closes it)
    u.core.take_events();
    u.tick(&Input { nav: navb::BACK, ..can.clone() });
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close));
}

#[test]
fn pop_out_false_takes_the_pop_out_box_away_keeps_the_close_box_and_brings_a_popped_out_window_back() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    let was = u.core.window_frame((1, 1)).unwrap();
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.5, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    assert_eq!(u.core.output().popouts.len(), 1, "popped out");
    // (its mod says popOut={false}: asked no more, back where it was in the game's picture, open)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOut": false}]]));
    u.tick(&shown);
    assert!(u.core.output().popouts.is_empty(), "asked no more: its host closes its system window");
    u.tick(&can);
    assert_eq!(u.core.window_frame((1, 1)), Some(was), "back where it was");
    assert_eq!(u.core.pop_box((1, 1)), None, "no pop-out box");
    assert!(u.core.has_title_bar((1, 1)), "its title bar kept");
    u.core.take_events();
    let p = middle(close_box(&u));
    click(&mut u, &can, p);
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close), "its close box closes it");
}

#[test]
fn pop_out_on_top_rides_on_the_ask_and_its_change_reaches_the_window_out() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let asks = u.core.output().popouts;
    assert_eq!(asks.len(), 1, "asked");
    assert!(!asks[0].on_top, "off unless its mod says so: a window like any");
    assert_eq!(asks[0].c().flags, 0);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    // (its mod turns it on while it is out: the same window, asked on top; its host sets it on the one open)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOutOnTop": true, "popOut": true}]]));
    u.tick(&shown);
    let asks = u.core.output().popouts;
    assert_eq!(asks.len(), 1, "still out");
    assert_eq!(asks[0].key, POPPED);
    assert!(asks[0].on_top);
    assert_eq!(asks[0].c().flags, crate::input::popout::ON_TOP);
    // (and taken away again: null, as a prop left out of the next render is sent)
    u.commit(json!([["set", 1, {"popOutOnTop": null}]]));
    u.tick(&shown);
    let asks = u.core.output().popouts;
    assert_eq!(asks.len(), 1, "still out");
    assert!(!asks[0].on_top, "back among the others");
}

#[test]
fn a_window_with_pop_out_on_top_is_asked_on_top_from_its_first_present_out() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "onClose": true, "popOutOnTop": true, "popOut": true}],
        ["style", 1, {"size": {"height": 60}}], ["create", 2, "Pressable", {"onPress": true, "style": 1}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    assert!(u.core.output().popouts.is_empty(), "in the game's picture: nothing asked, on top or not");
    pop_box_pressed(&mut u, &can);
    let asks = u.core.output().popouts;
    assert_eq!(asks.len(), 1);
    assert!(asks[0].on_top, "on top as its system window is made");
}

#[test]
fn a_placed_window_brought_back_by_its_props_returns_to_its_place() {
    for prop in ["popOut", "titleBar"] {
        let mut u = Ui::new();
        u.commit(json!([["create", 1, "Window", {"title": "W", "onClose": true, "x": 300, "y": 200, "popOut": true}],
            ["style", 1, {"size": {"height": 60}}], ["create", 2, "Pressable", {"onPress": true, "style": 1}],
            ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
        let can = Input { flags: flag::POPOUTS, ..Input::default() };
        u.tick(&can);
        let was = u.core.window_frame((1, 1)).unwrap();
        pop_box_pressed(&mut u, &can);
        let shown = Input {
            popouts: vec![Popout { key: POPPED, scale: 1.5, close: false, size: None, size_gen: 0 }],
            ..can.clone()
        };
        u.tick(&shown);
        assert_eq!(u.core.window_frame((1, 1)).map(|f| [f[0], f[1]]), Some([0.0, 0.0]), "popped out");
        // (its mod takes the box away (or the whole bar), its size changing with it: back at its top-left)
        let mut props = json!({"title": "W", "onClose": true, "x": 300, "y": 200});
        props[prop] = json!(false);
        u.commit(json!([["set", 1, props]]));
        u.tick(&shown);
        u.tick(&can);
        let f = u.core.window_frame((1, 1)).unwrap();
        assert_eq!([f[0], f[1]], [was[0], was[1]], "{prop}: back at its place");
        assert!(u.core.output().popouts.is_empty());
    }
}

#[test]
fn a_click_from_a_desktop_window_brought_back_that_tick_reaches_no_window_in_the_picture() {
    let mut u = Ui::new();
    window(&mut u);
    // (a second window, its close box where the popped-out window's own pixels will be pressed)
    u.commit(
        json!([["create", 10, "Window", {"title": "B", "onClose": true, "x": 0, "y": 0, "width": 300, "popOut": true}],
        ["mount", 10, "window", null]]),
    );
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    let b = u.core.window_frame((1, 10)).expect("B laid out");
    let p = [b[2] - TITLE_BAR * u.core.scale_of((1, 10)) * 0.5, b[1] + TITLE_BAR * u.core.scale_of((1, 10)) * 0.5];
    // (B raised over the others: a click on it in the game's picture)
    click(&mut u, &shown, [b[0] + 20.0, b[3] - 4.0]);
    u.core.take_events();
    // (its mod takes the pop-out box away while the player presses in its system window, at B's close box's point)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOut": false}]]));
    let inside = Input { pointer_in: POPPED, pointer: p, flags: flag::POPOUTS | flag::POINTER_IN, ..shown.clone() };
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..inside.clone() });
    u.tick(&Input { released: button::LEFT, ..inside });
    let evs = u.core.take_events();
    assert!(!evs.iter().any(|e| e.kind == Ev::Close), "{evs:?}");
    assert!(!u.core.widgets.closed.get(&(1, 10)).copied().unwrap_or(false), "B open");
    // (the same press in the game's picture: B's close box, so the press above was on it)
    click(&mut u, &can, p);
    assert!(u.core.widgets.closed.get(&(1, 10)).copied().unwrap_or(false), "a press in the picture there closes B");
    assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false), "W open");
    assert!(u.core.output().popouts.is_empty(), "W asked no more");
}

#[test]
fn a_click_in_the_tick_a_window_gets_its_bar_back_is_tested_against_the_window_as_painted() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "titleBar": false}]]));
    u.tick(&Input::default());
    let f = u.core.window_frame((1, 1)).unwrap();
    let pr = u.core.hit((1, 2)).unwrap().rect;
    let p = [pr[2] - 2.0, pr[1] + 2.0];
    assert!(p[0] > f[2] - TITLE_BAR * u.core.scale_of((1, 1)), "under where its close box would be");
    u.core.take_events();
    // (the bar back and the press in one tick: the press is the control's the player saw, not the close box's)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "titleBar": true}]]));
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    assert_eq!(u.core.press, Some((1, 2)), "its control pressed");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Close));
    assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false));
    assert!(u.core.has_title_bar((1, 1)), "its bar laid out and painted in that tick");
}

#[test]
fn a_title_bar_drag_ends_when_its_window_loses_the_bar() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "onMove": true}]]));
    u.tick(&Input::default());
    let f = u.core.window_frame((1, 1)).unwrap();
    let held = |p: [f32; 2], pressed: u32| Input {
        pointer: p,
        pressed,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    };
    let at = [f[0] + 30.0, f[1] + 10.0];
    u.tick(&held(at, button::LEFT));
    u.tick(&held([at[0] + 40.0, at[1] + 30.0], 0));
    assert!(matches!(u.core.widgets.drag, Some(Drag::Move(..))), "dragged by its bar");
    let stopped = u.core.window_frame((1, 1)).unwrap();
    u.core.take_events();
    // (its mod takes the bar away in the very tick the pointer moves on and lets go: no move, no onMove, that tick)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "onMove": true, "titleBar": false}]]));
    u.tick(&Input { released: button::LEFT, ..held([at[0] + 120.0, at[1] + 90.0], 0) });
    assert!(u.core.widgets.drag.is_none(), "the drag ended with the bar");
    assert_eq!(u.core.window_frame((1, 1)).map(|f| [f[0], f[1]]), Some([stopped[0], stopped[1]]), "moved no more");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Move), "no onMove after the bar went");
}

#[test]
fn a_resizable_window_dragged_by_its_grip_follows_the_pointer_and_says_its_new_size() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "resizable": true, "width": 400, "height": 300,
        "onResize": true}]]));
    u.tick(&Input::default());
    let s = u.core.scale_of((1, 1));
    let f = u.core.window_frame((1, 1)).unwrap();
    let held = |p: [f32; 2], pressed: u32| Input {
        pointer: p,
        pressed,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    };
    let at = [f[2] - 10.0, f[3] - 10.0];
    u.tick(&held(at, button::LEFT));
    assert!(matches!(u.core.widgets.drag, Some(Drag::Resize(..))), "taken by its grip");
    let to = [at[0] + 100.0 * s, at[1] + 50.0 * s];
    u.tick(&held(to, 0));
    let g = u.core.window_frame((1, 1)).unwrap();
    assert_eq!([g[0], g[1]], [f[0], f[1]], "its top-left stays");
    assert!(((g[2] - g[0]) - (f[2] - f[0]) - 100.0 * s).abs() < 1.0, "wider by the drag: {f:?} -> {g:?}");
    assert!(((g[3] - g[1]) - (f[3] - f[1]) - 50.0 * s).abs() < 1.0, "taller by the drag: {f:?} -> {g:?}");
    u.core.take_events();
    // (let go a little further on, in the same input: the size it was left at, not the one last laid out)
    u.tick(&Input { released: button::LEFT, ..held([to[0] + 20.0 * s, to[1] + 10.0 * s], 0) });
    let sizes: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Resize).map(|e| e.payload).collect();
    assert!(
        matches!(sizes[..], [Payload::Size(w, h)] if (w - 520.0).abs() < 0.5 && (h - 360.0).abs() < 0.5),
        "onResize says the size it was left at: {sizes:?}"
    );
    let g = u.core.window_frame((1, 1)).unwrap();
    // (the size kept while the mod's own stays the same, and when the mod takes it as its own: not re-centred)
    u.commit(json!([["set", 1, {"title": "W2", "onClose": true, "resizable": true, "width": 400, "height": 300,
        "onResize": true, "onMove": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "kept");
    // (moved by its bar: its size kept, and kept when the mod writes onMove's place back as its x and y)
    let bar = [g[0] + 30.0, g[1] + 10.0];
    u.tick(&held(bar, button::LEFT));
    u.tick(&held([bar[0] + 30.0, bar[1] + 20.0], 0));
    u.core.take_events();
    u.tick(&Input { released: button::LEFT, ..held([bar[0] + 30.0, bar[1] + 20.0], 0) });
    let moved = u.core.take_events().into_iter().find(|e| e.kind == Ev::Move).map(|e| e.payload);
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(((g[2] - g[0]) - 520.0 * s).abs() < 1.0, "its size kept by the move: {g:?}");
    let Some(Payload::Point(x, y)) = moved else { panic!("onMove: {moved:?}") };
    u.commit(json!([["set", 1, {"title": "W2", "onClose": true, "resizable": true, "width": 400, "height": 300,
        "x": x, "y": y, "onResize": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "kept with the mod's x and y");
    let [Payload::Size(w, h)] = sizes[..] else { unreachable!() };
    u.commit(json!([["set", 1, {"title": "W2", "onClose": true, "resizable": true, "width": w, "height": h,
        "onResize": true}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "kept where it was, its size the mod's");
    // (a new size from the mod wins again, and a move after does not bring the player's back)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "resizable": true, "width": 420, "height": 300,
        "onResize": true}]]));
    u.tick(&Input::default());
    let h = u.core.window_frame((1, 1)).unwrap();
    assert!(((h[2] - h[0]) - 420.0 * s).abs() < 1.0, "the mod's new width: {h:?}");
    let bar = [h[0] + 30.0, h[1] + 10.0];
    u.tick(&held(bar, button::LEFT));
    u.tick(&held([bar[0] + 30.0, bar[1] + 20.0], 0));
    u.tick(&Input { released: button::LEFT, ..held([bar[0] + 30.0, bar[1] + 20.0], 0) });
    let m = u.core.window_frame((1, 1)).unwrap();
    assert!((m[0] - h[0] - 30.0).abs() < 1.0, "moved: {h:?} -> {m:?}");
    assert!(((m[2] - m[0]) - 420.0 * s).abs() < 1.0, "still the mod's width: {m:?}");
}

#[test]
fn a_fullscreen_window_has_no_grip() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "resizable": true, "fullscreen": true,
        "onResize": true}]]));
    u.tick(&Input::default());
    let f = u.core.window_frame((1, 1)).unwrap();
    let p = [f[2] - 10.0, f[3] - 10.0];
    u.tick(&Input {
        pointer: p,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    assert!(!matches!(u.core.widgets.drag, Some(Drag::Resize(..))), "no resize of a window that fills the screen");
}

/// The left button held with the pointer at `p` in the game's picture (`pressed`: this tick's press).
fn pressing(p: [f32; 2], pressed: u32) -> Input {
    Input { pointer: p, pressed, buttons: button::LEFT, flags: flag::POINTER_IN, ..Input::default() }
}

/// Window 1 of [`window`] given `props` (resizable, onResize) and laid out: its frame and its scale.
fn resizable(u: &mut Ui, props: Value) -> ([f32; 4], f32) {
    window(u);
    u.commit(json!([["set", 1, props]]));
    u.tick(&Input::default());
    (u.core.window_frame((1, 1)).unwrap(), u.core.scale_of((1, 1)))
}

/// Its grip taken and dragged by `d` (target px): the pointer where it is now.
fn drag_grip(u: &mut Ui, f: [f32; 4], d: [f32; 2]) -> [f32; 2] {
    let at = [f[2] - 10.0, f[3] - 10.0];
    u.tick(&pressing(at, button::LEFT));
    assert!(matches!(u.core.widgets.drag, Some(Drag::Resize(..))), "taken by its grip");
    let to = [at[0] + d[0], at[1] + d[1]];
    u.tick(&pressing(to, 0));
    to
}

/// This tick's onResize sizes.
fn resizes(u: &mut Ui) -> Vec<Payload> {
    u.core.take_events().into_iter().filter(|e| e.kind == Ev::Resize).map(|e| e.payload).collect()
}

fn about(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.5
}

#[test]
fn a_grip_let_go_outside_the_games_picture_leaves_the_window_at_its_last_size() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    let g = u.core.window_frame((1, 1)).unwrap();
    u.core.take_events();
    // (the host's release with the pointer outside: no place, the button up)
    u.tick(&Input { released: button::LEFT, ..Input::default() });
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "its last size, not one at the picture's corner");
    let r = resizes(&mut u);
    assert!(matches!(r[..], [Payload::Size(w, h)] if about(w, 500.0) && about(h, 350.0)), "{r:?} (to {to:?})");
}

#[test]
fn a_grip_near_the_screens_edge_stays_on_it() {
    let mut u = Ui::new();
    let (_, s) = resizable(&mut u, json!({"resizable": true, "width": 100, "height": 100, "onResize": true}));
    // (narrower than its bar's boxes, against the screen's right edge)
    u.commit(json!([["set", 1, {"x": 1920.0 / s - 100.0, "y": 300}]]));
    u.tick(&Input::default());
    let f = u.core.window_frame((1, 1)).unwrap();
    assert!(about(f[2], 1920.0), "against the edge: {f:?}");
    drag_grip(&mut u, f, [0.0, 20.0 * s]);
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(g[2] <= 1920.5, "its grip on the screen: {f:?} -> {g:?}");
    assert!(g[2] - g[0] >= 3.0 * TITLE_BAR * s - 0.5, "as wide as its bar's boxes: {g:?}");
}

#[test]
fn on_resize_gives_the_size_laid_out_within_the_style_s_limits() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["style", 92, {"maxSize": {"width": 450}}],
        ["set", 1, {"style": 92, "resizable": true, "width": 400, "height": 300, "onResize": true}]]));
    u.tick(&Input::default());
    let (f, s) = (u.core.window_frame((1, 1)).unwrap(), u.core.scale_of((1, 1)));
    let to = drag_grip(&mut u, f, [120.0 * s, 0.0]);
    u.core.take_events();
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(about(g[2] - g[0], 450.0 * s), "drawn at its most: {g:?}");
    let r = resizes(&mut u);
    let [Payload::Size(w, h)] = r[..] else { panic!("{r:?}") };
    assert!(about(w, 450.0), "the size drawn: {r:?}");
    u.commit(json!([["set", 1, {"width": w, "height": h}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "written back: the same frame");
}

#[test]
fn a_padded_window_sized_by_its_content_follows_its_grip_and_its_size_written_back_keeps_it() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["style", 92, {"boxSizing": "contentBox", "padding": 20}],
        ["set", 1, {"style": 92, "resizable": true, "width": 400, "height": 300, "onResize": true}]]));
    u.tick(&Input::default());
    let (f, s) = (u.core.window_frame((1, 1)).unwrap(), u.core.scale_of((1, 1)));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(about(g[2] - g[0], f[2] - f[0] + 100.0 * s), "wider by the drag: {f:?} -> {g:?}");
    assert!(about(g[3] - g[1], f[3] - f[1] + 50.0 * s), "taller by the drag: {f:?} -> {g:?}");
    u.core.take_events();
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    let r = resizes(&mut u);
    let [Payload::Size(w, h)] = r[..] else { panic!("{r:?}") };
    assert!(about(w, 500.0) && about(h, 350.0), "as its props take it: {r:?}");
    u.commit(json!([["set", 1, {"width": w, "height": h}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "written back: the same frame");
}

#[test]
fn a_size_given_by_the_mod_while_the_grip_is_held_ends_the_resize() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    u.core.take_events();
    // (the mod's new width comes with the release)
    u.commit(json!([["set", 1, {"width": 420}]]));
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    assert!(resizes(&mut u).is_empty(), "no onResize: the mod's size won");
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(about(g[2] - g[0], 420.0 * s), "the mod's width: {g:?}");
}

#[test]
fn a_place_given_by_the_mod_while_the_grip_is_held_ends_the_resize_at_the_mod_s_size() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    u.core.take_events();
    // (the mod moves it: its size is its own again, not the one dragged so far)
    u.commit(json!([["set", 1, {"x": 100, "y": 100}]]));
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    assert!(resizes(&mut u).is_empty(), "no onResize: the mod's place won");
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(about(g[2] - g[0], f[2] - f[0]) && about(g[3] - g[1], f[3] - f[1]), "its own size: {f:?} -> {g:?}");
}

#[test]
fn a_size_the_mod_replaced_does_not_come_back_with_its_old_props() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    u.commit(json!([["set", 1, {"width": 420}]]));
    u.tick(&Input::default());
    u.commit(json!([["set", 1, {"width": 400}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(f), "the mod's 400 x 300, where the mod puts it");
}

#[test]
fn a_window_closed_while_its_grip_is_held_says_no_size() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    u.core.take_events();
    u.tick(&Input { nav: navb::BACK, ..pressing(to, 0) });
    assert!(u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false), "closed");
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    assert!(resizes(&mut u).is_empty(), "no onResize for a closed window");
    assert!(u.core.widgets.places.get(&(1, 1)).is_none_or(|p| p.w == 0.0), "the size dragged so far dropped");
}

#[test]
fn a_click_on_the_grip_keeps_a_window_sized_by_its_contents() {
    let mut u = Ui::new();
    let (f, _) = resizable(&mut u, json!({"resizable": true, "onResize": true}));
    let at = [f[2] - 10.0, f[3] - 10.0];
    u.tick(&pressing(at, button::LEFT));
    u.tick(&pressing(at, 0));
    u.tick(&Input { released: button::LEFT, ..pressing(at, 0) });
    assert!(u.core.widgets.places.get(&(1, 1)).is_none_or(|p| p.w == 0.0), "no size of the player's");
    assert!(resizes(&mut u).is_empty(), "nothing resized: no onResize");
    // (nor for one the player resized before)
    let s = u.core.scale_of((1, 1));
    let to = drag_grip(&mut u, f, [100.0 * s, 0.0]);
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    u.core.take_events();
    let g = u.core.window_frame((1, 1)).unwrap();
    let at = [g[2] - 10.0, g[3] - 10.0];
    u.tick(&pressing(at, button::LEFT));
    u.tick(&Input { released: button::LEFT, ..pressing(at, 0) });
    assert!(resizes(&mut u).is_empty(), "pressed and let go where it was: no onResize");
    assert_eq!(u.core.window_frame((1, 1)), Some(g));
}

#[test]
fn a_window_removed_for_good_leaves_no_place() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    assert!(u.core.widgets.places.contains_key(&(1, 1)));
    u.commit(json!([["unmount", 1]]));
    u.tick(&Input::default());
    assert!(u.core.widgets.places.contains_key(&(1, 1)), "kept while unmounted");
    u.commit(json!([["remove", 1]]));
    u.tick(&Input::default());
    assert!(!u.core.widgets.places.contains_key(&(1, 1)), "gone with it");
}

#[test]
fn a_centred_window_whose_mod_writes_on_resize_s_size_back_stays_where_it_was_left() {
    let mut u = Ui::new();
    let (f, s) = resizable(&mut u, json!({"resizable": true, "width": 400, "height": 300, "onResize": true}));
    let to = drag_grip(&mut u, f, [100.0 * s, 50.0 * s]);
    u.core.take_events();
    u.tick(&Input { released: button::LEFT, ..pressing(to, 0) });
    let r = resizes(&mut u);
    let [Payload::Size(w, h)] = r[..] else { panic!("{r:?}") };
    let g = u.core.window_frame((1, 1)).unwrap();
    assert!(about(g[0], f[0]) && about(g[1], f[1]), "its top-left where it was: {f:?} -> {g:?}");
    u.commit(json!([["set", 1, {"width": w, "height": h}]]));
    u.tick(&Input::default());
    assert_eq!(u.core.window_frame((1, 1)), Some(g), "not centred again at its new size");
}

#[test]
fn back_in_a_desktop_window_brought_back_that_tick_brings_it_back_open_and_a_later_back_closes_it() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    let focused = Input { focus_in: POPPED, ..shown.clone() };
    u.tick(&focused);
    u.core.take_events();
    // (Esc in its system window, in the tick its mod takes the pop-out box away)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOut": false}]]));
    u.tick(&Input { nav: navb::BACK, ..focused });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Close), "brought back, not closed");
    assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false));
    assert!(u.core.output().popouts.is_empty(), "asked no more");
    // (in the game's picture now, still focused: Back closes it)
    u.tick(&can);
    u.tick(&Input { nav: navb::BACK, ..can.clone() });
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close), "a later Back closes it");
}

#[test]
fn an_esc_in_a_desktop_window_merged_into_a_later_present_with_the_game_focused_closes_nothing() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&Input { focus_in: POPPED, ..shown.clone() });
    u.core.take_events();
    // (Esc in its system window as its mod takes the box away; the UI thread takes that present only with the next,
    //  the system's focus back in the game's window by then)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOut": false}]]));
    let esc = Input { nav: navb::BACK, focus_in: POPPED, keys: vec![0x1B], ..shown.clone() };
    let mut later = Input { focus_in: 0, ..shown.clone() };
    later.absorb(esc);
    assert_eq!((later.nav, later.keys.len()), (0, 0), "the desktop window's Esc not carried into the game's present");
    u.tick(&later);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Close), "brought back, not closed");
    assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false));
    // (a Back of the game's own, merged the same way, still reaches it)
    let back = Input { nav: navb::BACK, ..can.clone() };
    let mut next = can.clone();
    next.absorb(back);
    u.tick(&next);
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close), "the game's Back closes it");
}

#[test]
fn text_typed_in_a_popped_out_window_survives_its_focus_going_away_and_back_while_presents_merge() {
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    let shown =
        Input { popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }], ..can };
    let typing = Input { focus_in: POPPED, ..shown.clone() };
    // ("a" typed in its system window; the focus away to the game and back, all before the UI takes a present)
    let first = Input { text: "a".into(), ..typing.clone() };
    let mut away = Input { focus_in: 0, ..shown.clone() };
    away.absorb(first);
    assert_eq!((away.text.as_str(), away.parked.len()), ("", 1), "kept aside while the game has the focus");
    let mut back = typing.clone();
    back.absorb(away);
    assert_eq!(back.text, "a", "given back with the focus");
    assert!(back.parked.is_empty());
    // (and a Back typed while the game had the focus is not carried into the popped-out window)
    let mut game_back = Input { focus_in: 0, nav: navb::BACK, ..shown.clone() };
    game_back.absorb(Input { text: "b".into(), ..typing.clone() });
    let mut again = typing.clone();
    again.absorb(game_back);
    assert_eq!((again.nav, again.text.as_str()), (0, "b"), "the game's Back left out, the window's text kept");
}

#[test]
fn text_typed_before_a_click_on_another_field_in_merged_presents_reaches_the_field_it_was_typed_into() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 600, "popOut": true}],
        ["style", 1, {"size": {"width": 400, "height": 60}, "flexShrink": 0}],
        ["create", 2, "TextInput", {"value": "", "onChange": true, "style": 1}],
        ["create", 3, "TextInput", {"value": "", "onChange": true, "style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    let mid = |u: &Ui, id: u32| {
        let r = u.core.hit((1, id)).unwrap().visible;
        [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5]
    };
    let (a, b) = (mid(&u, 2), mid(&u, 3));
    let at = |p: [f32; 2]| Input {
        pointer_in: POPPED,
        focus_in: POPPED,
        pointer: p,
        flags: flag::POPOUTS | flag::POINTER_IN,
        ..shown.clone()
    };
    // (field A clicked: typed into)
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at(a) });
    u.tick(&Input { released: button::LEFT, ..at(a) });
    u.core.take_events();
    // ("x" typed in A; the focus away to the game and back; then a click on B: one merged present for the UI)
    let mut away = Input { focus_in: 0, ..at(a) };
    away.absorb(Input { text: "x".into(), ..at(a) });
    let mut click_b = Input { pressed: button::LEFT, buttons: button::LEFT, ..at(b) };
    click_b.absorb(away);
    assert_eq!((click_b.early.text.as_str(), click_b.text.as_str()), ("x", ""), "taken before the click");
    u.tick(&click_b);
    u.tick(&Input { released: button::LEFT, ..at(b) });
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| e.node == 2 && e.kind == Ev::Change && e.payload == Payload::Text("x".into())),
        "A has the x: {evs:?}"
    );
    assert!(!evs.iter().any(|e| e.node == 3 && e.kind == Ev::Change), "B has nothing: {evs:?}");
}

/// A click on field B, then "x" typed there, then a middle click at the same place, all one merged present for the UI:
/// the left click opens B before the x, as its present had it, though the newest present has a press of its own.
#[test]
fn text_typed_after_a_click_on_a_field_stays_after_it_when_a_later_press_is_merged_in() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W", "width": 600, "popOut": true}],
        ["style", 1, {"size": {"width": 400, "height": 60}, "flexShrink": 0}],
        ["create", 2, "TextInput", {"value": "", "onChange": true, "style": 1}],
        ["create", 3, "TextInput", {"value": "", "onChange": true, "style": 1}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    let mid = |u: &Ui, id: u32| {
        let r = u.core.hit((1, id)).unwrap().visible;
        [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5]
    };
    let (a, b) = (mid(&u, 2), mid(&u, 3));
    let at = |p: [f32; 2]| Input {
        pointer_in: POPPED,
        focus_in: POPPED,
        pointer: p,
        flags: flag::POPOUTS | flag::POINTER_IN,
        ..shown.clone()
    };
    // (field A clicked: typed into)
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at(a) });
    u.tick(&Input { released: button::LEFT, ..at(a) });
    u.core.take_events();
    // (a left click on B, "x" typed, a middle click at B: one merged present)
    let mut typed = Input { text: "x".into(), released: button::LEFT, ..at(b) };
    typed.absorb(Input { pressed: button::LEFT, buttons: button::LEFT, ..at(b) });
    let mut middle_b = Input { pressed: button::MIDDLE, buttons: button::MIDDLE, ..at(b) };
    middle_b.absorb(typed);
    assert_eq!(
        (middle_b.early.text.as_str(), middle_b.text.as_str(), middle_b.pressed & button::LEFT),
        ("", "x", button::LEFT),
        "the x after the left click, which stays"
    );
    u.tick(&middle_b);
    u.tick(&Input { released: button::MIDDLE, ..at(b) });
    let evs = u.core.take_events();
    assert!(
        evs.iter().any(|e| e.node == 3 && e.kind == Ev::Change && e.payload == Payload::Text("x".into())),
        "B has the x: {evs:?}"
    );
    assert!(!evs.iter().any(|e| e.node == 2 && e.kind == Ev::Change), "A has nothing: {evs:?}");
}

#[test]
fn a_slider_dragged_in_a_desktop_window_brought_back_shows_the_mods_value_again_with_no_change_told() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["set", 4, {"style": 91, "min": 0, "max": 10, "step": 1, "value": 5, "onChange": true,
        "commitOnRelease": true}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    pop_box_pressed(&mut u, &can);
    let shown = Input {
        popouts: vec![Popout { key: POPPED, scale: 1.0, close: false, size: None, size_gen: 0 }],
        ..can.clone()
    };
    u.tick(&shown);
    let r = u.core.hit((1, 4)).expect("the slider, popped out").rect;
    let inside = |p: [f32; 2], pressed: u32, buttons: u32| Input {
        pointer_in: POPPED,
        pointer: p,
        pressed,
        buttons,
        flags: flag::POPOUTS | flag::POINTER_IN,
        ..shown.clone()
    };
    let mid = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    u.tick(&inside(mid, button::LEFT, button::LEFT));
    u.tick(&inside([r[2] - 4.0, mid[1]], 0, button::LEFT));
    assert!(u.core.widgets.pending.contains_key(&(1, 4)), "dragged: its value shown before the release");
    u.core.take_events();
    // (its mod takes the pop-out box away mid-drag; the pointer goes on and lets go in the system window)
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOut": false}]]));
    u.tick(&inside([r[2] - 2.0, mid[1]], 0, button::LEFT));
    u.tick(&Input { released: button::LEFT, ..inside([r[2] - 2.0, mid[1]], 0, 0) });
    assert!(u.core.widgets.pending.is_empty(), "the dragged value dropped: the mod's shown again");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change), "no change told");
}

#[test]
fn a_click_on_the_pop_out_box_in_the_tick_its_mod_takes_it_away_asks_nothing_of_the_host() {
    for prop in ["popOut", "titleBar"] {
        let mut u = Ui::new();
        window(&mut u);
        let can = Input { flags: flag::POPOUTS, ..Input::default() };
        u.tick(&can);
        let p = middle(u.core.pop_box((1, 1)).expect("its box"));
        let mut props = json!({"title": "W", "onClose": true});
        props[prop] = json!(false);
        u.commit(json!([["set", 1, props]]));
        u.tick(&Input {
            pointer: p,
            pressed: button::LEFT,
            buttons: button::LEFT,
            flags: flag::POPOUTS | flag::POINTER_IN,
            ..Input::default()
        });
        assert!(u.core.output().popouts.is_empty(), "{prop}: nothing asked in that tick");
        u.tick(&Input {
            pointer: p,
            released: button::LEFT,
            flags: flag::POPOUTS | flag::POINTER_IN,
            ..Input::default()
        });
        assert!(u.core.output().popouts.is_empty(), "{prop}: nor after");
        assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false), "{prop}: not closed either");
    }
}

#[test]
fn a_window_without_its_bar_keeps_its_styles_top_padding_as_it_is() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"padding": {"top": 24}, "size": {"width": 600}}],
        ["style", 2, {"size": {"height": 40}}],
        ["create", 1, "Window", {"title": "W", "style": 1, "titleBar": false}],
        ["create", 2, "Pressable", {"onPress": true, "style": 2}], ["insert", 1, 2, 0],
        ["mount", 1, "window", null]]));
    u.tick(&Input::default());
    let inset = |u: &Ui| {
        let f = u.core.window_frame((1, 1)).unwrap();
        (u.core.hit((1, 2)).unwrap().rect[1] - f[1]) / u.core.scale_of((1, 1))
    };
    assert!((inset(&u) - 24.0).abs() < 0.5, "its own 24 px, nothing added: {}", inset(&u));
    // (with its bar: the bar's height added to it)
    u.commit(json!([["set", 1, {"title": "W", "style": 1, "titleBar": true}]]));
    u.tick(&Input::default());
    assert!((inset(&u) - 24.0 - TITLE_BAR).abs() < 0.5, "under the bar: {}", inset(&u));
}

#[test]
fn the_close_box_or_back_of_a_popped_out_window_brings_it_back_open_and_closes_it_once_back() {
    let mut u = Ui::new();
    window(&mut u);
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    let was = u.core.window_frame((1, 1)).unwrap();
    for back_key in [false, true] {
        pop_box_pressed(&mut u, &can);
        let shown = Input {
            popouts: vec![Popout { key: POPPED, scale: 1.5, close: false, size: None, size_gen: 0 }],
            ..can.clone()
        };
        u.tick(&shown);
        assert_eq!(u.core.window_frame((1, 1)).map(|f| [f[0], f[1]]), Some([0.0, 0.0]), "popped out");
        u.core.take_events();
        if back_key {
            // (Escape, or the controller's B, in its system window that has the system's focus)
            let focused = Input { focus_in: POPPED, ..shown.clone() };
            u.tick(&focused);
            u.tick(&Input { nav: navb::BACK, ..focused });
        } else {
            // (its close box, pressed in its system window)
            let inside = Input { pointer_in: POPPED, ..shown.clone() };
            let p = middle(close_box(&u));
            click(&mut u, &inside, p);
        }
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Close), "not closed (back key: {back_key})");
        assert!(!u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false));
        assert!(u.core.output().popouts.is_empty(), "asked no more: its host closes its system window");
        assert_eq!(u.core.window_frame((1, 1)), Some(was), "back where it was in the game's picture");
        u.tick(&can);
    }
    // (back in the game's picture, its close box closes it)
    let p = middle(close_box(&u));
    click(&mut u, &can, p);
    assert!(u.core.take_events().iter().any(|e| e.node == 1 && e.kind == Ev::Close));
    assert!(u.core.widgets.closed.get(&(1, 1)).copied().unwrap_or(false));
}

#[test]
fn a_keys_block_is_the_keys_and_the_pads_mode_and_a_switch_lays_out_every_root_that_has_one() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 540, "height": 60}}],
        ["style", 2, {"size": {"width": 10, "height": 10}, "keys": {"size": {"width": 20, "height": 10}}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Choice", {"style": 1, "options": ["A", "B"], "value": 0, "onChange": true}],
        ["create", 3, "Box", {"style": 2, "onLayout": true}], ["create", 4, "Box", {}],
        ["insert", 1, 2, 0], ["insert", 4, 3, 0], ["mount", 1, "window", {"focus": true}], ["mount", 4, "hud", null]]));
    let size = |u: &mut Ui| {
        u.core.take_events().iter().rev().find_map(|e| match e.payload {
            Payload::Size(w, _) if e.kind == Ev::Layout => Some(w),
            _ => None,
        })
    };
    u.tick(&Input { pointer: [5.0, 5.0], flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input { pointer: [50.0, 50.0], flags: flag::POINTER_IN, ..Input::default() });
    let _ = size(&mut u);
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(size(&mut u), Some(20.0), "the keys' look");
    u.tick(&Input { pointer: [400.0, 400.0], flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(size(&mut u), Some(10.0), "the pointer's look");
}

#[test]
fn a_choices_children_take_its_states() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 540, "height": 60}}],
        ["style", 2, {"size": {"width": 10, "height": 10}, "disabled": {"size": {"width": 30, "height": 10}}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Choice", {"style": 1, "options": ["A"], "value": 0, "disabled": true}],
        ["create", 3, "Box", {"style": 2, "onLayout": true}],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Layout && e.payload == Payload::Size(30.0, 10.0)));
}

#[test]
fn a_sliders_parts_are_its_look_its_fill_its_values_share_and_a_drag_maps_onto_its_track() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 540, "height": 60}, "flexDirection": "row", "padding": {"left": 70}}],
        ["style", 2, {"size": {"width": 400, "height": 12}, "flexDirection": "row"}], ["style", 3, {"size": {"height": 12}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Slider", {"style": 1, "min": 0, "max": 100, "value": 25, "onChange": true}],
        ["create", 3, "Box", {"style": 2, "part": "track"}], ["create", 4, "Box", {"style": 3, "part": "fill", "onLayout": true}],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["insert", 3, 4, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let widths = |u: &mut Ui| {
        u.core
            .take_events()
            .iter()
            .filter_map(|e| match e.payload {
                Payload::Size(w, _) if e.kind == Ev::Layout && e.node == 4 => Some(w),
                _ => None,
            })
            .next_back()
    };
    assert_eq!(widths(&mut u), Some(100.0), "the fill: a quarter of its track");
    // (a click three quarters along the track, wherever the Slider's own box is: its value from the track)
    let m = u.core.middle_of((1, 2)).unwrap();
    let track_left = m[0] - 270.0 + 70.0;
    let at = [track_left + 300.0, m[1]];
    u.tick(&Input { pointer: at, flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input {
        pointer: at,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    let e = u.core.take_events();
    let v = e.iter().find_map(|e| match e.payload {
        Payload::Number(v) if e.kind == Ev::Change => Some(v),
        _ => None,
    });
    assert!(v.is_some_and(|v| (v - 75.0).abs() < 1.5), "{v:?}");
}

#[test]
fn a_box_that_asks_hears_the_help_of_the_control_the_player_is_at_in_its_root() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 60}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"style": 1, "label": "First", "help": "Does one thing.", "onPress": true}],
        ["create", 3, "Pressable", {"style": 1, "label": "Second", "onPress": true}],
        ["create", 4, "Box", {"onHelp": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let helps = |u: &mut Ui| {
        u.core
            .take_events()
            .into_iter()
            .filter(|e| e.kind == Ev::Help && e.node == 4)
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };
    assert_eq!(helps(&mut u), vec![Payload::Help("First".into(), "Does one thing.".into())], "the first control's");
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert_eq!(helps(&mut u), vec![Payload::Help("Second".into(), String::new())], "the next's, with no help");
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    assert!(helps(&mut u).is_empty(), "no change, nothing told");
    // (with the pointer: the control under it, the focus left where it was)
    let first = u.core.middle_of((1, 2)).unwrap();
    let over = Input { pointer: first, flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&Input { pointer: [first[0] + 40.0, first[1]], flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&over);
    assert_eq!(helps(&mut u).last(), Some(&Payload::Help("First".into(), "Does one thing.".into())), "the pointer's");
}

#[test]
fn a_box_that_asks_after_the_focus_settled_hears_the_help_shown_now() {
    // (a debug page renders its rows and a HelpLine only once it is open: the HelpLine's Box comes after the focus is
    //  on the first row, and must still hear that row's help, not wait for the focus to move)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 60}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"style": 1, "label": "First", "help": "Does one thing.", "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    let helps = |u: &mut Ui| {
        u.core
            .take_events()
            .into_iter()
            .filter(|e| e.kind == Ev::Help && e.node == 4)
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };
    assert!(helps(&mut u).is_empty(), "no Box asks yet");
    u.commit(json!([["create", 4, "Box", {"onHelp": true}], ["insert", 1, 4, 0]]));
    u.tick(&Input::default());
    assert_eq!(helps(&mut u), vec![Payload::Help("First".into(), "Does one thing.".into())], "told on its first frame");
    // (its props set again, as a HelpLine is drawn again with what it heard: told nothing more, or it would never rest)
    u.commit(json!([["set", 4, {"onHelp": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    assert!(helps(&mut u).is_empty(), "nothing changed, nothing told");
}

#[test]
fn a_box_that_asks_while_the_event_queue_is_full_is_told_once_there_is_room() {
    // (a HelpLine mounted on a frame whose queue its layout and other events filled: it hears the help a frame later,
    //  not left on its placeholder until the focus moves)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 60}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"style": 1, "label": "First", "help": "Does one thing.", "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    u.core.take_events();
    u.commit(json!([["create", 4, "Box", {"onHelp": true}], ["insert", 1, 4, 0]]));
    let serial = u.core.helped.expect("the focus is shown").0.0;
    let filler = || Event { pause_visit: None, mod_serial: serial, node: 2, kind: Ev::Press, payload: Payload::None };
    u.core.events.resize_with(crate::caps::EVENTS, filler);
    u.tick(&Input::default());
    let helps = |u: &mut Ui| {
        u.core
            .take_events()
            .into_iter()
            .filter(|e| e.kind == Ev::Help && e.node == 4)
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };
    assert!(helps(&mut u).is_empty(), "no room on that frame");
    u.tick(&Input::default());
    assert_eq!(helps(&mut u), vec![Payload::Help("First".into(), "Does one thing.".into())], "told on the next");
    u.tick(&Input::default());
    assert!(helps(&mut u).is_empty(), "and only once");
}

#[test]
fn a_help_change_the_full_queue_cut_short_ends_with_each_box_hearing_what_its_root_shows() {
    // (the focus goes to another window on a frame with room for one event at most, then back before there is room:
    //  each HelpLine ends on what its own window shows, the first's on its control's help, the other's on nothing)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 60}}],
        ["create", 1, "Window", {"title": "One"}],
        ["create", 2, "Pressable", {"style": 1, "label": "A", "help": "In one.", "onPress": true}],
        ["create", 4, "Box", {"onHelp": true}],
        ["insert", 1, 2, 0], ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}],
        ["create", 11, "Window", {"title": "Two"}],
        ["create", 12, "Pressable", {"style": 1, "label": "B", "help": "In two.", "onPress": true}],
        ["create", 14, "Box", {"onHelp": true}],
        ["insert", 11, 12, 0], ["insert", 11, 14, 0], ["mount", 11, "window", null]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    u.core.take_events();
    let serial = u.core.helped.expect("the focus is shown").0.0;
    let mut heard: HashMap<u32, Payload> = HashMap::new();
    let mut listen = |u: &mut Ui| {
        for e in u.core.take_events().into_iter().filter(|e| e.kind == Ev::Help) {
            heard.insert(e.node, e.payload);
        }
    };
    u.core.set_focus(Some((serial, 12)));
    let filler = || Event { pause_visit: None, mod_serial: serial, node: 2, kind: Ev::Press, payload: Payload::None };
    u.core.events.resize_with(crate::caps::EVENTS - 1, filler);
    u.tick(&Input::default());
    listen(&mut u);
    u.core.set_focus(Some((serial, 2)));
    u.core.events.resize_with(crate::caps::EVENTS - 1, filler);
    u.tick(&Input::default());
    listen(&mut u);
    for _ in 0..3 {
        u.tick(&Input::default());
        listen(&mut u);
    }
    assert_eq!(heard.get(&4), Some(&Payload::Help("A".into(), "In one.".into())), "its window's control: {heard:?}");
    assert_eq!(heard.get(&14), Some(&Payload::Help(String::new(), String::new())), "nothing in its window: {heard:?}");
}

#[test]
fn a_change_of_the_help_shown_while_the_event_queue_is_full_is_told_once_there_is_room() {
    // (the focus leaves every control on a frame whose queue is full: the HelpLine hears that nothing shows a frame
    //  later, not the old help kept until the focus comes back)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 60}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"style": 1, "label": "First", "help": "Does one thing.", "onPress": true}],
        ["create", 3, "Pressable", {"style": 1, "label": "Second", "help": "Does another.", "onPress": true}],
        ["create", 4, "Box", {"onHelp": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    u.core.take_events();
    let serial = u.core.helped.expect("the focus is shown").0.0;
    u.core.set_focus(None);
    let filler = || Event { pause_visit: None, mod_serial: serial, node: 2, kind: Ev::Press, payload: Payload::None };
    u.core.events.resize_with(crate::caps::EVENTS, filler);
    u.tick(&Input::default());
    let helps = |u: &mut Ui| {
        u.core
            .take_events()
            .into_iter()
            .filter(|e| e.kind == Ev::Help && e.node == 4)
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };
    assert!(helps(&mut u).is_empty(), "no room on that frame");
    u.tick(&Input::default());
    assert_eq!(helps(&mut u), vec![Payload::Help(String::new(), String::new())], "told on the next");
    u.tick(&Input::default());
    assert!(helps(&mut u).is_empty(), "and only once");
}

#[test]
fn a_box_that_asks_hears_the_help_of_the_control_the_player_stays_at_when_it_changes() {
    // (a SettingRow's help follows the option chosen and its lock while the focus stays on it: a HelpLine says the new
    //  help, not the one the row had when the focus came)
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 60}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Pressable", {"style": 1, "label": "Corner", "help": "At the left edge.", "onPress": true}],
        ["create", 4, "Box", {"onHelp": true}],
        ["insert", 1, 2, 0], ["insert", 1, 4, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    let helps = |u: &mut Ui| {
        u.core
            .take_events()
            .into_iter()
            .filter(|e| e.kind == Ev::Help && e.node == 4)
            .map(|e| e.payload)
            .collect::<Vec<_>>()
    };
    assert_eq!(helps(&mut u).last(), Some(&Payload::Help("Corner".into(), "At the left edge.".into())));
    u.commit(json!([["set", 2, {"style": 1, "label": "Corner", "help": "At the right edge.", "onPress": true}]]));
    u.tick(&Input::default());
    assert_eq!(helps(&mut u), vec![Payload::Help("Corner".into(), "At the right edge.".into())], "its new help");
    u.commit(json!([["set", 2, {"style": 1, "label": "Corner", "help": "At the right edge.", "onPress": true}]]));
    u.tick(&Input::default());
    u.tick(&Input::default());
    assert!(helps(&mut u).is_empty(), "the same help again: nothing told");
}

#[test]
fn a_hosted_pages_dropdown_stays_in_its_card_above_the_hint_bar_with_the_pointer_and_the_keys() {
    // (a page's card full (the top 100 to 1000) and compact (the bottom half, 540 to 1000), its hint bar 80 high; a
    //  Choice at the card's bottom, its list of 6 too long to fit under it)
    for (card, compact) in [([100.0, 100.0, 900.0, 1000.0], false), ([20.0, 540.0, 500.0, 1000.0], true)] {
        for keys in [false, true] {
            let mut u = Ui::new();
            u.commit(json!([["style", 1, {"flexDirection": "column", "size": {"height": "100%"},
                    "justifyContent": "end"}],
                ["create", 1, "Box", {"style": 1}],
                ["style", 90, {"size": {"width": 400, "height": 60}}],
                ["create", 2, "Choice", {"style": 90, "options": ["A", "B", "C", "D", "E", "F"], "value": 0,
                    "onChange": true}],
                ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
            let host = Some(Host {
                rect: card,
                mod_id: "test".into(),
                surface: 1,
                bar: None,
                fallback: None,
                unhosted: None,
                hint_bar: 80.0,
                lift: false,
                action: None,
                density: 1.0,
                ..Host::default()
            });
            let at = |p: [f32; 2], nav: u32, pressed, released| Input {
                flags: flag::MENU_OPEN | flag::HOSTED | if keys { 0 } else { flag::POINTER_IN },
                pointer: p,
                nav,
                pressed,
                released,
                host: host.clone(),
                ..Input::default()
            };
            for _ in 0..30 {
                u.tick(&at([0.0, 0.0], 0, 0, 0));
            }
            let r = u.core.hit((1, 2)).unwrap().rect;
            if keys {
                u.tick(&at([0.0, 0.0], navb::CONFIRM, 0, 0));
            } else {
                let m = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
                u.tick(&at(m, 0, 0, 0));
                u.tick(&at(m, 0, button::LEFT, 0));
                u.tick(&at(m, 0, 0, button::LEFT));
            }
            let (_, list, _) = u.core.dropdown().expect("open");
            let what = format!("compact {compact}, keys {keys}: {list:?}, its control {r:?}");
            assert!(list[3] <= r[1], "over its control, where there is room: {what}");
            assert!(list[1] >= card[1] && list[3] <= card[3] - 80.0, "inside its card, above the bar: {what}");
        }
    }
}

// ---- themes

fn mod_theme(text: &str) -> crate::style::Theme {
    crate::theme::parse(text).expect("a theme").theme
}

/// The built-in themes and one of a mod's: tall rows, red ink.
fn with_a_mods(row: u32) -> Msg {
    let mine = mod_theme(&format!("name = \"Mine\"\n[colors]\nink = \"#ff0000\"\n[sizes]\nrow = {row}"));
    let all: Vec<_> = crate::style::Theme::built_in().into_iter().chain([mine]).collect();
    Msg::Themes(all.into())
}

/// A settings page: a row-high box with a `builtinTheme` box of one under it.
fn themed_page() -> Ui {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 200}, "minSize": {"height": "$row"}, "background": "$ink"}],
        ["style", 2, {"flexDirection": "column"}], ["create", 1, "Box", {"style": 2}], ["create", 2, "Box", {"style": 1}],
        ["create", 3, "Box", {"style": 2, "builtinTheme": true}],
        ["create", 4, "Box", {"style": 1}], ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 3, 4, 0],
        ["mount", 1, "settings", null]]));
    u
}

#[test]
fn a_themes_sizes_lay_out_again_as_the_list_changes_and_a_builtin_theme_box_keeps_the_built_ins() {
    let mut u = themed_page();
    let heights = |u: &Ui| [2, 4].map(|id| u.core.layout_of(1, id).expect("laid out")[3]);
    u.core.apply(with_a_mods(80));
    u.core.apply(Msg::Theme(0));
    u.tick(&menu_input(false, 0));
    assert_eq!(heights(&u), [52.0, 52.0]);
    u.core.apply(Msg::Theme(3));
    let themed = u.tick(&menu_input(false, 0)).expect("drawn again");
    assert_eq!(heights(&u), [80.0, 52.0], "the mod's rows; the built-in theme's in its box");
    let dark = crate::style::Theme::modern_dark();
    let ink = |t: &crate::style::Theme| t.color(crate::style::Color::Token(crate::style::ColorToken::Ink));
    let filled = |f: &Frame, c: [f32; 4]| f.list.quads.iter().filter(|q| q.color == c).count();
    assert_eq!(filled(&themed, ink(&dark)), 1, "the built-in box's fill is Modern dark's");
    assert_eq!(filled(&themed, [1.0, 0.0, 0.0, 1.0]), 1, "the other's the mod's");
    // (the file saved: the same place in the list, other values)
    u.core.apply(with_a_mods(40));
    u.tick(&menu_input(false, 0)).expect("drawn again");
    assert_eq!(heights(&u), [40.0, 52.0]);
    // (the mod gone from the list: Modern dark)
    u.core.apply(Msg::Themes(crate::style::Theme::built_in().into()));
    u.tick(&menu_input(false, 0));
    assert_eq!(heights(&u), [52.0, 52.0]);
}

#[test]
fn f10_or_the_compact_button_five_times_asks_for_modern_dark_back_from_a_mods_theme() {
    let mut u = themed_page();
    u.core.apply(with_a_mods(80));
    u.core.apply(Msg::Theme(3));
    u.tick(&menu_input(false, 0));
    u.tick(&Input { keys: vec![0x79], ..menu_input(false, 0) });
    assert_eq!(u.core.output().theme_resets, 1, "F10");
    for n in 1..=5 {
        u.tick(&menu_input(false, navb::COMPACT));
        assert_eq!(u.core.output().theme_resets, if n < 5 { 1 } else { 2 }, "press {n}");
    }
    assert_eq!(u.core.output().compacts, 4, "the fifth is no compact: the menu ends as it began");
    // (presses further apart than three seconds do not count together)
    for _ in 0..8 {
        u.tick(&menu_input(false, navb::COMPACT));
        for _ in 0..60 {
            u.tick(&Input { dt: 0.025, ..menu_input(false, 0) });
        }
    }
    assert_eq!(u.core.output().theme_resets, 2);
    // (a built-in theme: nothing to get back from)
    u.core.apply(Msg::Theme(1));
    u.tick(&Input { keys: vec![0x79], ..menu_input(false, 0) });
    for _ in 0..5 {
        u.tick(&menu_input(false, navb::COMPACT));
    }
    assert_eq!(u.core.output().theme_resets, 2);
}

/// The Insert menu's Mods tab: a hosted page's Scroll around a Slot, another mod's list filling it, drawn as kit Pages
/// draws one. The focus walked down it is scrolled into view.
#[test]
fn a_slots_filler_inside_a_scroll_scrolls_to_the_focus() {
    let mut u = Ui::new();
    let fill = json!({"flexGrow": 1, "flexDirection": "column", "size": {"width": "100%"}, "minSize": {"height": 0}});
    let page = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
    u.commit(json!([["style", 1, fill], ["style", 2, page], ["create", 1, "Box", {"style": 2}],
        ["create", 2, "Scroll", {"style": 1}],
        ["create", 3, "Slot", {"name": "body"}], ["insert", 2, 3, 0], ["insert", 1, 2, 0],
        ["mount", 1, "settings", null]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let mut b = vec![
        json!(["style", 1, {"flexDirection": "column", "size": {"width": "100%"}}]),
        json!(["style", 2, {"flexGrow": 1, "flexDirection": "column", "size": {"width": "100%"}, "minSize": {"height": 0}}]),
        json!(["style", 3, {"size": {"height": 50}, "flexShrink": 0}]),
        json!(["create", 1, "Box", {"style": 1}]),
        json!(["create", 2, "Box", {"style": 2}]),
        json!(["create", 3, "Box", {"style": 1}]),
        json!(["insert", 1, 2, 0]),
        json!(["insert", 2, 3, 0]),
    ];
    for i in 0..40 {
        b.push(json!(["create", 10 + i, "Pressable", {"onPress": true, "style": 3}]));
        b.push(json!(["insert", 3, 10 + i, 0]));
    }
    b.push(json!(["mount", 1, "slot", {"hash": hash}]));
    let mut other = Shadow::default();
    let changes = other.commit(&Value::Array(b), ALL, &|_| Ok(())).unwrap();
    u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("other"), name: Arc::from("Other"), changes });
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: None,
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu =
        |nav| Input { flags: flag::MENU_OPEN | flag::HOSTED, nav, dt: 0.5, host: host.clone(), ..Input::default() };
    for _ in 0..4 {
        u.tick(&menu(0));
    }
    for _ in 0..30 {
        u.tick(&menu(navb::DOWN));
        u.tick(&menu(0));
    }
    for _ in 0..4 {
        u.tick(&menu(0));
    }
    let focus = u.core.focused().1.expect("a focused row");
    assert_eq!(focus.0, 2, "in the filler");
    let r = u.core.layout_of(focus.0, focus.1).expect("laid out");
    assert!(
        r[1] >= 100.0 && r[1] + r[3] <= 700.5,
        "the focused row {r:?} is in view; scrolled {:?}",
        u.core.scroll_of((1, 2))
    );
}

/// A mod's own page in the Insert menu's Mods tab, as the game nests it: the menu's hosted page (mod 1), its Scroll
/// round a Slot; the Mods tab (mod 2) in that, its Back (10), its switch (11), a `ModPage` and About's title (13); the
/// mod's page (mod 3) in the `ModPage`, two slots deep. `page` is the page's nodes under its root (1), a column.
struct ModPage {
    u: Ui,
    tab: Shadow,
    page: Shadow,
    /// The Section round the page gives its rows a height, as the kit's does but round a `ModPage` (a mod's own may):
    /// its script hears theirs after a frame, and the box eases there.
    late: bool,
    /// The last style made for the Section's box (a style never changes).
    style: u32,
    /// What the scripts heard, the Section's own left out.
    heard: Vec<Event>,
}

impl ModPage {
    const TAB_BACK: Key = (2, 10);
    const SWITCH: Key = (2, 11);
    const ABOUT: Key = (2, 13);

    fn new(page: Vec<Value>) -> Self {
        let fill =
            json!({"flexGrow": 1, "flexDirection": "column", "size": {"width": "100%"}, "minSize": {"height": 0}});
        let whole = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
        let menu = json!([["style", 1, fill], ["style", 2, whole], ["create", 1, "Box", {"style": 2}],
            ["create", 2, "Scroll", {"style": 1}], ["create", 3, "Slot", {"name": "body"}], ["insert", 2, 3, 0],
            ["insert", 1, 2, 0], ["mount", 1, "settings", null]]);
        Self::in_menu(menu, page)
    }

    /// The same in a menu's page of its own, `menu`, whose Slot "body" the Mods tab fills.
    fn in_menu(menu: Value, page: Vec<Value>) -> Self {
        let mut u = Ui::new();
        let column = json!({"flexDirection": "column", "size": {"width": "100%"}});
        let row = json!({"size": {"height": 50}, "flexShrink": 0});
        u.commit(menu);
        let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
        let press = |key: &str| json!({"onPress": true, "style": 2, "focusKey": key});
        let tab = json!([["style", 1, column], ["style", 2, row], ["create", 1, "Box", {"style": 1}],
            ["create", 10, "Pressable", press("@back")], ["create", 11, "Pressable", press("@switch")],
            ["create", 12, "Slot", {"of": "me/page"}], ["create", 13, "Pressable", press("@section:About")],
            ["style", 20, Self::cut(None)], ["style", 21, {"flexDirection": "column", "flexShrink": 0}],
            ["create", 20, "Box", {"style": 20}], ["create", 21, "Box", {"style": 21, "onLayout": true}],
            ["insert", 20, 21, 0], ["insert", 21, 12, 0],
            ["insert", 1, 10, 0], ["insert", 1, 11, 0], ["insert", 1, 20, 0], ["insert", 1, 13, 0],
            ["mount", 1, "slot", {"hash": hash}]]);
        let mut tabs = Shadow::default();
        Self::mount(&mut u, &mut tabs, 2, "system/mods-tab", tab);
        let mut b =
            vec![json!(["style", 1, column]), json!(["style", 2, row]), json!(["create", 1, "Box", {"style": 1}])];
        b.extend(page);
        b.push(json!(["mount", 1, "settings", null]));
        let mut shadow = Shadow::default();
        Self::mount(&mut u, &mut shadow, 3, "me/page", Value::Array(b));
        let mut me = Self { u, tab: tabs, page: shadow, late: false, style: 100, heard: Vec::new() };
        for _ in 0..4 {
            me.press(0);
        }
        me
    }

    /// The style of the Section's box, `tall` its height.
    fn cut(tall: Option<f32>) -> Value {
        let mut style = json!({"flexDirection": "column", "overflow": "clip", "flexShrink": 0});
        if let Some(h) = tall {
            style["size"] = json!({"height": h});
        }
        style
    }

    /// The Section's box as `style`, with the next frame.
    fn section(&mut self, style: &Value) {
        self.style += 1;
        let ops = json!([["style", self.style, style], ["set", 20, {"style": self.style}]]);
        Self::mount(&mut self.u, &mut self.tab, 2, "system/mods-tab", ops);
    }

    /// The Section's box made `tall`, and the frame that shows it.
    fn tall(&mut self, tall: f32) {
        self.section(&Self::cut(Some(tall)));
        self.input(0, vec![], 0.016);
    }

    /// What the scripts heard since the last call.
    fn events(&mut self) -> Vec<Event> {
        self.script();
        std::mem::take(&mut self.heard)
    }

    /// The scripts hear the frame's events; the Section's gives its box its rows' height.
    fn script(&mut self) {
        let (own, heard): (Vec<Event>, Vec<Event>) = self
            .u
            .core
            .take_events()
            .into_iter()
            .partition(|e| e.kind == Ev::Layout && (e.mod_serial, e.node) == (2, 21));
        self.heard.extend(heard);
        if self.late
            && let Some(Payload::Size(_, h)) = own.last().map(|e| e.payload.clone())
        {
            let mut style = Self::cut(Some(h));
            style["transition"] = json!({"size": {"duration": 0.18, "easing": "ease-out"}});
            self.section(&style);
        }
    }

    /// Forty presents, 0.64 s.
    fn frames(&mut self) {
        for _ in 0..40 {
            self.input(0, vec![], 0.016);
        }
    }

    /// Back pressed on a sub-page opened from row 125 ([`Self::far_down`]), the Section still as tall as the sub-page: where
    /// the page was, which it cannot be yet.
    fn waiting() -> (Self, f32) {
        Self::waiting_in("Scroll")
    }

    /// The same, the page a `kind`: a Box has no Scroll of its own, as the Mods tab's pages.
    fn waiting_in(kind: &str) -> (Self, f32) {
        let mut first = Self::named(90, Some("first"), 100..130);
        first[0][2] = json!(kind);
        first.push(json!(["style", 4, {"display": "none"}]));
        let (mut m, at) = Self::far_down(first, 60.0);
        m.leave_for(kind);
        m.tall(250.0);
        m.back_to();
        assert_eq!((m.focus(), m.menu()), (Some((3, 125)), 0.0), "as far as it goes");
        (m, at)
    }

    /// The page left for a sub-page of five rows.
    fn leave(&mut self) {
        self.leave_for("Scroll");
    }

    /// The same, the sub-page a `kind`.
    fn leave_for(&mut self, kind: &str) {
        self.style += 5;
        let id = self.style * 10;
        let mut open = vec![json!(["set", 90, {"style": [1, 4]}])];
        let mut sub = Self::named(9, Some("sub"), id..id + 5);
        sub[0][2] = json!(kind);
        open.extend(sub);
        self.turn(open);
        self.still();
    }

    fn back_to(&mut self) {
        self.turn(vec![json!(["remove", 9]), json!(["set", 90, {"style": 1}])]);
    }

    fn mount(u: &mut Ui, shadow: &mut Shadow, mod_serial: u32, id: &str, b: Value) {
        let changes = shadow.commit(&b, ALL, &|_| Ok(())).expect("a batch the main thread keeps");
        u.core.apply(Msg::Batch { mod_serial, id: Arc::from(id), name: Arc::from(id), changes });
    }

    /// `ops` to the menu in one batch, and the one frame that shows them.
    fn turn_menu(&mut self, ops: Value) {
        self.u.commit(ops);
        self.input(0, vec![], 0.016);
    }

    /// The page's rows `ids`, one under another in `parent`, 50 high.
    fn rows(parent: u32, ids: impl IntoIterator<Item = u32>) -> Vec<Value> {
        ids.into_iter()
            .flat_map(|id| {
                [json!(["create", id, "Pressable", {"onPress": true, "style": 2}]), json!(["insert", parent, id, 0])]
            })
            .collect()
    }

    /// A row `id` of `parent`, 60 high: its label (`id` + 1), and beside it a control 100 wide (`id` + 2), with a
    /// background while it has the focus.
    fn labelled(parent: u32, id: u32) -> Vec<Value> {
        let row = json!({"flexDirection": "row", "size": {"width": "100%", "height": 60}, "flexShrink": 0});
        vec![
            json!(["style", id, row]),
            json!(["style", id + 2, {"size": {"width": 100, "height": 40}, "focus": {"background": "#445566"}}]),
            json!(["create", id, "Box", {"style": id}]),
            json!(["create", id + 1, "Text", null]),
            json!(["text", id + 1, "Name"]),
            json!(["create", id + 2, "Pressable", {"onPress": true, "style": id + 2}]),
            json!(["insert", id, id + 1, 0]),
            json!(["insert", id, id + 2, 0]),
            json!(["insert", parent, id, 0]),
        ]
    }

    /// Whether [`Self::labelled`]'s control `k` is drawn in the look its style gives it with the focus.
    fn has_focus_style(u: &Ui, k: Key) -> bool {
        u.core.look_of(k.0, k.1).expect("laid out")["background"][3].as_f64() > Some(0.5)
    }

    /// The menu's page as hosted, 800 by 600.
    fn host() -> Host {
        let rect = [100.0, 100.0, 900.0, 700.0];
        Host { rect, mod_id: "test".into(), surface: 1, density: 1.0, ..Host::default() }
    }

    fn input(&mut self, nav: u32, keys: Vec<u16>, dt: f32) -> Option<Frame> {
        let flags = flag::MENU_OPEN | flag::HOSTED;
        let f = self.u.tick(&Input { flags, nav, keys, dt, host: Some(Self::host()), ..Input::default() });
        self.script();
        f
    }

    /// `nav` pressed, and a frame of the menu after it.
    fn press(&mut self, nav: u32) {
        self.input(nav, vec![], 0.016);
        self.input(0, vec![], 0.016);
    }

    /// The controls the focus goes to, `nav` pressed `n` times a few frames apart, as the held D-pad repeats.
    fn walk(&mut self, nav: u32, n: usize) -> Vec<Key> {
        (0..n)
            .filter_map(|_| {
                self.press(nav);
                self.focus()
            })
            .collect()
    }

    fn focus(&self) -> Option<Key> {
        self.u.core.focused().1
    }

    /// The id of the control the focus goes to, `nav` pressed once, what scrolls at rest after it.
    fn settled(&mut self, nav: u32) -> u32 {
        self.press(nav);
        self.still();
        self.focus().expect("a focus").1
    }

    /// What scrolls comes to rest.
    fn still(&mut self) {
        for _ in 0..4 {
            self.input(0, vec![], 0.5);
        }
    }

    /// The control with the focus once Page Down or Page Up (`key`) is pressed and what scrolls is still, on screen.
    fn paged(&mut self, key: u16) -> Option<Key> {
        self.input(0, vec![key], 0.016);
        self.still();
        let to = self.focus()?;
        let hits = self.u.core.hits_of((1, 1));
        let h = hits.iter().find(|h| (h.serial, h.id) == to)?;
        assert!(h.visible[3] - h.visible[1] > 25.0, "{to:?} is in view: {:?} of {:?}", h.visible, h.rect);
        Some(to)
    }

    /// Whether all of control `k` is on screen.
    fn whole(&self, k: Key) -> bool {
        self.hidden(k) < 0.5
    }

    /// How much of control `k` is not on screen, of its height.
    fn hidden(&self, k: Key) -> f32 {
        let hits = self.u.core.hits_of((1, 1));
        let h = hits.iter().find(|h| (h.serial, h.id) == k).expect("a control of the page");
        (h.rect[3] - h.rect[1]) - (h.visible[3] - h.visible[1]).max(0.0)
    }

    /// What of [`LIST`]'s content is on screen: from and to, from its start.
    fn list_shown(&self) -> [f32; 2] {
        let hits = self.u.core.hits_of((1, 1));
        let h = hits.iter().find(|h| (h.serial, h.id) == LIST).expect("the list");
        let top = self.u.core.hit(LIST).expect("the list").visible[1] - self.u.core.scroll_now(LIST);
        [h.visible[1] - top, h.visible[3] - top]
    }

    /// [`list_past_the_menus_view`] as the wheel left it: the menu's page at `menu`, the list at `inner` (as far as each
    /// goes), and the focus on `at`.
    fn scrolled(&mut self, menu: f32, inner: f32, at: Key) {
        self.u.core.set_focus_still(at);
        for (k, to) in [(MENU, menu), (LIST, inner)] {
            let to = to.min(self.u.core.scroll_most(k));
            self.u.core.ease_scroll(k, to);
        }
        self.still();
    }

    /// A frame with the pointer at `p`, `pressed` and `released` there.
    fn point(&mut self, p: [f32; 2], pressed: u32, released: u32) {
        self.pointer(p, pressed, released, pressed);
    }

    /// A frame with the pointer at `p`, the left button still down.
    fn held(&mut self, p: [f32; 2]) {
        self.pointer(p, 0, 0, button::LEFT);
    }

    fn pointer(&mut self, pointer: [f32; 2], pressed: u32, released: u32, buttons: u32) {
        let flags = flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN;
        let host = Some(Self::host());
        self.u.tick(&Input { flags, pointer, pressed, released, buttons, dt: 0.016, host, ..Input::default() });
    }

    /// The controls a click at `p` presses.
    fn click(&mut self, p: [f32; 2]) -> Vec<Key> {
        self.events();
        self.point(p, 0, 0);
        self.point(p, button::LEFT, 0);
        self.point(p, 0, button::LEFT);
        let events = self.events();
        events.iter().filter(|e| e.kind == Ev::Press).map(|e| (e.mod_serial, e.node)).collect()
    }

    /// `ops` to the mod's page in one batch, and the one frame that shows them.
    fn turn(&mut self, ops: Vec<Value>) {
        Self::mount(&mut self.u, &mut self.page, 3, "me/page", Value::Array(ops));
        self.input(0, vec![], 0.016);
    }

    /// `ops` to the Mods tab itself in one batch, and the one frame that shows them.
    fn turn_tab(&mut self, ops: Value) -> Option<Frame> {
        Self::mount(&mut self.u, &mut self.tab, 2, "system/mods-tab", ops);
        self.input(0, vec![], 0.016)
    }

    /// A page of the mod's own: Scroll `id` by the name `page`, as tall as its rows `ids`, each with its id in the hundred
    /// as its focus key.
    fn named(id: u32, page: Option<&str>, ids: std::ops::Range<u32>) -> Vec<Value> {
        let props = page.map_or(json!({"style": 1}), |p| json!({"style": 1, "page": p}));
        let mut ops = vec![json!(["create", id, "Scroll", props]), json!(["insert", 1, id, 0])];
        for r in ids {
            let key = format!("r{}", r % 100);
            ops.push(json!(["create", r, "Pressable", {"onPress": true, "style": 2, "focusKey": key}]));
            ops.push(json!(["insert", id, r, 0]));
        }
        ops
    }

    /// The menu's page scrolled `by` from where the controller left it with the focus on row 125 of thirty.
    fn far_down(first: Vec<Value>, by: f32) -> (Self, f32) {
        let mut m = Self::new(first);
        m.u.core.set_focus(Some((3, 124)));
        assert_eq!(m.settled(navb::DOWN), 125);
        let to = m.menu() + by;
        m.u.core.ease_scroll(MENU, to);
        m.still();
        let at = m.menu();
        let own = m.u.core.scroll_extent((3, 90)).map_or(0.0, |_| m.u.core.scroll_most((3, 90)));
        assert!((at - to).abs() < 0.01 && m.whole((3, 125)) && own < 0.5, "{at} of {to}");
        (m, at)
    }

    /// Where the menu's page is scrolled.
    fn menu(&self) -> f32 {
        self.u.core.scroll_of(MENU).0
    }

    /// The Mods tab shows its list, rows 30 and 31, in place of the mod's page.
    fn list(&mut self) -> Option<Frame> {
        let mut ops = vec![
            json!(["style", 6 + self.style, {"display": "none"}]),
            json!(["remove", if self.style > 100 { self.style } else { 12 }]),
            json!(["set", 1, {"style": 1, "page": "the list"}]),
        ];
        ops.extend([10, 11, 13].map(|id| json!(["set", id, {"style": 6 + self.style}])));
        for (id, key) in [(30, "another"), (31, "a mod")] {
            ops.push(json!(["create", id, "Pressable", {"onPress": true, "style": 2, "focusKey": key}]));
            ops.push(json!(["insert", 1, id, 0]));
        }
        self.style += 10;
        self.turn_tab(Value::Array(ops))
    }

    /// The mod's page opened from [`Self::list`], in a slot made anew.
    fn open(&mut self) {
        let mut ops =
            vec![json!(["remove", 30]), json!(["remove", 31]), json!(["set", 1, {"style": 1, "page": "a mod"}])];
        ops.extend([10, 11, 13].map(|id| json!(["set", id, {"style": 2}])));
        ops.push(json!(["create", self.style, "Slot", {"of": "me/page"}]));
        ops.push(json!(["insert", 21, self.style, 0]));
        self.turn_tab(Value::Array(ops));
    }

    /// The control Back presses, if any.
    fn back(&mut self) -> Option<Key> {
        self.events();
        self.press(navb::BACK);
        self.events().iter().find(|e| e.kind == Ev::Press).map(|e| (e.mod_serial, e.node))
    }
}

/// #4481: Down and Up walk every row of a mod's own page in the Mods tab, as they do the tab's own, however fast they
/// repeat and whatever is between two rows: none is passed over for being scrolled out of the menu's view.
#[test]
fn a_mods_page_in_the_mods_tab_is_walked_row_by_row() {
    // (twenty rows, a tall text's box with nothing to press, ten more: 1500 and 900 px in a view of 600)
    let mut page = ModPage::rows(1, 100..120);
    page.extend([
        json!(["style", 3, {"size": {"height": 900}, "flexShrink": 0}]),
        json!(["create", 50, "Box", {"style": 3}]),
        json!(["insert", 1, 50, 0]),
    ]);
    page.extend(ModPage::rows(1, 120..130));
    let mut m = ModPage::new(page);
    m.u.core.set_focus(Some(ModPage::SWITCH));
    let mut want: Vec<Key> = (100..130).map(|id| (3, id)).chain([ModPage::ABOUT]).collect();
    assert_eq!(m.walk(navb::DOWN, want.len()), want, "Down: each of the page's rows, then About");
    want.pop();
    want.reverse();
    want.push(ModPage::SWITCH);
    assert_eq!(m.walk(navb::UP, want.len()), want, "Up: the same rows back");
}

/// #4481: the row with the focus is lit on a mod's own page in the Mods tab as on the tab itself, in the keys' and the
/// pad's mode: a control alone, and the row of one beside its label. Once the pointer moves, the focus lights neither.
#[test]
fn the_row_with_the_focus_is_lit_on_a_mods_page() {
    let mut page = ModPage::rows(1, [100]);
    page.extend(ModPage::labelled(1, 50));
    let mut m = ModPage::new(page);
    let focus = m.u.core.color("$focus").expect("the theme's focus colour");
    let rect = |m: &ModPage, k: Key| m.u.core.hit(k).expect("a control on screen").rect;
    m.u.core.set_focus(Some(ModPage::TAB_BACK));
    m.press(0);
    for k in [ModPage::SWITCH, (3, 100)] {
        let f = m.input(navb::DOWN, vec![], 0.016).expect("a frame");
        assert_eq!(m.focus(), Some(k));
        assert!(edged(&f, focus, rect(&m, k)), "{k:?} is lit");
    }
    let f = m.input(navb::DOWN, vec![], 0.016).expect("a frame");
    let control = rect(&m, (3, 52));
    assert_eq!((m.focus(), m.u.core.lit_row()), (Some((3, 52)), Some((3, 50))), "a control beside its label");
    let row = m.u.core.layout_of(3, 50).expect("the row laid out");
    let row = [row[0], row[1], row[0] + row[2], row[1] + row[3]];
    assert!(edged(&f, focus, row) && !edged(&f, focus, control), "its whole row is lit");
    // (at its label: under the pointer a control is lit for the pointer)
    let at = [row[0] + 5.0, (row[1] + row[3]) * 0.5];
    let flags = flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN;
    let moved = Input { flags, pointer: at, host: Some(ModPage::host()), ..Input::default() };
    let f = m.u.tick(&moved).expect("a frame");
    assert!(m.u.core.pointer_mode() && !edged(&f, focus, row) && !edged(&f, focus, control), "the pointer: neither");
}

/// #4481: Up and Down leave the menu's view for what is over or under it (the tab bar, a button) once no row of a mod's
/// page is out of view that way: a row past a text taller than the way to the bar is not passed over for the bar.
#[test]
fn up_and_down_leave_a_mods_page_at_its_ends_alone() {
    let mut page = ModPage::rows(1, 100..104);
    for (text, rows) in [(50, 104..120), (51, 120..124)] {
        page.extend([
            json!(["style", text, {"size": {"height": 900}, "flexShrink": 0}]),
            json!(["create", text, "Box", {"style": text}]),
            json!(["insert", 1, text, 0]),
        ]);
        page.extend(ModPage::rows(1, rows));
    }
    let mut m = ModPage::new(page);
    // (a button over the menu's Scroll and one under it)
    let (over, under) = ((1, 4), (1, 5));
    m.u.commit(json!([["style", 3, {"size": {"height": 40}, "flexShrink": 0}],
        ["create", over.1, "Pressable", {"onPress": true, "style": 3}], ["insert", 1, over.1, 2],
        ["create", under.1, "Pressable", {"onPress": true, "style": 3}], ["insert", 1, under.1, 0]]));
    m.press(0);
    m.u.core.set_focus(Some(ModPage::SWITCH));
    let mut want: Vec<Key> = (100..124).map(|id| (3, id)).chain([ModPage::ABOUT]).collect();
    assert_eq!(m.walk(navb::DOWN, want.len()), want, "Down: each row, then About");
    m.still();
    assert_eq!(m.walk(navb::DOWN, 1), [under], "Down: from the last control to the button under the page");
    assert_eq!(m.walk(navb::UP, 1), [ModPage::ABOUT]);
    want.pop();
    want.reverse();
    want.extend([ModPage::SWITCH, ModPage::TAB_BACK]);
    assert_eq!(m.walk(navb::UP, want.len()), want, "Up: the same rows back, to the first control");
    m.still();
    assert_eq!(m.walk(navb::UP, 1), [over], "Up: from the first control to the button over the page");
}

/// A page that scrolls, a button over it (4) and one under it (5). In it a row (20), a text, a list that scrolls (a row
/// 10, a text of 900, a row 11), a text of 600 and a row (21).
fn list_in_a_page() -> ModPage {
    let mut u = Ui::new();
    let tall = |h: u32| json!({"size": {"height": h}, "flexShrink": 0});
    let mut b = vec![
        json!(["style", 1, {"flexGrow": 1, "flexDirection": "column", "minSize": {"height": 0}}]),
        json!(["style", 2, {"flexDirection": "column", "size": {"width": "100%", "height": "100%"}}]),
    ];
    b.extend([40, 150, 200, 600, 900].map(|h| json!(["style", h, tall(h)])));
    b.push(json!(["create", 1, "Box", {"style": 2}]));
    for (parent, id, kind, style) in [
        (1, 4, "Pressable", 40),
        (1, 2, "Scroll", 1),
        (1, 5, "Pressable", 40),
        (2, 20, "Pressable", 40),
        (2, 30, "Box", 200),
        (2, 6, "Scroll", 150),
        (2, 32, "Box", 600),
        (2, 21, "Pressable", 40),
        (6, 10, "Pressable", 40),
        (6, 31, "Box", 900),
        (6, 11, "Pressable", 40),
    ] {
        let press =
            if kind == "Pressable" { json!({"onPress": true, "style": style}) } else { json!({"style": style}) };
        b.extend([json!(["create", id, kind, press]), json!(["insert", parent, id, 0])]);
    }
    b.push(json!(["mount", 1, "settings", null]));
    u.commit(Value::Array(b));
    let mut m =
        ModPage { u, tab: Shadow::default(), page: Shadow::default(), late: false, style: 100, heard: Vec::new() };
    m.press(0);
    m
}

/// #4481: a list that scrolls in a page that scrolls is left for the page once none of its rows is out of view that way,
/// and the page for the button over or under it once none of its own is, whatever texts are between them.
#[test]
fn up_and_down_leave_a_list_for_its_page_and_the_page_for_the_button() {
    let mut m = list_in_a_page();
    m.u.core.set_focus(Some((1, 4)));
    assert_eq!([(); 5].map(|()| m.settled(navb::DOWN)), [20, 10, 11, 21, 5], "Down");
    let up = [(); 5].map(|()| {
        let to = m.settled(navb::UP);
        assert!(m.whole((1, to)), "{to} is on screen");
        to
    });
    assert_eq!(up, [21, 11, 10, 20, 4], "Up");
}

/// #4481: with the focus itself scrolled out of view (the wheel), Up and Down go to the page's next row all the same.
#[test]
fn up_and_down_from_a_control_out_of_view_stay_in_its_page() {
    let mut m = list_in_a_page();
    m.u.core.set_focus(Some((1, 11)));
    m.still();
    m.u.core.widgets.scroll.insert((1, 2), [0.0, 100_000.0]);
    m.u.core.dirty_root_of((1, 2));
    m.still();
    let shown = |m: &ModPage, id: u32| m.u.core.hit((1, id)).is_some_and(|h| crate::draw::nonempty(h.visible));
    assert!(!shown(&m, 11) && shown(&m, 21), "the page at its end, the row with the focus out of view");
    assert_eq!(m.settled(navb::DOWN), 21, "the row under the text, not the button over the page");
}

/// A page that scrolls, `height` high, a button over it (4) and one under it (5), 20 px from it. In it, side by side, what
/// each of `sides` holds (id, kind, style): what comes after a Scroll in a side is in that Scroll.
fn two_sides(height: u32, sides: [&[(u32, &str, Value)]; 2]) -> ModPage {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["style", 1, {"size": {"height": height}, "flexShrink": 0, "margin": {"top": 20, "bottom": 20}}]),
        json!(["style", 2, {"flexDirection": "column", "size": {"width": "100%", "height": "100%"}}]),
        json!(["style", 3, {"size": {"width": 640, "height": 40}, "flexShrink": 0}]),
        json!(["style", 4, {"flexDirection": "row", "gap": 16, "flexShrink": 0}]),
        json!(["style", 5, {"flexDirection": "column", "size": {"width": 312}, "flexShrink": 0}]),
        json!(["create", 1, "Box", {"style": 2}]),
        json!(["create", 4, "Pressable", {"onPress": true, "style": 3}]),
        json!(["insert", 1, 4, 0]),
        json!(["create", 2, "Scroll", {"style": 1}]),
        json!(["insert", 1, 2, 0]),
        json!(["create", 5, "Pressable", {"onPress": true, "style": 3}]),
        json!(["insert", 1, 5, 0]),
        json!(["create", 3, "Box", {"style": 4}]),
        json!(["insert", 2, 3, 0]),
    ];
    for (side, held) in [(6, sides[0]), (7, sides[1])] {
        b.extend([json!(["create", side, "Box", {"style": 5}]), json!(["insert", 3, side, 0])]);
        let mut parent = side;
        for (id, kind, style) in held {
            b.push(json!(["style", id, style]));
            let press = if *kind == "Pressable" { json!({"onPress": true, "style": id}) } else { json!({"style": id}) };
            b.extend([json!(["create", id, kind, press]), json!(["insert", parent, id, 0])]);
            if *kind == "Scroll" {
                parent = *id;
            }
        }
    }
    b.push(json!(["mount", 1, "settings", null]));
    u.commit(Value::Array(b));
    let mut m =
        ModPage { u, tab: Shadow::default(), page: Shadow::default(), late: false, style: 100, heard: Vec::new() };
    m.press(0);
    m
}

/// #4481: Down reaches a row far down a list beside the focus that is as tall as its rows, so that the page alone has it
/// out of view.
#[test]
fn down_reaches_a_row_far_down_a_tall_list_beside_the_focus() {
    let (row, text) =
        (json!({"size": {"height": 40}, "flexShrink": 0}), json!({"size": {"height": 900}, "flexShrink": 0}));
    let list = json!({"flexDirection": "column", "size": {"height": 940}, "flexShrink": 0});
    let mut m = two_sides(
        240,
        [&[(20, "Pressable", row.clone())], &[(30, "Scroll", list), (31, "Box", text), (32, "Pressable", row)]],
    );
    m.u.core.set_focus(Some((1, 20)));
    assert_eq!([(); 2].map(|()| m.settled(navb::DOWN)), [32, 5]);
}

/// #4481: Down reaches the next row of a list under the focus though the list shows only the text between its rows, all of
/// them out of its view.
#[test]
fn down_reaches_a_row_of_a_list_that_shows_only_its_text() {
    let tall = |height: u32| json!({"size": {"height": height}, "flexShrink": 0});
    let list = json!({"flexDirection": "column", "size": {"height": 100}, "flexShrink": 0});
    let right = [
        (30, "Box", tall(300)),
        (31, "Scroll", list),
        (32, "Pressable", tall(40)),
        (33, "Box", tall(900)),
        (34, "Pressable", tall(40)),
    ];
    let mut m = two_sides(240, [&[(20, "Pressable", tall(40))], &right]);
    m.u.core.widgets.scroll.insert((1, 31), [0.0, 450.0]);
    m.u.core.dirty_root_of((1, 31));
    m.u.core.set_focus(Some((1, 20)));
    m.still();
    let rect = |id: u32| m.u.core.hit((1, id)).expect("painted").rect;
    let list = rect(31);
    assert!(rect(20)[3] < list[1] && rect(32)[3] < list[1] && rect(34)[1] > list[3]);
    assert_eq!([(); 2].map(|()| m.settled(navb::DOWN)), [34, 5]);
}

/// #4481: Down reaches the next row of a list right under the focus, no gap between them, that shows only the text between
/// its rows, whatever the window's height: the two edges are one line, but for how they round.
#[test]
fn down_reaches_a_row_of_a_list_flush_with_the_focus_at_any_scale() {
    let tall = |height: u32| json!({"size": {"height": height}, "flexShrink": 0});
    let list = json!({"flexDirection": "column", "size": {"height": 100}, "flexShrink": 0});
    let side = [
        (20, "Pressable", tall(40)),
        (31, "Scroll", list),
        (32, "Pressable", tall(40)),
        (33, "Box", tall(900)),
        (34, "Pressable", tall(40)),
    ];
    let mut to = Vec::new();
    for height in (600..1500).step_by(7) {
        let mut m = two_sides(240, [&side, &[]]);
        let frames = |m: &mut ModPage, nav: u32| {
            for (nav, dt) in [(nav, 0.016), (0, 0.5), (0, 0.5), (0, 0.5), (0, 0.5)] {
                let flags = flag::MENU_OPEN | flag::HOSTED;
                let input = Input { flags, nav, dt, host: Some(ModPage::host()), ..Input::default() };
                m.u.core.tick(&input, height * 16 / 9, height);
            }
        };
        frames(&mut m, 0);
        m.u.core.widgets.scroll.insert((1, 31), [0.0, 450.0]);
        m.u.core.dirty_root_of((1, 31));
        m.u.core.set_focus(Some((1, 20)));
        frames(&mut m, 0);
        let rect = |id: u32| m.u.core.hit((1, id)).expect("painted").rect;
        assert!((rect(31)[1] - rect(20)[3]).abs() < 0.5 && rect(34)[1] > rect(31)[3], "{height}: flush");
        frames(&mut m, navb::DOWN);
        to.push((height, m.focus()));
    }
    to.retain(|(_, k)| *k != Some((1, 34)));
    assert!(to.is_empty(), "not the list's row at these heights: {to:?}");
}

/// #4481: Page Down and Page Up stop at the sections of a mod's own page, in the order they are on screen, though its
/// controls are listed after all of the Mods tab's: with the page's rows in the menu's Scroll, and in one of its own.
#[test]
fn page_down_and_page_up_stop_at_a_mods_pages_sections() {
    for own_scroll in [false, true] {
        let parent = if own_scroll { 60 } else { 1 };
        let mut page = Vec::new();
        if own_scroll {
            page.extend([json!(["create", 60, "Scroll", {"style": 1}]), json!(["insert", 1, 60, 0])]);
        }
        for (title, rows) in [(200, 100..115), (201, 115..130)] {
            page.push(json!(["create", title, "Pressable",
                {"onPress": true, "style": 2, "focusKey": format!("@section:{title}")}]));
            page.push(json!(["insert", parent, title, 0]));
            page.extend(ModPage::rows(parent, rows));
        }
        let mut m = ModPage::new(page);
        m.u.core.set_focus(Some(ModPage::SWITCH));
        let mut paged = |key: u16, n: usize| -> Vec<Key> { (0..n).filter_map(|_| m.paged(key)).collect() };
        assert_eq!(paged(vk::NEXT, 4), [(3, 200), (3, 201), ModPage::ABOUT, ModPage::ABOUT], "down; {own_scroll}");
        assert_eq!(paged(vk::PRIOR, 3), [(3, 201), (3, 200), ModPage::SWITCH], "up; {own_scroll}");
    }
}

/// Page Down in a list of a mod's page that scrolls in a height of its own pages that list; from outside it, it stops at
/// none of the rows the list has out of its view.
#[test]
fn page_down_pages_a_mods_own_short_list_and_stops_at_no_row_it_hides() {
    // (`body`: the list in a Scroll as tall as what it holds, the kit's PageBody)
    let list = |titled: bool, body: bool| {
        let mut page = vec![
            json!(["create", 61, if body { "Scroll" } else { "Box" }, {"style": 1}]),
            json!(["insert", 1, 61, 0]),
            json!(["style", 4, {"flexDirection": "column", "size": {"width": "100%", "height": 240}, "flexShrink": 0}]),
            json!(["create", 60, "Scroll", {"style": 4}]),
            json!(["insert", 61, 60, 0]),
        ];
        page.extend(ModPage::rows(60, 100..115));
        if titled {
            page.push(json!(["create", 201, "Pressable", {"onPress": true, "style": 2, "focusKey": "@section:201"}]));
            page.push(json!(["insert", 60, 201, 0]));
        }
        page.extend(ModPage::rows(60, 115..130));
        page
    };
    for body in [false, true] {
        let mut m = ModPage::new(list(true, body));
        m.u.core.set_focus(Some((3, 100)));
        assert_eq!(m.paged(vk::NEXT), Some((3, 201)), "in the list: its next section");
        assert_eq!(m.paged(vk::NEXT), Some((3, 129)), "and its end");
        let mut m = ModPage::new(list(false, body));
        m.u.core.set_focus(Some((3, 100)));
        assert_eq!(m.paged(vk::NEXT), Some((3, 105)), "in the list: by its view");
        for titled in [true, false] {
            let mut m = ModPage::new(list(titled, body));
            m.u.core.set_focus(Some(ModPage::SWITCH));
            assert_eq!(m.paged(vk::NEXT), Some(ModPage::ABOUT), "from outside, past the section out of its view");
            assert_eq!(m.paged(vk::NEXT), Some(ModPage::ABOUT), "and to no row laid out below it but not shown");
        }
    }
}

/// A mod's page with a list of its own, `high` in the menu's view of 600 and from 500 on in its page: rows 100 to 107
/// over it, 120 to 139 in it (when `titled`, after section 119, and section 118 before row 130), 200 to 219 under it. `text`: one 900 high in the list,
/// before that row (140: at its end). `body`: the list with a border, in a Scroll as tall as what it holds (the kit's
/// PageBody).
fn list_past_the_menus_view(high: u32, titled: bool, text: Option<u32>, body: bool) -> ModPage {
    let mut page = ModPage::rows(1, 100..108);
    page.extend([
        json!(["style", 4, {"flexDirection": "column", "size": {"width": "100%", "height": high}, "flexShrink": 0,
            "border": i32::from(body)}]),
        json!(["style", 5, {"size": {"height": 900}, "flexShrink": 0}]),
        json!(["create", 62, if body { "Scroll" } else { "Box" }, {"style": 1}]),
        json!(["insert", 1, 62, 0]),
        json!(["create", 60, "Scroll", {"style": 4}]),
        json!(["insert", 62, 60, 0]),
    ]);
    let text = text.unwrap_or(0);
    for row in 120..=140 {
        if row == text {
            page.extend([json!(["create", 61, "Box", {"style": 5}]), json!(["insert", 60, 61, 0])]);
        }
        if let Some(id) = [(120, 119), (130, 118)].iter().find(|s| titled && s.0 == row).map(|s| s.1) {
            let key = format!("@section:{id}");
            page.push(json!(["create", id, "Pressable", {"onPress": true, "style": 2, "focusKey": key}]));
            page.push(json!(["insert", 60, id, 0]));
        }
        page.extend(ModPage::rows(60, row..(row + 1).min(140)));
    }
    page.extend(ModPage::rows(1, 200..220));
    ModPage::new(page)
}

const MENU: Key = (1, 2);
const LIST: Key = (3, 60);

/// A mod's own list partly out of the menu's view, shorter and taller than it: Page Down and Page Up bring what they stop
/// at into the menu's view too, not only into the list's, wherever the wheel left the two.
#[test]
fn the_pages_keys_bring_a_mods_list_past_the_menus_view_into_it() {
    for (high, titled) in [(300, true), (300, false), (850, true), (850, false)] {
        let first = if titled { 119 } else { 120 };
        #[allow(clippy::cast_precision_loss)]
        let foot = 500.0 + high as f32;
        // (the menu's page at its top, 100 of the list showing: to the list's end; its last 50 showing: to its start)
        for (menu, inner, from, key, end) in
            [(0.0, 0.0, first, vk::NEXT, 139), (foot - 50.0, f32::MAX, 139, vk::PRIOR, first)]
        {
            let mut m = list_past_the_menus_view(high, titled, None, false);
            m.scrolled(menu, inner, (3, from));
            assert!(m.whole((3, from)) && !m.whole((3, 130)), "{high}, {titled}, {key}");
            let mut at = (3, from);
            for _ in 0..5 {
                at = m.paged(key).expect("a focus");
                assert!(m.whole(at), "{at:?} is on screen; {high}, {titled}, {key}");
            }
            assert_eq!(at, (3, end), "{high}, {titled}, {key}");
        }
        // (20 of the list's end showing; none of it, the focus in it: the menu's page is paged; its first 100 showing, the
        //  list at its own end)
        for (past, inner) in [(-20.0, 0.0), (-20.0, 10.0), (200.0, 0.0), (200.0, 200.0), (-foot, f32::MAX)] {
            for key in [vk::NEXT, vk::PRIOR] {
                let mut m = list_past_the_menus_view(high, titled, None, false);
                m.scrolled(foot + past, inner, (3, first));
                let at = m.paged(key).expect("a focus");
                assert!(m.whole(at), "{at:?} is on screen; {high}, {titled}, {key}, from {past} and {inner}");
                // (Up to the section before 118, the one at the view's top, where the list has both on it)
                let both = titled && high == 850 && inner == 0.0;
                let up = if both { (3, first) } else { ModPage::SWITCH };
                let end = if key == vk::NEXT { ModPage::ABOUT } else { up };
                assert!(past < 0.0 || at == end, "{at:?}: the menu's; {high}, {titled}, {key}, {inner}");
            }
        }
    }
}

/// Page Down and Page Up in a mod's own list whose focus is not on screen go on from the section at the top of what shows
/// of the list, not of the list's box.
#[test]
fn the_pages_keys_go_on_from_the_section_that_shows_of_a_mods_list() {
    // (820 of the list's 850 over the menu's view: section 118, from 550 on, is the one there)
    for (key, to) in [(vk::NEXT, 139), (vk::PRIOR, 119)] {
        let mut m = list_past_the_menus_view(850, true, None, false);
        m.scrolled(500.0 + 820.0, 0.0, (3, 119));
        assert_eq!(m.paged(key), Some((3, to)));
    }
}

/// Page Down from the start of a mod's own list with no titles to its end, and Page Up back: every part of the list shows
/// on the way, a text longer than the view too, no key goes back, and the menu's page stays still once the list shows
/// whole. The list is shorter or taller than the menu's view, and starts partly out of it.
#[test]
fn the_pages_keys_show_all_of_a_mods_list_that_the_menus_view_cuts() {
    let texts = [None, Some(120), Some(130), Some(140)];
    for (high, text, down) in [300, 700, 1500]
        .into_iter()
        .flat_map(|h| texts.map(|t| (h, t)))
        .flat_map(|(h, t)| [(h, t, true), (h, t, false)])
    {
        for body in [false, true] {
            let case = format!("{high}, {text:?}, down {down}, {body}");
            let mut m = list_past_the_menus_view(high, false, text, body);
            let most = m.u.core.scroll_most(LIST);
            if most < 1.0 {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let last = 500.0 + high as f32 - 50.0;
            let (menu, inner, key) = if down { (0.0, 0.0, vk::NEXT) } else { (last, most, vk::PRIOR) };
            m.scrolled(menu, inner, (3, if down { 120 } else { 139 }));
            let (start, mut was) = (m.list_shown(), m.list_shown());
            assert!(was[1] - was[0] < 110.0, "{case}: cut, {was:?}");
            let mut whole_at = None;
            for n in 0.. {
                assert!(n < 30, "{case}: the end reached, not {was:?}");
                m.input(0, vec![key], 0.016);
                m.still();
                let now = m.list_shown();
                if now == was {
                    break;
                }
                let (on, left) =
                    if down { (now[1] - was[1], was[1] - now[0]) } else { (was[0] - now[0], now[1] - was[0]) };
                assert!(on > -0.5 && left > -0.5, "{case}: {was:?} to {now:?}");
                if high == 300 {
                    let menu = m.u.core.scroll_now(MENU);
                    assert!((*whole_at.get_or_insert(menu) - menu).abs() < 0.5, "{case}: the menu's page stays");
                }
                let to = m.focus().expect("a focus");
                let hidden = m.hidden(to);
                assert!(
                    text.is_some() || hidden < 0.5,
                    "{case}: {to:?} is on screen but for {hidden}, {was:?} to {now:?}"
                );
                was = now;
            }
            #[allow(clippy::cast_precision_loss)]
            let content = most + high as f32 - if body { 2.0 } else { 0.0 };
            let ends = if down { (start[0], was[1] - content) } else { (was[0], start[1] - content) };
            assert!(ends.0.abs() < 0.6 && ends.1.abs() < 0.6, "{case}: from {start:?} to {was:?} of {content}");
        }
    }
}

/// A text longer than a mod's own list, before or after its controls, is paged through in the list, the menu's page still:
/// the list shows whole.
#[test]
fn the_pages_keys_leave_the_menu_where_a_mods_list_shows_whole() {
    let starts = [(120, 1000.0, 124, vk::PRIOR), (140, 600.0, 134, vk::NEXT)];
    for ((text, inner, from, key), body) in starts.into_iter().flat_map(|s| [(s, false), (s, true)]) {
        let mut m = list_past_the_menus_view(300, false, Some(text), body);
        m.scrolled(300.0, inner, (3, from));
        for _ in 0..8 {
            m.input(0, vec![key], 0.016);
            m.still();
            let menu = m.u.core.scroll_now(MENU);
            assert!((menu - 300.0).abs() < 0.5, "{text}, {body}: {menu}");
        }
        let end = if key == vk::NEXT { m.u.core.scroll_most(LIST) } else { 0.0 };
        assert!((m.u.core.scroll_now(LIST) - end).abs() < 0.5, "{text}, {body}: the text's end");
    }
}

/// Down in a `List` of a mod's page that the menu's view cuts: the row it goes to is in the menu's view too.
#[test]
fn down_in_a_list_the_menus_view_cuts_brings_its_row_into_it() {
    let mut page = ModPage::rows(1, 100..108);
    page.extend([
        json!(["style", 4, {"size": {"width": "100%", "height": 300}, "flexShrink": 0}]),
        json!(["create", 60, "List", {"count": 30, "itemSize": 50, "style": 4, "onChange": true}]),
        json!(["insert", 1, 60, 0]),
    ]);
    page.extend(ModPage::rows(1, 200..220));
    let mut m = ModPage::new(page);
    m.scrolled(0.0, 0.0, LIST);
    for _ in 0..12 {
        m.events();
        m.press(navb::DOWN);
        m.still();
        let row = m.events().into_iter().find_map(|e| match e.payload {
            Payload::Number(n) if e.node == 60 && e.kind == Ev::Change => Some(n),
            _ => None,
        });
        #[allow(clippy::cast_possible_truncation)]
        let row = row.expect("the next row") as f32 * 50.0;
        let shown = m.list_shown();
        assert!(row > shown[0] - 0.5 && row + 50.0 < shown[1] + 0.5, "{row} in {shown:?}");
    }
}

/// A focus moved to a row far down a mod's own list: each Scroll goes on from where the one in it leaves the row.
#[test]
fn a_far_row_of_a_mods_list_is_brought_into_the_menus_view() {
    let mut m = list_past_the_menus_view(300, false, None, false);
    m.u.core.set_focus(Some((3, 138)));
    m.still();
    assert!(m.whole((3, 138)));
    // (and while a fling of the wheel would take the list past its end)
    let mut m = list_past_the_menus_view(300, false, None, false);
    m.scrolled(0.0, 600.0, (3, 132));
    m.u.core.ease_scroll(LIST, m.u.core.scroll_most(LIST) + 100.0);
    m.u.core.set_focus(Some((3, 139)));
    m.still();
    assert!(m.whole((3, 139)));
}

/// #4481: Back on a sub-page of a mod's own page presses that page's Back, not the Mods tab's; from the tab's own rows
/// it presses the tab's. A mod's Back that is disabled or hears no press never takes it, and one that does nothing
/// keeps no one there: the tab's rows are a direction away.
#[test]
fn back_on_a_mods_sub_page_presses_the_pages_own_back() {
    let sub = |back: Value| {
        let mut page = vec![json!(["create", 20, "Pressable", back]), json!(["insert", 1, 20, 0])];
        page.extend(ModPage::rows(1, 100..130));
        page
    };
    let heard = json!({"onPress": true, "style": 2, "focusKey": "@back"});
    let mut m = ModPage::new(sub(heard.clone()));
    m.u.core.set_focus(Some((3, 105)));
    assert_eq!(m.back(), Some((3, 20)), "the sub-page's, from one of its rows");
    m.u.core.set_focus(Some((3, 20)));
    assert_eq!(m.back(), Some((3, 20)), "and from its Back button");
    m.u.core.set_focus(Some(ModPage::SWITCH));
    assert_eq!(m.back(), Some(ModPage::TAB_BACK), "the tab's, from the tab's own rows");

    for (what, back) in [
        ("disabled", json!({"onPress": true, "disabled": true, "style": 2, "focusKey": "@back"})),
        ("hearing no press", json!({"style": 2, "focusKey": "@back"})),
    ] {
        let mut m = ModPage::new(sub(back));
        m.u.core.set_focus(Some((3, 105)));
        assert_eq!(m.back(), Some(ModPage::TAB_BACK), "past a Back {what}");
    }

    // (a question a mod's page asks in place: its No, as the menu's own)
    let no = json!({"onPress": true, "style": 2, "focusKey": "@no"});
    let mut m = ModPage::new(vec![json!(["create", 20, "Pressable", no]), json!(["insert", 1, 20, 0])]);
    m.u.core.set_focus(Some((3, 20)));
    assert_eq!(m.back(), Some((3, 20)), "its No before the tab's Back");

    // (a page of nothing but a Back whose handler does nothing)
    let mut m = ModPage::new(vec![json!(["create", 20, "Pressable", heard]), json!(["insert", 1, 20, 0])]);
    for (nav, to) in [(navb::DOWN, ModPage::ABOUT), (navb::UP, ModPage::SWITCH)] {
        m.u.core.set_focus(Some((3, 20)));
        assert_eq!(m.back(), Some((3, 20)));
        assert_eq!(m.walk(nav, 1), [to]);
        assert_eq!(m.back(), Some(ModPage::TAB_BACK), "out of it");
    }
}

/// #4481: Back from a mod's sub-page, in the Mods tab, shows the page it goes up to where it was, from the first frame,
/// though it is the menu that scrolls it: the row that opened the sub-page has the focus, in view. So for a page kept
/// drawn or drawn anew, and for a sub-page with a name or none, shorter than the menu's view or longer.
#[test]
fn back_to_a_mods_page_shows_it_where_it_was() {
    let cases = [(true, Some("sub"), 5), (true, None, 5), (false, Some("sub"), 5), (false, None, 40)];
    // (the row well in the view, and nearer to its edge than the focus leaves one)
    let cases = cases.iter().flat_map(|c| [60.0, -58.0].map(|by| (*c, by)));
    for (((kept, sub, rows), by), late) in cases.flat_map(|c| [false, true].map(|late| (c, late))) {
        let what = format!("kept {kept}, sub-page {sub:?} of {rows}, {by} from the controller's, late {late}");
        let mut first = ModPage::named(90, Some("first"), 100..130);
        first.push(json!(["style", 4, {"display": "none"}]));
        let (mut m, at) = ModPage::far_down(first, by);
        // (a Section round the page whose height its script gives, a frame late and eased; the Mods tab's gives none)
        m.late = late;
        let mut open = vec![if kept { json!(["set", 90, {"style": [1, 4]}]) } else { json!(["remove", 90]) }];
        open.extend(ModPage::named(91, sub, 200..200 + rows));
        m.turn(open);
        m.frames();
        assert_eq!(m.focus(), Some((3, 200)), "{what}");
        assert!(m.menu() < at - 100.0, "{what}: the sub-page's first row in view");
        let mut back = vec![json!(["remove", 91])];
        let row = if kept {
            back.push(json!(["set", 90, {"style": 1}]));
            (3, 125)
        } else {
            back.extend(ModPage::named(92, Some("first"), 300..330));
            (3, 325)
        };
        m.turn(back);
        assert_eq!(m.focus(), Some(row), "{what}: the row that opened it");
        if !late {
            assert!((m.menu() - at).abs() < 0.01 && m.whole(row), "{what}: {} of {at} in the first frame", m.menu());
        }
        m.frames();
        assert!((m.menu() - at).abs() < 0.01 && m.whole(row), "{what}: {} of {at}", m.menu());
        let idle = m.u.core.work.idle;
        m.frames();
        assert!((m.menu() - at).abs() < 0.01 && m.u.core.work.idle == idle + 40, "{what}: and it stays, at rest");
    }
}

/// A page come back to whose content comes later goes along as it grows, and is where it was once that is there: also
/// after a second sub-page opened and left meanwhile, a menu closed, and rows drawn anew.
#[test]
fn a_page_come_back_to_follows_its_content_to_where_it_was() {
    let (mut m, _) = ModPage::waiting();
    // (a frame for something else while it waits as far as it goes: none is drawn after it)
    m.turn_tab(json!([["style", 73, {"size": {"height": 50}, "flexShrink": 0}], ["set", 13, {"style": 73}]]));
    let idle = m.u.core.work.idle;
    m.frames();
    assert_eq!(m.u.core.work.idle, idle + 40);

    let (mut m, at) = ModPage::waiting();
    // (no frame is drawn while it waits as far as it goes)
    let idle = m.u.core.work.idle;
    m.frames();
    assert_eq!(m.u.core.work.idle, idle + 40);
    m.tall(700.0);
    assert_eq!(m.menu(), 250.0, "as far as it goes");
    m.tall(650.0);
    assert_eq!(m.menu(), 200.0, "and back, where it shrinks");
    // (no frame is drawn while nothing grows)
    let idle = m.u.core.work.idle;
    m.frames();
    assert_eq!(m.u.core.work.idle, idle + 40);
    m.tall(900.0);
    assert_eq!(m.menu(), 450.0, "a while later");
    m.tall(1500.0);
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 125))));
    m.press(navb::UP);
    m.still();
    m.tall(1600.0);
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 124))), "done waiting");

    let (mut m, at) = ModPage::waiting();
    m.tall(700.0);
    m.leave();
    m.back_to();
    assert_eq!(m.menu(), 250.0);
    m.tall(1500.0);
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 125))), "a sub-page opened and left meanwhile");

    let (mut m, at) = ModPage::waiting();
    for tall in [700.0, 900.0, 1100.0, 1500.0] {
        m.tall(tall);
        m.input(0, vec![], 0.35);
        m.input(0, vec![], 0.35);
    }
    assert_eq!(m.menu(), at, "slowly, over more than a second");

    let (mut m, at) = ModPage::waiting();
    for _ in 0..100 {
        m.u.tick(&Input { dt: 0.016, ..Input::default() });
    }
    m.tall(1500.0);
    m.still();
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 125))), "the menu closed meanwhile");

    let (mut m, at) = ModPage::waiting();
    m.section(&ModPage::cut(None));
    m.leave();
    m.turn(vec![
        json!(["remove", 9]),
        json!(["remove", 90]),
        json!(["create", 92, "Scroll", {"style": 1, "page": "first"}]),
        json!(["insert", 1, 92, 0]),
    ]);
    for _ in 0..10 {
        m.input(0, vec![], 0.016);
    }
    m.turn(ModPage::named(92, None, 300..330).split_off(2));
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 325))), "its rows loaded later");

    let (mut m, at) = ModPage::waiting();
    m.section(&ModPage::cut(None));
    m.leave();
    m.turn(vec![
        json!(["set", 9, {"style": [1, 4]}]),
        json!(["remove", 90]),
        json!(["create", 92, "Scroll", {"style": 1, "page": "first"}]),
        json!(["insert", 1, 92, 0]),
    ]);
    m.input(0, vec![], 0.016);
    m.turn(ModPage::named(92, None, 300..330).split_off(2));
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 325))), "loaded later, the sub-page kept but not shown");

    let (mut m, at) = ModPage::waiting();
    let mut anew = vec![json!(["remove", 90])];
    anew.extend(ModPage::named(92, Some("first"), 300..330));
    m.turn(anew);
    m.tall(1500.0);
    assert_eq!((m.menu(), m.focus()), (at, Some((3, 325))), "its rows drawn anew");
}

/// The player moves on in a page that waits for its content: the row the focus goes to shows once it is there, the page
/// as it was where it does.
#[test]
fn down_and_up_in_a_page_that_waits_for_its_content_end_at_a_row_in_view() {
    let walks = [(navb::DOWN, 1, 126), (navb::DOWN, 4, 129), (navb::UP, 10, 115)];
    for ((nav, n, row), kind) in walks.into_iter().flat_map(|w| ["Scroll", "Box"].map(|kind| (w, kind))) {
        let (mut m, at) = ModPage::waiting_in(kind);
        m.walk(nav, n);
        assert_eq!(m.focus(), Some((3, row)));
        m.tall(1500.0);
        m.still();
        assert!(m.whole((3, row)), "{kind}: {row} in view at {}", m.menu());
        assert_eq!(n == 1, (m.menu() - at).abs() < 0.01, "{kind}, {row}: {} of {at}", m.menu());
    }
}

/// What ends the wait: the wheel, the scrollbar or a control held, the focus gone from the page, and a second in which
/// nothing grew. What comes later then moves nothing.
#[test]
fn a_page_that_waits_for_its_content_stays_where_the_player_goes() {
    // (what scrolls at rest, before the second in which a wait ends by itself)
    let rest = |m: &mut ModPage| {
        for _ in 0..20 {
            m.input(0, vec![], 0.016);
        }
    };
    let wheel = |m: &mut ModPage, by: f32, dt: f32| {
        let flags = flag::MENU_OPEN | flag::HOSTED | flag::POINTER_IN;
        let host = Some(ModPage::host());
        // (over About, the tab's row under the page)
        let pointer = [400.0, 675.0];
        m.u.tick(&Input { flags, pointer, wheel: [0.0, by], dt, host, ..Input::default() });
        // (a notch goes its whole way, as it does anywhere, and glides there)
        assert!(by < 1.0 || m.menu() > 180.0, "{}", m.menu());
        rest(m);
        assert!(by < 1.0 || m.menu() < 180.0, "{}", m.menu());
    };
    type End<'a> = (&'a str, &'a dyn Fn(&mut ModPage));
    let ends: [End; 7] = [
        ("the wheel in a frame that takes no time", &|m| wheel(m, 1.0, 0.0)),
        ("the wheel in one that takes long", &|m| wheel(m, 1.0, 0.35)),
        ("the wheel", &|m| wheel(m, 1.0, 0.016)),
        ("a touchpad", &|m| wheel(m, 0.01, 0.016)),
        ("a control held", &|m| {
            m.point([400.0, 300.0], 0, 0);
            m.point([400.0, 300.0], button::LEFT, 0);
        }),
        ("the focus elsewhere", &|m| {
            m.u.core.set_focus(Some(ModPage::SWITCH));
            rest(m);
        }),
        ("a second gone", &|m| {
            // (the clock is asked as a frame is drawn)
            for _ in 0..3 {
                m.input(0, vec![], 0.5);
            }
            m.tall(701.0);
        }),
    ];
    for (what, end) in ends {
        let (mut m, at) = ModPage::waiting();
        m.tall(700.0);
        assert_eq!(m.menu(), 250.0);
        end(&mut m);
        let there = m.menu();
        assert!(there < 260.0, "{what}: {there}");
        m.tall(1500.0);
        assert!((m.menu() - there).abs() < 1.0, "{what}: {} from {there}, the page was at {at}", m.menu());
    }
}

/// The same with the scrollbar held where it is, a control outside the page given the focus where nothing scrolls for it,
/// and a control held as the page gets shorter: no further than its content goes.
#[test]
fn a_page_that_waits_leaves_a_held_scrollbar_and_a_focus_elsewhere() {
    let pointing = || {
        let (mut m, _) = ModPage::waiting();
        m.point([400.0, 300.0], 0, 0);
        m.point([404.0, 304.0], 0, 0);
        assert!(m.u.core.pointer_mode());
        m
    };
    let mut m = pointing();
    m.tall(700.0);
    let (thumb, _) = m.u.core.scrollbar_of(MENU).expect("a scrollbar");
    let p = [(thumb[0] + thumb[2]) * 0.5, (thumb[1] + thumb[3]) * 0.5];
    m.point(p, button::LEFT, 0);
    m.section(&ModPage::cut(Some(1500.0)));
    m.held(p);
    assert!((m.menu() - 250.0).abs() < 0.01, "the scrollbar held: {}", m.menu());

    let mut m = pointing();
    m.tall(700.0);
    let (_, track) = m.u.core.scrollbar_of(MENU).expect("a scrollbar");
    m.pointer([(track[0] + track[2]) * 0.5, track[1] + 1.0], button::LEFT, button::LEFT, 0);
    assert!(m.menu() < 1.0, "a click on its track, in one frame: {}", m.menu());
    m.tall(1500.0);
    assert!(m.menu() < 1.0, "it stays: {}", m.menu());

    let mut m = pointing();
    m.u.core.set_focus(Some(ModPage::SWITCH));
    m.tall(1500.0);
    assert_eq!((m.focus(), m.menu()), (Some(ModPage::SWITCH), 0.0));

    let mut m = pointing();
    m.tall(700.0);
    m.section(&ModPage::cut(Some(650.0)));
    m.point([400.0, 300.0], button::LEFT, 0);
    assert_eq!((m.menu(), m.u.core.scroll_most(MENU)), (200.0, 200.0), "a control held");
}

/// Another tab of the menu and back: the mod's page is where it was, the focus in rows of another mod in it.
#[test]
fn a_mods_page_with_the_focus_in_another_mods_rows_is_where_it_was() {
    let mut page = ModPage::named(90, Some("first"), 100..125);
    page.extend([json!(["create", 50, "Slot", {"of": "me/other"}]), json!(["insert", 90, 50, 0])]);
    let mut m = ModPage::new(page);
    let column = json!({"flexDirection": "column", "size": {"width": "100%"}});
    let mut other = vec![json!(["style", 1, column]), json!(["style", 2, {"size": {"height": 50}, "flexShrink": 0}])];
    other.push(json!(["create", 1, "Box", {"style": 1}]));
    other.extend(ModPage::rows(1, 200..210));
    other.push(json!(["mount", 1, "settings", null]));
    ModPage::mount(&mut m.u, &mut Shadow::default(), 4, "me/other", Value::Array(other));
    m.still();
    m.u.core.set_focus(Some((4, 204)));
    assert_eq!(m.settled(navb::DOWN), 205);
    let at = m.menu();
    assert!(at > 500.0, "{at}");
    m.u.commit(json!([["remove", 3]]));
    m.still();
    assert_eq!(m.menu(), 0.0);
    m.u.commit(json!([["create", 4, "Slot", {"name": "body"}], ["insert", 2, 4, 0]]));
    m.input(0, vec![], 0.016);
    assert_eq!((m.focus(), m.menu()), (Some((4, 205)), at), "in the first frame");
}

/// A page's own Scroll waits for its rows too: they come later, or drawn anew. Not once the focus moved on.
#[test]
fn a_page_with_its_own_scroll_follows_its_rows_to_where_it_was() {
    const PAGE: Key = (1, 60);
    let rows = |parent: u32, ids: std::ops::Range<u32>| -> Vec<Value> {
        ids.flat_map(|r| {
            let props = json!({"onPress": true, "style": 2, "focusKey": format!("r{}", r % 100)});
            [json!(["create", r, "Pressable", props]), json!(["insert", parent, r, 0])]
        })
        .collect()
    };
    let scroll = |id: u32, page: &str| {
        [json!(["create", id, "Scroll", {"style": 1, "page": page}]), json!(["insert", 1, id, 0])]
    };
    let frame = |u: &mut Ui, ops: Vec<Value>| {
        u.commit(Value::Array(ops));
        u.tick(&Input { dt: 0.016, ..Input::default() });
    };
    // (at 500 of its thirty rows with the focus on r11, another page, and back with the rows given, the other page
    //  removed or kept but not shown)
    let back_from = |kept: bool, first: Vec<Value>| {
        let mut u = Ui::new();
        let mut ops = vec![
            json!(["style", 1, {"size": {"width": 400, "height": 300}, "flexDirection": "column"}]),
            json!(["style", 2, {"size": {"height": 50}, "flexShrink": 0}]),
            json!(["create", 1, "Window", {"title": "W"}]),
        ];
        ops.extend(scroll(10, "a"));
        ops.extend(rows(10, 100..130));
        ops.push(json!(["mount", 1, "window", {"focus": true}]));
        frame(&mut u, ops);
        u.core.set_focus(Some((1, 111)));
        u.core.ease_scroll((1, 10), 500.0);
        for _ in 0..4 {
            u.tick(&Input { dt: 0.5, ..Input::default() });
        }
        assert_eq!(u.core.scroll_of((1, 10)).0, 500.0);
        let mut ops = vec![json!(["remove", 10])];
        ops.extend(scroll(50, "b"));
        ops.extend(rows(50, 500..503));
        frame(&mut u, ops);
        let hidden = json!([["style", 4, {"display": "none"}], ["set", 50, {"style": [1, 4]}]]);
        let mut ops = if kept { hidden.as_array().expect("ops").clone() } else { vec![json!(["remove", 50])] };
        ops.extend(scroll(60, "a"));
        ops.extend(first);
        frame(&mut u, ops);
        u
    };
    let back = |first: Vec<Value>| back_from(false, first);
    let at = |u: &Ui| (u.core.focused().1, u.core.scroll_of(PAGE).0);

    let mut u = back(rows(60, 200..212));
    assert_eq!(at(&u), (Some((1, 211)), 300.0), "as far as it goes");
    frame(&mut u, rows(60, 212..230));
    assert_eq!(at(&u), (Some((1, 211)), 500.0));

    for kept in [false, true] {
        let mut u = back_from(kept, vec![]);
        frame(&mut u, rows(60, 200..230));
        assert_eq!(at(&u), (Some((1, 211)), 500.0), "no row in the first frame, {kept}");
    }

    let mut u = back(rows(60, 200..212));
    frame(&mut u, vec![json!(["style", 9, {"display": "none"}]), json!(["set", 60, {"style": [1, 9]}])]);
    let mut shown = vec![json!(["set", 60, {"style": 1}])];
    shown.extend(rows(60, 212..230));
    frame(&mut u, shown);
    assert_eq!(at(&u), (Some((1, 211)), 500.0), "not shown for a frame");

    let mut u = back(rows(60, 200..212));
    let mut anew: Vec<Value> = (200..212).map(|r| json!(["remove", r])).collect();
    anew.extend(rows(60, 300..330));
    frame(&mut u, anew);
    assert_eq!(at(&u), (Some((1, 311)), 500.0), "its rows drawn anew");

    let mut u = back(rows(60, 200..212));
    u.core.set_focus(Some((1, 208)));
    frame(&mut u, rows(60, 212..230));
    assert_eq!(at(&u), (Some((1, 208)), 300.0), "the focus moved on");
}

/// A page that waits for its content, and the Scroll turned to another meanwhile, the focus on a control outside both:
/// the other is at its own place, its top, as its content comes, whether it has a name or none; and the page that waited
/// is where it was, come back to.
#[test]
fn a_page_that_waits_leaves_the_scrolls_next_page_at_its_own_place() {
    let frame = |u: &mut Ui, ops: Vec<Value>| {
        u.commit(Value::Array(ops));
        u.tick(&Input { dt: 0.016, ..Input::default() });
    };
    // (the Scroll's page and the height of what is in it)
    let turn = |u: &mut Ui, style: &mut u32, page: Option<&str>, tall: u32| {
        *style += 1;
        let content = json!(["style", *style, {"size": {"height": tall}, "flexShrink": 0}]);
        frame(u, vec![content, json!(["set", 10, {"page": page}]), json!(["set", 11, {"style": *style}])]);
    };
    let at = |u: &Ui| u.core.scroll_of((1, 10)).0;
    for next in [Some("b"), None] {
        let (mut u, mut style) = (Ui::new(), 10);
        frame(
            &mut u,
            vec![
                json!(["style", 1, {"size": {"width": 400, "height": 300}, "flexDirection": "column"}]),
                json!(["style", 2, {"size": {"height": 50}, "flexShrink": 0}]),
                json!(["style", 3, {"flexGrow": 1, "minSize": {"height": 0}, "flexDirection": "column"}]),
                json!(["style", 10, {"size": {"height": 1500}, "flexShrink": 0}]),
                json!(["create", 1, "Window", {"title": "W", "style": 1}]),
                json!(["create", 5, "Pressable", {"onPress": true, "style": 2}]),
                json!(["create", 10, "Scroll", {"style": 3, "page": "a"}]),
                json!(["create", 11, "Box", {"style": 10}]),
                json!(["create", 12, "Scroll", {"style": 2}]),
                json!(["create", 13, "Box", {"style": 2}]),
                json!(["insert", 1, 13, 0]),
                json!(["insert", 1, 5, 0]),
                json!(["insert", 1, 10, 0]),
                json!(["insert", 1, 12, 0]),
                json!(["insert", 10, 11, 0]),
                json!(["mount", 1, "window", {"focus": true}]),
            ],
        );
        u.core.set_focus(Some((1, 5)));
        u.core.ease_scroll((1, 10), 500.0);
        for _ in 0..4 {
            u.tick(&Input { dt: 0.5, ..Input::default() });
        }
        assert_eq!(at(&u), 500.0);
        turn(&mut u, &mut style, Some("sub"), 40);
        assert_eq!(at(&u), 0.0);
        turn(&mut u, &mut style, Some("a"), 40);
        assert_eq!(at(&u), 0.0, "it waits, as far as it goes");
        turn(&mut u, &mut style, next, 40);
        assert_eq!(at(&u), 0.0);
        turn(&mut u, &mut style, next, 1500);
        assert_eq!((at(&u), u.core.focused().1), (0.0, Some((1, 5))), "{next:?} has its own place");
        turn(&mut u, &mut style, Some("a"), 1500);
        assert_eq!(at(&u), 500.0, "back at the one that waited, from {next:?}");
        if next.is_some() {
            turn(&mut u, &mut style, next, 1500);
            assert_eq!(at(&u), 0.0, "and at the other");
        }
        // (turned to in one frame with its content, still waited for the frame before)
        turn(&mut u, &mut style, Some("sub"), 40);
        turn(&mut u, &mut style, Some("a"), 40);
        turn(&mut u, &mut style, Some("c"), 1500);
        assert_eq!(at(&u), 0.0, "another, whole at once, from {next:?}");
        u.core.ease_scroll((1, 10), 200.0);
        for _ in 0..4 {
            u.tick(&Input { dt: 0.5, ..Input::default() });
        }
        assert_eq!(at(&u), 200.0, "and it scrolls from there");
        // (the window closed while the page waits)
        turn(&mut u, &mut style, Some("a"), 40);
        frame(&mut u, vec![json!(["unmount", 1])]);
        frame(&mut u, vec![json!(["mount", 1, "window", {"focus": true}])]);
        turn(&mut u, &mut style, Some("a"), 1500);
        assert_eq!(at(&u), 500.0, "the window closed meanwhile");
        // (the page that waits goes on in another Scroll: this one has another page)
        turn(&mut u, &mut style, Some("sub"), 40);
        turn(&mut u, &mut style, Some("a"), 40);
        frame(&mut u, vec![json!(["set", 12, {"page": "a"}]), json!(["set", 10, {"page": "d"}])]);
        turn(&mut u, &mut style, Some("d"), 1500);
        assert_eq!(at(&u), 0.0, "the page that waited shown in another Scroll");
        // (the same, it goes on in a Box, in no Scroll)
        frame(&mut u, vec![json!(["set", 12, {"page": null}])]);
        turn(&mut u, &mut style, Some("sub"), 40);
        turn(&mut u, &mut style, Some("a"), 40);
        frame(&mut u, vec![json!(["set", 13, {"page": "a"}]), json!(["set", 10, {"page": "e"}])]);
        turn(&mut u, &mut style, Some("e"), 1500);
        assert_eq!(at(&u), 0.0, "the page that waited shown in no Scroll");
    }
}

/// The same of a mod's page in the Mods tab, which the menu scrolls: a page never shown before, turned to while the one
/// before it waits and with no row yet to take the focus, stays at its top as it grows; the one that waited is where it
/// was, come back to.
#[test]
fn a_mods_page_that_waits_leaves_the_next_one_at_its_own_place() {
    let new = |kind: &str, tall: u32| {
        vec![
            json!(["set", 90, {"style": [1, 4]}]),
            json!(["style", 8, {"size": {"height": tall}, "flexShrink": 0}]),
            json!(["create", 93, kind, {"style": 1, "page": "new"}]),
            json!(["create", 94, "Box", {"style": 8}]),
            json!(["insert", 93, 94, 0]),
            json!(["insert", 1, 93, 0]),
        ]
    };
    for kind in ["Scroll", "Box"] {
        let (mut m, at) = ModPage::waiting_in(kind);
        m.turn(new(kind, 1500));
        assert_eq!(m.menu(), 0.0, "{kind}");
        m.tall(1500.0);
        assert_eq!(m.menu(), 0.0, "{kind}: never shown before, at its top");
        m.turn(vec![json!(["remove", 93]), json!(["set", 90, {"style": 1}])]);
        assert_eq!((m.menu(), m.focus()), (at, Some((3, 125))), "{kind}: the one that waited, where it was");

        // (whole in its first frame, left in the next, and come back to; not as tall as the page that waits, so it is
        //  painted again in that frame, as its slot is another size)
        let (mut m, _) = ModPage::waiting_in(kind);
        m.section(&ModPage::cut(None));
        m.turn(new(kind, 1400));
        assert_eq!(m.menu(), 0.0, "{kind}: whole at once");
        let mut sub = vec![json!(["set", 93, {"style": [1, 4]}])];
        sub.extend(ModPage::named(9, Some("sub"), 500..505));
        m.turn(sub);
        m.turn(vec![json!(["remove", 9]), json!(["set", 93, {"style": 1}])]);
        assert_eq!(m.menu(), 0.0, "{kind}: its own place is its top");

        // (shorter than where the one that waits got to)
        let (mut m, _) = ModPage::waiting_in(kind);
        m.tall(700.0);
        assert_eq!(m.menu(), 250.0, "{kind}");
        m.section(&ModPage::cut(None));
        m.turn(new(kind, 100));
        assert_eq!(m.menu(), 0.0, "{kind}: no further than its content goes");
    }
}

/// The Mods tab hides the slot of a mod's page and shows it again: the page is where it was, though the menu had another
/// page at its top meanwhile.
#[test]
fn a_mods_page_whose_slot_is_hidden_is_where_it_was() {
    let (mut m, at) = ModPage::far_down(ModPage::named(90, Some("first"), 100..130), 60.0);
    let mut hide = vec![json!(["style", 70, {"display": "none"}]), json!(["set", 1, {"page": "another"}])];
    hide.extend([10, 11, 13, 20].map(|id| json!(["set", id, {"style": 70}])));
    m.turn_tab(Value::Array(hide));
    m.still();
    assert_eq!(m.menu(), 0.0);
    m.turn_tab(json!([["set", 1, {"page": "a mod"}], ["set", 20, {"style": 20}]]));
    // (the tab's own rows still hidden: as far as it goes without them)
    let first = at.min(m.u.core.scroll_most(MENU));
    assert!(first > at - 200.0);
    assert_eq!((m.focus(), m.menu()), (Some((3, 125)), first), "in the first frame");
    m.turn_tab(Value::Array([10, 11, 13].map(|id| json!(["set", id, {"style": 2}])).to_vec()));
    m.frames();
    assert_eq!((m.focus(), m.menu()), (Some((3, 125)), at));
}

/// A page of a mod in a slot that waits in its own Scroll, and goes on in a Box: the page its Scroll has now is at its
/// own place, its top, as its content comes.
#[test]
fn a_mods_page_that_waits_and_goes_on_in_a_box_leaves_its_scroll_to_the_next() {
    let mut m = ModPage::new(vec![
        json!(["style", 8, {"size": {"height": 100}, "flexDirection": "column", "flexShrink": 0}]),
        json!(["style", 9, {"size": {"height": 1500}, "flexShrink": 0}]),
        json!(["style", 10, {"size": {"height": 40}, "flexShrink": 0}]),
        json!(["create", 90, "Scroll", {"style": 8, "page": "a"}]),
        json!(["create", 94, "Box", {"style": 9}]),
        json!(["create", 95, "Box", {"style": 10}]),
        json!(["insert", 90, 94, 0]),
        json!(["insert", 1, 90, 0]),
        json!(["insert", 1, 95, 0]),
    ]);
    m.u.core.set_focus(Some(ModPage::SWITCH));
    m.u.core.ease_scroll((3, 90), 500.0);
    m.still();
    let at = |m: &ModPage| m.u.core.scroll_of((3, 90)).0;
    assert_eq!(at(&m), 500.0);
    m.turn(vec![json!(["set", 90, {"page": "sub"}]), json!(["set", 94, {"style": 10}])]);
    m.turn(vec![json!(["set", 90, {"page": "a"}])]);
    assert_eq!(at(&m), 0.0, "it waits, as far as it goes");
    m.turn(vec![json!(["set", 90, {"page": "b"}]), json!(["set", 95, {"page": "a"}])]);
    m.turn(vec![json!(["set", 94, {"style": 9}])]);
    assert_eq!(at(&m), 0.0, "the other has its own place");
    m.turn(vec![json!(["set", 90, {"page": "a"}]), json!(["set", 95, {"page": null}])]);
    assert_eq!(at(&m), 500.0, "and the one that waited its own, back in it");
}

/// The menu takes the slot round a mod's page out of its Scroll, or hides it, and puts it back, also while the page waits
/// there: what the Scroll has meanwhile stays at its top as it grows, and the page is where it was.
#[test]
fn a_mods_page_out_of_the_menus_scroll_for_a_while_leaves_it_alone_and_is_where_it_was() {
    for (waits, hidden) in [(true, false), (true, true), (false, false), (false, true)] {
        let what = format!("waits {waits}, hidden {hidden}");
        let (mut m, at) = if waits {
            ModPage::waiting()
        } else {
            ModPage::far_down(ModPage::named(90, Some("first"), 100..130), 60.0)
        };
        let out = if hidden { json!(["set", 3, {"style": 70}]) } else { json!(["insert", 8, 3, 0]) };
        let clip = json!({"size": {"height": 200}, "flexDirection": "column", "flexShrink": 0, "overflow": "clip"});
        m.turn_menu(
            json!([["style", 70, {"display": "none"}], ["style", 71, {"size": {"height": 40}, "flexShrink": 0}],
            ["style", 72, {"size": {"height": 2500}, "flexShrink": 0}], ["style", 73, clip],
            ["create", 8, "Box", {"style": 73}], ["create", 9, "Box", {"style": 71}], ["insert", 1, 8, 0],
            ["insert", 2, 9, 0], out]),
        );
        assert_eq!(m.menu(), 0.0, "{what}: out of it");
        m.turn_menu(json!([["set", 9, {"style": 72}]]));
        assert_eq!(m.menu(), 0.0, "{what}: what the menu shows meanwhile grows");
        m.frames();
        assert_eq!(m.menu(), 0.0, "{what}: and stays there");
        if waits {
            m.section(&ModPage::cut(None));
        }
        let back = if hidden { json!(["set", 3, {"style": null}]) } else { json!(["insert", 2, 3, 0]) };
        m.turn_menu(json!([back, ["remove", 9], ["remove", 8]]));
        assert_eq!((m.menu(), m.focus()), (at, Some((3, 125))), "{what}: back in it");
    }
}

/// The Mods tab puts the slot of a mod's page in a Scroll of its own while a sub-page is open: the place kept is the
/// menu's, not that Scroll's, which goes only as far as the row with the focus needs.
#[test]
fn a_mods_page_in_another_number_of_scrolls_than_before_gives_none_the_others_place() {
    let mut first = ModPage::named(90, Some("first"), 100..130);
    first.push(json!(["style", 4, {"display": "none"}]));
    let (mut m, at) = ModPage::far_down(first, 60.0);
    m.leave();
    let scroll = json!({"size": {"height": 400}, "flexDirection": "column", "flexShrink": 0});
    m.turn_tab(json!([["style", 80, scroll], ["create", 80, "Scroll", {"style": 80}], ["insert", 21, 80, 0],
        ["insert", 80, 12, 0]]));
    m.back_to();
    m.still();
    assert_eq!(m.focus(), Some((3, 125)));
    let hit = m.u.core.hit((3, 125)).expect("the row").clone();
    assert!(m.whole((3, 125)), "in view: {:?} of {:?}", hit.visible, hit.rect);
    // (the row's lower edge, and the space a reveal leaves under it)
    let need = 1300.0 + crate::scroll::REVEAL_MARGIN - 400.0;
    assert_eq!(m.u.core.scroll_of((2, 80)).0, need, "the menu's was {at}");
}

/// A mod's page waits for its content in the menu's Scroll, and in one frame the Mods tab round it turns to a page of its
/// own never shown before and the mod to another page as tall: the tab's page has its own place there, the menu's top.
#[test]
fn a_new_page_of_the_mods_tab_takes_no_place_from_a_mods_page_that_waits() {
    let (mut m, _) = ModPage::waiting();
    ModPage::mount(&mut m.u, &mut m.tab, 2, "system/mods-tab", json!([["set", 1, {"page": "new"}]]));
    let mut next = vec![json!(["set", 90, {"style": [1, 4]}])];
    next.extend(ModPage::named(91, Some("second"), 200..230));
    m.turn(next);
    assert_eq!(m.menu(), 0.0);
    m.turn_tab(json!([["set", 1, {"page": "another"}]]));
    m.u.core.set_focus_still(ModPage::SWITCH);
    // (with the pointer: no row is brought into view)
    m.point([400.0, 400.0], 0, 0);
    m.point([402.0, 402.0], 0, 0);
    m.section(&ModPage::cut(None));
    m.turn_tab(json!([["set", 1, {"page": "new"}]]));
    assert_eq!((m.menu(), m.focus()), (0.0, Some(ModPage::SWITCH)), "its own place");
}

/// The Mods tab's page round a mod's, by a name, scrolled to 900 with the pointer; the mod's rows have no focus keys.
fn tab_far_down(focus: Key) -> ModPage {
    let mut first = ModPage::named(90, Some("first"), 100..130);
    for op in &mut first {
        if let Some(props) = op.get_mut(3).and_then(Value::as_object_mut) {
            props.remove("focusKey");
        }
    }
    first.push(json!(["style", 4, {"display": "none"}]));
    let mut m = ModPage::new(first);
    m.turn_tab(json!([["set", 1, {"page": "tab"}]]));
    m.turn(ModPage::named(91, Some("sub"), 200..205));
    turn_sub(&mut m, true);
    turn_sub(&mut m, false);
    far_down_again(&mut m, focus);
    m
}

/// The mod's page turned to its sub-page, five rows, or back.
fn turn_sub(m: &mut ModPage, show: bool) {
    let (first, sub) = if show { (json!([1, 4]), json!(1)) } else { (json!(1), json!([1, 4])) };
    m.turn(vec![json!(["set", 90, {"style": first}]), json!(["set", 91, {"style": sub}])]);
}

/// The menu at 900 and the focus on `focus`, with the pointer: no row is brought into view.
fn far_down_again(m: &mut ModPage, focus: Key) {
    m.u.core.set_focus_still(focus);
    m.point([400.0, 400.0], 0, 0);
    m.point([402.0, 402.0], 0, 0);
    m.u.core.ease_scroll(MENU, 900.0);
    m.still();
    assert_eq!((m.menu(), m.focus()), (900.0, Some(focus)));
}

/// A mod's page turns to a short one shown before, with the focus in it or in the tab's own rows: the menu goes up with
/// it. The tab hidden and shown again: the menu is where it was left, not where it was before the turn.
#[test]
fn a_mods_page_that_turns_leaves_the_tab_round_it_the_place_it_is_at() {
    for focus in [ModPage::SWITCH, (3, 200)] {
        let mut m = tab_far_down(ModPage::SWITCH);
        // (a row of the sub-page: the focus is in it as it shows, and nothing scrolls for it)
        m.u.core.set_focus_still(focus);
        turn_sub(&mut m, true);
        assert_eq!(m.menu(), 0.0, "{focus:?}: as short as it is now");
        m.turn_menu(json!([["style", 70, {"display": "none"}], ["set", 3, {"style": 70}]]));
        turn_sub(&mut m, false);
        m.u.core.set_focus_still(ModPage::SWITCH);
        m.turn_menu(json!([["set", 3, {"style": null}]]));
        assert_eq!(m.menu(), 0.0, "{focus:?}: where it was left");
    }
}

/// The menu shows the tab with a mod's page, at its top, in a Box right where its Scroll is, and in that again; the mod
/// changed a row meanwhile. The first scroll after it goes where it goes. So for the page of a mod in that one's.
#[test]
fn a_mods_page_out_of_the_menus_scroll_right_where_it_was_does_not_undo_the_next_scroll() {
    for page in [3, 4] {
        let rows = ModPage::named(90, Some("first"), 100..130);
        let slot = vec![json!(["create", 50, "Slot", {"of": "other/page"}]), json!(["insert", 1, 50, 0])];
        let mut m = ModPage::new(if page == 3 { rows.clone() } else { slot });
        let mut other = Shadow::default();
        if page == 4 {
            let column = json!({"flexDirection": "column", "size": {"width": "100%"}});
            let row = json!({"size": {"height": 50}, "flexShrink": 0});
            let mut b =
                vec![json!(["style", 1, column]), json!(["style", 2, row]), json!(["create", 1, "Box", {"style": 1}])];
            b.extend(rows);
            b.push(json!(["mount", 1, "settings", null]));
            ModPage::mount(&mut m.u, &mut other, 4, "other/page", Value::Array(b));
            m.frames();
        }
        m.u.core.set_focus(Some((page, 102)));
        m.point([400.0, 400.0], 0, 0);
        m.point([402.0, 402.0], 0, 0);
        m.turn_menu(
            json!([["style", 70, {"display": "none"}], ["create", 8, "Box", {"style": 1}], ["insert", 1, 8, 0],
            ["insert", 8, 3, 0], ["set", 2, {"style": 70}]]),
        );
        let height = json!({"size": {"height": 50}, "flexShrink": 0});
        let change = json!([["style", 40, height], ["set", 129, {"style": 40}]]);
        if page == 4 {
            ModPage::mount(&mut m.u, &mut other, 4, "other/page", change);
            m.input(0, vec![], 0.016);
        } else {
            m.turn(change.as_array().expect("ops").clone());
        }
        m.turn_menu(json!([["set", 2, {"style": 1}], ["insert", 2, 3, 0], ["remove", 8]]));
        m.u.core.ease_scroll(MENU, 300.0);
        m.still();
        assert_eq!((m.menu(), m.focus()), (300.0, Some((page, 102))), "mod {page}'s page");
    }
}

/// The Mods tab turns back to its page with a mod's, both where they were, while the section round that one is short, and
/// away in the next frame: come back to once it is whole, it is where it was.
#[test]
fn a_tab_left_while_it_and_the_mods_page_in_it_wait_is_where_it_was() {
    let mut m = tab_far_down((3, 125));
    let list = |m: &mut ModPage| m.turn_tab(json!([["set", 1, {"page": "list"}], ["set", 20, {"style": 70}]]));
    let tab = |m: &mut ModPage, style: u32, focus: Key| {
        m.u.core.set_focus_still(focus);
        m.turn_tab(json!([["set", 1, {"page": "tab"}], ["set", 20, {"style": style}]]));
    };
    m.turn_tab(json!([["style", 70, {"display": "none"}], ["style", 71, ModPage::cut(Some(250.0))],
        ["style", 72, ModPage::cut(None)]]));
    list(&mut m);
    assert_eq!(m.menu(), 0.0);
    tab(&mut m, 71, (3, 125));
    assert_eq!(m.menu(), 0.0, "as far as it goes");
    list(&mut m);
    tab(&mut m, 72, ModPage::SWITCH);
    assert_eq!(m.menu(), 900.0, "where it was");
}

/// Two Scrolls of a window, each with a page that waits. One turns to a page further up; the other's page keeps the place
/// it waits for, though it is left before it gets there.
#[test]
fn a_page_that_waits_keeps_its_place_as_another_scroll_turns() {
    let mut u = Ui::new();
    let frame = |u: &mut Ui, ops: Value| {
        u.commit(ops);
        u.tick(&Input { dt: 0.016, ..Input::default() });
    };
    frame(
        &mut u,
        json!([["style", 1, {"size": {"width": 400}, "flexDirection": "column"}],
            ["style", 2, {"size": {"height": 100}, "flexDirection": "column", "flexShrink": 0}],
            ["style", 3, {"size": {"height": 1500}, "flexShrink": 0}], ["style", 4, {"size": {"height": 400}, "flexShrink": 0}],
            ["style", 5, {"size": {"height": 50}, "flexShrink": 0}],
            ["create", 1, "Window", {"title": "W", "style": 1}], ["create", 5, "Pressable", {"onPress": true, "style": 5}],
            ["create", 10, "Scroll", {"style": 2, "page": "a"}], ["create", 11, "Box", {"style": 3}],
            ["create", 20, "Scroll", {"style": 2, "page": "x"}], ["create", 21, "Box", {"style": 3}],
            ["insert", 1, 5, 0], ["insert", 1, 10, 0], ["insert", 1, 20, 0], ["insert", 10, 11, 0], ["insert", 20, 21, 0],
            ["mount", 1, "window", {"focus": true}]]),
    );
    u.core.set_focus(Some((1, 5)));
    let at = |u: &Ui| (u.core.scroll_of((1, 10)).0, u.core.scroll_of((1, 20)).0);
    u.core.ease_scroll((1, 10), 500.0);
    u.core.ease_scroll((1, 20), 600.0);
    for _ in 0..4 {
        u.tick(&Input { dt: 0.5, ..Input::default() });
    }
    assert_eq!(at(&u), (500.0, 600.0));
    frame(&mut u, json!([["set", 10, {"page": "b"}], ["set", 20, {"page": "y"}]]));
    frame(
        &mut u,
        json!([["set", 10, {"page": "a"}], ["set", 11, {"style": 4}], ["set", 20, {"page": "x"}],
            ["set", 21, {"style": 4}]]),
    );
    assert_eq!(at(&u), (300.0, 300.0), "both wait, as far as they go");
    frame(&mut u, json!([["set", 10, {"page": "b"}]]));
    assert_eq!(at(&u), (0.0, 300.0));
    frame(&mut u, json!([["set", 20, {"page": "y"}]]));
    frame(&mut u, json!([["set", 20, {"page": "x"}], ["set", 21, {"style": 3}]]));
    assert_eq!(at(&u), (0.0, 600.0));
}

/// A mod stopped while its page waits: the menu stays where it is as other content comes.
#[test]
fn a_mod_stopped_while_its_page_waits_leaves_the_menu_where_it_is() {
    let (mut m, _) = ModPage::waiting();
    m.u.core.apply(Msg::Gone(3));
    m.tall(1500.0);
    m.frames();
    assert_eq!(m.menu(), 0.0);
}

/// The menu's tab switched with the focus in a page of the one before: the new tab's first row takes it once it shows,
/// though the rows come a few frames later.
#[test]
fn a_menu_tab_whose_rows_come_later_has_the_focus_at_its_first_row() {
    let mut u = Ui::new();
    let whole = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
    let row = json!({"size": {"height": 50}, "flexShrink": 0});
    u.commit(json!([["style", 1, whole], ["style", 2, row], ["create", 1, "Box", {"style": 1}],
        ["create", 6, "Tabs", {"titles": ["Own", "One", "Two"], "style": 1, "onChange": true}],
        ["create", 7, "Slot", {"name": "one"}], ["create", 8, "Slot", {"name": "two"}],
        ["create", 9, "Box", {"style": 1}], ["create", 10, "Box", {"style": 1}], ["insert", 9, 7, 0], ["insert", 10, 8, 0],
        ["create", 5, "Pressable", {"onPress": true, "style": 2}], ["insert", 6, 5, 0], ["insert", 6, 9, 0], ["insert", 6, 10, 0], ["insert", 1, 6, 0],
        ["mount", 1, "settings", null]]));
    let mut two = Shadow::default();
    for (serial, id, name, rows) in [(2, "me/one", "one", 100..103), (3, "me/two", "two", 200..200)] {
        let hash = format!("{:x}", crate::ops::slot_hash("test", name));
        let mut ops = vec![json!(["style", 1, whole]), json!(["style", 2, row])];
        ops.push(json!(["create", 1, "Box", {"style": 1}]));
        ops.extend(ModPage::rows(1, rows));
        ops.push(json!(["mount", 1, "slot", {"hash": hash}]));
        two = Shadow::default();
        ModPage::mount(&mut u, &mut two, serial, id, Value::Array(ops));
    }
    let input = |nav: u32| {
        let flags = flag::MENU_OPEN | flag::HOSTED;
        Input { flags, nav, dt: 0.016, host: Some(ModPage::host()), ..Input::default() }
    };
    for _ in 0..4 {
        u.tick(&input(0));
    }
    assert_eq!(u.core.focused().1, Some((1, 5)), "it opens at its own row");
    for nav in [navb::TAB_NEXT, 0, navb::DOWN, 0] {
        u.tick(&input(nav));
    }
    assert_eq!(u.core.focused().1, Some((2, 101)));
    u.tick(&input(navb::TAB_NEXT));
    for _ in 0..3 {
        u.tick(&input(0));
    }
    assert!(u.core.layout_of(3, 1).is_some(), "the second tab shows");
    ModPage::mount(&mut u, &mut two, 3, "me/two", Value::Array(ModPage::rows(1, 200..203)));
    u.tick(&input(0));
    u.tick(&input(0));
    assert_eq!(u.core.focused().1, Some((3, 200)));
}

/// Back from a mod's page to the Mods tab's list: the row that opened the mod has the focus, lit in the same frame, and
/// Confirm presses it; the list's first one before it had any.
#[test]
fn back_from_a_mods_page_to_the_list_lights_the_row_that_opened_it() {
    let mut m = ModPage::new(ModPage::named(90, Some("first"), 100..130));
    m.u.core.set_focus(Some((3, 104)));
    assert_eq!(m.settled(navb::DOWN), 105);
    m.list();
    assert_eq!((m.focus(), m.u.core.lit), (Some((2, 30)), Some((2, 30))), "never shown before: its first");
    assert_eq!(m.settled(navb::DOWN), 31);
    m.open();
    m.u.core.set_focus(Some((3, 124)));
    assert_eq!(m.settled(navb::DOWN), 125);
    let f = m.list().expect("a frame");
    assert_eq!((m.focus(), m.u.core.lit), (Some((2, 31)), Some((2, 31))), "in the first frame");
    let lit = m.u.core.color("$focus").expect("the theme's focus colour");
    assert!(edged(&f, lit, m.u.core.hit((2, 31)).expect("the row").rect), "drawn so in it");
    assert!(m.whole((2, 31)));
    m.events();
    m.press(navb::CONFIRM);
    assert!(m.events().iter().any(|e| e.kind == Ev::Press && (e.mod_serial, e.node) == (2, 31)));
}

/// A mod's page that draws its rows anew over two frames, none in the first, keeps the focus at its row: the Mods tab's
/// own rows do not take it meanwhile.
#[test]
fn a_mods_page_whose_rows_go_for_a_frame_keeps_the_focus() {
    let mut m = ModPage::new(ModPage::named(90, Some("first"), 100..130));
    m.u.core.set_focus(Some((3, 104)));
    assert_eq!(m.settled(navb::DOWN), 105);
    m.press(0);
    m.turn((100..130).map(|r| json!(["remove", r])).collect());
    m.turn(ModPage::named(90, None, 300..330).split_off(2));
    assert_eq!(m.focus(), Some((3, 305)));
}

/// The focus left in what shows no more: a mod's window dragged by its title stays where it is scrolled, no control of it
/// focused and brought into view. The menu, closed; and another window closed, a field in it typed into as this one was
/// first pressed.
#[test]
fn a_window_dragged_with_the_focus_in_what_closed_stays_where_it_is_scrolled() {
    let row = json!({"size": {"height": 50}, "flexShrink": 0});
    let play = Input { dt: 0.016, flags: flag::POINTER_IN, ..Input::default() };
    let window = |u: &mut Ui| {
        let mut ops = vec![
            json!(["style", 1, {"size": {"width": 400, "height": 300}, "flexDirection": "column"}]),
            json!(["style", 2, row]),
            json!(["create", 1, "Window", {"title": "W"}]),
            json!(["create", 9, "Scroll", {"style": 1}]),
            json!(["insert", 1, 9, 0]),
        ];
        ops.extend(ModPage::rows(9, 100..130));
        ops.push(json!(["mount", 1, "window", null]));
        ModPage::mount(u, &mut Shadow::default(), 2, "me/window", Value::Array(ops));
    };
    let scrolled = |u: &mut Ui| {
        u.core.ease_scroll((2, 9), 500.0);
        for _ in 0..4 {
            u.tick(&Input { dt: 0.5, ..play.clone() });
        }
        assert_eq!(u.core.scroll_of((2, 9)).0, 500.0);
    };
    let dragged = |u: &mut Ui| {
        let bar = middle(u.core.title_bar((2, 1)).expect("a title bar"));
        u.tick(&Input { pointer: bar, ..play.clone() });
        u.tick(&Input { pointer: bar, pressed: button::LEFT, buttons: button::LEFT, ..play.clone() });
        let before = u.core.window_frame((2, 1)).expect("the window")[0];
        let mut pointer = bar;
        for _ in 0..4 {
            pointer[0] += 10.0;
            u.tick(&Input { pointer, buttons: button::LEFT, dt: 0.1, ..play.clone() });
        }
        u.tick(&Input { pointer, released: button::LEFT, ..play.clone() });
        assert!(u.core.window_frame((2, 1)).expect("the window")[0] > before + 20.0, "it is dragged");
    };

    let mut u = Ui::new();
    u.commit(json!([["style", 2, row], ["create", 1, "Box", null],
        ["create", 5, "Pressable", {"onPress": true, "style": 2}], ["insert", 1, 5, 0], ["mount", 1, "settings", null]]));
    window(&mut u);
    let menu =
        Input { flags: flag::MENU_OPEN | flag::HOSTED, dt: 0.016, host: Some(ModPage::host()), ..Input::default() };
    for _ in 0..3 {
        u.tick(&menu);
    }
    assert_eq!(u.core.focused().1, Some((1, 5)));
    u.tick(&play);
    scrolled(&mut u);
    dragged(&mut u);
    assert_eq!(u.core.focused(), (Some((2, 1)), Some((1, 5))), "it has the keys");
    assert_eq!(u.core.scroll_of((2, 9)).0, 500.0, "the menu closed");

    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["style", 2, row], ["create", 1, "Window", {"title": "A", "x": 900, "y": 500}],
        ["create", 5, "TextInput", {"style": 2, "value": "a", "onChange": true}], ["insert", 1, 5, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&play);
    u.tick(&Input { nav: navb::CONFIRM, ..play.clone() });
    assert!(u.core.editor.is_some(), "typed into");
    scrolled(&mut u);
    dragged(&mut u);
    u.commit(json!([["unmount", 1]]));
    u.tick(&play);
    dragged(&mut u);
    assert_eq!(u.core.focused(), (Some((2, 1)), Some((1, 5))), "it has the keys");
    assert_eq!(u.core.scroll_of((2, 9)).0, 500.0, "the other window closed");
}

/// The pause menu turned to another page: while that one slides in, no control of it takes the focus, then the one that
/// asks for it does.
#[test]
fn a_pause_page_sliding_in_gives_no_control_the_focus() {
    let mut u = Ui::new();
    u.commit(json!([["style", 9, {"size": {"width": 140, "height": 46}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"onPress": true, "autoFocus": true, "style": 9}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "one"}],
        ["create", 11, "Box", null], ["create", 12, "Pressable", {"onPress": true, "style": 9}],
        ["create", 13, "Pressable", {"onPress": true, "autoFocus": true, "style": 9}],
        ["insert", 11, 12, 0], ["insert", 11, 13, 0], ["mount", 11, "pause", {"id": "two"}]]));
    let frame = |page: &str, visit: Option<u64>| Input {
        flags: flag::HOSTED,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 700.0],
            mod_id: "test".into(),
            surface: 3,
            pause_page: Some(crate::ops::slot_hash("", page)),
            pause_input_page: visit,
            ..Host::default()
        }),
        dt: 0.016,
        ..Input::default()
    };
    for _ in 0..3 {
        u.tick(&frame("one", Some(7)));
    }
    assert_eq!(u.core.focused().1, Some((1, 2)));
    for _ in 0..3 {
        u.tick(&frame("two", None));
        assert!(![Some((1, 12)), Some((1, 13))].contains(&u.core.focused().1), "{:?}", u.core.focused());
    }
    for _ in 0..2 {
        u.tick(&frame("two", Some(8)));
    }
    assert_eq!(u.core.focused().1, Some((1, 13)));
}

/// The same in the second of two tabs, the first one's panel a page by a name: a panel not shown is no page of the mod's
/// that is still there.
#[test]
fn back_to_a_page_in_a_mods_second_tab_shows_it_where_it_was() {
    let mut first = vec![
        json!(["create", 60, "Tabs", {"titles": ["One", "Two"], "selected": 1, "style": 1}]),
        json!(["insert", 1, 60, 0]),
    ];
    first.extend(ModPage::named(61, Some("one"), 150..155));
    first.extend([
        json!(["insert", 60, 61, 0]),
        json!(["create", 62, "Box", {"style": 1}]),
        json!(["insert", 60, 62, 0]),
    ]);
    first.extend(ModPage::named(90, Some("first"), 100..130));
    first.push(json!(["insert", 62, 90, 0]));
    let (mut m, at) = ModPage::far_down(first, 60.0);
    let mut open = vec![json!(["remove", 90])];
    open.extend(ModPage::named(91, Some("sub"), 200..205));
    open.push(json!(["insert", 62, 91, 0]));
    m.turn(open);
    m.still();
    assert!(m.menu() < at - 100.0);
    let mut back = vec![json!(["remove", 91])];
    back.extend(ModPage::named(92, Some("first"), 300..330));
    back.push(json!(["insert", 62, 92, 0]));
    m.turn(back);
    assert_eq!(m.focus(), Some((3, 325)));
    assert!((m.menu() - at).abs() < 0.01 && m.whole((3, 325)), "{} of {at}", m.menu());
}

/// Back at once from a sub-page, its first row still scrolling into view: the page is where it was, and stays.
#[test]
fn back_to_a_mods_page_stops_the_sub_pages_scrolling() {
    let (mut m, at) = ModPage::far_down(ModPage::named(90, Some("first"), 100..130), 60.0);
    let mut open = vec![json!(["remove", 90])];
    open.extend(ModPage::named(91, Some("sub"), 200..240));
    m.turn(open);
    m.input(0, vec![], 0.016);
    assert!(m.u.core.widgets.easing.contains_key(&MENU) && m.menu() > 200.0, "on its way up: {}", m.menu());
    let mut back = vec![json!(["remove", 91])];
    back.extend(ModPage::named(92, Some("first"), 300..330));
    m.turn(back);
    for frame in 0..30 {
        assert!((m.menu() - at).abs() < 0.01, "frame {frame}: {} of {at}", m.menu());
        m.input(0, vec![], 0.016);
    }
}

/// The row that opened the sub-page in a part of the page with a name of its own: the page is put back for it too.
#[test]
fn back_to_a_row_in_a_named_part_of_a_mods_page_shows_the_page_where_it_was() {
    let page = |id: u32, rows: u32| {
        let mut ops = ModPage::named(id, Some("first"), rows..rows + 30);
        ops.extend(ModPage::named(id + 5, Some("part"), rows + 40..rows + 45));
        ops.push(json!(["insert", id, id + 5, 0]));
        ops
    };
    let mut m = ModPage::new(page(80, 100));
    m.u.core.set_focus(Some((3, 142)));
    m.press(navb::DOWN);
    m.still();
    let at = m.menu();
    assert!(m.focus() == Some((3, 143)) && at > 600.0);
    let mut open = vec![json!(["remove", 80])];
    open.extend(ModPage::named(91, Some("sub"), 200..205));
    m.turn(open);
    m.still();
    let mut back = vec![json!(["remove", 91])];
    back.extend(page(90, 300));
    m.turn(back);
    assert_eq!((m.focus(), m.menu()), (Some((3, 343)), at));
}

/// A mod's page that changed while its sub-page was open: with the keys and the pad the row that has the focus is in view
/// from the first frame, wherever it is now, since Confirm presses it.
#[test]
fn back_to_a_mods_page_that_changed_shows_the_row_with_the_focus() {
    // (rows more over the one that opened the sub-page; and rows fewer, so the page is not as long as it was scrolled)
    for (over, rows) in [(20, 300..330), (0, 320..326)] {
        let (mut m, _) = ModPage::far_down(ModPage::named(90, Some("first"), 100..130), 60.0);
        let mut open = vec![json!(["remove", 90])];
        open.extend(ModPage::named(91, Some("sub"), 200..205));
        m.turn(open);
        m.still();
        let mut back = vec![json!(["remove", 91])];
        back.extend(ModPage::rows(1, 400..400 + over));
        back.extend(ModPage::named(92, Some("first"), rows));
        m.turn(back);
        assert_eq!(m.focus(), Some((3, 325)));
        assert!(m.whole((3, 325)), "{over} rows over it: {} px of it out of view", m.hidden((3, 325)));
        let at = m.menu();
        m.still();
        assert!((m.menu() - at).abs() < 0.01, "at rest from the first frame");
    }
}

/// A row taller than the menu's view cannot show whole: a page come back to is not moved for it.
#[test]
fn back_to_a_row_taller_than_the_view_leaves_the_page_where_it_was() {
    let tall = || json!(["style", 5, {"size": {"height": 1500}, "flexShrink": 0}]);
    let page = |id: u32, row: u32| {
        let mut ops = ModPage::named(id, Some("first"), row..row + 1);
        ops.push(json!(["set", row, {"style": 5}]));
        ops
    };
    let mut first = vec![tall()];
    first.extend(page(90, 100));
    let mut m = ModPage::new(first);
    m.u.core.set_focus(Some(ModPage::SWITCH));
    assert_eq!(m.settled(navb::DOWN), 100);
    m.u.core.ease_scroll(MENU, 700.0);
    m.still();
    let mut open = vec![json!(["remove", 90])];
    open.extend(ModPage::named(91, Some("sub"), 200..205));
    m.turn(open);
    m.still();
    let mut back = vec![json!(["remove", 91])];
    back.extend(page(92, 300));
    m.turn(back);
    assert_eq!((m.focus(), m.menu()), (Some((3, 300)), 700.0));
}

/// With the pointer a mod's page come back to stays where the wheel left it, though the row focused last is out of view
/// there; a row that asks for the focus is shown.
#[test]
fn back_to_a_mods_page_with_the_pointer_keeps_its_place() {
    for asks in [false, true] {
        let (mut m, _) = ModPage::far_down(ModPage::named(90, Some("first"), 100..130), 0.0);
        m.point([400.0, 400.0], 0, 0);
        m.point([402.0, 402.0], 0, 0);
        assert!(m.u.core.pointer_mode());
        m.u.core.ease_scroll(MENU, 150.0);
        m.still();
        assert!(m.hidden((3, 125)) > 25.0, "out of view");
        let mut open = vec![json!(["remove", 90])];
        open.extend(ModPage::named(91, Some("sub"), 200..205));
        m.turn(open);
        m.still();
        let mut back = vec![json!(["remove", 91])];
        back.extend(ModPage::named(92, Some("first"), 300..330));
        if asks {
            back.push(json!(["set", 327, {"autoFocus": true}]));
        }
        m.turn(back);
        assert!(m.u.core.pointer_mode());
        if asks {
            assert_eq!(m.focus(), Some((3, 327)));
            assert!(m.whole((3, 327)), "the row that asks");
        } else {
            assert_eq!((m.focus(), m.menu()), (Some((3, 325)), 150.0));
        }
    }
}

/// A list by a name of its own inside a mod's page that turns, the page the same: the menu does not scroll for it.
#[test]
fn a_named_list_in_a_mods_page_does_not_move_the_menu() {
    let list = |id: u32, name: &str, rows: std::ops::Range<u32>| {
        let mut ops = vec![json!(["create", id, "Scroll", {"style": 5, "page": name}]), json!(["insert", 90, id, 0])];
        ops.extend(ModPage::rows(id, rows));
        ops
    };
    let mut first = vec![json!(["style", 5, {"size": {"height": 120}, "flexShrink": 0, "flexDirection": "column"}])];
    first.extend(ModPage::named(90, Some("first"), 100..130));
    first.extend(list(70, "one", 700..710));
    let (mut m, _) = ModPage::far_down(first, 0.0);
    let to_two = |m: &mut ModPage| {
        let mut ops = vec![json!(["remove", 70])];
        ops.extend(list(71, "two", 720..730));
        m.turn(ops);
    };
    to_two(&mut m);
    m.u.core.set_focus(Some((3, 110)));
    m.still();
    let at = m.menu();
    let mut ops = vec![json!(["remove", 71])];
    ops.extend(list(72, "one", 740..750));
    m.turn(ops);
    m.still();
    assert_eq!((m.focus(), m.menu()), (Some((3, 110)), at));
    // (nor does the turn cut short what scrolls, the row in view all the while)
    m.u.core.ease_scroll(MENU, at + 40.0);
    m.input(0, vec![], 0.016);
    let mut ops = vec![json!(["remove", 72])];
    ops.extend(list(73, "two", 760..770));
    m.turn(ops);
    assert!(m.menu() < at + 38.0, "still on its way: {} from {at}", m.menu());
    m.still();
    assert!((m.menu() - at - 40.0).abs() < 0.01 && m.whole((3, 110)));
}

/// A mod's page left for the Mods tab's own and opened again, in a slot made anew, which takes the frame more passes, is
/// where it was from the first frame, with the pointer; with the keys the row with the focus shows, at rest from then on.
#[test]
fn a_mods_page_opened_again_from_the_tab_is_where_it_was() {
    for pointer in [true, false] {
        let (mut m, at) = ModPage::far_down(ModPage::named(90, Some("first"), 100..130), 60.0);
        // (the tab's pages by their names, as the Mods tab has them: one named anew starts at its top)
        m.turn_tab(json!([["set", 1, {"style": 1, "page": "a mod"}]]));
        m.u.core.ease_scroll(MENU, at);
        m.still();
        assert!((m.menu() - at).abs() < 0.01);
        if pointer {
            m.point([400.0, 400.0], 0, 0);
            m.point([402.0, 402.0], 0, 0);
        }
        m.list();
        m.still();
        assert!(m.menu() < 1.0, "the list is a view high");
        m.open();
        // (the keys' focus is the tab's own first row)
        let menu = m.menu();
        if pointer {
            assert!((menu - at).abs() < 0.01, "{menu} of {at} in the first frame");
        } else {
            let row = m.focus().expect("a focus");
            assert!(m.whole(row), "{row:?} shows in the first frame");
        }
        m.still();
        assert!((m.menu() - menu).abs() < 0.01, "at rest from the first frame");
    }
}

/// A mod's page shown again with the focus not in it, as the section round it opens, does not move the menu under the
/// title pressed, with the pointer or with the keys.
#[test]
fn a_section_opened_round_a_mods_page_does_not_move_the_menu() {
    for pointer in [true, false] {
        let mut m = ModPage::new(ModPage::named(90, Some("first"), 100..130));
        // (the section's title over the page: the tab's switch; what is under it is longer than the view)
        m.turn_tab(
            json!([["style", 5, {"size": {"height": 1200}, "flexShrink": 0}], ["create", 25, "Box", {"style": 5}],
            ["insert", 1, 25, 0]]),
        );
        m.u.core.set_focus(Some(ModPage::SWITCH));
        m.press(navb::RIGHT);
        if pointer {
            m.point([400.0, 400.0], 0, 0);
            m.point([402.0, 402.0], 0, 0);
        }
        for (menu, slot) in [(90.0, None), (40.0, Some(14))] {
            m.u.core.ease_scroll(MENU, menu);
            m.still();
            m.turn_tab(slot.map_or(
                json!([["remove", 12]]),
                |id| json!([["create", id, "Slot", {"of": "me/page"}], ["insert", 21, id, 0]]),
            ));
            m.still();
            assert_eq!((m.focus(), m.menu()), (Some(ModPage::SWITCH), menu), "opened: {}", slot.is_some());
        }
    }
}

/// A tab bar over named pages in a mod's page: Left and Right on it change the page and leave the bar where it is, though
/// the menu was elsewhere at each page.
#[test]
fn a_tab_bar_over_a_mods_pages_stays_where_it_is() {
    let mut page = vec![
        json!(["create", 60, "Tabs", {"titles": ["One", "Two"], "style": 1, "onChange": true}]),
        json!(["insert", 1, 60, 0]),
    ];
    for (id, name, rows) in [(61, "one", 100..130), (62, "two", 200..230)] {
        page.extend(ModPage::named(id, Some(name), rows));
        page.push(json!(["insert", 60, id, 0]));
    }
    let mut m = ModPage::new(page);
    // (each page left with the menu elsewhere)
    for (nav, menu) in [(navb::RIGHT, 30.0), (navb::LEFT, 90.0), (navb::RIGHT, 60.0), (navb::LEFT, 10.0)] {
        m.u.core.set_focus(Some((3, 60)));
        m.press(0);
        m.u.core.ease_scroll(MENU, menu);
        m.still();
        m.press(nav);
        m.still();
        let shown = [(3, 100), (3, 200)].map(|k| m.u.core.layout_of(k.0, k.1).is_some());
        assert_eq!(shown, [nav == navb::LEFT, nav == navb::RIGHT], "the other page");
        assert_eq!((m.focus(), m.menu()), (Some((3, 60)), menu), "the bar with the focus stays");
    }
}

/// #4481: Back from a row of another mod's, in a slot of a mod's sub-page in the Mods tab, goes up from the sub-page, not
/// out of the mod; the other mod's own Back goes first, and one of the sub-page's that is disabled leaves it to the tab's.
#[test]
fn back_from_another_mods_rows_on_a_sub_page_goes_up_from_it() {
    let back = |disabled: bool| json!({"onPress": true, "disabled": disabled, "style": 2, "focusKey": "@back"});
    for (disabled, theirs, to) in
        [(false, false, (3, 20)), (false, true, (4, 11)), (true, false, ModPage::TAB_BACK), (true, true, (4, 11))]
    {
        let mut page = vec![json!(["create", 20, "Pressable", back(disabled)]), json!(["insert", 1, 20, 0])];
        page.extend(ModPage::rows(1, 100..103));
        page.extend([json!(["create", 30, "Slot", {"name": "inner"}]), json!(["insert", 1, 30, 0])]);
        let mut m = ModPage::new(page);
        let mut other =
            vec![json!(["style", 2, {"size": {"width": 200, "height": 30}}]), json!(["create", 1, "Box", null])];
        other.extend(ModPage::rows(1, [10]));
        if theirs {
            other.extend([json!(["create", 11, "Pressable", back(false)]), json!(["insert", 1, 11, 0])]);
        }
        let hash = format!("{:x}", crate::ops::slot_hash("me/page", "inner"));
        other.push(json!(["mount", 1, "slot", {"hash": hash}]));
        ModPage::mount(&mut m.u, &mut Shadow::default(), 4, "other/page", Value::Array(other));
        for _ in 0..4 {
            m.press(0);
        }
        m.u.core.set_focus(Some((4, 10)));
        assert_eq!(m.back(), Some(to), "the sub-page's Back disabled {disabled}, the other mod's own {theirs}");
    }
}

/// The page Back goes up from is the one the focus is in, not another page of the same mod's: a mod fills a slot of its own.
#[test]
fn back_tells_two_pages_of_one_mod_apart() {
    let mut u = Ui::new();
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let back = json!({"onPress": true, "focusKey": "@back", "style": 1});
    u.commit(json!([["style", 1, {"size": {"width": 200, "height": 50}}], ["create", 1, "Box", null],
        ["create", 2, "Pressable", back], ["create", 3, "Slot", {"name": "body"}], ["insert", 1, 2, 0],
        ["insert", 1, 3, 0], ["mount", 1, "settings", null],
        ["create", 10, "Box", null], ["create", 11, "Pressable", back], ["insert", 10, 11, 0],
        ["mount", 10, "slot", {"hash": hash}]]));
    let host =
        Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, density: 1.0, ..Host::default() };
    let input = Input { flags: flag::MENU_OPEN | flag::HOSTED, host: Some(host), ..Input::default() };
    for _ in 0..4 {
        u.tick(&input);
    }
    for id in [11, 2] {
        u.core.set_focus(Some((1, id)));
        u.core.take_events();
        u.tick(&Input { nav: navb::BACK, ..input.clone() });
        let pressed: Vec<u32> = u.core.take_events().iter().filter(|e| e.kind == Ev::Press).map(|e| e.node).collect();
        assert_eq!(pressed, [id]);
    }
}

/// #4493: a mod's sub-page left open two slots deep: its Back (90), a long note that hears its size (91), and two rows.
fn sub_page() -> Vec<Value> {
    let mut b = vec![
        json!(["create", 90, "Pressable", {"onPress": true, "style": 2, "focusKey": "@back"}]),
        json!(["create", 91, "Text", {"onLayout": true}]),
        json!(["text", 91, "a long note of the mod's ".repeat(40)]),
        json!(["insert", 1, 90, 0]),
        json!(["insert", 1, 91, 0]),
    ];
    b.extend(ModPage::rows(1, 100..102));
    b
}

/// A menu of two tabs: the Mods tab's Slot, a panel itself (`bare`) or in a Box as the menu's own, and two rows (20, 21).
fn two_tabs(bare: bool) -> Value {
    let whole = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
    let row = json!({"size": {"height": 50}, "flexShrink": 0});
    let mut b = vec![
        json!(["style", 1, whole]),
        json!(["style", 2, row]),
        json!(["create", 1, "Box", {"style": 1}]),
        json!(["create", 6, "Tabs", {"titles": ["Mods", "Own"], "style": 1, "onChange": true}]),
        json!(["create", 7, "Box", {"style": 1}]),
        json!(["create", 8, "Box", {"style": 1}]),
        json!(["create", 3, "Slot", {"name": "body", "onLayout": true}]),
        json!(["insert", if bare { 6 } else { 7 }, 3, 0]),
    ];
    if !bare {
        b.push(json!(["insert", 6, 7, 0]));
    }
    b.extend([json!(["insert", 6, 8, 0]), json!(["insert", 1, 6, 0])]);
    b.extend(ModPage::rows(8, 20..22));
    b.push(json!(["mount", 1, "settings", null]));
    Value::Array(b)
}

/// The mod's page `m` shows as it did before its slot was hidden: its note `size`, its row with the focus, and Back its
/// own.
fn shown_as_before(m: &mut ModPage, size: [f32; 2]) {
    assert_eq!(note(m), size, "laid out as it was");
    assert_eq!((m.focus(), m.u.core.lit), (Some((3, 100)), Some((3, 100))), "at the row it was left at");
    assert_eq!(m.back(), Some((3, 90)), "its Back is reached again");
}

/// The size of [`sub_page`]'s note.
fn note(m: &ModPage) -> [f32; 2] {
    let r = m.u.core.layout_of(3, 91).expect("the note");
    [r[2], r[3]]
}

/// #4493: what the menu hides with its slot is not there at any depth, a mod's page in the Mods tab as that tab itself:
/// Back is the menu's and Confirm presses nothing of it, and it is laid out in no place of no width meanwhile (its note
/// wrapped at every letter, taller than a style may be: the mod was stopped). Shown again it is as it was.
#[test]
fn a_mods_page_in_a_slot_the_menu_hides_is_not_there() {
    let mut m = ModPage::new(sub_page());
    m.u.core.set_focus(Some((3, 100)));
    m.still();
    let (size, tall) = (note(&m), m.u.core.slot_size.clone());
    m.events();
    let _ = m.u.core.output();
    m.turn_menu(json!([["style", 70, {"display": "none"}], ["set", 3, {"style": 70}]]));
    m.frames();
    let sizes: Vec<Payload> = m.events().into_iter().filter(|e| e.kind == Ev::Layout).map(|e| e.payload).collect();
    assert_eq!(sizes, [], "no size of the hidden page's is told");
    assert_eq!(m.u.core.slot_size, tall, "nor was it laid out to another");
    assert!(!m.u.core.hits_of((1, 1)).iter().any(|h| h.serial != 1), "none of its controls");
    assert_eq!(m.back(), None, "Back presses nothing hidden");
    assert!(m.u.core.output().flags & out::BACK != 0, "the menu goes back");
    m.press(navb::CONFIRM);
    assert!(!m.events().iter().any(|e| e.kind == Ev::Press), "Confirm presses nothing hidden");
    m.turn_menu(json!([["set", 3, {"style": null}]]));
    shown_as_before(&mut m, size);
}

/// The page is changed while it is hidden, and laid out as wide as it shows again, in that frame.
#[test]
fn a_mods_page_changed_while_the_menu_hides_it_is_right_as_it_shows_again() {
    let mut m = ModPage::new(sub_page());
    let was = note(&m);
    m.events();
    m.turn_menu(json!([["style", 70, {"display": "none"}], ["set", 3, {"style": 70}]]));
    m.turn(vec![json!(["text", 91, "short"])]);
    m.turn_tab(json!([["set", 11, {"focusKey": "@switch2"}]]));
    assert!(!m.events().iter().any(|e| e.kind == Ev::Layout));
    m.turn_menu(json!([["set", 3, {"style": null}]]));
    let now = note(&m);
    assert!(now[0] == was[0] && now[1] < was[1], "{now:?} of {was:?}");
}

/// The menu asks a question in place of the slot: its button takes the focus from the hidden page's row, lit in the first
/// frame, and Confirm presses it. The menu scrolled meanwhile stays there as the slot shows again, the focus its own.
#[test]
fn a_question_over_a_mods_page_has_the_focus_and_the_wheels_place_is_kept() {
    let mut m = ModPage::new(ModPage::named(90, Some("first"), 100..130));
    m.u.core.set_focus(Some((3, 124)));
    assert_eq!(m.settled(navb::DOWN), 125);
    m.events();
    m.turn_menu(json!([["style", 70, {"display": "none"}], ["style", 71, {"size": {"height": 50}, "flexShrink": 0}],
        ["style", 72, {"size": {"height": 2500}, "flexShrink": 0}], ["create", 30, "Pressable", {"onPress": true, "style": 71}],
        ["create", 31, "Box", {"style": 72}], ["insert", 2, 30, 0], ["insert", 2, 31, 0], ["set", 3, {"style": 70}]]));
    assert_eq!((m.focus(), m.u.core.lit), (Some((1, 30)), Some((1, 30))), "in the first frame");
    m.events();
    m.press(navb::CONFIRM);
    let pressed: Vec<Key> = m.events().iter().filter(|e| e.kind == Ev::Press).map(|e| (e.mod_serial, e.node)).collect();
    assert_eq!(pressed, [(1, 30)]);
    m.u.core.ease_scroll(MENU, 300.0);
    m.still();
    m.turn_menu(json!([["set", 3, {"style": null}]]));
    m.still();
    assert_eq!((m.focus(), m.menu()), (Some((1, 30)), 300.0), "not turned to the page's place");
}

/// The menu's tab keys go from a mod's page to a tab of the menu's own rows: the first of them has the focus, lit in the
/// frame that shows it, and the page is gone, its slot in a Box or a panel itself. The tab come back to has it as it was.
#[test]
fn the_tab_keys_leave_a_mods_page_for_the_next_tabs_first_row() {
    for bare in [false, true] {
        let mut m = ModPage::in_menu(two_tabs(bare), sub_page());
        m.press(navb::TAB_NEXT);
        m.press(navb::TAB_PREV);
        m.u.core.set_focus(Some((3, 100)));
        m.still();
        let size = note(&m);
        m.events();
        m.input(navb::TAB_NEXT, vec![], 0.016);
        assert_eq!((m.focus(), m.u.core.lit), (Some((1, 20)), Some((1, 20))), "bare {bare}: in the first frame");
        m.frames();
        assert!(
            !m.events().iter().any(|e| e.kind == Ev::Layout),
            "bare {bare}: no size of the hidden page's or slot's"
        );
        let mut hidden = m.u.core.hits_of((1, 1));
        hidden.retain(|h| h.serial != 1);
        assert!(hidden.is_empty(), "bare {bare}: none of its controls");
        let _ = m.u.core.output();
        assert_eq!(m.back(), None, "bare {bare}");
        assert!(m.u.core.output().flags & out::BACK != 0, "bare {bare}: Back is the menu's");
        assert_eq!(m.walk(navb::DOWN, 3), [(1, 21); 3], "bare {bare}: Down stays in the tab");
        m.input(navb::TAB_PREV, vec![], 0.016);
        shown_as_before(&mut m, size);
    }
}

/// A question in place of the slot starts at the button that asks for the focus, though it is not the first; answered and
/// gone, the mod's page is where it was with the focus on the row it was left at, in that frame, though no name or key
/// tells them (`named` false) and the menu has a control of its own over it.
#[test]
fn a_question_answered_gives_a_mods_page_its_row_back() {
    for named in [true, false] {
        let mut page = ModPage::named(90, named.then_some("first"), 100..130);
        if !named {
            page.extend((100..130).map(|r| json!(["set", r, {"focusKey": null}])));
        }
        let mut m = ModPage::new(page);
        m.turn_menu(
            json!([["style", 70, {"display": "none"}], ["style", 71, {"size": {"height": 50}, "flexShrink": 0}],
            ["create", 40, "Pressable", {"onPress": true, "style": 71}], ["insert", 2, 40, 0]]),
        );
        m.u.core.set_focus(Some((3, 124)));
        assert_eq!(m.settled(navb::DOWN), 125);
        let at = m.menu();
        m.turn_menu(json!([["set", 40, {"style": 70}], ["set", 3, {"style": 70}],
            ["create", 30, "Pressable", {"onPress": true, "style": 71}],
            ["create", 31, "Pressable", {"onPress": true, "style": 71, "autoFocus": true}],
            ["insert", 1, 30, 0], ["insert", 1, 31, 0]]));
        assert_eq!(m.focus(), Some((1, 31)), "named {named}: the question's default");
        m.frames();
        m.turn_menu(json!([["remove", 30], ["remove", 31], ["set", 40, {"style": 71}], ["set", 3, {"style": null}]]));
        assert_eq!((m.focus(), m.u.core.lit), (Some((3, 125)), Some((3, 125))), "named {named}: in the first frame");
        assert!(m.whole((3, 125)), "named {named}: on screen in it");
        m.still();
        assert!(!named || m.menu() == at, "named {named}: scrolled as it was");
    }
}

/// The row a mod's page was left at is come back to once: left later from the menu's own row over it, the tab starts at
/// that one again.
#[test]
fn a_tab_left_from_the_menus_own_row_does_not_come_back_to_a_mods() {
    let mut m = ModPage::in_menu(two_tabs(false), sub_page());
    m.turn_menu(json!([["create", 22, "Pressable", {"onPress": true, "style": 2}], ["insert", 7, 22, 3]]));
    for (left, back) in [((3, 100), (3, 100)), ((1, 22), (1, 22))] {
        m.u.core.set_focus(Some(left));
        m.press(navb::TAB_NEXT);
        assert_eq!(m.focus(), Some((1, 20)));
        m.press(navb::TAB_PREV);
        assert_eq!(m.focus(), Some(back));
    }
}

/// The slot shows again in one frame and the question goes in the next: the row the mod's page has the focus on again is
/// on screen, though the menu shows its top.
#[test]
fn a_mods_page_shown_before_its_question_goes_has_its_row_on_screen() {
    let mut m = ModPage::new(ModPage::rows(1, 100..130));
    m.u.core.set_focus(Some((3, 124)));
    assert_eq!(m.settled(navb::DOWN), 125);
    m.turn_menu(json!([["style", 70, {"display": "none"}], ["style", 71, {"size": {"height": 50}, "flexShrink": 0}],
        ["create", 30, "Pressable", {"onPress": true, "style": 71}], ["insert", 1, 30, 0], ["set", 3, {"style": 70}]]));
    assert_eq!(m.focus(), Some((1, 30)));
    m.turn_menu(json!([["set", 3, {"style": null}]]));
    assert_eq!(m.focus(), Some((1, 30)), "the question is still there");
    m.turn_menu(json!([["remove", 30]]));
    assert_eq!(m.focus(), Some((3, 125)));
    assert!(m.whole((3, 125)), "on screen in the first frame");
}

/// The menu's search ends over a mod's page: the focus, which was not on it as it was hidden, goes to the menu's own first
/// control, not to the row the page had once, so the control the search led to takes it as it shows (`autoFocus`).
#[test]
fn a_search_that_ends_over_a_mods_page_leaves_the_focus_to_its_result() {
    let mut m = ModPage::new(ModPage::named(90, Some("first"), 100..130));
    m.turn_menu(json!([["style", 70, {"display": "none"}], ["style", 71, {"size": {"height": 50}, "flexShrink": 0}],
        ["create", 40, "Pressable", {"onPress": true, "style": 71}], ["insert", 2, 40, 0]]));
    m.u.core.set_focus(Some((3, 124)));
    assert_eq!(m.settled(navb::DOWN), 125);
    m.u.core.set_focus(Some((1, 40)));
    m.turn_menu(json!([["set", 3, {"style": 70}], ["create", 30, "Pressable", {"onPress": true, "style": 71}],
        ["insert", 2, 30, 0]]));
    m.u.core.set_focus(Some((1, 30)));
    m.press(0);
    m.turn_menu(json!([["remove", 30], ["set", 3, {"style": null}]]));
    assert_eq!(m.focus(), Some((1, 40)));
    m.turn_tab(json!([["create", 14, "Pressable", {"onPress": true, "autoFocus": true, "style": 2}],
        ["insert", 1, 14, 0]]));
    assert_eq!(m.focus(), Some((2, 14)));
}

/// The same from another tab, the mod's page left by the tab keys: it still shows as the Mods tab comes, the page of the
/// result a few frames later. The result takes the focus, whichever row that page had before.
#[test]
fn a_search_from_another_tab_ends_at_its_result_in_the_mods_tab() {
    for before in [false, true] {
        let mut m = ModPage::in_menu(two_tabs(false), sub_page());
        if before {
            m.turn_tab(json!([["set", 1, {"page": "the result's"}]]));
            m.u.core.set_focus(Some(ModPage::SWITCH));
            m.press(0);
        }
        m.turn_tab(json!([["set", 1, {"page": "the mod's"}]]));
        m.u.core.set_focus(Some((3, 100)));
        m.press(navb::TAB_NEXT);
        assert_eq!(m.focus(), Some((1, 20)));
        m.turn_menu(json!([["create", 30, "Pressable", {"onPress": true, "style": 2}], ["insert", 8, 30, 0]]));
        m.u.core.set_focus(Some((1, 30)));
        m.press(0);
        m.turn_menu(json!([["remove", 30],
            ["set", 6, {"titles": ["Mods", "Own"], "style": 1, "onChange": true, "selected": 0}]]));
        m.press(0);
        assert!(m.u.core.hit((3, 100)).is_some(), "before {before}: the mod's page shows");
        m.turn_tab(json!([["style", 70, {"display": "none"}], ["set", 20, {"style": 70}],
            ["set", 1, {"page": "the result's"}],
            ["create", 14, "Pressable", {"onPress": true, "autoFocus": true, "style": 2}], ["insert", 1, 14, 0]]));
        assert_eq!((m.focus(), m.u.core.lit), (Some((2, 14)), Some((2, 14))), "before {before}");
    }
}

/// The menu hides the slot with the focus in it: another mod's button that asks for the focus does not get it.
#[test]
fn another_mods_button_does_not_pull_the_focus_as_the_menu_hides_a_slot() {
    let mut m = ModPage::new(sub_page());
    m.turn_menu(json!([["style", 70, {"display": "none"}], ["style", 71, {"size": {"height": 50}, "flexShrink": 0}],
        ["create", 40, "Pressable", {"onPress": true, "style": 71}], ["insert", 2, 40, 0],
        ["create", 41, "Slot", {"name": "more"}], ["insert", 2, 41, 0]]));
    let hash = format!("{:x}", crate::ops::slot_hash("test", "more"));
    let pull = json!([["style", 1, {"size": {"width": 200, "height": 50}}], ["create", 1, "Box", null],
        ["create", 2, "Pressable", {"onPress": true, "autoFocus": true, "style": 1}], ["insert", 1, 2, 0],
        ["mount", 1, "slot", {"hash": hash}]]);
    ModPage::mount(&mut m.u, &mut Shadow::default(), 4, "me/other", pull);
    m.frames();
    m.u.core.set_focus(Some((3, 100)));
    m.turn_menu(json!([["set", 3, {"style": 70}]]));
    assert_eq!(m.focus(), Some((1, 40)));
}

/// What the mouse holds of a mod's page ends in the frame that hides it: let go there, or once the page is back, a slider
/// tells no change and shows its mod's value again, and a button is not pressed.
#[test]
fn what_the_mouse_holds_of_a_mods_page_ends_as_the_menu_hides_it() {
    let slider =
        json!({"style": 2, "min": 0, "max": 10, "step": 1, "value": 5, "onChange": true, "commitOnRelease": true});
    for (kind, props) in [("Slider", slider), ("Pressable", json!({"style": 2, "onPress": true}))] {
        for back in [false, true] {
            let mut m = ModPage::new(vec![json!(["create", 92, kind, props]), json!(["insert", 1, 92, 0])]);
            let r = m.u.core.hit((3, 92)).expect("shown").rect;
            let y = (r[1] + r[3]) * 0.5;
            let p = [r[2] - 4.0, y];
            m.point([(r[0] + r[2]) * 0.5, y], button::LEFT, 0);
            m.held(p);
            assert_eq!(m.u.core.widgets.pending.len(), usize::from(kind == "Slider"));
            m.events();
            m.u.commit(json!([["style", 70, {"display": "none"}], ["set", 3, {"style": 70}]]));
            m.held(p);
            assert!(m.u.core.widgets.pending.is_empty() && m.u.core.widgets.drag.is_none(), "{kind}: held no more");
            if back {
                m.u.commit(json!([["set", 3, {"style": null}]]));
                m.held(p);
            }
            m.point(p, 0, button::LEFT);
            let heard = m.events();
            assert!(!heard.iter().any(|e| matches!(e.kind, Ev::Change | Ev::Press)), "{kind}, {back}: {heard:?}");
        }
    }
}

/// So do an open dropdown and a row held with the keys: the game is told of no dropdown, the mod that the row is let go,
/// at its place.
#[test]
fn a_dropdown_and_a_held_row_of_a_mods_page_end_as_the_menu_hides_it() {
    let hide = json!([["style", 70, {"display": "none"}], ["set", 3, {"style": 70}]]);
    let options = json!({"style": 2, "options": ["a", "b", "c"], "value": 0, "onChange": true});
    let mut m = ModPage::new(vec![json!(["create", 92, "Choice", options]), json!(["insert", 1, 92, 0])]);
    m.u.core.set_focus(Some((3, 92)));
    m.press(navb::CONFIRM);
    assert_ne!(m.u.core.output().flags & out::DROPDOWN, 0, "open");
    m.turn_menu(hide.clone());
    assert_eq!(m.u.core.output().flags & out::DROPDOWN, 0, "shut");

    let mut page = vec![json!(["create", 92, "Box", {"style": 1, "onReorder": true, "onGrab": true}])];
    page.push(json!(["insert", 1, 92, 0]));
    page.extend(ModPage::rows(92, 100..103));
    let mut m = ModPage::new(page);
    m.u.core.set_focus(Some((3, 100)));
    let flags = flag::MENU_OPEN | flag::HOSTED | flag::PAD;
    let host = Some(ModPage::host());
    m.u.tick(&Input { flags, nav: navb::COMPACT, dt: 0.016, host, ..Input::default() });
    m.press(navb::DOWN);
    assert!(m.u.core.reorder_held().is_some_and(|r| r.from != r.to), "held, a place down");
    m.events();
    m.turn_menu(hide);
    assert!(m.u.core.reorder_held().is_none(), "let go");
    let heard = m.events();
    assert!(!heard.iter().any(|e| e.kind == Ev::Reorder), "where it was: {heard:?}");
    let grabs = heard.iter().filter(|e| e.kind == Ev::Grab && matches!(e.payload, Payload::Number(n) if n < 0.0));
    assert_eq!(grabs.count(), 1, "its mod hears it: {heard:?}");
}

/// A List has the focus again too, though a button is before it.
#[test]
fn a_list_of_a_mods_page_has_the_focus_again() {
    let page = vec![
        json!(["create", 92, "Pressable", {"onPress": true, "style": 2}]),
        json!(["create", 93, "List", {"style": 2, "count": 2, "itemSize": 25, "selected": 0, "onChange": true}]),
        json!(["insert", 1, 92, 0]),
        json!(["insert", 1, 93, 0]),
    ];
    let mut m = ModPage::in_menu(two_tabs(false), page);
    m.u.core.set_focus(Some((3, 93)));
    m.press(navb::TAB_NEXT);
    assert_eq!(m.focus(), Some((1, 20)));
    m.press(navb::TAB_PREV);
    assert_eq!(m.focus(), Some((3, 93)));
    // (its rows gone meanwhile, or disabled: nothing in it to come back to)
    for props in [json!({"count": 0}), json!({"count": 2, "disabled": true})] {
        m.u.core.set_focus(Some((3, 93)));
        m.press(navb::TAB_NEXT);
        let mut list = json!({"style": 2, "itemSize": 25, "selected": 0, "onChange": true});
        list.as_object_mut().expect("props").extend(props.as_object().expect("props").clone());
        ModPage::mount(&mut m.u, &mut m.page, 3, "me/page", json!([["set", 93, list]]));
        m.press(navb::TAB_PREV);
        assert_ne!(m.focus(), Some((3, 93)), "{props}");
        let had = json!({"style": 2, "count": 2, "itemSize": 25, "selected": 0, "onChange": true});
        ModPage::mount(&mut m.u, &mut m.page, 3, "me/page", json!([["set", 93, had]]));
        m.press(0);
    }
}

/// A field typed into, or a Keybind that listens, takes the keys no more once its page is hidden with the menu's slot.
#[test]
fn a_field_of_a_mods_page_the_menu_hides_takes_no_keys() {
    for (kind, takes) in [("TextInput", out::TEXT), ("Keybind", out::LISTENS)] {
        let mut m = ModPage::new(vec![
            json!(["create", 92, kind, {"onChange": true, "style": 2}]),
            json!(["insert", 1, 92, 0]),
        ]);
        m.u.core.set_focus(Some((3, 92)));
        m.press(navb::CONFIRM);
        assert_ne!(m.u.core.output().flags & takes, 0, "{kind}: it takes the keys");
        m.turn_menu(json!([["style", 70, {"display": "none"}], ["set", 3, {"style": 70}]]));
        assert_eq!(m.u.core.output().flags & takes, 0, "{kind}: not any more, from the frame that hides it");
        m.events();
        m.input(0, vec![b'K'.into()], 0.016);
        assert!(!m.events().iter().any(|e| e.kind == Ev::Change), "{kind}: it hears none");
    }
}

/// A menu of three tabs, its `panels` in their order: a button of its own (5), and two slots that other mods fill (9 by mod
/// 2, 10 by mod 3) with rows 100 to 102, their page and they `named` or not.
fn three_tabs(panels: [u32; 3], named: bool) -> Ui {
    let mut u = Ui::new();
    let whole = json!({"flexDirection": "column", "size": {"width": "100%", "height": "100%"}});
    let row = json!({"size": {"height": 50}, "flexShrink": 0});
    u.commit(json!([["style", 1, whole], ["create", 1, "Box", {"style": 1}],
        ["create", 6, "Tabs", {"titles": ["Own", "One", "Two"], "style": 1, "onChange": true}],
        ["create", 7, "Slot", {"name": "one"}], ["create", 8, "Slot", {"name": "two"}],
        ["create", 9, "Box", {"style": 1}], ["create", 10, "Box", {"style": 1}], ["insert", 9, 7, 0],
        ["insert", 10, 8, 0], ["style", 2, row], ["create", 5, "Pressable", {"onPress": true, "style": 2}], ["insert", 6, panels[0], 0],
        ["insert", 6, panels[1], 0], ["insert", 6, panels[2], 0], ["insert", 1, 6, 0],
        ["mount", 1, "settings", null]]));
    for (serial, id, name) in [(2, "me/one", "one"), (3, "me/two", "two")] {
        let hash = format!("{:x}", crate::ops::slot_hash("test", name));
        let mut ops =
            vec![json!(["style", 1, whole]), json!(["style", 2, row]), json!(["create", 1, "Box", {"style": 1}])];
        ops.extend(ModPage::rows(1, 100..103));
        if named {
            ops.push(json!(["set", 1, {"style": 1, "page": "its"}]));
            ops.extend(
                (100..103).map(|r| json!(["set", r, {"onPress": true, "style": 2, "focusKey": format!("{r}")}])),
            );
        }
        ops.push(json!(["mount", 1, "slot", {"hash": hash}]));
        ModPage::mount(&mut u, &mut Shadow::default(), serial, id, Value::Array(ops));
    }
    for _ in 0..3 {
        u.tick(&three_tabs_input(0));
    }
    u
}

fn three_tabs_input(nav: u32) -> Input {
    let flags = flag::MENU_OPEN | flag::HOSTED;
    Input { flags, nav, dt: 0.016, host: Some(ModPage::host()), ..Input::default() }
}

/// Each tab left has a row to come back to of its own: another one left meanwhile does not take it.
#[test]
fn each_tab_left_has_the_row_it_was_left_at() {
    let mut u = three_tabs([9, 5, 10], false);
    let mut go = |nav: u32, from: Option<Key>| {
        if from.is_some() {
            u.core.set_focus(from);
        }
        u.tick(&three_tabs_input(nav));
        u.tick(&three_tabs_input(0));
        u.core.focused().1
    };
    assert_eq!(go(navb::TAB_NEXT, Some((2, 101))), Some((1, 5)));
    assert_eq!(go(navb::TAB_NEXT, None), Some((3, 100)));
    assert_eq!(go(navb::TAB_PREV, Some((3, 102))), Some((1, 5)));
    assert_eq!(go(navb::TAB_PREV, None), Some((2, 101)), "the first one's own row");
    assert_eq!(go(navb::TAB_NEXT, None), Some((1, 5)));
    assert_eq!(go(navb::TAB_NEXT, None), Some((3, 102)), "the last one's own row");
}

/// A search ends at another tab than the one the player left a mod's row in: that row has no say, and the focus goes to the
/// menu's own first control, where the result can take it.
#[test]
fn a_row_left_in_another_tab_has_no_say_where_a_search_ends() {
    let mut u = three_tabs([9, 5, 10], true);
    let own = json!({"onPress": true, "style": 2});
    u.commit(json!([
        ["create", 40, "Pressable", own],
        ["insert", 1, 40, 6],
        ["create", 30, "Pressable", own],
        ["insert", 1, 30, 6]
    ]));
    // (the last tab's page has its row, but the menu's own control had the focus as it was left)
    for (nav, focus) in [
        (navb::TAB_NEXT, (1, 5)),
        (navb::TAB_NEXT, (3, 102)),
        (0, (1, 40)),
        (navb::TAB_PREV, (1, 5)),
        (navb::TAB_PREV, (2, 101)),
        (navb::TAB_NEXT, (1, 30)),
    ] {
        u.tick(&three_tabs_input(nav));
        u.tick(&three_tabs_input(0));
        u.core.set_focus(Some(focus));
    }
    u.tick(&three_tabs_input(0));
    u.commit(json!([["remove", 30],
        ["set", 6, {"titles": ["Own", "One", "Two"], "style": 1, "onChange": true, "selected": 2}]]));
    u.tick(&three_tabs_input(0));
    assert!(u.core.hit((3, 100)).is_some(), "the last tab shows");
    assert_eq!(u.core.focused().1, Some((1, 40)));
}

/// The tab keys go from one tab filled by a slot to another seen before, the focus on the tabs' titles or in the first:
/// its first row has the focus in the frame that shows it.
#[test]
fn the_tab_keys_reach_the_rows_of_a_slot_seen_before() {
    let mut u = three_tabs([5, 9, 10], false);
    let input = three_tabs_input;
    for nav in [0, 0, navb::TAB_NEXT, 0, 0, navb::TAB_NEXT, 0, 0, navb::TAB_PREV, 0, 0] {
        u.tick(&input(nav));
    }
    for (from, nav, to) in [((1, 6), navb::TAB_NEXT, 3), ((3, 101), navb::TAB_PREV, 2), ((1, 6), navb::TAB_NEXT, 3)] {
        u.core.set_focus(Some(from));
        u.tick(&input(0));
        u.tick(&input(nav));
        let f = u.core.focused().1.expect("a focus");
        assert_eq!((f.0, u.core.lit), (to, Some(f)), "from {from:?}: a row of the tab shown");
        u.tick(&input(0));
    }
}

/// Page Down goes by the place on screen where a mod fills a slot of its own page too, not by whose rows they are.
#[test]
fn page_down_goes_through_a_page_of_the_same_mods_in_its_slot() {
    let mut u = Ui::new();
    let hash = format!("{:x}", crate::ops::slot_hash("test", "body"));
    let title = |id: u32| json!({"onPress": true, "focusKey": format!("@section:{id}"), "style": 1});
    u.commit(json!([["style", 1, {"size": {"width": 200, "height": 50}, "flexShrink": 0}],
        ["style", 2, {"flexDirection": "column", "size": {"width": "100%"}}],
        ["create", 1, "Scroll", {"style": 2}], ["create", 2, "Pressable", title(2)],
        ["create", 3, "Slot", {"name": "body"}], ["create", 4, "Pressable", title(4)],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0], ["mount", 1, "settings", null],
        ["create", 10, "Box", {"style": 2}], ["create", 11, "Pressable", title(11)], ["insert", 10, 11, 0],
        ["mount", 10, "slot", {"hash": hash}]]));
    let host =
        Host { rect: [100.0, 100.0, 900.0, 700.0], mod_id: "test".into(), surface: 1, density: 1.0, ..Host::default() };
    let input = Input { flags: flag::MENU_OPEN | flag::HOSTED, host: Some(host), ..Input::default() };
    for _ in 0..4 {
        u.tick(&input);
    }
    u.core.set_focus(Some((1, 2)));
    for to in [11, 4] {
        u.tick(&Input { keys: vec![vk::NEXT], ..input.clone() });
        u.tick(&input);
        assert_eq!(u.core.focused().1, Some((1, to)));
    }
}

/// #4481: a sub-page a mod opens in its own page takes the focus from the row that opened it, so Back goes up from it.
#[test]
fn a_sub_page_of_a_mods_page_has_the_focus_once_open() {
    let mut m = ModPage::new(ModPage::rows(1, 100..130));
    m.u.core.set_focus(Some((3, 101)));
    let mut b: Vec<Value> = (100..130).map(|id| json!(["remove", id])).collect();
    b.extend([
        json!(["create", 20, "Pressable", {"onPress": true, "style": 2, "focusKey": "@back"}]),
        json!(["insert", 1, 20, 0]),
    ]);
    b.extend(ModPage::rows(1, 200..203));
    let ModPage { u, page, .. } = &mut m;
    ModPage::mount(u, page, 3, "me/page", Value::Array(b));
    m.press(0);
    assert_eq!(m.focus(), Some((3, 200)), "its first row");
    assert_eq!(m.back(), Some((3, 20)));
}

/// A row that a list has out of its view, laid out past the focus while the list is on its other side, does not keep the
/// focus from the button over or under the page.
#[test]
fn a_lists_hidden_rows_do_not_keep_the_focus_from_the_button_past_the_page() {
    let mut m = list_in_a_page();
    let rect = |m: &ModPage, id: u32| m.u.core.hit((1, id)).expect("painted").rect;
    // (the list at its end: its first row is laid out over the page's first)
    m.u.core.set_focus(Some((1, 11)));
    m.still();
    m.u.core.set_focus(Some((1, 20)));
    m.still();
    assert!(rect(&m, 10)[3] < rect(&m, 20)[1] && rect(&m, 6)[1] > rect(&m, 20)[3]);
    assert_eq!(m.settled(navb::UP), 4);
    // (the list at its start: its last row is laid out under the page's last)
    m.u.core.set_focus(Some((1, 10)));
    m.still();
    m.u.core.set_focus(Some((1, 21)));
    m.still();
    assert!(rect(&m, 11)[1] > rect(&m, 21)[3] && rect(&m, 6)[3] < rect(&m, 21)[1]);
    assert_eq!(m.settled(navb::DOWN), 5);
}

/// The rows a list beside the focus has out of its view do not keep the focus from the button over or under the page, though
/// the list's box goes a little further that way than the focus.
#[test]
fn the_hidden_rows_of_a_list_beside_the_focus_do_not_keep_it_in_the_page() {
    let row = json!({"size": {"height": 40}, "margin": {"bottom": 8}, "flexShrink": 0});
    let list = json!({"flexDirection": "column", "size": {"height": 240}, "padding": 4, "flexShrink": 0});
    let side = |list_id: u32| -> Vec<(u32, &str, Value)> {
        let rows = (list_id + 1..list_id + 13).map(|id| (id, "Pressable", row.clone()));
        [(list_id, "Scroll", list.clone())].into_iter().chain(rows).collect()
    };
    let mut m = two_sides(240, [&side(20), &side(40)]);
    let rect = |m: &ModPage, id: u32| m.u.core.hit((1, id)).expect("painted").rect;
    let focus = |m: &mut ModPage, id: u32| {
        m.u.core.set_focus(Some((1, id)));
        m.still();
    };
    // (the left list at its end, the right one at its start, its rows under it out of its view)
    focus(&mut m, 32);
    assert!(rect(&m, 40)[3] > rect(&m, 32)[3] && rect(&m, 46)[1] > rect(&m, 32)[3]);
    assert_eq!(m.settled(navb::DOWN), 5);
    // (the left list at its start, the right one at its end)
    focus(&mut m, 52);
    focus(&mut m, 21);
    assert!(rect(&m, 40)[1] < rect(&m, 21)[1] && rect(&m, 47)[3] < rect(&m, 21)[1]);
    assert_eq!(m.settled(navb::UP), 4);
}

/// Up goes to the control right over the focus though it is outside the Scroll, not to one far aside in the Scroll: only
/// a control out of view keeps the focus in the Scroll.
#[test]
fn a_control_aside_in_view_does_not_keep_the_focus_in_a_scroll() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"flexGrow": 1, "flexDirection": "row", "minSize": {"height": 0}}],
        ["style", 2, {"flexDirection": "column", "size": {"width": "100%", "height": "100%"}}],
        ["style", 3, {"size": {"width": 100, "height": 40}, "flexShrink": 0}],
        ["style", 4, {"size": {"width": 100, "height": 40}, "flexShrink": 0, "margin": {"top": 60}}],
        ["style", 5, {"size": {"width": 100, "height": 40}, "flexShrink": 0, "margin": {"left": 500}}],
        ["style", 6, {"flexDirection": "row"}],
        ["create", 1, "Box", {"style": 2}], ["create", 4, "Pressable", {"onPress": true, "style": 3}], ["insert", 1, 4, 0],
        ["create", 2, "Scroll", {"style": 1}], ["insert", 1, 2, 0], ["create", 5, "Box", {"style": 6}], ["insert", 2, 5, 0],
        ["create", 10, "Pressable", {"onPress": true, "style": 4}], ["insert", 5, 10, 0],
        ["create", 11, "Pressable", {"onPress": true, "style": 5}], ["insert", 5, 11, 0],
        ["mount", 1, "settings", null]]));
    let mut m =
        ModPage { u, tab: Shadow::default(), page: Shadow::default(), late: false, style: 100, heard: Vec::new() };
    m.press(0);
    let [from, aside] = [10, 11].map(|id| m.u.core.hit((1, id)).expect("drawn").rect);
    assert!(aside[3] < from[1] && aside[0] > from[2] + 300.0, "higher, and far aside: {aside:?} {from:?}");
    m.u.core.set_focus(Some((1, 10)));
    assert_eq!(m.walk(navb::UP, 1), [(1, 4)]);
}

/// A control in view far aside and lower does not let the focus out of a Scroll whose next row is out of view: Down goes
/// to it on the way, then to the row, then to the button under the Scroll; with no row out of view, to the button.
#[test]
fn a_control_aside_in_view_does_not_hide_the_row_out_of_view_past_it() {
    for more in [true, false] {
        let mut u = Ui::new();
        // (the focus at the left of the first row, one aside a little lower, 900 px of nothing, the next row)
        u.commit(json!([["style", 1, {"flexGrow": 1, "flexDirection": "column", "minSize": {"height": 0}}],
            ["style", 2, {"flexDirection": "column", "size": {"width": "100%", "height": "100%"}}],
            ["style", 3, {"size": {"width": 100, "height": 40}, "flexShrink": 0}],
            ["style", 4, {"size": {"width": 100, "height": 40}, "flexShrink": 0, "margin": {"left": 600, "top": 60}}],
            ["style", 5, {"flexDirection": "row", "flexShrink": 0, "size": {"height": 480}}],
            ["style", 6, {"size": {"height": 900}, "flexShrink": 0}], ["style", 7, {"display": "none"}],
            ["create", 1, "Box", {"style": 2}], ["create", 2, "Scroll", {"style": 1}], ["insert", 1, 2, 0],
            ["create", 5, "Box", {"style": 5}], ["insert", 2, 5, 0],
            ["create", 10, "Pressable", {"onPress": true, "style": 3}], ["insert", 5, 10, 0],
            ["create", 11, "Pressable", {"onPress": true, "style": 4}], ["insert", 5, 11, 0],
            ["create", 6, "Box", {"style": 6}], ["insert", 2, 6, 0],
            ["create", 12, "Pressable", {"onPress": true, "style": if more { json!([3]) } else { json!([3, 7]) }}],
            ["insert", 2, 12, 0],
            ["create", 4, "Pressable", {"onPress": true, "style": 3}], ["insert", 1, 4, 0],
            ["mount", 1, "settings", null]]));
        let mut m =
            ModPage { u, tab: Shadow::default(), page: Shadow::default(), late: false, style: 100, heard: Vec::new() };
        m.press(0);
        m.u.core.set_focus(Some((1, 10)));
        let want: &[u32] = if more { &[11, 12, 4] } else { &[4] };
        let went: Vec<u32> = want.iter().map(|_| m.settled(navb::DOWN)).collect();
        assert_eq!(went, want, "a row out of view: {more}");
    }
}

/// Of the controls one over another under the pointer, a click is the one's drawn last, in a page of a filler's too: a
/// control in a row before the row, a control of a page in the row's slot before both.
#[test]
fn a_click_in_a_mods_page_is_the_control_drawn_last_there() {
    // (row 100 holds a slot that another mod's page is in, row 101 a control of its own)
    let mut page = ModPage::rows(1, [100, 101]);
    page.extend([json!(["create", 110, "Slot", {"name": "inner"}]), json!(["insert", 100, 110, 0])]);
    page.extend([
        json!(["style", 3, {"size": {"width": 200, "height": 30}}]),
        json!(["create", 102, "Pressable", {"onPress": true, "style": 3}]),
        json!(["insert", 101, 102, 0]),
    ]);
    let mut m = ModPage::new(page);
    let mut other =
        vec![json!(["style", 2, {"size": {"width": 200, "height": 30}}]), json!(["create", 1, "Box", null])];
    other.extend(ModPage::rows(1, [10]));
    let hash = format!("{:x}", crate::ops::slot_hash("me/page", "inner"));
    other.push(json!(["mount", 1, "slot", {"hash": hash}]));
    ModPage::mount(&mut m.u, &mut Shadow::default(), 4, "other/page", Value::Array(other));
    for _ in 0..4 {
        m.press(0);
    }
    for (under, over) in [((3, 101), (3, 102)), ((3, 100), (4, 10))] {
        let [row, r] = [under, over].map(|k| m.u.core.hit(k).expect("drawn").rect);
        let p = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
        assert!(inside(row, p) && inside(r, p), "one over the other: {row:?} {r:?}");
        assert_eq!(m.click(p), [over]);
    }
}

/// A list in a mod's page, a row of it held by its handle at the edge of the menu's view: the menu's Scroll goes on.
#[test]
fn a_row_dragged_to_the_edge_in_a_mods_page_scrolls_the_menu() {
    let mut page = vec![
        json!(["style", 3, {"flexDirection": "row", "size": {"height": 50}, "flexShrink": 0}]),
        json!(["style", 4, {"size": {"width": 40, "height": 50}}]),
        json!(["style", 5, {"flexDirection": "column"}]),
        json!(["create", 50, "Box", {"style": 5, "onReorder": true}]),
        json!(["insert", 1, 50, 0]),
    ];
    for i in 0..30 {
        page.extend([
            json!(["create", 100 + i, "Box", {"style": 3}]),
            json!(["create", 200 + i, "Box", {"style": 4, "part": "handle"}]),
            json!(["create", 300 + i, "Pressable", {"style": 4, "onPress": true}]),
            json!(["insert", 100 + i, 200 + i, 0]),
            json!(["insert", 100 + i, 300 + i, 0]),
            json!(["insert", 50, 100 + i, 0]),
        ]);
    }
    let mut m = ModPage::new(page);
    let r = m.u.core.hit((3, 201)).expect("a row's handle").rect;
    let p = [(r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5];
    m.point(p, 0, 0);
    m.point(p, button::LEFT, 0);
    let before = m.u.core.scroll_now((1, 2));
    for _ in 0..20 {
        m.held([p[0], ModPage::host().rect[3] - 5.0]);
    }
    let now = m.u.core.scroll_now((1, 2));
    assert!(now > before + 20.0, "the menu's page goes on under the row held: {before} to {now}");
}

/// A reorderable list in a window: a Box (10) with onReorder and onGrab, four items (11 to 14) 400 x 40 with 4
/// between, each a drag handle (21 to 24) and a Pressable (31 to 34).
fn reorderable() -> Ui {
    let mut u = Ui::new();
    let mut batch = vec![
        json!(["style", 1, {"flexDirection": "column", "gap": 4, "size": {"width": 400}}]),
        json!(["style", 2, {"flexDirection": "row", "size": {"height": 40}}]),
        json!(["style", 3, {"size": {"width": 40}}]),
        json!(["style", 4, {"flexGrow": 1}]),
        json!(["create", 1, "Window", {"title": "W", "onClose": true}]),
        json!(["create", 10, "Box", {"style": 1, "onReorder": true, "onGrab": true,
            "hints": [{"action": "grab", "label": "Move"}]}]),
        json!(["insert", 1, 10, 0]),
    ];
    for i in 0..4 {
        batch.extend([
            json!(["create", 11 + i, "Box", {"style": 2}]),
            json!(["create", 21 + i, "Box", {"style": 3, "part": "handle"}]),
            json!(["create", 31 + i, "Pressable", {"style": 4, "onPress": true}]),
            json!(["insert", 11 + i, 21 + i, 0]),
            json!(["insert", 11 + i, 31 + i, 0]),
            json!(["insert", 10, 11 + i, 0]),
        ]);
    }
    batch.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(batch));
    u.tick(&Input::default());
    u.core.take_events();
    u
}

/// The reorder events since the last call: each grab's item, each drop's places.
fn moves(u: &mut Ui) -> Vec<(Ev, Payload)> {
    let evs = u.core.take_events();
    evs.into_iter().filter(|e| matches!(e.kind, Ev::Grab | Ev::Reorder)).map(|e| (e.kind, e.payload)).collect()
}

fn held(i: i32) -> (Ev, Payload) {
    (Ev::Grab, Payload::Number(f64::from(i)))
}

fn placed(from: u32, to: u32) -> (Ev, Payload) {
    (Ev::Reorder, Payload::Places(from, to))
}

/// Frames until the items are where they are going.
fn settle(u: &mut Ui) {
    for _ in 0..12 {
        u.tick(&Input { dt: 0.1, ..Input::default() });
    }
}

/// How far below the first item each item shows (its Pressable's top), by id.
fn tops(u: &Ui) -> Vec<f32> {
    let first = u.core.layout_of(1, 10).unwrap()[1];
    (31..35).map(|k| (u.core.hit((1, k)).unwrap().rect[1] - first).round()).collect()
}

#[test]
fn an_item_is_grabbed_moved_and_dropped_by_the_keys() {
    let mut u = reorderable();
    let ctrl_space = Input { keys: vec![0x20], flags: flag::CTRL, ..Input::default() };
    let nav = |n: u32| Input { nav: n, ..Input::default() };
    assert_eq!(u.core.focused().1, Some((1, 31)));
    u.tick(&ctrl_space);
    assert_eq!(moves(&mut u), [held(0)]);
    u.tick(&nav(navb::DOWN));
    u.tick(&nav(navb::DOWN));
    u.tick(&nav(navb::LEFT));
    settle(&mut u);
    assert_eq!(tops(&u), [88.0, 0.0, 44.0, 132.0], "the others made way");
    assert_eq!(u.core.focused().1, Some((1, 31)), "the focus stays on the held item");
    assert!(moves(&mut u).is_empty(), "nothing told until it is dropped");
    u.tick(&nav(navb::CONFIRM));
    let evs = u.core.take_events();
    assert!(!evs.iter().any(|e| e.kind == Ev::Press), "the Enter that dropped pressed nothing");
    let told: Vec<_> = evs.into_iter().filter(|e| matches!(e.kind, Ev::Grab | Ev::Reorder)).collect();
    assert_eq!(told.into_iter().map(|e| (e.kind, e.payload)).collect::<Vec<_>>(), [placed(0, 2), held(-1)]);
    // (shown dropped until the mod gives its children in that order, then as they are laid out)
    u.tick(&Input::default());
    assert_eq!(tops(&u), [88.0, 0.0, 44.0, 132.0]);
    u.commit(json!([["insert", 10, 11, 14]]));
    u.tick(&Input::default());
    assert_eq!(tops(&u), [88.0, 0.0, 44.0, 132.0], "laid out there now, no offsets");
    assert!(u.core.widgets.reorder.is_none());
    assert_eq!(u.core.focused().1, Some((1, 31)));
    // (Space drops too, and Up moves)
    u.tick(&ctrl_space);
    u.tick(&nav(navb::UP));
    u.tick(&Input { keys: vec![0x20], ..Input::default() });
    assert_eq!(moves(&mut u), [held(2), placed(2, 1), held(-1)]);
    // (a mod that never takes the order: the items go back)
    for _ in 0..20 {
        u.tick(&Input { dt: 0.1, ..Input::default() });
    }
    assert!(u.core.widgets.reorder.is_none());
    assert_eq!(tops(&u), [88.0, 0.0, 44.0, 132.0]);
}

#[test]
fn the_controllers_y_grabs_and_back_puts_it_back() {
    let mut u = reorderable();
    let pad = |n: u32| Input { nav: n, flags: flag::PAD, ..Input::default() };
    u.tick(&pad(navb::DOWN));
    assert_eq!(u.core.hints().unwrap()[0].action.name(), "compact", "the pad's Y");
    u.tick(&Input { nav: navb::UP, ..Input::default() });
    assert_eq!(u.core.hints().unwrap()[0].key_name.as_deref(), Some("Ctrl+Space"));
    // (the keyboard's compact key is no grab)
    u.tick(&Input { nav: navb::COMPACT, ..Input::default() });
    assert!(moves(&mut u).is_empty());
    u.tick(&pad(navb::COMPACT));
    u.tick(&pad(navb::DOWN));
    u.tick(&pad(navb::BACK));
    assert_eq!(moves(&mut u), [held(0), held(-1)]);
    assert_eq!(u.core.focused().0, Some((1, 1)), "Back put it back, and closed nothing");
    settle(&mut u);
    assert_eq!(tops(&u), [0.0, 44.0, 88.0, 132.0]);
    // (Y drops too)
    u.tick(&pad(navb::COMPACT));
    u.tick(&pad(navb::DOWN));
    u.tick(&pad(navb::COMPACT));
    assert_eq!(moves(&mut u), [held(0), placed(0, 1), held(-1)]);
}

#[test]
fn an_item_is_dragged_by_its_handle() {
    let mut u = reorderable();
    let middle = |u: &Ui, id: u32| u.core.middle_of((1, id)).unwrap();
    let at = |p: [f32; 2], pressed, released, buttons| Input {
        flags: flag::POINTER_IN,
        pointer: p,
        pressed,
        released,
        buttons,
        dt: 0.1,
        ..Input::default()
    };
    let from = middle(&u, 22);
    u.tick(&at(from, 0, 0, 0));
    assert_eq!(u.core.output().cursor, crate::input::cursor::MOVE, "over a handle");
    u.tick(&at(from, button::LEFT, 0, button::LEFT));
    assert_eq!(u.core.focused().1, Some((1, 32)), "the focus on its item");
    assert_eq!(moves(&mut u), [held(1)]);
    let to = [from[0], from[1] + 60.0];
    u.tick(&at(to, 0, 0, button::LEFT));
    settle_held(&mut u, to);
    assert_eq!(tops(&u), [0.0, 104.0, 44.0, 132.0], "under the pointer, the one passed moved up");
    u.tick(&at(to, 0, button::LEFT, 0));
    assert_eq!(moves(&mut u), [placed(1, 2), held(-1)]);
    settle(&mut u);
    // (dragged far past the end: it stays in its list; Esc puts it back)
    u.commit(json!([["insert", 10, 12, 14]]));
    u.tick(&Input::default());
    let from = middle(&u, 21);
    u.tick(&at(from, button::LEFT, 0, button::LEFT));
    let far = [from[0], from[1] + 900.0];
    u.tick(&at(far, 0, 0, button::LEFT));
    assert_eq!(tops(&u)[0], 132.0, "no further than the last place");
    u.tick(&Input { nav: navb::BACK, keys: vec![0x1B], ..at(far, 0, 0, button::LEFT) });
    u.tick(&at(far, 0, button::LEFT, 0));
    assert_eq!(moves(&mut u), [held(0), held(-1)]);
    // (a click on a handle moves nothing)
    settle(&mut u);
    let p = middle(&u, 23);
    u.tick(&at(p, button::LEFT, 0, button::LEFT));
    u.tick(&at(p, 0, button::LEFT, 0));
    assert_eq!(moves(&mut u), [held(1), held(-1)], "item 13, second since the mod's new order");
}

/// Frames with the pointer holding at `p` until the others have made way.
fn settle_held(u: &mut Ui, p: [f32; 2]) {
    for _ in 0..12 {
        u.tick(&Input { flags: flag::POINTER_IN, pointer: p, buttons: button::LEFT, dt: 0.1, ..Input::default() });
    }
}

#[test]
fn no_item_crosses_a_lists_split() {
    let mut u = reorderable();
    u.commit(json!([["set", 10, {"reorderSplit": 3}]]));
    u.tick(&Input::default());
    let ctrl_space = Input { keys: vec![0x20], flags: flag::CTRL, ..Input::default() };
    let nav = |n: u32| Input { nav: n, ..Input::default() };
    // (the keys: the first item goes no further than the last of its side)
    u.tick(&ctrl_space);
    for _ in 0..4 {
        u.tick(&nav(navb::DOWN));
    }
    u.tick(&nav(navb::CONFIRM));
    assert_eq!(moves(&mut u), [held(0), placed(0, 2), held(-1)]);
    assert!(!u.core.reorder_now((1, 31), 3), "nor at once");
    assert!(!u.core.reorder_now((1, 34), 0));
    assert!(moves(&mut u).is_empty());
    // (the pointer: the item held stops at the line, those past it stay)
    for _ in 0..20 {
        u.tick(&Input { dt: 0.1, ..Input::default() });
    }
    let at = |p: [f32; 2], pressed, released, buttons| Input {
        flags: flag::POINTER_IN,
        pointer: p,
        pressed,
        released,
        buttons,
        dt: 0.1,
        ..Input::default()
    };
    let from = u.core.middle_of((1, 22)).unwrap();
    u.tick(&at(from, button::LEFT, 0, button::LEFT));
    let far = [from[0], from[1] + 900.0];
    u.tick(&at(far, 0, 0, button::LEFT));
    settle_held(&mut u, far);
    assert_eq!(tops(&u), [0.0, 88.0, 44.0, 132.0]);
    u.tick(&at(far, 0, button::LEFT, 0));
    assert_eq!(moves(&mut u), [held(1), placed(1, 2), held(-1)]);
    // (a split moved while an item is held ends the hold)
    for _ in 0..20 {
        u.tick(&Input { dt: 0.1, ..Input::default() });
    }
    u.tick(&ctrl_space);
    u.commit(json!([["set", 10, {"reorderSplit": 1}]]));
    u.tick(&Input::default());
    assert_eq!(moves(&mut u).last(), Some(&held(-1)));
}

#[test]
fn a_hold_ends_when_the_list_changes_and_a_list_without_on_reorder_has_none() {
    let mut u = reorderable();
    let ctrl_space = Input { keys: vec![0x20], flags: flag::CTRL, ..Input::default() };
    u.tick(&ctrl_space);
    u.commit(json!([["remove", 14]]));
    u.tick(&Input::default());
    assert_eq!(moves(&mut u), [held(0), held(-1)]);
    u.commit(json!([["set", 10, {"onReorder": null}]]));
    u.tick(&Input::default());
    u.tick(&ctrl_space);
    assert!(moves(&mut u).is_empty());
    let p = u.core.middle_of((1, 31)).unwrap();
    u.tick(&Input { flags: flag::POINTER_IN, pointer: [p[0] - 200.0, p[1]], ..Input::default() });
    assert!(u.core.widgets.reorder.is_none());
}

/// The Insert menu's power button (its hosted page's `banner` Choice named "power"), drawn in the host's banner: its
/// word ("Exit", its label) before its icon, red in every theme (POWER_RED, sRGB #e0403a; the themes' danger is a coral,
/// its green over a quarter of its red), on a red fill with a red edge round both, a red glow round it.
#[test]
fn the_power_button_is_red_on_a_red_fill_with_a_red_glow_and_says_exit() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null],
        ["create", 2, "Choice", {"options": ["Save", "Restart", "Quit"], "value": -1, "banner": true, "name": "power",
            "label": "Exit", "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let mut frame = None;
    for _ in 0..3 {
        frame = u.tick(&menu_input(false, 0)).or(frame);
    }
    let f = frame.expect("a frame");
    // (linear and premultiplied: red when its green and blue are each under a quarter of its red)
    let red = |c: [f32; 4]| c[0] > 0.0 && c[1] * 4.0 < c[0] && c[2] * 4.0 < c[0];
    let action = menu_of(false).action.expect("the banner's action place");
    let near = |r: [f32; 4]| r[0] < action[2] && r[2] > action[0] && r[1] < action[3] && r[3] > action[1];
    let glow = f.list.quads.iter().find(|q| q.kind == crate::draw::quad::SHADOW && near(q.rect) && red(q.color));
    // (its box the button's grown a little; the renderer draws it 3 sigma past that)
    assert!(glow.is_some_and(|q| q.blur >= 4.0), "a red glow round it: {glow:?}");
    let fill = f.list.quads.iter().find(|q| q.kind == crate::draw::quad::SHAPE && near(q.rect) && red(q.color));
    assert!(
        fill.is_some_and(|q| q.color[3] < 0.5 && red(q.border_color) && q.border[0] > 0.0),
        "a faint red fill, a red edge: {fill:?}"
    );
    // (the word's glyphs before the icon's square, in the place; the fill round them too)
    let icon_left = action[2] - (action[3] - action[1]);
    let glyphs: Vec<_> = f.list.quads.iter().filter(|q| q.kind == crate::draw::quad::MASK && near(q.rect)).collect();
    assert!(
        glyphs.len() >= 4 && glyphs.iter().all(|q| q.rect[0] >= action[0] && q.rect[2] <= icon_left + 4.0),
        "Exit, before the icon: {glyphs:?}"
    );
    let left = glyphs.iter().map(|q| q.rect[0]).fold(f32::INFINITY, f32::min);
    assert!(fill.is_some_and(|q| q.rect[0] < left), "the fill round the word too");
}

/// What a renderer holds of the atlas: each page's texels, as the frames it took made, changed and let go of them.
#[derive(Default)]
struct PageCopies {
    pages: HashMap<u32, Vec<u8>>,
}

impl PageCopies {
    /// Frame `f` taken: its pages made, changed and let go. Then each page it lists is as the atlas has it, and each
    /// batch samples a page this renderer made.
    fn take(&mut self, f: &Frame, atlas: &Atlas, at: &str) {
        for id in &f.dropped_pages {
            self.pages.remove(id);
        }
        for p in &f.pages {
            if p.fresh {
                self.pages.insert(p.id, vec![0; (p.width * p.height) as usize]);
            }
            let [x, y, w, h] = p.dirty;
            if w == 0 {
                continue;
            }
            let Some(t) = self.pages.get_mut(&p.id) else { panic!("{at}: page {} changed but never made", p.id) };
            for r in 0..h as usize {
                let to = (y as usize + r) * p.width as usize + x as usize;
                t[to..to + w as usize].copy_from_slice(&p.pixels[r * w as usize..(r + 1) * w as usize]);
            }
        }
        for p in &f.pages {
            let live = atlas.page_pixels(p.id).expect("a page the frame lists is live");
            let Some(t) = self.pages.get(&p.id) else { panic!("{at}: page {} listed but never made", p.id) };
            let unsent = t.iter().zip(live).filter(|(a, b)| a != b).count();
            assert_eq!(unsent, 0, "{at}: texels of page {} the renderer was never sent", p.id);
        }
        for b in &f.list.batches {
            if b.texture & crate::draw::PAGE_BIT != 0 {
                let id = b.texture & !crate::draw::PAGE_BIT;
                assert!(self.pages.contains_key(&id), "{at}: a batch samples page {id}, never made");
            }
        }
    }
}

/// Glyph quads in frame `f` (quads that sample an atlas page).
fn glyph_quads(f: &Frame) -> u32 {
    f.list.batches.iter().filter(|b| b.texture & crate::draw::PAGE_BIT != 0).map(|b| b.count).sum()
}

/// Menu-like text as a HUD root, in three sizes as a menu's title, rows and help (glyphs of many heights, so shelves
/// of many heights): at each window size its glyphs are new keys (their size in quarter pixels).
fn menu_text(u: &mut Ui) {
    let lines = [
        "Longshot",
        "Skip title screen",
        "Output resolution: Original",
        "Game language: English (US)",
        "Graphics Display Audio Controls Game Mods",
        "Frame generation, sharpness and motion",
        "Vertical sync, maximum frame rate",
        "Window size and screen mode",
    ];
    let mut b = vec![
        json!(["style", 1, {"flexDirection": "column"}]),
        json!(["style", 2, {"fontSize": 40}]),
        json!(["style", 3, {"fontSize": 26}]),
        json!(["style", 4, {"fontSize": 18}]),
        json!(["create", 1, "Box", {"style": 1}]),
    ];
    for (i, s) in lines.iter().enumerate() {
        let id = 10 + i;
        b.push(json!(["create", id, "Text", {"style": 2 + i % 3}]));
        b.push(json!(["insert", 1, id, 0]));
        b.push(json!(["text", id, s]));
    }
    b.push(json!(["mount", 1, "hud", null]));
    u.commit(Value::Array(b));
}

/// The window's sizes as its edges are dragged back and forth: 200 sizes from 3765x1446 to 4324x1745 (as a drag
/// logged in game, 2026-12-08), each scale a new text size unless one before had it.
fn dragged_sizes() -> impl Iterator<Item = (u32, u32)> {
    let mut x: u64 = 12345;
    (0..200).map(move |_| {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        #[allow(clippy::cast_possible_truncation, reason = "below 560")]
        (3765 + ((x >> 13) % 560) as u32, 1446 + ((x >> 33) % 300) as u32)
    })
}

#[test]
fn every_page_a_frame_draws_from_reaches_the_renderer_while_the_window_is_resized() {
    // (the sizes' glyphs fill the atlas's 4 pages, then the page drawn from longest ago is evicted: the frame that
    //  evicts one hands over its new page and what its paint drew on the others)
    let mut u = Ui::new();
    menu_text(&mut u);
    let mut gpu = PageCopies::default();
    let idle = Input::default();
    for (w, h) in dragged_sizes() {
        if let Some(f) = u.core.tick(&idle, w, h) {
            gpu.take(&f, &u.core.atlas, &format!("{w}x{h}"));
        }
    }
    assert!(u.core.atlas.stats().evictions > 0, "the sizes filled the atlas");
}

#[test]
fn a_window_dragged_to_many_sizes_keeps_every_letter() {
    // (the old sizes' glyphs fill every page; the newest size's land in what room each page has left, so each page
    //  holds a glyph of this frame and none can be evicted: a glyph needing a new shelf finds no room, every frame)
    let mut u = Ui::new();
    menu_text(&mut u);
    let idle = Input::default();
    let want = glyph_quads(&u.core.tick(&idle, 3765, 1446).expect("the first frame"));
    assert!(want > 150, "the text has its glyphs: {want}");
    let mut drawn = want;
    for (w, h) in dragged_sizes() {
        // (the resize's frame, then the next present at that size)
        for _ in 0..2 {
            if let Some(f) = u.core.tick(&idle, w, h) {
                drawn = glyph_quads(&f);
            }
        }
        assert_eq!(drawn, want, "at {w}x{h}, glyphs drawn ({:?})", u.core.atlas.stats());
    }
}

#[test]
fn the_menus_tab_titles_keep_their_page_while_other_text_fills_the_atlas() {
    // (the hosted page's top Tabs' titles are drawn in its host's banner, a list of their own: while the page is kept,
    //  another mod's HUD text drawn at a new size each frame fills the atlas, and the page drawn from longest ago is
    //  evicted)
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null],
        ["create", 2, "Tabs", {"titles": ["Graphics", "Display", "Audio", "Controls", "Game", "Mods"]}],
        ["create", 3, "Pressable", null], ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["mount", 1, "settings", null]]));
    let mut other = Shadow::default();
    let mut hud = |u: &mut Ui, b: Value| {
        let changes = other.commit(&b, ALL, &|_| Ok(())).expect("a batch the main thread keeps");
        u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("other"), name: Arc::from("Other"), changes });
    };
    hud(
        &mut u,
        json!([["style", 1, {"fontSize": 30}], ["create", 1, "Text", {"style": 1}],
            ["text", 1, "Skip title screen, Original resolution"], ["mount", 1, "hud", null]]),
    );
    let host = Some(Host {
        rect: [100.0, 100.0, 900.0, 700.0],
        mod_id: "test".into(),
        surface: 1,
        bar: Some([0.0, 0.0, 1920.0, 80.0]),
        fallback: None,
        unhosted: None,
        hint_bar: 0.0,
        lift: false,
        action: None,
        density: 1.0,
        ..Host::default()
    });
    let menu = Input { flags: flag::MENU_OPEN | flag::HOSTED, host, ..Input::default() };
    let mut gpu = PageCopies::default();
    let f = u.tick(&menu).expect("the first frame");
    assert!(f.roots.iter().any(|g| g.kind == root::HOSTED_BAR && g.count > 0), "the titles in the banner");
    gpu.take(&f, &u.core.atlas, "the first frame");
    let paints = u.core.work.paints;
    for i in 0..300u32 {
        let size = 30.0 + f64::from(i) * 0.25;
        hud(&mut u, json!([["style", 2 + i, {"fontSize": size}], ["set", 1, {"style": 2 + i}]]));
        if let Some(f) = u.tick(&menu) {
            gpu.take(&f, &u.core.atlas, &format!("the HUD text at {size} px"));
        }
    }
    assert!(u.core.atlas.stats().evictions > 0, "the HUD's sizes filled the atlas");
    assert!(u.core.work.paints - paints < 400, "the menu's page kept, not painted each frame");
}

#[test]
fn a_root_whose_only_glyph_found_no_room_is_drawn_again_after_the_repack() {
    // (another mod's root of one letter, painted after the menu in the frame that has no room: its glyph skipped, its
    //  list samples no page, so a repack that paints again only the lists of the pages it let go leaves it blank)
    let mut u = Ui::new();
    menu_text(&mut u);
    let mut other = Shadow::default();
    let changes = other
        .commit(
            &json!([["style", 1, {"fontSize": 48}], ["create", 1, "Text", {"style": 1}], ["text", 1, "o"],
                ["mount", 1, "hud", null]]),
            ALL,
            &|_| Ok(()),
        )
        .expect("a batch the main thread keeps");
    u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("other"), name: Arc::from("Other"), changes });
    let idle = Input::default();
    let want = glyph_quads(&u.core.tick(&idle, 3765, 1446).expect("the first frame"));
    let mut drawn = want;
    for (w, h) in dragged_sizes() {
        for _ in 0..2 {
            if let Some(f) = u.core.tick(&idle, w, h) {
                drawn = glyph_quads(&f);
            }
        }
        assert_eq!(drawn, want, "at {w}x{h}, glyphs drawn ({:?})", u.core.atlas.stats());
    }
}

/// Six of these differently sized A's fit on a page at 6x (three to a shelf, two shelves), drawn in their order: the
/// larger `i`, the smaller the A (about 326 x 359 texels), so a shelf one makes takes those after it (a shelf takes no
/// glyph taller than itself: with the sizes growing, each new height made a shelf of its own, and four filled a page).
fn atlas_letters(id: u32, sizes: impl IntoIterator<Item = u32>) -> Value {
    let commands: Vec<_> = sizes
        .into_iter()
        .map(|i| json!(["text", 0, 0, "A", "ink", 89.0 + (18.0 - f64::from(i)) / 16.0, "start", false, null]))
        .collect();
    json!(["draw", id, commands])
}

fn atlas_ui(pages: usize) -> Ui {
    let mut u = Ui::new();
    u.core.fonts.set_system_auto(false);
    u.core.atlas = Atlas::with_pages(pages, 1);
    u.commit(json!([["style", 1, {"size": {"width": 100, "height": 120},
        "exit": {"opacity": 0, "duration": 1, "easing": "linear"}}]]));
    u
}

fn atlas_tick(u: &mut Ui, dt: f32) -> Option<Frame> {
    u.core.tick(&at(dt), 11520, 6480)
}

#[test]
fn idle_ticks_bring_a_repack_due_and_restore_the_missing_glyph() {
    let mut u = atlas_ui(1);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 0..6)]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);

    u.commit(json!([atlas_letters(1, std::iter::once(0).chain(6..12))]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1, "the old sizes hold the page");
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6, "the repack still has one glyph too many");
    assert_eq!(u.core.atlas.stats().repacks, 1);

    u.commit(json!([atlas_letters(1, [0, 11])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1, "the retry is queued during cooldown");
    for _ in 0..crate::atlas::REPACK_GAP - 2 {
        assert!(atlas_tick(&mut u, 0.0).is_none(), "the cooldown emits no frames");
    }
    let recovered = atlas_tick(&mut u, 0.0).expect("the retry becomes due on an idle tick");
    assert_eq!(glyph_quads(&recovered), 2);
    assert_eq!(u.core.atlas.stats().repacks, 2);
}

fn full_atlas_with_two_roots() -> (Ui, PageCopies, u32) {
    let mut u = atlas_ui(2);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 0..6),
        ["create", 2, "Canvas", {"style": 1}], ["mount", 2, "hud", null], atlas_letters(2, 6..12)]));
    let first = atlas_tick(&mut u, 0.0).unwrap();
    assert_eq!(glyph_quads(&first), 12);
    assert_eq!(first.pages.len(), 2);
    let held = pages_of(&u.core.roots[&(1, 1)].painted).next().unwrap();
    let mut gpu = PageCopies::default();
    gpu.take(&first, &u.core.atlas, "the full atlas");
    (u, gpu, held)
}

#[test]
fn a_partial_repack_waits_for_a_fading_roots_page_and_retries_as_it_ends() {
    let (mut u, mut gpu, held) = full_atlas_with_two_roots();
    u.commit(json!([["unmount", 1], ["remove", 1], atlas_letters(2, std::iter::once(6).chain(12..18))]));
    let missed = atlas_tick(&mut u, 0.0).unwrap();
    assert_eq!(glyph_quads(&missed), 7, "six fading glyphs and one glyph from the live root");
    gpu.take(&missed, &u.core.atlas, "the exit starts");
    let partial = atlas_tick(&mut u, 0.25).unwrap();
    gpu.take(&partial, &u.core.atlas, "the partial repack");
    assert_eq!(partial.dropped_pages.len(), 1);
    assert!(!partial.dropped_pages.contains(&held), "the exit still samples its page");
    assert_eq!(glyph_quads(&partial), 12, "one live glyph still has no room");
    assert_eq!(u.core.atlas.stats().repacks, 1);

    let fading = atlas_tick(&mut u, 0.25).unwrap();
    gpu.take(&fading, &u.core.atlas, "the exit continues");
    assert!(fading.dropped_pages.is_empty());
    assert_eq!(glyph_quads(&fading), 12);
    let recovered = atlas_tick(&mut u, 0.5).unwrap();
    gpu.take(&recovered, &u.core.atlas, "the first frame after the exit");
    assert!(recovered.dropped_pages.contains(&held));
    assert_eq!(glyph_quads(&recovered), 7, "all the live glyphs as soon as the exit ends");
    assert_eq!(u.core.atlas.stats().repacks, 2);
}

#[test]
fn a_partial_repack_retries_as_the_exit_ends_though_its_held_page_has_a_glyph_no_list_draws() {
    let (mut u, mut gpu, held) = full_atlas_with_two_roots();
    // (root 1 lets one of its A's go: still on the page the exit will hold, drawn by no list)
    u.commit(json!([atlas_letters(1, 0..5)]));
    let fewer = atlas_tick(&mut u, 0.0).unwrap();
    gpu.take(&fewer, &u.core.atlas, "root 1 draws five");
    assert_eq!(glyph_quads(&fewer), 11);
    u.commit(json!([["unmount", 1], ["remove", 1], atlas_letters(2, std::iter::once(6).chain(12..18))]));
    let missed = atlas_tick(&mut u, 0.0).unwrap();
    gpu.take(&missed, &u.core.atlas, "the exit starts");
    assert_eq!(glyph_quads(&missed), 6, "five fading glyphs and one glyph from the live root");
    let partial = atlas_tick(&mut u, 0.25).unwrap();
    gpu.take(&partial, &u.core.atlas, "the partial repack");
    assert!(!partial.dropped_pages.contains(&held), "the exit still samples its page");
    assert_eq!(glyph_quads(&partial), 11, "one live glyph still has no room");

    let fading = atlas_tick(&mut u, 0.25).unwrap();
    gpu.take(&fading, &u.core.atlas, "the exit continues");
    assert!(fading.dropped_pages.is_empty());
    // (a glyph no list draws on the held page: the miss is the exit's, not text overflowing the atlas, so the retry
    //  comes as the exit ends and not REPACK_GAP ticks later)
    let recovered = atlas_tick(&mut u, 0.5).unwrap();
    gpu.take(&recovered, &u.core.atlas, "the first frame after the exit");
    assert!(recovered.dropped_pages.contains(&held));
    assert_eq!(glyph_quads(&recovered), 7, "all the live glyphs as soon as the exit ends");
    assert_eq!(u.core.atlas.stats().repacks, 2);
}

#[test]
fn a_first_miss_with_every_resident_glyph_drawn_retries_when_the_exit_ends() {
    let (mut u, mut gpu, held) = full_atlas_with_two_roots();
    u.commit(json!([["unmount", 1], ["remove", 1], atlas_letters(2, 6..13)]));
    let missed = atlas_tick(&mut u, 0.0).unwrap();
    gpu.take(&missed, &u.core.atlas, "the exit starts");
    assert_eq!(glyph_quads(&missed), 12, "every resident glyph is still drawn");
    assert_eq!(u.core.atlas.stats().skipped, 1);

    let fading = atlas_tick(&mut u, 0.5).unwrap();
    gpu.take(&fading, &u.core.atlas, "the exit continues");
    assert!(fading.dropped_pages.is_empty());
    assert_eq!(glyph_quads(&fading), 12);
    assert_eq!(u.core.atlas.stats().repacks, 0);

    let recovered = atlas_tick(&mut u, 0.5).unwrap();
    gpu.take(&recovered, &u.core.atlas, "the first frame after the exit");
    assert!(recovered.dropped_pages.contains(&held));
    assert_eq!(glyph_quads(&recovered), 7, "the missing live glyph returns without another edit");
    assert_eq!(u.core.atlas.stats().repacks, 1);
}

#[test]
fn a_capacity_miss_does_not_repack_glyphs_drawn_by_a_later_or_cached_root() {
    let mut u = atlas_ui(1);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, [0]),
        ["create", 2, "Canvas", {"style": 1}], ["mount", 2, "hud", null], atlas_letters(2, 1..6)]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);
    let paints = u.core.work.paints;

    u.commit(json!([atlas_letters(1, [0, 6])]));
    u.core.roots.get_mut(&(1, 2)).unwrap().repaint = true;
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);
    assert_eq!(u.core.work.paints, paints + 2, "the later root paints in the same frame as the miss");
    assert_eq!(u.core.atlas.stats().skipped, 1);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "the later root used every other resident glyph");

    u.commit(json!([atlas_letters(1, [0, 7])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);
    assert_eq!(u.core.work.paints, paints + 3, "the later root kept its cached list");
    assert_eq!(u.core.atlas.stats().skipped, 2);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "the cached list also uses every other resident glyph");
}

/// A batch of another mod's (`mod_serial`, its own `shadow`: ids are a mod's own).
fn commit_mod(u: &mut Ui, shadow: &mut Shadow, mod_serial: u32, b: Value) {
    let changes = shadow.commit(&b, ALL, &|_| Ok(())).expect("a batch the main thread keeps");
    u.core.apply(Msg::Batch { mod_serial, id: Arc::from("other"), name: Arc::from("Other"), changes });
}

#[test]
fn a_miss_with_every_resident_glyph_drawn_recovers_when_another_mods_root_goes_at_once() {
    // (a mod that stops takes its roots at once, with no exit: the root that missed a glyph keeps its list, so no glyph
    //  is looked up again; the miss itself has to bring the repack once the room is there)
    let mut u = atlas_ui(1);
    let mut other = Shadow::default();
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, [0])]));
    let five = json!([["style", 1, {"size": {"width": 100, "height": 120}}],
        ["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 1..6)]);
    commit_mod(&mut u, &mut other, 2, five);
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);

    u.commit(json!([atlas_letters(1, [0, 6])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6, "the other mod's list draws the rest of the page");
    assert_eq!(u.core.atlas.stats().skipped, 1);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "every resident glyph drawn: nothing to repack while it stays");

    u.core.apply(Msg::Gone(2));
    let gone = atlas_tick(&mut u, 0.0).expect("a frame for the mod gone");
    assert_eq!(glyph_quads(&gone), 1, "root 1's list as it was painted, one A short");
    let recovered = atlas_tick(&mut u, 0.0).expect("the repack its room brings");
    assert_eq!(glyph_quads(&recovered), 2, "both of root 1's A's, at the same window size");
    assert_eq!(u.core.atlas.stats().repacks, 1);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "then idle");
}

/// A stopped mod's images are let go with it (its stop sends `Msg::Gone` alone): started again under a new serial, as
/// `mod reload` does, the renderer is told to drop the old instance's, so they do not take its few UI textures
/// (`kUserTextures`).
#[test]
fn a_stopped_mods_images_are_dropped_and_its_restart_keeps_only_its_new_ones() {
    let mut u = Ui::new();
    let tree = json!([["style", 1, {"size": {"width": 40, "height": 40}}],
        ["create", 1, "Image", {"style": 1, "src": "icons/cow.png"}], ["mount", 1, "hud", null]]);
    let image = |mod_serial, id| Msg::Image {
        mod_serial,
        src: Arc::from("icons/cow.png"),
        id,
        width: 2,
        height: 2,
        rgba: Arc::from([255u8; 16]),
    };
    u.commit(tree.clone());
    u.core.apply(image(1, 7));
    let f = u.tick(&Input::default()).expect("a frame");
    assert!(f.list.textures.contains(&Texture::Image(7)), "drawn");
    u.core.apply(Msg::Gone(1));
    let changes = Shadow::default().commit(&tree, ALL, &|_| Ok(())).expect("its first batch again");
    u.core.apply(Msg::Batch { mod_serial: 2, id: Arc::from("test"), name: Arc::from("Test"), changes });
    u.core.apply(image(2, 8));
    let f = u.tick(&Input::default()).expect("a frame of the mod started again");
    assert!(f.list.textures.contains(&Texture::Image(8)), "its new image drawn");
    assert_eq!(f.dropped_images, [7], "the renderer told to drop the stopped instance's");
    assert_eq!(f.images.iter().map(|i| i.id).collect::<Vec<_>>(), [8], "and given the new one's alone");
}

#[test]
fn a_list_short_of_a_glyph_repacks_nothing_while_its_own_glyphs_fill_the_page_nor_once_painted_with_room() {
    // (the root that missed waits for room; frames that change nothing of the atlas's room repack nothing; painted
    //  again with every glyph in, its miss is over, though old glyphs now hold room)
    let mut u = atlas_ui(1);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 0..7),
        ["create", 2, "Box", null], ["mount", 2, "hud", null]]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);
    assert_eq!(u.core.atlas.stats().skipped, 1);
    for i in 0..3 {
        u.core.roots.get_mut(&(1, 2)).unwrap().repaint = true;
        assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).expect("another root's frame")), 6, "frame {i}");
    }
    assert!(atlas_tick(&mut u, 0.0).is_none());
    assert_eq!(u.core.atlas.stats().repacks, 0, "its own glyphs fill the page");

    u.commit(json!([atlas_letters(1, [0])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "nothing short: the five old A's wait for a miss");
    assert_eq!(u.core.atlas.stats().repacks, 0);
}

#[test]
fn text_changing_beside_a_list_the_atlas_cannot_hold_brings_no_repack_that_gives_no_list_its_glyphs() {
    // (root 1 lacks twelve A's of room; root 2's one A takes a new size each frame, leaving its old one not drawn: room
    //  for one A, less than the lists lack and less than an eighth of the two pages, so a repack would give neither
    //  list its A's, every REPACK_GAP ticks while the text changes)
    let mut u = atlas_ui(2);
    u.commit(json!([["create", 2, "Canvas", {"style": 1}], ["mount", 2, "hud", null], atlas_letters(2, [0])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 1..24)]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 12, "eleven of root 1's 23 A's beside root 2's");
    assert_eq!(u.core.atlas.stats().skipped, 12);
    let gap = u32::try_from(crate::atlas::REPACK_GAP).unwrap();
    for i in 24..24 + 3 * gap {
        u.commit(json!([atlas_letters(2, [i])]));
        let f = atlas_tick(&mut u, 0.0).expect("root 2's frame");
        assert_eq!(glyph_quads(&f), 11, "root 1's eleven; root 2's A of size {i} finds no room");
    }
    assert_eq!(u.core.atlas.stats().repacks, 0);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "then idle");
}

#[test]
fn a_glyph_a_list_draws_twice_and_has_no_room_for_is_lacked_once() {
    // (root 1 keeps five of its six A's and draws a smaller one twice: the sixth, not drawn, holds room for one of it,
    //  less than an eighth of the page; counted twice, the A lacked more room than that, and no repack came)
    let mut u = atlas_ui(1);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 0..6)]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);
    u.commit(json!([atlas_letters(1, (0..5).chain([6, 6]))]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 5, "the new A has no room");
    assert_eq!(u.core.atlas.stats().skipped, 2);
    let recovered = atlas_tick(&mut u, 0.0).expect("the repack");
    assert_eq!(glyph_quads(&recovered), 7, "the five A's, and the new one twice");
    assert_eq!(u.core.atlas.stats().repacks, 1);
    assert!(atlas_tick(&mut u, 0.0).is_none(), "then idle");
}

#[test]
fn a_retry_queued_in_the_cooldown_is_dropped_once_no_list_lacks_room() {
    // (the retry the cooldown holds back: root 1 then draws only an A on the page, so nothing lacks room, and the
    //  cooldown's end brings no repack and no frame)
    let mut u = atlas_ui(1);
    u.commit(json!([["create", 1, "Canvas", {"style": 1}], ["mount", 1, "hud", null], atlas_letters(1, 0..6)]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6);
    u.commit(json!([atlas_letters(1, std::iter::once(0).chain(6..12))]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1, "the old sizes hold the page");
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 6, "the repack still has one glyph too many");
    u.commit(json!([atlas_letters(1, [0, 11])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1, "the retry is queued during cooldown");
    u.commit(json!([atlas_letters(1, [0])]));
    assert_eq!(glyph_quads(&atlas_tick(&mut u, 0.0).unwrap()), 1, "an A on the page: nothing lacks room");
    for _ in 0..2 * crate::atlas::REPACK_GAP {
        assert!(atlas_tick(&mut u, 0.0).is_none(), "no repack, no frame");
    }
    assert_eq!(u.core.atlas.stats().repacks, 1);
}

#[test]
fn a_slider_thumb_inside_a_moved_wrapper_is_hovered_where_painted() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"size": {"width": 320, "height": 60}}],
        ["style", 2, {"size": {"width": 240, "height": 40}, "translate": {"x": 20}}],
        ["style", 3, {"size": {"width": 40, "height": 40}, "translate": {"x": 60}}],
        ["style", 4, {"size": {"width": 26, "height": 26}, "translate": {"x": 24}, "scale": 1.25, "background": "$accent"}],
        ["create", 2, "Slider", {"style": 1, "min": 0, "max": 100, "value": 25, "onChange": true}],
        ["create", 3, "Box", {"style": 2, "part": "track"}],
        ["create", 4, "Box", {"style": 3}], ["create", 5, "Box", {"style": 4, "part": "thumb"}],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["insert", 3, 4, 0], ["insert", 4, 5, 0],
        ["mount", 1, "window", {"focus": true}]]));
    let frame = u.tick(&Input::default()).unwrap();
    let accent = u.core.color("$accent").unwrap();
    let thumb = frame.list.quads.iter().find(|q| q.color == accent).unwrap().rect;
    let [l, t, r, b] = thumb;
    let mid = [(l + r) * 0.5, (t + b) * 0.5];
    u.tick(&Core::pointer_input(mid));
    assert_eq!(u.core.hover_part, Some(paint::FieldPart::Thumb));
    assert_eq!(u.core.hit((1, 2)).unwrap().thumb, Some(thumb));
}

#[test]
fn a_custom_choice_retains_its_authored_chevron_in_rtl() {
    let icon = |direction: &str, name: &str, part: Option<&str>| {
        let mut u = Ui::new();
        u.commit(json!([["create", 1, "Window", {"title": "W"}],
            ["style", 1, {"direction": direction, "size": {"width": 60, "height": 60}}],
            ["create", 2, "Choice", {"style": 1, "options": ["A","B"], "onChange": true}],
            ["create", 3, "Box", {"style": 1, "part": part}], ["create", 4, "Icon", {"style": 1, "name": name}],
            ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["insert", 3, 4, 0],
            ["mount", 1, "window", {"focus": true}]]));
        let frame = u.tick(&Input::default()).unwrap();
        frame.list.vertices.iter().map(|v| v.pos).collect::<Vec<_>>()
    };
    let left = icon("ltr", "chevron-left", None);
    assert_ne!(left, icon("ltr", "chevron-right", None));
    assert_eq!(left, icon("rtl", "chevron-left", None));
    assert_eq!(left, icon("rtl", "chevron-right", Some("step")));
}

#[test]
fn a_scrolled_thumb_uses_the_scaled_parents_unscrolled_centre() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"size": {"width": 240, "height": 80}}],
        ["style", 2, {"size": {"width": 160, "height": 80}, "scale": 0.5}],
        ["style", 3, {"size": {"width": 160, "height": 80}}],
        ["style", 4, {"size": {"width": 20, "height": 20}, "flexShrink": 0, "background": "$accent"}],
        ["style", 5, {"size": {"width": 20, "height": 64}, "flexShrink": 0}],
        ["create", 2, "Slider", {"style": 1, "min": 0, "max": 100, "value": 25, "onChange": true}],
        ["create", 3, "Box", {"style": 2}], ["create", 4, "Scroll", {"style": 3}],
        ["create", 5, "Box", {"style": 5}], ["create", 6, "Box", {"style": 4, "part": "thumb"}],
        ["create", 7, "Box", {"style": 5}],
        ["insert", 1, 2, 0], ["insert", 2, 3, 0], ["insert", 3, 4, 0],
        ["insert", 4, 5, 0], ["insert", 4, 6, 0], ["insert", 4, 7, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.core.widgets.scroll.insert((1, 4), [0.0, 40.0]);
    let frame = u.tick(&Input::default()).unwrap();
    let accent = u.core.color("$accent").unwrap();
    let thumb = frame.list.quads.iter().find(|q| q.color == accent).unwrap().rect;
    assert_eq!(u.core.hit((1, 2)).unwrap().thumb, Some(thumb));
    let [l, t, r, b] = thumb;
    u.tick(&Core::pointer_input([(l + r) * 0.5, (t + b) * 0.5]));
    assert_eq!(u.core.hover_part, Some(paint::FieldPart::Thumb));
}

/// A map frame with the pause map (or the minimap) up over the middle half of the picture, root (1, 1) on it and the
/// anchors given (node, point as fractions).
fn map_frame(minimap: bool, alpha: f32, anchors: &[(u32, [f32; 2])]) -> Msg {
    let cursor = (!minimap).then_some([0.9, 0.9]);
    let v = crate::map::MapView { clip: [0.25, 0.25, 0.75, 0.75], alpha, cursor };
    let mut f = crate::map::MapFrame::default();
    let i = if minimap { crate::map::view::MINIMAP } else { crate::map::view::PAUSE };
    f.views[usize::from(i)] = Some(v);
    f.roots.insert((1, 1), i);
    for (node, p) in anchors {
        f.anchors.insert((1, *node), *p);
    }
    Msg::Map(Arc::new(f))
}

/// A map root (1) with two anchors (2 and 4), a 40 x 20 Pressable in each (3 and 5), and a side (6) with one (7).
fn map_ui(maps: &str) -> Ui {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 40, "height": 20}, "background": "#ff0000"}],
        ["create", 1, "Box", null],
        ["create", 2, "MapAnchor", {"mapPage": "Field", "mapXz": [0, 0]}], ["create", 3, "Pressable", {"style": 1, "onPress": true}],
        ["create", 4, "MapAnchor", {"mapPage": "Field", "mapXz": [9, 9], "mapOffset": [0, -24]}],
        ["create", 5, "Pressable", {"style": 1, "onPress": true}],
        ["create", 6, "MapSide", null], ["create", 7, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 2, 3, 0], ["insert", 4, 5, 0], ["insert", 6, 7, 0],
        ["insert", 1, 2, 0], ["insert", 1, 4, 0], ["insert", 1, 6, 0],
        ["mount", 1, "map", {"map": maps}]]));
    u
}

#[test]
fn a_map_root_shows_only_while_its_map_is_up() {
    let mut u = map_ui("pause");
    assert!(u.tick(&Input::default()).is_none_or(|f| f.roots.is_empty()), "no map up: not shown");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    let f = u.tick(&Input::default()).expect("a frame");
    assert_eq!(f.roots.len(), 2, "drawn over the picture as it is, the map cursor's reticle over it");
    assert_eq!(f.roots[0].kind, root::SCREEN);
    assert_eq!((f.roots[1].kind, f.roots[1].key), (root::SCREEN, u64::MAX), "the reticle, its own group");
    let mut down = crate::map::MapFrame::default();
    down.views[0] = None;
    u.core.apply(Msg::Map(Arc::new(down)));
    assert!(u.tick(&Input::default()).expect("a frame without it").roots.is_empty(), "the map closed: hidden");
}

#[test]
fn a_map_anchor_sits_centred_on_its_spot_and_follows_it_with_no_layout() {
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5]), (4, [0.3, 0.3])]));
    u.tick(&Input::default());
    assert_eq!(u.core.hit((1, 3)).map(|h| h.rect), Some([940.0, 530.0, 980.0, 550.0]), "centred on (960, 540)");
    // (its offset: 24 virtual px up, 1 px a virtual px at 1080p)
    assert_eq!(u.core.hit((1, 5)).map(|h| h.rect), Some([556.0, 290.0, 596.0, 310.0]));
    let laid = u.core.work.layouts;
    // (the map scrolled: the anchor's spot moved, and it with it)
    u.core.apply(map_frame(false, 1.0, &[(2, [0.6, 0.5]), (4, [0.3, 0.3])]));
    assert!(u.tick(&Input::default()).is_some(), "a new frame");
    assert_eq!(u.core.hit((1, 3)).map(|h| h.rect), Some([1132.0, 530.0, 1172.0, 550.0]));
    assert_eq!(u.core.work.layouts, laid, "painted again, not laid out");
    // (its spot off the map, another page or floor: the main thread leaves it out, and it is hidden)
    u.core.apply(map_frame(false, 1.0, &[(4, [0.3, 0.3])]));
    u.tick(&Input::default());
    assert!(u.core.hit((1, 3)).is_none(), "hidden: no control");
    assert!(u.core.hit((1, 5)).is_some());
}

#[test]
fn a_map_roots_drawing_is_cut_to_the_maps_rect_on_either_map() {
    let mut u = map_ui("both");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    let f = u.tick(&Input::default()).expect("a frame");
    let map = [480.0, 270.0, 1440.0, 810.0];
    let cut = |f: &Frame, q: &crate::draw::Quad| f.list.clips[q.clip as usize];
    let red: Vec<_> = f.list.quads.iter().filter(|q| q.color[0] > 0.5 && q.color[1] < 0.1).collect();
    assert!(!red.is_empty(), "the anchor's box drawn");
    let anchor = red.iter().find(|q| q.rect[0] > 900.0 && q.rect[0] < 950.0).expect("the anchor's box");
    assert_eq!(cut(&f, anchor).rect, map, "cut to the pause map's rect");
    assert_eq!(cut(&f, anchor).radii, [0.0; 4]);
    // (the side: docked inside the map's area against its right edge, 24 px in from it and from its top, cut to the
    //  area less those gaps)
    let side = u.core.hit((1, 7)).map(|h| h.rect).expect("the side's control");
    assert_eq!(side, [1376.0, 294.0, 1416.0, 314.0]);
    let sq = red.iter().find(|q| (q.rect[0] - 1376.0).abs() < 0.5).expect("the side's box");
    assert_eq!(cut(&f, sq).rect, [504.0, 294.0, 1416.0, 786.0]);
    // (the minimap: its rect too; no side there)
    u.core.apply(map_frame(true, 1.0, &[(2, [0.5, 0.5])]));
    let f = u.tick(&Input::default()).expect("a frame");
    let red: Vec<_> = f.list.quads.iter().filter(|q| q.color[0] > 0.5 && q.color[1] < 0.1).collect();
    assert_eq!(red.len(), 1, "the side is not drawn beside the minimap");
    assert_eq!(cut(&f, red[0]).rect, map, "cut to the minimap's rect");
    assert_eq!(cut(&f, red[0]).radii, [0.0; 4], "its corners square");
    assert!(u.core.hit((1, 7)).is_none());
}

/// #4048: a map root that is itself a `MapAnchor` or a `MapSide` is as wide and tall as its children, as one inside a
/// Box is, not the whole screen a root is laid out over: centred on its spot, docked inside the map's edge.
/// `map_box` says where each is drawn (the fake game's `game.ui.maps()`).
#[test]
fn a_map_root_that_is_an_anchor_or_a_side_is_placed_as_one_inside_a_box() {
    let pressable = json!(["create", 3, "Pressable", {"style": 1, "onPress": true}]);
    let style = json!(["style", 1, {"size": {"width": 40, "height": 20}, "background": "#ff0000"}]);
    let mut u = Ui::new();
    u.commit(json!([style, ["create", 1, "MapAnchor", {"mapPage": "Field", "mapXz": [0, 0]}], pressable,
        ["insert", 1, 3, 0], ["mount", 1, "map", {"map": "pause"}]]));
    u.core.apply(map_frame(false, 1.0, &[(1, [0.5, 0.5])]));
    u.tick(&Input::default());
    assert_eq!(u.core.hit((1, 3)).map(|h| h.rect), Some([940.0, 530.0, 980.0, 550.0]), "centred on (960, 540)");
    assert_eq!(u.core.map_box((1, 1)), Some([940.0, 530.0, 980.0, 550.0]), "drawn there");
    // (its spot off the map: hidden, drawn nowhere)
    u.core.apply(map_frame(false, 1.0, &[]));
    u.tick(&Input::default());
    assert_eq!(u.core.map_box((1, 1)), None);
    let mut u = Ui::new();
    u.commit(json!([style, ["create", 1, "MapSide", null], pressable, ["insert", 1, 3, 0],
        ["mount", 1, "map", {"map": "pause"}]]));
    u.core.apply(map_frame(false, 1.0, &[]));
    u.tick(&Input::default());
    // (docked inside the pause map's area against its right edge, 24 px in from it and from its top)
    assert_eq!(u.core.hit((1, 3)).map(|h| h.rect), Some([1376.0, 294.0, 1416.0, 314.0]));
    assert_eq!(u.core.map_box((1, 1)), Some([1376.0, 294.0, 1416.0, 314.0]));
}

#[test]
fn a_map_root_fades_with_its_map() {
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    let f = u.tick(&Input::default()).expect("a frame");
    let red = |f: &Frame| {
        f.list.quads.iter().filter(|q| q.color[0] > 0.1 && q.color[1] < 0.01).map(|q| q.color[3]).fold(0.0, f32::max)
    };
    assert!((red(&f) - 1.0).abs() < 1e-4);
    u.core.apply(map_frame(false, 0.5, &[(2, [0.5, 0.5])]));
    let f = u.tick(&Input::default()).expect("a frame");
    assert!((red(&f) - 0.5).abs() < 1e-4, "half faded: {}", red(&f));
}

#[test]
fn a_click_on_a_map_control_is_the_mods_and_the_rest_of_the_pause_map_the_cursors() {
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    u.tick(&Input::default());
    let o = u.core.output();
    assert!(o.hits.contains(&[480.0, 270.0, 1440.0, 810.0]), "the pause map's clicks are the UI's: {:?}", o.hits);
    assert!(o.hits.contains(&[940.0, 530.0, 980.0, 550.0]), "and its controls'");
    // (on the anchor's Pressable: its onPress, nothing for the cursor)
    click(&mut u, &Input::default(), [960.0, 540.0]);
    let evs = u.core.take_events();
    assert!(evs.iter().any(|e| e.node == 3 && e.kind == Ev::Press), "pressed: {evs:?}");
    let feed = u.core.output().map_cursor.expect("fed");
    assert_eq!((feed.mouse, feed.click), (None, false), "the mod's click is not the cursor's");
    // (elsewhere on the map: the cursor's pointer, click and wheel)
    let at = Input { pointer: [600.0, 400.0], flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, wheel: [0.0, -2.0], ..at.clone() });
    u.tick(&Input { released: button::LEFT, ..at.clone() });
    let feed = u.core.output().map_cursor.expect("fed");
    assert_eq!(
        feed,
        crate::map::CursorFeed { mouse: Some([600.0, 400.0]), wheel: -2, click: true },
        "two ticks add up"
    );
    assert_eq!(u.core.output().map_cursor, None, "given once");
    // (off the map: no pointer for the cursor)
    u.tick(&Core::pointer_input([100.0, 100.0]));
    assert_eq!(u.core.output().map_cursor.and_then(|f| f.mouse), None);
    // (the minimap has no cursor: nothing fed, nothing of the picture taken)
    u.core.apply(map_frame(true, 1.0, &[]));
    u.tick(&Core::pointer_input([600.0, 400.0]));
    assert_eq!(u.core.output().map_cursor, None);
    assert!(!u.core.output().hits.contains(&[480.0, 270.0, 1440.0, 810.0]));
}

#[test]
fn the_insert_menu_open_over_the_pause_map_feeds_its_cursor_nothing() {
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    u.tick(&Input::default());
    let _ = u.core.output();
    let at = Input { pointer: [600.0, 400.0], flags: flag::POINTER_IN | flag::MENU_OPEN, ..Input::default() };
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at });
    assert_eq!(u.core.output().map_cursor.and_then(|f| f.mouse.zip(Some(f.click))), None, "the menu's");
}

#[test]
fn the_map_cursors_reticle_is_drawn_over_the_map_roots_uncut_while_the_cursor_is_on() {
    let mut u = Ui::new();
    // (no map root: the reticle alone, at the cursor's point)
    u.core.apply(map_frame(false, 1.0, &[]));
    let f = u.tick(&Input::default()).expect("a frame for the reticle");
    assert_eq!(f.roots.len(), 1);
    let ring = f.list.quads[f.roots[0].first as usize];
    let c = [(ring.rect[0] + ring.rect[2]) * 0.5, (ring.rect[1] + ring.rect[3]) * 0.5];
    assert_eq!(c, [1728.0, 972.0], "on the cursor's point (0.9, 0.9 of the picture)");
    assert_eq!(f.list.clips[ring.clip as usize].rect, [0.0; 4], "uncut (clip 0): off the map's area too");
    // (the cursor moves: a new frame, the reticle moved; still: no frame)
    assert!(u.tick(&Input::default()).is_none(), "nothing moved");
    let Msg::Map(m) = map_frame(false, 1.0, &[]) else { unreachable!() };
    let mut m = (*m).clone();
    m.views[0] = m.views[0].map(|v| crate::map::MapView { cursor: Some([0.5, 0.5]), ..v });
    u.core.apply(Msg::Map(Arc::new(m)));
    let f = u.tick(&Input::default()).expect("the reticle moved");
    let ring = f.list.quads[f.roots[0].first as usize];
    assert_eq!([(ring.rect[0] + ring.rect[2]) * 0.5, (ring.rect[1] + ring.rect[3]) * 0.5], [960.0, 540.0]);
    // (over a map root: after its group)
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    let f = u.tick(&Input::default()).expect("a frame");
    assert_eq!(f.roots.last().map(|r| r.key), Some(u64::MAX), "the reticle last, over the map root");
    // (the cursor off, or the minimap: none)
    u.core.apply(map_frame(true, 1.0, &[]));
    let f = u.tick(&Input::default()).expect("a frame");
    assert!(f.roots.iter().all(|r| r.key != u64::MAX));
}

/// The system's pointer hides over the pause map while the built-in map cursor is on, its reticle the pointer there
/// (#4048: both showed side by side); over a map root's control it is the control's, off the map the arrow, and with the
/// cursor off (or on the minimap) the arrow again.
#[test]
fn the_pointer_hides_over_the_pause_map_while_its_cursor_is_on() {
    use crate::input::cursor as c;
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    u.tick(&Input::default());
    let at = |p: [f32; 2]| Input { pointer: p, flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&at([600.0, 400.0]));
    assert_eq!(u.core.output().cursor, c::NONE, "over the map, the cursor on");
    let b = u.core.hit((1, 3)).map(|h| h.visible).expect("the anchor's control");
    u.tick(&at([(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]));
    assert_eq!(u.core.output().cursor, c::POINTER, "over a map root's Pressable: a hand");
    u.tick(&at([100.0, 100.0]));
    assert_eq!(u.core.output().cursor, c::DEFAULT, "off the map");
    u.core.apply(map_frame(true, 1.0, &[]));
    u.tick(&at([600.0, 400.0]));
    assert_eq!(u.core.output().cursor, c::DEFAULT, "the minimap: no cursor of its own");
}

/// A mouse resting over the pause map gives the cursor no pointer: the stick moves it until the mouse moves again (or
/// clicks); a move between presents is kept until one takes it.
#[test]
fn a_still_mouse_over_the_pause_map_leaves_the_cursor_to_the_stick() {
    let mut u = map_ui("pause");
    u.core.apply(map_frame(false, 1.0, &[(2, [0.5, 0.5])]));
    u.tick(&Input::default());
    let _ = u.core.output();
    let at = Input { pointer: [600.0, 400.0], flags: flag::POINTER_IN, ..Input::default() };
    u.tick(&at);
    assert_eq!(u.core.output().map_cursor.and_then(|f| f.mouse), Some([600.0, 400.0]), "moved there");
    u.tick(&at);
    u.tick(&at);
    assert_eq!(u.core.output().map_cursor.and_then(|f| f.mouse), None, "resting: the stick's");
    // (a move, then a still tick before the present: the move kept)
    let moved = Input { pointer: [610.0, 400.0], ..at.clone() };
    u.tick(&moved);
    u.tick(&moved);
    assert_eq!(u.core.output().map_cursor.and_then(|f| f.mouse), Some([610.0, 400.0]));
    // (a click where it rests: the pointer with it)
    u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..moved.clone() });
    let feed = u.core.output().map_cursor.expect("fed");
    assert_eq!((feed.mouse, feed.click), (Some([610.0, 400.0]), true));
}

/// A map control reaching past the minimap's edge takes no press there, and the host is not told to capture the
/// pointer there; on the map it is the control's.
#[test]
fn a_minimap_controls_part_past_the_map_takes_no_clicks() {
    let mut u = map_ui("minimap");
    // (the anchor's 40 x 20 Pressable centred on the map's top-left corner: the map 480..1440 x 270..810)
    u.core.apply(map_frame(true, 1.0, &[(2, [480.0 / 1920.0, 270.0 / 1080.0])]));
    u.tick(&Input::default());
    assert_eq!(u.core.hit((1, 3)).map(|h| h.rect), Some([460.0, 260.0, 500.0, 280.0]));
    let (past, on) = ([470.0, 265.0], [490.0, 275.0]);
    click(&mut u, &Input::default(), past);
    let evs = u.core.take_events();
    assert!(!evs.iter().any(|e| e.node == 3 && e.kind == Ev::Press), "no press past the map: {evs:?}");
    let hits = u.core.output().hits;
    assert!(!hits.iter().any(|r| crate::map::in_rect(*r, past)), "no capture there: {hits:?}");
    assert!(hits.iter().any(|r| crate::map::in_rect(*r, on)), "captured on the map: {hits:?}");
    click(&mut u, &Input::default(), on);
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
    // (pressed on the map, let go past its edge: no onPress)
    u.tick(&Input {
        pointer: on,
        pressed: button::LEFT,
        buttons: button::LEFT,
        flags: flag::POINTER_IN,
        ..Input::default()
    });
    u.tick(&Input { pointer: past, released: button::LEFT, flags: flag::POINTER_IN, ..Input::default() });
    assert!(!u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press), "let go past the map");
}

/// The host tests each click at its own point against the rects the UI last gave, computed wherever the pointer was
/// then: on the minimap, for a control across the map's edge, the host's answer (captured or the game's) and the UI's
/// (a press or none) agree for every click, wherever the pointer was when the rects were made.
#[test]
fn the_hosts_capture_and_the_uis_press_agree_for_a_click_away_from_where_the_rects_were_made() {
    let map = [480.0, 270.0, 1440.0, 810.0];
    // (the box across the map's top-left corner)
    let frame = || map_frame(true, 1.0, &[(2, [480.0 / 1920.0, 270.0 / 1080.0])]);
    let (corner, inner) = ([470.0, 265.0], [490.0, 275.0]);
    assert!(!crate::map::inside(map, corner) && crate::map::inside(map, inner));
    let far = [1300.0, 700.0];
    for (made_at, click_at) in [(corner, inner), (far, corner), (inner, corner), (far, inner), (corner, corner)] {
        let mut u = map_ui("minimap");
        u.core.apply(frame());
        u.tick(&Input::default());
        // (the rects made with the pointer at `made_at`)
        u.tick(&Core::pointer_input(made_at));
        let hits = u.core.output().hits;
        let host_takes = hits.iter().any(|r| crate::map::in_rect(*r, click_at));
        // (the click at its own point: given to the UI, as the host would only when it takes it; the UI's answer)
        click(&mut u, &Input::default(), click_at);
        let pressed = u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press);
        assert_eq!(host_takes, pressed, "rects made at {made_at:?}, click at {click_at:?}: {hits:?}");
        let should = click_at == inner;
        assert_eq!(pressed, should, "made at {made_at:?}, click at {click_at:?}");
    }
}

/// A PNG a mod's map layers name is one of its UI images (`api::services::ui`) and can be ready before the mod's first
/// batch (#3999): an Image node naming it draws it once a batch makes one, and it is let go when no longer named.
#[test]
fn an_image_ready_before_its_mods_first_batch_shows_and_is_let_go() {
    let mut u = Ui::new();
    let src: Arc<str> = Arc::from("icons/cow.png");
    let rgba: Arc<[u8]> = Arc::from([255u8; 16]);
    u.core.apply(Msg::Image { mod_serial: 1, src: Arc::clone(&src), id: 7, width: 2, height: 2, rgba });
    u.commit(json!([["style", 1, {"size": {"width": 40, "height": 40}}],
        ["create", 1, "Image", {"style": 1, "src": "icons/cow.png"}], ["mount", 1, "hud", null]]));
    let f = u.tick(&Input::default()).expect("a frame");
    assert_eq!(u.core.image_of((1, 1)), Some((Arc::clone(&src), Some([2, 2]))), "the UI thread has its pixels");
    assert!(f.list.textures.contains(&Texture::Image(7)), "drawn with them, not the placeholder");
    assert_eq!((&*u.core.mods[&1].id, &*u.core.mods[&1].name), ("test", "Test"), "the batch names the document");
    u.commit(json!([["unmount", 1], ["remove", 1]]));
    u.core.apply(Msg::ImageGone { mod_serial: 1, src });
    let f = u.tick(&Input::default()).expect("a frame without it");
    assert_eq!(f.dropped_images, [7], "the renderer told");
    assert!(!u.core.images.contains_key(&7), "let go");
}

/// The action wraps above Back, overlapping the bottom of the hosted page.
#[test]
fn pause_clipped_controls_cannot_claim_focus_or_a_click_on_their_row() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 60, "height": 60}, "overflow": "hidden", "flexDirection":"row"}],
        ["style", 2, {"size": {"width": 80, "height": 45}, "flexShrink": 0}],
        ["create", 1, "Box", null], ["create", 2, "Box", {"style": 1}],
        ["create", 3, "Box", {"style": 2}],
        ["create", 4, "Pressable", {"style": 2, "onPress": true, "autoFocus": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&frame);
    let p = middle(u.core.hit((1, 4)).unwrap().rect);
    assert_ne!(u.core.focus, Some((1, 4)));
    click(&mut u, &frame, p);
    click(&mut u, &frame, [p[0] - 90.0, p[1]]);
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
}

#[test]
fn pause_viewport_clipping_cancels_active_input_but_keeps_the_exposed_part_live() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 140, "height": 46}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "onPress": true, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&frame);
    let [x, y] = middle(u.core.hit((1, 2)).unwrap().rect);
    let p = [x, y - 5.0];
    u.tick(&Input { pointer: p, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    frame.host.as_mut().unwrap().pause_viewport = Some([100.0, y, 900.0, 670.0]);
    u.tick(&Input { pointer: p, released: button::LEFT, ..frame.clone() });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    click(&mut u, &frame, [x, y + 5.0]);
    assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    frame.host.as_mut().unwrap().pause_viewport = Some([100.0, y + 60.0, 900.0, 670.0]);
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
}

#[test]
fn pause_covered_autofocus_and_keyboard_confirm_go_to_the_visible_control() {
    let mut u = Ui::new();
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    let [x, y] = middle(u.core.pause_footer.hit_rects().next().unwrap());
    frame.host.as_mut().unwrap().rect = [x - 8.0, y - 78.0, x + 70.0, y + 15.0];
    u.commit(json!([
        ["style", 1, {"size": {"width": 10, "height": 70}}],
        ["style", 2, {"size": {"width": 10, "height": 10}}],
        ["style", 3, {"flexDirection": "column"}],
        ["create", 1, "Box", {"style": 3}], ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["create", 3, "Pressable", {"style": 2, "onPress":true, "autoFocus":true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    u.tick(&frame);
    u.tick(&frame);
    assert_eq!(u.core.focus, Some((1, 2)));
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    let pressed: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Press).map(|e| e.node).collect();
    assert_eq!(pressed, [2]);
}

#[test]
fn pause_scrolling_can_reveal_a_control_but_confirm_waits_until_it_shows() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 60}, "flexShrink": 0}],
        ["create", 1, "Box", null], ["create", 2, "Scroll", {"style": 1}],
        ["create", 3, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
        ["create", 4, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    assert_eq!(u.core.focus, Some((1, 4)));
    let confirm = Input { nav: navb::CONFIRM, dt: 0.0, ..frame.clone() };
    u.tick(&confirm);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    u.tick(&Input { dt: 1.0, ..frame });
    u.tick(&confirm);
    assert!(u.core.take_events().iter().any(|e| e.node == 4 && e.kind == Ev::Press));
}

#[test]
fn pause_confirm_checks_the_selected_list_row_within_the_visible_list() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 100, "height": 120}}],
        ["create", 1, "Box", null],
        ["create", 2, "List", {"style": 1, "autoFocus": true, "onPress": true, "itemSize": 40, "count": 3, "selected": 0}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    let top = u.core.hit((1, 2)).unwrap().rect[1];
    frame.host.as_mut().unwrap().pause_viewport = Some([100.0, top + 41.0, 900.0, 670.0]);
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press));
}

#[test]
fn scaled_pause_list_rows_match_their_painted_positions() {
    for (parent, list) in [(0.5, 1.0), (1.0, 2.0)] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"scale": parent}],
            ["style", 2, {"size": {"width": 120, "height": 120}, "scale": list}],
            ["create", 1, "Box", {"style": 1}],
            ["create", 2, "List", {"style": 2, "autoFocus": true, "onPress": true,
                "count": 5, "itemSize": 40, "selected": 2}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let mut frame = overlapping_pause_footer();
        u.tick(&frame);
        let [left, top, right, bottom] = u.core.hit((1, 2)).unwrap().rect;
        let row = (bottom - top) / 3.0;
        u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
        assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press && e.payload == Payload::Number(2.0)));

        // The third row is covered between pressing it and releasing over the second row.
        let x = f32::midpoint(left, right);
        let second = [x, top + 1.5 * row];
        u.tick(&Input { pointer: [x, top + 2.5 * row], pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
        frame.host.as_mut().unwrap().pause_viewport = Some([100.0, 100.0, 900.0, top + 2.0 * row - 1.0]);
        u.tick(&Input { pointer: second, released: button::LEFT, ..frame.clone() });
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
        u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
        click(&mut u, &frame, second);
        assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press && e.payload == Payload::Number(1.0)));

        frame.host.as_mut().unwrap().pause_viewport = None;
        let down = Input { nav: navb::DOWN, ..frame };
        u.tick(&down);
        assert_eq!(u.core.scroll_target((1, 2)), 0.0);
        u.tick(&down);
        assert_eq!(u.core.scroll_target((1, 2)), 40.0);
    }
}

#[test]
fn pause_controls_stop_listening_when_the_page_is_hidden() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120,"height":40}}],
        ["create", 1, "Box", null], ["create", 2, "Keybind", {"style": 1, "onChange": true, "autoFocus":true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    assert_eq!(u.core.widgets.listening, Some((1, 2)));
    let mut delayed = u.core.output();
    delayed.retain_pause_hits(0, None);
    assert_eq!(delayed.flags & (out::FOCUS | out::LISTENS), 0);
    frame.host.as_mut().unwrap().pause_alpha = Some(0.0);
    u.tick(&Input { pressed: button::LEFT, ..frame });
    assert_eq!(u.core.widgets.listening, None);
    assert!(u.core.output().hits.is_empty());
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change));
}

#[test]
fn a_fading_mounted_page_has_no_hit_box_before_it_accepts_input() {
    let (mut u, mut frame) = pause_with_window(false, "Pressable");
    let host = frame.host.as_mut().unwrap();
    host.pause_alpha = Some(0.4);
    host.pause_input_page = None;
    u.tick(&frame);
    assert_eq!(u.core.output().hits, [u.core.window_frame((1, 10)).unwrap()]);
}

#[test]
fn removing_pause_content_releases_its_input_without_a_tab_change() {
    for (kind, capture) in [("Keybind", out::LISTENS), ("TextInput", out::TEXT)] {
        for unmount in [false, true] {
            let mut u = Ui::new();
            u.commit(json!([
                ["style", 1, {"size": {"width": 160, "height": 50}}],
                ["create", 1, "Box", null], ["create", 2, "Box", null],
                ["create", 3, kind, {"style": 1, "onChange": true, "autoFocus": true}],
                ["insert", 2, 3, 0], ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
            ]));
            let frame = overlapping_pause_footer();
            u.tick(&frame);
            u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
            assert_ne!(u.core.output().flags & capture, 0, "{kind} takes input");
            u.commit(if unmount { json!([["unmount", 1], ["remove", 1]]) } else { json!([["remove", 2]]) });
            u.tick(&frame);
            assert_eq!(u.core.output().flags & (capture | out::FOCUS), 0, "{kind}, unmount = {unmount}");
            let action = middle(u.core.pause_footer.hit_rects().next().unwrap());
            click(&mut u, &frame, action);
            assert_eq!(u.core.output().pause_actions, [(7, 8)], "the footer gets the first click");
        }
    }
}

#[test]
fn pause_scrolling_yields_to_a_sibling_button_only_where_it_covers_the_view() {
    for height in [120, 60] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 200, "height": 120}}],
            ["style", 2, {"size": {"width": 200, "height": 480}, "flexShrink": 0}],
            ["style", 3, {"size": {"width": 200, "height": height}, "translate": {"x": 0, "y": -120}}],
            ["style", 4, {"flexDirection": "column"}],
            ["create", 1, "Box", {"style": 4}], ["create", 2, "Scroll", {"style": 1}],
            ["create", 3, "Pressable", {"style": 2, "onPress": true}],
            ["create", 4, "Pressable", {"style": 3, "onPress": true, "autoFocus": true}],
            ["insert", 2, 3, 0], ["insert", 1, 2, 0], ["insert", 1, 4, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let view = (1, 2);
        assert!(u.core.scroll_most(view) > 120.0);
        let visible = u.core.hit(view).unwrap().visible;
        let track = paint::scrollbar_track(visible, u.core.scale_of(view));
        let at = |fraction| [middle(track)[0], track[1] + (track[3] - track[1]) * fraction];
        let covered = at(0.4);
        let button = u.core.hit((1, 4)).unwrap().visible;
        assert!(inside(button, covered));
        click(&mut u, &frame, covered);
        assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press && e.node == 4));
        u.tick(&Input { pointer: covered, wheel: [0.0, -1.0], ..frame.clone() });
        assert_eq!(u.core.scroll_of(view), (0.0, 0.0));
        if height == 120 {
            assert!(!u.core.control_hits((1, 1), true).iter().any(|h| h.id == 2));
        } else {
            // A scroller's own button does not cover its scrollbar or take its wheel.
            let exposed = at(0.8);
            assert!(!inside(button, exposed));
            u.tick(&Input { pointer: exposed, wheel: [0.0, -1.0], ..frame.clone() });
            assert!(u.core.scroll_of(view).1 > 0.0);
            u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
            let before = u.core.scroll_of(view);
            assert!(before.0 > 0.0);
            u.tick(&Input { pointer: covered, buttons: button::LEFT, ..frame });
            assert_eq!(u.core.scroll_of(view), before, "the covered part cancels a thumb drag");
        }
    }
}

#[test]
fn a_pause_list_cannot_confirm_a_row_hidden_by_a_sibling() {
    for rows in [1, 2] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 120, "height": rows * 50}}],
            ["style", 2, {"size": {"width": 120, "height": 50}, "translate": {"x": 0, "y": -50 * rows}}],
            ["style", 3, {"flexDirection": "column"}],
            ["create", 1, "Box", {"style": 3}],
            ["create", 2, "List", {"style": 1, "autoFocus": true, "onPress": true,
                "count": rows, "itemSize": 50, "selected": 0, "first": rows - 1}],
            ["create", 3, "Pressable", {"style": 2, "onPress": true}],
            ["create", 4, "Pressable", {"onPress": true}], ["insert", 2, 4, 0],
            ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let confirm = Input { nav: navb::CONFIRM, ..frame.clone() };
        u.tick(&confirm);
        let pressed: Vec<_> =
            u.core.take_events().into_iter().filter(|e| e.kind == Ev::Press).map(|e| e.node).collect();
        if rows == 1 {
            assert_eq!(pressed, [3], "only the button can take focus");
        } else {
            assert!(pressed.is_empty(), "the list is exposed but its selected row is not");
            u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
            u.tick(&confirm);
            assert!(
                u.core
                    .take_events()
                    .iter()
                    .any(|e| { e.kind == Ev::Press && e.node == 2 && e.payload == Payload::Number(1.0) })
            );
            // The last row's own button leaves the list navigable and still takes pointer clicks.
            let button = middle(u.core.hit((1, 4)).unwrap().rect);
            click(&mut u, &frame, button);
            assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press && e.node == 4));
        }
    }
}

#[test]
fn pause_only_the_frontmost_of_two_stacked_buttons_is_actionable() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["style", 2, {"size": {"width": 120, "height": 50}, "translate":{"x":0,"y":-50}}],
        ["style", 3, {"flexDirection": "column"}],
        ["create", 1, "Box", {"style":3}],
        ["create", 2, "Pressable", {"style":1, "autoFocus":true, "onPress":true}],
        ["create", 3, "Pressable", {"style":2, "onPress":true}],
        ["insert",1,2,0], ["insert",1,3,0], ["mount",1,"pause",{"id":"test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&frame);
    let front = u.core.hit((1, 3)).unwrap().visible;
    assert_eq!(front, u.core.hit((1, 2)).unwrap().visible);
    assert_eq!(u.core.focus, Some((1, 3)));
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    click(&mut u, &frame, middle(front));
    let pressed: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Press).map(|e| e.node).collect();
    assert_eq!(pressed, [3, 3]);
}

#[test]
fn a_pause_canvas_takes_the_covered_part_of_a_drag_handle() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"flexDirection":"column"}],
        ["style", 2, {"size":{"width":120,"height":50}}],
        ["style", 3, {"size":{"width":60,"height":50},"translate":{"x":0,"y":-100}}],
        ["create", 1, "Box", {"style":1}],
        ["create", 2, "Box", {"style":1,"onReorder":true,"onGrab":true}],
        ["create", 3, "Box", {"style":2,"part":"handle"}],
        ["create", 4, "Box", {"style":2,"part":"handle"}],
        ["create", 5, "Canvas", {"style":3,"onPointer":true}],
        ["insert",1,2,0], ["insert",2,3,0], ["insert",2,4,0], ["insert",1,5,0],
        ["mount",1,"pause",{"id":"test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    let handle = u.core.hit((1, 3)).unwrap().visible;
    let canvas = u.core.hit((1, 5)).unwrap().visible;
    let covered = middle(canvas);
    let exposed = [(canvas[2] + handle[2]) * 0.5, covered[1]];
    assert!(inside(handle, covered) && inside(handle, exposed) && !inside(canvas, exposed));
    click(&mut u, &frame, covered);
    let events = u.core.take_events();
    assert!(events.iter().any(|e| e.node == 5 && matches!(e.payload, Payload::Pointer(_, _, "down"))));
    assert!(!events.iter().any(|e| matches!(e.kind, Ev::Grab | Ev::Reorder)));
    u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame });
    assert_eq!(moves(&mut u), [held(0)]);
}

#[test]
fn a_pause_drag_cannot_change_a_value_under_a_sibling_button() {
    for (kind, props) in [
        ("Compare", json!({"style": 1, "value": 0, "onChange": true})),
        ("Slider", json!({"style": 1, "value": 0, "max": 10, "onChange": true, "commitOnRelease": true})),
    ] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 200, "height": 60}}],
            ["style", 2, {"size": {"width": 100, "height": 60}, "translate": {"x": 100, "y": -60}}],
            ["style", 3, {"flexDirection": "column"}],
            ["create", 1, "Box", {"style": 3}],
            ["create", 2, kind, props],
            ["create", 3, "Pressable", {"style": 2, "onPress": true}],
            ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let control = u.core.hit((1, 2)).unwrap().visible;
        let button = u.core.hit((1, 3)).unwrap().visible;
        let covered = middle(button);
        let exposed = [(control[0] + button[0]) * 0.5, covered[1]];
        assert!(inside(control, covered) && inside(control, exposed) && !inside(button, exposed));
        u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
        assert!(u.core.widgets.drag.is_some(), "{kind} takes the drag");
        u.tick(&Input { pointer: covered, released: button::LEFT, ..frame });
        assert!(!u.core.widgets.pending.contains_key(&(1, 2)));
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change || e.kind == Ev::Press), "{kind}");
    }
}

#[test]
fn a_pause_button_disabled_before_repaint_ignores_release_and_confirm() {
    for release in [false, true] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 160, "height": 50}}],
            ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let pointer = middle(u.core.hit((1, 2)).unwrap().visible);
        assert_eq!(u.core.focus, Some((1, 2)));
        if release {
            u.tick(&Input { pointer, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
            assert_eq!(u.core.press, Some((1, 2)));
        }
        u.commit(json!([["set", 2, {"style": 1, "onPress": true, "disabled": true}]]));
        u.tick(&if release {
            Input { pointer, released: button::LEFT, ..frame }
        } else {
            Input { nav: navb::CONFIRM, ..frame }
        });
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press), "release = {release}");
    }
}

#[test]
fn a_superseded_live_tick_cannot_steer_the_first_recorded_confirm() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 180, "height": 50}}],
        ["style", 2, {"flexDirection": "column"}],
        ["create", 1, "Box", {"style": 2}],
        ["create", 2, "Pressable", {"style": 1, "onPress": true, "autoFocus": true}],
        ["create", 3, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    for (next, expected) in [(Some((1, 3)), 2), (None, 3)] {
        let before = u.core.pause_focus().unwrap();
        u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
        if let Some(key) = next {
            assert_eq!(u.core.focus, Some(key));
        } else {
            assert_eq!(u.core.pause_footer.focus_key(), Some(8));
        }
        u.core.undo_pause_focus(before);
        assert!(u.core.pause_footer.focus_key().is_none());
        frame.host.as_mut().unwrap().pause_playback = true;
        frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
        u.tick(&frame);
        let nodes: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Press).map(|e| e.node).collect();
        assert_eq!(nodes, [expected]);
        if next.is_some() {
            frame.host.as_mut().unwrap().pause_playback = false;
            frame.host.as_mut().unwrap().pause_nav = None;
            u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
        }
    }
}

#[test]
fn a_superseded_tick_restores_the_selected_list_row_and_uncontrolled_tab() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 200, "height": 120}}],
        ["create", 1, "Box", null],
        ["create", 2, "List", {"style": 1, "autoFocus": true, "onPress": true, "onChange": true,
            "itemSize": 40, "count": 3, "selected": 0}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    for row in [0, 1] {
        let before = u.core.pause_focus().unwrap();
        u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
        assert_eq!(changes(&mut u), [Payload::Number(f64::from(row + 1))]);
        u.core.undo_pause_focus(before);
        frame.host.as_mut().unwrap().pause_playback = true;
        frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
        u.tick(&frame);
        assert!(
            u.core
                .take_events()
                .iter()
                .any(|e| { e.node == 2 && e.kind == Ev::Press && e.payload == Payload::Number(f64::from(row)) })
        );
        frame.host.as_mut().unwrap().pause_playback = false;
        frame.host.as_mut().unwrap().pause_nav = None;
        u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
        u.core.take_events();
    }

    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 300, "height": 80}}],
        ["create", 1, "Box", null], ["create", 2, "Tabs", {"style": 1, "titles": ["A", "B"], "onChange": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    u.tick(&frame);
    u.core.set_focus(Some((1, 2)));
    let before = u.core.pause_focus().unwrap();
    u.tick(&Input { nav: navb::RIGHT, ..frame.clone() });
    assert_eq!(changes(&mut u), [Payload::Number(1.0)]);
    u.core.undo_pause_focus(before);
    frame.host.as_mut().unwrap().pause_playback = true;
    frame.host.as_mut().unwrap().pause_nav = Some(navb::RIGHT);
    u.tick(&frame);
    assert_eq!(changes(&mut u), [Payload::Number(1.0)]);
}

#[test]
fn bound_confirm_follows_earlier_focus_changes_without_reading_worker_output() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 180, "height": 50}}],
        ["create", 1, "Box", null],
        ["create", 2, "Choice", {"style": 1, "options": ["One", "Two"], "value": 0, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    let footer = frame.host.as_mut().unwrap().pause_footer.as_mut().unwrap();
    let mut actions = footer.actions.to_vec();
    actions.push(crate::pause_footer::Action { id: 9, label: "Read".into(), enabled: true, hint: None });
    footer.actions = actions.into();
    let mut send = |u: &mut Ui, buttons, binding| {
        let host = frame.host.as_mut().unwrap();
        host.pause_nav = Some(buttons);
        host.pause_confirm = binding;
        u.tick(&frame);
    };
    send(&mut u, 0, None);
    send(&mut u, navb::DOWN, None);
    send(&mut u, navb::CONFIRM, Some(9));
    assert_eq!(u.core.output().pause_actions, [(7, 8)], "the newly focused button wins over the shortcut");
    send(&mut u, navb::UP, None);
    send(&mut u, navb::CONFIRM, Some(9));
    assert_eq!(u.core.output().pause_actions, [(7, 9)], "Up returned to the body");
    send(&mut u, navb::CONFIRM, None);
    assert!(u.core.widgets.popup.is_some());
    send(&mut u, navb::BACK, None);
    assert!(u.core.widgets.popup.is_none());
    assert_eq!(u.core.output().pause_navigation, None);
    send(&mut u, navb::BACK, None);
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::ControllerBack)));
}

#[test]
fn a_pause_focus_row_keeps_back_until_its_dropdown_and_then_the_row_have_closed() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 180, "height": 50}}],
        ["create", 1, "Box", {"focusRow": true, "focusEnter": true}],
        ["create", 2, "Choice", {"style": 1, "options": ["One", "Two"], "value": 0, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    let mut go = |nav| {
        u.tick(&Input { nav, ..frame.clone() });
        let out = u.core.output();
        (u.core.pause_back_focus(), out.flags & out::DROPDOWN != 0, u.core.entered().is_some())
    };
    assert_eq!(go(0), (None, false, false));
    assert_eq!(go(navb::CONFIRM), (Some(7), false, true), "the row owns Back");
    assert_eq!(go(navb::CONFIRM), (Some(7), true, true), "the dropdown opens");
    assert_eq!(go(navb::BACK), (Some(7), false, true), "only the dropdown closes");
    assert_eq!(go(navb::BACK), (None, false, false), "the next Back belongs to the game");
}

#[test]
fn a_pause_focus_row_cannot_keep_back_across_visits() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 180, "height": 50}}],
        ["create", 1, "Box", {"focusRow": true, "focusEnter": true}],
        ["create", 2, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    assert_eq!(u.core.entered(), Some((1, 1)));
    frame.host.as_mut().unwrap().pause_input_page = Some(8);
    u.tick(&frame);
    assert_eq!(u.core.entered(), None);
    assert_eq!(u.core.pause_back_focus(), None);
}

#[test]
fn live_back_cancels_the_pause_capture_without_a_game_pad_read() {
    for (kind, capture) in [("Keybind", out::LISTENS), ("TextInput", out::TEXT)] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 160, "height": 50}}],
            ["create", 1, "Box", null],
            ["create", 2, kind, {"style": 1, "onChange": true, "autoFocus": true}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let mut frame = overlapping_pause_footer();
        u.tick(&frame);
        for keys in [vec![], vec![vk::ESCAPE]] {
            frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
            u.tick(&frame);
            let mut delayed = u.core.output();
            delayed.retain_pause_hits(0, Some(7));
            assert_ne!(delayed.flags & capture, 0, "a stall keeps the same editor");
            delayed.retain_pause_hits(0, Some(8));
            assert_eq!(delayed.flags & (out::FOCUS | capture), 0, "the next visit cannot own the edit");
            assert_eq!(delayed.ime_rect, [0.0; 4]);
            frame.host.as_mut().unwrap().pause_nav = Some(0);
            let nav = if keys.is_empty() { navb::BACK } else { 0 };
            u.tick(&Input { nav, keys, ..frame.clone() });
            let result = u.core.output();
            assert_eq!(result.flags & capture, 0, "{kind}");
            assert_eq!(result.pause_navigation, None);
            assert_eq!(result.pause_cancelled, Some(7));
        }
        let host = frame.host.as_mut().unwrap();
        host.pause_playback = true;
        host.pause_nav = Some(navb::CONFIRM);
        u.tick(&frame);
        assert_ne!(u.core.output().flags & capture, 0);
        frame.host.as_mut().unwrap().pause_nav = Some(0);
        u.tick(&Input { nav: navb::BACK, keys: vec![vk::ESCAPE], ..frame.clone() });
        assert_ne!(u.core.output().flags & capture, 0, "live Back cannot interrupt playback");
        frame.host.as_mut().unwrap().pause_cancel = true;
        u.tick(&frame);
        let result = u.core.output();
        assert_eq!(result.flags & capture, 0);
        assert_eq!(result.pause_cancelled, None);
        u.tick(&frame);
        assert_eq!(u.core.output().pause_navigation, None, "a missing capture must not close the menu");
        if kind == "Keybind" {
            assert!(changes(&mut u).is_empty());
        }
    }
}

#[test]
fn a_pause_footer_cover_prevents_picking_up_or_dropping_a_row() {
    let mut u = Ui::new();
    let mut covered = overlapping_pause_footer();
    u.tick(&covered);
    let button = u.core.pause_footer.hit_rects().next().unwrap();
    let [x, y] = middle(button);
    covered.host.as_mut().unwrap().rect = [x - 8.0, y - 8.0, x + 70.0, y + 50.0];
    let mut exposed = covered.clone();
    exposed.host.as_mut().unwrap().pause_footer.as_mut().unwrap().actions = Arc::from([]);
    u.commit(json!([
        ["style", 1, {"flexDirection": "column"}],
        ["style", 2, {"size": {"width": 10, "height": 10}}],
        ["create", 1, "Box", null], ["create", 2, "Box", {"style": 1, "onReorder": true, "onGrab": true}],
        ["create", 3, "Pressable", {"style": 2, "autoFocus": true}],
        ["create", 4, "Pressable", {"style": 2}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    u.tick(&exposed);
    let row = u.core.hit((1, 3)).unwrap().visible;
    assert_eq!(crate::draw::intersect(row, button), row);
    assert_eq!(u.core.focus, Some((1, 3)));
    u.tick(&Input { nav: navb::REORDER, ..covered.clone() });
    assert!(moves(&mut u).is_empty());
    u.tick(&Input { nav: navb::REORDER, ..exposed.clone() });
    assert_eq!(moves(&mut u), [held(0)]);
    u.tick(&Input { nav: navb::DOWN, ..exposed.clone() });
    u.tick(&Input { nav: navb::CONFIRM, ..covered });
    assert_eq!(moves(&mut u), [held(-1)], "cancel the hold without committing the move");
    u.commit(json!([["set", 3, {"style": 2, "disabled": true}]]));
    u.tick(&Input { flags: exposed.flags | flag::CTRL, keys: vec![0x20], ..exposed });
    assert!(moves(&mut u).is_empty());
}

fn pause_reorder_list() -> (Ui, Input) {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"flexDirection": "column", "size": {"width": 260}}],
        ["style", 2, {"size": {"width": 200, "height": 40}}],
        ["create", 1, "Box", null], ["create", 2, "Box", {"style": 1, "onReorder": true, "onGrab": true}],
        ["create", 3, "Pressable", {"style": 2, "autoFocus": true}],
        ["create", 4, "Pressable", {"style": 2}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0],
        ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    (u, frame)
}

#[test]
fn leaving_a_pause_page_clears_the_retained_grip_without_committing_the_move() {
    let (mut u, mut frame) = pause_reorder_list();
    u.tick(&Input { nav: navb::REORDER, ..frame.clone() });
    let grab = u.core.take_events().into_iter().find(|e| e.kind == Ev::Grab).unwrap();
    assert_eq!(grab.pause_visit, Some(7));
    assert_eq!((grab.kind, grab.payload), held(0));
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    frame.host.as_mut().unwrap().pause_input_page = None;
    u.tick(&frame);
    let mut events = u.core.take_events().into_iter().filter(|e| matches!(e.kind, Ev::Grab | Ev::Reorder));
    let release = events.next().unwrap();
    assert_eq!(release.pause_visit, None, "the release must survive retirement of visit 7");
    assert_eq!((release.kind, release.payload), held(-1));
    assert!(events.next().is_none());
}

#[test]
fn clicking_a_pause_footer_action_puts_back_a_row_held_with_the_keys() {
    let (mut u, mut frame) = pause_reorder_list();
    u.tick(&Input { nav: navb::REORDER, ..frame.clone() });
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    let action = middle(u.core.pause_footer.hit_rects().next().unwrap());
    click(&mut u, &frame, action);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
    assert_eq!(moves(&mut u), [held(0), held(-1)]);

    let host = frame.host.as_mut().unwrap();
    host.pause_nav = Some(navb::CONFIRM);
    host.pause_confirm = Some(8);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
    assert!(moves(&mut u).is_empty());
}

#[test]
fn confirm_drops_a_held_pause_row_before_the_footer_shortcut() {
    let (mut u, mut frame) = pause_reorder_list();
    for nav in [navb::REORDER, navb::DOWN, navb::CONFIRM] {
        let host = frame.host.as_mut().unwrap();
        host.pause_nav = Some(nav);
        host.pause_confirm = (nav == navb::CONFIRM).then_some(8);
        u.tick(&frame);
    }
    assert!(u.core.output().pause_actions.is_empty());
    assert_eq!(moves(&mut u), [held(0), placed(0, 1), held(-1)]);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)], "the next Confirm uses the shortcut again");
}

#[test]
fn a_dropped_pause_row_no_longer_takes_back_while_settling() {
    let (mut u, mut frame) = pause_reorder_list();
    u.tick(&Input { flags: frame.flags | flag::CTRL, keys: vec![0x20], ..frame.clone() });
    assert!(u.core.widgets.reorder.as_ref().is_some_and(|r| r.released.is_none()));
    for nav in [navb::DOWN, navb::CONFIRM, navb::BACK] {
        frame.host.as_mut().unwrap().pause_nav = Some(nav);
        u.tick(&frame);
    }
    assert!(u.core.widgets.reorder.as_ref().is_some_and(|r| r.released.is_some()));
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::ControllerBack)));
}

#[test]
fn a_pause_keybind_disabled_before_repaint_rejects_the_next_key() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 160, "height": 50}}],
        ["create", 1, "Box", null], ["create", 2, "Keybind", {"style": 1, "onChange": true, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    assert_eq!(u.core.widgets.listening, Some((1, 2)));
    u.commit(json!([["set", 2, {"style": 1, "onChange": true, "disabled": true}]]));
    u.tick(&Input { keys: vec![0x10], ..frame });
    assert_eq!(u.core.widgets.listening, None);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change));
}

#[test]
fn a_pause_slider_released_behind_a_footer_button_discards_its_pending_change() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Slider", {"style": 1, "min":0, "max":10, "value":0, "step":1,
            "commitOnRelease":true, "onChange":true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    let exposed = middle(u.core.hit((1, 2)).unwrap().visible);
    let covered = middle(u.core.pause_footer.hit_rects().next().unwrap());
    u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    assert!(u.core.widgets.pending.contains_key(&(1, 2)));
    u.tick(&Input { pointer: covered, released: button::LEFT, ..frame.clone() });
    assert_eq!(u.core.widgets.drag, None);
    assert!(!u.core.widgets.pending.contains_key(&(1, 2)));
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Change));
    assert!(u.core.output().pause_actions.is_empty());
}

fn overlapping_pause_footer() -> Input {
    Input {
        flags: flag::HOSTED | flag::POINTER_IN,
        host: Some(Host {
            rect: [100.0, 100.0, 900.0, 670.0],
            mod_id: "test".into(),
            surface: 3,
            pause_page: Some(crate::ops::slot_hash("", "test")),
            pause_input_page: Some(7),
            pause_footer: Some(crate::pause_footer::Spec {
                page: 7,
                band: [750.0, 670.0, 830.0, 700.0],
                back: [765.0, 830.0],
                background: None,
                pointer_back: false,
                entry_gap: 9.0,
                top_limit: 100.0,
                style: crate::pause_footer::GuideStyle::default(),
                icon_font: None,
                actions: Arc::from([crate::pause_footer::Action {
                    id: 8,
                    label: "Details".into(),
                    enabled: true,
                    hint: None,
                }]),
                alpha: 1.0,
                interactive: true,
            }),
            ..Host::default()
        }),
        ..Input::default()
    }
}

#[test]
fn a_merged_release_belongs_only_to_the_canvas_visit_that_received_it() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 200, "height": 100}}],
        ["create", 1, "Box", null], ["create", 2, "Canvas", {"style": 1, "onPointer": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    frame.pointer = middle(u.core.hit((1, 2)).unwrap().visible);
    let release = Input { released: button::LEFT, ..frame.clone() };
    frame.host.as_mut().unwrap().pause_input_page = Some(8);
    assert!(!frame.can_absorb(&release), "end the old capture in its own tick");
    frame.absorb(release);
    u.tick(&frame);
    let up = |u: &mut Ui| u.core.take_events().into_iter().any(|e| matches!(e.payload, Payload::Pointer(_, _, "up")));
    assert!(!up(&mut u));
    u.tick(&Input { released: button::LEFT, ..frame });
    assert!(up(&mut u));
}

#[test]
fn a_host_without_native_mouse_menus_claims_back_even_on_an_empty_template() {
    let mut u = Ui::new();
    let mut frame = overlapping_pause_footer();
    let back = [798.0, 685.0];
    u.tick(&frame);
    assert!(!u.core.output().hits.iter().any(|&r| inside(r, back)));
    frame.host.as_mut().unwrap().pause_footer.as_mut().unwrap().pointer_back = true;
    u.tick(&frame);
    assert!(u.core.output().hits.iter().any(|&r| inside(r, back)), "the host must suppress the mouse binding");
    click(&mut u, &frame, back);
    let output = u.core.output();
    assert_eq!(output.pause_navigation, Some((7, PauseNavigation::Back)));
    assert!(output.pause_actions.is_empty());
}

#[test]
fn pause_hits_track_repaint_and_cover_changes_with_a_stationary_pointer() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["style", 2, {"margin": {"left": 300}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    let rect = u.core.hit((1, 2)).unwrap().visible;
    frame.pointer = middle(rect);
    let under_pointer = |u: &Ui| u.core.top_hit((1, 1), frame.pointer, &Hit::pointer_target).map(|h| h.id);
    u.tick(&frame);
    assert_eq!(under_pointer(&u), Some(2));
    u.tick(&frame);
    assert_eq!(under_pointer(&u), Some(2));
    u.commit(json!([["set", 2, {"style": [1, 2]}]]));
    u.tick(&frame);
    assert_eq!(under_pointer(&u), None);
    u.commit(json!([["set", 2, {"style": 1}]]));
    u.tick(&frame);
    assert_eq!(under_pointer(&u), Some(2));
    u.commit(json!([
        ["create", 10, "Window", {"x": rect[0], "y": rect[1], "width": 280, "height": 160}],
        ["mount", 10, "window", null]
    ]));
    u.tick(&frame);
    assert_eq!(under_pointer(&u), None);
    u.commit(json!([["unmount", 10]]));
    u.tick(&frame);
    assert_eq!(under_pointer(&u), Some(2));
}

#[test]
fn pause_blank_space_never_presses_a_nearby_button() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}, "margin": {"left": 300}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    let rect = u.core.hit((1, 2)).unwrap().visible;
    let pointer = [rect[0] - 100.0, middle(rect)[1]];
    assert_eq!(u.core.window_at(pointer), Some((1, 1)));
    click(&mut u, &frame, pointer);
    u.tick(&Input { pointer, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    let action = middle(u.core.pause_footer.hit_rects().next().unwrap());
    u.tick(&Input { pointer: action, released: button::LEFT, ..frame.clone() });
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    click(&mut u, &frame, middle(rect));
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
}

#[test]
fn a_pause_page_help_clear_the_full_queue_put_off_keeps_its_visit() {
    // (the focus leaves the pause page for a window on a frame whose queue is full: the clear its HelpLine is owed
    //  still belongs to the page's visit, so it is dropped with that visit as the clear told at once would be)
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", {"onHelp": true}],
        ["create", 2, "Pressable", {"style": 1, "help": "Page"}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    let serial = u.core.helped.expect("the page's control is shown").0.0;
    u.core.take_events();
    u.commit(json!([
        ["create", 10, "Window", {"title": "Notes", "x": 450, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "help": "Window"}],
        ["create", 12, "Box", {"onHelp": true}],
        ["insert", 10, 11, 0], ["insert", 10, 12, 0], ["mount", 10, "window", {"focus": true}]
    ]));
    let filler = || Event { pause_visit: None, mod_serial: serial, node: 11, kind: Ev::Press, payload: Payload::None };
    u.core.events.resize_with(crate::caps::EVENTS, filler);
    u.tick(&frame);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Help), "no room on that frame");
    u.tick(&frame);
    let helps: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Help).collect();
    let clear = helps.iter().find(|e| e.node == 1).expect("the page's HelpLine is told the focus left");
    assert_eq!(clear.payload, Payload::Help(String::new(), String::new()));
    assert_eq!(clear.pause_visit, Some(7), "the page's visit, as the clear told at once has");
}

#[test]
fn pause_help_belongs_to_the_visit_but_window_help_is_independent() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", {"onHelp": true}],
        ["create", 2, "Pressable", {"style": 1, "help": "Page"}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.commit(json!([
        ["create", 10, "Window", {"title": "Notes", "x": 450, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "help": "Window"}],
        ["create", 12, "Box", {"onHelp": true}],
        ["insert", 10, 11, 0], ["insert", 10, 12, 0], ["mount", 10, "window", {"focus": true}]
    ]));
    u.tick(&frame);
    u.tick(&Input::default());
    let helps: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Help).collect();
    assert!(helps.iter().any(|e| e.node == 1 && e.pause_visit == Some(7)));
    assert!(helps.iter().any(|e| e.node == 12 && e.pause_visit.is_none()));
}

#[test]
fn pause_window_autofocus_requires_the_window_to_take_focus() {
    check_pause_window_focus(false);
}

#[test]
fn pause_footer_click_restores_the_control_focused_before_the_window_opened() {
    check_pause_window_focus(true);
}

fn pause_with_window(focus: bool, kind: &str) -> (Ui, Input) {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["style", 2, {"size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 2}],
        ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["create", 3, "Pressable", {"style": 1, "onPress": true, "onFocus": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    u.core.set_focus(Some((1, 3)));
    let child = if kind == "Pressable" {
        json!(["create", 11, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}])
    } else {
        json!(["create", 11, kind, {"style": 1, "autoFocus": true, "onChange": true}])
    };
    u.commit(json!([
        ["create", 10, "Window", {"title": "Notes", "x": 450, "y": 260, "width": 240, "height": 160}],
        child,
        ["insert", 10, 11, 0], ["mount", 10, "window", {"focus": focus}]
    ]));
    u.tick(&frame);
    u.core.take_events();
    (u, frame)
}

fn check_pause_window_focus(focus: bool) {
    let (mut u, frame) = pause_with_window(focus, "Pressable");
    if focus {
        assert_eq!(u.core.focused(), (Some((1, 10)), Some((1, 11))));
        let action = middle(u.core.pause_footer.hit_rects().next().unwrap());
        click(&mut u, &frame, action);
        assert_eq!(u.core.output().pause_actions, [(7, 8)]);
    }
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 3))), "window focus request {focus}");
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
}

#[test]
fn pause_blank_body_click_returns_focus_and_ends_the_windows_edit() {
    let (mut u, frame) = pause_with_window(true, "TextInput");
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    assert!(u.core.editor.is_some());
    let mut delayed = u.core.output();
    delayed.retain_pause_hits(0, None);
    assert_eq!(delayed.flags & (out::TEXT | out::FOCUS), out::TEXT | out::FOCUS);
    let pointer = [170.0, 520.0];
    assert_eq!(u.core.window_at(pointer), Some((1, 1)));
    assert!(u.core.top_hit((1, 1), pointer, &Hit::pointer_target).is_none());
    click(&mut u, &frame, pointer);
    u.tick(&Input { text: "ignored".into(), ..frame.clone() });
    assert!(!u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Change));
    assert!(u.core.editor.is_none());
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 3))));
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
}

#[test]
fn pause_return_after_a_window_unmounts_or_passes_input_releases_its_captures() {
    for (kind, capture) in [("TextInput", out::TEXT), ("Keybind", out::LISTENS)] {
        for (unmount, body) in [(false, true), (true, true), (false, false), (true, false)] {
            let (mut u, frame) = pause_with_window(true, kind);
            if !body {
                u.commit(json!([["unmount", 1]]));
                u.tick(&frame);
                assert!(u.core.hosted.is_none());
            }
            u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
            assert_ne!(u.core.output().flags & capture, 0, "{kind} takes the keys");
            u.commit(if unmount { json!([["unmount", 10]]) } else { json!([["set", 10, {"passInput": true}]]) });
            u.tick(&frame);
            assert_eq!(u.core.output().flags & capture, 0, "{kind}, unmount {unmount}, body {body}");
            if body {
                assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 3))));
                u.tick(&Input { nav: navb::CONFIRM, ..frame });
                assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
            } else {
                assert_eq!(u.core.focused(), (None, None));
                u.tick(&Input { nav: navb::DOWN, ..frame });
                assert_eq!(u.core.output().pause_footer_focus, Some(7));
            }
        }
    }
}

#[test]
fn pause_body_click_on_a_control_takes_precedence_over_the_return_focus() {
    let (mut u, frame) = pause_with_window(true, "Pressable");
    let pointer = middle(u.core.hit((1, 2)).unwrap().visible);
    click(&mut u, &frame, pointer);
    assert_eq!(u.core.focused(), (Some((1, 1)), Some((1, 2))));
    let events = u.core.take_events();
    assert!(events.iter().any(|e| e.node == 2 && e.kind == Ev::Press));
    assert!(!events.iter().any(|e| e.node == 3 && e.kind == Ev::Focus));
}

#[test]
fn a_window_opened_from_the_pause_footer_shows_its_own_focus() {
    let mut u = Ui::new();
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    u.tick(&Input { nav: navb::CONFIRM, ..frame.clone() });
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
    u.commit(json!([
        ["create", 10, "Window", {"title": "Journal", "width": 300}],
        ["style", 1, {"size": {"width": 120, "height": 50}, "keys": {"size": {"width": 180, "height": 50}}}],
        ["create", 11, "Pressable", {"style": 1, "label": "Read", "autoFocus": true, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", {"focus": true}]
    ]));
    frame.host.as_mut().unwrap().pause_nav = Some(0);
    u.tick(&frame);
    let output = u.core.output();
    assert_eq!(output.pause_footer_focus, None);
    assert_eq!(output.focus.as_deref(), Some("Read"));
    assert_eq!(u.core.layout_of(1, 11).unwrap()[2], 180.0, "the first frame shows the keys' style");
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    assert!(!u.core.pointer_mode(), "the window's focus ring is visible");
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    assert!(u.core.output().pause_actions.is_empty());
}

#[test]
fn a_pass_input_window_leaves_pause_navigation_with_the_page() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"title": "Overlay", "passInput": true, "x": 450, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", null]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    let pointer = middle(u.core.hit((1, 11)).unwrap().rect);
    click(&mut u, &frame, pointer);
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::DOWN);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_footer_focus, Some(7));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
}

#[test]
fn a_pass_input_dropdown_leaves_pause_navigation_with_the_page() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 260, "height": 50}}],
        ["create", 1, "Box", null], ["create", 3, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"title": "Overlay", "passInput": true, "x": 450, "y": 260}],
        ["create", 2, "Choice", {"style": 1, "options": ["One", "Two"], "value": 0, "onChange": true}],
        ["insert", 10, 2, 0], ["mount", 10, "window", null]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { pointer: [180.0, 500.0], wheel: [0.0, 1.0], ..frame.clone() });
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Turn(false))));
    let pointer = middle(u.core.hit((1, 2)).unwrap().rect);
    click(&mut u, &frame, pointer);
    assert!(u.core.widgets.popup.is_some());
    frame.host.as_mut().unwrap().pause_nav = Some(navb::DOWN);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_footer_focus, Some(7));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
    assert!(changes(&mut u).is_empty());

    frame.host.as_mut().unwrap().pause_nav = Some(0);
    let (r, row) = u.core.popup_at().unwrap();
    click(&mut u, &frame, [f32::midpoint(r[0], r[2]), r[1] + 1.5 * row]);
    assert_eq!(changes(&mut u), [Payload::Number(1.0)]);
}

#[test]
fn pause_confirm_skips_a_button_covered_by_a_pass_input_dropdown() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 260, "height": 50}}],
        ["style", 2, {"size": {"width": 70, "height": 20}}],
        ["create", 1, "Box", null], ["create", 3, "Pressable", {"style": 2, "onPress": true}],
        ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"title": "Overlay", "passInput": true, "x": 450, "y": 200}],
        ["create", 2, "Choice", {"style": 1, "options": ["One", "Two", "Three"], "value": 0}],
        ["insert", 10, 2, 0], ["mount", 10, "window", null]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    let pointer = middle(u.core.hit((1, 2)).unwrap().rect);
    click(&mut u, &frame, pointer);
    let (popup, row) = u.core.popup_at().unwrap();
    frame.host.as_mut().unwrap().rect = [popup[0], popup[1] + row, 900.0, 670.0];
    u.tick(&frame);
    let button = u.core.hit((1, 3)).unwrap().visible;
    assert_eq!(button, crate::draw::intersect(button, popup));
    assert!(button[1] > u.core.window_frame((1, 10)).unwrap()[3]);
    assert_eq!(u.core.focus, Some((1, 3)));
    let confirm = Input { nav: navb::CONFIRM, ..frame.clone() };
    u.tick(&confirm);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    click(&mut u, &frame, middle(popup));
    u.tick(&confirm);
    assert!(u.core.take_events().iter().any(|e| e.node == 3 && e.kind == Ev::Press));
}

#[test]
fn right_click_over_a_disabled_bottom_row_action_still_goes_back() {
    let mut u = Ui::new();
    let mut frame = overlapping_pause_footer();
    let footer = frame.host.as_mut().unwrap().pause_footer.as_mut().unwrap();
    footer.band[0] = 100.0;
    Arc::make_mut(&mut footer.actions)[0].enabled = false;
    u.tick(&frame);
    let pointer = middle(u.core.pause_footer.hit_rects().next().unwrap());
    assert!(pointer[1] > u.core.pause_body.unwrap().rect[3]);
    click(&mut u, &frame, pointer);
    let out = u.core.output();
    assert!(out.pause_actions.is_empty());
    assert_eq!(out.pause_navigation, None);
    u.tick(&Input { pointer, pressed: button::RIGHT, released: button::RIGHT, ..frame });
    assert_eq!(u.core.output().pause_navigation, Some((7, PauseNavigation::Back)));
}

#[test]
fn the_native_panel_blocks_the_body_beside_a_short_row_until_it_shrinks() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "List", {"style": 1, "count": 100, "itemSize": 40, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    let host = frame.host.as_mut().unwrap();
    host.pause_display = 42;
    host.pause_footer.as_mut().unwrap().background = Some([704.0, 902.0]);
    u.tick(&frame);
    let (display, [_, rows]) = u.core.output().pause_footer_extent.unwrap();
    assert_eq!((display, rows), (42, 1.0));
    let beside = [736.0, 655.0];
    assert!(!u.core.pause_footer.hit(beside));
    click(&mut u, &frame, beside);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    assert!(u.core.output().pause_actions.is_empty());
    u.tick(&Input { pointer: beside, wheel: [0.0, -1.0], ..frame.clone() });
    assert_eq!(u.core.scroll_of((1, 2)).1, 0.0);
    frame.host.as_mut().unwrap().pause_footer.as_mut().unwrap().actions = Arc::from([]);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_footer_extent, Some((42, [0.0; 2])));
    click(&mut u, &frame, beside);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
}

#[test]
fn a_disabled_pause_footer_button_still_blocks_body_clicks_and_scrolling() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "List", {"style": 1, "count": 100, "itemSize": 40, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    let footer = frame.host.as_mut().unwrap().pause_footer.as_mut().unwrap();
    Arc::make_mut(&mut footer.actions)[0].enabled = false;
    u.tick(&frame);
    let covered = middle(u.core.pause_footer.hit_rects().next().unwrap());
    assert!(inside(u.core.hit((1, 2)).unwrap().visible, covered));
    click(&mut u, &frame, covered);
    let output = u.core.output();
    assert_eq!(output.cursor, crate::input::cursor::DEFAULT);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    assert!(output.pause_actions.is_empty());
    u.tick(&Input { pointer: covered, wheel: [0.0, -1.0], ..frame.clone() });
    assert_eq!(u.core.scroll_of((1, 2)).1, 0.0);
    assert_eq!(u.core.output().pause_navigation, None);

    frame.host.as_mut().unwrap().pause_footer.as_mut().unwrap().actions = Arc::from([]);
    u.tick(&frame);
    click(&mut u, &frame, covered);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
}

#[test]
fn disabling_the_focused_footer_action_does_not_redirect_confirm_to_the_body() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", null],
        ["create", 2, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    assert_eq!(u.core.focus, Some((1, 2)));
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    assert_eq!(u.core.output().pause_footer_focus, Some(7));
    let host = frame.host.as_mut().unwrap();
    Arc::make_mut(&mut host.pause_footer.as_mut().unwrap().actions)[0].enabled = false;
    host.pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    let output = u.core.output();
    assert_eq!(output.pause_footer_focus, None);
    assert!(output.pause_actions.is_empty());
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    u.tick(&frame);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
}

#[test]
fn releasing_a_pause_body_press_on_a_footer_action_activates_neither() {
    for kind in ["Pressable", "List"] {
        let mut u = Ui::new();
        let mut props = json!({"style": 1, "onPress": true});
        if kind == "List" {
            props["count"] = json!(15);
            props["itemSize"] = json!(40);
        }
        u.commit(json!([
            ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
            ["create", 1, "Box", {"style": 1}], ["create", 2, kind, props],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let exposed = middle(u.core.hit((1, 2)).unwrap().visible);
        let covered = middle(u.core.pause_footer.hit_rects().next().unwrap());
        assert!(inside(u.core.hit((1, 2)).unwrap().visible, covered));
        u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
        assert_eq!(u.core.press, Some((1, 2)));
        u.tick(&Input { pointer: covered, released: button::LEFT, ..frame.clone() });
        assert_eq!(u.core.press, None);
        assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press), "{kind}");
        assert!(u.core.output().pause_actions.is_empty());
        click(&mut u, &frame, exposed);
        assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press), "{kind}");
    }
}

#[test]
fn pause_navigation_skips_a_control_covered_by_a_footer_action() {
    let mut u = Ui::new();
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    let button = u.core.pause_footer.hit_rects().next().unwrap();
    let [x, y] = middle(button);
    // Position two stacked controls so only the second is entirely behind the footer.
    frame.host.as_mut().unwrap().rect = [x - 8.0, y - 78.0, x + 70.0, y + 15.0];
    u.commit(json!([
        ["style", 1, {"size": {"width": 10, "height": 70}}],
        ["style", 2, {"size": {"width": 10, "height": 10}}],
        ["style", 3, {"flexDirection": "column"}],
        ["create", 1, "Box", {"style": 3}], ["create", 2, "Pressable", {"style": 1, "autoFocus": true}],
        ["create", 3, "Pressable", {"style": 2}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    u.tick(&frame);
    u.tick(&frame);
    let covered = u.core.hit((1, 3)).unwrap().visible;
    assert_eq!(crate::draw::intersect(covered, button), covered);
    assert_eq!(u.core.focus, Some((1, 2)));
    u.tick(&Input { nav: navb::DOWN, ..frame });
    assert_ne!(u.core.focus, Some((1, 3)));
    assert_eq!(u.core.pause_footer.focus(), Some((7, "Details")));
}

/// Put an unfocused window across a pause control. Both points are inside that
/// control, but only the second is also inside the window's button.
fn cover_pause_control(u: &mut Ui, frame: &Input, rect: [f32; 4]) -> ([f32; 2], [f32; 2]) {
    let [x, y] = middle(rect);
    u.commit(json!([
        ["style", 10, {"padding": 1}],
        ["style", 11, {"size": {"width": 150, "height": 80}}],
        ["create", 10, "Window", {"style": 10, "titleBar": false, "x": x, "y": y - 40.0}],
        ["create", 11, "Pressable", {"style": 11, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", null]
    ]));
    u.tick(frame);
    let exposed = [(rect[0] + x) * 0.5, y];
    let covered = middle(crate::draw::intersect(rect, u.core.hit((1, 11)).unwrap().visible));
    assert!(inside(rect, covered));
    assert_eq!(u.core.window_at(exposed), Some((1, 1)));
    assert_eq!(u.core.window_at(covered), Some((1, 10)));
    (exposed, covered)
}

#[test]
fn a_focused_window_takes_input_from_an_exposed_pause_editor_or_listener() {
    for (kind, capture) in [("Keybind", out::LISTENS), ("TextInput", out::TEXT)] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 160, "height": 50}}],
            ["create", 1, "Box", null],
            ["create", 2, kind, {"style": 1, "onChange": true, "autoFocus": true}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
        ]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let confirm = Input { nav: navb::CONFIRM, ..frame.clone() };
        u.tick(&confirm);
        assert_ne!(u.core.output().flags & capture, 0, "{kind} takes input");
        u.commit(json!([
            ["create", 10, "Window", {"x": 450, "y": 260}],
            ["create", 11, "Pressable", {"style": 1, "onPress": true, "autoFocus": true}],
            ["insert", 10, 11, 0], ["mount", 10, "window", {"focus":true}]
        ]));
        u.tick(&frame);
        assert!(u.core.pause_window_focused());
        assert_eq!(u.core.output().flags & capture, 0, "{kind} released input");
        u.tick(&confirm);
        assert!(u.core.take_events().iter().any(|e| e.kind == Ev::Press && e.node == 11));
    }
}

#[test]
fn pause_initial_focus_waits_for_the_incoming_page_to_accept_input() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 150, "height": 50}}],
        ["style", 2, {"flexDirection": "row"}],
        ["create", 1, "Box", {"style": 2}],
        ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["create", 3, "Pressable", {"style": 1, "onPress": true, "autoFocus": true}],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    frame.host.as_mut().unwrap().pause_input_page = None;
    frame.host.as_mut().unwrap().pause_viewport = Some([100.0, 100.0, 200.0, 670.0]);
    u.tick(&frame);
    assert_eq!(u.core.focus, None, "no focus while input belongs to the transition");
    frame.host.as_mut().unwrap().pause_input_page = Some(7);
    frame.host.as_mut().unwrap().pause_alpha = Some(0.8);
    u.tick(&frame);
    assert_eq!(u.core.focus, None, "the requested control is still sliding in");
    frame.host.as_mut().unwrap().pause_alpha = Some(1.0);
    frame.host.as_mut().unwrap().pause_viewport = None;
    u.tick(&frame);
    u.tick(&Input { nav: navb::CONFIRM, ..frame });
    let pressed: Vec<_> = u.core.take_events().into_iter().filter(|e| e.kind == Ev::Press).map(|e| e.node).collect();
    assert_eq!(pressed, [3]);
}

#[test]
fn a_pass_through_popout_cannot_type_into_a_pause_capture() {
    for playback in [false, true] {
        for (kind, capture) in [("Keybind", out::LISTENS), ("TextInput", out::TEXT)] {
            let mut u = Ui::new();
            u.commit(json!([
                ["style", 1, {"size": {"width": 160, "height": 50}}],
                ["create", 1, "Box", null],
                ["create", 2, kind, {"style": 1, "autoFocus": true, "onChange": true}],
                ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
                ["create", 10, "Window", {"popOut": true, "passInput": true, "title": "Notes"}],
                ["mount", 10, "window", null]
            ]));
            let mut frame = overlapping_pause_footer();
            frame.flags |= flag::POPOUTS;
            frame.host.as_mut().unwrap().pause_playback = playback;
            u.tick(&frame);
            u.core.toggle_pop((1, 10));
            let key = (1_u64 << 32) | 10;
            frame.popouts = vec![Popout { key, scale: u.core.scale, close: false, size: None, size_gen: 0 }];
            u.tick(&frame);
            frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
            u.tick(&frame);
            assert_ne!(u.core.output().flags & capture, 0);
            frame.host.as_mut().unwrap().pause_nav = Some(0);
            frame.focus_in = key;
            frame.keys.push(0x4b);
            frame.text.push('k');
            u.tick(&frame);
            assert!(!u.core.stray_focus);
            assert_ne!(u.core.output().flags & capture, 0);
            assert!(changes(&mut u).is_empty());
        }
    }
}

#[test]
fn a_live_window_click_cannot_bind_a_playing_pages_keybind() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", null], ["create", 2, "Keybind", {"style": 1, "onChange": true, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"title": "Overlay", "passInput": true, "x": 450, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", null]
    ]));
    let mut frame = overlapping_pause_footer();
    frame.host.as_mut().unwrap().pause_playback = true;
    u.tick(&frame);
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert_eq!(u.core.widgets.listening, Some((1, 2)));
    frame.host.as_mut().unwrap().pause_nav = Some(0);
    let pointer = middle(u.core.hit((1, 11)).unwrap().rect);
    click(&mut u, &frame, pointer);
    let events = u.core.take_events();
    assert!(events.iter().any(|e| e.kind == Ev::Press && e.node == 11));
    assert!(!events.iter().any(|e| e.kind == Ev::Change && e.node == 2));
}

#[test]
fn a_pause_confirm_cannot_follow_a_click_into_a_different_window() {
    for playback in [false, true] {
        let (mut u, mut frame) = pause_with_window(false, "Pressable");
        let pointer = middle(u.core.hit((1, 11)).unwrap().visible);
        let host = frame.host.as_mut().unwrap();
        host.pause_playback = playback;
        host.pause_nav = Some(navb::CONFIRM);
        u.tick(&Input { pointer, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
        assert_eq!(u.core.focused().0, Some((1, 10)));
        assert!(!u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
        frame.host.as_mut().unwrap().pause_nav = Some(0);
        u.tick(&Input { pointer, released: button::LEFT, ..frame });
        assert_eq!(u.core.take_events().iter().filter(|e| e.node == 11 && e.kind == Ev::Press).count(), 1);
    }
}

#[test]
fn playback_and_page_turns_preserve_a_pass_through_windows_pointer_capture() {
    for (kind, playback) in [("Pressable", true), ("Slider", true), ("Pressable", false), ("Slider", false)] {
        let props = if kind == "Pressable" {
            json!({"style": 1, "onPress": true})
        } else {
            json!({"style": 1, "value": 0, "max": 10, "onChange": true, "commitOnRelease": true})
        };
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 180, "height": 50}}],
            ["create", 1, "Box", null], ["create", 2, "Pressable", {"style": 1, "autoFocus": true}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
            ["create", 10, "Window", {"passInput": true, "x": 450, "y": 260}],
            ["create", 11, kind, props],
            ["insert", 10, 11, 0], ["mount", 10, "window", null]
        ]));
        let mut frame = overlapping_pause_footer();
        u.tick(&frame);
        let pointer = middle(u.core.hit((1, 11)).unwrap().visible);
        u.tick(&Input { pointer, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
        assert_eq!(u.core.focused().0, Some((1, 1)));
        if playback {
            frame.host.as_mut().unwrap().pause_playback = true;
        } else {
            frame.host.as_mut().unwrap().pause_input_page = None;
        }
        u.tick(&Input { pointer, buttons: button::LEFT, ..frame.clone() });
        assert_eq!(u.core.press, Some((1, 11)));
        assert_eq!(u.core.widgets.drag.is_some(), kind == "Slider");
        u.tick(&Input { pointer, released: button::LEFT, ..frame });
        assert!(u.core.press.is_none() && u.core.widgets.drag.is_none());
        let event = if kind == "Pressable" { Ev::Press } else { Ev::Change };
        assert_eq!(u.core.take_events().iter().filter(|e| e.node == 11 && e.kind == event).count(), 1);
    }
}

#[test]
fn playback_releases_a_window_capture_without_pointing_at_the_page() {
    for pass in [true, false] {
        let mut u = Ui::new();
        u.commit(json!([
            ["style", 1, {"size": {"width": 180, "height": 50}}],
            ["create", 1, "Box", null], ["create", 2, "Canvas", {"style": 1, "onPointer": true}],
            ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
            ["create", 10, "Window", {"title": "Overlay", "passInput": pass, "x": 450, "y": 260}],
            ["create", 11, "Slider", {"style": 1, "min": 0, "max": 10, "value": 4, "onChange": true}],
            ["insert", 10, 11, 0], ["mount", 10, "window", null]
        ]));
        let mut frame = overlapping_pause_footer();
        frame.host.as_mut().unwrap().pause_playback = true;
        u.tick(&frame);
        let pointer = middle(u.core.hit((1, 11)).unwrap().rect);
        u.tick(&Input { pointer, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
        assert!(u.core.widgets.drag.is_some());
        let body = middle(u.core.hit((1, 2)).unwrap().visible);
        u.tick(&Input { pointer: body, released: button::LEFT, ..frame });
        assert!(u.core.widgets.drag.is_none() && u.core.press.is_none());
        assert!(!u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Pointer));
    }
}

#[test]
fn a_delayed_pause_picture_loses_only_its_own_hit_rectangles() {
    let (mut u, mut frame) = pause_with_window(false, "Pressable");
    frame.host.as_mut().unwrap().pause_display = 12;
    u.tick(&frame);
    let shown = u.core.output();
    let window = u.core.window_frame((1, 10)).unwrap();
    assert!(shown.hits.len() > 2, "window, body and footer");
    let mut same = shown.clone();
    same.retain_pause_hits(12, Some(7));
    assert_eq!(same.hits, shown.hits);
    for (display, visit) in [(0, None), (0, Some(7)), (13, Some(7)), (12, Some(8))] {
        let mut delayed = shown.clone();
        delayed.retain_pause_hits(display, visit);
        assert_eq!(delayed.hits, [window]);
        assert_eq!(delayed.c().nhits, 1);
    }
}

#[test]
fn a_stalled_overlay_keeps_footer_focus_but_no_live_page_hits() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["mount", 1, "pause", {"id": "test"}]]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&Input { nav: navb::DOWN, ..frame.clone() });
    assert_eq!(u.core.output().pause_footer_focus, Some(7));
    let mut stalled = frame.clone();
    stalled.host.as_mut().unwrap().pause_stalled = true;
    stalled.host.as_mut().unwrap().pause_nav = Some(0);
    stalled.pointer = [200.0, 200.0];
    stalled.pressed = button::LEFT | button::RIGHT;
    u.tick(&stalled);
    let out = u.core.output();
    assert!(out.hits.is_empty());
    assert_eq!(out.pause_navigation, None);
    assert_eq!(out.pause_footer_focus, Some(7));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
}

#[test]
fn a_live_window_press_cannot_redirect_a_recorded_footer_confirm_or_dropdown_back() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 180, "height": 50}}],
        ["create", 1, "Box", null],
        ["create", 2, "Choice", {"style": 1, "options": ["One", "Two"], "value": 0, "autoFocus": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"passInput": true, "x": 450, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", null]
    ]));
    let mut frame = overlapping_pause_footer();
    frame.host.as_mut().unwrap().pause_playback = true;
    u.tick(&frame);
    let pointer = middle(u.core.hit((1, 11)).unwrap().visible);
    let send = |u: &mut Ui, nav, pressed, buttons, released| {
        let mut input = Input { pointer, pressed, buttons, released, ..frame.clone() };
        input.host.as_mut().unwrap().pause_nav = Some(nav);
        u.tick(&input);
        u.core.output()
    };
    let left = button::LEFT;
    assert_eq!(send(&mut u, navb::DOWN, 0, 0, 0).pause_footer_focus, Some(7));
    assert_eq!(send(&mut u, 0, left, left, 0).pause_footer_focus, Some(7));
    assert_eq!(send(&mut u, navb::CONFIRM, 0, left, 0).pause_actions, [(7, 8)]);
    send(&mut u, navb::UP, 0, 0, left);
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    send(&mut u, navb::CONFIRM, 0, 0, 0);
    assert!(u.core.widgets.popup.is_some());
    send(&mut u, 0, left, left, 0);
    assert!(u.core.widgets.popup.is_some());
    assert_eq!(send(&mut u, navb::BACK, 0, 0, left).pause_navigation, None);
    assert!(u.core.widgets.popup.is_none());
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
}

#[test]
fn playback_ends_a_pass_through_window_press_before_the_next_footer_confirm() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 120, "height": 50}}],
        ["create", 1, "Box", null], ["mount", 1, "pause", {"id": "test"}],
        ["create", 10, "Window", {"passInput": true, "x": 450, "y": 260}],
        ["create", 11, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", null]
    ]));
    let mut frame = overlapping_pause_footer();
    frame.host.as_mut().unwrap().pause_playback = true;
    u.tick(&frame);
    let pointer = middle(u.core.hit((1, 11)).unwrap().visible);
    u.tick(&Input { pointer, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    assert_eq!(u.core.press, Some((1, 11)));
    u.tick(&Input { pointer: [120.0, 120.0], released: button::LEFT, ..frame.clone() });
    assert_eq!(u.core.press, None);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::DOWN);
    u.tick(&frame);
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
}

#[test]
fn playback_ignores_live_pause_clicks_but_routes_the_recorded_confirm() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": 140, "height": 46}}],
        ["create", 1, "Box", null],
        ["create", 2, "Pressable", {"style": 1, "autoFocus": true, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let mut frame = overlapping_pause_footer();
    u.tick(&frame);
    u.tick(&frame);
    let body = middle(u.core.hit((1, 2)).unwrap().visible);
    let action = middle(u.core.pause_footer.hit_rects().next().unwrap());
    u.tick(&Input { pointer: action, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    let host = frame.host.as_mut().unwrap();
    host.pause_playback = true;
    host.pause_nav = Some(0);
    u.tick(&Input { pointer: action, released: button::LEFT, ..frame.clone() });
    assert!(u.core.output().pause_actions.is_empty());
    click(&mut u, &frame, action);
    assert!(u.core.output().pause_actions.is_empty());
    click(&mut u, &frame, body);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::DOWN);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_footer_focus, Some(7));
    frame.host.as_mut().unwrap().pause_nav = Some(navb::CONFIRM);
    u.tick(&frame);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
    frame.host.as_mut().unwrap().pause_playback = false;
    frame.host.as_mut().unwrap().pause_nav = Some(0);
    click(&mut u, &frame, action);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
}

#[test]
fn controller_skips_a_pause_footer_action_fully_covered_by_a_window() {
    for already_focused in [false, true] {
        let mut u = Ui::new();
        u.commit(json!([["create", 1, "Box", null], ["mount", 1, "pause", {"id": "test"}]]));
        let frame = overlapping_pause_footer();
        u.tick(&frame);
        let action = u.core.pause_footer.hit_rects().next().unwrap();
        let down = Input { nav: navb::DOWN, ..frame.clone() };
        if already_focused {
            u.tick(&down);
            assert!(u.core.pause_footer.focus().is_some());
        }
        u.commit(json!([
            ["style", 10, {"padding": 1}],
            ["style", 11, {"size": {"width": 250, "height": 120}}],
            ["create", 10, "Window", {"style": 10, "passInput":true, "titleBar": false, "x": action[0]-10.0, "y": action[1]-45.0}],
            ["create", 11, "Box", {"style": 11}],
            ["insert", 10, 11, 0], ["mount", 10, "window", null]
        ]));
        u.tick(&frame);
        assert_eq!(crate::draw::intersect(action, u.core.window_frame((1, 10)).unwrap()), action);
        assert_eq!(
            u.core.output().pause_covered_actions,
            [(7, 8)],
            "direct shortcuts see the window on its first frame"
        );
        if !already_focused {
            u.tick(&down);
        }
        u.tick(&Input { nav: navb::CONFIRM, ..frame });
        assert!(u.core.output().pause_actions.is_empty());
        assert!(u.core.pause_footer.focus().is_none());
        assert_eq!(u.core.output().pause_covered_actions, [(7, 8)], "coverage persists across input and output reads");
    }
}

#[test]
fn pause_snapshot_draws_a_window_above_the_hosted_page() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}, "background": "#ff0000"}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "pause", {"id": "test"}],
        ["style", 11, {"size": {"width": 180, "height": 100}, "background": "#00ff00"}],
        ["create", 10, "Window", {"titleBar": false, "x": 300, "y": 260}],
        ["create", 11, "Pressable", {"style": 11, "onPress": true}],
        ["insert", 10, 11, 0], ["mount", 10, "window", null]
    ]));
    let frame = u.tick(&overlapping_pause_footer()).unwrap();
    let [x, y] = middle(u.core.hit((1, 11)).unwrap().visible);
    let image = crate::reference::render(&frame, &crate::reference::Textures::default());
    let pixel = image.px[y as usize * image.width as usize + x as usize];
    assert!(pixel[1] > pixel[0], "the green window covers the red page: {pixel:?}");
}

#[test]
fn a_floating_window_blocks_pause_footer_clicks_and_releases() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    let action = u.core.pause_footer.hit_rects().next().unwrap();
    let (exposed, covered) = cover_pause_control(&mut u, &frame, action);
    assert!(u.core.output().pause_covered_actions.is_empty(), "a partially covered button still has its shortcut");
    u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    u.tick(&Input { pointer: covered, released: button::LEFT, ..frame.clone() });
    assert!(u.core.output().pause_actions.is_empty(), "the release was over the window");
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    click(&mut u, &frame, covered);
    assert!(u.core.take_events().iter().any(|e| e.node == 11 && e.kind == Ev::Press));
    assert!(u.core.output().pause_actions.is_empty());
    click(&mut u, &frame, exposed);
    assert_eq!(u.core.output().pause_actions, [(7, 8)]);
}

#[test]
fn releasing_a_pause_body_press_over_a_floating_window_cancels_the_click() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"size": {"width": "100%", "height": "100%"}}],
        ["create", 1, "Box", {"style": 1}], ["create", 2, "Pressable", {"style": 1, "onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "pause", {"id": "test"}]
    ]));
    let frame = overlapping_pause_footer();
    u.tick(&frame);
    let body = u.core.hit((1, 2)).unwrap().visible;
    let (exposed, covered) = cover_pause_control(&mut u, &frame, body);
    u.tick(&Input { pointer: exposed, pressed: button::LEFT, buttons: button::LEFT, ..frame.clone() });
    assert_eq!(u.core.press, Some((1, 2)));
    u.tick(&Input { pointer: covered, released: button::LEFT, ..frame.clone() });
    assert_eq!(u.core.press, None);
    assert!(!u.core.take_events().iter().any(|e| e.kind == Ev::Press));
    click(&mut u, &frame, exposed);
    assert!(u.core.take_events().iter().any(|e| e.node == 2 && e.kind == Ev::Press));
}

/// A window of a Scroll of `rows` rows, 60 high each, each a Pressable whose hover changes its colour alone (style 1)
/// or its height too (`grow`), with a Text in it.
fn rows_window(rows: u32, grow: bool) -> Ui {
    let hover =
        if grow { json!({"background": "#ff0000", "size": {"height": 80}}) } else { json!({"background": "#ff0000"}) };
    rows_window_hovered(rows, hover)
}

/// [`rows_window`] with its rows' hover style `hover`; focused, a row's text is green.
fn rows_window_hovered(rows: u32, hover: Value) -> Ui {
    let mut u = Ui::new();
    let mut b = vec![
        json!(["create", 1, "Window", {"title": "W"}]),
        json!(["style", 1, {"size": {"height": 60}, "flexShrink": 0, "background": "#202020", "hover": hover,
            "focus": {"color": "#00ff00"}}]),
        json!(["style", 2, {"size": {"height": 300}}]),
        json!(["create", 2, "Scroll", {"style": 2}]),
        json!(["insert", 1, 2, 0]),
    ];
    for i in 0..rows {
        b.push(json!(["create", 10 + 2 * i, "Pressable", {"onPress": true, "style": 1}]));
        b.push(json!(["create", 11 + 2 * i, "Text", null]));
        b.push(json!(["text", 11 + 2 * i, format!("Row {i}")]));
        b.push(json!(["insert", 10 + 2 * i, 11 + 2 * i, 0]));
        b.push(json!(["insert", 2, 10 + 2 * i, 0]));
    }
    b.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(Value::Array(b));
    u.tick(&Input::default());
    u.tick(&Input::default());
    u
}

/// The wheel's scroll, its glide and a dragged thumb move what is painted, never the layout: no root is laid out again.
#[test]
fn a_scroll_paints_again_and_lays_nothing_out() {
    let mut u = rows_window(30, false);
    let over = middle(u.core.hit((1, 2)).unwrap().rect);
    let layouts = u.core.work.layouts;
    let paints = u.core.work.paints;
    let at = |wheel: f32| Input {
        pointer: over,
        wheel: [0.0, wheel],
        flags: flag::POINTER_IN,
        dt: 1.0 / 60.0,
        ..Input::default()
    };
    for i in 0..40 {
        u.tick(&at(if i % 4 == 0 { -1.0 } else { 0.0 }));
    }
    assert!(u.core.scroll_of((1, 2)).1 > 100.0, "it scrolled: {:?}", u.core.scroll_of((1, 2)));
    assert!(u.core.work.paints > paints + 10, "painted as it moved");
    assert_eq!(u.core.work.layouts, layouts, "nothing laid out again");
    // (the rows it scrolled to are hit where they are drawn now)
    let row = (10..70).step_by(2).find(|r| u.core.hit((1, *r)).is_some_and(|h| h.visible[3] > h.visible[1] + 30.0));
    let row = row.expect("a row in view");
    assert!(row > 14, "a row from further down is in view: {row}");
}

/// The pointer moved over rows whose hover changes their colour alone restyles them in place, laid out no more; a
/// hover that changes a row's height lays it out again.
#[test]
fn a_hover_that_changes_no_size_lays_nothing_out_and_one_that_does_lays_out() {
    for grow in [false, true] {
        let mut u = rows_window(6, grow);
        let layouts = u.core.work.layouts;
        let restyles = u.core.work.restyles;
        let first = middle(u.core.hit((1, 10)).unwrap().rect);
        let f = u.tick(&Input { pointer: first, flags: flag::POINTER_IN, dt: 1.0 / 60.0, ..Input::default() });
        assert_eq!(u.core.hovered(), Some((1, 10)));
        let red = crate::style::parse_color("#ff0000").ok().map(|c| match c {
            crate::style::Color::Rgba(c) => c,
            crate::style::Color::Token(_) => unreachable!(),
        });
        let drawn = f.expect("a frame").list.quads.iter().any(|q| Some(q.color) == red);
        assert!(drawn, "the hovered row drawn in its hover colour (grow {grow})");
        if grow {
            assert!(u.core.work.layouts > layouts, "its size changed: laid out again");
            assert_eq!(u.core.layout_of(1, 10).unwrap()[3], 80.0);
        } else {
            assert_eq!(u.core.work.layouts, layouts, "colour alone: nothing laid out");
            assert_eq!(u.core.work.restyles, restyles + 1, "restyled in place");
            assert_eq!(u.core.layout_of(1, 10).unwrap()[3], 60.0);
        }
        // (and back: the row its plain colour again)
        let away = Input { pointer: [5.0, 5.0], flags: flag::POINTER_IN, dt: 1.0 / 60.0, ..Input::default() };
        let f = u.tick(&away).expect("a frame");
        assert!(!f.list.quads.iter().any(|q| Some(q.color) == red), "the hover's colour gone (grow {grow})");
    }
}

/// The keys' Down moves the focus through the rows, the focus look in place and the scroll eased to it: whatever the
/// focus's style, no root is laid out again when it changes no size; rows out of the view draw nothing, and are still
/// reached.
#[test]
fn the_focus_moving_down_a_long_list_lays_nothing_out_and_reaches_rows_drawn_out_of_view() {
    let mut u = rows_window(30, false);
    let layouts = u.core.work.layouts;
    assert_eq!(u.core.focused().1, Some((1, 10)));
    let drawn = u.core.roots.get(&(1, 1)).unwrap().painted.list.quads.len();
    assert!(drawn > 4 && drawn < 30 * 2, "the rows out of the view draw nothing: {drawn} quads");
    for i in 1..20 {
        u.tick(&Input { nav: navb::DOWN, dt: 1.0 / 60.0, ..Input::default() });
        u.tick(&Input { dt: 1.0, ..Input::default() });
        assert_eq!(u.core.focused().1, Some((1, 10 + 2 * i)), "Down reaches row {i}");
        let v = u.core.hit((1, 10 + 2 * i)).unwrap().visible;
        assert!(v[3] > v[1], "row {i} scrolled into the view");
    }
    assert_eq!(u.core.work.layouts, layouts, "nothing laid out again");
    let green = crate::style::parse_color("#00ff00").ok().map(|c| match c {
        crate::style::Color::Rgba(c) => c,
        crate::style::Color::Token(_) => unreachable!(),
    });
    let painted = &u.core.roots.get(&(1, 1)).unwrap().painted.list.quads;
    let glyphs = painted.iter().filter(|q| Some(q.color) == green).count();
    assert!((1..="Row 19".len()).contains(&glyphs), "the focused row's text alone in its focus look: {glyphs} glyphs");
}

/// A hover whose style changes a size its texts inherit (the font's), not its own box's: laid out again, its text taller.
#[test]
fn a_hover_that_changes_an_inherited_text_size_lays_out() {
    let mut u = rows_window_hovered(4, json!({"fontSize": 40}));
    let layouts = u.core.work.layouts;
    let tall = u.core.layout_of(1, 11).unwrap(); // ([x, y, width, height])
    let first = middle(u.core.hit((1, 10)).unwrap().rect);
    u.tick(&Input { pointer: first, flags: flag::POINTER_IN, dt: 1.0 / 60.0, ..Input::default() });
    assert_eq!(u.core.hovered(), Some((1, 10)));
    assert!(u.core.work.layouts > layouts, "laid out again");
    let now = u.core.layout_of(1, 11).unwrap();
    assert!(now[2] > tall[2] + 20.0, "its text laid out at the hover's size, wider: {tall:?} {now:?}");
}

/// The hosted page moved, its size the same (the menu sliding in): painted where it is now, not laid out again.
#[test]
fn the_hosted_page_moved_alone_is_painted_where_it_is_not_laid_out() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Box", null], ["create", 2, "Pressable", {"onPress": true}],
        ["insert", 1, 2, 0], ["mount", 1, "settings", null]]));
    let menu = |x: f32| Input {
        flags: flag::MENU_OPEN | flag::HOSTED,
        host: Some(Host {
            rect: [x, 100.0, x + 800.0, 700.0],
            mod_id: "test".into(),
            surface: 1,
            density: 1.0,
            ..Host::default()
        }),
        ..Input::default()
    };
    u.tick(&menu(100.0));
    u.tick(&menu(100.0));
    let layouts = u.core.work.layouts;
    for x in [110.0, 120.0, 130.0] {
        u.tick(&menu(x));
        assert_eq!(u.core.layout_of(1, 1).map(|r| r[0]), Some(x), "where it is now");
    }
    assert_eq!(u.core.work.layouts, layouts, "moved alone: not laid out");
}

/// A window closed and opened again is laid out from what it kept: its taffy tree, whose nodes' styles are not set
/// again, so a big window reopens in far less work than it first opened in; it looks the same, and a text changed while
/// it was closed is laid out as it opens.
#[test]
fn a_window_reopened_is_laid_out_from_what_it_kept_and_looks_the_same() {
    let mut u = rows_window(40, false);
    let rect = u.core.layout_of(1, 30).unwrap();
    let text = u.core.layout_of(1, 11).unwrap();
    let set = u.core.roots.get(&(1, 1)).unwrap().tree.styles_set;
    u.commit(json!([["unmount", 1]]));
    for _ in 0..30 {
        u.tick(&Input { dt: 1.0 / 60.0, ..Input::default() });
    }
    assert!(u.core.layout_of(1, 30).is_none(), "closed: not shown");
    assert!(u.core.parked.contains_key(&(1, 1)), "its layout kept");
    u.commit(json!([["text", 11, "Row 0, renamed while closed"], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    assert!(!u.core.parked.contains_key(&(1, 1)), "shown again");
    let again = u.core.roots.get(&(1, 1)).unwrap().tree.styles_set;
    assert!(again - set < 4, "its taffy tree kept: {} styles set again for 80 nodes", again - set);
    assert_eq!(u.core.layout_of(1, 30).unwrap(), rect, "where it was");
    let renamed = u.core.layout_of(1, 11).unwrap();
    assert!(renamed[2] > text[2] + 20.0, "the text changed while closed laid out: {text:?} {renamed:?}");
    // (a node removed lets go of its parked root, as does its mod gone or a reset)
    u.commit(json!([["unmount", 1]]));
    u.tick(&Input::default());
    assert!(u.core.parked.contains_key(&(1, 1)));
    u.commit(json!([["remove", 1]]));
    u.tick(&Input::default());
    assert!(u.core.parked.is_empty(), "removed: not kept");
}

/// A wrapping Text moved out of a closed window into a narrower one, wrapped there, and back: the window reopened lays
/// it out again (the texts' cache is every root's), its lines and its box the same height.
#[test]
fn a_text_moved_out_of_a_closed_window_and_back_is_laid_out_again_when_it_reopens() {
    let mut u = Ui::new();
    let long = "a few words that wrap onto more lines the narrower the window they are in is, many more of them";
    u.commit(json!([["create", 1, "Window", {"title": "Wide", "width": 600}], ["create", 3, "Text", null],
        ["text", 3, long], ["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}],
        ["create", 10, "Window", {"title": "Narrow", "width": 160}], ["create", 11, "Box", null],
        ["insert", 10, 11, 0], ["mount", 10, "window", {}]]));
    u.tick(&Input::default());
    let lines = |u: &Ui| u.core.texts.get(&(1, 3)).expect("shaped").layout.size().1;
    let wide = u.core.layout_of(1, 3).unwrap();
    assert!((lines(&u) - wide[3]).abs() < 1.0, "{} {wide:?}", lines(&u));
    u.commit(json!([["unmount", 1]]));
    u.tick(&Input::default());
    assert!(u.core.parked.contains_key(&(1, 1)));
    u.commit(json!([["insert", 11, 3, 0]]));
    u.tick(&Input::default());
    let narrow = u.core.layout_of(1, 3).unwrap();
    assert!(narrow[3] > wide[3] + 10.0, "wrapped onto more lines there: {wide:?} {narrow:?}");
    u.commit(json!([["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let back = u.core.layout_of(1, 3).unwrap();
    assert!((back[3] - wide[3]).abs() < 1.0, "as tall as before: {wide:?} {back:?}");
    assert!((lines(&u) - back[3]).abs() < 1.0, "its lines those of its box: {} {back:?}", lines(&u));
    // (the window closed and the text moved out in one batch, before the window was parked: not parked then)
    u.commit(json!([["unmount", 1], ["insert", 11, 3, 0]]));
    u.tick(&Input::default());
    assert!(!u.core.parked.contains_key(&(1, 1)), "a node left it: not kept");
    u.commit(json!([["insert", 1, 3, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let again = u.core.layout_of(1, 3).unwrap();
    assert!((again[3] - wide[3]).abs() < 1.0, "as tall as before: {wide:?} {again:?}");
    assert!((lines(&u) - again[3]).abs() < 1.0, "its lines those of its box: {} {again:?}", lines(&u));
}

/// A window closed while its list reorders (a node inserted again under the root it was under) keeps its layout.
#[test]
fn a_window_closed_while_its_list_reorders_keeps_its_layout() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["create", 2, "Box", null],
        ["create", 3, "Text", null], ["text", 3, "one"], ["create", 4, "Text", null], ["text", 4, "two"],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.commit(json!([["unmount", 1], ["insert", 2, 4, 3]]));
    u.tick(&Input::default());
    assert!(u.core.parked.contains_key(&(1, 1)), "only reordered: kept");
}

/// The focus and the pointer light a List's row as they light a control: the row with them takes its `focus` and `hover`
/// styles, the others none.
#[test]
fn a_lists_row_takes_the_focus_and_the_pointers_styles() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 300, "height": 200}}],
        ["style", 2, {"size": {"height": 40}, "hover": {"background": "#112233"}, "focus": {"background": "#445566"}}],
        ["create", 1, "Window", {"title": "W"}],
        ["create", 2, "List", {"style": 1, "count": 3, "itemSize": 40, "selected": 1, "first": 0, "onChange": true}],
        ["create", 3, "Box", {"style": 2}], ["create", 4, "Box", {"style": 2}], ["create", 5, "Box", {"style": 2}],
        ["create", 6, "Pressable", {"style": 2, "onPress": true}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 2, 5, 0], ["insert", 1, 2, 0], ["insert", 1, 6, 0],
        ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    u.core.set_focus(Some((1, 2)));
    u.tick(&Input { nav: navb::DOWN, ..Input::default() });
    u.tick(&Input::default());
    let lit = |u: &Ui, bit: u8| -> Vec<u32> {
        let r = &u.core.roots[&(1, 1)].layout;
        r.nodes.iter().filter(|n| (3..=5).contains(&n.id) && n.state & bit != 0).map(|n| n.id).collect()
    };
    assert_eq!(lit(&u, state::FOCUS), [5], "the row Down reached");
    u.core.set_focus(Some((1, 6)));
    u.tick(&Input::default());
    assert!(lit(&u, state::FOCUS).is_empty(), "the focus elsewhere: no row lit");
    let r = u.core.hit((1, 2)).unwrap().rect;
    let s = u.core.scale;
    u.tick(&Input { pointer: [r[0] + 9.0, r[1] + 20.0 * s], flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input { pointer: [r[0] + 9.0, r[1] + 60.0 * s], flags: flag::POINTER_IN, ..Input::default() });
    u.tick(&Input { pointer: [r[0] + 9.0, r[1] + 60.0 * s], flags: flag::POINTER_IN, ..Input::default() });
    assert_eq!(lit(&u, state::HOVER), [4], "the row under the pointer alone");
}

/// Tabs with `titlesAt` "end" and `prompts`: the titles at the strip's end, clear of the caps, and Q and R turn them in
/// a window, as on the Insert menu's page; without `prompts` a window's Q and R are the mod's.
#[test]
fn a_windows_tabs_at_the_end_show_their_keys_and_turn_by_them() {
    let keys = |k: u8| Input { keys: vec![u16::from(k)], ..Input::default() };
    for prompts in [true, false] {
        let mut u = Ui::new();
        u.commit(json!([["style", 1, {"size": {"width": 600, "height": 300}}],
            ["create", 1, "Window", {"title": "W"}],
            ["create", 2, "Tabs", {"style": 1, "titles": ["A", "B"], "titlesAt": "end", "prompts": prompts}],
            ["create", 3, "Box", null], ["create", 4, "Box", null], ["insert", 2, 3, 0], ["insert", 2, 4, 0],
            ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
        u.tick(&Input::default());
        u.tick(&Input::default());
        let h = u.core.hit((1, 2)).unwrap().clone();
        let y = h.rect[1] + 10.0;
        let on = |u: &mut Ui, x: f32| u.core.tab_at(&h, [x, y]);
        assert_eq!(on(&mut u, h.rect[0] + 5.0), None, "nothing at the start");
        let side = if prompts { 50.0 * u.core.scale } else { 0.0 };
        assert_eq!(on(&mut u, h.rect[2] - side - 3.0), Some(1), "the last title ends at the caps' room");
        if prompts {
            assert_eq!(on(&mut u, h.rect[2] - 3.0), None, "the cap is no title");
        }
        let tab = |u: &Ui| u.core.widgets.tab_of((1, 2), &u.core.hit((1, 2)).unwrap().props);
        u.tick(&keys(b'R'));
        u.tick(&Input::default());
        assert_eq!(tab(&u), u32::from(prompts), "R");
        u.tick(&keys(b'Q'));
        assert_eq!(tab(&u), 0, "Q");
    }
}

/// W, A, S and D are the arrows, and Space Enter, in every window with the focus; one with
/// `passInput` leaves them to the game.
#[test]
fn a_window_walks_by_w_a_s_and_d() {
    let keys = |k: u8| Input { keys: vec![u16::from(k)], ..Input::default() };
    for walks in [true, false] {
        let mut u = Ui::new();
        u.commit(json!([["style", 1, {"size": {"width": 600, "height": 300}}], ["style", 2, {"size": {"width": 80, "height": 40}}],
            ["style", 3, {"flexDirection": "row", "gap": 20}], ["style", 4, {"flexDirection": "column", "gap": 20}],
            ["create", 1, "Window", {"title": "W", "passInput": !walks}], ["create", 2, "Tabs", {"style": 1, "titles": ["A"]}],
            ["create", 3, "Box", {"style": 4}], ["create", 7, "Box", {"style": 3}],
            ["create", 4, "Pressable", {"style": 2, "onPress": true}], ["create", 5, "Pressable", {"style": 2}],
            ["create", 6, "Pressable", {"style": 2}], ["insert", 2, 3, 0], ["insert", 3, 7, 0], ["insert", 3, 6, 0],
            ["insert", 7, 4, 0], ["insert", 7, 5, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
        u.tick(&Input::default());
        u.core.set_focus(Some((1, 4)));
        for (key, to) in [(b'D', 5), (b'A', 4), (b'S', 6), (b'W', 4)] {
            u.tick(&keys(key));
            assert_eq!(u.core.focus, Some((1, if walks { to } else { 4 })), "{} walks {walks}", char::from(key));
            u.tick(&Input::default());
        }
        u.core.take_events();
        u.tick(&keys(b' '));
        assert_eq!(u.core.take_events().iter().any(|e| e.kind == Ev::Press), walks, "Space");
    }
}

/// Right in a tab's panel goes to the panel's own control, not to a nearer one outside it; with none that way, out of it (the
/// titles are the nearest).
#[test]
fn right_in_a_tabs_panel_goes_to_its_own_controls_first() {
    for own in [true, false] {
        let mut u = Ui::new();
        let at = |x: i32, y: i32| json!({"position": "absolute", "inset": {"left": x, "top": y}, "size": {"width": 60, "height": 30}});
        let mut ops = vec![
            json!(["style", 1, {"size": {"width": 600, "height": 300}}]),
            json!(["style", 2, at(0, 20)]),
            json!(["style", 3, at(300, 160)]),
            json!(["style", 4, at(300, 100)]),
            json!(["create", 1, "Window", {"title": "W"}]),
            json!(["create", 2, "Tabs", {"style": 1, "titles": ["A"]}]),
            json!(["create", 3, "Box", null]),
            json!(["create", 4, "Pressable", {"style": 2}]),
            json!(["create", 6, "Pressable", {"style": 4}]),
            json!(["insert", 2, 3, 0]),
            json!(["insert", 3, 4, 0]),
        ];
        if own {
            ops.extend([json!(["create", 5, "Pressable", {"style": 3}]), json!(["insert", 3, 5, 0])]);
        }
        ops.extend([
            json!(["insert", 1, 2, 0]),
            json!(["insert", 1, 6, 0]),
            json!(["mount", 1, "window", {"focus": true}]),
        ]);
        u.commit(json!(ops));
        u.tick(&Input::default());
        u.core.set_focus(Some((1, 4)));
        u.tick(&Input { nav: navb::RIGHT, ..Input::default() });
        assert_eq!(u.core.focus, Some((1, if own { 5 } else { 2 })), "own {own}");
    }
}

/// A heading of a List is no row: a click on it, and Confirm with it selected, press nothing.
#[test]
fn a_lists_heading_is_never_pressed() {
    for selected in [1, 0] {
        let mut u = Ui::new();
        u.commit(json!([["style", 2, {"size": {"width": 300, "height": 260}}],
            ["create", 1, "Window", {"title": "W"}],
            ["create", 2, "List", {"style": 2, "count": 5, "itemSize": 40, "headings": [0, 3], "selected": selected,
                "onPress": true}],
            ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
        u.tick(&Input::default());
        u.tick(&Input::default());
        let presses = |u: &mut Ui| u.core.take_events().iter().filter(|e| e.kind == Ev::Press).count();
        let r = u.core.hit((1, 2)).unwrap().rect;
        let s = u.core.scale;
        u.core.set_focus(Some((1, 2)));
        u.tick(&Input { nav: navb::CONFIRM, ..Input::default() });
        assert_eq!(presses(&mut u), usize::from(selected == 1), "Confirm, {selected} selected");
        let click = |u: &mut Ui, row: f32| {
            let at = Input {
                pointer: [r[0] + 20.0, r[1] + (row + 0.5) * 40.0 * s],
                flags: flag::POINTER_IN,
                ..Input::default()
            };
            u.tick(&Input { pressed: button::LEFT, buttons: button::LEFT, ..at.clone() });
            u.tick(&Input { released: button::LEFT, ..at });
            presses(u)
        };
        // (the space under the last row presses the selected row, as a row is: not a heading)
        assert_eq!(click(&mut u, 5.5), usize::from(selected == 1), "under the rows, {selected} selected");
        assert_eq!(click(&mut u, 3.0), 0, "a heading clicked");
        assert_eq!(click(&mut u, 2.0), 1, "a row clicked");
    }
}

/// A fullscreen window with `popOut` fills the screen in the game and has its own width and height popped out.
#[test]
fn a_fullscreen_window_pops_out_at_its_own_size() {
    let mut u = Ui::new();
    window(&mut u);
    u.commit(json!([["set", 1, {"title": "W", "onClose": true, "popOut": true, "fullscreen": true, "width": 700,
        "height": 400}]]));
    let can = Input { flags: flag::POPOUTS, ..Input::default() };
    u.tick(&can);
    let s = u.core.scale;
    let f = u.core.window_frame((1, 1)).unwrap();
    assert!((f[2] - f[0] - 1920.0 * s).abs() < 0.5, "the whole screen: {f:?}");
    pop_box_pressed(&mut u, &can);
    u.tick(&can);
    let size = u.core.roots[&(1, 1)].layout.size;
    assert_eq!(size, [700.0, 400.0 + TITLE_BAR], "its own size");
    pop_box_pressed(&mut u, &can);
    u.tick(&can);
    assert_eq!(u.core.roots[&(1, 1)].layout.size, u.core.screen, "back: the whole screen");
}

/// A Text is drawn with its lines broken at the width it was laid out to, whatever width taffy measured last: the
/// Progress page's lines were drawn a word a line, or cut to their first letters, in a box with room for them whole.
#[test]
fn a_texts_lines_are_broken_at_the_width_it_got() {
    let mut u = Ui::new();
    u.commit(json!([
        ["style", 1, {"flexDirection": "row", "gap": 64, "size": {"height": 700, "width": 1660}}],
        ["style", 2, {"flexDirection": "column", "flexGrow": 1, "flexShrink": 1, "gap": 16, "minSize": {"width": 0}}],
        ["style", 3, {"flexDirection": "column", "flexShrink": 0, "padding": 22}],
        ["style", 4, {"alignItems": "center", "flexDirection": "row", "gap": 18}],
        ["style", 5, {"flexShrink": 0, "size": {"height": 18, "width": 18}}],
        ["style", 6, {"flexDirection": "row", "flexWrap": "wrap", "gap": 20}],
        ["style", 7, {"flexShrink": 0, "size": {"width": 300}}], ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Text", null], ["text", 2, "Link Wakes Up"], ["insert", 1, 2, 0],
        ["create", 3, "Box", {"style": 3}], ["insert", 1, 3, 0], ["create", 4, "Text", {"maxLines": 1}],
        ["text", 4, "Mido's, Bottom Right"], ["insert", 3, 4, 0], ["create", 5, "Text", null],
        ["text", 5, "6 within reach now. 11 of the 11 here still to find."], ["insert", 3, 5, 0],
        ["create", 6, "Box", {"style": 6}], ["insert", 1, 6, 0], ["create", 7, "Text", {"maxLines": 1}],
        ["text", 7, "Mido's, Top Right"], ["insert", 6, 7, 0], ["create", 8, "Box", {"style": 3}],
        ["insert", 3, 8, 0], ["create", 9, "Text", null], ["text", 9, "NEXT IN THE STORY"],
        ["insert", 8, 9, 0], ["create", 10, "Box", {"style": 7}], ["insert", 1, 10, 0],
        ["create", 11, "Box", {"style": 6}], ["insert", 8, 11, 0], ["create", 12, "Text", {"maxLines": 1}],
        ["text", 12, "Mido's, Top Right"], ["insert", 3, 12, 0], ["mount", 1, "hud", null]
    ]));
    u.tick(&Input::default());
    // (texts 4 and 12 beside the one that changes last: taffy measures them at their least width, then takes their size
    //  from its cache)
    for (id, text) in
        [(9, "6 within reach now. 11 of the 11 here still to find."), (2, "Kokiri Sword"), (5, "Kokiri Sword")]
    {
        u.commit(json!([["text", id, text]]));
        u.tick(&Input::default());
        for id in [4, 12] {
            let e = &u.core.texts[&(1, id)];
            let w = u.core.layout_of(1, id).unwrap()[2];
            let mut whole = crate::text::layout(&mut crate::text::Fonts::new(), &e.text, &e.style, e.scale);
            whole.break_lines(Some(w));
            assert_eq!(e.layout.size(), whole.size(), "text {id} drawn as its {w} px have room for");
        }
    }
}

/// A window opened by a key or a button shows its focus at once, though the mouse was used last; one a click opened does
/// not.
#[test]
fn a_window_opened_by_a_key_shows_its_focus_and_one_by_a_click_does_not() {
    for click in [false, true] {
        let mut u = Ui::new();
        let at = |x: f32, pressed: u32, released: u32| Input {
            pointer: [x, 300.0],
            flags: flag::POINTER_IN,
            pressed,
            released,
            ..Input::default()
        };
        u.tick(&at(10.0, 0, 0));
        u.tick(&at(400.0, 0, 0));
        if click {
            u.tick(&at(400.0, button::LEFT, 0));
            u.tick(&at(400.0, 0, button::LEFT));
        }
        assert!(u.core.pointer_mode(), "the mouse used last");
        window(&mut u);
        u.tick(&at(700.0, 0, 0));
        u.tick(&at(700.0, 0, 0));
        assert_eq!(u.core.focused().1, Some((1, 2)));
        assert_eq!(u.core.pointer_mode(), click, "opened by a click: {click}");
    }
}

/// Down from a window's tabs reaches the panel's first control, a tall List, not the button under it.
#[test]
fn down_from_the_tabs_reaches_the_first_control_of_their_panel() {
    let mut u = Ui::new();
    u.commit(json!([["style", 1, {"size": {"width": 900, "height": 700}}], ["style", 2, {"size": {"width": 800, "height": 500}}], ["style", 3, {"flexDirection": "column"}],
        ["create", 1, "Window", {"title": "W", "style": 1}],
        ["create", 2, "Tabs", {"titles": ["One", "Two"], "onChange": true}], ["insert", 1, 2, 0],
        ["create", 3, "Box", {"style": 3}], ["insert", 2, 3, 0],
        ["create", 4, "List", {"count": 30, "selected": 0, "itemSize": 40, "style": 2, "autoFocus": true, "onPress": true, "onChange": true}],
        ["insert", 3, 4, 0],
        ["create", 5, "Pressable", {"onPress": true}], ["create", 6, "Text", null], ["text", 6, "Mark"],
        ["insert", 5, 6, 0], ["insert", 3, 5, 0], ["mount", 1, "window", {"focus": true}]]));
    let nav = |nav| Input { nav, ..Input::default() };
    u.tick(&nav(0));
    u.tick(&nav(0));
    assert_eq!(u.core.focused().1, Some((1, 4)));
    u.tick(&nav(navb::UP));
    assert_eq!(u.core.focused().1, Some((1, 2)), "Up from its first row: the tabs");
    u.tick(&nav(0));
    u.tick(&nav(navb::DOWN));
    assert_eq!(u.core.focused().1, Some((1, 4)), "Down: the List");
    u.tick(&nav(navb::UP));
    assert_eq!(u.core.focused().1, Some((1, 2)), "Up from its first row: the tabs");
}

/// The tab keys' caps end where the strip does, the keyboard's narrow ones as a pad's wide ones.
#[test]
fn the_tab_keys_caps_end_at_the_strips_edge_on_the_keyboard_and_a_pad() {
    let props = crate::ops::NodeProps { prompts: true, ..Default::default() };
    let room = |g: u32| {
        let [a, b] = crate::paint::tab_span(&props, [0.0, 500.0], 1.0, g);
        assert_eq!(a, 500.0 - b, "as much at both ends");
        a
    };
    let caps: Vec<(usize, f32)> = [(1, room(0)), (2, room(1)), (2, room(2))].to_vec();
    for (letters, room) in caps {
        assert_eq!(room, if letters == 1 { 38.0 } else { 50.0 }, "{letters} letters");
    }
}
