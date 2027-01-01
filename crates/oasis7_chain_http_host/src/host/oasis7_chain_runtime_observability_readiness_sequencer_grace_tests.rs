use super::*;

#[test]
fn public_testnet_sequencer_publication_grace_tracks_lag_episode_not_latest_commit() {
    #[derive(Clone, Copy)]
    enum Expected {
        WarningReady,
        CriticalNotReady,
        PublishedReady,
    }
    fn advance(
        snapshot: &mut NodeSnapshot,
        local_height: u64,
        local_committed_at_ms: i64,
        peer_height: u64,
        peer_committed_at_ms: i64,
        observed_at_ms: i64,
    ) {
        snapshot.consensus.latest_height = local_height;
        snapshot.consensus.committed_height = local_height;
        snapshot.consensus.network_committed_height = local_height;
        snapshot.consensus.replication_persisted_height = local_height;
        snapshot.consensus.last_execution_height = local_height;
        snapshot.consensus.last_committed_at_ms = Some(local_committed_at_ms);
        snapshot.consensus.last_block_hash = Some(format!("block-h{local_height}"));
        snapshot.consensus.last_execution_block_hash = Some(format!("execution-h{local_height}"));
        snapshot.consensus.last_execution_state_root = Some(format!("state-h{local_height}"));
        snapshot.consensus.peer_heads[0].height = peer_height;
        snapshot.consensus.peer_heads[0].block_hash = format!("block-h{peer_height}");
        snapshot.consensus.peer_heads[0].committed_at_ms = peer_committed_at_ms;
        snapshot.consensus.peer_heads[0].observed_at_ms = observed_at_ms;
        snapshot.consensus.peer_heads[0].execution_block_hash =
            Some(format!("execution-h{peer_height}"));
        snapshot.consensus.peer_heads[0].execution_state_root =
            Some(format!("state-h{peer_height}"));
    }
    fn reconcile(
        snapshot: &NodeSnapshot,
        manifest: &LoadedNetworkTierManifest,
        dir: &std::path::Path,
        records_dir: &std::path::Path,
        observed_at_ms: i64,
    ) {
        super::super::publication_lifecycle::reconcile(
            snapshot,
            Some(manifest),
            dir.join("execution-world").as_path(),
            records_dir,
            observed_at_ms,
        )
        .expect("publication lifecycle owner reconciles transition");
    }
    fn check(
        failures: &mut Vec<String>,
        label: &str,
        snapshot: &NodeSnapshot,
        manifest: &LoadedNetworkTierManifest,
        dir: &std::path::Path,
        records_dir: &std::path::Path,
        expected: Expected,
    ) {
        let payload = publication_test_full_payload_from_records(
            snapshot.clone(),
            manifest,
            dir,
            records_dir,
        );
        let has_warning = payload.observability.alerts.iter().any(|alert| {
            alert.code == "sequencer_head_publication_pending" && alert.severity == "warn"
        });
        let has_divergence = payload.observability.alerts.iter().any(|alert| {
            alert.code == "local_chain_ahead_of_network_head" && alert.severity == "critical"
        });
        let matches = match expected {
            Expected::WarningReady => {
                payload.observability.status == "warn"
                    && payload.observability.ready
                    && payload.readiness.status == "ready"
                    && payload.readiness.ready
                    && has_warning
                    && !has_divergence
            }
            Expected::CriticalNotReady => {
                payload.observability.status == "critical"
                    && !payload.observability.ready
                    && payload.readiness.status == "not_ready"
                    && !payload.readiness.ready
                    && !has_warning
                    && has_divergence
            }
            Expected::PublishedReady => {
                payload.observability.ready
                    && payload.readiness.status == "ready"
                    && payload.readiness.ready
                    && !has_warning
                    && !has_divergence
            }
        };
        if !matches {
            failures.push(format!(
                "{label}: local_height={} local_committed_at_ms={:?} peer_height={} peer_committed_at_ms={} observed_at_ms={} observability={{status:{},ready:{},alerts:{:?}}} readiness={{status:{},ready:{},failed_gates:{:?}}}",
                snapshot.consensus.committed_height,
                snapshot.consensus.last_committed_at_ms,
                snapshot.consensus.peer_heads[0].height,
                snapshot.consensus.peer_heads[0].committed_at_ms,
                payload.observed_at_unix_ms,
                payload.observability.status,
                payload.observability.ready,
                payload.observability
                    .alerts
                    .iter()
                    .map(|alert| format!("{}:{}", alert.severity, alert.code))
                    .collect::<Vec<_>>(),
                payload.readiness.status,
                payload.readiness.ready,
                payload.readiness.failed_gates,
            ));
        }
    }

    let manifest = publication_test_manifest("public_testnet", 2);
    let dir = publication_test_temp_dir("persistent-episode");
    let records_dir = dir.join("records");
    fs::create_dir_all(&records_dir).expect("create persistent publication records dir");
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_millis() as i64;
    let episode_started_at_ms = now_ms - 30_001;
    let second_commit_at_ms = now_ms - 15_000;
    let third_commit_at_ms = now_ms;
    let mut snapshot = publication_test_snapshot(NodeRole::Sequencer, 0);
    let mut failures = Vec::new();

    for (height, timestamp_ms) in [
        (100, episode_started_at_ms - 1_000),
        (101, episode_started_at_ms),
        (102, second_commit_at_ms),
        (103, third_commit_at_ms),
    ] {
        publication_test_write_execution_record(
            &records_dir,
            &publication_test_execution_record_at(
                height,
                format!("block-h{height}").as_str(),
                format!("block-h{}", height - 1).as_str(),
                format!("execution-h{height}").as_str(),
                format!("state-h{height}").as_str(),
                timestamp_ms,
            ),
        );
    }
    advance(
        &mut snapshot,
        100,
        episode_started_at_ms - 1_000,
        100,
        episode_started_at_ms - 1_000,
        episode_started_at_ms - 500,
    );
    reconcile(
        &snapshot,
        &manifest,
        &dir,
        &records_dir,
        episode_started_at_ms - 500,
    );
    for (local_height, local_committed_at_ms, peer_height, peer_committed_at_ms) in [
        (
            101,
            episode_started_at_ms,
            100,
            episode_started_at_ms - 1_000,
        ),
        (102, second_commit_at_ms, 101, episode_started_at_ms),
        (103, third_commit_at_ms, 102, second_commit_at_ms),
    ] {
        advance(
            &mut snapshot,
            local_height,
            local_committed_at_ms,
            peer_height,
            peer_committed_at_ms,
            local_committed_at_ms,
        );
        reconcile(
            &snapshot,
            &manifest,
            &dir,
            &records_dir,
            local_committed_at_ms,
        );
    }
    advance(
        &mut snapshot,
        103,
        third_commit_at_ms,
        102,
        second_commit_at_ms,
        i64::MAX,
    );
    check(
        &mut failures,
        "persistent one-block lag exceeds original 30000ms grace despite fresh H103 commit",
        &snapshot,
        &manifest,
        &dir,
        &records_dir,
        Expected::CriticalNotReady,
    );

    let caught_up_at_ms = third_commit_at_ms + 1;
    advance(
        &mut snapshot,
        103,
        third_commit_at_ms,
        103,
        third_commit_at_ms,
        caught_up_at_ms,
    );
    reconcile(&snapshot, &manifest, &dir, &records_dir, caught_up_at_ms);
    check(
        &mut failures,
        "quorum catch-up resolves the first lag episode",
        &snapshot,
        &manifest,
        &dir,
        &records_dir,
        Expected::PublishedReady,
    );

    let new_episode_commit_at_ms = caught_up_at_ms + 1;
    publication_test_write_execution_record(
        &records_dir,
        &publication_test_execution_record_at(
            104,
            "block-h104",
            "block-h103",
            "execution-h104",
            "state-h104",
            new_episode_commit_at_ms,
        ),
    );
    advance(
        &mut snapshot,
        104,
        new_episode_commit_at_ms,
        103,
        third_commit_at_ms,
        new_episode_commit_at_ms,
    );
    reconcile(
        &snapshot,
        &manifest,
        &dir,
        &records_dir,
        new_episode_commit_at_ms,
    );
    check(
        &mut failures,
        "post-catch-up one-block lag starts a genuinely new grace episode",
        &snapshot,
        &manifest,
        &dir,
        &records_dir,
        Expected::WarningReady,
    );

    let retained_timestamps = (101..=104)
        .map(|height| {
            let bytes = fs::read(records_dir.join(format!("{height:020}.json")))
                .expect("read retained chronology record");
            serde_json::from_slice::<serde_json::Value>(&bytes).expect("parse retained record")
                ["timestamp_ms"]
                .as_i64()
                .expect("retained timestamp")
        })
        .collect::<Vec<_>>();
    if retained_timestamps
        != vec![
            episode_started_at_ms,
            second_commit_at_ms,
            third_commit_at_ms,
            new_episode_commit_at_ms,
        ]
        || retained_timestamps[2] - retained_timestamps[0] <= 30_000
    {
        failures.push(format!(
            "retained execution records did not preserve lag/new-episode chronology: {retained_timestamps:?}"
        ));
    }

    fs::remove_dir_all(dir).expect("remove persistent publication test dir");
    assert!(
        failures.is_empty(),
        "sequencer publication episode contract mismatches:\n{}",
        failures.join("\n")
    );
}
#[test]
fn public_testnet_sequencer_publication_warning_requires_retained_direct_parent_proof() {
    let manifest = publication_test_manifest("public_testnet", 2);
    let mut valid_snapshot = publication_test_snapshot(NodeRole::Sequencer, -1);
    valid_snapshot.consensus.last_committed_at_ms = Some(i64::MAX);
    valid_snapshot.consensus.peer_heads[0].committed_at_ms = i64::MAX - 1;
    valid_snapshot.consensus.peer_heads[0].observed_at_ms = i64::MAX - 1;
    let valid_parent = publication_test_execution_record_at(
        100,
        "block-h100",
        "block-h99",
        "execution-h100",
        "state-h100",
        i64::MAX,
    );
    let valid_local = publication_test_execution_record_at(
        101,
        "block-h101",
        "block-h100",
        "execution-h101",
        "state-h101",
        i64::MAX,
    );
    let valid = publication_test_full_payload(
        valid_snapshot.clone(),
        &manifest,
        valid_local.clone(),
        valid_parent.clone(),
    );
    let mut failures = Vec::new();
    let valid_warning = valid.observability.alerts.iter().find(|alert| {
        alert.code == "sequencer_head_publication_pending" && alert.severity == "warn"
    });
    if valid.observability.status != "warn"
        || !valid.observability.ready
        || !valid.readiness.ready
        || !valid.readiness.failed_gates.is_empty()
        || valid_warning.is_none()
        || valid
            .observability
            .alerts
            .iter()
            .any(|alert| alert.code == "local_chain_ahead_of_network_head")
    {
        failures.push(format!(
            "valid retained direct-parent proof was not warning-only ready: observability={{status:{},ready:{},alerts:{:?}}} readiness={{status:{},ready:{},failed_gates:{:?}}}",
            valid.observability.status,
            valid.observability.ready,
            valid
                .observability
                .alerts
                .iter()
                .map(|alert| format!("{}:{}", alert.severity, alert.code))
                .collect::<Vec<_>>(),
            valid.readiness.status,
            valid.readiness.ready,
            valid.readiness.failed_gates,
        ));
    }
    if let Some(warning) = valid_warning {
        for expected_detail in [
            "101",
            "100",
            "block-h101",
            "block-h100",
            "execution-h101",
            "execution-h100",
            "state-h101",
            "state-h100",
        ] {
            if !warning.summary.contains(expected_detail) {
                failures.push(format!(
                    "publication warning omitted binding detail `{expected_detail}`: {}",
                    warning.summary
                ));
            }
        }
    }
    let mut non_parent_local = valid_local.clone();
    non_parent_local["prev_node_block_hash"] =
        serde_json::Value::String("fork-block-h100".to_string());
    let non_parent = publication_test_full_payload(
        valid_snapshot.clone(),
        &manifest,
        non_parent_local,
        valid_parent.clone(),
    );
    if non_parent.observability.status != "critical"
        || non_parent.observability.ready
        || non_parent.readiness.ready
        || non_parent.observability.alerts.iter().any(|alert| {
            alert.code == "sequencer_head_publication_pending" && alert.severity == "warn"
        })
    {
        failures.push(format!(
            "non-parent H-1 was not critical: observability={{status:{},ready:{},alerts:{:?}}}",
            non_parent.observability.status,
            non_parent.observability.ready,
            non_parent
                .observability
                .alerts
                .iter()
                .map(|alert| format!("{}:{}", alert.severity, alert.code))
                .collect::<Vec<_>>(),
        ));
    }
    let mismatched_parent = publication_test_execution_record(
        100,
        "block-h100",
        "block-h99",
        "fork-execution-h100",
        "fork-state-h100",
    );
    let retained_binding_mismatch = publication_test_full_payload(
        valid_snapshot.clone(),
        &manifest,
        valid_local.clone(),
        mismatched_parent,
    );
    if retained_binding_mismatch.observability.status != "critical"
        || retained_binding_mismatch.observability.ready
        || retained_binding_mismatch.readiness.ready
        || retained_binding_mismatch
            .observability
            .alerts
            .iter()
            .any(|alert| {
                alert.code == "sequencer_head_publication_pending" && alert.severity == "warn"
            })
    {
        failures.push(format!(
            "retained H-1 execution/state mismatch was not critical: observability={{status:{},ready:{},alerts:{:?}}}",
            retained_binding_mismatch.observability.status,
            retained_binding_mismatch.observability.ready,
            retained_binding_mismatch
                .observability
                .alerts
                .iter()
                .map(|alert| format!("{}:{}", alert.severity, alert.code))
                .collect::<Vec<_>>(),
        ));
    }
    let mut mismatched_local = valid_local;
    mismatched_local["execution_block_hash"] =
        serde_json::Value::String("execution-from-another-block".to_string());
    let local_binding_mismatch =
        publication_test_full_payload(valid_snapshot, &manifest, mismatched_local, valid_parent);
    if local_binding_mismatch.observability.status != "critical"
        || local_binding_mismatch.observability.ready
        || local_binding_mismatch.readiness.ready
        || local_binding_mismatch
            .observability
            .alerts
            .iter()
            .any(|alert| {
                alert.code == "sequencer_head_publication_pending" && alert.severity == "warn"
            })
    {
        failures.push(format!(
            "local H execution binding mismatch was not critical: observability={{status:{},ready:{},alerts:{:?}}}",
            local_binding_mismatch.observability.status,
            local_binding_mismatch.observability.ready,
            local_binding_mismatch
                .observability
                .alerts
                .iter()
                .map(|alert| format!("{}:{}", alert.severity, alert.code))
                .collect::<Vec<_>>(),
        ));
    }
    assert!(
        failures.is_empty(),
        "sequencer publication ancestry/binding contract mismatches:\n{}",
        failures.join("\n")
    );
}
