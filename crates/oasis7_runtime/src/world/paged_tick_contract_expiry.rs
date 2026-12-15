//! Sort the current live contracts by embedded ID before any lifecycle writes.
use super::*;
use crate::world::gameplay_loop::{expires, expiry_event};
use oasis7_world_state::control_page_cbor::OwnedTickEvent;

pub(in crate::world) struct ContractExpiryEvent(OwnedTickEvent);
impl ContractExpiryEvent {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}
struct Due {
    ordinal: usize,
    event: ReservedValue<DomainEvent>,
}
impl Due {
    fn key(&self) -> (&str, usize) {
        let DomainEvent::EconomicContractExpired { contract_id, .. } = &*self.event else {
            unreachable!()
        };
        (contract_id.as_str(), self.ordinal)
    }
}

fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn reserve(
    n: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<MemoryReservation> {
    if n > maximum {
        return Err(invalid());
    }
    ctx.charge_work(1, n as u64)?;
    Ok(ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?)
}
impl ContractRows<'_> {
    fn due(
        &self,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<Vec<Due>>> {
        self.qualify(ctx)?;
        let base = &self.base.economic_contracts;
        let capacity = add(base.len(), self.patches.len())?;
        let outer = capacity.checked_mul(size_of::<Due>()).ok_or_else(invalid)?;
        let fee = reserve(outer, maximum, ctx)?;
        let mut remaining = maximum.checked_sub(outer).ok_or_else(invalid)?;
        let mut rows = Vec::with_capacity(capacity);
        if rows.capacity() != capacity {
            return Err(invalid());
        }
        let mut longest = 0;
        for (ordinal, id) in base.keys().chain(self.patches.keys()).enumerate() {
            ctx.charge_work(1, id.len() as u64)?;
            if ordinal >= base.len() {
                pay_lookup(base.len(), id, ctx)?;
                if base.contains_key(id) {
                    continue;
                }
            }
            let row = self.current(id, ctx)?.ok_or_else(invalid)?.terms;
            if !expires(row, now) {
                continue;
            }
            longest = longest.max(row.contract_id.len());
            let bytes = add(
                add(size_of::<DomainEvent>(), row.contract_id.len())?,
                add(row.creator_agent_id.len(), row.counterparty_agent_id.len())?,
            )?;
            let paid = reserve(bytes, remaining, ctx)?;
            remaining = remaining.checked_sub(bytes).ok_or_else(invalid)?;
            rows.push(Due {
                ordinal,
                event: paid.retain(expiry_event(row)),
            });
        }
        let visits = rows
            .len()
            .checked_mul((usize::BITS - rows.len().leading_zeros()) as usize)
            .and_then(|v| v.checked_mul(4))
            .ok_or_else(invalid)?;
        ctx.charge_work(
            visits as u64,
            visits.checked_mul(longest).ok_or_else(invalid)? as u64,
        )?;
        rows.sort_unstable_by(|a, b| a.key().cmp(&b.key()));
        Ok(fee.retain(rows))
    }
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in super::super) fn publish_expiries(&mut self, maximum: usize) -> Result<()> {
        let now = self.clock.time();
        let due = self.contribute(|ctx| self.contracts.due(now, maximum, ctx))?;
        for item in due.iter() {
            let body = &*item.event;
            let DomainEvent::EconomicContractExpired {
                contract_id,
                creator_agent_id,
                counterparty_agent_id,
                creator_reputation_delta,
                counterparty_reputation_delta,
            } = body
            else {
                return Err(invalid());
            };
            let (event, patch, materials) = self.contribute(|ctx| {
                let row = self
                    .contracts
                    .current(contract_id, ctx)?
                    .ok_or_else(invalid)?
                    .terms;
                if !matches!(
                    row.status,
                    EconomicContractStatus::Accepted | EconomicContractStatus::Open
                ) || row.fulfillment_kind
                    != crate::EconomicContractFulfillmentKind::AtomicExchange
                {
                    return Err(invalid());
                }
                let notes = "auto expired by gameplay lifecycle";
                let mut bytes = size_of::<EconomicContractState>();
                for s in [
                    row.contract_id.as_str(),
                    &row.creator_agent_id,
                    &row.counterparty_agent_id,
                    &row.description,
                    notes,
                ] {
                    bytes = add(bytes, s.len())?;
                }
                let fee = reserve(bytes, maximum, ctx)?;
                let row = fee.retain(EconomicContractState {
                    contract_id: row.contract_id.clone(),
                    creator_agent_id: row.creator_agent_id.clone(),
                    counterparty_agent_id: row.counterparty_agent_id.clone(),
                    description: row.description.clone(),
                    status: EconomicContractStatus::Expired,
                    settled_at: Some(now),
                    settlement_success: Some(false),
                    transfer_amount: 0,
                    tax_amount: 0,
                    settlement_notes: Some(notes.into()),
                    ..*row
                });
                let patch = self.contracts.prepare(
                    contract_id,
                    ContractPatch {
                        open_or_accepted: None,
                        terminal: Some(TerminalContract {
                            row,
                            evidence: None,
                            observation_ordinal: None,
                            organization_position: self.organization.input_position(),
                            prior_organization_edits: false,
                        }),
                    },
                    ctx,
                )?;
                let meta = self
                    .commands
                    .stage
                    .as_ref()
                    .ok_or_else(invalid)?
                    .module_event_metadata();
                let domain = ctx.clone_tick_domain_event_graph(body, maximum)?;
                let materials = self.materials.prepare_ledger_writes(
                    &MaterialLedgerId::World,
                    std::iter::empty,
                    false,
                    maximum,
                    ctx,
                )?;
                Ok((
                    ctx.wrap_tick_domain_event(meta, domain, maximum)?,
                    patch,
                    materials,
                ))
            })?;
            let control = self.control;
            let agents = &mut self.agents;
            let contracts = &mut self.contracts;
            self.commands
                .stage
                .as_mut()
                .ok_or_else(invalid)?
                .append_system_tail(
                    control,
                    super::super::SystemTailEvent::Contract(ContractExpiryEvent(event)),
                    |body| {
                        control.with_io(|tx, _, _, ctx| {
                            tx.contribute(|_| {
                                ctx.contribute(|ctx| {
                                    for (id, delta) in [
                                        (creator_agent_id, *creator_reputation_delta),
                                        (counterparty_agent_id, *counterparty_reputation_delta),
                                    ] {
                                        contracts.contribute_reputation_delta(id, delta, ctx)?;
                                        if agents.read(id, ctx)?.is_some() {
                                            agents
                                                .prepare_build_actor(id, None, now, ctx)?
                                                .apply(agents);
                                        }
                                    }
                                    agents.route_mailbox_data(body, maximum, ctx)
                                })
                            })
                        })
                    },
                )?;
            patch.apply(contracts);
            materials.apply(&mut self.materials);
        }
        Ok(())
    }
}
