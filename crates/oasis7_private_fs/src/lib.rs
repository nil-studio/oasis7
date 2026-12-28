//! Existing Unix operator-private file operations, independent of payloads,
//! budgets, publication authority and lock ownership. Other platforms fail closed.
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    Type,
    OwnerOrWriteMode,
    OpenIdentity,
    SyncType,
    SyncIdentity,
    EmptyLength,
    EmptyIdentity,
}
#[derive(Debug)]
pub enum Error {
    Unsupported,
    Invalid(Invalid),
    Io(io::Error),
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Unsupported => f.write_str("private filesystem platform unsupported"),
            Self::Invalid(reason) => write!(f, "invalid private filesystem: {reason:?}"),
        }
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub const fn supported() -> bool {
    cfg!(unix)
}
fn require_platform() -> Result<()> {
    if supported() {
        Ok(())
    } else {
        Err(Error::Unsupported)
    }
}
fn metadata(metadata: &fs::Metadata, directory: bool) -> Result<()> {
    require_platform()?;
    if if directory {
        !metadata.is_dir()
    } else {
        !metadata.is_file()
    } {
        return Err(Error::Invalid(Invalid::Type));
    }
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no caller preconditions.
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
            return Err(Error::Invalid(Invalid::OwnerOrWriteMode));
        }
    }
    Ok(())
}
pub fn directory(path: &Path) -> Result<()> {
    require_platform()?;
    metadata(&fs::symlink_metadata(path)?, true)
}
/// Create only the private directory name; the caller must run its own
/// file/parent barriers before publication.
pub fn create_directory(path: &Path) -> Result<()> {
    require_platform()?;
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)?;
    Ok(())
}
/// Private creation capability. The caller owns the File, lock and publication.
pub struct PrivateOpenOptions {
    inner: OpenOptions,
}
impl PrivateOpenOptions {
    pub fn read(&mut self, value: bool) -> &mut Self {
        self.inner.read(value);
        self
    }
    pub fn write(&mut self, value: bool) -> &mut Self {
        self.inner.write(value);
        self
    }
    pub fn create_new(&mut self, value: bool) -> &mut Self {
        self.inner.create_new(value);
        self
    }
    pub fn create(&mut self, value: bool) -> &mut Self {
        self.inner.create(value);
        self
    }
    pub fn truncate(&mut self, value: bool) -> &mut Self {
        self.inner.truncate(value);
        self
    }
    pub fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
        self.inner.open(path)
    }
}
pub fn file_options() -> Result<PrivateOpenOptions> {
    require_platform()?;
    let options = OpenOptions::new();
    #[cfg(unix)]
    let options = {
        let mut options = options;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        options
    };
    Ok(PrivateOpenOptions { inner: options })
}
/// Admit an existing private regular name without requiring payload read access.
pub fn exists(path: &Path) -> Result<bool> {
    require_platform()?;
    match fs::symlink_metadata(path) {
        Ok(value) => {
            metadata(&value, false)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}
pub fn open_regular(path: &Path) -> Result<File> {
    require_platform()?;
    let before = fs::symlink_metadata(path)?;
    metadata(&before, false)?;
    let file = file_options()?.read(true).open(path)?;
    let after = file.metadata()?;
    metadata(&after, false)?;
    #[cfg(unix)]
    if before.dev() != after.dev() || before.ino() != after.ino() {
        return Err(Error::Invalid(Invalid::OpenIdentity));
    }
    Ok(file)
}
/// System ancestors need not be operator-owned. This preserves their real
/// nofollow directory fsync without weakening ordinary private-path admission.
pub fn sync(path: &Path) -> Result<File> {
    require_platform()?;
    let before = fs::symlink_metadata(path)?;
    if before.file_type().is_symlink() || (!before.is_dir() && !before.is_file()) {
        return Err(Error::Invalid(Invalid::SyncType));
    }
    let file = file_options()?.read(true).open(path)?;
    let after = file.metadata()?;
    if (!after.is_dir() && !after.is_file()) || before.is_dir() != after.is_dir() {
        return Err(Error::Invalid(Invalid::SyncType));
    }
    #[cfg(unix)]
    if before.dev() != after.dev() || before.ino() != after.ino() {
        return Err(Error::Invalid(Invalid::SyncIdentity));
    }
    file.sync_all()?;
    Ok(file)
}
/// Verify a caller-held fixed empty file, including its named identity and
/// single-link requirement. This function does not acquire or release its lock.
pub fn validate_empty_file(path: &Path, _file: &File) -> Result<()> {
    require_platform()?;
    let current = fs::symlink_metadata(path)?;
    metadata(&current, false)?;
    if current.len() != 0 {
        return Err(Error::Invalid(Invalid::EmptyLength));
    }
    #[cfg(unix)]
    {
        let opened = _file.metadata()?;
        if current.dev() != opened.dev() || current.ino() != opened.ino() || current.nlink() != 1 {
            return Err(Error::Invalid(Invalid::EmptyIdentity));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
mod windows_security;

#[cfg(test)]
mod namespace_tests;

#[cfg(windows)]
#[path = "windows_namespace_bank.rs"]
mod namespace_bank;
#[cfg(unix)]
#[path = "unix_namespace_bank.rs"]
mod namespace_bank;

#[cfg(not(any(unix, windows)))]
#[path = "unsupported_namespace_bank.rs"]
mod namespace_bank;
