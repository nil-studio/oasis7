use super::*;

#[derive(Component)]
pub(crate) struct SpatialOverlayVisual {
    pub kind: &'static str,
    pub id: String,
    pub part: u8,
}

pub(super) fn clear(commands: &mut Commands, existing: &Query<(Entity, &SpatialOverlayVisual)>) {
    for (entity, _) in existing.iter() {
        commands.entity(entity).despawn();
    }
}

pub(super) fn reconcile(
    commands: &mut Commands,
    runtime: &mut BevyRuntimeState,
    existing: &Query<(Entity, &SpatialOverlayVisual)>,
    width: f64,
    height: f64,
    rebuild_hits: bool,
) {
    let Some(state) = runtime.render_state.as_ref() else {
        clear(commands, existing);
        return;
    };
    let Some(bounds) = state.world_bounds.as_ref() else {
        clear(commands, existing);
        return;
    };
    let old: HashMap<_, _> = existing
        .iter()
        .map(|(entity, visual)| ((visual.kind, visual.id.clone(), visual.part), entity))
        .collect();
    let mut active = HashSet::new();
    for (kind, visuals) in [
        ("industry_aggregate", &state.industry_aggregates),
        ("world_event", &state.world_events),
        ("spatial_crisis", &state.spatial_crises),
        ("site_beacon", &state.site_beacons),
    ] {
        for visual in visuals {
            let Some((x, y)) = to_canvas_point(&visual.pos, bounds, width, height, &runtime.camera)
            else {
                continue;
            };
            if x < -20.0 || y < -20.0 || x > width + 20.0 || y > height + 20.0 {
                continue;
            }
            let aggregate = kind == "industry_aggregate";
            let crisis = kind == "spatial_crisis";
            let beacon = kind == "site_beacon";
            let half = if aggregate {
                11.0
            } else if crisis {
                9.0
            } else if beacon {
                8.0
            } else {
                7.0
            };
            if rebuild_hits {
                runtime.hit_regions.push(HitRegion {
                    kind,
                    id: visual.id.clone(),
                    left: x - half,
                    top: y - half,
                    right: x + half,
                    bottom: y + half,
                });
            }
            let color = if aggregate {
                Color::srgb_u8(34, 211, 238)
            } else if crisis {
                if visual.historical {
                    Color::srgb_u8(249, 115, 22)
                } else {
                    Color::srgb_u8(239, 68, 68)
                }
            } else if beacon {
                if visual.historical {
                    Color::srgb_u8(45, 212, 191)
                } else {
                    Color::srgb_u8(52, 211, 153)
                }
            } else if visual.historical {
                Color::srgb_u8(148, 163, 184)
            } else {
                Color::srgb_u8(251, 191, 36)
            };
            let parts = if visual.label.is_empty() && visual.member_count.is_none() {
                2
            } else {
                3
            };
            for part in 0..parts {
                let key = (kind, visual.id.clone(), part);
                active.insert(key.clone());
                let marker = SpatialOverlayVisual {
                    kind,
                    id: visual.id.clone(),
                    part,
                };
                let transform = Transform::from_translation(to_bevy_translation(
                    x,
                    y,
                    width,
                    height,
                    2.85 + f32::from(part) * 0.01,
                ));
                let entity = old
                    .get(&key)
                    .copied()
                    .unwrap_or_else(|| commands.spawn_empty().id());
                if part == 2 {
                    let name = visual.label.chars().take(24).collect::<String>();
                    let label = visual
                        .member_count
                        .as_ref()
                        .map_or(name.clone(), |count| format!("{name} · {count}"));
                    let mut text_transform = transform;
                    text_transform.translation.y -= 18.0;
                    text_transform.translation.z = 5.05;
                    commands.entity(entity).insert((
                        marker,
                        Text2d::new(label),
                        TextFont {
                            font_size: FontSize::Px(11.0),
                            ..default()
                        },
                        TextColor(color),
                        text_transform,
                    ));
                } else {
                    let mut t = transform;
                    let sprite = if part == 0 {
                        if !aggregate && !beacon {
                            t.rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
                        }
                        let (w, h) = if aggregate {
                            (20.0, 14.0)
                        } else if crisis {
                            (14.0, 14.0)
                        } else if beacon {
                            (12.0, 14.0)
                        } else {
                            (10.0, 10.0)
                        };
                        sprite_for_rect(color, w, h)
                    } else {
                        let (w, h) = if aggregate {
                            (12.0, 3.0)
                        } else if beacon {
                            (6.0, 6.0)
                        } else if visual.historical {
                            (7.0, 2.0)
                        } else {
                            (2.0, 7.0)
                        };
                        sprite_for_rect(Color::srgb_u8(15, 23, 42), w, h)
                    };
                    commands.entity(entity).insert((marker, sprite, t));
                }
            }
        }
    }
    for stamp in &state.settled_landmark_stamps {
        let Some((x, y)) = to_canvas_point(&stamp.pos, bounds, width, height, &runtime.camera)
        else {
            continue;
        };
        if x < -24.0 || y < -24.0 || x > width + 24.0 || y > height + 24.0 {
            continue;
        }
        for (idx, spec) in crate::settled_landmark_stamps::glyph_specs_for_bits(stamp.stamp_bits)
            .into_iter()
            .enumerate()
        {
            let part = 16u8.saturating_add(idx as u8);
            let key = ("settled_landmark_stamp", stamp.id.clone(), part);
            active.insert(key.clone());
            let marker = SpatialOverlayVisual {
                kind: "settled_landmark_stamp",
                id: stamp.id.clone(),
                part,
            };
            let offset_x = if idx % 2 == 0 { -12.0 } else { 12.0 };
            let offset_y = if idx < 2 { -12.0 } else { 12.0 };
            let mut transform = Transform::from_translation(to_bevy_translation(
                x + offset_x,
                y + offset_y,
                width,
                height,
                2.95 + (idx as f32) * 0.01,
            ));
            transform.rotation = Quat::from_rotation_z(spec.rotation_rad);
            let sprite = sprite_for_rect(
                Color::srgb_u8(spec.color[0], spec.color[1], spec.color[2]),
                spec.width,
                spec.height,
            );
            let entity = old
                .get(&key)
                .copied()
                .unwrap_or_else(|| commands.spawn_empty().id());
            commands.entity(entity).insert((marker, sprite, transform));
        }
    }
    for (key, entity) in old {
        if !active.contains(&key) {
            commands.entity(entity).despawn();
        }
    }
}
