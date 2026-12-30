use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox,
};

use super::super::{
    ActionEnvelope, ActionOverrideRecord, CausedBy, ModuleSubscriptionStage, ResourceDelta,
    RuleDecision, RuleDecisionMergeError, RuleDecisionRecord, RuleVerdict, WorldError,
    WorldEventBody, WorldEventId, merge_rule_decisions,
};
use super::World;
use super::module_routing_runtime::MovementRulePhase;

#[path = "scalar_rule_group.rs"]
pub(in crate::world) mod scalar_rule_group;

// keep(dead_code): retains canonical factory-wear plan builders and shadow helpers alongside live adapter
#[allow(dead_code)]
#[path = "factory_wear_rule_adapter.rs"]
pub(in crate::world) mod factory_wear_rule_adapter;

// keep(dead_code): retains canonical transit-loss plan builders and shadow helpers alongside live adapter
#[allow(dead_code)]
#[path = "transit_loss_rule_adapter.rs"]
pub(in crate::world) mod transit_loss_rule_adapter;

const RULE_DECISION_EMIT_KIND: &str = "rule.decision";

struct CapturedOutput {
    module_id: String,
    trace_id: String,
    output: ModuleOutput,
}

struct CapturingSandbox<'a> {
    inner: &'a mut dyn ModuleSandbox,
    outputs: Vec<CapturedOutput>,
}

impl<'a> CapturingSandbox<'a> {
    fn new(inner: &'a mut dyn ModuleSandbox) -> Self {
        Self {
            inner,
            outputs: Vec::new(),
        }
    }
}

impl<'a> ModuleSandbox for CapturingSandbox<'a> {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        let result = self.inner.call(request);
        if let Ok(output) = &result {
            self.outputs.push(CapturedOutput {
                module_id: request.module_id.clone(),
                trace_id: request.trace_id.clone(),
                output: output.clone(),
            });
        }
        result
    }
}

impl World {
    // ---------------------------------------------------------------------
    // Rule decision audit helpers
    // ---------------------------------------------------------------------

    pub fn record_rule_decision(
        &mut self,
        record: RuleDecisionRecord,
        caused_by: Option<CausedBy>,
    ) -> Result<WorldEventId, WorldError> {
        self.append_event(WorldEventBody::RuleDecisionRecorded(record), caused_by)
    }

    pub fn record_action_override(
        &mut self,
        record: ActionOverrideRecord,
        caused_by: Option<CausedBy>,
    ) -> Result<WorldEventId, WorldError> {
        self.append_event(WorldEventBody::ActionOverridden(record), caused_by)
    }

    pub(super) fn evaluate_rule_decisions(
        &mut self,
        envelope: &ActionEnvelope,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<(RuleDecision, Option<ResourceDelta>), WorldError> {
        if matches!(envelope.action, super::super::Action::MoveAgent { .. }) {
            let general =
                self.evaluate_rule_decision_phase(envelope, MovementRulePhase::General, sandbox)?;
            let mut priced = envelope.clone();
            if general.verdict == RuleVerdict::Modify
                && let Some(action) = general.override_action.clone()
            {
                priced.action = action;
            }
            let pricing =
                self.evaluate_rule_decision_phase(&priced, MovementRulePhase::Pricing, sandbox)?;
            let rejection_cost = general.cost.clone();
            let decision = self.merge_action_rule_decisions(envelope.id, vec![general, pricing])?;
            return Ok((decision, Some(rejection_cost)));
        }
        self.evaluate_rule_decision_phase(envelope, MovementRulePhase::All, sandbox)
            .map(|decision| (decision, None))
    }

    fn evaluate_rule_decision_phase(
        &mut self,
        envelope: &ActionEnvelope,
        phase: MovementRulePhase,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<RuleDecision, WorldError> {
        let mut capture = CapturingSandbox::new(sandbox);
        self.route_movement_preaction_phase(envelope, phase, &mut capture)?;

        let mut decisions = Vec::new();
        for output in capture.outputs {
            if let Some(decision) = self.extract_rule_decision(
                &output,
                envelope.id,
                ModuleSubscriptionStage::PreAction,
            )? {
                let record = RuleDecisionRecord {
                    action_id: envelope.id,
                    module_id: output.module_id.clone(),
                    stage: ModuleSubscriptionStage::PreAction,
                    verdict: decision.verdict,
                    override_action: decision.override_action.clone(),
                    cost: decision.cost.clone(),
                    notes: decision.notes.clone(),
                };
                self.record_rule_decision(record, Some(CausedBy::Action(envelope.id)))?;
                decisions.push(decision);
            }
        }

        self.merge_action_rule_decisions(envelope.id, decisions)
    }

    fn merge_action_rule_decisions(
        &self,
        action_id: u64,
        decisions: Vec<RuleDecision>,
    ) -> Result<RuleDecision, WorldError> {
        match merge_rule_decisions(action_id, decisions) {
            Ok(merged) => Ok(merged),
            Err(err) => Ok(RuleDecision {
                action_id,
                verdict: RuleVerdict::Deny,
                override_action: None,
                cost: ResourceDelta::default(),
                notes: vec![format_rule_merge_error(&err)],
            }),
        }
    }

    fn extract_rule_decision(
        &mut self,
        output: &CapturedOutput,
        action_id: u64,
        stage: ModuleSubscriptionStage,
    ) -> Result<Option<RuleDecision>, WorldError> {
        let mut decision: Option<RuleDecision> = None;
        for emit in &output.output.emits {
            if emit.kind != RULE_DECISION_EMIT_KIND {
                continue;
            }
            if decision.is_some() {
                return self.module_output_invalid(
                    output,
                    format!("multiple rule decisions emitted for stage {stage:?}"),
                );
            }
            let parsed: RuleDecision =
                match oasis7_world_state::rules::decode_rule_decision_value(&emit.payload) {
                    Ok(parsed) => parsed,
                    Err(err) => {
                        return self.module_output_invalid(
                            output,
                            format!("rule decision decode failed: {err}"),
                        );
                    }
                };
            if parsed.action_id != action_id {
                return self.module_output_invalid(
                    output,
                    format!(
                        "rule decision action_id mismatch expected {action_id} got {}",
                        parsed.action_id
                    ),
                );
            }
            decision = Some(parsed);
        }
        Ok(decision)
    }

    fn module_output_invalid(
        &mut self,
        output: &CapturedOutput,
        detail: String,
    ) -> Result<Option<RuleDecision>, WorldError> {
        let failure = ModuleCallFailure {
            module_id: output.module_id.clone(),
            trace_id: output.trace_id.clone(),
            code: ModuleCallErrorCode::InvalidOutput,
            detail,
        };
        self.append_event(WorldEventBody::ModuleCallFailed(failure.clone()), None)?;
        Err(WorldError::ModuleCallFailed {
            module_id: failure.module_id,
            trace_id: failure.trace_id,
            code: failure.code,
            detail: failure.detail,
        })
    }
}

pub(super) fn format_rule_merge_error(err: &RuleDecisionMergeError) -> String {
    with_rule_merge_error_format(err, |args| args.to_string())
}

pub(super) fn with_rule_merge_error_format<T>(
    err: &RuleDecisionMergeError,
    consume: impl FnOnce(std::fmt::Arguments<'_>) -> T,
) -> T {
    match err {
        RuleDecisionMergeError::ActionIdMismatch { expected, got } => consume(format_args!(
            "rule decision action_id mismatch expected {expected} got {got}"
        )),
        RuleDecisionMergeError::MissingOverride { action_id } => consume(format_args!(
            "rule decision missing override for action {action_id}"
        )),
        RuleDecisionMergeError::ConflictingOverride { action_id } => consume(format_args!(
            "rule decision conflicting override for action {action_id}"
        )),
        RuleDecisionMergeError::CostOverflow {
            action_id,
            kind,
            current,
            delta,
        } => consume(format_args!(
            "rule decision cost overflow for action {action_id}: kind={kind:?} current={current} delta={delta}"
        )),
    }
}

#[cfg(test)]
mod borrowed_rule_consumer_tests {
    use super::*;
    use oasis7_wasm_abi::ModuleEmit;
    use serde_json::{Value, json};

    fn output(payloads: Vec<Value>) -> CapturedOutput {
        CapturedOutput {
            module_id: "rule-json-oracle".into(),
            trace_id: "original-trace".into(),
            output: ModuleOutput {
                new_state: None,
                effects: Vec::new(),
                emits: payloads
                    .into_iter()
                    .map(|payload| ModuleEmit {
                        kind: RULE_DECISION_EMIT_KIND.into(),
                        payload,
                    })
                    .collect(),
                tick_lifecycle: None,
                output_bytes: 0,
            },
        }
    }

    #[test]
    fn borrowed_rule_consumer_preserves_failure_priority_and_original_audit() {
        let valid = json!({"action_id":7,"verdict":"allow"});
        let invalid = json!({"action_id":99,"verdict":7,"cost":{"entries":false}});
        let old_error = serde_json::from_value::<RuleDecision>(invalid.clone()).unwrap_err();
        let cases = [
            (
                vec![invalid.clone(), valid.clone()],
                format!("rule decision decode failed: {old_error}"),
            ),
            (
                vec![valid.clone(), invalid],
                "multiple rule decisions emitted for stage PreAction".into(),
            ),
            (
                vec![json!({"action_id":99,"verdict":"allow"}), valid],
                "rule decision action_id mismatch expected 7 got 99".into(),
            ),
        ];
        for (payloads, detail) in cases {
            let mut world = World::new();
            let before = world.journal().events.len();
            let output = output(payloads);
            let original = output.output.clone();
            let error = world
                .extract_rule_decision(&output, 7, ModuleSubscriptionStage::PreAction)
                .unwrap_err();
            assert!(matches!(error, WorldError::ModuleCallFailed {
                module_id, trace_id, code: ModuleCallErrorCode::InvalidOutput, detail: actual
            } if module_id == output.module_id && trace_id == output.trace_id && actual == detail));
            assert_eq!(output.output, original);
            assert_eq!(world.journal().events.len(), before + 1);
            let audit = &world.journal().events[before];
            assert_eq!(audit.caused_by, None);
            assert_eq!(
                audit.body,
                WorldEventBody::ModuleCallFailed(ModuleCallFailure {
                    module_id: output.module_id,
                    trace_id: output.trace_id,
                    code: ModuleCallErrorCode::InvalidOutput,
                    detail,
                })
            );
        }
    }

    #[test]
    fn borrowed_rule_consumer_preserves_success_and_ignores_unrelated_emit() {
        let mut world = World::new();
        let before = world.journal().events.len();
        let payload = json!({"action_id":7,"verdict":"modify","override_action":{
            "type":"MoveAgent","data":{"agent_id":"agent","to":{"x_cm":1.0,"y_cm":2,"z_cm":3}}
        },"notes":["legacy"]});
        let expected = serde_json::from_value::<RuleDecision>(payload.clone()).unwrap();
        let mut output = output(vec![payload]);
        output.output.emits.insert(
            0,
            ModuleEmit {
                kind: "unrelated".into(),
                payload: Value::Null,
            },
        );
        assert_eq!(
            world
                .extract_rule_decision(&output, 7, ModuleSubscriptionStage::PreAction)
                .unwrap(),
            Some(expected)
        );
        assert_eq!(world.journal().events.len(), before);
    }
}
