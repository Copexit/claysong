//! The control bridge's endpoint, the builder's (docs/dev/reference/control-bridge.md): with `HOS_CONTROL` set ([`path_for`]), the
//! builder listens where it names, and hands each client's connection to the game over the game's channel
//! (`{"event":"control_client"}`: Linux the socket beside the frame, Windows the pipe's handle duplicated into the
//! game, `"handle"`). The game speaks the bridge's protocol on it (host/control.c, `hos_control_adopt`); it never
//! listens, so a confined game needs no socket folder or pipe of its own, and a Windows container no grant to one.
//!
//! - **Linux**: a Unix socket at the path, made 0600 in a folder of this user's that no one else may write; never
//!   over a file that is not a socket, nor over another game's live one; a client of another user is turned away
//!   (`SO_PEERCRED`).
//! - **Windows**: the named pipe `\\.\pipe\<name>` (the prefix added when missing), its DACL this user's alone,
//!   remote clients refused, the first instance the builder's; each client's instance overlapped, as the game reads
//!   it.

/// The builder takes the control bridge over for the game `cmd` starts: where it listens ([`path_for`]), and
/// `HOS_CONTROL` set in the game's environment to the whole path, so the game turns its side on. After
/// [`crate::game_env::apply`], which takes a player's file's bare name for it.
pub fn take_over(cmd: &mut std::process::Command) -> Option<std::path::PathBuf> {
    let path = path_for(cmd);
    match &path {
        Some(p) => cmd.env("HOS_CONTROL", p),
        None => cmd.env_remove("HOS_CONTROL"),
    };
    path
}

/// `HOS_CONTROL` in the environment of the game `cmd` starts ([`crate::game_env::real`]). A relative path is the
/// game's working folder's ([`crate::game_env::cwd_of`]). `None` when unset, empty or `0`.
#[must_use]
pub fn path_for(cmd: &std::process::Command) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let value = crate::game_env::real(cmd)("HOS_CONTROL").filter(|v| !v.is_empty())?;
    if value == "0" {
        return None;
    }
    let p = PathBuf::from(value);
    if cfg!(windows) || p.is_absolute() {
        return Some(p);
    }
    Some(crate::game_env::cwd_of(cmd).join(p))
}

/// The switches the builder's pads take from the game's (the game's pads are the builder's, crate::pads): the `SDL_*`
/// ones the game's SDL would have, never `SDL_DYNAMIC_API`, which loads code, and the Switch 2 Pro Controller's driver's
/// (`HOS_SWITCH2`, `HOS_SWITCH2_RUMBLE_TEST`: crate::switch2). Those the command sets (its file of switches' among
/// them, [`crate::game_env::apply`]).
#[must_use]
pub fn pad_switches(cmd: &std::process::Command) -> Vec<(String, String)> {
    cmd.get_envs()
        .filter_map(|(k, v)| Some((k.to_str()?, v?.to_str()?)))
        .filter(|(k, _)| {
            (k.starts_with("SDL_") && *k != "SDL_DYNAMIC_API")
                || matches!(*k, "HOS_SWITCH2" | "HOS_SWITCH2_RUMBLE_TEST")
        })
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// A client's connection, for the game: Linux its socket; Windows its pipe instance.
pub type Client = std::fs::File;

/// Why the endpoint could not be made (logged; the game then has no bridge).
pub type Why = String;

#[cfg(unix)]
mod os {
    use super::Why;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    /// The socket's folder: this user's and writable by no one else.
    fn folder_private(path: &Path) -> Result<(), Why> {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let m = std::fs::metadata(dir).map_err(|e| format!("{}: the socket's folder: {e}", dir.display()))?;
        // SAFETY: a plain call.
        #[allow(unsafe_code)]
        let me = unsafe { libc::getuid() };
        if !m.is_dir() || m.uid() != me || m.mode() & 0o022 != 0 {
            return Err(format!(
                "{}: the socket's folder must be this user's and writable by no one else (mode {:03o})",
                dir.display(),
                m.mode() & 0o777
            ));
        }
        Ok(())
    }

    /// The listening socket at `path`.
    pub fn listen(path: &Path) -> Result<UnixListener, Why> {
        folder_private(path)?;
        if let Ok(m) = std::fs::symlink_metadata(path) {
            use std::os::unix::fs::FileTypeExt;
            if !m.file_type().is_socket() {
                return Err(format!("{} is there and is not a socket: not replaced", path.display()));
            }
            if UnixStream::connect(path).is_ok() {
                return Err(format!("{}: another game listens there", path.display()));
            }
            let _ = std::fs::remove_file(path);
        }
        let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(l)
    }

    /// Clients, one at a time, until `done`: each one of this user's given to `take`.
    pub fn serve(l: UnixListener, path: &Path, done: &dyn Fn() -> bool, take: &dyn Fn(super::Client)) {
        let _ = l.set_nonblocking(true);
        while !done() {
            match l.accept() {
                Ok((s, _)) => {
                    if peer_uid(&s) == Some(my_uid()) {
                        let _ = s.set_nonblocking(true);
                        take(std::fs::File::from(std::os::fd::OwnedFd::from(s)));
                    } else {
                        eprintln!("control: a client of another user turned away");
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
        let _ = std::fs::remove_file(path);
    }

    #[allow(unsafe_code)]
    fn my_uid() -> u32 {
        // SAFETY: a plain call.
        unsafe { libc::getuid() }
    }

    #[allow(unsafe_code)]
    fn peer_uid(s: &UnixStream) -> Option<u32> {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: getsockopt writes at most len bytes into cred.
        let r = unsafe {
            libc::getsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut cred).cast(), &raw mut len)
        };
        (r == 0).then_some(cred.uid)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use super::Why;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::path::Path;
    use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    /// The pipe's name and its security: this user's alone (the owner's rights: `OW`).
    pub struct Endpoint {
        name: Vec<u16>,
        first: std::cell::Cell<bool>,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn listen(path: &Path) -> Result<Endpoint, Why> {
        let p = path.to_string_lossy();
        let name = if p.starts_with(r"\\.\pipe\") { p.into_owned() } else { format!(r"\\.\pipe\{p}") };
        Ok(Endpoint { name: wide(&name), first: std::cell::Cell::new(true) })
    }

    /// One instance, waited on until a client connects or `done`: the client's, or `None`.
    fn one(e: &Endpoint, done: &dyn Fn() -> bool) -> Option<OwnedHandle> {
        let sddl = wide(&super::sddl(std::env::var("HOS_CONTROL_PEER_SID").ok().as_deref()));
        let mut sd = std::ptr::null_mut();
        // SAFETY: a valid SDDL string; the descriptor is freed below.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return None;
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let first = if e.first.replace(false) { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        // SAFETY: plain calls with live arguments.
        let h = unsafe {
            CreateNamedPipeW(
                e.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                &sa,
            )
        };
        // SAFETY: the descriptor LocalAlloc'd above.
        unsafe { LocalFree(sd) };
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: a new handle, owned from now.
        let pipe = unsafe { OwnedHandle::from_raw_handle(h) };
        // SAFETY: a new event; owned below.
        let ev = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if ev.is_null() {
            return None;
        }
        // SAFETY: as above.
        let _ev = unsafe { OwnedHandle::from_raw_handle(ev) };
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = ev;
        use std::os::windows::io::AsRawHandle;
        // SAFETY: the pipe and ov live across the wait below, which ends the I/O before either goes.
        let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), &mut ov) } != 0
            || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if !connected {
            loop {
                // SAFETY: the event, live.
                if unsafe { WaitForSingleObject(ev, 100) } == 0 {
                    break;
                }
                if done() {
                    return None; // (the pipe's close ends the pending connect)
                }
            }
            let mut n = 0u32;
            // SAFETY: the I/O ov names, finished.
            if unsafe { GetOverlappedResult(pipe.as_raw_handle(), &ov, &mut n, 0) } == 0 {
                return None;
            }
        }
        Some(pipe)
    }

    pub fn serve(e: Endpoint, _path: &Path, done: &dyn Fn() -> bool, take: &dyn Fn(super::Client)) {
        while !done() {
            match one(&e, done) {
                Some(h) => take(std::fs::File::from(h)),
                None if done() => break,
                None => std::thread::sleep(std::time::Duration::from_millis(200)),
            }
        }
    }
}

/// A `HOS_CONTROL_PEER_SID` the pipe lets in too: one user's SID as Windows writes it (`S-1-5-21-` and four numbers,
/// the last, the RID, 1000 or more: never a well-known account or group); `None` for anything else.
#[must_use]
pub fn peer_sid_ok(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("S-1-5-21-") else { return false };
    let parts: Vec<&str> = rest.split('-').collect();
    parts.len() == 4
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.len() <= 10
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p.len() == 1 || !p.starts_with('0'))
        })
        && parts[3].parse::<u64>().is_ok_and(|rid| (1000..=u64::from(u32::MAX)).contains(&rid))
        && parts[..3].iter().all(|p| p.parse::<u64>().is_ok_and(|v| v <= u64::from(u32::MAX)))
}

/// The pipe's DACL: its owner's (this user's) alone, and `peer`'s (read and write, a client's) when it is one user's
/// ([`peer_sid_ok`]; a refused one is logged).
#[must_use]
pub fn sddl(peer: Option<&str>) -> String {
    match peer.filter(|p| !p.is_empty()) {
        Some(p) if peer_sid_ok(p) => format!("D:P(A;;GA;;;OW)(A;;GRGW;;;{p})"),
        Some(_) => {
            eprintln!("control: HOS_CONTROL_PEER_SID refused: not one user's SID; the pipe stays this user's alone");
            "D:P(A;;GA;;;OW)".into()
        }
        None => "D:P(A;;GA;;;OW)".into(),
    }
}

/// The endpoint at `path` served on a thread of its own until `done`, each client given to `take`; why not, when it
/// cannot be made.
pub fn start(
    path: &std::path::Path,
    done: impl Fn() -> bool + Send + 'static,
    take: impl Fn(Client) + Send + 'static,
) -> Result<(), Why> {
    let l = os::listen(path)?;
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .name("control-bridge".into())
        .spawn(move || os::serve(l, &path, &done, &take))
        .map(|_| ())
        .map_err(|e| format!("its thread: {e}"))
}

/// Windows: `client`'s handle duplicated into the game's process `pid`: its value there.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn into_game(client: &Client, pid: u32) -> Option<u64> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};
    if pid == 0 {
        return None;
    }
    // SAFETY: plain calls; the process handle is owned below.
    let game = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
    if game.is_null() {
        return None;
    }
    // SAFETY: a handle this function opened.
    let game = unsafe { OwnedHandle::from_raw_handle(game) };
    let mut there: HANDLE = std::ptr::null_mut();
    // SAFETY: the client's handle, duplicated into the game; the builder's copy closes with `client`.
    let ok = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            client.as_raw_handle(),
            game.as_raw_handle(),
            &mut there,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    (ok != 0 && !there.is_null()).then_some(there as usize as u64)
}

#[cfg(test)]
mod sid_tests {
    use super::*;

    #[test]
    fn a_peer_is_one_users_sid() {
        assert!(peer_sid_ok("S-1-5-21-1-2-3-1001"));
        for bad in [
            "S-1-1-0",
            "S-1-5-32-544",
            "S-1-5-21-1-2-3-500",
            "S-1-5-21-1-2-1001",
            "S-1-5-21-01-2-3-1001",
            "S-1-5-21-1-2-3-1001)(A;;GA;;;WD",
        ] {
            assert!(!peer_sid_ok(bad), "{bad}");
        }
        // (the well-known groups and accounts, an SDDL alias, a domain's groups (RID below 1000), odd forms)
        for bad in [
            "",
            "WD",
            "AU",
            "BU",
            "BA",
            "S-1-5-11",
            "S-1-5-32-545",
            "S-1-5-18",
            "S-1-15-2-1",
            "S-1-5-21-1-2-3-513",
            "S-1-5-21-1-2-3-4-1001",
            " S-1-5-21-1-2-3-1001",
            "S-1-5-21-1-2-3-1001 ",
            "s-1-5-21-1-2-3-1001",
            "S-1-5-21-1-2-3-1001;",
            "S-1-5-21-1-2-3-4294967296",
            "S-1-5-21-4294967296-2-3-1001",
        ] {
            assert!(!peer_sid_ok(bad), "{bad}");
        }
        assert_eq!(sddl(Some("S-1-5-21-1-2-3-1001")), "D:P(A;;GA;;;OW)(A;;GRGW;;;S-1-5-21-1-2-3-1001)");
        assert_eq!(sddl(None), "D:P(A;;GA;;;OW)");
        assert_eq!(sddl(Some("")), "D:P(A;;GA;;;OW)");
        assert_eq!(sddl(Some("S-1-1-0")), "D:P(A;;GA;;;OW)", "a refused peer: the pipe stays this user's alone");
        assert_eq!(sddl(Some("S-1-5-21-1-2-3-1001)(A;;GA;;;WD")), "D:P(A;;GA;;;OW)", "no ACE slipped in");
    }
}

/// The pipe as a client sees it: the name the builder's (another first instance refused), its DACL protected and
/// this user's alone, the client handed over.
#[cfg(all(test, windows))]
#[allow(unsafe_code)]
mod pipe_tests {
    use super::*;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, PSECURITY_DESCRIPTOR, SE_DACL_PROTECTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, READ_CONTROL,
    };
    use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, WaitNamedPipeW};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Under Wine (its ntdll's `wine_get_version`).
    fn wine() -> bool {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // SAFETY: plain calls with NUL-ended names.
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
        }
    }

    #[test]
    fn the_pipe_is_the_builder_s_and_this_user_s_alone() {
        let name = format!(r"\\.\pipe\claysong-control-test-{}", std::process::id());
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        start(
            std::path::Path::new(&name),
            move || s.load(std::sync::atomic::Ordering::SeqCst),
            move |c| {
                let _ = tx.send(c);
            },
        )
        .unwrap();
        let w = wide(&name);
        // (Windows' WaitNamedPipeW returns at once while no instance has the name: the serving thread may not have made
        // it yet, so each try that finds none waits before the next)
        let up = || {
            // SAFETY: a live name; waits for the builder's instance.
            let there = unsafe { WaitNamedPipeW(w.as_ptr(), 50) } != 0;
            if !there {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            there
        };
        assert!((0..100).any(|_| up()), "the builder's instance");
        // SAFETY: plain calls with live arguments; a handle made is closed.
        let squat = unsafe {
            CreateNamedPipeW(
                w.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE,
                1,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        let err = unsafe { GetLastError() };
        if squat != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(squat) };
        }
        // (Wine makes the instance all the same, saying ERROR_ALREADY_EXISTS: Windows' refusal is checked on Windows)
        assert!(
            (squat == INVALID_HANDLE_VALUE && err == ERROR_ACCESS_DENIED) || (wine() && err == ERROR_ALREADY_EXISTS),
            "another first instance refused (error {err})"
        );
        // SAFETY: as above.
        let client = unsafe {
            CreateFileW(
                w.as_ptr(),
                0xC000_0000 | READ_CONTROL,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        assert!(client != INVALID_HANDLE_VALUE, "a client of this user's connects");
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: the client's live handle; sd freed below.
        let got = unsafe {
            GetSecurityInfo(
                client,
                SE_KERNEL_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        assert_eq!(got, 0);
        let (mut control, mut revision) = (0u16, 0u32);
        // SAFETY: the descriptor GetSecurityInfo gave.
        assert!(unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut revision) } != 0);
        assert!(control & SE_DACL_PROTECTED != 0, "the DACL protected");
        // (this user's, and HOS_CONTROL_PEER_SID's when the run's environment has a valid one: the pipe reads it)
        let peer = std::env::var("HOS_CONTROL_PEER_SID").is_ok_and(|p| peer_sid_ok(&p));
        assert_eq!(
            // SAFETY: the DACL inside sd, live until it is freed.
            unsafe { (*dacl).AceCount },
            1 + u16::from(peer),
            "this user's ACE, and the peer's only with a valid HOS_CONTROL_PEER_SID"
        );
        unsafe { LocalFree(sd) };
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "the client handed over");
        unsafe { CloseHandle(client) };
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_socket_is_made_private_and_a_client_handed_over() {
        // (a socket's path is at most 107 bytes: a long temporary folder, as the job queue's, gives way to /tmp)
        let name = format!("build-driver-control-{}", std::process::id());
        let d = std::env::temp_dir().join(&name);
        let d = if d.as_os_str().len() > 80 { std::path::Path::new("/tmp").join(name) } else { d };
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        let sock = d.join("ctl.sock");
        std::fs::write(d.join("file"), "x").unwrap();
        assert!(start(&d.join("file"), || true, |_| {}).is_err(), "never over a file that is not a socket");
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        start(&sock, move || s.load(std::sync::atomic::Ordering::SeqCst), move |c| tx.send(c).unwrap()).unwrap();
        assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o600);
        let _client = std::os::unix::net::UnixStream::connect(&sock).unwrap();
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_ok(), "the client handed over");
        assert_eq!(std::fs::read_to_string(d.join("file")).unwrap(), "x", "the file left alone");
        assert!(start(&sock, || true, |_| {}).is_err(), "never over another game's live socket");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A folder others can write to (a shared /tmp, or one its group may write) is refused: another user could put a
    /// symlink or a socket of theirs where the builder binds.
    #[test]
    fn a_socket_folder_others_can_write_to_is_refused() {
        let d = std::env::temp_dir().join(format!("build-core-control-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for mode in [0o777, 0o730] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(start(&d.join("ctl.sock"), || true, |_| {}).is_err(), "mode {mode:o}");
            assert!(std::fs::symlink_metadata(d.join("ctl.sock")).is_err(), "nothing made there");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A player's file's `HOS_CONTROL` reaches the game only through the environment the builder sets.
    #[test]
    fn the_builder_sets_hos_control_in_the_game_s_environment() {
        let d = std::env::temp_dir().join(format!("build-core-take-over-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("profile")).unwrap();
        std::fs::write(d.join("profile/claysong_env.txt"), "HOS_CONTROL=ctl\n").unwrap();
        let env = |c: &std::process::Command, n: &str| {
            c.get_envs().find(|(k, _)| *k == n).and_then(|(_, v)| v.map(std::ffi::OsStr::to_os_string))
        };
        let mut c = std::process::Command::new(d.join("game"));
        c.current_dir(&d)
            .env("LONGSHOT_PROFILE", d.join("profile"))
            .env_remove("HOS_CONTROL")
            .env_remove("HOS_ENV_FILE");
        crate::game_env::apply(&mut c, &mut |_| {});
        assert_eq!(take_over(&mut c), Some(d.join("ctl")));
        assert_eq!(env(&c, "HOS_CONTROL"), Some(d.join("ctl").into()));
        let mut c = std::process::Command::new(d.join("game"));
        c.current_dir(&d).env("LONGSHOT_PROFILE", d.join("profile")).env("HOS_CONTROL", "0");
        assert_eq!(take_over(&mut c), None);
        assert!(c.get_envs().any(|(k, v)| k == "HOS_CONTROL" && v.is_none()), "off: the game is not told one");
        let _ = std::fs::remove_dir_all(&d);
    }
}
