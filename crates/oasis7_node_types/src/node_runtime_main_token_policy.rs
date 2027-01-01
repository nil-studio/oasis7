//! Shared Node-owned controller slot and signer policy. The legacy JSON and
//! typed proof paths project borrowed fields into the same predicates.
use super::{
    JsonValue, local_runtime_action_data, local_runtime_action_kind,
    main_token_account_id_from_public_key,
};
use crate::{NodeMainTokenControllerBindingConfig, NodeMainTokenControllerSignerPolicy};
use oasis7_agent_api::world_action::Action;

use oasis7_client_api::{
    MainTokenActionAuthProof, MainTokenActionAuthScheme, VerifiedMainTokenActionAuth,
    runtime_action_auth::PaidVerifiedMainTokenActionAuthV1,
};

fn is_allowed_scoped_account_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_' | b'.')
}

fn validate_canonical_user_pk_account_id(account_id: &str) -> Result<(), String> {
    if account_id.trim() != account_id {
        return Err(format!(
            "main token user account_id must not contain surrounding whitespace: {account_id}"
        ));
    }
    let Some(pubkey_hex) = account_id.strip_prefix("oc:pk:") else {
        return Err(format!(
            "main token user account_id must use canonical `oc:pk:<64-lowercase-hex>` format: {account_id}"
        ));
    };
    if pubkey_hex.len() != 64
        || !pubkey_hex
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!(
            "main token user account_id must contain 64 lowercase ASCII hex digits: {account_id}"
        ));
    }
    Ok(())
}

fn validate_canonical_consensus_account_id(account_id: &str) -> Result<(), String> {
    if account_id.is_empty() || account_id.trim() != account_id {
        return Err(format!(
            "main token account_id must be non-empty without surrounding whitespace: {account_id}"
        ));
    }
    if account_id
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("mtctrl:"))
    {
        return Err(format!(
            "main token account_id cannot use reserved controller nonce prefix `mtctrl:`: {account_id}"
        ));
    }
    if account_id
        .get(..9)
        .is_some_and(|p| p.eq_ignore_ascii_case("treasury:"))
    {
        return Err(format!(
            "main token account_id cannot target treasury bucket namespace `treasury:`: {account_id}"
        ));
    }
    if account_id.starts_with("oc:pk:") {
        return validate_canonical_user_pk_account_id(account_id);
    }
    for prefix in ["protocol:", "msig."] {
        if let Some(suffix) = account_id.strip_prefix(prefix) {
            if suffix.is_empty()
                || suffix.len() > 128
                || !suffix.bytes().all(is_allowed_scoped_account_byte)
            {
                return Err(format!(
                    "main token scoped account_id has invalid suffix: {account_id}"
                ));
            }
            return Ok(());
        }
    }
    Err(format!(
        "main token account_id must be canonical `oc:pk:<64-lowercase-hex>`, `protocol:<id>`, or `msig.<id>`, got `{account_id}`"
    ))
}

pub fn validate_local_main_token_action_account_binding(
    action: &JsonValue,
    account_id: &str,
    public_key: Option<&str>,
    controller_binding: &NodeMainTokenControllerBindingConfig,
) -> Result<(), String> {
    let action_kind = local_runtime_action_kind(action).unwrap_or("unknown");
    let data = local_runtime_action_data(action)?;
    match action_kind {
        "TransferMainToken" => {
            let raw_from = data
                .get("from_account_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "transfer action missing from_account_id".to_string())?;
            let raw_to = data
                .get("to_account_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "transfer action missing to_account_id".to_string())?;
            validate_canonical_user_pk_account_id(raw_from)?;
            validate_canonical_consensus_account_id(raw_to)?;
            let from_account_id = raw_from.trim();
            if account_id != from_account_id {
                return Err(format!(
                    "main token auth account_id does not match transfer from_account_id: expected={from_account_id} actual={account_id}"
                ));
            }
            let public_key = public_key.ok_or_else(|| {
                "main token auth public key is required for transfer binding".to_string()
            })?;
            let expected = main_token_account_id_from_public_key(public_key);
            if account_id != expected {
                return Err(format!(
                    "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                ));
            }
        }
        "FundMainTokenTreasury" => {
            let funder_account_id = data
                .get("funder_account_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "treasury funding action missing funder_account_id".to_string())?
                .trim();
            if account_id != funder_account_id {
                return Err(format!(
                    "main token auth account_id does not match treasury funding funder_account_id: expected={funder_account_id} actual={account_id}"
                ));
            }
            if funder_account_id.starts_with("oc:pk:") {
                let public_key = public_key.ok_or_else(|| {
                    "main token auth public key is required for oc:pk treasury funding binding"
                        .to_string()
                })?;
                let expected = main_token_account_id_from_public_key(public_key);
                if account_id != expected {
                    return Err(format!(
                        "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                    ));
                }
            }
        }
        "ClaimMainTokenVesting" => {
            let beneficiary = data
                .get("beneficiary")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "claim action missing beneficiary".to_string())?
                .trim();
            if account_id != beneficiary {
                return Err(format!(
                    "main token auth account_id does not match claim beneficiary: expected={beneficiary} actual={account_id}"
                ));
            }
            if beneficiary.starts_with("oc:pk:") {
                let public_key = public_key.ok_or_else(|| {
                    "main token auth public key is required for oc:pk claim binding".to_string()
                })?;
                let expected = main_token_account_id_from_public_key(public_key);
                if account_id != expected {
                    return Err(format!(
                        "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                    ));
                }
            }
        }
        "InitializeMainTokenGenesis"
        | "DistributeMainTokenTreasury"
        | "TopUpRestrictedStarterClaimLiveopsPool"
        | "UpdateRestrictedStarterClaimAdminRegistry" => {
            validate_controller_slot(
                action_kind,
                data.get("bucket_id").and_then(JsonValue::as_str),
                data.get("controller_account_id")
                    .and_then(JsonValue::as_str),
                account_id,
                controller_binding,
            )?;
        }
        "ClaimAgent" | "ReleaseAgentClaim" => {
            let claimer = data
                .get("claimer_agent_id")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            let target = data
                .get("target_agent_id")
                .and_then(JsonValue::as_str)
                .unwrap_or_default();
            if claimer.trim().is_empty() || target.trim().is_empty() {
                return Err(
                    "agent claim action requires non-empty claimer_agent_id and target_agent_id"
                        .to_string(),
                );
            }
            let owner = data
                .get("owner_account_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "agent claim owner_account_id is required".to_string())?;
            validate_canonical_user_pk_account_id(owner)?;
            if account_id != owner {
                return Err(format!(
                    "main token auth account_id does not match agent claim owner_account_id: expected={owner} actual={account_id}"
                ));
            }
            let public_key = public_key.ok_or_else(|| {
                "main token auth public key is required for agent claim owner binding".to_string()
            })?;
            let expected = main_token_account_id_from_public_key(public_key);
            if account_id != expected {
                return Err(format!(
                    "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                ));
            }
            if let Some(inline_pk) = data.get("public_key").and_then(JsonValue::as_str) {
                let normalized_inline = inline_pk.trim().to_ascii_lowercase();
                if normalized_inline != public_key {
                    return Err(format!(
                        "agent claim inline public_key mismatch: action={normalized_inline} proof={public_key}"
                    ));
                }
            }
        }
        other => {
            return Err(format!(
                "main token auth is not supported for action {other}"
            ));
        }
    }
    Ok(())
}

fn validate_controller_slot(
    kind: &str,
    bucket_id: Option<&str>,
    controller_account_id: Option<&str>,
    account_id: &str,
    controller_binding: &NodeMainTokenControllerBindingConfig,
) -> Result<(), String> {
    match kind {
        "InitializeMainTokenGenesis" => {
            let expected = controller_binding.genesis_controller_account_id.trim();
            if account_id != expected {
                return Err(format!(
                    "main token auth account_id does not match genesis controller slot: expected={expected} actual={account_id}"
                ));
            }
        }
        "DistributeMainTokenTreasury" => {
            let bucket_id = bucket_id
                .ok_or_else(|| "treasury action missing bucket_id".to_string())?
                .trim();
            let expected = controller_binding
                .treasury_bucket_controller_slots
                .get(bucket_id)
                .map(String::as_str)
                .ok_or_else(|| {
                    format!(
                        "main token treasury controller slot is not configured for bucket {bucket_id}"
                    )
                })?;
            if account_id != expected {
                return Err(format!(
                    "main token auth account_id does not match treasury controller slot: bucket={bucket_id} expected={expected} actual={account_id}"
                ));
            }
        }
        "TopUpRestrictedStarterClaimLiveopsPool" => {
            let controller_account_id = controller_account_id
                .ok_or_else(|| {
                    "restricted claim liveops pool top-up action missing controller_account_id"
                        .to_string()
                })?
                .trim();
            if account_id != controller_account_id {
                return Err(format!(
                    "main token auth account_id does not match restricted claim liveops pool top-up controller_account_id: expected={controller_account_id} actual={account_id}"
                ));
            }
            let expected = controller_binding
                .treasury_bucket_controller_slots
                .get("ecosystem_pool")
                .map(String::as_str)
                .ok_or_else(|| {
                    "restricted claim liveops pool top-up controller slot is not configured for bucket ecosystem_pool".to_string()
                })?;
            if account_id != expected {
                return Err(format!(
                    "main token auth account_id does not match restricted claim liveops pool top-up controller slot: expected={expected} actual={account_id}"
                ));
            }
        }
        "UpdateRestrictedStarterClaimAdminRegistry" => {
            let controller_account_id = controller_account_id
                .ok_or_else(|| {
                    "restricted claim admin registry action missing controller_account_id"
                        .to_string()
                })?
                .trim();
            if account_id != controller_account_id {
                return Err(format!(
                    "main token auth account_id does not match restricted claim admin registry controller_account_id: expected={controller_account_id} actual={account_id}"
                ));
            }
            let expected = controller_binding
                .treasury_bucket_controller_slots
                .get("ecosystem_pool")
                .map(String::as_str)
                .ok_or_else(|| {
                    "restricted claim admin registry controller slot is not configured for bucket ecosystem_pool".to_string()
                })?;
            if account_id != expected {
                return Err(format!(
                    "main token auth account_id does not match restricted claim admin registry controller slot: expected={expected} actual={account_id}"
                ));
            }
        }
        _ => {
            return Err(format!(
                "main token auth is not supported for action {kind}"
            ));
        }
    }
    Ok(())
}

pub fn enforce_local_controller_signer_policy(
    action: &JsonValue,
    account_id: &str,
    controller_binding: &NodeMainTokenControllerBindingConfig,
    proof_threshold: u16,
    signer_public_keys: &[&str],
) -> Result<(), String> {
    enforce_controller_signer_policy(
        local_runtime_action_kind(action),
        account_id,
        controller_binding,
        proof_threshold,
        signer_public_keys.iter().copied(),
    )
}

fn enforce_controller_signer_policy<'a>(
    kind: Option<&str>,
    account_id: &str,
    controller_binding: &NodeMainTokenControllerBindingConfig,
    proof_threshold: u16,
    signer_public_keys: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let Some(policy) = controller_signer_policy_for_kind(kind, account_id, controller_binding)?
    else {
        return Ok(());
    };
    if policy.allowed_public_keys.is_empty() {
        return Err(format!(
            "main token controller signer allowlist is empty: controller_account_id={account_id}"
        ));
    }
    if policy.threshold != proof_threshold {
        return Err(format!(
            "main token controller signer threshold mismatch: controller_account_id={account_id} expected={} actual={proof_threshold}",
            policy.threshold
        ));
    }
    let mut unique = std::collections::BTreeSet::new();
    for public_key in signer_public_keys {
        if !unique.insert(public_key) {
            continue;
        }
        if !policy.allowed_public_keys.contains(public_key) {
            return Err(format!(
                "main token controller signer is not allowlisted: controller_account_id={account_id} public_key={public_key}"
            ));
        }
    }
    if unique.len() < usize::from(policy.threshold) {
        return Err(format!(
            "main token controller signer threshold not met: controller_account_id={account_id} unique_signers={} threshold={}",
            unique.len(),
            policy.threshold
        ));
    }
    Ok(())
}

fn controller_signer_policy_for_kind<'a>(
    kind: Option<&str>,
    account_id: &str,
    controller_binding: &'a NodeMainTokenControllerBindingConfig,
) -> Result<Option<&'a NodeMainTokenControllerSignerPolicy>, String> {
    match kind {
        Some("InitializeMainTokenGenesis")
        | Some("DistributeMainTokenTreasury")
        | Some("TopUpRestrictedStarterClaimLiveopsPool")
        | Some("UpdateRestrictedStarterClaimAdminRegistry") => {
            controller_binding
                .controller_signer_policies
                .get(account_id)
                .ok_or_else(|| {
                    format!(
                        "main token controller signer policy is not configured: controller_account_id={account_id}"
                    )
                })
                .map(Some)
        }
        Some("FundMainTokenTreasury") if !account_id.starts_with("oc:pk:") => {
            controller_binding
                .controller_signer_policies
                .get(account_id)
                .ok_or_else(|| {
                    format!(
                        "main token controller signer policy is not configured: controller_account_id={account_id}"
                    )
                })
                .map(Some)
        }
        Some("TransferMainToken")
        | Some("ClaimMainTokenVesting")
        | Some("FundMainTokenTreasury")
        | Some("ClaimAgent")
        | Some("ReleaseAgentClaim") => Ok(None),
        Some(other) => Err(format!("main token auth is not supported for action {other}")),
        None => Err("runtime action missing type".to_string()),
    }
}

fn validate_typed_controller_policy(
    action: &Action,
    proof: &MainTokenActionAuthProof,
    verified: &VerifiedMainTokenActionAuth,
    config: &NodeMainTokenControllerBindingConfig,
) -> Result<(), String> {
    // Transfer and vesting account/key binding were already verified by the
    // typed proof kernel. Only the additional Node controller slots apply.
    let (kind, bucket, controller) = match action {
        Action::TransferMainToken {
            from_account_id,
            to_account_id,
            ..
        } => {
            validate_canonical_user_pk_account_id(from_account_id)?;
            validate_canonical_consensus_account_id(to_account_id)?;
            return Ok(());
        }
        Action::ClaimMainTokenVesting { .. }
        | Action::ClaimAgent { .. }
        | Action::ReleaseAgentClaim { .. } => return Ok(()),
        Action::FundMainTokenTreasury {
            funder_account_id, ..
        } => {
            let funder = funder_account_id.trim();
            if verified.account_id != funder {
                return Err(format!(
                    "main token auth account_id does not match treasury funding funder_account_id: expected={funder} actual={}",
                    verified.account_id
                ));
            }
            if funder.starts_with("oc:pk:") {
                return Ok(());
            }
            let threshold = match proof.scheme {
                MainTokenActionAuthScheme::Ed25519 => 1,
                MainTokenActionAuthScheme::ThresholdEd25519 => {
                    proof.threshold.ok_or_else(|| {
                        "main token auth threshold is required for threshold_ed25519".to_string()
                    })?
                }
            };
            return enforce_controller_signer_policy(
                Some("FundMainTokenTreasury"),
                &verified.account_id,
                config,
                threshold,
                verified.signer_public_keys.iter().map(String::as_str),
            );
        }
        Action::InitializeMainTokenGenesis { .. } => ("InitializeMainTokenGenesis", None, None),
        Action::DistributeMainTokenTreasury { bucket_id, .. } => (
            "DistributeMainTokenTreasury",
            Some(bucket_id.as_str()),
            None,
        ),
        Action::TopUpRestrictedStarterClaimLiveopsPool {
            controller_account_id,
            ..
        } => (
            "TopUpRestrictedStarterClaimLiveopsPool",
            None,
            Some(controller_account_id.as_str()),
        ),
        Action::UpdateRestrictedStarterClaimAdminRegistry {
            controller_account_id,
            ..
        } => (
            "UpdateRestrictedStarterClaimAdminRegistry",
            None,
            Some(controller_account_id.as_str()),
        ),
        _ => return Err("unsupported typed main token action".into()),
    };
    validate_controller_slot(kind, bucket, controller, &verified.account_id, config)?;
    let threshold = match proof.scheme {
        MainTokenActionAuthScheme::Ed25519 => 1,
        MainTokenActionAuthScheme::ThresholdEd25519 => proof.threshold.ok_or_else(|| {
            "main token auth threshold is required for threshold_ed25519".to_string()
        })?,
    };
    enforce_controller_signer_policy(
        Some(kind),
        &verified.account_id,
        config,
        threshold,
        verified.signer_public_keys.iter().map(String::as_str),
    )
}

// The strict catalog ingress will call this using the exact original
// Action/proof and its paid verification result, never a bare verdict.
// dark: #8598 — policy work/heap admission and Stage S1 queue cutover follow.
#[allow(dead_code)]
pub fn validate_paid_controller_policy<C>(
    action: &Action,
    proof: &MainTokenActionAuthProof,
    verified: &PaidVerifiedMainTokenActionAuthV1<C>,
    config: &NodeMainTokenControllerBindingConfig,
) -> Result<(), String> {
    validate_typed_controller_policy(action, proof, verified.verified(), config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use oasis7_client_api::runtime_action_auth::{
        sign_main_token_runtime_action_auth_with_context,
        sign_threshold_main_token_runtime_action_auth_with_context,
        verify_main_token_runtime_action_auth_for_chain,
    };

    #[test]
    fn typed_verified_controller_policy_matches_original_node_predicates() {
        let private = "11".repeat(32);
        let public = hex::encode(
            SigningKey::from_bytes(&[0x11; 32])
                .verifying_key()
                .to_bytes(),
        );
        let private2 = "22".repeat(32);
        let public2 = hex::encode(
            SigningKey::from_bytes(&[0x22; 32])
                .verifying_key()
                .to_bytes(),
        );
        let account = "controller";
        let config = NodeMainTokenControllerBindingConfig::default()
            .with_genesis_controller_account_id(account)
            .unwrap()
            .with_treasury_bucket_controller_slot("ecosystem_pool", account)
            .unwrap()
            .with_controller_signer_policy(account, 1, vec![public.clone()])
            .unwrap();
        let cases = [
            Action::InitializeMainTokenGenesis {
                allocations: Vec::new(),
            },
            Action::DistributeMainTokenTreasury {
                proposal_id: 1,
                distribution_id: "dist".into(),
                bucket_id: "ecosystem_pool".into(),
                distributions: Vec::new(),
            },
            Action::TopUpRestrictedStarterClaimLiveopsPool {
                controller_account_id: account.into(),
                top_up_id: "top-up".into(),
                amount: 3,
            },
            Action::UpdateRestrictedStarterClaimAdminRegistry {
                controller_account_id: account.into(),
                next_admin_account_ids: vec!["admin".into()],
            },
        ];
        for action in cases {
            let json = serde_json::to_value(&action).unwrap();
            let single = sign_main_token_runtime_action_auth_with_context(
                &action,
                account,
                "oasis7-main",
                Some(1),
                &public,
                &private,
            )
            .unwrap();
            let threshold = sign_threshold_main_token_runtime_action_auth_with_context(
                &action,
                account,
                "oasis7-main",
                Some(1),
                2,
                &[(&public, &private), (&public2, &private2)],
            )
            .unwrap();
            let threshold_config = config
                .clone()
                .with_controller_signer_policy(account, 2, vec![public.clone(), public2.clone()])
                .unwrap();
            for (proof, admitted) in [(single, config.clone()), (threshold, threshold_config)] {
                let verified =
                    verify_main_token_runtime_action_auth_for_chain(&action, &proof, "oasis7-main")
                        .unwrap();
                let mut bad_slot = admitted.clone();
                bad_slot.genesis_controller_account_id = "other".into();
                bad_slot
                    .treasury_bucket_controller_slots
                    .insert("ecosystem_pool".into(), "other".into());
                let mut missing = admitted.clone();
                missing.controller_signer_policies.clear();
                let mut missing_slot = admitted.clone();
                missing_slot.treasury_bucket_controller_slots.clear();
                let mut wrong_threshold = admitted.clone();
                wrong_threshold
                    .controller_signer_policies
                    .get_mut(account)
                    .unwrap()
                    .threshold += 1;
                let mut wrong_signer = admitted.clone();
                wrong_signer
                    .controller_signer_policies
                    .get_mut(account)
                    .unwrap()
                    .allowed_public_keys = ["wrong".to_owned()].into_iter().collect();
                let mut empty = admitted.clone();
                empty
                    .controller_signer_policies
                    .get_mut(account)
                    .unwrap()
                    .allowed_public_keys
                    .clear();
                for (index, config) in [
                    admitted,
                    bad_slot,
                    missing,
                    wrong_threshold,
                    wrong_signer,
                    empty,
                    missing_slot,
                ]
                .iter()
                .enumerate()
                {
                    let keys = verified
                        .signer_public_keys
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>();
                    let n = proof.threshold.unwrap_or(1);
                    let local = validate_local_main_token_action_account_binding(
                        &json,
                        &verified.account_id,
                        (proof.scheme == MainTokenActionAuthScheme::Ed25519)
                            .then_some(public.as_str()),
                        config,
                    )
                    .and_then(|()| {
                        enforce_local_controller_signer_policy(
                            &json,
                            &verified.account_id,
                            config,
                            n,
                            &keys,
                        )
                    });
                    let typed =
                        validate_typed_controller_policy(&action, &proof, &verified, config);
                    assert_eq!(typed, local, "case {index}");
                    assert_eq!(
                        typed.is_ok(),
                        index == 0
                            || (index == 6
                                && matches!(&action, Action::InitializeMainTokenGenesis { .. })),
                        "case {index}"
                    );
                }
            }
        }
    }

    #[test]
    fn controller_threshold_counts_distinct_borrowed_keys_only() {
        let key = "11".repeat(32);
        let other = "22".repeat(32);
        let account = "controller";
        let config = NodeMainTokenControllerBindingConfig::default()
            .with_controller_signer_policy(account, 2, vec![key.clone(), other.clone()])
            .unwrap();
        let kind = Some("InitializeMainTokenGenesis");
        let denied = enforce_controller_signer_policy(
            kind,
            account,
            &config,
            2,
            [key.as_str(), key.as_str()],
        )
        .unwrap_err();
        assert!(denied.contains("unique_signers=1 threshold=2"));
        enforce_controller_signer_policy(
            kind,
            account,
            &config,
            2,
            [key.as_str(), other.as_str(), key.as_str()],
        )
        .unwrap();
    }

    #[test]
    fn verify_local_main_token_action_signature_rejects_weak_key_and_small_order_r() {
        use ed25519_dalek::Signer as _;

        let action = serde_json::json!({ "type": "TransferMainToken" });
        let payload = b"main-token-auth-payload";
        let signing_key = SigningKey::from_bytes(&[37_u8; 32]);
        let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
        let valid_sig = signing_key.sign(payload);
        let valid_sig_prefixed = format!(
            "{}{}",
            super::super::MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX,
            hex::encode(valid_sig.to_bytes()),
        );
        super::super::verify_local_main_token_action_signature(
            &action,
            &public_key_hex,
            &valid_sig_prefixed,
            payload,
        )
        .unwrap();

        let weak_pk_hex = "01".to_string() + &"00".repeat(31);
        let zero_sig_prefixed = format!(
            "{}{}",
            super::super::MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX,
            "00".repeat(64),
        );
        let weak_err = super::super::verify_local_main_token_action_signature(
            &action,
            &weak_pk_hex,
            &zero_sig_prefixed,
            payload,
        )
        .unwrap_err();
        assert_eq!(weak_err, "main token auth public key is weak");

        let mut small_order_r_sig = valid_sig.to_bytes();
        small_order_r_sig[..32].fill(0);
        small_order_r_sig[0] = 1;
        let small_order_r_prefixed = format!(
            "{}{}",
            super::super::MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX,
            hex::encode(small_order_r_sig),
        );
        let strict_err = super::super::verify_local_main_token_action_signature(
            &action,
            &public_key_hex,
            &small_order_r_prefixed,
            payload,
        )
        .unwrap_err();
        assert!(
            strict_err.starts_with("verify main token auth signature failed: "),
            "{strict_err}",
        );
    }
}
