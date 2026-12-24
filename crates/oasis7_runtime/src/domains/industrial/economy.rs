//! Module-backed industrial action evaluation, product module resolution, and WASM call execution.

use std::collections::BTreeMap;

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{
    FactoryBuildDecision, FactoryBuildRequest, MaterialStack, ProductValidationDecision,
    ProductValidationRequest, RecipeExecutionPlan, RecipeExecutionRequest,
};
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallErrorCode, ModuleCallFailure, ModuleCallInput, ModuleCallOrigin,
    ModuleContext, ModuleKind, ModuleOutput, ModuleSandbox,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::World;
pub(crate) use super::economy_scheduling::{
    ProductionQueuePriority, bottleneck_low_stock_threshold, charge_factory_build_priority,
    charge_recipe_priority, factory_build_priority, factory_depreciation,
    production_priority_from_role_tag, recipe_priority,
};
use crate::util::{hash_json, to_canonical_cbor};
use crate::{
    Action, ActionEnvelope, ActionId, DomainEvent, M4_PRODUCT_ALLOY_PLATE_MODULE_ID,
    M4_PRODUCT_CONTROL_CHIP_MODULE_ID, M4_PRODUCT_FACTORY_CORE_MODULE_ID,
    M4_PRODUCT_IRON_INGOT_MODULE_ID, M4_PRODUCT_LOGISTICS_DRONE_MODULE_ID,
    M4_PRODUCT_MODULE_RACK_MODULE_ID, M4_PRODUCT_MOTOR_MODULE_ID, M4_PRODUCT_SENSOR_PACK_MODULE_ID,
    MaterialLedgerId, ModuleRole, RejectReason, WorldError, WorldEventBody,
};

pub(crate) const FACTORY_BUILD_DECISION_EMIT_KIND: &str = "economy.factory_build_decision";
pub(crate) const RECIPE_EXECUTION_PLAN_EMIT_KIND: &str = "economy.recipe_execution_plan";
pub(crate) const PRODUCT_VALIDATION_EMIT_KIND: &str = "economy.product_validation";

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ProductValidationModuleCallRequest {
    pub(crate) product_id: String,
    pub(crate) stack: MaterialStack,
    pub(crate) deterministic_seed: u64,
    pub(crate) kind: String,
    pub(crate) amount: i64,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Action resolution variants preserve the existing runtime error/API shape; boxing would change callers."
)]
pub(crate) enum EconomyActionResolution {
    Resolved(Action),
    Rejected(RejectReason),
}

pub(crate) fn decode_emit<T: DeserializeOwned>(
    output: &ModuleOutput,
    expected_emit_kind: &str,
) -> Result<T, String> {
    let mut matches = output
        .emits
        .iter()
        .filter(|emit| emit.kind == expected_emit_kind);
    let Some(first) = matches.next() else {
        return Err(format!(
            "missing {expected_emit_kind} emit in module output"
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "multiple {expected_emit_kind} emits in module output"
        ));
    }
    serde_json::from_value(first.payload.clone())
        .map_err(|err| format!("decode {expected_emit_kind} failed: {err}"))
}

impl World {
    // ---------------------------------------------------------------------
    // Economy runtime helpers
    // ---------------------------------------------------------------------

    pub fn pending_factory_builds_len(&self) -> usize {
        self.state.pending_factory_builds.len()
    }

    pub fn pending_recipe_jobs_len(&self) -> usize {
        self.state.pending_recipe_jobs.len()
    }

    pub fn has_factory(&self, factory_id: &str) -> bool {
        self.state.factories.contains_key(factory_id)
    }

    pub(crate) fn factory_owner_rejection(
        &self,
        requester_agent_id: &str,
        factory_id: &str,
    ) -> Option<RejectReason> {
        self.state.factories.get(factory_id).and_then(|factory| {
            (factory.builder_agent_id != requester_agent_id).then(|| RejectReason::RuleDenied {
                notes: vec![format!(
                    "schedule recipe requester is not factory builder: factory_id={factory_id} requester={requester_agent_id} builder={}",
                    factory.builder_agent_id
                )],
            })
        })
    }

    pub(crate) fn resolve_module_backed_economy_action(
        &mut self,
        envelope: &ActionEnvelope,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<EconomyActionResolution, WorldError> {
        match &envelope.action {
            Action::BuildFactoryWithModule {
                builder_agent_id,
                site_id,
                module_id,
                spec,
            } => {
                if let Some(reason) = self.validate_module_backed_factory_admission(
                    envelope.id,
                    builder_agent_id,
                    site_id,
                    module_id,
                    spec,
                )? {
                    return Ok(EconomyActionResolution::Rejected(reason));
                }
                let preferred_ledger = MaterialLedgerId::agent(builder_agent_id.clone());
                let request_ledger = preferred_ledger;
                let request = FactoryBuildRequest {
                    factory_id: spec.factory_id.clone(),
                    site_id: site_id.clone(),
                    builder: builder_agent_id.clone(),
                    available_inputs: spec
                        .build_cost
                        .iter()
                        .map(|stack| {
                            MaterialStack::new(
                                stack.kind.clone(),
                                self.ledger_material_balance(&request_ledger, stack.kind.as_str()),
                            )
                        })
                        .collect(),
                    available_inputs_by_ledger: Some(self.material_stacks_by_ledger()),
                    available_power: self
                        .agent_resource_balance(builder_agent_id, ResourceKind::Electricity)
                        .unwrap_or(0),
                };
                let mut module_staged = self.clone();
                let decision = module_staged.evaluate_factory_build_with_module(
                    module_id.as_str(),
                    envelope.id,
                    &request,
                    sandbox,
                )?;
                let resolved_spec =
                    match super::industrial_factory_decision::interpret_factory_build_decision(
                        spec, decision,
                    ) {
                        super::industrial_factory_decision::FactoryBuildModuleOutcome::Rejected(
                            reason,
                        ) => return Ok(EconomyActionResolution::Rejected(reason)),
                        super::industrial_factory_decision::FactoryBuildModuleOutcome::CandidateSpec(
                            resolved_spec,
                        ) => resolved_spec,
                    };

                if let WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) =
                    module_staged.build_factory_to_event(
                        envelope.id,
                        builder_agent_id,
                        site_id,
                        &resolved_spec,
                        true,
                    )?
                {
                    return Ok(EconomyActionResolution::Rejected(reason));
                }
                *self = module_staged;

                Ok(EconomyActionResolution::Resolved(Action::BuildFactory {
                    builder_agent_id: builder_agent_id.clone(),
                    site_id: site_id.clone(),
                    spec: resolved_spec,
                }))
            }
            Action::ScheduleRecipeWithModule {
                requester_agent_id,
                factory_id,
                recipe_id,
                module_id,
                desired_batches,
                deterministic_seed,
            } => {
                if !self.state.agents.contains_key(requester_agent_id) {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::AgentNotFound {
                            agent_id: requester_agent_id.clone(),
                        },
                    ));
                }
                let Some(factory) = self.state.factories.get(factory_id) else {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::FactoryNotFound {
                            factory_id: factory_id.clone(),
                        },
                    ));
                };
                if let Some(reason) = self.factory_owner_rejection(requester_agent_id, factory_id) {
                    return Ok(EconomyActionResolution::Rejected(reason));
                }
                if module_id.trim().is_empty() {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::RuleDenied {
                            notes: vec!["recipe module_id cannot be empty".to_string()],
                        },
                    ));
                }
                if *desired_batches == 0 {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::RuleDenied {
                            notes: vec!["desired_batches must be > 0".to_string()],
                        },
                    ));
                }
                let preferred_ledger = factory.input_ledger.clone();
                let available_inputs = self.ledger_material_stacks(&preferred_ledger);

                let request = RecipeExecutionRequest {
                    recipe_id: recipe_id.clone(),
                    factory_id: factory_id.clone(),
                    desired_batches: *desired_batches,
                    available_inputs,
                    available_inputs_by_ledger: Some(self.material_stacks_by_ledger()),
                    available_power: self
                        .state
                        .agents
                        .get(&factory.builder_agent_id)
                        .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
                        .unwrap_or(0),
                    deterministic_seed: *deterministic_seed,
                };
                let plan = self.evaluate_recipe_with_module(
                    module_id.as_str(),
                    envelope.id,
                    &request,
                    sandbox,
                )?;

                Ok(
                    super::industrial_recipe_decision::interpret_recipe_execution_plan(
                        requester_agent_id,
                        factory_id,
                        recipe_id,
                        *desired_batches,
                        plan,
                    ),
                )
            }
            Action::ValidateProductWithModule {
                requester_agent_id,
                module_id,
                stack,
                deterministic_seed,
            } => {
                if !self.state.agents.contains_key(requester_agent_id) {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::AgentNotFound {
                            agent_id: requester_agent_id.clone(),
                        },
                    ));
                }
                if module_id.trim().is_empty() {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::RuleDenied {
                            notes: vec!["product module_id cannot be empty".to_string()],
                        },
                    ));
                }
                if stack.amount <= 0 {
                    return Ok(EconomyActionResolution::Rejected(
                        RejectReason::RuleDenied {
                            notes: vec!["product stack amount must be > 0".to_string()],
                        },
                    ));
                }
                let request = ProductValidationRequest {
                    product_id: stack.kind.clone(),
                    stack: stack.clone(),
                    deterministic_seed: *deterministic_seed,
                };
                let decision = self.evaluate_product_with_module(
                    module_id.as_str(),
                    envelope.id,
                    None,
                    &request,
                    sandbox,
                )?;
                Ok(
                    super::industrial_product_decision::interpret_product_validation_decision(
                        requester_agent_id,
                        module_id,
                        stack,
                        decision,
                    ),
                )
            }
            _ => Ok(EconomyActionResolution::Resolved(envelope.action.clone())),
        }
    }

    fn evaluate_factory_build_with_module(
        &mut self,
        module_id: &str,
        action_id: ActionId,
        request: &FactoryBuildRequest,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<FactoryBuildDecision, WorldError> {
        let trace_id = format!("action-{action_id}-{module_id}-factory");
        let output = self.execute_economy_module_call(module_id, &trace_id, request, sandbox)?;
        match super::industrial_factory_decision::decode_factory_build_decision(&output) {
            Ok(decision) => Ok(decision),
            Err(detail) => self.economy_module_output_invalid(module_id, &trace_id, &detail),
        }
    }

    fn evaluate_recipe_with_module(
        &mut self,
        module_id: &str,
        action_id: ActionId,
        request: &RecipeExecutionRequest,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<RecipeExecutionPlan, WorldError> {
        let trace_id = format!("action-{action_id}-{module_id}-recipe");
        let output = self.execute_economy_module_call(module_id, &trace_id, request, sandbox)?;
        match super::industrial_recipe_decision::decode_recipe_execution_plan(&output) {
            Ok(plan) => Ok(plan),
            Err(detail) => self.economy_module_output_invalid(module_id, &trace_id, &detail),
        }
    }

    pub(super) fn evaluate_product_with_module(
        &mut self,
        module_id: &str,
        action_id: ActionId,
        validation_index: Option<usize>,
        request: &ProductValidationRequest,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ProductValidationDecision, WorldError> {
        let trace_id = validation_index.map_or_else(
            || format!("action-{action_id}-{module_id}-product"),
            |index| format!("action-{action_id}-{module_id}-product-{index}"),
        );
        // Keep backward compatibility for product modules that decode legacy stack-only payloads.
        let wire_request = ProductValidationModuleCallRequest {
            product_id: request.product_id.clone(),
            stack: request.stack.clone(),
            deterministic_seed: request.deterministic_seed,
            kind: request.stack.kind.clone(),
            amount: request.stack.amount,
        };
        let output =
            self.execute_economy_module_call(module_id, &trace_id, &wire_request, sandbox)?;
        match super::industrial_product_decision::decode_product_validation_decision(&output) {
            Ok(decision) => Ok(decision),
            Err(detail) => self.economy_module_output_invalid(module_id, &trace_id, &detail),
        }
    }

    pub(crate) fn resolve_product_module_for_stack(&self, product_kind: &str) -> Option<String> {
        self.resolve_product_module_for_stack_ref(product_kind)
            .map(str::to_owned)
    }

    pub(crate) fn resolve_product_module_for_stack_ref(&self, product_kind: &str) -> Option<&str> {
        if let Some(module_id) = Self::builtin_product_module_for_kind(product_kind)
            && self.module_registry.active.contains_key(module_id)
        {
            return Some(module_id);
        }
        self.module_registry
            .active
            .keys()
            .find(|id| Self::product_module_matches(id, product_kind))
            .map(String::as_str)
    }

    pub(crate) fn product_module_matches(id: &str, product_kind: &str) -> bool {
        id.contains(".product.")
            && id
                .strip_suffix(product_kind)
                .is_some_and(|prefix| prefix.ends_with('.'))
    }

    pub(crate) fn builtin_product_module_for_kind(product_kind: &str) -> Option<&'static str> {
        match product_kind {
            "iron_ingot" => Some(M4_PRODUCT_IRON_INGOT_MODULE_ID),
            "alloy_plate" => Some(M4_PRODUCT_ALLOY_PLATE_MODULE_ID),
            "control_chip" => Some(M4_PRODUCT_CONTROL_CHIP_MODULE_ID),
            "motor_mk1" => Some(M4_PRODUCT_MOTOR_MODULE_ID),
            "logistics_drone" => Some(M4_PRODUCT_LOGISTICS_DRONE_MODULE_ID),
            "sensor_pack" => Some(M4_PRODUCT_SENSOR_PACK_MODULE_ID),
            "module_rack" => Some(M4_PRODUCT_MODULE_RACK_MODULE_ID),
            "factory_core" => Some(M4_PRODUCT_FACTORY_CORE_MODULE_ID),
            _ => None,
        }
    }

    fn execute_economy_module_call<T: Serialize>(
        &mut self,
        module_id: &str,
        trace_id: &str,
        request: &T,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let manifest = self.active_module_manifest(module_id)?.clone();
        let world_config_hash = self.current_manifest_hash()?;
        let module_manifest_hash = hash_json(&manifest)?;
        let action_bytes = to_canonical_cbor(request)?;
        let ctx = ModuleContext {
            v: "wasm-1".to_string(),
            module_id: module_id.to_string(),
            trace_id: trace_id.to_string(),
            time: self.state.time,
            origin: ModuleCallOrigin {
                kind: "action".to_string(),
                id: trace_id.to_string(),
            },
            caller: ModuleCallCaller::LegacyUnspecified,
            limits: manifest.limits.clone(),
            stage: Some("economy_action".to_string()),
            world_config_hash: Some(world_config_hash.clone()),
            manifest_hash: Some(module_manifest_hash),
            journal_height: Some(self.journal.events.len() as u64),
            module_version: Some(manifest.version.clone()),
            module_kind: Some(match manifest.kind {
                ModuleKind::Reducer => "reducer".to_string(),
                ModuleKind::Pure => "pure".to_string(),
            }),
            module_role: Some(match manifest.role {
                ModuleRole::Rule => "rule".to_string(),
                ModuleRole::Domain => "domain".to_string(),
                ModuleRole::Gameplay => "gameplay".to_string(),
                ModuleRole::Body => "body".to_string(),
                ModuleRole::AgentInternal => "agent_internal".to_string(),
            }),
        };
        let state = match manifest.kind {
            ModuleKind::Reducer => Some(
                self.state
                    .module_states
                    .get(module_id)
                    .cloned()
                    .unwrap_or_default(),
            ),
            ModuleKind::Pure => None,
        };
        let input = ModuleCallInput {
            ctx,
            event: None,
            action: Some(action_bytes),
            state,
        };
        let input_bytes = to_canonical_cbor(&input)?;
        // Economy evaluation runs inside the outer staged action world; avoid
        // re-entering the public clone-and-publish boundary here.
        self.execute_module_call_with_manifest_and_state_key(
            module_id,
            module_id,
            &manifest,
            trace_id.to_string(),
            input_bytes,
            sandbox,
        )
    }

    fn economy_module_output_invalid<T>(
        &mut self,
        module_id: &str,
        trace_id: &str,
        detail: impl Into<String>,
    ) -> Result<T, WorldError> {
        let failure = ModuleCallFailure {
            module_id: module_id.to_string(),
            trace_id: trace_id.to_string(),
            code: ModuleCallErrorCode::InvalidOutput,
            detail: detail.into(),
        };
        self.append_event(WorldEventBody::ModuleCallFailed(failure.clone()), None)?;
        Err(WorldError::ModuleCallFailed {
            module_id: failure.module_id,
            trace_id: failure.trace_id,
            code: failure.code,
            detail: failure.detail,
        })
    }

    fn material_stacks_by_ledger(&self) -> BTreeMap<String, Vec<MaterialStack>> {
        self.state
            .material_ledgers
            .keys()
            .map(|ledger_id| {
                (
                    ledger_id.to_string(),
                    self.ledger_material_stacks(ledger_id),
                )
            })
            .collect()
    }
}
