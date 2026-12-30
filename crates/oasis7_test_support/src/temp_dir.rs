use std::env;
use std::fs;
use std::io::{self, ErrorKind};
use std::mem;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

const MAX_PREFIX_CHARS: usize = 48;
const MAX_CREATE_RETRIES: usize = 64;
const KEEP_TEMP_ENV: &str = "OASIS7_KEEP_TEST_TEMP";

/// Exclusive RAII temporary directory guaranteed not to collide across concurrent threads
/// or parallel test processes, cleaned up idempotently on [`Drop`] (including panic unwinds
/// and read-only nested test fixtures).
///
/// Set `OASIS7_KEEP_TEST_TEMP=1` (or call [`TestTempDir::with_keep_on_drop`]) to retain the
/// directory on disk for post-failure inspection.
#[derive(Debug)]
pub struct TestTempDir {
    path: PathBuf,
    keep_on_drop: bool,
}

impl TestTempDir {
    /// Creates a new exclusive temporary directory under [`std::env::temp_dir()`], panicking
    /// with context if creation fails.
    #[must_use]
    pub fn new(prefix: &str) -> Self {
        Self::try_new(prefix).unwrap_or_else(|err| {
            panic!("oasis7_test_support::TestTempDir::new({prefix:?}) failed: {err}")
        })
    }

    /// Fallible variant of [`TestTempDir::new`].
    pub fn try_new(prefix: &str) -> io::Result<Self> {
        let base_dir = env::temp_dir();
        Self::try_new_in(&base_dir, prefix)
    }

    /// Creates a new exclusive temporary directory inside `base_dir`.
    pub fn try_new_in(base_dir: &Path, prefix: &str) -> io::Result<Self> {
        let clean_prefix = sanitize_prefix(prefix);
        let pid = process::id();
        let keep_on_drop = keep_temp_requested_from_env();

        for _ in 0..MAX_CREATE_RETRIES {
            let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |dur| dur.as_nanos());
            let dir_name = format!("{clean_prefix}-p{pid}-s{seq}-t{nanos}");
            let candidate = base_dir.join(dir_name);
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    return Ok(Self {
                        path: candidate,
                        keep_on_drop,
                    });
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }

        Err(io::Error::new(
            ErrorKind::AlreadyExists,
            format!(
                "exhausted {MAX_CREATE_RETRIES} attempts creating unique TestTempDir for prefix {clean_prefix:?}"
            ),
        ))
    }

    /// Configures whether the directory is preserved when this guard drops.
    #[must_use]
    pub fn with_keep_on_drop(mut self, keep: bool) -> Self {
        self.keep_on_drop = keep;
        self
    }

    /// Returns the path of the temporary directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Joins `relative` onto the temporary directory path.
    #[must_use]
    pub fn join(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.path.join(relative)
    }

    /// Consumes the guard without deleting the directory on disk and returns its [`PathBuf`].
    #[must_use]
    pub fn into_path(mut self) -> PathBuf {
        self.keep_on_drop = true;
        mem::take(&mut self.path)
    }
}

impl Deref for TestTempDir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for TestTempDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        if !self.keep_on_drop && !self.path.as_os_str().is_empty() {
            remove_dir_all_resilient(&self.path);
        }
    }
}

fn remove_dir_all_resilient(root: &Path) {
    if fs::remove_dir_all(root).is_ok() {
        return;
    }
    make_tree_writable_best_effort(root);
    let _ = fs::remove_dir_all(root);
}

fn make_tree_writable_best_effort(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    set_writable_permissions(path, &meta);
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            make_tree_writable_best_effort(&entry.path());
        }
    }
}

#[cfg(unix)]
fn set_writable_permissions(path: &Path, meta: &fs::Metadata) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = meta.permissions();
    let mode = perms.mode();
    let target_mode = if meta.is_dir() {
        mode | 0o700
    } else {
        mode | 0o200
    };
    if target_mode != mode {
        perms.set_mode(target_mode);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn set_writable_permissions(path: &Path, meta: &fs::Metadata) {
    let mut perms = meta.permissions();
    if perms.readonly() {
        perms.set_readonly(false);
        let _ = fs::set_permissions(path, perms);
    }
}

fn sanitize_prefix(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_PREFIX_CHARS));
    for ch in raw.chars() {
        if out.len() >= MAX_PREFIX_CHARS {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        String::from("oasis7_test")
    } else {
        String::from(trimmed)
    }
}

fn keep_temp_requested_from_env() -> bool {
    env::var(KEEP_TEMP_ENV).is_ok_and(|val| {
        let trimmed = val.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}
