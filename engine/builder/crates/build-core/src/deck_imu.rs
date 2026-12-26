//! The Steam Deck's own gyroscope and accelerometer, read by the builder from the controller itself (Linux), for the
//! game's pads, confined or not ([`crate::pads`]: the trailer of each snapshot; the game asks for it while it has no pad with
//! sensors of its own and its Motion controls row is on).
//!
//! Why: started from Steam, SDL opens only Steam Input's stand-in pad, which has no sensors (host/steam_pads.h; the
//! builder's SDL keeps the Deck's own controls on Steam's ignore list, [`crate::pads::steam_pads_without_valve`]), so a
//! Deck player would get no gyro. The Deck's state report carries the sensors, and this reader takes that report on the
//! controller's own hidraw node without touching anything else on the device: no lizard mode change, no mappings
//! cleared, no watchdog. Valve's protocol as SDL's Steam Deck driver uses it (zlib license, Copyright 2020 Valve
//! Corporation: controller_structs.h, controller_constants.h, SDL_hidapi_steamdeck.c).
//!
//! The sensors are off until asked for (`SETTING_IMU_MODE`): Steam turns them on when a layout uses the gyro and leaves
//! them off otherwise, which is why the same node reads zeros under Steam Input. One feature report turns them on, and
//! the value is put back when the reader stops, where this reader still owns it.
//!
//! The device is behind [`Hid`] ([`Sys`]: `/sys/class/hidraw` and its `/dev/hidraw*` nodes), so the reader runs on a
//! canned report stream in its tests.

/// The state report Steam's controller streams: 64 bytes, message type 9 (`ID_CONTROLLER_DECK_STATE`), version 1.
pub const REPORT_BYTES: usize = 64;
const MSG_DECK_STATE: u8 = 9;
const MSG_VERSION: u16 = 1;
/// `SETTING_IMU_MODE` (Valve's settings list, append-only).
const SETTING_IMU: u8 = 48;
/// `SETTING_GYRO_MODE_SEND_RAW_ACCEL | _SEND_RAW_GYRO`.
const RAW_ACCEL_GYRO: u16 = 0x18;
const ID_SET_SETTINGS_VALUES: u8 = 0x87;
const ID_GET_SETTINGS_VALUES: u8 = 0x89;
/// A feature report's bytes: the report number (0), then the body.
pub const FEATURE_BYTES: usize = REPORT_BYTES + 1;

const G: f32 = 9.80665;

/// One report as SDL would hand its sensors over: the accelerometer (m/s²) then the gyroscope (rad/s), in SDL's frame
/// (+X right, +Y out of the face buttons, +Z toward the player), which host/hos_motion.h takes. `None` for anything else
/// (another device's report, a short read, a version the fields are not known in).
#[must_use]
pub fn parse(pkt: &[u8]) -> Option<[f32; 6]> {
    if pkt.len() < REPORT_BYTES || u16::from_le_bytes([pkt[0], pkt[1]]) != MSG_VERSION {
        return None;
    }
    if pkt[2] != MSG_DECK_STATE || usize::from(pkt[3]) != REPORT_BYTES {
        return None;
    }
    let s = |i: usize| f32::from(i16::from_le_bytes([pkt[i], pkt[i + 1]]));
    let (ax, ay, az, gx, gy, gz) = (s(24), s(26), s(28), s(30), s(32), s(34));
    let a = 2.0 * G / 32768.0;
    let r = 2000.0 * std::f32::consts::PI / 180.0 / 32768.0;
    Some([ax * a, az * a, -ay * a, gx * r, gz * r, -gy * r])
}

/// A read's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// This many bytes.
    Got(usize),
    /// Nothing waiting now.
    Empty,
    /// The node is gone or failed.
    Gone,
}

/// The Valve controller's hidraw nodes, as the reader uses them.
pub trait Hid {
    /// An open node's handle.
    type Fd: Copy;
    /// The Valve nodes there now (`/dev/hidrawN`, the mouse and keyboard interfaces among them), at most eight.
    fn nodes(&self) -> Vec<String>;
    /// `node` opened without waiting, for writing too where it may be: the handle and whether it is writable.
    fn open(&self, node: &str) -> Option<(Self::Fd, bool)>;
    /// One report into `buf`, without waiting.
    fn read(&self, fd: Self::Fd, buf: &mut [u8]) -> Read;
    /// A feature report sent (`HIDIOCSFEATURE`): whether the device took it.
    fn set_feature(&self, fd: Self::Fd, buf: &[u8; FEATURE_BYTES]) -> bool;
    /// A feature report read (`HIDIOCGFEATURE`) into `buf`: its bytes.
    fn get_feature(&self, fd: Self::Fd, buf: &mut [u8; FEATURE_BYTES]) -> Option<usize>;
    /// Closed.
    fn close(&self, fd: Self::Fd);
}

/// A report counts as a reading for this long after its last nonzero sample.
const LIVE_MS: u64 = 3000;

/// The reader: the node it holds, the setting it wrote and what it found, the newest reading.
pub struct Reader<H: Hid> {
    hid: H,
    fd: Option<(H::Fd, bool)>,
    /// What this reader set `SETTING_IMU_MODE` to, and what it was found at.
    set: Option<u16>,
    saved: Option<u16>,
    said: bool,
    last_ms: u64,
    live_ms: Option<u64>,
    set_ms: Option<u64>,
    scan_ms: Option<u64>,
    probe_ms: u64,
    probe: Option<(H::Fd, bool, u64)>,
    candidates: Vec<String>,
    next: usize,
    held: [f32; 6],
    /// The newest poll's clock: one before it is a new clock (another run's), every timer then started again.
    seen_ms: u64,
}

impl<H: Hid> Reader<H> {
    /// A reader over `hid`, holding nothing.
    pub fn new(hid: H) -> Self {
        Self {
            hid,
            fd: None,
            set: None,
            saved: None,
            said: false,
            last_ms: 0,
            live_ms: None,
            set_ms: None,
            scan_ms: None,
            probe_ms: 0,
            probe: None,
            candidates: Vec::new(),
            next: 0,
            held: [0.0; 6],
            seen_ms: 0,
        }
    }

    /// Every timer as a new reader's, the device closed first, and no probe before `probe_ms`.
    fn restart(&mut self, probe_ms: u64) {
        self.close();
        (self.said, self.last_ms, self.live_ms, self.set_ms, self.scan_ms) = (false, 0, None, None, None);
        (self.probe_ms, self.next) = (probe_ms, 0);
        self.candidates.clear();
    }

    /// Whether a report with a nonzero sample came in the last [`LIVE_MS`]: a pad lying still sends the same gravity
    /// again and again, and six zero fields are the sensors off.
    fn present(&self, now_ms: u64) -> bool {
        self.fd.is_some() && self.live_ms.is_some_and(|l| now_ms.saturating_sub(l) < LIVE_MS)
    }

    /// The Valve nodes again, at most every 2 s.
    fn scan(&mut self, now_ms: u64) {
        if self.scan_ms.is_some_and(|s| now_ms.saturating_sub(s) < 2000) {
            return;
        }
        self.scan_ms = Some(now_ms);
        self.candidates = self.hid.nodes().into_iter().take(8).collect();
        self.next = 0;
    }

    /// A candidate held for up to 100 ms, read once a poll without waiting: a new queue may be empty until the next
    /// report, and the other interfaces send other reports or none.
    fn probe(&mut self, now_ms: u64) {
        if self.probe.is_none() {
            if now_ms < self.probe_ms {
                return;
            }
            self.scan(now_ms);
            if self.candidates.is_empty() {
                return;
            }
            if self.next >= self.candidates.len() {
                self.next = 0;
            }
            let node = self.candidates[self.next].clone();
            self.next += 1;
            self.probe_ms = now_ms + 100;
            let Some((fd, w)) = self.hid.open(&node) else { return };
            self.probe = Some((fd, w, self.probe_ms));
        }
        let Some((fd, w, until)) = self.probe else { return };
        let mut pkt = [0u8; REPORT_BYTES];
        match self.hid.read(fd, &mut pkt) {
            Read::Got(n) if n == REPORT_BYTES && parse(&pkt).is_some() => {
                self.probe = None;
                self.fd = Some((fd, w));
                (self.saved, self.set, self.set_ms, self.live_ms, self.said) = (None, None, None, None, false);
                self.last_ms = now_ms;
                self.held = parse(&pkt).unwrap_or_default();
            }
            r => {
                if now_ms >= until || matches!(r, Read::Gone | Read::Got(0)) {
                    self.hid.close(fd);
                    self.probe = None;
                }
            }
        }
    }

    /// `{0, type, 3, SETTING_IMU, value}`: whether the device took it.
    fn send(&self, fd: H::Fd, ty: u8, value: u16) -> bool {
        let mut b = [0u8; FEATURE_BYTES];
        b[1] = ty;
        b[2] = 3;
        b[3] = SETTING_IMU;
        b[4..6].copy_from_slice(&value.to_le_bytes());
        self.hid.set_feature(fd, &b)
    }

    /// What `SETTING_IMU_MODE` is now: `None` when the device would not say (a value is taken only when it is the
    /// setting asked for).
    fn read_setting(&self, fd: H::Fd) -> Option<u16> {
        if !self.send(fd, ID_GET_SETTINGS_VALUES, 0) {
            return None;
        }
        let mut b = [0u8; FEATURE_BYTES];
        let n = self.hid.get_feature(fd, &mut b)?;
        let h = usize::from(b[0] == 0); // (hidraw may give the unnumbered report's zero first)
        if n < h + 2 || n > FEATURE_BYTES || b[h] != ID_GET_SETTINGS_VALUES {
            return None;
        }
        let bytes = usize::from(b[h + 1]);
        if bytes % 3 != 0 || bytes + h + 2 > n {
            return None;
        }
        b[h + 2..h + 2 + bytes]
            .as_chunks::<3>()
            .0
            .iter()
            .find(|s| s[0] == SETTING_IMU)
            .map(|s| u16::from_le_bytes([s[1], s[2]]))
    }

    fn close(&mut self) {
        if let Some((fd, _, _)) = self.probe.take() {
            self.hid.close(fd);
        }
        let Some((fd, writable)) = self.fd.take() else { return };
        // (put back only where this reader still owns the setting: Steam changes it when its layout turns the gyro on
        // or off, and a later owner's value is left; nothing written when the value found could not be read)
        if writable
            && let (Some(set), Some(saved)) = (self.set, self.saved)
            && self.read_setting(fd) == Some(set)
        {
            self.send(fd, ID_SET_SETTINGS_VALUES, saved);
        }
        self.hid.close(fd);
        (self.set, self.saved, self.live_ms) = (None, None, None);
    }

    /// The reading at `now_ms` (the pads' poll clock): the accelerometer then the gyroscope, `None` when there is none
    /// (no device, no report yet, the sensors off). Between reports the newest again, as SDL's sensor reads give it
    /// (the game's filter takes a repeat for no reading). The sensors are turned on the first time a reading is
    /// wanted and again if the stream goes dead, only where their setting could be read first. Never waits.
    pub fn poll(&mut self, now_ms: u64) -> Option<[f32; 6]> {
        // (a clock behind the last poll's: another run's, which starts again from its own start)
        if now_ms < self.seen_ms {
            self.restart(0);
        }
        self.seen_ms = now_ms;
        if self.fd.is_none() {
            self.probe(now_ms);
        }
        let (fd, writable) = self.fd?;
        if writable && !self.present(now_ms) && self.set_ms.is_none_or(|t| now_ms.saturating_sub(t) >= 3000) {
            self.set_ms = Some(now_ms);
            match self.read_setting(fd) {
                Some(current) => {
                    if Some(current) != self.set {
                        (self.set, self.saved) = (None, None);
                    }
                    let on = current | RAW_ACCEL_GYRO;
                    if on != current && self.send(fd, ID_SET_SETTINGS_VALUES, on) {
                        (self.saved, self.set) = (Some(current), Some(on));
                    }
                }
                None if !self.said => {
                    self.said = true;
                    tracing::info!("pads: the Steam Deck's IMU mode cannot be read; left as it is, asked again later");
                }
                None => {}
            }
        }
        let mut got = None;
        let mut pkt = [0u8; REPORT_BYTES];
        for _ in 0..64 {
            match self.hid.read(fd, &mut pkt) {
                Read::Got(n) if n == REPORT_BYTES => got = parse(&pkt).or(got),
                Read::Got(0) | Read::Empty | Read::Gone => break,
                Read::Got(_) => {}
            }
        }
        if let Some(m) = got {
            self.held = m;
            self.last_ms = now_ms;
            if m.iter().any(|v| *v != 0.0) {
                self.live_ms = Some(now_ms);
            }
        }
        // (no report for a while: the node or Steam's hold on it changed; it is opened again a second later)
        if now_ms.saturating_sub(self.last_ms) > 3000 {
            self.close();
            self.probe_ms = now_ms + 1000;
            return None;
        }
        self.present(now_ms).then_some(self.held)
    }

    /// The sensors' setting put back as it was found and the device closed: the game no longer asks (its Motion
    /// controls off, a pad of its own with sensors), or the session ends. No probe for a second after it (a game that
    /// asks and stops every other poll makes the builder write the setting once a second at most).
    pub fn stop(&mut self) {
        if self.fd.is_none() && self.probe.is_none() {
            return;
        }
        self.restart(self.seen_ms + 1000);
    }
}

impl<H: Hid> Drop for Reader<H> {
    fn drop(&mut self) {
        self.close();
    }
}

/// Whether a HID device's uevent text says it is Valve's (`HID_ID=<bus>:000028DE:<product>`).
#[must_use]
pub fn hid_id_valve(uevent: &str) -> bool {
    uevent
        .lines()
        .filter_map(|l| l.strip_prefix("HID_ID="))
        .any(|id| id.split(':').nth(1).is_some_and(|v| u32::from_str_radix(v, 16) == Ok(0x28de)))
}

/// The system's hidraw nodes (`/sys/class/hidraw`, `/dev/hidraw*`).
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Default)]
pub struct Sys;

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
impl Hid for Sys {
    type Fd = i32;

    fn nodes(&self) -> Vec<String> {
        let Ok(rd) = std::fs::read_dir("/sys/class/hidraw") else { return Vec::new() };
        let mut v: Vec<String> = rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("hidraw"))
            .filter(|n| {
                std::fs::read_to_string(format!("/sys/class/hidraw/{n}/device/uevent")).is_ok_and(|t| hid_id_valve(&t))
            })
            .map(|n| format!("/dev/{n}"))
            .collect();
        v.sort();
        v.truncate(8);
        v
    }

    fn open(&self, node: &str) -> Option<(i32, bool)> {
        let c = std::ffi::CString::new(node).ok()?;
        for (flags, w) in [(libc::O_RDWR, true), (libc::O_RDONLY, false)] {
            // SAFETY: a NUL-ended path; the descriptor is this reader's, closed by close().
            let fd = unsafe { libc::open(c.as_ptr(), flags | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            if fd >= 0 {
                return Some((fd, w));
            }
        }
        None
    }

    fn read(&self, fd: i32, buf: &mut [u8]) -> Read {
        // SAFETY: buf is writable for its length.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Read::Got(n as usize);
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::EAGAIN | libc::EINTR) => Read::Empty,
            _ => Read::Gone,
        }
    }

    fn set_feature(&self, fd: i32, buf: &[u8; FEATURE_BYTES]) -> bool {
        let mut b = *buf;
        // SAFETY: HIDIOCSFEATURE(65) on a hidraw descriptor, the buffer of that size.
        unsafe { libc::ioctl(fd, ioc(0x06), b.as_mut_ptr()) >= 0 }
    }

    fn get_feature(&self, fd: i32, buf: &mut [u8; FEATURE_BYTES]) -> Option<usize> {
        // SAFETY: HIDIOCGFEATURE(65) on a hidraw descriptor, the buffer of that size.
        let n = unsafe { libc::ioctl(fd, ioc(0x07), buf.as_mut_ptr()) };
        usize::try_from(n).ok()
    }

    fn close(&self, fd: i32) {
        // SAFETY: a descriptor this reader opened, closed once.
        unsafe { libc::close(fd) };
    }
}

/// `_IOWR('H', nr, FEATURE_BYTES)`: hidraw's feature report ioctls (linux/hidraw.h's, which SteamOS keeps out of
/// /usr/include).
#[cfg(target_os = "linux")]
fn ioc(nr: u64) -> libc::Ioctl {
    ((3u64 << 30) | ((FEATURE_BYTES as u64 & 0x3fff) << 16) | (u64::from(b'H') << 8) | nr) as libc::Ioctl
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A Deck state report with the six sensor fields given (raw).
    fn report(raw: [i16; 6]) -> [u8; REPORT_BYTES] {
        let mut p = [0u8; REPORT_BYTES];
        p[0] = 1;
        p[2] = MSG_DECK_STATE;
        p[3] = REPORT_BYTES as u8;
        for (k, v) in raw.iter().enumerate() {
            p[24 + 2 * k..26 + 2 * k].copy_from_slice(&v.to_le_bytes());
        }
        p
    }

    #[test]
    fn a_report_in_sdl_s_frame_and_units() {
        let m = parse(&report([16384, 0, 0, 0, 0, 0])).unwrap();
        assert!((m[0] - G).abs() < 1e-3 && m[1] == 0.0 && m[2] == 0.0, "half scale is 1 g on +X");
        let m = parse(&report([0, 16384, 0, 0, 0, 0])).unwrap();
        assert!((m[2] + G).abs() < 1e-3, "the Deck's +Y is SDL's -Z");
        let m = parse(&report([0, 0, 16384, 0, 0, 0])).unwrap();
        assert!((m[1] - G).abs() < 1e-3, "the Deck's +Z is SDL's +Y");
        let m = parse(&report([0, 0, 0, 32767, 0, 0])).unwrap();
        assert!((m[3] - 2000.0f32.to_radians()).abs() < 1e-2, "full scale is 2000 degrees a second");
        let m = parse(&report([0, 0, 0, 0, 100, 200])).unwrap();
        assert!(
            m[4] > 0.0 && m[5] < 0.0 && (m[4] + 2.0 * m[5]).abs() < 1e-6,
            "the Deck's +Z is SDL's +Y, its +Y SDL's -Z"
        );
        let mut bad = report([1; 6]);
        bad[2] = 1;
        assert!(parse(&bad).is_none(), "another report type");
        let mut bad = report([1; 6]);
        bad[3] = 63;
        assert!(parse(&bad).is_none(), "another length");
        let mut bad = report([1; 6]);
        bad[0] = 2;
        assert!(parse(&bad).is_none(), "another version");
        assert!(parse(&report([1; 6])[..63]).is_none() && parse(&[]).is_none(), "short");
    }

    /// A Deck that streams what the test queues and keeps the IMU setting.
    #[derive(Default)]
    struct Fake {
        queue: RefCell<std::collections::VecDeque<[u8; REPORT_BYTES]>>,
        /// A feature reply of the test's in place of the setting's, and how many were asked.
        reply: RefCell<Option<Vec<u8>>>,
        gets: RefCell<u32>,
        mode: RefCell<u16>,
        writes: RefCell<u32>,
        unreadable: RefCell<bool>,
        opens: RefCell<u32>,
        closes: RefCell<u32>,
    }

    impl Hid for &Fake {
        type Fd = i32;
        fn nodes(&self) -> Vec<String> {
            vec!["/dev/hidraw2".into()]
        }
        fn open(&self, _: &str) -> Option<(i32, bool)> {
            *self.opens.borrow_mut() += 1;
            Some((7, true))
        }
        fn read(&self, _: i32, buf: &mut [u8]) -> Read {
            match self.queue.borrow_mut().pop_front() {
                Some(p) => {
                    buf[..REPORT_BYTES].copy_from_slice(&p);
                    Read::Got(REPORT_BYTES)
                }
                None => Read::Empty,
            }
        }
        fn set_feature(&self, _: i32, b: &[u8; FEATURE_BYTES]) -> bool {
            if b[1] == ID_SET_SETTINGS_VALUES && b[3] == SETTING_IMU {
                *self.mode.borrow_mut() = u16::from_le_bytes([b[4], b[5]]);
                *self.writes.borrow_mut() += 1;
            }
            true
        }
        fn get_feature(&self, _: i32, b: &mut [u8; FEATURE_BYTES]) -> Option<usize> {
            *self.gets.borrow_mut() += 1;
            if let Some(r) = self.reply.borrow().as_ref() {
                b[..r.len()].copy_from_slice(r);
                return Some(r.len());
            }
            if *self.unreadable.borrow() {
                return None;
            }
            let m = self.mode.borrow().to_le_bytes();
            b[..6].copy_from_slice(&[0, ID_GET_SETTINGS_VALUES, 3, SETTING_IMU, m[0], m[1]]);
            Some(FEATURE_BYTES)
        }
        fn close(&self, _: i32) {
            *self.closes.borrow_mut() += 1;
        }
    }

    #[test]
    fn the_reader_on_a_report_stream() {
        let f = Fake::default();
        *f.mode.borrow_mut() = 0x100;
        let mut r = Reader::new(&f);
        let still = report([16384, 0, 0, 0, 0, 0]);
        let zeros = report([0; 6]);
        // (found by its first report, then its sensors turned on, the bits already there kept)
        f.queue.borrow_mut().push_back(zeros);
        assert_eq!(r.poll(1000), None, "found, the sensors still off");
        assert_eq!((*f.writes.borrow(), *f.mode.borrow()), (1, 0x118), "turned on, the other bits kept");
        f.queue.borrow_mut().push_back(still);
        let m = r.poll(1004).expect("a reading");
        assert!((m[0] - G).abs() < 1e-3);
        assert_eq!(r.poll(1005), Some(m), "no new report: the newest again");
        // (a pad lying still: the same nonzero sample, a reading all along, no write)
        for t in 0..900u64 {
            f.queue.borrow_mut().push_back(still);
            assert!(r.poll(1010 + 4 * t).is_some());
        }
        assert_eq!(*f.writes.borrow(), 1);
        // (its sensors off: six zeros, no reading once the window has passed, and the setting asked about again)
        *f.mode.borrow_mut() = 0x100;
        for t in 0..1200u64 {
            f.queue.borrow_mut().push_back(zeros);
            r.poll(5000 + 4 * t);
        }
        assert_eq!(r.poll(9800), None);
        assert!(*f.writes.borrow() >= 2, "turned on again");
        // (stopped: the setting it wrote put back as found)
        r.stop();
        assert_eq!(*f.mode.borrow(), 0x100, "put back");
        assert_eq!(*f.closes.borrow(), 1);
    }

    #[test]
    fn a_setting_another_changed_is_left_and_one_unreadable_never_written() {
        let f = Fake::default();
        let mut r = Reader::new(&f);
        f.queue.borrow_mut().push_back(report([0; 6]));
        r.poll(1000);
        assert_eq!(*f.mode.borrow(), 0x18);
        *f.mode.borrow_mut() = 0x20; // (Steam's layout changed it)
        let w = *f.writes.borrow();
        r.stop();
        assert_eq!((*f.mode.borrow(), *f.writes.borrow()), (0x20, w), "not ours any more: left");
        let f = Fake::default();
        *f.unreadable.borrow_mut() = true;
        let mut r = Reader::new(&f);
        f.queue.borrow_mut().push_back(report([0; 6]));
        r.poll(1000);
        r.stop();
        assert_eq!(*f.writes.borrow(), 0, "a setting that could not be read is never written");
    }

    #[test]
    fn a_node_that_stops_is_opened_again_and_other_reports_are_not_the_deck() {
        let f = Fake::default();
        let mut r = Reader::new(&f);
        let mut other = report([1; 6]);
        other[2] = 1;
        f.queue.borrow_mut().push_back(other);
        assert_eq!(r.poll(1000), None, "another interface's report");
        assert!(r.fd.is_none());
        f.queue.borrow_mut().push_back(report([100; 6]));
        r.poll(1200);
        assert!(r.fd.is_some(), "the next try takes the Deck's");
        assert_eq!(r.poll(5000), None, "no report for 3 s: closed");
        assert!(r.fd.is_none());
        f.queue.borrow_mut().push_back(report([100; 6]));
        assert_eq!(r.poll(5500), None, "not before a second");
        r.poll(6100);
        assert!(r.fd.is_some(), "opened again");
        assert_eq!(*f.opens.borrow(), 2, "the probe held its node across polls, then once more");
    }

    /// The settings reply's framing (SDL's GetSettingsValues): the setting's value only from a well-formed reply that
    /// names it; one that cannot be read asked again only every 3 s.
    #[test]
    fn the_setting_s_reply_is_taken_only_when_whole() {
        let f = Fake::default();
        let r = Reader::new(&f);
        let ask = |reply: &[u8]| {
            *f.reply.borrow_mut() = Some(reply.to_vec());
            r.read_setting(7)
        };
        let g = ID_GET_SETTINGS_VALUES;
        assert_eq!(ask(&[0, g, 3, SETTING_IMU, 0x18, 0]), Some(0x18), "hidraw's leading zero");
        assert_eq!(ask(&[g, 3, SETTING_IMU, 0x18, 1]), Some(0x118), "no leading zero");
        assert_eq!(ask(&[0, g, 6, 47, 1, 0, SETTING_IMU, 2, 0]), Some(2), "found among others");
        assert_eq!(ask(&[0, g]), None, "too short");
        assert_eq!(ask(&[0, g, 6, SETTING_IMU, 2, 0]), None, "fewer bytes than it says");
        assert_eq!(ask(&[0, g, 4, SETTING_IMU, 2, 0, 0]), None, "a byte count not a multiple of 3");
        assert_eq!(ask(&[0, g, 3, 47, 2, 0]), None, "another setting alone");
        assert_eq!(ask(&[0, g + 1, 3, SETTING_IMU, 2, 0]), None, "another reply");
        assert_eq!(SETTING_IMU, 48);
        // (unreadable: asked once, then not again before 3 s)
        let f = Fake::default();
        *f.unreadable.borrow_mut() = true;
        let mut r = Reader::new(&f);
        for t in 0..700u64 {
            f.queue.borrow_mut().push_back(report([0; 6]));
            r.poll(1000 + 4 * t);
        }
        assert_eq!(*f.gets.borrow(), 1, "asked only once in 2.8 s");
        f.queue.borrow_mut().push_back(report([0; 6]));
        r.poll(4001);
        assert_eq!(*f.gets.borrow(), 2, "again after 3 s");
    }

    /// One reader a builder's life, each run's poll clock its own: a run after one that ran long probes at once, and a
    /// game that asks and stops at once is not let make the builder write the setting every other poll.
    #[test]
    fn a_new_run_s_clock_and_a_reader_stopped_at_once() {
        let f = Fake::default();
        let mut r = Reader::new(&f);
        // (two reports: the probe's, then the poll's reading)
        f.queue.borrow_mut().extend([report([100; 6]), report([100; 6])]);
        assert!(r.poll(100_000).is_some());
        r.stop();
        assert_eq!(*f.opens.borrow(), 1);
        f.queue.borrow_mut().extend([report([100; 6]), report([100; 6])]);
        assert!(r.poll(10).is_some(), "the next run's first poll, its clock at 10: a probe at once");
        assert_eq!(*f.opens.borrow(), 2);
        // (asked and stopped every poll: a probe, and the setting written, once a second at most)
        let f = Fake::default();
        let mut r = Reader::new(&f);
        for t in 0..1000u64 {
            f.queue.borrow_mut().push_back(report([0; 6]));
            r.poll(1000 + 4 * t);
            r.stop();
        }
        assert!(
            *f.opens.borrow() <= 5 && *f.writes.borrow() <= 10,
            "{} opens, {} writes in 4 s",
            f.opens.borrow(),
            f.writes.borrow()
        );
        assert!(*f.opens.borrow() >= 3, "still read when asked");
    }

    #[test]
    fn only_valve_s_hidraw_nodes() {
        assert!(hid_id_valve("DRIVER=hid-steam\nHID_ID=0003:000028DE:00001205\nHID_NAME=Valve"));
        assert!(!hid_id_valve("HID_ID=0005:0000057E:00002009\n"));
        assert!(!hid_id_valve("HID_NAME=x\n"));
    }
}
