//! Linux process memory observations for the IWS scaling acceptance.
//! This test-only module does not grant execution or storage authority.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct MemorySample {
    rss_kib: u64,
    pss_kib: u64,
    peak_rss_kib: u64,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn read_fields(input: &str, wanted: &[&str]) -> io::Result<BTreeMap<String, u64>> {
    let mut values = BTreeMap::new();
    for line in input.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        if !wanted.contains(&key) {
            continue;
        }
        let mut parts = rest.split_whitespace();
        let value = parts
            .next()
            .and_then(|part| part.parse::<u64>().ok())
            .ok_or_else(|| invalid("invalid memory value"))?;
        if parts.next() != Some("kB") || parts.next().is_some() {
            return Err(invalid("unexpected memory unit"));
        }
        if values.insert(key.to_owned(), value).is_some() {
            return Err(invalid("duplicate memory field"));
        }
    }
    if values.len() != wanted.len() {
        return Err(invalid("missing memory field"));
    }
    Ok(values)
}

fn sample(proc_dir: &Path) -> io::Result<MemorySample> {
    let rollup = fs::read_to_string(proc_dir.join("smaps_rollup"))?;
    let status = fs::read_to_string(proc_dir.join("status"))?;
    let memory = read_fields(&rollup, &["Rss", "Pss"])?;
    let peak = read_fields(&status, &["VmHWM"])?;
    Ok(MemorySample {
        rss_kib: memory["Rss"],
        pss_kib: memory["Pss"],
        peak_rss_kib: peak["VmHWM"],
    })
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PhaseObservation {
    phase: String,
    elapsed_ns: u64,
    memory: MemorySample,
    // None means not measured, never a zero allocation claim.
    live_heap_bytes: Option<u64>,
    reserved_bytes: Option<u64>,
}

#[test]
fn rejects_missing_duplicate_and_wrong_unit() {
    for input in [
        "Rss: 10 kB",
        "Rss: 10 kB\nRss: 11 kB\nPss: 8 kB",
        "Rss: 10 MB\nPss: 8 kB",
        "Rss: -1 kB\nPss: 8 kB",
    ] {
        assert!(read_fields(input, &["Rss", "Pss"]).is_err());
    }
    assert_eq!(
        read_fields("Rss: 10 kB\nPss: 8 kB\nSwap: 0 kB", &["Rss", "Pss"]).unwrap()["Pss"],
        8
    );
}

#[test]
fn phase_report_preserves_unmeasured_counters() {
    let report = PhaseObservation {
        phase: "idle".into(),
        elapsed_ns: 42,
        memory: MemorySample {
            rss_kib: 100,
            pss_kib: 80,
            peak_rss_kib: 120,
        },
        live_heap_bytes: None,
        reserved_bytes: Some(0),
    };
    let json = serde_json::to_string(&report).unwrap();
    assert_eq!(
        serde_json::from_str::<PhaseObservation>(&json).unwrap(),
        report
    );
    assert!(json.contains("\"live_heap_bytes\":null"));
}

#[test]
fn reads_real_linux_process_memory() {
    if std::env::consts::OS != "linux" {
        assert!(sample(Path::new("/nonexistent-iws-proc")).is_err());
        return;
    }
    let observed = sample(Path::new("/proc/self")).unwrap();
    assert!(observed.rss_kib > 0);
    assert!(observed.pss_kib > 0);
    assert!(observed.peak_rss_kib > 0);
}

#[test]
fn missing_proc_is_not_reported_as_zero() {
    assert!(sample(Path::new("/nonexistent-iws-proc")).is_err());
}

#[cfg(target_os = "linux")]
mod supervised {
    use super::*;
    use std::{
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    // Own the direct child until reaped, including every early error path.
    struct Reap(Child);

    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct PhasePeak {
        phase: String,
        samples: u64,
        elapsed_ns: u64,
        sampled_rss_kib: u64,
        sampled_pss_kib: u64,
        observed_hwm_kib: u64,
    }

    fn observe(command: &mut Command, phase: &str, timeout: Duration) -> io::Result<PhasePeak> {
        if timeout.is_zero() || phase.is_empty() {
            return Err(invalid("empty phase or timeout"));
        }
        let start = Instant::now();
        let mut child = Reap(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let proc_dir = std::path::PathBuf::from(format!("/proc/{}", child.0.id()));
        let mut peak = PhasePeak {
            phase: phase.to_owned(),
            samples: 0,
            elapsed_ns: 0,
            sampled_rss_kib: 0,
            sampled_pss_kib: 0,
            observed_hwm_kib: 0,
        };
        loop {
            if let Some(status) = child.0.try_wait()? {
                if !status.success() {
                    return Err(io::Error::other("measurement child failed"));
                }
                if peak.samples == 0 {
                    return Err(invalid("child exited without a memory sample"));
                }
                peak.elapsed_ns = u64::try_from(start.elapsed().as_nanos())
                    .map_err(|_| invalid("elapsed time overflow"))?;
                return Ok(peak);
            }
            if start.elapsed() >= timeout {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "measurement child"));
            }
            match sample(&proc_dir) {
                Ok(memory) => {
                    peak.samples += 1;
                    peak.sampled_rss_kib = peak.sampled_rss_kib.max(memory.rss_kib);
                    peak.sampled_pss_kib = peak.sampled_pss_kib.max(memory.pss_kib);
                    peak.observed_hwm_kib = peak.observed_hwm_kib.max(memory.peak_rss_kib);
                }
                Err(error) => {
                    // During Linux kernel `do_exit()`, `exit_mm()` sets `tsk->mm = NULL`
                    // before `exit_notify()` marks the task `EXIT_ZOMBIE`:
                    // `smaps_rollup` can return `ESRCH` (errno 3) or empty output, and
                    // `status` omits `VmHWM` (`missing memory field`) once `mm` is gone.
                    // Bound a short reap wait only for these `do_exit()` teardown states;
                    // never silently accept a sampling failure for a running child.
                    let is_proc_exit_race = error.kind() == io::ErrorKind::NotFound
                        || error.raw_os_error() == Some(3)
                        || (error.kind() == io::ErrorKind::InvalidData
                            && error.to_string() == "missing memory field");
                    if !is_proc_exit_race {
                        return Err(error);
                    }
                    let exit_wait_start = Instant::now();
                    while child.0.try_wait()?.is_none() {
                        if start.elapsed() >= timeout {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "measurement child",
                            ));
                        }
                        if exit_wait_start.elapsed() >= Duration::from_secs(2) {
                            return Err(error);
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                    continue;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn observation_child() {
        if std::env::consts::OS != "linux" {
            return;
        }
        match std::env::var("O7_MEMORY_OBSERVATION_MODE").as_deref() {
            Ok("success") => {
                let mut bytes = vec![0_u8; 4 * 1024 * 1024];
                for page in bytes.chunks_mut(4096) {
                    page[0] = 1;
                }
                std::hint::black_box(&bytes);
                thread::sleep(Duration::from_millis(250));
                std::hint::black_box(bytes);
            }
            Ok("timeout") => thread::sleep(Duration::from_secs(30)),
            Ok("failure") => panic!("intentional child failure"),
            Err(std::env::VarError::NotPresent) => {
                // Normal CI execution exercises the fixture without spawning.
                let observed = sample(Path::new("/proc/self")).unwrap();
                assert!(observed.rss_kib > 0);
            }
            _ => panic!("invalid child mode"),
        }
    }

    fn child_command(mode: &str) -> Command {
        let exact_case = match module_path!().split_once("::") {
            Some((_, rel)) => format!("{rel}::observation_child"),
            None => "observation_child".to_string(),
        };
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", &exact_case])
            .env("O7_MEMORY_OBSERVATION_MODE", mode);
        command
    }

    #[test]
    fn observes_independent_process_and_serializes_peak() {
        if std::env::consts::OS != "linux" {
            return;
        }
        let peak = observe(
            &mut child_command("success"),
            "fixture",
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(peak.samples > 0);
        assert!(peak.sampled_rss_kib > 0);
        assert!(peak.sampled_pss_kib > 0);
        assert!(peak.observed_hwm_kib > 0);
        let json = serde_json::to_string(&peak).unwrap();
        let decoded: PhasePeak = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.samples, peak.samples);
        assert_eq!(decoded.phase, "fixture");
    }

    #[test]
    fn rejects_failed_and_timed_out_children() {
        if std::env::consts::OS != "linux" {
            return;
        }
        assert!(
            observe(
                &mut child_command("failure"),
                "failure",
                Duration::from_secs(10),
            )
            .is_err()
        );
        let error = observe(
            &mut child_command("timeout"),
            "timeout",
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }
}
