//! A fetch's thread: HTTP/1.1 over TLS, one connection a hop, redirects followed by hand (each hop's URL checked against
//! the grant as it is then, looked up and held to the address rule), the body read paced within the mod's rate and its
//! limit, and the whole within its timeout. OPENED (the status, the URL after redirects, the headers), one DATA with the
//! body, then CLOSED.

use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use crate::engine::{Ctx, opened};
use crate::net::{self, Hop, Tls};
use crate::policy::{self, Redirect};
use crate::wire::{EngineMsg, Kind, NetResult};
use crate::{HEADERS_MAX, MESSAGE_MAX, REDIRECTS, TIMEOUT_DEFAULT_MS};

/// One response's head at most, raw.
const HEAD_MAX: usize = 16 << 10;
/// Informational (1xx) responses before the answer at most.
const INFORMATIONAL_MAX: usize = 4;
/// The heads of a hop's responses (the 1xx ones and the answer) at most, together.
const HEADS_MAX: usize = HEAD_MAX * (INFORMATIONAL_MAX + 1);
/// How long a hop's heads may take at most, from the request sent (within the fetch's own timeout).
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
/// Headers httparse reads of one response at most.
const HEADERS_COUNT: usize = 256;

type Fail = (NetResult, String);

pub(crate) fn run(ctx: &Ctx) {
    let o = &ctx.open;
    let mut url = o.url.clone();
    let mut method = if o.method.is_empty() { "GET".to_string() } else { o.method.clone() };
    let mut send_body = !o.body.is_empty();
    let timeout = if o.timeout_ms == 0 { TIMEOUT_DEFAULT_MS } else { o.timeout_ms };
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout));
    let mut answer: Result<(u16, String, Vec<u8>), Fail> = Err((NetResult::Failed, String::new()));
    // (once a redirect leaves the first origin, the mod's credentials stay behind, as a browser's do)
    let first = policy::origin_of(&url).map(|(o, _)| o);
    let mut creds = true;
    for hop in 0u32.. {
        // (every hop: the grant as it is now, the lookup, the address rule)
        let (granted, lan) = ctx.grant_for(&url);
        let h = match net::hop_check(&url, Kind::Fetch, granted, lan, &*ctx.inner.cfg.resolver) {
            Ok(h) => h,
            Err((r, why)) => {
                answer = Err((if hop > 0 && r == NetResult::Refused { NetResult::Redirect } else { r }, why));
                break;
            }
        };
        if Instant::now() >= deadline {
            answer = Err((NetResult::Timeout, "it took longer than its timeout".into()));
            break;
        }
        let mut resp = match request(ctx, &h, &url, &method, send_body, creds, deadline) {
            Ok(r) => r,
            Err(f) => {
                answer = Err(f);
                break;
            }
        };
        let (any, origins) = ctx.grant_origins();
        match policy::redirect_step(&url, resp.status, &resp.location, hop, any, &origins, &mut method, &mut send_body)
        {
            Redirect::Follow(next) => {
                creds &= policy::origin_of(&next).map(|(o, _)| o) == first;
                url = next;
            }
            Redirect::Refused => {
                answer = Err((
                    NetResult::Redirect,
                    format!(
                        "a redirect the mod may not follow (more than {REDIRECTS}, to an origin it was not granted, or not https)"
                    ),
                ));
                break;
            }
            Redirect::None => {
                let head = method == "HEAD";
                answer = resp.body(ctx, head).map(|b| (resp.status, std::mem::take(&mut resp.headers), b));
                break;
            }
        }
    }
    ctx.hold(None);
    match answer {
        Ok((status, headers, body)) => {
            ctx.send(opened(NetResult::Ok, status, &url, "", &headers));
            ctx.send(EngineMsg::Data { binary: true, data: body });
            ctx.finish(NetResult::Ok, 0, "");
        }
        Err((r, why)) => {
            ctx.send(opened(r, 0, &url, "", ""));
            ctx.finish(r, 0, &why);
        }
    }
}

/// A response whose head was read; its body is still on the stream.
struct Response {
    status: u16,
    headers: String,
    location: String,
    framing: Framing,
    rd: Rd,
}

enum Framing {
    None,
    Length(u64),
    Chunked,
    UntilClose,
}

/// The stream and what was read of it past the part used.
struct Rd {
    s: Tls,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl Rd {
    fn left(&self) -> &[u8] {
        &self.buf[self.pos..]
    }
    /// More bytes read (paced within the mod's rate): `false` at the stream's end.
    fn fill(&mut self, ctx: &Ctx, paced: bool) -> Result<bool, Fail> {
        if self.eof {
            return Ok(false);
        }
        if paced && !ctx.pace_rx(false) {
            return Err(net::io_result(ctx, &io::Error::other(crate::sock::Closing)));
        }
        if self.pos > 0 {
            self.buf.drain(..self.pos); // (what was used: gone, so the buffer holds only what is left)
            self.pos = 0;
        }
        let mut chunk = [0u8; 16384];
        match self.s.read(&mut chunk) {
            Ok(0) => {
                self.eof = true;
                Ok(false)
            }
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                Ok(true)
            }
            // (a server that ends without TLS's close_notify: the end, which framing then judges)
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                self.eof = true;
                Ok(false)
            }
            Err(e) => Err(net::io_result(ctx, &e)),
        }
    }
    fn line(&mut self, ctx: &Ctx) -> Result<Vec<u8>, Fail> {
        loop {
            if let Some(i) = self.left().windows(2).position(|w| w == b"\r\n") {
                let l = self.left()[..i].to_vec();
                self.pos += i + 2;
                return Ok(l);
            }
            if self.left().len() > 4096 {
                return Err((NetResult::Failed, "a chunk's line is too long".into()));
            }
            if !self.fill(ctx, true)? {
                return Err(ended());
            }
        }
    }
}

fn ended() -> Fail {
    (NetResult::Failed, "the connection ended before the body did".into())
}

fn limit() -> Fail {
    (NetResult::Limit, format!("the body is larger than {MESSAGE_MAX} bytes"))
}

/// The mod's headers a request to another origin than the fetch's first leaves out (proxy-authorization is refused
/// anyway, as the network's own: here too should that change).
const CREDENTIALS: [&str; 3] = ["authorization", "cookie", "proxy-authorization"];

/// Whether a `name: value` header line is one of [`CREDENTIALS`].
fn credential(line: &str) -> bool {
    line.split(':').next().is_some_and(|n| CREDENTIALS.iter().any(|c| n.trim().eq_ignore_ascii_case(c)))
}

/// One hop: the connection, the request (the mod's credentials only when `creds`), the response's head.
fn request(
    ctx: &Ctx,
    h: &Hop,
    url: &str,
    method: &str,
    send_body: bool,
    creds: bool,
    deadline: Instant,
) -> Result<Response, Fail> {
    let mut s = net::connect(ctx, h, deadline).map_err(|e| net::io_result(ctx, &e))?;
    let (origin, rest) = policy::origin_of(url).ok_or((NetResult::Refused, "not a wss: or https: URL".to_string()))?;
    let rest = &rest[..rest.find('#').unwrap_or(rest.len())];
    let path = if rest.starts_with('/') { rest.to_string() } else { format!("/{rest}") };
    let host = if origin.port == 443 { origin.host.clone() } else { format!("{}:{}", origin.host, origin.port) };
    let mods = &ctx.open.headers;
    let has =
        |name: &str| mods.split('\n').any(|l| l.split(':').next().is_some_and(|n| n.trim().eq_ignore_ascii_case(name)));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    for line in mods.split('\n').filter(|l| !l.is_empty() && (creds || !credential(l))) {
        req.push_str(line);
        req.push_str("\r\n");
    }
    if !has("user-agent") {
        req.push_str("User-Agent: Claysong\r\n");
    }
    if !has("accept") {
        req.push_str("Accept: */*\r\n");
    }
    let body: &[u8] = if send_body { &ctx.open.body } else { &[] };
    if send_body || matches!(method, "POST" | "PUT" | "PATCH") {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("Connection: close\r\n\r\n");
    let sent = s.write_all(req.as_bytes()).and_then(|()| s.write_all(body)).and_then(|()| s.flush());
    sent.map_err(|e| net::io_result(ctx, &e))?;
    let mut rd = Rd { s, buf: Vec::new(), pos: 0, eof: false };
    // (the heads within a timeout of their own and HEADS_MAX together, paced and counted in the mod's rate)
    rd.s.sock.deadline = Some(deadline.min(Instant::now() + HEAD_TIMEOUT));
    let mut heads = 0usize;
    for informational in 0.. {
        if informational > INFORMATIONAL_MAX {
            return Err((NetResult::Failed, format!("more than {INFORMATIONAL_MAX} informational (1xx) responses")));
        }
        let end = loop {
            if let Some(i) = rd.left().windows(4).position(|w| w == b"\r\n\r\n") {
                break rd.pos + i + 4;
            }
            if rd.left().len() > HEAD_MAX || heads + rd.left().len() > HEADS_MAX {
                return Err((NetResult::Failed, "the response's headers are too long".into()));
            }
            let had = rd.left().len();
            if !rd.fill(ctx, true)? {
                return Err((NetResult::Failed, "the server closed the connection before it answered".into()));
            }
            ctx.rate_add(false, rd.left().len() - had);
        };
        let size = end - rd.pos;
        if size > HEAD_MAX || heads + size > HEADS_MAX {
            return Err((NetResult::Failed, "the response's headers are too long".into()));
        }
        heads += size;
        let mut hs = [httparse::EMPTY_HEADER; HEADERS_COUNT];
        let mut r = httparse::Response::new(&mut hs);
        match r.parse(&rd.buf[rd.pos..end]) {
            Ok(httparse::Status::Complete(_)) => {}
            Ok(httparse::Status::Partial) | Err(_) => {
                return Err((NetResult::Failed, "the server's answer is not HTTP/1.1".into()));
            }
        }
        let status = r.code.unwrap_or(0);
        if (100..200).contains(&status) && status != 101 {
            rd.pos = end; // (each response's own: 100 Continue, 103 Early Hints, then the answer)
            continue;
        }
        let mut headers = String::new();
        let mut location = String::new();
        let mut chunked = false;
        let mut length: Option<u64> = None;
        let mut codings: Vec<String> = Vec::new();
        for hd in r.headers.iter() {
            if hd.name.eq_ignore_ascii_case("transfer-encoding") {
                let v = String::from_utf8_lossy(hd.value).to_ascii_lowercase();
                codings.extend(v.split(',').map(|c| c.trim().to_string()).filter(|c| !c.is_empty()));
            }
            let mut line = hd.name.as_bytes().to_vec();
            line.push(b':');
            line.extend_from_slice(hd.value);
            let Some(k) = policy::header_keep(&line, HEADERS_MAX + 4) else { continue };
            let v = &k[k.find(": ").map_or(k.len(), |i| i + 2)..k.len() - 1];
            if k.starts_with("location: ") && v.len() <= crate::URL_MAX {
                location = v.to_string();
            }
            if k.starts_with("content-length: ") {
                let n: u64 = v
                    .trim()
                    .parse()
                    .map_err(|_| (NetResult::Failed, "a Content-Length that is not a number".to_string()))?;
                if length.is_some_and(|l| l != n) {
                    return Err((NetResult::Failed, "two Content-Lengths".into()));
                }
                length = Some(n);
            }
            if headers.len() + k.len() <= HEADERS_MAX {
                headers.push_str(&k); // (past the limit: left out)
            }
        }
        // (the transfer codings: chunked last, as the RFC has it, and none the fetch does not decode)
        if let Some(last) = codings.last() {
            if last != "chunked" {
                return Err((NetResult::Failed, format!("a Transfer-Encoding that does not end in chunked ({last})")));
            }
            if let Some(c) = codings[..codings.len() - 1].iter().find(|c| *c != "chunked") {
                return Err((NetResult::Failed, format!("the transfer coding {c}, which a fetch does not decode")));
            }
            if codings.len() > 1 {
                return Err((NetResult::Failed, "chunked twice in the Transfer-Encoding".into()));
            }
            chunked = true;
        }
        rd.pos = end;
        rd.s.sock.deadline = Some(deadline);
        let framing = if status == 204 || status == 304 || status == 101 {
            Framing::None
        } else if chunked {
            Framing::Chunked
        } else if let Some(n) = length {
            Framing::Length(n)
        } else {
            Framing::UntilClose
        };
        return Ok(Response { status, headers, location, framing, rd });
    }
    unreachable!()
}

impl Response {
    /// The body, within [`MESSAGE_MAX`] (a HEAD's: none).
    fn body(&mut self, ctx: &Ctx, head: bool) -> Result<Vec<u8>, Fail> {
        let mut body = Vec::new();
        if head {
            return Ok(body);
        }
        let rd = &mut self.rd;
        match self.framing {
            Framing::None => {}
            Framing::Length(n) => {
                if n > MESSAGE_MAX as u64 {
                    return Err(limit());
                }
                let n = n as usize;
                while body.len() < n {
                    if rd.left().is_empty() && !rd.fill(ctx, true)? {
                        return Err(ended());
                    }
                    let k = rd.left().len().min(n - body.len());
                    take(ctx, rd, &mut body, k)?;
                }
            }
            Framing::UntilClose => loop {
                if !rd.left().is_empty() {
                    let k = rd.left().len();
                    take(ctx, rd, &mut body, k)?;
                }
                if !rd.fill(ctx, true)? {
                    break;
                }
            },
            Framing::Chunked => loop {
                let line = rd.line(ctx)?;
                let size = std::str::from_utf8(&line)
                    .ok()
                    .and_then(|l| u64::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).ok())
                    .ok_or((NetResult::Failed, "a chunk's size is not a number".to_string()))?;
                if size == 0 {
                    while !rd.line(ctx)?.is_empty() {} // (the trailer, dropped)
                    break;
                }
                if size > (MESSAGE_MAX - body.len()) as u64 {
                    return Err(limit());
                }
                let mut want = size as usize;
                while want > 0 {
                    if rd.left().is_empty() && !rd.fill(ctx, true)? {
                        return Err(ended());
                    }
                    let k = rd.left().len().min(want);
                    take(ctx, rd, &mut body, k)?;
                    want -= k;
                }
                if !rd.line(ctx)?.is_empty() {
                    return Err((NetResult::Failed, "a chunk is longer than its size".into()));
                }
            },
        }
        Ok(body)
    }
}

/// `k` bytes of what was read added to the body, counted in the mod's rate, within the limit.
fn take(ctx: &Ctx, rd: &mut Rd, body: &mut Vec<u8>, k: usize) -> Result<(), Fail> {
    if k > MESSAGE_MAX - body.len() {
        return Err(limit());
    }
    body.extend_from_slice(&rd.left()[..k]);
    rd.pos += k;
    ctx.rate_add(false, k);
    Ok(())
}
