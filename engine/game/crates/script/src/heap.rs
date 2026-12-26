//! A mod's heap counter: every allocation of its interpreter, and of its workers' interpreters, is charged to one
//! counter against one limit (64 MB: [`crate::limits::HEAP_LIMIT`]). What the host keeps for a mod outside its
//! interpreter (a worker's queued messages, a call to another mod waiting) is charged to the same counter.
//!
//! The counter is the API's ([`api::call::HeapCounter`]), so a service can hold a [`api::call::HeapCharge`] of a mod's
//! heap without depending on the interpreter.

pub use api::call::{HeapCharge, HeapCounter};
