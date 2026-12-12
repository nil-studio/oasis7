//! Local namespace publication. Windows guarantees process crash recovery,
//! not Unix directory-fsync or power-loss durability.
#[cfg(not(windows))]
use std::fs;
use std::{io, path::Path};

pub(super) fn validate_path(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return windows::validate_path(path);
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}
pub(super) fn publish(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return windows::publish(source, destination);
    #[cfg(not(windows))]
    fs::rename(source, destination)
}
/// Unix flushes the directory; Windows validates the completed namespace and
/// flushes the authoritative file. These are distinct fault-domain contracts.
pub(super) fn confirm_namespace(directory: &Path, file: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = file;
        super::fence_identity::sync_directory(directory)
    }
    #[cfg(windows)]
    {
        windows::confirm_namespace(directory, file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (directory, file);
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
pub(super) mod windows {
    use std::{
        fs::{self, File, OpenOptions},
        io,
        os::windows::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::{Component, Path, PathBuf, Prefix},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, MOVEFILE_REPLACE_EXISTING,
        MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    fn invalid() -> io::Error {
        io::Error::other("RecoveryRequired: Windows local file identity")
    }
    pub(super) fn validate_path(path: &Path) -> io::Result<()> {
        for part in path.components() {
            match part {
                Component::Prefix(prefix)
                    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) =>
                {
                    return Err(invalid());
                }
                Component::Normal(name) => {
                    let name = name.to_str().ok_or_else(invalid)?;
                    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
                    if name.contains([':', '\0'])
                        || name.ends_with(['.', ' '])
                        || matches!(
                            stem.as_str(),
                            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                        )
                        || ["COM", "LPT"].iter().any(|prefix| {
                            stem.strip_prefix(prefix).is_some_and(|tail| {
                                matches!(
                                    tail,
                                    "1" | "2"
                                        | "3"
                                        | "4"
                                        | "5"
                                        | "6"
                                        | "7"
                                        | "8"
                                        | "9"
                                        | "¹"
                                        | "²"
                                        | "³"
                                )
                            })
                        })
                    {
                        return Err(invalid());
                    }
                }
                _ => (),
            }
        }
        let mut prefix = PathBuf::new();
        for part in path.components() {
            prefix.push(part.as_os_str());
            if matches!(part, Component::Prefix(_)) {
                continue;
            }
            match fs::symlink_metadata(&prefix) {
                Ok(metadata) if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                    return Err(invalid());
                }
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
    pub(in super::super) fn options(options: &mut OpenOptions) {
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }
    pub(in super::super) fn identity(file: &File) -> io::Result<[u8; 24]> {
        let mut info = FILE_ID_INFO::default();
        let mut basic = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: both buffers have their declared ABI sizes and the borrowed
        // handle remains live throughout each synchronous metadata query.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&raw mut info).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        } == 0
            || unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut basic) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if info.FileId.Identifier == [0; 16]
            || basic.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (file.metadata()?.is_file() && basic.nNumberOfLinks != 1)
        {
            return Err(invalid());
        }
        let mut bytes = [0; 24];
        bytes[..8].copy_from_slice(&info.VolumeSerialNumber.to_le_bytes());
        bytes[8..].copy_from_slice(&info.FileId.Identifier);
        Ok(bytes)
    }
    fn directory(path: &Path) -> io::Result<File> {
        validate_path(path)?;
        let mut options = OpenOptions::new();
        options.read(true);
        self::options(&mut options);
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
        let file = options.open(path)?;
        if !file.metadata()?.is_dir() {
            return Err(invalid());
        }
        identity(&file)?;
        Ok(file)
    }
    pub(super) fn confirm_namespace(parent: &Path, path: &Path) -> io::Result<()> {
        let directory = directory(parent)?;
        if path.parent() != Some(parent) {
            return Err(invalid());
        }
        let file = super::super::sequencer::open_regular(path, false)?;
        if identity(&directory)?[..8] != identity(&file)?[..8] {
            return Err(invalid());
        }
        file.sync_all()
    }
    pub(super) fn publish(source: &Path, destination: &Path) -> io::Result<()> {
        validate_path(destination)?;
        let parent = source.parent().ok_or_else(invalid)?;
        if destination.parent() != Some(parent) {
            return Err(invalid());
        }
        let _directory = directory(parent)?;
        let original = identity(&super::super::sequencer::open_regular(source, false)?)?;
        let source: Vec<_> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let name: Vec<_> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // SAFETY: the terminated UTF-16 buffers remain live, have no embedded
        // NUL, and same-parent publication never permits cross-volume copying.
        if unsafe {
            MoveFileExW(
                source.as_ptr(),
                name.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if identity(&super::super::sequencer::open_regular(destination, false)?)? != original {
            return Err(invalid());
        }
        Ok(())
    }
}
