//! Packages: a mod in one file (`.lsmod`, a `.zip` with `mod.toml` at its root), read through the content layer's
//! archive reader ([`ArchivePackages`]), or not at all ([`NoPackages`]).

use std::path::{Path, PathBuf};

/// Why a package, or one of its files, cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    /// The archive reader refused it.
    #[error(transparent)]
    Archive(#[from] content::archive::ArchiveError),
    /// The file asked for is not in it.
    #[error("{0} is not in the package")]
    Missing(String),
    /// This build has no archive reader.
    #[error("packages cannot be read in this build")]
    Unsupported,
}

/// A package: a mod in one file, read by the content layer's archive reader (`content::archive`).
pub trait Package {
    /// Whether a `mod.toml` is at its root.
    fn manifest(&self) -> Result<bool, PackageError>;
    /// One file of it, at most `limit` bytes.
    fn read(&self, name: &str, limit: usize) -> Result<Vec<u8>, PackageError>;
    /// Its files' names (`/` between parts; folders left out).
    fn names(&self) -> Vec<String>;
    /// Its files unpacked under `cache` (into a folder named by its content), the folder given back.
    fn unpack(&self, cache: &Path) -> Result<PathBuf, PackageError>;
}

/// The archive reader the loader opens packages with (`content` implements it).
pub trait Packages: Send + Sync {
    /// The package at `path`, or why it cannot be read.
    fn open(&self, path: &Path) -> Result<Box<dyn Package>, PackageError>;
}

/// The archive reader the game opens packages with: the content layer's (`content::archive`), a package checked whole
/// when it is opened. The game's loader and the tools' reading of what it will do take the same one.
#[derive(Debug, Default, Clone, Copy)]
pub struct ArchivePackages;

/// One package, open.
struct ArchivePackage(content::archive::Archive);

impl Package for ArchivePackage {
    fn manifest(&self) -> Result<bool, PackageError> {
        Ok(self.0.manifest())
    }

    fn read(&self, name: &str, limit: usize) -> Result<Vec<u8>, PackageError> {
        let i = self.0.find(name).ok_or_else(|| PackageError::Missing(name.to_owned()))?;
        Ok(self.0.read(i, limit)?)
    }

    fn names(&self) -> Vec<String> {
        (0..self.0.count())
            .filter(|&i| !self.0.is_folder(i))
            .filter_map(|i| self.0.name(i).map(str::to_owned))
            .collect()
    }

    fn unpack(&self, cache: &Path) -> Result<PathBuf, PackageError> {
        Ok(self.0.unpack(cache)?)
    }
}

impl Packages for ArchivePackages {
    fn open(&self, path: &Path) -> Result<Box<dyn Package>, PackageError> {
        Ok(Box::new(ArchivePackage(content::archive::Archive::open(path, None)?)))
    }
}

/// No packages at all: every `.lsmod` cannot be read (a run without the content layer).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoPackages;

impl Packages for NoPackages {
    fn open(&self, _path: &Path) -> Result<Box<dyn Package>, PackageError> {
        Err(PackageError::Unsupported)
    }
}
