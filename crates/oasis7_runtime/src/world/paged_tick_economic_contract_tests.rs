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
                        factories: &frame.factories,
                        organization: &frame.organization,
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
fn sc32_economic_contract_pilot_cutover_freezes_new_open_and_drains_legacy_in_hot_and_paged() {
    use oasis7_world_state::{GovernedSc32PilotActivationV1, Sc32PilotKindV1};

    let cert = |pilot_kind: Sc32PilotKindV1| GovernedSc32PilotActivationV1 {
        pilot_kind,
        module_id: "module.sc32.inst_corridor_dividend_charter".into(),
        module_version: "1.0.0".into(),
        artifact_hash: "1".repeat(64),
        manifest_hash: "2".repeat(64),
        activation_epoch: 1,
        activated_at_height: 1,
        governance_proposal_id: 1,
        admission_frozen: false,
        frozen_reason: None,
        updated_at_tick: 0,
    };

    // 1) Unchosen candidate check: activating `Alliance` keeps native `OpenEconomicContract` 100% live.
    let mut alliance_world = world(ResourceKind::Electricity);
    alliance_world.sc32_pilot_activation = Some(cert(Sc32PilotKindV1::Alliance));
    alliance_world.submit_action(open(ResourceKind::Electricity));
    let mut alliance_hot = alliance_world.clone();
    with_frame(
        alliance_world,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            alliance_hot.state.time = now;
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let expected = alliance_hot.action_to_event(&front.original).unwrap();
            let event = frame
                .contribute_contract_open_or_accept(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(
                event.value(),
                DomainEvent::EconomicContractOpened { contract_id, .. } if contract_id == ID
            ));
            assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
            alliance_hot
                .state
                .apply_domain_event(event.value(), now)
                .unwrap();
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &alliance_hot.current_state_root_hash().unwrap(),
            );
        },
    );

    // 2) `EconomicContract` pilot cutover: freezes new Open while draining pre-H_act Accept & Settle.
    let mut source = world(ResourceKind::Electricity);
    source.state.gameplay_policy.max_open_contracts_per_agent = 8;
    for (cid, accept_pre_h_act) in [("legacy.open", false), ("legacy.accepted", true)] {
        source.submit_action(Action::OpenEconomicContract {
            creator_agent_id: CREATOR.into(),
            contract_id: cid.into(),
            counterparty_agent_id: PEER.into(),
            fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
            settlement_kind: ResourceKind::Electricity,
            settlement_amount: 20,
            reputation_stake: 4,
            expires_at: 30,
            description: "pre-H_act contract".into(),
        });
        source.step().unwrap();
        if accept_pre_h_act {
            source.submit_action(Action::AcceptEconomicContract {
                accepter_agent_id: PEER.into(),
                contract_id: cid.into(),
            });
            source.step().unwrap();
        }
    }
    source.state.time = 0;
    source.sc32_pilot_activation = Some(cert(Sc32PilotKindV1::EconomicContract));
    for action in [
        Action::OpenEconomicContract {
            creator_agent_id: CREATOR.into(),
            contract_id: "post.h.act".into(),
            counterparty_agent_id: PEER.into(),
            fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
            settlement_kind: ResourceKind::Electricity,
            settlement_amount: 15,
            reputation_stake: 3,
            expires_at: 30,
            description: "post-H_act blocked open".into(),
        },
        Action::AcceptEconomicContract {
            accepter_agent_id: PEER.into(),
            contract_id: "legacy.open".into(),
        },
        Action::SettleEconomicContract {
            operator_agent_id: CREATOR.into(),
            contract_id: "legacy.accepted".into(),
            success: true,
            notes: "legacy drain".into(),
        },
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

            // Front 0: post-H_act OpenEconomicContract must be rejected identically in Hot & Paged.
            let f_open = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let exp_open = hot.action_to_event(&f_open.original).unwrap();
            let ev_open = frame
                .contribute_contract_open_or_accept(&f_open, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(exp_open, WorldEventBody::Domain(ev_open.value().clone()));
            assert!(matches!(
                ev_open.value(),
                DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { notes },
                    ..
                } if notes == &[admission::SC32_PILOT_CUTOVER_OPEN_FROZEN.to_string()]
            ));
            hot.state.apply_domain_event(ev_open.value(), now).unwrap();
            assert!(!hot.state.economic_contracts.contains_key("post.h.act"));
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &hot.current_state_root_hash().unwrap(),
            );

            // Front 1: pre-H_act `legacy.open` AcceptEconomicContract drains cleanly.
            let f_acc = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let exp_acc = hot.action_to_event(&f_acc.original).unwrap();
            let ev_acc = frame
                .contribute_contract_open_or_accept(&f_acc, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(exp_acc, WorldEventBody::Domain(ev_acc.value().clone()));
            assert!(matches!(
                ev_acc.value(),
                DomainEvent::EconomicContractAccepted { contract_id, .. }
                    if contract_id == "legacy.open"
            ));
            hot.state.apply_domain_event(ev_acc.value(), now).unwrap();
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &hot.current_state_root_hash().unwrap(),
            );

            // Front 2: pre-H_act `legacy.accepted` SettleEconomicContract drains cleanly.
            let f_settle = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let exp_settle = hot.action_to_event(&f_settle.original).unwrap();
            let ev_settle = frame
                .contribute_contract_settlement(&f_settle, &[], MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(
                exp_settle,
                WorldEventBody::Domain(ev_settle.value().clone())
            );
            assert!(matches!(
                ev_settle.value(),
                DomainEvent::EconomicContractSettled { contract_id, success: true, .. }
                    if contract_id == "legacy.accepted"
            ));
            hot.state
                .apply_domain_event(ev_settle.value(), now)
                .unwrap();
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &hot.current_state_root_hash().unwrap(),
            );
        },
    );
}

#[path = "paged_tick_economic_contract_fifo_tests.rs"]
mod fifo_tests;

#[path = "paged_tick_economic_contract_atomic_settlement_tests.rs"]
mod paged_tick_economic_contract_atomic_settlement_tests;
