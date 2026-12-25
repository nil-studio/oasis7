//! Shared Node-owned controller slot and signer policy. The legacy JSON and
//! typed proof paths project borrowed fields into the same predicates.
use super::{
    JsonValue, local_runtime_action_data, local_runtime_action_kind,
    main_token_account_id_from_public_key,
};
use crate::{NodeMainTokenControllerBindingConfig, NodeMainTokenControllerSignerPolicy};
use oasis7_agent_api::world_action::Action;

// Native strict proof/policy qualification is not yet the live queue admission.
#[cfg(not(target_arch = "wasm32"))]
#[path = "node_runtime_main_token_admission.rs"]
// dark: #8598 — connect this fixed qualification to the actual Stage S1 paid ingress.
#[allow(dead_code)]
mod paid_admission;
use oasis7_client_api::{
    MainTokenActionAuthProof, MainTokenActionAuthScheme, VerifiedMainTokenActionAuth,
    runtime_action_auth::PaidVerifiedMainTokenActionAuthV1,
};
#[cfg(not(target_arch = "wasm32"))]
pub use paid_admission::{SignedAgentRefusal, verify_signed_agent_fields_v1};

pub(super) fn validate_local_main_token_action_account_binding(
    action: &JsonValue,
    account_id: &str,
    public_key: Option<&str>,
    controller_binding: &NodeMainTokenControllerBindingConfig,
) -> Result<(), String> {
    let action_kind = local_runtime_action_kind(action).unwrap_or("unknown");
    let data = local_runtime_action_data(action)?;
    match action_kind {
        "TransferMainToken" => {
            let from_account_id = data
                .get("from_account_id")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| "transfer action missing from_account_id".to_string())?
                .trim();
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

pub(super) fn enforce_local_controller_signer_policy(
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
        | Some("FundMainTokenTreasury") => Ok(None),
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
        Action::TransferMainToken { .. } | Action::ClaimMainTokenVesting { .. } => return Ok(()),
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
pub(super) fn validate_paid_controller_policy<C>(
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
        sign_main_token_runtime_action_auth, sign_threshold_main_token_runtime_action_auth,
        verify_main_token_runtime_action_auth,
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
            let single =
                sign_main_token_runtime_action_auth(&action, account, &public, &private).unwrap();
            let threshold = sign_threshold_main_token_runtime_action_auth(
                &action,
                account,
                2,
                &[(&public, &private), (&public2, &private2)],
            )
            .unwrap();
            let threshold_config = config
                .clone()
                .with_controller_signer_policy(account, 2, vec![public.clone(), public2.clone()])
                .unwrap();
            for (proof, admitted) in [(single, config.clone()), (threshold, threshold_config)] {
                let verified = verify_main_token_runtime_action_auth(&action, &proof).unwrap();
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
}
