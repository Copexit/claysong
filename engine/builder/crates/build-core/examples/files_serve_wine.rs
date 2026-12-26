//! The builder's file service (build_core::files_windows) serving one game-side process, for
//! tests/test_builder_files_wine.py: `files_serve_wine <root> <child.exe>`. It adds the roots (`<root>\game` read,
//! `<root>\game\cache` written, `<root>\game\language.txt` written in place), makes the files pipe as the builder does
//! (build_core::sandbox_windows::pipe_pair), starts the child with the pipe's end inheritable and in
//! `CLAYSONG_BUILDER_PIPES`' files slot, and serves the game's file requests on it as the builder serves the confined game, until
//! the child ends. It prints `served <n>, dropped <k>, child <exit code>` and ends with the child's code.

#[cfg(not(windows))]
fn main() {
    eprintln!("files_serve_wine runs on Windows (or Wine) alone");
    std::process::exit(2);
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn main() {
    use build_core::files_rules::Access;
    use build_core::files_rules::result;
    use build_core::frame;
    use std::io::{Read, Write};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        std::process::exit(2);
    }
    let root = &args[1];
    let mut files = build_core::files_windows::Service::new();
    let ok = files.root(&format!(r"{root}\game"), Access::Read)
        & files.root(&format!(r"{root}\game\cache"), Access::Write)
        & files.root(&format!(r"{root}\game\language.txt"), Access::FileWrite);
    if !ok {
        println!("roots not added");
        std::process::exit(3);
    }
    // (a symlink in the cache that points out of it, when this system can make one)
    let wide = |s: String| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (symlink, target) = (wide(format!(r"{root}\game\cache\esc")), wide(format!(r"{root}\outside")));
    // SAFETY: NUL-ended paths; 1 | 2: a folder's symlink, made unprivileged.
    if unsafe { windows_sys::Win32::Storage::FileSystem::CreateSymbolicLinkW(symlink.as_ptr(), target.as_ptr(), 1 | 2) }
        == 0
    {
        println!("no symlink made ({})", std::io::Error::last_os_error());
    }
    let Ok((server, client)) = build_core::sandbox_windows::pipe_pair() else {
        println!("no pipe");
        std::process::exit(4);
    };
    // SAFETY: our handle, made inheritable for the child (nothing else is started while it runs).
    unsafe { SetHandleInformation(client.as_raw_handle() as HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    let handles = format!(",{:#x}", client.as_raw_handle() as usize); // (the files' slot: the second)
    let mut child = match std::process::Command::new(&args[2]).arg(root).env("CLAYSONG_BUILDER_PIPES", handles).spawn()
    {
        Ok(c) => c,
        Err(e) => {
            println!("no child ({e})");
            std::process::exit(5);
        }
    };
    drop(client); // (the child's now: the service gone breaks its pipe)
    let game = child.as_raw_handle() as HANDLE;
    let mut pipe = std::fs::File::from(server);
    let mut buf = vec![0u8; frame::RECV_CAP];
    let (mut served, mut dropped) = (0, 0);
    while let Ok(n) = pipe.read(&mut buf) {
        if n == 0 {
            break;
        }
        let Ok(f) = frame::parse(&buf[..n], n >= buf.len(), false) else { break };
        if f.ty == 1 {
            // (the greeting, as the builder answers it on the files' slot: the version, then what it serves)
            let mut back = 0i32.to_le_bytes().to_vec();
            back.extend_from_slice(&1u32.to_le_bytes());
            back.extend_from_slice(&(1u32 << 1 | 1 << 13).to_le_bytes());
            let Some(bytes) = frame::put(1 | frame::REPLY, 0, &back) else { break };
            let _ = pipe.write(&bytes);
            continue;
        }
        if f.ty != 13 {
            break;
        }
        let (r, data) = files.serve(game, f.payload);
        let mut payload = r.to_le_bytes().to_vec();
        payload.extend_from_slice(&data);
        let Some(bytes) = frame::put(13 | frame::REPLY, 0, &payload) else { break };
        let _ = pipe.write(&bytes);
        served += 1;
        if r == result::FRAME {
            dropped += 1;
            break; // (as the builder: the connection is done)
        }
    }
    drop(pipe);
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
    println!("served {served}, dropped {dropped}, child {code}");
    std::process::exit(code);
}
