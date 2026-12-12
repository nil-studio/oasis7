//! Original route availability publication and the paid sparse flag update.
use super::*;
use crate::Action;
use oasis7_world_state::control_page_cbor::RejectReasonParts;
use std::fmt;
use std::mem::size_of;

enum RouteDenial<'a> {
    MissingAgent(&'a str),
    MissingRoute(&'a str),
    RequiresOwner(&'a str),
}

impl fmt::Display for RouteDenial<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAgent(actor) => write!(f, "agent not found: {actor}"),
            Self::MissingRoute(id) => write!(f, "logistics route not found: route_id={id}"),
            Self::RequiresOwner(id) => write!(
                f,
                "logistics route availability requires owner: route_id={id}"
            ),
        }
    }
}

struct RouteAvailabilityWrite {
    id: String,
    fee: MemoryReservation,
    nodes: MapGrowth,
    available: bool,
    actor: PreparedBuildActor,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 publishes the result before opening the next ordinary front.
    pub(in super::super) fn publish_logistics_route_availability<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((event, write)) = self.contribute(|ctx| {
            self.transit.qualify(ctx)?;
            ctx.charge_work(2, size_of::<crate::ActionEnvelope>() as u64)?;
            let action = &selected.action;
            let Action::SetLogisticsRouteAvailability {
                requester_agent_id,
                route_id,
                available,
            } = action
            else {
                return Ok(None);
            };
            let deny = |denial, ctx: &mut ControlPageContext<'_, C>| {
                reject(front.original.id, denial, maximum, ctx).map(|event| Some((event, None)))
            };
            if !self.agents.build_actor_exists(requester_agent_id, ctx)? {
                return deny(RouteDenial::MissingAgent(requester_agent_id), ctx);
            }
            let routes = &self.transit.base.logistics_routes;
            pay_lookup(routes.len(), route_id, ctx)?;
            let Some(route) = routes.get(route_id) else {
                return deny(RouteDenial::MissingRoute(route_id), ctx);
            };
            let owner = route.owner_agent_id.as_str();
            ctx.charge_work(1, owner.len().min(requester_agent_id.len()) as u64)?;
            if owner != requester_agent_id.as_str() {
                return deny(RouteDenial::RequiresOwner(route_id), ctx);
            }
            let event = ctx.construct_tick_domain_event_body(
                DomainEventParts::LogisticsRouteAvailabilityChanged {
                    requester_agent_id,
                    route_id,
                    available: *available,
                    owner_agent_id: owner,
                },
                maximum,
            )?;
            let rows = &self.transit.route_availability;
            pay_lookup(rows.len(), route_id, ctx)?;
            let count = rows
                .len()
                .checked_add(usize::from(!rows.contains_key(route_id)))
                .ok_or_else(invalid)?;
            pay_lookup(count, route_id, ctx)?;
            let nodes = MapGrowth::prepare::<String, bool, _>(
                count,
                self.transit.availability_nodes.as_ref(),
                ctx,
            )?;
            let fee = ctx
                .memory_budget()
                .reserve(route_id.len(), MemoryClass::Ordinary)?;
            ctx.charge_work(1, route_id.len() as u64)?;
            let write = RouteAvailabilityWrite {
                id: route_id.clone(),
                fee,
                nodes,
                available: *available,
                actor: self.agents.prepare_build_actor(
                    requester_agent_id,
                    None,
                    self.clock.time(),
                    ctx,
                )?,
            };
            Ok(Some((event, Some(write))))
        })?
        else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let published = if let Some(write) = write {
            let result = self.append_material_transfer_event(
                front.original.id,
                event,
                MaterialTransferEventKind::Availability,
                None,
                maximum,
            )?;
            write.nodes.apply(&mut self.transit.availability_nodes);
            if self
                .transit
                .route_availability
                .insert(write.id, write.available)
                .is_none()
            {
                retain(&mut self.transit.owned_fields, write.fee);
            }
            write.actor.apply(&mut self.agents);
            result
        } else {
            let rejection = self.contribute(|ctx| {
                ctx.charge_work(2, 0)?;
                let DomainEvent::ActionRejected { action_id, reason } = event.value() else {
                    return Err(invalid());
                };
                if *action_id != front.original.id {
                    return Err(invalid());
                }
                Ok(MaterialTransferRejection { front, reason })
            })?;
            let outcome = self.prepare_material_transfer_rejected(front, &rejection, maximum)?;
            drop(event);
            let index = self
                .commands
                .stage
                .as_ref()
                .expect("admitted logistics Stage")
                .private_event_count();
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            PublishedActionResult { id, index }
        };
        Ok(Some((published, settled.into_origin())))
    }
}

fn reject<C: FnMut() -> bool>(
    action_id: ActionId,
    denial: RouteDenial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee);
    let notes;
    let reason = match denial {
        RouteDenial::MissingAgent(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
        denial => {
            (note, _fee) = paid_diagnostic::prepare(
                format_args!("{denial}"),
                size_of::<String>(),
                maximum,
                "logistics route availability diagnostic extent",
                ctx,
            )?;
            notes = [&*note];
            RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&notes),
            }
        }
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}
