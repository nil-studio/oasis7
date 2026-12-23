use oasis7_runtime::GovernanceFinalitySignerRegistry;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const DEFAULT_FINALITY_SLOT_ID: &str = "governance.finality.v1";
const GOVERNANCE_REGISTRY_DEFAULT_VALIDATOR_STAKE: u64 = 100;

fn default_finality_slot_id() -> String {
    DEFAULT_FINALITY_SLOT_ID.to_string()
}

fn default_ed25519_scheme() -> String {
    "ed25519".to_string()
}

fn default_genesis_validator_stake() -> u64 {
    GOVERNANCE_REGISTRY_DEFAULT_VALIDATOR_STAKE
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum GenesisValidatorRegistryManifest {
    Document(GenesisValidatorRegistryDocument),
    PublicManifestEntries(Vec<GenesisValidatorRegistryEntry>),
}

#[derive(Debug, Deserialize)]
struct GenesisValidatorRegistryDocument {
    #[serde(default = "default_finality_slot_id")]
    slot_id: String,
    threshold: u16,
    #[serde(default)]
    threshold_bps: u16,
    validators: Vec<GenesisValidatorRegistryEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct GenesisValidatorRegistryEntry {
    #[serde(default)]
    slot_id: Option<String>,
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    signer_id: Option<String>,
    #[serde(default = "default_ed25519_scheme")]
    scheme: String,
    #[serde(default)]
    finality_signer_public_key: Option<String>,
    #[serde(default)]
    public_key_hex: Option<String>,
    #[serde(default = "default_genesis_validator_stake")]
    stake: u64,
    #[serde(default)]
    threshold: Option<u16>,
}

pub fn load_genesis_finality_registry(
    manifest_path: &Path,
) -> Result<GovernanceFinalitySignerRegistry, String> {
    let manifest_bytes = std::fs::read(manifest_path).map_err(|err| {
        format!(
            "read genesis validator registry {} failed: {err}",
            manifest_path.display()
        )
    })?;
    let manifest: GenesisValidatorRegistryManifest =
        serde_json::from_slice(manifest_bytes.as_slice()).map_err(|err| {
            format!(
                "decode genesis validator registry {} failed: {err}",
                manifest_path.display()
            )
        })?;
    match manifest {
        GenesisValidatorRegistryManifest::Document(document) => {
            build_genesis_finality_registry_from_entries(
                document.slot_id.trim(),
                document.threshold,
                document.threshold_bps,
                document.validators.as_slice(),
            )
        }
        GenesisValidatorRegistryManifest::PublicManifestEntries(entries) => {
            let finality_slot_id = DEFAULT_FINALITY_SLOT_ID;
            let finality_entries = entries
                .iter()
                .filter(|entry| entry.slot_id.as_deref() == Some(finality_slot_id))
                .cloned()
                .collect::<Vec<_>>();
            let mut thresholds = finality_entries
                .iter()
                .filter_map(|entry| entry.threshold)
                .collect::<BTreeSet<_>>();
            let threshold = match thresholds.len() {
                1 => thresholds.pop_first().expect("one threshold"),
                0 => {
                    return Err(format!(
                        "public-manifest genesis validator registry for slot {finality_slot_id} requires explicit threshold; use document form or set threshold on each finality entry"
                    ));
                }
                _ => {
                    return Err(format!(
                        "public-manifest genesis validator registry for slot {finality_slot_id} has inconsistent entry thresholds: {thresholds:?}"
                    ));
                }
            };
            build_genesis_finality_registry_from_entries(
                finality_slot_id,
                threshold,
                0,
                finality_entries.as_slice(),
            )
        }
    }
}

fn build_genesis_finality_registry_from_entries(
    slot_id: &str,
    threshold: u16,
    threshold_bps: u16,
    entries: &[GenesisValidatorRegistryEntry],
) -> Result<GovernanceFinalitySignerRegistry, String> {
    let slot_id = slot_id.trim();
    if slot_id.is_empty() {
        return Err("genesis validator registry slot_id cannot be empty".to_string());
    }
    if threshold == 0 {
        return Err("genesis validator registry threshold must be > 0".to_string());
    }
    let mut signer_bindings = BTreeMap::new();
    let mut validator_stakes = BTreeMap::new();
    for entry in entries {
        if !entry.scheme.trim().eq_ignore_ascii_case("ed25519") {
            return Err(format!(
                "genesis validator registry only supports ed25519 finality signers: node_id={:?} signer_id={:?} scheme={}",
                entry.node_id, entry.signer_id, entry.scheme
            ));
        }
        if entry.stake == 0 {
            return Err(format!(
                "genesis validator registry stake must be > 0: node_id={:?} signer_id={:?}",
                entry.node_id, entry.signer_id
            ));
        }
        let public_key_hex = entry
            .finality_signer_public_key
            .as_deref()
            .or(entry.public_key_hex.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                "genesis validator registry entry requires finality_signer_public_key or public_key_hex"
                    .to_string()
            })?;
        if public_key_hex.len() != 64 || !public_key_hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(format!(
                "genesis validator registry finality signer public key must be 32-byte hex: node_id={:?} signer_id={:?}",
                entry.node_id, entry.signer_id
            ));
        }
        let node_id = entry
            .node_id
            .as_deref()
            .or(entry.signer_id.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                "genesis validator registry entry requires node_id or signer_id".to_string()
            })?;
        let binding_key = format!("{}.{}", slot_id, node_id.trim());
        if signer_bindings
            .insert(binding_key.clone(), public_key_hex.to_string())
            .is_some()
        {
            return Err(format!(
                "genesis validator registry duplicates validator binding {binding_key}"
            ));
        }
        validator_stakes.insert(binding_key, entry.stake);
    }
    if signer_bindings.is_empty() {
        return Err(format!(
            "genesis validator registry contains no validators for slot {slot_id}"
        ));
    }
    if usize::from(threshold) > signer_bindings.len() {
        return Err(format!(
            "genesis validator registry threshold {threshold} exceeds validator count {}",
            signer_bindings.len()
        ));
    }
    Ok(GovernanceFinalitySignerRegistry {
        slot_id: slot_id.to_string(),
        threshold,
        threshold_bps,
        signer_bindings,
        validator_stakes,
    })
}
