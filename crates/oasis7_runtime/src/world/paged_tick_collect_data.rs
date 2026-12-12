//! Native ordinary Data collection and its checked two-currency result.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{PreparedBuildActor, pay_lookup},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::module_charge::{
    NativeActorStock, PreparedNativeActorStocks,
};
use crate::world::{
    effect_event_stage::StageError, paged_actions::PagedActionError, paid_diagnostic,
};
use crate::{Action, CausedBy, DomainEvent, WorldError};
use oasis7_agent_api::world_action::ResourceKind;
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
    TickEventMeta,
};

/// The native two-currency change calculated for the selected collector.
pub(in crate::world) struct NativeCollectDataStock<'a> {
    guard: PreparedGuard,
    action: u64,
    body: &'a DomainEvent,
    stock: NativeActorStock<'a>,
    electricity_before: i64,
    data_before: i64,
}

impl<'a> NativeCollectDataStock<'a> {
    pub(in crate::world) fn into_stage_input(
        self,
    ) -> (
        PreparedGuard,
        u64,
        &'a DomainEvent,
        NativeActorStock<'a>,
        [i64; 2],
    ) {
        (
            self.guard,
            self.action,
            self.body,
            self.stock,
            [self.electricity_before, self.data_before],
        )
    }
}

pub(in crate::world) struct CollectDataPublication {
    action_id: u64,
    event: OwnedTickEvent,
    stocks: Option<PreparedNativeActorStocks>,
}

impl CollectDataPublication {
    pub(in crate::world) fn into_stage_input(
        self,
    ) -> (u64, OwnedTickEvent, Option<PreparedNativeActorStocks>) {
        (self.action_id, self.event, self.stocks)
    }
}

struct CollectDataWrites {
    stock: PreparedNativeActorStocks,
    activity: PreparedBuildActor,
}

fn rejection<C: FnMut() -> bool>(
    action_id: u64,
    reason: RejectReasonParts<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

fn invalid_balance<C: FnMut() -> bool>(
    operation: &str,
    error: StockError,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> PagedActionError {
    match paid_diagnostic::prepare(
        format_args!("data collection {operation} failed: {error:?}"),
        size_of::<WorldError>(),
        maximum,
        "data collection balance diagnostic",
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
    // dark: #8600
    pub(super) fn publish_collect_data<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>, PagedActionError> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.contribute(|ctx| {
            ctx.charge_work(3, size_of::<crate::ActionEnvelope>() as u64)?;
            Ok(())
        })?;
        let Action::CollectData {
            collector_agent_id,
            electricity_cost,
            data_amount,
        } = &selected.action
        else {
            return Ok(None);
        };
        let collector = collector_agent_id.as_str();
        let (electricity_cost, data_amount) = (*electricity_cost, *data_amount);
        self.ensure_tick_journal_stage()?;
        let stage = self.commands.stage.as_ref().expect("Data collection Stage");
        let stocks = stage
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        let id = front.original.id;
        let guard = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(1, size_of::<PreparedGuard>() as u64)?;
                    Ok::<_, PagedActionError>(tx.guard())
                })
            })
        })?;
        let now = self.clock.time();
        let (event, writes) = self.contribute(|ctx| {
            let Some(retained) = self.agents.resources(collector, ctx)? else {
                let reason = RejectReasonParts::AgentNotFound {
                    agent_id: collector,
                };
                return Ok((rejection(id, reason, maximum, ctx)?, None));
            };
            if let Some(amount) = [electricity_cost, data_amount]
                .into_iter()
                .find(|amount| *amount <= 0)
            {
                return Ok((
                    rejection(
                        id,
                        RejectReasonParts::InvalidAmount { amount },
                        maximum,
                        ctx,
                    )?,
                    None,
                ));
            }
            pay_lookup(stocks.len(), collector, ctx)?;
            let staged = stocks.get(collector).map(|row| &row.resources);
            let source = staged.unwrap_or(retained);
            let amount = |kind, ctx: &mut ControlPageContext<'_, C>| {
                ctx.charge_work(4, (2 * size_of::<(ResourceKind, i64)>()) as u64)?;
                let base = source.get(kind);
                if staged.is_some() {
                    Ok(base)
                } else {
                    Ok::<_, PagedActionError>(
                        self.agents
                            .actor_stock_override(collector, kind, ctx)?
                            .unwrap_or(base),
                    )
                }
            };
            let available = amount(ResourceKind::Electricity, ctx)?;
            if available < electricity_cost {
                let reason = RejectReasonParts::InsufficientResource {
                    agent_id: collector,
                    kind: &ResourceKind::Electricity,
                    requested: electricity_cost,
                    available,
                };
                return Ok((rejection(id, reason, maximum, ctx)?, None));
            }
            let data_before = amount(ResourceKind::Data, ctx)?;
            let electricity =
                checked_resource_remove_v1(ResourceKind::Electricity, available, electricity_cost)
                    .map_err(|error| invalid_balance("electricity debit", error, maximum, ctx))?;
            let data = checked_resource_add_v1(ResourceKind::Data, data_before, data_amount)
                .map_err(|error| invalid_balance("data credit", error, maximum, ctx))?;
            let event = ctx.construct_tick_domain_event_body(
                DomainEventParts::DataCollected {
                    collector_agent_id: collector,
                    electricity_cost,
                    data_amount,
                },
                maximum,
            )?;
            let stock = NativeCollectDataStock {
                guard,
                action: id,
                body: event.value(),
                stock: NativeActorStock {
                    id: collector,
                    stock: source,
                    kind: ResourceKind::Electricity,
                    amount: electricity,
                    other_edit: Some((ResourceKind::Data, data)),
                    last_active: now,
                },
                electricity_before: available,
                data_before,
            };
            let stock = stage.prepare_native_collect_data_stock(stock, maximum, ctx)?;
            let activity = self.agents.prepare_build_actor(collector, None, now, ctx)?;
            Ok((event, Some(CollectDataWrites { stock, activity })))
        })?;
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.contribute(|ctx| {
            ctx.charge_work(2, size_of::<usize>() as u64)?;
            Ok(())
        })?;
        let control = self.control;
        let stage = self.commands.stage.as_mut().expect("Data collection Stage");
        let index = stage.private_event_count();
        let cause = CausedBy::Action(id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let materials = &mut self.materials;
        let (event, materials) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let event = ctx.wrap_tick_domain_event(meta, event, maximum)?;
                    let materials = writes
                        .is_some()
                        .then(|| materials.prepare_normalization(maximum, ctx))
                        .transpose()?;
                    Ok::<_, PagedActionError>((event, materials))
                })
            })
        })?;
        let (stocks, activity) = match writes {
            Some(CollectDataWrites { stock, activity }) => (Some(stock), Some(activity)),
            None => (None, None),
        };
        let original = CollectDataPublication {
            action_id: id,
            event,
            stocks,
        };
        let agents = &mut self.agents;
        let id = stage.append_indexed_collect_data_using(control, original, |body| {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
            })
        })?;
        if let Some(activity) = activity {
            activity.apply(agents);
        }
        if let Some(materials) = materials {
            materials.apply();
        }
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
}

#[cfg(test)]
#[path = "paged_tick_collect_data_tests.rs"]
mod tests;
