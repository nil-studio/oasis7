use super::*;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

// RED contract: one configured byte budget must cover the public submit buffer
// and engine pending map together; the existing count/per-action limits remain
// independent safety checks.
struct ByteBudgetExecutionHook;

fn accepted_action_payload() -> Vec<u8> {
    let payload = serde_cbor::to_vec(&serde_json::json!({"aaaaaaa": "bbbbbb"}))
        .expect("encode accepted legacy runtime action payload");
    assert_eq!(
        payload.len(),
        16,
        "fixture must stay within the 16-byte limit"
    );
    payload
}

impl NodeExecutionHook for ByteBudgetExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("execution-block-{}", context.height),
            execution_state_root: format!("execution-state-{}", context.height),
        })
    }
}

#[test]
fn runtime_public_action_queue_enforces_aggregate_payload_byte_budget() {
    const QUEUE_BYTE_BUDGET: usize = 24;
    const ACTION_BYTES: usize = 16;
    let config = NodeConfig::new(
        "node-public-byte-budget",
        "world-public-byte-budget",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_pending_consensus_actions(8)
    .expect("pending action count")
    .with_max_consensus_action_payload_bytes(ACTION_BYTES)
    .expect("per-action payload limit")
    .with_max_pending_consensus_action_queue_bytes(QUEUE_BYTE_BUDGET)
    .expect("aggregate public+engine byte budget");
    let runtime = NodeRuntime::new(config);
    runtime
        .submit_consensus_action_payload(1, accepted_action_payload())
        .expect("first action should fit aggregate budget");
    let err = runtime
        .submit_consensus_action_payload(2, accepted_action_payload())
        .expect_err("projected public queue bytes must be rejected before exceeding budget");
    assert!(
        err.to_string().contains("byte budget"),
        "unexpected aggregate queue rejection: {err}"
    );
    assert_eq!(
        runtime
            .snapshot()
            .consensus
            .pending_consensus_actions
            .submit_buffer_payload_bytes,
        ACTION_BYTES,
        "rejected action must not be retained in the public queue"
    );
}

#[test]
fn pos_engine_action_queue_enforces_aggregate_payload_byte_budget() {
    const QUEUE_BYTE_BUDGET: usize = 24;
    const ACTION_BYTES: usize = 16;
    let config = NodeConfig::new(
        "node-engine-byte-budget",
        "world-engine-byte-budget",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_engine_pending_consensus_actions(8)
    .expect("engine action count")
    .with_max_consensus_action_payload_bytes(ACTION_BYTES)
    .expect("per-action payload limit")
    .with_max_pending_consensus_action_queue_bytes(QUEUE_BYTE_BUDGET)
    .expect("aggregate public+engine byte budget");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let incoming = (1..=2)
        .map(|action_id| {
            NodeConsensusAction::from_payload(
                action_id,
                config.player_id.clone(),
                vec![action_id as u8; ACTION_BYTES],
            )
            .expect("action")
        })
        .collect();
    let err = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            incoming,
            None,
        )
        .expect_err("projected engine queue bytes must be rejected before exceeding budget");
    assert!(
        err.to_string().contains("byte budget"),
        "unexpected aggregate engine queue rejection: {err}"
    );
}

#[test]
fn runtime_retained_committed_batches_enforce_aggregate_payload_byte_budget() {
    // The retained window must reject/drop before projected raw action payload
    // bytes exceed this budget, while preserving the existing count window.
    const RETAINED_BYTE_BUDGET: usize = 24;
    const ACTION_BYTES: usize = 16;
    let config = NodeConfig::new(
        "node-retained-byte-budget",
        "world-retained-byte-budget",
        NodeRole::Sequencer,
    )
    .expect("config")
    .with_tick_interval(Duration::from_millis(10))
    .expect("tick interval")
    .with_max_engine_pending_consensus_actions(1)
    .expect("engine action count")
    .with_max_consensus_action_payload_bytes(ACTION_BYTES)
    .expect("per-action payload limit")
    .with_max_committed_action_batches(8)
    .expect("retained batch count")
    .with_max_committed_action_batch_bytes(RETAINED_BYTE_BUDGET)
    .expect("aggregate retained batch byte budget");
    let mut runtime = NodeRuntime::new(config).with_execution_hook(ByteBudgetExecutionHook);
    for action_id in 1..=4 {
        runtime
            .submit_consensus_action_payload(action_id, accepted_action_payload())
            .expect("submit action");
    }

    runtime.start().expect("start");
    let deadline = Instant::now() + Duration::from_secs(2);
    while runtime.snapshot().consensus.committed_height < 4 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    runtime.stop().expect("stop");

    let batches = runtime.drain_committed_action_batches();
    let retained_payload_bytes: usize = batches
        .iter()
        .flat_map(|batch| batch.actions.iter())
        .map(|action| action.payload_cbor.len())
        .sum();
    assert!(
        retained_payload_bytes <= RETAINED_BYTE_BUDGET,
        "retained committed payload bytes exceeded budget: bytes={retained_payload_bytes} budget={RETAINED_BYTE_BUDGET}"
    );
}

#[test]
fn pending_proposal_handoff_keeps_aggregate_reservation_until_payload_drop() {
    const ACTION_BYTES: usize = 16;
    const QUEUE_BYTE_BUDGET: usize = ACTION_BYTES;
    let config = NodeConfig::new(
        "node-pending-handoff-byte-budget",
        "world-pending-handoff-byte-budget",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_engine_pending_consensus_actions(8)
    .expect("engine action count")
    .with_max_consensus_action_payload_bytes(ACTION_BYTES)
    .expect("per-action payload limit")
    .with_max_pending_consensus_action_queue_bytes(QUEUE_BYTE_BUDGET)
    .expect("aggregate byte budget");
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let action =
        NodeConsensusAction::from_payload(1, config.player_id.clone(), accepted_action_payload())
            .expect("action");
    merge_pending_consensus_actions_with_budget(
        &mut engine.pending_consensus_actions,
        crate::consensus_support::QueuedMergeInput {
            actions: vec![action.clone()],
            index_fee: None,
        },
        engine.max_pending_consensus_actions,
        engine.pending_consensus_action_queue_bytes.as_ref(),
        engine.max_pending_consensus_action_queue_bytes,
        false,
        &engine.action_merge_memory,
    )
    .expect("initial action reservation");

    let committed_actions = engine
        .drain_proposable_consensus_actions(1)
        .expect("proposal handoff");
    assert_eq!(committed_actions, vec![action.clone()]);
    engine.pending = Some(PendingProposal {
        height: 1,
        slot: 0,
        epoch: 0,
        opened_at_ms: 1,
        proposer_id: config.node_id.clone(),
        block_hash: "pending-byte-budget-block".to_string(),
        action_root: compute_consensus_action_root(&committed_actions).expect("action root"),
        committed_actions,
        attestations: BTreeMap::new(),
        approved_stake: 0,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    });

    let next =
        NodeConsensusAction::from_payload(2, config.player_id.clone(), accepted_action_payload())
            .expect("next action");
    let err = merge_pending_consensus_actions_with_budget(
        &mut engine.pending_consensus_actions,
        crate::consensus_support::QueuedMergeInput {
            actions: vec![next],
            index_fee: None,
        },
        engine.max_pending_consensus_actions,
        engine.pending_consensus_action_queue_bytes.as_ref(),
        engine.max_pending_consensus_action_queue_bytes,
        false,
        &engine.action_merge_memory,
    )
    .expect_err("pending proposal payload must remain charged until dropped");
    assert!(
        err.to_string().contains("byte budget"),
        "unexpected handoff rejection: {err}"
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        ACTION_BYTES,
        "proposal handoff must retain the aggregate reservation"
    );
}

#[test]
fn pending_merge_keeps_first_original_allocation_and_refunds_duplicate() {
    let first =
        NodeConsensusAction::from_payload(1, "player".to_string(), vec![0x11; 16]).expect("first");
    let duplicate = first.clone();
    let payload = first.payload_cbor.as_ptr();
    let hash = first.payload_hash.as_ptr();
    let player = first.submitter_player_id.as_ptr();
    let mut pending = BTreeMap::new();
    let queue_bytes = AtomicUsize::new(32);
    merge_pending_consensus_actions_with_budget(
        &mut pending,
        crate::consensus_support::QueuedMergeInput {
            actions: vec![first, duplicate],
            index_fee: None,
        },
        8,
        &queue_bytes,
        32,
        true,
        &oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap(),
    )
    .expect("deduplicated merge");
    let retained = &pending[&1];
    assert_eq!(pending.len(), 1);
    assert_eq!(retained.payload_cbor.as_ptr(), payload);
    assert_eq!(retained.payload_hash.as_ptr(), hash);
    assert_eq!(retained.submitter_player_id.as_ptr(), player);
    assert_eq!(queue_bytes.load(Ordering::Acquire), 16);
}

#[test]
fn pending_merge_conflict_rolls_back_map_and_reservation_atomically() {
    const ACTION_BYTES: usize = 16;
    let config = NodeConfig::new(
        "node-atomic-merge-byte-budget",
        "world-atomic-merge-byte-budget",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_engine_pending_consensus_actions(8)
    .expect("engine action count")
    .with_max_consensus_action_payload_bytes(ACTION_BYTES)
    .expect("per-action payload limit");
    let mut pending = BTreeMap::new();
    let existing =
        NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![0x11; ACTION_BYTES])
            .expect("existing action");
    pending.insert(existing.action_id, existing.clone());
    let queue_bytes = AtomicUsize::new(ACTION_BYTES);
    let new_action =
        NodeConsensusAction::from_payload(2, config.player_id.clone(), vec![0x22; ACTION_BYTES])
            .expect("new action");
    let conflicting =
        NodeConsensusAction::from_payload(1, config.player_id, vec![0x33; ACTION_BYTES])
            .expect("conflicting action");

    let err = merge_pending_consensus_actions_with_budget(
        &mut pending,
        crate::consensus_support::QueuedMergeInput {
            actions: vec![new_action, conflicting],
            index_fee: None,
        },
        8,
        &queue_bytes,
        ACTION_BYTES * 3,
        false,
        &oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap(),
    )
    .expect_err("conflicting merge must fail");
    assert!(
        err.to_string().contains("conflicting consensus action"),
        "unexpected conflict error: {err}"
    );
    assert_eq!(
        pending,
        BTreeMap::from([(existing.action_id, existing)]),
        "failed merge must not leave a partially inserted action"
    );
    assert_eq!(
        queue_bytes.load(Ordering::Acquire),
        ACTION_BYTES,
        "failed merge must restore the pre-merge reservation"
    );
}

#[test]
fn incoming_reserved_validation_failure_releases_reserved_bytes() {
    const ACTION_BYTES: usize = 16;
    let config = NodeConfig::new(
        "node-validation-reservation-byte-budget",
        "world-validation-reservation-byte-budget",
        NodeRole::Observer,
    )
    .expect("config");
    let mut malformed =
        NodeConsensusAction::from_payload(1, config.player_id, vec![0x44; ACTION_BYTES])
            .expect("action");
    malformed.payload_hash = "tampered-payload-hash".to_string();
    let mut pending = BTreeMap::new();
    let queue_bytes = AtomicUsize::new(ACTION_BYTES);

    let err = merge_pending_consensus_actions_with_budget(
        &mut pending,
        crate::consensus_support::QueuedMergeInput {
            actions: vec![malformed],
            index_fee: None,
        },
        8,
        &queue_bytes,
        ACTION_BYTES * 2,
        true,
        &oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap(),
    )
    .expect_err("malformed pre-reserved action must fail validation");
    assert!(
        err.to_string().contains("payload hash mismatch"),
        "unexpected validation error: {err}"
    );
    assert_eq!(
        queue_bytes.load(Ordering::Acquire),
        0,
        "validation failure must release incoming_already_reserved bytes"
    );
    assert!(
        pending.is_empty(),
        "invalid action must not enter pending map"
    );
}

#[test]
fn incoming_reserved_byte_budget_failure_releases_reserved_bytes() {
    const ACTION_BYTES: usize = 16;
    let config = NodeConfig::new(
        "node-byte-budget-reservation-failure",
        "world-byte-budget-reservation-failure",
        NodeRole::Observer,
    )
    .expect("config");
    let action = NodeConsensusAction::from_payload(1, config.player_id, vec![0x55; ACTION_BYTES])
        .expect("action");
    let mut pending = BTreeMap::new();
    let queue_bytes = AtomicUsize::new(ACTION_BYTES);

    let err = merge_pending_consensus_actions_with_budget(
        &mut pending,
        crate::consensus_support::QueuedMergeInput {
            actions: vec![action],
            index_fee: None,
        },
        8,
        &queue_bytes,
        ACTION_BYTES / 2,
        true,
        &oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap(),
    )
    .expect_err("invalid pre-reserved byte budget must fail closed");
    assert!(
        err.to_string().contains("reservation invalid"),
        "unexpected reservation error: {err}"
    );
    assert_eq!(
        queue_bytes.load(Ordering::Acquire),
        0,
        "byte-budget failure must release incoming_already_reserved bytes"
    );
    assert!(
        pending.is_empty(),
        "failed reservation must not mutate pending map"
    );
}

fn proposal_budget_config(world_id: &str, queue_bytes: usize) -> NodeConfig {
    NodeConfig::new("node-a", world_id, NodeRole::Observer)
        .expect("config")
        .with_pos_validators(vec![
            PosValidator {
                validator_id: "node-a".to_string(),
                stake: 60,
            },
            PosValidator {
                validator_id: "node-b".to_string(),
                stake: 40,
            },
        ])
        .expect("validators")
        .with_max_consensus_action_payload_bytes(16)
        .expect("per-action payload limit")
        .with_max_pending_consensus_action_queue_bytes(queue_bytes)
        .expect("aggregate byte budget")
}

fn proposal_action(
    config: &NodeConfig,
    action_id: u64,
    payload_bytes: usize,
) -> NodeConsensusAction {
    NodeConsensusAction::from_payload(
        action_id,
        config.player_id.clone(),
        vec![action_id as u8; payload_bytes],
    )
    .expect("proposal action")
}

fn gossip_proposal(
    config: &NodeConfig,
    proposer_id: &str,
    height: u64,
    block_hash: &str,
    actions: Vec<NodeConsensusAction>,
) -> GossipProposalMessage {
    GossipProposalMessage {
        version: 1,
        world_id: config.world_id.clone(),
        node_id: proposer_id.to_string(),
        player_id: proposer_id.to_string(),
        proposer_id: proposer_id.to_string(),
        height,
        slot: 0,
        epoch: 0,
        block_hash: block_hash.to_string(),
        action_root: compute_consensus_action_root(&actions).expect("proposal action root"),
        actions,
        proposed_at_ms: 1_000,
        public_key_hex: None,
        signature_hex: None,
    }
}

fn pending_proposal(
    _config: &NodeConfig,
    proposer_id: &str,
    height: u64,
    block_hash: &str,
    actions: Vec<NodeConsensusAction>,
) -> PendingProposal {
    PendingProposal {
        height,
        slot: 0,
        epoch: 0,
        opened_at_ms: 1_000,
        proposer_id: proposer_id.to_string(),
        block_hash: block_hash.to_string(),
        action_root: compute_consensus_action_root(&actions).expect("pending action root"),
        committed_actions: actions,
        attestations: BTreeMap::new(),
        approved_stake: 0,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    }
}

#[test]
fn inbound_proposal_budget_failure_rejects_without_pending_or_reservation_mutation() {
    let config = proposal_budget_config("world-inbound-proposal-budget", 16);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let message = gossip_proposal(
        &config,
        "node-a",
        1,
        "inbound-over-budget",
        vec![
            proposal_action(&config, 1, 16),
            proposal_action(&config, 2, 16),
        ],
    );

    let _ = engine.ingest_proposal_message(&config.world_id, &message, 0);

    assert!(
        engine.pending.is_none(),
        "over-budget inbound proposal must not become pending"
    );
    assert_eq!(engine.next_height, 1, "rejection must not advance height");
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0,
        "rejection must not reserve inbound proposal bytes"
    );
}

#[test]
fn higher_inbound_proposal_transfers_exact_pending_reservation() {
    let config = proposal_budget_config("world-higher-proposal-transfer", 32);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let old_actions = vec![proposal_action(&config, 1, 16)];
    reserve_action_payload_bytes(
        &engine.pending_consensus_action_queue_bytes,
        engine.max_pending_consensus_action_queue_bytes,
        16,
    )
    .expect("old pending reservation");
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        1,
        "old-pending",
        old_actions,
    ));
    let replacement = gossip_proposal(
        &config,
        "node-b",
        2,
        "higher-pending",
        vec![
            proposal_action(&config, 2, 16),
            proposal_action(&config, 3, 16),
        ],
    );

    let _ = engine.ingest_proposal_message(&config.world_id, &replacement, 0);

    assert_eq!(
        engine
            .pending
            .as_ref()
            .map(|pending| pending.block_hash.as_str()),
        Some("higher-pending"),
        "valid higher proposal should replace the old proposal"
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        32,
        "replacement must release old bytes and reserve the new proposal exactly"
    );
}

#[test]
fn over_budget_higher_proposal_preserves_old_pending_and_reservation() {
    let config = proposal_budget_config("world-higher-proposal-reject", 32);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let old_actions = vec![proposal_action(&config, 1, 16)];
    reserve_action_payload_bytes(
        &engine.pending_consensus_action_queue_bytes,
        engine.max_pending_consensus_action_queue_bytes,
        16,
    )
    .expect("old pending reservation");
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        1,
        "old-pending",
        old_actions,
    ));
    let replacement = gossip_proposal(
        &config,
        "node-b",
        2,
        "over-budget-higher-pending",
        vec![
            proposal_action(&config, 2, 16),
            proposal_action(&config, 3, 16),
            proposal_action(&config, 4, 16),
        ],
    );

    let _ = engine.ingest_proposal_message(&config.world_id, &replacement, 0);

    assert_eq!(
        engine
            .pending
            .as_ref()
            .map(|pending| pending.block_hash.as_str()),
        Some("old-pending"),
        "failed replacement must preserve the old proposal"
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        16,
        "failed replacement must preserve the old reservation"
    );
}

#[test]
fn committed_decision_cannot_release_unowned_pending_bytes() {
    let config = proposal_budget_config("world-commit-owned-reservation", 64);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let pending_actions = vec![proposal_action(&config, 1, 8)];
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        1,
        "pending-unowned",
        pending_actions.clone(),
    ));
    // Simulate unrelated public/engine ownership. The pending proposal has no
    // reservation in this fixture; commit must not subtract these bytes.
    engine
        .pending_consensus_action_queue_bytes
        .store(16, Ordering::Release);
    let decision = PosDecision {
        height: 1,
        slot: 0,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Committed,
        block_hash: "pending-unowned".to_string(),
        action_root: compute_consensus_action_root(&pending_actions).expect("action root"),
        committed_actions: pending_actions,
        approved_stake: 100,
        rejected_stake: 0,
        required_stake: 67,
        total_stake: 100,
    };

    engine.apply_decision(&decision).expect("commit decision");
    engine
        .apply_decision(&decision)
        .expect("repeated commit decision is idempotent");

    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        16,
        "commit must release only an owned pending reservation"
    );
}

#[test]
fn synced_replication_clear_releases_owned_pending_reservation() {
    let config = proposal_budget_config("world-sync-clear-reservation", 32);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let actions = vec![proposal_action(&config, 1, 16)];
    reserve_action_payload_bytes(
        &engine.pending_consensus_action_queue_bytes,
        engine.max_pending_consensus_action_queue_bytes,
        16,
    )
    .expect("pending reservation");
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        1,
        "sync-clear-pending",
        actions,
    ));

    engine
        .record_synced_replication_height(1, "sync-boundary".to_string(), 2_000)
        .expect("record synced height");

    assert!(engine.pending.is_none(), "sync must clear pending proposal");
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0,
        "sync clear must release the owned reservation"
    );
}

#[test]
fn rollback_clear_releases_owned_pending_reservation() {
    let config = proposal_budget_config("world-rollback-clear-reservation", 32);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let actions = vec![proposal_action(&config, 1, 16)];
    reserve_action_payload_bytes(
        &engine.pending_consensus_action_queue_bytes,
        engine.max_pending_consensus_action_queue_bytes,
        16,
    )
    .expect("pending reservation");
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        2,
        "rollback-clear-pending",
        actions,
    ));

    engine
        .rollback_to_replicated_commit_boundary(
            1,
            "rollback-boundary".to_string(),
            2_000,
            None,
            None,
        )
        .expect("rollback boundary");

    assert!(
        engine.pending.is_none(),
        "rollback must clear pending proposal"
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0,
        "rollback clear must release the owned reservation"
    );
}

#[test]
fn restore_state_clear_releases_owned_pending_reservation() {
    let config = proposal_budget_config("world-restore-clear-reservation", 32);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let actions = vec![proposal_action(&config, 1, 16)];
    reserve_action_payload_bytes(
        &engine.pending_consensus_action_queue_bytes,
        engine.max_pending_consensus_action_queue_bytes,
        16,
    )
    .expect("pending reservation");
    engine.pending = Some(pending_proposal(
        &config,
        "node-a",
        1,
        "restore-clear-pending",
        actions,
    ));
    let snapshot = engine.export_state_snapshot();

    engine
        .restore_state_snapshot(snapshot, None)
        .expect("restore state snapshot");

    assert!(
        engine.pending.is_none(),
        "restore must clear pending proposal"
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0,
        "restore clear must release the owned reservation"
    );
}

#[test]
fn rejected_proposal_requeue_keeps_owned_reservation_on_conflict() {
    let config = proposal_budget_config("world-requeue-owned-reservation", 48);
    let mut engine = PosNodeEngine::new(&config).expect("engine");
    let original = proposal_action(&config, 1, 16);
    let pointer = original.payload_cbor.as_ptr();
    let conflicting =
        NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![0xff; 16]).unwrap();
    let decision = PosDecision {
        height: 1,
        slot: 0,
        epoch: 0,
        proposer_id: config.node_id.clone(),
        status: PosConsensusStatus::Rejected,
        block_hash: "rejected".into(),
        action_root: compute_consensus_action_root(std::slice::from_ref(&original)).unwrap(),
        committed_actions: vec![original.clone()],
        approved_stake: 0,
        rejected_stake: 100,
        required_stake: 67,
        total_stake: 100,
    };
    engine.pending = Some(pending_proposal(
        &config,
        &config.node_id,
        1,
        "rejected",
        vec![original],
    ));
    engine.pending_consensus_actions.insert(1, conflicting);
    engine.set_pending_action_reservation(16);
    // Proposal, engine queue, and an independently occupied external slot.
    engine
        .pending_consensus_action_queue_bytes
        .store(48, Ordering::Release);
    let err = engine.apply_decision(&decision).unwrap_err();
    assert!(err.to_string().contains("conflicting consensus action"));
    assert_eq!(engine.pending_action_reservation_bytes(), 16);
    assert_eq!(
        engine.pending.as_ref().unwrap().committed_actions[0]
            .payload_cbor
            .as_ptr(),
        pointer
    );
    assert_eq!(engine.pending_consensus_actions.len(), 1);
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        48
    );
    // Release only the unrelated conflicting queue entry and retry.
    engine.pending_consensus_actions.remove(&1).unwrap();
    release_action_payload_bytes(&engine.pending_consensus_action_queue_bytes, 16);
    engine.apply_decision(&decision).unwrap();
    assert!(engine.pending.is_none());
    assert_eq!(engine.pending_action_reservation_bytes(), 0);
    assert_eq!(
        engine.pending_consensus_actions[&1],
        decision.committed_actions[0]
    );
    assert_eq!(
        engine.pending_consensus_actions[&1].payload_cbor.as_ptr(),
        pointer,
        "successful requeue moves the original allocation"
    );
    let bytes = &engine.pending_consensus_action_queue_bytes;
    assert_eq!(bytes.load(Ordering::Acquire), 32);

    use oasis7_consensus::node_pos::decision_from_proposal;
    let h = engine.next_height;
    let proposal = pending_proposal(&config, "node-a", h, "next", vec![]);
    let next = decision_from_proposal(&proposal, 67, 100);
    engine.pending = Some(proposal);
    let idle = engine.refresh_pending_votes(next, 20).unwrap();
    assert_eq!(idle.height, engine.committed_height);
    assert_eq!(engine.pending.as_ref().unwrap().height, 2);
}

#[test]
fn pos_merge_index_uses_shared_pool_and_preserves_reservation_contract() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};

    let action = NodeConsensusAction::from_payload(1, "player", vec![1; 16]).unwrap();
    let index_bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(1).unwrap();
    let pool = MemoryBudget::new(index_bytes, 0).unwrap();
    let occupied = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let mut pending = BTreeMap::new();
    let counter = AtomicUsize::new(32);

    // The unrelated reservation (16 bytes) survives a refused ordinary merge.
    assert!(
        merge_pending_consensus_actions_with_budget(
            &mut pending,
            crate::consensus_support::QueuedMergeInput {
                actions: vec![action.clone()],
                index_fee: None,
            },
            8,
            &counter,
            64,
            true,
            &pool,
        )
        .is_err()
    );
    assert!(pending.is_empty());
    assert_eq!(counter.load(Ordering::Acquire), 16);
    assert_eq!(pool.used(), 1);

    // A rejected proposal still owns its original reservation and bytes.
    counter.store(32, Ordering::Release);
    let mut rejected = vec![action];
    let pointer = rejected[0].payload_cbor.as_ptr();
    assert!(
        crate::consensus_support::merge_rejected_consensus_actions_with_budget(
            &mut pending,
            &mut rejected,
            8,
            &counter,
            64,
            true,
            &pool,
        )
        .is_err()
    );
    assert!(pending.is_empty());
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(rejected[0].payload_cbor.as_ptr(), pointer);
    assert_eq!(pool.used(), 1);

    drop(occupied);
    crate::consensus_support::merge_rejected_consensus_actions_with_budget(
        &mut pending,
        &mut rejected,
        8,
        &counter,
        64,
        true,
        &pool,
    )
    .unwrap();
    assert!(rejected.is_empty());
    assert_eq!(pending[&1].payload_cbor.as_ptr(), pointer);
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(pool.used(), 0);
}

#[test]
fn pos_merge_scratch_shortage_keeps_public_queue_until_admitted() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};

    let original = NodeConsensusAction::from_payload(1, "player", vec![1; 16]).unwrap();
    let pointer = original.payload_cbor.as_ptr();
    let mut public = vec![original];
    let mut pending = BTreeMap::new();
    let counter = AtomicUsize::new(16);
    let bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(1).unwrap();
    let pool = MemoryBudget::new(bytes, 0).unwrap();
    let occupied = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let refused =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert!(refused.actions.is_empty());
    assert!(refused.index_fee.is_none());
    assert_eq!(public[0].payload_cbor.as_ptr(), pointer);
    assert_eq!(counter.load(Ordering::Acquire), 16);
    assert_eq!(pool.used(), 1);
    drop(occupied);

    let admitted =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert!(public.is_empty());
    assert_eq!(pool.used(), bytes);
    assert_eq!(admitted.actions[0].payload_cbor.as_ptr(), pointer);
    merge_pending_consensus_actions_with_budget(
        &mut pending,
        admitted,
        8,
        &counter,
        64,
        true,
        &pool,
    )
    .unwrap();
    assert_eq!(pending[&1].payload_cbor.as_ptr(), pointer);
    assert_eq!(counter.load(Ordering::Acquire), 16);
    assert_eq!(pool.used(), 0);
}

#[test]
fn pos_partial_dequeue_admits_batch_backing_before_moving_originals() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};

    let first = NodeConsensusAction::from_payload(1, "player", vec![1; 16]).unwrap();
    let second = NodeConsensusAction::from_payload(2, "player", vec![2; 16]).unwrap();
    let first_ptr = first.payload_cbor.as_ptr();
    let second_ptr = second.payload_cbor.as_ptr();
    let mut public = vec![first, second];
    let mut pending = BTreeMap::new();
    let counter = AtomicUsize::new(32);
    let bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(1).unwrap()
        + std::mem::size_of::<NodeConsensusAction>();
    let pool = MemoryBudget::new(bytes, 0).unwrap();
    let occupied = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let refused =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert!(refused.actions.is_empty());
    assert!(refused.index_fee.is_none());
    assert_eq!(public.len(), 2);
    assert_eq!(public[0].payload_cbor.as_ptr(), first_ptr);
    assert_eq!(public[1].payload_cbor.as_ptr(), second_ptr);
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(pool.used(), 1);
    drop(occupied);

    let admitted =
        crate::consensus_support::dequeue_pending_consensus_actions(&mut public, 1, &pool);
    assert_eq!(public.len(), 1);
    assert_eq!(public[0].payload_cbor.as_ptr(), second_ptr);
    assert_eq!(admitted.actions.capacity(), 1);
    assert_eq!(admitted.actions[0].payload_cbor.as_ptr(), first_ptr);
    assert_eq!(pool.used(), bytes);
    merge_pending_consensus_actions_with_budget(
        &mut pending,
        admitted,
        8,
        &counter,
        64,
        true,
        &pool,
    )
    .unwrap();
    assert_eq!(pending[&1].payload_cbor.as_ptr(), first_ptr);
    assert_eq!(counter.load(Ordering::Acquire), 32);
    assert_eq!(pool.used(), 0);
}

#[test]
fn pos_worker_preserves_public_original_when_hook_lock_fails() {
    let config = NodeConfig::new("node-hook-poison", "world-hook-poison", NodeRole::Observer)
        .unwrap()
        .with_tick_interval(Duration::from_millis(10))
        .unwrap();
    let mut runtime = NodeRuntime::new(config).with_execution_hook(ByteBudgetExecutionHook);
    runtime.start().unwrap();
    let hook = Arc::clone(runtime.execution_hook.as_ref().unwrap());
    let raw = accepted_action_payload();
    let pointer = raw.as_ptr();
    let used = runtime.memory_budget.used();
    let poison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = hook.lock().unwrap();
        // Ordinary legacy ingress does not require governance hook preflight.
        runtime.submit_consensus_action_payload(1, raw).unwrap();
        panic!("poison execution hook after accepting the action");
    }));
    assert!(poison.is_err());
    assert!(hook.is_poisoned());

    let deadline = Instant::now() + Duration::from_secs(3);
    while !runtime
        .snapshot()
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("execution hook lock poisoned"))
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        runtime
            .snapshot()
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("execution hook lock poisoned"))
    );
    {
        let pending = runtime.pending_consensus_actions.lock().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].payload_cbor.as_ptr(), pointer);
    }
    assert_eq!(
        runtime
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        16
    );
    assert_eq!(runtime.memory_budget.used(), used);
    hook.clear_poison();
    runtime.stop().unwrap();
}

#[test]
fn pos_proposal_selection_reuses_validated_input_height_and_original() {
    use oasis7_consensus::replicated_execution_input::NodeReplicatedExecutionInputV1;

    let config = NodeConfig::new(
        "node-input-height",
        "world-input-height",
        NodeRole::Observer,
    )
    .unwrap();
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let input = NodeConsensusAction::from_payload(
        REPLICATED_EXECUTION_INPUT_ACTION_ID,
        REPLICATED_EXECUTION_INPUT_SUBMITTER,
        NodeReplicatedExecutionInputV1::new("fixture", 4, vec![1, 2, 3])
            .encode()
            .unwrap(),
    )
    .unwrap();
    let pointer = input.payload_cbor.as_ptr();
    let bytes = input.payload_cbor.len();
    engine
        .pending_consensus_action_queue_bytes
        .store(bytes, Ordering::Release);
    engine
        .pending_consensus_actions
        .insert(input.action_id, input);
    engine.next_height = 3;
    assert!(
        engine
            .drain_proposable_consensus_actions(1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        engine.pending_consensus_actions[&REPLICATED_EXECUTION_INPUT_ACTION_ID]
            .payload_cbor
            .as_ptr(),
        pointer
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        bytes
    );
    engine.next_height = 4;
    let selected = engine.drain_proposable_consensus_actions(1).unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].payload_cbor.as_ptr(), pointer);
    assert!(engine.pending_consensus_actions.is_empty());
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        bytes
    );
    let input = selected.into_iter().next().unwrap();
    engine
        .pending_consensus_actions
        .insert(input.action_id, input);
    engine.next_height = 5;
    assert!(
        engine
            .drain_proposable_consensus_actions(1)
            .unwrap()
            .is_empty()
    );
    assert!(engine.pending_consensus_actions.is_empty());
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0
    );
}

#[test]
fn pos_proposal_filter_keeps_order_and_refunds_rejected_batch() {
    let config = NodeConfig::new("node-filter", "world-filter", NodeRole::Observer).unwrap();
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let first = NodeConsensusAction::from_payload(1, "player", accepted_action_payload()).unwrap();
    let last = NodeConsensusAction::from_payload(3, "player", accepted_action_payload()).unwrap();
    let pointers = [first.payload_cbor.as_ptr(), last.payload_cbor.as_ptr()];
    engine.pending_consensus_actions.insert(3, last);
    engine.pending_consensus_actions.insert(1, first);
    engine
        .pending_consensus_action_queue_bytes
        .store(32, Ordering::Release);
    let selected = engine.drain_proposable_consensus_actions(1).unwrap();
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].action_id, 1);
    assert_eq!(selected[1].action_id, 3);
    assert_eq!(selected[0].payload_cbor.as_ptr(), pointers[0]);
    assert_eq!(selected[1].payload_cbor.as_ptr(), pointers[1]);

    for action in selected {
        engine
            .pending_consensus_actions
            .insert(action.action_id, action);
    }
    let malformed = NodeConsensusAction::from_payload(2, "player", vec![0xff]).unwrap();
    engine.pending_consensus_actions.insert(2, malformed);
    engine
        .pending_consensus_action_queue_bytes
        .store(33, Ordering::Release);
    assert!(engine.drain_proposable_consensus_actions(1).is_err());
    assert!(engine.pending_consensus_actions.is_empty());
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        0
    );
}

#[path = "tests_proposal_broadcast.rs"]
mod proposal_broadcast;
