//! OS-isolated child application harness for ViewerRuntimeLiveServer conformance suites.
use super::*;
use std::process::Command;

#[derive(Clone, Copy)]
struct IsolatedApplicationMode<'a> {
    hosted: bool,
    metadata_probe: bool,
    service_probe: bool,
    admission_mode: &'a str,
}

pub(super) fn run_isolated_application(
    _wake: bool,
    _drift: bool,
    _release: bool,
    hosted: bool,
    metadata_probe: bool,
    service_probe: bool,
) {
    run_isolated_application_mode(
        false,
        false,
        false,
        hosted,
        metadata_probe,
        service_probe,
        "",
    );
}

pub(super) fn run_isolated_application_mode(
    _wake: bool,
    _drift: bool,
    _release: bool,
    hosted: bool,
    metadata_probe: bool,
    service_probe: bool,
    admission_mode: &str,
) {
    let mode = IsolatedApplicationMode {
        hosted,
        metadata_probe,
        service_probe,
        admission_mode,
    };
    let fixture = Fixture::with_controlled_commits(true);
    let app_dir = temp_dir("qa-world-service-application");
    fs::create_dir_all(&app_dir).unwrap();
    fixture.concurrent_dispatch.store(true, Ordering::SeqCst);
    *fixture.world_gate.root.lock().unwrap() = Some(app_dir.clone());
    fs::write(app_dir.join("world-concurrent-ready"), b"ready").unwrap();
    if admission_mode.starts_with("memory-crash") {
        fs::write(app_dir.join("world-settle-arm"), b"arm").unwrap();
    }
    let registration = fixture.delegation();
    fixture.client.submit(registration.clone()).unwrap();
    fixture.commit_request(Some(registration.clone()));
    fixture.committed(&registration);
    fixture
        .controlled_submit_commit
        .store(true, Ordering::SeqCst);
    let admission_submit_baseline = fixture
        .lookup_digests
        .lock()
        .unwrap()
        .iter()
        .filter(|entry| entry.starts_with("submit:"))
        .count();

    let executable = std::env::current_exe().unwrap();
    let denied = fs::canonicalize(&fixture.root).unwrap();
    let profile = format!(
        "(version 1)(allow default)(deny file-read* file-write* (subpath \"{}\"))",
        denied.display()
    );
    let config = fixture.client.config();
    println!(
        "application_artifact_blake3={} mechanism={}",
        blake3::hash(&fs::read(&executable).unwrap()),
        application_sandbox::mechanism()
    );
    println!(
        "application_config_identity={} sandbox_profile_blake3={} isolated_cwd=true",
        serde_json::json!({
            "endpoint": config.endpoint,
            "trusted_service_public_key": config.trusted_service_public_key,
            "world": config.expected_world,
            "scope": config.scope_id,
            "agent_scope": "agent:agent-a",
            "owner_public_key": sign_read_request("owner", (), &config.read_private_key_hex).unwrap().subject_public_key,
            "agent_delegate_public_key": sign_read_request("delegate", (), &hex::encode([8u8; 32])).unwrap().subject_public_key,
            "delegation_generation": 1,
            "decision_source": "provider_backed",
            "provider_backend": "provider_local_mock",
            "execution_lane": "headless_agent",
        }),
        application_sandbox::profile_digest(&executable, &app_dir, &profile)
    );

    let boundary_mode = matches!(
        admission_mode,
        "fresh-metadata" | "fresh-paused" | "fresh-bad-store"
    );
    let metadata_held = matches!(admission_mode, "fresh-metadata" | "fresh-paused");
    if admission_mode == "repeated-turns" {
        fs::write(
            app_dir.join("provider-repeated-turns"),
            b"actual ordinary cadence",
        )
        .unwrap();
    }
    if metadata_held {
        fs::write(
            app_dir.join("provider-gates-deferred"),
            b"preflight separate",
        )
        .unwrap();
    }
    let metadata = hosted.then(|| {
        provider_metadata::MetadataServer::start(
            (metadata_probe || metadata_held).then(|| app_dir.clone()),
            app_dir.clone(),
        )
    });
    let provider_url = metadata
        .as_ref()
        .map(|server| server.endpoint.as_str())
        .unwrap_or(config.endpoint.as_str());

    let probe_path = concat!(module_path!(), "::application_process_probe");
    let probe_name = probe_path.split_once("::").unwrap().1;
    let mut command = application_sandbox::command(&executable, &app_dir, &profile);
    command
        .args(["--exact", probe_name, "--nocapture"])
        .current_dir(&app_dir)
        .env("OASIS7_AGENT_DECISION_SOURCE", "provider_backed")
        .env("OASIS7_AGENT_PROVIDER_BACKEND", "provider_local_mock")
        .env("OASIS7_AGENT_PROVIDER_CONTRACT", "worldsim_provider_v1")
        .env("OASIS7_AGENT_PROVIDER_TRANSPORT", "loopback_http")
        .env("OASIS7_AGENT_PROVIDER_PROFILE", "oasis7_p0_low_freq_npc")
        .env("OASIS7_AGENT_EXECUTION_LANE", "headless_agent")
        .env("OASIS7_AGENT_PROVIDER_URL", provider_url)
        .env_remove("OASIS7_AGENT_PROVIDER_AUTH_TOKEN")
        .env(
            "PRE2_APP_FAIRNESS",
            if mode.service_probe { "1" } else { "0" },
        )
        .env(
            "PRE2_APP_PERIODIC_FAIRNESS",
            if mode.admission_mode == "periodic-fairness" {
                "1"
            } else {
                "0"
            },
        )
        .env("PRE2_APP_ADMISSION", mode.admission_mode)
        .env(
            "PRE2_APP_METADATA",
            if mode.metadata_probe { "1" } else { "0" },
        )
        .env("PRE2_METADATA_DIR", &app_dir)
        .env("PRE2_APP_HOSTED", if mode.hosted { "1" } else { "0" })
        .env("PRE2_APP_ENDPOINT", &config.endpoint)
        .env("PRE2_APP_TRUST", &config.trusted_service_public_key)
        .env(
            "PRE2_APP_WORLD",
            serde_json::to_string(&config.expected_world).unwrap(),
        )
        .env("PRE2_APP_OWNER", &config.read_private_key_hex)
        .env("PRE2_DENIED_NODE_ROOT", &denied);

    let _checkpoint_publication_oracle = matches!(
        admission_mode,
        "checkpoint-fairness" | "checkpoint-scope-fence" | "checkpoint-pause-resume"
    )
    .then(|| {
        loopback_world_service::observe_checkpoint_publication(
            &fixture.lookup_digests,
            app_dir.join("stream-boundary-private-lineage.json"),
        )
    });

    let observer_stop = Arc::new(AtomicBool::new(false));
    let observer = (boundary_mode
        || matches!(
            admission_mode,
            "checkpoint-fairness" | "checkpoint-scope-fence" | "checkpoint-pause-resume"
        ))
    .then(|| {
        application_admission_boundaries::observe_parent(
            &fixture,
            &app_dir,
            metadata.as_ref().unwrap().decision_count.clone(),
            admission_submit_baseline,
            observer_stop.clone(),
        )
    });

    if hosted
        && (metadata_probe
            || matches!(
                admission_mode,
                "fresh-admission" | "fresh-metadata" | "fresh-paused" | "repeated-turns"
            ))
    {
        command
            .env("PRE2_RESUME_REJECTION_RECOVERY_TRACE", "1")
            .env("PRE2_WORLD_COHERENCE_TRACE", "1");
    }
    if admission_mode == "slow-consumer" {
        command.env("RUST_LOG", "debug");
    }

    let mut output = if matches!(
        admission_mode,
        "fresh-admission" | "fresh-metadata" | "repeated-turns"
    ) {
        application_completion::run_child(&mut command, &app_dir)
    } else {
        command.output().unwrap()
    };

    if matches!(
        admission_mode,
        "slow-consumer"
            | "periodic-fairness"
            | "checkpoint-fairness"
            | "checkpoint-scope-fence"
            | "checkpoint-pause-resume"
    ) {
        application_stream_budget_diagnostics::relay(&output);
    }

    if hosted
        && (metadata_probe
            || matches!(
                admission_mode,
                "fresh-admission" | "fresh-metadata" | "fresh-paused" | "repeated-turns"
            ))
    {
        println!(
            "hosted_probe_child_exit={}\nchild_stderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    write_fairness_child_artifacts(service_probe, admission_mode, &output);
    observer_stop.store(true, Ordering::SeqCst);
    if let Some(observer) = observer {
        observer.join().unwrap();
    }

    run_memory_crash_mode(
        &fixture,
        &app_dir,
        &mut command,
        &mut output,
        admission_mode,
    );
    validate_hosted_output_and_cleanup(
        &fixture,
        &app_dir,
        &output,
        metadata.as_ref(),
        mode,
        admission_submit_baseline,
    );
}

fn write_fairness_child_artifacts(
    service_probe: bool,
    admission_mode: &str,
    output: &std::process::Output,
) {
    if service_probe || admission_mode == "periodic-fairness" {
        let artifact = temp_dir(if service_probe {
            "pre2-service-fairness-child"
        } else {
            "pre2-periodic-fairness-child"
        });
        fs::create_dir_all(&artifact).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&artifact, fs::Permissions::from_mode(0o700)).unwrap();
        }
        for (name, bytes) in [
            ("stdout.log", output.stdout.clone()),
            ("stderr.log", output.stderr.clone()),
            ("exit-status.txt", output.status.to_string().into_bytes()),
        ] {
            let path = artifact.join(name);
            super::private_write(&path, &bytes).unwrap();
            println!(
                "fairness_child_artifact={} bytes={} blake3={}",
                path.display(),
                bytes.len(),
                blake3::hash(&bytes)
            );
        }
    }
}

fn run_memory_crash_mode(
    fixture: &Fixture,
    app_dir: &Path,
    command: &mut Command,
    output: &mut std::process::Output,
    admission_mode: &str,
) {
    if admission_mode.starts_with("memory-crash") {
        println!("{}", String::from_utf8_lossy(&output.stdout));
        assert_eq!(
            output.status.code(),
            Some(73),
            "memory crash did not reach real persisted Settle boundary: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(app_dir.join("world-settle-started").exists());
        let _checkpoint = fs::read(app_dir.join("native-memory-lineage.json")).unwrap();
        fs::write(
            app_dir.join("world-settle-crash-exit73-confirmed"),
            b"actual child exit73",
        )
        .unwrap();
        fs::write(app_dir.join("world-settle-release"), b"release").unwrap();
        let settlement: SubmitIntentRequest<WorldServicePayloadV1> =
            serde_json::from_slice(&fs::read(app_dir.join("world-settle-started")).unwrap())
                .unwrap();
        let _settled_commit = fixture.committed(&settlement);
        *output = command
            .env("PRE2_APP_ADMISSION", "memory-recover")
            .output()
            .unwrap();
        application_fairness::validate_canonical_identity(fixture);
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let revision = stdout
                .lines()
                .find_map(|line| line.strip_prefix("native_memory_revision_blake3="))
                .expect("recovered memory revision witness missing")
                .to_string();
            println!("{stdout}");
            *output = command
                .env("PRE2_APP_ADMISSION", "memory-repeat")
                .env("PRE2_EXPECT_MEMORY_REVISION", revision)
                .output()
                .unwrap();
            application_fairness::validate_canonical_identity(fixture);
        }
    }
}

fn validate_hosted_output_and_cleanup(
    fixture: &Fixture,
    app_dir: &Path,
    output: &std::process::Output,
    metadata: Option<&provider_metadata::MetadataServer>,
    mode: IsolatedApplicationMode<'_>,
    admission_submit_baseline: usize,
) {
    let admission_mode = mode.admission_mode;
    if admission_mode == "repeated-turns" {
        println!(
            "repeated_turns_child_exit={}\nchild_stdout:\n{}\nchild_stderr:\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        application_stream_boundaries::validate_repeated_receipts(fixture, app_dir);
    }
    if admission_mode == "fresh-admission" {
        let models = metadata.unwrap().decision_count.load(Ordering::SeqCst);
        let submits = fixture
            .lookup_digests
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.starts_with("submit:"))
            .count()
            - admission_submit_baseline;
        println!(
            "fresh_admission_actual_counts preflight_counter_reset={} model_decisions={models} new_canonical_submits={submits}",
            app_dir.join("fresh-provider-counter-reset").exists()
        );
        if output.status.success() {
            assert!(
                models > 0,
                "ordinary fresh provider must actually be invoked"
            );
            assert!(submits >= 3, "fresh Reserve/Prefix/Act admissions required");
        }
    }
    assert!(
        output.status.success(),
        "hosted application failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let marker = if admission_mode.starts_with("memory-crash") {
        "PRE2_NATIVE_MEMORY_PROCESS_RECOVERY_PASSED"
    } else if admission_mode == "fresh-metadata" {
        "PRE2_FRESH_METADATA_BEFORE_ADMISSION_PASSED"
    } else if admission_mode == "fresh-paused" {
        "PRE2_FRESH_PAUSE_METADATA_NO_ADMISSION_PASSED"
    } else if admission_mode == "fresh-bad-store" {
        "PRE2_FRESH_CHECKPOINT_IO_PRECEDES_ADMISSION_PASSED"
    } else if admission_mode == "fresh-admission" {
        "PRE2_HOSTED_FRESH_ADMISSION_CANONICAL_RECEIPT_PASSED"
    } else if admission_mode == "repeated-turns" {
        "PRE2_HOSTED_REPEATED_TURNS_PASSED"
    } else if admission_mode == "checkpoint-fairness" {
        "PRE2_CHECKPOINT_PUBLICATION_FAIRNESS_PASSED"
    } else if admission_mode == "checkpoint-scope-fence" {
        "PRE2_CHECKPOINT_SCOPE_FENCE_PASSED"
    } else if admission_mode == "checkpoint-pause-resume" {
        "PRE2_CHECKPOINT_PAUSE_RESUME_PASSED"
    } else if admission_mode == "slow-consumer" {
        "PRE2_SLOW_CONSUMER_FAIRNESS_PASSED"
    } else if admission_mode == "periodic-fairness" {
        "PRE2_HOSTED_PERIODIC_VIEW_FAIRNESS_PASSED"
    } else if mode.service_probe {
        "PRE2_HOSTED_SERVICE_IO_RECONNECT_FAIRNESS_PASSED"
    } else if mode.metadata_probe {
        "PRE2_HOSTED_SLOW_METADATA_SECOND_VIEWER_PASSED"
    } else {
        "PRE2_HOSTED_NATIVE_PROVIDER_CANONICAL_RECEIPT_PASSED"
    };
    assert!(
        stdout.contains(marker),
        "hosted child selected no required proof"
    );
    if matches!(admission_mode, "fresh-admission" | "fresh-metadata") {
        let latest = fixture.latest_world();
        application_completion::verify_canonical_completion_in_world(
            &latest,
            &fixture.client,
            app_dir,
        );
    }
    if mode.service_probe {
        application_fairness::validate_canonical_identity(fixture);
    }
    println!("{stdout}");
    fs::remove_dir_all(app_dir).unwrap();
}

#[test]
fn application_process_probe() {
    if std::env::var_os("PRE2_DENIED_NODE_ROOT").is_none() {
        return;
    }
    thread::Builder::new()
        .name("pre2-isolated-application".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(run_child_dispatch)
        .unwrap()
        .join()
        .unwrap();
}

fn run_child_dispatch() {
    let env = |name: &str| std::env::var(name).unwrap();
    let denied = PathBuf::from(env("PRE2_DENIED_NODE_ROOT"));
    let error = fs::read(denied.join("world/world-service-identity.json")).unwrap_err();
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied,
        "node file must exist and be denied by the OS"
    );
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(
            denied
                .join("world/world-service-identity.json")
                .as_os_str()
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(unsafe { libc::truncate(path.as_ptr(), 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().kind(),
            std::io::ErrorKind::PermissionDenied,
            "Node truncate must be denied by the OS"
        );
        println!("PRE2_APPLICATION_OS_TRUNCATE_DENIAL_PROBE_PASSED");
    }
    println!("PRE2_APPLICATION_OS_DENIAL_PROBE_PASSED");
    let client = RemoteWorldServiceClient::new(WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: env("PRE2_APP_ENDPOINT"),
        trusted_service_public_key: env("PRE2_APP_TRUST"),
        expected_world: serde_json::from_str(&env("PRE2_APP_WORLD")).unwrap(),
        scope_id: "public".into(),
        read_private_key_hex: env("PRE2_APP_OWNER"),
        timeout: Duration::from_secs(2),
        max_response_bytes: 1_048_576,
    })
    .unwrap();
    let admission = env("PRE2_APP_ADMISSION");
    if matches!(
        admission.as_str(),
        "fresh-metadata" | "fresh-paused" | "fresh-bad-store"
    ) {
        application_admission_boundaries::verify(&client, &admission);
        return;
    }
    if admission == "fresh-admission" {
        application_fresh::verify_fresh(&client);
        return;
    }
    if matches!(
        admission.as_str(),
        "repeated-turns"
            | "slow-consumer"
            | "checkpoint-fairness"
            | "checkpoint-scope-fence"
            | "checkpoint-pause-resume"
    ) {
        application_stream_boundaries::verify(&client, &admission);
        return;
    }
    if admission.starts_with("memory-") {
        application_memory_recovery::verify_memory_process(&client, &admission);
        return;
    }
    if env("PRE2_APP_PERIODIC_FAIRNESS") == "1" {
        application_fairness::verify_periodic_view_gate(&client);
        return;
    }
    if env("PRE2_APP_FAIRNESS") == "1" {
        application_fairness::verify_service_fairness(&client);
        return;
    }
    if env("PRE2_APP_METADATA") == "1" {
        application_metadata::verify_metadata_responsiveness(&client);
        return;
    }
    if env("PRE2_APP_HOSTED") == "1" {
        application_hosted::verify_hosted(&client);
    }
}
