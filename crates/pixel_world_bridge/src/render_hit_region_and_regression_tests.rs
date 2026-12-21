#![allow(unused_imports)]
use super::*;

#[test]
fn bevy_ecs_refreshes_hit_regions_after_render_state_update() {
    let mut app = render_test_app(sample_render_state(12_000.0));
    let first_regions = hit_regions(&mut app);
    let mut updated_state = sample_render_state(12_000.0);
    updated_state.agents[0].id = "agent-updated".to_string();
    updated_state.agents[0].pos = Some(sample_position(2_500_000.0, 1_500_000.0));
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(updated_state);
        runtime.render_version += 1;
        runtime.hit_regions_dirty = true;
    }
    app.update();
    let second_regions = hit_regions(&mut app);
    assert_ne!(second_regions, first_regions);
    assert!(
        second_regions
            .iter()
            .any(|region| region.id == "agent-updated")
    );
    assert!(!second_regions.iter().any(|region| region.id == "agent-0"));
}
#[test]
fn bevy_ecs_refreshes_hit_regions_after_camera_change() {
    let mut app = render_test_app(sample_render_state(12_000.0));
    let first_regions = hit_regions(&mut app);
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.camera.pan_x_px += 40.0;
    }
    app.update();
    let second_regions = hit_regions(&mut app);
    assert_ne!(second_regions, first_regions);
    assert_eq!(second_regions.len(), first_regions.len());
}
#[test]
fn bevy_ecs_removes_hidden_fragment_visuals_and_stale_cache_entries() {
    let mut app = render_test_app(sample_render_state(12_000.0));
    let before = visual_probe_summary(&mut app);
    assert_eq!(before.fragments.len(), 1);
    assert_eq!(before.fragment_entity_cache_size, 1);
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state(100.0));
        runtime.render_version += 1;
    }
    app.update();
    let after = visual_probe_summary(&mut app);
    assert_eq!(after.fragments.len(), 0);
    assert_eq!(after.fragment_entity_cache_size, 0);
    assert_eq!(after.locations.len(), 1);
    assert_eq!(after.agents.len(), 1);
}
#[test]
fn bevy_ecs_reconciles_low_alpha_fragment_shadows_at_visible_lods_and_cleans_them_up() {
    let mut app = render_test_app(sample_render_state(20_000.0));
    let detail = visual_probe_summary(&mut app);
    let base = &detail.fragments[0];
    let shadow = &detail.fragment_shadows[0];
    assert_eq!(detail.fragment_shadows.len(), 1);
    assert_eq!(detail.fragment_shadow_entity_count, 1);
    assert_eq!(shadow.id, base.id);
    assert_eq!(shadow.size_px, base.size_px);
    assert_eq!(shadow.z, FRAGMENT_SHADOW_LAYER_Z);
    assert!(shadow.z < base.z);
    assert!((shadow.x - base.x).abs() >= 1.0);
    assert!((shadow.y - base.y).abs() >= 1.0);
    assert!((shadow.x - base.x).abs() <= base.size_px * FRAGMENT_SHADOW_OFFSET_CAP);
    assert!((shadow.y - base.y).abs() <= base.size_px * FRAGMENT_SHADOW_OFFSET_CAP);
    assert!(shadow.alpha <= base.alpha * FRAGMENT_SHADOW_ALPHA_CAP);
    let world = app.world_mut();
    let mut base_query = world.query::<(&PixelWorldFragmentVisual, &Sprite)>();
    let base_color = base_query
        .iter(world)
        .find(|(visual, _)| visual.id == shadow.id)
        .expect("base fragment sprite")
        .1
        .color
        .to_srgba();
    let mut shadow_query = world.query::<(&PixelWorldFragmentShadowVisual, &Sprite)>();
    let shadow_color = shadow_query
        .iter(world)
        .find(|(visual, _)| visual.id == shadow.id)
        .expect("fragment shadow sprite")
        .1
        .color
        .to_srgba();
    assert!(shadow_color.red < base_color.red);
    assert!(shadow_color.green < base_color.green);
    assert!(shadow_color.blue < base_color.blue);
    app.update();
    assert_eq!(
        visual_probe_summary(&mut app).fragment_shadow_entity_count,
        1,
        "a consecutive visible reconcile must reuse its shadow entity"
    );
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state(12_000.0));
        runtime.render_version += 1;
    }
    app.update();
    let background = visual_probe_summary(&mut app);
    assert_eq!(background.fragment_shadows.len(), 1);
    assert_eq!(background.fragment_shadow_entity_count, 1);
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state(100.0));
        runtime.render_version += 1;
    }
    app.update();
    let hidden = visual_probe_summary(&mut app);
    assert!(hidden.fragment_shadows.is_empty());
    assert_eq!(hidden.fragment_shadow_entity_count, 0);
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        let mut removed = sample_render_state(12_000.0);
        removed.fragment_terrain.clear();
        runtime.render_state = Some(removed);
        runtime.render_version += 1;
    }
    app.update();
    let removed = visual_probe_summary(&mut app);
    assert!(removed.fragment_shadows.is_empty());
    assert_eq!(removed.fragment_shadow_entity_count, 0);
}
#[test]
fn bevy_ecs_reconciles_detail_only_mineral_inset_and_cleans_it_up() {
    let mut app = render_test_app(sample_render_state(20_000.0));
    let detail = visual_probe_summary(&mut app);
    assert_eq!(detail.fragments.len(), 1);
    assert_eq!(detail.fragment_insets.len(), 1);
    assert_eq!(detail.fragment_inset_entity_count, 1);
    let base = &detail.fragments[0];
    let inset = &detail.fragment_insets[0];
    assert_eq!(inset.id, base.id);
    assert!(inset.size_px >= base.size_px * 0.35);
    assert!(inset.size_px <= base.size_px * 0.37);
    assert!(inset.z > base.z);
    assert!(inset.z < detail.locations[0].z);
    assert!((inset.x - base.x).abs() + (inset.y - base.y).abs() < base.size_px);
    app.update();
    assert_eq!(
        visual_probe_summary(&mut app).fragment_inset_entity_count,
        1,
        "a consecutive Detail reconcile must reuse its inset entity"
    );
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state(12_000.0));
        runtime.render_version += 1;
    }
    app.update();
    let background = visual_probe_summary(&mut app);
    assert_eq!(background.fragments.len(), 1);
    assert!(background.fragment_insets.is_empty());
    assert_eq!(background.fragment_inset_entity_count, 0);
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state(100.0));
        runtime.render_version += 1;
    }
    app.update();
    let hidden = visual_probe_summary(&mut app);
    assert!(hidden.fragments.is_empty());
    assert!(hidden.fragment_insets.is_empty());
    assert_eq!(hidden.fragment_inset_entity_count, 0);
}
#[test]
fn bevy_ecs_reconciles_detail_only_light_flecks_and_cleans_them_up() {
    let mut app = render_test_app(sample_render_state(20_000.0));
    let detail = visual_probe_summary(&mut app);
    assert_eq!(detail.fragments.len(), 1);
    assert_eq!(detail.fragment_flecks.len(), 1);
    assert_eq!(detail.fragment_fleck_entity_count, 1);
    let base = &detail.fragments[0];
    let fleck = &detail.fragment_flecks[0];
    assert_eq!(fleck.id, base.id);
    assert!(fleck.size_px >= base.size_px * 0.14);
    assert!(fleck.size_px <= base.size_px * 0.18);
    assert_eq!(fleck.z, FRAGMENT_FLECK_LAYER_Z);
    assert!(fleck.z > detail.fragment_insets[0].z);
    assert!(fleck.z < detail.locations[0].z);
    assert!(
        fleck.x < base.x,
        "fleck must remain upper-left of its terrain"
    );
    assert!(
        fleck.y > base.y,
        "fleck must remain upper-left of its terrain"
    );
    assert_eq!(detail.hit_regions, 2, "flecks must not add hit regions");
    let world = app.world_mut();
    let mut base_query = world.query::<(&PixelWorldFragmentVisual, &Sprite)>();
    let base_color = base_query
        .iter(world)
        .find(|(visual, _)| visual.id == fleck.id)
        .expect("base fragment sprite")
        .1
        .color
        .to_srgba();
    let mut fleck_query = world.query::<(&PixelWorldFragmentFleckVisual, &Sprite)>();
    let fleck_color = fleck_query
        .iter(world)
        .find(|(visual, _)| visual.id == fleck.id)
        .expect("fragment fleck sprite")
        .1
        .color
        .to_srgba();
    assert!(fleck_color.red > base_color.red);
    assert!(fleck_color.green > base_color.green);
    assert!(fleck_color.blue > base_color.blue);
    app.update();
    assert_eq!(
        visual_probe_summary(&mut app).fragment_fleck_entity_count,
        1,
        "a consecutive Detail reconcile must reuse its fleck entity"
    );
    for next_state in [sample_render_state(12_000.0), sample_render_state(100.0), {
        let mut removed = sample_render_state(20_000.0);
        removed.fragment_terrain.clear();
        removed
    }] {
        {
            let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
            runtime.render_state = Some(next_state);
            runtime.render_version += 1;
        }
        app.update();
        let summary = visual_probe_summary(&mut app);
        assert!(summary.fragment_flecks.is_empty());
        assert_eq!(summary.fragment_fleck_entity_count, 0);
    }
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state(20_000.0));
        runtime.render_version += 1;
    }
    app.update();
    assert_eq!(
        visual_probe_summary(&mut app).fragment_fleck_entity_count,
        1
    );
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = None;
        runtime.render_version += 1;
    }
    app.update();
    let no_state = visual_probe_summary(&mut app);
    assert!(no_state.fragment_flecks.is_empty());
    assert_eq!(no_state.fragment_fleck_entity_count, 0);
}
#[test]
fn bevy_render_probe_contract_captures_visual_hierarchy() {
    let mut app = render_test_app(sample_render_state(20_000.0));
    let summary = visual_probe_summary(&mut app);
    assert_eq!(summary.fragment_entity_cache_size, 1);
    assert_eq!(summary.fragment_inset_entity_count, 1);
    assert_eq!(summary.fragment_fleck_entity_count, 1);
    assert_eq!(summary.location_entity_cache_size, 1);
    assert_eq!(summary.agent_entity_cache_size, 1);
    assert_eq!(summary.agent_core_entity_count, 1);
    assert!(summary.fragments[0].size_px > 0.0);
    assert!(summary.agents[0].size_px >= 15.0);
    assert!(summary.fragments[0].z < summary.agents[0].z);
    assert_eq!(summary.agent_cores.len(), 1);
    assert!(summary.agent_cores[0].z < summary.agents[0].z);
    assert!(summary.agent_cores[0].size_px < summary.agents[0].size_px);
    assert_eq!(summary.fragment_insets.len(), 1);
    assert!(summary.fragment_insets[0].z > summary.fragments[0].z);
    assert!(summary.fragment_insets[0].z < summary.locations[0].z);
    assert_eq!(summary.fragment_flecks.len(), 1);
    assert!(summary.fragment_flecks[0].z > summary.fragment_insets[0].z);
    assert!(summary.fragment_flecks[0].z < summary.locations[0].z);
    write_probe_summary_if_requested(&summary);
}
#[test]
fn selected_location_has_opaque_amber_two_pixel_ring_above_location_and_below_agents() {
    let mut app = render_test_app(sample_render_state_with_selection(
        12_000.0, "location", "loc-0",
    ));
    let summary = visual_probe_summary(&mut app);
    let selected_location = summary
        .locations
        .iter()
        .find(|location| location.id == "loc-0")
        .expect("selected location visual");
    assert_eq!(summary.selected_location_cues.len(), 4);
    for cue in &summary.selected_location_cues {
        assert_eq!(cue.id, "loc-0");
        assert_eq!(cue.alpha, 1.0);
        assert_eq!(cue.z, SELECTED_LOCATION_CUE_LAYER_Z);
        assert!(cue.size_px >= SELECTED_LOCATION_CUE_THICKNESS_PX);
        assert!(cue.z > selected_location.z);
        assert!(cue.z < summary.agents[0].z);
    }
    let world = app.world_mut();
    let mut cue_query = world.query::<(&Sprite, &PixelWorldSelectedLocationCue)>();
    for (sprite, _) in cue_query.iter(world) {
        let color = sprite.color.to_srgba();
        assert_eq!(
            [color.red, color.green, color.blue],
            [251.0 / 255.0, 191.0 / 255.0, 36.0 / 255.0]
        );
        assert_eq!(color.alpha, 1.0);
        assert!(
            sprite.custom_size.unwrap().x == SELECTED_LOCATION_CUE_THICKNESS_PX
                || sprite.custom_size.unwrap().y == SELECTED_LOCATION_CUE_THICKNESS_PX
        );
    }
}
#[test]
fn selected_location_ring_tracks_selection_and_leaves_no_stale_entities() {
    let mut app = render_test_app(sample_render_state_with_selection(
        12_000.0, "location", "loc-0",
    ));
    assert_eq!(
        visual_probe_summary(&mut app).selected_location_cues.len(),
        4
    );
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        runtime.render_state = Some(sample_render_state_with_selection(
            12_000.0, "agent", "agent-0",
        ));
        runtime.render_version += 1;
    }
    app.update();
    assert!(
        visual_probe_summary(&mut app)
            .selected_location_cues
            .is_empty()
    );
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        let mut render_state = sample_render_state(12_000.0);
        render_state.selection = None;
        runtime.render_state = Some(render_state);
        runtime.render_version += 1;
    }
    app.update();
    assert!(
        visual_probe_summary(&mut app)
            .selected_location_cues
            .is_empty()
    );
}
#[test]
fn bevy_pixel_regression_rasterizes_fragment_location_agent_hierarchy() {
    let mut app = render_test_app(sample_render_state(12_000.0));
    let (image, summary) = rasterize_pixel_regression(&mut app);
    assert!(summary.non_background_pixels >= 350);
    assert!(summary.fragment_pixels > 0);
    assert!(summary.location_pixels > 0);
    assert!(summary.agent_pixels > summary.location_pixels);
    assert!(summary.agent_pixels > summary.fragment_pixels);
    assert!(summary.agent_core_pixels > 0);
    assert_ne!(summary.agent_core_sample_rgba, PIXEL_BACKGROUND);
    assert!(summary.fragment_sample_rgba[1] > summary.fragment_sample_rgba[0]);
    assert!(summary.location_sample_rgba[1] > summary.location_sample_rgba[0]);
    write_pixel_probe_if_requested(&image, &summary);
}
#[test]
fn bevy_pixel_regression_exports_unoccluded_detail_fleck() {
    let mut app = render_test_app(sample_render_state_with_unoccluded_detail_fleck());
    let (image, summary) = rasterize_pixel_regression(&mut app);
    assert!(summary.fragment_fleck_pixels > 0);
    assert_ne!(summary.fragment_fleck_sample_rgba, PIXEL_BACKGROUND);
    assert!(
        image
            .pixels()
            .any(|pixel| pixel.0 == summary.fragment_fleck_sample_rgba),
        "the unoccluded Detail fleck must contribute visible raster pixels"
    );
    write_pixel_probe_if_requested(&image, &summary);
}
#[test]
fn bevy_pixel_regression_keeps_canvas_visible_for_agent_and_location_selection() {
    for (kind, id) in [("agent", "agent-0"), ("location", "loc-0")] {
        let mut app = render_test_app(sample_render_state_with_selection(12_000.0, kind, id));
        let (_, summary) = rasterize_pixel_regression(&mut app);
        assert!(
            summary.non_background_pixels >= 350,
            "{kind} selection should keep the pixel-world canvas nonblank"
        );
        assert!(
            summary.fragment_pixels > 0,
            "{kind} selection should keep fragment pixels"
        );
        assert!(
            summary.location_pixels > 0,
            "{kind} selection should keep location pixels"
        );
        assert!(
            summary.agent_pixels > 0,
            "{kind} selection should keep agent pixels"
        );
        assert_ne!(
            summary.raw_rgba_fnv1a64, "c3c91248ad807f7b",
            "{kind} selection should not rasterize as the all-background frame"
        );
    }
}
