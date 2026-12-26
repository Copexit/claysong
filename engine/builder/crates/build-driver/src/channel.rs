//! The game's channel to its builder, the builder's side (docs/dev/reference/build.md, "The game's channel to its
//! builder"): JSON messages, each in `build_core::frame`'s `BUILDER_JSON` frames (a run of them past 16 KiB), over the
//! connection `build_core::channel` gives the game it starts.
//!
//! Everything the game sends may be forged (it runs mod code, some of it native), so the channel does only what typed ops
//! say, nothing generic (no fetching a URL, no adding a source), and never grants trust: the player does, in a window the
//! builder owns.
//!
//! ```text
//! game    {"id":1,"op":"hello","v":2,"stamp":"<the stamp of the builder that built it>"}   (another builder's: refused)
//! builder {"id":1,"ok":true,"result":{"v":2,"builder":"<stamp>","ops":["hello","profile",...],"start":{...}}}
//! game    {"id":2,"op":"profile","args":{}}
//! builder {"id":2,"ok":true,"result":{"dir":"...","name":"Ann",...}}
//! builder {"id":3,"ok":false,"code":"unknown_op","text":"..."}
//! builder {"event":"profile_changed"}
//! ```
//!
//! The built-in ops: `hello`, `profile`, `set_mods`, `restart`, `cancel`, and the broker's `open`,
//! `trust`, `perf_send`, `save_download` and `bug_report` ([`crate::game_ops`]), and `mods_watch` (the profile's `mods/` and
//! `profile.json` watched for the game: `mods_changed` events, [`crate::mods_watch`]), `net_channel` ([`crate::net`])
//! `reconnect` (the game's pads or files connection made again: Linux's slots,
//! build_core::sandbox_linux::reconnect) and `settings_write` (the
//! profile's settings file written for the game).
//! Every other op is the hook's
//! ([`crate::modhook::serve`], which also names them in `hello`'s `ops`). A request that is not one of those, or a name
//! that is none, is `unknown_op`. Rules: a message is at most [`LINE_MAX`] bytes (a longer one, or a frame that breaks
//! the framing's rules, closes the channel), at
//! most [`PENDING_MAX`] requests wait for an answer (more is `busy`), `cancel` stops a pending one by its id, the
//! first request is `hello`, whose answer's `start` is what the builder decided for this start
//! (build_core::channel::Start: the settings file, and the sandbox's user folder, notes, needs and confinement). When
//! `profile.json` has changed since the last thing said, a `profile_changed` event comes
//! before the next reply.

use crate::modhook::{BuilderCx, Confirmation, Output};
use build_core::frame;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// The protocol's version.
pub const VERSION: u64 = build_core::channel::VERSION;
/// The most bytes of a message (a request or a reply), all its frames' payloads.
pub const LINE_MAX: usize = frame::MESSAGE_MAX;
/// The most requests waiting for their answers at once.
pub const PENDING_MAX: usize = 16;
/// Whether a game's `hello` stamp (the builder that built it) is this builder's own: the same, and not empty (a game
/// with no stamp, or a builder with none, is nobody's: refused).
#[must_use]
pub fn stamp_matches(game: &str, builder: &str) -> bool {
    !game.is_empty() && game == builder
}

/// The ops the builder answers itself.
pub const BUILT_IN: [&str; 16] = [
    "hello",
    "profile",
    "set_mods",
    "restart",
    "cancel",
    "open",
    "trust",
    "perf_send",
    "save_download",
    "bug_report",
    "mods_watch",
    "net_channel",
    "reconnect",
    "settings_write",
    "message_box",
    "clip_cursor",
];
/// `message_box`: the game's warning shown by the builder (its own SDL), the sandboxed game running no program for it;
/// answered once it is closed, on a thread of its own. At most [`build_core::message_box::MAX`] a run.
fn message_box(shared: &Arc<Shared>, id: u64, args: &Value) {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let Some((title, text)) = build_core::message_box::text(s("title"), s("text")) else {
        shared.send(
            &Reply::err("bad_args", "a message box takes a short title and a text of at most 4 KiB").line(Some(id)),
        );
        return;
    };
    if shared.message_boxes.fetch_add(1, Ordering::SeqCst) >= build_core::message_box::MAX {
        shared.send(&Reply::err("refused", "this run has shown its message boxes already").line(Some(id)));
        return;
    }
    eprintln!("{title}: {text}");
    let s = shared.clone();
    std::thread::spawn(move || {
        let shown = build_core::message_box::show(&title, &text);
        s.send(&Reply::Ok(json!({ "shown": shown })).line(Some(id)));
    });
}

/// How long `set_mods` waits for another edit of the profile to finish.
const EDIT_WAIT: Duration = if cfg!(test) { Duration::from_millis(150) } else { Duration::from_secs(2) };

/// A request that reaches the hook ([`crate::modhook::serve`]).
pub struct Request {
    /// Its id: the reply and its events carry it.
    pub id: u64,
    /// The op's name.
    pub op: String,
    /// Its `args` (an object; `{}` when the game sent none).
    pub args: Value,
    /// Set when the game cancelled it (`cancel`): a long op looks at it ([`Request::is_cancelled`]) between steps and
    /// stops with `cancelled`.
    pub cancelled: Arc<AtomicBool>,
}

impl Request {
    /// Whether the request was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// An event, a message `{"event":"<name>",...}` the builder says unasked. `Progress` and `Done` carry the id of the
/// request they are about.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// A long op's progress.
    Progress {
        /// The request's id.
        id: u64,
        /// How far, 0 to 1.
        fraction: f64,
        /// What it is doing.
        text: String,
    },
    /// A request has ended (its reply is the result).
    Done {
        /// The request's id.
        id: u64,
    },
    /// `profile.json` has changed since the builder last said anything.
    ProfileChanged {
        /// A mod op's change touched a code mod (sites, ExeFS): the game offers Restart to apply. Left out when the
        /// builder only saw the file change.
        #[serde(skip_serializing_if = "Option::is_none")]
        code_changed: Option<bool>,
    },
}

/// Why an op failed: a stable `code` (`unknown_op`, `bad_args`, `refused`, `busy`, `cancelled`, `not_found`,
/// `mod_tooling_missing`, ...) and the sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpError {
    /// Stable id.
    pub code: String,
    /// Why.
    pub text: String,
}

impl OpError {
    /// An error with `code`.
    pub fn new(code: &str, text: impl Into<String>) -> OpError {
        OpError { code: code.into(), text: text.into() }
    }
}

/// A reply: a result, or a `code` and the sentence.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Reply {
    /// Done, with its result.
    Ok(Value),
    /// Refused or failed.
    Err {
        /// Stable id.
        code: String,
        /// The sentence.
        text: String,
    },
}

impl Reply {
    /// An error reply.
    pub(crate) fn err(code: &str, text: impl Into<String>) -> Reply {
        Reply::Err { code: code.into(), text: text.into() }
    }

    fn of(r: Result<Value, OpError>) -> Reply {
        match r {
            Ok(v) => Reply::Ok(v),
            Err(OpError { code, text }) => Reply::Err { code, text },
        }
    }

    fn line(&self, id: Option<u64>) -> Value {
        let id = id.map_or(Value::Null, Value::from);
        match self {
            Reply::Ok(r) => json!({"id": id, "ok": true, "result": r}),
            Reply::Err { code, text } => json!({"id": id, "ok": false, "code": code, "text": text}),
        }
    }
}

/// What the server knows: the places of a playing profile and who the builder is.
#[derive(Clone)]
pub struct Config {
    /// The profile folder the game plays.
    pub profile: PathBuf,
    /// The version folder.
    pub version: PathBuf,
    /// The builder's cache.
    pub cache: PathBuf,
    /// How events are written.
    pub output: Output,
    /// The builder's stamp (`hello` says it).
    pub builder: String,
    /// The game folder (the broker's ops' roots, [`crate::broker`]); `None` when it is not known.
    pub game: Option<PathBuf>,
    /// Asks the player in the builder's own window ([`BuilderCx::confirm`]).
    pub confirm: Arc<dyn Fn(&Confirmation) -> bool + Send + Sync>,
    /// Set when the game asks to be started again (`restart`): the caller reads it once the game has exited,
    /// whether or not the serving thread has seen the stream's end (something the game started may hold its end).
    pub restart: RestartAsk,
    /// What the game hands beside its requests (an fd, its process id): the broker's `save_download`.
    pub passed: build_core::channel::Passed,
    /// The control bridge's endpoint (`HOS_CONTROL`), served by the builder once the game said hello
    /// ([`crate::control`]); `None` none.
    pub control: Option<PathBuf>,
    /// The game's switches as it was started (its resolved environment, build_core::game_env::switches): the Bug
    /// report names them (`bug_report`).
    pub switches: Vec<(String, String)>,
    /// Any game's `hello` taken, whatever builder's stamp it says (`longshot-builder game`: a developer's tools start
    /// packs and runtimes with whichever builder they have); `false`: only [`Self::builder`]'s ([`stamp_matches`]).
    /// `longshot-builder game` builds nothing: a `restart` asking a build is a start again as it is there.
    pub any_stamp: bool,
}

/// What the game asked of its next start (`restart`), once it has exited normally.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Restart {
    /// Nothing: the game's end is the play's.
    #[default]
    No,
    /// Started again (after the fast check, as any start: `build: false`).
    Start,
    /// Built again first, then started (`build: true`: a mod's code waits for a build).
    Build,
}

/// The game's `restart`, shared by the serving thread and the caller that waits for the game.
#[derive(Clone, Debug, Default)]
pub struct RestartAsk(Arc<std::sync::atomic::AtomicU8>);

impl RestartAsk {
    /// The game asked `r`.
    pub fn set(&self, r: Restart) {
        self.0.store(r as u8, Ordering::SeqCst);
    }

    /// What the game asked last.
    #[must_use]
    pub fn get(&self) -> Restart {
        match self.0.load(Ordering::SeqCst) {
            x if x == Restart::Build as u8 => Restart::Build,
            x if x == Restart::Start as u8 => Restart::Start,
            _ => Restart::No,
        }
    }
}

/// The hook's answer to one request: its result, or why not (`events` says progress as it goes).
pub type Hook = dyn Fn(&Request, &BuilderCx, &dyn Fn(Event)) -> Result<Value, OpError> + Send + Sync;

/// What a served game asked of the builder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Served {
    /// What the game asked of its next start (`restart`). The builder starts it again (built first for
    /// [`Restart::Build`]) when it then exits with status 0.
    pub restart: Restart,
    /// Requests answered.
    pub requests: u32,
}

struct Shared {
    out: Mutex<Box<dyn Write + Send>>,
    closed: AtomicBool,
    pending: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    restart: RestartAsk,
    seen: Mutex<Option<(SystemTime, u64)>>,
    ops: crate::game_ops::GameOps,
    /// `mods_watch` started this run.
    mods_watching: AtomicBool,
    /// A net channel is served (one at a time).
    net_serving: Arc<AtomicBool>,
    /// The net grants' bounds, made at the first net channel and read again after `mods_changed`.
    net_bounds: std::sync::OnceLock<Arc<crate::net::Bounds>>,
    /// The builder's own copy of the profile's `profile.json`: taken when the game started, changed only by the
    /// builder's `set_mods` (the confined game reads the file alone). What the net bounds read as the mods switched on.
    mods_list: Arc<Mutex<Option<Vec<u8>>>>,
    /// The network questions, one at a time, each id once a run ([`crate::net_ask`]).
    net_ask: std::sync::OnceLock<Arc<crate::net_ask::Asker>>,
    /// The builder's copy of the list before its last `set_mods` (what that one switched on).
    mods_list_before: Mutex<Option<Vec<u8>>>,
    /// `settings_write`'s file, coalesced ([`SETTINGS_EVERY`]).
    settings: Arc<Coalesced>,
    /// The message boxes shown this run (`message_box`, [`build_core::message_box::MAX`] at most).
    message_boxes: std::sync::atomic::AtomicU32,
    cfg: Config,
}

/// `settings_write`'s file written at most this often: a game writing in a loop (512 KiB, fsync'd each) has only its
/// newest text written, once a period, and none is lost (the game writes the whole file each time).
const SETTINGS_EVERY: Duration = Duration::from_millis(200);

/// The profile's settings file written for the game, coalesced, by one writer thread: the op only keeps the newest
/// text and wakes the writer (no write, no fsync on the game's call). The writer writes the newest text waiting at most
/// once every `every`; [`Coalesced::flush`] (the channel's end, before a `keep`) has it write now and waits for it, so
/// the newest text is always the last written (two writers once let an older text's rename land after the newest).
pub(crate) struct Coalesced {
    every: Duration,
    state: Mutex<CoalescedState>,
    wake: std::sync::Condvar,
    write: Box<dyn Fn(&str) + Send + Sync>,
}

#[derive(Default)]
struct CoalescedState {
    last: Option<std::time::Instant>,
    pending: Option<String>,
    /// The writer thread is running (it ends when nothing waits; the next `put` starts another).
    writer: bool,
    /// A `flush` waits: write now, never mind the period.
    now: bool,
}

impl Coalesced {
    pub(crate) fn new(every: Duration, write: impl Fn(&str) + Send + Sync + 'static) -> Arc<Coalesced> {
        Arc::new(Coalesced {
            every,
            state: Mutex::new(CoalescedState::default()),
            wake: std::sync::Condvar::new(),
            write: Box::new(write),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CoalescedState> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `text` kept (over any text waiting) for the writer, which is woken. Never waits, never writes.
    pub(crate) fn put(self: &Arc<Self>, text: String) {
        let mut st = self.lock();
        st.pending = Some(text);
        if st.writer {
            self.wake.notify_all();
            return;
        }
        st.writer = true;
        drop(st);
        let me = Arc::clone(self);
        if std::thread::Builder::new().name("settings-write".into()).spawn(move || me.writer()).is_err() {
            // (no thread: this call is the writer, once)
            self.writer();
        }
    }

    /// The one writer: the newest text, once the period is out (or at once when a `flush` waits); ends when nothing
    /// waits.
    fn writer(&self) {
        let mut st = self.lock();
        loop {
            if st.pending.is_none() {
                st.writer = false;
                self.wake.notify_all();
                return;
            }
            let left = st.last.map_or(Duration::ZERO, |t| self.every.saturating_sub(t.elapsed()));
            if !st.now && !left.is_zero() {
                st = self.wake.wait_timeout(st, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
                continue;
            }
            let text = st.pending.take().unwrap_or_default();
            st.last = Some(std::time::Instant::now());
            drop(st);
            (self.write)(&text);
            st = self.lock();
        }
    }

    /// The text waiting written now by the writer, and its writing waited for (the channel's end; before a `keep`).
    pub(crate) fn flush(&self) {
        let mut st = self.lock();
        st.now = true;
        self.wake.notify_all();
        while st.writer {
            st = self.wake.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        st.now = false;
        let left = st.pending.take();
        drop(st);
        if let Some(t) = left {
            // (only when no writer ran: written here, alone)
            (self.write)(&t);
        }
    }
}

impl Shared {
    fn send(&self, v: &Value) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let msg = v.to_string();
        let mut out = self.out.lock().unwrap_or_else(|p| p.into_inner());
        if frame::write_message(&mut *out, frame::BUILDER_JSON | frame::REPLY, msg.as_bytes()).is_err() {
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    /// `v` with `fd` beside its one frame (Linux: [`build_core::channel::send_with_fd`]); `false` when it could not go.
    #[cfg(unix)]
    fn send_passing(&self, v: &Value, fd: std::os::fd::BorrowedFd<'_>) -> bool {
        if self.closed.load(Ordering::SeqCst) {
            return false;
        }
        let raw = self.cfg.passed.out_fd.load(Ordering::SeqCst);
        let Some(f) = frame::put(frame::BUILDER_JSON | frame::REPLY, 0, v.to_string().as_bytes()) else { return false };
        if raw < 0 {
            return false;
        }
        // (under the writer's lock: no other frame between)
        let _out = self.out.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: the builder's end of the channel, open while the channel is served.
        #[allow(unsafe_code)]
        let sock = unsafe { std::os::fd::BorrowedFd::borrow_raw(raw) };
        build_core::channel::send_with_fd(sock, &f, Some(fd)).is_ok()
    }

    /// A control bridge's client handed to the game (`control_client`).
    fn give_control_client(&self, client: build_core::control::Client) {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd;
            if self.send_passing(&json!({"event": "control_client"}), client.as_fd()) {
                eprintln!("control: a client handed to the game");
            } else {
                eprintln!("control: a client could not be handed to the game");
            }
        }
        #[cfg(windows)]
        match build_core::control::into_game(&client, self.cfg.passed.pid.load(Ordering::SeqCst)) {
            Some(h) => {
                self.send(&json!({"event": "control_client", "handle": h}));
                eprintln!("control: a client handed to the game");
            }
            None => eprintln!("control: a client could not be handed to the game"),
        }
        // (the builder's copy closes here: the game's is the connection's)
    }

    fn send_event(&self, e: &Event) {
        if let Ok(v) = serde_json::to_value(e) {
            self.send(&v);
        }
    }

    fn stamp(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.cfg.profile.join(launcher_profile::FILE)).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    /// Says `profile_changed` when profile.json is not as it was when last looked at.
    fn watch(&self) {
        let now = self.stamp();
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        if *seen != now {
            *seen = now;
            drop(seen);
            self.send_event(&Event::ProfileChanged { code_changed: None });
        }
    }

    fn rebase(&self) {
        *self.seen.lock().unwrap_or_else(|p| p.into_inner()) = self.stamp();
    }
}

/// Whether `op` is a name an op can have.
fn is_op_name(op: &str) -> bool {
    !op.is_empty() && op.len() <= 32 && op.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Serves the game on `reader` and `writer` until the stream ends, `stop` is set (the game ended), a message is too
/// long or a frame breaks the rules,
/// the hook being [`crate::modhook::serve`].
pub fn serve(cfg: Config, reader: impl Read, writer: impl Write + Send + 'static, stop: &AtomicBool) -> Served {
    serve_with(cfg, reader, writer, stop, Arc::new(crate::modhook::serve), crate::modhook::ops())
}

/// [`serve`] with another hook and the names it serves.
pub fn serve_with(
    cfg: Config,
    reader: impl Read,
    writer: impl Write + Send + 'static,
    stop: &AtomicBool,
    hook: Arc<Hook>,
    hook_ops: &[&str],
) -> Served {
    let shared = Arc::new(Shared {
        out: Mutex::new(Box::new(writer)),
        closed: AtomicBool::new(false),
        pending: Mutex::new(HashMap::new()),
        restart: cfg.restart.clone(),
        seen: Mutex::new(None),
        ops: crate::game_ops::GameOps::default(),
        mods_watching: AtomicBool::new(false),
        message_boxes: std::sync::atomic::AtomicU32::new(0),
        net_serving: Arc::new(AtomicBool::new(false)),
        net_bounds: std::sync::OnceLock::new(),
        mods_list: Arc::new(Mutex::new(std::fs::read(cfg.profile.join(launcher_profile::FILE)).ok())),
        net_ask: std::sync::OnceLock::new(),
        mods_list_before: Mutex::new(None),
        settings: {
            let profile = cfg.profile.clone();
            Coalesced::new(SETTINGS_EVERY, move |text| {
                if let Err(e) = settings_put(&profile, text) {
                    tracing::warn!(
                        "settings_write: {} not written ({})",
                        launcher_profile::Layout::new(&profile).settings().display(),
                        e.text
                    );
                }
            })
        },
        cfg,
    });
    shared.rebase();
    let hook_ops: Vec<String> = hook_ops.iter().map(|s| s.to_string()).collect();
    let mut reader = frame::MessageReader::new(reader, false);
    let (mut said_hello, mut requests) = (false, 0u32);
    while !stop.load(Ordering::SeqCst) && !shared.closed.load(Ordering::SeqCst) {
        let bytes = match reader.next_message() {
            Ok(Some(b)) => b,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let why = format!("a message is at most {LINE_MAX} bytes, in frames of the channel's rules ({e})");
                shared.send(&Reply::err("refused", why).line(None));
                break;
            }
            Ok(None) | Err(_) => break,
        };
        if stop.load(Ordering::SeqCst) {
            break;
        }
        requests += 1;
        shared.watch();
        let Ok(Value::Object(req)) = serde_json::from_slice::<Value>(&bytes) else {
            shared.send(&Reply::err("bad_args", "a request is a JSON object").line(None));
            continue;
        };
        let id = req.get("id").and_then(Value::as_u64);
        let op = req.get("op").and_then(Value::as_str).unwrap_or("");
        if !is_op_name(op) {
            let why = if op.is_empty() { "a request has an op" } else { "no such op" };
            let code = if op.is_empty() { "bad_args" } else { "unknown_op" };
            shared.send(&Reply::err(code, why).line(id));
            continue;
        }
        let args = match req.get("args") {
            None | Some(Value::Null) => json!({}),
            Some(a @ Value::Object(_)) => a.clone(),
            Some(_) => {
                shared.send(&Reply::err("bad_args", "args is an object").line(id));
                continue;
            }
        };
        if op == "hello" {
            // (the game says the stamp of the builder that built it: another builder's game, or one with no stamp,
            // is refused)
            let stamp = req.get("stamp").and_then(Value::as_str).unwrap_or("");
            let reply = if !shared.cfg.any_stamp && !stamp_matches(stamp, &shared.cfg.builder) {
                Reply::err(
                    "refused",
                    format!("this game was built by builder {stamp:?}, not this one ({:?})", shared.cfg.builder),
                )
            } else if req.get("v").and_then(Value::as_u64) == Some(VERSION) {
                if !said_hello && let Some(path) = shared.cfg.control.clone() {
                    let (done, take) = (shared.clone(), shared.clone());
                    let started = build_core::control::start(
                        &path,
                        move || done.closed.load(Ordering::SeqCst),
                        move |c| take.give_control_client(c),
                    );
                    match started {
                        Ok(()) => eprintln!("control: the builder listens at {} for the game", path.display()),
                        Err(why) => eprintln!("control: {why}: the game has no control bridge"),
                    }
                }
                said_hello = true;
                let mut ops: Vec<&str> = BUILT_IN.to_vec();
                ops.extend(hook_ops.iter().map(String::as_str));
                // (what the builder decided for this start: the game uses it and works none of it out again)
                let start = shared.cfg.passed.start.lock().unwrap_or_else(|p| p.into_inner()).json();
                Reply::Ok(json!({"v": VERSION, "builder": shared.cfg.builder, "ops": ops, "start": start}))
            } else {
                Reply::err("refused", format!("this builder speaks version {VERSION}"))
            };
            shared.send(&reply.line(id));
            continue;
        }
        let Some(id) = id else {
            shared.send(&Reply::err("bad_args", "a request has an id").line(None));
            continue;
        };
        if !said_hello {
            shared.send(&Reply::err("refused", "the first request is hello").line(Some(id)));
            continue;
        }
        match op {
            "profile" => shared.send(&profile_reply(&shared.cfg).line(Some(id))),
            "set_mods" => {
                let r = set_mods_reply(&shared, &args);
                if matches!(r, Reply::Ok(_)) {
                    net_confirm(&shared, &args);
                }
                shared.send(&r.line(Some(id)));
            }
            "open" => {
                let r = Reply::of(shared.ops.open(shared.cfg.game.as_deref(), &args));
                shared.send(&r.line(Some(id)));
            }
            "trust" => {
                // (bound to the copy the builder finds itself, never one the game names)
                let from_of = |id: &str| mod_from(&shared, id);
                let r = Reply::of(shared.ops.trust(&shared.cfg.profile, &args, &from_of));
                shared.send(&r.line(Some(id)));
            }
            "mods_watch" => {
                // (once a run: a second ask is answered, nothing more started)
                if !shared.mods_watching.swap(true, Ordering::SeqCst) {
                    let s = shared.clone();
                    let spawned = std::thread::Builder::new().name("mods-watch".into()).spawn(move || {
                        let root = s.cfg.profile.join(launcher_profile::MODS);
                        let list = s.cfg.profile.join(launcher_profile::FILE);
                        let done = || s.closed.load(Ordering::SeqCst);
                        let say = |mut body: Value| {
                            // (the net grants' bounds read again: a mod switched, added or taken away)
                            if let Some(b) = s.net_bounds.get() {
                                b.stale();
                            }
                            body["event"] = json!("mods_changed");
                            s.send(&body);
                        };
                        crate::mods_watch::run(&root, &list, &done, &say);
                    });
                    if spawned.is_err() {
                        shared.mods_watching.store(false, Ordering::SeqCst);
                        shared.send(&Reply::err("failed", "the watch's thread could not be made").line(Some(id)));
                        continue;
                    }
                }
                shared.send(&Reply::Ok(json!({})).line(Some(id)));
            }
            "net_channel" => {
                if let Err(e) = net_channel(&shared, id) {
                    shared.send(&Reply::of(Err(e)).line(Some(id)));
                }
            }
            "reconnect" => reconnect(&shared, id, &args),
            "settings_write" => {
                let r = Reply::of(settings_write(&shared.cfg.profile, &args, &shared.settings));
                shared.send(&r.line(Some(id)));
            }
            "save_download" => {
                let r = Reply::of(shared.ops.save_download(&shared.cfg.passed, &args));
                shared.send(&r.line(Some(id)));
            }
            "bug_report" => {
                // (copies of two logs of up to 10 MB each: on a thread of its own, the channel served meanwhile; the
                // picture's fd taken now, before another request's could come)
                #[cfg(unix)]
                let fd = shared.cfg.passed.take_fd();
                let s = shared.clone();
                std::thread::spawn(move || {
                    #[cfg(unix)]
                    let passed = {
                        let p = build_core::channel::Passed::default();
                        *p.fd.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = fd;
                        p
                    };
                    #[cfg(windows)]
                    let passed = s.cfg.passed.clone();
                    let r = s.ops.bug_report(s.cfg.game.as_deref(), &s.cfg.switches, &passed, &args);
                    s.send(&Reply::of(r).line(Some(id)));
                });
            }
            "perf_send" => match shared.ops.perf_take(shared.cfg.game.as_deref(), &args) {
                // (curl takes up to 30 s: posted on a thread of its own, the channel served meanwhile)
                Ok((bytes, address)) => {
                    let s = shared.clone();
                    std::thread::spawn(move || {
                        let status = s.ops.perf_post(&bytes, &address);
                        s.send(&Reply::Ok(json!({ "status": status })).line(Some(id)));
                    });
                }
                Err(e) => shared.send(&Reply::of(Err(e)).line(Some(id))),
            },
            "message_box" => message_box(&shared, id, &args),
            "clip_cursor" => {
                // (the confined game's cursor held in its window for it: build_core::cursor_clip, its own window
                // in front alone, the rectangle the builder's)
                let r = match args.get("on").and_then(Value::as_bool) {
                    Some(on) if args.as_object().is_some_and(|a| a.len() == 1) => {
                        let pid = shared.cfg.passed.pid.load(Ordering::SeqCst);
                        match build_core::cursor_clip::clip(pid, on) {
                            Ok(held) => Reply::Ok(json!({ "held": held })),
                            Err(why) => Reply::err("refused", why),
                        }
                    }
                    _ => Reply::err("bad_args", "clip_cursor takes on alone, true or false"),
                };
                shared.send(&r.line(Some(id)));
            }
            "restart" => {
                let Some(asked) = args.get("build").map_or(Some(false), Value::as_bool) else {
                    shared.send(&Reply::err("bad_args", "restart's build is true or false").line(Some(id)));
                    continue;
                };
                // (`longshot-builder game` builds nothing: a build asked there is a start again as it is, its answer
                // `build: false` and said, so the game says the change waits for a play)
                let build = asked && !shared.cfg.any_stamp;
                if asked && !build {
                    eprintln!(
                        "longshot-builder: the game asked for a build: `game` builds nothing, so it starts again as it \
                         is (start it with play to apply the change)"
                    );
                }
                shared.restart.set(if build { Restart::Build } else { Restart::Start });
                shared.send(&Reply::Ok(json!({ "build": build })).line(Some(id)));
            }
            "cancel" => {
                let flag = args
                    .get("id")
                    .and_then(Value::as_u64)
                    .and_then(|t| shared.pending.lock().unwrap_or_else(|p| p.into_inner()).get(&t).cloned());
                if let Some(f) = &flag {
                    f.store(true, Ordering::SeqCst);
                }
                shared.send(&Reply::Ok(json!({"cancelled": flag.is_some()})).line(Some(id)));
            }
            _ => {
                let cancelled = Arc::new(AtomicBool::new(false));
                {
                    let mut pending = shared.pending.lock().unwrap_or_else(|p| p.into_inner());
                    if pending.len() >= PENDING_MAX || pending.contains_key(&id) {
                        let (code, text) = if pending.contains_key(&id) {
                            ("bad_args", "that id is waiting for its answer already")
                        } else {
                            ("busy", "too many requests are waiting")
                        };
                        drop(pending);
                        shared.send(&Reply::err(code, text).line(Some(id)));
                        continue;
                    }
                    pending.insert(id, cancelled.clone());
                }
                let request = Request { id, op: op.to_string(), args, cancelled };
                let (s, hook) = (shared.clone(), hook.clone());
                std::thread::spawn(move || {
                    // (a game can't start a game: play is refused here)
                    let nop = |_| ExitCode::FAILURE;
                    let ask = |c: &Confirmation| (s.cfg.confirm)(c);
                    let cx = BuilderCx::resolve(
                        &s.cfg.version,
                        Some(&s.cfg.profile),
                        s.cfg.cache.clone(),
                        s.cfg.output,
                        &nop,
                        &ask,
                    );
                    let events = |e: Event| s.send_event(&e);
                    let reply = Reply::of(hook(&request, &cx, &events));
                    s.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&request.id);
                    s.send(&reply.line(Some(request.id)));
                });
            }
        }
    }
    shared.closed.store(true, Ordering::SeqCst);
    // (a clip the builder held for the game let go: the game is gone, crashed or not)
    build_core::cursor_clip::release();
    shared.settings.flush();
    Served { restart: shared.restart.get(), requests }
}

/// The most bytes of the settings file `settings_write` takes (longshot-game builder_connection.rs `SETTINGS_MAX`).
const SETTINGS_MAX: usize = 512 << 10;

/// `settings_write`: the profile's settings file (`settings/settings.toml`, the builder's own path, never one the game
/// names) written whole and durably with `args.text` (UTF-8, no NUL, at most [`SETTINGS_MAX`] bytes), its folder made
/// first; or, `args.keep` "unreadable" alone, the file as it is copied beside itself as `settings.toml.unreadable`
/// (a file the game could not read, kept before its next write replaces it). The confined game's writes in the
/// profile's settings folder are the builder's: it reads that folder alone (docs/dev/reference/sandbox.md).
fn settings_write(profile: &std::path::Path, args: &Value, file: &Arc<Coalesced>) -> Result<Value, OpError> {
    if args.get("keep").and_then(Value::as_str) == Some("unreadable") && args.as_object().is_some_and(|o| o.len() == 1)
    {
        file.flush();
        let path = launcher_profile::Layout::new(profile).settings();
        let bytes = std::fs::read(&path).map_err(|e| OpError::new("failed", e.to_string()))?;
        build_core::fsx::write_atomic(&path.with_extension("toml.unreadable"), &bytes)
            .map_err(|e| OpError::new("failed", e.to_string()))?;
        return Ok(json!({}));
    }
    let text = match args.get("text").and_then(Value::as_str) {
        Some(t) if args.as_object().is_some_and(|o| o.len() == 1) => t,
        _ => return Err(OpError::new("bad_args", "settings_write takes text alone, or keep: unreadable")),
    };
    if text.len() > SETTINGS_MAX || text.contains('\0') {
        return Err(OpError::new("refused", format!("a settings file is text of at most {SETTINGS_MAX} bytes")));
    }
    file.put(text.to_owned());
    Ok(json!({}))
}

/// The profile's settings file written whole and durably with `text`, its folder made first.
fn settings_put(profile: &std::path::Path, text: &str) -> Result<(), OpError> {
    let path = launcher_profile::Layout::new(profile).settings();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| OpError::new("failed", e.to_string()))?;
    }
    build_core::fsx::write_atomic(&path, text.as_bytes()).map_err(|e| OpError::new("failed", e.to_string()))
}

/// `reconnect`: a new connection for the game's pads (every start's) or files (a confined one's) (`args.slot`), whose last one dropped: Windows
/// its pipe end duplicated into the game (`"handle"`; build_core::sandbox_windows), Linux its socket beside the reply
/// (build_core::sandbox_linux).
fn reconnect(shared: &Arc<Shared>, id: u64, args: &Value) {
    let slot = args.get("slot").and_then(Value::as_str).unwrap_or("");
    #[cfg(windows)]
    {
        let r = build_core::sandbox_windows::reconnect(slot)
            .map(|h| json!({ "handle": h }))
            .map_err(|e| OpError::new("refused", e));
        shared.send(&Reply::of(r).line(Some(id)));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsFd;
        match build_core::sandbox_linux::reconnect(slot) {
            Ok(fd) => {
                if !shared.send_passing(&Reply::Ok(json!({})).line(Some(id)), fd.as_fd()) {
                    shared.send(&Reply::err("failed", "the connection's end could not be sent").line(Some(id)));
                }
            }
            Err(e) => shared.send(&Reply::err("refused", e).line(Some(id))),
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = slot;
        shared.send(&Reply::err("refused", "reconnect is the sandbox's, on Windows and Linux").line(Some(id)));
    }
}

/// `net_channel`: a channel of the builder's net engine for the game ([`crate::net`]), answered here (Linux its end
/// beside the reply; Windows its handle duplicated into the game, `"handle"`); `Err` the refusal to answer.
fn net_channel(shared: &Arc<Shared>, id: u64) -> Result<(), OpError> {
    if shared.net_serving.swap(true, Ordering::SeqCst) {
        return Err(OpError::new("busy", "a net channel is served already"));
    }
    let failed = |why: String| {
        shared.net_serving.store(false, Ordering::SeqCst);
        OpError::new("failed", why)
    };
    let c = &shared.cfg;
    let bounds = shared.net_bounds.get_or_init(|| {
        // (a loaded mod whose network the player has not confirmed, however it was switched on: asked about)
        let weak = Arc::downgrade(shared);
        let tested = crate::net::tested_mods(&c.switches);
        Arc::new(
            crate::net::Bounds::of(&c.profile, &c.version, &c.cache, shared.mods_list.clone(), tested).on_unconfirmed(
                move |id| {
                    if let Some(s) = weak.upgrade() {
                        net_ask_for(&s, id);
                    }
                },
            ),
        )
    });
    let cfg = net_broker::Config {
        system_ipc: bounds.system_ipc(),
        bounds: Some(bounds.clone()),
        ..net_broker::Config::default()
    };
    #[cfg(unix)]
    let (ours, theirs) = {
        use std::os::fd::{FromRawFd, OwnedFd};
        let mut sv = [-1i32; 2];
        // SAFETY: socketpair writes two new descriptors, owned below.
        #[allow(unsafe_code)]
        let r =
            unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()) };
        if r != 0 {
            return Err(failed(std::io::Error::last_os_error().to_string()));
        }
        // SAFETY: both new and owned by nothing else.
        #[allow(unsafe_code)]
        let pair = unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) };
        (std::fs::File::from(pair.0), std::fs::File::from(pair.1))
    };
    #[cfg(windows)]
    let (ours, theirs) = match build_core::sandbox_windows::message_pair() {
        Ok((a, b)) => (a, std::fs::File::from(b)),
        Err(e) => return Err(failed(e.to_string())),
    };
    let writer = Mutex::new(ours.try_clone().map_err(|e| failed(e.to_string()))?);
    let put: net_broker::PutFrame = Arc::new(move |f: &[u8]| {
        #[cfg_attr(windows, allow(unused_mut))]
        let mut w = writer.lock().unwrap_or_else(|p| p.into_inner());
        #[cfg(unix)]
        let r = std::io::Write::write_all(&mut *w, f);
        #[cfg(windows)]
        let r = w.write(f);
        r.is_ok()
    });
    let serving = shared.net_serving.clone();
    #[cfg_attr(windows, allow(unused_mut))]
    let mut reader = ours;
    std::thread::Builder::new()
        .name("net-channel".into())
        .spawn(move || {
            #[cfg(unix)]
            let read = |b: &mut [u8]| std::io::Read::read(&mut reader, b);
            #[cfg(windows)]
            let read = |b: &mut [u8]| reader.read(b);
            crate::net::serve(cfg, read, put);
            serving.store(false, Ordering::SeqCst);
        })
        .map_err(|e| failed(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        if !shared.send_passing(&Reply::Ok(json!({})).line(Some(id)), theirs.as_fd()) {
            return Err(OpError::new("failed", "the channel's end could not be sent"));
        }
    }
    #[cfg(windows)]
    match build_core::control::into_game(&theirs, shared.cfg.passed.pid.load(Ordering::SeqCst)) {
        Some(h) => shared.send(&Reply::Ok(json!({ "handle": h })).line(Some(id))),
        None => return Err(OpError::new("failed", "the channel's end could not be given to the game")),
    }
    // (the builder's copy of the game's end closes here; the engine ends when the game closes its own)
    drop(theirs);
    Ok(())
}

fn profile_reply(cfg: &Config) -> Reply {
    let layout = launcher_profile::Layout::new(&cfg.profile);
    let p = match layout.read() {
        Ok(p) => p,
        Err(e) => return Reply::err("refused", e.to_string()),
    };
    let mods: Value = p.raw("mods").and_then(|m| serde_json::from_str(m.get()).ok()).unwrap_or(Value::Null);
    Reply::Ok(json!({
        "dir": layout.dir(),
        "name": p.name(),
        "color": p.color(),
        "version": p.version(),
        "game": p.game(),
        "start_slot": p.start_slot().and_then(Result::ok),
        "upscalers": p.upscaler_names(),
        "mods": mods,
    }))
}

fn set_mods_reply(shared: &Shared, args: &Value) -> Reply {
    let Some(mods) = args.get("mods") else {
        return Reply::err("bad_args", "set_mods takes args.mods");
    };
    let layout = launcher_profile::Layout::new(&shared.cfg.profile);
    let _lock = match launcher_profile::EditGuard::take(layout.dir(), EDIT_WAIT) {
        Ok(l) => l,
        Err(launcher_profile::LockError::Busy) => {
            return Reply::err("busy", "another change to the profile is going on");
        }
        Err(e) => return Reply::err("refused", e.to_string()),
    };
    let mut p = match layout.read() {
        Ok(p) => p,
        Err(e) => return Reply::err("refused", e.to_string()),
    };
    if let Err(e) = launcher_profile::set_mods(&mut p, mods) {
        return Reply::err(e.code, e.text);
    }
    if let Err(e) = p.write(&layout.file()) {
        return Reply::err("refused", e.to_string());
    }
    // (the builder's copy of the list follows its own write, never one of the game's; the one before kept for
    // net_confirm, which asks about each mod this switched on)
    let now = std::fs::read(layout.file()).ok();
    let before =
        std::mem::replace(&mut *shared.mods_list.lock().unwrap_or_else(std::sync::PoisonError::into_inner), now);
    *shared.mods_list_before.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = before;
    if let Some(b) = shared.net_bounds.get() {
        b.stale();
    }
    // (the game's own change: not told back to it)
    shared.rebase();
    Reply::Ok(json!({}))
}

/// A tool's context for the builder's own reading of the profile's mods (`modtool`), with nothing to play or confirm.
fn mods_reading<R>(c: &crate::channel::Config, f: impl FnOnce(&modtool::BuilderCx<'_>) -> R) -> R {
    let play = |_: modtool::PlayRequest| ExitCode::FAILURE;
    let no = |_: &modtool::Confirmation| false;
    let cx = modtool::BuilderCx {
        profile_dir: Some(c.profile.clone()),
        game_input: None,
        version_dir: Some(c.version.clone()).filter(|v| v.is_dir()),
        cache_dir: c.cache.clone(),
        output: modtool::OutputMode::Text,
        play: &play,
        confirm: &no,
    };
    f(&cx)
}

/// The `"from"` of the profile's copy of `id` as the builder reads it itself (`modtool::trust_from`, the builder's own
/// copy of the list), `None` when the profile has none: what its changes of the trust file are bound to.
fn mod_from(s: &Arc<Shared>, id: &str) -> Option<String> {
    let list = s.mods_list.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    mods_reading(&s.cfg, |cx| modtool::trust_from(cx, list, id))
}

/// The network permissions (`net:*`, `net.lan`, `net:<origin>`) `id`'s manifest requires that the trust file's
/// `"net"` for its copy `from` does not confirm yet.
pub(crate) fn net_unconfirmed(
    manifest: &api::manifest::ModManifest,
    from: &str,
    trust_text: Option<&[u8]>,
) -> Vec<String> {
    let have = api::loader::trust::net_confirmed(trust_text, &manifest.id, from);
    let mut out: Vec<String> = Vec::new();
    for p in &manifest.permissions {
        let t = p.to_string();
        if api::loader::trust::is_net(&t) && !have.contains(&t) && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The trust file's `"net"` for `id`'s copy `from` with `more` added (the player's yes in the builder's window), as
/// its new text (another copy's entry of the id started again).
pub(crate) fn net_confirm_text(trust_text: Option<&[u8]>, id: &str, from: &str, more: &[String]) -> Option<String> {
    let mut all = api::loader::trust::net_confirmed(trust_text, id, from);
    for m in more {
        if !all.contains(m) {
            all.push(m.clone());
        }
    }
    let value = serde_json::to_string(&all).ok()?;
    api::loader::trust::edit(trust_text, id, from, "net", &value).ok()
}

/// After the game's `set_mods`: each mod it switched on (off or not named in the builder's copy before) is queued for
/// a question about its network ([`net_ask_for`]; the op answered already).
fn net_confirm(shared: &Arc<Shared>, args: &Value) {
    let before = shared.mods_list_before.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    let was_on = |id: &str| {
        before
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
            .and_then(|v| v["mods"].as_array().cloned())
            .is_some_and(|m| m.iter().any(|e| e["id"] == id && e["on"] == true))
    };
    let turned = args["mods"].as_array().into_iter().flatten().filter(|e| e["on"] == true);
    for id in turned.filter_map(|e| e["id"].as_str()).filter(|id| !was_on(id)) {
        net_ask_for(shared, id);
    }
}

/// `id` queued for a question about its network in the builder's own window, never one the game draws
/// ([`crate::net_ask::Asker`]: one at a time, each id once a run, a "no" for the run).
fn net_ask_for(shared: &Arc<Shared>, id: &str) {
    let weak = Arc::downgrade(shared);
    let asker = shared.net_ask.get_or_init(|| {
        crate::net_ask::Asker::new(
            move |id| weak.upgrade().map_or(crate::net_ask::Answer::Nothing, |s| net_ask_one(&s, id)),
            crate::net_ask::ASK_WAIT,
        )
    });
    asker.want(id);
}

/// The question about `id`: when the start loads it and its manifest requires network permissions the player has not
/// confirmed, they are asked about; a yes is kept in the trust file's `"net"` (which the game cannot write). Until
/// then the mod gets no network, this start or the next.
fn net_ask_one(s: &Arc<Shared>, id: &str) -> crate::net_ask::Answer {
    use crate::net_ask::Answer;
    let c = &s.cfg;
    let trust = api::loader::trust::path(&c.profile);
    let list = s.mods_list.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    // (the mods under test too, as the bounds know them)
    let tested = crate::net::tested_mods(&c.switches);
    let loading = mods_reading(c, |cx| modtool::loading_mods(cx, tested, list));
    // (the yes is bound to the copy the builder read itself: its "from")
    let Some((m, from)) = loading.into_iter().find(|l| l.id == id).and_then(|l| Some((l.manifest?, l.from?))) else {
        return Answer::Nothing;
    };
    let need = net_unconfirmed(&m, &from, std::fs::read(&trust).ok().as_deref());
    if need.is_empty() {
        return Answer::Nothing;
    }
    // (the mod's name is its author's: a fact row, never words of the question)
    let ask = Confirmation {
        title: "A mod asks for the network".into(),
        body: "A mod asks to reach the network. Allow it? Until you do, it gets no network, now or at the next start. \
               If you decline, it is not asked about again until the game starts again."
            .into(),
        facts: vec![
            ("Mod".into(), id.to_owned()),
            ("Name".into(), m.name.clone()),
            ("Network".into(), need.join(", ")),
        ],
    };
    if !(c.confirm)(&ask) {
        return Answer::No;
    }
    let _lock = launcher_profile::EditGuard::take(&c.profile, EDIT_WAIT);
    let text = std::fs::read(&trust).ok();
    if let Some(out) = net_confirm_text(text.as_deref(), id, &from, &need)
        && launcher_profile::write_in_place(&trust, out.as_bytes()).is_ok()
        && let Some(b) = s.net_bounds.get()
    {
        b.stale();
    }
    Answer::Yes
}

#[cfg(test)]
mod tests;
