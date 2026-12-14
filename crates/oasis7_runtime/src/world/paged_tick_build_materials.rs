//! Factory admission reads and writes the same material rows as transfers.
use super::*;

pub(in super::super) type PreparedBuildMaterials = PreparedTransitMaterials;

pub(super) fn key_bytes(id: &MaterialLedgerId) -> usize {
    match id {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    }
}

pub(super) fn pay_ledger_lookup<C: FnMut() -> bool>(
    count: usize,
    id: &MaterialLedgerId,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let probes = mul(height, 12)?;
    let bytes = add(size_of::<MaterialLedgerId>(), mul(key_bytes(id), 2)?)?;
    ctx.charge_work(amount(probes)?, amount(mul(probes, bytes)?)?)?;
    Ok(())
}

impl MaterialRows<'_> {
    pub(in super::super) fn build_balance<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        Ok(self.latest_balance(id, kind, true, ctx)?.unwrap_or(0))
    }

    pub(in super::super) fn raw_balance<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        Ok(self.latest_balance(id, kind, false, ctx)?.unwrap_or(0))
    }

    pub(in super::super) fn prepare_ledger_writes<
        'kind,
        C: FnMut() -> bool,
        I: Iterator<Item = (&'kind str, i64)>,
    >(
        &self,
        id: &MaterialLedgerId,
        updates: impl Fn() -> I,
        allow_new_keys: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildMaterials> {
        self.qualify(ctx)?;
        if !allow_new_keys {
            for (kind, amount) in updates() {
                if amount != 0 && self.latest_balance(id, kind, true, ctx)?.is_none() {
                    return Err(invalid());
                }
            }
        }
        let row = self.sparse.prepare_ledger(
            id,
            || updates().map(|(kind, value)| (kind, TickMaterialCellEdit::normalized(value))),
            maximum,
            ctx,
        )?;
        self.sparse.prepare([Some(row), None], true, maximum, ctx)
    }

    /// Prepare a raw agent debit from the admitted WorldRule material facts.
    /// Even a zero remains present. Raw publication does not normalize World.
    // dark: #8600
    pub(in super::super) fn prepare_raw_agent_material_write<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        amount: i64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildMaterials> {
        self.qualify(ctx)?;
        if !matches!(id, MaterialLedgerId::Agent(_)) {
            return Err(invalid());
        }
        self.prepare_raw_rule_material_write(id, kind, amount, maximum, ctx)
    }
    pub(in super::super) fn prepare_raw_rule_material_write<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        kind: &str,
        amount: i64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildMaterials> {
        self.qualify(ctx)?;
        let row = self.sparse.prepare_ledger(
            id,
            || std::iter::once((kind, TickMaterialCellEdit::Set(amount))),
            maximum,
            ctx,
        )?;
        self.sparse.prepare([Some(row), None], false, maximum, ctx)
    }
}

impl MaterialRows<'_> {
    pub(in super::super) fn prepare_conversion<C: FnMut() -> bool>(
        &self,
        id: &MaterialLedgerId,
        values: &std::collections::BTreeMap<String, i64>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildMaterials> {
        self.qualify(ctx)?;
        let row = self.sparse.prepare_ledger(
            id,
            || {
                values
                    .iter()
                    .map(|(k, v)| (k.as_str(), TickMaterialCellEdit::Set(*v)))
            },
            maximum,
            ctx,
        )?;
        self.sparse.prepare([Some(row), None], false, maximum, ctx)
    }
    pub(in super::super) fn prepare_starter_materials<C: FnMut() -> bool>(
        &self,
        g: &oasis7_world_state::world_rules::StarterGrant,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildMaterials> {
        self.qualify(ctx)?;
        let mut rows = g.ledgers.iter();
        let mut next = || {
            let (ledger, values) = rows.next().ok_or_else(invalid)?;
            self.sparse.prepare_ledger(
                ledger,
                || {
                    values
                        .iter()
                        .map(|(kind, value)| (kind.as_str(), TickMaterialCellEdit::Set(*value)))
                },
                maximum,
                ctx,
            )
        };
        let first = next()?;
        let second = next()?;
        self.sparse
            .prepare([Some(first), Some(second)], false, maximum, ctx)
    }
}
