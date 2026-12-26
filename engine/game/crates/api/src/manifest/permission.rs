//! What the mod API knows of each permission, by name: the schema's `[[permission]]`s (through the generated
//! [`Permission`](crate::bindings::Permission)), and the one taken by its pattern, `net:<origin>`.
//!
//! Every reader of permissions (the manifest, the grants, the prompt, the Mods tab) asks here, so the schema is the one
//! list: a mod never asks for a permission the player is never told of.

use crate::bindings::{Permission, Risk};

/// The permission that was removed with native mods: a manifest that names it is refused, saying so.
pub const NATIVE: &str = "native";
/// The template name of the per-origin network permissions.
pub const NET_ORIGIN: &str = "net:<origin>";
/// What a manifest or a grant naming [`NATIVE`] is told.
pub const NATIVE_GONE: &str = "native mods are no longer supported: a mod's own compiled code does not run in Claysong (a mod that needs native speed is a script with data rules or its own hook sites)";

/// The hooks' tiers, lowest first (docs/dev/reference/hooks.md#permissions): each holds the ones before it, so a mod
/// granted `hooks.unsafe` may do what `hooks.change` and `hooks.observe` allow.
pub const HOOK_TIERS: [Permission; 3] = [Permission::HooksObserve, Permission::HooksChange, Permission::HooksUnsafe];

/// The permissions whose grant holds `p`: itself, and for a hooks tier every tier above it.
#[must_use]
pub fn held_by(p: Permission) -> &'static [Permission] {
    match HOOK_TIERS.iter().position(|t| *t == p) {
        Some(i) => &HOOK_TIERS[i..],
        None => &[],
    }
}

/// A permission as a manifest or a grant names it: one of the schema's, or `net:` and an origin (the schema's
/// template `net:<origin>`), the origin normalized ([`origin_of`]: `net:wss://X.org:443` is `net:wss://x.org`).
/// Parsed once, where the name is read ([`ManifestPermission::parse`]); its [`Display`](std::fmt::Display) is the
/// name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ManifestPermission {
    /// A permission of the schema's, `net:*` among them (never the template `net:<origin>`).
    Plain(Permission),
    /// `net:` and this origin, normalized (`wss://x.org`, `https://a.org:8443`).
    Net(String),
}

impl ManifestPermission {
    /// The permission of that name: a schema permission's (not the template `net:<origin>`), or `net:` and an origin
    /// a URL may have (normalized). `None` for any other name, `native` among them.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        if is_origin_permission(name) {
            return origin_name(name).map(|n| Self::Net(n["net:".len()..].to_owned()));
        }
        Permission::by_name(name).filter(|p| *p != Permission::NetOrigin).map(Self::Plain)
    }

    /// The schema's permission: for `net:wss://x.org` the template `net:<origin>`.
    #[must_use]
    pub fn schema(&self) -> Permission {
        match self {
            Self::Plain(p) => *p,
            Self::Net(_) => Permission::NetOrigin,
        }
    }

    /// What the schema says of it.
    #[must_use]
    pub fn info(&self) -> Info {
        let p = self.schema();
        Info { permission: p, name: p.name(), told: p.told(), risk: p.risk(), system: p.system(), off_pc: p.off_pc() }
    }

    /// Whether it is `net:` and an origin (not `net:*`).
    #[must_use]
    pub fn is_origin(&self) -> bool {
        matches!(self, Self::Net(_))
    }
}

impl From<Permission> for ManifestPermission {
    fn from(p: Permission) -> Self {
        Self::Plain(p)
    }
}

impl PartialEq<Permission> for ManifestPermission {
    fn eq(&self, p: &Permission) -> bool {
        matches!(self, Self::Plain(q) if q == p)
    }
}

impl std::fmt::Display for ManifestPermission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Plain(p) => f.write_str(p.name()),
            Self::Net(origin) => write!(f, "net:{origin}"),
        }
    }
}

/// One permission as the prompt and the Mods tab tell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// The schema's permission (for `net:wss://x.org` the template `net:<origin>`).
    pub permission: Permission,
    /// Its name as the schema has it.
    pub name: &'static str,
    /// What the player is told it does.
    pub told: &'static str,
    /// How risky it is.
    pub risk: Risk,
    /// Only Claysong's own system mods may hold it.
    pub system: bool,
    /// It is a way off the PC (spec 12.5): never held together with raw game data.
    pub off_pc: bool,
}

impl Info {
    /// Whether it is of the unsafe tier.
    #[must_use]
    pub fn is_unsafe(&self) -> bool {
        self.risk == Risk::Unsafe
    }
}

/// What the schema says of a permission's name: `net:<origin>` for a well-formed origin's (`net:wss://x.org`), the
/// permission itself for the others; `None` for a name the schema does not have (`native` among them).
#[must_use]
pub fn info(name: &str) -> Option<Info> {
    let schema_name = if is_origin_permission(name) { NET_ORIGIN } else { name };
    if schema_name.contains('<') && name == schema_name {
        return None; // ("net:<origin>" itself is no permission a mod asks for)
    }
    let p = Permission::by_name(schema_name)?;
    Some(Info { permission: p, name: p.name(), told: p.told(), risk: p.risk(), system: p.system(), off_pc: p.off_pc() })
}

/// Whether a manifest may name `name`: a permission of the schema, or `net:` and an origin a mod may reach.
#[must_use]
pub fn known(name: &str) -> bool {
    if let Some(origin) = name.strip_prefix("net:")
        && origin != "*"
        && !origin.contains('<')
    {
        return net_origin_ok(origin) && info(name).is_some();
    }
    info(name).is_some()
}

/// Whether `name` is `net:` and an origin (not `net:*`, which is a permission of its own).
#[must_use]
pub fn is_origin_permission(name: &str) -> bool {
    name.strip_prefix("net:").is_some_and(|o| o != "*" && !o.contains('<'))
}

/// An origin as a manifest declares one: `https://` or `wss://`, a lower-case host name (letters, digits, `-` and `.`,
/// at most 253 bytes, no `.` or `-` at either end, no `..`), an optional `:port` (1 to 65535), and nothing after it.
#[must_use]
pub fn net_origin_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://").or_else(|| s.strip_prefix("wss://")) else { return false };
    let hn = rest.bytes().take_while(|&c| super::version::lower_or_digit(c) || c == b'-' || c == b'.').count();
    let host = &rest[..hn];
    if host.is_empty()
        || host.len() > 253
        || host.starts_with(['.', '-'])
        || host.ends_with(['.', '-'])
        || host.contains("..")
    {
        return false;
    }
    let after = &rest[hn..];
    if after.is_empty() {
        return true;
    }
    let Some(port) = after.strip_prefix(':') else { return false };
    matches!(super::version::number(port), Some((p, "")) if p > 0)
}

/// An origin of a URL as the network engine compares them (`bnet_origin_of`): `wss://host[:port]` or
/// `https://host[:port]`, the scheme and host lower-cased and the default port (443) dropped, and the rest of the URL
/// after it. `None` when the URL is not `wss:` or `https:`, or not well formed (userinfo, a space or a control
/// character, a host of anything but letters, digits, `-` and `.`, or a bracketed IPv6 literal).
#[must_use]
pub fn origin_of(url: &str) -> Option<(String, &str)> {
    let colon = url.find("://")?;
    let scheme = url[..colon].to_ascii_lowercase();
    if scheme != "https" && scheme != "wss" {
        return None;
    }
    let rest = &url[colon + 3..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') || authority.bytes().any(|c| c <= b' ' || c == 0x7f) {
        return None;
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let close = v6.find(']')?;
        let inner = &v6[..close];
        if inner.is_empty() || !inner.bytes().all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.') {
            return None;
        }
        (format!("[{}]", inner.to_ascii_lowercase()), &v6[close + 1..])
    } else {
        let hn = authority.find(':').unwrap_or(authority.len());
        let h = &authority[..hn];
        if h.is_empty() || !h.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.') {
            return None;
        }
        (h.to_ascii_lowercase(), &authority[hn..])
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => None,
        None => return None,
        Some(p) => {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n: u32 = p.parse().ok()?;
            if n == 0 || n > 65_535 {
                return None;
            }
            (n != 443).then_some(n)
        }
    };
    let origin = match port {
        Some(p) => format!("{scheme}://{host}:{p}"),
        None => format!("{scheme}://{host}"),
    };
    Some((origin, &rest[end..]))
}

/// A `net:<origin>` permission's name normalized (`net:wss://X.org:443` is `net:wss://x.org`), `None` when it is not
/// one (`net:*` included).
#[must_use]
pub fn origin_name(name: &str) -> Option<String> {
    let origin = name.strip_prefix("net:")?;
    if origin == "*" {
        return None;
    }
    match origin_of(origin) {
        Some((o, "")) => Some(format!("net:{o}")),
        _ => None,
    }
}

/// Bytes of an IPC pattern or endpoint, at most (`IPC_ENDPOINT_MAX` of `host/ipc_endpoint.h`).
pub const IPC_ENDPOINT_MAX: usize = 200;
/// Ranges in one IPC pattern, at most.
pub const IPC_RANGES_MAX: usize = 4;

/// The variables a `unix:` path may start with (then `/`).
const IPC_VARS: [&str; 3] = ["$XDG_RUNTIME_DIR", "$TMPDIR", "$HOME"];

fn ipc_name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-')
}

/// A whole number at the start of `p` written without a leading 0, at most 65535: its value and its length.
fn ipc_number_at(p: &[u8]) -> Option<(u32, usize)> {
    let k = p.iter().take(6).take_while(|c| c.is_ascii_digit()).count();
    if k == 0 || k > 5 || (k > 1 && p[0] == b'0') {
        return None;
    }
    let v = p[..k].iter().fold(0u32, |v, c| v * 10 + u32::from(c - b'0'));
    (v <= 65_535).then_some((v, k))
}

/// A range `{a-b}` at the start of `p`: its bounds and its length.
fn ipc_range_at(p: &[u8]) -> Option<(u32, u32, usize)> {
    if p.first() != Some(&b'{') {
        return None;
    }
    let (a, k1) = ipc_number_at(&p[1..])?;
    if p.get(1 + k1) != Some(&b'-') {
        return None;
    }
    let (b, k2) = ipc_number_at(&p[2 + k1..])?;
    (p.get(2 + k1 + k2) == Some(&b'}') && a <= b).then_some((a, b, 3 + k1 + k2))
}

/// A pattern (`ranges`) or an endpoint checked as `host/ipc_endpoint.h`'s `ipc_pattern_check`: why not.
fn ipc_check(p: &str, ranges: bool) -> Result<(), String> {
    let b = p.as_bytes();
    if b.is_empty() || b.len() > IPC_ENDPOINT_MAX {
        return Err(format!("an endpoint is 1 to {IPC_ENDPOINT_MAX} bytes"));
    }
    let (unix, mut s) = if let Some(r) = p.strip_prefix("unix:") {
        (true, r.as_bytes())
    } else if let Some(r) = p.strip_prefix("pipe:") {
        (false, r.as_bytes())
    } else {
        return Err(format!("\"{}\" is neither unix:<path> nor pipe:<name>", p.chars().take(40).collect::<String>()));
    };
    if unix {
        if let Some(r) = s.strip_prefix(b"/") {
            s = r;
        } else if let Some(v) = IPC_VARS.iter().find(|v| s.starts_with(v.as_bytes()) && s.get(v.len()) == Some(&b'/')) {
            s = &s[v.len() + 1..];
        } else {
            return Err("a unix: path is absolute, or starts with $XDG_RUNTIME_DIR/, $TMPDIR/ or $HOME/".into());
        }
    }
    let mut nranges = 0;
    loop {
        let (mut dots, mut others, mut i) = (0usize, false, 0usize);
        while i < s.len() && s[i] != b'/' {
            if s[i] == b'{' {
                if !ranges {
                    return Err("an endpoint has a number where its pattern has a range: no \"{\"".into());
                }
                let Some((_, _, n)) = ipc_range_at(&s[i..]) else {
                    return Err("a range is {a-b}: whole numbers 0 to 65535 with no leading 0, a no more than b".into());
                };
                nranges += 1;
                if nranges > IPC_RANGES_MAX {
                    return Err(format!("at most {IPC_RANGES_MAX} ranges a pattern"));
                }
                i += n;
                others = true;
                continue;
            }
            if !ipc_name_char(s[i]) {
                return Err(format!("'{}' is not a letter, a digit, '.', '_' or '-'", char::from(s[i])));
            }
            if s[i] == b'.' {
                dots += 1;
            } else {
                others = true;
            }
            i += 1;
        }
        let n = i;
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
        if i == s.len() {
            return Ok(());
        }
        if !unix {
            return Err("a pipe's name has no \"/\"".into());
        }
        s = &s[i + 1..];
    }
}

/// An entry of a system mod's `"ipc"`: a local endpoint pattern as `host/ipc_endpoint.h` has it (the manifest reader,
/// the game's side and the network engine agree): `"unix:"` and a path (absolute, or under `$XDG_RUNTIME_DIR/`,
/// `$TMPDIR/` or `$HOME/`), or `"pipe:"` and a Windows named pipe's name; its parts letters, digits, `.`, `_` and `-`,
/// none `.` or `..`; at most [`IPC_RANGES_MAX`] ranges `{a-b}` (0 to 65535, no leading 0, `a <= b`); at most
/// [`IPC_ENDPOINT_MAX`] bytes.
#[must_use]
pub fn ipc_pattern_ok(s: &str) -> bool {
    ipc_check(s, true).is_ok()
}

/// An endpoint a mod connects to: written as a pattern is, with a number in place of each range. Why not.
pub fn ipc_endpoint_check(e: &str) -> Result<(), String> {
    ipc_check(e, false)
}

/// The match of pattern text `p` against endpoint text `e`, a range trying each number at `e`.
fn ipc_match_at(p: &[u8], e: &[u8]) -> bool {
    if let Some((a, b, rn)) = ipc_range_at(p) {
        let mut v = 0u32;
        for k in 1..=5 {
            let Some(&c) = e.get(k - 1).filter(|c| c.is_ascii_digit()) else { break };
            v = v * 10 + u32::from(c - b'0');
            if k > 1 && e[0] == b'0' {
                break; // (no leading 0)
            }
            if v >= a && v <= b && ipc_match_at(&p[rn..], &e[k..]) {
                return true;
            }
            if v > b {
                break;
            }
        }
        return false;
    }
    match (p.first(), e.first()) {
        (None, None) => true,
        (Some(x), Some(y)) if x == y => ipc_match_at(&p[1..], &e[1..]),
        _ => false,
    }
}

/// Whether endpoint `e` is one of pattern `p`'s (both checked).
#[must_use]
pub fn ipc_endpoint_matches(p: &str, e: &str) -> bool {
    ipc_pattern_ok(p) && ipc_endpoint_check(e).is_ok() && ipc_match_at(p.as_bytes(), e.as_bytes())
}

/// The bytes of a request's headers, at most (`BNET_HEADERS_MAX`).
pub const HEADERS_MAX: usize = 16 << 10;

fn token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)
}

/// A request's headers (`"name: value\n"` lines) a mod may set, as the engine's `bnet_headers_ok` has it: token names,
/// values without control characters, and none of the network's own (`host`, `content-length`, `transfer-encoding`,
/// `connection`, `upgrade`, `te`, `trailer`, `expect`, `keep-alive`, `proxy-*`, `sec-websocket-*`). Why not.
pub fn headers_ok(h: &str) -> Result<(), String> {
    const REFUSED: [&str; 11] = [
        "host",
        "content-length",
        "transfer-encoding",
        "connection",
        "upgrade",
        "te",
        "trailer",
        "expect",
        "keep-alive",
        "proxy-authorization",
        "proxy-connection",
    ];
    if h.len() > HEADERS_MAX {
        return Err(format!("the headers are longer than {HEADERS_MAX} bytes"));
    }
    for line in h.split('\n').filter(|l| !l.is_empty()) {
        let Some((name, value)) = line.split_once(':').filter(|(n, _)| !n.is_empty()) else {
            return Err("a header line is not \"name: value\"".into());
        };
        if name.len() >= 64 {
            return Err("a header's name is too long".into());
        }
        if !name.bytes().all(token_char) {
            return Err("a header's name is not a token".into());
        }
        let name = name.to_ascii_lowercase();
        if value.bytes().any(|c| (c < 0x20 && c != b'\t') || c == 0x7f) {
            return Err(format!("the header {name} has a control character"));
        }
        if REFUSED.contains(&name.as_str()) || name.starts_with("sec-websocket-") || name.starts_with("proxy-") {
            return Err(format!("the header {name} is the network's own"));
        }
    }
    Ok(())
}

/// A fetch's method (`GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`; empty is `GET`), and that `GET` and `HEAD`
/// carry no body (`bnet_method_ok`).
#[must_use]
pub fn method_ok(method: &str, has_body: bool) -> bool {
    match method {
        "" | "GET" | "HEAD" => !has_body,
        "POST" | "PUT" | "PATCH" | "DELETE" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_as_declared() {
        assert!(net_origin_ok("wss://tracker.example.org"));
        assert!(net_origin_ok("https://a.org:8443"));
        for bad in [
            "ftp://a.org",
            "ws://a.org",
            "https://a.org/x",
            "https://A.org",
            "https://a..org",
            "https://a.org:0",
            "https://",
        ] {
            assert!(!net_origin_ok(bad), "{bad}");
        }
    }

    #[test]
    fn origins_normalized() {
        assert_eq!(origin_name("net:wss://X.org:443").as_deref(), Some("net:wss://x.org"));
        assert_eq!(origin_name("net:https://a.org:8443").as_deref(), Some("net:https://a.org:8443"));
        assert_eq!(origin_name("net:*"), None);
        assert_eq!(origin_name("net:http://a.org"), None);
        assert_eq!(
            origin_of("https://a.org/path?q").map(|(o, r)| (o, r.to_owned())),
            Some(("https://a.org".into(), "/path?q".into()))
        );
        assert_eq!(origin_of("https://u@a.org"), None);
    }

    #[test]
    fn ipc_patterns() {
        assert!(ipc_pattern_ok("unix:$XDG_RUNTIME_DIR/discord-ipc-{0-9}"));
        assert!(ipc_pattern_ok("unix:/tmp/app/com.discordapp.Discord/discord-ipc-{0-9}"));
        assert!(ipc_pattern_ok("pipe:discord-ipc-{0-9}"));
        assert!(ipc_pattern_ok("unix:$HOME/a{0-9}{10-12}"));
        for bad in [
            "tcp:1.2.3.4",
            "unix:relative",
            "unix:/a/../b",
            "pipe:",
            "pipe:a/b",
            "unix:/a{9-0}",
            "unix:/a{0-1}{0-1}{0-1}{0-1}{0-1}",
            "unix:/a{01-2}",
            "unix:/a b",
        ] {
            assert!(!ipc_pattern_ok(bad), "{bad}");
        }
    }

    #[test]
    fn ipc_endpoints_match_their_patterns() {
        let p = "unix:$XDG_RUNTIME_DIR/discord-ipc-{0-9}";
        assert!(ipc_endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-3"));
        assert!(!ipc_endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-10"));
        assert!(!ipc_endpoint_matches(p, "unix:$XDG_RUNTIME_DIR/discord-ipc-{3-3}"));
        assert!(ipc_endpoint_matches("pipe:x-{10-20}", "pipe:x-15"));
        assert!(!ipc_endpoint_matches("pipe:x-{10-20}", "pipe:x-015"));
        assert!(ipc_endpoint_check("unix:/tmp/a").is_ok());
        assert!(ipc_endpoint_check("unix:/tmp/..").is_err());
    }

    #[test]
    fn headers_and_methods_as_the_engine_checks_them() {
        assert_eq!(headers_ok("accept: x\nx-a: b\n"), Ok(()));
        assert!(headers_ok("Host: x\n").is_err());
        assert!(headers_ok("sec-websocket-key: x\n").is_err());
        assert!(headers_ok("a b: x\n").is_err());
        assert!(headers_ok("a: x\u{1}\n").is_err());
        assert!(headers_ok(": x\n").is_err());
        assert!(method_ok("POST", true) && method_ok("GET", false) && method_ok("", false));
        assert!(!method_ok("GET", true) && !method_ok("HEAD", true) && !method_ok("get", false));
    }
}
