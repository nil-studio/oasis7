use super::*;
use crate::world_rules::request_key;
use activity_close::tests::{assert_bytes, continuity, continuity_mut, registered};
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{approve, event, hot_install, io, work};
use successor_tests::{CASE, NOW, assert_rejected, commit, setup, submit};
use tests::install_case;

const LIMIT: usize = 1 << 24;
const ACTOR: &str = "external";
const REMEDY: &str = "remedy";

fn make_case_identity_native(state: &mut WorldState) {
    continuity_mut(state).cases.get_mut(CASE).unwrap().case_id = CASE.into();
}

fn make_submit(
    event_id: &str,
    remedy_id: &str,
    case_id: &str,
    revision: u64,
    scope: &str,
    fact: &str,
) -> DomainEvent {
    event(
        3,
        event_id,
        Command::SubmitRemedy {
            case_id: case_id.into(),
            expected_revision: revision,
            request_id: remedy_id.into(),
            kind: RemedyKind::Reclaim,
            scope_refs: BTreeSet::from([scope.into()]),
            fact_ref: fact.into(),
            evidence_refs: vec![fact.into()],
        },
    )
}

fn make_resolution(
    event_id: &str,
    remedy_id: &str,
    revision: u64,
    scope: Option<&str>,
    fact: &str,
) -> DomainEvent {
    let mut resolution = event(
        4,
        event_id,
        Command::ResolveRemedy {
            case_id: CASE.into(),
            expected_revision: revision,
            request_id: remedy_id.into(),
            outcome: if scope.is_some() {
                RemedyOutcome::Supported
            } else {
                RemedyOutcome::Rejected
            },
            supported_scope_refs: scope.into_iter().map(str::to_owned).collect(),
            adjudication_ref: fact.into(),
            governance_proposal_key: format!("{event_id}-approval"),
        },
    );
    let DomainEvent::WorldRuleCommitted { actor_id, .. } = &mut resolution else {
        unreachable!()
    };
    *actor_id = ACTOR.into();
    resolution
}

fn approve_resolution(base: &mut WorldState, event: &DomainEvent) {
    approve(base, event);
    let DomainEvent::WorldRuleCommitted { command, .. } = event else {
        unreachable!()
    };
    let proposal = command.governance_proposal().unwrap();
    base.governance_proposals
        .get_mut(proposal)
        .unwrap()
        .proposer_agent_id = ACTOR.into();
}

#[test]
fn staged_handoff_partial_then_full_reclaim_matches_native_installation() {
    let mut base = setup();
    make_case_identity_native(&mut base);
    let candidate = submit(&base);
    let grant = commit(&base, "member");
    approve(&mut base, &grant);
    let scope = registered(&base)
        .manifest_asset_refs
        .first()
        .unwrap()
        .clone();
    let whole_case = format!("case:{CASE}");
    let first = make_submit("claim-part", "part", CASE, 3, &scope, "appoint");
    let part = make_resolution("resolve-part", "part", 4, Some(&scope), "appoint");
    let second = make_submit("claim-all", "all", CASE, 5, &whole_case, "appoint");
    let all = make_resolution("resolve-all", "all", 6, Some(&whole_case), "appoint");
    approve_resolution(&mut base, &part);
    approve_resolution(&mut base, &all);
    let events = [&candidate, &grant, &first, &part, &second, &all];
    let mut expected = base.clone();
    for event in events {
        hot_install(&mut expected, event, NOW);
    }

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let mut changes: Vec<OwnedOrganizationCaseDelta> = Vec::new();
    for event in events {
        let stages = changes
            .iter()
            .map(|item| OrganizationActivityStage::Case(item.change()))
            .collect::<Vec<_>>();
        changes.push(
            ctx.prepare_organization_case(read.with_staged_activity(&stages), event, NOW, LIMIT)
                .unwrap()
                .unwrap(),
        );
    }
    let OrganizationCaseChange::Resolution(part) = &changes[3].change().change else {
        panic!("partial reclaim")
    };
    assert!(!part.reclaim.as_ref().unwrap().clears_handoff);
    assert!(part.reclaim.as_ref().unwrap().unappoint.is_none());
    let OrganizationCaseChange::Resolution(all) = &changes[5].change().change else {
        panic!("full reclaim")
    };
    assert_eq!(changes[5].change().receipt.1.result_id, "all");
    assert!(all.reclaim.as_ref().unwrap().clears_handoff);
    assert_eq!(
        all.reclaim.as_ref().unwrap().unappoint.as_deref(),
        Some("member")
    );
    let mut actual = base;
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    for change in changes {
        install_case(&mut actual, change.transfer_into(&mut fee).unwrap());
    }
    let case = &continuity(&actual).cases[CASE];
    assert!(!case.candidates["member"].appointed);
    assert!(case.handoff_scope_refs.is_empty());
    assert!(case.handoff_candidate_id.is_none());
    assert!(case.handoff_expires_at_clock.is_none());
    assert_eq!(
        case.quarantined_scope_refs,
        BTreeSet::from([scope, whole_case])
    );
    assert_eq!(case.revision, 7);
    assert_eq!(
        case.stage_receipts.last(),
        Some(&request_key(ACTOR, "resolve-all"))
    );
    assert_bytes(&actual, &expected);
}

fn dispute(base: &WorldState, fact_id: &str, request_id: &str) -> WorldRuleReceiptV1 {
    let DomainEvent::WorldRuleCommitted { mut command, .. } = submit(base) else {
        unreachable!()
    };
    let WorldRuleCommandV1::OrganizationContinuity {
        command: Command::SubmitSuccessor { case_id, .. },
    } = &mut command
    else {
        unreachable!()
    };
    *case_id = continuity(base).cases[CASE].case_id.clone();
    WorldRuleReceiptV1 {
        request_id: request_id.into(),
        actor_id: "member".into(),
        command,
        committed_at: NOW,
        result_id: fact_id.into(),
    }
}

#[test]
fn alias_evidence_ambiguity_and_cancelled_independence_follow_original_domains() {
    let mut base = setup();
    let outer = format!("case:{CASE}");
    let embedded = format!("case:{}", continuity(&base).cases[CASE].case_id);
    let stored = dispute(&base, "result-id", "disputed");
    let stage = [OrganizationActivityStage::RuleReceipt {
        key: "storage-key",
        row: &stored,
    }];
    let valid = make_submit("submit-remedy", REMEDY, CASE, 1, &outer, "disputed");
    let bad_scope = make_submit("bad-scope", REMEDY, CASE, 1, &embedded, "disputed");
    let bad_evidence = make_submit("bad-evidence", REMEDY, CASE, 1, &outer, "storage-key");
    let resolution = make_resolution("resolve-cancelled", REMEDY, 2, Some(&outer), "disputed");
    approve_resolution(&mut base, &resolution);
    let mut native = base.clone();
    native
        .world_rules
        .as_mut()
        .unwrap()
        .requests
        .insert("storage-key".into(), stored.clone());
    hot_install(&mut native, &valid, NOW);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base).with_staged_activity(&stage);
    for event in [&bad_scope, &bad_evidence] {
        assert_rejected(
            &mut ctx,
            read,
            event,
            NOW,
            "organization_remedy_evidence_or_scope_invalid",
        );
    }
    let mut actual = base;
    let fresh = ctx
        .prepare_organization_case(
            OrganizationAvailabilityRead::from_world(&actual).with_staged_activity(&stage),
            &valid,
            NOW,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install_case(&mut actual, fresh.transfer_into(&mut fee).unwrap());

    // The original resolution allows Cancelled and evaluates the evidence
    // without requiring a fresh manifest.
    for state in [&mut actual, &mut native] {
        continuity_mut(state).cases.get_mut(CASE).unwrap().phase =
            OrganizationContinuityPhaseV1::Cancelled;
        continuity_mut(state)
            .registrations
            .get_mut("org")
            .unwrap()
            .manifest_root = "drifting".into();
    }
    let duplicate = [
        stage[0],
        OrganizationActivityStage::RuleReceipt {
            key: "distinct-storage-key",
            row: &stored,
        },
    ];
    assert_rejected(
        &mut ctx,
        OrganizationAvailabilityRead::from_world(&actual).with_staged_activity(&duplicate),
        &resolution,
        NOW,
        "organization_remedy_review_blocked",
    );
    let mut conflicted = actual.clone();
    conflicted
        .starter_oc_claims
        .get_mut(ACTOR)
        .unwrap()
        .player_id = "member-player".into();
    continuity_mut(&mut conflicted)
        .registrations
        .get_mut("org")
        .unwrap()
        .controller_bindings
        .get_mut(ACTOR)
        .unwrap()
        .player_id = "member-player".into();
    assert_rejected(
        &mut ctx,
        OrganizationAvailabilityRead::from_world(&conflicted).with_staged_activity(&stage),
        &resolution,
        NOW,
        "organization_remedy_review_blocked",
    );
    let paid = ctx
        .prepare_organization_case(
            OrganizationAvailabilityRead::from_world(&actual).with_staged_activity(&stage),
            &resolution,
            NOW,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let OrganizationCaseChange::Resolution(change) = &paid.change().change else {
        panic!("cancelled resolution")
    };
    assert!(change.reclaim.is_none());
    actual
        .world_rules
        .as_mut()
        .unwrap()
        .requests
        .insert("storage-key".into(), stored);
    install_case(&mut actual, paid.transfer_into(&mut fee).unwrap());
    hot_install(&mut native, &resolution, NOW);
    assert!(
        continuity(&actual).cases[CASE]
            .quarantined_scope_refs
            .contains(&outer)
    );
    assert_eq!(
        continuity(&actual).cases[CASE].phase,
        OrganizationContinuityPhaseV1::Cancelled
    );
    assert_bytes(&actual, &native);
}

#[test]
fn staged_pending_remedy_blocks_handoff_until_denied() {
    let mut base = setup();
    make_case_identity_native(&mut base);
    let candidate = submit(&base);
    hot_install(&mut base, &candidate, NOW);
    let scope = registered(&base)
        .manifest_asset_refs
        .first()
        .unwrap()
        .clone();
    let remedy = make_submit("reclaim", REMEDY, CASE, 2, &scope, "submit");
    let resolution = make_resolution("deny", REMEDY, 3, None, "submit");
    approve_resolution(&mut base, &resolution);
    let mut handoff = commit(&base, "member");
    fn set_revision(event: &mut DomainEvent, revision: u64) {
        let DomainEvent::WorldRuleCommitted {
            command:
                WorldRuleCommandV1::OrganizationContinuity {
                    command:
                        Command::CommitHandoff {
                            expected_revision, ..
                        },
                },
            ..
        } = event
        else {
            unreachable!()
        };
        *expected_revision = revision;
    }
    set_revision(&mut handoff, 4);
    approve(&mut base, &handoff);
    let mut pending_handoff = handoff.clone();
    set_revision(&mut pending_handoff, 3);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let pending = ctx
        .prepare_organization_case(read, &remedy, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let pending_stage = [OrganizationActivityStage::Case(pending.change())];
    let mut cross_case = base.clone();
    let OrganizationCaseChange::Remedy(change) = &pending.change().change else {
        panic!("pending remedy")
    };
    let mut cancelled = continuity(&cross_case).cases[CASE].clone();
    cancelled.case_id = "archived-case".into();
    cancelled.phase = OrganizationContinuityPhaseV1::Cancelled;
    cancelled
        .remedies
        .insert(REMEDY.into(), (*change.row).clone());
    continuity_mut(&mut cross_case)
        .cases
        .insert("archived-outer".into(), cancelled);
    let mut cross_handoff = handoff.clone();
    set_revision(&mut cross_handoff, 2);
    approve(&mut cross_case, &cross_handoff);
    assert_rejected(
        &mut ctx,
        OrganizationAvailabilityRead::from_world(&cross_case),
        &cross_handoff,
        NOW,
        "organization_handoff_authority_or_qualification_invalid",
    );
    continuity_mut(&mut cross_case)
        .cases
        .get_mut("archived-outer")
        .unwrap()
        .remedies
        .get_mut(REMEDY)
        .unwrap()
        .scope_refs = BTreeSet::from(["different-asset".into()]);
    assert!(
        ctx.prepare_organization_case(
            OrganizationAvailabilityRead::from_world(&cross_case),
            &cross_handoff,
            NOW,
            LIMIT,
        )
        .unwrap()
        .is_some()
    );
    assert_rejected(
        &mut ctx,
        read.with_staged_activity(&pending_stage),
        &pending_handoff,
        NOW,
        "organization_handoff_authority_or_qualification_invalid",
    );
    let denied = ctx
        .prepare_organization_case(
            read.with_staged_activity(&pending_stage),
            &resolution,
            NOW,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let after = [
        pending_stage[0],
        OrganizationActivityStage::Case(denied.change()),
    ];
    let granted = ctx
        .prepare_organization_case(read.with_staged_activity(&after), &handoff, NOW, LIMIT)
        .unwrap()
        .unwrap();
    let mut expected = base.clone();
    for event in [&remedy, &resolution, &handoff] {
        hot_install(&mut expected, event, NOW);
    }
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    for delta in [pending, denied, granted] {
        install_case(&mut base, delta.transfer_into(&mut fee).unwrap());
    }
    assert_bytes(&base, &expected);
}

#[test]
fn paid_resolution_exact_short_foreign_and_cancel_preserve_sources() {
    let mut base = setup();
    make_case_identity_native(&mut base);
    let candidate = submit(&base);
    hot_install(&mut base, &candidate, NOW);
    let scope = registered(&base)
        .manifest_asset_refs
        .first()
        .unwrap()
        .clone();
    let remedy = make_submit("claim", REMEDY, CASE, 2, &scope, "submit");
    hot_install(&mut base, &remedy, NOW);
    let event = make_resolution("resolve", REMEDY, 3, Some(&scope), "submit");
    approve_resolution(&mut base, &event);
    let read = OrganizationAvailabilityRead::from_world(&base);
    let original = serde_cbor::to_vec(&base).unwrap();
    let mut exact = LIMIT;
    for mode in 0..4 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut steps = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || {
            steps += 1;
            mode == 3 && steps >= 30
        })
        .unwrap();
        let result = ctx.prepare_organization_case(
            read,
            &event,
            NOW,
            if mode == 2 { exact - 1 } else { exact },
        );
        if mode < 2 {
            let paid = result.unwrap().unwrap();
            if mode == 0 {
                exact = paid.reserved_owned_bytes();
            }
            assert_eq!(paid.reserved_owned_bytes(), exact);
            let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
            let mut fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
            assert!(paid.transfer_into(&mut fee).is_err());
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
