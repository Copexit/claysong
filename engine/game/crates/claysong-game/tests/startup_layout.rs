//! The start-up screen's parts stand still: laid out as a renderer's present lays it out, with and without the bar
//! and each of its lines, short texts and long ones, and at its end's fade, everything that shows is where it was.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test")]

use std::collections::BTreeMap;

use game_ui::core::{Core, Msg};
use game_ui::input::Input;
use game_ui::ops::{Change, Kind};
use host_sys::settings_connection::LsStartupView;
use claysong_game::screens::startup::{SERIAL, Startup};

/// Version, run name, step, title, percentage, left, right, hint.
type Texts = [&'static str; 8];

const FULL: Texts = [
    "Nightly 46",
    "a run's name",
    "Step 1 of 2",
    "Preparing shaders",
    "32%",
    "12,345 / 38,809 shaders",
    "about 40 s left",
    "This happens once after an update.",
];

fn view(t: Texts, fraction: f32, fade: f32) -> LsStartupView {
    let mut v = LsStartupView { on: 1, fraction, fade, ..LsStartupView::default() };
    let put = |to: &mut [u8], t: &str| to[..t.len()].copy_from_slice(t.as_bytes());
    put(&mut v.version, t[0]);
    put(&mut v.run_name, t[1]);
    put(&mut v.step, t[2]);
    put(&mut v.title, t[3]);
    put(&mut v.pct, t[4]);
    put(&mut v.left, t[5]);
    put(&mut v.right, t[6]);
    put(&mut v.hint, t[7]);
    v
}

/// Where each part that shows is: x, y and width (a wrapped line is higher), by the part's name.
fn places(t: Texts, fraction: f32, fade: f32) -> BTreeMap<&'static str, [f32; 3]> {
    let mut msgs = Vec::new();
    Startup::default().tick(Some(&view(t, fraction, fade)), &mut |m| msgs.push(m));
    let (mut logo, mut texts) = (None, Vec::new());
    for m in &msgs {
        let Msg::Batch { changes, .. } = m else { continue };
        for c in changes {
            match c {
                Change::Create(id, Kind::Image, _) => logo = Some(*id),
                Change::Text(id, text) => texts.push((*id, text.to_string())),
                _ => {}
            }
        }
    }
    let mut core = Core::new();
    for m in msgs {
        core.apply(m);
    }
    core.tick(&Input { dt: 1.0 / 60.0, ..Input::default() }, 1920, 1080).expect("a frame");
    let at = |id: u32| {
        let r = core.layout_of(SERIAL, id).expect("laid out");
        [r[0], r[1], r[2]]
    };
    let mut out = BTreeMap::from([("logo", at(logo.expect("the logo")))]);
    let names = ["version", "run name", "step", "title", "percentage", "left", "right", "hint"];
    let shown = names.into_iter().zip(t).chain([("wordmark", "CLAYSONG")]);
    for (name, want) in shown {
        if let Some((id, _)) = texts.iter().find(|(_, t)| !want.is_empty() && t == want) {
            out.insert(name, at(*id));
        }
    }
    out
}

#[test]
fn nothing_moves_whatever_the_screen_shows() {
    let full = places(FULL, 0.32, 0.0);
    assert_eq!(full.len(), 10, "every part found: {full:?}");
    let without = |i: usize| {
        let mut t = FULL;
        t[i] = "";
        t
    };
    let long: Texts = [
        FULL[0],
        "#2434: WWWWWWWWWW WWWWWWWWWW WWWWWWWWWW WWWWWWWWWW WWWWWWWWWW WWWWWWWWWW WWWWWWWWWW",
        "Schritt 1 von 2",
        "Die Grafikprogramme des Spiels werden für diese Grafikkarte vorbereitet",
        "100%",
        "Reading the game's shaders",
        "Getting the game ready",
        "This happens once after an update. Closing the window keeps what is done. The next start goes on from there, \
         and takes less time than this one did.",
    ];
    // (the wordmark alone; then no bar yet, a line alone under it)
    let alone: Texts = [FULL[0], FULL[1], "", "", "", "", "", ""];
    let waiting: Texts = [FULL[0], FULL[1], FULL[2], "Closing", "", "Keeping what is prepared", "", ""];
    let cases = [
        ("the wordmark alone", alone, -1.0, 0.0),
        ("no bar", waiting, -1.0, 0.0),
        ("a bar and no step", without(2), 0.5, 0.0),
        ("no run name", without(1), 0.5, 0.0),
        ("nothing on the right", without(6), 0.5, 0.0),
        ("no hint", without(7), 0.5, 0.0),
        ("long texts", long, 1.0, 0.0),
        ("the end's fade", FULL, 0.32, 0.6),
    ];
    let mut moved = Vec::new();
    for (case, t, fraction, fade) in cases {
        for (name, at) in places(t, fraction, fade) {
            let was = full[name];
            // (a line alone under no bar stands in the middle, its box the same)
            if at != was {
                moved.push(format!("{case}: {name} at {at:?}, was {was:?}"));
            }
        }
    }
    assert!(moved.is_empty(), "parts moved:\n{}", moved.join("\n"));
}
