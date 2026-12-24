use super::super::build_factory::tests::with_frame;
use super::{CausedBy, ControlPageContext, GovernanceProposalStatus, MemoryClass};
use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
use oasis7_agent_api::world_action::GeoPos;

const MAX: usize = 1 << 20;

fn request(proposer: &str, title: &str) -> Action {
    Action::OpenGovernanceProposal {
        proposer_agent_id: proposer.into(),
        proposal_key: " governance ".into(),
        title: title.into(),
        description: " details ".into(),
        options: vec![
            " later ".into(),
            "first".into(),
            " ".into(),
            "first ".into(),
        ],
        voting_window_ticks: 20,
        quorum_weight: 5,
        pass_threshold_bps: 9_000,
    }
}

#[test]
fn original_proposal_admission_is_identical_under_the_paid_tick_clock() {
    let mut source = World::new();
    source.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
    );
    source.submit_action(request("absent", ""));
    source.submit_action(request("actor", ""));
    source.submit_action(request("actor", " title "));
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            for index in 0..3 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let event = frame
                    .prepare_gameplay_open_proposal(&front, None, MAX)
                    .unwrap()
                    .unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                assert_eq!(WorldEventBody::Domain(event.value().clone()), expected);
                if index == 2 {
                    assert!(matches!(
                        event.value(),
                        DomainEvent::GovernanceProposalOpened { proposal_key, options, closes_at, .. }
                            if proposal_key == "governance" && options == &["first", "later"]
                                && *closes_at == frame.clock.time() + 20
                    ));
                }
            }
        },
    );
}

#[test]
fn staged_gameplay_proposal_initializes_its_native_vote_row_and_lends_the_electorate() {
    let mut source = World::new();
    source.chain_resource_manifest.world_id = "gameplay-proposal-world".into();
    source.chain_resource_manifest.chain_id = "gameplay-proposal-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
    source.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
    );
    source.submit_action(request("actor", "title"));
    source.submit_action(request("actor", "duplicate"));
    source.submit_action(Action::CastGovernanceVote {
        voter_agent_id: "actor".into(),
        proposal_key: "governance".into(),
        option: "first".into(),
        weight: 3,
    });
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, memory| {
            hot.state.time = frame.clock.time();
            for index in 0..3 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let actual = if index < 2 {
                    frame
                        .contribute_gameplay_open_proposal(&front, None, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap()
                } else {
                    use super::super::gameplay_votes::GameplayProposalEvidence;
                    let mut stale = hot.state.governance_proposals["governance"].clone();
                    stale.status = GovernanceProposalStatus::Passed;
                    let hint = memory
                        .reserve(
                            size_of::<GameplayProposalEvidence<'_>>(),
                            MemoryClass::Ordinary,
                        )
                        .unwrap()
                        .retain(GameplayProposalEvidence {
                            outer_key: "governance",
                            proposal: &stale,
                        });
                    frame
                        .contribute_gameplay_vote(&front, Some(hint), MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap()
                };
                match (index, actual.value()) {
                    (0, DomainEvent::GovernanceProposalOpened { .. })
                    | (2, DomainEvent::GovernanceVoteCast { .. }) => {
                        hot.state
                            .apply_domain_event(actual.value(), hot.state.time)
                            .unwrap();
                    }
                    (1, DomainEvent::ActionRejected { .. }) => {}
                    _ => panic!("unexpected native proposal or vote result"),
                }
                assert_eq!(WorldEventBody::Domain(actual.value().clone()), expected);
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            }
        },
    );
}

#[test]
fn selected_ballots_match_hot_journal_mailbox_and_root() {
    exercise_gameplay_fifo(false);
}

#[test]
fn selected_gameplay_open_and_vote_match_hot_journal_mailbox_and_root() {
    exercise_gameplay_fifo(true);
}

fn exercise_gameplay_fifo(open: bool) {
    use super::super::rule_frame::TickRulePrefix;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    let mut source = World::new();
    source.chain_resource_manifest.world_id = "gameplay-vote-world".into();
    source.chain_resource_manifest.chain_id = "gameplay-vote-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
    source.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
    );
    source.submit_action(Action::MoveAgent {
        agent_id: "actor".into(),
        to: GeoPos::new(2, 0, 0),
    });
    let override_action = if open {
        source.submit_action(request("actor", "Duplicate"));
        request("actor", "Original")
    } else {
        source
            .state
            .apply_domain_event(
                &DomainEvent::GovernanceProposalOpened {
                    proposer_agent_id: "actor".into(),
                    proposal_key: "governance".into(),
                    title: "Original".into(),
                    description: String::new(),
                    options: vec!["first".into(), "later".into()],
                    voting_window_ticks: 20,
                    closes_at: 20,
                    quorum_weight: 5,
                    pass_threshold_bps: 9000,
                },
                0,
            )
            .unwrap();
        Action::CastGovernanceVote {
            voter_agent_id: "actor".into(),
            proposal_key: "governance".into(),
            option: "first".into(),
            weight: 1,
        }
    };
    // Native proposal setup reconciles compatibility materials. Seed the
    // mismatch afterwards so the first overridden action actually sees it.
    use oasis7_agent_api::world_action::MaterialLedgerId;
    source.state.materials.insert("old-ore".into(), 8);
    source.state.material_ledgers.insert(
        MaterialLedgerId::World,
        [("current-ore".into(), 13)].into_iter().collect(),
    );
    for (option, weight) in [("first", 3), ("unknown", 3), ("later", 2)] {
        source.submit_action(Action::CastGovernanceVote {
            voter_agent_id: "actor".into(),
            proposal_key: "governance".into(),
            option: option.into(),
            weight,
        });
    }
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-gameplay-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            let count = if open { 5 } else { 4 };
            for index in 0..count {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = if index == 0 {
                    let settled = frame
                        .settle_rule_override_for_test(
                            &front,
                            override_action.clone(),
                            &treasury,
                            MAX,
                        )
                        .unwrap();
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: override_action.clone(),
                        },
                        Some(CausedBy::Action(front.original.id)),
                    )
                    .unwrap();
                    settled
                } else {
                    frame
                        .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                        .unwrap_or_else(|_| panic!("native Gameplay Rule admission"))
                };
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let body = hot.action_to_event(selected).unwrap();
                assert!(matches!(
                    (open, index, &body),
                    (
                        true,
                        0,
                        WorldEventBody::Domain(DomainEvent::GovernanceProposalOpened { .. })
                    ) | (
                        true,
                        1 | 3,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ) | (
                        true,
                        2 | 4,
                        WorldEventBody::Domain(DomainEvent::GovernanceVoteCast { .. })
                    ) | (
                        false,
                        2,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ) | (
                        false,
                        0 | 1 | 3,
                        WorldEventBody::Domain(DomainEvent::GovernanceVoteCast { .. })
                    )
                ));
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let event_index = hot.journal.events.len();
                let id = hot
                    .append_event(body, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let mut published = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                if index == 0 {
                    assert_eq!(hot.state.materials["old-ore"], 8);
                    assert_eq!(
                        hot.state.material_ledgers[&MaterialLedgerId::World]["current-ore"],
                        13
                    );
                    assert!(
                        frame
                            .contribute(|ctx| frame
                                .materials
                                .projection(ctx)
                                .map(|value| value.is_none()))
                            .unwrap()
                    );
                }
                assert_eq!(published.result().id, id);
                assert_eq!(published.result().index, event_index);
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(stage.private_event_count(), hot.journal.events.len());
                for (index, expected) in hot.journal.events.iter().enumerate() {
                    assert_eq!(
                        stage
                            .clone_private_tick_event(frame.control, index, MAX)
                            .unwrap()
                            .value(),
                        expected
                    );
                }
                frame
                    .contribute(|ctx| {
                        let actor = frame.agents.read("actor", ctx)?.unwrap();
                        let mailbox = &hot.state.agents["actor"].mailbox;
                        assert_eq!(actor.mailbox().len(ctx)?, mailbox.len());
                        for (index, expected) in mailbox.iter().enumerate() {
                            assert_eq!(actor.mailbox().get(index, ctx)?, Some(expected));
                        }
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut published,
                            prefix(),
                            &mut worker,
                            MAX
                        )
                        .unwrap_or_else(|_| panic!("native Gameplay PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, published, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native Gameplay PostAction")),
                    0
                );
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            }
        },
    );
}
