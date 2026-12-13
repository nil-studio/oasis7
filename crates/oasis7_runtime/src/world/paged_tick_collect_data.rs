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
use oasis7_proto::collect_data_auth::{COLLECT_DATA_SUBMIT_OPERATION, CollectDataAuthorizationV1};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEvent, RejectReasonParts,
    TickEventMeta,
};

#[path = "paged_tick_collect_data_nonces.rs"]
mod nonces;
pub(super) use nonces::NonceRows;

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
    nonce: Option<nonces::PreparedNonce>,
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
        let (collector, electricity_cost, data_amount, authorization) = match &selected.action {
            Action::CollectData {
                collector_agent_id,
                electricity_cost,
                data_amount,
            } => (
                collector_agent_id.as_str(),
                *electricity_cost,
                *data_amount,
                None,
            ),
            Action::CollectDataAuthenticated {
                collector_agent_id,
                electricity_cost,
                data_amount,
                player_id,
                public_key,
                nonce,
                signature,
            } => (
                collector_agent_id.as_str(),
                *electricity_cost,
                *data_amount,
                Some(CollectDataAuthorizationV1 {
                    operation: COLLECT_DATA_SUBMIT_OPERATION,
                    electricity_cost: *electricity_cost,
                    data_amount: *data_amount,
                    player_id,
                    public_key,
                    nonce: *nonce,
                    signature,
                }),
            ),
            _ => return Ok(None),
        };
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
            if let Some(request) = authorization
                && let Some(event) =
                    self.collect_data_auth_rejection(id, collector, request, maximum, ctx)?
            {
                return Ok((event, None));
            }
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
            let body = if let Some(request) = authorization {
                DomainEventParts::DataCollectedAuthenticated {
                    collector_agent_id: collector,
                    electricity_cost,
                    data_amount,
                    player_id: request.player_id,
                    public_key: request.public_key,
                    nonce: request.nonce,
                    signature: request.signature,
                }
            } else {
                DomainEventParts::DataCollected {
                    collector_agent_id: collector,
                    electricity_cost,
                    data_amount,
                }
            };
            let event = ctx.construct_tick_domain_event_body(body, maximum)?;
            let nonce = authorization
                .map(|request| {
                    self.collect_data_nonces.prepare(
                        request.player_id,
                        request.public_key,
                        request.nonce,
                        maximum,
                        ctx,
                    )
                })
                .transpose()?;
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
            Ok((
                event,
                Some(CollectDataWrites {
                    stock,
                    activity,
                    nonce,
                }),
            ))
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
        let (stocks, activity, nonce) = match writes {
            Some(CollectDataWrites {
                stock,
                activity,
                nonce,
            }) => (Some(stock), Some(activity), nonce),
            None => (None, None, None),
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
        if let Some(nonce) = nonce {
            nonce.install(&mut self.collect_data_nonces);
        }
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
    fn collect_data_auth_rejection(
        &self,
        id: u64,
        collector: &str,
        request: CollectDataAuthorizationV1<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<OwnedTickDomainEvent>, PagedActionError> {
        if let Some(refusal) = ctx.verify_tick_collect_data_signature(request)? {
            return collect_data_denied(
                id,
                format_args!(
                    "authenticated collect_data signature invalid: {}",
                    refusal.message()
                ),
                maximum,
                ctx,
            )
            .map(Some);
        }
        let (matches, correct_actor) = self.starter_claims.collect_data_binding(
            request.player_id,
            request.public_key,
            collector,
            ctx,
        )?;
        if matches != 1 || !correct_actor {
            return collect_data_denied(
                id,
                format_args!("authenticated collect_data requires exactly one starter OC player/key binding for collector {collector}; found {matches}"),
                maximum, ctx,
            ).map(Some);
        }
        let last = self
            .collect_data_nonces
            .last(request.player_id, request.public_key, ctx)?;
        if request.nonce <= last {
            return collect_data_denied(
                id,
                format_args!(
                    "authenticated collect_data nonce replay: expected nonce > {last}, received {}",
                    request.nonce
                ),
                maximum,
                ctx,
            )
            .map(Some);
        }
        Ok(None)
    }
}

fn collect_data_denied<C: FnMut() -> bool>(
    id: u64,
    message: std::fmt::Arguments<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent, PagedActionError> {
    let (note, _fee) = paid_diagnostic::prepare(
        message,
        0,
        maximum,
        "authenticated Data collection diagnostic",
        ctx,
    )?;
    rejection(
        id,
        RejectReasonParts::RuleDenied {
            notes: oasis7_world_state::control_page_cbor::TickTextList::Texts(&[&note]),
        },
        maximum,
        ctx,
    )
}

#[cfg(test)]
#[path = "paged_tick_collect_data_tests.rs"]
pub(super) mod tests;
