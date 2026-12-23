use super::*;
use crate::{
    AgentClaimState, DomainEvent, GovernanceExecutionPolicy, MainTokenAccountBalance,
    MainTokenSupplyState, WorldEventBody,
    agent_cell::AgentCell,
    world::{
        World,
        capability_authorization_command_stage::IndexedCommandControl,
        paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work},
    },
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::agent_state::AgentState;

const OWNER: &str = "claim-owner";
const ORDER_FIRST: &str = "a-outer-alias";
const OTHER: &str = "b-retained-target";
const TERMINAL: &str = "z-terminal-target";
const EXTRA: &str = "c-paid-target";
const MAX: usize = 1 << 20;

fn raw_claim(target: &str) -> AgentClaimState {
    serde_json::from_value(serde_json::json!({
        "target_agent_id": target,
        "claim_owner_id": OWNER,
        "slot_index": 1,
        "upkeep_per_epoch": 10,
        "upkeep_paid_through_epoch": 0,
        "grace_epochs": 2,
        "idle_warning_epochs": 30,
        "forced_idle_reclaim_epochs": 70
    }))
    .unwrap()
}

fn fixture(grants_funded: bool) -> World {
    let mut world = World::new();
    world
        .set_governance_execution_policy(GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..Default::default()
        })
        .unwrap();
    for actor in [OWNER, OTHER, TERMINAL, EXTRA] {
        world.state.agents.insert(
            actor.into(),
            AgentCell::new(AgentState::new(actor, GeoPos::new(0, 0, 0)), 0),
        );
    }
    world
        .state
        .agent_claims
        .insert(ORDER_FIRST.into(), raw_claim(TERMINAL));
    world
        .state
        .agent_claims
        .insert(OTHER.into(), raw_claim(OTHER));
    let mut terminal = raw_claim(TERMINAL);
    terminal.release_ready_at_epoch = Some(1);
    terminal.locked_bond_amount = 20;
    terminal.claim_bond_locked_liquid_amount = 20;
    world.state.agent_claims.insert(TERMINAL.into(), terminal);
    world
        .state
        .agent_claim_acquisition_sequences
        .insert(TERMINAL.into(), 3);
    let amount = if grants_funded { 100 } else { 0 };
    world.state.main_token_balances.insert(
        OWNER.into(),
        MainTokenAccountBalance {
            account_id: OWNER.into(),
            liquid_balance: amount,
            ..Default::default()
        },
    );
    world.state.main_token_supply = MainTokenSupplyState {
        total_supply: 200,
        total_issued: 200,
        circulating_supply: amount,
        ..Default::default()
    };
    world
}

pub(in super::super::super) fn with_owned_frame(
    world: World,
    expect_abort: bool,
    run: impl FnOnce(TickFrame<'_, '_, '_, '_, Pages, Pages, fn() -> bool>),
) {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut sink = pages.clone();
    let owner = bootstrap(world, &pages);
    let owner = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        owner
            .bootstrap_effects(&mut sink, &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap()
    };
    let before_transaction = memory.used();
    let mut io = quota();
    let never_cancel: fn() -> bool = || false;
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, never_cancel).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let owner_metadata = owner.metadata();
    let owner_epoch = owner.state().world.state.agent_claim_last_processed_epoch;
    let frame = TickFrame::begin(&owner, &control).unwrap();
    run(frame);
    drop(control);
    if expect_abort {
        assert!(matches!(
            tx.contribute::<(), ExecutionError>(|_| panic!("aborted transaction accepted work")),
            Err(ExecutionError::Aborted)
        ));
    }
    // Control reads retain their charged entries until the enclosing overlay
    // drops, even when the child and its own reservations are already gone.
    drop(tx);
    drop(ctx);
    assert_eq!(memory.used(), before_transaction);
    assert_eq!(owner.metadata(), owner_metadata);
    assert_eq!(
        owner.state().world.state.agent_claim_last_processed_epoch,
        owner_epoch
    );
}

#[test]
fn complete_roster_uses_native_raw_order_tombstone_reload_and_new_paid_row() {
    let world = fixture(true);
    let mut hot = world.clone();
    let inserted = raw_claim(EXTRA);
    hot.state
        .agent_claims
        .insert(EXTRA.into(), inserted.clone());
    with_owned_frame(world, false, |mut frame| {
        hot.state.time = frame.clock.time();
        let actual = hot.process_agent_claim_epochs().unwrap();
        let update = frame
            .contribute(|ctx| {
                let row = super::super::reserve_claim_row(&inserted, MAX, ctx)?;
                frame.claims.prepare_due_row(row, None, ctx)
            })
            .unwrap();
        update.apply(&mut frame.claims);
        let mut events = Vec::new();
        let mut epochs = Vec::new();
        let frame = frame
            .contribute_claim_epochs(&[], MAX, |stage, _| {
                match stage {
                    ClaimRosterStage::Due(slot) => {
                        assert!(epochs.is_empty());
                        events.push(WorldEventBody::Domain(slot.first.value().clone()));
                        events.extend(
                            slot.followup
                                .iter()
                                .map(|body| WorldEventBody::Domain(body.value().clone())),
                        );
                    }
                    ClaimRosterStage::Epoch { previous, current } => {
                        epochs.push((previous, current))
                    }
                }
                Ok(true)
            })
            .unwrap();
        assert_eq!(epochs, [(0, 1)]);
        assert_eq!(
            events,
            actual
                .iter()
                .map(|row| row.body.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            matches!(&events[0], WorldEventBody::Domain(DomainEvent::AgentClaimUpkeepSettled { target_agent_id, .. }) if target_agent_id == TERMINAL)
        );
        assert!(matches!(
            &events[1],
            WorldEventBody::Domain(DomainEvent::AgentClaimReleased { .. })
        ));
        assert!(
            matches!(&events[2], WorldEventBody::Domain(DomainEvent::AgentClaimUpkeepSettled { target_agent_id, .. }) if target_agent_id == OTHER)
        );
        assert!(
            matches!(&events[3], WorldEventBody::Domain(DomainEvent::AgentClaimUpkeepSettled { target_agent_id, .. }) if target_agent_id == EXTRA)
        );
        frame
            .contribute(|ctx| {
                assert_eq!(
                    frame.claims.last_epoch(ctx)?,
                    hot.state.agent_claim_last_processed_epoch
                );
                assert!(frame.claims.latest(TERMINAL, ctx)?.is_none());
                assert_eq!(frame.claims.sequence(TERMINAL, ctx)?, 3);
                for target in [ORDER_FIRST, OTHER, EXTRA] {
                    assert_eq!(
                        frame.claims.latest(target, ctx)?.unwrap(),
                        &hot.state.agent_claims[target]
                    );
                }
                assert_eq!(
                    frame.starter_claims.account(OWNER, ctx)?.unwrap(),
                    &hot.state.main_token_balances[OWNER]
                );
                assert_eq!(
                    frame.agents.read(OWNER, ctx)?.unwrap().last_active(),
                    hot.state.agents[OWNER].last_active
                );
                Ok(())
            })
            .unwrap();
    });
}

#[test]
fn zero_event_epoch_publishes_marker_and_already_processed_epoch_calls_no_gate() {
    let base_world = fixture(false);
    for previous in [0, 1] {
        let mut world = base_world.clone();
        world.state.agent_claim_last_processed_epoch = previous;
        for row in world.state.agent_claims.values_mut() {
            row.release_ready_at_epoch = None;
            row.upkeep_paid_through_epoch = 1;
        }
        let mut hot = world.clone();
        with_owned_frame(world, false, |frame| {
            hot.state.time = frame.clock.time();
            assert!(hot.process_agent_claim_epochs().unwrap().is_empty());
            let mut markers = Vec::new();
            let frame = frame
                .contribute_claim_epochs(&[], MAX, |stage, _| {
                    match stage {
                        ClaimRosterStage::Due(_) => {
                            panic!("already current claims have no due event")
                        }
                        ClaimRosterStage::Epoch { previous, current } => {
                            markers.push((previous, current))
                        }
                    }
                    Ok(true)
                })
                .unwrap();
            assert_eq!(markers.len(), usize::from(previous == 0));
            if previous == 0 {
                assert_eq!(markers[0], (0, 1));
            }
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.claims.last_epoch(ctx)?,
                        hot.state.agent_claim_last_processed_epoch
                    );
                    assert!(frame.materials.projection(ctx)?.is_none());
                    Ok(())
                })
                .unwrap();
        });
    }
}

#[test]
fn atomic_due_roster_rejects_a_late_slot_or_marker_without_returning_a_partial_frame() {
    let base_world = fixture(true);
    for reject_marker in [false, true] {
        with_owned_frame(base_world.clone(), true, |frame| {
            let mut slots = 0;
            let mut markers = 0;
            let result = frame.contribute_claim_epochs(&[], MAX, |stage, _| {
                let accepted = match stage {
                    ClaimRosterStage::Due(slot) => {
                        slots += 1;
                        if slots == 1 {
                            assert!(slot.followup.is_some());
                        }
                        reject_marker || slots == 1
                    }
                    ClaimRosterStage::Epoch { .. } => {
                        markers += 1;
                        false
                    }
                };
                Ok(accepted)
            });
            assert!(matches!(result, Err(PagedActionError::Invalid(REFUSED))));
            assert_eq!(slots, 2);
            assert_eq!(markers, usize::from(reject_marker));
        });
    }
}

#[test]
fn roster_exact_storage_accepts_every_key_and_one_short_fails_before_any_gate() {
    let base_world = fixture(false);
    for short in [false, true] {
        let mut world = base_world.clone();
        for row in world.state.agent_claims.values_mut() {
            row.release_ready_at_epoch = None;
            row.upkeep_paid_through_epoch = 1;
        }
        let exact = world
            .state
            .agent_claims
            .values()
            .map(|row| size_of::<Box<str>>() + row.target_agent_id.len())
            .sum::<usize>();
        with_owned_frame(world, short, |frame| {
            let mut reached = false;
            let result =
                frame.contribute_claim_epochs(&[], exact - usize::from(short), |stage, _| {
                    assert!(matches!(stage, ClaimRosterStage::Epoch { current: 1, .. }));
                    reached = true;
                    Ok(true)
                });
            assert_eq!(reached, !short);
            if short {
                assert!(matches!(result, Err(PagedActionError::Invalid(CAPACITY))));
            } else {
                assert!(result.is_ok());
            }
        });
    }
}
