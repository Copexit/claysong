//! A client of the running game's control bridge (docs/dev/reference/control-bridge.md): one JSON request a line, its
//! reply matched by `id`, subscription events kept aside. A Unix socket on Linux, a named pipe on Windows.
//!
//! Where the builder listens for the game: `--socket ADDR` when a command is given one, else `HOS_CONTROL` in this shell, else the
//! address `mod run` starts the game with ([`dev_address`]), one per profile, so the commands find the game `mod run`
//! started without being told.
//!
//! The bridge's refusals keep their code (`refused`, `busy`, `timeout`...) as the command's error code
//! (`--output json`'s `error.code`); a client's own failure is `no_game` (nothing answers), `closed` (the game went)
//! or `timeout`.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::ops::OpError;

/// The longest line read from the game: far more than any reply (its own unread-replies limit is 8 MB).
const LINE_MAX: u64 = 16 << 20;

/// The address `mod run` gives the game (`HOS_CONTROL`) for the profile in `cx` (else its cache): on Linux a socket
/// in a private folder of `XDG_RUNTIME_DIR` (else of the cache folder), on Windows a pipe. Named after the profile's
/// folder, so two profiles' games never share one.
#[must_use]
pub fn dev_address(cx: &BuilderCx<'_>) -> PathBuf {
    let of = cx.profile_dir.as_deref().unwrap_or(&cx.cache_dir);
    let whole = std::path::absolute(of).unwrap_or_else(|_| of.to_path_buf());
    let tag = mods_stamp::hex(&mods_stamp::sha256(whole.as_os_str().as_encoded_bytes()));
    let name = format!("claysong-mod-{}", &tag[..10]);
    if cfg!(windows) {
        return PathBuf::from(format!(r"\\.\pipe\{name}"));
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| cx.cache_dir.join("run"), PathBuf::from);
    base.join(name).join("control.sock")
}

/// The folder [`dev_address`]'s socket is in, made private (0700) as the bridge wants it: nothing on Windows.
pub fn make_private_folder(address: &Path) -> Result<()> {
    #[cfg(unix)]
    if let Some(dir) = address.parent() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| Error::io(dir, e))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| Error::io(dir, e))?;
    }
    #[cfg(not(unix))]
    let _ = address;
    Ok(())
}

/// The address a command talks to: `given` (its `--socket`), else `HOS_CONTROL`, else [`dev_address`]. A bare pipe
/// name gets `\\.\pipe\` on Windows, as the game gives it.
#[must_use]
pub fn address(given: Option<&str>, cx: &BuilderCx<'_>) -> PathBuf {
    let named = given.map(str::to_owned).or_else(|| std::env::var("HOS_CONTROL").ok()).filter(|s| !s.is_empty());
    match named {
        Some(s) if cfg!(windows) && !s.starts_with(r"\\") => PathBuf::from(format!(r"\\.\pipe\{s}")),
        Some(s) => PathBuf::from(s),
        None => dev_address(cx),
    }
}

/// A failure of the client or a refusal of the bridge, with its code.
pub(crate) fn failure(code: &str, message: impl Into<String>) -> Error {
    Error::Op(OpError::new(code, message))
}

/// What the reader thread hands back: a line, the end of the connection, or an error.
type Line = std::io::Result<Option<String>>;

/// A connection to the bridge.
pub struct Bridge {
    address: PathBuf,
    writer: Box<dyn Write + Send>,
    /// Asks the reader thread for one more line (it reads only when asked: a Windows pipe opened for synchronous I/O
    /// serializes a write behind a read in progress).
    want: Sender<()>,
    lines: Receiver<Line>,
    /// A line asked for and not received yet.
    asked: bool,
    next: u64,
    events: VecDeque<Value>,
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge").field("address", &self.address).field("next", &self.next).finish_non_exhaustive()
    }
}

impl Bridge {
    /// Connects to the game at `address`: `no_game` when nothing answers there.
    pub fn connect(address: &Path) -> Result<Self> {
        let (reader, writer) = open(address).map_err(|e| {
            failure(
                "no_game",
                format!("no game answers on {} ({e}): mod run starts one, or give --socket", address.display()),
            )
        })?;
        Ok(Self::over(address, reader, writer))
    }

    /// A connection over a reader and a writer already open.
    fn over(address: &Path, reader: Box<dyn Read + Send>, writer: Box<dyn Write + Send>) -> Self {
        let (want, asks) = mpsc::channel::<()>();
        let (give, lines) = mpsc::channel::<Line>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            while asks.recv().is_ok() {
                let mut line = Vec::new();
                let got = (&mut reader)
                    .take(LINE_MAX)
                    .read_until(b'\n', &mut line)
                    .map(|n| (n > 0).then(|| String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_owned()));
                let end = !matches!(got, Ok(Some(_)));
                if give.send(got).is_err() || end {
                    break;
                }
            }
        });
        Self { address: address.to_path_buf(), writer, want, lines, asked: false, next: 1, events: VecDeque::new() }
    }

    /// Where it is connected.
    #[must_use]
    pub fn address(&self) -> &Path {
        &self.address
    }

    /// The next line within `left`: `Ok(None)` when none came in time.
    fn line(&mut self, left: Duration) -> Result<Option<String>> {
        if !self.asked {
            if self.want.send(()).is_err() {
                return Err(failure("closed", "the game closed the connection"));
            }
            self.asked = true;
        }
        match self.lines.recv_timeout(left) {
            Ok(Ok(Some(l))) => {
                self.asked = false;
                Ok(Some(l))
            }
            Ok(Ok(None)) | Err(RecvTimeoutError::Disconnected) => {
                Err(failure("closed", "the game closed the connection"))
            }
            Ok(Err(e)) => Err(failure("closed", format!("the connection failed: {e}"))),
            Err(RecvTimeoutError::Timeout) => Ok(None),
        }
    }

    /// Sends `{"cmd": cmd, ...args}` and waits up to `wait` for its reply: the reply (`ok` true), or the bridge's
    /// refusal as an error of its code.
    pub fn request(&mut self, cmd: &str, args: Value, wait: Duration) -> Result<Value> {
        let id = self.next;
        self.next += 1;
        let mut req = match args {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        req.insert("id".into(), json!(id));
        req.insert("cmd".into(), json!(cmd));
        let mut text = Value::Object(req).to_string();
        text.push('\n');
        self.writer
            .write_all(text.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| failure("closed", format!("the connection failed: {e}")))?;
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(failure("timeout", format!("the game did not answer {cmd} in {} s", wait.as_secs())));
            }
            let Some(line) = self.line(left)? else { continue };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
            if msg.get("ok").is_none() && msg.get("event").is_some() {
                self.events.push_back(msg);
                continue;
            }
            if msg.get("id") != Some(&json!(id)) {
                continue;
            }
            if msg["ok"] == true {
                return Ok(msg);
            }
            let code = msg["error"].as_str().unwrap_or("failed").to_owned();
            let text = msg["message"].as_str().map_or_else(|| format!("{cmd} was refused ({code})"), str::to_owned);
            return Err(failure(&code, text));
        }
    }

    /// The next subscription event within `wait`: `None` when none came.
    pub fn event(&mut self, wait: Duration) -> Result<Option<Value>> {
        if let Some(e) = self.events.pop_front() {
            return Ok(Some(e));
        }
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let Some(line) = self.line(left)? else { return Ok(None) };
            if let Ok(msg) = serde_json::from_str::<Value>(&line)
                && msg.get("ok").is_none()
                && msg.get("event").is_some()
            {
                return Ok(Some(msg));
            }
        }
    }

    /// A job of the game's mod commands (`mod_restart`, `mod_test`, `mod_eval`): asked, then its ticket polled with
    /// `mod_job` every `every` until it is done or `wait` passed (then let go with `mod_drop`, `timeout`).
    pub fn job(&mut self, cmd: &str, args: Value, wait: Duration, every: Duration) -> Result<Value> {
        let short = Duration::from_secs(10);
        let asked = self.request(cmd, args, short)?;
        let Some(ticket) = asked["ticket"].as_i64() else {
            return Err(failure("failed", format!("the game answered {cmd} without a ticket")));
        };
        let until = Instant::now() + wait;
        loop {
            let r = self.request("mod_job", json!({ "ticket": ticket }), short)?;
            if r["state"] == "done" {
                return Ok(r);
            }
            if Instant::now() >= until {
                let _ = self.request("mod_drop", json!({ "ticket": ticket }), short);
                return Err(failure("timeout", format!("{cmd} did not finish in {} s: let go", wait.as_secs())));
            }
            std::thread::sleep(every);
        }
    }
}

/// The connection's two halves.
type Halves = (Box<dyn Read + Send>, Box<dyn Write + Send>);

#[cfg(unix)]
fn open(address: &Path) -> std::io::Result<Halves> {
    let s = std::os::unix::net::UnixStream::connect(address)?;
    Ok((Box::new(s.try_clone()?), Box::new(s)))
}

#[cfg(windows)]
fn open(address: &Path) -> std::io::Result<Halves> {
    // (ERROR_PIPE_BUSY: every instance taken for a moment; the bridge makes another)
    const PIPE_BUSY: i32 = 231;
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(address) {
            Ok(f) => return Ok((Box::new(f.try_clone()?), Box::new(f))),
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod fake {
    //! A fake bridge for the commands' tests: a Unix socket in a scratch folder, each request line answered by a
    //! handler with the lines to send back, every request kept.

    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    /// What the handler answers a request: the lines to send (replies, events), or `None` to close the connection.
    pub(crate) type Handler = dyn Fn(&Value) -> Option<Vec<Value>> + Send + Sync;

    /// A fake bridge serving on a socket until dropped.
    pub(crate) struct FakeBridge {
        pub(crate) path: PathBuf,
        pub(crate) requests: Arc<Mutex<Vec<Value>>>,
    }

    /// An `ok` reply to `req` with `fields`.
    pub(crate) fn ok(req: &Value, fields: Value) -> Value {
        let mut r = json!({ "id": req["id"], "ok": true, "frame": 100 });
        if let (Some(r), Value::Object(f)) = (r.as_object_mut(), fields) {
            r.extend(f);
        }
        r
    }

    /// A refusal of `req`.
    pub(crate) fn refused(req: &Value, code: &str, message: &str) -> Value {
        json!({ "id": req["id"], "ok": false, "frame": 100, "error": code, "message": message })
    }

    impl Drop for FakeBridge {
        fn drop(&mut self) {
            self.remove();
        }
    }

    impl FakeBridge {
        /// Serves with `handler`, one connection after another, on a socket named after `dir` in a short folder
        /// (`XDG_RUNTIME_DIR`, else the system's temp folder: a socket's path is at most 107 bytes, and the target
        /// folder's scratch can be longer). `dir` is where a test's files go (the shots).
        pub(crate) fn serve(dir: &Path, handler: Box<Handler>) -> Self {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let base = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = base.join(format!("modtool-test-{}-{n}.sock", std::process::id()));
            let _ = dir;
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).expect("bind the fake bridge");
            let requests: Arc<Mutex<Vec<Value>>> = Arc::default();
            let kept = Arc::clone(&requests);
            let handler: Arc<Handler> = Arc::from(handler);
            std::thread::spawn(move || {
                for conn in listener.incoming() {
                    let Ok(conn) = conn else { return };
                    let (kept, handler) = (Arc::clone(&kept), Arc::clone(&handler));
                    std::thread::spawn(move || {
                        let mut w = conn.try_clone().expect("clone");
                        for line in BufReader::new(conn).lines() {
                            let Ok(line) = line else { return };
                            let req: Value = serde_json::from_str(&line).expect("a request is JSON");
                            kept.lock().expect("lock").push(req.clone());
                            let Some(answer) = handler(&req) else { return };
                            for a in answer {
                                if writeln!(w, "{a}").is_err() {
                                    return;
                                }
                            }
                        }
                    });
                }
            });
            Self { path, requests }
        }

        /// The socket removed.
        pub(crate) fn remove(&self) {
            let _ = std::fs::remove_file(&self.path);
        }

        /// The requests' commands, in order.
        pub(crate) fn cmds(&self) -> Vec<String> {
            self.requests.lock().expect("lock").iter().map(|r| r["cmd"].as_str().unwrap_or("").to_owned()).collect()
        }

        /// The requests.
        pub(crate) fn requests(&self) -> Vec<Value> {
            self.requests.lock().expect("lock").clone()
        }

        /// The socket's path, as an argument.
        pub(crate) fn arg(&self) -> String {
            self.path.to_string_lossy().into_owned()
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::fake::{FakeBridge, ok, refused};
    use super::*;
    use crate::testing::{FakeBuilder, Scratch};

    #[test]
    fn a_reply_is_matched_by_its_id_past_events_and_others() {
        let s = Scratch::new("bridge-match");
        let fake = FakeBridge::serve(
            s.path(),
            Box::new(|req| {
                Some(vec![
                    json!({"event": "log", "sub": 1, "line": "hi"}),
                    json!({"id": 999, "ok": true, "frame": 1}),
                    ok(req, json!({"state": "play"})),
                ])
            }),
        );
        let mut b = Bridge::connect(&fake.path).expect("connect");
        let r = b.request("status", json!({}), Duration::from_secs(5)).expect("status");
        assert_eq!(r["state"], "play");
        assert_eq!(fake.requests()[0], json!({"id": 1, "cmd": "status"}));
        let e = b.event(Duration::from_millis(10)).expect("event").expect("one kept");
        assert_eq!(e["line"], "hi");
    }

    #[test]
    fn a_refusal_keeps_its_code_and_nothing_there_is_no_game() {
        let s = Scratch::new("bridge-refusal");
        let fake = FakeBridge::serve(s.path(), Box::new(|req| Some(vec![refused(req, "busy", "too many")])));
        let mut b = Bridge::connect(&fake.path).expect("connect");
        let e = b.request("press", json!({"buttons": "A"}), Duration::from_secs(5)).expect_err("refused");
        assert!(matches!(&e, Error::Op(o) if o.code == "busy"), "{e}");
        let e = Bridge::connect(&s.path().join("none.sock")).expect_err("no game");
        assert!(matches!(&e, Error::Op(o) if o.code == "no_game"), "{e}");
    }

    #[test]
    fn a_closed_connection_and_a_silent_game() {
        let s = Scratch::new("bridge-closed");
        let fake =
            FakeBridge::serve(s.path(), Box::new(|req| if req["cmd"] == "quit" { None } else { Some(Vec::new()) }));
        let mut b = Bridge::connect(&fake.path).expect("connect");
        let e = b.request("status", json!({}), Duration::from_millis(200)).expect_err("silent");
        assert!(matches!(&e, Error::Op(o) if o.code == "timeout"), "{e}");
        let mut b = Bridge::connect(&fake.path).expect("connect");
        let e = b.request("quit", json!({}), Duration::from_secs(5)).expect_err("closed");
        assert!(matches!(&e, Error::Op(o) if o.code == "closed"), "{e}");
    }

    #[test]
    fn a_job_is_polled_until_done_and_let_go_when_late() {
        let s = Scratch::new("bridge-job");
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let p = std::sync::Arc::clone(&polls);
        let fake = FakeBridge::serve(
            s.path(),
            Box::new(move |req| {
                Some(vec![match req["cmd"].as_str() {
                    Some("mod_eval") => ok(req, json!({"ticket": 7})),
                    Some("mod_job") if p.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 => {
                        ok(req, json!({"state": "waiting"}))
                    }
                    Some("mod_job") => ok(req, json!({"state": "done", "value": 2})),
                    _ => ok(req, json!({})),
                }])
            }),
        );
        let mut b = Bridge::connect(&fake.path).expect("connect");
        let r =
            b.job("mod_eval", json!({"mod": "a/b"}), Duration::from_secs(5), Duration::from_millis(1)).expect("done");
        assert_eq!(r["value"], 2);
        assert_eq!(fake.cmds(), ["mod_eval", "mod_job", "mod_job", "mod_job"]);
        polls.store(0, std::sync::atomic::Ordering::SeqCst);
        let e = b.job("mod_eval", json!({"mod": "a/b"}), Duration::ZERO, Duration::from_millis(1)).expect_err("late");
        assert!(matches!(&e, Error::Op(o) if o.code == "timeout"), "{e}");
        assert_eq!(fake.cmds().last().map(String::as_str), Some("mod_drop"));
    }

    #[test]
    fn the_dev_address_is_the_profiles_own() {
        let mut a = FakeBuilder::new("bridge-addr-a");
        a.profile_dir = Some(a.cache.path().join("one"));
        let mut b = FakeBuilder::new("bridge-addr-b");
        b.profile_dir = Some(b.cache.path().join("two"));
        let (x, y) = (a.with(dev_address), b.with(dev_address));
        assert_ne!(x, y);
        assert_eq!(x, a.with(dev_address));
        assert!(x.ends_with("control.sock"));
        assert_eq!(a.with(|cx| address(Some("/x/y.sock"), cx)), PathBuf::from("/x/y.sock"));
    }
}
