//! Shared audience-scoped `<= 8,192 B` `TacticalDigestV1` projection consumed identically by
//! `Viewer` live return briefings and `pure_api` read endpoints (`#11109`).

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    MAX_TACTICAL_DIGEST_UTF8_BYTES, Phase4Wave2ContractErrorV1, TacticalDigestV1,
    TacticalDilemmaPinV1, TacticalFleetStatusSummaryV1, TacticalReportTripletV1,
    TacticalWindowCountdownV1, enforce_tactical_digest_budget_v1,
};
use serde::{Deserialize, Serialize};

pub const MILESTONE_PREVIEW_MIN_BPS: u32 = 7_000;
pub const MILESTONE_PREVIEW_MAX_BPS: u32 = 9_000;

/// Private or secret keys strictly prohibited inside any serialized `TacticalDigestV1` payload.
pub const TACTICAL_DIGEST_FORBIDDEN_WIRE_KEYS: &[&str] = &[
    "private_key",
    "session_token",
    "system_prompt",
    "raw_prompt",
    "email",
    "counterparty_balance",
    "locked_escrow_balance",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalDigestMilestoneCandidateV1 {
    pub label: String,
    pub progress_bps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TacticalDigestProjectionInputV1 {
    pub world_id: String,
    pub source_cut_tick: u64,
    pub since_tick: u64,
    pub is_authorized_owner_or_executor: bool,
    pub prior_outcome_unknown_count: u32,
    pub settled_triplets: Vec<TacticalReportTripletV1>,
    pub pinned_dilemmas: Vec<TacticalDilemmaPinV1>,
    pub fleet_status: Vec<TacticalFleetStatusSummaryV1>,
    pub active_countdowns: Vec<TacticalWindowCountdownV1>,
    pub milestone_candidates: Vec<TacticalDigestMilestoneCandidateV1>,
}

/// Projects a single shared `TacticalDigestV1` (`<= 8,192 B` UTF-8 JSON), stripping unauthorized
/// private fields server-side before serialization when `!is_authorized_owner_or_executor`.
pub fn project_shared_tactical_digest_v1(
    input: TacticalDigestProjectionInputV1,
) -> Result<TacticalDigestV1, Phase4Wave2ContractErrorV1> {
    let since_tick = input.since_tick.min(input.source_cut_tick);

    let (
        prior_outcome_unknown_count,
        recent_triplets,
        pinned_dilemmas,
        fleet_status,
        active_countdowns,
        next_milestone_preview,
    ) = if input.is_authorized_owner_or_executor {
        let mut triplets: Vec<TacticalReportTripletV1> = input
            .settled_triplets
            .into_iter()
            .filter(|t| {
                t.settled_at_tick >= since_tick && t.settled_at_tick <= input.source_cut_tick
            })
            .collect();
        triplets.sort_by(|a, b| {
            b.settled_at_tick
                .cmp(&a.settled_at_tick)
                .then_with(|| a.receipt_id.cmp(&b.receipt_id))
        });

        let mut countdowns: Vec<TacticalWindowCountdownV1> = input
            .active_countdowns
            .into_iter()
            .filter(|c| c.remaining_ticks > 0)
            .collect();
        countdowns.sort_by(|a, b| {
            a.remaining_ticks
                .cmp(&b.remaining_ticks)
                .then_with(|| a.kind.cmp(&b.kind))
                .then_with(|| a.subject_id.cmp(&b.subject_id))
        });

        let preview = input
            .milestone_candidates
            .into_iter()
            .filter(|m| {
                (MILESTONE_PREVIEW_MIN_BPS..=MILESTONE_PREVIEW_MAX_BPS).contains(&m.progress_bps)
                    && !m.label.trim().is_empty()
            })
            .max_by(|a, b| {
                a.progress_bps
                    .cmp(&b.progress_bps)
                    .then_with(|| b.label.cmp(&a.label))
            })
            .map(|m| format!("{}%: {}", m.progress_bps / 100, m.label));

        (
            input.prior_outcome_unknown_count,
            triplets,
            input.pinned_dilemmas,
            input.fleet_status,
            countdowns,
            preview,
        )
    } else {
        let mut public_storms: Vec<TacticalWindowCountdownV1> = input
            .active_countdowns
            .into_iter()
            .filter(|c| c.remaining_ticks > 0 && c.kind == "storm_warning")
            .collect();
        public_storms.sort_by(|a, b| {
            a.remaining_ticks
                .cmp(&b.remaining_ticks)
                .then_with(|| a.subject_id.cmp(&b.subject_id))
        });
        (0, Vec::new(), Vec::new(), Vec::new(), public_storms, None)
    };

    let mut digest = TacticalDigestV1 {
        world_id: input.world_id,
        source_cut_tick: input.source_cut_tick,
        since_tick,
        prior_outcome_unknown_count,
        recent_triplets,
        pinned_dilemmas,
        fleet_status,
        active_countdowns,
        next_milestone_preview,
        truncated: false,
    };
    enforce_tactical_digest_budget_v1(&mut digest)?;
    Ok(digest)
}

/// Re-filters an already-projected `TacticalDigestV1` by a caller-supplied `since_tick` cursor and
/// re-enforces the `<= 8,192 B` wire budget without mutating world state.
pub fn slice_tactical_digest_since_tick_v1(
    mut digest: TacticalDigestV1,
    since_tick: u64,
) -> Result<TacticalDigestV1, Phase4Wave2ContractErrorV1> {
    let clamped = since_tick.min(digest.source_cut_tick);
    digest.since_tick = clamped;
    digest
        .recent_triplets
        .retain(|t| t.settled_at_tick >= clamped && t.settled_at_tick <= digest.source_cut_tick);
    enforce_tactical_digest_budget_v1(&mut digest)?;
    Ok(digest)
}

/// Validates a wire JSON `TacticalDigestV1` payload against the `<= 8,192 B` envelope and forbidden key list.
pub fn validate_tactical_digest_wire_value_v1(
    val: &serde_json::Value,
) -> Result<TacticalDigestV1, String> {
    let encoded =
        serde_json::to_string(val).map_err(|e| format!("tactical_digest encode failed: {e}"))?;
    if encoded.len() > MAX_TACTICAL_DIGEST_UTF8_BYTES {
        return Err(format!(
            "tactical_digest exceeds 8192B budget: actual={}",
            encoded.len()
        ));
    }
    for forbidden in TACTICAL_DIGEST_FORBIDDEN_WIRE_KEYS {
        let needle = format!("\"{forbidden}\":");
        if encoded.contains(&needle) {
            return Err(format!(
                "tactical_digest leaked forbidden wire key `{forbidden}`"
            ));
        }
    }
    serde_json::from_value::<TacticalDigestV1>(val.clone())
        .map_err(|e| format!("tactical_digest schema mismatch: {e}"))
}

#[cfg(test)]
#[path = "tactical_digest_projection_tests.rs"]
mod tests;
