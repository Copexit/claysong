//! What a command says: lines for a person, or with `--output json` one JSON document a launcher reads.
//!
//! The document is `{"ok": true, "command": "...", "result": {...}, "notes": ["..."]}`, or on a failure
//! `{"ok": false, "command": "...", "error": {"code": "...", "text": "..."}, "result": ..., "notes": [...]}`: `result`
//! is what the command made or found (each command documents its own; `null` when nothing), `notes` the lines a person
//! would have read. Nothing else goes to stdout in that mode.

use std::io::Write;

use serde_json::{Value, json};

use crate::cx::OutputMode;
use crate::error::Error;

/// A command's output.
pub struct Out {
    mode: OutputMode,
    sink: Box<dyn Write>,
    notes: Vec<String>,
    result: Option<Value>,
    streamed: bool,
}

impl std::fmt::Debug for Out {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Out").field("mode", &self.mode).field("notes", &self.notes).finish_non_exhaustive()
    }
}

impl Out {
    /// Output to stdout.
    #[must_use]
    pub fn stdout(mode: OutputMode) -> Self {
        Self::to(mode, Box::new(std::io::stdout()))
    }

    /// Output to `sink` (a test's buffer).
    #[must_use]
    pub fn to(mode: OutputMode, sink: Box<dyn Write>) -> Self {
        Self { mode, sink, notes: Vec::new(), result: None, streamed: false }
    }

    /// The mode.
    #[must_use]
    pub fn mode(&self) -> OutputMode {
        self.mode
    }

    /// A line for a person: printed now, or kept as a note in the JSON document.
    pub fn line(&mut self, text: impl Into<String>) {
        let text = text.into();
        match self.mode {
            OutputMode::Text => {
                let _ = writeln!(self.sink, "{text}");
            }
            OutputMode::Json => self.notes.push(text),
        }
    }

    /// What the command made, for the JSON document (text mode prints nothing of it: its lines said it).
    pub fn result(&mut self, value: Value) {
        self.result = Some(value);
    }

    /// A line of a stream (`watch`'s events), on stdout as it comes, in JSON mode one JSON value; the document at the
    /// end then says only a failure.
    pub fn stream(&mut self, value: &Value) {
        self.streamed = true;
        let _ = writeln!(self.sink, "{value}");
        let _ = self.sink.flush();
    }

    /// The end of the command: the JSON document, or the failure on stderr.
    pub fn finish(mut self, command: &str, outcome: &Result<(), Error>) {
        match (self.mode, outcome) {
            (OutputMode::Text, Ok(())) => {}
            (OutputMode::Json, Ok(())) if self.streamed => {}
            (OutputMode::Text, Err(e)) => eprintln!("mod {command}: {e}"),
            (OutputMode::Json, _) => {
                let doc = match outcome {
                    Ok(()) => json!({
                        "ok": true, "command": command,
                        "result": self.result.take().unwrap_or(Value::Null), "notes": self.notes,
                    }),
                    // (what it found is kept: `check`'s problems are the failure's reason)
                    Err(e) => json!({
                        "ok": false, "command": command,
                        "error": {"code": e.code(), "text": e.to_string()},
                        "result": self.result.take().unwrap_or(Value::Null), "notes": self.notes,
                    }),
                };
                let _ = writeln!(self.sink, "{doc}");
            }
        }
        let _ = self.sink.flush();
    }
}
