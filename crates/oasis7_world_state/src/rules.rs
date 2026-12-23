//! Rule decision re-exports and bounded JSON reader (`P4-D` records in `oasis7_world_state_records`).

pub use oasis7_world_state_records::rules::{
    ActionOverrideRecord, ResourceBalanceError, ResourceDelta, ResourceDeltaOverflowError,
    RuleDecision, RuleDecisionRecord, RuleVerdict,
};

#[path = "rule_json_reader/mod.rs"]
mod json_reader;
pub(crate) use json_reader::prepare_rule_json_diagnostic;
pub use json_reader::{
    OwnedRuleJsonError, OwnedTickRuleDecision, OwnedTickSafeAlternativeCommand,
    TickRuleDecodeFailure,
};

/// Decode the original RuleDecision JSON representation without cloning its source payload.
pub fn decode_rule_decision_value(
    value: &serde_json::Value,
) -> Result<RuleDecision, serde_json::Error> {
    json_reader::decode(value)
}
