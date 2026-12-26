//! One hop's checks and its connection: the URL's scheme for the kind, the origin granted, the host looked up once and
//! every address it has checked against the address rule, then a TLS connection to the address checked (pinned: there is
//! no second lookup, and no proxy).

use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};

use crate::engine::{Ctx, Resolve};
use crate::policy::{self, Scheme};
use crate::sock::{self, Sock};
use crate::wire::{Kind, NetResult};

/// A hop that passed: where it connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hop {
    /// The host, an IPv6 literal without its brackets.
    pub host: String,
    /// The port.
    pub port: u16,
    /// The address checked, the one connected to.
    pub addr: IpAddr,
}

/// A hop's checks (`bnet_hop_check`): `granted` whether the mod's grant holds the URL's origin now, `lan` whether it
/// holds `net.lan`.
pub(crate) fn hop_check(
    url: &str,
    kind: Kind,
    granted: bool,
    lan: bool,
    resolver: &dyn Resolve,
) -> Result<Hop, (NetResult, String)> {
    let Some((origin, _)) = policy::origin_of(url) else {
        return Err((NetResult::Refused, "not a wss: or https: URL".into()));
    };
    let want = if kind == Kind::WebSocket { Scheme::Wss } else { Scheme::Https };
    if origin.scheme != want {
        return Err((
            NetResult::Refused,
            if want == Scheme::Wss { "a WebSocket goes to a wss:// URL" } else { "a fetch goes to a https:// URL" }
                .into(),
        ));
    }
    if !granted {
        return Err((NetResult::Refused, format!("{} is not an origin the mod was granted", origin.text())));
    }
    let host = origin.bare_host().to_string();
    // (a host that is an address is that address, checked as any other: no lookup)
    let addrs = match policy::host_address(&host) {
        Some(a) => vec![a],
        None => resolver.resolve(&host, origin.port).unwrap_or_default(),
    };
    let Some(&addr) = addrs.first() else {
        return Err((NetResult::Failed, format!("{host} could not be resolved")));
    };
    // (any of them: a connection may use any)
    if !lan && addrs.iter().any(|&a| policy::address_local(a)) {
        return Err((
            NetResult::Address,
            format!("{host} is on this PC or your own network (the mod would need net.lan)"),
        ));
    }
    Ok(Hop { host, port: origin.port, addr })
}

/// A TLS stream of a connection.
pub(crate) type Tls = StreamOwned<ClientConnection, Sock>;

/// A TLS connection to the hop's checked address, the handshake done, within `deadline` and while the connection is not
/// stopped (a stop shuts the socket down meanwhile).
pub(crate) fn connect(ctx: &Ctx, hop: &Hop, deadline: Instant) -> io::Result<Tls> {
    let tls = ctx.inner.tls().map_err(io::Error::other)?;
    let hold = |s| ctx.hold(s);
    let tcp = sock::connect(hop.addr, hop.port, deadline, &ctx.stop, &hold)?;
    let name = match policy::host_address(&hop.host) {
        Some(a) => ServerName::IpAddress(a.into()),
        None => ServerName::try_from(hop.host.clone()).map_err(|e| io::Error::other(e.to_string()))?,
    };
    let conn = ClientConnection::new(Arc::clone(&tls), name).map_err(io::Error::other)?;
    let mut s = StreamOwned::new(conn, Sock::new(tcp, ctx.stop.clone(), Some(deadline)));
    while s.conn.is_handshaking() {
        s.conn.complete_io(&mut s.sock)?;
    }
    Ok(s)
}

/// What an I/O error of a connection comes to: its stop's result when it is closing (the game's close: `failed`,
/// "closed"), `timeout` past its deadline, else `failed` with the error.
pub(crate) fn io_result(ctx: &Ctx, e: &io::Error) -> (NetResult, String) {
    if ctx.closing() || sock::is_closing(e) {
        let (r, _, why) = ctx.stop_info();
        return if r == NetResult::Ok { (NetResult::Failed, "closed".into()) } else { (r, why) };
    }
    if sock::is_timeout(e) {
        return (NetResult::Timeout, "it took longer than its timeout".into());
    }
    (NetResult::Failed, e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake(Mutex<Vec<(String, Vec<IpAddr>)>>, Mutex<u32>);
    impl Resolve for Fake {
        fn resolve(&self, host: &str, _: u16) -> io::Result<Vec<IpAddr>> {
            *self.1.lock().unwrap() += 1;
            let m = self.0.lock().unwrap();
            m.iter().find(|(h, _)| h == host).map(|(_, a)| a.clone()).ok_or_else(|| io::Error::other("no such host"))
        }
    }
    fn fake(map: &[(&str, &[&str])]) -> Fake {
        Fake(
            Mutex::new(
                map.iter().map(|(h, a)| (h.to_string(), a.iter().map(|s| s.parse().unwrap()).collect())).collect(),
            ),
            Mutex::new(0),
        )
    }

    #[test]
    fn a_hop_is_checked_whole() {
        let r = fake(&[
            ("pub.test", &["203.0.113.5"]),
            ("mixed.test", &["203.0.113.5", "192.168.1.2"]),
            ("v6.test", &["2001:db8::5", "::ffff:10.0.0.1"]),
            ("lan.test", &["10.1.2.3"]),
            ("none.test", &[]),
        ]);
        let ok = hop_check("https://pub.test/x", Kind::Fetch, true, false, &r).unwrap();
        assert_eq!((ok.host.as_str(), ok.port, ok.addr), ("pub.test", 443, "203.0.113.5".parse().unwrap()));
        let e = |url: &str, kind, granted, lan| hop_check(url, kind, granted, lan, &r).unwrap_err().0;
        assert_eq!(e("https://pub.test/", Kind::Fetch, false, false), NetResult::Refused);
        assert_eq!(e("wss://pub.test/", Kind::Fetch, true, false), NetResult::Refused);
        assert_eq!(e("https://pub.test/", Kind::WebSocket, true, false), NetResult::Refused);
        assert_eq!(e("http://pub.test/", Kind::Fetch, true, false), NetResult::Refused);
        // (one local address among public ones refuses the host: the connection may use any)
        assert_eq!(e("https://mixed.test/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://v6.test/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://lan.test/", Kind::Fetch, true, false), NetResult::Address);
        assert!(hop_check("https://lan.test/", Kind::Fetch, true, true, &r).is_ok());
        assert_eq!(e("https://none.test/", Kind::Fetch, true, false), NetResult::Failed);
        assert_eq!(e("https://unknown.test/", Kind::Fetch, true, false), NetResult::Failed);
        // (an address host: checked as itself, no lookup)
        let calls = *r.1.lock().unwrap();
        let a = hop_check("https://203.0.113.9:8443/", Kind::Fetch, true, false, &r).unwrap();
        assert_eq!((a.addr, a.port), ("203.0.113.9".parse().unwrap(), 8443));
        assert_eq!(e("https://127.0.0.1/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://[::1]/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://[::ffff:192.168.0.1]/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://[2002:c0a8:0101::1]/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://192.0.0.8/", Kind::Fetch, true, false), NetResult::Address);
        assert_eq!(e("https://192.88.99.1/", Kind::Fetch, true, false), NetResult::Address);
        let v6 = hop_check("wss://[2001:db8::1]/", Kind::WebSocket, true, false, &r).unwrap();
        assert_eq!(v6.host, "2001:db8::1");
        assert_eq!(*r.1.lock().unwrap(), calls);
    }
}
