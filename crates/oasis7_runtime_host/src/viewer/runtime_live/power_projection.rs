use crate::runtime::{M1_POWER_STORAGE_CAPACITY, M1_STORAGE_POWER_MODULE_ID, WorldState};
use oasis7_simulator::{AgentPowerStatus, PowerConfig};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
struct RuntimeStoragePowerState {
    #[serde(default)]
    agents: BTreeMap<String, RuntimeStoragePowerAgentState>,
}

#[derive(Debug, Clone, Deserialize)]
struct RuntimeStoragePowerAgentState {
    level: i64,
}

/// Project the optional, persisted M1 storage-power reducer state into the
/// simulator compatibility model. The reducer is the only source of truth
/// here: resource balances are intentionally not used as a power fallback.
pub(super) fn runtime_storage_power_statuses(
    state: &WorldState,
) -> BTreeMap<String, AgentPowerStatus> {
    let mut statuses = BTreeMap::new();
    let config = PowerConfig::default();
    for power_state in storage_power_states(state) {
        for (agent_id, agent_state) in power_state.agents {
            if let Some(status) = storage_power_status(agent_state.level, &config) {
                statuses.entry(agent_id).or_insert(status);
            }
        }
    }
    statuses
}

/// Select only the requester's first valid reading in the same order as
/// the complete projection. Agent::new defaults power if no reading exists.
pub(super) fn runtime_agent_power(state: &WorldState, agent_id: &str) -> AgentPowerStatus {
    let config = PowerConfig::default();
    storage_power_states(state)
        .find_map(|module| storage_power_status(module.agents.get(agent_id)?.level, &config))
        .unwrap_or_default()
}

fn storage_power_status(level: i64, config: &PowerConfig) -> Option<AgentPowerStatus> {
    // A malformed or future-version reducer state must not fabricate
    // a shutdown/over-capacity status in the compatibility snapshot.
    if !(0..=M1_POWER_STORAGE_CAPACITY).contains(&level) {
        return None;
    }
    let mut status = AgentPowerStatus::new(M1_POWER_STORAGE_CAPACITY, level);
    status.update_state(config);
    Some(status)
}

fn storage_power_states(state: &WorldState) -> impl Iterator<Item = RuntimeStoragePowerState> + '_ {
    let mut state_keys = state
        .module_instances
        .iter()
        .filter(|(_, instance)| instance.active && instance.module_id == M1_STORAGE_POWER_MODULE_ID)
        .map(|(instance_id, _)| instance_id.as_str())
        .collect::<Vec<_>>();
    if state_keys.is_empty() && state.module_states.contains_key(M1_STORAGE_POWER_MODULE_ID) {
        state_keys.push(M1_STORAGE_POWER_MODULE_ID);
    }
    state_keys.sort_unstable();

    state_keys
        .into_iter()
        .filter_map(move |key| serde_cbor::from_slice(state.module_states.get(key)?).ok())
}
