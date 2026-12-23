use super::super::*;
use super::pos;
use oasis7_agent_api::world_action::ResourceKind;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "gameplay_protocol_core.rs"]
mod core;
#[path = "gameplay_protocol_core_governance_and_war_lifecycle.rs"]
mod core_governance_and_war_lifecycle;
#[path = "gameplay_protocol_regressions.rs"]
mod regressions;
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[path = "gameplay_protocol_sandbox.rs"]
mod sandbox;

pub(in crate::tests) use core::authorize_policy_update;
use core::{
    advance_until_auto_crisis, assert_latest_rule_denied_contains, last_domain_event,
    local_guardians, open_governance_proposal, register_agents, seed_war_ready_resources,
    set_agent_resources,
};

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
use sandbox::GameplayDirectiveSandbox;
