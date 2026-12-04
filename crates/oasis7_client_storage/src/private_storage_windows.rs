//! Client-secret policy over held Windows capabilities. Namespace completion is
//! process-crash confirmation, never a directory-fsync or power-loss receipt.
use super::{
    Directory, RecordLock, encode_record, io_error, random, validate_record_name, verify_key,
};
use oasis7_private_fs::windows::{FileRole, PrivateFile, SecurityFacts};
use std::{
    io::{Read, Write},
    path::Path,
};
use windows_sys::Win32::{
    Security::{GENERIC_MAPPING, MapGenericMask},
    Storage::FileSystem::{
        FILE_ALL_ACCESS, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE,
    },
};

fn operation_error(stage: &'static str, error: std::io::Error) -> String {
    format!(
        "private client {stage} failed: {:?} (os={:?})",
        error.kind(),
        error.raw_os_error()
    )
}
fn secret(facts: SecurityFacts, directory: bool) -> Result<(), String> {
    let mut rights = facts.current_owner_allow_mask;
    let mapping = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    };
    // SAFETY: both pointers refer to live, initialized stack values.
    unsafe { MapGenericMask(&mut rights, &mapping) };
    let required = FILE_GENERIC_READ
        | FILE_GENERIC_WRITE
        | if directory {
            FILE_GENERIC_EXECUTE | FILE_DELETE_CHILD
        } else {
            0
        };
    if facts.foreign_allow_mask != 0
        || facts.all_deny_mask != 0
        || facts.links != 1
        || rights & required != required
    {
        return Err("private client SID/DACL or file identity invalid".into());
    }
    Ok(())
}
fn private_file(file: &PrivateFile) -> Result<(), String> {
    if !file
        .metadata()
        .map_err(|e| operation_error("file metadata", e))?
        .is_file()
    {
        return Err("private goal file permissions or type invalid".into());
    }
    secret(
        file.security_facts()
            .map_err(|e| operation_error("file security facts", e))?,
        false,
    )
}
pub fn private_directory(dir: &Directory) -> Result<(), String> {
    secret(
        dir.security_facts()
            .map_err(|e| operation_error("directory security facts", e))?,
        true,
    )
}
pub(super) fn finish_publication(dir: &Directory) -> Result<(), String> {
    // Every Windows publisher flushes the file before a confirmed namespace
    // operation. A reader completes the process-crash profile by revalidating
    // its retained namespace; there is deliberately no fake directory fsync.
    private_directory(dir)
}
pub fn open_root(root: &Path) -> Result<Directory, String> {
    let directory = match Directory::open(root) {
        Ok(directory) => directory,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match Directory::create(root)
        {
            Ok(directory) => directory,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Directory::open(root).map_err(io_error)?
            }
            Err(error) => return Err(io_error(error)),
        },
        Err(error) => return Err(io_error(error)),
    };
    private_directory(&directory)?;
    Ok(directory)
}
pub fn read_private(dir: &Directory, name: &str, limit: usize) -> Result<Vec<u8>, String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    let mut file = dir
        .options(FileRole::Data)
        .read(true)
        .open(name)
        .map_err(|e| operation_error("record read", e))?;
    private_file(&file)?;
    if file
        .metadata()
        .map_err(|e| operation_error("read metadata", e))?
        .len()
        > limit as u64
    {
        return Err("private goal file exceeds byte limit".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| operation_error("record read", e))?;
    if bytes.len() > limit {
        return Err("private goal file exceeds byte limit".into());
    }
    private_file(&file)?;
    Ok(bytes)
}
/// Read an existing operator key without creating a namespace or leaving a
/// plaintext allocation behind on length, IO, or post-read identity errors.
pub(crate) fn read_private_key(path: &Path) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    let parent = path.parent().ok_or("invalid private key path")?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid private key path")?;
    if !path.is_absolute() {
        return Err("invalid private key path".into());
    }
    validate_record_name(name)?;
    let directory = Directory::open(parent).map_err(io_error)?;
    private_directory(&directory)?;
    let mut file = directory
        .options(FileRole::Data)
        .read(true)
        .open(name)
        .map_err(io_error)?;
    private_file(&file)?;
    let exact_length = |file: &PrivateFile| {
        if file.metadata().map_err(io_error)?.len() != 32 {
            return Err("private key requires exact 32 bytes".to_string());
        }
        Ok(())
    };
    exact_length(&file)?;
    let mut key = zeroize::Zeroizing::new([0; 32]);
    file.read_exact(&mut *key).map_err(io_error)?;
    let mut extra = zeroize::Zeroizing::new([0; 1]);
    if file.read(&mut *extra).map_err(io_error)? != 0 {
        return Err("private key size changed".into());
    }
    private_file(&file)?;
    exact_length(&file)?;
    private_directory(&directory)?;
    Ok(key)
}
pub fn publish_immutable(dir: &Directory, name: &str, bytes: &[u8]) -> Result<bool, String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    for _ in 0..8 {
        let temp = format!(".{}.tmp", hex::encode(random::<32>()?));
        let mut file = match dir
            .options(FileRole::Data)
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error)),
        };
        if let Err(error) = private_file(&file) {
            let _ = dir.remove_file(Path::new(&temp));
            return Err(error);
        }
        let publication = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| dir.hard_link(&file, Path::new(name)));
        let published = match publication {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(error) => {
                let _ = dir.remove_file(Path::new(&temp));
                return Err(io_error(error));
            }
        };
        dir.remove_file(Path::new(&temp)).map_err(io_error)?;
        finish_publication(dir)?;
        return Ok(published);
    }
    Err("private goal temporary collision retry budget exhausted".into())
}
pub fn lock_record(
    dir: &Directory,
    key: &[u8; 32],
    name: &str,
) -> Result<(RecordLock, bool), String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    verify_key(dir, key)?;
    let (file, created) = match dir
        .options(FileRole::Lease)
        .read(true)
        .write(true)
        .create_new(true)
        .open(name)
    {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (
            dir.options(FileRole::Lease)
                .read(true)
                .write(true)
                .open(name)
                .map_err(|e| operation_error("lock reopen", e))?,
            false,
        ),
        Err(error) => return Err(operation_error("lock create", error)),
    };
    private_file(&file)?;
    file.lock()
        .map_err(|e| operation_error("lock acquire", e))?;
    finish_publication(dir)?;
    Ok((file, created))
}
pub fn replace_bounded_record(
    dir: &Directory,
    key: &[u8; 32],
    name: &str,
    magic: &[u8; 8],
    aad: &[u8],
    plaintext: &[u8],
    maximum: usize,
) -> Result<(), String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    verify_key(dir, key)?;
    let _previous = match dir.options(FileRole::Data).read(true).open(name) {
        Ok(file) => {
            private_file(&file)?;
            Some(file)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(operation_error("record prior open", error)),
    };
    let bytes = encode_record(key, magic, aad, plaintext, maximum)?;
    let temp = format!(".{}.tmp", hex::encode(random::<32>()?));
    let mut file = dir
        .options(FileRole::Data)
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| operation_error("record temporary create", e))?;
    let result = (|| {
        private_file(&file)?;
        file.write_all(&bytes)
            .map_err(|e| operation_error("record write", e))?;
        file.sync_all()
            .map_err(|e| operation_error("record flush", e))?;
        let _completed = dir
            .replace(&mut file, Path::new(name))
            .map_err(|e| operation_error("record namespace replace", e))?;
        private_file(&file)?;
        finish_publication(dir)
    })();
    if result.is_err() {
        let _ = dir.remove_file(Path::new(&temp));
    }
    result
}

#[path = "private_storage_windows_tests.rs"]
pub(crate) mod tests;
