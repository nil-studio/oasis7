//! Complete paid DATA construction for the RegisterAgent/MoveAgent body lane.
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
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{fmt, mem::size_of};

/// The event graph is destroyed before its funding. Its scalar metadata is
/// deliberately absent: actual event id/era is allocated later at publication,
/// after any preceding Rule fee settlement events.
pub(super) struct OwnedCoreActorBody {
    value: DomainEvent,
    fee: MemoryReservation,
}
impl OwnedCoreActorBody {
    pub(super) fn event(&self) -> &DomainEvent {
        &self.value
    }
    pub(super) fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self.fee.uses_budget(memory)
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
fn reserve<C: FnMut() -> bool>(
    dynamic: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    let bytes = add(size_of::<DomainEvent>(), dynamic)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("core actor body maximum bytes"));
    }
    ctx.charge_work(1, amount(bytes)?)?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}
fn registration_body<C: FnMut() -> bool>(
    action_id: u64,
    id: &str,
    pos: oasis7_agent_api::world_action::GeoPos,
    plan: RegistrationPlan,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorBody, PagedActionError> {
    let fee = reserve(id.len(), maximum, ctx)?;
    let value = match plan {
        RegistrationPlan::AlreadyExists => DomainEvent::ActionRejected {
            action_id,
            reason: RejectReason::AgentAlreadyExists {
                agent_id: String::from(id),
            },
        },
        RegistrationPlan::Register => DomainEvent::AgentRegistered {
            registration_contract_version: 1,
            agent_id: String::from(id),
            pos,
        },
    };
    Ok(OwnedCoreActorBody { value, fee })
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
            let fee = reserve(id.len(), maximum, ctx)?;
            let value = DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: String::from(id),
                },
            };
            Ok(OwnedCoreActorBody { value, fee })
        }
        MovementPlan::Move { from, to } => {
            let fee = reserve(id.len(), maximum, ctx)?;
            let value = DomainEvent::AgentMoved {
                agent_id: String::from(id),
                from,
                to,
            };
            Ok(OwnedCoreActorBody { value, fee })
        }
        MovementPlan::Forbidden => forbidden_body(action_id, to, maximum, ctx),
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
fn forbidden_body<C: FnMut() -> bool>(
    action_id: u64,
    to: oasis7_agent_api::world_action::GeoPos,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedCoreActorBody, PagedActionError> {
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
    // DomainEvent contains the enum and Vec header inline. Only the one String
    // element backing plus its exact text are additional dynamic storage.
    ctx.charge_work(
        amount(add(writes, 1)?)?,
        amount(add(length, size_of::<String>())?)?,
    )?;
    let fee = reserve(add(size_of::<String>(), length)?, maximum, ctx)?;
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
    let value = DomainEvent::ActionRejected {
        action_id,
        reason: RejectReason::RuleDenied { notes },
    };
    Ok(OwnedCoreActorBody { value, fee })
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
        let stage = match self.commands.stage.as_ref() {
            Some(stage) => stage,
            None => {
                return self.control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|_| {
                            Err(PagedActionError::Invalid("core actor Stage missing"))
                        })
                    })
                });
            }
        };
        stage.check_indexed_control(self.control)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, size_of::<Action>() as u64)?;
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
                        _ => Ok(None),
                    }
                })
            })
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_core_actions_tests.rs"]
mod tests;
