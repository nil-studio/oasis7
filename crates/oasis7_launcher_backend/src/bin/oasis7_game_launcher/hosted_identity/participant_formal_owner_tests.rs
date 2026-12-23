//! Original owner-operation fixtures and initial executor setup checks.
use super::*;
use oasis7_client_api::world_service::private_goal::{
    PreparedGoalReceiptV1, SignedGoalPrepareV1, prepared_goal_commitment, sign_goal_prepare,
};

pub(super) fn signed_task(
    access: &ParticipantOwnerViewRequestV1,
    binding: &str,
) -> SubmitIntentRequest<WorldServicePayloadV1> {
    let key = hex::encode([8; 32]);
    let task = GameTaskCreateV1 {
        api_rev: 1,
        client_operation_id: "task".into(),
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(3),
        agent_id: "agent-1".into(),
        owner_binding: binding.into(),
        owner_generation: DecimalU64(1),
    };
    let original = WorldServicePayloadV1::GameTaskCreate(
        sign_read_request(GAME_TASK_CREATE_DOMAIN, task, &key).unwrap(),
    );
    let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
        access.read.request.world.clone(),
        &original,
    )
    .unwrap();
    SubmitIntentRequest {
        contract_version: 1,
        deadline_unix_ms: None,
        correlation,
        signed_payload: original,
    }
}

pub(super) fn goal_proof(text: &str) -> SignedGoalPrepareV1 {
    let content = GoalContentV1 {
        goal_text: text.into(),
        soft_constraints: vec![],
    };
    sign_goal_prepare(
        GameGoalPrepareV1 {
            api_rev: 1,
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
            task_id: "task".into(),
            agent_id: "agent-1".into(),
            owner_public_key: owner(8, "op").subject_public_key,
            owner_binding: "a".into(),
            owner_generation: DecimalU64(1),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(3),
            expected_task_revision: DecimalU64(1),
            expected_latest_goal_revision: DecimalU64(0),
            goal_revision: DecimalU64(1),
            client_operation_id: "prep".into(),
            client_nonce: "ab".repeat(32),
            goal_digest: game_goal_version_digest("task", DecimalU64(1), &content).unwrap(),
            content,
        },
        &hex::encode([8; 32]),
    )
    .unwrap()
}
pub(super) fn goal_receipt(text: &str) -> PreparedGoalReceiptV1 {
    let owner_proof = goal_proof(text);
    PreparedGoalReceiptV1 {
        schema_revision: 1,
        goal_ref: prepared_goal_commitment(&[3; 32], &owner_proof).unwrap(),
        reference_salt: hex::encode([3; 32]),
        owner_proof,
    }
}
pub(super) fn goal_submit(
    access: &ParticipantOwnerViewRequestV1,
    revision: u64,
) -> SubmitIntentRequest<WorldServicePayloadV1> {
    let payload = GameGoalPublishV1 {
        api_rev: 1,
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        task_id: "task".into(),
        agent_id: "agent-1".into(),
        owner_public_key: access.owner.subject_public_key.clone(),
        owner_binding: "a".into(),
        owner_generation: DecimalU64(1),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(3),
        expected_task_revision: DecimalU64(revision),
        expected_latest_goal_revision: DecimalU64(0),
        goal_revision: DecimalU64(1),
        client_operation_id: "publish".into(),
        prepare_operation_id: "prep".into(),
        goal_ref: goal_receipt("private order").goal_ref,
    };
    let signed_payload = WorldServicePayloadV1::GameGoalPublish(
        sign_read_request(GAME_GOAL_PUBLISH_DOMAIN, payload, &hex::encode([8; 32])).unwrap(),
    );
    let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
        access.read.request.world.clone(),
        &signed_payload,
    )
    .unwrap();
    SubmitIntentRequest {
        contract_version: 1,
        deadline_unix_ms: None,
        correlation,
        signed_payload,
    }
}

#[test]
fn formal_setup_requires_matching_permissions_signatures_and_originals() {
    check_owner_operations([Case::Delegate, Case::Bind, Case::Grant]);
}

pub(super) fn check_executor_setup(
    s: &mut IdentityService,
    t: &str,
    request: &ParticipantOwnerViewRequestV1,
    case: Case,
) {
    let (kind, submit) = executor_submit(case);
    let mut send = |allow, tag: &str| {
        s.participant_entry
            .as_mut()
            .unwrap()
            .formal_executor_setup_enabled = allow;
        let body = json!({"access": request, "operation": {"kind": tag, "request": submit}});
        s.entry_owner_route("POST", "/entry-owner/control", Some(t), &body, now_ms())
            .unwrap()
    };
    for rejected in [
        send(false, kind),
        send(true, "formal_task_create"),
        send(true, "formal_executor_submit"),
    ] {
        assert!(
            matches!(rejected, Err(StoreError::Rejected(code)) if code=="owner_control_operation_not_allowed")
        );
    }
    let result = send(true, kind).unwrap();
    assert_eq!(
        result["world_response"]["payload"]["outcome"]["status"],
        "received"
    );
    if case == Case::Grant {
        check_context_gates(s, t, request);
    }
}

fn check_context_gates(
    s: &mut IdentityService,
    token: &str,
    access: &ParticipantOwnerViewRequestV1,
) {
    use oasis7_client_api::world_service::{
        VIEW_PATH,
        task_context::{
            TASK_CONTEXT_PREPARE_PATH, TASK_SNAPSHOT_PATH, TaskContextPrepareV1,
            TaskGoalSnapshotRequestV1,
        },
    };
    let key = hex::encode([17; 32]);
    let fence = GameTaskFenceV1::from_control(&executor_task(Case::Grant));
    let mode = Some(TaskContextAuthorityModeV1::NativeExecutorV1);
    let mut publication = publication(2);
    publication.checkpoint_digest = "dd".repeat(32);
    let scope = formal_owner_authority::FormalGoalSnapshotV1 {
        publication,
        read: sign_read_request(
            VIEW_PATH,
            access.read.request.clone(),
            &hex::encode([8; 32]),
        )
        .unwrap(),
        snapshot: sign_read_request(
            TASK_SNAPSHOT_PATH,
            TaskGoalSnapshotRequestV1 {
                authority_mode: mode,
                schema_revision: 2,
                fence: fence.clone(),
            },
            &key,
        )
        .unwrap(),
    };
    let prepare = sign_read_request(
        TASK_CONTEXT_PREPARE_PATH,
        TaskContextPrepareV1 {
            authority_mode: mode,
            schema_revision: 2,
            fence,
            client_operation_id: "decision-1".into(),
            client_nonce: "83".repeat(32),
        },
        &key,
    )
    .unwrap();
    // Wrong full publication, even though the public anchor still matches.
    // Reopening read access must never enable creation or post to the primary.
    s.participant_entry.as_mut().unwrap().formal_goal_enabled = true;
    let mut submit = |kind: &str| {
        let body = json!({"access":access,"operation":{"kind":kind,"request":{"scope":scope,"prepare":prepare}}});
        s.entry_owner_route("POST", "/entry-owner/control", Some(token), &body, now_ms())
            .unwrap()
    };
    assert!(
        matches!(submit("formal_context_prepare"),Err(StoreError::Rejected(code)) if code == "owner_control_operation_not_allowed")
    );
    assert!(
        matches!(submit("formal_context_lookup"),Err(StoreError::Rejected(code)) if code == "participant_unavailable")
    );
    let query = json!({"access":access,"operation":{"kind":"formal_task_read","request":{"scope":scope,"operation":{"kind":"industry"}}}});
    let check = |service: &mut IdentityService| {
        service
            .entry_owner_route(
                "POST",
                "/entry-owner/control",
                Some(token),
                &query,
                now_ms(),
            )
            .unwrap()
    };
    assert!(
        matches!(check(s),Err(StoreError::Rejected(code)) if code=="owner_control_operation_not_allowed")
    );
    s.participant_entry
        .as_mut()
        .unwrap()
        .formal_first_factory_enabled = true;
    assert!(matches!(check(s),Err(StoreError::Rejected(code)) if code=="participant_unavailable"));
    s.participant_entry
        .as_mut()
        .unwrap()
        .formal_first_factory_enabled = false;
}

pub(super) fn executor_task(case: Case) -> GameTaskControlV1 {
    let active = case == Case::Grant;
    let binding = active.then(|| GameExecutorBindingV1 {
        executor_id: "browser".into(),
        executor_public_key: owner(17, "executor").subject_public_key,
        delegation_generation: DecimalU64(1),
        executor_epoch: DecimalU64(1),
    });
    GameTaskControlV1 {
        schema_revision: 1,
        task_id: "task".into(),
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(3),
        agent_id: "agent-1".into(),
        owner_binding: "a".into(),
        owner_generation: DecimalU64(1),
        owner_public_key: owner(8, "op").subject_public_key,
        task_revision: DecimalU64(if active { 3 } else { 2 }),
        task_status: if active {
            GameTaskStatusV1::Active
        } else {
            GameTaskStatusV1::Suspended
        },
        latest_goal_revision: DecimalU64(1),
        active_goal_revision: DecimalU64(1),
        active_goal_reference: Some(GameGoalReferenceV1 {
            goal_revision: DecimalU64(1),
            goal_ref: "34".repeat(32),
            prepare_operation_id: "prep".into(),
            publish_operation_id: "publish".into(),
            activation_committed_height: DecimalU64(1),
        }),
        executor_epoch: DecimalU64(u64::from(active)),
        executor_id: binding.as_ref().map(|b| b.executor_id.clone()),
        executor_binding: binding,
        created_operation_id: "task".into(),
    }
}

pub(super) fn executor_submit(
    case: Case,
) -> (&'static str, SubmitIntentRequest<WorldServicePayloadV1>) {
    use oasis7_client_api::world_service_wire::AgentSignerDelegationChangeV1;
    let key = hex::encode([8; 32]);
    let fence = GameTaskFenceV1::from_control(&executor_task(case));
    let delegate = owner(17, "executor").subject_public_key;
    let (tag, signed_payload) = match case {
        Case::Delegate => (
            "formal_delegation",
            WorldServicePayloadV1::Delegation(
                sign_read_request(
                    "delegation",
                    AgentSignerDelegationChangeV1 {
                        world_id: fence.world_id,
                        branch_id: fence.branch_id,
                        agent_id: fence.agent_id,
                        owner_binding: fence.owner_binding,
                        agent_identity_generation: fence.owner_generation.0,
                        generation: 1,
                        delegate_public_key: delegate,
                        revoked: false,
                        nonce: 42,
                    },
                    &key,
                )
                .unwrap(),
            ),
        ),
        Case::Bind => (
            "formal_executor_bind",
            WorldServicePayloadV1::GameExecutorControl(
                sign_read_request(
                    GAME_EXECUTOR_CONTROL_DOMAIN,
                    GameExecutorControlV1 {
                        api_rev: 1,
                        client_operation_id: "bind".into(),
                        fence,
                        operation: GameExecutorOperationV1::Bind {
                            executor_id: "browser".into(),
                            executor_public_key: delegate,
                            delegation_generation: DecimalU64(1),
                        },
                    },
                    &key,
                )
                .unwrap(),
            ),
        ),
        Case::Grant => (
            "formal_native_delegation",
            WorldServicePayloadV1::GameNativeDelegation(
                sign_read_request(
                    GAME_NATIVE_DELEGATION_DOMAIN,
                    GameNativeDelegationControlV1 {
                        api_rev: 1,
                        client_operation_id: "grant".into(),
                        fence,
                        operation: GameNativeDelegationOperationV1::Install {
                            grant_id: "grant".into(),
                            object_id: "site".into(),
                            action_kinds: vec!["BuildFactory".into()],
                            period_id: "first".into(),
                            valid_from_tick: DecimalU64(0),
                            valid_until_tick: DecimalU64(50),
                            limit_units: DecimalU64(10),
                        },
                    },
                    &key,
                )
                .unwrap(),
            ),
        ),
        _ => unreachable!(),
    };
    let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
        WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        &signed_payload,
    )
    .unwrap();
    (
        tag,
        SubmitIntentRequest {
            contract_version: 1,
            deadline_unix_ms: None,
            correlation,
            signed_payload,
        },
    )
}

pub(super) fn check_setup_signatures(
    case: Case,
    access: &ParticipantOwnerViewRequestV1,
    observed: &ParticipantOwnerControlResponseV1,
) {
    use formal_owner_authority::{FormalGoalSnapshotV1, validate_setup};
    use oasis7_client_api::world_service::{
        VIEW_PATH,
        task_context::{TASK_SNAPSHOT_PATH, TaskGoalSnapshotRequestV1},
    };
    let mut payload = executor_submit(case).1.signed_payload;
    validate_setup(observed, &payload).unwrap();
    let mut stale = observed.clone();
    stale
        .view
        .game_task_control
        .as_mut()
        .unwrap()
        .active_goal_reference = None;
    assert_formal_owner_err(
        &validate_setup(&stale, &payload),
        "validate_setup(&stale, &payload)",
    );
    match &mut payload {
        WorldServicePayloadV1::Delegation(s) => {
            s.request.generation = 2;
            *s = sign_read_request("delegation", s.request.clone(), &hex::encode([8; 32])).unwrap();
        }
        WorldServicePayloadV1::GameExecutorControl(s) => {
            s.request.fence.task_revision.0 += 1;
            *s = sign_read_request(
                GAME_EXECUTOR_CONTROL_DOMAIN,
                s.request.clone(),
                &hex::encode([8; 32]),
            )
            .unwrap();
        }
        WorldServicePayloadV1::GameNativeDelegation(s) => {
            let mut proof = FormalGoalSnapshotV1 {
                publication: publication(2),
                read: sign_read_request(
                    VIEW_PATH,
                    access.read.request.clone(),
                    &hex::encode([8; 32]),
                )
                .unwrap(),
                snapshot: sign_read_request(
                    TASK_SNAPSHOT_PATH,
                    TaskGoalSnapshotRequestV1 {
                        authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
                        schema_revision: 2,
                        fence: s.request.fence.clone(),
                    },
                    &hex::encode([17; 32]),
                )
                .unwrap(),
            };
            proof.validate_against(access, observed).unwrap();
            check_context_signatures(access, observed, &proof);
            proof.publication.anchor.position += 1;
            assert_formal_owner_err(
                &proof.validate_against(access, observed),
                "proof.validate_against(access, observed)",
            );
            proof.publication = publication(2);
            proof.snapshot = sign_read_request(
                TASK_SNAPSHOT_PATH,
                proof.snapshot.request.clone(),
                &hex::encode([8; 32]),
            )
            .unwrap();
            assert_formal_owner_err(
                &proof.validate_against(access, observed),
                "proof.validate_against(access, observed)",
            );
            let mut late = observed.clone();
            late.logical_tick = 51;
            assert_formal_owner_err(
                &validate_setup(&late, &executor_submit(case).1.signed_payload),
                "validate_setup(&late, &executor_submit(case).1.signed_payload)",
            );
            s.signature_hex = "ff".repeat(64);
        }
        _ => unreachable!(),
    }
    assert_formal_owner_err(
        &validate_setup(observed, &payload),
        "validate_setup(observed, &payload)",
    );
}

fn check_context_signatures(
    access: &ParticipantOwnerViewRequestV1,
    observed: &ParticipantOwnerControlResponseV1,
    scope: &formal_owner_authority::FormalGoalSnapshotV1,
) {
    use formal_owner_authority::FormalContextV1;
    use oasis7_client_api::world_service::task_context::{
        TASK_CONTEXT_PREPARE_PATH, TaskContextPrepareV1,
    };
    let sign =
        |r, k| sign_read_request(TASK_CONTEXT_PREPARE_PATH, r, &hex::encode([k; 32])).unwrap();
    let mut original = TaskContextPrepareV1 {
        authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
        schema_revision: 2,
        fence: scope.snapshot.request.fence.clone(),
        client_operation_id: "decision-1".into(),
        client_nonce: "83".repeat(32),
    };
    let mut q = FormalContextV1 {
        scope: serde_json::from_value(json!(scope)).unwrap(),
        prepare: sign(original.clone(), 17u8),
    };
    q.validate_against(access, observed).unwrap();
    q.prepare.request.client_operation_id.push('2');
    assert_formal_owner_err(
        &q.validate_against(access, observed),
        "q.validate_against(access, observed)",
    );
    q.prepare = sign(original.clone(), 8);
    assert_formal_owner_err(
        &q.validate_against(access, observed),
        "q.validate_against(access, observed)",
    );
    original.fence.task_revision.0 += 1;
    q.prepare = sign(original.clone(), 17);
    assert_formal_owner_err(
        &q.validate_against(access, observed),
        "q.validate_against(access, observed)",
    );
    original.fence = scope.snapshot.request.fence.clone();
    original.authority_mode = None;
    original.schema_revision = 1;
    q.prepare = sign(original, 17);
    assert_formal_owner_err(
        &q.validate_against(access, observed),
        "q.validate_against(access, observed)",
    );
}

fn assert_formal_owner_err<T, E: std::fmt::Debug>(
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
