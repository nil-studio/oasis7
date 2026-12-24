use super::*;
use crate::agent_cell::AgentCell;
use crate::world::{
    World,
    capability_authorization_command_stage::IndexedCommandControl,
    paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{RejectReason, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_world_state::{
    agent_state::AgentState, world::governance_vote_transition::VoteReplayRead,
};
use std::cell::Cell;

const VOTER: &str = "voter";
const PROPOSAL: &str = "activity";
const MAXIMUM: usize = 1 << 20;
const POOL_SIZE: usize = 256 << 20;

fn world(votes: &[(&str, u32)]) -> World {
    electorate(votes, false)
}

fn electorate(votes: &[(&str, u32)], peer: bool) -> World {
    let mut world = World::new();
    if peer {
        world.state.agents.insert(
            "peer".into(),
            AgentCell::new(AgentState::new("peer", GeoPos::new(1, 0, 0)), 0),
        );
    }
    world.state.agents.insert(
        VOTER.into(),
        AgentCell::new(AgentState::new(VOTER, GeoPos::new(0, 0, 0)), 0),
    );
    world
        .state
        .apply_domain_event(
            &DomainEvent::GovernanceProposalOpened {
                proposer_agent_id: VOTER.into(),
                proposal_key: PROPOSAL.into(),
                title: "activity vote".into(),
                description: String::new(),
                options: vec!["yes".into(), "no".into()],
                voting_window_ticks: 12,
                closes_at: 12,
                quorum_weight: 1,
                pass_threshold_bps: 5_000,
            },
            0,
        )
        .unwrap();

    for &(option, weight) in votes {
        world.submit_action(Action::CastGovernanceVote {
            voter_agent_id: VOTER.into(),
            proposal_key: format!("  {PROPOSAL}  "),
            option: option.into(),
            weight,
        });
    }
    world
}

fn with_frame<'cancel, C: FnMut() -> bool + 'cancel, T>(
    world: World,
    cancelled: C,
    run: impl FnOnce(
        &mut TickFrame<'_, '_, '_, '_, Pages, Pages, Box<dyn FnMut() -> bool + 'cancel>>,
        &MemoryBudget,
    ) -> T,
) -> T {
    let memory = MemoryBudget::new(POOL_SIZE, 0).unwrap();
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
    let mut io = quota();
    let cancelled: Box<dyn FnMut() -> bool + 'cancel> = Box::new(cancelled);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancelled).unwrap();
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
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    run(&mut frame, &memory)
}

#[test]
fn gameplay_vote_replaces_same_tick_ballot_and_matches_native_hot() {
    let mut world = world(&[(" yes ", 3), ("yes", 7), ("no", 4), ("absent", 2)]);
    world.chain_resource_manifest.world_id = "native-vote-world".into();
    world.chain_resource_manifest.chain_id = "native-vote-chain".into();
    world.chain_resource_manifest.genesis_ref = Some("c".repeat(64));
    world
        .state
        .governance_votes
        .get_mut(PROPOSAL)
        .unwrap()
        .proposal_key = "legacy-inner-proposal".into();
    let original_votes = world.state.governance_votes.clone();
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, memory| {
            hot.state.time = frame.clock.time();
            for ordinal in 0..4 {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                assert_eq!(
                    matches!(
                        &expected,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ),
                    ordinal == 3,
                );
                let before = memory.used();
                let discarded = frame
                    .contribute_gameplay_vote(&front, None, MAXIMUM, |body, _| {
                        assert_eq!(expected, WorldEventBody::Domain(body.value().clone()));
                        Ok(false)
                    })
                    .unwrap();
                assert!(discarded.is_none());
                assert_eq!(memory.used(), before);

                let event = frame
                    .contribute_gameplay_vote(&front, None, MAXIMUM, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                hot.state
                    .apply_domain_event(event.value(), hot.state.time)
                    .unwrap();

                frame
                    .contribute(|ctx| {
                        let latest = VoteRead {
                            agents: &frame.agents,
                            votes: &frame.gameplay_votes,
                            proposals: &frame.gameplay_proposals,
                            proposal: None,
                        };
                        let mut read = ReplayRead {
                            latest: &latest,
                            ctx,
                        };
                        let hot_row = &hot.state.governance_votes[PROPOSAL];
                        assert_eq!(
                            read.ballot(PROPOSAL, VOTER)?,
                            hot_row.votes_by_agent.get(VOTER)
                        );
                        assert_eq!(read.total_weight(PROPOSAL)?, hot_row.total_weight);
                        for option in ["no", "yes"] {
                            assert_eq!(
                                read.tally(PROPOSAL, option)?,
                                hot_row.tallies.get(option).copied()
                            );
                        }
                        assert_eq!(
                            frame.agents.read(VOTER, read.ctx)?.unwrap().last_active(),
                            hot.state.agents[VOTER].last_active
                        );
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            }
            let row = &frame.gameplay_votes.rows[PROPOSAL];
            assert_eq!(row.tallies["no"].value, Some(4));
            assert_eq!(row.tallies["yes"].value, None);
            assert_eq!(row.updated_at, frame.clock.time());
            assert_eq!(frame.gameplay_votes.base.governance_votes, original_votes);
        },
    );
}

#[test]
fn gameplay_vote_reads_latest_proposal_and_rejects_before_weight() {
    let world = world(&[("unknown option", 0)]);
    let mut closed = world.state.governance_proposals[PROPOSAL].clone();
    closed.status = crate::GovernanceProposalStatus::Passed;
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let outside_frame = MemoryBudget::new(MAXIMUM, 0).unwrap();
            let evidence = |pool: &MemoryBudget| {
                pool.reserve(
                    size_of::<GameplayProposalEvidence<'_>>(),
                    MemoryClass::Ordinary,
                )
                .unwrap()
                .retain(GameplayProposalEvidence {
                    outer_key: PROPOSAL,
                    proposal: &closed,
                })
            };
            let hint = evidence(memory);
            let event = frame
                .contribute_gameplay_vote(&front, Some(hint), MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(
                matches!(event.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes == &["governance proposal is not open: activity"])
            );
            assert!(frame.gameplay_votes.rows.is_empty());

            let foreign = evidence(&outside_frame);
            assert_gameplay_votes_err(
                &frame.contribute_gameplay_vote(&front, Some(foreign), MAXIMUM, |_, _| {
                    panic!("foreign proposal cannot reach the event gate")
                }),
                "frame .contribute_gameplay_vote(&front, Some(foreign), MAXIMUM, |_, _...",
            );
            assert_eq!(outside_frame.used(), 0);
            assert!(frame.gameplay_votes.rows.is_empty());
        },
    );
}

#[test]
fn gameplay_vote_child_refunds_exact_capacity_and_final_cancellation() {
    let run = |available: Option<usize>| {
        with_frame(
            world(&[("yes", 3)]),
            || false,
            |frame, memory| {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let filler = available.map(|left| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - left, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut peak = 0;
                let result = frame.contribute_gameplay_vote(&front, None, MAXIMUM, |event, ctx| {
                    assert!(matches!(
                        event.value(),
                        DomainEvent::GovernanceVoteCast { .. }
                    ));
                    peak = ctx.memory_budget().used() - before;
                    Ok(false)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.gameplay_votes.rows.is_empty());
                drop(filler);
                (result.is_ok(), peak)
            },
        )
    };
    let (ok, peak) = run(None);
    assert!(ok && peak > 1);
    assert_eq!(run(Some(peak)), (true, peak));
    assert_eq!(run(Some(peak - 1)), (false, 0));

    let cancelled = Cell::new(false);
    with_frame(
        world(&[("yes", 3)]),
        || cancelled.get(),
        |frame, memory| {
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let before = memory.used();
            let result = frame.contribute_gameplay_vote(&front, None, MAXIMUM, |_, _| {
                cancelled.set(true);
                Ok(true)
            });
            assert_gameplay_votes_err(&result, "result");
            assert_eq!(memory.used(), before);
            assert!(frame.gameplay_votes.rows.is_empty());
            assert_eq!(frame.gameplay_votes.base.agents[VOTER].last_active, 0);
        },
    );
}

#[test]
fn gameplay_vote_uses_one_latest_new_proposal_for_admission_and_replay() {
    let mut world = world(&[("yes", 3)]);
    let newly_opened = world.state.governance_proposals.remove(PROPOSAL).unwrap();
    let initialized_votes = world.state.governance_votes.remove(PROPOSAL).unwrap();
    assert!(initialized_votes.votes_by_agent.is_empty());
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let proposal = memory
                .reserve(
                    size_of::<GameplayProposalEvidence<'_>>(),
                    MemoryClass::Ordinary,
                )
                .unwrap()
                .retain(GameplayProposalEvidence {
                    outer_key: PROPOSAL,
                    proposal: &newly_opened,
                });
            let event = frame
                .contribute_gameplay_vote(&front, Some(proposal), MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(event.value(), DomainEvent::GovernanceVoteCast {
            proposal_key, weight: 3, ..
        } if proposal_key == PROPOSAL));
            assert_eq!(frame.gameplay_votes.rows[PROPOSAL].total_weight, 3);
            assert!(frame.gameplay_votes.base.governance_proposals.is_empty());
            assert!(frame.gameplay_votes.base.governance_votes.is_empty());
        },
    );
}

#[test]
fn vote_root_precharges_both_nested_edit_vectors_before_borrowing() {
    use super::super::claims::root::Edit;
    use oasis7_world_state::state::TickVoteRow;

    let exact = size_of::<TickVoteRow<'_>>()
        + size_of::<Edit<'_, GovernanceVoteBallotState>>()
        + size_of::<Edit<'_, u64>>();
    for maximum in [exact, exact - 1] {
        with_frame(
            world(&[("yes", 3)]),
            || false,
            |frame, memory| {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let event = frame
                    .contribute_gameplay_vote(&front, None, MAXIMUM, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert!(matches!(
                    event.value(),
                    DomainEvent::GovernanceVoteCast { .. }
                ));
                let before = memory.used();
                let projected = frame.contribute(|ctx| {
                    frame
                        .gameplay_votes
                        .project(&frame.base.state, maximum, ctx)
                });
                if maximum == exact {
                    let edits = projected.unwrap().unwrap();
                    assert_eq!(edits.rows.len(), 1);
                    assert_eq!(edits.rows[0].ballots.len(), 1);
                    assert_eq!(edits.rows[0].tallies.len(), 1);
                    assert_eq!(memory.used() - before, exact);
                } else {
                    assert_gameplay_votes_err(&projected, "projected");
                }
                assert_eq!(memory.used(), before);
            },
        );
    }
}

fn tied_world(time: u64, votes: &[(&str, u32)]) -> World {
    let mut source = electorate(votes, true);
    source.state.time = time;
    for (voter, option) in [(VOTER, "no"), ("peer", "yes")] {
        source
            .state
            .apply_domain_event(
                &DomainEvent::GovernanceVoteCast {
                    voter_agent_id: voter.into(),
                    proposal_key: PROPOSAL.into(),
                    option: option.into(),
                    weight: 3,
                },
                time,
            )
            .unwrap();
    }
    source
}

#[test]
fn paid_finalization_reads_the_last_due_ballot_and_native_tie_order() {
    let mut source = tied_world(11, &[("yes", 2)]);
    source.chain_resource_manifest.world_id = "vote-tail-world".into();
    source.chain_resource_manifest.chain_id = "vote-tail-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
    for key in ["first", "second", "tomorrow"] {
        let mut proposal = source.state.governance_proposals[PROPOSAL].clone();
        proposal.proposal_key = key.into();
        if key == "tomorrow" {
            proposal.closes_at = 13;
        }
        source
            .state
            .governance_proposals
            .insert(key.into(), proposal);
    }
    let mut retained = source.state.governance_votes[PROPOSAL].clone();
    retained.proposal_key = "second".into();
    source
        .state
        .governance_votes
        .insert("second".into(), retained);
    let mut hot = source.clone();
    super::super::build_factory::tests::with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            assert_eq!(hot.state.time, 12);
            let expected_tie = hot.prepared_governance_finalization_events_for_test(12);
            let tie = frame
                .prepare_gameplay_finalization(PROPOSAL, MAXIMUM)
                .unwrap()
                .unwrap();
            assert_eq!(tie.value(), &expected_tie[0]);
            assert!(matches!(
                tie.value(),
                DomainEvent::GovernanceProposalFinalized { winning_option: Some(option), winning_weight: 3, total_weight: 6, passed: true, .. }
                    if option == "no"
            ));

            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let event = hot.action_to_event(&front.original).unwrap();
            let accepted = frame
                .contribute_gameplay_vote(&front, None, MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(event, WorldEventBody::Domain(accepted.value().clone()));
            hot.state
                .apply_domain_event(accepted.value(), hot.state.time)
                .unwrap();
            let expected = hot.prepared_governance_finalization_events_for_test(12);
            let actual = frame
                .prepare_gameplay_finalization(PROPOSAL, MAXIMUM)
                .unwrap()
                .unwrap();
            assert_eq!(actual.value(), &expected[0]);
            assert!(matches!(
                actual.value(),
                DomainEvent::GovernanceProposalFinalized { winning_option: Some(option), winning_weight: 5, total_weight: 5, passed: true, .. }
                    if option == "yes"
            ));
            assert!(
                frame
                    .prepare_gameplay_finalization("none", MAXIMUM)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(expected.len(), 3);
            for event in expected {
                hot.append_event(WorldEventBody::Domain(event), None)
                    .unwrap();
            }
            frame.publish_gameplay_finalizations(MAXIMUM).unwrap();
            frame.publish_gameplay_finalizations(MAXIMUM).unwrap();
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), hot.journal.events.len());
            for (index, expected) in hot.journal.events.iter().enumerate() {
                assert_eq!(
                    stage
                        .clone_private_tick_event(frame.control, index, MAXIMUM)
                        .unwrap()
                        .value(),
                    expected
                );
            }
            assert_eq!(
                &*frame.prefix_state_root(8 << 20).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
            assert!(!hot.state.governance_votes.contains_key("first"));
            assert_eq!(hot.state.governance_votes["second"].last_updated_at, 12);
            assert!(
                frame
                    .prepare_gameplay_finalization(PROPOSAL, MAXIMUM)
                    .unwrap()
                    .is_none()
            );
        },
    );
}

#[test]
fn paid_finalization_matches_native_deadline_quorum_and_threshold() {
    for (now, quorum, threshold, expected) in [
        (11, 1, 5_000, None),
        (12, 6, 5_000, Some(true)),
        (12, 7, 5_000, Some(false)),
        (13, 6, 5_001, Some(false)),
    ] {
        let mut source = tied_world(now - 1, &[]);
        let proposal = source.state.governance_proposals.get_mut(PROPOSAL).unwrap();
        proposal.quorum_weight = quorum;
        proposal.pass_threshold_bps = threshold;
        let hot = source.prepared_governance_finalization_events_for_test(now);
        super::super::build_factory::tests::with_frame(
            source,
            || false,
            |frame, _| {
                let actual = frame
                    .prepare_gameplay_finalization(PROPOSAL, MAXIMUM)
                    .unwrap();
                assert_eq!(actual.as_ref().map(|event| event.value()), hot.first());
                assert_eq!(
                    actual.as_ref().map(|event| {
                        let DomainEvent::GovernanceProposalFinalized { passed, .. } = event.value()
                        else {
                            panic!("expected governance finalization")
                        };
                        *passed
                    }),
                    expected
                );
            },
        );
    }
}

fn assert_gameplay_votes_err<T, E: std::fmt::Debug>(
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
