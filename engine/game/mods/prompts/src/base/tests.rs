//! The base and the patch against the C they were ported from (`tests/oracles/prompts_base.c`, built with its driver
//! `tests/oracles/prompts_base_test.c` when a C compiler is there), and on their own.

use super::*;

/// A base of `file` holding its bytes under `ranges` (merged, as the builder writes it) and `samples`.
fn base_of(file: &[u8], ranges: &[(usize, usize)], samples: &[u64]) -> Vec<u8> {
    let mut all: Vec<(usize, usize)> = ranges.iter().map(|&(o, n)| (o, (o + n).min(file.len()))).collect();
    all.retain(|r| r.0 < r.1);
    all.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, z) in all {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(z),
            _ => merged.push((a, z)),
        }
    }
    let mut out = b"HPBS".to_vec();
    out.extend(1u32.to_le_bytes());
    out.extend((file.len() as u64).to_le_bytes());
    out.extend((samples.len() as u32).to_le_bytes());
    for s in samples {
        out.extend(s.to_le_bytes());
    }
    out.extend((merged.len() as u32).to_le_bytes());
    for (a, z) in merged {
        out.extend((a as u32).to_le_bytes());
        out.extend(((z - a) as u32).to_le_bytes());
        out.extend(&file[a..z]);
    }
    out
}

/// A file of three raw blocks and a bit, and runs across a block's end, one over another, at the very end.
fn sample() -> (Vec<u8>, Vec<(u32, Vec<u8>)>) {
    let file: Vec<u8> = (0..300_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let runs = vec![
        (131_000, vec![1; 2000]),
        (131_500, vec![2; 10]),
        (5, vec![3; 3]),
        (299_990, vec![4; 11]),
        (200_000, vec![5; 70_000]),
    ];
    (file, runs)
}

fn runs_of(runs: &[(u32, Vec<u8>)]) -> Vec<Run<'_>> {
    runs.iter().enumerate().map(|(i, (off, d))| Run { off: *off, idx: i as u32, data: d }).collect()
}

/// The Rust patch of `game` (fed in pieces of 7777 bytes, as the oracle's driver feeds it).
fn patched(base: &Base, runs: Vec<Run<'_>>, game: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut p = Patch::begin(&mut out, base, runs)?;
    let fed = game.chunks(7777).all(|c| p.feed(c));
    (fed && p.end()).then_some(out)
}

/// The bytes a frame of raw blocks holds.
fn unpack(data: &[u8]) -> Vec<u8> {
    let mut at = 10;
    let mut out = Vec::new();
    loop {
        let bh = u32::from(data[at]) | u32::from(data[at + 1]) << 8 | u32::from(data[at + 2]) << 16;
        let n = (bh >> 3) as usize;
        assert_eq!(bh >> 1 & 3, 0, "a raw block");
        out.extend_from_slice(&data[at + 3..at + 3 + n]);
        at += 3 + n;
        if bh & 1 != 0 {
            assert_eq!(at, data.len());
            return out;
        }
    }
}

#[test]
fn the_patch_writes_the_runs_over_the_game_s_file_in_their_order() {
    let (file, runs) = sample();
    let ranges: Vec<(usize, usize)> = runs.iter().map(|(o, d)| (*o as usize, d.len())).collect();
    let base = Base::parse(base_of(&file, &ranges, &[77])).expect("a base");
    assert_eq!(base.size, file.len() as u64);
    assert_eq!((base.samples(), base.sample(0), base.sample(1)), (1, 77, 0));
    let out = patched(&base, runs_of(&runs), &file).expect("patched");
    let mut want = file.clone();
    for (off, d) in &runs {
        want[*off as usize..*off as usize + d.len()].copy_from_slice(d);
    }
    assert_eq!(unpack(&out), want);
    // (another version of the file: its bytes under a run not the base's, or cut short)
    let mut other = file.clone();
    other[131_700] ^= 1;
    assert!(patched(&base, runs_of(&runs), &other).is_none(), "the base's bytes are checked as the file streams");
    assert!(patched(&base, runs_of(&runs), &file[..file.len() - 1]).is_none(), "a file cut short is refused");
    let mut long = file.clone();
    long.push(0);
    assert!(patched(&base, runs_of(&runs), &long).is_none(), "a longer file is refused");
}

#[test]
fn the_base_s_bytes_are_found_inside_one_run_only() {
    let file: Vec<u8> = (0..200u8).collect();
    let base = Base::parse(base_of(&file, &[(10, 15), (100, 4)], &[])).expect("a base");
    let mut d = [0u8; 4];
    assert!(base.at(100, &mut d) && d == [100, 101, 102, 103]);
    assert!(!base.at(22, &mut d), "across a run's end");
    assert!(!base.at(200, &mut [0u8; 1]), "past the file");
    assert!(!base.at(u64::MAX, &mut [0u8; 2]), "an end past 2^64");
    assert!(base.at(24, &mut []), "nothing, inside a run");
}

#[test]
fn bases_that_are_not_ones_are_refused() {
    let file: Vec<u8> = (0..64u8).collect();
    let good = base_of(&file, &[(0, 16), (32, 8)], &[1]);
    assert!(Base::parse(good.clone()).is_some());
    let mut touching = b"HPBS".to_vec();
    touching.extend(1u32.to_le_bytes());
    touching.extend((file.len() as u64).to_le_bytes());
    touching.extend(0u32.to_le_bytes());
    touching.extend(2u32.to_le_bytes());
    for (a, z) in [(0usize, 16usize), (16, 32)] {
        touching.extend((a as u32).to_le_bytes());
        touching.extend(((z - a) as u32).to_le_bytes());
        touching.extend(&file[a..z]);
    }
    assert!(Base::parse(touching).is_none(), "runs that touch");
    for cut in [0, 4, 23, good.len() - 1] {
        assert!(Base::parse(good[..cut].to_vec()).is_none(), "cut at {cut}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert!(Base::parse(longer).is_none(), "bytes after the last run");
    let mut version = good.clone();
    version[4] = 2;
    assert!(Base::parse(version).is_none(), "another version");
    let mut past = good.clone();
    past[8..16].copy_from_slice(&8u64.to_le_bytes());
    assert!(Base::parse(past).is_none(), "a run past the file's size");
    let mut samples = good;
    samples[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Base::parse(samples).is_none(), "more samples than bytes");
}

#[test]
fn a_write_that_fails_ends_the_patch() {
    struct Full(usize);
    impl std::io::Write for Full {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.0 < b.len() {
                return Err(std::io::Error::other("the disk is full"));
            }
            self.0 -= b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let (file, runs) = sample();
    let ranges: Vec<(usize, usize)> = runs.iter().map(|(o, d)| (*o as usize, d.len())).collect();
    let base = Base::parse(base_of(&file, &ranges, &[])).expect("a base");
    let mut p = Patch::begin(Full(200_000), &base, runs_of(&runs)).expect("begun");
    let fed = file.chunks(7777).all(|c| p.feed(c));
    assert!(!fed || !p.end(), "a cut write is not reported as written");
}

#[test]
fn the_frame_s_headers_are_zstd_s() {
    assert_eq!(raw_head(5), Some([0x28, 0xB5, 0x2F, 0xFD, 0x80, 7 << 3, 5, 0, 0, 0]));
    assert_eq!(raw_head(u64::from(u32::MAX)), None);
    assert_eq!(raw_block_head(BLOCK, true), [1, 0, 0x10]);
    assert_eq!(raw_block_head(3, false), [24, 0, 0]);
}

/// The C oracle, built into `dir`; `None` without a C compiler (the comparison is left out then).
fn oracle(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    if std::process::Command::new(&cc).arg("--version").output().is_err() {
        eprintln!("no C compiler ({cc}): the comparison with the C oracle is left out");
        return None;
    }
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let exe = dir.join("prompts_base_test");
    let built = std::process::Command::new(&cc)
        .args(["-std=gnu11", "-O1", "-Wall", "-Wextra", "-Werror"])
        .arg(repo.join("tests/oracles/prompts_base_test.c"))
        .arg(repo.join("tests/oracles/prompts_base.c"))
        .arg("-o")
        .arg(&exe)
        .status()
        .ok()?;
    assert!(built.success(), "the oracle builds");
    Some(exe)
}

#[test]
fn the_patch_is_the_c_s_byte_for_byte() {
    let d = std::env::temp_dir().join(format!("sysmod-prompts-base-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let Some(exe) = oracle(&d) else { return };
    let (file, runs) = sample();
    let mut bin = b"HPTX".to_vec();
    bin.extend((runs.len() as u32).to_le_bytes());
    for (off, data) in &runs {
        bin.extend([0xff, 0, 0, 0]);
        bin.extend(1u32.to_le_bytes());
        bin.extend(off.to_le_bytes());
        bin.extend((data.len() as u32).to_le_bytes());
        bin.extend(data);
    }
    let ranges: Vec<(usize, usize)> = runs.iter().map(|(o, d)| (*o as usize, d.len())).collect();
    let b = base_of(&file, &ranges, &[77, 1000]);
    std::fs::write(d.join("base"), &b).unwrap();
    std::fs::write(d.join("textures.bin"), &bin).unwrap();
    let base = Base::parse(b).unwrap();
    let mut other = file.clone();
    other[131_700] ^= 1;
    for (name, game) in [("game", &file[..]), ("other", &other[..]), ("short", &file[..file.len() - 1])] {
        std::fs::write(d.join(name), game).unwrap();
        let code = std::process::Command::new(&exe)
            .args([d.join("base"), d.join(name), d.join("textures.bin"), d.join("out")])
            .status()
            .unwrap()
            .code();
        let ours = patched(&base, runs_of(&runs), game);
        assert_eq!(code == Some(0), ours.is_some(), "{name}: the C and the Rust agree it is the base's file");
        if let Some(ours) = ours {
            assert_eq!(std::fs::read(d.join("out")).unwrap(), ours, "{name}: the same bytes");
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
}
