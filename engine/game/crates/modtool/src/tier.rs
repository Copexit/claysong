//! A release's safety tier, as `search` and `details` give it: its risk (the riskiest of its permissions, by the
//! schema's tiers: `low`, `medium`, `high`, `unsafe`), whether it is of the unsafe tier, and whether it replaces game
//! files (its `romfs/`, as the release says).

use api::bindings::Risk;
use api::manifest::permission;

use crate::repo::Release;

/// The rank of a risk, low first.
fn rank(r: Risk) -> u8 {
    match r {
        Risk::Low => 0,
        Risk::Medium => 1,
        Risk::High => 2,
        Risk::Unsafe => 3,
    }
}

/// A risk's name.
#[must_use]
pub fn name(r: Risk) -> &'static str {
    match r {
        Risk::Low => "low",
        Risk::Medium => "medium",
        Risk::High => "high",
        Risk::Unsafe => "unsafe",
    }
}

/// The riskiest of the permissions (`low` for none). A permission the schema does not have is `unsafe`: nothing
/// unknown is called safe.
#[must_use]
pub fn risk_of(permissions: &[String]) -> Risk {
    permissions
        .iter()
        .map(|p| permission::info(p).map_or(Risk::Unsafe, |i| i.risk))
        .max_by_key(|r| rank(*r))
        .unwrap_or(Risk::Low)
}

/// A release's tier as JSON's keys: `risk`, `unsafe`, `replaces_game_files`.
#[must_use]
pub fn of(r: &Release) -> (&'static str, bool, bool) {
    let risk = risk_of(&r.permissions);
    (name(risk), risk == Risk::Unsafe, r.replaces_game_files)
}

/// Whether a release is of the unsafe tier.
#[must_use]
pub fn is_unsafe(r: &Release) -> bool {
    risk_of(&r.permissions) == Risk::Unsafe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_riskiest_permission_decides() {
        let s = |v: &[&str]| v.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        assert_eq!(name(risk_of(&[])), "low");
        assert_eq!(risk_of(&s(&["exefs"])), Risk::Unsafe);
        assert_eq!(risk_of(&s(&["no-such-permission"])), Risk::Unsafe, "unknown is never safe");
        let r = Release { permissions: s(&["exefs"]), replaces_game_files: true, ..Release::default() };
        assert_eq!(of(&r), ("unsafe", true, true));
    }
}
