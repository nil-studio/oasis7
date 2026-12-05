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

pub(super) struct MixedCommands<'world> {
    pub(super) stage: Option<TrustedCommandStage<'world>>,
    pub(super) updates: CommandAuthorizationUpdates,
    pub(super) root: Option<ReservedValue<String>>,
}
impl<'world> MixedCommands<'world> {
    pub(super) fn new() -> Self {
        Self {
            stage: None,
            updates: Default::default(),
            root: None,
        }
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
        let prefix = CommandPrefix {
            updates: &self.updates,
            root: self
                .root
                .as_ref()
                .map_or(world.capability_authorization_root.as_str(), |v| v.as_str()),
            closures: &[],
        };
        let CommandContribution { audit, execution } = world.prepare_indexed_command_contribution(
            control,
            &mut self.stage,
            Some(prefix),
            limits,
            request,
        )?;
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
        let (audit, ()) = world.finish_indexed_command_contribution(
            control,
            &mut self.stage,
            audit,
            tail,
            || {
                control.with_io(|tx, source, _, ctx| {
                    updates.merge(values, ctx)?;
                    let prefix = CommandPrefix {
                        updates,
                        root: &world.capability_authorization_root,
                        closures: &[],
                    };
                    let view = CommandReadView::staged(world, None, Some(prefix));
                    let hash = view.root(tx, source, ctx, limits.maximum_effect_original_bytes)?;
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
                    // ReservedValue destroys the replaced String before its fee.
                    *root = Some(fee.retain(value));
                    Ok::<_, PagedActionError>(())
                })
            },
        )?;
        Ok(audit)
    }
}
