use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsFd;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use nix::fcntl::{Flock, FlockArg, OFlag, openat};
use nix::sys::stat::Mode;

use crate::error::SignerError;

pub(crate) struct CustodyLock {
    _file: Flock<File>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PublishOptions {
    pub(crate) owner_uid: u32,
    pub(crate) owner_gid: u32,
    pub(crate) mode: u32,
    pub(crate) replace: bool,
}

impl CustodyLock {
    pub(crate) fn acquire(
        path: &Path,
        owner_uid: u32,
        owner_gid: u32,
    ) -> Result<Self, SignerError> {
        let open_options = || {
            let mut options = OpenOptions::new();
            options.read(true).write(true);
            #[cfg(unix)]
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
            options
        };
        #[cfg(unix)]
        let (file, created) = match open_options().create_new(true).open(path) {
            Ok(file) => (file, true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                (open_options().open(path)?, false)
            }
            Err(error) => return Err(SignerError::PersistenceFailed(error)),
        };
        #[cfg(not(unix))]
        return Err(SignerError::UnsupportedPlatformOrFs);

        let locked = match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(locked) => locked,
            Err((file, errno)) => {
                drop(file);
                let error: std::io::Error = errno.into();
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    return Err(SignerError::LockBusy);
                }
                return Err(SignerError::PersistenceFailed(error));
            }
        };
        #[cfg(unix)]
        {
            use nix::unistd::{Gid, Uid, fchown};
            if created {
                fchown(
                    &*locked,
                    Some(Uid::from_raw(owner_uid)),
                    Some(Gid::from_raw(owner_gid)),
                )
                .map_err(|error| SignerError::PersistenceFailed(error.into()))?;
                locked.set_permissions(fs::Permissions::from_mode(0o600))?;
                locked.sync_all()?;
            }
            let metadata = locked.metadata()?;
            if !metadata.is_file()
                || metadata.uid() != owner_uid
                || metadata.gid() != owner_gid
                || metadata.nlink() != 1
                || metadata.permissions().mode() & 0o7777 != 0o600
            {
                return Err(SignerError::InstallationDrift);
            }
        }
        Ok(Self { _file: locked })
    }
}

pub(crate) fn read_regular(path: &Path, max_bytes: usize) -> Result<Vec<u8>, SignerError> {
    let file = open_regular_file(path, max_bytes)?;
    read_open_candidate(file, max_bytes)
}

/// Check directory identity without requiring permission to list its contents.
/// The retained descriptor is never exposed as a content-capable Directory.
pub(crate) fn directory_identity(path: &Path) -> Result<fs::Metadata, SignerError> {
    directory_identity_inner(path, true)
}

fn directory_identity_inner(path: &Path, protected: bool) -> Result<fs::Metadata, SignerError> {
    crate::types::validate_absolute_path(&path.to_string_lossy())
        .map_err(|_| SignerError::InstallationDrift)?;
    let access = search_directory_access();
    let mut directory = File::open("/")?;
    for component in std::iter::once(None).chain(path.components().filter_map(|component| {
        if let Component::Normal(part) = component {
            Some(Some(part))
        } else {
            None
        }
    })) {
        if let Some(part) = component {
            directory = File::from(
                openat(
                    directory.as_fd(),
                    part,
                    access | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(map_openat_error)?,
            );
        }
        if protected {
            validate_protected_metadata(&directory.metadata()?, false)?;
            reject_extended_acl(&directory)?;
        }
    }
    Ok(directory.metadata()?)
}

fn search_directory_access() -> OFlag {
    #[cfg(target_os = "macos")]
    {
        OFlag::from_bits_retain(libc::O_SEARCH)
    }
    #[cfg(target_os = "linux")]
    {
        OFlag::O_PATH
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        OFlag::O_RDONLY
    }
}

/// A retained directory capability; subsequent operations never resolve its ancestors again.
pub(crate) struct Directory(File);

impl Directory {
    pub(crate) fn open(path: &Path, protected: bool) -> Result<Self, SignerError> {
        crate::types::validate_absolute_path(&path.to_string_lossy())
            .map_err(|_| SignerError::InstallationDrift)?;
        let mut directory = File::open("/")?;
        if protected {
            validate_protected_metadata(&directory.metadata()?, false)?;
            reject_extended_acl(&directory)?;
        }
        let parts: Vec<_> = path
            .components()
            .filter_map(|component| {
                if let Component::Normal(part) = component {
                    Some(part)
                } else {
                    None
                }
            })
            .collect();
        for (index, part) in parts.iter().enumerate() {
            // Search ancestors without requiring directory listing access.
            // The final descriptor retains the original read-capable contract.
            let access = if index + 1 == parts.len() {
                OFlag::O_RDONLY
            } else {
                search_directory_access()
            };
            directory = File::from(
                openat(
                    directory.as_fd(),
                    *part,
                    access | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                    Mode::empty(),
                )
                .map_err(map_openat_error)?,
            );
            if protected {
                validate_protected_metadata(&directory.metadata()?, false)?;
                reject_extended_acl(&directory)?;
            }
        }
        Ok(Self(directory))
    }

    pub(crate) fn metadata(&self) -> Result<fs::Metadata, SignerError> {
        Ok(self.0.metadata()?)
    }

    pub(crate) fn child(&self, name: &str, create: bool) -> Result<Self, SignerError> {
        crate::protocol::validate_id(name).map_err(|_| SignerError::InstallationDrift)?;
        if create {
            match nix::sys::stat::mkdirat(self.0.as_fd(), name, Mode::from_bits_truncate(0o700)) {
                Ok(()) => self.sync()?,
                Err(nix::errno::Errno::EEXIST) => {}
                Err(error) => return Err(SignerError::PersistenceFailed(error.into())),
            }
        }
        Ok(Self(File::from(
            openat(
                self.0.as_fd(),
                name,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(map_openat_error)?,
        )))
    }

    pub(crate) fn read(&self, name: &str, max: usize) -> Result<Vec<u8>, SignerError> {
        let file = self.open_file(name, OFlag::O_RDONLY | OFlag::O_NONBLOCK)?;
        read_open_candidate(file, max)
    }

    fn is_valid_entry_name(name: &str) -> bool {
        !name.is_empty() && !name.contains(['/', '\\', '\0']) && name != "." && name != ".."
    }

    fn open_file(&self, name: &str, flags: OFlag) -> Result<File, SignerError> {
        if !Self::is_valid_entry_name(name) {
            return Err(SignerError::InstallationDrift);
        }
        Ok(File::from(
            openat(
                self.0.as_fd(),
                name,
                flags | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(map_openat_error)?,
        ))
    }

    pub(crate) fn exists(&self, name: &str) -> Result<bool, SignerError> {
        if !Self::is_valid_entry_name(name) {
            return Err(SignerError::InstallationDrift);
        }
        match self.open_file(name, OFlag::O_RDONLY | OFlag::O_NONBLOCK) {
            Ok(file) if file.metadata()?.is_file() && file.metadata()?.nlink() == 1 => Ok(true),
            Ok(_) => Err(SignerError::InstallationDrift),
            Err(SignerError::InstallationDrift) => {
                match nix::sys::stat::fstatat(
                    self.0.as_fd(),
                    name,
                    nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
                ) {
                    Err(nix::errno::Errno::ENOENT) => Ok(false),
                    _ => Err(SignerError::InstallationDrift),
                }
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn write_new(&self, name: &str, bytes: &[u8]) -> Result<(), SignerError> {
        let mut file = self.open_file(name, OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    }

    pub(crate) fn sync(&self) -> Result<(), SignerError> {
        self.0.sync_all()?;
        Ok(())
    }
}

pub(crate) fn validate_protected_metadata(
    metadata: &fs::Metadata,
    executable: bool,
) -> Result<(), SignerError> {
    if !protected_facts(
        metadata.uid(),
        metadata.permissions().mode(),
        metadata.is_dir(),
        metadata.is_file(),
        metadata.nlink(),
        executable,
    ) {
        return Err(SignerError::InstallationDrift);
    }
    Ok(())
}

fn protected_facts(
    uid: u32,
    mode: u32,
    directory: bool,
    regular: bool,
    links: u64,
    executable: bool,
) -> bool {
    uid == 0
        && mode & 0o022 == 0
        && (directory || (regular && links == 1))
        && (!executable || mode & 0o111 != 0)
}

pub(crate) fn read_protected(
    path: &Path,
    max: usize,
    executable: bool,
) -> Result<Vec<u8>, SignerError> {
    let parent = Directory::open(path.parent().ok_or(SignerError::InstallationDrift)?, true)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(SignerError::InstallationDrift)?;
    let file = parent.open_file(name, OFlag::O_RDONLY | OFlag::O_NONBLOCK)?;
    validate_protected_metadata(&file.metadata()?, executable)?;
    reject_extended_acl(&file)?;
    read_open_candidate(file, max)
}

/// Validate an OS executable which may permit execution but not content reads.
/// Restricted to the fixed system sudo caller; release binaries still use read_protected.
pub(crate) fn validate_system_sudo_metadata(path: &Path) -> Result<(), SignerError> {
    use nix::fcntl::AtFlags;
    use nix::sys::stat::{FileStat, fstatat};
    if path != Path::new("/usr/bin/sudo") {
        return Err(SignerError::InstallationDrift);
    }
    let parent_path = path.parent().ok_or(SignerError::InstallationDrift)?;
    let parent = Directory::open(parent_path, true)?;
    let name = path.file_name().ok_or(SignerError::InstallationDrift)?;
    let observe =
        || fstatat(parent.0.as_fd(), name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(map_openat_error);
    let before = observe()?;
    let valid = |facts: &FileStat| {
        protected_facts(
            facts.st_uid,
            facts.st_mode as u32,
            false,
            facts.st_mode as u32 & libc::S_IFMT as u32 == libc::S_IFREG as u32,
            facts.st_nlink as u64,
            true,
        )
    };
    if !valid(&before) {
        return Err(SignerError::InstallationDrift);
    }
    reject_path_extended_acl(path)?;
    let after = observe()?;
    let identity = |facts: &FileStat| {
        (
            facts.st_dev,
            facts.st_ino,
            facts.st_mode,
            facts.st_nlink,
            facts.st_uid,
            facts.st_gid,
            facts.st_ctime,
            facts.st_ctime_nsec,
        )
    };
    let retained = parent.metadata()?;
    let current = Directory::open(parent_path, true)?.metadata()?;
    if !valid(&after)
        || identity(&before) != identity(&after)
        || (retained.dev(), retained.ino()) != (current.dev(), current.ino())
    {
        return Err(SignerError::InstallationDrift);
    }
    // Execution uses the fixed pathname. Protected root-owned ancestry prevents
    // caller replacement; concurrent trusted-root changes remain outside this boundary.
    Ok(())
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Darwin no-follow ACL query, never opens executable contents.
fn reject_path_extended_acl(path: &Path) -> Result<(), SignerError> {
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn acl_get_link_np(path: *const libc::c_char, kind: libc::c_int) -> *mut libc::c_void;
    }
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| SignerError::InstallationDrift)?;
    let acl = unsafe { acl_get_link_np(path.as_ptr(), 0x100) };
    validate_empty_acl(acl)
}

#[cfg(not(target_os = "macos"))]
fn reject_path_extended_acl(_path: &Path) -> Result<(), SignerError> {
    Ok(())
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Darwin libc ACL API; retained fd only, owned ACL freed exactly once.
fn reject_extended_acl(file: &File) -> Result<(), SignerError> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) };
    validate_empty_acl(acl)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Consumes one Darwin ACL allocation and frees it exactly once.
fn validate_empty_acl(acl: *mut libc::c_void) -> Result<(), SignerError> {
    unsafe extern "C" {
        fn acl_get_entry(
            acl: *mut libc::c_void,
            entry_id: libc::c_int,
            entry: *mut *mut libc::c_void,
        ) -> libc::c_int;
        fn acl_free(value: *mut libc::c_void) -> libc::c_int;
        fn acl_valid(value: *mut libc::c_void) -> libc::c_int;
    }
    // Darwin ACL_TYPE_EXTENDED = 0x100, ACL_FIRST_ENTRY = 0.
    if acl.is_null() {
        // Darwin reports ENOENT for absence of an extended ACL on an open fd.
        // The fd metadata was validated already; other retrieval failures deny.
        return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err(SignerError::InstallationDrift)
        };
    }
    let mut entry = std::ptr::null_mut();
    let valid = unsafe { acl_valid(acl) } == 0;
    let result = unsafe { acl_get_entry(acl, 0, &mut entry) };
    let no_entry =
        result == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL);
    unsafe { acl_free(acl) };
    // Darwin returns -1/EINVAL when a valid ACL has no first entry.
    if valid && no_entry {
        Ok(())
    } else {
        Err(SignerError::InstallationDrift)
    }
}

#[cfg(not(target_os = "macos"))]
fn reject_extended_acl(_file: &File) -> Result<(), SignerError> {
    Ok(())
}

/// Reads a bounded candidate from one validated file descriptor.
///
/// Every path component is opened relative to an already-open directory with
/// `O_NOFOLLOW`; metadata checks and the bounded read then use the same final
/// descriptor. The candidate must belong to `expected_owner_uid`, have no
/// group/other write bits, be singly linked, and remain within `max_bytes`.
pub fn read_candidate_bytes(
    path: &Path,
    expected_owner_uid: u32,
    max_bytes: usize,
) -> Result<Vec<u8>, SignerError> {
    let file = open_candidate_file(path, expected_owner_uid, max_bytes)?;
    read_open_candidate(file, max_bytes)
}

fn open_candidate_file(
    path: &Path,
    expected_owner_uid: u32,
    max_bytes: usize,
) -> Result<File, SignerError> {
    let file = open_regular_file(path, max_bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        if metadata.uid() != expected_owner_uid {
            return Err(SignerError::AuthorizationDenied);
        }
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err(SignerError::InvalidInput(
                "candidate must not be group- or other-writable".to_owned(),
            ));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (expected_owner_uid, max_bytes);
        return Err(SignerError::UnsupportedPlatformOrFs);
    }
    Ok(file)
}

fn open_regular_file(path: &Path, max_bytes: usize) -> Result<File, SignerError> {
    #[cfg(not(unix))]
    {
        let _ = (path, max_bytes);
        return Err(SignerError::UnsupportedPlatformOrFs);
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        use std::os::unix::fs::MetadataExt;

        let max_bytes = u64::try_from(max_bytes)
            .map_err(|_| SignerError::InvalidInput("candidate size limit is invalid".to_owned()))?;

        let mut components = Vec::new();
        if !path.is_absolute() {
            return Err(SignerError::InvalidInput(
                "candidate path must be absolute".to_owned(),
            ));
        }
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(part) => components.push(part.to_owned()),
                Component::CurDir | Component::ParentDir | Component::Prefix(_) => {
                    return Err(SignerError::InvalidInput(
                        "candidate path contains an unsafe component".to_owned(),
                    ));
                }
            }
        }
        let Some(filename) = components.pop() else {
            return Err(SignerError::InvalidInput(
                "candidate path must name a file".to_owned(),
            ));
        };

        let mut directory = File::open("/")?;
        for component in components {
            let descriptor = openat(
                directory.as_fd(),
                component.as_os_str(),
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(map_openat_error)?;
            directory = File::from(descriptor);
            if !directory.metadata()?.is_dir() {
                return Err(SignerError::InstallationDrift);
            }
        }

        let descriptor = openat(
            directory.as_fd(),
            filename.as_os_str(),
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(map_openat_error)?;
        let file = File::from(descriptor);
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(SignerError::InvalidInput(
                "candidate must be a regular file".to_owned(),
            ));
        }
        if metadata.nlink() != 1 {
            return Err(SignerError::InvalidInput(
                "candidate must be singly linked".to_owned(),
            ));
        }
        if metadata.len() > max_bytes {
            return Err(SignerError::InvalidInput(
                "candidate exceeds the size limit".to_owned(),
            ));
        }
        Ok(file)
    }
}

fn map_openat_error(error: nix::errno::Errno) -> SignerError {
    match error {
        nix::errno::Errno::ELOOP | nix::errno::Errno::ENOTDIR | nix::errno::Errno::ENOENT => {
            SignerError::InstallationDrift
        }
        _ => SignerError::PersistenceFailed(error.into()),
    }
}

fn read_open_candidate(file: File, max_bytes: usize) -> Result<Vec<u8>, SignerError> {
    #[cfg(not(unix))]
    {
        let _ = (file, max_bytes);
        return Err(SignerError::UnsupportedPlatformOrFs);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let metadata = file.metadata()?;
        let max_bytes_u64 = u64::try_from(max_bytes)
            .map_err(|_| SignerError::InvalidInput("candidate size limit is invalid".to_owned()))?;
        if !metadata.is_file() || metadata.len() > max_bytes_u64 || metadata.nlink() != 1 {
            return Err(SignerError::InvalidInput(
                "candidate metadata changed or exceeds the size limit".to_owned(),
            ));
        }
        let read_limit = max_bytes_u64.checked_add(1).ok_or_else(|| {
            SignerError::InvalidInput("candidate size limit is invalid".to_owned())
        })?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        (&file).take(read_limit).read_to_end(&mut bytes)?;
        let final_metadata = file.metadata()?;
        if bytes.len() > max_bytes
            || final_metadata.len() > max_bytes_u64
            || final_metadata.nlink() != 1
        {
            return Err(SignerError::InvalidInput(
                "candidate changed or exceeds the size limit".to_owned(),
            ));
        }
        Ok(bytes)
    }
}

struct StagingCleanupGuard<'a> {
    path: Option<&'a Path>,
}

impl Drop for StagingCleanupGuard<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn write_private_new(path: &Path, bytes: &[u8]) -> Result<(), SignerError> {
    write_private_new_with_writer(path, |file| {
        file.write_all(bytes)?;
        file.sync_all()
    })
}

pub(crate) fn write_private_new_with_writer<F>(path: &Path, writer: F) -> Result<(), SignerError>
where
    F: FnOnce(&mut fs::File) -> std::io::Result<()>,
{
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = options.open(path)?;
    if let Err(error) = writer(&mut file) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error.into());
    }
    Ok(())
}

pub(crate) fn atomic_publish(
    path: &Path,
    bytes: &[u8],
    publish_options: PublishOptions,
) -> Result<(), SignerError> {
    atomic_publish_with_hooks(path, bytes, publish_options, || Ok(()), || Ok(()))
}

pub(crate) fn atomic_publish_with_hooks<F, G>(
    path: &Path,
    bytes: &[u8],
    publish_options: PublishOptions,
    after_create_only_link: F,
    after_publish: G,
) -> Result<(), SignerError>
where
    F: FnOnce() -> Result<(), SignerError>,
    G: FnOnce() -> Result<(), SignerError>,
{
    #[cfg(not(unix))]
    {
        let _ = (
            path,
            bytes,
            publish_options,
            after_create_only_link,
            after_publish,
        );
        return Err(SignerError::UnsupportedPlatformOrFs);
    }
    #[cfg(unix)]
    {
        use nix::unistd::{Gid, Uid, fchown};

        let parent = path.parent().ok_or(SignerError::InstallationDrift)?;
        reject_symlink_components(parent)?;
        let filename = path
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(SignerError::InstallationDrift)?;
        let mut random = [0_u8; 8];
        getrandom::fill(&mut random).map_err(|_| SignerError::UnsupportedPlatformOrFs)?;
        let staging = parent.join(format!(
            ".{filename}.stage-{}-{}",
            std::process::id(),
            hex::encode(random)
        ));

        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let mut file = options.open(&staging)?;
        let mut staging_guard = StagingCleanupGuard {
            path: Some(&staging),
        };
        file.write_all(bytes)?;
        file.sync_all()?;
        fchown(
            &file,
            Some(Uid::from_raw(publish_options.owner_uid)),
            Some(Gid::from_raw(publish_options.owner_gid)),
        )
        .map_err(|error| SignerError::PersistenceFailed(error.into()))?;
        file.set_permissions(fs::Permissions::from_mode(publish_options.mode))?;
        file.sync_all()?;
        drop(file);

        if publish_options.replace {
            match fs::symlink_metadata(path) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(SignerError::InstallationDrift);
                }
                Ok(metadata) if !metadata.is_file() || metadata.nlink() != 1 => {
                    return Err(SignerError::InstallationDrift);
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(SignerError::PersistenceFailed(error)),
            }
            fs::rename(&staging, path)?;
            staging_guard.path = None;
        } else {
            fs::hard_link(&staging, path)?;
            staging_guard.path = None;
            after_create_only_link()?;
            fs::remove_file(&staging)?;
        }
        after_publish()?;
        sync_dir(parent)
    }
}

pub(crate) fn sync_file_and_parent(path: &Path) -> Result<(), SignerError> {
    #[cfg(not(unix))]
    {
        let _ = path;
        return Err(SignerError::UnsupportedPlatformOrFs);
    }
    #[cfg(unix)]
    {
        let parent = path.parent().ok_or(SignerError::InstallationDrift)?;
        reject_symlink_components(parent)?;
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(SignerError::InstallationDrift);
        }
        file.sync_all()?;
        sync_dir(parent)
    }
}

pub(crate) fn set_path_owner_mode(
    path: &Path,
    owner_uid: u32,
    owner_gid: u32,
    mode: u32,
) -> Result<(), SignerError> {
    #[cfg(not(unix))]
    {
        let _ = (path, owner_uid, owner_gid, mode);
        return Err(SignerError::UnsupportedPlatformOrFs);
    }
    #[cfg(unix)]
    {
        use nix::unistd::{Gid, Uid, fchown};

        let before = fs::symlink_metadata(path)?;
        if before.file_type().is_symlink() || (!before.is_dir() && before.nlink() != 1) {
            return Err(SignerError::InstallationDrift);
        }
        let mut options = OpenOptions::new();
        options.read(true).custom_flags(
            libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | if before.is_dir() {
                    libc::O_DIRECTORY
                } else {
                    0
                },
        );
        let file = options.open(path)?;
        let opened = file.metadata()?;
        if opened.is_dir() != before.is_dir()
            || opened.dev() != before.dev()
            || opened.ino() != before.ino()
        {
            return Err(SignerError::InstallationDrift);
        }
        fchown(
            &file,
            Some(Uid::from_raw(owner_uid)),
            Some(Gid::from_raw(owner_gid)),
        )
        .map_err(|error| SignerError::PersistenceFailed(error.into()))?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        let after = fs::symlink_metadata(path)?;
        if after.file_type().is_symlink()
            || after.dev() != opened.dev()
            || after.ino() != opened.ino()
        {
            return Err(SignerError::InstallationDrift);
        }
        Ok(())
    }
}

pub(crate) fn create_private_dir(path: &Path) -> Result<(), SignerError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(path)?;
    }
    #[cfg(not(unix))]
    return Err(SignerError::UnsupportedPlatformOrFs);
    Ok(())
}

pub(crate) fn sync_dir(path: &Path) -> Result<(), SignerError> {
    File::open(path)?.sync_all()?;
    Ok(())
}

pub(crate) fn reject_symlink(path: &Path) -> Result<(), SignerError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(SignerError::InstallationDrift);
    }
    Ok(())
}

pub(crate) fn reject_symlink_components(path: &Path) -> Result<(), SignerError> {
    if !path.is_absolute() {
        return Err(SignerError::InstallationDrift);
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => current.push(component.as_os_str()),
            Component::Normal(part) => {
                current.push(part);
                reject_symlink(&current)?;
            }
            Component::CurDir | Component::ParentDir | Component::Prefix(_) => {
                return Err(SignerError::InstallationDrift);
            }
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "local_fs_candidate_tests.rs"]
mod candidate_tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "local_fs_directory_identity_tests.rs"]
mod directory_identity_tests;
