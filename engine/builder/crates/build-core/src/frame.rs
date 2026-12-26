//! The frames of the game's channel to its builder: the header the C side used before, kept byte for byte, and the builder
//! channel's one frame type on it (docs/dev/reference/build.md, "The game's channel to its builder").
//!
//! A frame is an 8-byte header, then at most [`PAYLOAD_MAX`] bytes, little-endian:
//!
//! ```text
//! u16 type    (a request's; its reply has REPLY set)
//! u16 flags
//! u32 length  (the payload's, which must be exactly what follows)
//! ```
//!
//! [`parse`] is the slots' rule, once `broker_frame_parse`'s (flags 0, a type 1 to [`TYPE_LAST`], [`SWITCH2`] or
//! [`PAD_OUT`]), and
//! is held to its test vectors (the old C test's, kept here). The builder's channel carries [`BUILDER_JSON`] frames alone
//! ([`parse_builder`]): the game's are requests, the builder's (replies and events alike) have [`REPLY`] set. Its
//! payload is one JSON message, the text of a line without its newline. A message longer than [`PAYLOAD_MAX`] goes as
//! a run of frames, each but the last with [`MORE`] set, their payloads joined ([`split`], [`Joiner`]), up to
//! [`MESSAGE_MAX`] bytes in all.
//!
//! Plain std and nothing else: the game's side (game/crates/longshot-game/src/builder_connection.rs) builds this same file.

/// The header's bytes.
pub const HEADER: usize = 8;
/// The most bytes of one frame's payload.
pub const PAYLOAD_MAX: usize = 16 << 10;
/// The reply bit of a type.
pub const REPLY: u16 = 0x8000;
/// The last of the slots' first run of types: [`parse`] takes 1 to it, and [`SWITCH2`].
pub const TYPE_LAST: u16 = 13;
/// The builder channel's frame type (host/builder_channel.h's `BC_JSON`): its payload is a JSON message. Outside the
/// broker's types, which refuse it.
pub const BUILDER_JSON: u16 = 14;
/// A Switch 2 Pro Controller NFC reader's command, on the pads' connection (build_core::switch2): past
/// [`BUILDER_JSON`], and taken by [`parse`] beside 1 to [`TYPE_LAST`].
pub const SWITCH2: u16 = 15;
/// A pad's output beyond the poll's motors, on the pads' connection (build_core::pads `Out`: HD rumble and effects,
/// trigger motors, a DualSense's or Steam Controller's haptics reports, a DualSense's jack and sound card): taken by
/// [`parse`] beside [`SWITCH2`].
pub const PAD_OUT: u16 = 16;
/// The flag of a [`BUILDER_JSON`] frame whose message goes on in the next frame (`BC_MORE`).
pub const MORE: u16 = 0x0001;
/// The most bytes of one message, all its frames' payloads (`build_driver::channel::LINE_MAX`, `BC_LINE_MAX`).
pub const MESSAGE_MAX: usize = 1 << 20;
/// A buffer that holds any frame and one byte more, so a longer datagram is seen cut.
pub const RECV_CAP: usize = HEADER + PAYLOAD_MAX + 1;

/// A frame taken apart: its payload borrows the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    /// Its type, the reply bit included.
    pub ty: u16,
    /// Its flags.
    pub flags: u16,
    /// Its payload.
    pub payload: &'a [u8],
}

/// Why a frame is refused (the peer that sent it loses its channel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Less than a header.
    Short,
    /// A length over [`PAYLOAD_MAX`], or a datagram cut.
    Oversize,
    /// The length is not what came.
    Length,
    /// Flags this rule does not take.
    Flags,
    /// A type this side does not take.
    Type,
}

/// The header's three fields of `buf` (at least [`HEADER`] bytes).
fn header(buf: &[u8]) -> (u16, u16, u32) {
    let u16_at = |i: usize| u16::from_le_bytes([buf[i], buf[i + 1]]);
    (u16_at(0), u16_at(2), u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]))
}

/// The checks both rules share, in `broker_frame_parse`'s order up to the flags.
fn parse_with(
    buf: &[u8],
    truncated: bool,
    flags_ok: impl Fn(u16) -> bool,
    type_ok: impl Fn(u16) -> bool,
    replies: bool,
) -> Result<Frame<'_>, ParseError> {
    if truncated {
        return Err(ParseError::Oversize);
    }
    if buf.len() < HEADER {
        return Err(ParseError::Short);
    }
    let (ty, flags, length) = header(buf);
    if length as usize > PAYLOAD_MAX || buf.len() > HEADER + PAYLOAD_MAX {
        return Err(ParseError::Oversize);
    }
    if buf.len() - HEADER != length as usize {
        return Err(ParseError::Length);
    }
    if !flags_ok(flags) {
        return Err(ParseError::Flags);
    }
    if (ty & REPLY != 0) != replies || !type_ok(ty & !REPLY) {
        return Err(ParseError::Type);
    }
    Ok(Frame { ty, flags, payload: &buf[HEADER..] })
}

/// One datagram as `broker_frame_parse` takes it: `truncated` when it was longer than the buffer, `replies` whether
/// replies are what this side takes.
pub fn parse(buf: &[u8], truncated: bool, replies: bool) -> Result<Frame<'_>, ParseError> {
    parse_with(buf, truncated, |f| f == 0, |t| (1..=TYPE_LAST).contains(&t) || t == SWITCH2 || t == PAD_OUT, replies)
}

/// One frame of the builder's channel: a [`BUILDER_JSON`] (with [`REPLY`] when `replies`), its flags 0 or [`MORE`].
pub fn parse_builder(buf: &[u8], truncated: bool, replies: bool) -> Result<Frame<'_>, ParseError> {
    parse_with(buf, truncated, |f| f & !MORE == 0, |t| t == BUILDER_JSON, replies)
}

/// The header a frame of `n` payload bytes starts with: `None` when `n` is over [`PAYLOAD_MAX`].
#[must_use]
pub fn put_header(ty: u16, flags: u16, n: usize) -> Option<[u8; HEADER]> {
    if n > PAYLOAD_MAX {
        return None;
    }
    let mut h = [0u8; HEADER];
    h[0..2].copy_from_slice(&ty.to_le_bytes());
    h[2..4].copy_from_slice(&flags.to_le_bytes());
    h[4..8].copy_from_slice(&(n as u32).to_le_bytes());
    Some(h)
}

/// A frame (`broker_frame_put`, with flags): `None` when the payload is over [`PAYLOAD_MAX`].
#[must_use]
pub fn put(ty: u16, flags: u16, payload: &[u8]) -> Option<Vec<u8>> {
    let mut out = put_header(ty, flags, payload.len())?.to_vec();
    out.extend_from_slice(payload);
    Some(out)
}

/// The payload's length a stream's header says (Windows' byte pipes, where a frame is read as a header then its
/// payload): `Err(Oversize)` over [`PAYLOAD_MAX`].
pub fn stream_length(h: &[u8; HEADER]) -> Result<usize, ParseError> {
    let (_, _, length) = header(h);
    if length as usize > PAYLOAD_MAX { Err(ParseError::Oversize) } else { Ok(length as usize) }
}

/// A message as the [`BUILDER_JSON`] frames (type `ty`: with [`REPLY`] for the builder's) it goes as: one, or a run
/// of them each but the last with [`MORE`]. `None` when it is over [`MESSAGE_MAX`].
#[must_use]
pub fn split(ty: u16, message: &[u8]) -> Option<Vec<Vec<u8>>> {
    if message.len() > MESSAGE_MAX {
        return None;
    }
    if message.is_empty() {
        return Some(vec![put(ty, 0, message)?]);
    }
    let chunks: Vec<&[u8]> = message.chunks(PAYLOAD_MAX).collect();
    let last = chunks.len() - 1;
    chunks.iter().enumerate().map(|(i, c)| put(ty, if i < last { MORE } else { 0 }, c)).collect()
}

/// Joins a run of [`BUILDER_JSON`] frames back into their message.
#[derive(Debug, Default)]
pub struct Joiner {
    buf: Vec<u8>,
}

/// A message longer than [`MESSAGE_MAX`]: the channel is no use any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong;

impl Joiner {
    /// A frame's payload and flags taken: the whole message once the frame without [`MORE`] came.
    pub fn push(&mut self, frame: &Frame<'_>) -> Result<Option<Vec<u8>>, TooLong> {
        if self.buf.len() + frame.payload.len() > MESSAGE_MAX {
            self.buf = Vec::new();
            return Err(TooLong);
        }
        self.buf.extend_from_slice(frame.payload);
        if frame.flags & MORE != 0 { Ok(None) } else { Ok(Some(std::mem::take(&mut self.buf))) }
    }
}

/// Whether this system's channel is a byte stream (Windows' two anonymous pipes: a frame read as its header then its
/// payload) rather than datagrams (Linux's SOCK_SEQPACKET socket: one read, one frame).
pub const STREAM: bool = cfg!(windows);

/// `message` written as its [`BUILDER_JSON`] frames (type `ty`), one write each (on a datagram socket, one datagram
/// each). `InvalidInput` when it is over [`MESSAGE_MAX`].
pub fn write_message(w: &mut impl std::io::Write, ty: u16, message: &[u8]) -> std::io::Result<()> {
    let frames = split(ty, message)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "a message is at most 1 MiB"))?;
    for f in frames {
        w.write_all(&f)?;
    }
    w.flush()
}

/// The next frame of `r` into `buf` (at least [`RECV_CAP`] bytes), as [`parse_builder`] takes it: `Ok(None)` at the
/// end of the stream. `stream`: [`STREAM`]'s kind of channel; else one read is one datagram, and one that fills `buf`
/// was longer than any frame.
pub fn read_frame<'b>(
    r: &mut impl std::io::Read,
    buf: &'b mut [u8],
    stream: bool,
    replies: bool,
) -> std::io::Result<Option<Frame<'b>>> {
    let bad = |e: ParseError| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("a broken frame: {e:?}"));
    let n = if stream {
        let mut h = [0u8; HEADER];
        let mut have = 0;
        while have < HEADER {
            match r.read(&mut h[have..])? {
                0 if have == 0 => return Ok(None),
                0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                k => have += k,
            }
        }
        let len = stream_length(&h).map_err(bad)?;
        buf[..HEADER].copy_from_slice(&h);
        r.read_exact(&mut buf[HEADER..HEADER + len])?;
        HEADER + len
    } else {
        let n = loop {
            match r.read(&mut buf[..RECV_CAP]) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                other => break other?,
            }
        };
        if n == 0 {
            return Ok(None);
        }
        n
    };
    parse_builder(&buf[..n], !stream && n >= RECV_CAP, replies).map(Some).map_err(bad)
}

/// Reads [`BUILDER_JSON`] messages from a channel, each joined from its run of frames.
#[derive(Debug)]
pub struct MessageReader<R> {
    inner: R,
    buf: Vec<u8>,
    joiner: Joiner,
    stream: bool,
    replies: bool,
}

impl<R: std::io::Read> MessageReader<R> {
    /// `inner`'s messages: `replies` when they are the builder's (to the game), on this system's kind of channel.
    pub fn new(inner: R, replies: bool) -> Self {
        Self::with_kind(inner, replies, STREAM)
    }

    /// [`MessageReader::new`] on a channel of the kind `stream` says.
    pub fn with_kind(inner: R, replies: bool, stream: bool) -> Self {
        Self { inner, buf: vec![0; RECV_CAP], joiner: Joiner::default(), stream, replies }
    }

    /// The next message: `Ok(None)` at the end of the stream (between messages); `InvalidData` for a frame that breaks
    /// the rules or a message over [`MESSAGE_MAX`], `UnexpectedEof` for an end in the middle of one.
    pub fn next_message(&mut self) -> std::io::Result<Option<Vec<u8>>> {
        let mut started = false;
        loop {
            // (a socket's peer that closed with a message of ours unread resets it: the end too, between messages)
            let read = match read_frame(&mut self.inner, &mut self.buf, self.stream, self.replies) {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset && !started => Ok(None),
                r => r,
            };
            let Some(f) = read? else {
                return if started { Err(std::io::ErrorKind::UnexpectedEof.into()) } else { Ok(None) };
            };
            started = true;
            match self.joiner.push(&f) {
                Ok(Some(m)) => return Ok(Some(m)),
                Ok(None) => {}
                Err(TooLong) => {
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "a message is at most 1 MiB"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: u16 = 4;
    const HELLO: u16 = 1;

    /// the old C test's `raw`: a header saying `len`, then `body` bytes.
    fn raw(ty: u16, flags: u16, len: u32, body: usize) -> Vec<u8> {
        let mut b = Vec::with_capacity(HEADER + body);
        b.extend_from_slice(&ty.to_le_bytes());
        b.extend_from_slice(&flags.to_le_bytes());
        b.extend_from_slice(&len.to_le_bytes());
        b.resize(HEADER + body, b'x');
        b
    }

    /// The C side's vectors (the old C test's `framing`), one for one.
    #[test]
    fn frame_vectors() {
        let b = raw(OPEN, 0, 5, 5);
        let f = parse(&b, false, false).unwrap();
        assert_eq!((f.ty, f.payload.len()), (OPEN, 5), "whole");
        assert_eq!(parse(&b[..7], false, false), Err(ParseError::Short), "short");
        assert_eq!(parse(&[], false, false), Err(ParseError::Short), "empty");
        let max = PAYLOAD_MAX as u32;
        assert_eq!(parse(&raw(OPEN, 0, max + 1, 4), false, false), Err(ParseError::Oversize), "over the limit");
        assert_eq!(parse(&raw(OPEN, 0, u32::MAX, 4), false, false), Err(ParseError::Oversize), "4 GiB");
        assert!(parse(&raw(OPEN, 0, max, PAYLOAD_MAX), false, false).is_ok(), "at the limit");
        let over = raw(OPEN, 0, max + 8, PAYLOAD_MAX + 8);
        assert_eq!(parse(&over, false, false), Err(ParseError::Oversize), "datagram over the limit");
        assert_eq!(parse(&raw(OPEN, 0, 10, 4), false, false), Err(ParseError::Length), "more than came");
        assert_eq!(parse(&raw(OPEN, 0, 2, 4), false, false), Err(ParseError::Length), "less than came");
        assert_eq!(parse(&raw(OPEN, 1, 0, 0), false, false), Err(ParseError::Flags), "flags");
        assert_eq!(parse(&raw(0, 0, 0, 0), false, false), Err(ParseError::Type), "type 0");
        let unknown = raw(TYPE_LAST + 1, 0, 0, 0);
        assert_eq!(parse(&unknown, false, false), Err(ParseError::Type), "type unknown");
        assert!(parse(&raw(SWITCH2, 0, 0, 0), false, false).is_ok(), "the Switch 2 reader's");
        assert!(parse(&raw(PAD_OUT, 0, 0, 0), false, false).is_ok(), "a pad's output");
        assert_eq!(parse(&raw(PAD_OUT + 1, 0, 0, 0), false, false), Err(ParseError::Type), "past it");
        let reply = raw(OPEN | REPLY, 0, 0, 0);
        assert_eq!(parse(&reply, false, false), Err(ParseError::Type), "a reply where a request is wanted");
        assert!(parse(&reply, false, true).is_ok(), "a reply where a reply is wanted");
        let req = raw(OPEN, 0, 0, 0);
        assert_eq!(parse(&req, false, true), Err(ParseError::Type), "a request where a reply is wanted");
        assert_eq!(parse(&req, true, false), Err(ParseError::Oversize), "cut");
        let out = put(HELLO, 0, &[1, 0, 0, 0]).unwrap();
        let f = parse(&out, false, false).unwrap();
        assert_eq!((out.len(), f.payload), (12, &[1u8, 0, 0, 0][..]), "put and parse back");
        assert_eq!(put(OPEN, 0, &vec![0; PAYLOAD_MAX + 1]), None, "put over the limit");
    }

    #[test]
    fn the_builder_channel_takes_its_one_type_with_more_alone() {
        let b = put(BUILDER_JSON, 0, b"{}").unwrap();
        assert_eq!(parse_builder(&b, false, false).unwrap().payload, b"{}");
        assert_eq!(parse(&b, false, false), Err(ParseError::Type), "the builder refuses it");
        assert_eq!(parse_builder(&b, false, true), Err(ParseError::Type), "a request where a reply is wanted");
        let r = put(BUILDER_JSON | REPLY, MORE, b"x").unwrap();
        assert_eq!(parse_builder(&r, false, true).unwrap().flags, MORE);
        assert_eq!(parse_builder(&put(BUILDER_JSON, 2, b"").unwrap(), false, false), Err(ParseError::Flags));
        assert_eq!(parse_builder(&put(OPEN, 0, b"").unwrap(), false, false), Err(ParseError::Type));
        assert_eq!(parse_builder(&b, true, false), Err(ParseError::Oversize));
        assert_eq!(parse_builder(&b[..9], false, false), Err(ParseError::Length));
    }

    #[test]
    fn a_long_message_goes_as_a_run_and_comes_back_whole() {
        for n in [0, 1, PAYLOAD_MAX - 1, PAYLOAD_MAX, PAYLOAD_MAX + 1, 3 * PAYLOAD_MAX + 7, MESSAGE_MAX] {
            let msg: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            let frames = split(BUILDER_JSON, &msg).unwrap();
            assert_eq!(frames.len(), n.div_ceil(PAYLOAD_MAX).max(1), "{n}");
            let mut j = Joiner::default();
            let mut got = None;
            for (i, f) in frames.iter().enumerate() {
                let f = parse_builder(f, false, false).unwrap();
                assert_eq!(f.flags & MORE != 0, i + 1 < frames.len());
                got = j.push(&f).unwrap();
                assert_eq!(got.is_some(), i + 1 == frames.len());
            }
            assert_eq!(got.unwrap(), msg);
        }
        assert_eq!(split(BUILDER_JSON, &vec![0; MESSAGE_MAX + 1]), None);
    }

    #[test]
    fn a_run_past_the_most_is_refused() {
        let chunk = vec![b'x'; PAYLOAD_MAX];
        let more = put(BUILDER_JSON, MORE, &chunk).unwrap();
        let f = parse_builder(&more, false, false).unwrap();
        let mut j = Joiner::default();
        for _ in 0..MESSAGE_MAX / PAYLOAD_MAX {
            assert_eq!(j.push(&f), Ok(None));
        }
        assert_eq!(j.push(&f), Err(TooLong));
    }

    /// A message of `n` bytes, through a writer and a reader of both kinds: on a pipe as a stream, on a socket pair as
    /// datagrams (Linux).
    #[test]
    fn messages_go_through_both_kinds_of_channel() {
        let msgs: Vec<Vec<u8>> = [0, 5, PAYLOAD_MAX, 2 * PAYLOAD_MAX + 3].iter().map(|&n| vec![b'm'; n]).collect();
        let (r, mut w) = std::io::pipe().unwrap();
        let sent = msgs.clone();
        let t = std::thread::spawn(move || {
            for m in &sent {
                write_message(&mut w, BUILDER_JSON | REPLY, m).unwrap();
            }
        });
        let mut reader = MessageReader::with_kind(r, true, true);
        for m in &msgs {
            assert_eq!(reader.next_message().unwrap().as_ref(), Some(m));
        }
        t.join().unwrap();
        assert!(reader.next_message().unwrap().is_none(), "the end");
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::net::UnixDatagram;
            // (a SOCK_DGRAM pair keeps datagrams as SOCK_SEQPACKET does; std makes no SEQPACKET pair)
            let (a, b) = UnixDatagram::pair().unwrap();
            struct D(UnixDatagram);
            impl std::io::Write for D {
                fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                    self.0.send(b)
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            impl std::io::Read for D {
                fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                    self.0.recv(b)
                }
            }
            let mut w = D(a);
            let mut reader = MessageReader::with_kind(D(b), false, false);
            for m in &msgs {
                write_message(&mut w, BUILDER_JSON, m).unwrap();
                assert_eq!(reader.next_message().unwrap().as_ref(), Some(m));
            }
            // (a reply where a request is wanted, a datagram over any frame's size)
            write_message(&mut w, BUILDER_JSON | REPLY, b"{}").unwrap();
            assert_eq!(reader.next_message().unwrap_err().kind(), std::io::ErrorKind::InvalidData);
            std::io::Write::write_all(&mut w, &vec![0; RECV_CAP + 10]).unwrap();
            assert_eq!(reader.next_message().unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_stream_ending_in_a_message_is_an_error() {
        let frames = split(BUILDER_JSON, &vec![b'x'; PAYLOAD_MAX + 1]).unwrap();
        let mut reader = MessageReader::with_kind(&frames[0][..], false, true);
        assert_eq!(reader.next_message().unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
        let mut half = MessageReader::with_kind(&frames[1][..5], false, true);
        assert_eq!(half.next_message().unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_stream_header_says_its_length() {
        let h = put_header(BUILDER_JSON, 0, 300).unwrap();
        assert_eq!(stream_length(&h), Ok(300));
        let mut big = h;
        big[4..8].copy_from_slice(&(PAYLOAD_MAX as u32 + 1).to_le_bytes());
        assert_eq!(stream_length(&big), Err(ParseError::Oversize));
        assert_eq!(put_header(BUILDER_JSON, 0, PAYLOAD_MAX + 1), None);
    }
}
