use super::*;

pub(crate) fn shared_animation_version() -> u64 {
    BRIDGE_SHARED.with(|shared| shared.borrow().animation_version)
}

pub(crate) fn hash_f64(hasher: &mut DefaultHasher, value: f64) {
    value.to_bits().hash(hasher);
}

pub(crate) fn hash_position(hasher: &mut DefaultHasher, position: &Position) {
    hash_f64(hasher, position.x_cm);
    hash_f64(hasher, position.y_cm);
    hash_f64(hasher, position.z_cm);
}

fn hash_optional_position(hasher: &mut DefaultHasher, position: Option<&Position>) {
    position.is_some().hash(hasher);
    if let Some(position) = position {
        hash_position(hasher, position);
    }
}

fn social_link_sort_key(link: &SocialLink) -> (&str, u64, u64, u64, u64, u64, u64, &str, &str) {
    (
        link.id.as_str(),
        link.from.x_cm.to_bits(),
        link.from.y_cm.to_bits(),
        link.from.z_cm.to_bits(),
        link.to.x_cm.to_bits(),
        link.to.y_cm.to_bits(),
        link.to.z_cm.to_bits(),
        link.relation_kind.as_str(),
        link.lifecycle.as_str(),
    )
}

fn hash_social_links(hasher: &mut DefaultHasher, links: &[SocialLink]) {
    let mut ordered = links.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|link| social_link_sort_key(link));
    ordered.len().hash(hasher);
    for link in ordered {
        link.id.hash(hasher);
        hash_position(hasher, &link.from);
        hash_position(hasher, &link.to);
        link.relation_kind.hash(hasher);
        link.lifecycle.hash(hasher);
    }
}

pub(crate) fn render_content_signature(render_state: Option<&RenderState>) -> u64 {
    render_signature(render_state, RenderSignatureMode::Content)
}

pub(crate) fn camera_content_signature(render_state: Option<&RenderState>) -> u64 {
    render_signature(render_state, RenderSignatureMode::Camera)
}

#[derive(Clone, Copy)]
enum RenderSignatureMode {
    Content,
    Camera,
}

fn render_signature(render_state: Option<&RenderState>, mode: RenderSignatureMode) -> u64 {
    let include_agent_labels = matches!(mode, RenderSignatureMode::Content);
    let include_resource_reports = matches!(mode, RenderSignatureMode::Content);
    let mut hasher = DefaultHasher::new();
    let Some(render_state) = render_state else {
        return hasher.finish();
    };

    if matches!(mode, RenderSignatureMode::Content) {
        render_state.locale.hash(&mut hasher);
        render_state.presentation.legend_filter.hash(&mut hasher);
        render_state.presentation.density_mode.hash(&mut hasher);
    }

    render_state.world_bounds.is_some().hash(&mut hasher);
    if let Some(bounds) = render_state.world_bounds.as_ref() {
        hash_f64(&mut hasher, bounds.width_cm);
        hash_f64(&mut hasher, bounds.depth_cm);
        hash_f64(&mut hasher, bounds.height_cm);
    }

    render_state.locations.len().hash(&mut hasher);
    for location in &render_state.locations {
        location.id.hash(&mut hasher);
        hash_position(&mut hasher, &location.pos);
        hash_f64(&mut hasher, location.size_hint_px.unwrap_or(0.0));
        location.marker_role.hash(&mut hasher);
        hash_f64(&mut hasher, location.marker_alpha.unwrap_or(0.0));
        if matches!(mode, RenderSignatureMode::Content) {
            location.label.hash(&mut hasher);
        }
        if include_resource_reports {
            location.resource_summary.hash(&mut hasher);
        }
    }

    render_state.fragment_terrain.len().hash(&mut hasher);
    for fragment in &render_state.fragment_terrain {
        fragment.id.hash(&mut hasher);
        hash_position(&mut hasher, &fragment.pos);
        hash_f64(&mut hasher, fragment.footprint_cm);
        fragment.color.hash(&mut hasher);
        if matches!(mode, RenderSignatureMode::Content) {
            fragment.dominant_compound.hash(&mut hasher);
        }
        hash_f64(&mut hasher, fragment.emphasis.unwrap_or(0.0));
    }

    render_state.module_visual_entities.len().hash(&mut hasher);
    for entity in &render_state.module_visual_entities {
        entity.id.hash(&mut hasher);
        hash_position(&mut hasher, &entity.pos);
        if matches!(mode, RenderSignatureMode::Content) {
            entity.module_id.hash(&mut hasher);
            entity.kind.hash(&mut hasher);
            entity.factory_kind.hash(&mut hasher);
            entity.label.hash(&mut hasher);
        }
    }

    render_state.agents.len().hash(&mut hasher);
    for agent in &render_state.agents {
        agent.id.hash(&mut hasher);
        if include_agent_labels {
            agent.label.hash(&mut hasher);
        }
        hash_optional_position(&mut hasher, agent.pos.as_ref());
        hash_f64(&mut hasher, agent.size_hint_px.unwrap_or(0.0));
        if matches!(mode, RenderSignatureMode::Content) {
            agent.position_source.hash(&mut hasher);
            agent.power_state.hash(&mut hasher);
        }
    }

    render_state.links.len().hash(&mut hasher);
    for link in &render_state.links {
        link.id.hash(&mut hasher);
        link.kind.hash(&mut hasher);
        hash_position(&mut hasher, &link.from);
        hash_position(&mut hasher, &link.to);
        hash_f64(&mut hasher, link.emphasis.unwrap_or(0.0));
        if matches!(mode, RenderSignatureMode::Content) {
            link.label.hash(&mut hasher);
        }
        link.status.hash(&mut hasher);
        link.source_class.hash(&mut hasher);
        link.freshness.hash(&mut hasher);
    }

    if matches!(mode, RenderSignatureMode::Content) {
        hash_social_links(&mut hasher, &render_state.social_links);
        facility_signature::hash_visuals(&mut hasher, &render_state.micro_depot_facilities);
    }

    spatial_display::hash(&mut hasher, render_state, include_agent_labels);
    render_state.visual_hotspots.len().hash(&mut hasher);
    for hotspot in &render_state.visual_hotspots {
        hotspot.id.hash(&mut hasher);
        hash_position(&mut hasher, &hotspot.pos);
        hash_f64(&mut hasher, hotspot.emphasis.unwrap_or(0.0));
        hash_f64(&mut hasher, hotspot.size_hint_px.unwrap_or(0.0));
        if matches!(mode, RenderSignatureMode::Content) {
            hotspot.kind.hash(&mut hasher);
            hotspot.label.hash(&mut hasher);
        }
    }

    render_state.receipt_target.is_some().hash(&mut hasher);
    if let Some(receipt_target) = render_state.receipt_target.as_ref() {
        receipt_target.agent_id.hash(&mut hasher);
        receipt_target.state.hash(&mut hasher);
    }

    render_state.recommended_target.is_some().hash(&mut hasher);
    if let Some(recommended_target) = render_state.recommended_target.as_ref() {
        recommended_target.agent_id.hash(&mut hasher);
    }

    if matches!(mode, RenderSignatureMode::Content) {
        render_state
            .active_intent_target
            .is_some()
            .hash(&mut hasher);
        if let Some(active_intent_target) = render_state.active_intent_target.as_ref() {
            active_intent_target.agent_id.hash(&mut hasher);
            active_intent_target.status.hash(&mut hasher);
        }
    }

    hasher.finish()
}
