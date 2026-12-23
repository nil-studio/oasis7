use super::*;
use crate::{AgentCell, agent_state::AgentState};
use oasis7_agent_api::{MaterialStack, ProductValidationDecision};
use oasis7_world_state::gameplay_state::{CrisisState, CrisisStatus};

const ACTOR: &str = "operator";

fn product(kind: &str, accepted: bool) -> Action {
    Action::ValidateProduct {
        requester_agent_id: ACTOR.into(),
        module_id: "product.demo".into(),
        stack: MaterialStack::new(kind, 4),
        decision: ProductValidationDecision {
            product_id: kind.into(),
            accepted,
            notes: vec!["second".into(), "first".into()],
            stack_limit: 4,
            tradable: true,
            quality_levels: vec!["silver".into(), "bronze".into()],
        },
    }
}

#[test]
fn native_governance_fifo_prices_the_latest_policy_proposal_and_crisis() {
    use super::super::super::super::gameplay_policy::tests::authorize;
    use WorldEventBody::Domain;
    let mut source = World::new();
    source.chain_resource_manifest.world_id = "governance-world".into();
    source.chain_resource_manifest.chain_id = "governance-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
    source.state.agents.insert(
        ACTOR.into(),
        AgentCell::new(AgentState::new(ACTOR, GeoPos::new(1, 0, 0)), 0),
    );
    authorize(&mut source, ACTOR);
    source.state.crises.insert(
        "ready".into(),
        CrisisState {
            crisis_id: "ready".into(),
            kind: "shortage".into(),
            severity: 3,
            status: CrisisStatus::Active,
            opened_at: 0,
            expires_at: 1,
            resolver_agent_id: None,
            strategy: None,
            success: None,
            impact: 0,
            resolved_at: None,
        },
    );
    let resolve = || Action::ResolveCrisis {
        resolver_agent_id: ACTOR.into(),
        crisis_id: "ready".into(),
        strategy: " gather ".into(),
        success: false,
    };
    let ids = [
        Action::UpdateGameplayPolicy {
            operator_agent_id: ACTOR.into(),
            electricity_tax_bps: 10000,
            data_tax_bps: 300,
            power_trade_fee_bps: 200,
            max_open_contracts_per_agent: 64,
            blocked_agents: vec![],
            forbidden_location_ids: vec![" 9:8:7 ".into(), "9:8:7".into()],
        },
        Action::MoveAgent {
            agent_id: ACTOR.into(),
            to: GeoPos::new(9, 8, 7),
        },
        Action::OpenGovernanceProposal {
            proposer_agent_id: ACTOR.into(),
            proposal_key: " governance ".into(),
            title: " proposal ".into(),
            description: " details ".into(),
            options: vec![" later ".into(), "first".into(), "first ".into()],
            voting_window_ticks: 20,
            quorum_weight: 5,
            pass_threshold_bps: 9000,
        },
        Action::CastGovernanceVote {
            voter_agent_id: ACTOR.into(),
            proposal_key: "governance".into(),
            option: "first".into(),
            weight: 3,
        },
        resolve(),
        resolve(),
        product("ore", true),
        product("rejected", false),
        product("plate", true),
    ]
    .map(|action| source.submit_action(action));
    let mut hot = source.clone();
    let start = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[start..];
    let results = ids.map(|id| {
        events
            .iter()
            .rposition(|e| e.caused_by == Some(CausedBy::Action(id)))
            .unwrap()
    });
    assert!(results.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(matches!(
        events[results[0]].body,
        Domain(DomainEvent::GameplayPolicyUpdated { .. })
    ));
    for i in [1, 5, 7] {
        assert!(
            matches!(
                events[results[i]].body,
                Domain(DomainEvent::ActionRejected { .. })
            ),
            "front {i}"
        );
    }
    assert!(matches!(
        events[results[2]].body,
        Domain(DomainEvent::GovernanceProposalOpened { .. })
    ));
    assert!(matches!(
        events[results[3]].body,
        Domain(DomainEvent::GovernanceVoteCast { .. })
    ));
    assert!(matches!(
        events[results[4]].body,
        Domain(DomainEvent::CrisisResolved { .. })
    ));
    for i in [6, 8] {
        assert!(matches!(
            events[results[i]].body,
            Domain(DomainEvent::ProductValidated { .. })
        ));
    }
    // Stop before Hot's automatic proposal/industry tails.
    let events = &events[..=results[8]];
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in events {
        let id = prefix
            .append_event(event.body.clone(), event.caused_by.clone())
            .unwrap();
        assert_eq!(id, event.id);
    }
    assert_eq!(prefix.state.crises["ready"].impact, -30);
    assert_eq!(
        prefix
            .state
            .latest_product_validation
            .as_ref()
            .unwrap()
            .product_id,
        "plate"
    );
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("governance FIFO"));
        let frame = &mut drained.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), events.len());
        for (index, event) in events.iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}
