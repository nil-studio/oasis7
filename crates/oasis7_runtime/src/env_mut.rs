use std::ffi::OsStr;

/// Sets a process environment variable.
///
/// # Safety
///
/// Callers must ensure this mutation is not raced against any other
/// environment read or write in the process.
pub unsafe fn set_var<K, V>(key: K, value: V)
where
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    unsafe {
        std::env::set_var(key, value);
    }
}

/// Removes a process environment variable.
///
/// # Safety
///
/// Callers must ensure this mutation is not raced against any other
/// environment read or write in the process.
pub unsafe fn remove_var<K>(key: K)
where
    K: AsRef<OsStr>,
{
    unsafe {
        std::env::remove_var(key);
    }
}

#[cfg(test)]
pub(crate) fn test_env_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// Run a builtin-artifact environment writer alone in an exact-test child.
/// Readers in the parent process need no lock and cannot observe fault injection.
#[cfg(all(test, feature = "test_tier_full"))]
pub(crate) fn isolated_builtin_env_test(body: impl FnOnce()) {
    const CHILD_ARGUMENT: &str = "__oasis7_builtin_env_child__";
    const RECEIPT: &str = "oasis7 builtin environment assertions completed";
    let args: Vec<_> = std::env::args_os().collect();
    if args
        .windows(2)
        .any(|pair| pair[0] == "--skip" && pair[1] == CHILD_ARGUMENT)
    {
        body();
        eprintln!("{RECEIPT}");
        return;
    }
    let thread = std::thread::current();
    let test = thread.name().expect("named exact-test thread");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            test,
            "--nocapture",
            "--test-threads=1",
            "--skip",
            CHILD_ARGUMENT,
        ])
        .output()
        .expect("spawn isolated builtin environment test");
    assert!(
        output.status.success(),
        "isolated {test} failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "exact child did not select one test"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .any(|line| line == RECEIPT),
        "exact child did not complete builtin assertions"
    );
}
