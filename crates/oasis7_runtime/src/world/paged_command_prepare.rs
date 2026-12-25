//! Actual indexed command consumer. All preparation precedes owner installation.
use super::indexed_input::PaidInputFrame;
use super::input::CommandLiveInputs;
use super::owned::{AuditBuilder, AuthorizationEventBuilder};
use super::*;
use crate::world::capability_authorization_command::{CommandPreflight, CommandValidation};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, IndexedCommandInput, TrustedCommandStage,
};
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::commands::PreparedIndexedCommand;
use crate::world::paged_actions::effects::stage_error;
use crate::{CapabilityAuthorizationEvent, CapabilityEffectReceiptLink};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::ReservedValue;

use std::collections::BTreeSet;
type Result<T> = std::result::Result<T, PagedActionError>;

pub(in crate::world) struct CommandContribution<'input> {
    pub(super) audit: Admitted<CapabilityAuthorizationAuditReceipt>,
    pub(super) execution: Option<CommandExecution<'input>>,
}
pub(super) struct CommandExecution<'input> {
    pub(super) event: super::owned::PaidAuthorizationEvent,
    pub(super) values: CommandAuthorizationValues,
    pub(super) staged_context: Option<&'input (String, crate::CapabilityInvocationContext)>,
}
pub(super) struct CommandEventTail<'input> {
    pub(super) event: super::owned::PaidAuthorizationEvent,
    pub(super) staged_context: Option<&'input (String, crate::CapabilityInvocationContext)>,
    pub(super) install_context: bool,
}

impl World {
    pub(in crate::world) fn prepare_indexed_trusted_module_command<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        previous: &CommandAllocations,
        receipts: &ReceiptAllocations,
        limits: crate::world::PagedCommandLimits,
        request: IndexedCommandRequest<'_>,
    ) -> Result<PreparedIndexedCommand>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let mut staged = None;
        let contribution =
            self.prepare_indexed_command_contribution(control, &mut staged, None, limits, request)?;
        let CommandContribution { audit, execution } = contribution;
        let Some(CommandExecution {
            event,
            values,
            staged_context,
        }) = execution
        else {
            return Ok(PreparedIndexedCommand {
                audit: audit.fee.retain(audit.value),
                contribution: None,
            });
        };
        let tail = CommandEventTail {
            event,
            staged_context,
            install_context: values.context.is_some(),
        };
        let (original, authorization) =
            self.finish_indexed_command_contribution(control, &mut staged, audit, tail, || {
                let mut authorization = control.with_io(|_, _, _, ctx| {
                    PreparedCommandAuthorization::prepare(self, values, previous, receipts, ctx)
                })?;
                authorization.root(self, control, limits.maximum_effect_original_bytes)?;
                Ok(authorization)
            })?;
        let parts = staged
            .expect("executed command stage")
            .into_indexed_parts()
            .map_err(|e| stage_error(StageError::World(e)))?;
        Ok(PreparedIndexedCommand {
            audit: original,
            contribution: Some((parts, authorization)),
        })
    }

    pub(super) fn prepare_indexed_command_contribution<'w, 'input, R, W, C>(
        &'w self,
        control: &'w IndexedCommandControl<'_, '_, '_, R, W, C>,
        staged: &mut Option<TrustedCommandStage<'w>>,
        prefix: Option<super::read_view::CommandPrefix<'_>>,
        limits: crate::world::PagedCommandLimits,
        request: IndexedCommandRequest<'input>,
    ) -> Result<CommandContribution<'input>>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let IndexedCommandRequest {
            grant,
            catalog,
            response,
            sandbox,
            staged_context,
        } = request;
        let view = super::read_view::CommandReadView::staged(self, staged.as_ref(), prefix);
        let mut frame = PaidInputFrame::new_in_view(
            (self, &view),
            control,
            grant,
            catalog,
            response,
            staged_context,
            limits,
        )?;
        let (checked, work) = frame.parts();
        let CommandPreflight::Execute(checked) = checked else {
            let CommandPreflight::Idempotent(audit) = checked else {
                unreachable!()
            };
            let audit = control.with_io(|_, _, _, ctx| clone_audit(audit, ctx))?;
            return Ok(CommandContribution {
                audit,
                execution: None,
            });
        };
        let CommandValidation {
            manifest,
            state_key,
            request_hash,
            nonce_key_hash,
            state_hash_before,
            world_head_before,
            budget_key,
            budget_before,
            budget_before_spent,
            reservation_units,
        } = checked;
        let mut budget = control.with_io(|_, _, _, ctx| {
            // This is a distinct lookup from the ordered validator's read.
            for count in view.budget_reads().into_iter().flatten() {
                let visits = tree_comparisons(count, 1)?;
                ctx.charge_work(
                    visits as u64,
                    mul(mul(visits, budget_key.len())?, 2)? as u64,
                )?;
            }
            clone_budget(view.budget(budget_key).expect("validated budget"), ctx)
        })?;
        if staged.is_none() {
            *staged = Some(
                TrustedCommandStage::new_indexed(self, control)
                    .map_err(|e| stage_error(StageError::World(e)))?,
            );
        }
        let staged = staged.as_mut().expect("initialized command stage");
        let event_start = staged.queued_effect_scan_len();
        budget_operation(control, || {
            staged.reserve_capability_budget(&mut budget.value, *reservation_units)
        })?;
        let output_holder = self.execute_indexed_trusted_module_sandbox(
            staged,
            control,
            IndexedCommandInput {
                manifest,
                state_key,
                response,
                subject: &grant.subject,
                maximum_grant_owned_bytes: limits.maximum_grant_owned_bytes,
                authorization_prefix: prefix,
            },
            sandbox,
        )?;
        let output = output_holder.output();
        let actual = budget_operation(control, || {
            crate::world::capability_authorization_state::capability_actual_units(
                response.envelope.payload.len(),
                output,
            )
        })?;
        let budget_after = budget_operation(control, || {
            staged.settle_capability_budget(&mut budget.value, *reservation_units, actual)
        })?;
        let view = super::read_view::CommandReadView::staged(self, Some(staged), prefix);
        self.verify_live_authorization_in_view(
            &view,
            CommandLiveInputs {
                grant,
                catalog,
                response,
                manifest,
                state_key,
                world_head_before: *world_head_before,
                staged_context: staged_context.map(|(k, v)| (k.as_str(), v)),
            },
            work,
        )?;
        let state_hash_after = staged.indexed_state_hash(control)?;
        let result_hash = control.with_io(|_, _, _, ctx| ctx.canonical_sha256(&output))?;
        let receipt_id = receipt_id(control, request_hash)?;
        let scope_hash = control.with_io(|_, _, _, ctx| ctx.canonical_sha256(&grant.scope))?;
        let manifest_hash = control.with_io(|_, _, _, ctx| ctx.canonical_sha256(manifest))?;
        let audit = control.with_io(|_, _, _, ctx| {
            let mut builder = AuditBuilder::new(ctx)?;
            let receipt = CapabilityAuthorizationAuditReceipt {
                receipt_id: builder.text(&receipt_id, ctx)?,
                root_receipt_id: None,
                grant_id: builder.optional_text(Some(&grant.grant_id), ctx)?,
                subject: builder.subject_json(&grant.subject, ctx)?,
                presenter: Some(builder.presenter_json(&response.presenter, ctx)?),
                audience: builder.audience_json(&grant.audience, ctx)?,
                scope_hash: builder.text(&scope_hash, ctx)?,
                module_id: builder.optional_text(Some(&manifest.module_id), ctx)?,
                module_version: builder.optional_text(Some(&manifest.version), ctx)?,
                manifest_hash: builder.optional_text(Some(&manifest_hash), ctx)?,
                catalog_snapshot_id: builder.optional_text(Some(&catalog.snapshot_id), ctx)?,
                response_nonce: builder.optional_text(Some(&response.response_nonce), ctx)?,
                authorization_nonce_key_hash: builder.optional_text(Some(nonce_key_hash), ctx)?,
                decision: builder.text("accepted", ctx)?,
                denial_code: None,
                budget_before: *budget_before,
                budget_after: Some(budget_after),
                world_head_before: *world_head_before,
                world_head_after: Some(staged.next_event_id()),
                branch_id: builder.text(&grant.audience.branch_id, ctx)?,
                finality_epoch: grant.audience.finality_epoch,
                finality_block_hash: {
                    let visits = tree_comparisons(
                        self.capability_revocation_state.authority_records.len(),
                        1,
                    )?;
                    ctx.charge_work(
                        visits as u64,
                        mul(mul(visits, grant.issuer.issuer_id.len())?, 2)? as u64,
                    )?;
                    builder.optional_text(
                        self.capability_revocation_state
                            .authority_records
                            .get(&grant.issuer.issuer_id)
                            .map(|r| r.finality_block_hash.as_str()),
                        ctx,
                    )?
                },
                finality_status: builder.text("verified", ctx)?,
                state_hash_before: builder.text(state_hash_before, ctx)?,
                state_hash_after: builder.optional_text(Some(&state_hash_after), ctx)?,
                committed_effect_receipt_id: None,
                committed_effect_receipt_ids: BTreeSet::new(),
                canonical_request_hash: builder.text(request_hash, ctx)?,
                canonical_result_hash: builder.text(&result_hash, ctx)?,
            };
            Ok::<_, PagedActionError>(builder.finish(receipt))
        })?;
        let nonce = control.with_io(|_, _, _, ctx| {
            let bytes = add(
                size_of::<CapabilityAuthorizationNonceRecord>(),
                add(
                    add(request_hash.len(), result_hash.len())?,
                    add(receipt_id.len(), "committed".len())?,
                )?,
            )?;
            ctx.charge_work(4, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            Ok::<_, PagedActionError>(Admitted::new(
                CapabilityAuthorizationNonceRecord {
                    request_hash: request_hash.clone(),
                    outcome_hash: result_hash.as_str().to_owned(),
                    committed_receipt_id: Some(receipt_id.as_str().to_owned()),
                    state: "committed".to_owned(),
                },
                fee,
            ))
        })?;
        let links = command_links(staged, event_start, control, &receipt_id)?;
        self.validate_indexed_projected_command_in_view(
            &view,
            control,
            &crate::world::capability_authorization_command::ProjectedCommandInput {
                budget_key,
                budget_before: *budget_before,
                budget_before_spent: *budget_before_spent,
                receipt: &audit.value,
                budget_account: &budget.value,
                grant,
                nonce_key: nonce_key_hash,
                nonce_record: &nonce.value,
                effect_receipt_links: &links.values,
                staged,
                staged_context: staged_context.map(|(k, v)| (k.as_str(), v)),
            },
            limits.maximum_effect_original_bytes,
        )?;
        // The original state is checked before any new link is finalized.
        control.finalize_links(&audit.value, &links.values)?;
        let event = control.with_io(|_, _, _, ctx| {
            let mut builder = AuthorizationEventBuilder::new(ctx)?;
            let receipt_hash = ctx.canonical_sha256(&audit.value)?;
            let body = CapabilityAuthorizationEvent::CommandCommitted {
                budget_key: builder.text(budget_key, ctx)?,
                budget_before_remaining_units: *budget_before,
                budget_before_spent_units: *budget_before_spent,
                state_hash_before: builder.text(&audit.value.state_hash_before, ctx)?,
                receipt_hash: builder.text(&receipt_hash, ctx)?,
                budget_account: builder.budget(&budget.value, ctx)?,
                grant: builder.grant(grant, ctx)?,
                nonce_key: builder.text(nonce_key_hash, ctx)?,
                nonce_record: builder.nonce(&nonce.value, ctx)?,
                receipt: builder.audit(&audit.value, ctx)?,
                effect_receipt_links: builder.links(&links.values, ctx)?,
            };
            Ok::<_, PagedActionError>(builder.finish(body))
        })?;
        // Keep the event graph paid while the selected map candidates acquire
        // their own physical copies, then transfer the event payer to Stage.
        let encoded = control.with_io(|_, _, _, ctx| command_grant_json(grant, ctx))?;
        let values = control.with_io(|_, _, _, ctx| {
            CommandAuthorizationValues::from_committed_in_view(
                &view,
                event.value(),
                encoded,
                staged_context,
                ctx,
            )
        })?;
        Ok(CommandContribution {
            audit,
            execution: Some(CommandExecution {
                event,
                values,
                staged_context,
            }),
        })
    }

    pub(super) fn finish_indexed_command_contribution<R, W, C, A>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        staged: &mut Option<TrustedCommandStage<'_>>,
        audit: Admitted<CapabilityAuthorizationAuditReceipt>,
        tail: CommandEventTail<'_>,
        finalize: impl FnOnce() -> Result<A>,
    ) -> Result<(ReservedValue<CapabilityAuthorizationAuditReceipt>, A)>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let authorization = finalize()?;
        let CommandEventTail {
            event,
            staged_context,
            install_context,
        } = tail;
        let staged = staged.as_mut().expect("executed command stage");
        event
            .append(staged)
            .map_err(|e| stage_error(StageError::World(e)))?;
        if let Some((key, context)) = staged_context {
            control.with_io(|_, _, _, ctx| {
                let n = tree_comparisons(self.capability_invocation_contexts.len(), 1)?;
                ctx.charge_work(n as u64, mul(mul(n, key.len())?, 2)? as u64)?;
                Ok::<_, PagedActionError>(())
            })?;
            if install_context {
                let event = control.with_io(|_, _, _, ctx| {
                    let mut builder = AuthorizationEventBuilder::new(ctx)?;
                    let body = CapabilityAuthorizationEvent::InvocationContextInstalled {
                        key: builder.text(key, ctx)?,
                        context: builder.context(context, ctx)?,
                    };
                    Ok::<_, PagedActionError>(builder.finish(body))
                })?;
                event
                    .append(staged)
                    .map_err(|e| stage_error(StageError::World(e)))?;
            }
        }
        let original = control.with_io(|_, _, _, ctx| {
            let Admitted { value, fee } = clone_audit(&audit.value, ctx)?;
            Ok::<_, PagedActionError>(fee.retain(value))
        })?;
        Ok((original, authorization))
    }
}

fn budget_operation<R, W, C, T>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    f: impl FnOnce() -> std::result::Result<T, crate::WorldError>,
) -> Result<T>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    control.with_io(|_, _, _, ctx| {
        const LONGEST: &str = "capability budget actual cost exceeds reservation";
        ctx.charge_work(32, LONGEST.len() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(LONGEST.len(), MemoryClass::Ordinary)?;
        match f() {
            Ok(value) => Ok(value),
            Err(error) => Err(stage_error(StageError::PaidWorld { error, _fee: fee })),
        }
    })
}
fn receipt_id<R, W, C>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    hash: &str,
) -> Result<ReservedValue<String>>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    control.with_io(|_, _, _, ctx| {
        const PREFIX: &str = "capability-authz-";
        let bytes = add(PREFIX.len(), hash.len())?;
        ctx.charge_work(2, bytes as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(add(bytes, size_of::<String>())?, MemoryClass::Ordinary)?;
        let mut value = String::with_capacity(bytes);
        if value.capacity() != bytes {
            return Err(PagedActionError::Invalid("command receipt id capacity"));
        }
        value.push_str(PREFIX);
        value.push_str(hash);
        Ok(fee.retain(value))
    })
}
struct CommandLinks {
    values: BTreeMap<String, CapabilityEffectReceiptLink>,
    _fee: MemoryReservation,
}
fn command_links<R, W, C>(
    staged: &TrustedCommandStage<'_>,
    event_start: usize,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    receipt: &str,
) -> Result<CommandLinks>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    control.with_io(|_, _, _, ctx| {
        // filter_map inspects all newly staged events, including non-effects.
        let rows = staged
            .queued_effect_scan_len()
            .checked_sub(event_start)
            .ok_or(PagedActionError::Invalid("command event range"))?;
        ctx.charge_work(mul(rows, 2)? as u64, 0)?;
        let count = staged.queued_effects_from(event_start).count();
        let tree = requested_btree_bytes::<String, CapabilityEffectReceiptLink>(count)
            .ok_or(PagedActionError::Invalid("command links allocation"))?;
        let mut fee = ctx.memory_budget().reserve(
            add(
                tree,
                size_of::<BTreeMap<String, CapabilityEffectReceiptLink>>(),
            )?,
            MemoryClass::Ordinary,
        )?;
        let mut values = BTreeMap::new();
        for effect in staged.queued_effects_from(event_start) {
            let bytes = match effect.birth_era {
                None => effect.intent_id.len(),
                Some(_) => add(effect.intent_id.len(), "effect:v2:".len() + 20 + 1)?,
            };
            let allocation = match effect.birth_era {
                None => bytes,
                Some(_) => add(mul(bytes, 4)?, 8)?,
            };
            let comparisons = tree_comparisons(count, 1)?;
            ctx.charge_work(
                add(comparisons, 3)? as u64,
                add(
                    add(mul(mul(comparisons, bytes)?, 2)?, mul(bytes, 2)?)?,
                    receipt.len(),
                )? as u64,
            )?;
            let mut next = ctx
                .memory_budget()
                .reserve(add(allocation, receipt.len())?, MemoryClass::Ordinary)?;
            fee.merge(&mut next).map_err(PagedActionError::Invalid)?;
            values.insert(
                effect.identity_key(),
                CapabilityEffectReceiptLink {
                    authorization_receipt_id: receipt.to_owned(),
                },
            );
        }
        Ok(CommandLinks { values, _fee: fee })
    })
}
