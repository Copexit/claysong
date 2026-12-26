//! The control bridge's mod commands (`game.h`'s `game_control_mods`; docs/dev/reference/control-bridge.md#mods),
//! ported from `host/modapi/control_mods.c`: what the control bridge's `mod_status`, `mod_logs`, `mod_restart`,
//! `mod_test` and `mod_eval` ask a running game.
//!
//! One JSON request in, one JSON answer out, from the bridge's thread: the answer is made from what the main thread
//! published here under a lock (the mods' list and their last lines, made again every [`LIST_EVERY`] frames), or is
//! a job's ticket; the jobs (`mod_restart`, `mod_test`, `mod_eval`) are done over the frames by [`Jobs::frame`] at the
//! acquire phase, and their replies taken with `mod_job`.
//!
//! | `cmd` | Request | Answer |
//! |---|---|---|
//! | `mods` | | `{"dev", "mods": [{id, name, version, state, why, system, canReload, canRestart, faults, lastFault}], "prompt"}` |
//! | `mod_reload` | `mod` | `{}` when queued (the reload is made at the next frame's end), or `{"code": "refused", "why"}`: no such mod, no folder script mod, or 32 waiting |
//! | `mod_logs` | `mod`, `lines` | `{"mod", "lines": [{level, text}]}` |
//! | `mod_restart`, `mod_test` (`filter`), `mod_eval` (`code`) | `mod` | `{"ticket"}`, or `{"code", "why"}` |
//! | `mod_job` | `ticket` | `{"state": "waiting"}`, the job's reply with `"state": "done"`, or `{"code", "why"}` |
//! | `mod_drop` | `ticket` | `{}` |
//!
//! Nothing here answers a prompt, grants a permission or accepts code: those are the player's alone, in the game's
//! own menu. `mod_eval` runs only when every gate holds, each refusal naming the one that refused: dev mode
//! (`--mod-dev`), `HOS_CONTROL_EVAL=1` in the game's environment, a folder mod of the mods folder, not a system mod,
//! and no permission of the unsafe tier granted it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use api::ModId;
use api::loader::{ControlRow, Loader, State};
use api::services::{LogLevel, Services};
use api::watch::Watch;
use game_sites::MainThread;
use script::QuickJsHost;
use serde_json::{Value as J, json};

/// Frames between two lists.
pub const LIST_EVERY: u64 = 15;
/// Jobs at once, at most.
pub const JOBS: usize = 8;
/// An eval's default export, as JSON, at most.
pub const EVAL_MAX: usize = 65536;
/// The log lines an eval's reply holds, at most.
pub const EVAL_LINES: usize = 200;
/// A mod's last lines kept for `mod_logs`, at most.
pub const LOG_LINES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Restart,
    Test,
    Eval,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum JobState {
    Asked,
    Running,
    Done(Result<J, (String, String)>),
    Dropped,
}

#[derive(Debug)]
struct Job {
    ticket: i32,
    kind: Kind,
    id: String,
    arg: Option<String>,
    state: JobState,
    /// The main thread's: where the job is (0 its start).
    phase: u8,
    serial: i32,
    waited: u32,
    t0: i64,
    /// (eval) the mod's lines before it ran.
    lines_before: u64,
}

#[derive(Default)]
struct Shared {
    list: Option<J>,
    logs: BTreeMap<String, Vec<(String, String)>>,
    jobs: Vec<Job>,
    next_ticket: i32,
}

/// Hot reload's watch, given by the first frame: `mod_reload` asks it from the bridge's thread.
static WATCH: OnceLock<Arc<Watch>> = OnceLock::new();

static SHARED: Mutex<Shared> =
    Mutex::new(Shared { list: None, logs: BTreeMap::new(), jobs: Vec::new(), next_ticket: 0 });

fn lock() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refusal(code: &str, why: impl Into<String>) -> J {
    json!({ "code": code, "why": why.into() })
}

/// Whether eval's switches hold: dev mode and `HOS_CONTROL_EVAL=1` in the game's environment.
fn eval_on() -> bool {
    crate::runtime::dev_mode() && host_sys::paths::switch("HOS_CONTROL_EVAL").as_deref() == Some("1")
}

fn level_name(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Error => "error",
        LogLevel::Warn => "warn",
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
    }
}

fn state_name(s: State) -> &'static str {
    match s {
        State::Pending => "starting",
        State::Running => "running",
        State::Waits => "waiting",
        State::Stopped => "stopped",
        State::Failed => "failed",
        State::NotLoaded => "not-loaded",
        State::Cannot => "cannot",
        State::Content => "files",
        State::Off | State::Broken | State::Held => "off",
    }
}

fn row_state(r: &ControlRow) -> &'static str {
    if r.running {
        "running"
    } else if r.waiting {
        "waiting"
    } else if r.stopped {
        "stopped"
    } else if r.off {
        "off"
    } else {
        "starting"
    }
}

/// One request of the bridge, answered: `None` for a command this is not.
#[must_use]
pub fn request(text: &str) -> Option<J> {
    let req: J = serde_json::from_str(text).ok()?;
    let cmd = req.get("cmd")?.as_str()?;
    let id = req.get("mod").and_then(J::as_str).unwrap_or("");
    Some(match cmd {
        "mods" => lock().list.clone().unwrap_or_else(|| refusal("busy", "the mods have not been listed yet")),
        "mod_reload" => reload(id),
        "mod_logs" => {
            let n = req.get("lines").and_then(J::as_u64).map_or(LOG_LINES, |n| usize::try_from(n).unwrap_or(LOG_LINES));
            let g = lock();
            let Some(lines) = g.logs.get(id) else {
                return Some(refusal("refused", format!("no mod {id} in this game")));
            };
            let from = lines.len().saturating_sub(n);
            let lines: Vec<J> = lines[from..].iter().map(|(l, t)| json!({ "level": l, "text": t })).collect();
            json!({ "mod": id, "lines": lines })
        }
        "mod_restart" | "mod_test" | "mod_eval" => {
            let kind = match cmd {
                "mod_restart" => Kind::Restart,
                "mod_test" => Kind::Test,
                _ => Kind::Eval,
            };
            let arg =
                req.get(if kind == Kind::Eval { "code" } else { "filter" }).and_then(J::as_str).map(str::to_owned);
            match ask(kind, id, arg) {
                Ok(t) => json!({ "ticket": t }),
                Err((code, why)) => refusal(&code, why),
            }
        }
        "mod_job" => {
            let t = req.get("ticket").and_then(J::as_i64).and_then(|t| i32::try_from(t).ok()).unwrap_or(0);
            job(t)
        }
        "mod_drop" => {
            let t = req.get("ticket").and_then(J::as_i64).and_then(|t| i32::try_from(t).ok()).unwrap_or(0);
            drop_job(t);
            json!({})
        }
        _ => return None,
    })
}

/// `mod_reload`: a folder script mod's reload asked of the watch (`Watch::request`), made at the next frame's end.
fn reload(id: &str) -> J {
    if id.is_empty() || id.len() >= 136 {
        return refusal("bad_request", "mod: a mod's id");
    }
    let Some(watch) = WATCH.get() else { return refusal("busy", "the mods have not been listed yet") };
    let known = lock().logs.contains_key(id);
    match watch.request(id) {
        Ok(()) => json!({}),
        Err(_) if !known => refusal("refused", format!("no mod {id} in this game")),
        Err(e) => refusal("refused", e.to_string()),
    }
}

fn ask(kind: Kind, id: &str, arg: Option<String>) -> Result<i32, (String, String)> {
    let refused = |why: &str| Err(("refused".to_owned(), why.to_owned()));
    if id.is_empty() || id.len() >= 136 {
        return Err(("bad_request".into(), "mod: a mod's id".into()));
    }
    // (eval's first two gates, at once: the switches of the game's start)
    if kind == Kind::Eval && !crate::runtime::dev_mode() {
        return refused(
            "eval refused by the gate \"dev mode\": the game was not started in dev mode (--mod-dev: Claysong.exe mod run starts it so)",
        );
    }
    if kind == Kind::Eval && !eval_on() {
        return refused(
            "eval refused by the gate \"HOS_CONTROL_EVAL\": the game's environment does not set HOS_CONTROL_EVAL=1 (set it in the game's environment; claysong_env.txt cannot)",
        );
    }
    if kind == Kind::Test && !crate::runtime::dev_mode() {
        return refused(
            "a live test run is refused: the game was not started in dev mode (--mod-dev: Claysong.exe mod run starts it so)",
        );
    }
    let mut g = lock();
    let live = |j: &Job| matches!(j.state, JobState::Asked | JobState::Running);
    // (one live test run at a time, and one eval a mod)
    let busy = g.jobs.iter().any(|j| {
        live(j)
            && ((kind == Kind::Test && j.kind == Kind::Test)
                || (kind == Kind::Eval && j.kind == Kind::Eval && j.id == id))
    });
    if busy {
        let why = if kind == Kind::Test {
            "a live test run is running: one at a time"
        } else {
            "an eval of this mod runs: one at a time"
        };
        return Err(("busy".into(), why.into()));
    }
    if g.jobs.len() >= JOBS {
        return Err(("busy".into(), "too many mod commands waiting".into()));
    }
    g.next_ticket = g.next_ticket.wrapping_add(1).max(1);
    let ticket = g.next_ticket;
    g.jobs.push(Job {
        ticket,
        kind,
        id: id.to_owned(),
        arg,
        state: JobState::Asked,
        phase: 0,
        serial: 0,
        waited: 0,
        t0: 0,
        lines_before: 0,
    });
    Ok(ticket)
}

fn job(ticket: i32) -> J {
    let mut g = lock();
    let Some(at) = g.jobs.iter().position(|j| j.ticket == ticket && j.state != JobState::Dropped) else {
        return refusal("failed", "the job was let go");
    };
    match &g.jobs[at].state {
        JobState::Done(_) => {}
        _ => return json!({ "state": "waiting" }),
    }
    let j = g.jobs.remove(at);
    match j.state {
        JobState::Done(Ok(mut reply)) => {
            reply["state"] = json!("done");
            reply
        }
        JobState::Done(Err((code, why))) => refusal(&code, why),
        _ => unreachable!("matched as done above"),
    }
}

fn drop_job(ticket: i32) {
    let mut g = lock();
    if let Some(at) = g.jobs.iter().position(|j| j.ticket == ticket) {
        match g.jobs[at].state {
            JobState::Asked | JobState::Done(_) => {
                g.jobs.remove(at);
            }
            // (the main thread lets go of what it holds, then forgets it)
            _ => g.jobs[at].state = JobState::Dropped,
        }
    }
}

/// The jobs' main-thread side.
#[derive(Debug, Default)]
pub struct Jobs;

/// The gates of a job past the switches: `Some(refusal)` when one does not hold.
fn row_gate(kind: Kind, id: &str, r: &ControlRow) -> Option<String> {
    let what = match kind {
        Kind::Eval => "eval",
        Kind::Test => "a live test run",
        Kind::Restart => "a restart",
    };
    if !r.chosen {
        return Some(format!("{what} refused: no mod {id} in this game"));
    }
    if r.system {
        return Some(format!("{what} refused by the gate \"not a system mod\": {id} ships with Claysong"));
    }
    if !r.folder {
        return Some(format!(
            "{what} refused by the gate \"a folder mod\": {id} is not a folder of the game's mods folder (a package, .lsmod or .zip, is never changed in place)"
        ));
    }
    if kind == Kind::Eval
        && let Some(p) = r.granted.iter().find(|p| p.info().is_unsafe())
    {
        return Some(format!(
            "eval refused by the gate \"no unsafe grant\": {id} is granted {p}, of the unsafe tier (the trust file's)"
        ));
    }
    None
}

impl Jobs {
    /// The acquire phase's step: the jobs asked for started, those running looked at, those dropped let go, and the
    /// list and the lines published every [`LIST_EVERY`] frames.
    pub fn frame(
        &mut self,
        main: &MainThread,
        frame: u64,
        services: &mut Services,
        loader: &mut Loader,
        scripts: &mut QuickJsHost,
    ) {
        if WATCH.get().is_none() {
            let _ = WATCH.set(loader.watch());
        }
        let work: Vec<(i32, JobState)> = {
            let mut g = lock();
            g.jobs
                .iter_mut()
                .map(|j| {
                    let st = j.state.clone();
                    if st == JobState::Asked {
                        j.state = JobState::Running;
                    }
                    (j.ticket, st)
                })
                .collect()
        };
        for (ticket, st) in work {
            match st {
                JobState::Dropped => self.let_go(main, ticket, services, loader, scripts),
                JobState::Asked | JobState::Running => self.step(main, ticket, services, loader, scripts),
                JobState::Done(_) => {}
            }
        }
        if frame.is_multiple_of(LIST_EVERY) {
            publish(services, loader, scripts);
        }
    }

    fn let_go(
        &mut self,
        main: &MainThread,
        ticket: i32,
        services: &mut Services,
        loader: &mut Loader,
        scripts: &mut QuickJsHost,
    ) {
        let Some(j) = take(ticket) else { return };
        match j.kind {
            Kind::Test if j.phase == 1 => scripts.cancel_tests(),
            // (never left off)
            Kind::Restart if j.phase == 1 => {
                loader.control_set(main, services, &j.id, true);
            }
            _ => {}
        }
    }

    fn step(
        &mut self,
        main: &MainThread,
        ticket: i32,
        services: &mut Services,
        loader: &mut Loader,
        scripts: &mut QuickJsHost,
    ) {
        let Some(mut j) = take(ticket) else { return };
        let done = run(main, &mut j, services, loader, scripts);
        let mut g = lock();
        if let Some(d) = done {
            j.state = JobState::Done(d);
        }
        g.jobs.push(j);
    }
}

/// The job of that ticket taken out of the list while the main thread works on it (put back by its caller).
fn take(ticket: i32) -> Option<Job> {
    let mut g = lock();
    let at = g.jobs.iter().position(|j| j.ticket == ticket)?;
    Some(g.jobs.remove(at))
}

type Reply = Result<J, (String, String)>;

fn failed(code: &str, why: impl Into<String>) -> Option<Reply> {
    Some(Err((code.to_owned(), why.into())))
}

/// One step of a job: its reply once it is done.
fn run(
    main: &MainThread,
    j: &mut Job,
    services: &mut Services,
    loader: &mut Loader,
    scripts: &mut QuickJsHost,
) -> Option<Reply> {
    let Some(r) = loader.control_row(&j.id) else { return failed("refused", format!("no mod {} in this game", j.id)) };
    let id = ModId::new(j.id.as_str());
    if j.phase == 0 {
        if let Some(why) = row_gate(j.kind, &j.id, &r) {
            return failed("refused", why);
        }
        j.t0 = host_sys::time::now_ns();
        match j.kind {
            Kind::Restart => {
                if r.stopped {
                    loader.control_set(main, services, &j.id, true);
                    j.phase = 2;
                    host_sys::log::info(&format!("control: {}: started again (mod_restart)", j.id));
                } else if r.running {
                    if !r.live {
                        return failed(
                            "refused",
                            format!(
                                "a restart refused: {} starts only with the game (it has files the start serves, or a texture pack, or a mod that has them needs it): restart the game",
                                j.id
                            ),
                        );
                    }
                    loader.control_set(main, services, &j.id, false);
                    j.phase = 1;
                    host_sys::log::info(&format!("control: {}: stopped to start again (mod_restart)", j.id));
                } else {
                    return failed(
                        "refused",
                        format!("a restart refused: {} is {}, not running, stopped or failed", j.id, row_state(&r)),
                    );
                }
                return None;
            }
            Kind::Test | Kind::Eval if !r.running => {
                let what = if j.kind == Kind::Eval { "eval" } else { "a live test run" };
                return failed("refused", format!("{what} refused: {} is {}, not running", j.id, row_state(&r)));
            }
            Kind::Test if crate::mod_tests::on() => {
                return failed(
                    "refused",
                    "a live test run refused: the game runs its test mode (--mod-tests): its own runs only",
                );
            }
            Kind::Test => {
                if let Err(why) =
                    scripts.start_tests(main, services, &id, &r.root, j.arg.as_deref(), crate::runtime::test_hooks())
                {
                    return failed("failed", why);
                }
                j.phase = 1;
                return None;
            }
            Kind::Eval => {
                j.lines_before = services.log_rings().count(&id);
                match scripts.eval_start(main, services, &id, j.arg.as_deref().unwrap_or("")) {
                    Ok(serial) => {
                        j.serial = serial;
                        j.phase = 1;
                        // (on: one that settled at once is answered at this frame)
                    }
                    Err(why) => return Some(Ok(eval_reply(j, services, &id, None, Some((why, String::new()))))),
                }
            }
        }
    }
    match j.kind {
        Kind::Restart => {
            if j.phase == 1 {
                // (its old runtime gone: on again)
                if r.running {
                    return None;
                }
                loader.control_set(main, services, &j.id, true);
                j.phase = 2;
                return None;
            }
            if r.running || r.waiting {
                let mut reply = json!({ "mod": j.id, "state": if r.running { "running" } else { "waiting" } });
                if r.waiting {
                    reply["prompt"] = json!("it waits for the player's answer to its permissions, in the game");
                }
                return Some(Ok(reply));
            }
            if r.stopped && j.phase == 2 {
                j.waited += 1;
                if j.waited > 3 {
                    let why =
                        loader.rows().iter().find(|row| row.id == j.id).map(|row| row.why.clone()).unwrap_or_default();
                    return failed("failed", format!("{} did not start again: {why}", j.id));
                }
            }
            None
        }
        Kind::Test => {
            scripts.tests_frame();
            match scripts.poll_tests() {
                script::TestPoll::Running => None,
                script::TestPoll::Done(results) => {
                    let results: J = serde_json::from_str(&results).unwrap_or(J::Null);
                    Some(Ok(json!({ "mod": j.id, "results": results })))
                }
                script::TestPoll::Failed(why) => failed("failed", why),
                script::TestPoll::None => failed("failed", "the live run ended without results"),
            }
        }
        Kind::Eval => {
            if !r.running {
                return Some(Ok(eval_reply(
                    j,
                    services,
                    &id,
                    None,
                    Some(("the mod stopped (or reloaded) before the eval settled".into(), String::new())),
                )));
            }
            match scripts.eval_poll(main, services, &id, j.serial, EVAL_MAX) {
                script::eval::EvalPoll::Pending => None,
                script::eval::EvalPoll::Done(value) => Some(Ok(eval_reply(j, services, &id, Some(value), None))),
                script::eval::EvalPoll::Failed { error, stack } => {
                    Some(Ok(eval_reply(j, services, &id, None, Some((error, stack)))))
                }
            }
        }
    }
}

/// An eval's reply: its value or its error, and the mod's lines while it ran.
fn eval_reply(j: &Job, services: &Services, id: &ModId, value: Option<String>, error: Option<(String, String)>) -> J {
    // (the lines pushed since the eval began, counted past what the ring keeps)
    let lines: Vec<(LogLevel, String)> =
        services.log_rings().lines_since(id, j.lines_before).into_iter().map(|l| (l.level, l.text)).collect();
    let after = &lines[..];
    let cut = after.len().saturating_sub(EVAL_LINES);
    let shown: Vec<J> = after[cut..].iter().map(|(l, t)| json!({ "level": level_name(*l), "text": t })).collect();
    let value: J = value.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or(J::Null);
    json!({
        "mod": j.id,
        "value": value,
        "error": error.map(|(message, stack)| json!({ "message": message, "stack": stack })),
        "lines": shown,
        "linesCut": cut,
        "ms": ((host_sys::time::now_ns() - j.t0) as f64 / 1e5).round() / 10.0,
    })
}

/// The mods' list and their last lines, published for the bridge's thread.
/// What the published list is made from, hashed: the loader's rows, the mods' faults, their log lines' count, the
/// prompt and dev mode. The list is made again when it moves on (each change), not each time.
fn list_key(services: &Services, loader: &Loader, scripts: &QuickJsHost) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for row in loader.rows() {
        (&row.id, state_name(row.state), &row.why, &row.version, row.system).hash(&mut h);
        loader.row_manifest(row).map(|m| m.name.clone()).hash(&mut h);
        if let Some(c) = loader.control_row(&row.id) {
            (c.folder, c.system).hash(&mut h);
        }
        if let Some(s) = scripts.stats(&ModId::new(row.id.as_str())) {
            (s.faults, &s.last_error).hash(&mut h);
        }
    }
    services.log_count().hash(&mut h);
    loader.tab().snapshot(false).prompt.as_ref().map(|p| (p.mod_id.clone(), format!("{:?}", p.kind))).hash(&mut h);
    crate::runtime::dev_mode().hash(&mut h);
    h.finish()
}

fn publish(services: &Services, loader: &Loader, scripts: &QuickJsHost) {
    // (the list as it was made last, when nothing it is made from moved: a client reads the same list either way)
    static MADE_FROM: Mutex<Option<u64>> = Mutex::new(None);
    let key = list_key(services, loader, scripts);
    {
        let mut made = MADE_FROM.lock().unwrap_or_else(PoisonError::into_inner);
        if *made == Some(key) && lock().list.is_some() {
            return;
        }
        *made = Some(key);
    }
    let mut mods = Vec::new();
    let mut logs = BTreeMap::new();
    for row in loader.rows() {
        let id = ModId::new(row.id.as_str());
        let m = loader.manifest(&row.id);
        let control = loader.control_row(&row.id);
        let stats = scripts.stats(&id);
        mods.push(json!({
            "id": row.id,
            "name": m.as_ref().map_or_else(|| row.id.clone(), |m| m.name.clone()),
            "version": row.version.clone().unwrap_or_default(),
            "state": state_name(row.state),
            "why": row.why,
            "system": row.system,
            "canReload": false,
            "canRestart": control.as_ref().is_some_and(|c| c.folder && !c.system),
            "faults": stats.as_ref().map_or(0, |s| s.faults),
            "lastFault": stats.map(|s| s.last_error).unwrap_or_default(),
        }));
        let lines = services.log_lines(&id);
        let from = lines.len().saturating_sub(LOG_LINES);
        logs.insert(
            row.id.clone(),
            lines[from..].iter().map(|(l, t)| (level_name(*l).to_owned(), t.clone())).collect(),
        );
    }
    let prompt = loader.tab().snapshot(false).prompt.as_ref().map(|p| {
        let kind = match p.kind {
            api::perms::PromptKind::Enable => "enable",
            api::perms::PromptKind::Start => "start",
            api::perms::PromptKind::Update => "update",
            api::perms::PromptKind::Request => "request",
        };
        json!({ "mod": p.mod_id, "kind": kind, "answer": "the player's, in the game's menu" })
    });
    let list = json!({ "dev": crate::runtime::dev_mode(), "mods": mods, "prompt": prompt });
    let mut g = lock();
    g.list = Some(list);
    g.logs = logs;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_is_refused_by_its_first_gate_without_dev_mode() {
        crate::runtime::set_dev_mode(false);
        let r = request(r#"{"cmd":"mod_eval","mod":"me/x","code":"1"}"#).unwrap();
        assert_eq!(r["code"], "refused");
        assert!(r["why"].as_str().unwrap().contains("\"dev mode\""));
    }

    #[test]
    fn unknown_commands_are_not_answered_and_bad_ids_are_bad_requests() {
        assert!(request(r#"{"cmd":"teleport"}"#).is_none());
        assert!(request("not json").is_none());
        crate::runtime::set_dev_mode(true);
        let r = request(r#"{"cmd":"mod_restart","mod":""}"#).unwrap();
        assert_eq!(r["code"], "bad_request");
    }

    #[test]
    fn a_reload_is_asked_of_the_watch() {
        let w = Watch::new(api::watch::Mode::Off);
        w.script("me/hud", Some(std::path::Path::new("/g/mods/me/hud")), Some("main.js"));
        assert!(WATCH.set(Arc::clone(&w)).is_ok(), "only this test gives the bridge a watch");
        assert_eq!(request(r#"{"cmd":"mod_reload","mod":"me/hud"}"#).unwrap(), json!({}));
        let r = request(r#"{"cmd":"mod_reload","mod":"me/pack"}"#).unwrap();
        assert_eq!(r["code"], "refused");
        assert_eq!(r["why"], "no mod me/pack in this game");
        assert_eq!(request(r#"{"cmd":"mod_reload","mod":""}"#).unwrap()["code"], "bad_request");
    }

    #[test]
    fn a_job_is_waiting_until_done_and_let_go_after() {
        let t = ask(Kind::Restart, "me/jobs", None).unwrap();
        assert_eq!(job(t)["state"], "waiting");
        {
            let mut g = lock();
            let j = g.jobs.iter_mut().find(|j| j.ticket == t).unwrap();
            j.state = JobState::Done(Ok(json!({ "mod": "me/jobs" })));
        }
        assert_eq!(job(t)["state"], "done");
        assert_eq!(job(t)["code"], "failed", "taken once");
    }
}
