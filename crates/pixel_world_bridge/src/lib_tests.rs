use crate::render::{
    FragmentTerrainLod, agent_visual_style, build_grid_layout, classify_fragment_lod,
    fragment_screen_size_px, fragment_visual_style, location_visual_style,
};

use super::*;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

pub(super) fn sample_render_state_for_camera(selection_kind: &str) -> RenderState {
    RenderState {
        presentation: RenderPresentation::default(),
        display_profile: display_profile::DisplayProfile::Legacy,
        display_source_cut: None,
        overview_query_context: None,
        exploration_mode: false,
        navigation: None,
        locale: "en".to_string(),
        world_bounds: Some(WorldBounds {
            width_cm: 3_000_000.0,
            depth_cm: 2_000_000.0,
            height_cm: 500_000.0,
        }),
        locations: vec![Location {
            id: "loc-0".to_string(),
            label: "Fragment Field Anchor".to_string(),
            pos: Position {
                x_cm: 1_500_000.0,
                y_cm: 1_000_000.0,
                z_cm: 0.0,
            },
            radius_cm: 30_000.0,
            resource_summary: "-".to_string(),
            size_hint_px: Some(10.0),
            marker_role: Some("logic_anchor".to_string()),
            marker_alpha: Some(0.32),
        }],
        fragment_terrain: vec![],
        micro_depot_facilities: vec![],
        module_visual_entities: vec![],
        agents: vec![Agent {
            id: "agent-0".to_string(),
            label: "Survey Agent".to_string(),
            pos: Some(Position {
                x_cm: 1_520_000.0,
                y_cm: 1_015_000.0,
                z_cm: 0.0,
            }),
            location_id: Some("loc-0".to_string()),
            resource_summary: "-".to_string(),
            status_badges: vec!["position=location_derived".to_string()],
            position_source: AgentPositionSource::LocationDerived,
            size_hint_px: Some(16.0),
            power_state: None,
        }],
        links: vec![],
        social_links: vec![],
        visual_hotspots: vec![],
        industry_aggregates: vec![],
        world_events: vec![],
        spatial_crises: vec![],
        site_beacons: vec![],
        settled_landmark_stamps: vec![],
        selection: Some(Selection {
            kind: selection_kind.to_string(),
            id: if selection_kind == "location" {
                "loc-0".to_string()
            } else {
                "agent-0".to_string()
            },
        }),
        receipt_target: None,
        recommended_target: None,
        active_intent_target: None,
    }
}

fn changed_snapshot(
    mounted: bool,
    render_state: Option<RenderState>,
    render_version: u64,
) -> SharedSnapshot {
    SharedSnapshot {
        mounted,
        mount_epoch: 0,
        render: RenderSnapshot::Changed {
            version: render_version,
            state: render_state.map(Box::new),
        },
        input_events: Vec::new(),
    }
}

fn assert_grid_layout_is_stable_for_same_camera_and_size() {
    let camera = CameraState::default();
    let left = build_grid_layout(&camera, 960.0, 540.0);
    let right = build_grid_layout(&camera, 960.0, 540.0);
    assert_eq!(left, right);
}

fn assert_grid_layout_changes_when_camera_pan_changes() {
    let mut camera = CameraState::default();
    let before = build_grid_layout(&camera, 960.0, 540.0);
    camera.pan_x_px = 10.0;
    let after = build_grid_layout(&camera, 960.0, 540.0);
    assert_ne!(before, after);
}

fn assert_fallback_point_stays_within_canvas() {
    let point = fallback_point_for_entity("agent-0", 960.0, 540.0, &CameraState::default());
    assert!(point.0 >= 0.0 && point.0 <= 960.0);
    assert!(point.1 >= 0.0 && point.1 <= 540.0);
}

fn assert_fragment_lod_uses_screen_space_size() {
    let bounds = WorldBounds {
        width_cm: 1_000_000.0,
        depth_cm: 1_000_000.0,
        height_cm: 0.0,
    };
    let mut camera = CameraState::default();
    let background_size = fragment_screen_size_px(10_000.0, &bounds, 1000.0, 1000.0, &camera);
    assert_eq!(
        classify_fragment_lod(background_size),
        FragmentTerrainLod::Background
    );

    camera.zoom = 2.0;
    let detail_size = fragment_screen_size_px(10_000.0, &bounds, 1000.0, 1000.0, &camera);
    assert_eq!(
        classify_fragment_lod(detail_size),
        FragmentTerrainLod::Detail
    );
    assert_eq!(classify_fragment_lod(1.0), FragmentTerrainLod::Hidden);
}

fn assert_fragment_lod_keeps_blocks_background_at_agent_readable_scale() {
    let bounds = WorldBounds {
        width_cm: 3_000_000.0,
        depth_cm: 2_000_000.0,
        height_cm: 0.0,
    };
    let camera = CameraState {
        zoom: 3.0,
        ..Default::default()
    };

    let screen_size = fragment_screen_size_px(12_000.0, &bounds, 960.0, 540.0, &camera);
    assert!(screen_size < 10.0);
    assert_eq!(
        classify_fragment_lod(screen_size),
        FragmentTerrainLod::Background
    );
}

fn assert_bevy_visual_styles_keep_fragments_background_behind_readable_agents() {
    let bounds = WorldBounds {
        width_cm: 3_000_000.0,
        depth_cm: 2_000_000.0,
        height_cm: 0.0,
    };
    let camera = CameraState {
        zoom: 3.0,
        ..Default::default()
    };
    let fragment = FragmentTerrainPatch {
        id: "fragment:loc-0:0".to_string(),
        location_id: "loc-0".to_string(),
        pos: Position {
            x_cm: 1_500_000.0,
            y_cm: 1_000_000.0,
            z_cm: 0.0,
        },
        footprint_cm: 12_000.0,
        dominant_compound: "silicate_matrix".to_string(),
        color: [141, 199, 170],
        emphasis: Some(0.58),
    };
    let location = Location {
        id: "loc-0".to_string(),
        label: "Fragment Field Anchor".to_string(),
        pos: Position {
            x_cm: 1_500_000.0,
            y_cm: 1_000_000.0,
            z_cm: 0.0,
        },
        radius_cm: 30_000.0,
        resource_summary: "-".to_string(),
        size_hint_px: Some(10.0),
        marker_role: Some("logic_anchor".to_string()),
        marker_alpha: Some(0.32),
    };
    let agent = Agent {
        id: "agent-0".to_string(),
        label: "Survey Agent".to_string(),
        pos: Some(Position {
            x_cm: 1_520_000.0,
            y_cm: 1_015_000.0,
            z_cm: 0.0,
        }),
        location_id: Some("loc-0".to_string()),
        resource_summary: "-".to_string(),
        status_badges: vec!["position=location_derived".to_string()],
        position_source: AgentPositionSource::LocationDerived,
        size_hint_px: Some(16.0),
        power_state: None,
    };

    let fragment_style = fragment_visual_style(&fragment, &bounds, 960.0, 540.0, &camera).unwrap();
    let location_style = location_visual_style(&location, 0.0);
    let agent_style = agent_visual_style(&agent, true, 0.0, 0);

    assert_eq!(fragment_style.lod, FragmentTerrainLod::Background);
    assert!(fragment_style.size_px < agent_style.size_px);
    assert!(fragment_style.alpha < location_style.alpha);
    assert!(location_style.alpha < 0.5);
    assert!(fragment_style.layer_z < location_style.layer_z);
    assert!(location_style.layer_z < agent_style.layer_z);
}

fn assert_selection_only_render_update_preserves_manual_camera_override() {
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 1,
        render_content_signature: render_content_signature(None),
        camera: CameraState {
            zoom: 2.25,
            pan_x_px: 42.0,
            pan_y_px: -18.0,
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

    assert_eq!(runtime.render_version, 2);
    assert_eq!(runtime.render_content_signature, initial_signature);
    assert_eq!(runtime.camera.zoom, 2.25);
    assert_eq!(runtime.camera.pan_x_px, 42.0);
    assert_eq!(runtime.camera.pan_y_px, -18.0);
    assert!(runtime.camera_user_override);
    assert_eq!(runtime.camera_fit_version, 1);
    assert_eq!(
        runtime.pending_focus_target,
        Some(FocusTarget {
            kind: "location".to_string(),
            id: "loc-0".to_string(),
        })
    );
}

fn assert_content_render_update_clears_manual_camera_override() {
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 1,
        render_content_signature: render_content_signature(None),
        camera: CameraState {
            zoom: 2.25,
            pan_x_px: 42.0,
            pan_y_px: -18.0,
        },
        camera_fit_version: 1,
        camera_user_override: true,
        ..Default::default()
    };
    let initial_signature = render_content_signature(runtime.render_state.as_ref());
    runtime.render_content_signature = initial_signature;

    let mut next_state = sample_render_state_for_camera("agent");
    next_state.agents[0].pos = Some(Position {
        x_cm: 2_500_000.0,
        y_cm: 1_800_000.0,
        z_cm: 0.0,
    });
    let next_signature = render_content_signature(Some(&next_state));
    assert_ne!(next_signature, initial_signature);

    let snapshot = changed_snapshot(true, Some(next_state), 2);
    apply_external_render_snapshot(&mut runtime, snapshot.mounted, snapshot.render);

    assert_eq!(runtime.render_version, 2);
    assert_eq!(runtime.render_content_signature, next_signature);
    assert!(!runtime.camera_user_override);
    assert_eq!(runtime.camera_fit_version, 0);
    assert_eq!(runtime.pending_focus_target, None);
}

#[test]
fn agent_label_changes_the_render_content_signature() {
    let original = sample_render_state_for_camera("agent");
    let mut renamed = original.clone();
    renamed.agents[0].label = "Renamed Survey Agent".to_string();

    assert_ne!(
        render_content_signature(Some(&original)),
        render_content_signature(Some(&renamed)),
        "a player-visible Agent label must trigger reconciliation"
    );
}

fn sample_render_state_with_presentation_metadata() -> RenderState {
    let mut state = sample_render_state_for_camera("agent");
    state.module_visual_entities = vec![ModuleVisualEntity {
        factory_kind: None,
        id: "module-visual-0".to_string(),
        module_id: "module-0".to_string(),
        kind: "relay".to_string(),
        label: Some("Relay marker".to_string()),
        pos: Position {
            x_cm: 1_700_000.0,
            y_cm: 1_200_000.0,
            z_cm: 0.0,
        },
    }];
    state.links = vec![Link {
        id: "route-0".to_string(),
        kind: "logistics_route".to_string(),
        label: Some("North supply route".to_string()),
        from: Position {
            x_cm: 1_000_000.0,
            y_cm: 700_000.0,
            z_cm: 0.0,
        },
        to: Position {
            x_cm: 2_000_000.0,
            y_cm: 1_400_000.0,
            z_cm: 0.0,
        },
        emphasis: Some(0.72),
        status: Some("active".to_string()),
        source_class: Some("runtime_projection".to_string()),
        freshness: Some("current".to_string()),
    }];
    state.visual_hotspots = vec![VisualHotspot {
        id: "hotspot-0".to_string(),
        label: "Current objective".to_string(),
        kind: "goal".to_string(),
        pos: Position {
            x_cm: 1_900_000.0,
            y_cm: 1_500_000.0,
            z_cm: 0.0,
        },
        emphasis: Some(0.8),
        size_hint_px: Some(12.0),
    }];
    state
}

fn assert_presentation_metadata_update_reconciles(
    field: &str,
    mutate: impl FnOnce(&mut RenderState),
) {
    let original = sample_render_state_with_presentation_metadata();
    let initial_signature = render_content_signature(Some(&original));
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(original.clone()),
        render_version: 1,
        render_content_signature: initial_signature,
        reactive_scheduling: true,
        camera: CameraState {
            zoom: 2.25,
            pan_x_px: 42.0,
            pan_y_px: -18.0,
        },
        camera_fit_version: 7,
        last_canvas_size: Some((960, 540)),
        camera_user_override: true,
        hit_regions_dirty: false,
        ..Default::default()
    };

    let mut changed = original;
    mutate(&mut changed);
    let next_signature = render_content_signature(Some(&changed));
    assert_ne!(
        next_signature, initial_signature,
        "{field} metadata must invalidate the render content signature"
    );

    apply_external_render_snapshot(
        &mut runtime,
        true,
        RenderSnapshot::Changed {
            version: 2,
            state: Some(Box::new(changed)),
        },
    );

    assert_eq!(runtime.render_content_signature, next_signature);
    assert!(
        runtime.needs_reconcile,
        "{field} metadata must trigger reactive reconciliation"
    );
    assert!(
        runtime.camera_user_override,
        "{field} metadata must preserve the manual camera"
    );
    assert_eq!(runtime.camera_fit_version, 7);
    assert_eq!(runtime.last_canvas_size, Some((960, 540)));
    assert!(!runtime.hit_regions_dirty);
}

#[test]
fn locale_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("locale", |state| {
        state.locale = "zh-CN".to_string();
    });
}

#[test]
fn module_kind_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("module kind", |state| {
        state.module_visual_entities[0].kind = "beacon".to_string();
    });
}

#[test]
fn module_id_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("module id", |state| {
        state.module_visual_entities[0].module_id = "module-1".to_string();
    });
}

#[test]
fn module_label_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("module label", |state| {
        state.module_visual_entities[0].label = Some("Beacon marker".to_string());
    });
}

#[test]
fn link_label_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("link label", |state| {
        state.links[0].label = Some("South supply route".to_string());
    });
}

#[test]
fn hotspot_kind_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("hotspot kind", |state| {
        state.visual_hotspots[0].kind = "blocker".to_string();
    });
}

#[test]
fn hotspot_label_changes_trigger_reconcile_without_camera_refit() {
    assert_presentation_metadata_update_reconciles("hotspot label", |state| {
        state.visual_hotspots[0].label = "Blocked route".to_string();
    });
}

#[test]
fn location_label_changes_trigger_reactive_reconcile_without_camera_reset() {
    let original = sample_render_state_for_camera("location");
    let initial_signature = render_content_signature(Some(&original));
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(original.clone()),
        render_version: 1,
        render_content_signature: initial_signature,
        reactive_scheduling: true,
        camera: CameraState {
            zoom: 2.25,
            pan_x_px: 42.0,
            pan_y_px: -18.0,
        },
        camera_fit_version: 7,
        last_canvas_size: Some((960, 540)),
        camera_user_override: true,
        hit_regions_dirty: false,
        ..Default::default()
    };

    let mut renamed = original;
    renamed.locations[0].label = "Renamed Fragment Field Anchor".to_string();
    let next_signature = render_content_signature(Some(&renamed));
    assert_ne!(
        next_signature, initial_signature,
        "a player-visible Location label must invalidate reactive rendering"
    );

    apply_external_render_snapshot(
        &mut runtime,
        true,
        RenderSnapshot::Changed {
            version: 2,
            state: Some(Box::new(renamed)),
        },
    );

    assert_eq!(runtime.render_version, 2);
    assert_eq!(runtime.render_content_signature, next_signature);
    assert!(runtime.needs_reconcile);
    assert!(runtime.camera_user_override);
    assert_eq!(runtime.camera_fit_version, 7);
    assert_eq!(runtime.last_canvas_size, Some((960, 540)));
    assert!(!runtime.hit_regions_dirty);
    assert_eq!(runtime.pending_focus_target, None);
}

#[test]
fn notify_frame_presented_requires_matching_backend_and_mount_render_version() {
    BRIDGE_SHARED.with(|shared| {
        let mut shared = shared.borrow_mut();
        shared.mounted = true;
        shared.backend_mode = Some(canvas2d_backend::BackendMode::Canvas2d);
        shared.mount_epoch = 3;
        shared.mount_render_version = 15;
        shared.presented_mount_epoch = 2;
    });

    // Stale frame version (< mount_render_version) must not mark mount epoch presented.
    notify_frame_presented(canvas2d_backend::BackendMode::Canvas2d, 14);
    assert_eq!(
        BRIDGE_SHARED.with(|shared| shared.borrow().presented_mount_epoch),
        2
    );

    // Mismatched backend must not mark mount epoch presented.
    notify_frame_presented(canvas2d_backend::BackendMode::WebGl2, 15);
    assert_eq!(
        BRIDGE_SHARED.with(|shared| shared.borrow().presented_mount_epoch),
        2
    );

    // Matching backend and render_version >= mount_render_version marks mount_epoch presented once.
    notify_frame_presented(canvas2d_backend::BackendMode::Canvas2d, 15);
    assert_eq!(
        BRIDGE_SHARED.with(|shared| shared.borrow().presented_mount_epoch),
        3
    );

    BRIDGE_SHARED.with(|shared| {
        let mut shared = shared.borrow_mut();
        shared.mounted = false;
        shared.backend_mode = None;
    });
}

#[test]
fn camera_commands_update_zoom_pan_focus_and_fit_synchronously() {
    let mut runtime = BevyRuntimeState {
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 5,
        camera_fit_version: 5,
        last_canvas_css: Some((1000.0, 600.0)),
        ..Default::default()
    };

    process_input_event(&mut runtime, InputEvent::SetZoom { zoom: 2.0 });
    assert!((runtime.camera.zoom - 2.0).abs() < 1e-9);
    assert!(runtime.camera_user_override);
    assert!(runtime.hit_regions_dirty);

    runtime.hit_regions_dirty = false;
    process_input_event(
        &mut runtime,
        InputEvent::PanToRatio {
            ratio_x: 0.25,
            ratio_y: 0.5,
        },
    );
    assert!(runtime.camera.pan_x_px > 0.0);
    assert!(runtime.camera.pan_y_px.abs() < 1e-9);
    assert!(runtime.hit_regions_dirty);

    let agent_id = runtime.render_state.as_ref().unwrap().agents[0].id.clone();
    process_input_event(
        &mut runtime,
        InputEvent::FocusSelection {
            kind: "agent".to_string(),
            id: agent_id.clone(),
            zoom: Some(2.8),
        },
    );
    assert!((runtime.camera.zoom - 2.8).abs() < 1e-9);
    assert_eq!(
        runtime.pending_focus_target,
        Some(FocusTarget {
            kind: "agent".to_string(),
            id: agent_id,
        })
    );

    process_input_event(&mut runtime, InputEvent::FitWorld);
    assert_eq!(runtime.camera_fit_version, 0);
    assert!(!runtime.camera_user_override);
    assert_eq!(runtime.pending_focus_target, None);
}

#[test]
fn desired_frame_rejects_zero_or_invalid_css_boxes_for_first_frame_gate() {
    assert_eq!(
        pixel_pipeline::desired_frame(bevy::math::DVec2::new(0.0, 540.0), 2.0),
        None
    );
    assert_eq!(
        pixel_pipeline::desired_frame(bevy::math::DVec2::new(960.0, 0.0), 2.0),
        None
    );
    assert_eq!(
        pixel_pipeline::desired_frame(bevy::math::DVec2::new(960.0, 540.0), 0.0),
        None
    );
    assert_eq!(
        pixel_pipeline::desired_frame(bevy::math::DVec2::new(960.0, 540.0), 2.0),
        Some(UVec2::new(1920, 1080))
    );
}

#[path = "lib_reactive_and_wasm_tests.rs"]
mod reactive_and_wasm_tests;

#[test]
fn macro_zoom_preset_and_mount_epoch_reset_converge_camera_contract() {
    let mut state = sample_render_state_for_camera("agent");
    state.exploration_mode = true;
    let mut runtime = BevyRuntimeState {
        mounted: true,
        mounted_epoch: 1,
        render_state: Some(state.clone()),
        render_version: 2,
        camera_fit_version: 2,
        last_canvas_css: Some((1280.0, 720.0)),
        ..Default::default()
    };

    // 0.5x Macro preset (0.52) must not be clamped to 0.6, and zoom-out floor must honor 0.5.
    process_input_event(&mut runtime, InputEvent::SetZoom { zoom: 0.52 });
    assert!((runtime.camera.zoom - 0.52).abs() < 1e-9);
    process_input_event(&mut runtime, InputEvent::Wheel { delta_y: 120.0 });
    assert!((runtime.camera.zoom - MIN_CAMERA_ZOOM).abs() < 1e-9);

    runtime.camera.zoom = 2.4;
    runtime.camera.pan_x_px = 320.0;
    runtime.camera.pan_y_px = -140.0;
    runtime.camera_user_override = true;
    runtime.active_follow_target = Some(FocusTarget {
        kind: "agent".into(),
        id: "agent-0".into(),
    });

    // Remounting exploration_mode on a new mount_epoch resets persistent BevyRuntimeState camera
    // to match the default camera state emitted by PixelWorldBridge::mount().
    sync_mount_epoch_reset(&mut runtime, 2);
    apply_external_render_snapshot(
        &mut runtime,
        true,
        RenderSnapshot::Changed {
            version: 3,
            state: Some(Box::new(state)),
        },
    );
    assert_eq!(runtime.mounted_epoch, 2);
    assert!((runtime.camera.zoom - 1.0).abs() < 1e-9);
    assert_eq!(runtime.camera.pan_x_px, 0.0);
    assert_eq!(runtime.camera.pan_y_px, 0.0);
    assert!(!runtime.camera_user_override);
    assert_eq!(runtime.active_follow_target, None);
    assert_eq!(runtime.last_canvas_css, None);
}

#[test]
fn backing_frame_matches_desired_tolerates_fractional_dpi_rounding_only() {
    let desired = pixel_pipeline::desired_frame(bevy::math::DVec2::new(1024.4, 576.4), 1.25)
        .expect("valid desired frame");
    assert_eq!(desired, UVec2::new(1280, 720));
    // winit .round() can produce 1281x721 on fractional CSS/DPI sizes; tolerance must accept <= 2px
    assert!(backing_frame_matches_desired(
        UVec2::new(1281, 721),
        desired
    ));
    assert!(backing_frame_matches_desired(
        UVec2::new(1280, 720),
        desired
    ));
    // Unresized default 960x540 or zero-sized buffers must still be rejected
    assert!(!backing_frame_matches_desired(
        UVec2::new(960, 540),
        desired
    ));
    assert!(!backing_frame_matches_desired(UVec2::new(0, 720), desired));
    assert!(!backing_frame_matches_desired(
        UVec2::new(1283, 720),
        desired
    ));
}

#[test]
fn pointer_click_micro_jitter_preserves_autofit_and_follow_until_drag_threshold() {
    let mut runtime = BevyRuntimeState {
        mounted: true,
        render_state: Some(sample_render_state_for_camera("agent")),
        render_version: 1,
        camera_fit_version: 1,
        active_follow_target: Some(FocusTarget {
            kind: "agent".into(),
            id: "agent-0".into(),
        }),
        hit_regions: vec![HitRegion {
            kind: "agent",
            id: "agent-0".into(),
            left: 90.0,
            top: 90.0,
            right: 110.0,
            bottom: 110.0,
        }],
        ..Default::default()
    };

    // <= 4px click micro-jitter must NOT trigger manual camera override, pan drift, or follow loss
    process_input_event(
        &mut runtime,
        InputEvent::PointerDown {
            x: 100.0,
            y: 100.0,
            pointer_id: 7,
        },
    );
    process_input_event(
        &mut runtime,
        InputEvent::PointerMove {
            x: 102.5,
            y: 102.0,
            is_leave: false,
            pointer_id: 7,
        },
    );
    assert!(!runtime.camera_user_override);
    assert_eq!(runtime.camera.pan_x_px, 0.0);
    assert_eq!(runtime.camera.pan_y_px, 0.0);
    assert!(runtime.active_follow_target.is_some());
    assert_eq!(
        runtime.pointer_click_target,
        Some(Some(("agent".into(), "agent-0".into())))
    );
    process_input_event(&mut runtime, InputEvent::PointerUp { pointer_id: 7 });

    // > 4px drag latches moved=true, pans camera, cancels follow, and suppresses click selection
    process_input_event(
        &mut runtime,
        InputEvent::PointerDown {
            x: 100.0,
            y: 100.0,
            pointer_id: 8,
        },
    );
    process_input_event(
        &mut runtime,
        InputEvent::PointerMove {
            x: 112.0,
            y: 94.0,
            is_leave: false,
            pointer_id: 8,
        },
    );
    assert!(runtime.camera_user_override);
    assert_eq!(runtime.camera.pan_x_px, 12.0);
    assert_eq!(runtime.camera.pan_y_px, -6.0);
    assert_eq!(runtime.active_follow_target, None);
    assert_eq!(runtime.pointer_click_target, Some(None));
    // Dragging back within 4px of origin stays latched once drag has started
    process_input_event(
        &mut runtime,
        InputEvent::PointerMove {
            x: 101.0,
            y: 100.0,
            is_leave: false,
            pointer_id: 8,
        },
    );
    assert_eq!(runtime.camera.pan_x_px, 1.0);
    process_input_event(&mut runtime, InputEvent::PointerUp { pointer_id: 8 });

    // Synthetic pointer_id == -99 reset pan (< 4px) still applies immediately
    process_input_event(
        &mut runtime,
        InputEvent::PointerDown {
            x: 0.0,
            y: 0.0,
            pointer_id: -99,
        },
    );
    process_input_event(
        &mut runtime,
        InputEvent::PointerMove {
            x: -1.0,
            y: 0.0,
            is_leave: false,
            pointer_id: -99,
        },
    );
    process_input_event(&mut runtime, InputEvent::PointerUp { pointer_id: -99 });
    assert_eq!(runtime.camera.pan_x_px, 0.0);
}
