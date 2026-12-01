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
        read_fields("Rss: 10 kB\nPss: 8 kB\nSwap: 0 kB", &["Rss", "Pss"])
            .unwrap()["Pss"],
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

#[cfg(target_os = "linux")]
#[test]
fn reads_real_linux_process_memory() {
    let observed = sample(Path::new("/proc/self")).unwrap();
    assert!(observed.rss_kib > 0);
    assert!(observed.pss_kib > 0);
    assert!(observed.peak_rss_kib > 0);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn missing_proc_is_not_reported_as_zero() {
    assert!(sample(Path::new("/nonexistent-iws-proc")).is_err());
}
