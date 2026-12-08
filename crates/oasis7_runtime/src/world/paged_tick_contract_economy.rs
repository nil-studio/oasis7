//! Funded absolute treasury, reputation, reward-window and pair-time writes.
use super::*;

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
    let (first, second) = if first <= second { (first, second) } else { (second, first) };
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
        &self, id: &str, ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>> {
        Ok(lookup(&self.parties, id, ctx)?.and_then(|row| row.score))
    }

    pub(super) fn window<C: FnMut() -> bool>(
        &self, id: &str, ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<RewardWindow>> {
        Ok(lookup(&self.parties, id, ctx)?.and_then(|row| row.window))
    }

    pub(super) fn pair_last<C: FnMut() -> bool>(
        &self, key: &str, ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<WorldTime>> {
        Ok(lookup(&self.pair_times, key, ctx)?.copied())
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        &self, writes: &SettlementWrites<'_>, ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedEconomy> {
        let mut parties = [None, None];
        let mut count = self.parties.len();
        // Numeric preparation already folded legacy same-party score and
        // reward-window effects into the creator slot.
        for (party, slot) in [&writes.creator, &writes.counterparty].into_iter().zip(&mut parties) {
            if party.reputation.is_none() && party.window.is_none() {
                continue;
            }
            let previous = lookup(&self.parties, party.id, ctx)?;
            count = count.checked_add(usize::from(previous.is_none())).ok_or_else(invalid)?;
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
            count, self.party_nodes.as_ref(), ctx,
        )?;
        let (key, _key_fee) = pair_key(writes.creator.id, writes.counterparty.id, ctx)?;
        let present = self.pair_last(&key, ctx)?.is_some();
        let pair_count = self.pair_times.len().checked_add(usize::from(!present)).ok_or_else(invalid)?;
        let pair_growth = MapGrowth::prepare::<String, Update<WorldTime>, _>(
            pair_count, self.pair_nodes.as_ref(), ctx,
        )?;
        let pair = prepare_update(&key, writes.pair_settled_at, pair_count, ctx)?;
        Ok(PreparedEconomy {
            parties, pair, party_growth, pair_growth, kind: writes.kind, treasury: writes.treasury,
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
    pub(super) fn apply(self, rows: &mut ContractEconomy) {
        self.party_growth.apply(&mut rows.party_nodes);
        self.pair_growth.apply(&mut rows.pair_nodes);
        for party in self.parties.into_iter().flatten() {
            insert(&mut rows.parties, party);
        }
        insert(&mut rows.pair_times, self.pair);
        match self.kind {
            ResourceKind::Electricity => rows.electricity = Some(self.treasury),
            ResourceKind::Data => rows.data = Some(self.treasury),
        }
    }
}
