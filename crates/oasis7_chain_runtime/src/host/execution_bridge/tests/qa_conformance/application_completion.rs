//! Bounded isolated-child process launcher helper for conformance cleanup/diagnostics probes.
use super::*;
use std::io::{Seek, SeekFrom};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const CHILD_BUDGET: Duration = Duration::from_secs(60);
const DEADLINE_ENV: &str = "PRE2_CONFORMANCE_COMPLETION_DEADLINE_MS";

pub(super) fn run_child_phase(
    command: &mut Command,
    root: &std::path::Path,
    phase: &str,
) -> Output {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let inherited = std::env::var(DEADLINE_ENV).ok().map(|value| {
        value
            .parse::<u128>()
            .expect("inherited completion deadline")
    });
    let budget = launcher_budget(now.as_millis(), inherited).min(CHILD_BUDGET);
    let unix_deadline = now + budget;
    let deadline = Instant::now() + budget;
    command.env(DEADLINE_ENV, unix_deadline.as_millis().to_string());
    let stdout_path = root.join(format!("completion-{phase}.stdout.log"));
    let stderr_path = root.join(format!("completion-{phase}.stderr.log"));
    let open = |path: &std::path::Path| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .unwrap()
    };
    let stdout = open(&stdout_path);
    let stderr = open(&stderr_path);
    command
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap());
    let spawned = command.spawn();
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawned.expect("isolated completion child");
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            break child.wait().unwrap();
        }
        thread::sleep(Duration::from_millis(20));
    };
    Output {
        status,
        stdout: retained_output(stdout),
        stderr: retained_output(stderr),
    }
}

fn launcher_budget(now_ms: u128, inherited_deadline_ms: Option<u128>) -> Duration {
    const PARENT_CLEANUP_RESERVE: Duration = Duration::from_secs(10);
    inherited_deadline_ms
        .map(|deadline| {
            Duration::from_millis(deadline.saturating_sub(now_ms) as u64)
                .saturating_sub(PARENT_CLEANUP_RESERVE)
        })
        .unwrap_or(CHILD_BUDGET)
}

fn retained_output(mut file: fs::File) -> Vec<u8> {
    const MAX_RETAINED: u64 = 2 * 1024 * 1024;
    let captured_len = file.metadata().unwrap().len();
    let offset = captured_len.saturating_sub(MAX_RETAINED);
    file.seek(SeekFrom::Start(offset)).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    if offset > 0 {
        let mut prefix =
            format!("[completion log truncated: skipped {offset} bytes]\n").into_bytes();
        prefix.extend_from_slice(&bytes);
        return prefix;
    }
    bytes
}
