//! Native ordinary Data collection and its checked two-currency result.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{PreparedBuildActor, pay_lookup},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::capability_authorization_command_stage::module_charge::{
    NativeActorStock, PreparedNativeActorStocks,
};
use crate::world::event_processing::collect_data_command::{
    CollectDataAuthRead, CollectDataAuthRequest, CollectDataBusinessRead,
    CollectDataBusinessRejection, CollectDataRequest, ValidatedCollectDataCommand,
    VerifiedCollectDataAuth,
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
use oasis7_proto::memory_budget::MemoryReservation;
use oasis7_proto::player_auth::PaidPlayerAuthRefusalV1;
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
        let (business_request, auth_request) = match &selected.action {
            Action::CollectData {
                collector_agent_id,
                electricity_cost,
                data_amount,
            } => (
                CollectDataRequest {
                    collector_agent_id: collector_agent_id.as_str(),
                    electricity_cost: *electricity_cost,
                    data_amount: *data_amount,
                },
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
            } => {
                let business = CollectDataRequest {
                    collector_agent_id: collector_agent_id.as_str(),
                    electricity_cost: *electricity_cost,
                    data_amount: *data_amount,
                };
                (
                    business,
                    Some(CollectDataAuthRequest {
                        business,
                        player_id: player_id.as_str(),
                        public_key: public_key.as_str(),
                        nonce: *nonce,
                        signature: signature.as_str(),
                    }),
                )
            }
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
            let verified_auth = if let Some(request) = &auth_request {
                let mut auth_read = PagedCollectDataAuthRead {
                    starter_claims: &self.starter_claims,
                    collect_data_nonces: &self.collect_data_nonces,
                    ctx,
                };
                match VerifiedCollectDataAuth::verify_with(&mut auth_read, request)? {
                    Ok(witness) => Some(witness),
                    Err(rejected) => {
                        return Ok((
                            collect_data_denied(id, format_args!("{rejected}"), maximum, ctx)?,
                            None,
                        ));
                    }
                }
            } else {
                None
            };
            let mut business_read = PagedCollectDataBusinessRead {
                agents: &self.agents,
                factories: &self.factories,
                organization: &self.organization,
                stocks,
                ctx,
                retained: None,
                source: None,
            };
            let validated = match ValidatedCollectDataCommand::validate_with(
                &mut business_read,
                business_request,
            )? {
                Ok(validated) => validated,
                Err(CollectDataBusinessRejection::PioneerLeaseEscrow) => {
                    return Ok((
                        collect_data_denied(
                            id,
                            format_args!("pioneer_lease_escrow_requires_starter_factory_built"),
                            maximum,
                            ctx,
                        )?,
                        None,
                    ));
                }
                Err(rejected) => {
                    let reason = match rejected {
                        CollectDataBusinessRejection::AgentNotFound(agent_id) => {
                            RejectReasonParts::AgentNotFound { agent_id }
                        }
                        CollectDataBusinessRejection::InvalidAmount(amount) => {
                            RejectReasonParts::InvalidAmount { amount }
                        }
                        CollectDataBusinessRejection::InsufficientElectricity {
                            agent_id,
                            requested,
                            available,
                        } => RejectReasonParts::InsufficientResource {
                            agent_id,
                            kind: &ResourceKind::Electricity,
                            requested,
                            available,
                        },
                        CollectDataBusinessRejection::PioneerLeaseEscrow => unreachable!(),
                    };
                    return Ok((rejection(id, reason, maximum, ctx)?, None));
                }
            };
            let (source, is_staged) = business_read
                .source
                .expect("validated command must resolve stock source");
            let collector = validated.collector_agent_id();
            let electricity_cost = validated.electricity_cost();
            let data_amount = validated.data_amount();
            let available = validated.available_electricity();
            let data_before = {
                ctx.charge_work(4, (2 * size_of::<(ResourceKind, i64)>()) as u64)?;
                let base = source.get(ResourceKind::Data);
                if is_staged {
                    base
                } else {
                    self.agents
                        .actor_stock_override(collector, ResourceKind::Data, ctx)?
                        .unwrap_or(base)
                }
            };
            let electricity =
                checked_resource_remove_v1(ResourceKind::Electricity, available, electricity_cost)
                    .map_err(|error| invalid_balance("electricity debit", error, maximum, ctx))?;
            let data = checked_resource_add_v1(ResourceKind::Data, data_before, data_amount)
                .map_err(|error| invalid_balance("data credit", error, maximum, ctx))?;
            let body = if let Some(auth) = &verified_auth {
                DomainEventParts::DataCollectedAuthenticated {
                    collector_agent_id: collector,
                    electricity_cost,
                    data_amount,
                    player_id: auth.player_id(),
                    public_key: auth.public_key(),
                    nonce: auth.nonce(),
                    signature: auth.signature(),
                }
            } else {
                DomainEventParts::DataCollected {
                    collector_agent_id: collector,
                    electricity_cost,
                    data_amount,
                }
            };
            let event = ctx.construct_tick_domain_event_body(body, maximum)?;
            let nonce = verified_auth
                .as_ref()
                .map(|auth| {
                    self.collect_data_nonces.prepare(
                        auth.player_id(),
                        auth.public_key(),
                        auth.nonce(),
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
}

struct PagedCollectDataSigError(PaidPlayerAuthRefusalV1<MemoryReservation>);

impl std::fmt::Display for PagedCollectDataSigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.message())
    }
}

struct PagedCollectDataAuthRead<'s, 'frame, 'ctx, 'c, C> {
    starter_claims: &'s super::starter_claims::StarterRows<'frame>,
    collect_data_nonces: &'s NonceRows<'frame>,
    ctx: &'ctx mut ControlPageContext<'c, C>,
}

impl<C: FnMut() -> bool> CollectDataAuthRead for PagedCollectDataAuthRead<'_, '_, '_, '_, C> {
    type Error = PagedActionError;
    type SigError = PagedCollectDataSigError;

    fn verify_signature(
        &mut self,
        request: &CollectDataAuthRequest<'_>,
    ) -> Result<Option<Self::SigError>, Self::Error> {
        let auth = CollectDataAuthorizationV1 {
            operation: COLLECT_DATA_SUBMIT_OPERATION,
            electricity_cost: request.business.electricity_cost,
            data_amount: request.business.data_amount,
            player_id: request.player_id,
            public_key: request.public_key,
            nonce: request.nonce,
            signature: request.signature,
        };
        Ok(self
            .ctx
            .verify_tick_collect_data_signature(auth)?
            .map(PagedCollectDataSigError))
    }

    fn starter_oc_binding(
        &mut self,
        player_id: &str,
        public_key: &str,
        collector_agent_id: &str,
    ) -> Result<(usize, bool), Self::Error> {
        self.starter_claims.collect_data_binding(
            player_id,
            public_key,
            collector_agent_id,
            self.ctx,
        )
    }

    fn last_nonce(&mut self, player_id: &str, public_key: &str) -> Result<u64, Self::Error> {
        self.collect_data_nonces
            .last(player_id, public_key, self.ctx)
    }
}

struct PagedCollectDataBusinessRead<'s, 'frame, 'stocks, 'ctx, 'c, C> {
    agents: &'s super::agents::AgentRows<'frame>,
    factories: &'s super::factories::FactoryRows<'frame>,
    organization: &'s super::organization::OrganizationRows<'frame>,
    stocks: &'stocks std::collections::BTreeMap<String, crate::state::CommandAgentResourceUpdate>,
    ctx: &'ctx mut ControlPageContext<'c, C>,
    retained: Option<&'s oasis7_agent_api::world_resource::ResourceStock>,
    source: Option<(&'s oasis7_agent_api::world_resource::ResourceStock, bool)>,
}

impl<'s, 'stocks, C: FnMut() -> bool> CollectDataBusinessRead
    for PagedCollectDataBusinessRead<'s, '_, 'stocks, '_, '_, C>
where
    'stocks: 's,
{
    type Error = PagedActionError;

    fn collector_exists(&mut self, collector_agent_id: &str) -> Result<bool, Self::Error> {
        let Some(retained) = self.agents.resources(collector_agent_id, self.ctx)? else {
            return Ok(false);
        };
        self.retained = Some(retained);
        Ok(true)
    }

    fn has_unbuilt_pioneer_lease(&mut self, collector_agent_id: &str) -> Result<bool, Self::Error> {
        self.organization.actor_has_unbuilt_pioneer_lease(
            collector_agent_id,
            self.factories,
            self.ctx,
        )
    }

    fn available_electricity(&mut self, collector_agent_id: &str) -> Result<i64, Self::Error> {
        pay_lookup(self.stocks.len(), collector_agent_id, self.ctx)?;
        let staged = self
            .stocks
            .get(collector_agent_id)
            .map(|row| &row.resources);
        let retained = self
            .retained
            .expect("collector_exists must succeed before available_electricity");
        let source = staged.unwrap_or(retained);
        self.source = Some((source, staged.is_some()));
        self.ctx
            .charge_work(4, (2 * size_of::<(ResourceKind, i64)>()) as u64)?;
        let base = source.get(ResourceKind::Electricity);
        if staged.is_some() {
            Ok(base)
        } else {
            Ok(self
                .agents
                .actor_stock_override(collector_agent_id, ResourceKind::Electricity, self.ctx)?
                .unwrap_or(base))
        }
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
