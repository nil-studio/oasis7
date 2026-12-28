// Source: crates/oasis7_world_state_owned_graph/src/world_rules/industrial.rs :: AgentManufacturingQuoteV1
// INDUSTRIAL_QUOTE_SERIALIZE_CLOSURE_FINGERPRINT: 767f56348a5b3857dd9adf3172a86f1fdadbb34463b560a4ad4fe0d163676e0e
use super::*;
#[derive(serde::Serialize)]
pub struct AgentManufacturingQuoteDigestView<'a> {
    pub policy_version: &'a u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world_binding: Option<&'a str>,
    pub recipe_id: &'a String,
    pub owner_id: &'a String,
    pub owner_player_id: &'a String,
    pub owner_source_id: &'a String,
    pub factory_id: &'a String,
    pub quoted_at: &'a WorldTime,
    pub expires_at: &'a WorldTime,
    pub quote_digest: &'static str,
    pub dependency_digest: &'a String,
    pub delivery_location_id: &'a String,
    pub inputs: &'a BTreeMap<String, i64>,
    pub input_ledger: &'a MaterialLedgerId,
    pub electricity: &'a i64,
    pub claim_cost: &'a AgentClaimCostQuote,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire::ref_wire")]
    pub upfront_liquid: &'a u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire::ref_wire")]
    pub liquid_after_reservation: &'a u128,
    pub electricity_after_reservation: &'a i64,
    pub maintenance_per_tick: &'a i64,
}
impl<'a> AgentManufacturingQuoteDigestView<'a> {
    pub fn new(value: &'a super::AgentManufacturingQuoteV1) -> Self {
        Self {
            policy_version: &value.policy_version,
            world_binding: value.world_binding.as_deref(),
            recipe_id: &value.recipe_id,
            owner_id: &value.owner_id,
            owner_player_id: &value.owner_player_id,
            owner_source_id: &value.owner_source_id,
            factory_id: &value.factory_id,
            quoted_at: &value.quoted_at,
            expires_at: &value.expires_at,
            quote_digest: "",
            dependency_digest: &value.dependency_digest,
            delivery_location_id: &value.delivery_location_id,
            inputs: &value.inputs,
            input_ledger: &value.input_ledger,
            electricity: &value.electricity,
            claim_cost: &value.claim_cost,
            upfront_liquid: &value.upfront_liquid,
            liquid_after_reservation: &value.liquid_after_reservation,
            electricity_after_reservation: &value.electricity_after_reservation,
            maintenance_per_tick: &value.maintenance_per_tick,
        }
    }
}

// Source: crates/oasis7_agent_api/src/world_quote/factory_catalog.rs :: builtin_factory_spec
// BUILTIN_FACTORY_SPEC_PROFILE_FINGERPRINT: a4b3861ddf82b06bb024d34db7dc4639254cb48f557c8480ee79a4ec21b2cb5a
pub struct BuiltinFactorySpecAllocationProfile {
    pub peak_bytes: usize,
    pub work_visits: u64,
    pub work_bytes: u64,
}
pub fn builtin_factory_spec_allocation_profile(
    factory_kind: &str,
    factory_id: &str,
) -> Option<BuiltinFactorySpecAllocationProfile> {
    let (static_text, tag_count, stack_count, visits, dynamic_string_count) = match factory_kind {
        "factory.assembler.mk1" => (89usize, 2usize, 3usize, 10u64, 8u64),
        "factory.smelter.mk1" => (85usize, 2usize, 3usize, 10u64, 8u64),
        _ => return None,
    };
    let static_vec_bytes = tag_count
        .checked_mul(std::mem::size_of::<String>())
        .and_then(|n| {
            n.checked_add(
                stack_count.checked_mul(std::mem::size_of::<oasis7_agent_api::MaterialStack>())?,
            )
        })?;
    let peak_bytes = std::mem::size_of::<oasis7_agent_api::FactoryModuleSpec>()
        .checked_add(static_text)?
        .checked_add(static_vec_bytes)?
        .checked_add(factory_id.len())?;
    let work_bytes = static_text.checked_add(factory_id.len().checked_mul(2)?)?;
    let work_visits = visits.checked_add(dynamic_string_count)?;
    let work_bytes = u64::try_from(work_bytes).ok()?;
    Some(BuiltinFactorySpecAllocationProfile {
        peak_bytes,
        work_visits,
        work_bytes,
    })
}
pub fn factory_module_spec_matches_with_work<E>(
    left: &oasis7_agent_api::FactoryModuleSpec,
    right: &oasis7_agent_api::FactoryModuleSpec,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    work(
        1,
        left.factory_id.len().saturating_add(right.factory_id.len()) as u64,
    )?;
    if left.factory_id != right.factory_id {
        return Ok(false);
    }
    work(
        1,
        left.display_name
            .len()
            .saturating_add(right.display_name.len()) as u64,
    )?;
    if left.display_name != right.display_name {
        return Ok(false);
    }
    work(1, 0)?;
    if left.tier != right.tier {
        return Ok(false);
    }
    work(1, 0)?;
    if left.tags.len() != right.tags.len() {
        return Ok(false);
    }
    work(
        (left.tags.len() as u64).saturating_add(1).saturating_mul(2),
        0,
    )?;
    for (left_value, right_value) in left.tags.iter().zip(&right.tags) {
        work(1, left_value.len().saturating_add(right_value.len()) as u64)?;
        if left_value != right_value {
            return Ok(false);
        }
    }
    work(1, 0)?;
    if left.build_cost.len() != right.build_cost.len() {
        return Ok(false);
    }
    work(
        (left.build_cost.len() as u64)
            .saturating_add(1)
            .saturating_mul(2),
        0,
    )?;
    for (left_value, right_value) in left.build_cost.iter().zip(&right.build_cost) {
        work(
            1,
            left_value.kind.len().saturating_add(right_value.kind.len()) as u64,
        )?;
        if left_value.kind != right_value.kind {
            return Ok(false);
        }
        work(1, 0)?;
        if left_value.amount != right_value.amount {
            return Ok(false);
        }
    }
    work(1, 0)?;
    if left.build_time_ticks != right.build_time_ticks {
        return Ok(false);
    }
    work(1, 0)?;
    if left.base_power_draw != right.base_power_draw {
        return Ok(false);
    }
    work(1, 0)?;
    if left.recipe_slots != right.recipe_slots {
        return Ok(false);
    }
    work(1, 0)?;
    if left.throughput_bps != right.throughput_bps {
        return Ok(false);
    }
    work(1, 0)?;
    if left.maintenance_per_tick != right.maintenance_per_tick {
        return Ok(false);
    }
    Ok(true)
}
