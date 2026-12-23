//! A validation attempt must be emitted and checkpointed before the raw
//! worker runs. Retry of a durable attempt never issues a second call.
use super::super::{
    agents::pay_lookup,
    recipe_due::{DueRecipe, Validation},
    recipe_rows::{invalid, pay_id_lookup},
    rule_frame::TickRulePrefix,
};
use super::*;
use crate::{
    ProductValidationAttemptV1 as Attempt, ProductValidationReceiptV1 as Receipt, World,
    WorldError,
    world::{
        capability_authorization_command_stage::{
            ModuleBusinessFailureView, ModuleVmFailureView, RawCommandWorker,
            economy_call::{OutputRequest, invoke_output},
            event_route::EventRouteFailure,
            rule_phase::RulePhaseFailure,
        },
        economy::ProductValidationModuleCallRequest,
    },
};
use oasis7_agent_api::ProductValidationDecision;
use oasis7_proto::memory_budget::MemoryClass;

type Route<T> = std::result::Result<T, EventRouteFailure>;

struct Call {
    attempt: Attempt,
    seed: Option<u64>,
}

fn fund<C: FnMut() -> bool>(
    width: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<oasis7_proto::memory_budget::MemoryReservation> {
    let bytes = width
        .checked_mul(6)
        .and_then(|n| n.checked_add(2048))
        .filter(|n| *n <= maximum)
        .ok_or_else(invalid)?;
    ctx.charge_work(32, bytes as u64)?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

fn failure<C: FnMut() -> bool>(
    why: RulePhaseFailure,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>> {
    let render = |error: &WorldError, ctx: &mut ControlPageContext<'_, C>| -> Result<_> {
        let (text, fee) = paid_diagnostic::prepare(
            format_args!("{error:?}"),
            size_of::<String>(),
            maximum,
            "due validation failure",
            ctx,
        )?;
        Ok(fee.retain(text))
    };
    match why {
        RulePhaseFailure::Fatal(error) => Err(error),
        RulePhaseFailure::Business(error) => {
            error.admit_debug(ctx)?;
            render(error.world_error(), ctx)
        }
        RulePhaseFailure::Vm(vm) => {
            let f = vm.failure();
            let bytes = f
                .module_id
                .len()
                .checked_add(f.trace_id.len())
                .and_then(|n| n.checked_add(f.detail.len()))
                .ok_or_else(invalid)?;
            let _scratch = fund(bytes, maximum, ctx)?;
            let error = WorldError::ModuleCallFailed {
                module_id: f.module_id.clone(),
                trace_id: f.trace_id.clone(),
                code: f.code.clone(),
                detail: f.detail.clone(),
            };
            render(&error, ctx)
        }
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn validation_call(
        &self,
        due: &DueRecipe,
        index: usize,
        module: &str,
        seed: Option<u64>,
        maximum: usize,
    ) -> Result<ReservedValue<Call>> {
        self.contribute(|ctx| {
            let base = &self.base.state.pending_recipe_jobs;
            pay_id_lookup(base.len(), ctx)?;
            let id = due.job_id;
            let job = self
                .factories
                .recipes
                .pending(id, ctx)?
                .or_else(|| base.get(&id))
                .ok_or_else(invalid)?;
            let stack = job
                .produce
                .get(index)
                .or_else(|| job.byproducts.get(index.checked_sub(job.produce.len())?))
                .ok_or_else(invalid)?;
            let bytes = job
                .requester_agent_id
                .len()
                .checked_add(module.len())
                .and_then(|n| n.checked_add(stack.kind.len()))
                .ok_or_else(invalid)?;
            let fee = fund(bytes, maximum, ctx)?;
            Ok(fee.retain(Call {
                seed,
                attempt: Attempt {
                    job_id: id,
                    validation_index: Some(index as u32),
                    requester_agent_id: job.requester_agent_id.clone(),
                    module_id: module.into(),
                    stack: stack.clone(),
                },
            }))
        })
    }

    fn evaluate_output(
        &mut self,
        call: &Call,
        seed: u64,
        index: usize,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> std::result::Result<ReservedValue<ProductValidationDecision>, RulePhaseFailure> {
        let a = &call.attempt;
        let payload = self.contribute(|ctx| {
            let _scratch = fund(a.stack.kind.len(), maximum, ctx)?;
            Ok(ctx.self_described_canonical_bytes(
                &ProductValidationModuleCallRequest {
                    product_id: a.stack.kind.clone(),
                    stack: a.stack.clone(),
                    deterministic_seed: seed,
                    kind: a.stack.kind.clone(),
                    amount: a.stack.amount,
                },
                maximum,
            )?)
        })?;
        let base = self.base;
        let read = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
            let rows = &base.state.module_states;
            pay_lookup(rows.len(), key, ctx)?;
            Ok(rows.get(key).map(Vec::as_slice))
        };
        let prefix = TickRulePrefix {
            treasury: &base.state.resources,
            read_reducer_state: &read,
        };
        let control = self.control;
        let request = OutputRequest {
            job: a.job_id,
            index,
            module: &a.module_id,
            payload,
            maximum,
        };
        self.with_ordinary_module_stage(prefix, |stage, sources| {
            invoke_output(stage, control, sources, worker, request)
        })
    }

    /// Return the original blocker detail on rejection. The caller owns the
    /// ordered FactoryProductionBlocked publication and stops further outputs.
    pub(in super::super) fn validate_due_output(
        &mut self,
        due: &DueRecipe,
        index: usize,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
        checkpoint: impl FnOnce(&Self) -> Result<()>,
    ) -> Route<Option<ReservedValue<String>>> {
        let call = match self.recipe_validation(due, index, &self.products.cursor, maximum)? {
            Validation::NoModule => return Ok(None),
            Validation::Resume(..) => {
                self.resume_accepted_output(due, index, worker, maximum)?;
                return Ok(None);
            }
            Validation::Rejected(row) => {
                // Hot uses generic text for a retained refusal. A retry of
                // this Tick's own result must reproduce its original VM detail.
                let fresh = self.contribute(|ctx| {
                    self.products
                        .already_delivered((due.job_id, index as u32), ctx)
                })?;
                return Ok(Some(self.rejection_detail(
                    &row.stack.kind,
                    if fresh {
                        row.failure_detail.as_deref()
                    } else {
                        None
                    },
                    maximum,
                )?));
            }
            Validation::Interrupted(a) => {
                self.validation_call(due, index, &a.module_id, None, maximum)?
            }
            Validation::Invoke { module, seed, .. } => {
                self.validation_call(due, index, module, Some(seed), maximum)?
            }
        };
        let a = &call.attempt;
        let mut failure_text = None;
        let decision = if let Some(seed) = call.seed {
            let body = self.contribute(|ctx| {
                Ok(ctx.construct_tick_domain_event_body(
                    DomainEventParts::ProductValidationAttemptStarted { attempt: a },
                    maximum,
                )?)
            })?;
            self.publish_recipe_validation(body, worker, maximum)?;
            if let Err(error) = checkpoint(self) {
                return Err(self.contribute::<()>(|_| Err(error)).unwrap_err().into());
            }
            match self.evaluate_output(&call, seed, index, worker, maximum) {
                Ok(value) => Some(value),
                Err(error) => {
                    failure_text = Some(self.contribute(|ctx| failure(error, maximum, ctx))?);
                    None
                }
            }
        } else {
            None
        };
        let (recorded, result, blocker) = self.contribute(|ctx| {
            self.output_result(
                &call,
                decision.as_ref(),
                failure_text.as_deref().map(String::as_str),
                maximum,
                ctx,
            )
        })?;
        self.publish_recipe_validation(recorded, worker, maximum)?;
        self.publish_recipe_validation(result, worker, maximum)?;
        self.mark_output_delivered(due.job_id, index)?;
        Ok(blocker)
    }

    fn rejection_detail(
        &self,
        kind: &str,
        detail: Option<&str>,
        maximum: usize,
    ) -> Result<ReservedValue<String>> {
        self.contribute(|ctx| blocker_detail(kind, detail, maximum, ctx))
    }

    fn output_result(
        &self,
        call: &Call,
        decision: Option<&ReservedValue<ProductValidationDecision>>,
        failure: Option<&str>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<OutputEvents> {
        let a = &call.attempt;
        let bytes = a
            .requester_agent_id
            .len()
            .checked_add(a.module_id.len())
            .and_then(|n| n.checked_add(a.stack.kind.len()))
            .and_then(|n| n.checked_add(failure.map_or(0, str::len)))
            .ok_or_else(invalid)?;
        let _scratch = fund(bytes, maximum, ctx)?;
        let _copy = if let Some(value) = decision {
            ctx.charge_work(value.reserved_bytes() as u64, value.reserved_bytes() as u64)?;
            Some(
                ctx.memory_budget()
                    .reserve(value.reserved_bytes(), MemoryClass::Ordinary)?,
            )
        } else {
            None
        };
        let (decision, failure_detail) = if let Some(value) = decision {
            ((**value).clone(), None)
        } else {
            let (denied, detail) = World::fail_closed_product_validation(
                &a.module_id,
                &a.stack,
                failure.unwrap_or("attempt had no committed decision; module call was not retried"),
            );
            (denied, Some(detail))
        };
        let receipt = Receipt {
            job_id: a.job_id,
            validation_index: a.validation_index,
            requester_agent_id: a.requester_agent_id.clone(),
            module_id: a.module_id.clone(),
            stack: a.stack.clone(),
            decision,
            failure_detail,
        };
        let result = prepare_event(
            ProductResult {
                action_id: a.job_id,
                requester: &a.requester_agent_id,
                module_id: &a.module_id,
                stack: &a.stack,
                decision: &receipt.decision,
            },
            self.agents.build_actor_exists(&a.requester_agent_id, ctx)?,
            maximum,
            ctx,
        )?;
        let detail = matches!(result.value(), DomainEvent::ActionRejected { .. })
            .then(|| {
                blocker_detail(
                    &a.stack.kind,
                    receipt.failure_detail.as_deref(),
                    maximum,
                    ctx,
                )
            })
            .transpose()?;
        let recorded = ctx.construct_tick_domain_event_body(
            DomainEventParts::ProductValidationRecorded { receipt: &receipt },
            maximum,
        )?;
        Ok((recorded, result, detail))
    }
}

type OutputEvents = (
    OwnedTickDomainEvent,
    OwnedTickDomainEvent,
    Option<ReservedValue<String>>,
);

fn blocker_detail<C: FnMut() -> bool>(
    kind: &str,
    detail: Option<&str>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>> {
    let (value, fee) = match detail {
        Some(message) => paid_diagnostic::prepare(
            format_args!("{message}"),
            size_of::<String>(),
            maximum,
            "due blocker",
            ctx,
        )?,
        None => paid_diagnostic::prepare(
            format_args!("product validation rejected for {kind} before production settlement"),
            size_of::<String>(),
            maximum,
            "due blocker",
            ctx,
        )?,
    };
    Ok(fee.retain(value))
}
