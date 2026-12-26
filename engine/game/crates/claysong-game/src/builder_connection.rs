//! The game's side of its channel to the builder that started it (docs/dev/reference/mod-ops.md, host/builder_channel.h):
//! one client holds the channel for the whole run. It says `hello`, then sends the mod operations the Mods tab asks for
//! (`set_mods`, `sources`, `search`, `details`, `installed`, `check_updates`, `install`, `update`, `remove`,
//! `request_trust`, `resolve`) and the builder's own `restart`, each `{"id", "op", "args"}`; a reader thread
//! matches each answer to its request by id and keeps the events (`progress`, `done`, `profile_changed`) for the page
//! to take.
//!
//! The builder checks everything the game sends (the game is untrusted on its channel), and the game holds itself to
//! the same rules first, so a refusal is the player's to see at once and not a round trip: no op outside the game's
//! list, never a URL or a source of its own, and an `install` or `update` only of a release (id, source, version,
//! sha256) a `search` or `details` answer listed.
//!
//! Every message is a JSON text in `BUILDER_JSON` frames (build_core::frame's format, [`frame`]): one datagram each on
//! Linux's SOCK_SEQPACKET socket, a header then its payload on Windows' pipes, a run of them past 16 KiB. Without a channel ([`connection`] is `None`: the game was not started by a
//! builder) nothing can be installed, and the Mods tab writes the profile itself, as before.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

/// The protocol's version (`build_driver::channel::VERSION`).
pub const VERSION: u64 = 2;
/// The most bytes of a message either way (`build_driver::channel::LINE_MAX`): a longer answer closes the channel.
pub const LINE_MAX: usize = frame::MESSAGE_MAX;

/// (Windows) The confined game's files through the builder.
pub mod files;
/// The channel's frames: build-core's own module, the same file (it is plain std), so both ends frame alike.
#[allow(dead_code)]
#[path = "../../../../builder/crates/build-core/src/frame.rs"]
pub(crate) mod frame;
/// The confined game's controllers through the builder.
pub mod pads;
/// The builder's connections beside the channel: the pads' and the files'.
pub mod slots;

/// `key` of `hello`'s `start` (build_core::channel::Start) as the host's C takes it, bytes: `settings`, `user`,
/// `saves` (paths: a string, or on Linux the array of a path's bytes that are no UTF-8), `saves_refused` (a
/// sentence), `note` (its lines joined by `\n`), `needs`
/// (its paths joined by `|`, host/sandbox_win_plan.h's form), `landlock` (the ABI's digits), `private` (`<status>
/// <errno>`). `None` when it is not there or not of its kind.
fn said_text(start: &Value, key: &str) -> Option<Vec<u8>> {
    let v = start.get(key)?;
    if matches!(key, "settings" | "user" | "saves") {
        return match v {
            Value::String(s) => Some(s.clone().into_bytes()),
            Value::Array(a) => a.iter().map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok())).collect(),
            _ => None,
        };
    }
    let joined = |sep: &str| -> Option<String> {
        let a = v.as_array()?;
        let parts: Option<Vec<&str>> = a.iter().map(Value::as_str).collect();
        Some(parts?.join(sep))
    };
    let text = match key {
        "note" => joined("\n"),
        "saves_refused" => v.as_str().map(str::to_owned),
        "needs" => joined("|"),
        "landlock" => v.as_u64().map(|n| n.to_string()),
        "private" => match v.as_array().map(Vec::as_slice) {
            Some([s, e]) => Some(format!("{} {}", s.as_i64()?, e.as_i64()?)),
            _ => None,
        },
        _ => None,
    };
    text.map(String::into_bytes)
}

/// game/game.h `game_builder_said`: what the builder decided for this start ([`said_text`]'s `key`), from its
/// `hello` (the channel opened now when it is not yet: the host's C asks before `game_init`, its settings file
/// first). Copied into `out` (`cap` bytes, NUL-ended): its length; -1 when the builder said nothing of it (no
/// channel, no such key), -2 when it does not fit (or holds a NUL).
///
/// # Safety
/// `key` is a NUL-ended string; `out` holds `cap` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_said(
    key: *const core::ffi::c_char,
    out: *mut core::ffi::c_char,
    cap: usize,
) -> core::ffi::c_int {
    if key.is_null() || out.is_null() || cap == 0 {
        return -1;
    }
    // SAFETY: the caller's NUL-ended key.
    let Ok(key) = unsafe { core::ffi::CStr::from_ptr(key) }.to_str() else { return -1 };
    let Some(text) = start().and_then(|l| l.said(key)) else { return -1 };
    if text.len() >= cap || text.contains(&0) {
        return -2;
    }
    // SAFETY: `out` holds `cap` bytes, more than the text and its NUL.
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), out.cast::<u8>(), text.len());
        *out.add(text.len()) = 0;
    }
    core::ffi::c_int::try_from(text.len()).unwrap_or(-1)
}

/// game/game.h `game_builder_started`: the channel opened and its `hello` answered with a start ([`start`]): 1, else
/// 0 (why on stderr, by [`start`]'s log). The host refuses the start on 0.
#[unsafe(no_mangle)]
pub extern "C" fn game_builder_started() -> core::ffi::c_int {
    core::ffi::c_int::from(start().is_some())
}

/// The ops the game may send (mod-ops.md, the "Game" column, and the builder's own `restart` and `cancel`).
pub const GAME_OPS: [&str; 24] = [
    "set_mods",
    "sources",
    "search",
    "details",
    "installed",
    "check_updates",
    "install",
    "update",
    "remove",
    "request_trust",
    "resolve",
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
/// How long a blocking call ([`Connection::call`]) waits for its answer.
const CALL_WAIT: Duration = Duration::from_secs(30);

/// Why a request was not answered with a result: the builder's code and sentence, or the game's own refusal before
/// sending (`refused`, `read_only`, `closed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The stable code (mod-ops.md's errors, or `read_only` / `closed` here).
    pub code: String,
    /// The sentence the player is shown.
    pub text: String,
}

impl Refusal {
    fn new(code: &str, text: impl Into<String>) -> Self {
        Self { code: code.into(), text: text.into() }
    }

    /// The refusal of an op that changes the mods when the game has no channel to a builder.
    #[must_use]
    pub fn read_only() -> Self {
        Self::new(
            "read_only",
            "Mods can be installed, updated and removed only when Claysong starts the game: start it from Claysong",
        )
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.text, self.code)
    }
}

/// An answer to one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The request's id.
    pub id: u64,
    /// Its op.
    pub op: String,
    /// The result, or why not.
    pub result: Result<Value, Refusal>,
}

/// A release the game may install: what a `search` or `details` answer listed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Release {
    /// The mod's id.
    pub id: String,
    /// The source it is from, as the builder named it.
    pub source: String,
    /// Its version.
    pub version: String,
    /// Its content hash.
    pub sha256: String,
}

impl Release {
    /// The `install` / `update` arguments for it.
    #[must_use]
    pub fn args(&self) -> Value {
        json!({"id": self.id, "source": self.source, "version": self.version, "sha256": self.sha256})
    }
}

/// What the reader thread keeps for the page.
#[derive(Default)]
struct State {
    /// Each request waiting: its op.
    pending: HashMap<u64, String>,
    answers: VecDeque<Answer>,
    /// A long request's last progress: its text and how far (0 to 1).
    progress: HashMap<u64, (String, f64)>,
    /// `profile_changed` came, and whether any said a code mod changed.
    profile_changed: Option<bool>,
    releases: HashSet<Release>,
    /// Requests a [`Connection::call`] waits for: their answers are its, not [`Connection::take_answers`]'.
    calls: HashSet<u64>,
    closed: bool,
}

struct Shared {
    writer: Mutex<Box<dyn Write + Send>>,
    state: Mutex<State>,
    answered: Condvar,
    next_id: Mutex<u64>,
}

/// The client of the builder's channel. Cheap to clone; any thread.
#[derive(Clone)]
pub struct Connection {
    shared: Arc<Shared>,
    /// The ops the builder serves (its `hello`).
    ops: Arc<Vec<String>>,
    /// What the builder decided for this start (its `hello`'s `start`: build_core::channel::Start), an object.
    start: Arc<Value>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection").field("ops", &self.ops).finish_non_exhaustive()
    }
}

/// The next message, at most [`LINE_MAX`] bytes: `None` at the end of the stream, an error, a frame that breaks the
/// rules or a message too long.
fn read_message(r: &mut frame::MessageReader<impl Read>) -> Option<String> {
    String::from_utf8(r.next_message().ok()??).ok()
}

/// `msg` sent as its frames.
fn write_message(mut w: &mut (impl Write + ?Sized), msg: &str) -> std::io::Result<()> {
    frame::write_message(&mut w, frame::BUILDER_JSON, msg.as_bytes())
}

impl Connection {
    /// The channel over `reader` (the builder's answers) and `writer` (the game's requests): `hello` sent and
    /// answered, then a thread of its own reads the rest. Why not, when the builder does not answer `hello` with this
    /// protocol's version.
    pub fn connect(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> Result<Connection, String> {
        Self::connect_then(reader, writer, || {})
    }

    /// [`Connection::connect`], `closed` called on the reader thread once the builder's end closes.
    pub fn connect_then(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        closed: impl FnOnce() + Send + 'static,
    ) -> Result<Connection, String> {
        let mut reader = frame::MessageReader::new(reader, true);
        let mut writer: Box<dyn Write + Send> = Box::new(writer);
        // (with the stamp of the builder that built this game: the one that starts it refuses another's)
        let hello = json!({"id": 1, "op": "hello", "v": VERSION, "stamp": host_sys::info::build_stamp()}).to_string();
        write_message(&mut *writer, &hello).map_err(|e| format!("hello: {e}"))?;
        let (ops, start) = loop {
            let line = read_message(&mut reader).ok_or("the builder closed the channel before answering hello")?;
            let v: Value = serde_json::from_str(&line).map_err(|_| "the builder's answer to hello is no JSON")?;
            if v.get("event").is_some() {
                continue;
            }
            if v["id"] != 1 || v["ok"] != true || v["result"]["v"] != VERSION {
                return Err(format!("the builder did not take hello: {line}"));
            }
            let ops = v["result"]["ops"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>())
                .unwrap_or_default();
            // (what the builder decided for this start: the game works none of it out, so a builder that says none
            // is not one this game can run with)
            let start = v["result"]["start"].clone();
            if !start.is_object() {
                return Err("the builder said no start: an older builder".into());
            }
            break (ops, start);
        };
        let shared = Arc::new(Shared {
            writer: Mutex::new(writer),
            state: Mutex::new(State::default()),
            answered: Condvar::new(),
            next_id: Mutex::new(1),
        });
        let s = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("builder-connection".into())
            .spawn(move || {
                while let Some(line) = read_message(&mut reader) {
                    s.take(&line);
                }
                s.close();
                closed();
            })
            .map_err(|e| format!("its reader thread: {e}"))?;
        Ok(Connection { shared, ops: Arc::new(ops), start: Arc::new(start) })
    }

    /// What the builder decided for this start of `key` ([`said_text`]): `None` when it said nothing of it.
    #[must_use]
    pub fn said(&self, key: &str) -> Option<Vec<u8>> {
        said_text(&self.start, key)
    }

    /// Whether the builder serves `op` (its `hello` named it).
    #[must_use]
    pub fn serves(&self, op: &str) -> bool {
        self.ops.iter().any(|o| o == op)
    }

    /// Whether the channel is closed (the builder ended, or a message was too long or broke the framing).
    #[must_use]
    pub fn closed(&self) -> bool {
        self.shared.lock().closed
    }

    /// Sends `op` with `args` (an object): its id, or the game's own refusal ([`check`]), `unknown_op` for an op the
    /// builder did not name, `closed` when the channel is.
    pub fn request(&self, op: &str, args: Value) -> Result<u64, Refusal> {
        self.request_passing(op, args, None)
    }

    /// [`Connection::request`] with `fd` (Linux) sent beside its one frame (`SCM_RIGHTS`); elsewhere `fd` must be `None`.
    fn request_passing(&self, op: &str, args: Value, fd: Option<i32>) -> Result<u64, Refusal> {
        {
            let st = self.shared.lock();
            check(op, &args, &st.releases)?;
            if st.closed {
                return Err(Refusal::new("closed", "the builder's channel is closed"));
            }
        }
        if !self.serves(op) {
            return Err(Refusal::new("mod_tooling_missing", format!("this builder does not serve {op}")));
        }
        let id = {
            let mut n = self.shared.next_id.lock().unwrap_or_else(PoisonError::into_inner);
            *n += 1;
            *n
        };
        let line = json!({"id": id, "op": op, "args": args}).to_string();
        if line.len() > LINE_MAX {
            return Err(Refusal::new("bad_args", format!("{op}'s arguments are too long")));
        }
        self.shared.lock().pending.insert(id, op.to_owned());
        let sent = {
            let mut w = self.shared.writer.lock().unwrap_or_else(PoisonError::into_inner);
            match fd {
                None => write_message(&mut **w, &line),
                Some(fd) => send_beside(&line, fd),
            }
        };
        if sent.is_err() {
            self.shared.lock().pending.remove(&id);
            self.shared.close();
            return Err(Refusal::new("closed", "the builder's channel is closed"));
        }
        Ok(id)
    }

    /// Sends `op` and waits for its answer (at most half a minute): for the builder's own `restart`.
    pub fn call(&self, op: &str, args: Value) -> Result<Value, Refusal> {
        self.call_for(op, args, CALL_WAIT)
    }

    /// [`Connection::call`], waiting up to `wait` for the answer.
    pub fn call_for(&self, op: &str, args: Value, wait: Duration) -> Result<Value, Refusal> {
        self.call_passing(op, args, None, wait)
    }

    /// [`Connection::call_for`] with `fd` beside the request ([`Connection::request_passing`]).
    fn call_passing(&self, op: &str, args: Value, fd: Option<i32>, wait: Duration) -> Result<Value, Refusal> {
        self.call_id(op, args, fd, wait).1
    }

    /// [`Connection::call_passing`], with the request's id.
    fn call_id(&self, op: &str, args: Value, fd: Option<i32>, wait: Duration) -> (u64, Result<Value, Refusal>) {
        match self.request_passing(op, args, fd) {
            Ok(id) => (id, self.wait_for(op, id, wait)),
            Err(r) => (0, Err(r)),
        }
    }

    fn wait_for(&self, op: &str, id: u64, wait: Duration) -> Result<Value, Refusal> {
        let mut st = self.shared.lock();
        st.calls.insert(id);
        let deadline = std::time::Instant::now() + wait;
        loop {
            if let Some(at) = st.answers.iter().position(|a| a.id == id) {
                st.calls.remove(&id);
                return st.answers.remove(at).map_or_else(|| Err(Refusal::new("failed", "lost")), |a| a.result);
            }
            if st.closed {
                st.calls.remove(&id);
                return Err(Refusal::new("closed", "the builder's channel is closed"));
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                st.pending.remove(&id);
                st.calls.remove(&id);
                return Err(Refusal::new("failed", format!("the builder did not answer {op}")));
            }
            st = self.shared.answered.wait_timeout(st, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// The answers that came since the last call, in their order.
    #[must_use]
    pub fn take_answers(&self) -> Vec<Answer> {
        let mut st = self.shared.lock();
        let (calls, rest): (VecDeque<Answer>, VecDeque<Answer>) =
            std::mem::take(&mut st.answers).into_iter().partition(|a| st.calls.contains(&a.id));
        st.answers = calls;
        rest.into()
    }

    /// `Some` when `profile_changed` came since the last call: whether any of them said a code mod changed.
    #[must_use]
    pub fn take_profile_changed(&self) -> Option<bool> {
        self.shared.lock().profile_changed.take()
    }

    /// The last progress of request `id`: its text and how far (0 to 1).
    #[must_use]
    pub fn progress(&self, id: u64) -> Option<(String, f64)> {
        self.shared.lock().progress.get(&id).cloned()
    }

    /// Whether `id` waits for its answer.
    #[must_use]
    pub fn pending(&self, id: u64) -> bool {
        self.shared.lock().pending.contains_key(&id)
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        let mut st = self.lock();
        st.closed = true;
        // (each request waiting is answered: the page stops waiting)
        let ids: Vec<(u64, String)> = st.pending.drain().collect();
        for (id, op) in ids {
            st.answers.push_back(Answer {
                id,
                op,
                result: Err(Refusal::new("closed", "the builder's channel closed")),
            });
        }
        drop(st);
        self.answered.notify_all();
    }

    /// One message from the builder: an answer to a request waiting, or an event. Anything else is left out (the
    /// builder's messages are data from another program).
    fn take(&self, line: &str) {
        // (Linux: the fds that came beside this message's frames are this message's: taken now, kept or closed)
        #[cfg(unix)]
        let mut fds: Vec<std::os::fd::OwnedFd> =
            PASSED_FDS.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect();
        let Ok(Value::Object(v)) = serde_json::from_str::<Value>(line) else { return };
        // (a reply's fd kept by its request's id; an event's left for the event: a tuple with fds.pop() in it once took
        // and closed every fd, the control bridge's clients' among them, before the pattern looked at the event)
        #[cfg(unix)]
        if let (None, Some(id)) = (v.get("event"), v.get("id").and_then(Value::as_u64))
            && let Some(fd) = fds.pop()
        {
            let mut r = REPLY_FDS.lock().unwrap_or_else(PoisonError::into_inner);
            if r.len() < 8 {
                r.insert(id, fd);
            }
        }
        let mut st = self.lock();
        if let Some(event) = v.get("event").and_then(Value::as_str) {
            let id = v.get("id").and_then(Value::as_u64);
            match (event, id) {
                ("progress", Some(id)) if st.pending.contains_key(&id) => {
                    let text = v.get("text").and_then(Value::as_str).unwrap_or_default().chars().take(200).collect();
                    let fraction = v.get("fraction").and_then(Value::as_f64).or_else(|| {
                        let (d, t) = (v.get("done")?.as_f64()?, v.get("total")?.as_f64()?);
                        (t > 0.0).then(|| d / t)
                    });
                    st.progress.insert(id, (text, fraction.unwrap_or(0.0).clamp(0.0, 1.0)));
                }
                ("control_client", _) => {
                    #[cfg(unix)]
                    control_client(&v, fds.pop());
                    #[cfg(not(unix))]
                    control_client(&v);
                }
                ("mods_changed", _) => {
                    if let Some(fed) = api::watch::FED.get() {
                        fed.push(mods_notices(&v));
                    }
                }
                ("profile_changed", _) => {
                    let code = v.get("code_changed").and_then(Value::as_bool).unwrap_or(false);
                    st.profile_changed = Some(st.profile_changed.unwrap_or(false) || code);
                }
                _ => {}
            }
            return;
        }
        let Some(id) = v.get("id").and_then(Value::as_u64) else { return };
        let Some(op) = st.pending.remove(&id) else { return };
        st.progress.remove(&id);
        let result = if v.get("ok") == Some(&Value::Bool(true)) {
            let r = v.get("result").cloned().unwrap_or(Value::Null);
            learn(&mut st.releases, &op, &r);
            Ok(r)
        } else {
            let s =
                |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().chars().take(400).collect::<String>();
            Err(Refusal { code: s("code"), text: s("text") })
        };
        st.answers.push_back(Answer { id, op, result });
        drop(st);
        self.answered.notify_all();
    }
}

/// The fds that came beside the builder's frames (Linux), until the message they came with is taken.
#[cfg(unix)]
static PASSED_FDS: Mutex<VecDeque<std::os::fd::OwnedFd>> = Mutex::new(VecDeque::new());
/// The fd that came with a reply (Linux: `net_channel`'s), by the request's id, for the call that waits for it.
#[cfg(unix)]
static REPLY_FDS: Mutex<std::collections::BTreeMap<u64, std::os::fd::OwnedFd>> =
    Mutex::new(std::collections::BTreeMap::new());

/// A `control_client` event: the client the builder handed over (Linux the fd beside it; Windows `"handle"`, a
/// handle the builder duplicated into this process) given to the bridge (host/control.c), else closed.
#[allow(unsafe_code)]
#[cfg(unix)]
fn control_client(_v: &serde_json::Map<String, Value>, fd: Option<std::os::fd::OwnedFd>) {
    {
        use std::os::fd::IntoRawFd;
        let Some(fd) = fd else {
            host_sys::log::warn("control: the builder handed a client with no socket beside it: none taken");
            return;
        };
        let raw = fd.into_raw_fd();
        // SAFETY: the bridge takes the fd; when it does not, it is closed here, once.
        if host_sys::builder::control_adopt(raw as isize) {
            host_sys::log::info("control: a client the builder handed over, given to the bridge");
        } else {
            host_sys::log::warn("control: a client the builder handed over refused by the bridge (closed)");
            unsafe { libc::close(raw) };
        }
    }
}
/// [`control_client`] on Windows: the handle the event names.
#[allow(unsafe_code)]
#[cfg(not(unix))]
fn control_client(v: &serde_json::Map<String, Value>) {
    #[cfg(windows)]
    {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        let Some(h) = v.get("handle").and_then(Value::as_u64).filter(|h| *h != 0 && *h <= 0xffff_ffff && h & 3 == 0)
        else {
            return;
        };
        // SAFETY: a handle the builder duplicated into this process for this event alone.
        if !host_sys::builder::control_adopt(h as isize) {
            drop(unsafe { OwnedHandle::from_raw_handle(h as usize as _) });
        }
    }
}

/// Linux: the channel's socket read as datagrams, an fd beside one kept in [`PASSED_FDS`] (at most 8 waiting; more
/// are closed).
#[cfg(unix)]
struct PassReader(std::fs::File);

#[cfg(unix)]
impl Read for PassReader {
    #[allow(unsafe_code)]
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        let mut iov = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
        let mut ctl = [0u64; 8];
        // SAFETY: a zeroed msghdr is a valid empty one; its pointers outlive the call; the control messages are walked
        // with the kernel's macros inside what recvmsg wrote, each fd taken once and owned.
        unsafe {
            let mut m: libc::msghdr = std::mem::zeroed();
            m.msg_iov = &raw mut iov;
            m.msg_iovlen = 1;
            m.msg_control = ctl.as_mut_ptr().cast();
            m.msg_controllen = std::mem::size_of_val(&ctl) as _;
            let n = libc::recvmsg(self.0.as_raw_fd(), &raw mut m, libc::MSG_CMSG_CLOEXEC);
            if n < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut c = libc::CMSG_FIRSTHDR(&raw const m);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(c).cast::<libc::c_int>();
                    let k = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<libc::c_int>();
                    for i in 0..k {
                        let fd = OwnedFd::from_raw_fd(std::ptr::read_unaligned(data.add(i)));
                        let mut q = PASSED_FDS.lock().unwrap_or_else(PoisonError::into_inner);
                        if q.len() < 8 {
                            q.push_back(fd);
                        }
                    }
                }
                c = libc::CMSG_NXTHDR(&raw const m, c);
            }
            if m.msg_flags & libc::MSG_TRUNC != 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "a datagram longer than a frame"));
            }
            Ok(n as usize)
        }
    }
}

/// A `mods_changed` event's notices (build_driver::mods_watch): each path under `mods/` that is a plain one (names
/// between `/`, none empty, `.` or `..`, no `\\`), at most 256, then the list's, and an overflow when the builder said
/// so or the event is not one.
fn mods_notices(v: &serde_json::Map<String, Value>) -> Vec<host_sys::watch::Notice> {
    use host_sys::watch::Notice;
    let plain = |p: &str| {
        !p.is_empty()
            && p.len() <= 1024
            && !p.contains('\\')
            && p.split('/').all(|n| !n.is_empty() && n != "." && n != "..")
    };
    let paths = v.get("paths").and_then(Value::as_array);
    let mut out: Vec<Notice> = Vec::new();
    let broken = paths.is_none_or(|p| p.len() > 256 || p.iter().any(|x| !x.as_str().is_some_and(plain)));
    if broken || v.get("overflow") == Some(&Value::Bool(true)) {
        out.push(Notice::Overflow);
    } else if let Some(p) = paths {
        out.extend(p.iter().filter_map(Value::as_str).map(|x| Notice::Root(x.to_owned())));
    }
    if v.get("list") == Some(&Value::Bool(true)) {
        out.push(Notice::List);
    }
    out
}

/// The releases a `search` (`mods[].latest`) or `details` (`versions[]`) answer lists: what the game may install.
fn learn(releases: &mut HashSet<Release>, op: &str, r: &Value) {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let mut add = |id: Option<String>, source: Option<String>, v: &Value| {
        if let (Some(id), Some(source), Some(version), Some(sha256)) = (id, source, s(v, "version"), s(v, "sha256")) {
            releases.insert(Release { id, source, version, sha256 });
        }
    };
    match op {
        "search" => {
            for m in r.get("mods").and_then(Value::as_array).into_iter().flatten() {
                if let Some(latest) = m.get("latest") {
                    add(s(m, "id"), s(m, "source"), latest);
                }
            }
        }
        "details" => {
            for v in r.get("versions").and_then(Value::as_array).into_iter().flatten() {
                add(s(r, "id"), s(r, "source"), v);
            }
        }
        _ => {}
    }
}

/// The game's own rules for what it sends (mod-ops.md, "What the game may not do"): `refused` with why.
pub fn check(op: &str, args: &Value, releases: &HashSet<Release>) -> Result<(), Refusal> {
    let refused = |why: String| Err(Refusal::new("refused", why));
    if !GAME_OPS.contains(&op) {
        return refused(format!("the game does not send {op}"));
    }
    let Some(a) = args.as_object() else { return refused(format!("{op}'s arguments are not an object")) };
    let urlish = |v: &Value| v.as_str().is_some_and(|s| s.contains("://") || s.starts_with("git@"));
    match op {
        "install" | "update" => {
            let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_owned);
            let (Some(id), Some(source), Some(version), Some(sha256)) =
                (s("id"), s("source"), s("version"), s("sha256"))
            else {
                return refused(format!("{op} names the release whole: id, source, version and sha256"));
            };
            if a.len() != 4 {
                return refused(format!("{op} takes id, source, version and sha256 alone"));
            }
            if !releases.contains(&Release { id: id.clone(), source, version: version.clone(), sha256 }) {
                return refused(format!("{id} {version} is no release the builder listed"));
            }
        }
        "remove" if a.keys().any(|k| k != "id") => return refused("remove takes the mod's id alone".into()),
        "set_mods" if a.keys().any(|k| k != "mods") => return refused("set_mods takes mods alone".into()),
        "open" if a.len() != 1 || !a.get("what").is_some_and(Value::is_string) => {
            return refused("open takes what alone, a connection or a path".into());
        }
        "trust" if a.len() != 3 || ["id", "key", "value"].iter().any(|k| !a.get(*k).is_some_and(Value::is_string)) => {
            return refused("trust takes id, key and value alone, three strings".into());
        }
        "mods_watch" if !a.is_empty() => return refused("mods_watch takes nothing".into()),
        "net_channel" if !a.is_empty() => return refused("net_channel takes nothing".into()),
        "reconnect" if a.len() != 1 || !a.get("slot").is_some_and(|v| matches!(v.as_str(), Some("pads" | "files"))) => {
            return refused("reconnect takes slot alone, pads or files".into());
        }
        "save_download"
            if !a.get("name").is_some_and(Value::is_string)
                || a.get("show").is_some_and(|v| !v.is_boolean())
                || a.keys().any(|k| !["name", "show", "handle"].contains(&k.as_str())) =>
        {
            return refused("save_download takes name, show (and on Windows handle) alone".into());
        }
        "bug_report"
            if ["version", "gpu", "options"].iter().any(|k| !a.get(*k).is_some_and(Value::is_string))
                || a.keys().any(|k| !["version", "gpu", "options", "handle"].contains(&k.as_str())) =>
        {
            return refused("bug_report takes version, gpu, options (and on Windows handle) alone".into());
        }
        "settings_write"
            if a.len() != 1
                || !(a.get("text").and_then(Value::as_str).is_some_and(|t| t.len() <= SETTINGS_MAX)
                    || a.get("keep").and_then(Value::as_str) == Some("unreadable")) =>
        {
            return refused(format!(
                "settings_write takes text alone, at most {SETTINGS_MAX} bytes, or keep: unreadable"
            ));
        }
        "message_box"
            if a.keys().any(|k| k != "title" && k != "text") || !a.get("text").is_some_and(Value::is_string) =>
        {
            return refused("message_box takes a title and a text alone".into());
        }
        "clip_cursor" if a.len() != 1 || !a.get("on").is_some_and(Value::is_boolean) => {
            return refused("clip_cursor takes on alone, true or false".into());
        }
        "perf_send" if a.len() != 1 || !a.get("path").is_some_and(Value::is_string) => {
            return refused("perf_send takes path alone, a summary's file".into());
        }
        "request_trust" if a.keys().any(|k| k != "id" && k != "permissions") => {
            return refused("request_trust takes the mod's id and the permissions to grant".into());
        }
        "search" | "details" if a.get("source").is_some_and(urlish) => {
            return refused(format!("{op} names a source the builder has, never a URL"));
        }
        _ => {}
    }
    Ok(())
}

/// The builder's `open` (a connection under Claysong's pages, or a log or bug report's file or folder; the builder's rule,
/// build_driver::game_ops): 1 opened, 0 not (refused, busy or failed), -1 when the game has no channel to a builder.
/// The renderer's `MkwVkHost` (host/rx_backend.c) and the host's callers, any thread but a frame's (it waits for the answer).
///
/// # Safety
///
/// `what` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_open(what: *const core::ffi::c_char) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    if what.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let Ok(what) = unsafe { core::ffi::CStr::from_ptr(what) }.to_str() else { return 0 };
    match l.call("open", json!({ "what": what })) {
        Ok(_) => 1,
        Err(r) if r.code == "mod_tooling_missing" => -1,
        Err(r) => {
            host_sys::log::info(&format!("open: not opened ({}: {})", r.code, r.text));
            0
        }
    }
}

/// The builder's `message_box` (build_driver::channel: the game's warning shown by the builder, the sandboxed game
/// running no program for it): 1 shown, 0 not (refused, or none could be shown), -1 when the game has no channel to a
/// builder (the host shows it itself, host/posix/win32_posix.c MessageBoxA). Any thread but a frame's: it waits until
/// the box is closed (up to the call's wait).
///
/// # Safety
///
/// `title` and `text` are each null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_message_box(
    title: *const core::ffi::c_char,
    text: *const core::ffi::c_char,
) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    if !l.serves("message_box") {
        return -1;
    }
    let s = |p: *const core::ffi::c_char| {
        // SAFETY: the caller's contract.
        (!p.is_null()).then(|| unsafe { core::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned())
    };
    match l.call("message_box", json!({ "title": s(title).unwrap_or_default(), "text": s(text).unwrap_or_default() })) {
        Ok(r) => core::ffi::c_int::from(r.get("shown").and_then(Value::as_bool).unwrap_or(false)),
        Err(r) => {
            host_sys::log::info(&format!("message box: not shown by the builder ({}: {})", r.code, r.text));
            0
        }
    }
}

/// How long `clip_cursor` waits for the builder's answer, on the window's thread.
const CLIP_WAIT: Duration = Duration::from_secs(1);

/// The builder's `clip_cursor` (build_driver::channel, build_core::cursor_clip): the cursor held in the game's window
/// in front (`on` not 0), or the builder's clip let go, for a confined game whose own `ClipCursor` Windows refuses
/// (an AppContainer has no `WINSTA_WRITEATTRIBUTES`): 1 held, 0 not (let go, or refused: the log says why), -1 when
/// the game has no channel to a builder that serves it. host/display.c's `mouse_capture`, the window's thread (it waits
/// for the answer).
#[unsafe(no_mangle)]
pub extern "C" fn game_builder_clip_cursor(on: core::ffi::c_int) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    if !l.serves("clip_cursor") {
        return -1;
    }
    // (a second at most: the window's thread waits, and a late answer changes nothing the game keeps: it lets go
    // whenever it asked, and the builder lets go only its own clip)
    match l.call_for("clip_cursor", json!({ "on": on != 0 }), CLIP_WAIT) {
        Ok(r) => core::ffi::c_int::from(r.get("held").and_then(Value::as_bool).unwrap_or(false)),
        Err(r) => {
            host_sys::log::info(&format!("cursor: not held by the builder ({}: {})", r.code, r.text));
            0
        }
    }
}

/// The builder's `trust` (build_driver::game_ops: kept only when it narrows the profile's `trust.json`, a grant taken
/// back): 1 kept, 0 not, -1 when the game has no channel to a builder. `host/game_host.h` `hos_trust_set`, any thread
/// but a frame's (it waits for the answer).
///
/// # Safety
///
/// `id`, `key` and `value` are each null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_trust(
    id: *const core::ffi::c_char,
    key: *const core::ffi::c_char,
    value: *const core::ffi::c_char,
) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    // SAFETY: the caller's contract.
    let text = |p: *const core::ffi::c_char| {
        (!p.is_null()).then(|| unsafe { core::ffi::CStr::from_ptr(p) }.to_str().ok()).flatten()
    };
    let (Some(id), Some(key), Some(value)) = (text(id), text(key), text(value)) else { return 0 };
    match l.call("trust", json!({ "id": id, "key": key, "value": value })) {
        Ok(_) => 1,
        Err(r) if r.code == "mod_tooling_missing" => -1,
        Err(r) => {
            host_sys::log::info(&format!("trust: {id}: {key} not kept ({}: {})", r.code, r.text));
            0
        }
    }
}

/// The builder's `perf_send` (build_driver::game_ops: a summary of the game folder's `perf_pending/` posted to the
/// stamp's address): the HTTP status, 0 none (refused, busy or no answer), -1 when the game has no channel to a builder
/// or the stamp names no address. `path` is made whole here. The renderer's sender thread, through `MkwVkHost` (it waits
/// up to 45 s: curl's 30 and the channel's).
///
/// # Safety
///
/// `path` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_perf_send(path: *const core::ffi::c_char) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    if path.is_null() {
        return 0;
    }
    // SAFETY: the caller's contract.
    let Ok(path) = unsafe { core::ffi::CStr::from_ptr(path) }.to_str() else { return 0 };
    // (made whole here, as the builder checks it against the game folder's perf_pending/: Linux's links resolved,
    // Windows' GetFullPathNameW's form)
    #[cfg(unix)]
    let whole = std::fs::canonicalize(path);
    #[cfg(not(unix))]
    let whole = std::path::absolute(path);
    let Some(path) = whole.ok().and_then(|p| p.to_str().map(str::to_owned)).filter(|p| p.len() <= 4096) else {
        return 0;
    };
    match l.call_for("perf_send", json!({ "path": path }), Duration::from_secs(45)) {
        Ok(v) => v.get("status").and_then(Value::as_u64).and_then(|s| core::ffi::c_int::try_from(s).ok()).unwrap_or(0),
        Err(r) if r.code == "mod_tooling_missing" || r.code == "none" => -1,
        Err(r) => {
            host_sys::log::info(&format!("perf_send: not sent ({}: {})", r.code, r.text));
            0
        }
    }
}

/// The channel's socket (Linux; -1 none), for a request with an fd beside it.
#[cfg(unix)]
static SOCK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// `msg` sent as one frame on the channel's socket with `fd` beside it (Linux; the caller holds the writer's lock, so
/// no other frame comes between). A message longer than one frame is refused.
#[cfg(unix)]
#[allow(unsafe_code)]
fn send_beside(msg: &str, fd: i32) -> std::io::Result<()> {
    let sock = SOCK.load(std::sync::atomic::Ordering::Acquire);
    let Some(frame) = frame::put(frame::BUILDER_JSON, 0, msg.as_bytes()) else {
        return Err(std::io::Error::other("one frame at most"));
    };
    if sock < 0 {
        return Err(std::io::Error::other("no socket"));
    }
    let mut iov = libc::iovec { iov_base: frame.as_ptr() as *mut libc::c_void, iov_len: frame.len() };
    let mut ctl = [0u64; 4];
    // SAFETY: a zeroed msghdr is a valid empty one; every pointer set below outlives the sendmsg call; the control
    // message is written with the kernel's macros inside ctl, which holds one descriptor's.
    let w = unsafe {
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = &raw mut iov;
        m.msg_iovlen = 1;
        m.msg_control = ctl.as_mut_ptr().cast();
        m.msg_controllen = libc::CMSG_SPACE(core::mem::size_of::<libc::c_int>() as u32) as _;
        let c = libc::CMSG_FIRSTHDR(&raw const m);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(core::mem::size_of::<libc::c_int>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>(), fd);
        libc::sendmsg(sock, &raw const m, libc::MSG_NOSIGNAL)
    };
    if w == frame.len() as isize { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}
#[cfg(not(unix))]
fn send_beside(_msg: &str, _fd: i32) -> std::io::Result<()> {
    Err(std::io::Error::other("no fd travels beside a frame here"))
}

/// The builder's `save_download` (build_driver::game_ops): `size` bytes at `data` saved as `name` (a name of Claysong's,
/// `claysong-<...>.zip`) in the player's Downloads folder, the folder opened when `show`. The bytes go as a file of the
/// game's own, never a path: Linux a memory file beside the request; Windows a temporary file the builder duplicates
/// the handle of. 1 saved (`where`: 0 Downloads, 1 the home folder; `dir`, `cap` bytes, the folder), 0 not, -1 no
/// channel to a builder. The renderer's `MkwVkHost`, any thread but a frame's.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `data` points at `size` readable bytes (or `size` is 0); `dir` is null
/// or points at `cap` writable bytes; `where_` is null or points at a writable c_int.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_save_download(
    name: *const core::ffi::c_char,
    data: *const core::ffi::c_void,
    size: usize,
    show: core::ffi::c_int,
    dir: *mut core::ffi::c_char,
    cap: usize,
    where_: *mut core::ffi::c_int,
) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    if name.is_null() || (data.is_null() && size > 0) || size > 64 << 20 {
        return 0;
    }
    // SAFETY: the caller's contract.
    let Ok(name) = unsafe { core::ffi::CStr::from_ptr(name) }.to_str() else { return 0 };
    let bytes: &[u8] = if size == 0 {
        &[]
    } else {
        // SAFETY: the caller's contract: size readable bytes at data.
        unsafe { core::slice::from_raw_parts(data.cast::<u8>(), size) }
    };
    let Some(file) = download_file(bytes) else { return 0 };
    #[cfg(not(windows))]
    let args = json!({ "name": name, "show": show != 0 });
    #[cfg(windows)]
    let args = {
        use std::os::windows::io::AsRawHandle;
        json!({ "name": name, "show": show != 0, "handle": file.as_raw_handle() as usize as u64 })
    };
    #[cfg(unix)]
    let fd = {
        use std::os::fd::AsRawFd;
        Some(file.as_raw_fd())
    };
    #[cfg(not(unix))]
    let fd = None;
    let r = l.call_passing("save_download", args, fd, CALL_WAIT);
    drop(file);
    match r {
        Ok(v) => {
            let folder = v.get("dir").and_then(Value::as_str).unwrap_or_default();
            if !dir.is_null() && cap > folder.len() {
                // SAFETY: the caller's contract: cap writable bytes at dir; len + 1 <= cap.
                unsafe {
                    core::ptr::copy_nonoverlapping(folder.as_ptr(), dir.cast::<u8>(), folder.len());
                    *dir.add(folder.len()) = 0;
                }
            }
            if !where_.is_null() {
                let w = v.get("where").and_then(Value::as_u64).unwrap_or(0);
                // SAFETY: the caller's contract.
                unsafe { *where_ = core::ffi::c_int::from(w == 1) };
            }
            1
        }
        Err(r) if r.code == "mod_tooling_missing" => -1,
        Err(r) => {
            host_sys::log::info(&format!("save_download: not saved ({}: {})", r.code, r.text));
            0
        }
    }
}

/// The builder's `bug_report` (build_driver::game_ops, build_driver::bug_report): the Insert menu's Bug report written by
/// the builder from what only the game knows (`version`, `gpu`, `options`: NUL-terminated texts) and the picture
/// (`size` bytes of a PNG at `picture`, none when `size` is 0), passed as `save_download`'s file is; the builder adds
/// this PC, the switches and the logs, and opens the folder. 1 written (the folder, relative to the game folder's
/// diagnostics, in `dir`, `cap` bytes), 0 not (why in `dir`), -1 no channel to a builder. The renderer's `MkwVkHost`,
/// any thread but a frame's.
///
/// # Safety
///
/// `version`, `gpu` and `options` are null or NUL-terminated strings; `picture` points at `size` readable bytes (or
/// `size` is 0); `dir` is null or points at `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_builder_bug_report(
    version: *const core::ffi::c_char,
    gpu: *const core::ffi::c_char,
    options: *const core::ffi::c_char,
    picture: *const core::ffi::c_void,
    size: usize,
    dir: *mut core::ffi::c_char,
    cap: usize,
) -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    let text = |p: *const core::ffi::c_char| {
        if p.is_null() {
            return String::new();
        }
        // SAFETY: the caller's contract.
        unsafe { core::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned()
    };
    let put = |what: &str| {
        if !dir.is_null() && cap > 0 {
            let n = what.len().min(cap - 1);
            // SAFETY: the caller's contract: cap writable bytes at dir; n + 1 <= cap.
            unsafe {
                core::ptr::copy_nonoverlapping(what.as_ptr(), dir.cast::<u8>(), n);
                *dir.add(n) = 0;
            }
        }
    };
    let bytes: &[u8] = if size == 0 || picture.is_null() || size > 32 << 20 {
        &[]
    } else {
        // SAFETY: the caller's contract: size readable bytes at picture.
        unsafe { core::slice::from_raw_parts(picture.cast::<u8>(), size) }
    };
    let file = (!bytes.is_empty()).then(|| download_file(bytes)).flatten();
    #[allow(unused_mut)]
    let mut args = json!({ "version": text(version), "gpu": text(gpu), "options": text(options) });
    #[cfg(windows)]
    if let Some(f) = &file {
        use std::os::windows::io::AsRawHandle;
        args["handle"] = json!(f.as_raw_handle() as usize as u64);
    }
    #[cfg(unix)]
    let fd = {
        use std::os::fd::AsRawFd;
        file.as_ref().map(AsRawFd::as_raw_fd)
    };
    #[cfg(not(unix))]
    let fd = None;
    let r = l.call_passing("bug_report", args, fd, CALL_WAIT);
    drop(file);
    match r {
        Ok(v) => {
            put(v.get("dir").and_then(Value::as_str).unwrap_or_default());
            1
        }
        Err(r) if r.code == "mod_tooling_missing" => -1,
        Err(r) => {
            host_sys::log::info(&format!("bug report: not written ({}: {})", r.code, r.text));
            put(&r.text);
            0
        }
    }
}

/// The download's bytes in a file of the game's own: Linux a memory file; Windows a temporary file that goes when its
/// last handle closes (the builder's copy included).
#[cfg(unix)]
#[allow(unsafe_code)]
fn download_file(bytes: &[u8]) -> Option<std::fs::File> {
    use std::os::fd::FromRawFd;
    // SAFETY: a plain call with a NUL-terminated name; the descriptor is owned by the File below.
    let fd = unsafe { libc::memfd_create(c"claysong-download".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    // SAFETY: fd is new and owned by nothing else.
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    f.write_all(bytes).ok()?;
    Some(f)
}
#[cfg(windows)]
fn download_file(bytes: &[u8]) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // (FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, shared for delete so the builder's copy may hold it; the
    // container's own temp folder)
    let path = std::env::temp_dir().join(format!("claysong-download-{}-{:x}.zip", std::process::id(), rand_tick()));
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .attributes(0x100)
        .custom_flags(0x0400_0000)
        .share_mode(0x7)
        .open(path)
        .ok()?;
    f.write_all(bytes).ok()?;
    Some(f)
}
#[cfg(windows)]
fn rand_tick() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
}

/// The builder's `net_channel` (build_driver::net): a channel of mods' network engine, the builder's, for host/net_engine.c's
/// connection: Linux its fd (the fd beside the reply), Windows its pipe handle's value; -1 none (no builder, one served
/// already, or it failed). host/net_engine.c's connection (`bnet_use_builder`), any thread but a frame's.
#[unsafe(no_mangle)]
#[allow(unsafe_code)]
pub extern "C" fn game_builder_net_channel() -> core::ffi::c_int {
    let Some(l) = connection() else { return -1 };
    let (id, r) = l.call_id("net_channel", json!({}), None, CALL_WAIT);
    #[cfg(unix)]
    let fd = REPLY_FDS.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    let Ok(v) = r else { return -1 };
    #[cfg(unix)]
    {
        use std::os::fd::IntoRawFd;
        let _ = v;
        fd.map_or(-1, IntoRawFd::into_raw_fd)
    }
    #[cfg(not(unix))]
    {
        let _ = id;
        v.get("handle").and_then(Value::as_u64).and_then(|h| core::ffi::c_int::try_from(h).ok()).unwrap_or(-1)
    }
}

/// The builder's `reconnect` (build_core::sandbox_windows, build_core::sandbox_linux): a new connection for `slot`
/// ([`slots::GAME_BUILDER_PADS_SLOT`] or [`slots::GAME_BUILDER_FILES_SLOT`]) whose last one dropped: Windows its pipe
/// end's handle value, duplicated into this process; Linux its socket's fd, beside the reply. -1 none (no builder, not
/// one of those slots, or the builder made enough already). `game/game.h` `game_builder_reconnect`, any thread but a
/// frame's.
#[unsafe(no_mangle)]
pub extern "C" fn game_builder_reconnect(slot: core::ffi::c_int) -> core::ffi::c_longlong {
    let name = match usize::try_from(slot) {
        Ok(slots::GAME_BUILDER_PADS_SLOT) => "pads",
        Ok(slots::GAME_BUILDER_FILES_SLOT) => "files",
        _ => return -1,
    };
    let Some(l) = connection() else { return -1 };
    if !l.serves("reconnect") {
        return -1;
    }
    let (id, r) = l.call_id("reconnect", json!({ "slot": name }), None, CALL_WAIT);
    #[cfg(unix)]
    let fd = REPLY_FDS.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    let Ok(v) = r else { return -1 };
    #[cfg(unix)]
    {
        use std::os::fd::IntoRawFd;
        let _ = v;
        fd.map_or(-1, |f| core::ffi::c_longlong::from(f.into_raw_fd()))
    }
    #[cfg(not(unix))]
    {
        let _ = id;
        v.get("handle")
            .and_then(Value::as_u64)
            .and_then(|h| core::ffi::c_longlong::try_from(h).ok())
            .filter(|&h| h > 0)
            .unwrap_or(-1)
    }
}

/// Whether the builder serves mods' network for the game (its `net_channel`): host/net_engine.c's connection then asks it
/// (`bnet_use_builder`), never an engine in the game.
#[unsafe(no_mangle)]
pub extern "C" fn game_builder_net_running() -> core::ffi::c_int {
    core::ffi::c_int::from(connection().is_some_and(|l| !l.closed() && l.serves("net_channel")))
}

static CONNECTION: OnceLock<Option<Connection>> = OnceLock::new();

/// The channel's ends the host claimed (the tests': theirs, [`testing::ENDS`]).
#[cfg(not(test))]
fn take_ends() -> Option<(i64, i64)> {
    host_sys::builder::take_ends()
}

#[cfg(test)]
fn take_ends() -> Option<(i64, i64)> {
    testing::ENDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
}

/// The channel when it serves `op`, opened now when it is not yet ([`start`]): the settings file is written before
/// `game_init` (the host's C and the renderer open the settings first, and a settings.ini read once is written at
/// once), and the confined game cannot write the profile's settings folder itself.
fn serving(op: &str) -> Option<&'static Connection> {
    start().filter(|l| !l.closed() && l.serves(op))
}

/// The run's channel to its builder, opened once, at its first use: the host's C asks what the builder decided
/// ([`game_builder_said`], its settings file first) before `game_init`. The ends the host claimed at the start, `hello`
/// said. `None` when the game has none, or it could not be used (said in the log).
pub fn start() -> Option<&'static Connection> {
    CONNECTION.get_or_init(|| {
        let (rd, wr) = take_ends()?;
        // (the builder is the game: its end closing means it ended, and the game ends with it, its saves already
        // written as nn_fs writes them)
        #[cfg(unix)]
        if let Ok(fd) = i32::try_from(rd) {
            SOCK.store(fd, std::sync::atomic::Ordering::Release);
        }
        let opened = ends(rd, wr).and_then(|(r, w)| {
            // (Linux: the builder's fds beside its frames kept: a control bridge client)
            #[cfg(unix)]
            let r = PassReader(r);
            Connection::connect_then(r, w, || {
                host_sys::log::info("the builder ended: the game ends with it");
                host_sys::run::quit(0);
            })
        });
        match opened {
            Ok(l) => {
                host_sys::log::info(&format!("mods: the builder's channel is open ({} ops)", l.ops.len()));
                // (hot reload's notices from the builder, which watches the profile for the game: api::watch::Fed)
                if l.serves("mods_watch") {
                    let _ = api::watch::FED.set(api::watch::Fed::new(Box::new(|| {
                        connection().is_some_and(|l| l.call("mods_watch", json!({})).is_ok())
                    })));
                }
                Some(l)
            }
            Err(why) => {
                host_sys::log::info(&format!("the builder's channel cannot be used ({why}): the game does not start"));
                None
            }
        }
    })
    .as_ref()
}

/// The settings file the builder said in `hello` (the one its `settings_write` writes: a served channel's is its
/// profile's).
fn said_path(l: &Connection) -> Option<std::path::PathBuf> {
    let bytes = l.said("settings")?;
    #[cfg(unix)]
    let path = Some(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(bytes).into());
    #[cfg(not(unix))]
    let path = String::from_utf8(bytes).ok().map(Into::into);
    path
}

/// The most bytes of the settings file the builder writes (`settings_write`, build_driver::channel).
pub const SETTINGS_MAX: usize = 512 << 10;

/// The settings file's `text` written by the builder (its `settings_write`: the profile's `settings/settings.toml`,
/// whole and durably), when the game's file is that one and the builder serves it: `None` when the game writes it
/// itself (no builder, or another file: `--options`, a game folder's own), else whether it was written.
#[must_use]
pub fn settings_write(path: &std::path::Path, text: &str) -> Option<std::io::Result<()>> {
    let l = serving("settings_write")?;
    let theirs = said_path(l)?;
    let same = |a: &std::path::Path, b: &std::path::Path| {
        a == b || std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(a, b)| a == b)
    };
    if !same(path, &theirs) {
        return None;
    }
    Some(l.call("settings_write", json!({ "text": text })).map(|_| ()).map_err(|r| std::io::Error::other(r.text)))
}

/// The settings file the game cannot read kept beside itself as `settings.toml.unreadable` by the builder (its
/// `settings_write` with `keep: unreadable`: the confined game reads the profile's settings folder alone), when the
/// game's file is the profile's and the builder serves it: `None` when the game keeps it itself, else whether it was kept.
#[must_use]
pub fn settings_keep_unreadable(path: &std::path::Path) -> Option<bool> {
    let l = serving("settings_write")?;
    let theirs = said_path(l)?;
    let same = |a: &std::path::Path, b: &std::path::Path| {
        a == b || std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(a, b)| a == b)
    };
    same(path, &theirs).then(|| l.call("settings_write", json!({ "keep": "unreadable" })).is_ok())
}

/// The run's channel, `None` when it has none or [`start`] did not run.
#[must_use]
pub fn connection() -> Option<&'static Connection> {
    CONNECTION.get().and_then(Option::as_ref)
}

/// The host's end as files, the caller's from now on: the one socket (the host hands it as both values), and a
/// copy of it to write on.
#[cfg(unix)]
fn ends(rd: i64, wr: i64) -> Result<(std::fs::File, std::fs::File), String> {
    use std::os::fd::FromRawFd as _;
    let Ok(fd) = i32::try_from(rd) else { return Err("not a descriptor".into()) };
    if rd != wr {
        return Err("not one socket".into());
    }
    // SAFETY: the host handed the descriptor over (bc_take) and keeps no copy: it is owned by this File from now.
    let rd = unsafe { std::fs::File::from_raw_fd(fd) };
    let wr = rd.try_clone().map_err(|e| format!("its copy: {e}"))?;
    Ok((rd, wr))
}

/// The host's ends as files, the caller's from now on.
#[cfg(windows)]
fn ends(rd: i64, wr: i64) -> Result<(std::fs::File, std::fs::File), String> {
    use std::os::windows::io::{FromRawHandle as _, RawHandle};
    let handle = |h: i64| -> Result<RawHandle, String> {
        isize::try_from(h).map(|h| h as RawHandle).map_err(|_| "not handles".to_string())
    };
    let (rd, wr) = (handle(rd)?, handle(wr)?);
    // SAFETY: the host handed both handles over (bc_take) and keeps no copy: each is owned by one File from now.
    Ok(unsafe { (std::fs::File::from_raw_handle(rd), std::fs::File::from_raw_handle(wr)) })
}

#[cfg(test)]
mod mods_notices_tests {
    use super::*;
    use host_sys::watch::Notice;

    #[test]
    fn a_mods_changed_event_is_notices_and_a_bad_one_an_overflow() {
        let ev = |v: Value| mods_notices(v.as_object().unwrap());
        assert_eq!(
            ev(json!({"paths": ["a/main.js", "b.zip"], "list": true, "overflow": false})),
            vec![Notice::Root("a/main.js".into()), Notice::Root("b.zip".into()), Notice::List]
        );
        assert_eq!(ev(json!({"paths": ["../x"], "list": false})), vec![Notice::Overflow]);
        assert_eq!(ev(json!({"paths": [], "overflow": true})), vec![Notice::Overflow]);
        assert_eq!(ev(json!({"list": false})), vec![Notice::Overflow]);
    }
}

#[cfg(test)]
mod message_box_tests {
    use super::*;

    /// The game asks the builder for its message boxes (the sandboxed game runs no program): a title and a text alone.
    #[test]
    fn the_game_sends_a_message_box_with_its_title_and_text_alone() {
        let none = HashSet::new();
        assert!(GAME_OPS.contains(&"message_box"));
        assert!(check("message_box", &json!({"title": "Claysong", "text": "out of memory"}), &none).is_ok());
        assert!(check("message_box", &json!({"text": "t"}), &none).is_ok());
        assert!(check("message_box", &json!({"title": "t"}), &none).is_err(), "no text");
        assert!(check("message_box", &json!({"text": "t", "url": "x"}), &none).is_err(), "nothing else");
    }

    #[test]
    fn the_game_asks_the_cursor_held_with_on_alone() {
        let none = HashSet::new();
        assert!(GAME_OPS.contains(&"clip_cursor"));
        assert!(check("clip_cursor", &json!({"on": true}), &none).is_ok());
        assert!(check("clip_cursor", &json!({"on": false}), &none).is_ok());
        assert!(check("clip_cursor", &json!({"on": 1}), &none).is_err(), "a boolean");
        assert!(check("clip_cursor", &json!({}), &none).is_err(), "on given");
        assert!(check("clip_cursor", &json!({"on": true, "rect": [0, 0, 9, 9]}), &none).is_err(), "no rectangle");
    }
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
