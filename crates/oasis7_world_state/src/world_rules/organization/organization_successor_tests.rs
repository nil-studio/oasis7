use super::*;
use crate::world_rules::{
    AgentIndustrialOrderV1, AgentIndustrialPhaseV1, AgentManufacturingQuoteV1, request_key,
};
use activity_close::tests::{assert_bytes, continuity, continuity_mut, registered};
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{approve, attach_estate, enable, event, fixture, hot_install, io, work};
use tests::install_case;

pub(super) const CASE: &str = "outer-case-key";
const MEMBER: &str = "member";
pub(super) const NOW: u64 = 12;
const LIMIT: usize = 1 << 24;

pub(in super::super) fn delivered(order_id: &str) -> AgentIndustrialOrderV1 {
    let quote = AgentManufacturingQuoteV1 {
        policy_version: 1,
        recipe_id: "agent-recipe".into(),
        owner_id: MEMBER.into(),
        owner_player_id: "member-player".into(),
        owner_source_id: "qualification".into(),
        world_binding: Some("world".into()),
        factory_id: "factory".into(),
        quoted_at: 5,
        expires_at: 8,
        quote_digest: "quote".into(),
        dependency_digest: "dependencies".into(),
        delivery_location_id: "location".into(),
        inputs: BTreeMap::new(),
        input_ledger: MaterialLedgerId::agent(MEMBER),
        electricity: 0,
        claim_cost: crate::AgentClaimCostQuote {
            reputation_tier: 1,
            claim_cap: 1,
            slot_index: 1,
            activation_fee_amount: 0,
            activation_fee_burn_amount: 0,
            activation_fee_treasury_amount: 0,
            claim_bond_amount: 0,
            upkeep_per_epoch: 0,
            release_cooldown_epochs: 0,
            grace_epochs: 0,
            idle_warning_epochs: 0,
            forced_idle_reclaim_epochs: 0,
            forced_reclaim_penalty_bps: 0,
        },
        upfront_liquid: 0,
        liquid_after_reservation: 0,
        electricity_after_reservation: 0,
        maintenance_per_tick: 0,
    };
    AgentIndustrialOrderV1 {
        order_id: order_id.into(),
        owner_id: MEMBER.into(),
        factory_id: "factory".into(),
        target_agent_id: format!("target-{order_id}"),
        policy_version: 1,
        inputs: BTreeMap::new(),
        confirmed_at: 5,
        ready_at: 6,
        delivered_at: Some(7),
        phase: AgentIndustrialPhaseV1::Delivered,
        quote,
        started_at: Some(5),
        produced_at: Some(6),
        blocked_at: None,
        completed_work_ticks: 12,
        last_progress_tick: Some(6),
        terminal_reason: None,
        refund_pending: false,
        refunded_at: None,
    }
}

pub(super) fn setup() -> WorldState {
    let mut state = fixture();
    attach_estate(&mut state);
    let event = enable(&state);
    approve(&mut state, &event);
    hot_install(&mut state, &event, 4);
    let registration = registered(&state).clone();
    let mut case = new_case(
        "embedded-case-id",
        "org",
        &registration,
        OrganizationCaseOriginV1::VoluntaryDissolution,
        None,
        6,
        2,
    )
    .unwrap();
    case.phase = OrganizationContinuityPhaseV1::CandidateCollection;
    case.notified_at_world_tick = Some(8);
    case.notified_at_clock = Some(4);
    let latest = continuity_mut(&mut state);
    latest.cases.insert(CASE.into(), case);
    latest
        .registrations
        .get_mut("org")
        .unwrap()
        .activity_evidence_complete_through_world_tick = NOW;
    latest.availability.insert(
        "org".into(),
        vec![OrganizationAvailabilityIntervalV1 {
            from_world_tick: 5,
            through_world_tick: NOW,
            world_writes_available: true,
            notice_available: true,
            remedy_available: true,
            evidence_status: OrganizationAvailabilityEvidenceStatusV1::Certified,
            world_binding: registration.world_binding,
            registration_receipt: registration.registration_receipt,
            certificate_hash: "fixture".into(),
        }],
    );
    state.world_rules.as_mut().unwrap().agent_orders.extend([
        ("outer-1".into(), delivered("delivered-1")),
        ("outer-2".into(), delivered("delivered-2")),
    ]);
    state.material_ledgers.insert(
        MaterialLedgerId::agent(MEMBER),
        BTreeMap::from([("budget".into(), 1), ("nonpositive".into(), -3)]),
    );
    state
}

pub(super) fn submit(state: &WorldState) -> DomainEvent {
    let mut event = event(
        1,
        "submit",
        Command::SubmitSuccessor {
            case_id: CASE.into(),
            expected_revision: 1,
            candidate_id: MEMBER.into(),
            scope_refs: registered(state).manifest_asset_refs.clone(),
            budget_ref: "agent:member".into(),
            qualification_receipts: vec!["delivered-1".into(), "delivered-2".into()],
            conflict_disclosures: BTreeSet::from(["none".into()]),
            acceptance_receipt: "accepted".into(),
        },
    );
    let DomainEvent::WorldRuleCommitted { actor_id, .. } = &mut event else {
        unreachable!()
    };
    *actor_id = MEMBER.into();
    event
}

pub(super) fn commit(state: &WorldState, candidate: &str) -> DomainEvent {
    event(
        2,
        "appoint",
        Command::CommitHandoff {
            case_id: CASE.into(),
            expected_revision: 2,
            candidate_id: candidate.into(),
            scope_refs: registered(state).manifest_asset_refs.clone(),
            governance_proposal_key: "handoff-approval".into(),
        },
    )
}

pub(super) fn assert_rejected(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    read: OrganizationAvailabilityRead<'_>,
    event: &DomainEvent,
    now: u64,
    reason: &str,
) {
    let error = ctx
        .prepare_organization_case(read, event, now, LIMIT)
        .unwrap_err();
    let OrganizationAvailabilityError::Rejected(error) = error else {
        panic!("{error:?}")
    };
    assert!(
        matches!(&*error, WorldError::ResourceBalanceInvalid { reason: observed }
        if observed == reason),
        "expected {reason}, got {error:?}"
    );
    assert!(!ctx.is_poisoned());
}

#[test]
fn successor_and_handoff_consume_latest_deliveries_budgets_and_case_rows() {
    let mut base = setup();
    let going = delivered("delivered-1");
    let mut revoked = going.clone();
    revoked.phase = AgentIndustrialPhaseV1::Cancelled;
    base.world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .insert("outer-1".into(), revoked.clone());
    let submission = submit(&base);
    let handoff = commit(&base, MEMBER);
    approve(&mut base, &handoff);
    let ledger = MaterialLedgerId::agent(MEMBER);
    let raised = BTreeMap::from([("budget".into(), 3), ("new".into(), 2)]);
    let spent = BTreeMap::from([("budget".into(), 2)]);
    let mut expected = base.clone();
    expected
        .world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .insert("outer-1".into(), going.clone());
    expected
        .material_ledgers
        .get_mut(&ledger)
        .unwrap()
        .extend(raised.clone());
    hot_install(&mut expected, &submission, NOW);
    hot_install(&mut expected, &handoff, NOW);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let delivered_stage = OrganizationActivityStage::IndustrialOrder {
        key: "outer-1",
        row: &going,
    };
    let budget_stage = OrganizationActivityStage::Material {
        ledger: &ledger,
        balances: &raised,
    };
    let prior = [delivered_stage, budget_stage];
    let withdrawn = [
        delivered_stage,
        budget_stage,
        OrganizationActivityStage::IndustrialOrder {
            key: "outer-1",
            row: &revoked,
        },
    ];
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&withdrawn),
        &submission,
        NOW,
        "organization_successor_qualification_unverified",
    );
    let candidate = ctx
        .prepare_organization_case(read.with_staged_activity(&prior), &submission, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let OrganizationCaseChange::Successor(change) = &candidate.change().change else {
        panic!("successor delta")
    };
    assert_eq!(change.candidate.budget_snapshot, raised);
    assert_eq!(change.candidate.submission_order, 1);
    assert_eq!(candidate.change().receipt.1.result_id, MEMBER);

    let candidate_stage = OrganizationActivityStage::Case(candidate.change());
    let valid = [delivered_stage, budget_stage, candidate_stage];
    let invalid = [
        delivered_stage,
        budget_stage,
        candidate_stage,
        OrganizationActivityStage::Material {
            ledger: &ledger,
            balances: &spent,
        },
    ];
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&invalid),
        &handoff,
        NOW,
        "organization_handoff_authority_or_qualification_invalid",
    );
    let paid = ctx
        .prepare_organization_case(read.with_staged_activity(&valid), &handoff, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let OrganizationCaseChange::Handoff(change) = &paid.change().change else {
        panic!("handoff delta")
    };
    assert_eq!(change.expires_at_clock, 8 + ORGANIZATION_GRANT_TICKS_V1);
    let after = [
        delivered_stage,
        budget_stage,
        candidate_stage,
        OrganizationActivityStage::Case(paid.change()),
    ];
    assert!(
        ctx.prepare_organization_case(read.with_staged_activity(&after), &handoff, NOW + 1, 0)
            .unwrap()
            .is_none()
    );
    let mut other = handoff.clone();
    let DomainEvent::WorldRuleCommitted { request_id, .. } = &mut other else {
        unreachable!()
    };
    *request_id = "another".into();
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&after),
        &other,
        NOW,
        "governance_proposal_already_consumed",
    );

    let mut actual = base.clone();
    actual
        .world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .insert("outer-1".into(), going);
    actual
        .material_ledgers
        .get_mut(&ledger)
        .unwrap()
        .extend(raised);
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install_case(&mut actual, candidate.transfer_into(&mut fee).unwrap());
    install_case(&mut actual, paid.transfer_into(&mut fee).unwrap());
    let case = &continuity(&actual).cases[CASE];
    assert_eq!(case.case_id, "embedded-case-id");
    assert_eq!(case.revision, 3);
    assert!(case.candidates[MEMBER].appointed);
    assert_eq!(
        case.stage_receipts,
        [
            "embedded-case-id".into(),
            request_key(MEMBER, "submit"),
            request_key("owner", "appoint")
        ]
    );
    assert_bytes(&actual, &expected);
}

#[test]
fn successor_missing_and_empty_budgets_follow_original_qualification_checks() {
    let mut base = setup();
    let submission = submit(&base);
    let ledger = MaterialLedgerId::agent(MEMBER);
    base.material_ledgers.remove(&ledger);
    let mut duplicate = submission.clone();
    let DomainEvent::WorldRuleCommitted {
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command:
                    Command::SubmitSuccessor {
                        qualification_receipts,
                        ..
                    },
            },
        ..
    } = &mut duplicate
    else {
        unreachable!()
    };
    qualification_receipts[1] = qualification_receipts[0].clone();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    assert_rejected(
        &mut ctx,
        read,
        &duplicate,
        NOW,
        "organization_successor_qualification_unverified",
    );
    assert_rejected(
        &mut ctx,
        read,
        &submission,
        NOW,
        "organization_successor_budget_missing",
    );
    let zero = BTreeMap::from([("nonpositive".into(), 0)]);
    let stage = [OrganizationActivityStage::Material {
        ledger: &ledger,
        balances: &zero,
    }];
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&stage),
        &submission,
        NOW,
        "organization_successor_budget_empty",
    );
    let mut native = base.clone();
    native.material_ledgers.insert(ledger, BTreeMap::new());
    assert!(
        matches!(PreparedWorldRule::prepare(&native, &submission, NOW),
        Err(WorldError::ResourceBalanceInvalid { reason }) if reason == "organization_successor_budget_empty")
    );
}

#[test]
fn paid_successor_exact_short_and_cancel_preserve_the_source() {
    let base = setup();
    let submission = submit(&base);
    let original = serde_cbor::to_vec(&base).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let mut exact = LIMIT;
    for mode in 0..4 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut visits = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || {
            visits += 1;
            mode == 3 && visits >= 28
        })
        .unwrap();
        let result = ctx.prepare_organization_case(
            read,
            &submission,
            NOW,
            if mode == 2 { exact - 1 } else { exact },
        );
        if mode < 2 {
            let value = result.unwrap().unwrap();
            if mode == 0 {
                exact = value.reserved_owned_bytes();
            }
            assert_eq!(value.reserved_owned_bytes(), exact);
            let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
            let mut fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
            assert!(value.transfer_into(&mut fee).is_err());
            assert_eq!(foreign.used(), 0);
        } else {
            assert!(matches!(
                result,
                Err(OrganizationAvailabilityError::Control(_))
            ));
            assert!(ctx.is_poisoned());
        }
        drop(ctx);
        assert_eq!(pool.used(), 0);
        assert_eq!(serde_cbor::to_vec(&base).unwrap(), original);
    }
}

#[test]
fn live_grant_precedes_candidate_lookup_and_designated_candidate_replaces_expired_grant() {
    let mut base = setup();
    let mut external_submit = submit(&base);
    let DomainEvent::WorldRuleCommitted {
        actor_id,
        request_id,
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command:
                    Command::SubmitSuccessor {
                        candidate_id,
                        budget_ref,
                        qualification_receipts,
                        ..
                    },
            },
        ..
    } = &mut external_submit
    else {
        unreachable!()
    };
    *actor_id = "external".into();
    *request_id = "external-submit".into();
    *candidate_id = "external".into();
    *budget_ref = "agent:external".into();
    for id in qualification_receipts {
        *id = format!("external-{id}");
        let mut order = delivered(id);
        order.owner_id = "external".into();
        base.world_rules
            .as_mut()
            .unwrap()
            .agent_orders
            .insert(id.clone(), order);
    }
    base.material_ledgers.insert(
        MaterialLedgerId::agent("external"),
        BTreeMap::from([("budget".into(), 4)]),
    );
    hot_install(&mut base, &external_submit, NOW);
    let row = continuity_mut(&mut base).cases.get_mut(CASE).unwrap();
    row.candidates.get_mut("external").unwrap().appointed = true;
    row.handoff_candidate_id = Some("external".into());
    row.handoff_scope_refs = row.manifest_asset_refs.clone();
    row.handoff_expires_at_clock = Some(8);
    let mut member_submit = submit(&base);
    let DomainEvent::WorldRuleCommitted {
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command:
                    Command::SubmitSuccessor {
                        expected_revision, ..
                    },
            },
        ..
    } = &mut member_submit
    else {
        unreachable!()
    };
    *expected_revision = 2;
    hot_install(&mut base, &member_submit, NOW);

    let appoint = |id: &str| {
        let mut event = commit(&base, id);
        let DomainEvent::WorldRuleCommitted {
            command:
                WorldRuleCommandV1::OrganizationContinuity {
                    command:
                        Command::CommitHandoff {
                            expected_revision, ..
                        },
                },
            ..
        } = &mut event
        else {
            unreachable!()
        };
        *expected_revision = 3;
        event
    };
    let missing = appoint("missing");
    let neutral = appoint("external");
    let handoff = appoint(MEMBER);
    approve(&mut base, &handoff);
    let mut expected = base.clone();
    hot_install(&mut expected, &handoff, NOW);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    assert_rejected(
        &mut ctx,
        read,
        &missing,
        NOW - 1,
        "organization_handoff_already_active",
    );
    assert_rejected(
        &mut ctx,
        read,
        &missing,
        NOW,
        "organization_successor_candidate_missing",
    );
    assert_rejected(
        &mut ctx,
        read,
        &neutral,
        NOW,
        "organization_handoff_authority_or_qualification_invalid",
    );
    let paid = ctx
        .prepare_organization_case(read, &handoff, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let OrganizationCaseChange::Handoff(change) = &paid.change().change else {
        panic!("handoff delta")
    };
    assert_eq!(change.previous_candidate_id.as_deref(), Some("external"));
    assert_eq!(change.candidate_id, MEMBER);
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install_case(&mut base, paid.transfer_into(&mut fee).unwrap());
    let case = &continuity(&base).cases[CASE];
    assert!(!case.candidates["external"].appointed);
    assert!(case.candidates[MEMBER].appointed);
    assert_bytes(&base, &expected);
}
