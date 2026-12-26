//! A mod's content hash: the one hash that says which mod's files these are, wherever they came from (a git commit,
//! a release file, a folder).
//!
//! It is the tree hash of the mod's shipped files ([`crate::files`]; `mods_stamp::tree_hash`, the same hash as a
//! system mod's): SHA-256 over `"<path>\n<the file's SHA-256>\n"` for each file in the order of the paths' bytes.
//! A repo's release carries it as `sha256`, the store keeps a mod under it, and git's SHA-1 is never what is trusted.

use std::path::Path;

use crate::error::{Error, Result};
use crate::files;

/// The content hash of the files given (path in the mod with `/`, bytes).
#[must_use]
pub fn of_files<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> String {
    mods_stamp::tree_hash(files)
}

/// The content hash of the mod at `dir` (its shipped files).
pub fn of_dir(dir: &Path) -> Result<String> {
    let shipped = files::shipped(dir)?;
    let mut read = Vec::with_capacity(shipped.len());
    for f in shipped {
        let data = std::fs::read(&f.path).map_err(|e| Error::io(&f.path, e))?;
        read.push((f.rel, data));
    }
    Ok(of_files(read.iter().map(|(r, d)| (r.as_str(), d.as_slice()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_given_does_not_matter_and_it_is_the_system_mods_hash() {
        let a = of_files([("mod.toml", &b"api = \"0.1\"\n"[..]), ("src/main.ts", &b"x"[..])]);
        let b = of_files([("src/main.ts", &b"x"[..]), ("mod.toml", &b"api = \"0.1\"\n"[..])]);
        assert_eq!(a, b);
        let list =
            format!("mod.toml\n{}\nsrc/main.ts\n{}\n", mods_stamp::hex(&mods_stamp::sha256(b"api = \"0.1\"\n")), {
                mods_stamp::hex(&mods_stamp::sha256(b"x"))
            });
        assert_eq!(a, mods_stamp::hex(&mods_stamp::sha256(list.as_bytes())));
    }
}
