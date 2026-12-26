//! The fake game's network: the network engine's side (the builder's net-broker, or `host/net_engine.c`) played over the stand-in
//! host's engine (`host_sys::fake::net`), under the API's own `claysong/net` service. A test's servers
//! (`game.net.server(origin)`, fake.js) are scripted in the test: after each frame they are given what the mods opened,
//! sent and closed, and what they answer is the engine's events at the next frame's poll. What the builder decides
//! itself is decided here, in its words: an origin with no server cannot be resolved, and a server on the player's own
//! network is refused to a mod without net.lan.

use std::collections::HashMap;

use host_sys::fake::net as engine;
use host_sys::net::{EventKind, Kind, NetEvent, NetResult};
use serde_json::{Value as J, json};

/// The servers and how far the engine's records were taken.
#[derive(Debug, Default)]
pub struct Net {
    /// Each server's origin, and whether it is on the player's own network.
    servers: HashMap<String, bool>,
    opens: usize,
    sends: usize,
    closes: usize,
    /// The fake Discord apps, by the endpoint each listens at.
    discords: HashMap<String, Discord>,
    /// Each IPC connection to one: its endpoint and the bytes of a frame not whole yet.
    ipc: HashMap<u32, (String, Vec<u8>)>,
}

/// A fake Discord app on the PC (`game.discord()`): it speaks Discord's IPC as the app does. The handshake (opcode 0)
/// is answered by READY (unless `ready` is false), each frame (1) by its command's answer with its nonce, a ping (3)
/// by a pong (4). What a mod sent is kept with the game's time (seconds) it came at.
#[derive(Debug, Default)]
struct Discord {
    ready: bool,
    handshakes: Vec<J>,
    activities: Vec<J>,
    pongs: Vec<String>,
}

/// A frame of Discord's IPC: its opcode and length (u32 LE each), then its JSON.
fn frame(op: u32, json: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + json.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&u32::try_from(json.len()).unwrap_or(u32::MAX).to_le_bytes());
    out.extend_from_slice(json.as_bytes());
    out
}

/// A URL's origin (`wss://host[:port]`) and host.
fn origin(url: &str) -> (String, String) {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = auth.rsplit_once(':').map_or(auth, |(h, _)| h);
    (format!("{scheme}://{auth}"), host.to_owned())
}

fn event(kind: EventKind, conn: u32, result: NetResult) -> NetEvent {
    NetEvent {
        kind,
        conn,
        result,
        status: 0,
        code: 0,
        binary: false,
        url: None,
        headers: None,
        protocol: None,
        reason: None,
        data: Vec::new(),
    }
}

/// A connection that fails before it opens: its one Closed, with the builder's reason.
fn refuse(conn: u32, result: NetResult, why: String) {
    let mut e = event(EventKind::Closed, conn, result);
    e.reason = Some(why);
    engine::push(e);
}

impl Net {
    /// The engine there for a new game: WebSockets and fetches available.
    pub fn start() {
        engine::set_available(Kind::WebSocket, true);
        engine::set_available(Kind::Fetch, true);
        engine::set_available(Kind::Ipc, true);
    }

    /// A test's server at `origin` (`local`: on the player's own network).
    pub fn server(&mut self, origin: &str, local: bool) {
        self.servers.insert(origin.trim_end_matches('/').to_owned(), local);
    }

    /// What the mods did since the last take, for the test's servers: `[{ type: "open", conn, url, origin,
    /// protocols }, { type: "message", conn, text, bytes }, { type: "close", conn, code, reason }]`. An open no server
    /// takes is refused here, as the builder refuses it.
    pub fn take(&mut self) -> J {
        let mut out = Vec::new();
        let opens = engine::opens();
        let grants = engine::grants();
        for (no, conn, o) in opens.iter().skip(self.opens) {
            if o.kind == Kind::Ipc {
                // (a local endpoint: a fake Discord of game.discord() there answers here; else the test's programs,
                //  game.ipc in fake.js, reach it or close it as the engine would)
                let taken = self.discords.contains_key(&o.url);
                if taken {
                    self.ipc.insert(*conn, (o.url.clone(), Vec::new()));
                    engine::push(event(EventKind::Opened, *conn, NetResult::Ok));
                }
                let id = grants.iter().rev().find(|(n, _)| n == no).map_or("", |(_, g)| g.id.as_str());
                out.push(json!({ "type": "ipc", "conn": conn, "endpoint": o.url, "mod": id, "taken": taken }));
                continue;
            }
            let (origin, host) = origin(&o.url);
            let lan = grants.iter().rev().find(|(n, _)| n == no).is_some_and(|(_, g)| g.lan);
            match self.servers.get(&origin) {
                None => refuse(*conn, NetResult::Failed, format!("{host} could not be resolved")),
                Some(true) if !lan => refuse(
                    *conn,
                    NetResult::Address,
                    format!("{host} is on this PC or your own network (the mod would need net.lan)"),
                ),
                Some(_) => {
                    let protocols: Vec<&str> = o.protocols.split([',', ' ']).filter(|p| !p.is_empty()).collect();
                    out.push(json!({ "type": "open", "conn": conn, "url": o.url, "origin": origin,
                        "protocols": protocols, "fetch": o.kind == Kind::Fetch }));
                }
            }
        }
        self.opens = opens.len();
        let sends = engine::sends();
        for (conn, binary, data) in sends.iter().skip(self.sends) {
            if self.ipc.contains_key(conn) {
                self.discord_data(*conn, data);
                continue;
            }
            let text = if *binary { None } else { std::str::from_utf8(data).ok() };
            let bytes = if text.is_some() { J::Null } else { json!(data) };
            out.push(json!({ "type": "message", "conn": conn, "text": text, "bytes": bytes }));
        }
        self.sends = sends.len();
        let closes = engine::closes();
        for (conn, code, reason) in closes.iter().skip(self.closes) {
            if self.ipc.remove(conn).is_some() {
                continue;
            }
            out.push(json!({ "type": "close", "conn": conn, "code": code, "reason": reason }));
        }
        self.closes = closes.len();
        J::Array(out)
    }

    /// A fake Discord listening at `endpoint` from now on.
    pub fn discord(&mut self, endpoint: &str, ready: bool) {
        self.discords.insert(endpoint.to_owned(), Discord { ready, ..Discord::default() });
    }

    /// What the fake Discord at `endpoint` was sent: `{ handshakes, activities, pongs }` (each kept with its `time`).
    pub fn discord_state(&self, endpoint: &str) -> J {
        self.discords
            .get(endpoint)
            .map_or(J::Null, |d| json!({ "handshakes": d.handshakes, "activities": d.activities, "pongs": d.pongs }))
    }

    /// The fake Discord at `endpoint` quits: it listens no more, and its connections close.
    pub fn discord_stop(&mut self, endpoint: &str) {
        self.discords.remove(endpoint);
        let gone: Vec<u32> = self.ipc.iter().filter(|(_, (e, _))| e == endpoint).map(|(c, _)| *c).collect();
        for c in gone {
            self.ipc.remove(&c);
            engine::push(event(EventKind::Closed, c, NetResult::Ok));
        }
    }

    /// Bytes a mod sent to a fake Discord: each whole frame answered.
    fn discord_data(&mut self, conn: u32, data: &[u8]) {
        let time = host_sys::time::now_ns() as f64 / 1e9;
        let Some((endpoint, buf)) = self.ipc.get_mut(&conn) else { return };
        buf.extend_from_slice(data);
        let endpoint = endpoint.clone();
        let mut frames = Vec::new();
        while buf.len() >= 8 {
            let op = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
            let len = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]) as usize;
            if buf.len() < 8 + len {
                break;
            }
            frames.push((op, String::from_utf8_lossy(&buf[8..8 + len]).into_owned()));
            buf.drain(..8 + len);
        }
        let Some(d) = self.discords.get_mut(&endpoint) else { return };
        for (op, text) in frames {
            let j: J = serde_json::from_str(&text).unwrap_or(J::Null);
            let answer = match op {
                0 => {
                    d.handshakes.push(json!({ "time": time, "json": j }));
                    d.ready.then(|| frame(1, r#"{"cmd":"DISPATCH","evt":"READY","data":{"v":1}}"#))
                }
                1 => {
                    let nonce = j.get("nonce").cloned().unwrap_or(J::Null);
                    let cmd = j.get("cmd").cloned().unwrap_or(J::Null);
                    d.activities.push(json!({ "time": time, "json": j }));
                    Some(frame(1, &json!({ "cmd": cmd, "nonce": nonce, "evt": null, "data": {} }).to_string()))
                }
                3 => Some(frame(4, &text)),
                4 => {
                    d.pongs.push(text);
                    None
                }
                _ => None,
            };
            if let Some(bytes) = answer {
                let mut e = event(EventKind::Data, conn, NetResult::Ok);
                e.binary = true;
                e.data = bytes;
                engine::push(e);
            }
        }
    }

    /// A server's answer, an engine event at the next poll: `{ conn, type: "opened", protocol }`, `{ conn, type:
    /// "message", text | bytes }`, `{ conn, type: "close", code, reason }` or an IPC open's `{ conn, type: "refuse",
    /// result: "failed" | "unavailable", reason }`.
    pub fn push(a: &J) -> Result<(), String> {
        let conn = a["conn"].as_u64().and_then(|c| u32::try_from(c).ok()).ok_or("net: a connection's number")?;
        let e = match a["type"].as_str().unwrap_or("") {
            "opened" => {
                let mut e = event(EventKind::Opened, conn, NetResult::Ok);
                e.status = 101;
                e.protocol = a["protocol"].as_str().map(str::to_owned);
                e
            }
            "message" => {
                let mut e = event(EventKind::Data, conn, NetResult::Ok);
                if let Some(t) = a["text"].as_str() {
                    e.data = t.as_bytes().to_vec();
                } else {
                    e.binary = true;
                    e.data = a["bytes"].as_array().map_or_else(Vec::new, |b| {
                        b.iter().filter_map(|x| x.as_u64().and_then(|x| u8::try_from(x).ok())).collect()
                    });
                }
                e
            }
            "close" => {
                let mut e = event(EventKind::Closed, conn, NetResult::Ok);
                e.code = a["code"].as_i64().and_then(|c| i32::try_from(c).ok()).unwrap_or(1000);
                e.reason = a["reason"].as_str().map(str::to_owned);
                e
            }
            // (an IPC connection the engine could not make: "failed" or "unavailable", with its reason)
            "refuse" => {
                let result = match a["result"].as_str() {
                    Some("unavailable") => NetResult::Unavailable,
                    _ => NetResult::Failed,
                };
                refuse(conn, result, a["reason"].as_str().unwrap_or("").to_owned());
                return Ok(());
            }
            t => return Err(format!("net: no such answer \"{t}\"")),
        };
        // (a message over the limit is never delivered: the builder stops the socket, 1009, in its words)
        if e.kind == EventKind::Data && e.data.len() > api::services::net::MESSAGE_MAX {
            let mut stop = event(EventKind::Closed, conn, NetResult::Limit);
            stop.code = 1009;
            stop.reason = Some("a message larger than the limit".into());
            engine::push(stop);
            return Ok(());
        }
        engine::push(e);
        Ok(())
    }
}
