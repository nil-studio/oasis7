use super::super::{
    mapping::runtime_state_to_simulator_model, player_gameplay::runtime_refine_quote,
};
use super::*;
use crate::models::AgentState;
use crate::runtime::{AgentCell, M1_STORAGE_POWER_MODULE_ID, WorldState};
use oasis7_simulator::{
    Agent, Location, ResourceOwner, ScheduleResourceScope, WorldKernel as NativeKernel,
};

const RECIPE: &str = "recipe.smelter.iron_ingot";

fn state() -> WorldState {
    let mut state = WorldState::default();
    let mut buyer = AgentState::new("buyer", GeoPos::new(0, 0, 0));
    buyer.resources.set(ResourceKind::Data, 2_000).unwrap();
    buyer.resources.set(ResourceKind::Electricity, 2).unwrap();
    state
        .agents
        .insert("buyer".into(), AgentCell::new(buyer, 0));
    state.factories.insert(
        "fixture".into(),
        serde_json::from_value(serde_json::json!({
            "factory_id":"fixture", "site_id":"elsewhere", "builder_agent_id":"buyer",
            "spec":{
                "factory_id":"factory.smelter.mk1", "display_name":"smelter", "tier":1,
                "build_time_ticks":1, "base_power_draw":1, "recipe_slots":1,
                "throughput_bps":10000, "maintenance_per_tick":0
            },
            "built_at":0
        }))
        .unwrap(),
    );
    state
}

fn mapped_kernel(state: &WorldState, config: &WorldConfig) -> NativeKernel {
    let pos = GeoPos::new(0, 0, 0);
    let mut seed = WorldModel::default();
    seed.locations
        .insert("seed".into(), Location::new("seed", "seed", pos));
    seed.agents
        .insert("buyer".into(), Agent::new("buyer", "seed", pos));
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let model = runtime_state_to_simulator_model(state, &sidecar, Some(&seed));
    NativeKernel::with_model(config.clone(), model)
}

fn owner(agent_id: &str) -> ResourceOwner {
    ResourceOwner::Agent {
        agent_id: agent_id.into(),
    }
}

fn check_schedule(state: &WorldState, expected_success: bool) {
    let before = state.clone();
    let config = WorldConfig::default();
    let kernel = mapped_kernel(state, &config);
    for (agent, factory, recipe, batches) in [
        ("buyer", "fixture", RECIPE, 1),
        ("buyer", "fixture", "recipe.iron_ingot", i64::MAX),
        ("buyer", "fixture", "unsupported", 1),
        ("buyer", "absent", "unsupported", 1),
        ("absent", "absent", RECIPE, 1),
        ("absent", "absent", RECIPE, 0),
        ("absent", "absent", " ", 0),
    ] {
        let actual = runtime_schedule_quote(state, &config, agent, factory, recipe, batches);
        assert_eq!(
            actual,
            kernel.query_schedule_recipe(
                &owner(agent),
                factory,
                recipe,
                batches,
                ScheduleResourceScope::HostLedgers
            )
        );
        if agent == "buyer" && recipe == RECIPE {
            assert_eq!(actual.is_ok(), expected_success);
        }
    }
    assert_eq!(state, &before);
}

#[test]
fn schedule_preserves_builder_location_power_and_host_ledgers() {
    let mut state = state();
    check_schedule(&state, true);
    for level in [0, -1, i64::MAX] {
        state.module_states.insert(
            M1_STORAGE_POWER_MODULE_ID.into(),
            serde_cbor::to_vec(&serde_json::json!({"agents":{"buyer":{"level":level}}})).unwrap(),
        );
        check_schedule(&state, true);
        let quote = runtime_schedule_quote(
            &state,
            &WorldConfig::default(),
            "buyer",
            "fixture",
            RECIPE,
            1,
        )
        .unwrap();
        assert_eq!(
            quote.continue_production_risk,
            if level == 0 { "elevated" } else { "low" }
        );
    }
}

#[test]
fn schedule_preserves_last_embedded_factory_id_and_error_precedence() {
    let mut state = state();
    let mut duplicate = state.factories["fixture"].clone();
    duplicate.spec.factory_id = "wrong-kind".into();
    state.factories.insert("zz".into(), duplicate);
    check_schedule(&state, false);
    state.factories.get_mut("zz").unwrap().builder_agent_id = "absent".into();
    check_schedule(&state, false);
    state.factories.remove("zz");
    state.factories.get_mut("fixture").unwrap().factory_id = "other".into();
    check_schedule(&state, false);
}

#[test]
fn refine_preserves_sanitization_stock_and_error_precedence() {
    let state = state();
    let before = state.clone();
    let mut config = WorldConfig::default();
    for cost in [2, -9, i64::MAX] {
        config.economy.refine_electricity_cost_per_kg = cost;
        let kernel = mapped_kernel(&state, &config);
        for agent in ["buyer", "absent"] {
            for mass in [-1, 0, 1, 1_000, 2_000, 2_001, i64::MAX] {
                let actual = runtime_refine_quote(&state, &config, agent, mass);
                assert_eq!(actual, kernel.quote_refine_compound(&owner(agent), mass));
                if agent == "buyer" && mass == 1_000 && cost == 2 {
                    assert_eq!(actual.unwrap().electricity_after, 0);
                }
            }
        }
    }
    assert_eq!(state, before);
}
