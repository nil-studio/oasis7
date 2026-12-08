//! Original TransferMaterial admission over native or latest paid Tick rows.
use super::{
    logistics::{
        MATERIAL_TRANSFER_MAX_DISTANCE_KM, MATERIAL_TRANSFER_MAX_INFLIGHT,
        material_transit_loss_bps_for_kind, material_transit_priority_for_kind,
        material_transit_ticks,
        route_source::{self, BorrowedPathPlan, PathInput, PathRejection, RouteSource},
    },
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    Action, ActionId, DomainEvent, MaterialLedgerId, MaterialTransitPriority, RejectReason, World,
    WorldTime,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
};
use sha2::{Digest, Sha256};
use std::{convert::Infallible, fmt, io};

pub(super) struct TransferRequest<'a> {
    pub action_id: ActionId,
    pub actor: &'a str,
    pub path: PathInput<'a>,
}

impl<'a> TransferRequest<'a> {
    pub(super) fn from_action(action_id: ActionId, action: &'a Action) -> Option<Self> {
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

pub(super) trait TransferRead {
    type Error;

    fn charge(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn electricity(&mut self, id: &str) -> Result<i64, Self::Error>;
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error>;
    fn priority(&mut self, kind: &str) -> Result<MaterialTransitPriority, Self::Error>;
    fn loss_bps(&mut self, kind: &str) -> Result<i64, Self::Error>;
    fn pending_count(&mut self) -> Result<usize, Self::Error>;
}

pub(super) struct TransferPlan<'a> {
    path: BorrowedPathPlan<'a>,
    priority: MaterialTransitPriority,
    transit: Option<TransitTiming>,
}

struct TransitTiming {
    ready_at: WorldTime,
    loss_bps: i64,
}

pub(super) enum TransferRejection<'a> {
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
    Capacity(usize),
}

pub(super) fn decide<'a, R: TransferRead>(
    request: &TransferRequest<'a>,
    now: WorldTime,
    routes: &'a impl RouteSource,
    read: &mut R,
) -> Result<Result<TransferPlan<'a>, TransferRejection<'a>>, R::Error> {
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
    let loss_bps = read.loss_bps(path.kind)?;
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
    let routed = path.route_ids().next().is_some();
    if path.distance_km == 0 && !routed {
        return Ok(Ok(TransferPlan {
            path,
            priority,
            transit: None,
        }));
    }
    let pending = read.pending_count()?;
    if pending >= MATERIAL_TRANSFER_MAX_INFLIGHT {
        return Ok(Err(Capacity(pending)));
    }
    let ready_at =
        now.saturating_add(material_transit_ticks(path.distance_km).max(u64::from(routed)));
    Ok(Ok(TransferPlan {
        path,
        priority,
        transit: Some(TransitTiming { ready_at, loss_bps }),
    }))
}

pub(super) fn ledger_text(ledger: &MaterialLedgerId) -> u64 {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len() as u64,
    }
}

struct Hot<'a>(&'a World);

impl TransferRead for Hot<'_> {
    type Error = Infallible;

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
    fn priority(&mut self, kind: &str) -> Result<MaterialTransitPriority, Infallible> {
        Ok(material_transit_priority_for_kind(self.0, kind))
    }
    fn loss_bps(&mut self, kind: &str) -> Result<i64, Infallible> {
        Ok(material_transit_loss_bps_for_kind(self.0, kind))
    }
    fn pending_count(&mut self) -> Result<usize, Infallible> {
        Ok(self.0.state.pending_material_transits.len())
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
            TransferRejection::Capacity(in_flight) => Self::MaterialTransitCapacityExceeded {
                in_flight,
                max_in_flight: MATERIAL_TRANSFER_MAX_INFLIGHT,
            },
        }
    }
}

pub(super) fn transfer_hot(world: &World, request: TransferRequest<'_>) -> DomainEvent {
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
        DomainEvent::MaterialTransferred {
            transfer_id: Some(request.action_id),
            requester_agent_id: request.actor.into(),
            from_ledger: input.from.clone(),
            to_ledger: input.to.clone(),
            kind: accepted.path.kind.into(),
            amount: input.amount,
            distance_km: accepted.path.distance_km,
            priority: accepted.priority,
            route_id: request.legacy_event_route().map(str::to_owned),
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

pub(super) fn paid_path_id<C: FnMut() -> bool>(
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

pub(super) fn paid_event<C: FnMut() -> bool>(
    request: &TransferRequest<'_>,
    admission: Result<TransferPlan<'_>, TransferRejection<'_>>,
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
    let event = if let Some(timing) = accepted.transit {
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
    } else {
        DomainEventParts::MaterialTransferred {
            transfer_id: &transfer_id,
            requester_agent_id: request.actor,
            from_ledger: input.from,
            to_ledger: input.to,
            kind: accepted.path.kind,
            amount: input.amount,
            distance_km: accepted.path.distance_km,
            priority: &accepted.priority,
            route_id,
        }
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
        Capacity(in_flight) => RejectReasonParts::MaterialTransitCapacityExceeded {
            in_flight,
            max_in_flight: MATERIAL_TRANSFER_MAX_INFLIGHT,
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
