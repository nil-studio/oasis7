use super::super::driver::NodeRuntimeExecutionDriver;
use super::*;
use oasis7_node::{
    NodeConsensusAction, NodeExecutionCommitContext, NodeExecutionHook,
    compute_consensus_action_root,
};
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
};

pub(super) fn simulator_committed_action(action_id: u64, max_amount: i64) -> NodeConsensusAction {
    let payload =
        encode_consensus_action_payload(&ConsensusActionPayloadEnvelope::from_simulator_action(
            SimulatorAction::HarvestRadiation {
                agent_id: "agent-0".to_string(),
                max_amount,
            },
            ActionSubmitter::System,
        ))
        .expect("encode simulator action");
    NodeConsensusAction::from_payload(action_id, "node-a", payload).expect("consensus action")
}

pub(super) fn replay_context(
    proposer_id: &str,
    node_block_hash: &str,
    committed_actions: Vec<NodeConsensusAction>,
) -> NodeExecutionCommitContext {
    let action_root =
        compute_consensus_action_root(committed_actions.as_slice()).expect("action root");
    NodeExecutionCommitContext {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        proposer_id: proposer_id.to_string(),
        height: 1,
        slot: 0,
        epoch: 0,
        node_block_hash: node_block_hash.to_string(),
        action_root,
        committed_actions,
        committed_at_unix_ms: 1_000,
    }
}

#[test]
fn retained_local_commit_time_recovers_original_and_rejects_conflicts() {
    let dir = temp_dir("retained-local-commit-time");
    let mut driver = NodeRuntimeExecutionDriver::new(
        dir.join("state.json"),
        dir.join("world"),
        dir.join("records"),
        dir.join("store"),
    )
    .expect("driver");
    let original = replay_context(
        "node-a",
        "node-h1",
        vec![
            simulator_committed_action(1, 1),
            simulator_committed_action(2, 2),
        ],
    );
    assert_eq!(
        driver
            .retained_local_commit_time(&original)
            .expect("new decision"),
        None
    );
    driver
        .on_commit(original.clone())
        .expect("durable execution before node acknowledgement");
    drop(driver);
    let mut driver = NodeRuntimeExecutionDriver::new(
        dir.join("state.json"),
        dir.join("world"),
        dir.join("records"),
        dir.join("store"),
    )
    .expect("reopen durable driver");
    let mut retry = original.clone();
    retry.committed_at_unix_ms += 60_000;
    assert_eq!(
        driver
            .retained_local_commit_time(&retry)
            .expect("recover exact decision"),
        Some(original.committed_at_unix_ms)
    );
    assert!(
        driver.on_commit(retry.clone()).is_err(),
        "direct replay still checks timestamp"
    );
    let mut reordered = retry.clone();
    reordered.committed_actions.reverse();
    assert_eq!(
        driver.retained_local_commit_time(&reordered).unwrap(),
        Some(original.committed_at_unix_ms)
    );
    for field in [
        "block",
        "slot",
        "epoch",
        "actions",
        "submitter",
        "hash",
        "id",
    ] {
        let mut conflict = retry.clone();
        match field {
            "block" => conflict.node_block_hash.push_str("-changed"),
            "slot" => conflict.slot += 1,
            "epoch" => conflict.epoch += 1,
            "submitter" => conflict.committed_actions[1]
                .submitter_player_id
                .push_str("-changed"),
            "hash" => conflict.committed_actions[1]
                .payload_hash
                .push_str("-changed"),
            "id" => conflict.committed_actions[1].action_id += 1,
            _ => conflict.committed_actions.clear(),
        }
        assert!(
            driver.retained_local_commit_time(&conflict).is_err(),
            "must reject {field} conflict"
        );
    }
    retry.committed_at_unix_ms = driver.retained_local_commit_time(&retry).unwrap().unwrap();
    driver
        .on_commit(retry)
        .expect("finish original without executing twice");
    let record_path =
        super::super::checkpoint::execution_bridge_record_path(&dir.join("records"), 1);
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
    let mut conflicting =
        super::super::checkpoint::load_execution_bridge_record(&record_path).unwrap();
    conflicting.timestamp_ms = original.committed_at_unix_ms + 1;
    super::super::checkpoint::persist_execution_bridge_record(&dir.join("records"), &conflicting)
        .unwrap();
    let error = driver.retained_local_commit_time(&original).unwrap_err();
    assert!(
        error.contains("authoritative effect committed_at_unix_ms mismatch"),
        "{error}"
    );

    for legacy in [true, false] {
        let mut invalid = record.clone();
        if legacy {
            invalid["schema_version"] = serde_json::json!(2);
        } else {
            invalid["checkpoint_ref"] = serde_json::json!("fixture-checkpoint");
            invalid["proposer_id"] = serde_json::Value::Null;
            invalid["action_root"] = serde_json::Value::Null;
        }
        // Bypass the migration-aware writer to preserve a genuinely old or
        // checkpoint-install record at the recovery read boundary.
        fs::write(&record_path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(driver.retained_local_commit_time(&original).is_err());
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn peer_mismatch_restores_runtime_and_optional_simulator_before_retry() {
    for mixed in [false, true] {
        let dir = temp_dir(if mixed {
            "mixed-rollback"
        } else {
            "runtime-rollback"
        });
        let mut driver = NodeRuntimeExecutionDriver::new(
            dir.join("state.json"),
            dir.join("world"),
            dir.join("records"),
            dir.join("store"),
        )
        .unwrap();
        let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(
            oasis7_runtime::Action::RegisterAgent {
                agent_id: "rollback-agent".into(),
                pos: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
            },
        );
        let payload = encode_consensus_action_payload(&envelope).unwrap();
        let mut actions = vec![NodeConsensusAction::from_payload(1, "node-a", payload).unwrap()];
        if mixed {
            actions.push(simulator_committed_action(2, 1));
        }
        let context = replay_context("node-a", "node-h1", actions);
        let mirror = driver.simulator_mirror.clone();
        let journal = driver.execution_world.journal().clone();
        let state = driver.execution_world.state().clone();
        let err = driver
            .on_commit_with_expected(context.clone(), Some("peer-block"), Some("peer-state"))
            .expect_err("reject mismatched execution");
        assert!(err.contains("peer mismatch at height 1"), "{err}");
        assert_eq!(driver.execution_world.state(), &state);
        assert_eq!(driver.execution_world.journal(), &journal);
        assert_eq!(driver.simulator_mirror, mirror);
        driver.on_commit(context).expect("retry on original parent");
        assert_eq!(
            driver.simulator_mirror.journal().len(),
            mirror.journal().len() + usize::from(mixed)
        );
    }
}
