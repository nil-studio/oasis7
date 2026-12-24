//! Pin a local installation's worker before opening any mutable world state.
//! Never execute the source pathname after checking its digest.
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::OpenOptionsExt,
    },
    path::Path,
};

pub(super) fn open(path: &Path, digest: [u8; 32]) -> Result<File, String> {
    capture(path, digest).map_err(|e| format!("pin local wasm worker: {e}"))
}

fn capture(path: &Path, digest: [u8; 32]) -> io::Result<File> {
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let stat = input.metadata()?;
    if !stat.is_file() || !(1..=256 * 1024 * 1024).contains(&stat.len()) {
        return Err(io::Error::other("invalid worker image size or type"));
    }
    // SAFETY: the NUL-terminated name is valid for this call.
    let fd = unsafe {
        libc::memfd_create(
            c"oasis7-local-worker".as_ptr(),
            libc::MFD_ALLOW_SEALING | libc::MFD_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful memfd_create transferred ownership of a new fd.
    let mut image = unsafe { File::from_raw_fd(fd) };
    let mut hasher = Sha256::new();
    let mut buf = [0; 16384];
    let mut remaining = stat.len();
    while remaining != 0 {
        let count = remaining.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..count])?;
        hasher.update(&buf[..count]);
        image.write_all(&buf[..count])?;
        remaining -= count as u64;
    }
    if input.read(&mut buf[..1])? != 0 || <[u8; 32]>::from(hasher.finalize()) != digest {
        return Err(io::Error::other(
            "worker image differs from installation pin",
        ));
    }
    let seals = libc::F_SEAL_SEAL | libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW;
    // SAFETY: this is a valid, exclusively owned file and an integer seal mask.
    if unsafe { libc::fcntl(image.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(image)
}

#[test]
fn worker_is_sealed_and_path_replacement_cannot_change_the_image() {
    use std::os::unix::fs::FileExt;
    let path = std::env::temp_dir().join(format!("oasis7-local-worker-{}", std::process::id()));
    let mut source = File::create_new(&path).unwrap();
    source.write_all(b"abc").unwrap();
    assert!(open(&path, [0; 32]).is_err());
    let pinned = open(&path, Sha256::digest(b"abc").into()).unwrap();
    std::fs::remove_file(path).unwrap();
    source.write_all_at(b"def", 0).unwrap();
    assert!(pinned.write_all_at(b"def", 0).is_err());
    let mut content = [0; 3];
    pinned.read_exact_at(&mut content, 0).unwrap();
    assert_eq!(&content, b"abc");
}
