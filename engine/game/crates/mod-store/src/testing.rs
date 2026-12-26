//! The tests' scratch folders: under the target folder, never the system's temp folder (RAM on some PCs).

use std::path::{Path, PathBuf};

/// A scratch folder of the test's own, removed when dropped.
#[derive(Debug)]
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(name: &str) -> Self {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tmp"));
        let dir = base.join(format!("mod-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Writes `data` at `rel` under the scratch folder, its folders made.
    pub(crate) fn write(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("folders");
        std::fs::write(&p, data).expect("write");
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A zip of `files` (name, bytes), stored (no compression): a made-up package for the tests.
pub(crate) fn zip_stored(files: &[(&str, &[u8])]) -> Vec<u8> {
    let n = |v: usize| u32::try_from(v).expect("small");
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let offset = n(out.len());
        let crc = content::crc::crc32(data);
        let head = |sig: u32, out: &mut Vec<u8>, central: bool| {
            out.extend_from_slice(&sig.to_le_bytes());
            if central {
                out.extend_from_slice(&20u16.to_le_bytes()); // (made by)
            }
            out.extend_from_slice(&20u16.to_le_bytes()); // (needed)
            out.extend_from_slice(&0x0800u16.to_le_bytes()); // (UTF-8 names)
            out.extend_from_slice(&0u16.to_le_bytes()); // (stored)
            out.extend_from_slice(&0u32.to_le_bytes()); // (time, date)
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&n(data.len()).to_le_bytes());
            out.extend_from_slice(&n(data.len()).to_le_bytes());
            out.extend_from_slice(&u16::try_from(name.len()).expect("short").to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // (extra)
            if central {
                out.extend_from_slice(&[0u8; 6]); // (comment, disk, internal attributes)
                out.extend_from_slice(&(0o100_644u32 << 16).to_le_bytes()); // (a plain file)
                out.extend_from_slice(&offset.to_le_bytes());
            }
            out.extend_from_slice(name.as_bytes());
        };
        head(0x0403_4b50, &mut out, false);
        out.extend_from_slice(data);
        head(0x0201_4b50, &mut central, true);
    }
    let cd_offset = n(out.len());
    out.extend_from_slice(&central);
    let count = u16::try_from(files.len()).expect("few");
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&n(central.len()).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}
