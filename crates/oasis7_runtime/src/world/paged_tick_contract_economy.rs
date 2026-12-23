//! Funded absolute treasury, reputation, reward-window and pair-time writes.
use super::*;
use oasis7_world_state::state::TickOrganizationSettlement;

#[derive(Clone, Copy, Default)]
struct PartyEconomy {
    score: Option<i64>,
    window: Option<RewardWindow>,
}

#[derive(Default)]
pub(super) struct ContractEconomy {
    parties: BTreeMap<String, Update<PartyEconomy>>,
    pair_times: BTreeMap<String, Update<WorldTime>>,
    party_nodes: Option<MemoryReservation>,
    pair_nodes: Option<MemoryReservation>,
    electricity: Option<i64>,
    data: Option<i64>,
}

fn lookup<'row, T, C: FnMut() -> bool>(
    map: &'row BTreeMap<String, Update<T>>,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'row T>> {
    pay_lookup(map.len(), key, ctx)?;
    let row = map.get(key);
    if row.is_some_and(|row| {
        !row.fee.uses_budget(ctx.memory_budget()) || !row._key_fee.uses_budget(ctx.memory_budget())
    }) {
        return Err(invalid());
    }
    Ok(row.map(|row| &row.value))
}

fn prepare_update<T, C: FnMut() -> bool>(
    key: &str,
    value: T,
    count: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Update<T>> {
    pay_lookup(count, key, ctx)?;
    let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
    Update::new(key, Admitted::new(value, fee), ctx)
}

fn insert<T>(map: &mut BTreeMap<String, Update<T>>, mut row: Update<T>) {
    map.insert(std::mem::take(&mut row.key), row);
}

pub(super) fn pair_key<C: FnMut() -> bool>(
    first: &str,
    second: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(String, MemoryReservation)> {
    ctx.charge_work(1, first.len().max(second.len()) as u64)?;
    let (first, second) = if first <= second {
        (first, second)
    } else {
        (second, first)
    };
    paid_diagnostic::prepare(
        format_args!("{first}|{second}"),
        0,
        usize::MAX,
        CAPACITY,
        ctx,
    )
}

impl ContractEconomy {
    pub(super) fn treasury(&self, kind: ResourceKind) -> Option<i64> {
        match kind {
            ResourceKind::Electricity => self.electricity,
            ResourceKind::Data => self.data,
        }
    }

    pub(super) fn score<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>> {
        Ok(lookup(&self.parties, id, ctx)?.and_then(|row| row.score))
    }

    pub(super) fn contribute_score<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        score: i64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let previous = lookup(&self.parties, id, ctx)?;
        let count = self
            .parties
            .len()
            .checked_add(usize::from(previous.is_none()))
            .ok_or_else(invalid)?;
        let value = PartyEconomy {
            score: Some(score),
            window: previous.and_then(|party| party.window),
        };
        let growth = MapGrowth::prepare::<String, Update<PartyEconomy>, _>(
            count,
            self.party_nodes.as_ref(),
            ctx,
        )?;
        let update = prepare_update(id, value, count, ctx)?;
        growth.apply(&mut self.party_nodes);
        insert(&mut self.parties, update);
        Ok(())
    }

    pub(super) fn window<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<RewardWindow>> {
        Ok(lookup(&self.parties, id, ctx)?.and_then(|row| row.window))
    }

    pub(super) fn pair_last<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<WorldTime>> {
        Ok(lookup(&self.pair_times, key, ctx)?.copied())
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        &self,
        writes: &SettlementWrites<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedEconomy> {
        let mut parties = [None, None];
        let mut count = self.parties.len();
        // Numeric preparation already folded legacy same-party score and
        // reward-window effects into the creator slot.
        for (party, slot) in [&writes.creator, &writes.counterparty]
            .into_iter()
            .zip(&mut parties)
        {
            if party.reputation.is_none() && party.window.is_none() {
                continue;
            }
            let previous = lookup(&self.parties, party.id, ctx)?;
            count = count
                .checked_add(usize::from(previous.is_none()))
                .ok_or_else(invalid)?;
            let previous = previous.copied().unwrap_or_default();
            *slot = Some(prepare_update(
                party.id,
                PartyEconomy {
                    score: party.reputation.or(previous.score),
                    window: party.window.or(previous.window),
                },
                count,
                ctx,
            )?);
        }
        let party_growth = MapGrowth::prepare::<String, Update<PartyEconomy>, _>(
            count,
            self.party_nodes.as_ref(),
            ctx,
        )?;
        let (key, _key_fee) = pair_key(writes.creator.id, writes.counterparty.id, ctx)?;
        let present = self.pair_last(&key, ctx)?.is_some();
        let pair_count = self
            .pair_times
            .len()
            .checked_add(usize::from(!present))
            .ok_or_else(invalid)?;
        let pair_growth = MapGrowth::prepare::<String, Update<WorldTime>, _>(
            pair_count,
            self.pair_nodes.as_ref(),
            ctx,
        )?;
        let pair = prepare_update(&key, writes.pair_settled_at, pair_count, ctx)?;
        Ok(PreparedEconomy {
            parties,
            pair,
            party_growth,
            pair_growth,
            kind: writes.kind,
            treasury: writes.treasury,
        })
    }
}

pub(super) struct PreparedEconomy {
    parties: [Option<Update<PartyEconomy>>; 2],
    pair: Update<WorldTime>,
    party_growth: MapGrowth,
    pair_growth: MapGrowth,
    kind: ResourceKind,
    treasury: i64,
}

impl PreparedEconomy {
    pub(super) fn treasury_update(&self) -> (ResourceKind, i64) {
        (self.kind, self.treasury)
    }

    pub(super) fn apply(self, rows: &mut ContractEconomy, detached_treasury: bool) {
        self.party_growth.apply(&mut rows.party_nodes);
        self.pair_growth.apply(&mut rows.pair_nodes);
        for party in self.parties.into_iter().flatten() {
            insert(&mut rows.parties, party);
        }
        insert(&mut rows.pair_times, self.pair);
        if detached_treasury {
            match self.kind {
                ResourceKind::Electricity => rows.electricity = Some(self.treasury),
                ResourceKind::Data => rows.data = Some(self.treasury),
            }
        }
    }
}

type ProjectedRows<'a, V> = Vec<(&'a str, &'a V)>;

pub(in crate::world) struct ContractProjection<'a> {
    contracts: ProjectedRows<'a, EconomicContractState>,
    pair_times: ProjectedRows<'a, WorldTime>,
    window_started: ProjectedRows<'a, WorldTime>,
    window_accumulated: ProjectedRows<'a, i64>,
    scores: ProjectedRows<'a, i64>,
    organization_settlements: Vec<TickOrganizationSettlement<'a>>,
    _memory: MemoryReservation,
}

impl ContractProjection<'_> {
    pub(in crate::world) fn fields(&self) -> oasis7_world_state::state::TickContractFields<'_> {
        oasis7_world_state::state::TickContractFields {
            contracts: &self.contracts,
            pair_times: &self.pair_times,
            window_started: &self.window_started,
            window_accumulated: &self.window_accumulated,
            scores: &self.scores,
            organization_settlements: &self.organization_settlements,
        }
    }
}

fn pay_projection<T, C: FnMut() -> bool>(
    base: &BTreeMap<String, T>,
    updates: &[(&str, &T)],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.charge_work(8, 0)?;
    // Two passes over the canonical map. A sequential key comparison reads
    // at most the traversed key length, even when the other cursor stays put.
    for key in base.keys() {
        ctx.charge_work(8, (key.len() as u64).saturating_mul(8))?;
    }
    for (key, _) in updates {
        ctx.charge_work(12, (key.len() as u64).saturating_mul(12))?;
        pay_lookup(base.len(), key, ctx)?;
        pay_lookup(base.len(), key, ctx)?;
    }
    Ok(())
}

impl ContractRows<'_> {
    pub(in super::super) fn detached_treasury_electricity<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>> {
        self.qualify(ctx)?;
        ctx.charge_work(2, size_of::<i64>() as u64)?;
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        Ok(self.economy.treasury(ResourceKind::Electricity))
    }

    pub(in crate::world) fn treasury_updates(&self) -> [Option<(ResourceKind, i64)>; 2] {
        [ResourceKind::Electricity, ResourceKind::Data]
            .map(|kind| self.economy.treasury(kind).map(|balance| (kind, balance)))
    }

    pub(in crate::world) fn project_contracts<'a, C: FnMut() -> bool>(
        &'a self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ContractProjection<'a>>> {
        self.qualify(ctx)?;
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        if self.patches.is_empty() && self.economy.parties.is_empty() {
            return Ok(None);
        }
        let economy = &self.economy;
        let mut settlement_count = 0usize;
        for key in self.patches.keys() {
            let patch = self.patch(key, ctx)?.ok_or_else(invalid)?;
            if patch
                .terminal
                .as_ref()
                .is_some_and(|row| row.prior_organization_edits)
            {
                return Err(PagedActionError::Invalid(
                    "unordered Tick organization edits",
                ));
            }
            if let Some(evidence) = patch
                .terminal
                .as_ref()
                .and_then(|row| row.evidence.as_ref())
            {
                ctx.charge_work(1, 0)?;
                if !evidence.uses_budget(ctx.memory_budget()) {
                    return Err(invalid());
                }
                settlement_count = settlement_count
                    .checked_add(evidence.change().stages().len())
                    .ok_or_else(invalid)?;
            }
        }
        let count = self
            .patches
            .len()
            .checked_add(economy.pair_times.len())
            .and_then(|count| count.checked_add(economy.parties.len().checked_mul(3)?))
            .ok_or_else(invalid)?;
        let bytes = count
            .checked_mul(size_of::<(&str, &i64)>())
            .and_then(|vector_bytes| vector_bytes.checked_add(size_of::<ContractProjection<'_>>()))
            .and_then(|bytes| {
                bytes.checked_add(
                    settlement_count.checked_mul(size_of::<TickOrganizationSettlement<'_>>())?,
                )
            })
            .ok_or_else(invalid)?;
        let memory = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut contracts = Vec::with_capacity(self.patches.len());
        let mut organization_settlements = Vec::with_capacity(settlement_count);
        for key in self.patches.keys() {
            let patch = self.patch(key, ctx)?.ok_or_else(invalid)?;
            if let Some(evidence) = patch
                .terminal
                .as_ref()
                .and_then(|row| row.evidence.as_ref())
            {
                for stage in evidence.change().stages() {
                    ctx.charge_work(1, size_of::<OrganizationActivityStage<'_>>() as u64)?;
                    let OrganizationActivityStage::Settlement {
                        organization_id,
                        receipt,
                        paused_reason,
                    } = stage
                    else {
                        return Err(invalid());
                    };
                    organization_settlements.push(TickOrganizationSettlement {
                        organization_id,
                        receipt,
                        paused_reason,
                    });
                }
            }
            let row = patch
                .terminal
                .as_ref()
                .map(|terminal| &*terminal.row)
                .or(patch.open_or_accepted.as_deref())
                .ok_or_else(invalid)?;
            contracts.push((key.as_str(), row));
        }
        let mut pair_times = Vec::with_capacity(economy.pair_times.len());
        for key in economy.pair_times.keys() {
            let time = lookup(&economy.pair_times, key, ctx)?.ok_or_else(invalid)?;
            pair_times.push((key.as_str(), time));
        }
        let mut scores = Vec::with_capacity(economy.parties.len());
        let mut window_started = Vec::with_capacity(economy.parties.len());
        let mut window_accumulated = Vec::with_capacity(economy.parties.len());
        for key in economy.parties.keys() {
            let party = lookup(&economy.parties, key, ctx)?.ok_or_else(invalid)?;
            if let Some(score) = party.score.as_ref() {
                scores.push((key.as_str(), score));
            }
            if let Some(window) = party.window.as_ref() {
                let start = window.started_at.as_ref().ok_or_else(invalid)?;
                window_started.push((key.as_str(), start));
                window_accumulated.push((key.as_str(), &window.awarded));
            }
        }
        pay_projection(&base.economic_contracts, &contracts, ctx)?;
        pay_projection(
            &base.contract_pair_last_success_settled_at,
            &pair_times,
            ctx,
        )?;
        pay_projection(
            &base.reputation_reward_window_started_at,
            &window_started,
            ctx,
        )?;
        pay_projection(
            &base.reputation_reward_window_accumulated,
            &window_accumulated,
            ctx,
        )?;
        pay_projection(&base.reputation_scores, &scores, ctx)?;
        order_settlements(base, &mut organization_settlements, ctx)?;
        Ok(Some(ContractProjection {
            contracts,
            pair_times,
            window_started,
            window_accumulated,
            scores,
            organization_settlements,
            _memory: memory,
        }))
    }
}

fn order_settlements<C: FnMut() -> bool>(
    base: &WorldState,
    rows: &mut Vec<TickOrganizationSettlement<'_>>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let continuity = &base
        .world_rules
        .as_ref()
        .ok_or_else(invalid)?
        .organization_continuity;
    for key in continuity
        .registrations
        .keys()
        .chain(continuity.activity_receipts.keys())
    {
        ctx.charge_work(8, 8 * key.len() as u64)?;
    }
    let mut widest_key = 0usize;
    for row in rows.iter() {
        let (organization, receipt_key) = row.key();
        widest_key = widest_key.max(
            organization
                .len()
                .checked_add(receipt_key.map_or(0, str::len))
                .ok_or_else(invalid)?,
        );
        ctx.charge_work(1, row.paused_reason.map_or(0, str::len) as u64)?;
        for _ in 0..4 {
            pay_lookup(continuity.registrations.len(), organization, ctx)?;
            pay_lookup(continuity.activity_receipts.len(), organization, ctx)?;
        }
        if let Some((key, receipt)) = row.receipt {
            let retained = continuity.activity_receipts.get(organization);
            let count = retained.map_or(0, BTreeMap::len);
            pay_lookup(count, key, ctx)?;
            pay_lookup(count, key, ctx)?;
            ctx.charge_work(4, 4 * receipt.source_ref.len() as u64)?;
        }
    }
    let depth = (usize::BITS - rows.len().leading_zeros()) as usize;
    let visits = rows
        .len()
        .checked_mul(depth)
        .and_then(|n| n.checked_mul(64))
        .ok_or_else(invalid)?;
    ctx.charge_work(
        visits as u64,
        visits.checked_mul(widest_key).ok_or_else(invalid)? as u64,
    )?;
    rows.sort_unstable_by_key(TickOrganizationSettlement::key);
    rows.dedup_by(|later, earlier| {
        later.key() == earlier.key()
            && later.paused_reason.is_some()
            && later.paused_reason == earlier.paused_reason
    });
    if rows.windows(2).any(|pair| pair[0].key() == pair[1].key()) {
        return Err(invalid());
    }
    for group in rows.chunk_by(|a, b| a.organization_id == b.organization_id) {
        if group.last().is_some_and(|row| row.receipt.is_some()) {
            let organization = group[0].organization_id;
            pay_lookup(continuity.activity_receipts.len(), organization, ctx)?;
            for key in continuity
                .activity_receipts
                .get(organization)
                .into_iter()
                .flat_map(BTreeMap::keys)
            {
                ctx.charge_work(8, 8 * key.len() as u64)?;
            }
        }
    }
    Ok(())
}
