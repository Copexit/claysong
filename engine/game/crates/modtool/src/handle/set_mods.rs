//! `set_mods` `{mods: [{id, on}]}`: the profile's mods in a new order with their switches.
//!
//! Stricter than the builder's own `set_mods` (#2286): the list names every mod of the profile once, nothing else. An
//! id the profile does not have is `not_found`; an id twice, or a mod left out, `refused` (a mod goes in by `install`
//! and out by `remove`); keys other than `id` and `on` are `bad_args` already (`ops::ModOn`). Each entry is kept whole,
//! its `"on"` alone set: `granted` and the other keys stay, and `trust.json` is never opened. Under the profile's edit
//! lock. The answer is the profile's mods as they now are; when they changed, a `profile_changed` event, with
//! `code_changed` when a code mod (its own sites or ExeFS patches: the loader's code files) was switched or moved
//! among the code mods that are on, which needs a build.

use std::path::Path;

use serde_json::Value;

use crate::cx::BuilderCx;
use crate::modhook::Task;
use crate::ops::{OpError, SetMods};
use crate::profile::{self, Entry, Profile};

pub(crate) fn run(task: &Task<'_>, cx: &BuilderCx<'_>, args: &SetMods) -> Result<Value, OpError> {
    let dir = profile::dir_of(cx)?;
    let order: Vec<(String, bool)> = args.mods.iter().map(|m| (m.id.clone(), m.on)).collect();
    // (each switch the list changes, by the Mods tab's rules, the same as mod enable's and disable's: checked under
    // the lock, after the list itself is; a refusal writes nothing)
    let refused = std::cell::RefCell::new(None);
    let edited = profile::edit(&dir, |p| {
        let before = p.clone();
        p.reorder(&order)?;
        for (id, on) in &order {
            if let Err(e) = crate::service::switch_allowed(cx, &dir, id, before.entry(id), *on) {
                *refused.borrow_mut() = Some(e);
                return Err(profile::ProfileError::Refused(String::new()));
            }
        }
        Ok((before, p.clone()))
    });
    if let Some(e) = refused.into_inner() {
        return Err(e);
    }
    let (before, after) = edited?;
    if before.to_text() != after.to_text() {
        task.profile_changed(code_on(cx, &dir, &before) != code_on(cx, &dir, &after));
    }
    Ok(after.summary())
}

/// The ids of the code mods that are on, in order: what a build takes from the list.
fn code_on(cx: &BuilderCx<'_>, dir: &Path, p: &Profile) -> Vec<String> {
    p.mods().iter().filter(|e| e.on() && is_code(cx, dir, e)).map(Entry::id).collect()
}

/// Whether a mod has code of its own. One whose files cannot be read is taken as code: a restart offered for nothing
/// is better than code left waiting without a word.
fn is_code(cx: &BuilderCx<'_>, dir: &Path, e: &Entry) -> bool {
    let code =
        profile::files_of(cx, dir, e).and_then(|f| profile::manifest_of(&f).and_then(|m| profile::code_of(&f, &m)));
    !matches!(code, Ok(c) if c.is_empty())
}
