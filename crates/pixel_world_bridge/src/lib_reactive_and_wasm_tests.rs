#![allow(unused_imports)]
use super::*;

#[test]
fn agent_position_source_changes_trigger_reactive_reconcile_without_camera_reset() {
    let mut missing = sample_render_state_for_camera("agent");
    missing.agents[0].position_source = AgentPositionSource::Missing;
    let mut snapshot = missing.clone();
    snapshot.agents[0].position_source = AgentPositionSource::Snapshot;
    let mut derived = missing.clone();
    derived.agents[0].position_source = AgentPositionSource::LocationDerived;

    let missing_signature = render_content_signature(Some(&missing));
    assert_ne!(missing_signature, render_content_signature(Some(&snapshot)));
    assert_ne!(missing_signature, render_content_signature(Some(&derived)));
    assert_ne!(
        render_content_signature(Some(&snapshot)),
        render_content_signature(Some(&derived))
    );

    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(missing),
        render_content_signature: missing_signature,
        reactive_scheduling: true,
        camera: CameraState {
            zoom: 2.0,
            pan_x_px: 12.0,
            pan_y_px: -8.0,
        },
        camera_fit_version: 7,
        camera_user_override: true,
        hit_regions_dirty: false,
        ..Default::default()
    };
    apply_external_render_snapshot(
        &mut runtime,
        true,
        RenderSnapshot::Changed {
            version: 2,
            state: Some(Box::new(snapshot)),
        },
    );
    assert!(runtime.needs_reconcile);
    assert!(runtime.camera_user_override);
    assert_eq!(runtime.camera_fit_version, 7);
}

#[test]
fn location_resource_report_changes_trigger_reactive_reconcile_without_camera_or_hits() {
    let mut empty_report = sample_render_state_for_camera("location");
    empty_report.locations[0].resource_summary = "-".to_string();
    let mut published_report = empty_report.clone();
    published_report.locations[0].resource_summary = "water:12".to_string();

    let initial_signature = render_content_signature(Some(&empty_report));
    assert_ne!(
        render_content_signature(Some(&published_report)),
        initial_signature,
        "a published Location resource report must invalidate reactive render scheduling"
    );

    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(empty_report),
        render_content_signature: initial_signature,
        reactive_scheduling: true,
        needs_reconcile: false,
        hit_regions_dirty: false,
        ..Default::default()
    };
    let snapshot = changed_snapshot(true, Some(published_report), 2);
    apply_external_render_snapshot(&mut runtime, snapshot.mounted, snapshot.render);

    assert!(runtime.needs_reconcile);
    assert!(!runtime.hit_regions_dirty);
    assert_eq!(runtime.render_version, 2);
}

#[test]
fn social_link_only_render_updates_trigger_reconcile_without_camera_reset() {
    let social_link = SocialLink {
        id: "social_edge:7".to_string(),
        from: Position {
            x_cm: 1_200_000.0,
            y_cm: 700_000.0,
            z_cm: 0.0,
        },
        to: Position {
            x_cm: 1_800_000.0,
            y_cm: 1_300_000.0,
            z_cm: 0.0,
        },
        relation_kind: "ally".to_string(),
        lifecycle: "active".to_string(),
    };
    let cases = [
        ("add", Vec::new(), vec![social_link.clone()]),
        ("remove", vec![social_link.clone()], Vec::new()),
        (
            "endpoint",
            vec![social_link.clone()],
            vec![SocialLink {
                to: Position {
                    x_cm: 1_900_000.0,
                    ..social_link.to.clone()
                },
                ..social_link.clone()
            }],
        ),
        (
            "metadata",
            vec![social_link.clone()],
            vec![SocialLink {
                relation_kind: "supports".to_string(),
                ..social_link.clone()
            }],
        ),
    ];

    for (case, initial_links, next_links) in cases {
        let mut initial = sample_render_state_for_camera("agent");
        initial.social_links = initial_links;
        let initial_signature = render_content_signature(Some(&initial));
        let mut runtime = BevyRuntimeState {
            mounted: true,
            render_state: Some(initial),
            render_content_signature: initial_signature,
            reactive_scheduling: true,
            camera: CameraState {
                zoom: 2.0,
                pan_x_px: 12.0,
                pan_y_px: -8.0,
            },
            camera_fit_version: 7,
            camera_user_override: true,
            hit_regions_dirty: false,
            ..Default::default()
        };
        let mut next = sample_render_state_for_camera("agent");
        next.social_links = next_links;

        apply_external_render_snapshot(
            &mut runtime,
            true,
            RenderSnapshot::Changed {
                version: 2,
                state: Some(Box::new(next)),
            },
        );

        assert!(runtime.needs_reconcile, "social-only {case} must reconcile");
        assert!(
            runtime.camera_user_override,
            "social-only {case} must not reset camera"
        );
        assert_eq!(runtime.camera_fit_version, 7);
        assert!(!runtime.hit_regions_dirty);
    }
}

fn assert_label_only_render_update_reconciles_without_resetting_camera_or_follow() {
    let original = sample_render_state_for_camera("agent");
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(original.clone()),
        render_version: 1,
        camera: CameraState {
            zoom: 2.25,
            pan_x_px: 42.0,
            pan_y_px: -18.0,
        },
        camera_fit_version: 7,
        last_canvas_size: Some((960, 540)),
        camera_user_override: true,
        active_follow_target: Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        }),
        hit_regions_dirty: false,
        ..Default::default()
    };
    let initial_signature = render_content_signature(Some(&original));
    runtime.render_content_signature = initial_signature;

    let mut renamed = original;
    renamed.agents[0].label = "Renamed Survey Agent".to_string();
    apply_external_render_snapshot(
        &mut runtime,
        true,
        RenderSnapshot::Changed {
            version: 2,
            state: Some(Box::new(renamed)),
        },
    );

    assert_ne!(runtime.render_content_signature, initial_signature);
    assert!(runtime.needs_reconcile);
    assert!(runtime.camera_user_override);
    assert_eq!(runtime.camera_fit_version, 7);
    assert_eq!(runtime.last_canvas_size, Some((960, 540)));
    assert!(!runtime.hit_regions_dirty);
    assert_eq!(runtime.pending_focus_target, None);
    assert_eq!(
        runtime.active_follow_target,
        Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        })
    );
}

fn assert_active_intent_only_update_preserves_manual_camera_and_focus() {
    let mut original = sample_render_state_for_camera("agent");
    original.active_intent_target = Some(ActiveIntentTarget {
        agent_id: "agent-0".to_string(),
        status: "accepted".to_string(),
    });
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(original.clone()),
        render_content_signature: render_content_signature(Some(&original)),
        camera: CameraState {
            zoom: 2.0,
            pan_x_px: 12.0,
            pan_y_px: -8.0,
        },
        camera_fit_version: 7,
        camera_user_override: true,
        active_follow_target: Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        }),
        hit_regions_dirty: false,
        ..Default::default()
    };
    let mut next = original;
    next.active_intent_target.as_mut().unwrap().status = "blocked".to_string();

    apply_external_render_snapshot(
        &mut runtime,
        true,
        RenderSnapshot::Changed {
            version: 2,
            state: Some(Box::new(next)),
        },
    );

    assert!(runtime.needs_reconcile);
    assert!(runtime.camera_user_override);
    assert_eq!(runtime.camera_fit_version, 7);
    assert!(!runtime.hit_regions_dirty);
    assert_eq!(runtime.pending_focus_target, None);
    assert_eq!(
        runtime.active_follow_target,
        Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string()
        })
    );
}

fn assert_selection_change_sets_pending_focus_target() {
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 1,
        render_content_signature: render_content_signature(None),
        camera: CameraState {
            zoom: 1.5,
            pan_x_px: 12.0,
            pan_y_px: -6.0,
        },
        camera_fit_version: 1,
        camera_user_override: true,
        ..Default::default()
    };
    let initial_signature = render_content_signature(runtime.render_state.as_ref());
    runtime.render_content_signature = initial_signature;

    let next_state = sample_render_state_for_camera("location");
    let snapshot = changed_snapshot(true, Some(next_state), 2);
    apply_external_render_snapshot(&mut runtime, snapshot.mounted, snapshot.render);

    assert_eq!(
        runtime.pending_focus_target,
        Some(FocusTarget {
            kind: "location".to_string(),
            id: "loc-0".to_string(),
        })
    );
}

fn assert_followed_agent_content_update_reissues_pending_focus() {
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 1,
        render_content_signature: render_content_signature(None),
        active_follow_target: Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        }),
        ..Default::default()
    };
    let initial_signature = render_content_signature(runtime.render_state.as_ref());
    runtime.render_content_signature = initial_signature;

    let mut next_state = sample_render_state_for_camera("agent");
    next_state.agents[0].pos = Some(Position {
        x_cm: 2_100_000.0,
        y_cm: 1_400_000.0,
        z_cm: 0.0,
    });
    let snapshot = changed_snapshot(true, Some(next_state), 2);
    apply_external_render_snapshot(&mut runtime, snapshot.mounted, snapshot.render);

    assert_eq!(
        runtime.pending_focus_target,
        Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        })
    );
    assert_eq!(
        runtime.active_follow_target,
        Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        })
    );
}

fn assert_selection_change_to_location_clears_follow_target() {
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 1,
        render_content_signature: render_content_signature(None),
        active_follow_target: Some(FocusTarget {
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        }),
        ..Default::default()
    };
    let initial_signature = render_content_signature(runtime.render_state.as_ref());
    runtime.render_content_signature = initial_signature;

    let snapshot = changed_snapshot(true, Some(sample_render_state_for_camera("location")), 2);
    apply_external_render_snapshot(&mut runtime, snapshot.mounted, snapshot.render);

    assert_eq!(runtime.active_follow_target, None);
    assert_eq!(
        runtime.pending_focus_target,
        Some(FocusTarget {
            kind: "location".to_string(),
            id: "loc-0".to_string(),
        })
    );
}

fn assert_unchanged_render_snapshot_preserves_render_state_and_processes_input() {
    let original_state = sample_render_state_for_camera("agent");
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(original_state),
        render_version: 7,
        camera: CameraState {
            pan_x_px: 12.0,
            pan_y_px: -8.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let original_signature = render_content_signature(runtime.render_state.as_ref());
    runtime.render_content_signature = original_signature;

    let snapshot = SharedSnapshot {
        mounted: false,
        mount_epoch: 0,
        render: RenderSnapshot::Unchanged,
        input_events: vec![InputEvent::PointerDown {
            x: 100.0,
            y: 200.0,
            pointer_id: 3,
        }],
    };
    let SharedSnapshot {
        mounted,
        mount_epoch: _,
        render,
        input_events,
    } = snapshot;
    apply_external_render_snapshot(&mut runtime, mounted, render);
    for event in input_events {
        process_input_event(&mut runtime, event);
    }

    assert!(!runtime.mounted);
    assert_eq!(runtime.render_version, 7);
    let selection = runtime
        .render_state
        .as_ref()
        .unwrap()
        .selection
        .as_ref()
        .unwrap();
    assert_eq!(selection.kind, "agent");
    assert_eq!(selection.id, "agent-0");
    assert_eq!(runtime.render_content_signature, original_signature);
    assert_eq!(runtime.drag_state.as_ref().unwrap().pointer_id, 3);
    assert_eq!(runtime.drag_state.as_ref().unwrap().start_pan_x, 12.0);
    assert_eq!(runtime.drag_state.as_ref().unwrap().start_pan_y, -8.0);
}

fn assert_hotspot_click_is_not_promoted_to_entity_selection() {
    assert_eq!(
        click_selection_from_hit(Some(("hotspot".to_string(), "hotspot-blocker".to_string()))),
        None,
        "hotspot hit regions are hover-only and must not emit select_entity"
    );
    assert_eq!(
        click_selection_from_hit(Some(("agent".to_string(), "agent-0".to_string()))),
        Some(("agent".to_string(), "agent-0".to_string())),
        "agent selection remains unchanged"
    );
    assert_eq!(
        click_selection_from_hit(Some(("location".to_string(), "loc-0".to_string()))),
        Some(("location".to_string(), "loc-0".to_string())),
        "location selection remains unchanged"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn grid_layout_is_stable_for_same_camera_and_size() {
    assert_grid_layout_is_stable_for_same_camera_and_size();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn grid_layout_changes_when_camera_pan_changes() {
    assert_grid_layout_changes_when_camera_pan_changes();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fallback_point_stays_within_canvas() {
    assert_fallback_point_stays_within_canvas();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fragment_lod_uses_screen_space_size() {
    assert_fragment_lod_uses_screen_space_size();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fragment_lod_keeps_blocks_background_at_agent_readable_scale() {
    assert_fragment_lod_keeps_blocks_background_at_agent_readable_scale();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn bevy_visual_styles_keep_fragments_background_behind_readable_agents() {
    assert_bevy_visual_styles_keep_fragments_background_behind_readable_agents();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn selection_only_render_update_preserves_manual_camera_override() {
    assert_selection_only_render_update_preserves_manual_camera_override();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn content_render_update_clears_manual_camera_override() {
    assert_content_render_update_clears_manual_camera_override();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn label_only_render_update_reconciles_without_resetting_camera_or_follow() {
    assert_label_only_render_update_reconciles_without_resetting_camera_or_follow();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn active_intent_only_update_preserves_manual_camera_and_focus() {
    assert_active_intent_only_update_preserves_manual_camera_and_focus();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn selection_change_sets_pending_focus_target() {
    assert_selection_change_sets_pending_focus_target();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn followed_agent_content_update_reissues_pending_focus() {
    assert_followed_agent_content_update_reissues_pending_focus();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn selection_change_to_location_clears_follow_target() {
    assert_selection_change_to_location_clears_follow_target();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn unchanged_render_snapshot_preserves_render_state_and_processes_input() {
    assert_unchanged_render_snapshot_preserves_render_state_and_processes_input();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hotspot_click_is_not_promoted_to_entity_selection() {
    assert_hotspot_click_is_not_promoted_to_entity_selection();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_grid_layout_is_stable_for_same_camera_and_size() {
    assert_grid_layout_is_stable_for_same_camera_and_size();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_grid_layout_changes_when_camera_pan_changes() {
    assert_grid_layout_changes_when_camera_pan_changes();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_fallback_point_stays_within_canvas() {
    assert_fallback_point_stays_within_canvas();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_fragment_lod_uses_screen_space_size() {
    assert_fragment_lod_uses_screen_space_size();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_fragment_lod_keeps_blocks_background_at_agent_readable_scale() {
    assert_fragment_lod_keeps_blocks_background_at_agent_readable_scale();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_bevy_visual_styles_keep_fragments_background_behind_readable_agents() {
    assert_bevy_visual_styles_keep_fragments_background_behind_readable_agents();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_selection_only_render_update_preserves_manual_camera_override() {
    assert_selection_only_render_update_preserves_manual_camera_override();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_content_render_update_clears_manual_camera_override() {
    assert_content_render_update_clears_manual_camera_override();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_label_only_render_update_reconciles_without_resetting_camera_or_follow() {
    assert_label_only_render_update_reconciles_without_resetting_camera_or_follow();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_selection_change_sets_pending_focus_target() {
    assert_selection_change_sets_pending_focus_target();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_followed_agent_content_update_reissues_pending_focus() {
    assert_followed_agent_content_update_reissues_pending_focus();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_selection_change_to_location_clears_follow_target() {
    assert_selection_change_to_location_clears_follow_target();
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen_test]
fn wasm_unchanged_render_snapshot_preserves_render_state_and_processes_input() {
    assert_unchanged_render_snapshot_preserves_render_state_and_processes_input();
}
