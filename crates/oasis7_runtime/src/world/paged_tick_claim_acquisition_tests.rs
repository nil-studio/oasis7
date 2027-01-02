use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::{
    AgentClaimState, DomainEvent, GovernanceExecutionPolicy, MainTokenSupplyState, RejectReason,
    WorldEventBody, agent_cell::AgentCell, agent_claim_quote, world::World,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::{
    MaterialLedgerId,
    agent_state::AgentState,
    gameplay_state::StarterOcClaimState,
    world_rules::{
        AgentIndustrialOrderV1, AgentIndustrialPhaseV1, AgentManufacturingQuoteV1,
        manufacturing_capacity_guard,
    },
};

const OWNER: &str = "owner";
const TARGET: &str = "target";
const MEMBER: &str = "member";
const MAX: usize = 1 << 20;

fn action(owner: &str, target: &str) -> Action {
    crate::new_claim_agent_action(owner, target)
}

pub(in super::super) fn fixture(liquid: u128, liveops: u128) -> World {
    let mut world = World::new();
    for agent in [OWNER, TARGET, MEMBER] {
        world.state.agents.insert(
            agent.into(),
            AgentCell::new(AgentState::new(agent, GeoPos::new(0, 0, 0)), 0),
        );
    }
    world
        .set_governance_execution_policy(GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..GovernanceExecutionPolicy::default()
        })
        .unwrap();
    world.state.main_token_supply = MainTokenSupplyState {
        total_supply: liquid + liveops,
        circulating_supply: liquid,
        ..Default::default()
    };
    world.state.main_token_balances.insert(
        OWNER.into(),
        MainTokenAccountBalance {
            account_id: OWNER.into(),
            liquid_balance: liquid,
            ..Default::default()
        },
    );
    world
        .state
        .main_token_treasury_balances
        .insert(LIVEOPS.into(), liveops);
    world
}

fn claim_row(target: &str, owner: &str) -> AgentClaimState {
    serde_json::from_value(serde_json::json!({"target_agent_id": target, "claim_owner_id": owner}))
        .unwrap()
}

fn order(target: &str, phase: AgentIndustrialPhaseV1) -> AgentIndustrialOrderV1 {
    AgentIndustrialOrderV1 {
        order_id: "embedded-order-id".into(),
        owner_id: OWNER.into(),
        factory_id: "factory".into(),
        target_agent_id: target.into(),
        policy_version: 1,
        inputs: BTreeMap::new(),
        confirmed_at: 0,
        ready_at: 4,
        delivered_at: (phase == AgentIndustrialPhaseV1::Delivered).then_some(0),
        phase,
        quote: AgentManufacturingQuoteV1 {
            policy_version: 1,
            world_binding: None,
            recipe_id: "recipe.assembler.agent_mk1".into(),
            owner_id: OWNER.into(),
            owner_player_id: "player".into(),
            owner_source_id: "root".into(),
            factory_id: "factory".into(),
            quoted_at: 0,
            expires_at: 4,
            quote_digest: "unchanged".into(),
            dependency_digest: "unchanged".into(),
            delivery_location_id: "site".into(),
            inputs: BTreeMap::new(),
            input_ledger: MaterialLedgerId::World,
            electricity: 48,
            claim_cost: agent_claim_quote(25, 1).unwrap(),
            upfront_liquid: 0,
            liquid_after_reservation: 0,
            electricity_after_reservation: 0,
            maintenance_per_tick: 0,
        },
        started_at: None,
        produced_at: None,
        blocked_at: None,
        completed_work_ticks: 0,
        last_progress_tick: None,
        terminal_reason: None,
        refund_pending: false,
        refunded_at: None,
    }
}

#[test]
fn paid_quote_is_the_actual_native_event_for_liquid_and_liveops_slot_one_funding() {
    const OC: u128 = 1_000_000_000;
    for (liquid, liveops) in [(1_000 * OC, 0), (0, 1_000 * OC)] {
        let mut world = fixture(liquid, liveops);
        for action in [
            action("missing-owner", "missing"),
            action(OWNER, "missing"),
            action(OWNER, TARGET),
        ] {
            world.submit_action(action);
        }
        let mut hot = world.clone();
        with_frame(
            world,
            || false,
            |frame, memory| {
                let now = frame.clock.time();
                hot.state.time = now;
                for index in 0..3 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let before = memory.used();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    let prepared = frame
                        .prepare_claim_acquisition(&front, AcquisitionStages::default(), MAX)
                        .unwrap()
                        .unwrap();
                    assert_eq!(expected, WorldEventBody::Domain(prepared.value().clone()));
                    match (index, prepared.value()) {
                        (
                            0,
                            DomainEvent::ActionRejected {
                                reason: RejectReason::AgentNotFound { agent_id },
                                ..
                            },
                        ) => assert_eq!(agent_id, "missing-owner"),
                        (
                            1,
                            DomainEvent::ActionRejected {
                                reason: RejectReason::AgentNotFound { agent_id },
                                ..
                            },
                        ) => assert_eq!(agent_id, "missing"),
                        (
                            2,
                            DomainEvent::AgentClaimed {
                                slot_index,
                                auto_issued_restricted_amount,
                                upfront_liquid_spent_amount,
                                auto_issued_restricted_source_treasury_bucket_id,
                                claimed_at_epoch,
                                ..
                            },
                        ) => {
                            assert_eq!(*slot_index, 1);
                            assert_eq!(*claimed_at_epoch, now);
                            assert_eq!(*auto_issued_restricted_amount > 0, liveops != 0);
                            assert_eq!(*upfront_liquid_spent_amount > 0, liquid != 0);
                            assert_eq!(
                                auto_issued_restricted_source_treasury_bucket_id.as_deref(),
                                (liveops != 0).then_some(LIVEOPS)
                            );
                        }
                        _ => panic!("unexpected quote outcome"),
                    }
                    drop(prepared);
                    assert_eq!(memory.used(), before);
                }
            },
        );
    }
}

#[test]
fn staged_raw_order_aliases_and_claim_rows_use_the_native_distinct_cap_and_root_reason() {
    let mut world = fixture(1_000_000_000_000, 0);
    world.state.reputation_scores.insert(OWNER.into(), 25);
    world
        .state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert(
            "legacy-order-key".into(),
            order("foreign", AgentIndustrialPhaseV1::Reserved),
        );
    world
        .state
        .agent_claims
        .insert("existing-outer".into(), claim_row(MEMBER, OWNER));
    world.submit_action(action(OWNER, TARGET));
    let root = StarterOcClaimState {
        agent_id: OWNER.into(),
        player_id: "player".into(),
        public_key: Some("1111111111111111111111111111111111111111111111111111111111111111".into()),
        amount: 1,
        claimed_at: 0,
        source_treasury_bucket_id: None,
    };
    let invalid_root = StarterOcClaimState {
        public_key: None,
        ..root.clone()
    };
    let delivered = order(TARGET, AgentIndustrialPhaseV1::Delivered);
    let same_target = order(MEMBER, AgentIndustrialPhaseV1::Reserved);
    let new_target = order("new-target", AgentIndustrialPhaseV1::Reserved);
    let member = claim_row(MEMBER, OWNER);
    let mut hot = world.clone();
    hot.state
        .world_rules
        .as_mut()
        .unwrap()
        .agent_orders
        .extend([
            ("legacy-order-key".into(), delivered.clone()),
            ("alias-duplicate".into(), same_target.clone()),
            ("new-order".into(), new_target.clone()),
        ]);
    hot.state
        .agent_claims
        .insert("staged-claim".into(), member.clone());
    hot.state
        .starter_oc_claims
        .insert(OWNER.into(), root.clone());
    with_frame(
        world,
        || false,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let orders = [
                ("legacy-order-key", Some(&same_target)),
                ("legacy-order-key", Some(&delivered)),
                ("alias-duplicate", Some(&same_target)),
                ("new-order", Some(&new_target)),
            ];
            let claims = [("staged-claim", Some(&member))];
            let starters = [(OWNER, Some(&root))];
            let view = ClaimAcquisitionStages {
                orders: &orders,
                starter_claims: &starters,
                claims: &claims,
            };
            frame
                .contribute(|ctx| {
                    let memory = ctx.memory_budget().clone();
                    let mut charge = |visits, bytes| ctx.charge_work(visits, bytes);
                    let mut meter = ClaimAcquisitionMeter::new(&mut charge, Some(&memory));
                    let read =
                        ClaimAcquisitionRead::new(frame.agents.projection_base().state(), view);
                    assert!(!read.manufactured("foreign", &mut meter)?);
                    let shape = read.bound_occupancy(OWNER, TARGET, &mut meter)?.unwrap();
                    assert_eq!(
                        (
                            shape.quote_count,
                            shape.capacity_count,
                            shape.creates_identity
                        ),
                        (3, 4, true)
                    );
                    assert_paged_tick_claim_acquisition_err(
                        &manufacturing_capacity_guard(&hot.state, OWNER, Some(TARGET), false),
                        "manufacturing_capacity_guard(&hot.state, OWNER, Some(TARGET), false)",
                    );
                    Ok(())
                })
                .unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let paid = frame
                .prepare_claim_acquisition(
                    &front,
                    AcquisitionStages {
                        claims: view,
                        ..Default::default()
                    },
                    MAX,
                )
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(paid.value().clone()));
            hot.state
                .starter_oc_claims
                .insert(OWNER.into(), invalid_root.clone());
            let starters = [(OWNER, Some(&invalid_root))];
            let paid = frame
                .prepare_claim_acquisition(
                    &front,
                    AcquisitionStages {
                        claims: ClaimAcquisitionStages {
                            starter_claims: &starters,
                            ..view
                        },
                        ..Default::default()
                    },
                    MAX,
                )
                .unwrap()
                .unwrap();
            assert_eq!(
                hot.action_to_event(&front.original).unwrap(),
                WorldEventBody::Domain(paid.value().clone())
            );
            assert!(
                matches!(paid.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes[0].contains("primary_owner_source_unavailable"))
            );
        },
    );
}

#[test]
fn quote_uses_latest_account_and_inert_rejection_when_the_real_budget_is_short() {
    let mut world = fixture(0, 1_000_000_000_000);
    world.submit_action(action(OWNER, TARGET));
    let active = RestrictedStarterClaimGrantState::default();
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let grants = [(OWNER, Some(&active))];
            let funded = MainTokenAccountBalance {
                account_id: OWNER.into(),
                liquid_balance: 1_000_000_000_000,
                ..Default::default()
            };
            let accounts = [(OWNER, Some(&funded))];
            let denied = frame
                .prepare_claim_acquisition(
                    &front,
                    AcquisitionStages {
                        grants: &grants,
                        ..Default::default()
                    },
                    MAX,
                )
                .unwrap()
                .unwrap();
            assert!(
                matches!(denied.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes[0].contains("eligible claim balance insufficient"))
            );
            let event = frame
                .prepare_claim_acquisition(
                    &front,
                    AcquisitionStages {
                        grants: &grants,
                        accounts: &accounts,
                        ..Default::default()
                    },
                    MAX,
                )
                .unwrap()
                .unwrap();
            assert!(
                matches!(event.value(), DomainEvent::AgentClaimed { upfront_liquid_spent_amount, auto_issued_restricted_amount: 0, .. } if *upfront_liquid_spent_amount > 0)
            );
            drop((denied, event));
            let before = memory.used();
            let blocker = memory
                .reserve(POOL_SIZE - before - 1023, MemoryClass::Ordinary)
                .unwrap();
            assert_paged_tick_claim_acquisition_err(
                &frame.prepare_claim_acquisition(&front, AcquisitionStages::default(), MAX),
                "frame .prepare_claim_acquisition(&front, AcquisitionStages::default()...",
            );
            drop(blocker);
            assert_eq!(memory.used(), before);
        },
    );
}

#[test]
fn starter_then_industrial_acquisition_and_release_share_latest_root_money_and_claim_rows() {
    use crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM;
    const OWNER_PK: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const OWNER_ACCT: &str =
        "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";
    const MEMBER_ACCT: &str =
        "oc:pk:2222222222222222222222222222222222222222222222222222222222222222";
    let (starter_amount, topup) = (100_000_000, 488_000_000_000 - 100_000_000);
    let mut world = fixture(0, 0);
    let m_bal = MainTokenAccountBalance {
        account_id: MEMBER_ACCT.into(),
        liquid_balance: topup,
        ..Default::default()
    };
    world
        .state
        .main_token_balances
        .insert(MEMBER_ACCT.into(), m_bal);
    world.state.main_token_supply.circulating_supply = topup;
    world.state.main_token_supply.total_supply = topup + starter_amount * 2;
    world.state.main_token_supply.total_issued = world.state.main_token_supply.total_supply;
    world
        .state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), starter_amount * 2);
    world.state.reputation_scores.insert(OWNER.into(), 25);
    world
        .state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert(
            "native-delivery".into(),
            order(TARGET, AgentIndustrialPhaseV1::Delivered),
        );
    world.state.materials.insert("legacy-ore".into(), 3);
    world.submit_action(Action::ClaimStarterOc {
        agent_id: OWNER.into(),
        player_id: "player".into(),
        public_key: Some(OWNER_PK.into()),
        sybil_attestation: None,
    });
    world.submit_action(action(OWNER, TARGET));
    world.submit_action(crate::new_release_agent_claim_action(OWNER, TARGET));
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let bought = frame
                .contribute_starter_claim(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(bought.value().clone()));
            hot.state.apply_domain_event(bought.value(), now).unwrap();
            let transfer = DomainEvent::MainTokenTransferred {
                from_account_id: MEMBER_ACCT.into(),
                to_account_id: OWNER_ACCT.into(),
                amount: topup,
                nonce: 1,
                asset_id: None,
                memo: None,
                fee_paid: None,
                fee_burned: None,
                fee_treasury: None,
            };
            hot.state.apply_domain_event(&transfer, now).unwrap();
            let (ctrl, tok) = (frame.control, &mut frame.starter_claims);
            ctrl.with_io(|tx, _, _, ctx| {
                let ep = hot.current_governance_epoch();
                tx.contribute(|_| {
                    tok.apply_recorded_main_token_transfer(&transfer, now, ep, MAX, ctx)
                })
            })
            .unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let event = frame
                .contribute_claim_acquisition(&front, AcquisitionStages::default(), MAX, |_, _| {
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
            assert!(matches!(
                event.value(),
                DomainEvent::AgentClaimed { slot_index: 2, .. }
            ));
            hot.state.apply_domain_event(event.value(), now).unwrap();
            frame
                .contribute(|ctx| {
                    let (key, row) = frame.claims.accepted_raw(TARGET, ctx)?.unwrap();
                    assert_eq!(key, TARGET);
                    assert_eq!(row, &hot.state.agent_claims[TARGET]);
                    let control = row.control_source.as_ref().unwrap();
                    assert_eq!(control.root_agent_id, OWNER);
                    assert_eq!(control.root_claimed_at, now);
                    assert_eq!(control.player_id, "player");
                    assert_eq!(
                        frame.claims.accepted_sequence(TARGET, ctx)?,
                        Some(control.acquisition_sequence)
                    );
                    assert_eq!(
                        frame.claims.last_epoch(ctx)?,
                        hot.state.agent_claim_last_processed_epoch
                    );
                    assert_eq!(
                        frame.starter_claims.account(OWNER_ACCT, ctx)?.unwrap(),
                        &hot.state.main_token_balances[OWNER_ACCT]
                    );
                    assert_eq!(
                        frame.starter_claims.supply(ctx)?,
                        &hot.state.main_token_supply
                    );
                    assert_eq!(
                        frame.starter_claims.treasury(ECOSYSTEM, ctx)?,
                        hot.state.main_token_treasury_balances[ECOSYSTEM]
                    );
                    assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), now);
                    let (compatibility, world) = frame.materials.projection(ctx)?.unwrap();
                    assert_eq!(compatibility, &hot.state.materials);
                    assert_eq!(
                        Some(world),
                        hot.state.material_ledgers.get(&MaterialLedgerId::World)
                    );
                    Ok(())
                })
                .unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let event = frame
                .contribute_claim_release(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
            assert!(matches!(
                event.value(),
                DomainEvent::AgentClaimReleaseRequested { .. }
            ));
            hot.state.apply_domain_event(event.value(), now).unwrap();
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.claims.latest(TARGET, ctx)?.unwrap(),
                        &hot.state.agent_claims[TARGET]
                    );
                    assert_eq!(frame.claims.sequence(TARGET, ctx)?, 1);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn raw_delivered_without_signed_root_rejects_after_money_without_leaking_writes() {
    let mut world = fixture(1_000_000_000_000, 0);
    world
        .state
        .world_rules
        .get_or_insert_with(Default::default)
        .agent_orders
        .insert(
            "delivered-outer".into(),
            order(TARGET, AgentIndustrialPhaseV1::Delivered),
        );
    world.submit_action(action(OWNER, TARGET));
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, memory| {
            hot.state.time = frame.clock.time();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let quote = frame
                .prepare_claim_acquisition(&front, AcquisitionStages::default(), MAX)
                .unwrap()
                .unwrap();
            assert!(matches!(quote.value(), DomainEvent::AgentClaimed { .. }));
            drop(quote);
            let before = memory.used();
            let rejected = frame
                .contribute_claim_acquisition(&front, AcquisitionStages::default(), MAX, |_, _| {
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            assert_eq!(
                hot.action_to_event(&front.original).unwrap(),
                WorldEventBody::Domain(rejected.value().clone())
            );
            assert!(matches!(rejected.value(), DomainEvent::ActionRejected {
            reason: RejectReason::RuleDenied { notes }, ..
        } if notes[0].contains("manufactured_claim_root_unavailable")));
            drop(rejected);
            assert_eq!(memory.used(), before);
            frame
                .contribute(|ctx| {
                    assert!(frame.claims.latest(TARGET, ctx)?.is_none());
                    assert_eq!(frame.claims.sequence(TARGET, ctx)?, 0);
                    assert_eq!(frame.claims.last_epoch(ctx)?, 0);
                    assert!(frame.starter_claims.accepted_account(OWNER, ctx)?.is_none());
                    assert!(frame.starter_claims.accepted_supply().is_none());
                    assert!(frame.materials.projection(ctx)?.is_none());
                    assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), 0);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn late_acquisition_gate_refusal_does_not_publish_sequence_or_token_plan() {
    let mut world = fixture(1_000_000_000_000, 0);
    world.submit_action(action(OWNER, TARGET));
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let before = memory.used();
            let refused = frame
                .contribute_claim_acquisition(
                    &front,
                    AcquisitionStages::default(),
                    MAX,
                    |event, _| {
                        assert!(matches!(event.value(), DomainEvent::AgentClaimed { .. }));
                        Ok(false)
                    },
                )
                .unwrap();
            assert!(refused.is_none());
            assert_eq!(memory.used(), before);
            frame
                .contribute(|ctx| {
                    assert!(frame.claims.latest(TARGET, ctx)?.is_none());
                    assert_eq!(frame.claims.sequence(TARGET, ctx)?, 0);
                    assert!(frame.starter_claims.accepted_account(OWNER, ctx)?.is_none());
                    assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), 0);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn exhausted_acquisition_sequence_rejects_without_touching_existing_money() {
    let mut world = fixture(1_000_000_000_000, 0);
    world
        .state
        .agent_claim_acquisition_sequences
        .insert(TARGET.into(), u64::MAX);
    world.submit_action(action(OWNER, TARGET));
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let rejected = frame
                .contribute_claim_acquisition(&front, AcquisitionStages::default(), MAX, |_, _| {
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            assert_eq!(
                hot.action_to_event(&front.original).unwrap(),
                WorldEventBody::Domain(rejected.value().clone())
            );
            assert!(matches!(rejected.value(), DomainEvent::ActionRejected {
            reason: RejectReason::RuleDenied { notes }, ..
        } if notes[0].contains("agent_claim_acquisition_sequence_overflow")));
            frame
                .contribute(|ctx| {
                    assert_eq!(frame.claims.sequence(TARGET, ctx)?, u64::MAX);
                    assert!(frame.claims.accepted_raw(TARGET, ctx)?.is_none());
                    assert!(frame.starter_claims.accepted_account(OWNER, ctx)?.is_none());
                    Ok(())
                })
                .unwrap();
        },
    );
}

fn assert_paged_tick_claim_acquisition_err<T, E: std::fmt::Debug>(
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
