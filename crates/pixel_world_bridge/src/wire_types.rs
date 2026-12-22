use super::*;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Position {
    pub(crate) x_cm: f64,
    pub(crate) y_cm: f64,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) z_cm: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Location {
    pub(crate) id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) label: String,
    pub(crate) pos: Position,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) radius_cm: f64,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) resource_summary: String,
    pub(crate) size_hint_px: Option<f64>,
    pub(crate) marker_role: Option<String>,
    pub(crate) marker_alpha: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Agent {
    pub(crate) id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) label: String,
    pub(crate) pos: Option<Position>,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) location_id: Option<String>,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) resource_summary: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) status_badges: Vec<String>,
    #[serde(default)]
    pub(crate) position_source: AgentPositionSource,
    pub(crate) size_hint_px: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_optional_string")]
    pub(crate) power_state: Option<String>,
}

fn deserialize_optional_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| value.as_str().map(ToOwned::to_owned)))
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentPositionSource {
    Snapshot,
    LocationDerived,
    #[default]
    Missing,
}

/// Authoritative simulator power state, projected only when the source
/// snapshot contains one of the published enum values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AgentPowerState {
    Normal,
    LowPower,
    Critical,
    Shutdown,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Link {
    pub(crate) id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) kind: String,
    /// Optional producer supplied presentation text. It never participates
    /// in relation authority; viewers fall back to the localized type label.
    #[serde(default)]
    pub(crate) label: Option<String>,
    pub(crate) from: Position,
    pub(crate) to: Position,
    pub(crate) emphasis: Option<f64>,
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[serde(default)]
    pub(crate) source_class: Option<String>,
    #[serde(default)]
    pub(crate) freshness: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct SocialLink {
    pub(crate) id: String,
    pub(crate) from: Position,
    pub(crate) to: Position,
    #[serde(default)]
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) relation_kind: String,
    #[serde(default)]
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) lifecycle: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct FragmentTerrainPatch {
    pub(crate) id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) location_id: String,
    pub(crate) pos: Position,
    pub(crate) footprint_cm: f64,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) dominant_compound: String,
    pub(crate) color: [u8; 3],
    pub(crate) emphasis: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct MicroDepotFacility {
    pub(crate) id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) facility_id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) location_id: String,
    pub(crate) status: String,
    pub(crate) pos: Position,
    #[serde(default)]
    pub(crate) service_radius_cm: f64,
    /// Monotonic snapshot revision for the facility inventory. This is
    /// display provenance only; it never participates in renderer decisions.
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    #[serde(default, alias = "inventoryRevision")]
    pub(crate) inventory_revision: u64,
    /// Authoritative stock by resource kind. The renderer only uses the
    /// positive total as a zero-stock guard; the published map remains
    /// available to future presentation surfaces without inventing a capacity
    /// denominator.
    #[serde(default, alias = "availableUnitsByKind")]
    pub(crate) available_units_by_kind: BTreeMap<String, i64>,
    /// Current throughput window and its remaining/limit counters.
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    #[serde(default, alias = "throughputEpoch")]
    pub(crate) throughput_epoch: u64,
    #[serde(default, alias = "throughputRemainingUnits")]
    pub(crate) throughput_remaining_units: i64,
    #[serde(default, alias = "throughputLimitUnitsPerEpoch")]
    pub(crate) throughput_limit_units_per_epoch: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ModuleVisualEntity {
    pub(crate) id: String,
    #[serde(default)]
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) factory_kind: Option<String>,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) module_id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) kind: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) label: Option<String>,
    pub(crate) pos: Position,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct VisualHotspot {
    pub(crate) id: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) label: String,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) kind: String,
    pub(crate) pos: Position,
    pub(crate) emphasis: Option<f64>,
    pub(crate) size_hint_px: Option<f64>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Selection {
    pub(crate) kind: String,
    pub(crate) id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ReceiptTarget {
    pub(crate) agent_id: String,
    pub(crate) state: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ActiveIntentTarget {
    pub(crate) agent_id: String,
    pub(crate) status: String,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct RecommendedTarget {
    pub(crate) agent_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FocusTarget {
    pub(crate) kind: String,
    pub(crate) id: String,
}

pub(crate) fn default_render_locale() -> String {
    "en".to_string()
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct WorldBounds {
    pub(crate) width_cm: f64,
    pub(crate) depth_cm: f64,
    #[allow(dead_code)] // keep(dead_code): Viewer JS bridge wire field.
    pub(crate) height_cm: f64,
}
