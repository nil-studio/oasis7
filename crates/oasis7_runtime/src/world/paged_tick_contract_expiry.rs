//! Sort the current live contracts by embedded ID before any lifecycle writes.
use super::*;
use crate::domains::institutions::economic_contract_expiry::{Candidate, Expiry, PlannedExpiry};
use oasis7_world_state::control_page_cbor::OwnedTickEvent;
use oasis7_world_state::world::economic_contract_publication::AtomicContractExpiry;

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
// The native selector runs in one existing contribution. A paid provider
// instead needs short loans: it re-enters the same indexed control while
// polling cancellation, charging work and decoding its raw output.
trait ExpiryBudget {
    type Cancel: FnMut() -> bool;

    fn access<T>(
        &mut self,
        f: impl FnOnce(&mut ControlPageContext<'_, Self::Cancel>) -> Result<T>,
    ) -> Result<T>;
}

impl<C: FnMut() -> bool> ExpiryBudget for ControlPageContext<'_, C> {
    type Cancel = C;

    fn access<T>(
        &mut self,
        f: impl FnOnce(&mut ControlPageContext<'_, C>) -> Result<T>,
    ) -> Result<T> {
        f(self)
    }
}

impl<R, W, C> ExpiryBudget for &TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    type Cancel = C;

    fn access<T>(
        &mut self,
        f: impl FnOnce(&mut ControlPageContext<'_, C>) -> Result<T>,
    ) -> Result<T> {
        self.contribute(f)
    }
}

impl ContractRows<'_> {
    fn due(
        &self,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<Vec<Due>>> {
        self.select_due(maximum, ctx, |row, _| {
            Ok(AtomicContractExpiry::due_at(row, now))
        })
    }

    // Select only after resolving the latest FIFO overlay. A failed decision
    // drops the entire reserved prefix before publication can begin.
    fn select_due<'a, B, D, F>(
        &'a self,
        maximum: usize,
        budget: &mut B,
        mut decide: F,
    ) -> Result<ReservedValue<Vec<Due>>>
    where
        B: ExpiryBudget,
        D: PlannedExpiry<'a>,
        F: FnMut(&'a EconomicContractState, &mut B) -> Result<Option<D>>,
    {
        budget.access(|ctx| self.qualify(ctx))?;
        let base = &self.base.economic_contracts;
        let capacity = add(base.len(), self.patches.len())?;
        let outer = capacity.checked_mul(size_of::<Due>()).ok_or_else(invalid)?;
        let fee = budget.access(|ctx| reserve(outer, maximum, ctx))?;
        let mut remaining = maximum.checked_sub(outer).ok_or_else(invalid)?;
        let mut rows = Vec::with_capacity(capacity);
        if rows.capacity() != capacity {
            return Err(invalid());
        }
        let mut longest = 0;
        for (ordinal, id) in base.keys().chain(self.patches.keys()).enumerate() {
            let current = budget.access(|ctx| {
                ctx.charge_work(1, id.len() as u64)?;
                if ordinal >= base.len() {
                    pay_lookup(base.len(), id, ctx)?;
                    if base.contains_key(id) {
                        return Ok(None);
                    }
                }
                Ok(Some(self.current(id, ctx)?.ok_or_else(invalid)?.terms))
            })?;
            let Some(row) = current else {
                continue;
            };
            let Some(expiry) = decide(row, budget)? else {
                continue;
            };
            longest = longest.max(row.contract_id.len());
            let bytes = add(
                add(size_of::<DomainEvent>(), row.contract_id.len())?,
                add(row.creator_agent_id.len(), row.counterparty_agent_id.len())?,
            )?;
            let paid = budget.access(|ctx| reserve(bytes, remaining, ctx))?;
            remaining = remaining.checked_sub(bytes).ok_or_else(invalid)?;
            rows.push(Due {
                ordinal,
                event: paid.retain(expiry.into_event()),
            });
        }
        let visits = rows
            .len()
            .checked_mul((usize::BITS - rows.len().leading_zeros()) as usize)
            .and_then(|v| v.checked_mul(4))
            .ok_or_else(invalid)?;
        budget.access(|ctx| {
            ctx.charge_work(
                visits as u64,
                visits.checked_mul(longest).ok_or_else(invalid)? as u64,
            )?;
            Ok(())
        })?;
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
        self.publish_selected_expiries(now, maximum, due)
    }

    /// Private post-FIFO delivery. The caller supplies an admitted session
    /// on this control page and must discard the candidate on any error.
    /// Do not hold a contribution across a provider call or settlement.
    #[allow(dead_code)] // #11649: pending governed post-FIFO source selection
    pub(in super::super) fn stage_contract_expiries<S, T>(
        &mut self,
        maximum: usize,
        session: S,
        decide: impl for<'a> FnMut(&mut S, Candidate<'a>) -> Result<Option<Expiry<'a>>>,
        finish: impl FnOnce(S) -> Result<T>,
    ) -> Result<T> {
        let (due, receipt) = self.scan_expiries(maximum, session, decide, finish)?;
        self.publish_selected_expiries(self.clock.time(), maximum, due)?;
        Ok(receipt)
    }

    // A paid batch keeps the shared frame loan until finish. Only the
    // settled selection survives that loan, before any exclusive writes.
    fn scan_expiries<S, T>(
        &self,
        maximum: usize,
        mut session: S,
        mut decide: impl for<'a> FnMut(&mut S, Candidate<'a>) -> Result<Option<Expiry<'a>>>,
        finish: impl FnOnce(S) -> Result<T>,
    ) -> Result<(ReservedValue<Vec<Due>>, T)> {
        let now = self.clock.time();
        let mut reader = self;
        let due = self.contracts.select_due(maximum, &mut reader, |row, _| {
            decide(&mut session, Candidate::new(row, now))
        })?;
        let receipt = finish(session)?;
        Ok((due, receipt))
    }

    fn publish_selected_expiries(
        &mut self,
        now: u64,
        maximum: usize,
        due: ReservedValue<Vec<Due>>,
    ) -> Result<()> {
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
                let expiry = AtomicContractExpiry::for_publication(row).ok_or_else(invalid)?;
                let mut bytes = size_of::<EconomicContractState>();
                for s in [
                    row.contract_id.as_str(),
                    &row.creator_agent_id,
                    &row.counterparty_agent_id,
                    &row.description,
                    AtomicContractExpiry::NOTES,
                ] {
                    bytes = add(bytes, s.len())?;
                }
                let fee = reserve(bytes, maximum, ctx)?;
                let row = fee.retain(expiry.project(now));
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

#[cfg(all(test, feature = "wasmtime"))]
#[path = "../../tests/unit/contract_expiry_post_fifo_tests.rs"]
mod tests;
