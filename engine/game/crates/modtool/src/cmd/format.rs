//! `mod format [folder] [--check]`: the mod's JavaScript and TypeScript formatted with oxc's formatter (the crate
//! `mod-format`).

use std::ffi::OsString;
use std::path::Path;

use serde_json::json;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;

/// Runs `mod format`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("format", args, &["--check"], &[])?;
    let dir = a.at_most("format", 1)?.first().map_or(".", String::as_str);
    let check = a.has("--check");
    let report = mod_format::format_dir(Path::new(dir), check).map_err(|e| Error::Failed(e.to_string()))?;
    for rel in &report.changed {
        out.line(if check { format!("not formatted: {rel}") } else { format!("formatted: {rel}") });
    }
    for e in &report.failed {
        out.line(format!("failed: {e}"));
    }
    out.result(json!({
        "files": report.total,
        "changed": report.changed,
        "failed": report.failed.iter().map(ToString::to_string).collect::<Vec<_>>(),
    }));
    match report.exit_code(check) {
        0 => Ok(()),
        _ if !report.failed.is_empty() => {
            Err(Error::Failed(format!("{} files could not be formatted", report.failed.len())))
        }
        _ => Err(Error::Failed(format!("{} files are not formatted", report.changed.len()))),
    }
}
