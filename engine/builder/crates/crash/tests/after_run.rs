//! After a run, with no game and no window: the records the builder writes (a crash it read from the game's crash
//! block, an unclean end), the window's pages through a stand-in, Report automatically's post through a stand-in for curl, `send=1`,
//! and a record nobody showed at the next start (as tests/test_crash_dialog.py ran the C helper).

#![allow(missing_docs)]

use build_core::crash_block::{End, Head, SIZE, Seen, Source, parse_maps};
use crash::flow::{self, Choice, Desk, Page, Pages};
use crash::{Exit, Paths, Run, Verdict, names, store};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const RUN: &str = "0123456789abcdef0123456789abcdef";

fn folder(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crash-after-run").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("bug-reports/pending")).unwrap();
    std::fs::create_dir_all(d.join("logs")).unwrap();
    d
}

fn log(game: &Path, extra: &[&str]) {
    let mut lines = vec![
        "[hos host] claysong v3.1.0 (source 1234abcd)".to_string(),
        format!("[hos host] run_id: {RUN}"),
        "[hos host] report: os TestOS".into(),
        "[hos host] report: cpu TestCPU (8 threads), 16 GB".into(),
        "[hos Main] map: Forest Village".into(),
    ];
    lines.extend(extra.iter().map(|s| s.to_string()));
    std::fs::write(game.join("logs/claysong_log.txt"), lines.join("\n") + "\n").unwrap();
}

fn crash_record(game: &Path, pid: u32, started: i64) -> String {
    let name = format!("crash-{}.txt", names::utc(started + 5));
    let text = format!(
        "Claysong crash record 1\nversion: v3.1.0\nrun_id: {RUN}\nwhen: {}\nuptime_s: 5\nreason: unhandled exception\n\
         module_offset: longshot-game+0x10\npid: {pid}\nstarted: {}\nexception: 0xc0000005\nrecord_complete: yes\n",
        names::utc(started + 5),
        names::utc(started)
    );
    std::fs::write(game.join("bug-reports/pending").join(&name), text).unwrap();
    name
}

/// A crash as the builder read it while the game waited: an unhandled exception in longshot-game+0x10.
fn crashed(started: i64) -> End {
    let mut b = vec![0u8; SIZE];
    b[..8].copy_from_slice(b"LSCRASH1");
    b[16] = 2; // (claimed: whole)
    b[24] = 1; // (unhandled exception)
    b[28..32].copy_from_slice(&0xc000_0005u32.to_le_bytes());
    b[48..56].copy_from_slice(&0x1010u64.to_le_bytes());
    b[352..384].copy_from_slice(RUN.as_bytes());
    b[392..398].copy_from_slice(b"v3.1.0");
    let seen = Seen {
        maps: parse_maps("1000-2000 r-xp 00000000 08:01 1 /opt/claysong/longshot-game\n"),
        block: b.clone(),
        source: Source::Process,
        when: started + 5,
        ..Seen::default()
    };
    End { head: Head::parse(&b), seen: Some(seen) }
}

/// A run whose block was mapped and left: no clean end (`quit`: the player had asked to quit).
fn left(quit: bool) -> End {
    End {
        head: Head { mapped: true, quit, run_id: RUN.into(), version: "v3.1.0".into(), ..Head::default() },
        seen: None,
    }
}

/// A clean end.
fn clean() -> End {
    End { head: Head { mapped: true, ended: true, run_id: RUN.into(), ..Head::default() }, seen: None }
}

/// Presses the buttons named, in turn (None: closes the window); records each page's title.
struct Script {
    press: Vec<Option<&'static str>>,
    seen: Rc<RefCell<Vec<String>>>,
}

impl Pages for Script {
    fn page(&mut self, p: &Page) -> Option<usize> {
        self.seen.borrow_mut().push(format!("{}|{}", p.title, p.buttons.join(",")));
        let want = if self.press.is_empty() { None } else { self.press.remove(0) }?;
        Some(p.buttons.iter().position(|b| *b == want).unwrap_or_else(|| panic!("no {want} in {:?}", p.buttons)))
    }
}

fn desk(posted: Rc<RefCell<Vec<String>>>, status: u16) -> Desk {
    Desk {
        clipboard: Box::new(|_| names::Copied::Kept),
        open: Box::new(|_| true),
        post: Box::new(move |p, a| {
            posted.borrow_mut().push(format!("{a}\n{}", std::fs::read_to_string(p).unwrap()));
            (status, "{}".into())
        }),
    }
}

#[test]
fn a_crash_is_shown_reported_and_sent_once() {
    let game = folder("crash");
    let pid = 4242;
    let started = store::now() - 60;
    log(
        &game,
        &[
            "[hos Main] CRASH: exception 0xc0000005 (read 0x8) at /home/someone/longshot-game+0x10",
            "[hos Main] CRASH:   x0 0000000000000001",
        ],
    );
    std::fs::write(
        game.join("claysong_version.txt"),
        "source=1234abcd\ncrash_reports=https://d.example/telemetry/crash\n",
    )
    .unwrap();
    let paths = Paths::of_game(&game);
    let s = crash::after_run(
        &paths,
        &Run { pid, started, exit: Exit { code: Some(139) }, oom: false, end: crashed(started) },
    )
    .expect("a crash");
    let name = s.record_name.clone().expect("the builder's record");
    assert!(name.starts_with("crash-"));
    assert_eq!(s.verdict, Verdict::Crash);
    let text = s.record.as_deref().unwrap();
    assert!(text.contains("module_offset: longshot-game+0x10") && text.contains("stack_source: read by the builder"));
    assert!(s.send_offered());
    let (json, shown) = s.build_report().unwrap();
    assert!(
        json.contains("\"client\": \"Claysong\"")
            && json.contains("\"release\": true")
            && json.contains("at longshot-game+0x10")
    );
    assert!(!json.contains("x0 0000") && !json.contains("someone"), "no memory rows, no home: {json}");
    assert!(shown.contains("Map: Forest Village"));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let posted = Rc::new(RefCell::new(Vec::new()));
    let mut ui = Script {
        press: vec![Some("Report automatically"), Some("Send"), Some("Done"), Some("Close")],
        seen: seen.clone(),
    };
    assert_eq!(flow::show(&s, &mut ui, &mut desk(posted.clone(), 201)), Choice::Sent);
    assert_eq!(posted.borrow().len(), 1);
    assert!(posted.borrow()[0].starts_with("https://d.example/telemetry/crash\n{"));
    assert!(store::sent_already(&paths, &name), "its answer kept");
    assert!(
        seen.borrow()[3].starts_with("Claysong closed unexpectedly|Report manually"),
        "not offered again: {:?}",
        seen.borrow()
    );
    crash::mark_shown(&s);
    assert!(crash::at_start(&paths).is_none(), "shown: not again at the next start");
}

#[test]
fn send_1_sends_with_no_window() {
    let game = folder("send1");
    let started = store::now() - 60;
    log(&game, &["[hos Main] CRASH: exception 0xc0000005 (read 0x8) at longshot-game+0x10"]);
    std::fs::write(game.join("claysong_version.txt"), "crash_reports=https://d.example/c\n").unwrap();
    std::fs::write(game.join("claysong_crash.ini"), "send=1\n").unwrap();
    let paths = Paths::of_game(&game);
    let s =
        crash::after_run(&paths, &Run { pid: 7, started, exit: Exit::default(), oom: false, end: crashed(started) })
            .unwrap();
    let name = s.record_name.clone().unwrap();
    let posted = Rc::new(RefCell::new(Vec::new()));
    let mut ui = Script { press: vec![], seen: Rc::new(RefCell::new(Vec::new())) };
    assert_eq!(flow::show(&s, &mut ui, &mut desk(posted.clone(), 201)), Choice::Sent);
    assert!(ui.seen.borrow().is_empty(), "no window");
    assert!(game.join("bug-reports/sent").join(name.replace(".txt", ".json")).is_file(), "a copy of what went");
    assert!(
        std::fs::read_to_string(game.join("logs/claysong_log.txt"))
            .unwrap()
            .contains("sent on its own (claysong_crash.ini): Sent.")
    );
    // (a report that can't be sent shows the window after all)
    let game = folder("send1-fails");
    log(&game, &["[hos Main] CRASH: exception 0xc0000005 (read 0x8) at longshot-game+0x10"]);
    std::fs::write(game.join("claysong_version.txt"), "crash_reports=https://d.example/c\n").unwrap();
    std::fs::write(game.join("claysong_crash.ini"), "send=1\n").unwrap();
    let s = crash::after_run(
        &Paths::of_game(&game),
        &Run { pid: 7, started, exit: Exit::default(), oom: false, end: crashed(started) },
    )
    .unwrap();
    let mut ui = Script { press: vec![None], seen: Rc::new(RefCell::new(Vec::new())) };
    flow::show(&s, &mut ui, &mut desk(Rc::new(RefCell::new(Vec::new())), 0));
    assert_eq!(ui.seen.borrow().len(), 1, "the window");
}

#[test]
fn a_run_with_no_clean_end_is_an_unclean_end_and_a_quit_is_none() {
    let game = folder("marker");
    let started = store::now() - 60;
    log(&game, &[]);
    let paths = Paths::of_game(&game);
    let s = crash::after_run(&paths, &Run { pid: 99, started, exit: Exit { code: None }, oom: true, end: left(false) })
        .expect("an unclean end");
    assert_eq!((s.verdict, s.cause), (Verdict::Unclean, crash::Cause::Memory));
    let text = s.record.as_deref().unwrap();
    assert!(
        text.starts_with("Claysong unclean record 1\n")
            && text.contains("oom_kill: yes")
            && text.contains(&format!("run_id: {RUN}"))
    );
    // (killed before the game set its block up: still an unclean end, said so)
    let s = crash::after_run(
        &paths,
        &Run { pid: 100, started, exit: Exit { code: None }, oom: false, end: End::default() },
    )
    .expect("an unclean end");
    assert!(s.record.as_deref().unwrap().contains("crash_handler: not observed (the game ended before it was set up)"));
    assert!(!s.is_crash_record() && !s.send_offered(), "an unclean end has no crash to send");

    let game = folder("quit");
    log(&game, &[]);
    let paths = Paths::of_game(&game);
    assert!(
        crash::after_run(&paths, &Run { pid: 98, started, exit: Exit { code: Some(1) }, oom: false, end: left(true) })
            .is_none(),
        "a quit is no crash"
    );
    let ledger = std::fs::read_to_string(paths.ledger()).unwrap();
    assert!(ledger.starts_with("unclean-"), "said nothing: listed as shown");
}

#[test]
fn a_normal_exit_says_nothing() {
    let game = folder("quiet");
    let started = store::now() - 60;
    let paths = Paths::of_game(&game);
    assert!(
        crash::after_run(&paths, &Run { pid: 11, started, exit: Exit { code: Some(0) }, oom: false, end: left(false) })
            .is_none()
    );
    assert!(
        crash::after_run(&paths, &Run { pid: 12, started, exit: Exit { code: Some(1) }, oom: false, end: clean() })
            .is_none(),
        "a clean end with a code is no crash"
    );
    assert!(store::run_record(&paths, 12, started).is_none(), "and no record of it");
    // (a start that failed and ended cleanly: no record, its log says why)
    std::fs::write(
        game.join("logs/claysong_log.txt"),
        format!("[hos host] claysong v3.1.0\n[hos host] run_id: {RUN}\ncannot open /g/image.bin\n"),
    )
    .unwrap();
    let s = crash::after_run(&paths, &Run { pid: 13, started, exit: Exit { code: Some(1) }, oom: false, end: clean() })
        .unwrap();
    assert_eq!((s.verdict, s.cause), (Verdict::Start, crash::Cause::Files));
}

#[test]
fn a_crash_nobody_showed_is_shown_at_the_next_start() {
    let game = folder("at-start");
    let paths = Paths::of_game(&game);
    log(&game, &["[hos Main] CRASH: exception 0xc0000005 (read 0x8) at longshot-game+0x10"]);
    let old = crash_record(&game, 5, store::now() - 7200);
    assert!(crash::at_start(&paths).is_none(), "the first start with a ledger: what was pending is not news");
    assert!(store::ledger_add(&paths, None, false));
    let _ = std::fs::remove_file(paths.pending().join(&old));
    let name = crash_record(&game, 6, store::now() - 60);
    let s = crash::at_start(&paths).expect("shown at the next start");
    assert_eq!(s.record_name.as_deref(), Some(name.as_str()));
    assert!(s.text().contains(&name));
    crash::mark_shown(&s);
    assert!(crash::at_start(&paths).is_none());
}

#[test]
fn report_manually_saves_and_says_so() {
    let game = folder("manual");
    let started = store::now() - 60;
    log(&game, &["[hos Main] CRASH: exception 0xc0000005 (read 0x8) at longshot-game+0x10"]);
    // (the game folder's settings file, as the builder chooses it without a profile: build_core::settings_folder)
    std::fs::create_dir_all(game.join("settings")).unwrap();
    std::fs::write(
        game.join("settings/settings.toml"),
        "# a comment\n[\"system/graphics\"]\nultrawide = 1\n\n[lines]\nkey_a = 30\nmicrophone_device = \"My Mic\"\n",
    )
    .unwrap();
    std::fs::write(game.join("claysong_defaults.ini"), "ultrawide=0\n").unwrap();
    let paths = Paths::of_game(&game);
    let s =
        crash::after_run(&paths, &Run { pid: 8, started, exit: Exit::default(), oom: false, end: crashed(started) })
            .unwrap();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut ui = Script { press: vec![Some("Report manually"), Some("Done")], seen: seen.clone() };
    assert_eq!(flow::show(&s, &mut ui, &mut desk(Rc::new(RefCell::new(Vec::new())), 0)), Choice::Reported);
    let saved: Vec<String> = store::names(&paths.pending()).into_iter().filter(|n| n.starts_with("report-")).collect();
    assert_eq!(saved.len(), 1);
    let text = std::fs::read_to_string(paths.pending().join(&saved[0])).unwrap();
    assert!(
        text.contains("Version: v3.1.0")
            && text.contains("ultrawide=1")
            && !text.contains("key_a")
            && !text.contains("My Mic")
    );
    assert!(seen.borrow()[1].starts_with("Claysong: report ready|Open the report,Done"));
    let diag = Rc::new(RefCell::new(Vec::new()));
    let mut ui = Script { press: vec![Some("Save diagnostics"), Some("Done"), None], seen: diag };
    flow::show(&s, &mut ui, &mut desk(Rc::new(RefCell::new(Vec::new())), 0));
    assert!(store::names(&paths.reports).iter().any(|n| n.starts_with("diagnostics-") && n.ends_with(".zip")));
}

#[test]
fn the_builders_record_names_its_dump_and_old_records_go() {
    let game = folder("by-builder");
    let started = store::now() - 60;
    log(&game, &[]);
    let local = game.join("bug-reports/local-only");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("97.dmp"), "MDMP").unwrap();
    std::fs::write(local.join("97.outcome.txt"), "written locally\n").unwrap();
    let pending = game.join("bug-reports/pending");
    for k in 0..20 {
        std::fs::write(pending.join(format!("unclean-2000010{}T0000{k:02}Z.txt", k % 9 + 1)), "old\n").unwrap();
    }
    let paths = Paths::of_game(&game);
    let s = crash::after_run(
        &paths,
        &Run { pid: 97, started, exit: Exit { code: None }, oom: false, end: crashed(started) },
    )
    .unwrap();
    let name = s.record_name.unwrap();
    let stem = name.strip_suffix(".txt").unwrap();
    assert!(local.join(format!("{stem}.dmp")).exists() && local.join(format!("{stem}.outcome.txt")).exists());
    assert!(!local.join("97.dmp").exists());
    let kept: Vec<String> = store::names(&pending).into_iter().filter(|n| names::record_name(n).is_some()).collect();
    assert_eq!(kept.len(), store::PENDING_KEEP, "the newest 15 kept");
    assert!(kept.contains(&name));
}
