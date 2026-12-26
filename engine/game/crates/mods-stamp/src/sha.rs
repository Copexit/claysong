//! SHA-256 (the `sha2` crate) and hex, shared with the builder so the stamp's hashes are made by one code.

use sha2::{Digest, Sha256};

/// SHA-256 of `data`.
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Bytes as lower-case hex.
#[must_use]
pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

/// The tree hash of a folder's files (`files`: each file's path relative to the folder, with `/`, and its bytes), in
/// lower-case hex: SHA-256 over `"<path>\n<the file's SHA-256 in hex>\n"` for every file, in the order of the paths'
/// bytes. One hash for a system mod's shipped files (`api::system::tree_hash`) and a mod's content in the store and in
/// a repo's release (the `modtool` crate).
#[must_use]
pub fn tree_hash<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> String {
    let each: Vec<(&str, String)> = files.into_iter().map(|(rel, data)| (rel, hex(&sha256(data)))).collect();
    tree_hash_of_digests(each.iter().map(|(r, d)| (*r, d.as_str())))
}

/// [`tree_hash`] from each file's SHA-256 (lower-case hex) instead of its bytes: for a store that hashed each file as
/// it wrote it (`mod-store`).
#[must_use]
pub fn tree_hash_of_digests<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let mut each: Vec<(&str, &str)> = files.into_iter().collect();
    each.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut list = String::new();
    for (rel, digest) in each {
        list.push_str(rel);
        list.push('\n');
        list.push_str(digest);
        list.push('\n');
    }
    hex(&sha256(list.as_bytes()))
}
