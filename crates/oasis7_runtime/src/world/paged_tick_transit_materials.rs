//! Absolute paid material patches shared across private Tick producers.
use super::super::{agents::pay_lookup, build_factory::MapGrowth};
use super::{
    build_materials::{key_bytes, pay_ledger_lookup},
    *,
};
use oasis7_proto::memory_budget::requested_btree_bytes;

#[derive(Default)]
pub(super) struct SparseMaterials {
    rows: TickMaterialLedgerEdits,
    cells: usize,
    outer_nodes: Option<MemoryReservation>,
    inner_nodes: Option<MemoryReservation>,
    key_bytes: Option<MemoryReservation>,
    normalized: bool,
}

impl SparseMaterials {
    pub(super) fn has_edits(&self) -> bool {
        !self.rows.is_empty()
    }

    pub(super) fn normalized(&self) -> bool {
        self.normalized
    }

    pub(super) fn lookup<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&AmountEdits>> {
        if self.rows.is_empty() {
            return Ok(None);
        }
        pay_ledger_lookup(self.rows.len(), id, ctx)?;
        Ok(self.rows.get(id))
    }

    pub(super) fn qualify(&self, budget: &MemoryBudget) -> Result<()> {
        for fee in [&self.outer_nodes, &self.inner_nodes, &self.key_bytes]
            .into_iter()
            .flatten()
        {
            if !fee.uses_budget(budget) {
                return Err(PagedActionError::Invalid("tick sparse material pool"));
            }
        }
        Ok(())
    }

    pub(super) fn prepare_ledger<'kind, C, I>(
        &self,
        id: &MaterialLedgerId,
        updates: impl Fn() -> I,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedLedgerEdit>
    where
        C: FnMut() -> bool,
        I: Iterator<Item = (&'kind str, TickMaterialCellEdit)>,
    {
        let before = self.lookup(id, ctx)?;
        let before_count = before.map_or(0, AmountEdits::len);
        let mut count = 0;
        let mut new_cells = 0;
        let mut new_bytes = if before.is_none() { key_bytes(id) } else { 0 };
        let mut held_bytes = if before.is_some() { key_bytes(id) } else { 0 };
        ctx.charge_work(1, amount(key_bytes(id))?)?;
        for (kind, _) in updates() {
            pay_lookup(before_count, kind, ctx)?;
            ctx.charge_work(1, amount(kind.len())?)?;
            count = add(count, 1)?;
            if before.is_some_and(|row| row.contains_key(kind)) {
                held_bytes = add(held_bytes, kind.len())?;
            } else {
                new_cells = add(new_cells, 1)?;
                new_bytes = add(new_bytes, kind.len())?;
            }
        }
        let capacity = add(before_count, new_cells)?;
        for (kind, _) in updates() {
            pay_lookup(before_count, kind, ctx)?;
            // Pay the corresponding get_mut or insert before the acceptance gate.
            pay_lookup(capacity, kind, ctx)?;
        }
        held_bytes = add(held_bytes, mul(count, size_of::<BalanceEdit>())?)?;
        if add(new_bytes, held_bytes)? > maximum {
            return Err(PagedActionError::Invalid("tick sparse material maximum"));
        }
        let retained = ctx
            .memory_budget()
            .reserve(new_bytes, MemoryClass::Ordinary)?;
        let scratch = ctx
            .memory_budget()
            .reserve(held_bytes, MemoryClass::Ordinary)?;
        let mut edits = Vec::with_capacity(count);
        for (kind, value) in updates() {
            let insert = !before.is_some_and(|row| row.contains_key(kind));
            edits.push(BalanceEdit {
                kind: kind.to_owned(),
                value,
                insert,
            });
        }
        Ok(PreparedLedgerEdit {
            id: id.clone(),
            edits,
            new_ledger: before.is_none(),
            new_cells,
            retained,
            _scratch: scratch,
        })
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        &self,
        edits: [Option<PreparedLedgerEdit>; 2],
        normalize_world: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedTransitMaterials> {
        let mut rows = self.rows.len();
        let mut cells = self.cells;
        for edit in edits.iter().flatten() {
            rows = add(rows, usize::from(edit.new_ledger))?;
            cells = add(cells, edit.new_cells)?;
        }
        for edit in edits.iter().flatten() {
            pay_ledger_lookup(rows, &edit.id, ctx)?;
        }
        // Each non-empty inner map adds a fixed node allowance in the pinned
        // formula. At most one such allowance is needed per edited cell.
        let inner_count = mul(cells, 2)?;
        let outer_bytes =
            additional_nodes::<MaterialLedgerId, AmountEdits>(rows, self.outer_nodes.as_ref())?;
        let inner_bytes = additional_nodes::<String, TickMaterialCellEdit>(
            inner_count,
            self.inner_nodes.as_ref(),
        )?;
        let mut bytes = add(outer_bytes, inner_bytes)?;
        for edit in edits.iter().flatten() {
            bytes = add(bytes, add(edit.retained.bytes(), edit._scratch.bytes())?)?;
        }
        if bytes > maximum {
            return Err(PagedActionError::Invalid("tick sparse material maximum"));
        }
        let outer = MapGrowth::prepare::<MaterialLedgerId, AmountEdits, _>(
            rows,
            self.outer_nodes.as_ref(),
            ctx,
        )?;
        let inner = MapGrowth::prepare::<String, TickMaterialCellEdit, _>(
            inner_count,
            self.inner_nodes.as_ref(),
            ctx,
        )?;
        ctx.charge_work(1, 0)?;
        Ok(PreparedTransitMaterials {
            edits,
            normalize_world,
            cells,
            outer,
            inner,
        })
    }
}

fn additional_nodes<K, V>(count: usize, retained: Option<&MemoryReservation>) -> Result<usize> {
    let bytes = requested_btree_bytes::<K, V>(count).ok_or_else(invalid)?;
    Ok(bytes.saturating_sub(retained.map_or(0, MemoryReservation::bytes)))
}

struct BalanceEdit {
    kind: String,
    value: TickMaterialCellEdit,
    insert: bool,
}

pub(super) struct PreparedLedgerEdit {
    id: MaterialLedgerId,
    edits: Vec<BalanceEdit>,
    new_ledger: bool,
    new_cells: usize,
    retained: MemoryReservation,
    _scratch: MemoryReservation,
}

pub(in super::super) struct PreparedTransitMaterials {
    edits: [Option<PreparedLedgerEdit>; 2],
    normalize_world: bool,
    cells: usize,
    outer: MapGrowth,
    inner: MapGrowth,
}

impl PreparedTransitMaterials {
    pub(in super::super) fn apply(self, materials: &mut MaterialRows<'_>) {
        let rows = &mut materials.sparse;
        self.outer.apply(&mut rows.outer_nodes);
        self.inner.apply(&mut rows.inner_nodes);
        rows.cells = self.cells;
        rows.normalized |= self.normalize_world;
        for PreparedLedgerEdit {
            id,
            edits,
            new_ledger,
            new_cells: _,
            mut retained,
            _scratch,
        } in self.edits.into_iter().flatten()
        {
            if let Some(fee) = &mut rows.key_bytes {
                fee.merge(&mut retained).expect("same paid material pool");
            } else {
                rows.key_bytes = Some(retained);
            }
            if new_ledger {
                let mut balances = BTreeMap::new();
                for edit in edits {
                    balances.insert(edit.kind, edit.value);
                }
                rows.rows.insert(id, balances);
            } else {
                let balances = rows
                    .rows
                    .get_mut(&id)
                    .expect("previously read material ledger");
                for edit in edits {
                    if edit.insert {
                        balances.insert(edit.kind, edit.value);
                    } else {
                        *balances
                            .get_mut(&edit.kind)
                            .expect("previously read material cell") = edit.value;
                    }
                }
            }
        }
    }
}

pub(in super::super) type TransitMaterialEdit<'a> = (&'a MaterialLedgerId, &'a str, i64);

impl MaterialRows<'_> {
    pub(super) fn latest_balance<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        normalized: bool,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>> {
        if let Some(edit) = self.raw_sparse_edit(id, kind, ctx)? {
            return Ok(edit.value());
        }
        let ledger = if *id == MaterialLedgerId::World && (normalized || self.sparse.normalized()) {
            Some(self.normalized_world_base(ctx)?)
        } else {
            self.ledger(id, ctx)?
        };
        pay_lookup(ledger.map_or(0, Balances::len), kind, ctx)?;
        Ok(ledger.and_then(|row| row.get(kind)).copied())
    }

    /// Return only an accepted edit. A removal must remain distinguishable
    /// from an unchanged retained cell when composing ordered candidate facts.
    pub(in super::super) fn raw_sparse_edit<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<TickMaterialCellEdit>> {
        self.qualify(ctx)?;
        let Some(row) = self.sparse.lookup(id, ctx)? else {
            return Ok(None);
        };
        pay_lookup(row.len(), kind, ctx)?;
        Ok(row.get(kind).copied())
    }

    /// Lend actual paid edits without normalizing the retained World ledger.
    pub(in super::super) fn organization_material_edits<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&TickMaterialLedgerEdits> {
        self.qualify(ctx)?;
        Ok(&self.sparse.rows)
    }

    pub(in super::super) fn prepare_transit_materials<C: FnMut() -> bool>(
        &self,
        updates: [Option<TransitMaterialEdit<'_>>; 2],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedTransitMaterials> {
        self.qualify(ctx)?;
        let prepare = |(id, kind, value): TransitMaterialEdit<'_>, ctx: &mut _| {
            self.sparse.prepare_ledger(
                id,
                || std::iter::once((kind, TickMaterialCellEdit::normalized(value))),
                usize::MAX,
                ctx,
            )
        };
        let [first, second] = updates;
        if let (Some((id, kind, _)), Some(_)) = (first, second) {
            ctx.charge_work(2, amount(add(key_bytes(id), kind.len())?)?)?;
        }
        let edits = if let (Some((id, kind, value)), Some((other, second_kind, second_value))) =
            (first, second)
            && id == other
        {
            let cells = [
                (kind != second_kind).then_some((kind, value)),
                Some((second_kind, second_value)),
            ];
            [
                Some(self.sparse.prepare_ledger(
                    id,
                    || {
                        cells
                            .into_iter()
                            .flatten()
                            .map(|(kind, value)| (kind, TickMaterialCellEdit::normalized(value)))
                    },
                    usize::MAX,
                    ctx,
                )?),
                None,
            ]
        } else {
            [
                first.map(|edit| prepare(edit, ctx)).transpose()?,
                second.map(|edit| prepare(edit, ctx)).transpose()?,
            ]
        };
        self.sparse.prepare(edits, true, usize::MAX, ctx)
    }

    /// Borrow the stable normalized World source and the complete sparse set
    /// used by the native projection, including earlier Factory material edits.
    pub(in super::super) fn transit_projection<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(Option<&Balances>, &TickMaterialLedgerEdits)> {
        self.qualify(ctx)?;
        // A route-only change must preserve the raw World ledger, including absence.
        let raw_only = !self.sparse.normalized() && self.latest.is_none();
        let normalized_world = (!raw_only)
            .then(|| self.normalized_world_base(ctx))
            .transpose()?;
        Ok((normalized_world, &self.sparse.rows))
    }
}
