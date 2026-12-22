//! Run only this test in each child so unrelated tests cannot change its mappings.
use super::*;
use std::{
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    process::{Command, Stdio},
};

const STAGE: &str = "OASIS7_NATIVE_CAPTURE_TEST_STAGE";
const TEST: &str = "native_environment_capture::worker::tests::sealed_worker_verifies_actual_image";

fn memfile() -> File {
    // SAFETY: the static name is terminated. The returned FD is newly owned.
    let fd = unsafe { libc::memfd_create(c"oasis7-native-test".as_ptr(), libc::MFD_ALLOW_SEALING) };
    assert!(fd >= 0);
    // SAFETY: successful memfd_create returns a unique live descriptor.
    unsafe { File::from_raw_fd(fd) }
}

fn run_child(image: &File, stage: &str, descriptor: &[u8]) {
    let mut child = Command::new(format!("/proc/self/fd/{}", image.as_raw_fd()))
        .args(["--exact", TEST, "--nocapture"])
        .env(STAGE, stage)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(descriptor).unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains(&format!("verified-stage-{stage}")),
        "{stdout}"
    );
}

fn ordinary_parent() {
    let descriptor = super::super::capture(|_, _| Ok(()))
        .unwrap()
        .encode()
        .unwrap();
    let mut verifier = ActualNativeVerifierV1::default();
    assert_capture_worker_err(
        &verifier.before(&descriptor),
        "verifier.before(&descriptor)",
    );

    let mut image = memfile();
    let mut source = crate::executable_image::open_loaded_image().unwrap();
    let length = source.metadata().unwrap().len();
    assert_eq!(std::io::copy(&mut source, &mut image).unwrap(), length);
    let seals = libc::F_SEAL_SEAL | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE;
    // SAFETY: image is a writable memfd with no writable mappings.
    let result = unsafe { libc::fcntl(image.as_raw_fd(), libc::F_ADD_SEALS, seals) };
    assert_eq!(result, 0);
    run_child(&image, "sealed", &descriptor);
}

fn sealed_child() {
    let mut descriptor = Vec::new();
    std::io::stdin()
        .take((1 << 20) + 1)
        .read_to_end(&mut descriptor)
        .unwrap();
    assert_capture_worker_err(
        &super::super::capture(|_, _| Ok(())),
        "super::super::capture(|_, _| Ok(()))",
    );
    let mut wrong = NativeExecutionEnvironmentV1::decode(&descriptor).unwrap();
    wrong.components[0].content_digest = "00".repeat(32);
    let wrong = wrong.encode().unwrap();
    assert_capture_worker_err(
        &ActualNativeVerifierV1::default().before(&wrong),
        "ActualNativeVerifierV1::default().before(&wrong)",
    );

    let mut verifier = ActualNativeVerifierV1::default();
    let guard = verifier.before(&descriptor).unwrap();
    verifier.after(&descriptor, &guard).unwrap();
    assert_capture_worker_err(
        &verifier.after(&descriptor, &guard),
        "verifier.after(&descriptor, &guard)",
    );
    assert_capture_worker_err(
        &verifier.before(&descriptor),
        "verifier.before(&descriptor)",
    );

    // Equal descriptors cannot substitute a guard from a different invocation.
    let mut crossed = ActualNativeVerifierV1::default();
    let own = crossed.before(&descriptor).unwrap();
    assert_eq!(
        crossed.after(&descriptor, &guard),
        Err("native-bound descriptor changed")
    );
    assert_capture_worker_err(
        &crossed.after(&descriptor, &own),
        "crossed.after(&descriptor, &own)",
    );

    let mut changed = ActualNativeVerifierV1::default();
    let pins = changed.before(&descriptor).unwrap();
    assert_capture_worker_err(
        &changed.after(&wrong, &pins),
        "changed.after(&wrong, &pins)",
    );
    assert_capture_worker_err(
        &changed.after(&descriptor, &pins),
        "changed.after(&descriptor, &pins)",
    );

    let mut another = ActualNativeVerifierV1::default();
    let live = another.before(&descriptor).unwrap();
    // Same display name as the image, but a different backing file.
    let extra = memfile();
    extra.set_len(4096).unwrap();
    // SAFETY: the file and mapping stay live through the check. No dereference.
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            4096,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            extra.as_raw_fd(),
            0,
        )
    };
    assert_ne!(ptr, libc::MAP_FAILED);
    let rejected = another.after(&descriptor, &live);
    // SAFETY: exactly the still-live region returned above.
    assert_eq!(unsafe { libc::munmap(ptr, 4096) }, 0);
    assert_eq!(
        rejected,
        Err("native-bound execution mapping/dependency changed")
    );
}

#[test]
fn sealed_worker_verifies_actual_image() {
    match std::env::var(STAGE).as_deref() {
        Err(std::env::VarError::NotPresent) => {
            let image = crate::executable_image::open_loaded_image().unwrap();
            run_child(&image, "ordinary", &[]);
        }
        Ok(stage) if std::env::args().any(|arg| arg == "--exact") => {
            match stage {
                "ordinary" => ordinary_parent(),
                "sealed" => sealed_child(),
                _ => panic!("unknown native capture stage"),
            }
            println!("verified-stage-{stage}");
        }
        _ => panic!("native capture tests require an isolated child"),
    }
}

fn assert_capture_worker_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
