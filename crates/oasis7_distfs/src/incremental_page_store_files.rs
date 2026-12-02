use super::*;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    fs::OpenOptions,
    io::{Read, Seek, SeekFrom, Write},
    sync::atomic::AtomicU64,
};
static STAGE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn metadata(metadata: &fs::Metadata, directory: bool) -> Result<()> {
    if if directory {
        !metadata.is_dir()
    } else {
        !metadata.is_file()
    } {
        return Err(PageStoreError::Corrupt("physical path type"));
    }
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no caller preconditions.
        if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
            return Err(PageStoreError::Corrupt("physical path owner/write mode"));
        }
    }
    Ok(())
}
pub(super) fn directory(path: &Path) -> Result<()> {
    metadata(&fs::symlink_metadata(path)?, true)
}
pub(super) fn create_directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)?;
    sync(path)?;
    if let Some(parent) = path.parent() {
        sync(parent)?;
    }
    Ok(())
}
fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    options
}
pub(super) fn open_regular(path: &Path) -> Result<File> {
    let before = fs::symlink_metadata(path)?;
    metadata(&before, false)?;
    let file = options().read(true).open(path)?;
    let after = file.metadata()?;
    metadata(&after, false)?;
    #[cfg(unix)]
    if before.dev() != after.dev() || before.ino() != after.ino() {
        return Err(PageStoreError::Corrupt("physical path changed"));
    }
    Ok(file)
}
pub(super) fn sync_metered(
    path: &Path,
    io: &mut PageIoBudget,
    cancelled: &AtomicBool,
) -> Result<()> {
    check_cancelled(cancelled)?;
    io.write(0)?;
    sync(path)
}
pub(super) fn sync(path: &Path) -> Result<()> {
    let before = fs::symlink_metadata(path)?;
    // System ancestors need not be owned by the store. Their directory fsync
    // is still required when creating a fresh child, with O_NOFOLLOW.
    let file = options().read(true).open(path)?;
    let after = file.metadata()?;
    if before.is_dir() != after.is_dir() || before.file_type().is_symlink() {
        return Err(PageStoreError::Corrupt("physical sync path"));
    }
    #[cfg(unix)]
    if before.dev() != after.dev() || before.ino() != after.ino() {
        return Err(PageStoreError::Corrupt("physical sync identity"));
    }
    file.sync_all()?;
    #[cfg(test)]
    FAIL_AFTER_SYNC.with(|slot| -> Result<()> {
        let mut slot = slot.borrow_mut();
        if let Some((target, remaining)) = slot.as_mut()
            && target == path
        {
            *remaining -= 1;
            if *remaining == 0 {
                *slot = None;
                return Err(io::Error::other("injected final directory sync failure").into());
            }
        }
        Ok(())
    })?;
    #[cfg(test)]
    CANCEL_AFTER_SYNC.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some((target, flag, remaining)) = slot.as_mut()
            && target == path
        {
            *remaining -= 1;
            if *remaining == 0 {
                flag.store(true, Ordering::Release);
                *slot = None;
            }
        }
    });
    #[cfg(test)]
    SYNC_COUNTS.with(|counts| {
        let mut next = counts.get();
        match path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
        {
            Some("frames") => next.0 += 1,
            Some("recipes") => next.1 += 1,
            _ => {}
        }
        counts.set(next);
    });
    Ok(())
}

#[cfg(test)]
thread_local! { static SYNC_COUNTS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0,0)) }; }
#[cfg(test)]
pub(super) fn take_sync_counts() -> (usize, usize) {
    SYNC_COUNTS.with(|counts| counts.replace((0, 0)))
}
pub(super) fn create_store(root: &Path) -> Result<()> {
    create_directory(root)?;
    for name in ["frames", "recipes", "staging"] {
        create_directory(&root.join(name))?;
    }
    for (name, bytes) in [("lease", &b""[..]), ("format", FORMAT)] {
        let mut file = options()
            .write(true)
            .create_new(true)
            .open(root.join(name))?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    sync(root)
}
pub(super) fn validate_store(root: &Path) -> Result<()> {
    directory(root)?;
    for name in ["frames", "recipes", "staging"] {
        directory(&root.join(name))?;
    }
    let mut file = open_regular(&root.join("format"))?;
    let mut buffer = [0u8; 64];
    if file.metadata()?.len() != FORMAT.len() as u64 {
        return Err(PageStoreError::Corrupt("physical format capability"));
    }
    file.read_exact(&mut buffer[..FORMAT.len()])?;
    if &buffer[..FORMAT.len()] != FORMAT {
        return Err(PageStoreError::Corrupt("physical format capability"));
    }
    Ok(())
}
pub(super) fn validate_store_io(
    root: &Path,
    io: &mut PageIoBudget,
    cancelled: &AtomicBool,
) -> Result<()> {
    check_cancelled(cancelled)?;
    io.read(FORMAT.len())?;
    validate_store(root)
}
pub(super) fn open_store(root: &Path) -> Result<File> {
    validate_store(root)?;
    let file = open_regular(&root.join("lease"))?;
    if file.metadata()?.len() != 0 {
        return Err(PageStoreError::Corrupt("physical fixed lease"));
    }
    file.try_lock_shared().map_err(|error| match error {
        fs::TryLockError::WouldBlock => {
            PageStoreError::ResourceLimited("physical retirement lease busy")
        }
        fs::TryLockError::Error(error) => PageStoreError::Io(error),
    })?;
    validate_lease(root, &file)?;
    // A readable format/lease pair may come from a creator interrupted before
    // its final directory sync. Establish the control files and their names
    // durably before this handle can acknowledge page publication.
    sync(&root.join("format"))?;
    sync(&root.join("lease"))?;
    sync(root)?;
    Ok(file)
}
pub(super) fn validate_lease(root: &Path, file: &File) -> Result<()> {
    let current = fs::symlink_metadata(root.join("lease"))?;
    metadata(&current, false)?;
    if current.len() != 0 {
        return Err(PageStoreError::Corrupt("physical lease payload"));
    }
    #[cfg(unix)]
    {
        let opened = file.metadata()?;
        if current.dev() != opened.dev() || current.ino() != opened.ino() || current.nlink() != 1 {
            return Err(PageStoreError::Corrupt("physical lease identity"));
        }
    }
    Ok(())
}
pub(super) fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(value) => {
            metadata(&value, false)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn read(
    path: &Path,
    bound: usize,
    io: &mut PageIoBudget,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>> {
    check_cancelled(cancelled)?;
    let mut file = open_regular(path)?;
    let length = file.metadata()?.len();
    if length > std::cmp::max(bound, pack::MAX_PACK_BYTES) as u64 {
        return Err(PageStoreError::Corrupt("physical file bound"));
    }
    let prefix_len = std::cmp::min(length as usize, pack::MAGIC.len());
    let mut prefix = [0; pack::MAGIC.len()];
    io.read(prefix_len)?;
    file.read_exact(&mut prefix[..prefix_len])?;
    if &prefix[..prefix_len] == pack::MAGIC {
        let result = pack::read_member(&mut file, path, length, bound, io, cancelled);
        // Raw frames may begin with the marker. Only a complete bounded
        // original digest can disambiguate this error path; never guess raw.
        if matches!(result, Err(PageStoreError::Corrupt(_)))
            && length <= bound as u64
            && path
                .parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                == Some("frames")
        {
            check_cancelled(cancelled)?;
            io.read(length as usize + 1)?;
            file.seek(SeekFrom::Start(0))?;
            let mut bytes = vec![0; length as usize];
            file.read_exact(&mut bytes)?;
            let mut extra = [0];
            if file.read(&mut extra)? == 0
                && path.file_name().and_then(|s| s.to_str())
                    == Some(blake3::hash(&bytes).to_hex().as_str())
            {
                check_cancelled(cancelled)?;
                return Ok(bytes);
            }
        }
        return result;
    }
    if length > bound as u64 {
        return Err(PageStoreError::Corrupt("physical file bound"));
    }
    // Admit the final overrun probe too; a concurrently growing file cannot
    // force even one unadmitted byte of input.
    io.read_part(length as usize - prefix_len + 1)?;
    let mut bytes = vec![0; length as usize];
    bytes[..prefix_len].copy_from_slice(&prefix[..prefix_len]);
    file.read_exact(&mut bytes[prefix_len..])?;
    let mut extra = [0u8; 1];
    if file.read(&mut extra)? != 0 {
        return Err(PageStoreError::Corrupt("physical file grew"));
    }
    check_cancelled(cancelled)?;
    Ok(bytes)
}
/// Immutable link publication. No rename ever overwrites a selected member.
/// Crashed private files remain unreferenced; Open does not guess their fate.
pub(super) fn publish(
    root: &Path,
    directory: &str,
    name: &str,
    bytes: &[u8],
    io: &mut PageIoBudget,
    cancelled: &AtomicBool,
    exact_existing: bool,
) -> Result<()> {
    check_cancelled(cancelled)?;
    let target = root.join(directory).join(name);
    if exists(&target)? {
        if exact_existing && read(&target, frame_codec::FRAME_BYTES, io, cancelled)? != bytes {
            return Err(PageStoreError::Corrupt("immutable physical frame differs"));
        }
        sync(&target)?;
        sync(&root.join(directory))?;
        return Ok(());
    }
    io.write(bytes.len())?;
    let (stage, mut file) = new_stage(root)?;
    // Cleanup only our exact private pathname. On any ambiguous failure retain
    // source material for the future bounded maintenance/recovery procedure.
    file.write_all(bytes)?;
    file.sync_all()?;
    publication_point(root, directory, 1);
    check_cancelled(cancelled)?;
    match fs::hard_link(&stage, &target) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if exact_existing && read(&target, frame_codec::FRAME_BYTES, io, cancelled)? != bytes {
                return Err(PageStoreError::Corrupt("concurrent physical frame differs"));
            }
        }
        Err(e) => return Err(e.into()),
    }
    publication_point(root, directory, 2);
    sync(&target)?;
    sync(&root.join(directory))?;
    publication_point(root, directory, 3);
    fs::remove_file(&stage)?;
    sync(&root.join("staging"))?;
    Ok(())
}

pub(super) fn new_stage(root: &Path) -> Result<(PathBuf, File)> {
    let mut attempts = 0;
    loop {
        if attempts == 64 {
            return Err(PageStoreError::ResourceLimited(
                "private staging name collisions",
            ));
        }
        attempts += 1;
        let sequence = STAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = root
            .join("staging")
            .join(format!("{}-{sequence}", std::process::id()));
        match options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

pub(super) fn publication_point(_root: &Path, _directory: &str, _point: u8) {
    #[cfg(test)]
    if std::env::var("OASIS7_IWS_PAGE_CRASH_POINT").as_deref()
        == Ok(format!("{_directory}-{_point}").as_str())
    {
        // Only the exact child test sets this variable. The parent kills and
        // reaps it at a named real filesystem boundary, without Drop cleanup.
        fs::write(_root.parent().unwrap().join("paused"), b"paused").unwrap();
        loop {
            std::thread::park_timeout(std::time::Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_AFTER_SYNC: std::cell::RefCell<Option<(PathBuf, usize)>> = const { std::cell::RefCell::new(None) };
    static CANCEL_AFTER_SYNC: std::cell::RefCell<Option<(PathBuf, Arc<AtomicBool>, usize)>> = const { std::cell::RefCell::new(None) };
}
#[cfg(all(test, unix))]
pub(super) fn fail_after_sync(path: PathBuf, occurrence: usize) {
    assert!(occurrence > 0);
    FAIL_AFTER_SYNC.with(|slot| *slot.borrow_mut() = Some((path, occurrence)));
}
#[cfg(all(test, unix))]
pub(super) fn cancel_after_sync(path: PathBuf, flag: Arc<AtomicBool>, occurrence: usize) {
    assert!(occurrence > 0);
    CANCEL_AFTER_SYNC.with(|slot| *slot.borrow_mut() = Some((path, flag, occurrence)));
}
