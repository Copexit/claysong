//! The rules, plain functions with no I/O (`host/net_engine.c`'s `bnet_*`): origins and their grants, the address rule,
//! redirects, requests' headers and methods, and the texts the engine sends.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::{HEADERS_MAX, RATE, REDIRECTS, SEND_SLACK, URL_MAX};

/// A URL's scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// `https:`, a fetch's.
    Https,
    /// `wss:`, a WebSocket's.
    Wss,
}

impl Scheme {
    fn prefix(self) -> &'static str {
        match self {
            Self::Https => "https://",
            Self::Wss => "wss://",
        }
    }
}

/// A URL's origin: the scheme and the host in lower case, and the port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// The scheme.
    pub scheme: Scheme,
    /// The host in lower case: a name of letters, digits, `-` and `.`, or a bracketed IPv6 literal (`[::1]`).
    pub host: String,
    /// The port (443 when the URL gives none).
    pub port: u16,
}

impl Origin {
    /// As a grant writes it: `https://host[:port]`, port 443 dropped.
    pub fn text(&self) -> String {
        if self.port == 443 {
            format!("{}{}", self.scheme.prefix(), self.host)
        } else {
            format!("{}{}:{}", self.scheme.prefix(), self.host, self.port)
        }
    }
    /// The host without an IPv6 literal's brackets.
    pub fn bare_host(&self) -> &str {
        self.host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(&self.host)
    }
}

/// A URL's origin and the rest of the URL after it (`bnet_origin_of`): `None` when the URL is not `wss:`/`https:` or not
/// well formed (no userinfo, no spaces, control characters, backslashes or bytes outside ASCII (an IDN host is written in
/// punycode), a host of letters, digits, `-` and `.`, or a bracketed IPv6 literal, a port 1 to 65535).
pub fn origin_of(url: &str) -> Option<(Origin, &str)> {
    let b = url.as_bytes();
    if b.is_empty() || b.len() > URL_MAX || b.iter().any(|&c| c <= 0x20 || c >= 0x7f || c == b'\\') {
        return None;
    }
    let low: String = url.chars().take(8).collect::<String>().to_ascii_lowercase();
    let (scheme, p) = if low.starts_with("wss://") {
        (Scheme::Wss, &url[6..])
    } else if low.starts_with("https://") {
        (Scheme::Https, &url[8..])
    } else {
        return None;
    };
    let end = p.find(['/', '?', '#']).unwrap_or(p.len());
    let auth = &p[..end];
    if auth.contains('@') {
        return None;
    }
    let (host, after) = if let Some(inner) = auth.strip_prefix('[') {
        let close = inner.find(']')?;
        // (the C counts from the '[': 3 to 46 bytes to the ']')
        if !(2..=45).contains(&close) {
            return None;
        }
        let lit = &inner[..close];
        if !lit.bytes().all(|c| c.is_ascii_hexdigit() || c == b':' || c == b'.') {
            return None;
        }
        (format!("[{}]", lit.to_ascii_lowercase()), &inner[close + 1..])
    } else {
        let hn = auth.find(':').unwrap_or(auth.len());
        let h = auth[..hn].to_ascii_lowercase();
        if h.is_empty()
            || h.len() > 253
            || !h.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
            || h.starts_with(['.', '-'])
            || h.ends_with(['.', '-'])
            || h.contains("..")
        {
            return None;
        }
        (h, &auth[hn..])
    };
    let port = if after.is_empty() {
        443
    } else {
        let digits = after.strip_prefix(':')?;
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        // (leading zeros are taken, as the C takes them)
        let mut v = 0u32;
        for c in digits.bytes() {
            v = v * 10 + u32::from(c - b'0');
            if v > 65535 {
                return None;
            }
        }
        if v == 0 {
            return None;
        }
        v as u16
    };
    Some((Origin { scheme, host, port }, &p[end..]))
}

/// An origin as a grant holds it (`https://host[:port]`, nothing after it), normalized: `None` when it is not one.
pub fn grant_origin(o: &str) -> Option<String> {
    match origin_of(o) {
        Some((origin, "")) => Some(origin.text()),
        _ => None,
    }
}

/// Whether a URL's origin is one of `origins` (or `any`) (`bnet_origin_granted`).
pub fn origin_granted(url: &str, any: bool, origins: &[String]) -> bool {
    let Some((want, _)) = origin_of(url) else { return false };
    if any {
        return true;
    }
    let want = want.text();
    origins.iter().any(|o| grant_origin(o).is_some_and(|have| have == want))
}

fn v4_local(a: [u8; 4]) -> bool {
    a[0] == 0 || a[0] == 10 || a[0] == 127                  // this network, private, loopback
        || (a[0] == 100 && (a[1] & 0xC0) == 64)             // 100.64/10, shared address space
        || (a[0] == 169 && a[1] == 254)                     // local-scope
        || (a[0] == 172 && (a[1] & 0xF0) == 16)             // 172.16/12
        || (a[0] == 192 && a[1] == 168)                     // 192.168/16
        || (a[0] == 192 && a[1] == 0 && a[2] == 0)          // 192.0.0/24, protocol assignments
        || (a[0] == 192 && a[1] == 88 && a[2] == 99)        // 192.88.99/24, the old 6to4 relays
        || (a[0] == 198 && (a[1] & 0xFE) == 18)             // 198.18/15, benchmarking (and some LANs)
        || a[0] >= 224 // multicast, reserved, broadcast
}

/// Whether an address is one only `net.lan` reaches (`bnet_address_local`): loopback, private (10/8, 172.16/12,
/// 192.168/16, 100.64/10, 198.18/15, fc00::/7, fec0::/10, 64:ff9b:1::/48), local-scope (169.254/16, fe80::/10),
/// unspecified, multicast, broadcast and reserved, 192.0.0/24 and 192.88.99/24, and IPv4 inside IPv6 (::ffff:a.b.c.d,
/// ::ffff:0:a.b.c.d, 64:ff9b::/96, ::a.b.c.d, 6to4's 2002::/16) by the IPv4 rule. (A home network on global IPv6
/// addresses is not one it can know.)
pub fn address_local(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(v) => v4_local(v.octets()),
        IpAddr::V6(v) => v6_local(v),
    }
}

fn v6_local(v: Ipv6Addr) -> bool {
    let a = v.octets();
    let v4 = |at: usize| [a[at], a[at + 1], a[at + 2], a[at + 3]];
    if a[..15].iter().all(|&b| b == 0) && (a[15] == 0 || a[15] == 1) {
        return true; // :: and ::1
    }
    if (a[0] & 0xFE) == 0xFC                               // fc00::/7, unique local
        || (a[0] == 0xFE && (a[1] & 0xC0) == 0x80)         // fe80::/10, local-scope
        || (a[0] == 0xFE && (a[1] & 0xC0) == 0xC0)         // fec0::/10, the old site-local
        || a[0] == 0xFF
    // multicast
    {
        return true;
    }
    if a[0] == 0x20 && a[1] == 0x02 {
        return v4_local(v4(2)); // 2002::/16, 6to4: its embedded IPv4
    }
    if a[..6] == [0, 0x64, 0xFF, 0x9B, 0, 1] {
        return true; // 64:ff9b:1::/48, a network's own NAT64
    }
    let mapped = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF];
    let translated = [0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0, 0];
    let nat64 = [0, 0x64, 0xFF, 0x9B, 0, 0, 0, 0, 0, 0, 0, 0];
    if a[..12] == mapped || a[..12] == translated || a[..12] == nat64 || a[..12] == [0; 12] {
        return v4_local(v4(12)); // ::ffff:a.b.c.d, ::ffff:0:a.b.c.d, 64:ff9b::a.b.c.d, ::a.b.c.d
    }
    false
}

/// A host that is an address already (`1.2.3.4`, `[::1]` or `::1`): it, else `None` (a name, to look up).
pub fn host_address(host: &str) -> Option<IpAddr> {
    let h = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    h.parse::<Ipv4Addr>().map(IpAddr::V4).or_else(|_| h.parse::<Ipv6Addr>().map(IpAddr::V6)).ok()
}

/// The URL a redirect's Location names (absolute, `//host/...`, `/path`, or relative to `base`), as `bnet_url_join`
/// joins it (no dot segments resolved): `None` when it is longer than [`URL_MAX`] or `base` has no authority.
pub fn url_join(base: &str, loc: &str) -> Option<String> {
    let fit = |s: String| (s.len() <= URL_MAX).then_some(s);
    let lb = loc.as_bytes();
    let k = lb.iter().take_while(|&&c| c.is_ascii_alphabetic() || c == b'+' || c == b'-' || c == b'.').count();
    if k > 0 && lb.get(k) == Some(&b':') {
        return fit(loc.to_string());
    }
    if loc.starts_with("//") {
        let colon = base.find(':')?;
        return fit(format!("{}:{}", &base[..colon], loc));
    }
    let auth = base.find("://")? + 3;
    let path = auth + base[auth..].find(['/', '?', '#']).unwrap_or(base.len() - auth);
    if loc.starts_with('/') {
        return fit(format!("{}{}", &base[..path], loc));
    }
    let pend = path + base[path..].find(['?', '#']).unwrap_or(base.len() - path);
    if loc.is_empty() || loc.starts_with('?') || loc.starts_with('#') {
        let cut = if loc.starts_with('#') { pend + base[pend..].find('#').unwrap_or(base.len() - pend) } else { pend };
        return fit(format!("{}{}", &base[..cut], loc));
    }
    let slash = base[path..pend].rfind('/').map(|i| path + i + 1);
    match slash {
        None => fit(format!("{}/{}", &base[..path], loc)),
        Some(s) => fit(format!("{}{}", &base[..s], loc)),
    }
}

/// What a fetch's response does next (`bnet_redirect_step`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Redirect {
    /// It is the answer: no redirect.
    None,
    /// Follow it, to this URL (the method and whether the body goes changed in place).
    Follow(String),
    /// It may not be followed: more than [`REDIRECTS`], a Location that does not join, not https, or an origin not granted.
    Refused,
}

#[allow(clippy::too_many_arguments)] // (bnet_redirect_step's, one to one)
/// A fetch's response at `hop` (0 the first) with this status and Location: whether and where it goes next. A 303, and a
/// 301 or 302 for anything but GET and HEAD, become a GET with no body; a 307 and a 308 keep both.
pub fn redirect_step(
    url: &str,
    status: u16,
    location: &str,
    hop: u32,
    any: bool,
    origins: &[String],
    method: &mut String,
    keep_body: &mut bool,
) -> Redirect {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) || location.is_empty() {
        return Redirect::None;
    }
    if hop + 1 > REDIRECTS {
        return Redirect::Refused;
    }
    let Some(next) = url_join(url, location) else { return Redirect::Refused };
    match origin_of(&next) {
        Some((o, _)) if o.scheme == Scheme::Https && origin_granted(&next, any, origins) => {}
        _ => return Redirect::Refused,
    }
    let head = method == "HEAD";
    if (status == 303 && !head) || (matches!(status, 301 | 302) && !head && method != "GET") {
        *method = "GET".into();
        *keep_body = false;
    } else if matches!(status, 301..=303) {
        *keep_body = false; // (a GET or HEAD has none anyway)
    }
    Redirect::Follow(next)
}

fn token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c)
}

/// The headers of a request (`name: value\n` lines) a mod may set (`bnet_headers_ok`): token names, values without
/// control characters, and none of the network's own (host, content-length, transfer-encoding, connection, upgrade, te,
/// trailer, expect, keep-alive, proxy-*, sec-websocket-*). `Err` says why.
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
        let Some(colon) = line.find(':').filter(|&c| c > 0) else {
            return Err("a header line is not \"name: value\"".into());
        };
        if colon >= 64 {
            return Err("a header's name is too long".into());
        }
        if !line.as_bytes()[..colon].iter().all(|&c| token_char(c)) {
            return Err("a header's name is not a token".into());
        }
        let name = line[..colon].to_ascii_lowercase();
        if line.as_bytes()[colon + 1..].iter().any(|&c| (c < 0x20 && c != b'\t') || c == 0x7f) {
            return Err(format!("the header {name} has a control character"));
        }
        if REFUSED.contains(&name.as_str()) || name.starts_with("sec-websocket-") || name.starts_with("proxy-") {
            return Err(format!("the header {name} is the network's own"));
        }
    }
    Ok(())
}

/// A fetch's method (GET, HEAD, POST, PUT, PATCH, DELETE; empty is GET), and that a GET or HEAD has no body.
pub fn method_ok(method: &str, has_body: bool) -> bool {
    match method {
        "" | "GET" | "HEAD" => !has_body,
        "POST" | "PUT" | "PATCH" | "DELETE" => true,
        _ => false,
    }
}

/// Text the engine sends, made what the game's reader takes (`bnet_clean`): each control character (but `\n` when
/// `keep_newlines`) and DEL a space, cut at a character's start to at most `max` bytes. Bytes that are not UTF-8 become
/// U+FFFD first (the game's reader is Rust: text is UTF-8), within the same `max`.
pub fn clean(src: &[u8], max: usize, keep_newlines: bool) -> String {
    let s = String::from_utf8_lossy(src);
    let mut out = String::with_capacity(s.len().min(max));
    for c in s.chars() {
        let c = if (c < ' ' && !(keep_newlines && c == '\n')) || c == '\u{7f}' { ' ' } else { c };
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// A response's header line kept as `name: value\n` (`bnet_header_keep`): the name a token of at most 127 bytes in lower
/// case, the value trimmed and cleaned; `None` when it is dropped (no token name) or longer than `cap`.
pub fn header_keep(line: &[u8], cap: usize) -> Option<String> {
    let mut n = line.len();
    while n > 0 && (line[n - 1] == b'\r' || line[n - 1] == b'\n') {
        n -= 1;
    }
    let line = &line[..n];
    let colon = line.iter().position(|&c| c == b':').filter(|&c| c > 0)?;
    if colon > 127 || !line[..colon].iter().all(|&c| token_char(c)) {
        return None;
    }
    let v = &line[colon + 1..];
    let start = v.iter().position(|&c| c != b' ' && c != b'\t').unwrap_or(v.len());
    let end = v.iter().rposition(|&c| c != b' ' && c != b'\t').map_or(start, |e| e + 1);
    let v = &v[start..end.max(start)];
    if colon + 2 + v.len() + 2 > cap {
        return None;
    }
    let name = String::from_utf8_lossy(&line[..colon]).to_ascii_lowercase();
    Some(format!("{name}: {}\n", clean(v, cap, false)))
}

/// A mod's rate: its second's start and the bytes in it, received and sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rate {
    /// The second's start, ms.
    pub window: u64,
    /// Bytes received in it.
    pub rx: u64,
    /// Bytes sent in it.
    pub tx: u64,
}

impl Rate {
    /// Started again (both directions at 0) once a second has passed since its start (`bnet_rate_roll`).
    pub fn roll(&mut self, now: u64) {
        if now.wrapping_sub(self.window) >= 1000 {
            *self = Self { window: now, rx: 0, tx: 0 };
        }
    }
    /// How long, ms, before more may be received within `limit` a second (0 now).
    pub fn rx_wait(&mut self, now: u64, limit: u64) -> u64 {
        self.roll(now);
        if self.rx >= limit { 1000 - (now - self.window).min(1000) + 1 } else { 0 }
    }
}

/// Whether the engine lets a WebSocket send `n` more bytes after `used` in its second (`bnet_send_allowed`).
pub fn send_allowed(used: u64, n: usize) -> bool {
    used + n as u64 <= RATE * SEND_SLACK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(url: &str) -> Option<String> {
        origin_of(url).map(|(o, _)| o.text())
    }

    #[test]
    fn origins_are_parsed_strictly() {
        assert_eq!(o("https://Example.COM/x?y#z").as_deref(), Some("https://example.com"));
        assert_eq!(o("HTTPS://a.b:443").as_deref(), Some("https://a.b"));
        assert_eq!(o("https://a.b:000443").as_deref(), Some("https://a.b"));
        assert_eq!(o("wss://a.b:8443/").as_deref(), Some("wss://a.b:8443"));
        assert_eq!(o("https://[::1]:8443/x").as_deref(), Some("https://[::1]:8443"));
        assert_eq!(o("https://[2001:DB8::1]").as_deref(), Some("https://[2001:db8::1]"));
        assert_eq!(o("https://203.0.113.5").as_deref(), Some("https://203.0.113.5"));
        assert_eq!(origin_of("https://a.b?q").unwrap().1, "?q");
        // (IDN: punycode is a host; the raw name is not ASCII)
        assert_eq!(o("https://xn--bcher-kva.example").as_deref(), Some("https://xn--bcher-kva.example"));
        for bad in [
            "",
            "http://a.b",
            "ftp://a.b",
            "https://bücher.example",
            "https://a b",
            "https://a\\b",
            "https://u@a.b",
            "https://u:p@a.b/",
            "https://a.b:0",
            "https://a.b:65536",
            "https://a.b:",
            "https://a.b:12a",
            "https://a.b:000443x",
            "https://.a.b",
            "https://a.b.",
            "https://-a.b",
            "https://a-.b-",
            "https://a..b",
            "https://",
            "https:///x",
            "https://a_b.c",
            "https://[::1",
            "https://[]",
            "https://[g::1]",
            "https://[::1]x",
            "https://a.b\u{7f}",
            "https://a.b/\n",
        ] {
            assert_eq!(o(bad), None, "{bad:?}");
        }
        assert_eq!(o(&format!("https://{}", "a".repeat(253))).map(|s| s.len()), Some(261));
        assert_eq!(o(&format!("https://{}", "a".repeat(254))), None);
        assert_eq!(o(&format!("https://a.b/{}", "x".repeat(URL_MAX))), None);
    }

    #[test]
    fn grants_are_exact_origins() {
        let g = vec!["https://api.example".to_string(), "wss://ws.example:8443".to_string(), "junk".to_string()];
        assert!(origin_granted("https://API.example/v1", false, &g));
        assert!(origin_granted("https://api.example:443/v1", false, &g));
        assert!(!origin_granted("https://api.example:444/v1", false, &g));
        assert!(!origin_granted("https://sub.api.example/", false, &g));
        assert!(!origin_granted("wss://api.example/", false, &g));
        assert!(origin_granted("wss://ws.example:8443/s", false, &g));
        assert!(origin_granted("https://anything.example/", true, &[]));
        assert!(!origin_granted("http://anything.example/", true, &[]));
        assert!(!origin_granted("https://a.example", false, &["https://a.example/path".into()]));
    }

    fn local(s: &str) -> bool {
        address_local(s.parse().unwrap())
    }

    #[test]
    fn every_range_of_the_address_rule() {
        for a in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "127.0.0.1",
            "127.255.0.1",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.0.1",
            "192.0.0.1",
            "192.0.0.255",
            "192.88.99.1",
            "198.18.0.1",
            "198.19.255.255",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fdff::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "feff::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:0:192.168.1.1",
            "64:ff9b::10.0.0.1",
            "64:ff9b:1::1",
            "64:ff9b:1:ffff::1",
            "::10.0.0.1",
            "::127.0.0.1",
            "::2",
            "2002:0a00:0001::1",
            "2002:c0a8:0101::",
            "2002:7f00:0001::",
        ] {
            assert!(local(a), "{a}");
        }
        for a in [
            "1.1.1.1",
            "8.8.8.8",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.1",
            "169.253.0.1",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.1",
            "192.0.2.1",
            "192.88.98.1",
            "192.88.100.1",
            "192.167.0.1",
            "192.169.0.1",
            "198.17.255.255",
            "198.20.0.0",
            "203.0.113.5",
            "223.255.255.255",
            "2001:db8::1",
            "2606:4700::1111",
            "fbff::1",
            "fe7f::1",
            "::ffff:8.8.8.8",
            "::ffff:0:8.8.8.8",
            "64:ff9b::8.8.8.8",
            "64:ff9b:2::1",
            "::8.8.8.8",
            "2002:0808:0808::1",
            "2003::1",
        ] {
            assert!(!local(a), "{a}");
        }
    }

    #[test]
    fn hosts_that_are_addresses() {
        assert_eq!(host_address("203.0.113.5"), Some("203.0.113.5".parse().unwrap()));
        assert_eq!(host_address("[::1]"), Some("::1".parse().unwrap()));
        assert_eq!(host_address("a.example"), None);
        assert_eq!(host_address("1.2.3"), None);
    }

    #[test]
    fn locations_join_as_the_c_joins_them() {
        let b = "https://a.example/p/q?x=1#f";
        assert_eq!(url_join(b, "https://b.example/z").unwrap(), "https://b.example/z");
        assert_eq!(url_join(b, "//c.example/z").unwrap(), "https://c.example/z");
        assert_eq!(url_join(b, "/root").unwrap(), "https://a.example/root");
        assert_eq!(url_join(b, "?y=2").unwrap(), "https://a.example/p/q?y=2");
        assert_eq!(url_join(b, "#g").unwrap(), "https://a.example/p/q?x=1#g");
        assert_eq!(url_join(b, "r").unwrap(), "https://a.example/p/r");
        assert_eq!(url_join("https://a.example", "r").unwrap(), "https://a.example/r");
        assert_eq!(url_join("https://a.example?q", "r").unwrap(), "https://a.example/r");
        assert_eq!(url_join("https://a.example/", "").unwrap(), "https://a.example/");
        assert_eq!(url_join("https://a.example/x/", "y").unwrap(), "https://a.example/x/y");
        assert_eq!(url_join(b, "http://x").unwrap(), "http://x");
        assert!(url_join(b, &format!("/{}", "x".repeat(URL_MAX))).is_none());
        assert!(url_join("nohost", "r").is_none());
    }

    #[test]
    fn redirects_are_checked_each_hop() {
        let g = vec!["https://a.example".to_string()];
        let step = |status, loc: &str, hop, method: &str| {
            let mut m = method.to_string();
            let mut body = true;
            let r = redirect_step("https://a.example/x", status, loc, hop, false, &g, &mut m, &mut body);
            (r, m, body)
        };
        assert_eq!(step(200, "/y", 0, "GET").0, Redirect::None);
        assert_eq!(step(302, "", 0, "GET").0, Redirect::None);
        assert_eq!(step(304, "/y", 0, "GET").0, Redirect::None);
        assert_eq!(step(302, "/y", 0, "GET").0, Redirect::Follow("https://a.example/y".into()));
        assert_eq!(step(302, "/y", 4, "GET").0, Redirect::Follow("https://a.example/y".into()));
        assert_eq!(step(302, "/y", 5, "GET").0, Redirect::Refused);
        assert_eq!(step(302, "https://b.example/", 0, "GET").0, Redirect::Refused);
        assert_eq!(step(302, "http://a.example/", 0, "GET").0, Redirect::Refused);
        assert_eq!(step(302, "wss://a.example/", 0, "GET").0, Redirect::Refused);
        assert_eq!(step(302, "https://u@a.example/", 0, "GET").0, Redirect::Refused);
        assert_eq!(step(303, "/y", 0, "POST"), (Redirect::Follow("https://a.example/y".into()), "GET".into(), false));
        assert_eq!(step(303, "/y", 0, "HEAD"), (Redirect::Follow("https://a.example/y".into()), "HEAD".into(), false));
        assert_eq!(step(301, "/y", 0, "PUT"), (Redirect::Follow("https://a.example/y".into()), "GET".into(), false));
        assert_eq!(step(302, "/y", 0, "GET").1, "GET");
        assert_eq!(step(307, "/y", 0, "POST"), (Redirect::Follow("https://a.example/y".into()), "POST".into(), true));
        assert_eq!(step(308, "/y", 0, "PATCH"), (Redirect::Follow("https://a.example/y".into()), "PATCH".into(), true));
        let mut m = "GET".to_string();
        let mut body = false;
        assert!(matches!(
            redirect_step("https://a.example/", 302, "https://z.example/", 0, true, &[], &mut m, &mut body),
            Redirect::Follow(_)
        ));
    }

    #[test]
    fn requests_headers_and_methods() {
        assert!(headers_ok("").is_ok());
        assert!(headers_ok("accept: x\nx-a: b\tc\n\n").is_ok());
        for bad in [
            "Host: x",
            "content-length: 1",
            "Transfer-Encoding: chunked",
            "connection: close",
            "upgrade: h2c",
            "te: trailers",
            "trailer: x",
            "expect: 100-continue",
            "keep-alive: 1",
            "proxy-authorization: x",
            "Proxy-Anything: x",
            "sec-websocket-key: x",
            "no colon",
            ": empty",
            "bad name: x",
            "x: a\rb",
            "x: a\u{1}",
            "x: \u{7f}",
        ] {
            assert!(headers_ok(bad).is_err(), "{bad:?}");
        }
        assert!(headers_ok(&format!("{}: x", "a".repeat(64))).is_err());
        assert!(headers_ok(&format!("{}: x", "a".repeat(63))).is_ok());
        assert!(headers_ok(&format!("x: {}", "a".repeat(HEADERS_MAX))).is_err());
        assert!(method_ok("", false) && method_ok("GET", false) && method_ok("HEAD", false));
        assert!(!method_ok("", true) && !method_ok("GET", true) && !method_ok("HEAD", true));
        assert!(
            method_ok("POST", true) && method_ok("PUT", false) && method_ok("PATCH", true) && method_ok("DELETE", true)
        );
        assert!(!method_ok("get", false) && !method_ok("OPTIONS", false) && !method_ok("CONNECT", false));
    }

    #[test]
    fn texts_sent_are_cleaned() {
        assert_eq!(clean(b"a\x01b\nc\x7f\td", 100, false), "a b c  d");
        assert_eq!(clean(b"a\nb", 100, true), "a\nb");
        assert_eq!(clean("aé".as_bytes(), 2, false), "a");
        assert_eq!(clean(b"\xff", 10, false), "\u{fffd}");
        assert_eq!(header_keep(b"Content-Type:  text/html \r\n", 100).unwrap(), "content-type: text/html\n");
        assert_eq!(header_keep(b"X-A:\x01b", 100).unwrap(), "x-a:  b\n");
        assert_eq!(header_keep(b"X-A:", 100).unwrap(), "x-a: \n");
        assert!(header_keep(b"bad name: x", 100).is_none());
        assert!(header_keep(b"nocolon", 100).is_none());
        assert!(header_keep(b"x: 0123456789", 10).is_none());
    }

    #[test]
    fn rates_roll_each_second() {
        let mut r = Rate { window: 1000, rx: RATE, tx: 5 };
        assert_eq!(r.rx_wait(1500, RATE), 501);
        assert_eq!(r.rx_wait(2000, RATE), 0);
        assert_eq!((r.rx, r.tx, r.window), (0, 0, 2000));
        assert!(send_allowed(0, 2 << 20));
        assert!(!send_allowed(1, 2 << 20));
    }
}
