//! Anti-oracle subsurface discovery quote & reveal helpers for `World`.
//!
//! Dark-staged (`#10617` PR 1/2): preserves existing `builtin_recipe_quote`
//! behavior verbatim while exposing sanitized quote and CAS reveal seams for
//! downstream cutover.

use serde::{Deserialize, Serialize};

use super::{NativeBuiltinRecipeQuote, World, WorldError};

pub use oasis7_world_state::subsurface_discovery::{
    M4_SUBSURFACE_DISCOVERY_STATE_KEY, SUBSURFACE_HIDDEN_ORACLE_FIELDS,
    SubsurfaceDiscoveryOutcomeV1, SubsurfaceDiscoveryRegistryV1, SubsurfaceDiscoveryRuleVersionV1,
    SubsurfaceDiscoverySlotV1, SubsurfaceDiscoveryTriggerKindV1, SubsurfacePocketRevealedV1,
    SubsurfacePublicMaskV1, SubsurfaceRevealedSummaryV1, SubsurfaceRewardTierV1,
    derive_subsurface_discovery_slot, sanitize_json_for_unrevealed_subsurface,
};

/// Read-only builtin recipe quote paired with the site's anti-oracle subsurface mask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubsurfaceMaskedRecipeQuoteV1 {
    pub quote: NativeBuiltinRecipeQuote,
    pub subsurface: SubsurfacePublicMaskV1,
}

impl World {
    /// Execute read-only `builtin_recipe_quote` and attach only the anti-oracle
    /// [`SubsurfacePublicMaskV1`] for the target factory's site.
    pub fn builtin_recipe_quote_subsurface_masked(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<SubsurfaceMaskedRecipeQuoteV1, WorldError> {
        let quote = self.builtin_recipe_quote(agent, factory, recipe, batches)?;
        let subsurface = self
            .state
            .factories
            .get(factory)
            .map(|row| self.state.subsurface_masked_quote_view(&row.site_id))
            .unwrap_or_else(SubsurfacePublicMaskV1::legacy_none);
        Ok(SubsurfaceMaskedRecipeQuoteV1 { quote, subsurface })
    }

    /// Delegate one-shot atomic subsurface pocket reveal to authoritative `WorldState`.
    pub fn try_reveal_subsurface_pocket_at_site(
        &mut self,
        site_id: &str,
        target_factory_id: &str,
        operator_agent_id: &str,
        trigger_kind: SubsurfaceDiscoveryTriggerKindV1,
    ) -> Result<SubsurfaceDiscoveryOutcomeV1, WorldError> {
        self.state
            .try_reveal_subsurface_pocket(
                site_id,
                target_factory_id,
                operator_agent_id,
                trigger_kind,
            )
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: format!("{err:?}"),
            })
    }
}
