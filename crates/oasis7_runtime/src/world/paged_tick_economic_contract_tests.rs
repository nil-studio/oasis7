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

#[path = "paged_tick_economic_contract_organization_tests.rs"]
pub(in super::super) mod organization_tests;
#[path = "paged_tick_economic_contract_stock_tests.rs"]
mod stock_tests;
use stock_tests::{charge_contract_module, install_contract_module_fixture};

const ID: &str = "contract.fixture";
pub(in super::super) const CREATOR: &str = "seller";
pub(in super::super) const PEER: &str = "buyer";
const MAX: usize = 1 << 20;

pub(in super::super) fn world(kind: ResourceKind) -> World {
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

pub(in super::super) fn open(kind: ResourceKind) -> Action {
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
pub(in super::super) fn accept() -> Action {
    Action::AcceptEconomicContract {
        accepter_agent_id: PEER.into(),
        contract_id: format!(" {ID}"),
    }
}
pub(in super::super) fn settle() -> Action {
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
                            frame.contracts.current(ID, ctx)?.unwrap().terms.accepted_at,
                            (index == 2).then_some(now)
                        );
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    &*frame.prefix_state_root(MAX).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                    "canonical contract row after native front {index}"
                );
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

#[test]
fn paid_settlement_publishes_terminal_stock_and_windows_and_releases_same_tick_quota() {
    let mut source = world(ResourceKind::Data);
    source.chain_resource_manifest.world_id = "economic-world".into();
    source.chain_resource_manifest.chain_id = "economic-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.state.gameplay_policy.max_open_contracts_per_agent = 1;
    source.state.resources.insert(ResourceKind::Data, 11);
    source
        .state
        .reputation_scores
        .insert("retained-reputation".into(), 17);
    source
        .state
        .data_access_permissions
        .insert(CREATOR.into(), BTreeSet::from([PEER.into()]));
    let new_id = "contract.next";
    let mut next = open(ResourceKind::Data);
    let Action::OpenEconomicContract { contract_id, .. } = &mut next else {
        unreachable!()
    };
    *contract_id = new_id.into();
    for action in [open(ResourceKind::Data), accept(), settle(), next] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            for _ in 0..2 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let event = frame
                    .contribute_contract_open_or_accept(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                hot.state.apply_domain_event(event.value(), now).unwrap();
            }
            let staged_stock = frame
                .contribute(|ctx| {
                    frame
                        .agents
                        .prepare_build_actor(CREATOR, Some(61), now, ctx)
                })
                .unwrap();
            staged_stock.apply(&mut frame.agents);
            let staged_data = frame
                .contribute(|ctx| {
                    frame.agents.prepare_actor_stock(
                        CREATOR,
                        Some((ResourceKind::Data, 82)),
                        None,
                        ctx,
                    )
                })
                .unwrap();
            staged_data.apply(&mut frame.agents);
            let hot_stock = &mut hot.state.agents.get_mut(CREATOR).unwrap().state.resources;
            hot_stock.set(ResourceKind::Data, 82).unwrap();
            hot_stock.set(ResourceKind::Electricity, 61).unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let event = frame
                .contribute_contract_settlement(&front, &[], MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
            hot.state.apply_domain_event(event.value(), now).unwrap();
            assert!(hot.state.resources[&ResourceKind::Data] > 11);
            frame
                .contribute(|ctx| {
                    let staged = frame.contracts.settled_stages(ID, ctx)?.collect::<Vec<_>>();
                    assert!(
                        matches!(staged.as_slice(), [OrganizationActivityStage::EconomicContract {
                key: ID, row,
            }] if *row == &hot.state.economic_contracts[ID])
                    );
                    let mut read = ContractSource {
                        contracts: &frame.contracts,
                        permissions: &frame.data_permissions,
                        policy: frame.latest_gameplay_policy(ctx)?,
                        actors: &frame.agents,
                        stage: None,
                        ctx,
                    };
                    assert_eq!(read.active_count(CREATOR)?, 0);
                    for id in [CREATOR, PEER] {
                        assert_eq!(
                            read.balance(id, ResourceKind::Data)?,
                            Some(hot.state.agents[id].state.resources.get(ResourceKind::Data))
                        );
                        assert_eq!(read.reputation(id)?, hot.state.reputation_scores[id]);
                        assert_eq!(
                            read.reward_window(id)?.awarded,
                            hot.state.reputation_reward_window_accumulated[id]
                        );
                        assert_eq!(
                            frame.agents.read(id, read.ctx)?.unwrap().last_active(),
                            hot.state.agents[id].last_active
                        );
                    }
                    assert_eq!(read.balance(CREATOR, ResourceKind::Electricity)?, Some(61));
                    assert_eq!(
                        read.treasury(ResourceKind::Data)?,
                        hot.state.resources[&ResourceKind::Data]
                    );
                    assert_eq!(read.pair_last(CREATOR, PEER)?, Some(now));
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &hot.current_state_root_hash().unwrap(),
                "canonical settled contract, reward windows, treasury and payer stock"
            );
            // A stock-only change cannot shadow a later native Actor touch.
            frame
                .contribute_movement(PEER, GeoPos::new(1, 2, 3))
                .unwrap();
            frame
                .contribute(|ctx| {
                    assert_eq!(frame.agents.read(PEER, ctx)?.unwrap().last_active(), now);
                    assert_eq!(
                        frame
                            .agents
                            .latest_actor_stock(PEER, ResourceKind::Data, ctx)?,
                        Some(
                            hot.state.agents[PEER]
                                .state
                                .resources
                                .get(ResourceKind::Data)
                        )
                    );
                    Ok(())
                })
                .unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let event = frame
                .contribute_contract_open_or_accept(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
            assert!(
                matches!(event.value(), DomainEvent::EconomicContractOpened { contract_id, .. } if contract_id == new_id)
            );
        },
    );
}

const ORG: &str = "seller-alliance";

fn bound_source(invalid_terms: bool) -> World {
    bound_source_with_prefix(invalid_terms, None)
}

fn bound_source_with_prefix(invalid_terms: bool, earlier: Option<Action>) -> World {
    use oasis7_world_state::world_rules::{
        OrganizationActivityContractSourceV1, OrganizationControllerBindingV1,
        OrganizationRegistrationV1, economic_contract_terms_hash,
    };
    let mut world = world(ResourceKind::Electricity);
    world.chain_resource_manifest.world_id = "economic-world".into();
    world.chain_resource_manifest.chain_id = "economic-chain".into();
    world.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    accept_in_hot(&mut world, ResourceKind::Electricity, false);
    for (id, player) in [(CREATOR, "seller-player"), (PEER, "buyer-player")] {
        world.state.starter_oc_claims.insert(
            id.into(),
            oasis7_world_state::StarterOcClaimState {
                agent_id: id.into(),
                player_id: player.into(),
                claimed_at: 1,
                ..Default::default()
            },
        );
    }
    world.state.alliances.insert(
        ORG.into(),
        oasis7_world_state::AllianceState {
            alliance_id: ORG.into(),
            members: vec![CREATOR.into()],
            charter: "persisted test charter".into(),
            formed_by_agent_id: CREATOR.into(),
            formed_at: 0,
        },
    );
    let owner = |id| {
        let actual = world.state.resolved_agent_owner(id).unwrap();
        OrganizationControllerBindingV1 {
            root_agent_id: actual.primary_agent_id,
            player_id: actual.player_id,
            source_id: actual.source_id,
            generation: actual.generation,
        }
    };
    let world_binding = world.world_rule_binding().unwrap();
    let hash = economic_contract_terms_hash(&world.state.economic_contracts[ID]).unwrap();
    let source = OrganizationActivityContractSourceV1 {
        contract_id: ID.into(),
        terms_hash: if invalid_terms {
            "bad registration terms".into()
        } else {
            hash
        },
        creator_binding: owner(CREATOR),
        counterparty_binding: owner(PEER),
        registered_at_world_tick: 1,
        registration_receipt: "existing activity source receipt".into(),
        world_binding: world_binding.clone(),
    };
    let row = OrganizationRegistrationV1 {
        organization_id: ORG.into(),
        founder_id: CREATOR.into(),
        policy_version: 1,
        enabled_at_world_tick: 0,
        last_accounted_world_tick: 0,
        activity_evidence_complete_through_world_tick: 0,
        activity_evidence_paused_reason: None,
        availability_paused_reason: None,
        world_binding,
        charter_hash: "persisted charter hash".into(),
        registration_receipt: "existing registration receipt".into(),
        manifest_root: "persisted manifest".into(),
        manifest_asset_refs: BTreeSet::new(),
        designated_successors: Vec::new(),
        neutral_maintainers: Vec::new(),
        appointment_authorities: BTreeSet::new(),
        remedy_adjudicators: BTreeSet::new(),
        residual_share_bps: BTreeMap::new(),
        controller_bindings: BTreeMap::new(),
        membership_controller_bindings: BTreeMap::new(),
        activity_sources: BTreeMap::from([(ID.into(), source)]),
        activity_observation_started_at_world_tick: Some(1),
        activity_close_cursor_world_tick: 0,
        activity_close_hash: None,
        activity_last_closed_event_id: None,
        activity_last_closed_event_hash: None,
    };
    world
        .state
        .world_rules
        .get_or_insert_with(Default::default)
        .organization_continuity
        .registrations
        .insert(ORG.into(), row);
    world.state.materials.insert("legacy-copper".into(), 4);
    if let Some(action) = earlier {
        world.submit_action(action);
    }
    world.submit_action(settle());
    world
}

#[test]
fn funded_atomic_settlement_publishes_the_real_bound_receipt_or_integrity_pause() {
    for invalid_terms in [false, true] {
        let source = bound_source(invalid_terms);
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                let now = frame.clock.time();
                hot.state.time = now;
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = frame
                    .contribute_contract_settlement(&front, &[], MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                hot.state.apply_domain_event(event.value(), now).unwrap();
                frame
                    .contribute(|ctx| {
                        let stages = frame.contracts.settled_stages(ID, ctx)?.collect::<Vec<_>>();
                        let [
                            OrganizationActivityStage::EconomicContract { row, .. },
                            OrganizationActivityStage::Settlement {
                                organization_id,
                                receipt,
                                paused_reason,
                            },
                        ] = stages.as_slice()
                        else {
                            panic!("missing atomic settlement stages");
                        };
                        assert_eq!(*row, &hot.state.economic_contracts[ID]);
                        assert_eq!(*organization_id, ORG);
                        let continuity = &hot
                            .state
                            .world_rules
                            .as_ref()
                            .unwrap()
                            .organization_continuity;
                        assert_eq!(
                            *paused_reason,
                            continuity.registrations[ORG]
                                .activity_evidence_paused_reason
                                .as_deref()
                        );
                        if invalid_terms {
                            assert_eq!(*paused_reason, Some("activity_source_integrity_failed"));
                            assert!(receipt.is_none());
                        } else {
                            let (key, receipt) = receipt.unwrap();
                            assert_eq!(receipt, &continuity.activity_receipts[ORG][key]);
                            assert_eq!(receipt.world_tick, now);
                        }
                        let (compatibility, world) = frame
                            .materials
                            .projection(ctx)?
                            .expect("normalized accepted World");
                        assert_eq!(compatibility, &hot.state.materials);
                        assert_eq!(
                            Some(world),
                            hot.state.material_ledgers.get(&MaterialLedgerId::World)
                        );
                        assert_eq!(
                            frame.materials.raw_balance(
                                &MaterialLedgerId::World,
                                "legacy-copper",
                                ctx
                            )?,
                            4
                        );
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                    "canonical contract settlement includes its organization receipt or integrity pause"
                );
            },
        );
    }
}

#[test]
fn a_late_atomic_settlement_refusal_or_cancellation_drops_all_owned_writes() {
    for cancel in [false, true] {
        let source = bound_source(false);
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let before = memory.used();
                let outcome = frame.contribute_contract_settlement(&front, &[], MAX, |event, _| {
                    assert!(matches!(
                        event.value(),
                        DomainEvent::EconomicContractSettled { .. }
                    ));
                    cancelled.set(cancel);
                    Ok(cancel)
                });
                if cancel {
                    assert!(outcome.is_err());
                } else {
                    assert!(outcome.unwrap().is_none());
                }
                assert_eq!(memory.used(), before);
                assert!(frame.contracts.patches.is_empty());
                assert!(
                    frame
                        .contracts
                        .economy
                        .treasury(ResourceKind::Electricity)
                        .is_none()
                );
                if !cancel {
                    frame
                        .contribute(|ctx| {
                            assert_eq!(
                                frame.contracts.current(ID, ctx)?.unwrap().status,
                                EconomicContractStatus::Accepted
                            );
                            assert_eq!(
                                frame.agents.latest_actor_stock(
                                    CREATOR,
                                    ResourceKind::Electricity,
                                    ctx
                                )?,
                                Some(100)
                            );
                            assert!(frame.contracts.settled_stages(ID, ctx)?.next().is_none());
                            Ok(())
                        })
                        .unwrap();
                }
            },
        );
    }
}

#[test]
fn one_short_of_the_funded_acceptance_never_crosses_the_settlement_gate() {
    let exercise = |available: Option<usize>| {
        with_frame(
            bound_source(false),
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let _filler = available.map(|available| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let outcome = frame.contribute_contract_settlement(&front, &[], MAX, |_, ctx| {
                    at_gate = ctx.memory_budget().used() - before;
                    Ok(false)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.contracts.patches.is_empty());
                assert!(
                    frame
                        .contracts
                        .economy
                        .treasury(ResourceKind::Electricity)
                        .is_none()
                );
                (outcome.is_ok(), at_gate)
            },
        )
    };
    let (ok, funded) = exercise(None::<usize>);
    assert!(ok && funded > 0);
    assert_eq!(exercise(Some(funded - 1)), (false, 0));
}

#[test]
fn paid_selected_contract_result_and_treasury_follow_the_native_fifo() {
    use crate::domains::monetary::StagedRuleFeeSettlement;
    use crate::world::capability_authorization_command_stage::{
        RawCommandWorker, rule_fee::RuleFeeSettlementOutcome,
    };
    use oasis7_domain_types::rule_settlement::RuleActionDisposition;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "contract-world".into();
    source.chain_resource_manifest.chain_id = "contract-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.state.resources.insert(ResourceKind::Electricity, 11);
    let (manifest, output) = install_contract_module_fixture(&mut source);
    let treasury = source.state.resources.clone();
    let chosen_open = open(ResourceKind::Electricity);
    let original = Action::ClaimAgent {
        claimer_agent_id: CREATOR.into(),
        target_agent_id: CREATOR.into(),
    };
    for action in [original, accept(), settle(), settle()] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("no-contract-rule-module")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: MAX,
    };
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            for index in 0..4 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let cause = Some(CausedBy::Action(front.original.id));
                let settled = if index == 0 {
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: chosen_open.clone(),
                        },
                        cause.clone(),
                    )
                    .unwrap();
                    frame
                        .settle_rule_override_for_test(&front, chosen_open.clone(), &treasury, MAX)
                        .unwrap()
                } else {
                    frame
                        .run_and_settle_front_rule(
                            &front,
                            super::super::rule_frame::TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native contract Rule admission"))
                };
                if index >= 2 {
                    let trace = if index == 2 {
                        "before-settlement"
                    } else {
                        "after-settlement"
                    };
                    hot.try_charge_module_runtime(
                        "contract-instance",
                        trace,
                        &manifest,
                        1,
                        &output,
                    )
                    .unwrap();
                    charge_contract_module(frame, &manifest, &output, &treasury, trace);
                    let control = frame.control;
                    let resources = frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_state_root_fields(control)
                        .unwrap()
                        .agent_resources;
                    assert_eq!(
                        resources[CREATOR].resources,
                        hot.state.agents[CREATOR].state.resources
                    );
                    assert!(matches!(
                        hot.journal.events.last().unwrap().body,
                        WorldEventBody::ModuleRuntimeCharged(_)
                    ));
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
                if index == 2 {
                    let cost = crate::ResourceDelta {
                        entries: BTreeMap::from([(ResourceKind::Electricity, -10)]),
                    };
                    let fee = StagedRuleFeeSettlement {
                        general: &cost,
                        with_distance: &cost,
                        disposition: RuleActionDisposition::Accepted,
                    };
                    hot.apply_rule_fee_settlement(&fee).unwrap();
                    let RuleFeeSettlementOutcome::Ready(paid) = frame
                        .commands
                        .stage
                        .as_mut()
                        .unwrap()
                        .prepare_indexed_rule_fee(frame.control, &fee, &treasury)
                        .unwrap()
                    else {
                        panic!("paid Rule fee from retained treasury");
                    };
                    paid.install();
                }
                let envelope = frame.admitted_rule_action(&front, &settled).unwrap();
                let body = hot.action_to_event(envelope).unwrap();
                if index == 3 {
                    assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ));
                }
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let expected_index = hot.journal.events.len();
                let expected_id = hot.append_event(body, cause).unwrap();
                let mut pending = Some(settled);
                let mut actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert_eq!(actual.has_replacement(), index == 0);
                assert_eq!(actual.result().index, expected_index);
                assert_eq!(actual.result().id, expected_id);
                assert_eq!(
                    frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_lifecycle_fields_for_test()
                        .2,
                    hot.journal.events.as_slice()
                );
                let prefix = || super::super::rule_frame::TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                };
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut actual,
                            prefix(),
                            &mut worker,
                            MAX
                        )
                        .unwrap_or_else(|_| panic!("native Contract PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, actual, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native Contract PostAction")),
                    0
                );
            }
            let balance = hot.state.resources[&ResourceKind::Electricity];
            assert!(balance > 1);
            let cost = crate::ResourceDelta {
                entries: BTreeMap::from([(ResourceKind::Electricity, -balance)]),
            };
            let fee = StagedRuleFeeSettlement {
                general: &cost,
                with_distance: &cost,
                disposition: RuleActionDisposition::Accepted,
            };
            hot.apply_rule_fee_settlement(&fee).unwrap();
            let RuleFeeSettlementOutcome::Ready(paid) = frame
                .commands
                .stage
                .as_mut()
                .unwrap()
                .prepare_indexed_rule_fee(frame.control, &fee, &treasury)
                .unwrap()
            else {
                panic!("subsequent fee requires the paid contract credit");
            };
            paid.install();
            assert_eq!(hot.state.resources[&ResourceKind::Electricity], 0);
            let fields = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_state_root_fields(frame.control)
                .unwrap();
            assert_eq!(fields.treasury.get(&ResourceKind::Electricity), Some(&0));
            assert_eq!(
                fields.agent_resources[CREATOR].resources,
                hot.state.agents[CREATOR].state.resources
            );
            assert!(
                fields.agent_resources[CREATOR]
                    .resources
                    .get(ResourceKind::Data)
                    < 7
            );
            assert_eq!(
                hot.state.economic_contracts[ID].status,
                EconomicContractStatus::Settled
            );
            assert_eq!(
                &*frame.prefix_state_root(8 << 20).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

#[path = "paged_tick_economic_contract_fifo_tests.rs"]
mod fifo_tests;
