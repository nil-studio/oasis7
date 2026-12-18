use super::*;
use oasis7_proto::{budgeted_cbor::decode_budgeted_cbor_root, memory_budget::MemoryBudget};
use oasis7_wasm_abi::{CanonicalCborWorkV1, encode_canonical_cbor};
use serde::Serialize;
pub(super) fn roundtrip<T: ActionSeedDecode + Serialize + PartialEq + std::fmt::Debug>(value: T) {
    let bytes = encode_canonical_cbor(&value).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut work = CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let paid = decode_budgeted_cbor_root(
        &bytes,
        &memory,
        &mut work,
        &mut || false,
        64 << 20,
        |frame, span| T::read_in_frame(frame, span, 0),
    )
    .unwrap();
    assert_eq!(paid.value(), &value);
    drop(paid);
    assert_eq!(memory.used(), 0);
}

#[test]
fn generic_world_service_wrappers_roundtrip_with_existing_cleanup_seed() {
    use crate::world_service::{SignedReadRequest, SubmitIntentRequest};
    use oasis7_agent_api::game::GameTaskRevokeAndCloseV2;
    type Signed = SignedReadRequest<GameTaskRevokeAndCloseV2>;
    let signed = <Signed as Fixture>::fixture();
    roundtrip(signed.clone());
    let mut request = <SubmitIntentRequest<Signed> as Fixture>::fixture();
    request.signed_payload = signed;
    roundtrip(request.clone());
    request.deadline_unix_ms = Some(123);
    roundtrip(request);
}

#[test]
fn complete_legacy_submit_roundtrips_all_payload_variants() {
    use crate::{legacy_world_service::WorldServicePayloadV1, world_service::SubmitIntentRequest};
    type Submit = SubmitIntentRequest<WorldServicePayloadV1>;
    let mut cases = 0;
    <WorldServicePayloadV1 as Fixture>::each(|payload| {
        let mut request = <Submit as Fixture>::fixture();
        request.signed_payload = payload;
        request.deadline_unix_ms = None;
        roundtrip(request.clone());
        request.deadline_unix_ms = Some(u64::MAX);
        roundtrip(request);
        cases += 1;
    });
    assert_eq!(cases, 13);
}

#[test]
fn actual_legacy_signed_feedback_and_delegation_subtrees_roundtrip() {
    use crate::{
        legacy_world_service::WorldServicePayloadV1,
        world_service::SignedReadRequest,
        world_service_wire::{AgentSignerDelegationChangeV1, FeedbackAckIntentV1},
    };
    type Feedback = SignedReadRequest<FeedbackAckIntentV1>;
    type Delegation = SignedReadRequest<AgentSignerDelegationChangeV1>;
    let mut feedback = <Feedback as Fixture>::fixture();
    let delegation = <Delegation as Fixture>::fixture();
    roundtrip(feedback.clone());
    feedback.request.runtime_receipt_id = Some("receipt".into());
    roundtrip(feedback.clone());
    roundtrip(delegation.clone());

    // Test oracle only: use the actual Legacy enum producer, then compose
    // the generated signed subtree. No partial production enum decoder.
    for value in [
        WorldServicePayloadV1::FeedbackAck(feedback),
        WorldServicePayloadV1::Delegation(delegation),
    ] {
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(2, tag.0.len())?;
                let payload = payload.ok_or(DecodeError::Invalid)?;
                match tag.0 {
                    "feedback_ack" => Feedback::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::FeedbackAck),
                    "delegation" => Delegation::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::Delegation),
                    _ => Err(DecodeError::Invalid),
                }
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn signed_scheduler_rejects_explicit_zero_revision_and_refunds_budget() {
    use crate::{legacy_world_service::SchedulerIntentV1, world_service::SignedReadRequest};
    type Signed = SignedReadRequest<SchedulerIntentV1>;
    let mut signed = <Signed as Fixture>::fixture();
    signed.request.task_prefix_binding_revision = 0;
    let mut wire = serde_json::to_value(&signed).unwrap();
    assert!(
        wire["request"]
            .get("task_prefix_binding_revision")
            .is_none()
    );
    let canonical = encode_canonical_cbor(&signed).unwrap();
    assert_eq!(encode_canonical_cbor(&wire).unwrap(), canonical);
    wire["request"]["task_prefix_binding_revision"] = serde_json::json!(0);
    assert_eq!(
        serde_json::from_value::<Signed>(wire.clone()).unwrap(),
        signed
    );
    let explicit = encode_canonical_cbor(&wire).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    for (raw, cancel, expected) in [
        (&explicit, false, DecodeError::Verify),
        (&canonical, true, DecodeError::Cancelled),
    ] {
        let result = decode_budgeted_cbor_root(
            raw,
            &memory,
            &mut allowance(),
            &mut || cancel,
            64 << 20,
            |frame, span| Signed::read_in_frame(frame, span, 0),
        );
        assert!(
            matches!(result, Err(actual) if std::mem::discriminant(&actual) == std::mem::discriminant(&expected))
        );
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn signed_scheduler_roundtrips_all_operations_and_both_revision_encodings() {
    use crate::{
        legacy_world_service::{SchedulerIntentV1, SchedulerOperationV1, WorldServicePayloadV1},
        world_service::SignedReadRequest,
    };
    type Signed = SignedReadRequest<SchedulerIntentV1>;
    let mut cases = 0;
    <SchedulerOperationV1 as Fixture>::each(|operation| {
        let mut signed = <Signed as Fixture>::fixture();
        signed.request.operation = operation;
        signed.request.task_prefix_binding_revision = 0;
        check_scheduler_payload(signed.clone());
        cases += 1;
        if matches!(
            signed.request.operation,
            SchedulerOperationV1::TaskProviderPrefix { .. }
        ) {
            signed.request.task_prefix_binding_revision = 1;
            check_scheduler_payload(signed);
            cases += 1;
        }
    });
    assert_eq!(cases, 13);

    fn check_scheduler_payload(signed: Signed) {
        let value = WorldServicePayloadV1::Scheduler(signed);
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(1, tag.0.len())?;
                if tag.0 != "scheduler" {
                    return Err(DecodeError::Invalid);
                }
                Signed::read_in_frame(frame, payload.ok_or(DecodeError::Invalid)?, depth)
                    .map(WorldServicePayloadV1::Scheduler)
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        assert_eq!(encode_canonical_cbor(paid.value()).unwrap(), bytes);
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn actual_safe_alternative_signed_branch_covers_all_operations() {
    use crate::{
        legacy_world_service::WorldServicePayloadV1,
        safe_alternative::{SafeAlternativeCommandV1, SafeAlternativeOperationV1},
        world_service::SignedReadRequest,
    };
    type Signed = SignedReadRequest<SafeAlternativeCommandV1>;
    let mut cases = 0;
    <SafeAlternativeOperationV1 as Fixture>::each(|operation| {
        let mut signed = <Signed as Fixture>::fixture();
        signed.request.operation = operation;
        if let SafeAlternativeOperationV1::Propose { original, .. } = &mut signed.request.operation
        {
            original.waypoints = vec![GeoPos::new(1, 2, 3), GeoPos::new(4, 5, 6)];
            original.arrival_tick = Some(12);
        }
        roundtrip(signed.clone());
        let value = WorldServicePayloadV1::SafeAlternative(signed);
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(1, tag.0.len())?;
                if tag.0 != "safe_alternative" {
                    return Err(DecodeError::Invalid);
                }
                Signed::read_in_frame(frame, payload.ok_or(DecodeError::Invalid)?, depth)
                    .map(WorldServicePayloadV1::SafeAlternative)
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        drop(paid);
        assert_eq!(memory.used(), 0);
        cases += 1;
    });
    assert_eq!(cases, 6);
}

#[test]
fn actual_legacy_game_signed_branches_roundtrip() {
    use crate::{legacy_world_service::WorldServicePayloadV1, world_service::SignedReadRequest};
    use oasis7_agent_api::game::{
        DecimalU64, GameGoalPublishV1, GameParticipantAdmissionV1, GameParticipantRegisterV1,
        GameStarterClaimV1, GameTaskCreateV1,
    };
    type Claim = SignedReadRequest<GameStarterClaimV1>;
    type Task = SignedReadRequest<GameTaskCreateV1>;
    type Goal = SignedReadRequest<GameGoalPublishV1>;
    type Owner = SignedReadRequest<GameParticipantRegisterV1>;
    type Admission = SignedReadRequest<GameParticipantAdmissionV1>;

    let mut claim = <Claim as Fixture>::fixture();
    claim.request.owner_generation = DecimalU64(u64::MAX);
    let task = <Task as Fixture>::fixture();
    let goal = <Goal as Fixture>::fixture();
    let owner = <Owner as Fixture>::fixture();
    let admission = <Admission as Fixture>::fixture();
    roundtrip(claim.clone());
    roundtrip(task.clone());
    roundtrip(goal.clone());
    roundtrip(owner.clone());
    roundtrip(admission.clone());

    for value in [
        WorldServicePayloadV1::GameStarterClaim(claim),
        WorldServicePayloadV1::GameTaskCreate(task),
        WorldServicePayloadV1::GameGoalPublish(goal),
        WorldServicePayloadV1::GameParticipantRegister { owner, admission },
    ] {
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(4, tag.0.len())?;
                let payload = payload.ok_or(DecodeError::Invalid)?;
                match tag.0 {
                    "game_starter_claim" => Claim::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::GameStarterClaim),
                    "game_task_create" => Task::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::GameTaskCreate),
                    "game_goal_publish" => Goal::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::GameGoalPublish),
                    "game_participant_register" => {
                        let [owner, admission] =
                            frame.fields(payload, ["owner", "admission"], None, depth)?;
                        Ok(WorldServicePayloadV1::GameParticipantRegister {
                            owner: frame.required::<Owner>(owner, depth + 1)?,
                            admission: frame.required::<Admission>(admission, depth + 1)?,
                        })
                    }
                    _ => Err(DecodeError::Invalid),
                }
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn actual_legacy_game_control_branches_cover_all_operations() {
    use crate::{legacy_world_service::WorldServicePayloadV1, world_service::SignedReadRequest};
    use oasis7_agent_api::game::{
        GameExecutorControlV1, GameExecutorOperationV1, GameNativeDelegationControlV1,
        GameNativeDelegationOperationV1,
    };
    type Executor = SignedReadRequest<GameExecutorControlV1>;
    type Native = SignedReadRequest<GameNativeDelegationControlV1>;
    let check = |value: WorldServicePayloadV1| {
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(2, tag.0.len())?;
                let payload = payload.ok_or(DecodeError::Invalid)?;
                match tag.0 {
                    "game_executor_control" => Executor::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::GameExecutorControl),
                    "game_native_delegation" => Native::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::GameNativeDelegation),
                    _ => Err(DecodeError::Invalid),
                }
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        drop(paid);
        assert_eq!(memory.used(), 0);
    };
    let mut cases = 0;
    <GameExecutorOperationV1 as Fixture>::each(|operation| {
        let mut signed = <Executor as Fixture>::fixture();
        signed.request.operation = operation;
        check(WorldServicePayloadV1::GameExecutorControl(signed));
        cases += 1;
    });
    <GameNativeDelegationOperationV1 as Fixture>::each(|operation| {
        let mut signed = <Native as Fixture>::fixture();
        signed.request.operation = operation;
        if let GameNativeDelegationOperationV1::Install { action_kinds, .. } =
            &mut signed.request.operation
        {
            *action_kinds = vec!["MoveAgent".into(), "TransferMaterial".into()];
        }
        check(WorldServicePayloadV1::GameNativeDelegation(signed));
        cases += 1;
    });
    assert_eq!(cases, 4);
}

#[test]
fn actual_legacy_chat_and_gameplay_branches_preserve_original_values() {
    use crate::legacy_world_service::WorldServicePayloadV1;
    use oasis7_proto::viewer::{AgentChatRequest, CanonicalAgentChatAuthorityV1, PlayerAuthProof};

    let absent = <AgentChatRequest as Fixture>::fixture();
    let mut present = absent.clone();
    present.player_id = Some("player".into());
    present.public_key = Some("key".into());
    present.auth = Some(<PlayerAuthProof as Fixture>::fixture());
    present.intent_tick = Some(u64::MAX);
    present.intent_seq = Some(9);
    present.world_id = Some("world".into());
    present.reorg_epoch = Some(3);
    present.authority_scope = Some("scope".into());
    present.replaces_intent_id = Some("previous".into());
    present.canonical_authority = Some(CanonicalAgentChatAuthorityV1 {
        branch_id: "branch".into(),
        agent_identity_generation: 8,
    });
    for value in [
        WorldServicePayloadV1::AgentChat(absent),
        WorldServicePayloadV1::AgentChat(present),
        WorldServicePayloadV1::GameplayJson(vec![]),
        WorldServicePayloadV1::GameplayJson(vec![0, 127, 128, 255]),
    ] {
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(2, tag.0.len())?;
                let payload = payload.ok_or(DecodeError::Invalid)?;
                match tag.0 {
                    "agent_chat" => AgentChatRequest::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::AgentChat),
                    "gameplay_json" => Vec::<u8>::read_in_frame(frame, payload, depth)
                        .map(WorldServicePayloadV1::GameplayJson),
                    _ => Err(DecodeError::Invalid),
                }
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn actual_legacy_cognition_branch_reuses_original_action_and_optional_data() {
    use crate::{
        legacy_world_service::WorldServicePayloadV1,
        world_service::SignedReadRequest,
        world_service_wire::{CognitionCausalProposalV1, CognitionIntentV1},
    };
    type Signed = SignedReadRequest<CognitionIntentV1>;
    let mut absent = <Signed as Fixture>::fixture();
    absent.request.action = Action::MoveAgent {
        agent_id: "agent".into(),
        to: GeoPos::new(10, -20, 30),
    };
    let mut present = absent.clone();
    present.request.causal_proposal = Some(CognitionCausalProposalV1 {
        expected_consequence: serde_json::json!({"delta": [1, -2, true]}),
        alternative: serde_json::json!({"kind": "wait"}),
        stakes: serde_json::json!({"cost": 5}),
        reason: Some("fixture".into()),
        evidence_refs: vec!["evidence".into()],
        correction_refs: vec!["correction".into()],
        dissent: None,
    });
    present.request.task_fence = Some(Fixture::fixture());
    present
        .request
        .request
        .captured_base_binding
        .finality_block_hash = Some("hash".into());
    for signed in [absent, present] {
        let value = WorldServicePayloadV1::Cognition(signed);
        let bytes = encode_canonical_cbor(&value).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let paid = decode_budgeted_cbor_root(
            &bytes,
            &memory,
            &mut allowance(),
            &mut || false,
            64 << 20,
            |frame, span| {
                let (tag, payload, depth) =
                    frame.tag(span, "adjacent", "kind", "payload", 0, None)?;
                frame.comparisons(1, tag.0.len())?;
                if tag.0 != "cognition" {
                    return Err(DecodeError::Invalid);
                }
                Signed::read_in_frame(frame, payload.ok_or(DecodeError::Invalid)?, depth)
                    .map(WorldServicePayloadV1::Cognition)
            },
        )
        .unwrap();
        assert_eq!(paid.value(), &value);
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn legacy_scheduler_continuation_subtree_preserves_original_values() {
    use oasis7_agent_api::legacy_scheduler::{
        CognitionContextDigestsV1, CognitionContinuationProposalV1,
        CognitionContinuationResumeRequestV1, CognitionWakeDispositionV1, ContinuationStatusV1,
        PreconditionSubjectV1, WakeConditionV1,
    };

    let mut proposal = <CognitionContinuationProposalV1 as Fixture>::fixture();
    let mut wake = <WakeConditionV1 as Fixture>::fixture();
    wake.logical_tick = Some(u64::MAX);
    wake.subject = Some(PreconditionSubjectV1 {
        kind: "agent".into(),
        id: "subject".into(),
    });
    wake.expected_value_bytes = Some(vec![0, 127, 128, 255]);
    proposal.wake_conditions = vec![wake];
    proposal.finality_block_hash = Some("finality".into());
    proposal.next_wake_tick = Some(17);
    proposal.valid_until_tick = Some(u64::MAX);
    roundtrip(proposal.clone());
    roundtrip(CognitionContextDigestsV1::from_proposal(&proposal));
    roundtrip(<CognitionContinuationResumeRequestV1 as Fixture>::fixture());
    roundtrip(CognitionWakeDispositionV1::Replan {
        proposal,
        budget_spent: u64::MAX,
    });
    <ContinuationStatusV1 as Fixture>::each(|status| {
        roundtrip(CognitionWakeDispositionV1::Terminal {
            status,
            reason: "fixture".into(),
        });
    });
}

#[test]
fn lease_quote_defaults_are_prepaid_and_omitted_wire_remains_noncanonical() {
    use oasis7_agent_api::legacy_economy::{CognitionLeaseQuoteV1, CognitionLeaseRequestV1};
    let missing = serde_json::json!({
        "schema_version": "schema", "quote_id": "quote", "resource": "resource",
        "amount": 17, "quote_digest": "digest"
    });
    let expected: CognitionLeaseQuoteV1 = serde_json::from_value(missing.clone()).unwrap();
    let mut request = <CognitionLeaseRequestV1 as Fixture>::fixture();
    request.quote = expected.clone();
    roundtrip(request);
    let raw = encode_canonical_cbor(&missing).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let owned = std::mem::size_of::<CognitionLeaseQuoteV1>()
        + [
            &expected.schema_version,
            &expected.quote_id,
            &expected.payer_id,
            &expected.resource,
            &expected.resource_version,
            &expected.purpose,
            &expected.scope,
            &expected.policy_revision,
            &expected.authority_context,
            &expected.world_binding,
            &expected.quote_digest,
        ]
        .iter()
        .map(|s| s.len())
        .sum::<usize>();
    // The original Serde DTO emits defaults, so the omitted input is never
    // admitted as a canonical root. A short owned limit fails first.
    for (limit, error) in [
        (owned - 1, DecodeError::Memory),
        (owned, DecodeError::Verify),
    ] {
        let result = decode_budgeted_cbor_root(
            &raw,
            &memory,
            &mut allowance(),
            &mut || false,
            limit,
            |frame, span| CognitionLeaseQuoteV1::read_in_frame(frame, span, 0),
        );
        assert!(
            matches!(result, Err(actual) if std::mem::discriminant(&actual) == std::mem::discriminant(&error))
        );
        assert_eq!(memory.used(), 0);
    }
    roundtrip(expected);
}

#[test]
fn scheduler_task_context_preserves_legacy_and_native_original_wire() {
    use oasis7_agent_api::game::{DecimalU64, TaskContextAuthorityModeV1, TaskContextIdentityV1};
    let mut context = <TaskContextIdentityV1 as Fixture>::fixture();
    context.authority_mode = None;
    context.native_authorization_root = None;
    context.schema_revision = 1;
    context.valid_until_tick = DecimalU64(u64::MAX);
    roundtrip(context.clone());
    context.authority_mode = Some(TaskContextAuthorityModeV1::NativeExecutorV1);
    context.native_authorization_root = Some("native-root".into());
    context.schema_revision = 2;
    context.retry_seq = u64::MAX;
    roundtrip(context);
}

#[test]
fn provider_observation_original_wire_covers_populated_collections() {
    use oasis7_agent_api::{
        ProviderInteractionTarget, ProviderNavigationNode, ProviderNearbyEntity,
        ProviderObservation, ProviderRecentEvent,
    };
    let mut observation = <ProviderObservation as Fixture>::fixture();
    roundtrip(observation.clone());
    observation
        .self_state
        .resource_summary
        .insert("energy".into(), i64::MIN);
    observation.self_state.status_flags.push("ready".into());
    observation.mission_context.blocked_reason = Some("blocked".into());
    let mut nearby = <ProviderNearbyEntity as Fixture>::fixture();
    nearby.interaction_hint = Some("inspect".into());
    observation.nearby_entities.push(nearby);
    observation
        .recent_events
        .push(<ProviderRecentEvent as Fixture>::fixture());
    observation
        .local_navigation_graph
        .push(<ProviderNavigationNode as Fixture>::fixture());
    observation.hazard_summary.push("hazard".into());
    observation
        .interaction_targets
        .push(<ProviderInteractionTarget as Fixture>::fixture());
    roundtrip(observation);
}

#[test]
fn provider_capability_catalog_original_wire_covers_populated_entries() {
    use oasis7_wasm_abi::{CapabilityCatalogEntry, CapabilityCatalogSnapshot, CapabilitySubject};
    let mut catalog = <CapabilityCatalogSnapshot as Fixture>::fixture();
    let mut entry = <CapabilityCatalogEntry as Fixture>::fixture();
    entry.eligible_grant_ids.push("grant".into());
    catalog.entries.push(entry);
    catalog.presenter.session_id = Some("session".into());
    catalog.presenter.attestation_ref = Some("attestation".into());
    catalog.audience.target_id = Some("target".into());
    for subject in [
        CapabilitySubject::Agent {
            agent_id: "agent".into(),
            owner_binding: "owner".into(),
            generation: 1,
        },
        CapabilitySubject::Module {
            module_id: "module".into(),
            module_version: "version".into(),
            instance_id: "instance".into(),
        },
        CapabilitySubject::System {
            system_id: "system".into(),
            epoch: 2,
        },
    ] {
        catalog.subject = subject;
        roundtrip(catalog.clone());
    }
}

#[test]
fn provider_envelope_defaults_are_prepaid_and_omitted_wire_is_not_canonical() {
    use oasis7_agent_api::{DecisionRequest, ObservationEnvelope};
    let missing = serde_json::json!({
        "agent_id": "agent", "world_time": 42,
        "observation": {
            "self_state": {"location_ref": "", "pose_hint": "", "status_flags": []},
            "mission_context": {"goal_summary": ""},
            "nearby_entities": [], "recent_events": []
        },
        "recent_event_summary": [], "action_catalog": [], "timeout_budget_ms": 3000
    });
    let expected: ObservationEnvelope = serde_json::from_value(missing.clone()).unwrap();
    let raw = encode_canonical_cbor(&missing).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let owned = std::mem::size_of::<ObservationEnvelope>()
        + expected.agent_id.len()
        + expected.observation_schema_version.len()
        + expected.action_schema_version.len();
    for (limit, error) in [
        (owned - 1, DecodeError::Memory),
        (owned, DecodeError::Verify),
    ] {
        let result = decode_budgeted_cbor_root(
            &raw,
            &memory,
            &mut allowance(),
            &mut || false,
            limit,
            |frame, span| ObservationEnvelope::read_in_frame(frame, span, 0),
        );
        assert!(
            matches!(result, Err(actual) if std::mem::discriminant(&actual) == std::mem::discriminant(&error))
        );
        assert_eq!(memory.used(), 0);
    }
    roundtrip(expected.clone());
    let mut request = <DecisionRequest as Fixture>::fixture();
    request.observation = expected;
    request.capability_catalog =
        Some(<oasis7_wasm_abi::CapabilityCatalogSnapshot as Fixture>::fixture());
    request.capability_invocation_context =
        Some(<oasis7_agent_api::CapabilityInvocationContext as Fixture>::fixture());
    let mut context = <oasis7_agent_api::ContinuousAgentRequestContextV1 as Fixture>::fixture();
    context.base_decision_request = request.clone();
    roundtrip(context);
    roundtrip(request);
}

fn allowance() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    }
}

use oasis7_agent_api::world_action::{Action, GeoPos};

fn action_root(frame: &mut DecodeFrame<'_, '_>, span: Span) -> Result<Action> {
    Action::read_in_frame(frame, span, 0)
}

#[test]
fn actual_move_agent_root_keeps_raw_owned_compare_peak_and_cancellation() {
    let wanted = Action::MoveAgent {
        agent_id: "owned-seed".repeat(64),
        to: GeoPos::new(10, -20, 30),
    };
    let raw = encode_canonical_cbor(&wanted).unwrap();
    let maximum = std::mem::size_of::<Action>() + "owned-seed".len() * 64;
    let attempt = |limit| {
        let memory = MemoryBudget::new(limit, 0).unwrap();
        let result = (|| {
            let raw_fee = memory
                .reserve(
                    raw.len(),
                    oasis7_proto::memory_budget::MemoryClass::Ordinary,
                )
                .ok()?;
            let mut charged = Vec::new();
            charged.try_reserve_exact(raw.len()).ok()?;
            assert_eq!(charged.capacity(), raw.len());
            charged.extend_from_slice(&raw);
            let value = decode_budgeted_cbor_root(
                &charged,
                &memory,
                &mut allowance(),
                &mut || false,
                maximum,
                action_root,
            )
            .ok()?;
            assert_eq!(value.value(), &wanted);
            assert_eq!(value.reserved_bytes(), maximum);
            assert_eq!(memory.used(), maximum + raw.len());
            drop(value);
            drop(charged);
            drop(raw_fee);
            Some(())
        })();
        assert_eq!(memory.used(), 0);
        result.is_some()
    };
    let (mut lo, mut hi) = (0, 64 << 20);
    assert!(attempt(hi));
    while hi - lo > 1 {
        let middle = lo + (hi - lo) / 2;
        if attempt(middle) {
            hi = middle;
        } else {
            lo = middle;
        }
    }
    assert!(attempt(hi));
    assert!(!attempt(hi - 1));
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut work = allowance();
    let mut polls = 0;
    let value = decode_budgeted_cbor_root(
        &raw,
        &memory,
        &mut work,
        &mut || {
            polls += 1;
            false
        },
        maximum,
        action_root,
    )
    .unwrap();
    assert_eq!(value.value(), &wanted);
    drop(value);
    let original_work = allowance();
    let bytes_used = original_work.bytes_remaining - work.bytes_remaining;
    let visits_used = original_work.visits_remaining - work.visits_remaining;
    for (bytes, visits, accept) in [
        (bytes_used, visits_used, true),
        (bytes_used - 1, visits_used, false),
        (bytes_used, visits_used - 1, false),
    ] {
        let mut work = allowance();
        work.bytes_remaining = bytes;
        work.visits_remaining = visits;
        assert_eq!(
            decode_budgeted_cbor_root(
                &raw,
                &memory,
                &mut work,
                &mut || false,
                maximum,
                action_root
            )
            .is_ok(),
            accept
        );
        assert_eq!(memory.used(), 0);
    }
    for cancel_at in 1..=polls {
        let mut n = 0;
        assert!(matches!(
            decode_budgeted_cbor_root(
                &raw,
                &memory,
                &mut allowance(),
                &mut || {
                    n += 1;
                    n == cancel_at
                },
                maximum,
                action_root
            ),
            Err(DecodeError::Cancelled)
        ));
        assert_eq!(memory.used(), 0);
    }
}

fn assert_frozen_action(old: &Action, bytes: &[u8], tag: &str) {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let paid = decode_budgeted_cbor_root(
        bytes,
        &memory,
        &mut allowance(),
        &mut || false,
        64 << 20,
        action_root,
    )
    .unwrap();
    assert_eq!(paid.value(), old, "{tag}");
    assert_eq!(encode_canonical_cbor(paid.value()).unwrap(), bytes);
    drop(paid);
    assert_eq!(memory.used(), 0);
}

#[test]
fn frozen_action_json_oracle_is_independent_of_the_new_seed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../oasis7_agent_api/src/world_action/test_data");
    let path = root.join("action_serde_legacy_v1/action-all-variants-v1.json");
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(rows.len(), 90);
    let mut tags = BTreeSet::new();
    for row in rows {
        let tag = row["type"].as_str().unwrap();
        assert!(tags.insert(tag.to_owned()));
        let old: Action = serde_json::from_value(row.clone()).unwrap();
        let bytes = encode_canonical_cbor(&old).unwrap();
        assert_frozen_action(&old, &bytes, tag);
    }
    // The frozen v1 corpus predates both rotation variants. Reuse A1's
    // independent canonical bytes rather than generating new expected data.
    let rotation = std::fs::read(root.join("action_serde_v2_rotation.json")).unwrap();
    let oracle: serde_json::Value = serde_json::from_slice(&rotation).unwrap();
    assert_eq!(oracle["format"], "action-rotation-abi-oracle-v2");
    let samples = oracle["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 2);
    for (offset, sample) in samples.iter().enumerate() {
        let tag = sample["tag"].as_str().unwrap();
        assert_eq!(sample["index"].as_u64(), Some(90 + offset as u64));
        assert!(tags.insert(tag.to_owned()));
        let old: Action = serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap();
        let bytes = hex::decode(sample["canonical_hex"].as_str().unwrap()).unwrap();
        assert_eq!(encode_canonical_cbor(&old).unwrap(), bytes);
        assert_frozen_action(&old, &bytes, tag);
    }
    assert_eq!(tags.len(), 92);
}

#[test]
fn legacy_scheduler_results_decode_in_one_paid_frame() {
    use crate::legacy_world_service::CanonicalIntentResultV1;
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let records = corpus["records"].as_array().unwrap();
    assert_eq!(records.len(), 19);
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    for record in records {
        // JSON supplies the independent oracle. The seed consumes canonical CBOR.
        let result: CanonicalIntentResultV1 =
            serde_json::from_str(record["result"].as_str().unwrap()).unwrap();
        let bytes = encode_canonical_cbor(&result).unwrap();
        let decode = |work: &mut CanonicalCborWorkV1| {
            decode_budgeted_cbor_root(
                &bytes,
                &memory,
                work,
                &mut || false,
                64 << 20,
                |frame, span| CanonicalIntentResultV1::read_in_frame(frame, span, 0),
            )
        };
        let mut work = allowance();
        let paid = decode(&mut work).unwrap();
        assert_eq!(paid.value(), &result);
        assert_eq!(encode_canonical_cbor(paid.value()).unwrap(), bytes);
        assert_eq!(memory.used(), paid.reserved_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
        let mut short = allowance();
        short.bytes_remaining -= work.bytes_remaining + 1;
        assert!(matches!(decode(&mut short), Err(DecodeError::Work)));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn legacy_authenticated_lookup_decodes_in_one_paid_frame() {
    use crate::legacy_world_service::{AuthenticatedLookup, CanonicalIntentResultV1};
    use crate::world_service::LookupIntentRequest;
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let records = corpus["records"].as_array().unwrap();
    assert_eq!(records.len(), 19);
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    for record in records {
        let result: CanonicalIntentResultV1 =
            serde_json::from_str(record["result"].as_str().unwrap()).unwrap();
        let lookup = AuthenticatedLookup {
            request: LookupIntentRequest {
                contract_version: result.request.contract_version,
                key: result.request.correlation.key.clone(),
            },
            original: result.request.signed_payload,
        };
        let bytes = encode_canonical_cbor(&lookup).unwrap();
        let decode = |work: &mut CanonicalCborWorkV1| {
            decode_budgeted_cbor_root(
                &bytes,
                &memory,
                work,
                &mut || false,
                64 << 20,
                |frame, span| AuthenticatedLookup::read_in_frame(frame, span, 0),
            )
        };
        let mut work = allowance();
        let paid = decode(&mut work).unwrap();
        assert_eq!(paid.value(), &lookup);
        assert_eq!(encode_canonical_cbor(paid.value()).unwrap(), bytes);
        assert_eq!(memory.used(), paid.reserved_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
        let mut short = allowance();
        short.bytes_remaining -= work.bytes_remaining + 1;
        assert!(matches!(decode(&mut short), Err(DecodeError::Work)));
        assert_eq!(memory.used(), 0);
    }
}
