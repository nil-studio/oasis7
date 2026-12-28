use super::*;

#[test]
fn pending_ticks_keep_action_backing_until_terminal_handoff() {
    let config = NodeConfig::new("node-a", "world-pending-actions", NodeRole::Observer)
        .unwrap()
        .with_pos_validators(vec![
            PosValidator {
                validator_id: "node-a".into(),
                stake: 60,
            },
            PosValidator {
                validator_id: "node-b".into(),
                stake: 40,
            },
        ])
        .unwrap()
        .with_auto_attest_all_validators(false);
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let action =
        NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![7; 1024]).unwrap();
    let backing = action.payload_cbor.as_ptr();
    engine.pending = Some(PendingProposal {
        height: 1,
        slot: 0,
        epoch: 0,
        opened_at_ms: 1,
        proposer_id: config.node_id.clone(),
        block_hash: "pending-block".into(),
        action_root: compute_consensus_action_root(std::slice::from_ref(&action)).unwrap(),
        committed_actions: vec![action],
        attestations: BTreeMap::new(),
        approved_stake: 0,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    });
    for now in [2, 3] {
        let decision = engine.advance_pending_attestations(now).unwrap();
        assert_eq!(decision.status, PosConsensusStatus::Pending);
        assert!(decision.committed_actions.is_empty());
        let proposal = engine.pending.as_ref().unwrap();
        assert_eq!(proposal.committed_actions[0].payload_cbor.as_ptr(), backing);
        assert_eq!(proposal.attestations.len(), 1);
        assert_eq!(decision.approved_stake, 60);
    }
    engine.auto_attest_all_validators = true;
    let decision = engine.advance_pending_attestations(4).unwrap();
    assert_eq!(decision.status, PosConsensusStatus::Committed);
    assert_eq!(
        decision.committed_actions,
        engine.pending.as_ref().unwrap().committed_actions
    );
    assert_ne!(decision.committed_actions[0].payload_cbor.as_ptr(), backing);
}

#[test]
fn pos_engine_apply_rejected_decision_surfaces_requeue_overflow_instead_of_dropping() {
    let config = NodeConfig::new(
        "node-requeue-overflow",
        "world-requeue-overflow",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_engine_pending_consensus_actions(2)
    .expect("engine pending limit");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let queued = NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![1_u8])
        .expect("queued action");
    engine
        .pending_consensus_actions
        .insert(queued.action_id, queued);

    let rejected_a = NodeConsensusAction::from_payload(2, config.player_id.clone(), vec![2_u8])
        .expect("rejected action a");
    let rejected_b = NodeConsensusAction::from_payload(3, config.player_id.clone(), vec![3_u8])
        .expect("rejected action b");
    let action_root = compute_consensus_action_root(&[rejected_a.clone(), rejected_b.clone()])
        .expect("action root");
    let decision = PosDecision {
        height: 7,
        slot: 6,
        epoch: 0,
        proposer_id: "node-a".to_string(),
        status: PosConsensusStatus::Rejected,
        block_hash: "rejected-block".to_string(),
        action_root,
        committed_actions: vec![rejected_a, rejected_b],
        approved_stake: 0,
        rejected_stake: 100,
        required_stake: 67,
        total_stake: 100,
    };

    let err = engine
        .apply_decision(&decision)
        .expect_err("requeue overflow must return an explicit error");
    let reason = err.to_string();
    assert!(
        reason.contains("requeue rejected consensus actions failed"),
        "error should describe requeue failure context: {reason}"
    );
    assert!(
        reason.contains("engine buffer saturated"),
        "error should preserve the saturation reason: {reason}"
    );
    assert_eq!(
        engine.pending_consensus_actions.len(),
        1,
        "existing queued actions should remain intact when requeue fails"
    );
    assert_eq!(
        engine.next_height, 1,
        "engine height should not advance when rejected actions cannot be requeued"
    );
}

#[test]
fn submit_consensus_action_payload_rejects_zero_action_id() {
    let runtime = NodeRuntime::new(
        NodeConfig::new("node-action-id", "world-action-id", NodeRole::Observer).expect("config"),
    );
    let err = runtime
        .submit_consensus_action_payload(0, vec![0_u8])
        .expect_err("zero action id must fail");
    assert!(matches!(err, NodeError::Consensus { .. }));
}

#[test]
fn submit_consensus_action_payload_as_player_rejects_player_mismatch() {
    let runtime = NodeRuntime::new(
        NodeConfig::new("node-action-id", "world-action-id", NodeRole::Observer).expect("config"),
    );
    let err = runtime
        .submit_consensus_action_payload_as_player("other-player", 1, vec![1_u8, 2, 3])
        .expect_err("mismatched player must fail");
    assert!(matches!(err, NodeError::Consensus { .. }));
}

#[test]
fn submit_consensus_action_payload_rejects_payload_over_limit() {
    let config = NodeConfig::new("node-limit", "world-limit", NodeRole::Observer)
        .expect("config")
        .with_max_consensus_action_payload_bytes(4)
        .expect("payload limit");
    let runtime = NodeRuntime::new(config);
    let err = runtime
        .submit_consensus_action_payload(1, vec![1_u8, 2, 3, 4, 5])
        .expect_err("oversized payload must fail");
    assert!(matches!(err, NodeError::Consensus { .. }));
    assert!(
        err.to_string().contains("payload too large"),
        "unexpected error: {err}"
    );
}

#[test]
fn submit_consensus_action_payload_rejects_queue_saturation() {
    let config = NodeConfig::new("node-queue", "world-queue", NodeRole::Observer)
        .expect("config")
        .with_max_pending_consensus_actions(1)
        .expect("queue limit");
    let runtime = NodeRuntime::new(config);
    let payload = encode_unsigned_runtime_payload(json!({
        "type": "RegisterAgent",
        "data": {
            "agent_id": "queue-agent",
            "pos": {
                "x": 0.0,
                "y": 0.0,
                "z": 0.0
            }
        }
    }));
    runtime
        .submit_consensus_action_payload(1, payload.clone())
        .expect("first action should be accepted");
    let err = runtime
        .submit_consensus_action_payload(2, payload)
        .expect_err("second action must fail after queue reaches limit");
    assert!(matches!(err, NodeError::Consensus { .. }));
    assert!(
        err.to_string().contains("queue saturated"),
        "unexpected error: {err}"
    );
}

#[test]
fn pos_engine_proposal_filters_expired_transfer_actions_before_commit() {
    let config = NodeConfig::new(
        "node-expired-transfer",
        "world-expired-transfer",
        NodeRole::Observer,
    )
    .expect("config")
    .with_auto_attest_all_validators(false);
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let (public_key_hex, _) = token_auth_test_signer(31);
    let to_public_key_hex = token_auth_test_signer(32).0;
    let from_account_id = main_token_account_id_from_public_key(public_key_hex.as_str());
    let to_account_id = main_token_account_id_from_public_key(to_public_key_hex.as_str());
    let action = json!({
        "type": "TransferMainToken",
        "data": {
            "from_account_id": from_account_id.clone(),
            "to_account_id": to_account_id.clone(),
            "amount": 9_u64,
            "nonce": 1_u64,
            "asset_id": "main_token",
            "chain_id": "world-expired-transfer",
            "tx_version": 2_u64,
            "tx_type": "asset_transfer",
            "valid_until_unix_ms": 900_i64
        }
    });
    let payload = encode_signed_main_token_runtime_payload(
        action,
        from_account_id.as_str(),
        "world-expired-transfer",
        31,
    );
    let queued = NodeConsensusAction::from_payload(7, config.player_id.clone(), payload)
        .expect("queued transfer action");
    let result = engine
        .tick(
            config.node_id.as_str(),
            config.world_id.as_str(),
            1_000,
            None,
            None,
            None,
            None,
            vec![queued],
            None,
        )
        .expect("tick should succeed");
    assert!(
        result
            .committed_action_batch
            .as_ref()
            .map(|batch| batch.actions.is_empty())
            .unwrap_or(true),
        "expired transfer must not reach committed action batch"
    );
    assert!(
        result
            .consensus_snapshot
            .pending_proposal
            .as_ref()
            .map(|proposal| proposal.action_count == 0)
            .unwrap_or(true),
        "expired transfer must not remain inside a pending proposal"
    );
    assert!(
        engine.pending_consensus_actions.is_empty(),
        "expired transfer should be dropped instead of requeued"
    );
}

#[test]
fn submit_feedback_rejects_when_feedback_p2p_not_configured() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-feedback-off",
            "world-feedback-off",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let signing_key_hex =
        "1212121212121212121212121212121212121212121212121212121212121212".to_string();
    let author_public_key_hex =
        public_key_hex_from_signing_key_hex(signing_key_hex.as_str()).expect("derive pubkey");
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_millis() as i64;
    let mut request = FeedbackCreateRequest {
        feedback_id: "fb-node-runtime-off".to_string(),
        author_public_key_hex,
        submit_ip: "127.0.0.1".to_string(),
        category: "bug".to_string(),
        platform: "web".to_string(),
        game_version: "0.1.0".to_string(),
        content: "feedback disabled".to_string(),
        attachments: vec![],
        nonce: "nonce-feedback-off".to_string(),
        timestamp_ms: now_ms,
        expires_at_ms: now_ms + 120_000,
        signature_hex: String::new(),
    };
    request.signature_hex =
        sign_feedback_create_request(&request, signing_key_hex.as_str()).expect("sign request");

    let err = runtime
        .submit_feedback(request)
        .expect_err("feedback submit should fail when feedback_p2p is not configured");
    assert!(matches!(err, NodeError::Replication { .. }));
    assert!(
        err.to_string().contains("feedback_p2p is not configured"),
        "unexpected error: {err}"
    );
}

#[test]
fn role_parse_roundtrip() {
    for role in [NodeRole::Sequencer, NodeRole::Storage, NodeRole::Observer] {
        let parsed = NodeRole::from_str(role.as_str()).expect("parse role");
        assert_eq!(parsed, role);
    }
}

#[test]
fn config_rejects_invalid_pos_config() {
    let result = NodeConfig::new("node-a", "world-a", NodeRole::Observer)
        .expect("base config")
        .with_pos_config(NodePosConfig::ethereum_like(vec![]));
    assert!(matches!(result, Err(NodeError::InvalidConfig { .. })));
}

#[test]
fn config_rejects_zero_slot_duration() {
    let mut pos_config = NodePosConfig::ethereum_like(vec![PosValidator {
        validator_id: "node-a".to_string(),
        stake: 100,
    }]);
    pos_config.slot_duration_ms = 0;
    let result = NodeConfig::new("node-a", "world-slot-config", NodeRole::Observer)
        .expect("base config")
        .with_pos_config(pos_config);
    assert!(
        matches!(result, Err(NodeError::InvalidConfig { reason }) if reason.contains("slot_duration_ms"))
    );
}

#[test]
fn config_rejects_zero_ticks_per_slot() {
    let mut pos_config = NodePosConfig::ethereum_like(vec![PosValidator {
        validator_id: "node-a".to_string(),
        stake: 100,
    }]);
    pos_config.ticks_per_slot = 0;
    let result = NodeConfig::new("node-a", "world-tick-config", NodeRole::Observer)
        .expect("base config")
        .with_pos_config(pos_config);
    assert!(
        matches!(result, Err(NodeError::InvalidConfig { reason }) if reason.contains("ticks_per_slot"))
    );
}

#[test]
fn config_rejects_out_of_range_proposal_tick_phase() {
    let mut pos_config = NodePosConfig::ethereum_like(vec![PosValidator {
        validator_id: "node-a".to_string(),
        stake: 100,
    }]);
    pos_config.ticks_per_slot = 10;
    pos_config.proposal_tick_phase = 10;
    let result = NodeConfig::new("node-a", "world-tick-phase", NodeRole::Observer)
        .expect("base config")
        .with_pos_config(pos_config);
    assert!(
        matches!(result, Err(NodeError::InvalidConfig { reason }) if reason.contains("proposal_tick_phase"))
    );
}

#[test]
fn feedback_p2p_config_rejects_zero_limits() {
    let err = NodeFeedbackP2pConfig::default()
        .with_max_incoming_announces_per_tick(0)
        .expect_err("incoming announce limit must reject zero");
    assert!(matches!(err, NodeError::InvalidConfig { .. }));

    let err = NodeFeedbackP2pConfig::default()
        .with_max_outgoing_announces_per_tick(0)
        .expect_err("outgoing announce limit must reject zero");
    assert!(matches!(err, NodeError::InvalidConfig { .. }));
}

#[test]
fn runtime_start_rejects_feedback_p2p_without_replication_config() {
    let config = NodeConfig::new("node-feedback", "world-feedback", NodeRole::Observer)
        .expect("config")
        .with_feedback_p2p(NodeFeedbackP2pConfig::default())
        .expect("feedback p2p config");
    let mut runtime = NodeRuntime::new(config);
    let err = runtime
        .start()
        .expect_err("feedback p2p without replication should fail");
    assert!(matches!(err, NodeError::InvalidConfig { .. }));
    assert!(
        err.to_string()
            .contains("feedback_p2p requires replication config"),
        "unexpected error: {err}"
    );
}

#[test]
fn config_accepts_extreme_supermajority_ratio_just_above_half() {
    let denominator = u64::MAX;
    let numerator = denominator / 2 + 1;
    let mut pos_config = NodePosConfig::ethereum_like(vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ]);
    pos_config.supermajority_numerator = numerator;
    pos_config.supermajority_denominator = denominator;

    let config = NodeConfig::new("node-a", "world-a", NodeRole::Observer)
        .expect("base config")
        .with_pos_config(pos_config)
        .expect("extreme ratio should be valid");
    assert_eq!(config.pos_config.supermajority_numerator, numerator);
    assert_eq!(config.pos_config.supermajority_denominator, denominator);
}

#[test]
fn config_rejects_duplicate_validator_player_bindings() {
    let mut validator_player_ids = BTreeMap::new();
    validator_player_ids.insert("node-a".to_string(), "player-1".to_string());
    validator_player_ids.insert("node-b".to_string(), "player-1".to_string());
    let result = NodePosConfig::ethereum_like(vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 60,
        },
        PosValidator {
            validator_id: "node-b".to_string(),
            stake: 40,
        },
    ])
    .with_validator_player_ids(validator_player_ids);
    assert!(matches!(result, Err(NodeError::InvalidConfig { .. })));
}

#[test]
fn runtime_drains_committed_action_batches_for_viewer_consumers() {
    let config = NodeConfig::new("node-drain", "world-drain", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick interval");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let hook = RecordingExecutionHook::new(Arc::clone(&calls));
    let mut runtime = NodeRuntime::new(config).with_execution_hook(hook);

    let payload_b = serde_cbor::to_vec(&serde_json::json!({"kind": "b"})).expect("payload b");
    let payload_a = serde_cbor::to_vec(&serde_json::json!({"kind": "a"})).expect("payload a");
    let expected = vec![
        NodeConsensusAction::from_payload(1, runtime.config.player_id.clone(), payload_a.clone())
            .expect("original a"),
        NodeConsensusAction::from_payload(2, runtime.config.player_id.clone(), payload_b.clone())
            .expect("original b"),
    ];
    runtime
        .submit_consensus_action_payload(2, payload_b)
        .expect("submit action b");
    runtime
        .submit_consensus_action_payload(1, payload_a)
        .expect("submit action a");

    runtime.start().expect("start");
    thread::sleep(Duration::from_millis(120));
    runtime.stop().expect("stop");

    let batches = runtime.drain_committed_action_batches();
    assert!(!batches.is_empty());
    let with_actions = batches
        .iter()
        .find(|batch| !batch.actions.is_empty())
        .expect("at least one committed batch should carry actions");
    let ordered_ids: Vec<u64> = with_actions
        .actions
        .iter()
        .map(|action| action.action_id)
        .collect();
    assert_eq!(ordered_ids, vec![1, 2]);
    assert_eq!(with_actions.actions, expected);
}

#[test]
fn runtime_committed_batches_respect_hot_window_limit() {
    let config = NodeConfig::new(
        "node-batch-window",
        "world-batch-window",
        NodeRole::Sequencer,
    )
    .expect("config")
    .with_tick_interval(Duration::from_millis(10))
    .expect("tick interval")
    .with_max_engine_pending_consensus_actions(1)
    .expect("engine pending limit")
    .with_max_committed_action_batches(2)
    .expect("batch window");
    let mut runtime = NodeRuntime::new(config).with_execution_hook(RecordingExecutionHook::new(
        Arc::new(Mutex::new(Vec::new())),
    ));
    for action_id in 1..=5 {
        runtime
            .submit_consensus_action_payload(action_id, vec![action_id as u8])
            .expect("submit action");
    }

    runtime.start().expect("start");
    thread::sleep(Duration::from_millis(260));
    runtime.stop().expect("stop");

    let snapshot = runtime.snapshot();
    assert!(
        snapshot.consensus.committed_height >= 5,
        "expected >=5 committed heights, got {}",
        snapshot.consensus.committed_height
    );

    let batches = runtime.drain_committed_action_batches();
    assert_eq!(batches.len(), 2, "committed batch window must be capped");
    let retained_action_ids = batches
        .iter()
        .flat_map(|batch| batch.actions.iter().map(|action| action.action_id))
        .collect::<Vec<_>>();
    assert_eq!(retained_action_ids, vec![4, 5]);
}

#[test]
fn fund_treasury_payload_accepts_personal_oc_pk_and_allowlisted_threshold_controller() {
    let binding = configured_controller_binding(2, &[11, 12, 13], 2, &[21, 22, 23]);
    let config = NodeConfig::new("node-fund", "world-fund", NodeRole::Observer)
        .expect("config")
        .with_main_token_controller_binding(binding)
        .expect("controller binding");
    let runtime = NodeRuntime::new(config);

    let (personal_pk, _) = token_auth_test_signer(41);
    let personal_account = main_token_account_id_from_public_key(personal_pk.as_str());
    let personal_action = json!({
        "type": "FundMainTokenTreasury",
        "data": {
            "funding_id": "fund-personal-1",
            "funder_account_id": personal_account,
            "target_bucket_id": "ecosystem_pool",
            "amount": "500000000000",
            "nonce": 1_u64,
            "memo": "community-topup"
        }
    });
    let personal_payload = encode_signed_main_token_runtime_payload(
        personal_action.clone(),
        personal_account.as_str(),
        "world-fund",
        41,
    );
    runtime
        .submit_consensus_action_payload(1, personal_payload)
        .expect("personal oc:pk FundMainTokenTreasury should pass");
    assert!(
        runtime
            .submit_consensus_action_payload(2, encode_unsigned_runtime_payload(personal_action),)
            .is_err(),
        "unsigned FundMainTokenTreasury must be rejected"
    );

    let controller_action = json!({
        "type": "FundMainTokenTreasury",
        "data": {
            "funding_id": "fund-ctrl-1",
            "funder_account_id": DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
            "target_bucket_id": "restricted_starter_claim_liveops_pool",
            "amount": 250_u64,
            "nonce": 1_u64
        }
    });
    let controller_payload = encode_threshold_signed_main_token_runtime_payload(
        controller_action.clone(),
        DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
        "world-fund",
        2,
        &[21, 23],
    );
    runtime
        .submit_consensus_action_payload(3, controller_payload)
        .expect("allowlisted controller threshold FundMainTokenTreasury should pass");

    let unconfigured_action = json!({
        "type": "FundMainTokenTreasury",
        "data": {
            "funding_id": "fund-unconfigured",
            "funder_account_id": "protocol:unconfigured-funder",
            "target_bucket_id": "ecosystem_pool",
            "amount": 100_u64,
            "nonce": 1_u64
        }
    });
    assert!(
        runtime
            .submit_consensus_action_payload(
                4,
                encode_threshold_signed_main_token_runtime_payload(
                    unconfigured_action,
                    "protocol:unconfigured-funder",
                    "world-fund",
                    1,
                    &[21],
                ),
            )
            .is_err(),
        "non-oc:pk funder without controller_signer_policies must be rejected"
    );
}
