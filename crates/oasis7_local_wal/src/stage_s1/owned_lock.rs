//! Explicit release, including fork-copied open-file-descriptions.
use std::{fmt, fs::File, io, ops::Deref};

#[derive(Debug)]
struct ReleaseUnknown(io::Error);
impl fmt::Display for ReleaseUnknown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "RecoveryRequired: WAL lock release outcome unknown: {}",
            self.0
        )
    }
}
impl std::error::Error for ReleaseUnknown {}
pub(super) fn release_unknown(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|error| error.is::<ReleaseUnknown>())
}
pub(super) struct OwnedLock {
    file: Option<File>,
    process: u32,
    locked: bool,
}
impl OwnedLock {
    pub fn acquire(file: File, nonblocking: bool) -> io::Result<Self> {
        if nonblocking {
            file.try_lock().map_err(io::Error::other)?;
        } else {
            file.lock()?;
        }
        Ok(Self {
            file: Some(file),
            process: std::process::id(),
            locked: true,
        })
    }
    pub fn release(&mut self) -> io::Result<()> {
        if !self.locked {
            return Ok(());
        }
        if self.process != std::process::id() {
            return Err(io::Error::other(
                "inherited WAL lock cannot release parent ownership",
            ));
        }
        self.deref()
            .unlock()
            .map_err(|error| io::Error::other(ReleaseUnknown(error)))?;
        #[cfg(all(test, unix))]
        if FAIL_RELEASE.with(|flag| flag.replace(false)) {
            return Err(io::Error::other(ReleaseUnknown(io::Error::other(
                "injected after actual unlock",
            ))));
        }
        self.locked = false;
        Ok(())
    }
    pub fn into_unlocked(mut self) -> io::Result<File> {
        self.release()?;
        Ok(self.file.take().expect("owned file"))
    }
}
impl Deref for OwnedLock {
    type Target = File;
    fn deref(&self) -> &File {
        self.file.as_ref().expect("owned file")
    }
}
impl Drop for OwnedLock {
    fn drop(&mut self) {
        // A fork child's cleanup must only close its copy, never unlock the
        // parent's shared OFD. The process identity grants no writing rights.
        if self.process == std::process::id() {
            let _ = self.release();
        }
    }
}
#[cfg(all(test, unix))]
thread_local! { static FAIL_RELEASE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(all(test, unix))]
pub(super) fn fail_next_release() {
    FAIL_RELEASE.with(|flag| flag.set(true));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn inherited_cleanup_only_closes_its_copy_without_unlocking_the_parent() {
        let temp = oasis7_test_support::TestTempDir::new("o7-inherited-lock");
        let path = temp.path().join("LOCK");
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut parent = OwnedLock::acquire(file, true).unwrap();
        let child = OwnedLock {
            file: Some(parent.try_clone().unwrap()),
            process: 0,
            locked: true,
        };
        drop(child); // Simulate a fork-copy cleanup, without Rust in a fork child.
        let contender = File::options().read(true).write(true).open(&path).unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        parent.release().unwrap();
        contender.try_lock().unwrap();
        contender.unlock().unwrap();
    }
}
