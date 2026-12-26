//! The engine's screens drawn on the CPU (game-ui's reference renderer) into PNGs, to look at without a game:
//! `cargo run -p longshot-game --example screens_png -- <dir>` writes startup.png, startup_nobar.png, startup_end.png,
//! menu_frame.png, menu_frame_compact.png, menu_frame_pad.png (the pad's glyphs), menu_frame_pad_de.png,
//! menu_frame_typing.png and menu_frame_starting.png at 1920x1080.

#![allow(clippy::cast_precision_loss, reason = "a window's size")]

use std::time::{Duration, Instant};

use game_ui::core::{Core, Msg};
use game_ui::input::Input;
use host_sys::settings_connection::LsStartupView;
use claysong_game::screens::menu_frame::{FrameIn, MenuFrame};
use claysong_game::screens::startup::Startup;

const W: u32 = 1920;
const H: u32 = 1080;

fn put(to: &mut [u8], t: &str) {
    to[..t.len()].copy_from_slice(t.as_bytes());
}

fn shoot(msgs: Vec<Msg>, glyphs: u32, path: &std::path::Path) {
    let mut core = Core::new();
    for m in msgs {
        core.apply(m);
    }
    // (every frame's texture changes taken, as a renderer does: an image goes up in the frame that first names it)
    let mut tex = game_ui::reference::Textures::default();
    let mut frame = None;
    for _ in 0..4 {
        if let Some(f) = core.tick(&Input { dt: 1.0 / 60.0, glyphs, ..Input::default() }, W, H) {
            tex.take(&f);
            frame = Some(f);
        }
    }
    let f = frame.expect("a frame");
    let pic = game_ui::reference::render(&f, &tex);
    std::fs::write(path, pic.png()).expect("the PNG written");
    println!("{}", path.display());
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    let mut v = LsStartupView { on: 1, fraction: 0.32, ..LsStartupView::default() };
    put(&mut v.version, "Nightly 46 \u{b7} 434712bb");
    put(&mut v.run_name, "#2434 l12: the start-up screen on UI");
    put(&mut v.step, "Step 1 of 2");
    put(&mut v.title, "Preparing shaders");
    put(&mut v.pct, "32%");
    put(&mut v.left, "12,345 / 38,809 shaders");
    put(&mut v.right, "about 40 s left");
    put(&mut v.hint, "This happens once after an update.");
    // (as the renderer shows it before the bar is known, and at its end's fade)
    let mut waiting = LsStartupView { fraction: -1.0, pct: [0; 16], left: [0; 128], right: [0; 128], ..v };
    put(&mut waiting.left, "Reading the game's shaders");
    let ending = LsStartupView { fade: 0.6, ..v };
    for (name, view) in [("startup.png", v), ("startup_nobar.png", waiting), ("startup_end.png", ending)] {
        let mut msgs = Vec::new();
        let (mut screen, t0) = (Startup::default(), Instant::now());
        // (twice, a second apart: past its fade in)
        for t in [t0, t0 + Duration::from_secs(1)] {
            screen.tick_at(Some(&view), t, &mut |m| msgs.push(m));
        }
        shoot(msgs, 0, &dir.join(name));
    }
    for (name, typing, hosted, compact, glyphs, lang) in [
        ("menu_frame.png", false, true, false, 0, "en"),
        ("menu_frame_compact.png", false, true, true, 0, "en"),
        ("menu_frame_pad.png", false, true, false, 1, "en"),
        ("menu_frame_pad_de.png", false, true, true, 1, "de"),
        ("menu_frame_typing.png", true, true, false, 0, "en"),
        ("menu_frame_starting.png", false, false, false, 0, "en"),
    ] {
        let mut msgs = Vec::new();
        let f = FrameIn {
            w: W as f32,
            h: H as f32,
            unit: H as f32 / 720.0 * 0.9,
            safe: H as f32 * 0.025,
            hosted,
            label: "Output resolution".into(),
            help: "The size of the picture the game draws, before it is scaled to the window.".into(),
            typing,
            version: "Nightly 46 \u{b7} 434712bb".into(),
            run_name: "#2434 l12".into(),
            lang: lang.into(),
            keys: true,
            compact,
            theme: 0,
            compact_key: Some("Right Shift".into()),
            pad: glyphs != 0,
            dropdown: false,
            hints: Vec::new(),
        };
        MenuFrame::default().tick(Some(f), &mut |m| msgs.push(m));
        shoot(msgs, glyphs, &dir.join(name));
    }
}
