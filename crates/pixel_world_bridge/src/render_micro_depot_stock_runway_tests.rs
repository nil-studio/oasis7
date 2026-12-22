#![allow(unused_imports)]
use super::*;

#[test]
fn micro_depot_stock_runway_is_deterministic_across_healthy_low_and_zero_states() {
    let mut healthy = render_test_app(render_state_with_stock(8, 8));
    let mut low = render_test_app(render_state_with_stock(2, 8));
    let mut zero = render_test_app(render_state_with_stock(0, 8));

    let healthy_count = depot_stage_sprite_count(&mut healthy);
    let low_count = depot_stage_sprite_count(&mut low);
    let zero_count = depot_stage_sprite_count(&mut zero);
    assert!(
        healthy_count > 2,
        "healthy stock should include runway segments in addition to the glyph/detail pair: {healthy_count}"
    );
    assert!(
        low_count > 0 && zero_count > 0,
        "low and zero stock keep a visible runway cue: low={low_count}, zero={zero_count}"
    );

    let healthy_signature = depot_stage_raster_signature(&mut healthy);
    let low_signature = depot_stage_raster_signature(&mut low);
    let zero_signature = depot_stage_raster_signature(&mut zero);
    assert_ne!(healthy_signature, low_signature);
    assert_ne!(low_signature, zero_signature);
    assert_ne!(healthy_signature, zero_signature);

    for app in [&mut healthy, &mut low, &mut zero] {
        let world = app.world_mut();
        assert!(
            world
                .resource::<BevyRuntimeState>()
                .hit_regions
                .iter()
                .all(|region| region.kind != "micro_depot"),
            "stock runway must not add a depot hit region"
        );
    }
}

#[test]
fn micro_depot_stock_runway_reconciles_and_cleans_up_stale_visuals() {
    let mut app = render_test_app(render_state_with_stock(8, 8));
    let before = depot_stage_sprite_count(&mut app);
    assert!(
        before > 2,
        "healthy stock should include runway sprites in addition to the glyph/detail pair"
    );

    let world = app.world_mut();
    world
        .resource_mut::<BevyRuntimeState>()
        .render_state
        .as_mut()
        .expect("stock runway render state")
        .micro_depot_facilities
        .clear();
    app.update();

    let after = depot_stage_sprite_count(&mut app);
    assert_eq!(after, 0, "stale stock runway sprites must be despawned");
    let world = app.world_mut();
    let mut glyphs = world.query::<&PixelWorldMicroDepotVisual>();
    let mut details = world.query::<&PixelWorldMicroDepotDetailVisual>();
    assert_eq!(glyphs.iter(world).count(), 0);
    assert_eq!(details.iter(world).count(), 0);
}

#[test]
fn micro_depot_stock_runway_segments_have_narrow_screen_minimum_and_dark_backing() {
    let mut app = render_test_app(render_state_with_stock(8, 8));
    let segments = runway_probes(&mut app);
    assert_eq!(
        segments.len(),
        4,
        "healthy stock keeps four runway segments"
    );
    assert_eq!(
        segments
            .iter()
            .map(|segment| segment.segment.expect("runway probe has a segment id"))
            .collect::<BTreeSet<_>>()
            .len(),
        4,
        "runway segment identity remains stable"
    );
    assert!(
        segments.iter().all(|segment| {
            let footprint = rotated_screen_footprint(segment.size, segment.rotation);
            footprint.x >= 4.0 && footprint.y >= 2.5
        }),
        "every runway segment needs at least a 4x2.5px screen proxy footprint"
    );
    assert!(
        segments
            .iter()
            .all(|segment| (segment.layer_z - segments[0].layer_z).abs() <= 0.001),
        "runway segments share one stable treatment layer"
    );
    assert!(
        has_dark_backing_for_each_segment(&mut app, &segments),
        "each runway segment needs a dark backing/outline at the same screen position"
    );
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot"),
        "runway geometry must remain non-interactive"
    );
}

#[test]
fn micro_depot_zero_stock_runway_has_color_independent_crossing_geometry() {
    let mut app = render_test_app(render_state_with_stock(0, 8));
    let runway = runway_probes(&mut app);
    assert_eq!(runway.len(), 4, "zero stock keeps four runway slots");
    let diagonals = stock_stage_probes(&mut app)
        .into_iter()
        .filter(|probe| probe.rotation.sin().abs() >= 0.25 && probe.rotation.cos().abs() >= 0.25)
        .collect::<Vec<_>>();
    assert!(
        diagonals.iter().enumerate().any(|(index, left)| {
            diagonals.iter().skip(index + 1).any(|right| {
                (left.rotation.signum() != right.rotation.signum())
                    && (left.translation.truncate() - right.translation.truncate()).length() <= 0.1
            })
        }),
        "zero stock needs a visible double-diagonal/X shape at one slot, independent of color"
    );
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot"),
        "zero-stock runway geometry must remain non-interactive"
    );
}

#[test]
fn micro_depot_stock_throughput_texts_use_compact_neutral_fallback_and_reconcile() {
    let mut app = render_test_app(render_state_with_stock_throughput_texts());
    let runway = runway_probes(&mut app);
    let labels = stock_throughput_texts(&mut app);
    let mut rendered = labels
        .iter()
        .map(|(text, _)| text.clone())
        .collect::<Vec<_>>();
    rendered.sort();
    assert_eq!(
        rendered,
        vec!["0/8", "2/8", "8/8"],
        "known positive throughput limits render compact neutral stock text"
    );
    assert!(
        labels.iter().all(|(_, position)| {
            position.z >= MICRO_DEPOT_LAYER_Z + 0.001
                && position.z <= MICRO_DEPOT_LAYER_Z + 0.1
                && runway.iter().any(|segment| {
                    (position.truncate() - segment.translation.truncate()).length() <= 24.0
                })
        }),
        "throughput text stays in the depot stock visual lane and layer"
    );
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot"),
        "throughput text must remain non-interactive"
    );

    {
        let world = app.world_mut();
        let mut runtime = world.resource_mut::<BevyRuntimeState>();
        let facilities = &mut runtime
            .render_state
            .as_mut()
            .expect("throughput text render state")
            .micro_depot_facilities;
        let low = facilities
            .iter_mut()
            .find(|facility| facility.id == "micro_depot:throughput-low")
            .expect("low throughput depot");
        low.available_units_by_kind.insert("data".to_string(), 0);
        low.throughput_remaining_units = 0;
    }
    app.update();

    let mut updated = stock_throughput_texts(&mut app)
        .into_iter()
        .map(|(text, _)| text)
        .collect::<Vec<_>>();
    updated.sort();
    assert_eq!(
        updated,
        vec!["0/8", "0/8", "8/8"],
        "throughput text updates in place without stale labels"
    );
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot")
    );

    world
        .resource_mut::<BevyRuntimeState>()
        .render_state
        .as_mut()
        .expect("throughput text render state")
        .micro_depot_facilities
        .clear();
    app.update();
    assert_eq!(
        stock_throughput_texts(&mut app).len(),
        0,
        "removed depots leave no stale throughput text"
    );
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot")
    );
}

#[test]
fn micro_depot_stock_throughput_texts_meet_readable_font_and_backing_gate() {
    let mut app = render_test_app(render_state_with_stock_throughput_texts());
    let labels = stock_throughput_text_styles(&mut app);
    assert_eq!(
        labels.len(),
        3,
        "known throughput states render three labels"
    );
    assert!(
        labels.iter().all(|(_, font_size, _)| *font_size >= 12.0),
        "throughput labels need a narrow-screen-readable font size of at least 12px"
    );

    let backings = stock_throughput_backings(&mut app);
    assert_eq!(
        backings.len(),
        labels.len(),
        "every throughput label needs one opaque dark backing sprite"
    );
    assert!(
        labels.iter().all(|(_, _, label_position)| {
            backings.iter().any(|(_, backing_position)| {
                backing_position.z < label_position.z
                    && (backing_position.truncate() - label_position.truncate()).length() <= 2.0
            })
        }),
        "throughput backing stays below and adjacent to its text"
    );

    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot")
    );

    {
        let world = app.world_mut();
        let mut runtime = world.resource_mut::<BevyRuntimeState>();
        let low = runtime
            .render_state
            .as_mut()
            .expect("throughput text render state")
            .micro_depot_facilities
            .iter_mut()
            .find(|facility| facility.id == "micro_depot:throughput-low")
            .expect("low throughput depot");
        low.available_units_by_kind.insert("data".to_string(), 0);
        low.throughput_remaining_units = 0;
    }
    app.update();

    let updated_labels = stock_throughput_text_styles(&mut app);
    assert_eq!(
        updated_labels.len(),
        3,
        "throughput font and backing reconcile without dropping labels"
    );
    assert!(
        updated_labels
            .iter()
            .all(|(_, font_size, _)| *font_size >= 12.0)
    );
    let updated_backings = stock_throughput_backings(&mut app);
    assert_eq!(updated_backings.len(), updated_labels.len());
    assert!(updated_labels.iter().all(|(_, _, label_position)| {
        updated_backings.iter().any(|(_, backing_position)| {
            backing_position.z < label_position.z
                && (backing_position.truncate() - label_position.truncate()).length() <= 2.0
        })
    }));
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot")
    );

    world
        .resource_mut::<BevyRuntimeState>()
        .render_state
        .as_mut()
        .expect("throughput text render state")
        .micro_depot_facilities
        .clear();
    app.update();
    assert!(stock_throughput_text_styles(&mut app).is_empty());
    assert!(stock_throughput_backings(&mut app).is_empty());
    let world = app.world_mut();
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|region| region.kind != "micro_depot")
    );
}

#[test]
fn depot_authored_body_detail_and_native_readout_keep_one_unit_contract() {
    let mut state = sample_render_state(12000.);
    let mut facility = depot("pixels", "active");
    facility.throughput_limit_units_per_epoch = 10;
    facility.throughput_remaining_units = 7;
    state.micro_depot_facilities = vec![facility];
    let mut app = render_test_app(state);
    {
        let world = app.world_mut();
        world
            .query::<&mut Window>()
            .single_mut(world)
            .unwrap()
            .resolution
            .set(1280., 720.);
    }
    app.update();
    let world = app.world_mut();
    let (body, transform) = world
        .query_filtered::<(&Sprite, &Transform), With<PixelWorldMicroDepotVisual>>()
        .single(world)
        .unwrap();
    assert_eq!(body.custom_size, Some(Vec2::splat(16.)));
    let y = transform.translation.y;
    let detail = world
        .query_filtered::<&Sprite, With<PixelWorldMicroDepotDetailVisual>>()
        .single(world)
        .unwrap();
    assert_eq!(detail.custom_size, Some(Vec2::new(8., 3.)));
    let (text,transform,font)=world.query_filtered::<(&Text2d,&Transform,&TextFont),With<crate::render::micro_depot_facilities::PixelWorldMicroDepotThroughputTextVisual>>().single(world).unwrap();
    assert_eq!(text.0, "7/10");
    assert_eq!(font.font_size, FontSize::Px(12.));
    assert_eq!(transform.translation.y - y, 16.);
    assert!(
        world
            .resource::<BevyRuntimeState>()
            .hit_regions
            .iter()
            .all(|hit| hit.kind != "micro_depot")
    );
}
