use super::*;
use crate::world_rules::request_key;
use activity_close::tests::{
    assert_bytes, close, continuity, continuity_mut, install_close, registered, setup, start_source,
};
use availability::tests::{install_fixture as install_availability, recorded_with_channels};
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{
    approve, event, hot_install, install as install_registration, io, register, work,
};

const LIMIT: usize = 1 << 24;

pub(super) fn install_case(world: &mut WorldState, delta: OrganizationCaseDelta) {
    let rules = world.world_rules.as_mut().unwrap();
    if let OrganizationCaseChange::Custody(change) = &delta.change {
        if change.update_deposit {
            let deposit = rules
                .organization_estate
                .get_mut(&change.asset_key)
                .unwrap();
            deposit.disposed = true;
            deposit.effect_receipt = Some(change.consumed_effect.clone());
        }
        world
            .material_ledgers
            .entry(change.credit.ledger.clone())
            .or_default()
            .insert(change.credit.material.clone(), change.credit.balance);
    }
    delta
        .change
        .install(&mut rules.organization_continuity, delta.case_key);
    rules.requests.insert(delta.receipt.0, delta.receipt.1);
    if let Some((id, result)) = delta.governance_effect {
        rules.governance_effects.insert(id, result);
    }
    if let Some((actor, now)) = delta.activity {
        world.agents.get_mut(&actor).unwrap().last_active = now;
    }
}

fn persisted_interval(
    base: &mut WorldState,
    from: u64,
    through: u64,
    status: OrganizationAvailabilityEvidenceStatusV1,
) {
    let receipt = registered(base).registration_receipt.clone();
    let history = continuity_mut(base)
        .availability
        .entry("org".into())
        .or_default();
    history.push(OrganizationAvailabilityIntervalV1 {
        from_world_tick: from,
        through_world_tick: through,
        world_writes_available: true,
        notice_available: true,
        remedy_available: true,
        evidence_status: status,
        world_binding: "world".into(),
        registration_receipt: receipt,
        certificate_hash: String::new(),
    });
}

fn voluntary(kind: VoluntaryKind, base: &WorldState) -> DomainEvent {
    event(
        1,
        "voluntary",
        Command::OpenVoluntaryCase {
            organization_id: "org".into(),
            expected_charter_hash: registered(base).charter_hash.clone(),
            governance_proposal_key: "voluntary-approval".into(),
            kind,
        },
    )
}

fn notice(
    key: &str,
    row: &OrganizationContinuityCaseV1,
    recipients: BTreeSet<String>,
) -> DomainEvent {
    let reason = match row.origin {
        OrganizationCaseOriginV1::Dormancy => "organization_dormancy_continuity",
        OrganizationCaseOriginV1::VoluntaryDissolution => "organization_voluntary_dissolution",
        OrganizationCaseOriginV1::VoluntaryReorganization => {
            "organization_voluntary_reorganization"
        }
    };
    event(
        0,
        "notice",
        Command::PublishNotice {
            case_id: key.into(),
            expected_revision: row.revision,
            recipient_ids: recipients,
            scope_refs: row.manifest_asset_refs.clone(),
            reason_code: reason.into(),
            trigger_fact_ref: row
                .trigger_activity_receipt
                .clone()
                .unwrap_or_else(|| row.registration_receipt.clone()),
            evidence_refs: vec![row.manifest_root.clone(), row.registration_receipt.clone()],
            allowed_actions: default_notice_allowed_actions(),
            restricted_actions: default_notice_restricted_actions(),
        },
    )
}

fn advance(key: &str, revision: u64) -> DomainEvent {
    event(
        0,
        &format!("advance-{revision}"),
        Command::AdvancePhase {
            case_id: key.into(),
            expected_revision: revision,
        },
    )
}

#[test]
fn lifecycle_census_matches_native_order_notice_phase_and_unknown() {
    use OrganizationAvailabilityEvidenceStatusV1::Certified;
    let mut base = setup();
    let now = 12;
    persisted_interval(&mut base, 5, now, Certified);
    let mut other = registered(&base).clone();
    other.organization_id = "z-unavailable".into();
    continuity_mut(&mut base)
        .registrations
        .insert("00-unavailable-outer".into(), other);
    let registration = registered(&base).clone();
    let mut first = new_case(
        "z-embedded-first",
        "org",
        &registration,
        OrganizationCaseOriginV1::VoluntaryDissolution,
        None,
        6,
        2,
    )
    .unwrap();
    let mut second = first.clone();
    second.case_id = "a-embedded-second".into();
    continuity_mut(&mut base)
        .cases
        .insert("last".into(), second);
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let baseline = memory.used();
    for phase in [
        OrganizationContinuityPhaseV1::AwaitingNotice,
        OrganizationContinuityPhaseV1::Protection,
    ] {
        first.phase = phase;
        first.candidate_window_starts_at_clock = Some(3);
        continuity_mut(&mut base)
            .cases
            .insert("first".into(), first.clone());
        let expected = continuity(&base).lifecycle_commands(&base, now).unwrap();
        let selected = ctx
            .prepare_organization_lifecycle_census(
                OrganizationAvailabilityRead::from_world(&base),
                now,
                LIMIT,
            )
            .unwrap();
        assert_eq!(&*selected, &expected);
        assert_eq!(selected.len(), 2);
        assert!(
            matches!(&selected[0].2, Command::FinalizeAvailabilityUnknown { organization_id, .. } if organization_id == "z-unavailable")
        );
        assert!(matches!(&selected[1].2,
            Command::PublishNotice { case_id, .. } | Command::AdvancePhase { case_id, .. }
            if case_id == "z-embedded-first"));
        drop(selected);
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn lifecycle_census_borrows_closed_availability_and_native_activity_ties() {
    use OrganizationAvailabilityEvidenceStatusV1::Certified;
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let now = ORGANIZATION_INACTIVITY_TICKS_V1 + 7;
    persisted_interval(&mut base, 5, now - 1, Certified);
    let row = continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap();
    row.last_accounted_world_tick = now - 1;
    row.activity_evidence_complete_through_world_tick = now - 1;
    row.activity_close_cursor_world_tick = now - 1;
    row.activity_evidence_paused_reason = None;
    for (key, source) in [("a-outer", "z-source"), ("z-outer", "a-source")] {
        continuity_mut(&mut base)
            .activity_receipts
            .entry("org".into())
            .or_default()
            .insert(
                key.into(),
                OrganizationActivityReceiptV1 {
                    source_ref: source.into(),
                    world_tick: 6,
                    kind: OrganizationActivityKindV1::AuthorizedBusinessDecision,
                },
            );
    }
    let availability = recorded_with_channels(&mut base, now, now, (true, true, true));
    let close_event = close(&base, now, 10);
    let mut native = base.clone();
    hot_install(&mut native, &availability, now);
    hot_install(&mut native, &close_event, now);

    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let availability = ctx
        .prepare_organization_availability(read, &availability, now, LIMIT)
        .unwrap()
        .unwrap();
    let earlier_availability = [availability.change()];
    let read = read.with_staged(&earlier_availability);
    let close = ctx
        .prepare_organization_activity_close(read, &close_event, now, LIMIT)
        .unwrap()
        .unwrap();
    let earlier_activity = [OrganizationActivityStage::Close(close.change())];
    let read = read.with_staged_activity(&earlier_activity);
    let expected = continuity(&native)
        .lifecycle_commands(&native, now)
        .unwrap();
    let actual = ctx
        .prepare_organization_lifecycle_census(read, now, LIMIT)
        .unwrap();
    assert_eq!(&*actual, &expected);
    assert!(
        matches!(&actual[0].2, Command::OpenDormancyCase { trigger_activity_receipt, .. } if trigger_activity_receipt.as_deref() == Some("a-source"))
    );
    drop(actual);

    let before = memory.used();
    assert!(matches!(
        ctx.prepare_organization_lifecycle_census(read, now, 1),
        Err(OrganizationAvailabilityError::Control(_))
    ));
    assert_eq!(memory.used(), before);
    let mut quota = io();
    let mut cancelled =
        ControlPageContext::new(&memory, &mut quota, work(), 1 << 20, || true).unwrap();
    assert!(matches!(
        cancelled.prepare_organization_lifecycle_census(read, now, LIMIT),
        Err(OrganizationAvailabilityError::Control(_))
    ));
    drop(cancelled);
    assert_eq!(memory.used(), before);
}

fn reject(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    read: OrganizationAvailabilityRead<'_>,
    event: &DomainEvent,
    now: u64,
    expected: &str,
) {
    let paid = ctx
        .prepare_organization_case(read, event, now, LIMIT)
        .unwrap_err();
    let OrganizationAvailabilityError::Rejected(error) = paid else {
        panic!("expected business rejection {expected}, got {paid:?}");
    };
    assert!(
        matches!(&*error, WorldError::ResourceBalanceInvalid { reason }
        if reason == expected),
        "expected {expected}, got {error:?}"
    );
    assert!(!ctx.is_poisoned());
}

#[test]
fn staged_availability_close_and_later_case_cancellation_preserve_dormancy() {
    use OrganizationAvailabilityEvidenceStatusV1::{Certified, Unknown};
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let now = ORGANIZATION_INACTIVITY_TICKS_V1 + 5;
    persisted_interval(&mut base, 5, 5, Unknown);
    persisted_interval(&mut base, 6, now - 1, Certified);
    let row = continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap();
    row.last_accounted_world_tick = now - 1;
    row.activity_evidence_complete_through_world_tick = now - 1;
    row.activity_close_cursor_world_tick = now - 1;
    row.activity_evidence_paused_reason = None;
    let manifest = row.manifest_root.clone();
    for (outer, source, tick) in [
        ("outer-uncovered", "uncovered", 5),
        ("outer-future", "future", now + 1),
    ] {
        continuity_mut(&mut base)
            .activity_receipts
            .entry("org".into())
            .or_default()
            .insert(
                outer.into(),
                OrganizationActivityReceiptV1 {
                    source_ref: source.into(),
                    world_tick: tick,
                    kind: OrganizationActivityKindV1::AuthorizedBusinessDecision,
                },
            );
    }
    let availability = recorded_with_channels(&mut base, now, now, (true, true, true));
    let close_event = close(&base, now, 10);
    let dormancy = event(
        0,
        "dormancy",
        Command::OpenDormancyCase {
            organization_id: "org".into(),
            expected_manifest_root: manifest,
            trigger_activity_receipt: Some("uncovered".into()),
        },
    );
    base.economic_contracts
        .get_mut("contract-b")
        .unwrap()
        .expires_at = now + 3;
    let register = register(&base, "contract-b");
    approve(&mut base, &register);
    let mut expected = base.clone();
    hot_install(&mut expected, &availability, now);
    hot_install(&mut expected, &close_event, now);
    hot_install(&mut expected, &dormancy, now);
    let late_close = close(&expected, now + 2, 11);
    hot_install(&mut expected, &late_close, now + 2);
    hot_install(&mut expected, &register, now + 2);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    reject(
        &mut ctx,
        read,
        &dormancy,
        now - 1,
        "organization_inactivity_window_pending",
    );
    let availability = ctx
        .prepare_organization_availability(read, &availability, now, LIMIT)
        .unwrap()
        .unwrap();
    let avails = [availability.change()];
    let close_delta = ctx
        .prepare_organization_activity_close(read.with_staged(&avails), &close_event, now, LIMIT)
        .unwrap()
        .unwrap();
    let after_close = [OrganizationActivityStage::Close(close_delta.change())];
    let open = ctx
        .prepare_organization_case(
            read.with_staged(&avails).with_staged_activity(&after_close),
            &dormancy,
            now,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    assert!(
        matches!(&open.change().change, OrganizationCaseChange::Open(row)
        if row.opened_at_clock == ORGANIZATION_INACTIVITY_TICKS_V1 && row.trigger_activity_receipt.as_deref() == Some("uncovered"))
    );
    let after_open = [
        OrganizationActivityStage::Close(close_delta.change()),
        OrganizationActivityStage::Case(open.change()),
    ];
    let blocked = ctx
        .prepare_organization_registration(
            read.with_staged(&avails).with_staged_activity(&after_open),
            &register,
            now + 2,
            LIMIT,
        )
        .unwrap_err();
    assert!(
        matches!(blocked, OrganizationAvailabilityError::Rejected(error)
        if matches!(&*error, WorldError::ResourceBalanceInvalid { reason }
            if reason == "organization_activity_source_registration_denied"))
    );
    let cancellation = ctx
        .prepare_organization_activity_close(
            read.with_staged(&avails).with_staged_activity(&after_open),
            &late_close,
            now + 2,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        cancellation.change().cancellations[0].case_key,
        request_key("owner", "dormancy")
    );

    let after_cancel = [
        after_open[0],
        after_open[1],
        OrganizationActivityStage::Close(cancellation.change()),
    ];
    let source = ctx
        .prepare_organization_registration(
            read.with_staged(&avails)
                .with_staged_activity(&after_cancel),
            &register,
            now + 2,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let mut actual = base.clone();
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install_availability(availability.transfer_into(&mut fee).unwrap(), &mut actual);
    install_close(&mut actual, close_delta.transfer_into(&mut fee).unwrap());
    install_case(&mut actual, open.transfer_into(&mut fee).unwrap());
    install_close(&mut actual, cancellation.transfer_into(&mut fee).unwrap());
    install_registration(&mut actual, source.transfer_into(&mut fee).unwrap());
    assert_bytes(&actual, &expected);
}

fn asset(disposed: bool, contributor: &str) -> OrganizationManifestAssetV1 {
    OrganizationManifestAssetV1 {
        asset_ref: contributor.into(),
        source_receipt: "deposit".into(),
        organization_id: "org".into(),
        contributor_id: contributor.into(),
        material: "ore".into(),
        amount: 1,
        held_in_trust: true,
        version: 1,
        disposed,
        effect_receipt: None,
    }
}

#[test]
fn staged_notice_and_three_phase_windows_match_hot_with_system_receipts() {
    let initial_base = setup();
    for kind in [VoluntaryKind::Dissolution, VoluntaryKind::Reorganization] {
        let mut base = initial_base.clone();
        let open_event = voluntary(kind, &base);
        approve(&mut base, &open_event);
        let notice_at = 6;
        let protection_at = notice_at + ORGANIZATION_NOTICE_TICKS_V1;
        let protected_at = protection_at + ORGANIZATION_PROTECTION_TICKS_V1;
        let collection_at = protected_at - ORGANIZATION_CANDIDATE_TICKS_V1;
        persisted_interval(
            &mut base,
            5,
            protected_at,
            OrganizationAvailabilityEvidenceStatusV1::Certified,
        );
        let mut expected = base.clone();
        hot_install(&mut expected, &open_event, 5);
        let case_key = request_key("owner", "voluntary");
        let trust_asset = asset(false, "external");
        let disposed_asset = asset(true, "retired");
        continuity_mut(&mut expected).assets.extend([
            ("outer-active".into(), trust_asset.clone()),
            ("outer-disposed".into(), disposed_asset.clone()),
        ]);
        expected.gameplay_policy.blocked_agents.push("owner".into());
        let notice_event = notice(
            &case_key,
            &continuity(&expected).cases[&case_key],
            BTreeSet::from(["owner".into(), "member".into(), "external".into()]),
        );
        hot_install(&mut expected, &notice_event, notice_at);
        let events = [
            advance(&case_key, 2),
            advance(&case_key, 3),
            advance(&case_key, 4),
        ];
        for (event, now) in events
            .iter()
            .zip([protection_at, collection_at, protected_at])
        {
            hot_install(&mut expected, event, now);
        }
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
        let open = ctx
            .prepare_organization_case(
                OrganizationAvailabilityRead::from_world(&base),
                &open_event,
                5,
                LIMIT,
            )
            .unwrap()
            .unwrap();
        base.gameplay_policy.blocked_agents.push("owner".into());
        let read = OrganizationAvailabilityRead::from_world(&base);
        let mut stages = vec![
            OrganizationActivityStage::Case(open.change()),
            OrganizationActivityStage::Asset {
                key: "outer-active",
                row: &trust_asset,
            },
            OrganizationActivityStage::Asset {
                key: "outer-disposed",
                row: &disposed_asset,
            },
        ];
        let notice = ctx
            .prepare_organization_case(
                read.with_staged_activity(&stages),
                &notice_event,
                notice_at,
                LIMIT,
            )
            .unwrap()
            .unwrap();
        stages.push(OrganizationActivityStage::Case(notice.change()));
        let mut changes: [Option<OwnedOrganizationCaseDelta>; 3] = std::array::from_fn(|_| None);
        let mut times = [protection_at, collection_at, protected_at].into_iter();
        let errors = [
            "organization_notice_window_pending",
            "organization_protection_window_pending",
            "organization_candidate_window_pending",
        ];
        for (index, (slot, remaining)) in changes.iter_mut().zip(errors).enumerate() {
            let now = times.next().unwrap();
            reject(
                &mut ctx,
                read.with_staged_activity(&stages),
                &events[index],
                now - 1,
                remaining,
            );
            let _ = slot.insert(
                ctx.prepare_organization_case(
                    read.with_staged_activity(&stages),
                    &events[index],
                    now,
                    LIMIT,
                )
                .unwrap()
                .unwrap(),
            );
            stages.push(OrganizationActivityStage::Case(
                slot.as_ref().unwrap().change(),
            ));
        }
        drop(stages);
        let mut actual = base.clone();
        let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
        install_case(&mut actual, open.transfer_into(&mut fee).unwrap());
        continuity_mut(&mut actual).assets.extend([
            ("outer-active".into(), trust_asset),
            ("outer-disposed".into(), disposed_asset),
        ]);
        install_case(&mut actual, notice.transfer_into(&mut fee).unwrap());
        for delta in changes.into_iter().flatten() {
            assert_eq!(delta.change().receipt.1.result_id, case_key);
            assert!(delta.change().activity.is_none());
            install_case(&mut actual, delta.transfer_into(&mut fee).unwrap());
        }
        assert_bytes(&actual, &expected);
    }
}

#[test]
fn ordered_settlement_cancels_aliased_notice_before_its_deadline() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    persisted_interval(
        &mut base,
        5,
        8,
        OrganizationAvailabilityEvidenceStatusV1::Certified,
    );
    let open = voluntary(VoluntaryKind::Dissolution, &base);
    approve(&mut base, &open);
    hot_install(&mut base, &open, 5);
    let embedded = request_key("owner", "voluntary");
    let row = continuity_mut(&mut base).cases.remove(&embedded).unwrap();
    let alias = "persisted-case-key";
    continuity_mut(&mut base).cases.insert(alias.into(), row);
    let recipients = BTreeSet::from(["owner".into(), "member".into()]);
    let row = &continuity(&base).cases[alias];
    let notice_event = notice(alias, row, recipients.clone());
    let mut unauthorized = notice_event.clone();
    let DomainEvent::WorldRuleCommitted { actor_id, .. } = &mut unauthorized else {
        unreachable!()
    };
    *actor_id = "external".into();
    let mut invalid = notice(alias, row, BTreeSet::new());
    let DomainEvent::WorldRuleCommitted { actor_id, .. } = &mut invalid else {
        unreachable!()
    };
    *actor_id = "external".into();
    let registration = continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap();
    registration.activity_evidence_complete_through_world_tick = 7;
    registration.activity_close_cursor_world_tick = 7;
    registration.activity_evidence_paused_reason = None;
    let resume = OrganizationActivityReceiptV1 {
        source_ref: "qualifying-resume".into(),
        world_tick: 8,
        kind: OrganizationActivityKindV1::AuthorizedBusinessDecision,
    };
    let event = advance(alias, 2);
    let mut expected = base.clone();
    hot_install(&mut expected, &notice_event, 6);
    continuity_mut(&mut expected)
        .activity_receipts
        .entry("org".into())
        .or_default()
        .insert("authoritative-receipt-key".into(), resume.clone());
    assert!(matches!(PreparedWorldRule::prepare(&expected, &event, 8),
        Err(WorldError::ResourceBalanceInvalid { reason })
            if reason == "organization_notice_window_pending"));
    let close_event = close(&expected, 8, 10);
    hot_install(&mut expected, &close_event, 8);
    hot_install(&mut expected, &event, 8);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    reject(
        &mut ctx,
        read,
        &invalid,
        6,
        "organization_notice_content_incomplete_or_untrusted",
    );
    reject(
        &mut ctx,
        read,
        &unauthorized,
        6,
        "organization_notice_authority_required",
    );
    let paid_notice = ctx
        .prepare_organization_case(read, &notice_event, 6, LIMIT)
        .unwrap()
        .unwrap();
    let settled = [
        OrganizationActivityStage::Case(paid_notice.change()),
        OrganizationActivityStage::Settlement {
            organization_id: "org",
            paused_reason: None,
            receipt: Some(("authoritative-receipt-key", &resume)),
        },
    ];
    let read = read.with_staged_activity(&settled);
    reject(
        &mut ctx,
        read,
        &advance(alias, 1),
        8,
        "organization_continuity_case_stale_or_terminal",
    );
    reject(
        &mut ctx,
        read,
        &event,
        8,
        "organization_notice_window_pending",
    );
    let covered = ctx
        .prepare_organization_activity_close(read, &close_event, 8, LIMIT)
        .unwrap()
        .unwrap();
    let covered_stages = [
        settled[0],
        settled[1],
        OrganizationActivityStage::Close(covered.change()),
    ];
    let cancellation = ctx
        .prepare_organization_case(read.with_staged_activity(&covered_stages), &event, 8, LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(cancellation.change().receipt.1.result_id, alias);
    let after = [
        covered_stages[0],
        covered_stages[1],
        covered_stages[2],
        OrganizationActivityStage::Case(cancellation.change()),
    ];
    reject(
        &mut ctx,
        read.with_staged_activity(&after),
        &advance(alias, 3),
        8,
        "organization_continuity_case_stale_or_terminal",
    );
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install_case(&mut base, paid_notice.transfer_into(&mut fee).unwrap());
    continuity_mut(&mut base)
        .activity_receipts
        .entry("org".into())
        .or_default()
        .insert("authoritative-receipt-key".into(), resume);
    install_close(&mut base, covered.transfer_into(&mut fee).unwrap());
    install_case(&mut base, cancellation.transfer_into(&mut fee).unwrap());
    let case = &continuity(&base).cases[alias];
    assert_eq!(case.case_id, embedded);
    assert_eq!(case.revision, 3);
    assert_eq!(case.phase, OrganizationContinuityPhaseV1::Cancelled);
    assert_eq!(
        case.stage_receipts,
        [
            case.case_id.clone(),
            request_key("owner", "notice"),
            "qualifying-resume".into(),
            request_key("owner", "advance-2"),
        ]
    );
    assert_bytes(&base, &expected);

    let mut bad_notice = notice(alias, &continuity(&base).cases[alias], BTreeSet::new());
    let DomainEvent::WorldRuleCommitted { request_id, .. } = &mut bad_notice else {
        unreachable!()
    };
    *request_id = "notice-terminal".into();
    continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap()
        .manifest_root = "drift".into();
    for event in [&advance(alias, 3), &bad_notice] {
        let reason = "organization_continuity_case_stale_or_terminal";
        reject(
            &mut ctx,
            OrganizationAvailabilityRead::from_world(&base),
            event,
            8,
            reason,
        );
        assert!(matches!(PreparedWorldRule::prepare(&base, event, 8),
            Err(WorldError::ResourceBalanceInvalid { reason: observed }) if observed == reason));
    }
}

#[test]
fn funded_case_checks_ownership_refunds_and_replay_priority() {
    let mut base = setup();
    let event = voluntary(VoluntaryKind::Reorganization, &base);
    approve(&mut base, &event);
    persisted_interval(
        &mut base,
        5,
        10,
        OrganizationAvailabilityEvidenceStatusV1::Certified,
    );
    let original = serde_cbor::to_vec(&base).unwrap();
    let mut exact = LIMIT;
    for mode in 0..4 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut visits = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || {
            visits += 1;
            mode == 3 && visits >= 18
        })
        .unwrap();
        let cap = if mode == 2 { exact - 1 } else { exact };
        let result = ctx.prepare_organization_case(
            OrganizationAvailabilityRead::from_world(&base),
            &event,
            5,
            cap,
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

    hot_install(&mut base, &event, 5);
    continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap()
        .manifest_root = "drift".into();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    assert!(
        ctx.prepare_organization_case(read, &event, 99, 0)
            .unwrap()
            .is_none()
    );
    let mut conflict = event.clone();
    let DomainEvent::WorldRuleCommitted {
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command: Command::OpenVoluntaryCase { kind, .. },
            },
        ..
    } = &mut conflict
    else {
        unreachable!()
    };
    *kind = VoluntaryKind::Dissolution;
    reject(&mut ctx, read, &conflict, 99, "request_content_conflict");
    let another = registration::tests::event(
        1,
        "new-voluntary",
        Command::OpenVoluntaryCase {
            organization_id: "org".into(),
            expected_charter_hash: registered(&base).charter_hash.clone(),
            governance_proposal_key: "new-approval".into(),
            kind: VoluntaryKind::Dissolution,
        },
    );
    reject(&mut ctx, read, &another, 6, "organization_manifest_drift");
}

#[test]
fn loaded_orphan_notice_rejects_content_then_missing_registration_without_changes() {
    let mut base = setup();
    let open = voluntary(VoluntaryKind::Dissolution, &base);
    approve(&mut base, &open);
    hot_install(&mut base, &open, 5);
    continuity_mut(&mut base)
        .registrations
        .remove("org")
        .unwrap();
    let key = request_key("owner", "voluntary");
    let mut snapshot =
        crate::codec::snapshot_from_json(include_bytes!("../../../fixtures/snapshot.json"))
            .unwrap();
    snapshot.state = base;

    let original_json = crate::codec::snapshot_json(&snapshot).unwrap();
    let original_cbor = crate::codec::snapshot_cbor(&snapshot).unwrap();
    for loaded in [
        crate::codec::snapshot_from_json(&original_json).unwrap(),
        crate::codec::snapshot_from_cbor(&original_cbor).unwrap(),
    ] {
        let row = &continuity(&loaded.state).cases[&key];
        let wrong = notice(&key, row, BTreeSet::new());
        let valid = notice(&key, row, BTreeSet::from(["owner".into(), "member".into()]));
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
        let read = OrganizationAvailabilityRead::from_world(&loaded.state);
        for (event, reason) in [
            (
                &wrong,
                "organization_notice_content_incomplete_or_untrusted",
            ),
            (&valid, "organization_registration_missing"),
        ] {
            reject(&mut ctx, read, event, 6, reason);
            assert!(
                matches!(PreparedWorldRule::prepare(&loaded.state, event, 6),
                Err(WorldError::ResourceBalanceInvalid { reason: observed }) if observed == reason)
            );
        }
        drop(ctx);
        assert_eq!(pool.used(), 0);
        assert_eq!(crate::codec::snapshot_json(&loaded).unwrap(), original_json);
        assert_eq!(crate::codec::snapshot_cbor(&loaded).unwrap(), original_cbor);
    }
}
