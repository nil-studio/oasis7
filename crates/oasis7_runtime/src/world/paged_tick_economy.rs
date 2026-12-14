//! Resolve industrial originals before subscriptions. Rule overrides still
//! audit the original wire action, while fees and execution see the result.
use super::{FrontData, TickFrame, agents::StagedIndustryStock, rule_frame::TickRulePrefix};
use crate::world::{
    capability_authorization_command_stage::{
        RawCommandWorker,
        economy_call::{self, Request, Resolution},
        rule_phase::RulePhaseFailure,
    },
    economy::{
        EconomyActionResolution as Decision, PRODUCT_VALIDATION_EMIT_KIND,
        ProductValidationModuleCallRequest, RECIPE_EXECUTION_PLAN_EMIT_KIND, decode_emit,
    },
    paged_actions::PagedActionError,
};
use crate::{Action, RejectReason};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::{
    ModuleOutput, ProductValidationDecision, RecipeExecutionPlan, RecipeExecutionRequest,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("industrial module preflight")
}
fn note(text: impl Into<String>) -> RejectReason {
    RejectReason::RuleDenied {
        notes: vec![text.into()],
    }
}

fn resolve(action: &Action, output: &ModuleOutput) -> Result<Decision, String> {
    match action {
        Action::ValidateProductWithModule {
            requester_agent_id,
            module_id,
            stack,
            ..
        } => {
            if !output.effects.is_empty() {
                return Err("product module output must not contain effects".into());
            }
            let decision: ProductValidationDecision =
                decode_emit(output, PRODUCT_VALIDATION_EMIT_KIND)?;
            if !decision.accepted {
                let notes = if decision.notes.is_empty() {
                    vec![format!("product module denied: {}", decision.product_id)]
                } else {
                    decision
                        .notes
                        .iter()
                        .map(|note| format!("product module denied: {note}"))
                        .collect()
                };
                return Ok(Decision::Rejected(RejectReason::RuleDenied { notes }));
            }
            Ok(Decision::Resolved(Action::ValidateProduct {
                requester_agent_id: requester_agent_id.clone(),
                module_id: module_id.clone(),
                stack: stack.clone(),
                decision,
            }))
        }
        Action::ScheduleRecipeWithModule {
            requester_agent_id,
            factory_id,
            recipe_id,
            desired_batches,
            ..
        } => {
            if !output.effects.is_empty() {
                return Err("recipe module output must not contain effects".into());
            }
            let plan: RecipeExecutionPlan = decode_emit(output, RECIPE_EXECUTION_PLAN_EMIT_KIND)?;
            if let Some(reason) = &plan.reject_reason {
                return Ok(Decision::Rejected(note(format!(
                    "recipe module denied: {reason}"
                ))));
            }
            if plan.accepted_batches > *desired_batches {
                return Ok(Decision::Rejected(note(format!(
                    "recipe module accepted_batches exceeds desired_batches: accepted_batches={} desired_batches={}",
                    plan.accepted_batches, desired_batches
                ))));
            }
            Ok(Decision::Resolved(Action::ScheduleRecipe {
                requester_agent_id: requester_agent_id.clone(),
                factory_id: factory_id.clone(),
                recipe_id: recipe_id.clone(),
                plan,
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            }))
        }
        _ => unreachable!("only admitted industrial originals"),
    }
}

enum Input {
    Ready(ReservedValue<Vec<u8>>),
    Denied(Resolution),
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn industry_input(
        &self,
        front: &FrontData,
        stock: StagedIndustryStock<'_, '_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Input, PagedActionError> {
        let original = &front.original;
        let deny = |reason, ctx: &mut ControlPageContext<'_, C>| {
            economy_call::deny(original.id, reason, maximum, ctx).map(Input::Denied)
        };
        let payload = match &original.action {
            Action::ValidateProductWithModule {
                requester_agent_id,
                module_id,
                stack,
                deterministic_seed,
            } => {
                if !self.agents.build_actor_exists(requester_agent_id, ctx)? {
                    return deny(
                        RejectReason::AgentNotFound {
                            agent_id: requester_agent_id.clone(),
                        },
                        ctx,
                    );
                }
                if module_id.trim().is_empty() {
                    return deny(note("product module_id cannot be empty"), ctx);
                }
                if stack.amount <= 0 {
                    return deny(note("product stack amount must be > 0"), ctx);
                }
                let request = ProductValidationModuleCallRequest {
                    product_id: stack.kind.clone(),
                    stack: stack.clone(),
                    deterministic_seed: *deterministic_seed,
                    kind: stack.kind.clone(),
                    amount: stack.amount,
                };
                ctx.self_described_canonical_bytes(&request, maximum)?
            }
            Action::ScheduleRecipeWithModule {
                requester_agent_id,
                factory_id,
                recipe_id,
                module_id,
                desired_batches,
                deterministic_seed,
            } => {
                if !self.agents.build_actor_exists(requester_agent_id, ctx)? {
                    return deny(
                        RejectReason::AgentNotFound {
                            agent_id: requester_agent_id.clone(),
                        },
                        ctx,
                    );
                }
                let Some(row) = self.factories.read(factory_id, ctx)? else {
                    return deny(
                        RejectReason::FactoryNotFound {
                            factory_id: factory_id.clone(),
                        },
                        ctx,
                    );
                };
                let factory = row.factory();
                if factory.builder_agent_id != *requester_agent_id {
                    let (text, _fee) = crate::world::paid_diagnostic::prepare(
                        format_args!(
                            "schedule recipe requester is not factory builder: factory_id={factory_id} requester={requester_agent_id} builder={}",
                            factory.builder_agent_id
                        ),
                        size_of::<String>(),
                        maximum,
                        "factory owner",
                        ctx,
                    )?;
                    return deny(note(text), ctx);
                }
                if module_id.trim().is_empty() {
                    return deny(note("recipe module_id cannot be empty"), ctx);
                }
                if *desired_batches == 0 {
                    return deny(note("desired_batches must be > 0"), ctx);
                }
                let inputs = self
                    .materials
                    .economy_inputs(&factory.input_ledger, maximum, ctx)?;
                let available_power =
                    self.agents
                        .industry_electricity(Some(stock), requester_agent_id, ctx)?;
                let _copy = ctx
                    .memory_budget()
                    .reserve(inputs.reserved_bytes(), MemoryClass::Ordinary)?;
                ctx.charge_work(8, inputs.reserved_bytes() as u64)?;
                let request = RecipeExecutionRequest {
                    recipe_id: recipe_id.clone(),
                    factory_id: factory_id.clone(),
                    desired_batches: *desired_batches,
                    available_inputs: inputs.0.clone(),
                    available_inputs_by_ledger: Some(inputs.1.clone()),
                    available_power,
                    deterministic_seed: *deterministic_seed,
                };
                ctx.self_described_canonical_bytes(&request, maximum)?
            }
            _ => return Err(invalid()),
        };
        Ok(Input::Ready(payload))
    }

    pub(super) fn resolve_industry_module(
        &mut self,
        front: &FrontData,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<Option<Resolution>, RulePhaseFailure> {
        let original = &front.original;
        let (module, family) = match &original.action {
            Action::ValidateProductWithModule { module_id, .. } => (module_id, "product"),
            Action::ScheduleRecipeWithModule { module_id, .. } => (module_id, "recipe"),
            _ => return Ok(None),
        };
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
        let stock = StagedIndustryStock {
            stage,
            rows: stage.indexed_state_root_fields(control)?.agent_resources,
        };
        let (_scratch, prepared) = self.contribute(|ctx| {
            if !original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let bytes = original
                .reserved_bytes()
                .checked_mul(5)
                .and_then(|n| n.checked_add(4096))
                .ok_or_else(invalid)?;
            if bytes > maximum {
                return Err(invalid());
            }
            ctx.charge_work(32, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            Ok((fee, self.industry_input(front, stock, maximum, ctx)?))
        })?;
        let payload = match prepared {
            Input::Ready(payload) => payload,
            Input::Denied(result) => return Ok(Some(result)),
        };
        let request = Request {
            original,
            module,
            family,
            payload,
            maximum,
        };
        self.with_ordinary_module_stage(prefix, |stage, sources| {
            economy_call::invoke(stage, control, sources, worker, request, |output| {
                resolve(&original.action, output)
            })
        })
        .map(Some)
    }
}
