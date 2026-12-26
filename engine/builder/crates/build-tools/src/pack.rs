//! A folder as a tool's archive of ours, the same files giving the same bytes ([`pack`]): a `.tar.zst` of its files
//! (prefix `-`), sorted, every time and owner fixed, each file 0755 when it is executable else 0644, each relative symlink
//! inside it a symlink, by the zstd program at `-19 --long=27`. Only who makes the archives needs it (builder/tools/make.sh,
//! `build-tools make`); the reader of every archive is [`crate::archive`].
//!
//! The tar is GNU tar's format as Python's tarfile wrote it (GNU_FORMAT), byte for byte: the first archives were
//! Python's.

use crate::archive::{BLOCK, sha256_file};
use crate::paths::symlink_inside;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The zstd program's arguments for an archive (`-T0`: zstd's output is the same with any number of threads).
pub const ZSTD_ARGS: [&str; 4] = ["-19", "--long=27", "-T0", "-q"];
const RECORD: usize = 20 * BLOCK;

/// The zstd program: `ZSTD` (a developer's or CI's pinned one, builder/tools/lib.sh), else the first on the PATH.
pub fn zstd() -> Result<PathBuf, String> {
    if let Some(z) = std::env::var_os("ZSTD").filter(|z| !z.is_empty()) {
        return Ok(PathBuf::from(z));
    }
    let name = if cfg!(windows) { "zstd.exe" } else { "zstd" };
    std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()))
        .ok_or_else(|| "no zstd program (builder/tools/make.sh builds the pinned one: ZSTD)".into())
}

// ---- the tar format ----

/// A number in a header field of `digits` bytes: octal digits and a NUL, as tarfile's itn (GNU's base-256 past that).
fn itn(n: u64, digits: usize) -> Vec<u8> {
    if n < 8u64.pow((digits - 1) as u32) {
        let mut v = format!("{n:0width$o}", width = digits - 1).into_bytes();
        v.push(0);
        v
    } else {
        let mut v = vec![0u8; digits];
        v[0] = 0x80;
        for (i, b) in n.to_be_bytes().iter().rev().enumerate() {
            v[digits - 1 - i] = *b;
        }
        v
    }
}

/// A string in a header field of `len` bytes, cut or padded with NULs (tarfile's stn).
fn stn(s: &[u8], len: usize) -> Vec<u8> {
    let mut v = s[..s.len().min(len)].to_vec();
    v.resize(len, 0);
    v
}

/// One header block (tarfile's _create_header, GNU's magic): no device fields but for devices.
fn header(name: &[u8], mode: u32, size: u64, kind: u8, symlink: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(BLOCK);
    b.extend(stn(name, 100));
    b.extend(itn(u64::from(mode & 0o7777), 8));
    b.extend(itn(0, 8));
    b.extend(itn(0, 8));
    b.extend(itn(size, 12));
    b.extend(itn(0, 12));
    b.extend(b"        ");
    b.push(kind);
    b.extend(stn(symlink, 100));
    b.extend(b"ustar  \0");
    b.extend(stn(b"", 32));
    b.extend(stn(b"", 32));
    b.extend(stn(b"", 8));
    b.extend(stn(b"", 8));
    b.extend(stn(b"", 155));
    b.resize(BLOCK, 0);
    let sum: u32 = b.iter().map(|&c| u32::from(c)).sum();
    b[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    b
}

fn padded(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    v.resize(data.len().div_ceil(BLOCK) * BLOCK, 0);
    v
}

/// An entry's headers: GNU's long-name (`L`) and long-symlink (`K`) entries first where a name passes 100 bytes.
fn headers(name: &str, mode: u32, size: u64, kind: u8, symlink: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for (long, k) in [(symlink, b'K'), (name, b'L')] {
        if long.len() > 100 {
            let mut v = long.as_bytes().to_vec();
            v.push(0);
            out.extend(header(b"././@LongLink", 0, v.len() as u64, k, b""));
            out.extend(padded(&v));
        }
    }
    out.extend(header(name.as_bytes(), mode, size, kind, symlink.as_bytes()));
    out
}

/// What a folder holds, for [`pack`]: (relative path, full path), every folder, file and symlink, sorted by path (a symlink to
/// a folder is a symlink, not walked).
pub fn entries(folder: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
        let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for e in read {
            let e = e.map_err(|e| format!("{}: {e}", dir.display()))?;
            let name = e.file_name().into_string().map_err(|n| format!("{}: {n:?} is not UTF-8", dir.display()))?;
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            let path = e.path();
            let real_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            out.push((r.clone(), path.clone()));
            if real_dir {
                walk(&path, &r, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(folder, "", &mut out)?;
    out.sort();
    Ok(out)
}

/// Whether the file `m` is of is executable (Windows: any is).
#[cfg(unix)]
pub fn executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o100 != 0
}

/// Whether the file `m` is of is executable (Windows: any is).
#[cfg(not(unix))]
pub fn executable(_: &std::fs::Metadata) -> bool {
    true // (as Python's os.access(X_OK) on Windows: any file)
}

/// `folder` as a tool's archive at `out`, its files at the top (prefix `-`). Returns (SHA-256, size).
pub fn pack(folder: &Path, out: &Path, mut say: impl FnMut(&str)) -> Result<(String, u64), String> {
    let folder = std::path::absolute(folder).map_err(|e| e.to_string())?;
    let all = entries(&folder)?;
    if !all.iter().any(|(_, p)| std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir())) {
        return Err(format!("{} is empty", folder.display()));
    }
    let tar_path = PathBuf::from(format!("{}.tar.part", out.display()));
    let written = (|| -> Result<(), String> {
        let f = std::fs::File::create(&tar_path).map_err(|e| format!("{}: {e}", tar_path.display()))?;
        let mut t = std::io::BufWriter::new(f);
        let at = std::cell::Cell::new(0usize);
        let put = |t: &mut std::io::BufWriter<std::fs::File>, b: &[u8]| -> Result<(), String> {
            at.set(at.get() + b.len());
            t.write_all(b).map_err(|e| format!("{}: {e}", tar_path.display()))
        };
        for (rel, full) in &all {
            let m = std::fs::symlink_metadata(full).map_err(|e| format!("{}: {e}", full.display()))?;
            if m.file_type().is_symlink() {
                let target = std::fs::read_link(full).map_err(|e| format!("{}: {e}", full.display()))?;
                let target = target.to_str().ok_or_else(|| format!("{rel}: a symlink that is not UTF-8"))?.to_string();
                if !symlink_inside(rel, &target) {
                    return Err(format!("{}: {rel} links outside the folder ({target})", folder.display()));
                }
                put(&mut t, &headers(rel, 0o777, 0, b'2', &target))?;
            } else if m.is_dir() {
                put(&mut t, &headers(&format!("{rel}/"), 0o755, 0, b'5', ""))?;
            } else if m.is_file() {
                let mode = if executable(&m) { 0o755 } else { 0o644 };
                put(&mut t, &headers(rel, mode, m.len(), b'0', ""))?;
                let mut src = std::fs::File::open(full).map_err(|e| format!("{}: {e}", full.display()))?;
                let mut buf = vec![0u8; 1 << 20];
                let mut left = m.len();
                while left > 0 {
                    let n = src.read(&mut buf).map_err(|e| format!("{}: {e}", full.display()))?;
                    if n == 0 {
                        return Err(format!("{}: changed while packed", full.display()));
                    }
                    let n = n.min(left as usize);
                    put(&mut t, &buf[..n])?;
                    left -= n as u64;
                }
                let rest = (BLOCK - (m.len() as usize % BLOCK)) % BLOCK;
                put(&mut t, &vec![0u8; rest])?;
            } else {
                return Err(format!("{}: {rel} is not a file", folder.display()));
            }
        }
        put(&mut t, &[0u8; 2 * BLOCK])?;
        let rest = (RECORD - at.get() % RECORD) % RECORD;
        put(&mut t, &vec![0u8; rest])?;
        t.flush().map_err(|e| format!("{}: {e}", tar_path.display()))
    })()
    .and_then(|()| {
        let output = std::process::Command::new(zstd()?)
            .args(ZSTD_ARGS)
            .arg("-f")
            .arg("-o")
            .arg(out)
            .arg(&tar_path)
            .output()
            .map_err(|e| format!("zstd did not start: {e}"))?;
        for stream in [&output.stdout, &output.stderr] {
            for line in String::from_utf8_lossy(stream).lines() {
                say(line);
            }
        }
        if output.status.success() { Ok(()) } else { Err(format!("zstd failed ({})", output.status)) }
    });
    let _ = std::fs::remove_file(&tar_path);
    written?;
    let (sha, size) = sha256_file(out)?;
    say(&format!("{}: {} entries, {size} bytes, sha256 {sha} (prefix -)", out.display(), all.len()));
    Ok((sha, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_is_python_s_tarfile_s() {
        // (tarfile.TarInfo("a/b.txt"), size 5, mode 0o644, GNU_FORMAT: its 512 bytes' checksum and fields)
        let h = header(b"a/b.txt", 0o644, 5, b'0', b"");
        assert_eq!(&h[100..108], b"0000644\0");
        assert_eq!(&h[124..136], b"00000000005\0");
        assert_eq!(&h[257..265], b"ustar  \0");
        assert!(h[329..345].iter().all(|&c| c == 0), "no device fields");
        let sum: u32 =
            h.iter().enumerate().map(|(i, &c)| if (148..156).contains(&i) { 32 } else { u32::from(c) }).sum();
        assert_eq!(&h[148..156], format!("{sum:06o}\0 ").as_bytes());
        let long = headers(&"x".repeat(120), 0o644, 0, b'0', "");
        assert_eq!((long.len(), long[156]), (3 * BLOCK, b'L'), "a long name: an L header, its name, the header");
        assert_eq!(itn(8u64.pow(11), 12)[0], 0x80, "base-256 past 8 GB");
    }

    #[cfg(unix)]
    #[test]
    fn pack_is_deterministic_with_modes_and_links() {
        use std::os::unix::fs::PermissionsExt;
        if zstd().is_err() {
            return;
        }
        let d = crate::archive::tests::scratch("pack");
        let src = d.join("llvm");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("bin/clang"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(src.join("bin/clang"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(src.join("LICENSE.TXT"), "license").unwrap();
        std::os::unix::fs::symlink("bin", src.join("b")).unwrap();
        let first = pack(&src, &d.join("1.tar.zst"), |_| {}).unwrap();
        let f = std::fs::File::options().write(true).open(src.join("LICENSE.TXT")).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1)).unwrap();
        assert_eq!(pack(&src, &d.join("2.tar.zst"), |_| {}).unwrap(), first, "times are not in it");
        // (read back, the zstd program's 128 MiB window taken)
        std::fs::create_dir(d.join("out")).unwrap();
        let n = crate::archive::unpack_into(&d.join("1.tar.zst"), ".tar.zst", "", &d.join("out"), &crate::Quiet);
        assert_eq!(n, Ok(3));
        let mode = |p: &str| std::fs::metadata(d.join("out").join(p)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode("bin/clang"), mode("LICENSE.TXT")), (0o755, 0o644));
        assert_eq!(std::fs::read_link(d.join("out/b")).unwrap(), Path::new("bin"));
        for target in ["/usr/bin/clang", "../../outside"] {
            std::os::unix::fs::symlink(target, src.join("bad")).unwrap();
            assert!(pack(&src, &d.join("bad.tar.zst"), |_| {}).is_err(), "{target}");
            std::fs::remove_file(src.join("bad")).unwrap();
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
