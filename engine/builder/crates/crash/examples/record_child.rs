//! A child started as the builder starts the game, with a crash block (build_core::crash_block), waited for as the
//! builder waits for the game, and its run's record written by the builder's own code (crash::after_run): for
//! tests/test_crash_record.py, whose child is host/hos_crash_record.c in a tiny program.
//!
//! `record_child <child> <mode> <game folder> [copy]`: prints `exit: <code>` or `exit: signal`, then `shown: yes|no`,
//! then the run's record (`record: <name>` and its text) when there is one. `copy`: the record made from the game's
//! own copies of its stacks (as where Yama refuses the builder's read), not from what the builder read.

use build_core::crash_block::{Block, Seen, Source};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, child, mode, game, rest @ ..] = args.as_slice() else {
        eprintln!("usage: record_child <child> <mode> <game folder> [copy]");
        std::process::exit(2);
    };
    let block = Block::new().expect("the crash block");
    let mut cmd = std::process::Command::new(child);
    cmd.arg(mode).env("HOS_SANDBOX", "0");
    let mut pid = 0;
    let started = crash::store::now();
    let status = build_core::run_game_with(&mut cmd, &mut |p| pid = p, Some(&block), None).expect("the child started");
    let mut end = block.end();
    if rest.iter().any(|a| a == "copy")
        && let Some(s) = end.seen.as_mut()
    {
        s.memory = Seen::copies(&s.block);
        s.source = if s.memory.is_empty() { Source::None } else { Source::Copy };
    }
    match status.code() {
        Some(c) => println!("exit: {c}"),
        None => println!("exit: signal"),
    }
    let paths = crash::Paths::of_game(&PathBuf::from(game));
    let run = crash::Run { pid, started, exit: crash::Exit { code: status.code().map(|c| c as u32) }, oom: false, end };
    let shown = crash::after_run(&paths, &run);
    println!("shown: {}", if shown.is_some() { "yes" } else { "no" });
    let record = crash::store::run_record(&paths, pid, started);
    if let Some((name, text)) = record {
        println!("record: {name}");
        print!("{text}");
    }
}
