//! Resolve industrial originals before subscriptions. Rule overrides still
//! audit the original wire action, while fees and execution see the result.
use super::{FrontData, TickFrame, agents::StagedIndustryStock, rule_frame::TickRulePrefix};
use crate::world::economy::FACTORY_BUILD_DECISION_EMIT_KIND;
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
use crate::{Action, MaterialLedgerId, RejectReason};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::{FactoryBuildDecision, FactoryBuildRequest, MaterialStack};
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
        Action::BuildFactoryWithModule {
            builder_agent_id,
            site_id,
            spec,
            ..
        } => {
            if !output.effects.is_empty() {
                return Err("factory module output must not contain effects".into());
            }
            let decision: FactoryBuildDecision =
                decode_emit(output, FACTORY_BUILD_DECISION_EMIT_KIND)?;
            if !decision.accepted {
                return Ok(Decision::Rejected(note(format!(
                    "factory module denied: {}",
                    decision
                        .reject_reason
                        .as_deref()
                        .unwrap_or("build rejected")
                ))));
            }
            let mut spec = spec.clone();
            if !decision.consume.is_empty() {
                spec.build_cost = decision.consume;
            }
            if decision.duration_ticks > 0 {
                spec.build_time_ticks = decision.duration_ticks;
            }
            Ok(Decision::Resolved(Action::BuildFactory {
                builder_agent_id: builder_agent_id.clone(),
                site_id: site_id.clone(),
                spec,
            }))
        }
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

#[expect(
    clippy::large_enum_variant,
    reason = "Keep the prepaid denial inline without a second heap allocation"
)]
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
            Action::BuildFactoryWithModule {
                builder_agent_id,
                site_id,
                module_id,
                spec,
            } => {
                let id = &spec.factory_id;
                let profiles = &self.base.state.factory_construction_power_profiles;
                super::agents::pay_lookup(profiles.len(), id, ctx)?;
                if profiles.get(id).and_then(|p| p.source_module_id.as_deref())
                    != Some(module_id.as_str())
                {
                    return deny(
                        note(format!(
                            "construction power profile source mismatch: factory_id={id} module_id={module_id}"
                        )),
                        ctx,
                    );
                }
                let ledger = MaterialLedgerId::agent(builder_agent_id);
                let inputs = self.materials.economy_inputs(&ledger, maximum, ctx)?;
                let _copy = ctx
                    .memory_budget()
                    .reserve(inputs.reserved_bytes(), MemoryClass::Ordinary)?;
                ctx.charge_work(spec.build_cost.len() as u64, inputs.reserved_bytes() as u64)?;
                let mut available_inputs = Vec::with_capacity(spec.build_cost.len());
                for item in &spec.build_cost {
                    let balance = self.materials.build_balance(&ledger, &item.kind, ctx)?;
                    available_inputs.push(MaterialStack::new(item.kind.clone(), balance));
                }
                let request = FactoryBuildRequest {
                    factory_id: id.clone(),
                    site_id: site_id.clone(),
                    builder: builder_agent_id.clone(),
                    available_inputs,
                    available_inputs_by_ledger: Some(inputs.1.clone()),
                    available_power: self.agents.industry_electricity(
                        Some(stock),
                        builder_agent_id,
                        ctx,
                    )?,
                };
                ctx.self_described_canonical_bytes(&request, maximum)?
            }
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
            Action::BuildFactoryWithModule { module_id, .. } => (module_id, "factory"),
            Action::ValidateProductWithModule { module_id, .. } => (module_id, "product"),
            Action::ScheduleRecipeWithModule { module_id, .. } => (module_id, "recipe"),
            _ => return Ok(None),
        };
        self.ensure_tick_journal_stage()?;
        if family == "factory" {
            let empty = self.contribute(|ctx| {
                ctx.charge_work(1, module.len() as u64)?;
                if !module.trim().is_empty() {
                    return Ok(None);
                }
                let _fee = ctx.memory_budget().reserve(512, MemoryClass::Ordinary)?;
                economy_call::deny(
                    original.id,
                    note("factory module_id cannot be empty"),
                    maximum,
                    ctx,
                )
                .map(Some)
            })?;
            if empty.is_some() {
                return Ok(empty);
            }
            if let Some(event) = self.check_industrial_build(original, None, maximum)? {
                return Ok(Some(Resolution::Denied(event)));
            }
        }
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
        let replay = TickRulePrefix {
            treasury: prefix.treasury,
            read_reducer_state: prefix.read_reducer_state,
        };
        let mut pending = None;
        let decision = self.with_ordinary_module_stage(prefix, |stage, sources| {
            economy_call::invoke(
                stage,
                control,
                sources,
                worker,
                request,
                &mut pending,
                |output| resolve(&original.action, output),
            )
        })?;
        if let Some(call) = pending {
            let Resolution::Resolved(resolved) = &decision else {
                return Err(invalid().into());
            };
            if let Some(event) =
                self.check_industrial_build(resolved.envelope(), call.builder_power, maximum)?
            {
                return Ok(Some(Resolution::Denied(event)));
            }
            self.with_ordinary_module_stage(replay, |stage, sources| {
                call.publish(stage, control, sources.modules, worker, module, maximum)
            })?;
        }
        Ok(Some(decision))
    }
}
