use serde_json::{Value, json};

use super::*;
use crate::input::nav as navb;
use crate::shadow::{Grants, Shadow};

const ALL: Grants = Grants { hud: true, window: true, settings: true, world: true };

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
    u.commit(json!([["create", 1, "Window", {"title": "W", "onClose": true}],
        ["create", 2, "Pressable", {"onPress": true, "onFocus": true}], ["create", 3, "Pressable", {"onPress": true}],
        ["create", 4, "Slider", {"min": 0, "max": 10, "step": 1, "value": 5, "onChange": true}],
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

#[test]
fn a_list_that_grows_changes_and_is_emptied_lays_out_again() {
    // (hero-hud's rupee log: a row, then a new one before it, then all gone. Its rows are out of flow, which taffy keeps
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
        ["create", 2, "TextInput", {"value": "hello world", "label": "Name", "help": "Who it is", "onChange": true}],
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

/// The menu's script in a headless run (RX_VK_MENU_SCRIPT: its TABR and TABL, the renderer's ui_host_nav) moves the
/// hosted page's top Tabs drawn in its host's banner, as Q and E do: l8's boot walk stayed on its first tab.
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
    assert_eq!(crate::ops::decimals(0.00001), None, "more decimals than a slider writes");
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
    for dy in [10.0, 50.0, 120.0] {
        move_to(&mut u, [at[0] + 300.0, at[1] + dy], 0);
        let (now, _) = u.core.scroll_of((1, 2));
        assert!((now - dy / travel * most).abs() < 0.5, "{dy}: {now}");
    }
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

/// One highlight, by the input's mode: with the keys and the pad the focus lights its whole row (a focusRow Box);
/// with the pointer only the control under it shows, never the row.
#[test]
fn the_keys_light_the_focused_controls_row_and_the_pointer_its_control() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["style", 1, {"flexDirection": "row", "size": {"width": 600, "height": 60}}],
        ["style", 2, {"size": {"width": 100, "height": 40}}],
        ["create", 2, "Box", {"style": 1, "focusRow": true}], ["create", 3, "Text", null], ["text", 3, "Name"],
        ["create", 4, "Pressable", {"onPress": true, "style": 2}],
        ["insert", 2, 3, 0], ["insert", 2, 4, 0], ["insert", 1, 2, 0], ["mount", 1, "window", {"focus": true}]]));
    u.tick(&Input::default());
    let focus = u.core.color("$focus").unwrap();
    let edged = |f: &crate::core::Frame, r: [f32; 4]| {
        f.list.quads.iter().any(|q| {
            q.border[0] > 0.0
                && (0..3).all(|i| (q.border_color[i] - focus[i] * q.border_color[3] / focus[3].max(1e-3)).abs() < 0.02)
                && (0..4).all(|i| (q.rect[i] - r[i]).abs() < 0.5)
        })
    };
    let row = u.core.layout_of(1, 2).unwrap();
    let row = [row[0], row[1], row[0] + row[2], row[1] + row[3]];
    let ctl = u.core.hit((1, 4)).unwrap().rect;
    u.core.set_focus(Some((1, 4)));
    let f = u.tick(&Input { nav: navb::LEFT, ..Input::default() }).unwrap();
    assert!(edged(&f, row) && !edged(&f, ctl), "keys: the row lit, not the control alone");
    let at = [(ctl[0] + ctl[2]) * 0.5, (ctl[1] + ctl[3]) * 0.5];
    let f = u.tick(&Input { pointer: at, flags: flag::POINTER_IN, ..Input::default() }).unwrap();
    assert!(u.core.pointer_mode());
    assert!(edged(&f, ctl) && !edged(&f, row), "pointer: the control under it, not its row");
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
    let (r, row) = crate::widgets::popup_rect([100.0, 100.0, 500.0, 160.0], 30, [1920.0, 1080.0], 1.0);
    assert!((r[3] - r[1] - 11.0 * row).abs() < 0.5, "eleven rows under it: {r:?}");
    let (r, _) = crate::widgets::popup_rect([100.0, 900.0, 500.0, 960.0], 30, [1920.0, 1080.0], 1.0);
    assert!(r[3] <= 900.0 && (r[3] - r[1] - 11.0 * row).abs() < 0.5, "near the bottom: above it, eleven rows: {r:?}");
    let (r, _) = crate::widgets::popup_rect([100.0, 100.0, 500.0, 160.0], 4, [1920.0, 1080.0], 1.0);
    assert!((r[3] - r[1] - 4.0 * row).abs() < 0.5, "a short list: as long as it is");
}

/// A long dropdown's list scrolls as every Scroll does: its scrollbar (the shared one) dragged 1:1, the wheel's glide.
#[test]
fn a_long_dropdowns_list_has_the_shared_scrollbar_dragged_one_to_one() {
    let mut u = Ui::new();
    let options: Vec<String> = (0..30).map(|i| format!("Option {i}")).collect();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Choice", {"options": options, "value": 0, "onChange": true}],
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
fn a_click_opens_a_choice_as_a_dropdown_and_a_click_on_an_option_chooses_it() {
    let mut u = Ui::new();
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Choice", {"options": ["Low", "Medium", "High", "Ultra"], "value": 1, "onChange": true}],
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
        ["create", 2, "Choice", {"options": ["A", "B", "C"], "value": 0, "onChange": true}],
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

#[test]
fn tab_titles_take_their_texts_width_and_scroll_to_the_selected_one_when_they_pass_the_strip() {
    let mut f = crate::text::Fonts::new();
    let titles: Vec<Arc<str>> = ["NFC", "A much longer title", "Mods"].into_iter().map(Arc::from).collect();
    let (c, _) = paint::tab_cells(&mut f, &titles, 0, [0.0, 2000.0], 1.0, true, false, 0.0);
    let w = |c: [f32; 2]| c[1] - c[0];
    assert!(w(c[1]) > w(c[0]) * 2.0, "as wide as its text: {c:?}");
    assert!((c[0][0] - (2000.0 - c[2][1])).abs() < 1.0, "the group centred: {c:?}");
    // (a strip narrower than them: the last selected shows whole, the first scrolled out)
    let (c, _) = paint::tab_cells(&mut f, &titles, 2, [0.0, 300.0], 1.0, true, false, 0.0);
    assert!(c[2][0] >= 0.0 && c[2][1] <= 300.5, "the selected one in view: {c:?}");
    assert!(c[0][0] < 0.0);
}

#[test]
fn switching_tabs_moves_no_tab_title_whether_they_fit_tight_or_scroll() {
    let mut f = crate::text::Fonts::new();
    let titles: Vec<Arc<str>> =
        ["General", "Graphics", "Audio", "Controls", "Mods"].into_iter().map(Arc::from).collect();
    let (wide, _) = paint::tab_cells(&mut f, &titles, 0, [0.0, 4000.0], 1.0, true, false, 0.0);
    let natural = wide[4][1] - wide[0][0];
    // (they fit; they fit only with less room either side; they pass the strip and scroll)
    for (case, room) in [4000.0, natural - 40.0, natural * 0.5].into_iter().enumerate() {
        let (first, mut off) = paint::tab_cells(&mut f, &titles, 0, [0.0, room], 1.0, true, false, 0.0);
        if case == 1 {
            assert!(first[0][0] >= 0.0 && first[4][1] <= room + 0.5, "less room either side, no scroll: {first:?}");
        }
        let mut cells = first.clone();
        for sel in 1..5 {
            let (c, o) = paint::tab_cells(&mut f, &titles, sel, [0.0, room], 1.0, true, false, off);
            let whole = cells[sel][0] >= -0.5 && cells[sel][1] <= room + 0.5;
            if whole {
                assert_eq!(c, cells, "tab {sel} was in view: nothing moves (room {room})");
            } else {
                assert!(c[sel][0] >= -0.5 && c[sel][1] <= room + 0.5, "tab {sel} brought into view: {c:?}");
            }
            (cells, off) = (c, o);
        }
        // (back to the first and on to the second: the second, whole in view, moves nothing)
        let (c, o) = paint::tab_cells(&mut f, &titles, 0, [0.0, room], 1.0, true, false, off);
        let (d, _) = paint::tab_cells(&mut f, &titles, 1, [0.0, room], 1.0, true, false, o);
        if c[1][0] >= -0.5 && c[1][1] <= room + 0.5 {
            assert_eq!(c, d, "room {room}");
        }
    }
}

/// A Choice with the focus, in a window: (its Choice is node 2, value 1 of 8).
fn choice(u: &mut Ui) {
    u.commit(json!([["create", 1, "Window", {"title": "W"}],
        ["create", 2, "Choice", {"options": ["A", "B", "C", "D", "E", "F", "G", "H"], "value": 1, "onChange": true}],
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
    Host {
        rect: m.page(),
        mod_id: "test".into(),
        surface: 1,
        bar: Some(m.tabs()),
        action: Some(m.action()),
        hint_bar: m.hint_bar(),
        lift: compact,
        density: m.density(),
        ..Host::default()
    }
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
        ["create", 2, "TextInput", {"onChange": true}], ["create", 3, "Keybind", {"onChange": true}], ["insert", 1, 2, 0], ["insert", 1, 3, 0],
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
    u.commit(json!([["create", 1, "Box", null], ["style", 1, {"size": {"width": 400}}],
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
    u.commit(json!([["create", 1, "Window", {"title": "W"}], ["create", 2, "Keybind", {"onChange": true}],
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
