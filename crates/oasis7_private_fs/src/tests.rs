use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Root(std::path::PathBuf);
impl Root {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self(std::env::temp_dir().join(format!(
            "o7-private-fs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        if self.0.exists() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[test]
fn platform_admission_precedes_any_directory_creation() {
    let root = Root::new();
    let result = create_directory(&root.0);
    if supported() {
        result.unwrap();
        directory(&root.0).unwrap();
    } else {
        assert!(matches!(result, Err(Error::Unsupported)));
        assert!(!root.0.exists());
        assert!(matches!(file_options(), Err(Error::Unsupported)));
        assert!(matches!(open_regular(&root.0), Err(Error::Unsupported)));
        assert!(matches!(sync(&root.0), Err(Error::Unsupported)));
        assert!(!root.0.exists());
    }
}

#[test]
fn private_open_modes_preserve_creation_conflict_and_existing_payload() {
    use std::io::{Read, Seek, Write};
    let root = Root::new();
    if !supported() {
        assert!(matches!(exists(&root.0), Err(Error::Unsupported)));
        assert!(matches!(file_options(), Err(Error::Unsupported)));
        assert!(!root.0.exists());
    } else {
        create_directory(&root.0).unwrap();
        let path = root.0.join("private");
        assert!(!exists(&path).unwrap());
        let mut created = file_options()
            .unwrap()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        created.write_all(b"original").unwrap();
        assert!(created.read(&mut [0]).is_err());
        assert_eq!(
            file_options()
                .unwrap()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        let mut retirement = file_options()
            .unwrap()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        retirement.write_all(b"N").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"Nriginal");
        let stage = root.0.join("stage");
        let mut staged = file_options()
            .unwrap()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&stage)
            .unwrap();
        staged.write_all(b"stage").unwrap();
        staged.rewind().unwrap();
        let mut bytes = Vec::new();
        staged.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"stage");
        assert!(exists(&stage).unwrap());
        assert_eq!(
            file_options().unwrap().open(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}

#[cfg(unix)]
#[test]
fn sync_rejects_symlinks_and_non_regular_entries_before_open() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let root = Root::new();
    create_directory(&root.0).unwrap();
    let target = root.0.join("target");
    fs::write(&target, b"ok").unwrap();

    let live_link = root.0.join("live_link");
    symlink(&target, &live_link).unwrap();
    assert!(matches!(
        sync(&live_link),
        Err(Error::Invalid(Invalid::SyncType))
    ));

    let dangling_link = root.0.join("dangling_link");
    symlink(root.0.join("missing"), &dangling_link).unwrap();
    assert!(matches!(
        sync(&dangling_link),
        Err(Error::Invalid(Invalid::SyncType))
    ));

    let fifo = root.0.join("pipe");
    let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        sync(&fifo),
        Err(Error::Invalid(Invalid::SyncType))
    ));
}
