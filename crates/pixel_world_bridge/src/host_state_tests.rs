use super::*;

fn sample_input() -> Value {
    json!({
        "locale": "en",
        "snapshot": {
            "config": {
                "space": {
                    "width_cm": 10_000_000.0,
                    "depth_cm": 5_000_000.0,
                    "height_cm": 1_000_000.0
                }
            }
        },
        "lists": {
            "agents": [
                {
                    "id": "agent-0",
                    "name": "Agent 0",
                    "location_id": "loc-0",
                    "resources": {}
                }
            ],
            "locations": [
                {
                    "id": "loc-0",
                    "name": "Factory Anchor",
                    "pos": { "x_cm": 5_000_000.0, "y_cm": 2_500_000.0, "z_cm": 0.0 },
                    "profile": { "radius_cm": 25_000.0 },
                    "fragment_profile": {
                        "blocks": {
                            "blocks": [
                                {
                                    "origin_cm": { "x_cm": 0.0, "y_cm": 0.0, "z_cm": 0.0 },
                                    "size_cm": { "x_cm": 12_000.0, "y_cm": 7_500.0, "z_cm": 8_000.0 },
                                    "compounds": {
                                        "ppm": {
                                            "silicate_matrix": 800_000.0,
                                            "water_ice": 200_000.0
                                        }
                                    }
                                },
                                {
                                    "origin_cm": { "x_cm": 20_000.0, "y_cm": 1_000.0, "z_cm": 18_000.0 },
                                    "size_cm": { "x_cm": 20_000.0, "y_cm": 8_000.0, "z_cm": 10_000.0 },
                                    "compounds": {
                                        "ppm": {
                                            "iron_nickel_alloy": 900_000.0,
                                            "sulfide_ore": 100_000.0
                                        }
                                    }
                                }
                            ]
                        }
                    },
                    "resources": {}
                }
            ]
        },
        "gameplay": {
            "acceptedIntentId": "gameplay_action:build_factory_smelter_mk1",
            "acceptedIntentSummary": "Queue build_factory_smelter_mk1 for agent-0",
            "acceptedIntentScope": "gameplay_action",
            "acceptedIntentTarget": "agent-0",
            "goalTitle": "Recover sustainable capability",
            "objective": "Stabilize the first production line before expanding.",
            "progressDetail": "The primary line is blocked by missing material input.",
            "progressPercent": 68,
            "blockerKind": "material_shortage",
            "blockerLabel": "Missing Material",
            "blockerDetail": "iron input exhausted at factory-0",
            "executionState": "blocked",
            "executionStateLabel": "Blocked",
            "executionCauseKind": "world_constraint",
            "executionCauseDetail": "iron input exhausted at factory-0",
            "lastWorldChange": "Smelter build request reached factory-0; iron shortage blocks construction.",
            "nextStepHint": "Replenish upstream materials, then advance again to confirm the line resumes.",
            "recommendedAction": {
                "targetAgentId": "agent-0",
                "label": "Build smelter mk1",
                "executeKind": "gameplay_action"
            },
            "recentFeedback": {
                "action": "build_factory_smelter_mk1",
                "stage": "completed_no_progress",
                "effect": "Smelter build request reached factory-0; iron shortage blocks construction.",
                "reason": "iron input exhausted at factory-0",
                "hint": "Replenish upstream materials, then advance again.",
                "deltaLogicalTime": 1,
                "deltaEventSeq": 2
            }
        },
        "selected": Value::Null,
        "selectedKind": Value::Null,
        "selectedId": Value::Null,
        "recentEvents": [
            { "eventId": "evt-1", "title": "Transfer spike", "kind": "resource_transfer" },
            { "eventId": "evt-2", "title": "Queue update", "kind": "build_queue" }
        ],
        "presentation": {
            "world_bounds_label": "100km x 50km",
            "marker_truth_note": "scaled"
        }
    })
}

#[test]
fn rust_host_state_derives_fragment_agent_link_and_commercial_surface() {
    let state = build_render_state(&sample_input());

    assert_eq!(state["world_bounds"]["width_cm"], 10_000_000.0);
    assert_eq!(state["locations"][0]["marker_role"], "logic_anchor");
    assert_eq!(state["locations"][0]["marker_alpha"], 0.32);
    assert_eq!(state["locations"][0]["fragment_terrain_count"], 2);

    assert_eq!(state["fragment_terrain"].as_array().unwrap().len(), 2);
    assert_eq!(state["fragment_terrain"][0]["id"], "fragment:loc-0:0");
    assert_eq!(
        state["fragment_terrain"][0]["dominant_compound"],
        "silicate_matrix"
    );
    assert_eq!(state["fragment_terrain"][0]["color"], json!([126, 144, 99]));
    assert_eq!(
        state["fragment_terrain"][1]["dominant_compound"],
        "iron_nickel_alloy"
    );
    assert_eq!(state["fragment_terrain"][1]["footprint_cm"], 20_000.0);

    assert_eq!(state["agents"][0]["position_source"], "location_derived");
    assert!(state["agents"][0]["pos"].is_object());
    assert_eq!(state["links"].as_array().unwrap().len(), 0);
    assert_eq!(state["visual_hotspots"].as_array().unwrap().len(), 2);

    let surface = &state["commercial_surface"];
    assert!(surface["active_agent_id"].is_null());
    assert_eq!(
        surface["objective"]["title"],
        "Recover sustainable capability"
    );
    assert_eq!(surface["next_action"]["label"], "Build smelter mk1");
    assert_eq!(surface["player_leverage"]["state"], "blocked");
    assert_eq!(surface["action_receipt"]["present"], true);
    assert_eq!(surface["action_receipt"]["confidence"], "accepted_intent");
    assert_eq!(surface["action_receipt"]["title"], "Action blocked");
    assert_eq!(surface["world_read"]["agents"], 1);
    assert_eq!(surface["world_read"]["routes"], 0);
    assert_eq!(surface["world_read"]["fragments"], 2);
    assert_eq!(surface["world_read"]["hotspots"], 2);
}

#[test]
fn unanchored_recent_events_never_become_spatial_hotspots() {
    let mut input = sample_input();
    input["recentEvents"] = json!([
        {
            "eventId": "crisis-1",
            "title": "Crisis spawned",
            "kind": {
                "type": "RuntimeEvent",
                "data": { "kind": "runtime.gameplay.crisis_spawned" }
            }
        },
        { "eventId": "evt-ordinary", "title": "Queue update", "kind": "build_queue" }
    ]);

    let state = build_render_state(&input);
    let recent = state["recent_event_hotspots"].as_array().unwrap();
    assert!(recent.is_empty());
    assert!(
        state["visual_hotspots"]
            .as_array()
            .unwrap()
            .iter()
            .all(|hotspot| hotspot["id"] != "recent:crisis-1")
    );
}

#[test]
fn rust_host_state_projects_assignment_only_from_explicit_current_relation_authority() {
    let mut input = sample_input();
    input["lists"]["agents"][0]["relation"] = json!({
        "kind": "agent_assignment",
        "label": "Current assignment",
        "status": "active",
        "source_class": "runtime_projection",
        "freshness": "current"
    });
    let state = build_render_state(&input);
    assert_eq!(state["links"].as_array().unwrap().len(), 1);
    assert_eq!(state["links"][0]["status"], "active");
    assert_eq!(state["links"][0]["source_class"], "runtime_projection");
    assert_eq!(state["links"][0]["freshness"], "current");
    assert_eq!(state["links"][0]["label"], "Current assignment");

    for (field, value) in [
        ("status", json!("stale")),
        ("source_class", json!("local_pending")),
        ("freshness", json!("stale")),
    ] {
        let mut rejected = input.clone();
        rejected["lists"]["agents"][0]["relation"][field] = value;
        assert!(
            build_render_state(&rejected)["links"]
                .as_array()
                .unwrap()
                .is_empty(),
            "relation {field} must fail closed"
        );
    }
}

#[test]
fn rust_host_state_projects_generic_current_route_authority_to_render_links() {
    let mut input = sample_input();
    input["lists"]["agents"][0]["relation"] = json!({
        "kind": "logistics_route",
        "label": "Ore route",
        "status": "active",
        "source_class": "runtime_projection",
        "freshness": "current"
    });

    let state = build_render_state(&input);
    let links = state["links"].as_array().expect("projected links");
    assert_eq!(links.len(), 1, "known generic route must reach RenderState");
    assert_eq!(links[0]["kind"], "logistics_route");
    assert_eq!(links[0]["label"], "Ore route");
    assert_eq!(links[0]["status"], "active");
    assert_eq!(links[0]["source_class"], "runtime_projection");
    assert_eq!(links[0]["freshness"], "current");
    assert!(links[0]["from"].is_object() && links[0]["to"].is_object());
}

#[test]
fn rust_host_state_keeps_generic_projection_fail_closed_for_unknown_or_stale_authority() {
    for (kind, status, source_class, freshness) in [
        ("unknown", "active", "runtime_projection", "current"),
        ("logistics_route", "queued", "runtime_projection", "current"),
        ("resource_flow", "active", "local_pending", "current"),
        ("route", "active", "runtime_projection", "stale"),
    ] {
        let mut input = sample_input();
        input["lists"]["agents"][0]["relation"] = json!({
            "kind": kind,
            "status": status,
            "source_class": source_class,
            "freshness": freshness,
        });
        assert!(
            build_render_state(&input)["links"]
                .as_array()
                .expect("projected links")
                .is_empty(),
            "generic relation {kind} must fail closed for non-current authority"
        );
    }
}

#[test]
fn rust_host_state_projects_only_valid_agent_power_states() {
    let mut input = sample_input();
    let agents = input["lists"]["agents"].as_array_mut().expect("agents");
    agents[0]["power"] = json!({ "capacity": 100, "level": 20, "state": "low_power" });
    agents.push(json!({
        "id": "agent-critical",
        "name": "Critical",
        "pos": { "x_cm": 8_000_000.0, "y_cm": 3_000_000.0, "z_cm": 0.0 },
        "power": { "capacity": 100, "level": 5, "state": "critical" },
        "resources": {}
    }));
    agents.push(json!({
        "id": "agent-invalid",
        "name": "Invalid",
        "power": { "capacity": 100, "level": 99, "state": "depleted" },
        "resources": {}
    }));

    let state = build_render_state(&input);
    assert_eq!(state["agents"][0]["power_state"], "low_power");
    assert_eq!(state["agents"][1]["power_state"], "critical");
    assert!(state["agents"][2]["power_state"].is_null());
}

#[test]
fn rust_host_state_projects_only_active_social_edges_with_known_endpoints() {
    let mut input = sample_input();
    input["snapshot"]["time"] = json!(12);
    input["lists"]["agents"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": "agent-1",
            "name": "Agent 1",
            "pos": { "x_cm": 7_000_000.0, "y_cm": 3_000_000.0, "z_cm": 0.0 },
            "resources": {}
        }));
    input["snapshot"]["model"]["social_edges"] = json!({
        "7": {
            "edge_id": 7,
            "schema_id": "cooperation",
            "relation_kind": "ally",
            "from": { "type": "Agent", "data": { "agent_id": "agent-0" } },
            "to": { "type": "Agent", "data": { "agent_id": "agent-1" } },
            "weight_bps": 4200,
            "lifecycle": "active"
        },
        "8": {
            "edge_id": 8,
            "from": { "type": "Agent", "data": { "agent_id": "missing" } },
            "to": { "type": "Agent", "data": { "agent_id": "agent-1" } },
            "lifecycle": "active"
        },
        "9": {
            "edge_id": 9,
            "from": { "type": "Agent", "data": { "agent_id": "agent-0" } },
            "to": { "type": "Agent", "data": { "agent_id": "agent-1" } },
            "expires_at_tick": 12,
            "lifecycle": "active"
        },
        "10": {
            "edge_id": 10,
            "from": { "type": "Agent", "data": { "agent_id": "agent-0" } },
            "to": { "type": "Agent", "data": { "agent_id": "agent-1" } },
            "lifecycle": "expired"
        },
        "11": {
            "edge_id": 11,
            "schema_id": "supply",
            "relation_kind": "supports",
            "from": { "type": "Location", "data": { "location_id": "loc-0" } },
            "to": { "type": "Agent", "data": { "agent_id": "agent-1" } },
            "weight_bps": 1000,
            "lifecycle": "active"
        }
    });

    let state = build_render_state(&input);
    assert_eq!(state["social_links"].as_array().unwrap().len(), 2);
    let social_links = state["social_links"].as_array().unwrap();
    let edge_7 = social_links
        .iter()
        .find(|edge| edge["id"] == "social_edge:7")
        .expect("agent-agent edge");
    assert_eq!(edge_7["relation_kind"], "ally");
    assert_eq!(edge_7["schema_id"], "cooperation");
    assert_eq!(edge_7["weight_bps"], 4200.0);
    let edge_11 = social_links
        .iter()
        .find(|edge| edge["id"] == "social_edge:11")
        .expect("location-agent edge");
    assert_eq!(edge_11["relation_kind"], "supports");
}

#[test]
fn rust_host_state_projects_module_visual_entities_with_resolved_anchors_only() {
    let mut input = sample_input();
    input["lists"]["agents"][0]["pos"] =
        json!({ "x_cm": 5_100_000.0, "y_cm": 2_600_000.0, "z_cm": 30.0 });
    input["snapshot"]["model"]["module_visual_entities"] = json!({
        "z-absolute": {
            "entity_id": "z-absolute",
            "module_id": "module-z",
            "kind": "opaque_kind",
            "label": "Stored label",
            "anchor": { "type": "absolute", "data": { "pos": { "x_cm": 7100000, "y_cm": 1200000, "z_cm": 80 } } }
        },
        "a-location": {
            "entity_id": "a-location",
            "module_id": "module-a",
            "kind": "opaque_kind",
            "label": null,
            "anchor": { "type": "location", "data": { "location_id": "loc-0" } }
        },
        "m-agent": {
            "entity_id": "m-agent",
            "module_id": "module-m",
            "kind": "opaque_kind",
            "label": "Agent anchor",
            "anchor": { "type": "agent", "data": { "agent_id": "agent-0" } }
        },
        "missing": {
            "entity_id": "missing",
            "module_id": "module-missing",
            "kind": "opaque_kind",
            "anchor": { "type": "location", "data": { "location_id": "no-such-location" } }
        }
    });

    let state = build_render_state(&input);
    assert_eq!(
        state["module_visual_entities"]
            .as_array()
            .expect("module visuals project as an array")
            .iter()
            .map(|entity| entity["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["a-location", "m-agent", "z-absolute"]
    );
    assert_eq!(
        state["module_visual_entities"][0]["pos"],
        input["lists"]["locations"][0]["pos"]
    );
    assert_eq!(
        state["module_visual_entities"][1]["pos"],
        input["lists"]["agents"][0]["pos"]
    );
    assert_eq!(
        state["module_visual_entities"][2]["pos"],
        json!({ "x_cm": 7100000.0, "y_cm": 1200000.0, "z_cm": 80.0 })
    );
    assert_eq!(state["module_visual_entities"][2]["kind"], "opaque_kind");
    assert_eq!(state["module_visual_entities"][2]["label"], "Stored label");
    assert_eq!(
        state["module_visual_entities"][2]["anchor"],
        input["snapshot"]["model"]["module_visual_entities"]["z-absolute"]["anchor"],
        "module details must retain the display-only anchor payload"
    );
}

#[test]
fn rust_host_state_keeps_module_visual_selection_as_a_current_entry() {
    let mut input = sample_input();
    input["snapshot"]["model"]["module_visual_entities"] = json!({
        "module-relay": {
            "entity_id": "module-relay",
            "module_id": "module-7",
            "kind": "relay",
            "label": "Relay Seven",
            "anchor": {
                "type": "absolute",
                "data": { "pos": { "x_cm": 7_100_000, "y_cm": 1_200_000, "z_cm": 80 } }
            }
        }
    });
    input["selectedKind"] = json!("module_visual");
    input["selectedId"] = json!("module-relay");

    let state = build_render_state(&input);
    assert_eq!(
        state["selection"],
        json!({ "kind": "module_visual", "id": "module-relay" })
    );
    assert_eq!(
        state["module_visual_entities"][0]["pos"],
        json!({ "x_cm": 7_100_000.0, "y_cm": 1_200_000.0, "z_cm": 80.0 })
    );
}

#[test]
fn rust_host_state_projects_published_micro_depots_at_stable_known_location_offsets() {
    let mut input = sample_input();
    input["gameplay"]["micro_depot_facilities"] = json!([
        { "facility_id": "depot-active", "status": "active", "location_id": "loc-0" },
        { "facility_id": "depot-suspended", "status": "suspended", "location_id": "loc-0" },
        { "facility_id": "depot-depleted", "status": "depleted", "location_id": "loc-0" },
        { "facility_id": "depot-unknown-location", "status": "active", "location_id": "missing" }
    ]);

    let first = build_render_state(&input);
    let second = build_render_state(&input);
    let facilities = first["micro_depot_facilities"]
        .as_array()
        .expect("facility projection must be an array");

    assert_eq!(facilities.len(), 3, "unknown anchors must be suppressed");
    assert_eq!(facilities[0]["id"], "micro_depot:depot-active");
    assert_eq!(facilities[1]["status"], "depleted");
    assert_eq!(facilities[2]["status"], "suspended");
    assert_ne!(facilities[0]["pos"], first["locations"][0]["pos"]);
    assert_eq!(
        first["micro_depot_facilities"], second["micro_depot_facilities"],
        "the same facility/location pair must retain its deterministic offset"
    );
}

#[test]
fn rust_host_state_projects_viewer_normalized_micro_depot_facilities_and_prefers_snake_array() {
    let mut camel_input = sample_input();
    camel_input["gameplay"]["microDepotFacilities"] = json!([
        { "facilityId": "depot-viewer-active", "status": "active", "locationId": "loc-0" }
    ]);
    let camel = build_render_state(&camel_input);
    assert_eq!(
        camel["micro_depot_facilities"][0]["id"], "micro_depot:depot-viewer-active",
        "the Viewer-normalized camelCase payload must reach the Bevy DTO"
    );
    assert_eq!(camel["micro_depot_facilities"][0]["location_id"], "loc-0");
    assert_eq!(camel["micro_depot_facilities"][0]["status"], "active");
    assert!(camel["micro_depot_facilities"][0]["pos"].is_object());

    camel_input["gameplay"]["micro_depot_facilities"] = json!([]);
    let snake_empty = build_render_state(&camel_input);
    assert_eq!(
        snake_empty["micro_depot_facilities"],
        json!([]),
        "an explicitly empty snake_case runtime publication must not revive camelCase compatibility data"
    );
}

#[test]
fn rust_host_state_preserves_micro_depot_stock_runway_fields_with_legacy_defaults() {
    let mut input = sample_input();
    input["gameplay"]["micro_depot_facilities"] = json!([
        {
            "facility_id": "depot-stocked",
            "status": "active",
            "location_id": "loc-0",
            "inventory_revision": 7,
            "available_units_by_kind": { "data": 8 },
            "throughput_epoch": 2,
            "throughput_remaining_units": 14,
            "throughput_limit_units_per_epoch": 16
        },
        {
            "facility_id": "depot-legacy",
            "status": "active",
            "location_id": "loc-0"
        }
    ]);

    let projected = build_render_state(&input);
    let facilities = projected["micro_depot_facilities"]
        .as_array()
        .expect("micro-depot projection must be an array");
    let stocked = facilities
        .iter()
        .find(|facility| facility["facility_id"] == "depot-stocked")
        .expect("stocked depot projection");
    assert_eq!(stocked["inventory_revision"], 7);
    assert_eq!(stocked["available_units_by_kind"], json!({ "data": 8 }));
    assert_eq!(stocked["throughput_epoch"], 2);
    assert_eq!(stocked["throughput_remaining_units"], 14);
    assert_eq!(stocked["throughput_limit_units_per_epoch"], 16);

    let legacy = facilities
        .iter()
        .find(|facility| facility["facility_id"] == "depot-legacy")
        .expect("legacy depot projection");
    assert_eq!(legacy["inventory_revision"], 0);
    assert_eq!(legacy["available_units_by_kind"], json!({}));
    assert_eq!(legacy["throughput_epoch"], 0);
    assert_eq!(legacy["throughput_remaining_units"], 0);
    assert_eq!(legacy["throughput_limit_units_per_epoch"], 0);
}

#[path = "host_state_projection_and_command_board_tests.rs"]
mod projection_and_command_board_tests;
