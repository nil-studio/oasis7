use super::*;

pub(super) fn validate_main_token_action_account_binding(
    action: &runtime::Action,
    account_id: &str,
    public_key: Option<&str>,
) -> Result<(), MainTokenActionAuthError> {
    match action {
        runtime::Action::TransferMainToken {
            from_account_id, ..
        } => {
            if account_id != from_account_id.trim() {
                return Err(MainTokenActionAuthError::AccountMismatch(format!(
                    "main token auth account_id does not match transfer from_account_id: expected={} actual={account_id}",
                    from_account_id.trim()
                )));
            }
            let public_key = public_key.ok_or_else(|| {
                MainTokenActionAuthError::InvalidRequest(
                    "main token auth public key is required for transfer binding".to_string(),
                )
            })?;
            let expected = main_token_account_id_from_node_public_key(public_key);
            if account_id != expected {
                return Err(MainTokenActionAuthError::AccountMismatch(format!(
                    "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                )));
            }
        }
        runtime::Action::ClaimMainTokenVesting { beneficiary, .. } => {
            if account_id != beneficiary.trim() {
                return Err(MainTokenActionAuthError::AccountMismatch(format!(
                    "main token auth account_id does not match claim beneficiary: expected={} actual={account_id}",
                    beneficiary.trim()
                )));
            }
            if beneficiary.trim().starts_with("oc:pk:") {
                let public_key = public_key.ok_or_else(|| {
                    MainTokenActionAuthError::InvalidRequest(
                        "main token auth public key is required for oc:pk claim binding"
                            .to_string(),
                    )
                })?;
                let expected = main_token_account_id_from_node_public_key(public_key);
                if account_id != expected {
                    return Err(MainTokenActionAuthError::AccountMismatch(format!(
                        "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                    )));
                }
            }
        }
        runtime::Action::InitializeMainTokenGenesis { .. }
        | runtime::Action::DistributeMainTokenTreasury { .. } => {}
        runtime::Action::TopUpRestrictedStarterClaimLiveopsPool {
            controller_account_id,
            ..
        } => {
            if account_id != controller_account_id.trim() {
                return Err(MainTokenActionAuthError::AccountMismatch(format!(
                    "main token auth account_id does not match restricted claim liveops pool top-up controller_account_id: expected={} actual={account_id}",
                    controller_account_id.trim()
                )));
            }
        }
        runtime::Action::UpdateRestrictedStarterClaimAdminRegistry {
            controller_account_id,
            ..
        } => {
            if account_id != controller_account_id.trim() {
                return Err(MainTokenActionAuthError::AccountMismatch(format!(
                    "main token auth account_id does not match restricted grant admin registry controller_account_id: expected={} actual={account_id}",
                    controller_account_id.trim()
                )));
            }
        }
        runtime::Action::FundMainTokenTreasury {
            funder_account_id, ..
        } => {
            if account_id != funder_account_id.trim() {
                return Err(MainTokenActionAuthError::AccountMismatch(format!(
                    "main token auth account_id does not match treasury funding funder_account_id: expected={} actual={account_id}",
                    funder_account_id.trim()
                )));
            }
            if funder_account_id.trim().starts_with("oc:pk:") {
                let public_key = public_key.ok_or_else(|| {
                    MainTokenActionAuthError::InvalidRequest(
                        "main token auth public key is required for oc:pk treasury funding binding"
                            .to_string(),
                    )
                })?;
                let expected = main_token_account_id_from_node_public_key(public_key);
                if account_id != expected {
                    return Err(MainTokenActionAuthError::AccountMismatch(format!(
                        "main token auth account_id does not match signer public key: expected={expected} actual={account_id}"
                    )));
                }
            }
        }
        runtime::Action::ClaimAgent { .. } | runtime::Action::ReleaseAgentClaim { .. } => {
            validate_agent_claim_account_and_inline_proof(action, account_id, public_key, None)?;
        }
        _ => {
            return Err(MainTokenActionAuthError::UnsupportedAction(format!(
                "main token auth is not supported for action {action:?}"
            )));
        }
    }
    Ok(())
}

pub(super) fn verify_main_token_action_signature(
    action: &runtime::Action,
    public_key_hex: &str,
    signature: &str,
    signing_payload: &[u8],
) -> Result<(), MainTokenActionAuthError> {
    let public_key_bytes = decode_hex_array::<32>(public_key_hex, "main token auth public key")?;
    let prefix = main_token_action_signature_prefix(action)?;
    let signature_hex = signature.strip_prefix(prefix).ok_or_else(|| {
        MainTokenActionAuthError::InvalidSignature(format!(
            "main token auth signature is not {prefix}"
        ))
    })?;
    let signature_bytes = decode_hex_array::<64>(signature_hex, "main token auth signature")?;
    let verifying_key = VerifyingKey::from_bytes(&public_key_bytes).map_err(|err| {
        MainTokenActionAuthError::InvalidRequest(format!(
            "parse main token auth public key failed: {err}"
        ))
    })?;
    verifying_key
        .verify(signing_payload, &Signature::from_bytes(&signature_bytes))
        .map_err(|err| {
            MainTokenActionAuthError::InvalidSignature(format!(
                "verify main token auth signature failed: {err}"
            ))
        })
}

pub(super) fn main_token_action_operation(
    action: &runtime::Action,
) -> Result<&'static str, MainTokenActionAuthError> {
    match action {
        runtime::Action::TransferMainToken { .. } => Ok("transfer_main_token"),
        runtime::Action::ClaimMainTokenVesting { .. } => Ok("claim_main_token_vesting"),
        runtime::Action::InitializeMainTokenGenesis { .. } => Ok("initialize_main_token_genesis"),
        runtime::Action::DistributeMainTokenTreasury { .. } => Ok("distribute_main_token_treasury"),
        runtime::Action::TopUpRestrictedStarterClaimLiveopsPool { .. } => {
            Ok("top_up_restricted_starter_claim_liveops_pool")
        }
        runtime::Action::UpdateRestrictedStarterClaimAdminRegistry { .. } => {
            Ok("update_restricted_starter_claim_admin_registry")
        }
        runtime::Action::FundMainTokenTreasury { .. } => Ok("fund_main_token_treasury"),
        runtime::Action::ClaimAgent { .. } => Ok("claim_agent"),
        runtime::Action::ReleaseAgentClaim { .. } => Ok("release_agent_claim"),
        _ => Err(MainTokenActionAuthError::UnsupportedAction(format!(
            "main token auth is not supported for action {action:?}"
        ))),
    }
}

pub(super) fn main_token_action_signature_prefix(
    action: &runtime::Action,
) -> Result<&'static str, MainTokenActionAuthError> {
    match action {
        runtime::Action::TransferMainToken { .. } => {
            Ok(MainTokenTransferSigningData::from_runtime_action(action)
                .expect("matched transfer")
                .signature_prefix())
        }
        runtime::Action::ClaimMainTokenVesting { .. } => {
            Ok(MAIN_TOKEN_CLAIM_AUTH_SIGNATURE_V1_PREFIX)
        }
        runtime::Action::InitializeMainTokenGenesis { .. } => {
            Ok(MAIN_TOKEN_GENESIS_AUTH_SIGNATURE_V1_PREFIX)
        }
        runtime::Action::DistributeMainTokenTreasury { .. } => {
            Ok(MAIN_TOKEN_TREASURY_AUTH_SIGNATURE_V1_PREFIX)
        }
        runtime::Action::TopUpRestrictedStarterClaimLiveopsPool { .. } => {
            Ok(MAIN_TOKEN_RESTRICTED_CLAIM_LIVEOPS_POOL_TOP_UP_AUTH_SIGNATURE_V1_PREFIX)
        }
        runtime::Action::UpdateRestrictedStarterClaimAdminRegistry { .. } => {
            Ok(MAIN_TOKEN_RESTRICTED_GRANT_ADMIN_REGISTRY_AUTH_SIGNATURE_V1_PREFIX)
        }
        runtime::Action::FundMainTokenTreasury { .. } => {
            Ok(MAIN_TOKEN_TREASURY_FUND_AUTH_SIGNATURE_V1_PREFIX)
        }
        runtime::Action::ClaimAgent { .. } => Ok(MAIN_TOKEN_AGENT_CLAIM_AUTH_SIGNATURE_V1_PREFIX),
        runtime::Action::ReleaseAgentClaim { .. } => {
            Ok(MAIN_TOKEN_AGENT_CLAIM_RELEASE_AUTH_SIGNATURE_V1_PREFIX)
        }
        _ => Err(MainTokenActionAuthError::UnsupportedAction(format!(
            "main token auth is not supported for action {action:?}"
        ))),
    }
}

pub(super) fn ensure_main_token_action_supported(
    action: &runtime::Action,
) -> Result<(), MainTokenActionAuthError> {
    main_token_action_operation(action).map(|_| ())
}
