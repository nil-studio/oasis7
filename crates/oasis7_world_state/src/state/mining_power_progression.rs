//! Post-first-product mining & power generation progression gating, single-boundary
//! periodic `owner Electricity` settlement, and owner energy-loop read projections.

use super::factory_durability_projection::normalized_factory_durability_ppm;
use super::*;
use crate::world_rules::ordinary_starter::is_active_ordinary_starter_claim;
use oasis7_agent_api::world_action::OrdinaryStarterClaimV1;
use oasis7_agent_api::world_quote::{
    EnergyDomainSeparationContractV1, MATERIAL_FRAGMENT_CARBON_VEIN, MATERIAL_FRAGMENT_COPPER_VEIN,
    MATERIAL_FRAGMENT_IRON_VEIN, MATERIAL_FRAGMENT_SILICATE_VEIN, OwnerEnergyLoopProjectionV1,
    PROGRESSION_FACTORY_KIND_IDS, PowerPlantGenerationProfileV1, ProgressionFacilityCandidateV1,
    RECIPE_MINER_EXTRACT_CARBON_FUEL, RECIPE_MINER_EXTRACT_COPPER_ORE,
    RECIPE_MINER_EXTRACT_IRON_ORE, RECIPE_MINER_EXTRACT_SILICATE_ORE, default_progression_site_id,
    is_miner_factory_spec, is_progression_factory_kind_id, is_progression_factory_spec,
    ordinary_starter_progression_facility_id_for_kind, power_plant_generation_profile_for_spec,
    progression_factory_construction_electricity_cost, progression_factory_spec,
};
use oasis7_agent_api::world_resource::checked_resource_add_v1;
use oasis7_agent_api::{MaterialDefaultPriority, MaterialTransportLossClass};

/// Canonical `FactoryDurabilityChanged.reason` identifying the single periodic
/// M4 power generation settlement boundary.
pub const POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON: &str = "depreciation_tick";

/// Optional fuel debit committed atomically alongside a power plant's periodic
/// `owner Electricity` credit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerPlantFuelDebitV1 {
    pub ledger: MaterialLedgerId,
    pub material_kind: String,
    pub amount: i64,
    pub balance_before: i64,
    pub balance_after: i64,
}

/// Verified periodic `owner Electricity` credit and optional fuel debit for one
/// active power plant on one `depreciation_tick` transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerPlantTickCreditV1 {
    pub factory_id: String,
    pub owner_agent_id: String,
    pub electricity_before: i64,
    pub electricity_credited: i64,
    pub electricity_after: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel_debit: Option<PowerPlantFuelDebitV1>,
}

/// Deterministic outcome of evaluating a power plant at the periodic
/// `FactoryDurabilityChanged` settlement boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PowerPlantTickSettlementOutcome {
    NotPowerPlant,
    SkippedNonSettlementBoundary,
    SkippedReplayOrNonDecrement,
    StalledPaused,
    StalledInsufficientFuel {
        material_kind: String,
        required: i64,
        available: i64,
    },
    StalledOwnerMissing {
        owner_agent_id: String,
    },
    StalledElectricityOverflow {
        owner_agent_id: String,
        electricity_before: i64,
        attempted_credit: i64,
    },
    Credited(PowerPlantTickCreditV1),
}

impl PowerPlantTickCreditV1 {
    /// Finalize the provisional credit after the caller has applied site
    /// attenuation. Only a successful credit carries the planned fuel debit.
    /// Both execution paths must use the latest owner balance at this boundary.
    pub fn settle_spatial_output(
        mut self,
        before: i64,
        output: i64,
    ) -> PowerPlantTickSettlementOutcome {
        match checked_resource_add_v1(ResourceKind::Electricity, before, output) {
            Ok(after) => {
                self.electricity_before = before;
                self.electricity_credited = output;
                self.electricity_after = after;
                PowerPlantTickSettlementOutcome::Credited(self)
            }
            Err(_) => PowerPlantTickSettlementOutcome::StalledElectricityOverflow {
                owner_agent_id: self.owner_agent_id,
                electricity_before: before,
                attempted_credit: output,
            },
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/spatial_power_credit_tests.rs"]
mod spatial_power_credit_tests;

/// Pure single-boundary periodic settlement kernel shared by Hot `WorldState`
/// (`PreparedFactoryLifecycle`) and Paged `TickFrame` execution.
///
/// Guarantees:
/// - Credits **only** `owner Electricity` (`factory.builder_agent_id`) via
///   [`checked_resource_add_v1`], never mutating `Simulator Agent idle battery`,
///   `M1` storage module state, or world/location `Electricity` pools.
/// - Requires `reason == "depreciation_tick"` and a strict first-time durability
///   decrement (`current_durability_ppm == event_previous_durability_ppm` and
///   `event_next_durability_ppm < current_durability_ppm` with `current > 0`),
///   preventing double-credit on `FactoryBuilt` activation, snapshot restore, or
///   duplicate journal replay.
/// - Stalls cleanly (`0` fuel consumed, `0` electricity credited) when paused,
///   depleted (`durability_ppm == 0`), fuel-starved, or on `i64` addition overflow.
pub fn plan_power_plant_periodic_settlement_from_parts(
    factory: &FactoryState,
    current_factory_durability_ppm: i64,
    event_previous_durability_ppm: i64,
    event_next_durability_ppm: i64,
    reason: &str,
    current_owner_electricity: Option<i64>,
    current_fuel_available: i64,
) -> PowerPlantTickSettlementOutcome {
    let Some(profile) = power_plant_generation_profile_for_spec(&factory.spec) else {
        return PowerPlantTickSettlementOutcome::NotPowerPlant;
    };
    if reason != POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON {
        return PowerPlantTickSettlementOutcome::SkippedNonSettlementBoundary;
    }
    let current = normalized_factory_durability_ppm(current_factory_durability_ppm);
    let previous = normalized_factory_durability_ppm(event_previous_durability_ppm);
    let next = normalized_factory_durability_ppm(event_next_durability_ppm);
    if current <= 0 || current != previous || next >= previous {
        return PowerPlantTickSettlementOutcome::SkippedReplayOrNonDecrement;
    }
    if factory.production.status == FactoryProductionStatus::Paused {
        return PowerPlantTickSettlementOutcome::StalledPaused;
    }
    if profile.gross_output_per_tick <= 0 {
        return PowerPlantTickSettlementOutcome::SkippedNonSettlementBoundary;
    }
    let fuel_debit = if let Some(fuel) = &profile.fuel_input_per_tick {
        if fuel.amount <= 0 || current_fuel_available < fuel.amount {
            return PowerPlantTickSettlementOutcome::StalledInsufficientFuel {
                material_kind: fuel.kind.clone(),
                required: fuel.amount.max(0),
                available: current_fuel_available,
            };
        }
        let Some(balance_after) = current_fuel_available.checked_sub(fuel.amount) else {
            return PowerPlantTickSettlementOutcome::StalledInsufficientFuel {
                material_kind: fuel.kind.clone(),
                required: fuel.amount,
                available: current_fuel_available,
            };
        };
        Some(PowerPlantFuelDebitV1 {
            ledger: factory.input_ledger.clone(),
            material_kind: fuel.kind.clone(),
            amount: fuel.amount,
            balance_before: current_fuel_available,
            balance_after,
        })
    } else {
        None
    };

    let Some(electricity_before) = current_owner_electricity else {
        return PowerPlantTickSettlementOutcome::StalledOwnerMissing {
            owner_agent_id: factory.builder_agent_id.clone(),
        };
    };
    let Ok(electricity_after) = checked_resource_add_v1(
        ResourceKind::Electricity,
        electricity_before,
        profile.gross_output_per_tick,
    ) else {
        return PowerPlantTickSettlementOutcome::StalledElectricityOverflow {
            owner_agent_id: factory.builder_agent_id.clone(),
            electricity_before,
            attempted_credit: profile.gross_output_per_tick,
        };
    };

    PowerPlantTickSettlementOutcome::Credited(PowerPlantTickCreditV1 {
        factory_id: factory.factory_id.clone(),
        owner_agent_id: factory.builder_agent_id.clone(),
        electricity_before,
        electricity_credited: profile.gross_output_per_tick,
        electricity_after,
        fuel_debit,
    })
}

/// Canonical default [`FactoryProfileV1`] entries for post-first-product mining
/// and power generation progression facilities.
pub fn default_progression_factory_profiles() -> Vec<FactoryProfileV1> {
    PROGRESSION_FACTORY_KIND_IDS
        .iter()
        .filter_map(|kind| progression_factory_spec(kind, kind))
        .map(|spec| FactoryProfileV1 {
            factory_id: spec.factory_id,
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags,
        })
        .collect()
}

/// Canonical default [`FactoryConstructionPowerProfileV1`] entries for post-first-product
/// mining and power generation progression facilities.
pub fn default_progression_construction_power_profiles() -> Vec<FactoryConstructionPowerProfileV1> {
    PROGRESSION_FACTORY_KIND_IDS
        .iter()
        .filter_map(|kind| {
            let electricity_amount = progression_factory_construction_electricity_cost(kind)?;
            Some(FactoryConstructionPowerProfileV1 {
                factory_id: (*kind).to_string(),
                factory_kind: (*kind).to_string(),
                source_module_id: None,
                electricity_amount,
                mode: FactoryConstructionPowerMode::StartOnlySink,
                authority_revision: 1,
                active: true,
            })
        })
        .collect()
}

/// Canonical default [`MaterialProfileV1`] entries for finite site-fragment vein deposits.
pub fn default_progression_vein_material_profiles() -> Vec<MaterialProfileV1> {
    [
        MATERIAL_FRAGMENT_IRON_VEIN,
        MATERIAL_FRAGMENT_COPPER_VEIN,
        MATERIAL_FRAGMENT_CARBON_VEIN,
        MATERIAL_FRAGMENT_SILICATE_VEIN,
    ]
    .into_iter()
    .map(|kind| MaterialProfileV1 {
        kind: kind.to_string(),
        tier: 1,
        category: "deposit".to_string(),
        stack_limit: 2_000,
        transport_loss_class: MaterialTransportLossClass::High,
        decay_bps_per_tick: 0,
        default_priority: MaterialDefaultPriority::Standard,
    })
    .collect()
}

/// Canonical default [`RecipeProfileV1`] entries for `Miner MK1` extraction recipes.
pub fn default_progression_mining_recipe_profiles() -> Vec<RecipeProfileV1> {
    vec![
        RecipeProfileV1 {
            substitution_rules: Vec::new(),
            recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.to_string(),
            bottleneck_tags: vec![MATERIAL_FRAGMENT_IRON_VEIN.to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: vec!["miner".to_string()],
        },
        RecipeProfileV1 {
            substitution_rules: Vec::new(),
            recipe_id: RECIPE_MINER_EXTRACT_COPPER_ORE.to_string(),
            bottleneck_tags: vec![MATERIAL_FRAGMENT_COPPER_VEIN.to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: vec!["miner".to_string()],
        },
        RecipeProfileV1 {
            substitution_rules: Vec::new(),
            recipe_id: RECIPE_MINER_EXTRACT_CARBON_FUEL.to_string(),
            bottleneck_tags: vec![MATERIAL_FRAGMENT_CARBON_VEIN.to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: vec!["miner".to_string()],
        },
        RecipeProfileV1 {
            substitution_rules: Vec::new(),
            recipe_id: RECIPE_MINER_EXTRACT_SILICATE_ORE.to_string(),
            bottleneck_tags: vec![MATERIAL_FRAGMENT_SILICATE_VEIN.to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: vec!["miner".to_string()],
        },
    ]
}

fn ledger_balance_for_state(state: &WorldState, ledger: &MaterialLedgerId, kind: &str) -> i64 {
    let row = if ledger == &MaterialLedgerId::World {
        state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .filter(|balances| !balances.is_empty())
            .or(Some(&state.materials))
    } else {
        state.material_ledgers.get(ledger)
    };
    row.and_then(|balances| balances.get(kind))
        .copied()
        .unwrap_or(0)
}

fn ledger_width(ledger: &MaterialLedgerId) -> usize {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    }
}

fn charge_lookup<E>(
    count: usize,
    key_width: usize,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), E> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let visits = height * 12;
    work(
        visits,
        visits.saturating_mul((key_width as u64).saturating_add(1)),
    )
}

fn positive_iron_produce<E>(
    produce: &[MaterialStack],
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    for stack in produce {
        work(1, (stack.kind.len() as u64).max(10))?;
        if stack.kind == "iron_ingot" && stack.amount > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn candidate_authority_blocker(
    state: &WorldState,
    owner_agent_id: &str,
    factory_kind: &str,
    spec: &FactoryModuleSpec,
    site_id: &str,
    now: WorldTime,
) -> Option<String> {
    if !state.agents.contains_key(owner_agent_id) {
        return Some(format!("builder agent unknown: {owner_agent_id}"));
    }
    if state.retired_factory_ids.contains(factory_kind) {
        return Some(format!("factory identity is retired: {factory_kind}"));
    }
    let Some(profile) = state.factory_profiles.get(factory_kind) else {
        return Some(format!("factory profile not registered: {factory_kind}"));
    };
    if let Err(reason) = canonical_factory_profile_matches_spec(profile, spec) {
        return Some(reason);
    }
    let Some(power_profile) = state.factory_construction_power_profiles.get(factory_kind) else {
        return Some(format!(
            "factory construction power profile not registered: {factory_kind}"
        ));
    };
    if power_profile.factory_id != factory_kind
        || !power_profile.active
        || power_profile.authority_revision == 0
        || power_profile.electricity_amount < 0
    {
        return Some(format!(
            "factory construction power profile not active: {factory_kind}"
        ));
    }
    let Some(site) = state.factory_site_authorities.get(site_id) else {
        return Some(format!("site authority unavailable: {site_id}"));
    };
    if site.site_id != site_id
        || !site.active
        || !site.chunk_ready
        || site.authority_revision == 0
        || site.location_id.trim().is_empty()
    {
        return Some(format!("site authority inactive_or_stale: {site_id}"));
    }
    let authorized = site.owner_agent_id == owner_agent_id
        || site
            .authorized_agent_ids
            .iter()
            .any(|id| id == owner_agent_id);
    if !authorized {
        return Some(format!(
            "builder {owner_agent_id} is not authorized for site {site_id}"
        ));
    }
    let location_id = site.location_id.as_str();
    let Some(anchor) = state.location_anchors.get(location_id) else {
        return Some(format!("location anchor unavailable: {location_id}"));
    };
    if anchor.location_id != location_id
        || !anchor.active
        || anchor.authority_revision == 0
        || anchor.effective_at > now
    {
        return Some(format!(
            "location anchor inactive_or_not_effective: {location_id}"
        ));
    }
    let Some(agent_loc) = state.agent_location_authorities.get(owner_agent_id) else {
        return Some(format!(
            "builder location authority unavailable: {owner_agent_id}"
        ));
    };
    if agent_loc.agent_id != owner_agent_id
        || !agent_loc.active
        || agent_loc.authority_revision == 0
        || agent_loc.location_id != location_id
        || agent_loc.effective_at > now
    {
        return Some(format!(
            "builder location authority inactive_or_mismatched: agent={owner_agent_id} site_location={location_id}"
        ));
    }
    None
}

impl WorldState {
    /// Returns `true` when the world has the starter Smelter -> Assembler profile chain
    /// configured, activating post-first-product progression gating for canonical
    /// progression facilities (`factory.miner.mk1`, `factory.power.*`).
    pub fn has_starter_industrial_chain_configured(&self) -> bool {
        self.factory_profiles
            .contains_key(STARTER_SMELTER_FACTORY_ID)
            && self
                .factory_profiles
                .contains_key(STARTER_ASSEMBLER_FACTORY_ID)
    }

    /// Evaluates canonical starter first-product (`iron_ingot` on `factory.smelter.mk1`)
    /// settlement evidence directly, independent of `factory.assembler.mk1` build readiness.
    pub fn starter_first_product_settled_with_work<E>(
        &self,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<bool, E> {
        work(1, 64)?;
        let milestone_matches = self
            .industry_progress
            .starter_industrial_milestone
            .as_ref()
            .is_some_and(|milestone| {
                milestone.profile_id == STARTER_INDUSTRIAL_PROFILE_ID
                    && milestone.profile_revision == STARTER_INDUSTRIAL_PROFILE_REVISION
                    && milestone.factory_id == STARTER_SMELTER_FACTORY_ID
                    && milestone.recipe_id == STARTER_SMELTER_RECIPE_ID
            });
        if milestone_matches {
            return Ok(true);
        }

        charge_lookup(self.factories.len(), STARTER_SMELTER_FACTORY_ID.len(), work)?;
        let Some(smelter_factory) = self.factories.get(STARTER_SMELTER_FACTORY_ID) else {
            return Ok(false);
        };
        let smelter_output_ledger = &smelter_factory.output_ledger;
        for receipt in self.recipe_completion_receipts.values() {
            work(
                1,
                57_u64.saturating_add(ledger_width(&receipt.output_ledger) as u64),
            )?;
            if receipt.factory_id == STARTER_SMELTER_FACTORY_ID
                && receipt.recipe_id == STARTER_SMELTER_RECIPE_ID
                && &receipt.output_ledger == smelter_output_ledger
                && receipt.accepted_batches > 0
                && positive_iron_produce(&receipt.produce, work)?
            {
                return Ok(true);
            }
        }
        let production = &smelter_factory.production;
        if production.last_completed_recipe_id.as_deref() == Some(STARTER_SMELTER_RECIPE_ID)
            && production.completed_jobs > 0
            && let Some(snapshot) = &production.last_completed_canonical_snapshot
        {
            work(
                1,
                32_u64.saturating_add(ledger_width(&snapshot.output_ledger) as u64),
            )?;
            if snapshot.recipe_id == STARTER_SMELTER_RECIPE_ID
                && &snapshot.output_ledger == smelter_output_ledger
                && positive_iron_produce(&snapshot.produce, work)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Non-metered wrapper around [`Self::starter_first_product_settled_with_work`].
    pub fn starter_first_product_settled(&self) -> bool {
        match self.starter_first_product_settled_with_work(&mut |_, _| {
            Ok::<_, std::convert::Infallible>(())
        }) {
            Ok(settled) => settled,
            Err(never) => match never {},
        }
    }

    /// Evaluates whether building `factory_id` is blocked by the post-first-product
    /// starter milestone prerequisite.
    ///
    /// - Non-progression facilities (`factory.smelter.mk1`, `factory.assembler.mk1`, or
    ///   custom non-progression IDs) are never blocked here (preserving the 0–10 minute
    ///   first-product path untouched).
    /// - Isolated unit-test worlds that do not configure the starter Smelter -> Assembler
    ///   profile chain return `Ok(None)` so standalone WASM/delegation tests remain valid.
    /// - Evaluates first-product settlement independently of `factory.assembler.mk1`
    ///   profile readiness so disabling Assembler later never re-locks mining or power.
    pub fn progression_factory_build_blocker_with_chain_and_work<E>(
        &self,
        factory_id: &str,
        has_starter_chain: bool,
        _now: WorldTime,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<String>, E> {
        work(1, factory_id.len() as u64)?;
        if !is_progression_factory_kind_id(factory_id) {
            return Ok(None);
        }
        work(2, 32)?;
        if !has_starter_chain {
            return Ok(None);
        }
        if !self.starter_first_product_settled_with_work(work)? {
            work(1, STARTER_FEASIBILITY_SCRATCH_V1 as u64)?;
            return Ok(Some(format!(
                "post-first-product progression facility {factory_id} requires {STARTER_INDUSTRIAL_COMPLETION_BOUNDARY} ({STARTER_SMELTER_RECIPE_ID} on {STARTER_SMELTER_FACTORY_ID}) before unlocking mining and power generation"
            )));
        }
        Ok(None)
    }

    pub fn progression_factory_build_blocker_with_work<E>(
        &self,
        factory_id: &str,
        now: WorldTime,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<String>, E> {
        self.progression_factory_build_blocker_with_chain_and_work(
            factory_id,
            self.has_starter_industrial_chain_configured(),
            now,
            work,
        )
    }

    /// Non-metered wrapper around [`Self::progression_factory_build_blocker_with_work`].
    pub fn progression_factory_build_blocker(&self, factory_id: &str) -> Option<String> {
        match self.progression_factory_build_blocker_with_work(
            factory_id,
            self.time,
            &mut |_, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    /// Returns `true` when the world has an ordinary-starter multiplayer frontier
    /// offer configured (`world_rules.ordinary_starter.offers` non-empty).
    pub fn has_ordinary_starter_frontier_configured(&self) -> bool {
        self.world_rules
            .as_ref()
            .is_some_and(|rules| !rules.ordinary_starter.offers.is_empty())
    }

    /// Returns the active (unreclaimed) ordinary-starter claim owned by `agent_id`, if any.
    pub fn active_ordinary_starter_claim_for_agent(
        &self,
        agent_id: &str,
    ) -> Option<&OrdinaryStarterClaimV1> {
        let rules = self.world_rules.as_ref()?;
        rules
            .ordinary_starter
            .claims
            .values()
            .find(|claim| claim.agent_id == agent_id && is_active_ordinary_starter_claim(claim))
    }

    /// Evaluates starter first-product (`iron_ingot`) settlement for `builder_agent_id`.
    ///
    /// - On ordinary-starter frontier worlds, inspects strictly `builder_agent_id`'s own
    ///   active claim (never leaking another player's `first_production` or legacy
    ///   singleton `factory.smelter.mk1` evidence).
    /// - On legacy non-frontier worlds, delegates to [`Self::starter_first_product_settled_with_work`].
    pub fn starter_first_product_settled_for_builder_with_work<E>(
        &self,
        builder_agent_id: &str,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<bool, E> {
        if self.has_ordinary_starter_frontier_configured() {
            work(1, 64_u64.saturating_add(builder_agent_id.len() as u64))?;
            let Some(rules) = self.world_rules.as_ref() else {
                return Ok(false);
            };
            let mut active_claim = None;
            for claim in rules.ordinary_starter.claims.values() {
                work(1, (claim.agent_id.len() as u64).saturating_add(32))?;
                if claim.agent_id == builder_agent_id && is_active_ordinary_starter_claim(claim) {
                    active_claim = Some(claim);
                    break;
                }
            }
            let Some(claim) = active_claim else {
                return Ok(false);
            };
            if claim.first_production.is_some() {
                return Ok(true);
            }

            charge_lookup(self.factories.len(), claim.factory_id.len(), work)?;
            let Some(smelter_factory) = self.factories.get(claim.factory_id.as_str()) else {
                return Ok(false);
            };
            let smelter_output_ledger = &smelter_factory.output_ledger;
            for receipt in self.recipe_completion_receipts.values() {
                work(
                    1,
                    57_u64.saturating_add(ledger_width(&receipt.output_ledger) as u64),
                )?;
                if receipt.factory_id == claim.factory_id
                    && receipt.recipe_id == claim.recipe_id
                    && &receipt.output_ledger == smelter_output_ledger
                    && receipt.accepted_batches > 0
                    && positive_iron_produce(&receipt.produce, work)?
                {
                    return Ok(true);
                }
            }
            let production = &smelter_factory.production;
            if production.last_completed_recipe_id.as_deref() == Some(claim.recipe_id.as_str())
                && production.completed_jobs > 0
                && let Some(snapshot) = &production.last_completed_canonical_snapshot
            {
                work(
                    1,
                    32_u64.saturating_add(ledger_width(&snapshot.output_ledger) as u64),
                )?;
                if snapshot.recipe_id == claim.recipe_id
                    && &snapshot.output_ledger == smelter_output_ledger
                    && positive_iron_produce(&snapshot.produce, work)?
                {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        self.starter_first_product_settled_with_work(work)
    }

    /// Non-metered wrapper around [`Self::starter_first_product_settled_for_builder_with_work`].
    pub fn starter_first_product_settled_for_builder(&self, builder_agent_id: &str) -> bool {
        match self
            .starter_first_product_settled_for_builder_with_work(builder_agent_id, &mut |_, _| {
                Ok::<_, std::convert::Infallible>(())
            }) {
            Ok(settled) => settled,
            Err(never) => match never {},
        }
    }

    /// Evaluates whether `builder_agent_id` is blocked from building `spec` by the
    /// post-first-product starter milestone prerequisite, enforcing per-builder parcel
    /// isolation on ordinary-starter frontier worlds while preserving legacy behavior
    /// on non-frontier worlds.
    pub fn progression_factory_build_blocker_for_builder_with_chain_and_work<E>(
        &self,
        builder_agent_id: &str,
        spec: &FactoryModuleSpec,
        has_starter_chain: bool,
        now: WorldTime,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<String>, E> {
        work(
            1,
            (spec.factory_id.len() as u64).saturating_add(builder_agent_id.len() as u64),
        )?;
        if !is_progression_factory_spec(spec) {
            return Ok(None);
        }
        if self.has_ordinary_starter_frontier_configured() {
            if !self.starter_first_product_settled_for_builder_with_work(builder_agent_id, work)? {
                work(1, STARTER_FEASIBILITY_SCRATCH_V1 as u64)?;
                return Ok(Some(format!(
                    "post-first-product progression facility {} requires builder {} to settle starter Smelter first iron_ingot production before unlocking mining and power generation",
                    spec.factory_id, builder_agent_id
                )));
            }
            return Ok(None);
        }
        self.progression_factory_build_blocker_with_chain_and_work(
            &spec.factory_id,
            has_starter_chain,
            now,
            work,
        )
    }

    /// Non-metered wrapper around [`Self::progression_factory_build_blocker_for_builder_with_chain_and_work`].
    pub fn progression_factory_build_blocker_for_builder(
        &self,
        builder_agent_id: &str,
        spec: &FactoryModuleSpec,
    ) -> Option<String> {
        match self.progression_factory_build_blocker_for_builder_with_chain_and_work(
            builder_agent_id,
            spec,
            self.has_starter_industrial_chain_configured(),
            self.time,
            &mut |_, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    /// Evaluates periodic `owner Electricity` settlement for `factory_id` against live
    /// [`WorldState`] balances on a `FactoryDurabilityChanged` event.
    pub fn plan_power_plant_periodic_settlement(
        &self,
        factory_id: &str,
        previous_durability_ppm: i64,
        durability_ppm: i64,
        reason: &str,
    ) -> PowerPlantTickSettlementOutcome {
        let Some(factory) = self.factories.get(factory_id) else {
            return PowerPlantTickSettlementOutcome::NotPowerPlant;
        };
        let current_owner_electricity = self
            .agents
            .get(factory.builder_agent_id.as_str())
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity));
        let current_fuel_available = power_plant_generation_profile_for_spec(&factory.spec)
            .and_then(|profile| profile.fuel_input_per_tick)
            .map_or(0, |fuel| {
                ledger_balance_for_state(self, &factory.input_ledger, fuel.kind.as_str())
            });
        plan_power_plant_periodic_settlement_from_parts(
            factory,
            factory.durability_ppm,
            previous_durability_ppm,
            durability_ppm,
            reason,
            current_owner_electricity,
            current_fuel_available,
        )
    }

    /// Applies a planned [`PowerPlantTickSettlementOutcome::Credited`] directly to a
    /// mutable [`WorldState`] (used by standalone state tests and snapshot replay checks).
    pub fn apply_power_plant_periodic_settlement_for_test(
        &mut self,
        factory_id: &str,
        previous_durability_ppm: i64,
        durability_ppm: i64,
        reason: &str,
    ) -> Result<PowerPlantTickSettlementOutcome, WorldError> {
        let outcome = self.plan_power_plant_periodic_settlement(
            factory_id,
            previous_durability_ppm,
            durability_ppm,
            reason,
        );
        if let Some(factory) = self.factories.get_mut(factory_id) {
            factory.durability_ppm = normalized_factory_durability_ppm(durability_ppm);
        }
        if let PowerPlantTickSettlementOutcome::Credited(credit) = &outcome {
            if let Some(debit) = &credit.fuel_debit {
                let balances = self
                    .material_ledgers
                    .entry(debit.ledger.clone())
                    .or_default();
                if debit.balance_after == 0 {
                    balances.remove(debit.material_kind.as_str());
                } else {
                    balances.insert(debit.material_kind.clone(), debit.balance_after);
                }
                if debit.ledger == MaterialLedgerId::World {
                    self.materials = balances.clone();
                }
            }
            let agent = self
                .agents
                .get_mut(credit.owner_agent_id.as_str())
                .ok_or_else(|| WorldError::AgentNotFound {
                    agent_id: credit.owner_agent_id.clone(),
                })?;
            agent
                .state
                .resources
                .set(ResourceKind::Electricity, credit.electricity_after)
                .map_err(|err| WorldError::ResourceBalanceInvalid {
                    reason: format!("power plant electricity credit invalid: {err:?}"),
                })?;
        }
        Ok(outcome)
    }

    /// Projects the owner-scoped `Electricity` regeneration loop, progression candidates,
    /// and 3-domain energy separation contract from world-owned authority facts.
    pub fn owner_energy_loop_projection(
        &self,
        owner_agent_id: &str,
    ) -> OwnerEnergyLoopProjectionV1 {
        let first_product_settled = if self.has_ordinary_starter_frontier_configured() {
            self.starter_first_product_settled_for_builder(owner_agent_id)
        } else {
            !self.has_starter_industrial_chain_configured() || self.starter_first_product_settled()
        };
        let active_claim = self.active_ordinary_starter_claim_for_agent(owner_agent_id);
        let owner_electricity_balance = self.agents.get(owner_agent_id).map_or(0, |cell| {
            cell.state.resources.get(ResourceKind::Electricity)
        });

        let mut active_power_plant_count = 0_u32;
        let mut stalled_power_plant_count = 0_u32;
        let mut active_miner_count = 0_u32;
        let mut gross_generation_per_tick = 0_i64;

        for factory in self.factories.values() {
            if factory.builder_agent_id != owner_agent_id {
                continue;
            }
            let operational = normalized_factory_durability_ppm(factory.durability_ppm) > 0
                && factory.production.status != FactoryProductionStatus::Paused;
            if is_miner_factory_spec(&factory.spec) && operational {
                active_miner_count = active_miner_count.saturating_add(1);
            }
            if let Some(profile) = power_plant_generation_profile_for_spec(&factory.spec) {
                let fueled = profile.fuel_input_per_tick.as_ref().is_none_or(|fuel| {
                    ledger_balance_for_state(self, &factory.input_ledger, fuel.kind.as_str())
                        >= fuel.amount
                });
                if operational && fueled {
                    active_power_plant_count = active_power_plant_count.saturating_add(1);
                    let (s, g) = (factory.site_id.as_str(), profile.gross_output_per_tick);
                    let eff = self.effective_power_output_with_spatial_crises(s, g, self.time);
                    gross_generation_per_tick = gross_generation_per_tick.saturating_add(eff);
                } else {
                    stalled_power_plant_count = stalled_power_plant_count.saturating_add(1);
                }
            }
        }

        let mut active_recipe_power_demand_per_tick = 0_i64;
        for job in self.pending_recipe_jobs.values() {
            let payer = job
                .power_owner_agent_id
                .as_deref()
                .unwrap_or(job.requester_agent_id.as_str());
            if payer != owner_agent_id {
                continue;
            }
            let duration = i64::from(job.duration_ticks.max(1));
            let power = job.power_required.max(0);
            let per_tick = power
                .saturating_add(duration.saturating_sub(1))
                .checked_div(duration)
                .unwrap_or(0);
            active_recipe_power_demand_per_tick =
                active_recipe_power_demand_per_tick.saturating_add(per_tick);
        }

        let net_electricity_per_tick =
            gross_generation_per_tick.saturating_sub(active_recipe_power_demand_per_tick);
        let positive_net_self_sustaining =
            active_power_plant_count > 0 && active_miner_count > 0 && net_electricity_per_tick > 0;

        let owner_ledger = MaterialLedgerId::agent(owner_agent_id);
        let candidates = PROGRESSION_FACTORY_KIND_IDS
            .iter()
            .filter_map(|&kind| {
                let (candidate_factory_id, candidate_site_id) = if let Some(claim) = active_claim {
                    (
                        ordinary_starter_progression_facility_id_for_kind(&claim.slot_id, kind)
                            .unwrap_or_else(|| kind.to_string()),
                        claim.site_id.clone(),
                    )
                } else {
                    (
                        kind.to_string(),
                        default_progression_site_id(kind)?.to_string(),
                    )
                };
                let spec = progression_factory_spec(kind, candidate_factory_id.as_str())?;
                let construction_electricity_cost = self
                    .factory_construction_power_profiles
                    .get(candidate_factory_id.as_str())
                    .map(|profile| profile.electricity_amount)
                    .or_else(|| progression_factory_construction_electricity_cost(kind))
                    .unwrap_or(0);
                let generation_profile: Option<PowerPlantGenerationProfileV1> =
                    power_plant_generation_profile_for_spec(&spec);
                let built = self.factories.contains_key(candidate_factory_id.as_str());
                let in_flight = self
                    .pending_factory_builds
                    .values()
                    .any(|job| job.spec.factory_id == candidate_factory_id);
                let prerequisite_blocker =
                    self.progression_factory_build_blocker_for_builder(owner_agent_id, &spec);
                let unlocked = prerequisite_blocker.is_none();

                let blocker = if built || in_flight {
                    None
                } else if let Some(reason) = prerequisite_blocker {
                    Some(reason)
                } else if let Some(authority_reason) = candidate_authority_blocker(
                    self,
                    owner_agent_id,
                    candidate_factory_id.as_str(),
                    &spec,
                    candidate_site_id.as_str(),
                    self.time,
                ) {
                    Some(authority_reason)
                } else if owner_electricity_balance < construction_electricity_cost {
                    Some(format!(
                        "insufficient owner Electricity: required={construction_electricity_cost} available={owner_electricity_balance}"
                    ))
                } else {
                    spec.build_cost.iter().find_map(|stack| {
                        let available =
                            ledger_balance_for_state(self, &owner_ledger, stack.kind.as_str());
                        (available < stack.amount).then(|| {
                            format!(
                                "insufficient {} on agent({owner_agent_id}): required={} available={available}",
                                stack.kind, stack.amount
                            )
                        })
                    })
                };

                Some(ProgressionFacilityCandidateV1 {
                    factory_kind: kind.to_string(),
                    default_factory_id: candidate_factory_id,
                    default_site_id: candidate_site_id,
                    display_name: spec.display_name,
                    unlocked,
                    built,
                    in_flight,
                    construction_electricity_cost,
                    build_cost: spec.build_cost,
                    generation_profile,
                    blocker,
                })
            })
            .collect();

        OwnerEnergyLoopProjectionV1 {
            owner_agent_id: owner_agent_id.to_string(),
            first_product_settled,
            owner_electricity_balance,
            active_power_plant_count,
            stalled_power_plant_count,
            active_miner_count,
            gross_generation_per_tick,
            active_recipe_power_demand_per_tick,
            net_electricity_per_tick,
            positive_net_self_sustaining,
            domain_separation: EnergyDomainSeparationContractV1::default(),
            candidates,
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "mining_power_progression_tests.rs"]
mod tests;
