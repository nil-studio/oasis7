//! Paid DATA construction for Core actor bodies, including module fallbacks.
//!
//! This is not publication, preflight completion, Accepted, actor authority, or
//! an executable tick subset. The full internal dispatcher supplies the actual
//! post-Rule envelope after the original common action-admission guards. Its
//! forbidden-location slice is the real latest policy, never a base fallback.
use super::TickFrame;
use crate::world::event_processing::{RegistrationPlan, registration_plan};
use crate::world::movement_plan::{MovementPlan, with_forbidden_movement_note};
use crate::world::paged_actions::PagedActionError;
use crate::{Action, ActionEnvelope, DomainEvent, RejectReason};
use oasis7_formal_protocol::incremental_execution::ExecutionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, DomainEventParts, OwnedTickDomainEvent, OwnedTickEvent,
    RejectReasonParts, TickEventMeta, TickTextList,
};
use std::{fmt, mem::size_of};

/// The opaque event graph stays paired with its funding until the actual
/// publication metadata is available. Its scalar metadata is deliberately
/// absent here: the sole allocator supplies id/era after preceding Rule fee
/// settlement events.
pub(super) struct OwnedCoreActorBody {
    value: OwnedTickDomainEvent,
}
impl OwnedCoreActorBody {
    pub(super) fn into_domain(self) -> OwnedTickDomainEvent {
        self.value
    }

    pub(super) fn event(&self) -> &DomainEvent {
        self.value.value()
    }

    pub(super) fn into_tick_event<C: FnMut() -> bool>(
        self,
        meta: TickEventMeta<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<OwnedTickEvent, PagedActionError> {
        ctx.wrap_tick_domain_event(meta, self.value, maximum)
            .map_err(core_event_owner_error)
    }
}
fn overflow() -> PagedActionError {
    PagedActionError::Invalid("core actor body arithmetic")
}
fn add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b).ok_or_else(overflow)
}
fn amount(a: usize) -> Result<u64, PagedActionError> {
    u64::try_from(a).map_err(|_| overflow())
}
fn core_event_owner_error(error: ControlPageError) -> PagedActionError {
    match error {
        ControlPageError::Value(ValueTreeError::Memory(error)) => {
            PagedActionError::Execution(ExecutionError::Memory(error))
        }
        error => PagedActionError::Page(error),
    }
}
struct OwnedCoreActorReason {
    value: RejectReason,
    fee: MemoryReservation,
}

fn reserve_reason<C: FnMut() -> bool>(
    dynamic: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    let bytes = add(size_of::<RejectReason>(), dynamic)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("core actor reason maximum bytes"));
    }
    ctx.charge_work(1, amount(bytes)?)?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

fn domain_body<C: FnMut() -> bool>(
    parts: DomainEventParts<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorBody, PagedActionError> {
    Ok(OwnedCoreActorBody {
        value: ctx
            .construct_tick_domain_event_body(parts, maximum)
            .map_err(core_event_owner_error)?,
    })
}

fn agent_already_exists_reason<C: FnMut() -> bool>(
    id: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorReason, PagedActionError> {
    let fee = reserve_reason(id.len(), maximum, ctx)?;
    let agent_id = String::from(id);
    if agent_id.capacity() != id.len() {
        return Err(PagedActionError::Invalid("core actor reason capacity"));
    }
    Ok(OwnedCoreActorReason {
        value: RejectReason::AgentAlreadyExists { agent_id },
        fee,
    })
}

fn agent_not_found_reason<C: FnMut() -> bool>(
    id: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorReason, PagedActionError> {
    let fee = reserve_reason(id.len(), maximum, ctx)?;
    let agent_id = String::from(id);
    if agent_id.capacity() != id.len() {
        return Err(PagedActionError::Invalid("core actor reason capacity"));
    }
    Ok(OwnedCoreActorReason {
        value: RejectReason::AgentNotFound { agent_id },
        fee,
    })
}

fn action_rejected_body<C: FnMut() -> bool>(
    action_id: u64,
    reason: &OwnedCoreActorReason,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorBody, PagedActionError> {
    if !reason.fee.uses_budget(ctx.memory_budget()) {
        return Err(PagedActionError::Invalid(
            "core actor reason reservation pool",
        ));
    }
    domain_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::borrow_fields(&reason.value),
        },
        maximum,
        ctx,
    )
}

fn registration_body<C: FnMut() -> bool>(
    action_id: u64,
    id: &str,
    pos: oasis7_agent_api::world_action::GeoPos,
    plan: RegistrationPlan,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorBody, PagedActionError> {
    let value = match plan {
        RegistrationPlan::AlreadyExists => {
            let reason = agent_already_exists_reason(id, maximum, ctx)?;
            return action_rejected_body(action_id, &reason, maximum, ctx);
        }
        RegistrationPlan::Register => DomainEventParts::AgentRegistered {
            registration_contract_version: 1,
            agent_id: id,
            pos: &pos,
        },
    };
    domain_body(value, maximum, ctx)
}
fn movement_body<C: FnMut() -> bool>(
    action_id: u64,
    id: &str,
    to: oasis7_agent_api::world_action::GeoPos,
    plan: MovementPlan,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorBody, PagedActionError> {
    match plan {
        MovementPlan::MissingAgent => {
            let reason = agent_not_found_reason(id, maximum, ctx)?;
            action_rejected_body(action_id, &reason, maximum, ctx)
        }
        MovementPlan::Move { from, to } => domain_body(
            DomainEventParts::AgentMoved {
                agent_id: id,
                from: &from,
                to: &to,
            },
            maximum,
            ctx,
        ),
        MovementPlan::Forbidden => {
            let reason = forbidden_reason(to, maximum, ctx)?;
            action_rejected_body(action_id, &reason, maximum, ctx)
        }
    }
}
struct Count<'a, 'memory, C> {
    ctx: &'a mut ControlPageContext<'memory, C>,
    length: usize,
    writes: usize,
    error: Option<PagedActionError>,
}
impl<C: FnMut() -> bool> fmt::Write for Count<'_, '_, C> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let result = (|| {
            self.ctx.charge_work(1, amount(text.len())?)?;
            self.length = add(self.length, text.len())?;
            self.writes = add(self.writes, 1)?;
            Ok::<_, PagedActionError>(())
        })();
        if let Err(error) = result {
            self.error = Some(error);
            return Err(fmt::Error);
        }
        Ok(())
    }
}
struct Fixed<'a> {
    text: &'a mut String,
    length: usize,
}
impl fmt::Write for Fixed<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let end = self.text.len().checked_add(text.len()).ok_or(fmt::Error)?;
        if end > self.length {
            return Err(fmt::Error);
        }
        self.text.push_str(text);
        Ok(())
    }
}
fn forbidden_reason<C: FnMut() -> bool>(
    to: oasis7_agent_api::world_action::GeoPos,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorReason, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    // The sole shared formatter accepts three i64 values; it is not an
    // admission path for arbitrary Display or an independently copied template.
    let mut count = Count {
        ctx,
        length: 0,
        writes: 0,
        error: None,
    };
    let measured = with_forbidden_movement_note(to, |args| fmt::write(&mut count, args));
    if measured.is_err() {
        return Err(count
            .error
            .take()
            .unwrap_or(PagedActionError::Invalid("core movement note measure")));
    }
    let length = count.length;
    let writes = count.writes;
    let ctx = count.ctx;
    // RejectReason contains its enum and Vec header inline. This temporary
    // source graph additionally owns one String slot and the exact note text.
    ctx.charge_work(
        amount(add(writes, 1)?)?,
        amount(add(length, size_of::<String>())?)?,
    )?;
    let fee = reserve_reason(add(size_of::<String>(), length)?, maximum, ctx)?;
    let mut text = String::with_capacity(length);
    if text.capacity() != length {
        return Err(PagedActionError::Invalid("core movement note capacity"));
    }
    let mut fixed = Fixed {
        text: &mut text,
        length,
    };
    with_forbidden_movement_note(to, |args| fmt::write(&mut fixed, args))
        .map_err(|_| PagedActionError::Invalid("core movement note changed"))?;
    if text.len() != length {
        return Err(PagedActionError::Invalid("core movement note changed"));
    }
    let mut notes = Vec::with_capacity(1);
    if notes.capacity() != 1 {
        return Err(PagedActionError::Invalid("core movement notes capacity"));
    }
    notes.push(text);
    Ok(OwnedCoreActorReason {
        value: RejectReason::RuleDenied { notes },
        fee,
    })
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Only the full internal body dispatcher consumes Some. None selects its
    /// next real family; it is not a public supported-action filter or success.
    pub(super) fn prepare_core_actor_body(
        &self,
        envelope: &ActionEnvelope,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<Option<OwnedCoreActorBody>, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, size_of::<Action>() as u64)?;
                    if matches!(&envelope.action, Action::RegisterAgent { .. }) {
                        ctx.charge_work(1, 11)?;
                    }
                    if let Some(note) =
                        crate::world::event_processing::industrial_registration_rejection(
                            &envelope.action,
                        )
                    {
                        let fee =
                            reserve_reason(add(size_of::<String>(), note.len())?, maximum, ctx)?;
                        let mut notes = Vec::with_capacity(1);
                        if notes.capacity() != 1 {
                            return Err(PagedActionError::Invalid(
                                "core registration notes capacity",
                            ));
                        }
                        let text = note.to_owned();
                        if text.capacity() != note.len() {
                            return Err(PagedActionError::Invalid(
                                "core registration note capacity",
                            ));
                        }
                        notes.push(text);
                        let reason = OwnedCoreActorReason {
                            value: RejectReason::RuleDenied { notes },
                            fee,
                        };
                        return action_rejected_body(envelope.id, &reason, maximum, ctx).map(Some);
                    }
                    match &envelope.action {
                        Action::RegisterAgent { agent_id, pos } => {
                            let exists = self.agents.read(agent_id, ctx)?.is_some();
                            registration_body(
                                envelope.id,
                                agent_id,
                                *pos,
                                registration_plan(exists),
                                maximum,
                                ctx,
                            )
                            .map(Some)
                        }
                        Action::MoveAgent { agent_id, to } => {
                            let plan = self.agents.plan_movement(
                                agent_id,
                                *to,
                                forbidden_locations,
                                ctx,
                            )?;
                            movement_body(envelope.id, agent_id, *to, plan, maximum, ctx).map(Some)
                        }
                        Action::QueryObservation { agent_id }
                        | Action::BodyAction { agent_id, .. } => {
                            // Only the post-Rule selection reaches native fallback.
                            let note =
                                if matches!(&envelope.action, Action::QueryObservation { .. }) {
                                    "observation requires rule module"
                                } else {
                                    "body action requires body module"
                                };
                            let notes = [note];
                            let reason = if self.agents.read(agent_id, ctx)?.is_some() {
                                RejectReasonParts::RuleDenied {
                                    notes: TickTextList::Texts(&notes),
                                }
                            } else {
                                RejectReasonParts::AgentNotFound { agent_id }
                            };
                            domain_body(
                                DomainEventParts::ActionRejected {
                                    action_id: envelope.id,
                                    reason,
                                },
                                maximum,
                                ctx,
                            )
                            .map(Some)
                        }
                        Action::EmitObservation { observation } => {
                            domain_body(DomainEventParts::Observation { observation }, maximum, ctx)
                                .map(Some)
                        }
                        _ => Ok(None),
                    }
                })
            })
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_core_actions_tests.rs"]
mod tests;
