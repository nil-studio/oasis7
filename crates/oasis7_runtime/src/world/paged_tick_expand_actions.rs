//! Original ExpandBodyInterface DATA production from the actual latest row.
use super::TickFrame;
use crate::world::{body, paged_actions::PagedActionError};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::agent_state::{AgentBodyState, BodySlotType};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts,
};
use std::{cell::RefCell, fmt, mem::size_of};

struct OwnedExpansionText {
    value: String,
    _fee: MemoryReservation,
}
impl AsRef<str> for OwnedExpansionText {
    fn as_ref(&self) -> &str {
        &self.value
    }
}
struct FixedWriter<'a> {
    target: &'a mut String,
    capacity: usize,
}
impl fmt::Write for FixedWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let next = self
            .target
            .len()
            .checked_add(text.len())
            .ok_or(fmt::Error)?;
        if next > self.capacity {
            return Err(fmt::Error);
        }
        self.target.push_str(text);
        Ok(())
    }
}
fn render<C: FnMut() -> bool>(
    capacity: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
    write: impl FnOnce(&mut FixedWriter<'_>) -> fmt::Result,
) -> Result<OwnedExpansionText, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    let bytes = size_of::<String>()
        .checked_add(capacity)
        .ok_or(PagedActionError::Invalid("body expansion text size"))?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("body expansion text maximum"));
    }
    let visits = capacity
        .checked_add(8)
        .ok_or(PagedActionError::Invalid("body expansion text work"))?;
    ctx.charge_work(visits as u64, bytes as u64)?;
    // The temporary graph dies after the destination copy or on failure.
    ctx.charge_work(1, capacity as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut value = String::with_capacity(capacity);
    if value.capacity() != capacity {
        return Err(PagedActionError::Invalid("body expansion text capacity"));
    }
    write(&mut FixedWriter {
        target: &mut value,
        capacity,
    })
    .map_err(|_| PagedActionError::Invalid("body expansion text formatting"))?;
    Ok(OwnedExpansionText { value, _fee: fee })
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// The full dispatcher supplies its qualified post-Rule action here.
    /// This method establishes no action eligibility or publication authority.
    pub(super) fn prepare_body_interface_expansion_event(
        &self,
        action_id: u64,
        agent_id: &str,
        item_id: &str,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent, PagedActionError> {
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("body expansion Stage missing"))
                    })
                })
            });
        };
        stage.check_indexed_control(self.control)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let Some(read) = self.agents.read(agent_id, ctx)? else {
                        return ctx
                            .construct_tick_domain_event_body(
                                DomainEventParts::ActionRejected {
                                    action_id,
                                    reason: RejectReasonParts::AgentNotFound { agent_id },
                                },
                                maximum,
                            )
                            .map_err(PagedActionError::from);
                    };
                    let prepared = body::prepare_expansion_with_work(
                        read.body_state(),
                        item_id,
                        |visits, bytes| {
                            ctx.charge_work(visits, bytes)
                                .map_err(PagedActionError::from)
                        },
                    )?;
                    match prepared {
                        Err(rejected) => {
                            let reason =
                                render(rejected.reason.maximum_bytes(), maximum, ctx, |out| {
                                    fmt::write(out, format_args!("{}", rejected.reason))
                                })?;
                            ctx.construct_tick_domain_event_body(
                                DomainEventParts::BodyInterfaceExpandRejected {
                                    agent_id,
                                    consumed_item_id: rejected.item_id,
                                    reason: reason.as_ref(),
                                },
                                maximum,
                            )
                            .map_err(PagedActionError::from)
                        }
                        Ok(prepared) => {
                            let context = RefCell::new(ctx);
                            let slot = read.body_state().next_slot_id_with_hooks(
                                |next| {
                                    render(
                                        AgentBodyState::slot_id_maximum_bytes(),
                                        maximum,
                                        &mut context.borrow_mut(),
                                        |out| AgentBodyState::write_slot_id(next, out),
                                    )
                                },
                                |visits, bytes| {
                                    context
                                        .borrow_mut()
                                        .charge_work(visits, bytes)
                                        .map_err(PagedActionError::from)
                                },
                            )?;
                            context
                                .borrow_mut()
                                .construct_tick_domain_event_body(
                                    DomainEventParts::BodyInterfaceExpanded {
                                        agent_id,
                                        slot_capacity: prepared.slot_capacity,
                                        expansion_level: prepared.expansion_level,
                                        consumed_item_id: prepared.item_id,
                                        new_slot_id: slot.as_ref(),
                                        slot_type: &BodySlotType::Universal,
                                    },
                                    maximum,
                                )
                                .map_err(PagedActionError::from)
                        }
                    }
                })
            })
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_expand_actions_tests.rs"]
mod tests;

/// Retain the exact original reducer diagnostic as the whole Frame's fatal
/// cause. Both its root and text are admitted before formatting/allocation.
pub(super) fn reject_consumption<C: FnMut() -> bool>(
    agent_id: &str,
    reason: oasis7_world_state::agent_state::InterfaceConsumptionFailure<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    let message =
        oasis7_world_state::state::core_policy_transition::BodyInterfaceConsumptionError {
            agent_id,
            reason,
        };
    let capacity = message.maximum_bytes().ok_or(PagedActionError::Invalid(
        "body consumption diagnostic length",
    ))?;
    let bytes =
        size_of::<crate::WorldError>()
            .checked_add(capacity)
            .ok_or(PagedActionError::Invalid(
                "body consumption diagnostic size",
            ))?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid(
            "body consumption diagnostic maximum",
        ));
    }
    let root = size_of::<crate::WorldError>()
        .checked_sub(size_of::<String>())
        .ok_or(PagedActionError::Invalid(
            "body consumption diagnostic root",
        ))?;
    ctx.charge_work(2, root as u64)?;
    let mut root_fee = ctx.memory_budget().reserve(root, MemoryClass::Ordinary)?;
    let mut text = render(capacity, maximum, ctx, |out| {
        fmt::write(out, format_args!("{message}"))
    })?;
    // Keep the whole text owner intact until the only fallible fee merge ends.
    text._fee
        .merge(&mut root_fee)
        .map_err(PagedActionError::Invalid)?;
    let OwnedExpansionText { value, _fee } = text;
    Err(crate::world::effect_event_stage::StageError::PaidWorld {
        error: crate::WorldError::ResourceBalanceInvalid { reason: value },
        _fee,
    }
    .into())
}
