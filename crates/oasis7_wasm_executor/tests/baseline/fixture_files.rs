use std::{
    fs::File,
    os::fd::{AsRawFd, FromRawFd},
};

pub(crate) fn sealed_fixture(source: &File) -> File {
    // Reuse the same sealed test executable contract as the existing
    // real_vm_executes_exact_kernel_sealed_fixture_fd test.
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // SAFETY: constant NUL-terminated name and Linux memfd flags.
    let fd = unsafe { memfd_create(c"oasis7-worker-baseline".as_ptr(), 3) };
    assert!(fd >= 0);
    // SAFETY: successful memfd_create transfers ownership of this FD.
    let mut file = unsafe { File::from_raw_fd(fd) };
    let length = source.metadata().unwrap().len();
    assert_eq!(std::io::copy(&mut &*source, &mut file).unwrap(), length);
    // SAFETY: valid owned FD, F_ADD_SEALS with all four required seals.
    assert_eq!(unsafe { fcntl(file.as_raw_fd(), 1033, 15) }, 0);
    file
}

// Hash an already-open fixture without changing its cursor. For a sealed
// FD this is the exact executable supplied to the worker; for FixturePath
// it identifies the observed source file, not an immutable execution proof.
pub(crate) fn fixture_sha256(file: &File) -> String {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::FileExt;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 << 10];
    let mut offset = 0_u64;
    let length = file.metadata().unwrap().len();
    while offset < length {
        let count = file.read_at(&mut buffer, offset).unwrap();
        assert!(count > 0, "fixture executable truncated");
        digest.update(&buffer[..count]);
        offset = offset.checked_add(count as u64).unwrap();
    }
    assert_eq!(offset, length);
    assert_eq!(file.metadata().unwrap().len(), length);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
