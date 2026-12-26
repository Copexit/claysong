//! The boundary between the mod API and an interpreter (game/DESIGN.md, "The script engine"): an [`Engine`] makes a
//! [`Runtime`] for each mod (and each of its workers, and its content module); the runtime runs its entry and its
//! callbacks within their [`Deadline`]s, reports what went wrong as a [`Fault`], and gives the watchdog an
//! [`InterruptHandle`] (`Send`). The only engine is QuickJS-ng ([`crate::runtime::QuickJs`]); the API's values cross as
//! `api::Value`, and an engine never knows a service.

use std::path::PathBuf;
use std::sync::Arc;

use api::{CallbackId, Context, ModId, Value};

pub use crate::budget::Deadline;
pub use crate::error::{EngineError, Fault, FaultKind};
pub use crate::heap::HeapCounter;
pub use crate::watchdog::InterruptHandle;

/// The limits a runtime is made with: the C's (`crate::limits`), which a test may make smaller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of the mod's heap (its workers' included).
    pub heap: usize,
    /// Bytes of the interpreter's stack check.
    pub stack: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { heap: crate::limits::HEAP_LIMIT, stack: crate::limits::STACK }
    }
}

/// What a runtime is for: whose, where its modules are, where its code runs.
#[derive(Debug, Clone)]
pub struct RuntimeHost {
    /// The mod's id.
    pub id: ModId,
    /// The name its log lines and faults give it: the id, or "\<id> (worker 1, gen.js)" for a worker.
    pub label: String,
    /// The mod's folder: its modules are read from it only.
    pub root: PathBuf,
    /// Where its code runs: the mod's own runtime, a worker, or the content module.
    pub context: Context,
    /// A system mod the build's table trusts: its faults are logged as errors, its TypeScript never comes from the
    /// cache.
    pub system: bool,
    /// The heap counter it charges: its mod's (a worker's), or `None` for a counter of its own.
    pub heap: Option<Arc<HeapCounter>>,
}

impl RuntimeHost {
    /// A mod's own runtime.
    #[must_use]
    pub fn for_mod(id: ModId, root: PathBuf, system: bool) -> Self {
        Self { label: id.to_string(), id, root, context: Context::Mod, system, heap: None }
    }
}

/// How much of its heap a runtime uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapStats {
    /// Bytes in use (its mod's counter: a worker's are its mod's).
    pub used: usize,
    /// The most it may.
    pub limit: usize,
}

/// An interpreter, which makes one runtime per mod.
pub trait Engine {
    /// The runtimes it makes.
    type Runtime: Runtime;
    /// A runtime: its context with the language cuts, the API's modules and the frozen built-ins.
    fn create(&self, limits: &Limits, host: RuntimeHost) -> Result<Self::Runtime, EngineError>;
}

/// One mod's interpreter, entered on one thread at a time, one call at a time.
pub trait Runtime {
    /// The entry module (a path inside the mod's folder), its imports included, run within `deadline`.
    fn run_entry(&mut self, path: &str, deadline: Deadline) -> Result<(), Fault>;
    /// A kept callback called with `args`, then the jobs it queued, within `deadline`: its result.
    fn call(&mut self, callback: CallbackId, args: &[Value], deadline: Deadline) -> Result<Value, Fault>;
    /// Its heap's use.
    fn heap(&self) -> HeapStats;
    /// Its garbage collector run now.
    fn collect(&mut self);
    /// The handle another thread interrupts it with.
    fn interrupt_handle(&self) -> InterruptHandle;
}
