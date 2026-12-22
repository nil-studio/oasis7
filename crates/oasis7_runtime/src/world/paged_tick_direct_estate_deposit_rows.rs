//! Staged organization row queries, order slot reservation scans, and shared material entry preparation.
use super::*;

impl<'a> OrganizationRows<'a> {
    pub(in super::super::super) fn starter_location(
        &self,
        actor: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&oasis7_world_state::state::AgentLocationAuthorityV1>> {
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, actor.len() as u64)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
            {
                if let Some(d) = row.order.as_ref().and_then(|o| o.delivery.as_ref())
                    && d.claim.target_agent_id == actor
                {
                    return Ok(Some(&d.location));
                }
                if let Some(g) = &row.starter
                    && g.location.0 == actor
                {
                    return Ok(Some(&g.location.1));
                }
            }
        }
        Ok(None)
    }
    pub(in super::super::super) fn order(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&oasis7_world_state::world_rules::AgentIndustrialOrderV1>> {
        self.qualify(ctx)?;
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, key.len() as u64)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(o) = &row.order
                && o.key == key
            {
                return Ok(Some(&o.row));
            }
        }
        let Some(rules) = &self.base.state.world_rules else {
            return Ok(None);
        };
        pay_lookup(rules.agent_orders.len(), key, ctx)?;
        Ok(rules.agent_orders.get(key))
    }
    pub(super) fn operation_factory(
        &self,
        op: &oasis7_agent_api::world_action::RecipeSubstitutionCommandV1,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&str>> {
        use oasis7_agent_api::world_action::RecipeSubstitutionCommandV1 as Op;
        self.qualify(ctx)?;
        let base = self.base.state.world_rules.as_ref();
        let id = match op {
            Op::PublishAuthority { .. } => return Ok(None),
            Op::Confirm { confirmation } => &confirmation.preview.request.root_ref.id,
            Op::Convert { decision_ref }
            | Op::ApplyBinding { decision_ref }
            | Op::Cutover { decision_ref, .. } => {
                for entry in self.entries.iter().rev() {
                    ctx.charge_work(1, 0)?;
                    if let Entry::Effect(effect, _) = entry
                        && let OrganizationEffect::Recovery(row) = &effect.delta
                        && let Some(sub) = row.execution.as_deref()
                    {
                        pay_lookup(sub.decisions.len(), &decision_ref.id, ctx)?;
                        if let Some(d) = sub.decisions.get(&decision_ref.id) {
                            return self.root_factory(&d.intent.preview.request.root_ref.id, ctx);
                        }
                    }
                }
                let Some(sub) = base.map(|r| &r.substitution) else {
                    return Ok(None);
                };
                pay_lookup(sub.decisions.len(), &decision_ref.id, ctx)?;
                let Some(d) = sub.decisions.get(&decision_ref.id) else {
                    return Ok(None);
                };
                &d.intent.preview.request.root_ref.id
            }
        };
        self.root_factory(id, ctx)
    }
    pub(super) fn root_factory(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&str>> {
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(work) = row.work.as_deref()
            {
                pay_lookup(work.roots.len(), id, ctx)?;
                if let Some(root) = work.roots.get(id) {
                    return Ok(Some(&root.factory_id));
                }
            }
        }
        let Some(rules) = &self.base.state.world_rules else {
            return Ok(None);
        };
        pay_lookup(rules.industrial_work.roots.len(), id, ctx)?;
        Ok(rules
            .industrial_work
            .roots
            .get(id)
            .map(|r| r.factory_id.as_str()))
    }
    pub(super) fn lot_factory(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<&str>> {
        self.qualify(ctx)?;
        let mut work = self
            .base
            .state
            .world_rules
            .as_ref()
            .map(|r| &r.industrial_work);
        for entry in self.entries.iter().rev() {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(w) = row.work.as_deref()
            {
                pay_lookup(w.lots.len(), id, ctx)?;
                if w.lots.contains_key(id) {
                    work = Some(w);
                    break;
                }
            }
        }
        let Some(w) = work else { return Ok(None) };
        pay_lookup(w.lots.len(), id, ctx)?;
        Ok(w.lots.get(id).and_then(|lot| match &lot.source_ledger {
            crate::MaterialLedgerId::Factory(f) => Some(f.as_str()),
            _ => None,
        }))
    }
    pub(super) fn prepare_deposit_entry(
        &self,
        owned: OwnedOrganizationDepositDelta,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<SharedMaterialEntry<'a>> {
        self.qualify(ctx)?;
        let mut fee = reserve(0, maximum, ctx)?;
        // The WorldState owner has already paid for the separately boxed
        // delta and all of its retained children.
        let delta = OrganizationEffect::Deposit(Box::new(owned.transfer_into(&mut fee)?));
        self.prepare_shared_material_entry(delta, fee, false, maximum, ctx)
    }

    pub(in super::super) fn prepare_shared_material_entry(
        &self,
        delta: OrganizationEffect,
        mut fee: MemoryReservation,
        shared_custody: bool,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<SharedMaterialEntry<'a>> {
        self.qualify(ctx)?;
        let mut structural = delta.install_backing(
            &self.base.state,
            &self.entries,
            shared_custody,
            maximum,
            ctx,
        )?;
        let mut strings = delta.install_strings(maximum, ctx)?;
        let storage = reserve(size_of::<InstallEffect>(), maximum, ctx)?;
        let growth = self.prepare_next(maximum, ctx)?;
        fee.merge(&mut structural)
            .expect("same-pool organization backing");
        fee.merge(&mut strings._fee)
            .expect("same-pool organization keys");
        let effect = InstallEffect {
            delta,
            strings,
            // This writer uses the shared ActorRows mailbox in action order.
            mailbox: Publication::empty(maximum, ctx)?,
            shared_custody,
            fee,
        };
        Ok(SharedMaterialEntry {
            entry: Entry::Effect(Box::new(effect), storage),
            growth,
        })
    }
}

impl OrganizationRows<'_> {
    pub(in super::super::super) fn append_orders<'a>(
        &'a self,
        rows: &mut Vec<(
            &'a str,
            Option<&'a oasis7_world_state::world_rules::AgentIndustrialOrderV1>,
        )>,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if rows.capacity() - rows.len() < self.entries.len() {
            return Err(invalid());
        }
        for entry in &self.entries {
            ctx.charge_work(1, 0)?;
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(o) = &row.order
            {
                rows.push((&o.key, Some(&o.row)));
            }
        }
        Ok(())
    }
    pub(in super::super::super) fn reserved_slots(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<usize> {
        use oasis7_world_state::world_rules::AgentIndustrialPhaseV1::{
            Producing, ProductionBlocked, Reserved,
        };
        self.qualify(ctx)?;
        let mut count = 0;
        let retained = self
            .base
            .state
            .world_rules
            .iter()
            .flat_map(|rules| rules.agent_orders.iter());
        ctx.charge_work(self.entries.len() as u64, 0)?;
        let staged = self.entries.iter().filter_map(|entry| {
            if let Entry::Effect(effect, _) = entry
                && let OrganizationEffect::Recovery(row) = &effect.delta
                && let Some(o) = &row.order
            {
                Some((&o.key, &o.row))
            } else {
                None
            }
        });
        for (key, row) in retained.chain(staged) {
            ctx.charge_work(1, id.len().saturating_add(row.factory_id.len()) as u64)?;
            if row.factory_id == id
                && matches!(row.phase, Reserved | Producing | ProductionBlocked)
                && self
                    .order(key, ctx)?
                    .is_some_and(|latest| std::ptr::eq(latest, row))
            {
                count += 1;
            }
        }
        Ok(count)
    }
}

impl OrganizationRows<'_> {
    pub(in super::super::super) fn contract_views<'r>(
        &'r self,
        base: &WorldState,
        actors: &'r AgentRows<'_>,
        prior: &PriorObservations<'r>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'r>> {
        ctx.charge_work(2, 0)?;
        if !std::ptr::eq(&self.base.state, base) {
            return Err(invalid());
        }
        self.views_with_tail(Some(actors), &[], Some(prior), 0, maximum, ctx)
    }
}

#[cfg(test)]
impl OrganizationViews<'_> {
    pub(in super::super::super) fn settlement_order_for_test(&self) -> Vec<&'static str> {
        self.activity
            .iter()
            .filter_map(|row| match row {
                OrganizationActivityStage::Settlement { .. } => Some("settlement"),
                OrganizationActivityStage::Registration(_) => Some("registration"),
                _ => None,
            })
            .collect()
    }
}
