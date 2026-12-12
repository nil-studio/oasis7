//! Original post-DTO scope order over complete borrowed/owned domain values.
//! Construction and error ownership remain the source callbacks' obligations.
use crate::CapabilityAgentIdentity;
use crate::world::ResolvedAgentOwnerV1;
use oasis7_agent_api::RuntimeBindingV1;
use oasis7_client_api::safe_alternative::SafeAlternativeCommandV1;
use serde_json::Value;
use std::borrow::Borrow;

#[derive(Debug)]
pub(in crate::world) enum ScopeFailure<E> {
    Rejected(E),
    Source(E),
}

pub(in crate::world) struct ScopeGetters<I, B, O, M, A, K, P, F, D> {
    pub identity: I,
    pub binding: B,
    pub owner: O,
    pub module_instances: M,
    pub active_modules: A,
    pub owner_key: K,
    pub position_equal: P,
    pub forbidden_location: F,
    pub literal_failure: D,
}

pub(in crate::world) fn run_scope<I, B, O, K, E, FI, FB, FO, FM, FA, FK, FP, FF, FD>(
    record: &Value,
    candidate: &Value,
    command: &SafeAlternativeCommandV1,
    now: u64,
    getters: ScopeGetters<FI, FB, FO, FM, FA, FK, FP, FF, FD>,
) -> Result<(), ScopeFailure<E>>
where
    I: Borrow<CapabilityAgentIdentity>,
    B: Borrow<RuntimeBindingV1>,
    O: Borrow<ResolvedAgentOwnerV1>,
    K: AsRef<str>,
    FI: FnOnce(&str) -> Result<I, E>,
    FB: FnOnce() -> Result<B, E>,
    FO: FnOnce(&str) -> Result<O, E>,
    FM: FnOnce() -> Result<usize, E>,
    FA: FnOnce() -> Result<usize, E>,
    FK: FnOnce(&str) -> Result<Option<K>, E>,
    FP: FnOnce(&str, &Value) -> Result<bool, E>,
    FF: FnOnce(&Value) -> Result<bool, E>,
    FD: FnOnce(&'static str) -> E,
{
    // Keep complete owners alive through every subsequent comparison and the
    // creation of the first error. Borrow never substitutes a partial identity.
    let identity_owner = (getters.identity)(&command.agent_id).map_err(ScopeFailure::Source)?;
    let binding_owner = (getters.binding)().map_err(ScopeFailure::Source)?;
    let owner_owner = (getters.owner)(&command.agent_id).map_err(ScopeFailure::Source)?;
    let identity: &CapabilityAgentIdentity = identity_owner.borrow();
    let binding: &RuntimeBindingV1 = binding_owner.borrow();
    let owner: &ResolvedAgentOwnerV1 = owner_owner.borrow();
    if (getters.module_instances)().map_err(ScopeFailure::Source)? != 0
        || (getters.active_modules)().map_err(ScopeFailure::Source)? != 0
    {
        return Err(ScopeFailure::Rejected((getters.literal_failure)(
            "evaluation_unavailable",
        )));
    }
    if identity.owner_binding != command.owner_binding
        || identity.generation != command.owner_generation
        || owner.player_id != command.owner_binding
        || (getters.owner_key)(&command.agent_id)
            .map_err(ScopeFailure::Source)?
            .as_ref()
            .map(|key| <K as AsRef<str>>::as_ref(key))
            != record["owner_public_key"].as_str()
        || binding.world_id != command.world_id
        || binding.branch_id != command.branch_id
        || binding.reorg_epoch != command.reorg_epoch
        || !(getters.position_equal)(&command.agent_id, &record["initial_position"])
            .map_err(ScopeFailure::Source)?
        || (getters.forbidden_location)(candidate).map_err(ScopeFailure::Source)?
    {
        return Err(ScopeFailure::Rejected((getters.literal_failure)(
            "authority_changed",
        )));
    }
    if now >= record["valid_until_tick"].as_u64().unwrap_or(0) || candidate["cost_upper_bound"] != 0
    {
        return Err(ScopeFailure::Rejected((getters.literal_failure)(
            "candidate_stale",
        )));
    }
    Ok(())
}

#[cfg(test)]
#[path = "paged_tick_safe_alternative_scope_tests.rs"]
mod tests;
