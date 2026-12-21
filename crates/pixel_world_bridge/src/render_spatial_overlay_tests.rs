use super::*;
use crate::render::spatial_overlays::SpatialOverlayVisual;

#[test]
fn aggregate_event_crisis_and_beacon_overlays_render_distinct_glyphs_and_hit_identities() {
    let mut state = sample_render_state(12000.0);
    state.industry_aggregates = vec![crate::spatial_display::SpatialVisual {
        id: "agg".into(),
        label: "Industry".into(),
        pos: sample_position(1400000.0, 900000.0),
        historical: false,
        member_count: Some("42".into()),
    }];
    state.world_events = vec![crate::spatial_display::SpatialVisual {
        id: "event".into(),
        label: "Published".into(),
        pos: sample_position(1600000.0, 1100000.0),
        historical: true,
        member_count: None,
    }];
    state.spatial_crises = vec![crate::spatial_display::SpatialVisual {
        id: "crisis-1".into(),
        label: "solar_storm".into(),
        pos: sample_position(1500000.0, 1000000.0),
        historical: false,
        member_count: None,
    }];
    state.site_beacons = vec![crate::spatial_display::SpatialVisual {
        id: "beacon-1".into(),
        label: "hardware_part".into(),
        pos: sample_position(1550000.0, 1050000.0),
        historical: false,
        member_count: Some("×4".into()),
    }];
    let mut app = render_test_app(state);
    let markers = app
        .world_mut()
        .query::<&SpatialOverlayVisual>()
        .iter(app.world())
        .count();
    assert_eq!(markers, 12);
    let hits = hit_regions(&mut app);
    for (kind, id) in [
        ("industry_aggregate", "agg"),
        ("world_event", "event"),
        ("spatial_crisis", "crisis-1"),
        ("site_beacon", "beacon-1"),
    ] {
        assert!(
            hits.iter().any(|h| h.kind == kind && h.id == id),
            "missing hit {kind}:{id}"
        );
    }
    let shapes = app
        .world_mut()
        .query::<(&SpatialOverlayVisual, &Sprite, &Transform)>()
        .iter(app.world())
        .map(|(v, s, t)| (v.kind, v.part, s.custom_size, t.rotation))
        .collect::<Vec<_>>();
    assert!(shapes.iter().any(|(k, p, sz, r)| {
        *k == "industry_aggregate"
            && *p == 0
            && *sz == Some(Vec2::new(20.0, 14.0))
            && *r == Quat::IDENTITY
    }));
    assert!(
        shapes.iter().any(|(k, p, sz, _)| *k == "world_event"
            && *p == 1
            && *sz == Some(Vec2::new(7.0, 2.0)))
    );
    assert!(shapes.iter().any(|(k, p, sz, _)| *k == "spatial_crisis"
        && *p == 0
        && *sz == Some(Vec2::new(14.0, 14.0))));
    assert!(shapes.iter().any(|(k, p, sz, r)| {
        *k == "site_beacon" && *p == 0 && *sz == Some(Vec2::new(12.0, 14.0)) && *r == Quat::IDENTITY
    }));
    let texts = app
        .world_mut()
        .query::<(&SpatialOverlayVisual, &Text2d)>()
        .iter(app.world())
        .map(|(v, t)| (v.kind, t.0.clone()))
        .collect::<Vec<_>>();
    assert!(
        texts
            .iter()
            .any(|(k, t)| *k == "industry_aggregate" && t.contains("42"))
    );
    assert!(texts.iter().any(|(k, _)| *k == "world_event"));
    assert!(
        texts
            .iter()
            .any(|(k, t)| *k == "spatial_crisis" && t.contains("solar_storm"))
    );
    assert!(
        texts
            .iter()
            .any(|(k, t)| *k == "site_beacon" && t.contains("×4"))
    );
    {
        let mut runtime = app.world_mut().resource_mut::<BevyRuntimeState>();
        let state = runtime.render_state.as_mut().unwrap();
        state.industry_aggregates.clear();
        state.world_events.clear();
        state.spatial_crises.clear();
        state.site_beacons.clear();
        runtime.render_version += 1;
    }
    app.update();
    assert_eq!(
        app.world_mut()
            .query::<&SpatialOverlayVisual>()
            .iter(app.world())
            .count(),
        0
    );
    assert!(!hit_regions(&mut app).iter().any(|h| matches!(
        h.kind,
        "industry_aggregate" | "world_event" | "spatial_crisis" | "site_beacon"
    )));
}
