use super::*;
use crate::models::AgentState;
use crate::runtime::{
    AgentActivityV1, AgentCell, FactoryModuleSpec, FactoryState, MaterialLedgerId,
};
use crate::viewer::runtime_live::mapping::runtime_state_to_simulator_model;
use crate::viewer::world_view::projection::{SpatialReadInput, SpatialRecords, prepare};
use crate::viewer::world_view::{SessionProjection, build_session_evolving_from};
use crate::viewer::world_view_authority::{SourceAuthority, spatial_state_digest};
use oasis7_simulator::{Agent, SpaceConfig};
use serde_json::{Value, json};

pub(in crate::viewer::runtime_live) fn state() -> WorldState {
    let mut state = WorldState::default();
    let mut cell = AgentCell::new(AgentState::new("builder", GeoPos::new(11, 8, 0)), 0);
    cell.activity = Some(AgentActivityV1::executing("recipe", 17, "factory", 7));
    cell.state.resources.set(ResourceKind::Data, 7).unwrap();
    state.agents.insert("builder".into(), cell);
    state.factories.insert(
        "factory".into(),
        FactoryState {
            factory_id: "factory".into(),
            site_id: "site".into(),
            builder_agent_id: "builder".into(),
            spec: FactoryModuleSpec {
                factory_id: "smelter".into(),
                display_name: "Smelter".into(),
                tier: 1,
                tags: vec![],
                build_cost: vec![],
                build_time_ticks: 1,
                base_power_draw: 1,
                recipe_slots: 1,
                throughput_bps: 10_000,
                maintenance_per_tick: 0,
            },
            input_ledger: MaterialLedgerId::site("site"),
            output_ledger: MaterialLedgerId::site("site"),
            durability_ppm: 1_000_000,
            production: Default::default(),
            location_anchor_revision: None,
            site_authority_revision: None,
            site_location_id: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 1,
        },
    );
    state
}

fn authority(state: &WorldState, scope: &str) -> SourceAuthority {
    SourceAuthority::remote(
        json!({"tick":state.time}),
        json!(scope),
        spatial_state_digest(state).unwrap(),
    )
}

fn read(
    cache: &mut Option<SessionProjection>,
    state: &WorldState,
    records: SpatialRecords<'_>,
    audience: &str,
    source: SourceAuthority,
    query: Value,
) -> Value {
    build_session_evolving_from(
        cache,
        |source, _| {
            let input = SpatialReadInput {
                time: state.time,
                space: &SpaceConfig::default(),
                records,
                state: Some(state),
            };
            if !source.validate_spatial_input(input) {
                return None;
            }
            Some((
                prepare(input, "world", 1, audience, &source)?,
                source.has_bound_cut(),
            ))
        },
        ("world", 1, audience),
        query,
        source,
        false,
    )
}

#[test]
fn published_view_matches_complete_projection_and_rebuilds_on_a_new_cut() {
    let mut state = state();
    let mut seed = WorldModel::default();
    let pos = GeoPos::new(3, 4, 0);
    seed.locations
        .insert("site".into(), Location::new("site", "Site", pos));
    seed.agents
        .insert("builder".into(), Agent::new("builder", "site", pos));
    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    sidecar
        .agent_player_bindings
        .insert("builder".into(), "private-owner".into());
    let mut cache = None;
    let query = json!({"request_generation":"1", "page_size":16});
    for x in [11, 3] {
        state.time += 1;
        state.agents.get_mut("builder").unwrap().state.pos =
            GeoPos::new(x, if x == 11 { 8 } else { 4 }, 0);
        let full = runtime_state_to_simulator_model(&state, &sidecar, Some(&seed));
        let records = project(&state, &sidecar, Some(&seed));
        assert!(matches!(
            records.locations.get("site"),
            Some(Cow::Borrowed(_))
        ));
        let source = authority(&state, "scope");
        let old = read(
            &mut None,
            &state,
            SpatialRecords::Snapshot(&full),
            "alice",
            source.clone(),
            query.clone(),
        );
        let page = read(
            &mut cache,
            &state,
            SpatialRecords::Published(&records),
            "alice",
            source,
            query.clone(),
        );
        assert_eq!(page, old);
        assert_eq!(page["completeness"], "complete");
        assert_eq!(page["entities"][0]["position"]["x_cm"], x.to_string());
        assert_eq!(
            page["entities"][0]["render_record"]["activity"]["status"],
            "executing"
        );
        assert_eq!(page["entities"][1]["position"]["x_cm"], "3");
        assert_eq!(page["entities"][1]["provenance"]["freshness"], "unknown");
        assert_eq!(
            page["entities"].as_array().unwrap().len(),
            if x == 11 { 4 } else { 3 }
        );
        assert!(!page.to_string().contains("private-owner"));
    }
}

#[test]
fn rejected_published_inputs_never_populate_the_cache() {
    let state = state();
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let records = project(&state, &sidecar, None);
    let source = authority(&state, "scope");
    let space = SpaceConfig::default();
    let input = SpatialReadInput {
        time: state.time,
        space: &space,
        state: Some(&state),
        records: SpatialRecords::Published(&records),
    };
    assert!(source.validate_spatial_input(input));
    assert!(!source.validate_spatial_input(SpatialReadInput {
        time: state.time + 1,
        ..input
    }));
    assert!(!source.validate_spatial_input(SpatialReadInput {
        state: None,
        ..input
    }));
    assert!(!SourceAuthority::unknown().validate_spatial_input(input));
    assert!(!authority(&WorldState::default(), "scope").validate_spatial_input(input));

    let wrong_stock = oasis7_simulator::ResourceStock::default();
    for fault in ["id", "position", "stock", "missing"] {
        let mut records = project(&state, &sidecar, None);
        let agent = records.agents.get_mut("builder").unwrap();
        match fault {
            "id" => agent.id = "other",
            "position" => agent.pos = GeoPos::new(4, 0, 0),
            "stock" => agent.resources = &wrong_stock,
            _ => records.agents.clear(),
        }
        let mut cache = None;
        let page = read(
            &mut cache,
            &state,
            SpatialRecords::Published(&records),
            "alice",
            source.clone(),
            json!({"request_generation":"2", "page_size":1}),
        );
        assert_eq!(page["unavailable_reasons"][0], "projection_limit_exceeded");
        assert!(cache.is_none());
    }
}

#[test]
fn a_frozen_cursor_cannot_cross_audience_or_source_scope() {
    let state = state();
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let records = project(&state, &sidecar, None);
    let view = SpatialRecords::Published(&records);
    for (audience, scope) in [("bob", "scope"), ("alice", "new-scope")] {
        let mut cache = None;
        let mut query = json!({"request_generation":"1", "page_size":1});
        let page = read(
            &mut cache,
            &state,
            view,
            "alice",
            authority(&state, "scope"),
            query.clone(),
        );
        assert!(page["next_cursor"].is_string());
        query["cursor"] = page["next_cursor"].clone();
        let denied = read(
            &mut cache,
            &state,
            view,
            audience,
            authority(&state, scope),
            query,
        );
        assert_eq!(denied["unavailable_reasons"][0], "cursor_reset_required");
        assert!(cache.is_none());
    }
}
