//! The game's test mode's runner (testing.c): a mod's own tests run in the game, by `game/modapi/testing/runner.js`
//! over a native part of the host's.
//!
//! A runner is a runtime of its own (`tests:<id>`, the mod's folder its root) whose entry, made here
//! ([`entry_source`]), imports `claysong/testing` (the runner's module alone), the API's modules the runner drives the
//! game with, and every test file of the mod's `test/` (`*.test.ts`, `.mts`, `.tsx`, `.js` or `.mjs`: TypeScript is
//! compiled as it loads), and runs them. Its callbacks have a mod's budgets, so a test that runs too long faults it.
//! Its report ([`Report`]) is what `native.report` gave: the mod's results in `results.json`'s shape, and its JUnit
//! XML.
//!
//! The live run (the control bridge's `mod_test`) is `QuickJsHost::start_tests` and `poll_tests`; the batch run of
//! `--mod-tests` is `longshot-game::mod_tests` (its folders, its switches, its files and its exit), over the same
//! runner (`QuickJsHost::start_batch_tests` and `poll_report`), its results kept here ([`Batch`]).

use std::path::Path;
use std::rc::Rc;

use crate::qjs::sys::JS_PROP_ENUMERABLE;
use crate::qjs::{JsResult, ModuleDef, ModuleKind, Val};
use crate::runtime::ModState;

/// The runner's JavaScript (`game/modapi/testing/runner.js`).
const RUNNER_JS: &str = include_str!("../../../modapi/testing/runner.js");

/// The seconds a batch run may take when `HOS_MOD_TESTS_TIMEOUT` is unset (or not a number above 0).
pub const RUN_TIMEOUT_S: i64 = 3600;
/// A batch run's exit code: every test passed.
pub const EXIT_PASSED: i32 = 0;
/// A batch run's exit code: a test failed.
pub const EXIT_FAILED: i32 = 1;
/// A batch run's exit code: the run did not finish (no mod found, out of time, the report not written).
pub const EXIT_UNFINISHED: i32 = 2;

/// Test files of one mod, at most.
pub const TEST_FILES: usize = 128;
/// The runner's entry's name (made here, compiled in place of a file).
pub const ENTRY_NAME: &str = "claysong-tests-entry.js";
/// The permissions the runner's own setup holds besides the mod's (`native.setup`: what the setup API calls, and
/// `mods.inspect` for the mod's log lines). A test's own code holds the mod's grants alone
/// ([`crate::QuickJsHost::start_tests`]).
pub const RUNNER_GRANTS: &[&str] = &[
    "state.read",
    "state.write",
    "actors.read",
    "actors.write",
    "items.read",
    "items.grant",
    "input.read",
    "input.write",
    "camera.write",
    "content.read",
    "mods.inspect",
];

/// What the game gives the runner's setup (teleports and ages), through the host.
pub trait TestHooks {
    /// The i-th destination: its child and adult names; `None` past the last.
    fn destination(&self, i: usize) -> Option<(Option<String>, Option<String>)> {
        let _ = i;
        None
    }
    /// A teleport to destination `index` asked: its ticket (0 refused).
    fn teleport(&self, index: i32) -> i32 {
        let _ = index;
        0
    }
    /// Hero's age set: its ticket (0 refused).
    fn age(&self, adult: bool) -> i32 {
        let _ = adult;
        0
    }
    /// A ticket's result: its state (1 done, 0 waiting, below 0 failed), why, the map.
    fn result(&self, ticket: i32) -> (i32, String, String) {
        let _ = ticket;
        (-2, String::new(), String::new())
    }

    // ---- a fake game's (`Longshot.exe mod test`: the game under the services faked, one game a test) ----

    /// The fake game's part of the runner's `game`: a JavaScript function expression, called once with the runner's
    /// `native`, whose result is `native.fakeGame` (runner.js's fake mode). `None`: the real game.
    fn fake_source(&self) -> Option<&str> {
        None
    }

    /// A call of the fake game's (`native.fake(op, args)`): `args` and the result are JSON texts; `Err`'s text is
    /// handed to the script after a `!`, for the fake game's source to throw. The services and the main thread's token are lent while a test's code runs.
    fn fake_call(
        &self,
        services: Option<&api::services::Services>,
        main: Option<&game_sites::MainThread>,
        op: &str,
        args: &str,
    ) -> Result<String, String> {
        let _ = (services, main, args);
        Err(format!("game.{op}: no fake game here"))
    }

    /// The one test to run (`native.only()`), by its number among the tests the filter keeps in file order: a fake
    /// game's run makes a game for each test. `None`: every test.
    fn only(&self) -> Option<usize> {
        None
    }
}

/// The hooks of a game that has none.
pub struct NoTestHooks;
impl TestHooks for NoTestHooks {}

/// A runner's report: its mod's results (results.json's shape), its JUnit XML, and the counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The mod's results as JSON.
    pub json: String,
    /// Its JUnit XML.
    pub junit: String,
    /// Tests passed.
    pub passed: i32,
    /// Tests failed.
    pub failed: i32,
    /// Tests skipped.
    pub skipped: i32,
}

/// A runner's own state.
#[derive(Default)]
pub(crate) struct TestState {
    /// The text a test's name holds to run (a live run's), `None` every test.
    pub filter: Option<String>,
    /// Its report, once it gave one (once).
    pub report: Option<Report>,
    /// The game's hooks.
    pub hooks: Option<Rc<dyn TestHooks>>,
    /// A fake game's step listener (`native.onStep(fn)`): called by [`crate::QuickJsHost::tests_step`] after each
    /// frame and each start the fake game made.
    pub step: Option<Val>,
}

/// Whether a file's name is a test file's.
#[must_use]
pub fn is_test_file(n: &str) -> bool {
    [".test.ts", ".test.mts", ".test.tsx", ".test.js", ".test.mjs"].iter().any(|e| n.len() > e.len() && n.ends_with(e))
}

/// The test files of `root`'s `test/` (four folders deep at most, no hidden one, no symlink, no `node_modules`), as paths
/// under `root`, sorted.
#[must_use]
pub fn find_tests(root: &Path) -> Vec<String> {
    fn walk(root: &Path, rel: &str, out: &mut Vec<String>, depth: usize) {
        let Ok(rd) = std::fs::read_dir(root.join(rel)) else { return };
        for e in rd.flatten() {
            let Ok(name) = e.file_name().into_string() else { continue };
            let Ok(ft) = e.file_type() else { continue };
            if name.starts_with('.') || ft.is_symlink() || out.len() >= TEST_FILES {
                continue;
            }
            let sub = format!("{rel}/{name}");
            if ft.is_dir() && depth < 4 && name != "node_modules" {
                walk(root, &sub, out, depth + 1);
            } else if ft.is_file() && is_test_file(&name) {
                out.push(sub);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "test", &mut out, 0);
    out.sort();
    out
}

/// The runner's entry: `claysong/testing`'s run() over every test file, with the API's modules it drives the game with.
#[must_use]
pub fn entry_source(files: &[String]) -> String {
    const MODS: [&str; 9] = ["game", "player", "input", "items", "actors", "mods", "camera", "world", "rules"];
    let q = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let mut s = String::from("import run from \"claysong/testing\";\nimport * as claysong from \"claysong\";\n");
    for m in MODS {
        s.push_str(&format!("import {m} from \"claysong/{m}\";\n"));
    }
    for (i, f) in files.iter().enumerate() {
        s.push_str(&format!("import * as t{i} from {};\n", q(&format!("./{f}"))));
    }
    s.push_str("run([");
    for (i, f) in files.iter().enumerate() {
        s.push_str(&format!("{}[{}, t{i}]", if i > 0 { ", " } else { "" }, q(f)));
    }
    s.push_str("], { claysong");
    for m in MODS {
        s.push_str(&format!(", {m}"));
    }
    s.push_str(" });\n");
    s
}

type Native = fn(&ModState, &[Val]) -> JsResult<Val>;

fn native_fn(m: &ModState, native: &Val, name: &str, length: i32, f: Native) -> JsResult<()> {
    let w = m.weak();
    let func = m.cx.new_function(name, length, move |cx, _this, args| match w.upgrade() {
        Some(m) => f(&m, args),
        None => Err(cx.throw_internal("the mod is gone")),
    })?;
    m.cx.define(native, name, func, JS_PROP_ENUMERABLE)
}

fn hooks(m: &ModState) -> Option<Rc<dyn TestHooks>> {
    m.testing.borrow().hooks.clone()
}

fn n_mod(m: &ModState, _: &[Val]) -> JsResult<Val> {
    let id = m.id.as_str();
    m.cx.string(id.strip_prefix("tests:").unwrap_or(id))
}

fn n_save(m: &ModState, _: &[Val]) -> JsResult<Val> {
    match host_sys::paths::switch("HOS_MOD_TESTS_SAVE").filter(|s| !s.is_empty()) {
        Some(s) => m.cx.string(&s),
        None => Ok(m.cx.null()),
    }
}

fn n_destinations(m: &ModState, _: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let a = cx.new_array()?;
    if let Some(h) = hooks(m) {
        let mut i = 0;
        while let Some((child, adult)) = h.destination(i) {
            let d = cx.new_array()?;
            cx.set_index(
                &d,
                0,
                match child {
                    Some(c) => cx.string(&c)?,
                    None => cx.null(),
                },
            )?;
            cx.set_index(
                &d,
                1,
                match adult {
                    Some(c) => cx.string(&c)?,
                    None => cx.null(),
                },
            )?;
            cx.set_index(&a, u32::try_from(i).unwrap_or(u32::MAX), d)?;
            i += 1;
        }
    }
    Ok(a)
}

fn n_teleport(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let i = m.cx.to_i32(args.first().unwrap_or(&m.cx.undefined()))?;
    Ok(m.cx.int32(hooks(m).map_or(0, |h| h.teleport(i))))
}

fn n_age(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let Some(a) = args.first() else { return Ok(m.cx.int32(0)) };
    let adult = m.cx.to_bool(a)?;
    Ok(m.cx.int32(hooks(m).map_or(0, |h| h.age(adult))))
}

fn n_result(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let t = cx.to_i32(args.first().unwrap_or(&cx.undefined()))?;
    let (r, why, map) = hooks(m).map_or((-2, String::new(), String::new()), |h| h.result(t));
    let a = cx.new_array()?;
    cx.set_index(&a, 0, cx.int32(r))?;
    cx.set_index(&a, 1, cx.string(&why)?)?;
    cx.set_index(&a, 2, cx.string(&map)?)?;
    Ok(a)
}

fn n_faults(m: &ModState, _: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let a = cx.new_array()?;
    cx.set_index(&a, 0, cx.uint32(m.faults_total.get()))?;
    let last = m.last_error.borrow().clone();
    cx.set_index(&a, 1, cx.string(&last)?)?;
    Ok(a)
}

fn n_say(m: &ModState, args: &[Val]) -> JsResult<Val> {
    if let Some(a) = args.first() {
        host_sys::log::info(&m.cx.to_string_lossy(a)?);
    }
    Ok(m.cx.undefined())
}

fn n_filter(m: &ModState, _: &[Val]) -> JsResult<Val> {
    let f = m.testing.borrow().filter.clone();
    match f {
        Some(f) => m.cx.string(&f),
        None => Ok(m.cx.null()),
    }
}

fn n_report(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    // (once, by the runner)
    if args.len() < 2 || m.testing.borrow().report.is_some() {
        return Ok(cx.undefined());
    }
    let n = |i: usize| -> JsResult<i32> { args.get(i).map_or(Ok(0), |a| cx.to_i32(a)) };
    let report = Report {
        json: cx.to_string_lossy(&args[0])?,
        junit: cx.to_string_lossy(&args[1])?,
        passed: n(2)?,
        failed: n(3)?,
        skipped: n(4)?,
    };
    let id = m.id.as_str();
    let line = format!(
        "mod tests: {}: {} passed, {} failed, {} skipped",
        id.strip_prefix("tests:").unwrap_or(id),
        report.passed,
        report.failed,
        report.skipped
    );
    if report.failed > 0 {
        host_sys::log::warn(&line);
    } else {
        host_sys::log::info(&line);
    }
    m.testing.borrow_mut().report = Some(report);
    Ok(cx.undefined())
}

fn n_fake(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let op = match args.first() {
        Some(a) => cx.to_string_lossy(a)?,
        None => String::new(),
    };
    let json = match args.get(1) {
        Some(a) if !cx.is_undefined(a) => cx.to_string_lossy(a)?,
        _ => String::from("null"),
    };
    let Some(h) = hooks(m) else { return Err(cx.throw_internal("no fake game")) };
    let r = m.shared.full.with(|s| m.shared.main.with(|main| h.fake_call(s, main, &op, &json)));
    // (a failure is its text after a `!`, which no JSON starts with: the fake game's source throws it as its own)
    match r {
        Ok(text) => cx.string(&text),
        Err(why) => cx.string(&format!("!{why}")),
    }
}

/// `native.setup(fn)`: `fn` called with the runner's setup grants ([`RUNNER_GRANTS`]) beside the mod's, as they were
/// after (a throw too); its result. The runner's setup API calls the game through it; a test's own code never does.
fn n_setup(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let cx = &m.cx;
    let Some(f) = args.first().filter(|f| cx.is_function(f)) else {
        return Err(cx.throw_type("setup(fn): a function"));
    };
    let set =
        |on: bool| m.shared.full.with(|s| s.is_some_and(|s| s.perms.borrow_mut().runner_setup(m.id.as_str(), on)));
    let before = set(true);
    let r = cx.call(f, &cx.undefined(), &[]);
    set(before);
    r
}

fn n_on_step(m: &ModState, args: &[Val]) -> JsResult<Val> {
    let f = args.first().filter(|f| m.cx.is_function(f)).cloned();
    m.testing.borrow_mut().step = f;
    Ok(m.cx.undefined())
}

fn n_only(m: &ModState, _: &[Val]) -> JsResult<Val> {
    match hooks(m).and_then(|h| h.only()) {
        Some(k) => Ok(m.cx.uint32(u32::try_from(k).unwrap_or(u32::MAX))),
        None => Ok(m.cx.null()),
    }
}

/// `claysong/testing`, for a runner alone: the runner's `run` over its native part.
pub(crate) fn module(m: &ModState) -> JsResult<ModuleDef> {
    let cx = &m.cx;
    if !m.tests.get() {
        return Err(cx.throw_reference("import \"claysong/testing\": the test runner's module (the game's test mode)"));
    }
    let null = cx.null();
    let native = cx.new_object_proto(&null)?;
    let fns: [(&str, i32, Native); 11] = [
        ("mod", 0, n_mod),
        ("setup", 1, n_setup),
        ("save", 0, n_save),
        ("destinations", 0, n_destinations),
        ("teleport", 1, n_teleport),
        ("age", 1, n_age),
        ("result", 1, n_result),
        ("faults", 0, n_faults),
        ("say", 1, n_say),
        ("report", 5, n_report),
        ("filter", 0, n_filter),
    ];
    for (name, length, f) in fns {
        native_fn(m, &native, name, length, f)?;
    }
    // (a fake game's: its calls, its step and the one test, and its members of `game`, made of its own source)
    let fake = hooks(m).and_then(|h| h.fake_source().map(str::to_owned));
    if let Some(src) = fake {
        let fns: [(&str, i32, Native); 3] = [("fake", 2, n_fake), ("onStep", 1, n_on_step), ("only", 0, n_only)];
        for (name, length, f) in fns {
            native_fn(m, &native, name, length, f)?;
        }
        let make = cx.eval_global(&src, "<claysong/testing fake game>", true)?;
        if !cx.is_function(&make) {
            return Err(cx.throw_internal("the fake game's source is not a function"));
        }
        let members = cx.call(&make, &cx.undefined(), std::slice::from_ref(&native))?;
        cx.define(&native, "fakeGame", members, JS_PROP_ENUMERABLE)?;
    }
    let f = cx.eval_global(RUNNER_JS, "<claysong/testing>", true)?;
    if !cx.is_function(&f) {
        return Err(cx.throw_internal("claysong/testing could not be made"));
    }
    let lib = cx.call(&f, &cx.undefined(), &[native])?;
    let run = cx.get(&lib, "run")?;
    cx.new_module("claysong/testing", ModuleKind::Default, run, &[])
}

/// A batch run's results (`--mod-tests`): each mod's as its runner reported it, or one error for a mod none of whose
/// tests ran, in the order the mods were tested; and the counts over them all.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Batch {
    /// Each mod's results: its `results.json` object and its JUnit `<testsuite>`.
    mods: Vec<(String, String)>,
    passed: i64,
    failed: i64,
    skipped: i64,
}

/// A batch run's end: its exit code, and the two reports' texts to write (`junit.xml` first, then `results.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// 0 every test passed, 1 one failed, 2 the run did not finish (its reports must still be written whole, or it
    /// is 2 too).
    pub exit: i32,
    /// `results.json`: `{"where":"game","passed","failed","skipped","exit","error"?,"mods":[...]}`.
    pub results: String,
    /// `junit.xml`: one `<testsuites>` of every mod's `<testsuite>`.
    pub junit: String,
}

/// Text as XML's attribute or text holds it (a control character but a line break or a tab is `?`).
fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' | '\t' => out.push(c),
            c if u32::from(c) < 0x20 => out.push('?'),
            c => out.push(c),
        }
    }
    out
}

fn json_text(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

impl Batch {
    /// A mod's runner's report kept: its counts go into the run's.
    pub fn keep(&mut self, r: &Report) {
        self.passed += i64::from(r.passed);
        self.failed += i64::from(r.failed);
        self.skipped += i64::from(r.skipped);
        self.mods.push((r.json.clone(), r.junit.clone()));
    }

    /// A mod none of whose tests ran (it did not start, it has none, its runner stopped): one error, `what` naming
    /// where (`(the start)`, `(the tests)`, `(the runner)`, `(the run)`), `why` why. Said in the log.
    pub fn keep_error(&mut self, id: &str, what: &str, why: &str) {
        let json = format!(
            "{{\"mod\":{},\"where\":\"game\",\"error\":{},\"tests\":[],\"passed\":0,\"failed\":1,\"skipped\":0}}",
            json_text(id),
            json_text(why)
        );
        let junit = format!(
            "  <testsuite name=\"{id}\" tests=\"1\" failures=\"0\" errors=\"1\" skipped=\"0\">\n    <testcase classname=\"{id}\" \
             name=\"{what}\"><error message=\"{why}\"/></testcase>\n  </testsuite>",
            id = xml(id),
            what = xml(what),
            why = xml(why)
        );
        self.failed += 1;
        self.mods.push((json, junit));
        host_sys::log::warn(&format!("mod tests: {id}: {why}"));
    }

    /// The tests passed, failed and skipped so far, over every mod.
    #[must_use]
    pub fn counts(&self) -> (i64, i64, i64) {
        (self.passed, self.failed, self.skipped)
    }

    /// How many mods' results are kept.
    #[must_use]
    pub fn kept(&self) -> usize {
        self.mods.len()
    }

    /// The run's end (`why`: it did not finish, and why): its exit code and its reports.
    #[must_use]
    pub fn finish(&self, why: Option<&str>) -> Finished {
        let exit = if why.is_some() {
            EXIT_UNFINISHED
        } else if self.failed > 0 {
            EXIT_FAILED
        } else if self.passed + self.skipped > 0 {
            EXIT_PASSED
        } else {
            EXIT_UNFINISHED
        };
        let error = why.map_or(String::new(), |w| format!("\"error\":{},", json_text(w)));
        let mods: Vec<&str> = self.mods.iter().map(|(j, _)| j.as_str()).collect();
        let results = format!(
            "{{\"where\":\"game\",\"passed\":{},\"failed\":{},\"skipped\":{},\"exit\":{exit},{error}\"mods\":[{}]}}\n",
            self.passed,
            self.failed,
            self.skipped,
            mods.join(",")
        );
        let mut junit = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"claysong mod tests (the game)\" tests=\"{}\" \
             failures=\"{}\">\n",
            self.passed + self.failed + self.skipped,
            self.failed
        );
        for (_, x) in &self.mods {
            junit.push_str(x);
            junit.push('\n');
        }
        junit.push_str("</testsuites>\n");
        Finished { exit, results, junit }
    }
}

/// A live run's results in `results.json`'s shape, of one mod.
#[must_use]
pub fn live_results(report: &Report, filter: Option<&str>) -> String {
    let exit = if report.failed > 0 {
        1
    } else if report.passed + report.skipped > 0 {
        0
    } else {
        2
    };
    let filter =
        filter.map_or(String::new(), |f| format!("\"filter\":{},", serde_json::to_string(f).unwrap_or_default()));
    format!(
        "{{\"where\":\"game\",\"live\":true,\"passed\":{},\"failed\":{},\"skipped\":{},\"exit\":{exit},{filter}\"mods\":[{}]}}",
        report.passed, report.failed, report.skipped, report.json
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_imports_every_test_file_and_runs_them() {
        let e = entry_source(&["test/a.test.ts".into(), "test/b.test.js".into()]);
        assert!(e.starts_with("import run from \"claysong/testing\";\n"));
        assert!(e.contains("import * as t0 from \"./test/a.test.ts\";\n"));
        assert!(e.contains("run([[\"test/a.test.ts\", t0], [\"test/b.test.js\", t1]], { claysong, game,"));
        assert!(is_test_file("x.test.mts") && !is_test_file("x.ts") && !is_test_file(".test.ts"));
    }

    #[test]
    fn a_batch_keeps_each_mods_results_and_exits_by_them() {
        let pass = Report {
            json: "{\"mod\":\"a/x\"}".into(),
            junit: "  <testsuite name=\"a/x\"/>".into(),
            passed: 2,
            failed: 0,
            skipped: 1,
        };
        let mut b = Batch::default();
        assert_eq!(b.finish(None).exit, EXIT_UNFINISHED, "no test at all");
        b.keep(&pass);
        let f = b.finish(None);
        assert_eq!(f.exit, EXIT_PASSED);
        assert_eq!(
            f.results,
            "{\"where\":\"game\",\"passed\":2,\"failed\":0,\"skipped\":1,\"exit\":0,\"mods\":[{\"mod\":\"a/x\"}]}\n"
        );
        b.keep_error("b/<y>", "(the start)", "the mod did not start: \"no\" & why");
        let f = b.finish(None);
        assert_eq!((f.exit, b.kept()), (EXIT_FAILED, 2));
        assert!(f.results.contains(
            ",{\"mod\":\"b/<y>\",\"where\":\"game\",\"error\":\"the mod did not start: \\\"no\\\" & why\",\"tests\":[]"
        ));
        let late = b.finish(Some("the run took over 3600 s (HOS_MOD_TESTS_TIMEOUT)"));
        assert_eq!(late.exit, EXIT_UNFINISHED, "a run that did not finish, whatever its counts");
        assert!(late.results.contains("\"exit\":2,\"error\":\"the run took over 3600 s"));
    }

    #[test]
    fn junit_xml_is_one_testsuites_of_each_mods_testsuite() {
        let mut b = Batch::default();
        b.keep(&Report {
            json: "{}".into(),
            junit: "  <testsuite name=\"a/x\" tests=\"1\"/>".into(),
            passed: 1,
            failed: 0,
            skipped: 0,
        });
        b.keep_error("b/y", "(the tests)", "no test files <here>\u{1}");
        let x = b.finish(None).junit;
        assert_eq!(
            x,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <testsuites name=\"claysong mod tests (the game)\" tests=\"2\" failures=\"1\">\n\
             \x20 <testsuite name=\"a/x\" tests=\"1\"/>\n\
             \x20 <testsuite name=\"b/y\" tests=\"1\" failures=\"0\" errors=\"1\" skipped=\"0\">\n\
             \x20   <testcase classname=\"b/y\" name=\"(the tests)\"><error message=\"no test files &lt;here&gt;?\"/></testcase>\n\
             \x20 </testsuite>\n\
             </testsuites>\n"
        );
    }

    #[test]
    fn a_live_runs_exit_is_one_on_a_failure_and_two_with_no_test() {
        let r = Report { json: "{}".into(), junit: String::new(), passed: 1, failed: 0, skipped: 0 };
        assert!(live_results(&r, Some("x")).contains("\"exit\":0,\"filter\":\"x\",\"mods\":[{}]"));
        let r = Report { failed: 1, ..r };
        assert!(live_results(&r, None).contains("\"exit\":1,\"mods\""));
        let r = Report { passed: 0, failed: 0, ..r };
        assert!(live_results(&r, None).contains("\"exit\":2"));
    }
}
