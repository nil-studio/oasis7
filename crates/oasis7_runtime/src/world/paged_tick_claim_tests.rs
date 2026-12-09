use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::{DomainEvent, RejectReason, WorldEventBody, agent_cell::AgentCell, world::World};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::agent_state::AgentState;
use std::cell::Cell;

const OWNER: &str = "owner";
const OTHER: &str = "other";
const TARGET: &str = "target\n\"scope";
const ALIAS: &str = "legacy-target-outer";
const MAX: usize = 1 << 20;

fn release(claimer: &str, target: &str) -> Action {
    Action::ReleaseAgentClaim {
        claimer_agent_id: claimer.into(),
        target_agent_id: target.into(),
    }
}

fn fixture(outer_key: &str) -> World {
    let mut world = World::new();
    world.governance_execution_policy.epoch_length_ticks = 1;
    for id in [OWNER, OTHER] {
        world.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
        );
    }
    let claim: AgentClaimState = serde_json::from_value(serde_json::json!({
        "target_agent_id": TARGET,
        "claim_owner_id": OWNER,
        "release_cooldown_epochs": u64::MAX,
        "locked_bond_amount": 61,
        "claim_bond_restricted_source_treasury_bucket_id": "legacy/refund",
        "control_source": {
            "acquisition_sequence": 4,
            "root_agent_id": OWNER,
            "player_id": "founder-player",
            "root_claimed_at": 0,
            "acquired_event_digest": "unchanged-source-digest",
        },
    }))
    .unwrap();
    world.state.agent_claims.insert(outer_key.into(), claim);
    world.state.materials.insert("legacy-ore".into(), 3);
    world
}

#[test]
fn native_paid_release_preserves_reject_order_and_uses_latest_duplicate_and_epoch() {
    let mut source = fixture(TARGET);
    for action in [
        release("absent", "missing-target"),
        release(OTHER, "missing-target"),
        release(OTHER, TARGET),
        release(OWNER, TARGET),
        release(OWNER, TARGET),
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
            for index in 0..5 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = frame
                    .contribute_claim_release(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                match (index, event.value()) {
                    (
                        0,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::AgentNotFound { agent_id },
                            ..
                        },
                    ) => assert_eq!(agent_id, "absent"),
                    (
                        1,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::RuleDenied { notes },
                            ..
                        },
                    ) => assert_eq!(
                        notes,
                        &["agent claim not found: target_agent_id=missing-target"]
                    ),
                    (
                        2,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::RuleDenied { notes },
                            ..
                        },
                    ) => assert_eq!(
                        notes,
                        &[format!(
                            "agent claim owner mismatch: target_agent_id={TARGET} owner={OWNER} claimer={OTHER}"
                        )]
                    ),
                    (
                        3,
                        DomainEvent::AgentClaimReleaseRequested {
                            requested_at_epoch,
                            ready_at_epoch,
                            ..
                        },
                    ) => {
                        assert_eq!(*requested_at_epoch, now);
                        assert_eq!(*ready_at_epoch, u64::MAX);
                        hot.state.apply_domain_event(event.value(), now).unwrap();
                    }
                    (
                        4,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::RuleDenied { notes },
                            ..
                        },
                    ) => assert!(notes[0].contains("release already requested: target=")),
                    _ => panic!("unexpected release outcome at {index}"),
                }
            }
            frame
                .contribute(|ctx| {
                    let (key, row) = frame.claims.accepted_release(TARGET, ctx)?.unwrap();
                    assert_eq!(key, TARGET);
                    assert_eq!(row, &hot.state.agent_claims[TARGET]);
                    assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), now);
                    assert_eq!(frame.agents.read(OTHER, ctx)?.unwrap().last_active(), 0);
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
                        frame
                            .materials
                            .raw_balance(&MaterialLedgerId::World, "legacy-ore", ctx)?,
                        3
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn paid_release_lends_legacy_install_key_instead_of_action_lookup_key() {
    let mut source = fixture(ALIAS);
    source.submit_action(release(OWNER, ALIAS));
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
                .contribute_claim_release(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
            hot.state.apply_domain_event(event.value(), now).unwrap();
            frame
                .contribute(|ctx| {
                    let (key, affected) = frame.claims.accepted_release(ALIAS, ctx)?.unwrap();
                    assert_eq!(key, TARGET);
                    assert_eq!(affected, &hot.state.agent_claims[TARGET]);
                    assert!(frame.claims.accepted_raw(ALIAS, ctx)?.is_none());
                    assert_eq!(
                        frame.claims.latest(ALIAS, ctx)?.unwrap(),
                        &hot.state.agent_claims[ALIAS]
                    );
                    assert!(
                        hot.state.agent_claims[ALIAS]
                            .release_requested_at_epoch
                            .is_none()
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn refused_cancelled_and_one_short_release_never_publish_claim_or_actor() {
    let exercise = |available: Option<usize>, cancel: bool| {
        let mut source = fixture(TARGET);
        source.submit_action(release(OWNER, TARGET));
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let _filler = available.map(|available| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let result = frame.contribute_claim_release(&front, MAX, |event, ctx| {
                    assert!(matches!(
                        event.value(),
                        DomainEvent::AgentClaimReleaseRequested { .. }
                    ));
                    at_gate = ctx.memory_budget().used() - before;
                    cancelled.set(cancel);
                    Ok(cancel)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.claims.rows.is_empty());
                if !cancel && result.is_ok() {
                    frame
                        .contribute(|ctx| {
                            assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), 0);
                            assert!(
                                frame
                                    .claims
                                    .latest(TARGET, ctx)?
                                    .unwrap()
                                    .release_requested_at_epoch
                                    .is_none()
                            );
                            Ok(())
                        })
                        .unwrap();
                }
                (result.is_ok(), at_gate)
            },
        )
    };
    let (ok, paid) = exercise(None, false);
    assert!(ok && paid > 0);
    assert_eq!(exercise(Some(paid - 1), false), (false, 0));
    assert_eq!(exercise(None, true), (false, paid));
}

#[test]
fn accepted_release_lends_organization_the_written_key() {
    use oasis7_world_state::world_rules::OrganizationActivityStage;
    let mut source = fixture(ALIAS);
    source.submit_action(release(OWNER, ALIAS));
    with_frame(
        source,
        || false,
        |frame, _| {
            let position = frame.organization.input_position();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let event = frame
                .contribute_claim_release(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            let loan = frame
                .organization_release_loan(event.value(), position)
                .unwrap()
                .unwrap();
            let OrganizationActivityStage::AgentClaim {
                key,
                row: Some(row),
            } = loan.stage()
            else {
                panic!("accepted raw claim");
            };
            assert_eq!(key, TARGET);
            assert_eq!(row.target_agent_id, TARGET);
            assert!(row.release_requested_at_epoch.is_some());
        },
    );
}
