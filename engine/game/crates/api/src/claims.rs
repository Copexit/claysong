//! Claims at run time (spec 9.8): what only one mod may own at a time, taken by the call that needs it and given back
//! when its handle is released or the mod stops. API 0.1 has two: `camera` (`camera.override`) and `input.pad` (an
//! exclusive `input.pad.intercept`).
//!
//! A manifest's `claims` are the resolver's: two loading mods that declare one claim are both kept off before the game
//! starts. This registry is the run-time half: a mod may take a claim it did not declare while no other running mod
//! holds it or declares it (a claim a mod declares is kept for it, so the first mod to call cannot take what another
//! mod was promised), and a second claimant is refused with `ClaimError` naming the holder. A mod may take a claim it
//! holds again: it is counted, and given back with its last release. Main thread only; the Mods tab reads each mod's
//! note from the published snapshot.

use std::collections::BTreeMap;

use game_sites::MainThread;

use crate::error::{ApiError, ErrorClass};

/// Claims held at once.
pub const CLAIMS: usize = 16;
/// The most bytes of a claim's name.
pub const CLAIM_MAX: usize = 127;

#[derive(Debug, Clone)]
struct Held {
    holder: String,
    count: u32,
}

/// The claims registry.
#[derive(Debug, Default)]
pub struct Claims {
    held: BTreeMap<String, Held>,
    /// The claims each pending or running mod declares (the loader's).
    declared: BTreeMap<String, Vec<String>>,
    /// The last claim each mod was refused, for its note (kept for the session, at most [`CLAIMS`] mods).
    refused: Vec<(String, String)>,
}

impl Claims {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A mod that starts (or waits to) declares these claims.
    pub fn declare(&mut self, id: &str, claims: &[String]) {
        if claims.is_empty() {
            self.declared.remove(id);
        } else {
            self.declared.insert(id.to_owned(), claims.to_vec());
        }
    }

    /// A mod that no longer starts or runs declares none.
    pub fn undeclare(&mut self, id: &str) {
        self.declared.remove(id);
    }

    /// A pending or running mod other than `except` that declares `claim`.
    #[must_use]
    pub fn declarer(&self, claim: &str, except: &str) -> Option<&str> {
        self.declared
            .iter()
            .find(|(id, c)| id.as_str() != except && c.iter().any(|x| x == claim))
            .map(|(id, _)| id.as_str())
    }

    /// The holder of `claim` now.
    #[must_use]
    pub fn holder(&self, claim: &str) -> Option<&str> {
        self.held.get(claim).map(|h| h.holder.as_str())
    }

    /// Mod `id` takes `claim`: `ClaimError` naming the holder (its first field) when another holds or declares it.
    pub fn take(&mut self, _main: &MainThread, id: &str, claim: &str) -> Result<(), ApiError> {
        if claim.len() > CLAIM_MAX {
            return Err(ApiError::argument(format!("a claim's name is at most {CLAIM_MAX} bytes")));
        }
        if let Some(h) = self.held.get_mut(claim)
            && h.holder == id
        {
            h.count += 1;
            return Ok(());
        }
        let who =
            self.held.get(claim).map(|h| h.holder.clone()).or_else(|| self.declarer(claim, id).map(str::to_owned));
        if let Some(who) = who {
            let text = format!("Refused the claim {claim}: {who} holds it.");
            if let Some(r) = self.refused.iter_mut().find(|(m, _)| m == id) {
                r.1 = text;
            } else if self.refused.len() < CLAIMS {
                self.refused.push((id.to_owned(), text));
            } else if let Some(last) = self.refused.last_mut() {
                *last = (id.to_owned(), text);
            }
            host_sys::log::warn(&format!(
                "script runtime: {id} asked for the claim {claim}, which {who} holds: refused"
            ));
            return Err(ApiError::new(ErrorClass::Claim, format!("{who} holds the claim {claim}")).with_field(0, who));
        }
        if self.held.len() >= CLAIMS {
            return Err(ApiError::new(ErrorClass::Claim, "no room for another claim")
                .with_field(0, "(no room for another claim)"));
        }
        self.held.insert(claim.to_owned(), Held { holder: id.to_owned(), count: 1 });
        host_sys::log::info(&format!("script runtime: {id} takes the claim {claim}"));
        Ok(())
    }

    /// Mod `id` releases `claim` once: given back at its last release.
    pub fn release(&mut self, _main: &MainThread, id: &str, claim: &str) {
        let Some(h) = self.held.get_mut(claim) else { return };
        if h.holder != id {
            return;
        }
        h.count -= 1;
        if h.count == 0 {
            self.held.remove(claim);
            host_sys::log::info(&format!("script runtime: {id} gives back the claim {claim}"));
        }
    }

    /// A mod stopped: every claim it holds is free.
    pub fn gone(&mut self, id: &str) {
        let mine: Vec<String> = self.held.iter().filter(|(_, h)| h.holder == id).map(|(c, _)| c.clone()).collect();
        for c in mine {
            host_sys::log::info(&format!("script runtime: {id} stopped: the claim {c} is free"));
            self.held.remove(&c);
        }
        self.declared.remove(id);
    }

    /// The claims a mod holds, in order.
    #[must_use]
    pub fn held_by(&self, id: &str) -> Vec<&str> {
        self.held.iter().filter(|(_, h)| h.holder == id).map(|(c, _)| c.as_str()).collect()
    }

    /// What the Mods tab says of a mod's claims: what it holds, and the last it was refused.
    #[must_use]
    pub fn note(&self, id: &str) -> String {
        let held = self.held_by(id);
        let mut out = if held.is_empty() { String::new() } else { format!("Holds the claim {}.", held.join(", ")) };
        if let Some((_, r)) = self.refused.iter().find(|(m, _)| m == id) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(r);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_counted_and_declared_claims_kept() {
        let main = MainThread::for_tests();
        let mut c = Claims::new();
        c.declare("b/cam", &["camera".into()]);
        let e = c.take(&main, "a/x", "camera").unwrap_err();
        assert_eq!(e.class, ErrorClass::Claim);
        assert_eq!(e.fields[0].as_deref(), Some("b/cam"));
        assert_eq!(c.note("a/x"), "Refused the claim camera: b/cam holds it.");
        c.take(&main, "b/cam", "camera").unwrap();
        c.take(&main, "b/cam", "camera").unwrap();
        c.release(&main, "b/cam", "camera");
        assert_eq!(c.holder("camera"), Some("b/cam"), "given back with its last release");
        assert_eq!(c.note("b/cam"), "Holds the claim camera.");
        c.gone("b/cam");
        assert_eq!(c.holder("camera"), None);
        c.take(&main, "a/x", "camera").unwrap();
    }
}
