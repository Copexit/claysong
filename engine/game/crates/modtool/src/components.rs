//! `mod types --game`: the types of the game's actor components and its behaviour trees' node classes, read from the
//! player's own game on their PC (the port of the old tools' `lib/components.js` and `writeTreeSchema` of
//! `lib/ainb.js`). Three files beside `mod.toml`, each made of the game's files, so the player's alone: never
//! committed (the mod's `.gitignore` lists them) and never packed ([`crate::files`] leaves them out):
//!
//! - `claysong-components.d.ts`: a type for each component type with its paths and their types, and
//!   `ContentComponents` (which `claysong/content`'s `components` takes) augmented with each reference;
//! - `claysong-components.json`: the same as data (`{"written", "refs", "types"}`), for a tool to check an actor's
//!   `components` against;
//! - `claysong-ainb-schema.txt`: the node classes a tree's new nodes may be, `content`'s tree schema
//!   ([`content::ainb::add::SchemaBuilder`], the game's own maker of `modcache/ainb-schema.txt`).
//!
//! What the components are read from (docs/dev/reference/actor-components.md): every `Pack/Actor/<name>.pack.zs`
//! (a SARC), each pack's `Actor/<name>.engine__actor__ActorParam.bgyml`'s `Components` (a reference name to
//! `?<member>`), and each component file a reference names in its pack: its keys and their BYML types, through the
//! files it names (`Work/<path>.gyml`, four files down), as paths (`LifeParameters/MaxLife`), merged over every file of
//! that component type (an array's elements as `#`: any index).

use std::collections::{BTreeMap, BTreeSet};

use build_assets::romfs::Romfs;
use build_assets::zs::Decoder;
use content::byml::{Dict, Document, Node};
use serde_json::json;

use crate::error::{Error, Result};

/// The components' declarations, beside `mod.toml`.
pub(crate) const DTS_FILE: &str = "claysong-components.d.ts";
/// The components as data, beside `mod.toml`.
pub(crate) const JSON_FILE: &str = "claysong-components.json";
/// The tree schema, beside `mod.toml`.
pub(crate) const SCHEMA_FILE: &str = "claysong-ainb-schema.txt";

/// The files a component file leads through (`Work/...gyml`), at most this deep.
const FILES: usize = 4;
/// Dictionaries in a file, at most this deep.
const NEST: usize = 6;
/// An array's elements read, at most.
const ELEMENTS: usize = 8;
/// The folders of the RomFS the tree schema is made from (`content::merge`'s): its packs, and each category's loose
/// trees and NodeDefinition file.
const SCHEMA_TOPS: [&str; 4] = ["Pack", "AI", "Logic", "Sequence"];

/// A path's BYML types (`"int"`, `"string[]"`...).
type Types = BTreeSet<String>;

/// What the scan found: each reference's component types, each type's paths, and how many actors it read.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Scan {
    /// A reference name (`Life`, `LifeRef`) to the component types it names.
    pub refs: BTreeMap<String, BTreeSet<String>>,
    /// A component type (`LifeParam`) to its paths and their types.
    pub types: BTreeMap<String, BTreeMap<String, Types>>,
    /// The actors read.
    pub actors: usize,
}

/// The romfs's files, unpacked as they are read.
struct Files<'r> {
    romfs: &'r dyn Romfs,
    decoder: Decoder,
}

impl Files<'_> {
    fn read(&mut self, rel: &str) -> Result<Vec<u8>> {
        let raw = self.romfs.read(rel).map_err(|e| Error::Failed(format!("{rel}: it cannot be read ({e})")))?;
        self.decoder.unpack(&raw, rel).map_err(|e| Error::Failed(format!("{rel}: it does not decompress ({e})")))
    }
}

/// A component file's type: `Component/LifeParam/X.game__component__LifeParam.bgyml` is `LifeParam` (its last dot
/// part's last `__` part); `None` when the name is not one.
#[must_use]
pub(crate) fn type_of_file(member: &str) -> Option<&str> {
    let stem = member.strip_suffix(".bgyml")?;
    let (_, last) = stem.rsplit_once('.')?;
    let parts = last.split("__");
    if !parts.clone().all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric())) {
        return None;
    }
    parts.last()
}

/// The member a `Work/<path>.gyml` string names (`<path>.bgyml`).
fn member_of_work(w: &str) -> Option<String> {
    w.strip_prefix("Work/").and_then(|r| r.strip_suffix(".gyml")).map(|p| format!("{p}.bgyml"))
}

/// A scalar node's type name, `None` for a container.
fn scalar(n: &Node) -> Option<&'static str> {
    Some(match n {
        Node::String(_) => "string",
        Node::Binary(_) => "binary",
        Node::Bool(_) => "bool",
        Node::Int(_) => "int",
        Node::Float(_) => "float",
        Node::UInt(_) => "uint",
        Node::Int64(_) => "int64",
        Node::UInt64(_) => "uint64",
        Node::Double(_) => "double",
        Node::Null => "null",
        Node::Hash32(_) | Node::Hash64(_) => "hashmap",
        Node::Array(_) | Node::Dict(_) => return None,
    })
}

/// A BYML document's root dictionary, `None` when it is not one.
fn root_dict(b: &[u8]) -> Option<Dict> {
    match Document::read(b).ok()?.root {
        Some(Node::Dict(d)) => Some(d),
        _ => None,
    }
}

/// One pack's members, by name.
type Members<'a> = BTreeMap<String, &'a [u8]>;

/// `doc`'s keys and their types merged `into`, under `prefix`.
fn merge(
    into: &mut BTreeMap<String, Types>,
    doc: &Dict,
    prefix: &str,
    depth: usize,
    members: &Members<'_>,
    files: usize,
) {
    for (k, v) in doc.iter() {
        let k = String::from_utf8_lossy(k);
        if k == "$parent" {
            continue;
        }
        let p = if prefix.is_empty() { k.into_owned() } else { format!("{prefix}/{k}") };
        match v {
            Node::Array(items) => {
                let t = match items.iter().find_map(scalar) {
                    Some(t) => t,
                    None if items.is_empty() => "unknown",
                    None => "object",
                };
                into.entry(p.clone()).or_default().insert(format!("{t}[]"));
                let each = format!("{p}/#");
                for x in items.iter().take(ELEMENTS) {
                    match x {
                        Node::Dict(d) if depth < NEST => merge(into, d, &each, depth + 1, members, files),
                        Node::String(s) => follow(into, s, &each, members, files),
                        _ => {}
                    }
                }
            }
            Node::Dict(d) if depth < NEST => merge(into, d, &p, depth + 1, members, files),
            Node::Dict(_) => {
                into.entry(p).or_default().insert("object".into());
            }
            other => {
                into.entry(p.clone()).or_default().insert(scalar(other).unwrap_or("unknown").into());
                if let Node::String(s) = other {
                    follow(into, s, &p, members, files);
                }
            }
        }
    }
}

/// The file a string names (`Work/<path>.gyml`), its keys merged under `p` as a component's paths go through it.
fn follow(into: &mut BTreeMap<String, Types>, s: &[u8], p: &str, members: &Members<'_>, files: usize) {
    let Some(sub) = std::str::from_utf8(s).ok().and_then(member_of_work) else { return };
    if files >= FILES {
        return;
    }
    if let Some(d) = members.get(&sub).and_then(|b| root_dict(b)) {
        merge(into, &d, p, 0, members, files + 1);
    }
}

/// The component types of the romfs's actors.
pub(crate) fn scan(romfs: &dyn Romfs) -> Result<Scan> {
    let mut files = Files { romfs, decoder: crate::cmd::data::decoder(romfs)? };
    let packs: Vec<String> = romfs
        .files_under("Pack/Actor")
        .map_err(|e| Error::Failed(format!("the game's files: {e}")))?
        .into_iter()
        .filter(|f| f.ends_with(".pack.zs") && f.strip_prefix("Pack/Actor/").is_some_and(|n| !n.contains('/')))
        .collect();
    if packs.is_empty() {
        return Err(Error::Failed("the game's files have no Pack/Actor/*.pack.zs: no actors to read".into()));
    }
    let mut out = Scan::default();
    for rel in &packs {
        // (a pack that does not read is left out, as the old tools did)
        let Ok(pack) = files.read(rel) else { continue };
        let Ok(list) = content::sarc::members(&pack) else { continue };
        let members: Members<'_> = list.iter().filter_map(|m| Some((m.name_str()?.to_owned(), m.data))).collect();
        for (name, bytes) in &members {
            if !name.starts_with("Actor/") || !name.ends_with(".engine__actor__ActorParam.bgyml") {
                continue;
            }
            let Some(ap) = root_dict(bytes) else { continue };
            out.actors += 1;
            let Some(Node::Dict(components)) = ap.get("Components") else { continue };
            for (r, v) in components.iter() {
                let Node::String(v) = v else { continue };
                let Ok(v) = std::str::from_utf8(v) else { continue };
                let member = v.strip_prefix('?').unwrap_or(v);
                let Some(ty) = type_of_file(member) else { continue };
                out.refs.entry(String::from_utf8_lossy(r).into_owned()).or_default().insert(ty.to_owned());
                let Some(b) = members.get(member) else { continue };
                // (the type is listed even when its file does not read, as the old tools did)
                let paths = out.types.entry(ty.to_owned()).or_default();
                if let Some(d) = root_dict(b) {
                    merge(paths, &d, "", 0, &members, 0);
                }
            }
        }
    }
    Ok(out)
}

/// A path's types as TypeScript.
fn ts_of(ts: &Types) -> String {
    let mut out: Vec<String> = Vec::new();
    for t in ts {
        let s = match t.strip_suffix("[]") {
            Some(e) => format!(
                "readonly ({})[]",
                match e {
                    "bool" => "boolean",
                    "string" => "string",
                    _ => "Value",
                }
            ),
            None => match t.as_str() {
                "bool" => "boolean".into(),
                "int" | "uint" | "float" | "double" | "int64" | "uint64" => "number | ContentRelative".into(),
                "string" => "string".into(),
                "null" => "null".into(),
                _ => "Value".into(),
            },
        };
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out.join(" | ")
}

/// A name as an identifier's part.
fn ident(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

/// `claysong-components.d.ts`'s text for a scan.
#[must_use]
pub(crate) fn declarations(scan: &Scan) -> String {
    let mut out = String::from(
        "// Written by `Longshot.exe mod types --game` from the game's files on this PC: the player's own copy of the \
         game.\n// Never commit or ship it (the mod's .gitignore lists it); write it again with each game update.\n\
         // Each component type's paths (through the files it names: \"LifeParameters/MaxLife\") and their types.\n\
         import type { Value } from \"claysong\";\nimport type { ContentRelative } from \"claysong/content\";\n\n",
    );
    for (ty, paths) in &scan.types {
        // (a type, not an interface: it fits the index signature it augments)
        out.push_str(&format!("export type {}Paths = {{\n", ident(ty)));
        for (p, ts) in paths {
            if p.contains('#') {
                let clean: String = p.chars().filter(|c| !matches!(c, '`' | '\\' | '$')).collect();
                out.push_str(&format!("  readonly [path: `{}`]: {};\n", clean.replace('#', "${number}"), ts_of(ts)));
            } else {
                out.push_str(&format!("  readonly {}?: {};\n", json!(p), ts_of(ts)));
            }
        }
        out.push_str("};\n");
    }
    out.push_str("\ndeclare module \"claysong/content\" {\n  interface ContentComponents {\n");
    for (r, ts) in &scan.refs {
        let known: Vec<String> =
            ts.iter().filter(|t| scan.types.contains_key(*t)).map(|t| format!("{}Paths", ident(t))).collect();
        if known.is_empty() || r.is_empty() || !r.bytes().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let t = known.join(" | ");
        out.push_str(&format!("    readonly {r}?: {t};\n"));
        if let Some(short) = r.strip_suffix("Ref").filter(|s| !s.is_empty() && !scan.refs.contains_key(*s)) {
            out.push_str(&format!("    readonly {short}?: {t};\n"));
        }
    }
    out.push_str("  }\n}\n");
    out
}

/// `claysong-components.json`'s text for a scan.
#[must_use]
pub(crate) fn data(scan: &Scan) -> String {
    format!(
        "{}\n",
        json!({
            "written": "Longshot.exe mod types --game: the player's own game files; never commit or ship",
            "refs": scan.refs,
            "types": scan.types,
        })
    )
}

/// The tree schema of the romfs's behaviour trees (`content::merge::ainb_schema`'s reading, over the builder's view
/// of the game's files): its text and the trees read.
pub(crate) fn tree_schema(romfs: &dyn Romfs) -> Result<(String, usize)> {
    let mut files = Files { romfs, decoder: crate::cmd::data::decoder(romfs)? };
    let all = romfs.files().map_err(|e| Error::Failed(format!("the game's files: {e}")))?;
    let wanted = |rel: &str| {
        SCHEMA_TOPS.iter().any(|t| rel.strip_prefix(t).is_some_and(|r| r.starts_with('/')))
            && rel.split('/').count() <= 5
            && !rel.split('/').any(|p| p.starts_with('.'))
            && [".pack.zs", ".ainb", ".aidefn.byml.zs"].iter().any(|e| rel.ends_with(e))
    };
    let list: Vec<&String> = all.iter().filter(|r| wanted(r)).collect();
    if list.is_empty() {
        return Err(Error::Failed("the game's files have no behaviour trees to make the tree schema of".into()));
    }
    let mut b = content::ainb::add::SchemaBuilder::new();
    for cat in &SCHEMA_TOPS[1..] {
        let prefix = format!("{cat}/NodeDefinition/");
        if let Some(rel) = list.iter().rfind(|r| r.starts_with(&prefix) && r.ends_with(".aidefn.byml.zs"))
            && let Ok(d) = files.read(rel)
        {
            b.definitions(cat, &d);
        }
    }
    for rel in &list {
        if rel.ends_with(".ainb") {
            if let Ok(d) = files.read(rel) {
                b.tree(None, &d);
            }
        } else if rel.ends_with(".pack.zs")
            && let Ok(d) = files.read(rel)
            && let Ok(members) = content::sarc::members(&d)
        {
            for m in members {
                if let Some(name) = m.name_str().filter(|n| n.ends_with(".ainb")) {
                    b.tree(Some(name), m.data);
                }
            }
        }
    }
    if b.is_full() {
        return Err(Error::Failed("the game's tree schema cannot be made: too many node classes".into()));
    }
    let (trees, _) = b.counts();
    Ok((b.finish("-"), trees))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_component_files_type_is_its_last_part() {
        assert_eq!(type_of_file("Component/LifeParam/X.game__component__LifeParam.bgyml"), Some("LifeParam"));
        assert_eq!(type_of_file("A/B.Plain.bgyml"), Some("Plain"));
        assert_eq!(type_of_file("A/B.bad_name.bgyml"), None);
        assert_eq!(type_of_file("A/B.x__.bgyml"), None);
        assert_eq!(type_of_file("A/B.byml"), None);
    }

    #[test]
    fn the_declarations_name_each_path_and_reference() {
        let mut scan = Scan::default();
        let paths = scan.types.entry("LifeParam".into()).or_default();
        paths.entry("MaxLife".into()).or_default().insert("int".into());
        paths.entry("List".into()).or_default().insert("string[]".into());
        paths.entry("List/#/Name".into()).or_default().insert("string".into());
        scan.refs.entry("LifeRef".into()).or_default().insert("LifeParam".into());
        scan.refs.entry("Odd-Name".into()).or_default().insert("LifeParam".into());
        let d = declarations(&scan);
        assert!(d.contains("export type LifeParamPaths = {\n"), "{d}");
        assert!(d.contains("  readonly \"MaxLife\"?: number | ContentRelative;\n"), "{d}");
        assert!(d.contains("  readonly \"List\"?: readonly (string)[];\n"), "{d}");
        assert!(d.contains("  readonly [path: `List/${number}/Name`]: string;\n"), "{d}");
        assert!(d.contains("    readonly LifeRef?: LifeParamPaths;\n    readonly Life?: LifeParamPaths;\n"), "{d}");
        assert!(!d.contains("Odd-Name"), "{d}");
        let j: serde_json::Value = serde_json::from_str(&data(&scan)).expect("JSON");
        assert_eq!(j["types"]["LifeParam"]["MaxLife"], json!(["int"]));
        assert_eq!(j["refs"]["LifeRef"], json!(["LifeParam"]));
    }
}
