//! UI's spike metrics, game-free (game/DESIGN.md, "The spike's metrics"): `cargo run --release -p game-ui --example
//! ui_metrics [<folder for the pictures>]`. Prints one JSON line a measure:
//!
//! - `idle`: a present with nothing changed (a window of 500 nodes laid out and painted once): its CPU time;
//! - `menu`: a present with one text changed in it (the menu's typical frame), and one whose every style resolves
//!   again (a theme change): their CPU time, and the draw list's size (what the GPU draws a frame);
//! - `cjk_4k`: 2,000 distinct CJK letters in a window at 3840 x 2160: the atlas's pages and CPU bytes, and its upload;
//! - `nav`: the controller's Down and Right over a 20 x 10 grid of controls: a step's CPU time;
//! - `pictures`: CJK and Arabic lines drawn by the reference renderer into `<folder>/ui_cjk_arabic.png`.
//!
//! The system's fonts are read for CJK and Arabic (Noto CJK, Noto Sans Arabic, or Windows' own): with none, their
//! letters fall back and the line says so.

use std::sync::Arc;
use std::time::Instant;

use game_ui::core::{Core, Msg};
use game_ui::input::{Input, nav};
use game_ui::shadow::{Grants, Shadow};
use serde_json::{Value, json};

const ALL: Grants = Grants { hud: true, window: true, settings: true, world: true };

struct Ui {
    core: Core,
    shadow: Shadow,
    size: (u32, u32),
}

impl Ui {
    fn new(w: u32, h: u32) -> Self {
        Self { core: Core::new(), shadow: Shadow::default(), size: (w, h) }
    }

    fn commit(&mut self, b: &Value) {
        let changes = self.shadow.commit(b, ALL, &|_| Ok(())).expect("a batch the main thread keeps");
        self.core.apply(Msg::Batch { mod_serial: 1, id: Arc::from("metrics"), name: Arc::from("Metrics"), changes });
    }

    fn tick(&mut self, i: &Input) -> Option<game_ui::draw::Frame> {
        self.core.tick(i, self.size.0, self.size.1)
    }
}

/// Microseconds a call of `f`, the median of `n`.
fn time(n: usize, mut f: impl FnMut()) -> f64 {
    let mut v: Vec<f64> = (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// A window of `rows` rows of a label and a value each (about 2.5 nodes a row), as the menu's page.
fn menu_window(rows: u32) -> Value {
    let mut ops = vec![
        json!(["style", 1, {"flexDirection": "row", "gap": 12, "size": {"height": 44}, "padding": {"left": 12, "right": 12},
            "alignItems": "center", "hover": {"background": "$selected"}, "focus": {"borderColor": "$focus"}, "border": 2}]),
        json!(["style", 2, {"flexGrow": 1, "color": "$ink"}]),
        json!(["style", 3, {"color": "$accent", "size": {"width": 120}, "textAlign": "end"}]),
        json!(["create", 1, "Window", {"title": "Metrics"}]),
    ];
    let mut id = 2;
    for r in 0..rows {
        let (row, a, b, ta, tb) = (id, id + 1, id + 2, id + 3, id + 4);
        id += 5;
        ops.push(json!(["create", row, "Pressable", {"style": 1, "onPress": true}]));
        ops.push(json!(["create", a, "Box", {"style": 2}]));
        ops.push(json!(["create", b, "Box", {"style": 3}]));
        ops.push(json!(["create", ta, "Text", null]));
        ops.push(json!(["text", ta, format!("Setting number {r}")]));
        ops.push(json!(["create", tb, "Text", null]));
        ops.push(json!(["text", tb, format!("{}", r * 7)]));
        ops.push(json!(["insert", a, ta, 0]));
        ops.push(json!(["insert", b, tb, 0]));
        ops.push(json!(["insert", row, a, 0]));
        ops.push(json!(["insert", row, b, 0]));
        ops.push(json!(["insert", 1, row, 0]));
    }
    ops.push(json!(["mount", 1, "window", {"focus": true}]));
    Value::Array(ops)
}

fn idle_and_menu() {
    let mut u = Ui::new(1920, 1080);
    u.commit(&menu_window(100));
    let idle = Input { dt: 1.0 / 60.0, ..Input::default() };
    let first = Instant::now();
    let f = u.tick(&idle).expect("a first frame");
    let first_us = first.elapsed().as_secs_f64() * 1e6;
    for _ in 0..10 {
        u.tick(&idle);
    }
    let idle_us = time(10_000, || {
        u.tick(&idle);
    });
    println!(
        "{}",
        json!({"measure": "idle", "nodes": u.shadow.len(), "first_frame_us": first_us, "idle_present_us": idle_us,
            "quads": f.list.quads.len(), "batches": f.list.batches.len(), "clips": f.list.clips.len(),
            "vertices": f.list.vertices.len()})
    );
    // (one text changed a present: the root laid out and painted again)
    let mut n = 0u32;
    let one_text = time(300, || {
        n += 1;
        u.commit(&json!([["text", 5, format!("Setting number {n}")]]));
        u.tick(&idle);
    });
    let mut t = 0;
    let theme = time(50, || {
        t = 1 - t;
        u.core.apply(Msg::Theme(t));
        u.tick(&idle);
    });
    let f = u.tick(&Input { nav: nav::DOWN, ..idle.clone() }).unwrap_or_default();
    println!(
        "{}",
        json!({"measure": "menu", "one_text_present_us": one_text, "theme_change_present_us": theme,
            "layouts": u.core.work.layouts, "paints": u.core.work.paints,
            "draw_list_bytes": f.list.quads.len() * 96 + f.list.vertices.len() * 24 + f.list.indices.len() * 4
                + f.list.clips.len() * 48 + f.list.batches.len() * 20})
    );
}

fn cjk_4k() {
    let mut u = Ui::new(3840, 2160);
    // (2,000 distinct letters of the CJK Unified Ideographs, 40 a line, in a window filling the screen)
    let mut ops = vec![
        json!(["create", 1, "Window", {"title": "CJK", "width": 1800}]),
        json!(["style", 1, {"fontSize": "$text.body"}]),
    ];
    for (id, line) in (2..).zip(0..50u32) {
        let text: String = (0..40u32).filter_map(|k| char::from_u32(0x4E00 + line * 40 + k)).collect();
        ops.push(json!(["create", id, "Text", {"style": 1}]));
        ops.push(json!(["text", id, text]));
        ops.push(json!(["insert", 1, id, 0]));
    }
    ops.push(json!(["mount", 1, "window", null]));
    u.commit(&Value::Array(ops));
    let t = Instant::now();
    let f = u.tick(&Input::default()).expect("a frame");
    let us = t.elapsed().as_secs_f64() * 1e6;
    let upload: usize = f.pages.iter().map(|p| p.pixels.len()).sum();
    let s = u.core.atlas().stats();
    println!(
        "{}",
        json!({"measure": "cjk_4k", "first_frame_us": us, "atlas_bytes": u.core.atlas().bytes(), "pages": s.pages,
            "glyphs": s.glyphs, "skipped": s.skipped, "evictions": s.evictions, "first_upload_bytes": upload,
            "fonts": u.core.fonts().families()})
    );
}

fn nav_grid() {
    let mut u = Ui::new(1920, 1080);
    let mut ops = vec![
        json!(["style", 1, {"flexDirection": "row", "flexWrap": "wrap", "gap": 8, "size": {"width": 1400}}]),
        json!(["style", 2, {"size": {"width": 60, "height": 40}, "focus": {"background": "$accent"}}]),
        json!(["create", 1, "Window", {"title": "Grid", "width": 1460}]),
        json!(["create", 2, "Box", {"style": 1}]),
        json!(["insert", 1, 2, 0]),
    ];
    for k in 0..200u32 {
        ops.push(json!(["create", 10 + k, "Pressable", {"style": 2}]));
        ops.push(json!(["insert", 2, 10 + k, 0]));
    }
    ops.push(json!(["mount", 1, "window", {"focus": true}]));
    u.commit(&Value::Array(ops));
    u.tick(&Input::default());
    u.tick(&Input::default());
    let mut d = 0;
    let step = time(1000, || {
        d += 1;
        let dir = if d % 3 == 0 { nav::RIGHT } else { nav::DOWN };
        u.tick(&Input { nav: dir, ..Input::default() });
    });
    println!("{}", json!({"measure": "nav", "controls": 200, "step_present_us": step, "focused": u.core.focused().1}));
}

fn pictures(dir: &str) {
    let mut u = Ui::new(1280, 400);
    u.commit(&json!([
        ["style", 1, {"padding": 24, "gap": 12, "background": "$surface", "borderRadius": 12, "size": {"width": 1200}}],
        ["style", 2, {"direction": "rtl", "fontSize": "$text.title"}],
        ["style", 3, {"fontSize": "$text.title"}],
        ["create", 1, "Box", {"style": 1}],
        ["create", 2, "Text", {"style": 3}], ["text", 2, "森の村 · 海拉鲁 · 하이랄"],
        ["create", 3, "Text", {"style": 2}], ["text", 3, "غابة كوكيري -- مرحبا بك في هايرول"],
        ["create", 4, "Text", {"style": 3}], ["text", 4, "Forest Village, Overworld Field"],
        ["insert", 1, 2, 0], ["insert", 1, 3, 0], ["insert", 1, 4, 0],
        ["mount", 1, "hud", null]
    ]));
    let f = u.tick(&Input::default()).expect("a frame");
    let mut tex = game_ui::reference::Textures::default();
    tex.take(&f);
    let pic = game_ui::reference::render(&f, &tex);
    let path = std::path::Path::new(dir).join("ui_cjk_arabic.png");
    let ok = std::fs::write(&path, pic.png()).is_ok();
    println!(
        "{}",
        json!({"measure": "pictures", "path": path.to_string_lossy(), "written": ok,
        "fonts": u.core.fonts().families(), "glyphs": u.core.atlas().stats().glyphs})
    );
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    idle_and_menu();
    nav_grid();
    cjk_4k();
    pictures(&dir);
}
