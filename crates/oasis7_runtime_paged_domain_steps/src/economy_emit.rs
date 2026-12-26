//! Stateless economy module emit codecs, market quote calculators, and recipe support helpers.

use std::collections::BTreeSet;

use oasis7_agent_api::MaterialStack;
use oasis7_agent_api::world_resource::ResourceStock;
use oasis7_wasm_abi::ModuleOutput;
use oasis7_world_state::{
    Action, GameplayPolicyState, IndustryStage, MaterialMarketQuote, RecipeProfileV1, RejectReason,
    WorldState,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub const FACTORY_BUILD_DECISION_EMIT_KIND: &str = "economy.factory_build_decision";
pub const RECIPE_EXECUTION_PLAN_EMIT_KIND: &str = "economy.recipe_execution_plan";
pub const PRODUCT_VALIDATION_EMIT_KIND: &str = "economy.product_validation";

const BOTTLENECK_TAG_KINDS: &[&str] = &["iron_ingot", "copper_wire", "control_chip", "motor_mk1"];

#[derive(Debug, Clone, Serialize)]
pub struct ProductValidationModuleCallRequest {
    pub product_id: String,
    pub stack: MaterialStack,
    pub deterministic_seed: u64,
    pub kind: String,
    pub amount: i64,
}

#[expect(
    clippy::large_enum_variant,
    reason = "Action resolution variants preserve the existing runtime error/API shape; boxing would change callers."
)]
pub enum EconomyActionResolution {
    Resolved(Action),
    Rejected(RejectReason),
}

pub fn decode_emit<T: DeserializeOwned>(
    output: &ModuleOutput,
    expected_emit_kind: &str,
) -> Result<T, String> {
    let mut matches = output
        .emits
        .iter()
        .filter(|emit| emit.kind == expected_emit_kind);
    let Some(first) = matches.next() else {
        return Err(format!(
            "missing {expected_emit_kind} emit in module output"
        ));
    };
    if matches.next().is_some() {
        return Err(format!(
            "multiple {expected_emit_kind} emits in module output"
        ));
    }
    serde_json::from_value(first.payload.clone())
        .map_err(|err| format!("decode {expected_emit_kind} failed: {err}"))
}

/// A preview changes only the named agent's resource reads, never the World.
#[derive(Clone, Copy)]
pub struct RecipeResourceRead<'a> {
    pub agent_id: &'a str,
    pub resources: &'a ResourceStock,
}

pub fn ensure_profile_field_whitelist<T: serde::Serialize>(
    profile: &T,
    allowed_fields: &[&str],
    profile_label: &str,
) -> Result<(), String> {
    let value = serde_json::to_value(profile)
        .map_err(|err| format!("{profile_label} whitelist encode failed: {err}"))?;
    let serde_json::Value::Object(fields) = value else {
        return Err(format!(
            "{profile_label} whitelist rejected: payload is not an object"
        ));
    };
    let allowed: BTreeSet<&str> = allowed_fields.iter().copied().collect();
    for key in fields.keys() {
        if !allowed.contains(key.as_str()) {
            return Err(format!(
                "{profile_label} whitelist rejected: field `{key}` is not allowed"
            ));
        }
    }
    Ok(())
}

pub fn merge_recipe_consume_with_maintenance_sink_for_state(
    state: &WorldState,
    consume: &[MaterialStack],
    produce: &[MaterialStack],
) -> Vec<MaterialStack> {
    oasis7_world_state::state::apply_domain_event_industry_helpers::recipe_consume_with_maintenance(
        state, consume, produce,
    )
}

fn infer_bottleneck_tags(consume: &[MaterialStack]) -> Vec<String> {
    let tags: BTreeSet<String> = consume
        .iter()
        .filter_map(|stack| {
            let normalized = stack.kind.to_ascii_lowercase();
            BOTTLENECK_TAG_KINDS
                .iter()
                .find(|kind| normalized == **kind)
                .map(|kind| (*kind).to_string())
        })
        .collect();
    tags.into_iter().collect()
}

pub fn governance_tax_bps_for_material_quotes(policy: &GameplayPolicyState) -> u16 {
    policy
        .electricity_tax_bps
        .saturating_add(policy.data_tax_bps)
        .min(10_000)
}

pub fn material_market_quote(
    kind: String,
    requested_amount: i64,
    local_available_amount: i64,
    world_available_amount: i64,
    transit_loss_bps: i64,
    governance_tax_bps: u16,
) -> MaterialMarketQuote {
    let local_deficit_amount = requested_amount
        .saturating_sub(local_available_amount)
        .max(0);
    let deficit_ratio_bps = if requested_amount > 0 {
        ((local_deficit_amount as i128)
            .saturating_mul(10_000)
            .saturating_div(requested_amount as i128)) as i64
    } else {
        0
    };
    let effective_cost_index_ppm = 1_000_000_i64
        .saturating_add(deficit_ratio_bps.saturating_mul(100))
        .saturating_add(transit_loss_bps.saturating_mul(100))
        .saturating_add(i64::from(governance_tax_bps).saturating_mul(100));
    MaterialMarketQuote {
        kind,
        requested_amount,
        local_available_amount,
        world_available_amount,
        local_deficit_amount,
        transit_loss_bps,
        governance_tax_bps,
        effective_cost_index_ppm,
    }
}

pub use oasis7_world_state::world::pure_helpers::recipe_stage_gate_allowed;

pub fn industry_stage_label(stage: IndustryStage) -> &'static str {
    match stage {
        IndustryStage::Bootstrap => "bootstrap",
        IndustryStage::ScaleOut => "scale_out",
        IndustryStage::Governance => "governance",
    }
}

pub fn resolve_recipe_bottleneck_tags(
    recipe_profile: Option<&RecipeProfileV1>,
    consume: &[MaterialStack],
) -> Vec<String> {
    let from_profile: BTreeSet<String> = recipe_profile
        .map(|profile| {
            profile
                .bottleneck_tags
                .iter()
                .map(|tag| tag.trim().to_ascii_lowercase())
                .filter(|tag| !tag.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !from_profile.is_empty() {
        return from_profile.into_iter().collect();
    }
    infer_bottleneck_tags(consume)
}
