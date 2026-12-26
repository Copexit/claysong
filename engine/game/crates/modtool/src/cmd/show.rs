//! `mod show <id>[@version]`: a version in the store: its files (path, size, blob), its source, content hash and
//! dates, and the mod's other versions there. Without a version, the one installed last.

use std::ffi::OsString;

use mod_store::{ModFiles as _, Record, Store, rfc3339};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::out::Out;

/// Runs `mod show`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("show", args, &[], &[])?;
    let Some(what) = a.at_most("show", 1)?.first() else {
        return Err(Error::Usage("mod show: which mod (mod show <id>[@version])".into()));
    };
    // (an id may hold '@' itself: the version is after the last one)
    let (id, version) = match what.rsplit_once('@') {
        Some((id, v)) if !id.is_empty() && !v.is_empty() => (id, Some(v)),
        _ => (what.as_str(), None),
    };
    let store = Store::in_cache(&cx.cache_dir);
    let fail = |e: mod_store::Error| Error::Failed(e.to_string());
    let versions = store.versions(id).map_err(fail)?;
    let record = match version {
        Some(v) => versions.iter().find(|r| r.version == v),
        None => versions.iter().max_by_key(|r| r.installed_at),
    }
    .ok_or_else(|| {
        Error::Failed(match version {
            Some(v) => format!("{id} {v} is not in the store"),
            None => format!("{id} is not in the store"),
        })
    })?;
    let files = mod_store::RecordFiles::new(record.clone(), store.blobs().clone()).map_err(fail)?;
    let missing: Vec<&str> =
        record.files.iter().filter(|f| !store.blobs().has(&f.blob)).map(|f| f.path.as_str()).collect();
    let others: Vec<&str> =
        versions.iter().filter(|r| r.version != record.version).map(|r| r.version.as_str()).collect();

    out.line(format!("{} {}", record.id, record.version));
    out.line(format!("  content hash  {}", files.hash()));
    out.line(format!("  source        {}", source_line(record)));
    out.line(format!("  installed     {}", rfc3339(record.installed_at)));
    out.line(format!("  last used     {}", rfc3339(record.last_used)));
    if record.keep {
        out.line("  kept          yes (the collection leaves it)");
    }
    out.line(format!("  files         {} ({} bytes)", record.files.len(), record.size()));
    for f in &record.files {
        out.line(format!("    {}  {}  {}", f.path, f.size, f.blob));
    }
    if !missing.is_empty() {
        out.line(format!("  missing blobs {} (fetched again from its source when it is used)", missing.join(", ")));
    }
    if !others.is_empty() {
        out.line(format!("  other versions {}", others.join(", ")));
    }
    out.result(json!({
        "id": record.id,
        "version": record.version,
        "hash": record.hash,
        "source": serde_json::to_value(&record.source).unwrap_or(Value::Null),
        "installed": rfc3339(record.installed_at),
        "last_used": rfc3339(record.last_used),
        "keep": record.keep,
        "size": record.size(),
        "files": record.files.iter().map(|f| json!({"path": f.path, "size": f.size, "blob": f.blob})).collect::<Vec<_>>(),
        "missing": missing,
        "versions": versions.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(),
    }));
    Ok(())
}

/// The source as one line: its URL, and the commit or release file the files came from.
fn source_line(r: &Record) -> String {
    let s = &r.source;
    let mut line = s.url.clone();
    if let Some(kind) = &s.kind {
        line.push_str(&format!(" ({kind})"));
    }
    if let Some(git) = &s.git {
        line.push_str(&format!(", git {} at {}", git.url, git.commit));
        if !git.path.is_empty() {
            line.push_str(&format!(" in {}", git.path));
        }
    }
    if let Some(file) = &s.file {
        line.push_str(&format!(", file {file}"));
    }
    line
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use mod_store::{Data, Input, Meta, Source, Store};

    use crate::cx::OutputMode;
    use crate::testing::FakeBuilder;

    fn install(b: &FakeBuilder, version: &str, body: &str) -> mod_store::Record {
        let store = Store::in_cache(b.cache.path());
        let meta = Meta {
            id: "owner.name".into(),
            version: version.into(),
            source: Source {
                url: "https://example.invalid/repo".into(),
                kind: Some("repo".into()),
                ..Source::default()
            },
            expected: None,
        };
        let files = vec![
            Input { path: "mod.toml".into(), data: Data::Bytes(b"api = \"0.1\"\n".to_vec()) },
            Input { path: "src/main.ts".into(), data: Data::Bytes(body.as_bytes().to_vec()) },
        ];
        store.put(&meta, files, SystemTime::now()).expect("put")
    }

    #[test]
    fn a_version_said_and_as_json() {
        let mut b = FakeBuilder::new("show");
        let one = install(&b, "1.0.0", "one");
        install(&b, "2.0.0", "two");

        let (r, text) = b.run(&["show", "owner.name@1.0.0"]);
        assert!(r.is_ok(), "{text}");
        assert!(text.contains("owner.name 1.0.0"), "{text}");
        assert!(text.contains(&one.hash), "{text}");
        assert!(text.contains("src/main.ts  3  "), "{text}");
        assert!(text.contains("other versions 2.0.0"), "{text}");

        b.output = OutputMode::Json;
        let (r, text) = b.run(&["show", "owner.name@1.0.0"]);
        assert!(r.is_ok(), "{text}");
        let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one JSON document");
        let res = &doc["result"];
        assert_eq!(res["hash"], one.hash.as_str());
        assert_eq!(res["files"][1]["path"], "src/main.ts");
        assert_eq!(res["files"][1]["blob"], one.files[1].blob.as_str());
        assert_eq!(res["source"]["kind"], "repo");
        assert_eq!(res["versions"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn unknown_mods_and_versions_fail() {
        let b = FakeBuilder::new("show-unknown");
        install(&b, "1.0.0", "one");
        assert!(b.run(&["show", "owner.name@9"]).0.is_err());
        assert!(b.run(&["show", "other.mod"]).0.is_err());
        assert!(matches!(b.run(&["show"]).0, Err(crate::Error::Usage(_))));
        let (r, text) = b.run(&["show", "owner.name"]);
        assert!(r.is_ok() && text.contains("owner.name 1.0.0"), "{text}");
    }
}
