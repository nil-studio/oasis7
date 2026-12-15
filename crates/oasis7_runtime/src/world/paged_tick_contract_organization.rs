//! Lend the native Tick's actual Organization prefix to Contract settlement.
use super::super::{alliance_rows::AllianceRows, organization::OrganizationRows};
use super::*;
use oasis7_world_state::world_rules::OrganizationAvailabilityRead;

pub(super) enum ContractOrganizationSource<'a> {
    Detached(&'a [OrganizationActivityStage<'a>]),
    Current(&'a OrganizationRows<'a>, &'a AllianceRows<'a>),
}

pub(in super::super) struct PriorObservations<'a> {
    slots: Vec<Option<(usize, &'a OwnedOrganizationAtomicSettlementDelta)>>,
    pub(in super::super) stage_count: usize,
    pub(in super::super) fee: MemoryReservation,
}

impl<'a> PriorObservations<'a> {
    pub(in super::super) fn positioned(
        &self,
    ) -> impl Iterator<Item = (usize, &'a OwnedOrganizationAtomicSettlementDelta)> + '_ {
        self.slots.iter().flatten().copied()
    }
    #[cfg(test)]
    pub(super) fn ordered(
        &self,
    ) -> impl Iterator<Item = &'a OwnedOrganizationAtomicSettlementDelta> + '_ {
        self.positioned().map(|(_, v)| v)
    }
}

impl ContractRows<'_> {
    pub(in super::super) fn prior_observations<'r, C: FnMut() -> bool>(
        &'r self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PriorObservations<'r>> {
        self.qualify(ctx)?;
        let count = self.observation_count;
        let bytes = count
            .checked_mul(size_of::<
                Option<(usize, &OwnedOrganizationAtomicSettlementDelta)>,
            >())
            .filter(|&bytes| bytes <= maximum)
            .ok_or_else(invalid)?;
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut slots = vec![None; count];
        if slots.capacity() != count {
            return Err(invalid());
        }
        let mut stage_count = 0usize;
        let mut found = 0usize;
        if count != 0 {
            for key in self.patches.keys() {
                ctx.charge_work(1, 0)?;
                let Some(terminal) = self
                    .patch(key, ctx)?
                    .and_then(|patch| patch.terminal.as_ref())
                else {
                    continue;
                };
                let Some(evidence) = &terminal.evidence else {
                    continue;
                };
                let slot = terminal
                    .observation_ordinal
                    .and_then(|ordinal| slots.get_mut(ordinal))
                    .ok_or_else(invalid)?;
                if !evidence.uses_budget(ctx.memory_budget())
                    || slot
                        .replace((terminal.organization_position, evidence))
                        .is_some()
                {
                    return Err(invalid());
                }
                found = found.checked_add(1).ok_or_else(invalid)?;
                stage_count = stage_count
                    .checked_add(evidence.change().stages().len())
                    .ok_or_else(invalid)?;
            }
        }
        if found != count {
            return Err(invalid());
        }
        Ok(PriorObservations {
            slots,
            stage_count,
            fee,
        })
    }
}

impl<C: FnMut() -> bool> ContractSource<'_, '_, '_, '_, C> {
    pub(super) fn observe_settlement(
        &mut self,
        origin: ContractOrganizationSource<'_>,
        settled: &EconomicContractState,
        now: WorldTime,
        world_binding: Option<&str>,
        maximum: usize,
    ) -> Result<(Option<OwnedOrganizationAtomicSettlementDelta>, bool)> {
        let base = self.contracts.base;
        let output = match origin {
            ContractOrganizationSource::Detached(earlier) => (
                self.ctx.prepare_atomic_settlement_observation(
                    OrganizationAvailabilityRead::from_world(base).with_staged_activity(earlier),
                    settled,
                    now,
                    world_binding,
                    maximum,
                )?,
                !earlier.is_empty(),
            ),
            ContractOrganizationSource::Current(organization, alliances) => {
                let prior = self.contracts.prior_observations(maximum, self.ctx)?;
                let remaining = maximum.checked_sub(prior.fee.bytes()).ok_or_else(invalid)?;
                let rows = alliances.settlement_rows(base, remaining, self.ctx)?;
                let bytes = rows.as_ref().map_or(0, |rows| rows.bytes());
                let view = organization.contract_views(
                    base,
                    self.actors,
                    &prior,
                    remaining.checked_sub(bytes).ok_or_else(invalid)?,
                    self.ctx,
                )?;
                (
                    self.ctx.prepare_atomic_settlement_observation(
                        view.contract_read(base).with_settlement_alliances(
                            rows.as_ref().map_or(&[], |rows| rows.settlement_edits()),
                        ),
                        settled,
                        now,
                        world_binding,
                        maximum,
                    )?,
                    // Current edits are projected with the same TickRuleDebits
                    // at the root. Only detached evidence has no paired owner.
                    false,
                )
            }
        };
        Ok(output)
    }
}

// dark: #8600 reuse the same paid contract observations for early alliance policy.
impl ContractRows<'_> {
    pub(in super::super) fn with_alliance_read<T, C: FnMut() -> bool>(
        &self,
        organization: &OrganizationRows<'_>,
        actors: &AgentRows<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
        check: impl FnOnce(
            OrganizationAvailabilityRead<'_>,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T>,
    ) -> Result<T> {
        let prior = self.prior_observations(maximum, ctx)?;
        let view = organization.contract_views(
            self.base,
            actors,
            &prior,
            maximum.checked_sub(prior.fee.bytes()).ok_or_else(invalid)?,
            ctx,
        )?;
        check(view.contract_read(self.base), ctx)
    }
}

impl ContractRows<'_> {
    pub(in super::super) fn registration_stage<'a, C: FnMut() -> bool>(
        &'a self,
        key: &'a str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<OrganizationActivityStage<'a>>> {
        Ok(self
            .current(key, ctx)?
            .map(|row| OrganizationActivityStage::EconomicContract {
                key,
                row: row.terms,
            }))
    }
}
