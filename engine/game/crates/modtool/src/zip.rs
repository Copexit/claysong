//! A mod's package written: a plain zip the game's archive reader (`content::archive`) takes. Each entry deflated
//! (stored when deflate gains nothing, or would pass the reader's ratio for a large file), its name UTF-8 (bit 11),
//! every time stamp 1980-01-01 00:00 and every mode a plain file's, so the same files make the same bytes. One disk,
//! no Zip64: a package past 4 GiB is refused (the reader's limits are far below).

use content::archive::{MAX_ENTRIES, MAX_RATIO, RATIO_FLOOR};

/// 1980-01-01, as a DOS date (day 1, month 1, year 0).
const DOS_DATE: u16 = (1 << 5) | 1;
/// The deflate level (miniz's highest: the package is made once and downloaded many times).
const LEVEL: u8 = 9;

/// Why a package was not written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ZipError {
    /// More entries than the reader takes.
    #[error("{0} files: a package holds at most {MAX_ENTRIES}")]
    TooMany(usize),
    /// A file or the whole package is past what a zip without Zip64 holds.
    #[error("{0}: 4 GiB or more (a package has no Zip64)")]
    TooLarge(String),
}

fn u16_of(n: usize, what: &str) -> Result<u16, ZipError> {
    u16::try_from(n).map_err(|_| ZipError::TooLarge(what.to_owned()))
}

fn u32_of(n: usize, what: &str) -> Result<u32, ZipError> {
    u32::try_from(n).ok().filter(|&n| n != u32::MAX).ok_or_else(|| ZipError::TooLarge(what.to_owned()))
}

/// The zip of `entries` (name with `/`, bytes), in their order.
pub(crate) fn make<'a>(entries: impl ExactSizeIterator<Item = (&'a str, &'a [u8])>) -> Result<Vec<u8>, ZipError> {
    let count = entries.len();
    if count > MAX_ENTRIES as usize {
        return Err(ZipError::TooMany(count));
    }
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let crc = content::assets::png::crc32(data);
        let deflated = if data.is_empty() { Vec::new() } else { miniz_oxide::deflate::compress_to_vec(data, LEVEL) };
        // (stored when deflate gains nothing, or a file over the floor would unpack past the reader's ratio)
        let (size64, deflated64) = (data.len() as u64, deflated.len() as u64);
        let ratio_ok = size64 <= RATIO_FLOOR || size64 <= deflated64.saturating_mul(u64::from(MAX_RATIO));
        let (method, body): (u16, &[u8]) =
            if !data.is_empty() && deflated.len() < data.len() && ratio_ok { (8, &deflated) } else { (0, data) };
        let offset = u32_of(out.len(), "the package")?;
        let name_len = u16_of(name.len(), name)?;
        let (comp, size) = (u32_of(body.len(), name)?, u32_of(data.len(), name)?);
        // the local header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        for v in [20u16, 0x0800, method, 0, DOS_DATE] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, comp, size] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body);
        // its central header: made by Unix 2.0, a regular file rw-r--r--
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        for v in [(3u16 << 8) | 20, 20, 0x0800, method, 0, DOS_DATE] {
            central.extend_from_slice(&v.to_le_bytes());
        }
        for v in [crc, comp, size] {
            central.extend_from_slice(&v.to_le_bytes());
        }
        for v in [name_len, 0, 0, 0, 0] {
            central.extend_from_slice(&v.to_le_bytes());
        }
        central.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = u32_of(out.len(), "the package")?;
    let cd_size = u32_of(central.len(), "the package")?;
    out.extend_from_slice(&central);
    u32_of(out.len(), "the package")?;
    let n = u16_of(count, "the package")?;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    for v in [0u16, 0, n, n] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_game_reads_it_back_and_the_same_files_make_the_same_bytes() {
        let big = vec![b'a'; 4096];
        let files: Vec<(&str, &[u8])> = vec![
            ("mod.toml", &b"api = \"0.1\"\n"[..]),
            ("src/main.ts", &b"export {};\n"[..]),
            ("data/empty.txt", &b""[..]),
            ("data/a.txt", big.as_slice()),
        ];
        let zip = make(files.iter().copied()).expect("a zip");
        assert_eq!(zip, make(files.iter().copied()).expect("a zip"));
        let a = content::archive::Archive::open_memory(zip, None).expect("the game's reader takes it");
        assert_eq!(a.count(), 4);
        for (name, data) in &files {
            let i = a.find(name).expect("each file");
            assert_eq!(a.read(i, 1 << 20).expect("its bytes"), *data);
        }
    }

    #[test]
    fn a_name_the_reader_refuses_is_refused_by_it() {
        let zip = make([("con.txt", &b"x"[..])].into_iter()).expect("written");
        assert!(content::archive::Archive::open_memory(zip, None).is_err());
    }
}
