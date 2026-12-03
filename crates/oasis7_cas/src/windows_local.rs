//! Native local ProcessCrash namespace operations; no directory-sync emulation.
//! Serialize replace through identity/flush within this process; public CAS
//! mutations additionally hold their existing cross-process retention guard.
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
static PUBLICATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn invalid() -> io::Error {
    io::Error::other("RecoveryRequired: Windows CAS namespace identity")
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
pub(super) fn options(options: &mut OpenOptions) {
    options
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
}
pub(super) fn identity(file: &File) -> io::Result<Vec<u8>> {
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
        || (file.metadata()?.is_file() && basic.nNumberOfLinks == 0)
    {
        return Err(invalid());
    }
    let mut bytes = info.VolumeSerialNumber.to_le_bytes().to_vec();
    bytes.extend_from_slice(&info.FileId.Identifier);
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
    let file = open_regular(path, true)?;
    if identity(&directory)?[..8] != identity(&file)?[..8] {
        return Err(invalid());
    }
    file.sync_all()
}
pub(super) fn publish(source: &Path, destination: &Path) -> io::Result<()> {
    let _publication = PUBLICATION.lock().map_err(|_| invalid())?;
    validate_path(destination)?;
    let parent = source.parent().ok_or_else(invalid)?;
    if destination.parent() != Some(parent) {
        return Err(invalid());
    }
    let _directory = directory(parent)?;
    let original = identity(&open_regular(source, false)?)?;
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
    let published = open_regular(destination, true)?;
    if identity(&published)? != original {
        return Err(invalid());
    }
    published.sync_all()
}
pub(super) fn open_regular(path: &Path, write: bool) -> io::Result<File> {
    validate_path(path)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(write);
    options(&mut opts);
    let file = opts.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    identity(&file)?;
    Ok(file)
}
pub(super) fn confirm_directory(path: &Path) -> io::Result<()> {
    directory(path).map(|_| ())
}
pub(super) fn confirm_deleted(path: &Path) -> io::Result<()> {
    let parent = path.parent().ok_or_else(invalid)?;
    let held = directory(parent)?;
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
        Ok(_) => return Err(invalid()),
    }
    if identity(&held)? != identity(&directory(parent)?)? {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn one_link(file: &File) -> io::Result<()> {
    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: this exact ABI buffer and borrowed handle live through the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut basic) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if basic.nNumberOfLinks != 1 {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    validate_path(path)?;
    let parent = path.parent().ok_or_else(invalid)?;
    let held = directory(parent)?;
    fs::remove_file(path)?;
    confirm_deleted(path)?;
    if identity(&held)? != identity(&directory(parent)?)? {
        return Err(invalid());
    }
    Ok(())
}
