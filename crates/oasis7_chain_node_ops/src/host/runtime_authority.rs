use oasis7_runtime::GovernanceFinalitySignerRegistry;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub fn canonicalize_registry_for_authority(
    mut registry: GovernanceFinalitySignerRegistry,
) -> GovernanceFinalitySignerRegistry {
    let derived_threshold_bps =
        default_threshold_bps(registry.threshold, registry.signer_bindings.len());
    if registry.threshold_bps == derived_threshold_bps {
        registry.threshold_bps = 0;
    }
    registry
}

fn default_threshold_bps(required_signers: u16, total_signers: usize) -> u16 {
    if required_signers == 0 || total_signers == 0 {
        return 0;
    }
    let total_signers = total_signers as u128;
    let required_signers = u128::from(required_signers);
    required_signers
        .saturating_mul(10_000)
        .saturating_add(total_signers.saturating_sub(1))
        .saturating_div(total_signers)
        .min(10_000) as u16
}

pub fn semantic_registry_sha256(
    registry: &GovernanceFinalitySignerRegistry,
) -> Result<String, String> {
    let mut canonical = BTreeMap::new();
    canonical.insert(
        "signer_bindings",
        serde_json::to_value(&registry.signer_bindings).map_err(|err| err.to_string())?,
    );
    canonical.insert(
        "slot_id",
        serde_json::Value::String(registry.slot_id.clone()),
    );
    canonical.insert("threshold", serde_json::json!(registry.threshold));
    canonical.insert("threshold_bps", serde_json::json!(registry.threshold_bps));
    canonical.insert(
        "validator_stakes",
        serde_json::to_value(&registry.validator_stakes).map_err(|err| err.to_string())?,
    );
    let bytes = serde_json::to_vec(&canonical)
        .map_err(|err| format!("encode registry semantic identity failed: {err}"))?;
    Ok(hex::encode(Sha256::digest(bytes.as_slice())))
}
