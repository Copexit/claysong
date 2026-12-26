//! The Console Switch 2 Pro Controller over USB, read by the builder (Windows), as the game's other pads are
//! ([`crate::pads`]).
//!
//! Windows gives this controller no driver a program can use: it is a HID device that reports nothing until it is told
//! to start, over a second, vendor-specific interface (bulk endpoints; Windows binds WinUSB to it by the controller's own
//! descriptors). SDL's driver for it needs libusb, which the SDL Claysong ships is built without. So the builder opens
//! the vendor interface with WinUSB, starts the controller and reads its calibration (commands as the community has
//! documented them: github.com/ndeadly/switch2_controller_research, and SDL's driver), reads its reports from the HID
//! interface, and gives it to its own SDL3 as a virtual gamepad with a gyroscope and an accelerometer: the builder's
//! pad list then has it as any pad, its snapshot carries it to the game, the game's rumble commands reach it through
//! SDL ([`Rumble`] plays them on the controller), and its Motion controls read its sensors.
//!
//! The bulk interface stays open for the controller's NFC reader: the game's reader (host/nn_nfp.c) asks its commands
//! over the pads connection, the reader's own read-only ones alone ([`reader_command`]), each answered off the pads'
//! thread ([`Asker`], [`ask`]) so the polls never wait on the controller: nothing is ever written to a tag, nor anything
//! else sent to the controller from the game.
//!
//! Windows only, and USB only: over Bluetooth the controller speaks a pairing and a symlink of Console's own; on Linux
//! the kernel and SDL have its driver. `HOS_SWITCH2=0` (the game's switches) turns it off, so a bridge program can have
//! the controller; `HOS_SWITCH2_RUMBLE_TEST=1` (a test's) logs how far the controller's own accelerometer moved at rest
//! and in 0.8 s of rumble.
//!
//! This module's core is the controller's protocol, tested on canned bytes: the commands, the calibration, a report
//! made the pad's state, the rumble's reports and its fallback, the reader's commands let through. Its device is the
//! Windows part ([`os`]).

use crate::files_rules::result;

/// Console's USB vendor id.
pub const VID: u16 = 0x057e;
/// The Switch 2 Pro Controller's product id.
pub const PID_PRO: u16 = 0x2069;
/// The pads connection's message type of a reader command (builder_connection's slots.rs `SWITCH2`).
pub const T_SWITCH2: u16 = crate::frame::SWITCH2;

/// SDL's gamepad buttons the virtual pad has, in SDL's order.
#[allow(missing_docs)]
pub mod button {
    pub const SOUTH: usize = 0;
    pub const EAST: usize = 1;
    pub const WEST: usize = 2;
    pub const NORTH: usize = 3;
    pub const BACK: usize = 4;
    pub const GUIDE: usize = 5;
    pub const START: usize = 6;
    pub const LSTICK: usize = 7;
    pub const RSTICK: usize = 8;
    pub const LSHOULDER: usize = 9;
    pub const RSHOULDER: usize = 10;
    pub const UP: usize = 11;
    pub const DOWN: usize = 12;
    pub const LEFT: usize = 13;
    pub const RIGHT: usize = 14;
    pub const MISC1: usize = 15;
    pub const RPADDLE1: usize = 16;
    pub const LPADDLE1: usize = 17;
    /// How many.
    pub const COUNT: usize = 18;
}
/// SDL's gamepad axes, in SDL's order: the sticks, then the triggers.
pub const AXES: usize = 6;

/// A stick axis's calibration: its rest and its reach either way, in the report's 12-bit units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    /// At rest.
    pub neutral: f32,
    /// The reach above.
    pub max: f32,
    /// The reach below.
    pub min: f32,
}

impl Default for Axis {
    fn default() -> Self {
        Self { neutral: 2048.0, max: 1500.0, min: 1500.0 }
    }
}

impl Axis {
    /// A raw value as SDL's axis (`invert`: up is negative in SDL).
    #[must_use]
    pub fn value(&self, raw: f32, invert: bool) -> i16 {
        let v = raw - self.neutral;
        let reach = if v < 0.0 { self.min } else { self.max };
        let v = v / if reach > 1.0 { reach } else { 1500.0 };
        let n = (v * 32767.0) as i32;
        let n = n.clamp(-32767, 32767);
        (if invert { -n } else { n }) as i16
    }
}

/// The controller's calibration: the sticks' and the gyroscope's rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Calibration {
    /// The left stick's x and y, the right's.
    pub lx: Axis,
    #[allow(missing_docs)]
    pub ly: Axis,
    #[allow(missing_docs)]
    pub rx: Axis,
    #[allow(missing_docs)]
    pub ry: Axis,
    /// The gyroscope's rest, subtracted from its readings.
    pub gyro_bias: [f32; 3],
}

/// Nine bytes of a stick's calibration (neutral, max, min, 12 bits each, x and y): its two axes.
#[must_use]
pub fn stick_calibration(d: &[u8]) -> (Axis, Axis) {
    let lo = |a: usize| f32::from(u16::from(d[a]) | (u16::from(d[a + 1] & 0x0f) << 8));
    let hi = |a: usize| f32::from(u16::from(d[a] >> 4) | (u16::from(d[a + 1]) << 4));
    (Axis { neutral: lo(0), max: lo(3), min: lo(6) }, Axis { neutral: hi(1), max: hi(4), min: hi(7) })
}

/// Why a command got no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// None in the pipe's half second (a command that is not answered is no failure of the controller's).
    Timeout,
    /// It could not be sent, or read.
    Broken,
}

/// The vendor interface's bulk pipes.
pub trait Pipe {
    /// `out` written whole.
    fn write(&self, out: &[u8]) -> bool;
    /// A message read into `buf`: its length.
    fn read(&self, buf: &mut [u8]) -> Result<usize, Fail>;
}

/// A command and its answer into `inp` (its length). An answer left in the pipe by an earlier command whose answer came
/// late is passed over: the answer starts with the command's number and has its subcommand at 3 (read one behind, the
/// sticks' calibration was another block's).
pub fn command(p: &impl Pipe, out: &[u8], inp: &mut [u8]) -> Result<usize, Fail> {
    if out.len() < 4 || !p.write(out) {
        return Err(Fail::Broken);
    }
    for _ in 0..4 {
        let n = p.read(inp)?;
        if n >= 4 && inp[0] == out[0] && inp[3] == out[3] {
            return Ok(n);
        }
    }
    Err(Fail::Timeout)
}

/// The controller's flash block at `address`, 64 bytes (its address comes back at 12).
pub fn read_flash(p: &impl Pipe, address: u32) -> Option<[u8; 0x40]> {
    let mut cmd = [0x02, 0x91, 0x00, 0x01, 0x00, 0x08, 0x00, 0x00, 0x40, 0x7e, 0x00, 0x00, 0, 0, 0, 0];
    cmd[12..16].copy_from_slice(&address.to_le_bytes());
    let mut reply = [0u8; 0x50];
    let n = command(p, &cmd, &mut reply).ok()?;
    (n >= 0x50 && reply[12..16] == address.to_le_bytes()).then(|| reply[0x10..0x50].try_into().unwrap_or([0; 0x40]))
}

/// The factory calibration (the sticks', the gyroscope's rest), the player's own stick calibration over it when there
/// is one.
pub fn calibrate(p: &impl Pipe) -> Calibration {
    let mut c = Calibration::default();
    if let Some(b) = read_flash(p, 0x13040) {
        for (k, v) in c.gyro_bias.iter_mut().enumerate() {
            *v = f32::from_le_bytes(b[4 + 4 * k..8 + 4 * k].try_into().unwrap_or_default());
        }
    }
    if let Some(b) = read_flash(p, 0x13080) {
        (c.lx, c.ly) = stick_calibration(&b[0x28..]);
    }
    if let Some(b) = read_flash(p, 0x130c0) {
        (c.rx, c.ry) = stick_calibration(&b[0x28..]);
    }
    if let Some(b) = read_flash(p, 0x1fc040).filter(|b| b[0] == 0xb2 && b[1] == 0xa1) {
        (c.lx, c.ly) = stick_calibration(&b[2..]);
    }
    if let Some(b) = read_flash(p, 0x1fc080).filter(|b| b[0] == 0xb2 && b[1] == 0xa1) {
        (c.rx, c.ry) = stick_calibration(&b[2..]);
    }
    c
}

/// Started: the features its reports carry (buttons, sticks, the motion sensor), rumble, the report's format, then
/// output; the first player's light.
pub const START: [&[u8]; 10] = [
    &[0x07, 0x91, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
    &[0x0c, 0x91, 0x00, 0x02, 0x00, 0x04, 0x00, 0x00, 0x27, 0x00, 0x00, 0x00],
    &[0x11, 0x91, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
    &[
        0x0a, 0x91, 0x00, 0x08, 0x00, 0x14, 0x00, 0x00, 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x35,
        0x00, 0x46, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ],
    &[0x0c, 0x91, 0x00, 0x04, 0x00, 0x04, 0x00, 0x00, 0x27, 0x00, 0x00, 0x00],
    &[0x01, 0x91, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x00],
    &[0x01, 0x91, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00],
    &[0x03, 0x91, 0x00, 0x0a, 0x00, 0x04, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00],
    &[0x03, 0x91, 0x00, 0x0d, 0x00, 0x08, 0x00, 0x00, 0x01, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
    &[0x09, 0x91, 0x00, 0x07, 0x00, 0x08, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
];

/// The controller started ([`START`]): whether every command could be sent (one not answered in time is no failure).
pub fn start_controller(p: &impl Pipe) -> bool {
    let mut back = [0u8; 0x40];
    START.iter().all(|c| !matches!(command(p, c, &mut back), Err(Fail::Broken)))
}

/// The pad's state from one input report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// SDL's buttons ([`button`]).
    pub buttons: [bool; button::COUNT],
    /// SDL's axes: the sticks (up negative), then the triggers (-32768 let go, 32767 pressed).
    pub axes: [i16; AXES],
    /// The accelerometer (m/s², SDL's gamepad axes) and the gyroscope (rad/s), when the report has them.
    pub motion: Option<([f32; 3], [f32; 3])>,
}

/// One input report (`d[0]` its ID) made the pad's state: the buttons at 5 to 8, the sticks at 11 (12 bits an axis),
/// the motion sensor at 0x31. `None` when it is too short.
#[must_use]
pub fn report(c: &Calibration, d: &[u8]) -> Option<State> {
    use button as b;
    if d.len() < 17 {
        return None;
    }
    let mut s = State::default();
    let bits = [
        (5, 0x01, b::WEST),
        (5, 0x02, b::NORTH),
        (5, 0x04, b::SOUTH),
        (5, 0x08, b::EAST),
        (5, 0x40, b::RSHOULDER),
        (6, 0x01, b::BACK),
        (6, 0x02, b::START),
        (6, 0x04, b::RSTICK),
        (6, 0x08, b::LSTICK),
        (6, 0x10, b::GUIDE),
        (6, 0x20, b::MISC1),
        (7, 0x01, b::DOWN),
        (7, 0x02, b::UP),
        (7, 0x04, b::RIGHT),
        (7, 0x08, b::LEFT),
        (7, 0x40, b::LSHOULDER),
        (8, 0x01, b::RPADDLE1),
        (8, 0x02, b::LPADDLE1),
    ];
    for (at, mask, button) in bits {
        s.buttons[button] = d[at] & mask != 0;
    }
    let trigger = |on: bool| if on { 32767 } else { -32768 };
    let lo = |a: usize| f32::from(u16::from(d[a]) | (u16::from(d[a + 1] & 0x0f) << 8));
    let hi = |a: usize| f32::from(u16::from(d[a] >> 4) | (u16::from(d[a + 1]) << 4));
    s.axes = [
        c.lx.value(lo(11), false),
        c.ly.value(hi(12), true),
        c.rx.value(lo(14), false),
        c.ry.value(hi(15), true),
        trigger(d[7] & 0x80 != 0),
        trigger(d[5] & 0x80 != 0),
    ];
    if d.len() >= 0x3d {
        // (the sensor's axes to SDL's gamepad axes, and its units: m/s² at 8 g full scale, rad/s at 2000 deg/s)
        let s16 = |o: usize| f32::from(i16::from_le_bytes([d[o], d[o + 1]]));
        let a = 9.806_65 * 8.0 / 32767.0;
        let g = 34.8 / 32767.0;
        let accel = [s16(0x31) * a, s16(0x35) * a, s16(0x33) * -a];
        let gyro = [s16(0x37) * g - c.gyro_bias[0], s16(0x3b) * g - c.gyro_bias[2], s16(0x39) * -g + c.gyro_bias[1]];
        s.motion = Some((accel, gyro));
    }
    Some(s)
}

/// The accelerometer's raw x of a report (the rumble test's), `None` when it has none.
#[must_use]
pub fn accel_x(d: &[u8]) -> Option<i32> {
    (d.len() >= 0x33).then(|| i32::from(i16::from_le_bytes([d[0x31], d[0x32]])))
}

/// `HOS_SWITCH2_RUMBLE_TEST=1`: a second at rest, a second of rumble, and how much the controller's own accelerometer
/// moved in each.
#[derive(Debug, Default)]
pub struct RumbleTest {
    step: u8,
    t0: Option<u64>,
    last: i32,
    rest: f64,
    shaken: f64,
}

impl RumbleTest {
    /// A report's accelerometer x at `now_ns`: the rumble to set (`Some((low, high))`) and, at the end, the line for
    /// the log.
    pub fn report(&mut self, now_ns: u64, x: i32) -> (Option<(u16, u16)>, Option<String>) {
        if self.step > 2 {
            return (None, None);
        }
        let t0 = *self.t0.get_or_insert(now_ns);
        if self.step == 0 {
            (self.step, self.last) = (1, x);
        }
        let dt = (now_ns - t0) as f64 / 1e9;
        let moved = f64::from((x - self.last).abs());
        self.last = x;
        if (1.0..2.0).contains(&dt) {
            self.rest += moved;
        }
        if (2.2..3.0).contains(&dt) {
            self.shaken += moved;
        }
        if dt >= 2.0 && self.step == 1 {
            self.step = 2;
            return (Some((0x8000, 0x8000)), None);
        }
        if dt >= 3.0 && self.step == 2 {
            self.step = 3;
            let line = format!(
                "switch2: rumble test: the accelerometer moved {:.0} in a second at rest, {:.0} in 0.8 s of rumble",
                self.rest, self.shaken
            );
            return (Some((0, 0)), Some(line));
        }
        (None, None)
    }
}

/// One rumble frame, 40 bits low first: the low band's frequency (9 bits), a tone bit, its amplitude (10 bits), then
/// the same for the high band.
#[must_use]
pub fn rumble_frame(lf_amp: u32, hf_amp: u32) -> [u8; 5] {
    let v = 0x0e1u64 | (u64::from(lf_amp & 0x3ff) << 10) | (0x1e1u64 << 20) | (u64::from(hf_amp & 0x3ff) << 30);
    let b = v.to_le_bytes();
    [b[0], b[1], b[2], b[3], b[4]]
}

/// The rumble's output report 0x02 on the HID interface (`len` bytes, at most 64): for each of the two motors, a byte
/// 0x50 + a count, then three frames. Wired, the two amplitudes of a motor are kept to 511 together, as the
/// Switch2Connect bridge keeps them, for what a USB port can power. (Laid out so by that bridge's source, and measured
/// with the controller lying still, by its own accelerometer: 5 at rest, 300 to 500 while it plays; SDL's driver packs
/// the fields otherwise, and that did not vibrate.)
#[must_use]
pub fn rumble_report(low: u16, high: u16, count: u8, len: usize) -> Vec<u8> {
    let mut out = [0u8; 64];
    let lf = u32::from(low) * 380 / 0xffff;
    let hf = u32::from(high) * 130 / 0xffff;
    out[0] = 0x02;
    for motor in 0..2 {
        let m = 1 + motor * 16;
        out[m] = 0x50 | (count & 0x0f);
        for f in 0..3 {
            out[m + 1 + f * 5..m + 6 + f * 5].copy_from_slice(&rumble_frame(lf, hf));
        }
    }
    out[..len.min(64)].to_vec()
}

/// What the rumble does next ([`Rumble::tick`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Play {
    /// Nothing.
    Nothing,
    /// This output report written (a 40 ms timeout; [`Rumble::written`] told whether it was taken).
    Report(Vec<u8>),
    /// The controller's own samples played, in order (command 0x0A's subcommand 0x02: 1 a low buzz of about a
    /// second, 3 a soft click, 0 silence).
    Samples(&'static [u8]),
}

/// The rumble, about every 12 ms while it plays and a few times when it stops. A controller can stop taking its
/// reports: the write then stays pending for good (seen for a whole day, in the old driver and in that bridge alike,
/// until the cable was pulled and put back). So a write is given 40 ms and then cancelled, and after three in a row the
/// rumble goes on with what such a controller still plays: its own samples, coarser but felt. Started again (a
/// controller plugged in anew), it is tried with reports again.
#[derive(Debug, Default)]
pub struct Rumble {
    count: u8,
    stops: u8,
    refused: u8,
    stuck: bool,
    playing: bool,
    buzz_until: u64,
    click_at: u64,
}

impl Rumble {
    /// A rumble for a controller just started.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the controller only plays its own samples now.
    #[must_use]
    pub fn stuck(&self) -> bool {
        self.stuck
    }

    /// The next step at `now_ns`, the motors at `low` and `high` (`changed`: a new value since the last tick), the
    /// HID output report's length `len`.
    pub fn tick(&mut self, now_ns: u64, low: u16, high: u16, changed: bool, len: usize) -> Play {
        if changed {
            self.stops = 3; // (a change, and a stop, said a few times over)
        }
        if self.stuck {
            let level = low.max(high);
            if level == 0 {
                if self.playing {
                    (self.playing, self.buzz_until) = (false, 0);
                    return Play::Samples(&[0]);
                }
            } else if level >= 0x2800 {
                if now_ns >= self.buzz_until {
                    (self.buzz_until, self.playing) = (now_ns + 850_000_000, true);
                    return Play::Samples(&[1]);
                }
            } else if now_ns >= self.click_at {
                // (a buzz still playing silenced first, as the old driver did)
                let buzzing = self.playing && self.buzz_until != 0;
                (self.click_at, self.playing, self.buzz_until) = (now_ns + 220_000_000, true, 0);
                return Play::Samples(if buzzing { &[0, 3] } else { &[3] });
            }
            return Play::Nothing;
        }
        if low == 0 && high == 0 {
            if self.stops == 0 {
                return Play::Nothing;
            }
            self.stops -= 1;
        }
        let r = rumble_report(low, high, self.count, len);
        self.count = self.count.wrapping_add(1);
        Play::Report(r)
    }

    /// Whether the last report was taken: the third refused in a row makes the rumble the controller's samples (said
    /// once, `true`).
    pub fn written(&mut self, taken: bool) -> bool {
        if taken {
            self.refused = 0;
            return false;
        }
        self.refused += 1;
        if self.refused >= 3 && !self.stuck {
            self.stuck = true;
            return true;
        }
        false
    }
}

/// Sample `id`'s command (0x0A, subcommand 0x02).
#[must_use]
pub fn sample_command(id: u8) -> [u8; 12] {
    [0x0a, 0x91, 0x01, 0x02, 0x00, 0x04, 0x00, 0x00, id, 0x00, 0x00, 0x00]
}

/// Whether `cmd` is one of the NFC reader's commands the game may ask, as host/nn_nfp.c sends them: command 0x01, its
/// 8-byte header (byte 2 is 1 for 0x15 and 0 otherwise, byte 5 the data's length, bytes 4, 6 and 7 zero), at most 32
/// bytes of data; its subcommand 0x03 start looking, 0x04 stop, 0x05 the state, 0x06 read, or 0x15 what was read. None
/// writes to a tag or to the controller.
#[must_use]
pub fn reader_command(cmd: &[u8]) -> bool {
    cmd.len() >= 8
        && cmd.len() <= 40
        && cmd[0] == 0x01
        && cmd[1] == 0x91
        && matches!(cmd[3], 0x03 | 0x04 | 0x05 | 0x06 | 0x15)
        && cmd[2] == u8::from(cmd[3] == 0x15)
        && cmd[4] == 0
        && cmd[6] == 0
        && cmd[7] == 0
        && usize::from(cmd[5]) == cmd.len() - 8
}

/// A reader command's answer worked out off the pads' thread, so a USB round trip (up to two seconds when the
/// controller does not answer) never holds the pads' polls back. On the pads connection, a [`T_SWITCH2`] request is
/// answered at once ([`Asker::serve`]): one with a command hands it to a worker of the connection's and says `OK`;
/// an empty one asks for that command's answer: `BUSY` while it is worked out, then the answer ([`ask`]'s), once.
pub struct Asker {
    ask: std::sync::Arc<AskFn>,
    to_worker: Option<std::sync::mpsc::Sender<Vec<u8>>>,
    answer: std::sync::Arc<std::sync::Mutex<Answer>>,
}

/// How an [`Asker`] answers a command (as [`ask_now`]).
type AskFn = dyn Fn(&[u8]) -> (i32, Vec<u8>) + Send + Sync;

/// Where the connection's command is.
enum Answer {
    /// None asked (or its answer taken).
    Idle,
    /// Worked out now.
    Pending,
    /// Its answer, not yet taken.
    Done(i32, Vec<u8>),
}

impl Asker {
    /// An asker that answers through `ask` (the builder's: [`ask_now`]).
    pub fn new(ask: impl Fn(&[u8]) -> (i32, Vec<u8>) + Send + Sync + 'static) -> Self {
        Self {
            ask: std::sync::Arc::new(ask),
            to_worker: None,
            answer: std::sync::Arc::new(std::sync::Mutex::new(Answer::Idle)),
        }
    }

    /// A [`T_SWITCH2`] request's reply, at once: with a command, `OK` (handed to the worker), `POLICY` (not the
    /// reader's) or `BUSY` (the last one still worked out); empty, `BUSY` while its answer is worked out, the answer,
    /// or `FAILED` and `[3]` when none was asked.
    pub fn serve(&mut self, p: &[u8]) -> (i32, Vec<u8>) {
        use std::sync::PoisonError;
        let mut a = self.answer.lock().unwrap_or_else(PoisonError::into_inner);
        if p.is_empty() {
            return match std::mem::replace(&mut *a, Answer::Idle) {
                Answer::Idle => (result::FAILED, vec![3]),
                Answer::Pending => {
                    *a = Answer::Pending;
                    (result::BUSY, Vec::new())
                }
                Answer::Done(r, d) => (r, d),
            };
        }
        if !reader_command(p) {
            return (result::POLICY, Vec::new());
        }
        if matches!(*a, Answer::Pending) {
            return (result::BUSY, Vec::new());
        }
        if self.to_worker.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
            let (ask, answer) = (self.ask.clone(), self.answer.clone());
            // (the worker ends with the connection: its sender dropped)
            let spawned = std::thread::Builder::new().name("switch2-reader".into()).spawn(move || {
                for cmd in rx {
                    let (r, d) = ask(&cmd);
                    *answer.lock().unwrap_or_else(PoisonError::into_inner) = Answer::Done(r, d);
                }
            });
            if spawned.is_err() {
                return (result::FAILED, vec![2]);
            }
            self.to_worker = Some(tx);
        }
        *a = Answer::Pending;
        if self.to_worker.as_ref().is_none_or(|t| t.send(p.to_vec()).is_err()) {
            *a = Answer::Idle;
            return (result::FAILED, vec![2]);
        }
        (result::OK, Vec::new())
    }
}

/// The builder's own asker: the controller it holds now ([`ask_now`]).
#[must_use]
pub fn asker() -> Asker {
    Asker::new(ask_now)
}

/// The answer to a reader command the game asked over its pads connection ([`T_SWITCH2`]): `OK` and the controller's
/// answer; `POLICY` a command that is not the reader's; `FAILED` and `[1]` no controller, `[2]` none came.
pub fn ask(p: Option<&impl Pipe>, cmd: &[u8]) -> (i32, Vec<u8>) {
    if !reader_command(cmd) {
        return (result::POLICY, Vec::new());
    }
    let Some(p) = p else { return (result::FAILED, vec![1]) };
    let mut back = [0u8; 256];
    match command(p, cmd, &mut back) {
        Ok(n) => (result::OK, back[..n].to_vec()),
        Err(_) => (result::FAILED, vec![2]),
    }
}

/// The answer to `cmd` from the controller the builder holds now (Windows; elsewhere none).
#[must_use]
pub fn ask_now(cmd: &[u8]) -> (i32, Vec<u8>) {
    #[cfg(windows)]
    return os::ask(cmd);
    #[cfg(not(windows))]
    return ask(None::<&NoPipe>, cmd);
}

/// (No controller: a pipe that is never there.)
#[cfg(not(windows))]
struct NoPipe;
#[cfg(not(windows))]
impl Pipe for NoPipe {
    fn write(&self, _: &[u8]) -> bool {
        false
    }
    fn read(&self, _: &mut [u8]) -> Result<usize, Fail> {
        Err(Fail::Broken)
    }
}

/// Whether the game's switches turn the driver on (`HOS_SWITCH2`, on when unset) and the rumble test
/// (`HOS_SWITCH2_RUMBLE_TEST`), read as every switch is ([`crate::switch`]: set empty is off; a value it does not
/// know, the default).
#[must_use]
pub fn switches(game: &[(String, String)]) -> (bool, bool) {
    let on = |k: &str, default: bool| {
        game.iter().find(|(n, _)| n == k).map_or(default, |(_, v)| crate::switch(v).unwrap_or(default))
    };
    (on("HOS_SWITCH2", true), on("HOS_SWITCH2_RUMBLE_TEST", false))
}

#[cfg(windows)]
pub use os::start as start_driver;

/// The Windows device: the controller found by its two interfaces, the vendor interface over WinUSB, the reports over
/// HID, the virtual pad in the builder's SDL3.
#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use super::{Calibration, Fail, Pipe, Play, Rumble, RumbleTest};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DICS_FLAG_GLOBAL, DIGCF_ALLCLASSES, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, DIREG_DEV, HDEVINFO,
        SP_DEVICE_INTERFACE_DATA, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
        SetupDiGetDeviceInterfaceDetailW, SetupDiOpenDevRegKey,
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::{
        HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetHidGuid, HidD_GetPreparsedData, HidP_GetCaps,
    };
    use windows_sys::Win32::Devices::Usb::{
        PIPE_TRANSFER_TIMEOUT, USB_INTERFACE_DESCRIPTOR, UsbdPipeTypeBulk, WINUSB_INTERFACE_HANDLE,
        WINUSB_PIPE_INFORMATION, WinUsb_FlushPipe, WinUsb_Free, WinUsb_Initialize, WinUsb_QueryInterfaceSettings,
        WinUsb_QueryPipe, WinUsb_ReadPipe, WinUsb_SetPipePolicy, WinUsb_WritePipe,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Registry::{KEY_READ, RegCloseKey, RegQueryValueExW};
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
    use windows_sys::core::GUID;

    /// The controller's vendor interface over WinUSB.
    struct Usb {
        file: HANDLE,
        usb: WINUSB_INTERFACE_HANDLE,
        ep_in: u8,
        ep_out: u8,
        /// (one command and its answer at a time)
        lock: Mutex<()>,
    }
    // SAFETY: WinUSB's handle is used under `lock`, one call at a time; the file handle is only closed on drop.
    unsafe impl Send for Usb {}
    // SAFETY: as above.
    unsafe impl Sync for Usb {}

    impl Drop for Usb {
        fn drop(&mut self) {
            // SAFETY: handles this owns, freed once.
            unsafe {
                WinUsb_Free(self.usb);
                CloseHandle(self.file);
            }
        }
    }

    impl Pipe for Usb {
        fn write(&self, out: &[u8]) -> bool {
            let mut done = 0u32;
            // SAFETY: an open interface; the buffer lives across the (synchronous) call.
            let ok = unsafe {
                WinUsb_WritePipe(self.usb, self.ep_out, out.as_ptr(), out.len() as u32, &mut done, std::ptr::null())
            };
            ok != 0 && done as usize == out.len()
        }
        fn read(&self, buf: &mut [u8]) -> Result<usize, Fail> {
            let mut done = 0u32;
            // SAFETY: as above.
            let ok = unsafe {
                WinUsb_ReadPipe(self.usb, self.ep_in, buf.as_mut_ptr(), buf.len() as u32, &mut done, std::ptr::null())
            };
            if ok != 0 {
                return Ok(done as usize);
            }
            // SAFETY: plain call.
            Err(if unsafe { GetLastError() } == ERROR_SEM_TIMEOUT { Fail::Timeout } else { Fail::Broken })
        }
    }

    /// The controller held now: its vendor interface, for the reader's commands.
    static NOW: Mutex<Option<Arc<Usb>>> = Mutex::new(None);

    /// A reader command from the game ([`super::ask`]) to the controller held now.
    pub fn ask(cmd: &[u8]) -> (i32, Vec<u8>) {
        let usb = NOW.lock().unwrap_or_else(PoisonError::into_inner).clone();
        // (one command and its answer at a time: the interface's lock held across both)
        let _held = usb.as_ref().map(|u| u.lock.lock().unwrap_or_else(PoisonError::into_inner));
        super::ask(usb.as_deref(), cmd)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// The device path of interface `mi` of the controller, by the interface class `guid`.
    fn find_path(guid: &GUID, mi: u8) -> Option<Vec<u16>> {
        let want = format!("vid_{:04x}&pid_{:04x}&mi_{mi:02x}", super::VID, super::PID_PRO);
        // SAFETY: a class's present interfaces listed, the list destroyed below.
        let set: HDEVINFO = unsafe {
            SetupDiGetClassDevsW(guid, std::ptr::null(), std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return None;
        }
        let mut found = None;
        let mut i = 0u32;
        loop {
            // SAFETY: a zeroed SP_DEVICE_INTERFACE_DATA with its size set is the call's input.
            let mut ifc: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
            ifc.cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            // SAFETY: the set is open; ifc's size set.
            if unsafe { SetupDiEnumDeviceInterfaces(set, std::ptr::null(), guid, i, &mut ifc) } == 0 {
                break;
            }
            i += 1;
            // (the detail: its size, then the path in UTF-16 after it)
            let mut room = vec![0u64; 160];
            let detail = room
                .as_mut_ptr()
                .cast::<windows_sys::Win32::Devices::DeviceAndDriverInstallation::SP_DEVICE_INTERFACE_DETAIL_DATA_W>(
            );
            // SAFETY: room is large and aligned enough; its cbSize is the structure's own, as the call requires.
            unsafe {
                (*detail).cbSize = std::mem::size_of::<
                    windows_sys::Win32::Devices::DeviceAndDriverInstallation::SP_DEVICE_INTERFACE_DETAIL_DATA_W,
                >() as u32
            };
            // SAFETY: as above; the size passed is room's.
            let ok = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &ifc,
                    detail,
                    (room.len() * 8) as u32,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                continue;
            }
            // SAFETY: the path follows the size field, NUL-ended, inside room.
            let path: Vec<u16> = unsafe {
                let p = std::ptr::addr_of!((*detail).DevicePath).cast::<u16>();
                let max = (room.len() * 8 - 4) / 2;
                let n = (0..max).take_while(|&k| *p.add(k) != 0).count();
                std::slice::from_raw_parts(p, n).to_vec()
            };
            if String::from_utf16_lossy(&path).to_lowercase().contains(&want) {
                found = Some(path.into_iter().chain([0]).collect());
                break;
            }
        }
        // SAFETY: the set made above, destroyed once.
        unsafe { SetupDiDestroyDeviceInfoList(set) };
        found
    }

    /// The WinUSB interface's own class GUID: the controller's descriptors name it (DeviceInterfaceGUIDs in its
    /// registry key), so it is read from there, not assumed.
    fn usb_guid() -> Option<GUID> {
        let want = format!("VID_{:04X}&PID_{:04X}&MI_01", super::VID, super::PID_PRO);
        let usb = wide("USB");
        // SAFETY: every present USB device listed, the list destroyed below.
        let set: HDEVINFO = unsafe {
            SetupDiGetClassDevsW(std::ptr::null(), usb.as_ptr(), std::ptr::null_mut(), DIGCF_PRESENT | DIGCF_ALLCLASSES)
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return None;
        }
        let mut found = None;
        let mut i = 0u32;
        loop {
            // SAFETY: a zeroed SP_DEVINFO_DATA with its size set.
            let mut dev: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            dev.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            // SAFETY: the set is open.
            if unsafe { SetupDiEnumDeviceInfo(set, i, &mut dev) } == 0 {
                break;
            }
            i += 1;
            let mut id = [0u16; 400];
            // SAFETY: id's room passed.
            if unsafe { SetupDiGetDeviceInstanceIdW(set, &dev, id.as_mut_ptr(), 400, std::ptr::null_mut()) } == 0 {
                continue;
            }
            let n = id.iter().position(|&c| c == 0).unwrap_or(400);
            if !String::from_utf16_lossy(&id[..n]).contains(&want) {
                continue;
            }
            // SAFETY: the device's own registry key, closed below.
            let key = unsafe { SetupDiOpenDevRegKey(set, &dev, DICS_FLAG_GLOBAL, 0, DIREG_DEV, KEY_READ) };
            if key.is_null() || std::ptr::eq(key, INVALID_HANDLE_VALUE) {
                continue;
            }
            let mut text = [0u16; 256];
            for name in ["DeviceInterfaceGUIDs", "DeviceInterfaceGUID"] {
                let n = wide(name);
                let mut size = (text.len() as u32 - 1) * 2;
                let mut ty = 0u32;
                // SAFETY: the key is open; text's room passed in bytes.
                let r = unsafe {
                    RegQueryValueExW(key, n.as_ptr(), std::ptr::null(), &mut ty, text.as_mut_ptr().cast(), &mut size)
                };
                if r == 0 {
                    break;
                }
            }
            // SAFETY: the key opened above.
            unsafe { RegCloseKey(key) };
            let n = text.iter().position(|&c| c == 0).unwrap_or(text.len());
            found = guid_of(&String::from_utf16_lossy(&text[..n]));
            if found.is_some() {
                break;
            }
        }
        // SAFETY: the set made above.
        unsafe { SetupDiDestroyDeviceInfoList(set) };
        found
    }

    /// `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` read.
    fn guid_of(s: &str) -> Option<GUID> {
        let h = s.trim().trim_start_matches('{');
        let h: String = h.chars().take_while(|&c| c != '}').filter(|&c| c != '-').collect();
        if h.len() != 32 {
            return None;
        }
        let byte = |k: usize| u8::from_str_radix(&h[2 * k..2 * k + 2], 16).ok();
        Some(GUID {
            data1: u32::from_str_radix(&h[0..8], 16).ok()?,
            data2: u16::from_str_radix(&h[8..12], 16).ok()?,
            data3: u16::from_str_radix(&h[12..16], 16).ok()?,
            data4: [byte(8)?, byte(9)?, byte(10)?, byte(11)?, byte(12)?, byte(13)?, byte(14)?, byte(15)?],
        })
    }

    fn open_file(path: &[u16]) -> Option<HANDLE> {
        // SAFETY: a NUL-ended path; the handle is owned by the caller.
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                std::ptr::null_mut(),
            )
        };
        (h != INVALID_HANDLE_VALUE).then_some(h)
    }

    /// The controller found, its vendor interface opened and started, its calibration read, its HID interface opened.
    fn open(told_busy: &mut bool) -> Option<(Arc<Usb>, Hid, Calibration)> {
        let mut hid_class: GUID = GUID { data1: 0, data2: 0, data3: 0, data4: [0; 8] };
        // SAFETY: writes the GUID.
        unsafe { HidD_GetHidGuid(&mut hid_class) };
        let usb_class = usb_guid()?;
        let usb_path = find_path(&usb_class, 1)?;
        let hid_path = find_path(&hid_class, 0)?;
        let file = open_file(&usb_path);
        let mut usb: WINUSB_INTERFACE_HANDLE = std::ptr::null_mut();
        // SAFETY: an open device handle; usb written.
        if file.is_none_or(|f| unsafe { WinUsb_Initialize(f, &mut usb) } == 0) {
            if !*told_busy {
                tracing::info!(
                    "switch2: a Switch 2 Pro Controller is plugged in, but another program has it (error {}): close it \
                     and the builder takes the controller (a bridge such as Switch2Connect; Steam, which takes it for \
                     Steam Input)",
                    // SAFETY: plain call.
                    unsafe { GetLastError() }
                );
            }
            *told_busy = true;
            if let Some(f) = file {
                // SAFETY: the handle opened above.
                unsafe { CloseHandle(f) };
            }
            return None;
        }
        *told_busy = false;
        let file = file?;
        let (mut ep_in, mut ep_out) = (0u8, 0u8);
        // SAFETY: zeroed descriptors are the calls' outputs.
        let mut ifd: USB_INTERFACE_DESCRIPTOR = unsafe { std::mem::zeroed() };
        // SAFETY: the interface is open.
        if unsafe { WinUsb_QueryInterfaceSettings(usb, 0, &mut ifd) } != 0 {
            for i in 0..ifd.bNumEndpoints {
                // SAFETY: as above.
                let mut pi: WINUSB_PIPE_INFORMATION = unsafe { std::mem::zeroed() };
                // SAFETY: the interface is open; pi written.
                if unsafe { WinUsb_QueryPipe(usb, 0, i, &mut pi) } == 0 || pi.PipeType != UsbdPipeTypeBulk {
                    continue;
                }
                if pi.PipeId & 0x80 != 0 {
                    ep_in = pi.PipeId;
                } else {
                    ep_out = pi.PipeId;
                }
            }
        }
        let dev = Arc::new(Usb { file, usb, ep_in, ep_out, lock: Mutex::new(()) });
        if ep_in == 0 || ep_out == 0 {
            tracing::warn!("switch2: the controller's command interface has no bulk endpoints");
            return None;
        }
        let timeout: u32 = 500;
        // SAFETY: the interface is open; the policy's value lives across the calls.
        unsafe {
            WinUsb_FlushPipe(usb, ep_in); // (answers nobody read, from whoever had the controller before)
            WinUsb_SetPipePolicy(usb, ep_in, PIPE_TRANSFER_TIMEOUT, 4, (&raw const timeout).cast());
            WinUsb_SetPipePolicy(usb, ep_out, PIPE_TRANSFER_TIMEOUT, 4, (&raw const timeout).cast());
        }
        let (cal, started) = {
            let _l = dev.lock.lock().unwrap_or_else(PoisonError::into_inner);
            (super::calibrate(&*dev), super::start_controller(&*dev))
        };
        if !started {
            // SAFETY: plain call.
            tracing::warn!("switch2: the controller did not take its start-up commands (error {})", unsafe {
                GetLastError()
            });
            return None;
        }
        let Some(hid) = open_file(&hid_path) else {
            // SAFETY: plain call.
            tracing::warn!("switch2: the controller's reports could not be opened (error {})", unsafe {
                GetLastError()
            });
            return None;
        };
        let (mut in_len, mut out_len) = (64usize, 64usize);
        let mut pp = 0isize;
        // SAFETY: an open HID handle; the preparsed data freed below.
        if unsafe { HidD_GetPreparsedData(hid, &mut pp) } != 0 {
            // SAFETY: as above.
            let mut caps: HIDP_CAPS = unsafe { std::mem::zeroed() };
            // SAFETY: as above.
            if unsafe { HidP_GetCaps(pp, &mut caps) } == HIDP_STATUS_SUCCESS {
                (in_len, out_len) = (usize::from(caps.InputReportByteLength), usize::from(caps.OutputReportByteLength));
            }
            // SAFETY: the data got above.
            unsafe { HidD_FreePreparsedData(pp) };
        }
        tracing::info!(
            "switch2: Switch 2 Pro Controller over USB: started (sticks calibrated at {:.0} {:.0} / {:.0} {:.0})",
            cal.lx.neutral,
            cal.ly.neutral,
            cal.rx.neutral,
            cal.ry.neutral
        );
        Some((dev, Hid { h: hid, in_len, out_len }, cal))
    }

    /// The controller's HID interface.
    struct Hid {
        h: HANDLE,
        in_len: usize,
        out_len: usize,
    }
    // SAFETY: an overlapped handle, read on one thread and written on another, each with its own OVERLAPPED.
    unsafe impl Send for Hid {}
    // SAFETY: as above.
    unsafe impl Sync for Hid {}
    impl Drop for Hid {
        fn drop(&mut self) {
            // SAFETY: the handle this owns.
            unsafe { CloseHandle(self.h) };
        }
    }

    /// An overlapped transfer on `h` waited for `ms` at most, cancelled past it: Ok(bytes) or Err(true: timed out).
    /// A thread's event for its transfers, made once and closed when the thread ends.
    struct Event(HANDLE);
    impl Event {
        fn new() -> Self {
            // SAFETY: a new manual-reset event, unnamed, closed on drop.
            Self(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) })
        }
    }
    impl Drop for Event {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the event made by new, closed once.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    /// An overlapped transfer on `h` (its event `ev`) waited for `ms` at most, cancelled past it: Ok(bytes) or
    /// Err(true: timed out).
    fn overlapped(
        h: HANDLE,
        ev: &Event,
        ms: u32,
        start: impl FnOnce(*mut OVERLAPPED, &mut u32) -> i32,
    ) -> Result<usize, bool> {
        // SAFETY: a zeroed OVERLAPPED is a valid start; its event set below.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev.0;
        let mut got = 0u32;
        // SAFETY: the thread's own event, no transfer of this thread's pending on it.
        unsafe { ResetEvent(ev.0) };
        if start(&mut ov, &mut got) != 0 {
            return Ok(got as usize);
        }
        // SAFETY: plain call.
        if unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(false);
        }
        // SAFETY: the event this transfer signals when done.
        if unsafe { WaitForSingleObject(ev.0, ms) } == WAIT_OBJECT_0 {
            // SAFETY: the transfer done; ov and got live here.
            return if unsafe { GetOverlappedResult(h, &ov, &mut got, 0) } != 0 {
                Ok(got as usize)
            } else {
                Err(false)
            };
        }
        // SAFETY: the transfer cancelled and waited for (bWait), so ov and the buffer outlive it.
        unsafe {
            CancelIoEx(h, &ov);
            GetOverlappedResult(h, &ov, &mut got, 1);
        }
        Err(true)
    }

    /// What the rumble thread and the SDL callbacks share.
    struct Shared {
        low: AtomicU32,
        high: AtomicU32,
        changed: AtomicBool,
        sensors: AtomicBool,
    }
    static SHARED: Shared = Shared {
        low: AtomicU32::new(0),
        high: AtomicU32::new(0),
        changed: AtomicBool::new(false),
        sensors: AtomicBool::new(false),
    };

    extern "C" fn v_rumble(_: *mut std::ffi::c_void, low: u16, high: u16) -> bool {
        SHARED.low.store(u32::from(low), Ordering::Relaxed);
        SHARED.high.store(u32::from(high), Ordering::Relaxed);
        SHARED.changed.store(true, Ordering::Relaxed);
        true
    }
    extern "C" fn v_sensors(_: *mut std::ffi::c_void, on: bool) -> bool {
        SHARED.sensors.store(on, Ordering::Relaxed);
        true
    }

    /// The driver started once, when the builder's SDL3 is loaded (crate::pads::shared): its controller thread and
    /// its rumble thread, unless `HOS_SWITCH2=0`, or the SDL3 found lacks the gamepads' calls or the virtual
    /// joysticks' (the controller would be taken from a bridge program and given to no one).
    pub fn start(sdl: &'static crate::pads::Sdl, game_switches: &[(String, String)]) {
        static STARTED: AtomicBool = AtomicBool::new(false);
        let (on, test) = super::switches(game_switches);
        if !on || !sdl.has_virtual_pads() {
            if on {
                tracing::info!("switch2: the builder's SDL3 has no virtual joysticks: no Switch 2 Pro over USB");
            }
            return;
        }
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        let hid_now: Arc<Mutex<Option<Arc<Hid>>>> = Arc::new(Mutex::new(None));
        let generation = Arc::new(AtomicU32::new(0));
        let (h, g) = (hid_now.clone(), generation.clone());
        let _ = std::thread::Builder::new().name("switch2".into()).spawn(move || main(sdl, &h, &g, test));
        let _ = std::thread::Builder::new().name("switch2-rumble".into()).spawn(move || rumble(&hid_now, &generation));
    }

    fn now_ns() -> u64 {
        static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        T0.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
    }

    fn main(sdl: &'static crate::pads::Sdl, hid_now: &Mutex<Option<Arc<Hid>>>, generation: &AtomicU32, test: bool) {
        let mut told_busy = false;
        let ev = Event::new();
        loop {
            // (the controller taken only once its pad can be given: the builder's SDL started, by the pads' first
            // session)
            while !sdl.started_ok() {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            let Some((usb, hid, cal)) = open(&mut told_busy) else {
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            };
            let Some(pad) = sdl.virtual_pad(
                super::VID,
                super::PID_PRO,
                c"Console Switch 2 Pro Controller",
                super::button::COUNT,
                super::AXES,
                v_rumble,
                v_sensors,
            ) else {
                tracing::warn!("switch2: SDL3 did not take the controller's virtual pad: the controller let go");
                drop((usb, hid));
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            };
            let hid = Arc::new(hid);
            generation.fetch_add(1, Ordering::SeqCst); // (before the rumble thread sees the new controller)
            *NOW.lock().unwrap_or_else(PoisonError::into_inner) = Some(usb.clone());
            *hid_now.lock().unwrap_or_else(PoisonError::into_inner) = Some(hid.clone());
            let mut buf = vec![0u8; hid.in_len.clamp(64, 256)];
            let (mut silent, mut told) = (0, false);
            let mut rumble_test = test.then(RumbleTest::default);
            let why = loop {
                let len = buf.len().min(hid.in_len.max(1));
                // SAFETY: the handle is open; buf and the OVERLAPPED live until the transfer is done or cancelled.
                let r = overlapped(hid.h, &ev, 1000, |ov, got| unsafe {
                    ReadFile(hid.h, buf.as_mut_ptr(), len as u32, got, ov)
                });
                let n = match r {
                    Ok(n) => n,
                    Err(true) => {
                        // (no report for a second: a controller that is on reports all the time; three in a row, it
                        // stopped, and is started again from the beginning)
                        silent += 1;
                        if silent >= 3 {
                            break "it sent no reports for 3 s: started again".to_owned();
                        }
                        continue;
                    }
                    Err(false) => {
                        // SAFETY: plain call.
                        break format!("it was unplugged (error {})", unsafe { GetLastError() });
                    }
                };
                silent = 0;
                let d = &buf[..n];
                if !told {
                    told = true;
                    tracing::info!(
                        "switch2: its reports arrive (ID {:02x}, {n} bytes)",
                        d.first().copied().unwrap_or(0)
                    );
                }
                if let (Some(t), Some(x)) = (rumble_test.as_mut(), super::accel_x(d)) {
                    let (set, line) = t.report(now_ns(), x);
                    if let Some((lo, hi)) = set {
                        v_rumble(std::ptr::null_mut(), lo, hi);
                    }
                    if let Some(l) = line {
                        tracing::info!("{l}");
                    }
                }
                if let Some(s) = super::report(&cal, d) {
                    pad.set(&s, SHARED.sensors.load(Ordering::Relaxed));
                }
            };
            tracing::info!("switch2: the controller: {why}");
            *NOW.lock().unwrap_or_else(PoisonError::into_inner) = None;
            *hid_now.lock().unwrap_or_else(PoisonError::into_inner) = None;
            drop(pad);
        }
    }

    fn rumble(hid_now: &Mutex<Option<Arc<Hid>>>, generation: &AtomicU32) {
        let mut r = Rumble::new();
        let mut seen = u32::MAX;
        let ev = Event::new();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(12));
            let Some(hid) = hid_now.lock().unwrap_or_else(PoisonError::into_inner).clone() else { continue };
            let g = generation.load(Ordering::SeqCst);
            if g != seen {
                (seen, r) = (g, Rumble::new());
            }
            let (lo, hi) = (SHARED.low.load(Ordering::Relaxed) as u16, SHARED.high.load(Ordering::Relaxed) as u16);
            let changed = SHARED.changed.swap(false, Ordering::Relaxed);
            match r.tick(now_ns(), lo, hi, changed, hid.out_len.max(1)) {
                Play::Nothing => {}
                Play::Samples(ids) => {
                    for &id in ids {
                        let _ = ask_raw(&super::sample_command(id));
                    }
                }
                Play::Report(out) => {
                    // SAFETY: the handle is open; out and the OVERLAPPED live until done or cancelled.
                    let taken = overlapped(hid.h, &ev, 40, |ov, got| unsafe {
                        WriteFile(hid.h, out.as_ptr(), out.len() as u32, got, ov)
                    })
                    .is_ok();
                    if r.written(taken) {
                        tracing::info!(
                            "switch2: the controller stopped taking rumble reports: its own buzz and click samples from \
                             here on (unplug it and plug it in again for the full rumble)"
                        );
                    }
                }
            }
        }
    }

    /// A command of the builder's own (a rumble sample) to the controller held now.
    fn ask_raw(cmd: &[u8]) -> Option<usize> {
        let usb = NOW.lock().unwrap_or_else(PoisonError::into_inner).clone()?;
        let _l = usb.lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut back = [0u8; 64];
        super::command(&*usb, cmd, &mut back).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// A controller's pipes on canned answers: what was written, and the answers queued.
    #[derive(Default)]
    struct Fake {
        written: RefCell<Vec<Vec<u8>>>,
        answers: RefCell<VecDeque<Result<Vec<u8>, Fail>>>,
        /// (answer each command with its own header echoed, when nothing is queued)
        echo: bool,
    }
    impl Pipe for Fake {
        fn write(&self, out: &[u8]) -> bool {
            self.written.borrow_mut().push(out.to_vec());
            true
        }
        fn read(&self, buf: &mut [u8]) -> Result<usize, Fail> {
            let a = match self.answers.borrow_mut().pop_front() {
                Some(a) => a?,
                None if self.echo => self.written.borrow().last().cloned().unwrap_or_default(),
                None => return Err(Fail::Timeout),
            };
            buf[..a.len()].copy_from_slice(&a);
            Ok(a.len())
        }
    }

    /// A flash block's answer: the command's header, the address at 12, the block at 16.
    fn flash(address: u32, block: &[u8; 0x40]) -> Vec<u8> {
        let mut r = vec![0x02, 0x91, 0x01, 0x01, 0, 0, 0, 0, 0, 0, 0, 0];
        r.extend_from_slice(&address.to_le_bytes());
        r.extend_from_slice(block);
        r
    }

    #[test]
    fn a_late_answer_is_passed_over_and_a_command_unanswered_times_out() {
        let f = Fake::default();
        f.answers.borrow_mut().extend([Ok(vec![0x07, 0x91, 0, 0x01]), Ok(vec![0x02, 0x91, 0, 0x01, 9])]);
        let mut back = [0u8; 16];
        let n = command(&f, &[0x02, 0x91, 0x00, 0x01, 0, 0, 0, 0], &mut back).unwrap();
        assert_eq!(&back[..n], &[0x02, 0x91, 0, 0x01, 9], "the answer behind another command's");
        assert_eq!(command(&f, &[0x02, 0x91, 0, 0x01], &mut back), Err(Fail::Timeout));
        f.answers.borrow_mut().push_back(Err(Fail::Broken));
        assert_eq!(command(&f, &[0x02, 0x91, 0, 0x01], &mut back), Err(Fail::Broken));
        // (start: a command not answered is no failure, one that could not be sent is)
        assert!(start_controller(&f), "unanswered start-up commands");
        assert!(f.written.borrow().iter().filter(|w| w[1] == 0x91).count() >= START.len());
    }

    #[test]
    fn the_calibration_is_the_factory_s_then_the_player_s() {
        let f = Fake::default();
        let mut gyro = [0u8; 0x40];
        gyro[4..8].copy_from_slice(&0.5f32.to_le_bytes());
        let mut left = [0u8; 0x40];
        // (neutral 0x800 0x810, max 0x5dc 0x5dc, min 0x5dc 0x5dc)
        left[0x28..0x31].copy_from_slice(&[0x00, 0x08, 0x81, 0xdc, 0xc5, 0x5d, 0xdc, 0xc5, 0x5d]);
        let mut player = [0u8; 0x40];
        player[0] = 0xb2;
        player[1] = 0xa1;
        player[2..11].copy_from_slice(&[0x10, 0x08, 0x80, 0xdc, 0xc5, 0x5d, 0xdc, 0xc5, 0x5d]);
        f.answers.borrow_mut().extend([
            Ok(flash(0x13040, &gyro)),
            Ok(flash(0x13080, &left)),
            Err(Fail::Timeout),
            Ok(flash(0x1fc040, &player)),
            Err(Fail::Timeout),
        ]);
        let c = calibrate(&f);
        assert_eq!(c.gyro_bias, [0.5, 0.0, 0.0]);
        assert_eq!((c.lx.neutral, c.ly.neutral), (2064.0, 2048.0), "the player's own over the factory's");
        assert_eq!((c.lx.max, c.lx.min), (1500.0, 1500.0));
        assert_eq!(c.rx, Axis::default(), "an unanswered block keeps the default");
        // (a block whose address does not come back is not taken)
        let f = Fake::default();
        f.answers.borrow_mut().push_back(Ok(flash(0x99, &gyro)));
        assert_eq!(read_flash(&f, 0x13040), None);
    }

    /// A report as the controller sends it: buttons at 5..8, sticks at 11.., the sensor at 0x31.
    fn canned(buttons: [u8; 4], lx: u16, ly: u16, accel: [i16; 3], gyro: [i16; 3]) -> Vec<u8> {
        let mut d = vec![0u8; 0x40];
        d[0] = 0x09;
        d[5..9].copy_from_slice(&buttons);
        d[11] = (lx & 0xff) as u8;
        d[12] = ((lx >> 8) & 0x0f) as u8 | ((ly & 0x0f) << 4) as u8;
        d[13] = (ly >> 4) as u8;
        d[14] = 0x00;
        d[15] = 0x08;
        d[16] = 0x80;
        for (k, v) in accel.iter().enumerate() {
            d[0x31 + 2 * k..0x33 + 2 * k].copy_from_slice(&v.to_le_bytes());
        }
        for (k, v) in gyro.iter().enumerate() {
            d[0x37 + 2 * k..0x39 + 2 * k].copy_from_slice(&v.to_le_bytes());
        }
        d
    }

    #[test]
    fn a_report_stream_is_the_pad_s_buttons_sticks_triggers_and_motion() {
        let c = Calibration::default();
        let rest = report(&c, &canned([0; 4], 2048, 2048, [0, 4096, 0], [0; 3])).unwrap();
        assert!(rest.buttons.iter().all(|b| !b));
        assert_eq!(rest.axes[..4], [0, 0, 0, 0], "the sticks at rest");
        assert_eq!(rest.axes[4..], [-32768, -32768], "the triggers let go");
        let (a, g) = rest.motion.unwrap();
        assert!((a[2] + 9.806_65).abs() < 0.01 && a[0] == 0.0 && g == [0.0; 3], "gravity on SDL's axes: {a:?}");
        // (A, ZR, the plus, up, ZL, a paddle; the left stick right and up all the way)
        let s = report(&c, &canned([0x84, 0x02, 0x82, 0x01], 2048 + 1500, 2048 + 1500, [0; 3], [32767, 0, 0])).unwrap();
        use button as b;
        for (k, want) in [(b::SOUTH, true), (b::START, true), (b::UP, true), (b::RPADDLE1, true), (b::EAST, false)] {
            assert_eq!(s.buttons[k], want, "button {k}");
        }
        assert_eq!((s.axes[0], s.axes[1]), (32767, -32767), "right, and up (negative in SDL)");
        assert_eq!((s.axes[4], s.axes[5]), (32767, 32767), "both triggers in");
        assert!((s.motion.unwrap().1[0] - 34.8).abs() < 0.01, "the gyroscope in rad/s");
        // (a short one: no state; one without the sensor: none)
        assert!(report(&c, &[0x09; 16]).is_none());
        assert!(report(&c, &canned([0; 4], 2048, 2048, [0; 3], [0; 3])[..0x30]).unwrap().motion.is_none());
        // (the gyroscope's rest taken off)
        let biased = Calibration { gyro_bias: [1.0, 0.0, 0.0], ..c };
        assert!(
            (report(&biased, &canned([0; 4], 2048, 2048, [0; 3], [0; 3])).unwrap().motion.unwrap().1[0] + 1.0).abs()
                < 1e-6
        );
    }

    #[test]
    fn the_rumble_s_reports_then_its_samples_once_the_controller_stops_taking_them() {
        let mut r = Rumble::new();
        let Play::Report(first) = r.tick(0, 0xffff, 0xffff, true, 64) else { panic!("a report") };
        assert_eq!((first.len(), first[0], first[1], first[17]), (64, 0x02, 0x50, 0x50));
        assert_eq!(&first[2..7], &rumble_frame(380, 130), "the frame: 511 together at the most");
        let Play::Report(second) = r.tick(12, 0xffff, 0xffff, false, 64) else { panic!() };
        assert_eq!(second[1], 0x51, "the count");
        // (a stop said three times, then nothing)
        let stops: Vec<_> = (0..5).map(|t| r.tick(100 + t, 0, 0, t == 0, 64)).collect();
        assert_eq!(stops.iter().filter(|p| matches!(p, Play::Report(_))).count(), 3);
        // (three writes refused in a row: the samples from then on, said once)
        assert!(!r.written(false) && !r.written(false) && r.written(false) && !r.written(false));
        assert!(r.stuck());
        assert_eq!(r.tick(1_000, 0xffff, 0, true, 64), Play::Samples(&[1]), "a strong rumble: the buzz");
        assert_eq!(r.tick(2_000, 0xffff, 0, false, 64), Play::Nothing, "not again before it ends");
        assert_eq!(r.tick(900_000_000, 0xffff, 0, false, 64), Play::Samples(&[1]));
        assert_eq!(
            r.tick(900_000_001, 0x1000, 0, true, 64),
            Play::Samples(&[0, 3]),
            "weaker: the buzz silenced, a click"
        );
        assert_eq!(r.tick(900_000_002, 0, 0, true, 64), Play::Samples(&[0]), "stopped: silence");
        assert_eq!(r.tick(900_000_003, 0x1000, 0, true, 64), Play::Nothing, "a click not again within 220 ms");
        assert_eq!(r.tick(1_200_000_002, 0x1000, 0, false, 64), Play::Samples(&[3]), "a weak one: the click alone");
        assert_eq!(sample_command(3)[8], 3);
        // (the test's: rest, then rumble, then off and the line)
        let mut t = RumbleTest::default();
        let s = 1_000_000_000u64;
        assert_eq!(t.report(0, 0), (None, None));
        let _ = t.report(s + 1, 5);
        assert_eq!(t.report(2 * s, 5).0, Some((0x8000, 0x8000)));
        let _ = t.report(2 * s + 300_000_000, 400);
        let (off, line) = t.report(3 * s, 0);
        assert_eq!(off, Some((0, 0)));
        assert!(line.unwrap().contains("rumble test"));
    }

    #[test]
    fn the_game_asks_the_reader_s_commands_alone() {
        let state = [0x01, 0x91, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00];
        assert!(reader_command(&state));
        let look = [0x01, 0x91, 0x00, 0x03, 0x00, 0x05, 0x00, 0x00, 0x00, 0xe8, 0x03, 0x2c, 0x01];
        assert!(reader_command(&look));
        assert!(
            reader_command(&[0x01, 0x91, 0x01, 0x15, 0x00, 0x02, 0x00, 0x00, 0x3c, 0x00]),
            "what was read: byte 2 is 1"
        );
        for bad in [
            &[0x01, 0x91, 0x00, 0x0c, 0x00, 0x00, 0x00, 0x00][..], // (a start-up command, not the reader's)
            &[0x01, 0x91, 0x01, 0x05, 0x00, 0x00, 0x00, 0x00],     // (byte 2 set on another than 0x15)
            &[0x01, 0x91, 0x00, 0x15, 0x00, 0x00, 0x00, 0x00],     // (0x15 without its 1)
            &[0x01, 0x91, 0x00, 0x05, 0x01, 0x00, 0x00, 0x00],     // (byte 4)
            &[0x01, 0x91, 0x00, 0x05, 0x00, 0x00, 0x01, 0x00],     // (byte 6)
            &[0x01, 0x91, 0x00, 0x05, 0x00, 0x00, 0x00, 0x01],     // (byte 7)
        ] {
            assert!(!reader_command(bad), "{bad:02x?}");
        }
        for bad in [
            &[0x02, 0x91, 0x00, 0x01, 0x00, 0x08, 0x00, 0x00][..], // (a flash read)
            &[0x01, 0x91, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00],     // (a subcommand not the reader's)
            &[0x01, 0x91, 0x00, 0x05, 0x00, 0x04, 0x00, 0x00],     // (a length that lies)
            &[0x01, 0x91, 0x00],
        ] {
            assert!(!reader_command(bad), "{bad:02x?}");
            assert_eq!(ask(None::<&Fake>, bad).0, result::POLICY);
        }
        assert_eq!(ask(None::<&Fake>, &state), (result::FAILED, vec![1]), "no controller");
        let f = Fake::default();
        f.answers.borrow_mut().push_back(Ok(vec![0x01, 0x91, 0x01, 0x05, 0, 0x10, 0, 0, 9, 1, 1]));
        assert_eq!(ask(Some(&f), &state), (result::OK, vec![0x01, 0x91, 0x01, 0x05, 0, 0x10, 0, 0, 9, 1, 1]));
        assert_eq!(ask(Some(&f), &state), (result::FAILED, vec![2]), "no answer");
        assert_eq!(f.written.borrow().as_slice(), &[state.to_vec(), state.to_vec()], "sent as asked");
        #[cfg(not(windows))]
        assert_eq!(ask_now(&state), (result::FAILED, vec![1]), "no driver here: no controller");
    }

    #[test]
    fn the_asker_answers_at_once_and_its_worker_answers_later() {
        let state = [0x01, 0x91, 0x00, 0x05, 0x00, 0x00, 0x00, 0x00];
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let go = std::sync::Mutex::new(go_rx);
        let mut a = Asker::new(move |cmd| {
            // (a slow controller: answers when the test says)
            let _ = go.lock().unwrap().recv();
            (result::OK, cmd[..4].to_vec())
        });
        assert_eq!(a.serve(&[]), (result::FAILED, vec![3]), "none asked");
        assert_eq!(a.serve(&[0x02, 0x91, 0, 0x01, 0, 0, 0, 0]).0, result::POLICY, "not the reader's");
        assert_eq!(a.serve(&state), (result::OK, vec![]), "taken, at once");
        assert_eq!(a.serve(&[]).0, result::BUSY, "worked out");
        assert_eq!(a.serve(&state).0, result::BUSY, "one at a time");
        go_tx.send(()).unwrap();
        let t = std::time::Instant::now();
        let answer = loop {
            let (r, d) = a.serve(&[]);
            if r != result::BUSY {
                break (r, d);
            }
            assert!(t.elapsed().as_secs() < 5, "the worker answers");
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        assert_eq!(answer, (result::OK, state[..4].to_vec()));
        assert_eq!(a.serve(&[]), (result::FAILED, vec![3]), "the answer taken once");
    }

    #[test]
    fn the_game_s_switches_turn_it_off_or_test_its_rumble() {
        let s = |v: &[(&str, &str)]| v.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect::<Vec<_>>();
        assert_eq!(switches(&[]), (true, false));
        assert_eq!(switches(&s(&[("HOS_SWITCH2", "0")])), (false, false));
        assert_eq!(switches(&s(&[("HOS_SWITCH2", "1"), ("HOS_SWITCH2_RUMBLE_TEST", "1")])), (true, true));
        assert!(!switches(&s(&[("HOS_SWITCH2", "off")])).0);
    }
}
