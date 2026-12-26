use std::convert::Infallible;
use oasis7_agent_api::world_action::ResourceKind;
use crate::{DomainEvent, MaterialLedgerId, MaterialTransitPriority, World, WorldState, WorldTime};
use super::logistics::route_source::BorrowedPathPlan;
use super::logistics::{material_transit_loss_bps_for_kind, material_transit_priority_for_kind};
pub(crate) use oasis7_runtime_paged_domain_steps::domains::industrial::material_transfer_admission::*;

struct Hot<'s>(&'s World);

impl<'s> TransferRead<'s> for Hot<'s> {
    type Error = Infallible;

    fn base_state(&self) -> &'s WorldState {
        &self.0.state
    }
    fn charge(&mut self, _: u64, _: u64) -> Result<(), Infallible> {
        Ok(())
    }
    fn actor_exists(&mut self, id: &str) -> Result<bool, Infallible> {
        Ok(self.0.state.agents.contains_key(id))
    }
    fn electricity(&mut self, id: &str) -> Result<i64, Infallible> {
        Ok(self.0.state.agents.get(id).map_or(0, |actor| {
            actor.state.resources.get(ResourceKind::Electricity)
        }))
    }
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Infallible> {
        Ok(self.0.ledger_material_balance(ledger, kind))
    }
    fn stack_limit(&mut self, kind: &str) -> Result<Option<i64>, Infallible> {
        Ok(self
            .0
            .state
            .material_profiles
            .get(kind)
            .map(|profile| profile.stack_limit))
    }
    fn factory_endpoint(&mut self, id: &str) -> Result<FactoryLedgerLookup<'s>, Infallible> {
        if self.0.state.retired_factory_ids.contains(id) {
            return Ok(FactoryLedgerLookup::Retired);
        }
        Ok(match self.0.state.factories.get(id) {
            Some(factory) => FactoryLedgerLookup::Active(factory),
            None => FactoryLedgerLookup::Missing,
        })
    }
    fn priority(&mut self, kind: &str) -> Result<MaterialTransitPriority, Infallible> {
        Ok(material_transit_priority_for_kind(self.0, kind))
    }
    fn loss_bps(&mut self, kind: &str) -> Result<i64, Infallible> {
        Ok(material_transit_loss_bps_for_kind(self.0, kind))
    }
    fn spatial_loss_bps(
        &mut self,
        base_bps: i64,
        from: &MaterialLedgerId,
        to: &MaterialLedgerId,
        path: &BorrowedPathPlan<'_>,
        now: WorldTime,
    ) -> Result<i64, Infallible> {
        if !self.0.state.has_spatial_beacon_registry() {
            return Ok(base_bps);
        }
        let route_ids: Vec<String> = path.route_ids().map(str::to_owned).collect();
        Ok(self
            .0
            .state
            .effective_transit_loss_bps_per_km_for_transfer(base_bps, from, to, &route_ids, now))
    }
    fn pending_count(&mut self) -> Result<usize, Infallible> {
        Ok(self.0.state.pending_material_transits.len())
    }
    fn has_unbuilt_pioneer_escrow(
        &mut self,
        actor: &str,
        from: &MaterialLedgerId,
        to: &MaterialLedgerId,
    ) -> Result<bool, Infallible> {
        Ok(self
            .0
            .state
            .has_unbuilt_pioneer_escrow_touching_transfer(actor, from, to))
    }
}

pub(crate) fn transfer_hot(world: &World, request: TransferRequest<'_>) -> DomainEvent {
    let accepted = match decide(&request, world.state.time, world, &mut Hot(world))
        .unwrap_or_else(|never| match never {})
    {
        Ok(accepted) => accepted,
        Err(denied) => {
            return DomainEvent::ActionRejected {
                action_id: request.action_id,
                reason: denied.into(),
            };
        }
    };
    let input = &request.path;
    if let Some(timing) = accepted.transit {
        let route_ids = accepted
            .path
            .route_ids()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        DomainEvent::MaterialTransitStarted {
            job_id: request.action_id,
            requester_agent_id: request.actor.into(),
            from_ledger: input.from.clone(),
            to_ledger: input.to.clone(),
            kind: accepted.path.kind.into(),
            amount: input.amount,
            distance_km: accepted.path.distance_km,
            loss_bps: timing.loss_bps,
            ready_at: timing.ready_at,
            priority: accepted.priority,
            route_id: request.legacy_event_route().map(str::to_owned),
            path_id: super::logistics::logistics_path_id(&route_ids),
            route_ids,
            tariff_electricity_total: accepted.path.tariff,
            reroute_count: accepted.path.reroute_count,
        }
    } else {
        let route_id = accepted
            .colocated_scope
            .map(|scope| scope.provenance_display().to_string())
            .or_else(|| request.legacy_event_route().map(str::to_owned));
        DomainEvent::MaterialTransferred {
            transfer_id: Some(request.action_id),
            requester_agent_id: request.actor.into(),
            from_ledger: input.from.clone(),
            to_ledger: input.to.clone(),
            kind: accepted.path.kind.into(),
            amount: input.amount,
            distance_km: accepted.path.distance_km,
            priority: accepted.priority,
            route_id,
        }
    }
}
