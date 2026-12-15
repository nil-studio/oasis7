//! Ordered command contributions of the private mixed frame.
use super::prepare::{CommandContribution, CommandEventTail, CommandExecution};
use super::read_view::{CommandAuthorizationUpdates, CommandPrefix, CommandReadView};
use super::*;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::session_delegation::SessionAuthorityPrefix;

pub(super) struct MixedCommands<'world> {
    pub(super) stage: Option<TrustedCommandStage<'world>>,
    pub(super) updates: CommandAuthorizationUpdates,
    pub(super) root: Option<OwnedRoot>,
    pub(super) receipts: Option<crate::world::paged_actions::effects::ReceiptFrameState>,
}
impl<'world> MixedCommands<'world> {
    pub(super) fn new() -> Self {
        Self {
            stage: None,
            updates: Default::default(),
            root: None,
            receipts: None,
        }
    }
    pub(super) fn check_manifest_root<R, W, C>(
        &self,
        world: &World,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        maximum: usize,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let calculated = control.with_io(|tx, source, _, ctx| {
            calculate_root(
                RootInput {
                    world,
                    updates: &self.updates,
                    receipts: self.receipts.as_ref(),
                    sessions: None,
                },
                tx,
                source,
                ctx,
                maximum,
            )
        })?;
        let expected = self
            .root
            .as_ref()
            .map_or(world.capability_authorization_root.as_str(), |r| {
                r.value.as_str()
            });
        if calculated.value != expected {
            return Err(PagedActionError::Invalid("module grant root mismatch"));
        }
        Ok(())
    }

    pub(super) fn refresh_root<R, W, C>(
        &mut self,
        world: &World,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        maximum: usize,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.root = Some(control.with_io(|tx, source, _, ctx| {
            calculate_root(
                RootInput {
                    world,
                    updates: &self.updates,
                    receipts: self.receipts.as_ref(),
                    sessions: None,
                },
                tx,
                source,
                ctx,
                maximum,
            )
        })?);
        Ok(())
    }

    // dark: #8600
    pub(super) fn stage_s1_root<'a, R, C>(
        &'a self,
        world: &'a World,
        tx: &oasis7_formal_protocol::incremental_execution::ExecutionTransaction<'_, R>,
        source: &R,
        ctx: &mut ControlPageContext<'_, C>,
        sessions: &SessionAuthorityPrefix<'a, 'a>,
        maximum: usize,
    ) -> Result<ReservedValue<String>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        C: FnMut() -> bool,
    {
        let root = calculate_root(
            RootInput {
                world,
                updates: &self.updates,
                receipts: self.receipts.as_ref(),
                sessions: Some(sessions),
            },
            tx,
            source,
            ctx,
            maximum,
        )?;
        Ok(root.fee.retain(root.value))
    }

    pub(super) fn contribute<R, W, C>(
        &mut self,
        world: &'world World,
        control: &'world IndexedCommandControl<'_, '_, '_, R, W, C>,
        request: IndexedCommandRequest<'_>,
        limits: crate::world::PagedCommandLimits,
    ) -> Result<ReservedValue<CapabilityAuthorizationAuditReceipt>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let closures =
            control.with_io(|_, _, _, ctx| borrowed_closures(self.receipts.as_ref(), ctx))?;
        let prefix = CommandPrefix {
            updates: &self.updates,
            root: self
                .root
                .as_ref()
                .map_or(world.capability_authorization_root.as_str(), |v| {
                    v.value.as_str()
                }),
            closures: &closures.values,
        };
        let CommandContribution { audit, execution } = world.prepare_indexed_command_contribution(
            control,
            &mut self.stage,
            Some(prefix),
            limits,
            request,
        )?;
        drop(closures);
        let Some(CommandExecution {
            event,
            values,
            staged_context,
        }) = execution
        else {
            return Ok(audit.fee.retain(audit.value));
        };
        let tail = CommandEventTail {
            event,
            staged_context,
            install_context: values.context.is_some(),
        };
        let updates = &mut self.updates;
        let root = &mut self.root;
        let receipts = &mut self.receipts;
        let (audit, ()) = world.finish_indexed_command_contribution(
            control,
            &mut self.stage,
            audit,
            tail,
            || {
                control.with_io(|tx, source, _, ctx| {
                    if let Some(receipts) = receipts.as_mut() {
                        receipts.discard_replaced_audit(&values.audit.key, ctx)?;
                    }
                    updates.merge(values, ctx)?;
                    *root = Some(calculate_root(
                        RootInput {
                            world,
                            updates,
                            receipts: receipts.as_ref(),
                            sessions: None,
                        },
                        tx,
                        source,
                        ctx,
                        limits.maximum_effect_original_bytes,
                    )?);
                    Ok::<_, PagedActionError>(())
                })
            },
        )?;
        Ok(audit)
    }
}

struct ClosureRefs<'a> {
    values: Vec<&'a oasis7_world_state::control_page_cbor::ReceiptClosure>,
    _fee: MemoryReservation,
}
fn borrowed_closures<'a, C: FnMut() -> bool>(
    receipts: Option<&'a crate::world::paged_actions::effects::ReceiptFrameState>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ClosureRefs<'a>, PagedActionError> {
    let closures = receipts.map(|r| r.closures(ctx)).transpose()?;
    let count = closures.as_ref().map_or(0, ExactSizeIterator::len);
    let fee = ctx.memory_budget().reserve(
        add(
            size_of::<Vec<&oasis7_world_state::control_page_cbor::ReceiptClosure>>(),
            mul(
                count,
                size_of::<&oasis7_world_state::control_page_cbor::ReceiptClosure>(),
            )?,
        )?,
        MemoryClass::Ordinary,
    )?;
    let mut values = Vec::with_capacity(count);
    if values.capacity() != count {
        return Err(PagedActionError::Invalid(
            "mixed closure references capacity",
        ));
    }
    if let Some(closures) = closures {
        for closure in closures {
            values.push(closure);
        }
    }
    Ok(ClosureRefs { values, _fee: fee })
}

struct RootInput<'a> {
    world: &'a World,
    updates: &'a CommandAuthorizationUpdates,
    receipts: Option<&'a crate::world::paged_actions::effects::ReceiptFrameState>,
    sessions: Option<&'a SessionAuthorityPrefix<'a, 'a>>,
}

fn calculate_root<R: MerkleNodeReader + ValueNodeReader, C: FnMut() -> bool>(
    input: RootInput<'_>,
    tx: &oasis7_formal_protocol::incremental_execution::ExecutionTransaction<'_, R>,
    source: &R,
    ctx: &mut ControlPageContext<'_, C>,
    maximum: usize,
) -> Result<OwnedRoot, PagedActionError> {
    let closures = borrowed_closures(input.receipts, ctx)?;
    let prefix = CommandPrefix {
        updates: input.updates,
        root: &input.world.capability_authorization_root,
        closures: &closures.values,
    };
    let view = CommandReadView::staged(input.world, None, Some(prefix));
    let hash = view.root_with_session_prefix(tx, source, ctx, input.sessions, maximum)?;
    ctx.charge_work(2, 128)?;
    let fee = ctx
        .memory_budget()
        .reserve(add(size_of::<String>(), 64)?, MemoryClass::Ordinary)?;
    let mut text = [0u8; 64];
    hex::encode_to_slice(hash, &mut text)
        .map_err(|_| PagedActionError::Invalid("mixed authorization root hex"))?;
    let value = std::str::from_utf8(&text)
        .map_err(|_| PagedActionError::Invalid("mixed authorization root UTF8"))?
        .to_owned();
    Ok(OwnedRoot { value, fee })
}
