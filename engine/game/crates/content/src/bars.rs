//! A sound archive's (BARS) asset names: what `content.read`'s sound list and `mod data` give of a `.bars` file.

fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The names of a sound archive's (BARS) assets, in its order (host/audio_source.h's table: a count at 0xc, that
/// many name hashes, then that many {AMTA offset, BWAV offset} pairs; each asset's name the last run of 4 or more name
/// characters of its AMTA block, the block bounded by the next one).
pub fn names(b: &[u8]) -> Result<Vec<String>, String> {
    let n = b.len();
    if n < 0x10 || &b[..4] != b"BARS" || b[8..10] != [0xff, 0xfe] {
        return Err("not a sound archive (BARS)".into());
    }
    let count = u32_at(b, 0x0c) as usize;
    if count > (n - 0x10) / 12 {
        return Err("its table does not fit".into());
    }
    let pairs = 0x10 + 4 * count;
    let amta_of = |i: usize| u32_at(b, pairs + 8 * i) as usize;
    for i in 0..count {
        let amta = amta_of(i);
        if amta > n - 12 || &b[amta..amta + 4] != b"AMTA" {
            return Err("an asset's metadata lies outside it".into());
        }
    }
    let mut names = Vec::new();
    for i in 0..count {
        let amta = amta_of(i);
        let mut size = u32_at(b, amta + 8) as usize;
        if size < 12 || size > n - amta {
            size = n - amta;
        }
        for j in 0..count {
            for h in 0..2 {
                let other = u32_at(b, pairs + 8 * j + 4 * h) as usize;
                if other > amta && other - amta < size {
                    size = other - amta;
                }
            }
        }
        let name = asset_name(&b[amta..amta + size]);
        if !name.is_empty() {
            names.push(name);
        }
    }
    Ok(names)
}

/// An asset's name in its AMTA block: the last run of 4 or more name characters (A-Z a-z 0-9 _ - .), past the magic.
fn asset_name(amta: &[u8]) -> String {
    let is_name = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'.';
    let (mut best, mut run) = (None, 0usize);
    for i in 4..=amta.len() {
        if i < amta.len() && is_name(amta[i]) {
            run += 1;
            continue;
        }
        if run >= 4 {
            best = Some((i - run, run.min(127)));
        }
        run = 0;
    }
    best.map(|(at, len)| String::from_utf8_lossy(&amta[at..at + len]).into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(names: &[&str]) -> Vec<u8> {
        let count = names.len();
        let mut b = Vec::new();
        b.extend_from_slice(b"BARS");
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&[0xff, 0xfe, 0, 0]);
        b.extend_from_slice(&(count as u32).to_le_bytes());
        b.extend(std::iter::repeat_n(0u8, 4 * count));
        let table = b.len();
        b.extend(std::iter::repeat_n(0u8, 8 * count));
        for (i, name) in names.iter().enumerate() {
            let at = b.len() as u32;
            let mut block = b"AMTA".to_vec();
            block.extend_from_slice(&[0; 4]);
            let size = (12 + 4 + name.len() + 1) as u32;
            block.extend_from_slice(&size.to_le_bytes());
            block.extend_from_slice(&[1, 2, 3, 4]);
            block.extend_from_slice(name.as_bytes());
            block.push(0);
            b.extend_from_slice(&block);
            b[table + 8 * i..table + 8 * i + 4].copy_from_slice(&at.to_le_bytes());
            b[table + 8 * i + 4..table + 8 * i + 8].copy_from_slice(&u32::MAX.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_sound_archives_names_are_read() {
        assert_eq!(names(&bars(&["SE_Bomb", "BGM_Field"])).unwrap(), ["SE_Bomb", "BGM_Field"]);
        assert!(names(b"BARS").is_err());
        assert!(names(&[0u8; 32]).is_err());
    }
}
