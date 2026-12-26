//! `mod serve`: the mod operations over stdin and stdout, for a launcher that keeps one builder open
//! (docs/dev/reference/mod-ops.md). The same JSON lines as the builder's channel, the same dispatcher
//! ([`crate::modhook::perform`]); only the transport differs, and the caller is the player's ([`Caller::Cli`]).
//!
//! - A request `{"id": N, "op": "...", "args": {...}}` is answered `{"id": N, "ok": true, "result": ...}` or
//!   `{"id": N, "ok": false, "code": "...", "text": "..."}`; its events go out as they come (`{"event": ...}`).
//! - Requests run one at a time, in the order they came; up to [`PENDING_MAX`] wait (running included), and one more
//!   is answered `busy` at once.
//! - `cancel` `{id}` is answered at once: the request's cancel flag set (`{"cancelled": true}`), or `false` when no
//!   such request is pending. A request still waiting then answers `cancelled` without running.
//! - A line over [`LINE_MAX`] bytes closes the transport: nothing more is read, what is pending is cancelled, and the
//!   command fails. At the end of stdin what is pending still runs, and the command ends when it has answered it (a
//!   launcher that wants it stopped sends `cancel` first).
//! - A line that is not a request (not JSON, no `id`, no `op`) is answered `bad_args` with its id when it has one,
//!   else `null`.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::modhook::{self, Request};
use crate::ops::{Caller, Event, OpError};
use crate::out::Out;

/// The longest line read (bytes, its newline not counted).
pub(crate) const LINE_MAX: usize = 1 << 20;
/// The most requests pending at once (the one running included).
pub(crate) const PENDING_MAX: usize = 32;

/// Runs `mod serve` on the process's stdin and stdout.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, _out: &mut Out) -> Result<()> {
    Args::parse("serve", args, &[], &[])?.at_most("serve", 0)?;
    serve_on(std::io::BufReader::new(std::io::stdin()), std::io::stdout(), cx)
}

/// The requests pending, by id: each one's cancel flag.
type Pending = Mutex<HashMap<u64, Arc<AtomicBool>>>;

/// Serves the requests read from `input`, answering on `output`, until `input` ends (or a line is too long).
pub(crate) fn serve_on<R, W>(input: R, output: W, cx: &BuilderCx<'_>) -> Result<()>
where
    R: BufRead + Send,
    W: Write + Send,
{
    let output = Mutex::new(output);
    let send = |v: &Value| {
        let mut w = output.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = writeln!(w, "{v}");
        let _ = w.flush();
    };
    let pending: Pending = Mutex::default();
    let (tx, rx) = mpsc::channel::<Request>();
    let closed = std::thread::scope(|s| {
        // (the reader owns the sender: the worker's loop below ends when the reader does)
        let (pending, send) = (&pending, &send);
        let reader = s.spawn(move || read_requests(input, &tx, pending, send));
        for req in rx {
            let events = |e: Event| send(&event_json(&e));
            let answer = modhook::parse(&req).and_then(|op| modhook::perform(Caller::Cli, &req, op, cx, &events));
            lock(pending).remove(&req.id);
            send(&answer_json(req.id, answer));
        }
        reader.join().unwrap_or(Some("the reader stopped"))
    });
    match closed {
        None => Ok(()),
        Some(why) => Err(Error::Failed(format!("mod serve: {why}: the transport is closed"))),
    }
}

fn lock(p: &Pending) -> std::sync::MutexGuard<'_, HashMap<u64, Arc<AtomicBool>>> {
    p.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reads requests until the end of `input`: `None`, or why the transport closed (then every pending request is
/// cancelled).
fn read_requests<R: BufRead>(
    mut input: R,
    tx: &mpsc::Sender<Request>,
    pending: &Pending,
    send: &(dyn Fn(&Value) + Sync),
) -> Option<&'static str> {
    let mut why = None;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let limit = u64::try_from(LINE_MAX).unwrap_or(u64::MAX).saturating_add(1);
        match <&mut R as std::io::Read>::take(&mut input, limit).read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => {
                why = Some("stdin could not be read");
                break;
            }
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        if buf.len() > LINE_MAX {
            why = Some("a line over 1 MiB");
            break;
        }
        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Some(answer) = take_line(&buf, tx, pending) {
            send(&answer);
        }
    }
    if why.is_some() {
        for flag in lock(pending).values() {
            flag.store(true, Ordering::Relaxed);
        }
    }
    why
}

/// One line read: the request queued (`None`), or the answer to send at once.
fn take_line(line: &[u8], tx: &mpsc::Sender<Request>, pending: &Pending) -> Option<Value> {
    let v: Value = match serde_json::from_slice(line) {
        Ok(v) => v,
        Err(e) => return Some(answer_json_raw(Value::Null, Err(OpError::new("bad_args", format!("not JSON: {e}"))))),
    };
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    let (Some(n), Some(op)) = (id.as_u64(), v.get("op").and_then(Value::as_str)) else {
        let e = OpError::new("bad_args", "a request is {\"id\": <a whole number>, \"op\": \"...\", \"args\": {...}}");
        return Some(answer_json_raw(id, Err(e)));
    };
    let args = v.get("args").cloned().unwrap_or_else(|| json!({}));
    if op == "cancel" {
        let target = args.get("id").and_then(Value::as_u64);
        let found = target.and_then(|t| lock(pending).get(&t).cloned());
        if let Some(flag) = &found {
            flag.store(true, Ordering::Relaxed);
        }
        return Some(answer_json(n, Ok(json!({ "cancelled": found.is_some() }))));
    }
    let mut p = lock(pending);
    if p.contains_key(&n) {
        return Some(answer_json(n, Err(OpError::new("bad_args", format!("request {n} is pending already")))));
    }
    if p.len() >= PENDING_MAX {
        return Some(answer_json(n, Err(OpError::new("busy", format!("{PENDING_MAX} requests are pending")))));
    }
    let req = Request::new(n, op, args);
    p.insert(n, Arc::clone(&req.cancelled));
    drop(p);
    // (the worker is gone only when the command ends)
    let _ = tx.send(req);
    None
}

fn answer_json(id: u64, answer: std::result::Result<Value, OpError>) -> Value {
    answer_json_raw(Value::from(id), answer)
}

fn answer_json_raw(id: Value, answer: std::result::Result<Value, OpError>) -> Value {
    match answer {
        Ok(result) => json!({ "id": id, "ok": true, "result": result }),
        Err(e) => json!({ "id": id, "ok": false, "code": e.code, "text": e.text }),
    }
}

fn event_json(e: &Event) -> Value {
    serde_json::to_value(e).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Captured, FakeBuilder, Scratch};

    fn lines(text: &str) -> Vec<Value> {
        text.lines().map(|l| serde_json::from_str(l).expect("a JSON line")).collect()
    }

    fn answer(out: &[Value], id: u64) -> &Value {
        out.iter().find(|v| v["id"] == id && v.get("ok").is_some()).expect("an answer")
    }

    #[test]
    fn requests_are_answered_with_their_events() {
        let s = Scratch::new("serve-run");
        s.write("mods/a/mod.toml", crate::testing::toml_of(r#"{"id": "me/a", "name": "A", "version": "1.0.0"}"#));
        s.write("profile.json", r#"{"mods": [{"id": "me/a", "path": "mods/a", "on": true}]}"#);
        let mut b = FakeBuilder::new("serve-run");
        b.profile_dir = Some(s.path().to_path_buf());
        let input = concat!(
            r#"{"id": 1, "op": "set_mods", "args": {"mods": [{"id": "me/a", "on": false}]}}"#,
            "\n\n",
            r#"{"id": 2, "op": "net", "args": {}}"#,
            "\n",
            r#"{"id": 3, "op": "cancel", "args": {"id": 99}}"#,
            "\n",
            "not json\n",
            r#"{"op": "set_mods"}"#,
            "\n",
        );
        let sink = Captured::default();
        b.with(|cx| serve_on(std::io::Cursor::new(input), sink.clone(), cx)).unwrap();
        let out = lines(&sink.text());
        assert_eq!(answer(&out, 1)["result"], json!([{"id": "me/a", "on": false, "path": "mods/a"}]));
        assert!(out.iter().any(|v| v["event"] == "profile_changed"));
        assert!(out.iter().any(|v| v["event"] == "done" && v["id"] == 1));
        assert_eq!(answer(&out, 2)["code"], "unknown_op");
        assert_eq!(answer(&out, 3)["result"], json!({"cancelled": false}));
        let bad: Vec<&Value> = out.iter().filter(|v| v["id"].is_null() && v["ok"] == false).collect();
        assert_eq!(bad.len(), 2, "{out:?}");
        assert!(bad.iter().all(|v| v["code"] == "bad_args"));
    }

    #[test]
    fn a_line_too_long_closes_the_transport() {
        let b = FakeBuilder::new("serve-long");
        let mut input = String::from("{\"id\": 1, \"op\": \"net\", \"args\": {}}\n");
        input.push_str(&"x".repeat(LINE_MAX + 1));
        input.push_str("\n{\"id\": 2, \"op\": \"net\", \"args\": {}}\n");
        let sink = Captured::default();
        let r = b.with(|cx| serve_on(std::io::Cursor::new(input), sink.clone(), cx));
        assert!(matches!(r, Err(Error::Failed(_))));
        let out = lines(&sink.text());
        assert_eq!(answer(&out, 1)["code"], "unknown_op", "what came before is answered");
        assert!(!out.iter().any(|v| v["id"] == 2), "nothing after is read");
    }

    #[test]
    fn the_pending_cap_duplicates_and_cancel() {
        let pending: Pending = Mutex::default();
        let (tx, rx) = mpsc::channel();
        let line = |id: u64| format!("{{\"id\": {id}, \"op\": \"sources\", \"args\": {{}}}}");
        for id in 0..PENDING_MAX as u64 {
            assert_eq!(take_line(line(id).as_bytes(), &tx, &pending), None);
        }
        let busy = take_line(line(1000).as_bytes(), &tx, &pending).unwrap();
        assert_eq!(busy["code"], "busy");
        let dup = take_line(line(0).as_bytes(), &tx, &pending).unwrap();
        assert_eq!(dup["code"], "bad_args");
        let c = take_line(br#"{"id": 5000, "op": "cancel", "args": {"id": 4}}"#, &tx, &pending).unwrap();
        assert_eq!(c["result"]["cancelled"], true);
        let queued: Vec<Request> = rx.try_iter().collect();
        assert_eq!(queued.len(), PENDING_MAX);
        assert!(queued[4].is_cancelled() && !queued[3].is_cancelled());
    }
}
