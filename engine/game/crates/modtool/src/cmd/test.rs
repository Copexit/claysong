//! `mod test [folder] [--filter TEXT] [--echo]`: the mod's tests, headless in the game's own script engine over the
//! API's own services, with the game under them faked (`crate::testing_game`). A test file is `test/**/*.test.ts` (or
//! `.js`, `.mts`, `.mjs`, `.tsx`; `tests/` too) or a `*.test.ts` beside the sources in `src/`, compiled as the game
//! compiles it; its default export maps each test's name to `async (game, assert) => ...` (or `{ run, fake, game,
//! timeout, skip }`), and each test gets a game of its own, its mod not started until it asks.
//!
//! `--output json`'s result: `{"mod", "tests": [{"name", "file", "ok", "status", "ms", "frames", "error"}],
//! "passed", "failed", "skipped"}` (`error`: null when it passed; why it was skipped when it was).
//!
//! `--game` and `--live` run the same tests in the real game instead ([`super::game_test`]).

use std::ffi::OsString;
use std::path::Path;

use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;
use crate::testing_game::{self, Status};

/// Runs `mod test`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse(
        "test",
        args,
        &["--echo", "--game", "--live", "--window"],
        &["--filter", "--save", "--timeout", "--socket"],
    )?;
    let dir = a.at_most("test", 1)?.first().map_or(".", String::as_str);
    let filter = a.value("--filter").filter(|f| !f.is_empty());
    let dir = Path::new(dir);
    match (a.has("--game"), a.has("--live")) {
        (true, true) => return Err(Error::Usage("mod test: --game or --live, not both".into())),
        (true, false) if filter.is_some() => {
            return Err(Error::Usage("mod test --game: no --filter (the game's test mode runs every test)".into()));
        }
        (true, false) => return super::game_test::run_game(dir, &a, cx, out),
        (false, true) => return super::game_test::run_live(dir, filter, &a, cx, out),
        (false, false) => {}
    }
    let mut lines = Vec::new();
    let run = testing_game::run(dir, filter, a.has("--echo"), &mut |l: &str| lines.push(l.to_owned()));
    for l in lines {
        out.line(l);
    }
    let run = run?;
    let (passed, failed, skipped) = run.counts();
    out.line(format!(
        "{passed} passed, {failed} failed{}",
        if skipped > 0 { format!(", {skipped} skipped") } else { String::new() }
    ));
    let tests: Vec<_> = run
        .tests
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "file": t.file,
                "ok": !t.status.failed(),
                "status": match t.status {
                    Status::Passed => "passed",
                    Status::Failed => "failed",
                    Status::Error => "error",
                    Status::Skipped => "skipped",
                },
                "ms": t.ms,
                "frames": t.frames,
                "error": (t.status != Status::Passed).then(|| t.message.clone()),
            })
        })
        .collect();
    out.result(json!({ "mod": run.id, "tests": tests, "passed": passed, "failed": failed, "skipped": skipped }));
    if failed > 0 {
        return Err(Error::Failed(format!("{failed} of {} tests failed", run.tests.len())));
    }
    if passed + skipped == 0 {
        return Err(Error::Failed(match filter {
            Some(f) => format!("no test's name holds {f:?}"),
            None => "no test ran".into(),
        }));
    }
    Ok(())
}
