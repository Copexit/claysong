//! `claysong/mods`' members for system mods (`host/modapi/inspect.c`; docs/modding/system-mods.md): `inspect()`
//! and `logs(id)` (`mods.inspect`), `restart(id)`, `setEnabled(id, on)` and `reload(id)` (`mods.control`). Both
//! permissions are a system mod's alone (and a test runner's, which reads its mod's log).
//!
//! - **The last lines** ([`LogRings`]: any thread, a worker's lines are its mod's): 64 mods, [`LOG_LINES`] lines each
//!   ([`TEST_LINES`] in the test mode), [`LINE_BYTES`] a line cut at a character's start; fed by the `log` service
//!   (at most 100 lines a second a mod) and the engine's `InspectLog` (faults and stops). The control bridge's
//!   `mod_logs` reads the same rings.
//! - **The view** ([`InspectView`]): each row of the loader's with its script's numbers, set by `longshot-game::runtime`
//!   after the loader's frame while a mod holding `mods.inspect` or `mods.control` runs, or for a second after a
//!   `claysong/stats` read of the mods' time (`modTime`, `mods`). `inspect()` gives the same frozen value for the rest
//!   of a frame.
//! - **The asks** ([`ControlAsk`]), queued here and taken by `longshot-game::runtime` after the services' frame.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value as J, json};

use crate::bindings::Permission;
use crate::call::{CallCx, ModId};
use crate::error::{ApiError, ApiResult};
use crate::value::{Json, Value};

use super::{LogLevel, Services};

/// Mods whose lines are kept.
pub const RINGS: usize = 64;
/// Lines kept a mod.
pub const LOG_LINES: usize = 50;
/// Lines kept a mod in the test mode (a test reads its mod's log from the start).
pub const TEST_LINES: usize = 4000;
/// A kept line's bytes, at most (cut at a character's start).
pub const LINE_BYTES: usize = 239;

/// One kept line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// The frame it was written in.
    pub frame: i64,
    /// Its level.
    pub level: LogLevel,
    /// Its text.
    pub text: String,
}

#[derive(Debug, Default)]
struct Rings {
    keep: usize,
    /// Each mod's lines and how many it ever pushed.
    rings: Vec<(ModId, VecDeque<LogLine>, u64)>,
}

/// The mods' last lines, shared by the main thread's services, the workers' and the engine. Any thread.
#[derive(Debug, Clone)]
pub struct LogRings {
    rings: Arc<Mutex<Rings>>,
    frame: Arc<AtomicI64>,
}

impl Default for LogRings {
    fn default() -> Self {
        Self::new(false)
    }
}

impl LogRings {
    /// Rings keeping [`LOG_LINES`] a mod, or [`TEST_LINES`] in the test mode.
    #[must_use]
    pub fn new(test_mode: bool) -> Self {
        let keep = if test_mode { TEST_LINES } else { LOG_LINES };
        Self { rings: Arc::new(Mutex::new(Rings { keep, rings: Vec::new() })), frame: Arc::new(AtomicI64::new(0)) }
    }

    /// Rings of their own that write their lines in the same frame as these (a fake game's: a worker's lines kept
    /// apart, so a test can tell them).
    #[must_use]
    pub fn beside(&self) -> Self {
        let keep = self.rings.lock().unwrap_or_else(PoisonError::into_inner).keep;
        Self { rings: Arc::new(Mutex::new(Rings { keep, rings: Vec::new() })), frame: Arc::clone(&self.frame) }
    }

    /// The frame the lines from now on are written in (the main thread, at each acquire phase).
    pub fn set_frame(&self, frame: i64) {
        self.frame.store(frame, Ordering::Relaxed);
    }

    /// A line of mod `id`'s, kept (past [`RINGS`] mods, a new mod's lines are not).
    pub fn push(&self, id: &ModId, level: LogLevel, line: &str) {
        self.push_at(id, level, line, self.frame.load(Ordering::Relaxed));
    }

    /// A line of mod `id`'s written in `frame`, kept as [`LogRings::push`] keeps one (a fake game's stand-in's lines,
    /// which a test gives with their frames).
    pub fn push_at(&self, id: &ModId, level: LogLevel, line: &str, frame: i64) {
        let mut n = line.len().min(LINE_BYTES);
        while !line.is_char_boundary(n) {
            n -= 1;
        }
        let l = LogLine { frame, level, text: line[..n].to_owned() };
        let mut g = self.rings.lock().unwrap_or_else(PoisonError::into_inner);
        let keep = g.keep;
        let at = match g.rings.iter().position(|(m, _, _)| m == id) {
            Some(i) => i,
            None if g.rings.len() < RINGS => {
                g.rings.push((id.clone(), VecDeque::new(), 0));
                g.rings.len() - 1
            }
            None => return,
        };
        let (_, q, total) = &mut g.rings[at];
        if q.len() == keep {
            q.pop_front();
        }
        q.push_back(l);
        *total += 1;
    }

    /// How many lines all the mods ever pushed: moves on with each line kept.
    #[must_use]
    pub fn count_all(&self) -> u64 {
        let g = self.rings.lock().unwrap_or_else(PoisonError::into_inner);
        g.rings.iter().map(|r| r.2).sum()
    }

    /// How many lines mod `id` ever pushed (what [`LogRings::lines_since`] counts from).
    #[must_use]
    pub fn count(&self, id: &ModId) -> u64 {
        let g = self.rings.lock().unwrap_or_else(PoisonError::into_inner);
        g.rings.iter().find(|(m, _, _)| m == id).map_or(0, |r| r.2)
    }

    /// Mod `id`'s lines pushed after its `count`th, those still kept, oldest first.
    #[must_use]
    pub fn lines_since(&self, id: &ModId, count: u64) -> Vec<LogLine> {
        let g = self.rings.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((_, q, total)) = g.rings.iter().find(|(m, _, _)| m == id) else { return Vec::new() };
        let new = usize::try_from(total.saturating_sub(count)).unwrap_or(usize::MAX).min(q.len());
        q.iter().skip(q.len() - new).cloned().collect()
    }

    /// Mod `id`'s last `max` lines (0: every one kept), oldest first.
    #[must_use]
    pub fn lines(&self, id: &ModId, max: usize) -> Vec<LogLine> {
        let g = self.rings.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((_, q, _)) = g.rings.iter().find(|(m, _, _)| m == id) else { return Vec::new() };
        let from = if max == 0 { 0 } else { q.len().saturating_sub(max) };
        q.iter().skip(from).cloned().collect()
    }
}

/// A script's numbers for one row (the engine's `ModStats` and `InspectNumbers`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScriptNumbers {
    /// Its last frames' script time: (µs, when it ended, ns), oldest first.
    pub history: Vec<(i32, i64)>,
    /// The most a frame took.
    pub max_ns: i64,
    /// Faults since it started.
    pub faults: u32,
    /// Frames over the warning since it started.
    pub warnings: u32,
    /// Its last fault.
    pub last_fault: String,
    /// Where the time of its last fault for time went.
    pub last_breakdown: String,
    /// Its last frame over the warning, as `inspect()`'s `lastSlow` (`None`: none yet).
    pub last_slow: Option<J>,
    /// Bytes of its heap in use.
    pub heap: usize,
    /// Its heap's limit.
    pub heap_limit: usize,
    /// The collector's time in the last frame.
    pub gc_last_ns: i64,
    /// Collector runs since it started.
    pub gc_runs: u32,
    /// Live subscriptions.
    pub subscriptions: usize,
}

/// One row of the loader's, as `inspect()` shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InspectRow {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// A system mod.
    pub system: bool,
    /// The player cannot switch it off.
    pub required: bool,
    /// `"off"`, `"starting"`, `"running"`, `"waiting"`, `"stopped"`, `"failed"`, `"not-loaded"`, `"cannot"`, `"files"`.
    pub state: &'static str,
    /// What its state says.
    pub why: String,
    /// Its switch takes effect at once.
    pub live: bool,
    /// `restart` would start it again.
    pub can_restart: bool,
    /// `reload` would reload it (a folder script mod).
    pub can_reload: bool,
    /// Its script's numbers, while it runs.
    pub script: Option<ScriptNumbers>,
    /// Numbers the host gives for it itself, each over the one worked out from `script` (by `inspect()`'s names:
    /// `native`, a native mod's time; the fake game's `modStats`). The totals count them.
    pub given: Option<serde_json::Map<String, J>>,
}

/// The budgets `inspect()` says (the engine's).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InspectBudget {
    /// A callback's, ms.
    pub callback_ms: f64,
    /// A mod's frame's warning, ms.
    pub frame_warn_ms: f64,
    /// A mod's frame's fault, ms.
    pub frame_fault_ms: f64,
    /// Every mod's frame's warning, ms.
    pub all_warn_ms: f64,
    /// A mod's heap, bytes.
    pub heap_bytes: usize,
}

/// What `inspect()` reads: the loader's rows and the engine's numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InspectView {
    /// The budgets.
    pub budget: InspectBudget,
    /// Every row, in the rows' order (the system mods first).
    pub rows: Vec<InspectRow>,
}

/// What a system mod asked of the loader, taken by `longshot-game::runtime` after the services' frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAsk {
    /// A mod stopped or failed started again.
    Restart(String),
    /// A mod's switch, as the Mods tab's.
    SetEnabled(String, bool),
    /// A folder script mod reloaded from its files.
    Reload(String),
}

/// The inspector's state.
#[derive(Debug, Default)]
pub(crate) struct InspectState {
    view: Option<InspectView>,
    /// The frame the view was made in.
    view_frame: i64,
    asks: VecDeque<ControlAsk>,
    /// The frame of the last `claysong/stats` read of the mods' time (`None`: none yet).
    time_asked: Option<i64>,
}

/// Frames the view is made after the last read of the mods' time asked for it (a second at 60 fps).
pub const TIME_ASK_FRAMES: i64 = 60;

/// A row's script time, ms: its last frame's, its average over the last second and its most, as `inspect()` says
/// them (the numbers the host gives for it, `given`, over its script's).
#[must_use]
pub fn row_times(r: &InspectRow) -> (f64, f64, f64) {
    let s = r.script.clone().unwrap_or_default();
    let last = s.history.last().map_or(0, |&(us, _)| i64::from(us) * 1000);
    let newest_t = s.history.last().map_or(0, |&(_, t)| t);
    let second: Vec<i64> = s
        .history
        .iter()
        .rev()
        .take_while(|&&(_, t)| newest_t - t < 1_000_000_000)
        .map(|&(us, _)| i64::from(us) * 1000)
        .collect();
    let avg = if second.is_empty() { 0 } else { second.iter().sum::<i64>() / i64::try_from(second.len()).unwrap_or(1) };
    let given = |k: &str, v: f64| r.given.as_ref().and_then(|g| g.get(k)).and_then(J::as_f64).unwrap_or(v);
    (given("frameMs", ms(last)), given("averageMs", ms(avg)), given("maxMs", ms(s.max_ns)))
}

/// Asks waiting at most.
pub const ASKS: usize = 32;

/// `inspect()`'s key for a frame's frozen value.
const INSPECT_KEY: u64 = 0x15_0000_0000;

fn ms(ns: i64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let v = ns as f64 / 1e6;
    (v * 1000.0).round() / 1000.0
}

/// Milliseconds kept to the microsecond, as [`ms`] gives them.
fn round_ms(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn level_name(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Error => "error",
        LogLevel::Warn => "warn",
        LogLevel::Debug => "debug",
        LogLevel::Info => "info",
    }
}

impl Services {
    /// The rings the log service and the engine feed, shared with the workers' services (`longshot-game::runtime`).
    pub fn set_log_rings(&mut self, rings: LogRings) {
        self.log_rings = rings;
    }

    /// The rings.
    #[must_use]
    pub fn log_rings(&self) -> LogRings {
        self.log_rings.clone()
    }

    /// Whether a running mod holds `mods.inspect` or `mods.control`: the view is worth making.
    #[must_use]
    pub fn inspect_wanted(&self) -> bool {
        self.held_by_any_p(Permission::ModsInspect)
            || self.held_by_any_p(Permission::ModsControl)
            || self.inspect.borrow().time_asked.is_some_and(|f| self.frame_no() - f <= TIME_ASK_FRAMES)
    }

    /// The running mods' rows of the view (only `id`'s, when given), each made into `f`'s answer, for
    /// `claysong/stats`' reads of the mods' time; the view is made for a second from this read on. None while the view
    /// is older than the last frame (not made since nobody asked): the first read after a pause has none.
    pub(crate) fn inspect_time_rows<T>(&self, id: Option<&str>, f: impl Fn(&InspectRow) -> T) -> Vec<T> {
        let now = self.frame_no();
        let mut g = self.inspect.borrow_mut();
        g.time_asked = Some(now);
        let Some(v) = g.view.as_ref().filter(|_| now - g.view_frame <= 1) else { return Vec::new() };
        let running = |r: &&InspectRow| {
            r.state == "running" && (r.script.is_some() || r.given.is_some()) && id.is_none_or(|i| r.id == i)
        };
        v.rows.iter().filter(running).map(f).collect()
    }

    /// The view, set after the loader's frame.
    pub fn inspect_set_view(&self, view: InspectView) {
        let mut g = self.inspect.borrow_mut();
        g.view = Some(view);
        g.view_frame = self.frame_no();
    }

    /// The asks made since the last call, in order.
    pub fn inspect_take_asks(&self) -> Vec<ControlAsk> {
        self.inspect.borrow_mut().asks.drain(..).collect()
    }

    /// `permission` checked for the calling mod: a system mod's (or a test runner's) that holds it.
    fn inspect_allowed(&self, cx: &CallCx<'_>, permission: &str, what: &str) -> ApiResult<()> {
        if cx.main().is_err() {
            return Err(ApiError::context(format!("claysong/mods {what}: a worker has no mods API")));
        }
        let id = cx.mod_id;
        let system = self.is_system(id) || id.as_str().starts_with("tests:");
        if !system || !self.holds(id, permission) {
            let tail = if self.is_system(id) { " (its manifest does not list it)" } else { "" };
            let mut e = ApiError::permission(permission);
            e.message =
                format!("claysong/mods {what} needs {permission}, which only Claysong's built-in mods may hold{tail}");
            return Err(e);
        }
        Ok(())
    }

    /// The row of an id argument, or `ArgumentError`.
    fn inspect_row(&self, args: &[Value], what: &str) -> ApiResult<InspectRow> {
        let Some(Value::String(id)) = args.first() else {
            return Err(ApiError::argument(format!("claysong/mods {what}: argument 1 must be a mod's id")));
        };
        let g = self.inspect.borrow();
        g.view
            .as_ref()
            .and_then(|v| v.rows.iter().find(|r| &r.id == id).cloned())
            .ok_or_else(|| ApiError::argument(format!("claysong/mods {what}: \"{id}\" is no mod of this game's")))
    }

    /// `inspect()`: every row with its numbers, frozen for the rest of the frame.
    pub fn inspect_value(&self, cx: &mut CallCx<'_>) -> ApiResult<Value> {
        self.inspect_allowed(cx, "mods.inspect", "inspect()")?;
        cx.result_key = INSPECT_KEY;
        let g = self.inspect.borrow();
        let view = g.view.clone().unwrap_or_default();
        drop(g);
        let (mut total, mut average, mut native, mut faults, mut running) = (0.0f64, 0.0f64, 0.0f64, 0u64, 0u32);
        let mods: Vec<J> = view
            .rows
            .iter()
            .map(|r| {
                let id = ModId::new(r.id.as_str());
                let s = r.script.clone().unwrap_or_default();
                let last = s.history.last().map_or(0, |&(us, _)| i64::from(us) * 1000);
                let newest_t = s.history.last().map_or(0, |&(_, t)| t);
                let second: Vec<i64> = s
                    .history
                    .iter()
                    .rev()
                    .take_while(|&&(_, t)| newest_t - t < 1_000_000_000)
                    .map(|&(us, _)| i64::from(us) * 1000)
                    .collect();
                let avg = if second.is_empty() { 0 } else { second.iter().sum::<i64>() / i64::try_from(second.len()).unwrap_or(1) };
                if r.script.is_some() {
                    running += 1;
                }
                let (nodes, ops) = self.ui_numbers(&id);
                let claims: Vec<String> = self.claims.borrow().held_by(&r.id).into_iter().map(str::to_owned).collect();
                // (its sites' last frame: hits and time, and whether one is over its budget)
                let sites: Vec<J> = self
                    .hooks_site_stats(&id)
                    .into_iter()
                    .map(|(name, at, f)| {
                        #[allow(clippy::cast_precision_loss)]
                        let ms = f.ns as f64 / 1e6;
                        json!({"name": name, "at": at, "hits": f.hits, "timeMs": ms, "overBudget": f.over_budget()})
                    })
                    .collect();
                #[allow(clippy::cast_precision_loss)]
                let used = last as f64 / (view.budget.frame_fault_ms.max(1e-9) * 1e6);
                let mut m = json!({
                    "id": r.id, "name": r.name, "version": r.version, "system": r.system, "required": r.required,
                    "state": r.state, "why": r.why, "live": r.live, "canRestart": r.can_restart, "canReload": r.can_reload,
                    "frameMs": ms(last), "averageMs": ms(avg), "maxMs": ms(s.max_ns),
                    "budgetUsed": (used * 10_000.0).round() / 10_000.0,
                    "history": s.history.iter().map(|&(us, _)| f64::from(us) / 1000.0).collect::<Vec<_>>(),
                    "faults": s.faults, "warnings": s.warnings, "lastFault": s.last_fault,
                    "lastBreakdown": s.last_breakdown, "lastSlow": s.last_slow,
                    "heapBytes": s.heap, "heapLimit": s.heap_limit, "gcMs": ms(s.gc_last_ns), "gcRuns": s.gc_runs,
                    "subscriptions": s.subscriptions, "ui": {"nodes": nodes, "ops": ops}, "claims": claims,
                    "sites": sites,
                    "native": J::Null,
                });
                for (k, v) in r.given.iter().flatten() {
                    m[k.as_str()] = v.clone();
                }
                let n = |v: &J, k: &str| v[k].as_f64().unwrap_or(0.0);
                // (a frame's time given, and no share of the budget with it: the share is of that time)
                if r.given.as_ref().is_some_and(|g| g.contains_key("frameMs") && !g.contains_key("budgetUsed")) {
                    let used = n(&m, "frameMs") / view.budget.frame_fault_ms.max(1e-9);
                    m["budgetUsed"] = json!((used * 10_000.0).round() / 10_000.0);
                }
                if r.script.is_some() || r.given.is_some() {
                    total += n(&m, "frameMs");
                    average += n(&m, "averageMs");
                }
                if m["native"].is_object() {
                    native += n(&m["native"], "frameMs") + n(&m["native"], "sitesMs");
                }
                faults += m["faults"].as_u64().unwrap_or(0);
                m
            })
            .collect();
        let b = view.budget;
        let v = json!({
            "frame": self.frame_no(),
            "budget": {"callbackMs": b.callback_ms, "frameWarnMs": b.frame_warn_ms, "frameFaultMs": b.frame_fault_ms,
                       "allWarnMs": b.all_warn_ms, "heapBytes": b.heap_bytes},
            "mods": mods, "totalMs": round_ms(total), "averageMs": round_ms(average), "nativeMs": round_ms(native),
            "faults": faults, "running": running,
        });
        Json::from_value(&v).map(Value::Json)
    }

    /// `logs(id)`: the mod's last lines, oldest first.
    pub fn inspect_logs(&self, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
        self.inspect_allowed(cx, "mods.inspect", "logs()")?;
        let row = self.inspect_row(args, "logs()")?;
        let lines: Vec<J> = self
            .log_rings
            .lines(&ModId::new(row.id.as_str()), 0)
            .into_iter()
            .map(|l| json!({"frame": l.frame, "level": level_name(l.level), "text": l.text}))
            .collect();
        Json::from_value(&J::Array(lines)).map(Value::Json)
    }

    fn ask(&self, a: ControlAsk) -> bool {
        let mut g = self.inspect.borrow_mut();
        if g.asks.len() >= ASKS {
            return false;
        }
        g.asks.push_back(a);
        true
    }

    /// `restart(id)`: a mod stopped by its faults, or whose start failed, started again: `true` when asked.
    pub fn inspect_restart(&self, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
        self.inspect_allowed(cx, "mods.control", "restart()")?;
        let row = self.inspect_row(args, "restart()")?;
        let ok = row.can_restart && self.ask(ControlAsk::Restart(row.id.clone()));
        if ok {
            host_sys::log::info(&format!("script runtime: {}: starting again (asked by {})", row.id, cx.mod_id));
        }
        Ok(Value::Bool(ok))
    }

    /// `setEnabled(id, on)`: the Mods tab's switch of a mod, kept in `profile.json`.
    pub fn inspect_set_enabled(&self, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
        self.inspect_allowed(cx, "mods.control", "setEnabled()")?;
        let Some(Value::Bool(on)) = args.get(1) else {
            return Err(ApiError::argument("claysong/mods setEnabled(): argument 2 must be true or false"));
        };
        let row = self.inspect_row(args, "setEnabled()")?;
        if !on && row.required {
            host_sys::log::info(&format!("mods: {} asked to switch {} off: it is required", cx.mod_id, row.id));
            return Ok(Value::Bool(false));
        }
        let ok = self.ask(ControlAsk::SetEnabled(row.id.clone(), *on));
        if ok {
            host_sys::log::info(&format!("mods: {} switched {} {}", cx.mod_id, row.id, if *on { "on" } else { "off" }));
        }
        Ok(Value::Bool(ok))
    }

    /// `reload(id)`: a folder script mod reloaded from its files (hot reload's `Watch::request`).
    pub fn inspect_reload(&self, cx: &mut CallCx<'_>, args: &[Value]) -> ApiResult<Value> {
        self.inspect_allowed(cx, "mods.control", "reload()")?;
        let row = self.inspect_row(args, "reload()")?;
        if !row.can_reload {
            host_sys::log::info(&format!(
                "mods: {} asked to reload {}: refused, it is no folder script mod (a package or a system mod)",
                cx.mod_id, row.id
            ));
            return Ok(Value::Bool(false));
        }
        Ok(Value::Bool(self.ask(ControlAsk::Reload(row.id))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_keeps_its_last_lines_cut_at_a_character() {
        let r = LogRings::new(false);
        let id = ModId::new("me/a");
        for i in 0..60 {
            r.push(&id, LogLevel::Info, &format!("line {i}"));
        }
        let l = r.lines(&id, 0);
        assert_eq!(l.len(), LOG_LINES);
        assert_eq!(l[0].text, "line 10");
        assert_eq!(r.lines(&id, 3).len(), 3);
        assert_eq!(r.lines(&id, 3)[2].text, "line 59");
        let long = format!("{}é", "x".repeat(LINE_BYTES - 1));
        r.push(&id, LogLevel::Warn, &long);
        let last = r.lines(&id, 1).remove(0);
        assert_eq!(last.text.len(), LINE_BYTES - 1, "not inside the é");
        assert_eq!(last.level, LogLevel::Warn);
        assert!(r.lines(&ModId::new("me/none"), 0).is_empty());
        // (counted past what the ring keeps: an eval's lines are the ones after its start, however full the ring)
        let before = r.count(&id);
        r.push(&id, LogLevel::Info, "after");
        assert_eq!(r.lines_since(&id, before).len(), 1);
        assert_eq!(r.lines_since(&id, before)[0].text, "after");
    }

    #[test]
    fn the_mods_time_is_none_once_the_view_is_older_than_a_frame() {
        let s = Services::for_tests(std::sync::Arc::new(crate::disk::MemDisk::new()));
        let row = |id: &str| InspectRow {
            id: id.into(),
            state: "running",
            script: Some(ScriptNumbers::default()),
            ..InspectRow::default()
        };
        s.frame_no.set(10);
        s.inspect_set_view(InspectView { rows: vec![row("a/x"), row("b/y")], ..InspectView::default() });
        assert_eq!(s.inspect_time_rows(None, |r| r.id.clone()), ["a/x", "b/y"]);
        s.frame_no.set(11);
        assert_eq!(s.inspect_time_rows(Some("b/y"), |r| r.id.clone()), ["b/y"], "the caller's row only");
        s.frame_no.set(76);
        assert!(s.inspect_time_rows(None, |r| r.id.clone()).is_empty(), "not the view frozen long ago");
    }

    #[test]
    fn rings_hold_64_mods_and_more_lines_in_the_test_mode() {
        let r = LogRings::new(true);
        for i in 0..70 {
            r.push(&ModId::new(format!("me/m{i}")), LogLevel::Info, "x");
        }
        assert_eq!(r.lines(&ModId::new("me/m63"), 0).len(), 1);
        assert!(r.lines(&ModId::new("me/m64"), 0).is_empty());
        let id = ModId::new("me/m0");
        for _ in 0..100 {
            r.push(&id, LogLevel::Info, "y");
        }
        assert_eq!(r.lines(&id, 0).len(), 101);
        r.set_frame(42);
        r.push(&id, LogLevel::Error, "z");
        assert_eq!(r.lines(&id, 1)[0].frame, 42);
    }
}
