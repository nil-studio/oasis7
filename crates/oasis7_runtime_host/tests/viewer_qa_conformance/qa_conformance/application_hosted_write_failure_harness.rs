//! Shared atomic-rename checkpoint write-failure injection and ledger/sidecar restoration verification.
use super::*;
use std::path::{Path, PathBuf};

pub(super) struct HostedWriteFailureProof {
    pub(super) before: serde_json::Value,
    pub(super) staged: serde_json::Value,
    pub(super) after: serde_json::Value,
    pub(super) original_bytes: Vec<u8>,
}

pub(super) struct HostedWriteFailureProfile {
    pub(super) pre_marker: Option<(&'static str, Duration)>,
    pub(super) prefix: &'static str,
    pub(super) lineage_file: &'static str,
    pub(super) third_checkpoint_file: &'static str,
    pub(super) dispatch_error: &'static str,
    pub(super) economy_error: &'static str,
    pub(super) artifact_log_key: &'static str,
    pub(super) failure_log_key: &'static str,
    pub(super) include_wait_fields: bool,
    pub(super) unpublished_must_be_file: bool,
}

fn private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn await_marker_for(root: &Path, name: &str, budget: Duration) -> Result<(), String> {
    let deadline = Instant::now() + budget;
    while !root.join(name).exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    root.join(name)
        .exists()
        .then_some(())
        .ok_or_else(|| format!("actual cleanup marker absent: {name}"))
}

fn read_json(root: &Path, name: &str) -> Result<serde_json::Value, String> {
    serde_json::from_slice(&fs::read(root.join(name)).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

pub(super) fn collect_canonical_results(fixture: &Fixture) -> Vec<serde_json::Value> {
    fixture
        .driver
        .lock()
        .unwrap()
        .execution_world
        .capability_revocation_state()
        .world_service_results
        .values()
        .cloned()
        .collect()
}

pub(super) fn start_write_failure_worker(
    root: PathBuf,
    fixture: &Fixture,
    profile: &'static HostedWriteFailureProfile,
) -> thread::JoinHandle<Result<HostedWriteFailureProof, String>> {
    let trace = fixture.lookup_digests.clone();
    let driver = fixture.driver.clone();
    thread::spawn(move || {
        if let Some((marker, budget)) = profile.pre_marker {
            await_marker_for(&root, marker, budget)?;
        }
        let prefix = profile.prefix;
        await_marker_for(
            &root,
            &format!("{prefix}-before-persist"),
            Duration::from_secs(15),
        )?;
        let original_trace = trace.lock().unwrap().clone();
        let original_economy = serde_json::to_value(
            driver
                .lock()
                .unwrap()
                .execution_world
                .cognition_economy()
                .unwrap(),
        )
        .unwrap();
        let (target, backup) = (
            root.join(profile.lineage_file),
            root.join(format!("{prefix}-checkpoint-backup.json")),
        );
        let original_bytes = fs::read(&target).map_err(|error| error.to_string())?;
        private_write(
            &root.join(format!("{prefix}-original-checkpoint.json")),
            &original_bytes,
        )?;
        let before = read_json(&root, &format!("{prefix}-before.json"))?;
        let staged = read_json(&root, &format!("{prefix}-staged.json"))?;
        fs::rename(&target, &backup).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&backup, fs::Permissions::from_mode(0o600))
                .map_err(|error| error.to_string())?;
        }
        if let Err(error) = fs::create_dir(&target) {
            fs::rename(&backup, &target).map_err(|restore| restore.to_string())?;
            return Err(error.to_string());
        }
        let fault = (|| {
            private_write(
                &root.join(format!("{prefix}-release")),
                b"actual target is a directory",
            )?;
            await_marker_for(
                &root,
                &format!("{prefix}-unpublished"),
                Duration::from_secs(15),
            )?;
            let after = read_json(&root, &format!("{prefix}-publication-original.json"))?;
            if *trace.lock().unwrap() != original_trace {
                return Err(profile.dispatch_error.into());
            }
            let current_economy = serde_json::to_value(
                driver
                    .lock()
                    .unwrap()
                    .execution_world
                    .cognition_economy()
                    .unwrap(),
            )
            .unwrap();
            if current_economy != original_economy {
                return Err(profile.economy_error.into());
            }
            if fs::read(&backup).map_err(|error| error.to_string())? != original_bytes {
                return Err("actual original checkpoint backup changed".into());
            }
            Ok(HostedWriteFailureProof {
                before,
                staged,
                after,
                original_bytes,
            })
        })();
        // Restore the real original target before permitting any retry, including failure cleanup.
        fs::remove_dir(&target).map_err(|error| error.to_string())?;
        fs::rename(&backup, &target).map_err(|error| error.to_string())?;
        private_write(
            &root.join(format!("{prefix}-retry-release")),
            b"actual checkpoint target restored",
        )?;
        fault
    })
}

pub(super) fn verify_write_failure_restoration(
    root: &Path,
    output: &std::process::Output,
    canonical: &[serde_json::Value],
    proof: Result<HostedWriteFailureProof, String>,
    profile: &HostedWriteFailureProfile,
) {
    let prefix = profile.prefix;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let artifact =
        std::env::temp_dir().join(format!("pre2-{prefix}-fs-{}-{nanos}", std::process::id()));
    fs::create_dir(&artifact).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&artifact, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let dump_artifact = |name: &str, bytes: &[u8]| {
        private_write(&artifact.join(name), bytes).unwrap();
        println!(
            "{}={} bytes={} blake3={}",
            profile.artifact_log_key,
            artifact.join(name).display(),
            bytes.len(),
            blake3::hash(bytes)
        );
    };
    let status_bytes = output.status.to_string().into_bytes();
    let canonical_bytes = serde_json::to_vec(canonical).unwrap();
    for (name, bytes) in [
        ("stdout.log", output.stdout.as_slice()),
        ("stderr.log", output.stderr.as_slice()),
        ("exit-status.txt", status_bytes.as_slice()),
        ("canonical-results.json", canonical_bytes.as_slice()),
    ] {
        dump_artifact(name, bytes);
    }
    for name in [
        format!("{prefix}-before.json"),
        format!("{prefix}-staged.json"),
        profile.third_checkpoint_file.to_owned(),
        format!("{prefix}-original-checkpoint.json"),
        profile.lineage_file.to_owned(),
    ] {
        if let Ok(bytes) = fs::read(root.join(&name)) {
            dump_artifact(&name, &bytes);
        }
    }
    println!("{}", String::from_utf8_lossy(&output.stdout));
    println!("{}", String::from_utf8_lossy(&output.stderr));
    let proof = proof.expect("real atomic-rename failure and filesystem restoration");
    let original_preserved = root.join(format!("{prefix}-original-published")).is_file();
    let staged_changed = proof.before != proof.staged;
    let unpublished_path = root.join(format!("{prefix}-unpublished"));
    let actual_failure = if profile.unpublished_must_be_file {
        unpublished_path.is_file()
    } else {
        unpublished_path.exists()
    };
    let snapshots = proof
        .before
        .as_object()
        .expect("actual transaction snapshot");
    println!(
        "{} marker={actual_failure} original_preserved={original_preserved} staged_changed={staged_changed} compared_fields={} original_checkpoint_blake3={} actual_worker_joined=true",
        profile.failure_log_key,
        snapshots.len(),
        blake3::hash(&proof.original_bytes)
    );
    assert!(
        actual_failure && original_preserved && staged_changed,
        "actual unpublished failure must retain and publish the same original after repair"
    );
    if !profile.include_wait_fields {
        assert_eq!(
            snapshots.len(),
            18,
            "all actual Resume sidecar fields and Runtime ledgers"
        );
    }
    assert!(
        snapshots.contains_key("restored_original"),
        "missing actual invariant snapshot field restored_original"
    );
    if profile.include_wait_fields {
        for field in ["wait", "restored_resume", "restored_queued_waits"] {
            assert!(
                snapshots.contains_key(field),
                "missing actual invariant snapshot field {field}"
            );
        }
    }
    let ledgers = proof.before["runtime_ledgers"]
        .as_array()
        .expect("actual five Runtime ledger digests");
    assert_eq!(ledgers.len(), 5);
    assert_eq!(proof.staged["runtime_ledgers"].as_array().unwrap().len(), 5);
    for (snapshot, persisted) in [
        ("proposals", "provider_continuation_proposals"),
        ("pending_wakes", "pending_runtime_wakes"),
        ("resume", "hosted_resume"),
        ("admission", "hosted_admission"),
        ("leases", "provider_cognition_leases"),
        ("completed_queue", "provider_completed_decisions"),
        ("service_pending", "provider_service_pending"),
        ("scheduler_pending", "provider_scheduler_pending"),
        ("active_turns", "provider_active_turns"),
        ("contexts", "provider_contexts"),
        ("retry_contexts", "provider_retry_contexts"),
        ("held_decisions", "provider_held_decisions"),
        ("session_ids", "provider_session_ids"),
        ("context_seq", "provider_context_seq"),
        ("memory", "provider_memory_store"),
        ("terminal_states", "provider_terminal_states"),
    ] {
        assert!(
            snapshots.contains_key(snapshot),
            "missing actual invariant snapshot field {snapshot}"
        );
        assert!(
            proof.after[persisted] == proof.before[snapshot]
                || proof.after[persisted] == proof.staged[snapshot],
            "captured original cannot introduce another identity/value for {snapshot}"
        );
    }
    if profile.include_wait_fields {
        assert!(
            proof.after["hosted_wait"] == proof.before["wait"]
                || proof.after["hosted_wait"] == proof.staged["wait"],
            "captured rejected Wait cannot introduce another identity/value: wait"
        );
    }
    assert_ne!(
        proof.before["runtime_ledgers"],
        proof.staged["runtime_ledgers"]
    );
}

pub(super) struct HostedSuccessWriteFailureProfile {
    pub(super) prefix: &'static str,
    pub(super) marker_kind: &'static str,
    pub(super) lineage_file: &'static str,
    pub(super) third_checkpoint_file: &'static str,
    pub(super) artifact_log_key: &'static str,
    pub(super) failure_log_key: &'static str,
    pub(super) identity_log_key: &'static str,
    pub(super) include_wait_fields: bool,
    pub(super) canonical_label: &'static str,
    pub(super) check_original_economy_and_trace: bool,
}

fn dump_success_artifacts(
    root: &Path,
    output: &std::process::Output,
    canonical: &[serde_json::Value],
    profile: &HostedSuccessWriteFailureProfile,
) {
    let prefix = profile.prefix;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let artifact =
        std::env::temp_dir().join(format!("pre2-{prefix}-fs-{}-{nanos}", std::process::id()));
    fs::create_dir(&artifact).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&artifact, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let dump = |name: &str, bytes: &[u8]| {
        private_write(&artifact.join(name), bytes).unwrap();
        println!(
            "{}={} bytes={} blake3={}",
            profile.artifact_log_key,
            artifact.join(name).display(),
            bytes.len(),
            blake3::hash(bytes)
        );
    };
    let status_bytes = output.status.to_string().into_bytes();
    let canonical_bytes = serde_json::to_vec(canonical).unwrap();
    for (name, bytes) in [
        ("stdout.log", output.stdout.as_slice()),
        ("stderr.log", output.stderr.as_slice()),
        ("exit-status.txt", status_bytes.as_slice()),
        ("canonical-results.json", canonical_bytes.as_slice()),
    ] {
        dump(name, bytes);
    }
    for name in [
        format!("{prefix}-before.json"),
        format!("{prefix}-staged.json"),
        profile.third_checkpoint_file.to_owned(),
        format!("{prefix}-original-checkpoint.json"),
        profile.lineage_file.to_owned(),
    ] {
        if let Ok(bytes) = fs::read(root.join(&name)) {
            dump(&name, &bytes);
        }
    }
}

pub(super) fn start_success_write_failure_worker(
    root: PathBuf,
    fixture: Option<&Fixture>,
    profile: &'static HostedSuccessWriteFailureProfile,
) -> thread::JoinHandle<Result<HostedWriteFailureProof, String>> {
    let trace_and_driver = fixture.map(|f| (f.lookup_digests.clone(), f.driver.clone()));
    thread::spawn(move || {
        let prefix = profile.prefix;
        let before_marker = format!("{prefix}-before-persist");
        let deadline = Instant::now() + Duration::from_secs(15);
        while !root.join(&before_marker).exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        if !root.join(&before_marker).exists() {
            return Err(format!(
                "actual {} marker absent: {before_marker}",
                profile.marker_kind
            ));
        }
        let baseline = if profile.check_original_economy_and_trace {
            trace_and_driver.as_ref().map(|(trace, driver)| {
                let original_trace = trace.lock().unwrap().clone();
                let original_economy = serde_json::to_value(
                    driver
                        .lock()
                        .unwrap()
                        .execution_world
                        .cognition_economy()
                        .unwrap(),
                )
                .unwrap();
                (original_trace, original_economy)
            })
        } else {
            None
        };
        let target = root.join(profile.lineage_file);
        let backup = root.join(format!("{prefix}-checkpoint-backup.json"));
        let original_bytes = fs::read(&target).map_err(|error| error.to_string())?;
        private_write(
            &root.join(format!("{prefix}-original-checkpoint.json")),
            &original_bytes,
        )?;
        let before = read_json(&root, &format!("{prefix}-before.json"))?;
        let staged = read_json(&root, &format!("{prefix}-staged.json"))?;
        fs::rename(&target, &backup).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&backup, fs::Permissions::from_mode(0o600))
                .map_err(|error| error.to_string())?;
        }
        if let Err(error) = fs::create_dir(&target) {
            fs::rename(&backup, &target).map_err(|restore| restore.to_string())?;
            return Err(error.to_string());
        }
        let fault = (|| {
            private_write(
                &root.join(format!("{prefix}-release")),
                b"actual target is a directory",
            )?;
            let unpublished_marker = format!("{prefix}-unpublished");
            let deadline = Instant::now() + Duration::from_secs(15);
            while !root.join(&unpublished_marker).exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            if !root.join(&unpublished_marker).exists() {
                return Err(format!(
                    "actual {} marker absent: {unpublished_marker}",
                    profile.marker_kind
                ));
            }
            let after = read_json(&root, &format!("{prefix}-publication-original.json"))?;
            if let (Some((original_trace, original_economy)), Some((trace, driver))) =
                (&baseline, &trace_and_driver)
            {
                if *trace.lock().unwrap() != *original_trace {
                    return Err("unpublished Resume checkpoint dispatched new work".into());
                }
                if serde_json::to_value(
                    driver
                        .lock()
                        .unwrap()
                        .execution_world
                        .cognition_economy()
                        .unwrap(),
                )
                .unwrap()
                    != *original_economy
                {
                    return Err("unpublished Resume checkpoint changed economy".into());
                }
            }
            if fs::read(&backup).map_err(|error| error.to_string())? != original_bytes {
                return Err("actual original checkpoint backup changed".into());
            }
            Ok(HostedWriteFailureProof {
                before,
                staged,
                after,
                original_bytes,
            })
        })();
        fs::remove_dir(&target).map_err(|error| error.to_string())?;
        fs::rename(&backup, &target).map_err(|error| error.to_string())?;
        private_write(
            &root.join(format!("{prefix}-retry-release")),
            b"actual checkpoint target restored",
        )?;
        fault
    })
}

pub(super) fn finish_success_write_failure(
    fixture: &Fixture,
    root: &Path,
    output: &std::process::Output,
    worker: thread::JoinHandle<Result<HostedWriteFailureProof, String>>,
    model_count: usize,
    profile: &HostedSuccessWriteFailureProfile,
    matches_operation: impl Fn(&SchedulerOperationV1) -> bool,
) {
    let prefix = profile.prefix;
    let proof = worker.join().expect("actual fault worker must join");
    let canonical = collect_canonical_results(fixture);
    dump_success_artifacts(root, output, &canonical, profile);
    println!("{}", String::from_utf8_lossy(&output.stdout));
    println!("{}", String::from_utf8_lossy(&output.stderr));
    let proof = proof.expect("real atomic-rename failure and filesystem restoration");
    let actual_failure = root.join(format!("{prefix}-unpublished")).is_file();
    let original_preserved = if profile.include_wait_fields {
        proof.after.is_object() && actual_failure
    } else {
        root.join(format!("{prefix}-original-published")).is_file()
    };
    let staged_changed = proof.before != proof.staged;
    if profile.include_wait_fields {
        assert!(
            root.join(format!("{prefix}-original-published")).is_file(),
            "the same retained original must actually publish after repair"
        );
    }
    let snapshots = proof
        .before
        .as_object()
        .expect("actual transaction snapshot");
    println!(
        "{} marker={actual_failure} original_preserved={original_preserved} staged_changed={staged_changed} compared_fields={} original_checkpoint_blake3={} actual_worker_joined=true",
        profile.failure_log_key,
        snapshots.len(),
        blake3::hash(&proof.original_bytes)
    );
    assert!(
        actual_failure && original_preserved && staged_changed,
        "actual unpublished failure must retain the original captured checkpoint and old disk until repair"
    );
    for (snapshot, persisted) in [
        ("proposals", "provider_continuation_proposals"),
        ("pending_wakes", "pending_runtime_wakes"),
        ("resume", "hosted_resume"),
        ("admission", "hosted_admission"),
        ("leases", "provider_cognition_leases"),
        ("completed_queue", "provider_completed_decisions"),
        ("service_pending", "provider_service_pending"),
        ("scheduler_pending", "provider_scheduler_pending"),
        ("active_turns", "provider_active_turns"),
        ("contexts", "provider_contexts"),
        ("retry_contexts", "provider_retry_contexts"),
        ("held_decisions", "provider_held_decisions"),
        ("session_ids", "provider_session_ids"),
        ("context_seq", "provider_context_seq"),
        ("memory", "provider_memory_store"),
    ] {
        assert!(
            snapshots.contains_key(snapshot),
            "missing actual invariant snapshot field {snapshot}"
        );
        assert!(
            proof.after[persisted] == proof.before[snapshot]
                || proof.after[persisted] == proof.staged[snapshot],
            "captured original cannot introduce another identity/value for {snapshot}"
        );
    }
    assert!(
        snapshots.contains_key("restored_original"),
        "missing actual invariant snapshot field restored_original"
    );
    if profile.include_wait_fields {
        for field in ["wait", "restored_resume", "restored_queued_waits"] {
            assert!(
                snapshots.contains_key(field),
                "missing actual invariant snapshot field {field}"
            );
        }
        assert!(
            proof.after["hosted_wait"] == proof.before["wait"]
                || proof.after["hosted_wait"] == proof.staged["wait"],
            "captured original cannot introduce another identity or value for wait"
        );
        let queued = proof.before["restored_queued_waits"]
            .as_object()
            .expect("actual restored queue provenance map");
        for (key, original) in queued {
            let request: oasis7_agent_api::ContinuousAgentRequestContextV1 =
                serde_json::from_value(original["cognition"]["request"]["request_context"].clone())
                    .unwrap();
            request.validate_production_lane().unwrap();
            assert_eq!(*key, request.provider_invocation_key().to_string());
            assert_eq!(
                original["agent_id"].as_str(),
                Some(request.agent_subject.as_str())
            );
            assert!(
                proof.before["completed_queue"]
                    .as_array()
                    .unwrap()
                    .contains(original)
            );
        }
    }
    let matched = canonical
        .iter()
        .filter_map(|value| {
            serde_json::from_value::<wire::CanonicalIntentResultV1>(value.clone()).ok()
        })
        .filter(|result| {
            matches!(
                &result.request.signed_payload,
                WorldServicePayloadV1::Scheduler(signed)
                    if matches_operation(&signed.request.operation)
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        matched.len(),
        1,
        "filesystem retry must retain one actual canonical {}",
        profile.canonical_label
    );
    assert!(matched[0].rejected.is_none());
    let key = correlation::key_digest(&matched[0].request.correlation.key).unwrap();
    let trace = fixture.lookup_digests.lock().unwrap();
    let submits = trace
        .iter()
        .filter(|entry| **entry == format!("submit:{key}"))
        .count();
    let lookups = trace.iter().filter(|entry| *entry == &key).count();
    drop(trace);
    println!(
        "{} correlation_digest={key} submit_count={submits} lookup_count={lookups}",
        profile.identity_log_key
    );
    assert_eq!(submits, 1);
    assert!(lookups > 0);
    assert!(
        output.status.success(),
        "ordinary pipeline must recover after actual filesystem restoration"
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("PRE2_HOSTED_WAIT_RESUME_ACT_PASSED"));
    application_hosted_wait::report(fixture, root, model_count);
}
