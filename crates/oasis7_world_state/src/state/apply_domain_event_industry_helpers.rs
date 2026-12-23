use super::*;

pub fn validate_recipe_material_stacks(
    label: &str,
    stacks: &[MaterialStack],
) -> Result<(), String> {
    for stack in stacks {
        if stack.kind.trim().is_empty() || stack.amount <= 0 {
            return Err(format!(
                "{label} stack must have a non-empty kind and amount > 0"
            ));
        }
    }
    Ok(())
}

pub fn aggregate_recipe_material_stacks(
    stacks: &[MaterialStack],
) -> Result<BTreeMap<String, i64>, String> {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for stack in stacks {
        let entry = totals.entry(stack.kind.clone()).or_insert(0);
        *entry = entry
            .checked_add(stack.amount)
            .ok_or_else(|| format!("material amount overflow for kind={}", stack.kind))?;
    }
    Ok(totals)
}

pub fn validate_recipe_output_capacity(
    ledgers: &BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
    ledger: &MaterialLedgerId,
    produce: &[MaterialStack],
    byproducts: &[MaterialStack],
) -> Result<(), String> {
    validate_recipe_material_stacks("produce", produce)?;
    validate_recipe_material_stacks("byproduct", byproducts)?;

    let mut totals = aggregate_recipe_material_stacks(produce)?;
    for (kind, amount) in aggregate_recipe_material_stacks(byproducts)? {
        let entry = totals.entry(kind).or_insert(0);
        *entry = entry
            .checked_add(amount)
            .ok_or_else(|| "combined output amount overflow".to_string())?;
    }

    let current_balances = ledgers.get(ledger);
    for (kind, amount) in totals {
        let current = current_balances
            .and_then(|balances| balances.get(&kind))
            .copied()
            .unwrap_or(0);
        if current < 0 {
            return Err(format!(
                "negative existing material balance: ledger={ledger} kind={kind} balance={current}"
            ));
        }
        current.checked_add(amount).ok_or_else(|| {
            format!("material output balance overflow: ledger={ledger} kind={kind}")
        })?;
    }
    Ok(())
}

/// The same maintenance sink is charged by normal and restricted-power schedules.
pub fn recipe_consume_with_maintenance(
    state: &crate::WorldState,
    consume: &[crate::MaterialStack],
    produce: &[crate::MaterialStack],
) -> Vec<crate::MaterialStack> {
    recipe_consume_with_product_lookup(consume, produce, |key| state.product_profiles.get(key))
}

pub fn recipe_consume_with_product_lookup<'a>(
    consume: &[crate::MaterialStack],
    produce: &[crate::MaterialStack],
    product: impl Fn(&str) -> Option<&'a oasis7_agent_api::ProductProfileV1>,
) -> Vec<crate::MaterialStack> {
    let mut merged = std::collections::BTreeMap::<String, i64>::new();
    for stack in consume {
        let entry = merged.entry(stack.kind.clone()).or_default();
        *entry = entry.saturating_add(stack.amount);
    }
    for stack in produce.iter().filter(|s| s.amount > 0) {
        if let Some(profile) = product(&stack.kind) {
            for sink in profile.maintenance_sink.iter().filter(|s| s.amount > 0) {
                let entry = merged.entry(sink.kind.clone()).or_default();
                *entry = entry.saturating_add(sink.amount.saturating_mul(stack.amount));
            }
        }
    }
    merged
        .into_iter()
        .map(|(kind, amount)| crate::MaterialStack::new(kind, amount))
        .collect()
}
