//! `mod schema`: the JSON Schema of `mod.toml` (draft 2020-12), printed: `api`'s, made beside the game's reader of
//! manifests ([`api::manifest::schema`]), so it says what this Claysong's reader takes. `mod init` and `mod types`
//! write the same to a mod's `types/mod.schema.json`, and name the served copy in its `mod.toml` (its `#:schema` line,
//! [`api::manifest::schema::URL`]).
//!
//! The result (`--output json`): `{"url", "schema"}`.

use std::ffi::OsString;

use api::manifest::schema;
use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::Result;
use crate::out::Out;

/// Runs `mod schema`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("schema", args, &[], &[])?;
    a.at_most("schema", 0)?;
    let text = schema::text();
    out.line(text.trim_end());
    out.result(json!({"url": schema::URL, "schema": schema::schema()}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::testing::FakeBuilder;

    #[test]
    fn it_prints_the_schema() {
        let (r, text) = FakeBuilder::new("schema").run(&["schema"]);
        assert!(r.is_ok(), "{text}");
        let printed: serde_json::Value = serde_json::from_str(&text).expect("the schema, as JSON");
        assert_eq!(printed, api::manifest::schema::schema());
        let (r, _) = FakeBuilder::new("schema-arg").run(&["schema", "extra"]);
        assert!(matches!(r, Err(crate::error::Error::Usage(_))));
    }
}
