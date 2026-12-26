//! `mod sites port [folder] --to IMAGE [--from IMAGE] [--write] [--json]`: a mod's own hook sites (its `sites.toml`: a
//! player's unsafe mod, assets of the unsafe tier in docs/modding/unsafe.md, or a built-in mod's, `game/mods/<name>`)
//! found in another game build, and with `--write` each found one's entry for that build added to its row
//! (`builds.<id> = { fn = "f_..." }`). On the builder's own crates: the table is read by site-table's reader (the one
//! the build uses, so a table this reads is one the build takes), and each site is looked for in main's code as the
//! lift looks for it (`sites::modsites::find_one`), so a site this finds is one the build will find.
//!
//! IMAGE is what a lift made of a build on this PC from the player's own dump: a folder with `image.json` and
//! `image.bin`, or a lift's work folder (`<work>/sa/image`). Nothing is sent anywhere; only what the table already
//! holds (names, an offset, masked words) and words of the player's own build in a suggestion are printed or written.
//!
//! Each site of the mod's own (a row that names one of the game's sites is the game's table's to find) is:
//!
//! - already there: its row has an entry for the `--to` build;
//! - found: its signature (the row's own, else an entry's of another build, the `--from` build's first) is in the
//!   `--to` build's code once and its guards hold: its function there, which `--write` writes as the build's entry
//!   (with the other entry's offset, signature and guards when the signature was that entry's);
//! - else, with `--from` (the image of a build the site has an entry for), its code there grown into a longer signature,
//!   the words after its signature in that build, up to [`sites::MAX_WORDS`], when that finds it once: written as the
//!   entry's own signature;
//! - else for a person: not there, or there several times.
//!
//! The result (`--output json`, and `--json`'s text): `{"build", "sites": [{"name", "ok", "function", "why",
//! "suggest": {"signature", "function"} | null}]}`. The command fails when a site is not found.

use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};
use sites::modsites::find_one;
use sites::{MAX_WORDS, MaskedWord, Row, Signature, Site, Space, build_entry, check_site, for_build, found_alone};
use toml::Table;

use crate::args::Args;
use crate::cx::{BuilderCx, OutputMode};
use crate::error::{Error, Result};
use crate::moddir;
use crate::out::Out;

/// A mod's sites file, beside its `mod.toml`.
const TABLE: &str = "sites.toml";

/// Runs `mod sites <subcommand>`.
pub(crate) fn run(args: &[OsString], _cx: &BuilderCx<'_>, out: &mut Out) -> Result<()> {
    let a = Args::parse("sites", args, &["--write", "--json"], &["--to", "--from"])?;
    match a.plain.first().map(String::as_str) {
        Some("port") => {}
        other => {
            return Err(Error::Usage(format!(
                "mod sites: the one subcommand is port{}",
                other.map(|o| format!(", not {o}")).unwrap_or_default()
            )));
        }
    }
    let rest = a.at_most("sites port", 2)?;
    let dir = moddir::folder(rest.get(1..).unwrap_or_default());
    let to = a.value("--to").ok_or_else(|| {
        Error::Usage(
            "mod sites port: --to IMAGE names the build to port to: the image a lift made of it (<work>/sa/image, or \
             the work folder)"
                .into(),
        )
    })?;
    let table = dir.join(TABLE);
    let text = match std::fs::read_to_string(&table) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::Failed(format!(
                "{} has no {TABLE}: only a mod with hook sites of its own has one",
                dir.display()
            )));
        }
        Err(e) => return Err(Error::io(&table, e)),
    };
    let rows: Vec<Table> = sites::parse_rows(&text, &table.display().to_string(), true)
        .map_err(|e| Error::Failed(e.to_string()))?
        .into_iter()
        .filter_map(|r| match r {
            Row::Site(t) => Some(t),
            Row::Reference(_) => None,
        })
        .collect();
    let new = Build::load(Path::new(to))?;
    let old = a.value("--from").map(|f| Build::load(Path::new(f))).transpose()?;
    let new_space = new.space()?;
    let old_space = old.as_ref().map(Build::space).transpose()?;
    let results =
        port(&rows, (&new_space, new.id.as_str()), old_space.as_ref().zip(old.as_ref().map(|o| o.id.as_str())));
    let doc = json!({"build": new.id, "sites": results.iter().map(Ported::json).collect::<Vec<_>>()});
    if a.has("--json") && out.mode() == OutputMode::Text {
        out.line(serde_json::to_string_pretty(&doc).unwrap_or_default());
    } else {
        out.line(format!(
            "sites port: {} site(s) of {} in build {}",
            results.len(),
            table.display(),
            if new.id.is_empty() { "(no build id)" } else { &new.id }
        ));
        for r in &results {
            match &r.found {
                Ok(f) if r.entry.is_none() => out.line(format!("  there  {}: {f} (its entry for the build)", r.name)),
                Ok(f) => out.line(format!("  found  {}: {f}", r.name)),
                Err(why) => out.line(format!("  needs a person  {}: {why}", r.name)),
            }
            if let Some((sig, f)) = &r.suggest {
                out.line(format!("    a longer signature finds it once ({f}): signature = \"{sig}\""));
            }
        }
    }
    if a.has("--write") {
        write(&table, &text, &results, &new.id, out)?;
    }
    out.result(doc);
    let missing = results.iter().filter(|r| r.found.is_err()).count();
    if missing > 0 {
        return Err(Error::Failed(format!("{missing} site(s) not found in build {}: each needs a person", new.id)));
    }
    Ok(())
}

/// A build's image, as a lift wrote it.
struct Build {
    image: image::Image,
    /// main's build id, lower case (as the lift reads it).
    id: String,
}

impl Build {
    /// The image at `path`: the folder itself, or `<path>/sa/image` of a lift's work folder.
    fn load(path: &Path) -> Result<Build> {
        let dir = [path.to_path_buf(), path.join("sa").join("image")]
            .into_iter()
            .find(|d| d.join("image.json").is_file() && d.join("image.bin").is_file())
            .ok_or_else(|| {
                Error::Failed(format!(
                    "{}: no image here (image.json and image.bin of a lift: <work>/sa/image)",
                    path.display()
                ))
            })?;
        let image = image::Image::load(&dir)
            .map_err(|e| Error::Failed(format!("{}: not an image this can read ({e})", dir.display())))?;
        let id = image.module("main").map(|m| m.build_id.to_ascii_lowercase()).unwrap_or_default();
        Ok(Build { image, id })
    }

    fn space(&self) -> Result<Space<'_>> {
        Space::of(&self.image, "main").ok_or_else(|| Error::Failed("the image has no main module with code".into()))
    }
}

/// What became of one site.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ported {
    name: String,
    /// The function it is in (`f_<address>`), or why it was not found.
    found: std::result::Result<String, String>,
    /// The entry `--write` adds for the build (`{ fn = ..., ... }`'s inside); `None` when its row has one, or it was
    /// not found.
    entry: Option<String>,
    /// A longer signature that finds it once, and the function it finds (written into its entry).
    suggest: Option<(String, String)>,
}

impl Ported {
    fn json(&self) -> Value {
        json!({
            "name": self.name,
            "ok": self.found.is_ok(),
            "function": self.found.as_ref().ok(),
            "why": self.found.as_ref().err().map_or("", String::as_str),
            "suggest": self.suggest.as_ref().map(|(s, f)| json!({"signature": s, "function": f})),
        })
    }
}

fn function(entry: u64) -> String {
    format!("f_{entry:08x}")
}

/// A signature's text from its words (the format's: `value/mask` where a nibble mask cannot say it).
fn text_of(words: &[MaskedWord]) -> String {
    words
        .iter()
        .map(|w| if w.is_whole() { format!("{:08x}", w.value) } else { format!("{:08x}/{:08x}", w.value, w.mask) })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A signature that finds the site once in `new`: its own words, then the words after them in `old` (where its
/// signature is at `at_old`), whole, up to [`MAX_WORDS`]; `None` when none does.
fn longer(sig: &Signature, at_old: u64, old: &Space<'_>, new: &Space<'_>) -> Option<(Signature, u64)> {
    let mut words = sig.words().to_vec();
    let mut i = old.index(at_old)?.checked_add(words.len())?;
    while words.len() < MAX_WORDS {
        let &w = old.code.get(i)?;
        words.push(MaskedWord { value: w, mask: u32::MAX });
        i += 1;
        let s = Signature::parse(&text_of(&words)).ok()?;
        match s.find(&new.code, new.base, 2)[..] {
            [hit] => return Some((s, hit)),
            [] => return None,
            _ => {}
        }
    }
    None
}

/// A merged site's table (a row as one build has it) checked as the format reads it, its signature's search made by
/// the build's lift (`located` false: found by its signature alone).
fn as_site(merged: Table) -> std::result::Result<Site, String> {
    check_site(&merged, None)
}

/// A value of an entry as a table writes it: offsets in hex, the rest as TOML does.
fn toml_value(key: &str, v: &toml::Value) -> String {
    match v {
        toml::Value::Integer(n) if matches!(key, "offset" | "signature_offset" | "to") && *n >= 0 => format!("{n:#x}"),
        other => other.to_string(),
    }
}

/// One row's entry for a new build: `fn`, then the keys of `from` (another build's entry the signature came from)
/// but its `fn`, `signature` replaced by `signature` when given.
fn entry_text(entry: u64, from: Option<&Table>, signature: Option<&str>) -> String {
    let mut parts = vec![format!("fn = \"{}\"", function(entry))];
    let mut from: Vec<(&String, &toml::Value)> = from.into_iter().flatten().collect();
    from.sort_by(|a, b| a.0.cmp(b.0));
    for (k, v) in from {
        if k == "fn" || (k == "signature" && signature.is_some()) {
            continue;
        }
        parts.push(format!("{k} = {}", toml_value(k, v)));
    }
    if let Some(sig) = signature {
        parts.push(format!("signature = \"{sig}\""));
    }
    parts.join(", ")
}

/// Each of the mod's own sites looked for in `new` (its space and build id): with `old` (a build one of its entries
/// names), its code there grown into a longer signature when nothing else finds it.
fn port(rows: &[Table], new: (&Space<'_>, &str), old: Option<(&Space<'_>, &str)>) -> Vec<Ported> {
    let mut out = Vec::new();
    for row in rows {
        let name = row.get("name").and_then(toml::Value::as_str).unwrap_or_default().to_owned();
        let mut r = Ported { name, found: Err(String::new()), entry: None, suggest: None };
        if let Some(e) = build_entry(row, new.1) {
            r.found = match e.get("fn").and_then(toml::Value::as_str) {
                Some(f) => Ok(f.to_owned()),
                None => Ok("(no fn: a vslot's)".into()),
            };
            out.push(r);
            continue;
        }
        // (the finders, in order: the row's own signature, then each other build's entry's, the --from build's first)
        let mut tries: Vec<(Option<Table>, Table)> = Vec::new();
        if let Some(m) = found_alone(row) {
            tries.push((None, m));
        }
        let mut keys: Vec<String> =
            row.get("builds").and_then(toml::Value::as_table).map(|b| b.keys().cloned().collect()).unwrap_or_default();
        keys.sort();
        if let Some((_, id)) = old {
            keys.sort_by_key(|k| !id.starts_with(k.as_str()));
        }
        for k in &keys {
            if let (Ok(Some((mut merged, _))), Some(e)) = (for_build(row, k), build_entry(row, k))
                && merged.contains_key("signature")
                && !["point", "within", "fingerprint"].iter().any(|x| merged.contains_key(*x))
            {
                merged.insert("function".into(), toml::Value::String("f_00000000".into()));
                tries.push((Some(e.clone()), merged));
            }
        }
        let mut why = Vec::new();
        for (from, merged) in &tries {
            match as_site(merged.clone()).and_then(|s| find_one(&s, false, new.0)) {
                Ok((_, entry)) => {
                    r.entry = Some(entry_text(entry, from.as_ref(), None));
                    r.found = Ok(function(entry));
                    break;
                }
                Err(e) => why.push(e),
            }
        }
        if r.found.is_err() {
            // (the --from build's code after the signature, grown until it finds the site once)
            if let Some((space, id)) = old
                && let Some(e) = build_entry(row, id)
                && let Ok(Some((merged, _))) = for_build(row, id)
                && let Ok(site) = as_site(merged)
                && let Ok((at_old, _)) = find_one(&site, true, space)
                && let Some(c) = site.code()
                && let Some(sig) = &c.signature
                && let Some((s, hit)) = longer(sig, at_old, space, new.0)
            {
                let entry = hit.wrapping_sub_signed(c.signature_offset);
                let text = s.to_string();
                r.entry = Some(entry_text(entry, Some(e), Some(&text)));
                r.suggest = Some((text, function(entry)));
                r.found = Ok(function(entry));
            } else {
                r.found = Err(if why.is_empty() {
                    "no signature to find it by (none of its own, and no entry's)".into()
                } else {
                    why.join("; ")
                });
            }
        }
        out.push(r);
    }
    out
}

/// The `builds` key for build `id` in a row whose keys are `taken`: its id's first 8 hex digits, or more until no key
/// starts the other.
fn key_for(id: &str, taken: &[String]) -> String {
    (8..=id.len())
        .map(|n| &id[..n])
        .find(|k| !taken.iter().any(|t| t.starts_with(k) || k.starts_with(t.as_str())))
        .unwrap_or(id)
        .to_owned()
}

/// `--write`: each found site's entry for `build` added to its row, `table` written again when that changed it, and
/// read back by the reader the build uses first.
fn write(table: &Path, text: &str, results: &[Ported], build: &str, out: &mut Out) -> Result<()> {
    if !sites::is_build_key(build) || build.len() != 40 {
        return Err(Error::Failed("the --to image has no build id a table takes: nothing written".into()));
    }
    let new = add_entries(text, results, build);
    if new != text {
        if let Err(e) = sites::parse_rows(&new, &table.display().to_string(), true) {
            return Err(Error::Failed(format!("the entries would not read, nothing written: {e}")));
        }
        super::pack::write_whole(table, new.as_bytes())?;
        out.line(format!("sites port: {}: an entry for {build} for each site found", table.display()));
    }
    Ok(())
}

/// The table's text with each found site's entry for `build` added to its row: a `builds.<key> = { ... }` line after
/// the row's last key before any subtable of it (`[site.builds.<id>]`), so the line is the row's own.
fn add_entries(text: &str, results: &[Ported], build: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    for line in text.split_inclusive('\n') {
        match blocks.last_mut() {
            Some(b) if !line.starts_with("[[") => b.push_str(line),
            _ => blocks.push(line.to_owned()),
        }
    }
    for b in &mut blocks {
        if !b.starts_with("[[site]]") {
            continue;
        }
        let Ok(doc) = b.parse::<Table>() else { continue };
        let row =
            doc.get("site").and_then(toml::Value::as_array).and_then(|a| a.first()).and_then(toml::Value::as_table);
        let Some(row) = row else { continue };
        let name = row.get("name").and_then(toml::Value::as_str).unwrap_or_default();
        let Some(entry) = results.iter().find(|r| r.name == name).and_then(|r| r.entry.as_ref()) else { continue };
        let taken: Vec<String> =
            row.get("builds").and_then(toml::Value::as_table).map(|t| t.keys().cloned().collect()).unwrap_or_default();
        let line = format!("builds.{} = {{ {entry} }}\n", key_for(build, &taken));
        let lines: Vec<&str> = b.split_inclusive('\n').collect();
        let end = lines.iter().position(|l| l.starts_with('[') && !l.starts_with("[[")).unwrap_or(lines.len());
        let last = (0..end).rev().find(|&i| !lines[i].trim().is_empty() && !lines[i].trim_start().starts_with('#'));
        let at = last.map_or(end, |i| i + 1);
        let mut new: String = lines[..at].concat();
        if !new.ends_with('\n') {
            new.push('\n');
        }
        new.push_str(&line);
        new.push_str(&lines[at..].concat());
        *b = new;
    }
    blocks.concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeBuilder, Scratch};

    const BUILD: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "1111111111111111111111111111111111111111";

    /// A made-up image of main's code: these words from 0x80000000.
    fn image(dir: &Path, build: &str, words: &[u32]) {
        std::fs::create_dir_all(dir).expect("a folder");
        let bin: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let (base, n) = (0x8000_0000u64, bin.len() as u64);
        let meta = json!({"base": base, "end": base + n, "modules": [{"name": "main", "base": base, "size": n,
            "build_id": build, "segments": [{"name": ".text", "addr": base, "size": n}]}]});
        std::fs::write(dir.join("image.bin"), bin).expect("written");
        std::fs::write(dir.join("image.json"), meta.to_string()).expect("written");
    }

    const A: u32 = 0xaaaa_0001;
    const B: u32 = 0xbbbb_0002;
    const C: u32 = 0xcccc_0003;
    const E: u32 = 0xeeee_0005;

    fn row(name: &str, sig: &str, extra: &str) -> String {
        format!(
            "[[site]]\nname = \"{name}\"\ndoc = \"a site\"\nat = \"entry\"\nshape = \"event\"\nthread = \"worker\"\n\
             {sig}args = [\"x0:ptr:it\"]\n{extra}\n"
        )
    }

    #[test]
    fn sites_found_again_and_written() {
        let s = Scratch::new("sites-port");
        image(&s.path().join("new"), BUILD, &[A, B, C, 0, A, B, E, 0]);
        image(&s.path().join("old/sa/image"), OTHER, &[9, 9, A, B, E, 0, 0, 0]);
        let old_key = &OTHER[..8];
        let table = format!(
            "format = 1\n\n{}{}{}",
            // (one: its own signature finds it once)
            row(
                "one",
                "signature = \"aaaa0001 bbbb0002 cccc0003\"\n",
                &format!("builds.{old_key} = {{ fn = \"f_80000400\" }}\n")
            ),
            // (two: its signature is twice in the new code; the old build's code after it finds it once)
            row(
                "two",
                "",
                &format!("builds.{old_key} = {{ fn = \"f_80000008\", signature = \"aaaa0001 bbbb0002\" }}\n")
            ),
            // (three: its signature is nowhere in the new code)
            row("three", "signature = \"dddd0004\"\n", "")
        );
        s.write("mod/sites.toml", &table);
        let dir = s.path().join("mod").to_string_lossy().into_owned();
        let new = s.path().join("new").to_string_lossy().into_owned();
        let old = s.path().join("old").to_string_lossy().into_owned();
        let b = FakeBuilder::new("sites-port");
        let (r, text) = b.run(&["sites", "port", &dir, "--to", &new, "--from", &old, "--write"]);
        assert!(matches!(r, Err(Error::Failed(_))), "three needs a person: {text}");
        assert!(text.contains("  found  one: f_80000000"), "{text}");
        assert!(text.contains("  found  two: f_80000010"), "{text}");
        assert!(
            text.contains("a longer signature finds it once (f_80000010): signature = \"aaaa0001 bbbb0002 eeee0005\""),
            "{text}"
        );
        assert!(text.contains("  needs a person  three:"), "{text}");
        let written = std::fs::read_to_string(s.path().join("mod/sites.toml")).expect("there");
        let key = &BUILD[..8];
        assert!(written.contains(&format!("builds.{key} = {{ fn = \"f_80000000\" }}\n")), "{written}");
        assert!(
            written.contains(&format!(
                "builds.{key} = {{ fn = \"f_80000010\", signature = \"aaaa0001 bbbb0002 eeee0005\" }}\n"
            )),
            "{written}"
        );
        assert_eq!(written.matches(&format!("builds.{key}")).count(), 2, "three is not written: {written}");
        assert!(sites::modsites::parse_mod_table(&written, "t").is_ok(), "the build still reads it");

        // (the second time, each found one has its entry: there, and the file as it is)
        let (_, text) = b.run(&["sites", "port", &dir, "--to", &new, "--write"]);
        assert!(text.contains("  there  one: f_80000000"), "{text}");
        assert_eq!(std::fs::read_to_string(s.path().join("mod/sites.toml")).expect("there"), written);
    }

    #[test]
    fn an_entry_goes_before_a_row_s_subtable_with_a_key_of_its_own() {
        let results = [Ported {
            name: "one".into(),
            found: Ok("f_80000010".into()),
            entry: Some("fn = \"f_80000010\"".into()),
            suggest: None,
        }];
        let text = format!(
            "format = 1\n{}[site.builds.01234567aa]\nfn = \"f_80000400\"\n",
            row("one", "signature = \"aaaa0001\"\n", "")
        );
        let out = add_entries(&text, &results, BUILD);
        assert!(
            out.contains("args = [\"x0:ptr:it\"]\nbuilds.012345678 = { fn = \"f_80000010\" }\n\n[site.builds"),
            "{out}"
        );
        assert!(sites::parse_rows(&out, "t", true).is_ok(), "{out}");
        assert_eq!(key_for(BUILD, &[]), &BUILD[..8]);
    }

    #[test]
    fn usage_and_missing_inputs() {
        let b = FakeBuilder::new("sites-usage");
        assert!(matches!(b.run(&["sites"]).0, Err(Error::Usage(_))));
        assert!(matches!(b.run(&["sites", "move"]).0, Err(Error::Usage(_))));
        assert!(matches!(b.run(&["sites", "port"]).0, Err(Error::Usage(_))), "--to is needed");
        let s = Scratch::new("sites-none");
        let dir = s.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["sites", "port", &dir, "--to", &dir]);
        assert!(matches!(r, Err(Error::Failed(_))), "no sites.toml: {text}");
    }
}
