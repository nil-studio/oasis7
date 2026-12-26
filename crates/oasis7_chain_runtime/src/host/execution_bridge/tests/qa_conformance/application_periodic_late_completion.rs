//! Actual signed TCP periodic ReadView fault gates fence concurrent cursor advancement
//! and preserve canonical execution authority without mutating world state.
use super::*;

struct GateRelease(std::path::PathBuf);
impl Drop for GateRelease {
    fn drop(&mut self) {
        let _ = fs::write(self.0.join("world-periodic-view-release"), b"release");
    }
}

#[test]
fn real_tcp_periodic_late_completion_fences_concurrent_cursor_and_preserves_canonical_authority() {
    run_periodic_view_gate_case(true, None);
}

#[test]
fn real_tcp_slow_matching_periodic_read_exceeds_default_worker_budget() {
    run_periodic_view_gate_case(
        false,
        Some((Duration::from_secs(5), Duration::from_millis(2_200))),
    );
}

fn run_periodic_view_gate_case(advance_cursor: bool, slow_case: Option<(Duration, Duration)>) {
    let fixture = Fixture::with_controlled_commits(true);
    let original = fixture.delegation();
    fixture.client.submit(original.clone()).unwrap();
    commit_request(
        &mut fixture.driver.lock().unwrap(),
        2,
        Some(original.clone()),
    );
    let original_commit = fixture.committed(&original);
    let baseline = fixture
        .client
        .read_view(fixture.view(Some(original_commit.clone())))
        .unwrap();
    let root = fixture.root.join("late-periodic-gate");
    fs::create_dir(&root).unwrap();
    *fixture.world_gate.root.lock().unwrap() = Some(root.clone());
    fixture.concurrent_dispatch.store(true, Ordering::SeqCst);
    fs::write(root.join("world-concurrent-ready"), b"ready").unwrap();
    fs::write(root.join("world-periodic-view-arm"), b"arm").unwrap();
    if slow_case.is_some() {
        fs::write(root.join("world-periodic-slow-view"), b"slow case").unwrap();
    }
    let release = GateRelease(root.clone());
    let mut worker_config = fixture.client.config().clone();
    if let Some((timeout, _)) = slow_case {
        worker_config.timeout = timeout;
    }
    let worker_client = RemoteWorldServiceClient::new(worker_config).unwrap();
    let lookup_request = LookupIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        key: original.correlation.key.clone(),
    };
    let lookup_payload = original.signed_payload.clone();
    let view_request = fixture.view(Some(original_commit));
    let canonical_before = fixture.driver.lock().unwrap().execution_world.snapshot();
    let worker = thread::spawn(move || {
        let lookup = worker_client
            .lookup(lookup_request, lookup_payload)
            .expect("signed periodic Lookup must succeed");
        let view = worker_client
            .read_view(view_request)
            .expect("signed gated ReadView must succeed");
        let changes = worker_client
            .read_changes(ReadWorldChangesRequest {
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                cursor: baseline.continuation().clone(),
                max_items: 256,
                max_bytes: 1_048_576,
            })
            .expect("signed ReadChanges must succeed");
        (lookup, view, changes)
    });

    let deadline = Instant::now() + Duration::from_secs(1);
    while !root.join("world-periodic-view-started").exists() {
        assert!(
            Instant::now() < deadline,
            "actual signed periodic ReadView never reached gate"
        );
        thread::sleep(Duration::from_millis(2));
    }
    let parsed: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("world-periodic-view-started")).unwrap())
            .unwrap();
    assert_eq!(parsed["signature_verified"], true);
    assert!(parsed["min_commit_position"].as_u64().unwrap() > 0);
    assert!(!root.join("world-periodic-view-release").exists());
    if let Some((_, delay)) = slow_case {
        thread::sleep(delay);
        assert!(!root.join("world-periodic-view-release").exists());
    }
    let concurrent_advanced = if advance_cursor {
        let mut driver = fixture.driver.lock().unwrap();
        let height = driver.state.last_applied_committed_height + 1;
        commit_request(&mut driver, height, None);
        drop(driver);
        Some(fixture.client.read_view(fixture.view(None)).unwrap())
    } else {
        None
    };
    fs::write(root.join("world-periodic-view-release"), b"release").unwrap();
    let (lookup, delayed_view, changes) = worker.join().unwrap();
    drop(release);
    fixture.finish_http_workers().unwrap();

    assert!(matches!(
        lookup.outcome,
        oasis7_client_api::world_service::IntentOutcome::Committed { .. }
    ));
    assert_eq!(
        delayed_view.version().commit.position,
        delayed_view.continuation().commit.position
    );
    assert!(
        delayed_view
            .version()
            .commit
            .satisfies_minimum(&changes.next_cursor.commit)
            .unwrap()
    );
    if let Some(advanced) = concurrent_advanced {
        assert!(
            advanced
                .version()
                .commit
                .satisfies_minimum(&delayed_view.version().commit)
                .unwrap()
        );
    } else {
        assert_eq!(
            fixture.driver.lock().unwrap().execution_world.snapshot(),
            canonical_before,
            "periodic reads may not mutate canonical authority"
        );
    }
}
