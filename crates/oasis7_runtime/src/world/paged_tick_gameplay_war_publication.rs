//! Publish the exact war settlement and reuse the private indexed actor and score maps.
use super::super::{Admitted, Update};
use super::{
    TickFrame,
    agents::{AgentRows, pay_lookup},
    build_factory::MapGrowth,
};
use crate::world::{
    capability_authorization_command_stage::{
        IndexedCommandControl, TrustedCommandStage, module_charge::PreparedWarStock,
    },
    effect_event_stage::StageError,
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    DomainEvent, WarParticipantOutcome, WorldError, WorldEvent, WorldEventBody, WorldState,
};
use oasis7_agent_api::{
    world_action::ResourceKind,
    world_resource::{StockError, checked_resource_remove_v1},
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent},
    state::TickWarFields,
    world::alliance_war_publication::{
        WarConclusionFields, WarDeclarationFields, war_resource_update,
    },
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "paid Tick war publication";

fn invalid() -> PagedActionError {
    PagedActionError::Invalid(CAPACITY)
}

#[derive(Default)]
pub(super) struct WarRows {
    settled: BTreeMap<String, Update<usize>>,
    nodes: Option<MemoryReservation>,
}

impl WarRows {
    pub(super) fn is_settled<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        if self
            .nodes
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        pay_lookup(self.settled.len(), key, ctx)?;
        let entry = self.settled.get(key);
        if entry.is_some_and(|row| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
        }) {
            return Err(invalid());
        }
        Ok(entry.is_some())
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        key: &str,
        slot: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(Update<usize>, MapGrowth)> {
        if self.is_settled(key, ctx)? {
            return Err(invalid());
        }
        let count = self.settled.len().checked_add(1).ok_or_else(invalid)?;
        let growth =
            MapGrowth::prepare::<String, Update<usize>, _>(count, self.nodes.as_ref(), ctx)?;
        pay_lookup(count, key, ctx)?;
        let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        Ok((Update::new(key, Admitted::new(slot, fee), ctx)?, growth))
    }

    pub(super) fn project<'a, C: FnMut() -> bool>(
        &'a self,
        state: &WorldState,
        events: &'a [WorldEvent],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<WarProjection<'a>>> {
        if self.settled.is_empty() {
            return Ok(None);
        }
        let count = self.settled.len();
        let bytes = count
            .checked_mul(size_of::<(&str, WarConclusionFields<'_>)>())
            .ok_or_else(invalid)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut settled = Vec::with_capacity(count);
        if settled.capacity() != count {
            return Err(invalid());
        }
        for key in state.wars.keys() {
            ctx.charge_work(8, 8_u64.saturating_mul(key.len() as u64))?;
        }
        for (key, row) in &self.settled {
            if !self.is_settled(key, ctx)? {
                return Err(invalid());
            }
            ctx.charge_work(12, 12_u64.saturating_mul(key.len() as u64))?;
            let event = events.get(row.value).ok_or_else(invalid)?;
            let WorldEventBody::Domain(body) = &event.body else {
                return Err(invalid());
            };
            let (actual, conclusion) =
                WarConclusionFields::from_event(body, event.time).ok_or_else(invalid)?;
            if actual != key {
                return Err(invalid());
            }
            settled.push((key.as_str(), conclusion));
        }
        Ok(Some(WarProjection { settled, _fee: fee }))
    }
}

pub(super) struct WarProjection<'a> {
    settled: Vec<(&'a str, WarConclusionFields<'a>)>,
    _fee: MemoryReservation,
}

impl WarProjection<'_> {
    pub(super) fn fields<'a>(
        &'a self,
        declared: &'a [(&'a str, &'a crate::WarState)],
    ) -> TickWarFields<'a> {
        // War and contracts write the same latest score map.
        TickWarFields {
            declared,
            settled: &self.settled,
            reputation: &[],
        }
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn publish_due_wars(&mut self, maximum: usize) -> Result<()> {
        loop {
            if self.try_publish_next_due_governed_conflict_war(maximum)? {
                continue;
            }
            let Some(event) = self.prepare_due_war(maximum)? else {
                break;
            };
            self.publish_war_conclusion(event, maximum)?;
        }
        Ok(())
    }

    pub(super) fn publish_war_conclusion(
        &mut self,
        event: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<()> {
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted war conclusion Stage");
        let fields = stage.indexed_state_root_fields(self.control)?;
        let slot = fields.events.len();
        let DomainEvent::WarConcluded { war_id, .. } = event.value() else {
            return Err(invalid());
        };
        let (mut index, growth) = self.contribute(|ctx| {
            pay_lookup(self.base.state.wars.len(), war_id, ctx)?;
            if self
                .war_declarations
                .get(&self.base.state, war_id, ctx)?
                .is_none()
            {
                let (reason, fee) = paid_diagnostic::prepare(
                    format_args!("war not found for conclusion: {war_id}"),
                    size_of::<WorldError>(),
                    maximum,
                    CAPACITY,
                    ctx,
                )?;
                return Err(StageError::PaidWorld {
                    error: WorldError::ResourceBalanceInvalid { reason },
                    _fee: fee,
                }
                .into());
            }
            self.wars.prepare(war_id, slot, ctx)
        })?;
        let meta = stage.module_event_metadata();
        let event = self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, event, maximum)?))?;
        let materials = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| self.materials.prepare_normalization(maximum, ctx))
        })?;

        let control = self.control;
        let actors = &self.agents;
        let contracts = &mut self.contracts;
        self.commands
            .stage
            .as_mut()
            .expect("admitted war conclusion Stage")
            .append_indexed_war_conclusion(control, event, |stage, outcome| {
                let prepared = prepare_stock(
                    stage,
                    control,
                    actors,
                    WarStock::Settlement(outcome),
                    maximum,
                )?;
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            contracts.contribute_reputation_delta(
                                &outcome.agent_id,
                                outcome.reputation_delta,
                                ctx,
                            )
                        })
                    })
                })?;
                Ok(prepared)
            })?;

        materials.apply();
        growth.apply(&mut self.wars.nodes);
        let key = std::mem::take(&mut index.key);
        self.wars.settled.insert(key, index);
        Ok(())
    }
}

pub(super) enum WarStock<'a> {
    Settlement(&'a WarParticipantOutcome),
    Mobilization(&'a WarDeclarationFields<'a>),
}

impl WarStock<'_> {
    fn actor(&self) -> &str {
        match self {
            Self::Settlement(outcome) => &outcome.agent_id,
            Self::Mobilization(declaration) => declaration.initiator,
        }
    }

    fn update(
        &self,
        kind: ResourceKind,
        current: i64,
    ) -> std::result::Result<Option<i64>, StockError> {
        match self {
            Self::Settlement(outcome) => {
                let delta = match kind {
                    ResourceKind::Electricity => outcome.electricity_delta,
                    ResourceKind::Data => outcome.data_delta,
                };
                war_resource_update(kind, current, delta)
            }
            Self::Mobilization(declaration) => {
                let amount = match kind {
                    ResourceKind::Electricity => declaration.electricity,
                    ResourceKind::Data => declaration.data,
                };
                checked_resource_remove_v1(kind, current, amount).map(Some)
            }
        }
    }

    fn error_label(&self, kind: ResourceKind) -> &'static str {
        match (self, kind) {
            (Self::Settlement(_), ResourceKind::Electricity) => {
                "war electricity outcome apply failed"
            }
            (Self::Settlement(_), ResourceKind::Data) => "war data outcome apply failed",
            (Self::Mobilization(_), ResourceKind::Electricity) => {
                "war mobilization electricity debit failed"
            }
            (Self::Mobilization(_), ResourceKind::Data) => "war mobilization data debit failed",
        }
    }
}

pub(super) fn prepare_stock<R, W, C>(
    stage: &TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    actors: &AgentRows<'_>,
    motion: WarStock<'_>,
    maximum: usize,
) -> Result<PreparedWarStock>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let fields = stage.indexed_state_root_fields(control)?;

    let id = motion.actor();
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                pay_lookup(fields.agent_resources.len(), id, ctx)?;
                let commanded = fields.agent_resources.get(id);
                let stock = match commanded {
                    Some(row) => &row.resources,
                    None => match actors.resources(id, ctx)? {
                        Some(stock) => stock,
                        None => {
                            let (agent_id, fee) = paid_diagnostic::prepare(
                                format_args!("{id}"),
                                size_of::<WorldError>(),
                                maximum,
                                CAPACITY,
                                ctx,
                            )?;
                            return Err(StageError::PaidWorld {
                                error: WorldError::AgentNotFound { agent_id },
                                _fee: fee,
                            }
                            .into());
                        }
                    },
                };
                ctx.charge_work(8, (4 * size_of::<(ResourceKind, i64)>()) as u64)?;
                let mut edit = |kind| {
                    let prior = match commanded {
                        Some(_) => None,
                        None => actors.actor_stock_override(id, kind, ctx)?,
                    };
                    let amount = prior.unwrap_or_else(|| stock.get(kind));
                    match motion.update(kind, amount) {
                        Ok(next) => Ok(next.or(prior).map(|amount| (kind, amount))),
                        Err(error) => {
                            stock_error(id, motion.error_label(kind), error, maximum, ctx)
                        }
                    }
                };
                let resource_edit = edit(ResourceKind::Electricity)?;
                let other_edit = edit(ResourceKind::Data)?;
                stage.prepare_war_stock(id, stock, [resource_edit, other_edit], maximum, ctx)
            })
        })
    })
}

fn stock_error<T, C: FnMut() -> bool>(
    id: &str,
    label: &str,
    error: StockError,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<T> {
    let (reason, fee) = paid_diagnostic::prepare(
        format_args!("{label} for {id}: {error:?}"),
        size_of::<WorldError>(),
        maximum,
        CAPACITY,
        ctx,
    )?;
    Err(StageError::PaidWorld {
        error: WorldError::ResourceBalanceInvalid { reason },
        _fee: fee,
    }
    .into())
}
