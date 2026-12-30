//! #11606: compare the real council reducer with quotes and the native close.
//! Only committed proposal and ballot events cross the test boundary. The
//! guest never receives a native tally, finalization or projected outcome.
use super::World;
use crate::{Action, DomainEvent, WorldEvent, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;

const KEY: &str = "council";
type Ballot = (&'static str, &'static str, u32);

struct Case {
    votes: &'static [Ballot],
    quorum: u64,
    threshold: u16,
    winner: Option<&'static str>,
    weight: u64,
    total: u64,
    passed: bool,
}

fn cases() -> [Case; 6] {
    const TIE: &[Ballot] = &[("a", "yes", 3), ("b", "no", 3)];
    const RECAST: &[Ballot] = &[("a", "no", 3), ("b", "no", 2), ("a", "yes", 4)];
    [
        Case {
            votes: &[],
            quorum: 1,
            threshold: 5000,
            winner: None,
            weight: 0,
            total: 0,
            passed: false,
        },
        Case {
            votes: TIE,
            quorum: 6,
            threshold: 5000,
            winner: Some("no"),
            weight: 3,
            total: 6,
            passed: true,
        },
        Case {
            votes: TIE,
            quorum: 7,
            threshold: 5000,
            winner: Some("no"),
            weight: 3,
            total: 6,
            passed: false,
        },
        Case {
            votes: RECAST,
            quorum: 6,
            threshold: 6666,
            winner: Some("yes"),
            weight: 4,
            total: 6,
            passed: true,
        },
        Case {
            votes: RECAST,
            quorum: 6,
            threshold: 6667,
            winner: Some("yes"),
            weight: 4,
            total: 6,
            passed: false,
        },
        Case {
            votes: &[("a", "yes", 100), ("a", "yes", 100)],
            quorum: 100,
            threshold: 10000,
            winner: Some("yes"),
            weight: 100,
            total: 100,
            passed: true,
        },
    ]
}

fn native_inputs(case: &Case) -> (u64, Vec<WorldEvent>) {
    let mut hot = World::new();
    for (id, x) in [("a", 0), ("b", 1)] {
        hot.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(x, 0, 0),
        });
    }
    hot.step().unwrap();
    hot.submit_action(Action::OpenGovernanceProposal {
        proposer_agent_id: "a".into(),
        proposal_key: KEY.into(),
        title: "Council".into(),
        description: "Council fixture".into(),
        options: vec!["yes".into(), "no".into()],
        voting_window_ticks: 8,
        quorum_weight: case.quorum,
        pass_threshold_bps: case.threshold,
    });
    hot.step().unwrap();
    let deadline = hot.state().governance_proposals[KEY].closes_at;
    for (index, &(actor, option, weight)) in case.votes.iter().enumerate() {
        let quote = hot
            .governance_vote_quote(KEY, actor, option, weight)
            .unwrap();
        assert_eq!(quote.actor_vote_weight, weight);
        assert_eq!(quote.closes_at_tick, deadline);
        if index + 1 == case.votes.len() {
            assert_eq!(
                quote.likely_outcome_after_action == "passed",
                case.passed && case.winner == Some(option)
            );
        }
        hot.submit_action(Action::CastGovernanceVote {
            voter_agent_id: actor.into(),
            proposal_key: KEY.into(),
            option: option.into(),
            weight,
        });
        hot.step().unwrap();
        let next = hot
            .governance_vote_quote(KEY, actor, option, weight)
            .unwrap();
        assert_eq!(
            next.likely_outcome_before_action,
            quote.likely_outcome_after_action
        );
    }
    assert!(
        hot.prepared_governance_finalization_events_for_test(deadline - 1)
            .is_empty()
    );
    assert_eq!(
        hot.prepared_governance_finalization_events_for_test(deadline),
        [DomainEvent::GovernanceProposalFinalized {
            proposal_key: KEY.into(),
            winning_option: case.winner.map(str::to_owned),
            winning_weight: case.weight,
            total_weight: case.total,
            passed: case.passed,
        }]
    );
    let events: Vec<_> = hot
        .journal()
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(
                    DomainEvent::GovernanceProposalOpened { .. }
                        | DomainEvent::GovernanceVoteCast { .. }
                )
            )
        })
        .cloned()
        .collect();
    assert_eq!(events.len(), 1 + case.votes.len());
    for (event, &(actor, option, weight)) in events[1..].iter().zip(case.votes) {
        assert_eq!(
            event.body,
            WorldEventBody::Domain(DomainEvent::GovernanceVoteCast {
                voter_agent_id: actor.into(),
                proposal_key: KEY.into(),
                option: option.into(),
                weight,
            })
        );
    }
    (deadline, events)
}

#[test]
fn council_quotes_and_native_close_match_ballot_vectors() {
    for case in cases() {
        native_inputs(&case);
    }
}

// Like the M5 bootstrap suite, this requires materialized built-in artifacts.
// tier_full(wasm_fixture): Load the materialized M5 governance council artifact for Wasmtime.
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn council_wasmtime_replays_ballots_and_finalizes_once_at_deadline() {
    use super::{
        M5_BOOTSTRAP, M5_GAMEPLAY_GOVERNANCE_MODULE_ID as ID, ModuleChangeSet,
        ensure_bootstrap_module,
    };
    use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
    use serde_json::json;

    let mut base = World::new();
    let council = M5_BOOTSTRAP
        .iter()
        .find(|module| module.module_id == ID)
        .unwrap();
    let bytes = base
        .load_builtin_wasm_artifact_for_module("m5", ID)
        .unwrap();
    let hash = crate::util::sha256_hex(&bytes);
    assert!(
        crate::m5_builtin_manifest_hash_tokens(ID)
            .unwrap()
            .contains(&hash)
    );
    let mut changes = ModuleChangeSet::default();
    ensure_bootstrap_module(&mut base, &mut changes, council, &bytes).unwrap();
    base.apply_module_changes_for_test(0, &changes, "bootstrap")
        .unwrap();
    let mut exec =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    for case in cases() {
        let (deadline, events) = native_inputs(&case);
        let mut guest = base.clone();
        for event in &events {
            guest.state.time = event.time;
            assert_eq!(guest.route_event_to_modules(event, &mut exec).unwrap(), 1);
        }
        // A fresh executor must recover the ballot state from the caller.
        let mut resumed =
            WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
        for now in [deadline - 1, deadline, deadline + 1] {
            guest.state.time = now;
            let start = guest.journal().events.len();
            assert_eq!(guest.route_tick_to_modules(&mut resumed).unwrap(), 1);
            assert_eq!(guest.module_tick_schedule.get(ID), Some(&(now + 1)));
            let emitted: Vec<_> = guest.journal().events[start..]
                .iter()
                .filter_map(|event| match &event.body {
                    WorldEventBody::ModuleEmitted(emit) => Some(emit),
                    WorldEventBody::ModuleCallFailed(error) => panic!("council failed: {error:?}"),
                    _ => None,
                })
                .collect();
            if now != deadline {
                assert!(emitted.is_empty());
                continue;
            }
            let [emit] = emitted.as_slice() else {
                panic!("expected one council directive: {emitted:?}")
            };
            assert_eq!(emit.module_id, ID);
            assert_eq!(emit.kind, "gameplay.lifecycle.directives");
            let mut directive = json!({
                "type":"governance_finalize",
                "proposal_key":KEY,
                "winning_weight":case.weight,
                "total_weight":case.total,
                "passed":case.passed,
            });
            if let Some(winner) = case.winner {
                directive["winning_option"] = json!(winner);
            }
            assert_eq!(emit.payload, json!({"directives":[directive]}));
        }
    }
}

// tier_full(wasm_fixture): Run a live read against a materialized M5 council.
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn active_council_quotes_a_recast_without_committing_the_projection() {
    use super::{
        M5_BOOTSTRAP, M5_GAMEPLAY_GOVERNANCE_MODULE_ID as ID, ModuleChangeSet,
        ensure_bootstrap_module,
    };
    use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};

    let mut world = World::new();
    for (id, x) in [("a", 0), ("b", 1)] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(x, 0, 0),
        });
    }
    world.step().unwrap();
    let council = M5_BOOTSTRAP.iter().find(|m| m.module_id == ID).unwrap();
    let bytes = world
        .load_builtin_wasm_artifact_for_module("m5", ID)
        .unwrap();
    let hash = crate::util::sha256_hex(&bytes);
    let mut changes = ModuleChangeSet::default();
    ensure_bootstrap_module(&mut world, &mut changes, council, &bytes).unwrap();
    world
        .apply_module_changes_for_test(0, &changes, "bootstrap")
        .unwrap();
    let mut exec =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    world.submit_action(Action::OpenGovernanceProposal {
        proposer_agent_id: "a".into(),
        proposal_key: KEY.into(),
        title: "Council".into(),
        description: "Council fixture".into(),
        options: vec!["yes".into(), "no".into()],
        voting_window_ticks: 8,
        quorum_weight: 6,
        pass_threshold_bps: 6666,
    });
    world.step_with_modules(&mut exec).unwrap();
    let cast = |id: &str, option: &str, weight| Action::CastGovernanceVote {
        voter_agent_id: id.into(),
        proposal_key: KEY.into(),
        option: option.into(),
        weight,
    };
    world.submit_action(cast("a", "no", 3));
    world.submit_action(cast("b", "no", 2));
    world.step_with_modules(&mut exec).unwrap();
    let snapshot = world.snapshot();
    let journal = world.journal().clone();
    let quote = |w: &World| w.governance_vote_quote(KEY, "a", "yes", 4);
    let projection = quote(&world).unwrap();
    assert_eq!(projection.likely_outcome_before_action, "rejected");
    assert_eq!(projection.likely_outcome_after_action, "passed");
    assert_eq!(world.snapshot(), snapshot);
    assert_eq!(world.journal(), &journal);

    // Native tallies alone would still produce a valid quote in each case.
    let mut broken = world.clone();
    broken.module_artifact_bytes.remove(&hash);
    assert_eq!(
        quote(&broken).unwrap_err(),
        "governance_vote_quote_unavailable"
    );
    let mut suspended = world.clone();
    suspended.module_tick_schedule.remove(ID);
    assert_eq!(
        quote(&suspended).unwrap_err(),
        "governance_vote_quote_unavailable"
    );
    let mut stale = world.clone();
    stale.state.module_states.remove(ID);
    assert_eq!(
        quote(&stale).unwrap_err(),
        "governance_vote_quote_unavailable"
    );

    world.submit_action(cast("a", "yes", 4));
    world.step_with_modules(&mut exec).unwrap();
    assert_eq!(
        quote(&world).unwrap().likely_outcome_before_action,
        projection.likely_outcome_after_action
    );
    for _ in 0..9 {
        if world.state.time > projection.closes_at_tick {
            break;
        }
        world.step_with_modules(&mut exec).unwrap();
    }
    assert_eq!(
        world
            .journal()
            .events
            .iter()
            .filter(|event| matches!(&event.body,
        WorldEventBody::Domain(DomainEvent::GovernanceProposalFinalized {
            proposal_key, winning_option:Some(option), winning_weight:4,total_weight:6,passed:true,
        }) if proposal_key==KEY && option=="yes"))
            .count(),
        1
    );
}
