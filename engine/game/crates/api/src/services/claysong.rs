//! The module `claysong`'s own services (`has`, `version`) and `claysong/log` (services.c): a mod's lines, one line
//! each, never a throw. Past [`LOG_LINES`] lines a second a mod's lines are dropped and counted, and the count is said
//! at the next second. The last [`KEPT_LINES`] lines of each mod are kept for the mod inspector (`logs()`), in the
//! shared rings of [`super::inspect::LogRings`].

use std::collections::BTreeMap;

use crate::bindings::{Feature, LogApi, ClaysongApi, Version};
use crate::call::{CallCx, ModId};
use crate::error::ApiResult;
use crate::value::Value;

use super::Services;

/// Lines a mod may log in one second (`MODRT_LOG_LINES`).
pub const LOG_LINES: u32 = 100;
/// The longest line, in bytes; a longer one is cut at a character's start.
pub const LINE_MAX_BYTES: usize = 4095;
/// Lines kept per mod for the inspector (its rings: [`super::inspect::LOG_LINES`]).
pub const KEPT_LINES: usize = super::inspect::LOG_LINES;

/// A log line's level, as the inspector shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// `log.debug` (written at info, marked).
    Debug,
    /// `log.info`.
    Info,
    /// `log.warn`.
    Warn,
    /// `log.error`.
    Error,
}

#[derive(Default)]
struct Window {
    start_ns: i64,
    lines: u32,
    dropped: u32,
}

/// The log's per-mod state: each mod's second and its last lines.
#[derive(Default)]
pub(crate) struct LogState {
    windows: BTreeMap<ModId, Window>,
}

impl LogState {
    pub(crate) fn gone(&mut self, id: &ModId) {
        self.windows.remove(id);
    }
}

/// A number as JavaScript's `String(n)` writes it: the shortest digits that read back the same, in plain notation from
/// 1e-6 to below 1e21 and in exponent notation outside it; -0 is "0".
#[must_use]
pub fn js_number(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d < 0.0 { "-Infinity".into() } else { "Infinity".into() };
    }
    if d == 0.0 {
        return "0".into();
    }
    // (Rust's LowerExp is the shortest round-trip: "d.ddde-x")
    let e = format!("{:e}", d.abs());
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let digits: String = mant.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let k = digits.len() as i64;
    let n = exp.parse::<i64>().unwrap_or(0) + 1;
    let mut out = String::new();
    if d < 0.0 {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push_str(&format!("e{}{}", if n - 1 < 0 { '-' } else { '+' }, (n - 1).abs()));
    }
    out
}

/// Whether a character may not stand in a log line as it is: C0 and C1 controls, DEL, the line and paragraph
/// separators, and the marks and overrides that turn text's direction (a mod's line could pass as the host's).
fn hidden(c: char) -> bool {
    matches!(c, '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}')
}

/// The parts of a log call as one line: joined with spaces, every hidden character a space, cut at
/// [`LINE_MAX_BYTES`] on a character's start.
#[must_use]
pub fn line_of(parts: &[Value]) -> String {
    let mut line = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            line.push(' ');
        }
        let text = match p {
            Value::String(s) | Value::Text(s) => s.clone(),
            Value::Int(n) => n.to_string(),
            Value::Number(n) => js_number(*n),
            Value::Bool(b) => b.to_string(),
            Value::Null => "null".into(),
            Value::Json(j) => j.as_str().to_owned(),
            _ => "[handle]".into(),
        };
        for c in text.chars() {
            if line.len() + c.len_utf8() > LINE_MAX_BYTES {
                return line;
            }
            line.push(if hidden(c) { ' ' } else { c });
        }
    }
    line
}

impl Services {
    fn log_line(&self, cx: &CallCx<'_>, level: LogLevel, parts: &[Value]) {
        let now = host_sys::time::now_ns();
        // (a worker's lines are its mod's: the id is the mod's either way)
        let id = cx.mod_id;
        {
            let mut st = self.log.borrow_mut();
            let w = st.windows.entry(id.clone()).or_default();
            if now - w.start_ns >= 1_000_000_000 || now < w.start_ns {
                if w.dropped > 0 {
                    host_sys::log::warn(&format!(
                        "script runtime: {id}: {} log lines dropped (more than {LOG_LINES} in a second)",
                        w.dropped
                    ));
                }
                *w = Window { start_ns: now, lines: 0, dropped: 0 };
            }
            w.lines += 1;
            if w.lines > LOG_LINES {
                w.dropped += 1;
                return;
            }
        }
        let line = line_of(parts);
        // (the inspector's and the control bridge's rings: shared with the workers' services)
        self.log_rings.push(id, level, &line);
        match level {
            // (always written: at info, marked, so the game's log level does not hide it)
            LogLevel::Debug => host_sys::log::info(&format!("mod runtime: {id}: debug: {line}")),
            LogLevel::Info => host_sys::log::info(&format!("mod runtime: {id}: {line}")),
            LogLevel::Warn => host_sys::log::warn(&format!("mod runtime: {id}: {line}")),
            LogLevel::Error => host_sys::log::error(&format!("mod runtime: {id}: {line}")),
        }
    }

    /// How many log lines all the mods ever wrote: moves on with each (what a copy of [`Self::log_lines`] is kept by).
    #[must_use]
    pub fn log_count(&self) -> u64 {
        self.log_rings.count_all()
    }

    /// A mod's last log lines, oldest first (the inspector's `logs()`).
    #[must_use]
    pub fn log_lines(&self, id: &ModId) -> Vec<(LogLevel, String)> {
        self.log_rings.lines(id, 0).into_iter().map(|l| (l.level, l.text)).collect()
    }
}

/// The game's release (`"<release> (source <fingerprint>)"`: the release), without a leading `v`.
fn release_of(v: &str) -> String {
    v.split(" (").next().unwrap_or("").to_owned()
}

impl ClaysongApi for Services {
    fn version(&self, _cx: &mut CallCx<'_>) -> ApiResult<Version> {
        Ok(Version {
            api: crate::bindings::API_VERSION.to_owned(),
            claysong: release_of(&host_sys::info::version()),
            game_build: host_sys::info::build_id().to_ascii_lowercase(),
        })
    }

    fn has(&self, _cx: &mut CallCx<'_>, feature: Option<Feature>) -> ApiResult<bool> {
        // (None: a name this API version does not have, from a mod for a newer one: false, not an error)
        Ok(feature.is_some_and(|f| self.feature(f)))
    }
}

impl LogApi for Services {
    fn debug(&self, cx: &mut CallCx<'_>, parts: &[Value]) -> ApiResult<()> {
        self.log_line(cx, LogLevel::Debug, parts);
        Ok(())
    }

    fn info(&self, cx: &mut CallCx<'_>, parts: &[Value]) -> ApiResult<()> {
        self.log_line(cx, LogLevel::Info, parts);
        Ok(())
    }

    fn warn(&self, cx: &mut CallCx<'_>, parts: &[Value]) -> ApiResult<()> {
        self.log_line(cx, LogLevel::Warn, parts);
        Ok(())
    }

    fn error(&self, cx: &mut CallCx<'_>, parts: &[Value]) -> ApiResult<()> {
        self.log_line(cx, LogLevel::Error, parts);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_javascript_writes_them() {
        assert_eq!(js_number(0.1), "0.1");
        assert_eq!(js_number(1e21), "1e+21");
        assert_eq!(js_number(1.5e-7), "1.5e-7");
        assert_eq!(js_number(-0.0), "0");
        assert_eq!(js_number(123.0), "123");
        assert_eq!(js_number(0.000_001), "0.000001");
        assert_eq!(js_number(-2.5), "-2.5");
    }

    #[test]
    fn a_line_hides_controls_and_direction_marks() {
        let l = line_of(&[Value::String("a\nb\u{202e}c".into()), Value::Int(3), Value::Bool(true), Value::Null]);
        assert_eq!(l, "a b c 3 true null");
        assert_eq!(release_of("1.2.3 (source abc)"), "1.2.3");
    }
}
