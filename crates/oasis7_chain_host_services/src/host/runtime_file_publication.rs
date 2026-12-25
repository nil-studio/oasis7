//! Existing Host publication, with explicit data and namespace barriers.
//! Unix confirms directory durability. Other platforms preserve the existing
//! rename namespace contract; file flush is not a power-loss namespace proof.
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicationStep {
    Written,
    FileSynced,
    Renamed,
    NamespaceConfirmed,
}

static PUBLICATION_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    publish(path, bytes, observe)
        .map_err(|error| format!("publish state file {} failed: {error}", path.display()))
}

fn next_temporary_path(parent: &Path, path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("published-state");
    let seq = PUBLICATION_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()))
}

fn publish(
    path: &Path,
    bytes: &[u8],
    observe: impl FnMut(PublicationStep, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = next_temporary_path(parent, path);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    publish_staged_file(path, parent, &temporary, file, bytes, true, observe)
}

fn publish_staged_file(
    path: &Path,
    parent: &Path,
    temporary: &Path,
    mut file: fs::File,
    bytes: &[u8],
    cleanup_temporary_on_error: bool,
    mut observe: impl FnMut(PublicationStep, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let stage_result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        observe(PublicationStep::Written, path)?;
        file.sync_all()?;
        observe(PublicationStep::FileSynced, path)
    })();
    drop(file);
    if let Err(error) = stage_result {
        if cleanup_temporary_on_error {
            let _ = fs::remove_file(temporary);
        }
        return Err(error);
    }
    // Keep the established same-parent replacement and platform acceptance
    // domain. Do not remove the destination or retry after an uncertain error.
    if let Err(error) = fs::rename(temporary, path) {
        if cleanup_temporary_on_error {
            let _ = fs::remove_file(temporary);
        }
        return Err(error);
    }
    observe(PublicationStep::Renamed, path)?;
    confirm_namespace(parent)?;
    observe(PublicationStep::NamespaceConfirmed, path)
}

#[cfg(unix)]
fn confirm_namespace(parent: &Path) -> io::Result<()> {
    // The caller may already have created checkpoint/<height> before entering
    // this function. Flush every ancestor, not only a directory we created,
    // so a newly published parent cannot disappear while its child is durable.
    let parent = parent.canonicalize()?;
    for directory in parent.ancestors() {
        fs::File::open(directory)?.sync_all()?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn confirm_namespace(_parent: &Path) -> io::Result<()> {
    // std rename retains the old Host's process-crash namespace behavior.
    // This is deliberately NOT an fsync-directory or power-loss capability.
    Ok(())
}

type Observer = Box<dyn FnMut(PublicationStep, &Path) -> io::Result<()>>;
std::thread_local! {
    static OBSERVER: std::cell::RefCell<Option<Observer>> = const { std::cell::RefCell::new(None) };
}

fn observe(step: PublicationStep, path: &Path) -> io::Result<()> {
    OBSERVER.with(|observer| match observer.borrow_mut().as_mut() {
        Some(f) => f(step, path),
        None => Ok(()),
    })
}

#[doc(hidden)]
pub fn with_observer<T>(
    observer: impl FnMut(PublicationStep, &Path) -> io::Result<()> + 'static,
    run: impl FnOnce() -> T,
) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            OBSERVER.with(|slot| {
                slot.borrow_mut().take();
            });
        }
    }
    OBSERVER.with(|slot| {
        assert!(slot.borrow().is_none());
        *slot.borrow_mut() = Some(Box::new(observer));
    });
    let _reset = Reset;
    run()
}

#[cfg(test)]
#[path = "runtime_file_publication_tests.rs"]
mod tests;
