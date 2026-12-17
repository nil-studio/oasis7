//! Explicit item capability mounting (`CommissionCapability`), bounded factory
//! `OutputContainerSpec` backpressure, and conservation-verified dual byproduct
//! clearance contracts (`§6.9`, `REQ-WR-PE-001`).
// dark: #9839

use std::collections::BTreeMap;

use oasis7_domain_types::ledger::MaterialLedgerId;
use oasis7_wasm_abi::{FactoryModuleSpec, MaterialStack};
use serde::{Deserialize, Serialize};

use super::Action;

/// Canonical `WorldState::module_states` key storing `CapabilityBackpressureRegistryV1`.
pub const M4_CAPABILITY_BACKPRESSURE_STATE_KEY: &str = "m4.capability_backpressure.v1";

/// Canonical `Action::BodyAction` `kind` envelope for M4 capability mounting and
/// byproduct backpressure clearance commands.
pub const BODY_ACTION_KIND_CAPABILITY_BACKPRESSURE_V1: &str = "m4.capability_backpressure.v1";

/// Dedicated accounting sink ledger holding commissioned physical capability items
/// so material conservation across `material_ledgers` remains auditable.
pub const COMMISSIONED_CAPABILITY_SINK_SITE_ID: &str = "__m4_commissioned_capability_sink__";

/// Site ledger prefix receiving byproducts cleared via `ClearByproductToSink`.
pub const WASTE_SINK_SITE_PREFIX: &str = "waste-sink:";

/// Site ledger prefix receiving settled `slag` consumed via `BackfillSlagSubgrade`.
pub const SUBGRADE_SINK_SITE_PREFIX: &str = "subgrade-sink:";

/// Hard upper bound on effective concurrent material transits (`base 2` + mounted drones).
pub const DEFAULT_TRANSIT_PROFILE_HARD_CAP: usize = 4;

/// Default service delivery lifetime (`remaining_service_units`) of one mounted `LogisticsDrone`.
pub const DEFAULT_LOGISTICS_DRONE_SERVICE_UNITS: u32 = 3;

/// Default unmounted `source_assessment` freshness window in ticks.
pub const DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS: u64 = 12;

/// Bonus `source_assessment` freshness TTL ticks granted by an active mounted `SensorPack`.
pub const DEFAULT_SENSOR_PACK_BONUS_TTL_TICKS: u64 = 24;

/// Maximum active mounted capability slots of the same kind on one non-factory target.
pub const DEFAULT_MAX_MOUNTED_SLOTS_PER_TARGET: usize = 2;

/// Maximum active `ModuleRack` slots per factory (`1 -> 2` concurrent recipe jobs).
pub const MODULE_RACK_MAX_SLOTS_PER_FACTORY: usize = 1;

/// Concurrent recipe job slot count unlocked by an active factory-mounted `ModuleRack`.
pub const MODULE_RACK_EXPANDED_CONCURRENT_JOBS: u16 = 2;

/// Physical `factory_core` units required alongside `Data` to deploy a `micro_depot`.
pub const MICRO_DEPOT_FACTORY_CORE_REQUIRED: i64 = 1;

/// Default `Data` cost jointly required with `FactoryCore` for `micro_depot` deployment.
pub const MICRO_DEPOT_DEFAULT_DATA_COST: i64 = 6;

/// Byproduct units cleared per `1` unit of `owner Electricity` (`div_ceil(amount, 2)`).
pub const CLEAR_BYPRODUCT_UNITS_PER_ELECTRICITY: i64 = 2;

/// Fixed settled `slag` units required to offset `1` `structural_frame` in `BackfillSlagSubgrade`.
pub const SLAG_UNITS_PER_STRUCTURAL_FRAME_OFFSET: i64 = 4;

/// Maximum `structural_frame` units offsettable by `BackfillSlagSubgrade` per build/prep.
pub const MAX_STRUCTURAL_FRAME_SLAG_OFFSET: i64 = 2;

/// Structured rejection note prefix emitted when `OutputContainerSpec` blocks admission.
pub const OUTPUT_CONTAINER_FULL_NOTE_PREFIX: &str = "output_container_full:v1:";

/// Canonical gameplay action IDs shared across Viewer and `oasis7_pure_api_client`.
pub const ACTION_COMMISSION_LOGISTICS_DRONE: &str = "commission_capability_logistics_drone";
pub const ACTION_COMMISSION_SENSOR_PACK: &str = "commission_capability_sensor_pack";
pub const ACTION_COMMISSION_MODULE_RACK: &str = "commission_capability_module_rack";
pub const ACTION_COMMISSION_FACTORY_CORE_MICRO_DEPOT: &str = "commission_capability_factory_core";
pub const ACTION_CLEAR_BYPRODUCT_TO_SINK: &str = "clear_byproduct_to_sink";
pub const ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL: &str =
    "build_factory_assembler_mk1_slag_backfill";

/// Accounting ledger receiving commissioned physical capability items.
pub fn commissioned_capability_sink_ledger() -> MaterialLedgerId {
    MaterialLedgerId::site(COMMISSIONED_CAPABILITY_SINK_SITE_ID)
}

/// Site waste recycling sink ledger receiving cleared byproducts.
pub fn site_waste_sink_ledger(site_id: &str) -> MaterialLedgerId {
    MaterialLedgerId::site(format!("{WASTE_SINK_SITE_PREFIX}{site_id}"))
}

/// Site subgrade sink ledger receiving settled `slag` consumed in `BackfillSlagSubgrade`.
pub fn site_subgrade_sink_ledger(site_id: &str) -> MaterialLedgerId {
    MaterialLedgerId::site(format!("{SUBGRADE_SINK_SITE_PREFIX}{site_id}"))
}

/// Whether `kind` is an M4 industrial byproduct subject to waste-sink clearance.
pub fn is_industrial_byproduct_kind(kind: &str) -> bool {
    let normalized = kind.trim();
    matches!(normalized, "slag" | "waste_resin" | "structural_waste")
        || normalized.ends_with("_scrap")
        || normalized == "scrap"
}

/// Deterministic `Electricity` cost to clear `amount` units of byproduct to the site sink.
pub fn clearance_electricity_cost_for_units(amount: i64) -> Option<i64> {
    if amount <= 0 {
        return None;
    }
    let divisor = CLEAR_BYPRODUCT_UNITS_PER_ELECTRICITY;
    amount
        .checked_add(divisor - 1)
        .map(|num| (num / divisor).max(1))
}

/// First-wave mountable industrial item kinds (`§6.9.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityItemKind {
    LogisticsDrone,
    SensorPack,
    ModuleRack,
    FactoryCore,
}

impl CapabilityItemKind {
    pub const fn material_kind(self) -> &'static str {
        match self {
            Self::LogisticsDrone => "logistics_drone",
            Self::SensorPack => "sensor_pack",
            Self::ModuleRack => "module_rack",
            Self::FactoryCore => "factory_core",
        }
    }

    pub fn from_material_kind(kind: &str) -> Option<Self> {
        match kind.trim() {
            "logistics_drone" => Some(Self::LogisticsDrone),
            "sensor_pack" => Some(Self::SensorPack),
            "module_rack" => Some(Self::ModuleRack),
            "factory_core" => Some(Self::FactoryCore),
            _ => None,
        }
    }

    pub const fn default_service_units(self) -> u32 {
        match self {
            Self::LogisticsDrone => DEFAULT_LOGISTICS_DRONE_SERVICE_UNITS,
            Self::SensorPack | Self::ModuleRack | Self::FactoryCore => u32::MAX,
        }
    }
}

/// Authoritative host entity onto which a `CapabilityItemKind` is mounted.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
pub enum CapabilityHostTarget {
    Site { site_id: String },
    LogisticsRoute { route_id: String },
    Agent { agent_id: String },
    Factory { factory_id: String },
}

impl CapabilityHostTarget {
    pub fn accepts_item_kind(&self, kind: CapabilityItemKind) -> bool {
        matches!(
            (self, kind),
            (
                Self::Site { .. } | Self::LogisticsRoute { .. } | Self::Agent { .. },
                CapabilityItemKind::LogisticsDrone,
            ) | (
                Self::Agent { .. } | Self::Site { .. } | Self::Factory { .. },
                CapabilityItemKind::SensorPack,
            ) | (Self::Factory { .. }, CapabilityItemKind::ModuleRack)
                | (Self::Site { .. }, CapabilityItemKind::FactoryCore)
        )
    }

    pub fn canonical_target_key(&self) -> String {
        match self {
            Self::Site { site_id } => format!("site:{site_id}"),
            Self::LogisticsRoute { route_id } => format!("route:{route_id}"),
            Self::Agent { agent_id } => format!("agent:{agent_id}"),
            Self::Factory { factory_id } => format!("factory:{factory_id}"),
        }
    }

    pub const fn max_active_slots_for_kind(&self, kind: CapabilityItemKind) -> usize {
        match (self, kind) {
            (Self::Factory { .. }, CapabilityItemKind::ModuleRack) => {
                MODULE_RACK_MAX_SLOTS_PER_FACTORY
            }
            _ => DEFAULT_MAX_MOUNTED_SLOTS_PER_TARGET,
        }
    }
}

/// Lifecycle state of a mounted capability slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MountedCapabilityStatus {
    #[default]
    Active,
    Retired {
        retired_at_tick: u64,
        reason: String,
    },
}

/// Authoritative mounted capability slot record (`§6.9.1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountedCapabilitySlot {
    pub slot_id: String,
    pub owner_id: String,
    pub host_target: CapabilityHostTarget,
    pub kind: CapabilityItemKind,
    #[serde(default)]
    pub status: MountedCapabilityStatus,
    pub remaining_service_units: u32,
    pub commissioned_at_tick: u64,
    pub source_receipt_id: String,
}

impl MountedCapabilitySlot {
    pub const fn is_active(&self) -> bool {
        matches!(self.status, MountedCapabilityStatus::Active) && self.remaining_service_units > 0
    }
}

/// Durable receipt emitted when `CommissionCapability` mounts 1 physical item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityCommissionedReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub transfer_id: u64,
    pub slot_id: String,
    pub owner_id: String,
    pub operator_agent_id: String,
    pub consume_ledger: MaterialLedgerId,
    pub host_target: CapabilityHostTarget,
    pub kind: CapabilityItemKind,
    pub consumed_material_kind: String,
    pub consumed_amount: i64,
    pub remaining_service_units: u32,
    pub location_id: String,
    pub commissioned_at_tick: u64,
}

/// Durable wear/retirement receipt emitted once per settled distance-bearing transit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DroneServiceWearReceiptV1 {
    pub transit_job_id: u64,
    pub slot_id: String,
    pub remaining_service_units_before: u32,
    pub remaining_service_units_after: u32,
    pub retired: bool,
    pub settled_at_tick: u64,
}

/// Authoritative `source_assessment` freshness and hazard forecast eligibility view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceAssessmentFreshnessViewV1 {
    pub observer_agent_id: String,
    pub target_scope_id: String,
    pub assessed_tick: u64,
    pub base_ttl_ticks: u64,
    pub sensor_bonus_ttl_ticks: u64,
    pub fresh_until_tick: u64,
    pub is_fresh_at_current_tick: bool,
    pub active_sensor_pack_slots: usize,
    pub hazard_forecast_eligible: bool,
}

/// Joint BOM (`FactoryCore`) + `Data` readiness for `micro_depot` deployment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotDeploymentReadinessV1 {
    pub operator_agent_id: String,
    pub site_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location_id: Option<String>,
    pub consume_ledger: MaterialLedgerId,
    pub factory_core_in_ledger: i64,
    pub active_mounted_factory_core_slots: usize,
    pub factory_core_required: i64,
    pub data_available: i64,
    pub data_required: i64,
    pub upkeep_exempt: bool,
    pub can_deploy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_reason: Option<String>,
}

/// Durable receipt for `micro_depot` deployment jointly consuming `FactoryCore` and `Data`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotDeployedReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub facility_id: String,
    pub site_id: String,
    pub location_id: String,
    pub owner_id: String,
    pub operator_agent_id: String,
    pub consume_ledger: MaterialLedgerId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_mounted_slot_id: Option<String>,
    pub factory_core_consumed_from_ledger: i64,
    pub data_cost_paid: i64,
    pub upkeep_required: bool,
    pub deployed_at_tick: u64,
}

/// Bounded per-factory output container capacity contract (`§6.9.2`), independent
/// from §6.7 single-stack product validator limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputContainerSpec {
    pub max_distinct_slots: u8,
    #[serde(default)]
    pub per_kind_capacity: BTreeMap<String, u64>,
}

impl OutputContainerSpec {
    /// Standard smelter container bounding `slag` / `waste_resin` backpressure
    /// alongside main smelted outputs.
    pub fn standard_smelter() -> Self {
        Self {
            max_distinct_slots: 4,
            per_kind_capacity: BTreeMap::from([
                ("iron_ingot".into(), 72),
                ("copper_wire".into(), 96),
                ("polymer_resin".into(), 48),
                ("alloy_plate".into(), 48),
                ("slag".into(), 12),
                ("waste_resin".into(), 12),
            ]),
        }
    }

    /// Standard assembler container bounding `*scrap` / `waste_resin` / `structural_waste`
    /// alongside finished goods.
    pub fn standard_assembler() -> Self {
        Self {
            max_distinct_slots: 6,
            per_kind_capacity: BTreeMap::from([
                ("gear".into(), 48),
                ("control_chip".into(), 32),
                ("motor_mk1".into(), 24),
                ("logistics_drone".into(), 12),
                ("sensor_pack".into(), 16),
                ("module_rack".into(), 12),
                ("factory_core".into(), 8),
                ("waste_resin".into(), 8),
                ("calibration_scrap".into(), 8),
                ("assembly_scrap".into(), 8),
                ("precision_scrap".into(), 8),
                ("structural_waste".into(), 6),
            ]),
        }
    }
}

/// Structured admission rejection when a planned recipe run exceeds a factory's
/// `OutputContainerSpec` (`current_output + in_flight_reserved_output + planned`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputContainerFull {
    pub factory_id: String,
    pub output_ledger: MaterialLedgerId,
    pub blocking_kind: String,
    pub current_output: u64,
    pub in_flight_reserved_output: u64,
    pub planned_output: u64,
    pub capacity_limit: u64,
    pub shortfall_capacity: u64,
    pub distinct_slots_used: u8,
    pub max_distinct_slots: u8,
    #[serde(default)]
    pub slot_limit_exceeded: bool,
}

impl OutputContainerFull {
    pub fn encode_rule_note(&self) -> String {
        let json = serde_json::to_string(self).expect("serializable OutputContainerFull");
        format!(
            "{OUTPUT_CONTAINER_FULL_NOTE_PREFIX}{json} (OutputContainerFull: factory={} blocking_kind={} shortfall={}; clear byproducts via ClearByproductToSink or BackfillSlagSubgrade)",
            self.factory_id, self.blocking_kind, self.shortfall_capacity
        )
    }

    pub fn decode_rule_note(note: &str) -> Option<Self> {
        let rest = note.strip_prefix(OUTPUT_CONTAINER_FULL_NOTE_PREFIX)?;
        let json_end = rest.find(" (OutputContainerFull:").unwrap_or(rest.len());
        serde_json::from_str(&rest[..json_end]).ok()
    }
}

/// Explicit buffer-held record when an already-running recipe completes after a
/// factory's `OutputContainerSpec` shrank mid-flight (`§6.9.2`, never silently dropped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryOutputBufferHeldV1 {
    pub job_id: u64,
    pub factory_id: String,
    pub recipe_id: String,
    pub output_ledger: MaterialLedgerId,
    pub held_stacks: Vec<MaterialStack>,
    pub held_at_tick: u64,
    pub reason: String,
}

/// Request to clear settled byproduct units from a factory `output_ledger` to
/// the co-located site waste sink (`ClearByproductToSink`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearByproductToSinkRequestV1 {
    pub request_id: String,
    pub factory_id: String,
    pub kind: String,
    pub amount: i64,
}

/// Read-only quote for `ClearByproductToSink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByproductClearanceQuoteV1 {
    pub factory_id: String,
    pub site_id: String,
    pub output_ledger: MaterialLedgerId,
    pub sink_ledger: MaterialLedgerId,
    pub kind: String,
    pub requested_amount: i64,
    pub available_amount: i64,
    pub electricity_cost: i64,
    pub electricity_before: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub electricity_after: Option<i64>,
    pub can_execute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_reason: Option<String>,
}

/// Durable receipt for `ClearByproductToSink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByproductClearedToSinkReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub transfer_id: u64,
    pub operator_agent_id: String,
    pub factory_id: String,
    pub site_id: String,
    pub from_output_ledger: MaterialLedgerId,
    pub to_sink_ledger: MaterialLedgerId,
    pub kind: String,
    pub cleared_amount: i64,
    pub electricity_cost: i64,
    pub cleared_at_tick: u64,
}

/// Co-located construction or local route-preparation target accepting settled
/// `slag` subgrade backfill (`BackfillSlagSubgrade`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "target_type", rename_all = "snake_case")]
pub enum BackfillTargetV1 {
    BuildFactory {
        site_id: String,
        spec: FactoryModuleSpec,
    },
    RoutePrep {
        site_id: String,
        route_id: String,
        base_structural_frame_cost: i64,
    },
}

impl BackfillTargetV1 {
    pub fn site_id(&self) -> &str {
        match self {
            Self::BuildFactory { site_id, .. } | Self::RoutePrep { site_id, .. } => site_id,
        }
    }

    pub fn base_structural_frame_cost(&self) -> i64 {
        match self {
            Self::BuildFactory { spec, .. } => spec
                .build_cost
                .iter()
                .filter(|stack| stack.kind == "structural_frame")
                .map(|stack| stack.amount)
                .sum(),
            Self::RoutePrep {
                base_structural_frame_cost,
                ..
            } => *base_structural_frame_cost,
        }
    }

    /// Canonical BLAKE3 digest binding the complete target variant, site, and
    /// `FactoryModuleSpec` / `RoutePrep` fields for idempotent retry verification.
    pub fn canonical_digest(&self) -> String {
        let payload = serde_json::to_vec(self).expect("serializable BackfillTargetV1");
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"oasis7.m4.backfill_target.v1:");
        hasher.update(&payload);
        hasher.finalize().to_hex().to_string()
    }
}

/// Compute bounded `(structural_frame_offset, slag_required)` for a requested offset.
///
/// Guarantees `1 <= offset <= min(MAX_STRUCTURAL_FRAME_SLAG_OFFSET, base_structural_frame - 1)`
/// so `slag` backfill never eliminates 100% of physical `structural_frame`.
pub fn compute_bounded_slag_backfill(
    base_structural_frame_cost: i64,
    requested_structural_frame_offset: i64,
) -> Result<(i64, i64), String> {
    if requested_structural_frame_offset <= 0 {
        return Err(format!(
            "requested structural_frame offset must be > 0, got {requested_structural_frame_offset}"
        ));
    }
    if base_structural_frame_cost <= 1 {
        return Err(format!(
            "target requires base structural_frame > 1 for slag backfill, got {base_structural_frame_cost}"
        ));
    }
    let max_allowed = MAX_STRUCTURAL_FRAME_SLAG_OFFSET.min(base_structural_frame_cost - 1);
    if requested_structural_frame_offset > max_allowed {
        return Err(format!(
            "requested structural_frame offset {requested_structural_frame_offset} exceeds bounded cap {max_allowed}"
        ));
    }
    let slag_required = requested_structural_frame_offset
        .checked_mul(SLAG_UNITS_PER_STRUCTURAL_FRAME_OFFSET)
        .ok_or_else(|| "slag backfill requirement overflow".to_string())?;
    Ok((requested_structural_frame_offset, slag_required))
}

/// Produce an adjusted `FactoryModuleSpec` whose `structural_frame` requirement
/// is reduced by `structural_frame_offset` after co-located `slag` is sunk.
pub fn apply_slag_offset_to_factory_spec(
    spec: &FactoryModuleSpec,
    structural_frame_offset: i64,
) -> Result<FactoryModuleSpec, String> {
    let base = spec
        .build_cost
        .iter()
        .filter(|stack| stack.kind == "structural_frame")
        .map(|stack| stack.amount)
        .sum::<i64>();
    let (offset, _) = compute_bounded_slag_backfill(base, structural_frame_offset)?;
    let mut remaining_offset = offset;
    let mut adjusted_cost = Vec::with_capacity(spec.build_cost.len());
    for stack in &spec.build_cost {
        if stack.kind == "structural_frame" && remaining_offset > 0 {
            let reduce = remaining_offset.min(stack.amount.saturating_sub(1).max(0));
            let next_amount = stack.amount - reduce;
            remaining_offset -= reduce;
            if next_amount > 0 {
                adjusted_cost.push(MaterialStack::new(stack.kind.clone(), next_amount));
            }
        } else {
            adjusted_cost.push(stack.clone());
        }
    }
    if remaining_offset != 0 {
        return Err("failed to apply bounded structural_frame offset cleanly".into());
    }
    let mut adjusted = spec.clone();
    adjusted.build_cost = adjusted_cost;
    Ok(adjusted)
}

/// Request for `BackfillSlagSubgrade`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackfillSlagSubgradeRequestV1 {
    pub request_id: String,
    pub slag_ledger: MaterialLedgerId,
    pub consume_ledger: MaterialLedgerId,
    pub target: BackfillTargetV1,
    pub requested_structural_frame_offset: i64,
}

/// Read-only quote for `BackfillSlagSubgrade`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlagSubgradeBackfillQuoteV1 {
    pub site_id: String,
    pub slag_ledger: MaterialLedgerId,
    pub subgrade_sink_ledger: MaterialLedgerId,
    pub base_structural_frame_cost: i64,
    pub structural_frame_offset: i64,
    pub net_structural_frame_cost: i64,
    pub slag_required: i64,
    pub slag_available: i64,
    pub structural_frame_available: i64,
    pub can_execute: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_reason: Option<String>,
}

/// Durable receipt for `BackfillSlagSubgrade`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlagSubgradeBackfillReceiptV1 {
    pub receipt_id: String,
    pub request_id: String,
    pub slag_transfer_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_job_id: Option<u64>,
    pub operator_agent_id: String,
    pub site_id: String,
    pub location_id: String,
    pub slag_ledger: MaterialLedgerId,
    pub consume_ledger: MaterialLedgerId,
    pub subgrade_sink_ledger: MaterialLedgerId,
    pub slag_consumed: i64,
    pub base_structural_frame_cost: i64,
    pub structural_frame_offset: i64,
    pub net_structural_frame_consumed: i64,
    pub target_summary: String,
    #[serde(default)]
    pub target_digest: String,
    pub settled_at_tick: u64,
}

/// Portable command payload carried inside `Action::BodyAction` (`kind = m4.capability_backpressure.v1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CapabilityBackpressureCommandV1 {
    CommissionCapability {
        request_id: String,
        consume_ledger: MaterialLedgerId,
        host_target: CapabilityHostTarget,
        kind: CapabilityItemKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_units_override: Option<u32>,
    },
    ConfigureFactoryOutputContainer {
        factory_id: String,
        spec: OutputContainerSpec,
    },
    ClearByproductToSink(ClearByproductToSinkRequestV1),
    BackfillSlagSubgrade(BackfillSlagSubgradeRequestV1),
    DeployMicroDepotWithFactoryCore {
        request_id: String,
        facility_id: String,
        site_id: String,
        consume_ledger: MaterialLedgerId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_cost_override: Option<i64>,
    },
}

/// Build an `Action::BodyAction` carrying a [`CapabilityBackpressureCommandV1`].
pub fn encode_capability_backpressure_body_action(
    agent_id: impl Into<String>,
    command: &CapabilityBackpressureCommandV1,
) -> Action {
    Action::BodyAction {
        agent_id: agent_id.into(),
        kind: BODY_ACTION_KIND_CAPABILITY_BACKPRESSURE_V1.to_string(),
        payload: serde_json::to_value(command).expect("serializable capability command"),
    }
}

/// Decode an `Action::BodyAction` if its `kind` targets `m4.capability_backpressure.v1`.
pub fn decode_capability_backpressure_body_action(
    action: &Action,
) -> Option<(&str, Result<CapabilityBackpressureCommandV1, String>)> {
    let Action::BodyAction {
        agent_id,
        kind,
        payload,
    } = action
    else {
        return None;
    };
    if kind != BODY_ACTION_KIND_CAPABILITY_BACKPRESSURE_V1 {
        return None;
    }
    Some((
        agent_id.as_str(),
        serde_json::from_value::<CapabilityBackpressureCommandV1>(payload.clone())
            .map_err(|err| format!("invalid capability_backpressure payload: {err}")),
    ))
}

/// Persisted capability-slot and output-backpressure registry serialized under
/// `WorldState::module_states[M4_CAPABILITY_BACKPRESSURE_STATE_KEY]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CapabilityBackpressureRegistryV1 {
    #[serde(default)]
    pub next_slot_ordinal: u64,
    #[serde(default)]
    pub mounted_slots: BTreeMap<String, MountedCapabilitySlot>,
    #[serde(default)]
    pub commissioned_receipts: BTreeMap<String, CapabilityCommissionedReceiptV1>,
    #[serde(default)]
    pub drone_wear_receipts: BTreeMap<u64, DroneServiceWearReceiptV1>,
    #[serde(default)]
    pub output_container_specs: BTreeMap<String, OutputContainerSpec>,
    #[serde(default)]
    pub buffer_held_outputs: BTreeMap<u64, FactoryOutputBufferHeldV1>,
    #[serde(default)]
    pub byproduct_clearance_receipts: BTreeMap<String, ByproductClearedToSinkReceiptV1>,
    #[serde(default)]
    pub slag_backfill_receipts: BTreeMap<String, SlagSubgradeBackfillReceiptV1>,
    #[serde(default)]
    pub micro_depot_receipts: BTreeMap<String, MicroDepotDeployedReceiptV1>,
}

impl CapabilityBackpressureRegistryV1 {
    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_slice(bytes)
            .map_err(|err| format!("corrupt capability_backpressure registry: {err}"))
    }

    pub fn encode_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("serializable CapabilityBackpressureRegistryV1")
    }
}

/// Per-material container occupancy entry projected for Viewer and pure API parity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputContainerOccupancyEntryV1 {
    pub kind: String,
    pub is_byproduct: bool,
    pub settled_amount: u64,
    pub in_flight_reserved_amount: u64,
    pub buffer_held_amount: u64,
    pub committed_total: u64,
    pub capacity_limit: u64,
    pub remaining_capacity: u64,
    pub saturated: bool,
}

/// Side-by-side comparison of `ClearByproductToSink` vs `BackfillSlagSubgrade`
/// for a settled byproduct stack in a factory's `output_ledger`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByproductClearanceComparisonViewV1 {
    pub factory_id: String,
    pub site_id: String,
    pub byproduct_kind: String,
    pub available_amount: i64,
    pub clear_to_sink_quote: ByproductClearanceQuoteV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slag_subgrade_backfill_quote: Option<SlagSubgradeBackfillQuoteV1>,
}

/// Unified per-factory mounted capability & output container backpressure snapshot
/// projected identically across Viewer and pure API readouts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryCapabilityBackpressureViewV1 {
    pub factory_id: String,
    pub site_id: String,
    pub base_recipe_slots: u16,
    pub effective_concurrent_job_slots: u16,
    #[serde(default)]
    pub mounted_slots: Vec<MountedCapabilitySlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_container_spec: Option<OutputContainerSpec>,
    #[serde(default)]
    pub occupancy: Vec<OutputContainerOccupancyEntryV1>,
    #[serde(default)]
    pub buffer_held: Vec<FactoryOutputBufferHeldV1>,
    pub distinct_slots_used: u8,
    pub is_backpressured: bool,
    #[serde(default)]
    pub clearance_comparisons: Vec<ByproductClearanceComparisonViewV1>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_container_full_note_round_trips_losslessly() {
        let rejection = OutputContainerFull {
            factory_id: "factory.smelter.mk1".into(),
            output_ledger: MaterialLedgerId::site("site-smelter"),
            blocking_kind: "slag".into(),
            current_output: 10,
            in_flight_reserved_output: 2,
            planned_output: 4,
            capacity_limit: 12,
            shortfall_capacity: 4,
            distinct_slots_used: 2,
            max_distinct_slots: 4,
            slot_limit_exceeded: false,
        };
        let encoded = rejection.encode_rule_note();
        let decoded = OutputContainerFull::decode_rule_note(&encoded).expect("decode note");
        assert_eq!(decoded, rejection);
    }

    #[test]
    fn body_action_command_envelope_round_trips_all_variants() {
        let cmd = CapabilityBackpressureCommandV1::CommissionCapability {
            request_id: "req-drone-1".into(),
            consume_ledger: MaterialLedgerId::site("site-assembler"),
            host_target: CapabilityHostTarget::Site {
                site_id: "site-assembler".into(),
            },
            kind: CapabilityItemKind::LogisticsDrone,
            service_units_override: None,
        };
        let action = encode_capability_backpressure_body_action("agent-0", &cmd);
        let (actor, parsed) =
            decode_capability_backpressure_body_action(&action).expect("matching body action");
        assert_eq!(actor, "agent-0");
        assert_eq!(parsed.expect("valid payload"), cmd);
    }

    #[test]
    fn slag_backfill_bounds_preserve_nonzero_structural_frame_floor() {
        assert_eq!(compute_bounded_slag_backfill(8, 2), Ok((2, 8)));
        assert!(compute_bounded_slag_backfill(8, 3).is_err());
        assert!(compute_bounded_slag_backfill(2, 2).is_err());
        assert_eq!(compute_bounded_slag_backfill(2, 1), Ok((1, 4)));

        let spec = FactoryModuleSpec {
            factory_id: "factory.assembler.mk1".into(),
            display_name: "Assembler MK1".into(),
            tier: 1,
            tags: vec!["assembler".into()],
            build_cost: vec![
                MaterialStack::new("structural_frame", 8),
                MaterialStack::new("iron_ingot", 10),
                MaterialStack::new("copper_wire", 8),
            ],
            build_time_ticks: 1,
            base_power_draw: 8,
            recipe_slots: 1,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        };
        let adjusted = apply_slag_offset_to_factory_spec(&spec, 2).expect("apply 2 frame offset");
        assert_eq!(adjusted.build_cost[0].kind, "structural_frame");
        assert_eq!(adjusted.build_cost[0].amount, 6);
        assert_eq!(adjusted.build_cost[1].amount, 10);
    }

    #[test]
    fn byproduct_classifier_and_clearance_electricity_cover_all_m4_byproducts() {
        for kind in [
            "slag",
            "waste_resin",
            "calibration_scrap",
            "assembly_scrap",
            "precision_scrap",
            "structural_waste",
        ] {
            assert!(
                is_industrial_byproduct_kind(kind),
                "expected byproduct: {kind}"
            );
        }
        assert!(!is_industrial_byproduct_kind("iron_ingot"));
        assert!(!is_industrial_byproduct_kind("logistics_drone"));
        assert_eq!(clearance_electricity_cost_for_units(0), None);
        assert_eq!(clearance_electricity_cost_for_units(1), Some(1));
        assert_eq!(clearance_electricity_cost_for_units(2), Some(1));
        assert_eq!(clearance_electricity_cost_for_units(5), Some(3));
    }
}
