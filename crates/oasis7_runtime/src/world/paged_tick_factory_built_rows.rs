//! Owned after-images of admitted native FactoryBuilt completions.
use super::*;
use crate::world::paged_actions::PagedActionError as Error;
use oasis7_agent_api::MaterialStack;
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::state::FactoryBuildPowerObligationV1;
use oasis7_world_state::state::industry_transition::{
    factory_build_completion::FactoryBuildCompletionPlan, factory_has_canonical_stable_line,
    industry_stage_for_progress,
};
use std::mem::size_of;

type Result<T> = std::result::Result<T, Error>;

struct BuiltRow {
    factory: FactoryState,
    receipt: Option<FactoryBuildPowerObligationV1>,
}

#[derive(Default)]
pub(in super::super) struct FactoryBuiltRows {
    rows: BTreeMap<String, Update<BuiltRow>>,
    nodes: Option<MemoryReservation>,
}

fn capacity() -> Error {
    Error::Invalid("tick completed Factory capacity or ownership")
}

impl FactoryBuiltRows {
    fn row<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&BuiltRow>> {
        pay_lookup(self.rows.len(), id, ctx)?;
        let row = self.rows.get(id);
        if row.is_some_and(|row| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
        }) {
            return Err(capacity());
        }
        Ok(row.map(|row| &row.value))
    }

    pub(super) fn factory<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&FactoryState>> {
        Ok(self.row(id, ctx)?.map(|row| &row.factory))
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn projection_keys<'a, C: FnMut() -> bool>(
        &'a self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<impl Iterator<Item = &'a String> + use<'a, C>> {
        ctx.charge_work(1, 0)?;
        if !self.rows.is_empty()
            && !self
                .nodes
                .as_ref()
                .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        {
            return Err(capacity());
        }
        Ok(self.rows.keys())
    }

    pub(in super::super) fn receipt<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&FactoryBuildPowerObligationV1>> {
        Ok(self.row(id, ctx)?.and_then(|row| row.receipt.as_ref()))
    }

    pub(in super::super) fn prepare<C: FnMut() -> bool>(
        &self,
        plan: &FactoryBuildCompletionPlan<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryBuiltRows> {
        let id = plan.input().spec.factory_id.as_str();
        if self.row(id, ctx)?.is_some() {
            return Err(capacity());
        }
        let count = self.rows.len().checked_add(1).ok_or_else(capacity)?;
        let bytes = amount(plan, ctx)?;
        if bytes > maximum {
            return Err(capacity());
        }
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let growth =
            MapGrowth::prepare::<String, Update<BuiltRow>, _>(count, self.nodes.as_ref(), ctx)?;
        pay_lookup(count, id, ctx)?;
        let row = BuiltRow {
            factory: plan.factory(),
            receipt: plan.construction_receipt().cloned(),
        };
        Ok(PreparedFactoryBuiltRows {
            row: Update::new(id, Admitted::new(row, fee), ctx)?,
            growth,
        })
    }
}

pub(in super::super) struct PreparedFactoryBuiltRows {
    row: Update<BuiltRow>,
    growth: MapGrowth,
}

impl PreparedFactoryBuiltRows {
    pub(in super::super) fn apply(self, target: &mut FactoryBuiltRows) {
        let Self { mut row, growth } = self;
        growth.apply(&mut target.nodes);
        let key = std::mem::take(&mut row.key);
        target.rows.insert(key, row);
    }
}

fn amount<C: FnMut() -> bool>(
    plan: &FactoryBuildCompletionPlan<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let input = plan.input();
    let spec = input.spec;
    let mut bytes = size_of::<BuiltRow>();
    let mut add = |visits, size: usize, ctx: &mut ControlPageContext<'_, C>| -> Result<()> {
        ctx.charge_work(visits, size as u64)?;
        bytes = bytes.checked_add(size).ok_or_else(capacity)?;
        Ok(())
    };
    for text in [
        input.builder,
        input.site_id,
        input.site_id,
        input.site_id,
        spec.factory_id.as_str(),
        spec.factory_id.as_str(),
        spec.display_name.as_str(),
        plan.site_location().unwrap_or_default(),
    ] {
        add(1, text.len(), ctx)?;
    }
    add(
        1,
        spec.tags
            .len()
            .checked_mul(size_of::<String>())
            .ok_or_else(capacity)?,
        ctx,
    )?;
    add(
        1,
        spec.build_cost
            .len()
            .checked_mul(size_of::<MaterialStack>())
            .ok_or_else(capacity)?,
        ctx,
    )?;
    for tag in &spec.tags {
        add(1, tag.len(), ctx)?;
    }
    for stack in &spec.build_cost {
        add(1, stack.kind.len(), ctx)?;
    }
    if let Some(receipt) = plan.construction_receipt() {
        for text in [
            &receipt.payer_agent_id,
            &receipt.profile_key,
            &receipt.profile_key,
        ] {
            add(1, text.len(), ctx)?;
        }
        if let Some(
            MaterialLedgerId::Agent(id)
            | MaterialLedgerId::Site(id)
            | MaterialLedgerId::Factory(id),
        ) = &receipt.material_ledger
        {
            add(1, id.len(), ctx)?;
        }
        for balances in [
            receipt.material_balances_before.as_ref(),
            receipt.material_balances_after.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            add(
                1,
                requested_btree_bytes::<String, i64>(balances.len()).ok_or_else(capacity)?,
                ctx,
            )?;
            for kind in balances.keys() {
                add(1, kind.len(), ctx)?;
            }
        }
    }
    Ok(bytes)
}

impl FactoryRows<'_> {
    /// The native refresh samples existing factories before inserting this one.
    pub(in super::super) fn before_factory_built<C: FnMut() -> bool>(
        &self,
        now: u64,
        policy: &crate::GameplayPolicyState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(crate::IndustryStage, u64)>> {
        self.qualify(ctx)?;
        let state = &self.base.state;
        let mut completed = 0u64;
        let mut stable = false;
        for key in state.factories.keys().chain(self.built.rows.keys()) {
            ctx.charge_work(1, 0)?;
            let Some(view) = self.read(key, ctx)? else {
                continue;
            };
            let factory = view.factory();
            completed = completed
                .checked_add(factory.production.completed_jobs)
                .ok_or_else(capacity)?;
            if !stable && !view.stable_history_cleared() {
                let previous = factory
                    .production
                    .last_completed_recipe_id
                    .as_deref()
                    .unwrap_or_default();
                let snapshot = factory
                    .production
                    .last_completed_canonical_snapshot
                    .as_ref()
                    .map_or("", |row| row.recipe_id.as_str());
                // Pay both whitespace scans and the exact untrimmed ID comparison.
                let bytes = previous.len().saturating_add(snapshot.len());
                ctx.charge_work(3, bytes.saturating_mul(2) as u64)?;
                stable = factory_has_canonical_stable_line(factory);
            }
        }
        let governed = policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0;
        let next = industry_stage_for_progress(
            stable,
            completed,
            state.industry_progress.completed_material_transits,
            governed,
        );
        Ok((next != self.industry_stage()).then_some((next, now)))
    }
}
