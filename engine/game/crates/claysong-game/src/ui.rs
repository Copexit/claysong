//! UI for the renderer (`game.h`'s `game_ui_present`, `game_ui_theme`, `game_ui_font`; game/DESIGN.md, "The
//! mods' UI in Rust"): the UI thread (`game_ui::thread::UiThread`) made at the first use,
//! the main thread's batches sent to it ([`Sink`], `api::services::ui::UiSink`), and each present's input handed
//! over and the newest frame given back as `gpu/vk/ui_draw.h`'s `MkwUiFrame`.
//!
//! The frame stays in the thread's handle (behind one `Mutex`, taken for a copy of the input and a pointer swap), and
//! its C view (whose arrays the view owns) beside the screens' state in [`Presents`]: both live until the next present,
//! whichever thread makes it (the renderer presents from several, one at a time).

use core::ffi::c_int;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use api::services::ui::UiSink;
use game_ui::core::Msg;
use game_ui::draw::{FrameC, FrameView};
use game_ui::events::Event;
use game_ui::input::{Input, InputC, Output, OutputC};
use game_ui::thread::UiThread;

use crate::screens::menu_frame::MenuFrame;
use crate::screens::startup::Startup;

fn thread() -> Option<&'static Mutex<UiThread>> {
    static T: OnceLock<Option<Mutex<UiThread>>> = OnceLock::new();
    T.get_or_init(|| match UiThread::spawn(host_sys::run::thread_background) {
        Ok(t) => {
            host_sys::log::info("mods: UI: its thread runs");
            Some(Mutex::new(t))
        }
        Err(e) => {
            host_sys::log::warn(&format!("mods: UI: its thread could not be made ({e}): no UI"));
            None
        }
    })
    .as_ref()
}

/// The main thread's way to UI: none while it is off.
#[must_use]
pub fn sink() -> Option<Arc<dyn UiSink>> {
    Some(Arc::new(Sink) as Arc<dyn UiSink>)
}

/// [`UiSink`] over the UI thread.
#[derive(Debug)]
pub struct Sink;

impl UiSink for Sink {
    fn send(&self, m: Msg) {
        if let Some(t) = thread() {
            t.lock().unwrap_or_else(PoisonError::into_inner).send(m);
        }
    }

    fn take_events(&self) -> (Vec<Event>, u64) {
        thread().map_or_else(|| (Vec::new(), 0), |t| t.lock().unwrap_or_else(PoisonError::into_inner).take_events())
    }
}

/// A frame's C view, kept with the presents.
struct View(FrameView);

// SAFETY: the view's raw pointers point into its own arrays and into the frame the UI thread's handle holds (a static
// behind a `Mutex`): neither belongs to the thread that made them, and both change only under [`Presents`]' lock.
unsafe impl Send for View {}

/// What the presents keep from one to the next, whichever thread makes each: the engine's screens and what the renderer
/// reads until the next present.
#[derive(Default)]
struct Presents {
    /// The frame's C view the renderer reads.
    view: Option<View>,
    /// What the UI asked, whose texts the output's C view points into.
    asked: Output,
    /// The start-up screen's state (the engine's screen, `crate::screens::startup`).
    startup: Startup,
    /// The Insert menu's frame's state.
    menu_frame: MenuFrame,
    /// Whether the last frame had the hosted page.
    hosted: bool,
    /// The player's asks for the compact menu or the full one, as last acted on (`Output::compacts`).
    compacts: u32,
}

/// The one [`Presents`], locked for a whole present.
fn presents() -> &'static Mutex<Presents> {
    static P: OnceLock<Mutex<Presents>> = OnceLock::new();
    P.get_or_init(Mutex::default)
}

/// `n` items of `p`, or none for a null or empty one.
///
/// # Safety
///
/// `p` is null or points to `n` readable `T`s that live while the slice is used.
unsafe fn slice<'a, T>(p: *const T, n: u32) -> &'a [T] {
    if p.is_null() || n == 0 {
        return &[];
    }
    // SAFETY: the caller's: `p` points to `n` items.
    unsafe { std::slice::from_raw_parts(p, n as usize) }
}

/// The renderer's input as the UI reads it.
///
/// # Safety
///
/// `c`'s pointers are null or point to their counts' bytes or keys.
unsafe fn input_of(c: &InputC) -> Input {
    // SAFETY: the caller's.
    let (keys, text, compose, host_mod) = unsafe {
        (slice(c.keys, c.nkeys), slice(c.text, c.ntext), slice(c.compose, c.ncompose), slice(c.host_mod, c.nhost_mod))
    };
    let host = (c.host_surface != 0 && !host_mod.is_empty()).then(|| {
        let mod_id = String::from_utf8_lossy(host_mod).into_owned();
        // (the Insert menu's body: the engine's fallback page in system/menu's place while it has one)
        let fallback = (c.host_surface == 1 && crate::menu_fallback::MENU_MODS.contains(&mod_id.as_str()))
            .then(|| crate::menu_fallback::ID.to_owned());
        game_ui::core::Host {
            rect: c.host_rect,
            mod_id,
            surface: c.host_surface,
            bar: (c.bar_rect[2] > c.bar_rect[0] && c.bar_rect[3] > c.bar_rect[1]).then_some(c.bar_rect),
            fallback,
            // (the menu's frame's "The menu is starting.": only in a tick that hosts no page)
            unhosted: (c.host_surface == 1).then(|| crate::screens::menu_frame::LINE_ID.to_owned()),
            // (the Insert menu's page's rects, the frame's: game_ui_present)
            action: None,
            hint_bar: 0.0,
            lift: false,
            density: 1.0,
        }
    });
    Input {
        flags: c.flags,
        pointer: c.pointer,
        buttons: c.buttons,
        pressed: c.pressed,
        released: c.released,
        nav: c.nav,
        wheel: c.wheel,
        dt: c.dt,
        now_ns: if c.version >= 9 { c.now_ns } else { 0 },
        glyphs: c.glyphs,
        keys: keys.to_vec(),
        text: String::from_utf8_lossy(text).into_owned(),
        compose: String::from_utf8_lossy(compose).into_owned(),
        compose_caret: usize::try_from(c.compose_caret).ok(),
        host,
        taken: (c.flags & game_ui::input::flag::TAKEN != 0).then_some(c.taken),
    }
}

/// One present: its input handed to the UI thread and the newest frame given back (the renderer's until its next
/// call), and what the UI asks of the renderer in `out`. Null while UI is off or before its first frame.
///
/// # Safety
///
/// `input` is null or a valid `MkwUiInput` (its arrays as its counts say), `out` null or writable. The caller makes
/// its presents one at a time, from any thread, and reads a frame and `out`'s texts only until its next call (the
/// renderer: `present_image`'s lock).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_ui_present(
    input: *const InputC,
    width: u32,
    height: u32,
    out: *mut OutputC,
) -> *const FrameC {
    let Some(t) = thread() else { return std::ptr::null() };
    // SAFETY: the caller's: null or a valid input.
    let (unit, safe, share) = unsafe { input.as_ref() }.map_or((0.0, 0.0, 1.0), |c| {
        // (the Menu size's share of Medium: version 11's; 1 from an older renderer, or none given)
        let share = if c.version >= 11 && c.menu_share > 0.0 { c.menu_share } else { 1.0 };
        (c.menu_unit, c.menu_safe, share)
    });
    // SAFETY: the caller's: null or a valid input.
    let inp = unsafe { input.as_ref() }.map_or_else(Input::default, |c| {
        // SAFETY: the caller's: its arrays as its counts say.
        unsafe { input_of(c) }
    });
    // (the start-up screen, as the renderer has it now: the engine's own tree, sent before this present's input)
    let startup = host_sys::settings_connection::startup_view();
    let mut p = presents().lock().unwrap_or_else(PoisonError::into_inner);
    let p = &mut *p;
    let mut g = t.lock().unwrap_or_else(PoisonError::into_inner);
    // (the engine's screens' messages of this present, handed over with its input at once (UiThread::present_with): the
    //  thread never applies the menu's frame's Gone with an older input that still hosts its page)
    let mut msgs = Vec::new();
    p.startup.tick(startup.as_ref(), &mut |m| msgs.push(m));
    // (where the menu's page goes: in the frame's card, its tabs and its power menu in the banner, the page's room
    //  ending at the hint bar's top; compact, when the player's is)
    let mut inp = inp;
    let settings = host_sys::settings_connection::now();
    let compact = settings.as_ref().is_some_and(|s| s.compact_menu != 0);
    if let Some(h) = inp.host.as_mut().filter(|h| h.surface == 1 && unit > 0.0) {
        #[allow(clippy::cast_precision_loss, reason = "a window's size")]
        let m = game_ui::menu_layout::Screen { w: width as f32, h: height as f32, unit, safe, compact, bar: false };
        h.rect = m.page();
        h.bar = Some(m.tabs());
        h.action = Some(m.action());
        h.hint_bar = m.hint_bar();
        // (compact: the bar pushes the page up with its card, the frame's, instead of ending it)
        h.lift = compact;
        // (the Menu size: the page's rows at its share of Medium, as the frame around them)
        h.density = m.density() * share;
    }
    // (the Insert menu's frame while the menu hosts its page: its help from the last tick's asks)
    let open = inp.host.as_ref().is_some_and(|h| h.surface == 1 && unit > 0.0);
    let pointer = p.asked.flags & game_ui::input::out::POINTER != 0;
    let (hosted, keys) = p.menu_frame.settle(open, p.hosted, pointer, p.asked.focused);
    let menu = open.then(|| {
        let owned = |x: &Option<Arc<str>>| x.as_deref().unwrap_or("").to_owned();
        let (label, help) = (owned(&p.asked.label), owned(&p.asked.help));
        let typing = p.asked.flags & game_ui::input::out::TEXT != 0;
        let text = |b: Option<&[u8]>| b.map(host_sys::settings_connection::c_text).unwrap_or_default();
        #[allow(clippy::cast_precision_loss, reason = "a window's size")]
        crate::screens::menu_frame::FrameIn {
            w: width as f32,
            h: height as f32,
            unit,
            safe,
            hosted,
            label,
            help,
            typing,
            version: text(startup.as_ref().map(|v| &v.version[..])),
            run_name: text(startup.as_ref().map(|v| &v.run_name[..])),
            lang: text(startup.as_ref().map(|v| &v.menu_lang[..])),
            keys,
            compact,
            theme: settings.as_ref().map_or(0, |s| s.menu_theme),
            // (the key bound as the Controls grid names it; a code with no name of its own as its name; none: 0)
            compact_key: settings
                .as_ref()
                .and_then(|s| u16::try_from(s.compact_menu_key).ok())
                .filter(|vk| *vk != 0)
                .and_then(|vk| key_names::shown(vk).or_else(|| key_names::name(vk))),
            pad: p.asked.flags & game_ui::input::out::PAD != 0,
            dropdown: p.asked.flags & game_ui::input::out::DROPDOWN != 0,
            hints: p
                .asked
                .hints
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|h| {
                    (h.action.name().to_owned(), h.label.to_string(), h.key_name.as_deref().unwrap_or("").to_owned())
                })
                .collect(),
        }
    });
    p.menu_frame.tick(menu, &mut |x| msgs.push(x));
    let (frame, o) = g.present_with(msgs, inp, width, height);
    let hosted = frame.is_some_and(|f| f.roots.iter().any(|r| r.kind == game_ui::draw::root::HOSTED));
    p.hosted = hosted;
    let view = frame.map(|f| View(f.view()));
    drop(g);
    // (the compact key or button: the Compact menu row flipped, once for each ask)
    if o.compacts.wrapping_sub(p.compacts) % 2 == 1 {
        crate::menu::set("compact_menu", i32::from(!compact));
    }
    p.compacts = o.compacts;
    p.asked = o;
    let c = p.asked.c();
    if !out.is_null() {
        // SAFETY: the caller's: writable. Its texts point into `asked`, kept until the next call.
        unsafe { out.write(c) };
    }
    p.view = view;
    // (the view's address: in the static, so it stays when the lock is let go, until the next present)
    p.view.as_ref().map_or(std::ptr::null(), |v| v.0.as_ptr())
}

/// The Menu theme the tokens resolve against (0 Modern dark, 1 Classic, 2 Modern blue). Any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_ui_theme(theme: c_int) {
    if let Some(t) = thread() {
        t.lock().unwrap_or_else(PoisonError::into_inner).send(Msg::Theme(theme));
    }
}

/// A font the renderer has, for the UI's fallbacks; the bytes copied. Any thread.
///
/// # Safety
///
/// `data` is null or points to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_ui_font(data: *const u8, len: usize) {
    if data.is_null() || len == 0 || len > 64 << 20 {
        return;
    }
    let Some(t) = thread() else { return };
    // SAFETY: the caller's: `len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) }.to_vec();
    t.lock().unwrap_or_else(PoisonError::into_inner).send(Msg::Font(bytes));
}

#[cfg(test)]
mod handover_tests {
    use super::*;
    use host_sys::settings_connection::{LsStartupView, fake_startup};

    /// Presents from a thread of its own until a frame comes that `done` takes; false when none does.
    fn presents_until(done: fn(&FrameC) -> bool) -> bool {
        std::thread::spawn(move || {
            (0..400).any(|_| {
                // SAFETY: no input and no output: both may be null.
                let p = unsafe { game_ui_present(std::ptr::null(), 1280, 720, std::ptr::null_mut()) };
                // SAFETY: the frame lives until the next present, and the presents here are one at a time.
                let got = unsafe { p.as_ref() }.is_some_and(done);
                if !got {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                got
            })
        })
        .join()
        .unwrap()
    }

    #[test]
    fn the_game_s_thread_takes_the_presents_over_from_the_start_up_screen_s() {
        // (the renderer presents the start-up screen from a paint thread of its own, then the game's frames from other
        // threads, one present at a time: vk_main.cpp prepare_with_screen, vk_replay.cpp present_image's lock)
        fake_startup(Some(LsStartupView { on: 1, fraction: 0.5, ..LsStartupView::default() }));
        assert!(presents_until(|f| f.nbatches > 0), "the start-up screen is drawn");
        fake_startup(None);
        assert!(
            presents_until(|f| f.nbatches == 0),
            "the next thread gets frames, and the start-up screen is gone from them"
        );
    }
}

#[cfg(test)]
mod menu_line_tests {
    use super::*;
    use crate::screens::menu_frame::FrameIn;
    use game_ui::core::Core;
    use game_ui::input::flag;
    use game_ui::shadow::{Grants, Shadow};

    /// The menu's frame's line while it hosts no page.
    const LINE: &str = "The menu is starting.";

    /// The renderer's input as the UI reads it: the Insert menu open, hosting `system/menu`'s page.
    fn menu_open() -> Input {
        const MENU: &str = "system/menu";
        // SAFETY: every field of `InputC` is a number or a pointer, and all-zero (null) is one of each.
        let mut c: InputC = unsafe { std::mem::zeroed() };
        c.flags = flag::MENU_OPEN | flag::HOSTED;
        c.host_surface = 1;
        c.host_mod = MENU.as_ptr();
        c.nhost_mod = u32::try_from(MENU.len()).unwrap();
        c.host_rect = [300.0, 80.0, 1100.0, 1000.0];
        c.menu_unit = 1.35;
        c.menu_safe = 27.0;
        // SAFETY: `host_mod` points to its bytes; the other pointers are null, their counts 0.
        unsafe { input_of(&c) }
    }

    /// The UI with the menu's frame as the first present after Insert sends it (the present before had no hosted
    /// page), and `system/menu`'s page when `page`.
    fn ui(page: bool) -> Core {
        let mut core = Core::new();
        if page {
            let b = serde_json::json!([["create", 1, "Box", null], ["mount", 1, "settings", null]]);
            let settings = Grants { settings: true, ..Grants::default() };
            let changes = Shadow::default().commit(&b, settings, &|_| Ok(())).unwrap();
            core.apply(Msg::Batch { mod_serial: 7, id: Arc::from("system/menu"), name: Arc::from("Menu"), changes });
        }
        let f = FrameIn {
            w: 1920.0,
            h: 1080.0,
            unit: 1.35,
            safe: 27.0,
            hosted: false,
            lang: "en".into(),
            ..FrameIn::default()
        };
        MenuFrame::default().tick(Some(f), &mut |m| core.apply(m));
        let _ = core.tick(&menu_open(), 1920, 1080);
        core
    }

    #[test]
    fn the_menus_starting_line_never_shows_in_a_tick_that_hosts_a_page() {
        let core = ui(true);
        assert!(core.hosted().is_some(), "system/menu's page is hosted");
        let line = core.find(LINE).expect("the frame has its line");
        assert_eq!(core.layout_of(line.0, line.1), None, "\"{LINE}\" is drawn over the page hosted in the same tick");
    }

    #[test]
    fn the_menus_starting_line_shows_while_no_page_is_hosted() {
        let core = ui(false);
        assert!(core.hosted().is_none(), "no page");
        let line = core.find(LINE).expect("the frame has its line");
        assert!(core.layout_of(line.0, line.1).is_some(), "\"{LINE}\" is drawn while the menu hosts no page");
    }
}
