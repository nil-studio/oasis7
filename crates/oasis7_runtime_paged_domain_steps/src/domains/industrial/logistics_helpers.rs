//! Pure World-free logistics transfer quotes, route identity hashes, and transit loss helpers.

use oasis7_agent_api::world_action::HandoffMode;
use oasis7_world_state::state::{LogisticsRouteV1, validate_target_material_stack_limit};
use oasis7_world_state::util::sha256_hex;
use oasis7_world_state::{
    MaterialDefaultPriority, MaterialLedgerId, MaterialTransitPriority, WorldTime,
};
use serde::{Deserialize, Serialize};

pub const MATERIAL_TRANSFER_MAX_DISTANCE_KM: i64 = 10_000;
pub use oasis7_world_state::world::pure_helpers::{
    MATERIAL_TRANSFER_MAX_INFLIGHT, material_transit_loss_bps_for_state, material_transit_ticks,
};

/// Stable prefix encoded in [`LogisticsTransferQuote::path_id`] when a quote
/// resolves to `HandoffMode::DirectColocated`, preserving struct field layout
/// compatibility across downstream adapters.
pub const DIRECT_COLOCATED_QUOTE_PATH_PREFIX: &str = "direct_colocated:";

pub fn normalize_logistics_route_kind(kind: &str) -> Option<String> {
    let normalized = kind.trim().to_ascii_lowercase();
    (!normalized.is_empty()).then_some(normalized)
}

pub fn logistics_route_id(
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    kind: &str,
    distance_km: i64,
    priority: MaterialTransitPriority,
) -> String {
    let tuple = (from_ledger, to_ledger, kind, distance_km, priority);
    let bytes = serde_json::to_vec(&tuple).expect("logistics route tuple is serializable");
    sha256_hex(&bytes)
}

pub fn logistics_route_matches(
    route: &LogisticsRouteV1,
    from_ledger: &MaterialLedgerId,
    to_ledger: &MaterialLedgerId,
    kind: &str,
    distance_km: i64,
    priority: Option<MaterialTransitPriority>,
) -> bool {
    route.from_ledger == *from_ledger
        && route.to_ledger == *to_ledger
        && route.kind == kind
        && route.distance_km == distance_km
        && priority.is_none_or(|priority| priority == route.priority)
}

pub fn logistics_path_id(route_ids: &[String]) -> Option<String> {
    if route_ids.is_empty() {
        return None;
    }
    let bytes = serde_json::to_vec(route_ids).expect("logistics path ids are serializable");
    Some(sha256_hex(&bytes))
}

const MATERIAL_TRANSIT_URGENT_KEYWORDS: &[&str] = &[
    "survival",
    "lifeline",
    "critical",
    "repair",
    "maintenance",
    "oxygen",
    "water",
    "emergency",
];

/// A non-reserving projection of a material transfer at the current world state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogisticsTransferQuote {
    pub requester_agent_id: String,
    pub from_ledger: MaterialLedgerId,
    pub to_ledger: MaterialLedgerId,
    pub kind: String,
    pub requested_amount: i64,
    /// Whether the transfer can be submitted against the currently observed state.
    /// Submission still revalidates before it reserves materials or capacity.
    pub submission_feasible: bool,
    /// The source-ledger amount currently available for this material.
    pub max_transferable_amount: i64,
    pub sent_amount: i64,
    pub distance_km: i64,
    pub loss_bps: i64,
    pub expected_loss_amount: i64,
    pub expected_received_amount: i64,
    pub source_amount_before: i64,
    pub source_amount_after: i64,
    pub destination_amount_before: i64,
    pub destination_expected_amount_after: i64,
    pub ticks_until_arrival: u64,
    pub ready_at: WorldTime,
    pub effective_priority: MaterialTransitPriority,
    pub priority_reason: String,
    pub inflight_before: usize,
    pub inflight_capacity: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_id: Option<String>,
    #[serde(default)]
    pub route_ids: Vec<String>,
    #[serde(default)]
    pub tariff_electricity_total: i64,
    #[serde(default)]
    pub reroute_count: u32,
    pub recommendation: String,
    /// Quotes do not reserve balance or transit capacity; submission revalidates both.
    pub conditional: bool,
}

impl LogisticsTransferQuote {
    /// Representative co-located site or location identifier when this quote
    /// resolves to `HandoffMode::DirectColocated`.
    pub fn colocated_target_id(&self) -> Option<&str> {
        self.path_id
            .as_deref()
            .and_then(|id| id.strip_prefix(DIRECT_COLOCATED_QUOTE_PATH_PREFIX))
            .filter(|target| !target.is_empty())
    }

    /// Canonical handoff execution mode projected by this quote.
    pub fn handoff_mode(&self) -> HandoffMode {
        if self.colocated_target_id().is_some() {
            HandoffMode::DirectColocated
        } else {
            HandoffMode::TransitLogistics
        }
    }
}

/// The pure, route-aware portion of a material transfer action.
///
/// This is shared by quote and action evaluation so path identity, effective distance,
/// tariff, and priority cannot drift between pre-submit projection and authoritative
/// submission. It deliberately does not inspect or mutate any reservations or ledgers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogisticsTransferPathPlan {
    pub effective_kind: String,
    pub route_priority: Option<MaterialTransitPriority>,
    pub effective_distance_km: i64,
    pub path_id: Option<String>,
    pub route_ids: Vec<String>,
    pub tariff_electricity_total: i64,
    pub reroute_count: u32,
}

pub fn material_transit_priority_for_state(
    state: &crate::WorldState,
    kind: &str,
) -> MaterialTransitPriority {
    material_transit_priority_for_profile(state.material_profiles.get(kind), kind)
}
pub fn material_transit_priority_for_profile(
    profile: Option<&crate::MaterialProfileV1>,
    kind: &str,
) -> MaterialTransitPriority {
    if let Some(profile) = profile {
        return match profile.default_priority {
            MaterialDefaultPriority::Urgent => MaterialTransitPriority::Urgent,
            MaterialDefaultPriority::Standard => MaterialTransitPriority::Standard,
        };
    }
    if MATERIAL_TRANSIT_URGENT_KEYWORDS.iter().any(|keyword| {
        kind.as_bytes()
            .windows(keyword.len())
            .any(|candidate| candidate.eq_ignore_ascii_case(keyword.as_bytes()))
    }) {
        MaterialTransitPriority::Urgent
    } else {
        MaterialTransitPriority::Standard
    }
}

pub fn material_transit_loss_amount(amount: i64, distance_km: i64, loss_bps: i64) -> i64 {
    ((amount as i128)
        .saturating_mul(distance_km as i128)
        .saturating_mul(loss_bps as i128)
        / 10_000)
        .clamp(0, amount as i128) as i64
}

pub fn max_sent_within_target_stack_limit(
    upper_sent: i64,
    destination_before: i64,
    distance_km: i64,
    loss_bps: i64,
    stack_limit: Option<i64>,
) -> i64 {
    if upper_sent <= 0 {
        return 0;
    }
    let Some(limit) = stack_limit.filter(|limit| *limit > 0) else {
        return upper_sent;
    };
    if destination_before >= limit {
        return 0;
    }
    let fits = |sent: i64| {
        let received =
            sent.saturating_sub(material_transit_loss_amount(sent, distance_km, loss_bps));
        validate_target_material_stack_limit(destination_before, received, Some(limit)).is_ok()
    };
    if fits(upper_sent) {
        return upper_sent;
    }
    let mut low = 0_i64;
    let mut high = upper_sent;
    while low < high {
        let mid = (low as u64 + (high as u64 - low as u64).div_ceil(2)) as i64;
        if fits(mid) {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}
