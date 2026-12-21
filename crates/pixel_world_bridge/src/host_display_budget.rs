//! Bound the serialized display result without changing the source world.
use super::super::display_profile::DisplayProfile;
use serde_json::{Value, json};
use std::collections::BTreeSet;
const MARKERS: [(&str, &str, u8); 8] = [
    ("spatial_crises", "spatial_crisis", 1),
    ("site_beacons", "site_beacon", 2),
    ("agents", "agent", 3),
    ("locations", "location", 3),
    ("module_visual_entities", "module_visual", 3),
    ("micro_depot_facilities", "facility", 3),
    ("industry_aggregates", "aggregate", 3),
    ("world_events", "event", 3),
];
const DECORATIONS: [&str; 3] = ["links", "social_links", "fragment_terrain"];

pub(super) fn fit(state: &mut Value, input: &Value) -> Result<(), String> {
    let profile: DisplayProfile = serde_json::from_value(
        input
            .get("display_profile")
            .cloned()
            .unwrap_or_else(|| json!("legacy_snapshot_v1")),
    )
    .map_err(|e| e.to_string())?;
    let max_bytes = profile.bytes();
    let max_markers = profile.markers();
    if let Some(budget) = input.get("display_budget").filter(|v| v.is_object()) {
        state["display_budget"] = budget.clone();
        if let Some(count) = budget["source_counts"]["agents"]
            .as_u64()
            .filter(|_| budget["omitted_markers"].as_u64().unwrap_or(0) > 0)
        {
            state["commercial_surface"]["world_read"]["agents"] = json!(count);
        }
    }
    let count: usize = MARKERS
        .iter()
        .map(|(field, _, _)| state[field].as_array().map_or(0, Vec::len))
        .sum();
    if count <= max_markers
        && serde_json::to_vec(state).map_err(|e| e.to_string())?.len() <= max_bytes
        && profile.validate_structure(state).is_ok()
    {
        return Ok(());
    }
    let mut essential: BTreeSet<String> = input["display_budget"]["required_entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|key| {
            key.strip_prefix("factory:")
                .map_or_else(|| key.to_owned(), |id| format!("module_visual:{id}"))
        })
        .collect();
    if let (Some(kind), Some(id)) = (
        state["selection"]["kind"].as_str(),
        state["selection"]["id"].as_str(),
    ) {
        essential.insert(format!("{kind}:{id}"));
    }
    for field in [
        "receipt_target",
        "recommended_target",
        "active_intent_target",
    ] {
        if let Some(id) = state[field]["agent_id"].as_str() {
            essential.insert(format!("agent:{id}"));
        }
    }
    let mut entries = Vec::new();
    for (field, kind, base_tier) in MARKERS {
        let values = state[field]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        for value in values {
            let id = value["id"].as_str().unwrap_or("");
            let tier = if essential.contains(&format!("{kind}:{id}")) {
                0
            } else {
                base_tier
            };
            entries.push((tier, field, id.to_string(), value));
        }
    }
    // Routes and terrain are decorative. Retaining orphan route geometry after
    // removing endpoints would be misleading, so omit this layer as a whole.
    let mut omitted_decorations = 0;
    for field in DECORATIONS {
        if let Some(values) = state[field].as_array_mut() {
            omitted_decorations += values.len();
            values.clear();
        }
    }
    state["display_budget"]["output_omitted_markers"] = json!(count);
    state["display_budget"]["output_projected_markers"] = json!(0);
    state["display_budget"]["output_omitted_decorations"] = json!(omitted_decorations);
    state["display_budget"]["output_reason"] = json!("byte_or_marker_or_structure_budget");
    let mut remaining_nodes = profile.nodes() - profile.structure_cost_at(state, 0)?;
    let base = serde_json::to_vec(state).map_err(|e| e.to_string())?.len();
    let mut remaining = max_bytes
        .checked_sub(base + 128)
        .ok_or("pixel world required display capacity exceeded")?;
    entries.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    let mut retained = 0;
    for (tier, field, _, value) in entries {
        let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?.len() + 1;
        // Marker values are at root -> array -> value depth. Charge each
        // subtree once, avoiding a full-scene scan for every optional marker.
        let nodes = profile.structure_cost_at(&value, 2).ok();
        if retained < max_markers
            && bytes <= remaining
            && nodes.is_some_and(|nodes| nodes <= remaining_nodes)
        {
            state[field]
                .as_array_mut()
                .ok_or("invalid display marker array")?
                .push(value);
            remaining -= bytes;
            remaining_nodes -= nodes.expect("checked structure cost");
            retained += 1;
        } else if tier == 0 {
            return Err("pixel world required display capacity exceeded".into());
        }
    }
    state["display_budget"]["output_omitted_markers"] = json!(count - retained);
    state["display_budget"]["output_projected_markers"] = json!(retained);
    if serde_json::to_vec(state).map_err(|e| e.to_string())?.len() > max_bytes {
        return Err("pixel world display output capacity exceeded".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_clipping_preserves_navigation_factory_with_adapted_kind() {
        let mut state = json!({"agents":[],"locations":[],"module_visual_entities":[],
            "micro_depot_facilities":[],"industry_aggregates":[],"world_events":[]});
        state["module_visual_entities"] = json!(
            (0..500)
                .map(|i| json!({"id":format!("F{i:04}"),"label":"😀".repeat(128)}))
                .collect::<Vec<_>>()
        );
        let input = json!({"display_budget":{"required_entities":["factory:F0499"]}});
        fit(&mut state, &input).unwrap();
        assert!(
            state["module_visual_entities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["id"] == "F0499")
        );
        assert!(
            state["display_budget"]["output_omitted_markers"]
                .as_u64()
                .unwrap()
                > 0
        );
    }
}
