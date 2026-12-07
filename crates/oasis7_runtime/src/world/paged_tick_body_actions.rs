//! Paid DATA production for the original EmitBodyAttributes action family.
//!
//! This constructs only the selected action's original DomainEvent body. It
//! does not select the action, establish Rule eligibility, or publish it.
use super::TickFrame;
use crate::ActionId;
use crate::world::body;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts,
};
use std::fmt::{self, Write};
use std::mem::size_of;

const BODY_GUARD_PREFIX: &str = "body guard ";
const OUT_OF_RANGE_MIDDLE: &str = " out of range: ";
const OUT_OF_RANGE_BOUNDARY: &str = " not in ";
const OUT_OF_RANGE_SEPARATOR: &str = "..=";
const RATE_VIOLATION_MIDDLE: &str = " rate violation: prev=";
const RATE_VIOLATION_NEXT: &str = " next=";
const RATE_VIOLATION_FACTOR: &str = " factor=";
const MAX_U64_DECIMAL_BYTES: usize = 20;

struct OwnedBodyGuardReason {
    value: String,
    _fee: MemoryReservation,
}

struct FixedBodyReasonWriter<'a> {
    value: &'a mut String,
    limit: usize,
}

impl Write for FixedBodyReasonWriter<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.value.len().checked_add(text.len()).ok_or(fmt::Error)?;
        if end > self.limit {
            return Err(fmt::Error);
        }
        self.value.push_str(text);
        Ok(())
    }
}

fn add(left: usize, right: usize) -> Result<usize, PagedActionError> {
    left.checked_add(right)
        .ok_or(PagedActionError::Invalid("body action reason arithmetic"))
}

fn amount(value: usize) -> Result<u64, PagedActionError> {
    u64::try_from(value).map_err(|_| PagedActionError::Invalid("body action reason arithmetic"))
}

fn guard_reason_maximum_bytes(
    failure: body::BodyKernelValidationFailure,
) -> Result<usize, PagedActionError> {
    let (field, fixed) = match failure {
        body::BodyKernelValidationFailure::OutOfRange {
            field,
            value: _,
            min: _,
            max: _,
        } => (
            field,
            add(
                add(BODY_GUARD_PREFIX.len(), OUT_OF_RANGE_MIDDLE.len())?,
                add(OUT_OF_RANGE_BOUNDARY.len(), OUT_OF_RANGE_SEPARATOR.len())?,
            )?,
        ),
        body::BodyKernelValidationFailure::RateViolation {
            field,
            previous: _,
            next: _,
            factor: _,
        } => (
            field,
            add(
                add(BODY_GUARD_PREFIX.len(), RATE_VIOLATION_MIDDLE.len())?,
                add(RATE_VIOLATION_NEXT.len(), RATE_VIOLATION_FACTOR.len())?,
            )?,
        ),
    };
    add(add(fixed, field.len())?, MAX_U64_DECIMAL_BYTES * 3)
}

fn body_guard_reason<C: FnMut() -> bool>(
    failure: body::BodyKernelValidationFailure,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedBodyGuardReason, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    // Three u64 values need at most 20 decimal digits each. The exact closed
    // message length bounds both digit conversion and literal writes, so pay
    // the worst original Display path before allocating or formatting it.
    let text_capacity = guard_reason_maximum_bytes(failure)?;
    let formatting_visits = amount(add(text_capacity, 8)?)?;
    ctx.charge_work(formatting_visits, amount(text_capacity)?)?;

    let bytes = add(size_of::<String>(), text_capacity)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid(
            "body action guard reason maximum bytes",
        ));
    }
    ctx.charge_work(1, amount(bytes)?)?;
    // The temporary reason String has a distinct physical drop after copying.
    ctx.charge_work(1, amount(text_capacity)?)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut value = String::with_capacity(text_capacity);
    if value.capacity() != text_capacity {
        return Err(PagedActionError::Invalid(
            "body action guard reason capacity",
        ));
    }
    let mut writer = FixedBodyReasonWriter {
        value: &mut value,
        limit: text_capacity,
    };
    fmt::write(&mut writer, format_args!("{failure}"))
        .map_err(|_| PagedActionError::Invalid("body action guard reason formatting"))?;
    Ok(OwnedBodyGuardReason { value, _fee: fee })
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Produce the original EmitBodyAttributes event from the real latest
    /// actor row. The caller remains responsible for action selection and
    /// invoking this after the original common admission and Rule phases.
    pub(super) fn prepare_body_attributes_event(
        &self,
        action_id: ActionId,
        agent_id: &str,
        view: &oasis7_world_state::agent_state::BodyKernelView,
        reason: &str,
        maximum: usize,
    ) -> Result<OwnedTickDomainEvent, PagedActionError> {
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("Body action Stage missing")))
                })
            });
        };
        stage.check_indexed_control(self.control)?;

        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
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

                    let result = body::validate_body_kernel_view_with_work(
                        read.body_view(),
                        view,
                        &mut |visits, bytes| {
                            ctx.charge_work(visits, bytes)
                                .map_err(PagedActionError::from)
                        },
                    )?;
                    match result {
                        Ok(()) => ctx
                            .construct_tick_domain_event_body(
                                DomainEventParts::BodyAttributesUpdated {
                                    agent_id,
                                    view,
                                    reason,
                                },
                                maximum,
                            )
                            .map_err(PagedActionError::from),
                        Err(failure) => {
                            let owned_reason = body_guard_reason(failure, maximum, ctx)?;
                            ctx.construct_tick_domain_event_body(
                                DomainEventParts::BodyAttributesRejected {
                                    agent_id,
                                    reason: &owned_reason.value,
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
#[path = "paged_tick_body_actions_tests.rs"]
mod tests;
