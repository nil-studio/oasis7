use super::*;
use crate::models::AgentState;
use crate::runtime::{AgentCell, WorldState};
use oasis7_simulator::{
    Agent, Location, RejectReason, SocialAdjudicationDecision as Decision, SocialChallengeState,
    SocialEdgeLifecycleState as EdgeState, SocialEdgeState, SocialFactLifecycleState as FactState,
    SocialFactState, WorldKernel,
};

fn agent(id: &str) -> ResourceOwner {
    ResourceOwner::Agent {
        agent_id: id.into(),
    }
}

fn fixture(challenger: ResourceOwner) -> (WorldState, WorldModel) {
    let mut state = WorldState::default();
    let pos = GeoPos::new(9, 8, 7);
    for id in ["publisher", "subject"] {
        state
            .agents
            .insert(id.into(), AgentCell::new(AgentState::new(id, pos), 0));
    }
    let mut seed = WorldModel::default();
    seed.agents
        .insert("absent".into(), Agent::new("absent", "old", pos));
    let stake = SocialStake {
        kind: ResourceKind::Data,
        amount: 3,
    };
    let mut fact = SocialFactState {
        fact_id: 9,
        actor: agent("publisher"),
        schema_id: "social.reputation.v1".into(),
        subject: agent("subject"),
        object: None,
        claim: "delivered".into(),
        confidence_ppm: 900_000,
        evidence_event_ids: vec![501],
        ttl_ticks: Some(20),
        expires_at_tick: Some(21),
        stake: Some(stake.clone()),
        challenge: Some(SocialChallengeState {
            challenger,
            reason: "late".into(),
            stake: Some(stake),
            challenged_at_tick: 2,
        }),
        lifecycle: FactState::Challenged,
        created_at_tick: 1,
        updated_at_tick: 2,
    };
    seed.social_facts.insert(9, fact.clone());
    fact.fact_id = 4;
    fact.challenge = None;
    fact.lifecycle = FactState::Active;
    seed.social_facts.insert(4, fact);
    for (edge_id, lifecycle, backing) in [
        (8, EdgeState::Active, 9),
        (1, EdgeState::Active, 4),
        (3, EdgeState::Expired, 9),
    ] {
        seed.social_edges.insert(
            edge_id,
            SocialEdgeState {
                edge_id,
                declarer: agent("publisher"),
                schema_id: "social.relation.v1".into(),
                relation_kind: "trust".into(),
                from: agent("publisher"),
                to: agent("subject"),
                weight_bps: 10,
                backing_fact_ids: vec![backing],
                ttl_ticks: None,
                expires_at_tick: None,
                lifecycle,
                created_at_tick: 1,
                updated_at_tick: 2,
            },
        );
    }
    (state, seed)
}

fn native(state: &WorldState, sidecar: &RuntimeLlmSidecar, seed: &WorldModel) -> WorldKernel {
    let model = super::super::mapping::runtime_state_to_simulator_model(state, sidecar, Some(seed));
    WorldKernel::with_model(WorldConfig::default(), model)
}

#[test]
fn social_preflights_match_projection_and_preserve_owner_and_fact_error_order() {
    let (state, seed) = fixture(agent("subject"));
    let before = (state.clone(), seed.clone());
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let kernel = native(&state, &sidecar, &seed);
    let view = runtime_social_quotes(&state, &sidecar, Some(&seed));
    let publisher = agent("publisher");
    for decision in [Decision::Confirm, Decision::Retract] {
        let actual = view
            .quote_adjudicate_social_fact(&publisher, 9, decision, " why ")
            .unwrap();
        assert_eq!(
            actual,
            kernel
                .quote_adjudicate_social_fact(&publisher, 9, decision, " why ")
                .unwrap()
        );
    }
    let declare = |owner: &ResourceOwner, ids: &[u64]| {
        view.quote_declare_social_edge(
            &publisher,
            " trust ",
            " ally ",
            &publisher,
            owner,
            100,
            ids,
            Some(10),
        )
    };
    let subject = agent("subject");
    assert_eq!(
        declare(&subject, &[4]).unwrap(),
        kernel
            .quote_declare_social_edge(
                &publisher,
                " trust ",
                " ally ",
                &publisher,
                &subject,
                100,
                &[4],
                Some(10)
            )
            .unwrap()
    );
    assert_eq!(
        declare(&agent("absent"), &[99]),
        Err(RejectReason::AgentNotFound {
            agent_id: "absent".into()
        })
    );
    assert_eq!(
        declare(&subject, &[9, 99]),
        Err(RejectReason::RuleDenied {
            notes: vec!["social backing fact inactive: 9 state=Challenged".into()]
        })
    );
    assert_eq!(
        view.quote_adjudicate_social_fact(&publisher, 99, Decision::Confirm, " "),
        Err(RejectReason::RuleDenied {
            notes: vec!["social adjudication notes cannot be empty".into()]
        })
    );
    assert!(
        view.quote_adjudicate_social_fact(&subject, 9, Decision::Confirm, "why")
            .is_err()
    );
    let revoke = view
        .quote_revoke_social_fact(&publisher, 9, "wrong")
        .unwrap();
    assert_eq!(
        revoke,
        kernel
            .quote_revoke_social_fact(&publisher, 9, "wrong")
            .unwrap()
    );
    assert!(
        revoke
            .affected_relationships
            .ends_with(&["edge:3".into(), "edge:8".into()])
    );
    assert!(!revoke.affected_relationships.contains(&"edge:1".into()));
    assert_eq!((&state, &seed), (&before.0, &before.1));
}

#[test]
fn revoke_accumulates_both_returns_against_live_stock() {
    let (mut state, seed) = fixture(agent("publisher"));
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    for available in [i64::MAX - 6, i64::MAX - 5] {
        state
            .agents
            .get_mut("publisher")
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Data, available)
            .unwrap();
        let quote = runtime_social_quotes(&state, &sidecar, Some(&seed)).quote_revoke_social_fact(
            &agent("publisher"),
            9,
            "wrong",
        );
        assert_eq!(
            quote,
            native(&state, &sidecar, &seed).quote_revoke_social_fact(
                &agent("publisher"),
                9,
                "wrong"
            )
        );
        if available == i64::MAX - 6 {
            assert!(quote.is_ok());
        } else {
            assert_eq!(quote, Err(RejectReason::InvalidAmount { amount: 3 }));
        }
    }
}

#[test]
fn revoke_resolves_seed_sidecar_and_generated_location_stocks_in_projection_order() {
    let pos = GeoPos::new(9, 8, 7);
    let mut sidecar_seed = WorldModel::default();
    let mut location = Location::new("depot", "depot", pos);
    location
        .resources
        .set(ResourceKind::Data, i64::MAX)
        .unwrap();
    sidecar_seed.locations.insert("depot".into(), location);
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script)
        .with_runtime_seed_model(sidecar_seed.into());
    let plain = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let check =
        |id: &str, sidecar: &RuntimeLlmSidecar, seed_location: bool| {
            let (state, mut seed) = fixture(ResourceOwner::Location {
                location_id: id.into(),
            });
            if seed_location {
                seed.locations
                    .insert("depot".into(), Location::new("depot", "seed", pos));
            }
            let quote = runtime_social_quotes(&state, sidecar, Some(&seed))
                .quote_revoke_social_fact(&agent("publisher"), 9, "wrong");
            assert_eq!(
                quote,
                native(&state, sidecar, &seed).quote_revoke_social_fact(
                    &agent("publisher"),
                    9,
                    "wrong"
                )
            );
            quote
        };
    assert!(check("depot", &sidecar, true).is_ok());
    assert_eq!(
        check("depot", &sidecar, false),
        Err(RejectReason::InvalidAmount { amount: 3 })
    );
    assert_eq!(
        check("depot", &plain, false),
        Err(RejectReason::LocationNotFound {
            location_id: "depot".into()
        })
    );
    assert!(check("runtime:9:8:7", &plain, false).is_ok());
}
