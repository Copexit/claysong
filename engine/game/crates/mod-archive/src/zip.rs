//! The zip format read with every check: the end record, the central directory, each entry's local header, the
//! overlap and name checks of the whole, and an entry's bytes inflated within its limits.
//!
//! The C let miniz find the entries and inflate them, then checked miniz's view against the file's own records. Here
//! the records are read once, by this module, from the end record it checked, so the two views cannot differ: the
//! C's check that miniz's central directory is the one the end record names (a fake end record in a comment could
//! show miniz another archive) holds by construction.

use std::fs::File;
use std::io;

use miniz_oxide::inflate::TINFLStatus;

use crate::crc::{Crc32, crc32};
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

use super::names::{Checked, check_path};
use super::{ArchiveError, EntryProblem, Limits};

const END_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_END_SIG: u32 = 0x0606_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const LOCAL_SIG: u32 = 0x0403_4b50;

/// Where an archive's bytes are: in memory, or a file read in place.
pub(super) enum Source {
    /// Bytes the archive owns.
    Memory(Vec<u8>),
    /// A file, read at offsets.
    File(File),
}

impl Source {
    /// Exactly `buf.len()` bytes at `at`.
    pub(super) fn read_at(&self, at: u64, buf: &mut [u8], length: u64) -> io::Result<()> {
        let short = || io::Error::new(io::ErrorKind::UnexpectedEof, "past the archive's end");
        if at > length || buf.len() as u64 > length - at {
            return Err(short());
        }
        match self {
            Source::Memory(m) => {
                let at = at as usize;
                buf.copy_from_slice(&m[at..at + buf.len()]);
                Ok(())
            }
            #[cfg(unix)]
            Source::File(f) => std::os::unix::fs::FileExt::read_exact_at(f, buf, at),
            #[cfg(windows)]
            Source::File(f) => {
                let mut done = 0;
                while done < buf.len() {
                    let got = std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], at + done as u64)?;
                    if got == 0 {
                        return Err(short());
                    }
                    done += got;
                }
                Ok(())
            }
        }
    }

    /// `n` bytes at `at`, owned.
    pub(super) fn bytes(&self, at: u64, n: usize, length: u64) -> io::Result<Vec<u8>> {
        let mut v = vec![0u8; n];
        self.read_at(at, &mut v, length)?;
        Ok(v)
    }
}

fn le16(p: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([p[at], p[at + 1]])
}
fn le32(p: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]])
}
fn le64(p: &[u8], at: usize) -> u64 {
    u64::from(le32(p, at)) | u64::from(le32(p, at + 4)) << 32
}

/// The central directory, as the end record says.
pub(super) struct End {
    pub cd_ofs: u64,
    pub cd_size: u64,
    pub cd_count: u64,
}

/// The end of central directory record (and Zip64's): the archive is one disk, its record's comment ends the file,
/// no other record's does, and the central directory ends right before it.
pub(super) fn end_record(src: &Source, length: u64) -> Result<End, ArchiveError> {
    // (the record, the longest comment, and Zip64's locator before it)
    const TAIL: u64 = 22 + 0xFFFF + 20;
    let span = length.min(TAIL);
    let tail = src.bytes(length - span, span as usize, length).map_err(|_| ArchiveError::Unreadable)?;
    let ends_file = |at: usize| le32(&tail, at) == END_SIG && at as u64 + 22 + u64::from(le16(&tail, at + 20)) == span;
    if tail.len() < 22 {
        return Err(ArchiveError::NotZip);
    }
    let Some(at) = (0..=tail.len() - 22).rev().find(|&at| ends_file(at)) else {
        return Err(ArchiveError::NotZip);
    };
    // (another record before it whose comment ends the file too, inside this one's comment or before it: two readers
    // could take two different archives from one file)
    if (0..at).rev().any(|other| other + 22 <= tail.len() && ends_file(other)) {
        return Err(ArchiveError::TwoEnds);
    }
    let e = &tail[at..];
    let mut end =
        End { cd_count: u64::from(le16(e, 10)), cd_size: u64::from(le32(e, 12)), cd_ofs: u64::from(le32(e, 16)) };
    // (where the central directory must end: right before this record, or before Zip64's record and locator. miniz
    // took any bytes between as an archive put after other data and moved every offset it read by them, which would
    // unpack other bytes than the ones checked)
    let mut cd_end = length - span + at as u64;
    let (disk, cdisk, here, total) = (le16(e, 4), le16(e, 6), le16(e, 8), le16(e, 10));
    // (Zip64: its own record has the real numbers, taken whenever its locator is there)
    let locator = at >= 20 && le32(&tail, at - 20) == ZIP64_LOCATOR_SIG;
    if locator || [disk, cdisk, here, total].contains(&0xFFFF) || le32(e, 12) == u32::MAX || le32(e, 16) == u32::MAX {
        if !locator {
            return Err(ArchiveError::Zip64NoLocator);
        }
        let l = &tail[at - 20..at];
        if le32(l, 4) != 0 || le32(l, 16) != 1 {
            return Err(ArchiveError::SeveralDisks);
        }
        let z64 = le64(l, 8);
        let z = src.bytes(z64, 56, length).ok().filter(|z| le32(z, 0) == ZIP64_END_SIG);
        let Some(z) = z else { return Err(ArchiveError::Zip64NoEnd) };
        if z64.checked_add(56) != Some(cd_end - 20) {
            return Err(ArchiveError::BetweenDirectoryAndEnd);
        }
        cd_end = z64;
        if le32(&z, 16) != 0 || le32(&z, 20) != 0 || le64(&z, 24) != le64(&z, 32) {
            return Err(ArchiveError::SeveralDisks);
        }
        end = End { cd_count: le64(&z, 32), cd_size: le64(&z, 40), cd_ofs: le64(&z, 48) };
    } else if disk != 0 || cdisk != 0 || here != total {
        return Err(ArchiveError::SeveralDisks);
    }
    if end.cd_ofs > cd_end || end.cd_size != cd_end - end.cd_ofs {
        return Err(ArchiveError::BetweenDirectoryAndEnd);
    }
    Ok(end)
}

/// The name a central header gives, checked as UTF-8 (bit 11 of its flags, or Info-ZIP's Unicode Path extra field
/// 0x7075 with the CRC of the name it stands for) or else as ASCII.
fn entry_name(raw: &[u8], flags: u16, extra: &[u8]) -> Result<String, ArchiveError> {
    let mut name = raw;
    let mut utf8 = flags & 0x800 != 0;
    if !utf8 {
        let mut at = 0;
        while at + 4 <= extra.len() {
            let (id, size) = (le16(extra, at), usize::from(le16(extra, at + 2)));
            if at + 4 + size > extra.len() {
                return Err(ArchiveError::ExtraPastEnd);
            }
            if id == 0x7075 && size >= 5 && extra[at + 4] == 1 && le32(extra, at + 5) == crc32(raw) {
                name = &extra[at + 9..at + 4 + size];
                utf8 = true;
                break;
            }
            at += 4 + size;
        }
    }
    let mut i = 0;
    while i < name.len() {
        let Some((l, v)) = crate::utf8_at(&name[i..]) else { return Err(ArchiveError::NotUtf8) };
        if v >= 0x80 && !utf8 {
            return Err(ArchiveError::NotAsciiUnmarked);
        }
        if v == 0 {
            return Err(ArchiveError::NulInName);
        }
        i += l;
    }
    // (checked just above: every sequence is UTF-8)
    String::from_utf8(name.to_vec()).map_err(|_| ArchiveError::NotUtf8)
}

/// Zip64's extended information extra field (0x0001): the sizes and offset the central header gives as 0xFFFFFFFF,
/// in its order. `None` when one is needed and the field lacks it, or the extra fields run past their end.
fn zip64_extra(extra: &[u8], uncomp: &mut u64, comp: &mut u64, local: &mut u64) -> Option<()> {
    let need = [*uncomp == u64::from(u32::MAX), *comp == u64::from(u32::MAX), *local == u64::from(u32::MAX)];
    if !need.iter().any(|&n| n) {
        return Some(());
    }
    let mut at = 0;
    while at + 4 <= extra.len() {
        let (id, size) = (le16(extra, at), usize::from(le16(extra, at + 2)));
        if at + 4 + size > extra.len() {
            return None;
        }
        if id == 1 {
            let field = &extra[at + 4..at + 4 + size];
            let mut p = 0;
            for (want, v) in need.into_iter().zip([uncomp, comp, local]) {
                if want {
                    if p + 8 > field.len() {
                        return None;
                    }
                    *v = le64(field, p);
                    p += 8;
                }
            }
            return Some(());
        }
        at += 4 + size;
    }
    None
}

/// One entry, checked.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    /// The checked name, '/' between parts, no trailing '/'.
    pub name: String,
    /// The name with case folded.
    pub key: String,
    pub folder: bool,
    pub size: u64,
    pub packed: u64,
    /// The local header's offset, and the end of its data.
    pub local: u64,
    pub end: u64,
    /// Where its data starts.
    pub data: u64,
    pub method: u16,
    pub crc: u32,
}

/// One entry from its central header (at `at`, entry `index`) and its local header: the entry, and where the next
/// central header is.
fn check_entry(
    src: &Source,
    length: u64,
    index: u64,
    at: u64,
    cd: &End,
    lim: &Limits,
) -> Result<(Entry, u64), ArchiveError> {
    let damaged = || ArchiveError::CentralDamaged { index };
    if at.checked_add(46).is_none_or(|e| e > cd.cd_ofs + cd.cd_size) {
        return Err(damaged());
    }
    let c = src.bytes(at, 46, length).map_err(|_| damaged())?;
    if le32(&c, 0) != CENTRAL_SIG {
        return Err(damaged());
    }
    let (flags, method) = (le16(&c, 8), le16(&c, 10));
    let crc = le32(&c, 16);
    let (mut packed, mut size) = (u64::from(le32(&c, 20)), u64::from(le32(&c, 24)));
    let (nlen, elen, clen) = (usize::from(le16(&c, 28)), usize::from(le16(&c, 30)), usize::from(le16(&c, 32)));
    let disk = le16(&c, 34);
    let attr = le32(&c, 38);
    let mut local = u64::from(le32(&c, 42));
    let next = at + 46 + (nlen + elen + clen) as u64;
    if next > cd.cd_ofs + cd.cd_size {
        return Err(damaged());
    }
    let raw = src.bytes(at + 46, nlen + elen, length).map_err(|_| ArchiveError::NameUnreadable { index })?;
    let (raw_name, extra) = raw.split_at(nlen);
    zip64_extra(extra, &mut size, &mut packed, &mut local).ok_or_else(damaged)?;
    let name = entry_name(raw_name, flags, extra)?;
    let problem = |problem| ArchiveError::Entry { name: name.clone(), problem };

    // the local header: the same name bytes and method; its data's end
    let l = src.bytes(local, 30, length).ok().filter(|l| le32(l, 0) == LOCAL_SIG);
    let Some(l) = l else { return Err(problem(EntryProblem::LocalDamaged)) };
    let (lnlen, lelen) = (usize::from(le16(&l, 26)), usize::from(le16(&l, 28)));
    let lname = (lnlen == nlen).then(|| src.bytes(local + 30, lnlen, length).ok()).flatten();
    if lname.as_deref() != Some(raw_name) {
        return Err(problem(EntryProblem::LocalOtherName));
    }
    if le16(&l, 8) != method {
        return Err(problem(EntryProblem::LocalOtherMethod));
    }
    // (no sum may wrap: a Zip64 size or offset can say anything up to 2^64-1)
    if packed > length || size > 1 << 62 {
        return Err(problem(EntryProblem::ClaimsTooMuch));
    }
    let cdir = cd.cd_ofs;
    let data = local + 30 + (lnlen + lelen) as u64;
    if local >= cdir || data > cdir || packed > cdir - data {
        return Err(problem(EntryProblem::IntoDirectory));
    }
    let Checked { folder, key } = check_path(&name, lim)?;
    let mode = (attr >> 16) & 0o170_000;
    let checks = [
        (disk != 0, EntryProblem::OtherDisk),
        (flags & 0x2061 != 0, EntryProblem::Encrypted),
        (method != 0 && method != 8, EntryProblem::Method { method }),
        (method == 0 && packed != size, EntryProblem::StoredTwoSizes),
        (attr >> 16 != 0 && mode != 0 && mode != 0o100_000 && !(mode == 0o040_000 && folder), EntryProblem::Symlink),
        (attr & 0x400 != 0, EntryProblem::Reparse),
        (attr & 0x10 != 0 && !folder, EntryProblem::FolderAttribute),
        (folder && size != 0, EntryProblem::FolderWithData),
        (size > lim.max_entry, EntryProblem::TooLarge),
        (size != 0 && packed == 0, EntryProblem::FromNothing),
        (
            size > lim.ratio_floor && size / u64::from(lim.max_ratio) > packed,
            EntryProblem::Ratio { max: lim.max_ratio },
        ),
    ];
    if let Some((_, p)) = checks.into_iter().find(|(bad, _)| *bad) {
        return Err(problem(p));
    }
    let name = if folder { name[..name.len() - 1].to_owned() } else { name };
    let entry = Entry { name, key, folder, size, packed, local, end: data + packed, data, method, crc };
    Ok((entry, next))
}

/// Every entry of the archive, each checked, then the whole: the entries' count and total size, no two entries'
/// data in one place, no name twice once case is folded, no file where another entry has a folder.
pub(super) fn read_entries(src: &Source, length: u64, lim: &Limits) -> Result<Vec<Entry>, ArchiveError> {
    let cd = end_record(src, length)?;
    if cd.cd_count > u64::from(lim.max_entries) {
        return Err(ArchiveError::TooManyEntries { max: lim.max_entries });
    }
    let mut entries = Vec::with_capacity(cd.cd_count as usize);
    let (mut at, mut total) = (cd.cd_ofs, 0u64);
    for index in 0..cd.cd_count {
        let (e, next) = check_entry(src, length, index, at, &cd, lim)?;
        total += e.size;
        entries.push(e);
        if total > lim.max_total {
            return Err(ArchiveError::TooMuchTotal);
        }
        at = next;
    }
    let mut order: Vec<&Entry> = entries.iter().collect();
    order.sort_by_key(|e| e.local);
    if let Some(w) = order.windows(2).find(|w| w[0].end > w[1].local) {
        return Err(ArchiveError::Overlap { first: w[0].name.clone(), second: w[1].name.clone() });
    }
    order.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
    if let Some(w) = order.windows(2).find(|w| w[0].key == w[1].key) {
        return Err(ArchiveError::TwoNamed { name: w[1].name.clone() });
    }
    for (i, e) in order.iter().enumerate().filter(|(_, e)| !e.folder) {
        // (every key after it that starts with it is together after it in this order: one of them that goes on with
        // '/' is inside it)
        let k = e.key.as_bytes();
        let inside = order[i + 1..]
            .iter()
            .take_while(|o| o.key.as_bytes().starts_with(k))
            .any(|o| o.key.as_bytes().get(k.len()) == Some(&b'/'));
        if inside {
            return Err(ArchiveError::FileAndFolder { name: e.name.clone() });
        }
    }
    Ok(entries)
}

/// An archive's first bytes, by their magic: zip (a local header, an empty archive, a spanned marker), 7z, RAR, tar.
fn archive_magic(b: &[u8]) -> bool {
    (b.len() >= 4 && b[0] == b'P' && b[1] == b'K' && matches!((b[2], b[3]), (3, 4) | (5, 6) | (7, 8)))
        || b.starts_with(b"7z\xBC\xAF\x27\x1C")
        || b.starts_with(b"Rar!\x1A\x07")
        || (b.len() >= 262 && &b[257..262] == b"ustar")
}

/// Why writing an entry's bytes stopped.
enum Stop {
    /// More bytes than the entry claims.
    Overrun,
    /// Its first bytes are an archive's.
    Nested,
    /// The writer failed.
    Io(io::Error),
}

/// Where an entry's bytes go: counted, held to its size, its head looked at for an archive's magic, its CRC summed.
struct Out<'w> {
    want: u64,
    got: u64,
    head: Vec<u8>,
    crc: Crc32,
    write: &'w mut dyn FnMut(&[u8]) -> io::Result<()>,
}

impl Out<'_> {
    fn push(&mut self, chunk: &[u8]) -> Result<(), Stop> {
        let n = chunk.len() as u64;
        if n > self.want - self.got {
            return Err(Stop::Overrun);
        }
        if self.head.len() < 262 {
            let take = (262 - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            if (self.head.len() == 262 || self.got + n == self.want) && archive_magic(&self.head) {
                return Err(Stop::Nested);
            }
        }
        (self.write)(chunk).map_err(Stop::Io)?;
        self.crc.update(chunk);
        self.got += n;
        Ok(())
    }
}

/// The dictionary inflate needs: a power of two of at least deflate's window (32 KiB).
const WINDOW: usize = 32 * 1024;
/// How much of an entry's packed data is read at once.
const CHUNK: usize = 64 * 1024;

/// An entry's bytes, unpacked in order into `write`: never more than its size says, its CRC checked, and refused when
/// its first bytes are another archive's.
pub(super) fn extract(
    src: &Source,
    length: u64,
    e: &Entry,
    write: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> Result<(), ArchiveError> {
    if e.size == 0 {
        return Ok(());
    }
    let fail = |reason: &str| ArchiveError::Unpack { name: e.name.clone(), reason: reason.to_owned() };
    let stopped = |s: Stop| match s {
        Stop::Nested => ArchiveError::Nested { name: e.name.clone() },
        Stop::Overrun => fail("more bytes than the entry's size"),
        Stop::Io(err) => fail(&err.to_string()),
    };
    let mut out = Out { want: e.size, got: 0, head: Vec::with_capacity(262), crc: Crc32::default(), write };
    let mut left = e.packed;
    let mut at = e.data;
    let mut input: Vec<u8> = Vec::new();
    let next_chunk = |left: &mut u64, at: &mut u64, input: &mut Vec<u8>| -> Result<(), ArchiveError> {
        let n = (*left).min(CHUNK as u64) as usize;
        *input = src.bytes(*at, n, length).map_err(|err| fail(&err.to_string()))?;
        *at += n as u64;
        *left -= n as u64;
        Ok(())
    };
    if e.method == 0 {
        while left > 0 {
            next_chunk(&mut left, &mut at, &mut input)?;
            out.push(&input).map_err(stopped)?;
        }
    } else {
        let mut inflater = Box::new(DecompressorOxide::new());
        let mut window = vec![0u8; WINDOW];
        let (mut pos, mut used_all) = (0usize, 0usize);
        loop {
            if used_all == input.len() && left > 0 {
                next_chunk(&mut left, &mut at, &mut input)?;
                used_all = 0;
            }
            let flags = if left > 0 { inflate_flags::TINFL_FLAG_HAS_MORE_INPUT } else { 0 };
            let (status, used, written) = decompress(&mut inflater, &input[used_all..], &mut window, pos, flags);
            used_all += used;
            if written > 0 {
                out.push(&window[pos..pos + written]).map_err(stopped)?;
            }
            pos = (pos + written) & (WINDOW - 1);
            match status {
                TINFLStatus::Done => break,
                TINFLStatus::NeedsMoreInput if left > 0 => {}
                TINFLStatus::HasMoreOutput if used > 0 || written > 0 => {}
                _ => return Err(fail("decompression failed")),
            }
        }
    }
    if out.got != e.size {
        return Err(fail("unexpected decompressed size"));
    }
    if out.crc.value() != e.crc {
        return Err(fail("CRC-32 check failed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_of_archives() {
        assert!(archive_magic(b"PK\x03\x04rest"));
        assert!(archive_magic(b"7z\xBC\xAF\x27\x1C"));
        assert!(!archive_magic(b"PK\x01\x02"));
        let mut tar = vec![0u8; 300];
        tar[257..262].copy_from_slice(b"ustar");
        assert!(archive_magic(&tar));
    }
}
