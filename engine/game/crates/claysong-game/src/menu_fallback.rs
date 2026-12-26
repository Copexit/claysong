//! The Insert menu's fallback: a few rows drawn with the mods' UI (UI, `api::services::ui`) when the menu's system mods (`system/menu` and
//! `system/mods-tab`, TypeScript) do not run (the script engine or a script failed to load or start). Engine code, not a
//! mod: its tree is the engine's own (`engine:menu-fallback`, `api::services::ui::ENGINE_PREFIX`), so it is never in the
//! mods' list, `profile.json` or the trust file, and a player cannot list, switch or remove it (game/DESIGN.md: the one
//! built-in part with no folder of its own). Never the normal path: it mounts only while one of the two does not run, and
//! UI thread hosts its page in `system/menu`'s place whenever it has one (`game_ui::core::Host`'s `fallback`, set by
//! `crate::ui` for the Insert menu's body).
//!
//! Its rows: what happened to the menu (it is starting, it never started, or it stopped after its faults, the last one's reason), Resume
//! (closes the menu: the host's `@close` key), Restart the menu (system/menu started again, when it stopped), Output
//! resolution (the `output_res` setting, this PC's sizes from the renderer's capabilities), Turn mods off (every mod of the player's switched off, from the next
//! start) with Restart now after it, and Quit (asked first). Built only while the menu is open.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use api::call::ModId;
use api::json::string as js;
use api::loader::{Edit, Loader, State};
use api::script::FaultStop;
use api::services::Services;
use api::settings::{SettingKind, SettingValue};
use game_sites::MainThread;
use game_ui::events::{Kind, Payload};
use host_sys::settings_connection;

/// The engine tree's id.
pub const ID: &str = "engine:menu-fallback";
/// The system mods it stands in for: it shows while one of them does not run.
pub const MENU_MODS: [&str; 2] = ["system/menu", "system/mods-tab"];
/// The menu's own system mod (the one Restart the menu starts again).
pub const MENU: &str = "system/menu";
/// The Output resolution setting's key.
pub const RESOLUTION: &str = "output_res";
/// The renderer's option that says the Insert menu is open (`MkwVkRenderer.option` 1).
#[cfg(test)]
const MENU_OPEN: i32 = 1;
/// The most options a `Choice` takes (the UI channel's cap).
const CHOICES: usize = 64;

/// What a button or a choice does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Quit asked: its question shown.
    AskQuit,
    /// Quit.
    Quit,
    /// The question answered no.
    No,
    /// Every mod of the player's switched off.
    ModsOff,
    /// Restart now.
    Restart,
    /// The menu's system mod that stopped after its faults started again (its id).
    RestartMenu(String),
    /// The resolution set to the value of the option's index.
    Resolution(Vec<i32>),
}

/// Why the menu is not there, for the menu's system mod that is down (system/menu or system/mods-tab): what the page's
/// first lines say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Down {
    /// It is starting: it waits for its frame to start (`Pending`), as the menu's system mods do for a few seconds at a
    /// start, when a mod's permission prompt opens the menu before they run.
    Starting {
        /// Its id.
        id: String,
    },
    /// It never started (no script engine, its start failed, it is not installed), or stopped for another reason.
    NotStarted {
        /// Its id.
        id: String,
        /// Why, as its row in the loader says it, on one line (`""`: no row, no script engine).
        why: String,
    },
    /// It ran and the runtime stopped it after its faults (the reap's `FaultStop`).
    Stopped {
        /// Its id.
        id: String,
        /// Its faults in the minute before the stop.
        faults: u32,
        /// The last one's place and reason, on one line.
        last: String,
    },
}

impl Default for Down {
    fn default() -> Self {
        Self::NotStarted { id: MENU.to_owned(), why: String::new() }
    }
}

/// The longest reason the page shows, in chars (the log has it whole).
const REASON_CHARS: usize = 240;

/// `text` on one line, at most [`REASON_CHARS`] chars (and an ellipsis).
fn one_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > REASON_CHARS { line.chars().take(REASON_CHARS).collect::<String>() + "…" } else { line }
}

impl Down {
    /// What the loader's row of `id` says (its state, why, and the faults that stopped it), `None` for no row.
    #[must_use]
    pub fn of(id: &str, row: Option<(State, &str, Option<&FaultStop>)>) -> Self {
        match row {
            Some((State::Stopped, _, Some(f))) => {
                Self::Stopped { id: id.to_owned(), faults: f.count, last: one_line(&format!("{}: {}", f.at, f.what)) }
            }
            Some((State::Pending, _, _)) => Self::Starting { id: id.to_owned() },
            Some((_, why, _)) => Self::NotStarted { id: id.to_owned(), why: one_line(why) },
            None => Self::NotStarted { id: id.to_owned(), why: String::new() },
        }
    }

    /// The mod that is down.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Starting { id } | Self::NotStarted { id, .. } | Self::Stopped { id, .. } => id,
        }
    }
}

/// What the page drew from: why the menu is down, the resolution row, and the player's mods that are on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Why the menu is not there.
    pub down: Down,
    /// `output_res`'s texts of its values (in English: the page translates them), its values and its value now
    /// (`None`: no such row).
    pub resolution: Option<(Vec<String>, Vec<i32>, i32)>,
    /// Which of those values is the monitor's own size (`WxH`, shown `%ux%u (native)` in the menu's language).
    pub native: Option<usize>,
    /// The player's mods that are on (the ones Turn mods off switches off).
    pub mods_on: Vec<String>,
}

/// The tree drawn, and each input node's action.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Built {
    /// Its batch.
    pub ops: String,
    /// Each input node's action, by its id.
    pub actions: BTreeMap<u32, Action>,
}

/// The page's styles (the kit's looks, `modapi/ui/kit.tsx`: its Section, Button and Field), by their ids.
const STYLES: [(u32, &str); 7] = [
    (PAGE, r#"{"flexDirection":"column","gap":"$space.3"}"#),
    (TITLE, r#"{"color":"$accent","fontSize":"$text.large","fontWeight":"bold"}"#),
    (
        DIVIDER,
        r#"{"size":{"height":2},"alignSelf":"stretch","background":"$border","margin":{"top":"$space.1","bottom":"$space.1"}}"#,
    ),
    (
        BUTTON,
        r##"{"flexDirection":"row","alignItems":"center","justifyContent":"center","gap":"$space.2","minSize":{"height":"$row"},"padding":{"left":"$space.5","right":"$space.5","top":"$space.2","bottom":"$space.2"},"borderRadius":"$radius","background":"$surfaceRaised","border":2,"borderColor":"#00000000","color":"$ink","hover":{"background":"$hover"},"focus":{"borderColor":"$focus","background":"$hover"},"press":{"background":"$accent","color":"$accentInk"},"alignSelf":"start"}"##,
    ),
    (MUTED, r#"{"color":"$muted"}"#),
    (FIELD, r#"{"flexDirection":"row","alignItems":"center","gap":"$space.4","minSize":{"height":"$row"}}"#),
    (FIELD_LABEL, r#"{"flexGrow":1,"flexShrink":0,"maxSize":{"width":"50%"},"color":"$ink"}"#),
];
const PAGE: u32 = 1;
const TITLE: u32 = 2;
const DIVIDER: u32 = 3;
const BUTTON: u32 = 4;
const MUTED: u32 = 5;
const FIELD: u32 = 6;
const FIELD_LABEL: u32 = 7;

/// A tree being built (UI's ops).
#[derive(Default)]
struct Tree {
    ops: Vec<String>,
    next: u32,
    actions: BTreeMap<u32, Action>,
}

impl Tree {
    fn node(&mut self, parent: u32, ty: &str, props: &str) -> u32 {
        self.next += 1;
        let id = self.next;
        self.ops.push(format!("[\"create\",{id},\"{ty}\",{{{props}}}]"));
        if parent != 0 {
            self.ops.push(format!("[\"insert\",{parent},{id},0]"));
        }
        id
    }

    fn text(&mut self, parent: u32, t: &str, style: u32) {
        let id = self.node(parent, "Text", &if style == 0 { String::new() } else { format!("\"style\":{style}") });
        self.ops.push(format!("[\"text\",{id},{}]", js(t)));
    }

    /// A titled column (the kit's Section): its title, a line under it.
    fn section(&mut self, parent: u32, title: &str) -> u32 {
        let id = self.node(parent, "Box", &format!("\"style\":{PAGE}"));
        self.text(id, title, TITLE);
        self.node(id, "Box", &format!("\"style\":{DIVIDER}"));
        id
    }

    fn button(&mut self, parent: u32, focus: &str, label: &str, extra: &str, a: Option<Action>) {
        let props =
            format!("\"style\":{BUTTON},\"label\":{},\"focusKey\":{},\"onPress\":true{extra}", js(label), js(focus));
        let id = self.node(parent, "Pressable", &props);
        self.text(id, label, 0);
        if let Some(a) = a {
            self.actions.insert(id, a);
        }
    }
}

/// The page for `facts`: `asking` Quit's question in its stead, `turned_off` the note after Turn mods off.
#[must_use]
pub fn build(facts: &Facts, asking: bool, turned_off: bool) -> Built {
    build_in(&api::services::i18n::menu_lang(), facts, asking, turned_off)
}

/// [`build`] in language `lang` (its texts the engine's, `game/strings`).
#[must_use]
pub fn build_in(lang: &str, facts: &Facts, asking: bool, turned_off: bool) -> Built {
    let tr = |en: &str| crate::engine_text::text_in(lang, en);
    let mut t = Tree { ops: vec!["[\"reset\"]".to_owned()], ..Tree::default() };
    t.ops.extend(STYLES.iter().map(|(id, def)| format!("[\"style\",{id},{def}]")));
    let root = t.node(0, "Scroll", "");
    let page = t.node(root, "Box", &format!("\"style\":{PAGE}"));
    if asking {
        let sec = t.section(page, &tr("Quit"));
        t.text(sec, &tr("Quit the game? Progress since your last save is lost."), 0);
        let line = t.node(sec, "Box", &format!("\"style\":{FIELD}"));
        t.button(line, "@yes", &tr("Quit"), "", Some(Action::Quit));
        t.button(line, "@no", &tr("Cancel"), ",\"autoFocus\":true", Some(Action::No));
    } else {
        let sec = match &facts.down {
            Down::Starting { id } => {
                let sec = t.section(page, &tr("Claysong's menu is starting"));
                let line = tr("The menu's system mod (%s) is starting: it shows in a moment.").replacen("%s", id, 1);
                t.text(sec, &line, MUTED);
                sec
            }
            Down::NotStarted { id, why } => {
                let sec = t.section(page, &tr("Claysong's menu could not start"));
                let line = tr("The menu's system mod (%s) did not start, so this is the fallback. The log says why.")
                    .replacen("%s", id, 1);
                t.text(sec, &line, MUTED);
                if !why.is_empty() {
                    t.text(sec, why, MUTED);
                }
                sec
            }
            Down::Stopped { id, faults, last } => {
                let sec = t.section(page, &tr("Claysong's menu stopped"));
                let line =
                    tr("The menu's system mod (%s) stopped after %s faults, so this is the fallback. The last: %s")
                        .replacen("%s", id, 1)
                        .replacen("%s", &faults.to_string(), 1)
                        .replacen("%s", last, 1);
                t.text(sec, &line, MUTED);
                sec
            }
        };
        t.button(sec, "@close", &tr("Resume"), ",\"autoFocus\":true", None);
        if let Down::Stopped { id, .. } = &facts.down {
            t.button(sec, "@restart-menu", &tr("Restart the menu"), "", Some(Action::RestartMenu(id.clone())));
        }
        if let Some((texts, values, now)) = &facts.resolution {
            let options = texts
                .iter()
                .enumerate()
                .map(|(i, o)| js(&if facts.native == Some(i) { native_text(&tr, o) } else { tr(o) }))
                .collect::<Vec<_>>()
                .join(",");
            let index = values.iter().position(|v| v == now).unwrap_or(0);
            let label = tr("Output resolution");
            let field = t.node(sec, "Box", &format!("\"style\":{FIELD}"));
            t.text(field, &label, FIELD_LABEL);
            let id = t.node(
                field,
                "Choice",
                &format!(
                    "\"label\":{},\"focusKey\":{},\"options\":[{options}],\"value\":{index},\"onChange\":true",
                    js(&label),
                    js(RESOLUTION)
                ),
            );
            t.actions.insert(id, Action::Resolution(values.clone()));
        }
        if !facts.mods_on.is_empty() {
            let help = format!(
                ",\"help\":{}",
                js(&tr("Switches off %s: from the next start.").replacen("%s", &facts.mods_on.join(", "), 1))
            );
            t.button(sec, "@mods-off", &tr("Turn mods off"), &help, Some(Action::ModsOff));
        }
        if turned_off {
            t.text(sec, &tr("Your mods are off from the next start."), MUTED);
            t.button(sec, "@restart", &tr("Restart now"), "", Some(Action::Restart));
        }
        t.button(sec, "@quit", &tr("Quit"), "", Some(Action::AskQuit));
    }
    t.ops.push(format!("[\"mount\",{root},\"settings\",null]"));
    Built { ops: format!("[{}]", t.ops.join(",")), actions: t.actions }
}

/// The Output resolution setting's choices as the page shows them: its own (the game's size), then this PC's output
/// sizes (`WxH`, `WxH (native)` the monitor's own: the renderer's capabilities), with their values (each its index) and
/// the one chosen; `None` with no such setting.
#[allow(clippy::type_complexity, reason = "Facts' fields, as they are")]
fn resolution_of(services: &Services) -> Option<((Vec<String>, Vec<i32>, i32), Option<usize>)> {
    let rows = services.settings.borrow().menu().rows();
    let r = rows.iter().find(|r| r.key == RESOLUTION)?;
    let SettingKind::Choice { choices, .. } = &r.kind else { return None };
    let mut texts: Vec<String> = choices.iter().map(|c| (*c).to_owned()).collect();
    let mut native = None;
    if let Some(caps) = host_sys::settings_connection::capabilities() {
        native = caps.sizes().iter().position(|z| z.native == 1).map(|i| i + texts.len());
        texts.extend(caps.sizes().iter().map(size_text));
    }
    texts.truncate(CHOICES);
    let values = (0..i32::try_from(texts.len()).unwrap_or(0)).collect();
    let now = match r.value {
        SettingValue::Int(i) => i32::try_from(i).unwrap_or(0),
        _ => 0,
    };
    Some(((texts, values, now), native.filter(|i| *i < CHOICES)))
}

/// An output size as the page names it, `WxH`. (The Aspect ratio's widening of a 16:9 size to the monitor's shape,
/// the renderer's `picture_for`, is not in the capabilities: shown as the size itself.)
fn size_text(z: &host_sys::settings_connection::LsSize) -> String {
    // (the picture it makes, widened to the monitor's shape, as the renderer's row named it)
    let (w, h) = if z.picture_w > 0 && z.picture_h > 0 { (z.picture_w, z.picture_h) } else { (z.w, z.h) };
    if z.reduced == 1 { format!("{w}x{h} (reduced)") } else { format!("{w}x{h}") }
}

/// The monitor's own size `WxH` as `%ux%u (native)` says it, in the language `tr` looks up.
fn native_text(tr: &dyn Fn(&str) -> String, size: &str) -> String {
    let (w, h) = size.split_once('x').unwrap_or((size, ""));
    tr("%ux%u (native)").replacen("%u", w, 1).replacen("%u", h, 1)
}

/// The facts now: why the menu is down (as given), the Output resolution setting and the loader's mods.
fn facts(down: Down, services: &Services) -> Facts {
    let (resolution, native) = resolution_of(services).map_or((None, None), |(r, n)| (Some(r), n));
    let snap = crate::mods_host::latest(true);
    let mods_on = snap.rows.iter().filter(|r| r.enabled && !r.system && !r.required).map(|r| r.id.clone()).collect();
    Facts { down, resolution, native, mods_on }
}

/// Why the first of the menu's system mods that does not run (`runs` says which do) is down, as the loader's row of it
/// says.
#[must_use]
pub fn down(loader: &Loader, runs: &dyn Fn(&str) -> bool) -> Down {
    let id = MENU_MODS.iter().copied().find(|m| !runs(m)).unwrap_or(MENU);
    Down::of(id, loader.rows().iter().find(|r| r.id == id).map(|r| (r.state, r.why.as_str(), r.fault_stop.as_ref())))
}

/// Whether the fallback shows: one of the menu's system mods does not run (`runs` says which do).
#[must_use]
pub fn wanted(runs: &dyn Fn(&str) -> bool) -> bool {
    MENU_MODS.iter().any(|m| !runs(m))
}

/// The fallback's state between frames.
#[derive(Default)]
struct Fallback {
    built: Built,
    asking: bool,
    turned_off: bool,
    shown: bool,
}

static STATE: Mutex<Option<Fallback>> = Mutex::new(None);

impl Fallback {
    fn apply(&mut self, services: &Services, node: u32, kind: Kind, number: Option<f64>) {
        let Some(a) = self.built.actions.get(&node).cloned() else { return };
        match (a, kind) {
            (Action::AskQuit, Kind::Press) => self.asking = true,
            (Action::No, Kind::Press) => self.asking = false,
            (Action::Quit, Kind::Press) => {
                self.asking = false;
                let _ = settings_connection::action(settings_connection::Action::Press("quit"));
            }
            (Action::ModsOff, Kind::Press) => {
                for id in facts(Down::default(), services).mods_on {
                    crate::mods_host::queue(Edit::Switch { id, on: false });
                }
                self.turned_off = true;
            }
            (Action::Restart, Kind::Press) => {
                let _ = settings_connection::action(settings_connection::Action::Press("restart"));
            }
            (Action::RestartMenu(id), Kind::Press) => {
                crate::mods_host::queue(Edit::Restart { id });
            }
            (Action::Resolution(values), Kind::Change) => {
                let i = number.filter(|v| v.is_finite() && *v >= 0.0 && v.fract() == 0.0 && *v < 1e6);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                if let Some(&v) = i.and_then(|i| values.get(i as usize)) {
                    let menu = services.settings.borrow().menu();
                    if let Some(r) = menu.rows().iter().find(|r| r.key == RESOLUTION) {
                        menu.set(&r.mod_id, RESOLUTION, SettingValue::Int(i64::from(v)));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The fallback's frame (the acquire phase, after the services'): its events, then its page mounted while it is
/// [`wanted`] and the menu is open, taken down once it is not. `down` (what is down, and why) is asked only then.
pub fn frame(main: &MainThread, services: &Services, down: impl FnOnce() -> Down) {
    let want = wanted(&|m| services.runs_id(m));
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let st = guard.get_or_insert_with(Fallback::default);
    // (the usual frame: the menu's mods run and the fallback is not shown, so it has no events either)
    if !want && !st.shown {
        return;
    }
    let id = ModId::new(ID);
    for e in services.engine_ui_take_events(&id) {
        let n = match e.payload {
            Payload::Number(n) => Some(n),
            _ => None,
        };
        st.apply(services, e.node, e.kind, n);
    }
    if !want {
        if st.shown {
            let _ = services.engine_ui_commit(main, &id, "[[\"reset\"]]");
            *st = Fallback::default();
        }
        return;
    }
    if !host_sys::settings_connection::menu_open() && st.shown {
        return;
    }
    let b = build(&facts(down(), services), st.asking, st.turned_off);
    if b.ops != st.built.ops {
        st.built = b;
        st.shown = true;
        if let Err(why) = services.engine_ui_commit(main, &id, &st.built.ops) {
            host_sys::log::warn(&format!("menu: the fallback could not be drawn: {why}"));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_output_size_is_its_width_and_height_never_a_made_text() {
        let z = |w, h, native| host_sys::settings_connection::LsSize { w, h, native, ..Default::default() };
        assert_eq!(size_text(&z(5120, 1440, 0)), "5120x1440");
        assert_eq!(size_text(&z(3840, 2160, 1)), "3840x2160", "the monitor's own: marked by the page");
        // (the picture the size makes, widened to the monitor's shape, and the game's own reduced size, as the row said)
        let wide = host_sys::settings_connection::LsSize {
            w: 2560,
            h: 1440,
            picture_w: 3440,
            picture_h: 1440,
            ..Default::default()
        };
        assert_eq!(size_text(&wide), "3440x1440");
        let reduced = host_sys::settings_connection::LsSize { w: 2048, h: 1152, reduced: 1, ..Default::default() };
        assert_eq!(size_text(&reduced), "2048x1152 (reduced)");
        let f = Facts {
            resolution: Some((vec!["Game's (2048x1152)".into(), "3840x2160".into()], vec![0, 1], 1)),
            native: Some(1),
            ..Facts::default()
        };
        let b = build_in("en", &f, false, false);
        assert!(b.ops.contains("\"3840x2160 (native)\""), "{}", b.ops);
    }

    use super::*;

    fn kinds(b: &Built) -> Vec<Action> {
        b.actions.values().cloned().collect()
    }

    #[test]
    fn the_page_has_resume_the_resolution_mods_off_and_quit() {
        let f = Facts {
            resolution: Some((vec!["Native".into(), "1080p".into()], vec![0, 1], 1)),
            mods_on: vec!["local/a".into()],
            ..Facts::default()
        };
        let b = build(&f, false, false);
        assert!(b.ops.contains("\"focusKey\":\"@close\""), "Resume closes the menu: {}", b.ops);
        assert!(b.ops.contains("\"options\":[\"Native\",\"1080p\"],\"value\":1"), "{}", b.ops);
        assert_eq!(kinds(&b), [Action::Resolution(vec![0, 1]), Action::ModsOff, Action::AskQuit]);
        let none = build(&Facts::default(), false, true);
        assert_eq!(
            kinds(&none),
            [Action::Restart, Action::AskQuit],
            "no mods on, no resolution row: after Turn mods off"
        );
    }

    #[test]
    fn it_shows_when_a_menu_mod_is_broken_and_only_then() {
        assert!(!wanted(&|_| true), "both run: the TS menu");
        assert!(wanted(&|m| m != "system/menu"), "the settings mod did not start");
        assert!(wanted(&|m| m != "system/mods-tab"), "the Mods tab mod did not start");
        assert!(wanted(&|_| false), "no script engine");
    }

    /// The UI thread as a test sees it: the messages sent, the events to post.
    #[derive(Default)]
    struct Sink {
        sent: Mutex<Vec<game_ui::core::Msg>>,
        post: Mutex<Vec<game_ui::events::Event>>,
    }

    impl api::services::ui::UiSink for Sink {
        fn send(&self, m: game_ui::core::Msg) {
            self.sent.lock().unwrap_or_else(PoisonError::into_inner).push(m);
        }
        fn take_events(&self) -> (Vec<game_ui::events::Event>, u64) {
            (std::mem::take(&mut *self.post.lock().unwrap_or_else(PoisonError::into_inner)), 0)
        }
    }

    /// The last batch sent for the fallback's tree: its serial and whether it mounts a settings page.
    fn last_batch(sink: &Sink) -> Option<(u32, bool)> {
        use game_ui::ops::{Change, Surface};
        sink.sent.lock().unwrap_or_else(PoisonError::into_inner).iter().rev().find_map(|m| match m {
            game_ui::core::Msg::Batch { mod_serial, id, changes, .. } if &**id == ID => {
                Some((*mod_serial, changes.iter().any(|c| matches!(c, Change::Mount(_, Surface::Settings)))))
            }
            _ => None,
        })
    }

    /// No script engine: the fallback's frame needs none.
    struct NoScripts;

    impl api::script::ScriptHost for NoScripts {
        fn start(
            &mut self,
            _: &MainThread,
            _: &mut Services,
            _: &api::script::ScriptMod,
        ) -> Result<(), api::script::StartError> {
            Ok(())
        }
        fn frame_begin(&mut self, _: &MainThread, _: u64) {}
        fn fire(&mut self, _: &MainThread, _: &mut Services, _: u16, _: &api::value::Value, _: Option<&ModId>) {}
        fn settle(&mut self, _: &MainThread, _: &mut Services) {}
        fn frame_end(&mut self, _: &MainThread) {}
        fn stop(&mut self, _: &MainThread, _: &ModId, _: &str) {}
        fn reap(&mut self, _: &MainThread) -> Vec<(ModId, api::script::Stop)> {
            Vec::new()
        }
    }

    #[test]
    fn the_real_services_show_it_on_ui_while_the_menu_mod_does_not_run_and_hear_its_presses() {
        let main = MainThread::for_tests();
        let mut s = Services::for_tests(std::sync::Arc::new(api::disk::MemDisk::new()));
        let sink = std::sync::Arc::new(Sink::default());
        s.set_hosts(api::services::host::Hosts {
            ui: Some(std::sync::Arc::clone(&sink) as std::sync::Arc<dyn api::services::ui::UiSink>),
            ..Default::default()
        });
        *STATE.lock().unwrap_or_else(PoisonError::into_inner) = None;
        // (the Insert menu open, as when the player presses: closed, a page once shown is not built again)
        host_sys::fake::set_renderer_option(MENU_OPEN, 1);
        // (no script engine here: system/menu and system/mods-tab never started, as when theirs failed)
        frame(&main, &s, Down::default);
        let (serial, mounted) = last_batch(&sink).expect("its batch sent to the UI thread");
        assert!(mounted, "its settings page, which the menu hosts in system/menu's place");
        let built = STATE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|f| f.built.clone()).unwrap();
        let quit = built.actions.iter().find(|(_, a)| **a == Action::AskQuit).map(|(n, _)| *n).expect("Quit");
        // (the player presses Quit: the event reaches the fallback at the next frame, and it asks)
        sink.post.lock().unwrap_or_else(PoisonError::into_inner).push(game_ui::events::Event {
            mod_serial: serial,
            node: quit,
            kind: Kind::Press,
            payload: Payload::None,
        });
        s.ui_frame_begin(&main, &mut NoScripts);
        frame(&main, &s, Down::default);
        let st = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(st.as_ref().is_some_and(|f| f.asking && f.built.ops.contains("\"@yes\"")), "Quit asks first");
    }

    #[test]
    fn its_batches_are_ones_ui_keeps() {
        let f = Facts {
            resolution: Some((vec!["Native".into(), "1080p".into()], vec![0, 1], 1)),
            mods_on: vec!["local/a".into()],
            ..Facts::default()
        };
        let grants = game_ui::shadow::Grants { hud: false, window: false, settings: true, world: false };
        for b in [build(&f, false, true), build(&f, true, false)] {
            let batch: serde_json::Value = serde_json::from_str(&b.ops).expect("JSON");
            game_ui::shadow::Shadow::default().commit(&batch, grants, &|_| Ok(())).expect("kept whole");
        }
    }

    #[test]
    fn its_tree_is_the_engines_never_a_mods() {
        assert!(api::services::ui::is_engine(&ModId::new(ID)));
        assert!(!api::manifest::id_valid(ID), "no mod can have its id");
    }

    #[test]
    fn a_menu_that_never_started_says_so_with_its_reason_and_offers_no_restart() {
        let down = Down::of(MENU, Some((State::Failed, "its entry threw:\n  TypeError", None)));
        assert_eq!(down, Down::NotStarted { id: MENU.into(), why: "its entry threw: TypeError".into() });
        let b = build_in("en", &Facts { down, ..Facts::default() }, false, false);
        assert!(b.ops.contains("Claysong's menu could not start"), "{}", b.ops);
        assert!(b.ops.contains("The menu's system mod (system/menu) did not start"), "{}", b.ops);
        assert!(b.ops.contains("\"its entry threw: TypeError\""), "its reason on a line: {}", b.ops);
        assert!(!b.ops.contains("@restart-menu"), "{}", b.ops);
        assert_eq!(Down::of(MENU, None), Down::default(), "no row: no script engine");
        // (stopped, not by its faults: said as not started, with its reason)
        let plain = Down::of(MENU, Some((State::Stopped, "it called mods.stop()", None)));
        assert!(matches!(plain, Down::NotStarted { .. }), "{plain:?}");
    }

    /// At a start the menu opens before its system mods run when a mod asks for its permissions (the prompt opens it):
    /// a menu mod that only waits for its frame to start (`Pending`) is starting, never "could not start".
    #[test]
    fn a_menu_that_is_still_starting_says_so_not_that_it_could_not_start() {
        for id in MENU_MODS {
            let b = build_in(
                "en",
                &Facts { down: Down::of(id, Some((State::Pending, "", None))), ..Facts::default() },
                false,
                false,
            );
            assert!(!b.ops.contains("could not start"), "{id}: {}", b.ops);
            assert!(!b.ops.contains("did not start"), "{id}: {}", b.ops);
            assert!(b.ops.contains("Claysong's menu is starting"), "{id}: {}", b.ops);
            assert!(b.ops.contains(&format!("The menu's system mod ({id}) is starting")), "{id}: {}", b.ops);
            assert!(b.ops.contains("@close"), "Resume is there while it starts: {}", b.ops);
        }
    }

    #[test]
    fn a_menu_stopped_by_its_faults_says_how_many_and_the_last_and_offers_a_restart() {
        let f = FaultStop {
            count: 3,
            at: "claysong/ui flush".into(),
            what: "interrupted: it ran past the 5 ms of CPU it may (6.4 ms of CPU,\n21.6 ms on the wall clock)".into(),
        };
        let down = Down::of(MENU, Some((State::Stopped, "stopped after 3 faults", Some(&f))));
        let Down::Stopped { id, faults, last } = &down else { panic!("{down:?}") };
        assert_eq!((id.as_str(), *faults), (MENU, 3));
        assert_eq!(
            last,
            "claysong/ui flush: interrupted: it ran past the 5 ms of CPU it may (6.4 ms of CPU, 21.6 ms on the wall clock)"
        );
        let b = build_in("en", &Facts { down, ..Facts::default() }, false, false);
        assert!(b.ops.contains("Claysong's menu stopped"), "{}", b.ops);
        assert!(
            b.ops
                .contains("(system/menu) stopped after 3 faults, so this is the fallback. The last: claysong/ui flush"),
            "{}",
            b.ops
        );
        assert!(!b.ops.contains("did not start"), "{}", b.ops);
        assert_eq!(kinds(&b), [Action::RestartMenu(MENU.into()), Action::AskQuit], "Resume, Restart the menu, Quit");
        assert!(b.ops.contains("\"@close\"") && b.ops.contains("\"@restart-menu\""), "{}", b.ops);
        let long = FaultStop { count: 4, at: "the frame".into(), what: "x".repeat(1000) };
        let Down::Stopped { last, .. } = Down::of(MENU, Some((State::Stopped, "", Some(&long)))) else { panic!() };
        assert_eq!(last.chars().count(), REASON_CHARS + 1, "cut, the log has it whole");
    }

    #[test]
    fn only_the_mods_tab_down_names_it_and_restarts_it() {
        let tab = "system/mods-tab";
        let f = FaultStop { count: 3, at: "the frame".into(), what: "it ran 9 ms of CPU".into() };
        let down = Down::of(tab, Some((State::Stopped, "stopped after 3 faults", Some(&f))));
        assert_eq!(down.id(), tab);
        let b = build_in("en", &Facts { down, ..Facts::default() }, false, false);
        assert!(b.ops.contains("(system/mods-tab) stopped after 3 faults"), "{}", b.ops);
        assert!(!b.ops.contains("(system/menu)"), "{}", b.ops);
        assert_eq!(kinds(&b), [Action::RestartMenu(tab.into()), Action::AskQuit]);
        let never = Down::of(tab, Some((State::Failed, "not installed", None)));
        let b = build_in("en", &Facts { down: never, ..Facts::default() }, false, false);
        assert!(b.ops.contains("(system/mods-tab) did not start") && b.ops.contains("not installed"), "{}", b.ops);
    }

    #[test]
    fn quit_asks_first() {
        let b = build(&Facts::default(), true, false);
        assert!(b.ops.contains("\"@yes\"") && b.ops.contains("\"@no\""), "{}", b.ops);
        assert_eq!(kinds(&b), [Action::Quit, Action::No]);
    }

    #[test]
    fn the_fallback_speaks_the_menus_language() {
        let b = build_in("fr", &Facts::default(), false, false);
        assert!(b.ops.contains("Reprendre") && b.ops.contains("Quitter"), "{}", b.ops);
        assert!(!b.ops.contains("\"Resume\""), "{}", b.ops);
    }
}
