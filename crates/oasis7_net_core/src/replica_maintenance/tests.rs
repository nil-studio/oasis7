use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use oasis7_proto::distributed as proto_distributed;

use super::*;
use crate::proto_dht;

#[derive(Clone, Default)]
struct StaticProvidersDht {
    providers_by_hash: Arc<Mutex<HashMap<String, Vec<ProviderRecord>>>>,
    published: Arc<Mutex<Vec<(String, String, String)>>>,
}

impl StaticProvidersDht {
    fn with_providers_by_hash(providers_by_hash: HashMap<String, Vec<ProviderRecord>>) -> Self {
        Self {
            providers_by_hash: Arc::new(Mutex::new(providers_by_hash)),
            published: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn published(&self) -> Vec<(String, String, String)> {
        self.published.lock().expect("lock published").clone()
    }
}

impl proto_dht::DistributedDht<WorldError> for StaticProvidersDht {
    fn publish_provider(
        &self,
        world_id: &str,
        content_hash: &str,
        provider_id: &str,
    ) -> Result<(), WorldError> {
        self.published.lock().expect("lock published").push((
            world_id.to_string(),
            content_hash.to_string(),
            provider_id.to_string(),
        ));

        let mut providers_by_hash = self.providers_by_hash.lock().expect("lock providers");
        let providers = providers_by_hash
            .entry(content_hash.to_string())
            .or_default();
        if providers
            .iter()
            .all(|record| record.provider_id != provider_id)
        {
            providers.push(provider(provider_id, Some(300)));
        }
        Ok(())
    }

    fn get_providers(
        &self,
        _world_id: &str,
        content_hash: &str,
    ) -> Result<Vec<ProviderRecord>, WorldError> {
        Ok(self
            .providers_by_hash
            .lock()
            .expect("lock providers")
            .get(content_hash)
            .cloned()
            .unwrap_or_default())
    }

    fn put_world_head(
        &self,
        _world_id: &str,
        _head: &proto_distributed::WorldHeadAnnounce,
    ) -> Result<(), WorldError> {
        Ok(())
    }

    fn get_world_head(
        &self,
        _world_id: &str,
    ) -> Result<Option<proto_distributed::WorldHeadAnnounce>, WorldError> {
        Ok(None)
    }

    fn put_membership_directory(
        &self,
        _world_id: &str,
        _snapshot: &super::super::distributed_dht::MembershipDirectorySnapshot,
    ) -> Result<(), WorldError> {
        Ok(())
    }

    fn get_membership_directory(
        &self,
        _world_id: &str,
    ) -> Result<Option<super::super::distributed_dht::MembershipDirectorySnapshot>, WorldError>
    {
        Ok(None)
    }

    fn put_peer_record(
        &self,
        _world_id: &str,
        _record: &super::super::distributed_dht::SignedPeerRecord,
    ) -> Result<(), WorldError> {
        Ok(())
    }

    fn get_peer_record(
        &self,
        _world_id: &str,
        _peer_id: &str,
    ) -> Result<Option<super::super::distributed_dht::SignedPeerRecord>, WorldError> {
        Ok(None)
    }
}

#[derive(Clone, Default)]
struct ScriptedTransferExecutor {
    failed_hashes: HashSet<String>,
}

impl ScriptedTransferExecutor {
    fn fail_on_hashes(content_hashes: &[&str]) -> Self {
        Self {
            failed_hashes: content_hashes
                .iter()
                .map(|content_hash| (*content_hash).to_string())
                .collect(),
        }
    }
}

impl ReplicaTransferExecutor for ScriptedTransferExecutor {
    fn execute_transfer(
        &self,
        _world_id: &str,
        task: &ReplicaTransferTask,
    ) -> Result<(), WorldError> {
        if self.failed_hashes.contains(&task.content_hash) {
            return Err(WorldError::NetworkRequestFailed {
                code: proto_distributed::DistributedErrorCode::ErrNotAvailable,
                message: "transfer failed".to_string(),
                retryable: true,
            });
        }
        Ok(())
    }
}

fn provider(provider_id: &str, load_ratio_per_mille: Option<u16>) -> ProviderRecord {
    ProviderRecord {
        provider_id: provider_id.to_string(),
        last_seen_ms: 1_000,
        storage_total_bytes: Some(1_000),
        storage_available_bytes: Some(500),
        uptime_ratio_per_mille: Some(990),
        challenge_pass_ratio_per_mille: Some(980),
        load_ratio_per_mille,
        p50_read_latency_ms: Some(20),
    }
}

fn provider_seen(
    provider_id: &str,
    load_ratio_per_mille: Option<u16>,
    last_seen_ms: i64,
) -> ProviderRecord {
    ProviderRecord {
        last_seen_ms,
        ..provider(provider_id, load_ratio_per_mille)
    }
}

fn map(entries: &[(&str, Vec<ProviderRecord>)]) -> HashMap<String, Vec<ProviderRecord>> {
    let mut out = HashMap::new();
    for (hash, providers) in entries {
        out.insert((*hash).to_string(), providers.clone());
    }
    out
}

#[test]
fn plan_replica_maintenance_creates_repair_tasks_for_under_replicated_blob() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        (
            "hash-a",
            vec![provider("peer-1", Some(300)), provider("peer-2", Some(400))],
        ),
        ("hash-b", vec![provider("peer-1", Some(300))]),
    ]));
    let hashes = vec!["hash-a".to_string(), "hash-b".to_string()];

    let plan = plan_replica_maintenance(
        &dht,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy {
            target_replicas_per_blob: 2,
            max_repairs_per_round: 8,
            max_rebalances_per_round: 0,
            ..ReplicaMaintenancePolicy::default()
        },
    )
    .expect("plan");

    assert!(!plan.repair_tasks.is_empty());
    assert!(
        plan.repair_tasks
            .iter()
            .any(|task| task.content_hash == "hash-b")
    );
    assert!(plan.rebalance_tasks.is_empty());
}

#[test]
fn dedupe_providers_keeps_latest_record_without_reordering_ids() {
    let deduped = dedupe_providers(vec![
        provider_seen("peer-b", Some(300), 100),
        provider_seen("peer-a", Some(300), 400),
        provider_seen("peer-b", Some(300), 500),
        provider_seen("peer-a", Some(300), 200),
    ]);

    assert_eq!(
        deduped
            .iter()
            .map(|record| (record.provider_id.as_str(), record.last_seen_ms))
            .collect::<Vec<_>>(),
        vec![("peer-a", 400), ("peer-b", 500)]
    );
}

#[test]
fn plan_replica_maintenance_keeps_global_repair_candidates_after_occupied_prefix() {
    let occupied = (1..=8)
        .map(|index| provider(&format!("peer-{index:02}"), Some(300)))
        .collect::<Vec<_>>();
    let mut candidate_providers = occupied.clone();
    candidate_providers.push(provider("peer-09", Some(300)));

    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        ("hash-source", candidate_providers),
        ("hash-needs-repair", occupied),
    ]));
    let hashes = vec!["hash-source".to_string(), "hash-needs-repair".to_string()];

    let plan = plan_replica_maintenance(
        &dht,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy {
            target_replicas_per_blob: 9,
            max_repairs_per_round: 8,
            max_rebalances_per_round: 0,
            ..ReplicaMaintenancePolicy::default()
        },
    )
    .expect("plan");

    assert_eq!(
        plan.repair_tasks,
        vec![ReplicaTransferTask {
            kind: ReplicaTransferKind::Repair,
            content_hash: "hash-needs-repair".to_string(),
            source_provider_id: "peer-01".to_string(),
            target_provider_id: "peer-09".to_string(),
        }]
    );
    assert!(plan.warnings.is_empty());
}

#[test]
fn plan_replica_maintenance_creates_rebalance_tasks_for_overloaded_provider() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        (
            "hash-a",
            vec![
                provider("peer-hot", Some(950)),
                provider("peer-cool", Some(200)),
            ],
        ),
        (
            "hash-b",
            vec![
                provider("peer-hot", Some(940)),
                provider("peer-warm", Some(300)),
            ],
        ),
        (
            "hash-c",
            vec![
                provider("peer-hot", Some(930)),
                provider("peer-cool", Some(220)),
            ],
        ),
    ]));
    let hashes = vec![
        "hash-a".to_string(),
        "hash-b".to_string(),
        "hash-c".to_string(),
    ];

    let plan = plan_replica_maintenance(
        &dht,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy {
            target_replicas_per_blob: 2,
            max_repairs_per_round: 0,
            max_rebalances_per_round: 8,
            rebalance_source_load_min_per_mille: 900,
            rebalance_target_load_max_per_mille: 350,
        },
    )
    .expect("plan");

    assert!(plan.repair_tasks.is_empty());
    assert!(!plan.rebalance_tasks.is_empty());
    assert!(
        plan.rebalance_tasks
            .iter()
            .all(|task| task.kind == ReplicaTransferKind::Rebalance)
    );
}

#[test]
fn plan_replica_maintenance_preserves_rebalance_tie_breaks() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        (
            "hash-a",
            vec![
                provider_seen("peer-source-b", Some(950), 2_000),
                provider_seen("peer-source-a", Some(950), 2_000),
            ],
        ),
        (
            "hash-b",
            vec![
                provider_seen("peer-target-b", Some(100), 2_900),
                provider_seen("peer-target-a", Some(100), 3_000),
            ],
        ),
    ]));
    let hashes = vec!["hash-a".to_string(), "hash-b".to_string()];

    let plan = plan_replica_maintenance(
        &dht,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy {
            target_replicas_per_blob: 2,
            max_repairs_per_round: 0,
            max_rebalances_per_round: 8,
            rebalance_source_load_min_per_mille: 900,
            rebalance_target_load_max_per_mille: 150,
        },
    )
    .expect("plan");

    assert_eq!(plan.rebalance_tasks.len(), 1);
    assert_eq!(plan.rebalance_tasks[0].content_hash, "hash-a");
    assert_eq!(plan.rebalance_tasks[0].source_provider_id, "peer-source-a");
    assert_eq!(plan.rebalance_tasks[0].target_provider_id, "peer-target-a");
}

#[test]
fn plan_replica_maintenance_writes_warning_when_no_target_candidate() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[(
        "hash-a",
        vec![provider("peer-only", Some(500))],
    )]));
    let hashes = vec!["hash-a".to_string()];

    let plan = plan_replica_maintenance(
        &dht,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy {
            target_replicas_per_blob: 3,
            max_repairs_per_round: 8,
            max_rebalances_per_round: 0,
            ..ReplicaMaintenancePolicy::default()
        },
    )
    .expect("plan");

    assert!(plan.repair_tasks.is_empty());
    assert!(!plan.warnings.is_empty());
}

#[test]
fn execute_replica_maintenance_plan_publishes_target_provider_on_success() {
    let dht = StaticProvidersDht::default();
    let executor = ScriptedTransferExecutor::default();
    let plan = ReplicaMaintenancePlan {
        repair_tasks: vec![ReplicaTransferTask {
            kind: ReplicaTransferKind::Repair,
            content_hash: "hash-a".to_string(),
            source_provider_id: "peer-1".to_string(),
            target_provider_id: "peer-2".to_string(),
        }],
        ..ReplicaMaintenancePlan::default()
    };

    let report = execute_replica_maintenance_plan(&dht, &executor, "w1", &plan);

    assert_eq!(report.attempted_tasks, 1);
    assert_eq!(report.succeeded_tasks, 1);
    assert!(report.failed_tasks.is_empty());
    assert_eq!(
        dht.published(),
        vec![("w1".to_string(), "hash-a".to_string(), "peer-2".to_string(),)]
    );
}

#[test]
fn execute_replica_maintenance_plan_does_not_publish_on_transfer_failure() {
    let dht = StaticProvidersDht::default();
    let executor = ScriptedTransferExecutor::fail_on_hashes(&["hash-a"]);
    let plan = ReplicaMaintenancePlan {
        repair_tasks: vec![ReplicaTransferTask {
            kind: ReplicaTransferKind::Repair,
            content_hash: "hash-a".to_string(),
            source_provider_id: "peer-1".to_string(),
            target_provider_id: "peer-2".to_string(),
        }],
        ..ReplicaMaintenancePlan::default()
    };

    let report = execute_replica_maintenance_plan(&dht, &executor, "w1", &plan);

    assert_eq!(report.attempted_tasks, 1);
    assert_eq!(report.succeeded_tasks, 0);
    assert_eq!(report.failed_tasks.len(), 1);
    assert!(matches!(
        report.failed_tasks[0].error,
        WorldError::NetworkRequestFailed { .. }
    ));
    assert!(dht.published().is_empty());
}

#[test]
fn run_replica_maintenance_poll_runs_first_round_and_updates_state() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        ("hash-a", vec![provider("peer-1", Some(300))]),
        ("hash-b", vec![provider("peer-2", Some(320))]),
    ]));
    let executor = ScriptedTransferExecutor::default();
    let hashes = vec!["hash-a".to_string(), "hash-b".to_string()];
    let mut state = ReplicaMaintenancePollingState::default();

    let result = run_replica_maintenance_poll(
        &dht,
        &executor,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy {
            target_replicas_per_blob: 2,
            max_repairs_per_round: 8,
            max_rebalances_per_round: 0,
            ..ReplicaMaintenancePolicy::default()
        },
        ReplicaMaintenancePollingPolicy {
            poll_interval_ms: 100,
        },
        &mut state,
        1_000,
    )
    .expect("poll result");

    let round = result.expect("first round should run");
    assert_eq!(round.polled_at_ms, 1_000);
    assert!(round.report.succeeded_tasks >= 1);
    assert_eq!(state.last_polled_at_ms, Some(1_000));
    assert!(!dht.published().is_empty());
}

#[test]
fn run_replica_maintenance_poll_skips_when_interval_not_elapsed() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        ("hash-a", vec![provider("peer-1", Some(300))]),
        ("hash-b", vec![provider("peer-2", Some(320))]),
    ]));
    let executor = ScriptedTransferExecutor::default();
    let hashes = vec!["hash-a".to_string(), "hash-b".to_string()];
    let mut state = ReplicaMaintenancePollingState {
        last_polled_at_ms: Some(1_000),
    };

    let result = run_replica_maintenance_poll(
        &dht,
        &executor,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy::default(),
        ReplicaMaintenancePollingPolicy {
            poll_interval_ms: 100,
        },
        &mut state,
        1_050,
    )
    .expect("poll result");

    assert!(result.is_none());
    assert_eq!(state.last_polled_at_ms, Some(1_000));
    assert!(dht.published().is_empty());
}

#[test]
fn run_replica_maintenance_poll_rejects_non_positive_interval() {
    let dht = StaticProvidersDht::with_providers_by_hash(map(&[
        ("hash-a", vec![provider("peer-1", Some(300))]),
        ("hash-b", vec![provider("peer-2", Some(320))]),
    ]));
    let executor = ScriptedTransferExecutor::default();
    let hashes = vec!["hash-a".to_string(), "hash-b".to_string()];
    let mut state = ReplicaMaintenancePollingState::default();

    let err = run_replica_maintenance_poll(
        &dht,
        &executor,
        "w1",
        &hashes,
        ReplicaMaintenancePolicy::default(),
        ReplicaMaintenancePollingPolicy {
            poll_interval_ms: 0,
        },
        &mut state,
        1_000,
    )
    .expect_err("interval=0 should fail");

    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { .. }
    ));
    assert_eq!(state.last_polled_at_ms, None);
    assert!(dht.published().is_empty());
}
