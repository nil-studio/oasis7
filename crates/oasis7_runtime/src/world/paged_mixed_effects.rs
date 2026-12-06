//! Effects use the mixed frame's one event prefix and actual control backend.
use super::mixed_commands::MixedCommands;
use super::*;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::effect_event_stage::{self, EffectEventStage, IntentParts};
use crate::world::paged_actions::{PagedEffectOutcome, PagedEffectRequest, effects};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use std::fmt::Write;

impl<'world> MixedCommands<'world> {
    pub(super) fn effect<R, W, C>(
        &mut self,
        world: &'world World,
        control: &'world IndexedCommandControl<'_, '_, '_, R, W, C>,
        request: PagedEffectRequest<'_>,
        maximum: usize,
        maximum_operations: usize,
        outputs: &mut MemoryReservation,
    ) -> Result<(PagedEffectOutcome, bool), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        match request {
            PagedEffectRequest::Handoff => control.with_io(|tx, source, sink, ctx| {
                let value = oasis7_world_state::control_page_cbor::dispatch_indexed_effect_front(
                    tx,
                    source,
                    sink,
                    ctx,
                    world.runtime_memory_limits.max_inflight_effects,
                    maximum,
                )?;
                let blocked = value.capacity_blocked();
                Ok((
                    PagedEffectOutcome::Handoff(value.into_effect().map(Box::new)),
                    blocked,
                ))
            }),
            PagedEffectRequest::Emit {
                kind,
                params,
                cap_ref,
                origin,
            } => {
                let (sequence, era) = self
                    .stage
                    .as_ref()
                    .map_or((world.next_intent_id, world.next_intent_id_era), |s| {
                        s.effect_allocator()
                    });
                let (intent, record, allocated) = control.with_io(|_, _, _, ctx| {
                    let comparisons = super::tree_comparisons(world.capabilities.len(), 1)?;
                    ctx.charge_work(
                        comparisons as u64,
                        mul(mul(comparisons, cap_ref.len())?, 2)? as u64,
                    )?;
                    let Some(grant) = world.capabilities.get(cap_ref) else {
                        return Err(effects::paid_world_error(ctx, cap_ref.len(), || {
                            crate::WorldError::CapabilityMissing {
                                cap_ref: cap_ref.to_owned(),
                            }
                        })?);
                    };
                    let now = self
                        .stage
                        .as_ref()
                        .map_or(world.state.time, |stage| stage.state_time_for_route());
                    if grant.is_expired(now) {
                        return Err(effects::paid_world_error(ctx, cap_ref.len(), || {
                            crate::WorldError::CapabilityExpired {
                                cap_ref: cap_ref.to_owned(),
                            }
                        })?);
                    }
                    for allowed in &grant.effect_kinds {
                        ctx.charge_work(1, add(allowed.len(), kind.len())? as u64)?;
                    }
                    if !grant.allows(kind) {
                        return Err(effects::paid_world_error(
                            ctx,
                            add(cap_ref.len(), kind.len())?,
                            || crate::WorldError::CapabilityNotAllowed {
                                cap_ref: cap_ref.to_owned(),
                                kind: kind.to_owned(),
                            },
                        )?);
                    }
                    let (allocated, _, _) = World::preview_next_intent_seq(sequence, era);
                    ctx.charge_work(1, 27)?;
                    let _id_fee = ctx.memory_budget().reserve(32, MemoryClass::Ordinary)?;
                    let mut id = String::with_capacity(32);
                    write!(&mut id, "intent-{allocated}")
                        .map_err(|_| PagedActionError::Invalid("mixed intent ID format"))?;
                    let intent = EffectEventStage::clone_intent_parts(
                        IntentParts {
                            birth_era: world.effect_birth_era_for(era),
                            intent_id: &id,
                            kind,
                            params,
                            cap_ref,
                            origin,
                        },
                        ctx,
                    )
                    .map_err(effects::stage_error)?;
                    let record = effects::policy(world, &intent, ctx)?;
                    Ok::<_, PagedActionError>((intent, record, allocated))
                })?;
                if self.stage.is_none() {
                    self.stage = Some(
                        TrustedCommandStage::new_indexed(world, control)
                            .map_err(|e| effects::stage_error(e.into()))?,
                    );
                }
                let stage = self.stage.as_mut().expect("mixed event stage");
                if stage.effect_allocator() != (sequence, era)
                    || stage.allocate_next_intent_seq() != allocated
                {
                    return Err(PagedActionError::Invalid("mixed effect allocator"));
                }
                let body = control
                    .with_io(|_, _, _, ctx| effect_event_stage::prepare_policy_body(&record, ctx))
                    .map_err(effects::stage_error)?;
                body.append_into(stage)
                    .map_err(|e| effects::stage_error(e.into()))?;
                if let crate::PolicyDecision::Deny { reason } = &record.decision {
                    let outcome = control.with_io(|_, _, _, ctx| {
                        Ok::<_, PagedActionError>(PagedEffectOutcome::PolicyDenied {
                            intent_id: effects::copy_output(&intent.intent_id, outputs, ctx)?,
                            reason: effects::copy_output(reason, outputs, ctx)?,
                        })
                    })?;
                    return Ok((outcome, false));
                }
                let body = control
                    .with_io(|_, _, _, ctx| effect_event_stage::prepare_queued_body(&intent, ctx))
                    .map_err(effects::stage_error)?;
                body.append_into(stage)
                    .map_err(|e| effects::stage_error(e.into()))?;
                let id = control.with_io(|_, _, _, ctx| {
                    effects::copy_output(&intent.intent_id, outputs, ctx)
                })?;
                Ok((PagedEffectOutcome::Queued(id), false))
            }
            PagedEffectRequest::Receipt(receipt) => {
                if self.receipts.is_none() {
                    self.receipts = Some(control.with_io(|_, _, _, ctx| {
                        effects::ReceiptFrameState::new_mixed(ctx, maximum_operations)
                    })?);
                }
                let prefix = super::read_view::CommandPrefix {
                    updates: &self.updates,
                    root: self
                        .root
                        .as_ref()
                        .map_or(world.capability_authorization_root.as_str(), |r| {
                            r.value.as_str()
                        }),
                    closures: &[],
                };
                let view = super::read_view::CommandReadView::staged(
                    world,
                    self.stage.as_ref(),
                    Some(prefix),
                );
                let prepared = control.with_io(|tx, source, sink, ctx| {
                    use oasis7_world_state::control_page_cbor::*;
                    let original = read_indexed_effect_original(
                        tx,
                        source,
                        sink,
                        ctx,
                        receipt.birth_era,
                        &receipt.intent_id,
                        maximum,
                    )?;
                    let Some(original) = original else {
                        return Err(effects::paid_world_error(
                            ctx,
                            receipt.intent_id.len(),
                            || crate::WorldError::ReceiptUnknownIntent {
                                intent_id: receipt.intent_id.clone(),
                            },
                        )?);
                    };
                    effects::validate_replayed_receipt_binding(world, &original, receipt, ctx)?;
                    let size = add(
                        original.intent_id.len(),
                        original.birth_era.map_or(0, |_| 31),
                    )?;
                    ctx.charge_work(1, size as u64)?;
                    let _identity_fee = ctx.memory_budget().reserve(size, MemoryClass::Ordinary)?;
                    let mut identity = String::with_capacity(size);
                    if let Some(era) = original.birth_era {
                        write!(&mut identity, "effect:v2:{era}:{}", original.intent_id)
                            .map_err(|_| PagedActionError::Invalid("mixed receipt identity"))?;
                    } else {
                        identity.push_str(&original.intent_id);
                    }
                    let link = read_indexed_effect_receipt_link(
                        tx,
                        source,
                        sink,
                        ctx,
                        receipt.birth_era,
                        &receipt.intent_id,
                        maximum,
                    )?;
                    if let Some(link) = &link {
                        ctx.charge_work(1, link.authorization_receipt_id.len() as u64)?;
                        if link.authorization_receipt_id.trim().is_empty() {
                            return Err(super::authority::formatted_denial(
                                ctx,
                                format_args!(
                                    "effect receipt authorization link is missing its receipt id"
                                ),
                            )
                            .into());
                        }
                        self.receipts
                            .as_mut()
                            .expect("mixed receipt changes")
                            .candidate_in_view(
                                &view,
                                &link.authorization_receipt_id,
                                &identity,
                                ctx,
                            )?;
                    }
                    remove_indexed_effect_receipt_state(
                        tx,
                        source,
                        sink,
                        ctx,
                        receipt.birth_era,
                        &receipt.intent_id,
                        maximum,
                    )?;
                    link.map(|link| {
                        effect_event_stage::prepare_closure_body(
                            &identity,
                            &link.authorization_receipt_id,
                            ctx,
                        )
                        .map_err(effects::stage_error)
                    })
                    .transpose()
                });
                let prepared = prepared?;
                self.refresh_root(world, control, maximum)?;
                if self.stage.is_none() {
                    self.stage = Some(
                        TrustedCommandStage::new_indexed(world, control)
                            .map_err(|e| effects::stage_error(e.into()))?,
                    );
                }
                let stage = self.stage.as_mut().expect("mixed receipt stage");
                if let Some(body) = prepared {
                    body.append_into(stage)
                        .map_err(|e| effects::stage_error(e.into()))?;
                }
                let scan = world
                    .journal
                    .events
                    .len()
                    .checked_add(stage.queued_effect_scan_len())
                    .ok_or(PagedActionError::Invalid("mixed receipt prefix"))?;
                let signed = control
                    .with_io(|_, _, _, ctx| {
                        effect_event_stage::prepare_receipt_for_prefix(
                            world,
                            receipt,
                            stage.retained_event_prefix()?,
                            scan,
                            ctx,
                        )
                    })
                    .map_err(effects::stage_error)?;
                let id = signed
                    .append_into(stage)
                    .map_err(|e| effects::stage_error(e.into()))?;
                Ok((PagedEffectOutcome::Receipt(id), false))
            }
        }
    }
}
