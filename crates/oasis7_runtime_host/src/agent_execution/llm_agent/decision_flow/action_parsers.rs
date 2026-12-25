use super::{LlmDecisionPayload, LlmSocialStakePayload, parse_owner_spec, parse_resource_kind};
use oasis7_simulator::{Action, ModuleInstallTarget, PPM_BASE, PowerOrderSide, ResourceOwner};
use oasis7_simulator::{SocialAdjudicationDecision, SocialStake};
use std::collections::{BTreeMap, BTreeSet};

#[path = "action_parsers_core.rs"]
mod core;
#[path = "action_parsers_support.rs"]
mod support;

pub(super) use core::parse_market_or_social_action;
#[allow(unused_imports)]
pub(super) use core::parse_site_beacon_runtime_action;
use support::*;
