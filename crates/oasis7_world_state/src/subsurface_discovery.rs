//! Deterministic subsurface discovery slots, anti-oracle public masking,
//! and one-shot atomic CAS reveal with `FactoryOutputBufferHeldV1` conservation.
//!
//! Dark-staged (`#10617` PR 1/2): stored under [`M4_SUBSURFACE_DISCOVERY_STATE_KEY`]
//! inside `WorldState::module_states` only when explicitly activated, keeping all
//! legacy snapshots and replay fixtures 100% byte- and hash-identical.

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::spatial_beacon::FragmentMaterialKind;
use oasis7_agent_api::world_action::is_industrial_byproduct_kind;
use oasis7_wasm_abi::MaterialStack;
use serde::{Deserialize, Serialize};

use crate::error::WorldError;
use crate::state::WorldState;
use crate::types::{ActionId, MaterialLedgerId};

/// `WorldState::module_states` key storing [`SubsurfaceDiscoveryRegistryV1`].
pub const M4_SUBSURFACE_DISCOVERY_STATE_KEY: &str = "m4.subsurface_discovery.v1";

/// Hidden fields that must never appear in unrevealed public masks or quote views.
pub const SUBSURFACE_HIDDEN_ORACLE_FIELDS: &[&str] = &[
    "reward_tier",
    "bonus_stacks",
    "bonus_kind",
    "bonus_qty",
    "reveal_mining_cycles_threshold",
    "reveal_threshold_batches",
];

/// Rule-version gate controlling whether deterministic subsurface discovery is active.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SubsurfaceDiscoveryRuleVersionV1 {
    /// Default disabled mode preserving legacy snapshot and replay hashes verbatim.
    #[default]
    LegacyDisabled,
    /// Deterministic seeded subsurface discovery under an explicit manifest version.
    DeterministicSubsurfaceV1 { rule_manifest_version: u32 },
}

impl SubsurfaceDiscoveryRuleVersionV1 {
    /// Return the active `rule_manifest_version` when subsurface discovery is enabled.
    #[must_use]
    pub const fn active_manifest_version(self) -> Option<u32> {
        match self {
            Self::LegacyDisabled => None,
            Self::DeterministicSubsurfaceV1 {
                rule_manifest_version,
            } => Some(rule_manifest_version),
        }
    }
}

/// Authoritative hidden reward tier for a subsurface pocket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsurfaceRewardTierV1 {
    /// Empty decoy geological layer with zero bonus stacks.
    DecoyEmpty,
    /// Rich ore pocket matched to the hosting asteroid fragment material.
    RichOrePocket,
    /// Salvageable component cache yielding manufactured parts.
    AncientSalvageCache,
}

/// Authoritative trigger that unlocked a subsurface discovery slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsurfaceDiscoveryTriggerKindV1 {
    /// Deep survey performed using an active mounted `SensorPack`.
    SensorPackSurvey,
    /// Cumulative settled `m4_factory_miner_mk1` mining cycles reached threshold.
    CumulativeMiningThreshold,
}

/// Authoritative internal subsurface discovery record for a site.
///
/// Must NEVER be serialized directly to unrevealed public observations or quotes;
/// always project via [`SubsurfaceDiscoverySlotV1::to_public_mask`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsurfaceDiscoverySlotV1 {
    pub site_id: String,
    pub rule_manifest_version: u32,
    pub reward_tier: SubsurfaceRewardTierV1,
    pub bonus_stacks: Vec<MaterialStack>,
    pub reveal_mining_cycles_threshold: u32,
    pub settled_mining_cycles: u32,
    pub revealed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed_at_tick: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed_trigger: Option<SubsurfaceDiscoveryTriggerKindV1>,
}

impl SubsurfaceDiscoverySlotV1 {
    /// Project this slot into the anti-oracle public mask.
    ///
    /// When `self.revealed == false`, emits only `unrevealed_subsurface_layer: true`
    /// with `revealed_discovery: None`, guaranteeing zero leakage of `reward_tier`,
    /// `bonus_stacks`, or `reveal_mining_cycles_threshold`.
    #[must_use]
    pub fn to_public_mask(&self) -> SubsurfacePublicMaskV1 {
        if !self.revealed {
            return SubsurfacePublicMaskV1 {
                unrevealed_subsurface_layer: true,
                revealed_discovery: None,
            };
        }
        SubsurfacePublicMaskV1 {
            unrevealed_subsurface_layer: false,
            revealed_discovery: Some(SubsurfaceRevealedSummaryV1 {
                site_id: self.site_id.clone(),
                reward_tier: self.reward_tier,
                bonus_stacks: self.bonus_stacks.clone(),
                trigger_kind: self
                    .revealed_trigger
                    .unwrap_or(SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold),
                revealed_at_tick: self.revealed_at_tick.unwrap_or(0),
            }),
        }
    }
}

/// Public summary exposed ONLY after `revealed == true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsurfaceRevealedSummaryV1 {
    pub site_id: String,
    pub reward_tier: SubsurfaceRewardTierV1,
    pub bonus_stacks: Vec<MaterialStack>,
    pub trigger_kind: SubsurfaceDiscoveryTriggerKindV1,
    pub revealed_at_tick: u64,
}

/// Anti-oracle masked observation/quote projection for a site's subsurface layer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsurfacePublicMaskV1 {
    pub unrevealed_subsurface_layer: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revealed_discovery: Option<SubsurfaceRevealedSummaryV1>,
}

impl SubsurfacePublicMaskV1 {
    /// Legacy/disabled mask with no subsurface layer present.
    #[must_use]
    pub const fn legacy_none() -> Self {
        Self {
            unrevealed_subsurface_layer: false,
            revealed_discovery: None,
        }
    }
}

/// Deterministic settlement receipt emitted when a subsurface pocket is revealed once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsurfacePocketRevealedV1 {
    pub site_id: String,
    pub target_factory_id: String,
    pub output_ledger: MaterialLedgerId,
    pub reward_tier: SubsurfaceRewardTierV1,
    pub trigger_kind: SubsurfaceDiscoveryTriggerKindV1,
    pub delivered_to_container: Vec<MaterialStack>,
    pub held_in_output_buffer: Vec<MaterialStack>,
    pub settled_at_tick: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffer_job_id: Option<ActionId>,
}

/// Outcome returned by [`WorldState::try_reveal_subsurface_pocket`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SubsurfaceDiscoveryOutcomeV1 {
    Revealed(SubsurfacePocketRevealedV1),
    AlreadyRevealed {
        site_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revealed_at_tick: Option<u64>,
    },
    ThresholdNotMet {
        site_id: String,
        settled_mining_cycles: u32,
        reveal_mining_cycles_threshold: u32,
    },
    NotConfigured {
        site_id: String,
    },
}

/// Persisted registry stored inside `WorldState::module_states` when activated.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubsurfaceDiscoveryRegistryV1 {
    #[serde(default)]
    pub rule_version: SubsurfaceDiscoveryRuleVersionV1,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: BTreeMap<String, SubsurfaceDiscoverySlotV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reveal_receipts: BTreeMap<String, SubsurfacePocketRevealedV1>,
}

impl SubsurfaceDiscoveryRegistryV1 {
    #[must_use]
    pub fn is_empty_legacy(&self) -> bool {
        self.rule_version == SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled
            && self.slots.is_empty()
            && self.reveal_receipts.is_empty()
    }

    #[must_use]
    pub fn encode_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("SubsurfaceDiscoveryRegistryV1 serialization is infallible")
    }

    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes)
            .map_err(|err| format!("failed to decode SubsurfaceDiscoveryRegistryV1: {err}"))
    }
}

fn fragment_material_tag(material: FragmentMaterialKind) -> u8 {
    match material {
        FragmentMaterialKind::Metal => 1,
        FragmentMaterialKind::Silicate => 2,
        FragmentMaterialKind::Ice => 3,
        FragmentMaterialKind::Carbon => 4,
        FragmentMaterialKind::Composite => 5,
    }
}

fn deterministic_buffer_job_id(
    site_id: &str,
    target_factory_id: &str,
    rule_manifest_version: u32,
) -> ActionId {
    let mut hash = blake3::Hasher::new();
    hash.update(b"oasis7.m4.subsurface_discovery.buffer_job_id.v1:");
    hash.update(&rule_manifest_version.to_le_bytes());
    hash.update(site_id.as_bytes());
    hash.update(b":");
    hash.update(target_factory_id.as_bytes());
    let bytes = hash.finalize();
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&bytes.as_bytes()[..8]);
    u64::from_le_bytes(raw) | (1u64 << 63)
}

/// Deterministically derive a site's subsurface discovery slot using pure hash mixing.
///
/// Returns `None` when `rule_version` is [`SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled`].
#[must_use]
pub fn derive_subsurface_discovery_slot(
    world_seed: u64,
    site_id: &str,
    fragment_material: FragmentMaterialKind,
    rule_version: SubsurfaceDiscoveryRuleVersionV1,
) -> Option<SubsurfaceDiscoverySlotV1> {
    let rule_manifest_version = rule_version.active_manifest_version()?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"oasis7.m4.subsurface_discovery.slot.v1:");
    hash.update(&world_seed.to_le_bytes());
    hash.update(&rule_manifest_version.to_le_bytes());
    hash.update(&[fragment_material_tag(fragment_material)]);
    hash.update(site_id.as_bytes());
    let bytes = hash.finalize();
    let raw = bytes.as_bytes();

    let reward_tier = match raw[0] % 5 {
        0 => SubsurfaceRewardTierV1::DecoyEmpty,
        1..=3 => SubsurfaceRewardTierV1::RichOrePocket,
        _ => SubsurfaceRewardTierV1::AncientSalvageCache,
    };
    let reveal_mining_cycles_threshold = 2 + u32::from(raw[1] % 5);
    let primary_qty = 4 + i64::from(raw[2] % 9);

    let bonus_stacks = match reward_tier {
        SubsurfaceRewardTierV1::DecoyEmpty => Vec::new(),
        SubsurfaceRewardTierV1::RichOrePocket => {
            let ore_kind = match fragment_material {
                FragmentMaterialKind::Metal => "iron_ore",
                FragmentMaterialKind::Silicate => "silicate_ore",
                FragmentMaterialKind::Ice => "water_ice_fuel",
                FragmentMaterialKind::Carbon => "carbon_fuel",
                FragmentMaterialKind::Composite => "copper_ore",
            };
            vec![MaterialStack::new(ore_kind, primary_qty)]
        }
        SubsurfaceRewardTierV1::AncientSalvageCache => {
            let part_qty = 1 + i64::from(raw[3] % 3);
            vec![MaterialStack::new("hardware_part", part_qty)]
        }
    };

    Some(SubsurfaceDiscoverySlotV1 {
        site_id: site_id.to_string(),
        rule_manifest_version,
        reward_tier,
        bonus_stacks,
        reveal_mining_cycles_threshold,
        settled_mining_cycles: 0,
        revealed: false,
        revealed_at_tick: None,
        revealed_trigger: None,
    })
}

/// Strip hidden subsurface oracle fields from any unrevealed JSON object recursively.
pub fn sanitize_json_for_unrevealed_subsurface(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            let is_unrevealed = map.get("revealed").and_then(serde_json::Value::as_bool)
                == Some(false)
                || map
                    .get("unrevealed_subsurface_layer")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true);
            if is_unrevealed {
                for key in SUBSURFACE_HIDDEN_ORACLE_FIELDS {
                    map.remove(*key);
                }
            }
            for child in map.values_mut() {
                sanitize_json_for_unrevealed_subsurface(child);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                sanitize_json_for_unrevealed_subsurface(item);
            }
        }
        _ => {}
    }
}

fn ledger_balance_local(state: &WorldState, ledger: &MaterialLedgerId, kind: &str) -> i64 {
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

fn credit_ledger_atomic(
    state: &mut WorldState,
    ledger: &MaterialLedgerId,
    stacks: &[MaterialStack],
) -> Result<(), WorldError> {
    if stacks.is_empty() {
        return Ok(());
    }
    if ledger == &MaterialLedgerId::World
        && state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .is_none_or(BTreeMap::is_empty)
        && !state.materials.is_empty()
    {
        state
            .material_ledgers
            .insert(MaterialLedgerId::World, state.materials.clone());
    }
    let entry = state.material_ledgers.entry(ledger.clone()).or_default();
    for stack in stacks {
        if stack.amount <= 0 {
            continue;
        }
        let cur = entry.entry(stack.kind.clone()).or_default();
        *cur = cur
            .checked_add(stack.amount)
            .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                reason: format!("overflow crediting subsurface bonus `{}`", stack.kind),
            })?;
    }
    if ledger == &MaterialLedgerId::World {
        state.materials = entry.clone();
    }
    Ok(())
}

fn is_settled_factory_output_kind(
    factory: &crate::state::FactoryState,
    spec: Option<&oasis7_agent_api::world_action::OutputContainerSpec>,
    kind: &str,
) -> bool {
    if spec.is_some_and(|s| s.per_kind_capacity.contains_key(kind))
        || is_industrial_byproduct_kind(kind)
    {
        return true;
    }
    if factory.input_ledger == factory.output_ledger
        && matches!(
            kind,
            "structural_frame" | "heat_coil" | "refractory_brick" | "circuit_board" | "servo_motor"
        )
    {
        return false;
    }
    if matches!(
        kind,
        "iron_ore" | "copper_ore" | "silicate_ore" | "carbon_fuel"
    ) {
        return factory.spec.tags.iter().any(|t| t == "miner");
    }
    if factory.input_ledger == factory.output_ledger
        && matches!(
            kind,
            "iron_ingot" | "copper_wire" | "polymer_resin" | "alloy_plate"
        )
        && factory.spec.tags.iter().any(|t| t == "assembler")
        && !factory.spec.tags.iter().any(|t| t == "smelter")
    {
        return false;
    }
    true
}

fn partition_bonus_against_output_container(
    state: &WorldState,
    site_id: &str,
    target_factory_id: &str,
    bonus_stacks: &[MaterialStack],
) -> Result<(Vec<MaterialStack>, Vec<MaterialStack>, MaterialLedgerId), WorldError> {
    let factory = state.factories.get(target_factory_id).ok_or_else(|| {
        WorldError::ResourceBalanceInvalid {
            reason: format!("subsurface reveal target factory not found: {target_factory_id}"),
        }
    })?;
    if factory.site_id != site_id {
        return Err(WorldError::ResourceBalanceInvalid {
            reason: format!(
                "subsurface reveal target factory `{target_factory_id}` belongs to site `{}` rather than `{site_id}`",
                factory.site_id
            ),
        });
    }
    let output_ledger = factory.output_ledger.clone();
    let registry = state.capability_backpressure_registry()?;
    let Some(spec) = registry.output_container_specs.get(target_factory_id) else {
        return Ok((bonus_stacks.to_vec(), Vec::new(), output_ledger));
    };

    let mut reserved_by_kind = BTreeMap::<String, u64>::new();
    for job in state.pending_recipe_jobs.values() {
        if job.factory_id == target_factory_id || job.output_ledger == output_ledger {
            for stack in job.produce.iter().chain(job.byproducts.iter()) {
                if stack.amount > 0 {
                    *reserved_by_kind.entry(stack.kind.clone()).or_default() = reserved_by_kind
                        .get(&stack.kind)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(stack.amount as u64);
                }
            }
        }
    }
    for held in registry.buffer_held_outputs.values() {
        if held.factory_id == target_factory_id || held.output_ledger == output_ledger {
            for stack in &held.held_stacks {
                if stack.amount > 0 {
                    *reserved_by_kind.entry(stack.kind.clone()).or_default() = reserved_by_kind
                        .get(&stack.kind)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(stack.amount as u64);
                }
            }
        }
    }

    let mut occupied_kinds = BTreeSet::<String>::new();
    for (kind, &qty) in &reserved_by_kind {
        if qty > 0 {
            occupied_kinds.insert(kind.clone());
        }
    }
    if let Some(balances) = (output_ledger == MaterialLedgerId::World)
        .then(|| {
            state
                .material_ledgers
                .get(&MaterialLedgerId::World)
                .filter(|m| !m.is_empty())
                .unwrap_or(&state.materials)
        })
        .or_else(|| state.material_ledgers.get(&output_ledger))
    {
        for (kind, &amt) in balances {
            if amt > 0 && is_settled_factory_output_kind(factory, Some(spec), kind) {
                occupied_kinds.insert(kind.clone());
            }
        }
    }

    let mut delivered = Vec::new();
    let mut held = Vec::new();
    let mut extra_delivered_by_kind = BTreeMap::<String, u64>::new();

    for stack in bonus_stacks {
        if stack.amount <= 0 {
            continue;
        }
        let qty = stack.amount as u64;
        let current = ledger_balance_local(state, &output_ledger, &stack.kind).max(0) as u64;
        let reserved = reserved_by_kind.get(&stack.kind).copied().unwrap_or(0);
        let extra = extra_delivered_by_kind
            .get(&stack.kind)
            .copied()
            .unwrap_or(0);
        let used = current.saturating_add(reserved).saturating_add(extra);

        let is_new_slot = !occupied_kinds.contains(&stack.kind);
        let slot_available =
            !is_new_slot || occupied_kinds.len() < usize::from(spec.max_distinct_slots);
        if !slot_available {
            held.push(stack.clone());
            continue;
        }

        let fit_qty = match spec.per_kind_capacity.get(&stack.kind) {
            Some(&cap) => cap.saturating_sub(used).min(qty),
            None => qty,
        };
        if fit_qty > 0 {
            delivered.push(MaterialStack::new(stack.kind.clone(), fit_qty as i64));
            *extra_delivered_by_kind
                .entry(stack.kind.clone())
                .or_default() = extra.saturating_add(fit_qty);
            occupied_kinds.insert(stack.kind.clone());
        }
        let overflow_qty = qty.saturating_sub(fit_qty);
        if overflow_qty > 0 {
            held.push(MaterialStack::new(stack.kind.clone(), overflow_qty as i64));
        }
    }

    Ok((delivered, held, output_ledger))
}

impl WorldState {
    /// Load [`SubsurfaceDiscoveryRegistryV1`] from `module_states`, returning default
    /// legacy-disabled state when absent.
    pub fn subsurface_discovery_registry(
        &self,
    ) -> Result<SubsurfaceDiscoveryRegistryV1, WorldError> {
        let Some(bytes) = self.module_states.get(M4_SUBSURFACE_DISCOVERY_STATE_KEY) else {
            return Ok(SubsurfaceDiscoveryRegistryV1::default());
        };
        SubsurfaceDiscoveryRegistryV1::decode_bytes(bytes)
            .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })
    }

    /// Persist [`SubsurfaceDiscoveryRegistryV1`] into `module_states`.
    ///
    /// Removes the key when in empty legacy-disabled state so legacy snapshots remain
    /// byte-identical.
    pub fn store_subsurface_discovery_registry(
        &mut self,
        registry: &SubsurfaceDiscoveryRegistryV1,
    ) -> Vec<u8> {
        if registry.is_empty_legacy() {
            self.module_states.remove(M4_SUBSURFACE_DISCOVERY_STATE_KEY);
            return Vec::new();
        }
        let encoded = registry.encode_bytes();
        self.module_states.insert(
            M4_SUBSURFACE_DISCOVERY_STATE_KEY.to_string(),
            encoded.clone(),
        );
        encoded
    }

    /// Deterministically seed a site's subsurface discovery slot when `rule_version` is active.
    ///
    /// Returns `Ok(None)` without mutating `self.module_states` when `LegacyDisabled`.
    pub fn seed_subsurface_discovery_slot(
        &mut self,
        world_seed: u64,
        site_id: &str,
        fragment_material: FragmentMaterialKind,
        rule_version: SubsurfaceDiscoveryRuleVersionV1,
    ) -> Result<Option<SubsurfaceDiscoverySlotV1>, WorldError> {
        let Some(slot) =
            derive_subsurface_discovery_slot(world_seed, site_id, fragment_material, rule_version)
        else {
            return Ok(None);
        };
        let mut registry = self.subsurface_discovery_registry()?;
        registry.rule_version = rule_version;
        registry.slots.insert(site_id.to_string(), slot.clone());
        self.store_subsurface_discovery_registry(&registry);
        Ok(Some(slot))
    }

    /// Record settled `m4_factory_miner_mk1` mining cycles toward a site's reveal threshold.
    pub fn record_subsurface_mining_cycle(
        &mut self,
        site_id: &str,
        cycles_delta: u32,
    ) -> Result<Option<u32>, WorldError> {
        if !self
            .module_states
            .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
        {
            return Ok(None);
        }
        let mut registry = self.subsurface_discovery_registry()?;
        let Some(slot) = registry.slots.get_mut(site_id) else {
            return Ok(None);
        };
        slot.settled_mining_cycles = slot.settled_mining_cycles.saturating_add(cycles_delta);
        let updated = slot.settled_mining_cycles;
        self.store_subsurface_discovery_registry(&registry);
        Ok(Some(updated))
    }

    /// Anti-oracle public mask projection for `site_id`.
    #[must_use]
    pub fn project_subsurface_public_mask(&self, site_id: &str) -> SubsurfacePublicMaskV1 {
        let Ok(registry) = self.subsurface_discovery_registry() else {
            return SubsurfacePublicMaskV1::legacy_none();
        };
        if registry.rule_version == SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled {
            return SubsurfacePublicMaskV1::legacy_none();
        }
        registry
            .slots
            .get(site_id)
            .map(SubsurfaceDiscoverySlotV1::to_public_mask)
            .unwrap_or_else(SubsurfacePublicMaskV1::legacy_none)
    }

    /// Alias used by quote builders to obtain the anti-oracle masked view.
    #[must_use]
    pub fn subsurface_masked_quote_view(&self, site_id: &str) -> SubsurfacePublicMaskV1 {
        self.project_subsurface_public_mask(site_id)
    }

    /// Atomically reveal a site's subsurface pocket (`revealed: false -> true` one-shot CAS).
    ///
    /// Any overflow beyond `target_factory_id`'s [`OutputContainerSpec`] capacity is routed
    /// atomically into `FactoryOutputBufferHeldV1` so 100% of bonus stacks are conserved.
    pub fn try_reveal_subsurface_pocket(
        &mut self,
        site_id: &str,
        target_factory_id: &str,
        operator_agent_id: &str,
        trigger_kind: SubsurfaceDiscoveryTriggerKindV1,
    ) -> Result<SubsurfaceDiscoveryOutcomeV1, WorldError> {
        let mut registry = self.subsurface_discovery_registry()?;
        let Some(slot) = registry.slots.get(site_id).cloned() else {
            return Ok(SubsurfaceDiscoveryOutcomeV1::NotConfigured {
                site_id: site_id.to_string(),
            });
        };
        if slot.revealed {
            return Ok(SubsurfaceDiscoveryOutcomeV1::AlreadyRevealed {
                site_id: site_id.to_string(),
                revealed_at_tick: slot.revealed_at_tick,
            });
        }

        match trigger_kind {
            SubsurfaceDiscoveryTriggerKindV1::SensorPackSurvey => {
                let freshness = self.evaluate_source_assessment_freshness(
                    operator_agent_id,
                    site_id,
                    self.time,
                    0,
                );
                if !freshness.hazard_forecast_eligible {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: format!(
                            "operator `{operator_agent_id}` lacks an active mounted SensorPack for site `{site_id}` deep survey"
                        ),
                    });
                }
            }
            SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold => {
                if slot.settled_mining_cycles < slot.reveal_mining_cycles_threshold {
                    return Ok(SubsurfaceDiscoveryOutcomeV1::ThresholdNotMet {
                        site_id: site_id.to_string(),
                        settled_mining_cycles: slot.settled_mining_cycles,
                        reveal_mining_cycles_threshold: slot.reveal_mining_cycles_threshold,
                    });
                }
            }
        }

        let (delivered_to_container, held_in_output_buffer, output_ledger) =
            partition_bonus_against_output_container(
                self,
                site_id,
                target_factory_id,
                &slot.bonus_stacks,
            )?;

        credit_ledger_atomic(self, &output_ledger, &delivered_to_container)?;

        let buffer_job_id = if !held_in_output_buffer.is_empty() {
            let job_id =
                deterministic_buffer_job_id(site_id, target_factory_id, slot.rule_manifest_version);
            self.hold_factory_output_in_buffer(
                job_id,
                target_factory_id,
                "subsurface.discovery.reveal.v1",
                &output_ledger,
                held_in_output_buffer.clone(),
                format!("subsurface pocket overflow at site `{site_id}`"),
                self.time,
            )?;
            Some(job_id)
        } else {
            None
        };

        let receipt = SubsurfacePocketRevealedV1 {
            site_id: site_id.to_string(),
            target_factory_id: target_factory_id.to_string(),
            output_ledger,
            reward_tier: slot.reward_tier,
            trigger_kind,
            delivered_to_container,
            held_in_output_buffer,
            settled_at_tick: self.time,
            buffer_job_id,
        };

        if let Some(mut_slot) = registry.slots.get_mut(site_id) {
            mut_slot.revealed = true;
            mut_slot.revealed_at_tick = Some(self.time);
            mut_slot.revealed_trigger = Some(trigger_kind);
        }
        registry
            .reveal_receipts
            .insert(site_id.to_string(), receipt.clone());
        self.store_subsurface_discovery_registry(&registry);

        Ok(SubsurfaceDiscoveryOutcomeV1::Revealed(receipt))
    }
}

#[cfg(test)]
mod tests;
