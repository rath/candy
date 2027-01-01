//! File identities and atomic publication shared by the CLI and native editor.
use crate::input;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp(u64, u64, u64, i64, i64, i64, i64);

#[cfg(unix)]
fn stamp(metadata: &fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    Stamp(
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

#[cfg(not(unix))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp(
    u64,
    Option<std::time::SystemTime>,
    Option<std::time::SystemTime>,
);

#[cfg(not(unix))]
fn stamp(metadata: &fs::Metadata) -> Stamp {
    Stamp(
        metadata.len(),
        metadata.modified().ok(),
        metadata.created().ok(),
    )
}

// Resolve the parent, not the last component: ordinary saves atomically replace
// the chosen directory entry. In-place callers resolve the input symlink first.
fn output_path(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(parent
        .canonicalize()
        .context("Cannot resolve output directory")?
        .join(path.file_name().context("Missing output filename")?))
}

/// An observed directory entry and the file it refers to. Keep the file open to
/// prevent inode reuse, and observe both the entry and target for symlink saves.
#[derive(Clone)]
pub struct FileVersion {
    path: PathBuf,
    file: Arc<fs::File>,
    entry: Stamp,
    content: Stamp,
}

impl FileVersion {
    pub fn open(path: &Path) -> Result<Self> {
        let path = output_path(path)?;
        let entry = stamp(&fs::symlink_metadata(&path)?);
        let file = Arc::new(input::open_regular_file(&path)?);
        let content = stamp(&file.metadata()?);
        let version = Self {
            path,
            file,
            entry,
            content,
        };
        version.verify()?;
        Ok(version)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn matches_path(&self, path: &Path) -> Result<bool> {
        Ok(self.path == output_path(path)?)
    }

    /// Reject replacement, deletion, truncation, in-place writes, and changed
    /// symlinks. A metadata-only change is deliberately treated as a conflict.
    pub fn verify(&self) -> Result<()> {
        let unchanged = (|| -> std::io::Result<bool> {
            Ok(stamp(&fs::symlink_metadata(&self.path)?) == self.entry
                && stamp(&fs::metadata(&self.path)?) == self.content
                && stamp(&self.file.metadata()?) == self.content)
        })()
        .unwrap_or(false);
        ensure!(
            unchanged,
            "File changed since it was read or saved: {}. Reopen it or save to a different path",
            self.path.display()
        );
        Ok(())
    }
}

/// Captures the destination at the start of an explicitly requested Save As.
/// A missing destination must stay missing throughout encoding.
pub enum OutputState {
    Missing(PathBuf),
    Existing(FileVersion),
}

impl OutputState {
    pub fn capture(path: &Path) -> Result<Self> {
        let path = output_path(path)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => Ok(Self::Existing(FileVersion::open(&path)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::Missing(path)),
            Err(e) => Err(e).context("Cannot inspect output image"),
        }
    }

    pub fn verify(&self) -> Result<()> {
        match self {
            Self::Existing(version) => version.verify(),
            Self::Missing(path) => {
                ensure!(
                    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                    "Output appeared while saving: {}. Save to a different path",
                    path.display()
                );
                Ok(())
            }
        }
    }

    /// Bind the observation to the actual publication path too. A symlink in
    /// a parent directory may have changed since the destination was chosen.
    pub fn verify_at(&self, path: &Path) -> Result<()> {
        let expected = match self {
            Self::Missing(path) => path.as_path(),
            Self::Existing(version) => version.path(),
        };
        ensure!(
            output_path(path)? == expected,
            "Output path changed while saving. Save to a different path"
        );
        self.verify()
    }
}

/// Protect the original path and file identity for the lifetime of a document.
#[derive(Clone)]
pub struct OriginalFile(FileVersion, usize);

impl OriginalFile {
    pub fn open(source: &Path) -> Result<Self> {
        let path = source
            .canonicalize()
            .context("Cannot resolve original image")?;
        let svg = [source, path.as_path()]
            .iter()
            .any(|path| matches!(crate::extension(path).as_str(), "svg" | "svgz"));
        let limit = if svg {
            crate::svg::MAX_SVG_BYTES
        } else {
            input::MAX_INPUT_BYTES
        };
        Ok(Self(FileVersion::open(&path)?, limit))
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
    pub fn version(&self) -> &FileVersion {
        &self.0
    }

    /// Bind the encoded bytes to the observed version, checking the opened
    /// handle before and after the bounded read and the path afterwards.
    pub fn read_bytes(&self) -> Result<Vec<u8>> {
        let file = input::open_regular_file(self.path())?;
        ensure!(
            stamp(&file.metadata()?) == self.0.content,
            "Original changed before reading"
        );
        let limit = self.1;
        input::check_size(file.metadata()?.len(), limit)?;
        let bytes = input::read_limited(&file, limit)?;
        ensure!(
            stamp(&file.metadata()?) == self.0.content,
            "Original changed while reading"
        );
        self.0.verify()?;
        Ok(bytes)
    }

    pub fn protect(&self, destination: &Path) -> Result<()> {
        let resolved = match destination.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => output_path(destination)?,
            Err(error) => return Err(error).context("Cannot resolve output image"),
        };
        ensure!(
            self.path() != resolved,
            "Choose a different output file to preserve the original"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            match fs::metadata(&resolved) {
                Ok(b) => {
                    let a = self.0.file.metadata()?;
                    ensure!(
                        a.dev() != b.dev() || a.ino() != b.ino(),
                        "Output refers to the original image"
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("Cannot inspect output image"),
            }
        }
        Ok(())
    }
}

pub fn protect_original(source: &Path, destination: &Path) -> Result<()> {
    OriginalFile::open(source)?.protect(destination)
}

/// Atomic replacement with a short, directory-scoped advisory lock around the
/// final check and rename. All Candy writers participate. Other applications
/// may ignore the lock; this is not a filesystem compare-and-swap operation.
pub fn write_atomic_checked(
    path: &Path,
    overwrite: bool,
    check: impl FnOnce(&Path) -> Result<()>,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<FileVersion> {
    let path = output_path(path)?;
    let parent = path.parent().context("Missing output directory")?;
    ensure!(
        overwrite || !path.exists(),
        "Output already exists; choose another path or use --force"
    );
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).context("Cannot create a temporary output file")?;
    write(temp.as_file_mut())?;
    let directory = fs::File::open(parent).context("Cannot open output directory")?;
    directory
        .lock()
        .context("Cannot coordinate output replacement")?;
    if overwrite {
        match fs::metadata(&path) {
            Ok(existing) => temp
                .as_file()
                .set_permissions(existing.permissions())
                .context("Cannot keep the file's permissions")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("Cannot inspect output permissions"),
        }
    }
    temp.as_file().sync_all()?;
    check(&path)?;
    let file = if overwrite {
        temp.persist(&path)
    } else {
        temp.persist_noclobber(&path)
    }
    .map_err(|e| e.error)?;
    // Use the handle returned by publication, never reopen a potentially
    // replaced path and accidentally remember somebody else's output version.
    let content = stamp(&file.metadata()?);
    let version = FileVersion {
        path,
        file: Arc::new(file),
        entry: content,
        content,
    };
    version.verify()?;
    Ok(version)
}

pub fn write_atomic(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    write_atomic_checked(path, overwrite, |_| Ok(()), write).map(|_| ())
}
