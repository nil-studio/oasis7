#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn attribution_resolution_protocol_accepts_governed_system_authored_classification() {
    let decoded = serde_json::from_value::<
        crate::viewer::protocol::RollbackAttributionResolutionRequest,
    >(serde_json::json!({
        "authorization_nonce": "rollback-nonce",
        "source_batch_id": "batch-system",
        "source_event_id": 9,
        "resolution": { "kind": "system_authored" },
        "authorization": {
            "authority_id": "governance-bob",
            "issued_at_ms": 10,
            "expires_at_ms": 20,
            "nonce": "operator-system-resolution",
            "signature_scheme": "ed25519",
            "signature_hex": "00"
        }
    }));
    assert!(
        decoded.is_ok(),
        "system-authored resolution is canonical protocol shape"
    );
}

#[test]
fn compensation_projection_exposes_safe_owner_ticket_and_state() {
    let dispositions = crate::viewer::runtime_live::recovery_receipt::viewer_dispositions(
        "ROLLBACK-SAFE-COMPENSATION",
        "nonce-safe-compensation",
        &[crate::runtime::RollbackEventDisposition {
            source_batch_id: "batch-player-action".to_string(),
            source_event_id: 77,
            status: crate::runtime::RollbackDispositionStatus::CompensationRequired,
            compensation: Some(crate::runtime::RollbackCompensationCaseRef {
                owner_id: "player-support-queue".to_string(),
                ticket_id: "public-case-77".to_string(),
                state: crate::runtime::RollbackCompensationState::InProgress,
            }),
            player_id: Some("player-77".to_string()),
            action_id: Some("action-77".to_string()),
            system_authored: false,
        }],
    );
    let disposition = dispositions.into_iter().next().expect("disposition");
    let compensation = disposition.compensation.expect("safe compensation status");
    assert_eq!(
        compensation.case_id,
        disposition.compensation_case_id.unwrap()
    );
    assert_eq!(compensation.responsible_party, "player_support");
    assert!(compensation.ticket_reference.starts_with("rollback-case-"));
    assert_eq!(
        serde_json::to_value(compensation.state).expect("serialize compensation state"),
        serde_json::json!("in_progress")
    );
}

#[test]
fn compensation_projection_redacts_arbitrary_restored_owner_and_ticket_values() {
    let dispositions = crate::viewer::runtime_live::recovery_receipt::viewer_dispositions(
        "rollback-public-projection",
        "nonce-public-projection",
        &[crate::runtime::RollbackEventDisposition {
            source_batch_id: "batch-public-projection".to_string(),
            source_event_id: 88,
            status: crate::runtime::RollbackDispositionStatus::CompensationRequired,
            compensation: Some(crate::runtime::RollbackCompensationCaseRef {
                owner_id: "secret-owner@example.internal".to_string(),
                ticket_id: "INCIDENT-SECRET-12345".to_string(),
                state: crate::runtime::RollbackCompensationState::InProgress,
            }),
            player_id: Some("player-88".to_string()),
            action_id: Some("action-88".to_string()),
            system_authored: false,
        }],
    );
    let compensation = dispositions[0]
        .compensation
        .as_ref()
        .expect("public compensation");
    let encoded = serde_json::to_string(compensation).expect("encode public compensation");
    assert_eq!(compensation.responsible_party, "player_support");
    assert!(compensation.ticket_reference.starts_with("rollback-case-"));
    assert!(!encoded.contains("secret-owner"));
    assert!(!encoded.contains("INCIDENT-SECRET"));
}

#[test]
fn missing_attribution_receipt_preserves_remediable_source_and_action_identity() {
    let mut server = minimal_runtime_server();
    let (first, _recovery_dir) = prepare_replay_target(&mut server);
    server
        .advance_authoritative_batch_finality(first.final_height)
        .expect("finalize");
    let _fork = commit_single_authoritative_batch(&mut server);
    let expected = server
        .authoritative_batches
        .iter()
        .skip(2)
        .flat_map(|batch| batch.events.iter().map(move |event| (batch, event)))
        .find_map(|(batch, event)| {
            let action_id = match event.runtime_event.as_ref()?.caused_by.as_ref()? {
                crate::runtime::CausedBy::Action(action_id) => *action_id,
                _ => return None,
            };
            Some((batch.batch_id.clone(), event.id, action_id.to_string()))
        })
        .expect("fork action event");
    let (on_call, governance) = configure_rollback_authorities(&mut server);
    let request = signed_rollback_request(
        &server,
        &first.batch_id,
        "missing-attribution-evidence",
        "nonce-missing-attribution-evidence",
        &on_call,
        &governance,
    );
    let (ack, _) = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RollbackV2 { request })
        .expect("rollback");
    let receipt = ack.rollback_receipt.expect("receipt");
    assert!(receipt.player_dispositions.iter().any(|entry| {
        entry.source_batch_id == expected.0
            && entry.source_event_id == expected.1
            && entry.action_id.as_deref() == Some(expected.2.as_str())
            && entry.player_id.is_none()
    }));
}

#[test]
fn authorized_rejected_compensation_transition_survives_restart() {
    let recovery_root = std::env::temp_dir().join(format!(
        "oasis7-compensation-restart-{}-{}",
        std::process::id(),
        crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms()
    ));
    let recovery_dir = recovery_root.join("runtime-live-authoritative-recovery");
    let mut server = minimal_runtime_server();
    server.set_authoritative_recovery_dir_override(Some(recovery_dir.clone()));
    let (first, _recovery_dir) = prepare_replay_target(&mut server);
    server
        .advance_authoritative_batch_finality(first.final_height)
        .expect("finalize");
    let _fork = commit_single_authoritative_batch(&mut server);
    for action_id in server
        .authoritative_batches
        .iter()
        .skip(2)
        .flat_map(|batch| batch.events.iter())
        .filter_map(|event| event.runtime_event.as_ref())
        .filter_map(|event| match event.caused_by.as_ref() {
            Some(crate::runtime::CausedBy::Action(action_id)) => Some(*action_id),
            _ => None,
        })
        .collect::<Vec<_>>()
    {
        server
            .runtime_action_players
            .insert(action_id, "player-transition".to_string());
    }
    let (on_call, governance) = configure_rollback_authorities(&mut server);
    let request = signed_rollback_request(
        &server,
        &first.batch_id,
        "durable-compensation",
        "nonce-durable-compensation",
        &on_call,
        &governance,
    );
    let (rollback, _) = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RollbackV2 { request })
        .expect("rollback");
    let disposition = rollback
        .rollback_receipt
        .expect("receipt")
        .player_dispositions
        .into_iter()
        .find(|entry| {
            entry.disposition
                == crate::viewer::protocol::PlayerActionDisposition::CompensationRequired
        })
        .expect("compensation case");
    let mut request = crate::viewer::protocol::RollbackCompensationTransitionRequest {
        authorization_nonce: "nonce-durable-compensation".to_string(),
        source_batch_id: disposition.source_batch_id,
        source_event_id: disposition.source_event_id,
        next_state: crate::viewer::protocol::PlayerCompensationState::Rejected,
        authorization: crate::viewer::protocol::RollbackOperatorAuthorization {
            authority_id: "governance-bob".to_string(),
            issued_at_ms: crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms(),
            expires_at_ms: crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms()
                + 60_000,
            nonce: "operator-compensation-reject-1".to_string(),
            signature_scheme: "ed25519".to_string(),
            signature_hex: String::new(),
        },
    };
    let payload = request.canonical_signing_payload().expect("payload");
    request.authorization.signature_hex = hex::encode(governance.sign(&payload).to_bytes());
    let mut expired = request.clone();
    expired.authorization.nonce = "operator-compensation-expired".to_string();
    expired.authorization.issued_at_ms = 1;
    expired.authorization.expires_at_ms = 2;
    let payload = expired
        .canonical_signing_payload()
        .expect("expired payload");
    expired.authorization.signature_hex = hex::encode(governance.sign(&payload).to_bytes());
    assert_eq!(
        server
            .handle_authoritative_recovery(
                AuthoritativeRecoveryCommand::TransitionRollbackCompensation { request: expired },
            )
            .expect_err("expired authorization")
            .code,
        "rollback_operator_authorization_expired"
    );
    let mut future = request.clone();
    let now = crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms();
    future.authorization.nonce = "operator-compensation-future".to_string();
    future.authorization.issued_at_ms = now + 60_000;
    future.authorization.expires_at_ms = now + 120_000;
    let payload = future.canonical_signing_payload().expect("future payload");
    future.authorization.signature_hex = hex::encode(governance.sign(&payload).to_bytes());
    assert_eq!(
        server
            .handle_authoritative_recovery(
                AuthoritativeRecoveryCommand::TransitionRollbackCompensation { request: future },
            )
            .expect_err("future authorization")
            .code,
        "rollback_operator_authorization_expired"
    );
    let replay = request.clone();
    let world_before_receipt_failure = server.world.test_world().clone();
    let nonces_before_receipt_failure = server.consumed_rollback_operator_nonces.clone();
    server.set_recovery_fault_injection(Some(
        crate::viewer::runtime_live::recovery::RuntimeRecoveryFaultInjection::AckEncode,
    ));
    let receipt_error = server
        .handle_authoritative_recovery(
            AuthoritativeRecoveryCommand::TransitionRollbackCompensation {
                request: request.clone(),
            },
        )
        .expect_err("receipt construction failure must abort compensation mutation");
    assert_eq!(receipt_error.code, "rollback_ack_encode_failed");
    assert_eq!(
        server.world.snapshot(),
        world_before_receipt_failure.snapshot()
    );
    assert_eq!(
        server.consumed_rollback_operator_nonces, nonces_before_receipt_failure,
        "fallible receipt construction must not consume the operator nonce"
    );
    server.set_recovery_fault_injection(None);
    let (transitioned, _) = server
        .handle_authoritative_recovery(
            AuthoritativeRecoveryCommand::TransitionRollbackCompensation { request },
        )
        .expect("authorized transition");
    let transitioned_receipt = transitioned
        .rollback_receipt
        .as_ref()
        .expect("transition receipt")
        .clone();
    let now_ms = crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms();
    let audit_evidence = signed_strict_audit_evidence(
        &server,
        &transitioned_receipt,
        &governance,
        "audit-rejected-terminal",
        now_ms.saturating_sub(1_000),
        now_ms.saturating_add(60_000),
    );
    let reevaluated = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::ReevaluateRollbackReadiness {
            authorization_nonce: "nonce-durable-compensation".to_string(),
            audit_evidence: Some(audit_evidence),
        })
        .expect("reevaluate rejected terminal compensation")
        .0;
    assert!(
        reevaluated
            .rollback_receipt
            .expect("reevaluated receipt")
            .ready_for_all_clear
    );
    assert!(
        server
            .get_rollback_receipt("nonce-durable-compensation".to_string())
            .expect("retrieve rejected terminal compensation")
            .rollback_receipt
            .expect("retrieved receipt")
            .ready_for_all_clear,
        "GetRollbackReceipt must preserve Reevaluate readiness for rejected terminal cases"
    );
    let restored = crate::world::load_authoritative_recovery_generation(&recovery_dir)
        .expect("load generation")
        .expect("durable generation");
    let restored_generation: RuntimeAuthoritativeRecoveryGeneration =
        serde_json::from_slice(&restored.recovery_metadata).expect("decode generation");
    let mut restarted = minimal_runtime_server();
    restarted.world.replace_test_world(restored.world.clone());
    restarted.rollback_intents = restored_generation.rollback_intents;
    restarted.reorg_epoch = restored_generation.reorg_epoch;
    restarted.consumed_rollback_operator_nonces =
        restored_generation.consumed_rollback_operator_nonces;
    let replay_error = restarted
        .handle_authoritative_recovery(
            AuthoritativeRecoveryCommand::TransitionRollbackCompensation { request: replay },
        )
        .expect_err("operator authorization nonce must be one-time");
    assert_eq!(
        replay_error.code,
        "rollback_operator_authorization_replayed"
    );
    assert!(
        transitioned
            .rollback_receipt
            .expect("transition receipt")
            .player_dispositions
            .iter()
            .any(|entry| entry.compensation.as_ref().is_some_and(|case| {
                case.state == crate::viewer::protocol::PlayerCompensationState::Rejected
            }))
    );
    assert!(
        restored
            .world
            .test_world()
            .rollback_nonce_outcome("nonce-durable-compensation")
            .expect("restored outcome")
            .dispositions
            .iter()
            .any(|entry| entry.compensation.as_ref().is_some_and(|case| {
                case.state == crate::runtime::RollbackCompensationState::Rejected
            }))
    );
    let _ = std::fs::remove_dir_all(recovery_root);
}

#[test]
fn rejected_attributed_actions_create_accountable_public_compensation_cases() {
    let mut server = minimal_runtime_server();
    let (first, _recovery_dir) = prepare_replay_target(&mut server);
    server
        .advance_authoritative_batch_finality(first.final_height)
        .expect("finalize");
    let fork = commit_single_authoritative_batch(&mut server);
    for action_id in server
        .authoritative_batches
        .iter()
        .skip(2)
        .flat_map(|batch| batch.events.iter())
        .filter_map(|event| event.runtime_event.as_ref())
        .filter_map(|event| match event.caused_by.as_ref() {
            Some(crate::runtime::CausedBy::Action(action_id)) => Some(*action_id),
            _ => None,
        })
        .collect::<Vec<_>>()
    {
        server
            .runtime_action_players
            .insert(action_id, "player-private-42".to_string());
    }
    let (on_call, governance) = configure_rollback_authorities(&mut server);
    let request = signed_rollback_request(
        &server,
        &first.batch_id,
        "accountable-compensation",
        "nonce-accountable-compensation",
        &on_call,
        &governance,
    );
    let (ack, _) = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RollbackV2 { request })
        .expect("rollback");
    let dispositions = ack.rollback_receipt.expect("receipt").player_dispositions;
    assert!(
        dispositions
            .iter()
            .any(|entry| entry.source_batch_id == first.batch_id)
    );
    assert!(
        dispositions
            .iter()
            .any(|entry| entry.source_batch_id == fork.batch_id)
    );
    for disposition in dispositions {
        if disposition.source_batch_id == first.batch_id {
            assert_eq!(
                disposition.disposition,
                crate::viewer::protocol::PlayerActionDisposition::Replayed
            );
            assert_eq!(disposition.player_id.as_deref(), Some("player-replayed"));
            assert!(disposition.compensation.is_none());
            continue;
        }
        assert_eq!(disposition.source_batch_id, fork.batch_id);
        assert_eq!(
            disposition.disposition,
            crate::viewer::protocol::PlayerActionDisposition::CompensationRequired
        );
        let compensation = disposition.compensation.expect("accountable case");
        assert!(!compensation.responsible_party.trim().is_empty());
        assert!(!compensation.ticket_reference.trim().is_empty());
        assert!(!compensation.responsible_party.contains("private"));
        assert!(
            !compensation
                .ticket_reference
                .contains("nonce-accountable-compensation")
        );
        assert!(!compensation.ticket_reference.contains("player-private-42"));
    }
}

#[test]
fn missing_action_attribution_is_explicit_fail_closed_census_evidence() {
    let recovery_dir = std::env::temp_dir().join(format!(
        "oasis7-viewer-attribution-atomicity-{}-{}",
        std::process::id(),
        crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms()
    ));
    let mut server = minimal_runtime_server();
    server.set_authoritative_recovery_dir_override(Some(recovery_dir.clone()));
    let (first, _recovery_dir) = prepare_replay_target(&mut server);
    server
        .advance_authoritative_batch_finality(first.final_height)
        .expect("finalize");
    let _fork = commit_single_authoritative_batch(&mut server);
    let (on_call, governance) = configure_rollback_authorities(&mut server);
    let request = signed_rollback_request(
        &server,
        &first.batch_id,
        "missing-attribution",
        "nonce-missing-attribution",
        &on_call,
        &governance,
    );
    let (ack, _) = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RollbackV2 { request })
        .expect("rollback");
    let receipt = ack.rollback_receipt.expect("receipt");
    assert!(!receipt.ready_for_all_clear);
    assert!(
        receipt
            .readiness_blockers
            .iter()
            .any(|blocker| blocker == "player_attribution_incomplete"),
        "missing attribution must be explicit persisted blocker evidence"
    );
    let missing = receipt
        .player_dispositions
        .iter()
        .find(|entry| entry.action_id.is_some() && entry.player_id.is_none())
        .expect("missing attribution disposition");
    let now_ms = crate::viewer::runtime_live::recovery_receipt::current_unix_time_ms();
    let mut resolution = crate::viewer::protocol::RollbackAttributionResolutionRequest {
        authorization_nonce: "nonce-missing-attribution".to_string(),
        source_batch_id: missing.source_batch_id.clone(),
        source_event_id: missing.source_event_id,
        resolution: crate::viewer::protocol::RollbackAttributionResolution::SystemAuthored,
        authorization: crate::viewer::protocol::RollbackOperatorAuthorization {
            authority_id: "governance-bob".to_string(),
            issued_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(60_000),
            nonce: "operator-attribution-receipt-failure".to_string(),
            signature_scheme: "ed25519".to_string(),
            signature_hex: String::new(),
        },
    };
    resolution.authorization.signature_hex = hex::encode(
        governance
            .sign(&resolution.canonical_signing_payload().expect("payload"))
            .to_bytes(),
    );
    let world_before_receipt_failure = server.world.test_world().clone();
    let nonces_before_receipt_failure = server.consumed_rollback_operator_nonces.clone();
    server.set_recovery_fault_injection(Some(
        crate::viewer::runtime_live::recovery::RuntimeRecoveryFaultInjection::AckEncode,
    ));
    let error = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::ResolveRollbackAttribution {
            request: resolution,
        })
        .expect_err("receipt construction failure must abort attribution mutation");
    assert_eq!(error.code, "rollback_ack_encode_failed");
    assert_eq!(
        server.world.snapshot(),
        world_before_receipt_failure.snapshot()
    );
    assert_eq!(
        server.consumed_rollback_operator_nonces, nonces_before_receipt_failure,
        "fallible receipt construction must not consume the operator nonce"
    );
    let _ = std::fs::remove_dir_all(recovery_dir);
}
