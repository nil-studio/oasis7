//! Deterministic asteroid `FragmentMaterialKind` yield/radiation-decay lookup,
//! spatially anchored `CrisisInstanceV2` with `lead_ticks` zero-loss forecast,
//! and bounded site/`micro_depot` `EscrowBeaconSlot` single-fill CAS contracts
//! (`§6.11` `#m4-spatial-hazard-and-escrow-beacon`, `§7.9.4`).
// dark: #9840

use std::collections::BTreeMap;

use oasis7_domain_types::ledger::MaterialLedgerId;
use oasis7_domain_types::world_geometry::ChunkCoord;
use serde::{Deserialize, Serialize};

use crate::world_action::Action;

pub const M4_SPATIAL_BEACON_STATE_KEY: &str = "m4.spatial_hazard_escrow_beacon.v1";

pub const BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1: &str = "m4.site_escrow_beacon.v1";

pub const ESCROW_BEACON_ELECTRICITY_CUSTODY_AGENT_ID: &str = "__m4_escrow_beacon_custody__";

pub const ESCROW_BEACON_MATERIAL_CUSTODY_PREFIX: &str = "__m4_escrow_beacon_mat__:";

pub const ESCROW_BEACON_OC_CUSTODY_PREFIX: &str = "__m4_escrow_beacon_oc__:";

pub const MAX_ACTIVE_ESCROW_BEACONS_PER_SITE: usize = 4;

pub const DEFAULT_CRISIS_MIN_LEAD_TICKS: u64 = 4;

pub const DEFAULT_BASE_CRISIS_OBSERVATION_RADIUS_CHUNKS: i32 = 1;

pub const BASE_PERIODIC_DECAY_PPM_UNIT: i64 = 1_000;

pub const FRAGMENT_MATERIAL_TABLE_MANIFEST_VERSION: u32 = 1;

pub const ACTION_POST_SITE_BEACON: &str = "post_site_beacon";
pub const ACTION_FULFILL_SITE_BEACON: &str = "fulfill_site_beacon";
pub const ACTION_CANCEL_SITE_BEACON: &str = "cancel_site_beacon";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FragmentMaterialKind {
    Silicate,
    Metal,
    Ice,
    Carbon,
    Composite,
}

impl FragmentMaterialKind {
    pub const ALL: [Self; 5] = [
        Self::Silicate,
        Self::Metal,
        Self::Ice,
        Self::Carbon,
        Self::Composite,
    ];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Silicate => "silicate",
            Self::Metal => "metal",
            Self::Ice => "ice",
            Self::Carbon => "carbon",
            Self::Composite => "composite",
        }
    }

    pub fn from_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "silicate" => Some(Self::Silicate),
            "metal" => Some(Self::Metal),
            "ice" => Some(Self::Ice),
            "carbon" => Some(Self::Carbon),
            "composite" => Some(Self::Composite),
            _ => None,
        }
    }

    pub const fn default_sampling_weight_pct(self) -> u32 {
        match self {
            Self::Silicate => 52,
            Self::Metal => 8,
            Self::Ice => 18,
            Self::Carbon => 18,
            Self::Composite => 4,
        }
    }

    pub const fn ambient_decay_multiplier_m(self) -> u32 {
        match self {
            Self::Silicate => 1,
            Self::Metal => 3,
            Self::Ice => 1,
            Self::Carbon => 2,
            Self::Composite => 2,
        }
    }

    pub const fn periodic_ambient_decay_ppm(self) -> i64 {
        BASE_PERIODIC_DECAY_PPM_UNIT.saturating_mul(self.ambient_decay_multiplier_m() as i64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FragmentMaterialIndustrialProfileV1 {
    pub manifest_version: u32,
    pub material: FragmentMaterialKind,
    pub ambient_decay_multiplier_m: u32,
    pub base_periodic_decay_ppm: i64,
    pub ore_yield_bps_by_kind: BTreeMap<String, u32>,
}

pub fn canonical_extraction_yield_key(kind_or_recipe: &str) -> &str {
    match kind_or_recipe.trim() {
        "iron_ore" | "fragment_iron_vein" | "recipe.miner.extract_iron_ore" => "iron_ore",
        "copper_ore" | "fragment_copper_vein" | "recipe.miner.extract_copper_ore" => "copper_ore",
        "silicate_ore" | "fragment_silicate_vein" | "recipe.miner.extract_silicate_ore" => {
            "silicate_ore"
        }
        "carbon_fuel" | "fragment_carbon_vein" | "recipe.miner.extract_carbon_fuel" => {
            "carbon_fuel"
        }
        "water_ice_fuel" | "ice_fuel" | "coolant_precursor" => "water_ice_fuel",
        "resin_precursor" | "polymer_resin" | "organic_precursor" => "resin_precursor",
        other => other,
    }
}

pub fn ore_yield_bps_for_fragment_material(
    material: FragmentMaterialKind,
    kind_or_recipe: &str,
) -> u32 {
    let key = canonical_extraction_yield_key(kind_or_recipe);
    match (material, key) {
        // Metal: highest iron & copper ore yield, elevated radiation wear M = 3
        (FragmentMaterialKind::Metal, "iron_ore") => 15_000,
        (FragmentMaterialKind::Metal, "copper_ore") => 14_000,
        (FragmentMaterialKind::Metal, "silicate_ore") => 6_000,
        (FragmentMaterialKind::Metal, "carbon_fuel") => 4_000,
        (FragmentMaterialKind::Metal, "water_ice_fuel") => 2_500,
        (FragmentMaterialKind::Metal, "resin_precursor") => 3_000,

        // Silicate: lowest wear M = 1, silicate-rich but low-grade metal/fuel veins
        (FragmentMaterialKind::Silicate, "iron_ore") => 7_000,
        (FragmentMaterialKind::Silicate, "copper_ore") => 6_500,
        (FragmentMaterialKind::Silicate, "silicate_ore") => 12_500,
        (FragmentMaterialKind::Silicate, "carbon_fuel") => 4_000,
        (FragmentMaterialKind::Silicate, "water_ice_fuel") => 4_500,
        (FragmentMaterialKind::Silicate, "resin_precursor") => 3_500,

        // Ice: volatile fuel & coolant precursor rich, low wear M = 1
        (FragmentMaterialKind::Ice, "iron_ore") => 4_500,
        (FragmentMaterialKind::Ice, "copper_ore") => 4_000,
        (FragmentMaterialKind::Ice, "silicate_ore") => 5_500,
        (FragmentMaterialKind::Ice, "carbon_fuel") => 12_500,
        (FragmentMaterialKind::Ice, "water_ice_fuel") => 15_000,
        (FragmentMaterialKind::Ice, "resin_precursor") => 9_500,

        // Carbon: highest carbon fuel & resin precursor yield, moderate wear M = 2
        (FragmentMaterialKind::Carbon, "iron_ore") => 5_500,
        (FragmentMaterialKind::Carbon, "copper_ore") => 5_500,
        (FragmentMaterialKind::Carbon, "silicate_ore") => 6_000,
        (FragmentMaterialKind::Carbon, "carbon_fuel") => 15_000,
        (FragmentMaterialKind::Carbon, "water_ice_fuel") => 10_500,
        (FragmentMaterialKind::Carbon, "resin_precursor") => 14_500,

        // Composite: balanced multi-precursor & medium-high metal/resin yields, M = 2
        (FragmentMaterialKind::Composite, "iron_ore") => 11_500,
        (FragmentMaterialKind::Composite, "copper_ore") => 11_000,
        (FragmentMaterialKind::Composite, "silicate_ore") => 10_000,
        (FragmentMaterialKind::Composite, "carbon_fuel") => 11_000,
        (FragmentMaterialKind::Composite, "water_ice_fuel") => 9_000,
        (FragmentMaterialKind::Composite, "resin_precursor") => 12_000,

        (_, _) => 10_000,
    }
}

pub fn fragment_material_industrial_profile(
    material: FragmentMaterialKind,
) -> FragmentMaterialIndustrialProfileV1 {
    let kinds = [
        "iron_ore",
        "copper_ore",
        "silicate_ore",
        "carbon_fuel",
        "water_ice_fuel",
        "resin_precursor",
    ];
    let ore_yield_bps_by_kind = kinds
        .into_iter()
        .map(|kind| {
            (
                kind.to_string(),
                ore_yield_bps_for_fragment_material(material, kind),
            )
        })
        .collect();
    FragmentMaterialIndustrialProfileV1 {
        manifest_version: FRAGMENT_MATERIAL_TABLE_MANIFEST_VERSION,
        material,
        ambient_decay_multiplier_m: material.ambient_decay_multiplier_m(),
        base_periodic_decay_ppm: material.periodic_ambient_decay_ppm(),
        ore_yield_bps_by_kind,
    }
}

pub fn scale_mining_yield_amount(base_amount: i64, yield_bps: u32) -> i64 {
    if base_amount <= 0 || yield_bps == 0 {
        return 0;
    }
    let scaled = (base_amount as i128)
        .saturating_mul(yield_bps as i128)
        .saturating_add(5_000)
        / 10_000;
    scaled.clamp(1, i64::MAX as i128) as i64
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteFragmentEnvironmentBindingV1 {
    pub site_id: String,
    pub location_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment_id: Option<String>,
    pub material: FragmentMaterialKind,
    pub chunk_coord: ChunkCoord,
    #[serde(default)]
    pub is_micro_depot: bool,
    pub manifest_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "anchor_kind", content = "target", rename_all = "snake_case")]
pub enum SpatialCrisisAnchor {
    Chunk(ChunkCoord),
    LogisticsEdge(String),
}

impl SpatialCrisisAnchor {
    pub fn canonical_label(&self) -> String {
        match self {
            Self::Chunk(c) => format!("chunk:{}:{}:{}", c.x, c.y, c.z),
            Self::LogisticsEdge(edge_id) => format!("edge:{edge_id}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrisisRuleModifier {
    pub route_loss_multiplier_bps: u32,
    pub route_loss_surcharge_bps_per_km: u32,
    pub power_attenuation_bps: u32,
    pub ambient_wear_multiplier_bps: u32,
}

impl Default for CrisisRuleModifier {
    fn default() -> Self {
        Self::identity()
    }
}

impl CrisisRuleModifier {
    pub const fn identity() -> Self {
        Self {
            route_loss_multiplier_bps: 10_000,
            route_loss_surcharge_bps_per_km: 0,
            power_attenuation_bps: 0,
            ambient_wear_multiplier_bps: 10_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpatialCrisisStatusV2 {
    PendingForecast,
    #[default]
    Forecast,
    Active,
    Resolved,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrisisInstanceV2 {
    pub crisis_id: String,
    pub kind: String,
    pub severity: u32,
    pub anchor: SpatialCrisisAnchor,
    pub forecast_tick: u64,
    pub min_lead_ticks: u64,
    pub active_from_tick: u64,
    pub active_until_tick: u64,
    pub modifier: CrisisRuleModifier,
    pub status: SpatialCrisisStatusV2,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at_tick: Option<u64>,
}

impl CrisisInstanceV2 {
    #[expect(
        clippy::too_many_arguments,
        reason = "CrisisInstanceV2 constructor validates the complete temporal and spatial contract atomically."
    )]
    pub fn new_checked(
        crisis_id: impl Into<String>,
        kind: impl Into<String>,
        severity: u32,
        anchor: SpatialCrisisAnchor,
        forecast_tick: u64,
        min_lead_ticks: u64,
        active_from_tick: u64,
        active_until_tick: u64,
        modifier: CrisisRuleModifier,
        current_tick: u64,
    ) -> Result<Self, String> {
        let crisis_id = crisis_id.into();
        let kind = kind.into();
        if crisis_id.trim().is_empty() || kind.trim().is_empty() {
            return Err("crisis_id and kind must be non-empty".into());
        }
        if let SpatialCrisisAnchor::LogisticsEdge(edge_id) = &anchor
            && edge_id.trim().is_empty()
        {
            return Err("logistics_edge crisis anchor edge_id cannot be empty".into());
        }
        let effective_min_lead = min_lead_ticks.max(1);
        let earliest_active = forecast_tick
            .checked_add(effective_min_lead)
            .ok_or_else(|| "crisis forecast_tick + min_lead_ticks overflow".to_string())?;
        if active_from_tick < earliest_active {
            return Err(format!(
                "crisis active_from_tick ({active_from_tick}) must be >= forecast_tick ({forecast_tick}) + min_lead_ticks ({effective_min_lead})"
            ));
        }
        if active_until_tick <= active_from_tick {
            return Err(format!(
                "crisis active_until_tick ({active_until_tick}) must be > active_from_tick ({active_from_tick})"
            ));
        }
        if modifier.power_attenuation_bps > 10_000 {
            return Err("crisis power_attenuation_bps cannot exceed 10_000".into());
        }
        let mut instance = Self {
            crisis_id,
            kind,
            severity: severity.max(1),
            anchor,
            forecast_tick,
            min_lead_ticks: effective_min_lead,
            active_from_tick,
            active_until_tick,
            modifier,
            status: SpatialCrisisStatusV2::Forecast,
            resolved_by_agent_id: None,
            resolved_at_tick: None,
        };
        instance.status = instance.phase_at_tick(current_tick);
        Ok(instance)
    }

    pub const fn phase_at_tick(&self, now: u64) -> SpatialCrisisStatusV2 {
        if matches!(self.status, SpatialCrisisStatusV2::Resolved) {
            return SpatialCrisisStatusV2::Resolved;
        }
        if now < self.forecast_tick {
            SpatialCrisisStatusV2::PendingForecast
        } else if now < self.active_from_tick {
            SpatialCrisisStatusV2::Forecast
        } else if now < self.active_until_tick {
            SpatialCrisisStatusV2::Active
        } else {
            SpatialCrisisStatusV2::Expired
        }
    }

    pub const fn effective_modifier_at_tick(&self, now: u64) -> CrisisRuleModifier {
        match self.phase_at_tick(now) {
            SpatialCrisisStatusV2::Active => self.modifier,
            SpatialCrisisStatusV2::PendingForecast
            | SpatialCrisisStatusV2::Forecast
            | SpatialCrisisStatusV2::Resolved
            | SpatialCrisisStatusV2::Expired => CrisisRuleModifier::identity(),
        }
    }

    pub const fn remaining_lead_ticks(&self, now: u64) -> u64 {
        match self.phase_at_tick(now) {
            SpatialCrisisStatusV2::PendingForecast | SpatialCrisisStatusV2::Forecast => {
                self.active_from_tick.saturating_sub(now)
            }
            SpatialCrisisStatusV2::Active
            | SpatialCrisisStatusV2::Resolved
            | SpatialCrisisStatusV2::Expired => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrisisForecastVisibilitySource {
    BaseObservationRadius,
    MountedSensorPack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalStopLossPreflightV1 {
    pub hardware_parts_available: i64,
    pub hardware_parts_recommended: i64,
    pub owner_electricity_available: i64,
    pub safety_electricity_recommended: i64,
    pub covers_impact_window: bool,
    pub recommended_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpatialCrisisForecastProjectionV1 {
    pub crisis_id: String,
    pub kind: String,
    pub severity: u32,
    pub anchor: SpatialCrisisAnchor,
    pub phase: SpatialCrisisStatusV2,
    pub forecast_tick: u64,
    pub active_from_tick: u64,
    pub active_until_tick: u64,
    pub remaining_lead_ticks: u64,
    pub expected_active_duration_ticks: u64,
    pub future_or_active_modifier: CrisisRuleModifier,
    pub current_tick_inflicts_loss: bool,
    pub visibility_source: CrisisForecastVisibilitySource,
    pub local_stop_loss_preflight: LocalStopLossPreflightV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscrowBeaconSide {
    SellMaterial,
    BuyMaterial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EscrowSettlementCurrency {
    #[default]
    Electricity,
    MainTokenOc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EscrowBeaconStatus {
    #[default]
    Active,
    Closed,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscrowBeaconSlot {
    pub beacon_id: String,
    pub site_id: String,
    pub location_id: String,
    #[serde(default)]
    pub is_micro_depot: bool,
    pub maker_owner_id: String,
    pub maker_material_ledger: MaterialLedgerId,
    pub side: EscrowBeaconSide,
    pub material_kind: String,
    pub initial_qty: i64,
    pub remaining_qty: i64,
    #[serde(default)]
    pub settlement_currency: EscrowSettlementCurrency,
    pub unit_price_electricity_or_oc: i64,
    pub locked_escrow_balance: i64,
    pub created_at_tick: u64,
    pub expires_at_tick: u64,
    pub revision: u64,
    pub status: EscrowBeaconStatus,
}

impl EscrowBeaconSlot {
    pub const fn is_active(&self) -> bool {
        matches!(self.status, EscrowBeaconStatus::Active) && self.remaining_qty > 0
    }

    pub fn material_custody_ledger(&self) -> MaterialLedgerId {
        escrow_beacon_material_custody_ledger(&self.site_id, &self.beacon_id)
    }

    pub fn oc_custody_account_id(&self) -> String {
        escrow_beacon_oc_custody_account(&self.site_id, &self.beacon_id)
    }
}

pub fn escrow_beacon_material_custody_ledger(site_id: &str, beacon_id: &str) -> MaterialLedgerId {
    MaterialLedgerId::site(format!(
        "{ESCROW_BEACON_MATERIAL_CUSTODY_PREFIX}{site_id}:{beacon_id}"
    ))
}

pub fn escrow_beacon_oc_custody_account(site_id: &str, beacon_id: &str) -> String {
    format!("{ESCROW_BEACON_OC_CUSTODY_PREFIX}{site_id}:{beacon_id}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SiteBeaconCommandV1 {
    PostSiteBeacon {
        request_id: String,
        beacon_id: String,
        site_id: String,
        maker_material_ledger: MaterialLedgerId,
        side: EscrowBeaconSide,
        material_kind: String,
        qty: i64,
        #[serde(default)]
        settlement_currency: EscrowSettlementCurrency,
        unit_price_electricity_or_oc: i64,
        expires_at_tick: u64,
    },
    FulfillSiteBeacon {
        request_id: String,
        site_id: String,
        beacon_id: String,
        taker_material_ledger: MaterialLedgerId,
        expected_revision: u64,
        fill_qty: i64,
    },
    CancelSiteBeacon {
        request_id: String,
        site_id: String,
        beacon_id: String,
        expected_revision: u64,
    },
}

pub fn encode_site_beacon_body_action(agent_id: &str, command: &SiteBeaconCommandV1) -> Action {
    Action::BodyAction {
        agent_id: agent_id.to_string(),
        kind: BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1.to_string(),
        payload: serde_json::to_value(command).expect("serializable SiteBeaconCommandV1"),
    }
}

pub fn decode_site_beacon_body_action(
    action: &Action,
) -> Option<(&str, Result<SiteBeaconCommandV1, String>)> {
    let Action::BodyAction {
        agent_id,
        kind,
        payload,
    } = action
    else {
        return None;
    };
    if kind != BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1 {
        return None;
    }
    let parsed = serde_json::from_value::<SiteBeaconCommandV1>(payload.clone())
        .map_err(|err| format!("invalid SiteBeaconCommandV1 payload: {err}"));
    Some((agent_id.as_str(), parsed))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteBeaconPostedReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub beacon_id: String,
    pub site_id: String,
    pub location_id: String,
    pub maker_owner_id: String,
    pub maker_material_ledger: MaterialLedgerId,
    pub side: EscrowBeaconSide,
    pub material_kind: String,
    pub posted_qty: i64,
    pub settlement_currency: EscrowSettlementCurrency,
    pub unit_price_electricity_or_oc: i64,
    pub locked_escrow_balance: i64,
    pub expires_at_tick: u64,
    pub revision: u64,
    pub posted_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteBeaconFulfilledReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub beacon_id: String,
    pub site_id: String,
    pub location_id: String,
    pub maker_owner_id: String,
    pub taker_agent_id: String,
    pub side: EscrowBeaconSide,
    pub material_kind: String,
    pub filled_qty: i64,
    pub settlement_currency: EscrowSettlementCurrency,
    pub unit_price_electricity_or_oc: i64,
    pub total_payment_settled: i64,
    pub previous_revision: u64,
    pub new_revision: u64,
    pub remaining_qty_after: i64,
    pub locked_escrow_balance_after: i64,
    pub slot_status_after: EscrowBeaconStatus,
    pub conflict_exposure_enrolled: bool,
    pub fulfilled_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteBeaconReleasedReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub beacon_id: String,
    pub site_id: String,
    pub maker_owner_id: String,
    pub side: EscrowBeaconSide,
    pub material_kind: String,
    pub settlement_currency: EscrowSettlementCurrency,
    pub released_escrow_balance: i64,
    pub previous_revision: u64,
    pub new_revision: u64,
    pub terminal_status: EscrowBeaconStatus,
    pub released_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadableSiteBeaconProjectionV1 {
    pub beacon_id: String,
    pub site_id: String,
    pub location_id: String,
    pub is_micro_depot: bool,
    pub maker_owner_id: String,
    pub side: EscrowBeaconSide,
    pub material_kind: String,
    pub remaining_qty: i64,
    pub settlement_currency: EscrowSettlementCurrency,
    pub unit_price_electricity_or_oc: i64,
    pub expires_at_tick: u64,
    pub revision: u64,
    pub observer_colocated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountedSensorCapabilityRecordV1 {
    pub slot_id: String,
    pub owner_agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    pub active: bool,
    pub commissioned_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SpatialBeaconRegistryV1 {
    #[serde(default)]
    pub site_environments: BTreeMap<String, SiteFragmentEnvironmentBindingV1>,
    #[serde(default)]
    pub spatial_crises_v2: BTreeMap<String, CrisisInstanceV2>,
    #[serde(default)]
    pub mounted_sensor_packs: BTreeMap<String, MountedSensorCapabilityRecordV1>,
    #[serde(default)]
    pub beacons_by_id: BTreeMap<String, EscrowBeaconSlot>,
    #[serde(default)]
    pub post_receipts_by_request: BTreeMap<String, SiteBeaconPostedReceiptV1>,
    #[serde(default)]
    pub fulfill_receipts_by_request: BTreeMap<String, SiteBeaconFulfilledReceiptV1>,
    #[serde(default)]
    pub release_receipts_by_request: BTreeMap<String, SiteBeaconReleasedReceiptV1>,
    #[serde(default)]
    pub oc_transfer_nonce_cursor: u64,
}

impl SpatialBeaconRegistryV1 {
    pub fn encode_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serializable SpatialBeaconRegistryV1")
    }

    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_slice(bytes)
            .or_else(|_| serde_cbor::from_slice(bytes))
            .map_err(|err| format!("corrupt SpatialBeaconRegistryV1: {err}"))
    }
}
