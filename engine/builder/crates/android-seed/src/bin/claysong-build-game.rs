//! The phone's game build from a shell (and on the PC with the NDK's clang standing in for the phone's):
//! `claysong-build-game (<game.nup> | --exefs <dir>) <work> <out> <toolchain> [--jobs N] [--progress <file>]
//! [--tree <dir>] [--optimize]` (--optimize: for this machine's core, with `<toolchain>/pgo/`). Prints the `@@` lines,
//! then the result's JSON; exits 0 when the library is made, 2 when cancelled (`<work>/cancel`), 1 otherwise.

use std::path::PathBuf;

fn main() {
    let mut pos = Vec::new();
    let (mut exefs, mut jobs, mut progress, mut tree, mut optimize) = (None, 4, String::new(), None, false);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--exefs" => exefs = it.next().map(PathBuf::from),
            "--jobs" => jobs = it.next().and_then(|j| j.parse().ok()).unwrap_or(jobs),
            "--progress" => progress = it.next().unwrap_or_default(),
            "--tree" => tree = it.next().map(PathBuf::from),
            "--optimize" => optimize = true,
            _ => pos.push(a),
        }
    }
    let nup = if exefs.is_none() && !pos.is_empty() { Some(PathBuf::from(pos.remove(0))) } else { None };
    if pos.len() != 3 {
        eprintln!(
            "usage: claysong-build-game (<game.nup> | --exefs <dir>) <work> <out> <toolchain> [--jobs N] [--progress \
             <file>] [--tree <dir>] [--optimize]"
        );
        std::process::exit(2);
    }
    let toolchain = PathBuf::from(&pos[2]);
    let a = claysong_builder::game::Ask {
        nup,
        exefs,
        work: (&pos[0]).into(),
        out: (&pos[1]).into(),
        jobs,
        tree: tree.unwrap_or_else(|| toolchain.join("tree")),
        toolchain,
        optimize,
    };
    let (rc, json) = claysong_builder::game::run(&a, &progress);
    println!("{json}");
    std::process::exit(match rc {
        0 => 0,
        claysong_builder::game::RC_CANCEL => 2,
        _ => 1,
    });
}
