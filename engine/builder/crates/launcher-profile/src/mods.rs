//! `profile.json`'s `"mods"` list as the game's channel may change it (`set_mods`): the order of its entries, each one's
//! `on` and its `granted` (the player's yes to a permission in the Mods tab: profile.json is the builder's to write, the
//! confined game reads it alone). Never a permission of the unsafe tier ([`UNSAFE_TIER`], the trust file's), another
//! key, or what trust has accepted (a mod's network is held to the trust file's `"net"`, which only the builder's own
//! window confirms): the entries that are there are kept whole but for `on`, whatever the request carries. A mod that is not in
//! the profile can't be added here (adding one is an install).

use crate::Profile;
use crate::file::{json_string, members};
use serde_json::value::RawValue;

/// The permissions whose grant is the trust file's alone (api::loader::trust::UNSAFE): never set through `set_mods`.
pub const UNSAFE_TIER: [&str; 5] = ["memory.read", "memory.write", "hooks.unsafe", "native", "exefs"];

/// Why a change was refused: a stable `code` (`bad_args`, `not_found`) and the sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModsError {
    /// Stable id.
    pub code: &'static str,
    /// Why.
    pub text: String,
}

fn refused(code: &'static str, text: impl Into<String>) -> ModsError {
    ModsError { code, text: text.into() }
}

/// `incoming` (a JSON array of objects, each a string `id` and a boolean `on`; every other key ignored) applied to the
/// profile's `"mods"`: its entries in `incoming`'s order, each its existing entry with `on` set. An existing entry
/// `incoming` leaves out stays, after the others, as it was.
///
/// # Errors
/// `bad_args` for anything that is not that shape (or an id twice), `not_found` for an id the profile does not have.
pub fn set_mods(profile: &mut Profile, incoming: &serde_json::Value) -> Result<(), ModsError> {
    let list = incoming.as_array().ok_or_else(|| refused("bad_args", "mods is a list"))?;
    let mut wanted: Vec<(&str, bool, Option<String>)> = Vec::new();
    for entry in list {
        let id = entry.get("id").and_then(|v| v.as_str());
        let on = entry.get("on").and_then(|v| v.as_bool());
        let (Some(id), Some(on)) = (id, on) else {
            return Err(refused("bad_args", "each mod is an object with a text id and a true or false on"));
        };
        if wanted.iter().any(|(w, _, _)| *w == id) {
            return Err(refused("bad_args", format!("{id} is in the list twice")));
        }
        let granted = match entry.get("granted") {
            None => None,
            Some(g) => Some(granted_text(id, g)?),
        };
        wanted.push((id, on, granted));
    }
    // (the entries now: each one's text, its id when it has one)
    let have: Vec<Box<RawValue>> = match profile.raw("mods") {
        Some(raw) => {
            serde_json::from_str(raw.get()).map_err(|_| refused("bad_args", "the profile's mods are no list"))?
        }
        None => Vec::new(),
    };
    let id_of = |e: &RawValue| -> Option<String> {
        let m = members(e.get()).ok()?;
        let (_, v) = m.iter().find(|(k, _)| k == "id")?;
        serde_json::from_str::<String>(v.get()).ok()
    };
    let ids: Vec<Option<String>> = have.iter().map(|e| id_of(e)).collect();
    let mut out: Vec<String> = Vec::new();
    let mut used = vec![false; have.len()];
    for (id, on, granted) in &wanted {
        let at = ids
            .iter()
            .position(|h| h.as_deref() == Some(id))
            .ok_or_else(|| refused("not_found", format!("{id} is not a mod of this profile")))?;
        used[at] = true;
        let mut m = members(have[at].get()).map_err(|_| refused("bad_args", format!("{id}'s entry is no object")))?;
        let flag = RawValue::from_string(on.to_string()).map_err(|e| refused("bad_args", e.to_string()))?;
        match m.iter_mut().find(|(k, _)| k == "on") {
            Some((_, v)) => *v = flag,
            None => m.push(("on".into(), flag)),
        }
        if let Some(g) = granted {
            let g = RawValue::from_string(g.clone()).map_err(|e| refused("bad_args", e.to_string()))?;
            match m.iter_mut().find(|(k, _)| k == "granted") {
                Some((_, v)) => *v = g,
                None => m.push(("granted".into(), g)),
            }
        }
        out.push(object_text(&m));
    }
    for (at, entry) in have.iter().enumerate() {
        if !used[at] {
            out.push(entry.get().to_string());
        }
    }
    let text = format!("[{}]", out.join(", "));
    profile.put("mods", RawValue::from_string(text).map_err(|e| refused("bad_args", e.to_string()))?);
    Ok(())
}

/// An entry's `granted` as the profile keeps it: an array of permission names, each plain text once, none of the
/// unsafe tier.
fn granted_text(id: &str, g: &serde_json::Value) -> Result<String, ModsError> {
    let items = g.as_array().ok_or_else(|| refused("bad_args", format!("{id}'s granted is a list")))?;
    let mut names: Vec<&str> = Vec::new();
    for n in items {
        let Some(n) = n.as_str().filter(|n| {
            !n.is_empty() && n.len() <= 300 && n.bytes().all(|c| c >= 0x20 && c != b'"' && c != b'\\' && c != 0x7f)
        }) else {
            return Err(refused("bad_args", format!("{id}'s granted holds a name that is not one")));
        };
        if UNSAFE_TIER.contains(&n) {
            return Err(refused("refused", format!("{id}: {n} is the trust file's to grant, never the game's")));
        }
        if !names.contains(&n) {
            names.push(n);
        }
    }
    Ok(format!("[{}]", names.iter().map(|n| json_string(n)).collect::<Vec<_>>().join(", ")))
}

fn object_text(m: &[(String, Box<RawValue>)]) -> String {
    let parts: Vec<String> = m.iter().map(|(k, v)| format!("{}: {}", json_string(k), v.get())).collect();
    format!("{{{}}}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ana() -> Profile {
        Profile::parse(
            r#"{"v":1,"mods":[{"id":"a","on":true,"granted":["network"],"x":{"k":1}},{"id":"b","on":false},{"id":"c","on":true}]}"#,
        )
        .unwrap()
    }

    fn mods_of(p: &Profile) -> serde_json::Value {
        serde_json::from_str(p.raw("mods").unwrap().get()).unwrap()
    }

    #[test]
    fn the_order_and_on_change_and_nothing_else() {
        let mut p = ana();
        // (a request with other keys: only on and granted taken)
        set_mods(
            &mut p,
            &json!([{"id":"b","on":true,"granted":["save.read"]}, {"id":"a","on":false,"x":0,"trust":true}]),
        )
        .unwrap();
        assert_eq!(
            mods_of(&p),
            json!([
                {"id":"b","on":true,"granted":["save.read"]},
                {"id":"a","on":false,"granted":["network"],"x":{"k":1}},
                {"id":"c","on":true}
            ]),
            "b first, on and granted; a second and off with its own granted; c, left out, stays last as it was"
        );
        // (the keys of an entry stay in their order)
        assert!(
            p.raw("mods").unwrap().get().contains(r#"{"id": "a", "on": false, "granted": ["network"], "x": {"k":1}}"#)
        );
        // (never the unsafe tier: the trust file's alone)
        let before = p.clone();
        assert_eq!(
            set_mods(&mut p, &json!([{"id":"a","on":true,"granted":["memory.write"]}])).unwrap_err().code,
            "refused"
        );
        assert_eq!(set_mods(&mut p, &json!([{"id":"a","on":true,"granted":["a\"b"]}])).unwrap_err().code, "bad_args");
        assert_eq!(p, before);
    }

    #[test]
    fn an_unknown_mod_and_a_bad_list_are_refused_and_change_nothing() {
        let mut p = ana();
        let before = p.clone();
        for (bad, code) in [
            (json!([{"id":"zzz","on":true}]), "not_found"),
            (json!({"id":"a"}), "bad_args"),
            (json!([{"id":"a"}]), "bad_args"),
            (json!([{"id":1,"on":true}]), "bad_args"),
            (json!([{"id":"a","on":"yes"}]), "bad_args"),
            (json!([{"id":"a","on":true},{"id":"a","on":false}]), "bad_args"),
        ] {
            assert_eq!(set_mods(&mut p, &bad).unwrap_err().code, code, "{bad}");
            assert_eq!(p, before);
        }
    }
}
