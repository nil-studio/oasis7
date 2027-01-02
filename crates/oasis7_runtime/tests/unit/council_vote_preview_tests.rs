use super::World;
use crate::{Action, DomainEvent, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;

const KEY: &str = "council";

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
    let initial = world.snapshot();
    let first = world.governance_vote_quote(KEY, "a", "yes", 1).unwrap();
    assert_eq!(first.current_pass_bps, 0);
    assert_eq!(first.recommended_governance_action, "seek_quorum");
    assert_eq!(world.snapshot(), initial);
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
    // A changed host distribution with the same total cannot override
    // either the current tally or a non-winning projected option.
    let mut skewed = world.clone();
    let votes = skewed.state.governance_votes.get_mut(KEY).unwrap();
    votes.tallies.insert("yes".into(), 1);
    votes.tallies.insert("no".into(), 4);
    let skewed_snapshot = skewed.snapshot();
    let losing = skewed.governance_vote_quote(KEY, "b", "yes", 3).unwrap();
    assert_eq!(losing.current_pass_bps, 0);
    assert_eq!(losing.likely_outcome_after_action, "rejected");
    assert!(losing.why_this_vote_matters.contains("5000 bps"));
    let same = skewed.governance_vote_quote(KEY, "a", "no", 4).unwrap();
    assert_eq!(same.current_pass_bps, 10_000);
    assert_eq!(skewed.snapshot(), skewed_snapshot);
    assert_eq!(skewed.journal(), &journal);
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
