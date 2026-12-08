use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::world::{
    World,
    paged_actions::tests::{quota, work},
};
use crate::{
    DomainEvent, EconomicContractFulfillmentKind, RejectReason, WorldEventBody,
    agent_cell::AgentCell,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::agent_state::AgentState;
use std::{cell::Cell, collections::BTreeSet};

const ID: &str = "contract.fixture";
const CREATOR: &str = "seller";
const PEER: &str = "buyer";
const MAX: usize = 1 << 20;

fn world(kind: ResourceKind) -> World {
    let mut world = World::new();
    for (id, amount) in [(CREATOR, 100), (PEER, 5)] {
        let mut agent = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        agent.state.resources.set(kind, amount).unwrap();
        world.state.agents.insert(id.into(), agent);
    }
    world.state.gameplay_policy.max_open_contracts_per_agent = 2;
    world.state.gameplay_policy.electricity_tax_bps = 1_000;
    world.state.gameplay_policy.power_trade_fee_bps = 500;
    world.state.gameplay_policy.data_tax_bps = 1_000;
    world
}

fn open(kind: ResourceKind) -> Action {
    Action::OpenEconomicContract {
        creator_agent_id: CREATOR.into(),
        contract_id: format!("  {ID}  "),
        counterparty_agent_id: PEER.into(),
        fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: kind,
        settlement_amount: 20,
        reputation_stake: 4,
        expires_at: 15,
        description: "  delivery  ".into(),
    }
}
fn accept() -> Action {
    Action::AcceptEconomicContract {
        accepter_agent_id: PEER.into(),
        contract_id: format!(" {ID}"),
    }
}
fn settle() -> Action {
    Action::SettleEconomicContract {
        operator_agent_id: CREATOR.into(),
        contract_id: ID.into(),
        success: true,
        notes: "  fulfilled  ".into(),
    }
}

fn accept_in_hot(world: &mut World, kind: ResourceKind, same_party: bool) {
    for action in [open(kind), accept()] {
        world.submit_action(action);
        assert!(world.step().is_ok());
    }
    // The private Tick owner starts here with its bootstrap root at zero.
    world.state.time = 0;
    if same_party {
        world
            .state
            .economic_contracts
            .get_mut(ID)
            .unwrap()
            .counterparty_agent_id = CREATOR.into();
    }
}

#[test]
fn same_tick_open_accept_and_detached_settlement_match_native_latest_rows() {
    let mut source = world(ResourceKind::Electricity);
    source
        .state
        .reputation_reward_window_started_at
        .insert(CREATOR.into(), 0);
    source
        .state
        .reputation_reward_window_accumulated
        .insert(CREATOR.into(), 23);
    source.state.resources.insert(ResourceKind::Electricity, 11);
    source.chain_resource_manifest.world_id = "economic-world".into();
    source.chain_resource_manifest.chain_id = "economic-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    for action in [
        open(ResourceKind::Electricity),
        open(ResourceKind::Electricity),
        accept(),
        settle(),
    ] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            for index in 0..3 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = frame
                    .contribute_contract_open_or_accept(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                hot.state.apply_domain_event(event.value(), now).unwrap();
                frame
                    .contribute(|ctx| {
                        let row = frame.contracts.current(ID, ctx)?.unwrap();
                        assert_eq!(row.status, hot.state.economic_contracts[ID].status);
                        assert_eq!(row.terms.description, "delivery");
                        assert_eq!(
                            frame.contracts.patch(ID, ctx)?.unwrap().accepted_at,
                            (index == 2).then_some(now)
                        );
                        Ok(())
                    })
                    .unwrap();
            }
            let prior = frame
                .contribute(|ctx| {
                    frame
                        .agents
                        .prepare_build_actor(CREATOR, Some(80), now, ctx)
                })
                .unwrap();
            prior.apply(&mut frame.agents);
            hot.state
                .agents
                .get_mut(CREATOR)
                .unwrap()
                .state
                .resources
                .set(ResourceKind::Electricity, 80)
                .unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let prepared = frame
                .prepare_contract_settlement(&front, MAX)
                .unwrap()
                .unwrap();
            assert_eq!(
                expected,
                WorldEventBody::Domain(prepared.event.value().clone())
            );
            assert!(
                matches!(prepared.event.value(), DomainEvent::EconomicContractSettled { world_binding: Some(_), notes, .. } if notes == "fulfilled")
            );
            hot.state
                .apply_domain_event(prepared.event.value(), now)
                .unwrap();
            let writes = prepared.writes.as_ref().unwrap();
            assert_eq!(writes.creator.balance, Some(57));
            assert_eq!(writes.counterparty.balance, Some(25));
            assert_eq!(writes.treasury, 14);
            assert_eq!(writes.pair_settled_at, now);
            assert_eq!(
                writes.creator.reputation,
                Some(hot.state.reputation_scores[CREATOR])
            );
            assert_eq!(
                writes.counterparty.reputation,
                Some(hot.state.reputation_scores[PEER])
            );
            assert_eq!(
                writes.creator.window,
                Some(RewardWindow {
                    started_at: Some(0),
                    awarded: 24
                })
            );
            assert_eq!(
                writes.counterparty.window,
                Some(RewardWindow {
                    started_at: Some(now),
                    awarded: 2
                })
            );
            assert_eq!(
                hot.state.resources[&ResourceKind::Electricity],
                writes.treasury
            );
            assert_eq!(
                hot.state.agents[CREATOR]
                    .state
                    .resources
                    .get(ResourceKind::Electricity),
                writes.creator.balance.unwrap()
            );
            drop(prepared);
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.contracts.current(ID, ctx)?.unwrap().status,
                        EconomicContractStatus::Accepted
                    );
                    assert_eq!(frame.agents.build_actor_electricity(CREATOR, ctx)?, 80);
                    assert_eq!(
                        frame.contracts.base.resources[&ResourceKind::Electricity],
                        11
                    );
                    assert!(frame.contracts.base.reputation_scores.is_empty());
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn late_credit_treasury_and_reputation_overflow_leave_economic_facts_unchanged() {
    for failure in ["credit", "treasury", "reputation"] {
        let mut source = world(ResourceKind::Data);
        source
            .state
            .data_access_permissions
            .insert(CREATOR.into(), BTreeSet::from([PEER.into()]));
        accept_in_hot(&mut source, ResourceKind::Data, false);
        match failure {
            "credit" => source
                .state
                .agents
                .get_mut(PEER)
                .unwrap()
                .state
                .resources
                .set(ResourceKind::Data, i64::MAX)
                .unwrap(),
            "treasury" => {
                source.state.resources.insert(ResourceKind::Data, i64::MAX);
            }
            "reputation" => {
                source.state.reputation_scores.insert(PEER.into(), i64::MAX);
            }
            _ => unreachable!(),
        }
        let before = source.state.clone();
        source.submit_action(settle());
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, memory| {
                let now = frame.clock.time();
                hot.state.time = now;
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let WorldEventBody::Domain(event) = hot.action_to_event(&front.original).unwrap()
                else {
                    unreachable!()
                };
                let Err(WorldError::ResourceBalanceInvalid { reason: expected }) =
                    hot.state.apply_domain_event(&event, now)
                else {
                    panic!("native replay must reject the overflow")
                };
                let Err(PagedActionError::Effects(error)) =
                    frame.prepare_contract_settlement(&front, MAX)
                else {
                    panic!("expected paid overflow")
                };
                let Some(WorldError::ResourceBalanceInvalid { reason }) = error.world_error()
                else {
                    panic!("expected paid WorldError")
                };
                assert_eq!(reason, &expected);
                assert!(reason.contains(failure));
                let mut io = quota();
                let mut inspect =
                    ControlPageContext::new(memory, &mut io, work(), 1_000_000, || false).unwrap();
                assert!(frame.contracts.patches.is_empty());
                assert_eq!(
                    frame
                        .contracts
                        .current(ID, &mut inspect)
                        .unwrap()
                        .unwrap()
                        .status,
                    EconomicContractStatus::Accepted
                );
                for actor in [CREATOR, PEER] {
                    assert_eq!(
                        frame
                            .agents
                            .resources(actor, &mut inspect)
                            .unwrap()
                            .unwrap(),
                        &before.agents[actor].state.resources
                    );
                }
                assert_eq!(frame.contracts.base.resources, before.resources);
                assert_eq!(
                    frame.contracts.base.reputation_scores,
                    before.reputation_scores
                );
                assert!(
                    frame
                        .contracts
                        .base
                        .contract_pair_last_success_settled_at
                        .is_empty()
                );
            },
        );
    }
}

#[test]
fn data_permission_is_checked_before_short_funds_and_writes_remain_absent() {
    let mut source = world(ResourceKind::Data);
    source
        .state
        .agents
        .get_mut(CREATOR)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, 1)
        .unwrap();
    accept_in_hot(&mut source, ResourceKind::Data, false);
    source.submit_action(settle());
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let prepared = frame
                .prepare_contract_settlement(&front, MAX)
                .unwrap()
                .unwrap();
            assert_eq!(
                hot.action_to_event(&front.original).unwrap(),
                WorldEventBody::Domain(prepared.event.value().clone())
            );
            assert!(
                matches!(prepared.event.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes == &["economic contract data settlement denied: missing access grant owner=seller grantee=buyer"])
            );
            assert!(prepared.writes.is_none());
        },
    );
}

#[test]
fn historical_same_party_uses_native_score_and_window_update_rules() {
    let mut source = world(ResourceKind::Data);
    accept_in_hot(&mut source, ResourceKind::Data, true);
    source.state.reputation_scores.insert(CREATOR.into(), 10);
    source.submit_action(settle());
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let prepared = frame
                .prepare_contract_settlement(&front, MAX)
                .unwrap()
                .unwrap();
            hot.state
                .apply_domain_event(prepared.event.value(), now)
                .unwrap();
            let writes = prepared.writes.unwrap();
            assert_eq!(writes.creator.balance, Some(98));
            assert_eq!(writes.counterparty.balance, None);
            assert_eq!(writes.creator.reputation, Some(12));
            assert_eq!(writes.counterparty.reputation, None);
            assert_eq!(
                writes.creator.window,
                Some(RewardWindow {
                    started_at: Some(now),
                    awarded: 4
                })
            );
            assert_eq!(
                writes.creator.reputation,
                Some(hot.state.reputation_scores[CREATOR])
            );
            assert_eq!(
                writes.creator.window.unwrap().awarded,
                hot.state.reputation_reward_window_accumulated[CREATOR]
            );
        },
    );
}

#[test]
fn exact_open_capacity_and_final_cancellation_do_not_leave_contract_or_activity() {
    let exercise = |available: Option<usize>, cancel: bool| {
        let mut source = world(ResourceKind::Electricity);
        source.submit_action(open(ResourceKind::Electricity));
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let filler = available.map(|available| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let result = frame.contribute_contract_open_or_accept(&front, MAX, |_, ctx| {
                    at_gate = ctx.memory_budget().used() - before;
                    cancelled.set(cancel);
                    Ok(cancel)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.contracts.patches.is_empty());
                drop(filler);
                let mut io = quota();
                let mut inspect =
                    ControlPageContext::new(memory, &mut io, work(), 1_000_000, || false).unwrap();
                assert_eq!(
                    frame
                        .agents
                        .read(CREATOR, &mut inspect)
                        .unwrap()
                        .unwrap()
                        .last_active(),
                    0
                );
                assert!(frame.materials.projection(&mut inspect).unwrap().is_none());
                (result.is_ok(), at_gate)
            },
        )
    };
    let (ok, exact) = exercise(None, false);
    assert!(ok && exact > 0);
    assert_eq!(exercise(Some(exact - 1), false), (false, 0));
    assert_eq!(exercise(Some(exact), false), (true, exact));
    assert_eq!(exercise(Some(exact), true), (false, exact));
}
