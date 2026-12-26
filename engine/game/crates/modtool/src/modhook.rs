//! The mod operations' one dispatcher, for every front end (docs/dev/reference/mod-ops.md):
//!
//! - the game, over the builder's channel (#2286's hook): the builder reads a request line, makes a [`Request`] and
//!   calls [`serve`], which takes the game as untrusted ([`Caller::Game`]);
//! - the launcher, over `mod serve` (`cmd/serve.rs`), and a person at `mod <command>`: [`perform`] with
//!   [`Caller::Cli`], the player's own trust.
//!
//! A handler gets a [`Task`]: its request (the id, the cancel flag) and the events sink. A long handler checks
//! [`Task::check`] between its steps, so a `cancel` (the builder's, for this request's id), a Ctrl-C or a closed
//! stdin stops it with `cancelled`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::cx::BuilderCx;
use crate::handle;
use crate::ops::{Caller, Event, Op, OpError};

/// The most bytes of a request's arguments (as JSON): far more than any op takes (a thousand mods' `set_mods` is about
/// 40 KB); more is `bad_args`, before anything reads them.
pub const ARGS_MAX: usize = 256 * 1024;

/// One request, as the builder (or `mod serve`) received it: `{"id": N, "op": "...", "args": {...}}`, with the flag
/// its `cancel` sets.
#[derive(Debug, Clone)]
pub struct Request {
    /// The request's id: its answer and its events carry it.
    pub id: u64,
    /// The op's name.
    pub op: String,
    /// Its arguments, as the line carried them.
    pub args: Value,
    /// Set by the builder on `cancel` for this id (the channel), Ctrl-C or a closed stdin (the CLI), or by `mod
    /// serve` on its own `cancel`. The holder keeps a clone per pending request.
    pub cancelled: Arc<AtomicBool>,
}

impl Request {
    /// A request with a cancel flag of its own, not set.
    #[must_use]
    pub fn new(id: u64, op: impl Into<String>, args: Value) -> Self {
        Self { id, op: op.into(), args, cancelled: Arc::default() }
    }

    /// Whether it was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

/// What a handler is given: the request, who asks, and where its events go.
pub struct Task<'a> {
    /// The request.
    pub req: &'a Request,
    /// Who asks.
    pub caller: Caller,
    events: &'a dyn Fn(Event),
}

impl std::fmt::Debug for Task<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Task").field("req", &self.req).field("caller", &self.caller).finish_non_exhaustive()
    }
}

impl<'a> Task<'a> {
    /// A task of `req` for `caller`, its events to `events`.
    pub fn new(req: &'a Request, caller: Caller, events: &'a dyn Fn(Event)) -> Self {
        Self { req, caller, events }
    }

    /// Whether it was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.req.is_cancelled()
    }

    /// `cancelled` when it was cancelled: a handler's check between its steps (`task.check()?`).
    pub fn check(&self) -> Result<(), OpError> {
        if self.is_cancelled() { Err(OpError::new("cancelled", format!("{} cancelled", self.req.op))) } else { Ok(()) }
    }

    /// A `progress` event: `done` of `total` (0: not known).
    pub fn progress(&self, text: impl Into<String>, done: u64, total: u64) {
        (self.events)(Event::Progress { id: self.req.id, text: text.into(), done, total });
    }

    /// A `profile_changed` event: the profile's mods changed (`code_changed`: a code mod among them).
    pub fn profile_changed(&self, code_changed: bool) {
        (self.events)(Event::ProfileChanged { code_changed });
    }
}

/// The op a request names, its arguments read: `bad_args` past [`ARGS_MAX`] or for arguments the op does not take,
/// `unknown_op` for a name no op has.
pub fn parse(req: &Request) -> Result<Op, OpError> {
    let size = serde_json::to_vec(&req.args).map_or(usize::MAX, |b| b.len());
    if size > ARGS_MAX {
        return Err(OpError::new("bad_args", format!("{}: its arguments are over {ARGS_MAX} bytes", req.op)));
    }
    let request = serde_json::json!({ "op": req.op, "args": req.args });
    serde_json::from_value(request).map_err(|e| {
        if e.to_string().starts_with("unknown variant") {
            OpError::new("unknown_op", format!("no op {}", req.op))
        } else {
            OpError::new("bad_args", format!("{}: {e}", req.op))
        }
    })
}

/// Answers one request the game sent over the builder's channel (#2286's hook): the reply's `result`, or its error.
/// Its events (`progress`, `profile_changed`, then `done`) go to `events` as it runs. The game is untrusted
/// ([`Caller::Game`]).
pub fn serve(req: &Request, cx: &BuilderCx<'_>, events: &dyn Fn(Event)) -> Result<Value, OpError> {
    let op = parse(req)?;
    perform(Caller::Game, req, op, cx, events)
}

/// Performs an op for `caller`: the one path the channel, `mod serve` and the commands share. A `done` event with
/// the request's id ends it; its answer follows.
pub fn perform(
    caller: Caller,
    req: &Request,
    op: Op,
    cx: &BuilderCx<'_>,
    events: &dyn Fn(Event),
) -> Result<Value, OpError> {
    let task = Task::new(req, caller, events);
    let out = task.check().and_then(|()| match op {
        Op::SetMods(a) => handle::set_mods::run(&task, cx, &a),
        Op::RequestTrust(a) => handle::trust::run(&task, cx, &a),
        Op::Resolve(a) => handle::resolve::run(&task, cx, &a),
        op => {
            let cancelled = || task.is_cancelled();
            let env =
                crate::service::Env { cx, net: crate::net::system(cx), id: req.id, events, cancelled: &cancelled };
            crate::service::perform(caller, op, &env)
        }
    });
    events(Event::Done { id: req.id });
    out
}
