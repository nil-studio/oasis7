//! The local name/content helper does not grant kernel-loaded provenance.
//! The public caller retains both OS image checks; the package process bank
//! continues to exercise that caller on its real, unmodified runtime image.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "package-snapshot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("image"), b"abc").unwrap();
        Self(root)
    }
    fn image(&self) -> PathBuf {
        self.0.join("image")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            let _ = fs::set_permissions(self.image(), fs::Permissions::from_mode(0o644));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Meter<'a> {
    file: &'a mut File,
    bytes: &'a mut usize,
}
impl Read for Meter<'_> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        let count = self.file.read(output)?;
        *self.bytes += count;
        Ok(count)
    }
}

#[test]
fn image_snapshot_reads_two_complete_copies_and_keeps_the_actual_digest() {
    let f = Fixture::new();
    let path = f.image();
    let mut image = File::open(&path).unwrap();
    let (mut calls, mut bytes) = (0, 0);
    let snapshot = {
        let mut hash = |file: &mut File| {
            calls += 1;
            hash_file(&mut Meter {
                file,
                bytes: &mut bytes,
            })
        };
        snapshot_named_image(&mut image, &path, &mut hash, || {}).unwrap()
    };
    assert_eq!((calls, bytes), (2, 6));
    // Independent SHA-256 vector for the fixture's exact bytes.
    assert_eq!(
        snapshot.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(snapshot.path, path);
    let metadata = image.metadata().unwrap();
    assert_eq!(
        (snapshot.device, snapshot.inode),
        (metadata.dev(), metadata.ino())
    );
}

#[test]
fn different_inode_with_identical_bytes_is_not_the_held_image() {
    let f = Fixture::new();
    let replacement = f.0.join("replacement");
    fs::write(&replacement, b"abc").unwrap();
    let mut image = File::open(f.image()).unwrap();
    let mut called = false;
    let result = snapshot_named_image(
        &mut image,
        &replacement,
        &mut |_| {
            called = true;
            Err("must reject before reading unrelated content".into())
        },
        || {},
    );
    assert!(result.is_err());
    assert!(!called);
}

#[test]
fn replacement_content_and_mode_changes_during_qualification_are_rejected() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for damage in 0..4 {
        let f = Fixture::new();
        let path = f.image();
        let mut image = File::open(&path).unwrap();
        let result = snapshot_named_image(&mut image, &path, &mut hash_file, || match damage {
            0 => {
                let replacement = f.0.join("replacement");
                fs::write(&replacement, b"abc").unwrap();
                fs::rename(replacement, &path).unwrap();
            }
            1 => {
                let original_time = fs::metadata(&path).unwrap().modified().unwrap();
                fs::write(&path, b"xyz").unwrap();
                File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(original_time)
                    .unwrap();
            }
            2 => fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap(),
            _ => {
                let retained = f.0.join("retained");
                fs::rename(&path, &retained).unwrap();
                symlink(retained, &path).unwrap();
            }
        });
        assert!(result.is_err(), "accepted damage {damage}");
    }
}

#[test]
fn trailing_named_content_scan_is_not_replaced_by_metadata_only() {
    let f = Fixture::new();
    let mut image = File::open(f.image()).unwrap();
    let mut calls = 0;
    let result = snapshot_named_image(
        &mut image,
        &f.image(),
        &mut |file| {
            calls += 1;
            let digest = hash_file(file)?;
            Ok(if calls == 2 { "0".repeat(64) } else { digest })
        },
        || {},
    );
    assert_eq!(calls, 2);
    assert!(result.is_err());
}
