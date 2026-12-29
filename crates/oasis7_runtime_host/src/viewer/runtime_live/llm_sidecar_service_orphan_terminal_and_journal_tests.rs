#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn hosted_orphan_classification_does_not_hide_agent_b_behind_agent_a_admission() {
    let world = bound_provider_lease_test_world(&["agent-a", "agent-b"]);
    let context_a = valid_test_provider_context(&world, "agent-a", "turn-a", "request-a");
    let context_b = valid_test_provider_context(&world, "agent-b", "turn-b", "request-b");
    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar.provider_service_required = true;
    sidecar
        .provider_contexts
        .insert("agent-a".into(), context_a.clone());
    sidecar
        .provider_active_turns
        .insert("agent-a".into(), context_a.clone());
    sidecar
        .provider_contexts
        .insert("agent-b".into(), context_b.clone());
    sidecar
        .provider_active_turns
        .insert("agent-b".into(), context_b.clone());
    sidecar.hosted_admission = Some(
        serde_json::from_value(serde_json::json!({
            "context": context_a,
            "observation": crate::simulator::Observation {
                time: 0, agent_id: "agent-a".into(), pos: crate::geometry::GeoPos::new(0,0,0),
                self_resources: Default::default(), visibility_range_cm: 0,
                visible_agents: vec![], visible_locations: vec![],
                module_lifecycle: Default::default(), module_market: Default::default(),
                power_market: Default::default(), social_state: Default::default(),
            },
            "metadata_identity": "fixture-a", "stage": "dispatch", "commit": null, "lease": null,
        }))
        .unwrap(),
    );
    sidecar.classify_hosted_orphans();
    assert!(
        !sidecar.provider_recovery_pending.contains_key("agent-a"),
        "the exact durable admission still owns Agent A's turn"
    );
    let orphan_b = sidecar
        .provider_recovery_pending
        .get("agent-b")
        .expect("Agent A's durable phase must not suppress Agent B's lost worker recovery");
    assert_eq!(
        serde_json::to_value(&orphan_b.active).unwrap(),
        serde_json::to_value(&context_b).unwrap()
    );
    assert_eq!(
        orphan_b.reason,
        "executor_lost_after_dispatch:model_outcome_unknown"
    );
    assert!(sidecar.runner.is_none());
}

fn terminal_orphan_proof(
    sidecar: &RuntimeLlmSidecar,
) -> oasis7_client_api::world_service::TerminalRecoveryAuthorityV1 {
    use oasis7_client_api::world_service::*;
    let agent = "agent-a";
    let request = &sidecar.provider_active_turns[agent].request_context;
    let invocation = request
        .base_decision_request
        .capability_invocation_context
        .as_ref()
        .unwrap();
    let oasis7_wasm_abi::CapabilitySubject::Agent {
        owner_binding,
        generation,
        ..
    } = &invocation.subject
    else {
        panic!("Agent fixture subject required")
    };
    let original = sidecar.test_original_orphan_dispatch(agent).unwrap();
    let pending = &sidecar.provider_scheduler_pending[&original];
    let crate::world_service::wire::WorldServicePayloadV1::Scheduler(signed) = &pending.payload
    else {
        unreachable!()
    };
    let lease = &sidecar.provider_cognition_leases[agent];
    let binding = &request.runtime_binding;
    let commit = CommitRef {
        world: pending.correlation.key.world.clone(),
        binding: ExecutionBinding {
            provider_world_id: binding.world_id.clone(),
            branch_id: binding.branch_id.clone(),
            finality_ref: "fixture-finality".into(),
            reorg_generation: binding.reorg_epoch,
            governing_manifest_ref: binding.runtime_manifest_hash.to_string(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 3,
        execution_block_hash: "fixture-block".into(),
        state_root_ref: "fixture-root".into(),
    };
    TerminalRecoveryAuthorityV1 {
        schema_version: 1,
        role: TerminalRecoveryRoleV1::TerminalOnly,
        world: pending.correlation.key.world.clone(),
        agent_id: agent.into(),
        owner_binding: owner_binding.clone(),
        identity_generation: *generation,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        request_digest: request.request_digest.to_string(),
        retry_seq: request.retry_seq,
        transport_attempt: request.transport_attempt,
        grant_id: invocation.grant_id.clone(),
        grant_issued_at_tick: 0,
        grant_expires_at_tick: lease.reserved_at_tick,
        admitted_at_tick: lease.reserved_at_tick,
        lease: TerminalLeaseIdentityV1 {
            lease_id: lease.lease_id.clone(),
            idempotency_key: lease.idempotency_key.clone(),
            account_id: lease.account_id.clone(),
            quote_digest: lease.quote.quote_digest.clone(),
            reserved_amount: lease.reserved_amount,
            reserved_at_tick: lease.reserved_at_tick,
        },
        prefix_correlation: pending.correlation.clone(),
        prefix_result_digest: "fixture-result".into(),
        prefix_action_id: 1,
        prefix_deadline_unix_ms: None,
        prefix_committed_height: 3,
        prefix_commit: Some(commit.clone()),
        current_authenticated_journal: None,
        read_commit: commit,
        writer_public_key: signed.subject_public_key.clone(),
        delegation_generation: signed.request.delegation_generation,
        current_runtime_binding: binding.clone(),
        current_task_fence: sidecar
            .provider_service_projection
            .as_ref()
            .unwrap()
            .game_task_control
            .as_ref()
            .map(oasis7_agent_api::game::GameTaskFenceV1::from_control),
    }
}

#[test]
fn expired_orphan_without_proof_can_only_lookup_exact_original() {
    use crate::viewer::runtime_live::agent_service_io::AgentServiceIoOperation;
    let (mut sidecar, _, _, lease, path) = orphan_service_fixture();
    let id = sidecar.test_original_orphan_dispatch("agent-a").unwrap();
    let proof = terminal_orphan_proof(&sidecar);
    sidecar
        .provider_service_projection
        .as_mut()
        .unwrap()
        .agent_context = None;
    let before = serde_json::to_value(&sidecar.provider_scheduler_pending).unwrap();
    let phase = sidecar.test_orphan_lookup_at("agent-a", id.clone(), proof.read_commit.clone());
    let AgentServiceIoOperation::TerminalLookup {
        request,
        original,
        minimum,
    } = sidecar.hosted_orphan_operation(&phase).unwrap()
    else {
        panic!("expired recovery must begin with a read-only exact Lookup")
    };
    assert_eq!(
        request.key,
        sidecar.provider_scheduler_pending[&id].correlation.key
    );
    assert_eq!(original, sidecar.provider_scheduler_pending[&id].payload);
    assert_eq!(minimum, proof.read_commit);
    let failure = sidecar.test_orphan_phase("agent-a", "failure", Some(id));
    let fail_op_err = sidecar.hosted_orphan_operation(&failure).err().unwrap();
    assert!(
        fail_op_err.contains("orphan")
            || fail_op_err.contains("settled")
            || fail_op_err.contains("phase"),
        "{fail_op_err}"
    );
    assert_eq!(
        serde_json::to_value(&sidecar.provider_scheduler_pending).unwrap(),
        before
    );
    assert_eq!(sidecar.provider_cognition_lease("agent-a"), Some(lease));
    assert!(sidecar.runner.is_none());
    let _ = std::fs::remove_file(path);
}

#[test]
fn orphan_dispatch_requires_exact_active_turn_request_and_signed_correlation() {
    let (mut sidecar, _, _, lease, path) = orphan_service_fixture();
    let id = sidecar.test_original_orphan_dispatch("agent-a").unwrap();
    let saved = sidecar.provider_scheduler_pending[&id].clone();
    let original = sidecar.provider_contexts["agent-a"].clone();
    let mut changed = original.clone();
    changed.turn_context.agent_turn_id.push_str("-other");
    sidecar.provider_contexts.insert("agent-a".into(), changed);
    let ctx_err = sidecar
        .test_original_orphan_dispatch("agent-a")
        .unwrap_err();
    assert!(
        ctx_err.contains("orphan original") && ctx_err.contains("model_outcome_unknown"),
        "{ctx_err}"
    );
    sidecar
        .provider_contexts
        .insert("agent-a".into(), original.clone());

    let active = sidecar.provider_active_turns.get_mut("agent-a").unwrap();
    active.request_context.transport_attempt += 1;
    let attempt_err = sidecar
        .test_original_orphan_dispatch("agent-a")
        .unwrap_err();
    assert!(
        attempt_err.contains("orphan original") && attempt_err.contains("model_outcome_unknown"),
        "{attempt_err}"
    );
    sidecar
        .provider_active_turns
        .insert("agent-a".into(), original);
    assert_eq!(
        sidecar.test_original_orphan_dispatch("agent-a").unwrap(),
        id
    );

    let pending = sidecar.provider_scheduler_pending.get_mut(&id).unwrap();
    pending.correlation.payload_digest.push_str("-other");
    assert_eq!(
        sidecar
            .test_original_orphan_dispatch("agent-a")
            .unwrap_err(),
        "pending scheduler signed payload and correlation mismatch; fenced"
    );
    assert_eq!(
        sidecar.provider_scheduler_pending[&id].payload,
        saved.payload
    );
    assert_eq!(sidecar.provider_cognition_lease("agent-a"), Some(lease));
    assert!(sidecar.runner.is_none());
    let _ = std::fs::remove_file(path);
}

#[test]
fn terminal_orphan_identity_rejects_changed_original_lease_owner_signer_and_runtime() {
    let (mut sidecar, _, _, _, path) = orphan_service_fixture();
    let proof = terminal_orphan_proof(&sidecar);
    // Test only identity comparisons. This raw fixture grants no service-signature authority.
    sidecar
        .provider_service_projection
        .as_mut()
        .unwrap()
        .canonical_agent_owner = None;
    assert!(
        sidecar
            .test_validate_orphan_terminal_identity("agent-a", &proof)
            .is_ok()
    );
    for field in [
        "owner_binding",
        "identity_generation",
        "agent_turn_id",
        "decision_request_id",
        "retry_seq",
        "agent_session_id",
        "request_digest",
        "grant_id",
        "writer_public_key",
        "delegation_generation",
        "transport_attempt",
        "lease",
        "current_runtime_binding",
        "grant_expires_at_tick",
    ] {
        let mut changed = proof.clone();
        match field {
            "owner_binding" => changed.owner_binding.push_str("-other"),
            "identity_generation" => changed.identity_generation += 1,
            "agent_turn_id" => changed.agent_turn_id.push_str("-other"),
            "decision_request_id" => changed.decision_request_id.push_str("-other"),
            "retry_seq" => changed.retry_seq += 1,
            "agent_session_id" => changed.agent_session_id.push_str("-other"),
            "request_digest" => changed.request_digest.push_str("-other"),
            "grant_id" => changed.grant_id.push_str("-other"),
            "writer_public_key" => changed.writer_public_key = "22".repeat(32),
            "delegation_generation" => changed.delegation_generation += 1,
            "transport_attempt" => changed.transport_attempt += 1,
            "lease" => changed.lease.quote_digest.push_str("-other"),
            "current_runtime_binding" => {
                changed.current_runtime_binding.branch_id.push_str("-other")
            }
            "grant_expires_at_tick" => {
                changed.grant_expires_at_tick = 0;
                changed.admitted_at_tick = 1;
            }
            _ => unreachable!(),
        }
        let term_err = sidecar
            .test_validate_orphan_terminal_identity("agent-a", &changed)
            .expect_err("changed terminal identity field must be rejected");
        assert!(
            term_err.contains("orphan")
                || term_err.contains("terminal")
                || term_err.contains("signature")
                || term_err.contains("mismatch")
                || term_err.contains("lease")
                || term_err.contains("invalid"),
            "unexpected error for {field}: {term_err}"
        );
    }
    // The stored context cannot substitute for the original scheduler agent.
    // Exercise the shared check independently of checkpoint validation.
    let validate =
        oasis7_game_client_formal::world_service_client::validate_terminal_prefix_identity::<
            oasis7_game_client_formal::read_projection::WorldReadProjectionV1,
        >;
    let id = sidecar.test_original_orphan_dispatch("agent-a").unwrap();
    let pending = sidecar.provider_scheduler_pending.get_mut(&id).unwrap();
    assert!(validate(&pending.payload, &proof).is_ok());
    let crate::world_service::wire::WorldServicePayloadV1::Scheduler(signed) = &mut pending.payload
    else {
        unreachable!()
    };
    signed.request.agent_id.push_str("-other");
    let changed_agent = signed.request.clone();
    let val_err = validate(&pending.payload, &proof).unwrap_err();
    assert!(
        val_err.contains("orphan")
            || val_err.contains("terminal")
            || val_err.contains("agent")
            || val_err.contains("mismatch"),
        "{val_err}"
    );
    // An in-place edit fails at checkpoint signature verification, before
    // the terminal proof can be compared with the original scheduler intent.
    assert_eq!(
        sidecar
            .test_validate_orphan_terminal_identity("agent-a", &proof)
            .unwrap_err(),
        "signature error"
    );
    // A correctly signed, internally consistent request for another agent
    // must still fail the original-dispatch identity check.
    let signer = sidecar.provider_service_signer.as_ref().unwrap();
    let pending = sidecar.provider_scheduler_pending.get_mut(&id).unwrap();
    pending.payload = crate::world_service::wire::WorldServicePayloadV1::Scheduler(
        oasis7_client_api::world_service::sign_read_request(
            "scheduler",
            changed_agent,
            &signer.private_key_hex,
        )
        .unwrap(),
    );
    pending.correlation = crate::world_service::derive_correlation(
        pending.correlation.key.world.clone(),
        &pending.payload,
    )
    .unwrap();
    assert_eq!(
        sidecar
            .test_validate_orphan_terminal_identity("agent-a", &proof)
            .unwrap_err(),
        "orphan original dispatch signer or delegation changed; fenced"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn current_journal_orphan_advances_without_manufacturing_a_historical_commit() {
    use crate::viewer::runtime_live::agent_service_io::{
        AgentServiceIoResponse, AgentServiceProgress,
    };
    use oasis7_client_api::world_service::*;
    let (mut sidecar, world, _, lease, path) = orphan_service_fixture();
    let proof = current_journal_orphan_proof(&sidecar);
    sidecar
        .provider_service_projection
        .as_mut()
        .unwrap()
        .agent_context = None;
    let id = sidecar.test_original_orphan_dispatch("agent-a").unwrap();
    let phase = sidecar.test_orphan_lookup_at("agent-a", id.clone(), proof.read_commit.clone());
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .unwrap();
    server.world.replace_test_world(world);
    *server.llm_sidecar = sidecar;
    // This isolates the post-authentication consumer. Real signature/full-result
    // validation is covered by the SDK and actual HTTP fixture, not this raw DTO.
    let result = server
        .apply_hosted_orphan_response(
            phase,
            AgentServiceIoResponse::Intent(IntentResponse {
                gameplay_submit_tick: None,
                terminal_recovery_authority: Some(Box::new(proof.clone())),
                formal_profile: None,
                execution_evidence_scope: None,
                contract_version: 1,
                correlation: proof.prefix_correlation.clone(),
                outcome: IntentOutcome::HistoryUnavailable,
            }),
        )
        .unwrap();
    assert!(matches!(result, AgentServiceProgress::Advanced));
    let crate::viewer::runtime_live::agent_service_phase::HostedServicePhase::Orphan(retained) =
        server.llm_sidecar.hosted_service_phase.as_ref().unwrap()
    else {
        panic!("original orphan phase missing")
    };
    let retained = serde_json::to_value(retained).unwrap();
    assert_eq!(retained["stage"], "failure");
    assert_eq!(
        retained["commit"],
        serde_json::to_value(&proof.read_commit).unwrap()
    );
    assert!(
        retained["terminal_authority"]
            .get("prefix_commit")
            .is_none()
    );
    assert_eq!(
        server.llm_sidecar.provider_cognition_lease("agent-a"),
        Some(lease)
    );
    assert!(server.llm_sidecar.runner.is_none());
    let _ = std::fs::remove_file(path);
}

fn current_journal_orphan_proof(
    sidecar: &RuntimeLlmSidecar,
) -> oasis7_client_api::world_service::TerminalRecoveryAuthorityV1 {
    use oasis7_client_api::world_service::*;
    let mut proof = terminal_orphan_proof(sidecar);
    proof.schema_version = 2;
    proof.prefix_commit = None;
    proof.read_commit.position = 9;
    proof.current_authenticated_journal = Some(CurrentAuthenticatedJournalV1 {
        prefix_event_id: 71,
        prefix_event_time: proof.admitted_at_tick,
        prefix_receipt: TerminalPrefixReceiptV1 {
            dispatched: true,
            request_digest: proof.request_digest.clone(),
        },
        reserve_correlation: proof.prefix_correlation.clone(),
        reserve_full_result_digest: "result".into(),
        reserve_receipt_digest: "receipt".into(),
        reserve_committed_height: 2,
        reserve_event_id: 70,
        reserve_event_time: proof.lease.reserved_at_tick,
    });
    proof
}

#[test]
fn current_journal_identity_rejects_original_lease_quote_account_time_and_signer_changes() {
    let (mut sidecar, _, _, _, path) = orphan_service_fixture();
    sidecar
        .provider_service_projection
        .as_mut()
        .unwrap()
        .canonical_agent_owner = None;
    let proof = current_journal_orphan_proof(&sidecar);
    assert!(
        sidecar
            .test_validate_orphan_terminal_identity("agent-a", &proof)
            .is_ok()
    );
    for field in [
        "quote",
        "account",
        "reserved_time",
        "lease",
        "writer",
        "manifest",
    ] {
        let mut changed = proof.clone();
        match field {
            "quote" => changed.lease.quote_digest.push_str("other"),
            "account" => changed.lease.account_id.push_str("other"),
            "reserved_time" => {
                changed.lease.reserved_at_tick += 1;
                changed
                    .current_authenticated_journal
                    .as_mut()
                    .unwrap()
                    .reserve_event_time += 1;
            }
            "lease" => changed.lease.lease_id.push_str("other"),
            "writer" => changed.writer_public_key.push_str("other"),
            "manifest" => {
                changed.current_runtime_binding.runtime_manifest_hash =
                    oasis7_agent_api::Digest32(format!("blake3:{}", "99".repeat(32)))
            }
            _ => unreachable!(),
        }
        let term_err = sidecar
            .test_validate_orphan_terminal_identity("agent-a", &changed)
            .expect_err("changed resume wake terminal identity field must be rejected");
        assert!(
            term_err.contains("orphan")
                || term_err.contains("terminal")
                || term_err.contains("signature")
                || term_err.contains("mismatch")
                || term_err.contains("lease")
                || term_err.contains("invalid"),
            "unexpected error for {field}: {term_err}"
        );
    }
    let _ = std::fs::remove_file(path);
}
