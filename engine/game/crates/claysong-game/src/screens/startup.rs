//! The start-up screen (shown while the renderer prepares its shaders and pipelines, before any mod runs): the logo,
//! the wordmark, the build's name, what the start does with a bar, a fade in from black and its end's fade back to it.
//! The renderer says what it shows (`MkwVkRenderer.startup_view`, `host_sys::settings_connection::startup_view`), in the
//! menu's language already; this builds its tree on UI, in the menu's theme, and the renderer paints it as it paints
//! every other UI frame.
//!
//! Nothing on it moves: every part has a place of a fixed size, there whether it shows anything or not (an empty line,
//! a bar at opacity 0), so a line or the bar coming or going, or a longer text, leaves the rest where it was.
//!
//! The same few nodes are built again whole (a reset) only when what it shows changes: its texts, the bar by a step of
//! 1/2000 (it eases towards the renderer's fraction between its updates), a fade by a step of 1/255. Nothing at all
//! once it ends.

use std::sync::Arc;
use std::time::Instant;

use api::json::string as js;
use game_ui::core::Msg;
use game_ui::ops::{Change, Surface};
use game_ui::shadow::{Grants, Shadow};
use host_sys::settings_connection::{LsStartupView, c_text};

/// The engine tree's id.
pub const ID: &str = "engine:startup";
/// Its UI serial: the mods' have `SERIAL_BIT` and count up from 1; this is far past any of theirs.
pub const SERIAL: u32 = api::services::ui::SERIAL_BIT | 0x7fff_ff00;
/// The logo's image id (an image's id is never used again in a run: the mods' count up from 1).
const LOGO_ID: u32 = 0x7fff_ff00; // (below MKW_UI_PAGE_BIT: an id with it names a glyph page)
/// The logo's `src`.
const LOGO_SRC: &str = "claysong.png";
/// The logo's PNG (`assets/claysong.png`).
pub(crate) const LOGO_PNG: &[u8] = include_bytes!("../../../../../assets/claysong.png");

/// What a build of the screen shows, as compared between presents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The renderer's texts: version, run name, step, title, percentage, left, right, hint.
    pub texts: [String; 8],
    /// The bar in steps of 1/[`BAR_STEPS`] (negative: none).
    pub bar: i32,
    /// The fade in steps of 1/255.
    pub fade: u8,
}

impl Shown {
    /// What `v` shows.
    #[must_use]
    pub fn of(v: &LsStartupView) -> Self {
        let texts = [
            c_text(&v.version),
            c_text(&v.run_name),
            c_text(&v.step),
            c_text(&v.title),
            c_text(&v.pct),
            c_text(&v.left),
            c_text(&v.right),
            c_text(&v.hint),
        ];
        Self { texts, bar: steps(fraction(v.fraction)), fade: alpha(v.fade) }
    }
}

/// The bar's steps: a third of a virtual px each.
pub const BAR_STEPS: u16 = 2000;
/// The fade in from black when the screen comes up, seconds.
const FADE_IN: f32 = 0.35;
/// The time the bar takes to cover most (1 - 1/e) of the way to a new fraction, seconds.
const BAR_EASE: f32 = 0.15;

/// The renderer's fraction: 0 to 1, or negative for no bar.
fn fraction(f: f32) -> f32 {
    if f >= 0.0 && f.is_finite() { f.min(1.0) } else { -1.0 }
}

fn steps(bar: f32) -> i32 {
    #[allow(clippy::cast_possible_truncation, reason = "from -1 to BAR_STEPS")]
    let n = if bar < 0.0 { -1 } else { (bar * f32::from(BAR_STEPS)).round() as i32 };
    n
}

fn alpha(a: f32) -> u8 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped first")]
    let n = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    n
}

/// The bar `dt` seconds on: eased from `shown` towards `target`, at once when there was none, it goes, or it goes back.
fn ease(shown: f32, target: f32, dt: f32) -> f32 {
    if shown < 0.0 || target <= shown {
        return target;
    }
    let next = shown + (target - shown) * (1.0 - (-dt / BAR_EASE).exp());
    if target - next < 1.0 / f32::from(BAR_STEPS) { target } else { next }
}

// (the styles, by their ids; sizes are virtual px of a 1080-line screen. Every part's height is fixed and none
// shrinks, so the column is as high whatever it shows)
const ROOT: u32 = 1;
const LOGO: u32 = 2;
const WORDMARK_SLOT: u32 = 3;
const WORDMARK: u32 = 4;
const VERSION_SLOT: u32 = 5;
const VERSION: u32 = 6;
const RUN_SLOT: u32 = 7;
const RUN_NAME: u32 = 8;
const STEP_SLOT: u32 = 9;
const STEP: u32 = 10;
const TITLE_SLOT: u32 = 11;
const TITLE: u32 = 12;
const BAR: u32 = 13;
const WELL: u32 = 14;
const FILL: u32 = 15;
const PCT: u32 = 16;
const PCT_FILLED: u32 = 17;
const UNDER: u32 = 18;
const LEFT: u32 = 19;
const RIGHT: u32 = 20;
const HINT_SLOT: u32 = 21;
const HINT: u32 = 22;
const FADE: u32 = 23;

/// The bar's inside: its width and height.
const WELL_SIZE: (f64, f64) = (687.0, 24.0);

/// A line's place: `height` high, `top` below what is above it, what does not fit in it cut off.
fn slot(top: u32, height: u32) -> String {
    format!(
        r#"{{"margin":{{"top":{top}}},"size":{{"width":1000,"height":{height}}},"flexShrink":0,"flexDirection":"column","overflow":"hidden"}}"#
    )
}

/// The styles that never change.
fn fixed_styles() -> [(u32, String); 18] {
    let (w, h) = WELL_SIZE;
    // (a text over the whole of the bar's inside, the same box on the empty part and on the filled one)
    let over = |color: &str| {
        format!(
            r#""position":"absolute","inset":{{"left":0,"top":0}},"size":{{"width":{w},"height":{h}}},"textAlign":"center","fontSize":17,"fontWeight":"bold","lineHeight":1.4,"color":"{color}""#
        )
    };
    let line = r#""position":"absolute","inset":{"left":0,"top":0},"size":{"width":"100%","height":"100%"},"textWrapMode":"noWrap","fontSize":20,"color":"$ink","opacity":0.8"#;
    [
        (
            ROOT,
            r#"{"size":{"width":"100%","height":"100%"},"flexDirection":"column","alignItems":"center","justifyContent":"center","padding":{"top":40},"background":"$backdrop","radialGradient":{"y":0.42,"radius":960,"color":"$backdropGlow"}}"#.to_owned(),
        ),
        (LOGO, r#"{"size":{"width":168,"height":168},"flexShrink":0}"#.to_owned()),
        (WORDMARK_SLOT, slot(20, 68)),
        // (the padding: the letter spacing after the last letter, so the letters are in the middle)
        (
            WORDMARK,
            r#"{"padding":{"left":9},"textAlign":"center","fontSize":54,"fontWeight":"bold","letterSpacing":9,"color":"$wordmark"}"#.to_owned(),
        ),
        (VERSION_SLOT, slot(4, 26)),
        (VERSION, r#"{"textAlign":"center","fontSize":19,"color":"$muted"}"#.to_owned()),
        (RUN_SLOT, slot(0, 22)),
        (RUN_NAME, r#"{"textAlign":"center","fontSize":16,"color":"$muted","opacity":0.75}"#.to_owned()),
        (STEP_SLOT, slot(44, 24)),
        (STEP, r#"{"textAlign":"center","fontSize":18,"letterSpacing":1,"color":"$accent"}"#.to_owned()),
        (TITLE_SLOT, slot(2, 42)),
        (TITLE, r#"{"textAlign":"center","fontSize":31,"fontWeight":"bold","color":"$inkBright"}"#.to_owned()),
        (
            WELL,
            format!(r#"{{"size":{{"width":{w},"height":{h}}},"flexShrink":0,"overflow":"hidden","borderRadius":"$radius.pill"}}"#),
        ),
        (PCT, format!("{{{}}}", over("$ink"))),
        (UNDER, r#"{"margin":{"top":14},"size":{"width":687,"height":28},"flexShrink":0,"overflow":"hidden"}"#.to_owned()),
        (RIGHT, format!(r#"{{{line},"textAlign":"right"}}"#)),
        (HINT_SLOT, slot(14, 56)),
        (HINT, r#"{"padding":{"left":50,"right":50},"textAlign":"center","fontSize":19,"color":"$muted"}"#.to_owned()),
    ]
}

/// The styles that change with what is shown.
fn changing_styles(s: &Shown) -> [(u32, String); 5] {
    let (w, h) = WELL_SIZE;
    let title = !s.texts[3].is_empty();
    let bar = title && s.bar >= 0;
    // (the fill is the whole inside, moved left out of the well by what is not done yet: a move is not rounded to whole
    // pixels, as a width is. Its percentage is moved back, so it stands where the empty part's does)
    let away = w * (1.0 - f64::from(s.bar.max(0)) / f64::from(BAR_STEPS));
    let line = r#""position":"absolute","inset":{"left":0,"top":0},"size":{"width":"100%","height":"100%"},"textWrapMode":"noWrap","fontSize":20,"color":"$ink","opacity":0.8"#;
    // (alone, a line stands in the middle; beside the time left or under the bar, at the left)
    let align = if bar || !s.texts[6].is_empty() { "left" } else { "center" };
    [
        (
            BAR,
            format!(
                r#"{{"margin":{{"top":18}},"size":{{"width":697,"height":34}},"flexShrink":0,"padding":4,"border":1,"borderColor":"$border","borderRadius":"$radius.pill","background":"$surfaceSunken","opacity":{}}}"#,
                u8::from(bar)
            ),
        ),
        (
            FILL,
            format!(
                r#"{{"position":"absolute","inset":{{"left":0,"top":0}},"size":{{"width":{w},"height":{h}}},"overflow":"hidden","borderRadius":"$radius.pill","background":"$accent","translate":{{"x":{:.3}}}}}"#,
                -away
            ),
        ),
        (
            PCT_FILLED,
            format!(
                r#"{{"position":"absolute","inset":{{"left":0,"top":0}},"size":{{"width":{w},"height":{h}}},"textAlign":"center","fontSize":17,"fontWeight":"bold","lineHeight":1.4,"color":"$accentInk","translate":{{"x":{away:.3}}}}}"#
            ),
        ),
        (LEFT, format!(r#"{{{line},"textAlign":"{align}"}}"#)),
        (
            FADE,
            format!(
                r##"{{"position":"absolute","inset":{{"left":0,"right":0,"top":0,"bottom":0}},"background":"#000000{:02x}"}}"##,
                s.fade
            ),
        ),
    ]
}

/// A tree's batch as it is written: its ops, and the last node's id.
struct Tree {
    ops: Vec<String>,
    last: u32,
}

impl Tree {
    /// A node of `ty` in style `style` under `parent` (0: none), its id.
    fn node(&mut self, parent: u32, ty: &str, style: u32, extra: &str) -> u32 {
        self.last += 1;
        let id = self.last;
        self.ops.push(format!("[\"create\",{id},\"{ty}\",{{\"style\":{style}{extra}}}]"));
        if parent != 0 {
            self.ops.push(format!("[\"insert\",{parent},{id},0]"));
        }
        id
    }

    fn boxed(&mut self, parent: u32, style: u32) -> u32 {
        self.node(parent, "Box", style, "")
    }

    fn text(&mut self, parent: u32, style: u32, t: &str) {
        let id = self.node(parent, "Text", style, "");
        self.ops.push(format!("[\"text\",{id},{}]", js(t)));
    }
}

/// The screen's batch (UI's ops) for `s`, its root's id with it. The same nodes whatever `s` shows.
#[must_use]
pub fn build(s: &Shown) -> (String, u32) {
    let [version, run_name, step, title, pct, left, right, hint] = s.texts.each_ref().map(String::as_str);
    // (without a title the start has nothing to say yet: the wordmark alone, the rest's places empty)
    let said = |t| if title.is_empty() { "" } else { t };
    let pct = if s.bar < 0 { "" } else { said(pct) };
    let mut t = Tree { ops: vec!["[\"reset\"]".to_owned()], last: 0 };
    let styles = fixed_styles().into_iter().chain(changing_styles(s));
    t.ops.extend(styles.map(|(id, def)| format!("[\"style\",{id},{def}]")));
    let root = t.boxed(0, ROOT);
    t.node(root, "Image", LOGO, &format!(",\"src\":{},\"fit\":\"contain\"", js(LOGO_SRC)));
    for (place, style, line) in [
        (WORDMARK_SLOT, WORDMARK, "CLAYSONG"),
        (VERSION_SLOT, VERSION, version),
        (RUN_SLOT, RUN_NAME, run_name),
        (STEP_SLOT, STEP, said(step)),
        (TITLE_SLOT, TITLE, title),
    ] {
        let p = t.boxed(root, place);
        t.text(p, style, line);
    }
    let bar = t.boxed(root, BAR);
    let well = t.boxed(bar, WELL);
    t.text(well, PCT, pct);
    let fill = t.boxed(well, FILL);
    t.text(fill, PCT_FILLED, pct);
    let under = t.boxed(root, UNDER);
    t.text(under, LEFT, said(left));
    t.text(under, RIGHT, said(right));
    let p = t.boxed(root, HINT_SLOT);
    t.text(p, HINT, said(hint));
    t.boxed(root, FADE);
    (format!("[{}]", t.ops.join(",")), root)
}

/// What moves by itself while the screen is up.
#[derive(Clone, Copy)]
struct Motion {
    /// When it came up.
    began: Instant,
    /// The last present's time.
    at: Instant,
    /// The bar as shown (negative: none).
    bar: f32,
}

/// The screen's state between presents.
#[derive(Default)]
pub struct Startup {
    shadow: Shadow,
    shown: Option<Shown>,
    motion: Option<Motion>,
    logo_sent: bool,
}

impl Startup {
    /// One present: the renderer's view `v` (`None`: no renderer, or the screen is not up) made the UI's, its
    /// messages handed to `send`.
    pub fn tick(&mut self, v: Option<&LsStartupView>, send: &mut dyn FnMut(Msg)) {
        self.tick_at(v, Instant::now(), send);
    }

    /// [`Self::tick`] at the time `now`.
    pub fn tick_at(&mut self, v: Option<&LsStartupView>, now: Instant, send: &mut dyn FnMut(Msg)) {
        let next = v.filter(|v| v.on == 1).map(|v| {
            let m = self.motion.get_or_insert(Motion { began: now, at: now, bar: -1.0 });
            m.bar = ease(m.bar, fraction(v.fraction), now.saturating_duration_since(m.at).as_secs_f32());
            m.at = now;
            let mut s = Shown::of(v);
            s.bar = steps(m.bar);
            // (the fade in, eased out, under the end's own)
            let left = (1.0 - now.saturating_duration_since(m.began).as_secs_f32() / FADE_IN).max(0.0);
            s.fade = s.fade.max(alpha(left * left));
            s
        });
        if next == self.shown {
            return;
        }
        let Some(s) = next else {
            // (the end: the tree and its image gone)
            self.shown = None;
            self.motion = None;
            self.shadow = Shadow::default();
            self.logo_sent = false;
            send(Msg::Gone(SERIAL));
            return;
        };
        let (ops, root) = build(&s);
        let Ok(batch) = serde_json::from_str::<serde_json::Value>(&ops) else { return };
        let grants = Grants::default();
        let mut changes = match self.shadow.commit(&batch, grants, &|_| Ok(())) {
            Ok(c) => c,
            Err(e) => {
                host_sys::log::warn(&format!("mods: UI: the start-up screen's tree was refused: {e}"));
                self.shown = Some(s);
                return;
            }
        };
        changes.push(Change::Mount(root, Surface::Screen));
        send(Msg::Batch { mod_serial: SERIAL, id: Arc::from(ID), name: Arc::from("Claysong"), changes });
        if !self.logo_sent {
            self.logo_sent = true;
            match content::assets::png::decode_rgba(LOGO_PNG, 1024) {
                Ok(img) => send(Msg::Image {
                    mod_serial: SERIAL,
                    src: Arc::from(LOGO_SRC),
                    id: LOGO_ID,
                    width: img.width,
                    height: img.height,
                    rgba: Arc::from(img.rgba),
                }),
                Err(e) => host_sys::log::warn(&format!("mods: UI: the start-up screen's logo: {e}")),
            }
        }
        self.shown = Some(s);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn view(title: &str, fraction: f32) -> LsStartupView {
        let mut v = LsStartupView { on: 1, fraction, ..LsStartupView::default() };
        let put = |to: &mut [u8], t: &str| to[..t.len()].copy_from_slice(t.as_bytes());
        put(&mut v.version, "v3.0.0");
        put(&mut v.title, title);
        put(&mut v.pct, "32%");
        put(&mut v.left, "12 / 38 shaders");
        v
    }

    #[test]
    fn the_screen_is_mounted_whole_and_built_again_only_on_a_change() {
        let mut st = Startup::default();
        let mut sent = Vec::new();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        st.tick_at(Some(&view("Preparing shaders", 0.32)), at(0), &mut |m| sent.push(m));
        assert_eq!(sent.len(), 2, "its tree, then its logo");
        let Msg::Batch { changes, .. } = &sent[0] else { panic!("a batch first") };
        assert!(changes.iter().any(|c| matches!(c, Change::Mount(_, Surface::Screen))));
        sent.clear();
        st.tick_at(Some(&view("Preparing shaders", 0.32)), at(1), &mut |m| sent.push(m));
        assert_eq!(sent.len(), 1, "faded in: the tree again, not the logo");
        sent.clear();
        st.tick_at(Some(&view("Preparing shaders", 0.32001)), at(2), &mut |m| sent.push(m));
        assert!(sent.is_empty(), "the bar moved by less than a step");
        st.tick_at(Some(&view("Preparing shaders", 0.5)), at(3), &mut |m| sent.push(m));
        assert_eq!(sent.len(), 1);
        sent.clear();
        st.tick_at(None, at(4), &mut |m| sent.push(m));
        assert!(matches!(sent[..], [Msg::Gone(SERIAL)]));
    }

    #[test]
    fn it_fades_in_and_the_end_fades_it_out() {
        let mut st = Startup::default();
        let t0 = Instant::now();
        let mut fade = |ms: u64, end: f32| {
            let mut v = view("Preparing shaders", 0.5);
            v.fade = end;
            st.tick_at(Some(&v), t0 + Duration::from_millis(ms), &mut |_| {});
            st.shown.as_ref().map_or(0, |s| s.fade)
        };
        assert_eq!(fade(0, 0.0), 255, "from black");
        let half = fade(175, 0.0);
        assert!(half > 0 && half < 128, "eased: {half}");
        assert_eq!(fade(400, 0.0), 0);
        assert_eq!(fade(500, 0.6), 153);
    }

    #[test]
    fn the_bar_eases_forward_and_never_past_the_renderers_fraction() {
        assert!((ease(-1.0, 0.4, 0.0) - 0.4).abs() < f32::EPSILON, "a bar that comes up is where it is");
        let mut at = 0.2;
        for _ in 0..60 {
            let next = ease(at, 0.6, 1.0 / 30.0);
            assert!(next >= at && next <= 0.6, "{at} to {next}");
            at = next;
        }
        assert!((at - 0.6).abs() < f32::EPSILON, "there within two seconds: {at}");
        assert!((ease(0.6, 0.1, 0.01) - 0.1).abs() < f32::EPSILON, "back at once");
        assert!(ease(0.6, -1.0, 0.01) < 0.0, "gone at once");
    }

    #[test]
    fn every_build_is_a_batch_ui_takes() {
        for (title, f) in [("", -1.0), ("Preparing shaders", 0.0), ("Preparing shaders", 1.0)] {
            let mut s = Shown::of(&view(title, f));
            s.fade = 128;
            s.texts[1] = "a run's \"name\"".into();
            let (ops, _) = build(&s);
            let v: serde_json::Value = serde_json::from_str(&ops).unwrap();
            let g = Grants::default();
            Shadow::default().commit(&v, g, &|_| Ok(())).unwrap();
        }
    }
}
