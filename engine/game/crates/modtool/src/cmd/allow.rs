//! `mod allow [id] [--grant PERMISSION]... [--mod DIR]`: a mod of the profile trusted, as the game's Mods tab asks
//! it: the builder's own confirmation window shows the mod (its code hash, its files, its permissions) and the
//! player's Accept alone writes anything (the `request_trust` op, `handle::trust`). Its code is accepted and the
//! unsafe tier it requires granted; each `--grant` is one more permission its `mod.toml` declares, granted on Accept
//! too. A coding agent cannot answer the window: the player does.
//!
//! `--output json`'s result is the op's (`{"accepted": true|false}`).

use std::ffi::OsString;
use std::path::Path;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::moddir::ModDir;
use crate::modhook::{self, Request};
use crate::ops::{Caller, Op, TrustArgs};
use crate::out::Out;

/// Runs `mod allow`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("allow", args, &["--yes"], &["--grant", "--permissions", "--mod", "--sha256"])?;
    let id = match a.at_most("allow", 1)?.first() {
        Some(id) => id.clone(),
        None => {
            let dir = Path::new(a.value("--mod").unwrap_or("."));
            ModDir::open(dir)
                .map_err(|_| Error::Usage("mod allow <id>: a mod's id, or run it in the mod's folder".into()))?
                .manifest()?
                .id
                .clone()
        }
    };
    // (--permissions a,b and --grant a --grant b alike)
    let permissions: Vec<String> = a
        .values("--grant")
        .chain(a.values("--permissions").flat_map(|v| v.split(',')))
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect();
    let confirmed = a.has("--yes");
    let sha256 = a.value("--sha256").map(str::to_owned);
    if confirmed && sha256.is_none() {
        return Err(Error::Usage("mod allow <id> --yes --sha256 HASH: the content hash the player was shown".into()));
    }
    let args = TrustArgs { id: id.clone(), permissions, confirmed, sha256 };
    let req = Request::new(0, "request_trust", serde_json::to_value(&args).unwrap_or_default());
    let r = modhook::perform(Caller::Cli, &req, Op::RequestTrust(args), cx, &|_| {})?;
    out.line(if r["accepted"] == true {
        format!("{id}: trusted (the player accepted)")
    } else {
        format!("{id}: not trusted (the player declined): nothing was written")
    });
    let accepted = r["accepted"] == true;
    out.result(r);
    if accepted { Ok(()) } else { Err(Error::Failed(format!("{id}: declined"))) }
}

#[cfg(test)]
mod tests {
    use crate::testing::{FakeBuilder, Scratch};

    fn profile(name: &str) -> Scratch {
        let s = Scratch::new(name);
        s.write(
            "mods/code/mod.toml",
            crate::testing::toml_of(
                r#"{"id": "me/code", "name": "Code", "version": "1.0.0", "permissions": ["memory.read"],
                "optionalPermissions": ["storage"]}"#,
            ),
        );
        s.write("mods/code/sites.toml", "[site]\n");
        s.write("profile.json", r#"{"v": 1, "mods": [{"id": "me/code", "path": "mods/code", "on": true}]}"#);
        s
    }

    #[test]
    fn the_players_window_decides() {
        let s = profile("allow");
        let mut b = FakeBuilder::new("allow");
        b.profile_dir = Some(s.path().to_path_buf());
        let (r, text) = b.run(&["allow", "me/code", "--grant", "storage"]);
        assert!(matches!(r, Err(crate::Error::Failed(_))), "{text}");
        assert!(text.contains("declined"), "{text}");
        assert_eq!(b.asked.borrow().len(), 1);
        assert!(!s.path().join(crate::profile::TRUST_FILE).exists());
        b.accept = true;
        let (r, text) = b.run(&["allow", "me/code", "--grant", "storage"]);
        assert!(r.is_ok(), "{text}");
        let t = crate::profile::Trust::read(s.path()).expect("trust");
        assert_eq!(t.granted("me/code", &crate::profile::from_in(s.path(), "me/code")), ["memory.read"]);
        let p = crate::profile::Profile::read(s.path()).expect("profile");
        assert_eq!(p.entry("me/code").expect("entry").granted(), ["storage"]);
        let (r, _) = b.run(&["allow", "me/nope"]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "not_found"));
    }

    #[test]
    fn yes_trusts_without_the_window_only_for_the_files_shown() {
        let s = profile("allow-yes");
        let mut b = FakeBuilder::new("allow-yes");
        b.profile_dir = Some(s.path().to_path_buf());
        // (the window would decline: --yes never asks it)
        let (r, _) = b.run(&["allow", "me/code", "--yes"]);
        assert!(matches!(r, Err(crate::Error::Usage(_))), "--yes needs --sha256");
        let (r, _) = b.run(&["allow", "me/code", "--yes", "--sha256", &"0".repeat(64)]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "content_changed"));
        let hash = crate::hash::of_dir(&s.path().join("mods/code")).expect("hash");
        let (r, _) = b.run(&["allow", "me/code", "--yes", "--sha256", &hash, "--permissions", "nope.nothing"]);
        assert!(matches!(&r, Err(crate::Error::Op(e)) if e.code == "bad_args"), "only permissions the schema has");
        let (r, text) = b.run(&["allow", "me/code", "--yes", "--sha256", &hash, "--permissions", "storage"]);
        assert!(r.is_ok(), "{text}");
        assert!(b.asked.borrow().is_empty(), "no window");
        let t = crate::profile::Trust::read(s.path()).expect("trust");
        assert!(t.accepted("me/code", &crate::profile::from_in(s.path(), "me/code")).is_some());
        assert_eq!(t.granted("me/code", &crate::profile::from_in(s.path(), "me/code")), ["memory.read"]);
        let p = crate::profile::Profile::read(s.path()).expect("profile");
        assert_eq!(p.entry("me/code").expect("entry").granted(), ["storage"]);
    }
}
