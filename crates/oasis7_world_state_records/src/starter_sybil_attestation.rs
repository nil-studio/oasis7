// dark: #11202 — Pure Ed25519 cold-start sybil attestation verification and per-epoch liveops auto-grant drip-cap primitives.

use std::collections::BTreeMap;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use super::governance::GovernanceMainTokenControllerRegistry;
use super::main_token::{
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
    validate_main_token_chain_id_binding, validate_main_token_chain_id_format,
};
use super::main_token_account::{
    normalize_ed25519_public_key_hex, parse_canonical_main_token_user_account_pubkey,
    validate_canonical_ed25519_public_key_hex,
};

pub const MAIN_TOKEN_SYBIL_ATTESTATION_NONCE_KEY_PREFIX: &str = "mtsyb:";
pub const MAIN_TOKEN_LIVEOPS_EPOCH_AUTO_GRANT_KEY_PREFIX: &str = "mtliveops:";
pub const STARTER_SYBIL_ATTESTATION_SIGNATURE_V1_PREFIX: &str = "ocsybilattest:v1:";
/// Default hardened per-epoch ceiling on `restricted_starter_claim_liveops_pool` auto-grants (`32,500 OC` = 100 full `325 OC` slot-1 claims/epoch).
pub const DEFAULT_HARDENED_MAX_AUTO_GRANT_PER_EPOCH: u128 = 32_500_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarterSybilAttestationScopeV1 {
    StarterOcClaim,
    Slot1AutoGrant,
}

impl StarterSybilAttestationScopeV1 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StarterOcClaim => "starter_oc_claim",
            Self::Slot1AutoGrant => "slot_1_auto_grant",
        }
    }

    pub const fn consumed_key_prefix(self) -> &'static str {
        match self {
            Self::StarterOcClaim => "mtsyb:starter:",
            Self::Slot1AutoGrant => "mtsyb:slot1:",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "starter_oc_claim" => Ok(Self::StarterOcClaim),
            "slot_1_auto_grant" => Ok(Self::Slot1AutoGrant),
            other => Err(format!(
                "starter sybil attestation scope must be `starter_oc_claim` or `slot_1_auto_grant`, got `{other}`"
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StarterSybilAttestationRecordV1 {
    pub chain_id: String,
    pub owner_account_id: String,
    pub scope: String,
    pub expiry_epoch: u64,
    pub attester_public_key: String,
    pub signature: String,
}

pub fn starter_sybil_attestation_signing_payload_v1(
    chain_id: &str,
    owner_account_id: &str,
    scope: StarterSybilAttestationScopeV1,
    expiry_epoch: u64,
    attester_public_key: &str,
) -> Vec<u8> {
    format!(
        "ocsybilattest:v1|{chain_id}|{owner_account_id}|{}|{expiry_epoch}|{attester_public_key}",
        scope.as_str()
    )
    .into_bytes()
}

pub fn sign_starter_sybil_attestation_v1(
    chain_id: &str,
    owner_account_id: &str,
    scope: StarterSybilAttestationScopeV1,
    expiry_epoch: u64,
    attester_private_key_hex: &str,
) -> Result<StarterSybilAttestationRecordV1, String> {
    let canonical_chain_id = validate_main_token_chain_id_format(chain_id)?;
    parse_canonical_main_token_user_account_pubkey(owner_account_id)?;
    let secret_bytes = decode_lowercase_or_mixed_hex_32(
        attester_private_key_hex.trim(),
        "starter sybil attester private key",
    )?;
    let signing_key = SigningKey::from_bytes(&secret_bytes);
    let attester_public_key = hex::encode(signing_key.verifying_key().to_bytes());
    let payload = starter_sybil_attestation_signing_payload_v1(
        canonical_chain_id,
        owner_account_id,
        scope,
        expiry_epoch,
        attester_public_key.as_str(),
    );
    let sig: Signature = signing_key.sign(payload.as_slice());
    Ok(StarterSybilAttestationRecordV1 {
        chain_id: canonical_chain_id.to_string(),
        owner_account_id: owner_account_id.to_string(),
        scope: scope.as_str().to_string(),
        expiry_epoch,
        attester_public_key,
        signature: format!(
            "{STARTER_SYBIL_ATTESTATION_SIGNATURE_V1_PREFIX}{}",
            hex::encode(sig.to_bytes())
        ),
    })
}

pub fn is_authorized_starter_sybil_attester_public_key(
    registry: &GovernanceMainTokenControllerRegistry,
    attester_public_key_hex: &str,
) -> bool {
    let Ok(canonical_pk) = validate_canonical_ed25519_public_key_hex(attester_public_key_hex)
    else {
        return false;
    };
    let account_authorizes_key = |account_id: &str| -> bool {
        let trimmed = account_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Ok(direct_pk) = parse_canonical_main_token_user_account_pubkey(trimmed)
            && direct_pk == canonical_pk
        {
            return true;
        }
        registry
            .controller_signer_policies
            .get(trimmed)
            .is_some_and(|policy| {
                policy.allowed_public_keys.iter().any(|allowed| {
                    normalize_ed25519_public_key_hex(allowed)
                        .is_ok_and(|normalized| normalized == canonical_pk)
                })
            })
    };

    if registry
        .restricted_starter_claim_admin_account_ids
        .iter()
        .any(|admin_id| account_authorizes_key(admin_id))
    {
        return true;
    }
    for bucket in [
        MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
        MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    ] {
        if let Some(controller_id) = registry.treasury_bucket_controller_slots.get(bucket)
            && account_authorizes_key(controller_id)
        {
            return true;
        }
    }
    false
}

pub fn verify_starter_sybil_attestation_v1(
    attestation: &StarterSybilAttestationRecordV1,
    expected_chain_id: Option<&str>,
    expected_owner_account_id: &str,
    expected_scope: StarterSybilAttestationScopeV1,
    current_epoch: u64,
    registry: &GovernanceMainTokenControllerRegistry,
) -> Result<(), String> {
    parse_canonical_main_token_user_account_pubkey(expected_owner_account_id)?;
    validate_main_token_chain_id_binding(expected_chain_id, Some(attestation.chain_id.as_str()))
        .map_err(|reason| format!("starter sybil attestation chain_id rejected: {reason}"))?;
    let canonical_chain_id = validate_main_token_chain_id_format(attestation.chain_id.as_str())?;
    if attestation.chain_id != canonical_chain_id {
        return Err(
            "starter sybil attestation chain_id must not contain surrounding whitespace"
                .to_string(),
        );
    }
    if attestation.owner_account_id != expected_owner_account_id {
        return Err(format!(
            "starter sybil attestation owner_account_id mismatch: expected={expected_owner_account_id} actual={}",
            attestation.owner_account_id
        ));
    }
    let parsed_scope = StarterSybilAttestationScopeV1::parse(attestation.scope.as_str())?;
    if parsed_scope != expected_scope || attestation.scope != expected_scope.as_str() {
        return Err(format!(
            "starter sybil attestation scope mismatch: expected={} actual={}",
            expected_scope.as_str(),
            attestation.scope
        ));
    }
    if current_epoch > attestation.expiry_epoch {
        return Err(format!(
            "starter sybil attestation expired: current_epoch={current_epoch} expiry_epoch={}",
            attestation.expiry_epoch
        ));
    }
    let attester_pk =
        validate_canonical_ed25519_public_key_hex(attestation.attester_public_key.as_str())
            .map_err(|reason| {
                format!("starter sybil attestation attester_public_key invalid: {reason}")
            })?;
    if !is_authorized_starter_sybil_attester_public_key(registry, attester_pk) {
        return Err(format!(
            "starter sybil attestation attester_public_key is not authorized in GovernanceMainTokenControllerRegistry: {attester_pk}"
        ));
    }
    let sig_hex = attestation
        .signature
        .strip_prefix(STARTER_SYBIL_ATTESTATION_SIGNATURE_V1_PREFIX)
        .ok_or_else(|| {
            format!(
                "starter sybil attestation signature must start with `{STARTER_SYBIL_ATTESTATION_SIGNATURE_V1_PREFIX}`"
            )
        })?;
    if sig_hex.len() != 128
        || !sig_hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(
            "starter sybil attestation signature must be 64-byte lowercase hex".to_string(),
        );
    }
    let pk_bytes = decode_lowercase_or_mixed_hex_32(attester_pk, "attester_public_key")?;
    let sig_bytes = decode_lowercase_hex_64(sig_hex)?;
    let verifying_key = VerifyingKey::from_bytes(&pk_bytes).map_err(|err| {
        format!("starter sybil attestation attester_public_key parse failed: {err}")
    })?;
    let payload = starter_sybil_attestation_signing_payload_v1(
        canonical_chain_id,
        expected_owner_account_id,
        expected_scope,
        attestation.expiry_epoch,
        attester_pk,
    );
    let signature = Signature::from_bytes(&sig_bytes);
    verifying_key
        .verify_strict(payload.as_slice(), &signature)
        .map_err(|err| format!("starter sybil attestation signature verification failed: {err}"))
}

pub fn starter_sybil_consumed_nonce_key(
    scope: StarterSybilAttestationScopeV1,
    owner_account_id: &str,
) -> Result<String, String> {
    parse_canonical_main_token_user_account_pubkey(owner_account_id)?;
    Ok(format!("{}{owner_account_id}", scope.consumed_key_prefix()))
}

pub fn liveops_epoch_auto_grant_lo_key(epoch: u64) -> String {
    format!("{MAIN_TOKEN_LIVEOPS_EPOCH_AUTO_GRANT_KEY_PREFIX}epoch:lo:{epoch}")
}

pub fn liveops_epoch_auto_grant_hi_key(epoch: u64) -> String {
    format!("{MAIN_TOKEN_LIVEOPS_EPOCH_AUTO_GRANT_KEY_PREFIX}epoch:hi:{epoch}")
}

pub const fn split_liveops_epoch_auto_grant_u128(total: u128) -> (u64, u64) {
    (total as u64, (total >> 64) as u64)
}

pub const fn combine_liveops_epoch_auto_grant_u128(lo: Option<u64>, hi: Option<u64>) -> u128 {
    let low = match lo {
        Some(v) => v as u128,
        None => 0,
    };
    let high = match hi {
        Some(v) => (v as u128) << 64,
        None => 0,
    };
    low | high
}

pub fn read_liveops_epoch_auto_grant_from_nonces(
    nonces: &BTreeMap<String, u64>,
    epoch: u64,
) -> u128 {
    let lo = nonces.get(&liveops_epoch_auto_grant_lo_key(epoch)).copied();
    let hi = nonces.get(&liveops_epoch_auto_grant_hi_key(epoch)).copied();
    combine_liveops_epoch_auto_grant_u128(lo, hi)
}

pub fn write_liveops_epoch_auto_grant_to_nonces(
    nonces: &mut BTreeMap<String, u64>,
    epoch: u64,
    total: u128,
) {
    let lo_key = liveops_epoch_auto_grant_lo_key(epoch);
    let hi_key = liveops_epoch_auto_grant_hi_key(epoch);
    if total == 0 {
        nonces.remove(&lo_key);
        nonces.remove(&hi_key);
        return;
    }
    let (lo, hi) = split_liveops_epoch_auto_grant_u128(total);
    nonces.insert(lo_key, lo);
    if hi > 0 {
        nonces.insert(hi_key, hi);
    } else {
        nonces.remove(&hi_key);
    }
}

pub fn checked_add_liveops_epoch_auto_grant(
    used_this_epoch: u128,
    requested_auto_grant: u128,
    max_auto_grant_per_epoch: Option<u128>,
    epoch: u64,
) -> Result<u128, String> {
    if requested_auto_grant == 0 {
        return Ok(used_this_epoch);
    }
    let next = used_this_epoch
        .checked_add(requested_auto_grant)
        .ok_or_else(|| {
            format!(
                "restricted_starter_claim_liveops_pool epoch auto-grant overflow at epoch {epoch}: used={used_this_epoch} requested={requested_auto_grant}"
            )
        })?;
    if let Some(cap) = max_auto_grant_per_epoch
        && next > cap
    {
        return Err(format!(
            "restricted_starter_claim_liveops_pool epoch auto-grant cap exceeded at epoch {epoch}: used={used_this_epoch} requested={requested_auto_grant} max_auto_grant_per_epoch={cap}"
        ));
    }
    Ok(next)
}

fn decode_lowercase_or_mixed_hex_32(raw: &str, label: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(raw).map_err(|_| format!("{label} must be valid 32-byte hex"))?;
    bytes
        .try_into()
        .map_err(|_| format!("{label} must be 32-byte hex"))
}

fn decode_lowercase_hex_64(raw: &str) -> Result<[u8; 64], String> {
    let bytes = hex::decode(raw)
        .map_err(|_| "starter sybil attestation signature must be valid hex".to_string())?;
    bytes
        .try_into()
        .map_err(|_| "starter sybil attestation signature must be 64-byte hex".to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::governance::GovernanceThresholdSignerPolicy;
    use crate::main_token::main_token_account_id_from_node_public_key;

    fn keypair_hex(seed_byte: u8) -> (String, String) {
        let sk_bytes = [seed_byte; 32];
        let sk = SigningKey::from_bytes(&sk_bytes);
        let pk_hex = hex::encode(sk.verifying_key().to_bytes());
        let sk_hex = hex::encode(sk_bytes);
        (pk_hex, sk_hex)
    }

    fn sample_registry(attester_pk_hex: &str) -> GovernanceMainTokenControllerRegistry {
        let mut policies = BTreeMap::new();
        policies.insert(
            "msig.liveops.attester.v1".to_string(),
            GovernanceThresholdSignerPolicy {
                threshold: 1,
                allowed_public_keys: BTreeSet::from([attester_pk_hex.to_string()]),
            },
        );
        GovernanceMainTokenControllerRegistry {
            genesis_controller_account_id: "msig.genesis.v1".to_string(),
            treasury_bucket_controller_slots: BTreeMap::new(),
            restricted_starter_claim_admin_account_ids: BTreeSet::from([
                "msig.liveops.attester.v1".to_string(),
            ]),
            controller_signer_policies: policies,
        }
    }

    #[test]
    fn starter_sybil_attestation_verifies_domain_bindings_and_rejects_forgery_or_replay_mismatch() {
        let (owner_pk, _) = keypair_hex(7);
        let owner_account = main_token_account_id_from_node_public_key(&owner_pk);
        let (attester_pk, attester_sk) = keypair_hex(42);
        let registry = sample_registry(&attester_pk);

        let attestation = sign_starter_sybil_attestation_v1(
            "oasis7-mainnet-1",
            &owner_account,
            StarterSybilAttestationScopeV1::StarterOcClaim,
            12,
            &attester_sk,
        )
        .expect("sign starter sybil attestation");

        assert_eq!(
            verify_starter_sybil_attestation_v1(
                &attestation,
                Some("oasis7-mainnet-1"),
                &owner_account,
                StarterSybilAttestationScopeV1::StarterOcClaim,
                12,
                &registry,
            ),
            Ok(())
        );

        let expired_err = verify_starter_sybil_attestation_v1(
            &attestation,
            Some("oasis7-mainnet-1"),
            &owner_account,
            StarterSybilAttestationScopeV1::StarterOcClaim,
            13,
            &registry,
        )
        .unwrap_err();
        assert!(expired_err.contains("expired"), "{expired_err}");

        let scope_err = verify_starter_sybil_attestation_v1(
            &attestation,
            Some("oasis7-mainnet-1"),
            &owner_account,
            StarterSybilAttestationScopeV1::Slot1AutoGrant,
            12,
            &registry,
        )
        .unwrap_err();
        assert!(scope_err.contains("scope mismatch"), "{scope_err}");

        let chain_err = verify_starter_sybil_attestation_v1(
            &attestation,
            Some("oasis7-testnet-2"),
            &owner_account,
            StarterSybilAttestationScopeV1::StarterOcClaim,
            12,
            &registry,
        )
        .unwrap_err();
        assert!(chain_err.contains("chain_id"), "{chain_err}");

        let (other_owner_pk, _) = keypair_hex(8);
        let other_owner = main_token_account_id_from_node_public_key(&other_owner_pk);
        let owner_err = verify_starter_sybil_attestation_v1(
            &attestation,
            Some("oasis7-mainnet-1"),
            &other_owner,
            StarterSybilAttestationScopeV1::StarterOcClaim,
            12,
            &registry,
        )
        .unwrap_err();
        assert!(
            owner_err.contains("owner_account_id mismatch"),
            "{owner_err}"
        );

        let (_, rogue_sk) = keypair_hex(99);
        let rogue_attestation = sign_starter_sybil_attestation_v1(
            "oasis7-mainnet-1",
            &owner_account,
            StarterSybilAttestationScopeV1::StarterOcClaim,
            12,
            &rogue_sk,
        )
        .expect("sign rogue attestation");
        let auth_err = verify_starter_sybil_attestation_v1(
            &rogue_attestation,
            Some("oasis7-mainnet-1"),
            &owner_account,
            StarterSybilAttestationScopeV1::StarterOcClaim,
            12,
            &registry,
        )
        .unwrap_err();
        assert!(auth_err.contains("not authorized"), "{auth_err}");
    }

    #[test]
    fn liveops_epoch_auto_grant_u128_roundtrips_and_enforces_epoch_drip_cap() {
        let mut nonces = BTreeMap::new();
        assert_eq!(read_liveops_epoch_auto_grant_from_nonces(&nonces, 5), 0);

        let small = 325_000_000_000_u128;
        write_liveops_epoch_auto_grant_to_nonces(&mut nonces, 5, small);
        assert_eq!(read_liveops_epoch_auto_grant_from_nonces(&nonces, 5), small);
        assert!(!nonces.contains_key(&liveops_epoch_auto_grant_hi_key(5)));

        let large = (1_u128 << 80) + 987_654_321_u128;
        write_liveops_epoch_auto_grant_to_nonces(&mut nonces, 5, large);
        assert_eq!(read_liveops_epoch_auto_grant_from_nonces(&nonces, 5), large);
        assert!(nonces.contains_key(&liveops_epoch_auto_grant_hi_key(5)));

        write_liveops_epoch_auto_grant_to_nonces(&mut nonces, 5, 0);
        assert_eq!(read_liveops_epoch_auto_grant_from_nonces(&nonces, 5), 0);
        assert!(nonces.is_empty());

        let cap = Some(650_000_000_000_u128);
        let after_first = checked_add_liveops_epoch_auto_grant(0, 325_000_000_000, cap, 9).unwrap();
        assert_eq!(after_first, 325_000_000_000);
        let after_second =
            checked_add_liveops_epoch_auto_grant(after_first, 325_000_000_000, cap, 9).unwrap();
        assert_eq!(after_second, 650_000_000_000);
        assert_eq!(
            checked_add_liveops_epoch_auto_grant(after_second, 0, cap, 9),
            Ok(650_000_000_000)
        );
        let exceeded = checked_add_liveops_epoch_auto_grant(after_second, 1, cap, 9).unwrap_err();
        assert!(exceeded.contains("cap exceeded"), "{exceeded}");
    }
}
