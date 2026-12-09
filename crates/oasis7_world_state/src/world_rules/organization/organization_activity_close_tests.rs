use super::*;
use crate::world::economic_contract_publication::PreparedEconomicContractEvent;
use crate::world_rules::{WorldRuleReceiptV1, request_key};
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{
    approve, enable, event, fixture, hot_install, install, io, register, work,
};

const LIMIT: usize = 1 << 24;

pub(in super::super) fn setup() -> WorldState {
    let mut base = fixture();
    let enable = enable(&base);
    approve(&mut base, &enable);
    hot_install(&mut base, &enable, 4);
    base
}

pub(in super::super) fn registered(base: &WorldState) -> &OrganizationRegistrationV1 {
    &continuity(base).registrations["org"]
}

pub(in super::super) fn continuity(base: &WorldState) -> &OrganizationContinuityStateV1 {
    &base.world_rules.as_ref().unwrap().organization_continuity
}

pub(in super::super) fn continuity_mut(
    base: &mut WorldState,
) -> &mut OrganizationContinuityStateV1 {
    &mut base.world_rules.as_mut().unwrap().organization_continuity
}

pub(in super::super) fn start_source(base: &mut WorldState, id: &str, now: u64) {
    let source = register(base, id);
    approve(base, &source);
    hot_install(base, &source, now);
}

pub(in super::super) fn close(base: &WorldState, now: u64, evidence: u64) -> DomainEvent {
    let row = registered(base);
    let catalogue = activity_catalog_root(row).unwrap();
    let fingerprint = crate::util::hash_json(&("journal-fixture", evidence)).unwrap();
    let hash = activity_close_commitment(
        row,
        now,
        row.activity_close_hash.as_deref(),
        &catalogue,
        evidence,
        &fingerprint,
    )
    .unwrap();
    event(
        0,
        &format!("close-{now}"),
        Command::CloseActivityTick {
            organization_id: "org".into(),
            through_world_tick: now,
            previous_close_hash: row.activity_close_hash.clone(),
            source_catalog_root: catalogue,
            through_event_id: evidence,
            through_event_hash: fingerprint,
            close_hash: hash,
        },
    )
}

fn close_command(event: &DomainEvent) -> &Command {
    let DomainEvent::WorldRuleCommitted {
        command: WorldRuleCommandV1::OrganizationContinuity { command },
        ..
    } = event
    else {
        unreachable!()
    };
    command
}

fn close_command_mut(event: &mut DomainEvent) -> &mut Command {
    let DomainEvent::WorldRuleCommitted {
        command: WorldRuleCommandV1::OrganizationContinuity { command },
        ..
    } = event
    else {
        unreachable!()
    };
    command
}

pub(in super::super) fn install_close(
    world: &mut WorldState,
    delta: OrganizationActivityCloseDelta,
) {
    delta.install(continuity_mut(world));
}

pub(in super::super) fn assert_bytes(actual: &WorldState, expected: &WorldState) {
    assert_eq!(
        serde_json::to_vec(actual).unwrap(),
        serde_json::to_vec(expected).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(actual).unwrap(),
        serde_cbor::to_vec(expected).unwrap()
    );
}

#[test]
fn staged_contract_settlement_and_source_close_keep_catalogue_outer_keys() {
    let mut base = setup();
    start_source(&mut base, "contract-b", 5);
    let row = continuity_mut(&mut base)
        .registrations
        .get_mut("org")
        .unwrap();
    let aliased = row.activity_sources.remove("contract-b").unwrap();
    row.activity_sources
        .insert("00-former-outer-id".into(), aliased);
    let pending_a = register(&base, "contract-a");
    approve(&mut base, &pending_a);
    // The candidate borrows real Hot settlement output before its installation.
    base.agents
        .get_mut("owner")
        .unwrap()
        .state
        .resources
        .set(
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            100,
        )
        .unwrap();
    let mut expected = base.clone();
    hot_install(&mut expected, &pending_a, 5);
    let settlement = DomainEvent::EconomicContractSettled {
        operator_agent_id: "owner".into(),
        contract_id: "contract-a".into(),
        world_binding: Some("world".into()),
        success: true,
        transfer_amount: 10,
        tax_amount: 0,
        notes: "accepted settlement".into(),
        creator_reputation_delta: 0,
        counterparty_reputation_delta: 0,
    };
    let prepared = PreparedEconomicContractEvent::prepare(&expected, &settlement, 5).unwrap();
    prepared.install_infallible(&mut expected);
    let hot_receipt =
        continuity(&expected).activity_receipts["org"]["economic-contract-settlement:contract-a"]
            .clone();
    let hot_contract = expected.economic_contracts["contract-a"].clone();
    let event = close(&expected, 5, 1);
    let before_receipts = expected.world_rules.as_ref().unwrap().requests.len();
    let before_activity = expected.agents["owner"].last_active;
    hot_install(&mut expected, &event, 5);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let source = ctx
        .prepare_organization_registration(read, &pending_a, 5, LIMIT)
        .unwrap()
        .unwrap();
    let stages = [
        OrganizationActivityStage::Registration(source.change()),
        OrganizationActivityStage::EconomicContract {
            key: "contract-a",
            row: &hot_contract,
        },
        OrganizationActivityStage::Settlement {
            organization_id: "org",
            paused_reason: None,
            receipt: Some(("economic-contract-settlement:contract-a", &hot_receipt)),
        },
    ];
    let delta = ctx
        .prepare_organization_activity_close(read.with_staged_activity(&stages), &event, 5, LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(delta.change().watermark.complete_through, Some(5));
    assert_eq!(delta.change().watermark.paused_reason, None);
    assert!(delta.change().cancellations.is_empty());

    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut candidate = base.clone();
    install(&mut candidate, source.transfer_into(&mut fee).unwrap());
    PreparedEconomicContractEvent::prepare(&candidate, &settlement, 5)
        .unwrap()
        .install_infallible(&mut candidate);
    install_close(&mut candidate, delta.transfer_into(&mut fee).unwrap());
    assert_bytes(&candidate, &expected);
    assert_eq!(
        candidate.world_rules.as_ref().unwrap().requests.len(),
        before_receipts
    );
    assert_eq!(candidate.agents["owner"].last_active, before_activity);
    assert_eq!(
        registered(&candidate).activity_sources["00-former-outer-id"].contract_id,
        "contract-b"
    );
    assert!(!continuity(&base).activity_receipts.contains_key("org"));
}

#[test]
fn activity_stages_preserve_close_then_registration_pause_order() {
    let mut base = setup();
    let first = register(&base, "contract-a");
    let second = register(&base, "contract-b");
    approve(&mut base, &first);
    approve(&mut base, &second);

    let mut expected = base.clone();
    hot_install(&mut expected, &first, 5);
    let initial_close = close(&expected, 5, 1);
    hot_install(&mut expected, &initial_close, 5);
    hot_install(&mut expected, &second, 5);
    assert_eq!(
        registered(&expected)
            .activity_evidence_paused_reason
            .as_deref(),
        Some("activity_close_pending")
    );
    let later_close = close(&expected, 6, 2);
    hot_install(&mut expected, &later_close, 6);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let first = ctx
        .prepare_organization_registration(read, &first, 5, LIMIT)
        .unwrap()
        .unwrap();
    let prefix = [first.change()];
    let initial_close = ctx
        .prepare_organization_activity_close(
            read.with_staged_registrations(&prefix),
            &initial_close,
            5,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let earlier = [OrganizationActivityStage::Close(initial_close.change())];
    let second = ctx
        .prepare_organization_registration(
            read.with_staged_registrations(&prefix)
                .with_staged_activity(&earlier),
            &second,
            5,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    assert!(
        matches!(&second.change().change, OrganizationRegistrationChange::RegisterActivityContract {
        start_observation: None, pause, .. } if pause.as_deref() == Some("activity_close_pending"))
    );
    let earlier = [
        OrganizationActivityStage::Close(initial_close.change()),
        OrganizationActivityStage::Registration(second.change()),
    ];
    let later = ctx
        .prepare_organization_activity_close(
            read.with_staged_registrations(&prefix)
                .with_staged_activity(&earlier),
            &later_close,
            6,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let mut candidate = base.clone();
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install(&mut candidate, first.transfer_into(&mut fee).unwrap());
    install_close(
        &mut candidate,
        initial_close.transfer_into(&mut fee).unwrap(),
    );
    install(&mut candidate, second.transfer_into(&mut fee).unwrap());
    install_close(&mut candidate, later.transfer_into(&mut fee).unwrap());
    assert_bytes(&candidate, &expected);
}

#[test]
fn gap_cancels_only_open_dormancy_under_outer_case_keys_and_restarts() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let gap = close(&base, 8, 10);
    let Command::CloseActivityTick { close_hash, .. } = close_command(&gap) else {
        unreachable!()
    };
    let receipt = format!("activity-evidence-gap:{close_hash}");
    let row = registered(&base);
    let dormant = new_case(
        "embedded-id",
        "org",
        row,
        OrganizationCaseOriginV1::Dormancy,
        None,
        5,
        0,
    )
    .unwrap();
    let mut duplicate = dormant.clone();
    duplicate.stage_receipts.push(receipt.clone());
    duplicate.revision = u64::MAX;
    let mut terminal = dormant.clone();
    terminal.phase = OrganizationContinuityPhaseV1::Resolved;
    let mut voluntary = dormant.clone();
    voluntary.origin = OrganizationCaseOriginV1::VoluntaryDissolution;
    continuity_mut(&mut base).cases.extend([
        ("a-outer".into(), duplicate),
        ("b-outer".into(), dormant),
        ("terminal".into(), terminal),
        ("voluntary".into(), voluntary),
    ]);

    let mut expected = base.clone();
    hot_install(&mut expected, &gap, 8);
    assert_eq!(
        registered(&expected).activity_evidence_complete_through_world_tick,
        4
    );
    let second_gap = close(&expected, 10, 12);
    let restart = close(&expected, 9, 11);
    hot_install(&mut expected, &restart, 9);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let gap = ctx
        .prepare_organization_activity_close(read, &gap, 8, LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(gap.change().cancellations.len(), 2);
    let (first, second) = (
        &gap.change().cancellations[0],
        &gap.change().cancellations[1],
    );
    assert_eq!(
        (
            &first.case_key[..],
            first.revision,
            first.append_receipt.as_deref()
        ),
        ("a-outer", u64::MAX, None)
    );
    assert_eq!(
        (&second.case_key[..], second.append_receipt.as_deref()),
        ("b-outer", Some(receipt.as_str()))
    );
    let earlier = [OrganizationActivityStage::Close(gap.change())];
    let second_gap = ctx
        .prepare_organization_activity_close(
            read.with_staged_activity(&earlier),
            &second_gap,
            10,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    assert!(second_gap.change().cancellations.is_empty());
    let restart = ctx
        .prepare_organization_activity_close(
            read.with_staged_activity(&earlier),
            &restart,
            9,
            LIMIT,
        )
        .unwrap()
        .unwrap();
    assert_eq!(restart.change().watermark.observation_started, Some(9));
    assert_eq!(restart.change().watermark.complete_through, Some(9));
    let mut actual = base.clone();
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install_close(&mut actual, gap.transfer_into(&mut fee).unwrap());
    install_close(&mut actual, restart.transfer_into(&mut fee).unwrap());
    assert_bytes(&actual, &expected);
}

#[test]
fn receipt_kind_and_outer_receipt_key_are_checked_for_settled_contracts() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let event = close(&base, 5, 1);
    let mut contract = base.economic_contracts["contract-a"].clone();
    contract.status = crate::EconomicContractStatus::Settled;
    contract.settled_at = Some(5);
    contract.settlement_success = Some(true);
    contract.transfer_amount = contract.settlement_amount;
    let wrong = OrganizationActivityReceiptV1 {
        source_ref: "economic-contract-settlement:contract-a".into(),
        world_tick: 5,
        kind: OrganizationActivityKindV1::ExternalServiceSettlement,
    };
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    for (key, kind) in [
        (
            "economic-contract-settlement:contract-a",
            OrganizationActivityKindV1::ExternalServiceSettlement,
        ),
        (
            "different-key",
            OrganizationActivityKindV1::ExternalAtomicExchangeSettlement,
        ),
    ] {
        let receipt = OrganizationActivityReceiptV1 {
            kind,
            ..wrong.clone()
        };
        let rows = [
            OrganizationActivityStage::EconomicContract {
                key: "contract-a",
                row: &contract,
            },
            OrganizationActivityStage::Settlement {
                organization_id: "org",
                paused_reason: None,
                receipt: Some((key, &receipt)),
            },
        ];
        let result = ctx
            .prepare_organization_activity_close(read.with_staged_activity(&rows), &event, 5, LIMIT)
            .unwrap()
            .unwrap();
        assert_eq!(
            result.change().watermark.paused_reason.as_deref(),
            Some("activity_source_integrity_failed")
        );
    }
}

#[test]
fn direct_hot_close_reads_the_supplied_continuity_without_embedded_rules() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let event = close(&base, 5, 1);
    let Command::CloseActivityTick {
        previous_close_hash,
        source_catalog_root,
        through_event_id,
        through_event_hash,
        close_hash,
        ..
    } = close_command(&event)
    else {
        unreachable!()
    };
    let mut expected = base.clone();
    hot_install(&mut expected, &event, 5);
    let mut detached = base.world_rules.take().unwrap().organization_continuity;
    assert_eq!(
        detached
            .close_activity_tick(
                &base,
                "org",
                5,
                previous_close_hash.as_deref(),
                source_catalog_root,
                *through_event_id,
                through_event_hash,
                close_hash
            )
            .unwrap(),
        *close_hash
    );
    assert_eq!(detached, *continuity(&expected));
}

fn assert_rejection(
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    base: &WorldState,
    event: &DomainEvent,
    now: u64,
    expected: &str,
) {
    let paid = ctx
        .prepare_organization_activity_close(
            OrganizationAvailabilityRead::from_world(base),
            event,
            now,
            LIMIT,
        )
        .unwrap_err();
    assert!(matches!(paid,
        OrganizationAvailabilityError::Rejected(failure)
            if matches!(&*failure, WorldError::ResourceBalanceInvalid { reason } if reason == expected)
    ));
    assert!(!ctx.is_poisoned());
    assert!(
        matches!(PreparedWorldRule::prepare(base, event, now).unwrap_err(),
            WorldError::ResourceBalanceInvalid { reason } if reason == expected
        )
    );
}

#[test]
fn binding_and_commitment_rejections_precede_stale_close_and_event_cursors() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let first = close(&base, 5, 10);
    hot_install(&mut base, &first, 5);

    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let stale = close(&base, 5, 11);
    assert_rejection(
        &mut ctx,
        &base,
        &stale,
        5,
        "organization_activity_close_tick_stale",
    );
    assert_rejection(
        &mut ctx,
        &base,
        &stale,
        6,
        "organization_activity_close_not_current_tick",
    );
    let mut bad_hash = stale.clone();
    let Command::CloseActivityTick { close_hash, .. } = close_command_mut(&mut bad_hash) else {
        unreachable!()
    };
    *close_hash = "wrong-hash".into();
    assert_rejection(
        &mut ctx,
        &base,
        &bad_hash,
        5,
        "organization_activity_close_hash_mismatch",
    );
    let Command::CloseActivityTick {
        previous_close_hash,
        ..
    } = close_command_mut(&mut bad_hash)
    else {
        unreachable!()
    };
    *previous_close_hash = None;
    assert_rejection(
        &mut ctx,
        &base,
        &bad_hash,
        5,
        "organization_activity_close_binding_invalid",
    );
    assert_rejection(
        &mut ctx,
        &base,
        &close(&base, 6, 10),
        6,
        "organization_activity_event_cursor_stale",
    );

    let mut user = stale;
    let DomainEvent::WorldRuleCommitted { action_id, .. } = &mut user else {
        unreachable!()
    };
    *action_id = 1;
    assert_rejection(
        &mut ctx,
        &base,
        &user,
        6,
        "runtime_observation_is_system_only",
    );

    let stored = close(&base, 6, 11);
    let DomainEvent::WorldRuleCommitted {
        command,
        request_id,
        ..
    } = &stored
    else {
        unreachable!()
    };
    base.world_rules.as_mut().unwrap().requests.insert(
        request_key("owner", request_id),
        WorldRuleReceiptV1 {
            request_id: request_id.clone(),
            actor_id: "owner".into(),
            command: command.clone(),
            committed_at: 5,
            result_id: "legacy-receipt".into(),
        },
    );
    assert!(
        ctx.prepare_organization_activity_close(
            OrganizationAvailabilityRead::from_world(&base),
            &stored,
            99,
            0,
        )
        .unwrap()
        .is_none()
    );
    let mut changed = stored;
    let Command::CloseActivityTick { close_hash, .. } = close_command_mut(&mut changed) else {
        unreachable!()
    };
    *close_hash = "mismatch".into();
    assert_rejection(&mut ctx, &base, &changed, 99, "request_content_conflict");
}

#[test]
fn exact_short_cancel_and_foreign_pool_preserve_the_source() {
    let mut base = setup();
    start_source(&mut base, "contract-a", 5);
    let case = new_case(
        "dormant",
        "org",
        registered(&base),
        OrganizationCaseOriginV1::Dormancy,
        None,
        5,
        0,
    )
    .unwrap();
    continuity_mut(&mut base).cases.insert("outer".into(), case);
    let event = close(&base, 8, 10);
    let read = OrganizationAvailabilityRead::from_world(&base);
    let original = serde_cbor::to_vec(&base).unwrap();
    let mut exact = LIMIT;
    for mode in 0..4 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut visits = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || {
            visits += 1;
            mode == 3 && visits >= 26
        })
        .unwrap();
        let maximum = if mode == 2 { exact - 1 } else { exact };
        let result = ctx.prepare_organization_activity_close(read, &event, 8, maximum);
        if mode < 2 {
            let delta = result.unwrap().unwrap();
            if mode == 0 {
                exact = delta.reserved_owned_bytes();
            }
            assert_eq!(delta.reserved_owned_bytes(), exact);
            assert_eq!(delta.change().cancellations.len(), 1);
            let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
            let mut fee = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
            assert!(delta.transfer_into(&mut fee).is_err());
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
