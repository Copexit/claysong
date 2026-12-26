//! `resolve` `{mods: [{id, version?}]}`: the load order of a set of mods and what keeps any of them from loading, by
//! the game loader's own resolver (api::loader::resolve, the one the game runs at its start): the launcher's Play step
//! asks before it starts a game.
//!
//! The mods the resolver may choose from are the store's (every release it holds) and the profile's own (`mods/`).
//! The answer: `{order: [id], missing: [...], conflicts: [...], api: [...]}`, each item of the last three with the
//! loader's `code` (`dependency-missing`, `claim`, ...) and its `text`:
//!
//! - `missing`: `{id, needs, range}`: a mod not there at all, or at the pinned version (`needs` itself), or one it
//!   requires that is missing, off, does not load or loads at a version it does not take (`range` the dependency's,
//!   `*` any);
//! - `conflicts`: `{a, b, why}`: two mods that cannot load together (incompatible, a claim, a cycle), or a mod and
//!   what this game lacks (its build, an API feature: `b` names it);
//! - `api`: `{id, wants}`: written for another API (`wants` its `major.minor`) or another Claysong release.
//!
//! The Claysong release is the version folder's (`claysong_version.txt`'s `version=`); without one, a mod's need of a
//! release is not checked.

use std::path::Path;

use api::loader::resolve::{self, Input, ListEntry, OffReason};
use api::manifest::{DepOp, ModManifest, Version};
use serde_json::{Value, json};

use crate::cx::BuilderCx;
use crate::modhook::Task;
use crate::ops::{OpError, ResolveArgs};
use crate::profile::{self, Profile};

pub(crate) fn run(task: &Task<'_>, cx: &BuilderCx<'_>, args: &ResolveArgs) -> Result<Value, OpError> {
    for (i, m) in args.mods.iter().enumerate() {
        if args.mods[..i].iter().any(|o| o.id == m.id) {
            return Err(OpError::new("bad_args", format!("resolve: {} is named twice", m.id)));
        }
    }
    let mut installed = profile::store_manifests(cx);
    if let Some(dir) = &cx.profile_dir {
        let p = Profile::read(dir)?;
        for e in p.mods() {
            task.check()?;
            // (a mod whose files cannot be read is not there, as for the loader)
            if let Ok(m) = profile::files_of(cx, dir, e).and_then(|f| profile::manifest_of(&f)) {
                installed.push(m);
            }
        }
    }
    // (one per id and version: the store's before the profile's copy of the same release)
    let mut unique: Vec<&ModManifest> = Vec::new();
    for m in &installed {
        if !unique.iter().any(|u| u.id == m.id && u.version == m.version) {
            unique.push(m);
        }
    }
    let list: Vec<ListEntry<'_>> =
        args.mods.iter().map(|m| ListEntry { id: &m.id, enabled: true, version: m.version.as_deref() }).collect();
    let release = cx.version_dir.as_deref().and_then(claysong_release);
    let input = Input {
        installed: &unique,
        list: &list,
        // (not known: the highest, and its refusals left out below)
        claysong: release.unwrap_or_else(|| Version::new(65_535, 65_535, 65_535)),
        api: api_version(),
        game_build: None,
        features: None,
    };
    let r = resolve::resolve(&input);
    let order: Vec<&str> = r.order.iter().map(|&i| unique[i].id.as_str()).collect();
    let (mut missing, mut conflicts, mut api) = (Vec::new(), Vec::new(), Vec::new());
    for off in &r.off {
        let other = off.other.clone();
        let base = |v: Value| -> Value {
            let mut v = v;
            v["code"] = off.reason.code().into();
            v["text"] = off.reason.text().into();
            v
        };
        let manifest = unique.iter().find(|m| m.id == off.id);
        match off.reason {
            OffReason::NotInstalled | OffReason::VersionNotInstalled => {
                let pinned = args.mods.iter().find(|m| m.id == off.id).and_then(|m| m.version.clone());
                missing
                    .push(base(json!({"id": off.id, "needs": off.id, "range": pinned.unwrap_or_else(|| "*".into())})));
            }
            OffReason::DependencyMissing
            | OffReason::DependencyVersion
            | OffReason::DependencyDisabled
            | OffReason::DependencyFailed => {
                let range = other.as_deref().and_then(|o| manifest.and_then(|m| range_of(m, o)));
                missing.push(base(json!({"id": off.id, "needs": other, "range": range.unwrap_or_else(|| "*".into())})));
            }
            OffReason::Incompatible
            | OffReason::Claim
            | OffReason::Cycle
            | OffReason::GameBuild
            | OffReason::Feature => {
                conflicts.push(base(json!({"a": off.id, "b": other, "why": off.reason.code()})));
            }
            OffReason::Api => {
                let wants = manifest.and_then(|m| m.api).map(|(a, b)| format!("{a}.{b}"));
                api.push(base(json!({"id": off.id, "wants": wants})));
            }
            OffReason::Claysong if release.is_some() => {
                let wants = manifest.and_then(|m| range_of(m, "claysong")).map(|r| format!("claysong {r}"));
                api.push(base(json!({"id": off.id, "wants": wants})));
            }
            OffReason::Claysong => {}
        }
    }
    Ok(json!({ "order": order, "missing": missing, "conflicts": conflicts, "api": api }))
}

/// A dependency's range on `id` as its manifest says it (`>= 1.2.0`, `*` for any).
fn range_of(m: &ModManifest, id: &str) -> Option<String> {
    let d = m.dependencies.iter().find(|d| d.id == id)?;
    let op = match d.op {
        DepOp::Any => return Some("*".into()),
        DepOp::Lt => "<",
        DepOp::Le => "<=",
        DepOp::Eq => "=",
        DepOp::Ge => ">=",
        DepOp::Gt => ">",
    };
    Some(format!("{op} {}", d.version))
}

/// This Claysong's API version, `(major, minor)`.
pub(crate) fn api_version() -> (u32, u32) {
    let mut p = api::bindings::API_VERSION.split('.').map(|n| n.trim().parse::<u32>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0))
}

/// The Claysong release of a version folder: its game folder's `claysong_version.txt` (`builds/default/`, else the
/// folder itself), its `version=` line (`v4.0.0`, `4.0.0 (...)`).
pub(crate) fn claysong_release(version_dir: &Path) -> Option<Version> {
    [version_dir.join("builds").join("default"), version_dir.to_path_buf()].iter().find_map(|d| {
        let text = std::fs::read_to_string(d.join("claysong_version.txt")).ok()?;
        let v = text.lines().find_map(|l| l.trim().strip_prefix("version="))?;
        let r = v.split(" (").next().unwrap_or("").trim();
        Version::parse(r.strip_prefix('v').unwrap_or(r), false)
    })
}
