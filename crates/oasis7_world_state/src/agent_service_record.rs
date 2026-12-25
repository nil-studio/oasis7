//! Pure fact-derived agent service record badges and `(agent_id, owner_generation)`
//! `owner_private` custom callsign isolation.
//!
//! Dark-staged (`#10618` PR 1/2): stored under [`AGENT_SERVICE_RECORD_STATE_KEY`]
//! inside `WorldState::module_states` only when non-empty, keeping all legacy
//! `WorldState` snapshots and golden fixtures 100% byte-identical.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::WorldError;
use crate::events::DomainEvent;
use crate::state::WorldState;

/// `WorldState::module_states` key storing [`AgentServiceRecordRegistryV1`].
pub const AGENT_SERVICE_RECORD_STATE_KEY: &str = "agent.service_record.v1";

/// Maximum Unicode scalar value count allowed in an owner-private custom callsign.
pub const MAX_CUSTOM_CALLSIGN_SCALARS: usize = 24;

/// Default electricity threshold for low-battery clutch return badge accounting.
pub const DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD: i64 = 15;

/// Pure fact-derived veteran service badges (zero stat, yield, or damage buffs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ServiceBadgeV1 {
    FirstIngotFounder,
    HighRadiationCompletions(u32),
    LowBatteryClutchReturn(u32),
    ZeroLossCourierStreak(u32),
}

/// Persisted deterministic badge counters for a single agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentServiceBadgeStateV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ingot_founder_tick: Option<u64>,
    #[serde(default)]
    pub high_radiation_completions: u32,
    #[serde(default)]
    pub low_battery_clutch_returns: u32,
    #[serde(default)]
    pub zero_loss_courier_streak: u32,
    #[serde(default)]
    pub best_zero_loss_courier_streak: u32,
}

impl AgentServiceBadgeStateV1 {
    /// Return `true` when no badge progress has been recorded.
    pub fn is_empty(&self) -> bool {
        self.first_ingot_founder_tick.is_none()
            && self.high_radiation_completions == 0
            && self.low_battery_clutch_returns == 0
            && self.zero_loss_courier_streak == 0
            && self.best_zero_loss_courier_streak == 0
    }

    /// Emit the canonical read-only badge list for earned milestones.
    pub fn to_badges(&self) -> Vec<ServiceBadgeV1> {
        let mut badges = Vec::new();
        if self.first_ingot_founder_tick.is_some() {
            badges.push(ServiceBadgeV1::FirstIngotFounder);
        }
        if self.high_radiation_completions > 0 {
            badges.push(ServiceBadgeV1::HighRadiationCompletions(
                self.high_radiation_completions,
            ));
        }
        if self.low_battery_clutch_returns > 0 {
            badges.push(ServiceBadgeV1::LowBatteryClutchReturn(
                self.low_battery_clutch_returns,
            ));
        }
        if self.zero_loss_courier_streak > 0 {
            badges.push(ServiceBadgeV1::ZeroLossCourierStreak(
                self.zero_loss_courier_streak,
            ));
        }
        badges
    }
}

/// Settled service fact consumed by [`record_settled_service_fact`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SettledServiceFactV1 {
    RecipeCompleted {
        agent_id: String,
        tick: u64,
        produced_ingot: bool,
        under_high_radiation: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        electricity_after: Option<i64>,
        #[serde(default)]
        clutch_electricity_threshold: i64,
    },
    CourierTransferSettled {
        agent_id: String,
        transit_loss_qty: i64,
        under_high_radiation: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        electricity_after: Option<i64>,
        #[serde(default)]
        clutch_electricity_threshold: i64,
    },
}

impl SettledServiceFactV1 {
    /// Return the subject `agent_id` for this settled fact.
    pub fn agent_id(&self) -> &str {
        match self {
            Self::RecipeCompleted { agent_id, .. }
            | Self::CourierTransferSettled { agent_id, .. } => agent_id,
        }
    }
}

fn is_low_battery_clutch(electricity_after: Option<i64>, clutch_threshold: i64) -> bool {
    let Some(level) = electricity_after else {
        return false;
    };
    let effective_threshold = if clutch_threshold > 0 {
        clutch_threshold
    } else {
        DEFAULT_CLUTCH_ELECTRICITY_THRESHOLD
    };
    level > 0 && level <= effective_threshold
}

/// Deterministic pure reducer updating an agent's badge state from a single settled fact.
///
/// Never mutates resources, yields, stats, or economic balances.
pub fn record_settled_service_fact(
    state: &mut AgentServiceBadgeStateV1,
    fact: &SettledServiceFactV1,
) {
    match fact {
        SettledServiceFactV1::RecipeCompleted {
            tick,
            produced_ingot,
            under_high_radiation,
            electricity_after,
            clutch_electricity_threshold,
            ..
        } => {
            if *produced_ingot && state.first_ingot_founder_tick.is_none() {
                state.first_ingot_founder_tick = Some(*tick);
            }
            if *under_high_radiation {
                state.high_radiation_completions =
                    state.high_radiation_completions.saturating_add(1);
            }
            if is_low_battery_clutch(*electricity_after, *clutch_electricity_threshold) {
                state.low_battery_clutch_returns =
                    state.low_battery_clutch_returns.saturating_add(1);
            }
        }
        SettledServiceFactV1::CourierTransferSettled {
            transit_loss_qty,
            under_high_radiation,
            electricity_after,
            clutch_electricity_threshold,
            ..
        } => {
            if *transit_loss_qty == 0 {
                state.zero_loss_courier_streak = state.zero_loss_courier_streak.saturating_add(1);
                state.best_zero_loss_courier_streak = state
                    .best_zero_loss_courier_streak
                    .max(state.zero_loss_courier_streak);
            } else {
                state.zero_loss_courier_streak = 0;
            }
            if *under_high_radiation {
                state.high_radiation_completions =
                    state.high_radiation_completions.saturating_add(1);
            }
            if is_low_battery_clutch(*electricity_after, *clutch_electricity_threshold) {
                state.low_battery_clutch_returns =
                    state.low_battery_clutch_returns.saturating_add(1);
            }
        }
    }
}

/// Replay context paired with each [`DomainEvent`] when aggregating service badges.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceBadgeReplayContextV1 {
    pub tick: u64,
    #[serde(default)]
    pub active_radiation_hazard: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_electricity_after: Option<i64>,
    #[serde(default)]
    pub clutch_electricity_threshold: i64,
    #[serde(default)]
    pub transfer_transit_loss_qty: i64,
}

/// Pure event-slice aggregator producing identical badge state on replay.
pub fn derive_service_badges_from_domain_events(
    target_agent_id: &str,
    events: &[(DomainEvent, ServiceBadgeReplayContextV1)],
) -> AgentServiceBadgeStateV1 {
    let mut state = AgentServiceBadgeStateV1::default();
    for (event, ctx) in events {
        match event {
            DomainEvent::RecipeCompleted {
                requester_agent_id,
                produce,
                ..
            } if requester_agent_id == target_agent_id => {
                let produced_ingot = produce.iter().any(|stack| {
                    stack.amount > 0 && stack.kind.to_ascii_lowercase().contains("ingot")
                });
                let fact = SettledServiceFactV1::RecipeCompleted {
                    agent_id: requester_agent_id.clone(),
                    tick: ctx.tick,
                    produced_ingot,
                    under_high_radiation: ctx.active_radiation_hazard,
                    electricity_after: ctx.agent_electricity_after,
                    clutch_electricity_threshold: ctx.clutch_electricity_threshold,
                };
                record_settled_service_fact(&mut state, &fact);
            }
            DomainEvent::MaterialTransferred {
                requester_agent_id, ..
            } if requester_agent_id == target_agent_id => {
                let fact = SettledServiceFactV1::CourierTransferSettled {
                    agent_id: requester_agent_id.clone(),
                    transit_loss_qty: ctx.transfer_transit_loss_qty,
                    under_high_radiation: ctx.active_radiation_hazard,
                    electricity_after: ctx.agent_electricity_after,
                    clutch_electricity_threshold: ctx.clutch_electricity_threshold,
                };
                record_settled_service_fact(&mut state, &fact);
            }
            _ => {}
        }
    }
    state
}

/// Sanitize and validate an owner-private custom callsign.
///
/// Strips all Unicode control characters and trims surrounding whitespace.
/// Returns `Ok(None)` when empty after sanitization (clearing the callsign).
/// Rejects strings exceeding [`MAX_CUSTOM_CALLSIGN_SCALARS`] Unicode scalar values.
pub fn sanitize_custom_callsign(raw: &str) -> Result<Option<String>, WorldError> {
    let cleaned: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let scalar_count = trimmed.chars().count();
    if scalar_count > MAX_CUSTOM_CALLSIGN_SCALARS {
        return Err(WorldError::ResourceBalanceInvalid {
            reason: format!(
                "custom_callsign exceeds {MAX_CUSTOM_CALLSIGN_SCALARS} Unicode scalar values (got {scalar_count})"
            ),
        });
    }
    Ok(Some(trimmed.to_string()))
}

/// Live ownership tuple resolved from authoritative `WorldState` claim state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveAgentOwnershipV1 {
    pub owner_id: String,
    pub owner_generation: u64,
}

/// Persisted `owner_private` callsign record bound strictly to `(agent_id, owner_id, owner_generation)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateCallsignRecordV1 {
    pub agent_id: String,
    pub owner_id: String,
    pub owner_generation: u64,
    pub custom_callsign: String,
    pub updated_at_tick: u64,
}

/// Deterministic storage key binding a callsign record to `(agent_id, owner_generation)`.
pub fn callsign_storage_key(agent_id: &str, owner_generation: u64) -> String {
    format!("{agent_id}#{owner_generation}")
}

/// Audience classification for service record projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceRecordAudienceV1 {
    OwnerPrivate,
    PublicFeed,
    NonOwnerObserver,
    AsyncReliefEcho,
}

/// Projected service record view respecting strict `owner_private` callsign isolation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentServiceRecordViewV1 {
    pub agent_id: String,
    pub canonical_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_custom_callsign: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<ServiceBadgeV1>,
    pub badge_state: AgentServiceBadgeStateV1,
}

/// Persisted registry stored inside `WorldState::module_states` only when non-empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentServiceRecordRegistryV1 {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub badges_by_agent: BTreeMap<String, AgentServiceBadgeStateV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub callsigns_by_generation: BTreeMap<String, PrivateCallsignRecordV1>,
}

impl AgentServiceRecordRegistryV1 {
    /// Return `true` when the registry contains no persisted entries.
    pub fn is_empty(&self) -> bool {
        self.badges_by_agent.is_empty() && self.callsigns_by_generation.is_empty()
    }

    pub fn encode_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("AgentServiceRecordRegistryV1 serialization is infallible")
    }

    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes)
            .map_err(|err| format!("failed to decode AgentServiceRecordRegistryV1: {err}"))
    }
}

impl WorldState {
    /// Load [`AgentServiceRecordRegistryV1`] from `module_states`, returning empty default when absent.
    pub fn agent_service_record_registry(
        &self,
    ) -> Result<AgentServiceRecordRegistryV1, WorldError> {
        let Some(bytes) = self.module_states.get(AGENT_SERVICE_RECORD_STATE_KEY) else {
            return Ok(AgentServiceRecordRegistryV1::default());
        };
        AgentServiceRecordRegistryV1::decode_bytes(bytes)
            .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })
    }

    /// Persist [`AgentServiceRecordRegistryV1`] into `module_states`.
    ///
    /// Removes the key when empty so legacy snapshots remain byte-identical.
    pub fn store_agent_service_record_registry(
        &mut self,
        registry: &AgentServiceRecordRegistryV1,
    ) -> Vec<u8> {
        if registry.is_empty() {
            self.module_states.remove(AGENT_SERVICE_RECORD_STATE_KEY);
            return Vec::new();
        }
        let encoded = registry.encode_bytes();
        self.module_states
            .insert(AGENT_SERVICE_RECORD_STATE_KEY.to_string(), encoded.clone());
        encoded
    }

    /// Resolve the live `(owner_id, owner_generation)` for `agent_id` from authoritative claims.
    ///
    /// Returns `None` when `agent_id` has no active claim in `self.agent_claims`.
    pub fn resolve_live_agent_ownership(&self, agent_id: &str) -> Option<LiveAgentOwnershipV1> {
        let claim = self.agent_claims.get(agent_id)?;
        let owner_generation = claim
            .control_source
            .as_ref()
            .map(|src| src.acquisition_sequence)
            .or_else(|| {
                self.agent_claim_acquisition_sequences
                    .get(agent_id)
                    .copied()
            })
            .unwrap_or(0);
        Some(LiveAgentOwnershipV1 {
            owner_id: claim.claim_owner_id.clone(),
            owner_generation,
        })
    }

    /// Record a single settled service fact for its subject agent.
    pub fn record_agent_settled_service_fact(
        &mut self,
        fact: &SettledServiceFactV1,
    ) -> Result<AgentServiceBadgeStateV1, WorldError> {
        let mut registry = self.agent_service_record_registry()?;
        let entry = registry
            .badges_by_agent
            .entry(fact.agent_id().to_string())
            .or_default();
        record_settled_service_fact(entry, fact);
        let updated = entry.clone();
        self.store_agent_service_record_registry(&registry);
        Ok(updated)
    }

    /// Set or clear an agent's `owner_private` custom callsign.
    ///
    /// Only the live current owner of `agent_id` may set or clear its callsign.
    /// Bound strictly to `(agent_id, live.owner_id, live.owner_generation)`.
    pub fn set_agent_custom_callsign(
        &mut self,
        agent_id: &str,
        caller_owner_id: &str,
        raw_callsign: &str,
    ) -> Result<Option<String>, WorldError> {
        let Some(live) = self.resolve_live_agent_ownership(agent_id) else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("agent `{agent_id}` has no active claim owner"),
            });
        };
        if live.owner_id != caller_owner_id {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "caller `{caller_owner_id}` is not the live owner of agent `{agent_id}`"
                ),
            });
        }
        let sanitized = sanitize_custom_callsign(raw_callsign)?;
        let mut registry = self.agent_service_record_registry()?;
        let key = callsign_storage_key(agent_id, live.owner_generation);
        match &sanitized {
            Some(callsign) => {
                registry.callsigns_by_generation.insert(
                    key,
                    PrivateCallsignRecordV1 {
                        agent_id: agent_id.to_string(),
                        owner_id: live.owner_id,
                        owner_generation: live.owner_generation,
                        custom_callsign: callsign.clone(),
                        updated_at_tick: self.time,
                    },
                );
            }
            None => {
                registry.callsigns_by_generation.remove(&key);
            }
        }
        self.store_agent_service_record_registry(&registry);
        Ok(sanitized)
    }

    /// Project an agent's service record view under strict `owner_private` audience visibility.
    ///
    /// `visible_custom_callsign` is `Some(...)` ONLY when all three hold:
    /// 1. `caller_is_owner_private_audience == true`,
    /// 2. `caller_owner_id` matches the live current owner of `agent_id`, AND
    /// 3. the stored record's `(owner_id, owner_generation)` matches the current live pair.
    pub fn project_agent_service_record_for_audience(
        &self,
        agent_id: &str,
        canonical_label: &str,
        caller_owner_id: Option<&str>,
        caller_is_owner_private_audience: bool,
    ) -> AgentServiceRecordViewV1 {
        let registry = self.agent_service_record_registry().unwrap_or_default();
        let badge_state = registry
            .badges_by_agent
            .get(agent_id)
            .cloned()
            .unwrap_or_default();
        let badges = badge_state.to_badges();

        let visible_custom_callsign = if caller_is_owner_private_audience {
            match (caller_owner_id, self.resolve_live_agent_ownership(agent_id)) {
                (Some(caller), Some(live)) if caller == live.owner_id => {
                    let key = callsign_storage_key(agent_id, live.owner_generation);
                    registry
                        .callsigns_by_generation
                        .get(&key)
                        .filter(|record| {
                            record.agent_id == agent_id
                                && record.owner_id == live.owner_id
                                && record.owner_generation == live.owner_generation
                        })
                        .map(|record| record.custom_callsign.clone())
                }
                _ => None,
            }
        } else {
            None
        };

        AgentServiceRecordViewV1 {
            agent_id: agent_id.to_string(),
            canonical_label: canonical_label.to_string(),
            visible_custom_callsign,
            badges,
            badge_state,
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
mod tests;
