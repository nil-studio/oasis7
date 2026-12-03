//! Explicit Windows private namespace capabilities for local process-crash safety.
//! Legacy top-level APIs remain unchanged. Files and directory ancestors are
//! retained together; no raw owned handle or file conversion is exposed.
use crate::windows_security::{FOREIGN_MODIFY, Sid, invalid};
use std::{
    ffi::OsString,
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::*,
    System::SystemServices::FILE_PERSISTENT_ACLS,
    System::WindowsProgramming::{
        FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS,
    },
};

// Includes 16 bounded owned path/parent sets, one serialized 128KiB SD,
// token/path scratch, directory state and handle metadata; not kernel RAM.
pub const NAMESPACE_BYTES: usize = 1 << 20;
pub const MAX_COMPONENTS: usize = 64;
const MAX_OPEN_FILES: usize = 16;

// FILE_RENAME_INFO's variable UTF16 tail, bounded by the same limit as wide().
// Keep the official header layout without an unaligned byte buffer or pointers
// into a one-element flexible-array field.
#[repr(C)]
struct RenameInfo {
    flags: u32,
    root: HANDLE,
    name_bytes: u32,
    name: [u16; 4097],
}
const _: () = {
    assert!(
        std::mem::offset_of!(RenameInfo, flags)
            == std::mem::offset_of!(FILE_RENAME_INFO, Anonymous)
    );
    assert!(
        std::mem::offset_of!(RenameInfo, root)
            == std::mem::offset_of!(FILE_RENAME_INFO, RootDirectory)
    );
    assert!(
        std::mem::offset_of!(RenameInfo, name_bytes)
            == std::mem::offset_of!(FILE_RENAME_INFO, FileNameLength)
    );
    assert!(
        std::mem::offset_of!(RenameInfo, name) == std::mem::offset_of!(FILE_RENAME_INFO, FileName)
    );
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRole {
    Data,
    Lease,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SecurityFacts {
    /// All raw non-owner grants, including generic and inherit-only bits.
    pub foreign_allow_mask: u32,
    /// Applicable direct grants to the captured directory owner's SID.
    /// This is not an AccessCheck result or an effective group permission mask.
    pub current_owner_allow_mask: u32,
    /// Applicable direct denies to that same SID; excludes inherit-only ACEs.
    pub current_owner_deny_mask: u32,
    /// All raw denies, including groups and inherit-only bits, for conservative policy.
    pub all_deny_mask: u32,
    pub identity: [u8; 24],
    pub links: u32,
}
/// Explicit local process-crash confirmation, never a directory-fsync receipt.
pub struct ProcessCrashNamespace {
    _private: (),
}
struct DirectoryState {
    path: PathBuf,
    ancestors: Vec<File>,
    identity: [u8; 24],
    sid: Sid,
    security: Mutex<()>,
    files: AtomicUsize,
}
#[derive(Clone)]
pub struct PrivateDirectory(Arc<DirectoryState>);
struct FileSlot(PrivateDirectory);
impl Drop for FileSlot {
    fn drop(&mut self) {
        self.0.0.files.fetch_sub(1, Ordering::AcqRel);
    }
}
pub struct PrivateFile {
    file: File,
    path: PathBuf,
    _parents: Vec<File>,
    slot: FileSlot,
    failed: AtomicBool,
}
pub struct DirectoryEntries {
    inner: fs::ReadDir,
    _slot: FileSlot,
}
impl Iterator for DirectoryEntries {
    type Item = io::Result<OsString>;
    fn next(&mut self) -> Option<Self::Item> {
        self.inner
            .next()
            .map(|entry| entry.map(|entry| entry.file_name()))
    }
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    if path.as_os_str().len() > 4 * 4096 {
        return Err(invalid());
    }
    let mut value: Vec<u16> = path.as_os_str().encode_wide().take(4097).collect();
    if value.len() > 4096 || value.contains(&0) {
        return Err(invalid());
    }
    value.push(0);
    Ok(value)
}
fn syntax(path: &Path) -> io::Result<()> {
    wide(path)?;
    if !path.is_absolute() || path.components().count() > MAX_COMPONENTS {
        return Err(invalid());
    }
    for component in path.components() {
        match component {
            Component::Prefix(prefix)
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) => {}
            Component::RootDir => (),
            Component::Normal(name) => {
                let name = name.to_str().ok_or_else(invalid)?;
                let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
                let port = ["COM", "LPT"].iter().any(|prefix| {
                    stem.strip_prefix(prefix).is_some_and(|tail| {
                        matches!(
                            tail,
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                        )
                    })
                });
                if name.contains([':', '\0'])
                    || name.ends_with(['.', ' '])
                    || matches!(
                        stem.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    || port
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    Ok(())
}
fn facts(file: &File) -> io::Result<([u8; 24], u32)> {
    let mut id = FILE_ID_INFO::default();
    let mut basic = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: exact ABI buffers and live borrowed handles for both queries.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            std::mem::size_of_val(&id) as u32,
        )
    } == 0
        || unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut basic) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if id.FileId.Identifier == [0; 16] || basic.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(invalid());
    }
    let mut bytes = [0; 24];
    bytes[..8].copy_from_slice(&id.VolumeSerialNumber.to_le_bytes());
    bytes[8..].copy_from_slice(&id.FileId.Identifier);
    Ok((bytes, basic.nNumberOfLinks))
}
fn directory_handle(path: &Path) -> io::Result<File> {
    let file = fs::OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if !file.metadata()?.is_dir() {
        return Err(invalid());
    }
    facts(&file)?;
    Ok(file)
}
fn persistent_acl(file: &File) -> io::Result<()> {
    let mut flags = 0;
    // SAFETY: only the initialized flags output is requested from a live handle.
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "private ACL filesystem required",
        ));
    }
    Ok(())
}
fn ancestry(path: &Path) -> io::Result<Vec<File>> {
    syntax(path)?;
    let mut names = PathBuf::new();
    let mut handles = Vec::new();
    for component in path.components() {
        names.push(component.as_os_str());
        if !matches!(component, Component::Prefix(_)) {
            handles.push(directory_handle(&names)?);
        }
    }
    Ok(handles)
}
impl PrivateDirectory {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::finish(path, ancestry(path)?, Sid::current()?)
    }
    pub fn create(path: &Path) -> io::Result<Self> {
        syntax(path)?;
        let mut ancestors = ancestry(path.parent().ok_or_else(invalid)?)?;
        persistent_acl(ancestors.last().ok_or_else(invalid)?)?;
        let sid = Sid::current()?;
        let name = wide(path)?;
        sid.create(|attributes| {
            // SAFETY: name and the protected descriptor live through the call.
            if unsafe { CreateDirectoryW(name.as_ptr(), attributes) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        })?;
        ancestors.push(directory_handle(path)?);
        Self::finish(path, ancestors, sid)
    }
    fn finish(path: &Path, ancestors: Vec<File>, sid: Sid) -> io::Result<Self> {
        let file = ancestors.last().ok_or_else(invalid)?;
        persistent_acl(file)?;
        if sid.access_masks(file)?.foreign_allow & FOREIGN_MODIFY != 0 {
            return Err(invalid());
        }
        let identity = facts(file)?.0;
        let result = Self(Arc::new(DirectoryState {
            path: path.into(),
            ancestors,
            identity,
            sid,
            security: Mutex::new(()),
            files: AtomicUsize::new(0),
        }));
        result.check()?;
        Ok(result)
    }
    fn check(&self) -> io::Result<()> {
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()
    }
    fn check_locked(&self) -> io::Result<()> {
        if facts(self.0.ancestors.last().ok_or_else(invalid)?)?.0 != self.0.identity
            || facts(&directory_handle(&self.0.path)?)?.0 != self.0.identity
        {
            return Err(invalid());
        }
        for ancestor in &self.0.ancestors {
            facts(ancestor)?;
        }
        if self
            .0
            .sid
            .access_masks(self.0.ancestors.last().ok_or_else(invalid)?)?
            .foreign_allow
            & FOREIGN_MODIFY
            != 0
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn path(&self, relative: &Path) -> io::Result<PathBuf> {
        wide(relative)?;
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(invalid());
        }
        let path = self.0.path.join(relative);
        syntax(&path)?;
        Ok(path)
    }
    fn slot(&self) -> io::Result<FileSlot> {
        self.0
            .files
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_OPEN_FILES).then_some(count + 1)
            })
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "private file slots"))?;
        Ok(FileSlot(self.clone()))
    }
    pub fn exists(&self, relative: &Path) -> io::Result<bool> {
        let _slot = self.slot()?;
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        let path = self.path(relative)?;
        let _parents = self.parents(&path)?;
        let exists = match self.named_handle(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        self.check_locked()?;
        Ok(exists)
    }
    pub fn validate_directory(&self, relative: &Path) -> io::Result<()> {
        let _slot = self.slot()?;
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        let path = self.path(relative)?;
        let _parents = self.parents(&path)?;
        let named = self.named_handle(&path)?;
        if !named.metadata()?.is_dir() {
            return Err(invalid());
        }
        self.check_locked()
    }
    pub fn security_facts(&self) -> io::Result<SecurityFacts> {
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        self.facts(self.0.ancestors.last().ok_or_else(invalid)?)
    }
    fn facts(&self, file: &File) -> io::Result<SecurityFacts> {
        let masks = self.0.sid.access_masks(file)?;
        let (identity, links) = facts(file)?;
        if masks.foreign_allow & FOREIGN_MODIFY != 0 {
            return Err(invalid());
        }
        Ok(SecurityFacts {
            foreign_allow_mask: masks.foreign_allow,
            current_owner_allow_mask: masks.owner_allow,
            current_owner_deny_mask: masks.owner_deny,
            all_deny_mask: masks.all_deny,
            identity,
            links,
        })
    }
    pub fn symlink_metadata(&self, relative: &Path) -> io::Result<Metadata> {
        let _slot = self.slot()?;
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        let path = self.path(relative)?;
        let _parents = self.parents(&path)?;
        let metadata = fs::symlink_metadata(path)?;
        self.check_locked()?;
        Ok(metadata)
    }
    pub fn entries(&self) -> io::Result<DirectoryEntries> {
        self.check()?;
        let slot = self.slot()?;
        Ok(DirectoryEntries {
            inner: fs::read_dir(&self.0.path)?,
            _slot: slot,
        })
    }
    fn parents(&self, path: &Path) -> io::Result<Vec<File>> {
        let parent = path.parent().ok_or_else(invalid)?;
        let relative = parent.strip_prefix(&self.0.path).map_err(|_| invalid())?;
        let mut prefix = self.0.path.clone();
        let mut handles = Vec::new();
        for name in relative.components() {
            prefix.push(name);
            let file = directory_handle(&prefix)?;
            self.facts(&file)?;
            handles.push(file);
        }
        Ok(handles)
    }
    pub fn create_directory(&self, relative: &Path) -> io::Result<ProcessCrashNamespace> {
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        let path = self.path(relative)?;
        let _parents = self.parents(&path)?;
        let name = wide(&path)?;
        self.0.sid.create(|attributes| {
            // SAFETY: protected descriptor and UTF16 pathname remain live.
            if unsafe { CreateDirectoryW(name.as_ptr(), attributes) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        })?;
        self.facts(&directory_handle(&path)?)?;
        self.check_locked()?;
        Ok(ProcessCrashNamespace { _private: () })
    }

    fn named_handle(&self, path: &Path) -> io::Result<File> {
        let file = fs::OpenOptions::new()
            .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        self.facts(&file)?;
        Ok(file)
    }
    pub fn confirm_existing(&self, relative: &Path) -> io::Result<ProcessCrashNamespace> {
        let _slot = self.slot()?;
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        let path = self.path(relative)?;
        let _parents = self.parents(&path)?;
        let _named = self.named_handle(&path)?;
        self.check_locked()?;
        Ok(ProcessCrashNamespace { _private: () })
    }
    pub fn remove_file(&self, relative: &Path) -> io::Result<ProcessCrashNamespace> {
        let _slot = self.slot()?;
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        self.check_locked()?;
        let path = self.path(relative)?;
        let _parents = self.parents(&path)?;
        match self.named_handle(&path) {
            Ok(file) => {
                if !file.metadata()?.is_file() {
                    return Err(invalid());
                }
                let deleting = fs::OpenOptions::new()
                    .access_mode(DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(&path)?;
                if facts(&deleting)?.0 != facts(&file)?.0 {
                    return Err(invalid());
                }
                let disposition = FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
                };
                // SAFETY: exact immutable ABI buffer, live DELETE-capable handle.
                if unsafe {
                    SetFileInformationByHandle(
                        deleting.as_raw_handle(),
                        FileDispositionInfoEx,
                        (&raw const disposition).cast(),
                        std::mem::size_of_val(&disposition) as u32,
                    )
                } == 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
            Ok(_) => return Err(invalid()),
        }
        self.check_locked()?;
        Ok(ProcessCrashNamespace { _private: () })
    }
    pub fn hard_link(
        &self,
        source: &PrivateFile,
        target: &Path,
    ) -> io::Result<ProcessCrashNamespace> {
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        if !Arc::ptr_eq(&self.0, &source.slot.0.0) {
            return Err(invalid());
        }
        source.named_locked()?;
        let target = self.path(target)?;
        let _parents = self.parents(&target)?;
        source.file.sync_all()?;
        fs::hard_link(&source.path, &target)?;
        if facts(&self.named_handle(&target)?)?.0 != facts(&source.file)?.0 {
            return Err(invalid());
        }
        self.check_locked()?;
        Ok(ProcessCrashNamespace { _private: () })
    }
    /// Same-parent replacement only. Failure after the file flush keeps the
    /// original material and poisons the supplied handle; never retry as absent.
    pub fn replace(
        &self,
        source: &mut PrivateFile,
        target: &Path,
    ) -> io::Result<ProcessCrashNamespace> {
        let _guard = self.0.security.lock().map_err(|_| invalid())?;
        if !Arc::ptr_eq(&self.0, &source.slot.0.0) {
            return Err(invalid());
        }
        source.named_locked()?;
        let target = self.path(target)?;
        if source.path.parent() != target.parent() {
            return Err(invalid());
        }
        let parents = self.parents(&target)?;
        let previous = match self.named_handle(&target) {
            Ok(file) if file.metadata()?.is_file() => Some(file),
            Ok(_) => return Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        source.file.sync_all()?;
        let expected = self.facts(&source.file)?.identity;
        // Data handles share DELETE but need not request DELETE for ordinary IO.
        // Reopen only this operation's source and bind its complete identity to
        // the existing held capability before using the handle-based rename.
        let rename = fs::OpenOptions::new()
            .access_mode(DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&source.path)?;
        if self.facts(&rename)?.identity != expected {
            return Err(invalid());
        }
        let after = wide(&target)?;
        let mut info = RenameInfo {
            flags: FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS,
            root: ptr::null_mut(),
            name_bytes: u32::try_from((after.len() - 1) * std::mem::size_of::<u16>())
                .map_err(|_| invalid())?,
            name: [0; 4097],
        };
        info.name[..after.len()].copy_from_slice(&after);
        source.failed.store(true, Ordering::Release);
        // Keep NoDELETE leases authoritative even with POSIX replacement:
        // require real DELETE access to the old target while it is still named.
        // Retain both the security-validation and deletion-access handles.
        let _target_delete = if let Some(previous) = &previous {
            let file = fs::OpenOptions::new()
                .access_mode(DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&target)?;
            if self.facts(&file)?.identity != facts(previous)?.0 {
                return Err(invalid());
            }
            Some(file)
        } else {
            None
        };
        // SAFETY: the repr(C) header offsets are checked above; the whole fixed
        // buffer and its exact bounded UTF16 name stay live. The noninheritable
        // DELETE-capable handle names the verified source. POSIX replacement
        // permits the validated old Data handles to stay open; no copy fallback
        // or readonly-attribute override is allowed. This is process-crash
        // namespace publication, not an OS-crash/directory-fsync guarantee.
        if unsafe {
            SetFileInformationByHandle(
                rename.as_raw_handle(),
                FileRenameInfoEx,
                ptr::from_ref(&info).cast(),
                u32::try_from(std::mem::size_of::<RenameInfo>()).map_err(|_| invalid())?,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        source.path = target;
        source._parents = parents;
        if facts(&self.named_handle(&source.path)?)?.0 != expected {
            return Err(invalid());
        }
        source.file.sync_all()?;
        self.check_locked()?;
        source.failed.store(false, Ordering::Release);
        Ok(ProcessCrashNamespace { _private: () })
    }
}

/// A private open operation bound to a verified directory and sharing role.
pub struct OpenOptions {
    read: bool,
    write: bool,
    create: bool,
    create_new: bool,
    truncate: bool,
    directory: PrivateDirectory,
    role: FileRole,
}
impl PrivateDirectory {
    pub fn options(&self, role: FileRole) -> OpenOptions {
        OpenOptions {
            read: false,
            write: false,
            create: false,
            create_new: false,
            truncate: false,
            directory: self.clone(),
            role,
        }
    }
}
impl OpenOptions {
    pub fn read(&mut self, value: bool) -> &mut Self {
        self.read = value;
        self
    }
    pub fn write(&mut self, value: bool) -> &mut Self {
        self.write = value;
        self
    }
    pub fn create(&mut self, value: bool) -> &mut Self {
        self.create = value;
        self
    }
    pub fn create_new(&mut self, value: bool) -> &mut Self {
        self.create_new = value;
        self
    }
    pub fn truncate(&mut self, value: bool) -> &mut Self {
        self.truncate = value;
        self
    }
    pub fn open(&self, path: impl AsRef<Path>) -> io::Result<PrivateFile> {
        let path = path.as_ref();
        let valid_access = self.write || (self.read && !self.create && !self.create_new);
        if self.truncate || !valid_access {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported private open mode",
            ));
        }
        let directory = self.directory.clone();
        let slot = directory.slot()?;
        let relative = if path.is_absolute() {
            path.strip_prefix(&directory.0.path)
                .map_err(|_| invalid())?
        } else {
            path
        };
        let path = directory.path(relative)?;
        let _guard = directory.0.security.lock().map_err(|_| invalid())?;
        directory.check_locked()?;
        let parents = directory.parents(&path)?;
        let name = wide(&path)?;
        let desired = READ_CONTROL
            | FILE_READ_ATTRIBUTES
            | if self.read { GENERIC_READ } else { 0 }
            | if self.write { GENERIC_WRITE } else { 0 };
        let sharing = FILE_SHARE_READ
            | FILE_SHARE_WRITE
            | if self.role == FileRole::Lease {
                0
            } else {
                FILE_SHARE_DELETE
            };
        let disposition = if self.create_new {
            CREATE_NEW
        } else if self.create {
            OPEN_ALWAYS
        } else {
            OPEN_EXISTING
        };
        let file = directory.0.sid.create(|attributes| {
            // SAFETY: all input buffers stay live and the handle is adopted once.
            let handle = unsafe {
                CreateFileW(
                    name.as_ptr(),
                    desired,
                    sharing,
                    attributes,
                    disposition,
                    FILE_FLAG_OPEN_REPARSE_POINT,
                    ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: CreateFileW returned this unique valid owned handle.
            Ok(unsafe { File::from_raw_handle(handle) })
        })?;
        if !file.metadata()?.is_file() || directory.facts(&file)?.links == 0 {
            return Err(invalid());
        }
        let result = PrivateFile {
            file,
            path,
            _parents: parents,
            slot,
            failed: AtomicBool::new(false),
        };
        result.named_locked()?;
        Ok(result)
    }
}

impl std::fmt::Debug for PrivateFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PrivateFile")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}
impl PrivateFile {
    fn usable(&self) -> io::Result<()> {
        if self.failed.load(Ordering::Acquire) {
            Err(invalid())
        } else {
            Ok(())
        }
    }
    fn named(&self) -> io::Result<()> {
        let _guard = self.slot.0.0.security.lock().map_err(|_| invalid())?;
        self.named_locked()
    }
    fn named_locked(&self) -> io::Result<()> {
        self.usable()?;
        self.slot.0.check_locked()?;
        for parent in &self._parents {
            self.slot.0.facts(parent)?;
        }
        let current = fs::OpenOptions::new()
            .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        if facts(&current)?.0 != facts(&self.file)?.0 {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn metadata(&self) -> io::Result<Metadata> {
        self.usable()?;
        self.file.metadata()
    }
    pub fn security_facts(&self) -> io::Result<SecurityFacts> {
        let _guard = self.slot.0.0.security.lock().map_err(|_| invalid())?;
        self.named_locked()?;
        self.slot.0.facts(&self.file)
    }
    pub fn sync_all(&self) -> io::Result<()> {
        let result = self
            .named()
            .and_then(|()| self.file.sync_all())
            .and_then(|()| self.named());
        if result.is_err() {
            self.failed.store(true, Ordering::Release);
        }
        result
    }
    pub fn set_len(&self, size: u64) -> io::Result<()> {
        self.named()?;
        self.file.set_len(size)
    }
    /// Acquire the actual file lock while retaining its directory capability.
    pub fn lock(&self) -> io::Result<()> {
        self.usable()?;
        self.file.lock()
    }
    pub fn try_lock(&self) -> Result<(), fs::TryLockError> {
        self.usable().map_err(fs::TryLockError::Error)?;
        self.file.try_lock()
    }
    pub fn try_lock_shared(&self) -> Result<(), fs::TryLockError> {
        self.usable().map_err(fs::TryLockError::Error)?;
        self.file.try_lock_shared()
    }
    pub fn unlock(&self) -> io::Result<()> {
        self.file.unlock()
    }
}
impl Read for PrivateFile {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.usable()?;
        self.file.read(bytes)
    }
}
impl Write for PrivateFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.usable()?;
        self.file.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.usable()?;
        self.file.flush()
    }
}
impl Seek for PrivateFile {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.usable()?;
        self.file.seek(position)
    }
}

#[cfg(test)]
pub(super) fn inheritance_flags(
    directory: &PrivateDirectory,
    file: &PrivateFile,
) -> io::Result<Vec<u32>> {
    directory
        .0
        .ancestors
        .iter()
        .chain(file._parents.iter())
        .chain(std::iter::once(&file.file))
        .map(|file| {
            let mut flags = 0;
            // SAFETY: querying a borrowed live handle; no handle escapes this test helper.
            if unsafe {
                windows_sys::Win32::Foundation::GetHandleInformation(
                    file.as_raw_handle(),
                    &mut flags,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(flags)
        })
        .collect()
}
