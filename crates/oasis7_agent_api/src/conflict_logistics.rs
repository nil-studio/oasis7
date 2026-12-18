//! Versioned chartered conflict checkpoint physical supply pool (`<= 4 KiB` within
//! `<= 128 KiB` governed L2 state budget), `DefenderHoldsStatusQuo` anti-dominance
//! resolution, non-participant contractor isolation, and `war_declaration_quote`
//! logistics runway preview contracts (`§5.9` `#conflict-logistics-checkpoint-pool`,
//! `DES-WAR-POLITICS-003`).
//!
//! Default world/runtime profile remains `LegacyCoreDefer` (`War=Defer` unchanged).
// dark: #9840
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const CONFLICT_LOGISTICS_STATE_KEY: &str = "runtime.conflict_checkpoint_pool.v1";

pub const MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE: usize = 16;
pub const MAX_CONFLICT_EXPOSED_ASSETS_PER_INSTANCE: usize = 64;
pub const MAX_CONFLICT_PARALLEL_LOTS_PER_INSTANCE: usize = 32;
pub const MAX_CONFLICT_CHECKPOINTS_PER_INSTANCE: usize = 16;
pub const MAX_CHECKPOINT_ID_BYTES: usize = 64;

pub const MAX_CHECKPOINT_POOL_SLOT_BYTES: usize = 256;
pub const MAX_CHECKPOINT_POOL_TOTAL_BYTES: usize = 4 * 1024;
pub const MAX_GOVERNED_CONFLICT_INSTANCE_BYTES: usize = 128 * 1024;

pub const OFFENSIVE_UPKEEP_UNITS_PER_INTENSITY: u64 = 12;
pub const DEFAULT_DEFENDER_HOLD_THRESHOLD_UNITS: u64 = 15;

pub const SUPPLY_WEIGHT_ALLOY_PLATE_UNITS: u64 = 4;
pub const SUPPLY_WEIGHT_HARDWARE_PART_UNITS: u64 = 5;
pub const SUPPLY_WEIGHT_MOUNTED_LOGISTICS_DRONE_UNITS: u64 = 6;
pub const SUPPLY_WEIGHT_SETTLED_ELECTRICITY_UNITS: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSettlementProfileV1 {
    #[default]
    LegacyCoreDefer,
    CheckpointLogisticsV1,
}

impl ConflictSettlementProfileV1 {
    pub const fn is_checkpoint_logistics_v1(self) -> bool {
        matches!(self, Self::CheckpointLogisticsV1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSideV1 {
    Attacker,
    Defender,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CheckpointSupplyPayloadV1 {
    SettledMaterialArrival {
        material_kind: String,
        amount: u64,
        destination_checkpoint_id: String,
        in_transit_unarrived: bool,
        remote_undelivered_stock: bool,
    },
    MountedLogisticsDroneCapacity {
        slot_id: String,
        host_checkpoint_id: String,
        active_mounted: bool,
        service_units: u32,
    },
    SettledCheckpointElectricity {
        destination_checkpoint_id: String,
        electricity_units: u64,
        settled: bool,
    },
    NominalMemberOrRemoteStock {
        nominal_member_count: u32,
        remote_stock_units: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointSupplyDeliveryEvidenceV1 {
    pub delivery_receipt_id: String,
    pub world_branch_id: String,
    pub side: ConflictSideV1,
    pub delivering_participant_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_commercial_supplier_id: Option<String>,
    pub payload: CheckpointSupplyPayloadV1,
}

impl CheckpointSupplyDeliveryEvidenceV1 {
    pub fn canonical_delivery_digest(&self, expected_checkpoint_id: &str) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"oasis7.conflict.checkpoint_delivery.v1:");
        hasher.update(self.world_branch_id.as_bytes());
        hasher.update(b":");
        hasher.update(expected_checkpoint_id.as_bytes());
        hasher.update(b":");
        hasher.update(self.delivery_receipt_id.as_bytes());
        *hasher.finalize().as_bytes()
    }
}

pub fn chain_consumed_delivery_root(
    prev_root: &[u8; 32],
    checkpoint_id: &str,
    delivery_digest: &[u8; 32],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.conflict.delivery_root_chain.v1:");
    hasher.update(prev_root);
    hasher.update(b":");
    hasher.update(checkpoint_id.as_bytes());
    hasher.update(b":");
    hasher.update(delivery_digest);
    *hasher.finalize().as_bytes()
}

pub const fn required_offensive_upkeep_for_intensity(declared_intensity: u32) -> u64 {
    let clamped = if declared_intensity == 0 {
        1
    } else {
        declared_intensity as u64
    };
    OFFENSIVE_UPKEEP_UNITS_PER_INTENSITY.saturating_mul(clamped)
}

pub fn evaluate_physical_checkpoint_supply_units(
    expected_checkpoint_id: &str,
    payload: &CheckpointSupplyPayloadV1,
) -> u64 {
    match payload {
        CheckpointSupplyPayloadV1::SettledMaterialArrival {
            material_kind,
            amount,
            destination_checkpoint_id,
            in_transit_unarrived,
            remote_undelivered_stock,
        } => {
            if *in_transit_unarrived
                || *remote_undelivered_stock
                || destination_checkpoint_id != expected_checkpoint_id
                || *amount == 0
            {
                return 0;
            }
            let unit_weight = match material_kind.trim() {
                "alloy_plate" => SUPPLY_WEIGHT_ALLOY_PLATE_UNITS,
                "hardware_part" => SUPPLY_WEIGHT_HARDWARE_PART_UNITS,
                _ => 0,
            };
            amount.saturating_mul(unit_weight)
        }
        CheckpointSupplyPayloadV1::MountedLogisticsDroneCapacity {
            host_checkpoint_id,
            active_mounted,
            service_units,
            ..
        } => {
            if !*active_mounted
                || host_checkpoint_id != expected_checkpoint_id
                || *service_units == 0
            {
                return 0;
            }
            (*service_units as u64).saturating_mul(SUPPLY_WEIGHT_MOUNTED_LOGISTICS_DRONE_UNITS)
        }
        CheckpointSupplyPayloadV1::SettledCheckpointElectricity {
            destination_checkpoint_id,
            electricity_units,
            settled,
        } => {
            if !*settled || destination_checkpoint_id != expected_checkpoint_id {
                return 0;
            }
            electricity_units.saturating_mul(SUPPLY_WEIGHT_SETTLED_ELECTRICITY_UNITS)
        }
        CheckpointSupplyPayloadV1::NominalMemberOrRemoteStock { .. } => 0,
    }
}

fn pack_root_words(root: &[u8; 32]) -> [u64; 4] {
    let mut words = [0u64; 4];
    for (idx, chunk) in root.chunks_exact(8).enumerate() {
        let mut arr = [0u8; 8];
        arr.copy_from_slice(chunk);
        words[idx] = u64::from_le_bytes(arr);
    }
    words
}

fn unpack_root_words(words: [u64; 4]) -> [u8; 32] {
    let mut root = [0u8; 32];
    for (idx, word) in words.into_iter().enumerate() {
        root[idx * 8..(idx + 1) * 8].copy_from_slice(&word.to_le_bytes());
    }
    root
}

type CompactCheckpointPoolTuple = (String, u32, u64, u64, u64, u64, u32, [u64; 4], u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictCheckpointSupplyPool {
    pub checkpoint_id: String,
    pub window_index: u32,
    pub attacker_delivered_units: u64,
    pub defender_delivered_units: u64,
    pub required_offensive_upkeep: u64,
    pub defender_hold_threshold: u64,
    pub consecutive_attacker_windows: u32,
    pub last_consumed_delivery_root: [u8; 32],
    pub consumed_delivery_count: u32,
}

impl Serialize for ConflictCheckpointSupplyPool {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let compact: CompactCheckpointPoolTuple = (
            self.checkpoint_id.clone(),
            self.window_index,
            self.attacker_delivered_units,
            self.defender_delivered_units,
            self.required_offensive_upkeep,
            self.defender_hold_threshold,
            self.consecutive_attacker_windows,
            pack_root_words(&self.last_consumed_delivery_root),
            self.consumed_delivery_count,
        );
        compact.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ConflictCheckpointSupplyPool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (
            checkpoint_id,
            window_index,
            attacker_delivered_units,
            defender_delivered_units,
            required_offensive_upkeep,
            defender_hold_threshold,
            consecutive_attacker_windows,
            root_words,
            consumed_delivery_count,
        ) = CompactCheckpointPoolTuple::deserialize(deserializer)?;
        Ok(Self {
            checkpoint_id,
            window_index,
            attacker_delivered_units,
            defender_delivered_units,
            required_offensive_upkeep,
            defender_hold_threshold,
            consecutive_attacker_windows,
            last_consumed_delivery_root: unpack_root_words(root_words),
            consumed_delivery_count,
        })
    }
}

impl ConflictCheckpointSupplyPool {
    pub fn new(
        checkpoint_id: impl Into<String>,
        declared_intensity: u32,
        defender_hold_threshold: u64,
    ) -> Self {
        Self {
            checkpoint_id: checkpoint_id.into(),
            window_index: 0,
            attacker_delivered_units: 0,
            defender_delivered_units: 0,
            required_offensive_upkeep: required_offensive_upkeep_for_intensity(declared_intensity),
            defender_hold_threshold: defender_hold_threshold.max(1),
            consecutive_attacker_windows: 0,
            last_consumed_delivery_root: [0u8; 32],
            consumed_delivery_count: 0,
        }
    }
    pub fn encoded_cbor_len(&self) -> usize {
        serde_cbor::to_vec(self)
            .expect("serializable ConflictCheckpointSupplyPool")
            .len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointWindowStatusV1 {
    AttackerControlSustained,
    SupplyStarvedStreakBroken,
    DefenderHeldStreakBroken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolutionOutcomeV1 {
    DefenderHoldsStatusQuo,
    AttackerWinsControl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernedConflictInstanceV1 {
    pub conflict_id: String,
    pub world_branch_id: String,
    pub aggressor_alliance_id: String,
    pub defender_alliance_id: String,
    pub declared_intensity: u32,
    pub required_hold_windows_h: u32,
    pub active: bool,
    #[serde(default)]
    pub enrolled_participants: BTreeSet<String>,
    #[serde(default)]
    pub exposed_asset_owners: BTreeSet<String>,
    #[serde(default)]
    pub loot_entitlement_targets: BTreeSet<String>,
    #[serde(default)]
    pub checkpoints: BTreeMap<String, ConflictCheckpointSupplyPool>,
    #[serde(default)]
    pub consumed_delivery_digests: BTreeSet<[u64; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ConflictResolutionOutcomeV1>,
    pub tenure_transferred: bool,
}

pub fn pack_delivery_digest_words(digest: &[u8; 32]) -> [u64; 4] {
    pack_root_words(digest)
}

impl GovernedConflictInstanceV1 {
    pub fn validate_byte_budgets(&self) -> Result<(usize, usize), String> {
        if self.enrolled_participants.len() > MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE {
            return Err(format!(
                "conflict enrolled_participants ({}) exceeds cap ({MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE})",
                self.enrolled_participants.len()
            ));
        }
        if self.exposed_asset_owners.len() > MAX_CONFLICT_EXPOSED_ASSETS_PER_INSTANCE {
            return Err(format!(
                "conflict exposed_asset_owners ({}) exceeds cap ({MAX_CONFLICT_EXPOSED_ASSETS_PER_INSTANCE})",
                self.exposed_asset_owners.len()
            ));
        }
        if self.checkpoints.len() > MAX_CONFLICT_CHECKPOINTS_PER_INSTANCE {
            return Err(format!(
                "conflict checkpoints ({}) exceeds cap ({MAX_CONFLICT_CHECKPOINTS_PER_INSTANCE})",
                self.checkpoints.len()
            ));
        }
        for (id, pool) in &self.checkpoints {
            if id.len() > MAX_CHECKPOINT_ID_BYTES
                || pool.checkpoint_id.len() > MAX_CHECKPOINT_ID_BYTES
            {
                return Err(format!(
                    "checkpoint_id `{id}` exceeds {MAX_CHECKPOINT_ID_BYTES}-byte ceiling"
                ));
            }
            let slot_bytes = pool.encoded_cbor_len();
            if slot_bytes > MAX_CHECKPOINT_POOL_SLOT_BYTES {
                return Err(format!(
                    "checkpoint pool `{id}` CBOR size {slot_bytes} B exceeds {MAX_CHECKPOINT_POOL_SLOT_BYTES} B"
                ));
            }
        }
        let pool_map_bytes = serde_cbor::to_vec(&self.checkpoints)
            .map_err(|err| format!("encode checkpoints failed: {err}"))?
            .len();
        if pool_map_bytes > MAX_CHECKPOINT_POOL_TOTAL_BYTES {
            return Err(format!(
                "checkpoint supply pool table {pool_map_bytes} B exceeds {MAX_CHECKPOINT_POOL_TOTAL_BYTES} B (4 KiB)"
            ));
        }
        let instance_bytes = serde_cbor::to_vec(self)
            .map_err(|err| format!("encode conflict instance failed: {err}"))?
            .len();
        if instance_bytes > MAX_GOVERNED_CONFLICT_INSTANCE_BYTES {
            return Err(format!(
                "governed conflict L2 instance {instance_bytes} B exceeds {MAX_GOVERNED_CONFLICT_INSTANCE_BYTES} B (128 KiB)"
            ));
        }
        Ok((pool_map_bytes, instance_bytes))
    }
    pub fn is_isolated_non_participant(&self, subject_agent_id: &str) -> bool {
        !self.enrolled_participants.contains(subject_agent_id)
            && !self.exposed_asset_owners.contains(subject_agent_id)
            && !self.loot_entitlement_targets.contains(subject_agent_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictLogisticsQuoteExtensionV1 {
    pub profile: ConflictSettlementProfileV1,
    pub estimated_supply_runway_windows: u32,
    pub defender_estimated_supply_runway_windows: u32,
    pub route_loss_sensitivity_bps: u32,
    pub defender_hold_threshold: u64,
    pub required_offensive_upkeep_per_window: u64,
    pub tie_or_starvation_outcome: ConflictResolutionOutcomeV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ConflictLogisticsRegistryV1 {
    #[serde(default)]
    pub active_profile: ConflictSettlementProfileV1,
    #[serde(default)]
    pub instances: BTreeMap<String, GovernedConflictInstanceV1>,
}

impl ConflictLogisticsRegistryV1 {
    pub fn encode_bytes(&self) -> Vec<u8> {
        serde_cbor::to_vec(self).expect("serializable ConflictLogisticsRegistryV1")
    }
    pub fn decode_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        serde_cbor::from_slice(bytes)
            .or_else(|_| serde_json::from_slice(bytes))
            .map_err(|err| format!("corrupt ConflictLogisticsRegistryV1: {err}"))
    }
}
