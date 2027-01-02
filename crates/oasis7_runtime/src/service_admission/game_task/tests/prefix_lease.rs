//! A prepared lifecycle prefix may survive ordinary progress, never authority drift.
use super::*;

fn prepared() -> (World, String, SchedulerIntentV1) {
    let (mut world, owner, delegate, initial) = boot();
    let accepted = execute(
        &world,
        executor_request(
            &owner,
            &initial,
            "lease-bind",
            bind(&delegate, 1, "lease-executor"),
        ),
        &[],
        3,
    );
    world.record_world_service_result(accepted).unwrap();
    let fence = GameTaskFenceV1::from_control(&current_control(&world, "agent").unwrap().unwrap());
    let authority = world.canonical_native_task_authority(&fence).unwrap();
    let intent = SchedulerIntentV1 {
        agent_id: "agent".into(),
        request_id: "lease-decision".into(),
        delegation_generation: 1,
        task_prefix_binding_revision: 1,
        captured_base_binding: world.current_cognition_base_binding().unwrap(),
        operation: SchedulerOperationV1::TaskProviderPrefix {
            context: TaskContextIdentityV1 {
                authority_mode: Some(
                    oasis7_agent_api::game::TaskContextAuthorityModeV1::NativeExecutorV1,
                ),
                native_authorization_root: Some(authority.native_authorization_root),
                schema_revision: 2,
                fence,
                agent_session_id: "lease-session".into(),
                agent_turn_id: "lease-turn".into(),
                decision_request_id: "lease-decision".into(),
                retry_seq: 1,
                transport_attempt: 1,
                request_commitment: format!("blake3:{}", "11".repeat(32)),
                context_commitment: format!("blake3:{}", "22".repeat(32)),
                provider_invocation_commitment: format!("blake3:{}", "33".repeat(32)),
                valid_until_tick: DecimalU64(authority.valid_until_tick),
            },
        },
    };
    (world, delegate, intent)
}

fn advance_to(world: &mut World, tick: u64) {
    while world.state().time < tick {
        world.step().unwrap();
    }
}

#[cfg(feature = "test_tier_full")]
fn reject_unchanged(world: &mut World, private: &str, intent: SchedulerIntentV1) {
    let before = world.snapshot();
    let error = world
        .apply_authenticated_scheduler(sign_read_request("scheduler", intent, private).unwrap());
    assert_prefix_lease_err(&error, "invalid prefix unexpectedly accepted");
    assert_eq!(world.snapshot(), before, "rejection must be transactional");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_accepts_progress_and_original_expiry_boundary() {
    let (base_world, base_private, base_intent) = prepared();
    for elapsed in [1, 16] {
        let (mut world, private, intent) = (
            base_world.clone(),
            base_private.clone(),
            base_intent.clone(),
        );
        let captured = intent.captured_base_binding.base_tick;
        advance_to(&mut world, captured + elapsed);
        assert_ne!(
            world.current_cognition_base_binding().unwrap(),
            intent.captured_base_binding
        );
        world
            .apply_authenticated_scheduler(
                sign_read_request("scheduler", intent, &private).unwrap(),
            )
            .expect("ordinary progress inside the original lease must admit the prefix");
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_rejects_expired_and_future_capture_without_mutation() {
    let (mut world, private, intent) = prepared();
    advance_to(&mut world, intent.captured_base_binding.base_tick + 17);
    reject_unchanged(&mut world, &private, intent);
    let (mut world, private, mut intent) = prepared();
    intent.captured_base_binding.base_tick += 1;
    reject_unchanged(&mut world, &private, intent);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_rejects_authority_drift_without_mutation() {
    for field in [
        "world",
        "branch",
        "finality_epoch",
        "finality_hash",
        "finality_status",
        "reorg",
        "manifest",
    ] {
        let (mut world, private, mut intent) = prepared();
        advance_to(&mut world, intent.captured_base_binding.base_tick + 1);
        let base = &mut intent.captured_base_binding;
        match field {
            "world" => base.world_id = "other-world".into(),
            "branch" => base.branch_id = "other-branch".into(),
            "finality_epoch" => base.finality_epoch += 1,
            "finality_hash" => {
                base.finality_block_hash = Some(format!("blake3:{}", "44".repeat(32)))
            }
            "finality_status" => base.finality_status = "suspended".into(),
            "reorg" => base.reorg_epoch += 1,
            "manifest" => base.runtime_manifest_hash = format!("blake3:{}", "55".repeat(32)),
            _ => unreachable!(),
        }
        reject_unchanged(&mut world, &private, intent);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_rejects_same_tick_hash_and_invalid_binding() {
    let (base_world, base_private, base_intent) = prepared();
    for invalid_digest in [false, true] {
        let (mut world, private, mut intent) = (
            base_world.clone(),
            base_private.clone(),
            base_intent.clone(),
        );
        intent.captured_base_binding.base_world_hash = if invalid_digest {
            "invalid-digest".into()
        } else {
            format!("blake3:{}", "77".repeat(32))
        };
        if invalid_digest {
            advance_to(&mut world, intent.captured_base_binding.base_tick + 1);
        }
        reject_unchanged(&mut world, &private, intent);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_rejects_extension_and_overflow() {
    let (base_world, base_private, base_intent) = prepared();
    for overflow in [false, true] {
        let (mut world, private, mut intent) = (
            base_world.clone(),
            base_private.clone(),
            base_intent.clone(),
        );
        let SchedulerOperationV1::TaskProviderPrefix { context } = &mut intent.operation else {
            unreachable!()
        };
        if overflow {
            intent.captured_base_binding.base_tick = u64::MAX;
            context.valid_until_tick = DecimalU64(u64::MAX);
        } else {
            context.valid_until_tick.0 += 1;
            advance_to(&mut world, intent.captured_base_binding.base_tick + 1);
        }
        reject_unchanged(&mut world, &private, intent);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_rejects_changed_fence_and_native_root_without_mutation() {
    let (base_world, base_private, base_intent) = prepared();
    for change_root in [false, true] {
        let (mut world, private, mut intent) = (
            base_world.clone(),
            base_private.clone(),
            base_intent.clone(),
        );
        advance_to(&mut world, intent.captured_base_binding.base_tick + 1);
        let SchedulerOperationV1::TaskProviderPrefix { context } = &mut intent.operation else {
            unreachable!()
        };
        if change_root {
            context.native_authorization_root = Some(format!("blake3:{}", "66".repeat(32)));
        } else {
            context.fence.executor_epoch.0 += 1;
        }
        reject_unchanged(&mut world, &private, intent);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn non_task_prefix_scheduler_keeps_exact_base_check() {
    let (mut world, private, mut intent) = prepared();
    intent.task_prefix_binding_revision = 0;
    intent.operation = SchedulerOperationV1::ReleaseLease {
        lease_id: "missing-lease".into(),
    };
    advance_to(&mut world, intent.captured_base_binding.base_tick + 1);
    let before = world.snapshot();
    let error = world
        .apply_authenticated_scheduler(sign_read_request("scheduler", intent, &private).unwrap())
        .unwrap_err();
    assert_eq!(error, "scheduler base binding changed");
    assert_eq!(world.snapshot(), before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn legacy_task_prefix_retains_exact_base_and_omitted_revision_decodes_as_zero() {
    let (mut world, private, mut intent) = prepared();
    intent.task_prefix_binding_revision = 0;
    let encoded = serde_json::to_value(&intent).unwrap();
    assert!(encoded.get("task_prefix_binding_revision").is_none());
    let decoded: SchedulerIntentV1 = serde_json::from_value(encoded).unwrap();
    assert_eq!(decoded.task_prefix_binding_revision, 0);
    assert_eq!(decoded, intent);
    advance_to(&mut world, intent.captured_base_binding.base_tick + 1);
    let before = world.snapshot();
    let error = world
        .apply_authenticated_scheduler(sign_read_request("scheduler", decoded, &private).unwrap())
        .unwrap_err();
    assert_eq!(error, "scheduler base binding changed");
    assert_eq!(world.snapshot(), before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_lease_does_not_replace_an_active_context() {
    let (mut world, private, intent) = prepared();
    let signed = sign_read_request("scheduler", intent.clone(), &private).unwrap();
    let receipt = world.apply_authenticated_scheduler(signed.clone()).unwrap();
    let payload = WorldServicePayloadV1::Scheduler(signed);
    world
        .record_world_service_result(CanonicalIntentResultV1 {
            request: SubmitIntentRequest {
                contract_version: 1,
                correlation: derive_correlation(
                    WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "fixture".into(),
                    },
                    &payload,
                )
                .unwrap(),
                deadline_unix_ms: None,
                signed_payload: payload,
            },
            action_id: 4,
            committed_height: 4,
            receipt,
            rejected: None,
        })
        .unwrap();
    let mut next = intent;
    next.request_id = "competing-decision".into();
    let SchedulerOperationV1::TaskProviderPrefix { context } = &mut next.operation else {
        unreachable!()
    };
    context.decision_request_id = next.request_id.clone();
    context.agent_turn_id = "competing-turn".into();
    advance_to(&mut world, next.captured_base_binding.base_tick + 1);
    let before = world.snapshot();
    let error = world
        .apply_authenticated_scheduler(sign_read_request("scheduler", next, &private).unwrap())
        .unwrap_err();
    assert_eq!(error, "task already has an active context");
    assert_eq!(world.snapshot(), before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_prefix_revision_rejects_unknown_and_non_prefix_opt_in() {
    let (base_world, base_private, base_intent) = prepared();
    for (revision, prefix) in [(2, true), (u16::MAX, true), (1, false)] {
        let (mut world, private, mut intent) = (
            base_world.clone(),
            base_private.clone(),
            base_intent.clone(),
        );
        intent.task_prefix_binding_revision = revision;
        if !prefix {
            intent.operation = SchedulerOperationV1::ReleaseLease {
                lease_id: "missing".into(),
            };
        }
        let before = world.snapshot();
        let error = world
            .apply_authenticated_scheduler(
                sign_read_request("scheduler", intent, &private).unwrap(),
            )
            .unwrap_err();
        assert_eq!(error, "unsupported task prefix binding revision");
        assert_eq!(world.snapshot(), before);
    }
}

fn prepared_task_cognition_commit() -> (World, String, TaskContextIdentityV1, CognitionIntentV1) {
    let (mut world, private, context, cognition, prefix) = staged_task_cognition_commit();
    world.record_world_service_result(prefix).unwrap();
    (world, private, context, cognition)
}

fn staged_task_cognition_commit() -> (
    World,
    String,
    TaskContextIdentityV1,
    CognitionIntentV1,
    CanonicalIntentResultV1,
) {
    let (mut world, private, intent) = prepared();
    let signed_prefix = sign_read_request("scheduler", intent.clone(), &private).unwrap();
    let receipt = world
        .apply_authenticated_scheduler(signed_prefix.clone())
        .unwrap();
    let payload = WorldServicePayloadV1::Scheduler(signed_prefix.clone());
    let prefix = CanonicalIntentResultV1 {
        request: SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(
                WorldIdentity {
                    world_id: "world".into(),
                    genesis_digest: "fixture".into(),
                },
                &payload,
            )
            .unwrap(),
            deadline_unix_ms: None,
            signed_payload: payload,
        },
        action_id: 4,
        committed_height: 4,
        receipt,
        rejected: None,
    };
    let mut captured = world.clone();
    captured
        .record_world_service_result(prefix.clone())
        .unwrap();
    let SchedulerOperationV1::TaskProviderPrefix { context } = intent.operation else {
        unreachable!()
    };
    let cognition = task_cognition_intent(
        &captured,
        &context,
        Action::MoveAgent {
            agent_id: "agent".into(),
            to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
        },
        &signed_prefix.subject_public_key,
    )
    .unwrap();
    (world, private, context, cognition, prefix)
}

fn cognition_result(
    signed: &SignedReadRequest<CognitionIntentV1>,
    receipt: serde_json::Value,
) -> CanonicalIntentResultV1 {
    let payload = WorldServicePayloadV1::Cognition(signed.clone());
    let fence = signed.request.task_fence.as_ref().unwrap();
    CanonicalIntentResultV1 {
        request: SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(
                WorldIdentity {
                    world_id: fence.world_id.clone(),
                    genesis_digest: fence.genesis_digest.clone(),
                },
                &payload,
            )
            .unwrap(),
            deadline_unix_ms: None,
            signed_payload: payload,
        },
        action_id: 5,
        committed_height: 5,
        receipt,
        rejected: None,
    }
}

#[test]
fn task_fenced_cognition_commit_succeeds_across_ticks_within_lease_and_replays() {
    let (base_world, base_private, base_context, base_cognition) = prepared_task_cognition_commit();
    for elapsed in [1, 5] {
        let (mut world, private, context, cognition) = (
            base_world.clone(),
            base_private.clone(),
            base_context.clone(),
            base_cognition.clone(),
        );
        let captured_tick = cognition.request.captured_base_binding.base_tick;
        assert!(captured_tick + elapsed <= context.valid_until_tick.0);
        advance_to(&mut world, captured_tick + elapsed);
        assert_ne!(
            world.current_cognition_base_binding().unwrap(),
            cognition.request.captured_base_binding
        );
        let signed = sign_read_request("cognition", cognition, &private).unwrap();
        let first = world
            .commit_authenticated_cognition_disposition_staged(signed.clone(), &[])
            .expect("task-fenced MoveAgent within lease window must commit");
        let crate::cognition_disposition::AuthenticatedCognitionDisposition::Committed(
            first_receipt,
        ) = first
        else {
            panic!("expected committed disposition for elapsed={elapsed}");
        };
        assert_eq!(
            world.state().agents["agent"].state.pos,
            oasis7_agent_api::world_action::GeoPos::new(1, 0, 0)
        );
        // The execution bridge finalizes the canonical result after the commit.
        world
            .record_world_service_result(cognition_result(&signed, first_receipt.clone()))
            .unwrap();
        // Exact replay on a subsequent tick must return the original receipt idempotently.
        advance_to(&mut world, captured_tick + elapsed + 1);
        let before = world.snapshot();
        agent_authority::validate_cognition(&world, &signed).unwrap();
        let replay = world
            .commit_authenticated_cognition_disposition_staged(signed, &[])
            .expect("exact replay of committed task-fenced action must succeed");
        let crate::cognition_disposition::AuthenticatedCognitionDisposition::Committed(
            replay_receipt,
        ) = replay
        else {
            panic!("expected committed replay disposition for elapsed={elapsed}");
        };
        assert_eq!(replay_receipt, first_receipt);
        assert_eq!(world.snapshot(), before);
    }
}

fn reject_replay(
    world: &mut World,
    signed: &SignedReadRequest<CognitionIntentV1>,
    staged: &[CanonicalIntentResultV1],
) {
    let before = world.snapshot();
    assert_prefix_lease_err(
        &agent_authority::validate_cognition_staged(world, signed, staged),
        "agent_authority::validate_cognition_staged(world, signed, staged)",
    );
    assert_prefix_lease_err(
        &world.commit_authenticated_cognition_disposition_staged(signed.clone(), staged),
        "world .commit_authenticated_cognition_disposition_staged(signed.clone...",
    );
    assert_eq!(world.snapshot(), before);
}

#[test]
fn staged_prefix_admits_fresh_cognition_but_cannot_prove_a_past_lease() {
    let (mut world, private, _, cognition, prefix) = staged_task_cognition_commit();
    let captured = cognition.request.captured_base_binding.base_tick;
    advance_to(&mut world, captured + 1);
    let signed = sign_read_request("cognition", cognition, &private).unwrap();
    let staged = std::slice::from_ref(&prefix);
    let crate::cognition_disposition::AuthenticatedCognitionDisposition::Committed(receipt) = world
        .commit_authenticated_cognition_disposition_staged(signed.clone(), staged)
        .expect("same-block prefix can admit fresh cognition")
    else {
        panic!("missing first commit")
    };
    world
        .record_world_service_result(cognition_result(&signed, receipt))
        .unwrap();
    reject_replay(&mut world, &signed, staged);
}

#[test]
fn task_replay_requires_original_success_current_signer_and_live_lease() {
    let (mut world, private, context, cognition) = prepared_task_cognition_commit();
    let captured = cognition.request.captured_base_binding.base_tick;
    advance_to(&mut world, captured + 1);
    let signed = sign_read_request("cognition", cognition.clone(), &private).unwrap();
    let crate::cognition_disposition::AuthenticatedCognitionDisposition::Committed(receipt) = world
        .commit_authenticated_cognition_disposition_staged(signed.clone(), &[])
        .unwrap()
    else {
        panic!("missing first commit")
    };
    let result = cognition_result(&signed, receipt);
    reject_replay(&mut world, &signed, &[]);
    reject_replay(&mut world, &signed, std::slice::from_ref(&result));

    for rejected in [false, true] {
        let mut invalid = result.clone();
        if rejected {
            invalid.rejected = Some("rejected".into());
            invalid.receipt = serde_json::Value::Null;
        } else {
            invalid.receipt["feedback"]["feedback_seq"] = 42.into();
        }
        let mut candidate = world.clone();
        candidate.record_world_service_result(invalid).unwrap();
        reject_replay(&mut candidate, &signed, &[]);
    }

    world.record_world_service_result(result).unwrap();
    let mut forged = signed.clone();
    forged.signature_hex = "00".repeat(64);
    reject_replay(&mut world, &forged, &[]);
    let other = sign_read_request("cognition", cognition.clone(), &hex::encode([73; 32])).unwrap();
    reject_replay(&mut world, &other, &[]);
    let mut changed = cognition;
    changed.request.captured_base_binding.base_world_hash = format!("blake3:{}", "66".repeat(32));
    let changed = sign_read_request("cognition", changed, &private).unwrap();
    reject_replay(&mut world, &changed, &[]);

    let mut rotated = world.clone();
    let (_, owner) = fixture();
    delegated(&mut rotated, &owner, 2, 2, &hex::encode([73; 32]));
    reject_replay(&mut rotated, &signed, &[]);
    advance_to(&mut world, context.valid_until_tick.0 + 1);
    reject_replay(&mut world, &signed, &[]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_fenced_cognition_commit_fails_closed_when_lease_expired() {
    let (mut world, private, context, cognition) = prepared_task_cognition_commit();
    advance_to(&mut world, context.valid_until_tick.0 + 1);
    let before = world.snapshot();
    let signed = sign_read_request("cognition", cognition, &private).unwrap();
    let error = world
        .commit_authenticated_cognition_disposition_staged(signed, &[])
        .err()
        .expect("expired task lease must fail closed");
    assert!(
        error.contains("cognition_task_fenced") || error.contains("expired"),
        "{error}"
    );
    assert_eq!(world.snapshot(), before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_fenced_cognition_commit_fails_closed_on_authority_drift_and_future_tick() {
    for case in [
        "reorg_epoch",
        "branch_id",
        "finality_epoch",
        "finality_block_hash",
        "finality_status_suspended",
        "finality_status_reorged",
        "finality_status_verified",
        "runtime_manifest_hash",
        "future_tick",
        "same_tick_world_hash",
    ] {
        let (mut world, private, _context, mut cognition) = prepared_task_cognition_commit();
        let captured_tick = cognition.request.captured_base_binding.base_tick;
        if case != "same_tick_world_hash" {
            advance_to(&mut world, captured_tick + 1);
        }
        let base = &mut cognition.request.captured_base_binding;
        match case {
            "reorg_epoch" => base.reorg_epoch += 1,
            "branch_id" => base.branch_id = "forked-branch".into(),
            "finality_epoch" => base.finality_epoch += 1,
            "finality_block_hash" => {
                base.finality_block_hash = Some(format!("blake3:{}", "44".repeat(32)));
            }
            "finality_status_suspended" => base.finality_status = "suspended".into(),
            "finality_status_reorged" => base.finality_status = "reorged".into(),
            "finality_status_verified" => {
                if base.finality_status == "verified" {
                    base.finality_status = "pending".into();
                } else {
                    base.finality_status = "verified".into();
                    base.finality_block_hash = Some(format!("blake3:{}", "44".repeat(32)));
                }
            }
            "runtime_manifest_hash" => {
                base.runtime_manifest_hash = format!("blake3:{}", "55".repeat(32));
            }
            "future_tick" => base.base_tick = world.state().time + 1,
            "same_tick_world_hash" => {
                base.base_world_hash = format!("blake3:{}", "77".repeat(32));
            }
            _ => unreachable!(),
        }
        let signed = sign_read_request("cognition", cognition, &private).unwrap();
        let disposition = world
            .commit_authenticated_cognition_disposition_staged(signed, &[])
            .unwrap_or_else(|err| panic!("case {case} returned unexpected error: {err}"));
        assert!(
            matches!(
                disposition,
                crate::cognition_disposition::AuthenticatedCognitionDisposition::RejectedStale(_)
            ),
            "case {case} must fail closed as RejectedStale"
        );
        assert_eq!(
            world.state().agents["agent"].state.pos,
            oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            "case {case} must not mutate agent position"
        );
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn legacy_non_task_fenced_cognition_still_rejects_on_one_tick_drift() {
    let (mut world, _, _, _) = boot();
    let captured = world.current_cognition_base_binding().unwrap();
    let request = crate::RuntimeCognitionCommitRequestV1 {
        agent_id: "agent".into(),
        agent_session_id: "legacy-session".into(),
        agent_turn_id: "legacy-turn".into(),
        decision_request_id: "legacy-decision".into(),
        retry_seq: 1,
        transport_attempt: 1,
        captured_base_binding: captured.clone(),
        capability_snapshot_hash: format!("blake3:{}", "aa".repeat(32)),
        authority_context_hash: format!("blake3:{}", "bb".repeat(32)),
        observation_digest: format!("blake3:{}", "cc".repeat(32)),
        context_digest: format!("blake3:{}", "dd".repeat(32)),
        request_digest: format!("blake3:{}", "ee".repeat(32)),
    };
    let mut artifact = crate::RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: crate::RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR
            .into(),
        context_version: crate::RuntimeCognitionResponseArtifactV1::CONTEXT_VERSION,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: request.request_digest.clone(),
        response_digest: format!("blake3:{}", "ff".repeat(32)),
        artifact_digest: String::new(),
    };
    artifact.refresh_artifact_digest();
    let action = Action::MoveAgent {
        agent_id: "agent".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
    };
    advance_to(&mut world, captured.base_tick + 1);
    let error = world
        .commit_cognition_action(request, action, artifact)
        .unwrap_err();
    assert_eq!(
        error,
        crate::WorldError::DistributedValidationFailed {
            reason: crate::CognitionCommitRejectReasonV1::StaleBase
                .code()
                .to_string(),
        }
    );
}

fn assert_prefix_lease_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}

fn task_failure_intent(
    context: &TaskContextIdentityV1,
    captured_base_binding: crate::RuntimeCognitionBaseBindingV1,
    reason: &str,
) -> SchedulerIntentV1 {
    SchedulerIntentV1 {
        agent_id: context.fence.agent_id.clone(),
        request_id: format!("{}:outcome", context.decision_request_id),
        delegation_generation: context
            .fence
            .executor_binding
            .as_ref()
            .unwrap()
            .delegation_generation
            .0,
        task_prefix_binding_revision: 0,
        captured_base_binding,
        operation: SchedulerOperationV1::TaskProviderFailure {
            context: context.clone(),
            reason: reason.into(),
        },
    }
}

#[test]
fn task_failure_outcome_accepts_monotonic_tick_progress_in_active_and_expired_windows() {
    let (base_world, private, context, _) = prepared_task_cognition_commit();
    let initial_base = base_world.current_cognition_base_binding().unwrap();

    for (reason, elapsed) in [
        ("executor_aborted", 1_u64),
        ("provider_failed", 3_u64),
        ("transport_exhausted", 16_u64),
    ] {
        let mut world = base_world.clone();
        advance_to(&mut world, initial_base.base_tick + elapsed);
        assert_ne!(
            world.current_cognition_base_binding().unwrap(),
            initial_base
        );
        let outcome = task_failure_intent(&context, initial_base.clone(), reason);
        world
            .apply_authenticated_scheduler(
                sign_read_request("scheduler", outcome, &private).unwrap(),
            )
            .unwrap_or_else(|err| panic!("{reason} at +{elapsed} ticks must succeed: {err}"));

        // Immediately admitting a fresh TaskProviderPrefix on the same tick must succeed.
        let mut next_context = context.clone();
        next_context.agent_turn_id = format!("next-turn-{reason}");
        next_context.decision_request_id = format!("next-decision-{reason}");
        next_context.valid_until_tick = DecimalU64(world.state().time + 16);
        let next_prefix = SchedulerIntentV1 {
            agent_id: context.fence.agent_id.clone(),
            request_id: next_context.decision_request_id.clone(),
            delegation_generation: 1,
            task_prefix_binding_revision: 1,
            captured_base_binding: world.current_cognition_base_binding().unwrap(),
            operation: SchedulerOperationV1::TaskProviderPrefix {
                context: next_context,
            },
        };
        world
            .apply_authenticated_scheduler(
                sign_read_request("scheduler", next_prefix, &private).unwrap(),
            )
            .expect("closed turn must release active slot for the next prefix");
    }

    // Expired window: captured after valid_until_tick, committed 2 blocks later.
    let mut expired_world = base_world.clone();
    advance_to(&mut expired_world, context.valid_until_tick.0 + 1);
    let expired_base = expired_world.current_cognition_base_binding().unwrap();
    advance_to(&mut expired_world, context.valid_until_tick.0 + 3);
    let expired_outcome = task_failure_intent(&context, expired_base, "context_expired");
    expired_world
        .apply_authenticated_scheduler(
            sign_read_request("scheduler", expired_outcome, &private).unwrap(),
        )
        .expect("context_expired captured after expiry must survive subsequent blocks");

    // Pre-expiry capture cannot be reused for context_expired even after expiry.
    let mut pre_expiry_capture_world = base_world.clone();
    advance_to(
        &mut pre_expiry_capture_world,
        context.valid_until_tick.0 + 2,
    );
    let before = pre_expiry_capture_world.snapshot();
    let bad_expired = task_failure_intent(&context, initial_base, "context_expired");
    let err = pre_expiry_capture_world
        .apply_authenticated_scheduler(
            sign_read_request("scheduler", bad_expired, &private).unwrap(),
        )
        .unwrap_err();
    assert_eq!(err, "scheduler base binding changed");
    assert_eq!(pre_expiry_capture_world.snapshot(), before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn task_failure_outcome_fails_closed_on_lineage_drift_future_tick_and_same_tick_hash() {
    let (base_world, private, context, _) = prepared_task_cognition_commit();
    for case in [
        "world",
        "branch",
        "finality_epoch",
        "finality_hash",
        "finality_status",
        "reorg",
        "manifest",
        "future_tick",
        "same_tick_hash",
        "invalid_digest",
        "revision_one",
    ] {
        let mut world = base_world.clone();
        let mut base = world.current_cognition_base_binding().unwrap();
        if case != "same_tick_hash" {
            advance_to(&mut world, base.base_tick + 1);
        }
        match case {
            "world" => base.world_id = "other-world".into(),
            "branch" => base.branch_id = "other-branch".into(),
            "finality_epoch" => base.finality_epoch += 1,
            "finality_hash" => {
                base.finality_block_hash = Some(format!("blake3:{}", "44".repeat(32)));
            }
            "finality_status" => base.finality_status = "suspended".into(),
            "reorg" => base.reorg_epoch += 1,
            "manifest" => base.runtime_manifest_hash = format!("blake3:{}", "55".repeat(32)),
            "future_tick" => base.base_tick = world.state().time + 1,
            "same_tick_hash" => base.base_world_hash = format!("blake3:{}", "77".repeat(32)),
            "invalid_digest" => base.base_world_hash = "invalid-digest".into(),
            "revision_one" => {}
            _ => unreachable!(),
        }
        let mut outcome = task_failure_intent(&context, base, "executor_aborted");
        if case == "revision_one" {
            outcome.task_prefix_binding_revision = 1;
        }
        reject_unchanged(&mut world, &private, outcome);
    }
}

#[test]
fn task_failure_outcome_closes_unexpired_context_after_native_grant_change() {
    let (mut world, private, context, cognition) = prepared_task_cognition_commit();
    let subject = sign_read_request("key", (), &private)
        .unwrap()
        .subject_public_key;
    let source = world.current_agent_owner("agent").unwrap();
    world
        .install_test_native_delegation_grant(
            oasis7_agent_api::world_quote::AgentDelegationGrantV1 {
                grant_id: "post-prefix-native-grant".into(),
                source_id: source.source_id,
                issuer_id: source.player_id.clone(),
                owner_id: source.player_id,
                organization_id: None,
                agent_id: "agent".into(),
                object_id: "agent".into(),
                action_kinds: vec!["MoveAgent".into()],
                revision: 1,
                period_id: "native-context".into(),
                valid_from_tick: 0,
                valid_until_tick: 1_000,
                limit_units: 10,
                resource_kind: "electricity".into(),
                revoked: false,
            },
        )
        .unwrap();
    advance_to(&mut world, world.state().time + 1);

    // Private read capture and Cognition commit must still fail closed on grant root drift.
    assert_eq!(
        validate_task_context_capture(&world, &context, &subject).unwrap_err(),
        "native task authority definition changed"
    );
    let before_cognition = world.snapshot();
    let cognition_err = world
        .commit_authenticated_cognition_disposition_staged(
            sign_read_request("cognition", cognition, &private).unwrap(),
            &[],
        )
        .unwrap_err();
    assert_eq!(cognition_err, "native task action authority root changed");
    assert_eq!(world.snapshot(), before_cognition);

    // Premature context_expired before valid_until_tick and late executor_aborted after expiry still fail closed.
    let current_base = world.current_cognition_base_binding().unwrap();
    let premature_expired = task_failure_intent(&context, current_base.clone(), "context_expired");
    assert_eq!(
        world
            .apply_authenticated_scheduler(
                sign_read_request("scheduler", premature_expired, &private).unwrap(),
            )
            .unwrap_err(),
        "task context has not expired"
    );
    let mut late_world = world.clone();
    advance_to(&mut late_world, context.valid_until_tick.0 + 1);
    let late_abort = task_failure_intent(
        &context,
        late_world.current_cognition_base_binding().unwrap(),
        "executor_aborted",
    );
    assert_eq!(
        late_world
            .apply_authenticated_scheduler(
                sign_read_request("scheduler", late_abort, &private).unwrap(),
            )
            .unwrap_err(),
        "task context expired or exceeds canonical grant expiry"
    );

    // Unexpired executor_aborted succeeds immediately and unlocks the next prefix under the new grant root.
    let abort = task_failure_intent(&context, current_base, "executor_aborted");
    world
        .apply_authenticated_scheduler(sign_read_request("scheduler", abort, &private).unwrap())
        .expect("unexpired executor_aborted must close open context after native grant drift");

    let refreshed_authority = world
        .canonical_native_task_authority(&context.fence)
        .unwrap();
    assert_ne!(
        Some(&refreshed_authority.native_authorization_root),
        context.native_authorization_root.as_ref()
    );
    let mut next_context = context.clone();
    next_context.native_authorization_root = Some(refreshed_authority.native_authorization_root);
    next_context.agent_turn_id = "turn-after-grant-drift".into();
    next_context.decision_request_id = "decision-after-grant-drift".into();
    next_context.valid_until_tick = DecimalU64(refreshed_authority.valid_until_tick);
    let next_prefix = SchedulerIntentV1 {
        agent_id: next_context.fence.agent_id.clone(),
        request_id: next_context.decision_request_id.clone(),
        delegation_generation: 1,
        task_prefix_binding_revision: 1,
        captured_base_binding: world.current_cognition_base_binding().unwrap(),
        operation: SchedulerOperationV1::TaskProviderPrefix {
            context: next_context,
        },
    };
    world
        .apply_authenticated_scheduler(
            sign_read_request("scheduler", next_prefix, &private).unwrap(),
        )
        .expect("fresh prefix under updated native_authorization_root must commit immediately");
}
