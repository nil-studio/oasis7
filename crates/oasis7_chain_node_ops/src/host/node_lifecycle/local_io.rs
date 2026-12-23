use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

const MAX_JSON: u64 = 4 * 1024 * 1024;

pub struct WriterLock(File);
impl WriterLock {
    pub fn try_lock(file: File) -> Result<Self, std::fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
}
impl Drop for WriterLock {
    fn drop(&mut self) {
        // A forked child can retain the description before exec. End this
        // writer's critical section explicitly; process lifetime locks differ.
        let _ = self.0.unlock();
    }
}

pub fn reject_symlinks(path: &Path) -> Result<(), String> {
    let mut current = PathBuf::new();
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err("parent-directory path components are unsupported".into());
        }
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(format!("symlink refused: {}", current.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}
pub fn regular(path: &Path) -> Result<PathBuf, String> {
    reject_symlinks(path)?;
    if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    fs::canonicalize(path).map_err(|e| e.to_string())
}
pub fn private_dir(path: &Path) -> Result<(), String> {
    reject_symlinks(path)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    match builder.create(path) {
        Ok(()) => {
            sync_dir(path)?;
            sync_dir(path.parent().ok_or("directory parent missing")?)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.to_string()),
    }
    super::super::controlled_live_config::require_private_owned(path, true)
}
pub fn private_file(path: &Path) -> Result<File, String> {
    private_file_with(path, || {})
}

// The operation-ledger and owner lock must protect the inode at the requested
// path, not a substituted symlink/FIFO or a different regular file.
fn private_file_with(path: &Path, after_preflight: impl FnOnce()) -> Result<File, String> {
    reject_symlinks(path)?;
    #[cfg(unix)]
    let before = match fs::symlink_metadata(path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    after_preflight();
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        options.mode(0o600);
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() {
        return Err("node private lock is not a regular file".into());
    }
    super::super::controlled_live_config::require_private_owned(path, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let current = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if before
            .as_ref()
            .is_some_and(|old| old.dev() != opened.dev() || old.ino() != opened.ino())
            || current.dev() != opened.dev()
            || current.ino() != opened.ino()
        {
            return Err("node private lock changed during open".into());
        }
    }
    Ok(file)
}
// The path preflight is not atomic with open. Recheck the opened descriptor
// after refusing replacement leaf symlinks and nonregular files.
fn open_checked_regular(path: &Path) -> Result<File, String> {
    open_checked_regular_with(path, || {})
}

fn open_checked_regular_with(path: &Path, after_preflight: impl FnOnce()) -> Result<File, String> {
    let path = regular(path)?;
    // An attacker can replace a checked regular file with another regular
    // file as well as with a symlink/FIFO. Bind the open handle to the file
    // identity checked just before opening, without trusting the pathname.
    #[cfg(unix)]
    let before = fs::metadata(&path).map_err(|e| e.to_string())?;
    after_preflight();
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = options.open(&path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != opened.dev() || before.ino() != opened.ino() {
            return Err(format!(
                "node metadata changed during open: {}",
                path.display()
            ));
        }
    }
    Ok(file)
}

const MAX_ATOMIC_READ_ATTEMPTS: usize = 4;

pub fn read<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    read_bounded_json(path, MAX_JSON)
}
/// Read a JSON file that a concurrent writer may replace via atomic rename.
/// Each retry re-runs the full symlink, regular-file, and inode preflight from
/// scratch; symlink/FIFO/permission failures fail closed immediately without
/// retrying, and sustained replacement fails closed after the attempt bound.
pub fn read_atomic<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    read_atomic_bounded_json_with(path, MAX_JSON, |_| {})
}
fn read_atomic_bounded_json_with<T: DeserializeOwned>(
    path: &Path,
    limit: u64,
    mut after_preflight: impl FnMut(usize),
) -> Result<T, String> {
    let mut attempt = 0;
    loop {
        match open_checked_regular_with(path, || after_preflight(attempt)) {
            Ok(file) => return read_bounded_json_from_file(file, limit),
            Err(error)
                if attempt + 1 < MAX_ATOMIC_READ_ATTEMPTS
                    && error.starts_with("node metadata changed during open:") =>
            {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}
pub fn read_bounded_json<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<T, String> {
    let file = open_checked_regular(path)?;
    read_bounded_json_from_file(file, limit)
}
fn read_bounded_json_from_file<T: DeserializeOwned>(file: File, limit: u64) -> Result<T, String> {
    let limit_plus_probe = limit
        .checked_add(1)
        .ok_or("invalid node metadata size limit")?;
    if file.metadata().map_err(|e| e.to_string())?.len() > limit {
        return Err("node metadata size limit".into());
    }
    let mut bytes = Vec::new();
    file.take(limit_plus_probe)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("node metadata size limit".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
pub fn write<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    write_bounded_json(path, value, MAX_JSON)
}
pub fn write_bounded_json<T: Serialize>(path: &Path, value: &T, limit: u64) -> Result<(), String> {
    reject_symlinks(path)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("node metadata size limit".into());
    }
    let parent = path.parent().ok_or("node metadata parent missing")?;
    let temporary = parent.join(format!(".node-write-{}", random_id()?));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temporary).map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&temporary, path).map_err(|e| e.to_string())?;
        sync_dir(parent)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}
// Only the isolated rollback manager sets this clock. Its stderr is captured
// by the parent even when the watchdog kills the manager mid-operation.
#[cfg(unix)]
#[doc(hidden)]
pub static PACKAGE_TEST_CLOCK: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

#[cfg(unix)]
#[doc(hidden)]
pub fn package_test_event(event: &'static str) {
    if let Some(start) = PACKAGE_TEST_CLOCK.get() {
        let _ = writeln!(
            std::io::stderr().lock(),
            "package_test {event} elapsed_us={}",
            start.elapsed().as_micros()
        );
    }
}

#[cfg(unix)]
fn package_hash_observation(
    writer: &mut impl Write,
    event: &str,
    caller: &'static std::panic::Location<'static>,
    elapsed_us: u128,
    held_len: Option<u64>,
    read_position: Option<u64>,
    hash_us: Option<u128>,
) -> std::io::Result<()> {
    // Source filename only: never log a runtime/artifact path, bytes or digest.
    let source = caller
        .file()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("unknown");
    writeln!(
        writer,
        "package_test {event} elapsed_us={elapsed_us} source={source}:{} held_len={held_len:?} read_position={read_position:?} hash_us={hash_us:?}",
        caller.line()
    )
}

#[track_caller]
pub fn sha256(path: &Path) -> Result<String, String> {
    let mut file = open_checked_regular(path)?;
    #[cfg(unix)]
    let caller = std::panic::Location::caller();
    #[cfg(unix)]
    let trace = PACKAGE_TEST_CLOCK.get().map(|clock| {
        let held_len = file.metadata().ok().map(|metadata| metadata.len());
        let _ = package_hash_observation(
            &mut std::io::stderr().lock(),
            "sha256_begin",
            caller,
            clock.elapsed().as_micros(),
            held_len,
            None,
            None,
        );
        (clock, caller, held_len, std::time::Instant::now())
    });
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let digest = hex::encode(hash.finalize());
    #[cfg(unix)]
    if let Some((clock, caller, held_len, started)) = trace {
        use std::io::Seek;
        let hash_us = started.elapsed().as_micros();
        let read_position = file.stream_position().ok();
        let _ = package_hash_observation(
            &mut std::io::stderr().lock(),
            "sha256_end",
            caller,
            clock.elapsed().as_micros(),
            held_len,
            read_position,
            Some(hash_us),
        );
    }
    Ok(digest)
}
pub fn digest<T: Serialize>(value: &T) -> Result<String, String> {
    Ok(hex::encode(Sha256::digest(
        serde_json::to_vec(value).map_err(|e| e.to_string())?,
    )))
}
pub fn random_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(hex::encode(bytes))
}
pub fn sync_dir(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| e.to_string())
}

#[cfg(all(test, unix))]
mod regular_open_tests {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::{ffi::OsStrExt, fs::symlink};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn package_hash_observation_distinguishes_pending_and_completed_reads() {
        let caller = std::panic::Location::caller();
        let mut output = Vec::new();
        package_hash_observation(
            &mut output,
            "sha256_begin",
            caller,
            10,
            Some(100_000),
            None,
            None,
        )
        .unwrap();
        package_hash_observation(
            &mut output,
            "sha256_end",
            caller,
            30,
            Some(100_000),
            Some(100_000),
            Some(20),
        )
        .unwrap();
        let output = String::from_utf8(output).unwrap();
        let mut lines = output.lines();
        let begin = lines.next().unwrap();
        assert!(begin.starts_with("package_test sha256_begin elapsed_us=10 source=local_io.rs:"));
        assert!(begin.ends_with("held_len=Some(100000) read_position=None hash_us=None"));
        let end = lines.next().unwrap();
        assert!(end.starts_with("package_test sha256_end elapsed_us=30 source=local_io.rs:"));
        assert!(end.ends_with("held_len=Some(100000) read_position=Some(100000) hash_us=Some(20)"));
        assert!(lines.next().is_none());
        assert!(!output.contains('/'));
    }

    #[test]
    fn rejects_symlink_and_fifo_swaps_after_path_preflight() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "oasis7-node-read-open-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let original = root.join("operation.json");
        let replacement = root.join("replacement.json");
        fs::write(&original, b"{}").unwrap();
        fs::write(&replacement, b"{\"untrusted\":true}").unwrap();

        let err = open_checked_regular_with(&original, || {
            fs::remove_file(&original).unwrap();
            symlink(&replacement, &original).unwrap();
        })
        .expect_err("a symlink replacement after preflight must be rejected");
        assert!(
            err.contains("symbolic") || err.contains("symlink") || err.contains("Too many levels"),
            "unexpected error: {err}"
        );

        fs::remove_file(&original).unwrap();
        fs::write(&original, b"{}").unwrap();
        let err = open_checked_regular_with(&original, || {
            fs::remove_file(&original).unwrap();
            let path = CString::new(original.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        })
        .expect_err("a FIFO substituted without a writer must not block");
        assert!(
            err.contains("not a regular file"),
            "unexpected error: {err}"
        );

        // A different regular inode is also forbidden after preflight.
        fs::remove_file(&original).unwrap();
        fs::write(&original, b"{}").unwrap();
        let err = open_checked_regular_with(&original, || {
            fs::rename(&replacement, &original).unwrap();
        })
        .expect_err("regular-file replacement must not pass preflight");
        assert!(
            err.contains("node metadata changed during open"),
            "unexpected error: {err}"
        );

        fs::write(&original, b"{}").unwrap();
        let mut file = open_checked_regular(&original).unwrap();
        let mut contents = String::new();
        file.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "{}");
    }
    #[test]
    fn private_lock_open_rejects_leaf_swaps_before_taking_a_writer_lock() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "oasis7-private-lock-open-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let original = root.join("owner.lock");
        let replacement = root.join("replacement.lock");
        private_file(&original).unwrap();
        private_file(&replacement).unwrap();

        let error = private_file_with(&original, || {
            fs::remove_file(&original).unwrap();
            symlink(&replacement, &original).unwrap();
        })
        .expect_err("lock opening must refuse a substituted symlink");
        assert!(
            error.contains("symbolic")
                || error.contains("symlink")
                || error.contains("Too many levels"),
            "unexpected error: {error}"
        );

        fs::remove_file(&original).unwrap();
        private_file(&original).unwrap();
        let error = private_file_with(&original, || {
            fs::remove_file(&original).unwrap();
            let fifo = CString::new(original.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        })
        .expect_err("a substituted FIFO must never be used as a lock");
        assert!(
            error.contains("not a regular file"),
            "unexpected error: {error}"
        );

        fs::remove_file(&original).unwrap();
        private_file(&original).unwrap();
        let error = private_file_with(&original, || {
            fs::rename(&replacement, &original).unwrap();
        })
        .expect_err("a different regular inode must not pass the lock preflight");
        assert!(
            error.contains("node private lock changed during open"),
            "unexpected error: {error}"
        );

        // A valid private regular file remains usable as the original lock.
        private_file(&original).unwrap();
    }

    #[test]
    fn atomic_read_retries_benign_regular_rename_and_rejects_sustained_or_unsafe_swaps() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("oasis7-atomic-read-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let target = root.join("instance.json");
        let replacement = root.join("replacement.json");
        fs::write(&target, b"{\"state\":\"running\"}").unwrap();
        fs::write(&replacement, b"{\"state\":\"stopped\"}").unwrap();

        let mut attempts = 0;
        let value: serde_json::Value =
            read_atomic_bounded_json_with(&target, MAX_JSON, |attempt| {
                attempts += 1;
                if attempt == 0 {
                    fs::rename(&replacement, &target).unwrap();
                }
            })
            .expect("a single legitimate atomic rename should succeed on full-preflight retry");
        assert_eq!(attempts, 2);
        assert_eq!(value["state"], "stopped");

        // A symlink substitution fails closed immediately without retrying.
        let mut symlink_attempts = 0;
        fs::write(&replacement, b"{\"state\":\"untrusted\"}").unwrap();
        let err = read_atomic_bounded_json_with::<serde_json::Value>(&target, MAX_JSON, |_| {
            symlink_attempts += 1;
            fs::remove_file(&target).unwrap();
            symlink(&replacement, &target).unwrap();
        })
        .expect_err("a substituted symlink must fail closed immediately");
        assert_eq!(symlink_attempts, 1);
        assert!(
            err.contains("symbolic") || err.contains("symlink") || err.contains("Too many levels"),
            "unexpected error: {err}"
        );

        // Sustained replacement across every attempt still fails closed.
        fs::remove_file(&target).unwrap();
        fs::write(&target, b"{\"state\":\"v0\"}").unwrap();
        let mut sustained_attempts = 0;
        let err = read_atomic_bounded_json_with::<serde_json::Value>(&target, MAX_JSON, |i| {
            sustained_attempts += 1;
            let next = root.join(format!("next-{i}.json"));
            fs::write(&next, b"{\"state\":\"churn\"}").unwrap();
            fs::rename(&next, &target).unwrap();
        })
        .expect_err("sustained inode churn must fail closed after attempt bound");
        assert_eq!(sustained_attempts, MAX_ATOMIC_READ_ATTEMPTS);
        assert!(
            err.contains("node metadata changed during open"),
            "unexpected error: {err}"
        );
    }
}
