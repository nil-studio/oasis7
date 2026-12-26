use super::*;

impl World {
    pub(crate) fn schedule_recipe_local_scarcity_delay_for_quote(
        &self,
        factory_id: &str,
        recipe_id: &str,
        consume: &[MaterialStack],
        produce: &[MaterialStack],
    ) -> Result<(i64, String), String> {
        let factory = self
            .state
            .factories
            .get(factory_id)
            .ok_or_else(|| format!("factory not found: {factory_id}"))?;
        let effective_consume = merge_recipe_consume_with_maintenance_sink(self, consume, produce);
        let preferred_consume_ledger = factory.input_ledger.clone();
        // Quote the same site-bound ledger that ScheduleRecipe will use. The
        // BuildFactory compatibility fallback must not make a recipe quote
        // appear affordable from global stock.
        let consume_ledger = preferred_consume_ledger.clone();
        for stack in &effective_consume {
            if stack.amount <= 0 {
                return Err(format!(
                    "recipe consume must be > 0: {}={}",
                    stack.kind, stack.amount
                ));
            }
            let available = self.ledger_material_balance(&consume_ledger, stack.kind.as_str());
            if available < stack.amount {
                return Err(format!(
                    "insufficient material {}: requested {}, available {}",
                    stack.kind, stack.amount, available
                ));
            }
        }
        let bottleneck_tags =
            resolve_recipe_bottleneck_tags(self.recipe_profile(recipe_id), &effective_consume);
        let delay = compute_local_scarcity_delay_ticks(
            self,
            &preferred_consume_ledger,
            &consume_ledger,
            &effective_consume,
            &bottleneck_tags,
        ) as i64;
        let reason = match delay {
            0 => "none",
            1 => "local_bottleneck_deficit_moderate",
            _ => "local_bottleneck_deficit_severe",
        };
        Ok((delay, reason.to_string()))
    }
}

#[allow(unused_imports)]
pub(crate) use oasis7_runtime_paged_domain_steps::economy_emit::{
    ensure_profile_field_whitelist, governance_tax_bps_for_material_quotes, industry_stage_label,
    material_market_quote, merge_recipe_consume_with_maintenance_sink_for_state,
    recipe_stage_gate_allowed, resolve_recipe_bottleneck_tags,
};

pub(crate) fn merge_recipe_consume_with_maintenance_sink(
    world: &World,
    consume: &[MaterialStack],
    produce: &[MaterialStack],
) -> Vec<MaterialStack> {
    merge_recipe_consume_with_maintenance_sink_for_state(&world.state, consume, produce)
}

pub(super) fn compute_local_scarcity_delay_ticks(
    world: &World,
    preferred_consume_ledger: &MaterialLedgerId,
    consume_ledger: &MaterialLedgerId,
    consume: &[MaterialStack],
    bottleneck_tags: &[String],
) -> u32 {
    if *preferred_consume_ledger == MaterialLedgerId::world()
        || *consume_ledger != MaterialLedgerId::world()
        || bottleneck_tags.is_empty()
    {
        return 0;
    }

    let bottleneck_set: BTreeSet<&str> = bottleneck_tags.iter().map(String::as_str).collect();
    let mut requested_total: i128 = 0;
    let mut deficit_total: i128 = 0;
    for stack in consume {
        if stack.amount <= 0 {
            continue;
        }
        let normalized_kind = stack.kind.to_ascii_lowercase();
        if !bottleneck_set.contains(normalized_kind.as_str()) {
            continue;
        }
        let requested = stack.amount as i128;
        let available = world
            .ledger_material_balance(preferred_consume_ledger, stack.kind.as_str())
            .max(0) as i128;
        requested_total = requested_total.saturating_add(requested);
        deficit_total = deficit_total.saturating_add(requested.saturating_sub(available).max(0));
    }

    if requested_total <= 0 || deficit_total <= 0 {
        return 0;
    }
    let deficit_ratio_bps = deficit_total
        .saturating_mul(10_000)
        .saturating_div(requested_total);
    if deficit_ratio_bps >= 7_000 { 2 } else { 1 }
}

pub(crate) fn build_material_market_quotes(
    world: &World,
    preferred_consume_ledger: &MaterialLedgerId,
    consume: &[MaterialStack],
) -> Vec<MaterialMarketQuote> {
    let mut requested_by_kind: BTreeMap<String, i64> = BTreeMap::new();
    for stack in consume {
        if stack.amount <= 0 {
            continue;
        }
        let entry = requested_by_kind.entry(stack.kind.clone()).or_insert(0);
        *entry = entry.saturating_add(stack.amount);
    }
    if requested_by_kind.is_empty() {
        return Vec::new();
    }

    let governance_tax_bps = governance_tax_bps_for_material_quotes(&world.state.gameplay_policy);
    let mut quotes = Vec::with_capacity(requested_by_kind.len());
    for (kind, requested_amount) in requested_by_kind {
        let transit_loss_bps = material_transit_loss_bps_for_kind(world, kind.as_str());
        let local_available_amount = world
            .ledger_material_balance(preferred_consume_ledger, kind.as_str())
            .max(0);
        let world_available_amount = world
            .ledger_material_balance(&MaterialLedgerId::world(), kind.as_str())
            .max(0);
        quotes.push(material_market_quote(
            kind,
            requested_amount,
            local_available_amount,
            world_available_amount,
            transit_loss_bps,
            governance_tax_bps,
        ));
    }
    quotes
}
