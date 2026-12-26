//! A WebSocket's thread: the hop's checks, a TLS connection to the checked address, the handshake within the open's
//! timeout, then the game's messages sent whole (a close frame only between them) and the server's received paced within
//! the mod's rate, each within [`MESSAGE_MAX`] and text checked as UTF-8.

use std::time::{Duration, Instant};

use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::protocol::frame::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Error, HandshakeError, Message};

use crate::engine::{Ctx, opened};
use crate::net;
use crate::wire::{CLOSE_REASON_MAX, EngineMsg, Kind, NetResult};
use crate::{MESSAGE_MAX, TIMEOUT_DEFAULT_MS};

/// How long a close the engine started waits for the server's.
const CLOSE_WAIT: Duration = Duration::from_millis(2000);

fn cut(s: &str, max: usize) -> &str {
    let mut k = s.len().min(max);
    while !s.is_char_boundary(k) {
        k -= 1;
    }
    &s[..k]
}

pub(crate) fn run(ctx: &Ctx) {
    let url = ctx.open.url.clone();
    let fail = |r: NetResult, why: &str| {
        ctx.hold(None);
        ctx.send(opened(r, 0, &url, "", ""));
        ctx.finish(r, 0, why);
    };
    let (granted, lan) = ctx.grant_for(&url);
    let hop = match net::hop_check(&url, Kind::WebSocket, granted, lan, &*ctx.inner.cfg.resolver) {
        Ok(h) => h,
        Err((r, why)) => return fail(r, &why),
    };
    let timeout = if ctx.open.timeout_ms == 0 { TIMEOUT_DEFAULT_MS } else { ctx.open.timeout_ms };
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout));
    let s = match net::connect(ctx, &hop, deadline) {
        Ok(s) => s,
        Err(e) => {
            let (r, why) = net::io_result(ctx, &e);
            return fail(r, &why);
        }
    };
    let no_fragment = &url[..url.find('#').unwrap_or(url.len())];
    let mut req = match no_fragment.into_client_request() {
        Ok(r) => r,
        Err(e) => return fail(NetResult::Refused, &format!("the URL could not be asked for: {e}")),
    };
    if !ctx.open.protocols.is_empty() {
        match tungstenite::http::HeaderValue::from_str(&ctx.open.protocols) {
            Ok(v) => {
                req.headers_mut().insert("Sec-WebSocket-Protocol", v);
            }
            Err(_) => return fail(NetResult::Refused, "the protocols are not a header's value"),
        }
    }
    let cfg = WebSocketConfig::default().max_message_size(Some(MESSAGE_MAX)).max_frame_size(Some(MESSAGE_MAX));
    let (mut ws, resp) = match tungstenite::client::client_with_config(req, s, Some(cfg)) {
        Ok(x) => x,
        Err(HandshakeError::Failure(Error::Io(e))) => {
            let (r, why) = net::io_result(ctx, &e);
            return fail(r, &why);
        }
        Err(HandshakeError::Failure(Error::Http(resp))) => {
            return fail(NetResult::Failed, &format!("the server answered {}, not 101", resp.status().as_u16()));
        }
        Err(HandshakeError::Failure(e)) => {
            let r = if ctx.closing() {
                net::io_result(ctx, &std::io::Error::other(e.to_string()))
            } else {
                (NetResult::Failed, e.to_string())
            };
            return fail(r.0, &r.1);
        }
        Err(HandshakeError::Interrupted(_)) => return fail(NetResult::Failed, "the handshake was interrupted"),
    };
    // (the handshake done: from now on a stop is its close frame's, sent between messages; an idle socket is no timeout)
    ctx.hold(None);
    {
        let sock = &mut ws.get_mut().sock;
        sock.stop_io = false;
        sock.deadline = None;
        sock.yield_idle = true;
    }
    let protocol = resp.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    ctx.send(opened(NetResult::Ok, resp.status().as_u16(), &url, &protocol, ""));

    let (mut result, mut code, mut why) = (NetResult::Failed, 1006u16, "the connection was lost".to_string());
    let mut close_sent = false;
    let mut close_by = Instant::now();
    let mut poisoned = false; // (a frame past the limit: what follows it on the stream is not read)
    let stop_end = |ctx: &Ctx| {
        let (r, c, reason) = ctx.stop_info();
        if r == NetResult::Ok { (NetResult::Ok, c, String::new()) } else { (r, c, reason) }
    };
    'run: loop {
        if ctx.closing() && !close_sent {
            let (_, cc, reason) = ctx.stop_info();
            let frame =
                CloseFrame { code: CloseCode::from(cc), reason: cut(&reason, CLOSE_REASON_MAX).to_string().into() };
            match ws.close(Some(frame)) {
                Ok(()) => {}
                Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => break 'run,
            }
            close_sent = true;
            close_by = Instant::now() + CLOSE_WAIT;
        }
        if close_sent && Instant::now() > close_by {
            // (no answer to our close in time: it is closed anyway)
            (result, code, why) = stop_end(ctx);
            break;
        }
        while let Some((binary, data)) = if close_sent { None } else { ctx.pop() } {
            let m = if binary {
                Message::Binary(data.into())
            } else {
                match String::from_utf8(data) {
                    Ok(t) => Message::Text(t.into()),
                    Err(_) => continue, // (the game checked it; the reader did too)
                }
            };
            if ws.send(m).is_err() {
                why = "a message could not be sent whole".into();
                break 'run;
            }
        }
        let w = ctx.rate_wait(false);
        if (w > 0 && !close_sent) || poisoned {
            std::thread::sleep(Duration::from_millis(w.clamp(1, 20)));
            continue;
        }
        loop {
            let (binary, data) = match ws.read() {
                Ok(Message::Text(t)) => (false, t.as_str().as_bytes().to_vec()),
                Ok(Message::Binary(b)) => (true, b.to_vec()),
                Ok(Message::Ping(p) | Message::Pong(p)) => {
                    // (counted in the rate with their framing, so a ping flood is paced like data, and the loop
                    // gives the game's messages and its close their turn)
                    ctx.rate_add(false, p.len() + 2);
                    if ctx.rate_wait(false) > 0 {
                        break;
                    }
                    continue;
                }
                Ok(Message::Frame(_)) => continue,
                Ok(Message::Close(f)) => {
                    // (the server's close, or its answer to ours: tungstenite answers a server's itself)
                    let _ = ws.flush();
                    code = f.as_ref().map_or(1005, |f| u16::from(f.code));
                    why = f.map(|f| f.reason.as_str().to_string()).unwrap_or_default();
                    result = NetResult::Ok;
                    if close_sent {
                        let (r, _, reason) = ctx.stop_info();
                        if r != NetResult::Ok {
                            result = r;
                            why = reason;
                        }
                    }
                    break 'run;
                }
                Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(Error::Capacity(_)) => {
                    ctx.stop(NetResult::Limit, 1009, "a message larger than the limit");
                    poisoned = true;
                    break;
                }
                Err(Error::Utf8(_)) => {
                    ctx.stop(NetResult::Failed, 1007, "a text message that is not UTF-8");
                    break;
                }
                Err(Error::ConnectionClosed | Error::AlreadyClosed) if close_sent => {
                    (result, code, why) = stop_end(ctx);
                    break 'run;
                }
                Err(_) => break 'run,
            };
            ctx.rate_add(false, data.len());
            ctx.send(EngineMsg::Data { binary, data });
            if ctx.rate_wait(false) > 0 {
                break;
            }
        }
    }
    if code == 1006 {
        // (lost: the stop's result when it was closing for one)
        let (r, _, _) = ctx.stop_info();
        result = if ctx.closing() && r != NetResult::Ok { r } else { NetResult::Failed };
    }
    ctx.finish(result, code, &why);
}
