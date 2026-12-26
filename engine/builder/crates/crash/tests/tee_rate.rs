//! What the builder's tee spends on the game's log (build_core::game_log's relay, each line through crash::redact, the
//! rule `longshot-builder play` gives it): 100,000 lines of a mod logging every frame, a path under the home in one
//! of ten, relayed into a log file. Printed for the record; held under a generous bound so a slow PC does not fail it.

#![allow(missing_docs)]

use build_core::game_log::{Capped, HALF, HEAD, NAME, relay};
use crash::redact::Who;

#[test]
fn the_tee_keeps_up_with_100k_lines_of_the_real_rule() {
    let d = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("crash-tee-rate");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let who = Who { home: "/home/ann".into(), user: "ann".into(), folder: "ann.pc".into(), ..Who::default() };
    let line = b"[mod example] frame 123456: actor 42 at (12.5, 7.25, -3.0), state walking, speed 1.23 - tick ok\n";
    let home = b"[mod example] loaded /home/ann/.local/share/claysong/mods/example/data.json at 12:00:00\n";
    let mut all = Vec::new();
    for k in 0..100_000 {
        all.extend_from_slice(if k % 10 == 0 { home } else { line });
    }
    let log = std::fs::File::create(d.join(NAME)).unwrap();
    let t = std::time::Instant::now();
    relay(&all[..], Some(Capped::new(log, &d, HEAD, HALF)), None::<std::io::Sink>, &|l: &[u8]| who.redact_bytes(l));
    let took = t.elapsed();
    eprintln!("tee: 100k lines ({} MB) through crash::redact into the log in {took:?}", all.len() >> 20);
    let out = std::fs::read_to_string(d.join(NAME)).unwrap();
    assert_eq!(out.matches("~/.local").count(), 10_000);
    assert!(!out.contains("/home/ann"));
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
    let _ = std::fs::remove_dir_all(&d);
}
