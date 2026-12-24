use super::*;

#[test]
fn committed_marker_recovery_settles_provider_lease_before_clearing_mirror() {
    // The provider fixture installs a finalized capability authority. Commit
    // validation requires the equivalent verified runtime finality binding,
    // so seed the fixture with a valid shared finality hash from the start.
    let mut world = bound_provider_lease_test_world_with_binding(
        &["agent-a"],
        "verified",
        Some(
            crate::simulator::h_v1("oasis7.test.committed-marker-finality.v1", &"finality")
                .to_string(),
        ),
    );
    let context =
        valid_test_provider_context(&world, "agent-a", "turn-committed", "request-committed");
    let lease = reserve_test_provider_lease(&mut world, &context);
    let binding = world
        .current_cognition_runtime_binding()
        .expect("Runtime cognition binding");
    let request = crate::runtime::RuntimeCognitionCommitRequestV1 {
        agent_id: context.request_context.agent_subject.clone(),
        agent_session_id: context.request_context.agent_session_id.clone(),
        agent_turn_id: context.request_context.agent_turn_id.clone(),
        decision_request_id: context.request_context.decision_request_id.clone(),
        retry_seq: context.request_context.retry_seq,
        transport_attempt: context.request_context.transport_attempt,
        request_digest: context.request_context.request_digest.to_string(),
        observation_digest: context.request_context.observation_digest.to_string(),
        context_digest:
            crate::viewer::runtime_live::control_plane::llm_sidecar::runtime_provider_context_digest(
                &context.request_context,
            ),
        capability_snapshot_hash: crate::simulator::h_v1(
            "oasis7.runtime.manifest.v1",
            &world.capability_authorization_root(),
        )
        .to_string(),
        authority_context_hash: crate::simulator::h_v1(
            "oasis7.runtime.authority-context.v1",
            &world.capability_authorization_root(),
        )
        .to_string(),
        captured_base_binding: crate::runtime::RuntimeCognitionBaseBindingV1 {
            world_id: binding.world_id,
            branch_id: binding.branch_id,
            finality_epoch: binding.finality_epoch,
            finality_block_hash: binding.finality_block_hash.map(|hash| hash.to_string()),
            finality_status: binding.finality_status,
            base_tick: binding.base_tick,
            base_world_hash: binding.base_world_hash.to_string(),
            reorg_epoch: binding.reorg_epoch,
            runtime_manifest_hash: binding.runtime_manifest_hash.to_string(),
        },
    };
    let mut response = crate::runtime::RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator:
            crate::runtime::RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.to_string(),
        context_version: crate::runtime::RuntimeCognitionResponseArtifactV1::CONTEXT_VERSION,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: request.retry_seq,
        transport_attempt: request.transport_attempt,
        request_digest: request.request_digest.clone(),
        response_digest: crate::simulator::h_v1(
            "oasis7.test.committed-marker-response.v1",
            &"response",
        )
        .to_string(),
        artifact_digest: String::new(),
    };
    response.refresh_artifact_digest();
    world
        .commit_cognition_action(
            request,
            RuntimeAction::MoveAgent {
                agent_id: "agent-a".to_string(),
                to: GeoPos::new(1, 1, 0),
            },
            response,
        )
        .expect("commit Runtime provider response");

    let path = std::env::temp_dir().join(format!(
        "oasis7-provider-committed-lease-recovery-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let mut first = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    first.configure_provider_lineage_store(path.clone());
    first.provider_agent_ids.insert("agent-a".to_string());
    first
        .provider_active_turns
        .insert("agent-a".to_string(), context.clone());
    first
        .provider_contexts
        .insert("agent-a".to_string(), context.clone());
    first
        .provider_cognition_leases
        .insert("agent-a".to_string(), lease.clone());
    let provider_response = crate::simulator::DecisionResponse::wait("recovery-provider");
    let cognition =
        crate::viewer::runtime_live::control_plane::llm_sidecar::RuntimeProviderActionContext {
            request: context.clone(),
            response: crate::simulator::ContinuousAgentResponseContextV1 {
                response_digest: crate::simulator::cognition_response_digest(&provider_response),
                base_decision_response: provider_response,
                context_discriminator: crate::simulator::CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR
                    .to_string(),
                context_version: crate::simulator::CONTINUOUS_AGENT_CONTEXT_VERSION,
                agent_session_id: context.request_context.agent_session_id.clone(),
                agent_turn_id: context.request_context.agent_turn_id.clone(),
                decision_request_id: context.request_context.decision_request_id.clone(),
                retry_seq: context.request_context.retry_seq,
                transport_attempt: context.request_context.transport_attempt,
                request_digest: context.request_context.request_digest.clone(),
            },
            cognition_lease: Some(lease.clone()),
            memory_write_intents: vec![crate::simulator::MemoryWriteIntent {
                scope: "provider-recovery".to_string(),
                summary: "restore committed memory intent".to_string(),
                tags: vec!["crash".to_string()],
            }],
            provider_original_material_refs: None,
            provider_response_context_lease: None,
        };
    first
        .provider_raw_outcomes
        .push(queued_tests::wait_raw_fixture(1, &cognition));
    first.provider_held_decisions.insert(
        "agent-a".to_string(),
        async_support::RuntimeLlmDecision {
            agent_id: "agent-a".to_string(),
            decision: AgentDecision::Act(oasis7_simulator::Action::MoveAgent {
                agent_id: "agent-a".to_string(),
                to: "loc-recovery".to_string(),
            }),
            decision_trace: None,
            cognition: Some(cognition),
            memory_write_intents: vec![crate::simulator::MemoryWriteIntent {
                scope: "provider-recovery".to_string(),
                summary: "restore committed memory intent".to_string(),
                tags: vec!["crash".to_string()],
            }],
            continuation_admitted: false,
        },
    );
    first
        .persist_provider_lineage()
        .expect("persist committed lease recovery checkpoint");

    let mut restored = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    restored.configure_provider_lineage_store(path.clone());
    restored
        .restore_provider_lineage(&world)
        .expect("restore committed lease recovery checkpoint");
    assert!(
        restored.provider_cognition_leases.contains_key("agent-a"),
        "commit-marker recovery must retain the lease until Runtime settlement"
    );
    let recovered_pending = restored
        .pending_actions
        .values()
        .find(|pending| pending.agent_id == "agent-a")
        .expect("commit-marker recovery must rebuild the pre-track action");
    assert_eq!(restored.provider_raw_outcomes.len(), 1);
    assert_eq!(
        recovered_pending
            .cognition
            .as_ref()
            .expect("recovered cognition context")
            .memory_write_intents
            .first()
            .map(|intent| intent.summary.as_str()),
        Some("restore committed memory intent"),
        "pre-track recovery must retain receipt-gated memory intent"
    );
    assert_eq!(
        world
            .cognition_economy()
            .expect("read economy before recovery settlement")
            .leases
            .get(lease.lease_id.as_str())
            .expect("committed lease")
            .status,
        crate::runtime::CognitionLeaseStatusV1::Reserved
    );
    restored
        .settle_committed_provider_cognition_leases(&mut world)
        .expect("committed marker must settle the exact Runtime lease");
    assert!(
        restored.provider_cognition_leases.is_empty(),
        "lease mirror is cleared only after settlement succeeds"
    );
    assert!(
        restored
            .pending_actions
            .values()
            .any(|pending| { pending.agent_id == "agent-a" && pending.cognition.is_some() }),
        "settlement must retain the recovery bridge until feedback finalization"
    );
    let economy = world
        .cognition_economy()
        .expect("read economy after recovery settlement");
    assert_eq!(
        economy
            .leases
            .get(lease.lease_id.as_str())
            .expect("settled lease")
            .status,
        crate::runtime::CognitionLeaseStatusV1::Settled
    );
    assert_eq!(
        economy
            .receipts
            .values()
            .filter(|receipt| receipt.lease_id == lease.lease_id && receipt.operation == "settle")
            .count(),
        1,
        "recovery settlement must emit exactly one receipt"
    );
    let checkpoint: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&path).expect("read settled lease recovery checkpoint"),
    )
    .expect("decode settled lease recovery checkpoint");
    assert!(
        checkpoint["provider_cognition_leases"]
            .as_object()
            .is_some_and(serde_json::Map::is_empty),
        "settled recovery must durably clear the sidecar lease mirror"
    );
    queued_tests::assert_committed_raw_release(&mut restored, &mut world, &path);
    let _ = std::fs::remove_file(path);
}

#[test]
fn provider_lease_release_fences_cross_request_without_economic_mutation() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let old_context = valid_test_provider_context(&world, "agent-a", "turn-old", "request-old");
    let new_context = valid_test_provider_context(&world, "agent-a", "turn-new", "request-new");
    let old_lease = reserve_test_provider_lease(&mut world, &old_context);
    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar
        .provider_contexts
        .insert("agent-a".to_string(), new_context);
    sidecar
        .provider_cognition_leases
        .insert("agent-a".to_string(), old_lease);
    sidecar.provider_wait_until.insert("agent-a".to_string(), 0);
    let economy_before = world
        .cognition_economy()
        .expect("read economy before release");

    let error = sidecar
        .release_due_provider_waits(&mut world)
        .expect_err("cross-request lease must be rejected before release");
    assert!(error.contains("cognition lease identity mismatch"));
    assert_eq!(
        world
            .cognition_economy()
            .expect("read economy after release"),
        economy_before,
        "identity rejection must not emit a Runtime economic receipt"
    );
    assert!(
        sidecar.provider_cognition_leases.contains_key("agent-a"),
        "rejected lease remains available for durable recovery inspection"
    );
}

#[test]
fn pre_io_release_failure_retains_and_fences_lease_mirror() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let context = valid_test_provider_context(&world, "agent-a", "turn-pre-io", "request-pre-io");
    let lease = reserve_test_provider_lease(&mut world, &context);
    world
        .release_cognition_lease(lease.lease_id.as_str())
        .expect("close Runtime lease to inject a release fault");
    let mut fault_lease = lease.clone();
    fault_lease.lease_id = "missing-pre-io-lease".to_string();

    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar
        .provider_contexts
        .insert("agent-a".to_string(), context.clone());
    sidecar
        .provider_cognition_leases
        .insert("agent-a".to_string(), fault_lease.clone());
    let error = sidecar
        .release_provider_lease_before_io_or_fence(&mut world, "agent-a", &context, &fault_lease)
        .expect_err("closed Runtime lease must exercise the pre-I/O release fault path");
    assert!(error.contains("release before provider I/O failed"));
    assert!(
        sidecar.provider_cognition_leases.contains_key("agent-a"),
        "failed pre-I/O release must retain the exact lease mirror"
    );
    assert!(
        sidecar.provider_recovery_pending.contains_key("agent-a"),
        "failed pre-I/O release must install a durable recovery fence"
    );
    assert!(sidecar.provider_transport_exhausted.contains("agent-a"));
    assert_eq!(
        world
            .cognition_economy()
            .expect("read economy after injected release fault")
            .receipts
            .values()
            .filter(|receipt| receipt.lease_id == lease.lease_id && receipt.operation == "release")
            .count(),
        1,
        "the failed second release must not add an economic receipt"
    );
}

#[test]
fn provider_lease_reserve_fences_stale_runtime_binding_without_economic_mutation() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let mut context = valid_test_provider_context(&world, "agent-a", "turn-stale", "request-stale");
    context.request_context.runtime_binding.branch_id = "stale-branch".to_string();
    context.request_context.request_digest = context.request_context.request_digest();
    context.turn_context.request_digest = context.request_context.request_digest.clone();
    let economy_before = world
        .cognition_economy()
        .expect("read economy before stale reserve");

    let error = crate::viewer::runtime_live::control_plane::llm_sidecar::async_support::reserve_provider_cognition_lease(
        &mut world,
        &context,
    )
        .expect_err("stale Runtime binding must be rejected before reserve");
    assert!(error.contains("Runtime binding changed before lease reserve"));
    assert_eq!(
        world
            .cognition_economy()
            .expect("read economy after stale reserve"),
        economy_before,
        "stale binding rejection must not reserve balance or emit a receipt"
    );
}

#[test]
fn malformed_runtime_wake_projection_fences_provider_dispatch_and_persists_recovery() {
    let path = std::env::temp_dir().join(format!(
        "oasis7-viewer-provider-lineage-runtime-wake-fence-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let valid_world = RuntimeWorld::default();
    let mut snapshot = valid_world.snapshot();
    snapshot.cognition["scheduler_state"] = serde_json::json!({
        "schema_version": "scheduler.v1",
        "in_flight": "malformed"
    });
    let mut malformed_world =
        oasis7_runtime_host::world::from_snapshot(snapshot, valid_world.journal().clone())
            .expect("malformed scheduler projection remains loadable for adapter fault injection");

    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar.configure_provider_lineage_store(path.clone());
    sidecar.provider_agent_ids.insert("agent-0".to_string());
    sidecar.hydrate_provider_lineage(&malformed_world);

    let recovery_reason = sidecar
        .provider_lineage_recovery_pending
        .as_deref()
        .expect("unreadable Runtime wake projection must retain a recovery fence")
        .to_string();
    assert!(recovery_reason.contains("Runtime cognition wake read failed"));
    assert!(
        !sidecar.provider_lineage_hydrated,
        "wake projection failure must not be marked as successfully hydrated"
    );
    let checkpoint: serde_json::Value = serde_json::from_slice(
        &std::fs::read(&path).expect("read persisted wake projection recovery fence"),
    )
    .expect("decode persisted wake projection recovery fence");
    assert_eq!(
        checkpoint["provider_lineage_recovery_pending"],
        serde_json::json!(recovery_reason)
    );

    let facts = AgentObservationView::empty();
    let error = sidecar
        .prepare_provider_request_contexts(&mut malformed_world, &facts, "fault-world")
        .expect_err("provider admission must stop behind the Runtime recovery fence");
    assert!(error.contains("provider lineage recovery fenced"));

    let mut restarted = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    restarted.configure_provider_lineage_store(path.clone());
    restarted.hydrate_provider_lineage(&malformed_world);
    assert!(
        restarted
            .provider_lineage_recovery_pending
            .as_deref()
            .is_some_and(|reason| reason.contains("Runtime cognition wake read failed")),
        "restart must retain an actionable recovery reason"
    );
    assert!(
        restarted.provider_lineage_hydrated,
        "restart may mark the persisted recovery fence hydrated, but admission remains blocked"
    );

    let _ = std::fs::remove_file(path);
}

#[test]
fn provider_lineage_restore_terminalizes_exhausted_orphan_without_retry_loop() {
    let path = std::env::temp_dir().join(format!(
        "oasis7-viewer-provider-lineage-exhausted-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let mut first = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    first.configure_provider_lineage_store(path.clone());
    let context = test_provider_context(
        "agent-0",
        "turn-exhausted",
        "request-exhausted",
        MAX_PROVIDER_TRANSPORT_ATTEMPTS,
    );
    first
        .provider_contexts
        .insert("agent-0".to_string(), context.clone());
    first
        .provider_active_turns
        .insert("agent-0".to_string(), context);
    first.provider_agent_ids.insert("agent-0".to_string());
    first
        .persist_provider_lineage()
        .expect("persist exhausted provider lineage");

    let mut restored = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    restored.configure_provider_lineage_store(path.clone());
    restored
        .restore_provider_lineage(&RuntimeWorld::default())
        .expect("restore exhausted provider lineage");

    assert!(!restored.provider_active_turns.contains_key("agent-0"));
    assert!(!restored.provider_retry_contexts.contains_key("agent-0"));
    assert!(restored.provider_transport_exhausted.contains("agent-0"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn provider_lineage_restore_quarantines_missing_or_mismatched_active_identity() {
    let path = std::env::temp_dir().join(format!(
        "oasis7-viewer-provider-lineage-quarantine-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let mut first = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    first.configure_provider_lineage_store(path.clone());
    let context = test_provider_context("agent-missing", "turn-missing", "request-missing", 1);
    first
        .provider_active_turns
        .insert("agent-missing".to_string(), context.clone());
    first.provider_agent_ids.insert("agent-missing".to_string());
    let mut mismatched = context.clone();
    mismatched.request_context.agent_turn_id = "turn-newer".to_string();
    mismatched.turn_context.agent_turn_id = "turn-newer".to_string();
    first
        .provider_contexts
        .insert("agent-mismatch".to_string(), mismatched.clone());
    first
        .provider_active_turns
        .insert("agent-mismatch".to_string(), context);
    first
        .provider_agent_ids
        .insert("agent-mismatch".to_string());
    first
        .persist_provider_lineage()
        .expect("persist quarantined provider lineage");

    let mut restored = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    restored.configure_provider_lineage_store(path.clone());
    restored
        .restore_provider_lineage(&RuntimeWorld::default())
        .expect("restore quarantined provider lineage");

    assert!(!restored.provider_active_turns.contains_key("agent-missing"));
    assert!(
        !restored
            .provider_active_turns
            .contains_key("agent-mismatch")
    );
    assert_eq!(
        restored
            .provider_recovery_pending
            .get("agent-missing")
            .map(|record| record.reason.as_str()),
        Some("active_context_missing")
    );
    assert_eq!(
        restored
            .provider_recovery_pending
            .get("agent-mismatch")
            .map(|record| record.reason.as_str()),
        Some("active_context_identity_mismatch")
    );
    assert!(
        restored
            .provider_transport_exhausted
            .contains("agent-missing"),
        "missing active identity must enter the durable Runtime terminalization path"
    );
    assert!(
        restored
            .provider_transport_exhausted
            .contains("agent-mismatch"),
        "mismatched active identity must enter the durable Runtime terminalization path"
    );
    assert!(restored.provider_contexts.contains_key("agent-mismatch"));
    assert!(
        !restored
            .provider_retry_contexts
            .contains_key("agent-mismatch")
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn provider_lineage_hydrates_sequences_and_session_from_runtime_projection() {
    let mut world = RuntimeWorld::default();
    world
        .enqueue_runtime_feedback(oasis7_agent_api::FeedbackEnvelopeV1 {
            feedback_id: "runtime-feedback:agent-0:7".to_string(),
            feedback_seq: 7,
            agent_subject: "agent-0".to_string(),
            agent_session_id: "persisted-session".to_string(),
            agent_turn_id: "persisted-session-turn-12".to_string(),
            decision_request_id: "persisted-session-request-12".to_string(),
            candidate_action_id: None,
            runtime_receipt_id: None,
            status: "rejected".to_string(),
            request_digest: crate::simulator::h_v1(
                "oasis7.cognition.request.v1",
                &"persisted-session-request-12",
            ),
            reject_reason: Some("no_effect".to_string()),
            provenance: "runtime_authoritative".to_string(),
        })
        .expect("persist feedback lineage");

    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar.hydrate_provider_lineage(&world);

    assert_eq!(
        sidecar
            .provider_session_ids
            .get("agent-0")
            .map(String::as_str),
        Some("persisted-session")
    );
    assert_eq!(sidecar.provider_context_seq.get("agent-0"), Some(&2));
    assert_eq!(sidecar.provider_feedback_seq.get("agent-0"), Some(&8));
}
