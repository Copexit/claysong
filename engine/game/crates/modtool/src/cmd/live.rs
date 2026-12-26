//! The commands that talk to the running game over its control bridge ([`crate::bridge`],
//! docs/dev/reference/control-bridge.md): the one command line of the bridge. [`COMMANDS`] is their one list (`mod
//! help`'s, and the docs are held to it); `scripts/longshot_ctl.py` hands these to the builder as they are.
//!
//! Each takes `--socket ADDR` (default `HOS_CONTROL`, else the address `mod run` gives the game). A mod's id is the
//! one given, else the `mod.toml` of `--mod DIR`, else of the folder here. `--output json`'s result is the bridge's
//! reply (`status`: its reply with `mods`, the `mods` reply, beside its own fields; `slots`: the slots); a refusal's
//! code is the error's code. `watch` prints each event as it comes (with `--output json`, one JSON line each).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::args::Args;
use crate::bridge::{self, Bridge};
use crate::cx::{BuilderCx, OutputMode};
use crate::error::{Error, Result};
use crate::moddir::ModDir;
use crate::out::Out;

/// A request's own wait past the bridge's timeout: the reply's way back.
const SLACK: u64 = 5;
/// A request with nothing to wait for.
const SHORT: Duration = Duration::from_secs(10);
/// A staged shot's bytes, at most (an 8K PNG is far under it).
const SHOT_MAX: u64 = 256 << 20;

/// The running game's commands, the one list: each one's name, its arguments and what it does (`mod help`;
/// docs/modding/tools.md and docs/dev/reference/control-bridge.md are checked against it).
pub(crate) const COMMANDS: [(&str, &str, &str); 21] = [
    ("status", "", "the game (state, fps, map, version) and its mods (state, faults), and a question that waits"),
    ("log", "[id] [--lines N] [--follow]", "a mod's last lines, then with --follow the new ones"),
    ("reload", "[id]", "a folder mod loaded again (the game does it itself on a change)"),
    ("restart", "[id] [--timeout S]", "a folder mod started again from its entry"),
    ("relaunch", "[--timeout S]", "the game started again by its builder; back once it answers again"),
    (
        "eval",
        "<code> | -f FILE [--id ID] [--timeout S]",
        "code run in the mod's own runtime (mod run --eval); its value printed",
    ),
    ("shot", "[PATH] [--after FRAME] [--timeout S]", "a PNG of the next present (PATH, else shots/ beside the socket)"),
    (
        "press",
        "<BUTTONS> [--frames N] [--at N] [--exclusive | --no-exclusive] [--no-wait] [--timeout S]",
        "buttons held",
    ),
    ("stick", "<L|R> <X> <Y> [the same options]", "a stick held at x, y (-1 to 1)"),
    (
        "sequence",
        "<SCRIPT|FILE> [--units frames|hos] [the same options]",
        "steps: <at>:<buttons>[/<frames>],... or JSON",
    ),
    ("release", "[--all]", "this client's queued inputs let go (--all: everyone's)"),
    (
        "wait",
        "<EVENT> [--frames N] [--frame N] [--state S] [--map NAME] [--timeout S]",
        "until in_play, present, frame, state, \
      loading_start, loading_end, change or map (--timeout, 60 s)",
    ),
    (
        "teleport",
        "[INDEX|MAP] [--arrive S] [--no-wait] [--timeout S]",
        "the debug teleport; with none, the destinations",
    ),
    ("age", "[child|adult] [--arrive S] [--no-wait] [--timeout S]", "the Debug tab's Switch age (none: the other age)"),
    ("option", "get [NAME] | option set NAME VALUE", "the Insert menu's settings"),
    ("saves", "", "the save folder the game uses, newest slot first"),
    ("slots", "[--thumbs DIR]", "the save slots (* the newest: Continue's); --thumbs: their pictures"),
    ("watch", "[--events LIST] [--every N] [--log TEXT] [--flags LIST] [--changes] [--count N]", "events as they come"),
    (
        "mem",
        "read ADDR SIZE [--format hex|base64|u8|u16|u32|u64|f32] | mem write ADDR HEX",
        "guest memory (HOS_CONTROL_MEM=ro or rw)",
    ),
    ("quit", "", "the game closes"),
    ("raw", "<JSON> [--timeout S]", "one request of the bridge's protocol, its reply printed"),
];

/// `mod help`'s lines for these.
#[must_use]
pub(crate) fn usage() -> String {
    COMMANDS.iter().map(|(name, args, what)| format!("    {name} {args}\n        {what}\n")).collect()
}

/// Which command, by its name in [`COMMANDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cmd(&'static str);

/// The command a name is, if it is one of these.
#[must_use]
pub(crate) fn named(name: &str) -> Option<Cmd> {
    COMMANDS.iter().find(|(n, ..)| *n == name).map(|(n, ..)| Cmd(n))
}

/// A whole number option, at least `lo`, else `default`.
fn number(a: &Args, cmd: &str, option: &str, default: u64, lo: u64) -> Result<u64> {
    match a.value(option) {
        None => Ok(default),
        Some(v) => v
            .parse::<u64>()
            .ok()
            .filter(|n| *n >= lo)
            .ok_or_else(|| Error::Usage(format!("mod {cmd}: {option}: a whole number, at least {lo}"))),
    }
}

/// A time in seconds (fractions too), more than 0 (or 0 with `zero`), else `default`.
fn secs(a: &Args, cmd: &str, option: &str, default: f64, zero: bool) -> Result<f64> {
    a.value(option).map_or(Ok(default), |v| {
        v.parse::<f64>()
            .ok()
            .filter(|t| t.is_finite() && (*t > 0.0 || (zero && *t == 0.0)) && *t < 1e9)
            .ok_or_else(|| Error::Usage(format!("mod {cmd}: {option}: seconds, a number over 0")))
    })
}

/// A wait of `t` seconds and the reply's way back.
fn back(t: f64) -> Duration {
    Duration::from_secs_f64(t + SLACK as f64)
}

/// An optional whole number option.
fn maybe(a: &Args, cmd: &str, option: &str) -> Result<Option<u64>> {
    a.value(option).map(|_| number(a, cmd, option, 0, 0)).transpose()
}

/// The mod's id: `given`, else the `mod.toml` of `--mod DIR` (else of the folder here).
fn mod_id(given: Option<&str>, a: &Args) -> Result<String> {
    if let Some(id) = given {
        return Ok(id.to_owned());
    }
    let dir = Path::new(a.value("--mod").unwrap_or("."));
    let m = ModDir::open(dir).map_err(|_| {
        Error::Usage(format!(
            "no mod's id: give one (owner/name), or run this in a mod's folder (no mod.toml in {})",
            dir.display()
        ))
    })?;
    Ok(m.manifest()?.id.clone())
}

fn connect(a: &Args, cx: &BuilderCx<'_>) -> Result<Bridge> {
    Bridge::connect(&bridge::address(a.value("--socket"), cx))
}

/// Text from the game for a terminal: its control characters shown as `?`.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// A string field, plain, `-` when there is none.
fn field(v: &Value) -> String {
    v.as_str().map_or_else(|| "-".to_owned(), plain)
}

/// One request with nothing but `--socket`: its reply as the result, `say` its line.
fn simple(name: &str, args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out, say: fn(&Value) -> String) -> Result<()> {
    let a = Args::parse(name, args, &[], &["--socket"])?;
    a.at_most(name, 0)?;
    let r = connect(&a, cx)?.request(name, json!({}), SHORT)?;
    out.line(say(&r));
    out.result(r);
    Ok(())
}

/// Runs one of the commands.
pub(crate) fn run(cmd: Cmd, args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    match cmd.0 {
        "status" => status(args, cx, out),
        "log" => log(args, cx, out),
        "reload" => {
            let a = Args::parse("reload", args, &[], &["--socket", "--mod"])?;
            let id = mod_id(a.at_most("reload", 1)?.first().map(String::as_str), &a)?;
            let r = connect(&a, cx)?.request("mod_reload", json!({ "mod": id }), SHORT)?;
            out.line(format!("{id}: reload asked for (the game makes it at its next frame; mod log shows it)"));
            out.result(r);
            Ok(())
        }
        "restart" => restart(args, cx, out),
        "relaunch" => relaunch(args, cx, out),
        "eval" => eval(args, cx, out),
        "shot" => shot(args, cx, out),
        "press" | "stick" | "sequence" => input(cmd.0, args, cx, out),
        "release" => {
            let a = Args::parse("release", args, &["--all"], &["--socket"])?;
            a.at_most("release", 0)?;
            let req = if a.has("--all") { json!({ "all": true }) } else { json!({}) };
            let r = connect(&a, cx)?.request("release", req, SHORT)?;
            out.line(format!("released {}{}", r["released"], if a.has("--all") { " (every client's)" } else { "" }));
            out.result(r);
            Ok(())
        }
        "wait" => wait(args, cx, out),
        "teleport" | "age" => travel(cmd.0, args, cx, out),
        "option" => option(args, cx, out),
        "saves" => simple("saves", args, cx, out, saves_text),
        "slots" => slots(args, cx, out),
        "watch" => watch(args, cx, out),
        "mem" => mem(args, cx, out),
        "quit" => {
            let a = Args::parse("quit", args, &[], &["--socket"])?;
            a.at_most("quit", 0)?;
            let r = match connect(&a, cx)?.request("quit", json!({}), SHORT) {
                // (the game may close before its reply is read)
                Err(Error::Op(e)) if e.code == "closed" => json!({ "ok": true, "quitting": true }),
                r => r?,
            };
            out.line("the game closes");
            out.result(r);
            Ok(())
        }
        _ => raw(args, cx, out),
    }
}

fn status(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("status", args, &[], &["--socket"])?;
    a.at_most("status", 0)?;
    let mut b = connect(&a, cx)?;
    let mut s = b.request("status", json!({}), SHORT)?;
    let win = &s["window"];
    let g = &s["game"];
    let age = if g.is_object() {
        let flags: Vec<&str> = [("event", &g["event"]), ("loading", &g["loading"])]
            .iter()
            .filter(|(_, on)| **on == true)
            .map(|(n, _)| *n)
            .collect();
        format!(
            " ({}{})",
            g["age"].as_str().map_or_else(|| "?".to_owned(), plain),
            flags.iter().map(|f| format!(", {f}")).collect::<String>()
        )
    } else {
        String::new()
    };
    out.line(format!(
        "frame {}  fps {:.1}  state {}  draws {}  window {}  map {}{age}  {}",
        s["frame"],
        s["fps"].as_f64().unwrap_or(0.0),
        field(&s["state"]),
        s["draws"].as_f64().map_or_else(|| "-".to_owned(), |d| format!("{d:.0}")),
        if win.is_object() { format!("{}x{}", win["width"], win["height"]) } else { "-".to_owned() },
        field(&s["map"]),
        field(&s["version"]),
    ));
    if s["game"].is_object() {
        out.line(format!("game   {}", s["game"]));
    }
    let mods = match b.request("mods", json!({}), SHORT) {
        Ok(m) => m,
        Err(e) => {
            out.line(format!("mods: not listed ({e})"));
            Value::Null
        }
    };
    if mods["dev"] == true {
        out.line("dev mode: on");
    }
    for x in mods["mods"].as_array().into_iter().flatten() {
        let mut line = format!("  {:<32} {}", field(&x["id"]), field(&x["state"]));
        if let Some(f) = x["faults"].as_u64().filter(|f| *f > 0) {
            line.push_str(&format!(", {f} faults"));
        }
        if let Some(why) = x["why"].as_str().filter(|w| !w.is_empty()) {
            line.push_str(&format!(": {}", plain(why)));
        }
        if let Some(last) = x["lastFault"].as_str().filter(|w| !w.is_empty()) {
            line.push_str(&format!("\n    last fault: {}", plain(last)));
        }
        out.line(line);
    }
    if let Some(p) = mods["prompt"].as_object() {
        out.line(format!(
            "waiting: the player's answer to {}'s question ({}), in the game",
            p.get("mod").map_or_else(|| "?".to_owned(), field),
            p.get("kind").map_or_else(|| "?".to_owned(), field)
        ));
    }
    s["mods"] = mods;
    out.result(s);
    Ok(())
}

/// A mod's log line as printed.
fn log_line(l: &Value) -> String {
    format!("{:<5} {}", l["level"].as_str().unwrap_or(""), plain(l["text"].as_str().unwrap_or("")))
}

/// The lines of `now` not in `before`: past the longest end of `before` that `now` starts with (the game keeps the
/// last lines alone, with no numbers).
fn new_lines<'a>(before: &[Value], now: &'a [Value]) -> &'a [Value] {
    let most = before.len().min(now.len());
    let kept = (0..=most).rev().find(|&k| before[before.len() - k..] == now[..k]).unwrap_or(0);
    &now[kept..]
}

fn log(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("log", args, &["--follow"], &["--socket", "--mod", "--lines", "--every"])?;
    let id = mod_id(a.at_most("log", 1)?.first().map(String::as_str), &a)?;
    let lines = number(&a, "log", "--lines", 50, 0)?;
    let every = Duration::from_millis(number(&a, "log", "--every", 500, 10)?);
    let mut b = connect(&a, cx)?;
    let r = b.request("mod_logs", json!({ "mod": id, "lines": lines }), SHORT)?;
    let mut seen: Vec<Value> = r["lines"].as_array().cloned().unwrap_or_default();
    for l in &seen {
        out.line(log_line(l));
    }
    if !a.has("--follow") {
        out.result(r);
        return Ok(());
    }
    // (the game sends no mod log events: its last lines are asked for again, and what is new printed)
    loop {
        std::thread::sleep(every);
        let r = match b.request("mod_logs", json!({ "mod": id, "lines": 200 }), SHORT) {
            Ok(r) => r,
            Err(Error::Op(e)) if e.code == "closed" => {
                out.line("(the game closed)");
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let now = r["lines"].as_array().cloned().unwrap_or_default();
        for l in new_lines(&seen, &now) {
            out.line(log_line(l));
        }
        seen = now;
    }
}

fn restart(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("restart", args, &[], &["--socket", "--mod", "--timeout"])?;
    let timeout = secs(&a, "restart", "--timeout", 30.0, false)?;
    let id = mod_id(a.at_most("restart", 1)?.first().map(String::as_str), &a)?;
    let mut b = connect(&a, cx)?;
    let r = b.job("mod_restart", json!({ "mod": id }), Duration::from_secs_f64(timeout), Duration::from_millis(100))?;
    out.line(if r["state"] == "waiting" || r["prompt"].is_string() {
        format!("{id}: started again; it waits for the player's answer to its permissions, in the game")
    } else {
        format!("{id}: started again from its entry: it runs")
    });
    out.result(r);
    Ok(())
}

/// The game started again (the bridge's `relaunch`: its builder starts it, and listens at the same address), then
/// its status once the game started again answers: one whose uptime is no longer than the wait (its bridge began
/// after the ask), not the old one answering before it lets go. A connection dropped mid-request is tried again.
fn relaunch(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("relaunch", args, &[], &["--socket", "--timeout"])?;
    a.at_most("relaunch", 0)?;
    let timeout = Duration::from_secs_f64(secs(&a, "relaunch", "--timeout", 120.0, false)?);
    let address = bridge::address(a.value("--socket"), cx);
    Bridge::connect(&address)?.request("relaunch", json!({}), SHORT)?;
    let t0 = Instant::now();
    loop {
        let st = Bridge::connect(&address).and_then(|mut b| b.request("status", json!({ "timeout": 5 }), SHORT));
        let waited = t0.elapsed().as_secs_f64();
        if let Ok(mut st) = st
            && st["uptime"].as_f64().is_some_and(|u| u <= waited + 0.05)
        {
            out.line(format!("relaunched: answering again after {waited:.1} s (uptime {:.1} s)", st["uptime"]));
            st["after_s"] = json!((waited * 10.0).round() / 10.0);
            out.result(st);
            return Ok(());
        }
        if t0.elapsed() > timeout {
            return Err(bridge::failure(
                "timeout",
                format!("the game did not answer again in {} s", timeout.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn eval(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("eval", args, &[], &["--socket", "--mod", "--id", "-f", "--timeout"])?;
    let timeout = secs(&a, "eval", "--timeout", 30.0, false)?;
    let code = match a.value("-f") {
        Some(_) if !a.plain.is_empty() => return Err(Error::Usage("mod eval: the code or -f FILE, not both".into())),
        Some(f) => std::fs::read_to_string(f).map_err(|e| Error::io(f, e))?,
        None => a.plain.join(" "),
    };
    if code.trim().is_empty() {
        return Err(Error::Usage("mod eval: the code (export default 1 + 1), or -f FILE".into()));
    }
    let id = mod_id(a.value("--id"), &a)?;
    let mut b = connect(&a, cx)?;
    let r = b.job(
        "mod_eval",
        json!({ "mod": id, "code": code }),
        Duration::from_secs_f64(timeout),
        Duration::from_millis(50),
    )?;
    for l in r["lines"].as_array().into_iter().flatten() {
        out.line(format!("log {}", log_line(l)));
    }
    if let Some(n) = r["linesCut"].as_u64().filter(|n| *n > 0) {
        out.line(format!("log ({n} more lines not kept)"));
    }
    let failed = r["error"].is_object();
    if failed {
        out.line(format!("error: {}", r["error"]["message"].as_str().unwrap_or("?")));
        if let Some(stack) = r["error"]["stack"].as_str().filter(|s| !s.is_empty()) {
            out.line(stack.lines().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n"));
        }
    } else {
        out.line(serde_json::to_string_pretty(&r["value"]).unwrap_or_default());
    }
    let message = r["error"]["message"].as_str().unwrap_or_default().to_owned();
    out.result(r);
    if failed { Err(Error::Failed(format!("the eval threw: {message}"))) } else { Ok(()) }
}

/// A name of this client's for a staged shot: `shot-<32 hex>.png`.
fn stage_name() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tag = mods_stamp::hex(&mods_stamp::sha256(format!("{}-{now}", std::process::id()).as_bytes()));
    format!("shot-{}.png", &tag[..32])
}

/// Whether the game's answer `path` is the shot staged under `name` in a user folder's `temp/`: a whole path, no `.`
/// or `..` in it, its file `name`, its folder `temp`. The client takes (and removes) nothing else the game names.
fn staged_at(path: &str, name: &str) -> bool {
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    Path::new(path).is_absolute()
        && !path.contains('\0')
        && !parts.iter().any(|p| *p == "." || *p == "..")
        && parts.len() >= 3
        && parts[parts.len() - 1] == name
        && parts[parts.len() - 2] == "temp"
}

/// The staged shot moved to `to`: read through no symlink (the game can write its folder, so it could put one there:
/// `O_NOFOLLOW`, and the open file's own metadata), a plain file of at most [`SHOT_MAX`] bytes, written whole at `to`
/// (a new `.part`, then a rename); the staged file removed either way. scripts/claysong_bridge.py `take_shot` is the
/// same for the Python tools: a change here goes there too.
fn take_shot(staged: &Path, to: &Path) -> Result<()> {
    use std::io::{Read, Write};
    let taken = (|| {
        let mut open = std::fs::OpenOptions::new();
        open.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NOFOLLOW);
        // (Windows: the symlink itself opened, FILE_FLAG_OPEN_REPARSE_POINT: its metadata then says it is no plain file)
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut open, 0x0020_0000);
        let f = open.open(staged).map_err(|e| Error::io(staged, e))?;
        let meta = f.metadata().map_err(|e| Error::io(staged, e))?;
        let refused =
            || Error::Failed(format!("{}: not a plain picture file of at most 256 MiB: not taken", staged.display()));
        if !meta.is_file() || meta.len() > SHOT_MAX {
            return Err(refused());
        }
        let mut bytes = Vec::new();
        f.take(SHOT_MAX + 1).read_to_end(&mut bytes).map_err(|e| Error::io(staged, e))?;
        if bytes.len() as u64 > SHOT_MAX {
            return Err(refused());
        }
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        let part = PathBuf::from(format!("{}.part", to.display()));
        let _ = std::fs::remove_file(&part); // (one a cut write left; a symlink there is taken away, never followed)
        let mut out =
            std::fs::OpenOptions::new().write(true).create_new(true).open(&part).map_err(|e| Error::io(&part, e))?;
        out.write_all(&bytes).map_err(|e| Error::io(&part, e))?;
        drop(out);
        std::fs::rename(&part, to).map_err(|e| Error::io(to, e))
    })();
    let _ = std::fs::remove_file(staged);
    taken
}

/// A shot: the game writes it under a name of this client's in its user folder's `temp/` (a confined game writes
/// nothing where the socket is, nor a path the client names) and the client moves it to `PATH`, else to `shots/` beside
/// the socket; on Windows (a pipe, no folder) a shot with no `PATH` goes where the game puts it.
fn shot(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("shot", args, &[], &["--socket", "--timeout", "--after"])?;
    let timeout = secs(&a, "shot", "--timeout", 30.0, false)?;
    let want = a.at_most("shot", 1)?.first().map(|p| std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p)));
    let address = bridge::address(a.value("--socket"), cx);
    let mut b = Bridge::connect(&address)?;
    let mut req = json!({ "timeout": timeout });
    if let Some(after) = maybe(&a, "shot", "--after")? {
        req["after"] = json!(after);
    }
    let stage = (!cfg!(windows) || want.is_some()).then(stage_name);
    match (&stage, &want) {
        (Some(s), _) => req["stage"] = json!(s),
        (None, Some(w)) => req["path"] = json!(w.display().to_string()),
        (None, None) => {}
    }
    let mut r = b.request("shot", req, back(timeout))?;
    if let Some(s) = &stage {
        let staged = r["path"].as_str().unwrap_or_default().to_owned();
        if !staged_at(&staged, s) {
            return Err(bridge::failure(
                "shot_refused",
                format!("the game named {staged:?}, not its temp/ {s}: not taken"),
            ));
        }
        let to = want.clone().unwrap_or_else(|| {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            address
                .parent()
                .unwrap_or(Path::new("."))
                .join("shots")
                .join(format!("shot_f{:06}_{ms}.png", r["present"].as_u64().unwrap_or(0)))
        });
        take_shot(Path::new(&staged), &to)?;
        r["game_path"] = json!(staged);
        r["path"] = json!(to.display().to_string());
    }
    out.line(format!(
        "{}{}, present {}",
        r["path"].as_str().unwrap_or("?"),
        r["width"].as_u64().map(|w| format!(" ({w}x{})", r["height"])).unwrap_or_default(),
        r["present"]
    ));
    out.result(r);
    Ok(())
}

fn input(name: &str, args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse(
        name,
        args,
        &["--exclusive", "--no-exclusive", "--no-wait"],
        &["--socket", "--frames", "--at", "--units", "--timeout"],
    )?;
    let frames = number(&a, name, "--frames", 8, 1)?;
    let (mut req, longest) = match name {
        "press" => match a.plain.as_slice() {
            [buttons] => (json!({ "buttons": buttons, "frames": frames }), frames),
            _ => {
                return Err(Error::Usage(
                    "mod press <BUTTONS>: \"A\" or \"A+B\" (A B X Y L R ZL ZR PLUS MINUS LS RS UP DOWN LEFT RIGHT, \
                     LUP LDOWN LLEFT LRIGHT, RUP ...)"
                        .into(),
                ));
            }
        },
        "stick" => {
            let usage = || Error::Usage("mod stick <L|R> <X> <Y>: x and y from -1 to 1 (stick L 0 1: forward)".into());
            let [which, x, y] = a.plain.as_slice() else { return Err(usage()) };
            let which = which.to_ascii_uppercase();
            let (Ok(x), Ok(y)) = (x.parse::<f64>(), y.parse::<f64>()) else { return Err(usage()) };
            if !(which == "L" || which == "R") || !(-1.0..=1.0).contains(&x) || !(-1.0..=1.0).contains(&y) {
                return Err(usage());
            }
            (json!({ "stick": which, "x": x, "y": y, "frames": frames }), frames)
        }
        _ => {
            let [given] = a.plain.as_slice() else {
                return Err(Error::Usage(
                    "mod sequence <SCRIPT|FILE>: HOS_INPUT_SCRIPT's text (0:A/8,60:A/8), or a file of it or of JSON steps"
                        .into(),
                ));
            };
            let text = if Path::new(given).is_file() {
                std::fs::read_to_string(given).map_err(|e| Error::io(given, e))?
            } else {
                given.clone()
            };
            sequence(&text)?
        }
    };
    if let Some(at) = maybe(&a, name, "--at")? {
        req["at"] = json!(at);
    }
    if let Some(u) = a.value("--units") {
        req["units"] = json!(u);
    }
    match (a.has("--exclusive"), a.has("--no-exclusive")) {
        (true, true) => return Err(Error::Usage(format!("mod {name}: --exclusive or --no-exclusive, not both"))),
        (true, false) => req["exclusive"] = json!(true),
        (false, true) => req["exclusive"] = json!(false),
        (false, false) => {}
    }
    if a.has("--no-wait") {
        req["wait"] = json!(false);
    }
    let timeout = a.value("--timeout").map(|_| secs(&a, name, "--timeout", 0.0, false)).transpose()?;
    if let Some(t) = timeout {
        req["timeout"] = json!(t);
    }
    // (the bridge's own default: 30 s plus the frames at 10 fps)
    #[allow(clippy::cast_precision_loss)]
    let wait = back(timeout.unwrap_or(30.0 + longest as f64 / 10.0));
    let r = connect(&a, cx)?.request(name, req, wait)?;
    out.line(if r.get("queued").is_some() {
        format!("queued {} input(s) at frame {}", r["queued"], r["frame"])
    } else {
        format!("frames {} to {} (now {})", r["start"], r["end"], r["frame"])
    });
    out.result(r);
    Ok(())
}

/// A sequence's request: JSON steps (a list, or `{"steps": [...]}`), else `HOS_INPUT_SCRIPT`'s text; and its frames,
/// at least 600.
fn sequence(text: &str) -> Result<(Value, u64)> {
    let steps = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(s)) => s,
        Ok(Value::Object(mut o)) => match o.remove("steps") {
            Some(Value::Array(s)) => s,
            _ => return Err(Error::Usage("mod sequence: JSON is a list of steps, or {\"steps\": [...]}".into())),
        },
        Ok(_) => return Err(Error::Usage("mod sequence: JSON is a list of steps, or {\"steps\": [...]}".into())),
        Err(_) => return Ok((json!({ "script": text.trim() }), 600)),
    };
    let longest = steps
        .iter()
        .map(|s| s["at"].as_u64().unwrap_or(0).saturating_add(s["frames"].as_u64().unwrap_or(8)))
        .fold(600, u64::max);
    Ok((json!({ "steps": steps }), longest))
}

/// The bridge's `wait` events.
const EVENTS: [&str; 8] = ["in_play", "present", "frame", "state", "loading_start", "loading_end", "change", "map"];

fn wait(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("wait", args, &[], &["--socket", "--timeout", "--frames", "--frame", "--state", "--map"])?;
    let timeout = secs(&a, "wait", "--timeout", 60.0, true)?;
    let [event] = a.plain.as_slice() else {
        return Err(Error::Usage(format!("mod wait <EVENT>: one of {}", EVENTS.join(", "))));
    };
    if !EVENTS.contains(&event.as_str()) {
        return Err(Error::Usage(format!("mod wait: {event}: not one of {}", EVENTS.join(", "))));
    }
    let mut req = json!({ "event": event, "timeout": timeout });
    for (opt, key) in [("--frames", "frames"), ("--frame", "frame")] {
        if let Some(n) = maybe(&a, "wait", opt)? {
            req[key] = json!(n);
        }
    }
    for (opt, key) in [("--state", "state"), ("--map", "map")] {
        if let Some(v) = a.value(opt) {
            req[key] = json!(v);
        }
    }
    let r = connect(&a, cx)?.request("wait", req, back(timeout))?;
    out.line(format!(
        "{} after {} frames (frame {}){}",
        field(&r["state"]),
        r["waited"],
        r["frame"],
        r["map"].as_str().map(|m| format!("  map {}", plain(m))).unwrap_or_default()
    ));
    out.result(r);
    Ok(())
}

/// `teleport` and `age`: sent, then with `--arrive` waited for (the map, the reload's end).
fn travel(name: &str, args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse(name, args, &["--no-wait"], &["--socket", "--timeout", "--arrive"])?;
    let timeout = secs(&a, name, "--timeout", 10.0, false)?;
    let arrive = a.value("--arrive").map(|_| secs(&a, name, "--arrive", 0.0, false)).transpose()?;
    let to = a.at_most(name, 1)?.first().cloned();
    if name == "age" && to.as_deref().is_some_and(|t| t != "child" && t != "adult") {
        return Err(Error::Usage("mod age [child|adult]".into()));
    }
    if name == "teleport" && to.is_none() && (arrive.is_some() || a.has("--no-wait")) {
        return Err(Error::Usage("mod teleport: --arrive and --no-wait go with a destination".into()));
    }
    let mut req = json!({});
    if let Some(t) = &to {
        req["to"] = t.parse::<u64>().map_or_else(|_| json!(t), |n| json!(n));
    }
    if to.is_some() || name == "age" {
        req["timeout"] = json!(timeout);
    }
    if a.has("--no-wait") {
        req["wait"] = json!(false);
    }
    let mut b = connect(&a, cx)?;
    let mut r = b.request(name, req, back(timeout))?;
    if let Some(ds) = r["destinations"].as_array() {
        for d in ds {
            out.line(format!(
                "{:>3}  {:<28} {}",
                d["index"].as_u64().map_or_else(|| "?".into(), |i| i.to_string()),
                field(&d["child"]),
                field(&d["adult"])
            ));
        }
    } else if name == "age" && r["sent"] == false {
        out.line(format!("Hero is the {} already", field(&r["age"])));
    } else if r["sent"] != true {
        out.line(format!("{name} asked for: wait {} to see it", if name == "age" { "loading_end" } else { "map" }));
    } else if let Some(secs) = arrive {
        // (a teleport: until the game is in its map; an age switch: until the reload's load has ended, since in a
        // dungeon the map has the same name for both ages)
        let req = if name == "age" {
            json!({ "event": "loading_end", "timeout": secs })
        } else {
            json!({ "event": "map", "map": r["map"], "timeout": secs })
        };
        let w = b.request("wait", req, back(secs))?;
        out.line(format!("{name}: in {} after {} frames (frame {})", field(&w["map"]), w["waited"], w["frame"]));
        r["arrived"] = w;
    } else {
        out.line(format!(
            "{name} sent: {}{}",
            field(&r["map"]),
            if r["accepted"] == false { " (but the game's event manager did not take it)" } else { "" }
        ));
    }
    out.result(r);
    Ok(())
}

fn option(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("option", args, &[], &["--socket"])?;
    let plain_args: Vec<&str> = a.plain.iter().map(String::as_str).collect();
    let mut b = connect(&a, cx)?;
    match plain_args.as_slice() {
        ["get", rest @ ..] if rest.len() <= 1 => {
            let req = rest.first().map_or_else(|| json!({}), |n| json!({ "name": n }));
            let r = b.request("option_get", req, SHORT)?;
            let rows = if r["option"].is_object() {
                vec![r["option"].clone()]
            } else {
                r["options"].as_array().cloned().unwrap_or_default()
            };
            for o in &rows {
                out.line(format!(
                    "{:<28} {:>4}  {}{}",
                    field(&o["key"]),
                    o["value"],
                    field(&o["text"]),
                    if o["restart"] == true { "  (restart)" } else { "" }
                ));
            }
            out.result(r);
        }
        ["set", name, value] => {
            let v = match value.to_ascii_lowercase().as_str() {
                "on" | "true" => 1,
                "off" | "false" => 0,
                v => v.parse::<i64>().map_err(|_| Error::Usage("mod option set: VALUE: a number, on or off".into()))?,
            };
            let r = b.request("option_set", json!({ "name": name, "value": v }), SHORT)?;
            out.line(format!(
                "{} {} -> {} ({})",
                field(&r["option"]["key"]),
                r["was"],
                r["option"]["value"],
                field(&r["option"]["text"])
            ));
            out.result(r);
        }
        _ => return Err(Error::Usage("mod option get [NAME] | set NAME VALUE".into())),
    }
    Ok(())
}

/// A time of the game's (seconds since 1970) as `YYYY-MM-DD HH:MM:SS`, this PC's local time (Windows: UTC), `-`
/// with none.
fn when(t: &Value) -> String {
    let Some(t) = t.as_f64().filter(|t| *t > 0.0 && *t < 1e12) else { return "-".to_owned() };
    #[allow(clippy::cast_possible_truncation)]
    let t = t as i64;
    #[cfg(unix)]
    {
        // SAFETY: localtime_r writes the tm it is given, which lives across the call.
        #[allow(unsafe_code)]
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            let at: libc::time_t = t;
            (!libc::localtime_r(&raw const at, &raw mut tm).is_null()).then_some(tm)
        };
        if let Some(tm) = tm {
            return format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            );
        }
    }
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // (days to a date: Howard Hinnant's civil_from_days)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn saves_text(r: &Value) -> String {
    let yes = |v: &Value| if v == true { "yes" } else { "no" };
    let mut lines =
        vec![format!("{}  (account.sav {}, option.sav {})", field(&r["path"]), yes(&r["account"]), yes(&r["option"]))];
    for sl in r["slots"].as_array().into_iter().flatten() {
        lines.push(format!(
            "slot_{}  {}{}",
            field(&sl["slot"]),
            when(&sl["mtime"]),
            if sl["newest"] == true { "  (newest)" } else { "" }
        ));
        let mut files = sl["files"].as_array().cloned().unwrap_or_default();
        files.sort_by(|x, y| x["name"].as_str().cmp(&y["name"].as_str()));
        for f in files {
            lines.push(format!("    {:<14} {:>9}  {}", field(&f["name"]), f["size"], when(&f["mtime"])));
        }
    }
    lines.join("\n")
}

fn slots(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("slots", args, &[], &["--socket", "--thumbs"])?;
    a.at_most("slots", 0)?;
    let r = connect(&a, cx)?.request("saves", json!({}), SHORT)?;
    let slots = r["slots"].as_array().cloned().unwrap_or_default();
    if let Some(dir) = a.value("--thumbs") {
        thumbs(&r, &slots, Path::new(dir))?;
    }
    out.line("   slot  last written          progress   caption  scene");
    for sl in &slots {
        let size = |n: &str| {
            sl["files"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| f["name"] == n)
                .map_or("-".to_owned(), |f| f["size"].to_string())
        };
        out.line(format!(
            "{}  {:<4}  {:<19} {:>9} {:>9}  {}",
            if sl["newest"] == true { "*" } else { " " },
            field(&sl["slot"]),
            when(&sl["mtime"]),
            size("progress.sav"),
            size("caption.sav"),
            sl["caption"]["scene"].as_str().map(plain).unwrap_or_default()
        ));
    }
    out.line("(* the newest: the one Continue loads)");
    out.result(Value::Array(slots));
    Ok(())
}

/// Each slot's file-select picture (the JPEG its `caption.sav` holds, read from this PC's save folder) into `dir`.
/// What the game says is checked first, as this client may run outside a sandbox the game is in: a slot's name only
/// digits, the picture a bounded slice of that slot's `caption.sav`, nothing written outside `dir`.
fn thumbs(r: &Value, slots: &[Value], dir: &Path) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    for sl in slots {
        let th = &sl["caption"]["thumbnail"];
        if !th.is_object() {
            continue;
        }
        let slot = sl["slot"].as_str().unwrap_or_default();
        let (Some(off), Some(size)) = (th["offset"].as_u64(), th["size"].as_u64()) else {
            return Err(Error::Failed(format!("slots --thumbs: not a save listing: {sl}")));
        };
        if !(1..=3).contains(&slot.len())
            || !slot.bytes().all(|c| c.is_ascii_digit())
            || off >= 1 << 24
            || size == 0
            || size > 4 << 20
        {
            return Err(Error::Failed(format!("slots --thumbs: not a save listing: {sl}")));
        }
        let file = Path::new(r["path"].as_str().unwrap_or_default()).join(format!("slot_{slot}")).join("caption.sav");
        let mut f = std::fs::File::open(&file).map_err(|e| Error::io(&file, e))?;
        f.seek(SeekFrom::Start(off)).map_err(|e| Error::io(&file, e))?;
        let mut data = Vec::new();
        f.take(size).read_to_end(&mut data).map_err(|e| Error::io(&file, e))?;
        if data.starts_with(&[0xff, 0xd8]) {
            let to = dir.join(format!("slot_{slot}.jpg"));
            std::fs::write(&to, data).map_err(|e| Error::io(&to, e))?;
        }
    }
    Ok(())
}

fn watch(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse(
        "watch",
        args,
        &["--changes"],
        &["--socket", "--events", "--every", "--log", "--flags", "--count"],
    )?;
    a.at_most("watch", 0)?;
    // (--log alone: the log lines only; with --events, those and the log lines)
    let mut events: Vec<String> = a
        .value("--events")
        .unwrap_or(if a.value("--log").is_some() { "" } else { "present,state" })
        .split(',')
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect();
    if a.value("--log").is_some() && !events.iter().any(|e| e == "log") {
        events.push("log".into());
    }
    let mut req = json!({ "events": events });
    if let Some(n) = maybe(&a, "watch", "--every")? {
        req["every"] = json!(n);
    }
    if let Some(l) = a.value("--log") {
        req["log"] = json!(l);
    }
    if let Some(f) = a.value("--flags") {
        req["flags"] = json!(f.split(',').collect::<Vec<_>>());
    }
    if a.has("--changes") {
        req["changes"] = json!(true);
    }
    let count = maybe(&a, "watch", "--count")?;
    let mut b = connect(&a, cx)?;
    b.request("subscribe", req, SHORT)?;
    let mut n = 0;
    while count.is_none_or(|c| n < c) {
        let e = match b.event(Duration::from_secs(3600)) {
            Ok(Some(e)) => e,
            Ok(None) => continue,
            Err(Error::Op(e)) if e.code == "closed" => break,
            Err(e) => return Err(e),
        };
        n += 1;
        // (as they come: in JSON mode one line each, the command's document then holds no result)
        if out.mode() == OutputMode::Json {
            out.stream(&e);
            continue;
        }
        out.line(match e["event"].as_str().unwrap_or("") {
            "log" => format!("log    {}", field(&e["line"])),
            "state" => format!("state  frame {}: {} -> {}", e["frame"], field(&e["from"]), field(&e["state"])),
            "present" => {
                format!("frame  {}  fps {:.1}  {}", e["frame"], e["fps"].as_f64().unwrap_or(0.0), field(&e["state"]))
            }
            "map" => format!("map    frame {}: {} -> {}", e["frame"], field(&e["from"]), field(&e["map"])),
            "game" => format!("game   {}", e["game"]),
            _ => e.to_string(),
        });
    }
    Ok(())
}

/// A number given as decimal or `0x` hex.
fn addr(text: &str) -> Result<u64> {
    let n = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse::<u64>(),
    };
    n.map_err(|_| Error::Usage(format!("mod mem: {text}: a number, or 0x...")))
}

/// Bytes as `fmt` shows them: hex, base64, or little-endian u8, u16, u32, u64, f32.
fn format_bytes(data: &[u8], fmt: &str) -> String {
    let words = |n: usize, f: &dyn Fn(&[u8]) -> String| data.chunks_exact(n).map(f).collect::<Vec<_>>().join(" ");
    match fmt {
        "u8" => words(1, &|c| c[0].to_string()),
        "u16" => words(2, &|c| u16::from_le_bytes([c[0], c[1]]).to_string()),
        "u32" => words(4, &|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]).to_string()),
        "u64" => words(8, &|c| u64::from_le_bytes(c.try_into().unwrap_or([0; 8])).to_string()),
        "f32" => words(4, &|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]).to_string()),
        _ => data.iter().map(|b| format!("{b:02x}")).collect(),
    }
}

fn mem(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("mem", args, &[], &["--socket", "--format"])?;
    let usage =
        || Error::Usage("mod mem read ADDR SIZE [--format hex|base64|u8|u16|u32|u64|f32] | write ADDR HEX".into());
    let plain_args: Vec<&str> = a.plain.iter().map(String::as_str).collect();
    let (req, cmd) = match plain_args.as_slice() {
        ["read", at, size] => {
            let fmt = a.value("--format").unwrap_or("hex");
            if !["hex", "base64", "u8", "u16", "u32", "u64", "f32"].contains(&fmt) {
                return Err(usage());
            }
            let wire = if fmt == "base64" { "base64" } else { "hex" };
            (json!({ "addr": addr(at)?, "size": addr(size)?, "format": wire }), "mem_read")
        }
        ["write", at, hex] => {
            let hex = hex.to_ascii_lowercase().replace("0x", "");
            if hex.is_empty() || hex.len() % 2 != 0 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(Error::Usage("mod mem write: HEX: an even number of hex digits".into()));
            }
            (json!({ "addr": addr(at)?, "hex": hex }), "mem_write")
        }
        _ => return Err(usage()),
    };
    let r = connect(&a, cx)?.request(cmd, req, SHORT)?;
    if cmd == "mem_write" {
        out.line(format!("wrote {} bytes at {}", r["wrote"], r["addr"]));
    } else {
        let text = r["data"].as_str().unwrap_or_default();
        let fmt = a.value("--format").unwrap_or("hex");
        out.line(if fmt == "base64" || fmt == "hex" {
            text.to_owned()
        } else {
            let bytes: Vec<u8> =
                (0..text.len() / 2).filter_map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()).collect();
            format_bytes(&bytes, fmt)
        });
    }
    out.result(r);
    Ok(())
}

fn raw(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("raw", args, &[], &["--socket", "--timeout"])?;
    let [text] = a.plain.as_slice() else {
        return Err(Error::Usage("mod raw: one request, as JSON ('{\"cmd\": \"status\"}')".into()));
    };
    let req: Value = serde_json::from_str(text).map_err(|e| Error::Usage(format!("mod raw: not JSON: {e}")))?;
    let Some(mut req) = req.as_object().cloned().filter(|o| o.get("cmd").is_some_and(Value::is_string)) else {
        return Err(Error::Usage("mod raw: an object with \"cmd\"".into()));
    };
    let cmd = req.remove("cmd").and_then(|c| c.as_str().map(str::to_owned)).unwrap_or_default();
    req.remove("id");
    let own = req.get("timeout").and_then(Value::as_f64).map_or(60.0, |t| t + SLACK as f64);
    let timeout = secs(&a, "raw", "--timeout", own, false)?;
    let r = connect(&a, cx)?.request(&cmd, Value::Object(req), Duration::from_secs_f64(timeout))?;
    out.line(serde_json::to_string_pretty(&r).unwrap_or_default());
    out.result(r);
    Ok(())
}

#[cfg(test)]
mod docs_tests {
    use super::COMMANDS;

    /// Every command of the one list is in the modders' list (docs/modding/tools.md) and the bridge's page's
    /// (docs/dev/reference/control-bridge.md), each as `Longshot.exe mod <name>`, and neither names one it lacks.
    #[test]
    fn the_docs_list_the_commands_as_the_builder_has_them() {
        let docs = [
            ("tools.md", include_str!("../../../../../docs/modding/tools.md")),
            ("control-bridge.md", include_str!("../../../../../docs/dev/reference/control-bridge.md")),
        ];
        let names: Vec<&str> = COMMANDS.iter().map(|(n, ..)| *n).collect();
        for (doc, text) in docs {
            for n in &names {
                assert!(text.contains(&format!("Longshot.exe mod {n}")), "{doc} lacks Longshot.exe mod {n}");
            }
            // (the running game's block: a line `Longshot.exe mod <name>` of a name not in the list is a stale one)
            let block = text.split("<!-- the running game's commands -->").nth(1).expect("the block's marker");
            let block = block.split("```text\n").nth(1).and_then(|b| b.split("```").next()).expect("its code block");
            let want: Vec<String> = COMMANDS
                .iter()
                .map(|(n, args, _)| format!("Longshot.exe mod {n} {args}").trim_end().to_owned())
                .collect();
            assert_eq!(block.lines().collect::<Vec<_>>(), want, "{doc}: its block is the list's, arguments too");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use serde_json::{Value, json};

    use super::{new_lines, staged_at};
    use crate::bridge::fake::{FakeBridge, ok, refused};
    use crate::cx::OutputMode;
    use crate::testing::{FakeBuilder, Scratch};

    /// A fake game: status, mods, logs, jobs, inputs, shots (staged in `dir`'s temp/), teleports, waits, saves,
    /// options, memory, a subscription's events, quit.
    fn game(dir: &std::path::Path) -> FakeBridge {
        // (a whole path with no `..`: the client takes nothing else)
        let temp = std::fs::canonicalize(dir).expect("the scratch").join("temp");
        // (statuses since a relaunch: the first connection dropped (the old game closing), the second the old game's
        // answer (its long uptime), then the game started again's)
        let since = std::sync::atomic::AtomicI32::new(-1);
        FakeBridge::serve(
            dir,
            Box::new(move |req| {
                use std::sync::atomic::Ordering::SeqCst;
                let r = match req["cmd"].as_str().unwrap_or("") {
                    "status" => {
                        let n = since.load(SeqCst);
                        if n >= 0 {
                            since.store(n + 1, SeqCst);
                        }
                        if n == 0 {
                            return None;
                        }
                        ok(
                            req,
                            json!({"state": "play", "fps": 60.0, "version": "v9", "map": "ForestFolk", "frame": 7,
                                   "window": {"width": 1280, "height": 720}, "uptime": if n == 1 { 99.0 } else { 0.0 },
                                   "game": {"age": "child", "event": true, "loading": false, "name": "a\u{1b}b"}}),
                        )
                    }
                    "relaunch" => {
                        since.store(0, SeqCst);
                        ok(req, json!({}))
                    }
                    "mods" => ok(
                        req,
                        json!({"dev": true, "prompt": null, "mods": [
                            {"id": "me/hud", "state": "running", "faults": 2, "why": "", "lastFault": "boom"}]}),
                    ),
                    "mod_logs" if req["mod"] == "me/hud" => {
                        ok(req, json!({"mod": "me/hud", "lines": [{"level": "info", "text": "hello"}]}))
                    }
                    "mod_logs" => refused(req, "refused", "no mod x/y in this game"),
                    "mod_reload" => ok(req, json!({})),
                    "mod_eval" | "mod_restart" => ok(req, json!({"ticket": 3})),
                    "mod_job" => ok(
                        req,
                        json!({"state": "done", "mod": "me/hud", "value": {"a": 1},
                               "lines": [{"level": "info", "text": "in eval"}], "linesCut": 0, "error": null}),
                    ),
                    "press" | "stick" | "sequence" => ok(req, json!({"start": 10, "end": 18, "frame": 20})),
                    "release" => ok(req, json!({"released": 2})),
                    "shot" => {
                        let p = temp.join(req["stage"].as_str().unwrap_or("x"));
                        std::fs::create_dir_all(&temp).expect("temp");
                        std::fs::write(&p, b"\x89PNG").expect("shot");
                        ok(req, json!({"path": p.display().to_string(), "width": 1280, "height": 720, "present": 5}))
                    }
                    "teleport" if req.get("to").is_none() => {
                        ok(req, json!({"destinations": [{"index": 0, "child": "A", "adult": null}]}))
                    }
                    "teleport" if req["to"] == "refuse" => refused(req, "refused", "not in play"),
                    "teleport" => ok(req, json!({"sent": true, "map": "B", "teleport": 3})),
                    "age" => ok(req, json!({"sent": true, "age": "child", "map": "B"})),
                    "wait" => ok(req, json!({"state": "play", "waited": 3, "map": "B"})),
                    "option_get" => ok(req, json!({"options": [{"key": "fps_counter", "value": 0, "text": "Off"}]})),
                    "option_set" => {
                        ok(req, json!({"was": 0, "option": {"key": "fps_counter", "value": 1, "text": "On"}}))
                    }
                    "saves" => ok(
                        req,
                        json!({"path": "/s", "account": true, "option": false, "slots": [
                            {"slot": "00", "mtime": 86400.0, "newest": true, "files": [{"name": "progress.sav", "size": 9, "mtime": 0}]}]}),
                    ),
                    "mem_read" => ok(req, json!({"format": "hex", "data": "01000000"})),
                    "mem_write" => ok(req, json!({"wrote": 4, "addr": 16})),
                    "subscribe" => {
                        return Some(vec![
                            ok(req, json!({})),
                            json!({"event": "present", "frame": 8, "fps": 60.0, "state": "play"}),
                            json!({"event": "log", "frame": 9, "line": "vk: hi"}),
                        ]);
                    }
                    "quit" => return None, // (the game closed before its reply was read)
                    _ => refused(req, "unknown_cmd", "no command"),
                };
                Some(vec![r])
            }),
        )
    }

    fn run(b: &FakeBuilder, fake: &FakeBridge, args: &[&str]) -> (crate::error::Result<()>, String) {
        let mut all: Vec<&str> = args.to_vec();
        let sock = fake.arg();
        all.extend(["--socket", &sock]);
        b.run(&all)
    }

    #[test]
    fn status_lists_the_game_and_its_mods() {
        let s = Scratch::new("live-status");
        let fake = game(s.path());
        let mut b = FakeBuilder::new("live-status");
        let (r, text) = run(&b, &fake, &["status"]);
        assert!(r.is_ok(), "{text}");
        assert!(
            text.contains("frame 7  fps 60.0  state play") && text.contains("map ForestFolk (child, event)  v9"),
            "{text}"
        );
        assert!(
            text.contains(r"a\u001bb") && !text.contains('\u{1b}'),
            "the game's control characters escaped: {text}"
        );
        assert!(text.contains("me/hud") && text.contains("2 faults") && text.contains("last fault: boom"), "{text}");
        assert_eq!(fake.cmds(), ["status", "mods"]);
        // (the result: the status reply, its fields where they are, and the mods beside them)
        b.output = OutputMode::Json;
        let (_, text) = run(&b, &fake, &["status"]);
        let doc: Value = serde_json::from_str(text.trim()).expect("one document");
        assert_eq!(
            (doc["result"]["state"].clone(), doc["result"]["mods"]["dev"].clone()),
            (json!("play"), json!(true))
        );
    }

    #[test]
    fn log_reload_and_restart_name_the_mod() {
        let s = Scratch::new("live-mod");
        s.write(
            "mod/mod.toml",
            crate::testing::toml_of(
                r#"{"id": "me/hud", "name": "Hud", "version": "1.0.0", "license": "MIT", "api": "0.1",
                "runtime": "js", "entry": "src/main.ts", "game": {"builds": ["*"]}, "permissions": []}"#,
            ),
        );
        let fake = game(s.path());
        let b = FakeBuilder::new("live-mod");
        let dir = s.path().join("mod").to_string_lossy().into_owned();
        let (r, text) = run(&b, &fake, &["log", "--mod", &dir, "--lines", "5"]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("info  hello"), "{text}");
        assert_eq!(fake.requests()[0]["lines"], 5);
        let (r, _) = run(&b, &fake, &["reload", "me/hud"]);
        assert!(r.is_ok());
        let (r, text) = run(&b, &fake, &["restart", "me/hud"]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("started again"), "{text}");
        let (r, text) = run(&b, &fake, &["log", "x/y"]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "refused"), "{text}");
        let ids: Vec<Value> = fake.requests().iter().map(|q| q["mod"].clone()).collect();
        assert_eq!(ids[1], "me/hud");
        assert_eq!(fake.cmds(), ["mod_logs", "mod_reload", "mod_restart", "mod_job", "mod_logs"]);
    }

    /// The game's own restart: asked, then status until the game started again answers (its uptime under the wait).
    #[test]
    fn relaunch_waits_for_the_game_started_again() {
        let s = Scratch::new("live-relaunch");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-relaunch");
        let (r, text) = run(&b, &fake, &["relaunch", "--timeout", "5"]);
        assert!(r.is_ok() && text.contains("relaunched: answering again"), "{text}");
        // (a connection dropped, then the old game's answer not taken, then the new game's)
        assert_eq!(fake.cmds(), ["relaunch", "status", "status", "status"]);
    }

    #[test]
    fn eval_prints_the_value_and_the_lines() {
        let s = Scratch::new("live-eval");
        let fake = game(s.path());
        let mut b = FakeBuilder::new("live-eval");
        let (r, text) = run(&b, &fake, &["eval", "--id", "me/hud", "export default {a: 1}"]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("log info  in eval") && text.contains("\"a\": 1"), "{text}");
        assert_eq!(fake.requests()[0]["code"], "export default {a: 1}");
        b.output = OutputMode::Json;
        let (r, text) = run(&b, &fake, &["eval", "--id", "me/hud", "1"]);
        assert!(r.is_ok());
        let doc: Value = serde_json::from_str(text.trim()).expect("one document");
        assert_eq!(doc["result"]["value"]["a"], 1);
        let (r, _) = run(&b, &fake, &["eval", "--id", "me/hud"]);
        assert!(matches!(r, Err(crate::Error::Usage(_))));
    }

    #[test]
    fn inputs_release_teleport_age_wait_and_quit() {
        let s = Scratch::new("live-input");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-input");
        assert!(run(&b, &fake, &["press", "A+B", "--frames", "4", "--exclusive"]).0.is_ok());
        assert!(run(&b, &fake, &["stick", "l", "-0.5", "1", "--at", "3", "--no-exclusive", "--no-wait"]).0.is_ok());
        let seq = s.write("seq.txt", "0:A,30:B/12\n");
        assert!(run(&b, &fake, &["sequence", &seq.to_string_lossy(), "--units", "hos"]).0.is_ok());
        assert!(run(&b, &fake, &["sequence", "0:A/8,60:A/8"]).0.is_ok());
        let (r, text) = run(&b, &fake, &["release", "--all"]);
        assert!(r.is_ok() && text.contains("released 2 (every client's)"), "{text}");
        let (r, text) = run(&b, &fake, &["teleport"]);
        assert!(r.is_ok() && text.contains("  0  A"), "{text}");
        let (r, text) = run(&b, &fake, &["teleport", "3", "--arrive", "4"]);
        assert!(r.is_ok() && text.contains("teleport: in B after 3 frames"), "{text}");
        assert!(run(&b, &fake, &["age", "child"]).0.is_ok());
        assert!(matches!(run(&b, &fake, &["age", "teen"]).0, Err(crate::Error::Usage(_))));
        assert!(matches!(run(&b, &fake, &["teleport", "--arrive", "4"]).0, Err(crate::Error::Usage(_))));
        assert!(run(&b, &fake, &["wait", "map", "--map", "ForestFolk", "--timeout", "2"]).0.is_ok());
        assert!(run(&b, &fake, &["wait", "present", "--frames", "3"]).0.is_ok());
        assert!(matches!(run(&b, &fake, &["wait", "nope"]).0, Err(crate::Error::Usage(_))));
        assert!(matches!(run(&b, &fake, &["stick", "L", "2", "0"]).0, Err(crate::Error::Usage(_))));
        assert!(run(&b, &fake, &["quit"]).0.is_ok());
        let q = fake.requests();
        assert_eq!(q[0], json!({"id": 1, "cmd": "press", "buttons": "A+B", "frames": 4, "exclusive": true}));
        assert_eq!(
            (
                q[1]["stick"].clone(),
                q[1]["x"].clone(),
                q[1]["at"].clone(),
                q[1]["exclusive"].clone(),
                q[1]["wait"].clone()
            ),
            (json!("L"), json!(-0.5), json!(3), json!(false), json!(false))
        );
        assert_eq!((q[2]["script"].clone(), q[2]["units"].clone()), (json!("0:A,30:B/12"), json!("hos")));
        assert_eq!(q[3]["script"], "0:A/8,60:A/8");
        assert_eq!(q[4], json!({"id": 1, "cmd": "release", "all": true}));
        assert_eq!(
            (q[6]["to"].clone(), q[7]["event"].clone(), q[7]["map"].clone()),
            (json!(3), json!("map"), json!("B"))
        );
        assert_eq!(q[8]["to"], "child");
        let waits: Vec<&Value> = q.iter().filter(|r| r["cmd"] == "wait").collect();
        assert_eq!((waits[1]["map"].clone(), waits[1]["timeout"].clone()), (json!("ForestFolk"), json!(2.0)));
        assert_eq!((waits[2]["event"].clone(), waits[2]["frames"].clone()), (json!("present"), json!(3)));
        assert_eq!(fake.cmds().last().map(String::as_str), Some("quit"));
    }

    /// A shot is staged by the game in its temp/ under a name of ours and moved where asked; a path the game names
    /// elsewhere is not taken.
    #[test]
    fn a_shot_is_staged_and_moved_where_asked() {
        let s = Scratch::new("live-shot");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-shot");
        let to = s.path().join("mine.png");
        let (r, text) = run(&b, &fake, &["shot", &to.to_string_lossy(), "--after", "4"]);
        assert!(r.is_ok(), "{r:?} {text}");
        assert_eq!(std::fs::read(&to).expect("moved"), b"\x89PNG");
        let asked = &fake.requests()[0];
        let stage = asked["stage"].as_str().expect("a name of ours").to_owned();
        assert!(stage.starts_with("shot-") && stage.len() == 41 && asked["after"] == 4, "{asked}");
        assert!(!s.path().join("temp").join(&stage).exists(), "the staged file taken");
        assert!(text.contains("(1280x720)"), "{text}");
        assert!(staged_at(&format!("/u/temp/{stage}"), &stage));
        for bad in
            [format!("u/temp/{stage}"), format!("/u/x/{stage}"), format!("/u/temp/../temp/{stage}"), "/u/temp/x".into()]
        {
            assert!(!staged_at(&bad, &stage), "{bad}");
        }
    }

    #[test]
    fn options_saves_slots_and_memory() {
        let s = Scratch::new("live-opts");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-opts");
        let (r, text) = run(&b, &fake, &["option", "get"]);
        assert!(r.is_ok() && text.contains("fps_counter") && text.contains("Off"), "{text}");
        let (r, text) = run(&b, &fake, &["option", "set", "fps_counter", "on"]);
        assert!(r.is_ok() && text.contains("fps_counter 0 -> 1 (On)"), "{text}");
        assert!(matches!(run(&b, &fake, &["option", "set", "x", "maybe"]).0, Err(crate::Error::Usage(_))));
        let (r, text) = run(&b, &fake, &["saves"]);
        assert!(
            r.is_ok() && text.contains("slot_00  19") && text.contains("(newest)") && text.contains("progress.sav"),
            "{text}"
        );
        let (r, text) = run(&b, &fake, &["slots"]);
        assert!(r.is_ok() && text.contains("*  00") && text.contains("Continue"), "{text}");
        let (r, text) = run(&b, &fake, &["mem", "read", "0x10", "4", "--format", "u32"]);
        assert!(r.is_ok() && text.trim() == "1", "{text}");
        assert!(run(&b, &fake, &["mem", "write", "16", "DEADBEEF"]).0.is_ok());
        assert!(matches!(run(&b, &fake, &["mem", "write", "16", "zz"]).0, Err(crate::Error::Usage(_))));
        let q = fake.requests();
        assert_eq!(q[1], json!({"id": 1, "cmd": "option_set", "name": "fps_counter", "value": 1}));
        let mem: Vec<&Value> = q.iter().filter(|r| r["cmd"].as_str().is_some_and(|c| c.starts_with("mem_"))).collect();
        assert_eq!((mem[0]["addr"].clone(), mem[0]["format"].clone()), (json!(16), json!("hex")));
        assert_eq!(mem[1]["hex"], "deadbeef");
    }

    /// What the game says of its slots is checked before a picture is read: a slot's name that is a path is refused.
    #[test]
    fn a_slot_named_as_a_path_is_refused() {
        let s = Scratch::new("live-thumbs");
        let fake = FakeBridge::serve(
            s.path(),
            Box::new(|req| {
                Some(vec![ok(
                    req,
                    json!({"path": "/s", "slots": [{"slot": "../../x", "caption": {"thumbnail": {"offset": 0, "size": 4}}}]}),
                )])
            }),
        );
        let b = FakeBuilder::new("live-thumbs");
        let dir = s.path().join("thumbs").to_string_lossy().into_owned();
        let (r, _) = run(&b, &fake, &["slots", "--thumbs", &dir]);
        assert!(matches!(&r, Err(crate::Error::Failed(m)) if m.contains("not a save listing")), "{r:?}");
    }

    #[test]
    fn watch_prints_the_events_as_they_come() {
        let s = Scratch::new("live-watch");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-watch");
        let (r, text) = run(&b, &fake, &["watch", "--count", "2", "--log", "vk:", "--events", "present"]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("frame  8  fps 60.0  play") && text.contains("log    vk: hi"), "{text}");
        assert_eq!(
            fake.requests()[0],
            json!({"id": 1, "cmd": "subscribe", "events": ["present", "log"], "log": "vk:"})
        );
        let args =
            ["watch", "--events", "game", "--every", "6", "--flags", "A.B,0x00000110", "--changes", "--count", "1"];
        assert!(run(&b, &fake, &args).0.is_ok());
        assert_eq!(
            fake.requests()[1],
            json!({"id": 1, "cmd": "subscribe", "events": ["game"], "every": 6, "flags": ["A.B", "0x00000110"],
                   "changes": true})
        );
    }

    /// A teleport by a map's name, without waiting; an age switch waited out by the reload's end (no map); a refusal
    /// keeps its code.
    #[test]
    fn teleports_and_age_switches() {
        let s = Scratch::new("live-travel");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-travel");
        assert!(run(&b, &fake, &["teleport", "DesertClanFortress_Adult", "--no-wait"]).0.is_ok());
        let (r, text) = run(&b, &fake, &["age", "child", "--arrive", "0.5"]);
        assert!(r.is_ok() && text.contains("age: in B after 3 frames"), "{text}");
        let (r, _) = run(&b, &fake, &["teleport", "refuse", "--timeout", "1.5"]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "refused" && e.text == "not in play"), "{r:?}");
        let q = fake.requests();
        assert_eq!((q[0]["to"].clone(), q[0]["wait"].clone()), (json!("DesertClanFortress_Adult"), json!(false)));
        assert_eq!(q[2], json!({"id": 2, "cmd": "wait", "event": "loading_end", "timeout": 0.5}));
        assert_eq!(q[3]["timeout"], 1.5);
    }

    /// Each slot's picture, the JPEG its caption.sav holds at the offset the game says, written as slot_NN.jpg.
    #[test]
    fn slots_write_their_pictures() {
        let s = Scratch::new("live-thumbs-ok");
        let saves = std::fs::canonicalize(s.path()).expect("scratch").join("saves");
        let mut caption = vec![0u8; 16];
        caption.extend([0xff, 0xd8, 0xff, 0xd9]);
        s.write("saves/slot_03/caption.sav", "");
        std::fs::write(saves.join("slot_03/caption.sav"), &caption).expect("caption");
        let listing = json!({"path": saves.display().to_string(), "slots": [
            {"slot": "03", "newest": true, "files": [], "caption": {"thumbnail": {"offset": 16, "size": 4}}}]});
        let fake = FakeBridge::serve(s.path(), Box::new(move |req| Some(vec![ok(req, listing.clone())])));
        let b = FakeBuilder::new("live-thumbs-ok");
        let dir = s.path().join("thumbs");
        assert!(run(&b, &fake, &["slots", "--thumbs", &dir.to_string_lossy()]).0.is_ok());
        assert_eq!(std::fs::read(dir.join("slot_03.jpg")).expect("the picture"), [0xff, 0xd8, 0xff, 0xd9]);
    }

    /// A staged shot is taken only as a plain file, read through no symlink, and not past its limit.
    #[test]
    fn a_staged_symlink_or_an_oversize_shot_is_not_taken() {
        let s = Scratch::new("live-take");
        let secret = s.write("secret.png", "mine");
        let symlink = s.path().join("symlink.png");
        std::os::unix::fs::symlink(&secret, &symlink).expect("symlink");
        let to = s.path().join("out.png");
        assert!(super::take_shot(&symlink, &to).is_err());
        assert!(!to.exists() && secret.exists(), "nothing taken through the symlink, its target kept");
        let big = s.path().join("big.png");
        std::fs::File::create(&big).expect("big").set_len(super::SHOT_MAX + 1).expect("sparse");
        assert!(super::take_shot(&big, &to).is_err());
        assert!(!to.exists() && !big.exists(), "refused, and the staged file removed");
    }

    #[test]
    fn raw_sends_the_request_as_given() {
        let s = Scratch::new("live-raw");
        let fake = game(s.path());
        let b = FakeBuilder::new("live-raw");
        let (r, text) = run(&b, &fake, &["raw", r#"{"cmd": "teleport", "id": 50, "to": "B"}"#]);
        assert!(r.is_ok(), "{text}");
        assert_eq!(fake.requests()[0], json!({"id": 1, "cmd": "teleport", "to": "B"}));
        assert!(matches!(run(&b, &fake, &["raw", "[1]"]).0, Err(crate::Error::Usage(_))));
        let (r, _) = run(&b, &fake, &["raw", r#"{"cmd": "nope"}"#]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "unknown_cmd"));
    }

    #[test]
    fn no_game_is_said() {
        let s = Scratch::new("live-none");
        let b = FakeBuilder::new("live-none");
        let none = s.path().join("none.sock").to_string_lossy().into_owned();
        let (r, _) = b.run(&["status", "--socket", &none]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "no_game"));
    }

    #[test]
    fn follow_prints_only_new_lines() {
        let l = |t: &str| json!({"level": "info", "text": t});
        let before = [l("a"), l("b"), l("c")];
        assert_eq!(new_lines(&before, &[l("b"), l("c"), l("d")]), [l("d")]);
        assert_eq!(new_lines(&before, &[l("a"), l("b"), l("c")]), [] as [Value; 0]);
        assert_eq!(new_lines(&[], &[l("x")]), [l("x")]);
        assert_eq!(new_lines(&before, &[l("x"), l("y")]), [l("x"), l("y")]);
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use crate::testing::Scratch;

    /// A staged shot is taken through no symlink on Windows too (the confined game's temp/ is staged in from a pipe's
    /// client): a symlink the game left is not read through, its target kept.
    #[test]
    fn a_staged_symlink_is_not_taken() {
        let s = Scratch::new("live-take-win");
        let to = s.path().join("out.png");
        let plain = s.write("plain.png", "\u{89}PNG");
        assert!(super::take_shot(&plain, &to).is_ok() && !plain.exists(), "a plain file is taken");
        std::fs::remove_file(&to).unwrap();
        let secret = s.write("secret.png", "mine");
        let symlink = s.path().join("symlink.png");
        if let Err(e) = std::os::windows::fs::symlink_file(&secret, &symlink) {
            // (no right to make links here: then no game can leave one either)
            eprintln!("skipped: no symlink can be made here: {e}");
            return;
        }
        assert!(super::take_shot(&symlink, &to).is_err());
        assert!(!to.exists() && secret.exists(), "nothing taken through the symlink, its target kept");
    }
}
