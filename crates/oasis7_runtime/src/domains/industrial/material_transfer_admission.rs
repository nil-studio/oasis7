//! Original TransferMaterial admission over native or latest paid Tick rows.
use super::logistics::{
    MATERIAL_TRANSFER_MAX_DISTANCE_KM, MATERIAL_TRANSFER_MAX_INFLIGHT,
    material_transit_loss_amount, material_transit_loss_bps_for_kind,
    material_transit_priority_for_kind, material_transit_ticks,
    route_source::{self, BorrowedPathPlan, PathInput, PathRejection, RouteSource},
};
use crate::world::{paged_actions::PagedActionError, paid_diagnostic};
use crate::{
    Action, ActionId, DomainEvent, FactoryState, MaterialLedgerId, MaterialTransitPriority,
    RejectReason, World, WorldState, WorldTime,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
    },
    state::{
        BorrowedColocatedHandoffDecision, BorrowedColocatedHandoffScope, ColocatedHandoffDenial,
        classify_material_transfer_handoff_with_work, validate_target_material_stack_limit,
    },
};
use sha2::{Digest, Sha256};
use std::{convert::Infallible, fmt, io};

pub(crate) struct TransferRequest<'a> {
    pub action_id: ActionId,
    pub actor: &'a str,
    pub path: PathInput<'a>,
}

impl<'a> TransferRequest<'a> {
    pub(crate) fn from_action(action_id: ActionId, action: &'a Action) -> Option<Self> {
        let Action::TransferMaterial {
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            amount,
            distance_km,
            priority,
            route_id,
            route_ids,
            auto_reroute,
        } = action
        else {
            return None;
        };
        Some(Self {
            action_id,
            actor: requester_agent_id,
            path: PathInput {
                from: from_ledger,
                to: to_ledger,
                kind,
                amount: *amount,
                distance_km: *distance_km,
                priority: *priority,
                legacy_id: route_id.as_deref(),
                route_ids,
                auto_reroute: *auto_reroute,
            },
        })
    }

    fn legacy_event_route(&self) -> Option<&'a str> {
        self.path
            .route_ids
            .is_empty()
            .then_some(self.path.legacy_id)
            .flatten()
    }
}

pub(crate) enum FactoryLedgerLookup<'s> {
    Missing,
    Retired,
    Active(&'s FactoryState),
}

pub(crate) trait TransferRead<'s> {
    type Error;

    fn base_state(&self) -> &'s WorldState;
    fn charge(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn electricity(&mut self, id: &str) -> Result<i64, Self::Error>;
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error>;
    fn stack_limit(&mut self, kind: &str) -> Result<Option<i64>, Self::Error>;
    fn factory_endpoint(&mut self, id: &str) -> Result<FactoryLedgerLookup<'s>, Self::Error>;
    fn priority(&mut self, kind: &str) -> Result<MaterialTransitPriority, Self::Error>;
    fn loss_bps(&mut self, kind: &str) -> Result<i64, Self::Error>;
    fn spatial_loss_bps(
        &mut self,
        base_bps: i64,
        from: &MaterialLedgerId,
        to: &MaterialLedgerId,
        path: &BorrowedPathPlan<'_>,
        now: WorldTime,
    ) -> Result<i64, Self::Error>;
    fn pending_count(&mut self) -> Result<usize, Self::Error>;
    fn has_unbuilt_pioneer_escrow(
        &mut self,
        actor: &str,
        from: &MaterialLedgerId,
        to: &MaterialLedgerId,
    ) -> Result<bool, Self::Error>;
}

pub(crate) struct TransferPlan<'a, 's> {
    path: BorrowedPathPlan<'a>,
    priority: MaterialTransitPriority,
    transit: Option<TransitTiming>,
    colocated_scope: Option<BorrowedColocatedHandoffScope<'s>>,
}

struct TransitTiming {
    ready_at: WorldTime,
    loss_bps: i64,
}

pub(crate) enum TransferRejection<'a> {
    MissingActor(&'a str),
    Rule(&'static str),
    Route(PathRejection<'a>),
    Amount(i64),
    Distance(i64),
    Material {
        kind: &'a str,
        requested: i64,
        available: i64,
    },
    Electricity {
        actor: &'a str,
        requested: i64,
        available: i64,
    },
    Capacity {
        in_flight: usize,
        max_in_flight: usize,
    },
}

#[derive(Clone, Copy)]
enum TickEndpoint<'s> {
    Unconfigured,
    Inactive,
    Active {
        location_id: &'s str,
        site_id: Option<&'s str>,
        owner_agent_id: &'s str,
        authorized_agent_ids: &'s [String],
    },
}

impl TickEndpoint<'_> {
    fn is_authorized<'s, R: TransferRead<'s>>(
        self,
        actor: &str,
        read: &mut R,
    ) -> Result<bool, R::Error> {
        let Self::Active {
            owner_agent_id,
            authorized_agent_ids,
            ..
        } = self
        else {
            return Ok(false);
        };
        read.charge(
            1,
            (owner_agent_id.len() as u64).saturating_add(actor.len() as u64),
        )?;
        if owner_agent_id == actor {
            return Ok(true);
        }
        for candidate in authorized_agent_ids {
            read.charge(
                1,
                (candidate.len() as u64).saturating_add(actor.len() as u64),
            )?;
            if candidate == actor {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn charge_map_lookup<'s, R: TransferRead<'s>>(
    count: usize,
    key_width: usize,
    read: &mut R,
) -> Result<(), R::Error> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let visits = height.saturating_mul(12);
    read.charge(
        visits,
        visits.saturating_mul((key_width as u64).saturating_add(1)),
    )
}

fn anchor_ready_at<'s, R: TransferRead<'s>>(
    state: &'s WorldState,
    location_id: &str,
    now: WorldTime,
    read: &mut R,
) -> Result<bool, R::Error> {
    if state.location_anchors.is_empty() {
        return Ok(true);
    }
    charge_map_lookup(state.location_anchors.len(), location_id.len(), read)?;
    let Some(anchor) = state.location_anchors.get(location_id) else {
        return Ok(false);
    };
    read.charge(1, anchor.location_id.len() as u64)?;
    Ok(anchor.active
        && anchor.authority_revision > 0
        && anchor.location_id == location_id
        && anchor.effective_at <= now)
}

fn resolve_tick_endpoint<'s, R: TransferRead<'s>>(
    ledger: &MaterialLedgerId,
    now: WorldTime,
    read: &mut R,
) -> Result<TickEndpoint<'s>, R::Error> {
    let state = read.base_state();
    match ledger {
        MaterialLedgerId::World => Ok(TickEndpoint::Unconfigured),
        MaterialLedgerId::Agent(agent_id) => {
            charge_map_lookup(state.agent_location_authorities.len(), agent_id.len(), read)?;
            let Some(authority) = state.agent_location_authorities.get(agent_id.as_str()) else {
                return Ok(TickEndpoint::Unconfigured);
            };
            read.charge(
                1,
                (authority.agent_id.len() as u64)
                    .saturating_add(authority.location_id.len() as u64),
            )?;
            if !authority.active
                || authority.authority_revision == 0
                || authority.agent_id != *agent_id
                || authority.location_id.trim().is_empty()
                || authority.effective_at > now
                || !anchor_ready_at(state, authority.location_id.as_str(), now, read)?
            {
                return Ok(TickEndpoint::Inactive);
            }
            Ok(TickEndpoint::Active {
                location_id: authority.location_id.as_str(),
                site_id: None,
                owner_agent_id: authority.agent_id.as_str(),
                authorized_agent_ids: &[],
            })
        }
        MaterialLedgerId::Site(site_id) => {
            charge_map_lookup(state.factory_site_authorities.len(), site_id.len(), read)?;
            let Some(authority) = state.factory_site_authorities.get(site_id.as_str()) else {
                return Ok(TickEndpoint::Unconfigured);
            };
            read.charge(
                1,
                (authority.site_id.len() as u64).saturating_add(authority.location_id.len() as u64),
            )?;
            if !authority.active
                || !authority.chunk_ready
                || authority.authority_revision == 0
                || authority.site_id != *site_id
                || authority.location_id.trim().is_empty()
                || authority.owner_agent_id.trim().is_empty()
                || !anchor_ready_at(state, authority.location_id.as_str(), now, read)?
            {
                return Ok(TickEndpoint::Inactive);
            }
            Ok(TickEndpoint::Active {
                location_id: authority.location_id.as_str(),
                site_id: Some(authority.site_id.as_str()),
                owner_agent_id: authority.owner_agent_id.as_str(),
                authorized_agent_ids: authority.authorized_agent_ids.as_slice(),
            })
        }
        MaterialLedgerId::Factory(factory_id) => {
            let factory = match read.factory_endpoint(factory_id.as_str())? {
                FactoryLedgerLookup::Retired => return Ok(TickEndpoint::Inactive),
                FactoryLedgerLookup::Missing => return Ok(TickEndpoint::Unconfigured),
                FactoryLedgerLookup::Active(factory) => factory,
            };
            charge_map_lookup(
                state.factory_site_authorities.len(),
                factory.site_id.len(),
                read,
            )?;
            if let Some(authority) = state.factory_site_authorities.get(factory.site_id.as_str()) {
                read.charge(
                    1,
                    (authority.site_id.len() as u64)
                        .saturating_add(authority.location_id.len() as u64),
                )?;
                if !authority.active
                    || !authority.chunk_ready
                    || authority.authority_revision == 0
                    || authority.site_id != factory.site_id
                    || authority.location_id.trim().is_empty()
                    || authority.owner_agent_id.trim().is_empty()
                    || !anchor_ready_at(state, authority.location_id.as_str(), now, read)?
                {
                    return Ok(TickEndpoint::Inactive);
                }
                return Ok(TickEndpoint::Active {
                    location_id: authority.location_id.as_str(),
                    site_id: Some(authority.site_id.as_str()),
                    owner_agent_id: authority.owner_agent_id.as_str(),
                    authorized_agent_ids: authority.authorized_agent_ids.as_slice(),
                });
            }
            if let Some(location_id) = factory.site_location_id.as_deref()
                && !location_id.trim().is_empty()
            {
                if !anchor_ready_at(state, location_id, now, read)? {
                    return Ok(TickEndpoint::Inactive);
                }
                return Ok(TickEndpoint::Active {
                    location_id,
                    site_id: (!factory.site_id.trim().is_empty())
                        .then_some(factory.site_id.as_str()),
                    owner_agent_id: factory.builder_agent_id.as_str(),
                    authorized_agent_ids: &[],
                });
            }
            Ok(TickEndpoint::Unconfigured)
        }
    }
}

fn classify_handoff_for_tick<'s, R: TransferRead<'s>>(
    actor: &str,
    from: &MaterialLedgerId,
    to: &MaterialLedgerId,
    distance_km: i64,
    routed: bool,
    now: WorldTime,
    read: &mut R,
) -> Result<Result<BorrowedColocatedHandoffDecision<'s>, ColocatedHandoffDenial>, R::Error> {
    let uses_factory_ledger = matches!(
        (from, to),
        (MaterialLedgerId::Factory(_), _) | (_, MaterialLedgerId::Factory(_))
    );
    if !uses_factory_ledger && now == read.base_state().time {
        let state = read.base_state();
        return classify_material_transfer_handoff_with_work(
            state,
            actor,
            from,
            to,
            0,
            0,
            distance_km,
            routed,
            None,
            &mut |visits, bytes| read.charge(visits, bytes),
        );
    }
    if distance_km < 0 {
        return Ok(Err(ColocatedHandoffDenial::NegativeDistance(distance_km)));
    }
    if distance_km > 0 || routed {
        return Ok(Ok(BorrowedColocatedHandoffDecision::TransitLogistics));
    }
    let source = resolve_tick_endpoint(from, now, read)?;
    let target = resolve_tick_endpoint(to, now, read)?;
    match (source, target) {
        (TickEndpoint::Unconfigured, TickEndpoint::Unconfigured) => Ok(Ok(
            BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
        )),
        (TickEndpoint::Active { .. }, TickEndpoint::Unconfigured) => {
            if !source.is_authorized(actor, read)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedSourceOwner));
            }
            Ok(Ok(
                BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
            ))
        }
        (TickEndpoint::Unconfigured, TickEndpoint::Active { .. }) => {
            if !target.is_authorized(actor, read)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedTargetOwner));
            }
            Ok(Ok(
                BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
            ))
        }
        (TickEndpoint::Inactive, TickEndpoint::Unconfigured)
        | (TickEndpoint::Unconfigured, TickEndpoint::Inactive) => Ok(Ok(
            BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance,
        )),
        (TickEndpoint::Inactive, _) => {
            Ok(Err(ColocatedHandoffDenial::SourceSpatialAuthorityInactive))
        }
        (_, TickEndpoint::Inactive) => {
            Ok(Err(ColocatedHandoffDenial::TargetSpatialAuthorityInactive))
        }
        (
            TickEndpoint::Active {
                location_id: from_location_id,
                site_id: source_site_id,
                owner_agent_id: source_owner_id,
                ..
            },
            TickEndpoint::Active {
                location_id: to_location_id,
                site_id: target_site_id,
                ..
            },
        ) => {
            if !source.is_authorized(actor, read)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedSourceOwner));
            }
            if !target.is_authorized(actor, read)? {
                return Ok(Err(ColocatedHandoffDenial::UnauthorizedTargetOwner));
            }
            read.charge(
                1,
                (from_location_id.len() as u64).saturating_add(to_location_id.len() as u64),
            )?;
            if from_location_id != to_location_id {
                return Ok(Err(ColocatedHandoffDenial::CrossLocationZeroDistance));
            }
            Ok(Ok(BorrowedColocatedHandoffDecision::DirectColocated(
                BorrowedColocatedHandoffScope {
                    location_id: from_location_id,
                    source_site_id,
                    target_site_id,
                    effective_owner_agent_id: source_owner_id,
                },
            )))
        }
    }
}

pub(crate) fn decide<'a, 's, R: TransferRead<'s>>(
    request: &TransferRequest<'a>,
    now: WorldTime,
    routes: &'a impl RouteSource,
    read: &mut R,
) -> Result<Result<TransferPlan<'a, 's>, TransferRejection<'a>>, R::Error> {
    use TransferRejection::*;
    let input = &request.path;
    if !read.actor_exists(request.actor)? {
        return Ok(Err(MissingActor(request.actor)));
    }
    read.charge(
        1,
        ledger_text(input.from).saturating_add(ledger_text(input.to)),
    )?;
    if input.from == input.to {
        return Ok(Err(Rule("from_ledger and to_ledger cannot be the same")));
    }
    if WorldState::is_reserved_capability_backpressure_ledger(input.from)
        || WorldState::is_reserved_capability_backpressure_ledger(input.to)
    {
        return Ok(Err(Rule(
            "internal capability or output-buffer ledger cannot be targeted by TransferMaterial",
        )));
    }
    if read.has_unbuilt_pioneer_escrow(request.actor, input.from, input.to)? {
        return Ok(Err(Rule(
            "pioneer_lease_escrow_requires_starter_factory_built",
        )));
    }
    read.charge(1, input.kind.len() as u64)?;
    if input.kind.trim().is_empty() {
        return Ok(Err(Rule("material kind cannot be empty")));
    }
    if input.amount <= 0 {
        return Ok(Err(Amount(input.amount)));
    }
    if input.distance_km < 0 {
        return Ok(Err(Rule("distance_km must be >= 0")));
    }
    if input.distance_km > MATERIAL_TRANSFER_MAX_DISTANCE_KM {
        return Ok(Err(Distance(input.distance_km)));
    }
    let path =
        match route_source::resolve(routes, input, |visits, bytes| read.charge(visits, bytes))? {
            Ok(path) => path,
            Err(reason) => return Ok(Err(Route(reason))),
        };
    let routed = path.route_ids().next().is_some();
    let handoff = match classify_handoff_for_tick(
        request.actor,
        input.from,
        input.to,
        path.distance_km,
        routed,
        now,
        read,
    )? {
        Ok(decision) => decision,
        Err(denial) => return Ok(Err(Rule(denial.rule_note()))),
    };
    let available = read.material(input.from, path.kind)?;
    if available < input.amount {
        return Ok(Err(Material {
            kind: path.kind,
            requested: input.amount,
            available,
        }));
    }
    let priority = match input.priority.or(path.priority) {
        Some(priority) => priority,
        None => read.priority(path.kind)?,
    };
    let base_loss_bps = read.loss_bps(path.kind)?;
    let loss_bps = read.spatial_loss_bps(base_loss_bps, input.from, input.to, &path, now)?;
    let expected_incoming = if path.distance_km == 0 && !routed {
        input.amount
    } else {
        input.amount.saturating_sub(material_transit_loss_amount(
            input.amount,
            path.distance_km,
            loss_bps,
        ))
    };
    let destination_balance = read.material(input.to, path.kind)?;
    let stack_limit = read.stack_limit(path.kind)?;
    if let Err(denial) =
        validate_target_material_stack_limit(destination_balance, expected_incoming, stack_limit)
    {
        return Ok(Err(Rule(denial.rule_note())));
    }
    if path.tariff > 0 {
        let available = read.electricity(request.actor)?;
        if available < path.tariff {
            return Ok(Err(Electricity {
                actor: request.actor,
                requested: path.tariff,
                available,
            }));
        }
    }
    match handoff {
        BorrowedColocatedHandoffDecision::DirectColocated(scope) => {
            return Ok(Ok(TransferPlan {
                path,
                priority,
                transit: None,
                colocated_scope: Some(scope),
            }));
        }
        BorrowedColocatedHandoffDecision::LegacyUnanchoredZeroDistance => {
            return Ok(Ok(TransferPlan {
                path,
                priority,
                transit: None,
                colocated_scope: None,
            }));
        }
        BorrowedColocatedHandoffDecision::TransitLogistics => {}
    }
    let pending = read.pending_count()?;
    let max_in_flight = if read
        .base_state()
        .module_states
        .contains_key(oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
    {
        read.charge(
            4,
            read.base_state()
                .module_states
                .get(oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
                .map_or(0, |bytes| bytes.len() as u64),
        )?;
        read.base_state()
            .effective_default_material_transit_cap_with_route_matcher(
                request.actor,
                input.from,
                request.legacy_event_route(),
                |slot_route| path.route_ids().any(|candidate| candidate == slot_route),
            )
    } else {
        MATERIAL_TRANSFER_MAX_INFLIGHT
    };
    if pending >= max_in_flight {
        return Ok(Err(Capacity {
            in_flight: pending,
            max_in_flight,
        }));
    }
    let ready_at =
        now.saturating_add(material_transit_ticks(path.distance_km).max(u64::from(routed)));
    Ok(Ok(TransferPlan {
        path,
        priority,
        transit: Some(TransitTiming { ready_at, loss_bps }),
        colocated_scope: None,
    }))
}

pub(crate) fn ledger_text(ledger: &MaterialLedgerId) -> u64 {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len() as u64,
    }
}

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

impl From<TransferRejection<'_>> for RejectReason {
    fn from(denied: TransferRejection<'_>) -> Self {
        match denied {
            TransferRejection::MissingActor(id) => Self::AgentNotFound {
                agent_id: id.into(),
            },
            TransferRejection::Rule(note) => Self::RuleDenied {
                notes: vec![note.into()],
            },
            TransferRejection::Route(reason) => reason.into(),
            TransferRejection::Amount(amount) => Self::InvalidAmount { amount },
            TransferRejection::Distance(distance_km) => Self::MaterialTransferDistanceExceeded {
                distance_km,
                max_distance_km: MATERIAL_TRANSFER_MAX_DISTANCE_KM,
            },
            TransferRejection::Material {
                kind,
                requested,
                available,
            } => Self::InsufficientMaterial {
                material_kind: kind.into(),
                requested,
                available,
            },
            TransferRejection::Electricity {
                actor,
                requested,
                available,
            } => Self::InsufficientResource {
                agent_id: actor.into(),
                kind: ResourceKind::Electricity,
                requested,
                available,
            },
            TransferRejection::Capacity {
                in_flight,
                max_in_flight,
            } => Self::MaterialTransitCapacityExceeded {
                in_flight,
                max_in_flight,
            },
        }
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

const PAID_ERROR: &str = "tick material transfer event";

struct HasherWriter(Sha256);

impl io::Write for HasherWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        self.0.update(input);
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn paid_path_id<C: FnMut() -> bool>(
    route_ids: &[&str],
    id: &mut [u8; 64],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    for route in route_ids {
        // JSON escapes use at most six bytes for each individual source byte.
        ctx.charge_work(1, (route.len() as u64).saturating_mul(6).saturating_add(3))?;
    }
    ctx.charge_work(2, 66)?;
    let mut writer = HasherWriter(Sha256::new());
    serde_json::to_writer(&mut writer, route_ids)
        .map_err(|_| PagedActionError::Invalid(PAID_ERROR))?;
    hex::encode_to_slice(writer.0.finalize(), id).map_err(|_| PagedActionError::Invalid(PAID_ERROR))
}

pub(crate) fn paid_event<C: FnMut() -> bool>(
    request: &TransferRequest<'_>,
    admission: Result<TransferPlan<'_, '_>, TransferRejection<'_>>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    let accepted = match admission {
        Ok(accepted) => accepted,
        Err(denied) => return paid_rejection(request.action_id, denied, maximum, ctx),
    };
    let input = &request.path;
    let route_id = request.legacy_event_route();
    let transfer_id = Some(request.action_id);
    if let Some(timing) = accepted.transit {
        let mut routes = [""; 8];
        let mut route_count = 0;
        for route in accepted.path.route_ids() {
            routes[route_count] = route;
            route_count += 1;
        }
        let routes = &routes[..route_count];
        let mut digest = [0; 64];
        let path_id = if routes.is_empty() {
            None
        } else {
            paid_path_id(routes, &mut digest, ctx)?;
            Some(std::str::from_utf8(&digest).map_err(|_| PagedActionError::Invalid(PAID_ERROR))?)
        };
        return Ok(ctx.construct_tick_domain_event_body(
            DomainEventParts::MaterialTransitStarted {
                job_id: request.action_id,
                requester_agent_id: request.actor,
                from_ledger: input.from,
                to_ledger: input.to,
                kind: accepted.path.kind,
                amount: input.amount,
                distance_km: accepted.path.distance_km,
                loss_bps: timing.loss_bps,
                ready_at: timing.ready_at,
                priority: &accepted.priority,
                route_id,
                path_id,
                route_ids: TickTextList::Texts(routes),
                tariff_electricity_total: accepted.path.tariff,
                reroute_count: accepted.path.reroute_count,
            },
            maximum,
        )?);
    }
    let provenance = match accepted.colocated_scope {
        Some(scope) => Some(paid_diagnostic::prepare(
            format_args!("{}", scope.provenance_display()),
            0,
            maximum,
            PAID_ERROR,
            ctx,
        )?),
        None => None,
    };
    let effective_route_id = provenance
        .as_ref()
        .map(|(tag, _fee)| tag.as_str())
        .or(route_id);
    let event = DomainEventParts::MaterialTransferred {
        transfer_id: &transfer_id,
        requester_agent_id: request.actor,
        from_ledger: input.from,
        to_ledger: input.to,
        kind: accepted.path.kind,
        amount: input.amount,
        distance_km: accepted.path.distance_km,
        priority: &accepted.priority,
        route_id: effective_route_id,
    };
    Ok(ctx.construct_tick_domain_event_body(event, maximum)?)
}

fn paid_rejection<C: FnMut() -> bool>(
    action_id: ActionId,
    denied: TransferRejection<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    use TransferRejection::*;
    let reason = match denied {
        MissingActor(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
        Amount(amount) => RejectReasonParts::InvalidAmount { amount },
        Distance(distance_km) | Route(PathRejection::ExcessiveDistance(distance_km)) => {
            RejectReasonParts::MaterialTransferDistanceExceeded {
                distance_km,
                max_distance_km: MATERIAL_TRANSFER_MAX_DISTANCE_KM,
            }
        }
        Material {
            kind,
            requested,
            available,
        } => RejectReasonParts::InsufficientMaterial {
            material_kind: kind,
            requested,
            available,
        },
        Electricity {
            actor,
            requested,
            available,
        } => RejectReasonParts::InsufficientResource {
            agent_id: actor,
            kind: &ResourceKind::Electricity,
            requested,
            available,
        },
        Capacity {
            in_flight,
            max_in_flight,
        } => RejectReasonParts::MaterialTransitCapacityExceeded {
            in_flight,
            max_in_flight,
        },
        Rule(note) | Route(PathRejection::Reason(note)) => {
            return paid_rule_rejection(action_id, note, maximum, ctx);
        }
        Route(PathRejection::MissingRoute(id)) => {
            return paid_rule_rejection(
                action_id,
                format_args!("logistics route not found: route_id={id}"),
                maximum,
                ctx,
            );
        }
        Route(PathRejection::LegacyTupleMismatch(id)) => {
            return paid_rule_rejection(
                action_id,
                format_args!("logistics route tuple mismatch: route_id={id}"),
                maximum,
                ctx,
            );
        }
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

fn paid_rule_rejection<C: FnMut() -> bool>(
    action_id: ActionId,
    note: impl fmt::Display,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    let (note, _fee) =
        paid_diagnostic::prepare(format_args!("{note}"), 0, maximum, PAID_ERROR, ctx)?;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&note]),
            },
        },
        maximum,
    )?)
}
