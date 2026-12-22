use super::*;

fn clear_runtime_visuals(commands: &mut Commands, runtime: &mut BevyRuntimeState) {
    for (_, entity) in runtime.fragment_entities.drain() {
        commands.entity(entity).despawn();
    }
    for (_, entity) in runtime.micro_depot_entities.drain() {
        commands.entity(entity).despawn();
    }
    for (_, entity) in runtime.module_visual_entities.drain() {
        commands.entity(entity).despawn();
    }
    for (_, entity) in runtime.location_entities.drain() {
        commands.entity(entity).despawn();
    }
    for (_, entity) in runtime.agent_entities.drain() {
        commands.entity(entity).despawn();
    }
    for (_, entity) in runtime.link_entities.drain() {
        commands.entity(entity).despawn();
    }
    for (_, entity) in runtime.hotspot_entities.drain() {
        commands.entity(entity).despawn();
    }
    runtime.grid_layout = None;
    runtime.pointer_click_target = Some(None);
    runtime.hit_regions.clear();
    runtime.hit_region_cache_key = None;
    runtime.hit_regions_dirty = true;
    runtime.hover_key = None;
}
#[derive(SystemParam)]
pub(crate) struct RenderSceneQueries<'w, 's> {
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    spatial_overlays: Query<'w, 's, (Entity, &'static spatial_overlays::SpatialOverlayVisual)>,
    current_grid: Query<'w, 's, Entity, With<PixelWorldGridVisual>>,
    grounding: Query<'w, 's, (Entity, &'static grounding::PixelWorldGroundingVisual)>,
    fragment_visuals: Query<'w, 's, (Entity, &'static PixelWorldFragmentVisual)>,
    fragment_shadows: Query<'w, 's, (Entity, &'static PixelWorldFragmentShadowVisual)>,
    fragment_insets: Query<'w, 's, (Entity, &'static PixelWorldFragmentInsetVisual)>,
    fragment_flecks: Query<'w, 's, (Entity, &'static PixelWorldFragmentFleckVisual)>,
    micro_depot_visuals: Query<'w, 's, (Entity, &'static PixelWorldMicroDepotVisual)>,
    micro_depot_overlays: MicroDepotFacilityOverlayQueries<'w, 's>,
    module_visual_entities: Query<'w, 's, (Entity, &'static PixelWorldModuleVisualEntity)>,
    module_identity_chips: ModuleIdentityChipQueries<'w, 's>,
    location_visuals: Query<'w, 's, (Entity, &'static PixelWorldLocationVisual)>,
    location_labels: LocationLabelQueries<'w, 's>,
    map_labels: MapLabelQueries<'w, 's>,
    location_resource_cues: Query<'w, 's, (Entity, &'static PixelWorldLocationResourceCue)>,
    selected_location_cues: Query<'w, 's, (Entity, &'static PixelWorldSelectedLocationCue)>,
    location_corner_frames: Query<'w, 's, (Entity, &'static PixelWorldLocationCornerFrame)>,
    selected_resource_readouts: Query<'w, 's, (Entity, &'static PixelWorldSelectedResourceReadout)>,
    agent_visuals: Query<'w, 's, (Entity, &'static PixelWorldAgentVisual)>,
    agent_labels: AgentLabelQueries<'w, 's>,
    agent_silhouettes: Query<'w, 's, (Entity, &'static PixelWorldAgentSilhouetteVisual)>,
    agent_power_cues: Query<'w, 's, (Entity, &'static PixelWorldAgentPowerCue)>,
    derived_position_cues: Query<'w, 's, (Entity, &'static PixelWorldDerivedPositionCue)>,
    missing_position_cues: Query<'w, 's, (Entity, &'static PixelWorldMissingPositionCue)>,
    assignment_cues: Query<'w, 's, (Entity, &'static PixelWorldAssignmentCueVisual)>,
    agent_cores: Query<'w, 's, (Entity, &'static PixelWorldAgentCoreVisual)>,
    selected_agent_cues: Query<'w, 's, (Entity, &'static PixelWorldSelectedAgentCue)>,
    receipt_target_cues: Query<'w, 's, (Entity, &'static PixelWorldReceiptTargetCue)>,
    recommended_target_cues: Query<'w, 's, (Entity, &'static PixelWorldRecommendedTargetCue)>,
    active_intent_cues: Query<'w, 's, (Entity, &'static PixelWorldActiveIntentCue)>,
    link_visuals: Query<'w, 's, (Entity, &'static PixelWorldLinkVisual)>,
    social_link_visuals: Query<'w, 's, (Entity, &'static PixelWorldSocialLinkVisual)>,
    hotspot_visuals: Query<'w, 's, (Entity, &'static PixelWorldHotspotVisual)>,
    hotspot_cues: HotspotCueQueries<'w, 's>,
    hotspot_cores: HotspotCoreQueries<'w, 's>,
}
pub(crate) fn render_scene(
    mut commands: Commands,
    mut runtime: ResMut<BevyRuntimeState>,
    queries: RenderSceneQueries,
    time: Res<Time>,
    mut images: ResMut<Assets<Image>>,
    mut agent_texture: Local<Option<Handle<Image>>>,
) {
    if agent_texture.is_none() {
        let image = Image::from_buffer(
            include_bytes!(
                "../../../doc/world-simulator/viewer/assets/ui-ux/pixel-world/agent.png"
            ),
            bevy::image::ImageType::Extension("png"),
            bevy::image::CompressedImageFormats::NONE,
            true,
            bevy::image::ImageSampler::nearest(),
            bevy::asset::RenderAssetUsages::default(),
        )
        .expect("checked-in Agent PNG must decode");
        *agent_texture = Some(images.add(image));
    }
    if !runtime.mounted {
        spatial_overlays::clear(&mut commands, &queries.spatial_overlays);
        grounding::clear(&mut commands, &queries.grounding);
        clear_runtime_visuals(&mut commands, &mut runtime);
        for (entity, _) in queries.selected_location_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.location_corner_frames.iter() {
            commands.entity(entity).despawn();
        }
        despawn_location_labels(&mut commands, &queries.location_labels);
        despawn_map_labels(&mut commands, &queries.map_labels);
        despawn(&mut commands, &queries.location_resource_cues);
        despawn_selected_resource_readouts(&mut commands, &queries.selected_resource_readouts);
        for (entity, _) in queries.fragment_insets.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.fragment_flecks.iter() {
            commands.entity(entity).despawn();
        }
        queries.micro_depot_overlays.despawn(&mut commands);
        despawn_module_identity_chips(&mut commands, &queries.module_identity_chips);
        for (entity, _) in queries.fragment_shadows.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.agent_cores.iter() {
            commands.entity(entity).despawn();
        }
        despawn_agent_labels(&mut commands, &queries.agent_labels);
        for (entity, _) in queries.derived_position_cues.iter() {
            commands.entity(entity).despawn();
        }
        despawn_missing_position_cues(&mut commands, &queries.missing_position_cues);
        despawn_assignment_cues(&mut commands, &queries.assignment_cues);
        social_links::despawn_social_links(&mut commands, &queries.social_link_visuals);
        for (entity, _) in queries.selected_agent_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.receipt_target_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.recommended_target_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.active_intent_cues.iter() {
            commands.entity(entity).despawn();
        }
        despawn_hotspot_core_treatments(&mut commands, &queries.hotspot_cores);
        despawn_hotspot_cues(&mut commands, &queries.hotspot_cues);
        for (entity, _) in queries.agent_silhouettes.iter() {
            commands.entity(entity).despawn();
        }
        despawn_agent_power_cues(&mut commands, &queries.agent_power_cues);
        for entity in queries.current_grid.iter() {
            commands.entity(entity).despawn();
        }
        return;
    }
    for (entity, visual) in queries.location_visuals.iter() {
        runtime
            .location_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    for (entity, visual) in queries.fragment_visuals.iter() {
        runtime
            .fragment_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    for (entity, visual) in queries.micro_depot_visuals.iter() {
        runtime
            .micro_depot_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    for (entity, visual) in queries.module_visual_entities.iter() {
        runtime
            .module_visual_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    for (entity, visual) in queries.agent_visuals.iter() {
        runtime
            .agent_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    for (entity, visual) in queries.link_visuals.iter() {
        runtime
            .link_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    for (entity, visual) in queries.hotspot_visuals.iter() {
        runtime
            .hotspot_entities
            .entry(visual.id.clone())
            .or_insert(entity);
    }
    let Ok(window) = queries.windows.single() else {
        return;
    };
    pixel_pipeline::cache_layout(window);
    let Some(_) = runtime.render_state.as_ref() else {
        grounding::clear(&mut commands, &queries.grounding);
        clear_runtime_visuals(&mut commands, &mut runtime);
        for (entity, _) in queries.selected_location_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.location_corner_frames.iter() {
            commands.entity(entity).despawn();
        }
        despawn_location_labels(&mut commands, &queries.location_labels);
        despawn(&mut commands, &queries.location_resource_cues);
        despawn_selected_resource_readouts(&mut commands, &queries.selected_resource_readouts);
        for (entity, _) in queries.fragment_insets.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.fragment_flecks.iter() {
            commands.entity(entity).despawn();
        }
        queries.micro_depot_overlays.despawn(&mut commands);
        despawn_module_identity_chips(&mut commands, &queries.module_identity_chips);
        for (entity, _) in queries.fragment_shadows.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.agent_cores.iter() {
            commands.entity(entity).despawn();
        }
        despawn_agent_labels(&mut commands, &queries.agent_labels);
        for (entity, _) in queries.derived_position_cues.iter() {
            commands.entity(entity).despawn();
        }
        despawn_missing_position_cues(&mut commands, &queries.missing_position_cues);
        despawn_assignment_cues(&mut commands, &queries.assignment_cues);
        social_links::despawn_social_links(&mut commands, &queries.social_link_visuals);
        for (entity, _) in queries.selected_agent_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.receipt_target_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.recommended_target_cues.iter() {
            commands.entity(entity).despawn();
        }
        for (entity, _) in queries.active_intent_cues.iter() {
            commands.entity(entity).despawn();
        }
        despawn_hotspot_core_treatments(&mut commands, &queries.hotspot_cores);
        despawn_hotspot_cues(&mut commands, &queries.hotspot_cues);
        for (entity, _) in queries.agent_silhouettes.iter() {
            commands.entity(entity).despawn();
        }
        despawn_agent_power_cues(&mut commands, &queries.agent_power_cues);
        for entity in queries.current_grid.iter() {
            commands.entity(entity).despawn();
        }
        return;
    };
    let Some(layout) = pixel_pipeline::window_layout(window) else {
        return;
    };
    let width = layout.css.x as f64;
    let height = layout.css.y as f64;
    let canvas_size_changed = runtime.last_canvas_css != Some((width, height));
    let pixel_layout_changed = runtime.last_pixel_layout != Some(layout);
    runtime.last_pixel_layout = Some(layout);
    runtime.hit_regions_dirty |= pixel_layout_changed;
    runtime.last_canvas_css = Some((width, height));
    let static_reconcile = !runtime.reactive_scheduling
        || runtime.needs_reconcile
        || canvas_size_changed
        || pixel_layout_changed;
    let animation_reconcile = runtime.animation_dirty;
    if runtime.reactive_scheduling && !static_reconcile && !animation_reconcile {
        return;
    }
    let renderer_scale = if static_reconcile {
        renderer_to_css_scale(width, height)
    } else {
        Vec2::ONE
    };
    if runtime.reactive_scheduling {
        runtime.needs_reconcile = false;
        runtime.animation_dirty = false;
    }
    let animation_ms = if runtime.reduced_motion {
        0.0
    } else {
        time.elapsed_secs_f64() * 1000.0
    };
    let mut rebuild_hit_regions = false;
    if static_reconcile {
        canvas_resize::requeue_follow_target_after_resize(&mut runtime, width, height);
        maybe_auto_fit_camera(&mut runtime, width, height);
        navigation::apply_pending_fit_bounds(&mut runtime, width, height);
        maybe_focus_selected_entity(&mut runtime, width, height);
        let next_hit_region_cache_key = HitRegionCacheKey::new(&runtime, width, height);
        rebuild_hit_regions = runtime.hit_regions_dirty
            || runtime.hit_region_cache_key != Some(next_hit_region_cache_key);
        if rebuild_hit_regions {
            runtime.hit_regions.clear();
            runtime.hit_region_cache_key = Some(next_hit_region_cache_key);
            runtime.hit_regions_dirty = false;
        }
    }
    if static_reconcile {
        spatial_overlays::reconcile(
            &mut commands,
            &mut runtime,
            &queries.spatial_overlays,
            width,
            height,
            rebuild_hit_regions,
        );
        reconcile_grid(
            &mut commands,
            &mut runtime,
            &queries.current_grid,
            width,
            height,
        );
        reconcile_fragments(
            &mut commands,
            &mut runtime,
            &queries.fragment_shadows,
            &queries.fragment_insets,
            &queries.fragment_flecks,
            width,
            height,
        );
        reconcile_micro_depot_facilities(
            &mut commands,
            &mut runtime,
            &queries.micro_depot_overlays,
            width,
            height,
        );
        reconcile_module_visual_entities(
            &mut commands,
            &mut runtime,
            &queries.module_identity_chips,
            width,
            height,
            renderer_scale,
            rebuild_hit_regions,
        );
        reconcile_links(&mut commands, &mut runtime, width, height);
        reconcile_social_links(
            &mut commands,
            &runtime,
            &queries.social_link_visuals,
            width,
            height,
        );
        reconcile_assignment_cues(
            &mut commands,
            &runtime,
            &queries.assignment_cues,
            width,
            height,
        );
    }
    reconcile_locations(
        &mut commands,
        &mut runtime,
        width,
        height,
        animation_ms,
        rebuild_hit_regions,
    );
    reconcile_location_labels(
        &mut commands,
        &runtime,
        &queries.location_labels,
        width,
        height,
    );
    reconcile_map_labels(&mut commands, &runtime, &queries.map_labels, width, height);
    reconcile_location_corner_frames(
        &mut commands,
        &runtime,
        &queries.location_corner_frames,
        width,
        height,
        animation_ms,
    );
    reconcile(
        &mut commands,
        &runtime,
        &queries.location_resource_cues,
        width,
        height,
    );
    reconcile_selected_location_cues(
        &mut commands,
        &runtime,
        &queries.selected_location_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_selected_resource_readout(
        &mut commands,
        &runtime,
        &queries.selected_resource_readouts,
        width,
        height,
    );
    reconcile_agents(
        &mut commands,
        &mut runtime,
        width,
        height,
        animation_ms,
        rebuild_hit_regions,
        agent_texture.as_ref().expect("texture initialized"),
    );
    grounding::reconcile(
        &mut commands,
        &runtime,
        &queries.grounding,
        width,
        height,
        animation_ms,
    );
    reconcile_agent_labels(
        &mut commands,
        &runtime,
        &queries.agent_labels,
        width,
        height,
    );
    reconcile_agent_silhouettes(
        &mut commands,
        &runtime,
        &queries.agent_silhouettes,
        width,
        height,
        animation_ms,
    );
    reconcile_agent_power_cues(
        &mut commands,
        &runtime,
        &queries.agent_power_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_derived_position_cues(
        &mut commands,
        &runtime,
        &queries.derived_position_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_missing_position_cues(
        &mut commands,
        &runtime,
        &queries.missing_position_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_agent_cores(
        &mut commands,
        &runtime,
        &queries.agent_cores,
        width,
        height,
        animation_ms,
    );
    reconcile_selected_agent_cues(
        &mut commands,
        &runtime,
        &queries.selected_agent_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_active_intent_cues(
        &mut commands,
        &runtime,
        &queries.active_intent_cues,
        width,
        height,
    );
    reconcile_receipt_target_cues(
        &mut commands,
        &runtime,
        &queries.receipt_target_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_recommended_target_cues(
        &mut commands,
        &runtime,
        &queries.recommended_target_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_hotspots(
        &mut commands,
        &mut runtime,
        width,
        height,
        animation_ms,
        rebuild_hit_regions,
    );
    reconcile_hotspot_cues(
        &mut commands,
        &runtime,
        &queries.hotspot_cues,
        width,
        height,
        animation_ms,
    );
    reconcile_hotspot_cores(
        &mut commands,
        &runtime,
        &queries.hotspot_cores,
        width,
        height,
        animation_ms,
    );
    publish_hotspot_test_hit_targets(&runtime.hit_regions);
    publish_location_test_hit_targets(&runtime.hit_regions);
}
