//! Shared Linux process observer. Sampling peaks are not allocator measurements.
use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "linux", test))]
use std::collections::BTreeMap;
use std::{fs, io, path::Path};
use std::{process::Command, time::Duration};
#[cfg(target_os = "linux")]
use std::{
    process::{Child, Stdio},
    thread,
    time::Instant,
};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg(any(target_os = "linux", test))]
pub(crate) struct MemorySample {
    pub(crate) rss_kib: u64,
    pub(crate) pss_kib: u64,
    pub(crate) peak_rss_kib: u64,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn read_fields(input: &str, wanted: &[&str]) -> io::Result<BTreeMap<String, u64>> {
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

#[cfg(any(target_os = "linux", test))]
pub(crate) fn sample(proc_dir: &Path) -> io::Result<MemorySample> {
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
// Own the direct child until reaped, including every early error path.
#[cfg(target_os = "linux")]
struct Reap(Child);

#[cfg(target_os = "linux")]
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PhasePeak {
    pub(crate) phase: String,
    pub(crate) samples: u64,
    pub(crate) elapsed_ns: u64,
    pub(crate) sampled_rss_kib: u64,
    pub(crate) sampled_pss_kib: u64,
    pub(crate) observed_hwm_kib: u64,
    pub(crate) live_heap_bytes: Option<u64>,
    pub(crate) reserved_bytes: Option<u64>,
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn complete_observation(
    mut peak: PhasePeak,
    elapsed: Duration,
    timeout: Duration,
) -> io::Result<PhasePeak> {
    if elapsed >= timeout {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "measurement child"));
    }
    if peak.samples == 0 {
        return Err(invalid("child exited without a memory sample"));
    }
    peak.elapsed_ns =
        u64::try_from(elapsed.as_nanos()).map_err(|_| invalid("elapsed time overflow"))?;
    Ok(peak)
}

#[cfg(target_os = "linux")]
pub(crate) fn observe(
    command: &mut Command,
    phase: &str,
    timeout: Duration,
) -> io::Result<PhasePeak> {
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
        live_heap_bytes: None,
        reserved_bytes: None,
    };
    loop {
        if let Some(status) = child.0.try_wait()? {
            if !status.success() {
                return Err(io::Error::other("measurement child failed"));
            }
            return complete_observation(peak, start.elapsed(), timeout);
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
                // A disappearing proc entry can race a normal exit. Never
                // silently accept a sampling failure for a running child.
                if child.0.try_wait()?.is_none() {
                    return Err(error);
                }
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn observe(
    _command: &mut Command,
    _phase: &str,
    _timeout: Duration,
) -> io::Result<PhasePeak> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "legacy process memory observation requires Linux /proc",
    ))
}

/// Execute only this ELF's run command. The caller has validated expected_input
/// with support::load; compare the child's actual persisted input again below.
pub(crate) fn observe_legacy(
    bundle: &Path,
    output: &Path,
    timeout: Duration,
    expected_input: &serde_json::Value,
) -> io::Result<()> {
    if !cfg!(target_os = "linux") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "legacy process memory observation requires Linux /proc",
        ));
    }
    if timeout.is_zero() {
        return Err(invalid("zero observation timeout"));
    }
    let input_bytes = fs::read(bundle.join("input.json"))?;
    let input: serde_json::Value =
        serde_json::from_slice(&input_bytes).map_err(io::Error::other)?;
    if &input != expected_input {
        return Err(invalid("input changed after validation"));
    }
    fs::create_dir(output)?;
    let run_output = output.join("run");
    let mut command = Command::new(std::env::current_exe()?);
    command.arg("run").arg(bundle).arg(&run_output);
    let peak = observe(&mut command, "whole_legacy_run_process", timeout)?;
    let actual_input: serde_json::Value =
        serde_json::from_slice(&fs::read(run_output.join("input.json"))?)
            .map_err(io::Error::other)?;
    if actual_input != input {
        return Err(invalid("measurement child consumed another input"));
    }
    let report_bytes = fs::read(run_output.join("report.json"))?;
    let report: serde_json::Value =
        serde_json::from_slice(&report_bytes).map_err(io::Error::other)?;
    let horizon = input["horizon"]
        .as_u64()
        .ok_or_else(|| invalid("missing horizon"))?;
    if report["completed_ticks"].as_u64() != Some(horizon)
        || report["transfers"].as_u64() != Some(horizon)
        || report["runtime_charges"].as_u64() != Some(horizon)
        || report["journal_events_evicted"].as_u64() != Some(0)
    {
        return Err(invalid("incomplete legacy workload report"));
    }
    use sha2::{Digest, Sha256};
    let observation = serde_json::json!({
        "schema": "oasis7.iws_legacy_process_observation.v1",
        "declared_source_sha": input["source_sha"],
        "source_attestation": false,
        "elf_sha256": input["elf_sha256"],
        "wasm_sha256": input["wasm_sha256"],
        "input_json_sha256": hex::encode(Sha256::digest(&input_bytes)),
        "report_json_sha256": hex::encode(Sha256::digest(&report_bytes)),
        "input": input,
        "workload_report": report,
        "sampling_interval_ms": 10,
        "timeout_ns": timeout.as_nanos().to_string(),
        "window": "spawn through successful run process exit; includes input verification, bootstrap, transfers, initial/final persistence",
        "hwm_scope": "process lifetime through last successful sample; final-exit peak may be missed",
        "process": peak,
    });
    fs::write(
        output.join("observation.json"),
        serde_json::to_vec_pretty(&observation).map_err(io::Error::other)?,
    )
}
