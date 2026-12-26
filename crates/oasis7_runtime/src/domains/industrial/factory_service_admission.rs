use super::World;
use crate::{DomainEvent, MaterialLedgerId, RejectReason};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::factory_service_admission::*;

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
