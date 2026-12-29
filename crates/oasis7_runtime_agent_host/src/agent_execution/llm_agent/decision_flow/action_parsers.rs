use super::{LlmDecisionPayload, LlmSocialStakePayload, parse_owner_spec, parse_resource_kind};
use oasis7_simulator::{Action, ModuleInstallTarget, PPM_BASE, PowerOrderSide, ResourceOwner};
use oasis7_simulator::{SocialAdjudicationDecision, SocialStake};
use std::collections::{BTreeMap, BTreeSet};

#[path = "action_parsers_core.rs"]
mod core;
#[path = "action_parsers_institutions.rs"]
mod institutions;
#[cfg(test)]
#[path = "action_parsers_institutions_tests.rs"]
mod institutions_tests;
#[path = "action_parsers_support.rs"]
mod support;

pub use core::parse_site_beacon_runtime_action;
use support::*;

pub(super) fn parse_market_or_social_action(
    decision: &str,
    parsed: &LlmDecisionPayload,
    agent_id: &str,
) -> Option<Result<Action, String>> {
    // Only an unrecognized name falls through. A known action owns its errors.
    core::parse_action(decision, parsed, agent_id)
        .or_else(|| institutions::parse_action(decision, parsed, agent_id))
}
