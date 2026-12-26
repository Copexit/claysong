//! Archives read and unpacked safely, in Rust alone (no tar, zstd, xz or unzip program): a tool's `.tar.zst` (its
//! window is 128 MiB, the zstd program's `--long=27`), `.tar.xz`, `.tar.gz` or `.zip`, and a commit's source
//! ([`crate::source`]). Nothing is written outside the folder nor through a symlink, no name twice, a cap on what is
//! unpacked.

use crate::Host;
use crate::paths::{symlink_inside, long, member_ok, through_symlink};
use sha2::{Digest, Sha256};
use std::io::{BufReader, Read, Write};
use std::path::Path;

/// A tar's block.
pub const BLOCK: usize = 512;
/// The most a tool's archive may unpack to.
const MAX_TOOL: u64 = 6 << 30;
/// The largest zstd window read (the tools' is 128 MiB).
const MAX_WINDOW: u64 = 256 << 20;
/// The most one tar header's own data (a long name, pax's records) may be.
const MAX_HEADER: u64 = 1 << 20;

/// A file's SHA-256 (lower-case hex) and size.
pub fn sha256_file(path: &Path) -> Result<(String, u64), String> {
    let at = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut f = std::fs::File::open(path).map_err(at)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 18];
    let mut size = 0u64;
    loop {
        match f.read(&mut buf).map_err(at)? {
            0 => break,
            n => {
                h.update(&buf[..n]);
                size += n as u64;
            }
        }
    }
    Ok((hex(&h.finalize()), size))
}

/// A text's SHA-256, lower-case hex.
pub fn sha256_text(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// One entry of a tar stream, its data unread ([`Reader::data`], [`Reader::skip`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its path as the archive names it (GNU's long name or pax's `path` taken in).
    pub name: String,
    /// Its type flag: `b'0'` a file (a NUL or `7` flag read as one), `b'5'` a folder, `b'2'` a symlink, ...
    pub kind: u8,
    /// Its mode bits.
    pub mode: u32,
    /// Its data's size.
    pub size: u64,
    /// A symlink's target.
    pub symlink: String,
}

fn field_str(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn field_num(b: &[u8]) -> Result<u64, String> {
    if b[0] & 0x80 != 0 {
        return Ok(b[1..].iter().fold(0u64, |n, &c| (n << 8) | u64::from(c)));
    }
    let s = field_str(b);
    let s = s.trim_matches(|c: char| c == ' ' || c == '\0');
    if s.is_empty() { Ok(0) } else { u64::from_str_radix(s, 8).map_err(|_| format!("a bad number in a header: {s:?}")) }
}

/// The records of a pax header's data (`<its length> <key>=<value>\n` each), in order. A length that does not cover
/// its own digits and space, or runs past the data, is refused, never read past.
fn pax_records(data: &[u8]) -> Result<Vec<(String, String)>, String> {
    let text = String::from_utf8_lossy(data).into_owned();
    let mut rest = text.as_str();
    let mut out = Vec::new();
    while let Some((len, _)) = rest.split_once(' ') {
        let n: usize = len.parse().map_err(|_| "a bad pax header".to_string())?;
        let rec = rest.get(..n).filter(|_| n > len.len() + 1).ok_or("a bad pax header")?;
        let kv = rec.get(len.len() + 1..).ok_or("a bad pax header")?.trim_end_matches('\n');
        if let Some((k, v)) = kv.split_once('=') {
            out.push((k.to_string(), v.to_string()));
        }
        rest = &rest[n..];
    }
    Ok(out)
}

/// A tar stream's entries: GNU's long names and links and pax's `path` and `linkpath` taken in; pax's global
/// records (git archive's `comment`, the commit) kept in [`Reader::globals`].
pub struct Reader<R: Read> {
    /// The stream, at the next header or at the current entry's data.
    pub r: R,
    /// The pax global header's records read so far (`g` entries), in order.
    pub globals: Vec<(String, String)>,
}

impl<R: Read> Reader<R> {
    /// A reader of the tar stream `r`.
    pub fn new(r: R) -> Reader<R> {
        Reader { r, globals: Vec::new() }
    }

    /// A header's own data (a long name, pax's records), read whole, and its padding skipped.
    fn data(&mut self, size: u64) -> Result<Vec<u8>, String> {
        if size > MAX_HEADER {
            return Err("a header's size".into());
        }
        let mut v = vec![0u8; size as usize];
        self.r.read_exact(&mut v).map_err(|e| e.to_string())?;
        self.skip_pad(size)?;
        Ok(v)
    }

    /// The current entry's data (`size` bytes: [`Entry::size`]) copied into `out`, and its padding skipped.
    pub fn copy_to(&mut self, size: u64, out: &mut impl Write) -> Result<(), String> {
        let got = std::io::copy(&mut (&mut self.r).take(size), out).map_err(|e| e.to_string())?;
        if got != size {
            return Err("cut short".into());
        }
        self.skip_pad(size)
    }

    /// The current entry's data (`size` bytes) passed over, with its padding.
    pub fn skip(&mut self, size: u64) -> Result<(), String> {
        self.copy_to(size, &mut std::io::sink())
    }

    fn skip_pad(&mut self, size: u64) -> Result<(), String> {
        let pad = (BLOCK - (size % BLOCK as u64) as usize) % BLOCK;
        self.r.read_exact(&mut [0u8; BLOCK][..pad]).map_err(|e| e.to_string())
    }

    /// The next entry, or none at the end (the first block of zeros).
    #[allow(clippy::should_implement_trait, reason = "fallible: not an Iterator's next")]
    pub fn next(&mut self) -> Result<Option<Entry>, String> {
        let (mut long_name, mut long_symlink) = (None, None);
        loop {
            let mut h = [0u8; BLOCK];
            let mut got = 0;
            while got < BLOCK {
                match self.r.read(&mut h[got..]) {
                    Ok(0) => break,
                    Ok(n) => got += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            if got == 0 {
                return Ok(None);
            }
            if got < BLOCK {
                return Err("cut short".into());
            }
            if h.iter().all(|&c| c == 0) {
                return Ok(None);
            }
            let sum: u64 =
                h.iter().enumerate().map(|(i, &c)| if (148..156).contains(&i) { 32 } else { u64::from(c) }).sum();
            if field_num(&h[148..156])? != sum {
                return Err("a header whose checksum is wrong".into());
            }
            let size = field_num(&h[124..136])?;
            match h[156] {
                b'L' => long_name = Some(field_str(&self.data(size)?)),
                b'K' => long_symlink = Some(field_str(&self.data(size)?)),
                b'x' => {
                    for (k, v) in pax_records(&self.data(size)?)? {
                        match k.as_str() {
                            "path" => long_name = Some(v),
                            "linkpath" => long_symlink = Some(v),
                            _ => {}
                        }
                    }
                }
                b'g' => {
                    let records = pax_records(&self.data(size)?)?;
                    self.globals.extend(records);
                }
                kind => {
                    let mut name = field_str(&h[0..100]);
                    let prefix = field_str(&h[345..500]);
                    if &h[257..263] == b"ustar\0" && !prefix.is_empty() {
                        name = format!("{prefix}/{name}");
                    }
                    return Ok(Some(Entry {
                        name: long_name.unwrap_or(name),
                        kind: if matches!(kind, 0 | b'7') { b'0' } else { kind },
                        mode: field_num(&h[100..108])? as u32,
                        size,
                        symlink: long_symlink.unwrap_or_else(|| field_str(&h[157..257])),
                    }));
                }
            }
        }
    }
}

/// Where an archive's members go, and how much of them is left to write.
struct Into<'a> {
    archive: &'a Path,
    lead: &'a str,
    dest: &'a Path,
    left: u64,
    written: u64,
}

impl Into<'_> {
    /// `name`'s path under the folder, checked and with its parents made; none for a member that is not under the
    /// prefix, or a Rust part's `manifest.in` (what its own installer reads).
    fn place(&mut self, name: &str, size: u64) -> Result<Option<(String, std::path::PathBuf)>, String> {
        let Some(rel) = name.strip_prefix(self.lead).filter(|r| !r.is_empty() && *r != "manifest.in") else {
            return Ok(None);
        };
        let bad = |what: &str| Err(format!("{}: {name} {what}", self.archive.display()));
        if !member_ok(rel) {
            return bad("leaves the folder");
        }
        if through_symlink(self.dest, rel).is_some_and(|l| l != rel) {
            return bad("goes through a symlink");
        }
        let out = long(&self.dest.join(rel));
        if std::fs::symlink_metadata(&out).is_ok() {
            return bad("is there twice");
        }
        if size > self.left {
            return bad("makes it unpack to too much");
        }
        self.left -= size;
        self.written += 1;
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        Ok(Some((rel.to_string(), out)))
    }

    /// A whole tar stream's members.
    fn tar(&mut self, stream: impl Read, host: &dyn Host) -> Result<(), String> {
        let mut t = Reader::new(BufReader::with_capacity(1 << 20, stream));
        let at = |e: String, a: &Path| format!("{}: {e}", a.display());
        while let Some(m) = t.next().map_err(|e| at(e, self.archive))? {
            host.go_on()?;
            if m.kind == b'5' {
                t.skip(m.size).map_err(|e| at(e, self.archive))?;
                continue;
            }
            let size = if m.kind == b'0' { m.size } else { 0 };
            let Some((rel, out)) = self.place(&m.name, size)? else {
                t.skip(m.size).map_err(|e| at(e, self.archive))?;
                continue;
            };
            match m.kind {
                b'0' => {
                    let mut f = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
                    t.copy_to(m.size, &mut f).map_err(|e| at(e, self.archive))?;
                    executable(&out, m.mode & 0o111 != 0)?;
                }
                b'2' => {
                    if !symlink_inside(&rel, &m.symlink) {
                        return Err(format!("{}: {rel} links outside the folder ({})", self.archive.display(), m.symlink));
                    }
                    symlink(&m.symlink, &out)?;
                }
                _ => return Err(format!("{}: {rel} is neither a file, a folder nor a symlink", self.archive.display())),
            }
        }
        // (to its end: the decoder's own check of the whole stream is there)
        std::io::copy(&mut t.r, &mut std::io::sink()).map_err(|e| at(e.to_string(), self.archive))?;
        Ok(())
    }

    fn zip(&mut self, file: std::fs::File, host: &dyn Host) -> Result<(), String> {
        let at = |e: String, a: &Path| format!("{}: {e}", a.display());
        let mut z = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| at(e.to_string(), self.archive))?;
        for i in 0..z.len() {
            host.go_on()?;
            let mut m = z.by_index(i).map_err(|e| at(e.to_string(), self.archive))?;
            if m.is_dir() {
                continue;
            }
            let name = m.name().map_err(|e| at(e.to_string(), self.archive))?.to_string();
            if m.is_symlink() {
                return Err(at(format!("{name} is a symlink"), self.archive));
            }
            let Some((_, out)) = self.place(&name, m.size())? else { continue };
            let mut f = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            // (no more than its header says, whatever its data inflates to)
            let size = m.size();
            let got =
                std::io::copy(&mut (&mut m).take(size + 1), &mut f).map_err(|e| at(e.to_string(), self.archive))?;
            if got != size {
                return Err(at(format!("{name} is not the size it says"), self.archive));
            }
            executable(&out, m.unix_mode().is_some_and(|b| b & 0o111 != 0))?;
        }
        Ok(())
    }
}

fn symlink(target: &str, out: &Path) -> Result<(), String> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, out).map_err(|e| format!("{}: {e}", out.display()));
    #[cfg(not(unix))]
    Err(format!("{}: a symlink ({target}), on a system that unpacks none", out.display()))
}

/// `out` made executable or not (Unix).
pub(crate) fn executable(out: &Path, yes: bool) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if yes { 0o755 } else { 0o644 };
        std::fs::set_permissions(out, std::fs::Permissions::from_mode(mode))
            .map_err(|e| format!("{}: {e}", out.display()))?;
    }
    #[cfg(not(unix))]
    let _ = (out, yes);
    Ok(())
}

/// `archive`'s members (of the kind `ext` says: [`crate::lock::EXTS`]) under the prefix `lead` ([`Part::lead`]) into `dest`, a folder that is there: how many
/// files and links. A file keeps whether it is executable, and a symlink stays a symlink, relative and inside `dest`.
///
/// [`Part::lead`]: crate::lock::Part::lead
pub fn unpack_into(archive: &Path, ext: &str, lead: &str, dest: &Path, host: &dyn Host) -> Result<u64, String> {
    let file = std::fs::File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let mut to = Into { archive, lead, dest, left: MAX_TOOL, written: 0 };
    let buffered = |f| BufReader::with_capacity(1 << 20, f);
    match ext {
        ".zip" => to.zip(file, host)?,
        ".tar.gz" => to.tar(flate2::read::GzDecoder::new(buffered(file)), host)?,
        ".tar.zst" => {
            let z = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(buffered(file), MAX_WINDOW)
                .map_err(|e| format!("{}: {e}", archive.display()))?;
            to.tar(z, host)?;
        }
        ".tar.xz" => {
            // (the xz decoded on a thread of its own, into the pipe the tar is read from)
            let (rx, mut tx) = std::io::pipe().map_err(|e| e.to_string())?;
            std::thread::scope(|s| {
                let decode = s.spawn(move || lzma_rs::xz_decompress(&mut buffered(file), &mut tx));
                let read = to.tar(rx, host);
                // (refused, the pipe is closed and the decoder stops on it)
                let decoded = decode.join().map_err(|_| format!("{}: the xz decoder stopped", archive.display()))?;
                read?;
                decoded.map_err(|e| format!("{}: not an xz archive ({e})", archive.display()))
            })?;
        }
        other => return Err(format!("{}: no archive of a kind read here ({other})", archive.display())),
    }
    if to.written == 0 {
        return Err(format!("{} has nothing under {lead}", archive.display()));
    }
    Ok(to.written)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    pub(crate) fn header(name: &str, kind: u8, size: usize, mode: u32, symlink: &str) -> Vec<u8> {
        let mut h = vec![0u8; BLOCK];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..108].copy_from_slice(format!("{mode:07o}\0").as_bytes());
        h[108..116].copy_from_slice(b"0000000\0");
        h[116..124].copy_from_slice(b"0000000\0");
        h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[156] = kind;
        h[157..157 + symlink.len()].copy_from_slice(symlink.as_bytes());
        h[257..263].copy_from_slice(b"ustar\0");
        h[263..265].copy_from_slice(b"00");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        h
    }

    /// One tar entry: `(name, kind, data, mode)`; a symlink's data is its target, kind `g`'s a pax global header's records.
    pub(crate) type Item<'a> = (&'a str, u8, &'a [u8], u32);

    pub(crate) fn tar_of(items: &[Item<'_>]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, kind, data, mode) in items {
            let (data, symlink) = if *kind == b'2' { (&b""[..], std::str::from_utf8(data).unwrap()) } else { (*data, "") };
            tar.extend(header(name, *kind, data.len(), *mode, symlink));
            tar.extend_from_slice(data);
            tar.resize(tar.len().div_ceil(BLOCK) * BLOCK, 0);
        }
        tar.extend(vec![0u8; 2 * BLOCK]);
        tar
    }

    pub(crate) fn packed(ext: &str, tar: &[u8]) -> Vec<u8> {
        match ext {
            ".tar.gz" => {
                let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                gz.write_all(tar).unwrap();
                gz.finish().unwrap()
            }
            ".tar.xz" => {
                let mut out = Vec::new();
                lzma_rs::xz_compress(&mut &tar[..], &mut out).unwrap();
                out
            }
            _ => ruzstd::encoding::compress_to_vec(tar, ruzstd::encoding::CompressionLevel::Fastest),
        }
    }

    /// A folder of the test's own, apart from any other call's (tests run at once).
    pub(crate) fn scratch(name: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("build-tools-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn unpacked(d: &Path, ext: &str, tar: &[u8], lead: &str) -> Result<u64, String> {
        let a = d.join(format!("a{ext}"));
        std::fs::write(&a, packed(ext, tar)).unwrap();
        let dest = d.join("out");
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        unpack_into(&a, ext, lead, &dest, &crate::Quiet)
    }

    #[test]
    fn each_kind_of_tar_is_unpacked_under_its_prefix() {
        let d = scratch("kinds");
        let tar = tar_of(&[
            ("rustc-1/components", b'0', b"rustc\n", 0o644),
            ("rustc-1/rustc/manifest.in", b'0', b"file:bin/rustc\n", 0o644),
            ("rustc-1/rustc/bin/", b'5', b"", 0o755),
            ("rustc-1/rustc/bin/rustc", b'0', b"\x7fELF", 0o755),
            ("rustc-1/rustc/lib/a.rlib", 0, b"rlib", 0o644),
        ]);
        for ext in [".tar.gz", ".tar.xz", ".tar.zst"] {
            assert_eq!(unpacked(&d, ext, &tar, "rustc-1/rustc/").unwrap(), 2, "{ext}");
            assert_eq!(std::fs::read(d.join("out/bin/rustc")).unwrap(), b"\x7fELF");
            assert!(!d.join("out/manifest.in").exists() && !d.join("out/components").exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |p: &str| std::fs::metadata(d.join("out").join(p)).unwrap().permissions().mode() & 0o777;
                assert_eq!((mode("bin/rustc"), mode("lib/a.rlib")), (0o755, 0o644));
            }
            assert!(unpacked(&d, ext, &tar, "nothing/").unwrap_err().contains("nothing under"));
            std::fs::write(d.join("bad"), b"not an archive").unwrap();
            assert!(unpack_into(&d.join("bad"), ext, "", &d.join("out"), &crate::Quiet).is_err());
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_zip_is_unpacked_and_its_links_refused() {
        let d = scratch("zip");
        let make = |symlink: bool| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let o = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            z.add_directory("bin", o).unwrap();
            z.start_file("bin/glslang.exe", o).unwrap();
            z.write_all(b"MZ").unwrap();
            if symlink {
                z.add_symlink("bin/l", "../../x", o).unwrap();
            }
            z.finish().unwrap().into_inner()
        };
        std::fs::write(d.join("a.zip"), make(false)).unwrap();
        std::fs::create_dir_all(d.join("out")).unwrap();
        assert_eq!(unpack_into(&d.join("a.zip"), ".zip", "", &d.join("out"), &crate::Quiet).unwrap(), 1);
        assert_eq!(std::fs::read(d.join("out/bin/glslang.exe")).unwrap(), b"MZ");
        std::fs::write(d.join("a.zip"), make(true)).unwrap();
        std::fs::create_dir_all(d.join("two")).unwrap();
        let e = unpack_into(&d.join("a.zip"), ".zip", "", &d.join("two"), &crate::Quiet).unwrap_err();
        assert!(e.contains("is a symlink"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_hostile_archive_is_refused() {
        let d = scratch("hostile");
        let cases: &[(&[Item<'_>], &str)] = &[
            (&[("s/../../x", b'0', b"x", 0o644)], "leaves the folder"),
            (&[("s/a\\b", b'0', b"x", 0o644)], "leaves the folder"),
            (&[("s/C:x", b'0', b"x", 0o644)], "leaves the folder"),
            (&[("s/h", b'1', b"", 0o644)], "neither"),
            (&[("s/d", b'3', b"", 0o644)], "neither"),
            (&[("s/a", b'0', b"1", 0o644), ("s/a", b'0', b"2", 0o644)], "twice"),
            #[cfg(unix)]
            (&[("s/l", b'2', b"/etc/passwd", 0o777)], "links outside"),
            #[cfg(unix)]
            (&[("s/l", b'2', b".", 0o777), ("s/l/x", b'0', b"x", 0o644)], "goes through a symlink"),
        ];
        for (items, why) in cases {
            let e = unpacked(&d, ".tar.gz", &tar_of(items), "s/").unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        #[cfg(unix)]
        {
            let tar = tar_of(&[("bin/clang", b'0', b"ELF", 0o755), ("bin/clang++", b'2', b"clang", 0o777)]);
            unpacked(&d, ".tar.zst", &tar, "").unwrap();
            assert_eq!(std::fs::read_link(d.join("out/bin/clang++")).unwrap(), Path::new("clang"));
        }
        // (a header that says more than there is, and a checksum that is wrong)
        let mut tar = tar_of(&[("s/a", b'0', b"abc", 0o644)]);
        tar.truncate(BLOCK + 1);
        assert!(unpacked(&d, ".tar.gz", &tar, "s/").is_err());
        let mut tar = tar_of(&[("s/a", b'0', b"abc", 0o644)]);
        tar[0] ^= 1;
        assert!(unpacked(&d, ".tar.gz", &tar, "").unwrap_err().contains("checksum"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_bad_pax_record_is_refused_not_a_panic_or_a_loop() {
        let tar = |rec: &[u8]| tar_of(&[("././@PaxHeader", b'x', rec, 0o644), ("a", b'0', b"", 0o644)]);
        for rec in [&b"1 x\n"[..], b"0 ", b"99 path=a\n", b"x path=a\n"] {
            let t = tar(rec);
            assert!(Reader::new(&t[..]).next().is_err(), "{:?}", String::from_utf8_lossy(rec));
        }
        let t = tar(b"11 path=ab\n");
        assert_eq!(Reader::new(&t[..]).next().unwrap().unwrap().name, "ab");
    }
}
