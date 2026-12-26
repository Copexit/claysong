//! The crate's errors: why a runtime could not be made ([`EngineError`]), and what went wrong in a mod's code
//! ([`Fault`]). Each has a stable [`code`](Fault::code) that never changes meaning: a log, the control bridge or a test
//! may compare it, so a kind keeps its number for good and a new one takes the next.

/// Why an engine could not make a runtime, or start one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    /// The interpreter could not be made (out of memory).
    #[error("its runtime could not be made (out of memory)")]
    NoMemory,
    /// The API could not be set up in the context.
    #[error("{0}")]
    Bind(String),
    /// The prelude failed.
    #[error("the prelude failed: {0}")]
    Prelude(String),
}

impl EngineError {
    /// The stable code.
    #[must_use]
    pub fn code(&self) -> u16 {
        match self {
            EngineError::NoMemory => 1,
            EngineError::Bind(_) => 2,
            EngineError::Prelude(_) => 3,
        }
    }
}

/// What kind of fault a callback made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FaultKind {
    /// It threw.
    Threw,
    /// The interrupt stopped it: past its CPU budget, or past the wall clock's hang guard (seconds).
    Interrupted,
    /// An allocation was refused: its heap is at its limit.
    OutOfMemory,
    /// It ran past its budget where nothing interrupts it (a builtin, the API's own code).
    OverBudget,
    /// A promise was rejected and nothing handled it.
    Rejection,
    /// The mod's script ran past its frame's budget.
    Frame,
    /// The mod is stopped (or was cancelled): nothing of it runs.
    Stopped,
    /// Its entry module did not load or hero.
    Entry,
    /// What the host made for it could not be made (out of memory).
    Host,
}

impl FaultKind {
    /// The stable code.
    #[must_use]
    pub fn code(self) -> u16 {
        match self {
            FaultKind::Threw => 1,
            FaultKind::Interrupted => 2,
            FaultKind::OutOfMemory => 3,
            FaultKind::OverBudget => 4,
            FaultKind::Rejection => 5,
            FaultKind::Frame => 6,
            FaultKind::Stopped => 7,
            FaultKind::Entry => 8,
            FaultKind::Host => 9,
        }
    }
}

/// A fault of a mod's code: where it was (the callback, "the frame"), and what it was, in the words the log says.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("fault in {at}: {what}")]
pub struct Fault {
    /// Its kind.
    pub kind: FaultKind,
    /// Where: "claysong/game frame listener", "the frame", "its entry".
    pub at: String,
    /// What: "TypeError: x is undefined (at f (src/main.ts:2:5))".
    pub what: String,
}

impl Fault {
    /// A fault.
    pub fn new(kind: FaultKind, at: impl Into<String>, what: impl Into<String>) -> Self {
        Self { kind, at: at.into(), what: what.into() }
    }

    /// The stable code (its kind's).
    #[must_use]
    pub fn code(&self) -> u16 {
        self.kind.code()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_says_where_and_what() {
        let f = Fault::new(FaultKind::Threw, "its entry", "Error: x");
        assert_eq!(f.to_string(), "fault in its entry: Error: x");
        assert_eq!(f.code(), 1);
        assert_eq!(EngineError::Prelude("no".into()).to_string(), "the prelude failed: no");
    }
}
