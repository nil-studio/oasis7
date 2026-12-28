use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::mem;
use std::time::Duration;

use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowPlugin};
use bevy::winit::{UpdateMode, WinitSettings};
use js_sys::{Function, Object, Reflect};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use serde_wasm_bindgen::{Serializer, from_value};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

mod bridge_api;
mod canvas2d_backend;
mod canvas_projection;
use canvas_projection::to_canvas_point_unsnapped;
mod display_metrics;
mod display_profile;
mod facility_signature;
mod host_render_input;
mod host_state;
mod native_fonts;
mod overview_query;
mod pixel_pipeline;
mod pointer_gesture;
mod presentation_clock;
mod render;
mod render_signature;
mod runtime_loop;
#[path = "lib_test_hit_targets.rs"]
mod test_hit_targets;
mod wire_types;
mod world_materials;
mod world_strokes;

use render_signature::{
    camera_content_signature, hash_f64, hash_position, render_content_signature,
    shared_animation_version,
};
#[cfg(test)]
use runtime_loop::process_input_event;
use runtime_loop::{boot_bevy_app, click_selection_from_hit, hit_test, push_input_event};
#[cfg(test)]
use test_hit_targets::hotspot_test_hit_targets;
use test_hit_targets::{publish_hotspot_test_hit_targets, publish_location_test_hit_targets};
use wire_types::*;

thread_local! {
    static BRIDGE_SHARED: RefCell<BridgeSharedState> = RefCell::new(BridgeSharedState::default());
}

#[path = "settled_landmark_stamps.rs"]
mod settled_landmark_stamps;
#[path = "spatial_display.rs"]
mod spatial_display;

pub(crate) const MIN_CAMERA_ZOOM: f64 = 0.5;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct RenderPresentation {
    #[serde(default)]
    legend_filter: Option<String>,
    #[serde(default)]
    density_mode: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct RenderState {
    #[serde(default)]
    presentation: RenderPresentation,
    #[serde(default)]
    display_profile: display_profile::DisplayProfile,
    #[serde(default)]
    display_source_cut: Option<String>,
    #[serde(default)]
    overview_query_context: Option<Value>,
    #[serde(default)]
    exploration_mode: bool,
    #[serde(default)]
    navigation: Option<navigation::Navigation>,
    #[serde(default = "default_render_locale")]
    locale: String,
    world_bounds: Option<WorldBounds>,
    locations: Vec<Location>,
    #[serde(default)]
    fragment_terrain: Vec<FragmentTerrainPatch>,
    #[serde(default)]
    micro_depot_facilities: Vec<MicroDepotFacility>,
    #[serde(default)]
    module_visual_entities: Vec<ModuleVisualEntity>,
    agents: Vec<Agent>,
    links: Vec<Link>,
    #[serde(default)]
    social_links: Vec<SocialLink>,
    visual_hotspots: Vec<VisualHotspot>,
    #[serde(default)]
    industry_aggregates: Vec<spatial_display::SpatialVisual>,
    #[serde(default)]
    world_events: Vec<spatial_display::SpatialVisual>,
    #[serde(default)]
    spatial_crises: Vec<spatial_display::SpatialVisual>,
    #[serde(default)]
    site_beacons: Vec<spatial_display::SpatialVisual>,
    #[serde(default)]
    settled_landmark_stamps: Vec<settled_landmark_stamps::SettledLandmarkStampVisual>,
    selection: Option<Selection>,
    #[serde(default)]
    receipt_target: Option<ReceiptTarget>,
    #[serde(default)]
    recommended_target: Option<RecommendedTarget>,
    #[serde(default)]
    active_intent_target: Option<ActiveIntentTarget>,
}

#[derive(Clone, Debug, Serialize)]
struct CameraStatePayload {
    zoom: f64,
    pan_x_px: f64,
    pan_y_px: f64,
}
#[derive(Clone, Debug)]
struct CameraState {
    zoom: f64,
    pan_x_px: f64,
    pan_y_px: f64,
}
impl Default for CameraState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x_px: 0.0,
            pan_y_px: 0.0,
        }
    }
}
#[derive(Clone, Debug)]
struct DragState {
    pointer_id: i32,
    start_x: f64,
    start_y: f64,
    start_pan_x: f64,
    start_pan_y: f64,
    moved: bool,
}
#[derive(Clone, Debug, PartialEq)]
struct HitRegion {
    kind: &'static str,
    id: String,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct HotspotTestHitTarget {
    kind: &'static str,
    id: String,
    canvas_x: f64,
    canvas_y: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct LocationTestHitTarget {
    id: String,
    canvas_x: f64,
    canvas_y: f64,
}

const HOTSPOT_TEST_READBACK_CONTRACT: &str = "oasis7_hotspot_pointer_evidence_v1";
const LOCATION_TEST_READBACK_CONTRACT: &str = "oasis7_location_frame_evidence_v1";

#[derive(Clone, Debug)]
enum InputEvent {
    PointerDown {
        x: f64,
        y: f64,
        pointer_id: i32,
    },
    PointerMove {
        x: f64,
        y: f64,
        is_leave: bool,
        pointer_id: i32,
    },
    PointerUp {
        pointer_id: i32,
    },
    Wheel {
        delta_y: f64,
    },
    Click {
        x: f64,
        y: f64,
    },
    SetZoom {
        zoom: f64,
    },
    PanToRatio {
        ratio_x: f64,
        ratio_y: f64,
    },
    FocusSelection {
        kind: String,
        id: String,
        zoom: Option<f64>,
    },
    FitWorld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Resource)]
pub(crate) struct AppBackendTag(pub(crate) canvas2d_backend::BackendMode);

#[derive(Default)]
struct BridgeSharedState {
    backend_mode: Option<canvas2d_backend::BackendMode>,
    reduced_motion: bool,
    booted: bool,
    mounted: bool,
    canvas_selector: Option<String>,
    #[cfg(target_arch = "wasm32")]
    bound_webgl_canvas: Option<HtmlCanvasElement>,
    #[cfg(target_arch = "wasm32")]
    active_canvas: Option<HtmlCanvasElement>,
    mount_epoch: u64,
    mount_render_version: u64,
    presented_mount_epoch: u64,
    render_state: Option<RenderState>,
    render_version: u64,
    animation_version: u64,
    input_events: Vec<InputEvent>,
    on_event: Option<Function>,
    on_fatal: Option<Function>,
    hotspot_test_targets: Vec<HotspotTestHitTarget>,
    location_test_targets: Vec<LocationTestHitTarget>,
}

#[derive(Resource, Default)]
struct BevyRuntimeState {
    reduced_motion: bool,
    mounted: bool,
    mounted_epoch: u64,
    render_state: Option<RenderState>,
    render_version: u64,
    animation_version: u64,
    render_content_signature: u64,
    needs_reconcile: bool,
    animation_dirty: bool,
    reactive_scheduling: bool,
    camera: CameraState,
    camera_fit_version: u64,
    overview: overview_query::Runtime,
    last_canvas_size: Option<(u32, u32)>,
    last_canvas_css: Option<(f64, f64)>,
    last_pixel_layout: Option<pixel_pipeline::PixelLayout>,
    camera_user_override: bool,
    pending_focus_target: Option<FocusTarget>,
    pending_fit_bounds: Option<Value>,
    active_follow_target: Option<FocusTarget>,
    drag_state: Option<DragState>,
    pointer_click_target: Option<Option<(String, String)>>,
    hit_regions: Vec<HitRegion>,
    hit_region_cache_key: Option<HitRegionCacheKey>,
    hit_regions_dirty: bool,
    hover_key: Option<String>,
    grid_layout: Option<render::GridLayoutKey>,
    fragment_entities: HashMap<String, Entity>,
    micro_depot_entities: HashMap<String, Entity>,
    module_visual_entities: HashMap<String, Entity>,
    location_entities: HashMap<String, Entity>,
    agent_entities: HashMap<String, Entity>,
    link_entities: HashMap<String, Entity>,
    hotspot_entities: HashMap<String, Entity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HitRegionCacheKey {
    render_version: u64,
    width_px: u32,
    height_px: u32,
    camera_zoom_bits: u64,
    camera_pan_x_bits: u64,
    camera_pan_y_bits: u64,
}

impl HitRegionCacheKey {
    fn new(runtime: &BevyRuntimeState, width: f64, height: f64) -> Self {
        Self {
            render_version: runtime.render_version,
            width_px: width.round().max(0.0) as u32,
            height_px: height.round().max(0.0) as u32,
            camera_zoom_bits: runtime.camera.zoom.to_bits(),
            camera_pan_x_bits: runtime.camera.pan_x_px.to_bits(),
            camera_pan_y_bits: runtime.camera.pan_y_px.to_bits(),
        }
    }
}

#[derive(Default)]
enum RenderSnapshot {
    #[default]
    Unchanged,
    Changed {
        version: u64,
        state: Option<Box<RenderState>>,
    },
}

#[derive(Default)]
struct SharedSnapshot {
    mounted: bool,
    mount_epoch: u64,
    render: RenderSnapshot,
    input_events: Vec<InputEvent>,
}

#[wasm_bindgen]
pub struct PixelWorldBridge {
    mounted: bool,
    on_event: Function,
    on_fatal: Function,
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.min(max).max(min)
}

fn js_value_from_serializable<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value
        .serialize(&Serializer::json_compatible())
        .map_err(|error| JsValue::from_str(&format!("serialize js payload failed: {error}")))
}

fn render_state_fatal_value(code: &str, message: &str) -> JsValue {
    js_value_from_serializable(&json!({
        "fatal": {
            "code": code,
            "message": message,
        }
    }))
    .unwrap_or_else(|_| {
        let root = Object::new();
        let fatal = Object::new();
        let _ = Reflect::set(&fatal, &JsValue::from_str("code"), &JsValue::from_str(code));
        let _ = Reflect::set(
            &fatal,
            &JsValue::from_str("message"),
            &JsValue::from_str(message),
        );
        let _ = Reflect::set(&root, &JsValue::from_str("fatal"), &fatal);
        root.into()
    })
}

fn status_value(status: &str) -> JsValue {
    js_value_from_serializable(&json!({ "status": status })).unwrap_or(JsValue::NULL)
}

fn parse_render_state(raw: JsValue) -> Result<RenderState, JsValue> {
    from_value(raw)
        .map_err(|error| JsValue::from_str(&format!("render state parse failed: {error}")))
}

#[wasm_bindgen]
pub fn build_pixel_world_render_state(raw_input: JsValue) -> JsValue {
    let input: Value = match from_value(raw_input) {
        Ok(value) => value,
        Err(error) => {
            return render_state_fatal_value(
                "pixel_world_render_state_parse_failed",
                &format!("render state input parse failed: {error}"),
            );
        }
    };
    let render_state = host_state::build_render_state(&input);
    js_value_from_serializable(&render_state).unwrap_or_else(|error| {
        render_state_fatal_value(
            "pixel_world_render_state_serialize_failed",
            &error
                .as_string()
                .unwrap_or_else(|| "render state serialization failed".to_string()),
        )
    })
}

/// Canonical bounded JSON transport avoids per-property JS/WASM crossings.
#[wasm_bindgen]
pub fn build_pixel_world_render_state_json(raw_input: &str) -> JsValue {
    match host_render_input::derive(raw_input) {
        Ok(state) => js_value_from_serializable(&state).unwrap_or_else(|_| {
            render_state_fatal_value(
                "pixel_world_render_state_serialize_failed",
                "render output unavailable",
            )
        }),
        Err(error) => render_state_fatal_value("pixel_world_render_state_parse_failed", &error),
    }
}

fn fallback_point_for_entity(
    id: &str,
    width: f64,
    height: f64,
    camera: &CameraState,
) -> (f64, f64) {
    let hash_x = ((id.len() * 29) as f64) % (width - 72.0).max(40.0);
    let hash_y = ((id.len() * 17) as f64) % (height - 88.0).max(48.0);
    to_canvas_point(
        &Position {
            x_cm: 36.0 + hash_x,
            y_cm: 44.0 + hash_y,
            z_cm: 0.0,
        },
        &WorldBounds {
            width_cm: width.max(1.0),
            depth_cm: height.max(1.0),
            height_cm: 0.0,
        },
        width,
        height,
        camera,
    )
    .unwrap_or((width / 2.0, height / 2.0))
}

fn to_canvas_point(
    position: &Position,
    world_bounds: &WorldBounds,
    width: f64,
    height: f64,
    camera: &CameraState,
) -> Option<(f64, f64)> {
    let (x, y) = to_canvas_point_unsnapped(position, world_bounds, width, height, camera)?;
    let point = bevy::math::DVec2::new(x, y);
    let point = pixel_pipeline::canvas_layout(width, height)
        .map(|layout| {
            layout.snap(
                point,
                bevy::math::DVec2::new(camera.pan_x_px, camera.pan_y_px),
            )
        })
        .unwrap_or(point);
    Some((point.x as f64, point.y as f64))
}

fn agent_pixel_scale(width: f64, height: f64) -> Vec2 {
    pixel_pipeline::canvas_layout(width, height)
        .map(|layout| layout.pixel_css())
        .unwrap_or(Vec2::ONE)
}

fn to_bevy_translation(canvas_x: f64, canvas_y: f64, width: f64, height: f64, z: f32) -> Vec3 {
    Vec3::new(
        (canvas_x - (width / 2.0)) as f32,
        ((height / 2.0) - canvas_y) as f32,
        z,
    )
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn active_dom_canvas() -> Option<HtmlCanvasElement> {
    BRIDGE_SHARED.with(|shared| {
        let shared = shared.borrow();
        if let Some(canvas) = shared.active_canvas.as_ref().filter(|c| c.is_connected()) {
            return Some(canvas.clone());
        }
        let selector = shared.canvas_selector.as_deref()?;
        let document = web_sys::window()?.document()?;
        document
            .query_selector(selector)
            .ok()??
            .dyn_into::<HtmlCanvasElement>()
            .ok()
    })
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) fn backing_frame_matches_desired(actual: UVec2, desired: UVec2) -> bool {
    actual.min_element() > 0
        && desired.min_element() > 0
        && actual.x.abs_diff(desired.x) <= 2
        && actual.y.abs_diff(desired.y) <= 2
}

pub(crate) fn notify_frame_presented(backend: canvas2d_backend::BackendMode, render_version: u64) {
    let event_to_emit = BRIDGE_SHARED.with(|shared| {
        let mut shared = shared.borrow_mut();
        if !shared.mounted
            || shared.backend_mode != Some(backend)
            || render_version < shared.mount_render_version
            || shared.presented_mount_epoch >= shared.mount_epoch
        {
            return None;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let Some(canvas) = shared.active_canvas.as_ref() else {
                return None;
            };
            if !canvas.is_connected() || canvas.width() == 0 || canvas.height() == 0 {
                return None;
            }
            if backend == canvas2d_backend::BackendMode::WebGl2 {
                if shared.bound_webgl_canvas.as_ref() != Some(canvas) {
                    return None;
                }
                if canvas.get_attribute("alt").as_deref() != Some("Pixel World Embedded Runtime") {
                    return None;
                }
            }
            let rect = canvas.get_bounding_client_rect();
            let dpr = web_sys::window().map_or(1.0, |w| w.device_pixel_ratio());
            let Some(desired) = pixel_pipeline::desired_frame(
                bevy::math::DVec2::new(rect.width(), rect.height()),
                dpr,
            ) else {
                return None;
            };
            if !backing_frame_matches_desired(UVec2::new(canvas.width(), canvas.height()), desired)
            {
                return None;
            }
        }
        shared.presented_mount_epoch = shared.mount_epoch;
        Some(json!({
            "type": "first_frame_presented",
            "backend": backend.as_str(),
            "mount_epoch": shared.mount_epoch,
            "render_version": render_version,
        }))
    });
    #[cfg(target_arch = "wasm32")]
    if let Some(payload) = event_to_emit {
        let _ = emit_event_value(&payload);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = event_to_emit;
}

#[cfg(target_arch = "wasm32")]
fn renderer_to_css_scale(width: f64, height: f64) -> Vec2 {
    let Some(canvas) = active_dom_canvas() else {
        return Vec2::ONE;
    };
    let rect = canvas.get_bounding_client_rect();
    let css_width = rect.width();
    let css_height = rect.height();
    if !css_width.is_finite() || !css_height.is_finite() || css_width <= 0.0 || css_height <= 0.0 {
        return Vec2::ONE;
    }
    Vec2::new((width / css_width) as f32, (height / css_height) as f32)
}

#[cfg(not(target_arch = "wasm32"))]
fn renderer_to_css_scale(_width: f64, _height: f64) -> Vec2 {
    Vec2::ONE
}

fn sprite_for_square(color: Color, size: f32) -> Sprite {
    Sprite::from_color(color, Vec2::splat(size))
}

fn sprite_for_rect(color: Color, width: f32, height: f32) -> Sprite {
    Sprite::from_color(color, Vec2::new(width, height))
}

fn transform_for_line(
    from_x: f64,
    from_y: f64,
    to_x: f64,
    to_y: f64,
    width: f64,
    height: f64,
    z: f32,
) -> Transform {
    let mid_x = (from_x + to_x) / 2.0;
    let mid_y = (from_y + to_y) / 2.0;
    let angle = (-(to_y - from_y)).atan2(to_x - from_x) as f32;
    let mut transform =
        Transform::from_translation(to_bevy_translation(mid_x, mid_y, width, height, z));
    transform.rotation = Quat::from_rotation_z(angle);
    transform
}

fn emit_event_value(value: &Value) -> Result<(), JsValue> {
    let payload = js_value_from_serializable(value)?;
    let callback = BRIDGE_SHARED.with(|shared| {
        shared
            .borrow()
            .on_event
            .clone()
            .ok_or_else(|| JsValue::from_str("event callback missing"))
    })?;
    callback
        .call1(&JsValue::NULL, &payload)
        .map(|_| ())
        .map_err(|_| JsValue::from_str("event callback failed"))
}

#[path = "camera_viewport.rs"]
mod camera_viewport;

fn emit_camera_state(camera: &CameraState) -> Result<(), JsValue> {
    emit_event_value(&json!({
        "type": "camera_state_changed",
        "camera": CameraStatePayload {
            zoom: camera.zoom,
            pan_x_px: camera.pan_x_px,
            pan_y_px: camera.pan_y_px,
        }
    }))
}

fn emit_fatal_payload(message: &str) -> JsValue {
    let payload = json!({
        "code": "pixel_world_renderer_fatal",
        "message": message,
    });
    if let Ok(js_payload) = js_value_from_serializable(&payload) {
        let on_fatal = BRIDGE_SHARED.with(|shared| shared.borrow().on_fatal.clone());
        if let Some(on_fatal) = on_fatal {
            let _ = on_fatal.call1(&JsValue::NULL, &js_payload);
        }
    }
    js_value_from_serializable(&json!({ "status": "unavailable", "fatal": payload }))
        .unwrap_or_else(|_| status_value("unavailable"))
}

fn shared_snapshot(current_render_version: u64) -> SharedSnapshot {
    BRIDGE_SHARED.with(|shared| {
        let mut shared = shared.borrow_mut();
        let render = if shared.render_version == current_render_version {
            RenderSnapshot::Unchanged
        } else {
            RenderSnapshot::Changed {
                version: shared.render_version,
                state: shared.render_state.clone().map(Box::new),
            }
        };
        SharedSnapshot {
            mounted: shared.mounted,
            mount_epoch: shared.mount_epoch,
            render,
            input_events: mem::take(&mut shared.input_events),
        }
    })
}

#[path = "navigation.rs"]
mod navigation;

fn focus_target_from_render_state(render_state: Option<&RenderState>) -> Option<FocusTarget> {
    let selection = render_state?.selection.as_ref()?;
    Some(FocusTarget {
        kind: selection.kind.clone(),
        id: selection.id.clone(),
    })
}

pub(crate) fn sync_mount_epoch_reset(runtime: &mut BevyRuntimeState, mount_epoch: u64) {
    if mount_epoch == 0 || runtime.mounted_epoch == mount_epoch {
        return;
    }
    runtime.mounted_epoch = mount_epoch;
    runtime.camera = CameraState::default();
    runtime.camera_fit_version = 0;
    runtime.camera_user_override = false;
    runtime.last_canvas_size = None;
    runtime.last_canvas_css = None;
    runtime.last_pixel_layout = None;
    runtime.active_follow_target = None;
    runtime.pending_focus_target = None;
    runtime.pending_fit_bounds = None;
    runtime.drag_state = None;
    runtime.overview.retire_seen();
    runtime.hit_regions_dirty = true;
    runtime.needs_reconcile = true;
}

fn apply_external_render_snapshot(
    runtime: &mut BevyRuntimeState,
    mounted: bool,
    render: RenderSnapshot,
) {
    runtime.mounted = mounted;
    let RenderSnapshot::Changed {
        version: render_version,
        state: render_state,
    } = render
    else {
        return;
    };

    navigation::reset_if_detached(runtime, render_state.as_deref());
    let previous_focus_target = focus_target_from_render_state(runtime.render_state.as_ref());
    let next_focus_target = focus_target_from_render_state(render_state.as_deref());
    let navigation_changed =
        navigation::prepare_camera(runtime, render_state.as_deref(), render_version);
    let next_signature = render_content_signature(render_state.as_deref());
    let content_changed = next_signature != runtime.render_content_signature;
    let camera_content_changed = camera_content_signature(render_state.as_deref())
        != camera_content_signature(runtime.render_state.as_ref());
    if camera_content_changed
        && !render_state
            .as_ref()
            .is_some_and(|state| state.exploration_mode)
    {
        runtime.camera_fit_version = 0;
        runtime.last_canvas_size = None;
        runtime.last_canvas_css = None;
        runtime.camera_user_override = false;
        runtime.hit_regions_dirty = true;
    }
    runtime.render_content_signature = next_signature;
    if render_state
        .as_ref()
        .is_some_and(|state| state.exploration_mode)
    {
        navigation::apply(runtime, render_state.as_deref(), camera_content_changed);
    } else if next_focus_target != previous_focus_target {
        runtime.pending_focus_target = next_focus_target.clone();
        runtime.active_follow_target = next_focus_target
            .as_ref()
            .filter(|target| target.kind == "agent")
            .cloned();
    } else if camera_content_changed
        && let Some(follow_target) = runtime.active_follow_target.clone()
    {
        runtime.pending_focus_target = Some(follow_target);
    }
    runtime.render_version = render_version;
    runtime.render_state = render_state.map(|state| *state);
    runtime.needs_reconcile =
        content_changed || next_focus_target != previous_focus_target || navigation_changed;
    runtime.hit_regions_dirty |=
        camera_content_changed || next_focus_target != previous_focus_target;
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;
