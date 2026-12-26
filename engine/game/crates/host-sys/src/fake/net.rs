//! The stand-in host's network engine: what a test scripts. Each kind is available or not ([`set_available`]); with
//! the engine on ([`set_engine`], the default once a kind is available) grants and opens are taken and recorded, and
//! the events a test pushes ([`push`], [`push_gone`]) come back from polls in order.

use std::cell::RefCell;
use std::collections::VecDeque;

use crate::net::{Grant, Kind, NetEvent, Open, Poll};

#[derive(Default)]
struct Engine {
    available: [bool; 3],
    engine: Option<bool>,
    grants: Vec<(u32, Grant)>,
    opens: Vec<(u32, u32, Open)>,
    sends: Vec<(u32, bool, Vec<u8>)>,
    closes: Vec<(u32, i32, String)>,
    events: VecDeque<Poll>,
}

thread_local! {
    static NET: RefCell<Engine> = RefCell::new(Engine::default());
}

fn with<R>(f: impl FnOnce(&mut Engine) -> R) -> R {
    NET.with(|n| f(&mut n.borrow_mut()))
}

/// Empties this thread's engine: no kind available, nothing recorded.
pub fn reset() {
    with(|n| *n = Engine::default());
}

/// Whether `kind` can be had.
pub fn set_available(kind: Kind, on: bool) {
    with(|n| n.available[kind as usize] = on);
}

/// Whether grants and opens are taken (`false`: answered "no engine"). Unset, they are while any kind is available.
pub fn set_engine(on: bool) {
    with(|n| n.engine = Some(on));
}

/// An event for a later poll.
pub fn push(ev: NetEvent) {
    with(|n| n.events.push_back(Poll::Event(ev)));
}

/// The engine goes, at that point of the polls.
pub fn push_gone() {
    with(|n| n.events.push_back(Poll::Gone));
}

/// Every grant sent: (the mod's number, the grant), oldest first.
#[must_use]
pub fn grants() -> Vec<(u32, Grant)> {
    with(|n| n.grants.clone())
}

/// Every open sent: (the mod's number, the connection's, what it asked), oldest first.
#[must_use]
pub fn opens() -> Vec<(u32, u32, Open)> {
    with(|n| n.opens.clone())
}

/// Every send: (the connection, binary, the bytes).
#[must_use]
pub fn sends() -> Vec<(u32, bool, Vec<u8>)> {
    with(|n| n.sends.clone())
}

/// Every close: (the connection, the code, the reason).
#[must_use]
pub fn closes() -> Vec<(u32, i32, String)> {
    with(|n| n.closes.clone())
}

fn engine_on(n: &Engine) -> bool {
    n.engine.unwrap_or_else(|| n.available.iter().any(|a| *a))
}

pub(crate) fn available(kind: Kind) -> bool {
    with(|n| n.available[kind as usize])
}

pub(crate) fn grant(no: u32, g: &Grant) -> bool {
    with(|n| {
        let on = engine_on(n);
        if on {
            n.grants.push((no, g.clone()));
        }
        on
    })
}

pub(crate) fn open(no: u32, conn: u32, o: &Open) -> bool {
    with(|n| {
        let on = engine_on(n);
        if on {
            n.opens.push((no, conn, o.clone()));
        }
        on
    })
}

pub(crate) fn send(conn: u32, binary: bool, data: &[u8]) -> bool {
    with(|n| {
        let on = engine_on(n);
        if on {
            n.sends.push((conn, binary, data.to_vec()));
        }
        on
    })
}

pub(crate) fn close(conn: u32, code: i32, reason: &str) -> bool {
    with(|n| {
        let on = engine_on(n);
        if on {
            n.closes.push((conn, code, reason.to_owned()));
        }
        on
    })
}

pub(crate) fn poll() -> Poll {
    with(|n| n.events.pop_front().unwrap_or(Poll::None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{self, EventKind, NetResult};

    #[test]
    fn a_scripted_engine_records_and_answers_in_order() {
        crate::fake::reset();
        assert!(!net::available(Kind::WebSocket));
        assert!(!net::grant(1, &Grant::nothing("a/b")), "no kind available: no engine");
        set_available(Kind::Ipc, true);
        assert!(net::available(Kind::Ipc) && !net::available(Kind::Fetch));
        assert!(net::grant(1, &Grant { id: "a/b".into(), ipc: vec!["pipe:x".into()], ..Grant::default() }));
        assert_eq!(grants()[0].1.ipc, vec!["pipe:x".to_string()]);
        let ev = NetEvent {
            kind: EventKind::Closed,
            conn: 3,
            result: NetResult::Failed,
            status: 0,
            code: 1006,
            binary: false,
            url: None,
            headers: None,
            protocol: None,
            reason: Some("gone".into()),
            data: Vec::new(),
        };
        push(ev.clone());
        push_gone();
        assert_eq!(net::poll(), Poll::Event(ev));
        assert_eq!(net::poll(), Poll::Gone);
        assert_eq!(net::poll(), Poll::None);
        assert_eq!(NetResult::from_code(NetResult::Timeout.code()), NetResult::Timeout);
        assert_eq!(NetResult::from_code(99).name(), "failed");
    }
}
