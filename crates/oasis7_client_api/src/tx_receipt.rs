//! Deterministic offline `tx_hash = blake3(canonical_signed_envelope_cbor)`
//! helpers and persistent transaction receipt wire contracts (`#11204`).

use std::collections::BTreeMap;

use oasis7_agent_api::world_action::Action;
use serde::{Deserialize, Serialize};

use crate::action_builders::{
    MainTokenTransferActionMeta, build_transfer_main_token_action_with_priority_tip,
};
use crate::bech32_address::normalize_account_id_or_bech32;
use crate::chain_transfer_wire::{
    ChainTransferSubmitRequest, MainTokenWireAmount, TransferLifecycleStatus,
};
use crate::consensus_action_wire::{ConsensusActionAuthEnvelope, RuntimePayloadProjectionV1};
use crate::signing::{MainTokenActionAuthProof, MainTokenActionAuthScheme};

// dark: #11204
pub const TX_HASH_HEX_PREFIX: &str = "0x";
// dark: #11204
pub const TX_HASH_RAW_HEX_LEN: usize = 64;
// dark: #11204
pub const TX_HASH_WITH_PREFIX_LEN: usize = 66;
/// Mask deterministic `action_id` into IEEE-754 / JS `Number.MAX_SAFE_INTEGER` (`2^53 - 1`).
const JS_MAX_SAFE_INTEGER_MASK: u64 = (1_u64 << 53) - 1;

/// Compute deterministic `tx_hash = "0x" + hex(blake3(canonical_signed_envelope_cbor))`.
// dark: #11204
pub fn compute_consensus_envelope_tx_hash(canonical_signed_envelope_cbor: &[u8]) -> String {
    format!(
        "{TX_HASH_HEX_PREFIX}{}",
        blake3::hash(canonical_signed_envelope_cbor).to_hex()
    )
}

/// Derive a deterministic restart-safe `action_id` (`1..=2^53-1`) from the signed envelope CBOR.
// dark: #11204
pub fn derive_deterministic_transfer_action_id(canonical_signed_envelope_cbor: &[u8]) -> u64 {
    let digest = blake3::hash(canonical_signed_envelope_cbor);
    let head = digest.as_bytes()[..8].try_into().unwrap_or([0u8; 8]);
    let candidate = u64::from_be_bytes(head) & JS_MAX_SAFE_INTEGER_MASK;
    if candidate == 0 { 1 } else { candidate }
}

/// Validate and normalize a hex `tx_hash` (`0x<64-hex>` or `<64-hex>`) to `0x<64-lowercase-hex>`.
// dark: #11204
pub fn normalize_tx_hash_hex(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("tx_hash cannot be empty".to_string());
    }
    let hex_body = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex_body.len() != TX_HASH_RAW_HEX_LEN {
        return Err(format!(
            "tx_hash must be {TX_HASH_RAW_HEX_LEN} hex characters, got {}",
            hex_body.len()
        ));
    }
    if !hex_body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("tx_hash must contain only ASCII hex digits".to_string());
    }
    Ok(format!(
        "{TX_HASH_HEX_PREFIX}{}",
        hex_body.to_ascii_lowercase()
    ))
}

/// Serialize `(Action, MainTokenActionAuthProof)` into canonical `ConsensusActionPayloadEnvelope` CBOR.
// dark: #11204
pub fn encode_signed_runtime_action_envelope_cbor(
    action: Action,
    proof: MainTokenActionAuthProof,
) -> Result<Vec<u8>, String> {
    let envelope = RuntimePayloadProjectionV1::from_runtime_action_with_auth(
        action,
        ConsensusActionAuthEnvelope::MainTokenAction(proof),
    );
    serde_cbor::to_vec(&envelope)
        .map_err(|err| format!("encode consensus action payload envelope failed: {err}"))
}

/// Encode `ChainTransferSubmitRequest` offline into canonical signed consensus envelope CBOR (`oc1...` normalized).
// dark: #11204
pub fn encode_transfer_submit_envelope_cbor(
    request: &ChainTransferSubmitRequest,
) -> Result<Vec<u8>, String> {
    let from_account_id = normalize_account_id_or_bech32(request.from_account_id.as_str())
        .map_err(|err| format!("invalid transfer from_account_id: {err}"))?;
    let to_account_id = normalize_account_id_or_bech32(request.to_account_id.as_str())
        .map_err(|err| format!("invalid transfer to_account_id: {err}"))?;
    let public_key = crate::auth_field_support::normalize_public_key_field(
        request.public_key.as_str(),
        "transfer public_key",
    )?;
    let signature = crate::auth_field_support::normalize_required_field(
        request.signature.as_str(),
        "transfer signature",
    )?;
    let opt = |raw: &Option<String>, label: &str| -> Result<Option<String>, String> {
        let Some(s) = raw.as_deref() else {
            return Ok(None);
        };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(format!("{label} cannot be empty"));
        }
        Ok(Some(trimmed.to_string()))
    };

    let chain_id = opt(&request.chain_id, "chain_id")?;
    let action = build_transfer_main_token_action_with_priority_tip(
        from_account_id.clone(),
        to_account_id,
        request.amount,
        request.nonce,
        request.priority_tip,
        MainTokenTransferActionMeta {
            asset_id: opt(&request.asset_id, "asset_id")?,
            memo: opt(&request.memo, "memo")?,
            chain_id: chain_id.clone(),
            network_id: opt(&request.network_id, "network_id")?,
            tx_version: request.tx_version,
            tx_type: opt(&request.tx_type, "tx_type")?,
            valid_until_unix_ms: request.valid_until_unix_ms,
            max_fee: request.max_fee,
            fee_asset_id: opt(&request.fee_asset_id, "fee_asset_id")?,
            application_payload_hash: request.application_payload_hash.clone(),
            client_request_id: opt(&request.client_request_id, "client_request_id")?,
        },
    );

    let proof = MainTokenActionAuthProof {
        scheme: MainTokenActionAuthScheme::Ed25519,
        account_id: from_account_id,
        chain_id,
        controller_nonce: None,
        public_key: Some(public_key),
        signature: Some(signature),
        threshold: None,
        participant_signatures: Vec::new(),
    };
    encode_signed_runtime_action_envelope_cbor(action, proof)
}

/// Precompute `tx_hash = blake3(canonical_signed_envelope_cbor)` offline directly from
/// a signed `ChainTransferSubmitRequest` before submitting it to any node.
// dark: #11204
pub fn compute_transfer_submit_tx_hash(
    request: &ChainTransferSubmitRequest,
) -> Result<String, String> {
    let cbor = encode_transfer_submit_envelope_cbor(request)?;
    Ok(compute_consensus_envelope_tx_hash(cbor.as_slice()))
}

// dark: #11204
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTxReceiptEvent {
    pub event_type: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
}

// dark: #11204
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTxReceipt {
    pub tx_hash: String,
    pub action_id: u64,
    pub tx_type: String,
    pub from_account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_account_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::chain_transfer_wire::main_token_wire_amount::option"
    )]
    pub amount: Option<MainTokenWireAmount>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<u64>,
    pub status: TransferLifecycleStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_height: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_index: Option<u32>,
    #[serde(with = "crate::chain_transfer_wire::decimal_u128_wire")]
    pub fee_charged: u128,
    #[serde(default)]
    pub events: Vec<ChainTxReceiptEvent>,
    pub submitted_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// dark: #11204
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainTxReceiptResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tx_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ChainTxReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainTxReceiptResponse {
    // dark: #11204
    pub fn success(observed_at_unix_ms: i64, receipt: ChainTxReceipt) -> Self {
        let tx_hash = receipt.tx_hash.clone();
        Self {
            ok: true,
            observed_at_unix_ms,
            tx_hash: Some(tx_hash),
            receipt: Some(receipt),
            error_code: None,
            error: None,
        }
    }

    // dark: #11204
    pub fn error(
        observed_at_unix_ms: i64,
        tx_hash: Option<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            ok: false,
            observed_at_unix_ms,
            tx_hash,
            receipt: None,
            error_code: Some(code.into()),
            error: Some(message.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bech32_address::encode_canonical_account_id_to_bech32;
    use crate::consensus_action_wire::ConsensusPayloadBodyViewV1;

    const FROM_HEX: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const TO_HEX: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    #[test]
    fn offline_transfer_tx_hash_matches_canonical_and_bech32_addressed_requests() {
        let (from_c, to_c) = (format!("oc:pk:{FROM_HEX}"), format!("oc:pk:{TO_HEX}"));
        let from_oc1 = encode_canonical_account_id_to_bech32(&from_c).unwrap();
        let to_oc1 = encode_canonical_account_id_to_bech32(&to_c).unwrap();

        let sig = format!("octransferauth:v2:{}", "aa".repeat(64));
        let mut req_c = ChainTransferSubmitRequest::new_signed(
            from_c.clone(),
            to_c.clone(),
            50_000_000,
            3,
            FROM_HEX,
            sig,
        );
        req_c.chain_id = Some("oasis7-main".to_string());
        req_c.asset_id = Some("main_token".to_string());
        req_c.tx_version = Some(2);
        req_c.tx_type = Some("asset_transfer".to_string());
        req_c.max_fee = Some(1_250_000);
        req_c.priority_tip = Some(250_000);
        req_c.fee_asset_id = Some("main_token".to_string());
        req_c.application_payload_hash = Some("  blake3:raw-payload-hash  ".to_string());

        let mut req_b = req_c.clone();
        req_b.from_account_id = from_oc1;
        req_b.to_account_id = to_oc1;

        let (cbor_a, cbor_b) = (
            encode_transfer_submit_envelope_cbor(&req_c).unwrap(),
            encode_transfer_submit_envelope_cbor(&req_b).unwrap(),
        );
        assert_eq!(cbor_a, cbor_b);

        let decoded: RuntimePayloadProjectionV1 = serde_cbor::from_slice(&cbor_a).unwrap();
        match decoded.body.runtime_action() {
            Some(Action::TransferMainToken {
                from_account_id,
                to_account_id,
                amount,
                nonce,
                chain_id,
                max_fee,
                priority_tip,
                application_payload_hash,
                ..
            }) => {
                assert_eq!(from_account_id, &from_c);
                assert_eq!(to_account_id, &to_c);
                assert_eq!(*amount, 50_000_000);
                assert_eq!(*nonce, 3);
                assert_eq!(chain_id.as_deref(), Some("oasis7-main"));
                assert_eq!(*max_fee, Some(1_250_000));
                assert_eq!(*priority_tip, Some(250_000));
                assert_eq!(
                    application_payload_hash.as_deref(),
                    Some("  blake3:raw-payload-hash  ")
                );
            }
            other => panic!("expected TransferMainToken, got {other:?}"),
        }

        let hash_a = compute_transfer_submit_tx_hash(&req_c).unwrap();
        assert_eq!(hash_a, compute_transfer_submit_tx_hash(&req_b).unwrap());
        assert_eq!(hash_a.len(), TX_HASH_WITH_PREFIX_LEN);
        assert_eq!(hash_a, format!("0x{}", blake3::hash(&cbor_a).to_hex()));

        let action_id = derive_deterministic_transfer_action_id(&cbor_a);
        assert!((1..=JS_MAX_SAFE_INTEGER_MASK).contains(&action_id));

        let mut tampered = req_b;
        let ch = if tampered.to_account_id.as_bytes()[10] == b'q' {
            "p"
        } else {
            "q"
        };
        tampered.to_account_id.replace_range(10..11, ch);
        assert!(compute_transfer_submit_tx_hash(&tampered).is_err());
    }

    #[test]
    fn normalize_tx_hash_hex_validates_bounds_and_lowercases() {
        assert_eq!(
            normalize_tx_hash_hex(&format!("0X{}", "AB".repeat(32))).unwrap(),
            format!("0x{}", "ab".repeat(32))
        );
        assert_eq!(
            normalize_tx_hash_hex(&"CD".repeat(32)).unwrap(),
            format!("0x{}", "cd".repeat(32))
        );
        for invalid in ["", "0x1234", &format!("0x{}zz", "aa".repeat(31))] {
            assert!(normalize_tx_hash_hex(invalid).is_err());
        }
    }
}
