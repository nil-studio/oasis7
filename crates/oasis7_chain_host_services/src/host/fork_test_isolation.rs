//! Forked pre-exec child isolation for descriptor-inheritance regressions.
use std::{
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{net::UnixStream, process::CommandExt},
    },
    process::Command,
    time::{Duration, Instant},
};

const CHILD_TEST: &str = "OASIS7_ISOLATED_FORK_TEST";

/// A held pre-exec fork must never inherit another test thread's lifetime locks.
/// Exec a single-test harness first; the fork still retains this test's real
/// descriptors, so the writer-release regressions keep their original oracle.
pub fn isolate_fork_test() -> bool {
    let thread = std::thread::current();
    let name = thread.name().expect("named test thread");
    if std::env::var(CHILD_TEST).as_deref() == Ok(name) {
        return false;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD_TEST, name)
        .process_group(0)
        .spawn()
        .expect("spawn isolated fork regression");
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait isolated fork regression") {
            break status;
        }
        if Instant::now() >= deadline {
            // SAFETY: This is the process group of our unreaped, owned child.
            // Its held fork and any receiver child must also be terminated.
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
            panic!("isolated fork regression exceeded its bounded child budget: {name}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        status.success(),
        "isolated fork regression failed: {name}: {status}"
    );
    true
}

pub struct InheritedDescriptors {
    pub pid: libc::pid_t,
    release: UnixStream,
}
impl InheritedDescriptors {
    pub fn fork() -> Self {
        let thread = std::thread::current();
        let name = thread.name().expect("named test thread");
        assert_eq!(
            std::env::var(CHILD_TEST).as_deref(),
            Ok(name),
            "held fork requires isolate_fork_test before retaining descriptors"
        );
        let (release, wait) = UnixStream::pair().unwrap();
        // SAFETY: Only async-signal-safe libc calls run in the forked child. Holding
        // before exec models another test's concurrent Command::spawn without
        // relying on scheduler timing or changing the normal test concurrency.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            // SAFETY: The socket and stack buffer are valid; read and _exit
            // are async-signal-safe and no Rust destructors run in the child.
            unsafe {
                let mut byte = 0_u8;
                libc::read(wait.as_raw_fd(), (&mut byte as *mut u8).cast(), 1);
                libc::_exit(0);
            }
        }
        Self { pid, release }
    }

    pub fn is_waiting(&self) -> bool {
        // SAFETY: This is our unreaped child; WNOHANG permits a null status pointer.
        unsafe { libc::waitpid(self.pid, std::ptr::null_mut(), libc::WNOHANG) == 0 }
    }
}
impl Drop for InheritedDescriptors {
    fn drop(&mut self) {
        // shutdown also wakes the child if an unrelated concurrent fork has
        // temporarily inherited another copy of this endpoint.
        let _ = self.release.shutdown(Shutdown::Both);
        loop {
            // SAFETY: Reap only our child; a null status pointer is permitted.
            let result = unsafe { libc::waitpid(self.pid, std::ptr::null_mut(), 0) };
            if result >= 0
                || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                break;
            }
        }
    }
}
