//! The menu's Restart now is the builder's: the game asks the builder that started it, over its channel
//! ([`crate::builder_connection`]), to start it again (`restart`), then exits normally (`game_restart_via_builder`, asked by
//! `host/hos_close.c`). The game never starts itself. `args.build` asks for a build first: the Mods tab's changes
//! include a mod whose code waits for one (a code mod turned on, its code accepted or changed:
//! `api::loader::Loader::rebuild_needed`), or a code mod installed, removed or trusted on the Get mods page. Switching
//! a mod of patches built in behind a switch, a mod's own sites, files or scripts needs no build.

use core::ffi::c_int;

use serde_json::{Value, json};

/// The `restart` request's arguments: a build first when anything waits for one (`rebuild`, its reasons).
#[must_use]
pub fn restart_args(rebuild: &[String]) -> Value {
    json!({ "build": !rebuild.is_empty() })
}

/// Whether the builder that took a `restart` (`answer`, to the request's `asked` arguments) builds the game first:
/// its answer's `build`, else what was asked (`longshot-builder game`, which builds nothing, answers `false` to a
/// build asked). The error's text when it did not take it.
pub fn restart_taken(asked: &Value, answer: Result<Value, String>) -> Result<bool, String> {
    let r = answer?;
    let wanted = asked["build"].as_bool().unwrap_or(false);
    Ok(r.get("build").and_then(Value::as_bool).unwrap_or(wanted))
}

/// `restart` over the run's channel ([`crate::builder_connection`]): whether the builder took it, and builds first.
fn ask_builder(args: &Value) -> Result<bool, String> {
    let Some(l) = crate::builder_connection::connection() else {
        return Err("the game has no channel to its builder".into());
    };
    if !crate::mods_store::set_mods_settled(l) {
        return Err("the builder did not answer the Mods tab's last switch".into());
    }
    restart_taken(args, l.call("restart", args.clone()).map_err(|e| e.to_string()))
}

/// 1 when the builder starts the game again (the host then exits with 0), else 0 (the host only exits). The host's
/// close of the window for a restart (`host/hos_close.c`), any thread.
#[unsafe(no_mangle)]
pub extern "C" fn game_restart_via_builder() -> c_int {
    let mut rebuild = crate::mods_host::latest(false).rebuild.clone();
    // (a code mod installed, removed or trusted on the Get mods page: the builder builds it in)
    if crate::mods_store::wants_build() {
        rebuild.push("the Get mods page's changes".into());
    }
    let args = restart_args(&rebuild);
    match ask_builder(&args) {
        Ok(true) => host_sys::log::info(&format!(
            "restart: the builder builds the game ({}) and starts it again",
            rebuild.join(", ")
        )),
        Ok(false) if !rebuild.is_empty() => host_sys::log::info(&format!(
            "restart: the builder starts the game again without the build it needs ({}): start it with play to \
             apply that",
            rebuild.join(", ")
        )),
        Ok(false) => host_sys::log::info("restart: the builder starts the game again"),
        Err(e) => {
            host_sys::log::info(&format!("restart: not taken: {e}"));
            return 0;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_asks_a_build_only_when_something_waits_for_one() {
        assert_eq!(restart_args(&[]), json!({"build": false}));
        assert_eq!(restart_args(&["a/code".to_owned()]), json!({"build": true}));
    }

    #[test]
    fn the_builder_s_answer_says_whether_it_builds() {
        let build = json!({"build": true});
        assert_eq!(restart_taken(&build, Ok(json!({}))), Ok(true), "taken as asked");
        assert_eq!(restart_taken(&build, Ok(json!({"build": false}))), Ok(false), "`game`: started again as it is");
        assert_eq!(restart_taken(&json!({"build": false}), Ok(json!({}))), Ok(false));
        assert!(restart_taken(&build, Err("refused".into())).is_err(), "not taken: the game only exits");
    }
}
