use super::*;
use crate::DomainEvent;
use crate::world::economic_contract_publication::PreparedEconomicContractEvent;
use activity_close::tests::{
    assert_bytes, close, continuity, continuity_mut, registered, setup, start_source,
};
use oasis7_proto::memory_budget::MemoryBudget;
use registration::tests::{approve, hot_install, install, io, register, work};
use std::cell::Cell;

const LIMIT: usize = 1 << 24;
const RECEIPT: &str = "economic-contract-settlement:contract-a";

fn settle(state: &WorldState, world_binding: &str) -> WorldState {
    let settlement = DomainEvent::EconomicContractSettled {
        operator_agent_id: "owner".into(),
        contract_id: "contract-a".into(),
        world_binding: Some(world_binding.into()),
        success: true,
        transfer_amount: 10,
        tax_amount: 0,
        notes: "accepted settlement".into(),
        creator_reputation_delta: 0,
        counterparty_reputation_delta: 0,
    };
    let mut expected = state.clone();
    PreparedEconomicContractEvent::prepare(state, &settlement, 5)
        .unwrap()
        .install_infallible(&mut expected);
    expected
}

fn fund(state: &mut WorldState) {
    state
        .agents
        .get_mut("owner")
        .unwrap()
        .state
        .resources
        .set(
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            100,
        )
        .unwrap();
}

fn stage_observation(
    base: &WorldState,
    contract: &EconomicContractState,
    binding: Option<&str>,
    maximum: usize,
    pool: &MemoryBudget,
    cancel: impl FnMut() -> bool,
) -> Result<Option<OwnedOrganizationAtomicSettlementDelta>, ControlPageError> {
    let mut quota = io();
    ControlPageContext::new(pool, &mut quota, work(), 1 << 20, cancel)?
        .prepare_atomic_settlement_observation(
            OrganizationAvailabilityRead::from_world(base),
            contract,
            5,
            binding,
            maximum,
        )
}

#[test]
fn paid_observation_uses_actual_staged_registration_and_terminal_settlement_for_close() {
    let mut base = setup();
    fund(&mut base);
    let source_event = register(&base, "contract-a");
    approve(&mut base, &source_event);
    let mut registered_base = base.clone();
    hot_install(&mut registered_base, &source_event, 5);
    let expected = settle(&registered_base, "world");
    let contract = &expected.economic_contracts["contract-a"];
    let event = close(&expected, 5, 1);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let read = OrganizationAvailabilityRead::from_world(&base);
    let funded_source = ctx
        .prepare_organization_registration(read, &source_event, 5, LIMIT)
        .unwrap()
        .unwrap();
    let prior = [OrganizationActivityStage::Registration(
        funded_source.change(),
    )];
    let observed = ctx
        .prepare_atomic_settlement_observation(
            read.with_staged_activity(&prior),
            contract,
            5,
            Some("world"),
            LIMIT,
        )
        .unwrap()
        .unwrap();
    let stage = observed.change().stages().next().unwrap();
    assert!(matches!(
        stage,
        OrganizationActivityStage::Settlement {
            organization_id: "org",
            receipt: Some((RECEIPT, row)),
            paused_reason: None,
        } if row == &continuity(&expected).activity_receipts["org"][RECEIPT]
    ));
    let stages = [
        prior[0],
        OrganizationActivityStage::EconomicContract {
            key: "contract-a",
            row: contract,
        },
        stage,
    ];
    let closed = ctx
        .prepare_organization_activity_close(read.with_staged_activity(&stages), &event, 5, LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(closed.change().watermark.complete_through, Some(5));

    // A duplicate within the candidate reads the staged receipt, just as a
    // duplicate from retained history reads the authoritative stored key.
    assert!(
        ctx.prepare_atomic_settlement_observation(
            read.with_staged_activity(&stages),
            contract,
            5,
            Some("world"),
            LIMIT,
        )
        .unwrap()
        .is_none()
    );
    assert!(
        stage_observation(&expected, contract, Some("world"), LIMIT, &pool, || false)
            .unwrap()
            .is_none()
    );
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    install(&mut base, funded_source.transfer_into(&mut fee).unwrap());
    observed
        .transfer_into(&mut fee)
        .unwrap()
        .install(continuity_mut(&mut base));
    assert_eq!(continuity(&base), continuity(&expected));
}

#[test]
fn late_capacity_and_cancellation_discard_earlier_receipt_and_later_integrity_pause() {
    let mut base = setup();
    fund(&mut base);
    start_source(&mut base, "contract-a", 5);
    let mut later = registered(&base).clone();
    later.organization_id = "zz-missing-alliance".into();
    continuity_mut(&mut base)
        .registrations
        .insert(later.organization_id.clone(), later);
    let expected = settle(&base, "world");
    let contract = &expected.economic_contracts["contract-a"];
    assert_eq!(
        continuity(&expected).registrations["zz-missing-alliance"]
            .activity_evidence_paused_reason
            .as_deref(),
        Some(PAUSE)
    );
    let before = base.clone();
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let checks = Cell::new(0);
    let paid = stage_observation(&base, contract, Some("world"), LIMIT, &pool, || {
        checks.set(checks.get() + 1);
        false
    })
    .unwrap()
    .unwrap();
    let exact = paid.reserved_owned_bytes();
    assert!(matches!(
        paid.change().stages().collect::<Vec<_>>().as_slice(),
        [
            OrganizationActivityStage::Settlement {
                organization_id: "org",
                receipt: Some((RECEIPT, _)),
                paused_reason: None,
            },
            OrganizationActivityStage::Settlement {
                organization_id: "zz-missing-alliance",
                receipt: None,
                paused_reason: Some(PAUSE),
            },
        ]
    ));
    drop(paid);
    assert_eq!(pool.used(), 0);
    assert!(stage_observation(&base, contract, Some("world"), exact - 1, &pool, || false).is_err());
    assert_eq!(pool.used(), 0);
    let cancel_at = checks.get();
    checks.set(0);
    assert!(
        stage_observation(&base, contract, Some("world"), exact, &pool, || {
            checks.set(checks.get() + 1);
            checks.get() == cancel_at
        })
        .is_err()
    );
    assert_eq!(pool.used(), 0);
    assert_bytes(&base, &before);
    let paid = stage_observation(&base, contract, Some("world"), exact, &pool, || false)
        .unwrap()
        .unwrap();
    let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
    assert!(
        paid.transfer_into(&mut foreign.reserve(0, MemoryClass::Ordinary).unwrap())
            .is_err()
    );
    assert_eq!(pool.used(), 0);
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    stage_observation(&base, contract, Some("world"), exact, &pool, || false)
        .unwrap()
        .unwrap()
        .transfer_into(&mut fee)
        .unwrap()
        .install(continuity_mut(&mut base));
    assert_eq!(continuity(&base), continuity(&expected));
}

#[test]
fn observation_preserves_world_binding_term_and_live_controller_failures() {
    let mut base = setup();
    fund(&mut base);
    start_source(&mut base, "contract-a", 5);
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();

    let unrelated = settle(&base, "different-world");
    let contract = &unrelated.economic_contracts["contract-a"];
    assert_eq!(continuity(&unrelated), continuity(&base));
    assert!(
        stage_observation(
            &base,
            contract,
            Some("different-world"),
            LIMIT,
            &pool,
            || false
        )
        .unwrap()
        .is_none()
    );
    assert!(
        stage_observation(
            &base,
            &base.economic_contracts["contract-a"],
            Some("world"),
            LIMIT,
            &pool,
            || false,
        )
        .unwrap()
        .is_none()
    );

    for test in ["terms", "signed owner", "joined third party"] {
        let mut conflict = base.clone();
        match test {
            "terms" => conflict
                .economic_contracts
                .get_mut("contract-a")
                .unwrap()
                .description
                .push('!'),
            "signed owner" => {
                continuity_mut(&mut conflict)
                    .registrations
                    .get_mut("org")
                    .unwrap()
                    .activity_sources
                    .get_mut("contract-a")
                    .unwrap()
                    .counterparty_binding
                    .generation += 1;
            }
            _ => {
                let agent = conflict.economic_contracts["contract-a"]
                    .counterparty_agent_id
                    .clone();
                conflict
                    .alliances
                    .get_mut("org")
                    .unwrap()
                    .members
                    .push(agent);
            }
        }
        let expected = settle(&conflict, "world");
        let contract = &expected.economic_contracts["contract-a"];
        let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
        stage_observation(&conflict, contract, Some("world"), LIMIT, &pool, || false)
            .unwrap()
            .unwrap()
            .transfer_into(&mut fee)
            .unwrap()
            .install(continuity_mut(&mut conflict));
        assert_eq!(
            registered(&conflict)
                .activity_evidence_paused_reason
                .as_deref(),
            Some(PAUSE),
            "{test}"
        );
        assert_eq!(continuity(&conflict), continuity(&expected));
        assert!(!continuity(&conflict).activity_receipts.contains_key("org"));
    }
}

#[test]
fn legacy_outer_key_only_selects_the_embedded_registration_for_pause() {
    let mut base = setup();
    fund(&mut base);
    start_source(&mut base, "contract-a", 5);
    let legacy = registered(&base).clone();
    let legacy_pause = legacy.activity_evidence_paused_reason.clone();
    let rows = &mut continuity_mut(&mut base).registrations;
    rows.insert("00-legacy-index".into(), legacy);
    rows.get_mut("org").unwrap().activity_sources.clear();
    let expected = settle(&base, "world");
    let contract = &expected.economic_contracts["contract-a"];
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let paid = stage_observation(&base, contract, Some("world"), LIMIT, &pool, || false)
        .unwrap()
        .unwrap();
    assert!(matches!(
        paid.change().stages().collect::<Vec<_>>().as_slice(),
        [OrganizationActivityStage::Settlement {
            organization_id: "org",
            receipt: None,
            paused_reason: Some(PAUSE),
        }]
    ));
    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    paid.transfer_into(&mut fee)
        .unwrap()
        .install(continuity_mut(&mut base));
    assert_eq!(continuity(&base), continuity(&expected));
    assert_eq!(
        continuity(&base).registrations["00-legacy-index"].activity_evidence_paused_reason,
        legacy_pause,
    );
    assert!(continuity(&base).activity_receipts.is_empty());
}

#[test]
fn repeated_paid_integrity_pause_is_sparse_for_staged_and_retained_sources() {
    let mut base = setup();
    fund(&mut base);
    start_source(&mut base, "contract-a", 5);
    base.economic_contracts
        .get_mut("contract-a")
        .unwrap()
        .description
        .push('!');
    let expected = settle(&base, "world");
    let contract = &expected.economic_contracts["contract-a"];
    let pool = MemoryBudget::new(LIMIT, 0).unwrap();
    let paid = stage_observation(&base, contract, Some("world"), LIMIT, &pool, || false)
        .unwrap()
        .unwrap();
    assert!(matches!(
        paid.change().stages().next(),
        Some(OrganizationActivityStage::Settlement {
            paused_reason: Some(PAUSE),
            ..
        })
    ));

    let mut quota = io();
    let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), 1 << 20, || false).unwrap();
    let earlier = [paid.change().stages().next().unwrap()];
    assert!(
        ctx.prepare_atomic_settlement_observation(
            OrganizationAvailabilityRead::from_world(&base).with_staged_activity(&earlier),
            contract,
            5,
            Some("world"),
            0,
        )
        .unwrap()
        .is_none()
    );

    let mut fee = pool.reserve(0, MemoryClass::Ordinary).unwrap();
    paid.transfer_into(&mut fee)
        .unwrap()
        .install(continuity_mut(&mut base));
    assert!(
        stage_observation(&base, contract, Some("world"), 0, &pool, || false)
            .unwrap()
            .is_none()
    );
    assert_eq!(continuity(&base), continuity(&expected));

    let mut hot = continuity(&base).clone();
    assert!(
        hot.record_atomic_exchange_settlement(&base, contract, 5, Some("world"))
            .unwrap()
    );
    assert_eq!(&hot, continuity(&base));
}
