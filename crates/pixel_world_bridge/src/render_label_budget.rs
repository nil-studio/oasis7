//! A single budget across every canvas text producer, after scene reconciliation.
//! Hidden labels retain their identity so shrinking scenes restore them without
//! touching markers, input regions, or the complete host-side Targets list.
use super::*;

const MAX_LABEL_SCALARS: usize = 128;
const SPOTLIGHT_DIM_FACTOR: f32 = 0.22;

#[derive(Component)]
pub(crate) struct BudgetHidden(Visibility);

#[derive(Component, Clone, Copy)]
pub(crate) struct SpotlightSavedAlpha {
    base_alpha: f32,
    dimmed_alpha: f32,
}

type LabelQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut Text2d,
        &'static mut Visibility,
        Option<&'static BudgetHidden>,
        Option<&'static agent_labels::PixelWorldAgentLabel>,
        Option<&'static location_labels::PixelWorldLocationLabel>,
        Option<&'static module_visual_entities::PixelWorldModuleVisualLabel>,
        Option<&'static map_labels::PixelWorldMapLabel>,
        Option<&'static PixelWorldSelectedResourceReadout>,
        Option<&'static micro_depot_facilities::PixelWorldMicroDepotThroughputTextVisual>,
        Option<&'static spatial_overlays::SpatialOverlayVisual>,
    ),
>;

type SpotlightSpriteQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        &'static mut Sprite,
        &'static Transform,
        Option<&'static SpotlightSavedAlpha>,
        Option<&'static spatial_overlays::SpatialOverlayVisual>,
        Has<PixelWorldHotspotVisual>,
        Has<hotspot_core::PixelWorldHotspotCoreVisual>,
        Has<hotspot_cues::PixelWorldHotspotCueVisual>,
        Has<PixelWorldLinkVisual>,
    ),
    (
        Without<Text2d>,
        Without<PixelWorldGridVisual>,
        Without<grounding::PixelWorldGroundingVisual>,
    ),
>;

#[derive(SystemParam)]
pub(crate) struct LabelBudgetQueries<'w, 's> {
    labels: LabelQuery<'w, 's>,
    throughput_backings: Query<
        'w,
        's,
        (
            Entity,
            &'static micro_depot_facilities::PixelWorldMicroDepotThroughputBackingVisual,
            &'static mut Visibility,
            Option<&'static BudgetHidden>,
        ),
        Without<Text2d>,
    >,
    spotlight_sprites: SpotlightSpriteQuery<'w, 's>,
}

fn label_matches_legend_filter(
    filter: &str,
    has_agent: bool,
    has_location: bool,
    has_module: bool,
    has_throughput: bool,
    map_label: Option<&map_labels::PixelWorldMapLabel>,
    hotspot: Option<&VisualHotspot>,
    overlay: Option<&spatial_overlays::SpatialOverlayVisual>,
) -> bool {
    match filter {
        "location" => has_location || has_throughput,
        "agent" => has_agent,
        "facility" => has_module || overlay.is_some_and(|o| o.kind == "industry_aggregate"),
        "beacon" => overlay.is_some_and(|o| o.kind == "site_beacon"),
        "route" => map_label.is_some_and(|m| m.id.starts_with("map:route:")),
        "goal" => {
            hotspot.is_some_and(|h| h.kind == "goal")
                || overlay.is_some_and(|o| o.kind == "world_event")
        }
        "blocker" => {
            hotspot.is_some_and(|h| h.kind == "blocker")
                || overlay.is_some_and(|o| o.kind == "spatial_crisis")
        }
        "resource" => false,
        _ => true,
    }
}

fn classify_sprite_legend_layer(
    z: f32,
    overlay: Option<&spatial_overlays::SpatialOverlayVisual>,
    is_hotspot: bool,
    is_link: bool,
) -> Option<&'static str> {
    if let Some(overlay) = overlay {
        return match overlay.kind {
            "site_beacon" => Some("beacon"),
            "spatial_crisis" => Some("blocker"),
            "industry_aggregate" => Some("facility"),
            "world_event" => Some("goal"),
            _ => None,
        };
    }
    if is_hotspot {
        return Some(if z >= BLOCKER_ATTENTION_LAYER_Z - 0.1 {
            "blocker"
        } else {
            "goal"
        });
    }
    if is_link || (0.40..=0.75).contains(&z) {
        return Some("route");
    }
    if (0.30..=0.39).contains(&z) {
        return Some("resource");
    }
    if (0.95..=2.62).contains(&z) {
        return Some("location");
    }
    if (2.65..=2.78).contains(&z) {
        return Some("facility");
    }
    if (2.80..=4.20).contains(&z) {
        return Some("agent");
    }
    None
}

pub(crate) fn enforce_label_budget(
    mut commands: Commands,
    runtime: Res<BevyRuntimeState>,
    mut queries: LabelBudgetQueries,
) {
    let labels = &mut queries.labels;
    let state = runtime.render_state.as_ref();
    let base_budget = state.map_or(100, |state| state.display_profile.labels());
    let density_mode = state
        .and_then(|s| s.presentation.density_mode.as_deref())
        .map(str::trim);
    // DisplayProfile::labels() (100 Legacy / 200 WorldView) is a hard ABI/render ceiling;
    // "rich" lowers producer zoom gating (e.g. Tactical-tier agent labels) while staying capped at base_budget.
    let max_visible_labels = match density_mode {
        Some("clean") => (base_budget / 5).max(8),
        _ => base_budget,
    };
    let active_filter = state
        .and_then(|s| s.presentation.legend_filter.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "all");
    let clean_suppresses_ambient = density_mode == Some("clean") && runtime.camera.zoom < 1.55;
    let selection = state.and_then(|state| state.selection.as_ref());
    let primary_hotspot = |kind: &str| {
        state.and_then(|state| {
            state
                .visual_hotspots
                .iter()
                .filter(|hotspot| hotspot.kind == kind)
                .map(|hotspot| hotspot.id.as_str())
                .min()
        })
    };
    let primary_goal = primary_hotspot("goal");
    let primary_blocker = primary_hotspot("blocker");
    let mut candidates = Vec::new();
    let mut suppressed_entities = Vec::new();
    for (
        entity,
        text,
        visibility,
        hidden,
        agent,
        location,
        module,
        map,
        readout,
        throughput,
        overlay,
    ) in labels.iter_mut()
    {
        // Preserve any producer's intentional visibility. Only labels hidden
        // by this budget may be restored here.
        if text.0.is_empty() || (*visibility == Visibility::Hidden && hidden.is_none()) {
            continue;
        }
        let identity = agent
            .map(|label| ("agent", label.id.as_str()))
            .or_else(|| location.map(|label| ("location", label.id.as_str())))
            .or_else(|| module.map(|label| ("module_visual", label.id.as_str())))
            .or_else(|| overlay.map(|label| (label.kind, label.id.as_str())));
        let selected = identity.is_some_and(|(kind, id)| {
            selection.is_some_and(|selection| selection.kind == kind && selection.id == id)
        });
        let hotspot = map.and_then(|label| {
            let id = label.id.strip_prefix("map:")?;
            state?
                .visual_hotspots
                .iter()
                .find(|hotspot| hotspot.id == id)
        });
        let priority = if selected || readout.is_some() {
            0
        } else if hotspot.is_some_and(|hotspot| Some(hotspot.id.as_str()) == primary_goal) {
            1
        } else if hotspot.is_some_and(|hotspot| Some(hotspot.id.as_str()) == primary_blocker) {
            2
        } else if hotspot.is_some() {
            3
        } else if overlay.is_some_and(|overlay| overlay.kind == "spatial_crisis") {
            4
        } else if overlay.is_some_and(|overlay| overlay.kind == "site_beacon") {
            5
        } else if identity.is_some() {
            6
        } else {
            7
        };
        let filtered_by_legend = active_filter.is_some_and(|filter| {
            !selected
                && readout.is_none()
                && !label_matches_legend_filter(
                    filter,
                    agent.is_some(),
                    location.is_some(),
                    module.is_some(),
                    throughput.is_some(),
                    map,
                    hotspot,
                    overlay,
                )
        });
        let filtered_by_clean = clean_suppresses_ambient && priority >= 6;
        if filtered_by_legend || filtered_by_clean {
            suppressed_entities.push(entity);
            continue;
        }
        let stable_id = identity
            .map(|(kind, id)| format!("{kind}:{id}"))
            .or_else(|| map.map(|label| label.id.clone()))
            .unwrap_or_else(|| text.0.chars().take(MAX_LABEL_SCALARS - 1).collect());
        candidates.push((priority, stable_id, entity));
    }
    candidates.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.to_bits().cmp(&right.2.to_bits()))
    });
    let mut visible_throughput_ids = HashSet::new();
    for entity in suppressed_entities {
        let Ok((_, mut text, mut visibility, hidden, _, _, _, _, _, _, _)) = labels.get_mut(entity)
        else {
            continue;
        };
        if text.0.chars().count() > MAX_LABEL_SCALARS {
            text.0 = text
                .0
                .chars()
                .take(MAX_LABEL_SCALARS - 1)
                .chain(['…'])
                .collect();
        }
        if hidden.is_none() {
            commands.entity(entity).insert(BudgetHidden(*visibility));
            *visibility = Visibility::Hidden;
        }
    }
    for (index, (_, _, entity)) in candidates.into_iter().enumerate() {
        let Ok((_, mut text, mut visibility, hidden, _, _, _, _, _, throughput, _)) =
            labels.get_mut(entity)
        else {
            continue;
        };
        if text.0.chars().count() > MAX_LABEL_SCALARS {
            text.0 = text
                .0
                .chars()
                .take(MAX_LABEL_SCALARS - 1)
                .chain(['…'])
                .collect();
        }
        if index < max_visible_labels {
            if let Some(hidden) = hidden {
                *visibility = hidden.0;
                commands.entity(entity).remove::<BudgetHidden>();
            }
            if let Some(throughput) = throughput {
                visible_throughput_ids.insert(throughput.id.clone());
            }
        } else if hidden.is_none() {
            commands.entity(entity).insert(BudgetHidden(*visibility));
            *visibility = Visibility::Hidden;
        }
    }
    for (entity, backing, mut visibility, hidden) in queries.throughput_backings.iter_mut() {
        if visible_throughput_ids.contains(&backing.id) {
            if let Some(hidden) = hidden {
                *visibility = hidden.0;
                commands.entity(entity).remove::<BudgetHidden>();
            }
        } else if hidden.is_none() && *visibility != Visibility::Hidden {
            commands.entity(entity).insert(BudgetHidden(*visibility));
            *visibility = Visibility::Hidden;
        }
    }
    for (
        entity,
        mut sprite,
        transform,
        saved,
        overlay,
        is_hotspot,
        is_hotspot_core,
        is_hotspot_cue,
        is_link,
    ) in queries.spotlight_sprites.iter_mut()
    {
        let current_alpha = sprite.color.alpha();
        let base_alpha = match saved {
            Some(saved) if (current_alpha - saved.dimmed_alpha).abs() <= 1e-4 => saved.base_alpha,
            _ => current_alpha,
        };
        let should_dim = active_filter.is_some_and(|filter| {
            classify_sprite_legend_layer(
                transform.translation.z,
                overlay,
                is_hotspot || is_hotspot_core || is_hotspot_cue,
                is_link,
            )
            .is_some_and(|layer| layer != filter)
        });
        if should_dim {
            let dimmed_alpha = base_alpha * SPOTLIGHT_DIM_FACTOR;
            sprite.color.set_alpha(dimmed_alpha);
            commands.entity(entity).insert(SpotlightSavedAlpha {
                base_alpha,
                dimmed_alpha,
            });
        } else if saved.is_some() {
            sprite.color.set_alpha(base_alpha);
            commands.entity(entity).remove::<SpotlightSavedAlpha>();
        }
    }
}

#[cfg(test)]
#[path = "render_label_budget_tests.rs"]
mod tests;
