//! External consumer probe: real dependency feature unification, real public
//! SnapshotView Action API, and source reads/charges observed around that call.
#[cfg(test)]
use oasis7_world_state as task_terminal_v2;
#[cfg(test)]
use oasis7_world_state::{
    agent_cell, agent_state, capability_authorization, effect, events, gameplay_state, governance,
    main_token, manifest, policy, rules, service_admission, snapshot, state, types, world_event,
};
#[cfg(test)]
mod constructions;
#[cfg(test)]
mod tests;

// Same independent legacy Rule oracles under each real dependency-feature
// unification. The existing test-private `rules` import supplies the public API.
#[cfg(test)]
#[path = "../../../../../../crates/oasis7_world_state_owned_graph/src/rule_json_reader/contract_tests.rs"]
mod rule_contract_tests;
