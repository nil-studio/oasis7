//! Shared `<= 8,192 B` `TacticalDigestV1` incremental cursor slicing and wire-leak guard (`#11109`).

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    MAX_TACTICAL_DIGEST_UTF8_BYTES, Phase4Wave2ContractErrorV1, TacticalDigestV1,
    enforce_tactical_digest_budget_v1,
};

pub const TACTICAL_DIGEST_FORBIDDEN_WIRE_KEYS: &[&str] = &[
    "private_key",
    "session_token",
    "system_prompt",
    "raw_prompt",
    "email",
    "counterparty_balance",
    "locked_escrow_balance",
];

pub fn slice_tactical_digest_since_tick_v1(
    mut digest: TacticalDigestV1,
    since_tick: u64,
) -> Result<TacticalDigestV1, Phase4Wave2ContractErrorV1> {
    let clamped = since_tick.min(digest.source_cut_tick);
    digest.since_tick = clamped;
    digest
        .recent_triplets
        .retain(|t| t.settled_at_tick >= clamped && t.settled_at_tick <= digest.source_cut_tick);
    enforce_tactical_digest_budget_v1(&mut digest)?;
    Ok(digest)
}

pub fn validate_tactical_digest_wire_value_v1(
    val: &serde_json::Value,
) -> Result<TacticalDigestV1, String> {
    let encoded =
        serde_json::to_string(val).map_err(|e| format!("tactical_digest encode failed: {e}"))?;
    if encoded.len() > MAX_TACTICAL_DIGEST_UTF8_BYTES {
        return Err(format!(
            "tactical_digest exceeds 8192B budget: actual={}",
            encoded.len()
        ));
    }
    for forbidden in TACTICAL_DIGEST_FORBIDDEN_WIRE_KEYS {
        if encoded.contains(&format!("\"{forbidden}\":")) {
            return Err(format!(
                "tactical_digest leaked forbidden wire key `{forbidden}`"
            ));
        }
    }
    serde_json::from_value::<TacticalDigestV1>(val.clone())
        .map_err(|e| format!("tactical_digest schema mismatch: {e}"))
}

#[cfg(test)]
#[path = "tactical_digest_projection_tests.rs"]
mod tests;
