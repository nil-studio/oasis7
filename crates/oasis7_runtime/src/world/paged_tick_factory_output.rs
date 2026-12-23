//! Final Factory fields use the same production projection as the prefix root.
//! In particular, depreciation alone never copies a retained spec or history.
use super::super::factories::FactoryRows;
use super::*;
use oasis7_agent_api::MaterialStack;
use oasis7_world_state::state::{
    FactoryBuildPowerObligationV1 as Power, FactoryRecycleReceiptV1 as Recycled, FactoryState,
    TickFactoryFields,
};

#[derive(Default)]
pub(super) struct FactoryBank {
    live: Bank<String>,
    power: Bank<String>,
    recycled: Bank<String>,
    retired: Held,
}
pub(super) struct Output {
    live: Option<Rows<String, FactoryState>>,
    durability: Vec<i64>,
    _temporary: MemoryReservation,
    power: Option<Rows<String, Power>>,
    recycled: Option<Rows<String, Recycled>>,
    retired: Option<(BTreeSet<String>, MemoryReservation)>,
    stage: Option<(crate::IndustryStage, u64)>,
}

fn stacks(
    items: &[MaterialStack],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<usize> {
    let mut n = mul(items.len(), size_of::<MaterialStack>())?;
    for item in items {
        ctx.charge_work(1, item.kind.len() as u64)?;
        n = add(n, item.kind.len())?;
    }
    Ok(n)
}
fn strings(
    items: &[String],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<usize> {
    let mut n = mul(items.len(), size_of::<String>())?;
    for item in items {
        ctx.charge_work(1, item.len() as u64)?;
        n = add(n, item.len())?;
    }
    Ok(n)
}
fn child_bytes(
    row: &TickFactoryFields<'_>,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<usize> {
    let f = row.factory;
    let p = row.terminal.unwrap_or(&f.production);
    let mut n = size_of::<FactoryState>();
    for s in [
        Some(f.factory_id.as_str()),
        Some(&f.site_id),
        Some(&f.builder_agent_id),
        Some(&f.spec.factory_id),
        Some(&f.spec.display_name),
        f.site_location_id.as_deref(),
        f.construction_power_profile_key.as_deref(),
        p.current_recipe_id.as_deref(),
        p.current_blocker_kind.as_deref(),
        p.current_blocker_detail.as_deref(),
        p.last_completed_recipe_id.as_deref(),
        row.recipe_start.map(|r| r.recipe_id),
        row.followup.blocked.map(|b| b.kind),
        row.followup.blocked.map(|b| b.detail),
    ]
    .into_iter()
    .flatten()
    {
        n = add(n, s.len())?;
    }
    for ledger in [&f.input_ledger, &f.output_ledger] {
        n = add(n, ledger_key(ledger))?;
    }
    n = add(n, stacks(&f.spec.build_cost, ctx)?)?;
    n = add(n, strings(&f.spec.tags, ctx)?)?;
    if let Some(snapshot) = &p.last_completed_canonical_snapshot {
        n = add(n, snapshot.recipe_id.len())?;
        for ledger in [&snapshot.consume_ledger, &snapshot.output_ledger] {
            n = add(n, ledger_key(ledger))?;
        }
        for v in [&snapshot.consume, &snapshot.produce, &snapshot.byproducts] {
            n = add(n, stacks(v, ctx)?)?;
        }
        for v in [
            &snapshot.bottleneck_tags,
            &snapshot.logistics_route_ids,
            &snapshot.logistics_path_ids,
        ] {
            n = add(n, strings(v, ctx)?)?;
        }
    }
    ctx.charge_work(32, n as u64)?;
    Ok(n)
}
fn power_bytes(
    receipt: &Power,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<usize> {
    let mut n = add(receipt.payer_agent_id.len(), receipt.profile_key.len())?;
    if let Some(ledger) = &receipt.material_ledger {
        n = add(n, ledger_key(ledger))?;
    }
    for balances in [
        &receipt.material_balances_before,
        &receipt.material_balances_after,
    ]
    .into_iter()
    .flatten()
    {
        n = add(n, tree::<String, i64>(balances.len())?)?;
        for k in balances.keys() {
            ctx.charge_work(1, k.len() as u64)?;
            n = add(n, k.len())?;
        }
    }
    Ok(n)
}
fn recycle_bytes(
    receipt: &Recycled,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<usize> {
    let n = add(receipt.operator_agent_id.len(), receipt.factory_id.len())?;
    add(
        add(n, ledger_key(&receipt.recycle_ledger))?,
        stacks(&receipt.recovered, ctx)?,
    )
}

fn skeleton<V>(
    base: &BTreeMap<String, V>,
    previous: &Bank<String>,
    extra: impl Iterator<Item = usize>,
    limit: &mut Limit,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<Rows<String, V>> {
    Rows::prepare(base, previous, extra, String::len, limit, ctx)
}
fn insert<V>(rows: &mut Rows<String, V>, id: &str, value: V, fee: MemoryReservation) -> Result<()> {
    if rows.map.insert(id.to_owned(), value).is_some() {
        return Err(invalid());
    }
    rows.bank.values.insert(id.to_owned(), Some(fee));
    Ok(())
}
fn append<V: Default + Clone, C: FnMut() -> bool>(
    base: &BTreeMap<String, V>,
    previous: &Bank<String>,
    extra: &[(&str, &V)],
    bytes: impl Fn(&V, &mut ControlPageContext<'_, C>) -> Result<usize>,
    limit: &mut Limit,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<Rows<String, V>>> {
    if extra.is_empty() {
        return Ok(None);
    }
    let mut next = skeleton(
        base,
        previous,
        extra.iter().map(|(id, _)| id.len()),
        limit,
        ctx,
    )?;
    for key in base.keys() {
        ctx.charge_work(1, 0)?;
        next.slot(key, V::default(), None)?;
    }
    for &(id, value) in extra {
        let n = bytes(value, ctx)?;
        let fee = limit.reserve(ctx, n)?;
        insert(&mut next, id, value.clone(), fee)?;
    }
    Ok(Some(next))
}
fn placeholder() -> FactoryState {
    FactoryState {
        factory_id: String::new(),
        site_id: String::new(),
        builder_agent_id: String::new(),
        spec: empty_job().spec,
        input_ledger: MaterialLedgerId::World,
        output_ledger: MaterialLedgerId::World,
        durability_ppm: 0,
        production: Default::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 0,
    }
}

impl Output {
    pub(super) fn prepare(
        rows: &FactoryRows<'_>,
        previous: &FactoryBank,
        limit: &mut Limit,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        let view = rows.projection(ctx)?;
        let state = &rows.base.state;
        let base = &state.factories;
        let temporary = limit.reserve(ctx, mul(view.rows.len(), size_of::<i64>())?)?;
        let mut durability = Vec::new();
        durability
            .try_reserve_exact(view.rows.len())
            .map_err(|_| invalid())?;
        if durability.capacity() != view.rows.len() {
            return Err(invalid());
        }
        let mut rebuild = base.len() != view.rows.len();
        for (i, row) in view.rows.iter().enumerate() {
            ctx.charge_work(4, row.id.len() as u64)?;
            durability.push(row.durability_ppm);
            if i > 0 && view.rows[i - 1].id >= row.id {
                return Err(invalid());
            }
            rebuild |= row.paused
                || row.followup.blocked.is_some()
                || row.followup.resumed_at.is_some()
                || row.terminal.is_some()
                || row.recipe_start.is_some();
        }
        if !rebuild {
            for (old, row) in base.values().zip(&view.rows) {
                ctx.charge_work(1, 0)?;
                rebuild |= !std::ptr::eq(old, row.factory);
            }
        }
        let live = if rebuild {
            let mut next = skeleton(
                base,
                &previous.live,
                view.rows.iter().map(|r| r.id.len()),
                limit,
                ctx,
            )?;
            for row in &view.rows {
                ctx.charge_work(4, row.id.len() as u64)?;
                if let Some((key, old)) = base.get_key_value(row.id)
                    && std::ptr::eq(old, row.factory)
                    && !row.paused
                    && row.followup.blocked.is_none()
                    && row.followup.resumed_at.is_none()
                    && row.terminal.is_none()
                    && row.recipe_start.is_none()
                {
                    next.slot(key, placeholder(), None)?;
                } else {
                    let n = child_bytes(row, ctx)?;
                    let fee = limit.reserve(ctx, n)?;
                    insert(&mut next, row.id, row.materialize_factory(), fee)?;
                }
            }
            for (id, old) in base {
                ctx.charge_work(1, 0)?;
                if !matches!(next.bank.values.get(id), Some(None)) {
                    ctx.canonical_sha256(old)?;
                }
            }
            Some(next)
        } else {
            None
        };
        let power = append(
            &state.factory_construction_receipts,
            &previous.power,
            &view.receipts,
            power_bytes,
            limit,
            ctx,
        )?;
        let recycled = append(
            &state.factory_recycle_receipts,
            &previous.recycled,
            &view.recycled,
            recycle_bytes,
            limit,
            ctx,
        )?;
        let retired = if view.recycled.is_empty() {
            None
        } else {
            if previous
                .retired
                .as_ref()
                .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
            {
                return Err(invalid());
            }
            let old = &state.retired_factory_ids;
            let count = add(old.len(), view.recycled.len())?;
            let mut n = tree::<String, ()>(count)?;
            let mut longest = 0;
            let keys = old
                .iter()
                .map(String::as_str)
                .chain(view.recycled.iter().map(|(k, _)| *k));
            for key in keys.clone() {
                ctx.charge_work(1, key.len() as u64)?;
                longest = longest.max(key.len());
                n = add(n, key.len())?;
            }
            pay(ctx, count, longest)?;
            let fee = limit.reserve(ctx, n)?;
            let mut set = BTreeSet::new();
            for key in keys {
                if !set.insert(key.to_owned()) {
                    return Err(invalid());
                }
            }
            Some((set, fee))
        };
        Ok(Self {
            live,
            durability,
            _temporary: temporary,
            power,
            recycled,
            retired,
            stage: rows.industry_stage_update(),
        })
    }
    pub(super) fn install(self, state: &mut WorldState, bank: &mut FactoryBank) {
        if let Some(rows) = self.live {
            rows.install(&mut state.factories, &mut bank.live);
        }
        for (factory, value) in state.factories.values_mut().zip(self.durability) {
            factory.durability_ppm = value;
        }
        if let Some(rows) = self.power {
            rows.install(&mut state.factory_construction_receipts, &mut bank.power);
        }
        if let Some(rows) = self.recycled {
            rows.install(&mut state.factory_recycle_receipts, &mut bank.recycled);
        }
        if let Some((ids, fee)) = self.retired {
            state.retired_factory_ids = ids;
            bank.retired = Some(fee);
        }
        if let Some((stage, at)) = self.stage {
            state.industry_progress.stage = stage;
            state.industry_progress.stage_updated_at = at;
        }
    }
}
