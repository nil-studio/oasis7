use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::{
    GovernanceExecutionPolicy, MainTokenAccountBalance, MainTokenSupplyState, WorldEventBody,
    agent_cell::AgentCell,
    world::{
        World,
        paged_actions::tests::{quota, work},
    },
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::AgentState;
use std::cell::Cell;

const OWNER: &str = "owner";
const FIRST: &str = "first-target";
const SECOND: &str = "second-target";
const MAX: usize = 1 << 20;

fn inspect_claim_rows(
    memory: &MemoryBudget,
    inspect: impl FnOnce(&mut ControlPageContext<'_, fn() -> bool>) -> Result<()>,
) {
    // A refused paid Tick can permanently abort its original transaction.
    // Inspect detached rows with a fresh context qualified for the same pool.
    let mut io = quota();
    let never_cancel: fn() -> bool = || false;
    let mut ctx =
        ControlPageContext::new(memory, &mut io, work(), 1_000_000, never_cancel).unwrap();
    inspect(&mut ctx).unwrap();
}

fn claim(id: &str) -> AgentClaimState {
    serde_json::from_value(serde_json::json!({
        "target_agent_id": id,
        "claim_owner_id": OWNER,
        "slot_index": 1,
        "upkeep_per_epoch": 10,
        "upkeep_paid_through_epoch": 0,
        "grace_epochs": 3,
        "idle_warning_epochs": 1,
        "forced_idle_reclaim_epochs": 20
    }))
    .unwrap()
}

fn fixture(liquid: u128) -> World {
    let mut world = World::new();
    world
        .set_governance_execution_policy(GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..Default::default()
        })
        .unwrap();
    for (actor, last_active) in [(OWNER, 0), (FIRST, 0), (SECOND, 1)] {
        world.state.agents.insert(
            actor.into(),
            AgentCell::new(AgentState::new(actor, GeoPos::new(0, 0, 0)), last_active),
        );
    }
    world.state.agent_claims.insert(FIRST.into(), claim(FIRST));
    world
        .state
        .agent_claims
        .insert(SECOND.into(), claim(SECOND));
    world.state.main_token_balances.insert(
        OWNER.into(),
        MainTokenAccountBalance {
            account_id: "retained-owner-alias".into(),
            liquid_balance: liquid,
            vested_balance: 13,
            ..Default::default()
        },
    );
    world.state.main_token_supply = MainTokenSupplyState {
        total_supply: liquid + 120,
        circulating_supply: liquid,
        total_issued: liquid + 120,
        ..Default::default()
    };
    world
        .state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), 120);
    world.state.materials.insert("legacy-ore".into(), 2);
    world
}

#[test]
fn paid_upkeep_then_idle_warning_and_next_unfunded_claim_match_hot_in_one_tick() {
    let world = fixture(15);
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            let epoch = frame.claim_due_epoch();
            assert_eq!(epoch, 1);
            hot.state.time = frame.clock.time();
            let actual = hot.process_agent_claim_epochs().unwrap();
            let accepted = frame
                .contribute_nonterminal_claim_due(FIRST, MAX, |events, _| {
                    assert!(matches!(
                        events.first.value(),
                        DomainEvent::AgentClaimUpkeepSettled { .. }
                    ));
                    assert!(matches!(
                        events.followup.as_ref().unwrap().value(),
                        DomainEvent::AgentClaimIdleWarning { .. }
                    ));
                    Ok(true)
                })
                .unwrap()
                .unwrap()
                .unwrap();
            let second = frame
                .contribute_nonterminal_claim_due(SECOND, MAX, |events, _| {
                    assert!(matches!(
                        events.first.value(),
                        DomainEvent::AgentClaimEnteredGrace { .. }
                    ));
                    assert!(events.followup.is_none());
                    Ok(true)
                })
                .unwrap()
                .unwrap()
                .unwrap();
            let bodies = [
                accepted.first.value(),
                accepted.followup.as_ref().unwrap().value(),
                second.first.value(),
            ];
            assert_eq!(actual.len(), bodies.len());
            for (event, body) in actual.iter().zip(bodies) {
                assert_eq!(event.body, WorldEventBody::Domain(body.clone()));
            }
            frame
                .contribute(|ctx| {
                    for target in [FIRST, SECOND] {
                        assert_eq!(
                            frame.claims.latest(target, ctx)?.unwrap(),
                            &hot.state.agent_claims[target]
                        );
                    }
                    assert_eq!(
                        frame.claims.last_epoch(ctx)?,
                        hot.state.agent_claim_last_processed_epoch
                    );
                    assert_eq!(
                        frame.starter_claims.account(OWNER, ctx)?.unwrap(),
                        &hot.state.main_token_balances[OWNER]
                    );
                    assert_eq!(
                        frame.starter_claims.supply(ctx)?,
                        &hot.state.main_token_supply
                    );
                    assert_eq!(
                        frame.starter_claims.treasury(ECOSYSTEM, ctx)?,
                        hot.state.main_token_treasury_balances[ECOSYSTEM]
                    );
                    assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), 0);
                    let (compatibility, world) = frame.materials.projection(ctx)?.unwrap();
                    assert_eq!(compatibility, &hot.state.materials);
                    assert_eq!(
                        Some(world),
                        hot.state.material_ledgers.get(&MaterialLedgerId::World)
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn raw_alias_followup_replays_the_same_unmodified_raw_event_key_as_hot() {
    const ROSTER: &str = "a-roster";
    const SOURCE: &str = "b-selection";
    const REPLAY: &str = "c-event-target";
    const PUBLISH: &str = "d-embedded-write";
    let mut world = fixture(100);
    world.state.agent_claims.clear();
    for (outer, inner) in [(ROSTER, SOURCE), (SOURCE, REPLAY), (REPLAY, PUBLISH)] {
        world.state.agent_claims.insert(outer.into(), claim(inner));
    }
    world.state.agents.insert(
        REPLAY.into(),
        AgentCell::new(AgentState::new(REPLAY, GeoPos::new(0, 0, 0)), 0),
    );
    let mut recorded = world.clone();
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let history = hot.process_agent_claim_epochs().unwrap();
            let accepted = frame
                .contribute_nonterminal_claim_due(SOURCE, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap()
                .unwrap();
            let followup = accepted.followup.unwrap();
            assert!(
                matches!(accepted.first.value(), DomainEvent::AgentClaimUpkeepSettled { target_agent_id, .. } if target_agent_id == REPLAY)
            );
            assert!(
                matches!(followup.value(), DomainEvent::AgentClaimIdleWarning { target_agent_id, .. } if target_agent_id == REPLAY)
            );
            for (expected, actual) in history
                .iter()
                .zip([accepted.first.value(), followup.value()])
            {
                assert_eq!(expected.body, WorldEventBody::Domain(actual.clone()));
                recorded
                    .state
                    .apply_domain_event(actual, frame.clock.time())
                    .unwrap();
            }
            frame
                .contribute(|ctx| {
                    assert!(frame.claims.accepted_raw(SOURCE, ctx)?.is_none());
                    assert!(frame.claims.accepted_raw(REPLAY, ctx)?.is_none());
                    let (key, row) = frame.claims.accepted_raw(PUBLISH, ctx)?.unwrap();
                    assert_eq!(key, PUBLISH);
                    assert_eq!(row, &recorded.state.agent_claims[PUBLISH]);
                    // Follow-up replays raw REPLAY, replacing the earlier upkeep row.
                    assert_eq!(row.upkeep_paid_through_epoch, 0);
                    assert_eq!(row.idle_warning_emitted_at_epoch, Some(1));
                    assert_eq!(
                        frame
                            .starter_claims
                            .account(OWNER, ctx)?
                            .unwrap()
                            .liquid_balance,
                        90
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn funded_upkeep_before_ready_terminal_meets_no_gate_and_leaves_no_partial_effects() {
    let mut world = fixture(50);
    world
        .state
        .agent_claims
        .get_mut(FIRST)
        .unwrap()
        .release_ready_at_epoch = Some(1);
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, memory| {
            hot.state.time = frame.clock.time();
            let recorded = hot.process_agent_claim_epochs().unwrap();
            assert!(matches!(
                &recorded[0].body,
                WorldEventBody::Domain(DomainEvent::AgentClaimUpkeepSettled { .. })
            ));
            assert!(matches!(
                &recorded[1].body,
                WorldEventBody::Domain(DomainEvent::AgentClaimReleased { .. })
            ));
            let before = memory.used();
            let result = frame
                .contribute_nonterminal_claim_due(FIRST, MAX, |_, _| {
                    panic!("terminal path must not admit its preceding upkeep independently")
                })
                .unwrap();
            assert!(matches!(result, Err(ClaimTerminalDue::Release)));
            assert_eq!(memory.used(), before);
            frame
                .contribute(|ctx| {
                    assert!(frame.claims.accepted_raw(FIRST, ctx)?.is_none());
                    assert_eq!(frame.claims.last_epoch(ctx)?, 0);
                    assert!(frame.starter_claims.accepted_account(OWNER, ctx)?.is_none());
                    assert!(frame.materials.projection(ctx)?.is_none());
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn latest_target_activity_suppresses_warning_but_not_funded_upkeep() {
    let world = fixture(50);
    with_frame(
        world,
        || false,
        |frame, _| {
            frame
                .contribute_movement(FIRST, GeoPos::new(1, 0, 0))
                .unwrap();
            let kept = frame
                .contribute_nonterminal_claim_due(FIRST, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap()
                .unwrap();
            assert!(matches!(
                kept.first.value(),
                DomainEvent::AgentClaimUpkeepSettled { .. }
            ));
            assert!(kept.followup.is_none());
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.agents.read(FIRST, ctx)?.unwrap().last_active(),
                        frame.clock.time()
                    );
                    assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), 0);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn unpaid_upkeep_holds_in_existing_grace_before_ready_release() {
    let mut world = fixture(0);
    let claim = world.state.agent_claims.get_mut(FIRST).unwrap();
    claim.release_ready_at_epoch = Some(0);
    claim.grace_deadline_epoch = Some(1);
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            assert!(
                hot.prepared_next_agent_claim_event_for_test(FIRST, frame.clock.time())
                    .unwrap()
                    .is_none()
            );
            let result = frame
                .contribute_nonterminal_claim_due(FIRST, MAX, |_, _| panic!("no due body"))
                .unwrap();
            assert!(matches!(result, Ok(None)));
        },
    );
}

#[test]
fn exact_budget_and_final_cancellation_discard_both_due_bodies_and_money() {
    let exercise = |available: Option<usize>, maximum, cancel: bool| {
        let stopped = Cell::new(false);
        with_frame(
            fixture(50),
            || stopped.get(),
            |frame, memory| {
                let filler = available.map(|available| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let result =
                    frame.contribute_nonterminal_claim_due(FIRST, maximum, |events, ctx| {
                        assert!(events.followup.is_some());
                        at_gate = ctx.memory_budget().used() - before;
                        stopped.set(cancel);
                        Ok(cancel)
                    });
                assert_eq!(memory.used(), before);
                drop(filler);
                inspect_claim_rows(memory, |ctx| {
                    assert!(frame.claims.accepted_raw(FIRST, ctx)?.is_none());
                    assert_eq!(frame.claims.last_epoch(ctx)?, 0);
                    assert!(frame.starter_claims.accepted_account(OWNER, ctx)?.is_none());
                    assert!(frame.materials.projection(ctx)?.is_none());
                    Ok(())
                });
                (result.is_ok(), at_gate)
            },
        )
    };
    let (ok, exact) = exercise(None, MAX, false);
    assert!(ok && exact > 0);
    assert_eq!(exercise(Some(exact - 1), MAX, false), (false, 0));
    assert_eq!(exercise(None, 1, false), (false, 0));
    assert_eq!(exercise(None, MAX, true), (false, exact));
}

#[path = "paged_tick_claim_due_terminal_tests.rs"]
mod terminal;
