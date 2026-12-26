//! `mod source`: mod sources: add, list, remove, refresh, order. Each is the op of the same name
//! ([`crate::service`]); `--output json`'s `result` is the op's result.

use std::ffi::OsString;

use serde_json::Value;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::ops::{Op, RefreshArgs, SourceAdd, SourceOrder, SourceUrl, SourcesArgs};
use crate::out::Out;

/// Runs `mod source`.
pub(crate) fn run(args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let (sub, rest) = match args.split_first() {
        Some((s, rest)) => (s.to_string_lossy().into_owned(), rest),
        None => ("list".to_owned(), &[][..]),
    };
    let cmd = format!("source {sub}");
    match sub.as_str() {
        "add" => {
            let a = Args::parse(&cmd, rest, &["--yes", "--follow-branch"], &["--path", "--accept-key"])?;
            let [url] = a.at_most(&cmd, 1)? else { return Err(Error::Usage("mod source add <url>".into())) };
            let op = Op::SourceAdd(SourceAdd {
                url: url.clone(),
                path: a.value("--path").map(str::to_owned),
                accept_key: a.value("--accept-key").map(str::to_owned),
                follow_branch: a.has("--follow-branch"),
                yes: a.has("--yes"),
            });
            let r = super::install::perform(cx, op)?;
            say_found(out, &r);
            out.result(r);
        }
        "list" => {
            let a = Args::parse(&cmd, rest, &["--refresh"], &[])?;
            a.at_most(&cmd, 0)?;
            let r = super::install::perform(cx, Op::Sources(SourcesArgs { refresh: a.has("--refresh") }))?;
            say_list(out, &r);
            out.result(r);
        }
        "refresh" => {
            let a = Args::parse(&cmd, rest, &[], &[])?;
            let url = a.at_most(&cmd, 1)?.first().cloned();
            let r = super::install::perform(cx, Op::SourceRefresh(RefreshArgs { url }))?;
            say_list(out, &r);
            out.result(r);
        }
        "remove" => {
            let a = Args::parse(&cmd, rest, &[], &[])?;
            let [url] = a.at_most(&cmd, 1)? else { return Err(Error::Usage("mod source remove <url>".into())) };
            let r = super::install::perform(cx, Op::SourceRemove(SourceUrl { url: url.clone() }))?;
            out.line(format!("removed {url}"));
            out.result(r);
        }
        "order" => {
            let a = Args::parse(&cmd, rest, &[], &[])?;
            let r = super::install::perform(cx, Op::SourceOrder(SourceOrder { urls: a.plain.clone() }))?;
            say_list(out, &r);
            out.result(r);
        }
        other => return Err(Error::Usage(format!("mod source {other}: add, list, remove, refresh or order"))),
    }
    Ok(())
}

fn say_found(out: &mut Out, r: &Value) {
    let s = |k: &str| r[k].as_str().unwrap_or_default().to_owned();
    let mods: Vec<&str> =
        r["mods"].as_array().map(|m| m.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if s("kind") == "repo" {
        out.line(format!("{}: a repo, \"{}\", with {} mods", s("url"), s("name"), mods.len()));
        out.line(format!("  its key: {} (check it with the repo's owner)", s("key")));
    } else {
        out.line(format!("{}: a single mod, {} (not from a repo)", s("url"), mods.join(", ")));
    }
    if r["added"] == true {
        out.line("added");
    } else {
        out.line("not added: run it again with --yes to add it");
    }
}

fn say_list(out: &mut Out, r: &Value) {
    let list = r.as_array().cloned().unwrap_or_default();
    if list.is_empty() {
        out.line("no sources (mod source add <url> adds one)");
    }
    for (i, s) in list.iter().enumerate() {
        let kind = if s["kind"] == "repo" { "repo" } else { "mod, not from a repo" };
        let (url, name) = (s["url"].as_str().unwrap_or_default(), s["name"].as_str().unwrap_or_default());
        out.line(format!("{}. {url} ({kind}): {name}, {} mods", i + 1, s["mods"]));
        if let Some(e) = s["error"].as_str() {
            out.line(format!("   its last fetch failed: {e}"));
        }
    }
}
