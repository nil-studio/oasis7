//! Native resource-transfer preparation and publication within the paid Tick.
use super::agents::{AgentRead, AgentRows, pay_lookup};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::{
    TrustedCommandStage,
    module_charge::{NativeActorStock, PreparedNativeActorStocks},
};
use crate::world::effect_event_stage::StageError;
use crate::world::{paged_actions::PagedActionError, paid_diagnostic};
use crate::{Action, CausedBy, DomainEvent, WorldError, WorldTime};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_geometry::space_distance_cm;
use oasis7_agent_api::world_resource::{
    StockError, checked_resource_add_v1, checked_resource_remove_v1,
};
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEvent, RejectReasonParts,
    TickEventMeta, TickTextList,
};
use oasis7_world_state::state::CommandAgentResourceUpdate;
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, PagedActionError>;

/// The only inputs to the Stage stock replacement come from the native
/// resource decision and replay after calculating the actual stock changes.
pub(in crate::world) struct NativeResourceTransferStock<'a> {
    action_id: u64,
    guard: PreparedGuard,
    original: &'a DomainEvent,
    stocks: [Option<NativeActorStock<'a>>; 2],
}

impl<'a> NativeResourceTransferStock<'a> {
    pub(in crate::world) fn into_stage_input(
        self,
    ) -> (
        u64,
        PreparedGuard,
        &'a DomainEvent,
        [Option<NativeActorStock<'a>>; 2],
    ) {
        (self.action_id, self.guard, self.original, self.stocks)
    }
}

/// An original admitted success or denial ready for the current FIFO journal.
pub(in crate::world) struct ResourceTransferPublication {
    action_id: u64,
    event: OwnedTickEvent,
    stocks: Option<PreparedNativeActorStocks>,
}

impl ResourceTransferPublication {
    pub(in crate::world) fn into_stage_input(
        self,
    ) -> (u64, OwnedTickEvent, Option<PreparedNativeActorStocks>) {
        (self.action_id, self.event, self.stocks)
    }
}

struct TransferStage<'a, 'stage> {
    stage: &'a TrustedCommandStage<'stage>,
    commanded: &'a BTreeMap<String, CommandAgentResourceUpdate>,
    guard: PreparedGuard,
}

struct Transfer<'a> {
    from: &'a str,
    to: &'a str,
    kind: ResourceKind,
    amount: i64,
    emitted: bool,
}

pub(super) fn rejection<C: FnMut() -> bool>(
    id: u64,
    reason: RejectReasonParts<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id: id,
            reason,
        },
        maximum,
    )?)
}

pub(super) fn denied<C: FnMut() -> bool>(
    id: u64,
    note: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    rejection(
        id,
        RejectReasonParts::RuleDenied {
            notes: TickTextList::Texts(&[note]),
        },
        maximum,
        ctx,
    )
}

// dark: #8600
#[path = "paged_tick_lifecycle.rs"]
mod lifecycle;
#[path = "paged_tick_market.rs"]
mod market;
#[path = "paged_tick_review.rs"]
mod review;
struct Payer<'a> {
    actor: AgentRead<'a>,
    commanded: Option<&'a CommandAgentResourceUpdate>,
}

impl<'a> Payer<'a> {
    fn amount<C: FnMut() -> bool>(
        &self,
        actors: &AgentRows<'_>,
        id: &str,
        kind: ResourceKind,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        if let Some(current) = self.commanded {
            ctx.charge_work(4, (2 * size_of::<(ResourceKind, i64)>()) as u64)?;
            return Ok(current.resources.get(kind));
        }
        actors
            .latest_actor_stock(id, kind, ctx)?
            .ok_or(PagedActionError::Invalid("resource transfer actor stock"))
    }

    fn stock<C: FnMut() -> bool>(
        &self,
        actors: &'a AgentRows<'_>,
        id: &'a str,
        kind: ResourceKind,
        amount: i64,
        now: WorldTime,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<NativeActorStock<'a>> {
        let other = match kind {
            ResourceKind::Electricity => ResourceKind::Data,
            ResourceKind::Data => ResourceKind::Electricity,
        };
        let (stock, other_edit) = if let Some(current) = self.commanded {
            (&current.resources, None)
        } else {
            let stock = actors.resources(id, ctx)?.ok_or(PagedActionError::Invalid(
                "resource transfer actor missing stock",
            ))?;
            let other_edit = actors
                .actor_stock_override(id, other, ctx)?
                .map(|amount| (other, amount));
            (stock, other_edit)
        };
        Ok(NativeActorStock {
            id,
            stock,
            kind,
            amount,
            other_edit,
            last_active: now,
        })
    }
}

fn payer<'a, C: FnMut() -> bool>(
    actors: &'a AgentRows<'_>,
    commanded: &'a BTreeMap<String, CommandAgentResourceUpdate>,
    id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<Payer<'a>>> {
    let Some(actor) = actors.read(id, ctx)? else {
        return Ok(None);
    };
    pay_lookup(commanded.len(), id, ctx)?;
    Ok(Some(Payer {
        actor,
        commanded: commanded.get(id),
    }))
}

fn invalid_balance<C: FnMut() -> bool>(
    operation: &str,
    error: StockError,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> PagedActionError {
    match paid_diagnostic::prepare(
        format_args!("transfer {operation} failed: {error:?}"),
        size_of::<WorldError>(),
        maximum,
        "resource transfer balance diagnostic",
        ctx,
    ) {
        Ok((reason, fee)) => StageError::PaidWorld {
            error: WorldError::ResourceBalanceInvalid { reason },
            _fee: fee,
        }
        .into(),
        Err(error) => error,
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Consume the original settled FIFO selection after the Rule phases.
    // dark: #8600
    pub(super) fn publish_resource_transfer<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let envelope = self.admitted_rule_action(front, &settled)?;
        self.contribute(|ctx| {
            ctx.charge_work(3, size_of::<crate::ActionEnvelope>() as u64)?;
            Ok(())
        })?;
        let (from, to, kind, amount, emitted) = match &envelope.action {
            Action::TransferResource {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => (from_agent_id, to_agent_id, *kind, *amount, false),
            Action::EmitResourceTransfer {
                from_agent_id,
                to_agent_id,
                kind,
                amount,
            } => (from_agent_id, to_agent_id, *kind, *amount, true),
            _ => return Ok(None),
        };
        let transfer = Transfer {
            from,
            to,
            kind,
            amount,
            emitted,
        };
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("resource transfer Stage");
        let commanded = stage
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        let guard = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, size_of::<PreparedGuard>() as u64)?;
                    Ok::<_, PagedActionError>(tx.guard())
                })
            })
        })?;
        let source = TransferStage {
            stage,
            commanded,
            guard,
        };
        let (body, stocks) = self.contribute(|ctx| {
            self.prepare_resource_transfer(front.original.id, transfer, source, maximum, ctx)
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.contribute(|ctx| {
            ctx.charge_work(2, size_of::<usize>() as u64)?;
            Ok(())
        })?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("resource transfer Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let index = stage.private_event_count();
        let materials = &mut self.materials;
        let (event, materials) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let event = ctx.wrap_tick_domain_event(meta, body, maximum)?;
                    let materials = stocks
                        .is_some()
                        .then(|| materials.prepare_normalization(maximum, ctx))
                        .transpose()?;
                    Ok::<_, PagedActionError>((event, materials))
                })
            })
        })?;
        let agents = &mut self.agents;
        let original = ResourceTransferPublication {
            action_id: front.original.id,
            event,
            stocks,
        };
        let id = stage.append_indexed_resource_transfer_using(control, original, |body| {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
            })
        })?;
        if let Some(materials) = materials {
            materials.apply();
        }
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }

    fn prepare_resource_transfer(
        &self,
        id: u64,
        transfer: Transfer<'_>,
        source: TransferStage<'_, '_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(OwnedTickDomainEvent, Option<PreparedNativeActorStocks>)> {
        let TransferStage {
            stage,
            commanded,
            guard,
        } = source;
        let Transfer {
            from,
            to,
            kind,
            amount,
            emitted,
        } = transfer;
        if emitted && amount <= 0 {
            let reason = RejectReasonParts::InvalidAmount { amount };
            return Ok((rejection(id, reason, maximum, ctx)?, None));
        }
        let Some(sender) = payer(&self.agents, commanded, from, ctx)? else {
            let reason = RejectReasonParts::AgentNotFound { agent_id: from };
            return Ok((rejection(id, reason, maximum, ctx)?, None));
        };
        let Some(receiver) = payer(&self.agents, commanded, to, ctx)? else {
            let reason = RejectReasonParts::AgentNotFound { agent_id: to };
            return Ok((rejection(id, reason, maximum, ctx)?, None));
        };
        if !emitted {
            return Ok((
                denied(id, "transfer requires rule module", maximum, ctx)?,
                None,
            ));
        }
        if self
            .organization
            .actor_has_unbuilt_pioneer_lease(from, &self.factories, ctx)?
        {
            return Ok((
                denied(
                    id,
                    "pioneer_lease_escrow_requires_starter_factory_built",
                    maximum,
                    ctx,
                )?,
                None,
            ));
        }
        ctx.charge_work(
            24,
            (2 * size_of::<oasis7_agent_api::world_action::GeoPos>()) as u64,
        )?;
        if space_distance_cm(sender.actor.position(), receiver.actor.position()) > 0 {
            let reason = RejectReasonParts::AgentsNotCoLocated {
                agent_id: from,
                other_agent_id: to,
            };
            return Ok((rejection(id, reason, maximum, ctx)?, None));
        }
        ctx.charge_work(1, (from.len() + to.len()) as u64)?;
        let same = from == to;
        if kind == ResourceKind::Data && !same && !self.data_permissions.granted(from, to, ctx)? {
            let (note, _fee) = paid_diagnostic::prepare(
                format_args!(
                    "data transfer denied: missing access grant owner={from} grantee={to}"
                ),
                0,
                maximum,
                "resource transfer permission diagnostic",
                ctx,
            )?;
            return Ok((denied(id, &note, maximum, ctx)?, None));
        }
        let available = sender.amount(&self.agents, from, kind, ctx)?;
        if available < amount {
            let reason = RejectReasonParts::InsufficientResource {
                agent_id: from,
                kind: &kind,
                requested: amount,
                available,
            };
            return Ok((rejection(id, reason, maximum, ctx)?, None));
        }
        let now = self.clock.time();
        let (remainder, received) = if same {
            (available, None)
        } else {
            let starting = receiver.amount(&self.agents, to, kind, ctx)?;
            let remainder = checked_resource_remove_v1(kind, available, amount)
                .map_err(|error| invalid_balance("remove", error, maximum, ctx))?;
            let received = checked_resource_add_v1(kind, starting, amount)
                .map_err(|error| invalid_balance("add", error, maximum, ctx))?;
            (
                remainder,
                Some(receiver.stock(&self.agents, to, kind, received, now, ctx)?),
            )
        };
        let sender = sender.stock(&self.agents, from, kind, remainder, now, ctx)?;
        let event = ctx.construct_tick_domain_event_body(
            DomainEventParts::ResourceTransferred {
                from_agent_id: from,
                to_agent_id: to,
                kind: &kind,
                amount,
            },
            maximum,
        )?;
        let input = NativeResourceTransferStock {
            action_id: id,
            guard,
            original: event.value(),
            stocks: [Some(sender), received],
        };
        let stocks = stage.prepare_native_resource_transfer_stocks(input, maximum, ctx)?;
        Ok((event, Some(stocks)))
    }
}

pub(super) fn reward_electricity<C: FnMut() -> bool>(
    agents: &AgentRows<'_>,
    commanded: &BTreeMap<String, CommandAgentResourceUpdate>,
    target: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<i64>> {
    payer(agents, commanded, target, ctx)?
        .map(|p| p.amount(agents, target, ResourceKind::Electricity, ctx))
        .transpose()
}
pub(super) fn power_input<'a, C: FnMut() -> bool>(
    agents: &'a AgentRows<'_>,
    commanded: &'a BTreeMap<String, CommandAgentResourceUpdate>,
    (action_id, guard): (u64, PreparedGuard),
    original: &'a DomainEvent,
    now: u64,
    amount: i64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<NativeResourceTransferStock<'a>> {
    let DomainEvent::PowerRedeemed {
        target_agent_id,
        granted_power_units,
        ..
    } = original
    else {
        return Err(PagedActionError::Invalid("power grant required"));
    };
    let target = payer(agents, commanded, target_agent_id, ctx)?
        .ok_or(PagedActionError::Invalid("power target missing"))?;
    let kind = ResourceKind::Electricity;
    if target
        .amount(agents, target_agent_id, kind, ctx)?
        .checked_add(*granted_power_units)
        != Some(amount)
    {
        return Err(PagedActionError::Invalid("power stock changed"));
    }
    let stock = target.stock(agents, target_agent_id, kind, amount, now, ctx)?;
    Ok(NativeResourceTransferStock {
        action_id,
        guard,
        original,
        stocks: [Some(stock), None],
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_resource_transfer_tests.rs"]
mod tests;
