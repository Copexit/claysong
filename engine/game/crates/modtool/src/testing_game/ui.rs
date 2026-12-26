//! The fake game's UI (`game.ui`): the UI thread's [`Core`], run synchronously at each frame of the test, so a mod's
//! `claysong/ui` tree gets real layout (taffy, parley with the bundled fonts) headless, and the reference
//! renderer draws its picture (`snapshot()`). The test acts as the player through the same input the renderer gives.

use std::cell::RefCell;
use std::sync::Arc;

use api::services::ui::UiSink;
use game_ui::core::{Core, Host, Msg};
use game_ui::draw::Frame;
use game_ui::events::{Event, Kind as Ev, Payload};
use game_ui::input::{Input, button, flag, nav};
use game_ui::menu_layout::Screen;
use game_ui::reference::{Picture, Textures};
use serde_json::{Value as J, json};

/// The target the fake game draws at.
pub const SIZE: [u32; 2] = [1920, 1080];

// (the UI's Core holds the fonts' caches, which stay on one thread: the fake game's, where the test, the services and
//  its sink all run)
thread_local! {
    static INNER: RefCell<Inner> = RefCell::new(Inner::default());
}

struct Inner {
    core: Core,
    /// The target, pixels ([`SIZE`], or what a test hosts a page at).
    size: [u32; 2],
    events: Vec<Event>,
    textures: Textures,
    picture: Option<Picture>,
    /// The page the test hosts as the Insert menu hosts one (`game.ui.host`): its input is the menu's.
    host: Option<Host>,
    /// The Compact menu setting, which the compact key or button flips, and its asks acted on.
    compact: bool,
    compacts: u32,
    /// Each mod's batches kept (by its id): how many, and the last one's changes as `Change::summary` gives them.
    batches: std::collections::HashMap<String, (u64, J)>,
    /// Each World root's place as the main thread last told it (none: not shown), by its mod's serial and its id.
    worlds: std::collections::HashMap<(u32, u32), Option<game_ui::core::WorldPlace>>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            core: Core::default(),
            size: SIZE,
            events: Vec::new(),
            textures: Textures::default(),
            picture: None,
            host: None,
            compact: false,
            compacts: 0,
            batches: std::collections::HashMap::new(),
            worlds: std::collections::HashMap::new(),
        }
    }
}

/// The Insert menu's parts on a target of `size`, at the Medium Menu size (`game_ui::menu_layout`).
fn menu_screen(size: [u32; 2], compact: bool) -> Screen {
    #[allow(clippy::cast_precision_loss)]
    let (w, h) = (size[0] as f32, size[1] as f32);
    Screen { w, h, unit: h / 720.0 * 0.9, safe: h * 0.025, compact, bar: false }
}

/// A settings page's host as the menu hosts one: in its card, its tabs and its power menu in the banner.
fn menu_host(mod_id: &str, size: [u32; 2], compact: bool) -> Host {
    let m = menu_screen(size, compact);
    Host {
        rect: m.page(),
        mod_id: mod_id.into(),
        surface: 1,
        bar: Some(m.tabs()),
        hint_bar: m.hint_bar(),
        lift: compact,
        action: Some(m.action()),
        density: m.density(),
        ..Host::default()
    }
}

/// A debug page's place on a 1920 x 1080 target.
const DEBUG_RECT: [f32; 4] = [240.0, 160.0, 1680.0, 980.0];

/// UI as the fake game runs it (its state the fake game's thread's).
#[derive(Debug, Default)]
pub struct FakeUi;

fn with<T>(f: impl FnOnce(&mut Inner) -> T) -> T {
    INNER.with(|i| f(&mut i.borrow_mut()))
}

impl UiSink for FakeUi {
    fn send(&self, m: Msg) {
        with(|g| {
            // (the test's runs never read the system's fonts: the same pictures on every PC)
            g.core.fonts().set_system_auto(false);
            if let Msg::Batch { id, changes, .. } = &m {
                let e = g.batches.entry(id.to_string()).or_insert((0, J::Null));
                e.0 += 1;
                e.1 = changes.iter().map(game_ui::ops::Change::summary).collect();
            }
            if let Msg::World { mod_serial, id, place } = &m {
                g.worlds.insert((*mod_serial, *id), *place);
            }
            g.core.apply(m);
        });
    }

    fn take_events(&self) -> (Vec<Event>, u64) {
        with(|g| (std::mem::take(&mut g.events), 0))
    }
}

fn draw(g: &mut Inner, f: &Frame) {
    g.textures.take(f);
    g.picture = Some(game_ui::reference::render(f, &g.textures));
}

impl FakeUi {
    fn tick(&self, input: &Input) {
        with(|g| {
            let mut input = input.clone();
            if let Some(h) = &g.host {
                input.flags |= flag::MENU_OPEN | flag::HOSTED;
                input.host = Some(h.clone());
            }
            if let Some(f) = g.core.tick(&input, g.size[0], g.size[1]) {
                draw(g, &f);
            }
            // (compact: the setting flipped, the menu's page laid out so from the next present, as the game's)
            let asks = g.core.output().compacts;
            if asks.wrapping_sub(g.compacts) % 2 == 1 {
                g.compact = !g.compact;
            }
            g.compacts = asks;
            let compact = g.compact;
            if let Some(h) = g.host.as_mut().filter(|h| h.surface == 1) {
                *h = menu_host(&h.mod_id, g.size, compact);
            }
            let ev = g.core.take_events();
            g.events.extend(ev);
            // (a focused window takes the player's input from the game, as in the game; passInput leaves it)
            host_sys::fake::set_ui_focus(g.core.output().flags & game_ui::input::out::FOCUS != 0);
        });
    }

    /// One call of `game.ui`'s.
    pub fn call(&self, op: &str, a: &J) -> Result<J, String> {
        match op {
            // (each frame of the test: a present with no input, its dt the frame's: the animations' clock)
            "tick" => {
                #[allow(clippy::cast_possible_truncation)]
                let dt = a.as_f64().map_or(1.0 / 60.0, |d| d as f32);
                // (the present on the host's clock, the fake's: the frame's, as claysong/time's now() reads it)
                self.tick(&Input { dt, now_ns: host_sys::time::now_ns(), ..Input::default() });
                Ok(J::Null)
            }
            "tree" => Ok(with(|g| g.core.tree())),
            // (a mod's settings or debug page hosted, as the Insert menu hosts one; null: none)
            "host" => {
                let host = match a {
                    J::Null => None,
                    J::Object(o) => {
                        let mod_id = o.get("mod").and_then(J::as_str).ok_or("game.ui.host({ mod, surface? })")?;
                        let surface = match o.get("surface").and_then(J::as_str) {
                            None | Some("settings") => 1,
                            Some("debug") => 2,
                            Some(_) => return Err("game.ui.host: surface is \"settings\" or \"debug\"".into()),
                        };
                        // (the window the test hosts it in: the target's size from now on)
                        let side = |k: &str, d: u32| -> Result<u32, String> {
                            match o.get(k) {
                                None | Some(J::Null) => Ok(d),
                                Some(v) => v
                                    .as_u64()
                                    .and_then(|v| u32::try_from(v).ok())
                                    .filter(|v| (320..=8192).contains(v))
                                    .ok_or_else(|| format!("game.ui.host: {k} is pixels, 320 to 8192")),
                            }
                        };
                        let size = [side("width", SIZE[0])?, side("height", SIZE[1])?];
                        let compact = with(|g| {
                            g.size = size;
                            g.compact
                        });
                        Some(if surface == 1 {
                            menu_host(mod_id, size, compact)
                        } else {
                            Host { rect: DEBUG_RECT, mod_id: mod_id.into(), surface, ..Host::default() }
                        })
                    }
                    _ => return Err("game.ui.host({ mod, surface? }) or host(null)".into()),
                };
                with(|g| {
                    if host.is_none() {
                        g.size = SIZE;
                    }
                    g.host = host;
                });
                self.tick(&Input::default());
                Ok(J::Null)
            }
            "layout" | "press" | "click" => {
                let key = self.target(a)?;
                if op == "layout" {
                    let r = with(|g| g.core.layout_of(key.0, key.1))
                        .ok_or("game.ui.layout: it is not laid out (not shown?)")?;
                    return Ok(json!({ "x": r[0], "y": r[1], "width": r[2], "height": r[3] }));
                }
                let p = with(|g| g.core.middle_of(key)).ok_or("game.ui.press: it is not drawn")?;
                let at = |pressed, released, buttons| Input {
                    flags: flag::POINTER_IN,
                    pointer: p,
                    pressed,
                    released,
                    buttons,
                    ..Input::default()
                };
                self.tick(&at(0, 0, 0));
                self.tick(&at(button::LEFT, 0, button::LEFT));
                self.tick(&at(0, button::LEFT, 0));
                Ok(J::Null)
            }
            "nav" => {
                let bit = match a.as_str() {
                    Some("up") => nav::UP,
                    Some("down") => nav::DOWN,
                    Some("left") => nav::LEFT,
                    Some("right") => nav::RIGHT,
                    Some("confirm") => nav::CONFIRM,
                    Some("back") => nav::BACK,
                    Some("tabPrev") => nav::TAB_PREV,
                    Some("tabNext") => nav::TAB_NEXT,
                    Some("reset") => nav::RESET,
                    Some("compact") => nav::COMPACT,
                    _ => {
                        return Err("game.ui.nav(dir): \"up\", \"down\", \"left\", \"right\", \"confirm\", \"back\", \
                                     \"tabPrev\", \"tabNext\", \"reset\" or \"compact\""
                            .into());
                    }
                };
                self.tick(&Input { nav: bit, flags: flag::PAD, ..Input::default() });
                Ok(J::Null)
            }
            "type" => {
                let text = a.as_str().ok_or("game.ui.type(text): text")?;
                self.tick(&Input { text: text.into(), ..Input::default() });
                Ok(J::Null)
            }
            "key" => {
                let vk = a.as_u64().and_then(|v| u16::try_from(v).ok()).ok_or("game.ui.key(vk): a virtual-key code")?;
                self.tick(&Input { keys: vec![vk], ..Input::default() });
                Ok(J::Null)
            }
            // (a control given a value by the player at once: { target, value })
            "change" => {
                let key = self.target(&a["target"])?;
                let payload = match &a["value"] {
                    J::String(t) => Payload::Text(t.clone()),
                    v => Payload::Number(v.as_f64().ok_or("game.ui.change(target, value): a number or a text")?),
                };
                if !with(|g| g.core.change(key, payload)) {
                    return Err("game.ui.change: not a control that hears a change (or it is disabled)".into());
                }
                self.tick(&Input::default());
                Ok(J::Null)
            }
            // (a control acted on by the player at once: pressed, its text submitted (a change first), its default
            //  asked for)
            "activate" | "submit" | "reset" => {
                let key = self.target(&a["target"])?;
                let ok = with(|g| match op {
                    "activate" => g.core.act(key, Ev::Press, Payload::None),
                    "reset" => g.core.act(key, Ev::Reset, Payload::None),
                    _ => {
                        let text = a["text"].as_str().unwrap_or_default().to_string();
                        g.core.change(key, Payload::Text(text.clone()));
                        g.core.act(key, Ev::Submit, Payload::Text(text))
                    }
                });
                if !ok {
                    return Err(format!("game.ui.{op}: not a control that hears it (or it is disabled)"));
                }
                self.tick(&Input::default());
                Ok(J::Null)
            }
            // (how a node is drawn, and a colour as the theme draws it: what a test compares a look with)
            "look" => {
                let key = self.target(a)?;
                with(|g| g.core.look_of(key.0, key.1))
                    .ok_or_else(|| "game.ui.look: it is not laid out (not shown?)".into())
            }
            "color" => {
                let text = a.as_str().ok_or("game.ui.color(text): \"#rrggbb\", \"#rrggbbaa\" or \"$token\"")?;
                let c =
                    with(|g| g.core.color(text)).ok_or_else(|| format!("game.ui.color: \"{text}\" is no colour"))?;
                Ok(json!(c))
            }
            "focused" => {
                let (w, f) = with(|g| g.core.focused());
                Ok(
                    json!({ "window": w.map(|k| k.1), "control": f.map(|k| k.1), "pointer": with(|g| g.core.pointer_mode()) }),
                )
            }
            // (the pointer moved onto a node's middle (null: off every window), and what it hovers: a control's id)
            "hover" => {
                // (null: the pointer off the picture, over no window)
                let (p, flags) = match a {
                    J::Null => ([-100.0, -100.0], 0),
                    t => {
                        let key = self.target(t)?;
                        (with(|g| g.core.middle_of(key)).ok_or("game.ui.hover: it is not drawn")?, flag::POINTER_IN)
                    }
                };
                self.tick(&Input { flags, pointer: p, ..Input::default() });
                Ok(J::Null)
            }
            "hovered" => Ok(json!(with(|g| g.core.hovered()).map(|k| k.1))),
            // (the row the focus lights in the keys' and the pad's mode, by its id; null none)
            "litRow" => Ok(json!(with(|g| g.core.lit_row()).map(|k| k.1))),
            // (what the help card shows: { label, help }, null none)
            "help" => Ok(with(|g| {
                let o = g.core.output();
                json!({ "label": o.label.as_deref(), "help": o.help.as_deref() })
            })),
            // (the hints the page gives the controller bar now: [{ action, label, keyName? }])
            "hints" => {
                let h = with(|g| g.core.hints());
                Ok(J::Array(h.as_deref().unwrap_or_default().iter().map(|h| {
                    json!({ "action": h.action.name(), "label": &*h.label, "keyName": h.key_name.as_deref() })
                }).collect()))
            }
            // (the Choice open as a dropdown, its list's box and row height (target px) and its cursor; null: none)
            "dropdown" => {
                let d = with(|g| g.core.dropdown().zip(g.core.dropdown_cursor()));
                Ok(d.map_or(J::Null, |((k, r, row), c)| {
                    json!({ "control": k.1, "x": r[0], "y": r[1], "width": r[2] - r[0], "height": r[3] - r[1],
                        "row": row, "cursor": c })
                }))
            }
            // (the player clicks the open dropdown's option `index`)
            "pick" => {
                let i = a.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or("game.ui.pick(index): an index")?;
                let p = with(|g| g.core.dropdown_option_at(i))
                    .ok_or("game.ui.pick: no dropdown open, or that option is scrolled out of its view")?;
                let at = |pressed, released, buttons| Input {
                    flags: flag::POINTER_IN,
                    pointer: p,
                    pressed,
                    released,
                    buttons,
                    ..Input::default()
                };
                self.tick(&at(0, 0, 0));
                self.tick(&at(button::LEFT, 0, button::LEFT));
                self.tick(&at(0, button::LEFT, 0));
                Ok(J::Null)
            }
            // (a Scroll's or List's offset now and where it eases to, virtual px)
            "scroll" => {
                let key = self.target(a)?;
                let (now, to) = with(|g| g.core.scroll_of(key));
                Ok(json!({ "offset": now, "target": to }))
            }
            // (the windows mounted, back to front; one closed by the player is open: false)
            "windows" => Ok(with(|g| g.core.windows())),
            // (each World root mounted and where the main thread placed it this frame: on the picture or not)
            "worlds" => Ok(with(|g| {
                let tree = g.core.tree();
                let roots = tree.as_array().cloned().unwrap_or_default();
                let out: Vec<J> = roots
                    .into_iter()
                    .filter(|r| r["surface"] == "world")
                    .map(|r| {
                        let key = (r["mod"].as_u64().unwrap_or(0) as u32, r["root"].as_u64().unwrap_or(0) as u32);
                        let p = g.worlds.get(&key).copied().flatten();
                        json!({
                            "mod": key.0, "root": r["node"], "visible": p.is_some(),
                            "fx": p.map_or(0.0, |p| p.fx), "fy": p.map_or(0.0, |p| p.fy),
                            "x": p.map_or(0.0, |p| p.fx * SIZE[0] as f32), "y": p.map_or(0.0, |p| p.fy * SIZE[1] as f32),
                            "depth": p.map_or(0.0, |p| p.depth), "alpha": p.map_or(0.0, |p| p.alpha),
                            "point": p.map(|p| json!({ "x": p.point[0], "y": p.point[1], "z": p.point[2] })),
                        })
                    })
                    .collect();
                J::Array(out)
            })),
            // (the player on a window: its close box pressed; its title bar dragged by { dx, dy }; its grip by them)
            "close" | "move" | "resize" => {
                let key = self.window(&a["target"])?;
                let hs = with(|g| g.core.window_handles(key)).ok_or("game.ui: the window is not drawn")?;
                let at = match op {
                    "close" => hs[1],
                    "move" => hs[0],
                    _ => hs[2],
                };
                let d = [a["dx"].as_f64().unwrap_or(0.0) as f32, a["dy"].as_f64().unwrap_or(0.0) as f32];
                let to = [at[0] + d[0], at[1] + d[1]];
                self.drag(at, if op == "close" { at } else { to });
                Ok(J::Null)
            }
            // (a click where no window is: the input given back to the game)
            "clickOutside" => {
                let p = with(|g| g.core.outside_windows()).ok_or("game.ui.clickOutside: the windows cover it all")?;
                self.drag(p, p);
                Ok(J::Null)
            }
            "canvas" => {
                let key = self.target(a)?;
                with(|g| g.core.canvas_of(key)).ok_or_else(|| "game.ui.canvas: not a Canvas".into())
            }
            // (an Image node's src, and its pixels' size once the UI thread has them)
            "imageOf" => {
                let key = self.target(a)?;
                let (src, size) = with(|g| g.core.image_of(key)).ok_or("game.ui.image: not an Image with a src")?;
                Ok(json!({ "src": &*src, "size": size }))
            }
            // (the hosted page now: its root's mod and id, null none)
            "hosted" => Ok(with(|g| g.core.hosted()).map_or(J::Null, |k| json!({ "mod": k.0, "root": k.1 }))),
            // (the menu round the hosted settings page: compact or not, and where its parts are, pixels, the controller
            //  bar shown (the keys' mode, as the menu opens): compact's card and help card pushed up above it)
            "menu" => Ok(with(|g| {
                let compact = g.compact;
                let m = Screen { bar: true, ..menu_screen(g.size, compact) };
                let r = |r: [f32; 4]| json!({ "x": r[0], "y": r[1], "width": r[2], "height": r[3] });
                let [x0, y0, x1, y1] = m.tabs();
                json!({ "compact": compact, "density": m.density(), "card": r(m.card()), "help": r(m.help()),
                    "banner": r([0.0, 0.0, m.w, m.banner_h()]), "tabs": r([x0, y0, x1 - x0, y1 - y0]),
                    "hints": r(Screen { bar: true, ..m }.bar()) })
            })),
            "batches" => {
                let id = a.as_str().unwrap_or_default();
                let (n, last) = with(|g| g.batches.get(id).cloned()).unwrap_or((0, J::Null));
                Ok(json!({ "count": n, "last": last }))
            }
            "snapshot" => {
                let png = with(|g| g.picture.as_ref().map(Picture::png).unwrap_or_default());
                // (its bytes, which fake.js makes a Uint8Array: what the guide and the tests read)
                Ok(J::Array(png.into_iter().map(J::from).collect()))
            }
            _ => Err(format!("game.ui.{op}: not in the fake game")),
        }
    }

    /// The player presses the left button at `from`, moves to `to` and lets go there, a present each.
    fn drag(&self, from: [f32; 2], to: [f32; 2]) {
        let at = |p, pressed, released, buttons| Input {
            flags: flag::POINTER_IN,
            pointer: p,
            pressed,
            released,
            buttons,
            ..Input::default()
        };
        self.tick(&at(from, 0, 0, 0));
        self.tick(&at(from, button::LEFT, 0, button::LEFT));
        self.tick(&at(to, 0, 0, button::LEFT));
        self.tick(&at(to, 0, button::LEFT, 0));
    }

    /// A window: its root node (as tree() or windows() gives it, `{ mod, root }` or `{ mod, id }`), or its title.
    fn window(&self, a: &J) -> Result<(u32, u32), String> {
        let list = with(|g| g.core.windows());
        let all = list.as_array().cloned().unwrap_or_default();
        let key = |w: &J| Some((u32::try_from(w["mod"].as_u64()?).ok()?, u32::try_from(w["root"].as_u64()?).ok()?));
        let found = match a {
            J::String(t) => all.iter().find(|w| w["title"].as_str() == Some(t)),
            _ => {
                let root = a.get("root").or_else(|| a.get("id")).and_then(J::as_u64);
                all.iter().find(|w| w["mod"].as_u64() == a["mod"].as_u64() && w["root"].as_u64() == root)
            }
        };
        found.and_then(key).ok_or_else(|| format!("game.ui: no window {a}"))
    }

    fn target(&self, a: &J) -> Result<(u32, u32), String> {
        // (a node of the tree as tree() gives it, or { mod, id }: its mod's serial and its id)
        if let (Some(m), Some(id)) = (a["mod"].as_u64(), a["id"].as_u64()) {
            let pair = u32::try_from(m).ok().zip(u32::try_from(id).ok());
            return pair.ok_or_else(|| "game.ui: no such node".to_string());
        }
        if let Some(id) = a.as_u64().and_then(|v| u32::try_from(v).ok()) {
            let tree = with(|g| g.core.tree());
            let serial = tree
                .as_array()
                .and_then(|l| l.first())
                .and_then(|r| r["mod"].as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .ok_or("game.ui: nothing is mounted")?;
            return Ok((serial, id));
        }
        let text = a.as_str().ok_or("game.ui: a target is a node id or a text shown")?;
        with(|g| g.core.find(text)).ok_or_else(|| format!("game.ui: no text \"{text}\" is shown"))
    }
}

/// The fake game's UI for a session: the last session's let go.
#[must_use]
pub fn new() -> Arc<FakeUi> {
    with(|g| *g = Inner::default());
    Arc::new(FakeUi)
}
