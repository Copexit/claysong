//! `mod permissions`: the Mod API's permissions, as this Claysong's game asks the player for them. The table is the
//! schema's (`[[permission]]`, made into [`api::bindings::Permission`] at the API crate's build), so a launcher or a
//! tool reads it here and keeps no copy of its own, nor the schema's path.
//!
//! The result (`--output json`): `{"format": 1, "permissions": [{"name", "risk", "told", "system", "off_pc", "raw",
//! "pattern", "held_by"}]}`, in the schema's order. Within a format, keys are only ever added.

use std::ffi::OsString;

use api::bindings::Permission;
use api::manifest::permission;
use serde_json::{Value, json};

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::Result;
use crate::out::Out;

/// The document's format.
const FORMAT: u32 = 1;

/// One permission's row.
fn row(p: Permission) -> Value {
    let held_by: Vec<&str> = permission::held_by(p).iter().map(|t| t.name()).collect();
    json!({
        "name": p.name(), "risk": p.risk().name(), "told": p.told(), "system": p.system(), "off_pc": p.off_pc(), "raw": p.raw(),
        "pattern": p.name().contains('<'),
        "held_by": if held_by.is_empty() { vec![p.name()] } else { held_by },
    })
}

/// The `permissions` document.
pub(crate) fn document() -> Value {
    json!({"format": FORMAT, "permissions": Permission::ALL.iter().map(|&p| row(p)).collect::<Vec<_>>()})
}

/// Runs `mod permissions`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("permissions", args, &[], &[])?;
    a.at_most("permissions", 0)?;
    let doc = document();
    for p in doc["permissions"].as_array().into_iter().flatten() {
        let system = if p["system"] == true { " [system]" } else { "" };
        out.line(format!(
            "{} ({}){system}: {}",
            p["name"].as_str().unwrap_or_default(),
            p["risk"].as_str().unwrap_or_default(),
            p["told"].as_str().unwrap_or_default()
        ));
    }
    out.result(doc);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::OutputMode;
    use crate::testing::FakeBuilder;
    use serde_json::Value;

    #[test]
    fn it_lists_the_schemas_permissions() {
        let mut b = FakeBuilder::new("permissions");
        b.output = OutputMode::Json;
        let (r, text) = b.run(&["permissions"]);
        assert!(r.is_ok(), "{text}");
        let doc: Value = serde_json::from_str(text.trim()).expect("one JSON document");
        let res = &doc["result"];
        assert_eq!(res["format"], 1);
        let rows = res["permissions"].as_array().unwrap();
        assert_eq!(rows.len(), api::bindings::Permission::ALL.len(), "every one of the schema's");
        for p in api::bindings::Permission::ALL {
            let row = rows.iter().find(|r| r["name"] == p.name()).unwrap_or_else(|| panic!("{}", p.name()));
            assert_eq!(row["told"], p.told());
            assert_eq!(row["system"], p.system());
            assert!(["low", "medium", "high", "unsafe"].contains(&row["risk"].as_str().unwrap()), "{row}");
            assert!(row["held_by"].as_array().unwrap().iter().any(|h| *h == p.name()), "{row}");
        }
        let hooks = rows.iter().find(|r| r["name"] == "hooks.observe").expect("hooks.observe");
        assert_eq!(hooks["held_by"], serde_json::json!(["hooks.observe", "hooks.change", "hooks.unsafe"]));
        assert!(rows.iter().any(|r| r["system"] == true), "the system-only permissions are listed, marked");
        assert!(rows.iter().all(|r| r["name"] != "native"), "native is no permission any more");
        let (r, _) = FakeBuilder::new("permissions-arg").run(&["permissions", "extra"]);
        assert!(matches!(r, Err(crate::error::Error::Usage(_))));
    }
}
