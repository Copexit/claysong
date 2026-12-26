//! Linux: what the game's play needs of the session bus, asked by the builder for it (docs/dev/reference/sandbox.md,
//! "The session bus"): the screen saver held off (`org.freedesktop.ScreenSaver.Inhibit`, which lasts while this
//! connection is open) and the game registered with GameMode (`com.feralinteractive.GameMode.RegisterGameByPID`,
//! taken back at the end), so the confined game itself has no session bus at all. In a Flatpak or a Snap the screen
//! saver is asked through the desktop portal instead (`org.freedesktop.portal.Inhibit`, idle).
//!
//! A small client of D-Bus's wire protocol, only what those two calls need: the session bus's `unix:path=` or
//! `unix:abstract=` address (`DBUS_SESSION_BUS_ADDRESS`, else `$XDG_RUNTIME_DIR/bus`), the EXTERNAL sign-in as this
//! user, `Hello`, and method calls whose arguments are strings and 32-bit integers. Answers are not waited for: a
//! missing screen saver or GameMode is nothing to say.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;

/// The session bus's socket: its path or abstract name, and whether it is abstract.
#[must_use]
pub fn address(addr: Option<&str>, runtime_dir: Option<&str>) -> Option<(Vec<u8>, bool)> {
    let Some(addr) = addr.filter(|a| !a.is_empty()) else {
        return runtime_dir.filter(|d| d.starts_with('/')).map(|d| (format!("{d}/bus").into_bytes(), false));
    };
    for one in addr.split(';') {
        let Some(kvs) = one.strip_prefix("unix:") else { continue };
        for kv in kvs.split(',') {
            let (raw, abstract_) = if let Some(v) = kv.strip_prefix("path=") {
                (v, false)
            } else if let Some(v) = kv.strip_prefix("abstract=") {
                (v, true)
            } else {
                continue;
            };
            let Some(v) = unescape(raw) else { continue };
            if !v.is_empty() && !v.contains(&0) && (abstract_ || v[0] == b'/') {
                return Some((v, abstract_));
            }
        }
    }
    None
}

/// An address value's `%xx` escapes undone (`None` for a broken one).
fn unescape(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// A method call's argument.
#[derive(Clone, Copy, Debug)]
pub enum Arg<'a> {
    /// `s`.
    Str(&'a str),
    /// `i`.
    I32(i32),
    /// `u`.
    U32(u32),
    /// `a{sv}`, empty.
    NoOptions,
}

fn pad(out: &mut Vec<u8>, to: usize) {
    while !out.len().is_multiple_of(to) {
        out.push(0);
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    pad(out, 4);
    out.extend_from_slice(&u32::try_from(s.len()).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}

/// A method call's message (little-endian, serial `serial`): to `dest` at `path`, `iface.member(args)`.
#[must_use]
pub fn method_call(serial: u32, dest: &str, path: &str, iface: &str, member: &str, args: &[Arg<'_>]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut sig = String::new();
    for a in args {
        match a {
            Arg::Str(s) => {
                sig.push('s');
                put_str(&mut body, s);
            }
            Arg::I32(v) => {
                sig.push('i');
                pad(&mut body, 4);
                body.extend_from_slice(&v.to_le_bytes());
            }
            Arg::U32(v) => {
                sig.push('u');
                pad(&mut body, 4);
                body.extend_from_slice(&v.to_le_bytes());
            }
            Arg::NoOptions => {
                // (an array's length, then its first element's alignment, 8 for a dict entry, even when empty)
                sig.push_str("a{sv}");
                pad(&mut body, 4);
                body.extend_from_slice(&0u32.to_le_bytes());
                pad(&mut body, 8);
            }
        }
    }
    // (header fields, a(yv): each 8-aligned, its code, its signature, its value)
    let mut fields = Vec::new();
    let mut field = |code: u8, ty: u8, f: &mut dyn FnMut(&mut Vec<u8>)| {
        pad(&mut fields, 8);
        fields.extend_from_slice(&[code, 1, ty, 0]);
        f(&mut fields);
    };
    field(1, b'o', &mut |o| put_str(o, path));
    field(2, b's', &mut |o| put_str(o, iface));
    field(3, b's', &mut |o| put_str(o, member));
    field(6, b's', &mut |o| put_str(o, dest));
    if !sig.is_empty() {
        field(8, b'g', &mut |o| {
            o.push(u8::try_from(sig.len()).unwrap_or(0));
            o.extend_from_slice(sig.as_bytes());
            o.push(0);
        });
    }
    let mut m = vec![b'l', 1, 0, 1];
    m.extend_from_slice(&u32::try_from(body.len()).unwrap_or(0).to_le_bytes());
    m.extend_from_slice(&serial.to_le_bytes());
    m.extend_from_slice(&u32::try_from(fields.len()).unwrap_or(0).to_le_bytes());
    m.extend_from_slice(&fields);
    pad(&mut m, 8);
    m.extend_from_slice(&body);
    m
}

/// A connection to the session bus, signed in and greeted. Dropped: closed (what it holds is let go by the bus).
pub struct Bus {
    sock: UnixStream,
    serial: u32,
}

impl Bus {
    /// The session bus of this user's session, `None` when there is none or it does not take us.
    #[must_use]
    #[allow(unsafe_code)]
    pub fn session() -> Option<Bus> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
        let run = std::env::var("XDG_RUNTIME_DIR").ok();
        let (name, abstract_) = address(addr.as_deref(), run.as_deref())?;
        let sock = if abstract_ {
            use std::os::linux::net::SocketAddrExt;
            let a = std::os::unix::net::SocketAddr::from_abstract_name(&name).ok()?;
            UnixStream::connect_addr(&a).ok()?
        } else {
            use std::os::unix::ffi::OsStrExt;
            UnixStream::connect(std::ffi::OsStr::from_bytes(&name)).ok()?
        };
        sock.set_read_timeout(Some(std::time::Duration::from_secs(2))).ok()?;
        sock.set_write_timeout(Some(std::time::Duration::from_secs(2))).ok()?;
        let mut bus = Bus { sock, serial: 0 };
        // SAFETY: a plain call.
        let uid = unsafe { libc::getuid() }.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        bus.sock.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes()).ok()?;
        let mut line = Vec::new();
        let mut c = [0u8; 1];
        while line.len() < 512 && !line.ends_with(b"\r\n") {
            bus.sock.read_exact(&mut c).ok()?;
            line.push(c[0]);
        }
        if !line.starts_with(b"OK ") {
            return None;
        }
        bus.sock.write_all(b"BEGIN\r\n").ok()?;
        bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello", &[])?;
        Some(bus)
    }

    /// A method call sent (its answer not waited for): `None` when the bus is gone.
    pub fn call(&mut self, dest: &str, path: &str, iface: &str, member: &str, args: &[Arg<'_>]) -> Option<()> {
        self.serial += 1;
        self.sock.write_all(&method_call(self.serial, dest, path, iface, member, args)).ok()
    }
}

/// What the builder holds for a game it plays: the screen saver held off, and the game registered with GameMode,
/// both let go when dropped (the game ended).
pub struct Playing {
    bus: Bus,
    game: i32,
}

impl Playing {
    /// For the game `pid`: `None` without a session bus.
    #[must_use]
    pub fn start(pid: u32) -> Option<Playing> {
        let mut bus = Bus::session()?;
        let game = i32::try_from(pid).ok()?;
        let me = i32::try_from(std::process::id()).ok()?;
        if sandboxed_app() {
            // (a Flatpak or a Snap: the screen saver is asked through the desktop portal, idle only (8); it lasts while
            // this connection is open)
            bus.call(
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.Inhibit",
                "Inhibit",
                &[Arg::Str(""), Arg::U32(8), Arg::NoOptions],
            );
        } else {
            bus.call(
                "org.freedesktop.ScreenSaver",
                "/org/freedesktop/ScreenSaver",
                "org.freedesktop.ScreenSaver",
                "Inhibit",
                &[Arg::Str("Claysong"), Arg::Str("Playing")],
            );
        }
        bus.call(
            "com.feralinteractive.GameMode",
            "/com/feralinteractive/GameMode",
            "com.feralinteractive.GameMode",
            "RegisterGameByPID",
            &[Arg::I32(me), Arg::I32(game)],
        );
        Some(Playing { bus, game })
    }
}

/// Whether the builder runs in a Flatpak (`/.flatpak-info`) or a Snap (`$SNAP`), where the screen saver is the portal's.
fn sandboxed_app() -> bool {
    std::path::Path::new("/.flatpak-info").exists() || std::env::var_os("SNAP").is_some()
}

impl Drop for Playing {
    fn drop(&mut self) {
        let me = i32::try_from(std::process::id()).unwrap_or(0);
        self.bus.call(
            "com.feralinteractive.GameMode",
            "/com/feralinteractive/GameMode",
            "com.feralinteractive.GameMode",
            "UnregisterGameByPID",
            &[Arg::I32(me), Arg::I32(self.game)],
        );
        // (the screen saver's hold goes with the connection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_the_sessions_or_the_runtime_folders() {
        assert_eq!(address(Some("unix:path=/run/user/1/bus"), None), Some((b"/run/user/1/bus".to_vec(), false)));
        assert_eq!(
            address(Some("tcp:host=x;unix:abstract=/tmp/dbus-%41b,guid=1"), None),
            Some((b"/tmp/dbus-Ab".to_vec(), true))
        );
        assert_eq!(address(Some("unix:path=relative"), None), None);
        assert_eq!(address(None, Some("/run/user/7")), Some((b"/run/user/7/bus".to_vec(), false)));
        assert_eq!(address(Some("unix:path=/x%zz"), None), None);
    }

    #[test]
    fn a_method_call_is_the_wire_format() {
        let m = method_call(3, "a.b", "/a", "a.b", "M", &[Arg::Str("x"), Arg::I32(-1)]);
        assert_eq!(&m[..4], &[b'l', 1, 0, 1]);
        let body = u32::from_le_bytes(m[4..8].try_into().unwrap()) as usize;
        let fields = u32::from_le_bytes(m[12..16].try_into().unwrap()) as usize;
        assert_eq!(u32::from_le_bytes(m[8..12].try_into().unwrap()), 3);
        let start = (16 + fields).div_ceil(8) * 8;
        assert_eq!(m.len(), start + body);
        // (body: "x" as u32 1, 'x', 0, padded to 4, then -1)
        assert_eq!(&m[start..], &[1, 0, 0, 0, b'x', 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
        assert!(m[16..16 + fields].windows(4).any(|w| w == [8, 1, b'g', 0]), "a signature field");
        // (the portal's: "" then u 8 then an empty a{sv}, its length padded to 8)
        let m = method_call(1, "a.b", "/a", "a.b", "M", &[Arg::Str(""), Arg::U32(8), Arg::NoOptions]);
        let body = u32::from_le_bytes(m[4..8].try_into().unwrap()) as usize;
        assert_eq!(&m[m.len() - body..], &[0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0]);
    }
}
