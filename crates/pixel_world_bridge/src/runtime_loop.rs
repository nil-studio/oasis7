use super::*;

pub(crate) fn push_input_event(event: InputEvent) {
    BRIDGE_SHARED.with(|shared| {
        shared.borrow_mut().input_events.push(event);
    });
}

pub(crate) fn boot_bevy_app(canvas_selector: String) {
    let mut app = App::new();
    app.insert_resource(ClearColor(Color::srgb_u8(10, 18, 26)));
    app.insert_resource(BevyRuntimeState::default());
    app.insert_resource(AppBackendTag(canvas2d_backend::BackendMode::WebGl2));
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Pixel World Embedded Runtime".to_string(),
            resolution: (960u32, 540u32).into(),
            canvas: Some(canvas_selector),
            fit_canvas_to_parent: true,
            prevent_default_event_handling: false,
            ..default()
        }),
        ..default()
    }));
    native_fonts::install(&mut app);
    app.insert_resource(WinitSettings {
        // Pointer/window events wake immediately; the timeout is only the
        // low-power ambient animation heartbeat and stays below the 12 Hz cap.
        focused_mode: UpdateMode::reactive(Duration::from_millis(500)),
        unfocused_mode: UpdateMode::reactive_low_power(Duration::from_millis(500)),
    });
    app.add_systems(Startup, pixel_pipeline::setup);
    display_metrics::install(&mut app);
    app.add_systems(
        Update,
        (
            sync_external_state,
            pixel_pipeline::sync_canvas_backing,
            pixel_pipeline::resize,
            render::render_scene,
            world_materials::reconcile,
            render::label_budget::enforce_label_budget,
            pixel_pipeline::assign_layers,
        )
            .chain(),
    );
    app.run();
}

pub(crate) fn hit_test(hit_regions: &[HitRegion], x: f64, y: f64) -> Option<(String, String)> {
    for region in hit_regions.iter().rev() {
        if x >= region.left && x <= region.right && y >= region.top && y <= region.bottom {
            return Some((region.kind.to_string(), region.id.clone()));
        }
    }
    None
}

pub(crate) fn click_selection_from_hit(hit: Option<(String, String)>) -> Option<(String, String)> {
    hit.filter(|(kind, _)| kind != "hotspot")
}

fn max_zoom_for_runtime(runtime: &BevyRuntimeState) -> f64 {
    if runtime
        .render_state
        .as_ref()
        .is_some_and(|state| state.exploration_mode)
    {
        navigation::MAX_EXPLORATION_ZOOM
    } else {
        3.5
    }
}

pub(crate) fn process_input_event(runtime: &mut BevyRuntimeState, event: InputEvent) {
    match event {
        InputEvent::PointerDown { x, y, pointer_id } => {
            runtime.pointer_click_target = Some(hit_test(&runtime.hit_regions, x, y));
            runtime.drag_state = Some(DragState {
                pointer_id,
                start_x: x,
                start_y: y,
                start_pan_x: runtime.camera.pan_x_px,
                start_pan_y: runtime.camera.pan_y_px,
                moved: pointer_id == -99,
            });
        }
        InputEvent::PointerMove {
            x,
            y,
            is_leave,
            pointer_id,
        } => {
            if let Some((start_pan_x, start_pan_y, start_x, start_y, moved)) = runtime
                .drag_state
                .as_mut()
                .filter(|drag_state| drag_state.pointer_id == pointer_id)
                .map(|drag_state| {
                    if !drag_state.moved
                        && (x - drag_state.start_x).hypot(y - drag_state.start_y) > 4.0
                    {
                        drag_state.moved = true;
                    }
                    (
                        drag_state.start_pan_x,
                        drag_state.start_pan_y,
                        drag_state.start_x,
                        drag_state.start_y,
                        drag_state.moved,
                    )
                })
            {
                if !moved {
                    return;
                }
                runtime.pointer_click_target = Some(None);
                runtime.camera.pan_x_px = start_pan_x + (x - start_x);
                runtime.camera.pan_y_px = start_pan_y + (y - start_y);
                runtime.camera_user_override = true;
                navigation::retire_overview_after_manual_camera(runtime);
                runtime.active_follow_target = None;
                runtime.pending_focus_target = None;
                runtime.pending_fit_bounds = None;
                runtime.hit_regions_dirty = true;
                let _ = camera_viewport::emit(&runtime);
                return;
            }

            if is_leave {
                if runtime.hover_key.take().is_some() {
                    let _ = emit_event_value(
                        &json!({ "type": "hover_entity", "selection": Value::Null }),
                    );
                }
                return;
            }

            let hit = hit_test(&runtime.hit_regions, x, y);
            let hover_key = hit.as_ref().map(|(kind, id)| format!("{kind}/{id}"));
            if hover_key == runtime.hover_key {
                return;
            }
            runtime.hover_key = hover_key;
            let selection = hit
                .map(|(kind, id)| json!({ "kind": kind, "id": id }))
                .unwrap_or(Value::Null);
            let _ = emit_event_value(&json!({ "type": "hover_entity", "selection": selection }));
        }
        InputEvent::PointerUp { pointer_id } => {
            if runtime
                .drag_state
                .as_ref()
                .map(|drag_state| drag_state.pointer_id == pointer_id)
                .unwrap_or(false)
            {
                runtime.drag_state = None;
            }
        }
        InputEvent::Wheel { delta_y } => {
            let factor = if delta_y < 0.0 { 1.12 } else { 0.89 };
            let max_zoom = max_zoom_for_runtime(runtime);
            runtime.camera.zoom = clamp(runtime.camera.zoom * factor, MIN_CAMERA_ZOOM, max_zoom);
            runtime.camera_user_override = true;
            navigation::retire_overview_after_manual_camera(runtime);
            runtime.active_follow_target = None;
            runtime.pending_focus_target = None;
            runtime.pending_fit_bounds = None;
            runtime.hit_regions_dirty = true;
            let _ = camera_viewport::emit(&runtime);
        }
        InputEvent::SetZoom { zoom } => {
            if zoom.is_finite() {
                let max_zoom = max_zoom_for_runtime(runtime);
                runtime.camera.zoom = clamp(zoom, MIN_CAMERA_ZOOM, max_zoom);
                runtime.camera_user_override = true;
                navigation::retire_overview_after_manual_camera(runtime);
                runtime.active_follow_target = None;
                runtime.pending_focus_target = None;
                runtime.pending_fit_bounds = None;
                runtime.hit_regions_dirty = true;
                let _ = camera_viewport::emit(&runtime);
            }
        }
        InputEvent::PanToRatio { ratio_x, ratio_y } => {
            let (width, height) = runtime.last_canvas_css.unwrap_or((960.0, 540.0));
            let rx = clamp(ratio_x, 0.0, 1.0);
            let ry = clamp(ratio_y, 0.0, 1.0);
            let zoom = runtime.camera.zoom.max(0.5);
            let base_x = 20.0 + rx * (width - 40.0).max(1.0);
            let base_y = 20.0 + ry * (height - 40.0).max(1.0);
            runtime.camera.pan_x_px = -((base_x - width / 2.0) * zoom);
            runtime.camera.pan_y_px = -((base_y - height / 2.0) * zoom);
            runtime.camera_user_override = true;
            navigation::retire_overview_after_manual_camera(runtime);
            runtime.active_follow_target = None;
            runtime.pending_focus_target = None;
            runtime.pending_fit_bounds = None;
            runtime.hit_regions_dirty = true;
            let _ = camera_viewport::emit(&runtime);
        }
        InputEvent::FocusSelection { kind, id, zoom } => {
            if let Some(target_zoom) = zoom.filter(|z| z.is_finite()) {
                let max_zoom = max_zoom_for_runtime(runtime);
                runtime.camera.zoom = clamp(target_zoom, MIN_CAMERA_ZOOM, max_zoom);
            }
            navigation::retire_overview_after_manual_camera(runtime);
            runtime.active_follow_target = None;
            runtime.pending_fit_bounds = None;
            runtime.pending_focus_target = Some(FocusTarget { kind, id });
            runtime.hit_regions_dirty = true;
        }
        InputEvent::FitWorld => {
            navigation::retire_overview_after_manual_camera(runtime);
            runtime.active_follow_target = None;
            runtime.pending_focus_target = None;
            runtime.pending_fit_bounds = None;
            runtime.camera_fit_version = 0;
            runtime.camera_user_override = false;
            runtime.hit_regions_dirty = true;
        }
        InputEvent::Click { x, y } => {
            if let Some((kind, id)) = pointer_gesture::click_selection(runtime, x, y) {
                let _ = emit_event_value(&json!({
                    "type": "select_entity",
                    "selection": { "kind": kind, "id": id }
                }));
            }
        }
    }
}

pub(crate) fn sync_external_state(
    backend_tag: Option<Res<AppBackendTag>>,
    mut runtime: ResMut<BevyRuntimeState>,
) {
    if let Some(tag) = backend_tag {
        let is_active_backend =
            BRIDGE_SHARED.with(|shared| shared.borrow().backend_mode == Some(tag.0));
        if !is_active_backend {
            return;
        }
    }
    runtime.reactive_scheduling = true;
    let snapshot = shared_snapshot(runtime.render_version);
    let SharedSnapshot {
        mounted,
        mount_epoch,
        render,
        input_events,
    } = snapshot;
    sync_mount_epoch_reset(&mut runtime, mount_epoch);
    apply_external_render_snapshot(&mut runtime, mounted, render);

    let has_input = !input_events.is_empty();
    for event in input_events {
        process_input_event(&mut runtime, event);
    }
    runtime.needs_reconcile |= has_input;
    let animation_version = shared_animation_version();
    runtime.reduced_motion = BRIDGE_SHARED.with(|shared| shared.borrow().reduced_motion);
    runtime.animation_dirty |= animation_version != runtime.animation_version;
    if runtime.animation_dirty {
        runtime.animation_version = animation_version;
    }
}
