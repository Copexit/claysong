//! A connection's TCP socket: connected to the one address the rule checked (no lookup of its own, no proxy), within a
//! deadline and while the connection may be stopped, and read and written in short slices so a stop, a deadline or the
//! connection's own loop is never kept waiting on the network.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

/// The slice a read or a write waits before it looks at the stop and the deadline again.
pub const SLICE: Duration = Duration::from_millis(50);

/// The error of an I/O given up because the connection is closing.
#[derive(Debug)]
pub struct Closing;

impl std::fmt::Display for Closing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the connection is closing")
    }
}
impl std::error::Error for Closing {}

/// Whether an I/O error is [`Closing`]'s.
pub fn is_closing(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|i| i.is::<Closing>())
}

/// Whether an I/O error is a deadline's ([`io::ErrorKind::TimedOut`]).
pub fn is_timeout(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::TimedOut
}

fn closing() -> io::Error {
    io::Error::other(Closing)
}

fn slice_kind(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted)
}

/// A TCP connection to `addr`, made within `deadline` while `stop` is not set. `hold` gets a handle of the socket as soon
/// as it is made, so a stop can shut it down (`conn_stop_locked`'s shutdown of a connect or a handshake that waits).
pub fn connect(
    addr: IpAddr,
    port: u16,
    deadline: Instant,
    stop: &AtomicBool,
    hold: &dyn Fn(Option<Socket>),
) -> io::Result<TcpStream> {
    let sa = SocketAddr::new(addr, port);
    let s = Socket::new(Domain::for_address(sa), Type::STREAM, Some(Protocol::TCP))?;
    s.set_nonblocking(true)?;
    hold(s.try_clone().ok());
    match s.connect(&SockAddr::from(sa)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.raw_os_error() == Some(libc_einprogress()) => {}
        Err(e) => return Err(e),
    }
    // (a non-blocking connect looked at every 10 ms: connected once it says so, failed once it has an error)
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(closing());
        }
        if let Some(e) = s.take_error()? {
            return Err(e);
        }
        if connected(&s)? {
            break;
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    s.set_nonblocking(false)?;
    s.set_tcp_nodelay(true)?;
    s.set_read_timeout(Some(SLICE))?;
    s.set_write_timeout(Some(SLICE))?;
    Ok(s.into())
}

/// Whether the connect under way on `s` is done: it has a peer.
#[cfg(unix)]
fn connected(s: &Socket) -> io::Result<bool> {
    Ok(s.peer_addr().is_ok())
}

/// Whether the connect under way on `s` is done (`Err`: it failed): the socket can be written to. Not whether it has a
/// peer's address: Windows gives it one while it still connects.
#[cfg(windows)]
#[allow(unsafe_code)]
fn connected(s: &Socket) -> io::Result<bool> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{FD_SET, SOCKET, SOCKET_ERROR, TIMEVAL, select};
    let mut fd_array = [0; 64];
    fd_array[0] = s.as_raw_socket() as SOCKET;
    let one = FD_SET { fd_count: 1, fd_array };
    let (mut done, mut failed) = (one, one);
    let now = TIMEVAL { tv_sec: 0, tv_usec: 0 };
    // SAFETY: sets of one open socket each, written back; the time lives across the call, which does not wait.
    let n = unsafe { select(0, std::ptr::null_mut(), &mut done, &mut failed, &now) };
    if n == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    if failed.fd_count > 0 {
        return Err(s.take_error()?.unwrap_or_else(|| io::ErrorKind::ConnectionRefused.into()));
    }
    Ok(done.fd_count > 0)
}

/// EINPROGRESS where the platform says it (Unix); a value no error has elsewhere.
fn libc_einprogress() -> i32 {
    if cfg!(target_os = "linux") {
        115
    } else if cfg!(unix) {
        36
    } else {
        // (Windows answers WSAEWOULDBLOCK, io::ErrorKind::WouldBlock)
        -1
    }
}

/// A connected socket read and written in slices: a read or a write gives up with [`Closing`] once `stop` is set (while
/// `stop_io`), with [`io::ErrorKind::TimedOut`] past `deadline`, and a read with [`io::ErrorKind::WouldBlock`] after one
/// idle slice while `yield_idle` (a WebSocket's loop, which then sends what waits).
pub struct Sock {
    tcp: TcpStream,
    stop: Arc<AtomicBool>,
    /// A stop ends a read or a write that waits.
    pub stop_io: bool,
    /// The whole I/O's deadline.
    pub deadline: Option<Instant>,
    /// A read that waited one slice says WouldBlock.
    pub yield_idle: bool,
}

impl Sock {
    /// A socket of [`connect`]'s.
    pub fn new(tcp: TcpStream, stop: Arc<AtomicBool>, deadline: Option<Instant>) -> Self {
        Self { tcp, stop, stop_io: true, deadline, yield_idle: false }
    }

    fn waited(&self, write_until: Option<Instant>) -> Option<io::Error> {
        if self.stop_io && self.stop.load(Ordering::Acquire) {
            return Some(closing());
        }
        let until = self.deadline.into_iter().chain(write_until).min();
        if until.is_some_and(|d| Instant::now() >= d) {
            return Some(io::Error::new(io::ErrorKind::TimedOut, "it took longer than its timeout"));
        }
        None
    }
}

/// How long one write may wait for a peer that does not read, when no deadline is shorter.
const WRITE_GIVE_UP: Duration = Duration::from_secs(30);

impl Read for Sock {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.tcp.read(buf) {
                Err(e) if slice_kind(&e) => {
                    if let Some(e) = self.waited(None) {
                        return Err(e);
                    }
                    if self.yield_idle {
                        return Err(io::ErrorKind::WouldBlock.into());
                    }
                }
                r => return r,
            }
        }
    }
}

impl Write for Sock {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let give_up = Instant::now() + WRITE_GIVE_UP;
        loop {
            match self.tcp.write(buf) {
                Err(e) if slice_kind(&e) => {
                    if let Some(e) = self.waited(Some(give_up)) {
                        return Err(e);
                    }
                }
                r => return r,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: Option<Socket>) {}

    /// An address no host has (TEST-NET-1, RFC 5737): a connect there is under way until its deadline, or the system
    /// says it has no way there. Never an error of the engine's own use of the socket.
    const NOBODY: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));

    #[test]
    fn a_connect_under_way_is_waited_for() {
        // (Windows gives a socket its peer's address before it is connected: taken for connected, its options were set
        // then, which Windows refuses as an invalid argument, and no host but this PC was ever reached)
        let stop = AtomicBool::new(false);
        let e = connect(NOBODY, 443, Instant::now() + Duration::from_millis(400), &stop, &none).unwrap_err();
        assert_ne!(e.kind(), io::ErrorKind::InvalidInput, "{e:?}");
        assert_ne!(e.kind(), io::ErrorKind::NotConnected, "{e:?}");
    }

    #[test]
    fn a_stop_ends_a_connect_under_way() {
        let stop = AtomicBool::new(true);
        let e = connect(NOBODY, 443, Instant::now() + Duration::from_secs(20), &stop, &none).unwrap_err();
        assert!(is_closing(&e) || e.kind() != io::ErrorKind::TimedOut, "{e:?}");
    }

    #[test]
    fn a_listener_is_connected_to_and_a_closed_port_says_so() {
        let stop = AtomicBool::new(false);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let until = || Instant::now() + Duration::from_secs(10);
        let s = connect(at.ip(), at.port(), until(), &stop, &none).unwrap();
        assert_eq!(s.peer_addr().unwrap(), at);
        drop((s, l));
        let e = connect(at.ip(), at.port(), until(), &stop, &none).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionRefused, "{e:?}");
    }
}
