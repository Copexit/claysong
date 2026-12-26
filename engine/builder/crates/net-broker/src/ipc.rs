//! Local endpoints of `claysong/ipc` (`host/ipc_endpoint.h`, docs/modding/ipc.md): the grammar of the patterns a
//! manifest's `"ipc"` declares and of the endpoints a mod connects to, whether one matches the other, and where an
//! endpoint is on this system.
//!
//! A pattern is `unix:` and a path, or `pipe:` and a Windows named pipe's name, at most [`ENDPOINT_MAX`] bytes. A path is
//! absolute or starts with `$XDG_RUNTIME_DIR`, `$TMPDIR` or `$HOME` then `/`; its parts are each one or more of letters,
//! digits, `.`, `_` and `-`, and none is `.` or `..`. A pipe's name is one such part. Either may hold ranges `{a-b}`
//! (whole numbers 0 to 65535 with no leading 0, a <= b, at most [`RANGES_MAX`]). An endpoint is written the same with no
//! range, and matches a pattern when the two are the same text but each range, where the endpoint has a number in it.

use crate::wire::NetResult;

/// Bytes of a pattern or an endpoint.
pub const ENDPOINT_MAX: usize = 200;
/// Ranges in one pattern.
pub const RANGES_MAX: usize = 4;

const VARS: [&str; 3] = ["$XDG_RUNTIME_DIR", "$TMPDIR", "$HOME"];

/// The variable a unix: path starts with, and its length.
fn var_at(p: &[u8]) -> Option<usize> {
    VARS.iter().find(|v| p.starts_with(v.as_bytes())).map(|v| v.len())
}

fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || c == b'-'
}

/// A whole number at p written without a leading 0, at most 65535: its value and length.
fn number_at(p: &[u8]) -> Option<(u32, usize)> {
    let k = p.iter().take(6).take_while(|c| c.is_ascii_digit()).count();
    if k == 0 || k > 5 || (k > 1 && p[0] == b'0') {
        return None;
    }
    let v = p[..k].iter().fold(0u32, |v, &c| v * 10 + u32::from(c - b'0'));
    (v <= 65535).then_some((v, k))
}

/// A range `{a-b}` at p: its bounds and length.
fn range_at(p: &[u8]) -> Option<(u32, u32, usize)> {
    if p.first() != Some(&b'{') {
        return None;
    }
    let (a, k1) = number_at(&p[1..])?;
    if p.get(1 + k1) != Some(&b'-') {
        return None;
    }
    let (b, k2) = number_at(&p[2 + k1..])?;
    if p.get(2 + k1 + k2) != Some(&b'}') || a > b {
        return None;
    }
    Some((a, b, 3 + k1 + k2))
}

/// A pattern (`ranges`) or an endpoint: `Ok`, or why it is not one (`ipc_pattern_check`).
pub fn pattern_check(p: &str, ranges: bool) -> Result<(), String> {
    let b = p.as_bytes();
    if b.is_empty() || b.len() > ENDPOINT_MAX {
        return Err(format!("an endpoint is 1 to {ENDPOINT_MAX} bytes"));
    }
    let (unix, mut s) = if let Some(r) = b.strip_prefix(b"unix:") {
        (true, r)
    } else if let Some(r) = b.strip_prefix(b"pipe:") {
        (false, r)
    } else {
        let head: String = p.chars().take(40).collect();
        return Err(format!("\"{head}\" is neither unix:<path> nor pipe:<name>"));
    };
    if unix {
        if let Some(r) = s.strip_prefix(b"/") {
            s = r;
        } else if let Some(vn) = var_at(s).filter(|&vn| s.get(vn) == Some(&b'/')) {
            s = &s[vn + 1..];
        } else {
            return Err("a unix: path is absolute, or starts with $XDG_RUNTIME_DIR/, $TMPDIR/ or $HOME/".into());
        }
    }
    let mut nranges = 0;
    loop {
        let part_start = s;
        let (mut dots, mut others) = (0usize, false);
        while let Some(&c) = s.first() {
            if c == b'/' {
                break;
            }
            if c == b'{' {
                if !ranges {
                    return Err("an endpoint has a number where its pattern has a range: no \"{\"".into());
                }
                let Some((_, _, n)) = range_at(s) else {
                    return Err("a range is {a-b}: whole numbers 0 to 65535 with no leading 0, a no more than b".into());
                };
                nranges += 1;
                if nranges > RANGES_MAX {
                    return Err(format!("at most {RANGES_MAX} ranges a pattern"));
                }
                s = &s[n..];
                others = true;
                continue;
            }
            if !name_char(c) {
                return Err(format!("'{}' is not a letter, a digit, '.', '_' or '-'", c as char));
            }
            if c == b'.' {
                dots += 1;
            } else {
                others = true;
            }
            s = &s[1..];
        }
        let n = part_start.len() - s.len();
        if n == 0 {
            return Err(if unix {
                "a path has no empty part (no \"//\", nothing after a last \"/\")".into()
            } else {
                "a pipe has a name".into()
            });
        }
        if !others && dots <= 2 && n == dots {
            return Err("a path has no \".\" or \"..\" part".into());
        }
        if s.is_empty() {
            return Ok(());
        }
        if !unix {
            return Err("a pipe's name has no \"/\"".into());
        }
        s = &s[1..];
    }
}

/// Whether `p` is a pattern.
pub fn pattern_ok(p: &str) -> bool {
    pattern_check(p, true).is_ok()
}

/// Whether `e` is an endpoint.
pub fn endpoint_ok(e: &str) -> bool {
    pattern_check(e, false).is_ok()
}

fn match_at(p: &[u8], e: &[u8]) -> bool {
    let (mut p, mut e) = (p, e);
    loop {
        if let Some((a, b, rn)) = range_at(p) {
            let mut v = 0u32;
            for k in 1..=5 {
                let Some(&c) = e.get(k - 1).filter(|c| c.is_ascii_digit()) else { break };
                v = v * 10 + u32::from(c - b'0');
                if k > 1 && e[0] == b'0' {
                    break; // (no leading 0)
                }
                if v >= a && v <= b && match_at(&p[rn..], &e[k..]) {
                    return true;
                }
                if v > b {
                    break;
                }
            }
            return false;
        }
        match (p.first(), e.first()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x == y => {
                p = &p[1..];
                e = &e[1..];
            }
            _ => return false,
        }
    }
}

/// Whether endpoint `e` is one of pattern `p`'s (`ipc_endpoint_matches`).
pub fn endpoint_matches(p: &str, e: &str) -> bool {
    pattern_ok(p) && endpoint_ok(e) && match_at(p.as_bytes(), e.as_bytes())
}

/// Whether `e` matches any of `patterns`.
pub fn endpoint_in(patterns: &[String], e: &str) -> bool {
    patterns.iter().any(|p| endpoint_matches(p, e))
}

/// A Unix socket's path at most (`sun_path` less its NUL).
pub const UNIX_PATH_MAX: usize = 107;

/// Where an endpoint is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A Unix socket's path.
    Unix(String),
    /// A Windows named pipe's path, `\\.\pipe\<name>`.
    Pipe(String),
}

/// An endpoint as the engine reaches it (`bnet_ipc_resolve`): a unix: path, its variable put in from `env`, or a pipe's
/// path. `Err`: [`NetResult::Unavailable`] (a variable unset, empty or not an absolute path; unix: on Windows, pipe:
/// elsewhere) or [`NetResult::Failed`] (not an endpoint, or too long for a socket), with why.
pub fn resolve(e: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Place, (NetResult, String)> {
    if !endpoint_ok(e) {
        return Err((NetResult::Failed, "not a local endpoint".into()));
    }
    if let Some(rest) = e.strip_prefix("unix:") {
        if cfg!(windows) {
            return Err((
                NetResult::Unavailable,
                format!("{e}: a unix: endpoint is not reached on Windows (its programs answer on pipe:)"),
            ));
        }
        if rest.starts_with('/') {
            if rest.len() > UNIX_PATH_MAX {
                return Err((NetResult::Failed, format!("{e}: the path is too long")));
            }
            return Ok(Place::Unix(rest.into()));
        }
        let Some(vn) = var_at(rest.as_bytes()) else {
            return Err((NetResult::Failed, "not a local endpoint".into()));
        };
        let name = &rest[1..vn];
        let v = env(name).filter(|v| v.starts_with('/'));
        let Some(v) = v else {
            return Err((NetResult::Unavailable, format!("${name} is not set (or not an absolute path) here")));
        };
        let mut k = v.len();
        while k > 1 && v.as_bytes()[k - 1] == b'/' {
            k -= 1; // ("/run/user/1000/" + "/x": one slash)
        }
        let path = format!("{}{}", &v[..k], &rest[vn..]);
        if path.len() > UNIX_PATH_MAX {
            return Err((NetResult::Failed, format!("{e}: the path is too long for a socket")));
        }
        return Ok(Place::Unix(path));
    }
    if cfg!(windows) {
        let name = &e[5..];
        Ok(Place::Pipe(format!("\\\\.\\pipe\\{name}")))
    } else {
        Err((NetResult::Unavailable, format!("{e}: a pipe: endpoint is a Windows named pipe")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_and_endpoints() {
        for ok in [
            "unix:/tmp/x",
            "unix:$XDG_RUNTIME_DIR/discord-ipc-{0-9}",
            "unix:$TMPDIR/a/b.c_d-e",
            "unix:$HOME/...",
            "pipe:discord-ipc-{0-9}",
            "unix:/a{1-2}b{3-4}c{5-6}d{7-8}",
            "pipe:x{0-65535}",
        ] {
            assert!(pattern_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "tcp:x",
            "unix:x",
            "unix:$FOO/x",
            "unix:$HOME",
            "unix:$HOMEx/y",
            "unix:/",
            "unix://x",
            "unix:/a/",
            "unix:/a/./b",
            "unix:/a/../b",
            "unix:/..",
            "unix:/a b",
            "unix:/a{1-}",
            "unix:/a{01-2}",
            "unix:/a{2-1}",
            "unix:/a{0-65536}",
            "unix:/a{1-2}{1-2}{1-2}{1-2}{1-2}",
            "pipe:",
            "pipe:a/b",
            "pipe:a\\b",
        ] {
            assert!(!pattern_ok(bad), "{bad}");
        }
        assert!(!pattern_ok(&format!("unix:/{}", "a".repeat(ENDPOINT_MAX))));
        assert!(endpoint_ok("unix:$XDG_RUNTIME_DIR/discord-ipc-0"));
        assert!(!endpoint_ok("unix:$XDG_RUNTIME_DIR/discord-ipc-{0-9}"));
    }

    #[test]
    fn matches() {
        let p = "unix:$XDG_RUNTIME_DIR/discord-ipc-{0-9}";
        assert!(endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-0"));
        assert!(endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-9"));
        assert!(!endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-10"));
        assert!(!endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-"));
        assert!(!endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-01"));
        assert!(!endpoint_matches(p, "unix:$TMPDIR/discord-ipc-0"));
        assert!(endpoint_matches("pipe:a{10-20}b", "pipe:a15b"));
        assert!(!endpoint_matches("pipe:a{10-20}b", "pipe:a9b"));
        assert!(endpoint_matches("pipe:a{1-12}{3-4}", "pipe:a123"));
        assert!(endpoint_matches("pipe:a{1-12}{3-4}", "pipe:a14"));
        assert!(!endpoint_matches("pipe:a{0-0}", "pipe:a00"));
        assert!(endpoint_matches("unix:/x", "unix:/x"));
        assert!(!endpoint_matches("unix:/x", "unix:/x/y"));
        assert!(!endpoint_matches("unix:/a/../b", "unix:/a/../b"));
        assert!(endpoint_in(&["pipe:q".into(), p.into()], "unix:$XDG_RUNTIME_DIR/discord-ipc-3"));
        assert!(!endpoint_in(&[], "pipe:q"));
    }

    #[test]
    fn where_an_endpoint_is() {
        let env = |k: &str| match k {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000/".to_string()),
            "HOME" => Some("relative".to_string()),
            _ => None,
        };
        if cfg!(windows) {
            assert_eq!(resolve("pipe:x", &env).unwrap(), Place::Pipe("\\\\.\\pipe\\x".into()));
            assert_eq!(resolve("unix:/x", &env).unwrap_err().0, NetResult::Unavailable);
            return;
        }
        assert_eq!(resolve("unix:$XDG_RUNTIME_DIR/a", &env).unwrap(), Place::Unix("/run/user/1000/a".into()));
        assert_eq!(resolve("unix:/abs", &env).unwrap(), Place::Unix("/abs".into()));
        assert_eq!(resolve("unix:$HOME/a", &env).unwrap_err().0, NetResult::Unavailable);
        assert_eq!(resolve("unix:$TMPDIR/a", &env).unwrap_err().0, NetResult::Unavailable);
        assert_eq!(resolve("pipe:x", &env).unwrap_err().0, NetResult::Unavailable);
        assert_eq!(resolve("unix:/a{1-2}", &env).unwrap_err().0, NetResult::Failed);
        assert_eq!(resolve(&format!("unix:/{}", "a".repeat(107)), &env).unwrap_err().0, NetResult::Failed);
        assert!(resolve(&format!("unix:/{}", "a".repeat(106)), &env).is_ok());
        assert_eq!(
            resolve(&format!("unix:$XDG_RUNTIME_DIR/{}", "a".repeat(100)), &env).unwrap_err().0,
            NetResult::Failed
        );
    }
}
