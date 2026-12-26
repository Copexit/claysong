//! The ops' handlers, one module each: what [`crate::modhook::perform`] runs for an op. Each takes the
//! [`crate::modhook::Task`], the builder's context and the op's arguments, and answers the op's result
//! (docs/dev/reference/mod-ops.md).

pub(crate) mod resolve;
pub(crate) mod set_mods;
pub(crate) mod trust;

#[cfg(test)]
mod tests;
