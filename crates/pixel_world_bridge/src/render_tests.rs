use super::*;
use bevy::app::{App, Update};
use bevy::color::Alpha;
use bevy::window::Window;
use image::{Rgba, RgbaImage};
use serde::Serialize;
use std::fs;
use std::path::Path;
#[path = "render_test_fixtures.rs"]
mod fixtures;
#[path = "render_raster_readback.rs"]
mod raster_readback;
use fixtures::{
    sample_render_state_with_beacon_candidates, sample_render_state_with_hotspot_candidates,
    sample_render_state_with_selection, sample_render_state_with_unoccluded_detail_fleck,
    test_runtime,
};
use raster_readback::PixelRegressionSummary;
const VIEWPORT_WIDTH: u32 = 960;
const VIEWPORT_HEIGHT: u32 = 540;
const PIXEL_BACKGROUND: [u8; 4] = [8, 12, 20, 255];
#[derive(Clone, Debug, Serialize)]
struct VisualProbeRow {
    id: String,
    size_px: f32,
    alpha: f32,
    z: f32,
    x: f32,
    y: f32,
}
#[derive(Clone, Debug, Serialize)]
struct VisualProbeSummary {
    fragments: Vec<VisualProbeRow>,
    fragment_shadows: Vec<VisualProbeRow>,
    fragment_insets: Vec<VisualProbeRow>,
    fragment_flecks: Vec<VisualProbeRow>,
    locations: Vec<VisualProbeRow>,
    agents: Vec<VisualProbeRow>,
    agent_cores: Vec<VisualProbeRow>,
    hotspots: Vec<VisualProbeRow>,
    hotspot_cores: Vec<VisualProbeRow>,
    selected_location_cues: Vec<VisualProbeRow>,
    hit_regions: usize,
    fragment_entity_cache_size: usize,
    fragment_shadow_entity_count: usize,
    fragment_inset_entity_count: usize,
    fragment_fleck_entity_count: usize,
    location_entity_cache_size: usize,
    agent_entity_cache_size: usize,
    agent_core_entity_count: usize,
    hotspot_entity_cache_size: usize,
    hotspot_core_entity_count: usize,
}
#[derive(Clone, Debug)]
struct PixelLayer {
    kind: &'static str,
    center_x: f32,
    center_y: f32,
    size: Vec2,
    rotation: f32,
    z: f32,
    rgba: [f32; 4],
}
fn sample_position(x_cm: f64, y_cm: f64) -> Position {
    Position {
        x_cm,
        y_cm,
        z_cm: 0.0,
    }
}
pub(super) fn sample_render_state(fragment_footprint_cm: f64) -> RenderState {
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
            pos: sample_position(1_500_000.0, 1_000_000.0),
            radius_cm: 30_000.0,
            resource_summary: "-".to_string(),
            size_hint_px: Some(10.0),
            marker_role: Some("logic_anchor".to_string()),
            marker_alpha: Some(0.32),
        }],
        fragment_terrain: vec![FragmentTerrainPatch {
            id: "fragment:loc-0:0".to_string(),
            location_id: "loc-0".to_string(),
            pos: sample_position(1_503_000.0, 1_006_000.0),
            footprint_cm: fragment_footprint_cm,
            dominant_compound: "silicate_matrix".to_string(),
            color: [141, 199, 170],
            emphasis: Some(0.58),
        }],
        micro_depot_facilities: vec![],
        module_visual_entities: vec![],
        agents: vec![Agent {
            id: "agent-0".to_string(),
            label: "Survey Agent".to_string(),
            pos: Some(sample_position(1_520_000.0, 1_015_000.0)),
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
            kind: "agent".to_string(),
            id: "agent-0".to_string(),
        }),
        receipt_target: None,
        recommended_target: None,
        active_intent_target: None,
    }
}
pub(super) fn render_test_app(render_state: RenderState) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.init_resource::<Assets<Image>>();
    app.insert_resource(test_runtime(render_state));
    app.world_mut().spawn((
        Window {
            resolution: (VIEWPORT_WIDTH, VIEWPORT_HEIGHT).into(),
            ..Default::default()
        },
        PrimaryWindow,
    ));
    app.add_systems(
        Update,
        (render_scene, label_budget::enforce_label_budget).chain(),
    );
    app.update();
    app
}
fn row(id: &str, sprite: &Sprite, transform: &Transform) -> VisualProbeRow {
    let size = sprite
        .custom_size
        .map(|custom_size| custom_size.x.max(custom_size.y))
        .unwrap_or(0.0);
    VisualProbeRow {
        id: id.to_string(),
        size_px: size,
        alpha: sprite.color.alpha(),
        z: transform.translation.z,
        x: transform.translation.x,
        y: transform.translation.y,
    }
}
fn visual_probe_summary(app: &mut App) -> VisualProbeSummary {
    let world = app.world_mut();
    let mut fragment_query = world.query::<(&PixelWorldFragmentVisual, &Sprite, &Transform)>();
    let fragments = fragment_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect();
    let mut fragment_shadow_query =
        world.query::<(&PixelWorldFragmentShadowVisual, &Sprite, &Transform)>();
    let fragment_shadows = fragment_shadow_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect::<Vec<_>>();
    let mut fragment_inset_query =
        world.query::<(&PixelWorldFragmentInsetVisual, &Sprite, &Transform)>();
    let fragment_insets = fragment_inset_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect::<Vec<_>>();
    let mut fragment_fleck_query =
        world.query::<(&PixelWorldFragmentFleckVisual, &Sprite, &Transform)>();
    let fragment_flecks = fragment_fleck_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect::<Vec<_>>();
    let mut location_query = world.query::<(&PixelWorldLocationVisual, &Sprite, &Transform)>();
    let locations = location_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect();
    let mut agent_query = world.query::<(&PixelWorldAgentVisual, &Sprite, &Transform)>();
    let agents = agent_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect();
    let mut agent_core_query = world.query::<(&PixelWorldAgentCoreVisual, &Sprite, &Transform)>();
    let agent_cores = agent_core_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect::<Vec<_>>();
    let mut hotspot_query = world.query::<(&PixelWorldHotspotVisual, &Sprite, &Transform)>();
    let hotspots = hotspot_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect::<Vec<_>>();
    let mut hotspot_core_query =
        world.query::<(&PixelWorldHotspotCoreVisual, &Sprite, &Transform)>();
    let hotspot_cores = hotspot_core_query
        .iter(world)
        .map(|(visual, sprite, transform)| row(&visual.id, sprite, transform))
        .collect::<Vec<_>>();
    let mut selected_location_cue_query =
        world.query::<(&PixelWorldSelectedLocationCue, &Sprite, &Transform)>();
    let selected_location_cues = selected_location_cue_query
        .iter(world)
        .map(|(cue, sprite, transform)| row(&cue.location_id, sprite, transform))
        .collect();
    let runtime = world.resource::<BevyRuntimeState>();
    VisualProbeSummary {
        fragments,
        fragment_shadows,
        fragment_insets,
        fragment_flecks,
        locations,
        agents,
        agent_cores,
        hotspots,
        hotspot_cores,
        selected_location_cues,
        hit_regions: runtime.hit_regions.len(),
        fragment_entity_cache_size: runtime.fragment_entities.len(),
        fragment_shadow_entity_count: fragment_shadow_query.iter(world).count(),
        fragment_inset_entity_count: fragment_inset_query.iter(world).count(),
        fragment_fleck_entity_count: fragment_fleck_query.iter(world).count(),
        location_entity_cache_size: runtime.location_entities.len(),
        agent_entity_cache_size: runtime.agent_entities.len(),
        agent_core_entity_count: agent_core_query.iter(world).count(),
        hotspot_entity_cache_size: runtime.hotspot_entities.len(),
        hotspot_core_entity_count: hotspot_core_query.iter(world).count(),
    }
}
fn hit_regions(app: &mut App) -> Vec<HitRegion> {
    app.world_mut()
        .resource::<BevyRuntimeState>()
        .hit_regions
        .clone()
}

#[path = "render_navigation_tests.rs"]
mod navigation_tests;

fn pixel_layer(kind: &'static str, sprite: &Sprite, transform: &Transform) -> PixelLayer {
    let size_px = sprite
        .custom_size
        .map(|size| size.x.max(size.y))
        .unwrap_or(0.0);
    let color = sprite.color.to_srgba();
    PixelLayer {
        kind,
        center_x: (VIEWPORT_WIDTH as f32 / 2.0) + transform.translation.x,
        center_y: (VIEWPORT_HEIGHT as f32 / 2.0) - transform.translation.y,
        size: sprite.custom_size.unwrap_or(Vec2::splat(size_px)),
        // Canvas Y points down; both position and rotation must change basis.
        rotation: -transform.rotation.to_euler(EulerRot::XYZ).2,
        z: transform.translation.z,
        rgba: [color.red, color.green, color.blue, color.alpha],
    }
}
#[path = "render_material_pixel_layers.rs"]
mod material_pixel_layers;
fn collect_pixel_layers(app: &mut App) -> Vec<PixelLayer> {
    let world = app.world_mut();
    let mut layers = Vec::new();
    material_pixel_layers::collect(world, &mut layers);
    let mut grid_query = world.query::<(&PixelWorldGridVisual, &Sprite, &Transform)>();
    layers.extend(
        grid_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("grid", sprite, transform)),
    );
    let mut selected_agent_cue_query =
        world.query::<(&PixelWorldSelectedAgentCue, &Sprite, &Transform)>();
    layers.extend(
        selected_agent_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("selected_agent_cue", sprite, transform)),
    );
    let mut active_intent_cue_query =
        world.query::<(&PixelWorldActiveIntentCue, &Sprite, &Transform)>();
    layers.extend(
        active_intent_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("active_intent_cue", sprite, transform)),
    );
    let mut derived_position_cue_query =
        world.query::<(&PixelWorldDerivedPositionCue, &Sprite, &Transform)>();
    layers.extend(
        derived_position_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("derived_position_cue", sprite, transform)),
    );
    let mut missing_position_cue_query =
        world.query::<(&PixelWorldMissingPositionCue, &Sprite, &Transform)>();
    layers.extend(
        missing_position_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("missing_position_cue", sprite, transform)),
    );
    let mut receipt_target_cue_query =
        world.query::<(&PixelWorldReceiptTargetCue, &Sprite, &Transform)>();
    layers.extend(
        receipt_target_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("receipt_target_cue", sprite, transform)),
    );
    let mut recommended_target_cue_query =
        world.query::<(&PixelWorldRecommendedTargetCue, &Sprite, &Transform)>();
    layers.extend(
        recommended_target_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("recommended_target_cue", sprite, transform)),
    );
    let mut fragment_shadow_query =
        world.query::<(&PixelWorldFragmentShadowVisual, &Sprite, &Transform)>();
    layers.extend(
        fragment_shadow_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("fragment_shadow", sprite, transform)),
    );
    let mut fragment_query = world.query::<(&PixelWorldFragmentVisual, &Sprite, &Transform)>();
    layers.extend(
        fragment_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("fragment", sprite, transform)),
    );
    let mut fragment_inset_query =
        world.query::<(&PixelWorldFragmentInsetVisual, &Sprite, &Transform)>();
    layers.extend(
        fragment_inset_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("fragment_inset", sprite, transform)),
    );
    let mut fragment_fleck_query =
        world.query::<(&PixelWorldFragmentFleckVisual, &Sprite, &Transform)>();
    layers.extend(
        fragment_fleck_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("fragment_fleck", sprite, transform)),
    );
    let mut selected_location_cue_query =
        world.query::<(&PixelWorldSelectedLocationCue, &Sprite, &Transform)>();
    layers.extend(
        selected_location_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("selected_location_cue", sprite, transform)),
    );
    let mut location_corner_frame_query =
        world.query::<(&PixelWorldLocationCornerFrame, &Sprite, &Transform)>();
    layers.extend(
        location_corner_frame_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("location_corner_frame", sprite, transform)),
    );
    let mut location_resource_cue_query =
        world.query::<(&PixelWorldLocationResourceCue, &Sprite, &Transform)>();
    layers.extend(
        location_resource_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("location_resource_cue", sprite, transform)),
    );
    let mut location_query = world.query::<(&PixelWorldLocationVisual, &Sprite, &Transform)>();
    layers.extend(
        location_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("location", sprite, transform)),
    );
    let mut agent_query = world.query::<(&PixelWorldAgentVisual, &Sprite, &Transform)>();
    layers.extend(
        agent_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("agent", sprite, transform)),
    );
    let mut agent_core_query = world.query::<(&PixelWorldAgentCoreVisual, &Sprite, &Transform)>();
    layers.extend(
        agent_core_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("agent_core", sprite, transform)),
    );
    let mut agent_power_query = world.query::<(&PixelWorldAgentPowerCue, &Sprite, &Transform)>();
    layers.extend(
        agent_power_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("agent_power_cue", sprite, transform)),
    );
    let mut hotspot_query = world.query::<(&PixelWorldHotspotVisual, &Sprite, &Transform)>();
    layers.extend(
        hotspot_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("hotspot", sprite, transform)),
    );
    let mut hotspot_core_query =
        world.query::<(&PixelWorldHotspotCoreVisual, &Sprite, &Transform)>();
    layers.extend(
        hotspot_core_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("hotspot_core", sprite, transform)),
    );
    let mut assignment_cue_query =
        world.query::<(&PixelWorldAssignmentCueVisual, &Sprite, &Transform)>();
    layers.extend(
        assignment_cue_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("assignment_cue", sprite, transform)),
    );
    let mut social_link_query = world.query::<(&PixelWorldSocialLinkVisual, &Sprite, &Transform)>();
    layers.extend(
        social_link_query
            .iter(world)
            .map(|(_, sprite, transform)| pixel_layer("social_link", sprite, transform)),
    );
    layers.sort_by(|left, right| {
        left.z
            .partial_cmp(&right.z)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    layers
}
fn blend_src_over(src_rgba: [f32; 4], dst: [u8; 4]) -> [u8; 4] {
    let src_alpha = src_rgba[3].clamp(0.0, 1.0);
    let dst_alpha = (dst[3] as f32 / 255.0).clamp(0.0, 1.0);
    let out_alpha = src_alpha + (dst_alpha * (1.0 - src_alpha));
    let mut out = [0u8; 4];
    for channel in 0..3 {
        let src = src_rgba[channel].clamp(0.0, 1.0);
        let dst = (dst[channel] as f32 / 255.0).clamp(0.0, 1.0);
        let blended = if out_alpha <= f32::EPSILON {
            0.0
        } else {
            ((src * src_alpha) + (dst * dst_alpha * (1.0 - src_alpha))) / out_alpha
        };
        out[channel] = (blended * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    out
}
fn layer_kind_id(kind: &str) -> u8 {
    match kind {
        "grid" => 1,
        "fragment" => 2,
        "fragment_shadow" => 7,
        "fragment_inset" => 6,
        "fragment_fleck" => 8,
        "location" => 3,
        "selected_location_cue" => 4,
        "location_resource_cue" => 15,
        "agent" => 5,
        "agent_core" => 9,
        "hotspot" => 10,
        "hotspot_core" => 11,
        "selected_agent_cue" => 12,
        "derived_position_cue" => 13,
        "missing_position_cue" => 16,
        "agent_power_cue" => 18,
        "active_intent_cue" => 19,
        "location_corner_frame" => 14,
        "social_link" => 17,
        _ => 0,
    }
}
fn fnv1a64(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
fn sample_pixel(image: &RgbaImage, layer: &PixelLayer) -> [u8; 4] {
    let x = layer
        .center_x
        .round()
        .clamp(0.0, (VIEWPORT_WIDTH - 1) as f32) as u32;
    let y = layer
        .center_y
        .round()
        .clamp(0.0, (VIEWPORT_HEIGHT - 1) as f32) as u32;
    image.get_pixel(x, y).0
}
fn rasterize_pixel_regression(app: &mut App) -> (RgbaImage, PixelRegressionSummary) {
    let layers = collect_pixel_layers(app);
    let agent_pixels = image::load_from_memory(include_bytes!(
        "../../../doc/world-simulator/viewer/assets/ui-ux/pixel-world/agent.png"
    ))
    .unwrap()
    .to_rgba8();
    let mut image = RgbaImage::from_pixel(VIEWPORT_WIDTH, VIEWPORT_HEIGHT, Rgba(PIXEL_BACKGROUND));
    let mut kind_buffer = vec![0u8; (VIEWPORT_WIDTH * VIEWPORT_HEIGHT) as usize];
    for layer in &layers {
        let width = layer.size.x.round().max(1.0) as i32;
        let height = layer.size.y.round().max(1.0) as i32;
        let is_rotated = layer.rotation.abs() > f32::EPSILON;
        let (sin, cos) = layer.rotation.sin_cos();
        let (left, top, right, bottom) = if is_rotated {
            let half_width = (layer.size.x * cos.abs()) + (layer.size.y * sin.abs());
            let half_height = (layer.size.x * sin.abs()) + (layer.size.y * cos.abs());
            let left = (layer.center_x - (half_width / 2.0)).floor() as i32;
            let top = (layer.center_y - (half_height / 2.0)).floor() as i32;
            let right = (layer.center_x + (half_width / 2.0)).ceil() as i32;
            let bottom = (layer.center_y + (half_height / 2.0)).ceil() as i32;
            (left, top, right, bottom)
        } else {
            let left = layer.center_x.round() as i32 - (width / 2);
            let top = layer.center_y.round() as i32 - (height / 2);
            (left, top, left + width, top + height)
        };
        for y in top.max(0)..bottom.min(VIEWPORT_HEIGHT as i32) {
            for x in left.max(0)..right.min(VIEWPORT_WIDTH as i32) {
                if is_rotated {
                    let relative_x = (x as f32 + 0.5) - layer.center_x;
                    let relative_y = (y as f32 + 0.5) - layer.center_y;
                    let local_x = (cos * relative_x) + (sin * relative_y);
                    let local_y = (-sin * relative_x) + (cos * relative_y);
                    if local_x.abs() > layer.size.x / 2.0 || local_y.abs() > layer.size.y / 2.0 {
                        continue;
                    }
                }
                let rgba = if layer.kind == "agent" {
                    agent_pixels
                        .get_pixel(
                            ((x - left) * 16 / width).clamp(0, 15) as u32,
                            ((y - top) * 16 / height).clamp(0, 15) as u32,
                        )
                        .0
                        .map(|channel| f32::from(channel) / 255.0)
                } else {
                    layer.rgba
                };
                if rgba[3] == 0.0 {
                    continue;
                }
                let pixel = image.get_pixel_mut(x as u32, y as u32);
                let next = blend_src_over(rgba, pixel.0);
                pixel.0 = next;
                kind_buffer[(y as u32 * VIEWPORT_WIDTH + x as u32) as usize] =
                    layer_kind_id(layer.kind);
            }
        }
    }
    let non_background_pixels = image
        .pixels()
        .filter(|pixel| pixel.0 != PIXEL_BACKGROUND)
        .count();
    let grid_pixels = kind_buffer.iter().filter(|kind| **kind == 1).count();
    let fragment_pixels = kind_buffer.iter().filter(|kind| **kind == 2).count();
    let fragment_fleck_pixels = kind_buffer.iter().filter(|kind| **kind == 8).count();
    let location_pixels = kind_buffer.iter().filter(|kind| **kind == 3).count();
    let location_corner_frame_pixels = kind_buffer.iter().filter(|kind| **kind == 14).count();
    let location_resource_cue_pixels = kind_buffer.iter().filter(|kind| **kind == 15).count();
    let selected_location_cue_pixels = kind_buffer.iter().filter(|kind| **kind == 4).count();
    let agent_pixels = kind_buffer.iter().filter(|kind| **kind == 5).count();
    let agent_core_pixels = kind_buffer.iter().filter(|kind| **kind == 9).count();
    let selected_agent_cue_pixels = kind_buffer.iter().filter(|kind| **kind == 12).count();
    let derived_position_cue_pixels = kind_buffer.iter().filter(|kind| **kind == 13).count();
    let missing_position_cue_pixels = kind_buffer.iter().filter(|kind| **kind == 16).count();
    let agent_power_cue_pixels = kind_buffer.iter().filter(|kind| **kind == 18).count();
    let hotspot_pixels = kind_buffer.iter().filter(|kind| **kind == 10).count();
    let hotspot_core_pixels = kind_buffer.iter().filter(|kind| **kind == 11).count();
    let fragment_layer = layers
        .iter()
        .find(|layer| layer.kind == "fragment")
        .expect("pixel regression fragment layer");
    let location_layer = layers
        .iter()
        .find(|layer| layer.kind == "location")
        .expect("pixel regression location layer");
    let fragment_fleck_layer = layers.iter().find(|layer| layer.kind == "fragment_fleck");
    let agent_layer = layers
        .iter()
        .find(|layer| layer.kind == "agent")
        .expect("pixel regression agent layer");
    let agent_core_layer = layers
        .iter()
        .find(|layer| layer.kind == "agent_core")
        .expect("pixel regression agent core layer");
    let hotspot_core_layer = layers.iter().find(|layer| layer.kind == "hotspot_core");
    let summary = PixelRegressionSummary {
        width: VIEWPORT_WIDTH,
        height: VIEWPORT_HEIGHT,
        raw_rgba_fnv1a64: fnv1a64(image.as_raw()),
        non_background_pixels,
        grid_pixels,
        fragment_pixels,
        fragment_fleck_pixels,
        location_pixels,
        location_resource_cue_pixels,
        location_corner_frame_pixels,
        selected_location_cue_pixels,
        selected_agent_cue_pixels,
        derived_position_cue_pixels,
        missing_position_cue_pixels,
        agent_power_cue_pixels,
        agent_pixels,
        agent_core_pixels,
        hotspot_pixels,
        hotspot_core_pixels,
        fragment_sample_rgba: sample_pixel(&image, fragment_layer),
        fragment_fleck_sample_rgba: fragment_fleck_layer
            .map(|layer| sample_pixel(&image, layer))
            .unwrap_or(PIXEL_BACKGROUND),
        location_sample_rgba: sample_pixel(&image, location_layer),
        agent_sample_rgba: sample_pixel(&image, agent_layer),
        agent_core_sample_rgba: sample_pixel(&image, agent_core_layer),
        hotspot_core_sample_rgba: hotspot_core_layer
            .map(|layer| sample_pixel(&image, layer))
            .unwrap_or(PIXEL_BACKGROUND),
    };
    (image, summary)
}
fn write_probe_summary_if_requested(summary: &VisualProbeSummary) {
    let Ok(out_dir) = std::env::var("PIXEL_WORLD_BEVY_RENDER_PROBE_OUT_DIR") else {
        return;
    };
    let out_dir = Path::new(&out_dir);
    fs::create_dir_all(out_dir).expect("create bevy render probe output directory");
    let summary_json =
        serde_json::to_string_pretty(summary).expect("serialize bevy render probe summary");
    fs::write(out_dir.join("summary.json"), summary_json).expect("write bevy render probe summary");
}
fn write_pixel_probe_if_requested(image: &RgbaImage, summary: &PixelRegressionSummary) {
    let Ok(out_dir) = std::env::var("PIXEL_WORLD_BEVY_PIXEL_PROBE_OUT_DIR") else {
        return;
    };
    let out_dir = Path::new(&out_dir);
    fs::create_dir_all(out_dir).expect("create bevy pixel probe output directory");
    let summary_json =
        serde_json::to_string_pretty(summary).expect("serialize bevy pixel probe summary");
    fs::write(out_dir.join("pixel-summary.json"), summary_json)
        .expect("write bevy pixel probe summary");
    image
        .save(out_dir.join("pixel-regression.png"))
        .expect("write bevy pixel probe png");
    zoom_non_background_pixels(image, 12)
        .save(out_dir.join("pixel-regression-crop.png"))
        .expect("write bevy pixel probe crop png");
    if summary.fragment_fleck_pixels > 0 {
        zoom_pixels_matching(image, summary.fragment_fleck_sample_rgba, 48)
            .expect("find visible fragment fleck pixels")
            .save(out_dir.join("pixel-regression-fleck-crop.png"))
            .expect("write bevy pixel fleck crop png");
    }
}
fn zoom_non_background_pixels(image: &RgbaImage, scale: u32) -> RgbaImage {
    zoom_matching_pixels(image, |pixel| pixel != PIXEL_BACKGROUND, scale)
        .expect("find non-background pixels")
}
fn zoom_pixels_matching(image: &RgbaImage, target: [u8; 4], scale: u32) -> Option<RgbaImage> {
    zoom_matching_pixels(image, |pixel| pixel == target, scale)
}
fn zoom_matching_pixels(
    image: &RgbaImage,
    matches: impl Fn([u8; 4]) -> bool,
    scale: u32,
) -> Option<RgbaImage> {
    let mut min_x = VIEWPORT_WIDTH;
    let mut min_y = VIEWPORT_HEIGHT;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;
    for (x, y, pixel) in image.enumerate_pixels() {
        if !matches(pixel.0) {
            continue;
        }
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        found = true;
    }
    if !found {
        return None;
    }
    let padding = 12u32;
    min_x = min_x.saturating_sub(padding);
    min_y = min_y.saturating_sub(padding);
    max_x = (max_x + padding).min(VIEWPORT_WIDTH - 1);
    max_y = (max_y + padding).min(VIEWPORT_HEIGHT - 1);
    let crop_width = max_x - min_x + 1;
    let crop_height = max_y - min_y + 1;
    let scale = scale.min((2048 / crop_width.max(crop_height)).max(1));
    let mut zoomed = RgbaImage::from_pixel(
        crop_width * scale,
        crop_height * scale,
        Rgba(PIXEL_BACKGROUND),
    );
    for y in 0..crop_height {
        for x in 0..crop_width {
            let source = *image.get_pixel(min_x + x, min_y + y);
            for yy in 0..scale {
                for xx in 0..scale {
                    zoomed.put_pixel((x * scale) + xx, (y * scale) + yy, source);
                }
            }
        }
    }
    Some(zoomed)
}
#[test]
fn bevy_ecs_reconciles_fragment_location_agent_visuals_from_render_state() {
    let mut app = render_test_app(sample_render_state(12_000.0));
    let summary = visual_probe_summary(&mut app);
    assert_eq!(summary.fragments.len(), 1);
    assert_eq!(summary.locations.len(), 1);
    assert_eq!(summary.agents.len(), 1);
    assert_eq!(summary.agent_cores.len(), 1);
    assert_eq!(summary.fragments[0].id, "fragment:loc-0:0");
    assert_eq!(summary.locations[0].id, "loc-0");
    assert_eq!(summary.agents[0].id, "agent-0");
    assert_eq!(summary.agent_cores[0].id, "agent-0");
    assert!(summary.fragments[0].size_px < summary.locations[0].size_px);
    assert!(summary.locations[0].size_px < summary.agents[0].size_px);
    assert!(summary.fragments[0].alpha < summary.locations[0].alpha);
    assert!(summary.locations[0].alpha < 0.5);
    assert!(summary.fragments[0].z < summary.locations[0].z);
    assert!(summary.locations[0].z < summary.agents[0].z);
    assert_eq!(
        summary.agent_cores[0].size_px,
        agent_core_size_px(&sample_render_state(12_000.0).agents[0], true)
    );
    assert!(summary.agent_cores[0].z < summary.agents[0].z);
    assert_eq!(summary.hit_regions, 2);
}
#[test]
fn bevy_ecs_reuses_hit_regions_on_unchanged_animation_frames() {
    let mut app = render_test_app(sample_render_state(12_000.0));
    let first_regions = hit_regions(&mut app);
    assert_eq!(first_regions.len(), 2);
    {
        let runtime = app.world_mut().resource::<BevyRuntimeState>();
        assert!(!runtime.hit_regions_dirty);
        assert!(runtime.hit_region_cache_key.is_some());
    }
    app.update();
    let second_regions = hit_regions(&mut app);
    assert_eq!(second_regions, first_regions);
    let runtime = app.world_mut().resource::<BevyRuntimeState>();
    assert!(!runtime.hit_regions_dirty);
    assert!(runtime.hit_region_cache_key.is_some());
}
#[path = "render_test_modules.rs"]
mod test_modules;

#[path = "render_hit_region_and_regression_tests.rs"]
mod hit_region_and_regression_tests;

#[path = "render_spatial_overlay_tests.rs"]
mod spatial_overlay_tests;
