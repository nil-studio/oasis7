//! Deterministic seeded spatial storm director, anti-oracle observer gating,
//! bounded post-storm outcrop slots, and beacon emergency relief window checks.

use std::collections::BTreeMap;

use oasis7_agent_api::spatial_beacon::{
    CrisisInstanceV2, CrisisRuleModifier, EscrowBeaconSlot, SpatialCrisisAnchor,
    SpatialCrisisStatusV2,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use serde::{Deserialize, Serialize};

use crate::error::WorldError;

/// Rule-gated operating mode for the periodic spatial storm director.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SpatialStormDirectorModeV1 {
    /// Default legacy behavior: zero storms derived, zero state writes, zero replay drift.
    #[default]
    LegacyDisabled,
    /// Deterministic seeded periodic storm schedule anchored to world chunks.
    SeededPeriodicV1 {
        epoch_period_ticks: u64,
        lead_ticks: u64,
        active_duration_ticks: u64,
        outcrop_ttl_ticks: u64,
    },
}

/// Bounded, one-shot resource outcrop spawned when a spatial crisis resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostStormOutcropSlotV1 {
    pub outcrop_id: String,
    pub crisis_id: String,
    pub site_id: String,
    pub bonus_material: String,
    pub bonus_qty: u64,
    pub available_from_tick: u64,
    pub expires_at_tick: u64,
    pub claimed: bool,
}

/// Read-only verification record for a beacon emergency relief window check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeaconEmergencyReliefWindowCheckV1 {
    pub beacon_id: String,
    pub crisis_id: String,
    pub settlement_tick: u64,
    pub in_emergency_window: bool,
    pub locked_escrow_balance_unchanged: i64,
}

const STORM_KINDS: [&str; 3] = ["radiation_storm", "solar_squall", "ion_surge"];
const OUTCROP_MATERIALS: [&str; 3] = ["iron_ore", "copper_ore", "silicate_ore"];

fn invalid_storm_state(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

/// Pure deterministic derivation of a bounded chunk-anchored `CrisisInstanceV2`.
///
/// Always returns `None` when `config` is `SpatialStormDirectorModeV1::LegacyDisabled`.
pub fn derive_periodic_chunk_crisis_candidate_v1(
    world_seed: &[u8],
    chunk: ChunkCoord,
    epoch_index: u64,
    rule_version: u32,
    config: &SpatialStormDirectorModeV1,
) -> Option<CrisisInstanceV2> {
    let SpatialStormDirectorModeV1::SeededPeriodicV1 {
        epoch_period_ticks,
        lead_ticks,
        active_duration_ticks,
        outcrop_ttl_ticks: _,
    } = *config
    else {
        return None;
    };

    if epoch_period_ticks == 0 || lead_ticks == 0 || active_duration_ticks == 0 {
        return None;
    }

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.spatial_storm_director.v1:");
    hasher.update(&(world_seed.len() as u64).to_le_bytes());
    hasher.update(world_seed);
    hasher.update(&chunk.x.to_le_bytes());
    hasher.update(&chunk.y.to_le_bytes());
    hasher.update(&chunk.z.to_le_bytes());
    hasher.update(&epoch_index.to_le_bytes());
    hasher.update(&rule_version.to_le_bytes());
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();

    let mut offset_raw = [0u8; 8];
    offset_raw.copy_from_slice(&bytes[0..8]);
    let window_span = lead_ticks.saturating_add(active_duration_ticks);
    let max_offset = epoch_period_ticks.saturating_sub(window_span);
    let offset = u64::from_le_bytes(offset_raw) % (max_offset.saturating_add(1));

    let epoch_start = epoch_index.checked_mul(epoch_period_ticks)?;
    let forecast_tick = epoch_start.checked_add(offset)?;
    let active_from_tick = forecast_tick.checked_add(lead_ticks)?;
    let active_until_tick = active_from_tick.checked_add(active_duration_ticks)?;

    let severity = u32::from(bytes[8] % 3) + 1;
    let kind = STORM_KINDS[usize::from(bytes[9]) % STORM_KINDS.len()];
    let modifier = CrisisRuleModifier {
        route_loss_multiplier_bps: 10_000 + severity.saturating_mul(2_000),
        route_loss_surcharge_bps_per_km: severity.saturating_mul(25),
        power_attenuation_bps: severity.saturating_mul(1_500).min(10_000),
        ambient_wear_multiplier_bps: 10_000 + severity.saturating_mul(2_500),
    };

    let tag = hex::encode(&bytes[10..14]);
    let crisis_id = format!(
        "storm-v{rule_version}-e{epoch_index}-c{}_{}_{}-{tag}",
        chunk.x, chunk.y, chunk.z
    );
    let initial_tick = forecast_tick.saturating_sub(1);

    CrisisInstanceV2::new_checked(
        crisis_id,
        kind,
        severity,
        SpatialCrisisAnchor::Chunk(chunk),
        forecast_tick,
        lead_ticks,
        active_from_tick,
        active_until_tick,
        modifier,
        initial_tick,
    )
    .ok()
}

/// Information-boundary visibility filter preventing future storm seed leaks.
///
/// - `PendingForecast` (`current_tick < forecast_tick`) is strictly hidden from all observers.
/// - `Forecast` (`forecast_tick <= current_tick < active_from_tick`) is visible only when
///   `colocated_or_sensor_pack_in_range` is `true`.
/// - `Active` (`active_from_tick <= current_tick < active_until_tick`) is visible to affected
///   chunk observers.
pub fn filter_spatial_crisis_for_observer_v1(
    crisis: &CrisisInstanceV2,
    current_tick: u64,
    colocated_or_sensor_pack_in_range: bool,
) -> Option<CrisisInstanceV2> {
    let phase = crisis.phase_at_tick(current_tick);
    match phase {
        SpatialCrisisStatusV2::PendingForecast => None,
        SpatialCrisisStatusV2::Forecast => {
            if !colocated_or_sensor_pack_in_range {
                return None;
            }
            let mut visible = crisis.clone();
            visible.status = phase;
            Some(visible)
        }
        SpatialCrisisStatusV2::Active => {
            let mut visible = crisis.clone();
            visible.status = phase;
            Some(visible)
        }
        SpatialCrisisStatusV2::Resolved | SpatialCrisisStatusV2::Expired => None,
    }
}

/// Deterministically derives the single post-storm outcrop slot for `(crisis_id, site_id)`.
pub fn derive_post_storm_outcrop_v1(
    world_seed: &[u8],
    crisis: &CrisisInstanceV2,
    site_id: &str,
    resolved_at_tick: u64,
    ttl_ticks: u64,
) -> Option<PostStormOutcropSlotV1> {
    let trimmed_site = site_id.trim();
    if trimmed_site.is_empty()
        || ttl_ticks == 0
        || !matches!(crisis.status, SpatialCrisisStatusV2::Resolved)
    {
        return None;
    }

    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.post_storm_outcrop.v1:");
    hasher.update(&(world_seed.len() as u64).to_le_bytes());
    hasher.update(world_seed);
    hasher.update(&(crisis.crisis_id.len() as u64).to_le_bytes());
    hasher.update(crisis.crisis_id.as_bytes());
    hasher.update(&(trimmed_site.len() as u64).to_le_bytes());
    hasher.update(trimmed_site.as_bytes());
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();

    let bonus_material =
        OUTCROP_MATERIALS[usize::from(bytes[0]) % OUTCROP_MATERIALS.len()].to_string();
    let bonus_qty = u64::from(crisis.severity.max(1)).saturating_mul(10 + u64::from(bytes[1] % 21));
    let outcrop_id = format!("outcrop:{}:{trimmed_site}", crisis.crisis_id);

    Some(PostStormOutcropSlotV1 {
        outcrop_id,
        crisis_id: crisis.crisis_id.clone(),
        site_id: trimmed_site.to_string(),
        bonus_material,
        bonus_qty,
        available_from_tick: resolved_at_tick,
        expires_at_tick: resolved_at_tick.saturating_add(ttl_ticks),
        claimed: false,
    })
}

/// Inserts a post-storm outcrop idempotently per `(crisis_id, site_id)` so replay never double-spawns.
pub fn register_post_storm_outcrop_idempotent_v1(
    slots: &mut BTreeMap<String, PostStormOutcropSlotV1>,
    slot: PostStormOutcropSlotV1,
) -> bool {
    let duplicate = slots.contains_key(&slot.outcrop_id)
        || slots.values().any(|existing| {
            existing.crisis_id == slot.crisis_id && existing.site_id == slot.site_id
        });
    if duplicate {
        return false;
    }
    slots.insert(slot.outcrop_id.clone(), slot);
    true
}

/// Atomically claims a bounded post-storm outcrop once within `[available_from_tick, expires_at_tick)`.
pub fn claim_post_storm_outcrop_v1(
    slot: &mut PostStormOutcropSlotV1,
    current_tick: u64,
) -> Result<u64, WorldError> {
    if slot.claimed {
        return Err(invalid_storm_state(format!(
            "post-storm outcrop `{}` already claimed",
            slot.outcrop_id
        )));
    }
    if current_tick < slot.available_from_tick {
        return Err(invalid_storm_state(format!(
            "post-storm outcrop `{}` not yet available at tick {current_tick}",
            slot.outcrop_id
        )));
    }
    if current_tick >= slot.expires_at_tick {
        return Err(invalid_storm_state(format!(
            "post-storm outcrop `{}` expired at tick {}",
            slot.outcrop_id, slot.expires_at_tick
        )));
    }
    slot.claimed = true;
    Ok(slot.bonus_qty)
}

/// Returns `true` strictly when `active_from_tick <= settlement_tick < active_until_tick`.
pub const fn evaluate_beacon_storm_emergency_relief_v1(
    settlement_tick: u64,
    crisis: &CrisisInstanceV2,
) -> bool {
    crisis.active_from_tick <= settlement_tick && settlement_tick < crisis.active_until_tick
}

/// Evaluates whether a beacon settles inside a storm emergency relief window without mutating escrow.
pub fn check_beacon_emergency_relief_window_v1(
    beacon: &EscrowBeaconSlot,
    settlement_tick: u64,
    crisis: &CrisisInstanceV2,
) -> BeaconEmergencyReliefWindowCheckV1 {
    BeaconEmergencyReliefWindowCheckV1 {
        beacon_id: beacon.beacon_id.clone(),
        crisis_id: crisis.crisis_id.clone(),
        settlement_tick,
        in_emergency_window: evaluate_beacon_storm_emergency_relief_v1(settlement_tick, crisis),
        locked_escrow_balance_unchanged: beacon.locked_escrow_balance,
    }
}

#[cfg(test)]
mod tests;
