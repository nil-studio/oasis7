//! Shared ordered Hot/paid industrial order and production checks.
use super::*;

fn meter_tree_iteration<M: IndustrialOrderMeter + ?Sized>(
    meter: &mut M,
    entries: usize,
) -> Result<(), M::Error> {
    let height = (usize::BITS - entries.max(1).leading_zeros()) as u64;
    let visits = (entries as u64)
        .saturating_mul(2)
        .saturating_add(height.saturating_mul(2))
        .saturating_add(1);
    meter.work(visits, 0)
}

/// Callbacks for the ordered part of industrial order validation. The Hot
/// implementation preserves the original API; paid callers meter comparisons
/// and hashes while this module retains the original business-check order.
pub trait IndustrialOrderMeter {
    type Error;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;

    fn text_eq(&mut self, left: &str, right: &str) -> Result<bool, Self::Error> {
        self.work(
            1,
            left.len()
                .saturating_add(right.len())
                .min(u64::MAX as usize) as u64,
        )?;
        Ok(left == right)
    }

    fn string_map_eq(
        &mut self,
        left: &BTreeMap<String, i64>,
        right: &BTreeMap<String, i64>,
    ) -> Result<bool, Self::Error> {
        self.work(1, 0)?;
        if left.len() != right.len() {
            return Ok(false);
        }
        meter_tree_iteration(self, left.len())?;
        meter_tree_iteration(self, right.len())?;
        let mut max_key = 0usize;
        for key in left.keys().chain(right.keys()) {
            self.work(1, key.len().min(u64::MAX as usize) as u64)?;
            max_key = max_key.max(key.len());
        }
        let count = left.len();
        let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
        let visits = (count as u64)
            .saturating_mul(height.saturating_mul(4).saturating_add(2))
            .saturating_add(1);
        let bytes = (count as u64)
            .saturating_mul(height.saturating_mul(4).saturating_add(2))
            .saturating_mul((max_key as u64).saturating_mul(2));
        self.work(visits, bytes)?;
        Ok(left == right)
    }

    fn quote_digest_matches(
        &mut self,
        quote: &AgentManufacturingQuoteV1,
        expected: &str,
    ) -> Result<bool, Self::Error>;

    fn order_id_matches(
        &mut self,
        order_id: &str,
        target_agent_id: &str,
    ) -> Result<bool, Self::Error>;
}

/// Meter hooks for the shared production eligibility sequence. Paid callers
/// supply latest durability and the source-closed catalog constructor.
pub trait IndustrialEligibilityMeter: IndustrialOrderMeter {
    fn factory_builder_and_spec_match(
        &mut self,
        factory_id: &str,
        builder_agent_id: &str,
        owner: &str,
        actual: &oasis7_wasm_abi::FactoryModuleSpec,
    ) -> Result<bool, Self::Error>;

    fn factory_durability_is_positive(
        &mut self,
        factory_id: &str,
        base_durability_ppm: i64,
    ) -> Result<bool, Self::Error>;
}

pub(super) struct HotIndustrialOrderMeter;

impl IndustrialOrderMeter for HotIndustrialOrderMeter {
    type Error = WorldError;

    fn work(&mut self, _visits: u64, _bytes: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn quote_digest_matches(
        &mut self,
        quote: &AgentManufacturingQuoteV1,
        expected: &str,
    ) -> Result<bool, Self::Error> {
        let digest = crate::util::hash_json(&AgentManufacturingQuoteDigestView::new(quote))?;
        Ok(digest == quote.quote_digest && digest == expected)
    }

    fn order_id_matches(
        &mut self,
        order_id: &str,
        target_agent_id: &str,
    ) -> Result<bool, Self::Error> {
        Ok(target_agent_id == format!("industrial:{}", crate::util::hash_json(&order_id)?))
    }
}

pub(super) struct HotIndustrialEligibilityMeter;

impl IndustrialOrderMeter for HotIndustrialEligibilityMeter {
    type Error = WorldError;

    fn work(&mut self, _visits: u64, _bytes: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn quote_digest_matches(
        &mut self,
        quote: &AgentManufacturingQuoteV1,
        expected: &str,
    ) -> Result<bool, Self::Error> {
        let digest = crate::util::hash_json(&AgentManufacturingQuoteDigestView::new(quote))?;
        Ok(digest == quote.quote_digest && digest == expected)
    }

    fn order_id_matches(
        &mut self,
        order_id: &str,
        target_agent_id: &str,
    ) -> Result<bool, Self::Error> {
        Ok(target_agent_id == format!("industrial:{}", crate::util::hash_json(&order_id)?))
    }
}

impl IndustrialEligibilityMeter for HotIndustrialEligibilityMeter {
    fn factory_builder_and_spec_match(
        &mut self,
        factory_id: &str,
        builder_agent_id: &str,
        owner: &str,
        actual: &oasis7_wasm_abi::FactoryModuleSpec,
    ) -> Result<bool, Self::Error> {
        let Some(canonical) = crate::builtin_factory_spec("factory.assembler.mk1", factory_id)
        else {
            return Ok(false);
        };
        if builder_agent_id != owner {
            return Ok(false);
        }
        Ok(actual == &canonical)
    }

    fn factory_durability_is_positive(
        &mut self,
        _factory_id: &str,
        base_durability_ppm: i64,
    ) -> Result<bool, Self::Error> {
        Ok(base_durability_ppm > 0)
    }
}

fn meter_lookup<M: IndustrialOrderMeter>(
    meter: &mut M,
    count: usize,
    key: &str,
) -> Result<(), M::Error> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let visits = height.saturating_mul(12);
    let bytes = visits.saturating_mul((key.len() as u64).saturating_mul(2));
    meter.work(visits, bytes)
}

pub(super) fn manufacturing_owner_root_with_meter<'a, M: IndustrialOrderMeter>(
    state: &'a WorldState,
    owner: &str,
    meter: &mut M,
) -> Result<Result<&'a crate::gameplay_state::StarterOcClaimState, &'static str>, M::Error> {
    meter_lookup(meter, state.agents.len(), owner)?;
    if !state.agents.contains_key(owner) {
        return Ok(Err("primary_bound_agent_missing"));
    }
    meter_lookup(meter, state.starter_oc_claims.len(), owner)?;
    let Some(root) = state.starter_oc_claims.get(owner) else {
        return Ok(Err("primary_bound_agent_required"));
    };
    if !meter.text_eq(&root.agent_id, owner)?
        || root.player_id.is_empty()
        || root.public_key.as_ref().is_none_or(String::is_empty)
    {
        return Ok(Err("primary_owner_source_unavailable"));
    }
    Ok(Ok(root))
}

pub(super) fn production_eligibility(
    state: &WorldState,
    owner: &str,
    factory_id: &str,
    location: &str,
) -> Result<(), WorldError> {
    let mut meter = HotIndustrialEligibilityMeter;
    match production_eligibility_with_meter(state, owner, factory_id, location, &mut meter) {
        Err(error) => Err(error),
        Ok(Err(reason)) => Err(invalid(reason)),
        Ok(Ok(())) => Ok(()),
    }
}

pub fn order_production_eligibility_with_meter<M: IndustrialEligibilityMeter>(
    state: &WorldState,
    order: &AgentIndustrialOrderV1,
    meter: &mut M,
) -> Result<Result<(), &'static str>, M::Error> {
    match production_eligibility_with_meter(
        state,
        &order.owner_id,
        &order.factory_id,
        &order.quote.delivery_location_id,
        meter,
    )? {
        Err(reason) => return Ok(Err(reason)),
        Ok(()) => {}
    }
    meter_lookup(meter, state.factories.len(), &order.factory_id)?;
    let Some(factory) = state.factories.get(&order.factory_id) else {
        return Ok(Err("factory_missing"));
    };
    let ledger_bytes = ledger_dynamic_bytes(&factory.input_ledger)
        .saturating_add(ledger_dynamic_bytes(&order.quote.input_ledger));
    meter.work(1, ledger_bytes as u64)?;
    if factory.input_ledger != order.quote.input_ledger {
        return Ok(Err("manufacturing_input_source_changed"));
    }
    let owner = state.resolved_agent_owner_view_with(&order.owner_id, &mut |visits, bytes| {
        meter.work(visits, bytes)
    })?;
    let Some(owner) = owner else {
        return Ok(Err("manufacturing_root_owner_changed"));
    };
    if !meter.text_eq(owner.player_id, &order.quote.owner_player_id)? {
        return Ok(Err("manufacturing_root_owner_changed"));
    }
    // Width calculation takes up to 19 divisions, then source_id_matches emits
    // up to 20 decimal digits. Admit both loops before either one runs; the
    // following byte charge remains immediately before the string comparison.
    meter.work(41, 0)?;
    meter.work(
        1,
        owner
            .source_id
            .formatted_len()
            .unwrap_or(usize::MAX)
            .saturating_add(order.quote.owner_source_id.len()) as u64,
    )?;
    if !owner.source_id_matches(&order.quote.owner_source_id) {
        return Ok(Err("manufacturing_root_owner_changed"));
    }
    meter.work(1, 0)?;
    if owner.public_key.is_none_or(str::is_empty) {
        return Ok(Err("manufacturing_root_owner_changed"));
    }
    Ok(Ok(()))
}

fn ledger_dynamic_bytes(value: &MaterialLedgerId) -> usize {
    match value {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    }
}

pub(super) fn production_eligibility_with_meter<M: IndustrialEligibilityMeter>(
    state: &WorldState,
    owner: &str,
    factory_id: &str,
    location: &str,
    meter: &mut M,
) -> Result<Result<(), &'static str>, M::Error> {
    match manufacturing_owner_root_with_meter(state, owner, meter)? {
        Err(reason) => return Ok(Err(reason)),
        Ok(_) => {}
    }
    meter_lookup(meter, state.retired_factory_ids.len(), factory_id)?;
    if state.retired_factory_ids.contains(factory_id) {
        return Ok(Err("factory_retired"));
    }
    meter_tree_iteration(meter, state.gameplay_policy.blocked_agents.len())?;
    for id in &state.gameplay_policy.blocked_agents {
        if meter.text_eq(id, owner)? {
            return Ok(Err("production_authority_blocked"));
        }
    }
    meter_lookup(meter, state.factories.len(), factory_id)?;
    let Some(factory) = state.factories.get(factory_id) else {
        return Ok(Err("factory_missing"));
    };
    if !meter.factory_builder_and_spec_match(
        factory_id,
        &factory.builder_agent_id,
        owner,
        &factory.spec,
    )? {
        return Ok(Err("owned_working_assembler_required"));
    }
    meter.work(1, 0)?;
    if factory.spec.recipe_slots < 2 {
        return Ok(Err("owned_working_assembler_required"));
    }
    if !meter.factory_durability_is_positive(factory_id, factory.durability_ppm)? {
        return Ok(Err("owned_working_assembler_required"));
    }
    meter_lookup(
        meter,
        state.factory_site_authorities.len(),
        &factory.site_id,
    )?;
    let Some(site) = state.factory_site_authorities.get(&factory.site_id) else {
        return Ok(Err("factory_site_authority_unavailable"));
    };
    meter_lookup(meter, state.location_anchors.len(), location)?;
    let Some(anchor) = state.location_anchors.get(location) else {
        return Ok(Err("factory_location_unavailable"));
    };
    meter.work(1, 0)?;
    if !site.active {
        return Ok(Err("factory_authority_changed"));
    }
    meter.work(1, 0)?;
    if !site.chunk_ready {
        return Ok(Err("factory_authority_changed"));
    }
    if !meter.text_eq(&site.location_id, location)? {
        return Ok(Err("factory_authority_changed"));
    }
    meter.work(1, 0)?;
    if !anchor.active {
        return Ok(Err("factory_authority_changed"));
    }
    let location_matches = match factory.site_location_id.as_deref() {
        Some(value) => meter.text_eq(value, location)?,
        None => false,
    };
    if !location_matches {
        return Ok(Err("factory_authority_changed"));
    }
    if meter.text_eq(&site.owner_agent_id, owner)? {
        return Ok(Ok(()));
    }
    meter_tree_iteration(meter, site.authorized_agent_ids.len())?;
    for id in &site.authorized_agent_ids {
        if meter.text_eq(id, owner)? {
            return Ok(Ok(()));
        }
    }
    Ok(Err("factory_authority_changed"))
}

pub fn order_production_eligibility(
    state: &WorldState,
    order: &AgentIndustrialOrderV1,
) -> Result<(), WorldError> {
    let mut meter = HotIndustrialEligibilityMeter;
    match order_production_eligibility_with_meter(state, order, &mut meter) {
        Err(error) => Err(error),
        Ok(Err(reason)) => Err(invalid(reason)),
        Ok(Ok(())) => Ok(()),
    }
}
