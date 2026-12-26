//! The game's log file, made by the builder (docs/dev/reference/sandbox.md, "Files the builder hands the game"): at
//! every start of the game but a `--prepare-shaders` run, the builder turns the logs of the runs before over
//! (`claysong_log.txt` to `.1.txt` ... `.4.txt`), makes a fresh `claysong_log.txt`, and copies everything the game
//! writes to its standard error into it, a line at a time without the player's home folder and name ([`StderrTee`]:
//! the game logs raw, and a line is redacted whole even when it came in two writes), and to the
//! standard error the builder was given (a terminal, the launcher's file, a pipe a player chose), unless that is nowhere
//! ([`nowhere`]: none, `/dev/null`, Steam's own log pipe). So the confined game never opens, moves or names a file in its
//! logs folder, and a terminal still sees what the game says. The game is not told where its log is: its crash record
//! is the builder's too (crate::crash_block), and it opens no log of its own.

use std::fs::File;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The log's name.
pub const NAME: &str = "claysong_log.txt";
/// The most of a run's log kept: its first [`HEAD`] bytes in `claysong_log.txt` as they come, then its most recent
/// bytes in two halves of [`HALF`] on disk (`claysong_log.tail.txt`, which when full replaces `claysong_log.tail.old.txt`
/// and starts again) in a folder of the builder's own (the profile's `builder/logs`, which nothing grants the game: the
/// halves were once in the game-writable logs folder, so a game could have its own text spliced in under the builder's
/// cut line), so the newest lines are on disk even when the builder is killed or the PC loses power. When the game ends the halves are joined onto the log
/// after a line saying how much was cut; a run that did not end cleanly has them joined at the next start ([`open`]). A
/// game that loops on a line (a mod logging every frame) cannot fill the disk: 64 MiB at most.
pub const HEAD: u64 = 48 << 20;
/// See [`HEAD`].
pub const HALF: u64 = 8 << 20;

fn tail_paths(dir: &Path) -> [PathBuf; 2] {
    // (older, newer)
    [dir.join("claysong_log.tail.old.txt"), dir.join("claysong_log.tail.txt")]
}

/// The tail halves in `dir` (the builder's own) appended to `out` (older first) after the cut line, and removed. `past`: the bytes past the
/// head (unknown after a run that did not end cleanly).
fn join_tail(out: &mut File, dir: &Path, past: Option<u64>) {
    use std::io::Write;
    let paths = tail_paths(dir);
    let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    if paths.iter().all(|p| !p.exists()) {
        return;
    }
    let kept = len(&paths[0]) + len(&paths[1]);
    let line = match past {
        Some(past) if past > kept => format!(
            "\n[longshot-builder: the log is capped: {} bytes cut here, the last {kept} bytes of the run follow]\n",
            past - kept
        ),
        Some(_) => String::new(),
        None => format!(
            "\n[longshot-builder: the log is capped: bytes cut here (the run did not end cleanly), the last {kept} bytes \
             of the run follow]\n"
        ),
    };
    let _ = out.write_all(line.as_bytes());
    for p in &paths {
        if let Ok(mut f) = File::open(p) {
            let _ = std::io::copy(&mut f, out);
        }
        let _ = std::fs::remove_file(p);
    }
}

/// A log file capped at a head and a tail on disk ([`HEAD`], [`HALF`]).
pub struct Capped {
    out: File,
    dir: PathBuf,
    head_left: u64,
    half: u64,
    /// The half being written and its length.
    cur: Option<File>,
    len: u64,
    /// Bytes past the head.
    past: u64,
}

impl Capped {
    /// `out` capped at `head` bytes, then the most recent bytes in two halves of `half`.
    #[must_use]
    pub fn new(out: File, dir: &Path, head: u64, half: u64) -> Self {
        Capped { out, dir: dir.to_path_buf(), head_left: head, half: half.max(1), cur: None, len: 0, past: 0 }
    }

    /// `b` logged: to the log while the head lasts, then to the tail halves.
    pub fn write(&mut self, mut b: &[u8]) {
        use std::io::Write;
        if self.head_left > 0 {
            let n = usize::try_from(self.head_left).unwrap_or(usize::MAX).min(b.len());
            let _ = self.out.write_all(&b[..n]);
            self.head_left -= n as u64;
            b = &b[n..];
        }
        while !b.is_empty() {
            let [old, new] = tail_paths(&self.dir);
            if self.len == self.half {
                self.cur = None;
                self.len = 0;
                let _ = std::fs::rename(&new, &old);
            }
            if self.cur.is_none() {
                self.cur = File::create(&new).ok();
            }
            let n = usize::try_from(self.half - self.len).unwrap_or(usize::MAX).min(b.len());
            if let Some(f) = self.cur.as_mut() {
                let _ = f.write_all(&b[..n]);
            }
            self.len += n as u64;
            self.past += n as u64;
            b = &b[n..];
        }
    }

    /// The cut line and the tail joined onto the log, and the log flushed.
    pub fn finish(mut self) {
        use std::io::Write;
        drop(self.cur.take());
        if self.past > 0 {
            join_tail(&mut self.out, &self.dir, Some(self.past));
        }
        let _ = self.out.flush();
    }
}

/// Whether the builder's standard error is nowhere to copy the game's lines to: none or `/dev/null` (Windows: no
/// handle, or not a file, a pipe or a console), or Steam's pipe (Steam's markers, and a standard input that is not a
/// terminal: a sink the player cannot see). A terminal, a file the player chose, or another program's pipe get the copy.
#[must_use]
#[allow(unsafe_code)]
pub fn nowhere() -> bool {
    let err = std::io::stderr();
    if err.is_terminal() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: a zeroed stat is a valid one; fstat writes it whole or fails.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::fstat(err.as_raw_fd(), &raw mut st) } == 0;
        if !ok {
            return true;
        }
        let kind = st.st_mode & libc::S_IFMT;
        if kind == libc::S_IFREG || kind == libc::S_IFSOCK {
            return false;
        }
        if kind == libc::S_IFIFO {
            let steam = std::env::var_os("SteamGameId").is_some() || std::env::var_os("SteamAppId").is_some();
            return steam && !std::io::stdin().is_terminal();
        }
        // (a character device that is no terminal: /dev/null)
        true
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
        let h = err.as_raw_handle();
        // SAFETY: GetFileType on a handle value (a bad one says unknown).
        let kind = if h.is_null() { FILE_TYPE_UNKNOWN } else { unsafe { GetFileType(h as _) } };
        kind == FILE_TYPE_UNKNOWN
    }
}

/// `path` opened to append to, not through a symlink, and only a plain file.
fn append_plain(path: &Path) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x0020_0000); // (FILE_FLAG_OPEN_REPARSE_POINT)
    }
    let f = o.open(path)?;
    if f.metadata()?.is_file() { Ok(f) } else { Err(std::io::Error::other("not a plain file")) }
}

/// The logs of the runs before turned over in `dir` and a fresh log made: its path and the file. `tails`: the
/// builder's own folder of the tail halves ([`HEAD`]), the only place a tail is joined from. `None` when it cannot be
/// made (the game then keeps the builder's standard error).
pub fn open(dir: &Path, tails: &Path) -> Option<(PathBuf, File)> {
    std::fs::create_dir_all(dir).ok()?;
    let _ = std::fs::create_dir_all(tails);
    let at = |k: u32| if k == 0 { dir.join(NAME) } else { dir.join(format!("claysong_log.{k}.txt")) };
    // (a run that did not end cleanly left its tail in the builder's folder: joined first; never one in `dir`)
    if let Ok(mut last) = append_plain(&at(0)) {
        join_tail(&mut last, tails, None);
    }
    for k in (1..=4).rev() {
        let _ = std::fs::rename(at(k - 1), at(k));
    }
    let path = at(0);
    // (made new, never through a symlink the game left in its logs folder: the rotation moved whatever was there)
    let _ = std::fs::remove_file(&path);
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
    Some((path, f))
}

/// A line's redaction ([`StderrTee`]: the crash crate's rule, crash::redact, given by the builder that plays).
pub type Redact = Box<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>;

/// The builder's own standard error made a pipe until dropped, whose every line a thread of the builder's writes,
/// through `redact`, to the game's log (when there is one) and, unless it is [`nowhere`], to the standard error the
/// builder had: what the game it starts inherits (Linux) or what its relay writes to (Windows), the builder's own lines
/// during the run with it. Every start of the game goes through one, with a log file or without (the game logs raw).
/// Dropped once the game has ended: the standard error is put back and what is still in the pipe is written (for at
/// most 2 s, should a process the game left behind keep the pipe open; then what came so far, the line it held too).
pub struct StderrTee {
    #[cfg(unix)]
    saved: Option<std::os::fd::OwnedFd>,
    #[cfg(windows)]
    saved: Option<std::os::windows::io::RawHandle>,
    writer: Option<std::io::PipeWriter>,
    done: Option<std::sync::mpsc::Receiver<()>>,
    sink: Arc<Mutex<Option<Sink>>>,
    redact: Arc<Redact>,
}

impl StderrTee {
    /// Standard error copied to `file` (none: no log file, a `--prepare-shaders` run or a log that could not be made)
    /// and to itself (unless `nowhere`) from now, each line through `redact`, its tail halves in `tails` (the builder's
    /// own folder, [`HEAD`]). `None` when there is nowhere to write to, or the pipe or the switch could not be made:
    /// the builder's standard error is left as it was.
    #[allow(unsafe_code)]
    pub fn new(file: Option<File>, tails: &Path, nowhere: bool, redact: Redact) -> Option<StderrTee> {
        if file.is_none() && nowhere {
            return None;
        }
        let (reader, writer) = std::io::pipe().ok()?;
        #[cfg(unix)]
        let (saved, copy_to) = {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            // SAFETY: plain calls on descriptors this process holds; each copy is owned below.
            let copy = unsafe { libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3) };
            if copy < 0 {
                return None;
            }
            let saved = unsafe { OwnedFd::from_raw_fd(copy) };
            let out = saved.try_clone().ok().map(File::from);
            // SAFETY: as above: the pipe's write end onto 2 (2 is not close-on-exec: the game inherits it).
            if unsafe { libc::dup2(writer.as_raw_fd(), 2) } < 0 {
                return None;
            }
            (Some(saved), out)
        };
        #[cfg(windows)]
        let (saved, copy_to) = {
            use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
            use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
            use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, SetStdHandle};
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            // SAFETY: plain calls; the pipe's write end stays open while this lives, the copy is owned by the File.
            let before = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
            let mut dup: HANDLE = std::ptr::null_mut();
            let out = (!before.is_null()
                && unsafe {
                    DuplicateHandle(
                        GetCurrentProcess(),
                        before,
                        GetCurrentProcess(),
                        &raw mut dup,
                        0,
                        0,
                        DUPLICATE_SAME_ACCESS,
                    )
                } != 0)
                .then(|| File::from(unsafe { OwnedHandle::from_raw_handle(dup as _) }));
            if unsafe { SetStdHandle(STD_ERROR_HANDLE, writer.as_raw_handle() as _) } == 0 {
                return None;
            }
            (Some(before as _), out)
        };
        let copy_to = copy_to.filter(|_| !nowhere);
        let log = file.map(|f| Capped::new(f, tails, HEAD, HALF));
        let sink = Arc::new(Mutex::new(Some(Sink::new(log, copy_to))));
        let redact: Arc<Redact> = Arc::new(redact);
        let (tx, done) = std::sync::mpsc::channel();
        let (s, r) = (sink.clone(), redact.clone());
        std::thread::Builder::new()
            .name("game-log".into())
            .spawn(move || {
                pump(reader, &s, &**r);
                let _ = tx.send(());
            })
            .ok()?;
        Some(StderrTee { saved, writer: Some(writer), done: Some(done), sink, redact })
    }
}

/// Chunks of the game's output waiting for the copy (8 KiB each at most: 1 MiB in all).
const COPY_QUEUE: usize = 128;
/// The longest line held back for its end: past it, what came is redacted and written but its last [`OVERLAP`]
/// bytes, cut at a space or a tab where there is one, so a home folder's path at the cut is still whole in what is
/// held (a game that writes without a newline still reaches its log).
pub const LINE_MAX: usize = 64 << 10;
/// See [`LINE_MAX`]: longer than any path.
pub const OVERLAP: usize = 4096;

/// The whole lines at the front of `held` taken out, each through `redact` (every byte when `all`; past [`LINE_MAX`],
/// all but the overlap): what goes on, or nothing.
fn whole_lines(held: &mut Vec<u8>, redact: &dyn Fn(&[u8]) -> Vec<u8>, all: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(k) = held[from..].iter().position(|&b| b == b'\n') {
        out.extend_from_slice(&redact(&held[from..from + k + 1]));
        from += k + 1;
    }
    if all && from < held.len() {
        out.extend_from_slice(&redact(&held[from..]));
        from = held.len();
    } else if held.len() - from > LINE_MAX {
        let end = held.len() - OVERLAP;
        let cut = held[from..end].iter().rposition(|&b| b == b' ' || b == b'\t').map_or(end, |k| from + k + 1);
        out.extend_from_slice(&redact(&held[from..cut]));
        from = cut;
    }
    held.drain(..from);
    out
}

/// Where the relay's lines go: the log (when there is one) and the copy's queue (when there is a copy), and the line
/// held for its end.
pub struct Sink {
    log: Option<Capped>,
    copy: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    dropped: u64,
    held: Vec<u8>,
}

impl Sink {
    /// Lines to `log` and to `copy_to`, copied by a thread of its own through a bounded queue: a copy reader that is
    /// slow or never reads (a launcher that stopped reading its pipe) never stalls the game. What does not fit in the
    /// queue is dropped and counted, and a line says how much when the copy catches up. A copy reader that went away
    /// gets no more.
    pub fn new(log: Option<Capped>, copy_to: Option<impl std::io::Write + Send + 'static>) -> Sink {
        let copy = copy_to.and_then(|mut out| {
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(COPY_QUEUE);
            std::thread::Builder::new()
                .name("game-log-copy".into())
                .spawn(move || {
                    for b in rx {
                        if out.write_all(&b).is_err() {
                            break;
                        }
                    }
                })
                .ok()
                .map(|_| tx)
        });
        Sink { log, copy, dropped: 0, held: Vec::new() }
    }

    fn send(&mut self, lines: Vec<u8>) {
        if lines.is_empty() {
            return;
        }
        let n = lines.len() as u64;
        if let Some(log) = self.log.as_mut() {
            log.write(&lines);
        }
        let Some(tx) = self.copy.as_ref() else { return };
        if self.dropped > 0 {
            let line = format!(
                "[longshot-builder: {} bytes of the game's output not copied here: this reader was too slow; the log has them]\n",
                self.dropped
            );
            match tx.try_send(line.into_bytes()) {
                Ok(()) => self.dropped = 0,
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    self.dropped += n;
                    return;
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    self.copy = None;
                    return;
                }
            }
        }
        match tx.try_send(lines) {
            Ok(()) => {}
            Err(std::sync::mpsc::TrySendError::Full(_)) => self.dropped += n,
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => self.copy = None,
        }
    }

    /// `b` as it came: its whole lines on.
    pub fn put(&mut self, b: &[u8], redact: &dyn Fn(&[u8]) -> Vec<u8>) {
        self.held.extend_from_slice(b);
        let lines = whole_lines(&mut self.held, redact, false);
        self.send(lines);
    }

    /// The end: the line held, which had no end, on too, and the log finished.
    pub fn finish(mut self, redact: &dyn Fn(&[u8]) -> Vec<u8>) {
        let rest = whole_lines(&mut self.held, redact, true);
        self.send(rest);
        if let Some(log) = self.log.take() {
            log.finish();
        }
    }
}

/// Everything read from `game` put into the sink, at the pace the game writes it, until `game` has ended (every write
/// end closed), then the sink finished; or until another took the sink (the tee's drop, after its wait).
fn pump(mut game: impl std::io::Read, sink: &Mutex<Option<Sink>>, redact: &dyn Fn(&[u8]) -> Vec<u8>) {
    let mut buf = [0u8; 8192];
    loop {
        let n = match game.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        match sink.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            Some(s) => s.put(&buf[..n], redact),
            None => return,
        }
    }
    if let Some(s) = sink.lock().unwrap_or_else(PoisonError::into_inner).take() {
        s.finish(redact);
    }
}

/// [`StderrTee`]'s relay without the standard error's switch: `game` read to its end into `log` and `copy_to`, each
/// line through `redact` (for tests, and the tee's cost measured with the real rule: crash's tests).
pub fn relay(
    game: impl std::io::Read,
    log: Option<Capped>,
    copy_to: Option<impl std::io::Write + Send + 'static>,
    redact: &dyn Fn(&[u8]) -> Vec<u8>,
) {
    pump(game, &Mutex::new(Some(Sink::new(log, copy_to))), redact);
}

impl Drop for StderrTee {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(s) = self.saved.take() {
            use std::os::fd::AsRawFd;
            // SAFETY: dup2 back onto 2 from the copy, which is closed after.
            unsafe { libc::dup2(s.as_raw_fd(), 2) };
        }
        #[cfg(windows)]
        if let Some(h) = self.saved.take() {
            use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, SetStdHandle};
            // SAFETY: the handle that was standard error before.
            unsafe { SetStdHandle(STD_ERROR_HANDLE, h as _) };
        }
        // (the builder's write end closed: the thread ends when the game's copies have closed too)
        drop(self.writer.take());
        if let Some(done) = self.done.take()
            && done.recv_timeout(std::time::Duration::from_secs(2)).is_err()
            && let Some(s) = self.sink.lock().unwrap_or_else(PoisonError::into_inner).take()
        {
            // (a process the game left behind holds the pipe: what came so far is written, the line held with it)
            s.finish(&**self.redact);
        }
    }
}

/// A log of the game folder's opened to be read, not through a symlink (a game-written folder may hold one: Linux
/// `O_NOFOLLOW`, Windows `FILE_FLAG_OPEN_REPARSE_POINT`), and only a plain file.
pub fn open_plain(path: &Path) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x0020_0000); // (FILE_FLAG_OPEN_REPARSE_POINT)
    }
    let f = o.open(path)?;
    if f.metadata()?.is_file() { Ok(f) } else { Err(std::io::Error::other("not a plain file")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runs_before_turn_over_and_the_last_is_redacted() {
        let d = std::env::temp_dir().join(format!("build-core-game-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(NAME), "home /home/ann\n").unwrap();
        std::fs::write(d.join("claysong_log.1.txt"), "older").unwrap();
        let (p, _f) = open(&d, &d.join("state")).unwrap();
        assert_eq!(p, d.join(NAME));
        assert_eq!(
            std::fs::read_to_string(d.join("claysong_log.1.txt")).unwrap(),
            "home /home/ann\n",
            "as it was written"
        );
        assert_eq!(std::fs::read_to_string(d.join("claysong_log.2.txt")).unwrap(), "older");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_copy_reader_that_never_reads_does_not_stall_the_game() {
        let d = std::env::temp_dir().join(format!("build-core-game-log-stall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = File::create(d.join(NAME)).unwrap();
        // (the copy's pipe: its read end is held and never read, so it fills after 64 KiB and every write to it blocks)
        let (_never_read, copy_to) = std::io::pipe().unwrap();
        let (game, mut game_w) = std::io::pipe().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let d2 = d.clone();
        std::thread::spawn(move || {
            relay(game, Some(Capped::new(log, &d2, HEAD, HALF)), Some(copy_to), &|l: &[u8]| l.to_vec());
            let _ = tx.send(());
        });
        let line = [b'x'; 4096];
        let t = std::time::Instant::now();
        for _ in 0..1024 {
            std::io::Write::write_all(&mut game_w, &line).unwrap();
        }
        drop(game_w);
        rx.recv_timeout(std::time::Duration::from_secs(20)).expect("the game's writes stalled");
        assert!(t.elapsed() < std::time::Duration::from_secs(20));
        assert_eq!(std::fs::metadata(d.join(NAME)).unwrap().len(), 4 << 20);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn capped(tag: &str, chunks: &[&[u8]], head: u64, half: u64, clean: bool) -> (String, PathBuf) {
        let d = std::env::temp_dir().join(format!("build-core-game-log-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let t = d.join("state");
        std::fs::create_dir_all(&t).unwrap();
        let mut c = Capped::new(File::create(d.join(NAME)).unwrap(), &t, head, half);
        for b in chunks {
            c.write(b);
        }
        if clean {
            c.finish();
        } else {
            // (the builder killed: the next start joins the tail onto that run's log, now .1)
            drop(c);
            open(&d, &t).unwrap();
            return (std::fs::read_to_string(d.join("claysong_log.1.txt")).unwrap(), d);
        }
        assert!(tail_paths(&t).iter().all(|p| !p.exists()));
        (std::fs::read_to_string(d.join(NAME)).unwrap(), d)
    }

    #[test]
    fn a_log_under_the_cap_is_whole() {
        let (out, d) = capped("whole", &[b"abc", b"def"], 10, 4, true);
        assert_eq!(out, "abcdef");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_log_past_the_cap_keeps_its_head_and_most_recent_tail() {
        let (out, d) = capped("cut", &[b"head-", b"0123456789", b"ab", b"cdefg"], 5, 3, true);
        assert!(out.starts_with("head-\n[longshot-builder: the log is capped: 12 bytes cut here"), "{out}");
        assert!(out.ends_with("the last 5 bytes of the run follow]\ncdefg"), "{out}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_tail_of_a_run_that_did_not_end_cleanly_is_on_disk_and_joined_at_the_next_start() {
        let (out, d) = capped("killed", &[b"hh", b"0123456789abcdef"], 2, 2, false);
        assert!(
            out.starts_with("hh\n[longshot-builder: the log is capped: bytes cut here (the run did not end"),
            "{out}"
        );
        assert!(out.ends_with("]\ncdef"), "{out}");
        assert!(tail_paths(&d.join("state")).iter().all(|p| !p.exists()));
        let _ = std::fs::remove_dir_all(d);
    }

    /// Tail halves the game wrote into its own logs folder are never joined onto its log at the next start: only the
    /// builder's folder's are.
    #[test]
    fn a_tail_the_game_left_in_its_logs_folder_is_never_joined() {
        let d = std::env::temp_dir().join(format!("build-core-game-log-foreign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(NAME), "run\n").unwrap();
        std::fs::write(d.join("claysong_log.tail.txt"), "FAKE builder line").unwrap();
        open(&d, &d.join("state")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("claysong_log.1.txt")).unwrap(), "run\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A stand-in for crash::redact: `/home/ann` out of a line, only when it is whole in it.
    fn ann(l: &[u8]) -> Vec<u8> {
        String::from_utf8_lossy(l).replace("/home/ann", "~").into_bytes()
    }

    fn pumped(tag: &str, writes: &[&[u8]], copy: bool) -> (String, Option<String>) {
        let d = std::env::temp_dir().join(format!("build-core-game-log-lines-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = File::create(d.join(NAME)).unwrap();
        let (game, mut game_w) = std::io::pipe().unwrap();
        let (copy_r, copy_w) = std::io::pipe().unwrap();
        let writes: Vec<Vec<u8>> = writes.iter().map(|w| w.to_vec()).collect();
        let feeder = std::thread::spawn(move || {
            for w in writes {
                std::io::Write::write_all(&mut game_w, &w).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20)); // (two reads, not one)
            }
        });
        let reader = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut { copy_r }, &mut s);
            s
        });
        relay(game, Some(Capped::new(log, &d, HEAD, HALF)), copy.then_some(copy_w), &ann);
        feeder.join().unwrap();
        let copied = copy.then(|| reader.join().unwrap());
        let out = std::fs::read_to_string(d.join(NAME)).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        (out, copied)
    }

    /// The game logs raw: its home folder is out of the log and of the copy, even when one line came in two writes
    /// and the path was cut between them; the last line, with no end, too.
    #[test]
    fn a_home_path_split_across_two_writes_is_still_redacted() {
        let (out, copied) = pumped(
            "split",
            &[b"[hos host] reading /home/a", b"nn/x.nup\nsecond /home/ann", b"\n", b"last /home/ann"],
            true,
        );
        assert_eq!(out, "[hos host] reading ~/x.nup\nsecond ~\nlast ~");
        assert_eq!(copied.as_deref(), Some(out.as_str()));
    }

    #[test]
    fn a_line_with_no_end_is_written_once_it_is_too_long() {
        let long = vec![b'x'; LINE_MAX + 10];
        let (out, _) = pumped("long", &[&long, b"/home/ann\n"], false);
        assert_eq!(out.len(), LINE_MAX + 10 + 2, "the held part, then the next line");
        assert!(out.ends_with("~\n"));
        // (a home path where the 64 KiB cut falls: still whole in what is held, and redacted)
        let mut long = vec![b'x'; LINE_MAX - 2];
        long.extend_from_slice(b" /home/ann/x ");
        long.extend_from_slice(&[b'y'; 100]);
        let (out, _) = pumped("cut", &[&long, b"\n"], false);
        assert!(out.contains(" ~/x ") && !out.contains("/home/ann"), "the path at the cut");
    }

    /// The fresh log is made new: a symlink the game left in its logs folder is moved by the rotation, never written
    /// through.
    #[cfg(unix)]
    #[test]
    fn the_rotation_writes_through_no_symlink() {
        let d = std::env::temp_dir().join(format!("build-core-game-log-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let target = d.join("target.txt");
        std::fs::write(&target, "untouched").unwrap();
        std::os::unix::fs::symlink(&target, d.join(NAME)).unwrap();
        std::fs::write(d.join("state-tail"), "").unwrap();
        let (p, _f) = open(&d, &d.join("state")).unwrap();
        assert!(!std::fs::symlink_metadata(&p).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        assert!(open_plain(&d.join("claysong_log.1.txt")).is_err(), "a symlink is not opened to be read");
        let _ = std::fs::remove_dir_all(&d);
    }
}
