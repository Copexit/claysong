//! `request_trust` `{id, permissions?}`: the builder's own confirmation window asks the player to trust a mod of the profile, and
//! the answer is the player's alone. The game, the launcher and the command line ask this way; none records trust
//! itself.
//!
//! What trust is, exactly as the game's loader reads it (api::loader::trust):
//!
//! - its code accepted: `trust.json`'s `"accepted"` set to `api::loader::code_hash` of its code files (its
//!   `sites.toml`, and with `exefs` its ExeFS patches and code modules: `api::loader::folder_code_files`);
//! - the unsafe tier's permissions its `mod.toml` requires (`memory.read`, `memory.write`, `hooks.unsafe`, `native`,
//!   `exefs`) granted: `trust.json`'s `"granted"`, the ones it had kept. Optional ones stay the game's prompt's.
//!
//! The safe tier's grants (the entry's `"granted"` in `profile.json`) are written only when `permissions` names them
//! (the Mods tab's permission page, with a channel). The game is untrusted, so the list is checked before anything is
//! shown: at most [`TRUST_PERMISSIONS_MAX`] names, each a permission the schema knows (else `bad_args`) and one the
//! mod's `mod.toml` declares, required or optional (else `refused`): nothing it did not declare is ever granted. Each
//! grant asked is a fact of the window; only Accept writes it (an unsafe one into `trust.json`, a safe one into the
//! entry's `"granted"`). A mod already trusted as it is now is answered `{accepted: true}` without asking. The window shows the
//! mod's name and id, its version, where it came from, its content hash, its code hash and files, and its permissions:
//! asked, granted already, granted on Accept. On Accept the files are read again under the profile's edit lock and the
//! trust is written only if they are what the player was shown; on Decline nothing is written.
//!
//! A launcher that has shown the player its own prompt says so (`confirmed`, `mod allow --yes`, never the game's):
//! no window, the same checks and the same writes, and only when the files are still the `sha256` it showed
//! (`content_changed` otherwise).

use api::manifest::ManifestPermission;
use std::path::Path;

use serde_json::{Value, json};

use api::loader::trust::is_unsafe;

use crate::cx::{BuilderCx, Confirmation};
use crate::modhook::Task;
use crate::ops::{OpError, TRUST_PERMISSIONS_MAX, TrustArgs};
use crate::profile::{self, Entry, ModInfo, Pin, Profile, Trust, names_text};

/// What the window asked about, to check again before it is written.
struct Asked {
    entry: Entry,
    info: ModInfo,
    /// Its source's URL, as the store's record says it (a source mod).
    source: Option<String>,
    /// The copy's `"from"` in the trust file (`profile::trust_from`): what every yes here is bound to.
    from: String,
}

pub(crate) fn run(task: &Task<'_>, cx: &BuilderCx<'_>, args: &TrustArgs) -> Result<Value, OpError> {
    if args.confirmed && task.caller == crate::ops::Caller::Game {
        return Err(OpError::refused("the game asks through the builder's window: it cannot say the player accepted"));
    }
    if args.confirmed && args.sha256.is_none() {
        return Err(OpError::new("bad_args", "confirmed needs sha256: the content hash the player was shown"));
    }
    let dir = profile::dir_of(cx)?;
    let asked = read(cx, &dir, &args.id)?;
    if let Some(h) = &args.sha256
        && *h != asked.info.content_hash
    {
        return Err(OpError::new(
            "content_changed",
            format!("{}: its files are not the ones shown ({h}): nothing was trusted", args.id),
        ));
    }
    let id = args.id.as_str();
    let trust = Trust::read(&dir)?;
    let code_hash = asked.info.code_hash();
    let wanted = checked(&asked, &args.permissions)?;
    let mut unsafe_asked: Vec<String> =
        asked.info.manifest.permissions.iter().map(ToString::to_string).filter(|p| is_unsafe(p)).collect();
    let more: Vec<String> = wanted.iter().filter(|p| is_unsafe(p) && !unsafe_asked.contains(p)).cloned().collect();
    unsafe_asked.extend(more);
    let unsafe_had = trust.granted(id, &asked.from);
    let to_grant: Vec<String> = unsafe_asked.iter().filter(|p| !unsafe_had.contains(p)).cloned().collect();
    let safe_had = asked.entry.granted();
    let safe_grant: Vec<String> = wanted.iter().filter(|p| !is_unsafe(p) && !safe_had.contains(p)).cloned().collect();
    let code_accepted = code_hash.as_ref().is_none_or(|h| trust.accepted(id, &asked.from).as_ref() == Some(h));
    if code_accepted && to_grant.is_empty() && safe_grant.is_empty() {
        return Ok(json!({ "accepted": true }));
    }
    task.check()?;
    let all_grant: Vec<String> = to_grant.iter().chain(&safe_grant).cloned().collect();
    let window = confirmation(&asked, code_hash.as_deref(), &unsafe_had, &all_grant);
    if !args.confirmed && !(cx.confirm)(&window) {
        return Ok(json!({ "accepted": false }));
    }
    task.check()?;
    {
        let _lock = profile::edit_lock(&dir)?;
        let now = read(cx, &dir, id)?;
        if now.entry.pin() != asked.entry.pin()
            || now.info.content_hash != asked.info.content_hash
            || now.info.code_hash() != code_hash
            || now.from != asked.from
        {
            return Err(OpError::refused(format!("{id}: its files changed while you were asked: nothing was trusted")));
        }
        let mut trust = Trust::read(&dir)?;
        if let Some(h) = &code_hash {
            trust.set(id, &asked.from, "accepted", h)?;
        }
        if !to_grant.is_empty() {
            let mut all = trust.granted(id, &asked.from);
            for p in &to_grant {
                if !all.contains(p) {
                    all.push(p.clone());
                }
            }
            trust.set(id, &asked.from, "granted", &serde_json::to_string(&all).unwrap_or_else(|_| "[]".into()))?;
        }
        trust.write()?;
        if !safe_grant.is_empty() {
            let mut p = Profile::read(&dir)?;
            if let Some(e) = p.entry_mut(id) {
                let mut all = e.granted();
                all.extend(safe_grant.iter().filter(|g| !all.contains(g)).cloned().collect::<Vec<_>>());
                e.set_granted(&all);
            }
            p.write()?;
        }
    }
    task.profile_changed(code_hash.is_some() || !to_grant.is_empty());
    Ok(json!({ "accepted": true }))
}

/// The permissions a request names, checked (the game is untrusted): at most [`TRUST_PERMISSIONS_MAX`], each known
/// (`bad_args`) and declared by the mod (`refused`), each once.
fn checked(asked: &Asked, names: &[String]) -> Result<Vec<String>, OpError> {
    if names.len() > TRUST_PERMISSIONS_MAX {
        return Err(OpError::new("bad_args", format!("at most {TRUST_PERMISSIONS_MAX} permissions")));
    }
    if let Some(n) = names.iter().find(|n| !api::manifest::permission::known(n)) {
        return Err(OpError::new("bad_args", format!("no permission {n}")));
    }
    let m = &asked.info.manifest;
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if !ManifestPermission::parse(n)
            .is_some_and(|p| m.permissions.contains(&p) || m.optional_permissions.contains(&p))
        {
            return Err(OpError::refused(format!("{}: its mod.toml does not declare {n}", m.id)));
        }
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    Ok(out)
}

/// The profile's entry of `id` and what its files are now. A source mod's files must be its release's (the content
/// hash its entry pins): a store copy that changed is refused.
fn read(cx: &BuilderCx<'_>, dir: &Path, id: &str) -> Result<Asked, OpError> {
    let p = Profile::read(dir)?;
    let entry =
        p.entry(id).cloned().ok_or_else(|| OpError::new("not_found", format!("{id} is not a mod of this profile")))?;
    let files = profile::files_of(cx, dir, &entry)?;
    let info = profile::inspect(&files)?;
    let source = files.source_url().map(str::to_owned);
    let from = profile::trust_from(cx, dir, &entry)?;
    if info.manifest.id != id {
        return Err(OpError::refused(format!("{id}: its mod.toml names another mod, {}", info.manifest.id)));
    }
    if let Some(Pin::Source { hash, .. }) = entry.pin()
        && hash != info.content_hash
    {
        return Err(OpError::refused(format!("{id}: the store's files are not its release's ({hash})")));
    }
    Ok(Asked { entry, info, source, from })
}

/// The window: what the player is asked, with the facts.
fn confirmation(asked: &Asked, code_hash: Option<&str>, unsafe_had: &[String], to_grant: &[String]) -> Confirmation {
    let m = &asked.info.manifest;
    let source = match asked.entry.pin() {
        Some(Pin::Manual { path }) => format!("your own: {path} in this profile (not from a source)"),
        Some(Pin::Source { .. }) => {
            asked.source.clone().unwrap_or_else(|| "a mod source (the store's record does not say which)".into())
        }
        None => "unknown".into(),
    };
    let code_files: Vec<String> = asked.info.code.iter().map(|(n, _)| n.clone()).collect();
    let required: Vec<String> = m.permissions.iter().map(ToString::to_string).collect();
    let optional: Vec<String> = m.optional_permissions.iter().map(ToString::to_string).collect();
    let mut body = format!("{} asks for your trust.", m.name);
    if code_hash.is_some() {
        body.push_str(
            " It changes the game's own code (its hook sites or ExeFS patches), which runs as you, outside the \
             game's sandbox. Accept only if you trust where it comes from.",
        );
    }
    if !to_grant.is_empty() {
        body.push_str(" It needs permissions of the unsafe tier, which reach past what a mod is normally allowed.");
    }
    body.push_str(" The game asked for this; the answer is yours, in Claysong's own window.");
    Confirmation {
        title: format!("Trust {}?", m.name),
        body,
        facts: vec![
            ("Mod".into(), format!("{} ({})", m.name, m.id)),
            ("Version".into(), m.version.to_string()),
            ("Source".into(), source),
            ("Content hash".into(), asked.info.content_hash.clone()),
            ("Code hash".into(), code_hash.unwrap_or("no code of its own").to_owned()),
            ("Code files".into(), names_text(&code_files)),
            ("Permissions it requires".into(), names_text(&required)),
            ("Optional permissions".into(), names_text(&optional)),
            ("Granted already".into(), names_text(&[asked.entry.granted(), unsafe_had.to_vec()].concat())),
            ("Granted on Accept".into(), names_text(to_grant)),
        ],
    }
}
