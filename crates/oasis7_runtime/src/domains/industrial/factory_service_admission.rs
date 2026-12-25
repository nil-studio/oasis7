//! Shared native admission for the ordinary Factory service actions.
use super::World;
use crate::world::paged_actions::PagedActionError;
use crate::{
    Action, ActionId, DomainEvent, FactoryProductionStatus, MaterialLedgerId, RejectReason,
};
use oasis7_agent_api::MaterialStack;
use oasis7_proto::memory_budget::MemoryReservation;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
};
use oasis7_world_state::state::FactoryState;
use std::{fmt, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
const FULL: i64 = 1_000_000;
const PART: &str = "hardware_part";
const REPAIR: i64 = 25_000;
const RECOVER: i128 = 700_000;

#[derive(Clone, Copy)]
pub(crate) enum Service<'a> {
    Maintain(i64),
    Recycle,
    Pause(&'a str),
}

#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub id: ActionId,
    pub actor: &'a str,
    pub factory: &'a str,
    service: Service<'a>,
}

impl<'a> Request<'a> {
    pub(crate) fn from_action(id: ActionId, action: &'a Action) -> Option<Self> {
        let (actor, factory, service) = match action {
            Action::MaintainFactory {
                operator_agent_id,
                factory_id,
                parts,
            } => (operator_agent_id, factory_id, Service::Maintain(*parts)),
            Action::RecycleFactory {
                operator_agent_id,
                factory_id,
            } => (operator_agent_id, factory_id, Service::Recycle),
            Action::PauseFactoryProduction {
                requester_agent_id,
                factory_id,
                reason,
            } => (requester_agent_id, factory_id, Service::Pause(reason)),
            _ => return None,
        };
        Some(Self {
            id,
            actor,
            factory,
            service,
        })
    }
}

pub(crate) struct ServiceFactory<'a> {
    pub row: &'a FactoryState,
    pub durability: i64,
    pub status: FactoryProductionStatus,
}

pub(crate) trait ServiceRead<'a> {
    type Fee;
    fn charge(&mut self, visits: u64, bytes: usize) -> Result<()>;
    fn reserve(&mut self, bytes: usize) -> Result<Self::Fee>;
    fn actor_exists(&mut self, actor: &str) -> Result<bool>;
    fn has_unbuilt_pioneer_lease(&mut self, actor: &str) -> Result<bool> {
        let _ = actor;
        Ok(false)
    }
    fn factory(&mut self, id: &str) -> Result<Option<ServiceFactory<'a>>>;
    fn active_jobs(&mut self, id: &str) -> Result<usize>;
    fn reserved(&mut self, id: &str) -> Result<bool>;
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64>;
}

pub(crate) enum Denied<'a> {
    Amount(i64),
    Actor(&'a str),
    Factory(&'a str),
    Rule(Rule<'a>),
    Busy {
        id: &'a str,
        jobs: usize,
        slots: u16,
    },
    Material {
        requested: i64,
        available: i64,
    },
}

pub(crate) enum Rule<'a> {
    PioneerLeaseEscrow,
    Owner(&'static str, &'static str, &'a str, &'a str),
    Full(&'a str),
    Ineffectual(&'a str),
    Idle,
    Reserved,
}

impl fmt::Display for Rule<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PioneerLeaseEscrow => {
                f.write_str("pioneer_lease_escrow_requires_starter_factory_built")
            }
            Self::Owner(action, role, actor, owner) => write!(
                f,
                "{action} factory denied: {role} {actor} is not builder {owner}"
            ),
            Self::Full(id) => write!(f, "factory {id} already at full durability"),
            Self::Ineffectual(id) => write!(f, "factory {id} maintenance has no effect"),
            Self::Idle => f.write_str("factory production pause requires idle factory status"),
            Self::Reserved => f.write_str("factory_capacity_reserved_by_agent_order"),
        }
    }
}

pub(crate) enum Accepted<'a, F> {
    Maintain {
        ledger: &'a MaterialLedgerId,
        parts: i64,
        durability: i64,
    },
    Recycle {
        ledger: &'a MaterialLedgerId,
        recovered: Vec<MaterialStack>,
        durability: i64,
        _fee: F,
    },
    Pause(&'a str),
}

fn recovered_amount(amount: i64, durability: i64) -> i64 {
    if amount <= 0 {
        return 0;
    }
    ((i128::from(amount)
        .saturating_mul(RECOVER)
        .saturating_mul(i128::from(durability)))
        / i128::from(FULL)
        / i128::from(FULL)) as i64
}

pub(crate) fn decide<'a, R: ServiceRead<'a>>(
    request: Request<'a>,
    read: &mut R,
) -> Result<std::result::Result<Accepted<'a, R::Fee>, Denied<'a>>> {
    let Request {
        actor,
        factory: id,
        service,
        ..
    } = request;
    if let Service::Maintain(parts) = service
        && parts <= 0
    {
        return Ok(Err(Denied::Amount(parts)));
    }
    if matches!(service, Service::Recycle) && read.reserved(id)? {
        return Ok(Err(Denied::Rule(Rule::Reserved)));
    }
    if !read.actor_exists(actor)? {
        return Ok(Err(Denied::Actor(actor)));
    }
    if read.has_unbuilt_pioneer_lease(actor)? {
        return Ok(Err(Denied::Rule(Rule::PioneerLeaseEscrow)));
    }
    let Some(factory) = read.factory(id)? else {
        return Ok(Err(Denied::Factory(id)));
    };
    read.charge(1, size_of::<ServiceFactory<'_>>() + actor.len())?;
    if factory.row.builder_agent_id != actor {
        let (action, role) = match service {
            Service::Maintain(_) => ("maintain", "operator"),
            Service::Recycle => ("recycle", "operator"),
            Service::Pause(_) => ("pause", "requester"),
        };
        return Ok(Err(Denied::Rule(Rule::Owner(
            action,
            role,
            actor,
            &factory.row.builder_agent_id,
        ))));
    }
    if !matches!(service, Service::Maintain(_)) {
        let jobs = read.active_jobs(id)?;
        if jobs > 0 {
            return Ok(Err(Denied::Busy {
                id,
                jobs,
                slots: factory.row.spec.recipe_slots,
            }));
        }
    }
    let durability = factory.durability.clamp(0, FULL);
    let accepted = match service {
        Service::Maintain(requested) => {
            if durability >= FULL {
                return Ok(Err(Denied::Rule(Rule::Full(id))));
            }
            let preferred = &factory.row.input_ledger;
            let preferred_balance = read.material(preferred, PART)?;
            let (ledger, available) = if preferred_balance >= requested {
                (preferred, preferred_balance)
            } else {
                (
                    &MaterialLedgerId::World,
                    read.material(&MaterialLedgerId::World, PART)?,
                )
            };
            if available < requested {
                return Ok(Err(Denied::Material {
                    requested,
                    available,
                }));
            }
            let target = durability
                .saturating_add(requested.saturating_mul(REPAIR).max(0))
                .clamp(0, FULL);
            let recovered = target.saturating_sub(durability);
            if recovered <= 0 {
                return Ok(Err(Denied::Rule(Rule::Ineffectual(id))));
            }
            let parts = recovered
                .saturating_add(REPAIR - 1)
                .saturating_div(REPAIR)
                .clamp(1, requested);
            Accepted::Maintain {
                ledger,
                parts,
                durability: target,
            }
        }
        Service::Recycle => {
            let build_cost = &factory.row.spec.build_cost;
            let mut count = 0usize;
            let mut bytes = 0usize;
            for stack in build_cost {
                read.charge(1, size_of::<MaterialStack>())?;
                if recovered_amount(stack.amount, durability) > 0 {
                    count = count.checked_add(1).ok_or_else(invalid)?;
                    bytes = bytes.checked_add(stack.kind.len()).ok_or_else(invalid)?;
                }
            }
            let size = count
                .checked_mul(size_of::<MaterialStack>())
                .and_then(|n| n.checked_add(bytes))
                .ok_or_else(invalid)?;
            read.charge(build_cost.len() as u64, size)?;
            let fee = read.reserve(size)?;
            let mut recovered = Vec::with_capacity(count);
            if recovered.capacity() != count {
                return Err(invalid());
            }
            for stack in build_cost {
                let amount = recovered_amount(stack.amount, durability);
                if amount > 0 {
                    recovered.push(MaterialStack::new(stack.kind.clone(), amount));
                }
            }
            Accepted::Recycle {
                ledger: &factory.row.output_ledger,
                recovered,
                durability,
                _fee: fee,
            }
        }
        Service::Pause(reason) => {
            if factory.status != FactoryProductionStatus::Idle {
                return Ok(Err(Denied::Rule(Rule::Idle)));
            }
            Accepted::Pause(reason)
        }
    };
    Ok(Ok(accepted))
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick factory service admission")
}

struct Hot<'a>(&'a World);
impl<'a> ServiceRead<'a> for Hot<'a> {
    type Fee = ();
    fn charge(&mut self, _: u64, _: usize) -> Result<()> {
        Ok(())
    }
    fn reserve(&mut self, _: usize) -> Result<()> {
        Ok(())
    }
    fn actor_exists(&mut self, actor: &str) -> Result<bool> {
        Ok(self.0.state.agents.contains_key(actor))
    }
    fn has_unbuilt_pioneer_lease(&mut self, actor: &str) -> Result<bool> {
        Ok(self.0.state.has_unbuilt_pioneer_lease(actor))
    }
    fn factory(&mut self, id: &str) -> Result<Option<ServiceFactory<'a>>> {
        Ok(self.0.state.factories.get(id).map(|row| ServiceFactory {
            row,
            durability: row.durability_ppm,
            status: row.production.status,
        }))
    }
    fn active_jobs(&mut self, id: &str) -> Result<usize> {
        Ok(self
            .0
            .state
            .pending_recipe_jobs
            .values()
            .filter(|job| job.factory_id == id)
            .count())
    }
    fn reserved(&mut self, _: &str) -> Result<bool> {
        // Hot already checked this at the common action admission boundary.
        Ok(false)
    }
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        Ok(self.0.ledger_material_balance(ledger, kind))
    }
}

pub(crate) fn service_hot(
    world: &World,
    request: Request<'_>,
) -> std::result::Result<DomainEvent, crate::WorldError> {
    let event = match decide(request, &mut Hot(world)).map_err(|_| {
        crate::WorldError::ResourceBalanceInvalid {
            reason: "factory service admission capacity".into(),
        }
    })? {
        Ok(Accepted::Maintain {
            ledger,
            parts,
            durability,
        }) => DomainEvent::FactoryMaintained {
            operator_agent_id: request.actor.into(),
            factory_id: request.factory.into(),
            consume_ledger: ledger.clone(),
            consumed_parts: parts,
            durability_ppm: durability,
        },
        Ok(Accepted::Recycle {
            ledger,
            recovered,
            durability,
            ..
        }) => DomainEvent::FactoryRecycled {
            operator_agent_id: request.actor.into(),
            factory_id: request.factory.into(),
            recycle_ledger: ledger.clone(),
            recovered,
            durability_ppm: durability,
        },
        Ok(Accepted::Pause(reason)) => DomainEvent::FactoryProductionPaused {
            action_id: request.id,
            requester_agent_id: request.actor.into(),
            factory_id: request.factory.into(),
            reason: reason.into(),
        },
        Err(denied) => {
            let reason = match denied {
                Denied::Amount(amount) => RejectReason::InvalidAmount { amount },
                Denied::Actor(id) => RejectReason::AgentNotFound {
                    agent_id: id.into(),
                },
                Denied::Factory(id) => RejectReason::FactoryNotFound {
                    factory_id: id.into(),
                },
                Denied::Rule(reason) => RejectReason::RuleDenied {
                    notes: vec![reason.to_string()],
                },
                Denied::Busy { id, jobs, slots } => RejectReason::FactoryBusy {
                    factory_id: id.into(),
                    active_jobs: jobs,
                    recipe_slots: slots,
                },
                Denied::Material {
                    requested,
                    available,
                } => RejectReason::InsufficientMaterial {
                    material_kind: PART.into(),
                    requested,
                    available,
                },
            };
            DomainEvent::ActionRejected {
                action_id: request.id,
                reason,
            }
        }
    };
    Ok(event)
}

pub(crate) fn service_paid<'a, C: FnMut() -> bool>(
    request: Request<'a>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
    read: impl FnOnce(
        &mut ControlPageContext<'_, C>,
    ) -> Result<std::result::Result<Accepted<'a, MemoryReservation>, Denied<'a>>>,
) -> Result<OwnedTickDomainEvent> {
    let decision = read(ctx)?;
    let note;
    let parts = match &decision {
        Ok(Accepted::Maintain {
            ledger,
            parts,
            durability,
        }) => DomainEventParts::FactoryMaintained {
            operator_agent_id: request.actor,
            factory_id: request.factory,
            consume_ledger: ledger,
            consumed_parts: *parts,
            durability_ppm: *durability,
        },
        Ok(Accepted::Recycle {
            ledger,
            recovered,
            durability,
            ..
        }) => DomainEventParts::FactoryRecycled {
            operator_agent_id: request.actor,
            factory_id: request.factory,
            recycle_ledger: ledger,
            recovered,
            durability_ppm: *durability,
        },
        Ok(Accepted::Pause(reason)) => DomainEventParts::FactoryProductionPaused {
            action_id: request.id,
            requester_agent_id: request.actor,
            factory_id: request.factory,
            reason,
        },
        Err(denied) => {
            let reason = match denied {
                Denied::Amount(amount) => RejectReasonParts::InvalidAmount { amount: *amount },
                Denied::Actor(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
                Denied::Factory(factory_id) => RejectReasonParts::FactoryNotFound { factory_id },
                Denied::Rule(reason) => {
                    note = super::factory_build_admission::paid_factory_note(reason, maximum, ctx)?;
                    RejectReasonParts::RuleDenied {
                        notes: TickTextList::Strings(std::slice::from_ref(&note.0)),
                    }
                }
                Denied::Busy { id, jobs, slots } => RejectReasonParts::FactoryBusy {
                    factory_id: id,
                    active_jobs: *jobs,
                    recipe_slots: *slots,
                },
                Denied::Material {
                    requested,
                    available,
                } => RejectReasonParts::InsufficientMaterial {
                    material_kind: PART,
                    requested: *requested,
                    available: *available,
                },
            };
            DomainEventParts::ActionRejected {
                action_id: request.id,
                reason,
            }
        }
    };
    ctx.construct_tick_domain_event_body(parts, maximum)
        .map_err(Into::into)
}
