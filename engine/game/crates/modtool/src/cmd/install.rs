//! `mod install`, `update`, `remove`, `search`, `details`, `installed`, `add`, `import` and `gc`: the source, store
//! and profile ops ([`crate::service`]) from the command line, for a person or a launcher (`--output json`'s
//! `result` is the op's result). The command line is the player's: it may name any configured source, add a file
//! and collect the store, which the game may not.

use std::ffi::OsString;

use serde_json::Value;

use crate::args::Args;
use crate::cx::BuilderCx;
use crate::error::{Error, Result};
use crate::ops::{self, Caller, Event};
use crate::out::Out;

/// What the command does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Install,
    Update,
    Remove,
    Search,
    Details,
    Installed,
    Pin,
    Unpin,
    Tags,
    Enable,
    Disable,
    Order,
    Add,
    Import,
    Gc,
}

/// Performs an op for the command line: its progress on stderr in text mode (each step once).
pub(crate) fn perform(cx: &BuilderCx<'_>, op: ops::Op) -> Result<Value> {
    let last = std::cell::RefCell::new(String::new());
    let text = cx.output == crate::OutputMode::Text;
    let events = |e: Event| {
        if let Event::Progress { text: t, .. } = e
            && text
            && *last.borrow() != t
        {
            eprintln!("{t}...");
            *last.borrow_mut() = t;
        }
    };
    let env = crate::service::Env { cx, net: crate::net::system(cx), id: 0, events: &events, cancelled: &|| false };
    Ok(crate::service::perform(Caller::Cli, op, &env)?)
}

fn one(a: &Args, cmd: &str, what: &str) -> Result<String> {
    match a.at_most(cmd, 1)? {
        [x] => Ok(x.clone()),
        _ => Err(Error::Usage(format!("mod {cmd} <{what}>"))),
    }
}

/// Runs the command.
pub(crate) fn run(op: Op, args: &[OsString], cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    match op {
        Op::Install => {
            let a = Args::parse("install", args, &["--plan"], &["--version", "--source", "--sha256"])?;
            let id = one(&a, "install", "id")?;
            let r = perform(cx, ops::Op::Install(pick(&a, id)))?;
            out.line(format!("installed {} {} ({})", s(&r, "id"), s(&r, "version"), s(&r, "sha256")));
            if r["code"] == true {
                out.line("it changes code: the next start builds it");
            }
            out.result(r);
        }
        Op::Update => {
            let a = Args::parse("update", args, &["--refresh"], &["--version", "--source", "--sha256"])?;
            let ids: Vec<String> = match a.at_most("update", 1)? {
                [id] => vec![id.clone()],
                _ => {
                    let ups = perform(cx, ops::Op::CheckUpdates(ops::SourcesArgs { refresh: a.has("--refresh") }))?;
                    ups.as_array().map(|u| u.iter().map(|x| s(x, "id")).collect()).unwrap_or_default()
                }
            };
            if ids.is_empty() {
                out.line("every mod is up to date");
            }
            let mut done = Vec::new();
            for id in ids {
                let r = perform(cx, ops::Op::Update(pick(&a, id)))?;
                out.line(format!("{}: {} -> {}", s(&r, "id"), s(&r, "from"), s(&r, "to")));
                done.push(r);
            }
            out.result(Value::Array(done));
        }
        Op::Remove => {
            let a = Args::parse("remove", args, &["--all-profiles", "--keep-files"], &[])?;
            let id = one(&a, "remove", "id")?;
            let r = perform(
                cx,
                ops::Op::Remove(ops::RemoveArgs {
                    id,
                    all_profiles: a.has("--all-profiles"),
                    keep_files: a.has("--keep-files"),
                }),
            )?;
            out.line(format!("removed {}", s(&r, "id")));
            out.result(r);
        }
        Op::Search => {
            let a = Args::parse(
                "search",
                args,
                &["--unsafe", "--fits"],
                &["--tag", "--sort", "--page", "--per-page", "--source"],
            )?;
            let num = |k: &str| -> Result<u32> {
                a.value(k).map_or(Ok(0), |v| v.parse().map_err(|_| Error::Usage(format!("mod search: {k} N"))))
            };
            let sort = match a.value("--sort").unwrap_or("relevance") {
                "relevance" => ops::Sort::Relevance,
                "name" => ops::Sort::Name,
                "updated" => ops::Sort::Updated,
                o => return Err(Error::Usage(format!("mod search: --sort {o}: relevance, name or updated"))),
            };
            let r = perform(
                cx,
                ops::Op::Search(ops::SearchArgs {
                    text: a.plain.join(" "),
                    tags: a.values("--tag").map(str::to_owned).collect(),
                    sort,
                    page: num("--page")?,
                    per_page: num("--per-page")?,
                    source: a.value("--source").map(str::to_owned),
                    include_unsafe: a.has("--unsafe"),
                    fits: a.has("--fits"),
                }),
            )?;
            for m in r["mods"].as_array().into_iter().flatten() {
                let latest = m["latest"]["version"].as_str().unwrap_or("-");
                let note = if m["from_repo"] == true { String::new() } else { " (not from a repo)".into() };
                out.line(format!("{} {latest}: {}, from {}{note}", s(m, "id"), s(m, "name"), s(m, "source")));
                if let Some(c) = m["clash"].as_array().filter(|c| !c.is_empty()) {
                    out.line(format!(
                        "  also offered by {} (your source order uses the first)",
                        Value::Array(c.clone())
                    ));
                }
            }
            out.line(format!("{} found", r["total"]));
            out.result(r);
        }
        Op::Details => {
            let a = Args::parse("details", args, &[], &["--source"])?;
            let id = one(&a, "details", "id")?;
            let r =
                perform(cx, ops::Op::Details(ops::DetailsArgs { id, source: a.value("--source").map(str::to_owned) }))?;
            out.line(format!("{} ({}), from {}", s(&r, "name"), s(&r, "id"), s(&r, "source")));
            for v in r["versions"].as_array().into_iter().flatten() {
                out.line(format!("  {} {}", s(v, "version"), s(v, "sha256")));
            }
            out.result(r);
        }
        Op::Tags => {
            let a = Args::parse("tags", args, &[], &["--source"])?;
            a.at_most("tags", 0)?;
            let r = perform(cx, ops::Op::Tags(ops::TagsArgs { source: a.value("--source").map(str::to_owned) }))?;
            for (k, label) in [("categories", "categories"), ("tags", "tags")] {
                let names: Vec<String> = r[k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| format!("{} ({})", t["name"].as_str().unwrap_or_default(), t["mods"]))
                    .collect();
                out.line(format!("{label}: {}", if names.is_empty() { "none".to_owned() } else { names.join(", ") }));
            }
            out.result(r);
        }
        Op::Pin => {
            let a = Args::parse("pin", args, &[], &[])?;
            let [id, version] = a.at_most("pin", 2)? else { return Err(Error::Usage("mod pin <id> <version>".into())) };
            let r = perform(cx, ops::Op::Pin(ops::PinArgs { id: id.clone(), version: version.clone() }))?;
            out.line(format!("{id} pinned at {version}: updates leave it there"));
            out.result(r);
        }
        Op::Order => {
            let a = Args::parse("order", args, &["--up", "--down"], &["--to"])?;
            let id = one(&a, "order", "id")?;
            let to = match a.value("--to") {
                Some(n) => Some(n.parse::<usize>().map_err(|_| Error::Usage(format!("--to {n}: a place, from 1")))?),
                None => None,
            };
            let r = perform(
                cx,
                ops::Op::Order(ops::OrderArgs { id: id.clone(), up: a.has("--up"), down: a.has("--down"), to }),
            )?;
            out.line(format!("{id}: place {} of {}", r["to"], r["order"].as_array().map_or(0, Vec::len)));
            out.result(r);
        }
        Op::Enable | Op::Disable => {
            let cmd = if op == Op::Enable { "enable" } else { "disable" };
            let a = Args::parse(cmd, args, &[], &[])?;
            let id = one(&a, cmd, "id")?;
            let arg = ops::IdArgs { id: id.clone() };
            let r = perform(cx, if op == Op::Enable { ops::Op::Enable(arg) } else { ops::Op::Disable(arg) })?;
            let state = if op == Op::Enable { "on" } else { "off" };
            let restart = if r["restart"] == true { " (its code: the game restarts for it)" } else { "" };
            out.line(format!("{id} {state}{restart}"));
            out.result(r);
        }
        Op::Unpin => {
            let a = Args::parse("unpin", args, &[], &[])?;
            let id = one(&a, "unpin", "id")?;
            let r = perform(cx, ops::Op::Unpin(ops::IdArgs { id: id.clone() }))?;
            out.line(format!("{id} unpinned: updates move it again"));
            out.result(r);
        }
        Op::Installed => {
            let a = Args::parse("installed", args, &[], &[])?;
            a.at_most("installed", 0)?;
            // (the profile's entries, with what the game's next start makes of every mod: cmd::state)
            return crate::cmd::state::installed(cx, out);
        }
        Op::Add | Op::Import => {
            let cmd = if op == Op::Add { "add" } else { "import" };
            let flags: &[&'static str] = if op == Op::Add { &["--plan", "--replace"] } else { &[] };
            let valued: &[&'static str] = if op == Op::Import { &["--name"] } else { &[] };
            let a = Args::parse(cmd, args, flags, valued)?;
            let path = one(&a, cmd, "path")?;
            let arg = ops::PathArgs {
                path,
                plan: a.has("--plan"),
                replace: a.has("--replace"),
                name: a.value("--name").map(str::to_owned),
            };
            let r = perform(cx, if op == Op::Add { ops::Op::AddFile(arg) } else { ops::Op::Import(arg) })?;
            if a.has("--plan") {
                let replaces =
                    if r["replaces"] == true { ", replacing the profile's (add it with --replace)" } else { "" };
                let code = if r["code"] == true { ", with code" } else { "" };
                out.line(format!("would add {} {}{code}{replaces}", s(&r, "id"), s(&r, "version")));
                out.result(r);
                return Ok(());
            }
            for m in r.as_array().cloned().unwrap_or_else(|| vec![r.clone()]) {
                out.line(format!("added {} ({})", s(&m, "id"), s(&m, "sha256")));
                if let Some(l) = m["left_out"].as_array().filter(|l| !l.is_empty()) {
                    out.line(format!("  left out: {} (a manifest mod does not run cheats)", Value::Array(l.clone())));
                }
            }
            out.result(r);
        }
        Op::Gc => {
            let a = Args::parse("gc", args, &["--dry-run"], &[])?;
            a.at_most("gc", 0)?;
            let r = perform(cx, ops::Op::StoreGc(ops::GcArgs { dry_run: a.has("--dry-run") }))?;
            let n = r["removed"].as_array().map_or(0, Vec::len);
            let verb = if a.has("--dry-run") { "would remove" } else { "removed" };
            out.line(format!("{verb} {n} versions, {} bytes", r["freed"]));
            out.result(r);
        }
    }
    Ok(())
}

fn pick(a: &Args, id: String) -> ops::Pick {
    ops::Pick {
        id,
        source: a.value("--source").map(str::to_owned),
        version: a.value("--version").map(str::to_owned),
        sha256: a.value("--sha256").map(str::to_owned),
        plan: a.has("--plan"),
    }
}
