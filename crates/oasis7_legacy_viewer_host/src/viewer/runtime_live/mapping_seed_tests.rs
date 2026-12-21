use super::*;
use crate::geometry::GeoPos;
use crate::models::AgentState;
use crate::runtime::{AgentCell, WorldState};
use oasis7_simulator::{AgentPromptProfile, Asset, AssetKind, ResourceKind};

#[test]
fn unseeded_empty_wire_model_preserves_all_defaults() {
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let model = runtime_state_to_simulator_model(&WorldState::default(), &sidecar, None);
    assert_eq!(model, WorldModel::default());
}

#[test]
fn wire_model_retains_seed_ledgers_but_replaces_agents_factories_and_identity() {
    let pos = GeoPos::new(1, 2, 3);
    let mut seed = WorldModel {
        next_module_market_order_id: 31,
        next_module_market_sale_id: 32,
        next_social_fact_id: 43,
        next_social_edge_id: 44,
        ..Default::default()
    };
    seed.power_order_book.next_order_id = 73;
    seed.social_stake_pool.set(ResourceKind::Data, 21).unwrap();
    seed.owner_materials
        .insert("depot".into(), BTreeMap::from([("iron".into(), 12)]));
    seed.module_artifact_bids.insert("reserved".into(), vec![]);
    seed.agent_long_term_memories
        .insert("retired".into(), vec![]);
    seed.locations
        .insert("depot".into(), Location::new("depot", "old", pos));
    let owner = ResourceOwner::Location {
        location_id: "depot".into(),
    };
    seed.assets.insert(
        "asset".into(),
        Asset {
            id: "asset".into(),
            owner: owner.clone(),
            kind: AssetKind::Resource {
                kind: ResourceKind::Data,
            },
            quantity: 11,
        },
    );

    let mut expected = seed.clone();
    seed.agents
        .insert("retired".into(), Agent::new("retired", "depot", pos));
    seed.factories.insert(
        "stale".into(),
        Factory {
            id: "stale".into(),
            owner,
            location_id: "depot".into(),
            kind: "old".into(),
        },
    );
    seed.agent_prompt_profiles
        .insert("retired".into(), AgentPromptProfile::for_agent("retired"));
    seed.agent_execution_debug_contexts
        .insert("retired".into(), Default::default());
    seed.agent_player_bindings
        .insert("retired".into(), "old".into());
    seed.agent_player_public_key_bindings
        .insert("retired".into(), "old-key".into());
    seed.player_auth_last_nonce.insert("old".into(), 77);
    let before = seed.clone();

    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    sidecar
        .agent_player_bindings
        .insert("active".into(), "new".into());
    sidecar
        .agent_public_key_bindings
        .insert("active".into(), "new-key".into());
    sidecar.player_auth_last_nonce.insert("new".into(), 9);
    sidecar
        .prompt_profiles
        .insert("active".into(), AgentPromptProfile::for_agent("active"));
    expected.agent_player_bindings = sidecar.agent_player_bindings.clone();
    expected.agent_player_public_key_bindings = sidecar.agent_public_key_bindings.clone();
    expected.player_auth_last_nonce = sidecar.player_auth_last_nonce.clone();
    expected.agent_prompt_profiles = sidecar.prompt_profiles.clone();

    let model = runtime_state_to_simulator_model(&WorldState::default(), &sidecar, Some(&seed));
    assert_eq!(model, expected);
    assert_eq!(seed, before);
}

#[test]
fn location_aliases_keep_first_inserted_row_and_reuse_it_for_later_agents() {
    let pos = GeoPos::new(1, 2, 3);
    let mut state = WorldState::default();
    let mut seed = WorldModel::default();
    for (agent, key) in [("a", "alias"), ("b", "canonical")] {
        state
            .agents
            .insert(agent.into(), AgentCell::new(AgentState::new(agent, pos), 0));
        seed.agents
            .insert(agent.into(), Agent::new(agent, key, pos));
    }
    seed.locations.insert(
        "alias".into(),
        Location::new("canonical", "from-alias", pos),
    );
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    for existing in [false, true] {
        if existing {
            seed.locations.insert(
                "canonical".into(),
                Location::new("canonical", "original", pos),
            );
        }
        let model = runtime_state_to_simulator_model(&state, &sidecar, Some(&seed));
        assert_eq!(model.locations.len(), 2);
        assert_eq!(model.agents["a"].location_id, "canonical");
        assert_eq!(model.agents["b"].location_id, "canonical");
        let expected = if existing { "original" } else { "from-alias" };
        assert_eq!(model.locations["canonical"].name, expected);
    }
}
