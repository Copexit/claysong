//! Script mods: the Engine trait, QuickJS-ng behind its own small bindings, budgets and faults, TypeScript through oxc,
//! source maps.
//!
//! game/DESIGN.md says what this crate owns and how it fits with the others ("The script engine", "Threads").
//!
//! - [`engine`]: the [`Engine`] and [`Runtime`] traits, the boundary between the API and an interpreter;
//! - [`host`]: [`QuickJsHost`], the engine as the loader drives it (`api::script::ScriptHost`);
//! - [`content`]: [`ContentModules`], a mod's content module run once at the start (`api::script::ContentRunner`);
//! - [`runtime`]: QuickJS-ng's runtime of one mod, its budgets and faults ([`QuickJs`], [`QjsRuntime`]);
//! - `bind`: the adapter between a script and the API's generated tables (values, calls, events, filters, promises,
//!   the prelude); [`modules`]: what a script imports; [`natives`]: the native parts of Claysong's own JavaScript;
//! - `export`: one mod's call of another's export, in the callee's runtime (the together step's);
//! - [`limits`], [`budget`], [`error`]: every limit of the sandbox, the accounting of budgets and faults, the errors;
//! - [`watchdog`]: the one thread that has a runtime whose call is past its budget look at its deadline;
//! - [`heap`]: a mod's heap counter, which its interpreter and its workers' charge;
//! - [`files`]: a mod's own files as its runtime reads them;
//! - [`ts`]: TypeScript compiled with oxc (an ordinary dependency, called from Rust), and its cache;
//!   [`sourcemap`]: a fault's stack line named by the module's map;
//! - `qjs`: QuickJS-ng (`third_party/quickjs-ng`, compiled by `build.rs` with the shim `shim/qjs_shim.c`) behind a safe
//!   layer; the only module with `unsafe`, each block with its `SAFETY:` line. The allow is on that module alone, so the
//!   compiler holds every other module to the workspace's `unsafe_code = "deny"`.

pub(crate) mod bind;
pub mod budget;
pub mod content;
pub mod engine;
pub mod error;
pub mod eval;
pub(crate) mod export;
pub mod files;
pub mod heap;
pub mod host;
pub mod limits;
pub mod modules;
pub mod natives;
#[allow(unsafe_code)]
pub(crate) mod qjs;
pub mod runtime;
pub(crate) mod sha256;
pub mod sites;
pub mod sourcemap;
pub mod testing;
pub mod ts;
pub mod watchdog;
pub mod worker;

pub use content::ContentModules;
pub use engine::{
    Deadline, Engine, EngineError, Fault, FaultKind, HeapStats, InterruptHandle, Limits, Runtime, RuntimeHost,
};
pub use host::{QuickJsHost, ReportPoll, TestPoll};
pub use natives::{NATIVES, NativeGroup, NativeSpec};
pub use runtime::{HostHooks, InspectNumbers, ModStats, QjsRuntime, QuickJs, ServiceHooks};
