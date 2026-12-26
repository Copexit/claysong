//! The builder's file service (build_core::files_linux) serving one confined process, for
//! tests/test_builder_files_linux.py: `files_serve_linux <root> <child> [args...]`. It adds the roots (`<root>/game`
//! read, `<root>/game/cache` written, `<root>/game/language.txt` written in place), makes the files' socket pair as the
//! builder does, and starts the child under Landlock (this kernel's ABI, at most the builder's) with the system's
//! folders read and nothing of `<root>`, its end in `CLAYSONG_FILES_FD`; then serves it until it ends. It prints
//! `served <n> roots, child <exit code>` and ends with the child's code.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("files_serve_linux runs on Linux alone");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
fn main() {
    use build_core::files_rules::Access;
    use build_core::sandbox_linux as sl;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        std::process::exit(2);
    }
    let root = std::path::Path::new(&args[1]);
    let mut files = build_core::files_linux::Service::new();
    let ok = files.root(&root.join("game"), Access::Read)
        & files.root(&root.join("game/cache"), Access::Write)
        & files.root(&root.join("game/language.txt"), Access::FileWrite);
    if !ok {
        println!("roots not added");
        std::process::exit(3);
    }
    let abi = sl::landlock_abi().min(sl::ABI_KNOWN);
    if abi < 1 {
        println!("SKIP: no Landlock");
        std::process::exit(77);
    }
    let fs = sl::AbiPlan::new(abi, false).fs;
    #[repr(C)]
    struct Attr {
        fs: u64,
    }
    #[repr(C, packed)]
    struct Beneath {
        access: u64,
        fd: i32,
    }
    let attr = Attr { fs };
    // SAFETY: the attribute is live, of the size given.
    let rs = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &raw const attr, 8usize, 0u32) } as i32;
    assert!(rs >= 0, "landlock_create_ruleset");
    let ro = sl::FS_READ_FILE | sl::FS_READ_DIR | sl::FS_EXECUTE;
    let child = std::fs::canonicalize(&args[2]).unwrap();
    let mut rules: Vec<(std::path::PathBuf, u64)> =
        ["/usr", "/lib", "/lib64", "/bin", "/etc", "/proc", "/sys"].iter().map(|p| (p.into(), ro)).collect();
    rules.push(("/dev".into(), sl::FS_READ_FILE | sl::FS_READ_DIR | sl::FS_WRITE_FILE));
    // (the child program alone: run, never written; nothing else of the test's folder)
    rules.push((child.clone(), sl::FS_EXECUTE | sl::FS_READ_FILE));
    for (p, access) in rules {
        let Ok(f) = std::fs::File::open(&p) else { continue };
        let b = Beneath { access: access & fs, fd: f.as_raw_fd() };
        // SAFETY: the rule is live; read only.
        unsafe { libc::syscall(libc::SYS_landlock_add_rule, rs, 1i32, &raw const b, 0u32) };
    }
    let mut sv = [-1i32; 2];
    // SAFETY: two new descriptors, owned below.
    assert_eq!(
        unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, sv.as_mut_ptr()) },
        0
    );
    // SAFETY: new and owned by nothing else.
    let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) };
    let fd = theirs.as_raw_fd();
    let mut cmd = std::process::Command::new(&child);
    cmd.args(&args[3..]).env("CLAYSONG_FILES_FD", fd.to_string());
    // SAFETY: only async-signal-safe calls on copied integers between the fork and the exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) != 0
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::syscall(libc::SYS_landlock_restrict_self, rs, 0u32) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut c = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            println!("no child ({e})");
            std::process::exit(5);
        }
    };
    drop(theirs); // (the child's now: its end closing ends the service)
    let roots = files.roots();
    let server = std::thread::spawn(move || build_core::files_linux::serve_connection(ours, &files));
    let code = c.wait().ok().and_then(|s| s.code()).unwrap_or(1);
    let _ = server.join();
    println!("served {roots} roots, child {code}");
    std::process::exit(code);
}
