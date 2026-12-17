use super::*;

fn sample_grant() -> AgentDelegationGrantV1 {
    AgentDelegationGrantV1 {
        grant_id: "grant-smelter-1".into(),
        source_id: "starter_claim:agent-0:0".into(),
        issuer_id: "owner-1".into(),
        owner_id: "owner-1".into(),
        organization_id: None,
        agent_id: "agent-0".into(),
        object_id: "site-smelter".into(),
        action_kinds: vec!["ScheduleRecipe".into(), "TransferMaterial".into()],
        revision: 1,
        period_id: "period-1".into(),
        valid_from_tick: 0,
        valid_until_tick: 500,
        limit_units: 120,
        resource_kind: "electricity".into(),
        revoked: false,
    }
}

fn sample_policy() -> StandingPolicyV1 {
    let grant = sample_grant();
    let op = StandingPolicyControlOperationV1::CreateStandingPolicy {
        policy_id: "policy-iron-24".into(),
        bound_grant_id: grant.grant_id.clone(),
        expected_grant_revision: grant.revision,
        target_scope: StandingPolicyTargetScopeV1 {
            object_id: "site-smelter".into(),
            allowed_action_kinds: vec!["ScheduleRecipe".into()],
            recipe_id: Some("recipe.smelter.iron_ingot".into()),
        },
        stop_condition: StandingPolicyStopConditionV1 {
            kind: StandingPolicyStopKindV1::CumulativeOutputUnits,
            cap: 24,
            target_material_kind: Some("iron_ingot".into()),
        },
        guardrails: PolicyHardGuardrails {
            electricity_floor: 24,
            max_batch_per_job: 6,
            max_transit_loss_bps: 300,
            min_durability_ppm: 200_000,
        },
    };
    match apply_standing_policy_owner_operation(
        None,
        "world-1",
        "owner-1",
        "starter_claim:agent-0:0",
        "agent-0",
        10,
        100,
        Some(&grant),
        &op,
    )
    .expect("create standing policy")
    {
        StandingPolicyControlOutcomeV1::Mutated { policy, .. } => policy,
        other => panic!("unexpected control outcome: {other:?}"),
    }
}

fn baseline_input<'a>(grant: &'a AgentDelegationGrantV1) -> StandingPolicyAdmissionInputV1<'a> {
    StandingPolicyAdmissionInputV1 {
        current_world_id: "world-1",
        current_owner_id: "owner-1",
        current_owner_source_id: "starter_claim:agent-0:0",
        actor_agent_id: "agent-0",
        current_tick: 12,
        blocking_cut_seq: 105,
        request_id: "req-1",
        request_digest: "digest-1",
        action_kind: "ScheduleRecipe",
        action_object_id: "site-smelter",
        recipe_id: Some("recipe.smelter.iron_ingot"),
        grant: Some(grant),
        grant_spent_units: 16,
        quoted_grant_units: 16,
        planned_delta: 4,
        min_quantum_delta: 2,
        input_sufficient_for_min_batch: true,
        electricity_before: 60,
        electricity_cost: 16,
        batches: 2,
        transit_loss_bps: 0,
        durability_ppm: 800_000,
    }
}

#[test]
fn non_active_statuses_reject_business_actions_with_zero_mutation_and_allow_reconcile() {
    let grant = sample_grant();
    let base = sample_policy();
    let non_active = [
        StandingPolicyStatusV1::PausedByOwner,
        StandingPolicyStatusV1::Escalated(StandingPolicyEscalationRecordV1 {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached,
            observed_value: 20,
            threshold_value: 24,
            blocking_cut_seq: 101,
            blocking_request_id: None,
            detail: "below floor".into(),
        }),
        StandingPolicyStatusV1::Completed,
        StandingPolicyStatusV1::Revoked,
    ];

    for status in non_active {
        let mut policy = base.clone();
        policy.status = status.clone();
        let outcome = evaluate_standing_policy_submission(&policy, &baseline_input(&grant));
        assert_eq!(
            outcome,
            StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
                updated_policy: None,
                lifecycle_event: None,
                rejection: StandingPolicyRejectionV1::PolicyNotActive {
                    status: status.code().into(),
                },
            }
        );

        let reconcile = StandingPolicyControlOperationV1::ReconcileOriginalRequest {
            policy_id: policy.policy_id.clone(),
            request_id: "req-1".into(),
        };
        let report = apply_standing_policy_owner_operation(
            Some(&policy),
            "world-1",
            "owner-1",
            "starter_claim:agent-0:0",
            "agent-0",
            15,
            110,
            Some(&grant),
            &reconcile,
        )
        .expect("read-only reconcile remains available while non-Active");
        assert!(matches!(
            report,
            StandingPolicyControlOutcomeV1::Reconciled(_)
        ));
    }
}

#[test]
fn stop_condition_precheck_handles_downsizeable_overshoot_min_quantum_escalation_and_completion() {
    let grant = sample_grant();
    let mut policy = sample_policy();
    policy.settled_progress = 20;
    policy.in_flight_reserved_progress = 3; // committed_progress = 23, stop_condition = 24 -> remaining_cap = 1

    // Case A: min_quantum_delta = 1 <= remaining_cap (1), planned_delta = 12 -> ExceedsRemainingStopCap without escalating.
    let mut downsizeable = baseline_input(&grant);
    downsizeable.planned_delta = 12;
    downsizeable.min_quantum_delta = 1;
    let outcome = evaluate_standing_policy_submission(&policy, &downsizeable);
    assert_eq!(
        outcome,
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: None,
            lifecycle_event: None,
            rejection: StandingPolicyRejectionV1::ExceedsRemainingStopCap {
                remaining_cap: 1,
                planned_delta: 12,
                min_quantum_delta: 1,
            },
        }
    );

    // Case B: min_quantum_delta = 2 > remaining_cap (1), planned_delta = 12 -> Escalated(RemainingCapBelowMinQuantum).
    let mut unshrinkable = baseline_input(&grant);
    unshrinkable.planned_delta = 12;
    unshrinkable.min_quantum_delta = 2;
    match evaluate_standing_policy_submission(&policy, &unshrinkable) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: Some(updated),
            lifecycle_event:
                Some(StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
                    trigger_kind,
                    observed_value,
                    threshold_value,
                    ..
                }),
            rejection: StandingPolicyRejectionV1::Escalated { record },
        } => {
            assert_eq!(
                trigger_kind,
                StandingPolicyEscalationTriggerKindV1::RemainingCapBelowMinQuantum
            );
            assert_eq!(observed_value, 2);
            assert_eq!(threshold_value, 1);
            assert_eq!(updated.status, StandingPolicyStatusV1::Escalated(record));
        }
        other => panic!("expected RemainingCapBelowMinQuantum escalation, got {other:?}"),
    }

    // Case C: committed_progress == 24 >= stop_condition (24) -> Completed with zero debit.
    policy.settled_progress = 24;
    policy.in_flight_reserved_progress = 0;
    match evaluate_standing_policy_submission(&policy, &baseline_input(&grant)) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: Some(updated),
            lifecycle_event:
                Some(StandingPolicyLifecycleEventV1::StandingPolicyCompleted {
                    committed_progress,
                    stop_cap,
                    ..
                }),
            rejection: StandingPolicyRejectionV1::TransitionedToCompleted { .. },
        } => {
            assert_eq!(updated.status, StandingPolicyStatusV1::Completed);
            assert_eq!(committed_progress, 24);
            assert_eq!(stop_cap, 24);
        }
        other => panic!("expected Completed transition, got {other:?}"),
    }
}

#[test]
fn hard_guardrails_and_grant_checks_escalate_atomically_with_zero_debit() {
    let grant = sample_grant();
    let policy = sample_policy();

    // 1. Electricity floor breached (60 - 40 = 20 < floor 24).
    let mut low_power = baseline_input(&grant);
    low_power.electricity_cost = 40;
    match evaluate_standing_policy_submission(&policy, &low_power) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            rejection: StandingPolicyRejectionV1::Escalated { record },
            ..
        } => {
            assert_eq!(
                record.trigger_kind,
                StandingPolicyEscalationTriggerKindV1::ElectricityFloorBreached
            );
            assert_eq!(record.observed_value, 20);
            assert_eq!(record.threshold_value, 24);
        }
        other => panic!("expected ElectricityFloorBreached, got {other:?}"),
    }

    // 2. Batch per job exceeded (8 > max 6).
    let mut over_batch = baseline_input(&grant);
    over_batch.batches = 8;
    match evaluate_standing_policy_submission(&policy, &over_batch) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            rejection: StandingPolicyRejectionV1::Escalated { record },
            ..
        } => {
            assert_eq!(
                record.trigger_kind,
                StandingPolicyEscalationTriggerKindV1::BatchPerJobExceeded
            );
        }
        other => panic!("expected BatchPerJobExceeded, got {other:?}"),
    }

    // 3. Transit loss exceeded (450 bps > max 300 bps).
    let mut high_loss = baseline_input(&grant);
    high_loss.transit_loss_bps = 450;
    match evaluate_standing_policy_submission(&policy, &high_loss) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            rejection: StandingPolicyRejectionV1::Escalated { record },
            ..
        } => {
            assert_eq!(
                record.trigger_kind,
                StandingPolicyEscalationTriggerKindV1::TransitLossExceeded
            );
        }
        other => panic!("expected TransitLossExceeded, got {other:?}"),
    }

    // 4. Durability below threshold (150_000 ppm < min 200_000 ppm).
    let mut worn_factory = baseline_input(&grant);
    worn_factory.durability_ppm = 150_000;
    match evaluate_standing_policy_submission(&policy, &worn_factory) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            rejection: StandingPolicyRejectionV1::Escalated { record },
            ..
        } => {
            assert_eq!(
                record.trigger_kind,
                StandingPolicyEscalationTriggerKindV1::DurabilityBelowThreshold
            );
        }
        other => panic!("expected DurabilityBelowThreshold, got {other:?}"),
    }

    // 5. Bound grant budget exhausted (spent 112 + quoted 16 > limit 120).
    let mut exhausted_grant = baseline_input(&grant);
    exhausted_grant.grant_spent_units = 112;
    match evaluate_standing_policy_submission(&policy, &exhausted_grant) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            rejection: StandingPolicyRejectionV1::Escalated { record },
            ..
        } => {
            assert_eq!(
                record.trigger_kind,
                StandingPolicyEscalationTriggerKindV1::GrantBudgetExhausted
            );
        }
        other => panic!("expected GrantBudgetExhausted, got {other:?}"),
    }

    // 6. Bound grant revoked immediately halts submission.
    let mut revoked_grant = grant.clone();
    revoked_grant.revoked = true;
    let mut with_revoked = baseline_input(&revoked_grant);
    with_revoked.grant = Some(&revoked_grant);
    match evaluate_standing_policy_submission(&policy, &with_revoked) {
        StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            rejection: StandingPolicyRejectionV1::Escalated { record },
            ..
        } => {
            assert_eq!(
                record.trigger_kind,
                StandingPolicyEscalationTriggerKindV1::GrantInvalidOrRevoked
            );
        }
        other => panic!("expected GrantInvalidOrRevoked, got {other:?}"),
    }
}

#[test]
fn prior_outcome_unknown_blocks_new_submissions_and_resume_until_reconciled() {
    let grant = sample_grant();
    let policy = sample_policy();

    let admitted = match evaluate_standing_policy_submission(&policy, &baseline_input(&grant)) {
        StandingPolicyAdmissionOutcomeV1::Admitted { updated_policy } => updated_policy,
        other => panic!("expected admission, got {other:?}"),
    };
    assert_eq!(admitted.in_flight_reserved_progress, 4);

    let (unknown_policy, unknown_event) = settle_standing_policy_request(
        &admitted,
        "req-1",
        StandingPolicySettlementOutcomeV1::MarkOutcomeUnknown,
        13,
        106,
    )
    .expect("mark request unknown");
    assert!(matches!(
        unknown_event,
        Some(StandingPolicyLifecycleEventV1::StandingPolicyEscalated {
            trigger_kind: StandingPolicyEscalationTriggerKindV1::PriorOutcomeUnknown,
            ..
        })
    ));

    // Attempting to resume while `req-1` is still OutcomeUnknown must fail closed.
    let premature_resume = StandingPolicyControlOperationV1::ResumeStandingPolicy {
        policy_id: unknown_policy.policy_id.clone(),
        expected_policy_revision: unknown_policy.revision,
        updated_guardrails: None,
        updated_bound_grant_id: None,
        expected_grant_revision: None,
        blocker_cleared_ack: true,
    };
    let err = apply_standing_policy_owner_operation(
        Some(&unknown_policy),
        "world-1",
        "owner-1",
        "starter_claim:agent-0:0",
        "agent-0",
        14,
        107,
        Some(&grant),
        &premature_resume,
    )
    .expect_err("cannot resume past unresolved OutcomeUnknown");
    assert_eq!(err, "standing_policy_prior_request_unresolved");

    // Once original request settles as Applied, in-flight reservation converts to settled_progress and owner can resume.
    let (reconciled, _) = settle_standing_policy_request(
        &unknown_policy,
        "req-1",
        StandingPolicySettlementOutcomeV1::Applied {
            receipt_id: "receipt-1".into(),
            settled_delta: 4,
        },
        15,
        108,
    )
    .expect("settle original request");
    assert_eq!(reconciled.in_flight_reserved_progress, 0);
    assert_eq!(reconciled.settled_progress, 4);

    let valid_resume = StandingPolicyControlOperationV1::ResumeStandingPolicy {
        policy_id: reconciled.policy_id.clone(),
        expected_policy_revision: reconciled.revision,
        updated_guardrails: None,
        updated_bound_grant_id: None,
        expected_grant_revision: None,
        blocker_cleared_ack: true,
    };
    let resumed = apply_standing_policy_owner_operation(
        Some(&reconciled),
        "world-1",
        "owner-1",
        "starter_claim:agent-0:0",
        "agent-0",
        16,
        109,
        Some(&grant),
        &valid_resume,
    )
    .expect("resume after original request reconciled");
    match resumed {
        StandingPolicyControlOutcomeV1::Mutated { policy, .. } => {
            assert_eq!(policy.status, StandingPolicyStatusV1::Active);
            assert_eq!(policy.settled_progress, 4);
        }
        other => panic!("expected resumed policy, got {other:?}"),
    }
}

#[test]
fn standing_policy_json_and_cbor_round_trip() {
    let policy = sample_policy();
    let json_bytes = serde_json::to_vec(&policy).expect("encode policy json");
    let from_json: StandingPolicyV1 =
        serde_json::from_slice(&json_bytes).expect("decode policy json");
    assert_eq!(from_json, policy);

    let cbor_bytes = serde_cbor::to_vec(&policy).expect("encode policy cbor");
    let from_cbor: StandingPolicyV1 =
        serde_cbor::from_slice(&cbor_bytes).expect("decode policy cbor");
    assert_eq!(from_cbor, policy);
}
