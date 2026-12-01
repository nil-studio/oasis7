//! Linux process memory observations for the IWS scaling acceptance.
#[path = "../examples/iws_legacy_workload/observation.rs"]
mod observation;
use observation::{MemorySample, read_fields, sample};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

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

fn completion_peak() -> observation::PhasePeak {
    observation::PhasePeak {
        phase: "deadline-boundary".into(),
        samples: 1,
        elapsed_ns: 0,
        sampled_rss_kib: 1,
        sampled_pss_kib: 1,
        observed_hwm_kib: 1,
        live_heap_bytes: None,
        reserved_bytes: None,
    }
}

#[test]
fn completion_before_deadline_succeeds() {
    use std::time::Duration;
    let peak = observation::complete_observation(
        completion_peak(),
        Duration::from_nanos(99),
        Duration::from_nanos(100),
    )
    .unwrap();
    assert_eq!(peak.elapsed_ns, 99);
}

#[test]
fn completion_at_deadline_is_timed_out() {
    use std::time::Duration;
    let error = observation::complete_observation(
        completion_peak(),
        Duration::from_nanos(100),
        Duration::from_nanos(100),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn completion_after_deadline_is_timed_out() {
    use std::time::Duration;
    let error = observation::complete_observation(
        completion_peak(),
        Duration::from_nanos(101),
        Duration::from_nanos(100),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn bound_observation_rejects_timeout_changed_input_and_existing_output() {
    use observation::observe_legacy;
    use std::time::Duration;

    let empty = serde_json::json!({});
    let missing = Path::new("/nonexistent-iws-proc");
    let zero = observe_legacy(missing, missing, Duration::ZERO, &empty).unwrap_err();
    if !cfg!(target_os = "linux") {
        assert_eq!(zero.kind(), io::ErrorKind::Unsupported);
        return;
    }
    assert_eq!(zero.kind(), io::ErrorKind::InvalidData);
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("iws-observe-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let scratch = Scratch(path);
    std::fs::write(scratch.0.join("input.json"), b"{}").unwrap();
    let timeout = Duration::from_secs(1);
    let changed = observe_legacy(
        &scratch.0,
        &scratch.0.join("unused"),
        timeout,
        &serde_json::json!({"horizon": 1024}),
    )
    .unwrap_err();
    assert_eq!(changed.kind(), io::ErrorKind::InvalidData);
    assert!(!scratch.0.join("unused").exists());
    let exists = observe_legacy(&scratch.0, &scratch.0, timeout, &empty).unwrap_err();
    assert_eq!(exists.kind(), io::ErrorKind::AlreadyExists);
}

#[cfg(target_os = "linux")]
mod supervised {
    use super::*;
    use std::{process::Command, thread, time::Duration};

    use observation::{PhasePeak, observe};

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
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "supervised::observation_child"])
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
        assert_eq!(peak.live_heap_bytes, None);
        assert_eq!(peak.reserved_bytes, None);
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
