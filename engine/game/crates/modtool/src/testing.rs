//! The tests' stand-in for the builder: a [`BuilderCx`] over a scratch folder, whose play records its requests,
//! and a command run with its output kept.

use std::cell::RefCell;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use crate::cx::{BuilderCx, Confirmation, OutputMode, PlayRequest};
use crate::error::Result;
use crate::out::Out;

/// A scratch folder of the test's own under the target folder (never the system's temp folder, which is RAM on
/// some PCs), removed when dropped.
#[derive(Debug)]
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(name: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tmp"));
        let dir = base.join(format!("modtool-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Writes `text` at `rel` under the scratch folder, its folders made.
    pub(crate) fn write(&self, rel: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("folders");
        std::fs::write(&p, text).expect("write");
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A sink a test reads back.
#[derive(Debug, Clone, Default)]
pub(crate) struct Captured(Arc<Mutex<Vec<u8>>>);

impl Captured {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().expect("lock")).into_owned()
    }
}

impl Write for Captured {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The builder's context, as the tests have it.
#[derive(Debug)]
pub(crate) struct FakeBuilder {
    pub(crate) cache: Scratch,
    pub(crate) profile_dir: Option<PathBuf>,
    pub(crate) version_dir: Option<PathBuf>,
    pub(crate) output: OutputMode,
    /// The plays asked for.
    pub(crate) plays: Rc<RefCell<Vec<PlayRequest>>>,
    /// The confirmations asked for.
    pub(crate) asked: Rc<RefCell<Vec<Confirmation>>>,
    /// What the player answers each confirmation.
    pub(crate) accept: bool,
}

impl FakeBuilder {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            cache: Scratch::new(&format!("{name}-cache")),
            profile_dir: None,
            version_dir: None,
            output: OutputMode::Text,
            plays: Rc::default(),
            asked: Rc::default(),
            accept: false,
        }
    }

    /// Runs `f` with the context.
    pub(crate) fn with<T>(&self, f: impl FnOnce(&BuilderCx<'_>) -> T) -> T {
        let plays = Rc::clone(&self.plays);
        let play = move |r: PlayRequest| {
            plays.borrow_mut().push(r);
            ExitCode::SUCCESS
        };
        let (asked, accept) = (Rc::clone(&self.asked), self.accept);
        let confirm = move |c: &Confirmation| {
            asked.borrow_mut().push(c.clone());
            accept
        };
        let cx = BuilderCx {
            profile_dir: self.profile_dir.clone(),
            game_input: None,
            version_dir: self.version_dir.clone(),
            cache_dir: self.cache.path().to_path_buf(),
            output: self.output,
            play: &play,
            confirm: &confirm,
        };
        f(&cx)
    }

    /// Runs a command (`mod <args>`) as the builder would, its output kept: the outcome and what it printed.
    pub(crate) fn run(&self, args: &[&str]) -> (Result<()>, String) {
        let sink = Captured::default();
        let mut out = Out::to(self.output, Box::new(sink.clone()));
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (command, rest) = args.split_first().expect("a command");
        let command = command.to_string_lossy().into_owned();
        let outcome = self.with(|cx| crate::dispatch(&command, rest, cx, &mut out));
        out.finish(&command, &outcome);
        (outcome, sink.text())
    }
}

/// The `mod.toml` of a manifest the test writes as JSON (`json`, the short way to write one inline): the same value.
pub(crate) fn toml_of(json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(json).expect("a manifest's JSON");
    toml::to_string(&v).expect("a manifest as TOML")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_and_an_unknown_command() {
        let b = FakeBuilder::new("help");
        let (r, text) = b.run(&["help"]);
        assert!(r.is_ok());
        assert!(text.contains("source add"));
        let (r, _) = b.run(&["nope"]);
        assert!(matches!(r, Err(crate::Error::Usage(_))));
    }

    #[test]
    fn json_output_is_one_document() {
        let mut b = FakeBuilder::new("json");
        b.output = OutputMode::Json;
        let mods = Scratch::new("json-mod");
        mods.write("src/main.ts", "export const a = 1;\n");
        let dir = mods.path().to_string_lossy().into_owned();
        let (r, text) = b.run(&["format", &dir, "--check"]);
        assert!(r.is_ok(), "{text}");
        let doc: serde_json::Value = serde_json::from_str(text.trim()).expect("one JSON document");
        assert_eq!(doc["ok"], true);
        assert_eq!(doc["command"], "format");
        assert_eq!(doc["result"]["files"], 1);
    }
}
