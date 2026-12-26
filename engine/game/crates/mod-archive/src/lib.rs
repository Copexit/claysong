//! A mod's package (`<owner>.<name>_<version>.lsmod`) or an emulator mod's plain `.zip`, read and unpacked with every
//! check of the Modding API spec's section 5.5. Ported from `host/mod_archive.c`; the zip format is read here (the C
//! let miniz find the entries) and inflated with miniz_oxide, miniz's own Rust port.
//!
//! An archive is checked whole when it is opened, before anything is unpacked, and refused with the reason when:
//!
//! - it is not a zip, it spans several disks, it has two end of central directory records whose comments both end the
//!   file, its central directory does not end right before its end record, or it holds more entries than the limit;
//! - an entry is encrypted, a patch, or compressed with a method other than stored (0) or deflate (8); a stored
//!   entry's two sizes differ;
//! - a name is not UTF-8: bit 11 of its flags says UTF-8, or Info-ZIP's Unicode Path extra field (0x7075, with the CRC
//!   of the name it stands for) gives it; otherwise only ASCII is taken;
//! - a name is absolute (/...), has a drive letter or any ':', a backslash, a part that is empty, "." or "..", a NUL or
//!   control character (below 0x20, 0x7F, 0x80 to 0x9F), a character Windows refuses in a name (< > " | ? *), a part
//!   that ends with a dot or a space, a part that is a Windows device name (CON, PRN, AUX, NUL, COM0-9, LPT0-9,
//!   CONIN$, CONOUT$, with any extension), a part like a Windows 8.3 short name (a stem ending in '~' and digits,
//!   PROGRA~1), a combining mark or a conjoining Hangul jamo (so a name cannot be one written in another normal form),
//!   or is longer than the limit (255 bytes a part);
//! - an entry is a symlink or any other special file (a Unix mode that is not a file or a folder, a Windows reparse
//!   point), or claims to be a folder without ending in '/', or is a folder with data;
//! - two names are the same when case is folded (ASCII, Latin-1, Latin Extended-A, Greek, Cyrillic and full-width
//!   Latin letters), or a file's name is another entry's folder. This folding is narrower than NTFS's upcase table and
//!   APFS's: two names in another script that differ only by case pass here and are one file there. That fails safe:
//!   the second file's exclusive creation finds the first one and the whole unpack is refused, so nothing is
//!   overwritten; it only refuses later than a check here would;
//! - an entry's local header does not match its central one (name bytes, method), it claims more compressed bytes than
//!   the archive has (a Zip64 size can say anything up to 2^64-1), its data overlaps the next entry's (sorted by local
//!   header offset) or runs into the central directory;
//! - an entry, or all of them together, unpacks to more than the limits, or an entry larger than `ratio_floor`
//!   unpacks to more than `max_ratio` times its compressed size;
//! - an entry is an archive itself, by its name (.zip, .lsmod, .7z, .rar, .tar and its compressed forms, .jar, .cab)
//!   or, when it is unpacked, by its first bytes (zip, 7z, RAR, tar).
//!
//! An entry's bytes are never more than its central header's size, and their CRC-32 is checked (as miniz did).
//!
//! **Unpacking.** Once, into a cache keyed by the package's SHA-256: into a fresh folder beside the cache's entries
//! (`<cache>/.unpack-...`, made with exclusive creation), each file created new and never through a symlink, flushed,
//! then the folder is renamed to `<cache>/<sha256>`. A package unpacked before is found there and not unpacked again;
//! anything that fails removes the fresh folder. The package itself is never changed.
//!
//! **The C's openat walk, and what this does instead.** The C made each folder of an entry's path under the last one's
//! descriptor with `O_NOFOLLOW` (and `CREATE_NEW` with `FILE_FLAG_OPEN_REPARSE_POINT` on Windows), so that even a
//! symlink put into the fresh folder by another process while it was being filled could not send a file outside it.
//! Rust's std has no `openat`, and this crate has no `unsafe`. Here each folder is made with `create_dir` (inside the
//! fresh folder this unpack made, which no name of the archive can leave: `..`, absolute names, drives and backslashes
//! are refused), then checked with `symlink_metadata` to be a real folder and not a symlink; each file is created with
//! `create_new` (`O_CREAT | O_EXCL`, `CREATE_NEW`), which refuses an existing name, a symlink included, at the last part.
//! What is lost: a process of the player's own account that swaps a folder of the fresh folder for a symlink between
//! the check and the next create could send one file outside it. Such a process could write there itself, so this
//! gives it nothing it lacks; the archive's own bytes cannot do it. Removal (`remove_dir_all`) never follows links.

/// The length of the UTF-8 sequence at the start of `b` with its code point, `None` when it is not one: no overlong
/// form, no surrogate, nothing past U+10FFFF. The rule every text of `content` is checked by (the C's `utf8_at`).
pub fn utf8_at(b: &[u8]) -> Option<(usize, u32)> {
    let c = *b.first()?;
    if c < 0x80 {
        return Some((1, u32::from(c)));
    }
    let (k, mut cp, min) = match c {
        _ if c & 0xE0 == 0xC0 => (2, u32::from(c & 0x1F), 0x80),
        _ if c & 0xF0 == 0xE0 => (3, u32::from(c & 0x0F), 0x800),
        _ if c & 0xF8 == 0xF0 => (4, u32::from(c & 0x07), 0x1_0000),
        _ => return None,
    };
    let rest = b.get(1..k)?;
    for &x in rest {
        if x & 0xC0 != 0x80 {
            return None;
        }
        cp = cp << 6 | u32::from(x & 0x3F);
    }
    if cp < min || cp > 0x10_FFFF || (0xD800..=0xDFFF).contains(&cp) {
        return None;
    }
    Some((k, cp))
}

pub mod crc;
mod names;
mod sha256;
mod zip;

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

pub use sha256::{Digest, Sha256, sha256_hex};

use zip::{Entry, Source};

/// Entries in the central directory, folders included, at most (the default).
pub const MAX_ENTRIES: u32 = 50_000;
/// An entry's unpacked size over its compressed size, at most (the default; deflate's own limit is about 1032).
pub const MAX_RATIO: u32 = 200;
/// Bytes of an entry's name, at most (the default, and the most any limits may give).
pub const MAX_NAME: u32 = 1024;
/// Bytes of one part of a name: what NTFS and ext4 take.
pub const MAX_PART: usize = 255;
/// Bytes all entries unpack to together, at most (the default: 16 GiB).
pub const MAX_TOTAL: u64 = 16 << 30;
/// Bytes one entry unpacks to, at most (the default: 4 GiB).
pub const MAX_ENTRY: u64 = 4 << 30;
/// Entries up to this many bytes unpacked are not held to the ratio (the default: 1 MiB).
pub const RATIO_FLOOR: u64 = 1 << 20;

/// What an archive may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Entries in the central directory, folders included.
    pub max_entries: u32,
    /// Bytes all entries unpack to together.
    pub max_total: u64,
    /// Bytes one entry unpacks to.
    pub max_entry: u64,
    /// An entry's unpacked size over its compressed size (0 is taken as 1)...
    pub max_ratio: u32,
    /// ...checked for entries larger than this.
    pub ratio_floor: u64,
    /// Bytes of an entry's name (at most [`MAX_NAME`]).
    pub max_name: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_entries: MAX_ENTRIES,
            max_total: MAX_TOTAL,
            max_entry: MAX_ENTRY,
            max_ratio: MAX_RATIO,
            ratio_floor: RATIO_FLOOR,
            max_name: MAX_NAME,
        }
    }
}

/// A file's path in a mod checked by the rules an archive's entry name keeps (the module's list: no absolute path, no
/// `..`, no `\\` or `:`, no device or short name, ...), with the default limits: the path with its case folded, which
/// two files of one mod must not share, or why it is refused. A folder's name (ending in `/`) is refused: this is for
/// files. The mod store's readers check every path they are given with it (`mod-store`).
pub fn check_file_name(name: &str) -> Result<String, ArchiveError> {
    let checked = names::check_path(name, &Limits::default())?;
    if checked.folder {
        return Err(ArchiveError::EmptyPart { name: name.to_owned() });
    }
    Ok(checked.key)
}

/// What is wrong with one entry (an [`ArchiveError::Entry`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EntryProblem {
    /// Its local header is not there.
    #[error("its local header is damaged")]
    LocalDamaged,
    /// Its local header names other bytes.
    #[error("its local header names another file")]
    LocalOtherName,
    /// Its local header gives another method.
    #[error("its local header has another method")]
    LocalOtherMethod,
    /// It claims more compressed bytes than the archive has.
    #[error("claims more data than the archive holds")]
    ClaimsTooMuch,
    /// Its data runs into the central directory.
    #[error("its data runs into the central directory")]
    IntoDirectory,
    /// Its central header names another disk.
    #[error("on another disk")]
    OtherDisk,
    /// Its flags say encrypted, strongly encrypted, a patch or a masked directory.
    #[error("encrypted or a patch")]
    Encrypted,
    /// A method other than stored and deflate.
    #[error("compressed with method {method} (only stored and deflate)")]
    Method {
        /// Its method.
        method: u16,
    },
    /// Stored, with a compressed size other than its size.
    #[error("stored, with two sizes")]
    StoredTwoSizes,
    /// A Unix mode that is neither a file nor a folder.
    #[error("a symlink or a special file")]
    Symlink,
    /// A Windows reparse point.
    #[error("a reparse point (a symlink)")]
    Reparse,
    /// The folder attribute on a name without its '/'.
    #[error("a folder's attribute on a file")]
    FolderAttribute,
    /// A folder with data.
    #[error("a folder with data")]
    FolderWithData,
    /// Larger than [`Limits::max_entry`].
    #[error("unpacks to more than the limit for one file")]
    TooLarge,
    /// Bytes out of no compressed bytes.
    #[error("data from nothing")]
    FromNothing,
    /// Compressed more than [`Limits::max_ratio`] to 1.
    #[error("compressed more than {max} to 1")]
    Ratio {
        /// The ratio it may have.
        max: u32,
    },
}

impl EntryProblem {
    /// A stable code for the kind of problem.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            EntryProblem::LocalDamaged => "archive.local_damaged",
            EntryProblem::LocalOtherName => "archive.local_other_name",
            EntryProblem::LocalOtherMethod => "archive.local_other_method",
            EntryProblem::ClaimsTooMuch => "archive.claims_too_much",
            EntryProblem::IntoDirectory => "archive.into_directory",
            EntryProblem::OtherDisk => "archive.other_disk",
            EntryProblem::Encrypted => "archive.encrypted",
            EntryProblem::Method { .. } => "archive.method",
            EntryProblem::StoredTwoSizes => "archive.stored_two_sizes",
            EntryProblem::Symlink => "archive.symlink",
            EntryProblem::Reparse => "archive.reparse",
            EntryProblem::FolderAttribute => "archive.folder_attribute",
            EntryProblem::FolderWithData => "archive.folder_with_data",
            EntryProblem::TooLarge => "archive.entry_too_large",
            EntryProblem::FromNothing => "archive.from_nothing",
            EntryProblem::Ratio { .. } => "archive.ratio",
        }
    }
}

/// Why an archive is refused, or could not be read or unpacked. Each message is the C's.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    /// The file could not be opened, or is not a file.
    #[error("the archive could not be opened ({reason})")]
    Open {
        /// Why.
        reason: String,
    },
    /// Its bytes could not be read.
    #[error("the archive could not be read")]
    Unreadable,
    /// No end of central directory record ends the file.
    #[error("not a zip archive (no end of central directory)")]
    NotZip,
    /// Two end records whose comments both end the file.
    #[error("two end of central directory records")]
    TwoEnds,
    /// A Zip64 number in the end record, and no locator.
    #[error("a Zip64 archive without its locator")]
    Zip64NoLocator,
    /// Spanned over several disks.
    #[error("an archive on several disks")]
    SeveralDisks,
    /// The Zip64 locator names no Zip64 end record.
    #[error("a Zip64 archive without its end record")]
    Zip64NoEnd,
    /// The central directory does not end right before its end record.
    #[error("something between the central directory and its end record")]
    BetweenDirectoryAndEnd,
    /// More entries than [`Limits::max_entries`].
    #[error("more than {max} entries")]
    TooManyEntries {
        /// The most it may have.
        max: u32,
    },
    /// An entry's central header is not where the directory's walk puts it, or does not fit it (or its Zip64 field
    /// is missing). The C's "entry N could not be read" (miniz's refusal) is this too.
    #[error("entry {index}'s central header is damaged")]
    CentralDamaged {
        /// The entry's place in the central directory.
        index: u64,
    },
    /// An entry's name could not be read.
    #[error("entry {index}'s name could not be read")]
    NameUnreadable {
        /// The entry's place in the central directory.
        index: u64,
    },
    /// An entry's extra fields run past their end.
    #[error("an entry's extra fields run past their end")]
    ExtraPastEnd,
    /// A name that is not UTF-8.
    #[error("a name that is not UTF-8")]
    NotUtf8,
    /// A name above ASCII without the UTF-8 flag or field.
    #[error("a name that is not ASCII and not marked as UTF-8")]
    NotAsciiUnmarked,
    /// A NUL in a name.
    #[error("a NUL in a name")]
    NulInName,
    /// An entry with an empty name.
    #[error("an entry with no name")]
    NoName,
    /// A name longer than [`Limits::max_name`].
    #[error("a name longer than {max} bytes")]
    NameTooLong {
        /// The most it may be.
        max: u32,
    },
    /// An entry named "/".
    #[error("an entry named \"/\"")]
    NamedSlash,
    /// A name starting with '/'.
    #[error("an absolute name: {name}")]
    Absolute {
        /// The name.
        name: String,
    },
    /// An empty part.
    #[error("an empty part in {name}")]
    EmptyPart {
        /// The name.
        name: String,
    },
    /// A "." or ".." part.
    #[error("a \".\" or \"..\" part in {name}")]
    DotPart {
        /// The name.
        name: String,
    },
    /// A part longer than [`MAX_PART`].
    #[error("a part longer than {max} bytes in {name}")]
    PartTooLong {
        /// The most a part may be.
        max: usize,
        /// The name.
        name: String,
    },
    /// A part ending with a dot or a space.
    #[error("a part that ends with a dot or a space in {name}")]
    TrailingDot {
        /// The name.
        name: String,
    },
    /// A Windows device name.
    #[error("a Windows device name in {name}")]
    DeviceName {
        /// The name.
        name: String,
    },
    /// A part like an 8.3 short name.
    #[error("a part like a Windows short name (~1) in {name}")]
    ShortName {
        /// The name.
        name: String,
    },
    /// A control character.
    #[error("a control character in a name")]
    ControlInName,
    /// A backslash.
    #[error("a backslash in {name}")]
    Backslash {
        /// The name.
        name: String,
    },
    /// A ':'.
    #[error("a ':' (a drive or a stream) in {name}")]
    Colon {
        /// The name.
        name: String,
    },
    /// One of < > " | ? *.
    #[error("a character Windows refuses in {name}")]
    WindowsChar {
        /// The name.
        name: String,
    },
    /// A combining mark, a conjoining jamo or an invisible character.
    #[error("a combining mark or an invisible character in {name}")]
    Combining {
        /// The name.
        name: String,
    },
    /// An archive inside the archive, by its name or its first bytes.
    #[error("an archive inside the archive: {name}")]
    Nested {
        /// The name.
        name: String,
    },
    /// What is wrong with one entry.
    #[error("{name}: {problem}")]
    Entry {
        /// The entry's name.
        name: String,
        /// What is wrong.
        problem: EntryProblem,
    },
    /// All entries together unpack to more than [`Limits::max_total`].
    #[error("unpacks to more than the limit for a mod")]
    TooMuchTotal,
    /// Two entries' data overlap.
    #[error("{first} and {second} overlap")]
    Overlap {
        /// The entry before, by its local header.
        first: String,
        /// The entry after.
        second: String,
    },
    /// Two names that are one when case is folded.
    #[error("two entries named {name}")]
    TwoNamed {
        /// The second's name.
        name: String,
    },
    /// A file's name is another entry's folder.
    #[error("{name} is a file and a folder")]
    FileAndFolder {
        /// The file's name.
        name: String,
    },
    /// [`Archive::read`] of no file of the archive.
    #[error("no such file in the archive")]
    NoSuchFile,
    /// [`Archive::read`] of a file larger than asked.
    #[error("{name} is larger than {max} bytes")]
    LargerThan {
        /// The file's name.
        name: String,
        /// The most that was asked.
        max: usize,
    },
    /// An entry's bytes could not be unpacked (broken deflate, a CRC that does not match, a read or a write failed).
    #[error("{name} could not be unpacked ({reason})")]
    Unpack {
        /// The entry's name.
        name: String,
        /// Why.
        reason: String,
    },
    /// No cache folder was given.
    #[error("no cache folder given")]
    NoCache,
    /// The cache folder is not there.
    #[error("the cache folder is not there ({reason})")]
    CacheMissing {
        /// Why.
        reason: String,
    },
    /// The cache holds the package's name as something other than a folder.
    #[error("{hex} is in the cache and is not a folder")]
    CacheNotFolder {
        /// The package's SHA-256.
        hex: String,
    },
    /// No fresh folder could be made.
    #[error("no fresh folder could be made in the cache ({reason})")]
    NoFreshFolder {
        /// Why.
        reason: String,
    },
    /// A folder of an entry's path could not be made.
    #[error("the folder for {name} could not be made ({reason})")]
    FolderNotMade {
        /// The entry's name.
        name: String,
        /// Why.
        reason: String,
    },
    /// A folder of an entry's path is there and is not a folder (a file, a symlink).
    #[error("the folder for {name} is not a folder")]
    NotAFolder {
        /// The entry's name.
        name: String,
    },
    /// A file could not be created (it is there already, a symlink included).
    #[error("{name} could not be made ({reason})")]
    FileNotMade {
        /// The entry's name.
        name: String,
        /// Why.
        reason: String,
    },
    /// A file could not be flushed.
    #[error("{name} could not be written ({reason})")]
    NotWritten {
        /// The entry's name.
        name: String,
        /// Why.
        reason: String,
    },
    /// The fresh folder could not be flushed.
    #[error("the unpacked folder could not be written ({reason})")]
    FolderNotWritten {
        /// Why.
        reason: String,
    },
    /// The fresh folder could not be renamed into place (and no other unpack put one there).
    #[error("the unpacked folder could not be put in place ({reason})")]
    NotPlaced {
        /// Why.
        reason: String,
    },
}

impl ArchiveError {
    /// A stable code for the kind of error, which never changes meaning.
    #[must_use]
    pub fn code(&self) -> &'static str {
        use ArchiveError as E;
        match self {
            E::Open { .. } => "archive.open",
            E::Unreadable => "archive.unreadable",
            E::NotZip => "archive.not_zip",
            E::TwoEnds => "archive.two_ends",
            E::Zip64NoLocator => "archive.zip64_no_locator",
            E::SeveralDisks => "archive.several_disks",
            E::Zip64NoEnd => "archive.zip64_no_end",
            E::BetweenDirectoryAndEnd => "archive.between_directory_and_end",
            E::TooManyEntries { .. } => "archive.too_many_entries",
            E::CentralDamaged { .. } => "archive.central_damaged",
            E::NameUnreadable { .. } => "archive.name_unreadable",
            E::ExtraPastEnd => "archive.extra_past_end",
            E::NotUtf8 => "archive.not_utf8",
            E::NotAsciiUnmarked => "archive.not_ascii_unmarked",
            E::NulInName => "archive.nul_in_name",
            E::NoName => "archive.no_name",
            E::NameTooLong { .. } => "archive.name_too_long",
            E::NamedSlash => "archive.named_slash",
            E::Absolute { .. } => "archive.absolute",
            E::EmptyPart { .. } => "archive.empty_part",
            E::DotPart { .. } => "archive.dot_part",
            E::PartTooLong { .. } => "archive.part_too_long",
            E::TrailingDot { .. } => "archive.trailing_dot",
            E::DeviceName { .. } => "archive.device_name",
            E::ShortName { .. } => "archive.short_name",
            E::ControlInName => "archive.control_in_name",
            E::Backslash { .. } => "archive.backslash",
            E::Colon { .. } => "archive.colon",
            E::WindowsChar { .. } => "archive.windows_char",
            E::Combining { .. } => "archive.combining",
            E::Nested { .. } => "archive.nested",
            E::Entry { problem, .. } => problem.code(),
            E::TooMuchTotal => "archive.too_much_total",
            E::Overlap { .. } => "archive.overlap",
            E::TwoNamed { .. } => "archive.two_named",
            E::FileAndFolder { .. } => "archive.file_and_folder",
            E::NoSuchFile => "archive.no_such_file",
            E::LargerThan { .. } => "archive.larger_than",
            E::Unpack { .. } => "archive.unpack",
            E::NoCache => "archive.no_cache",
            E::CacheMissing { .. } => "archive.cache_missing",
            E::CacheNotFolder { .. } => "archive.cache_not_folder",
            E::NoFreshFolder { .. } => "archive.no_fresh_folder",
            E::FolderNotMade { .. } => "archive.folder_not_made",
            E::NotAFolder { .. } => "archive.not_a_folder",
            E::FileNotMade { .. } => "archive.file_not_made",
            E::NotWritten { .. } => "archive.not_written",
            E::FolderNotWritten { .. } => "archive.folder_not_written",
            E::NotPlaced { .. } => "archive.not_placed",
        }
    }
}

/// An archive checked whole: its entries, in the central directory's order, and its bytes to unpack them from.
pub struct Archive {
    src: Source,
    length: u64,
    entries: Vec<Entry>,
    manifest: Option<usize>,
}

impl std::fmt::Debug for Archive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Archive").field("length", &self.length).field("entries", &self.entries.len()).finish()
    }
}

/// The limits as the archive keeps them: the defaults when none are given, a ratio of 0 taken as 1, a name's limit
/// at most [`MAX_NAME`].
fn limits_of(limits: Option<&Limits>) -> Limits {
    let mut l = limits.copied().unwrap_or_default();
    l.max_ratio = l.max_ratio.max(1);
    l.max_name = l.max_name.min(MAX_NAME);
    l
}

impl Archive {
    /// The archive at `path`, checked whole (`limits` `None`: the defaults).
    pub fn open(path: &Path, limits: Option<&Limits>) -> Result<Archive, ArchiveError> {
        let file = fs::File::open(path).map_err(|e| ArchiveError::Open { reason: e.to_string() })?;
        let meta = file.metadata().map_err(|e| ArchiveError::Open { reason: e.to_string() })?;
        if !meta.is_file() {
            return Err(ArchiveError::Open { reason: "not a file".to_owned() });
        }
        Archive::checked(Source::File(file), meta.len(), limits)
    }

    /// The same over bytes in memory (the tests' and a fuzzer's way in).
    pub fn open_memory(data: Vec<u8>, limits: Option<&Limits>) -> Result<Archive, ArchiveError> {
        let length = data.len() as u64;
        Archive::checked(Source::Memory(data), length, limits)
    }

    fn checked(src: Source, length: u64, limits: Option<&Limits>) -> Result<Archive, ArchiveError> {
        let lim = limits_of(limits);
        let entries = zip::read_entries(&src, length, &lim)?;
        let manifest = entries.iter().rposition(|e| !e.folder && mod_manifest::is_name(&e.name));
        Ok(Archive { src, length, entries, manifest })
    }

    /// How many entries, folders included.
    #[must_use]
    pub fn count(&self) -> usize {
        self.entries.len()
    }

    /// Entry `i`'s name: the checked UTF-8 name with '/' between parts and without a folder's trailing '/'.
    #[must_use]
    pub fn name(&self, i: usize) -> Option<&str> {
        self.entries.get(i).map(|e| e.name.as_str())
    }

    /// Whether entry `i` is a folder.
    #[must_use]
    pub fn is_folder(&self, i: usize) -> bool {
        self.entries.get(i).is_some_and(|e| e.folder)
    }

    /// Entry `i`'s unpacked size (0 past the last).
    #[must_use]
    pub fn size(&self, i: usize) -> u64 {
        self.entries.get(i).map_or(0, |e| e.size)
    }

    /// The entry of exactly that name (bytes, case and all).
    #[must_use]
    pub fn find(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.name == name)
    }

    /// Whether a manifest (`mod.toml`) is at the archive's root: a package.
    #[must_use]
    pub fn manifest(&self) -> bool {
        self.manifest.is_some()
    }

    /// Whether it has no manifest and a folder named romfs or exefs (any case) among the first four parts of a path:
    /// an emulator mod's layout (docs/dev/reference/mods.md).
    #[must_use]
    pub fn is_emulator_mod(&self) -> bool {
        if self.manifest.is_some() {
            return false;
        }
        self.entries.iter().any(|e| {
            let parts: Vec<&str> = e.key.split('/').collect();
            parts.iter().take(4).enumerate().any(|(depth, p)| {
                // (a folder: a part with more after it, or a folder entry's last part)
                let folder = depth + 1 < parts.len() || e.folder;
                folder && (*p == "romfs" || *p == "exefs")
            })
        })
    }

    /// Entry `i`'s bytes, when it is a file that unpacks to at most `max` bytes (mod.toml).
    pub fn read(&self, i: usize, max: usize) -> Result<Vec<u8>, ArchiveError> {
        let e = self.entries.get(i).filter(|e| !e.folder).ok_or(ArchiveError::NoSuchFile)?;
        if e.size > max as u64 {
            return Err(ArchiveError::LargerThan { name: e.name.clone(), max });
        }
        let mut out = Vec::with_capacity(e.size as usize);
        zip::extract(&self.src, self.length, e, &mut |chunk| {
            out.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(out)
    }

    /// The SHA-256 of the archive's bytes, as 64 lower-case hex digits.
    pub fn sha256(&self) -> Result<String, ArchiveError> {
        let mut s = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut at = 0u64;
        while at < self.length {
            let n = (self.length - at).min(buf.len() as u64) as usize;
            self.src.read_at(at, &mut buf[..n], self.length).map_err(|_| ArchiveError::Unreadable)?;
            s.update(&buf[..n]);
            at += n as u64;
        }
        Ok(format!("{:x}", s.finalize()))
    }

    /// Every entry unpacked into `<cache>/<sha256>` (`cache`: an existing folder): that folder's path, holding the
    /// package (unpacked now, or before). A folder unpacked before is checked against the package at each call, byte
    /// for byte, and holds no other file: the game may write `modcache/`, so one changed since (a script, a file of its
    /// RomFS) is removed and unpacked again. On an error nothing is left behind.
    pub fn unpack(&self, cache: &Path) -> Result<PathBuf, ArchiveError> {
        let hex = self.sha256()?;
        if cache.as_os_str().is_empty() {
            return Err(ArchiveError::NoCache);
        }
        match fs::metadata(cache) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(ArchiveError::CacheMissing { reason: "not a folder".to_owned() }),
            Err(e) => return Err(ArchiveError::CacheMissing { reason: e.to_string() }),
        }
        let done = cache.join(&hex);
        if let Ok(m) = fs::symlink_metadata(&done) {
            if !m.is_dir() {
                return Err(ArchiveError::CacheNotFolder { hex });
            }
            // (unpacked before: used when it still holds the package's bytes and nothing else)
            if self.holds(&done) {
                return Ok(done);
            }
            fs::remove_dir_all(&done).map_err(|e| ArchiveError::NotPlaced { reason: e.to_string() })?;
        }
        let fresh = fresh_folder(cache, &hex)?;
        let filled = self.entries.iter().try_for_each(|e| self.unpack_entry(e, &fresh)).and_then(|()| sync_dir(&fresh));
        if let Err(e) = filled {
            let _ = fs::remove_dir_all(&fresh);
            return Err(e);
        }
        let placed = place(&fresh, &done);
        if placed.is_err() || fs::symlink_metadata(&fresh).is_ok() {
            // (another unpack of the same package put its folder there first: ours goes)
            let _ = fs::remove_dir_all(&fresh);
        }
        if let Err(e) = placed
            && !fs::symlink_metadata(&done).is_ok_and(|m| m.is_dir())
        {
            return Err(ArchiveError::NotPlaced { reason: e.to_string() });
        }
        let _ = sync_dir(cache);
        Ok(done)
    }

    /// One entry into the fresh folder: the folders on its way made (or found made by an earlier entry, and then
    /// real folders, not links), then the file created new.
    /// Whether `root` holds exactly the package's files, each with its bytes (no symlink, no other file).
    fn holds(&self, root: &Path) -> bool {
        let mut found = Vec::new();
        if !walk_files(root, String::new(), &mut found) {
            return false;
        }
        let mut want: Vec<&str> = self.entries.iter().filter(|e| !e.folder).map(|e| e.name.as_str()).collect();
        found.sort_unstable();
        want.sort_unstable();
        if found.iter().map(String::as_str).ne(want.iter().copied()) {
            return false;
        }
        self.entries.iter().filter(|e| !e.folder).all(|e| {
            let Ok(mut file) = fs::File::open(root.join(&e.name)) else { return false };
            if !file.metadata().is_ok_and(|m| m.len() == e.size) {
                return false;
            }
            let mut have = vec![0u8; 65536];
            let same = zip::extract(&self.src, self.length, e, &mut |chunk| {
                let mut at = 0;
                while at < chunk.len() {
                    let n = (chunk.len() - at).min(have.len());
                    io::Read::read_exact(&mut file, &mut have[..n])?;
                    if have[..n] != chunk[at..at + n] {
                        return Err(io::Error::other("changed"));
                    }
                    at += n;
                }
                Ok(())
            });
            same.is_ok()
        })
    }

    fn unpack_entry(&self, e: &Entry, root: &Path) -> Result<(), ArchiveError> {
        let parts: Vec<&str> = e.name.split('/').collect();
        let mut dir = root.to_path_buf();
        let folders = if e.folder { parts.len() } else { parts.len() - 1 };
        for part in &parts[..folders] {
            dir.push(part);
            match make_dir(&dir) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(ArchiveError::FolderNotMade { name: e.name.clone(), reason: err.to_string() }),
            }
            if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                return Err(ArchiveError::NotAFolder { name: e.name.clone() });
            }
        }
        if e.folder {
            return Ok(());
        }
        let path = dir.join(parts[parts.len() - 1]);
        let mut file = new_file(&path)
            .map_err(|err| ArchiveError::FileNotMade { name: e.name.clone(), reason: err.to_string() })?;
        zip::extract(&self.src, self.length, e, &mut |chunk| file.write_all(chunk))?;
        file.sync_all().map_err(|err| ArchiveError::NotWritten { name: e.name.clone(), reason: err.to_string() })
    }
}

/// The files under `dir`, as '/'-joined names after `prefix`, into `out`: `false` at a symlink or anything not a file or a
/// folder, or a name that is not Unicode.
fn walk_files(dir: &Path, prefix: String, out: &mut Vec<String>) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return false };
    for e in rd {
        let Ok(e) = e else { return false };
        let Ok(t) = e.file_type() else { return false };
        let Some(name) = e.file_name().to_str().map(|n| format!("{prefix}{n}")) else { return false };
        if t.is_dir() {
            if !walk_files(&e.path(), format!("{name}/"), out) {
                return false;
            }
        } else if t.is_file() {
            out.push(name);
        } else {
            return false;
        }
    }
    true
}

/// A folder made new (0755 on Unix).
fn make_dir(path: &Path) -> io::Result<()> {
    #[cfg_attr(not(unix), expect(unused_mut, reason = "the mode is set on Unix only"))]
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o755);
    b.create(path)
}

/// A file created new, never through a symlink (0644 on Unix).
fn new_file(path: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o644);
    o.open(path)
}

/// A folder's entries flushed (Unix; Windows has no such call for a folder).
fn sync_dir(path: &Path) -> Result<(), ArchiveError> {
    #[cfg(unix)]
    {
        fs::File::open(path)
            .and_then(|d| d.sync_all())
            .map_err(|e| ArchiveError::FolderNotWritten { reason: e.to_string() })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// A name no other unpack is using (the process, the time and a counter; `create_dir` decides): the fresh folder.
fn fresh_folder(cache: &Path, hex: &str) -> Result<PathBuf, ArchiveError> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut last = None;
    for _ in 0..100 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed) + 1;
        let path = cache.join(format!(".unpack-{}-{}-{secs:x}-{n}", &hex[..16], std::process::id()));
        match make_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(ArchiveError::NoFreshFolder { reason: e.to_string() }),
        }
    }
    Err(ArchiveError::NoFreshFolder { reason: last.map_or_else(String::new, |e| e.to_string()) })
}

/// The fresh folder renamed into place. On Windows a scanner or an indexer can hold a file of it for a moment: a
/// rename denied or shared is tried again, five more times, waiting longer each time.
fn place(fresh: &Path, done: &Path) -> io::Result<()> {
    let mut tries = 0u32;
    loop {
        match fs::rename(fresh, done) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let held = cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32));
                tries += 1;
                if !held || tries >= 6 || fs::symlink_metadata(done).is_ok_and(|m| m.is_dir()) {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(50 << tries));
            }
        }
    }
}

/// The fresh folders an unpack left in `cache` (`.unpack-*`: a run stopped in the middle of one) removed, when they
/// were last written at least `min_age` ago (younger ones may be another run's unpack, going on now). Links are
/// removed as links, never followed. How many were found to remove.
#[must_use]
pub fn sweep(cache: &Path, min_age: Duration) -> usize {
    let Ok(dir) = fs::read_dir(cache) else { return 0 };
    let now = SystemTime::now();
    let mut removed = 0;
    for de in dir.flatten() {
        if !de.file_name().to_string_lossy().starts_with(".unpack-") {
            continue;
        }
        let path = de.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        let Ok(at) = meta.modified() else { continue };
        // (a time in the future, or too young)
        match now.duration_since(at) {
            Ok(age) if age >= min_age => {}
            _ => continue,
        }
        let kind = meta.file_type();
        if kind.is_dir() {
            let _ = fs::remove_dir_all(&path);
        } else if kind.is_symlink() {
            // (a symlink to a folder is a folder's symlink on Windows, a file on Unix)
            if fs::remove_file(&path).is_err() {
                let _ = fs::remove_dir(&path);
            }
        } else if cfg!(unix) {
            let _ = fs::remove_file(&path);
        } else {
            continue;
        }
        removed += 1;
    }
    removed
}

/// A zip of `files` (name, bytes), stored, for other crates' tests (feature `testkit`): a package as a player has one.
#[cfg(any(test, feature = "testkit"))]
#[must_use]
pub fn stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crate::crc::crc32(data);
        let local = out.len() as u32;
        let head = |b: &mut Vec<u8>| {
            b.extend_from_slice(&0u16.to_le_bytes()); // flags
            b.extend_from_slice(&0u16.to_le_bytes()); // stored
            b.extend_from_slice(&[0; 4]);
            b.extend_from_slice(&crc.to_le_bytes());
            b.extend_from_slice(&(data.len() as u32).to_le_bytes());
            b.extend_from_slice(&(data.len() as u32).to_le_bytes());
            b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        head(&mut out);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 3, 20, 0]);
        head(&mut central);
        central.extend_from_slice(&[0; 8]);
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&local.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_testkits_zip_opens() {
        let a = Archive::open_memory(stored_zip(&[("mod.toml", b""), ("main.js", b"x")]), None).unwrap();
        assert!(a.find("mod.toml").is_some());
    }

    /// One entry of a zip made by hand.
    struct Item {
        name: Vec<u8>,
        data: Vec<u8>,
        deflate: bool,
        flags: u16,
        attr: u32,
    }

    fn file(name: &str, data: &[u8]) -> Item {
        Item { name: name.as_bytes().to_vec(), data: data.to_vec(), deflate: false, flags: 0, attr: 0 }
    }

    /// A zip of the items: local headers and data, the central directory, the end record (with `comment`).
    fn zip(items: &[Item], comment: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for it in items {
            let packed = if it.deflate { miniz_oxide::deflate::compress_to_vec(&it.data, 6) } else { it.data.clone() };
            let method: u16 = if it.deflate { 8 } else { 0 };
            let crc = crate::crc::crc32(&it.data);
            let local = out.len() as u32;
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&it.flags.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(it.data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(it.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&it.name);
            out.extend_from_slice(&packed);
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&[20, 3, 20, 0]);
            central.extend_from_slice(&it.flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 4]);
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            central.extend_from_slice(&(it.data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(it.name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attributes
            central.extend_from_slice(&it.attr.to_le_bytes());
            central.extend_from_slice(&local.to_le_bytes());
            central.extend_from_slice(&it.name);
        }
        let cd_ofs = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_ofs.to_le_bytes());
        out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        out.extend_from_slice(comment);
        out
    }

    fn open(bytes: Vec<u8>) -> Result<Archive, ArchiveError> {
        Archive::open_memory(bytes, None)
    }

    fn refusal(items: &[Item]) -> &'static str {
        open(zip(items, b"")).unwrap_err().code()
    }

    #[test]
    fn reads_a_package() {
        let mut big = file("romfs/Data/big.bin", &[7u8; 5000]);
        big.deflate = true;
        let a = open(zip(&[file("mod.toml", b"api = \"0.1\""), file("romfs/", b""), big], b"a comment")).unwrap();
        assert_eq!(a.count(), 3);
        assert!(a.manifest());
        assert!(!a.is_emulator_mod());
        assert_eq!(a.name(1), Some("romfs"));
        assert!(a.is_folder(1));
        let i = a.find("romfs/Data/big.bin").unwrap();
        assert_eq!(a.size(i), 5000);
        assert_eq!(a.read(i, 5000).unwrap(), vec![7u8; 5000]);
        assert_eq!(a.read(i, 4999).unwrap_err().code(), "archive.larger_than");
        assert_eq!(a.read(1, 10).unwrap_err().code(), "archive.no_such_file");
        assert_eq!(a.read(0, 20).unwrap(), b"api = \"0.1\"");
        assert_eq!(a.sha256().unwrap().len(), 64);
    }

    #[test]
    fn finds_an_emulator_mod() {
        let a = open(zip(&[file("My Mod/Exefs/main.npdm", b"x")], b"")).unwrap();
        assert!(a.is_emulator_mod());
        let deep = open(zip(&[file("a/b/c/d/romfs/x", b"x")], b"")).unwrap();
        assert!(!deep.is_emulator_mod(), "deeper than four levels");
    }

    #[test]
    fn refuses_the_whole_archive() {
        assert_eq!(open(b"not a zip at all, long enough to look".to_vec()).unwrap_err().code(), "archive.not_zip");
        // (a second end record inside the comment that ends the file too)
        let inner = zip(&[], b"");
        let mut fake = inner.clone();
        fake[20..22].copy_from_slice(&0u16.to_le_bytes());
        let two = zip(&[file("a", b"a")], &fake);
        assert_eq!(open(two).unwrap_err().code(), "archive.two_ends");
        // (bytes between the central directory and its end record)
        let mut gap = zip(&[file("a", b"a")], b"");
        let end = gap.len() - 22;
        gap.insert(end, 0);
        assert_eq!(open(gap).unwrap_err().code(), "archive.between_directory_and_end");
        let mut disks = zip(&[file("a", b"a")], b"");
        let end = disks.len() - 22;
        disks[end + 4] = 1;
        assert_eq!(open(disks).unwrap_err().code(), "archive.several_disks");
        let lim = Limits { max_entries: 1, ..Limits::default() };
        let two_files = zip(&[file("a", b"a"), file("b", b"b")], b"");
        assert_eq!(Archive::open_memory(two_files, Some(&lim)).unwrap_err().code(), "archive.too_many_entries");
    }

    #[test]
    fn refuses_entries() {
        assert_eq!(refusal(&[file("a/../b", b"x")]), "archive.dot_part");
        assert_eq!(refusal(&[file("A.txt", b"x"), file("a.TXT", b"y")]), "archive.two_named");
        assert_eq!(refusal(&[file("a", b"x"), file("A/b", b"y")]), "archive.file_and_folder");
        assert_eq!(refusal(&[file("inner.lsmod", b"x")]), "archive.nested");
        let mut enc = file("a", b"x");
        enc.flags = 1;
        assert_eq!(refusal(&[enc]), "archive.encrypted");
        let mut symlink = file("a", b"x");
        symlink.attr = 0o120_777 << 16;
        assert_eq!(refusal(&[symlink]), "archive.symlink");
        let mut reparse = file("a", b"x");
        reparse.attr = 0x400;
        assert_eq!(refusal(&[reparse]), "archive.reparse");
        let mut fattr = file("a", b"x");
        fattr.attr = 0x10;
        assert_eq!(refusal(&[fattr]), "archive.folder_attribute");
        assert_eq!(refusal(&[file("d/", b"x")]), "archive.folder_with_data");
        let mut latin = file("a", b"x");
        latin.name = b"caf\xC3\xA9".to_vec();
        assert_eq!(refusal(&[latin]), "archive.not_ascii_unmarked");
        let mut marked = file("a", b"x");
        marked.name = "café".as_bytes().to_vec();
        marked.flags = 0x800;
        assert!(open(zip(&[marked], b"")).is_ok());
        let mut ratio = file("zeros", &vec![0u8; 3 << 20]);
        ratio.deflate = true;
        assert_eq!(refusal(&[ratio]), "archive.ratio");
        let lim = Limits { max_total: 3, ..Limits::default() };
        let total = zip(&[file("a", b"ab"), file("b", b"cd")], b"");
        assert_eq!(Archive::open_memory(total, Some(&lim)).unwrap_err().code(), "archive.too_much_total");
    }

    #[test]
    fn refuses_a_local_header_that_differs() {
        let mut z = zip(&[file("abc", b"x")], b"");
        z[30] = b'x'; // (the local header's name)
        assert_eq!(open(z).unwrap_err().code(), "archive.local_other_name");
        let mut m = zip(&[file("abc", b"x")], b"");
        m[8] = 8; // (the local header's method)
        assert_eq!(open(m).unwrap_err().code(), "archive.local_other_method");
    }

    #[test]
    fn refuses_bytes_that_are_an_archive_and_a_wrong_crc() {
        let a = open(zip(&[file("data.bin", b"PK\x03\x04 and more")], b"")).unwrap();
        assert_eq!(a.read(0, 100).unwrap_err().code(), "archive.nested");
        let mut z = zip(&[file("t", b"hello")], b"");
        z[30 + 1] = b'j'; // (the data, after the 30-byte header and the 1-byte name)
        let b = open(z).unwrap();
        assert_eq!(b.read(0, 100).unwrap_err().code(), "archive.unpack");
    }

    #[test]
    fn takes_an_info_zip_unicode_path() {
        // (an ASCII stand-in name, and the UTF-8 one in a 0x7075 field with the stand-in's CRC)
        let mut z = zip(&[file("cafe", b"x")], b"");
        let crc = crate::crc::crc32(b"cafe");
        let real = "café".as_bytes();
        let mut field = vec![];
        field.extend_from_slice(&0x7075u16.to_le_bytes());
        field.extend_from_slice(&((5 + real.len()) as u16).to_le_bytes());
        field.push(1);
        field.extend_from_slice(&crc.to_le_bytes());
        field.extend_from_slice(real);
        // (put it after the central header's name and grow the central directory's size in the end record)
        let cd = u32::from_le_bytes(z[z.len() - 6..z.len() - 2].try_into().unwrap()) as usize;
        let name_end = cd + 46 + 4;
        z.splice(name_end..name_end, field.iter().copied());
        z[cd + 30..cd + 32].copy_from_slice(&(field.len() as u16).to_le_bytes());
        let end = z.len() - 22;
        let size = u32::from_le_bytes(z[end + 12..end + 16].try_into().unwrap()) + field.len() as u32;
        z[end + 12..end + 16].copy_from_slice(&size.to_le_bytes());
        let a = open(z).unwrap();
        assert_eq!(a.name(0), Some("café"));
    }

    #[test]
    fn unpacks_once_into_the_cache_and_sweeps() {
        let base = std::env::temp_dir().join(format!("claysong-archive-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let a = open(zip(&[file("mod.toml", b""), file("romfs/a/b.txt", b"bee")], b"")).unwrap();
        let done = a.unpack(&base).unwrap();
        assert_eq!(done, base.join(a.sha256().unwrap()));
        assert_eq!(fs::read(done.join("romfs/a/b.txt")).unwrap(), b"bee");
        assert_eq!(a.unpack(&base).unwrap(), done, "found unpacked before");
        // (changed since, or a file added: unpacked again, as the package has it)
        fs::write(done.join("romfs/a/b.txt"), b"wasp").unwrap();
        assert_eq!(a.unpack(&base).unwrap(), done);
        assert_eq!(fs::read(done.join("romfs/a/b.txt")).unwrap(), b"bee", "its bytes again");
        fs::write(done.join("romfs/a/b.txt"), b"bed").unwrap();
        assert_eq!(a.unpack(&base).unwrap(), done);
        assert_eq!(fs::read(done.join("romfs/a/b.txt")).unwrap(), b"bee", "the same size, other bytes");
        fs::write(done.join("main.js"), b"evil()").unwrap();
        assert_eq!(a.unpack(&base).unwrap(), done);
        assert!(!done.join("main.js").exists(), "no file the package has not");
        assert!(fs::read_dir(&base).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')));
        fs::create_dir(base.join(".unpack-old")).unwrap();
        assert_eq!(sweep(&base, Duration::from_secs(3600)), 0, "too young");
        assert_eq!(sweep(&base, Duration::ZERO), 1);
        assert!(!base.join(".unpack-old").exists());
        assert_eq!(a.unpack(Path::new("")).unwrap_err().code(), "archive.no_cache");
        let _ = fs::remove_dir_all(&base);
    }
}
